//! Route-selected identity requirements and opt-in transport contracts.
use crate::{EntraIdentityContext, GatewayError, GatewayResult};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EndpointAccess {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authentication_profiles: Option<crate::auth_profiles::AuthenticationProfiles>,
    /// Explicit key-only mode; absent overrides retain released authentication.
    pub skip_entra: bool,
    pub entra: Option<EndpointEntraPolicy>,
    pub accessa: Option<AccessaBinding>,
    /// Absent keeps ordinary endpoints HTTP-only. Accessa retains its own limits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub websocket: Option<WebSocketSettings>,
    /// Expose the Relayna SDK task HTTP contract under a service wildcard.
    #[serde(skip_serializing_if = "task_service_disabled")]
    pub relayna_tasks: Option<bool>,
    /// Bridge transports are independent of the generic socket wildcard.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relayna_bridge: Option<BridgeSettings>,
    /// Enforce conversation v1 commands only for explicitly opted-in task services.
    #[serde(skip_serializing_if = "task_service_disabled")]
    pub relayna_conversation: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_token_forwarding: Option<UserTokenForwarding>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BridgeSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub websocket: Option<WebSocketSettings>,
    pub mcp_tasks: bool,
}

impl BridgeSettings {
    /// Bind the task namespace to a delegated user on this registration.
    /// The prefix is public and confers no authority by itself.
    pub fn principal(service: &str, identity: &EntraIdentityContext) -> GatewayResult<String> {
        use sha2::{Digest, Sha256};
        let user = identity
            .object_id
            .as_deref()
            .filter(|id| valid_claim(id))
            .ok_or(GatewayError::PolicyDenied)?;
        if identity.scopes.is_empty() || !valid_claim(&identity.tenant_id) {
            return Err(GatewayError::PolicyDenied);
        }
        let mut hash = Sha256::new();
        for part in [service, &identity.tenant_id, user] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part);
        }
        Ok(format!("{service}~{:x}", hash.finalize()))
    }
}

fn task_service_disabled(enabled: &Option<bool>) -> bool {
    !enabled.unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebSocketSettings {
    pub idle_timeout_ms: u64,
    /// Per gateway process, shared with Accessa under the instance ceiling.
    pub max_connections: usize,
    pub max_connections_per_key: usize,
    /// Bounds individual frames and the combined size of fragmented messages.
    pub max_frame_bytes: usize,
    pub max_session_duration_seconds: u64,
}

impl Default for WebSocketSettings {
    fn default() -> Self {
        Self {
            idle_timeout_ms: 60_000,
            max_connections: 100,
            max_connections_per_key: 10,
            max_frame_bytes: 1_048_576,
            max_session_duration_seconds: 3600,
        }
    }
}

impl WebSocketSettings {
    pub fn validate(&self) -> GatewayResult<()> {
        if !(100..=600_000).contains(&self.idle_timeout_ms)
            || !(1..=10_000).contains(&self.max_connections)
            || !(1..=self.max_connections).contains(&self.max_connections_per_key)
            || !(125..=16_777_216).contains(&self.max_frame_bytes)
            || !(1..=86_400).contains(&self.max_session_duration_seconds)
        {
            return Err(GatewayError::InvalidServicePayload);
        }
        Ok(())
    }
}

/// Registration metadata only; the user token itself never belongs in this type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UserTokenForwarding {
    pub enabled: bool,
    pub header: String,
}

impl Default for UserTokenForwarding {
    fn default() -> Self {
        Self {
            enabled: false,
            header: "x-access-token".into(),
        }
    }
}

impl UserTokenForwarding {
    pub fn validate(&self) -> GatewayResult<()> {
        let name = self.header.to_ascii_lowercase();
        // A delegated token must not change HTTP semantics, upstream credentials,
        // trusted identity, correlation or proxy routing metadata.
        if name.len() > 128
            || http::header::HeaderName::from_bytes(name.as_bytes()).is_err()
            || [
                "accept",
                "accept-encoding",
                "accept-language",
                "authorization",
                "proxy-authorization",
                "host",
                "connection",
                "keep-alive",
                "upgrade",
                "te",
                "trailer",
                "transfer-encoding",
                "cookie",
                "set-cookie",
                "origin",
                "referer",
                "forwarded",
                "via",
                "range",
                "expect",
                "cache-control",
                "pragma",
                "date",
                "location",
                "server",
                "vary",
                "allow",
                "etag",
                "last-modified",
                "traceparent",
                "tracestate",
                "baggage",
                "x-api-key",
                "api-key",
                "x-request-id",
                "x-correlation-id",
                "x-amzn-trace-id",
            ]
            .contains(&name.as_str())
            || [
                "content-",
                "accept-",
                "if-",
                "sec-",
                "access-control-",
                "proxy-",
                "x-caller-",
                "x-route-",
                "x-relayna-",
                "x-apigee-",
                "x-forwarded-",
                "x-original-",
                "x-envoy-",
                "x-ms-",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            return Err(GatewayError::InvalidServicePayload);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointEntraPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    #[serde(default)]
    pub required_scopes: Vec<String>,
    #[serde(default)]
    pub required_roles: Vec<String>,
    #[serde(default)]
    pub allowed_groups: Vec<String>,
    #[serde(default)]
    pub allow_apigee: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessaBinding {
    /// None is the channel discovery endpoint, which cannot open run sockets.
    pub app: Option<String>,
    pub channel: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub http_only: bool,
    pub idle_timeout_ms: u64,
    /// Per gateway process. The instance ceiling is shared by all bindings.
    pub max_connections: usize,
    pub max_connections_per_key: usize,
    pub max_frame_bytes: usize,
}

impl EndpointAccess {
    pub fn is_task_service(&self) -> bool {
        self.relayna_tasks.unwrap_or_default()
    }

    pub fn is_conversation_service(&self) -> bool {
        self.relayna_conversation.unwrap_or_default()
    }

    pub fn identity_for_key(
        &self,
        key_id: uuid::Uuid,
    ) -> GatewayResult<Option<&EndpointEntraPolicy>> {
        match &self.authentication_profiles {
            Some(profiles) => Ok(profiles.select(key_id)?.entra()),
            None => Ok(self.entra.as_ref()),
        }
    }

    pub fn validate(&self, route_pattern: &str) -> GatewayResult<()> {
        if let Some(bridge) = &self.relayna_bridge {
            if !self.is_task_service()
                || self.is_conversation_service()
                || self
                    .entra
                    .as_ref()
                    .is_none_or(|policy| policy.required_scopes.is_empty())
            {
                return Err(GatewayError::InvalidServicePayload);
            }
            if let Some(socket) = &bridge.websocket {
                socket.validate()?;
            }
        }
        if self.is_conversation_service() && !self.is_task_service() {
            return Err(GatewayError::InvalidServicePayload);
        }
        if self.is_task_service()
            && (self.accessa.is_some()
                || self.websocket.is_some()
                || !route_pattern
                    .strip_prefix("/services/")
                    .and_then(|suffix| suffix.strip_suffix("/*"))
                    .is_some_and(|name| crate::validate_service_name(name).is_ok()))
        {
            return Err(GatewayError::InvalidServicePayload);
        }
        if let Some(socket) = &self.websocket {
            socket.validate()?;
            if self.accessa.is_some() {
                return Err(GatewayError::InvalidServicePayload);
            }
        }
        if let Some(forwarding) = &self.user_token_forwarding {
            if self.accessa.is_none() {
                return Err(GatewayError::InvalidServicePayload);
            }
            forwarding.validate()?;
        }
        if let Some(profiles) = &self.authentication_profiles {
            profiles.validate(self.accessa.is_some())?;
            if self.skip_entra || self.entra.is_some() {
                return Err(GatewayError::InvalidServicePayload);
            }
        }
        if self.skip_entra && (self.entra.is_some() || self.accessa.is_some()) {
            return Err(GatewayError::InvalidServicePayload);
        }
        if let Some(policy) = &self.entra {
            policy.validate()?;
        }
        if let Some(binding) = &self.accessa {
            if (self.entra.is_none() && self.authentication_profiles.is_none())
                || !valid_segment(&binding.channel)
                || binding
                    .app
                    .as_deref()
                    .is_some_and(|app| !valid_segment(app))
                || !(100..=600_000).contains(&binding.idle_timeout_ms)
                || !(1..=10_000).contains(&binding.max_connections)
                || !(1..=binding.max_connections).contains(&binding.max_connections_per_key)
                || !(125..=16_777_216).contains(&binding.max_frame_bytes)
                || !binding.accepts_route_pattern(route_pattern)
            {
                return Err(GatewayError::InvalidServicePayload);
            }
        }
        Ok(())
    }
}

impl AccessaBinding {
    fn channel_path(&self) -> Option<String> {
        self.app
            .as_ref()
            .map(|app| format!("/app/{app}/channel/{}", self.channel))
    }

    pub fn route_pattern(&self) -> String {
        match self.channel_path() {
            Some(path) => format!("{path}/v1/*"),
            None => format!("/channel/{}/v1/me", self.channel),
        }
    }

    pub fn accepts_route_pattern(&self, pattern: &str) -> bool {
        let Some(path) = self.channel_path() else {
            return pattern == self.route_pattern();
        };
        if pattern == path {
            return true;
        }
        match pattern.strip_prefix(&path) {
            Some("/v1/*" | "/agent/*") => true,
            Some(suffix) => suffix
                .strip_prefix("/agent/")
                .and_then(|suffix| suffix.strip_suffix("/v1/*"))
                .is_some_and(valid_segment),
            None => false,
        }
    }

    pub fn allows_path(&self, method: &http::Method, path: &str) -> bool {
        let Some(channel_path) = self.channel_path() else {
            return path == self.route_pattern();
        };
        match path.strip_prefix(&channel_path) {
            Some("") => *method == http::Method::GET,
            Some(suffix) => {
                suffix == "/v1" || suffix.starts_with("/v1/") || agent_endpoint(suffix).is_some()
            }
            None => false,
        }
    }

    pub fn allows_run_socket(&self, path: &str) -> bool {
        !self.http_only
            && self.channel_path().is_some_and(|channel_path| {
                path.strip_prefix(&channel_path).is_some_and(|suffix| {
                    suffix == "/v1/run" || agent_endpoint(suffix) == Some("run")
                })
            })
    }

    pub fn run_path(&self) -> Option<String> {
        self.channel_path()
            .filter(|_| !self.http_only)
            .map(|path| format!("{path}/v1/run"))
    }
}

fn agent_endpoint(suffix: &str) -> Option<&str> {
    let (agent, endpoint) = suffix.strip_prefix("/agent/")?.split_once('/')?;
    valid_segment(agent).then_some(())?;
    endpoint.strip_prefix("v1/")
}

impl EndpointEntraPolicy {
    pub(crate) fn validate(&self) -> GatewayResult<()> {
        if self
            .audience
            .as_deref()
            .is_some_and(|audience| !valid_claim(audience))
            || self
                .required_scopes
                .iter()
                .chain(&self.required_roles)
                .chain(&self.allowed_groups)
                .any(|value| !valid_claim(value))
        {
            return Err(GatewayError::InvalidServicePayload);
        }
        Ok(())
    }

    /// An omitted audience uses the gateway's configured Entra audience.
    pub fn expected_audience<'a>(&'a self, default: Option<&'a str>) -> GatewayResult<&'a str> {
        self.audience
            .as_deref()
            .or(default)
            .filter(|audience| !audience.trim().is_empty())
            .ok_or(GatewayError::InvalidConfiguration)
    }

    /// Check claims only after JWT signature or Apigee HMAC verification.
    pub fn authorize(
        &self,
        identity: &EntraIdentityContext,
        now: i64,
        default_audience: Option<&str>,
    ) -> GatewayResult<()> {
        let audience = self.expected_audience(default_audience)?;
        if !identity.audiences.iter().any(|aud| aud == audience) {
            return Err(GatewayError::InvalidEntraAudience);
        }
        if identity.expires_at.is_none_or(|exp| exp <= now) {
            return Err(GatewayError::ExpiredEntraToken);
        }
        if self
            .required_scopes
            .iter()
            .any(|scope| !identity.scopes.contains(scope))
            || self
                .required_roles
                .iter()
                .any(|role| !identity.roles.contains(role))
            || (!self.allowed_groups.is_empty()
                && !self
                    .allowed_groups
                    .iter()
                    .any(|group| identity.groups.contains(group)))
        {
            return Err(GatewayError::InsufficientEntraAuthorization);
        }
        Ok(())
    }
}

fn valid_claim(value: &str) -> bool {
    !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_whitespace)
}

fn valid_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn websocket_settings_are_opt_in_bounded_and_route_scoped() {
        let legacy: EndpointAccess = serde_json::from_value(json!({})).unwrap();
        assert!(legacy.websocket.is_none());
        assert!(serde_json::to_value(legacy)
            .unwrap()
            .get("websocket")
            .is_none());
        let settings = WebSocketSettings::default();
        settings.validate().unwrap();
        for route in ["/litellm/*", "/v1/responses"] {
            let setting: RouteIdentitySetting =
                serde_json::from_value(json!({"route":route,"access":{"websocket":{}}})).unwrap();
            setting.validate().unwrap();
            assert_eq!(setting.access.websocket, Some(settings.clone()));
            let read: RouteIdentitySetting =
                serde_json::from_value(serde_json::to_value(setting).unwrap()).unwrap();
            read.validate().unwrap();
        }
        let invalid: Vec<serde_json::Value> = vec![
            json!({"idle_timeout_ms":0}),
            json!({"idle_timeout_ms":600001}),
            json!({"max_connections":0}),
            json!({"max_connections":10001}),
            json!({"max_connections":1,"max_connections_per_key":2}),
            json!({"max_connections_per_key":0}),
            json!({"max_frame_bytes":124}),
            json!({"max_frame_bytes":16777217}),
            json!({"max_session_duration_seconds":0}),
            json!({"max_session_duration_seconds":86401}),
        ];
        for value in invalid {
            assert!(serde_json::from_value::<WebSocketSettings>(value)
                .unwrap()
                .validate()
                .is_err());
        }
        for route in IDENTITY_ROUTES.iter().filter(|route| {
            !matches!(
                route,
                crate::Route::Responses | crate::Route::LiteLlmPassthrough
            )
        }) {
            let setting: RouteIdentitySetting =
                serde_json::from_value(json!({"route":route.as_str(),"access":{"websocket":{}}}))
                    .unwrap();
            assert!(setting.validate().is_err());
        }
        let mut service = access();
        service.websocket = Some(settings);
        assert!(service.validate("/app/tara/channel/web/v1/*").is_err());
        service.accessa = None;
        assert!(service.validate("/services/example/*").is_ok());
        assert!(serde_json::from_value::<WebSocketSettings>(json!({"unknown":true})).is_err());
    }

    fn access() -> EndpointAccess {
        serde_json::from_value(json!({"entra":{"audience":"api://accessa","required_scopes":["run"],"required_roles":["invoke"],"allowed_groups":["staff"]},
            "accessa":{"app":"tara","channel":"web","idle_timeout_ms":60000,"max_connections":10,"max_connections_per_key":2,"max_frame_bytes":1024}})).unwrap()
    }
    fn identity() -> EntraIdentityContext {
        serde_json::from_value(json!({"tenant_id":"tenant","subject":null,"object_id":"user","app_id":null,"authorized_party":null,
            "email":null,"display_name":null,"nonce":null,"scopes":["run"],"roles":["invoke"],"groups":["staff"],"token_version":"2.0","source":"jwt",
            "audiences":["api://accessa"],"expires_at":200})).unwrap()
    }
    #[test]
    fn forwarding_is_opt_in_and_rejects_reserved_or_invalid_headers() {
        let mut value = access();
        assert!(!serde_json::to_value(&value)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("user_token_forwarding"));
        let default: UserTokenForwarding = serde_json::from_value(json!({})).unwrap();
        assert!(!default.enabled);
        assert_eq!(default.header, "x-access-token");
        value.user_token_forwarding = Some(default);
        for name in [
            "x-access-token",
            "X-Delegated-Identity",
            "delegated-user-jwt",
        ] {
            value.user_token_forwarding.as_mut().unwrap().header = name.into();
            assert!(value.validate("/app/tara/channel/web/v1/*").is_ok());
        }
        for name in [
            "",
            "bad header",
            "bad\r\nheader",
            "Authorization",
            "X-Api-Key",
            "X-Relayna-Key",
            "X-Caller-oid",
            "x-route-app",
            "x-apigee-entra-identity",
            "content-type",
            "transfer-encoding",
            "host",
            "cookie",
            "connection",
            "upgrade",
            "sec-websocket-key",
            "traceparent",
            "x-forwarded-host",
        ] {
            value.user_token_forwarding.as_mut().unwrap().header = name.into();
            assert!(
                value.validate("/app/tara/channel/web/v1/*").is_err(),
                "{name}"
            );
        }
        value.user_token_forwarding = Some(UserTokenForwarding::default());
        value.accessa = None;
        assert!(value.validate("/legacy/*").is_err());
    }
    #[test]
    fn validate_bindings_and_claims() {
        assert!(EndpointAccess::default().validate("/legacy/*").is_ok());
        let good = access();
        assert!(good.validate("/app/tara/channel/web/v1/*").is_ok());
        assert!(good.validate("/app/docgen/channel/web/v1/*").is_err());
        let binding = good.accessa.as_ref().unwrap();
        assert_eq!(binding.run_path().unwrap(), "/app/tara/channel/web/v1/run");
        let mut discovery = good.clone();
        discovery.accessa.as_mut().unwrap().app = None;
        assert!(discovery.validate("/channel/web/v1/me").is_ok());
        assert_eq!(discovery.accessa.unwrap().run_path(), None);
        let mutations: Vec<fn(&mut EndpointAccess)> = vec![
            |v| v.entra = None,
            |v| v.entra.as_mut().unwrap().audience = Some(String::new()),
            |v| v.entra.as_mut().unwrap().audience = Some("x".repeat(513)),
            |v| {
                v.entra
                    .as_mut()
                    .unwrap()
                    .required_scopes
                    .push("bad scope".into())
            },
            |v| v.accessa.as_mut().unwrap().channel = "../web".into(),
            |v| v.accessa.as_mut().unwrap().app = Some(String::new()),
            |v| v.accessa.as_mut().unwrap().idle_timeout_ms = 0,
            |v| v.accessa.as_mut().unwrap().max_connections = 0,
            |v| v.accessa.as_mut().unwrap().max_connections_per_key = 11,
            |v| v.accessa.as_mut().unwrap().max_frame_bytes = 124,
        ];
        for mutate in mutations {
            let mut value = good.clone();
            mutate(&mut value);
            assert!(value.validate("/app/tara/channel/web/v1/*").is_err());
        }
        assert!(!valid_segment(&"x".repeat(65)));
        assert!(valid_segment("valid_1-2"));
        let policy = good.entra.unwrap();
        assert!(policy.authorize(&identity(), 100, None).is_ok());
        for (field, value, expected) in [
            (
                "audiences",
                json!(["other"]),
                GatewayError::InvalidEntraAudience,
            ),
            ("expires_at", json!(100), GatewayError::ExpiredEntraToken),
            ("expires_at", json!(null), GatewayError::ExpiredEntraToken),
            (
                "scopes",
                json!([]),
                GatewayError::InsufficientEntraAuthorization,
            ),
            (
                "roles",
                json!([]),
                GatewayError::InsufficientEntraAuthorization,
            ),
            (
                "groups",
                json!([]),
                GatewayError::InsufficientEntraAuthorization,
            ),
        ] {
            let mut claims = serde_json::to_value(identity()).unwrap();
            claims[field] = value;
            assert_eq!(
                policy.authorize(&serde_json::from_value(claims).unwrap(), 100, None),
                Err(expected)
            );
        }
        let policy = EndpointEntraPolicy {
            required_scopes: vec![],
            required_roles: vec![],
            allowed_groups: vec![],
            ..policy
        };
        assert!(policy.authorize(&identity(), 100, None).is_ok());
        assert!(serde_json::from_value::<EndpointAccess>(json!({"unknown":true})).is_err());
    }

    #[test]
    fn accessa_phase_one_routes_stay_within_the_bound_channel() {
        use http::Method;

        let access = access();
        let mut binding = access.accessa.as_ref().unwrap().clone();
        let channel = "/app/tara/channel/web";
        for suffix in ["", "/v1/*", "/agent/*", "/agent/qa/v1/*"] {
            access.validate(&format!("{channel}{suffix}")).unwrap();
        }
        for suffix in ["/*", "2/agent/*", "/agent/qa/*", "/agent/qa/extra/v1/*"] {
            assert!(access.validate(&format!("{channel}{suffix}")).is_err());
        }
        assert!(binding.allows_path(&Method::GET, channel));
        assert!(!binding.allows_path(&Method::POST, channel));
        for suffix in ["/v1/run", "/agent/qa/v1/run"] {
            assert!(binding.allows_run_socket(&format!("{channel}{suffix}")));
        }
        for suffix in [
            "/agent/qa/v1/card",
            "/agent/qa/v1/runs",
            "/agent/qa/v1/run/extra",
        ] {
            let path = format!("{channel}{suffix}");
            assert!(binding.allows_path(&Method::GET, &path));
            assert!(!binding.allows_run_socket(&path));
        }
        assert!(!binding.allows_path(&Method::GET, &format!("{channel}/agent/qa/v2/card")));
        binding.http_only = true;
        let run = format!("{channel}/agent/qa/v1/run");
        assert!(binding.allows_path(&Method::GET, &run));
        assert!(!binding.allows_run_socket(&run));
    }
}

/// Canonical request-plane routes. Aliases resolve to the same entry.
pub const IDENTITY_ROUTES: &[crate::Route] = &[
    crate::Route::ChatCompletions,
    crate::Route::Responses,
    crate::Route::LiteLlmEmbeddings,
    crate::Route::LiteLlmRerank,
    crate::Route::LiteLlmAudioTranscriptions,
    crate::Route::AnthropicMessages,
    crate::Route::AnthropicMessagesCountTokens,
    crate::Route::AnthropicMessageBatches,
    crate::Route::AnthropicMessageBatch,
    crate::Route::AnthropicMessageBatchResults,
    crate::Route::AnthropicMessageBatchCancel,
    crate::Route::AnthropicModels,
    crate::Route::DirectOpenAi,
    crate::Route::LiteLlmPassthrough,
    crate::Route::Summary,
    crate::Route::Translation,
    crate::Route::Ocr,
    crate::Route::ServiceWildcard,
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteIdentitySetting {
    pub route: String,
    pub access: EndpointAccess,
}
impl RouteIdentitySetting {
    pub fn validate(&self) -> GatewayResult<()> {
        if !IDENTITY_ROUTES
            .iter()
            .any(|route| route.as_str() == self.route)
            || self.access.accessa.is_some()
            || (self.access.websocket.is_some()
                && !matches!(self.route.as_str(), "/litellm/*" | "/v1/responses"))
        {
            return Err(GatewayError::InvalidServicePayload);
        }
        self.access.validate(&self.route)
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    #[test]
    fn bridge_is_scoped_and_never_enables_wildcard_sockets() {
        let valid = serde_json::json!({"relayna_tasks":true,"entra":{"required_scopes":["invoke"]},
            "relayna_bridge":{"websocket":{},"mcp_tasks":true}});
        let parse = |value| serde_json::from_value::<EndpointAccess>(value).unwrap();
        parse(valid.clone()).validate("/services/report/*").unwrap();
        for (field, value) in [
            ("websocket", serde_json::json!({})),
            ("entra", serde_json::json!({})),
            ("relayna_tasks", false.into()),
            ("relayna_conversation", true.into()),
            (
                "relayna_bridge",
                serde_json::json!({"websocket":{"max_connections":0}}),
            ),
        ] {
            let mut invalid = valid.clone();
            invalid[field] = value;
            assert!(parse(invalid).validate("/services/report/*").is_err());
        }
        let mut identity: EntraIdentityContext = serde_json::from_value(serde_json::json!({
            "object_id":"one","tenant_id":"a","scopes":["invoke"],"roles":[],"groups":[],
            "token_version":"2.0","source":"jwt"
        }))
        .unwrap();
        let owner = |identity: &EntraIdentityContext| BridgeSettings::principal("report", identity);
        let first = owner(&identity).unwrap();
        identity.tenant_id = "b".into();
        assert_ne!(first, owner(&identity).unwrap());
        identity.scopes.clear();
        assert!(owner(&identity).is_err());
        identity.object_id = None;
        assert!(owner(&identity).is_err());
    }

    #[test]
    fn conversation_validation_requires_explicit_task_registration() {
        let mut access = EndpointAccess::default();
        assert!(!access.is_conversation_service());
        assert!(serde_json::to_value(&access)
            .unwrap()
            .get("relayna_conversation")
            .is_none());
        access.relayna_conversation = Some(true);
        assert_eq!(
            access.validate("/services/example/*"),
            Err(GatewayError::InvalidServicePayload)
        );
        access.relayna_tasks = Some(true);
        access.validate("/services/example/*").unwrap();
        assert!(access.validate("/v1/responses").is_err());
        assert_eq!(
            serde_json::to_value(&access).unwrap()["relayna_conversation"],
            true
        );
    }

    #[test]
    fn explicit_identity_modes_validate_and_round_trip() {
        for route in IDENTITY_ROUTES {
            for access in [
                serde_json::json!({}),
                serde_json::json!({"skip_entra":true}),
                serde_json::json!({"entra":{}}),
                serde_json::json!({"entra":{"audience":"api://service"}}),
            ] {
                let setting: RouteIdentitySetting = serde_json::from_value(
                    serde_json::json!({"route":route.as_str(),"access":access}),
                )
                .unwrap();
                setting.validate().unwrap();
                assert_eq!(
                    serde_json::from_value::<RouteIdentitySetting>(
                        serde_json::to_value(&setting).unwrap()
                    )
                    .unwrap()
                    .access,
                    setting.access
                );
            }
        }
        for value in [
            serde_json::json!({"route":"/unknown","access":{}}),
            serde_json::json!({"route":"/v1/chat/completions","access":{"entra":{"audience":""}}}),
            serde_json::json!({"route":"/v1/chat/completions","access":{"skip_entra":true,"entra":{"audience":"api://service"}}}),
            serde_json::json!({"route":"/v1/chat/completions","access":{"accessa":{"app":"tara","channel":"web","idle_timeout_ms":1000,"max_connections":1,"max_connections_per_key":1,"max_frame_bytes":125}}}),
        ] {
            assert!(serde_json::from_value::<RouteIdentitySetting>(value)
                .unwrap()
                .validate()
                .is_err());
        }
        assert!(serde_json::from_value::<EndpointAccess>(serde_json::json!({"skip_entra":true,"accessa":{"app":"tara","channel":"web","idle_timeout_ms":1000,"max_connections":1,"max_connections_per_key":1,"max_frame_bytes":125}})).unwrap().validate("/app/tara/channel/web/v1/*").is_err());
    }
}
