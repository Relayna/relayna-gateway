use axum::{
    body::Bytes,
    extract::OriginalUri,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{any, post},
    Json, Router,
};
use gateway_api::app;
use gateway_core::{
    admin::KeyPolicyPatch, AdminKeyCreate, AdminKeyOwnerType, AdminKeyStore, AdminOpenAiRouteStore,
    AdminPolicyLayerStore, AdminPolicyLayerUpsert, AdminProjectStore, AdminProviderConfigStore,
    AdminServiceStore, GuardrailPolicy, OpenAiRouteMode, PolicyLayerKind, ProjectCreateRequest,
    ServiceCreateRequest, VirtualKeyMaterial,
};
use gateway_proxy::{
    BodyWaitPolicy, PingoraLiteLlmConfig, PingoraUpstreamConfig, RelaynaPingoraProxy,
};
use gateway_store::{PostgresStore, RedisControlState, RedisReadiness};
use gateway_time::Timestamp;
use pingora_core::server::Server;
use serde_json::{json, Value};
use std::{
    net::TcpListener as StdTcpListener,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore, task::JoinHandle, time};
use uuid::Uuid;

#[path = "fixtures/portable_services.rs"]
mod portable_services;
#[path = "fixtures/task_service.rs"]
mod task_service;

fn unused_port() -> u16 {
    let listener = StdTcpListener::bind("127.0.0.1:0").expect("reserve local port");
    listener.local_addr().expect("local address").port()
}

struct DelayedRequestGate {
    received: AtomicUsize,
    release: Semaphore,
}

async fn mock_upstream() -> (String, JoinHandle<()>, Arc<DelayedRequestGate>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock upstream");
    let address = listener.local_addr().expect("mock upstream address");
    let delayed = Arc::new(DelayedRequestGate {
        received: AtomicUsize::new(0),
        release: Semaphore::new(0),
    });
    let delayed_handler = Arc::clone(&delayed);
    let app = Router::new()
        .route("/stream", post(|body: Bytes| async move { body }))
        .route(
            "/framing",
            post(|headers: HeaderMap, body: Bytes| async move {
                Json(json!({
                    "length": headers.get("content-length").map(|v| v.to_str().unwrap()),
                    "encoding": headers.get("transfer-encoding").map(|v| v.to_str().unwrap()),
                    "bytes": body.len(),
                    "masked": body.as_ref() == br#"{"input":"[EMAIL_1]"}"#,
                }))
            }),
        )
        .route(
            "/delayed",
            post(move |body: Bytes| {
                let gate = Arc::clone(&delayed_handler);
                async move {
                    gate.received.fetch_add(1, Ordering::SeqCst);
                    let _permit = gate.release.acquire().await.expect("release mock response");
                    body
                }
            }),
        )
        .route(
            "/large-response",
            post(|| async { Json(json!({"payload": "x".repeat(2048)})) }),
        )
        .fallback(any(
            |OriginalUri(uri): OriginalUri, headers: HeaderMap| async move {
                (
                    StatusCode::OK,
                    Json(json!({
                        "id": "mock-response",
                        "auth": headers.get("authorization").and_then(|v| v.to_str().ok()),
                        "client_key": headers.contains_key("x-litellm-key"),
                        "path": uri.path(),
                        "model": "coverage-model",
                        "choices": [],
                        "usage": {"prompt_tokens": 2, "completion_tokens": 3, "total_tokens": 5},
                        "usage_metadata": {"total_cost": 0.001}
                    })),
                )
            },
        ));
    let task = tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("serve mock upstream");
    });
    (format!("http://{address}"), task, delayed)
}

async fn wait_until_ready(client: &reqwest::Client, control_url: &str) {
    for _ in 0..100 {
        if client
            .get(format!("{control_url}/admin-ui/readyz"))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
        {
            return;
        }
        time::sleep(Duration::from_millis(100)).await;
    }
    panic!("gateway did not become ready");
}

async fn wait_for_proxy_listener(address: &str) {
    // Control readiness can precede the independently started Pingora listener.
    for _ in 0..100 {
        if tokio::net::TcpStream::connect(address).await.is_ok() {
            return;
        }
        time::sleep(Duration::from_millis(100)).await;
    }
    panic!("proxy listener did not become ready");
}

async fn send_json(
    client: &reqwest::Client,
    proxy_url: &str,
    path: &str,
    key: Option<&str>,
    body: Value,
) -> reqwest::Response {
    let mut request = client.post(format!("{proxy_url}{path}")).json(&body);
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    request.send().await.expect("proxy response")
}

#[tokio::test]
async fn gateway_process_proxies_generation_direct_and_registered_service_routes() {
    gateway_telemetry::init("gateway_proxy=warn", false);
    let database_url = match std::env::var("DATABASE_URL") {
        Ok(value) => value,
        Err(_) => {
            eprintln!("skipping process proxy coverage: DATABASE_URL is not set");
            return;
        }
    };
    let redis_url = match std::env::var("REDIS_URL") {
        Ok(value) => value,
        Err(_) => {
            eprintln!("skipping process proxy coverage: REDIS_URL is not set");
            return;
        }
    };
    let store = PostgresStore::connect(&database_url)
        .await
        .expect("connect test store");
    let mut database_lock = store
        .pool()
        .acquire()
        .await
        .expect("acquire integration lock");
    sqlx::query("SELECT pg_advisory_lock(82120260808)")
        .execute(&mut *database_lock)
        .await
        .expect("serialize shared control-plane integration state");
    let (upstream_url, upstream_task, delayed) = mock_upstream().await;
    sqlx::query(
        r#"
        UPDATE provider_configs
        SET base_url = $1,
            credential_secret = 'litellm-secret',
            credential_header_mode = 'authorization_bearer',
            credential_header_name = NULL,
            credential_header_value_format = 'raw'
        WHERE provider = 'litellm' AND enabled = true
        "#,
    )
    .bind(&upstream_url)
    .execute(store.pool())
    .await
    .expect("point persisted LiteLLM config at mock upstream");
    sqlx::query(
        r#"
        UPDATE openai_route_settings
        SET mode = 'managed_by_gateway',
            updated_at = now()
        WHERE route_id IN ('chat-completions', 'responses', 'embeddings')
        "#,
    )
    .execute(store.pool())
    .await
    .expect("establish managed routes for virtual-key proxy coverage");
    sqlx::query("DELETE FROM route_identity_settings WHERE route IN ('/v1/chat/completions','/v1/responses','/litellm/*','/v1/messages','/providers/openai/*')").execute(store.pool()).await.unwrap();
    let suffix = Uuid::new_v4().simple().to_string();
    let project = store
        .create_project(ProjectCreateRequest {
            name: format!("proxy-coverage-{suffix}"),
        })
        .await
        .expect("create proxy project");
    store
        .upsert_policy_layer(AdminPolicyLayerUpsert {
            kind: PolicyLayerKind::Project,
            scope_id: Some(project.id.to_string()),
            policy: KeyPolicyPatch::default(),
            guardrail_policy: Default::default(),
        })
        .await
        .expect("create neutral project policy layer");
    let service_name = format!("proxy-coverage-{suffix}");
    store
        .create_service(
            serde_json::from_value::<ServiceCreateRequest>(json!({
                "name": service_name,
                "project_id": project.id,
                "route_pattern": format!("/services/{service_name}/*"),
                "upstream_base_url": upstream_url,
                "credential": "service-secret",
                "allowed_methods": ["GET", "POST"],
                "cost_mode": "fixed",
                "estimated_cost_usd": 0.01,
                "pricing_rules": [{
                    "name": "docint",
                    "json_pointer": "/engine",
                    "equals": "docint",
                    "cost_mode": "fixed",
                    "estimated_cost_usd": 0.5
                }]
            }))
            .expect("service request"),
        )
        .await
        .expect("create proxy service");
    let material = VirtualKeyMaterial::generate().expect("virtual key");
    store
        .create_admin_key(
            AdminKeyCreate {
                name: None,
                owner_type: AdminKeyOwnerType::Project,
                project_id: Some(project.id),
                service_names: vec![service_name.clone()],
                preset: None,
                expires_at: None,
                rotation_due_at: None,
                policy: KeyPolicyPatch {
                    allowed_routes: Some(vec![
                        "/v1/chat/completions".to_owned(),
                        "/v1/responses".to_owned(),
                        "/v1/embeddings".to_owned(),
                        "/v1/rerank".to_owned(),
                        "/v1/messages".to_owned(),
                        "/providers/openai/*".to_owned(),
                        "/services/*".to_owned(),
                    ]),
                    allowed_providers: Some(vec![
                        "litellm".to_owned(),
                        "openai-compatible".to_owned(),
                        "internal-service".to_owned(),
                    ]),
                    allowed_services: Some(vec![service_name.clone()]),
                    allow_streaming: Some(true),
                    allow_tools: Some(true),
                    ..KeyPolicyPatch::default()
                },
                guardrail_policy: GuardrailPolicy {
                    mandatory_guardrails: vec!["pii-redact".to_owned()],
                    ..GuardrailPolicy::default()
                },
            },
            &material,
        )
        .await
        .expect("create proxy key");

    let stream_service_name = format!("proxy-stream-{suffix}");
    store
        .create_service(
            serde_json::from_value::<ServiceCreateRequest>(json!({
                "name": stream_service_name,
                "project_id": project.id,
                "route_pattern": format!("/services/{stream_service_name}/*"),
                "upstream_base_url": upstream_url,
                "credential": "stream-service-secret",
                "allowed_methods": ["POST"],
                "cost_mode": "fixed",
                "estimated_cost_usd": 0.01,
                "pricing_rules": []
            }))
            .expect("streaming service request"),
        )
        .await
        .expect("create streaming proxy service");
    let stream_material = VirtualKeyMaterial::generate().expect("stream virtual key");
    store
        .create_admin_key(
            AdminKeyCreate {
                name: None,
                owner_type: AdminKeyOwnerType::Project,
                project_id: Some(project.id),
                service_names: vec![stream_service_name.clone()],
                preset: None,
                expires_at: None,
                rotation_due_at: None,
                policy: KeyPolicyPatch {
                    allow_streaming: Some(true),
                    allow_tools: Some(true),
                    allowed_routes: Some(vec!["/services/*".to_owned()]),
                    allowed_providers: Some(vec!["internal-service".to_owned()]),
                    allowed_services: Some(vec![stream_service_name.clone()]),
                    ..KeyPolicyPatch::default()
                },
                guardrail_policy: GuardrailPolicy {
                    optional_guardrails: vec!["pii-redact".to_owned()],
                    ..GuardrailPolicy::default()
                },
            },
            &stream_material,
        )
        .await
        .expect("create streaming proxy key");

    let redis = RedisReadiness::new(&redis_url).expect("redis readiness");
    let redis_control = RedisControlState::new(&redis_url).expect("redis control state");
    let control_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind control listener");
    let control_port = control_listener
        .local_addr()
        .expect("control address")
        .port();
    let control_app = app::router(store.clone(), redis);
    let control_task = tokio::spawn(async move {
        axum::serve(control_listener, control_app)
            .await
            .expect("serve control API");
    });

    let proxy_port = unused_port();
    let auth_runtime = gateway_core::SharedGatewayAuthRuntime::new(Default::default()).unwrap();
    let proxy_config = PingoraLiteLlmConfig::from_base_url(&upstream_url, "litellm-secret")
        .expect("LiteLLM proxy config")
        .with_direct_openai(Some(
            PingoraUpstreamConfig::from_base_url(&upstream_url, "openai-secret")
                .expect("direct OpenAI config"),
        ))
        .with_auth_runtime(auth_runtime.clone())
        .with_worker_token(Some("worker-secret".to_owned()))
        .with_body_admission_limits(2, 512)
        .expect("body admission limits")
        .with_body_wait_policy(BodyWaitPolicy {
            max_waiters: 2,
            timeout: Duration::from_secs(5),
        })
        .expect("bounded upload waiting");
    let proxy = RelaynaPingoraProxy::new(
        Arc::new(store.clone()),
        Arc::new(redis_control),
        proxy_config,
    );
    std::thread::spawn(move || {
        let mut pingora = Server::new(None).expect("create Pingora server");
        pingora.bootstrap();
        let mut service = pingora_proxy::http_proxy_service(&pingora.configuration, proxy);
        service.add_tcp(&format!("127.0.0.1:{proxy_port}"));
        pingora.add_service(service);
        pingora.run_forever();
    });
    let client = reqwest::Client::new();
    let proxy_url = format!("http://127.0.0.1:{proxy_port}");
    let control_url = format!("http://127.0.0.1:{control_port}");
    wait_until_ready(&client, &control_url).await;
    wait_for_proxy_listener(&format!("127.0.0.1:{proxy_port}")).await;

    assert_eq!(
        send_json(
            &client,
            &proxy_url,
            "/v1/chat/completions",
            None,
            json!({"model": "coverage-model", "messages": []}),
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send_json(
            &client,
            &proxy_url,
            "/v1/chat/completions",
            Some("malformed"),
            json!({"model": "coverage-model", "messages": []}),
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );

    for (path, body) in [
        (
            "/v1/chat/completions",
            json!({"model": "coverage-model", "messages": [{"role": "user", "content": "hello"}]}),
        ),
        (
            "/chat/completions",
            json!({"model": "coverage-model", "messages": [{"role": "user", "content": "hello"}]}),
        ),
        (
            "/v1/responses",
            json!({"model": "coverage-model", "input": "hello"}),
        ),
        (
            "/responses",
            json!({"model": "coverage-model", "input": "hello"}),
        ),
        (
            "/v1/embeddings",
            json!({"model": "coverage-model", "input": "hello"}),
        ),
        (
            "/embeddings",
            json!({"model": "coverage-model", "input": "hello"}),
        ),
        (
            "/rerank",
            json!({"model": "coverage-model", "query": "hello", "documents": ["one", "two"]}),
        ),
        (
            "/v1/rerank",
            json!({"model": "coverage-model", "query": "hello", "documents": ["one", "two"]}),
        ),
        (
            "/v2/rerank",
            json!({"model": "coverage-model", "query": "hello", "documents": ["one", "two"]}),
        ),
        (
            "/v1/messages",
            json!({"model": "coverage-model", "messages": [{"role": "user", "content": "hello"}], "max_tokens": 8}),
        ),
        (
            "/providers/openai/v1/chat/completions",
            json!({"model": "coverage-model", "messages": []}),
        ),
        (
            &format!("/services/{service_name}/run"),
            json!({"engine": "docint", "payload": "hello"}),
        ),
    ] {
        let response = send_json(&client, &proxy_url, path, Some(&material.raw_key), body).await;
        let status = response.status();
        let response_body: Value = response.json().await.expect("proxy response body");
        assert_eq!(status, StatusCode::OK, "proxy path {path}: {response_body}");
        if matches!(
            path,
            "/chat/completions" | "/responses" | "/embeddings" | "/v1/embeddings"
        ) || path.ends_with("/rerank")
        {
            assert_eq!(response_body["path"], path, "preserve alias path {path}");
        }
    }

    store
        .set_openai_route_mode("embeddings", OpenAiRouteMode::DirectLiteLlmPassthrough)
        .await
        .expect("enable direct embeddings passthrough");
    for path in ["/embeddings", "/v1/embeddings"] {
        let response = send_json(
            &client,
            &proxy_url,
            path,
            Some("sk-embeddings-test"),
            json!({"model": "coverage-model", "input": "hello"}),
        )
        .await;
        let status = response.status();
        let body: Value = response.json().await.expect("direct embeddings body");
        assert_eq!(status, StatusCode::OK, "direct embeddings {path}: {body}");
        assert_eq!(body["path"], path);
        assert_eq!(body["auth"], "Bearer sk-embeddings-test");
    }
    store
        .set_openai_route_mode("embeddings", OpenAiRouteMode::ManagedByGateway)
        .await
        .expect("restore managed embeddings mode");

    // Explicit registrations retain their legacy policy identity even though
    // the same path is a LiteLLM alias when no registration exists.
    let embeddings_project = store
        .create_project(ProjectCreateRequest {
            name: format!("embeddings-coverage-{suffix}"),
        })
        .await
        .expect("create embeddings project");
    store
        .upsert_policy_layer(AdminPolicyLayerUpsert {
            kind: PolicyLayerKind::Project,
            scope_id: Some(embeddings_project.id.to_string()),
            policy: KeyPolicyPatch::default(),
            guardrail_policy: Default::default(),
        })
        .await
        .expect("create neutral embeddings project policy");
    let embeddings_service_name = format!("proxy-embeddings-{suffix}");
    store
        .create_service(
            serde_json::from_value::<ServiceCreateRequest>(json!({
                "name": embeddings_service_name,
                "project_id": embeddings_project.id,
                "route_pattern": "/embeddings",
                "upstream_base_url": upstream_url,
                "credential": "embeddings-service-secret",
                "allowed_methods": ["POST"],
                "cost_mode": "fixed",
                "estimated_cost_usd": 0.01
            }))
            .expect("embeddings service request"),
        )
        .await
        .expect("register embeddings service");
    let embeddings_material = VirtualKeyMaterial::generate().expect("embeddings key");
    store
        .create_admin_key(
            AdminKeyCreate {
                name: None,
                owner_type: AdminKeyOwnerType::Project,
                project_id: Some(embeddings_project.id),
                service_names: vec![embeddings_service_name.clone()],
                preset: None,
                expires_at: None,
                rotation_due_at: None,
                policy: KeyPolicyPatch {
                    allowed_routes: Some(vec![]),
                    allowed_providers: Some(vec!["internal-service".to_owned()]),
                    ..KeyPolicyPatch::default()
                },
                guardrail_policy: GuardrailPolicy::default(),
            },
            &embeddings_material,
        )
        .await
        .expect("create derived embeddings service key");
    let response = send_json(
        &client,
        &proxy_url,
        "/embeddings",
        Some(&embeddings_material.raw_key),
        json!({"input": "hello"}),
    )
    .await;
    let status = response.status();
    let body: Value = response.json().await.expect("registered embeddings body");
    assert_eq!(status, StatusCode::OK, "registered embeddings: {body}");
    assert_eq!(body["auth"], "Bearer embeddings-service-secret");
    store
        .delete_service(&embeddings_service_name)
        .await
        .expect("remove embeddings registration");

    let service_url = format!("{proxy_url}/services/{service_name}/status");
    let response = client
        .get(&service_url)
        .bearer_auth(&material.raw_key)
        .send()
        .await
        .expect("GET service response");
    assert_eq!(response.status(), StatusCode::OK);

    let boundary = "proxy-coverage-boundary";
    let multipart = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"engine\"\r\n\r\ndocint\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"coverage.txt\"\r\nContent-Type: text/plain\r\n\r\ncoverage document\r\n--{boundary}--\r\n"
    );
    let response = client
        .post(format!("{proxy_url}/services/{service_name}/run"))
        .bearer_auth(&material.raw_key)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(multipart)
        .send()
        .await
        .expect("multipart service response");
    assert_eq!(response.status(), StatusCode::OK);

    let response = send_json(
        &client,
        &proxy_url,
        "/v1/chat/completions",
        Some(&material.raw_key),
        json!({
            "model": "coverage-model",
            "stream": true,
            "messages": [{"role": "user", "content": "email alice@example.com"}]
        }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let _ = response.bytes().await.expect("consume streaming response");

    // Shrinking, expanding, and body-selected rewrites must all reach upstream EOF.
    for (service, key, input) in [
        (
            &service_name,
            &material,
            json!({"input": "synthetic@example.invalid"}),
        ),
        (&service_name, &material, json!({"input": "a@b.co"})),
        (
            &stream_service_name,
            &stream_material,
            json!({"input": "a@b.co", "guardrails": ["pii-redact"]}),
        ),
    ] {
        let response = client
            .post(format!("{proxy_url}/services/{service}/framing"))
            .bearer_auth(&key.raw_key)
            .json(&input)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("guardrail rewrite completes");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"length": null, "encoding": "chunked", "bytes": br#"{"input":"[EMAIL_1]"}"#.len(), "masked": true}),
        );
    }

    let receipt = client
        .post(format!(
            "{proxy_url}/services/{stream_service_name}/framing"
        ))
        .bearer_auth(&stream_material.raw_key)
        .header("content-type", "application/octet-stream")
        .body("data")
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(
        receipt,
        json!({"length": "4", "encoding": null, "bytes": 4, "masked": false})
    );

    let opaque_body = vec![0x5a; 4096];
    let response = client
        .post(format!("{proxy_url}/services/{stream_service_name}/stream"))
        .bearer_auth(&stream_material.raw_key)
        .header("content-type", "application/octet-stream")
        .body(opaque_body.clone())
        .send()
        .await
        .expect("streaming-safe service response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.bytes().await.expect("streamed response body"),
        opaque_body
    );

    let response = send_json(
        &client,
        &proxy_url,
        "/v1/chat/completions",
        Some(&material.raw_key),
        json!({
            "model": "coverage-model",
            "messages": [{"role": "user", "content": "x".repeat(2048)}]
        }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        response
            .headers()
            .get("connection")
            .and_then(|v| v.to_str().ok()),
        Some("close")
    );
    let error: Value = response.json().await.expect("overload response body");
    assert_eq!(error["error"]["code"], "gateway_overloaded");
    assert_eq!(error["error"]["retry_after_seconds"], 1);

    let response = send_json(
        &client,
        &proxy_url,
        &format!("/services/{service_name}/large-response"),
        Some(&material.raw_key),
        json!({"payload": "small"}),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let error: Value = response.json().await.expect("response overload body");
    assert_eq!(error["error"]["code"], "gateway_overloaded");
    assert_eq!(error["error"]["retry_after_seconds"], 1);

    // Expansion beyond the aggregate byte budget must fail before reserving
    // a fixed service charge, even though the original input fits the budget.
    let expanded_request_id = Uuid::new_v4().to_string();
    let expanding_body = json!({
        "model": "coverage-model",
        "engine": "docint",
        "payload": "a@b.co ".repeat(60)
    });
    assert!(serde_json::to_vec(&expanding_body).unwrap().len() <= 512);
    let response = client
        .post(format!("{proxy_url}/services/{service_name}/delayed"))
        .bearer_auth(&material.raw_key)
        .header("x-request-id", &expanded_request_id)
        .json(&expanding_body)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .expect("expanded-body rejection");
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let error: Value = response.json().await.expect("expanded-body overload");
    assert_eq!(error["error"]["code"], "gateway_overloaded");
    assert_eq!(delayed.received.load(Ordering::SeqCst), 0);
    let rejected_cost = time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(cost) = sqlx::query_scalar::<_, Option<f64>>(
                "SELECT estimated_cost::double precision FROM usage_events WHERE request_id = $1",
            )
            .bind(&expanded_request_id)
            .fetch_optional(store.pool())
            .await
            .expect("read rejected usage")
            {
                break cost;
            }
            time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("rejected usage recorded");
    assert_eq!(rejected_cost, None, "do not charge a rejected upload");

    check_upload_wait_on_wire(
        &client,
        proxy_port,
        &stream_service_name,
        &stream_material.raw_key,
    )
    .await;

    // Both admitted uploads have reached the upstream, but it has not sent
    // response headers. They must no longer occupy the two body-buffer slots.
    let delayed_body = json!({"payload": "release-after-upload"}).to_string();
    let spawn_delayed_request = || {
        let client = client.clone();
        let url = format!("{proxy_url}/services/{stream_service_name}/delayed");
        let key = stream_material.raw_key.clone();
        let body = delayed_body.clone();
        tokio::spawn(async move {
            client
                .post(url)
                .bearer_auth(key)
                .header("content-type", "application/json")
                .body(body)
                .send()
                .await
        })
    };
    let mut requests = vec![spawn_delayed_request(), spawn_delayed_request()];
    time::timeout(Duration::from_secs(10), async {
        while delayed.received.load(Ordering::SeqCst) < 2 {
            time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first two request bodies reached upstream");
    let third = spawn_delayed_request();
    let third_uploaded = time::timeout(Duration::from_secs(5), async {
        while delayed.received.load(Ordering::SeqCst) < 3 {
            time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok();
    delayed.release.add_permits(3);
    requests.push(third);
    let mut responses = Vec::new();
    for request in requests {
        let response = request
            .await
            .expect("delayed task")
            .expect("delayed response");
        let status = response.status();
        responses.push((status, response.bytes().await.expect("delayed body")));
    }
    assert!(
        third_uploaded,
        "completed uploads kept body admission occupied while waiting for upstream headers"
    );
    for (status, body) in responses {
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_ref(), delayed_body.as_bytes());
    }

    task_service::check_contract(&client, &proxy_url, &store, project.id, &material.raw_key).await;
    unverified_bearer_regressions(&client, &proxy_url, &material, &store, &auth_runtime).await;

    control_task.abort();
    upstream_task.abort();
}

// Runs against the same real Pingora process after the released native-mode cases.
async fn check_upload_wait_on_wire(client: &reqwest::Client, port: u16, service: &str, key: &str) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    async fn wait_for_gauge(name: &str, value: usize) {
        let expected = format!("{name} {value}");
        time::timeout(Duration::from_secs(3), async {
            while !gateway_telemetry::prometheus()
                .lines()
                .any(|line| line == expected)
            {
                time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "expected {expected}, observed {:?}",
                gateway_telemetry::prometheus()
                    .lines()
                    .find(|line| line.starts_with(name))
            )
        });
    }

    let path = format!("/services/{service}/stream");
    let url = format!("http://127.0.0.1:{port}{path}");
    let headers = format!("POST {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {key}\r\nContent-Type: application/json\r\nContent-Length: 7\r\nConnection: close\r\n\r\n");
    let mut holders = Vec::new();
    for _ in 0..2 {
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        socket.write_all(headers.as_bytes()).await.unwrap();
        holders.push(socket);
    }
    time::timeout(Duration::from_secs(3), async {
        while gateway_telemetry::runtime::runtime_snapshot(60)
            .body_capacity
            .unwrap()
            .free_requests
            != 0
        {
            time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("headers occupy slots before any body is read");
    wait_for_gauge("gateway_buffered_requests", 0).await;
    for holder in &mut holders {
        holder.write_all(b"{").await.unwrap();
    }
    wait_for_gauge("gateway_buffered_requests", 2).await;

    let expired = tokio::spawn(
        client
            .post(&url)
            .bearer_auth(key)
            .json(&json!({"expires":true}))
            .timeout(Duration::from_secs(8))
            .send(),
    );
    wait_for_gauge("gateway_body_waiters", 1).await;
    let response = expired.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "1");
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        "gateway_overloaded"
    );
    wait_for_gauge("gateway_body_waiters", 0).await;

    let mut waiting = Vec::new();
    for length in [16, 180] {
        let body = json!({"data": "x".repeat(length)}).to_string();
        let request = client
            .post(&url)
            .bearer_auth(key)
            .header("content-type", "application/json")
            .body(body.clone())
            .timeout(Duration::from_secs(8));
        waiting.push((body, tokio::spawn(request.send())));
        wait_for_gauge("gateway_body_waiters", waiting.len()).await;
    }
    wait_for_gauge("gateway_buffered_body_bytes", 2).await;
    let id = Uuid::new_v4().to_string();
    let response = client
        .post(&url)
        .bearer_auth(key)
        .header("x-request-id", &id)
        .json(&json!({"overflow": true}))
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "1");
    assert_eq!(response.headers()["x-request-id"], id);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        "gateway_overloaded"
    );

    // A full body queue must still allow ordinary bodyless authentication and
    // reject malformed credentials on an upload before allocating another place.
    for request in [
        client.post(&url),
        client
            .post(&url)
            .header("authorization", "invalid")
            .body("x"),
    ] {
        let response = request
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    for mut socket in holders {
        socket.write_all(br#""a":1}"#).await.unwrap();
        let mut status = String::new();
        time::timeout(
            Duration::from_secs(3),
            BufReader::new(socket).read_line(&mut status),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(status.starts_with("HTTP/1.1 200"));
    }
    for (expected, result) in waiting {
        let response = result.await.unwrap().unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            expected.as_bytes()
        );
    }
    wait_for_gauge("gateway_body_waiters", 0).await;
    wait_for_gauge("gateway_buffered_body_bytes", 0).await;
    let metrics = gateway_telemetry::prometheus();
    for reason in ["queue_timeout", "queue_full"] {
        let expected = format!(
            r#"gateway_denials_total{{kind="body_admission",route="all",reason="{reason}"}} 1"#
        );
        assert!(metrics.lines().any(|line| line == expected));
    }
}

async fn unverified_bearer_regressions(
    client: &reqwest::Client,
    proxy_url: &str,
    material: &VirtualKeyMaterial,
    store: &PostgresStore,
    runtime: &gateway_core::SharedGatewayAuthRuntime,
) {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use gateway_core::{
        AdminGatewayAuthSettingsStore, AdminProviderConfigStore, EffectiveGatewayAuthSettings,
        GatewayAuthEnv, LiteLlmCredentialMappingScope, LiteLlmCredentialMappingUpsertRequest,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
    let signing_key =
        jsonwebtoken::EncodingKey::from_rsa_pem(&rsa.private_key_to_pem().unwrap()).unwrap();
    let jwks = json!({"keys": [{"kty":"RSA", "kid":"issue114", "alg":"RS256", "use":"sig",
        "n": URL_SAFE_NO_PAD.encode(rsa.n().to_vec()), "e": URL_SAFE_NO_PAD.encode(rsa.e().to_vec())}]});
    let oidc_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", oidc_listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_server = hits.clone();
    let issuer_for_server = issuer.clone();
    let oidc = Router::new().fallback(any(move |OriginalUri(uri): OriginalUri| {
        hits_for_server.fetch_add(1, Ordering::SeqCst);
        let response = if uri.path() == "/keys" {
            jwks.clone()
        } else {
            json!({"issuer": issuer_for_server, "jwks_uri": format!("{issuer_for_server}/keys")})
        };
        async move { Json(response) }
    }));
    let oidc_task = tokio::spawn(async move {
        axum::serve(oidc_listener, oidc).await.unwrap();
    });
    let stored = store
        .patch_gateway_auth_settings(
            serde_json::from_value(json!({
                "unverified_bearer_enabled": true, "entra_enabled": true,
                "apigee_trusted_header_enabled": false, "relayna_key_header":"x-litellm-key",
                "tenant_id":"tenant", "audience":"api://gateway", "issuer":issuer,
                "oidc_discovery_url":format!("{issuer}/discovery"),
                "required_role":"gateway.invoke", "required_scope":"gateway.invoke",
                "allowed_groups":["operators"], "clock_skew_seconds":0
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    // Read back from PostgreSQL rather than trusting the PATCH return value.
    assert!(
        store
            .gateway_auth_settings()
            .await
            .unwrap()
            .unwrap()
            .unverified_bearer_enabled
    );
    let effective =
        EffectiveGatewayAuthSettings::from_sources(Some(stored), &GatewayAuthEnv::default())
            .unwrap();
    runtime.update(effective.runtime_config()).unwrap();
    assert!(runtime.snapshot().unwrap().entra_verifier.is_none());
    let now = Timestamp::now().unix_timestamp();
    let claims = json!({"iss":issuer,"aud":"api://gateway","tid":"tenant","oid":"user",
        "sub":"user","ver":"2.0","exp":now+3600,"nbf":now-10,"iat":now-10,
        "roles":["gateway.invoke"],"scp":"gateway.invoke","groups":["operators"]});
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
    header.kid = Some("issue114".to_owned());
    let sign = |claims: &Value| jsonwebtoken::encode(&header, claims, &signing_key).unwrap();
    let valid = sign(&claims);
    let mut tokens = vec!["not-a-jwt".to_owned()];
    for (field, value) in [
        ("iss", json!("https://wrong.example")),
        ("aud", json!("wrong")),
        ("exp", json!(now - 3600)),
        ("roles", json!([])),
        ("scp", json!("wrong")),
        ("groups", json!([])),
    ] {
        let mut invalid = claims.clone();
        invalid[field] = value;
        tokens.push(sign(&invalid));
    }
    let other = openssl::rsa::Rsa::generate(2048).unwrap();
    tokens.push(
        jsonwebtoken::encode(
            &header,
            &claims,
            &jsonwebtoken::EncodingKey::from_rsa_pem(&other.private_key_to_pem().unwrap()).unwrap(),
        )
        .unwrap(),
    );
    let request = |authorization: Option<&str>, key: Option<&str>| {
        let mut request = client
            .post(format!("{proxy_url}/v1/chat/completions"))
            .json(&json!({"model":"coverage-model","messages":[]}));
        if let Some(value) = authorization {
            request = request.header("authorization", value);
        }
        if let Some(value) = key {
            request = request.header("x-litellm-key", value);
        }
        request
    };
    for token in tokens.iter().chain(std::iter::once(&valid)) {
        let response = request(Some(&format!("Bearer {token}")), Some(&material.raw_key))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["auth"], "Bearer litellm-secret");
        assert_eq!(body["client_key"], false);
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "paused mode must not fetch discovery/JWKS"
    );
    for authorization in [None, Some(""), Some("Bearer "), Some("Basic token")] {
        assert_eq!(
            request(authorization, Some(&material.raw_key))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    for key in [
        None,
        Some(""),
        Some("invalid"),
        Some("sk-not-a-relayna-key"),
    ] {
        assert_eq!(
            request(Some("Bearer unverified"), key)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let unknown = VirtualKeyMaterial::generate().unwrap();
    assert_eq!(
        request(Some("Bearer unverified"), Some(&unknown.raw_key))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    for assignment in [
        "disabled = true",
        "revoked_at = now()",
        "expires_at = now() - interval '1 hour'",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE api_keys SET {assignment} WHERE key_prefix = $1"
        )))
        .bind(&material.key_prefix)
        .execute(store.pool())
        .await
        .unwrap();
        assert_eq!(
            request(Some("Bearer unverified"), Some(&material.raw_key))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        sqlx::query("UPDATE api_keys SET disabled = false, revoked_at = NULL, expires_at = NULL WHERE key_prefix = $1")
            .bind(&material.key_prefix).execute(store.pool()).await.unwrap();
    }
    // A valid key is still subject to its provider policy.
    sqlx::query("UPDATE key_policies SET allowed_providers = ARRAY['openai-compatible'] WHERE key_id = (SELECT id FROM api_keys WHERE key_prefix = $1)")
        .bind(&material.key_prefix).execute(store.pool()).await.unwrap();
    assert_eq!(
        request(Some("Bearer unverified"), Some(&material.raw_key))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE key_policies SET allowed_providers = ARRAY['litellm', 'openai-compatible', 'internal-service'] WHERE key_id = (SELECT id FROM api_keys WHERE key_prefix = $1)")
        .bind(&material.key_prefix).execute(store.pool()).await.unwrap();
    let key_id: Uuid = sqlx::query_scalar("SELECT id FROM api_keys WHERE key_prefix = $1")
        .bind(&material.key_prefix)
        .fetch_one(store.pool())
        .await
        .unwrap();
    store
        .upsert_litellm_credential_mapping(LiteLlmCredentialMappingUpsertRequest {
            scope: LiteLlmCredentialMappingScope::Key,
            target_id: key_id,
            enabled: true,
            credential: Some("sk-issue114-mapped".to_owned()),
        })
        .await
        .unwrap();
    let response = request(Some("Bearer unverified"), Some(&material.raw_key))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["auth"], "Bearer sk-issue114-mapped");
    assert_eq!(body["client_key"], false);

    let stored = store
        .patch_gateway_auth_settings(
            serde_json::from_str(r#"{"unverified_bearer_enabled":false}"#).unwrap(),
        )
        .await
        .unwrap();
    let restored =
        EffectiveGatewayAuthSettings::from_sources(Some(stored), &GatewayAuthEnv::default())
            .unwrap();
    assert_eq!(restored.entra_auth, effective.entra_auth);
    runtime.update(restored.runtime_config()).unwrap();
    let response = request(Some(&format!("Bearer {valid}")), Some(&material.raw_key))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let _ = response.bytes().await.unwrap();
    for token in &tokens {
        let response = request(Some(&format!("Bearer {token}")), Some(&material.raw_key))
            .send()
            .await
            .unwrap();
        assert!(
            response.status() == StatusCode::UNAUTHORIZED
                || response.status() == StatusCode::FORBIDDEN,
            "restored verification accepted an invalid token: {}",
            response.status()
        );
    }
    assert!(hits.load(Ordering::SeqCst) >= 2);

    // Per-route identity overrides isolate audiences and no-Entra traffic in one instance.
    use gateway_core::{endpoint_access::RouteIdentitySetting, OpenAiRouteSettingsLookup};
    let route_policy = |route: &str, access: Value| {
        serde_json::from_value::<RouteIdentitySetting>(json!({"route":route,"access":access}))
            .unwrap()
    };
    let rows = store.list_route_identities().await.unwrap();
    assert_eq!(
        rows.len(),
        gateway_core::endpoint_access::IDENTITY_ROUTES.len()
    );
    assert!(store
        .set_route_identity(route_policy("/unknown", json!({})))
        .await
        .is_err());
    store
        .set_route_identity(route_policy(
            "/v1/chat/completions",
            json!({"entra":{"audience":"api://litellm","required_scopes":["generate"]}}),
        ))
        .await
        .unwrap();
    store
        .set_route_identity(route_policy("/v1/responses", json!({"skip_entra":true})))
        .await
        .unwrap();
    let shared_store = Arc::new(store.clone());
    assert!(
        shared_store
            .route_identity(gateway_core::Route::Responses)
            .await
            .unwrap()
            .skip_entra
    );
    assert!(shared_store
        .list_route_identities()
        .await
        .unwrap()
        .iter()
        .any(|row| row.route == "/v1/responses" && row.access.skip_entra));
    let mut endpoint_claims = claims.clone();
    endpoint_claims["aud"] = json!("api://litellm");
    endpoint_claims["scp"] = json!("generate");
    let endpoint_token = sign(&endpoint_claims);
    for path in ["/v1/chat/completions", "/chat/completions"] {
        for mode in [
            OpenAiRouteMode::ManagedByGateway,
            OpenAiRouteMode::DirectLiteLlmPassthrough,
        ] {
            store
                .set_openai_route_mode("chat-completions", mode)
                .await
                .unwrap();
            for (jwt, expected) in [
                (None, 401),
                (Some(valid.as_str()), 401),
                (Some(endpoint_token.as_str()), 200),
                (Some("sk-raw-litellm"), 401),
            ] {
                let mut request = client
                    .post(format!("{proxy_url}{path}"))
                    .header("x-litellm-key", &material.raw_key)
                    .json(&json!({"model":"coverage-model","messages":[]}));
                if let Some(jwt) = jwt {
                    request = request.bearer_auth(jwt);
                }
                let response = request.send().await.unwrap();
                assert_eq!(response.status().as_u16(), expected, "{path} {mode:?}");
                if expected == 200 {
                    let body: Value = response.json().await.unwrap();
                    assert_eq!(body["client_key"], false);
                    assert_ne!(body["auth"], format!("Bearer {endpoint_token}"));
                }
            }
        }
    }
    for path in ["/v1/responses", "/responses"] {
        for mode in [
            OpenAiRouteMode::ManagedByGateway,
            OpenAiRouteMode::DirectLiteLlmPassthrough,
        ] {
            store
                .set_openai_route_mode("responses", mode)
                .await
                .unwrap();
            let response = client
                .post(format!("{proxy_url}{path}"))
                .header("x-litellm-key", &material.raw_key)
                .json(&json!({"model":"coverage-model","input":"hello"}))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200, "key-only {path} {mode:?}");
            assert_eq!(
                client
                    .post(format!("{proxy_url}{path}"))
                    .bearer_auth("rk_live_test_key")
                    .json(&json!({"model":"coverage-model"}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                401
            );
        }
    }

    for (route, path) in [
        ("/v1/messages", "/v1/messages"),
        ("/providers/openai/*", "/providers/openai/chat/completions"),
    ] {
        store
            .set_route_identity(route_policy(
                route,
                json!({"entra":{"audience":"api://litellm","required_scopes":["generate"]}}),
            ))
            .await
            .unwrap();
        assert_eq!(
            client
                .post(format!("{proxy_url}{path}"))
                .header("x-litellm-key", &material.raw_key)
                .json(&json!({"model":"coverage-model","messages":[]}))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            client
                .post(format!("{proxy_url}{path}"))
                .bearer_auth(&endpoint_token)
                .header("x-litellm-key", &material.raw_key)
                .json(&json!({"model":"coverage-model","messages":[]}))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        store
            .set_route_identity(route_policy(route, json!({})))
            .await
            .unwrap();
    }
    // Corrupt or unavailable identity storage must deny requests, never inherit silently.
    sqlx::query(r#"UPDATE route_identity_settings SET access='{"skip_entra":"invalid"}' WHERE route='/v1/responses'"#).execute(store.pool()).await.unwrap();
    assert!(store.list_route_identities().await.is_err());
    assert_eq!(
        client
            .post(format!("{proxy_url}/v1/responses"))
            .header("x-litellm-key", &material.raw_key)
            .json(&json!({"model":"coverage-model"}))
            .send()
            .await
            .unwrap()
            .status(),
        502
    );
    store
        .set_route_identity(route_policy("/v1/responses", json!({"skip_entra":true})))
        .await
        .unwrap();
    let closed = PostgresStore::connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    closed.pool().close().await;
    assert!(closed
        .route_identity(gateway_core::Route::Responses)
        .await
        .is_err());
    assert!(closed.list_route_identities().await.is_err());
    assert!(closed
        .set_route_identity(route_policy("/v1/responses", json!({})))
        .await
        .is_err());
    // Wildcard LiteLLM trusted-ingress cannot bypass its explicit identity gate.
    let previous = store.get_litellm_passthrough_settings().await.unwrap();
    store
        .patch_litellm_passthrough_settings(
            serde_json::from_value(json!({"enabled":true,"ui_exposure":"trusted_ingress","allowed_paths":["/ui/*"],"allowed_methods":["GET"]}))
                .unwrap(),
        )
        .await
        .unwrap();
    shared_store
        .set_route_identity(route_policy(
            "/litellm/*",
            json!({"entra":{"audience":"api://litellm","required_scopes":["generate"]}}),
        ))
        .await
        .unwrap();
    for (jwt, expected) in [
        (None, 401),
        (Some(valid.as_str()), 401),
        (Some(endpoint_token.as_str()), 200),
    ] {
        let mut request = client.get(format!("{proxy_url}/ui/"));
        if let Some(jwt) = jwt {
            request = request.bearer_auth(jwt);
        }
        assert_eq!(request.send().await.unwrap().status().as_u16(), expected);
    }
    store
        .patch_litellm_passthrough_settings(
            serde_json::from_value(
                json!({"enabled":previous.enabled,"ui_exposure":previous.ui_exposure,"allowed_paths":previous.allowed_paths,"allowed_methods":previous.allowed_methods}),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    for route in ["/v1/chat/completions", "/v1/responses", "/litellm/*"] {
        store
            .set_route_identity(route_policy(route, json!({})))
            .await
            .unwrap();
    }
    for route in ["chat-completions", "responses"] {
        store
            .set_openai_route_mode(route, OpenAiRouteMode::ManagedByGateway)
            .await
            .unwrap();
    }
    // Leave shared persisted settings in their default state for other integration cases.
    store
        .patch_gateway_auth_settings(serde_json::from_str(r#"{"entra_enabled":false}"#).unwrap())
        .await
        .unwrap();
    oidc_task.abort();
}

#[tokio::test]
async fn complete_body_governance_blocks_restricted_features_before_upstream() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (Ok(database), Ok(redis)) = (std::env::var("DATABASE_URL"), std::env::var("REDIS_URL"))
    else {
        eprintln!("skipping complete-body governance: DATABASE_URL and REDIS_URL required");
        return;
    };
    let store = PostgresStore::connect(&database).await.unwrap();
    let mut lock = store.pool().acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock(82120260808)")
        .execute(&mut *lock)
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_address = listener.local_addr().unwrap();
    let received = Arc::new(AtomicUsize::new(0));
    let upstream_count = received.clone();
    let upstream = Router::new().fallback(any(move |body: Bytes| {
        let count = upstream_count.clone();
        async move {
            count.fetch_add(1, Ordering::SeqCst);
            Json(json!({
                "choices": [],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1},
                "audio_body_preserved": body == transcription_upload(&[("model", "allowed")]),
            }))
        }
    }));
    let upstream_task = tokio::spawn(async move {
        axum::serve(listener, upstream).await.unwrap();
    });
    let upstream_url = format!("http://{upstream_address}");
    sqlx::query("UPDATE provider_configs SET base_url = $1, credential_secret = 'test-upstream-key' WHERE provider = 'litellm' AND enabled = true").bind(&upstream_url).execute(store.pool()).await.unwrap();
    sqlx::query("UPDATE openai_route_settings SET mode = 'managed_by_gateway', enabled = true WHERE route_id IN ('chat-completions','responses')").execute(store.pool()).await.unwrap();
    sqlx::query("DELETE FROM route_identity_settings WHERE route IN ('/v1/chat/completions','/v1/responses')").execute(store.pool()).await.unwrap();
    sqlx::query("UPDATE anthropic_route_settings SET mode = 'managed_by_gateway', enabled = true WHERE route_id = 'message-batches'").execute(store.pool()).await.unwrap();
    sqlx::query("DELETE FROM route_identity_settings WHERE route = '/v1/messages/batches'")
        .execute(store.pool())
        .await
        .unwrap();
    let project = store
        .create_project(ProjectCreateRequest {
            name: format!("security-body-{}", Uuid::new_v4()),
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
    let material = VirtualKeyMaterial::generate().unwrap();
    store
        .create_admin_key(
            AdminKeyCreate {
                name: None,
                owner_type: AdminKeyOwnerType::Project,
                project_id: Some(project.id),
                service_names: Vec::new(),
                preset: None,
                expires_at: None,
                rotation_due_at: None,
                policy: KeyPolicyPatch {
                    allowed_models: Some(vec!["allowed".into()]),
                    allowed_routes: Some(vec![
                        "/v1/chat/completions".into(),
                        "/v1/responses".into(),
                        "/v1/messages/batches".into(),
                        "/v1/audio/transcriptions".into(),
                    ]),
                    allow_streaming: Some(false),
                    allow_tools: Some(false),
                    ..Default::default()
                },
                guardrail_policy: GuardrailPolicy::default(),
            },
            &material,
        )
        .await
        .unwrap();
    let failed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let failed_url = format!("http://{}", failed_listener.local_addr().unwrap());
    let failed_task = tokio::spawn(async move {
        axum::serve(
            failed_listener,
            Router::new().fallback(any(|| async { StatusCode::SERVICE_UNAVAILABLE })),
        )
        .await
        .unwrap();
    });
    let config = PingoraLiteLlmConfig::from_base_url(&upstream_url, "test-upstream-key")
        .unwrap()
        .with_direct_openai(Some(
            PingoraUpstreamConfig::from_base_url(&failed_url, "direct-secret").unwrap(),
        ))
        // Governance checks can start another request while Pingora finishes
        // releasing the rejected upload from the previous connection.
        .with_body_admission_limits(8, 8 * 1024 * 1024)
        .unwrap();
    let proxy = RelaynaPingoraProxy::new(
        Arc::new(store.clone()),
        Arc::new(RedisControlState::new(&redis).unwrap()),
        config,
    );
    let port = unused_port();
    std::thread::spawn(move || {
        let mut server = Server::new(None).unwrap();
        server.bootstrap();
        let mut service = pingora_proxy::http_proxy_service(&server.configuration, proxy);
        service.add_tcp(&format!("127.0.0.1:{port}"));
        server.add_service(service);
        server.run_forever();
    });
    for attempt in 0..100 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            break;
        }
        assert!(attempt < 99);
        time::sleep(Duration::from_millis(100)).await;
    }
    let client = reqwest::Client::new();
    let proxy_url = format!("http://127.0.0.1:{port}");
    for route in ["/v1/chat/completions", "/v1/responses"] {
        for mut body in [
            json!({"model":"forbidden"}),
            json!({"model":"allowed","stream":true}),
            json!({"model":"allowed","tools":[{"type":"function"}]}),
            json!({"model":"allowed","functions":[{"name":"legacy"}]}),
            json!({"model":"allowed","function_call":{"name":"legacy"}}),
            json!({"stream":false}),
            json!({"model":7}),
        ] {
            body["a_padding"] = json!("x".repeat(70_000));
            let response =
                send_json(&client, &proxy_url, route, Some(&material.raw_key), body).await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{route}");
            assert_eq!(
                response.json::<Value>().await.unwrap()["error"]["code"],
                "policy_denied"
            );
        }
        assert_eq!(
            received.load(Ordering::SeqCst),
            if route == "/v1/responses" { 1 } else { 0 },
            "denied bodies never reach upstream"
        );
        let response = send_json(
            &client,
            &proxy_url,
            route,
            Some(&material.raw_key),
            json!({"a_padding":"x".repeat(70_000),"model":"allowed","stream":false}),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        response.bytes().await.unwrap();
    }
    assert_eq!(
        received.load(Ordering::SeqCst),
        2,
        "ordinary allowed large requests still forward"
    );
    // Batch models and tool requests live inside each requests[].params.
    for params in [
        json!({"model":"forbidden", "messages":[]}),
        json!({"model":"allowed", "messages":[], "tools":[{"name":"nested"}]}),
        json!({"messages":[]}),
    ] {
        let response = send_json(
            &client,
            &proxy_url,
            "/v1/messages/batches",
            Some(&material.raw_key),
            json!({"requests":[{"custom_id":"denied", "params":params}]}),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(received.load(Ordering::SeqCst), 2);
    let response = send_json(&client, &proxy_url, "/v1/messages/batches", Some(&material.raw_key),
        json!({"requests":[{"custom_id":"allowed", "params":{"model":"allowed","messages":[],"max_tokens":1}}]})).await;
    assert_eq!(response.status(), StatusCode::OK);
    response.bytes().await.unwrap();
    assert_eq!(received.load(Ordering::SeqCst), 3);

    let model_layer = store
        .upsert_policy_layer(AdminPolicyLayerUpsert {
            kind: PolicyLayerKind::Model,
            scope_id: Some("allowed".into()),
            policy: KeyPolicyPatch {
                rpm_limit: Some(Some(0)),
                ..Default::default()
            },
            guardrail_policy: Default::default(),
        })
        .await
        .unwrap();
    for (route, body) in [
        ("/v1/responses", json!({"model":"allowed","input":"hello"})),
        (
            "/v1/messages/batches",
            json!({"requests":[{"custom_id":"limited", "params":{"model":"allowed","messages":[],"max_tokens":1}}]}),
        ),
    ] {
        let response = send_json(&client, &proxy_url, route, Some(&material.raw_key), body).await;
        assert_eq!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "body-selected model rate limit"
        );
    }
    assert_eq!(received.load(Ordering::SeqCst), 3);
    store.delete_policy_layer(model_layer.id).await.unwrap();

    // A body-selected TPM policy must leave evidence in Traffic, even though
    // the public 429 only exposes the stable error and retry hint.
    let layer = store
        .upsert_policy_layer(AdminPolicyLayerUpsert {
            kind: PolicyLayerKind::Model,
            scope_id: Some("allowed".into()),
            policy: KeyPolicyPatch {
                tpm_limit: Some(Some(1)),
                ..Default::default()
            },
            guardrail_policy: Default::default(),
        })
        .await
        .unwrap();
    let response = send_json(
        &client,
        &proxy_url,
        "/v1/responses",
        Some(&material.raw_key),
        json!({"model":"allowed","input":"abcdefgh"}),
    )
    .await;
    store.delete_policy_layer(layer.id).await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let error = response.json::<Value>().await.unwrap();
    assert_eq!(error["error"]["code"], "token_rate_limit_exceeded");
    assert!(!error.to_string().contains("count_after_attempt"));
    let request_id = error["error"]["request_id"].as_str().unwrap();
    let diagnostics = time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(record) = sqlx::query_scalar::<_, Value>(
                "SELECT record->'diagnostics' FROM request_traffic WHERE request_id=$1",
            )
            .bind(request_id)
            .fetch_optional(store.pool())
            .await
            .unwrap()
            {
                break record;
            }
            time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(diagnostics["failure_source"], "gateway");
    assert_eq!(diagnostics["failure_code"], "token_rate_limit_exceeded");
    assert_eq!(diagnostics["failure_stage"], "rate_limit");
    assert_eq!(
        diagnostics["token_rate_limit"],
        json!({
            "estimated_tokens":4, "effective_tpm_limit":1, "count_after_attempt":4
        })
    );

    let service_name = format!("security-service-{}", Uuid::new_v4());
    store
        .create_service(
            serde_json::from_value::<ServiceCreateRequest>(json!({
                "name":service_name, "project_id":project.id,
                "route_pattern":format!("/services/{service_name}/*"),
                "upstream_base_url":upstream_url, "credential":"service-secret",
                "allowed_methods":["GET","POST"], "cost_mode":"fixed", "estimated_cost_usd":0.01,
        "pricing_rules":[{"name":"premium","json_pointer":"/engine","equals":"premium","cost_mode":"fixed","estimated_cost_usd":0.5}]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let service_material = VirtualKeyMaterial::generate().unwrap();
    let service_key = store
        .create_admin_key(
            AdminKeyCreate {
                name: None,
                owner_type: AdminKeyOwnerType::Project,
                project_id: Some(project.id),
                service_names: vec![service_name.clone()],
                preset: None,
                expires_at: None,
                rotation_due_at: None,
                policy: KeyPolicyPatch {
                    allowed_routes: Some(vec!["/services/*".into()]),
                    allowed_providers: Some(vec!["internal-service".into()]),
                    allowed_services: Some(vec![service_name.clone()]),
                    allow_streaming: Some(true),
                    allow_tools: Some(true),
                    daily_budget_usd: Some(Some(0.0)),
                    ..Default::default()
                },
                guardrail_policy: GuardrailPolicy::default(),
            },
            &service_material,
        )
        .await
        .unwrap();
    let service_url = format!("{proxy_url}/services/{service_name}/run");
    for method in [reqwest::Method::GET, reqwest::Method::POST] {
        let response = client
            .request(method, &service_url)
            .bearer_auth(&service_material.raw_key)
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::PAYMENT_REQUIRED,
            "bodyless services must reserve before upstream"
        );
    }
    assert_eq!(received.load(Ordering::SeqCst), 3);
    sqlx::query("UPDATE key_policies SET daily_budget_usd=1, tpm_limit=1, max_input_tokens_per_request=1, max_output_tokens_per_request=0 WHERE key_id=$1")
        .bind(service_key.id).execute(store.pool()).await.unwrap();
    let response = client
        .post(&service_url)
        .bearer_auth(&service_material.raw_key)
        .header("content-type", "text/plain")
        .body("x".repeat(70_000))
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "ordinary services must not estimate tokens from file uploads"
    );
    response.bytes().await.unwrap();
    assert_eq!(received.load(Ordering::SeqCst), 4);
    let response = client
        .get(&service_url)
        .bearer_auth(&service_material.raw_key)
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "fitting bodyless service still forwards"
    );
    response.bytes().await.unwrap();
    assert_eq!(received.load(Ordering::SeqCst), 5);
    sqlx::query(
        "UPDATE key_policies SET max_cost_per_request=0.1, allow_tools=false WHERE key_id=$1",
    )
    .bind(service_key.id)
    .execute(store.pool())
    .await
    .unwrap();
    for body in [
        json!({"engine":"premium"}),
        json!({"model":7,"tools":[{"name":"hidden"}]}),
    ] {
        let response = client
            .post(&service_url)
            .bearer_auth(&service_material.raw_key)
            .header("content-type", "text/plain")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(received.load(Ordering::SeqCst), 5);
    let response = client
        .post(&service_url)
        .bearer_auth(&service_material.raw_key)
        .json(&json!({"engine":"standard"}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "full selector admits fitting service cost rather than the header ceiling"
    );
    response.bytes().await.unwrap();

    // External correlation IDs must never identify accounting reservations.
    let same_id = || {
        client
            .get(&service_url)
            .bearer_auth(&service_material.raw_key)
            .header("x-relayna-request-id", "caller-shared-id")
            .send()
    };
    let (left, right) = tokio::join!(same_id(), same_id());
    assert_eq!(left.unwrap().status(), StatusCode::OK);
    assert_eq!(right.unwrap().status(), StatusCode::OK);
    let state = RedisControlState::new(&redis).unwrap();
    for attempt in 0..100 {
        let spend = gateway_core::BudgetStore::check_budget(
            &state,
            service_key.id,
            Some(1.0),
            None,
            Timestamp::now(),
        )
        .await
        .unwrap();
        if let gateway_core::BudgetDecision::Allowed(spend) = spend {
            if (spend.daily_spend_usd - 0.05).abs() < 1e-8 {
                break;
            }
        }
        assert!(
            attempt < 99,
            "both colliding correlation IDs must finalize once"
        );
        time::sleep(Duration::from_millis(20)).await;
    }

    let mut counters = redis::Client::open(redis.as_str())
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let now = Timestamp::now();
    for minute in [now - ::time::Duration::minutes(1), now] {
        let exists: bool = redis::cmd("EXISTS")
            .arg(gateway_core::rate_limits::token_rate_limit_key(
                service_key.id,
                minute,
            ))
            .query_async(&mut counters)
            .await
            .unwrap();
        assert!(
            !exists,
            "service calls must leave the shared TPM counter untouched"
        );
    }

    // A retry replays a governed body while keeping the original reservation.
    let direct_material = VirtualKeyMaterial::generate().unwrap();
    store
        .create_admin_key(
            AdminKeyCreate {
                name: None,
                owner_type: AdminKeyOwnerType::Project,
                project_id: Some(project.id),
                service_names: vec![],
                preset: None,
                expires_at: None,
                rotation_due_at: None,
                policy: KeyPolicyPatch {
                    allowed_routes: Some(vec!["/providers/openai/*".into()]),
                    allowed_providers: Some(vec!["openai-compatible".into(), "litellm".into()]),
                    allowed_models: Some(vec!["allowed".into()]),
                    daily_budget_usd: Some(Some(1.0)),
                    tpm_limit: Some(Some(100)),
                    ..Default::default()
                },
                guardrail_policy: GuardrailPolicy::default(),
            },
            &direct_material,
        )
        .await
        .unwrap();
    let response = send_json(
        &client,
        &proxy_url,
        "/providers/openai/v1/chat/completions",
        Some(&direct_material.raw_key),
        json!({"model":"allowed","messages":[{"role":"user","content":"hello"}]}),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "fallback must reuse rather than overwrite its reservation"
    );
    response.bytes().await.unwrap();
    verify_audio_transcriptions(&store, &client, &proxy_url, &material.raw_key, &received).await;

    failed_task.abort();
    upstream_task.abort();
}

fn transcription_upload(fields: &[(&str, &str)]) -> Vec<u8> {
    // Put selectors after the file, beyond the request metadata prefix.
    let mut body = b"--audio-test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\n".to_vec();
    body.extend(std::iter::repeat_n(0, 70_000));
    for (name, value) in fields {
        body.extend_from_slice(
            format!("\r\n--audio-test\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}").as_bytes(),
        );
    }
    body.extend_from_slice(b"\r\n--audio-test--\r\n");
    body
}

async fn verify_audio_transcriptions(
    store: &PostgresStore,
    client: &reqwest::Client,
    proxy_url: &str,
    relayna_key: &str,
    received: &AtomicUsize,
) {
    let route_id = "audio-transcriptions";
    let canonical = "/v1/audio/transcriptions";
    let previous_routes = store.list_openai_route_settings().await.unwrap();
    let audio = previous_routes
        .iter()
        .find(|row| row.route_id == route_id)
        .unwrap();
    assert_eq!(audio.route, canonical);
    assert_eq!(audio.mode, OpenAiRouteMode::DirectLiteLlmPassthrough);
    assert!(audio.inherits_wildcard);
    let previous_wildcard = store.get_litellm_passthrough_settings().await.unwrap();
    store
        .patch_litellm_passthrough_settings(
            serde_json::from_value(json!({
                "enabled":true,"authentication_mode":"litellm_bearer",
                "allowed_paths":[canonical],"allowed_methods":["POST"]
            }))
            .unwrap(),
        )
        .await
        .unwrap();

    let upload = |path: &str, key: &str, fields: &[(&str, &str)]| {
        client
            .post(format!("{proxy_url}{path}"))
            .bearer_auth(key)
            .header("content-type", "multipart/form-data; boundary=audio-test")
            .body(transcription_upload(fields))
    };
    let valid = [("model", "allowed")];
    let response = upload(canonical, "sk-audio-test-caller", &valid)
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "preexisting wildcard traffic still forwards"
    );
    assert_eq!(
        response.json::<Value>().await.unwrap()["audio_body_preserved"],
        true
    );

    let enabled = store
        .set_openai_route_enabled(route_id, true)
        .await
        .unwrap()
        .unwrap();
    assert!(enabled.enabled && !enabled.inherits_wildcard);
    let count = received.load(Ordering::SeqCst);
    for fields in [
        vec![("model", "forbidden")],
        vec![("model", "allowed"), ("model", "forbidden")],
        vec![("model", "allowed"), ("stream", "true")],
    ] {
        let response = upload(canonical, relayna_key, &fields)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["code"],
            "policy_denied"
        );
    }
    store
        .patch_openai_route_config(
            route_id,
            serde_json::from_value(json!({"max_request_body_bytes":512})).unwrap(),
        )
        .await
        .unwrap();
    let response = upload(canonical, relayna_key, &valid).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    store
        .patch_openai_route_config(
            route_id,
            serde_json::from_value(json!({"max_request_body_bytes":audio.max_request_body_bytes}))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        received.load(Ordering::SeqCst),
        count,
        "denials stay at Relayna"
    );

    for (path, key) in [
        (canonical, relayna_key),
        ("/audio/transcriptions", "sk-audio-test-caller"),
    ] {
        let response = upload(path, key, &valid).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(
            response.json::<Value>().await.unwrap()["audio_body_preserved"],
            true
        );
    }
    store
        .set_openai_route_enabled(route_id, false)
        .await
        .unwrap()
        .unwrap();
    let response = upload(canonical, "sk-audio-test-caller", &valid)
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        "disabled_route"
    );
    assert_eq!(received.load(Ordering::SeqCst), count + 2);

    sqlx::query("UPDATE openai_route_settings SET enabled = $2, inherits_wildcard = $3, updated_at = $4 WHERE route_id = $1")
        .bind(route_id).bind(audio.enabled).bind(audio.inherits_wildcard).bind(audio.updated_at)
        .execute(store.pool()).await.unwrap();
    store
        .patch_litellm_passthrough_settings(
            serde_json::from_value(serde_json::to_value(previous_wildcard).unwrap()).unwrap(),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn native_providers_and_global_tasks_work_without_litellm() {
    use std::process::{Child, Command, Stdio};

    struct GatewayChild(Child);
    impl Drop for GatewayChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let (Ok(database), Ok(redis)) = (std::env::var("DATABASE_URL"), std::env::var("REDIS_URL"))
    else {
        eprintln!("skipping native provider and global task coverage: DATABASE_URL and REDIS_URL required");
        return;
    };
    let parent = sqlx::PgPool::connect(&database).await.unwrap();
    let name = format!("native_{}", Uuid::new_v4().simple());
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&parent)
        .await
        .unwrap();
    let mut url = url::Url::parse(&database).unwrap();
    url.set_path(&name);
    let store = PostgresStore::connect(url.as_str()).await.unwrap();
    let operator = gateway_core::OperatorTokenMaterial::generate().unwrap();
    gateway_core::OperatorTokenStore::bootstrap_operator_token(&store, &operator)
        .await
        .unwrap();
    let service = format!("global-task-{}", Uuid::new_v4().simple());
    let task = format!("{service}~first");
    let pending = format!("{service}~pending");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = format!("http://{}", listener.local_addr().unwrap());
    let completed = json!({
        "task_id": task,
        "event": {
            "task_id": task, "status": "completed", "event_id": "done",
            "result": {"value": 42, "_relayna_artifacts": {"notes.txt": "aGVsbG8K"}}
        }
    });
    let upstream_app = Router::new().fallback(any({
        let task = task.clone();
        let pending = pending.clone();
        move |OriginalUri(uri): OriginalUri, headers: HeaderMap, body: Bytes| {
            let task = task.clone();
            let pending = pending.clone();
            let completed = completed.clone();
            async move {
                let path = uri.path();
                match path {
                    "/v1/chat/completions" => {
                        assert_eq!(headers["authorization"], "Bearer native-openai");
                        assert!(!headers.contains_key("x-api-key"));
                        assert!(!headers.contains_key("x-customer-id"));
                        return Json(json!({"native": "openai", "choices": [], "usage": {"total_tokens": 7}})).into_response();
                    }
                    "/v1/messages" => {
                        assert_eq!(headers["x-api-key"], "native-anthropic");
                        assert_eq!(headers["anthropic-version"], "2023-06-01");
                        assert!(!headers.contains_key("authorization"));
                        assert!(!headers.contains_key("x-customer-id"));
                        return Json(json!({"native": "anthropic", "content": []})).into_response();
                    }
                    "/tasks" => {
                        assert_eq!(headers["authorization"], "Bearer test-service-credential");
                        assert!(uri.query().is_none());
                        let body: Value = serde_json::from_slice(&body).unwrap();
                        assert_eq!(body["task_id"], task);
                        return (StatusCode::ACCEPTED, Json(json!({"task_id": task}))).into_response();
                    }
                    _ => {}
                }
                assert_eq!(headers["authorization"], "Bearer test-service-credential");
                if path == format!("/status/{task}") {
                    Json(completed).into_response()
                } else if path == format!("/status/{pending}") {
                    Json(json!({"task_id": pending, "event": {"task_id": pending, "status": "processing"}})).into_response()
                } else if path == format!("/events/{task}") {
                    assert_eq!(headers["last-event-id"], "running");
                    ([("content-type", "text/event-stream")],
                     format!("id: done\nevent: status\ndata: {}\n\n", completed["event"]))
                        .into_response()
                } else {
                    StatusCode::NOT_FOUND.into_response()
                }
            }
        }
    }));
    let mock = tokio::spawn(async move { axum::serve(listener, upstream_app).await.unwrap() });
    store
        .create_service(
            serde_json::from_value(json!({
                "name": service,
                "route_pattern": format!("/services/{service}/*"),
                "upstream_base_url": upstream,
                "credential": "test-service-credential",
                "access": {"relayna_tasks": true},
                "allowed_methods": ["GET", "POST"],
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let project = store
        .create_project(ProjectCreateRequest {
            name: format!("native-provider-{}", Uuid::new_v4()),
        })
        .await
        .unwrap();
    store
        .upsert_policy_layer(AdminPolicyLayerUpsert {
            kind: PolicyLayerKind::Project,
            scope_id: Some(project.id.to_string()),
            policy: KeyPolicyPatch::default(),
            guardrail_policy: Default::default(),
        })
        .await
        .unwrap();
    let mut keys = Vec::new();
    let replacement = format!("replacement-{}", Uuid::new_v4().simple());
    for allowed_services in [vec![service.clone(), replacement.clone()], Vec::new()] {
        let material = VirtualKeyMaterial::generate().unwrap();
        store
            .create_admin_key(
                AdminKeyCreate {
                    name: None,
                    owner_type: AdminKeyOwnerType::Project,
                    project_id: Some(project.id),
                    service_names: Vec::new(),
                    preset: None,
                    expires_at: None,
                    rotation_due_at: None,
                    policy: KeyPolicyPatch {
                        allowed_routes: Some(vec![
                            "/services/*".into(),
                            "/v1/chat/completions".into(),
                            "/v1/messages".into(),
                            "/v1/responses".into(),
                        ]),
                        allowed_providers: Some(vec![
                            "internal-service".into(),
                            "openai-compatible".into(),
                            "anthropic".into(),
                            "litellm".into(),
                        ]),
                        allowed_services: Some(allowed_services),
                        allow_streaming: Some(true),
                        ..KeyPolicyPatch::default()
                    },
                    guardrail_policy: GuardrailPolicy::default(),
                },
                &material,
            )
            .await
            .unwrap();
        keys.push(material);
    }

    let proxy = format!("127.0.0.1:{}", unused_port());
    let control = format!("127.0.0.1:{}", unused_port());
    let child = GatewayChild(
        Command::new(env!("CARGO_BIN_EXE_gateway-api"))
            .env("DATABASE_URL", url.as_str())
            .env("REDIS_URL", &redis)
            .env("LOG_LEVEL", "error")
            .env_remove("LITELLM_BASE_URL")
            .env_remove("LITELLM_SERVICE_KEY")
            .env_remove("GATEWAY_PREFER_DIRECT_OPENAI")
            .env("GATEWAY_BIND_ADDR", &proxy)
            .env("GATEWAY_CONTROL_BIND_ADDR", &control)
            .env_remove("DIRECT_OPENAI_BASE_URL")
            .env_remove("DIRECT_OPENAI_SERVICE_KEY")
            .env_remove("DIRECT_ANTHROPIC_BASE_URL")
            .env_remove("DIRECT_ANTHROPIC_SERVICE_KEY")
            .env("ENTRA_AUTH_ENABLED", "false")
            .env("APIGEE_TRUSTED_HEADER_ENABLED", "false")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    wait_until_ready(&client, &format!("http://{control}")).await;
    wait_for_proxy_listener(&proxy).await;
    let proxy = format!("http://{proxy}");
    let key = &keys[0].raw_key;
    let mut connections = Vec::new();
    for (kind, credential) in [
        ("openai-compatible", "native-openai"),
        ("anthropic", "native-anthropic"),
    ] {
        let connection = store
            .create_provider_config(
                serde_json::from_value(json!({
                    "provider": kind,
                    "name": format!("native-{}", Uuid::new_v4()),
                    "base_url": upstream,
                    "credential": credential,
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        assert!(connection.credential_configured);
        assert!(!serde_json::to_string(&connection)
            .unwrap()
            .contains(credential));
        let duplicate = store
            .create_provider_config(
                serde_json::from_value(json!({
                    "provider": kind,
                    "name": format!("native-duplicate-{}", Uuid::new_v4()),
                    "base_url": upstream,
                    "credential": credential,
                }))
                .unwrap(),
            )
            .await;
        assert_eq!(
            duplicate,
            Err(gateway_core::GatewayError::DuplicateProviderConfig)
        );
        connections.push(connection.id);
    }
    for (path, provider) in [
        ("/chat/completions", "openai"),
        ("/v1/messages", "anthropic"),
    ] {
        let response = client
            .post(format!("{proxy}{path}"))
            .bearer_auth(key)
            .header("x-api-key", "client-supplied-key")
            .header("x-customer-id", "tenant-a")
            .header("x-litellm-customer-id", "separate-litellm-id")
            .json(&json!({"model": "test-model", "messages": [], "max_tokens": 12}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.json::<Value>().await.unwrap()["native"], provider);
    }
    let invalid = client
        .post(format!("{proxy}/v1/chat/completions"))
        .bearer_auth(key)
        .header("x-customer-id", "tenant-a")
        .header("x-customer-id", "tenant-b")
        .json(&json!({"model": "test-model", "messages": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        invalid.json::<Value>().await.unwrap()["error"]["code"],
        "invalid_customer_id"
    );
    time::timeout(Duration::from_secs(5), async {
        loop {
            let usage = sqlx::query_as::<_, (String, String, Option<i64>)>(
                "SELECT provider, customer_id, total_tokens FROM usage_events WHERE project_id = $1 AND customer_id IS NOT NULL ORDER BY provider",
            )
            .bind(project.id)
            .fetch_all(store.pool())
            .await.unwrap();
            if usage.len() >= 2 {
                assert_eq!(usage, [
                    ("anthropic".into(), "tenant-a".into(), None),
                    ("openai-compatible".into(), "tenant-a".into(), Some(7)),
                ]);
                break;
            }
            time::sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("Gateway customer attribution persisted for native providers");
    exercise_takeovers(
        &store,
        &client,
        &proxy,
        (&control, &operator),
        &keys,
        &replacement,
        connections[0],
    )
    .await;
    let disabled = send_json(
        &client,
        &proxy,
        "/v1/chat/completions",
        Some(key),
        json!({"model": "test-model", "messages": []}),
    )
    .await;
    assert!(!disabled.status().is_success());
    for connection in connections {
        assert!(store.delete_provider_config(connection).await.unwrap());
    }
    let submit = format!("/v1/tasks?service={service}");
    for (id, expected) in [
        ("different-service~first", StatusCode::BAD_REQUEST),
        (&task, StatusCode::ACCEPTED),
    ] {
        let response = send_json(
            &client,
            &proxy,
            &submit,
            Some(key),
            json!({"task_id":id, "payload":{"value":21}}),
        )
        .await;
        assert_eq!(response.status(), expected);
        if expected == StatusCode::ACCEPTED {
            assert_eq!(response.json::<Value>().await.unwrap()["task_id"], task);
        }
    }
    let get = |suffix: &str| {
        client
            .get(format!("{proxy}/v1/tasks/{task}{suffix}"))
            .bearer_auth(key)
    };
    let status: Value = get("")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["event"]["result"]["value"], 42);
    let events = get("/events")
        .header("last-event-id", "running")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(events.contains("id: done"));
    task_service::check_revision_usage(&client, &proxy, &store, project.id).await;
    portable_services::check_profiles(&client, &proxy, &store, project.id, key).await;
    let result: Value = get("/result")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result, json!({"task_id": task, "result":{"value":42}}));
    let artifacts: Value = get("/artifacts")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(artifacts["artifacts"], json!(["notes.txt"]));
    let download = get("/artifacts/notes.txt")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        download.headers()["content-disposition"],
        "attachment; filename=\"notes.txt\""
    );
    assert_eq!(download.bytes().await.unwrap(), "hello\n");
    assert_eq!(
        get("/artifacts/missing.txt").send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        client
            .get(format!("{proxy}/v1/tasks/{pending}/result"))
            .bearer_auth(key)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        client
            .get(format!("{proxy}/v1/tasks/{task}/artifacts/notes.txt"))
            .bearer_auth(&keys[1].raw_key)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    mock.abort();
    drop(child);
    store.pool().close().await;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE {name} WITH (FORCE)"
    )))
    .execute(&parent)
    .await
    .unwrap();
}

async fn exercise_takeovers(
    store: &PostgresStore,
    client: &reqwest::Client,
    proxy: &str,
    (control, operator): (&str, &gateway_core::OperatorTokenMaterial),
    keys: &[VirtualKeyMaterial],
    replacement: &str,
    native_id: Uuid,
) {
    let actor: Uuid = sqlx::query_scalar("SELECT id FROM operator_tokens WHERE token_prefix=$1")
        .bind(&operator.token_prefix)
        .fetch_one(store.pool())
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let owner = store
        .create_provider_config(
            serde_json::from_value(json!({
                "provider":"vllm","service_name":replacement,"name":replacement,
                "base_url":base_url,
                "credential":"replacement-fixture"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let app = Router::new().fallback(post(
        |OriginalUri(uri): OriginalUri, headers: HeaderMap| async move {
            assert_eq!(headers["authorization"], "Bearer replacement-fixture");
            assert!(!headers.contains_key("x-api-key"));
            assert!(!headers.contains_key("api-key"));
            if uri.path() == "/v1/messages" {
                assert_eq!(headers["anthropic-version"], "2023-06-01");
            }
            Json(json!({"replacement":uri.to_string(),"usage":{"total_tokens":9}}))
        },
    ));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let api = format!("http://{control}/admin-ui/admin/provider-routes");
    let post_change = |route: &str, body: Value| {
        client
            .post(format!("{api}/{route}/takeover"))
            .bearer_auth(&operator.raw_token)
            .json(&body)
            .send()
    };
    let messages =
        json!({"action":"assign","provider_id":owner.id,"confirmed_path":"/v1/messages"});
    assert_eq!(
        client
            .post(format!("{api}/messages/takeover"))
            .json(&messages)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post_change("responses", messages.clone())
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let invalid_disable = json!({"action":"assign", "provider_id":owner.id,
        "confirmed_path":"/v1/messages","disable_native_id":native_id});
    assert_eq!(
        post_change("messages", invalid_disable)
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert!(
        store
            .get_provider_config(native_id)
            .await
            .unwrap()
            .unwrap()
            .enabled
    );
    let assigned = post_change("messages", messages.clone())
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let mut revision = assigned["owner"]["revision"].clone();
    assert_eq!(
        post_change("messages", messages.clone())
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        store.delete_provider_config(owner.id).await.unwrap_err(),
        gateway_core::GatewayError::ProviderConfigInUse
    );
    let inventory = client
        .get(&api)
        .bearer_auth(&operator.raw_token)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(inventory["upstreams"]["/v1/messages"], "internal-service");
    assert_eq!(inventory["owners"]["/v1/messages"]["revision"], revision);
    assert!(!inventory.to_string().contains("replacement-fixture"));
    let invoke = |path: &str, index: usize| {
        client
            .post(format!("{proxy}{path}"))
            .bearer_auth(&keys[index].raw_key)
            .header("x-api-key", "client-fixture")
            .header("api-key", "client-fixture")
            .json(&json!({"model":"test-model","messages":[],"max_tokens":12}))
            .send()
    };
    assert_eq!(
        invoke("/messages", 1).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    for path in ["/messages?beta=1", "/v1/messages?beta=1"] {
        let result = invoke(path, 0)
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(result["replacement"], "/v1/messages?beta=1", "{result}");
    }
    let sibling = invoke("/chat/completions", 0)
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(sibling["native"], "openai");
    store
        .set_provider_config_enabled(owner.id, false)
        .await
        .unwrap();
    assert!(!invoke("/messages", 0).await.unwrap().status().is_success());
    store
        .set_provider_config_enabled(owner.id, true)
        .await
        .unwrap();
    let mut fallback = messages;
    fallback["expected_revision"] = revision.clone();
    fallback["fallback_when_disabled"] = json!(true);
    let updated = post_change("messages", fallback)
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let restore = |revision: Value| json!({"action":"restore","expected_revision":revision});
    assert_eq!(
        post_change("messages", restore(revision))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    revision = updated["owner"]["revision"].clone();
    store
        .set_provider_config_enabled(owner.id, false)
        .await
        .unwrap();
    assert_eq!(
        invoke("/messages", 0)
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()["native"],
        "anthropic"
    );
    post_change("messages", restore(revision))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    store
        .set_provider_config_enabled(owner.id, true)
        .await
        .unwrap();
    assert_eq!(
        invoke("/messages", 0)
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()["native"],
        "anthropic"
    );
    let assigned = post_change(
        "responses",
        json!({"action":"assign","provider_id":owner.id,
        "confirmed_path":"/v1/responses","disable_native_id":native_id}),
    )
    .await
    .unwrap()
    .json::<Value>()
    .await
    .unwrap();
    assert!(
        !store
            .get_provider_config(native_id)
            .await
            .unwrap()
            .unwrap()
            .enabled
    );
    let result = invoke("/responses", 0)
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(result["replacement"], "/v1/responses", "{result}");
    post_change("responses", restore(assigned["owner"]["revision"].clone()))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    // Pinning a legacy LiteLLM owner also forces managed mode, despite the
    // saved direct passthrough setting. Restore keeps that setting intact.
    let legacy = store
        .create_provider_config(
            serde_json::from_value(json!({
                "provider":"litellm","name":"legacy-owner","base_url":base_url,
                "credential":"replacement-fixture"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    store
        .set_anthropic_route_mode("messages", OpenAiRouteMode::DirectLiteLlmPassthrough)
        .await
        .unwrap();
    let pinned = post_change(
        "messages",
        json!({"action":"assign","provider_id":legacy.id,
        "confirmed_path":"/v1/messages"}),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json::<Value>()
    .await
    .unwrap();
    let result = invoke("/messages", 0)
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(result["replacement"], "/v1/messages", "{result}");
    assert!(!client
        .post(format!("{proxy}/messages"))
        .bearer_auth("invalid-fixture")
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .status()
        .is_success());
    post_change("messages", restore(pinned["owner"]["revision"].clone()))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    store.delete_provider_config(legacy.id).await.unwrap();
    let events = sqlx::query_scalar::<_,i64>("SELECT count(*) FROM audit_events WHERE actor_token_id=$1 AND target_type='provider_route'")
        .bind(actor).fetch_one(store.pool()).await.unwrap();
    assert_eq!(events, 7);
    time::timeout(Duration::from_secs(5),async {
        loop {
            let usage = sqlx::query_scalar::<_,i64>("SELECT count(*) FROM usage_events
                WHERE service_name=$1 AND provider='internal-service' AND route='/v1/responses' AND total_tokens=9")
                .bind(replacement).fetch_one(store.pool()).await.unwrap();
            if usage==1 { break; }
            time::sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("canonical usage attributed to the assigned service");
    store.delete_provider_config(owner.id).await.unwrap();
    server.abort();
}
