use crate::route_takeover::{RouteChange, RouteOwner, RuntimeOwner};
use crate::{GatewayError, GatewayResult, Provider};
use async_trait::async_trait;
use gateway_time::Timestamp;
use http::{header::HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderConfigKind {
    #[serde(rename = "litellm")]
    LiteLlm,
    #[serde(rename = "openai-compatible")]
    OpenAiCompatible,
    Anthropic,
    #[serde(rename = "internal-service")]
    InternalService,
    AzureFoundry,
    Vllm,
    Sglang,
    Ollama,
}

impl ProviderConfigKind {
    pub fn default_service_name(self) -> Option<&'static str> {
        match self {
            Self::Vllm => Some("vllm"),
            Self::Sglang => Some("sglang"),
            Self::Ollama => Some("ollama"),
            _ => None,
        }
    }

    pub fn is_native(self) -> bool {
        matches!(self, Self::OpenAiCompatible | Self::Anthropic)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialHeaderMode {
    #[default]
    AuthorizationBearer,
    CustomHeader,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialHeaderValueFormat {
    #[default]
    Raw,
    Bearer,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ProviderConfigCreateRequest {
    pub service_name: Option<String>,
    pub foundry: Option<crate::foundry::FoundryIdentity>,
    pub provider: ProviderConfigKind,
    pub name: String,
    pub base_url: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub credential: Option<String>,
    #[serde(default)]
    pub credential_header_mode: CredentialHeaderMode,
    #[serde(default)]
    pub credential_header_name: Option<String>,
    #[serde(default)]
    pub credential_header_value_format: CredentialHeaderValueFormat,
}

#[derive(Debug, Clone, Deserialize, Default, PartialEq)]
pub struct ProviderConfigPatchRequest {
    pub service_name: Option<String>,
    pub foundry: Option<crate::foundry::FoundryIdentity>,
    pub name: Option<String>,
    pub base_url: Option<String>,
    pub enabled: Option<bool>,
    pub credential: Option<Option<String>>,
    pub credential_header_mode: Option<CredentialHeaderMode>,
    pub credential_header_name: Option<Option<String>>,
    pub credential_header_value_format: Option<CredentialHeaderValueFormat>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProviderConfigResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    pub foundry: Option<crate::foundry::FoundryIdentity>,
    pub id: Uuid,
    pub provider: ProviderConfigKind,
    pub name: String,
    pub base_url: String,
    pub enabled: bool,
    pub credential_configured: bool,
    pub credential_header_mode: CredentialHeaderMode,
    pub credential_header_name: Option<String>,
    pub credential_header_value_format: CredentialHeaderValueFormat,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRuntimeConfig {
    pub id: Uuid,
    pub provider: Provider,
    pub base_url: String,
    pub credential: Option<String>,
    pub credential_header_mode: CredentialHeaderMode,
    pub credential_header_name: Option<String>,
    pub credential_header_value_format: CredentialHeaderValueFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiteLlmCredentialMappingScope {
    Key,
    Project,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct LiteLlmCredentialMappingUpsertRequest {
    pub scope: LiteLlmCredentialMappingScope,
    pub target_id: Uuid,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub credential: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LiteLlmCredentialMappingResponse {
    pub id: Uuid,
    pub scope: LiteLlmCredentialMappingScope,
    pub target_id: Uuid,
    pub target_label: Option<String>,
    pub enabled: bool,
    pub credential_configured: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiteLlmCredentialMappingRuntime {
    pub scope: LiteLlmCredentialMappingScope,
    pub credential: String,
}

#[async_trait]
pub trait AdminProviderConfigStore: Send + Sync {
    async fn list_route_owners(&self) -> GatewayResult<Vec<RouteOwner>> {
        Ok(Vec::new())
    }
    async fn change_route_owner(
        &self,
        _route: crate::Route,
        _change: RouteChange,
        _audit: crate::AuditEventCreate,
    ) -> GatewayResult<Option<RouteOwner>> {
        Err(GatewayError::StoreUnavailable)
    }
    /// Saved configuration for an operator check, including disabled connections.
    async fn foundry_config_for_check(
        &self,
        _id: Uuid,
    ) -> GatewayResult<Option<crate::foundry::FoundryRuntimeConfig>> {
        Ok(None)
    }
    async fn create_provider_config(
        &self,
        request: ProviderConfigCreateRequest,
    ) -> GatewayResult<ProviderConfigResponse>;
    async fn list_provider_configs(&self) -> GatewayResult<Vec<ProviderConfigResponse>>;
    async fn get_provider_config(
        &self,
        provider_id: Uuid,
    ) -> GatewayResult<Option<ProviderConfigResponse>>;
    async fn patch_provider_config(
        &self,
        provider_id: Uuid,
        patch: ProviderConfigPatchRequest,
    ) -> GatewayResult<Option<ProviderConfigResponse>>;
    async fn delete_provider_config(&self, provider_id: Uuid) -> GatewayResult<bool>;
    async fn set_provider_config_enabled(
        &self,
        provider_id: Uuid,
        enabled: bool,
    ) -> GatewayResult<Option<ProviderConfigResponse>>;
    async fn upsert_litellm_credential_mapping(
        &self,
        request: LiteLlmCredentialMappingUpsertRequest,
    ) -> GatewayResult<LiteLlmCredentialMappingResponse>;
    async fn list_litellm_credential_mappings(
        &self,
    ) -> GatewayResult<Vec<LiteLlmCredentialMappingResponse>>;
    async fn delete_litellm_credential_mapping(&self, mapping_id: Uuid) -> GatewayResult<bool>;
    async fn set_litellm_credential_mapping_enabled(
        &self,
        mapping_id: Uuid,
        enabled: bool,
    ) -> GatewayResult<Option<LiteLlmCredentialMappingResponse>>;
}

#[async_trait]
impl<T> AdminProviderConfigStore for std::sync::Arc<T>
where
    T: AdminProviderConfigStore + ?Sized,
{
    async fn list_route_owners(&self) -> GatewayResult<Vec<RouteOwner>> {
        (**self).list_route_owners().await
    }
    async fn change_route_owner(
        &self,
        route: crate::Route,
        change: RouteChange,
        audit: crate::AuditEventCreate,
    ) -> GatewayResult<Option<RouteOwner>> {
        (**self).change_route_owner(route, change, audit).await
    }
    async fn foundry_config_for_check(
        &self,
        id: Uuid,
    ) -> GatewayResult<Option<crate::foundry::FoundryRuntimeConfig>> {
        (**self).foundry_config_for_check(id).await
    }
    async fn create_provider_config(
        &self,
        request: ProviderConfigCreateRequest,
    ) -> GatewayResult<ProviderConfigResponse> {
        (**self).create_provider_config(request).await
    }

    async fn list_provider_configs(&self) -> GatewayResult<Vec<ProviderConfigResponse>> {
        (**self).list_provider_configs().await
    }

    async fn get_provider_config(
        &self,
        provider_id: Uuid,
    ) -> GatewayResult<Option<ProviderConfigResponse>> {
        (**self).get_provider_config(provider_id).await
    }

    async fn patch_provider_config(
        &self,
        provider_id: Uuid,
        patch: ProviderConfigPatchRequest,
    ) -> GatewayResult<Option<ProviderConfigResponse>> {
        (**self).patch_provider_config(provider_id, patch).await
    }

    async fn delete_provider_config(&self, provider_id: Uuid) -> GatewayResult<bool> {
        (**self).delete_provider_config(provider_id).await
    }

    async fn set_provider_config_enabled(
        &self,
        provider_id: Uuid,
        enabled: bool,
    ) -> GatewayResult<Option<ProviderConfigResponse>> {
        (**self)
            .set_provider_config_enabled(provider_id, enabled)
            .await
    }

    async fn upsert_litellm_credential_mapping(
        &self,
        request: LiteLlmCredentialMappingUpsertRequest,
    ) -> GatewayResult<LiteLlmCredentialMappingResponse> {
        (**self).upsert_litellm_credential_mapping(request).await
    }

    async fn list_litellm_credential_mappings(
        &self,
    ) -> GatewayResult<Vec<LiteLlmCredentialMappingResponse>> {
        (**self).list_litellm_credential_mappings().await
    }

    async fn delete_litellm_credential_mapping(&self, mapping_id: Uuid) -> GatewayResult<bool> {
        (**self).delete_litellm_credential_mapping(mapping_id).await
    }

    async fn set_litellm_credential_mapping_enabled(
        &self,
        mapping_id: Uuid,
        enabled: bool,
    ) -> GatewayResult<Option<LiteLlmCredentialMappingResponse>> {
        (**self)
            .set_litellm_credential_mapping_enabled(mapping_id, enabled)
            .await
    }
}

#[async_trait]
pub trait ProviderConfigLookup: Send + Sync {
    async fn route_owner(&self, _route: crate::Route) -> GatewayResult<Option<RuntimeOwner>> {
        Ok(None)
    }
    async fn foundry_config(
        &self,
        _id: Uuid,
    ) -> GatewayResult<Option<crate::foundry::FoundryRuntimeConfig>> {
        Ok(None)
    }
    async fn active_litellm_config(&self) -> GatewayResult<Option<ProviderRuntimeConfig>>;
    async fn active_legacy_litellm_config(&self) -> GatewayResult<Option<ProviderRuntimeConfig>> {
        self.active_litellm_config().await
    }
    async fn active_native_config(
        &self,
        _provider: Provider,
    ) -> GatewayResult<Option<ProviderRuntimeConfig>> {
        Ok(None)
    }
    async fn litellm_credential_mapping_for_context(
        &self,
        key_id: Uuid,
        project_id: Option<Uuid>,
    ) -> GatewayResult<Option<LiteLlmCredentialMappingRuntime>>;
}

#[async_trait]
impl<T> ProviderConfigLookup for std::sync::Arc<T>
where
    T: ProviderConfigLookup + ?Sized,
{
    async fn route_owner(&self, route: crate::Route) -> GatewayResult<Option<RuntimeOwner>> {
        (**self).route_owner(route).await
    }
    async fn foundry_config(
        &self,
        id: Uuid,
    ) -> GatewayResult<Option<crate::foundry::FoundryRuntimeConfig>> {
        (**self).foundry_config(id).await
    }

    async fn active_litellm_config(&self) -> GatewayResult<Option<ProviderRuntimeConfig>> {
        (**self).active_litellm_config().await
    }

    async fn active_legacy_litellm_config(&self) -> GatewayResult<Option<ProviderRuntimeConfig>> {
        (**self).active_legacy_litellm_config().await
    }

    async fn active_native_config(
        &self,
        provider: Provider,
    ) -> GatewayResult<Option<ProviderRuntimeConfig>> {
        (**self).active_native_config(provider).await
    }

    async fn litellm_credential_mapping_for_context(
        &self,
        key_id: Uuid,
        project_id: Option<Uuid>,
    ) -> GatewayResult<Option<LiteLlmCredentialMappingRuntime>> {
        (**self)
            .litellm_credential_mapping_for_context(key_id, project_id)
            .await
    }
}

impl ProviderConfigCreateRequest {
    pub fn service_name(&self) -> Option<&str> {
        self.service_name
            .as_deref()
            .or(self.provider.default_service_name())
    }

    pub fn validate(&self) -> GatewayResult<()> {
        validate_foundry_config(
            self.provider,
            self.foundry.as_ref(),
            &self.base_url,
            self.credential.is_some(),
        )?;
        if self.provider == ProviderConfigKind::AzureFoundry
            && self.credential_header_mode != CredentialHeaderMode::AuthorizationBearer
        {
            return Err(GatewayError::InvalidFoundryConfiguration);
        }
        if let Some(name) = self.service_name() {
            if self.provider.default_service_name().is_none()
                && self.provider != ProviderConfigKind::LiteLlm
            {
                return Err(GatewayError::InvalidProviderConfigPayload);
            }
            crate::validate_service_name(name)?;
            validate_service_provider_url(&self.base_url)?;
        }
        validate_name(&self.name)?;
        validate_base_url(&self.base_url)?;
        validate_optional_secret(self.credential.as_deref())?;
        self.provider.validate_native_connection(
            &self.base_url,
            self.credential.as_deref(),
            self.credential_header_mode,
        )?;
        validate_header_settings(
            self.credential_header_mode,
            self.credential_header_name.as_deref(),
        )?;
        Ok(())
    }
}

impl ProviderConfigPatchRequest {
    pub fn validate(&self) -> GatewayResult<()> {
        if let Some(name) = self.service_name.as_deref() {
            crate::validate_service_name(name)?;
        }
        if let Some(name) = self.name.as_deref() {
            validate_name(name)?;
        }
        if let Some(base_url) = self.base_url.as_deref() {
            validate_base_url(base_url)?;
        }
        if let Some(credential) = &self.credential {
            validate_optional_secret(credential.as_deref())?;
        }
        if let Some(Some(name)) = &self.credential_header_name {
            validate_litellm_credential_header_name(name)?;
        }
        if self.credential_header_mode == Some(CredentialHeaderMode::CustomHeader)
            && self.credential_header_name == Some(None)
        {
            return Err(GatewayError::InvalidProviderConfigPayload);
        }
        Ok(())
    }
}

impl ProviderConfigResponse {
    pub fn validate_header_settings(&self) -> GatewayResult<()> {
        if self.provider == ProviderConfigKind::AzureFoundry
            && self.credential_header_mode != CredentialHeaderMode::AuthorizationBearer
        {
            return Err(GatewayError::InvalidFoundryConfiguration);
        }
        validate_header_settings(
            self.credential_header_mode,
            self.credential_header_name.as_deref(),
        )
    }
}

pub fn provider_config_kind_str(provider: ProviderConfigKind) -> &'static str {
    match provider {
        ProviderConfigKind::LiteLlm => "litellm",
        ProviderConfigKind::OpenAiCompatible => "openai-compatible",
        ProviderConfigKind::Anthropic => "anthropic",
        ProviderConfigKind::InternalService => "internal-service",
        ProviderConfigKind::AzureFoundry => "azure-foundry",
        ProviderConfigKind::Vllm => "vllm",
        ProviderConfigKind::Sglang => "sglang",
        ProviderConfigKind::Ollama => "ollama",
    }
}

pub fn parse_provider_config_kind(value: &str) -> GatewayResult<ProviderConfigKind> {
    match value {
        "litellm" => Ok(ProviderConfigKind::LiteLlm),
        "openai-compatible" => Ok(ProviderConfigKind::OpenAiCompatible),
        "anthropic" => Ok(ProviderConfigKind::Anthropic),
        "internal-service" => Ok(ProviderConfigKind::InternalService),
        "azure-foundry" => Ok(ProviderConfigKind::AzureFoundry),
        "vllm" => Ok(ProviderConfigKind::Vllm),
        "sglang" => Ok(ProviderConfigKind::Sglang),
        "ollama" => Ok(ProviderConfigKind::Ollama),
        _ => Err(GatewayError::InvalidProviderConfigPayload),
    }
}

impl ProviderConfigKind {
    pub fn validate_native_connection(
        self,
        base_url: &str,
        credential: Option<&str>,
        mode: CredentialHeaderMode,
    ) -> GatewayResult<()> {
        if !self.is_native() {
            return Ok(());
        }
        let url = url::Url::parse(base_url.trim())
            .map_err(|_| GatewayError::InvalidProviderConfigPayload)?;
        if mode != CredentialHeaderMode::AuthorizationBearer
            || !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !credential
                .is_some_and(|key| !key.trim().is_empty() && HeaderValue::try_from(key).is_ok())
        {
            return Err(GatewayError::InvalidProviderConfigPayload);
        }
        Ok(())
    }
}

fn validate_name(name: &str) -> GatewayResult<()> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 120 {
        return Err(GatewayError::InvalidProviderConfigPayload);
    }
    Ok(())
}

pub fn validate_service_provider_url(base_url: &str) -> GatewayResult<()> {
    validate_base_url(base_url)?;
    let url = url::Url::parse(base_url).map_err(|_| GatewayError::InvalidProviderConfigPayload)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(GatewayError::InvalidProviderConfigPayload);
    }
    Ok(())
}

fn validate_base_url(base_url: &str) -> GatewayResult<()> {
    let url = url::Url::parse(base_url).map_err(|_| GatewayError::InvalidProviderConfigPayload)?;
    match url.scheme() {
        "http" | "https" if url.host_str().is_some() => Ok(()),
        _ => Err(GatewayError::InvalidProviderConfigPayload),
    }
}

fn validate_optional_secret(secret: Option<&str>) -> GatewayResult<()> {
    match secret {
        Some(value) if value.trim().is_empty() || HeaderValue::try_from(value).is_err() => {
            Err(GatewayError::InvalidProviderConfigPayload)
        }
        _ => Ok(()),
    }
}

pub fn credential_header_mode_str(mode: CredentialHeaderMode) -> &'static str {
    match mode {
        CredentialHeaderMode::AuthorizationBearer => "authorization_bearer",
        CredentialHeaderMode::CustomHeader => "custom_header",
    }
}

pub fn parse_credential_header_mode(value: &str) -> GatewayResult<CredentialHeaderMode> {
    match value {
        "authorization_bearer" => Ok(CredentialHeaderMode::AuthorizationBearer),
        "custom_header" => Ok(CredentialHeaderMode::CustomHeader),
        _ => Err(GatewayError::InvalidProviderConfigPayload),
    }
}

pub fn credential_header_value_format_str(format: CredentialHeaderValueFormat) -> &'static str {
    match format {
        CredentialHeaderValueFormat::Raw => "raw",
        CredentialHeaderValueFormat::Bearer => "bearer",
    }
}

pub fn parse_credential_header_value_format(
    value: &str,
) -> GatewayResult<CredentialHeaderValueFormat> {
    match value {
        "raw" => Ok(CredentialHeaderValueFormat::Raw),
        "bearer" => Ok(CredentialHeaderValueFormat::Bearer),
        _ => Err(GatewayError::InvalidProviderConfigPayload),
    }
}

pub fn credential_mapping_scope_str(scope: LiteLlmCredentialMappingScope) -> &'static str {
    match scope {
        LiteLlmCredentialMappingScope::Key => "key",
        LiteLlmCredentialMappingScope::Project => "project",
    }
}

pub fn parse_credential_mapping_scope(value: &str) -> GatewayResult<LiteLlmCredentialMappingScope> {
    match value {
        "key" => Ok(LiteLlmCredentialMappingScope::Key),
        "project" => Ok(LiteLlmCredentialMappingScope::Project),
        _ => Err(GatewayError::InvalidProviderConfigPayload),
    }
}

pub fn validate_litellm_credential_header_name(header: &str) -> GatewayResult<()> {
    let header = header.trim();
    if header.is_empty() || HeaderName::from_bytes(header.as_bytes()).is_err() {
        return Err(GatewayError::InvalidProviderConfigPayload);
    }
    let normalized = header.to_ascii_lowercase();
    let blocked = [
        "host",
        "content-length",
        "authorization",
        "proxy-authorization",
        "x-relayna-key",
        "x-aih-api-key",
        "x-api-key",
        "x-relayna-worker-token",
        "x-apigee-entra-identity",
        "x-apigee-entra-signature",
    ];
    if blocked.contains(&normalized.as_str()) || normalized.starts_with("x-relayna-") {
        return Err(GatewayError::InvalidProviderConfigPayload);
    }
    Ok(())
}

fn validate_header_settings(mode: CredentialHeaderMode, header: Option<&str>) -> GatewayResult<()> {
    match mode {
        CredentialHeaderMode::AuthorizationBearer => Ok(()),
        CredentialHeaderMode::CustomHeader => {
            let header = header.ok_or(GatewayError::InvalidProviderConfigPayload)?;
            validate_litellm_credential_header_name(header)
        }
    }
}

fn default_enabled() -> bool {
    true
}

pub fn validate_foundry_config(
    kind: ProviderConfigKind,
    foundry: Option<&crate::foundry::FoundryIdentity>,
    endpoint: &str,
    secret_present: bool,
) -> GatewayResult<()> {
    match (kind, foundry) {
        (ProviderConfigKind::AzureFoundry, Some(identity)) => {
            identity.validate(endpoint, secret_present)
        }
        (ProviderConfigKind::AzureFoundry, None) | (_, Some(_)) => {
            Err(GatewayError::InvalidFoundryConfiguration)
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_provider_connections_require_an_origin_and_api_key() {
        for provider in [
            ProviderConfigKind::OpenAiCompatible,
            ProviderConfigKind::Anthropic,
        ] {
            let stored_kind = provider_config_kind_str(provider);
            assert_eq!(parse_provider_config_kind(stored_kind).unwrap(), provider);
            let wire_kind = serde_json::json!(stored_kind);
            assert_eq!(serde_json::to_value(provider).unwrap(), wire_kind);
            assert_eq!(
                serde_json::from_value::<ProviderConfigKind>(wire_kind).unwrap(),
                provider
            );
            let mode = CredentialHeaderMode::AuthorizationBearer;
            assert!(provider
                .validate_native_connection("https://example.test", Some("fixture-key"), mode)
                .is_ok());
            assert!(provider
                .validate_native_connection("https://example.test/v1", Some("fixture-key"), mode)
                .is_err());
            assert!(provider
                .validate_native_connection("https://example.test", None, mode)
                .is_err());
            assert!(provider
                .validate_native_connection("https://example.test", Some("invalid\nvalue"), mode)
                .is_err());
            assert!(provider
                .validate_native_connection(
                    "https://example.test",
                    Some("fixture-key"),
                    CredentialHeaderMode::CustomHeader
                )
                .is_err());
        }
    }

    #[test]
    fn foundry_provider_rejects_mixed_identity_and_custom_authentication() {
        let identity = crate::foundry::FoundryIdentity {
            method: crate::foundry::FoundryIdentityMethod::ManagedIdentity,
            tenant_id: None,
            client_id: None,
        };
        assert!(validate_foundry_config(
            ProviderConfigKind::LiteLlm,
            Some(&identity),
            "https://a.example",
            false
        )
        .is_err());
        let mut request: ProviderConfigCreateRequest = serde_json::from_value(serde_json::json!({
            "provider":"azure-foundry", "name":"test", "base_url":"https://a.services.ai.azure.com/api/projects/demo"
        })).unwrap();
        assert!(
            request.validate().is_err(),
            "Foundry needs explicit identity"
        );
        request.foundry = Some(identity);
        request.validate().unwrap();
        request.credential_header_mode = CredentialHeaderMode::CustomHeader;
        assert!(
            request.validate().is_err(),
            "Azure token must use Authorization"
        );
        let response = ProviderConfigResponse {
            service_name: None,
            id: Uuid::nil(),
            provider: request.provider,
            foundry: request.foundry,
            name: request.name,
            base_url: request.base_url,
            enabled: true,
            credential_configured: false,
            credential_header_mode: request.credential_header_mode,
            credential_header_name: Some("x-custom".into()),
            credential_header_value_format: CredentialHeaderValueFormat::Raw,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        };
        assert!(response.validate_header_settings().is_err());
    }

    #[test]
    fn validates_litellm_custom_header_names() {
        validate_litellm_credential_header_name("x-litellm-api-key").expect("valid");
        for header in ["authorization", "Authorization", "AUTHORIZATION"] {
            assert_eq!(
                validate_litellm_credential_header_name(header).unwrap_err(),
                GatewayError::InvalidProviderConfigPayload
            );
        }
        assert_eq!(
            validate_litellm_credential_header_name("x-relayna-key").unwrap_err(),
            GatewayError::InvalidProviderConfigPayload
        );
        assert_eq!(
            validate_litellm_credential_header_name("not a header").unwrap_err(),
            GatewayError::InvalidProviderConfigPayload
        );
    }

    #[test]
    fn parses_credential_header_value_format() {
        assert_eq!(
            parse_credential_header_value_format("raw").expect("raw"),
            CredentialHeaderValueFormat::Raw
        );
        assert_eq!(
            parse_credential_header_value_format("bearer").expect("bearer"),
            CredentialHeaderValueFormat::Bearer
        );
        assert_eq!(
            parse_credential_header_value_format("basic").unwrap_err(),
            GatewayError::InvalidProviderConfigPayload
        );
    }

    #[test]
    fn provider_kinds_scopes_and_payload_validation_cover_all_edges() {
        for kind in [
            ProviderConfigKind::LiteLlm,
            ProviderConfigKind::InternalService,
        ] {
            assert_eq!(
                parse_provider_config_kind(provider_config_kind_str(kind)).unwrap(),
                kind
            );
        }
        assert!(parse_provider_config_kind("unknown").is_err());
        for scope in [
            LiteLlmCredentialMappingScope::Key,
            LiteLlmCredentialMappingScope::Project,
        ] {
            assert_eq!(
                parse_credential_mapping_scope(credential_mapping_scope_str(scope)).unwrap(),
                scope
            );
        }
        assert!(parse_credential_mapping_scope("unknown").is_err());
        assert!(parse_credential_header_mode("unknown").is_err());

        let valid: ProviderConfigCreateRequest = serde_json::from_value(serde_json::json!({
            "provider": "litellm",
            "name": "coverage-provider",
            "base_url": "https://provider.example",
            "credential": "secret",
            "credential_header_mode": "custom_header",
            "credential_header_name": "x-provider-key"
        }))
        .expect("provider request");
        valid.validate().expect("valid provider request");

        for invalid in [
            serde_json::json!({"provider":"litellm","name":"","base_url":"https://provider.example"}),
            serde_json::json!({"provider":"litellm","name":"provider","base_url":"ftp://provider.example"}),
            serde_json::json!({"provider":"litellm","name":"provider","base_url":"https://provider.example","credential":" "}),
            serde_json::json!({"provider":"litellm","name":"provider","base_url":"https://provider.example","credential_header_mode":"custom_header"}),
        ] {
            let request: ProviderConfigCreateRequest =
                serde_json::from_value(invalid).expect("deserialize invalid provider request");
            assert!(request.validate().is_err());
        }

        let patch = ProviderConfigPatchRequest {
            credential: Some(Some(" ".to_owned())),
            ..ProviderConfigPatchRequest::default()
        };
        assert!(patch.validate().is_err());
        let patch = ProviderConfigPatchRequest {
            credential_header_mode: Some(CredentialHeaderMode::CustomHeader),
            credential_header_name: Some(None),
            ..ProviderConfigPatchRequest::default()
        };
        assert!(patch.validate().is_err());
    }
}
