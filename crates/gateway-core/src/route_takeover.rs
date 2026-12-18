//! Explicit ownership of canonical inference routes. No protocol translation.
use crate::{GatewayError, GatewayResult, ProviderConfigKind, ProviderRuntimeConfig, Route};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const ROUTES: [Route; 4] = [
    Route::Responses,
    Route::AnthropicMessages,
    Route::ChatCompletions,
    Route::LiteLlmEmbeddings,
];

pub fn route_for_id(id: &str) -> GatewayResult<Route> {
    crate::openai_route_from_id(id)
        .or_else(|| crate::anthropic_route_from_id(id))
        .filter(|route| ROUTES.contains(route))
        .ok_or(GatewayError::UnsupportedRoute)
}

// Deployments vary by model, version and enabled APIs. Require an explicit
// operator confirmation of the exact endpoint as well as a supported adapter.
pub fn compatible(kind: ProviderConfigKind, route: Route) -> bool {
    use ProviderConfigKind::*;
    match kind {
        LiteLlm | Vllm | Ollama => ROUTES.contains(&route),
        Sglang => matches!(
            route,
            Route::ChatCompletions | Route::LiteLlmEmbeddings | Route::AnthropicMessages
        ),
        _ => false,
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RouteOwner {
    pub route: String,
    pub provider_id: Uuid,
    pub provider: ProviderConfigKind,
    pub name: String,
    pub service_name: Option<String>,
    pub enabled: bool,
    pub revision: Uuid,
    pub fallback_when_disabled: bool,
    pub websocket: bool,
}

impl RouteOwner {
    pub fn uses_default(&self) -> bool {
        !self.enabled && self.fallback_when_disabled
    }
}

// Credentials are confined to the request plane.
pub struct RuntimeOwner {
    pub websocket: bool,
    pub deployment: Option<(
        crate::foundry::FoundryBinding,
        crate::foundry::FoundryRuntimeConfig,
    )>,
    pub service_name: Option<String>,
    pub kind: ProviderConfigKind,
    pub config: ProviderRuntimeConfig,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum RouteChange {
    Assign {
        provider_id: Uuid,
        deployment_service: Option<String>,
        #[serde(default)]
        websocket: bool,
        confirmed_path: String,
        expected_revision: Option<Uuid>,
        #[serde(default)]
        fallback_when_disabled: bool,
        disable_native_id: Option<Uuid>,
    },
    Restore {
        expected_revision: Uuid,
    },
}

impl RouteChange {
    pub fn expected_revision(&self) -> Option<Uuid> {
        match self {
            Self::Assign {
                expected_revision, ..
            } => *expected_revision,
            Self::Restore { expected_revision } => Some(*expected_revision),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eligibility_is_limited_to_supported_inference_operations() {
        assert_eq!(route_for_id("messages").unwrap(), Route::AnthropicMessages);
        for id in [
            "models",
            "messages-count-tokens",
            "message-batches",
            "rerank",
            "other",
        ] {
            assert!(route_for_id(id).is_err());
        }
        for route in ROUTES {
            assert!(compatible(ProviderConfigKind::LiteLlm, route));
            for kind in [
                ProviderConfigKind::OpenAiCompatible,
                ProviderConfigKind::Anthropic,
                ProviderConfigKind::AzureFoundry,
                ProviderConfigKind::InternalService,
            ] {
                assert!(!compatible(kind, route));
            }
        }
        assert!(!compatible(ProviderConfigKind::Sglang, Route::Responses));
        assert!(!compatible(ProviderConfigKind::Vllm, Route::DirectOpenAi));
    }
}
