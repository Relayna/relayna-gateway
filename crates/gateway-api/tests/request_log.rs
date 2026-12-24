//! Real migrations, isolated PostgreSQL, async writer and Admin authorization.
//! All identifiers and encryption material are generated locally for this test.
#[path = "fixtures/isolated_database.rs"]
mod isolated_database;
use axum::{
    body::{to_bytes, Body},
    http::Request,
    Extension, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use gateway_api::{
    app,
    portal::{random_opaque_token, token_hash},
};
use gateway_core::{
    request_log::{CaptureSink, Format},
    traffic::{TrafficRequest, TrafficStore},
    OperatorTokenMaterial, OperatorTokenStore,
};
use gateway_store::{
    postgres::request_log::{KeyRing, RequestLogs},
    PostgresStore, RedisReadiness,
};
use gateway_time::Timestamp;
use serde_json::{json, Value};
use std::{collections::HashSet, time::Duration};
use tower::ServiceExt;
use uuid::Uuid;

struct User {
    member: Uuid,
    session: String,
    csrf: String,
}
impl User {
    async fn new(pool: &sqlx::PgPool) -> Self {
        let user = Self {
            member: Uuid::new_v4(),
            session: random_opaque_token(),
            csrf: random_opaque_token(),
        };
        sqlx::query(
            "INSERT INTO portal_members(id,tenant_id,object_id,status,roles)
             VALUES($1,'test',$2,'active',ARRAY['admin'])",
        )
        .bind(user.member)
        .bind(user.member.to_string())
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO portal_sessions(session_hash,member_id,csrf_hash,expires_at)
             VALUES($1,$2,$3,now()+interval '1 hour')",
        )
        .bind(token_hash(&user.session))
        .bind(user.member)
        .bind(token_hash(&user.csrf))
        .execute(pool)
        .await
        .unwrap();
        user
    }
}
#[derive(Clone, Copy)]
enum Actor<'a> {
    Token(&'a str),
    User(&'a User),
    InvalidCsrf(&'a User),
    Missing,
}

async fn call(
    app: &Router,
    actor: Actor<'_>,
    method: &str,
    path: &str,
    body: Value,
    expected: u16,
) -> Value {
    let mut rq = Request::builder()
        .method(method)
        .uri(format!("/admin-ui/admin/request-logs/{path}"))
        .header("content-type", "application/json");
    match actor {
        Actor::User(u) | Actor::InvalidCsrf(u) => {
            rq = rq.header("cookie", format!("relayna_portal_session={}", u.session));
            if matches!(actor, Actor::User(_)) {
                rq = rq.header("x-csrf-token", &u.csrf);
            }
        }
        Actor::Token(t) => rq = rq.header("authorization", format!("Bearer {t}")),
        Actor::Missing => {}
    };
    let response = app
        .clone()
        .oneshot(rq.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), expected, "{method} {path}");
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    let b = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    serde_json::from_slice(&b).unwrap()
}

fn capture(sink: &CaptureSink, row: &TrafficRequest, body: &Value) {
    let mut c = sink
        .start(
            "internal-service",
            None,
            Some("orders"),
            false,
            Format::Json,
        )
        .unwrap();
    c.request(body.to_string().as_bytes(), true);
    c.response_headers(Format::Json);
    c.response(
        json!({"email":body["email"],"result":"ok"})
            .to_string()
            .as_bytes(),
        true,
    );
    assert!(sink.submit(row.id, row.completed_at.unwrap(), false, c));
}

async fn wait_for_parts(store: &PostgresStore, id: Uuid) {
    for _ in 0..100 {
        if sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM request_log_parts WHERE traffic_id=$1",
        )
        .bind(id)
        .fetch_one(store.pool())
        .await
        .unwrap()
            == 2
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("request log worker did not persist the pair")
}

#[tokio::test]
async fn audit_before_release_filter_group_expire_and_fail_closed() {
    let Ok(database) = std::env::var("DATABASE_URL") else {
        return;
    };
    let parent = sqlx::PgPool::connect(&database).await.unwrap();
    let name = format!("logs_{}", Uuid::new_v4().simple());
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&parent)
        .await
        .unwrap();
    let mut url = url::Url::parse(&database).unwrap();
    url.set_path(&name);
    let _cleanup = isolated_database::TestDatabase {
        url: database,
        name,
    };
    let pool = sqlx::PgPool::connect(url.as_str()).await.unwrap();
    let migrator = sqlx::migrate!("../gateway-store/migrations");
    migrator.run_to(20261218000300, &pool).await.unwrap();
    let before = PostgresStore::new(pool.clone());
    let project = Uuid::new_v4();
    sqlx::query("INSERT INTO projects(id,name) VALUES($1,'Warehouse')")
        .bind(project)
        .execute(&pool)
        .await
        .unwrap();
    let base = TrafficRequest {
        completed: true,
        completed_at: Some(Timestamp::now()),
        method: "POST".into(),
        request_id: "repeated".into(),
        project_id: Some(project),
        client_status: Some(200),
        elapsed_ms: 540,
        service: Some("orders".into()),
        provider: Some("internal-service".into()),
        key_id: Some(Uuid::new_v4()),
        ..Default::default()
    };
    before.insert_traffic(&base).await.unwrap();
    let store = PostgresStore::connect(url.as_str()).await.unwrap();
    migrator.run(&pool).await.unwrap();
    let token = OperatorTokenMaterial::generate().unwrap();
    store.bootstrap_operator_token(&token).await.unwrap();
    sqlx::query("UPDATE operator_tokens SET scopes=ARRAY['usage:read']")
        .execute(&pool)
        .await
        .unwrap();
    let alice = User::new(&pool).await;
    let bob = User::new(&pool).await;
    let human = Actor::User(&alice);
    let admin = Actor::User(&bob);
    let reader = Actor::Token(&token.raw_token);
    let mut bytes = [0; 32];
    openssl::rand::rand_bytes(&mut bytes).unwrap();
    let keys = KeyRing::parse(
        json!({"active":"test","keys":{"test":STANDARD.encode(bytes)}})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    let (logs, sink, queue) = RequestLogs::new(&store, Some(keys), HashSet::from([alice.member]));
    logs.refresh().await.unwrap();
    let (no_keys, old_sink, mut old_queue) = RequestLogs::new(&store, None, HashSet::new());
    no_keys.refresh().await.unwrap();
    let worker = tokio::spawn(logs.clone().run(queue));
    let router = app::router(
        store.clone(),
        RedisReadiness::new("redis://127.0.0.1").unwrap(),
    );
    let app = router.clone().layer(Extension(logs.clone()));
    let plain = router.layer(Extension(no_keys.clone()));
    call(&app, Actor::Missing, "GET", "settings", Value::Null, 401).await;
    call(&app, reader, "GET", "settings", Value::Null, 403).await;
    let v = call(&app, admin, "GET", "settings", Value::Null, 200).await;
    assert_eq!(v["encryption_ready"], true);
    assert_eq!(v["reveal_ready"], true);
    assert_eq!(v["settings"]["retain_originals"], false);
    let mut settings = json!({"revision":v["revision"],"settings":v["settings"]});
    settings["settings"]["services"] = json!({"orders":{"retain_originals":true,"allow_reveal":true,"retention_days":2,"original_hours":1}});
    call(&plain, admin, "PUT", "settings", settings.clone(), 400).await;
    call(&app, human, "PUT", "settings", json!({}), 400).await;
    let changed = call(&app, human, "PUT", "settings", settings.clone(), 200).await;
    assert_eq!(changed["revision"], 2);
    call(&app, human, "PUT", "settings", settings.clone(), 409).await;
    let email = format!("{}@example.invalid", Uuid::new_v4().simple());
    let payload = json!({"email":email,"password":Uuid::new_v4(),"ok":true});
    // An out-of-date replica may have started a capture before the edit.
    capture(&old_sink, &base, &payload);
    no_keys
        .record(old_queue.recv().await.unwrap().prepare())
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM request_log_parts")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    let row = TrafficRequest {
        id: Uuid::new_v4(),
        completed_at: Some(Timestamp::now()),
        ..base.clone()
    };
    store.insert_traffic(&row).await.unwrap();
    capture(&sink, &row, &payload);
    wait_for_parts(&store, row.id).await;
    let mut failed = TrafficRequest {
        id: Uuid::new_v4(),
        completed_at: Some(Timestamp::now()),
        client_status: Some(429),
        elapsed_ms: 4,
        ..base.clone()
    };
    failed.diagnostics.failure_code = Some("rate_limit_exceeded".into());
    failed.diagnostics.failure_source = Some("gateway".into());
    store.insert_traffic(&failed).await.unwrap();
    let from = base.started_at - time::Duration::minutes(1);
    let query = json!({"from":from,"to":Timestamp::now(),"group_by":["project","key"],"order":"failures","project_id":project,"search":"repeated"});
    let page = call(&app, human, "POST", "search", query.clone(), 200).await;
    assert_eq!(page["total"], 3);
    assert_eq!(page["failures"], 1);
    assert_eq!(page["rows"][0]["outcome"], "blocked");
    assert_eq!(page["rows"][0]["group_0"], 3);
    assert_eq!(page["rows"][0]["group_1"], 3);
    assert_eq!(page["rows"][0]["failures_1"], 1);
    assert_eq!(page["can_reveal"], true);
    assert!(page["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["content"] == "redacted"));
    assert!(!page.to_string().contains(&email));
    assert!(!page.to_string().contains("EMAIL_1"));
    let metadata = call(&app, reader, "POST", "search", query.clone(), 200).await;
    assert_eq!(metadata["rows"][0]["content"], "restricted");
    assert_eq!(metadata["can_read"], false);
    let mut filter = query.clone();
    filter["filters"] =
        json!({"content":["redacted"],"service":["orders"],"kind":["service"],"http":["2xx"]});
    call(&app, reader, "POST", "search", filter.clone(), 400).await;
    let filtered = call(&app, admin, "POST", "search", filter.clone(), 200).await;
    assert_eq!(filtered["total"], 1);
    assert_eq!(filtered["rows"][0]["id"], row.id.to_string());
    for facet in [
        "project",
        "key",
        "provider",
        "connection",
        "service",
        "kind",
        "outcome",
        "latency",
        "content",
        "status",
        "http",
        "model",
    ] {
        filter["facet"] = json!(facet);
        assert!(
            !call(&app, admin, "POST", "search", filter.clone(), 200).await["rows"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    filter["facet"] = json!("project");
    filter["find"] = json!("ware");
    assert_eq!(
        call(&app, human, "POST", "search", filter.clone(), 200).await["rows"][0]["label"],
        "Warehouse"
    );
    filter["project_id"] = json!(Uuid::new_v4());
    assert_eq!(
        call(&app, admin, "POST", "search", filter.clone(), 200).await["total"],
        0
    );
    for value in [
        json!(["project", "project"]),
        json!(["unknown"]),
        json!(["key", "project", "service"]),
    ] {
        filter["group_by"] = value;
        call(&app, admin, "POST", "search", filter.clone(), 400).await;
    }
    let preview = format!("{}/preview", row.id);
    let reveal = format!("{}/reveal", row.id);
    let req = json!({"side":"request"});
    let confirm = json!({"side":"request","confirm":true,"reason":"incident"});
    call(&app, reader, "POST", &preview, req.clone(), 403).await;
    sqlx::query("UPDATE operator_tokens SET scopes=ARRAY['*']")
        .execute(&pool)
        .await
        .unwrap();
    let admin = Actor::Token(&token.raw_token);
    call(
        &app,
        Actor::InvalidCsrf(&alice),
        "POST",
        &reveal,
        confirm.clone(),
        403,
    )
    .await;
    call(&app, admin, "POST", &reveal, confirm.clone(), 403).await;
    call(
        &app,
        Actor::User(&bob),
        "POST",
        &reveal,
        confirm.clone(),
        403,
    )
    .await;
    call(&app, human, "POST", &reveal, req.clone(), 400).await;
    call(
        &app,
        human,
        "POST",
        &reveal,
        json!({"side":"request","reason":"incident","confirm":false}),
        400,
    )
    .await;
    call(
        &app,
        human,
        "POST",
        &reveal,
        json!({"side":"both","reason":"arbitrary","confirm":true}),
        400,
    )
    .await;
    call(
        &app,
        human,
        "POST",
        &format!("{}/preview", base.id),
        req.clone(),
        404,
    )
    .await;
    let safe = call(&app, human, "POST", &preview, req.clone(), 200).await;
    assert_eq!(safe["value"], json!({"email":"[EMAIL_1]","ok":true}));
    assert_eq!(safe["can_reveal"], true);
    assert_eq!(
        call(&app, admin, "POST", &preview, req.clone(), 200).await["can_reveal"],
        false
    );
    let raw = call(&app, human, "POST", &reveal, confirm.clone(), 200).await;
    assert_eq!(raw["value"], json!({"email":email,"ok":true}));
    let mut answer = confirm.clone();
    answer["side"] = json!("response");
    answer["reason"] = json!("support");
    let response = call(&app, human, "POST", &reveal, answer.clone(), 200).await;
    assert_eq!(response["value"]["result"], "ok");
    let audits = sqlx::query_scalar::<_, String>(
        "SELECT row_to_json(a)::text FROM audit_events a
         WHERE target_id=$1 AND action LIKE 'request_logs:%'",
    )
    .bind(row.id.to_string())
    .fetch_all(&pool)
    .await
    .unwrap()
    .join(" ");
    assert!(
        audits.contains("incident")
            && audits.contains("granted")
            && audits.contains("denied")
            && audits.contains(&alice.member.to_string())
    );
    assert!(
        !audits.contains(&email) && !audits.contains("EMAIL_1") && !audits.contains(&alice.session)
    );
    let bytes = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT ciphertext FROM request_log_originals WHERE traffic_id=$1 AND side='request'",
    )
    .bind(row.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!bytes.windows(email.len()).any(|v| v == email.as_bytes()));
    sqlx::query("ALTER TABLE audit_events ADD CONSTRAINT test_audit_down CHECK (action NOT LIKE 'request_logs:%') NOT VALID")
        .execute(&pool).await.unwrap();
    for (path, input) in [(&preview, req.clone()), (&reveal, confirm.clone())] {
        let failure = call(&app, human, "POST", path, input, 502).await;
        assert!(!failure.to_string().contains(&email));
    }
    settings["revision"] = json!(2);
    call(&app, human, "PUT", "settings", settings.clone(), 502).await;
    assert_eq!(logs.settings().await.unwrap().revision, 2);
    sqlx::query("ALTER TABLE audit_events DROP CONSTRAINT test_audit_down")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE request_log_originals SET ciphertext=set_byte(ciphertext,14,255-get_byte(ciphertext,14))
         WHERE side='response'",
    ).execute(&pool).await.unwrap();
    call(&app, human, "POST", &reveal, answer, 502).await;
    sqlx::query("UPDATE request_log_originals SET expires_at=now()-interval '1 minute'")
        .execute(&pool)
        .await
        .unwrap();
    call(&app, human, "POST", &reveal, confirm, 404).await;
    assert_eq!(
        call(&app, human, "POST", &preview, req.clone(), 200).await["can_reveal"],
        false
    );
    sqlx::query("UPDATE request_log_parts SET expires_at=now()-interval '1 minute'")
        .execute(&pool)
        .await
        .unwrap();
    let expired = call(&app, human, "POST", &preview, req, 200).await;
    assert_eq!(expired["state"], "expired");
    assert!(expired["value"].is_null());
    logs.prune().await.unwrap();
    for sql in [
        "SELECT count(*) FROM request_log_originals",
        "SELECT count(*) FROM request_log_parts WHERE preview IS NOT NULL",
    ] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(sql)
                .fetch_one(&pool)
                .await
                .unwrap(),
            0
        );
    }
    settings["settings"]["services"]["orders"]["response"] = json!(false);
    call(&app, admin, "PUT", "settings", settings.clone(), 200).await;
    capture(&sink, &failed, &payload);
    wait_for_parts(&store, failed.id).await;
    let path = format!("{}/preview", failed.id);
    assert_eq!(
        call(&app, human, "POST", &path, json!({"side":"response"}), 200).await["state"],
        "disabled"
    );
    settings["revision"] = json!(3);
    // Both old and new policies must be honored, even for records that have
    // not yet reached their original expiry date.
    settings["settings"]["providers"] = json!({"internal-service":{"request":false}});
    settings["settings"]["services"]["orders"]["request"] = json!(true);
    call(&app, human, "PUT", "settings", settings.clone(), 200).await;
    let result = call(&app, human, "POST", "search", query.clone(), 200).await;
    let prior = result["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == failed.id.to_string())
        .unwrap();
    assert_eq!(prior["request_state"], "disabled");
    assert_eq!(
        call(&app, human, "POST", &path, json!({"side":"request"}), 200).await["state"],
        "disabled"
    );
    settings["revision"] = json!(4);
    settings["settings"]["providers"] = json!({});
    settings["settings"]["rules"] = json!([{"kind":"field","path":"email","action":"remove"}]);
    call(&app, human, "PUT", "settings", settings, 200).await;
    assert_eq!(
        call(&app, human, "POST", &path, json!({"side":"request"}), 200).await["state"],
        "disabled"
    );
    let mut disabled = call(&app, human, "GET", "settings", Value::Null, 200).await;
    disabled["settings"]["enabled"] = json!(false);
    // A missing key mount must not prevent an emergency shutoff.
    call(
        &plain,
        human,
        "PUT",
        "settings",
        json!({"revision":disabled["revision"],"settings":disabled["settings"]}),
        200,
    )
    .await;
    drop(sink);
    worker.await.unwrap();
    exercise_large_search(&store, &logs).await;
}

async fn exercise_large_search(store: &PostgresStore, logs: &RequestLogs) {
    // Opt into a larger local run without adding a timing-dependent CI assertion.
    let count: i32 = if std::env::var_os("GATEWAY_REQUEST_LOG_LOAD_TEST").is_some() {
        100_000
    } else {
        1_200
    };
    let project = Uuid::new_v4();
    let from = Timestamp::now() - time::Duration::minutes(1);
    sqlx::query(
        "INSERT INTO request_traffic(id,instance_id,request_id,started_at,completed_at,protocol,
        project_id,service,client_status,failed,record)
        SELECT gen_random_uuid(),'fixture','same-id',now()-interval '1 second',now(),'http',$1,'orders',
        CASE WHEN n%10=0 THEN 503 ELSE 200 END,n%10=0,
        jsonb_build_object('method','POST','elapsed_ms',n,'attempts',1,'streaming',false,
        'provider','internal-service','endpoint','/services/orders/*','diagnostics',jsonb_build_object('outcome','completed'))
        FROM generate_series(1,$2::int) n",
    )
    .bind(project)
    .bind(count)
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO request_log_parts(traffic_id,side,revision,format,source_bytes,state,reason,expires_at)
        SELECT t.id,s.side,cfg.revision,'json',0,'not_captured','empty',now()+interval '1 day'
        FROM request_traffic t CROSS JOIN request_log_settings cfg
        CROSS JOIN (VALUES('request'),('response')) s(side) WHERE project_id=$1",
    )
    .bind(project)
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query("ANALYZE request_traffic")
        .execute(store.pool())
        .await
        .unwrap();
    sqlx::query("ANALYZE request_log_parts")
        .execute(store.pool())
        .await
        .unwrap();
    let mut filter = json!({"from":from,"to":Timestamp::now(),"project_id":project,"group_by":["service","provider"],"order":"slowest"});
    let start = std::time::Instant::now();
    let page = logs
        .search(serde_json::from_value(filter.clone()).unwrap(), true, false)
        .await
        .unwrap();
    assert_eq!(page.total, i64::from(count));
    assert_eq!(page.rows.len(), 100);
    assert_eq!(page.rows[0]["duration"], count);
    assert_eq!(
        page.rows[0]["timings"],
        json!([]),
        "legacy record lacks timings"
    );
    assert_eq!(page.rows[0]["group_1"], count);
    assert_eq!(page.rows[0]["failures_0"], count / 10);
    assert_eq!(page.rows[0]["content"], "not_captured");
    let first = start.elapsed();
    filter["offset"] = json!(100);
    let next = logs
        .search(serde_json::from_value(filter.clone()).unwrap(), true, false)
        .await
        .unwrap();
    assert_eq!(next.rows[0]["duration"], count - 100);
    let ids = page
        .rows
        .iter()
        .chain(&next.rows)
        .map(|r| r["id"].as_str().unwrap())
        .collect::<HashSet<_>>();
    assert_eq!(ids.len(), 200);
    filter["order"] = json!("oldest");
    filter["offset"] = json!(0);
    filter["filters"] = json!({"outcome":["failed"],"latency":["normal","slow"]});
    let filtered = logs
        .search(serde_json::from_value(filter.clone()).unwrap(), true, false)
        .await
        .unwrap();
    assert_eq!(filtered.total, i64::from(count / 10 - 49));
    assert_eq!(filtered.failures, filtered.total);
    filter["facet"] = json!("outcome");
    let options = logs
        .search(serde_json::from_value(filter).unwrap(), true, false)
        .await
        .unwrap();
    assert_eq!(options.rows.len(), 2);
    eprintln!(
        "Synthetic request log, {count} rows. First grouped page {first:?}, four queries {:?}",
        start.elapsed()
    );
}
