//! Exercise the control router against a fresh database and a local signing authority.
use axum::{
    body::{to_bytes, Body},
    http::Request,
    routing::get,
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use gateway_api::app::router_with_identity;
use gateway_core::{
    auth::Authenticator, evaluate_policy, AdminKeyStore, AdminPolicyLayerStore, EntraAuthConfig,
    EntraJwtVerifier, GenerationFeatures, OperatorTokenMaterial, OperatorTokenStore, PolicyLookup,
    Provider, Route, SharedGatewayAuthRuntime,
};
use gateway_store::{PostgresStore, RedisReadiness};
use gateway_time::Timestamp;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    body: Value,
    expected: u16,
) -> Value {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status().as_u16(), expected, "{method} {path}");
    let no_store = response
        .headers()
        .get("cache-control")
        .is_some_and(|h| h == "no-store");
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    if expected >= 400 || bytes.is_empty() {
        return Value::Null;
    }
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    if path.starts_with("/admin-ui/admin/management-grants/") && path.ends_with("/keys") {
        assert!(no_store);
        for row in value.as_array().unwrap() {
            assert!(row.get("raw_key").is_none() && row.get("key_hash").is_none());
        }
    }
    if value.get("raw_key").is_some() {
        assert!(no_store);
    }
    value
}

#[tokio::test]
async fn workload_keys_are_scoped_audited_and_revocable() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping management test without DATABASE_URL");
        return;
    };
    let parent = sqlx::PgPool::connect(&url).await.unwrap();
    let db = format!("management_{}", Uuid::new_v4().simple());
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {db}")))
        .execute(&parent)
        .await
        .unwrap();
    let mut url = url::Url::parse(&url).unwrap();
    url.set_path(&db);
    let store = PostgresStore::connect(url.as_str()).await.unwrap();
    let project = Uuid::new_v4();
    sqlx::query("INSERT INTO projects(id,name) VALUES ($1,'managed')")
        .bind(project)
        .execute(store.pool())
        .await
        .unwrap();
    for name in ["orders", "other", "private"] {
        sqlx::query(
            "INSERT INTO service_registrations
                (name,route_pattern,upstream_base_url,enabled,openapi_endpoints)
             VALUES ($1,$2,'http://private.invalid',true,$3)",
        )
        .bind(name)
        .bind(format!("/services/{name}/*"))
        .bind(json!([
            {"method":"POST","path_template":"/submit"},
            {"method":"DELETE","path_template":"/cancel"}
        ]))
        .execute(store.pool())
        .await
        .unwrap();
        sqlx::query("INSERT INTO project_service_links(project_id,service_name) VALUES ($1,$2)")
            .bind(project)
            .bind(name)
            .execute(store.pool())
            .await
            .unwrap();
    }
    let layer = json!({
        "kind": "project",
        "scope_id": project,
        "policy": {
            "allowed_routes": ["/services/*"],
            "allowed_providers": ["internal-service"],
            "rpm_limit": 20
        }
    });
    store
        .upsert_policy_layer(serde_json::from_value(layer).unwrap())
        .await
        .unwrap();
    let admin = OperatorTokenMaterial::generate().unwrap();
    store
        .bootstrap_operator_token(&admin)
        .await
        .unwrap()
        .unwrap();
    let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
    let jwks = json!({"keys":[{"kty":"RSA","kid":"mgmt","use":"sig","alg":"RS256",
        "n":URL_SAFE_NO_PAD.encode(rsa.n().to_vec()),"e":URL_SAFE_NO_PAD.encode(rsa.e().to_vec())}]});
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", listener.local_addr().unwrap());
    let discovery = json!({"issuer":issuer,"jwks_uri":format!("{issuer}/keys")});
    let server = Router::new()
        .route("/discovery", get(move || async { Json(discovery) }))
        .route("/keys", get(move || async { Json(jwks) }));
    let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let tenant = Uuid::new_v4();
    let client = Uuid::new_v4();
    let object = Uuid::new_v4();
    let verifier = EntraJwtVerifier::new(EntraAuthConfig {
        tenant_id: tenant.to_string(),
        audience: "management-api".into(),
        issuer: issuer.clone(),
        oidc_discovery_url: format!("{issuer}/discovery"),
        required_scope: None,
        required_role: None,
        allowed_groups: vec![],
        accepted_algorithms: vec!["RS256".into()],
        relayna_key_header: "X-Relayna-Key".into(),
        jwks_cache_ttl_seconds: 300,
        clock_skew_seconds: 0,
    })
    .unwrap();
    let app = router_with_identity(
        store.clone(),
        RedisReadiness::new("redis://127.0.0.1:6379").unwrap(),
        None,
        Default::default(),
        SharedGatewayAuthRuntime::new(Default::default()).unwrap(),
        "http://localhost".into(),
        String::new(),
        None,
        Some(Arc::new(verifier)),
        Arc::new(Default::default()),
    );
    let signing_key =
        jsonwebtoken::EncodingKey::from_rsa_pem(&rsa.private_key_to_pem().unwrap()).unwrap();
    let sign = |role: &str, oid: Uuid, scope: Option<&str>| {
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
        header.kid = Some("mgmt".into());
        let claims = json!({"iss":issuer,"aud":"management-api","tid":tenant,"azp":client,"oid":oid,
            "ver":"2.0","roles":[role],"scp":scope,"exp":Timestamp::now().unix_timestamp()+3600});
        jsonwebtoken::encode(&header, &claims, &signing_key).unwrap()
    };
    let read = sign("gateway.services.read", object, None);
    let manage = sign("gateway.keys.manage", object, None);
    let monitor = sign("gateway.monitor.read", object, None);
    let grants = "/admin-ui/admin/management-grants";
    let root = "/management/v1/services";
    let service = format!("{root}/orders");
    let keys = format!("{service}/keys");
    let mut grant = json!({"principal":{"tenant_id":tenant,"client_id":client,"object_id":object},
        "project_id":project,"service_name":"orders","limits":{"max_ttl_seconds":3600,"max_rpm":60,
        "max_monthly_budget_usd":100.0,"max_active_keys":1}});
    let created = call(&app, "POST", grants, &admin.raw_token, grant.clone(), 201).await;
    let grant_id = created["id"].as_str().unwrap();
    assert_eq!(
        call(&app, "GET", grants, &admin.raw_token, Value::Null, 200).await[0]["id"],
        grant_id
    );
    call(&app, "GET", root, &monitor, Value::Null, 403).await;
    call(&app, "GET", root, &manage, Value::Null, 403).await;
    call(&app, "GET", root, &admin.raw_token, Value::Null, 401).await;
    call(
        &app,
        "GET",
        root,
        &sign("gateway.services.read", object, Some("delegated")),
        Value::Null,
        403,
    )
    .await;
    assert_eq!(
        call(
            &app,
            "GET",
            root,
            &sign("gateway.services.read", Uuid::new_v4(), None),
            Value::Null,
            200
        )
        .await,
        json!([])
    );
    let info = call(&app, "GET", &service, &read, Value::Null, 200).await;
    assert_eq!(
        info,
        json!({"name":"orders","route_pattern":"/services/orders/*","allowed_methods":["POST"]})
    );
    assert_eq!(
        call(&app, "GET", root, &read, Value::Null, 200).await,
        json!([info])
    );
    let endpoints = call(
        &app,
        "GET",
        &format!("{service}/endpoints"),
        &read,
        Value::Null,
        200,
    )
    .await;
    assert_eq!(endpoints.as_array().unwrap().len(), 1);
    assert_eq!(endpoints[0]["path_template"], "/submit");
    call(
        &app,
        "GET",
        &format!("{root}/other"),
        &read,
        Value::Null,
        403,
    )
    .await;

    let request =
        json!({"name":"customer","expires_in_seconds":600,"rpm_limit":30,"monthly_budget_usd":40});
    for token in [&read, &monitor] {
        call(&app, "POST", &keys, token, request.clone(), 403).await;
    }
    call(
        &app,
        "POST",
        &keys,
        &manage,
        json!({"expires_in_seconds":60,"policy":{}}),
        422,
    )
    .await;
    for bad in [
        json!({"expires_in_seconds":3601}),
        json!({"expires_in_seconds":30,"rpm_limit":61}),
        json!({"expires_in_seconds":30,"monthly_budget_usd":101}),
    ] {
        call(&app, "POST", &keys, &manage, bad, 400).await;
    }
    let result = call(&app, "POST", &keys, &manage, request.clone(), 201).await;
    let id: Uuid = serde_json::from_value(result["key"]["id"].clone()).unwrap();
    let raw = result["raw_key"].as_str().unwrap();
    let auth = Authenticator::new(store.clone());
    assert_eq!(
        auth.authenticate_raw_key(Some(raw), Timestamp::now())
            .await
            .unwrap()
            .project_id,
        Some(project)
    );
    let edit = format!("{grants}/{grant_id}");
    let operator = &admin.raw_token;
    call(&app, "PATCH", &edit, &manage, json!({"limits":null}), 401).await;
    call(
        &app,
        "PATCH",
        &edit,
        operator,
        json!({"principal": grant["principal"]}),
        422,
    )
    .await;
    call(
        &app,
        "PATCH",
        &edit,
        operator,
        json!({"service_names":["other"]}),
        400,
    )
    .await;
    call(
        &app,
        "PATCH",
        &format!("{grants}/{}", Uuid::new_v4()),
        operator,
        json!({"limits":null}),
        404,
    )
    .await;
    let reduced = json!({"expected":grant, "limits":{"max_ttl_seconds":60,"max_rpm":10,
        "max_monthly_budget_usd":5,"max_active_keys":1}});
    let updated = call(&app, "PATCH", &edit, operator, reduced.clone(), 200).await;
    assert_eq!(updated["id"], grant_id);
    assert_eq!(updated["limits"]["max_rpm"], 10);
    call(&app, "PATCH", &edit, operator, reduced, 409).await;
    call(&app, "POST", &keys, &manage, request.clone(), 400).await;
    call(&app, "PATCH", &edit, operator, json!({"limits":null}), 200).await;
    call(&app, "GET", &keys, &manage, Value::Null, 403).await;
    let issued_keys = format!("{edit}/keys");
    call(&app, "GET", &issued_keys, &manage, Value::Null, 401).await;
    let issued = call(&app, "GET", &issued_keys, operator, Value::Null, 200).await;
    assert_eq!(issued[0]["id"], result["key"]["id"]);
    assert_eq!(issued[0]["project_name"], "managed");
    assert_eq!(issued[0]["project_detached"], false);
    assert_eq!(issued[0]["service_names"], json!(["orders"]));
    assert!(issued[0]["created_at"].is_string());
    assert!(!issued.to_string().contains(raw));
    let admin_keys = "/admin-ui/admin/keys";
    call(&app, "GET", admin_keys, &manage, Value::Null, 401).await;
    let inventory = call(&app, "GET", admin_keys, operator, Value::Null, 200).await;
    let mut issuer =
        json!({"id":grant_id, "client_id":client, "service_name":"orders", "deleted":false});
    assert_eq!(inventory[0]["id"], result["key"]["id"]);
    assert_eq!(inventory[0]["issuing_grant"], issuer);
    assert!(!inventory.to_string().contains(raw));
    assert!(result["key"].get("issuing_grant").is_none());
    assert!(auth
        .authenticate_raw_key(Some(raw), Timestamp::now())
        .await
        .is_ok());
    call(
        &app,
        "PATCH",
        &edit,
        operator,
        json!({"limits":grant["limits"]}),
        200,
    )
    .await;
    let edits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action='management_grants:update'
         AND target_id=$1 AND before_json->>'id'=$1 AND after_json->>'id'=$1",
    )
    .bind(grant_id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(edits, 3);
    let policy = store.policy_for_key(id).await.unwrap();
    assert_eq!(policy.rpm_limit, Some(20));
    assert_eq!(policy.monthly_budget_usd, Some(40.0));
    for (name, allowed) in [("orders", true), ("other", false)] {
        let features = GenerationFeatures {
            service_name: Some(name.into()),
            ..Default::default()
        };
        assert_eq!(
            evaluate_policy(
                &policy,
                Route::ServiceWildcard,
                Provider::InternalService,
                &features
            )
            .is_ok(),
            allowed
        );
    }
    assert!(evaluate_policy(
        &policy,
        Route::Responses,
        Provider::LiteLlm,
        &Default::default()
    )
    .is_err());
    let listed = call(&app, "GET", &keys, &manage, Value::Null, 200).await;
    assert!(listed == json!([result["key"]]) && !listed.to_string().contains(raw));
    let key_path = format!("{keys}/{id}");
    let second = Uuid::new_v4();
    grant["principal"]["object_id"] = json!(second);
    let second_grant = call(&app, "POST", grants, &admin.raw_token, grant.clone(), 201).await;
    let second_path = format!("{grants}/{}/keys", second_grant["id"].as_str().unwrap());
    assert_eq!(
        call(&app, "GET", &second_path, operator, Value::Null, 200).await,
        json!([])
    );
    let other = sign("gateway.keys.manage", second, None);
    assert_eq!(
        call(&app, "GET", &keys, &other, Value::Null, 200).await,
        json!([])
    );
    call(
        &app,
        "POST",
        &format!("{key_path}/revoke"),
        &other,
        Value::Null,
        404,
    )
    .await;
    grant["service_name"] = json!("other");
    grant["limits"] = Value::Null;
    call(&app, "POST", grants, &admin.raw_token, grant, 201).await;
    call(
        &app,
        "POST",
        &format!("{root}/other/keys"),
        &other,
        request.clone(),
        403,
    )
    .await;
    call(
        &app,
        "POST",
        &format!("{key_path}/disable"),
        &manage,
        Value::Null,
        200,
    )
    .await;
    assert!(auth
        .authenticate_raw_key(Some(raw), Timestamp::now())
        .await
        .is_err());
    call(&app, "POST", &keys, &manage, request.clone(), 409).await;
    call(
        &app,
        "POST",
        &format!("{key_path}/enable"),
        &manage,
        Value::Null,
        200,
    )
    .await;
    store.disable_admin_key(id).await.unwrap();
    call(
        &app,
        "POST",
        &format!("{key_path}/enable"),
        &manage,
        Value::Null,
        409,
    )
    .await;
    store.enable_admin_key(id).await.unwrap();
    let rotated = call(
        &app,
        "POST",
        &format!("{key_path}/rotate"),
        &manage,
        Value::Null,
        200,
    )
    .await;
    assert_eq!(rotated["key"]["id"], result["key"]["id"]);
    assert_eq!(rotated["key"]["expires_at"], result["key"]["expires_at"]);
    let new = rotated["raw_key"].as_str().unwrap();
    assert!(auth
        .authenticate_raw_key(Some(raw), Timestamp::now())
        .await
        .is_err());
    assert!(auth
        .authenticate_raw_key(Some(new), Timestamp::now())
        .await
        .is_ok());
    call(
        &app,
        "POST",
        &format!("{key_path}/revoke"),
        &manage,
        Value::Null,
        200,
    )
    .await;
    call(
        &app,
        "POST",
        &format!("{key_path}/enable"),
        &manage,
        Value::Null,
        409,
    )
    .await;
    assert!(auth
        .authenticate_raw_key(Some(new), Timestamp::now())
        .await
        .is_err());
    let audit: Vec<String> = sqlx::query_scalar(
        "SELECT after_json::text FROM audit_events
         WHERE target_id=$1 AND actor_management_grant_id=$2",
    )
    .bind(id.to_string())
    .bind(Uuid::parse_str(grant_id).unwrap())
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(audit.len(), 5);
    assert!(audit
        .iter()
        .all(|a| a.contains(&object.to_string()) && !a.contains(raw) && !a.contains(new)));
    let expired = call(&app, "POST", &keys, &manage, request.clone(), 201).await;
    sqlx::query("UPDATE api_keys SET expires_at=now()-interval '1 minute' WHERE id=$1")
        .bind(serde_json::from_value::<Uuid>(expired["key"]["id"].clone()).unwrap())
        .execute(store.pool())
        .await
        .unwrap();
    let last = call(&app, "POST", &keys, &manage, request, 201).await;
    let issued = call(&app, "GET", &issued_keys, operator, Value::Null, 200).await;
    assert_eq!(issued.as_array().unwrap().len(), 3);
    assert_eq!(issued[0]["id"], last["key"]["id"]);
    assert_eq!(issued[1]["id"], expired["key"]["id"]);
    assert_eq!(issued[2]["id"], result["key"]["id"]);
    assert_eq!(issued[2]["key_prefix"], rotated["key"]["key_prefix"]);
    assert!(issued[2]["revoked_at"].is_string());
    call(
        &app,
        "DELETE",
        &format!("{grants}/{grant_id}"),
        &admin.raw_token,
        Value::Null,
        204,
    )
    .await;
    call(&app, "GET", &issued_keys, operator, Value::Null, 404).await;
    let detail = format!("{admin_keys}/{id}");
    issuer["deleted"] = json!(true);
    let historical = call(&app, "GET", &detail, operator, Value::Null, 200).await;
    assert_eq!(historical["issuing_grant"], issuer);
    // An expired audit record must not make a managed key look manually issued.
    sqlx::query("DELETE FROM audit_events WHERE target_id=$1 AND action='management.keys:create'")
        .bind(id.to_string())
        .execute(store.pool())
        .await
        .unwrap();
    let missing = call(&app, "GET", &detail, operator, Value::Null, 200).await;
    assert_eq!(
        missing["issuing_grant"],
        json!({
            "id":null,"client_id":null,"service_name":"orders","deleted":true
        })
    );
    assert!(auth
        .authenticate_raw_key(last["raw_key"].as_str(), Timestamp::now())
        .await
        .is_err());
    call(&app, "GET", &keys, &manage, Value::Null, 403).await;
    assert_eq!(
        store.policy_for_key(id).await.unwrap().allowed_services,
        ["orders"]
    );
    let project_manager = sign("gateway.projects.manage", object, None);
    check_project_provisioning(
        &app,
        &store,
        &admin.raw_token,
        &project_manager,
        &manage,
        project,
        json!({"tenant_id":tenant,"client_id":client,"object_id":object}),
    )
    .await;
    task.abort();
    store.pool().close().await;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE {db} WITH (FORCE)"
    )))
    .execute(&parent)
    .await
    .unwrap();
}

async fn check_project_provisioning(
    app: &Router,
    store: &PostgresStore,
    admin: &str,
    projects: &str,
    keys: &str,
    existing: Uuid,
    principal: Value,
) {
    let root = "/management/v1/projects";
    let grants = "/admin-ui/admin/management-grants";
    let project_request = json!({"name":"tenant-a","service_names":["orders"]});
    call(app, "POST", root, projects, project_request.clone(), 403).await;
    let request = json!({
        "principal": principal,
        "project_ids": [existing],
        "max_projects": 2,
        "service_names": ["orders", "other"],
        "limits": {
            "max_ttl_seconds": 3600,
            "max_rpm": 60,
            "max_monthly_budget_usd": 100,
            "max_active_keys": 2
        }
    });
    let grant = call(app, "POST", grants, admin, request, 201).await;
    let grant_id = grant["id"].as_str().unwrap();
    call(app, "POST", root, keys, project_request.clone(), 403).await;
    call(
        app,
        "POST",
        root,
        projects,
        json!({"name":"tenant-a","service_names":["unknown"]}),
        403,
    )
    .await;
    let created = call(app, "POST", root, projects, project_request, 201).await;
    assert_eq!(created["service_names"], json!(["orders"]));
    let id = created["id"].as_str().unwrap();
    let list = call(app, "GET", root, projects, Value::Null, 200).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert!(created.get("created_by_grant").is_none());
    assert!(created.get("managed_by_grant").is_none());
    assert!(list
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p.get("created_by_grant").is_none() && p.get("managed_by_grant").is_none()));
    let admin_projects = "/admin-ui/admin/projects";
    let detail = format!("{admin_projects}/{id}");
    call(app, "GET", admin_projects, projects, Value::Null, 401).await;
    let rows = call(app, "GET", admin_projects, admin, Value::Null, 200).await;
    let rows = rows.as_array().unwrap();
    let manager = json!({"id":grant_id,"client_id":principal["client_id"]});
    let mut creator = json!({"id":grant_id, "client_id":principal["client_id"], "deleted":false});
    assert_eq!(
        rows.iter().find(|row| row["id"] == id).unwrap()["managed_by_grant"],
        manager
    );
    assert_eq!(
        rows.iter().find(|row| row["id"] == id).unwrap()["created_by_grant"],
        creator
    );
    let delegated = rows
        .iter()
        .find(|row| row["id"] == existing.to_string())
        .unwrap();
    assert_eq!(delegated.get("created_by_grant"), Some(&Value::Null));
    assert_eq!(delegated["managed_by_grant"], manager);
    call(app, "POST", root, projects, json!({"name":"tenant-b"}), 409).await;
    let project_services = format!("{root}/{id}/services");
    let inventory = format!("{root}/{id}/keys");
    let request = json!({"name":"tenant-a-key","expires_in_seconds":300});
    call(app, "POST", &inventory, projects, request.clone(), 403).await;
    call(
        app,
        "POST",
        &format!("{root}/{}/keys", Uuid::new_v4()),
        keys,
        request.clone(),
        403,
    )
    .await;
    let issued = call(app, "POST", &inventory, keys, request.clone(), 201).await;
    assert_eq!(issued["key"]["project_id"], id);
    assert_eq!(issued["key"]["inherit_project_services"], true);
    assert_eq!(issued["key"]["service_names"], json!(["orders"]));
    let key_id: Uuid = serde_json::from_value(issued["key"]["id"].clone()).unwrap();
    let key_services = format!("{inventory}/{key_id}/services");
    let policy = store.policy_for_key(key_id).await.unwrap();
    assert!(!policy.deny);
    assert_eq!(policy.allowed_services, ["orders"]);
    assert_eq!(policy.allowed_routes, [Route::ServiceWildcard]);
    assert_eq!(policy.allowed_providers, [Provider::InternalService]);
    call(
        app,
        "PUT",
        &project_services,
        projects,
        json!({"service_names":["orders","other"]}),
        200,
    )
    .await;
    assert_eq!(
        store.policy_for_key(key_id).await.unwrap().allowed_services,
        ["orders", "other"]
    );
    call(
        app,
        "PUT",
        &key_services,
        keys,
        json!({"service_names":["other"]}),
        200,
    )
    .await;
    call(
        app,
        "PUT",
        &project_services,
        projects,
        json!({"service_names":[]}),
        200,
    )
    .await;
    assert_eq!(
        store.policy_for_key(key_id).await.unwrap().allowed_services,
        ["other"]
    );
    call(
        app,
        "PUT",
        &key_services,
        keys,
        json!({"service_names":["orders","unknown"]}),
        403,
    )
    .await;
    assert_eq!(
        store.policy_for_key(key_id).await.unwrap().allowed_services,
        ["other"]
    );
    call(
        app,
        "PUT",
        &key_services,
        keys,
        json!({"service_names":[]}),
        200,
    )
    .await;
    call(
        app,
        "PUT",
        &project_services,
        projects,
        json!({"service_names":["orders"]}),
        200,
    )
    .await;
    assert!(store.policy_for_key(key_id).await.unwrap().deny);
    call(app, "DELETE", &key_services, keys, Value::Null, 200).await;
    assert_eq!(
        store.policy_for_key(key_id).await.unwrap().allowed_services,
        ["orders"]
    );
    call(
        app,
        "PUT",
        &format!("{root}/{existing}/keys/{key_id}/services"),
        keys,
        json!({"service_names":["orders"]}),
        404,
    )
    .await;
    // The caller cannot see or remove the private service on a delegated project.
    let updated = call(
        app,
        "PUT",
        &format!("{root}/{existing}/services"),
        projects,
        json!({"service_names":["orders"]}),
        200,
    )
    .await;
    assert_eq!(updated["service_names"], json!(["orders"]));
    let links: Vec<String> = sqlx::query_scalar(
        "SELECT service_name FROM project_service_links WHERE project_id=$1 ORDER BY service_name",
    )
    .bind(existing)
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(links, ["orders", "private"]);
    call(
        app,
        "PUT",
        &key_services,
        keys,
        json!({"service_names":["private"]}),
        403,
    )
    .await;
    let direct = call(
        app,
        "POST",
        &format!("{root}/{existing}/keys"),
        keys,
        json!({"service_names":["other"],"expires_in_seconds":60}),
        201,
    )
    .await;
    let direct_id = serde_json::from_value(direct["key"]["id"].clone()).unwrap();
    let direct_policy = store.policy_for_key(direct_id).await.unwrap();
    assert_eq!(direct_policy.rpm_limit, Some(20));
    assert_eq!(direct_policy.allowed_services, ["other"]);
    assert_eq!(
        call(app, "GET", &inventory, keys, Value::Null, 200)
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    call(app, "POST", &inventory, keys, request, 409).await;
    let edit = format!("{grants}/{grant_id}");
    call(app, "PATCH", &edit, admin, json!({"max_projects":1}), 400).await;
    call(
        app,
        "PATCH",
        &edit,
        admin,
        json!({"service_names":["unknown"]}),
        400,
    )
    .await;
    call(
        app,
        "PATCH",
        &edit,
        admin,
        json!({"service_names":["orders"],"project_ids":[Uuid::new_v4()]}),
        409,
    )
    .await;
    assert_eq!(
        store
            .policy_for_key(direct_id)
            .await
            .unwrap()
            .allowed_services,
        ["other"]
    );
    // Neither narrowing nor restoring the scope should touch credentials.
    let narrowed = call(
        app,
        "PATCH",
        &edit,
        admin,
        json!({"service_names":["orders"],"max_projects":3}),
        200,
    )
    .await;
    assert_eq!(narrowed["max_projects"], 3);
    assert_eq!(narrowed["project_ids"].as_array().unwrap().len(), 2);
    assert!(store.policy_for_key(direct_id).await.unwrap().deny);
    assert!(!store.policy_for_key(key_id).await.unwrap().deny);
    call(
        app,
        "PATCH",
        &edit,
        admin,
        json!({"project_ids":[existing],"service_names":["orders","other"]}),
        200,
    )
    .await;
    assert!(store.policy_for_key(key_id).await.unwrap().deny);
    assert!(!store.policy_for_key(direct_id).await.unwrap().deny);
    call(app, "GET", &inventory, keys, Value::Null, 403).await;
    let detached_project = call(app, "GET", &detail, admin, Value::Null, 200).await;
    assert_eq!(detached_project["created_by_grant"], creator);
    assert_eq!(detached_project.get("managed_by_grant"), Some(&Value::Null));
    let all = call(app, "GET", &format!("{edit}/keys"), admin, Value::Null, 200).await;
    assert_eq!(all.as_array().unwrap().len(), 2);
    assert_eq!(all[0]["id"], direct["key"]["id"]);
    assert_eq!(all[0]["inherit_project_services"], false);
    assert_eq!(all[0]["project_detached"], false);
    assert_eq!(all[1]["id"], issued["key"]["id"]);
    assert_eq!(all[1]["project_detached"], true);
    let detached = call(
        app,
        "GET",
        &format!("/admin-ui/admin/keys/{key_id}"),
        admin,
        Value::Null,
        200,
    )
    .await;
    assert_eq!(
        detached["issuing_grant"],
        json!({
            "id":grant_id,"client_id":principal["client_id"],"service_name":null,"deleted":false
        })
    );
    assert_eq!(all[1]["service_names"], json!([]));
    call(
        app,
        "PATCH",
        &edit,
        admin,
        json!({"project_ids":[id,existing]}),
        200,
    )
    .await;
    assert!(!store.policy_for_key(key_id).await.unwrap().deny);
    assert_eq!(
        call(app, "GET", &inventory, keys, Value::Null, 200).await[0],
        issued["key"]
    );
    let auth = Authenticator::new(store.clone());
    assert!(auth
        .authenticate_raw_key(issued["raw_key"].as_str(), Timestamp::now())
        .await
        .is_ok());
    // Removing the last direct assignment must never restore project inheritance.
    sqlx::query("DELETE FROM service_registrations WHERE name='other'")
        .execute(store.pool())
        .await
        .unwrap();
    assert!(store.policy_for_key(direct_id).await.unwrap().deny);
    let metadata = call(
        app,
        "GET",
        &format!("{root}/{existing}/keys"),
        keys,
        Value::Null,
        200,
    )
    .await;
    assert_eq!(metadata[0]["service_names"], json!([]));
    assert_eq!(metadata[0]["inherit_project_services"], false);
    call(
        app,
        "POST",
        &format!("{inventory}/{key_id}/rotate"),
        keys,
        Value::Null,
        200,
    )
    .await;
    call(
        app,
        "DELETE",
        &format!("{grants}/{grant_id}"),
        admin,
        Value::Null,
        204,
    )
    .await;
    call(app, "GET", &inventory, keys, Value::Null, 403).await;
    assert!(store.policy_for_key(key_id).await.unwrap().deny);
    assert!(store
        .get_admin_key(direct_id)
        .await
        .unwrap()
        .unwrap()
        .revoked_at
        .is_some());
    let changes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events
        WHERE actor_management_grant_id=$1 AND action IN ('management.projects:create',
        'management.projects:services','management.keys:services')",
    )
    .bind(Uuid::parse_str(grant_id).unwrap())
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(changes, 8);

    // Delegating both projects to a replacement grant cannot change their origins.
    let released = call(app, "GET", &detail, admin, Value::Null, 200).await;
    assert_eq!(released.get("managed_by_grant"), Some(&Value::Null));
    let replacement_client = Uuid::new_v4();
    let mut replacement = json!({"principal":principal,"project_ids":[existing,id],
        "service_names":["orders"],"max_projects":2});
    replacement["principal"]["client_id"] = json!(replacement_client);
    replacement["principal"]["object_id"] = json!(Uuid::new_v4());
    let new_grant = call(app, "POST", grants, admin, replacement, 201).await;
    creator["deleted"] = json!(true);
    let reassigned = call(app, "GET", &detail, admin, Value::Null, 200).await;
    assert_eq!(reassigned["created_by_grant"], creator);
    assert_eq!(
        reassigned["managed_by_grant"],
        json!({"id":new_grant["id"],"client_id":replacement_client})
    );

    // Replay the upgrade on a temporary copy of the pre-migration project rows.
    let mut tx = store.pool().begin().await.unwrap();
    sqlx::query("CREATE TEMP TABLE projects AS SELECT id, management_grant_id FROM projects")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!(
        "../../gateway-store/migrations/20261222000100_project_creation_grants.sql"
    ))
    .execute(&mut *tx)
    .await
    .unwrap();
    let origins: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT id::text, created_by_grant_id::text, created_by_client_id::text FROM projects
         WHERE created_by_grant_id IS NOT NULL",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    assert_eq!(
        origins,
        [(
            id.to_owned(),
            grant_id.to_owned(),
            principal["client_id"].as_str().unwrap().to_owned()
        )]
    );
    tx.rollback().await.unwrap();

    sqlx::query("UPDATE operator_tokens SET scopes=ARRAY['usage:read']")
        .execute(store.pool())
        .await
        .unwrap();
    let limited = call(app, "GET", admin_projects, admin, Value::Null, 200).await;
    assert!(limited
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p.get("created_by_grant").is_none() && p.get("managed_by_grant").is_none()));
    call(app, "GET", &detail, admin, Value::Null, 403).await;
}
