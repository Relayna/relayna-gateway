use gateway_api::config::Config;
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

const VARIABLES: &[&str] = &[
    "DATABASE_URL",
    "REDIS_URL",
    "LITELLM_BASE_URL",
    "LITELLM_SERVICE_KEY",
    "GATEWAY_ADMIN_TOKEN",
    "DIRECT_OPENAI_BASE_URL",
    "DIRECT_OPENAI_SERVICE_KEY",
    "GATEWAY_PREFER_DIRECT_OPENAI",
    "DIRECT_ANTHROPIC_BASE_URL",
    "DIRECT_ANTHROPIC_SERVICE_KEY",
    "RELAYNA_WORKER_TOKEN",
    "RELAYNA_STUDIO_BASE_URL",
    "RELAYNA_STUDIO_TOKEN",
    "GUARDRAIL_PII_MAPPING_TTL_SECONDS",
    "GUARDRAIL_MAPPING_ENCRYPTION_KEY",
    "ENTRA_APPLICATION_ID",
    "ENTRA_RELAYNA_KEY_HEADER",
    "ENTRA_AUTH_ENABLED",
    "GATEWAY_UNVERIFIED_BEARER_ENABLED",
    "ENTRA_TENANT_ID",
    "ENTRA_ISSUER",
    "ENTRA_OIDC_DISCOVERY_URL",
    "ENTRA_REQUIRED_SCOPE",
    "ENTRA_REQUIRED_ROLE",
    "ENTRA_ALLOWED_GROUPS",
    "ENTRA_ACCEPTED_ALGORITHMS",
    "ENTRA_JWKS_CACHE_TTL_SECONDS",
    "ENTRA_CLOCK_SKEW_SECONDS",
    "APIGEE_TRUSTED_HEADER_ENABLED",
    "APIGEE_TRUSTED_HEADER_SECRET",
    "PORTAL_OIDC_ENABLED",
    "PORTAL_OIDC_TENANT_ID",
    "PORTAL_OIDC_PRIVATE_KEY_PATH",
    "PORTAL_OIDC_CERTIFICATE_PATH",
    "PORTAL_ADMIN_EMAILS",
    "PORTAL_ADMIN_OBJECT_IDS",
    "PORTAL_OIDC_ISSUER",
    "PORTAL_OIDC_DISCOVERY_URL",
    "PORTAL_OIDC_REDIRECT_URI",
    "PORTAL_OIDC_POST_LOGOUT_REDIRECT_URI",
    "PORTAL_SESSION_TTL_SECONDS",
    "PORTAL_LOGIN_TTL_SECONDS",
    "PORTAL_SESSION_COOKIE_SECURE",
    "OWNER_ENTRA_AUTH_ENABLED",
    "OWNER_ENTRA_TENANT_ID",
    "OWNER_ENTRA_ISSUER",
    "OWNER_ENTRA_OIDC_DISCOVERY_URL",
    "OWNER_ENTRA_ACCEPTED_ALGORITHMS",
    "OWNER_ENTRA_JWKS_CACHE_TTL_SECONDS",
    "OWNER_ENTRA_CLOCK_SKEW_SECONDS",
    "ENTRA_AUTH_DEBUG",
    "GATEWAY_BIND_ADDR",
    "GATEWAY_CONTROL_BIND_ADDR",
    "GATEWAY_MAX_BODY_WAITERS",
    "GATEWAY_BODY_WAIT_TIMEOUT_MS",
    "GATEWAY_MAX_BUFFERED_REQUESTS",
    "GATEWAY_MAX_INFLIGHT_BUFFER_BYTES",
    "GATEWAY_MAX_BODY_WORKING_BYTES",
    "GATEWAY_BODY_ELASTIC_MAX_REQUESTS",
    "GATEWAY_SMALL_BODY_RESERVED_REQUESTS",
    "GATEWAY_BODY_WORKSPACE_MULTIPLIER",
    "GATEWAY_BODY_UPLOAD_TIMEOUT_MS",
    "GATEWAY_MAX_UPSTREAM_REQUESTS",
    "GATEWAY_REQUEST_LOG_KEYS_FILE",
    "GATEWAY_REQUEST_LOG_REVEAL_MEMBERS",
    "LOG_LEVEL",
];

fn clear_environment() {
    for name in VARIABLES {
        std::env::remove_var(name);
    }
}

fn set_required_environment() {
    for (name, value) in [
        ("DATABASE_URL", "postgres://localhost/gateway"),
        ("REDIS_URL", "redis://localhost"),
        ("LITELLM_BASE_URL", "http://localhost:4000"),
        ("LITELLM_SERVICE_KEY", "service-key"),
        ("GATEWAY_BIND_ADDR", "127.0.0.1:8080"),
        ("GATEWAY_CONTROL_BIND_ADDR", "127.0.0.1:8081"),
        ("LOG_LEVEL", "gateway_api=debug"),
    ] {
        std::env::set_var(name, value);
    }
}

#[test]
fn upload_waiting_is_opt_in_and_bounded() {
    let _guard = ENV_LOCK.lock().unwrap();
    clear_environment();
    set_required_environment();
    let policy = Config::from_env().unwrap().gateway_body_wait_policy;
    assert_eq!(policy.max_waiters, 0);
    assert_eq!(policy.timeout.as_millis(), 10_000);
    std::env::set_var("GATEWAY_MAX_BODY_WAITERS", "256");
    std::env::set_var("GATEWAY_BODY_WAIT_TIMEOUT_MS", "250");
    let policy = Config::from_env().unwrap().gateway_body_wait_policy;
    assert_eq!(policy.max_waiters, 256);
    assert_eq!(policy.timeout.as_millis(), 250);
    for (name, value) in [
        ("GATEWAY_BODY_WAIT_TIMEOUT_MS", "0"),
        ("GATEWAY_BODY_WAIT_TIMEOUT_MS", "600001"),
        ("GATEWAY_MAX_BODY_WAITERS", "-1"),
        ("GATEWAY_MAX_BODY_WAITERS", &usize::MAX.to_string()),
        ("GATEWAY_MAX_BUFFERED_REQUESTS", &usize::MAX.to_string()),
    ] {
        let previous = std::env::var(name).ok();
        std::env::set_var(name, value);
        assert!(Config::from_env().is_err(), "{name} must be validated");
        match previous {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
    clear_environment();
}

#[test]
fn size_aware_admission_is_additive_and_validated() {
    let _guard = ENV_LOCK.lock().unwrap();
    clear_environment();
    set_required_environment();
    let legacy = Config::from_env().unwrap();
    assert!(legacy.gateway_size_aware_body_policy.is_none());
    assert!(legacy.gateway_max_upstream_requests.is_none());
    std::env::set_var("GATEWAY_SMALL_BODY_RESERVED_REQUESTS", "2");
    assert!(
        Config::from_env().is_err(),
        "do not silently ignore an incomplete policy"
    );
    std::env::set_var("GATEWAY_MAX_BODY_WORKING_BYTES", "536870912");
    std::env::set_var("GATEWAY_MAX_UPSTREAM_REQUESTS", "128");
    let configured = Config::from_env().unwrap();
    assert_eq!(
        configured
            .gateway_size_aware_body_policy
            .unwrap()
            .reserved_small_requests,
        2
    );
    assert_eq!(configured.gateway_max_upstream_requests, Some(128));
    std::env::set_var("GATEWAY_BODY_ELASTIC_MAX_REQUESTS", "128");
    assert_eq!(
        Config::from_env()
            .unwrap()
            .gateway_size_aware_body_policy
            .unwrap()
            .elastic_max_requests,
        Some(128)
    );
    for (name, value) in [
        ("GATEWAY_BODY_ELASTIC_MAX_REQUESTS", "0"),
        ("GATEWAY_BODY_ELASTIC_MAX_REQUESTS", "7"),
        ("GATEWAY_SMALL_BODY_RESERVED_REQUESTS", "8"),
        ("GATEWAY_BODY_WORKSPACE_MULTIPLIER", "17"),
        ("GATEWAY_BODY_UPLOAD_TIMEOUT_MS", "0"),
        ("GATEWAY_MAX_UPSTREAM_REQUESTS", "0"),
    ] {
        let previous = std::env::var(name).ok();
        std::env::set_var(name, value);
        assert!(Config::from_env().is_err(), "{name} must be validated");
        match previous {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
    std::env::remove_var("GATEWAY_MAX_BODY_WORKING_BYTES");
    assert!(
        Config::from_env().is_err(),
        "elastic admission requires a memory budget"
    );
    clear_environment();
}

#[test]
fn complete_environment_builds_all_optional_auth_and_runtime_settings() {
    let _guard = ENV_LOCK.lock().expect("environment lock");
    clear_environment();
    set_required_environment();
    for (name, value) in [
        ("GATEWAY_ADMIN_TOKEN", "operator-token"),
        ("DIRECT_OPENAI_BASE_URL", "https://openai.example"),
        ("DIRECT_OPENAI_SERVICE_KEY", "openai-secret"),
        ("RELAYNA_WORKER_TOKEN", "worker-secret"),
        ("RELAYNA_STUDIO_BASE_URL", "https://studio.example"),
        ("RELAYNA_STUDIO_TOKEN", "studio-secret"),
        ("GUARDRAIL_PII_MAPPING_TTL_SECONDS", "7200"),
        ("GUARDRAIL_MAPPING_ENCRYPTION_KEY", "mapping-secret"),
        ("ENTRA_APPLICATION_ID", "relayna-application"),
        ("ENTRA_RELAYNA_KEY_HEADER", "x-relayna-key"),
        ("ENTRA_AUTH_ENABLED", "yes"),
        ("ENTRA_TENANT_ID", "tenant"),
        ("ENTRA_ISSUER", "https://issuer.example"),
        (
            "ENTRA_OIDC_DISCOVERY_URL",
            "https://issuer.example/.well-known/openid-configuration",
        ),
        ("ENTRA_REQUIRED_SCOPE", "gateway.call"),
        ("ENTRA_REQUIRED_ROLE", "gateway-user"),
        ("ENTRA_ALLOWED_GROUPS", "group-a, group-b,,"),
        ("ENTRA_ACCEPTED_ALGORITHMS", "RS256,RS384"),
        ("ENTRA_JWKS_CACHE_TTL_SECONDS", "600"),
        ("ENTRA_CLOCK_SKEW_SECONDS", "30"),
        ("APIGEE_TRUSTED_HEADER_ENABLED", "1"),
        ("APIGEE_TRUSTED_HEADER_SECRET", "apigee-secret"),
        ("PORTAL_OIDC_ENABLED", "true"),
        ("PORTAL_OIDC_TENANT_ID", "tenant"),
        (
            "PORTAL_OIDC_PRIVATE_KEY_PATH",
            "/run/secrets/portal-private.pem",
        ),
        (
            "PORTAL_OIDC_CERTIFICATE_PATH",
            "/run/secrets/portal-certificate.pem",
        ),
        (
            "PORTAL_ADMIN_EMAILS",
            " First.Admin@example.test,SECOND.ADMIN@example.test ",
        ),
        ("PORTAL_ADMIN_OBJECT_IDS", " ADMIN-OBJECT-1,ADMIN-OBJECT-2 "),
        ("PORTAL_OIDC_ISSUER", "https://issuer.example"),
        (
            "PORTAL_OIDC_DISCOVERY_URL",
            "https://issuer.example/.well-known/openid-configuration",
        ),
        (
            "PORTAL_OIDC_REDIRECT_URI",
            "https://gateway.example/admin-ui/auth/callback",
        ),
        (
            "PORTAL_OIDC_POST_LOGOUT_REDIRECT_URI",
            "https://gateway.example/admin-ui",
        ),
        ("PORTAL_SESSION_TTL_SECONDS", "14400"),
        ("PORTAL_LOGIN_TTL_SECONDS", "300"),
        ("PORTAL_SESSION_COOKIE_SECURE", "yes"),
        ("OWNER_ENTRA_AUTH_ENABLED", "true"),
        ("OWNER_ENTRA_TENANT_ID", "tenant"),
        ("OWNER_ENTRA_ISSUER", "https://issuer.example"),
        (
            "OWNER_ENTRA_OIDC_DISCOVERY_URL",
            "https://issuer.example/.well-known/openid-configuration",
        ),
        ("OWNER_ENTRA_ACCEPTED_ALGORITHMS", "RS256"),
        ("OWNER_ENTRA_JWKS_CACHE_TTL_SECONDS", "120"),
        ("OWNER_ENTRA_CLOCK_SKEW_SECONDS", "15"),
        ("ENTRA_AUTH_DEBUG", "true"),
        ("GATEWAY_MAX_BUFFERED_REQUESTS", "12"),
        ("GATEWAY_MAX_INFLIGHT_BUFFER_BYTES", "134217728"),
    ] {
        std::env::set_var(name, value);
    }

    let config = Config::from_env().expect("complete config");
    assert_eq!(config.guardrail_pii_mapping_ttl_seconds, 7200);
    assert_eq!(
        config
            .entra_auth
            .as_ref()
            .expect("Entra config")
            .allowed_groups
            .len(),
        2
    );
    assert!(config.apigee_trusted_header.is_some());
    let portal = config.portal_oidc.as_ref().expect("portal OIDC config");
    assert_eq!(portal.client_id, "relayna-application");
    assert_eq!(portal.session_ttl_seconds, 14_400);
    assert_eq!(portal.login_ttl_seconds, 300);
    assert!(portal.cookie_secure);
    assert_eq!(
        portal.admin_emails,
        vec![
            "first.admin@example.test".to_owned(),
            "second.admin@example.test".to_owned()
        ]
    );
    assert_eq!(
        portal.admin_object_ids,
        vec!["admin-object-1".to_owned(), "admin-object-2".to_owned()]
    );
    let owner = config
        .owner_entra_auth
        .as_ref()
        .expect("owner Entra config");
    assert_eq!(owner.audience, "relayna-application");
    assert_eq!(
        config
            .entra_auth
            .as_ref()
            .expect("request-plane Entra config")
            .audience,
        "relayna-application"
    );
    assert_eq!(owner.jwks_cache_ttl_seconds, 120);
    assert!(config.entra_auth_debug);
    assert_eq!(config.gateway_max_buffered_requests, 12);
    assert_eq!(config.gateway_max_inflight_buffer_bytes, 134_217_728);
    let auth_env = config.gateway_auth_env();
    assert_eq!(auth_env.relayna_key_header, "x-relayna-key");
    assert!(auth_env.entra_auth.is_some());
    assert!(auth_env.apigee_trusted_header.is_some());
    clear_environment();
}

#[test]
fn every_enabled_entra_mode_requires_the_shared_application_id() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());

    for (enabled_name, required_values) in [
        (
            "ENTRA_AUTH_ENABLED",
            vec![
                ("ENTRA_TENANT_ID", "tenant"),
                ("ENTRA_ISSUER", "https://issuer.example"),
                (
                    "ENTRA_OIDC_DISCOVERY_URL",
                    "https://issuer.example/.well-known/openid-configuration",
                ),
            ],
        ),
        (
            "PORTAL_OIDC_ENABLED",
            vec![
                ("PORTAL_OIDC_TENANT_ID", "tenant"),
                ("PORTAL_OIDC_PRIVATE_KEY_PATH", "/run/private.pem"),
                ("PORTAL_OIDC_CERTIFICATE_PATH", "/run/certificate.pem"),
                ("PORTAL_OIDC_ISSUER", "https://issuer.example"),
                (
                    "PORTAL_OIDC_DISCOVERY_URL",
                    "https://issuer.example/.well-known/openid-configuration",
                ),
                (
                    "PORTAL_OIDC_REDIRECT_URI",
                    "https://gateway.example/admin-ui/auth/callback",
                ),
                (
                    "PORTAL_OIDC_POST_LOGOUT_REDIRECT_URI",
                    "https://gateway.example/admin-ui",
                ),
            ],
        ),
        (
            "OWNER_ENTRA_AUTH_ENABLED",
            vec![
                ("OWNER_ENTRA_TENANT_ID", "tenant"),
                ("OWNER_ENTRA_ISSUER", "https://issuer.example"),
                (
                    "OWNER_ENTRA_OIDC_DISCOVERY_URL",
                    "https://issuer.example/.well-known/openid-configuration",
                ),
            ],
        ),
    ] {
        clear_environment();
        set_required_environment();
        std::env::set_var(enabled_name, "true");
        for (name, value) in required_values {
            std::env::set_var(name, value);
        }
        assert_eq!(
            Config::from_env().expect_err("missing shared application ID"),
            gateway_core::GatewayError::InvalidConfiguration,
            "{enabled_name} must require ENTRA_APPLICATION_ID"
        );
    }

    clear_environment();
}

#[test]
fn request_plane_entra_defaults_to_the_invoke_application_role() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    clear_environment();
    set_required_environment();
    for (name, value) in [
        ("ENTRA_APPLICATION_ID", "relayna-application"),
        ("ENTRA_AUTH_ENABLED", "true"),
        ("ENTRA_TENANT_ID", "tenant"),
        ("ENTRA_ISSUER", "https://issuer.example"),
        (
            "ENTRA_OIDC_DISCOVERY_URL",
            "https://issuer.example/.well-known/openid-configuration",
        ),
        ("APIGEE_TRUSTED_HEADER_ENABLED", "true"),
        ("APIGEE_TRUSTED_HEADER_SECRET", "secret"),
    ] {
        std::env::set_var(name, value);
    }

    let config = Config::from_env().expect("role-defaulted config");
    assert_eq!(
        config.entra_auth.expect("Entra config").required_role,
        Some(gateway_core::GATEWAY_INVOKE_ROLE.to_owned())
    );
    assert_eq!(
        config
            .apigee_trusted_header
            .expect("Apigee config")
            .required_role,
        Some(gateway_core::GATEWAY_INVOKE_ROLE.to_owned())
    );
    clear_environment();
}

#[test]
fn defaults_and_invalid_optional_values_are_handled_deterministically() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    clear_environment();
    set_required_environment();
    std::env::set_var("GUARDRAIL_PII_MAPPING_TTL_SECONDS", "invalid");
    std::env::set_var("ENTRA_AUTH_ENABLED", "false");
    std::env::set_var("APIGEE_TRUSTED_HEADER_ENABLED", "no");
    std::env::set_var("PORTAL_OIDC_ENABLED", "false");
    std::env::set_var("OWNER_ENTRA_AUTH_ENABLED", "false");
    let config = Config::from_env().expect("defaulted config");
    assert_eq!(config.guardrail_pii_mapping_ttl_seconds, 3600);
    assert!(config.entra_auth.is_none());
    assert!(config.apigee_trusted_header.is_none());
    assert!(config.portal_oidc.is_none());
    assert!(config.owner_entra_auth.is_none());
    assert!(!config.entra_auth_debug);
    assert_eq!(
        config.gateway_max_buffered_requests,
        gateway_proxy::DEFAULT_MAX_BUFFERED_REQUESTS
    );
    assert_eq!(
        config.gateway_max_inflight_buffer_bytes,
        gateway_proxy::DEFAULT_MAX_INFLIGHT_BUFFER_BYTES
    );
    assert_eq!(config.gateway_max_inflight_buffer_bytes, 536_870_912);

    std::env::set_var("GATEWAY_MAX_BUFFERED_REQUESTS", "0");
    assert!(Config::from_env().is_err());
    std::env::remove_var("GATEWAY_MAX_BUFFERED_REQUESTS");
    std::env::set_var("GATEWAY_MAX_INFLIGHT_BUFFER_BYTES", "invalid");
    assert!(Config::from_env().is_err());
    std::env::remove_var("GATEWAY_MAX_INFLIGHT_BUFFER_BYTES");
    std::env::set_var("ENTRA_AUTH_ENABLED", "sometimes");
    assert!(Config::from_env().is_err());
    std::env::set_var("ENTRA_AUTH_ENABLED", "false");
    std::env::set_var("ENTRA_AUTH_DEBUG", "sometimes");
    assert!(Config::from_env().is_err());
    std::env::remove_var("ENTRA_AUTH_DEBUG");
    std::env::set_var("GATEWAY_BIND_ADDR", "not-an-address");
    assert!(Config::from_env().is_err());
    clear_environment();
}

#[test]
fn unverified_bearer_is_explicit_and_incompatible_with_apigee() {
    let _guard = ENV_LOCK.lock().expect("environment lock");
    clear_environment();
    set_required_environment();
    assert!(!Config::from_env().unwrap().unverified_bearer_enabled);
    std::env::set_var("GATEWAY_UNVERIFIED_BEARER_ENABLED", "true");
    let config = Config::from_env().unwrap();
    assert!(config.gateway_auth_env().unverified_bearer_enabled);
    assert!(config.entra_auth.is_none());
    std::env::set_var("APIGEE_TRUSTED_HEADER_ENABLED", "true");
    std::env::set_var("APIGEE_TRUSTED_HEADER_SECRET", "test-ingress-secret");
    // Parse both environment options first. Only the selected effective source
    // may reject the combination: persisted settings have precedence.
    let env = Config::from_env().unwrap().gateway_auth_env();
    assert_eq!(
        gateway_core::EffectiveGatewayAuthSettings::from_sources(None, &env).unwrap_err(),
        gateway_core::GatewayError::InvalidConfiguration
    );
    let effective = gateway_core::EffectiveGatewayAuthSettings::from_sources(
        Some(gateway_core::StoredGatewayAuthSettings::default()),
        &env,
    )
    .unwrap();
    assert!(!effective.unverified_bearer_enabled);
    assert!(effective.apigee_trusted_header.is_none());
    assert!(gateway_core::SharedGatewayAuthRuntime::new(effective.runtime_config()).is_ok());
    std::env::remove_var("APIGEE_TRUSTED_HEADER_ENABLED");
    std::env::set_var("GATEWAY_UNVERIFIED_BEARER_ENABLED", "typo");
    assert_eq!(
        Config::from_env().unwrap_err(),
        gateway_core::GatewayError::InvalidConfiguration
    );
    clear_environment();
}

#[test]
fn native_providers_and_task_only_gateway_start_without_litellm_configuration() {
    let _guard = ENV_LOCK.lock().unwrap();
    clear_environment();
    set_required_environment();
    std::env::remove_var("LITELLM_BASE_URL");
    assert!(
        Config::from_env().is_err(),
        "reject incomplete LiteLLM configuration"
    );
    std::env::remove_var("LITELLM_SERVICE_KEY");

    let config = Config::from_env().unwrap();
    assert!(config.litellm_base_url.is_none() && config.litellm_service_key.is_none());
    assert!(!config.prefer_direct_openai);

    std::env::set_var("DIRECT_OPENAI_BASE_URL", "https://api.openai.com");
    std::env::set_var("DIRECT_OPENAI_SERVICE_KEY", "test-provider-key");
    std::env::set_var("DIRECT_ANTHROPIC_BASE_URL", "https://api.anthropic.com");
    assert!(
        Config::from_env().is_err(),
        "reject incomplete Anthropic configuration"
    );
    std::env::set_var("DIRECT_ANTHROPIC_SERVICE_KEY", "test-provider-key");
    let config = Config::from_env().unwrap();
    assert!(config.prefer_direct_openai);
    assert!(config.direct_anthropic_service_key.is_some());

    std::env::set_var("LITELLM_BASE_URL", "http://localhost:4000");
    std::env::set_var("LITELLM_SERVICE_KEY", "test-provider-key");
    assert!(!Config::from_env().unwrap().prefer_direct_openai);
    std::env::set_var("GATEWAY_PREFER_DIRECT_OPENAI", "true");
    assert!(Config::from_env().unwrap().prefer_direct_openai);
    clear_environment();
}

#[test]
fn request_log_privileges_require_valid_external_keys_and_an_exact_member_id() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use gateway_api::config::request_logs;
    use std::io::Write;
    use uuid::Uuid;

    let _guard = ENV_LOCK.lock().unwrap();
    clear_environment();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _enter = runtime.enter();
    let pool = sqlx::PgPool::connect_lazy("postgres://localhost/gateway").unwrap();
    let store = gateway_store::PostgresStore::new(pool);
    let (logs, _, _) = request_logs(&store).unwrap();
    assert!(!logs.encryption_ready() && !logs.reveal_ready());
    let key_file = "GATEWAY_REQUEST_LOG_KEYS_FILE";
    let members = "GATEWAY_REQUEST_LOG_REVEAL_MEMBERS";
    let id = Uuid::new_v4();
    for ids in [
        "*".to_owned(),
        Uuid::nil().to_string(),
        (0..257)
            .map(|_| Uuid::new_v4().to_string())
            .collect::<Vec<_>>()
            .join(","),
    ] {
        std::env::set_var(members, ids);
        assert!(request_logs(&store).is_err());
    }
    std::env::set_var(members, format!(" {id}, {id} "));
    assert!(!request_logs(&store).unwrap().0.can_reveal(Some(id)));
    let path = std::env::temp_dir().join(format!("gateway-test-{}", Uuid::new_v4()));
    std::env::set_var(key_file, &path);
    assert!(request_logs(&store).is_err());
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).unwrap();
    file.write_all(&vec![0u8; 16_385]).unwrap();
    drop(file);
    assert!(request_logs(&store).is_err());
    let mut bytes = zeroize::Zeroizing::new([0; 32]);
    openssl::rand::rand_bytes(bytes.as_mut_slice()).unwrap();
    let json =
        serde_json::json!({"active":"first","keys":{"first":STANDARD.encode(bytes.as_slice())}});
    std::fs::write(&path, json.to_string()).unwrap();
    let result = request_logs(&store);
    std::fs::remove_file(&path).unwrap();
    clear_environment();
    let (logs, _, _) = result.unwrap();
    assert!(logs.reveal_ready() && logs.can_reveal(Some(id)));
    assert!(!logs.can_reveal(Some(Uuid::new_v4())) && !logs.can_reveal(None));
}
