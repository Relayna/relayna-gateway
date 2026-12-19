use crate::{GatewayError, GatewayResult, Route};
use async_trait::async_trait;
use gateway_time::Timestamp;
use http::Method;
use serde::{Deserialize, Serialize};

pub const CHAT_COMPLETIONS_ROUTE_ID: &str = "chat-completions";
pub const EMBEDDINGS_ROUTE_ID: &str = "embeddings";
pub const AUDIO_TRANSCRIPTIONS_ROUTE_ID: &str = "audio-transcriptions";
pub const RERANK_ROUTE_ID: &str = "rerank";
pub const RESPONSES_ROUTE_ID: &str = "responses";
pub const ANTHROPIC_MESSAGES_ROUTE_ID: &str = "messages";
pub const ANTHROPIC_MESSAGES_COUNT_TOKENS_ROUTE_ID: &str = "messages-count-tokens";
pub const ANTHROPIC_MESSAGE_BATCHES_ROUTE_ID: &str = "message-batches";
pub const ANTHROPIC_MESSAGE_BATCH_ROUTE_ID: &str = "message-batch";
pub const ANTHROPIC_MESSAGE_BATCH_RESULTS_ROUTE_ID: &str = "message-batch-results";
pub const ANTHROPIC_MESSAGE_BATCH_CANCEL_ROUTE_ID: &str = "message-batch-cancel";
pub const ANTHROPIC_MODELS_ROUTE_ID: &str = "models";
pub const DEFAULT_LITELLM_ROUTE_TIMEOUT_MS: i64 = 120_000;
pub const DEFAULT_LITELLM_ROUTE_REQUEST_BODY_BYTES: i64 = 1_048_576;
pub const DEFAULT_LITELLM_ROUTE_RESPONSE_BODY_BYTES: i64 = 1_048_576;
pub const MAX_LITELLM_ROUTE_TIMEOUT_MS: i64 = 600_000;
pub const MAX_LITELLM_ROUTE_BODY_BYTES: i64 = 104_857_600;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenAiRouteMode {
    #[serde(rename = "managed_by_gateway")]
    #[default]
    ManagedByGateway,
    #[serde(rename = "direct_litellm_passthrough")]
    DirectLiteLlmPassthrough,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenAiRouteSetting {
    pub route_id: String,
    pub route: String,
    pub enabled: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub inherits_wildcard: bool,
    pub mode: OpenAiRouteMode,
    pub timeout_ms: i64,
    pub max_request_body_bytes: i64,
    pub max_response_body_bytes: i64,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LiteLlmRouteLimits {
    pub timeout_ms: i64,
    pub max_request_body_bytes: i64,
    pub max_response_body_bytes: i64,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct OpenAiRouteConfigPatchRequest {
    pub mode: Option<OpenAiRouteMode>,
    pub timeout_ms: Option<i64>,
    pub max_request_body_bytes: Option<i64>,
    pub max_response_body_bytes: Option<i64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiteLlmSensitiveRouteExposure {
    #[default]
    Disabled,
    OperatorOnly,
    ExplicitlyExposed,
    TrustedIngress,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiteLlmAuthenticationMode {
    #[default]
    Gateway,
    LitellmBearer,
}

impl LiteLlmAuthenticationMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gateway => "gateway",
            Self::LitellmBearer => "litellm_bearer",
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct LiteLlmPassthroughSettingsPatchRequest {
    pub authentication_mode: Option<LiteLlmAuthenticationMode>,
    pub blocked_paths: Option<Vec<String>>,
    pub enabled: Option<bool>,
    pub allowed_paths: Option<Vec<String>>,
    pub allowed_methods: Option<Vec<String>>,
    pub ui_exposure: Option<LiteLlmSensitiveRouteExposure>,
    pub admin_api_exposure: Option<LiteLlmSensitiveRouteExposure>,
    pub timeout_ms: Option<i64>,
    pub max_request_body_bytes: Option<i64>,
    pub max_response_body_bytes: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LiteLlmPassthroughSettings {
    pub authentication_mode: LiteLlmAuthenticationMode,
    pub blocked_paths: Vec<String>,
    pub enabled: bool,
    pub allowed_paths: Vec<String>,
    pub allowed_methods: Vec<String>,
    pub ui_exposure: LiteLlmSensitiveRouteExposure,
    pub admin_api_exposure: LiteLlmSensitiveRouteExposure,
    pub timeout_ms: i64,
    pub max_request_body_bytes: i64,
    pub max_response_body_bytes: i64,
    pub updated_at: Timestamp,
}

#[async_trait]
pub trait AdminOpenAiRouteStore: Send + Sync {
    async fn list_route_identities(
        &self,
    ) -> GatewayResult<Vec<crate::endpoint_access::RouteIdentitySetting>>;
    async fn set_route_identity(
        &self,
        _setting: crate::endpoint_access::RouteIdentitySetting,
    ) -> GatewayResult<crate::endpoint_access::RouteIdentitySetting>;

    async fn list_openai_route_settings(&self) -> GatewayResult<Vec<OpenAiRouteSetting>>;
    async fn list_anthropic_route_settings(&self) -> GatewayResult<Vec<OpenAiRouteSetting>>;

    async fn set_openai_route_enabled(
        &self,
        route_id: &str,
        enabled: bool,
    ) -> GatewayResult<Option<OpenAiRouteSetting>>;

    async fn set_openai_route_mode(
        &self,
        route_id: &str,
        mode: OpenAiRouteMode,
    ) -> GatewayResult<Option<OpenAiRouteSetting>>;

    async fn patch_openai_route_config(
        &self,
        route_id: &str,
        patch: OpenAiRouteConfigPatchRequest,
    ) -> GatewayResult<Option<OpenAiRouteSetting>>;

    async fn set_anthropic_route_enabled(
        &self,
        route_id: &str,
        enabled: bool,
    ) -> GatewayResult<Option<OpenAiRouteSetting>>;

    async fn set_anthropic_route_mode(
        &self,
        route_id: &str,
        mode: OpenAiRouteMode,
    ) -> GatewayResult<Option<OpenAiRouteSetting>>;

    async fn patch_anthropic_route_config(
        &self,
        route_id: &str,
        patch: OpenAiRouteConfigPatchRequest,
    ) -> GatewayResult<Option<OpenAiRouteSetting>>;

    async fn get_litellm_passthrough_settings(&self) -> GatewayResult<LiteLlmPassthroughSettings>;

    async fn patch_litellm_passthrough_settings(
        &self,
        patch: LiteLlmPassthroughSettingsPatchRequest,
    ) -> GatewayResult<LiteLlmPassthroughSettings>;
}

#[async_trait]
impl<T> AdminOpenAiRouteStore for std::sync::Arc<T>
where
    T: AdminOpenAiRouteStore + ?Sized,
{
    async fn list_route_identities(
        &self,
    ) -> GatewayResult<Vec<crate::endpoint_access::RouteIdentitySetting>> {
        (**self).list_route_identities().await
    }
    async fn set_route_identity(
        &self,
        setting: crate::endpoint_access::RouteIdentitySetting,
    ) -> GatewayResult<crate::endpoint_access::RouteIdentitySetting> {
        (**self).set_route_identity(setting).await
    }
    async fn list_openai_route_settings(&self) -> GatewayResult<Vec<OpenAiRouteSetting>> {
        (**self).list_openai_route_settings().await
    }

    async fn list_anthropic_route_settings(&self) -> GatewayResult<Vec<OpenAiRouteSetting>> {
        (**self).list_anthropic_route_settings().await
    }

    async fn set_openai_route_enabled(
        &self,
        route_id: &str,
        enabled: bool,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        (**self).set_openai_route_enabled(route_id, enabled).await
    }

    async fn set_openai_route_mode(
        &self,
        route_id: &str,
        mode: OpenAiRouteMode,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        (**self).set_openai_route_mode(route_id, mode).await
    }

    async fn patch_openai_route_config(
        &self,
        route_id: &str,
        patch: OpenAiRouteConfigPatchRequest,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        (**self).patch_openai_route_config(route_id, patch).await
    }

    async fn set_anthropic_route_enabled(
        &self,
        route_id: &str,
        enabled: bool,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        (**self)
            .set_anthropic_route_enabled(route_id, enabled)
            .await
    }

    async fn set_anthropic_route_mode(
        &self,
        route_id: &str,
        mode: OpenAiRouteMode,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        (**self).set_anthropic_route_mode(route_id, mode).await
    }

    async fn patch_anthropic_route_config(
        &self,
        route_id: &str,
        patch: OpenAiRouteConfigPatchRequest,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        (**self).patch_anthropic_route_config(route_id, patch).await
    }

    async fn get_litellm_passthrough_settings(&self) -> GatewayResult<LiteLlmPassthroughSettings> {
        (**self).get_litellm_passthrough_settings().await
    }

    async fn patch_litellm_passthrough_settings(
        &self,
        patch: LiteLlmPassthroughSettingsPatchRequest,
    ) -> GatewayResult<LiteLlmPassthroughSettings> {
        (**self).patch_litellm_passthrough_settings(patch).await
    }
}

#[async_trait]
pub trait OpenAiRouteSettingsLookup: Send + Sync {
    async fn route_identity(&self, route: Route) -> GatewayResult<crate::EndpointAccess>;

    async fn audio_transcriptions_inherits_wildcard(&self) -> GatewayResult<bool> {
        Ok(false)
    }

    async fn openai_route_enabled(&self, route: Route) -> GatewayResult<bool>;
    async fn openai_route_mode(&self, route: Route) -> GatewayResult<OpenAiRouteMode>;
    async fn openai_route_limits(&self, route: Route) -> GatewayResult<LiteLlmRouteLimits>;
    async fn anthropic_route_enabled(&self, route: Route) -> GatewayResult<bool>;
    async fn anthropic_route_mode(&self, route: Route) -> GatewayResult<OpenAiRouteMode>;
    async fn anthropic_route_limits(&self, route: Route) -> GatewayResult<LiteLlmRouteLimits>;
    async fn litellm_passthrough_settings(&self) -> GatewayResult<LiteLlmPassthroughSettings>;
}

#[async_trait]
impl<T> OpenAiRouteSettingsLookup for std::sync::Arc<T>
where
    T: OpenAiRouteSettingsLookup + ?Sized,
{
    async fn route_identity(&self, route: Route) -> GatewayResult<crate::EndpointAccess> {
        (**self).route_identity(route).await
    }
    async fn audio_transcriptions_inherits_wildcard(&self) -> GatewayResult<bool> {
        (**self).audio_transcriptions_inherits_wildcard().await
    }

    async fn openai_route_enabled(&self, route: Route) -> GatewayResult<bool> {
        (**self).openai_route_enabled(route).await
    }

    async fn openai_route_mode(&self, route: Route) -> GatewayResult<OpenAiRouteMode> {
        (**self).openai_route_mode(route).await
    }

    async fn openai_route_limits(&self, route: Route) -> GatewayResult<LiteLlmRouteLimits> {
        (**self).openai_route_limits(route).await
    }

    async fn anthropic_route_enabled(&self, route: Route) -> GatewayResult<bool> {
        (**self).anthropic_route_enabled(route).await
    }

    async fn anthropic_route_mode(&self, route: Route) -> GatewayResult<OpenAiRouteMode> {
        (**self).anthropic_route_mode(route).await
    }

    async fn anthropic_route_limits(&self, route: Route) -> GatewayResult<LiteLlmRouteLimits> {
        (**self).anthropic_route_limits(route).await
    }

    async fn litellm_passthrough_settings(&self) -> GatewayResult<LiteLlmPassthroughSettings> {
        (**self).litellm_passthrough_settings().await
    }
}

pub fn openai_route_id(route: Route) -> Option<&'static str> {
    match route {
        Route::ChatCompletions => Some(CHAT_COMPLETIONS_ROUTE_ID),
        Route::Responses => Some(RESPONSES_ROUTE_ID),
        Route::LiteLlmEmbeddings => Some(EMBEDDINGS_ROUTE_ID),
        Route::LiteLlmRerank => Some(RERANK_ROUTE_ID),
        Route::LiteLlmAudioTranscriptions => Some(AUDIO_TRANSCRIPTIONS_ROUTE_ID),
        _ => None,
    }
}

pub fn openai_route_from_id(route_id: &str) -> Option<Route> {
    match route_id {
        CHAT_COMPLETIONS_ROUTE_ID => Some(Route::ChatCompletions),
        RESPONSES_ROUTE_ID => Some(Route::Responses),
        EMBEDDINGS_ROUTE_ID => Some(Route::LiteLlmEmbeddings),
        RERANK_ROUTE_ID => Some(Route::LiteLlmRerank),
        AUDIO_TRANSCRIPTIONS_ROUTE_ID => Some(Route::LiteLlmAudioTranscriptions),
        _ => None,
    }
}

pub fn validate_openai_route_mode(
    route_id: &str,
    mode: Option<OpenAiRouteMode>,
) -> GatewayResult<()> {
    if route_id == AUDIO_TRANSCRIPTIONS_ROUTE_ID && mode == Some(OpenAiRouteMode::ManagedByGateway)
    {
        return Err(GatewayError::InvalidProviderConfigPayload);
    }
    Ok(())
}

pub fn anthropic_route_id(route: Route) -> Option<&'static str> {
    match route {
        Route::AnthropicMessages => Some(ANTHROPIC_MESSAGES_ROUTE_ID),
        Route::AnthropicMessagesCountTokens => Some(ANTHROPIC_MESSAGES_COUNT_TOKENS_ROUTE_ID),
        Route::AnthropicMessageBatches => Some(ANTHROPIC_MESSAGE_BATCHES_ROUTE_ID),
        Route::AnthropicMessageBatch => Some(ANTHROPIC_MESSAGE_BATCH_ROUTE_ID),
        Route::AnthropicMessageBatchResults => Some(ANTHROPIC_MESSAGE_BATCH_RESULTS_ROUTE_ID),
        Route::AnthropicMessageBatchCancel => Some(ANTHROPIC_MESSAGE_BATCH_CANCEL_ROUTE_ID),
        Route::AnthropicModels => Some(ANTHROPIC_MODELS_ROUTE_ID),
        _ => None,
    }
}

pub fn anthropic_route_from_id(route_id: &str) -> Option<Route> {
    match route_id {
        ANTHROPIC_MESSAGES_ROUTE_ID => Some(Route::AnthropicMessages),
        ANTHROPIC_MESSAGES_COUNT_TOKENS_ROUTE_ID => Some(Route::AnthropicMessagesCountTokens),
        ANTHROPIC_MESSAGE_BATCHES_ROUTE_ID => Some(Route::AnthropicMessageBatches),
        ANTHROPIC_MESSAGE_BATCH_ROUTE_ID => Some(Route::AnthropicMessageBatch),
        ANTHROPIC_MESSAGE_BATCH_RESULTS_ROUTE_ID => Some(Route::AnthropicMessageBatchResults),
        ANTHROPIC_MESSAGE_BATCH_CANCEL_ROUTE_ID => Some(Route::AnthropicMessageBatchCancel),
        ANTHROPIC_MODELS_ROUTE_ID => Some(Route::AnthropicModels),
        _ => None,
    }
}

pub fn is_openai_route(route: Route) -> bool {
    openai_route_id(route).is_some()
}

pub fn is_anthropic_route(route: Route) -> bool {
    anthropic_route_id(route).is_some()
}

pub fn is_litellm_canonical_route(route: Route) -> bool {
    is_openai_route(route) || is_anthropic_route(route)
}

impl LiteLlmPassthroughSettingsPatchRequest {
    pub fn validate(&self) -> GatewayResult<()> {
        if let Some(paths) = &self.allowed_paths {
            validate_allowed_paths(paths)?;
        }
        if let Some(paths) = &self.blocked_paths {
            if !paths.is_empty() {
                validate_allowed_paths(paths)?;
            }
        }
        if let Some(methods) = &self.allowed_methods {
            validate_allowed_methods(methods)?;
        }
        if self.admin_api_exposure == Some(LiteLlmSensitiveRouteExposure::TrustedIngress) {
            return Err(GatewayError::InvalidProviderConfigPayload);
        }
        validate_optional_runtime_limit(self.timeout_ms, self.max_request_body_bytes)?;
        validate_optional_runtime_limit(self.timeout_ms, self.max_response_body_bytes)?;
        Ok(())
    }
}

impl OpenAiRouteConfigPatchRequest {
    pub fn validate(&self) -> GatewayResult<()> {
        validate_optional_runtime_limit(self.timeout_ms, self.max_request_body_bytes)?;
        validate_optional_runtime_limit(self.timeout_ms, self.max_response_body_bytes)?;
        Ok(())
    }
}

impl Default for LiteLlmRouteLimits {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_LITELLM_ROUTE_TIMEOUT_MS,
            max_request_body_bytes: DEFAULT_LITELLM_ROUTE_REQUEST_BODY_BYTES,
            max_response_body_bytes: DEFAULT_LITELLM_ROUTE_RESPONSE_BODY_BYTES,
        }
    }
}

impl LiteLlmPassthroughSettings {
    pub fn default_with_updated_at(updated_at: Timestamp) -> Self {
        Self {
            authentication_mode: LiteLlmAuthenticationMode::Gateway,
            blocked_paths: Vec::new(),
            enabled: false,
            allowed_paths: vec!["/v1/*".to_owned()],
            allowed_methods: vec!["GET".to_owned(), "POST".to_owned()],
            ui_exposure: LiteLlmSensitiveRouteExposure::Disabled,
            admin_api_exposure: LiteLlmSensitiveRouteExposure::Disabled,
            timeout_ms: DEFAULT_LITELLM_ROUTE_TIMEOUT_MS,
            max_request_body_bytes: DEFAULT_LITELLM_ROUTE_REQUEST_BODY_BYTES,
            max_response_body_bytes: DEFAULT_LITELLM_ROUTE_RESPONSE_BODY_BYTES,
            updated_at,
        }
    }

    /// Denies apply even when canonical direct routes do not use the wildcard allowlist.
    pub fn denies_path(&self, path: &str) -> bool {
        let path = path.split('?').next().unwrap_or(path);
        !unambiguous_litellm_path(path)
            || self.blocked_paths.iter().any(|pattern| {
                path_matches_allowed_pattern(path, pattern)
                    || path_matches_allowed_pattern(
                        path.trim_end_matches('/'),
                        pattern.trim().trim_end_matches('/'),
                    )
            })
    }

    pub fn allows(&self, method: &Method, path: &str) -> bool {
        let path = path.split('?').next().unwrap_or(path);
        if !self.enabled || self.denies_path(path) {
            return false;
        }
        let method = method.as_str();
        if !self
            .allowed_methods
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(method))
        {
            return false;
        }
        if self.sensitive_exposure_for_path(path) == Some(LiteLlmSensitiveRouteExposure::Disabled) {
            return false;
        }
        self.allowed_paths
            .iter()
            .any(|allowed| path_matches_allowed_pattern(path, allowed))
    }

    pub fn sensitive_exposure_for_path(&self, path: &str) -> Option<LiteLlmSensitiveRouteExposure> {
        if is_litellm_ui_path(path) {
            Some(self.ui_exposure)
        } else if is_litellm_admin_path(path) {
            Some(self.admin_api_exposure)
        } else {
            None
        }
    }

    pub fn trusted_ingress_ui_path_allowed(&self, method: &Method, path: &str) -> bool {
        let path = path.split('?').next().unwrap_or(path);
        if self.denies_path(path) {
            return false;
        }
        if self.ui_exposure != LiteLlmSensitiveRouteExposure::TrustedIngress || !self.enabled {
            return false;
        }
        let method = method.as_str();
        if !self
            .allowed_methods
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(method))
        {
            return false;
        }
        if !(is_litellm_ui_path(path) || is_litellm_ui_support_path(path)) {
            return false;
        }
        self.allowed_paths
            .iter()
            .any(|allowed| path_matches_allowed_pattern(path, allowed))
    }

    pub fn trusted_ingress_passthrough_path_allowed(&self, method: &Method, path: &str) -> bool {
        let path = path.split('?').next().unwrap_or(path);
        if self.denies_path(path) {
            return false;
        }
        if self.trusted_ingress_ui_path_allowed(method, path) {
            return true;
        }
        if self.ui_exposure != LiteLlmSensitiveRouteExposure::TrustedIngress
            || self.admin_api_exposure != LiteLlmSensitiveRouteExposure::ExplicitlyExposed
            || !self.enabled
        {
            return false;
        }
        let method = method.as_str();
        if !self
            .allowed_methods
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(method))
        {
            return false;
        }
        if !is_litellm_admin_path(path) {
            return false;
        }
        self.allowed_paths
            .iter()
            .any(|allowed| path_matches_allowed_pattern(path, allowed))
    }
}

pub fn openai_route_mode_str(mode: OpenAiRouteMode) -> &'static str {
    match mode {
        OpenAiRouteMode::ManagedByGateway => "managed_by_gateway",
        OpenAiRouteMode::DirectLiteLlmPassthrough => "direct_litellm_passthrough",
    }
}

pub fn parse_openai_route_mode(value: &str) -> GatewayResult<OpenAiRouteMode> {
    match value {
        "managed_by_gateway" => Ok(OpenAiRouteMode::ManagedByGateway),
        "direct_litellm_passthrough" => Ok(OpenAiRouteMode::DirectLiteLlmPassthrough),
        _ => Err(GatewayError::InvalidProviderConfigPayload),
    }
}

pub fn litellm_exposure_str(exposure: LiteLlmSensitiveRouteExposure) -> &'static str {
    match exposure {
        LiteLlmSensitiveRouteExposure::Disabled => "disabled",
        LiteLlmSensitiveRouteExposure::OperatorOnly => "operator_only",
        LiteLlmSensitiveRouteExposure::ExplicitlyExposed => "explicitly_exposed",
        LiteLlmSensitiveRouteExposure::TrustedIngress => "trusted_ingress",
    }
}

pub fn parse_litellm_exposure(value: &str) -> GatewayResult<LiteLlmSensitiveRouteExposure> {
    match value {
        "disabled" => Ok(LiteLlmSensitiveRouteExposure::Disabled),
        "operator_only" => Ok(LiteLlmSensitiveRouteExposure::OperatorOnly),
        "explicitly_exposed" => Ok(LiteLlmSensitiveRouteExposure::ExplicitlyExposed),
        "trusted_ingress" => Ok(LiteLlmSensitiveRouteExposure::TrustedIngress),
        _ => Err(GatewayError::InvalidProviderConfigPayload),
    }
}

fn validate_allowed_paths(paths: &[String]) -> GatewayResult<()> {
    if paths.is_empty() || paths.len() > 64 {
        return Err(GatewayError::InvalidProviderConfigPayload);
    }
    for path in paths {
        let path = path.trim();
        if !unambiguous_litellm_path(path)
            || path.contains('?')
            || path.contains('#')
            || path.strip_suffix('*').unwrap_or(path).contains('*')
        {
            return Err(GatewayError::InvalidProviderConfigPayload);
        }
    }
    Ok(())
}

fn validate_allowed_methods(methods: &[String]) -> GatewayResult<()> {
    if methods.is_empty() || methods.len() > 16 {
        return Err(GatewayError::InvalidProviderConfigPayload);
    }
    for method in methods {
        if method.trim().parse::<Method>().is_err() {
            return Err(GatewayError::InvalidProviderConfigPayload);
        }
    }
    Ok(())
}

fn validate_optional_runtime_limit(
    timeout_ms: Option<i64>,
    max_body_bytes: Option<i64>,
) -> GatewayResult<()> {
    if let Some(timeout_ms) = timeout_ms {
        if !(1..=MAX_LITELLM_ROUTE_TIMEOUT_MS).contains(&timeout_ms) {
            return Err(GatewayError::InvalidProviderConfigPayload);
        }
    }
    if let Some(max_body_bytes) = max_body_bytes {
        if !(1..=MAX_LITELLM_ROUTE_BODY_BYTES).contains(&max_body_bytes) {
            return Err(GatewayError::InvalidProviderConfigPayload);
        }
    }
    Ok(())
}

fn unambiguous_litellm_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains(['%', '\\', ';'])
        && !path.contains("//")
        && !path.contains(char::is_whitespace)
        && !path
            .split('/')
            .any(|segment| segment == "." || segment == "..")
}

fn path_matches_allowed_pattern(path: &str, pattern: &str) -> bool {
    let pattern = pattern.trim();
    if let Some(prefix) = pattern.strip_suffix('*') {
        path.starts_with(prefix)
    } else {
        path == pattern
    }
}

fn is_litellm_ui_path(path: &str) -> bool {
    path == "/ui" || path.starts_with("/ui/")
}

fn is_litellm_ui_support_path(path: &str) -> bool {
    const UI_SUPPORT_EXACT: &[&str] = &[
        "/",
        "/get_image",
        "/in_product_nudges",
        "/litellm/.well-known/litellm-ui-config",
        "/login",
        "/logout",
        "/models",
        "/user/info",
        "/v1/models",
        "/v2/login",
    ];
    const UI_SUPPORT_PREFIXES: &[&str] = &[
        "/get/",
        "/health/",
        "/litellm-asset-prefix/",
        "/model/",
        "/model_group/",
        "/public/",
        "/schedule/",
        "/v1/model/",
    ];
    UI_SUPPORT_EXACT.contains(&path)
        || UI_SUPPORT_PREFIXES
            .iter()
            .any(|prefix| path.starts_with(prefix))
}

fn is_litellm_admin_path(path: &str) -> bool {
    const ADMIN_PREFIXES: &[&str] = &[
        "/api/",
        "/audit",
        "/audit/",
        "/key/",
        "/keys/",
        "/user/",
        "/team/",
        "/config/",
        "/config_overrides/",
        "/credentials",
        "/credentials/",
        "/files",
        "/files/",
        "/guardrails/",
        "/health",
        "/health/",
        "/spend/",
        "/global/",
        "/budget/",
        "/customer/",
        "/alerting/",
        "/cache/",
        "/callbacks/",
        "/cloudzero/",
        "/email/",
        "/mcp",
        "/mcp/",
        "/mcp-rest/",
        "/model_hub/",
        "/model_hub_table",
        "/model_hub_table/",
        "/organization/",
        "/policies/",
        "/project/",
        "/prompts/",
        "/provider/",
        "/reload/",
        "/router/",
        "/search_tools/",
        "/sso/",
        "/tag/",
        "/utils/",
        "/v2/",
        "/v1/agents",
        "/v1/agents/",
        "/v1/mcp/",
        "/v1/memory",
        "/v1/memory/",
        "/v1/tool/",
        "/v1/workflows/",
        "/v2/guardrails/",
        "/v2/key/",
        "/v2/model/",
        "/v2/team/",
        "/v2/user/",
        "/v3/",
    ];
    ADMIN_PREFIXES
        .iter()
        .any(|prefix| path == prefix.trim_end_matches('/') || path.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gateway_time::Timestamp;

    #[test]
    fn rerank_is_a_canonical_litellm_route_setting() {
        assert_eq!(openai_route_id(Route::LiteLlmRerank), Some(RERANK_ROUTE_ID));
        assert_eq!(
            openai_route_from_id(RERANK_ROUTE_ID),
            Some(Route::LiteLlmRerank)
        );
        assert!(is_litellm_canonical_route(Route::LiteLlmRerank));
    }

    #[test]
    fn operator_only_sensitive_paths_are_routeable_but_classified() {
        let mut settings = LiteLlmPassthroughSettings::default_with_updated_at(Timestamp::now());
        settings.enabled = true;
        settings.allowed_paths = vec!["/v1/*".to_owned(), "/ui".to_owned(), "/key/*".to_owned()];
        settings.ui_exposure = LiteLlmSensitiveRouteExposure::OperatorOnly;
        settings.admin_api_exposure = LiteLlmSensitiveRouteExposure::OperatorOnly;

        assert!(settings.allows(&Method::GET, "/ui"));
        assert_eq!(
            settings.sensitive_exposure_for_path("/ui"),
            Some(LiteLlmSensitiveRouteExposure::OperatorOnly)
        );
        assert!(settings.allows(&Method::GET, "/key/list"));
        assert_eq!(
            settings.sensitive_exposure_for_path("/key/list"),
            Some(LiteLlmSensitiveRouteExposure::OperatorOnly)
        );
    }

    #[test]
    fn disabled_sensitive_paths_stay_blocked_even_when_allowlisted() {
        let mut settings = LiteLlmPassthroughSettings::default_with_updated_at(Timestamp::now());
        settings.enabled = true;
        settings.allowed_paths = vec!["/v1/*".to_owned(), "/ui".to_owned(), "/key/*".to_owned()];

        assert!(!settings.allows(&Method::GET, "/ui"));
        assert!(!settings.allows(&Method::GET, "/key/list"));
    }

    #[test]
    fn trusted_ingress_ui_exposure_only_bypasses_ui_browser_paths() {
        let mut settings = LiteLlmPassthroughSettings::default_with_updated_at(Timestamp::now());
        settings.enabled = true;
        settings.allowed_paths = vec![
            "/ui".to_owned(),
            "/ui/*".to_owned(),
            "/litellm-asset-prefix/*".to_owned(),
            "/".to_owned(),
            "/v2/login".to_owned(),
            "/health/*".to_owned(),
            "/models".to_owned(),
            "/in_product_nudges".to_owned(),
            "/schedule/*".to_owned(),
            "/user/info".to_owned(),
            "/v1/*".to_owned(),
            "/key/*".to_owned(),
        ];
        settings.allowed_methods = vec!["GET".to_owned(), "POST".to_owned(), "HEAD".to_owned()];
        settings.ui_exposure = LiteLlmSensitiveRouteExposure::TrustedIngress;
        settings.admin_api_exposure = LiteLlmSensitiveRouteExposure::TrustedIngress;

        assert!(settings.trusted_ingress_ui_path_allowed(&Method::GET, "/ui"));
        assert!(settings.trusted_ingress_ui_path_allowed(&Method::GET, "/"));
        assert!(settings.trusted_ingress_ui_path_allowed(&Method::HEAD, "/"));
        assert!(settings
            .trusted_ingress_ui_path_allowed(&Method::GET, "/litellm-asset-prefix/index.js"));
        assert!(settings.trusted_ingress_ui_path_allowed(&Method::POST, "/v2/login"));
        assert!(settings.trusted_ingress_ui_path_allowed(
            &Method::GET,
            "/schedule/model_cost_map_reload/status"
        ));
        assert!(settings.trusted_ingress_ui_path_allowed(&Method::GET, "/health/readiness"));
        assert!(settings.trusted_ingress_ui_path_allowed(&Method::GET, "/in_product_nudges"));
        assert!(settings.trusted_ingress_ui_path_allowed(&Method::GET, "/user/info"));
        assert!(settings.trusted_ingress_ui_path_allowed(&Method::GET, "/v1/models"));
        assert!(settings.trusted_ingress_ui_path_allowed(&Method::GET, "/v1/model/info"));
        assert!(!settings.trusted_ingress_ui_path_allowed(&Method::POST, "/v1/chat/completions"));
        assert!(!settings.trusted_ingress_ui_path_allowed(&Method::GET, "/key/list"));
        assert!(!settings.trusted_ingress_ui_path_allowed(&Method::DELETE, "/ui"));
    }

    #[test]
    fn trusted_ingress_passthrough_can_include_explicit_admin_paths() {
        let mut settings = LiteLlmPassthroughSettings::default_with_updated_at(Timestamp::now());
        settings.enabled = true;
        settings.allowed_paths = vec![
            "/ui".to_owned(),
            "/api/*".to_owned(),
            "/audit".to_owned(),
            "/global/spend/logs".to_owned(),
            "/config_overrides/*".to_owned(),
            "/credentials".to_owned(),
            "/alerting/*".to_owned(),
            "/budget/*".to_owned(),
            "/cache/*".to_owned(),
            "/callbacks/*".to_owned(),
            "/cloudzero/*".to_owned(),
            "/customer/*".to_owned(),
            "/email/*".to_owned(),
            "/files".to_owned(),
            "/files/*".to_owned(),
            "/guardrails/*".to_owned(),
            "/health".to_owned(),
            "/key/info".to_owned(),
            "/key/*".to_owned(),
            "/mcp".to_owned(),
            "/mcp/*".to_owned(),
            "/mcp-rest/*".to_owned(),
            "/model_hub/*".to_owned(),
            "/model_hub_table".to_owned(),
            "/model_hub_table/*".to_owned(),
            "/project/*".to_owned(),
            "/prompts/*".to_owned(),
            "/provider/*".to_owned(),
            "/router/*".to_owned(),
            "/search_tools/*".to_owned(),
            "/spend/*".to_owned(),
            "/utils/*".to_owned(),
            "/v1/*".to_owned(),
            "/v2/*".to_owned(),
            "/v3/*".to_owned(),
        ];
        settings.allowed_methods = vec!["GET".to_owned(), "POST".to_owned()];
        settings.ui_exposure = LiteLlmSensitiveRouteExposure::TrustedIngress;
        settings.admin_api_exposure = LiteLlmSensitiveRouteExposure::ExplicitlyExposed;

        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/ui"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/api/settings"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/audit"));
        assert!(
            settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/global/spend/logs")
        );
        assert!(settings
            .trusted_ingress_passthrough_path_allowed(&Method::GET, "/config_overrides/list"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/credentials"));
        assert!(
            settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/alerting/settings")
        );
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/budget/list"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/cache/settings"));
        assert!(
            settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/callbacks/configs")
        );
        assert!(
            settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/cloudzero/settings")
        );
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/customer/list"));
        assert!(settings
            .trusted_ingress_passthrough_path_allowed(&Method::GET, "/email/event_settings"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/files"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/files/list"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/guardrails/list"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/health"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::POST, "/key/info"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/mcp"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/mcp/servers"));
        assert!(
            settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/mcp-rest/tools/list")
        );
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/model_hub/items"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/model_hub_table"));
        assert!(settings
            .trusted_ingress_passthrough_path_allowed(&Method::GET, "/model_hub_table/list"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/project/list"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/prompts/list"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/provider/list"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/router/settings"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(
            &Method::GET,
            "/search_tools/ui/available_providers"
        ));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/spend/logs/ui"));
        assert!(settings
            .trusted_ingress_passthrough_path_allowed(&Method::GET, "/utils/transform_request"));
        assert!(!settings.trusted_ingress_passthrough_path_allowed(&Method::DELETE, "/key/info"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/v1/models"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/v1/agents"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/v1/memory"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/v1/mcp/server"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/v1/tool/list"));
        assert!(
            settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/v1/workflows/runs")
        );
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/v2/model/info"));
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/v2/team/list"));
        assert!(
            settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/v2/guardrails/list")
        );
        assert!(settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/v3/key/info"));
        assert!(!settings
            .trusted_ingress_passthrough_path_allowed(&Method::POST, "/v1/chat/completions"));

        settings.admin_api_exposure = LiteLlmSensitiveRouteExposure::Disabled;
        assert!(
            !settings.trusted_ingress_passthrough_path_allowed(&Method::GET, "/global/spend/logs")
        );
    }

    #[test]
    fn trusted_ingress_is_rejected_for_admin_api_exposure() {
        let patch = LiteLlmPassthroughSettingsPatchRequest {
            authentication_mode: None,
            blocked_paths: None,
            enabled: None,
            allowed_paths: None,
            allowed_methods: None,
            ui_exposure: Some(LiteLlmSensitiveRouteExposure::TrustedIngress),
            admin_api_exposure: Some(LiteLlmSensitiveRouteExposure::TrustedIngress),
            timeout_ms: None,
            max_request_body_bytes: None,
            max_response_body_bytes: None,
        };

        assert_eq!(
            patch
                .validate()
                .expect_err("admin trusted ingress rejected"),
            GatewayError::InvalidProviderConfigPayload
        );
    }

    #[test]
    fn route_config_rejects_invalid_runtime_limits() {
        let patch = OpenAiRouteConfigPatchRequest {
            mode: Some(OpenAiRouteMode::DirectLiteLlmPassthrough),
            timeout_ms: Some(MAX_LITELLM_ROUTE_TIMEOUT_MS + 1),
            max_request_body_bytes: Some(DEFAULT_LITELLM_ROUTE_REQUEST_BODY_BYTES),
            max_response_body_bytes: Some(DEFAULT_LITELLM_ROUTE_RESPONSE_BODY_BYTES),
        };

        assert_eq!(
            patch.validate().expect_err("timeout rejected"),
            GatewayError::InvalidProviderConfigPayload
        );

        let patch = OpenAiRouteConfigPatchRequest {
            mode: None,
            timeout_ms: Some(DEFAULT_LITELLM_ROUTE_TIMEOUT_MS),
            max_request_body_bytes: Some(MAX_LITELLM_ROUTE_BODY_BYTES + 1),
            max_response_body_bytes: None,
        };

        assert_eq!(
            patch.validate().expect_err("body limit rejected"),
            GatewayError::InvalidProviderConfigPayload
        );
    }

    #[test]
    fn route_identifiers_exposures_and_validation_cover_edge_cases() {
        assert_eq!(openai_route_id(Route::Summary), None);
        assert_eq!(openai_route_from_id("unknown"), None);
        for route in [
            Route::AnthropicMessages,
            Route::AnthropicMessagesCountTokens,
            Route::AnthropicMessageBatches,
            Route::AnthropicMessageBatch,
            Route::AnthropicMessageBatchResults,
            Route::AnthropicMessageBatchCancel,
            Route::AnthropicModels,
        ] {
            let id = anthropic_route_id(route).expect("Anthropic route id");
            assert_eq!(anthropic_route_from_id(id), Some(route));
        }
        assert_eq!(anthropic_route_id(Route::Summary), None);
        assert_eq!(anthropic_route_from_id("unknown"), None);

        for exposure in [
            LiteLlmSensitiveRouteExposure::Disabled,
            LiteLlmSensitiveRouteExposure::OperatorOnly,
            LiteLlmSensitiveRouteExposure::ExplicitlyExposed,
            LiteLlmSensitiveRouteExposure::TrustedIngress,
        ] {
            assert_eq!(
                parse_litellm_exposure(litellm_exposure_str(exposure)).unwrap(),
                exposure
            );
        }
        assert!(parse_litellm_exposure("unknown").is_err());
        assert!(parse_openai_route_mode("unknown").is_err());

        let patch = |allowed_paths, allowed_methods| LiteLlmPassthroughSettingsPatchRequest {
            authentication_mode: None,
            blocked_paths: None,
            enabled: None,
            allowed_paths,
            allowed_methods,
            ui_exposure: None,
            admin_api_exposure: None,
            timeout_ms: None,
            max_request_body_bytes: None,
            max_response_body_bytes: None,
        };
        let invalid_paths = patch(Some(Vec::new()), None);
        assert!(invalid_paths.validate().is_err());
        let invalid_paths = patch(Some(vec!["relative".to_owned()]), None);
        assert!(invalid_paths.validate().is_err());
        let invalid_methods = patch(None, Some(vec!["NOT A METHOD".to_owned()]));
        assert!(invalid_methods.validate().is_err());

        let mut settings = LiteLlmPassthroughSettings::default_with_updated_at(Timestamp::now());
        assert!(!settings.allows(&Method::GET, "/v1/models"));
        settings.enabled = true;
        assert!(!settings.allows(&Method::DELETE, "/v1/models"));
        settings.ui_exposure = LiteLlmSensitiveRouteExposure::TrustedIngress;
        assert!(!settings.trusted_ingress_ui_path_allowed(&Method::GET, "/not-ui"));
    }
    #[test]
    fn passthrough_denies_win_and_reject_ambiguous_paths() {
        let mut settings = LiteLlmPassthroughSettings::default_with_updated_at(Timestamp::now());
        settings.enabled = true;
        settings.allowed_paths = vec!["/*".into()];
        settings.ui_exposure = LiteLlmSensitiveRouteExposure::TrustedIngress;
        settings.admin_api_exposure = LiteLlmSensitiveRouteExposure::ExplicitlyExposed;
        settings.blocked_paths = vec!["/ui".into(), "/ui/*".into(), "/key/delete".into()];
        for path in [
            "/ui",
            "/ui/",
            "/ui/nested",
            "/ui?x=1",
            "/key/delete",
            "/key/delete/",
            "/key/delete?key=123",
            "/%75i",
            "/ui%2fpage",
            "/a/../ui",
            "/./ui",
            "//ui",
            "/ui//page",
            "/ui\\page",
            "/ui;param",
            "/%2575i",
        ] {
            assert!(settings.denies_path(path), "{path}");
            assert!(!settings.allows(&Method::GET, path), "{path}");
            assert!(
                !settings.trusted_ingress_passthrough_path_allowed(&Method::GET, path),
                "{path}"
            );
        }
        for path in [
            "/uinfo",
            "/key/list",
            "/key/delete-other",
            "/login",
            "/models",
            "/key/list?next=/ui",
        ] {
            assert!(!settings.denies_path(path), "{path}");
            assert!(settings.allows(&Method::GET, path), "{path}");
        }
        settings.blocked_paths = vec!["/ui/*".into()];
        assert!(
            !settings.denies_path("/ui"),
            "subtree pattern does not match root"
        );
        assert!(settings.denies_path("/ui/"));
        assert!(!settings.denies_path("/uinfo"));
        settings.blocked_paths.clear();
        settings.authentication_mode = LiteLlmAuthenticationMode::LitellmBearer;
        for exposure in [
            LiteLlmSensitiveRouteExposure::Disabled,
            LiteLlmSensitiveRouteExposure::TrustedIngress,
        ] {
            settings.ui_exposure = exposure;
            assert!(settings.allows(&Method::GET, "/key/list"));
            assert!(!settings.allows(&Method::DELETE, "/key/list"));
        }
        settings.admin_api_exposure = LiteLlmSensitiveRouteExposure::Disabled;
        assert!(!settings.allows(&Method::GET, "/key/list"));
    }

    #[test]
    fn caller_policy_patch_defaults_and_validation() {
        let patch: LiteLlmPassthroughSettingsPatchRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(patch.authentication_mode, None);
        assert_eq!(patch.blocked_paths, None);
        let settings = LiteLlmPassthroughSettings::default_with_updated_at(Timestamp::now());
        assert_eq!(
            settings.authentication_mode,
            LiteLlmAuthenticationMode::Gateway
        );
        assert!(settings.blocked_paths.is_empty());
        for paths in [vec![], vec!["/config", "/config/*"], vec!["/*"]] {
            let patch: LiteLlmPassthroughSettingsPatchRequest =
                serde_json::from_value(serde_json::json!({
                    "authentication_mode":"litellm_bearer", "blocked_paths":paths
                }))
                .unwrap();
            assert!(patch.validate().is_ok());
        }
        for path in [
            "relative",
            "/a/*/b",
            "/ui?x=1",
            "/%75i",
            "/a/../ui",
            "//ui",
            "/ui#fragment",
            "/ui;param",
        ] {
            let patch: LiteLlmPassthroughSettingsPatchRequest =
                serde_json::from_value(serde_json::json!({"blocked_paths":[path]})).unwrap();
            assert!(patch.validate().is_err(), "{path}");
        }
        assert!(
            serde_json::from_value::<LiteLlmPassthroughSettingsPatchRequest>(
                serde_json::json!({"authentication_mode":"anonymous"})
            )
            .is_err()
        );
    }
}
