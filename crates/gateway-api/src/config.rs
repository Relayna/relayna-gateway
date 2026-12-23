use crate::portal::PortalOidcConfig;
use gateway_core::{
    validate_relayna_key_header_name, ApigeeTrustedHeaderConfig, EntraAuthConfig, GatewayAuthEnv,
    GatewayError, GatewayResult, ENTRA_DEFAULT_RELAYNA_KEY_HEADER, GATEWAY_INVOKE_ROLE,
};
use gateway_proxy::{
    BodyWaitPolicy, DEFAULT_MAX_BUFFERED_REQUESTS, DEFAULT_MAX_INFLIGHT_BUFFER_BYTES,
};
use std::{env, net::SocketAddr};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub database_url: String,
    pub redis_url: String,
    pub litellm_base_url: Option<String>,
    pub litellm_service_key: Option<String>,
    pub prefer_direct_openai: bool,
    pub direct_anthropic_base_url: Option<String>,
    pub direct_anthropic_service_key: Option<String>,
    pub gateway_admin_token: Option<String>,
    pub direct_openai_base_url: Option<String>,
    pub direct_openai_service_key: Option<String>,
    pub token_metered_services: Vec<String>,
    pub relayna_worker_token: Option<String>,
    pub relayna_studio_base_url: Option<String>,
    pub relayna_studio_token: Option<String>,
    pub guardrail_pii_mapping_ttl_seconds: u64,
    pub guardrail_mapping_encryption_key: Option<String>,
    pub unverified_bearer_enabled: bool,
    pub relayna_key_header: String,
    pub entra_auth: Option<EntraAuthConfig>,
    pub apigee_trusted_header: Option<ApigeeTrustedHeaderConfig>,
    pub portal_oidc: Option<PortalOidcConfig>,
    pub owner_entra_auth: Option<EntraAuthConfig>,
    pub entra_auth_debug: bool,
    pub gateway_bind_addr: SocketAddr,
    pub gateway_control_bind_addr: SocketAddr,
    pub gateway_max_buffered_requests: usize,
    pub gateway_body_wait_policy: BodyWaitPolicy,
    pub gateway_max_inflight_buffer_bytes: usize,
    pub gateway_size_aware_body_policy: Option<gateway_proxy::SizeAwareBodyPolicy>,
    pub gateway_max_upstream_requests: Option<usize>,
    pub gateway_preauth_source_rps: usize,
    pub gateway_preauth_source_burst: usize,
    pub log_level: String,
}

impl Config {
    pub fn from_env() -> GatewayResult<Self> {
        let database_url = required("DATABASE_URL")?;
        let redis_url = required("REDIS_URL")?;
        let litellm_base_url = optional("LITELLM_BASE_URL");
        let litellm_service_key = optional("LITELLM_SERVICE_KEY");
        if litellm_base_url.is_some() != litellm_service_key.is_some() {
            return Err(GatewayError::InvalidConfiguration);
        }
        let gateway_admin_token = optional("GATEWAY_ADMIN_TOKEN");
        let direct_openai_base_url = optional("DIRECT_OPENAI_BASE_URL");
        let direct_openai_service_key = optional("DIRECT_OPENAI_SERVICE_KEY");
        let prefer_direct_openai = optional_bool("GATEWAY_PREFER_DIRECT_OPENAI")?
            .unwrap_or(litellm_base_url.is_none() && direct_openai_base_url.is_some());
        if prefer_direct_openai
            && (direct_openai_base_url.is_none() || direct_openai_service_key.is_none())
        {
            return Err(GatewayError::InvalidConfiguration);
        }
        let direct_anthropic_base_url = optional("DIRECT_ANTHROPIC_BASE_URL");
        let direct_anthropic_service_key = optional("DIRECT_ANTHROPIC_SERVICE_KEY");
        if direct_anthropic_base_url.is_some() != direct_anthropic_service_key.is_some() {
            return Err(GatewayError::InvalidConfiguration);
        }
        let relayna_worker_token = optional("RELAYNA_WORKER_TOKEN");
        let relayna_studio_base_url = optional("RELAYNA_STUDIO_BASE_URL");
        let relayna_studio_token = optional("RELAYNA_STUDIO_TOKEN");
        let guardrail_pii_mapping_ttl_seconds = optional("GUARDRAIL_PII_MAPPING_TTL_SECONDS")
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(3600);
        let guardrail_mapping_encryption_key = optional("GUARDRAIL_MAPPING_ENCRYPTION_KEY");
        let unverified_bearer_enabled =
            optional_bool("GATEWAY_UNVERIFIED_BEARER_ENABLED")?.unwrap_or(false);
        let entra_application_id = optional("ENTRA_APPLICATION_ID");
        let relayna_key_header = optional("ENTRA_RELAYNA_KEY_HEADER")
            .unwrap_or_else(|| ENTRA_DEFAULT_RELAYNA_KEY_HEADER.to_owned());
        validate_relayna_key_header_name(&relayna_key_header)?;
        let entra_auth = if optional_bool("ENTRA_AUTH_ENABLED")?.unwrap_or(false) {
            let config = EntraAuthConfig {
                tenant_id: required("ENTRA_TENANT_ID")?,
                audience: entra_application_id
                    .clone()
                    .ok_or(GatewayError::InvalidConfiguration)?,
                issuer: required("ENTRA_ISSUER")?,
                oidc_discovery_url: required("ENTRA_OIDC_DISCOVERY_URL")?,
                required_scope: optional("ENTRA_REQUIRED_SCOPE"),
                required_role: Some(
                    optional("ENTRA_REQUIRED_ROLE")
                        .unwrap_or_else(|| GATEWAY_INVOKE_ROLE.to_owned()),
                ),
                allowed_groups: optional_csv("ENTRA_ALLOWED_GROUPS"),
                accepted_algorithms: with_default(
                    optional_csv("ENTRA_ACCEPTED_ALGORITHMS"),
                    vec!["RS256".to_owned()],
                ),
                relayna_key_header: relayna_key_header.clone(),
                jwks_cache_ttl_seconds: optional_u64("ENTRA_JWKS_CACHE_TTL_SECONDS").unwrap_or(300),
                clock_skew_seconds: optional_i64("ENTRA_CLOCK_SKEW_SECONDS").unwrap_or(60),
            };
            config.validate()?;
            Some(config)
        } else {
            None
        };
        let apigee_trusted_header =
            if optional_bool("APIGEE_TRUSTED_HEADER_ENABLED")?.unwrap_or(false) {
                let config = ApigeeTrustedHeaderConfig {
                    secret: required("APIGEE_TRUSTED_HEADER_SECRET")?,
                    required_scope: optional("ENTRA_REQUIRED_SCOPE"),
                    required_role: Some(
                        optional("ENTRA_REQUIRED_ROLE")
                            .unwrap_or_else(|| GATEWAY_INVOKE_ROLE.to_owned()),
                    ),
                    allowed_groups: optional_csv("ENTRA_ALLOWED_GROUPS"),
                };
                config.validate()?;
                Some(config)
            } else {
                None
            };
        let portal_oidc = if optional_bool("PORTAL_OIDC_ENABLED")?.unwrap_or(false) {
            let config = PortalOidcConfig {
                tenant_id: required("PORTAL_OIDC_TENANT_ID")?,
                client_id: entra_application_id
                    .clone()
                    .ok_or(GatewayError::InvalidConfiguration)?,
                private_key_path: required("PORTAL_OIDC_PRIVATE_KEY_PATH")?,
                certificate_path: required("PORTAL_OIDC_CERTIFICATE_PATH")?,
                admin_emails: optional_csv("PORTAL_ADMIN_EMAILS")
                    .into_iter()
                    .map(|email| email.to_lowercase())
                    .collect(),
                admin_object_ids: optional_csv("PORTAL_ADMIN_OBJECT_IDS")
                    .into_iter()
                    .map(|object_id| object_id.to_lowercase())
                    .collect(),
                issuer: required("PORTAL_OIDC_ISSUER")?,
                discovery_url: required("PORTAL_OIDC_DISCOVERY_URL")?,
                redirect_uri: required("PORTAL_OIDC_REDIRECT_URI")?,
                post_logout_redirect_uri: required("PORTAL_OIDC_POST_LOGOUT_REDIRECT_URI")?,
                session_ttl_seconds: optional_i64("PORTAL_SESSION_TTL_SECONDS").unwrap_or(28_800),
                login_ttl_seconds: optional_i64("PORTAL_LOGIN_TTL_SECONDS").unwrap_or(600),
                cookie_secure: optional_bool("PORTAL_SESSION_COOKIE_SECURE")?.unwrap_or(true),
            };
            config.validate()?;
            Some(config)
        } else {
            None
        };
        let owner_entra_auth = if optional_bool("OWNER_ENTRA_AUTH_ENABLED")?.unwrap_or(false) {
            let config = EntraAuthConfig {
                tenant_id: required("OWNER_ENTRA_TENANT_ID")?,
                audience: entra_application_id
                    .clone()
                    .ok_or(GatewayError::InvalidConfiguration)?,
                issuer: required("OWNER_ENTRA_ISSUER")?,
                oidc_discovery_url: required("OWNER_ENTRA_OIDC_DISCOVERY_URL")?,
                required_scope: None,
                required_role: None,
                allowed_groups: Vec::new(),
                accepted_algorithms: with_default(
                    optional_csv("OWNER_ENTRA_ACCEPTED_ALGORITHMS"),
                    vec!["RS256".to_owned()],
                ),
                relayna_key_header: relayna_key_header.clone(),
                jwks_cache_ttl_seconds: optional_u64("OWNER_ENTRA_JWKS_CACHE_TTL_SECONDS")
                    .unwrap_or(300),
                clock_skew_seconds: optional_i64("OWNER_ENTRA_CLOCK_SKEW_SECONDS").unwrap_or(60),
            };
            config.validate()?;
            Some(config)
        } else {
            None
        };
        let entra_auth_debug = optional_bool("ENTRA_AUTH_DEBUG")?.unwrap_or(false);
        let gateway_bind_addr = required("GATEWAY_BIND_ADDR")?
            .parse()
            .map_err(|_| GatewayError::InvalidConfiguration)?;
        let gateway_control_bind_addr = required("GATEWAY_CONTROL_BIND_ADDR")?
            .parse()
            .map_err(|_| GatewayError::InvalidConfiguration)?;
        let gateway_max_buffered_requests = optional_positive_usize(
            "GATEWAY_MAX_BUFFERED_REQUESTS",
            DEFAULT_MAX_BUFFERED_REQUESTS,
        )?;
        let gateway_max_inflight_buffer_bytes = optional_positive_usize(
            "GATEWAY_MAX_INFLIGHT_BUFFER_BYTES",
            DEFAULT_MAX_INFLIGHT_BUFFER_BYTES,
        )?;
        let gateway_preauth_source_rps = optional_positive_usize(
            "GATEWAY_PREAUTH_SOURCE_RPS",
            gateway_core::auth_admission::DEFAULT_SOURCE_RPS,
        )?;
        let gateway_size_aware_body_policy = if optional("GATEWAY_MAX_BODY_WORKING_BYTES").is_some()
        {
            let policy = gateway_proxy::SizeAwareBodyPolicy {
                max_working_bytes: optional_positive_usize("GATEWAY_MAX_BODY_WORKING_BYTES", 0)?,
                elastic_max_requests: optional("GATEWAY_BODY_ELASTIC_MAX_REQUESTS")
                    .map(|_| optional_positive_usize("GATEWAY_BODY_ELASTIC_MAX_REQUESTS", 0))
                    .transpose()?,
                reserved_small_requests: match optional("GATEWAY_SMALL_BODY_RESERVED_REQUESTS") {
                    Some(value) => value
                        .parse()
                        .map_err(|_| GatewayError::InvalidConfiguration)?,
                    None => 0,
                },
                workspace_multiplier: optional_positive_usize(
                    "GATEWAY_BODY_WORKSPACE_MULTIPLIER",
                    2,
                )?,
                upload_timeout: std::time::Duration::from_millis(optional_positive_usize(
                    "GATEWAY_BODY_UPLOAD_TIMEOUT_MS",
                    gateway_proxy::body_admission::DEFAULT_BODY_UPLOAD_TIMEOUT.as_millis() as usize,
                )? as u64),
            };
            policy.validate(gateway_max_buffered_requests)?;
            Some(policy)
        } else {
            if [
                "GATEWAY_BODY_ELASTIC_MAX_REQUESTS",
                "GATEWAY_SMALL_BODY_RESERVED_REQUESTS",
                "GATEWAY_BODY_WORKSPACE_MULTIPLIER",
                "GATEWAY_BODY_UPLOAD_TIMEOUT_MS",
            ]
            .iter()
            .any(|name| optional(name).is_some())
            {
                return Err(GatewayError::InvalidConfiguration);
            }
            None
        };
        let defaults = BodyWaitPolicy::default();
        let gateway_body_wait_policy = BodyWaitPolicy {
            max_waiters: match optional("GATEWAY_MAX_BODY_WAITERS") {
                Some(value) => value
                    .parse()
                    .map_err(|_| GatewayError::InvalidConfiguration)?,
                None => defaults.max_waiters,
            },
            timeout: std::time::Duration::from_millis(optional_positive_usize(
                "GATEWAY_BODY_WAIT_TIMEOUT_MS",
                defaults.timeout.as_millis() as usize,
            )? as u64),
        };
        gateway_body_wait_policy.validate(
            gateway_size_aware_body_policy
                .and_then(|p| p.elastic_max_requests)
                .unwrap_or(gateway_max_buffered_requests),
        )?;
        let gateway_max_upstream_requests = optional("GATEWAY_MAX_UPSTREAM_REQUESTS")
            .map(|_| optional_positive_usize("GATEWAY_MAX_UPSTREAM_REQUESTS", 0))
            .transpose()?;
        if gateway_max_upstream_requests
            .is_some_and(|limit| limit > tokio::sync::Semaphore::MAX_PERMITS)
        {
            return Err(GatewayError::InvalidConfiguration);
        }
        let gateway_preauth_source_burst = optional_positive_usize(
            "GATEWAY_PREAUTH_SOURCE_BURST",
            gateway_core::auth_admission::DEFAULT_SOURCE_BURST,
        )?;
        gateway_core::auth_admission::RequestAdmission::new(
            gateway_preauth_source_rps,
            gateway_preauth_source_burst,
        )?;
        let log_level = required("LOG_LEVEL")?;

        Ok(Self {
            database_url,
            redis_url,
            litellm_base_url,
            litellm_service_key,
            prefer_direct_openai,
            direct_anthropic_base_url,
            direct_anthropic_service_key,
            gateway_admin_token,
            direct_openai_base_url,
            direct_openai_service_key,
            token_metered_services: optional_csv("GATEWAY_TOKEN_METERED_SERVICES"),
            relayna_worker_token,
            relayna_studio_base_url,
            relayna_studio_token,
            guardrail_pii_mapping_ttl_seconds,
            guardrail_mapping_encryption_key,
            unverified_bearer_enabled,
            relayna_key_header,
            entra_auth,
            apigee_trusted_header,
            portal_oidc,
            owner_entra_auth,
            entra_auth_debug,
            gateway_bind_addr,
            gateway_control_bind_addr,
            gateway_max_buffered_requests,
            gateway_body_wait_policy,
            gateway_max_inflight_buffer_bytes,
            gateway_size_aware_body_policy,
            gateway_max_upstream_requests,
            gateway_preauth_source_rps,
            gateway_preauth_source_burst,
            log_level,
        })
    }

    pub fn gateway_auth_env(&self) -> GatewayAuthEnv {
        GatewayAuthEnv {
            unverified_bearer_enabled: self.unverified_bearer_enabled,
            relayna_key_header: self.relayna_key_header.clone(),
            entra_auth: self.entra_auth.clone(),
            apigee_trusted_header: self.apigee_trusted_header.clone(),
        }
    }
}

fn required(name: &str) -> GatewayResult<String> {
    env::var(name)
        .map(|value| value.trim().to_owned())
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or(GatewayError::InvalidConfiguration)
}

fn optional(name: &str) -> Option<String> {
    env::var(name)
        .map(|value| value.trim().to_owned())
        .ok()
        .filter(|value| !value.is_empty())
}

fn optional_csv(name: &str) -> Vec<String> {
    optional(name)
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn with_default(values: Vec<String>, default: Vec<String>) -> Vec<String> {
    if values.is_empty() {
        default
    } else {
        values
    }
}

fn optional_bool(name: &str) -> GatewayResult<Option<bool>> {
    optional(name)
        .map(|value| match value.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Ok(true),
            "false" | "0" | "no" => Ok(false),
            _ => Err(GatewayError::InvalidConfiguration),
        })
        .transpose()
}

fn optional_u64(name: &str) -> Option<u64> {
    optional(name).and_then(|value| value.parse::<u64>().ok())
}

fn optional_i64(name: &str) -> Option<i64> {
    optional(name).and_then(|value| value.parse::<i64>().ok())
}

fn optional_positive_usize(name: &str, default: usize) -> GatewayResult<usize> {
    match optional(name) {
        Some(value) => value
            .parse::<usize>()
            .ok()
            .filter(|value| *value > 0)
            .ok_or(GatewayError::InvalidConfiguration),
        None => Ok(default),
    }
}

/// The keyring and the explicit set of human revealers live outside
/// database-controlled policy. They cannot be granted by a settings edit.
pub fn request_logs(
    store: &gateway_store::PostgresStore,
) -> GatewayResult<(
    gateway_store::postgres::request_log::RequestLogs,
    gateway_core::request_log::CaptureSink,
    tokio::sync::mpsc::Receiver<gateway_core::request_log::CaptureJob>,
)> {
    use gateway_store::postgres::request_log::{KeyRing, RequestLogs};
    use std::{collections::HashSet, io::Read};
    let keys = env::var_os("GATEWAY_REQUEST_LOG_KEYS_FILE")
        .map(|file| {
            let mut bytes = zeroize::Zeroizing::new(Vec::new());
            std::fs::File::open(file)
                .and_then(|f| f.take(16385).read_to_end(&mut bytes))
                .map_err(|_| GatewayError::InvalidConfiguration)?;
            if bytes.len() > 16384 {
                return Err(GatewayError::InvalidConfiguration);
            }
            KeyRing::parse(&bytes)
        })
        .transpose()?;
    let members = env::var_os("GATEWAY_REQUEST_LOG_REVEAL_MEMBERS")
        .unwrap_or_default()
        .into_string()
        .map_err(|_| GatewayError::InvalidConfiguration)?;
    let members = members
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| uuid::Uuid::parse_str(s).map_err(|_| GatewayError::InvalidConfiguration))
        .collect::<GatewayResult<HashSet<_>>>()?;
    if members.len() > 256 || members.iter().any(uuid::Uuid::is_nil) {
        return Err(GatewayError::InvalidConfiguration);
    }
    Ok(RequestLogs::new(store, keys, members))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_config() {
        assert_eq!(
            required("REL_AYNA_GATEWAY_DOES_NOT_EXIST").unwrap_err(),
            GatewayError::InvalidConfiguration
        );
    }
}
