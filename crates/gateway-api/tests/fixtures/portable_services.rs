//! Real Gateway process, simulated SDK HTTP origins. Broker behavior belongs in SDK tests.
use super::task_service::{assert_sdk_credentials, task_key, SERVICE_CREDENTIAL};
use axum::{
    body::Bytes,
    extract::{OriginalUri, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use gateway_core::{AdminServiceStore, TaskUsage};
use gateway_store::PostgresStore;
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{net::TcpListener, time};
use uuid::Uuid;

struct Origin {
    capabilities: Value,
    task: String,
    event: Value,
    requests: AtomicUsize,
}

impl Origin {
    fn new(backend: &str, mode: &str, service: &str) -> Self {
        let task = format!("{service}~job");
        let schema =
            json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"]});
        let mut flags = vec![
            "relayna.service.v1",
            "relayna.task_history.v1",
            "relayna.cancel.v1",
        ];
        if backend == "spooltail" {
            flags.extend([
                "spooltail.broker.v1",
                "spooltail.task_history.v1",
                "spooltail.cancel.v1",
            ]);
        }
        let mut capabilities = json!({
            "topology_kind":backend,
            "service_profile":{
                "version":"1.0","backend":backend,"mode":mode,"title":"Portable",
                "description":"Process text","input_schema":schema,
                "side_effects":"read_only","output":"text","cancellation":true
            }
        });
        let mut event = json!({
            "task_id":task,"event_id":"e2","status":"running","service":service,
            "timestamp":"2026-11-27T00:00:00Z","spec_version":"1.0"
        });
        if mode != "standard" {
            flags.push("relayna.interactions.v1");
            let action = if mode == "interactive" {
                event["status"] = json!("waiting_for_approval");
                event["meta"] = json!({"interaction":{"revision":0,"allowed_actions":["approve"],
                    "question":{"id":"q1","prompt":"?"}}});
                json!({"name":"approve","title":"Approve","input_schema":{"type":"object",
                    "properties":{"approved":{"type":"boolean"}},"required":["approved"]}})
            } else {
                flags.push("relayna.conversation.v1");
                capabilities["conversation"] = json!({"version":"1.0","natural_language":true,
                    "strategy":"incremental","streaming":true,"revisions":true,
                    "side_effects":"read_only","output":"text"});
                event["result"] = json!({"text":"A"});
                event["meta"] = json!({"interaction":{"revision":0,"allowed_actions":["message"]},
                    "conversation":{"content_revision":1},"revision_usage":{"latency_ms":7,"input_tokens":9}});
                json!({"name":"message","title":"Message","input_schema":schema})
            };
            capabilities["interaction"] = json!({"version":"1.0","title":"Portable",
                "description":"Process text","input_schema":schema,"actions":[action]});
        }
        capabilities["feature_flags"] = json!(flags);
        Self {
            capabilities,
            task,
            event,
            requests: AtomicUsize::new(0),
        }
    }

    fn stream(&self) -> String {
        format!("id: e2\nevent: status\ndata: {}\n\n", self.event)
    }
}

fn approve() -> Value {
    json!({"interaction_id":"a1","action":"approve","question_id":"q1",
        "expected_revision":0,"input":{"approved":true}})
}

fn message() -> Value {
    json!({"interaction_id":"m1","action":"message","expected_revision":0,"input":{"text":"B"}})
}

async fn sdk(
    State(origin): State<Arc<Origin>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    origin.requests.fetch_add(1, Ordering::SeqCst);
    assert_sdk_credentials(&headers);
    let task = &origin.task;
    match (method, uri.path()) {
        (Method::GET, "/relayna/capabilities") => Json(origin.capabilities.clone()).into_response(),
        (Method::POST, "/tasks") => {
            assert!(uri.query().is_none());
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"task_id":task,"payload":{"text":"A"}})
            );
            (StatusCode::ACCEPTED, Json(json!({"task_id":task}))).into_response()
        }
        (Method::GET, path) if path == format!("/status/{task}") => {
            Json(json!({"task_id":task,"event":origin.event})).into_response()
        }
        (Method::GET, path) if path == format!("/history/{task}") => {
            let events = match uri.query() {
                None | Some("after=e1") => vec![&origin.event],
                Some("after=e2") => vec![],
                _ => panic!("unexpected history cursor"),
            };
            Json(json!({"task_id":task,"count":events.len(),"events":events})).into_response()
        }
        (Method::GET, path) if path == format!("/events/{task}") => {
            assert_eq!(headers["last-event-id"], "e1");
            ([("content-type", "text/event-stream")], origin.stream()).into_response()
        }
        (Method::POST, path) if path == format!("/tasks/{task}/interactions") => {
            let command: Value = serde_json::from_slice(&body).unwrap();
            match origin.capabilities["service_profile"]["mode"]
                .as_str()
                .unwrap()
            {
                "standard" => return StatusCode::NOT_FOUND.into_response(),
                "interactive" if command == message() => {
                    return StatusCode::UNPROCESSABLE_ENTITY.into_response()
                }
                "interactive" => assert_eq!(command, approve()),
                "conversational" => assert_eq!(command, message()),
                _ => unreachable!(),
            }
            let receipt = json!({
                "task_id":task,"interaction_id":command["interaction_id"],
                "status":"received","offset":1
            });
            (StatusCode::ACCEPTED, Json(receipt)).into_response()
        }
        (Method::POST, path) if path == format!("/tasks/{task}/cancel") => {
            assert!(body.is_empty());
            (StatusCode::ACCEPTED, Json(json!({"task_id":task}))).into_response()
        }
        _ => panic!("unexpected SDK request"),
    }
}

pub(super) async fn check_profiles(
    client: &reqwest::Client,
    proxy: &str,
    store: &PostgresStore,
    project: Uuid,
    other_key: &str,
) {
    for backend in ["spooltail", "rabbitmq_redis"] {
        for mode in ["standard", "interactive", "conversational"] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let upstream = format!("http://{}", listener.local_addr().unwrap());
            let service = format!("portable-{mode}-{}", Uuid::new_v4().simple());
            let origin = Arc::new(Origin::new(backend, mode, &service));
            let app = Router::new().fallback(sdk).with_state(origin.clone());
            let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let registration = json!({
                "name":service, "route_pattern":format!("/services/{service}/*"),
                "upstream_base_url":upstream,"credential":SERVICE_CREDENTIAL,
                "access":{"relayna_tasks":true,"relayna_conversation":mode=="conversational"},
                "allowed_methods":["GET","POST"],"cost_mode":"none"
            });
            store
                .create_service(serde_json::from_value(registration).unwrap())
                .await
                .unwrap();
            let key = task_key(store, project, vec![service.clone()], true).await;
            let base = format!("{proxy}/services/{service}");
            let get = |url: &str| client.get(url).bearer_auth(&key.raw_key);
            let post = |url: &str| {
                client
                    .post(url)
                    .bearer_auth(&key.raw_key)
                    .header("cookie", "untrusted")
            };
            let discovery = get(&format!("{base}/relayna/capabilities"))
                .send()
                .await
                .unwrap();
            assert_eq!(discovery.status(), StatusCode::OK);
            assert_eq!(
                discovery.json::<Value>().await.unwrap(),
                origin.capabilities
            );
            let task = &origin.task;
            let global = format!("{proxy}/v1/tasks/{task}");
            let mut accepted = Vec::new();
            // Retry the same operations via the other alias. Each receipt is metered once.
            for (submit, status, history, events, resource) in [
                (
                    format!("{proxy}/v1/tasks?service={service}"),
                    global.clone(),
                    format!("{global}/history"),
                    format!("{global}/events"),
                    global,
                ),
                (
                    format!("{base}/tasks"),
                    format!("{base}/status/{task}"),
                    format!("{base}/history/{task}"),
                    format!("{base}/events/{task}"),
                    format!("{base}/tasks/{task}"),
                ),
            ] {
                let before = origin.requests.load(Ordering::SeqCst);
                let usage = format!("{resource}/usage");
                let revisions = format!("{resource}/revisions/usage");
                let actions = format!("{resource}/interactions");
                for denied in [
                    client.get(&usage),
                    client.get(&revisions),
                    client.post(&actions).json(&approve()),
                ] {
                    assert_eq!(
                        denied.bearer_auth(other_key).send().await.unwrap().status(),
                        StatusCode::FORBIDDEN
                    );
                }
                assert_eq!(origin.requests.load(Ordering::SeqCst), before);
                let submission =
                    post(&submit).json(&json!({"task_id":task,"payload":{"text":"A"}}));
                accepted.push(receipt(submission, json!({"task_id":task})).await);
                for (url, expected) in [
                    (status, json!({"task_id":task,"event":origin.event})),
                    (
                        format!("{history}?after=e1"),
                        json!({"task_id":task,"count":1,"events":[origin.event]}),
                    ),
                ] {
                    let response = get(&url).send().await.unwrap();
                    assert_eq!(response.status(), StatusCode::OK);
                    assert_eq!(response.json::<Value>().await.unwrap(), expected);
                }
                let replay = get(&events)
                    .header("Last-Event-ID", "e1")
                    .send()
                    .await
                    .unwrap();
                assert_eq!(replay.headers()["content-type"], "text/event-stream");
                assert_eq!(replay.text().await.unwrap(), origin.stream());

                if let Some(id) =
                    check_mode(client, &key.raw_key, &origin, mode, &actions, &revisions).await
                {
                    accepted.push(id);
                }
                accepted.push(
                    receipt(post(&format!("{resource}/cancel")), json!({"task_id":task})).await,
                );

                check_ledger(client, &usage, &key.raw_key, &service, task, &mut accepted).await;
            }
            server.abort();
        }
    }
}

async fn receipt(request: reqwest::RequestBuilder, expected: Value) -> String {
    let response = request.send().await.unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let id = response.headers()["x-request-id"]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(response.json::<Value>().await.unwrap(), expected);
    id
}

async fn check_ledger(
    client: &reqwest::Client,
    usage: &str,
    key: &str,
    service: &str,
    task: &str,
    accepted: &mut [String],
) {
    let ledger = time::timeout(Duration::from_secs(5), async {
        loop {
            let response = client.get(usage).bearer_auth(key).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()["cache-control"], "private, no-store");
            let ledger = response.json::<TaskUsage>().await.unwrap();
            if ledger.request_count >= accepted.len() as i64 {
                break ledger;
            }
            time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("task receipts should be recorded");
    assert_eq!(ledger.service, service);
    assert_eq!(ledger.task_id, task);
    assert_eq!(ledger.total_tokens, 0);
    assert_eq!(ledger.request_count, accepted.len() as i64);
    let mut ids: Vec<_> = ledger
        .observations
        .into_iter()
        .map(|row| row.request_id)
        .collect();
    ids.sort();
    accepted.sort();
    assert_eq!(ids, accepted);
}

async fn check_mode(
    client: &reqwest::Client,
    key: &str,
    origin: &Origin,
    mode: &str,
    actions: &str,
    revisions: &str,
) -> Option<String> {
    let task = &origin.task;
    let before = origin.requests.load(Ordering::SeqCst);
    let projection = client.get(revisions).bearer_auth(key).send().await.unwrap();
    if mode == "conversational" {
        assert_eq!(projection.status(), StatusCode::OK);
        assert_eq!(
            projection.json::<Value>().await.unwrap(),
            json!({"task_id":task,
        "revisions":[{"content_revision":1,"latency_ms":7,"input_tokens":9}],"history_truncated":false})
        );
    } else {
        assert_eq!(projection.status(), StatusCode::NOT_FOUND);
        assert_eq!(origin.requests.load(Ordering::SeqCst), before);
        // Gateway does not infer a grant from discovery. The SDK owns action support.
        let rejected = client
            .post(actions)
            .bearer_auth(key)
            .json(&message())
            .send()
            .await
            .unwrap();
        assert_eq!(
            rejected.status(),
            if mode == "standard" {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            }
        );
        assert_eq!(origin.requests.load(Ordering::SeqCst), before + 1);
    }
    if mode != "standard" {
        let command = if mode == "interactive" {
            approve()
        } else {
            message()
        };
        let expected = json!({"task_id":origin.task,"interaction_id":command["interaction_id"],
        "status":"received","offset":1});
        return Some(
            receipt(
                client.post(actions).bearer_auth(key).json(&command),
                expected,
            )
            .await,
        );
    }
    None
}
