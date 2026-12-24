use http::StatusCode;
use serde::Serialize;
use thiserror::Error;

pub type GatewayResult<T> = Result<T, GatewayError>;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum GatewayError {
    #[error("authentication capacity exhausted")]
    AuthenticationOverloaded,
    #[error("source request rate exceeded")]
    SourceRateLimitExceeded,
    #[error("authentication profile selection denied")]
    AuthenticationProfileDenied,
    #[error("authentication profile configuration changed")]
    AuthenticationProfileConflict,
    #[error("missing authorization header")]
    MissingAuthorization,
    #[error("malformed authorization header")]
    MalformedAuthorization,
    #[error("virtual key metadata is invalid")]
    InvalidKeyPayload,
    #[error("invalid virtual key")]
    InvalidVirtualKey,
    #[error("virtual key is disabled")]
    DisabledVirtualKey,
    #[error("virtual key is revoked")]
    RevokedVirtualKey,
    #[error("virtual key has expired")]
    ExpiredVirtualKey,
    #[error("missing Entra authorization")]
    MissingEntraAuthorization,
    #[error("malformed Entra authorization")]
    MalformedEntraAuthorization,
    #[error("invalid Entra token")]
    InvalidEntraToken,
    #[error("Entra token has expired")]
    ExpiredEntraToken,
    #[error("Entra token audience is invalid")]
    InvalidEntraAudience,
    #[error("Entra token issuer is invalid")]
    InvalidEntraIssuer,
    #[error("Entra token lacks required authorization")]
    InsufficientEntraAuthorization,
    #[error("Apigee identity proof is untrusted")]
    UntrustedApigeeIdentity,
    #[error("invalid operator token")]
    InvalidOperatorToken,
    #[error("operator token is disabled")]
    DisabledOperatorToken,
    #[error("operator token lacks required scope")]
    InsufficientOperatorScope,
    #[error("portal session is invalid or expired")]
    InvalidPortalSession,
    #[error("portal member is awaiting approval")]
    PendingPortalMember,
    #[error("portal member is blocked")]
    BlockedPortalMember,
    #[error("portal member lacks required access")]
    InsufficientPortalAccess,
    #[error("portal access payload is invalid")]
    InvalidAccessPayload,
    #[error("invalid management request")]
    InvalidManagementRequest,
    #[error("management conflict")]
    ManagementConflict,
    #[error("OIDC login transaction is invalid or expired")]
    InvalidOidcTransaction,
    #[error("OIDC provider is unavailable")]
    OidcUnavailable,
    #[error("CSRF validation failed")]
    InvalidCsrfToken,
    #[error("unsupported route")]
    UnsupportedRoute,
    #[error("route is disabled")]
    DisabledRoute,
    #[error("request body too large")]
    RequestBodyTooLarge,
    #[error("response body too large")]
    ResponseBodyTooLarge,
    #[error("gateway body processing capacity is exhausted")]
    GatewayOverloaded,
    #[error("upstream timed out")]
    UpstreamTimeout,
    #[error("upstream connection failed")]
    UpstreamConnection,
    #[error("LiteLLM caller-key mode conflicts with mandatory Gateway authentication")]
    LiteLlmAuthenticationConflict,
    #[error("request denied by policy")]
    PolicyDenied,
    #[error("request rate limit exceeded")]
    RateLimitExceeded { retry_after_seconds: Option<u64> },
    #[error("token rate limit exceeded")]
    TokenRateLimitExceeded { retry_after_seconds: Option<u64> },
    #[error("budget exceeded")]
    BudgetExceeded,
    #[error("request blocked by guardrail")]
    GuardrailBlocked,
    #[error("guardrail is not allowed by policy")]
    GuardrailForbidden,
    #[error("guardrail is unavailable")]
    GuardrailUnavailable,
    #[error("guardrail request is invalid")]
    InvalidGuardrailRequest,
    #[error("project already exists")]
    DuplicateProject,
    #[error("project was not found")]
    MissingProject,
    #[error("project is still referenced")]
    ProjectInUse,
    #[error("project payload is invalid")]
    InvalidProjectPayload,
    #[error("provider configuration already exists")]
    DuplicateProviderConfig,
    #[error("provider configuration was not found")]
    MissingProviderConfig,
    #[error("route owner changed")]
    RouteOwnerConflict,
    #[error("provider configuration is in use")]
    ProviderConfigInUse,
    #[error("provider configuration payload is invalid")]
    InvalidProviderConfigPayload,
    #[error("invalid Foundry configuration")]
    InvalidFoundryConfiguration,
    #[error("invalid Foundry request")]
    InvalidFoundryRequest,
    #[error("Foundry credential unavailable")]
    FoundryCredentialUnavailable,
    #[error("service registration already exists")]
    DuplicateService,
    #[error("provider managed service")]
    ProviderManagedService,
    #[error("service registration was not found")]
    MissingService,
    #[error("service registration is disabled")]
    DisabledService,
    #[error("service registration is incomplete")]
    IncompleteService,
    #[error("service registration payload is invalid")]
    InvalidServicePayload,
    #[error("key project conflicts with service authentication profile assignments")]
    KeyProfileProjectConflict,
    #[error("service upstream configuration is invalid")]
    InvalidServiceUpstream,
    #[error("service OpenAPI document is unavailable")]
    ServiceOpenApiUnavailable,
    #[error("service OpenAPI document is invalid")]
    InvalidServiceOpenApi,
    #[error("service OpenAPI document changed after preview")]
    ServiceOpenApiChanged,
    #[error("task submission is invalid")]
    InvalidTaskSubmission,
    #[error("task interaction is invalid")]
    InvalidTaskInteraction,
    #[error("task result is not ready")]
    TaskResultPending,
    #[error("task output was not found")]
    MissingTaskOutput,
    #[error("usage query is invalid")]
    InvalidUsageQuery,
    #[error("invalid customer ID")]
    InvalidCustomerId,
    #[error("debug bundle was not found")]
    MissingDebugBundle,
    #[error("request was not found")]
    MissingUsageEvent,
    #[error("studio catalog is unavailable")]
    StudioUnavailable,
    #[error("studio connection payload is invalid")]
    InvalidStudioConnectionPayload,
    #[error("gateway control state is unavailable")]
    ControlStateUnavailable,
    #[error("store unavailable")]
    StoreUnavailable,
    #[error("gateway configuration is invalid")]
    InvalidConfiguration,
}

#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
pub struct ErrorBody {
    pub error: ErrorEnvelope,
}

#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
pub struct ErrorEnvelope {
    pub code: &'static str,
    pub message: &'static str,
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

impl GatewayError {
    pub fn status_code(&self) -> StatusCode {
        match self {
            Self::MissingAuthorization | Self::MalformedAuthorization => StatusCode::UNAUTHORIZED,
            Self::AuthenticationProfileDenied => StatusCode::FORBIDDEN,
            Self::AuthenticationProfileConflict => StatusCode::CONFLICT,
            Self::InvalidVirtualKey
            | Self::DisabledVirtualKey
            | Self::RevokedVirtualKey
            | Self::ExpiredVirtualKey => StatusCode::UNAUTHORIZED,
            Self::MissingEntraAuthorization
            | Self::MalformedEntraAuthorization
            | Self::InvalidEntraToken
            | Self::ExpiredEntraToken
            | Self::InvalidEntraAudience
            | Self::InvalidEntraIssuer
            | Self::UntrustedApigeeIdentity => StatusCode::UNAUTHORIZED,
            Self::InsufficientEntraAuthorization => StatusCode::FORBIDDEN,
            Self::InvalidOperatorToken | Self::DisabledOperatorToken => StatusCode::UNAUTHORIZED,
            Self::InsufficientOperatorScope => StatusCode::FORBIDDEN,
            Self::InvalidPortalSession | Self::InvalidOidcTransaction => StatusCode::UNAUTHORIZED,
            Self::PendingPortalMember
            | Self::BlockedPortalMember
            | Self::InsufficientPortalAccess
            | Self::InvalidCsrfToken => StatusCode::FORBIDDEN,
            Self::InvalidAccessPayload | Self::InvalidManagementRequest => StatusCode::BAD_REQUEST,
            Self::ManagementConflict => StatusCode::CONFLICT,
            Self::OidcUnavailable => StatusCode::BAD_GATEWAY,
            Self::UnsupportedRoute | Self::MissingTaskOutput => StatusCode::NOT_FOUND,
            Self::InvalidTaskSubmission => StatusCode::BAD_REQUEST,
            Self::InvalidTaskInteraction => StatusCode::UNPROCESSABLE_ENTITY,
            Self::TaskResultPending => StatusCode::CONFLICT,
            Self::DisabledRoute => StatusCode::FORBIDDEN,
            Self::RequestBodyTooLarge | Self::ResponseBodyTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::GatewayOverloaded | Self::AuthenticationOverloaded => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            Self::SourceRateLimitExceeded => StatusCode::TOO_MANY_REQUESTS,
            Self::LiteLlmAuthenticationConflict => StatusCode::SERVICE_UNAVAILABLE,
            Self::PolicyDenied => StatusCode::FORBIDDEN,
            Self::RateLimitExceeded { .. } | Self::TokenRateLimitExceeded { .. } => {
                StatusCode::TOO_MANY_REQUESTS
            }
            Self::BudgetExceeded => StatusCode::PAYMENT_REQUIRED,
            Self::GuardrailBlocked | Self::GuardrailForbidden => StatusCode::FORBIDDEN,
            Self::GuardrailUnavailable => StatusCode::BAD_GATEWAY,
            Self::InvalidGuardrailRequest | Self::InvalidKeyPayload => StatusCode::BAD_REQUEST,
            Self::DuplicateProject
            | Self::DuplicateProviderConfig
            | Self::DuplicateService
            | Self::ProviderManagedService => StatusCode::CONFLICT,
            Self::RouteOwnerConflict | Self::ProjectInUse | Self::ProviderConfigInUse => {
                StatusCode::CONFLICT
            }
            Self::MissingProject | Self::MissingProviderConfig => StatusCode::NOT_FOUND,
            Self::FoundryCredentialUnavailable => StatusCode::BAD_GATEWAY,
            Self::InvalidFoundryConfiguration | Self::InvalidFoundryRequest => {
                StatusCode::BAD_REQUEST
            }
            Self::InvalidProjectPayload | Self::InvalidProviderConfigPayload => {
                StatusCode::BAD_REQUEST
            }
            Self::MissingService | Self::MissingDebugBundle | Self::MissingUsageEvent => {
                StatusCode::NOT_FOUND
            }
            Self::DisabledService => StatusCode::FORBIDDEN,
            Self::IncompleteService => StatusCode::CONFLICT,
            Self::InvalidServicePayload
            | Self::InvalidServiceUpstream
            | Self::InvalidServiceOpenApi
            | Self::InvalidUsageQuery
            | Self::InvalidCustomerId
            | Self::InvalidStudioConnectionPayload => StatusCode::BAD_REQUEST,
            Self::ServiceOpenApiChanged | Self::KeyProfileProjectConflict => StatusCode::CONFLICT,
            Self::StudioUnavailable => StatusCode::BAD_GATEWAY,
            Self::ServiceOpenApiUnavailable => StatusCode::BAD_GATEWAY,
            Self::UpstreamTimeout => StatusCode::GATEWAY_TIMEOUT,
            Self::UpstreamConnection | Self::StoreUnavailable => StatusCode::BAD_GATEWAY,
            Self::ControlStateUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::InvalidConfiguration => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::AuthenticationOverloaded => "authentication_overloaded",
            Self::SourceRateLimitExceeded => "source_rate_limit_exceeded",
            Self::MissingAuthorization => "missing_authorization",
            Self::AuthenticationProfileDenied => "authentication_profile_denied",
            Self::AuthenticationProfileConflict => "authentication_profile_conflict",
            Self::MalformedAuthorization => "malformed_authorization",
            Self::InvalidKeyPayload => "invalid_key_payload",
            Self::InvalidVirtualKey => "invalid_virtual_key",
            Self::DisabledVirtualKey => "disabled_virtual_key",
            Self::RevokedVirtualKey => "revoked_virtual_key",
            Self::ExpiredVirtualKey => "expired_virtual_key",
            Self::MissingEntraAuthorization => "missing_entra_authorization",
            Self::MalformedEntraAuthorization => "malformed_entra_authorization",
            Self::InvalidEntraToken => "invalid_entra_token",
            Self::ExpiredEntraToken => "expired_entra_token",
            Self::InvalidEntraAudience => "invalid_entra_audience",
            Self::InvalidEntraIssuer => "invalid_entra_issuer",
            Self::InsufficientEntraAuthorization => "insufficient_entra_authorization",
            Self::UntrustedApigeeIdentity => "untrusted_apigee_identity",
            Self::InvalidOperatorToken => "invalid_operator_token",
            Self::DisabledOperatorToken => "disabled_operator_token",
            Self::InsufficientOperatorScope => "insufficient_operator_scope",
            Self::InvalidPortalSession => "invalid_portal_session",
            Self::PendingPortalMember => "pending_portal_member",
            Self::BlockedPortalMember => "blocked_portal_member",
            Self::InsufficientPortalAccess => "insufficient_portal_access",
            Self::InvalidAccessPayload => "invalid_access_payload",
            Self::InvalidManagementRequest => "invalid_management_request",
            Self::ManagementConflict => "management_conflict",
            Self::InvalidOidcTransaction => "invalid_oidc_transaction",
            Self::OidcUnavailable => "oidc_unavailable",
            Self::InvalidCsrfToken => "invalid_csrf_token",
            Self::UnsupportedRoute => "unsupported_route",
            Self::DisabledRoute => "disabled_route",
            Self::RequestBodyTooLarge => "request_body_too_large",
            Self::ResponseBodyTooLarge => "response_body_too_large",
            Self::GatewayOverloaded => "gateway_overloaded",
            Self::UpstreamTimeout => "upstream_timeout",
            Self::UpstreamConnection => "upstream_connection",
            Self::LiteLlmAuthenticationConflict => "litellm_authentication_conflict",
            Self::PolicyDenied => "policy_denied",
            Self::RateLimitExceeded { .. } => "rate_limit_exceeded",
            Self::TokenRateLimitExceeded { .. } => "token_rate_limit_exceeded",
            Self::BudgetExceeded => "budget_exceeded",
            Self::GuardrailBlocked => "guardrail_blocked",
            Self::GuardrailForbidden => "guardrail_forbidden",
            Self::GuardrailUnavailable => "guardrail_unavailable",
            Self::InvalidGuardrailRequest => "invalid_guardrail_request",
            Self::DuplicateProject => "duplicate_project",
            Self::MissingProject => "missing_project",
            Self::ProjectInUse => "project_in_use",
            Self::InvalidProjectPayload => "invalid_project_payload",
            Self::DuplicateProviderConfig => "duplicate_provider_config",
            Self::RouteOwnerConflict => "route_owner_conflict",
            Self::ProviderConfigInUse => "provider_config_in_use",
            Self::MissingProviderConfig => "missing_provider_config",
            Self::InvalidFoundryConfiguration => "invalid_foundry_configuration",
            Self::InvalidFoundryRequest => "invalid_foundry_request",
            Self::FoundryCredentialUnavailable => "foundry_credential_unavailable",
            Self::InvalidProviderConfigPayload => "invalid_provider_config_payload",
            Self::DuplicateService => "duplicate_service",
            Self::ProviderManagedService => "provider_managed_service",
            Self::MissingService => "missing_service",
            Self::DisabledService => "disabled_service",
            Self::IncompleteService => "incomplete_service",
            Self::KeyProfileProjectConflict => "key_profile_project_conflict",
            Self::InvalidServicePayload => "invalid_service_payload",
            Self::InvalidServiceUpstream => "invalid_service_upstream",
            Self::ServiceOpenApiUnavailable => "service_openapi_unavailable",
            Self::InvalidServiceOpenApi => "invalid_service_openapi",
            Self::ServiceOpenApiChanged => "service_openapi_changed",
            Self::InvalidUsageQuery => "invalid_usage_query",
            Self::InvalidCustomerId => "invalid_customer_id",
            Self::InvalidTaskSubmission => "invalid_task_submission",
            Self::InvalidTaskInteraction => "invalid_task_interaction",
            Self::TaskResultPending => "task_result_pending",
            Self::MissingTaskOutput => "task_output_not_found",
            Self::MissingDebugBundle => "debug_bundle_not_found",
            Self::MissingUsageEvent => "request_not_found",
            Self::StudioUnavailable => "studio_unavailable",
            Self::InvalidStudioConnectionPayload => "invalid_studio_connection_payload",
            Self::ControlStateUnavailable => "control_state_unavailable",
            Self::StoreUnavailable => "store_unavailable",
            Self::InvalidConfiguration => "invalid_configuration",
        }
    }

    pub fn public_message(&self) -> &'static str {
        match self {
            Self::AuthenticationOverloaded => "Gateway authentication capacity is temporarily exhausted.",
            Self::SourceRateLimitExceeded => "Source request rate limit exceeded.",
            Self::MissingAuthorization => "Authorization header is required.",
            Self::AuthenticationProfileDenied => "Authentication profile selection denied.",
            Self::AuthenticationProfileConflict => "Authentication configuration changed. Reload before saving.",
            Self::MalformedAuthorization => "Authorization header must be a Bearer Relayna key.",
            Self::InvalidKeyPayload => "Key name must be at most 120 characters without control characters.",
            Self::InvalidVirtualKey => "Virtual key is invalid.",
            Self::DisabledVirtualKey => "Virtual key is disabled.",
            Self::RevokedVirtualKey => "Virtual key is revoked.",
            Self::ExpiredVirtualKey => "Virtual key has expired.",
            Self::MissingEntraAuthorization => "Entra authorization is required.",
            Self::MalformedEntraAuthorization => "Entra authorization must be a Bearer token.",
            Self::InvalidEntraToken => "Entra token is invalid.",
            Self::ExpiredEntraToken => "Entra token has expired.",
            Self::InvalidEntraAudience => "Entra token audience is invalid.",
            Self::InvalidEntraIssuer => "Entra token issuer is invalid.",
            Self::InsufficientEntraAuthorization => {
                "Entra token lacks the required gateway authorization."
            }
            Self::UntrustedApigeeIdentity => "Apigee identity proof is untrusted.",
            Self::InvalidOperatorToken => "Operator token is invalid.",
            Self::DisabledOperatorToken => "Operator token is disabled.",
            Self::InsufficientOperatorScope => "Operator token lacks the required scope.",
            Self::InvalidPortalSession => "Portal session is invalid or expired.",
            Self::PendingPortalMember => "Portal access is awaiting administrator approval.",
            Self::BlockedPortalMember => "Portal access is blocked.",
            Self::InsufficientPortalAccess => "Portal member lacks access to this resource.",
            Self::InvalidAccessPayload => "Portal access payload is invalid.",
            Self::InvalidManagementRequest => "Invalid management grant or key limits.",
            Self::ManagementConflict => "Management grant or key state conflicts with this operation.",
            Self::InvalidOidcTransaction => "OIDC login transaction is invalid or expired.",
            Self::OidcUnavailable => "OIDC provider is unavailable.",
            Self::InvalidCsrfToken => "CSRF validation failed.",
            Self::UnsupportedRoute => "Route is not supported by this gateway.",
            Self::DisabledRoute => "Route is disabled by gateway policy.",
            Self::RequestBodyTooLarge => "Request body exceeds the route limit.",
            Self::ResponseBodyTooLarge => "Response body exceeds the policy limit.",
            Self::GatewayOverloaded => {
                "Gateway body processing capacity is temporarily exhausted."
            }
            Self::LiteLlmAuthenticationConflict => "LiteLLM caller-key mode conflicts with mandatory Gateway authentication. Review route profiles and inherited identity settings.",
            Self::PolicyDenied => "Request is denied by key policy.",
            Self::RateLimitExceeded { .. } => "Rate limit exceeded.",
            Self::TokenRateLimitExceeded { .. } => "Token rate limit exceeded.",
            Self::BudgetExceeded => "Budget limit exceeded.",
            Self::GuardrailBlocked => "Request was blocked by a gateway guardrail.",
            Self::GuardrailForbidden => "Guardrail is not allowed by policy.",
            Self::GuardrailUnavailable => "Gateway guardrail is unavailable.",
            Self::InvalidGuardrailRequest => "Guardrail request is invalid.",
            Self::DuplicateProject => "Project already exists.",
            Self::MissingProject => "Project was not found.",
            Self::ProjectInUse => "Project is still referenced.",
            Self::InvalidProjectPayload => "Project payload is invalid.",
            Self::DuplicateProviderConfig => "Provider configuration already exists.",
            Self::RouteOwnerConflict => "Route ownership changed. Refresh Routes before trying again.",
            Self::ProviderConfigInUse => "Restore or reassign any owned routes and remove Foundry service references before deleting or moving this provider.",
            Self::MissingProviderConfig => "Provider configuration was not found.",
            Self::InvalidFoundryConfiguration => "Check the Foundry project endpoint, Azure identity and provider connection. Registered agents need a valid agent name and optional version.",
            Self::InvalidFoundryRequest => "Use POST /responses with inline text or POST /systemone with a deployment model, state, questions and optional base64 image assets, according to the service mode.",
            Self::FoundryCredentialUnavailable => "The gateway could not obtain an Azure token. Ask an administrator to check the Foundry identity credentials and Azure connectivity.",
            Self::InvalidProviderConfigPayload => "Provider configuration payload is invalid.",
            Self::DuplicateService => "Service registration already exists.",
            Self::ProviderManagedService => "Manage this service from its provider connection.",
            Self::MissingService => "Service registration was not found.",
            Self::DisabledService => "Service registration is disabled.",
            Self::IncompleteService => "Service registration is incomplete.",
            Self::KeyProfileProjectConflict => "This key is assigned to authentication profiles in its current project. Remove those service profile assignments before changing the key project, then assign it to profiles in the new project.",
            Self::InvalidServicePayload => "Service registration payload is invalid.",
            Self::InvalidServiceUpstream => "Service upstream configuration is invalid.",
            Self::ServiceOpenApiUnavailable => "Service OpenAPI document is unavailable.",
            Self::InvalidServiceOpenApi => "Service OpenAPI document is invalid.",
            Self::ServiceOpenApiChanged => {
                "Service OpenAPI document changed after preview; preview it again."
            }
            Self::InvalidTaskSubmission => "Supply a JSON task with an ID qualified by the selected service.",
            Self::InvalidTaskInteraction => "Supply a JSON interaction with a valid interaction_id, action and input object.",
            Self::TaskResultPending => "The task has not reached a terminal state.",
            Self::MissingTaskOutput => "The task output was not found.",
            Self::InvalidUsageQuery => "Usage query is invalid.",
            Self::InvalidCustomerId => "Send one x-customer-id header with an opaque ID of 1 to 128 characters. Start with an ASCII letter or digit and use only letters, digits, periods, underscores, colons, or hyphens. Credential prefixes are reserved.",
            Self::MissingDebugBundle => {
                "No debug bundle was captured for this request. Try a proxy request that records debug traces."
            }
            Self::MissingUsageEvent => "No request exists for the supplied request ID.",
            Self::StudioUnavailable => "Relayna Studio catalog is unavailable.",
            Self::InvalidStudioConnectionPayload => "Studio connection payload is invalid.",
            Self::UpstreamTimeout => "Upstream provider timed out.",
            Self::UpstreamConnection => "Upstream provider is unavailable.",
            Self::ControlStateUnavailable => "Gateway control state is unavailable.",
            Self::StoreUnavailable => "Gateway store is unavailable.",
            Self::InvalidConfiguration => "Gateway configuration is invalid.",
        }
    }

    pub fn body(&self, request_id: impl Into<String>) -> ErrorBody {
        ErrorBody {
            error: ErrorEnvelope {
                code: self.code(),
                message: self.public_message(),
                request_id: request_id.into(),
                retry_after_seconds: match self {
                    Self::RateLimitExceeded {
                        retry_after_seconds,
                    }
                    | Self::TokenRateLimitExceeded {
                        retry_after_seconds,
                    } => *retry_after_seconds,
                    Self::GatewayOverloaded
                    | Self::AuthenticationOverloaded
                    | Self::SourceRateLimitExceeded => Some(1),
                    _ => None,
                },
            },
        }
    }
}
