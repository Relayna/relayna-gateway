use crate::errors::{GatewayError, GatewayResult};
use http::Method;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Provider {
    LiteLlm,
    OpenAiCompatible,
    Anthropic,
    InternalService,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Route {
    ChatCompletions,
    Responses,
    LiteLlmEmbeddings,
    LiteLlmRerank,
    LiteLlmAudioTranscriptions,
    AnthropicMessages,
    AnthropicMessagesCountTokens,
    AnthropicMessageBatches,
    AnthropicMessageBatch,
    AnthropicMessageBatchResults,
    AnthropicMessageBatchCancel,
    AnthropicModels,
    DirectOpenAi,
    LiteLlmPassthrough,
    Summary,
    Translation,
    Ocr,
    Embeddings,
    ServiceWildcard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendType {
    LiteLlm,
    DirectProvider,
    InternalService,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteMatch {
    pub route: Route,
    pub backend: BackendType,
    pub provider: Provider,
    pub service_name: Option<String>,
    pub timeout_ms: u64,
    pub max_body_bytes: usize,
    pub max_response_body_bytes: usize,
    pub estimated_cost_usd: Option<f64>,
}

impl Route {
    pub fn resolve(method: &Method, path: &str) -> GatewayResult<Self> {
        Self::resolve_match(method, path).map(|matched| matched.route)
    }

    pub fn resolve_match(method: &Method, path: &str) -> GatewayResult<RouteMatch> {
        match path {
            "/chat/completions" | "/v1/chat/completions" if method == Method::POST => {
                Ok(RouteMatch::litellm(Self::ChatCompletions))
            }
            "/responses" | "/v1/responses" if method == Method::POST => {
                Ok(RouteMatch::litellm(Self::Responses))
            }
            "/embeddings" | "/v1/embeddings" if method == Method::POST => {
                Ok(RouteMatch::litellm(Self::LiteLlmEmbeddings))
            }
            "/rerank" | "/v1/rerank" | "/v2/rerank" if method == Method::POST => {
                Ok(RouteMatch::litellm(Self::LiteLlmRerank))
            }
            _ if method == Method::POST
                && matches!(
                    path.trim_end_matches('/'),
                    "/audio/transcriptions" | "/v1/audio/transcriptions"
                ) =>
            {
                Ok(RouteMatch::litellm(Self::LiteLlmAudioTranscriptions))
            }
            "/messages" | "/v1/messages" if method == Method::POST => {
                Ok(RouteMatch::litellm(Self::AnthropicMessages))
            }
            "/v1/messages/count_tokens" if method == Method::POST => {
                Ok(RouteMatch::litellm(Self::AnthropicMessagesCountTokens))
            }
            "/v1/messages/batches" if method == Method::POST || method == Method::GET => {
                Ok(RouteMatch::litellm(Self::AnthropicMessageBatches))
            }
            _ if method == Method::GET
                && path.starts_with("/v1/messages/batches/")
                && path.ends_with("/results") =>
            {
                Ok(RouteMatch::litellm(Self::AnthropicMessageBatchResults))
            }
            _ if method == Method::GET && path.starts_with("/v1/messages/batches/") => {
                Ok(RouteMatch::litellm(Self::AnthropicMessageBatch))
            }
            _ if method == Method::POST
                && path.starts_with("/v1/messages/batches/")
                && path.ends_with("/cancel") =>
            {
                Ok(RouteMatch::litellm(Self::AnthropicMessageBatchCancel))
            }
            "/v1/models" if method == Method::GET => Ok(RouteMatch::litellm(Self::AnthropicModels)),
            "/summary" if method == Method::POST => {
                Ok(RouteMatch::service(Self::Summary, "summary"))
            }
            "/translation" if method == Method::POST => {
                Ok(RouteMatch::service(Self::Translation, "translation"))
            }
            "/ocr" if method == Method::POST => Ok(RouteMatch::service(Self::Ocr, "ocr")),
            _ if path.starts_with("/services/") => {
                let service_name = path
                    .trim_start_matches("/services/")
                    .split('/')
                    .next()
                    .filter(|value| !value.is_empty())
                    .ok_or(GatewayError::UnsupportedRoute)?;
                Ok(RouteMatch::service(Self::ServiceWildcard, service_name))
            }
            _ if method == Method::POST && path.starts_with("/providers/openai/") => {
                Ok(RouteMatch {
                    route: Self::DirectOpenAi,
                    backend: BackendType::DirectProvider,
                    provider: Provider::OpenAiCompatible,
                    service_name: None,
                    timeout_ms: 60_000,
                    max_body_bytes: 1_048_576,
                    max_response_body_bytes: 1_048_576,
                    estimated_cost_usd: Some(0.01),
                })
            }
            _ => Err(GatewayError::UnsupportedRoute),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ChatCompletions => "/v1/chat/completions",
            Self::Responses => "/v1/responses",
            Self::LiteLlmEmbeddings => "/v1/embeddings",
            Self::LiteLlmRerank => "/v1/rerank",
            Self::LiteLlmAudioTranscriptions => "/v1/audio/transcriptions",
            Self::AnthropicMessages => "/v1/messages",
            Self::AnthropicMessagesCountTokens => "/v1/messages/count_tokens",
            Self::AnthropicMessageBatches => "/v1/messages/batches",
            Self::AnthropicMessageBatch => "/v1/messages/batches/*",
            Self::AnthropicMessageBatchResults => "/v1/messages/batches/*/results",
            Self::AnthropicMessageBatchCancel => "/v1/messages/batches/*/cancel",
            Self::AnthropicModels => "/v1/models",
            Self::DirectOpenAi => "/providers/openai/*",
            Self::LiteLlmPassthrough => "/litellm/*",
            Self::Summary => "/summary",
            Self::Translation => "/translation",
            Self::Ocr => "/ocr",
            Self::Embeddings => "/embeddings",
            Self::ServiceWildcard => "/services/*",
        }
    }
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LiteLlm => "litellm",
            Self::OpenAiCompatible => "openai-compatible",
            Self::Anthropic => "anthropic",
            Self::InternalService => "internal-service",
        }
    }
}

impl RouteMatch {
    fn litellm(route: Route) -> Self {
        Self {
            route,
            backend: BackendType::LiteLlm,
            provider: Provider::LiteLlm,
            service_name: None,
            timeout_ms: 120_000,
            max_body_bytes: 1_048_576,
            max_response_body_bytes: 1_048_576,
            estimated_cost_usd: Some(0.01),
        }
    }

    pub fn service(route: Route, service_name: &str) -> Self {
        Self {
            route,
            backend: BackendType::InternalService,
            provider: Provider::InternalService,
            service_name: Some(service_name.to_owned()),
            timeout_ms: 60_000,
            max_body_bytes: 2_097_152,
            max_response_body_bytes: usize::MAX,
            estimated_cost_usd: Some(0.01),
        }
    }
}

pub fn is_retry_safe_status(status_code: u16) -> bool {
    matches!(status_code, 429 | 500 | 502 | 503 | 504)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_phase_one_generation_routes() {
        for path in ["/chat/completions", "/v1/chat/completions"] {
            assert_eq!(
                Route::resolve(&Method::POST, path).expect("chat completions route"),
                Route::ChatCompletions,
                "chat completions path {path}"
            );
        }
        assert_eq!(Route::ChatCompletions.as_str(), "/v1/chat/completions");

        for path in ["/responses", "/v1/responses"] {
            assert_eq!(
                Route::resolve(&Method::POST, path).expect("responses route"),
                Route::Responses,
                "responses path {path}"
            );
        }
        assert_eq!(Route::Responses.as_str(), "/v1/responses");

        for path in ["/embeddings", "/v1/embeddings"] {
            let embeddings = Route::resolve_match(&Method::POST, path).expect("embeddings");
            assert_eq!(embeddings.route, Route::LiteLlmEmbeddings);
            assert_eq!(embeddings.backend, BackendType::LiteLlm);
            assert_eq!(embeddings.provider, Provider::LiteLlm);
            assert_eq!(embeddings.service_name, None);
            assert_eq!(embeddings.route.as_str(), "/v1/embeddings");
            assert_eq!(
                crate::openai_route_id(embeddings.route),
                crate::openai_route_id(Route::LiteLlmEmbeddings)
            );
        }

        for path in ["/rerank", "/v1/rerank", "/v2/rerank"] {
            let rerank = Route::resolve_match(&Method::POST, path).expect("rerank");
            assert_eq!(rerank.route, Route::LiteLlmRerank, "rerank path {path}");
            assert_eq!(rerank.backend, BackendType::LiteLlm);
            assert_eq!(rerank.provider, Provider::LiteLlm);
        }
        assert_eq!(Route::LiteLlmRerank.as_str(), "/v1/rerank");
    }

    #[test]
    fn resolves_anthropic_litellm_routes() {
        let messages = Route::resolve_match(&Method::POST, "/v1/messages").expect("messages");
        assert_eq!(messages.route, Route::AnthropicMessages);
        assert_eq!(messages.backend, BackendType::LiteLlm);
        assert_eq!(messages.provider, Provider::LiteLlm);

        assert_eq!(
            Route::resolve(&Method::POST, "/v1/messages/count_tokens").expect("count tokens"),
            Route::AnthropicMessagesCountTokens
        );
        assert_eq!(
            Route::resolve(&Method::POST, "/v1/messages/batches").expect("create batch"),
            Route::AnthropicMessageBatches
        );
        assert_eq!(
            Route::resolve(&Method::GET, "/v1/messages/batches").expect("list batches"),
            Route::AnthropicMessageBatches
        );
        assert_eq!(
            Route::resolve(&Method::GET, "/v1/messages/batches/msgbatch_123").expect("get batch"),
            Route::AnthropicMessageBatch
        );
        assert_eq!(
            Route::resolve(&Method::GET, "/v1/messages/batches/msgbatch_123/results")
                .expect("batch results"),
            Route::AnthropicMessageBatchResults
        );
        assert_eq!(
            Route::resolve(&Method::POST, "/v1/messages/batches/msgbatch_123/cancel")
                .expect("cancel batch"),
            Route::AnthropicMessageBatchCancel
        );
        assert_eq!(
            Route::resolve(&Method::GET, "/v1/models").expect("models"),
            Route::AnthropicModels
        );
    }

    #[test]
    fn rejects_unsupported_routes() {
        for path in [
            "/chat/completions",
            "/v1/chat/completions",
            "/responses",
            "/v1/responses",
        ] {
            assert_eq!(
                Route::resolve(&Method::GET, path).unwrap_err(),
                GatewayError::UnsupportedRoute,
                "generation path {path}"
            );
        }
        assert_eq!(
            Route::resolve(&Method::POST, "/v1/completions").unwrap_err(),
            GatewayError::UnsupportedRoute
        );
        for path in ["/embeddings", "/v1/embeddings"] {
            for method in [Method::GET, Method::PUT, Method::DELETE] {
                assert_eq!(
                    Route::resolve(&method, path).unwrap_err(),
                    GatewayError::UnsupportedRoute,
                    "embeddings method {method} path {path}"
                );
            }
        }
        for path in ["/rerank", "/v1/rerank", "/v2/rerank"] {
            assert_eq!(
                Route::resolve(&Method::GET, path).unwrap_err(),
                GatewayError::UnsupportedRoute,
                "rerank path {path}"
            );
        }
        assert_eq!(
            Route::resolve(&Method::GET, "/v1/messages").unwrap_err(),
            GatewayError::UnsupportedRoute
        );
        assert_eq!(
            Route::resolve(&Method::DELETE, "/v1/messages/batches/msgbatch_123").unwrap_err(),
            GatewayError::UnsupportedRoute
        );
    }

    #[test]
    fn resolves_direct_provider_and_internal_service_routes() {
        let direct = Route::resolve_match(&Method::POST, "/providers/openai/v1/chat/completions")
            .expect("direct provider");
        assert_eq!(direct.route, Route::DirectOpenAi);
        assert_eq!(direct.backend, BackendType::DirectProvider);
        assert_eq!(direct.provider, Provider::OpenAiCompatible);

        let summary = Route::resolve_match(&Method::POST, "/summary").expect("summary");
        assert_eq!(summary.route, Route::Summary);
        assert_eq!(summary.backend, BackendType::InternalService);
        assert_eq!(summary.service_name.as_deref(), Some("summary"));

        let wildcard =
            Route::resolve_match(&Method::POST, "/services/custom-ai/run").expect("service");
        assert_eq!(wildcard.route, Route::ServiceWildcard);
        assert_eq!(wildcard.service_name.as_deref(), Some("custom-ai"));
    }

    #[test]
    fn service_routes_do_not_cap_responses_with_request_limit() {
        let matched = Route::resolve_match(&Method::POST, "/ocr").expect("route");

        assert_eq!(matched.provider, Provider::InternalService);
        assert_eq!(matched.max_body_bytes, 2_097_152);
        assert_eq!(matched.max_response_body_bytes, usize::MAX);
    }

    #[test]
    fn resolves_service_wildcard_get_without_opening_generation_get() {
        let wildcard = Route::resolve_match(&Method::GET, "/services/translation-service/health")
            .expect("service wildcard");

        assert_eq!(wildcard.route, Route::ServiceWildcard);
        assert_eq!(
            wildcard.service_name.as_deref(),
            Some("translation-service")
        );
        assert_eq!(
            Route::resolve_match(&Method::GET, "/providers/openai/v1/models").unwrap_err(),
            GatewayError::UnsupportedRoute
        );
    }

    #[test]
    fn classifies_retry_safe_status_codes() {
        assert!(is_retry_safe_status(429));
        assert!(is_retry_safe_status(503));
        assert!(!is_retry_safe_status(400));
        assert!(!is_retry_safe_status(401));
    }

    #[test]
    fn covers_remaining_legacy_service_routes_and_route_labels() {
        for (path, expected) in [("/translation", Route::Translation), ("/ocr", Route::Ocr)] {
            assert_eq!(Route::resolve(&Method::POST, path), Ok(expected));
        }
        for (route, expected) in [
            (
                Route::AnthropicMessagesCountTokens,
                "/v1/messages/count_tokens",
            ),
            (Route::AnthropicMessageBatch, "/v1/messages/batches/*"),
            (Route::LiteLlmPassthrough, "/litellm/*"),
            (Route::Ocr, "/ocr"),
            (Route::Embeddings, "/embeddings"),
        ] {
            assert_eq!(route.as_str(), expected);
        }
    }
}
