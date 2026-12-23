//! Full proxy/control-plane regressions. Requires DATABASE_URL and REDIS_URL;
//! uses an isolated PostgreSQL database (test role needs CREATEDB) and unique Redis keys, never shared data.
use axum::{body::Body, http::StatusCode, response::IntoResponse, routing::post, Json, Router};
use gateway_core::{
    traffic::{TrafficQuery, TrafficStore},
    AdminKeyStore, AdminPolicyLayerStore, AdminPolicyLayerUpsert, AdminProjectStore,
    AdminProviderConfigStore, AdminServiceStore, OperatorTokenMaterial, OperatorTokenStore,
    PolicyLayerKind, ProjectCreateRequest, VirtualKeyMaterial,
};
use gateway_store::PostgresStore;
use gateway_time::Timestamp;
use serde_json::{json, Value};
use std::{
    process::{Child, Command, Stdio},
    time::Duration,
};
use uuid::Uuid;

struct GatewayProcess(Child);
impl Drop for GatewayProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[path = "fixtures/isolated_database.rs"]
mod isolated_database;
use isolated_database::TestDatabase;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn upstream(Json(body): Json<Value>) -> axum::response::Response {
    if body["model"] == "fail" {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"upstream": "busy"})),
        )
            .into_response();
    }
    if body["model"] == "stream" {
        let stream = futures_util::stream::unfold(0, |step| async move {
            match step {
                0 => Some((
                    Ok::<_, std::io::Error>(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n",
                    ),
                    1,
                )),
                1 => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    Some((
                        Err(std::io::Error::other("synthetic upstream interruption")),
                        2,
                    ))
                }
                _ => None,
            }
        });
        return (
            [("content-type", "text/event-stream")],
            Body::from_stream(stream),
        )
            .into_response();
    }
    Json(json!({"ok":true,"choices":[{"message":{"role":"assistant","content":"test@example.invalid"}}]})).into_response()
}

async fn register_service(store: &PostgresStore, upstream: &str) -> VirtualKeyMaterial {
    let project = store
        .create_project(ProjectCreateRequest {
            name: "warehouse".into(),
        })
        .await
        .unwrap();
    store
        .upsert_policy_layer(AdminPolicyLayerUpsert {
            kind: PolicyLayerKind::Project,
            scope_id: Some(project.id.to_string()),
            policy: Default::default(),
            guardrail_policy: Default::default(),
        })
        .await
        .unwrap();
    store.create_service(serde_json::from_value(json!({
        "name":"orders", "project_id":project.id, "route_pattern":"/services/orders/*",
        "upstream_base_url":upstream,"credential":Uuid::new_v4().to_string(),"allowed_methods":["POST"],"cost_mode":"none"
    })).unwrap()).await.unwrap();
    let key = VirtualKeyMaterial::generate().unwrap();
    store.create_admin_key(serde_json::from_value(json!({
        "owner_type":"project","project_id":project.id,"service_names":["orders"],
        "guardrail_policy":{"optional_guardrails":["pii-redact"]},
        "policy":{"allowed_routes":["/services/*"],"allowed_providers":["internal-service"], "allowed_services":["orders"]}
    })).unwrap(),&key).await.unwrap();
    key
}

async fn log_parts(
    store: &PostgresStore,
    id: Uuid,
) -> (String, Option<Value>, String, Option<Value>) {
    for _ in 0..100 {
        type Preview = Option<sqlx::types::Json<Value>>;
        let result = sqlx::query_as::<_, (String, Preview, String, Preview)>(
            "SELECT a.state,a.preview,b.state,b.preview
             FROM request_log_parts a JOIN request_log_parts b ON a.traffic_id=b.traffic_id
             WHERE a.traffic_id=$1 AND a.side='request' AND b.side='response'",
        )
        .bind(id)
        .fetch_optional(store.pool())
        .await
        .unwrap();
        if let Some((a, request, b, response)) = result {
            return (a, request.map(|v| v.0), b, response.map(|v| v.0));
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("asynchronous request log did not finish")
}

async fn exercise_log_policy(
    store: &PostgresStore,
    client: &reqwest::Client,
    proxy: &str,
    control: &str,
    operator: &OperatorTokenMaterial,
    service: &VirtualKeyMaterial,
    llm: &VirtualKeyMaterial,
) {
    let endpoint = format!("{proxy}/services/orders/run");
    let settings = format!("{control}/admin-ui/admin/request-logs/settings");
    let mut version: Value = client
        .get(&settings)
        .bearer_auth(&operator.raw_token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(version["settings"]["enabled"], true);
    assert_eq!(version["settings"]["retain_originals"], false);
    // Only count the body approved for forwarding, even when a guardrail
    // changes its length and strips the caller's guardrail selection.
    let guarded = client
        .post(&endpoint)
        .bearer_auth(&service.raw_key)
        .header("x-request-id", "service-guarded")
        .json(&json!({"input":"synthetic@example.invalid","guardrails":["pii-redact"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(guarded.json::<Value>().await.unwrap()["state"], "received");
    let guarded = saved(store, "service-guarded").await;
    let expected = json!({"input":"[EMAIL_1]"});
    let (_, preview, _, _) = log_parts(store, guarded.id).await;
    assert_eq!(preview, Some(expected.clone()));
    let captured = sqlx::query_scalar::<_, i64>(
        "SELECT source_bytes FROM request_log_parts WHERE traffic_id=$1 AND side='request'",
    )
    .bind(guarded.id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(
        captured,
        serde_json::to_vec(&expected).unwrap().len() as i64
    );
    for id in ["service-on", "service-off", "service-request-only"] {
        if id != "service-on" {
            version["settings"]["services"]["orders"] =
                json!({"request":id=="service-request-only","response":false});
            version["settings"]["providers"]["litellm"] = json!({"request":false,"response":false});
            version = client
                .put(&settings)
                .bearer_auth(&operator.raw_token)
                .json(&json!({"revision":version["revision"],"settings":version["settings"]}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
        }
        let body = json!({"item":"box","email":"qa@example.invalid","password":Uuid::new_v4().to_string()});
        let response = client
            .post(&endpoint)
            .bearer_auth(&service.raw_key)
            .header("x-request-id", id)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let value = response.json::<Value>().await.unwrap();
        assert_eq!(value["state"], "received");
        let row = saved(store, id).await;
        assert_eq!(row.service.as_deref(), Some("orders"));
        let (a, request, b, response) = log_parts(store, row.id).await;
        if id == "service-off" {
            assert_eq!(a, "disabled");
            assert!(request.is_none());
        } else {
            assert_eq!(a, "redacted");
            assert_eq!(request.unwrap(), json!({"item":"box","email":"[EMAIL_1]"}));
        }
        if id == "service-on" {
            assert_eq!(b, "redacted");
            assert_eq!(
                response.unwrap(),
                json!({"state":"received","contact":"[EMAIL_1]"})
            );
        } else {
            assert_eq!(b, "disabled");
            assert!(response.is_none());
        }
    }
    let response = client
        .post(format!("{proxy}/v1/chat/completions"))
        .bearer_auth(&llm.raw_key)
        .header("x-request-id", "llm-off")
        .json(&json!({"model":"ok","messages":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let _ = response.bytes().await.unwrap();
    let row = saved(store, "llm-off").await;
    assert_eq!(
        log_parts(store, row.id).await,
        ("disabled".into(), None, "disabled".into(), None)
    );
    let connection = row.connection_id.expect("actual saved LiteLLM connection");
    version["settings"]["providers"] = json!({});
    version["settings"]["connections"][connection.to_string()] = json!({"request":false});
    client
        .put(&settings)
        .bearer_auth(&operator.raw_token)
        .json(&json!({"revision":version["revision"],"settings":version["settings"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let response = client
        .post(format!("{proxy}/v1/chat/completions"))
        .bearer_auth(&llm.raw_key)
        .header("x-request-id", "connection-off")
        .json(&json!({"model":"ok","messages":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let _ = response.bytes().await.unwrap();
    let row = saved(store, "connection-off").await;
    assert_eq!(row.connection_id, Some(connection));
    let (a, request, b, response) = log_parts(store, row.id).await;
    assert_eq!(a, "disabled");
    assert!(request.is_none());
    assert_eq!(b, "redacted");
    assert!(response.is_some());
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM request_log_parts p JOIN request_traffic t ON t.id=p.traffic_id
       WHERE t.request_id IN ('missing-auth','unknown-route')"
        )
        .fetch_one(store.pool())
        .await
        .unwrap(),
        0
    );
}

async fn saved(store: &PostgresStore, id: &str) -> gateway_core::traffic::TrafficRequest {
    for _ in 0..80 {
        let rows = store
            .traffic_history(TrafficQuery {
                request_id: Some(id.into()),
                ..Default::default()
            })
            .await
            .unwrap();
        if let Some(row) = rows.into_iter().next() {
            return row;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("missing diagnostic {id}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_proxy_captures_early_failures_attempts_stream_abort_and_recording_errors() {
    let (Ok(database), Ok(redis_url)) = (std::env::var("DATABASE_URL"), std::env::var("REDIS_URL"))
    else {
        eprintln!("skipping traffic integration: DATABASE_URL and REDIS_URL are required");
        return;
    };
    let admin_pool = sqlx::PgPool::connect(&database).await.unwrap();
    let schema = format!("traffic_{}", Uuid::new_v4().simple());
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {schema}")))
        .execute(&admin_pool)
        .await
        .unwrap();
    let _database_cleanup = TestDatabase {
        url: database.clone(),
        name: schema.clone(),
    };
    let mut database_url = url::Url::parse(&database).unwrap();
    database_url.set_path(&format!("/{schema}"));
    let store = PostgresStore::connect(database_url.as_str()).await.unwrap();
    store
        .upsert_policy_layer(AdminPolicyLayerUpsert {
            kind: PolicyLayerKind::Global,
            scope_id: None,
            policy: Default::default(),
            guardrail_policy: Default::default(),
        })
        .await
        .unwrap();
    let operator = OperatorTokenMaterial::generate().unwrap();
    store.bootstrap_operator_token(&operator).await.unwrap();
    let key = gateway_core::VirtualKeyMaterial::generate().unwrap();
    let key_record = store.create_admin_key(serde_json::from_value(json!({
        "owner_type":"individual", "expires_at":null, "preset":"developer",
        "policy":{"allowed_routes":["/v1/chat/completions"], "allowed_models":[], "allow_streaming":true}
    })).unwrap(), &key).await.unwrap();
    let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_url = format!("http://{}", upstream_listener.local_addr().unwrap());
    let service_key = register_service(&store, &upstream_url).await;
    store
        .create_provider_config(
            serde_json::from_value(json!({
                "name":"saved-test-connection","provider":"litellm","base_url":upstream_url,
                "credential":Uuid::new_v4().to_string()
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let upstream_task = tokio::spawn(async move {
        axum::serve(
            upstream_listener,
            Router::new().route("/v1/chat/completions", post(upstream))
                .fallback(post(|Json(body):Json<Value>| async move {
                    Json(json!({"state":"received","contact":body["email"],"authorization":body["password"]}))
                })),
        )
        .await
        .unwrap();
    });
    let proxy_port = free_port();
    let control_port = free_port();
    let log_path = std::env::temp_dir().join(format!("{schema}.log"));
    let log = std::fs::File::create(&log_path).unwrap();
    let mut process = GatewayProcess(
        Command::new(env!("CARGO_BIN_EXE_gateway-api"))
            .env("DATABASE_URL", database_url.as_str())
            .env("REDIS_URL", &redis_url)
            .env("GATEWAY_BIND_ADDR", format!("127.0.0.1:{proxy_port}"))
            .env(
                "GATEWAY_CONTROL_BIND_ADDR",
                format!("127.0.0.1:{control_port}"),
            )
            .env("LITELLM_BASE_URL", upstream_url)
            .env("LITELLM_SERVICE_KEY", "traffic-test-provider-credential")
            .env("ENTRA_AUTH_ENABLED", "false")
            .env("APIGEE_TRUSTED_HEADER_ENABLED", "false")
            .env("GATEWAY_MAX_INFLIGHT_BUFFER_BYTES", "128")
            .env("LOG_LEVEL", "info")
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap(),
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .unwrap();
    let control = format!("http://127.0.0.1:{control_port}");
    let proxy = format!("http://127.0.0.1:{proxy_port}");
    let mut ready = false;
    for _ in 0..100 {
        if client
            .get(format!("{control}/admin-ui/healthz"))
            .send()
            .await
            .is_ok()
            && tokio::net::TcpStream::connect(("127.0.0.1", proxy_port))
                .await
                .is_ok()
        {
            ready = true;
            break;
        }
        if process.0.try_wait().unwrap().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        ready,
        "gateway did not start: {}",
        std::fs::read_to_string(&log_path).unwrap()
    );
    for path in ["live", "history"] {
        assert_eq!(
            client
                .get(format!("{control}/admin-ui/admin/traffic/{path}"))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
    }
    let response = client
        .post(format!("{proxy}/v1/chat/completions?token=hidden-query"))
        .header("x-request-id", "missing-auth")
        .body("hidden-request-body")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
    assert_eq!(response.headers()["x-request-id"], "missing-auth");
    let row = saved(&store, "missing-auth").await;
    assert!(row.key_id.is_none());
    assert_eq!(row.attempts, 0);
    assert_eq!(row.timeline[0].stage, "received");
    assert_eq!(
        row.diagnostics.failure_stage.as_deref(),
        Some("authentication")
    );
    assert!(!serde_json::to_string(&row).unwrap().contains("hidden-"));
    let response = client
        .get(format!("{proxy}/unknown/secret-path"))
        .header("x-request-id", "unknown-route")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
    let row = saved(&store, "unknown-route").await;
    assert!(row.endpoint.is_none());
    assert!(row.key_id.is_none());
    assert_eq!(row.diagnostics.failure_stage.as_deref(), Some("routing"));
    for (id, model, expected) in [
        ("success", "ok", 200),
        ("success-reused", "ok", 200),
        ("upstream-503", "fail", 503),
        ("stream-abort", "stream", 200),
    ] {
        let response = client
            .post(format!("{proxy}/v1/chat/completions"))
            .bearer_auth(&key.raw_key)
            .header("x-request-id", id)
            .json(&json!({"model":model, "stream":model=="stream", "messages":[]}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{id}");
        if id == "upstream-503" {
            assert_eq!(
                response.json::<Value>().await.unwrap(),
                json!({"upstream":"busy"})
            );
        } else {
            let _ = response.bytes().await;
        }
        let row = saved(&store, id).await;
        if id == "success" || id == "stream-abort" {
            let (a, request, b, response) = log_parts(&store, row.id).await;
            assert_eq!(a, "redacted");
            assert_eq!(request.unwrap()["model"], model);
            if id == "success" {
                assert_eq!(b, "redacted");
                assert_eq!(
                    response.unwrap()["choices"][0]["message"]["content"],
                    "[EMAIL_1]"
                );
            } else {
                assert_eq!(b, "partial");
                assert_eq!(response.unwrap()["text"], "hello");
            }
            assert_eq!(
                sqlx::query_scalar::<_, i64>("SELECT count(*) FROM request_log_originals")
                    .fetch_one(store.pool())
                    .await
                    .unwrap(),
                0
            );
        }
        assert_eq!(row.attempts, 1);
        assert_eq!(row.client_status, Some(expected));
        assert_eq!(row.diagnostics.traffic_id, Some(row.id));
        assert!(row.debug_bundle.is_some());
        assert_eq!(row.usage.as_ref().unwrap().model.as_deref(), Some(model));
        assert_eq!(row.upstream_timings.len(), 1);
        let timing = &row.upstream_timings[0];
        assert_eq!(timing.dns_status, "ip_literal");
        assert_eq!(timing.dns_us, None);
        assert_eq!(timing.tls_handshake_us, None);
        assert_eq!(timing.upstream_status, Some(expected));
        assert!(timing.response_headers_ms.is_some());
        assert!(timing.first_body_byte_ms.is_some());
        assert!(timing.total_ms >= timing.response_headers_ms);
        if id == "success" {
            assert_eq!(timing.connection_reused, Some(false));
            assert!(timing.tcp_connect_us.is_some());
        }
        if id == "success-reused" {
            assert_eq!(timing.connection_reused, Some(true));
            assert_eq!(timing.tcp_connect_us, None);
        }
        if id == "stream-abort" {
            assert!(timing.first_token_ms.is_some());
        } else {
            assert!(timing.first_token_ms.is_none());
        }
        let stored_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT (diagnostics->>'traffic_id')::uuid FROM usage_events WHERE request_id = $1",
        )
        .bind(id)
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(stored_id, Some(row.id));
        // Exact lookup remains available outside the normal 24h history window.
        let mut older = row.clone();
        older.started_at = row.started_at - time::Duration::days(2);
        store.insert_traffic(&older).await.unwrap();
        sqlx::query("UPDATE request_traffic SET started_at=$1 WHERE id=$2")
            .bind(older.started_at)
            .bind(row.id)
            .execute(store.pool())
            .await
            .unwrap();
        let exact = client
            .get(format!(
                "{control}/admin-ui/admin/traffic/history?id={}",
                row.id
            ))
            .bearer_auth(&operator.raw_token)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(exact.as_array().unwrap().len(), 1);
        assert_eq!(exact[0]["id"], row.id.to_string());

        assert!(row
            .timeline
            .iter()
            .any(|step| step.stage == "upstream_connected"));
        if id == "upstream-503" {
            assert_eq!(row.diagnostics.failure_source.as_deref(), Some("upstream"));
        }
        if id == "stream-abort" {
            assert_eq!(
                row.diagnostics.outcome.as_deref(),
                Some("stream_interrupted")
            );
            let (status, diagnostics): (String, sqlx::types::Json<Value>) = sqlx::query_as(
                "SELECT status, diagnostics FROM usage_events WHERE request_id = 'stream-abort'",
            )
            .fetch_one(store.pool())
            .await
            .unwrap();
            assert_eq!(status, "failure");
            assert_eq!(diagnostics.0["outcome"], "stream_interrupted");
        }
    }
    exercise_log_policy(
        &store,
        &client,
        &proxy,
        &control,
        &operator,
        &service_key,
        &key,
    )
    .await;
    let response = client
        .post(format!("{proxy}/v1/chat/completions"))
        .bearer_auth(&key.raw_key)
        .header("x-request-id", "body-capacity")
        .json(&json!({"model":"ok", "messages":["x".repeat(512)]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    let _ = response.bytes().await;
    let row = saved(&store, "body-capacity").await;
    assert_eq!(
        row.diagnostics.failure_code.as_deref(),
        Some("gateway_overloaded")
    );
    assert_eq!(
        row.diagnostics.failure_stage.as_deref(),
        Some("body_admission")
    );
    // Corrupt only this test key's rate counter to force a real Redis operation
    // failure without stopping a shared dependency or affecting other keys.
    let mut redis = redis::Client::open(redis_url.as_str())
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    // Authentication can cross a minute boundary before the rate check. Cover
    // both buckets so this failure injection does not depend on wall-clock timing.
    let now = Timestamp::now();
    let rate_keys = [now, now + time::Duration::minutes(1)]
        .map(|time| gateway_core::rate_limits::request_rate_limit_key(key_record.id, time));
    for rate_key in &rate_keys {
        redis::cmd("SET")
            .arg(rate_key)
            .arg("not-an-integer")
            .arg("EX")
            .arg(120)
            .query_async::<()>(&mut redis)
            .await
            .unwrap();
    }
    let response = client
        .post(format!("{proxy}/v1/chat/completions"))
        .bearer_auth(&key.raw_key)
        .header("x-request-id", "control-state-failure")
        .json(&json!({"model":"ok"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    let _ = response.bytes().await;
    let row = saved(&store, "control-state-failure").await;
    assert_eq!(row.attempts, 0);
    assert_eq!(
        row.diagnostics.failure_code.as_deref(),
        Some("control_state_unavailable")
    );
    assert_eq!(row.diagnostics.failure_stage.as_deref(), Some("rate_limit"));
    redis::cmd("DEL")
        .arg(rate_keys.as_slice())
        .query_async::<()>(&mut redis)
        .await
        .unwrap();
    let history = client.get(format!("{control}/admin-ui/admin/traffic/history?status=503&failure_code=control_state_unavailable"))
        .bearer_auth(&operator.raw_token).send().await.unwrap().json::<Value>().await.unwrap();
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert_eq!(
        client
            .get(format!(
                "{control}/admin-ui/admin/traffic/history?limit=201"
            ))
            .bearer_auth(&operator.raw_token)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    // Exercise every saved-history filter through the real admin API and PostgreSQL.
    // A bounded historical window isolates these fixtures from the live requests above.
    let start = "2020-01-01T00:00:00Z".parse::<Timestamp>().unwrap();
    let project_id = Uuid::new_v4();
    let fixture_key = Uuid::new_v4();
    let mut fixtures = Vec::new();
    for variant in 0..9 {
        let mut record = row.clone();
        record.id = Uuid::new_v4();
        record.request_id = if variant == 1 {
            "filter-matrix-extra"
        } else {
            "filter-matrix"
        }
        .into();
        record.service = Some(
            if variant == 2 {
                "other-service"
            } else {
                "filter-service"
            }
            .into(),
        );
        record.project_id = Some(if variant == 3 {
            Uuid::new_v4()
        } else {
            project_id
        });
        record.key_id = Some(if variant == 4 {
            Uuid::new_v4()
        } else {
            fixture_key
        });
        record.client_status = Some(if variant == 5 { 200 } else { 503 });
        record.diagnostics.failure_code = if variant == 6 {
            None
        } else {
            Some("control_state_unavailable".into())
        };
        record.started_at = start
            + time::Duration::seconds(match variant {
                7 => -1,
                8 => 1,
                _ => 0,
            });
        store.insert_traffic(&record).await.unwrap();
        fixtures.push(record);
    }
    let query_history = |filters: Vec<(String, String)>| {
        client
            .get(format!("{control}/admin-ui/admin/traffic/history"))
            .bearer_auth(&operator.raw_token)
            .query(&filters)
    };
    let bounds = vec![
        ("from".to_owned(), start.to_rfc3339()),
        ("to".to_owned(), start.to_rfc3339()),
    ];
    let filter_cases = vec![
        ("request_id", "filter-matrix".to_owned()),
        ("service", "filter-service".to_owned()),
        ("project_id", project_id.to_string().to_uppercase()),
        ("key_id", fixture_key.to_string().to_uppercase()),
        ("status", "503".to_owned()),
        ("failure_code", "control_state_unavailable".to_owned()),
        ("failures_only", "true".to_owned()),
    ];
    for (name, value) in &filter_cases {
        let mut filters = bounds.clone();
        filters.push((name.to_string(), value.clone()));
        let response = query_history(filters).send().await.unwrap();
        assert_eq!(response.status(), 200, "{name}");
        let records: Vec<gateway_core::traffic::TrafficRequest> = response.json().await.unwrap();
        assert_eq!(records.len(), 6, "filter {name}");
    }
    let mut combined = bounds.clone();
    combined.extend(
        filter_cases
            .iter()
            .map(|(name, value)| (name.to_string(), value.clone())),
    );
    let records: Vec<gateway_core::traffic::TrafficRequest> = query_history(combined)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, fixtures[0].id);
    // Exact request IDs do not perform the live view's substring match.
    let mut no_match = bounds.clone();
    no_match.push(("request_id".into(), "matrix".into()));
    assert!(query_history(no_match)
        .send()
        .await
        .unwrap()
        .json::<Vec<Value>>()
        .await
        .unwrap()
        .is_empty());
    let boundary = (start + time::Duration::seconds(1)).to_rfc3339();
    let records: Vec<gateway_core::traffic::TrafficRequest> = query_history(vec![
        ("from".into(), boundary.clone()),
        ("to".into(), boundary),
    ])
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, fixtures[8].id);
    // Same-timestamp pagination uses the UUID tie-breaker without duplicates or omissions.
    let mut found = std::collections::HashSet::new();
    let mut cursor = None;
    loop {
        let mut filters = bounds.clone();
        filters.push(("limit".into(), "2".into()));
        if let Some(id) = cursor {
            filters.push(("before".into(), start.to_rfc3339()));
            filters.push(("before_id".into(), id));
        }
        let page: Vec<gateway_core::traffic::TrafficRequest> = query_history(filters)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if page.is_empty() {
            break;
        }
        for record in &page {
            assert!(found.insert(record.id));
        }
        cursor = Some(page.last().unwrap().id.to_string());
    }
    assert_eq!(found.len(), 7);
    for invalid in [
        vec![("project_id".into(), "invalid".into())],
        vec![("key_id".into(), "invalid".into())],
        vec![("status".into(), "600".into())],
        vec![
            ("from".into(), "2020-01-02T00:00:00Z".into()),
            ("to".into(), start.to_rfc3339()),
        ],
    ] {
        assert_eq!(query_history(invalid).send().await.unwrap().status(), 400);
    }
    // Completion-time windows include quiet sockets that began days ago, and
    // apply protocol predicates before the limit and completion cursor.
    let completed_at = Timestamp::now();
    let mut completed_ids = std::collections::HashSet::new();
    let mut long_socket = None;
    for variant in 0..6 {
        let mut record = row.clone();
        record.id = Uuid::new_v4();
        record.request_id = format!("completion-matrix-{variant}");
        record.service = Some("completion-matrix".into());
        record.started_at = completed_at - time::Duration::days(2);
        record.completed_at = if variant == 4 {
            None
        } else {
            Some(completed_at - time::Duration::minutes(if variant == 5 { 31 } else { 0 }))
        };
        record.diagnostics.protocol = Some(if variant == 3 { "http" } else { "websocket" }.into());
        if variant == 4 {
            record.diagnostics.protocol = None;
            record.diagnostics.websocket = Some(gateway_core::traffic::WebSocketDiagnostics {
                state: "closed".into(),
                ..Default::default()
            });
        }
        store.insert_traffic(&record).await.unwrap();
        if variant < 3 {
            completed_ids.insert(record.id);
        }
        if variant == 0 {
            long_socket = Some(record);
        }
    }
    let long_socket = long_socket.unwrap();
    // Existing rows do not need a bulk migration UPDATE to retain protocol
    // filtering: nullable columns fall back to their allowlisted JSON metadata.
    sqlx::query("UPDATE request_traffic SET protocol = NULL WHERE service = 'completion-matrix'")
        .execute(store.pool())
        .await
        .unwrap();
    let mut unknown = long_socket.clone();
    unknown.id = Uuid::new_v4();
    unknown.request_id = "legacy-unknown-protocol".into();
    unknown.diagnostics.protocol = None;
    unknown.diagnostics.websocket = None;
    unknown.completed_at = None;
    store.insert_traffic(&unknown).await.unwrap();
    let legacy_bounds = vec![
        (
            "from".into(),
            (completed_at - time::Duration::days(3)).to_rfc3339(),
        ),
        ("to".into(), completed_at.to_rfc3339()),
        ("service".into(), "completion-matrix".into()),
    ];
    let mut filters = legacy_bounds.clone();
    filters.push(("protocol".into(), "websocket".into()));
    assert_eq!(
        query_history(filters)
            .send()
            .await
            .unwrap()
            .json::<Vec<Value>>()
            .await
            .unwrap()
            .len(),
        5
    );
    let mut filters = legacy_bounds;
    filters.push(("protocol".into(), "unknown".into()));
    let legacy_unknown = query_history(filters)
        .send()
        .await
        .unwrap()
        .json::<Vec<Value>>()
        .await
        .unwrap();
    assert_eq!(legacy_unknown.len(), 1);
    assert_eq!(legacy_unknown[0]["id"], json!(unknown.id));
    let legacy = query_history(vec![("request_id".into(), long_socket.request_id.clone())])
        .send()
        .await
        .unwrap()
        .json::<Vec<Value>>()
        .await
        .unwrap();
    assert!(legacy.is_empty(), "released start-time default remains 24h");
    let recent = query_history(vec![
        ("request_id".into(), long_socket.request_id.clone()),
        ("time_basis".into(), "completed".into()),
    ])
    .send()
    .await
    .unwrap()
    .json::<Vec<Value>>()
    .await
    .unwrap();
    assert_eq!(
        recent.len(),
        1,
        "newly closed old WS is present in the 30m completion window"
    );
    assert_eq!(recent[0]["completed_at"], json!(completed_at));
    let mut found = std::collections::HashSet::new();
    let mut before = None;
    loop {
        let mut filters = vec![
            ("time_basis".into(), "completed".into()),
            ("service".into(), "completion-matrix".into()),
            ("protocol".into(), "websocket".into()),
            ("limit".into(), "1".into()),
        ];
        if let Some(id) = before {
            filters.push(("before".into(), completed_at.to_rfc3339()));
            filters.push(("before_id".into(), id));
        }
        let page = query_history(filters)
            .send()
            .await
            .unwrap()
            .json::<Vec<gateway_core::traffic::TrafficRequest>>()
            .await
            .unwrap();
        if page.is_empty() {
            break;
        }
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].protocol(), "websocket");
        assert!(found.insert(page[0].id));
        before = Some(page[0].id.to_string());
    }
    assert_eq!(found, completed_ids);
    for (name, value) in [("protocol", "raw"), ("time_basis", "invalid")] {
        assert_eq!(
            query_history(vec![(name.into(), value.into())])
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    // Every diagnostic destination fails independently; observe live evidence and logs.
    for table in ["usage_events", "request_debug_bundles", "request_traffic"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("ALTER TABLE {table} ADD CONSTRAINT test_recording_failure CHECK (request_id <> 'recording-failure') NOT VALID")))
            .execute(store.pool()).await.unwrap();
    }
    let runtime_before: Value = client
        .get(format!(
            "{control}/admin-ui/admin/gateway/status?instance_id={}",
            row.instance_id
        ))
        .bearer_auth(&operator.raw_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let completed_before = runtime_before["aggregate"]["totals"]["completed"]
        .as_u64()
        .unwrap();
    let _ = client
        .post(format!("{proxy}/v1/chat/completions"))
        .bearer_auth(&key.raw_key)
        .header("x-request-id", "recording-failure")
        .json(&json!({"model":"fail"}))
        .send()
        .await
        .unwrap()
        .bytes()
        .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let mut live = client
        .get(format!("{control}/admin-ui/admin/traffic/live"))
        .bearer_auth(&operator.raw_token)
        .header("last-event-id", "previous-instance:1")
        .send()
        .await
        .unwrap();
    assert_eq!(live.headers()["cache-control"], "private, no-store");
    let mut text = String::new();
    while !text.contains("\n\n") {
        text.push_str(&String::from_utf8_lossy(
            &live.chunk().await.unwrap().unwrap(),
        ));
        assert!(text.len() < 512 * 1024);
    }
    let batch: Value = serde_json::from_str(
        text.lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(batch["gap"], true);
    assert!(
        batch.get("active").is_none(),
        "legacy SSE response remains opt-in"
    );
    let failed = batch["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["request_id"] == "recording-failure")
        .unwrap();
    for destination in ["usage_events", "debug_bundles", "request_traffic"] {
        assert!(failed["recording_failures"]
            .as_array()
            .unwrap()
            .contains(&json!(destination)));
    }
    let mut metrics_finished = false;
    for _ in 0..40 {
        let status: Value = client
            .get(format!(
                "{control}/admin-ui/admin/gateway/status?instance_id={}",
                row.instance_id
            ))
            .bearer_auth(&operator.raw_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if status["aggregate"]["totals"]["completed"]
            .as_u64()
            .is_some_and(|n| n > completed_before)
        {
            metrics_finished = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        metrics_finished,
        "all diagnostic DB writes can fail without suppressing terminal runtime metrics"
    );
    let mut snapshot_feed = client
        .get(format!(
            "{control}/admin-ui/admin/traffic/live?snapshot=true&protocol=websocket&limit=1"
        ))
        .bearer_auth(&operator.raw_token)
        .send()
        .await
        .unwrap();
    assert_eq!(snapshot_feed.status(), 200);
    let mut snapshot_frame = String::new();
    while !snapshot_frame.contains("\n\n") {
        snapshot_frame.push_str(&String::from_utf8_lossy(
            &snapshot_feed.chunk().await.unwrap().unwrap(),
        ));
    }
    let snapshot: Value = serde_json::from_str(
        snapshot_frame
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap(),
    )
    .unwrap();
    assert!(snapshot["active"]["counts"]["http"].is_u64());
    assert!(snapshot["active"]["http"]["retained_bytes"].is_u64());
    assert!(snapshot["active"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["diagnostics"]["protocol"] == "websocket"));
    drop(snapshot_feed);
    assert!(!text.contains("traffic-test-provider-credential"));
    let logs = std::fs::read_to_string(&log_path).unwrap();
    assert!(logs.contains("gateway diagnostic recording failed"));
    assert!(logs.contains("recording-failure"));
    for secret in [
        "traffic-test-provider-credential",
        key.raw_key.as_str(),
        operator.raw_token.as_str(),
    ] {
        assert!(!text.contains(secret));
        assert!(!logs.contains(secret));
    }
    drop(live);
    drop(process);
    upstream_task.abort();
    store.pool().close().await;
}
