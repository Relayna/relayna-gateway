use axum::{
    body::{Body, Bytes},
    extract::{OriginalUri, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use gateway_core::{
    admin::KeyPolicyPatch, AdminKeyCreate, AdminKeyOwnerType, AdminKeyStore, AdminServiceStore,
    GuardrailPolicy, TaskUsage, UsageQuery, UsageQueryStore, VirtualKeyMaterial,
};
use gateway_store::PostgresStore;
use serde_json::{json, Value};
use std::{
    convert::Infallible,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore, time};
use uuid::Uuid;

const TASK_ID: &str = "core.task-1";
const SDK_SERVICE: &str = "example-worker";
pub(super) const SERVICE_CREDENTIAL: &str = "fixture-sdk-credential";

struct MockSdk {
    submitted: AtomicBool,
    requests: AtomicUsize,
    finish_stream: Semaphore,
}

fn capabilities() -> Value {
    json!({
        "topology_kind":"spooltail",
        "feature_flags":["relayna.interactions.v1","relayna.conversation.v1"],
        "conversation":{
            "version":"1.0","natural_language":true,"strategy":"incremental",
            "streaming":true,"revisions":true,"side_effects":"read_only","output":"text"
        },
        "interaction":{
            "version":"1.0","title":"Translation","description":"Translate text",
            "input_schema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]},
            "actions":[{"name":"change_language","title":"Change language",
                "input_schema":{"type":"object","properties":{"language":{"type":"string"}},"required":["language"]}},
                {"name":"message","title":"Message",
                "input_schema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}},
                {"name":"restore","title":"Restore",
                "input_schema":{"type":"object","properties":{"content_revision":{"type":"integer","minimum":1}},"required":["content_revision"]}}]
        }
    })
}

fn interaction() -> Value {
    json!({"interaction_id":"i-1","action":"change_language",
        "expected_revision":0,"input":{"language":"es"}})
}

fn message() -> Value {
    json!({"interaction_id":"i-2","action":"message","expected_revision":1,"input":{"text":"α"}})
}

fn restore() -> Value {
    json!({"interaction_id":"i-3","action":"restore","expected_revision":2,"input":{"content_revision":1}})
}

fn conversation_events(task: &str) -> [Value; 2] {
    let mut partial = status_event("cursor-7", "running");
    partial["task_id"] = json!(task);
    partial["meta"] = json!({"interaction":{"revision":2},
        "conversation":{"reply_to":"i-2","partial":true,"sequence":0}});
    partial["result"] = json!({"text":"A"});
    let mut snapshot = status_event("cursor-8", "completed");
    snapshot["task_id"] = json!(task);
    snapshot["message"] = json!("Restored");
    snapshot["meta"] = json!({"interaction":{"revision":3},
        "conversation":{"reply_to":"i-3","content_revision":3,"parent_content_revision":1}});
    snapshot["result"] = json!({"text":"AB"});
    snapshot["meta"]["revision_usage"] = json!({"latency_ms":10,"reused_segments":1});
    [partial, snapshot]
}

fn status_event(event_id: &str, status: &str) -> Value {
    let mut event = json!({
        "task_id": TASK_ID,
        "event_id": event_id,
        "status": status,
        "timestamp": "2026-11-27T00:00:00Z",
        "service": SDK_SERVICE,
        "correlation_id": "example-correlation",
        "spec_version": "1.0",
    });
    if status == "completed" {
        event["result"] = json!({"value": 42});
    }
    event
}

fn retained_history(task: &str, query: Option<&str>) -> Response {
    match task {
        "oversized" => return "x".repeat(1024 * 1024 + 1).into_response(),
        "missing" => return StatusCode::NOT_FOUND.into_response(),
        "wrong" => return Json(json!({"task_id":"other","count":0,"events":[]})).into_response(),
        "empty" => return Json(json!({"task_id":task,"count":0,"events":[]})).into_response(),
        _ => {}
    }
    let [partial, mut snapshot] = conversation_events(task);
    snapshot["status"] = json!("running");
    snapshot["meta"]["conversation"] = json!({"content_revision":1});
    snapshot["meta"]["revision_usage"] = json!({"latency_ms":2, "input_tokens":11, "output_tokens":0,
        "model":"vendor/model-1:small", "estimated_cost_usd":0.03,"extra":true});
    let events = match query {
        None => {
            snapshot["event_id"] = json!("a&b");
            vec![partial, snapshot]
        }
        Some("after=a%26b") if task == "gap" => return StatusCode::GONE.into_response(),
        Some("after=a%26b") => {
            let mut next = snapshot.clone();
            next["event_id"] = json!("last");
            next["status"] = json!("completed");
            next["meta"]["conversation"] = json!({"content_revision":2});
            next["meta"]["revision_usage"] =
                json!({"latency_ms":0,"reused_segments":1,"model":SERVICE_CREDENTIAL});
            vec![snapshot, next]
        }
        Some("after=last") => vec![],
        _ => panic!("expected the SDK cursor only"),
    };
    Json(json!({"task_id":task,"count":events.len(),"events":events})).into_response()
}

pub(super) fn assert_sdk_credentials(headers: &HeaderMap) {
    assert!(
        headers.get("authorization").is_some_and(
            |value| value.as_bytes() == format!("Bearer {SERVICE_CREDENTIAL}").as_bytes()
        )
    );
    for header in [
        "api-key",
        "x-access-token",
        "cookie",
        "x-litellm-key",
        "x-relayna-worker-token",
        "x-relayna-task-id",
        "x-relayna-run-id",
        "x-relayna-task-service",
    ] {
        assert!(!headers.contains_key(header), "forwarded {header}");
    }
}

async fn sdk(
    State(state): State<Arc<MockSdk>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.requests.fetch_add(1, Ordering::SeqCst);
    assert_sdk_credentials(&headers);
    if let Some(task) = uri
        .path()
        .strip_prefix("/history/")
        .filter(|_| !headers.contains_key("x-relayna-service"))
    {
        assert_eq!(method, Method::GET);
        assert!(body.is_empty());
        assert!(!headers.contains_key("last-event-id"));
        assert!(headers.contains_key("x-relayna-request-id"));
        return retained_history(task, uri.query());
    }
    assert_ne!(headers["x-relayna-project-id"], "untrusted-project");
    let running = status_event("event-1", "running");
    let completed = status_event("event-2", "completed");
    let task = format!("{}~local", headers["x-relayna-service"].to_str().unwrap());
    match (method, uri.path()) {
        (Method::GET, path) if path == format!("/status/{task}") => {
            let [_, snapshot] = conversation_events(&task);
            Json(json!({"task_id":task,"event":snapshot})).into_response()
        }
        (Method::GET, path) if path == format!("/history/{task}") => {
            assert_eq!(uri.query(), Some("after=cursor-6"));
            Json(json!({"task_id":task,"count":2,"events":conversation_events(&task)}))
                .into_response()
        }
        (Method::GET, path) if path == format!("/events/{task}") => {
            assert_eq!(headers["last-event-id"], "cursor-6");
            let [partial, snapshot] = conversation_events(&task);
            let body = format!(
                "id: cursor-7\nevent: status\ndata: {partial}\n\nid: cursor-8\nevent: status\ndata: {snapshot}\n\n"
            );
            ([("content-type", "text/event-stream")], body).into_response()
        }
        (Method::POST, "/tasks") => {
            let envelope: Value = serde_json::from_slice(&body).unwrap();
            if envelope["task_id"] == "unavailable" {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    [("retry-after", "2")],
                    Json(json!({"detail":"Spooltail could not confirm task submission"})),
                )
                    .into_response();
            }
            assert_eq!(envelope["service"], SDK_SERVICE);
            assert_eq!(envelope["task_id"], TASK_ID);
            assert_eq!(envelope["correlation_id"], "example-correlation");
            assert_eq!(envelope["spec_version"], "1.0");
            if envelope["payload"] != json!({"value": 21}) {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({"detail":"Task ID already has a different submission"})),
                )
                    .into_response();
            }
            state.submitted.store(true, Ordering::SeqCst);
            (StatusCode::ACCEPTED, Json(json!({"task_id":TASK_ID}))).into_response()
        }
        (Method::GET, "/status/core.task-1") => {
            assert!(state.submitted.load(Ordering::SeqCst));
            Json(json!({"task_id":TASK_ID,"event":completed})).into_response()
        }
        (Method::GET, "/relayna/capabilities") => Json(capabilities()).into_response(),
        (Method::POST, path) if path.ends_with("/interactions") => {
            let service = headers["x-relayna-service"].to_str().unwrap();
            let task_id = path
                .strip_prefix("/tasks/")
                .unwrap()
                .strip_suffix("/interactions")
                .unwrap();
            assert!(task_id == "local" || task_id == format!("{service}~local"));
            assert_eq!(headers["accept-encoding"], "identity");
            assert!(Uuid::parse_str(headers["x-relayna-key-id"].to_str().unwrap()).is_ok());
            let request: Value = serde_json::from_slice(&body).unwrap();
            if request["action"] == "unknown_action" {
                return (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({"detail":"unknown action"})),
                )
                    .into_response();
            }
            if ![interaction(), message(), restore()].contains(&request) {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({"detail":"interaction conflict"})),
                )
                    .into_response();
            }
            (
                StatusCode::ACCEPTED,
                Json(json!({
                    "task_id":task_id,"interaction_id":request["interaction_id"],"status":"received","offset":17
                })),
            )
                .into_response()
        }
        (Method::POST, path) if path == format!("/tasks/{task}/cancel") => {
            assert!(body.is_empty());
            (StatusCode::ACCEPTED, Json(json!({"task_id":task}))).into_response()
        }
        (Method::POST, "/tasks/core.task-1/cancel") => {
            assert!(body.is_empty());
            assert!(state.submitted.load(Ordering::SeqCst));
            (StatusCode::ACCEPTED, Json(json!({"task_id":TASK_ID}))).into_response()
        }
        (Method::POST, "/tasks/finished/cancel") => (
            StatusCode::CONFLICT,
            Json(json!({"detail":"Task is already terminal"})),
        )
            .into_response(),
        (Method::GET, "/history/core.task-1") => match uri.query() {
            Some("after=event-1") => {
                Json(json!({"task_id":TASK_ID,"count":1,"events":[completed]})).into_response()
            }
            Some("after=old-event") => (
                StatusCode::GONE,
                Json(json!({"detail":{"earliest_event_id":"event-1"}})),
            )
                .into_response(),
            _ => panic!("unexpected history cursor"),
        },
        (Method::GET, "/events/core.task-1") => {
            let terminal = format!("id: event-2\nevent: status\ndata: {completed}\n\n");
            let body = match headers.get("last-event-id").map(|id| id.to_str().unwrap()) {
                None => {
                    use futures_util::{stream, StreamExt};
                    Body::from_stream(
                        stream::iter([Ok::<_, Infallible>(format!(
                            "id: event-1\nevent: status\ndata: {running}\n\n"
                        ))])
                        .chain(stream::once(async move {
                            state.finish_stream.acquire().await.unwrap().forget();
                            Ok(terminal)
                        })),
                    )
                }
                Some("event-1") => Body::from(terminal),
                Some("old-event") => {
                    Body::from("event: gap\ndata: {\"earliest_event_id\":\"event-1\"}\n\n")
                }
                _ => panic!("unexpected SSE cursor"),
            };
            ([("content-type", "text/event-stream")], body).into_response()
        }
        _ => (
            StatusCode::NOT_FOUND,
            Json(json!({"detail":"task not found"})),
        )
            .into_response(),
    }
}

pub(super) async fn task_key(
    store: &PostgresStore,
    project_id: Uuid,
    service_names: Vec<String>,
    allow_streaming: bool,
) -> VirtualKeyMaterial {
    create_key(
        store,
        project_id,
        KeyPolicyPatch {
            allowed_routes: Some(vec!["/services/*".into()]),
            allowed_providers: Some(vec!["internal-service".into()]),
            allowed_services: Some(service_names),
            allow_streaming: Some(allow_streaming),
            ..KeyPolicyPatch::default()
        },
    )
    .await
}

async fn create_key(
    store: &PostgresStore,
    project_id: Uuid,
    policy: KeyPolicyPatch,
) -> VirtualKeyMaterial {
    let material = VirtualKeyMaterial::generate().unwrap();
    store
        .create_admin_key(
            AdminKeyCreate {
                name: None,
                owner_type: AdminKeyOwnerType::Project,
                project_id: Some(project_id),
                service_names: vec![],
                preset: None,
                expires_at: None,
                rotation_due_at: None,
                policy,
                guardrail_policy: GuardrailPolicy::default(),
            },
            &material,
        )
        .await
        .expect("create task key");
    material
}

async fn registered_sdk(
    store: &PostgresStore,
) -> (Arc<MockSdk>, tokio::task::JoinHandle<()>, String, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(MockSdk {
        submitted: AtomicBool::new(false),
        requests: AtomicUsize::new(0),
        finish_stream: Semaphore::new(0),
    });
    let sdk_app = Router::new().fallback(sdk).with_state(state.clone());
    let sdk_server = tokio::spawn(async move { axum::serve(listener, sdk_app).await.unwrap() });
    let service = format!("task-sdk-{}", Uuid::new_v4().simple());
    let other_task_service = format!("task-sdk-{}", Uuid::new_v4().simple());
    for registration in [&service, &other_task_service] {
        store
            .create_service(
                serde_json::from_value(json!({
                    "name": registration,
                    "route_pattern": format!("/services/{registration}/*"),
                    "upstream_base_url": upstream,
                    "access": {"relayna_tasks": true},
                    "credential": SERVICE_CREDENTIAL,
                    "allowed_methods": ["GET", "POST"],
                    "max_body_bytes": 1024,
                    "cost_mode": "none",
                    "endpoint_pricing_rules": [
                        {"method":"GET","path_template":"/tasks/{task_id}/revisions/usage",
                         "cost_mode":"fixed","estimated_cost_usd":0.5},
                        {"method":"POST","path_template":"/tasks","cost_mode":"fixed",
                         "estimated_cost_usd":0.01},
                        {"method":"POST","path_template":"/tasks/{task_id}/interactions",
                         "cost_mode":"fixed","estimated_cost_usd":0.02}
                    ],
                }))
                .unwrap(),
            )
            .await
            .expect("register SDK service");
    }
    let upgraded = store
        .patch_service(
            &service,
            serde_json::from_value(json!({"access":{"relayna_conversation":true}})).unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert!(upgraded.access.is_conversation_service());
    let edited = store
        .patch_service(
            &service,
            serde_json::from_value(json!({"access":{}})).unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert!(edited.access.is_task_service());
    assert!(edited.access.is_conversation_service());
    let registration = store.get_service(&service).await.unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(registration.access).unwrap()["relayna_conversation"],
        true
    );
    assert!(!store
        .get_service(&other_task_service)
        .await
        .unwrap()
        .unwrap()
        .access
        .is_conversation_service());

    (state, sdk_server, service, other_task_service)
}

pub(super) async fn check_contract(
    client: &reqwest::Client,
    proxy_url: &str,
    store: &PostgresStore,
    project_id: Uuid,
    other_service_key: &str,
) {
    let (state, sdk_server, service, other_task_service) = registered_sdk(store).await;
    let key = task_key(store, project_id, vec![service.clone()], true).await;
    let no_stream = task_key(store, project_id, vec![service.clone()], false).await;
    let no_service = task_key(store, project_id, Vec::new(), true).await;
    let base = format!("{proxy_url}/services/{service}");
    let send = |method: Method, path: &str, key: Option<&str>| {
        let mut request = client
            .request(method, format!("{base}{path}"))
            .timeout(Duration::from_secs(10));
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        request
    };
    for (method, path) in [
        (Method::POST, "/tasks"),
        (Method::GET, "/status/core.task-1"),
        (Method::GET, "/history/core.task-1?after=event-1"),
        (Method::GET, "/events/core.task-1"),
        (Method::GET, "/relayna/capabilities"),
        (Method::POST, "/tasks/core.task-1/cancel"),
        (Method::POST, "/tasks/local/interactions"),
        (Method::GET, "/tasks/core.task-1/usage"),
        (Method::GET, "/tasks/local/revisions/usage"),
    ] {
        for (credential, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some(other_service_key), StatusCode::FORBIDDEN),
            (Some(no_service.raw_key.as_str()), StatusCode::FORBIDDEN),
        ] {
            let response = send(method.clone(), path, credential).send().await.unwrap();
            assert_eq!(response.status(), expected, "{path}");
        }
    }
    for (credential, path, expected) in [
        (&no_stream, "/events/core.task-1", StatusCode::FORBIDDEN),
        (&key, "/docs", StatusCode::NOT_FOUND),
        (&key, "/status/core.task-1%2Fevents", StatusCode::NOT_FOUND),
        (&key, "/tasks/local/interactions", StatusCode::NOT_FOUND),
    ] {
        let response = send(Method::GET, path, Some(&credential.raw_key))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{path}");
    }
    assert_eq!(state.requests.load(Ordering::SeqCst), 0);
    check_interactions(
        client,
        proxy_url,
        &service,
        &other_task_service,
        &no_stream,
        &no_service,
        &state,
    )
    .await;

    check_conversation_replay(client, proxy_url, &service, &key, &no_stream, &no_service).await;

    // This fixture deliberately has only 512 bytes of total body capacity.
    let before = state.requests.load(Ordering::SeqCst);
    let overloaded = send(
        Method::GET,
        "/tasks/local/revisions/usage",
        Some(&key.raw_key),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(overloaded.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(state.requests.load(Ordering::SeqCst), before);

    let mut envelope = json!({"task_id":TASK_ID,"payload":{"value":21},
        "service":SDK_SERVICE,"correlation_id":"example-correlation","spec_version":"1.0"});
    let mut submission_requests = Vec::new();
    for _ in 0..2 {
        let response = send(Method::POST, "/tasks", Some(&key.raw_key))
            .header("x-litellm-key", "unused-client-credential")
            .header("x-relayna-task-id", "untrusted-task")
            .header("x-relayna-project-id", "untrusted-project")
            .json(&envelope)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        submission_requests.push(
            response.headers()["x-request-id"]
                .to_str()
                .unwrap()
                .to_owned(),
        );
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"task_id":TASK_ID})
        );
    }
    envelope["payload"] = json!({"value":22});
    let response = send(Method::POST, "/tasks", Some(&key.raw_key))
        .json(&envelope)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"detail":"Task ID already has a different submission"})
    );
    envelope["task_id"] = json!("unavailable");
    let response = send(Method::POST, "/tasks", Some(&key.raw_key))
        .json(&envelope)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "2");
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"detail":"Spooltail could not confirm task submission"})
    );

    for (task_id, expected_status, expected_body) in [
        (TASK_ID, StatusCode::ACCEPTED, json!({"task_id":TASK_ID})),
        (TASK_ID, StatusCode::ACCEPTED, json!({"task_id":TASK_ID})),
        (
            "finished",
            StatusCode::CONFLICT,
            json!({"detail":"Task is already terminal"}),
        ),
        (
            "unknown",
            StatusCode::NOT_FOUND,
            json!({"detail":"task not found"}),
        ),
    ] {
        let response = send(
            Method::POST,
            &format!("/tasks/{task_id}/cancel"),
            Some(&key.raw_key),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(response.status(), expected_status);
        assert_eq!(response.json::<Value>().await.unwrap(), expected_body);
    }

    let mut read_requests = Vec::new();
    for (path, expected_status, expected_body) in [
        ("/relayna/capabilities", StatusCode::OK, capabilities()),
        (
            "/status/core.task-1",
            StatusCode::OK,
            json!({"task_id":TASK_ID,"event":status_event("event-2", "completed")}),
        ),
        (
            "/history/core.task-1?after=event-1",
            StatusCode::OK,
            json!({"task_id":TASK_ID,"count":1,"events":[status_event("event-2", "completed")]}),
        ),
        (
            "/history/core.task-1?after=old-event",
            StatusCode::GONE,
            json!({"detail":{"earliest_event_id":"event-1"}}),
        ),
        (
            "/status/unknown",
            StatusCode::NOT_FOUND,
            json!({"detail":"task not found"}),
        ),
    ] {
        let response = send(Method::GET, path, Some(&no_stream.raw_key))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected_status);
        let request_id = response.headers()["x-request-id"]
            .to_str()
            .unwrap()
            .to_owned();
        read_requests.push((request_id, path.split('?').next().unwrap(), expected_status));
        assert_eq!(response.json::<Value>().await.unwrap(), expected_body);
    }

    let open_events = || send(Method::GET, "/events/core.task-1", Some(&key.raw_key));
    let mut stream = open_events().send().await.unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    assert_eq!(stream.headers()["content-type"], "text/event-stream");
    let first = time::timeout(Duration::from_secs(3), async {
        let mut frame = Vec::new();
        while !frame.ends_with(b"\n\n") {
            frame.extend_from_slice(&stream.chunk().await.unwrap().expect("first SSE frame"));
        }
        String::from_utf8(frame).unwrap()
    })
    .await
    .expect("first event must arrive while upstream is still open");
    assert_eq!(
        first,
        format!(
            "id: event-1\nevent: status\ndata: {}\n\n",
            status_event("event-1", "running")
        )
    );
    drop(stream);
    state.finish_stream.add_permits(1);

    for (cursor, expected) in [
        (
            "event-1",
            format!(
                "id: event-2\nevent: status\ndata: {}\n\n",
                status_event("event-2", "completed")
            ),
        ),
        (
            "old-event",
            "event: gap\ndata: {\"earliest_event_id\":\"event-1\"}\n\n".to_owned(),
        ),
    ] {
        let response = open_events()
            .header("last-event-id", cursor)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let request_id = response.headers()["x-request-id"]
            .to_str()
            .unwrap()
            .to_owned();
        read_requests.push((request_id, "/events/core.task-1", StatusCode::OK));
        assert_eq!(response.text().await.unwrap(), expected);
    }

    for (request_id, method, path, status, price) in submission_requests
        .into_iter()
        .map(|id| (id, "POST", "/tasks", StatusCode::ACCEPTED, Some(0.01)))
        .chain(
            read_requests
                .into_iter()
                .map(|(id, path, status)| (id, "GET", path, status, None)),
        )
    {
        let usage = time::timeout(Duration::from_secs(5), async {
            loop {
                let recorded = sqlx::query_as::<
                    _,
                    (
                        String,
                        String,
                        String,
                        i32,
                        Option<f64>,
                        Option<i64>,
                        Option<String>,
                    ),
                >(
                    "SELECT service_name, http_method, endpoint_path, status_code,
                            estimated_cost::double precision, total_tokens, task_id
                     FROM usage_events WHERE request_id = $1",
                )
                .bind(&request_id)
                .fetch_optional(store.pool())
                .await
                .unwrap();
                if let Some(usage) = recorded {
                    break usage;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("task request usage");
        assert_eq!(
            usage,
            (
                service.clone(),
                method.into(),
                path.into(),
                i32::from(status.as_u16()),
                price,
                None,
                (method == "POST").then(|| TASK_ID.to_owned())
            )
        );
    }
    check_scoped_usage(
        client,
        proxy_url,
        store,
        project_id,
        &service,
        &other_task_service,
        &key.raw_key,
    )
    .await;
    sdk_server.abort();
    let disabled = store
        .patch_service(
            &service,
            serde_json::from_value(json!({"enabled":false,"access":{"relayna_tasks":false}}))
                .unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert!(!disabled.access.is_conversation_service());
    assert!(serde_json::to_value(disabled.access)
        .unwrap()
        .get("relayna_tasks")
        .is_none());
}

async fn check_interactions(
    client: &reqwest::Client,
    proxy: &str,
    service: &str,
    other_service: &str,
    key: &VirtualKeyMaterial,
    ungranted: &VirtualKeyMaterial,
    state: &MockSdk,
) {
    let task = format!("{service}~local");
    let global = format!("{proxy}/v1/tasks/{task}");
    let registered = format!("{proxy}/services/{service}/tasks");
    let post = |base: &str| client.post(format!("{base}/interactions"));
    let send = |base: &str| post(base).bearer_auth(&key.raw_key);
    let mut missing_revision = message();
    missing_revision
        .as_object_mut()
        .unwrap()
        .remove("expected_revision");
    let mut invalid_restore = restore();
    invalid_restore["input"]["content_revision"] = json!(0);
    let mut oversized = interaction();
    oversized["input"]["language"] = json!("x".repeat(1024));
    for (request, expected) in [
        (
            send(&global).json(&missing_revision),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            send(&format!("{registered}/{task}")).json(&invalid_restore),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (post(&global).json(&interaction()), StatusCode::UNAUTHORIZED),
        (
            post(&global)
                .bearer_auth(&ungranted.raw_key)
                .json(&interaction()),
            StatusCode::FORBIDDEN,
        ),
        (
            send(&format!("{proxy}/v1/tasks/{other_service}~local")).json(&interaction()),
            StatusCode::FORBIDDEN,
        ),
        (
            send(&global).header("content-type", "application/json"),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            send(&global).body(interaction().to_string()),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            send(&global).json(&json!({"action":"pause"})),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            send(&format!("{registered}/local")).json(&json!({
                "interaction_id":"i-1","action":"approve","input":{"approved":true}
            })),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            send(&global).json(&oversized),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), expected);
        if expected == StatusCode::UNPROCESSABLE_ENTITY {
            assert_eq!(
                response.json::<Value>().await.unwrap()["error"]["code"],
                "invalid_task_interaction"
            );
        }
    }
    assert_eq!(state.requests.load(Ordering::SeqCst), 0);

    // Both aliases pass the exact ID and body to the same SDK, even on retries.
    for (base, id) in [
        (format!("{registered}/local"), "local"),
        (global.clone(), task.as_str()),
        (format!("{registered}/{task}"), task.as_str()),
    ] {
        let response = send(&base)
            .header("accept-encoding", "gzip")
            .header("api-key", "untrusted")
            .header("cookie", "untrusted")
            .header("x-access-token", "untrusted")
            .header("x-relayna-worker-token", "untrusted")
            .header("x-relayna-task-service", other_service)
            .header("x-relayna-service", other_service)
            .header("x-relayna-key-id", "untrusted")
            .header("x-relayna-project-id", "untrusted-project")
            .header("x-relayna-task-id", "untrusted")
            .header("x-relayna-run-id", "untrusted")
            .json(&interaction())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"task_id":id,"interaction_id":"i-1","status":"received","offset":17})
        );
    }
    // A retry via the other alias is still a separately priced HTTP request.
    for command in [message(), restore()] {
        for base in [&global, &format!("{registered}/{task}")] {
            let response = send(base).json(&command).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::ACCEPTED);
            assert_eq!(
                response.json::<Value>().await.unwrap()["interaction_id"],
                command["interaction_id"]
            );
        }
    }
    let mut stale = restore();
    stale["expected_revision"] = json!(1);
    let rejected = send(&global).json(&stale).send().await.unwrap();
    assert_eq!(rejected.status(), StatusCode::CONFLICT);
    let mut changed = interaction();
    changed["input"]["language"] = json!("th");
    let conflict = send(&global).json(&changed).send().await.unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert_eq!(
        conflict.json::<Value>().await.unwrap()["detail"],
        "interaction conflict"
    );
    changed["action"] = json!("unknown_action");
    let invalid = send(&global).json(&changed).send().await.unwrap();
    assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        invalid.json::<Value>().await.unwrap()["detail"],
        "unknown action"
    );

    for (base, id, count) in [
        (global, task.as_str(), 6),
        (format!("{registered}/local"), "local", 1),
    ] {
        let usage = time::timeout(Duration::from_secs(5), async {
            loop {
                let response = client
                    .get(format!("{base}/usage"))
                    .bearer_auth(&key.raw_key)
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let usage = response.json::<TaskUsage>().await.unwrap();
                if usage.request_count >= count {
                    break usage;
                }
                time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("interaction receipts in the task ledger");
        assert_eq!(usage.request_count, count);
        assert_eq!(usage.service, service);
        assert_eq!(usage.task_id, id);
        for event in usage.observations {
            assert_eq!(event.status_code, 202);
            assert_eq!(event.http_method.as_deref(), Some("POST"));
            assert_eq!(
                event.endpoint_path,
                Some(format!("/tasks/{id}/interactions"))
            );
            assert_eq!(event.estimated_cost_usd, Some(0.02));
            assert_eq!(event.run_id, None);
            assert_eq!(event.total_tokens, None);
        }
    }
}

pub(super) async fn check_revision_usage(
    client: &reqwest::Client,
    proxy: &str,
    store: &PostgresStore,
    project_id: Uuid,
) {
    let (_, sdk_server, service, legacy) = registered_sdk(store).await;
    let key = task_key(store, project_id, vec![service.clone()], false).await;
    let (service, legacy) = (service.as_str(), legacy.as_str());
    let service_url =
        |name: &str, id: &str| format!("{proxy}/services/{name}/tasks/{id}/revisions/usage");
    let global_url = |name: &str| format!("{proxy}/v1/tasks/{name}~local/revisions/usage");
    let read = |id: &str| {
        client
            .get(service_url(service, id))
            .bearer_auth(&key.raw_key)
    };
    let legacy_key = task_key(store, project_id, vec![legacy.into()], false).await;
    let limited = create_key(
        store,
        project_id,
        KeyPolicyPatch {
            allowed_routes: Some(vec!["/services/*".into()]),
            allowed_providers: Some(vec!["internal-service".into()]),
            allowed_services: Some(vec![service.into()]),
            max_response_body_bytes: Some(Some(32)),
            ..Default::default()
        },
    )
    .await;
    for (request, status) in [
        (
            client
                .get(global_url(legacy))
                .bearer_auth(&legacy_key.raw_key),
            StatusCode::NOT_FOUND,
        ),
        (
            client
                .get(service_url(legacy, "local"))
                .bearer_auth(&legacy_key.raw_key),
            StatusCode::NOT_FOUND,
        ),
        (
            client
                .get(global_url(service))
                .bearer_auth(&legacy_key.raw_key),
            StatusCode::FORBIDDEN,
        ),
        (
            client
                .get(global_url(service))
                .bearer_auth(&limited.raw_key),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
        (
            client.post(global_url(service)).bearer_auth(&key.raw_key),
            StatusCode::NOT_FOUND,
        ),
        (
            read("local").json(&json!({"latency_ms":1})),
            StatusCode::NOT_FOUND,
        ),
        (read("missing"), StatusCode::NOT_FOUND),
        (read("wrong"), StatusCode::BAD_GATEWAY),
        (read("oversized"), StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), status, "{}", response.url().path());
    }
    let first = json!({"content_revision":1,"latency_ms":2,"input_tokens":11,"output_tokens":0,
        "estimated_cost_usd":0.03,"model":"vendor/model-1:small"});
    let second = json!({"content_revision":2,"latency_ms":0,"reused_segments":1});
    for (url, task) in [
        (service_url(service, "local"), "local".to_owned()),
        (global_url(service), format!("{service}~local")),
    ] {
        let response = client
            .get(url)
            .bearer_auth(&key.raw_key)
            .query(&[("after", "last"), ("input_tokens", "999")])
            .header("last-event-id", "last")
            .header("x-relayna-task-id", "untrusted")
            .header("cookie", "untrusted")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "private, no-store");
        let id = response.headers()["x-request-id"]
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"task_id":task,
            "revisions":[first,second],"history_truncated":false})
        );
        // Even with fixed endpoint pricing, a projection adds just one unpriced read.
        time::timeout(Duration::from_secs(5), async {
            loop {
                let rows = sqlx::query_as::<_, (bool,)>(
                    "SELECT estimated_cost IS NULL AND total_tokens IS NULL AND task_id IS NULL
                     FROM usage_events WHERE request_id = $1",
                )
                .bind(&id)
                .fetch_all(store.pool())
                .await
                .unwrap();
                if !rows.is_empty() {
                    assert_eq!(rows, [(true,)]);
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("revision read usage");
    }
    for (task, rows, truncated) in [("empty", json!([]), false), ("gap", json!([first]), true)] {
        let result = read(task)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(
            result,
            json!({"task_id":task,"revisions":rows,"history_truncated":truncated})
        );
    }
    sdk_server.abort();
}

async fn check_conversation_replay(
    client: &reqwest::Client,
    proxy: &str,
    service: &str,
    key: &VirtualKeyMaterial,
    no_stream: &VirtualKeyMaterial,
    ungranted: &VirtualKeyMaterial,
) {
    let task = format!("{service}~local");
    let global = format!("{proxy}/v1/tasks/{task}");
    let registered = format!("{proxy}/services/{service}");
    let [partial, snapshot] = conversation_events(&task);
    for (status, history, events) in [
        (
            global.clone(),
            format!("{global}/history"),
            format!("{global}/events"),
        ),
        (
            format!("{registered}/status/{task}"),
            format!("{registered}/history/{task}"),
            format!("{registered}/events/{task}"),
        ),
    ] {
        for (url, expected) in [
            (status, json!({"task_id":task,"event":snapshot})),
            (
                format!("{history}?after=cursor-6"),
                json!({"task_id":task,"count":2,"events":[partial,snapshot]}),
            ),
        ] {
            let response = client
                .get(url)
                .bearer_auth(&no_stream.raw_key)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.json::<Value>().await.unwrap(), expected);
        }
        let replay = |key: &VirtualKeyMaterial| {
            client
                .get(&events)
                .bearer_auth(&key.raw_key)
                .header("Last-Event-ID", "cursor-6")
        };
        for denied in [no_stream, ungranted] {
            assert_eq!(
                replay(denied).send().await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
        }
        let response = replay(key).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        let expected = format!(
            "id: cursor-7\nevent: status\ndata: {partial}\n\nid: cursor-8\nevent: status\ndata: {snapshot}\n\n"
        );
        assert_eq!(response.text().await.unwrap(), expected);
    }
    let cancel = client
        .post(format!("{global}/cancel"))
        .bearer_auth(&key.raw_key)
        .send()
        .await
        .unwrap();
    assert_eq!(cancel.status(), StatusCode::ACCEPTED);
    assert_eq!(
        cancel.json::<Value>().await.unwrap(),
        json!({"task_id":task})
    );
}

async fn check_scoped_usage(
    client: &reqwest::Client,
    proxy_url: &str,
    store: &PostgresStore,
    project_id: Uuid,
    service: &str,
    other_service: &str,
    task_key_raw: &str,
) {
    let inference_key = create_key(
        store,
        project_id,
        KeyPolicyPatch {
            allowed_routes: Some(vec!["/v1/chat/completions".into()]),
            allowed_providers: Some(vec!["litellm".into()]),
            allowed_models: Some(vec!["coverage-model".into()]),
            allowed_services: Some(vec![service.into()]),
            ..KeyPolicyPatch::default()
        },
    )
    .await;
    for (worker_token, requested_service) in [
        ("worker-secret", service),
        ("worker-secret", other_service),
        ("public-header", service),
    ] {
        let response = client
            .post(format!("{proxy_url}/v1/chat/completions"))
            .bearer_auth(&inference_key.raw_key)
            .header("x-relayna-worker-token", worker_token)
            .header("x-relayna-task-service", requested_service)
            .header("x-relayna-task-id", TASK_ID)
            .header("x-relayna-run-id", "attempt-1")
            .header(
                "traceparent",
                "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            )
            .json(&json!({"model":"coverage-model","messages":[]}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.bytes().await.unwrap();
    }
    let usage_url = |service| format!("{proxy_url}/services/{service}/tasks/{TASK_ID}/usage");
    let usage = time::timeout(Duration::from_secs(5), async {
        loop {
            let response = client
                .get(usage_url(service))
                .bearer_auth(task_key_raw)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()["cache-control"], "private, no-store");
            let usage = response.json::<TaskUsage>().await.unwrap();
            if usage.request_count >= 5 {
                break usage;
            }
            time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("scoped task observations should be recorded");
    assert_eq!(usage.service, service);
    assert_eq!(usage.task_id, TASK_ID);
    assert_eq!(usage.request_count, 5); // Two submissions, two cancellations, one scoped inference.
    assert_eq!(
        (usage.input_tokens, usage.output_tokens, usage.total_tokens),
        (2, 3, 5)
    );
    assert!(!usage.truncated);
    assert_eq!(usage.observations.len(), 5);
    let inference = usage
        .observations
        .iter()
        .find(|event| event.total_tokens == Some(5))
        .unwrap();
    assert_eq!(inference.run_id.as_deref(), Some("attempt-1"));
    assert_eq!(
        inference.trace_id.as_deref(),
        Some("4bf92f3577b34da6a3ce929d0e0e4736")
    );

    let admin_events = store
        .usage_events(UsageQuery {
            service: Some(service.into()),
            task_id: Some(TASK_ID.into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(admin_events.rows.len(), 5);
    assert!(admin_events
        .rows
        .iter()
        .any(|event| event.request_id == inference.request_id));

    let other_key = task_key(store, project_id, vec![other_service.into()], false).await;
    let response = client
        .get(usage_url(other_service))
        .bearer_auth(&other_key.raw_key)
        .query(&[("service", service)])
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let empty = response.json::<TaskUsage>().await.unwrap();
    assert_eq!(empty.service, other_service);
    assert_eq!(empty.request_count, 0);
    assert!(empty.observations.is_empty());
}
