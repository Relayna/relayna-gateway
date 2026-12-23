#[path = "accessa_runtime.rs"]
mod accessa_runtime;
#[path = "bridge.rs"]
mod bridge;
#[path = "decision.rs"]
mod decision;
#[path = "managed_responses.rs"]
mod managed_responses;
#[cfg(test)]
#[path = "request_admission_tests.rs"]
mod request_admission_tests;
#[path = "websocket.rs"]
mod websocket;
use crate::accessa_transport::{ConnectionLease, ConnectionLimits, FrameLimit};
use crate::body_rewrite::{prepare_rewritten_response_headers, BoundedBodyRewriter};
use crate::request_timing::{micros, RequestTimingProbe};
use crate::task_api::{self, GlobalTaskRoute};
use crate::{
    BodyAdmissionController, BodyAdmissionLease, BodyWaitPolicy, DEFAULT_MAX_BUFFERED_REQUESTS,
    DEFAULT_MAX_INFLIGHT_BUFFER_BYTES,
};
use async_trait::async_trait;
use bytes::Bytes;
use gateway_core::accessa::{
    session_store_key, AccessaSession, AccessaStore, ADMISSION_CONTEXT_HEADER, ADMISSION_PREFIX,
};
use gateway_core::request_log::{Capture, CaptureSink, Format};
use gateway_core::task_outputs::{valid_artifact_name, valid_task_id, MAX_STATUS_BYTES};
use gateway_core::traffic::{self, TrafficRequest, TrafficStore, TrafficUsage, UpstreamTiming};
use gateway_core::{
    analyze_generation_request,
    auth::{Authenticator, VirtualKeyLookup},
    authorization_debug_identity, estimate_generation_tokens, evaluate_policy,
    evaluate_policy_limits, execution_events_from_records, extract_client_guardrails_value,
    extract_estimated_cost_usd, extract_generation_features, extract_model, extract_usage_tokens,
    guardrail_executor_for_definitions, is_retry_safe_status, matching_openapi_endpoint,
    matching_service_pricing_rule, redact_pii_text, resolve_endpoint_pricing_rule,
    resolve_guardrail_plan, resolve_service_cost_from_value, route_pattern_wildcard_suffix,
    service_preflight_estimated_cost, service_wildcard_suffix, strip_client_guardrails,
    validate_relayna_key_header_name, verify_apigee_trusted_identity_with_context,
    ApigeeTrustedHeaderConfig, AuthenticatedKey, BudgetDecision, BudgetStore, CredentialHeaderMode,
    CredentialHeaderValueFormat, EntraAuthConfig, EntraAuthDebugContext, EntraIdentityContext,
    GatewayAuthRuntimeConfig, GatewayAuthRuntimeSnapshot, GatewayError, GatewayResult,
    GuardrailContext, GuardrailDefinition, GuardrailExecutionEvent, GuardrailMode, GuardrailPlan,
    GuardrailPlanRequest, GuardrailPolicy, GuardrailPolicySet, GuardrailStore, KeyPolicy,
    LiteLlmSensitiveRouteExposure, OpenAiRouteMode, OpenAiRouteSettingsLookup, PolicyLookup,
    Provider, ProviderConfigLookup, ProviderIntelligenceStore, RateLimitDecision, RateLimitStore,
    ResolvedServiceCost, Route, RouteMatch, ServiceCostMode, ServicePricingRule,
    ServiceRegistryLookup, ServiceRouteLookup, SharedGatewayAuthRuntime, UsageEvent, UsageRecorder,
    ENTRA_DEFAULT_RELAYNA_KEY_HEADER,
};
use gateway_time::Timestamp;
use http::{header, header::HeaderName, Uri};
use multra::{Constraints, Multipart, SizeLimit};
use pingora_core::{
    upstreams::peer::HttpPeer, Error as PingoraError, ErrorSource, ErrorType,
    Result as PingoraResult,
};
use pingora_http::{RequestHeader, ResponseHeader};
use pingora_proxy::{FailToProxy, ProxyHttp, Session};
use std::{
    collections::{hash_map::DefaultHasher, HashSet},
    hash::{Hash, Hasher},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

const MAX_MULTIPART_PRICING_FIELDS: usize = 128;
const MAX_MULTIPART_PRICING_FIELD_NAME_BYTES: usize = 256;
const MAX_MULTIPART_PRICING_FIELD_VALUE_BYTES: usize = 16 * 1024;
const MAX_MULTIPART_PRICING_METADATA_BYTES: usize = 64 * 1024;

static UNIDENTIFIED_TRAFFIC_WRITES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);

#[derive(Debug)]
struct UpstreamLease(tokio::sync::OwnedSemaphorePermit);

impl Drop for UpstreamLease {
    fn drop(&mut self) {
        // Keep the semaphore permit until the request/stream ends or is cancelled.
        let _ = &self.0;
        gateway_telemetry::upstream_request_finished();
    }
}

#[derive(Debug, Clone)]
pub struct PingoraLiteLlmConfig {
    pub litellm: Option<PingoraUpstreamConfig>,
    direct_anthropic: Option<PingoraUpstreamConfig>,
    prefer_direct_openai: bool,
    pub direct_openai: Option<PingoraUpstreamConfig>,
    pub worker_token: Option<String>,
    pub entra_auth: Option<EntraAuthConfig>,
    pub apigee_trusted_header: Option<ApigeeTrustedHeaderConfig>,
    pub relayna_key_header: String,
    token_metered_services: HashSet<String>,
    body_admission: BodyAdmissionController,
    upstream_slots: Option<Arc<tokio::sync::Semaphore>>,
    request_admission: Arc<gateway_core::auth_admission::RequestAdmission>,
    auth_runtime: Option<SharedGatewayAuthRuntime>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InferenceUpstreams {
    pub direct_openai: bool,
    pub litellm: bool,
    direct_anthropic: bool,
    prefer_direct_openai: bool,
}

impl InferenceUpstreams {
    pub fn with_saved_native(mut self, openai: bool, anthropic: bool) -> Self {
        self.direct_openai |= openai;
        self.prefer_direct_openai |= openai;
        self.direct_anthropic |= anthropic;
        self
    }

    fn compatible_native_provider(route: Route) -> Option<Provider> {
        if gateway_core::is_anthropic_route(route) {
            Some(Provider::Anthropic)
        } else if matches!(
            route,
            Route::ChatCompletions
                | Route::Responses
                | Route::LiteLlmEmbeddings
                | Route::LiteLlmAudioTranscriptions
                | Route::DirectOpenAi
        ) {
            Some(Provider::OpenAiCompatible)
        } else {
            None
        }
    }

    pub fn native_provider_for(self, route: Route) -> Option<Provider> {
        match Self::compatible_native_provider(route)? {
            provider @ Provider::Anthropic if self.direct_anthropic => Some(provider),
            provider @ Provider::OpenAiCompatible
                if route == Route::DirectOpenAi && self.direct_openai =>
            {
                Some(provider)
            }
            provider @ Provider::OpenAiCompatible
                if route != Route::DirectOpenAi && self.prefer_direct_openai =>
            {
                Some(provider)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PingoraUpstreamConfig {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub sni: String,
    pub service_key: String,
    pub credential_header_mode: CredentialHeaderMode,
    pub credential_header_name: Option<String>,
    pub credential_header_value_format: CredentialHeaderValueFormat,
}

impl PingoraLiteLlmConfig {
    pub fn inference_upstreams(&self) -> InferenceUpstreams {
        InferenceUpstreams {
            direct_openai: self.direct_openai.is_some(),
            direct_anthropic: self.direct_anthropic.is_some(),
            litellm: self.litellm.is_some(),
            prefer_direct_openai: self.prefer_direct_openai,
        }
    }

    pub fn from_base_url(
        base_url: impl AsRef<str>,
        service_key: impl Into<String>,
    ) -> gateway_core::GatewayResult<Self> {
        Self::new(Some(PingoraUpstreamConfig::from_base_url(
            base_url,
            service_key,
        )?))
    }

    pub fn new(litellm: Option<PingoraUpstreamConfig>) -> GatewayResult<Self> {
        Ok(Self {
            litellm,
            direct_openai: None,
            direct_anthropic: None,
            prefer_direct_openai: false,
            worker_token: None,
            entra_auth: None,
            apigee_trusted_header: None,
            relayna_key_header: ENTRA_DEFAULT_RELAYNA_KEY_HEADER.to_owned(),
            token_metered_services: HashSet::new(),
            body_admission: BodyAdmissionController::new(
                DEFAULT_MAX_BUFFERED_REQUESTS,
                DEFAULT_MAX_INFLIGHT_BUFFER_BYTES,
            )?,
            auth_runtime: None,
            upstream_slots: None,
            request_admission: Arc::new(Default::default()),
        })
    }

    pub fn with_direct_openai(mut self, upstream: Option<PingoraUpstreamConfig>) -> Self {
        self.direct_openai = upstream;
        self
    }

    pub fn with_prefer_direct_openai(mut self, prefer: bool) -> Self {
        self.prefer_direct_openai = prefer;
        self
    }

    pub fn with_direct_anthropic(mut self, url: &str, key: &str) -> GatewayResult<Self> {
        self.direct_anthropic = Some(PingoraUpstreamConfig::for_anthropic(url, key)?);
        Ok(self)
    }

    pub fn with_token_metered_services(mut self, names: Vec<String>) -> GatewayResult<Self> {
        for name in &names {
            if name != "*" {
                gateway_core::validate_service_name(name)
                    .map_err(|_| GatewayError::InvalidConfiguration)?;
            }
        }
        self.token_metered_services = names.into_iter().collect();
        Ok(self)
    }

    pub fn with_worker_token(mut self, worker_token: Option<String>) -> Self {
        self.worker_token = worker_token;
        self
    }

    pub fn with_relayna_key_header(
        mut self,
        relayna_key_header: impl Into<String>,
    ) -> gateway_core::GatewayResult<Self> {
        let relayna_key_header = relayna_key_header.into();
        validate_relayna_key_header_name(&relayna_key_header)?;
        self.relayna_key_header = relayna_key_header;
        Ok(self)
    }

    pub fn with_entra_auth(mut self, entra_auth: Option<EntraAuthConfig>) -> Self {
        if let Some(config) = entra_auth.as_ref() {
            self.relayna_key_header = config.relayna_key_header.clone();
        }
        self.entra_auth = entra_auth;
        self
    }

    pub fn with_apigee_trusted_header(
        mut self,
        apigee_trusted_header: Option<ApigeeTrustedHeaderConfig>,
    ) -> Self {
        self.apigee_trusted_header = apigee_trusted_header;
        self
    }

    pub fn with_auth_runtime(mut self, auth_runtime: SharedGatewayAuthRuntime) -> Self {
        self.auth_runtime = Some(auth_runtime);
        self
    }

    pub fn with_request_admission(
        mut self,
        admission: Arc<gateway_core::auth_admission::RequestAdmission>,
    ) -> Self {
        self.request_admission = admission;
        self
    }

    pub fn with_body_admission_limits(
        mut self,
        max_buffered_requests: usize,
        max_inflight_buffer_bytes: usize,
    ) -> GatewayResult<Self> {
        self.body_admission = BodyAdmissionController::with_policies(
            max_buffered_requests,
            max_inflight_buffer_bytes,
            self.body_admission.size_policy(),
            self.body_admission.wait_policy(),
        )?;
        Ok(self)
    }

    pub fn with_size_aware_body_policy(
        mut self,
        policy: Option<crate::SizeAwareBodyPolicy>,
    ) -> GatewayResult<Self> {
        self.body_admission = BodyAdmissionController::with_policies(
            self.body_admission.configured_max_requests(),
            self.body_admission.max_bytes(),
            policy,
            self.body_admission.wait_policy(),
        )?;
        Ok(self)
    }

    pub fn with_body_wait_policy(mut self, policy: BodyWaitPolicy) -> GatewayResult<Self> {
        self.body_admission = BodyAdmissionController::with_policies(
            self.body_admission.configured_max_requests(),
            self.body_admission.max_bytes(),
            self.body_admission.size_policy(),
            policy,
        )?;
        Ok(self)
    }

    pub fn with_upstream_request_limit(mut self, limit: Option<usize>) -> GatewayResult<Self> {
        if limit.is_some_and(|value| value == 0 || value > tokio::sync::Semaphore::MAX_PERMITS) {
            return Err(GatewayError::InvalidConfiguration);
        }
        self.upstream_slots = limit.map(|value| Arc::new(tokio::sync::Semaphore::new(value)));
        Ok(self)
    }

    fn relayna_key_header(&self) -> &str {
        self.relayna_key_header.as_str()
    }
}

impl PingoraUpstreamConfig {
    pub fn from_base_url(
        base_url: impl AsRef<str>,
        service_key: impl Into<String>,
    ) -> gateway_core::GatewayResult<Self> {
        let url =
            url::Url::parse(base_url.as_ref()).map_err(|_| GatewayError::InvalidConfiguration)?;
        let host = url
            .host_str()
            .ok_or(GatewayError::InvalidConfiguration)?
            .to_owned();
        let tls = url.scheme() == "https";
        let port = url
            .port_or_known_default()
            .ok_or(GatewayError::InvalidConfiguration)?;

        Ok(Self {
            sni: host.clone(),
            host,
            port,
            tls,
            service_key: service_key.into(),
            credential_header_mode: CredentialHeaderMode::AuthorizationBearer,
            credential_header_name: None,
            credential_header_value_format: CredentialHeaderValueFormat::Raw,
        })
    }

    fn for_anthropic(base_url: &str, service_key: &str) -> GatewayResult<Self> {
        Self::from_base_url(base_url, service_key)?.with_credential_header(
            CredentialHeaderMode::CustomHeader,
            Some("x-api-key".to_owned()),
            CredentialHeaderValueFormat::Raw,
        )
    }

    fn with_credential_header(
        mut self,
        mode: CredentialHeaderMode,
        header_name: Option<String>,
        value_format: CredentialHeaderValueFormat,
    ) -> gateway_core::GatewayResult<Self> {
        if mode == CredentialHeaderMode::CustomHeader && header_name.as_deref().is_none() {
            return Err(GatewayError::InvalidConfiguration);
        }
        self.credential_header_mode = mode;
        self.credential_header_name = header_name.map(|value| value.trim().to_owned());
        self.credential_header_value_format = value_format;
        Ok(self)
    }

    pub(crate) fn host_header_value(&self) -> String {
        let host = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };

        if (self.tls && self.port == 443) || (!self.tls && self.port == 80) {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }
}

pub struct RelaynaPingoraProxy<S, R> {
    request_log: Option<CaptureSink>,
    store: Arc<S>,
    control_state: Arc<R>,
    config: PingoraLiteLlmConfig,
    auth_runtime: SharedGatewayAuthRuntime,
    connection_limits: Arc<ConnectionLimits>,
    foundry_tokens: crate::foundry::FoundryTokenCache,
}

impl<S, R> RelaynaPingoraProxy<S, R>
where
    S: VirtualKeyLookup
        + UsageRecorder
        + TrafficStore
        + PolicyLookup
        + ServiceRegistryLookup
        + ServiceRouteLookup
        + OpenAiRouteSettingsLookup
        + GuardrailStore,
    R: RateLimitStore + BudgetStore,
{
    pub fn new(store: Arc<S>, control_state: Arc<R>, config: PingoraLiteLlmConfig) -> Self {
        // Pingora and reqwest enable different Rustls crypto features. Select a
        // default before Pingora creates its TLS connector; keep an embedding
        // application's explicitly installed provider if one already exists.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let auth_runtime = config.auth_runtime.clone().unwrap_or_else(|| {
            SharedGatewayAuthRuntime::new(GatewayAuthRuntimeConfig {
                unverified_bearer_enabled: false,
                relayna_key_header: config.relayna_key_header.clone(),
                entra_auth: config.entra_auth.clone(),
                apigee_trusted_header: config.apigee_trusted_header.clone(),
            })
            .expect("validated gateway auth config")
        });
        Self {
            store,
            control_state,
            config,
            auth_runtime,
            connection_limits: Arc::new(ConnectionLimits::default()),
            foundry_tokens: Default::default(),
            request_log: None,
        }
    }
}

impl<S, R> RelaynaPingoraProxy<S, R> {
    pub fn with_request_log(mut self, sink: CaptureSink) -> Self {
        self.request_log = Some(sink);
        self
    }

    fn start_capture(&self, ctx: &mut PingoraContext, session: &Session) {
        let (Some(sink), Some(route)) = (&self.request_log, &ctx.route_match) else {
            return;
        };
        if ctx.capture_started
            || ctx.key.is_none()
            || ctx.socket
            || ctx.socket_requested
            || ctx.trusted_ingress_passthrough
            || ctx.service_litellm_exposure.is_some()
            || matches!(
                route.route,
                Route::LiteLlmPassthrough
                    | Route::AnthropicModels
                    | Route::LiteLlmEmbeddings
                    | Route::Embeddings
            )
        {
            return;
        }
        ctx.capture_started = true;
        let provider = ctx
            .traffic
            .provider_kind
            .as_deref()
            .unwrap_or(route.provider.as_str());
        let llm = matches!(
            route.route,
            Route::ChatCompletions
                | Route::Responses
                | Route::DirectOpenAi
                | Route::LiteLlmRerank
                | Route::LiteLlmAudioTranscriptions
                | Route::AnthropicMessages
                | Route::AnthropicMessagesCountTokens
                | Route::AnthropicMessageBatches
                | Route::AnthropicMessageBatch
                | Route::AnthropicMessageBatchResults
                | Route::AnthropicMessageBatchCancel
        );
        let format = log_format(&session.req_header().headers);
        ctx.capture = sink.start(
            provider,
            ctx.traffic.connection_id,
            route.service_name.as_deref(),
            llm,
            format,
        );
        if ctx.capture.is_none() {
            gateway_telemetry::request_log_event(gateway_telemetry::LogEvent::Skipped);
        }
    }

    /// Returns true if the request ended at admission. Queued uploads hold no
    /// authentication permit, upstream connection or application body buffer.
    async fn reserve_upload_slot(
        &self,
        queue: &crate::body_admission::BodyWaitQueue,
        session: &mut Session,
        ctx: &mut PingoraContext,
    ) -> PingoraResult<bool> {
        if ctx.socket_requested
            || session
                .req_header()
                .uri
                .path()
                .starts_with(ADMISSION_PREFIX)
            || session.as_mut().is_body_empty()
        {
            return Ok(false);
        }
        let expected =
            header_value(session.req_header(), "content-length").and_then(|v| v.parse().ok());
        let timeout = self.config.body_admission.size_policy().map_or(
            crate::body_admission::DEFAULT_BODY_UPLOAD_TIMEOUT,
            |policy| policy.upload_timeout,
        );
        if let Some(slot) = queue.try_slot(expected) {
            ctx.upload_slot = Some(crate::body_admission::HeaderUploadReservation::new(
                slot, timeout,
            ));
            return Ok(false);
        }
        // Authentication below uses a fresh snapshot if configuration changes during the wait.
        let checked = self.auth_runtime.snapshot().and_then(|auth| {
            gateway_core::auth_admission::validate_credential_headers(
                &session.req_header().headers,
                &auth.config.relayna_key_header,
            )
        });
        if let Err(error) = checked {
            respond_error(session, error, ctx).await?;
            return Ok(true);
        }
        let wait = queue.wait_for_slot(expected);
        let result = if let Some(closed) = session.as_mut().watch_h2_stream_close() {
            tokio::select! {
                biased;
                _ = closed => return Err(PingoraError::new_down(ErrorType::ConnectionClosed)),
                result = wait => result,
            }
        } else {
            wait.await
        };
        match result {
            Ok(slot) => {
                ctx.upload_slot = Some(crate::body_admission::HeaderUploadReservation::new(
                    slot, timeout,
                ));
                Ok(false)
            }
            Err(error) => {
                // HTTP/1 may already have unread body bytes on the wire.
                session.as_downstream_mut().set_keepalive(None);
                respond_error(session, error, ctx).await?;
                Ok(true)
            }
        }
    }

    fn acquire_upstream_lease(&self, ctx: &mut PingoraContext) -> GatewayResult<()> {
        if ctx.upstream_lease.is_none() {
            if let Some(slots) = self.config.upstream_slots.as_ref() {
                let lease = Arc::clone(slots).try_acquire_owned().map_err(|_| {
                    gateway_telemetry::record_upstream_admission_rejection();
                    GatewayError::GatewayOverloaded
                })?;
                gateway_telemetry::upstream_request_started();
                ctx.upstream_lease = Some(UpstreamLease(lease));
            }
        }
        Ok(())
    }

    async fn persist_traffic(&self, ctx: &mut PingoraContext)
    where
        S: TrafficStore,
    {
        // Rejected pre-auth traffic must not turn into unbounded DB pool waiters
        // during logging. Local counters and the bounded live monitor remain.
        let _unidentified_write = if ctx.key.is_none() {
            if matches!(
                ctx.traffic.diagnostics.failure_code.as_deref(),
                Some(
                    "gateway_overloaded"
                        | "authentication_overloaded"
                        | "source_rate_limit_exceeded"
                        | "malformed_authorization"
                )
            ) {
                ctx.traffic.recording_failed("request_traffic_admission");
                return;
            }
            match UNIDENTIFIED_TRAFFIC_WRITES.try_acquire() {
                Ok(permit) => Some(permit),
                Err(_) => {
                    ctx.traffic.recording_failed("request_traffic_admission");
                    return;
                }
            }
        } else {
            None
        };
        if !matches!(
            tokio::time::timeout(
                Duration::from_secs(2),
                self.store.insert_traffic(&ctx.traffic)
            )
            .await,
            Ok(Ok(()))
        ) {
            ctx.traffic.recording_failed("request_traffic");
        }
    }

    async fn verify_entra_request(
        &self,
        req: &RequestHeader,
        now: Timestamp,
        auth: &GatewayAuthRuntimeSnapshot,
        request_id: &str,
    ) -> GatewayResult<EntraIdentityContext> {
        if let Some(config) = auth.config.apigee_trusted_header.as_ref() {
            if header_value(req, "x-apigee-entra-identity").is_some()
                || header_value(req, "x-apigee-entra-signature").is_some()
            {
                return verify_apigee_trusted_identity_with_context(
                    header_value(req, "x-apigee-entra-identity"),
                    header_value(req, "x-apigee-entra-signature"),
                    config,
                    EntraAuthDebugContext::new("request_plane_apigee", Some(request_id)),
                );
            }
        }
        let verifier = auth
            .entra_verifier
            .as_ref()
            .ok_or(GatewayError::MissingEntraAuthorization)?;
        verifier
            .verify_authorization_with_context(
                header_value(req, "authorization"),
                now,
                EntraAuthDebugContext::new("request_plane", Some(request_id)),
            )
            .await
    }
}

#[derive(Debug)]
pub struct PingoraContext {
    capture: Option<Capture>,
    capture_started: bool,
    runtime_request: Option<gateway_telemetry::RuntimeRequest>,
    traffic_lease: Option<traffic::TrafficActiveLease>,
    access: gateway_core::EndpointAccess,
    socket: bool,
    socket_requested: bool,
    socket_upgraded: bool,
    socket_lease: Option<ConnectionLease>,
    managed: Option<Box<managed_responses::Managed>>,
    socket_request_frames: Option<FrameLimit>,
    socket_response_frames: Option<FrameLimit>,
    admission_token: Option<String>,
    socket_expires_at: i64,
    traffic: TrafficRequest,
    timing_probe: RequestTimingProbe,
    started: Instant,
    request_id: String,
    route: Option<Route>,
    route_match: Option<RouteMatch>,
    key: Option<AuthenticatedKey>,
    customer_id: Option<String>,
    entra_identity: Option<EntraIdentityContext>,
    relayna_key_header: String,
    request_content_type: Option<String>,
    body_prefix: RequestPrefix,
    body_bytes_seen: usize,
    response_body_prefix: Vec<u8>,
    response_cost_observer: gateway_core::response_cost::ResponseCostObserver,
    foundry_usage: crate::foundry::FoundryUsage,
    response_bytes_seen: usize,
    policy: Option<KeyPolicy>,
    request_rewriter: Option<BoundedBodyRewriter>,
    response_rewriter: Option<BoundedBodyRewriter>,
    upload_slot: Option<crate::body_admission::HeaderUploadReservation>,
    request_body_lease: Option<BodyAdmissionLease>,
    response_body_lease: Option<BodyAdmissionLease>,
    upstream_lease: Option<UpstreamLease>,
    original_upload_read_timeout: Option<Option<Duration>>,
    is_streaming: bool,
    first_chunk_recorded: bool,
    budget_reserved: bool,
    request_rate_count: Option<i64>,
    budget_reserved_at: Option<Timestamp>,
    reservation_id: String,
    task_id: Option<String>,
    run_id: Option<String>,
    task_usage_service: Option<String>,
    task_operation: Option<TaskOperation>,
    global_task: Option<GlobalTaskRoute>,
    validated_submission_id: Option<String>,
    bridge_principal: Option<String>,
    traceparent: Option<String>,
    trace_id: Option<String>,
    public_origin: Option<String>,
    fallback_count: i32,
    terminal_usage_recorded: bool,
    terminal_status_code: Option<u16>,
    upstream_timeout: bool,
    foundry: Option<(
        gateway_core::foundry::FoundryBinding,
        gateway_core::foundry::FoundryRuntimeConfig,
    )>,
    service_upstream: Option<PingoraUpstreamConfig>,
    native_upstream: Option<PingoraUpstreamConfig>,
    pub(super) provider_managed_service: bool,
    service_litellm_exposure: Option<LiteLlmSensitiveRouteExposure>,
    service_route_pattern: Option<String>,
    service_version: Option<String>,
    http_method: Option<String>,
    endpoint_path: Option<String>,
    endpoint_template: Option<String>,
    service_cost_mode: Option<ServiceCostMode>,
    service_estimated_cost_usd: Option<f64>,
    service_pricing_rules: Vec<ServicePricingRule>,
    resolved_endpoint_cost: Option<ResolvedServiceCost>,
    resolved_service_cost: Option<ResolvedServiceCost>,
    pinned_litellm: Option<gateway_core::ProviderRuntimeConfig>,
    litellm_upstream: Option<PingoraUpstreamConfig>,
    litellm_passthrough: bool,
    trusted_ingress_passthrough: bool,
    direct_litellm_passthrough: bool,
    guardrail_definitions: Vec<GuardrailDefinition>,
    guardrail_policy: GuardrailPolicy,
    pre_guardrail_plan: Option<GuardrailPlan>,
    post_guardrail_plan: Option<GuardrailPlan>,
    during_guardrail_plan: Option<GuardrailPlan>,
    guardrail_context: Option<GuardrailContext>,
    guardrail_events: Vec<GuardrailExecutionEvent>,
    guardrail_error: Option<GatewayError>,
    guardrail_stream_holdback: Vec<u8>,
}

#[async_trait]
impl<S, R> ProxyHttp for RelaynaPingoraProxy<S, R>
where
    S: VirtualKeyLookup
        + UsageRecorder
        + TrafficStore
        + PolicyLookup
        + ServiceRegistryLookup
        + ServiceRouteLookup
        + OpenAiRouteSettingsLookup
        + ProviderConfigLookup
        + GuardrailStore
        + ProviderIntelligenceStore
        + Send
        + Sync
        + 'static,
    R: RateLimitStore + BudgetStore + AccessaStore + Send + Sync + 'static,
{
    type CTX = PingoraContext;

    fn new_ctx(&self) -> Self::CTX {
        Self::CTX {
            capture: None,
            capture_started: false,
            runtime_request: None,
            traffic_lease: None,
            access: Default::default(),
            socket: false,
            socket_requested: false,
            socket_upgraded: false,
            socket_lease: None,
            managed: None,
            socket_request_frames: None,
            socket_response_frames: None,
            admission_token: None,
            socket_expires_at: 0,
            traffic: TrafficRequest::default(),
            timing_probe: RequestTimingProbe::default(),
            started: Instant::now(),
            request_id: uuid::Uuid::new_v4().to_string(),
            route: None,
            route_match: None,
            key: None,
            customer_id: None,
            entra_identity: None,
            relayna_key_header: self.config.relayna_key_header().to_owned(),
            request_content_type: None,
            body_prefix: RequestPrefix::default(),
            body_bytes_seen: 0,
            response_body_prefix: Vec::new(),
            response_cost_observer: Default::default(),
            foundry_usage: Default::default(),
            response_bytes_seen: 0,
            policy: None,
            request_rewriter: None,
            response_rewriter: None,
            upload_slot: None,
            request_body_lease: None,
            response_body_lease: None,
            upstream_lease: None,
            original_upload_read_timeout: None,
            is_streaming: false,
            first_chunk_recorded: false,
            budget_reserved: false,
            request_rate_count: None,
            budget_reserved_at: None,
            reservation_id: uuid::Uuid::new_v4().to_string(),
            task_id: None,
            run_id: None,
            task_usage_service: None,
            task_operation: None,
            global_task: None,
            validated_submission_id: None,
            bridge_principal: None,
            traceparent: None,
            trace_id: None,
            public_origin: None,
            fallback_count: 0,
            terminal_usage_recorded: false,
            terminal_status_code: None,
            upstream_timeout: false,
            foundry: None,
            service_upstream: None,
            native_upstream: None,
            provider_managed_service: false,
            service_litellm_exposure: None,
            service_route_pattern: None,
            service_version: None,
            http_method: None,
            endpoint_path: None,
            endpoint_template: None,
            service_cost_mode: None,
            service_estimated_cost_usd: None,
            service_pricing_rules: Vec::new(),
            resolved_endpoint_cost: None,
            resolved_service_cost: None,
            pinned_litellm: None,
            litellm_upstream: None,
            litellm_passthrough: false,
            trusted_ingress_passthrough: false,
            direct_litellm_passthrough: false,
            guardrail_definitions: Vec::new(),
            guardrail_policy: GuardrailPolicy::default(),
            pre_guardrail_plan: None,
            post_guardrail_plan: None,
            during_guardrail_plan: None,
            guardrail_context: None,
            guardrail_events: Vec::new(),
            guardrail_error: None,
            guardrail_stream_holdback: Vec::new(),
        }
    }

    fn request_summary(&self, _session: &Session, ctx: &Self::CTX) -> String {
        format!(
            "request_id={} route={}",
            ctx.request_id,
            ctx.route
                .map(|route| route.as_str())
                .unwrap_or("unresolved")
        )
    }

    async fn early_request_filter(
        &self,
        session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        ctx.runtime_request = Some(gateway_telemetry::runtime_request_started(
            gateway_telemetry::RuntimeTransport::Http,
        ));
        ctx.traffic_lease = Some(traffic::monitor().active_lease(&ctx.traffic));
        ctx.socket_requested = websocket::upgrade_requested(session.req_header());
        ctx.request_id =
            traffic::correlation_id(header_value(session.req_header(), "x-request-id"));
        ctx.traffic.request_id = ctx.request_id.clone();
        ctx.traffic.diagnostics.traffic_id = Some(ctx.traffic.id);
        ctx.traffic.started_at = Timestamp::now();
        ctx.traffic.method = session
            .req_header()
            .method
            .as_str()
            .chars()
            .take(32)
            .collect();
        gateway_telemetry::request_started();
        traffic_step(ctx, "received");
        tracing::info!(request_id = %ctx.request_id, diagnostic_id = %ctx.traffic.id,
            instance_id = %ctx.traffic.instance_id, "gateway request arrived");
        Ok(())
    }

    async fn request_filter(
        &self,
        session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<bool>
    where
        Self::CTX: Send + Sync,
    {
        let peer = session
            .client_addr()
            .and_then(|addr| addr.as_inet())
            .map(|addr| addr.ip());
        let peer = match self.config.request_admission.check_peer(peer) {
            Ok(checked) => checked,
            Err(error) => {
                respond_error(session, error, ctx).await?;
                return Ok(true);
            }
        };
        if let Some(queue) = self.config.body_admission.wait_queue() {
            if self.reserve_upload_slot(queue, session, ctx).await? {
                return Ok(true);
            }
        }
        let _admission = match peer.acquire().await {
            Ok(permit) => permit,
            Err(error) => {
                respond_error(session, error, ctx).await?;
                return Ok(true);
            }
        };
        let auth = match self.auth_runtime.snapshot() {
            Ok(auth) => auth,
            Err(error) => {
                respond_error(session, error, ctx).await?;
                return Ok(true);
            }
        };
        if let Err(error) = gateway_core::auth_admission::validate_credential_headers(
            &session.req_header().headers,
            &auth.config.relayna_key_header,
        ) {
            respond_error(session, error, ctx).await?;
            return Ok(true);
        }
        if session
            .req_header()
            .uri
            .path()
            .starts_with(ADMISSION_PREFIX)
        {
            return self.handle_accessa_admission(session, ctx).await;
        }
        let req = session.req_header();
        let upgrade = websocket::upgrade_requested(req);
        ctx.request_content_type =
            header_value(req, header::CONTENT_TYPE.as_str()).map(ToOwned::to_owned);

        traffic_step(ctx, "routing");
        ctx.global_task = match GlobalTaskRoute::resolve(&req.method, &req.uri) {
            Ok(route) => route,
            Err(error) => {
                respond_error(session, error, ctx).await?;
                return Ok(true);
            }
        };
        let persisted_service = if let Some(task) = &ctx.global_task {
            match self.store.service_registration(&task.service).await {
                Ok(Some(registration))
                    if !upgrade
                        && registration.access.is_task_service()
                        && registration
                            .allowed_methods
                            .iter()
                            .any(|method| method.eq_ignore_ascii_case(req.method.as_str())) =>
                {
                    Some(registration)
                }
                Ok(_) => {
                    respond_error(session, GatewayError::UnsupportedRoute, ctx).await?;
                    return Ok(true);
                }
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            }
        } else if should_check_service_routes(req.uri.path()) {
            match self
                .store
                .service_registration_for_route(&req.method, req.uri.path())
                .await
            {
                Ok(registration) => registration,
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            }
        } else {
            None
        };
        let mut matched = if let Some(registration) = persisted_service {
            if registration.provider_binding.is_some()
                && !registration
                    .allowed_methods
                    .iter()
                    .any(|method| method == req.method.as_str())
            {
                respond_error(session, GatewayError::UnsupportedRoute, ctx).await?;
                return Ok(true);
            }
            ctx.access = registration.access.clone();
            let service_name = registration.name.clone();
            let upstream = match self
                .service_upstream(&registration, &req.method, &req.uri, ctx)
                .await
            {
                Ok(upstream) => upstream,
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            };
            let mut matched = service_route_match_for_persisted_registration(
                &req.method,
                req.uri.path(),
                &service_name,
            );
            apply_service_registration_runtime_limits(
                &mut matched,
                registration.timeout_ms,
                registration.max_body_bytes,
            )?;
            configure_service_pricing_context(ctx, &registration, &req.method, req.uri.path());
            if let Err(error) = bridge::configure(ctx, req) {
                respond_error(session, error, ctx).await?;
                return Ok(true);
            }
            matched.estimated_cost_usd = registration.estimated_cost_usd;
            ctx.service_route_pattern = Some(registration.route_pattern);
            ctx.service_upstream = Some(upstream);
            matched
        } else {
            // Socket Responses requests share the canonical POST route's mode,
            // enablement and identity. They must never escape via the wildcard.
            let route_method = if upgrade
                && req.method == http::Method::GET
                && matches!(req.uri.path(), "/responses" | "/v1/responses")
            {
                &http::Method::POST
            } else {
                &req.method
            };
            let mut resolved = Route::resolve_match(route_method, req.uri.path());
            if let Ok(matched) = &mut resolved {
                if let Err(error) = self.select_route_provider(ctx, matched, upgrade).await {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            }
            if !self.config.prefer_direct_openai
                && matches!(&resolved, Ok(matched) if matched.route == Route::LiteLlmAudioTranscriptions && matched.provider == Provider::LiteLlm)
            {
                match self.store.audio_transcriptions_inherits_wildcard().await {
                    Ok(true) => resolved = Err(GatewayError::UnsupportedRoute),
                    Ok(false) => {}
                    Err(error) => {
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                }
            }
            match resolved {
                Ok(matched) => matched,
                Err(error) => match self.store.litellm_passthrough_settings().await {
                    Ok(settings) if settings.denies_path(req.uri.path()) => {
                        respond_error(session, GatewayError::PolicyDenied, ctx).await?;
                        return Ok(true);
                    }
                    Ok(settings)
                        if settings.allows(&req.method, req.uri.path())
                            || settings.trusted_ingress_passthrough_path_allowed(
                                &req.method,
                                req.uri.path(),
                            ) =>
                    {
                        ctx.litellm_passthrough = true;
                        RouteMatch {
                            route: Route::LiteLlmPassthrough,
                            backend: gateway_core::BackendType::LiteLlm,
                            provider: Provider::LiteLlm,
                            service_name: None,
                            timeout_ms: 120_000,
                            max_body_bytes: 1_048_576,
                            max_response_body_bytes: 1_048_576,
                            estimated_cost_usd: None,
                        }
                    }
                    Ok(settings) => {
                        let error = if settings.authentication_mode
                            == gateway_core::LiteLlmAuthenticationMode::LitellmBearer
                        {
                            GatewayError::PolicyDenied
                        } else {
                            error
                        };
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                    Err(error) => {
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                },
            }
        };
        if ctx.service_upstream.is_none() || gateway_core::is_litellm_canonical_route(matched.route)
        {
            ctx.access = match self.store.route_identity(matched.route).await {
                Ok(access) => access,
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            };
        }
        // Service-name aliases must not bypass an endpoint's identity policy.
        if ctx.service_upstream.is_none() {
            if let Some(name) = matched.service_name.as_deref() {
                match self.store.service_registration(name).await {
                    Ok(Some(registration)) => {
                        ctx.access = registration.access;
                        if ctx.access.accessa.is_some() || ctx.access.is_task_service() {
                            respond_error(session, GatewayError::UnsupportedRoute, ctx).await?;
                            return Ok(true);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                }
            }
        }
        if matched.provider == Provider::LiteLlm
            && ctx.pinned_litellm.is_none()
            && gateway_core::is_litellm_canonical_route(matched.route)
        {
            match self.route_mode(matched.route).await {
                Ok(OpenAiRouteMode::DirectLiteLlmPassthrough) => {
                    match self.store.litellm_passthrough_settings().await {
                        Ok(settings) if !settings.denies_path(req.uri.path()) => {}
                        Ok(_) => {
                            respond_error(session, GatewayError::PolicyDenied, ctx).await?;
                            return Ok(true);
                        }
                        Err(error) => {
                            respond_error(session, error, ctx).await?;
                            return Ok(true);
                        }
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            }
        }
        if gateway_core::is_litellm_canonical_route(matched.route) {
            match self.apply_litellm_route_limits(&mut matched).await {
                Ok(()) => {}
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            }
        } else if matched.route == Route::LiteLlmPassthrough {
            match self.apply_litellm_passthrough_limits(&mut matched).await {
                Ok(()) => {}
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            }
        }
        ctx.route = Some(matched.route);
        if ctx
            .access
            .accessa
            .as_ref()
            .is_some_and(|binding| !binding.allows_path(&req.method, req.uri.path()))
        {
            respond_error(session, GatewayError::UnsupportedRoute, ctx).await?;
            return Ok(true);
        }
        if upgrade {
            let accessa = ctx
                .access
                .accessa
                .as_ref()
                .is_some_and(|binding| binding.allows_run_socket(req.uri.path()));
            if ctx.managed.is_some() {
                if req.uri.query().is_some() || req.headers.contains_key("sec-websocket-protocol") {
                    respond_error(session, GatewayError::UnsupportedRoute, ctx).await?;
                    return Ok(true);
                }
                ctx.access.websocket.get_or_insert_with(Default::default);
            }
            let general = ctx.access.websocket.is_some()
                && ctx.access.accessa.is_none()
                && (ctx.foundry.is_none() || ctx.managed.is_some())
                && ((matched.provider == Provider::InternalService
                    && matched.service_name.is_some())
                    || matched.route == Route::LiteLlmPassthrough
                    || matched.route == Route::Responses);
            if (!accessa && !general)
                || !websocket::valid_handshake(req)
                || (accessa && req.headers.contains_key("sec-websocket-extensions"))
            {
                respond_error(session, GatewayError::UnsupportedRoute, ctx).await?;
                return Ok(true);
            }
            ctx.socket = true;
            if let Some(binding) = &ctx.access.accessa {
                ctx.traffic.diagnostics.websocket =
                    Some(gateway_core::traffic::WebSocketDiagnostics {
                        state: "connecting".into(),
                        app: binding.app.clone(),
                        channel: binding.channel.clone(),
                        idle_timeout_ms: binding.idle_timeout_ms,
                        max_frame_bytes: binding.max_frame_bytes as u64,
                        ..Default::default()
                    });
            } else if let Some(settings) = &ctx.access.websocket {
                ctx.traffic.diagnostics.websocket =
                    Some(gateway_core::traffic::WebSocketDiagnostics {
                        state: "connecting".into(),
                        idle_timeout_ms: settings.idle_timeout_ms,
                        max_frame_bytes: settings.max_frame_bytes as u64,
                        ..Default::default()
                    });
            }
        }
        if ctx.access.accessa.is_some() {
            matched.estimated_cost_usd = None;
        }

        ctx.request_rewriter = Some(
            BoundedBodyRewriter::new(matched.max_body_bytes).with_expected_length(
                header_value(req, "content-length").and_then(|value| value.parse().ok()),
            ),
        );
        ctx.response_rewriter = Some(BoundedBodyRewriter::new(matched.max_response_body_bytes));
        ctx.traceparent = header_value(req, "traceparent")
            .filter(|value| is_valid_traceparent(value))
            .map(ToOwned::to_owned);
        ctx.trace_id = ctx
            .traceparent
            .as_deref()
            .and_then(trace_id_from_traceparent);
        ctx.public_origin = request_public_origin(req);
        gateway_telemetry::gateway_request_span(
            &ctx.request_id,
            ctx.route.map(Route::as_str),
            Some(matched.provider.as_str()),
            ctx.trace_id.as_deref(),
        )
        .in_scope(|| tracing::info!("gateway request received"));
        if !ctx.access.is_task_service()
            && !req.headers.contains_key("x-relayna-task-service")
            && self.trusted_worker(req)
        {
            ctx.task_id = header_value(req, "x-relayna-task-id").map(ToOwned::to_owned);
            ctx.run_id = header_value(req, "x-relayna-run-id").map(ToOwned::to_owned);
        }

        traffic_step(ctx, "authentication");
        ctx.relayna_key_header = auth.config.relayna_key_header.clone();
        let now = Timestamp::now();
        let authorization = header_value(req, "authorization");
        if matched.route == Route::LiteLlmPassthrough && ctx.litellm_passthrough {
            let settings = match self.store.litellm_passthrough_settings().await {
                Ok(settings) => settings,
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            };
            if settings.authentication_mode
                == gateway_core::LiteLlmAuthenticationMode::LitellmBearer
            {
                if !settings.allows(&req.method, req.uri.path())
                    || matches!(
                        settings.sensitive_exposure_for_path(req.uri.path()),
                        Some(gateway_core::LiteLlmSensitiveRouteExposure::OperatorOnly)
                    )
                {
                    respond_error(session, GatewayError::PolicyDenied, ctx).await?;
                    return Ok(true);
                }
                if ctx.access.authentication_profiles.is_some()
                    || ctx.access.entra.is_some()
                    || (!ctx.access.skip_entra
                        && (auth.entra_enabled() || auth.config.unverified_bearer_enabled))
                {
                    respond_error(session, GatewayError::LiteLlmAuthenticationConflict, ctx)
                        .await?;
                    return Ok(true);
                }
                let credential = if req.headers.get_all("authorization").iter().count() > 1
                    || req.headers.contains_key(&auth.config.relayna_key_header)
                    || req.headers.contains_key("x-apigee-entra-identity")
                    || req.headers.contains_key("x-apigee-entra-signature")
                {
                    Err(GatewayError::MalformedAuthorization)
                } else {
                    litellm_bearer_credential(authorization)
                };
                let credential = match credential {
                    Ok(credential) => credential,
                    Err(error) => {
                        gateway_telemetry::record_auth_failure(error.code());
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                };
                if let Err(error) = self
                    .configure_litellm_upstream_with_credential(ctx, credential)
                    .await
                {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
                ctx.direct_litellm_passthrough = true;
                ctx.route_match = Some(matched);
                return Ok(false);
            }
        }
        let mut profile_key = None;
        let mut endpoint_policy = ctx.access.entra.clone();
        if let Some(profiles) = &ctx.access.authentication_profiles {
            if let Err(error) = profiles.validate(ctx.access.accessa.is_some()) {
                respond_error(session, error, ctx).await?;
                return Ok(true);
            }
            ctx.traffic.diagnostics.authentication_profile =
                Some(gateway_core::traffic::AuthenticationProfileDiagnostics {
                    revision: profiles.revision,
                    binding_source: "route_key_assignment".into(),
                    outcome: "credential_pending".into(),
                    ..Default::default()
                });
            let dedicated = header_value(req, &auth.config.relayna_key_header);
            let result = if req.headers.get_all("authorization").iter().count() > 1
                || req
                    .headers
                    .get_all(&auth.config.relayna_key_header)
                    .iter()
                    .count()
                    > 1
                || (dedicated.is_some() && authorization_has_relayna_key(authorization))
            {
                Err(GatewayError::MalformedAuthorization)
            } else if dedicated.is_some() {
                Authenticator::new(self.store.clone())
                    .authenticate_raw_key(dedicated, Timestamp::now())
                    .await
            } else {
                Authenticator::new(self.store.clone())
                    .authenticate_authorization(authorization, Timestamp::now())
                    .await
            };
            let key = match result {
                Ok(key) => key,
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            };
            ctx.key = Some(key.clone());
            let diagnostic = ctx
                .traffic
                .diagnostics
                .authentication_profile
                .as_mut()
                .unwrap();
            diagnostic.outcome = "selection_pending".into();
            let profile = match profiles.select(key.key_id) {
                Ok(profile) => profile,
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            };
            diagnostic.id = Some(profile.id.clone());
            diagnostic.name = Some(profile.name.clone());
            diagnostic.authentication_type = Some(profile.authentication_type().into());
            diagnostic.outcome = "identity_pending".into();
            if profile.entra().is_none() {
                // Key-only accepts one key form, never extra JWT/Apigee credentials.
                if (dedicated.is_some() && authorization.is_some())
                    || header_value(req, "x-apigee-entra-identity").is_some()
                    || header_value(req, "x-apigee-entra-signature").is_some()
                {
                    respond_error(session, GatewayError::MalformedAuthorization, ctx).await?;
                    return Ok(true);
                }
                diagnostic.outcome = "entra_not_required".into();
            }
            endpoint_policy = profile.entra().cloned();
            profile_key = Some(key);
        }
        if let Some(endpoint) = endpoint_policy.as_ref() {
            ctx.traffic.diagnostics.entra =
                Some(gateway_core::traffic::EntraDiagnostics::endpoint(
                    endpoint,
                    auth.config
                        .entra_auth
                        .as_ref()
                        .map(|config| config.audience.as_str()),
                ));
            match self
                .verify_endpoint_identity(req, now, &auth, &ctx.request_id, endpoint)
                .await
            {
                Ok(identity) => {
                    if ctx.access.relayna_bridge.is_some() {
                        ctx.traffic.diagnostics.entra = None;
                    } else {
                        ctx.traffic
                            .diagnostics
                            .entra
                            .as_mut()
                            .unwrap()
                            .verified(&identity);
                    }
                    ctx.entra_identity = Some(identity);
                    if let Some(profile) = &mut ctx.traffic.diagnostics.authentication_profile {
                        profile.outcome = "verified".into();
                    }
                }
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            }
        }
        if let Err(error) = accessa_runtime::forwarded_user_token(
            req,
            &ctx.access,
            ctx.entra_identity.as_ref(),
            &ctx.relayna_key_header,
        ) {
            respond_error(session, error, ctx).await?;
            return Ok(true);
        }
        if ctx.access.authentication_profiles.is_none()
            && !ctx.socket
            && ctx.litellm_passthrough
            && matched.route == Route::LiteLlmPassthrough
        {
            match self.store.litellm_passthrough_settings().await {
                Ok(settings)
                    if settings
                        .trusted_ingress_passthrough_path_allowed(&req.method, req.uri.path()) =>
                {
                    if let Err(error) = self.configure_litellm_upstream(ctx, None).await {
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                    ctx.trusted_ingress_passthrough = true;
                    ctx.route_match = Some(matched);
                    return Ok(false);
                }
                Ok(_) => {}
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            }
        }
        if matched.provider == Provider::LiteLlm
            && ctx.pinned_litellm.is_none()
            && gateway_core::is_litellm_canonical_route(matched.route)
        {
            match self.route_mode(matched.route).await {
                Ok(OpenAiRouteMode::DirectLiteLlmPassthrough)
                    if ctx.access.authentication_profiles.is_none()
                        && ctx.access.entra.is_none()
                        && !authorization_has_relayna_key(authorization)
                        && (!ctx.access.skip_entra
                            || header_value(req, &auth.config.relayna_key_header).is_none()) =>
                {
                    if let Err(error) = self
                        .ensure_litellm_canonical_route_enabled(matched.route)
                        .await
                    {
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                    let credential = match if ctx.socket
                        && (req.headers.get_all("authorization").iter().count() > 1
                            || req.headers.contains_key(&auth.config.relayna_key_header)
                            || req.headers.contains_key("x-apigee-entra-identity")
                            || req.headers.contains_key("x-apigee-entra-signature"))
                    {
                        Err(GatewayError::MalformedAuthorization)
                    } else {
                        litellm_bearer_credential(authorization)
                    } {
                        Ok(credential) => credential,
                        Err(error) => {
                            gateway_telemetry::record_auth_failure(error.code());
                            respond_error(session, error, ctx).await?;
                            return Ok(true);
                        }
                    };
                    if let Err(error) = self
                        .configure_litellm_upstream_with_credential(ctx, credential)
                        .await
                    {
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                    ctx.litellm_passthrough = true;
                    ctx.direct_litellm_passthrough = true;
                    ctx.route_match = Some(matched);
                    return Ok(false);
                }
                Ok(OpenAiRouteMode::DirectLiteLlmPassthrough) => {}
                Ok(OpenAiRouteMode::ManagedByGateway) => {}
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            }
        }
        // A stored credential is only available to an explicitly managed owner.
        if ctx.socket && matched.provider == Provider::LiteLlm && ctx.managed.is_none() {
            respond_error(session, GatewayError::UnsupportedRoute, ctx).await?;
            return Ok(true);
        }
        let key_result = if let Some(key) = profile_key {
            Ok(key)
        } else if ctx.access.entra.is_some() {
            Authenticator::new(self.store.clone())
                .authenticate_raw_key(
                    header_value(req, &auth.config.relayna_key_header),
                    Timestamp::now(),
                )
                .await
        } else if ctx.access.skip_entra {
            // Dedicated key header is accepted consistently; never treat a JWT as a key.
            if let Some(key) = header_value(req, &auth.config.relayna_key_header) {
                Authenticator::new(self.store.clone())
                    .authenticate_raw_key(Some(key), Timestamp::now())
                    .await
            } else {
                Authenticator::new(self.store.clone())
                    .authenticate_authorization(authorization, Timestamp::now())
                    .await
            }
        } else if auth.config.unverified_bearer_enabled {
            match require_unverified_bearer(authorization) {
                Ok(()) => {
                    Authenticator::new(self.store.clone())
                        .authenticate_raw_key(
                            header_value(req, &auth.config.relayna_key_header),
                            Timestamp::now(),
                        )
                        .await
                }
                Err(error) => Err(error),
            }
        } else if auth.entra_enabled() {
            ctx.traffic.diagnostics.entra = Some(gateway_core::traffic::EntraDiagnostics {
                policy_source: "gateway".into(),
                verification: "pending".into(),
                ..Default::default()
            });
            match self
                .verify_entra_request(req, now, &auth, &ctx.request_id)
                .await
            {
                Ok(identity) => {
                    ctx.traffic
                        .diagnostics
                        .entra
                        .as_mut()
                        .unwrap()
                        .verified(&identity);
                    ctx.entra_identity = Some(identity);
                    gateway_telemetry::phase_span("gateway.auth.entra", &ctx.request_id)
                        .in_scope(|| tracing::info!("Entra identity authenticated"));
                }
                Err(error) => {
                    gateway_telemetry::record_auth_failure(error.code());
                    respond_error(session, error, ctx).await?;
                    return Ok(true);
                }
            }
            Authenticator::new(self.store.clone())
                .authenticate_raw_key(
                    header_value(req, &auth.config.relayna_key_header),
                    Timestamp::now(),
                )
                .await
        } else {
            Authenticator::new(self.store.clone())
                .authenticate_authorization(authorization, Timestamp::now())
                .await
        };
        match key_result {
            Ok(key) => {
                match request_customer_id(&req.headers, &ctx.relayna_key_header) {
                    Ok(customer_id) => ctx.customer_id = customer_id,
                    Err(error) => {
                        ctx.key = Some(key);
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                }
                if governed_batch_lifecycle_denied(&req.method, req.uri.path()) {
                    ctx.key = Some(key);
                    respond_error(session, GatewayError::PolicyDenied, ctx).await?;
                    return Ok(true);
                }
                if ctx.entra_identity.is_some() {
                    gateway_telemetry::authorization_debug(
                        "request_plane",
                        "relayna_virtual_key",
                        "accepted",
                        "virtual_key_authenticated",
                        Some(&ctx.request_id),
                        serde_json::json!({
                            "key_prefix": key.key_prefix,
                            "identity": ctx.entra_identity.as_ref().map(authorization_debug_identity),
                        }),
                    );
                }
                gateway_telemetry::phase_span("gateway.auth.verify", &ctx.request_id)
                    .in_scope(|| tracing::info!("virtual key authenticated"));
                ctx.key = Some(key.clone());
                if ctx.access.relayna_bridge.is_some() {
                    if let Err(error) = bridge::authorize(
                        ctx,
                        matched.service_name.as_deref().expect("task registration"),
                    ) {
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                }
                traffic_step(ctx, "configuration");
                match self.store.list_guardrail_definitions().await {
                    Ok(definitions) => ctx.guardrail_definitions = definitions,
                    Err(error) => {
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                }
                if !sensitive_litellm_passthrough_authorized(
                    ctx.service_litellm_exposure,
                    ctx.entra_identity.as_ref(),
                ) {
                    respond_error(session, GatewayError::InsufficientEntraAuthorization, ctx)
                        .await?;
                    return Ok(true);
                }
                if let Some(service_name) = matched.service_name.as_deref() {
                    if ctx.service_upstream.is_some() {
                        ctx.route_match = Some(matched);
                        ctx.key = Some(key);
                        return Ok(false);
                    }
                    let registration = match self.store.service_registration(service_name).await {
                        Ok(Some(registration)) => registration,
                        Ok(None) => {
                            respond_error(session, GatewayError::MissingService, ctx).await?;
                            return Ok(true);
                        }
                        Err(error) => {
                            respond_error(session, error, ctx).await?;
                            return Ok(true);
                        }
                    };
                    if !registration
                        .allowed_methods
                        .iter()
                        .any(|method| method.eq_ignore_ascii_case(req.method.as_str()))
                    {
                        respond_error(session, GatewayError::UnsupportedRoute, ctx).await?;
                        return Ok(true);
                    }
                    let upstream = match self
                        .service_upstream(&registration, &req.method, &req.uri, ctx)
                        .await
                    {
                        Ok(upstream) => upstream,
                        Err(error) => {
                            respond_error(session, error, ctx).await?;
                            return Ok(true);
                        }
                    };
                    apply_service_registration_runtime_limits(
                        &mut matched,
                        registration.timeout_ms,
                        registration.max_body_bytes,
                    )?;
                    configure_service_pricing_context(
                        ctx,
                        &registration,
                        &req.method,
                        req.uri.path(),
                    );
                    matched.estimated_cost_usd = registration.estimated_cost_usd;
                    ctx.service_route_pattern = Some(registration.route_pattern);
                    ctx.service_upstream = Some(upstream);
                }
                if matched.provider == Provider::LiteLlm
                    && ctx.pinned_litellm.is_none()
                    && gateway_core::is_litellm_canonical_route(matched.route)
                {
                    match self.route_mode(matched.route).await {
                        Ok(OpenAiRouteMode::DirectLiteLlmPassthrough) => {
                            ctx.litellm_passthrough = true;
                        }
                        Ok(OpenAiRouteMode::ManagedByGateway) => {}
                        Err(error) => {
                            respond_error(session, error, ctx).await?;
                            return Ok(true);
                        }
                    }
                }
                if ctx.litellm_passthrough && matched.route == Route::LiteLlmPassthrough {
                    match self.store.litellm_passthrough_settings().await {
                        Ok(settings) => {
                            if !sensitive_litellm_passthrough_authorized(
                                settings.sensitive_exposure_for_path(req.uri.path()),
                                ctx.entra_identity.as_ref(),
                            ) {
                                respond_error(
                                    session,
                                    GatewayError::InsufficientEntraAuthorization,
                                    ctx,
                                )
                                .await?;
                                return Ok(true);
                            }
                        }
                        Err(error) => {
                            respond_error(session, error, ctx).await?;
                            return Ok(true);
                        }
                    }
                }
                if matched.provider == Provider::LiteLlm {
                    if let Err(error) = self.configure_litellm_upstream(ctx, Some(&key)).await {
                        respond_error(session, error, ctx).await?;
                        return Ok(true);
                    }
                }
                ctx.route_match = Some(matched);
                ctx.key = Some(key);
                Ok(false)
            }
            Err(error) => {
                if ctx.entra_identity.is_some() {
                    gateway_telemetry::authorization_debug(
                        "request_plane",
                        "relayna_virtual_key",
                        "rejected",
                        "virtual_key_authentication_failed",
                        Some(&ctx.request_id),
                        serde_json::json!({
                            "public_error_code": error.code(),
                            "identity": ctx.entra_identity.as_ref().map(authorization_debug_identity),
                        }),
                    );
                }
                gateway_telemetry::record_auth_failure(error.code());
                respond_error(session, error, ctx).await?;
                Ok(true)
            }
        }
    }

    async fn request_body_filter(
        &self,
        session: &mut Session,
        body: &mut Option<Bytes>,
        end_of_stream: bool,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()>
    where
        Self::CTX: Send + Sync,
    {
        if let Some(reservation) = &ctx.upload_slot {
            if reservation.expired() {
                ctx.guardrail_error = Some(GatewayError::GatewayOverloaded);
                return Err(PingoraError::new(ErrorType::InternalError));
            }
            if end_of_stream || body.as_ref().is_some_and(|chunk| !chunk.is_empty()) {
                if let Some(original) = ctx.original_upload_read_timeout.take() {
                    session.set_read_timeout(original);
                }
            }
        }
        if end_of_stream && body.as_ref().is_none_or(Bytes::is_empty) {
            // A chunked upload can prove empty only at EOF.
            ctx.upload_slot.take();
        }
        if ctx.socket {
            if let Some(frames) = &mut ctx.socket_request_frames {
                if Timestamp::now().unix_timestamp() >= ctx.socket_expires_at {
                    ctx.traffic.fail("gateway", "websocket_session_expired");
                    return Err(PingoraError::new(ErrorType::ConnectionClosed));
                }
                if frames
                    .decode(
                        body.as_deref().unwrap_or_default(),
                        ctx.managed.as_mut().map(|m| &mut m.downstream),
                    )
                    .is_err()
                {
                    ctx.traffic.fail("gateway", "websocket_frame_rejected");
                    return Err(PingoraError::new(ErrorType::ConnectionClosed));
                }
            }
            websocket_activity(ctx, false, body.as_ref().map_or(0, Bytes::len));
            if ctx.managed.is_some() {
                if let Err(error) = self.managed_request(ctx, body).await {
                    *body = None;
                    self.rejected_turn(ctx, &error);
                    ctx.traffic.fail("gateway", error.code());
                    return Err(PingoraError::new(ErrorType::ConnectionClosed));
                }
            }
            return Ok(());
        }
        if ctx.guardrail_error.is_some() {
            *body = Some(Bytes::new());
            return Err(PingoraError::new(ErrorType::InternalError));
        }
        self.start_capture(ctx, session);
        ctx.body_prefix
            .observe(body.as_deref().unwrap_or_default(), end_of_stream);
        if let Some(chunk) = body.as_ref() {
            ctx.body_bytes_seen = ctx.body_bytes_seen.saturating_add(chunk.len());
            if let Some(matched) = &ctx.route_match {
                if ctx.body_bytes_seen > matched.max_body_bytes {
                    let error = GatewayError::RequestBodyTooLarge;
                    ctx.guardrail_error = Some(error.clone());
                    *body = Some(Bytes::new());
                    respond_error(session, error, ctx).await?;
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
            }
            if let Some(policy) = &ctx.policy {
                if let Err(error) = evaluate_policy_limits(
                    policy,
                    Timestamp::now(),
                    i64::try_from(ctx.body_bytes_seen).ok(),
                    None,
                    None,
                    None,
                    None,
                ) {
                    ctx.guardrail_error = Some(error.clone());
                    *body = Some(Bytes::new());
                    respond_error(session, error, ctx).await?;
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
            }
        }
        if (ctx.litellm_passthrough && ctx.direct_litellm_passthrough)
            || managed_service_request_can_stream(ctx)
            || (ctx.budget_reserved && ctx.body_bytes_seen == 0 && end_of_stream)
            || ctx.request_rewriter.is_none()
        {
            if let Some(capture) = &mut ctx.capture {
                capture.request(body.as_deref().unwrap_or_default(), end_of_stream);
            }
            return Ok(());
        }
        let rewriter = ctx.request_rewriter.as_mut().expect("checked above");

        let chunk_len = body.as_ref().map_or(0, Bytes::len);
        if chunk_len > 0 {
            if ctx.request_body_lease.is_none() {
                let lease = ctx
                    .upload_slot
                    .take()
                    .map(|slot| slot.into_slot())
                    .transpose()
                    .and_then(|slot| {
                        self.config
                            .body_admission
                            .acquire_with_slot(rewriter.expected_length(), slot)
                    });
                match lease {
                    Ok(lease) => ctx.request_body_lease = Some(lease),
                    Err(error) => {
                        ctx.guardrail_error = Some(error.clone());
                        *body = Some(Bytes::new());
                        respond_error(session, error, ctx).await?;
                        return Err(PingoraError::new(ErrorType::InternalError));
                    }
                }
            }
            if let Some(lease) = ctx.request_body_lease.as_mut() {
                let reservation = rewriter.next_capacity(chunk_len).and_then(|capacity| {
                    lease.prepare_buffer(
                        rewriter.buffered_len().saturating_add(chunk_len),
                        capacity,
                    )?;
                    lease.try_reserve(chunk_len)
                });
                if let Err(error) = reservation {
                    drop(rewriter.take_buffer());
                    ctx.request_body_lease.take();
                    ctx.guardrail_error = Some(error.clone());
                    *body = Some(Bytes::new());
                    respond_error(session, error, ctx).await?;
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
                if let Some(remaining) = lease.upload_remaining() {
                    if remaining.is_zero() {
                        gateway_telemetry::record_body_admission_rejection("upload_timeout");
                        drop(rewriter.take_buffer());
                        ctx.request_body_lease.take();
                        ctx.guardrail_error = Some(GatewayError::GatewayOverloaded);
                        *body = Some(Bytes::new());
                        respond_error(session, GatewayError::GatewayOverloaded, ctx).await?;
                        return Err(PingoraError::new(ErrorType::InternalError));
                    }
                    let original = *ctx
                        .original_upload_read_timeout
                        .get_or_insert_with(|| session.get_read_timeout());
                    let timeout = original.map_or(remaining, |old| old.min(remaining));
                    session.set_read_timeout(Some(timeout));
                }
            }
        }
        if let Err(error) = rewriter.append_chunk(body.as_ref()) {
            drop(rewriter.take_buffer());
            ctx.request_body_lease.take();
            ctx.guardrail_error = Some(error);
            *body = Some(Bytes::new());
            return Err(PingoraError::new(ErrorType::InternalError));
        }
        if let Some(lease) = ctx.request_body_lease.as_mut() {
            if let Err(error) = lease.prepare_buffer(rewriter.buffered_len(), rewriter.capacity()) {
                drop(rewriter.take_buffer());
                ctx.request_body_lease.take();
                ctx.guardrail_error = Some(error.clone());
                *body = Some(Bytes::new());
                respond_error(session, error, ctx).await?;
                return Err(PingoraError::new(ErrorType::InternalError));
            }
        }
        *body = Some(Bytes::new());
        if !end_of_stream {
            return Ok(());
        }
        if let Some(original) = ctx.original_upload_read_timeout.take() {
            session.set_read_timeout(original);
        }

        if let Some(lease) = ctx.request_body_lease.as_mut() {
            if let Err(error) = lease.begin_processing() {
                drop(rewriter.take_buffer());
                ctx.request_body_lease.take();
                ctx.guardrail_error = Some(error.clone());
                respond_error(session, error, ctx).await?;
                return Err(PingoraError::new(ErrorType::InternalError));
            }
        }

        let mut raw_body = rewriter.take_buffer();
        match bridge::check_body(ctx, &raw_body) {
            Ok(id) => ctx.validated_submission_id = id,
            Err(error) => {
                ctx.guardrail_error = Some(error.clone());
                respond_error(session, error, ctx).await?;
                return Err(PingoraError::new(ErrorType::InternalError));
            }
        }
        if let Some(TaskOperation::Interact { target, .. }) = &mut ctx.task_operation {
            match task_api::InteractionTarget::for_service(&raw_body, &ctx.access) {
                Ok(parsed) => *target = Some(parsed),
                Err(error) => {
                    drop(raw_body);
                    ctx.guardrail_error = Some(error.clone());
                    respond_error(session, error, ctx).await?;
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
            }
        }
        if let Some((binding, _)) = &ctx.foundry {
            raw_body = match binding.prepare_request_body(std::borrow::Cow::Owned(raw_body)) {
                Ok(body) => body,
                Err(error) => {
                    ctx.guardrail_error = Some(error);
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
            };
        }
        let mut pricing_selector = None;
        if !ctx.service_pricing_rules.is_empty() {
            let max_body_bytes = ctx
                .route_match
                .as_ref()
                .map(|matched| matched.max_body_bytes)
                .unwrap_or(raw_body.len());
            pricing_selector = service_pricing_selector(
                &raw_body,
                ctx.request_content_type.as_deref(),
                max_body_bytes,
            )
            .await;
        }
        // Apply the complete original selector before policy cost checks.
        resolve_service_cost_for_ctx(ctx, pricing_selector.as_ref());
        let mut analyzed = if ctx.route == Some(Route::LiteLlmAudioTranscriptions) {
            CompleteRequestBody {
                generation: audio_transcription_analysis(
                    &raw_body,
                    ctx.request_content_type.as_deref(),
                )
                .await,
                bytes: Bytes::from(raw_body),
                policy_resolved: false,
                tokens: std::sync::OnceLock::new(),
            }
        } else {
            CompleteRequestBody::new(Bytes::from(raw_body))
        };
        if let Err(error) = retain_request_metadata_workspace(ctx, &analyzed) {
            ctx.guardrail_error = Some(error.clone());
            respond_error(session, error, ctx).await?;
            return Err(PingoraError::new(ErrorType::InternalError));
        }
        let raw_body = &analyzed.bytes;
        let analysis = &analyzed.generation;
        let wildcard_delegation = ctx.litellm_passthrough
            && ctx.route == Some(Route::LiteLlmPassthrough)
            && ctx.access.authentication_profiles.is_none();
        if wildcard_delegation
            && analysis.is_none()
            && serde_json::from_slice::<serde_json::Value>(raw_body)
                .is_ok_and(|value| value.is_object())
        {
            // Duplicate or malformed selectors must not become model=None and
            // escape a model-scoped cap while upstream uses their last value.
            ctx.guardrail_error = Some(GatewayError::PolicyDenied);
            respond_error(session, GatewayError::PolicyDenied, ctx).await?;
            return Err(PingoraError::new(ErrorType::InternalError));
        }
        let mut features = analysis
            .as_ref()
            .map(|analysis| analysis.features.clone())
            .unwrap_or_default();
        if let Some(key) = ctx.key.as_ref() {
            let mut matched = ctx.route_match.clone().expect("route resolved");
            if ctx.fallback_count > 0 {
                matched.provider = Provider::LiteLlm;
            }
            match self
                .effective_complete_policy(
                    key,
                    &matched,
                    ctx.foundry.is_some() || ctx.provider_managed_service,
                    &analyzed,
                )
                .await
            {
                Ok(effective) => {
                    apply_registered_service_identity(&mut features, &matched, ctx);
                    let admission = ctx
                        .request_body_lease
                        .as_mut()
                        .map_or(Ok(()), BodyAdmissionLease::begin_processing)
                        .and_then(|()| {
                            if wildcard_delegation {
                                // Select body-specified model layers even on delegated
                                // formats, then fail closed if their cap cannot be enforced.
                                gateway_core::policies::enforce_output_token_limit(
                                    &effective.policy,
                                    matched.route,
                                    raw_body,
                                )
                            } else {
                                check_complete_request_policy(
                                    &effective.policy,
                                    &matched,
                                    &analyzed,
                                    &features,
                                )
                            }
                        })
                        .and_then(|()| retain_request_metadata_workspace(ctx, &analyzed));
                    if let Err(error) = admission {
                        ctx.guardrail_error = Some(error.clone());
                        respond_error(session, error, ctx).await?;
                        return Err(PingoraError::new(ErrorType::InternalError));
                    }
                    // Keep the selected policy available to diagnostics on every
                    // error path. A rewrite constructs a new, unresolved body.
                    ctx.policy = Some(effective.policy);
                    analyzed.policy_resolved = true;
                    ctx.guardrail_policy = effective.guardrail_policy;
                }
                Err(error) => {
                    ctx.guardrail_error = Some(error);
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
            }
        }
        // Relayna-key canonical passthrough still enforces body-selected policy,
        // rate limits and budgets, while retaining its released no-rewrite mode.
        if ctx.litellm_passthrough {
            if ctx.foundry.is_some() {
                ctx.body_prefix = RequestPrefix::complete(raw_body);
            }
            if wildcard_delegation {
                *body = Some(analyzed.bytes);
            } else {
                self.admit_complete_body(session, body, ctx, analyzed)
                    .await?;
            }
            return bind_request_body_admission(body, ctx);
        }
        let client_requested = match extract_client_guardrails_value(
            analysis
                .as_ref()
                .and_then(|analysis| analysis.client_guardrails.as_ref()),
        ) {
            Ok(client_requested) => client_requested,
            Err(error) => {
                ctx.guardrail_error = Some(error);
                return Err(PingoraError::new(ErrorType::InternalError));
            }
        };
        let resolve_plan = |mode, client_requested_guardrails| {
            resolve_guardrail_plan(GuardrailPlanRequest {
                mode,
                definitions: ctx.guardrail_definitions.clone(),
                policies: GuardrailPolicySet {
                    key_policy: ctx.guardrail_policy.clone(),
                    ..GuardrailPolicySet::default()
                },
                client_requested_guardrails,
            })
        };
        let plan = match resolve_plan(GuardrailMode::PreCall, client_requested.clone()) {
            Ok(plan) => plan,
            Err(error) => {
                ctx.guardrail_error = Some(error);
                return Err(PingoraError::new(ErrorType::InternalError));
            }
        };
        let post_call_plan = match resolve_plan(GuardrailMode::PostCall, client_requested.clone()) {
            Ok(plan) => plan,
            Err(error) => {
                ctx.guardrail_error = Some(error);
                return Err(PingoraError::new(ErrorType::InternalError));
            }
        };
        let response_plan = if features.stream {
            match resolve_plan(GuardrailMode::DuringCall, client_requested) {
                Ok(during_call_plan) => {
                    if !guardrail_plan_names_match(&post_call_plan, &during_call_plan) {
                        ctx.guardrail_error = Some(GatewayError::GuardrailUnavailable);
                        return Err(PingoraError::new(ErrorType::InternalError));
                    }
                    during_call_plan
                }
                Err(error) => {
                    ctx.guardrail_error = Some(error);
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
            }
        } else {
            post_call_plan
        };

        if plan.entries.is_empty() && response_plan.entries.is_empty() {
            if ctx.foundry.is_some() {
                ctx.body_prefix = RequestPrefix::complete(raw_body);
            }
            resolve_service_cost_for_ctx(ctx, pricing_selector.as_ref());
            self.admit_complete_body(session, body, ctx, analyzed)
                .await?;
            return bind_request_body_admission(body, ctx);
        }

        if let Err(error) = ctx
            .request_body_lease
            .as_mut()
            .map_or(Ok(()), BodyAdmissionLease::begin_processing)
        {
            ctx.guardrail_error = Some(error.clone());
            respond_error(session, error, ctx).await?;
            return Err(PingoraError::new(ErrorType::InternalError));
        }
        let mut request_json = match serde_json::from_slice::<serde_json::Value>(raw_body) {
            Ok(value) => value,
            Err(_) => {
                resolve_service_cost_for_ctx(ctx, pricing_selector.as_ref());
                self.admit_complete_body(session, body, ctx, analyzed)
                    .await?;
                return bind_request_body_admission(body, ctx);
            }
        };
        // The JSON tree owns its data. Release the original allocation before
        // executing guardrails, keeping its admission lease through serialization.
        drop(analyzed);
        strip_client_guardrails(&mut request_json);
        let result = (|| {
            let key = ctx.key.as_ref().ok_or(GatewayError::MissingAuthorization)?;
            let context = ctx
                .guardrail_context
                .clone()
                .unwrap_or_else(|| GuardrailContext {
                    request_id: ctx.request_id.clone(),
                    key_id: Some(key.key_id),
                    project_id: key.project_id,
                    route: ctx.route,
                    provider: ctx.route_match.as_ref().map(|matched| matched.provider),
                    model: features.model.clone(),
                    ..GuardrailContext::default()
                });
            let executor = guardrail_executor_for_definitions(&ctx.guardrail_definitions);
            let execution = executor.execute(
                &plan,
                GuardrailMode::PreCall,
                context,
                Some(request_json),
                None,
            )?;
            let events = execution_events_from_records(
                &execution.context,
                &execution.records,
                Timestamp::now(),
            );
            let rewritten = crate::body_rewrite::serialize_with_admission(
                &execution.request.unwrap_or(serde_json::Value::Null),
                ctx.route_match
                    .as_ref()
                    .map_or(usize::MAX, |matched| matched.max_body_bytes),
                ctx.request_body_lease.as_mut(),
                GatewayError::RequestBodyTooLarge,
            )?;
            Ok((rewritten, execution.context, events))
        })();

        let (rewritten, guardrail_context, guardrail_events) = match result {
            Ok(rewritten) => rewritten,
            Err(error) => {
                ctx.guardrail_error = Some(error);
                *body = Some(Bytes::new());
                return Err(PingoraError::new(ErrorType::InternalError));
            }
        };
        ctx.body_prefix = RequestPrefix::complete(&rewritten);
        *body = Some(Bytes::from(rewritten));
        ctx.pre_guardrail_plan = Some(plan);
        if features.stream {
            ctx.during_guardrail_plan = Some(response_plan);
        } else {
            ctx.post_guardrail_plan = Some(response_plan);
        }
        ctx.guardrail_context = Some(guardrail_context);
        ctx.guardrail_events.extend(guardrail_events);
        resolve_service_cost_for_ctx(ctx, pricing_selector.as_ref());
        let analyzed = CompleteRequestBody::new(body.take().unwrap_or_default());
        self.admit_complete_body(session, body, ctx, analyzed)
            .await?;
        bind_request_body_admission(body, ctx)
    }

    async fn proxy_upstream_filter(
        &self,
        session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<bool>
    where
        Self::CTX: Send + Sync,
    {
        let Some(mut matched) = ctx.route_match.clone() else {
            respond_error(session, GatewayError::UnsupportedRoute, ctx).await?;
            return Ok(false);
        };
        let route = matched.route;
        if self.upstream_for(ctx).is_none() {
            respond_error(session, GatewayError::InvalidConfiguration, ctx).await?;
            return Ok(false);
        }
        if ctx.socket && ctx.access.accessa.is_none() {
            match self.admit_websocket(session, ctx).await {
                Ok(()) => return Ok(true),
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(false);
                }
            }
        }
        if ctx.trusted_ingress_passthrough {
            gateway_telemetry::record_provider_selection();
            return Ok(true);
        }
        if ctx.direct_litellm_passthrough && gateway_core::is_litellm_canonical_route(route) {
            if let Err(error) = self.ensure_litellm_canonical_route_enabled(route).await {
                respond_error(session, error, ctx).await?;
                return Ok(false);
            }
            gateway_telemetry::record_provider_selection();
            return Ok(true);
        }
        if ctx.direct_litellm_passthrough {
            gateway_telemetry::record_provider_selection();
            return Ok(true);
        }
        let Some(key) = ctx.key.clone() else {
            respond_error(session, GatewayError::MissingAuthorization, ctx).await?;
            return Ok(false);
        };
        if let Some(error) = ctx.guardrail_error.clone() {
            self.record_terminal_usage(ctx, &key, route, &error, Timestamp::now())
                .await;
            respond_error(session, error, ctx).await?;
            return Ok(false);
        }
        if ctx.access.accessa.is_some() {
            match self.admit_accessa_connection(ctx, &key).await {
                Ok(()) => return Ok(true),
                Err(error) => {
                    respond_error(session, error, ctx).await?;
                    return Ok(false);
                }
            }
        }
        // Body selectors are unavailable at this stage. Prepare the fixed-cost
        // ceiling; buffered requests admit only after their final body is known.
        prepare_service_cost_for_ctx(ctx);
        if let Some(updated) = ctx.route_match.clone() {
            matched = updated;
        }

        let now = Timestamp::now();
        let body_empty = session.as_mut().is_body_empty();
        if ctx
            .foundry
            .as_ref()
            .is_some_and(|(binding, _)| binding.is_decision())
            && (body_empty
                || !ctx
                    .request_content_type
                    .as_deref()
                    .is_some_and(is_json_content_type))
        {
            respond_error(session, GatewayError::InvalidFoundryRequest, ctx).await?;
            return Ok(false);
        }
        if (ctx.global_task.is_some() || ctx.access.relayna_bridge.is_some())
            && matches!(
                ctx.task_operation,
                Some(TaskOperation::Submit | TaskOperation::Mcp(_))
            )
            && (body_empty
                || !ctx
                    .request_content_type
                    .as_deref()
                    .is_some_and(is_json_content_type))
        {
            respond_error(session, GatewayError::InvalidTaskSubmission, ctx).await?;
            return Ok(false);
        }
        if body_empty {
            resolve_service_cost_for_ctx(ctx, None);
            if let Some(updated) = ctx.route_match.clone() {
                matched = updated;
            }
        }
        if let Err(error) = self.ensure_litellm_canonical_route_enabled(route).await {
            self.record_terminal_usage(ctx, &key, route, &error, now)
                .await;
            respond_error(session, error, ctx).await?;
            return Ok(false);
        }
        if ctx.access.authentication_profiles.is_none()
            && bypass_gateway_governance_for_passthrough(route, ctx.litellm_passthrough)
        {
            // Wildcard formats have no enforceable generation-limit contract.
            // Preserve delegation only when no effective output cap is set.
            let admission = self
                .store
                .effective_policy_for_context(key.key_id, key.project_id, None, Some(route), None)
                .await
                .and_then(|effective| {
                    gateway_core::policies::enforce_output_token_limit(
                        &effective.policy,
                        route,
                        b"",
                    )
                });
            if let Err(error) = admission {
                self.record_terminal_usage(ctx, &key, route, &error, now)
                    .await;
                respond_error(session, error, ctx).await?;
                return Ok(false);
            }
            gateway_telemetry::record_provider_selection();
            return Ok(true);
        }

        // Pingora runs this header check before body filtering and upstream
        // retries. Complete-body policy checks use the exact analyzed bytes.
        let mut features = extract_generation_features(&ctx.body_prefix.pending);
        apply_registered_service_identity(&mut features, &matched, ctx);
        ctx.is_streaming = features.stream;
        traffic_step(ctx, "policy");
        let effective_policy = match self
            .request_policy(
                &key,
                &matched,
                ctx.foundry.is_some() || ctx.provider_managed_service,
                features.model.clone(),
            )
            .await
        {
            Ok(policy) => policy,
            Err(error) => {
                self.record_terminal_usage(ctx, &key, route, &error, now)
                    .await;
                respond_error(session, error, ctx).await?;
                return Ok(false);
            }
        };
        let policy = effective_policy.policy;
        ctx.guardrail_policy = effective_policy.guardrail_policy;

        let authorization =
            evaluate_policy(&policy, route, matched.provider, &features).and_then(|()| {
                if ctx.provider_managed_service
                    || (matched.service_name.is_some() && !policy.allowed_services.is_empty())
                {
                    require_service_grant(&policy, &matched)?;
                }
                if ctx.access.is_task_service() {
                    authorize_task_service(
                        &policy,
                        &matched,
                        ctx.task_operation.as_ref(),
                        body_empty,
                        ctx.request_content_type.as_deref(),
                    )
                } else {
                    Ok(())
                }
            });
        if let Err(error) = authorization {
            gateway_telemetry::record_policy_denial(route.as_str(), error.code());
            self.record_terminal_usage(ctx, &key, route, &error, now)
                .await;
            respond_error(session, error, ctx).await?;
            return Ok(false);
        }
        if matched.service_name.is_none()
            && (gateway_core::is_litellm_canonical_route(route) || route == Route::DirectOpenAi)
            && session
                .req_header()
                .headers
                .contains_key("x-relayna-task-service")
            && self.trusted_worker(session.req_header())
        {
            if let ([service], Some(header_service), Some(task_id)) = (
                policy.allowed_services.as_slice(),
                header_value(session.req_header(), "x-relayna-task-service"),
                header_value(session.req_header(), "x-relayna-task-id")
                    .filter(|id| valid_task_id(id)),
            ) {
                if service == header_service
                    && self
                        .store
                        .service_registration(service)
                        .await
                        .is_ok_and(|registration| {
                            registration.is_some_and(|service| {
                                service.enabled && service.access.is_task_service()
                            })
                        })
                {
                    ctx.task_usage_service = Some(service.clone());
                    ctx.task_id = Some(task_id.to_owned());
                    ctx.run_id = header_value(session.req_header(), "x-relayna-run-id")
                        .filter(|id| !id.is_empty() && id.len() <= 256)
                        .map(ToOwned::to_owned);
                }
            }
        }
        let estimated_tokens =
            if policy.max_input_tokens_per_request.is_some() || policy.tpm_limit.is_some() {
                estimate_generation_tokens(&ctx.body_prefix.pending)
            } else {
                0
            };
        if let Err(error) = evaluate_policy_limits(
            &policy,
            now,
            i64::try_from(ctx.body_bytes_seen).ok(),
            None,
            i32::try_from(estimated_tokens).ok(),
            None,
            (body_empty || managed_service_request_can_stream(ctx))
                .then_some(matched.estimated_cost_usd)
                .flatten(),
        ) {
            gateway_telemetry::record_policy_denial(route.as_str(), error.code());
            self.record_terminal_usage(ctx, &key, route, &error, now)
                .await;
            respond_error(session, error, ctx).await?;
            return Ok(false);
        }
        if body_empty {
            if let Err(error) = check_complete_request_policy(
                &policy,
                &matched,
                &CompleteRequestBody::new(Bytes::new()),
                &features,
            ) {
                self.record_terminal_usage(ctx, &key, route, &error, now)
                    .await;
                respond_error(session, error, ctx).await?;
                return Ok(false);
            }
        }
        ctx.policy = Some(policy.clone());

        if ctx.request_rate_count.is_none() {
            traffic_step(ctx, "rate_limit");
            // Count once before forwarding. Unresolved model policies need a
            // real bucket count even when the base policy has no RPM limit.
            let rpm_limit = policy.rpm_limit.or_else(|| {
                (!body_empty && !managed_service_request_can_stream(ctx)).then_some(i32::MAX)
            });
            match self
                .control_state
                .check_request_rate_limit(key.key_id, rpm_limit, now)
                .await
            {
                Ok(RateLimitDecision::Allowed { count }) => ctx.request_rate_count = Some(count),
                Ok(RateLimitDecision::Exceeded {
                    retry_after_seconds,
                    ..
                }) => {
                    gateway_telemetry::record_rate_limit_rejection(route.as_str(), "request");
                    let error = GatewayError::RateLimitExceeded {
                        retry_after_seconds,
                    };
                    self.record_terminal_usage(ctx, &key, route, &error, now)
                        .await;
                    respond_error(session, error, ctx).await?;
                    return Ok(false);
                }
                Err(error) => {
                    self.record_terminal_usage(ctx, &key, route, &error, now)
                        .await;
                    respond_error(session, error, ctx).await?;
                    return Ok(false);
                }
            }
        }

        // Buffered requests reserve TPM once from their complete rewritten
        // body. Only non-JSON services admitted for streaming use this stage.
        if body_empty || managed_service_request_can_stream(ctx) {
            if let Err(error) = self
                .check_tpm(
                    &mut ctx.traffic,
                    key.key_id,
                    route,
                    policy.tpm_limit,
                    estimated_tokens,
                    now,
                )
                .await
            {
                self.record_terminal_usage(ctx, &key, route, &error, now)
                    .await;
                respond_error(session, error, ctx).await?;
                return Ok(false);
            }
        }

        traffic_step(ctx, "budget");
        let budget = if body_empty || managed_service_request_can_stream(ctx) {
            self.admit_request_budget(
                key.key_id,
                &ctx.reservation_id,
                matched.estimated_cost_usd.unwrap_or(0.0),
                &policy,
                now,
            )
            .await
        } else {
            // Final model-specific policy and cost are available at body emission.
            Ok(BudgetDecision::Allowed(gateway_core::BudgetState {
                daily_spend_usd: 0.0,
                monthly_spend_usd: 0.0,
            }))
        };
        match budget {
            Ok(BudgetDecision::Allowed(_)) => {
                ctx.budget_reserved = body_empty || managed_service_request_can_stream(ctx);
                ctx.budget_reserved_at = ctx.budget_reserved.then_some(now);
                if let Some(TaskOperation::Usage(task_id)) = &ctx.task_operation {
                    let service = matched
                        .service_name
                        .as_deref()
                        .expect("authorized task service");
                    let result = tokio::time::timeout(
                        Duration::from_millis(matched.timeout_ms),
                        self.store.task_usage_for_service(service, task_id),
                    )
                    .await
                    .unwrap_or(Err(GatewayError::StoreUnavailable));
                    match result {
                        Ok(usage) => respond_task_usage(session, &ctx.request_id, &usage).await?,
                        Err(error) => respond_error(session, error, ctx).await?,
                    }
                    return Ok(false);
                }
                if matches!(ctx.task_operation, Some(TaskOperation::Output(..))) {
                    if let Err(error) = self.acquire_upstream_lease(ctx) {
                        respond_error(session, error, ctx).await?;
                        return Ok(false);
                    }
                }
                if let Some(TaskOperation::Output(task_id, output)) = &ctx.task_operation {
                    let result = async {
                        let mut lease = self
                            .config
                            .body_admission
                            .try_acquire_sized(Some(MAX_STATUS_BYTES))?;
                        lease.prepare_buffer(MAX_STATUS_BYTES, MAX_STATUS_BYTES)?;
                        lease.try_reserve(MAX_STATUS_BYTES)?;
                        lease.begin_processing()?;
                        let upstream = ctx
                            .service_upstream
                            .as_ref()
                            .ok_or(GatewayError::UpstreamConnection)?;
                        let result = task_api::fetch_output(
                            upstream,
                            Duration::from_millis(matched.timeout_ms),
                            task_id,
                            output,
                            &ctx.request_id,
                        )
                        .await?;
                        evaluate_policy_limits(
                            &policy,
                            now,
                            None,
                            i64::try_from(result.body.len()).ok(),
                            None,
                            None,
                            None,
                        )?;
                        Ok::<_, GatewayError>((result, lease))
                    }
                    .await;
                    match result {
                        Ok((result, _lease)) => {
                            respond_task_output(session, &ctx.request_id, result).await?
                        }
                        Err(error) => respond_error(session, error, ctx).await?,
                    }
                    return Ok(false);
                }
                if let Some((binding, config)) = &ctx.foundry {
                    let result = tokio::time::timeout(
                        Duration::from_millis(matched.timeout_ms),
                        self.foundry_tokens.token_for_binding(config, binding),
                    )
                    .await
                    .unwrap_or(Err(GatewayError::UpstreamTimeout));
                    match result {
                        Ok(token) => {
                            if let Some(upstream) = &mut ctx.service_upstream {
                                upstream.service_key = token;
                            }
                        }
                        Err(error) => {
                            self.record_terminal_usage(ctx, &key, route, &error, now)
                                .await;
                            respond_error(session, error, ctx).await?;
                            return Ok(false);
                        }
                    }
                }
                gateway_telemetry::record_provider_selection();
                if ctx
                    .foundry
                    .as_ref()
                    .is_some_and(|(binding, _)| binding.is_decision())
                {
                    decision::forward(self, session, ctx).await?;
                    return Ok(false);
                }
                Ok(true)
            }
            Ok(BudgetDecision::Exceeded(_)) => {
                gateway_telemetry::record_budget_rejection(route.as_str(), "spend");
                let error = GatewayError::BudgetExceeded;
                self.record_terminal_usage(ctx, &key, route, &error, now)
                    .await;
                respond_error(session, error, ctx).await?;
                Ok(false)
            }
            Err(error) => {
                self.record_terminal_usage(ctx, &key, route, &error, now)
                    .await;
                respond_error(session, error, ctx).await?;
                Ok(false)
            }
        }
    }

    async fn upstream_peer(
        &self,
        session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<Box<HttpPeer>> {
        if ctx.upload_slot.is_some()
            && ((ctx.litellm_passthrough && ctx.direct_litellm_passthrough)
                || managed_service_request_can_stream(ctx))
        {
            // Route policy is now known. Streaming bodies need no retention slot.
            ctx.upload_slot.take();
        }
        if let Err(error) = self.acquire_upstream_lease(ctx) {
            ctx.guardrail_error = Some(error);
            return Err(PingoraError::new(ErrorType::InternalError));
        }
        self.start_capture(ctx, session);
        finish_attempt_timing(ctx);
        ctx.traffic.attempts += 1;
        ctx.traffic.diagnostics.upstream_status = None;
        ctx.timing_probe = RequestTimingProbe::default();
        let Some(upstream) = self.upstream_for(ctx).cloned() else {
            ctx.guardrail_error = Some(GatewayError::UpstreamConnection);
            return Err(PingoraError::new(ErrorType::InternalError));
        };
        let started = elapsed_ms(ctx);
        if ctx.traffic.upstream_timings.len() == 32 {
            ctx.traffic.upstream_timings.remove(0);
        }
        ctx.traffic.upstream_timings.push(UpstreamTiming {
            attempt: ctx.traffic.attempts,
            provider: Some(provider_for_usage(ctx).as_str().into()),
            started_elapsed_ms: started,
            tls: upstream.tls,
            ..Default::default()
        });
        traffic_step(ctx, "upstream_resolve");
        let host = upstream.host.trim_matches(['[', ']']);
        let addr = if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            ctx.traffic.upstream_timings.last_mut().unwrap().dns_status = "ip_literal".into();
            std::net::SocketAddr::new(ip, upstream.port)
        } else {
            let dns_started = Instant::now();
            let timeout =
                Duration::from_millis(ctx.route_match.as_ref().map_or(120_000, |r| r.timeout_ms));
            let result =
                tokio::time::timeout(timeout, tokio::net::lookup_host((host, upstream.port))).await;
            let timing = ctx.traffic.upstream_timings.last_mut().unwrap();
            timing.dns_us = Some(micros(dns_started.elapsed()));
            match result {
                // Match HttpPeer::new in Pingora 0.8.0: its hostname constructor
                // also retains only the first resolved socket address.
                Ok(Ok(mut addresses)) => match addresses.next() {
                    Some(addr) => {
                        timing.dns_status = "resolved".into();
                        Ok(addr)
                    }
                    None => {
                        timing.dns_status = "failed".into();
                        Err(PingoraError::new_up(ErrorType::ConnectNoRoute))
                    }
                },
                Ok(Err(_)) => {
                    timing.dns_status = "failed".into();
                    Err(PingoraError::new_up(ErrorType::ConnectNoRoute))
                }
                Err(_) => {
                    timing.dns_status = "timeout".into();
                    Err(PingoraError::new_up(ErrorType::ConnectTimedout))
                }
            }
            .map_err(|mut error| {
                traffic_attempt_error(ctx, &error);
                error.set_retry(self.activate_provider_fallback(ctx));
                error
            })?
        };
        traffic_step(ctx, "upstream_connect");
        let mut peer = HttpPeer::new(addr, upstream.tls, upstream.sni.clone());
        let tcp_started = ctx.timing_probe.tcp_started.clone();
        peer.options.upstream_tcp_sock_tweak_hook = Some(Arc::new(move |_| {
            if let Ok(mut started) = tcp_started.lock() {
                *started = Some(SystemTime::now());
            }
            Ok(())
        }));
        if let Some(matched) = &ctx.route_match {
            let timeout = Duration::from_millis(matched.timeout_ms);
            peer.options.connection_timeout = Some(timeout);
            peer.options.total_connection_timeout = Some(timeout);
            peer.options.read_timeout = Some(timeout);
            peer.options.write_timeout = Some(timeout);
            if ctx.socket {
                let idle = Duration::from_millis(
                    ctx.access
                        .websocket
                        .as_ref()
                        .map(|settings| settings.idle_timeout_ms)
                        .or_else(|| {
                            ctx.access
                                .accessa
                                .as_ref()
                                .map(|binding| binding.idle_timeout_ms)
                        })
                        .expect("socket transport settings"),
                );
                peer.options.read_timeout = Some(idle);
                peer.options.write_timeout = Some(idle);
            }
        }
        Ok(Box::new(peer))
    }

    async fn connected_to_upstream(
        &self,
        _session: &mut Session,
        reused: bool,
        _peer: &HttpPeer,
        #[cfg(unix)] _fd: std::os::unix::io::RawFd,
        #[cfg(windows)] _sock: std::os::windows::io::RawSocket,
        digest: Option<&pingora_core::protocols::Digest>,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        ctx.timing_probe.connected(&mut ctx.traffic, reused, digest);
        traffic_step(ctx, "upstream_connected");
        Ok(())
    }

    async fn upstream_request_filter(
        &self,
        session: &mut Session,
        upstream_request: &mut RequestHeader,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()>
    where
        Self::CTX: Send + Sync,
    {
        if let Some(reservation) = &ctx.upload_slot {
            if reservation.expired() {
                ctx.guardrail_error = Some(GatewayError::GatewayOverloaded);
                return Err(PingoraError::new(ErrorType::InternalError));
            }
            let remaining = reservation.remaining();
            let original = *ctx
                .original_upload_read_timeout
                .get_or_insert_with(|| session.get_read_timeout());
            session.set_read_timeout(Some(original.map_or(remaining, |old| old.min(remaining))));
        }
        let upstream = self
            .upstream_for(ctx)
            .ok_or_else(|| PingoraError::new(ErrorType::InternalError))?;
        if (ctx.socket && ctx.direct_litellm_passthrough)
            || ctx.provider_managed_service
            || ctx.pinned_litellm.is_some()
            || ctx.access.is_task_service()
        {
            // Strip alternate client credentials before injecting any
            // configured header (which may itself be named api-key).
            upstream_request.remove_header("api-key");
        }
        if let Some(principal) = &ctx.bridge_principal {
            bridge::prepare(upstream_request, principal)?;
        }
        prepare_upstream_authority_and_credentials(
            upstream_request,
            upstream,
            Some(ctx.relayna_key_header.as_str()),
        )?;
        if upstream_request
            .remove_header("x-relayna-task-service")
            .is_some()
        {
            upstream_request.remove_header("x-relayna-task-id");
            upstream_request.remove_header("x-relayna-run-id");
        }
        if ctx.socket && (ctx.direct_litellm_passthrough || ctx.pinned_litellm.is_some()) {
            // LiteLLM's initial WebSocket auth reads Authorization even when
            // its HTTP auth requires a custom header. Supply the same selected
            // caller key to both stages, retaining the custom header's format.
            upstream_request
                .insert_header("authorization", format!("Bearer {}", upstream.service_key))?;
        }
        if ctx.socket {
            // Negotiate an uncompressed relay so frame/message limits remain
            // meaningful, including for browser clients offering compression.
            upstream_request.remove_header("sec-websocket-extensions");
        }
        // Cost metadata must remain readable even when a caller requests gzip
        // or Brotli. Selectors can still switch the final price mode after these
        // upstream headers are prepared, so include possible passthrough rules.
        if ctx
            .task_operation
            .as_ref()
            .is_some_and(TaskOperation::expects_receipt)
            || ctx
                .resolved_service_cost
                .as_ref()
                .is_some_and(|cost| cost.cost_mode == ServiceCostMode::Passthrough)
            || ctx
                .service_pricing_rules
                .iter()
                .any(|rule| rule.cost_mode == ServiceCostMode::Passthrough)
        {
            upstream_request.insert_header("accept-encoding", "identity")?;
        }
        if let Some(binding) = &ctx.access.accessa {
            if let Some(config) = &ctx.access.user_token_forwarding {
                upstream_request.remove_header(&config.header);
                if let Some(token) = accessa_runtime::forwarded_user_token(
                    session.req_header(),
                    &ctx.access,
                    ctx.entra_identity.as_ref(),
                    &ctx.relayna_key_header,
                )
                .map_err(|_| PingoraError::new(ErrorType::InternalError))?
                {
                    let mut value = http::HeaderValue::from_str(token)
                        .map_err(|_| PingoraError::new(ErrorType::InternalError))?;
                    // Debug formatting honors this flag for arbitrary configured names.
                    value.set_sensitive(true);
                    upstream_request.insert_header(config.header.clone(), value)?;
                }
            }
            for name in [
                "x-caller-oid",
                "x-caller-upn",
                "x-caller-groups",
                "x-caller-tenant",
                "x-route-app",
                "x-route-channel",
                ADMISSION_CONTEXT_HEADER,
            ] {
                upstream_request.remove_header(name);
            }
            // The default credential name is stripped even with a custom name.
            if ctx
                .access
                .user_token_forwarding
                .as_ref()
                .is_none_or(|c| !c.enabled || !c.header.eq_ignore_ascii_case("x-access-token"))
            {
                upstream_request.remove_header("x-access-token");
            }
            let identity = ctx.entra_identity.as_ref().expect("Accessa authenticated");
            upstream_request.insert_header(
                "x-caller-oid",
                identity.object_id.as_deref().unwrap_or_default(),
            )?;
            upstream_request.insert_header("x-caller-tenant", &identity.tenant_id)?;
            if let Some(upn) = &identity.email {
                upstream_request.insert_header("x-caller-upn", upn)?;
            }
            upstream_request.insert_header("x-caller-groups", identity.groups.join(","))?;
            upstream_request.insert_header("x-route-channel", &binding.channel)?;
            if let Some(app) = &binding.app {
                upstream_request.insert_header("x-route-app", app)?;
            }
            upstream_request.insert_header("x-request-id", &ctx.request_id)?;
            if let Some(token) = &ctx.admission_token {
                upstream_request.insert_header(ADMISSION_CONTEXT_HEADER, token)?;
            }
        }
        if let Some(matched) = &ctx.route_match {
            if matched.route == Route::DirectOpenAi {
                rewrite_direct_openai_uri(upstream_request)?;
            } else if matched.provider == Provider::OpenAiCompatible
                || matched.route == Route::AnthropicMessages
                || ((ctx.provider_managed_service || ctx.pinned_litellm.is_some())
                    && gateway_core::is_litellm_canonical_route(matched.route))
            {
                let path = if matched.route == Route::LiteLlmAudioTranscriptions {
                    "/v1/audio/transcriptions"
                } else {
                    matched.route.as_str()
                };
                let uri = path_with_query(path, upstream_request.uri.query());
                upstream_request.set_uri(uri);
            }
            if (matched.provider == Provider::Anthropic
                || (matched.route == Route::AnthropicMessages
                    && (ctx.provider_managed_service || ctx.pinned_litellm.is_some())))
                && !upstream_request.headers.contains_key("anthropic-version")
            {
                upstream_request.insert_header("anthropic-version", "2023-06-01")?;
            }
        }
        if let Some(task) = &ctx.global_task {
            upstream_request.set_uri(path_with_query(&task.endpoint, task.query.as_deref()));
        } else if let Some(matched) = &ctx.route_match {
            if matched.route == Route::ServiceWildcard
                && ctx.access.accessa.is_none()
                && ctx.foundry.is_none()
            {
                if let Some(service_name) = matched.service_name.as_deref() {
                    rewrite_service_wildcard_uri(
                        upstream_request,
                        service_name,
                        ctx.service_route_pattern.as_deref(),
                    )?;
                }
            }
        }
        if let Some((binding, config)) = &ctx.foundry {
            let path = binding
                .upstream_path(&config.base_url)
                .map_err(|_| PingoraError::new(ErrorType::InternalError))?;
            upstream_request.set_uri(
                path.parse()
                    .map_err(|_| PingoraError::new(ErrorType::InternalError))?,
            );
            for name in [
                "api-key",
                "cookie",
                "openai-organization",
                "openai-project",
                "foundry-features",
                "x-ms-client-principal",
                "x-ms-authorization-auxiliary",
            ] {
                upstream_request.remove_header(name);
            }
        }
        upstream_request.insert_header("x-relayna-request-id", &ctx.request_id)?;
        if let Some(traceparent) = &ctx.traceparent {
            upstream_request.insert_header("traceparent", traceparent)?;
        }

        if ctx.access.is_task_service() {
            for name in [
                "x-access-token",
                "x-relayna-task-id",
                "x-relayna-run-id",
                "x-relayna-project-id",
            ] {
                upstream_request.remove_header(name);
            }
        }
        if let Some(key) = &ctx.key {
            upstream_request.insert_header("x-relayna-key-id", key.key_id.to_string())?;
            if let Some(project_id) = key.project_id {
                upstream_request.insert_header("x-relayna-project-id", project_id.to_string())?;
            }
        }
        if let Some(task_id) = &ctx.task_id {
            upstream_request.insert_header("x-relayna-task-id", task_id)?;
        }
        if let Some(run_id) = &ctx.run_id {
            upstream_request.insert_header("x-relayna-run-id", run_id)?;
        }
        if let Some(matched) = &ctx.route_match {
            if let Some(service_name) = &matched.service_name {
                upstream_request.insert_header("x-relayna-service", service_name)?;
            }
        }
        if let Some((binding, _)) = ctx.foundry.as_ref().filter(|_| !ctx.socket) {
            if binding.deployment_route() == Some(Route::AnthropicMessages) {
                upstream_request.insert_header("anthropic-version", "2023-06-01")?;
            }
            if !binding.is_decision() {
                upstream_request.remove_header("content-length");
                upstream_request.insert_header("transfer-encoding", "chunked")?;
            }
            upstream_request.insert_header("content-type", "application/json")?;
        } else if !ctx.socket
            && !ctx.litellm_passthrough
            && ctx
                .guardrail_definitions
                .iter()
                .any(|guardrail| guardrail.enabled)
            && !session.as_mut().is_body_empty()
            && !managed_service_request_can_stream(ctx)
        {
            // Model and client selectors arrive in the body, after headers are sent.
            // With no fixed length, Pingora frames the filtered body for the upstream.
            upstream_request.remove_header("content-length");
        }

        // This callback prepares headers; it does not prove upstream application receipt.
        traffic_step(ctx, "upstream_request_prepared");
        Ok(())
    }

    async fn upstream_response_filter(
        &self,
        _session: &mut Session,
        upstream_response: &mut ResponseHeader,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()>
    where
        Self::CTX: Send + Sync,
    {
        let status_code = upstream_response.status.as_u16();
        if let Some(principal) = &ctx.bridge_principal {
            upstream_response.remove_header("x-relayna-task-prefix");
            upstream_response.insert_header("cache-control", "private, no-store")?;
            if ctx.endpoint_path.as_deref() == Some("/relayna/capabilities") && status_code == 200 {
                upstream_response.insert_header("x-relayna-task-prefix", principal)?;
            }
        }
        if status_code == 101
            && (!ctx.socket
                || upstream_response
                    .headers
                    .contains_key("sec-websocket-extensions"))
        {
            ctx.traffic.fail("upstream", "unexpected_websocket_upgrade");
            return Err(PingoraError::new_up(ErrorType::InvalidHTTPHeader));
        }
        ctx.response_cost_observer = Default::default();
        ctx.socket_upgraded = ctx.socket && status_code == 101;
        if ctx.socket_upgraded && ctx.managed.is_some() {
            // The handshake itself is not a generation.
            ctx.terminal_usage_recorded = true;
        }
        if let Some(socket) = &mut ctx.traffic.diagnostics.websocket {
            socket.state = if ctx.socket_upgraded {
                "open"
            } else {
                "handshake_rejected"
            }
            .into();
            socket.observed_at = Some(Timestamp::now());
            if ctx.socket_upgraded {
                socket.opened_at = socket.observed_at;
            }
        }
        ctx.traffic.diagnostics.upstream_status = Some(status_code);
        ctx.traffic.streaming = ctx.is_streaming
            || upstream_response
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.starts_with("text/event-stream"));
        let elapsed = elapsed_ms(ctx);
        if let Some(timing) = ctx.traffic.upstream_timings.last_mut() {
            timing.response_headers_ms = Some(elapsed.saturating_sub(timing.started_elapsed_ms));
            timing.upstream_status = Some(status_code);
            if status_code >= 400 {
                timing.failure_code = Some("upstream_http_error".into());
            }
        }
        traffic_step(ctx, "upstream_response");
        if !ctx.socket && is_retry_safe_status(status_code) && self.activate_provider_fallback(ctx)
        {
            let mut error = PingoraError::new_up(ErrorType::HTTPStatus(status_code));
            error.set_retry(true);
            return Err(error);
        }
        if status_code >= 400 {
            ctx.traffic.fail("upstream", "upstream_http_error");
            if let Some(step) = ctx.traffic.timeline.last_mut() {
                step.code = Some("upstream_http_error".into());
            }
        }
        if let Some(capture) = &mut ctx.capture {
            capture.response_headers(log_format(&upstream_response.headers));
        }
        capture_service_version(upstream_response, ctx);
        Ok(())
    }

    fn upstream_response_body_filter(
        &self,
        _session: &mut Session,
        body: &mut Option<Bytes>,
        end_of_stream: bool,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<Option<Duration>> {
        if ctx.socket {
            return Ok(None);
        }
        if let Some(bytes) = body.as_ref() {
            ctx.response_cost_observer.feed(bytes);
            let elapsed = elapsed_ms(ctx);
            ctx.timing_probe.body(&mut ctx.traffic, bytes, elapsed);
        }
        if end_of_stream {
            ctx.response_cost_observer.finish();
        }
        Ok(None)
    }

    async fn response_filter(
        &self,
        session: &mut Session,
        upstream_response: &mut ResponseHeader,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()>
    where
        Self::CTX: Send + Sync,
    {
        upstream_response.insert_header("x-request-id", &ctx.request_id)?;
        upstream_response.insert_header("x-relayna-request-id", &ctx.request_id)?;
        upstream_response.remove_header("alt-svc");
        upstream_response.remove_header(ADMISSION_CONTEXT_HEADER);
        if ctx.access.accessa.is_some() {
            upstream_response.remove_header("x-access-token");
            if let Some(config) = &ctx.access.user_token_forwarding {
                upstream_response.remove_header(&config.header);
            }
        }
        if ctx.trusted_ingress_passthrough {
            rewrite_trusted_ingress_location(upstream_response, ctx)?;
        }
        let has_post_guardrails = ctx
            .post_guardrail_plan
            .as_ref()
            .is_some_and(|plan| !plan.entries.is_empty());
        if has_post_guardrails && ctx.response_body_lease.is_none() {
            let expected = upstream_response
                .headers
                .get(header::CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<usize>().ok());
            let mut lease = match self.config.body_admission.try_acquire_sized(expected) {
                Ok(lease) => lease,
                Err(error) => {
                    ctx.guardrail_error = Some(error);
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
            };
            let reservation_bytes = response_buffer_reservation_bytes(
                upstream_response,
                self.config.body_admission.max_bytes(),
            );
            if let Err(error) = lease.try_reserve(reservation_bytes) {
                ctx.guardrail_error = Some(error);
                return Err(PingoraError::new(ErrorType::InternalError));
            }
            ctx.response_body_lease = Some(lease);
        }
        let has_during_guardrails = ctx
            .during_guardrail_plan
            .as_ref()
            .is_some_and(|plan| !plan.entries.is_empty());
        if has_post_guardrails || has_during_guardrails {
            upstream_response.insert_header(
                "x-relayna-applied-guardrails",
                applied_guardrails_header(ctx),
            )?;
        }
        if has_post_guardrails {
            prepare_rewritten_response_headers(
                upstream_response,
                !session.as_downstream().is_http2(),
            );
        }
        Ok(())
    }

    fn response_body_filter(
        &self,
        _session: &mut Session,
        body: &mut Option<Bytes>,
        end_of_stream: bool,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<Option<std::time::Duration>>
    where
        Self::CTX: Send + Sync,
    {
        if ctx.socket {
            if !ctx.socket_upgraded {
                return Ok(None);
            }
            if let Some(frames) = &mut ctx.socket_response_frames {
                if Timestamp::now().unix_timestamp() >= ctx.socket_expires_at {
                    ctx.traffic.fail("gateway", "websocket_session_expired");
                    return Err(PingoraError::new(ErrorType::ConnectionClosed));
                }
                if frames
                    .decode(
                        body.as_deref().unwrap_or_default(),
                        ctx.managed.as_mut().map(|m| &mut m.upstream),
                    )
                    .is_err()
                {
                    ctx.traffic.fail("gateway", "websocket_frame_rejected");
                    return Err(PingoraError::new(ErrorType::ConnectionClosed));
                }
            }
            if ctx.managed.is_some() {
                if let Err(error) = self.managed_response(ctx) {
                    ctx.traffic.fail("upstream", error.code());
                    ctx.guardrail_error = Some(error);
                    *body = None;
                    return Err(PingoraError::new(ErrorType::ConnectionClosed));
                }
            }
            websocket_activity(ctx, true, body.as_ref().map_or(0, Bytes::len));
            return Ok(None);
        }
        if !ctx.first_chunk_recorded && body.as_ref().is_some_and(|value| !value.is_empty()) {
            traffic_step(ctx, "response_body");
        }
        if ctx
            .during_guardrail_plan
            .as_ref()
            .is_some_and(|plan| !plan.entries.is_empty())
        {
            apply_streaming_guardrails(body, end_of_stream, ctx);
            if ctx.guardrail_error.is_some() {
                return Err(PingoraError::new(ErrorType::InternalError));
            }
        }
        if ctx
            .post_guardrail_plan
            .as_ref()
            .is_some_and(|plan| !plan.entries.is_empty())
        {
            let chunk_len = body.as_ref().map_or(0, Bytes::len);
            if chunk_len > 0 {
                let buffered_len = ctx
                    .response_rewriter
                    .as_ref()
                    .map_or(0, BoundedBodyRewriter::buffered_len);
                let required_bytes = buffered_len.saturating_add(chunk_len);
                if let Some(lease) = ctx.response_body_lease.as_mut() {
                    let additional_bytes = required_bytes.saturating_sub(lease.reserved_bytes());
                    let reservation = ctx
                        .response_rewriter
                        .as_ref()
                        .map_or(Ok(required_bytes), |rewriter| {
                            rewriter.next_capacity(chunk_len)
                        })
                        .and_then(|capacity| lease.prepare_buffer(required_bytes, capacity))
                        .and_then(|()| lease.try_reserve(additional_bytes));
                    if let Err(error) = reservation {
                        if let Some(rewriter) = ctx.response_rewriter.as_mut() {
                            drop(rewriter.take_buffer());
                        }
                        ctx.response_body_lease.take();
                        ctx.guardrail_error = Some(error);
                        *body = Some(Bytes::new());
                        return Err(PingoraError::new(ErrorType::InternalError));
                    }
                }
            }
        }
        if end_of_stream {
            if let Some(lease) = ctx.response_body_lease.as_mut() {
                if let Err(error) = lease.begin_processing() {
                    if let Some(rewriter) = ctx.response_rewriter.as_mut() {
                        drop(rewriter.take_buffer());
                    }
                    ctx.response_body_lease.take();
                    ctx.guardrail_error = Some(error);
                    *body = Some(Bytes::new());
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
            }
        }
        if let Err(error) = apply_post_call_guardrails(body, end_of_stream, ctx) {
            ctx.guardrail_error = Some(error);
            *body = Some(Bytes::new());
            return Err(PingoraError::new(ErrorType::InternalError));
        }
        if let Some(lease) = ctx.response_body_lease.as_mut() {
            let retained = ctx
                .response_rewriter
                .as_ref()
                .map_or(0, BoundedBodyRewriter::capacity);
            let length = body.as_ref().map_or(0, Bytes::len);
            let length = length.max(
                ctx.response_rewriter
                    .as_ref()
                    .map_or(0, BoundedBodyRewriter::buffered_len),
            );
            // Final rewritten output was charged separately by serialization.
            // Do not replace the input extent with its (possibly smaller) size.
            let reservation = if end_of_stream {
                Ok(())
            } else {
                lease.prepare_buffer(length, retained.max(length))
            }
            .and_then(|()| lease.try_reserve(length.saturating_sub(lease.reserved_bytes())));
            if let Err(error) = reservation {
                *body = Some(Bytes::new());
                if let Some(rewriter) = ctx.response_rewriter.as_mut() {
                    drop(rewriter.take_buffer());
                }
                ctx.response_body_lease.take();
                ctx.guardrail_error = Some(error);
                return Err(PingoraError::new(ErrorType::InternalError));
            }
        }
        if let Some(body) = body.as_ref() {
            ctx.response_bytes_seen = ctx.response_bytes_seen.saturating_add(body.len());
            if let Some(matched) = &ctx.route_match {
                if ctx.response_bytes_seen > matched.max_response_body_bytes {
                    ctx.guardrail_error = Some(GatewayError::ResponseBodyTooLarge);
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
            }
            if let Some(policy) = &ctx.policy {
                if let Err(error) = evaluate_policy_limits(
                    policy,
                    Timestamp::now(),
                    None,
                    i64::try_from(ctx.response_bytes_seen).ok(),
                    None,
                    None,
                    None,
                ) {
                    ctx.guardrail_error = Some(error);
                    return Err(PingoraError::new(ErrorType::InternalError));
                }
            }
            observe_response_body_chunk(ctx, body);
            if end_of_stream {
                if let Some(policy) = &ctx.policy {
                    let (_, output_tokens, _) = response_usage_tokens(ctx);
                    if let Err(error) = evaluate_policy_limits(
                        policy,
                        Timestamp::now(),
                        None,
                        None,
                        None,
                        output_tokens.and_then(|tokens| i32::try_from(tokens).ok()),
                        resolved_usage_cost(ctx).estimated_cost_usd,
                    ) {
                        ctx.guardrail_error = Some(error);
                        return Err(PingoraError::new(ErrorType::InternalError));
                    }
                }
            }
        }
        // Copy only the final, policy-checked client-visible output. Upstream
        // retries, held guardrail fragments and socket frames do not enter it.
        if let Some(capture) = &mut ctx.capture {
            capture.response(body.as_deref().unwrap_or_default(), end_of_stream);
        }
        Ok(None)
    }

    async fn logging(
        &self,
        session: &mut Session,
        error: Option<&pingora_core::Error>,
        ctx: &mut Self::CTX,
    ) {
        ctx.upload_slot.take();
        ctx.socket_lease.take();
        ctx.upstream_lease.take();
        gateway_telemetry::request_finished();
        finish_traffic(
            ctx,
            session
                .response_written()
                .map(|response| response.status.as_u16()),
            error,
        );
        // Finish observation and release active leases before any external
        // cleanup. An unavailable Accessa session store must not extend activity.
        finish_runtime_traffic(ctx);
        drop(ctx.traffic_lease.take());
        if ctx.managed.is_some() {
            self.close_managed(ctx).await;
        }
        let latency_ms = i64::try_from(ctx.started.elapsed().as_millis()).unwrap_or(i64::MAX);
        if let Some(token) = ctx.admission_token.take() {
            if let Ok(key) = session_store_key(&token) {
                let _ = self.control_state.accessa_delete(&key).await;
            }
        }
        async {
            let Some(route) = ctx.route else {
                return;
            };
            let Some(key) = &ctx.key else {
                return;
            };
            if ctx.terminal_usage_recorded {
                return;
            }

            let status_code = session
                .response_written()
                .map(|response| response.status.as_u16())
                .or(ctx.terminal_status_code)
                .unwrap_or_else(|| if error.is_some() { 502 } else { 500 });
            let usage_cost = resolved_usage_cost(ctx);
            let estimated_cost_usd = if !ctx.budget_reserved && ctx.guardrail_error.is_some() {
                None
            } else {
                usage_cost.estimated_cost_usd
            };
            let (input_tokens, output_tokens, total_tokens) = if ctx.litellm_passthrough {
                (None, None, None)
            } else {
                response_usage_tokens(ctx)
            };
            let provider = provider_for_usage(ctx);
            let accepted_task_id = accepted_task_id(ctx, status_code);
            let task_service = if accepted_task_id.is_some() {
                ctx.route_match
                    .as_ref()
                    .and_then(|matched| matched.service_name.as_deref())
            } else {
                ctx.task_usage_service.as_deref()
            };
            let event = UsageEvent::new(
                &ctx.request_id,
                key,
                route,
                ctx.body_prefix.model(),
                status_code,
                latency_ms,
                ctx.budget_reserved_at.unwrap_or_else(Timestamp::now),
            )
            .with_customer_id(ctx.customer_id.clone())
            .with_provider(provider)
            .with_usage_tokens(input_tokens, output_tokens, total_tokens)
            .with_estimated_cost_usd(estimated_cost_usd)
            .with_cost_metadata(
                usage_cost.cost_source,
                usage_cost.cost_mode,
                usage_cost.pricing_rule_name,
            )
            .with_pricing_rule_fingerprint(
                ctx.resolved_service_cost
                    .as_ref()
                    .and_then(|cost| cost.pricing_rule_fingerprint.clone()),
            )
            .with_service_name(
                ctx.route_match
                    .as_ref()
                    .and_then(|matched| matched.service_name.clone()),
            )
            .with_service_version(ctx.service_version.clone())
            .with_endpoint_context(
                ctx.http_method.clone(),
                ctx.endpoint_path.clone(),
                ctx.endpoint_template.clone(),
            )
            .with_task_context(
                accepted_task_id.clone().or_else(|| ctx.task_id.clone()),
                if accepted_task_id.is_some() {
                    None
                } else {
                    ctx.run_id.clone()
                },
            )
            .with_trace_id(ctx.trace_id.clone())
            .with_fallback_count(ctx.fallback_count)
            .with_diagnostics(ctx.traffic.diagnostics.clone());
            ctx.traffic.usage = Some(TrafficUsage::from(&event));
            ctx.traffic.debug_bundle = Some(debug_bundle_for_ctx(ctx, status_code));
            ctx.terminal_usage_recorded = true;
            if let Some(estimated_cost_usd) = estimated_cost_usd {
                if ctx.budget_reserved {
                    let result = self
                        .control_state
                        .reconcile_budget_reservation(
                            key.key_id,
                            &ctx.reservation_id,
                            estimated_cost_usd,
                            Timestamp::now(),
                        )
                        .await;
                    if result.is_err() {
                        ctx.traffic.recording_failed("budget");
                    }
                } else {
                    let result = self
                        .control_state
                        .add_budget_spend(key.key_id, estimated_cost_usd, Timestamp::now())
                        .await;
                    if result.is_err() {
                        ctx.traffic.recording_failed("budget");
                    }
                }
            } else if ctx.budget_reserved {
                let _ = self
                    .control_state
                    .release_budget_reservation(key.key_id, &ctx.reservation_id)
                    .await;
            }

            if !matches!(
                tokio::time::timeout(
                    Duration::from_secs(2),
                    self.store.insert_scoped_usage_event(&event, task_service)
                )
                .await,
                Ok(Ok(()))
            ) {
                ctx.traffic.recording_failed("usage_events");
            }
            if !matches!(
                tokio::time::timeout(
                    Duration::from_secs(2),
                    self.store
                        .insert_debug_bundle(debug_bundle_for_ctx(ctx, status_code))
                )
                .await,
                Ok(Ok(()))
            ) {
                ctx.traffic.recording_failed("debug_bundles");
            }
            gateway_telemetry::record_request_with_dimensions(
                route.as_str(),
                provider.as_str(),
                status_code,
                u64::try_from(latency_ms.max(0)).unwrap_or(u64::MAX),
                ctx.is_streaming,
            );
            gateway_telemetry::record_upstream_duration_ms(
                route.as_str(),
                provider.as_str(),
                ctx.is_streaming,
                u64::try_from(latency_ms.max(0)).unwrap_or(u64::MAX),
            );
            if let Some(tokens) = event.total_tokens {
                gateway_telemetry::record_tokens(tokens);
            }
            if let Some(estimated_cost_usd) = estimated_cost_usd {
                gateway_telemetry::record_estimated_cost_usd(estimated_cost_usd);
            }
            for event in &ctx.guardrail_events {
                gateway_telemetry::record_guardrail_execution(
                    &event.guardrail_name,
                    event.mode.as_str(),
                    event.action.as_str(),
                    event.failure_policy.as_str(),
                    u64::try_from(event.latency_ms.max(0)).unwrap_or(u64::MAX),
                    event.reason.is_some(),
                );
                let _ = self.store.insert_guardrail_execution_event(event).await;
            }
            if ctx.is_streaming && !ctx.socket {
                gateway_telemetry::stream_finished(error.is_some() || status_code >= 500);
            }
        }
        .await;
        if ctx.traffic.debug_bundle.is_none() {
            ctx.traffic.debug_bundle = Some(debug_bundle_for_ctx(
                ctx,
                ctx.traffic.client_status.unwrap_or(500),
            ));
        }
        self.persist_traffic(ctx).await;
        if let (Some(sink), Some(capture), Some(end)) = (
            &self.request_log,
            ctx.capture.take(),
            ctx.traffic.completed_at,
        ) {
            // Local rejections have no approved exchange. Keep their failure
            // evidence in Traffic without disclosing the rejected input.
            if ctx.guardrail_error.is_none()
                && ctx.traffic.diagnostics.upstream_status.is_some()
                && ctx.traffic.diagnostics.failure_source.as_deref() != Some("gateway")
                && !sink.submit(
                    ctx.traffic.id,
                    end,
                    ctx.traffic.diagnostics.outcome.as_deref() == Some("stream_interrupted"),
                    capture,
                )
            {
                gateway_telemetry::request_log_event(gateway_telemetry::LogEvent::Skipped);
            }
        }
        traffic::monitor().publish(ctx.traffic.clone());
    }

    fn fail_to_connect(
        &self,
        _session: &mut Session,
        _peer: &HttpPeer,
        ctx: &mut Self::CTX,
        mut error: Box<PingoraError>,
    ) -> Box<PingoraError> {
        traffic_attempt_error(ctx, &error);
        error.set_retry(self.activate_provider_fallback(ctx));
        error
    }

    fn error_while_proxy(
        &self,
        _peer: &HttpPeer,
        session: &mut Session,
        mut error: Box<PingoraError>,
        ctx: &mut Self::CTX,
        client_reused: bool,
    ) -> Box<PingoraError> {
        traffic_attempt_error(ctx, &error);
        if ctx.socket {
            error.set_retry(false);
            return error;
        }
        error
            .retry
            .decide_reuse(client_reused && !session.as_ref().retry_buffer_truncated());
        if is_retry_safe_proxy_error(&error) && self.activate_provider_fallback(ctx) {
            error.set_retry(true);
        }
        error
    }

    async fn fail_to_proxy(
        &self,
        session: &mut Session,
        error: &PingoraError,
        ctx: &mut Self::CTX,
    ) -> FailToProxy
    where
        Self::CTX: Send + Sync,
    {
        if error.esource() == &ErrorSource::Downstream
            && error.etype() == &ErrorType::ReadTimedout
            && ctx.upload_slot.as_ref().is_some_and(|slot| slot.expired())
        {
            ctx.guardrail_error = Some(GatewayError::GatewayOverloaded);
        }
        if ctx.guardrail_error.is_none() {
            let (source, code) = traffic_transport_error(error);
            ctx.traffic.fail(source, code);
        }
        let can_send_error = session
            .response_written()
            .is_none_or(|response| response.status.is_informational() && response.status != 101);
        if let Some(gateway_error) = ctx.guardrail_error.clone() {
            let status_code = gateway_error.status_code().as_u16();
            ctx.terminal_status_code = Some(status_code);
            if can_send_error {
                if let Err(write_error) = respond_error(session, gateway_error, ctx).await {
                    tracing::error!(
                        request_id = %ctx.request_id,
                        error = %write_error,
                        "failed to write gateway body-processing error response"
                    );
                }
            }
            return FailToProxy {
                error_code: status_code,
                can_reuse_downstream: false,
            };
        }
        if is_upstream_timeout_error(error) {
            ctx.upstream_timeout = true;
            if can_send_error {
                let gateway_error = GatewayError::UpstreamTimeout;
                ctx.terminal_status_code = Some(gateway_error.status_code().as_u16());
                if let Err(write_error) = respond_error(session, gateway_error, ctx).await {
                    tracing::error!(
                        request_id = %ctx.request_id,
                        error = %write_error,
                        "failed to write upstream timeout response"
                    );
                }
            }
            return FailToProxy {
                error_code: GatewayError::UpstreamTimeout.status_code().as_u16(),
                can_reuse_downstream: false,
            };
        }

        let error_code = default_proxy_failure_status(error);
        ctx.terminal_status_code = Some(error_code);
        if error_code > 0 && can_send_error {
            let public_error = if error.esource() == &ErrorSource::Upstream {
                GatewayError::UpstreamConnection
            } else {
                GatewayError::InvalidConfiguration
            };
            let (mut response, body) = gateway_error_response(public_error, &ctx.request_id)
                .expect("static gateway error response");
            response.set_status(error_code).expect("proxy status");
            session.as_downstream_mut().set_keepalive(None);
            if session
                .write_response_header(Box::new(response), false)
                .await
                .is_ok()
            {
                let _ = session.write_response_body(Some(body), true).await;
            }
        }
        FailToProxy {
            error_code,
            can_reuse_downstream: false,
        }
    }
}

impl<S, R> RelaynaPingoraProxy<S, R>
where
    S: UsageRecorder + GuardrailStore,
    R: BudgetStore,
{
    fn upstream_for<'a>(&'a self, ctx: &'a PingoraContext) -> Option<&'a PingoraUpstreamConfig> {
        match provider_for_usage(ctx) {
            Provider::LiteLlm => ctx
                .litellm_upstream
                .as_ref()
                .or(self.config.litellm.as_ref()),
            Provider::Anthropic => ctx
                .native_upstream
                .as_ref()
                .or(self.config.direct_anthropic.as_ref()),
            Provider::OpenAiCompatible => ctx
                .native_upstream
                .as_ref()
                .or(self.config.direct_openai.as_ref()),
            Provider::InternalService => ctx.service_upstream.as_ref(),
        }
    }

    fn activate_provider_fallback(&self, ctx: &mut PingoraContext) -> bool {
        if ctx.socket || ctx.access.accessa.is_some() {
            return false;
        }
        let Some(matched) = &ctx.route_match else {
            return false;
        };
        if matched.route != Route::DirectOpenAi
            || ctx.fallback_count > 0
            || self.config.litellm.is_none()
        {
            return false;
        }
        if self.config.direct_openai.is_none() && ctx.native_upstream.is_none() {
            return false;
        }
        ctx.fallback_count = 1;
        if let Some(capture) = &mut ctx.capture {
            capture.fallback(Provider::LiteLlm.as_str());
        }
        ctx.traffic.provider_kind = None;
        ctx.traffic.connection_id = None;
        gateway_telemetry::record_provider_fallback_with_dimensions(
            matched.provider.as_str(),
            Provider::LiteLlm.as_str(),
            "proxy_error",
        );
        true
    }

    fn trusted_worker(&self, req: &RequestHeader) -> bool {
        let Some(expected) = self.config.worker_token.as_deref() else {
            return false;
        };
        header_value(req, "x-relayna-worker-token")
            .is_some_and(|actual| constant_time_eq(actual.as_bytes(), expected.as_bytes()))
    }
}

fn constant_time_eq(actual: &[u8], expected: &[u8]) -> bool {
    let mut diff = actual.len() ^ expected.len();
    let max_len = actual.len().max(expected.len());
    for index in 0..max_len {
        let actual_byte = actual.get(index).copied().unwrap_or(0);
        let expected_byte = expected.get(index).copied().unwrap_or(0);
        diff |= usize::from(actual_byte ^ expected_byte);
    }
    diff == 0
}

impl<S, R> RelaynaPingoraProxy<S, R>
where
    S: OpenAiRouteSettingsLookup,
{
    async fn route_enabled(&self, route: Route) -> GatewayResult<bool> {
        if gateway_core::is_anthropic_route(route) {
            self.store.anthropic_route_enabled(route).await
        } else {
            self.store.openai_route_enabled(route).await
        }
    }

    async fn route_mode(&self, route: Route) -> GatewayResult<OpenAiRouteMode> {
        if gateway_core::is_anthropic_route(route) {
            self.store.anthropic_route_mode(route).await
        } else {
            self.store.openai_route_mode(route).await
        }
    }

    async fn service_upstream(
        &self,
        registration: &gateway_core::ServiceRegistration,
        method: &http::Method,
        uri: &http::Uri,
        ctx: &mut PingoraContext,
    ) -> GatewayResult<PingoraUpstreamConfig>
    where
        S: ProviderConfigLookup,
    {
        if let Some(binding) = &registration.foundry {
            registration.ensure_routable()?;
            binding.validate_path(method, uri, &registration.route_pattern)?;
            let config = self
                .store
                .foundry_config(binding.provider_id())
                .await?
                .ok_or(GatewayError::InvalidFoundryConfiguration)?;
            config
                .identity
                .validate(&config.base_url, config.secret.is_some())?;
            let upstream = PingoraUpstreamConfig::from_base_url(&config.base_url, String::new())?;
            ctx.traffic.provider_kind = Some("azure-foundry".into());
            ctx.traffic.connection_id = Some(config.id);
            ctx.foundry = Some((binding.clone(), config));
            Ok(upstream)
        } else {
            let upstream = service_upstream_from_registration(registration)?;
            ctx.provider_managed_service = registration.provider_binding.is_some();
            if let Some(binding) = &registration.provider_binding {
                ctx.traffic.provider_kind =
                    Some(gateway_core::provider_config_kind_str(binding.kind).into());
                ctx.traffic.connection_id = Some(binding.id);
            }
            if registration
                .provider_binding
                .as_ref()
                .is_some_and(|binding| binding.kind == gateway_core::ProviderConfigKind::LiteLlm)
            {
                let path = route_pattern_wildcard_suffix(uri.path(), &registration.route_pattern)
                    .ok_or(GatewayError::UnsupportedRoute)?;
                self.check_litellm_service_path(ctx, &path).await?;
            }
            Ok(upstream)
        }
    }

    async fn check_litellm_service_path(
        &self,
        ctx: &mut PingoraContext,
        path: &str,
    ) -> GatewayResult<()> {
        let settings = self.store.litellm_passthrough_settings().await?;
        let exposure = settings.sensitive_exposure_for_path(path);
        if settings.denies_path(path)
            || matches!(
                exposure,
                Some(
                    LiteLlmSensitiveRouteExposure::Disabled
                        | LiteLlmSensitiveRouteExposure::TrustedIngress
                )
            )
        {
            return Err(GatewayError::PolicyDenied);
        }
        ctx.service_litellm_exposure = exposure;
        Ok(())
    }

    async fn apply_litellm_route_limits(&self, matched: &mut RouteMatch) -> GatewayResult<()> {
        let limits = if gateway_core::is_anthropic_route(matched.route) {
            self.store.anthropic_route_limits(matched.route).await?
        } else {
            self.store.openai_route_limits(matched.route).await?
        };
        apply_litellm_limits_to_match(matched, limits)
    }

    async fn apply_litellm_passthrough_limits(
        &self,
        matched: &mut RouteMatch,
    ) -> GatewayResult<()> {
        let settings = self.store.litellm_passthrough_settings().await?;
        apply_litellm_limits_to_match(
            matched,
            gateway_core::LiteLlmRouteLimits {
                timeout_ms: settings.timeout_ms,
                max_request_body_bytes: settings.max_request_body_bytes,
                max_response_body_bytes: settings.max_response_body_bytes,
            },
        )
    }

    async fn ensure_litellm_canonical_route_enabled(&self, route: Route) -> GatewayResult<()> {
        if self.route_enabled(route).await? {
            Ok(())
        } else {
            Err(GatewayError::DisabledRoute)
        }
    }
}

impl<S, R> RelaynaPingoraProxy<S, R>
where
    S: ProviderConfigLookup,
{
    async fn select_route_provider(
        &self,
        ctx: &mut PingoraContext,
        matched: &mut RouteMatch,
        upgrade: bool,
    ) -> GatewayResult<()>
    where
        S: OpenAiRouteSettingsLookup,
    {
        let route = matched.route;
        if gateway_core::route_takeover::ROUTES.contains(&route) {
            if let Some(owner) = self.store.route_owner(route).await? {
                if upgrade {
                    if !owner.websocket || route != Route::Responses {
                        return Err(GatewayError::UnsupportedRoute);
                    }
                    ctx.managed = Some(Default::default());
                }
                ctx.traffic.provider_kind =
                    Some(gateway_core::provider_config_kind_str(owner.kind).into());
                ctx.traffic.connection_id = Some(owner.config.id);
                if owner.kind == gateway_core::ProviderConfigKind::LiteLlm {
                    self.check_litellm_service_path(ctx, route.as_str()).await?;
                }
                if let Some(name) = owner.service_name {
                    if let Some((binding, config)) = owner.deployment {
                        config
                            .identity
                            .validate(&config.base_url, config.secret.is_some())?;
                        let base_url = if upgrade {
                            gateway_core::foundry::responses_socket_endpoint(&config.base_url)?
                        } else {
                            config.base_url.clone()
                        };
                        ctx.service_upstream = Some(PingoraUpstreamConfig::from_base_url(
                            &base_url,
                            String::new(),
                        )?);
                        ctx.foundry = Some((binding, config));
                    } else {
                        let config = owner.config;
                        ctx.service_upstream = Some(
                            PingoraUpstreamConfig::from_base_url(
                                &config.base_url,
                                config.credential.unwrap_or_default(),
                            )?
                            .with_credential_header(
                                config.credential_header_mode,
                                config.credential_header_name,
                                config.credential_header_value_format,
                            )?,
                        );
                    }
                    ctx.provider_managed_service = true;
                    matched.service_name = Some(name);
                    matched.provider = Provider::InternalService;
                    matched.backend = gateway_core::BackendType::InternalService;
                } else {
                    ctx.pinned_litellm = Some(owner.config);
                }
                return Ok(());
            }
        }
        if !upgrade {
            if let Some(provider) = self.select_native_provider(ctx, route).await? {
                matched.provider = provider;
                matched.backend = gateway_core::BackendType::DirectProvider;
            }
        }
        Ok(())
    }

    async fn select_native_provider(
        &self,
        ctx: &mut PingoraContext,
        route: Route,
    ) -> GatewayResult<Option<Provider>> {
        let Some(provider) = InferenceUpstreams::compatible_native_provider(route) else {
            return Ok(None);
        };
        if let Some(saved) = self.store.active_native_config(provider).await? {
            let key = saved
                .credential
                .as_deref()
                .ok_or(GatewayError::InvalidConfiguration)?;
            let upstream = match provider {
                Provider::Anthropic => PingoraUpstreamConfig::for_anthropic(&saved.base_url, key)?,
                _ => PingoraUpstreamConfig::from_base_url(&saved.base_url, key)?,
            };
            ctx.traffic.connection_id = Some(saved.id);
            ctx.native_upstream = Some(upstream);
            return Ok(Some(provider));
        }
        Ok(self.config.inference_upstreams().native_provider_for(route))
    }

    async fn configure_litellm_upstream(
        &self,
        ctx: &mut PingoraContext,
        key: Option<&AuthenticatedKey>,
    ) -> GatewayResult<()> {
        self.configure_litellm_upstream_for_credential(ctx, key, None)
            .await
    }

    async fn configure_litellm_upstream_with_credential(
        &self,
        ctx: &mut PingoraContext,
        credential: String,
    ) -> GatewayResult<()> {
        self.configure_litellm_upstream_for_credential(ctx, None, Some(credential))
            .await
    }

    async fn configure_litellm_upstream_for_credential(
        &self,
        ctx: &mut PingoraContext,
        key: Option<&AuthenticatedKey>,
        passthrough_credential: Option<String>,
    ) -> GatewayResult<()> {
        let litellm_config = match &ctx.pinned_litellm {
            Some(config) => Some(config.clone()),
            None => self.store.active_legacy_litellm_config().await?,
        };
        let mapped_credential = if let Some(key) = key {
            self.store
                .litellm_credential_mapping_for_context(key.key_id, key.project_id)
                .await?
                .map(|mapping| mapping.credential)
        } else {
            None
        };
        let has_passthrough_credential = passthrough_credential.is_some();
        let has_mapped_credential = mapped_credential.is_some();
        if litellm_config.is_none() && self.config.litellm.is_none() {
            return Err(GatewayError::UpstreamConnection);
        }
        let selected_credential = passthrough_credential
            .or(mapped_credential)
            .or_else(|| {
                litellm_config
                    .as_ref()
                    .and_then(|config| config.credential.clone())
            })
            .or_else(|| {
                // A pinned connection must never inherit a deployment secret.
                self.config
                    .litellm
                    .as_ref()
                    .filter(|_| ctx.pinned_litellm.is_none())
                    .map(|config| config.service_key.clone())
            })
            .filter(|value| !value.trim().is_empty())
            .ok_or(GatewayError::InvalidConfiguration)?;
        if let Some(config) = litellm_config {
            ctx.traffic.connection_id = Some(config.id);
            let upstream =
                PingoraUpstreamConfig::from_base_url(&config.base_url, selected_credential)?
                    .with_credential_header(
                        config.credential_header_mode,
                        config.credential_header_name,
                        config.credential_header_value_format,
                    )?;
            ctx.litellm_upstream = Some(upstream);
        } else if let Some(mut upstream) = self.config.litellm.clone() {
            if has_mapped_credential || has_passthrough_credential {
                upstream.service_key = selected_credential;
                ctx.litellm_upstream = Some(upstream);
            }
        }
        Ok(())
    }
}

impl<S, R> RelaynaPingoraProxy<S, R>
where
    S: UsageRecorder + ProviderIntelligenceStore,
    R: BudgetStore,
{
    async fn request_policy(
        &self,
        key: &AuthenticatedKey,
        matched: &RouteMatch,
        provider_bound: bool,
        model: Option<String>,
    ) -> GatewayResult<gateway_core::EffectivePolicy>
    where
        S: PolicyLookup,
    {
        let mut effective = self
            .store
            .effective_policy_for_context(
                key.key_id,
                key.project_id,
                None,
                Some(matched.route),
                model,
            )
            .await?;
        // Use the resolved registration, never a caller-supplied body field.
        // Provider bindings (including Foundry) retain token checks on service URLs.
        if matched.provider == Provider::InternalService
            && !provider_bound
            && matched.service_name.as_deref().is_some_and(|name| {
                !self.config.token_metered_services.contains("*")
                    && !self.config.token_metered_services.contains(name)
            })
        {
            effective.policy.tpm_limit = None;
            effective.policy.max_input_tokens_per_request = None;
            effective.policy.max_output_tokens_per_request = None;
            effective.policy.max_tokens_per_day = None;
        }
        Ok(effective)
    }

    async fn check_tpm(
        &self,
        traffic: &mut TrafficRequest,
        key_id: uuid::Uuid,
        route: Route,
        limit: Option<i32>,
        estimated_tokens: i64,
        now: Timestamp,
    ) -> GatewayResult<()>
    where
        R: RateLimitStore,
    {
        let Some(limit) = limit else { return Ok(()) };
        if let RateLimitDecision::Exceeded {
            count,
            retry_after_seconds,
        } = self
            .control_state
            .check_token_rate_limit(key_id, Some(limit), estimated_tokens, now)
            .await?
        {
            gateway_telemetry::record_rate_limit_rejection(route.as_str(), "token");
            traffic.diagnostics.token_rate_limit = Some(traffic::TokenRateLimitDiagnostics {
                estimated_tokens,
                effective_tpm_limit: limit,
                count_after_attempt: count,
            });
            return Err(GatewayError::TokenRateLimitExceeded {
                retry_after_seconds,
            });
        }
        Ok(())
    }

    async fn effective_complete_policy(
        &self,
        key: &AuthenticatedKey,
        matched: &RouteMatch,
        provider_bound: bool,
        body: &CompleteRequestBody,
    ) -> GatewayResult<gateway_core::EffectivePolicy>
    where
        S: PolicyLookup,
    {
        let base = self
            .request_policy(
                key,
                matched,
                provider_bound,
                body.generation
                    .as_ref()
                    .and_then(|analysis| analysis.features.model.clone()),
            )
            .await?;
        if matched.route != Route::AnthropicMessageBatches || body.bytes.is_empty() {
            return Ok(base);
        }
        let mut layers = vec![gateway_core::PolicyLayer {
            kind: gateway_core::PolicyLayerKind::Key,
            scope_id: Some(key.key_id.to_string()),
            policy_version: base.policy.policy_version,
            policy: base.policy,
            guardrail_policy: base.guardrail_policy,
        }];
        let mut models = std::collections::BTreeMap::new();
        for feature in batch_request_features(&body.bytes)? {
            let effective = match models.entry(feature.model.clone()) {
                std::collections::btree_map::Entry::Vacant(entry) => entry.insert(
                    self.store
                        .effective_policy_for_context(
                            key.key_id,
                            key.project_id,
                            None,
                            Some(matched.route),
                            feature.model.clone(),
                        )
                        .await?,
                ),
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            };
            evaluate_policy(&effective.policy, matched.route, matched.provider, &feature)?;
        }
        // Complete-body admission checks aggregate maxima and limits once
        // against the merged policy. Reparsing the full batch per entry makes
        // admission quadratic, including for repeated models without a cap.
        for (model, effective) in models {
            let mut policy = effective.policy;
            // Per-entry model allowlists were checked above. Intersecting
            // distinct models' allowlists would reject valid mixed batches.
            policy.allowed_models.clear();
            layers.push(gateway_core::PolicyLayer {
                kind: gateway_core::PolicyLayerKind::Model,
                scope_id: model,
                policy_version: policy.policy_version,
                policy,
                guardrail_policy: effective.guardrail_policy,
            });
        }
        gateway_core::resolve_effective_policy(layers)
    }

    async fn admit_request_budget(
        &self,
        key_id: uuid::Uuid,
        reservation_id: &str,
        amount: f64,
        policy: &KeyPolicy,
        now: Timestamp,
    ) -> GatewayResult<BudgetDecision> {
        let decision = self
            .control_state
            .admit_budget(
                key_id,
                reservation_id,
                amount,
                policy.daily_budget_usd,
                policy.monthly_budget_usd,
                now,
            )
            .await;
        if matches!(decision, Err(GatewayError::ControlStateUnavailable)) {
            // New keys/periods hydrate from the durable ledger. An epoch mismatch
            // after Redis loss still rejects seeding, so this cannot rearm a live replica.
            let committed = self.store.committed_budget_spend(key_id, now).await?;
            self.control_state
                .seed_committed_budget(key_id, committed, now)
                .await?;
            return self
                .control_state
                .admit_budget(
                    key_id,
                    reservation_id,
                    amount,
                    policy.daily_budget_usd,
                    policy.monthly_budget_usd,
                    now,
                )
                .await;
        }
        decision
    }

    async fn admit_complete_body(
        &self,
        session: &mut Session,
        body: &mut Option<Bytes>,
        ctx: &mut PingoraContext,
        analyzed: CompleteRequestBody,
    ) -> PingoraResult<()>
    where
        S: PolicyLookup,
        R: RateLimitStore,
    {
        let mut outgoing = None;
        let result: GatewayResult<()> = async {
            if ctx.pre_guardrail_plan.is_some()
                && bridge::check_body(ctx, &analyzed.bytes)? != ctx.validated_submission_id
            {
                return Err(GatewayError::InvalidTaskSubmission);
            }
            if ctx
                .foundry
                .as_ref()
                .is_some_and(|(binding, _)| binding.is_decision())
            {
                if ctx.pre_guardrail_plan.is_some() {
                    gateway_core::foundry::validate_decision_request(&analyzed.bytes)?;
                }
                // Image requests routinely exceed the 64 KiB usage prefix.
                ctx.body_prefix.model = analyzed.features().model;
            }
            if let Some((binding, _)) = &ctx.foundry {
                if binding.deployment_route().is_some() {
                    let bytes = binding.deployment_body(&analyzed.bytes)?;
                    if ctx
                        .route_match
                        .as_ref()
                        .is_none_or(|r| bytes.len() > r.max_body_bytes)
                    {
                        return Err(GatewayError::RequestBodyTooLarge);
                    }
                    ctx.body_prefix.model = analyzed.features().model;
                    outgoing = Some(Bytes::from(bytes));
                }
            }
            // Rewritten output must fit before reserving a service charge.
            // The lease is transferred to the forwarded bytes after admission.
            if let Some(lease) = ctx.request_body_lease.as_mut() {
                let additional_bytes = outgoing
                    .as_ref()
                    .unwrap_or(&analyzed.bytes)
                    .len()
                    .saturating_sub(lease.reserved_bytes());
                lease.try_reserve(additional_bytes)?;
            }
            let key = ctx.key.as_ref().ok_or(GatewayError::MissingAuthorization)?;
            let key_id = key.key_id;
            let mut matched = ctx
                .route_match
                .clone()
                .ok_or(GatewayError::UnsupportedRoute)?;
            if ctx.fallback_count > 0 {
                matched.provider = Provider::LiteLlm;
            }
            let mut features = analyzed.features();
            apply_registered_service_identity(&mut features, &matched, ctx);
            // No await or route change intervenes for an unchanged body.
            let policy = if analyzed.policy_resolved {
                ctx.policy.clone().ok_or(GatewayError::PolicyDenied)?
            } else {
                self.effective_complete_policy(
                    key,
                    &matched,
                    ctx.foundry.is_some() || ctx.provider_managed_service,
                    &analyzed,
                )
                .await?
                .policy
            };
            if let Some(lease) = ctx.request_body_lease.as_mut() {
                lease.begin_processing()?;
            }
            if let Some(TaskOperation::Interact { target, .. }) = &ctx.task_operation {
                // The service grant can change during upload. Never let a rewrite
                // redirect a decision or change the selected snapshot.
                require_service_grant(&policy, &matched)?;
                if ctx.pre_guardrail_plan.is_some()
                    && target.as_ref()
                        != Some(&task_api::InteractionTarget::for_service(
                            &analyzed.bytes,
                            &ctx.access,
                        )?)
                {
                    return Err(GatewayError::InvalidTaskInteraction);
                }
            }
            if ctx.provider_managed_service || ctx.access.relayna_bridge.is_some() {
                require_service_grant(&policy, &matched)?;
            }
            check_complete_request_policy(&policy, &matched, &analyzed, &features)?;
            if ctx.budget_reserved {
                ctx.policy = Some(policy);
                return Ok(());
            }
            if policy.rpm_limit.is_some_and(|limit| {
                limit <= 0 || ctx.request_rate_count.unwrap_or(0) > i64::from(limit)
            }) {
                gateway_telemetry::record_rate_limit_rejection(matched.route.as_str(), "request");
                return Err(GatewayError::RateLimitExceeded {
                    retry_after_seconds: None,
                });
            }
            let tokens = policy.tpm_limit.map_or(0, |_| analyzed.estimated_tokens());
            retain_request_metadata_workspace(ctx, &analyzed)?;
            self.check_tpm(
                &mut ctx.traffic,
                key_id,
                matched.route,
                policy.tpm_limit,
                tokens,
                Timestamp::now(),
            )
            .await?;
            let reserved_at = Timestamp::now();
            match self
                .admit_request_budget(
                    key_id,
                    &ctx.reservation_id,
                    matched.estimated_cost_usd.unwrap_or(0.0),
                    &policy,
                    reserved_at,
                )
                .await?
            {
                BudgetDecision::Allowed(_) => {}
                BudgetDecision::Exceeded(_) => {
                    gateway_telemetry::record_budget_rejection(matched.route.as_str(), "spend");
                    return Err(GatewayError::BudgetExceeded);
                }
            }
            ctx.budget_reserved = true;
            ctx.budget_reserved_at = Some(reserved_at);
            ctx.is_streaming = features.stream;
            if ctx.is_streaming {
                gateway_telemetry::stream_started();
            }
            ctx.policy = Some(policy);
            Ok(())
        }
        .await;
        if let Err(error) = result {
            // A slow downstream error write must not retain the rejected body.
            drop(analyzed);
            ctx.guardrail_error = Some(error.clone());
            *body = Some(Bytes::new());
            respond_error(session, error, ctx).await?;
            return Err(PingoraError::new(ErrorType::InternalError));
        }
        *body = Some(outgoing.unwrap_or(analyzed.bytes));
        Ok(())
    }

    async fn record_terminal_usage(
        &self,
        ctx: &mut PingoraContext,
        key: &AuthenticatedKey,
        route: Route,
        error: &GatewayError,
        now: Timestamp,
    ) {
        traffic_gateway_error(ctx, error);
        let status_code = error.status_code().as_u16();
        if ctx.terminal_usage_recorded {
            return;
        }

        let latency_ms = i64::try_from(ctx.started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let provider = provider_for_usage(ctx);
        let usage_cost = resolved_usage_cost(ctx);
        let estimated_cost_usd = None;
        let event = UsageEvent::new(
            &ctx.request_id,
            key,
            route,
            ctx.body_prefix.model(),
            status_code,
            latency_ms,
            now,
        )
        .with_customer_id(ctx.customer_id.clone())
        .with_provider(provider)
        .with_estimated_cost_usd(estimated_cost_usd)
        .with_cost_metadata(
            usage_cost.cost_source,
            usage_cost.cost_mode,
            usage_cost.pricing_rule_name,
        )
        .with_pricing_rule_fingerprint(
            ctx.resolved_service_cost
                .as_ref()
                .and_then(|cost| cost.pricing_rule_fingerprint.clone()),
        )
        .with_service_name(
            ctx.route_match
                .as_ref()
                .and_then(|matched| matched.service_name.clone()),
        )
        .with_service_version(ctx.service_version.clone())
        .with_endpoint_context(
            ctx.http_method.clone(),
            ctx.endpoint_path.clone(),
            ctx.endpoint_template.clone(),
        )
        .with_task_context(ctx.task_id.clone(), ctx.run_id.clone())
        .with_trace_id(ctx.trace_id.clone())
        .with_fallback_count(ctx.fallback_count)
        .with_diagnostics(ctx.traffic.diagnostics.clone());
        ctx.traffic.usage = Some(TrafficUsage::from(&event));
        ctx.traffic.debug_bundle = Some(debug_bundle_for_ctx(ctx, status_code));
        if !matches!(
            tokio::time::timeout(
                Duration::from_secs(2),
                self.store
                    .insert_scoped_usage_event(&event, ctx.task_usage_service.as_deref())
            )
            .await,
            Ok(Ok(()))
        ) {
            ctx.traffic.recording_failed("usage_events");
        }
        if !matches!(
            tokio::time::timeout(
                Duration::from_secs(2),
                self.store
                    .insert_debug_bundle(debug_bundle_for_ctx(ctx, status_code))
            )
            .await,
            Ok(Ok(()))
        ) {
            ctx.traffic.recording_failed("debug_bundles");
        }
        gateway_telemetry::record_request_with_dimensions(
            route.as_str(),
            provider.as_str(),
            status_code,
            u64::try_from(latency_ms.max(0)).unwrap_or(u64::MAX),
            ctx.is_streaming,
        );
        if ctx.budget_reserved {
            let _ = self
                .control_state
                .release_budget_reservation(key.key_id, &ctx.reservation_id)
                .await;
        }
        if ctx.is_streaming && !ctx.socket {
            gateway_telemetry::stream_finished(true);
        }
        ctx.terminal_usage_recorded = true;
    }
}

fn header_value<'a>(req: &'a RequestHeader, name: &str) -> Option<&'a str> {
    req.headers.get(name).and_then(|value| value.to_str().ok())
}

fn litellm_bearer_credential(authorization: Option<&str>) -> GatewayResult<String> {
    let authorization = authorization.ok_or(GatewayError::MissingAuthorization)?;
    let Some(token) = authorization.strip_prefix("Bearer ") else {
        return Err(GatewayError::MalformedAuthorization);
    };
    let token = token.trim();
    if token.is_empty() || token.contains(char::is_whitespace) || !token.is_ascii() {
        return Err(GatewayError::MalformedAuthorization);
    }
    Ok(token.to_owned())
}

fn authorization_has_relayna_key(authorization: Option<&str>) -> bool {
    authorization
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|token| token.trim().starts_with("rk_live_"))
}

fn request_public_origin(req: &RequestHeader) -> Option<String> {
    let host = header_value(req, "x-forwarded-host")
        .or_else(|| header_value(req, "host"))?
        .trim();
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    let proto = header_value(req, "x-forwarded-proto")
        .unwrap_or("http")
        .trim();
    if !matches!(proto, "http" | "https") {
        return None;
    }
    Some(format!("{proto}://{host}"))
}

fn is_valid_traceparent(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    parts.len() == 4
        && parts[0].len() == 2
        && parts[1].len() == 32
        && parts[2].len() == 16
        && parts[3].len() == 2
        && parts
            .iter()
            .all(|part| part.chars().all(|character| character.is_ascii_hexdigit()))
}

// Presence is the entire bearer contract in this explicit troubleshooting mode.
// Never decode the token or derive an identity from its unverified contents.
fn require_unverified_bearer(authorization: Option<&str>) -> GatewayResult<()> {
    let authorization = authorization.ok_or(GatewayError::MissingEntraAuthorization)?;
    let token = authorization
        .strip_prefix("Bearer ")
        .ok_or(GatewayError::MalformedEntraAuthorization)?;
    if token.trim().is_empty() {
        return Err(GatewayError::MalformedEntraAuthorization);
    }
    Ok(())
}

fn request_customer_id(
    headers: &http::HeaderMap,
    relayna_key_header: &str,
) -> GatewayResult<Option<String>> {
    use gateway_core::usage::{valid_customer_id, CUSTOMER_ID_HEADER};

    if relayna_key_header.eq_ignore_ascii_case(CUSTOMER_ID_HEADER) {
        return Ok(None);
    }
    let mut values = headers.get_all(CUSTOMER_ID_HEADER).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    value
        .to_str()
        .ok()
        .filter(|value| valid_customer_id(value) && values.next().is_none())
        .map(|value| Some(value.to_owned()))
        .ok_or(GatewayError::InvalidCustomerId)
}

fn prepare_upstream_authority_and_credentials(
    upstream_request: &mut RequestHeader,
    upstream: &PingoraUpstreamConfig,
    relayna_key_header: Option<&str>,
) -> PingoraResult<()> {
    upstream_request.remove_header(ADMISSION_CONTEXT_HEADER);
    upstream_request.remove_header(gateway_core::usage::CUSTOMER_ID_HEADER);
    upstream_request.remove_header("authorization");
    upstream_request.remove_header("host");
    upstream_request.remove_header("x-apigee-entra-identity");
    upstream_request.remove_header("x-apigee-entra-signature");
    upstream_request.remove_header("proxy-authorization");
    upstream_request.remove_header("cookie");
    if let Some(relayna_key_header) = relayna_key_header {
        upstream_request.remove_header(relayna_key_header);
    }
    upstream_request.remove_header("x-relayna-key");
    upstream_request.remove_header("x-aih-api-key");
    upstream_request.remove_header("x-api-key");
    upstream_request.remove_header("x-litellm-api-key");
    upstream_request.remove_header("x-litellm-key");
    upstream_request.remove_header("x-relayna-worker-token");
    if let Some(header_name) = upstream.credential_header_name.as_deref() {
        upstream_request.remove_header(header_name);
    }
    upstream_request.insert_header("host", upstream.host_header_value())?;
    if upstream.service_key.is_empty() {
        return Ok(());
    }
    match upstream.credential_header_mode {
        CredentialHeaderMode::AuthorizationBearer => {
            upstream_request
                .insert_header("authorization", format!("Bearer {}", upstream.service_key))?;
        }
        CredentialHeaderMode::CustomHeader => {
            let header_name = upstream
                .credential_header_name
                .as_deref()
                .ok_or_else(|| pingora_core::Error::new(ErrorType::InternalError))?;
            let header_name = HeaderName::from_bytes(header_name.as_bytes())
                .map_err(|_| pingora_core::Error::new(ErrorType::InternalError))?;
            upstream_request
                .insert_header(header_name, custom_header_credential_value(upstream))?;
        }
    }
    Ok(())
}

fn custom_header_credential_value(upstream: &PingoraUpstreamConfig) -> String {
    match upstream.credential_header_value_format {
        CredentialHeaderValueFormat::Raw => upstream.service_key.clone(),
        CredentialHeaderValueFormat::Bearer => format!("Bearer {}", upstream.service_key),
    }
}

fn rewrite_direct_openai_uri(upstream_request: &mut RequestHeader) -> PingoraResult<()> {
    let Some(path_and_query) = upstream_request
        .uri
        .path_and_query()
        .map(|value| value.as_str())
    else {
        return Ok(());
    };
    let rewritten = direct_openai_path_and_query(path_and_query);
    let uri = Uri::builder()
        .path_and_query(rewritten)
        .build()
        .map_err(|_| {
            pingora_core::Error::explain(
                pingora_core::ErrorType::InvalidHTTPHeader,
                "invalid rewritten OpenAI-compatible upstream URI",
            )
        })?;
    upstream_request.set_uri(uri);
    Ok(())
}

fn path_with_query(path: &str, query: Option<&str>) -> Uri {
    let mut target = path.to_owned();
    if let Some(query) = query {
        target.push('?');
        target.push_str(query);
    }
    // The path is built from validated segments and the query is from an existing URI.
    target.parse().expect("valid origin-form upstream URI")
}

fn direct_openai_path_and_query(path_and_query: &str) -> String {
    let Some(rest) = path_and_query.strip_prefix("/providers/openai") else {
        return path_and_query.to_owned();
    };
    if rest.is_empty() {
        return "/".to_owned();
    }
    if rest.starts_with('/') || rest.starts_with('?') {
        rest.to_owned()
    } else {
        format!("/{rest}")
    }
}

fn rewrite_trusted_ingress_location(
    upstream_response: &mut ResponseHeader,
    ctx: &PingoraContext,
) -> PingoraResult<()> {
    let Some(public_origin) = ctx.public_origin.as_deref() else {
        return Ok(());
    };
    let Some(location) = upstream_response
        .headers
        .get("location")
        .and_then(|value| value.to_str().ok())
    else {
        return Ok(());
    };
    let Some(rewritten) = trusted_ingress_location(location, public_origin) else {
        return Ok(());
    };
    upstream_response.remove_header("location");
    upstream_response.insert_header("location", rewritten)?;
    Ok(())
}

fn trusted_ingress_location(location: &str, public_origin: &str) -> Option<String> {
    if location == "/ui" || location.starts_with("/ui/") || location.starts_with("/ui?") {
        return Some(format!("{public_origin}{location}"));
    }
    let uri = location.parse::<Uri>().ok()?;
    let path_and_query = uri.path_and_query()?.as_str();
    if path_and_query == "/ui"
        || path_and_query.starts_with("/ui/")
        || path_and_query.starts_with("/ui?")
    {
        Some(format!("{public_origin}{path_and_query}"))
    } else {
        None
    }
}

fn bypass_gateway_governance_for_passthrough(route: Route, litellm_passthrough: bool) -> bool {
    litellm_passthrough && route == Route::LiteLlmPassthrough
}

// Credential mappings are not an ownership registry. Until batch objects are
// bound to Relayna callers, only caller-owned upstream credentials may manage
// them. Check the namespace, including wildcard fallback/trailing-slash paths.
fn governed_batch_lifecycle_denied(method: &http::Method, path: &str) -> bool {
    let collection = "/v1/messages/batches";
    (path == collection && method != http::Method::POST)
        || path.starts_with("/v1/messages/batches/")
}

fn sensitive_litellm_passthrough_authorized(
    exposure: Option<LiteLlmSensitiveRouteExposure>,
    entra_identity: Option<&EntraIdentityContext>,
) -> bool {
    match exposure {
        Some(LiteLlmSensitiveRouteExposure::Disabled) => false,
        Some(LiteLlmSensitiveRouteExposure::OperatorOnly) => entra_identity.is_some(),
        Some(LiteLlmSensitiveRouteExposure::ExplicitlyExposed)
        | Some(LiteLlmSensitiveRouteExposure::TrustedIngress)
        | None => true,
    }
}

fn rewrite_service_wildcard_uri(
    upstream_request: &mut RequestHeader,
    service_name: &str,
    route_pattern: Option<&str>,
) -> PingoraResult<()> {
    let Some(path_and_query) = upstream_request
        .uri
        .path_and_query()
        .map(|value| value.as_str())
    else {
        return Ok(());
    };
    let Some(rewritten) = route_pattern
        .and_then(|pattern| route_pattern_wildcard_suffix(path_and_query, pattern))
        .or_else(|| service_wildcard_suffix(path_and_query, service_name))
    else {
        return Ok(());
    };
    let uri = Uri::builder()
        .path_and_query(rewritten)
        .build()
        .map_err(|_| {
            pingora_core::Error::explain(
                pingora_core::ErrorType::InvalidHTTPHeader,
                "invalid rewritten service upstream URI",
            )
        })?;
    upstream_request.set_uri(uri);
    Ok(())
}

fn should_check_service_routes(path: &str) -> bool {
    !path.starts_with("/v1/") && !path.starts_with("/providers/openai/")
}

fn apply_registered_service_identity(
    features: &mut gateway_core::GenerationFeatures,
    matched: &RouteMatch,
    ctx: &PingoraContext,
) {
    // The SDK's stateless tools/call envelope has no OpenAI tools array.
    if matches!(&ctx.task_operation, Some(TaskOperation::Mcp(method)) if method == "tools/call") {
        features.tools = true;
    }
    if ctx.provider_managed_service
        || ctx.access.is_task_service()
        || features.service_name.is_none()
    {
        features.service_name.clone_from(&matched.service_name);
    }
}

#[derive(Debug)]
enum TaskOperation {
    Submit,
    Mcp(String),
    Cancel(String),
    Interact {
        task_id: String,
        target: Option<task_api::InteractionTarget>,
    },
    Usage(String),
    Read,
    Events,
    Output(String, task_api::Output),
}

impl TaskOperation {
    fn expects_receipt(&self) -> bool {
        matches!(self, Self::Submit | Self::Cancel(_) | Self::Interact { .. })
    }
}

fn task_operation(method: &http::Method, path: &str, conversation: bool) -> Option<TaskOperation> {
    match (method.as_str(), path) {
        ("POST", "/tasks") => return Some(TaskOperation::Submit),
        ("GET", "/relayna/capabilities") => return Some(TaskOperation::Read),
        _ => {}
    }
    let (operation, rest) = path.strip_prefix('/')?.split_once('/')?;
    if operation == "tasks" {
        let (task_id, suffix) = rest.split_once('/')?;
        if valid_task_id(task_id) {
            return match (method.as_str(), suffix) {
                ("POST", "cancel") => Some(TaskOperation::Cancel(task_id.to_owned())),
                ("POST", "interactions") => Some(TaskOperation::Interact {
                    task_id: task_id.to_owned(),
                    target: None,
                }),
                ("GET", "usage") => Some(TaskOperation::Usage(task_id.to_owned())),
                ("GET", "revisions/usage") if conversation => Some(TaskOperation::Output(
                    task_id.to_owned(),
                    task_api::Output::RevisionUsage,
                )),
                ("GET", "result") => Some(TaskOperation::Output(
                    task_id.to_owned(),
                    task_api::Output::Result,
                )),
                ("GET", "artifacts") => Some(TaskOperation::Output(
                    task_id.to_owned(),
                    task_api::Output::Artifacts,
                )),
                ("GET", _) => suffix
                    .strip_prefix("artifacts/")
                    .filter(|name| valid_artifact_name(name))
                    .map(|name| {
                        TaskOperation::Output(
                            task_id.to_owned(),
                            task_api::Output::Download(name.to_owned()),
                        )
                    }),
                _ => None,
            };
        }
    } else if method == http::Method::GET && valid_task_id(rest) {
        return match operation {
            "status" | "history" => Some(TaskOperation::Read),
            "events" => Some(TaskOperation::Events),
            _ => None,
        };
    }
    None
}

pub(super) fn require_service_grant(policy: &KeyPolicy, matched: &RouteMatch) -> GatewayResult<()> {
    if matched
        .service_name
        .as_ref()
        .is_some_and(|name| policy.allowed_services.contains(name))
    {
        Ok(())
    } else {
        Err(GatewayError::PolicyDenied)
    }
}

fn authorize_task_service(
    policy: &KeyPolicy,
    matched: &RouteMatch,
    operation: Option<&TaskOperation>,
    body_empty: bool,
    content_type: Option<&str>,
) -> GatewayResult<()> {
    require_service_grant(policy, matched)?;
    match operation {
        Some(TaskOperation::Events) if !policy.allow_streaming => Err(GatewayError::PolicyDenied),
        Some(TaskOperation::Interact { .. })
            if body_empty || !content_type.is_some_and(is_json_content_type) =>
        {
            Err(GatewayError::InvalidTaskInteraction)
        }
        Some(TaskOperation::Cancel(_) | TaskOperation::Usage(_) | TaskOperation::Output(..))
            if !body_empty =>
        {
            Err(GatewayError::UnsupportedRoute)
        }
        Some(_) => Ok(()),
        None => Err(GatewayError::UnsupportedRoute),
    }
}

fn accepted_task_id(ctx: &PingoraContext, status_code: u16) -> Option<String> {
    let operation = ctx.task_operation.as_ref()?;
    if !operation.expects_receipt()
        || status_code != 202
        || ctx.traffic.diagnostics.upstream_status != Some(202)
        || ctx.response_body_prefix.len() > 1024
        || ctx.response_body_prefix.len() != ctx.response_bytes_seen
    {
        return None;
    }
    if let TaskOperation::Interact { task_id, target } = operation {
        return target
            .as_ref()?
            .matches_receipt(task_id, &ctx.response_body_prefix)
            .then(|| task_id.clone());
    }
    #[derive(serde::Deserialize)]
    struct TaskAcceptance {
        task_id: String,
    }
    let accepted: TaskAcceptance = serde_json::from_slice(&ctx.response_body_prefix).ok()?;
    if matches!(operation, TaskOperation::Cancel(task_id) if *task_id != accepted.task_id)
        || ctx
            .validated_submission_id
            .as_ref()
            .is_some_and(|id| *id != accepted.task_id)
    {
        return None;
    }
    valid_task_id(&accepted.task_id).then_some(accepted.task_id)
}

fn apply_litellm_limits_to_match(
    matched: &mut RouteMatch,
    limits: gateway_core::LiteLlmRouteLimits,
) -> GatewayResult<()> {
    matched.timeout_ms =
        u64::try_from(limits.timeout_ms).map_err(|_| GatewayError::InvalidConfiguration)?;
    matched.max_body_bytes = usize::try_from(limits.max_request_body_bytes)
        .map_err(|_| GatewayError::InvalidConfiguration)?;
    matched.max_response_body_bytes = usize::try_from(limits.max_response_body_bytes)
        .map_err(|_| GatewayError::InvalidConfiguration)?;
    Ok(())
}

fn service_route_match_for_persisted_registration(
    method: &http::Method,
    path: &str,
    service_name: &str,
) -> RouteMatch {
    // A registered service wins before the LiteLLM alias is resolved. Keep the
    // identity used by persisted service policies and derived virtual keys.
    if method == http::Method::POST && path == "/embeddings" {
        return RouteMatch::service(Route::Embeddings, service_name);
    }
    match Route::resolve_match(method, path) {
        Ok(matched) if matched.provider == Provider::InternalService => {
            RouteMatch::service(matched.route, service_name)
        }
        _ => RouteMatch::service(Route::ServiceWildcard, service_name),
    }
}

fn apply_service_registration_runtime_limits(
    matched: &mut RouteMatch,
    timeout_ms: i64,
    max_body_bytes: i64,
) -> PingoraResult<()> {
    matched.timeout_ms = u64::try_from(timeout_ms)
        .map_err(|_| pingora_core::Error::new(ErrorType::InternalError))?;
    matched.max_body_bytes = usize::try_from(max_body_bytes)
        .map_err(|_| pingora_core::Error::new(ErrorType::InternalError))?;
    matched.max_response_body_bytes = usize::MAX;
    Ok(())
}

fn response_usage_tokens(ctx: &PingoraContext) -> (Option<i64>, Option<i64>, Option<i64>) {
    if ctx.access.is_task_service() {
        (None, None, None)
    } else if ctx.foundry.is_some() && ctx.is_streaming {
        ctx.foundry_usage.tokens
    } else {
        extract_usage_tokens(&ctx.response_body_prefix)
    }
}

fn observe_response_body_chunk(ctx: &mut PingoraContext, body: &[u8]) {
    if ctx.foundry.is_some() && ctx.is_streaming {
        ctx.foundry_usage.feed(body);
    }
    if ctx.is_streaming && !ctx.first_chunk_recorded {
        ctx.first_chunk_recorded = true;
        let latency_ms = u64::try_from(ctx.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        gateway_telemetry::record_first_token_latency_ms(latency_ms);
    }
    if ctx.response_body_prefix.len() < 65_536 {
        let remaining = 65_536 - ctx.response_body_prefix.len();
        ctx.response_body_prefix
            .extend_from_slice(&body[..body.len().min(remaining)]);
    }
}

fn apply_post_call_guardrails(
    body: &mut Option<Bytes>,
    end_of_stream: bool,
    ctx: &mut PingoraContext,
) -> GatewayResult<()> {
    let Some(plan) = ctx
        .post_guardrail_plan
        .as_ref()
        .filter(|plan| !plan.entries.is_empty())
    else {
        return Ok(());
    };
    let Some(rewriter) = ctx.response_rewriter.as_mut() else {
        return Ok(());
    };
    if !end_of_stream {
        rewriter.append_chunk(body.as_ref())?;
        // None signals end-of-body to Pingora. Hold back every partial response.
        *body = Some(Bytes::new());
        return Ok(());
    }

    let raw_body = rewriter.finish_with_chunk(body.take())?;
    let Some(context) = ctx.guardrail_context.as_ref() else {
        *body = Some(raw_body);
        return Ok(());
    };
    let Ok(response_json) = serde_json::from_slice::<serde_json::Value>(&raw_body) else {
        *body = Some(raw_body);
        return Ok(());
    };
    // The parsed value owns its data. Keep the admission charge through
    // serialization but release the original input before running handlers.
    drop(raw_body);
    let executor = guardrail_executor_for_definitions(&ctx.guardrail_definitions);
    let execution = executor.execute(
        plan,
        GuardrailMode::PostCall,
        context.clone(),
        None,
        Some(response_json),
    )?;
    let events =
        execution_events_from_records(&execution.context, &execution.records, Timestamp::now());
    let rewritten = crate::body_rewrite::serialize_with_admission(
        &execution.response.unwrap_or(serde_json::Value::Null),
        ctx.route_match
            .as_ref()
            .map_or(usize::MAX, |matched| matched.max_response_body_bytes),
        ctx.response_body_lease.as_mut(),
        GatewayError::ResponseBodyTooLarge,
    )?;
    ctx.guardrail_events.extend(events);
    *body = Some(Bytes::from(rewritten));
    Ok(())
}

fn apply_streaming_guardrails(
    body: &mut Option<Bytes>,
    end_of_stream: bool,
    ctx: &mut PingoraContext,
) {
    if ctx.guardrail_error.is_some() {
        *body = Some(Bytes::new());
        return;
    }
    // Pingora may deliver EOF separately. Any pending bytes still need the
    // configured checks, but an empty notification alone is not another event.
    if body.as_ref().is_none_or(Bytes::is_empty)
        && (!end_of_stream || ctx.guardrail_stream_holdback.is_empty())
    {
        return;
    }
    let mut combined = std::mem::take(&mut ctx.guardrail_stream_holdback);
    if let Some(chunk) = body.take() {
        combined.extend_from_slice(&chunk);
    }
    // A UTF-8 scalar may span chunks. Keep an incomplete suffix in the
    // holdback and reject malformed input or an incomplete final scalar.
    let text = match std::str::from_utf8(&combined) {
        Ok(text) => text,
        Err(error) if !end_of_stream && error.error_len().is_none() => {
            std::str::from_utf8(&combined[..error.valid_up_to()]).expect("valid UTF-8 prefix")
        }
        Err(_) => {
            ctx.guardrail_error = Some(GatewayError::GuardrailUnavailable);
            *body = Some(Bytes::new());
            return;
        }
    };
    let split_at = if end_of_stream {
        text.len()
    } else if text.len() <= 64 {
        0
    } else {
        text.char_indices()
            .rev()
            .nth(64)
            .map(|(index, _)| index)
            .unwrap_or(0)
    };
    let (redacted, _) = redact_pii_text(&text[..split_at]);
    ctx.guardrail_stream_holdback = combined.split_off(split_at);
    drop(combined);
    if let (Some(plan), Some(context)) = (
        ctx.during_guardrail_plan.as_ref(),
        ctx.guardrail_context.as_ref(),
    ) {
        let executor = guardrail_executor_for_definitions(&ctx.guardrail_definitions);
        // Keep the last successful context for diagnostics if the check fails.
        match executor.execute(
            plan,
            GuardrailMode::DuringCall,
            context.clone(),
            None,
            Some(serde_json::Value::String(redacted)),
        ) {
            Ok(execution) => {
                ctx.guardrail_events.extend(execution_events_from_records(
                    &execution.context,
                    &execution.records,
                    Timestamp::now(),
                ));
                ctx.guardrail_context = Some(execution.context);
                *body = Some(match execution.response {
                    Some(serde_json::Value::String(output)) => Bytes::from(output),
                    _ => Bytes::new(),
                });
            }
            Err(error) => {
                ctx.guardrail_stream_holdback.clear();
                ctx.guardrail_error = Some(error);
                *body = Some(Bytes::new());
            }
        }
    } else {
        *body = Some(Bytes::from(redacted));
    }
}

fn guardrail_plan_names_match(left: &GuardrailPlan, right: &GuardrailPlan) -> bool {
    left.entries
        .iter()
        .map(|entry| entry.definition.name.as_str())
        .eq(right
            .entries
            .iter()
            .map(|entry| entry.definition.name.as_str()))
}

fn applied_guardrails_header(ctx: &PingoraContext) -> String {
    ctx.pre_guardrail_plan
        .iter()
        .chain(ctx.post_guardrail_plan.iter())
        .chain(ctx.during_guardrail_plan.iter())
        .flat_map(|plan| plan.entries.iter())
        .map(|entry| entry.definition.name.as_str())
        .fold(Vec::<&str>::new(), |mut names, name| {
            if !names.contains(&name) {
                names.push(name);
            }
            names
        })
        .join(",")
}

fn log_format(headers: &http::HeaderMap) -> Format {
    let mut mime = headers.get_all(header::CONTENT_TYPE).iter();
    let first = mime.next().and_then(|v| v.to_str().ok());
    Format::classify(
        first,
        mime.next().is_some() || headers.contains_key(header::CONTENT_ENCODING),
    )
}

fn provider_for_usage(ctx: &PingoraContext) -> Provider {
    if ctx.fallback_count > 0 {
        return Provider::LiteLlm;
    }
    ctx.route_match
        .as_ref()
        .map(|matched| matched.provider)
        .unwrap_or(Provider::LiteLlm)
}

fn retain_request_metadata_workspace(
    ctx: &mut PingoraContext,
    body: &CompleteRequestBody,
) -> GatewayResult<()> {
    if ctx.foundry.is_none()
        && ctx.service_pricing_rules.is_empty()
        && ctx.route != Some(Route::AnthropicMessageBatches)
        && ctx.pre_guardrail_plan.is_none()
        && ctx.guardrail_context.is_none()
        && body.has_compact_metadata()
    {
        if let Some(lease) = ctx.request_body_lease.as_mut() {
            lease.retain_compact_workspace()?;
        }
    }
    Ok(())
}

// Keep cached analysis inseparable from the immutable bytes it describes.
// A rewrite constructs a new value; unchanged forwarding moves the original.
struct CompleteRequestBody {
    bytes: Bytes,
    generation: Option<gateway_core::GenerationRequestAnalysis>,
    policy_resolved: bool,
    tokens: std::sync::OnceLock<i64>,
}

impl CompleteRequestBody {
    fn has_compact_metadata(&self) -> bool {
        self.generation.as_ref().is_some_and(|analysis| {
            analysis.client_guardrails.is_none()
                && analysis
                    .features
                    .model
                    .as_ref()
                    .map_or(0, String::capacity)
                    .saturating_add(
                        analysis
                            .features
                            .service_name
                            .as_ref()
                            .map_or(0, String::capacity),
                    )
                    <= 4096
        })
    }

    fn new(bytes: Bytes) -> Self {
        Self {
            generation: analyze_generation_request(&bytes),
            policy_resolved: false,
            bytes,
            tokens: std::sync::OnceLock::new(),
        }
    }

    fn features(&self) -> gateway_core::GenerationFeatures {
        self.generation
            .as_ref()
            .map(|analysis| analysis.features.clone())
            .unwrap_or_default()
    }

    fn estimated_tokens(&self) -> i64 {
        *self
            .tokens
            .get_or_init(|| estimate_generation_tokens(&self.bytes))
    }
}

fn check_complete_request_policy(
    policy: &KeyPolicy,
    matched: &RouteMatch,
    analyzed: &CompleteRequestBody,
    features: &gateway_core::GenerationFeatures,
) -> GatewayResult<()> {
    let body = &analyzed.bytes;
    if body.len() > matched.max_body_bytes {
        return Err(GatewayError::RequestBodyTooLarge);
    }
    // A body selector cannot substitute for the registration selected by the route.
    // Recheck after any model-specific policy merge or body rewrite.
    if matched.service_name.is_some() && !policy.allowed_services.is_empty() {
        require_service_grant(policy, matched)?;
    }
    let audio = matched.route == Route::LiteLlmAudioTranscriptions;
    // Text token heuristics cannot meter audio or bound the transcript.
    if audio
        && (features.model.is_none()
            || policy.max_input_tokens_per_request.is_some()
            || policy.max_output_tokens_per_request.is_some()
            || policy.tpm_limit.is_some())
    {
        return Err(GatewayError::PolicyDenied);
    }
    let generation = matches!(
        matched.route,
        Route::ChatCompletions
            | Route::Responses
            | Route::AnthropicMessages
            | Route::LiteLlmEmbeddings
            | Route::LiteLlmRerank
    );
    let malformed_metadata = !audio
        && analyzed.generation.is_none()
        && serde_json::from_slice::<serde_json::Value>(body).is_ok_and(|value| value.is_object());
    if malformed_metadata
        || (generation && analyzed.generation.is_none())
        || ((generation || (!body.is_empty() && matched.route != Route::AnthropicMessageBatches))
            && !policy.allowed_models.is_empty()
            && features.model.is_none())
    {
        return Err(GatewayError::PolicyDenied);
    }
    if matched.route == Route::AnthropicMessageBatches && !body.is_empty() {
        for feature in batch_request_features(body)? {
            if !policy.allowed_models.is_empty() && feature.model.is_none() {
                return Err(GatewayError::PolicyDenied);
            }
            evaluate_policy(policy, matched.route, matched.provider, &feature)?;
        }
    } else {
        evaluate_policy(policy, matched.route, matched.provider, features)?;
    }

    evaluate_policy_limits(
        policy,
        Timestamp::now(),
        i64::try_from(body.len()).ok(),
        None,
        policy
            .max_input_tokens_per_request
            .and_then(|_| i32::try_from(analyzed.estimated_tokens()).ok()),
        None,
        matched.estimated_cost_usd,
    )?;
    gateway_core::policies::enforce_output_token_limit(policy, matched.route, body)
}

fn batch_request_features(body: &[u8]) -> GatewayResult<Vec<gateway_core::GenerationFeatures>> {
    let value: serde_json::Value =
        serde_json::from_slice(body).map_err(|_| GatewayError::PolicyDenied)?;
    let entries = value
        .get("requests")
        .and_then(serde_json::Value::as_array)
        .filter(|entries| !entries.is_empty())
        .ok_or(GatewayError::PolicyDenied)?;
    entries
        .iter()
        .map(|entry| {
            let params = entry.get("params").ok_or(GatewayError::PolicyDenied)?;
            let bytes = serde_json::to_vec(params).map_err(|_| GatewayError::PolicyDenied)?;
            let analysis = analyze_generation_request(&bytes).ok_or(GatewayError::PolicyDenied)?;
            if analysis.features.model.is_none() {
                return Err(GatewayError::PolicyDenied);
            }
            Ok(analysis.features)
        })
        .collect()
}

fn bind_request_body_admission(
    body: &mut Option<Bytes>,
    ctx: &mut PingoraContext,
) -> PingoraResult<()> {
    // Buffered requests must be copied only after guardrails and final body
    // admission. Even an authorized reveal cannot undo a guardrail rewrite.
    if let Some(capture) = &mut ctx.capture {
        capture.request(body.as_deref().unwrap_or_default(), true);
    }
    let Some(lease) = ctx.request_body_lease.take() else {
        return Ok(());
    };
    let Some(buffer) = body.take() else {
        return Ok(());
    };
    match lease.into_bytes(buffer) {
        Ok(buffer) => *body = Some(buffer),
        Err(error) => {
            ctx.guardrail_error = Some(error);
            *body = Some(Bytes::new());
            return Err(PingoraError::new(ErrorType::InternalError));
        }
    }
    Ok(())
}

fn managed_service_request_can_stream(ctx: &PingoraContext) -> bool {
    if ctx
        .route
        .is_some_and(gateway_core::is_litellm_canonical_route)
    {
        return false;
    }
    let Some(policy) = ctx.policy.as_ref() else {
        return false;
    };
    if !policy.allowed_models.is_empty()
        || !policy.allow_streaming
        || !policy.allow_tools
        || policy.tpm_limit.is_some()
        || policy.max_input_tokens_per_request.is_some()
        || policy.max_output_tokens_per_request.is_some()
    {
        return false;
    }
    let is_service = ctx
        .route_match
        .as_ref()
        .and_then(|matched| matched.service_name.as_ref())
        .is_some();
    let is_non_json = ctx
        .request_content_type
        .as_deref()
        .is_some_and(|content_type| !is_json_content_type(content_type));
    if ctx.foundry.is_some()
        || ctx.global_task.is_some()
        || !is_service
        || !is_non_json
        || ctx.policy.is_none()
        || !ctx.service_pricing_rules.is_empty()
    {
        return false;
    }
    resolve_guardrail_plan(GuardrailPlanRequest {
        mode: GuardrailMode::PreCall,
        definitions: ctx.guardrail_definitions.clone(),
        policies: GuardrailPolicySet {
            key_policy: ctx.guardrail_policy.clone(),
            ..GuardrailPolicySet::default()
        },
        client_requested_guardrails: Vec::new(),
    })
    .is_ok_and(|plan| plan.entries.is_empty())
}

fn is_json_content_type(content_type: &str) -> bool {
    content_type.split(';').next().is_some_and(|media_type| {
        let media_type = media_type.trim().to_ascii_lowercase();
        media_type == "application/json" || media_type.ends_with("+json")
    })
}

fn response_buffer_reservation_bytes(
    upstream_response: &ResponseHeader,
    unknown_length_reservation: usize,
) -> usize {
    upstream_response
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(unknown_length_reservation)
}

fn validated_service_version(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 64
        || !bytes[0].is_ascii_alphanumeric()
        || bytes[1..]
            .iter()
            .any(|byte| !byte.is_ascii_alphanumeric() && !matches!(byte, b'.' | b'_' | b'+' | b'-'))
    {
        return None;
    }
    Some(value.to_owned())
}

fn capture_service_version(upstream_response: &ResponseHeader, ctx: &mut PingoraContext) {
    if ctx
        .route_match
        .as_ref()
        .and_then(|matched| matched.service_name.as_ref())
        .is_none()
    {
        return;
    }
    ctx.service_version = upstream_response
        .headers
        .get("x-relayna-service-version")
        .and_then(|value| value.to_str().ok())
        .and_then(validated_service_version);
}

#[derive(Debug, Clone, PartialEq)]
struct ResolvedUsageCost {
    estimated_cost_usd: Option<f64>,
    cost_source: Option<String>,
    cost_mode: Option<ServiceCostMode>,
    pricing_rule_name: Option<String>,
}

async fn audio_transcription_analysis(
    body: &[u8],
    content_type: Option<&str>,
) -> Option<gateway_core::GenerationRequestAnalysis> {
    let boundary = multra::parse_boundary(content_type?).ok()?;
    let mut multipart = Multipart::with_reader(body, boundary);
    let mut model = None;
    let mut stream = None;

    // Inspect the complete form so fields after the audio can select policy,
    // and reject ambiguous selectors before forwarding the original upload.
    while let Some(mut field) = multipart.next_field().await.ok()? {
        let name = field.name().unwrap_or_default();
        // LiteLLM also recognizes field names with a trailing [].
        let target = match name.strip_suffix("[]").unwrap_or(name) {
            "model" if name == "model" => &mut model,
            "stream" if name == "stream" => &mut stream,
            "model"
            | "stream"
            | "extra_body"
            | "api_base"
            | "base_url"
            | "custom_llm_provider"
            | "api_key"
            | "azure_ad_token"
            | "extra_headers" => return None,
            _ => continue,
        };
        if target.is_some() || field.file_name().is_some() {
            return None;
        }
        let mut value = Vec::new();
        while let Some(chunk) = field.chunk().await.ok()? {
            if value.len().saturating_add(chunk.len()) > 1024 {
                return None;
            }
            value.extend_from_slice(&chunk);
        }
        *target = Some(String::from_utf8(value).ok()?);
    }

    let model = model.filter(|value| !value.is_empty() && value.trim() == value)?;
    let stream = match stream
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        None | Some("" | "false" | "0" | "off" | "no" | "n" | "f") => false,
        Some("true" | "1" | "on" | "yes" | "y" | "t") => true,
        _ => return None,
    };
    Some(gateway_core::GenerationRequestAnalysis {
        features: gateway_core::GenerationFeatures {
            model: Some(model),
            stream,
            ..Default::default()
        },
        client_guardrails: None,
    })
}

async fn service_pricing_selector(
    body: &[u8],
    content_type: Option<&str>,
    max_body_bytes: usize,
) -> Option<serde_json::Value> {
    let boundary = content_type.and_then(|value| multra::parse_boundary(value).ok());
    let Some(boundary) = boundary else {
        return serde_json::from_slice(body).ok();
    };

    let whole_stream_limit = u64::try_from(max_body_bytes).unwrap_or(u64::MAX);
    let constraints = Constraints::new().size_limit(
        SizeLimit::new()
            .whole_stream(whole_stream_limit)
            .per_field(whole_stream_limit),
    );
    // The request rewriter already owns this bounded body. Multra borrows it
    // and drains file fields without copying them into selector metadata.
    let mut multipart = Multipart::with_reader_and_constraints(body, boundary, constraints);
    let mut selector = serde_json::Map::new();
    let mut retained_bytes = 0_usize;
    let mut retained_fields = 0_usize;

    loop {
        let mut field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(_) => return None,
        };
        let name = field
            .name()
            .filter(|name| name.len() <= MAX_MULTIPART_PRICING_FIELD_NAME_BYTES)
            .map(ToOwned::to_owned);
        let retain = field.file_name().is_none()
            && name.is_some()
            && retained_fields < MAX_MULTIPART_PRICING_FIELDS;
        let mut value = Vec::new();
        let mut oversized = false;

        loop {
            let chunk = match field.chunk().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(_) => return None,
            };
            if !retain || oversized {
                continue;
            }
            let field_len = value.len().saturating_add(chunk.len());
            let total_len = retained_bytes.saturating_add(field_len);
            if field_len > MAX_MULTIPART_PRICING_FIELD_VALUE_BYTES
                || total_len > MAX_MULTIPART_PRICING_METADATA_BYTES
            {
                value.clear();
                oversized = true;
                continue;
            }
            value.extend_from_slice(&chunk);
        }

        if !retain || oversized {
            continue;
        }
        retained_fields = retained_fields.saturating_add(1);
        let Ok(value) = String::from_utf8(value) else {
            continue;
        };
        retained_bytes = retained_bytes.saturating_add(value.len());
        let Some(name) = name else {
            continue;
        };
        selector.insert(name, value.into());
    }

    Some(serde_json::Value::Object(selector))
}

fn prepare_service_cost_for_ctx(ctx: &mut PingoraContext) {
    let Some(matched) = ctx.route_match.as_mut() else {
        return;
    };
    if matched.provider != Provider::InternalService
        || gateway_core::is_litellm_canonical_route(matched.route)
    {
        return;
    }
    let base = ctx
        .resolved_endpoint_cost
        .clone()
        .unwrap_or(ResolvedServiceCost {
            pricing_rule_fingerprint: None,
            cost_mode: ctx.service_cost_mode.unwrap_or(ServiceCostMode::None),
            estimated_cost_usd: ctx.service_estimated_cost_usd,
            pricing_rule_name: None,
        });
    if ctx.resolved_endpoint_cost.is_some() && base.cost_mode == ServiceCostMode::None {
        matched.estimated_cost_usd = None;
        ctx.resolved_service_cost = Some(base);
        return;
    }
    matched.estimated_cost_usd = service_preflight_estimated_cost(
        base.cost_mode,
        base.estimated_cost_usd,
        &ctx.service_pricing_rules,
    );
    ctx.resolved_service_cost = Some(base);
}

fn resolve_service_cost_for_ctx(ctx: &mut PingoraContext, selector: Option<&serde_json::Value>) {
    let Some(matched) = ctx.route_match.as_mut() else {
        return;
    };
    if matched.provider != Provider::InternalService
        || gateway_core::is_litellm_canonical_route(matched.route)
    {
        return;
    }
    let base = ctx
        .resolved_endpoint_cost
        .clone()
        .unwrap_or(ResolvedServiceCost {
            pricing_rule_fingerprint: None,
            cost_mode: ctx.service_cost_mode.unwrap_or(ServiceCostMode::None),
            estimated_cost_usd: ctx.service_estimated_cost_usd,
            pricing_rule_name: None,
        });
    if ctx.resolved_endpoint_cost.is_some() && base.cost_mode == ServiceCostMode::None {
        matched.estimated_cost_usd = None;
        ctx.resolved_service_cost = Some(base);
        return;
    }
    let resolved = selector.map_or_else(
        || base.clone(),
        |value| {
            let body_rule_matched =
                matching_service_pricing_rule(value, &ctx.service_pricing_rules).is_some();
            let mut resolved = resolve_service_cost_from_value(
                value,
                base.cost_mode,
                base.estimated_cost_usd,
                &ctx.service_pricing_rules,
            );
            if !body_rule_matched {
                resolved
                    .pricing_rule_name
                    .clone_from(&base.pricing_rule_name);
                resolved
                    .pricing_rule_fingerprint
                    .clone_from(&base.pricing_rule_fingerprint);
            }
            resolved
        },
    );
    matched.estimated_cost_usd = match resolved.cost_mode {
        ServiceCostMode::Fixed => resolved.estimated_cost_usd,
        ServiceCostMode::Passthrough | ServiceCostMode::None => None,
    };
    ctx.resolved_service_cost = Some(resolved);
}

fn configure_service_pricing_context(
    ctx: &mut PingoraContext,
    registration: &gateway_core::ServiceRegistration,
    method: &http::Method,
    public_path: &str,
) {
    ctx.service_cost_mode = Some(registration.cost_mode);
    ctx.service_estimated_cost_usd = registration.estimated_cost_usd;
    ctx.service_pricing_rules = registration.pricing_rules.clone();
    let endpoint_path = ctx
        .global_task
        .as_ref()
        .map(|route| route.endpoint.clone())
        .or_else(|| route_pattern_wildcard_suffix(public_path, &registration.route_pattern))
        .unwrap_or_else(|| public_path.to_owned());
    if registration.access.is_task_service() {
        ctx.task_operation = task_operation(
            method,
            &endpoint_path,
            registration.access.is_conversation_service(),
        );
    }
    ctx.http_method = Some(method.as_str().to_ascii_uppercase());
    ctx.endpoint_path = Some(endpoint_path.clone());
    ctx.endpoint_template =
        matching_openapi_endpoint(method, &endpoint_path, &registration.openapi_endpoints)
            .map(|endpoint| endpoint.path_template.clone());
    ctx.resolved_endpoint_cost = if matches!(
        ctx.task_operation,
        Some(TaskOperation::Usage(_) | TaskOperation::Output(..))
    ) {
        Some(ResolvedServiceCost {
            pricing_rule_fingerprint: None,
            cost_mode: ServiceCostMode::None,
            estimated_cost_usd: None,
            pricing_rule_name: None,
        })
    } else {
        resolve_endpoint_pricing_rule(method, &endpoint_path, &registration.endpoint_pricing_rules)
    };
}

fn resolved_usage_cost(ctx: &PingoraContext) -> ResolvedUsageCost {
    if ctx.socket || ctx.litellm_passthrough || ctx.access.accessa.is_some() {
        return ResolvedUsageCost {
            estimated_cost_usd: None,
            cost_source: Some("none".to_owned()),
            cost_mode: Some(ServiceCostMode::None),
            pricing_rule_name: None,
        };
    }

    if let Some(service_cost) = &ctx.resolved_service_cost {
        let from_rule = service_cost.pricing_rule_name.is_some();
        return match service_cost.cost_mode {
            ServiceCostMode::None => ResolvedUsageCost {
                estimated_cost_usd: None,
                cost_source: Some("none".to_owned()),
                cost_mode: Some(ServiceCostMode::None),
                pricing_rule_name: service_cost.pricing_rule_name.clone(),
            },
            ServiceCostMode::Fixed => ResolvedUsageCost {
                estimated_cost_usd: service_cost.estimated_cost_usd,
                cost_source: Some(
                    if from_rule {
                        "service_pricing_rule_fixed"
                    } else {
                        "service_default_fixed"
                    }
                    .to_owned(),
                ),
                cost_mode: Some(ServiceCostMode::Fixed),
                pricing_rule_name: service_cost.pricing_rule_name.clone(),
            },
            ServiceCostMode::Passthrough => {
                let upstream_cost = if ctx.response_cost_observer.has_input() {
                    ctx.response_cost_observer.cost()
                } else {
                    extract_estimated_cost_usd(&ctx.response_body_prefix)
                };
                ResolvedUsageCost {
                    estimated_cost_usd: upstream_cost,
                    cost_source: Some(
                        if upstream_cost.is_some() {
                            if from_rule {
                                "service_pricing_rule_passthrough"
                            } else {
                                "service_default_passthrough"
                            }
                        } else {
                            "missing_upstream_cost"
                        }
                        .to_owned(),
                    ),
                    cost_mode: Some(ServiceCostMode::Passthrough),
                    pricing_rule_name: service_cost.pricing_rule_name.clone(),
                }
            }
        };
    }

    if let Some(upstream_cost) = extract_estimated_cost_usd(&ctx.response_body_prefix) {
        return ResolvedUsageCost {
            estimated_cost_usd: Some(upstream_cost),
            cost_source: Some("upstream_passthrough".to_owned()),
            cost_mode: None,
            pricing_rule_name: None,
        };
    }

    let route_cost = ctx
        .route_match
        .as_ref()
        .and_then(|matched| matched.estimated_cost_usd);
    ResolvedUsageCost {
        estimated_cost_usd: route_cost,
        cost_source: route_cost.map(|_| "route_default".to_owned()),
        cost_mode: None,
        pricing_rule_name: None,
    }
}

fn debug_bundle_for_ctx(ctx: &PingoraContext, status_code: u16) -> gateway_core::DebugBundle {
    let provider = provider_for_usage(ctx);
    let route = ctx.route;
    let service_name = ctx
        .route_match
        .as_ref()
        .and_then(|matched| matched.service_name.clone());
    let mut selection_trace = vec![format!("provider={}", provider.as_str())];
    if let Some(matched) = &ctx.route_match {
        selection_trace.push(format!("backend={:?}", matched.backend));
        selection_trace.push(format!("timeout_ms={}", matched.timeout_ms));
    }
    if ctx.upstream_timeout {
        selection_trace.push("terminal_error=upstream_timeout".to_owned());
    }
    if let Some(code) = &ctx.traffic.diagnostics.failure_code {
        selection_trace.push(format!("failure_code={code}"));
    }
    if let Some(stage) = &ctx.traffic.diagnostics.failure_stage {
        selection_trace.push(format!("failure_stage={stage}"));
    }
    let fallback_history = if ctx.fallback_count > 0 {
        vec![gateway_core::FallbackAttempt {
            from_provider: Provider::OpenAiCompatible.as_str().to_owned(),
            to_provider: Provider::LiteLlm.as_str().to_owned(),
            reason: "retry_safe_upstream_failure".to_owned(),
            status_code: Some(status_code),
            latency_ms: Some(i64::try_from(ctx.started.elapsed().as_millis()).unwrap_or(i64::MAX)),
        }]
    } else {
        Vec::new()
    };
    gateway_core::DebugBundle {
        request_id: ctx.request_id.clone(),
        project_id: ctx.key.as_ref().and_then(|key| key.project_id),
        route,
        provider: Some(provider),
        service_name,
        trace_id: ctx.trace_id.clone(),
        policy_trace: ctx
            .policy
            .as_ref()
            .map(|policy| {
                vec![
                    format!("policy_version={}", policy.policy_version),
                    format!("deny={}", policy.deny),
                ]
            })
            .unwrap_or_else(|| vec!["policy_not_loaded".to_owned()]),
        guardrail_trace: ctx
            .guardrail_events
            .iter()
            .map(|event| format!("{}:{}", event.mode.as_str(), event.guardrail_name))
            .collect(),
        selection_trace,
        fallback_history,
        upstream_latency_ms: Some(
            i64::try_from(ctx.started.elapsed().as_millis()).unwrap_or(i64::MAX),
        ),
        request_hash: ctx.body_prefix.hash(),
        response_hash: hash_prefix(&ctx.response_body_prefix),
        redaction_version: 1,
        created_at: Timestamp::now(),
    }
}

// Usage and debug records describe only the first 64 KiB, even if a larger
// body is valid JSON. Do not hold that allocation while waiting on upstream.
#[derive(Debug, Default)]
struct RequestPrefix {
    pending: Vec<u8>,
    model: Option<String>,
    hash: Option<String>,
}

impl RequestPrefix {
    const LIMIT: usize = 64 * 1024;

    fn observe(&mut self, chunk: &[u8], end: bool) {
        if self.hash.is_some() {
            return;
        }
        let remaining = Self::LIMIT - self.pending.len();
        let complete = end || chunk.len() >= remaining;
        if complete && self.pending.is_empty() {
            *self = Self::complete(chunk);
            return;
        }
        self.pending
            .extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if complete {
            *self = Self::complete(&self.pending);
        }
    }

    fn complete(body: &[u8]) -> Self {
        let prefix = &body[..body.len().min(Self::LIMIT)];
        Self {
            pending: Vec::new(),
            // A truncated JSON string cannot be a complete model-bearing object.
            model: if prefix.trim_ascii_end().ends_with(b"}") {
                extract_model(prefix)
            } else {
                None
            },
            hash: hash_prefix(prefix),
        }
    }

    // An interrupted upload may leave only a partial prefix.
    fn model(&self) -> Option<String> {
        if self.pending.is_empty() {
            self.model.clone()
        } else {
            extract_model(&self.pending)
        }
    }

    fn hash(&self) -> Option<String> {
        self.hash.clone().or_else(|| hash_prefix(&self.pending))
    }
}

fn hash_prefix(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Some(format!(
        "siphash:{:016x}:len={}",
        hasher.finish(),
        bytes.len()
    ))
}

fn trace_id_from_traceparent(value: &str) -> Option<String> {
    let mut parts = value.split('-');
    let _version = parts.next()?;
    let trace_id = parts.next()?;
    if trace_id.len() == 32
        && trace_id
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        Some(trace_id.to_ascii_lowercase())
    } else {
        None
    }
}

fn service_upstream_from_registration(
    registration: &gateway_core::ServiceRegistration,
) -> GatewayResult<PingoraUpstreamConfig> {
    registration.ensure_routable()?;
    let upstream = PingoraUpstreamConfig::from_base_url(
        registration
            .upstream_base_url
            .as_deref()
            .unwrap_or_default(),
        registration.credential_secret.clone().unwrap_or_default(),
    )?;
    match &registration.provider_binding {
        Some(binding) => upstream.with_credential_header(
            binding.credential_header_mode,
            binding.credential_header_name.clone(),
            binding.credential_header_value_format,
        ),
        None => Ok(upstream),
    }
}

fn is_retry_safe_proxy_error(error: &PingoraError) -> bool {
    if error.esource() != &ErrorSource::Upstream {
        return false;
    }
    matches!(
        error.etype(),
        ErrorType::ReadTimedout | ErrorType::WriteTimedout
    )
}

fn is_upstream_timeout_error(error: &PingoraError) -> bool {
    error.esource() == &ErrorSource::Upstream
        && matches!(
            error.etype(),
            ErrorType::ConnectTimedout
                | ErrorType::TLSHandshakeTimedout
                | ErrorType::ReadTimedout
                | ErrorType::WriteTimedout
        )
}

fn default_proxy_failure_status(error: &PingoraError) -> u16 {
    match error.etype() {
        ErrorType::HTTPStatus(code) => *code,
        _ => match error.esource() {
            ErrorSource::Upstream => 502,
            ErrorSource::Downstream => match error.etype() {
                ErrorType::WriteError | ErrorType::ReadError | ErrorType::ConnectionClosed => 0,
                _ => 400,
            },
            ErrorSource::Internal | ErrorSource::Unset => 500,
        },
    }
}

#[cfg(test)]
fn new_pingora_context_for_tests() -> PingoraContext {
    PingoraContext {
        capture: None,
        capture_started: false,
        runtime_request: None,
        traffic_lease: None,
        foundry: None,
        access: Default::default(),
        socket: false,
        socket_requested: false,
        socket_upgraded: false,
        socket_lease: None,
        managed: None,
        socket_request_frames: None,
        socket_response_frames: None,
        admission_token: None,
        socket_expires_at: 0,
        traffic: TrafficRequest::default(),
        timing_probe: RequestTimingProbe::default(),
        started: Instant::now(),
        request_id: uuid::Uuid::new_v4().to_string(),
        route: None,
        route_match: None,
        key: None,
        customer_id: None,
        entra_identity: None,
        relayna_key_header: ENTRA_DEFAULT_RELAYNA_KEY_HEADER.to_owned(),
        request_content_type: None,
        body_prefix: RequestPrefix::default(),
        body_bytes_seen: 0,
        response_body_prefix: Vec::new(),
        response_cost_observer: Default::default(),
        foundry_usage: Default::default(),
        response_bytes_seen: 0,
        policy: None,
        request_rewriter: None,
        response_rewriter: None,
        upload_slot: None,
        request_body_lease: None,
        response_body_lease: None,
        upstream_lease: None,
        original_upload_read_timeout: None,
        is_streaming: false,
        first_chunk_recorded: false,
        budget_reserved: false,
        request_rate_count: None,
        budget_reserved_at: None,
        reservation_id: uuid::Uuid::new_v4().to_string(),
        task_id: None,
        run_id: None,
        task_usage_service: None,
        task_operation: None,
        global_task: None,
        validated_submission_id: None,
        bridge_principal: None,
        traceparent: None,
        trace_id: None,
        public_origin: None,
        fallback_count: 0,
        terminal_usage_recorded: false,
        terminal_status_code: None,
        upstream_timeout: false,
        service_upstream: None,
        native_upstream: None,
        provider_managed_service: false,
        service_litellm_exposure: None,
        service_route_pattern: None,
        service_version: None,
        http_method: None,
        endpoint_path: None,
        endpoint_template: None,
        service_cost_mode: None,
        service_estimated_cost_usd: None,
        service_pricing_rules: Vec::new(),
        resolved_endpoint_cost: None,
        resolved_service_cost: None,
        pinned_litellm: None,
        litellm_upstream: None,
        litellm_passthrough: false,
        trusted_ingress_passthrough: false,
        direct_litellm_passthrough: false,
        guardrail_definitions: Vec::new(),
        guardrail_policy: GuardrailPolicy::default(),
        pre_guardrail_plan: None,
        post_guardrail_plan: None,
        during_guardrail_plan: None,
        guardrail_context: None,
        guardrail_events: Vec::new(),
        guardrail_error: None,
        guardrail_stream_holdback: Vec::new(),
    }
}

#[cfg(test)]
fn default_auth_runtime_for_tests() -> SharedGatewayAuthRuntime {
    SharedGatewayAuthRuntime::new(GatewayAuthRuntimeConfig::default()).expect("auth runtime")
}

async fn respond_task_output(
    session: &mut Session,
    request_id: &str,
    output: task_api::OutputResponse,
) -> PingoraResult<()> {
    let mut response = ResponseHeader::build(200, Some(7))?;
    let content_type = if let Some(filename) = output.filename {
        response.insert_header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )?;
        "application/octet-stream"
    } else {
        "application/json"
    };
    response.insert_header(header::CONTENT_TYPE, content_type)?;
    response.insert_header(header::CONTENT_LENGTH, output.body.len().to_string())?;
    response.insert_header(header::CACHE_CONTROL, "private, no-store")?;
    response.insert_header("x-content-type-options", "nosniff")?;
    response.insert_header("x-request-id", request_id)?;
    response.insert_header("x-relayna-request-id", request_id)?;
    let has_body = !output.body.is_empty();
    session
        .write_response_header(Box::new(response), !has_body)
        .await?;
    if has_body {
        session.write_response_body(Some(output.body), true).await?;
    }
    Ok(())
}

async fn respond_task_usage(
    session: &mut Session,
    request_id: &str,
    usage: &gateway_core::TaskUsage,
) -> PingoraResult<()> {
    let body =
        serde_json::to_vec(usage).map_err(|_| PingoraError::new(ErrorType::InternalError))?;
    let mut response = ResponseHeader::build(200, Some(5))?;
    response.insert_header(header::CONTENT_TYPE, "application/json")?;
    response.insert_header(header::CONTENT_LENGTH, body.len().to_string())?;
    response.insert_header(header::CACHE_CONTROL, "private, no-store")?;
    response.insert_header("x-request-id", request_id)?;
    response.insert_header("x-relayna-request-id", request_id)?;
    session
        .write_response_header(Box::new(response), false)
        .await?;
    session
        .write_response_body(Some(Bytes::from(body)), true)
        .await
}

async fn respond_error(
    session: &mut Session,
    error: GatewayError,
    ctx: &mut PingoraContext,
) -> PingoraResult<()> {
    ctx.upload_slot.take();
    if matches!(
        error,
        GatewayError::AuthenticationOverloaded | GatewayError::SourceRateLimitExceeded
    ) {
        gateway_telemetry::record_auth_admission_rejection("proxy", error.code());
    }
    traffic_gateway_error(ctx, &error);
    let close_connection = ctx.guardrail_error.is_some()
        || matches!(
            error,
            GatewayError::UpstreamTimeout
                | GatewayError::UpstreamConnection
                | GatewayError::AuthenticationOverloaded
                | GatewayError::SourceRateLimitExceeded
                | GatewayError::MalformedAuthorization
        );
    let (response, body) = gateway_error_response(error, &ctx.request_id)?;
    if close_connection {
        // Pingora derives the HTTP/1 Connection header from session reuse state.
        session.as_downstream_mut().set_keepalive(None);
    }
    session
        .write_response_header(Box::new(response), false)
        .await?;
    session.write_response_body(Some(body), true).await
}

fn gateway_error_response(
    error: GatewayError,
    request_id: &str,
) -> PingoraResult<(ResponseHeader, Bytes)> {
    let error_body = error.body(request_id);
    let retry = error_body.error.retry_after_seconds;
    let body = serde_json::to_vec(&error_body).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = ResponseHeader::build(error.status_code().as_u16(), Some(4))?;
    response.insert_header(header::CONTENT_TYPE, "application/json")?;
    response.insert_header(header::CONTENT_LENGTH, body.len().to_string())?;
    response.insert_header(header::CACHE_CONTROL, "private, no-store")?;
    response.insert_header("x-request-id", request_id)?;
    response.insert_header("x-relayna-request-id", request_id)?;
    if let Some(seconds) = retry {
        response.insert_header(header::RETRY_AFTER, seconds.to_string())?;
    }
    Ok((response, Bytes::from(body)))
}

fn elapsed_ms(ctx: &PingoraContext) -> i64 {
    i64::try_from(ctx.started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

fn finish_attempt_timing(ctx: &mut PingoraContext) {
    let elapsed = elapsed_ms(ctx);
    if let Some(timing) = ctx.traffic.upstream_timings.last_mut() {
        timing
            .total_ms
            .get_or_insert(elapsed.saturating_sub(timing.started_elapsed_ms));
    }
}

fn update_routing_diagnostics(ctx: &mut PingoraContext) {
    ctx.traffic.diagnostics.protocol = Some(
        if ctx.socket || ctx.socket_requested {
            "websocket"
        } else {
            "http"
        }
        .into(),
    );
    if let Some(runtime) = &mut ctx.runtime_request {
        runtime.set_transport(if ctx.socket || ctx.socket_requested {
            gateway_telemetry::RuntimeTransport::WebSocket
        } else if ctx.is_streaming || ctx.traffic.streaming {
            gateway_telemetry::RuntimeTransport::Sse
        } else {
            gateway_telemetry::RuntimeTransport::Http
        });
    }
    ctx.traffic.diagnostics.routing_mode = if ctx.litellm_passthrough {
        Some("litellm_passthrough".into())
    } else if ctx.route_match.is_some() {
        Some("managed_by_gateway".into())
    } else {
        None
    };
}

/// Coalesce progress until the next Traffic poll, without retaining payloads.
fn websocket_activity(ctx: &mut PingoraContext, upstream: bool, bytes: usize) {
    if bytes == 0 {
        return;
    }
    let Some(socket) = &mut ctx.traffic.diagnostics.websocket else {
        return;
    };
    let now = Timestamp::now();
    if upstream {
        socket.upstream_bytes = socket.upstream_bytes.saturating_add(bytes as u64);
        socket.last_upstream_activity_at = Some(now);
        if let Some(frames) = &ctx.socket_response_frames {
            socket.upstream_frames = frames.frames;
            socket.upstream_close_frame = frames.close_seen;
        }
    } else {
        socket.client_bytes = socket.client_bytes.saturating_add(bytes as u64);
        socket.last_client_activity_at = Some(now);
        if let Some(frames) = &ctx.socket_request_frames {
            socket.client_frames = frames.frames;
            socket.client_close_frame = frames.close_seen;
        }
    }
    socket.observed_at = Some(now);
    socket.duration_ms = socket
        .opened_at
        .map_or(0, |start| (now - start).whole_milliseconds().max(0) as u64);
    ctx.traffic.elapsed_ms = elapsed_ms(ctx);
    gateway_core::traffic::monitor().publish_socket_progress(&ctx.traffic);
}

fn traffic_step(ctx: &mut PingoraContext, stage: &str) {
    update_routing_diagnostics(ctx);
    ctx.traffic.endpoint = ctx
        .endpoint_template
        .clone()
        .or_else(|| ctx.route.map(|route| route.as_str().into()))
        .map(|value| value.chars().take(256).collect());
    ctx.traffic.service = ctx.route_match.as_ref().and_then(|matched| {
        matched
            .service_name
            .as_ref()
            .map(|name| name.chars().take(256).collect())
    });
    ctx.traffic.provider = ctx
        .route_match
        .as_ref()
        .map(|_| provider_for_usage(ctx).as_str().into());
    ctx.traffic.key_prefix = ctx
        .key
        .as_ref()
        .map(|key| key.key_prefix.chars().take(16).collect());
    ctx.traffic.key_id = ctx.key.as_ref().map(|key| key.key_id);
    ctx.traffic.project_id = ctx.key.as_ref().and_then(|key| key.project_id);
    let elapsed = i64::try_from(ctx.started.elapsed().as_millis()).unwrap_or(i64::MAX);
    ctx.traffic.step(stage, elapsed, None);
}

fn traffic_gateway_error(ctx: &mut PingoraContext, error: &GatewayError) {
    if let Some(profile) = &mut ctx.traffic.diagnostics.authentication_profile {
        profile.outcome = match profile.outcome.as_str() {
            "credential_pending" => "credential_failed",
            "selection_pending" => "selection_failed",
            "identity_pending" => "identity_failed",
            other => other,
        }
        .to_owned();
    }
    if let Some(identity) = &mut ctx.traffic.diagnostics.entra {
        if identity.verification == "pending" {
            identity.verification = "failed".into();
        }
    }
    update_routing_diagnostics(ctx);
    // Body filters may run after peer selection; classify their actual failure stage.
    let stage = match error {
        GatewayError::GatewayOverloaded | GatewayError::RequestBodyTooLarge => {
            Some("body_admission")
        }
        GatewayError::AuthenticationOverloaded | GatewayError::SourceRateLimitExceeded => {
            Some("authentication_admission")
        }
        GatewayError::RateLimitExceeded { .. } | GatewayError::TokenRateLimitExceeded { .. } => {
            Some("rate_limit")
        }
        GatewayError::PolicyDenied if ctx.traffic.stage == "upstream_request_prepared" => {
            Some("policy")
        }
        GatewayError::BudgetExceeded => Some("budget"),
        GatewayError::ResponseBodyTooLarge => Some("response_body"),
        GatewayError::GuardrailBlocked
        | GatewayError::GuardrailUnavailable
        | GatewayError::GuardrailForbidden
        | GatewayError::InvalidGuardrailRequest => Some("guardrail"),
        _ => None,
    };
    if let Some(stage) = stage {
        traffic_step(ctx, stage);
    }
    ctx.terminal_status_code = Some(error.status_code().as_u16());
    ctx.traffic.fail("gateway", error.code());
    ctx.traffic.diagnostics.outcome = Some("failed".into());
    ctx.traffic.diagnostics.instance_id = Some(ctx.traffic.instance_id.clone());
    ctx.traffic.step(
        &ctx.traffic.stage.clone(),
        ctx.traffic.elapsed_ms,
        Some(error.code()),
    );
}

fn traffic_transport_error(error: &PingoraError) -> (&'static str, &'static str) {
    match error.esource() {
        ErrorSource::Downstream => ("client", "client_disconnected"),
        ErrorSource::Upstream if is_upstream_timeout_error(error) => {
            ("upstream", "upstream_timeout")
        }
        ErrorSource::Upstream => (
            "upstream",
            match error.etype() {
                ErrorType::ConnectRefused => "upstream_connection_refused",
                ErrorType::ConnectNoRoute => "upstream_no_route",
                ErrorType::TLSHandshakeFailure
                | ErrorType::TLSWantX509Lookup
                | ErrorType::HandshakeError => "upstream_tls_handshake_failed",
                ErrorType::InvalidCert => "upstream_certificate_invalid",
                ErrorType::ReadError | ErrorType::ConnectionClosed => "upstream_connection_closed",
                ErrorType::WriteError => "upstream_write_failed",
                ErrorType::InvalidHTTPHeader
                | ErrorType::H1Error
                | ErrorType::H2Error
                | ErrorType::InvalidH2 => "upstream_protocol_error",
                _ => "upstream_transport_error",
            },
        ),
        _ => ("gateway", "proxy_internal_error"),
    }
}

fn traffic_attempt_error(ctx: &mut PingoraContext, error: &PingoraError) {
    let (_, code) = traffic_transport_error(error);
    if let Some(timing) = ctx.traffic.upstream_timings.last_mut() {
        timing.failure_code = Some(code.into());
    }
    finish_attempt_timing(ctx);
    ctx.traffic.step(
        &ctx.traffic.stage.clone(),
        i64::try_from(ctx.started.elapsed().as_millis()).unwrap_or(i64::MAX),
        Some(code),
    );
}

fn finish_runtime_traffic(ctx: &mut PingoraContext) {
    update_routing_diagnostics(ctx);
    let Some(mut runtime) = ctx.runtime_request.take() else {
        return;
    };
    let timing = ctx.traffic.upstream_timings.last();
    let duration = |value: Option<i64>| value.and_then(|value| u64::try_from(value).ok());
    let milestone = |value: Option<i64>| {
        duration(timing.and_then(|timing| {
            value.and_then(|value| timing.started_elapsed_ms.checked_add(value))
        }))
    };
    runtime.finish(gateway_telemetry::RuntimeOutcome {
        success: ctx.traffic.diagnostics.outcome.as_deref() == Some("completed"),
        rejected: ctx.traffic.attempts == 0 && ctx.traffic.diagnostics.failure_code.is_some(),
        attributed: ctx.key.is_some(),
        upstream_duration_ms: duration(timing.and_then(|timing| timing.total_ms)),
        ttfb_ms: milestone(timing.and_then(|timing| timing.first_body_byte_ms)),
        ttft_ms: milestone(timing.and_then(|timing| timing.first_token_ms)),
        websocket_handshake_ms: milestone(timing.and_then(|timing| timing.response_headers_ms)),
        websocket_session_ms: ctx
            .traffic
            .diagnostics
            .websocket
            .as_ref()
            .and_then(|socket| socket.opened_at.map(|_| socket.duration_ms)),
    });
}

fn finish_traffic(
    ctx: &mut PingoraContext,
    client_status: Option<u16>,
    error: Option<&PingoraError>,
) {
    if let Some(error) = ctx.guardrail_error.clone() {
        traffic_gateway_error(ctx, &error);
    }
    if let Some(error) = error {
        let (source, code) = traffic_transport_error(error);
        ctx.traffic.fail(source, code);
    }
    // Never claim a status was delivered unless Pingora observed response headers.
    ctx.traffic.client_status = client_status;
    if ctx.traffic.diagnostics.failure_code.is_none() {
        if ctx
            .traffic
            .diagnostics
            .upstream_status
            .is_some_and(|code| code >= 400)
        {
            ctx.traffic.fail("upstream", "upstream_http_error");
        } else if client_status.is_some_and(|code| code >= 400) {
            ctx.traffic.fail("gateway", "gateway_http_error");
        } else if client_status.is_none() {
            ctx.traffic.fail("gateway", "response_not_delivered");
        }
    }
    finish_attempt_timing(ctx);
    bridge::record(ctx);
    if let Some(socket) = &mut ctx.traffic.diagnostics.websocket {
        let now = Timestamp::now();
        socket.observed_at = Some(now);
        socket.closed_at = Some(now);
        socket.duration_ms = socket
            .opened_at
            .map_or(0, |start| (now - start).whole_milliseconds().max(0) as u64);
        socket.state = if socket.opened_at.is_some() {
            "closed"
        } else {
            "handshake_rejected"
        }
        .into();
        socket.close_cause = Some(ctx.traffic.diagnostics.failure_code.clone().unwrap_or_else(
            || {
                if socket.client_close_frame || socket.upstream_close_frame {
                    "close_frame_observed"
                } else {
                    "transport_ended"
                }
                .into()
            },
        ));
    }
    ctx.traffic.completed = true;
    ctx.traffic.completed_at = Some(Timestamp::now());
    ctx.traffic.diagnostics.outcome = Some(
        if ctx.traffic.diagnostics.failure_code.is_some() {
            if ctx.traffic.streaming && client_status.is_some_and(|code| code < 400) {
                "stream_interrupted"
            } else {
                "failed"
            }
        } else {
            "completed"
        }
        .into(),
    );
    ctx.traffic.diagnostics.instance_id = Some(ctx.traffic.instance_id.clone());
    traffic_step(ctx, "finished");
    // Terminal evidence is independent of PostgreSQL and the live journal.
    if ctx.traffic.diagnostics.failure_code.is_some() {
        tracing::warn!(request_id = %ctx.request_id, diagnostic_id = %ctx.traffic.id,
            instance_id = %ctx.traffic.instance_id, client_status = ?ctx.traffic.client_status,
            upstream_status = ?ctx.traffic.diagnostics.upstream_status,
            failure_code = ?ctx.traffic.diagnostics.failure_code,
            failure_stage = ?ctx.traffic.diagnostics.failure_stage,
            failure_source = ?ctx.traffic.diagnostics.failure_source,
            outcome = ?ctx.traffic.diagnostics.outcome, attempts = ctx.traffic.attempts,
            relayna.routing_mode = ctx.traffic.diagnostics.routing_mode.as_deref().unwrap_or("unknown"),
            "gateway request failed");
    } else {
        tracing::info!(request_id = %ctx.request_id, diagnostic_id = %ctx.traffic.id,
            relayna.route = ctx.route.map(Route::as_str).unwrap_or("unknown"),
            relayna.provider = ctx.traffic.provider.as_deref().unwrap_or("unknown"),
            relayna.routing_mode = ctx.traffic.diagnostics.routing_mode.as_deref().unwrap_or("unknown"),
            client_status = ?ctx.traffic.client_status, "gateway request completed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gateway_core::{
        AuthenticatedKey, BudgetDecision, BudgetState, EntraIdentitySource, GatewayResult,
        LiteLlmPassthroughSettings, OpenAiRouteMode, RateLimitDecision, ServiceRegistration,
        UsageEvent,
    };
    use gateway_time::Timestamp;
    use std::sync::Mutex;
    use uuid::Uuid;

    #[test]
    fn task_usage_requires_a_complete_matching_interaction_receipt() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.task_operation = task_operation(&http::Method::POST, "/tasks/t1/interactions", false);
        let Some(TaskOperation::Interact { target, .. }) = &mut ctx.task_operation else {
            panic!("missing interaction route");
        };
        *target = Some(
            task_api::InteractionTarget::parse(
                br#"{"interaction_id":"i1","action":"pause","input":{}}"#,
                false,
            )
            .unwrap(),
        );
        ctx.traffic.diagnostics.upstream_status = Some(202);
        let receipt = serde_json::json!({"task_id":"t1","interaction_id":"i1","status":"received","offset":0});
        for (field, value) in [
            ("task_id", serde_json::json!("t2")),
            ("interaction_id", serde_json::json!("i2")),
            ("status", serde_json::json!("applied")),
            ("offset", serde_json::json!(-1)),
            ("offset", serde_json::json!(true)),
        ] {
            let mut wrong = receipt.clone();
            wrong[field] = value;
            ctx.response_body_prefix = serde_json::to_vec(&wrong).unwrap();
            ctx.response_bytes_seen = ctx.response_body_prefix.len();
            assert_eq!(accepted_task_id(&ctx, 202), None);
        }
        ctx.response_body_prefix = serde_json::to_vec(&receipt).unwrap();
        ctx.response_bytes_seen = ctx.response_body_prefix.len();
        assert_eq!(accepted_task_id(&ctx, 202).as_deref(), Some("t1"));
        assert_eq!(accepted_task_id(&ctx, 409), None);
        ctx.response_bytes_seen += 1;
        assert_eq!(accepted_task_id(&ctx, 202), None);
        ctx.response_body_prefix.resize(1025, b' ');
        ctx.response_bytes_seen = ctx.response_body_prefix.len();
        assert_eq!(accepted_task_id(&ctx, 202), None);
    }

    #[test]
    fn socket_diagnostics_handle_untracked_chunks_and_transport_end() {
        let mut ctx = new_pingora_context_for_tests();
        websocket_activity(&mut ctx, false, 0);
        websocket_activity(&mut ctx, false, 12);
        assert!(ctx.traffic.diagnostics.websocket.is_none());
        ctx.traffic.diagnostics.websocket = Some(gateway_core::traffic::WebSocketDiagnostics {
            state: "open".into(),
            opened_at: Some(Timestamp::now()),
            ..Default::default()
        });
        websocket_activity(&mut ctx, false, 12);
        websocket_activity(&mut ctx, true, 24);
        finish_traffic(&mut ctx, Some(101), None);
        let socket = ctx.traffic.diagnostics.websocket.unwrap();
        assert_eq!((socket.client_bytes, socket.upstream_bytes), (12, 24));
        assert_eq!(socket.close_cause.as_deref(), Some("transport_ended"));
        assert_eq!(socket.state, "closed");
    }

    #[test]
    fn authentication_admission_responses_have_distinct_codes_and_retry_headers() {
        for (error, status, code) in [
            (
                GatewayError::AuthenticationOverloaded,
                503,
                "authentication_overloaded",
            ),
            (
                GatewayError::SourceRateLimitExceeded,
                429,
                "source_rate_limit_exceeded",
            ),
        ] {
            let (response, body) = gateway_error_response(error, "admission-test").unwrap();
            assert_eq!(response.status.as_u16(), status);
            assert_eq!(response.headers[header::RETRY_AFTER], "1");
            assert_eq!(response.headers["x-request-id"], "admission-test");
            assert_eq!(response.headers["x-relayna-request-id"], "admission-test");
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["error"]["code"], code);
        }
    }

    #[test]
    fn gateway_timeout_response_uses_stable_json_envelope() {
        let request_id = "req_timeout_123";
        let (response, body) = gateway_error_response(GatewayError::UpstreamTimeout, request_id)
            .expect("gateway error response");

        assert_eq!(response.status.as_u16(), 504);
        assert_eq!(
            response
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some("application/json")
        );
        let content_length = body.len().to_string();
        assert_eq!(
            response
                .headers
                .get(header::CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok()),
            Some(content_length.as_str())
        );
        let value: serde_json::Value = serde_json::from_slice(&body).expect("json body");
        assert_eq!(value["error"]["code"], "upstream_timeout");
        assert_eq!(value["error"]["message"], "Upstream provider timed out.");
        assert_eq!(value["error"]["request_id"], request_id);
    }

    #[test]
    fn only_upstream_timeout_types_receive_timeout_classification() {
        for error_type in [
            ErrorType::ConnectTimedout,
            ErrorType::TLSHandshakeTimedout,
            ErrorType::ReadTimedout,
            ErrorType::WriteTimedout,
        ] {
            let error = PingoraError::new_up(error_type);
            assert!(is_upstream_timeout_error(&error));
        }

        assert!(!is_upstream_timeout_error(&PingoraError::new_up(
            ErrorType::ConnectRefused
        )));
        assert!(!is_upstream_timeout_error(&PingoraError::new_down(
            ErrorType::ReadTimedout
        )));
        assert_eq!(
            default_proxy_failure_status(&PingoraError::new_up(ErrorType::ConnectRefused)),
            502
        );
        assert_eq!(
            default_proxy_failure_status(&PingoraError::new_up(ErrorType::HTTPStatus(503))),
            503
        );
    }

    #[tokio::test]
    async fn multipart_pricing_extracts_text_field_after_large_file_part() {
        let boundary = "ocr-pricing-boundary";
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"document.pdf\"\r\nContent-Type: application/pdf\r\n\r\n"
        )
        .into_bytes();
        body.extend(std::iter::repeat_n(b'x', 70_000));
        body.extend_from_slice(
            format!(
                "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"engine\"\r\n\r\ndocint\r\n--{boundary}--\r\n"
            )
            .as_bytes(),
        );
        let content_type = format!("multipart/form-data; boundary=\"{boundary}\"");

        let selector = service_pricing_selector(&body, Some(&content_type), body.len())
            .await
            .expect("multipart selector");

        assert_eq!(
            selector.pointer("/engine").and_then(|value| value.as_str()),
            Some("docint")
        );
        assert!(selector.pointer("/file").is_none());

        let resolved = resolve_service_cost_from_value(
            &selector,
            ServiceCostMode::Fixed,
            Some(0.01),
            &[ServicePricingRule {
                name: Some("docint".to_owned()),
                json_pointer: "/engine".to_owned(),
                equals: "docint".to_owned(),
                cost_mode: ServiceCostMode::Fixed,
                estimated_cost_usd: Some(0.5),
            }],
        );
        assert_eq!(resolved.estimated_cost_usd, Some(0.5));
        assert_eq!(resolved.pricing_rule_name.as_deref(), Some("docint"));
    }

    #[tokio::test]
    async fn multipart_pricing_skips_oversized_text_and_continues() {
        let boundary = "bounded-pricing";
        let mut body =
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"notes\"\r\n\r\n")
                .into_bytes();
        body.extend(std::iter::repeat_n(
            b'n',
            MAX_MULTIPART_PRICING_FIELD_VALUE_BYTES + 1,
        ));
        body.extend_from_slice(
            format!(
                "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"engine\"\r\n\r\ninternal\r\n--{boundary}--\r\n"
            )
            .as_bytes(),
        );
        let content_type = format!("multipart/form-data; boundary={boundary}");

        let selector = service_pricing_selector(&body, Some(&content_type), body.len())
            .await
            .expect("multipart selector");

        assert!(selector.pointer("/notes").is_none());
        assert_eq!(
            selector.pointer("/engine").and_then(|value| value.as_str()),
            Some("internal")
        );
    }

    #[tokio::test]
    async fn malformed_multipart_pricing_falls_back_without_selector() {
        let selector = service_pricing_selector(
            b"--expected\r\nContent-Disposition: form-data; name=\"engine\"\r\n\r\ndocint",
            Some("multipart/form-data; boundary=expected"),
            1024,
        )
        .await;

        assert!(selector.is_none());
    }

    #[test]
    fn service_pricing_preflight_reserves_ceiling_then_resolves_selector() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.route_match = Some(service_route_match_for_persisted_registration(
            &http::Method::POST,
            "/services/ocr/ocr",
            "ocr",
        ));
        ctx.service_cost_mode = Some(ServiceCostMode::Fixed);
        ctx.service_estimated_cost_usd = Some(0.01);
        ctx.service_pricing_rules = vec![ServicePricingRule {
            name: Some("docint".to_owned()),
            json_pointer: "/engine".to_owned(),
            equals: "docint".to_owned(),
            cost_mode: ServiceCostMode::Fixed,
            estimated_cost_usd: Some(0.5),
        }];

        prepare_service_cost_for_ctx(&mut ctx);

        assert_eq!(
            ctx.route_match
                .as_ref()
                .and_then(|matched| matched.estimated_cost_usd),
            Some(0.5)
        );
        assert_eq!(
            ctx.resolved_service_cost
                .as_ref()
                .and_then(|cost| cost.estimated_cost_usd),
            Some(0.01)
        );

        resolve_service_cost_for_ctx(&mut ctx, Some(&serde_json::json!({"engine": "docint"})));

        let resolved = ctx.resolved_service_cost.as_ref().expect("resolved cost");
        assert_eq!(resolved.estimated_cost_usd, Some(0.5));
        assert_eq!(resolved.pricing_rule_name.as_deref(), Some("docint"));
        let usage = resolved_usage_cost(&ctx);
        assert_eq!(
            usage.cost_source.as_deref(),
            Some("service_pricing_rule_fixed")
        );
        assert_eq!(usage.estimated_cost_usd, Some(0.5));
    }

    #[test]
    fn service_endpoint_context_uses_template_with_concrete_fallback() {
        let now = Timestamp::now();
        let registration = gateway_core::ServiceRegistration {
            provider_binding: None,
            foundry: None,
            access: Default::default(),
            name: "jobs".to_owned(),
            project_id: None,
            studio_service_id: None,
            route_pattern: "/services/jobs/*".to_owned(),
            upstream_base_url: Some("http://jobs.example".to_owned()),
            health_check_path: None,
            health_check_method: "GET".to_owned(),
            enabled: true,
            allowed_methods: vec!["POST".to_owned()],
            timeout_ms: 60_000,
            max_body_bytes: 1_024,
            cost_mode: ServiceCostMode::None,
            estimated_cost_usd: None,
            pricing_rules: Vec::new(),
            openapi_source_path: Some("/openapi.json".to_owned()),
            openapi_schema_hash: Some("schema".to_owned()),
            openapi_synced_at: Some(now),
            openapi_endpoints: vec![gateway_core::ServiceOpenApiEndpoint {
                method: "POST".to_owned(),
                path_template: "/jobs/{job_id}".to_owned(),
                operation_id: Some("submit_job".to_owned()),
                summary: None,
                relayna_default: false,
            }],
            endpoint_pricing_rules: Vec::new(),
            credential_secret: None,
            fallback_services: Vec::new(),
            source: gateway_core::ServiceSource::Gateway,
            sync_status: gateway_core::ServiceSyncStatus::Synced,
            last_synced_at: Some(now),
            disabled_at: None,
            created_at: now,
            updated_at: now,
        };
        let mut ctx = new_pingora_context_for_tests();

        configure_service_pricing_context(
            &mut ctx,
            &registration,
            &http::Method::POST,
            "/services/jobs/jobs/123",
        );
        assert_eq!(ctx.http_method.as_deref(), Some("POST"));
        assert_eq!(ctx.endpoint_path.as_deref(), Some("/jobs/123"));
        assert_eq!(ctx.endpoint_template.as_deref(), Some("/jobs/{job_id}"));

        configure_service_pricing_context(
            &mut ctx,
            &registration,
            &http::Method::POST,
            "/services/jobs/unlisted/123",
        );
        assert_eq!(ctx.endpoint_path.as_deref(), Some("/unlisted/123"));
        assert_eq!(ctx.endpoint_template, None);
    }

    #[test]
    fn free_endpoint_skips_unrelated_body_price_and_budget_ceiling() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.route_match = Some(service_route_match_for_persisted_registration(
            &http::Method::GET,
            "/services/ocr/events/feed",
            "ocr",
        ));
        ctx.service_cost_mode = Some(ServiceCostMode::Fixed);
        ctx.service_estimated_cost_usd = Some(0.01);
        ctx.service_pricing_rules = vec![ServicePricingRule {
            name: Some("docint".to_owned()),
            json_pointer: "/engine".to_owned(),
            equals: "docint".to_owned(),
            cost_mode: ServiceCostMode::Fixed,
            estimated_cost_usd: Some(0.5),
        }];
        ctx.resolved_endpoint_cost = Some(ResolvedServiceCost {
            pricing_rule_fingerprint: None,
            cost_mode: ServiceCostMode::None,
            estimated_cost_usd: None,
            pricing_rule_name: Some("feed_events_feed_get".to_owned()),
        });

        prepare_service_cost_for_ctx(&mut ctx);
        assert_eq!(
            ctx.route_match
                .as_ref()
                .and_then(|matched| matched.estimated_cost_usd),
            None
        );
        resolve_service_cost_for_ctx(&mut ctx, Some(&serde_json::json!({"engine": "docint"})));

        let usage = resolved_usage_cost(&ctx);
        assert_eq!(usage.estimated_cost_usd, None);
        assert_eq!(usage.cost_source.as_deref(), Some("none"));
        assert_eq!(
            usage.pricing_rule_name.as_deref(),
            Some("feed_events_feed_get")
        );
    }

    #[test]
    fn fixed_endpoint_reserves_body_ceiling_and_allows_body_override() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.route_match = Some(service_route_match_for_persisted_registration(
            &http::Method::POST,
            "/services/ocr/ocr",
            "ocr",
        ));
        ctx.service_pricing_rules = vec![ServicePricingRule {
            name: Some("docint".to_owned()),
            json_pointer: "/engine".to_owned(),
            equals: "docint".to_owned(),
            cost_mode: ServiceCostMode::Fixed,
            estimated_cost_usd: Some(0.5),
        }];
        ctx.resolved_endpoint_cost = Some(ResolvedServiceCost {
            pricing_rule_fingerprint: None,
            cost_mode: ServiceCostMode::Fixed,
            estimated_cost_usd: Some(0.01),
            pricing_rule_name: Some("submit_ocr_task_ocr_post".to_owned()),
        });

        prepare_service_cost_for_ctx(&mut ctx);
        assert_eq!(
            ctx.route_match
                .as_ref()
                .and_then(|matched| matched.estimated_cost_usd),
            Some(0.5)
        );
        resolve_service_cost_for_ctx(&mut ctx, Some(&serde_json::json!({"engine": "docint"})));
        let resolved = ctx.resolved_service_cost.as_ref().expect("resolved cost");
        assert_eq!(resolved.estimated_cost_usd, Some(0.5));
        assert_eq!(resolved.pricing_rule_name.as_deref(), Some("docint"));
    }

    #[test]
    fn endpoint_and_body_selector_proofs_survive_request_pricing() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.route_match = Some(service_route_match_for_persisted_registration(
            &http::Method::POST,
            "/services/ocr/ocr",
            "ocr",
        ));
        let rules = vec![gateway_core::ServiceEndpointPricingRule {
            method: "POST".into(),
            path_template: "/ocr".into(),
            operation_id: Some("submit".into()),
            cost_mode: ServiceCostMode::Fixed,
            estimated_cost_usd: Some(0.01),
        }];
        ctx.resolved_endpoint_cost =
            resolve_endpoint_pricing_rule(&http::Method::POST, "/ocr", &rules);
        let endpoint_proof = ctx
            .resolved_endpoint_cost
            .as_ref()
            .unwrap()
            .pricing_rule_fingerprint
            .clone();
        assert!(endpoint_proof.as_ref().unwrap().starts_with("v1:endpoint:"));
        ctx.service_pricing_rules = vec![ServicePricingRule {
            name: Some("docint".into()),
            json_pointer: "/engine".into(),
            equals: "docint".into(),
            cost_mode: ServiceCostMode::Fixed,
            estimated_cost_usd: Some(0.5),
        }];
        prepare_service_cost_for_ctx(&mut ctx);
        for selector in [None, Some(serde_json::json!({"engine":"other"}))] {
            resolve_service_cost_for_ctx(&mut ctx, selector.as_ref());
            assert_eq!(
                ctx.resolved_service_cost
                    .as_ref()
                    .unwrap()
                    .pricing_rule_fingerprint,
                endpoint_proof
            );
        }
        resolve_service_cost_for_ctx(&mut ctx, Some(&serde_json::json!({"engine":"docint"})));
        assert!(ctx
            .resolved_service_cost
            .as_ref()
            .unwrap()
            .pricing_rule_fingerprint
            .as_ref()
            .unwrap()
            .starts_with("v1:body:"));
        assert_ne!(
            ctx.resolved_service_cost
                .as_ref()
                .unwrap()
                .pricing_rule_fingerprint,
            endpoint_proof
        );
    }

    #[test]
    fn anonymous_body_rule_does_not_inherit_endpoint_operation_id() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.route_match = Some(service_route_match_for_persisted_registration(
            &http::Method::POST,
            "/services/ocr/ocr",
            "ocr",
        ));
        ctx.service_pricing_rules = vec![ServicePricingRule {
            name: None,
            json_pointer: "/engine".to_owned(),
            equals: "docint".to_owned(),
            cost_mode: ServiceCostMode::Fixed,
            estimated_cost_usd: Some(0.5),
        }];
        ctx.resolved_endpoint_cost = Some(ResolvedServiceCost {
            pricing_rule_fingerprint: None,
            cost_mode: ServiceCostMode::Fixed,
            estimated_cost_usd: Some(0.01),
            pricing_rule_name: Some("submit_ocr".to_owned()),
        });

        resolve_service_cost_for_ctx(&mut ctx, Some(&serde_json::json!({"engine": "docint"})));

        let resolved = ctx.resolved_service_cost.as_ref().expect("resolved cost");
        assert_eq!(resolved.estimated_cost_usd, Some(0.5));
        assert_eq!(resolved.pricing_rule_name, None);
    }

    #[test]
    fn usage_cost_resolution_covers_fixed_passthrough_route_and_unpriced_sources() {
        let mut empty = new_pingora_context_for_tests();
        prepare_service_cost_for_ctx(&mut empty);
        resolve_service_cost_for_ctx(&mut empty, None);
        assert_eq!(resolved_usage_cost(&empty).estimated_cost_usd, None);

        let mut non_service = new_pingora_context_for_tests();
        non_service.route_match = Some(
            Route::resolve_match(&http::Method::POST, "/v1/chat/completions").expect("chat route"),
        );
        non_service
            .route_match
            .as_mut()
            .expect("chat route match")
            .estimated_cost_usd = Some(0.01);
        prepare_service_cost_for_ctx(&mut non_service);
        resolve_service_cost_for_ctx(&mut non_service, None);
        assert_eq!(
            resolved_usage_cost(&non_service).cost_source.as_deref(),
            Some("route_default")
        );

        let mut fixed = new_pingora_context_for_tests();
        fixed.route_match = Some(service_route_match_for_persisted_registration(
            &http::Method::POST,
            "/services/ocr/run",
            "ocr",
        ));
        fixed.service_cost_mode = Some(ServiceCostMode::Fixed);
        fixed.service_estimated_cost_usd = Some(0.01);
        prepare_service_cost_for_ctx(&mut fixed);
        resolve_service_cost_for_ctx(&mut fixed, None);
        assert_eq!(
            resolved_usage_cost(&fixed).cost_source.as_deref(),
            Some("service_default_fixed")
        );

        let mut passthrough = new_pingora_context_for_tests();
        passthrough.resolved_service_cost = Some(ResolvedServiceCost {
            pricing_rule_fingerprint: None,
            cost_mode: ServiceCostMode::Passthrough,
            estimated_cost_usd: None,
            pricing_rule_name: Some("upstream-price".to_owned()),
        });
        passthrough.response_body_prefix = br#"{"usage":{"total_cost":0.42}}"#.to_vec();
        let usage = resolved_usage_cost(&passthrough);
        assert_eq!(usage.estimated_cost_usd, Some(0.42));
        assert_eq!(
            usage.cost_source.as_deref(),
            Some("service_pricing_rule_passthrough")
        );
        passthrough
            .resolved_service_cost
            .as_mut()
            .expect("service cost")
            .pricing_rule_name = None;
        assert_eq!(
            resolved_usage_cost(&passthrough).cost_source.as_deref(),
            Some("service_default_passthrough")
        );
        passthrough.response_body_prefix.clear();
        assert_eq!(
            resolved_usage_cost(&passthrough).cost_source.as_deref(),
            Some("missing_upstream_cost")
        );

        let mut upstream = new_pingora_context_for_tests();
        upstream.response_body_prefix = br#"{"usage":{"total_cost":0.05}}"#.to_vec();
        assert_eq!(
            resolved_usage_cost(&upstream).cost_source.as_deref(),
            Some("upstream_passthrough")
        );
        upstream.litellm_passthrough = true;
        assert_eq!(
            resolved_usage_cost(&upstream).cost_source.as_deref(),
            Some("none")
        );
    }

    #[test]
    fn trace_and_proxy_error_helpers_cover_invalid_and_non_upstream_inputs() {
        assert_eq!(
            trace_id_from_traceparent("00-ABCDEF0123456789ABCDEF0123456789-0123456789abcdef-01")
                .as_deref(),
            Some("abcdef0123456789abcdef0123456789")
        );
        assert_eq!(trace_id_from_traceparent("missing"), None);
        assert_eq!(trace_id_from_traceparent("00-short-span-01"), None);

        let downstream_closed = PingoraError::new_down(ErrorType::ConnectionClosed);
        assert_eq!(default_proxy_failure_status(&downstream_closed), 0);
        assert!(!is_retry_safe_proxy_error(&downstream_closed));
        assert_eq!(
            default_proxy_failure_status(&PingoraError::new_down(ErrorType::InvalidHTTPHeader)),
            400
        );
        assert_eq!(
            default_proxy_failure_status(&PingoraError::new(ErrorType::InternalError)),
            500
        );
        assert!(is_retry_safe_proxy_error(&PingoraError::new_up(
            ErrorType::WriteTimedout
        )));
        assert!(!is_retry_safe_proxy_error(&PingoraError::new_up(
            ErrorType::ConnectRefused
        )));
    }

    #[test]
    fn debug_bundle_records_committed_stream_timeout_without_replacing_status() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.route = Some(Route::ChatCompletions);
        ctx.route_match = Some(
            Route::resolve_match(&http::Method::POST, "/v1/chat/completions").expect("route match"),
        );
        ctx.upstream_timeout = true;

        let bundle = debug_bundle_for_ctx(&ctx, 200);

        assert!(bundle
            .selection_trace
            .iter()
            .any(|entry| entry == "terminal_error=upstream_timeout"));
        assert!(bundle.fallback_history.is_empty());
    }

    #[test]
    fn parses_https_litellm_base_url_for_pingora_peer() {
        let config = PingoraLiteLlmConfig::from_base_url("https://litellm.internal", "service-key")
            .expect("config");

        assert_eq!(config.litellm.as_ref().unwrap().host, "litellm.internal");
        assert_eq!(config.litellm.as_ref().unwrap().port, 443);
        assert!(config.litellm.as_ref().unwrap().tls);
        assert_eq!(config.litellm.as_ref().unwrap().sni, "litellm.internal");
        assert_eq!(config.litellm.as_ref().unwrap().service_key, "service-key");
    }

    #[test]
    fn parses_http_litellm_base_url_for_pingora_peer() {
        let config = PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key")
            .expect("config");

        assert_eq!(config.litellm.as_ref().unwrap().host, "127.0.0.1");
        assert_eq!(config.litellm.as_ref().unwrap().port, 4000);
        assert!(!config.litellm.as_ref().unwrap().tls);
        assert_eq!(config.litellm.as_ref().unwrap().sni, "127.0.0.1");
    }

    #[test]
    fn formats_upstream_host_header_for_default_and_custom_ports() {
        let https_default =
            PingoraUpstreamConfig::from_base_url("https://litellm.internal", "service-key")
                .expect("https config");
        assert_eq!(https_default.host_header_value(), "litellm.internal");

        let http_default =
            PingoraUpstreamConfig::from_base_url("http://example.internal", "service-key")
                .expect("http config");
        assert_eq!(http_default.host_header_value(), "example.internal");

        let service = PingoraUpstreamConfig::from_base_url(
            "http://document-upload-api-service.default.svc.cluster.local:8886",
            "service-key",
        )
        .expect("service config");
        assert_eq!(
            service.host_header_value(),
            "document-upload-api-service.default.svc.cluster.local:8886"
        );

        let ipv6 = PingoraUpstreamConfig::from_base_url("http://[::1]:8886", "service-key")
            .expect("ipv6 config");
        assert_eq!(ipv6.host_header_value(), "[::1]:8886");
    }

    #[test]
    fn customer_header_requires_one_opaque_id_and_preserves_credential_collisions() {
        let mut headers = http::HeaderMap::new();
        headers.insert("x-litellm-customer-id", "legacy-id".parse().unwrap());
        assert_eq!(request_customer_id(&headers, "x-relayna-key"), Ok(None));
        headers.insert("x-customer-id", "tenant.a:42".parse().unwrap());
        assert_eq!(
            request_customer_id(&headers, "x-relayna-key"),
            Ok(Some("tenant.a:42".into()))
        );
        assert_eq!(request_customer_id(&headers, "X-Customer-Id"), Ok(None));
        for invalid in [
            "",
            "tenant,other",
            "tenant other",
            "rk_live_fixture",
            "op_live_fixture",
        ] {
            headers.insert("x-customer-id", invalid.parse().unwrap());
            assert_eq!(
                request_customer_id(&headers, "x-relayna-key"),
                Err(GatewayError::InvalidCustomerId)
            );
        }
        headers.insert("x-customer-id", "a".repeat(129).parse().unwrap());
        assert_eq!(
            request_customer_id(&headers, "x-relayna-key"),
            Err(GatewayError::InvalidCustomerId)
        );
    }

    #[test]
    fn upstream_header_preparation_replaces_downstream_host() {
        let upstream = PingoraUpstreamConfig::from_base_url(
            "http://document-upload-api-service.default.svc.cluster.local:8886",
            "internal-service-key",
        )
        .expect("service config");
        let mut request = RequestHeader::build("GET", b"/services/document-ingestion/health", None)
            .expect("request");
        request
            .insert_header("host", "relayna-gateway-proxy.relayna.svc.cluster.local")
            .expect("client host");
        request
            .insert_header("authorization", "Bearer rk_live_client_key")
            .expect("client authorization");
        request
            .insert_header("x-relayna-key", "rk_live_client_key")
            .expect("client Relayna key");
        request
            .insert_header("x-aih-api-key", "rk_live_legacy_client_key")
            .expect("client Relayna key");
        request
            .insert_header("x-apigee-entra-identity", "identity")
            .expect("Apigee identity");
        request
            .insert_header("x-apigee-entra-signature", "signature")
            .expect("Apigee signature");
        request
            .insert_header("proxy-authorization", "Bearer proxy-client")
            .expect("client proxy authorization");
        request
            .insert_header(
                "cookie",
                "relayna_portal_session=session-secret; relayna_portal_csrf=csrf-secret",
            )
            .expect("portal cookies");
        request
            .insert_header("x-api-key", "client-api-key")
            .expect("client api key");
        request
            .insert_header("x-relayna-worker-token", "client-worker-token")
            .expect("client worker token");

        request
            .insert_header(ADMISSION_CONTEXT_HEADER, "caller-controlled-context")
            .unwrap();
        request.insert_header("x-customer-id", "native-id").unwrap();
        request
            .insert_header("x-litellm-customer-id", "legacy-id")
            .unwrap();
        prepare_upstream_authority_and_credentials(&mut request, &upstream, Some("x-relayna-key"))
            .expect("prepared upstream headers");

        assert_eq!(
            request
                .headers
                .get("host")
                .and_then(|value| value.to_str().ok()),
            Some("document-upload-api-service.default.svc.cluster.local:8886")
        );
        assert_eq!(
            request
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer internal-service-key")
        );
        assert!(!request.headers.contains_key(ADMISSION_CONTEXT_HEADER));
        assert!(!request.headers.contains_key("x-customer-id"));
        assert_eq!(request.headers["x-litellm-customer-id"], "legacy-id");
        assert!(!request.headers.contains_key("x-relayna-key"));
        assert!(!request.headers.contains_key("proxy-authorization"));
        assert!(!request.headers.contains_key("cookie"));
        assert!(!request.headers.contains_key("x-aih-api-key"));
        assert!(!request.headers.contains_key("x-apigee-entra-identity"));
        assert!(!request.headers.contains_key("x-apigee-entra-signature"));
        assert!(!request.headers.contains_key("x-api-key"));
        assert!(!request.headers.contains_key("x-relayna-worker-token"));
    }

    #[test]
    fn upstream_header_preparation_can_use_custom_litellm_header() {
        let upstream =
            PingoraUpstreamConfig::from_base_url("https://litellm.internal", "vk-litellm")
                .expect("service config")
                .with_credential_header(
                    CredentialHeaderMode::CustomHeader,
                    Some("x-litellm-api-key".to_owned()),
                    CredentialHeaderValueFormat::Raw,
                )
                .expect("custom header");
        let mut request = RequestHeader::build("POST", b"/v1/responses", None).expect("request");
        request
            .insert_header("authorization", "Bearer rk_live_client_key")
            .expect("client authorization");
        request
            .insert_header("x-api-key", "client-api-key")
            .expect("client api key");
        request
            .insert_header("x-litellm-api-key", "client-supplied-litellm-key")
            .expect("client litellm key");

        prepare_upstream_authority_and_credentials(&mut request, &upstream, Some("x-relayna-key"))
            .expect("prepared upstream headers");

        assert!(!request.headers.contains_key("authorization"));
        assert!(!request.headers.contains_key("x-api-key"));
        assert_eq!(
            request
                .headers
                .get("x-litellm-api-key")
                .and_then(|value| value.to_str().ok()),
            Some("vk-litellm")
        );
    }

    #[test]
    fn upstream_header_preparation_can_use_bearer_custom_litellm_header() {
        let upstream =
            PingoraUpstreamConfig::from_base_url("https://litellm.internal", "vk-litellm")
                .expect("service config")
                .with_credential_header(
                    CredentialHeaderMode::CustomHeader,
                    Some("x-litellm-key".to_owned()),
                    CredentialHeaderValueFormat::Bearer,
                )
                .expect("custom header");
        let mut request = RequestHeader::build("POST", b"/v1/responses", None).expect("request");
        request
            .insert_header("authorization", "Bearer rk_live_client_key")
            .expect("client authorization");
        request
            .insert_header("x-litellm-key", "client-supplied-litellm-key")
            .expect("client litellm key");
        request
            .insert_header("x-litellm-api-key", "client-supplied-alt-litellm-key")
            .expect("client alternate litellm key");

        prepare_upstream_authority_and_credentials(&mut request, &upstream, Some("x-relayna-key"))
            .expect("prepared upstream headers");

        assert!(!request.headers.contains_key("authorization"));
        assert!(!request.headers.contains_key("x-litellm-api-key"));
        assert_eq!(
            request
                .headers
                .get("x-litellm-key")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer vk-litellm")
        );
    }

    #[test]
    fn litellm_bearer_credential_accepts_non_relayna_keys() {
        assert_eq!(
            litellm_bearer_credential(Some("Bearer sk-litellm-client")).expect("credential"),
            "sk-litellm-client"
        );
        assert_eq!(
            litellm_bearer_credential(None).unwrap_err(),
            GatewayError::MissingAuthorization
        );
        assert_eq!(
            litellm_bearer_credential(Some("Basic sk-litellm-client")).unwrap_err(),
            GatewayError::MalformedAuthorization
        );
        assert_eq!(
            litellm_bearer_credential(Some("Bearer   ")).unwrap_err(),
            GatewayError::MalformedAuthorization
        );
    }

    #[test]
    fn relayna_authorization_is_not_litellm_passthrough_credential() {
        let relayna_key = ["rk", "live", "existing_client_key"].join("_");
        let relayna_bearer = format!("Bearer {relayna_key}");
        let spaced_relayna_bearer = format!("Bearer   {relayna_key}");
        let basic_relayna = format!("Basic {relayna_key}");

        assert!(authorization_has_relayna_key(Some(&relayna_bearer)));
        assert!(authorization_has_relayna_key(Some(&spaced_relayna_bearer)));
        assert!(!authorization_has_relayna_key(Some(
            "Bearer sk-litellm-client"
        )));
        assert!(!authorization_has_relayna_key(Some(&basic_relayna)));
        assert!(!authorization_has_relayna_key(None));
    }

    #[test]
    fn validates_traceparent_shape() {
        assert!(is_valid_traceparent(
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
        ));
        assert!(!is_valid_traceparent("not-a-traceparent"));
    }

    #[test]
    fn stores_optional_worker_token_in_proxy_config() {
        let config = PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key")
            .expect("config")
            .with_worker_token(Some("worker-token".to_owned()));

        assert_eq!(config.worker_token.as_deref(), Some("worker-token"));
    }

    #[test]
    fn relayna_key_header_is_available_for_apigee_only_mode() {
        let default_config =
            PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key")
                .expect("config")
                .with_apigee_trusted_header(Some(ApigeeTrustedHeaderConfig {
                    secret: "trusted-secret".to_owned(),
                    required_scope: None,
                    required_role: None,
                    allowed_groups: Vec::new(),
                }));
        assert_eq!(default_config.relayna_key_header(), "X-Relayna-Key");

        let custom_config =
            PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key")
                .expect("config")
                .with_relayna_key_header("X-Custom-Relayna-Key")
                .expect("key header")
                .with_apigee_trusted_header(Some(ApigeeTrustedHeaderConfig {
                    secret: "trusted-secret".to_owned(),
                    required_scope: None,
                    required_role: None,
                    allowed_groups: Vec::new(),
                }));
        assert_eq!(custom_config.relayna_key_header(), "X-Custom-Relayna-Key");
    }

    #[test]
    fn worker_token_comparison_accepts_only_exact_match() {
        assert!(constant_time_eq(b"worker-token", b"worker-token"));
        assert!(!constant_time_eq(b"worker-token", b"worker-tokem"));
        assert!(!constant_time_eq(b"worker-token", b"worker-token-extra"));
        assert!(!constant_time_eq(b"", b"worker-token"));
    }

    #[test]
    fn rewrites_direct_openai_prefix_and_preserves_query() {
        assert_eq!(
            direct_openai_path_and_query("/providers/openai/v1/chat/completions?stream=true"),
            "/v1/chat/completions?stream=true"
        );
        assert_eq!(direct_openai_path_and_query("/providers/openai"), "/");
        assert_eq!(
            direct_openai_path_and_query("/v1/chat/completions"),
            "/v1/chat/completions"
        );
    }

    #[test]
    fn rewrites_service_wildcard_prefix_and_preserves_query() {
        assert_eq!(
            service_wildcard_suffix("/services/custom-ai/run?trace=1", "custom-ai").as_deref(),
            Some("/run?trace=1")
        );
        assert_eq!(
            service_wildcard_suffix("/services/custom-ai", "custom-ai").as_deref(),
            Some("/")
        );
        assert_eq!(
            route_pattern_wildcard_suffix(
                "/services/translation/translations?trace=1",
                "/services/translation/*"
            )
            .as_deref(),
            Some("/translations?trace=1")
        );
        assert_eq!(
            route_pattern_wildcard_suffix("/translations?trace=1", "/translations").as_deref(),
            None
        );
    }

    #[test]
    fn persisted_service_match_preserves_canonical_route_policy_identity() {
        let matched = service_route_match_for_persisted_registration(
            &http::Method::POST,
            "/summary",
            "summary",
        );

        assert_eq!(matched.route, Route::Summary);
        assert_eq!(matched.provider, Provider::InternalService);
        assert_eq!(matched.service_name.as_deref(), Some("summary"));

        for service_name in ["embeddings", "custom-embeddings"] {
            let embeddings = service_route_match_for_persisted_registration(
                &http::Method::POST,
                "/embeddings",
                service_name,
            );
            assert_eq!(embeddings.route, Route::Embeddings);
            assert_eq!(embeddings.provider, Provider::InternalService);
            assert_eq!(embeddings.service_name.as_deref(), Some(service_name));
        }
        assert_eq!(
            Route::resolve(&http::Method::POST, "/embeddings").unwrap(),
            Route::LiteLlmEmbeddings
        );

        let custom = service_route_match_for_persisted_registration(
            &http::Method::POST,
            "/internal/custom",
            "custom",
        );
        assert_eq!(custom.route, Route::ServiceWildcard);
        assert_eq!(custom.service_name.as_deref(), Some("custom"));
    }

    #[test]
    fn persisted_service_runtime_limits_do_not_cap_responses() {
        let mut matched = service_route_match_for_persisted_registration(
            &http::Method::POST,
            "/services/custom/run",
            "custom",
        );

        apply_service_registration_runtime_limits(&mut matched, 45_000, 64 * 1024).expect("limits");

        assert_eq!(matched.timeout_ms, 45_000);
        assert_eq!(matched.max_body_bytes, 64 * 1024);
        assert_eq!(matched.max_response_body_bytes, usize::MAX);
    }

    #[test]
    fn managed_service_streams_only_when_body_work_is_not_required() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.route_match = Some(RouteMatch::service(Route::ServiceWildcard, "documents"));
        ctx.policy = Some(KeyPolicy::neutral_layer(1));
        ctx.request_content_type = Some("multipart/form-data; boundary=documents".to_owned());
        ctx.guardrail_definitions
            .push(gateway_core::pii_redact_definition());

        assert!(managed_service_request_can_stream(&ctx));

        ctx.policy.as_mut().unwrap().max_output_tokens_per_request = Some(10);
        assert!(!managed_service_request_can_stream(&ctx));
        ctx.policy.as_mut().unwrap().max_output_tokens_per_request = None;

        ctx.service_pricing_rules.push(ServicePricingRule {
            name: Some("priced".to_owned()),
            json_pointer: "/tier".to_owned(),
            equals: "premium".to_owned(),
            cost_mode: ServiceCostMode::Fixed,
            estimated_cost_usd: Some(1.0),
        });
        assert!(!managed_service_request_can_stream(&ctx));

        ctx.service_pricing_rules.clear();
        ctx.guardrail_policy.mandatory_guardrails =
            vec![gateway_core::PII_REDACT_GUARDRAIL.to_owned()];
        assert!(!managed_service_request_can_stream(&ctx));

        ctx.guardrail_policy.mandatory_guardrails.clear();
        ctx.request_content_type = Some("application/json".to_owned());
        assert!(!managed_service_request_can_stream(&ctx));

        ctx.request_content_type = Some("application/octet-stream".to_owned());
        ctx.policy = None;
        assert!(!managed_service_request_can_stream(&ctx));
    }

    #[test]
    fn proxy_config_rejects_zero_body_admission_limits() {
        let config = PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key")
            .expect("base config");
        assert_eq!(
            config
                .clone()
                .with_body_admission_limits(0, 1024)
                .unwrap_err(),
            GatewayError::InvalidConfiguration
        );
        assert_eq!(
            config.with_body_admission_limits(1, 0).unwrap_err(),
            GatewayError::InvalidConfiguration
        );
    }

    #[test]
    fn response_buffer_reservation_uses_content_length_or_full_unknown_budget() {
        let mut known = ResponseHeader::build(200, Some(1)).expect("known response");
        known
            .insert_header(header::CONTENT_LENGTH, "128")
            .expect("content length");
        let unknown = ResponseHeader::build(200, None).expect("unknown response");

        assert_eq!(response_buffer_reservation_bytes(&known, 512), 128);
        assert_eq!(response_buffer_reservation_bytes(&unknown, 512), 512);
    }

    #[test]
    fn guardrail_header_deduplicates_pre_and_post_plans() {
        let mut ctx = new_pingora_context_for_tests();
        let definition = gateway_core::pii_redact_definition();
        ctx.pre_guardrail_plan = Some(GuardrailPlan {
            entries: vec![gateway_core::GuardrailPlanEntry {
                definition: definition.clone(),
            }],
        });
        ctx.post_guardrail_plan = Some(GuardrailPlan {
            entries: vec![gateway_core::GuardrailPlanEntry { definition }],
        });

        assert_eq!(applied_guardrails_header(&ctx), "pii-redact");
    }

    #[test]
    fn streaming_plan_compatibility_compares_guardrail_names() {
        let first = GuardrailPlan {
            entries: vec![gateway_core::GuardrailPlanEntry {
                definition: gateway_core::GuardrailDefinition::new(
                    "post-only",
                    "Post only",
                    vec![GuardrailMode::PostCall],
                    gateway_core::GuardrailFailurePolicy::FailClosed,
                ),
            }],
        };
        let second = GuardrailPlan {
            entries: vec![gateway_core::GuardrailPlanEntry {
                definition: gateway_core::GuardrailDefinition::new(
                    "during-only",
                    "During only",
                    vec![GuardrailMode::DuringCall],
                    gateway_core::GuardrailFailurePolicy::FailClosed,
                ),
            }],
        };

        assert!(!guardrail_plan_names_match(&first, &second));
    }

    fn post_call_context(maximum: usize) -> PingoraContext {
        let mut ctx = new_pingora_context_for_tests();
        let mut route_match = RouteMatch::service(Route::ServiceWildcard, "documents");
        route_match.max_response_body_bytes = maximum;
        ctx.route_match = Some(route_match);
        ctx.response_rewriter = Some(BoundedBodyRewriter::new(maximum));
        ctx.guardrail_context = Some(GuardrailContext::default());
        ctx.post_guardrail_plan = Some(GuardrailPlan {
            entries: vec![gateway_core::GuardrailPlanEntry {
                definition: gateway_core::pii_redact_definition(),
            }],
        });
        ctx
    }

    #[test]
    fn post_call_suppresses_partial_responses_and_executes_once_at_eof() {
        let mut ctx = post_call_context(1024);
        for part in [br#"{"contact":"alice@"#.as_slice(), br#"example.org"}"#] {
            let mut body = Some(Bytes::from_static(part));
            apply_post_call_guardrails(&mut body, false, &mut ctx).unwrap();
            assert_eq!(body, Some(Bytes::new()));
            assert!(ctx.guardrail_events.is_empty());
        }
        let mut body = None;
        apply_post_call_guardrails(&mut body, true, &mut ctx).unwrap();
        assert_eq!(body.unwrap().as_ref(), br#"{"contact":"[EMAIL_1]"}"#);
        assert_eq!(ctx.guardrail_events.len(), 1);
        assert_eq!(ctx.guardrail_events[0].mode, GuardrailMode::PostCall);
        assert_eq!(ctx.response_rewriter.unwrap().capacity(), 0);
    }

    #[test]
    fn post_call_passthrough_reuses_single_chunks_and_preserves_split_bytes() {
        let mut ctx = post_call_context(1024);
        for (input, context) in [
            (b"non-json".as_slice(), Some(GuardrailContext::default())),
            (br#"{ "ok": true }"#, None),
        ] {
            ctx.guardrail_context = context;
            let mut body = Some(Bytes::from_static(input));
            apply_post_call_guardrails(&mut body, true, &mut ctx).unwrap();
            let output = body.unwrap();
            assert_eq!(output, input);
            assert_eq!(output.as_ptr(), input.as_ptr());
        }
        let mut ctx = post_call_context(1024);
        let mut body = Some(Bytes::from_static(b"first"));
        apply_post_call_guardrails(&mut body, false, &mut ctx).unwrap();
        assert_eq!(body, Some(Bytes::new()));
        body = Some(Bytes::from_static(b" last"));
        apply_post_call_guardrails(&mut body, true, &mut ctx).unwrap();
        assert_eq!(body.unwrap().as_ref(), b"first last");
        assert!(ctx.guardrail_events.is_empty());
    }

    #[test]
    fn post_call_checks_expanded_output_before_publishing_events() {
        let input = br#"{"label":"[A]"}"#;
        let mut ctx = post_call_context(input.len());
        ctx.guardrail_context.as_mut().unwrap().pii_mappings =
            vec![("[A]".to_owned(), "expanded label".to_owned())];
        let mut body = Some(Bytes::from_static(input));
        assert_eq!(
            apply_post_call_guardrails(&mut body, true, &mut ctx),
            Err(GatewayError::ResponseBodyTooLarge)
        );
        assert!(ctx.guardrail_events.is_empty());
    }

    #[test]
    fn post_call_guardrail_errors_are_propagated() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.response_rewriter = Some(BoundedBodyRewriter::new(1024));
        ctx.guardrail_context = Some(GuardrailContext::default());
        ctx.post_guardrail_plan = Some(GuardrailPlan {
            entries: vec![gateway_core::GuardrailPlanEntry {
                definition: gateway_core::GuardrailDefinition::new(
                    "missing-handler",
                    "Missing handler",
                    vec![GuardrailMode::PostCall],
                    gateway_core::GuardrailFailurePolicy::FailClosed,
                ),
            }],
        });
        let mut body = Some(Bytes::from_static(br#"{"choices":[]}"#));

        let error = apply_post_call_guardrails(&mut body, true, &mut ctx).unwrap_err();

        assert_eq!(error, GatewayError::GuardrailUnavailable);
        assert!(ctx.guardrail_events.is_empty());
    }

    fn streaming_guardrail_context() -> PingoraContext {
        let mut ctx = new_pingora_context_for_tests();
        let definition = gateway_core::pii_redact_definition();
        ctx.guardrail_definitions = vec![definition.clone()];
        ctx.during_guardrail_plan = Some(GuardrailPlan {
            entries: vec![gateway_core::GuardrailPlanEntry { definition }],
        });
        ctx.guardrail_context = Some(GuardrailContext::default());
        ctx
    }

    #[test]
    fn streaming_guardrails_redact_pii_across_chunks() {
        let mut ctx = streaming_guardrail_context();
        let mut first = Some(Bytes::from("data: {\"delta\":\"alice@"));
        apply_streaming_guardrails(&mut first, false, &mut ctx);
        let mut second = Some(Bytes::from("example.com\"}\n\n"));
        apply_streaming_guardrails(&mut second, true, &mut ctx);

        let output = format!(
            "{}{}",
            String::from_utf8(first.unwrap().to_vec()).expect("utf8"),
            String::from_utf8(second.unwrap().to_vec()).expect("utf8")
        );
        assert!(output.contains("[EMAIL_1]"));
        assert!(!output.contains("alice@example.com"));
        assert_eq!(ctx.guardrail_events.len(), 2);
        assert_eq!(ctx.guardrail_context.unwrap().guardrail_results.len(), 2);
        assert!(ctx.guardrail_stream_holdback.is_empty());
    }

    #[test]
    fn streaming_guardrails_check_pending_output_once_at_empty_eof() {
        for empty in [None, Some(Bytes::new())] {
            let mut ctx = streaming_guardrail_context();
            let mut first = Some(Bytes::from_static(b"data: ready"));
            apply_streaming_guardrails(&mut first, false, &mut ctx);
            assert_eq!(first, Some(Bytes::new()));
            let before = ctx.guardrail_events.len();
            let mut idle = empty.clone();
            apply_streaming_guardrails(&mut idle, false, &mut ctx);
            assert_eq!(idle, empty);
            assert_eq!(ctx.guardrail_events.len(), before);
            let mut last = empty.clone();
            apply_streaming_guardrails(&mut last, true, &mut ctx);
            assert_eq!(last.unwrap().as_ref(), b"data: ready");
            assert!(ctx.guardrail_stream_holdback.is_empty());
            assert_eq!(ctx.guardrail_events.len(), before + 1);
            assert_eq!(ctx.guardrail_events[before].mode, GuardrailMode::DuringCall);

            let mut repeated = empty.clone();
            apply_streaming_guardrails(&mut repeated, true, &mut ctx);
            assert_eq!(repeated, empty);
            assert_eq!(ctx.guardrail_events.len(), before + 1);
        }
    }

    #[test]
    fn streaming_guardrails_reassemble_split_utf8_and_reject_incomplete_eof() {
        let mut ctx = streaming_guardrail_context();
        let mut first = Some(Bytes::from_static(b"caf\xc3"));
        apply_streaming_guardrails(&mut first, false, &mut ctx);
        assert_eq!(first, Some(Bytes::new()));
        assert_eq!(ctx.guardrail_error, None);
        let mut last = Some(Bytes::from_static(b"\xa9"));
        apply_streaming_guardrails(&mut last, true, &mut ctx);
        assert_eq!(last.unwrap(), "café");
        assert_eq!(ctx.guardrail_error, None);

        let mut ctx = streaming_guardrail_context();
        let mut first = Some(Bytes::from_static(b"caf\xc3"));
        apply_streaming_guardrails(&mut first, false, &mut ctx);
        let mut last = None;
        apply_streaming_guardrails(&mut last, true, &mut ctx);
        assert_eq!(last, Some(Bytes::new()));
        assert_eq!(
            ctx.guardrail_error,
            Some(GatewayError::GuardrailUnavailable)
        );
        assert!(ctx.guardrail_stream_holdback.is_empty());
    }

    #[tokio::test]
    async fn failed_streaming_guardrails_stop_pingora_and_suppress_later_chunks() {
        let proxy = RelaynaPingoraProxy::new(
            Arc::new(MemoryUsageStore::default()),
            Arc::new(MemoryControlState::default()),
            PingoraLiteLlmConfig::new(None).unwrap(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let mut session = Session::new_h1(Box::new(
            pingora_core::protocols::l4::stream::Stream::from(server),
        ));
        for mut rejected in [Some(Bytes::from_static(b"data: pending")), None] {
            let mut ctx = streaming_guardrail_context();
            let mut first = Some(Bytes::from_static(b"data: fragment"));
            proxy
                .response_body_filter(&mut session, &mut first, false, &mut ctx)
                .unwrap();
            assert!(!ctx.guardrail_stream_holdback.is_empty());
            let before = ctx.guardrail_events.len();
            let working_plan = ctx.during_guardrail_plan.replace(GuardrailPlan {
                entries: vec![gateway_core::GuardrailPlanEntry {
                    definition: GuardrailDefinition::new(
                        "missing-handler",
                        "Missing handler",
                        vec![GuardrailMode::DuringCall],
                        gateway_core::GuardrailFailurePolicy::FailClosed,
                    ),
                }],
            });
            let eof = rejected.is_none();
            assert!(proxy
                .response_body_filter(&mut session, &mut rejected, eof, &mut ctx)
                .is_err());
            assert_eq!(
                ctx.guardrail_error,
                Some(GatewayError::GuardrailUnavailable)
            );
            assert_eq!(rejected, Some(Bytes::new()));
            assert!(ctx.guardrail_context.is_some());
            assert!(ctx.guardrail_stream_holdback.is_empty());
            assert_eq!(ctx.guardrail_events.len(), before);

            // Even a recovered handler cannot resume a failed stream.
            ctx.during_guardrail_plan = working_plan;
            let mut later = Some(Bytes::from_static(b"data: later"));
            assert!(proxy
                .response_body_filter(&mut session, &mut later, true, &mut ctx)
                .is_err());
            assert_eq!(later, Some(Bytes::new()));
            assert_eq!(ctx.guardrail_events.len(), before);
            assert_eq!(ctx.response_bytes_seen, 0);
        }
    }

    #[test]
    fn delayed_stream_chunk_records_first_chunk_once_and_caps_prefix() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.started = Instant::now() - Duration::from_millis(25);
        ctx.is_streaming = true;

        observe_response_body_chunk(&mut ctx, b"data: first\n\n");
        observe_response_body_chunk(&mut ctx, b"data: second\n\n");

        assert!(ctx.first_chunk_recorded);
        assert_eq!(ctx.response_body_prefix, b"data: first\n\ndata: second\n\n");

        observe_response_body_chunk(&mut ctx, &vec![b'x'; 70_000]);
        assert_eq!(ctx.response_body_prefix.len(), 65_536);
    }

    #[test]
    fn direct_provider_fallback_switches_once_to_litellm() {
        let store = Arc::new(MemoryUsageStore::default());
        let control_state = Arc::new(MemoryControlState::default());
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store,
            control_state,
            config: PingoraLiteLlmConfig::from_base_url("http://litellm.internal", "litellm-key")
                .expect("litellm config")
                .with_direct_openai(Some(
                    PingoraUpstreamConfig::from_base_url("https://api.openai.test", "openai-key")
                        .expect("direct config"),
                )),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let mut ctx = new_pingora_context_for_tests();
        ctx.route_match = Some(
            Route::resolve_match(&http::Method::POST, "/providers/openai/v1/chat/completions")
                .expect("route"),
        );

        assert_eq!(provider_for_usage(&ctx), Provider::OpenAiCompatible);
        assert_eq!(
            proxy
                .upstream_for(&ctx)
                .expect("direct upstream")
                .service_key,
            "openai-key"
        );

        assert!(proxy.activate_provider_fallback(&mut ctx));
        assert_eq!(ctx.fallback_count, 1);
        assert_eq!(provider_for_usage(&ctx), Provider::LiteLlm);
        assert_eq!(
            proxy
                .upstream_for(&ctx)
                .expect("fallback upstream")
                .service_key,
            "litellm-key"
        );
        assert!(!proxy.activate_provider_fallback(&mut ctx));

        let timeout = PingoraError::new_up(ErrorType::ReadTimedout);
        assert!(is_retry_safe_proxy_error(&timeout));
        assert!(is_upstream_timeout_error(&timeout));
        assert!(!proxy.activate_provider_fallback(&mut ctx));
    }

    #[tokio::test]
    async fn rejected_preauth_logging_cannot_bypass_database_admission() {
        use std::sync::atomic::Ordering;
        let store = Arc::new(MemoryUsageStore::default());
        let proxy = RelaynaPingoraProxy::new(
            store.clone(),
            Arc::new(MemoryControlState::default()),
            PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "test-key").unwrap(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let mut session = Session::new_h1(Box::new(
            pingora_core::protocols::l4::stream::Stream::from(server),
        ));
        for error in [
            GatewayError::AuthenticationOverloaded,
            GatewayError::SourceRateLimitExceeded,
            GatewayError::MalformedAuthorization,
        ] {
            let mut ctx = new_pingora_context_for_tests();
            traffic_gateway_error(&mut ctx, &error);
            gateway_telemetry::request_started();
            proxy.logging(&mut session, None, &mut ctx).await;
        }
        assert_eq!(store.traffic_writes.load(Ordering::SeqCst), 0);
        let held = UNIDENTIFIED_TRAFFIC_WRITES.acquire_many(8).await.unwrap();
        let mut ctx = new_pingora_context_for_tests();
        traffic_gateway_error(&mut ctx, &GatewayError::InvalidVirtualKey);
        proxy.persist_traffic(&mut ctx).await;
        assert_eq!(store.traffic_writes.load(Ordering::SeqCst), 0);
        drop(held);
        proxy.persist_traffic(&mut ctx).await;
        assert_eq!(store.traffic_writes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn terminal_observation_precedes_blocked_accessa_cleanup() {
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let control_state = Arc::new(MemoryControlState::default());
        *control_state.delete_barrier.lock().unwrap() = Some(barrier.clone());
        let limits = Arc::new(ConnectionLimits::default());
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: limits.clone(),
            store: Arc::new(MemoryUsageStore::default()),
            control_state,
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "test-key")
                .unwrap(),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let mut session = Session::new_h1(Box::new(
            pingora_core::protocols::l4::stream::Stream::from(server),
        ));
        let mut ctx = new_pingora_context_for_tests();
        let key = Uuid::new_v4();
        ctx.socket = true;
        ctx.socket_lease = Some(limits.acquire("cleanup-test", key, 1, 1).unwrap());
        ctx.admission_token = Some(Uuid::new_v4().to_string());
        ctx.runtime_request = Some(gateway_telemetry::runtime_request_started(
            gateway_telemetry::RuntimeTransport::WebSocket,
        ));
        traffic_step(&mut ctx, "upstream_response");
        ctx.traffic_lease = Some(traffic::monitor().active_lease(&ctx.traffic));
        let id = ctx.traffic.id;
        gateway_telemetry::request_started();
        let mut logging = Box::pin(proxy.logging(&mut session, None, &mut ctx));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), logging.as_mut())
                .await
                .is_err()
        );
        let terminal = traffic::monitor()
            .batch(None)
            .rows
            .into_iter()
            .find(|row| row.id == id)
            .expect("terminal observation is published before cleanup finishes");
        assert!(terminal.completed);
        assert!(terminal.completed_at.is_some());
        assert!(traffic::monitor()
            .active_snapshot(&Default::default())
            .rows
            .iter()
            .all(|row| row.id != id));
        let recovered = limits.acquire("cleanup-test", key, 1, 1).unwrap();
        drop(recovered);
        barrier.wait().await;
        logging.await;
        assert!(ctx.runtime_request.is_none());
        assert!(ctx.traffic_lease.is_none());
        assert!(ctx.socket_lease.is_none());
    }

    #[tokio::test]
    async fn response_detected_event_stream_is_accounted_as_sse() {
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store: Arc::new(MemoryUsageStore::default()),
            control_state: Arc::new(MemoryControlState::default()),
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "test-key")
                .unwrap(),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let mut session = Session::new_h1(Box::new(
            pingora_core::protocols::l4::stream::Stream::from(server),
        ));
        let before = gateway_telemetry::runtime_snapshot(60).totals.sse_completed;
        let mut ctx = new_pingora_context_for_tests();
        ctx.route_match = Some(service_route_match_for_persisted_registration(
            &http::Method::GET,
            "/services/events/stream",
            "events",
        ));
        ctx.runtime_request = Some(gateway_telemetry::runtime_request_started(
            gateway_telemetry::RuntimeTransport::Http,
        ));
        let mut response = ResponseHeader::build(200, Some(1)).unwrap();
        response
            .insert_header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
            .unwrap();
        proxy
            .upstream_response_filter(&mut session, &mut response, &mut ctx)
            .await
            .unwrap();
        assert!(!ctx.is_streaming, "request did not opt in to streaming");
        assert!(ctx.traffic.streaming, "response established SSE transport");
        finish_traffic(&mut ctx, Some(200), None);
        finish_runtime_traffic(&mut ctx);
        assert!(gateway_telemetry::runtime_snapshot(60).totals.sse_completed > before);
    }

    #[tokio::test]
    async fn accessa_socket_hooks_reject_expiry_and_bad_frames_without_buffering_or_retry() {
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store: Arc::new(MemoryUsageStore::default()),
            control_state: Arc::new(MemoryControlState::default()),
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "test-key")
                .unwrap(),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let mut session = Session::new_h1(Box::new(
            pingora_core::protocols::l4::stream::Stream::from(server),
        ));
        let mut ctx = new_pingora_context_for_tests();
        ctx.socket = true;
        ctx.socket_request_frames = Some(FrameLimit::new(125, true));
        ctx.socket_response_frames = Some(FrameLimit::new(125, false));
        ctx.socket_expires_at = Timestamp::now().unix_timestamp() + 60;
        ctx.access = serde_json::from_value(serde_json::json!({"accessa":{"app":"tara","channel":"web","idle_timeout_ms":1000,"max_connections":2,"max_connections_per_key":1,"max_frame_bytes":125}})).unwrap();
        assert!(!proxy.activate_provider_fallback(&mut ctx));
        let mut rejection = Some(Bytes::from_static(b"upstream handshake rejected"));
        assert!(proxy
            .response_body_filter(&mut session, &mut rejection, true, &mut ctx)
            .is_ok());
        assert!(ctx.response_body_prefix.is_empty());
        ctx.socket_upgraded = true;
        let mut oversized = Some(Bytes::from_static(&[0x81, 126, 0, 126]));
        assert!(proxy
            .response_body_filter(&mut session, &mut oversized, false, &mut ctx)
            .is_err());
        let mut unmasked = Some(Bytes::from_static(&[0x81, 0, 0, 0, 0, 0]));
        assert!(proxy
            .request_body_filter(&mut session, &mut unmasked, false, &mut ctx)
            .await
            .is_err());
        assert!(ctx.body_prefix.hash().is_none());
        ctx.socket_expires_at = Timestamp::now().unix_timestamp() - 1;
        assert!(proxy
            .response_body_filter(&mut session, &mut None, false, &mut ctx)
            .is_err());
        assert!(proxy
            .request_body_filter(&mut session, &mut None, false, &mut ctx)
            .await
            .is_err());
        let peer = HttpPeer::new("127.0.0.1:4000", false, String::new());
        for retry in [pingora_core::RetryType::ReusedOnly, true.into()] {
            let mut error = PingoraError::new_up(ErrorType::ConnectionClosed);
            error.retry = retry;
            assert!(!proxy
                .error_while_proxy(&peer, &mut session, error, &mut ctx, true)
                .retry());
        }
        // Each transport failure keeps the first diagnostic cause; start fresh
        // when checking a separate upstream handshake failure.
        ctx.traffic = TrafficRequest::default();
        let mut compressed = ResponseHeader::build(101, None).unwrap();
        compressed
            .insert_header("sec-websocket-extensions", "permessage-deflate")
            .unwrap();
        assert!(proxy
            .upstream_response_filter(&mut session, &mut compressed, &mut ctx)
            .await
            .is_err());
        assert_eq!(
            ctx.traffic.diagnostics.failure_code.as_deref(),
            Some("unexpected_websocket_upgrade")
        );
        ctx.socket = false;
        let mut unsolicited = ResponseHeader::build(101, None).unwrap();
        assert!(proxy
            .upstream_response_filter(&mut session, &mut unsolicited, &mut ctx)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn connection_errors_resolve_conditional_retry_and_keep_attempt_evidence() {
        let mut proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store: Arc::new(MemoryUsageStore::default()),
            control_state: Arc::new(MemoryControlState::default()),
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "test-key")
                .unwrap(),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let mut session = Session::new_h1(Box::new(
            pingora_core::protocols::l4::stream::Stream::from(server),
        ));
        let peer = HttpPeer::new("127.0.0.1:4000", false, String::new());
        for reused in [false, true] {
            let mut ctx = new_pingora_context_for_tests();
            ctx.traffic.upstream_timings.push(UpstreamTiming::default());
            let mut error = PingoraError::new_up(ErrorType::ConnectionClosed);
            error.retry = pingora_core::RetryType::ReusedOnly;
            let error = proxy.error_while_proxy(&peer, &mut session, error, &mut ctx, reused);
            assert_eq!(
                error.retry(),
                reused,
                "fresh connection failures must not panic or retry"
            );
            assert_eq!(
                ctx.traffic.upstream_timings[0].failure_code.as_deref(),
                Some("upstream_connection_closed")
            );
            assert!(ctx.traffic.upstream_timings[0].total_ms.is_some());
        }
        let mut ctx = new_pingora_context_for_tests();
        let mut error = PingoraError::new_up(ErrorType::InvalidCert);
        error.retry = pingora_core::RetryType::ReusedOnly;
        assert!(!proxy
            .fail_to_connect(&mut session, &peer, &mut ctx, error)
            .retry());
        proxy.config.litellm.as_mut().unwrap().host = "timing-unresolvable.invalid".into();
        let mut ctx = new_pingora_context_for_tests();
        let mut matched =
            Route::resolve_match(&http::Method::POST, "/v1/chat/completions").unwrap();
        matched.timeout_ms = 50;
        ctx.route_match = Some(matched);
        let error = proxy
            .upstream_peer(&mut session, &mut ctx)
            .await
            .unwrap_err();
        assert!(!error.retry());
        assert_eq!(ctx.traffic.stage, "upstream_resolve");
        assert!(ctx.traffic.upstream_timings[0].dns_us.is_some());
        assert!(ctx.traffic.upstream_timings[0].failure_code.is_some());
        assert_eq!(ctx.traffic.upstream_timings[0].tcp_connect_us, None);
    }

    #[tokio::test]
    async fn route_setting_blocks_disabled_canonical_litellm_routes_only() {
        let store = Arc::new(MemoryUsageStore::default());
        *store.openai_routes_enabled.lock().expect("routes lock") = false;
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store,
            control_state: Arc::new(MemoryControlState::default()),
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key")
                .expect("config"),
            auth_runtime: default_auth_runtime_for_tests(),
        };

        assert_eq!(
            proxy
                .ensure_litellm_canonical_route_enabled(Route::ChatCompletions)
                .await
                .unwrap_err(),
            GatewayError::DisabledRoute
        );
        assert_eq!(
            proxy
                .ensure_litellm_canonical_route_enabled(Route::LiteLlmEmbeddings)
                .await
                .unwrap_err(),
            GatewayError::DisabledRoute
        );
        assert_eq!(
            proxy
                .ensure_litellm_canonical_route_enabled(Route::LiteLlmRerank)
                .await
                .unwrap_err(),
            GatewayError::DisabledRoute
        );
        assert_eq!(
            proxy
                .ensure_litellm_canonical_route_enabled(Route::AnthropicMessages)
                .await
                .unwrap_err(),
            GatewayError::DisabledRoute
        );
        proxy
            .ensure_litellm_canonical_route_enabled(Route::ServiceWildcard)
            .await
            .expect("service wildcard is not controlled by OpenAI route settings");
    }

    #[test]
    fn litellm_passthrough_settings_allow_v1_and_block_sensitive_paths() {
        let mut settings = LiteLlmPassthroughSettings::default_with_updated_at(Timestamp::now());
        settings.enabled = true;

        assert!(settings.allows(&http::Method::GET, "/v1/models"));
        assert!(settings.allows(&http::Method::POST, "/v1/chat/completions"));
        assert!(!settings.allows(&http::Method::DELETE, "/v1/models/model-a"));
        assert!(!settings.allows(&http::Method::GET, "/ui"));
        assert!(!settings.allows(&http::Method::GET, "/key/list"));
    }

    #[test]
    fn configured_litellm_limits_apply_to_openai_route_match() {
        let mut matched =
            Route::resolve_match(&http::Method::POST, "/v1/responses").expect("route");

        apply_litellm_limits_to_match(
            &mut matched,
            gateway_core::LiteLlmRouteLimits {
                timeout_ms: 240_000,
                max_request_body_bytes: 8_388_608,
                max_response_body_bytes: 4_194_304,
            },
        )
        .expect("limits apply");

        assert_eq!(matched.route, Route::Responses);
        assert_eq!(matched.timeout_ms, 240_000);
        assert_eq!(matched.max_body_bytes, 8_388_608);
        assert_eq!(matched.max_response_body_bytes, 4_194_304);
    }

    #[test]
    fn configured_litellm_limits_apply_to_anthropic_route_match() {
        let mut matched = Route::resolve_match(&http::Method::POST, "/v1/messages").expect("route");

        apply_litellm_limits_to_match(
            &mut matched,
            gateway_core::LiteLlmRouteLimits {
                timeout_ms: 180_000,
                max_request_body_bytes: 6_291_456,
                max_response_body_bytes: 3_145_728,
            },
        )
        .expect("limits apply");

        assert_eq!(matched.route, Route::AnthropicMessages);
        assert_eq!(matched.timeout_ms, 180_000);
        assert_eq!(matched.max_body_bytes, 6_291_456);
        assert_eq!(matched.max_response_body_bytes, 3_145_728);
    }

    #[test]
    fn passthrough_governance_bypass_helper_only_covers_wildcard_passthrough() {
        assert!(bypass_gateway_governance_for_passthrough(
            Route::LiteLlmPassthrough,
            true
        ));
        assert!(!bypass_gateway_governance_for_passthrough(
            Route::ChatCompletions,
            true
        ));
        assert!(!bypass_gateway_governance_for_passthrough(
            Route::Responses,
            true
        ));
        assert!(!bypass_gateway_governance_for_passthrough(
            Route::LiteLlmEmbeddings,
            true
        ));
        assert!(!bypass_gateway_governance_for_passthrough(
            Route::LiteLlmRerank,
            true
        ));
    }

    #[test]
    fn operator_only_litellm_paths_require_entra_identity() {
        assert!(!sensitive_litellm_passthrough_authorized(
            Some(LiteLlmSensitiveRouteExposure::OperatorOnly),
            None
        ));
        assert!(!sensitive_litellm_passthrough_authorized(
            Some(LiteLlmSensitiveRouteExposure::Disabled),
            None
        ));
        assert!(sensitive_litellm_passthrough_authorized(
            Some(LiteLlmSensitiveRouteExposure::ExplicitlyExposed),
            None
        ));
        assert!(sensitive_litellm_passthrough_authorized(
            Some(LiteLlmSensitiveRouteExposure::TrustedIngress),
            None
        ));

        let identity = EntraIdentityContext {
            audiences: Vec::new(),
            expires_at: None,
            tenant_id: "tenant".to_owned(),
            subject: Some("operator".to_owned()),
            object_id: Some("object".to_owned()),
            app_id: None,
            authorized_party: None,
            email: None,
            display_name: None,
            nonce: None,
            scopes: vec!["gateway.invoke".to_owned()],
            roles: Vec::new(),
            groups: Vec::new(),
            token_version: "2.0".to_owned(),
            source: EntraIdentitySource::Jwt,
        };
        assert!(sensitive_litellm_passthrough_authorized(
            Some(LiteLlmSensitiveRouteExposure::OperatorOnly),
            Some(&identity)
        ));
        assert!(!sensitive_litellm_passthrough_authorized(
            Some(LiteLlmSensitiveRouteExposure::Disabled),
            Some(&identity)
        ));
    }

    #[test]
    fn trusted_ingress_rewrites_ui_redirects_to_public_origin() {
        assert_eq!(
            trusted_ingress_location("/ui/login", "http://gateway.test"),
            Some("http://gateway.test/ui/login".to_owned())
        );
        assert_eq!(
            trusted_ingress_location(
                "http://litellm:4000/ui/login?redirect_to=http%3A%2F%2Fgateway.test%2Fui%2F",
                "http://gateway.test"
            ),
            Some(
                "http://gateway.test/ui/login?redirect_to=http%3A%2F%2Fgateway.test%2Fui%2F"
                    .to_owned()
            )
        );
        assert_eq!(
            trusted_ingress_location("http://litellm:4000/key/list", "http://gateway.test"),
            None
        );
    }

    #[tokio::test]
    async fn trusted_ingress_litellm_upstream_uses_active_config_without_key() {
        let store = Arc::new(MemoryUsageStore::default());
        *store
            .active_litellm_config
            .lock()
            .expect("active config lock") = Some(gateway_core::ProviderRuntimeConfig {
            id: uuid::Uuid::new_v4(),
            provider: Provider::LiteLlm,
            base_url: "http://litellm-config.internal:4010".to_owned(),
            credential: Some("provider-litellm-key".to_owned()),
            credential_header_mode: CredentialHeaderMode::CustomHeader,
            credential_header_name: Some("x-litellm-api-key".to_owned()),
            credential_header_value_format: CredentialHeaderValueFormat::Raw,
        });
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store,
            control_state: Arc::new(MemoryControlState::default()),
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "fallback-key")
                .expect("config"),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let mut ctx = new_pingora_context_for_tests();

        proxy
            .configure_litellm_upstream(&mut ctx, None)
            .await
            .expect("configure upstream");

        let upstream = ctx.litellm_upstream.expect("active upstream");
        assert_eq!(upstream.host, "litellm-config.internal");
        assert_eq!(upstream.port, 4010);
        assert_eq!(upstream.service_key, "provider-litellm-key");
        assert_eq!(
            upstream.credential_header_mode,
            CredentialHeaderMode::CustomHeader
        );
        assert_eq!(
            upstream.credential_header_name.as_deref(),
            Some("x-litellm-api-key")
        );
    }

    #[tokio::test]
    async fn key_litellm_upstream_prefers_mapped_credential() {
        let store = Arc::new(MemoryUsageStore::default());
        *store
            .active_litellm_config
            .lock()
            .expect("active config lock") = Some(gateway_core::ProviderRuntimeConfig {
            id: uuid::Uuid::new_v4(),
            provider: Provider::LiteLlm,
            base_url: "http://litellm-config.internal:4010".to_owned(),
            credential: Some("provider-litellm-key".to_owned()),
            credential_header_mode: CredentialHeaderMode::AuthorizationBearer,
            credential_header_name: None,
            credential_header_value_format: CredentialHeaderValueFormat::Raw,
        });
        *store
            .litellm_credential_mapping
            .lock()
            .expect("mapping lock") = Some(gateway_core::LiteLlmCredentialMappingRuntime {
            scope: gateway_core::LiteLlmCredentialMappingScope::Key,
            credential: "mapped-litellm-key".to_owned(),
        });
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store,
            control_state: Arc::new(MemoryControlState::default()),
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "fallback-key")
                .expect("config"),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let key = AuthenticatedKey {
            key_id: Uuid::new_v4(),
            project_id: Some(Uuid::new_v4()),
            key_prefix: "rk_live_test_key".to_owned(),
        };
        let mut ctx = new_pingora_context_for_tests();

        proxy
            .configure_litellm_upstream(&mut ctx, Some(&key))
            .await
            .expect("configure upstream");

        let upstream = ctx.litellm_upstream.expect("active upstream");
        assert_eq!(upstream.service_key, "mapped-litellm-key");
        assert_eq!(
            upstream.credential_header_mode,
            CredentialHeaderMode::AuthorizationBearer
        );
    }

    #[tokio::test]
    async fn direct_litellm_upstream_uses_client_bearer_with_active_header_config() {
        let store = Arc::new(MemoryUsageStore::default());
        *store
            .active_litellm_config
            .lock()
            .expect("active config lock") = Some(gateway_core::ProviderRuntimeConfig {
            id: uuid::Uuid::new_v4(),
            provider: Provider::LiteLlm,
            base_url: "http://litellm-config.internal:4010".to_owned(),
            credential: Some("provider-litellm-key".to_owned()),
            credential_header_mode: CredentialHeaderMode::CustomHeader,
            credential_header_name: Some("x-litellm-api-key".to_owned()),
            credential_header_value_format: CredentialHeaderValueFormat::Bearer,
        });
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store,
            control_state: Arc::new(MemoryControlState::default()),
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "fallback-key")
                .expect("config"),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let mut ctx = new_pingora_context_for_tests();

        proxy
            .configure_litellm_upstream_with_credential(&mut ctx, "client-litellm-key".to_owned())
            .await
            .expect("configure upstream");

        let upstream = ctx.litellm_upstream.expect("active upstream");
        assert_eq!(upstream.host, "litellm-config.internal");
        assert_eq!(upstream.service_key, "client-litellm-key");
        assert_eq!(
            upstream.credential_header_mode,
            CredentialHeaderMode::CustomHeader
        );
        assert_eq!(
            upstream.credential_header_name.as_deref(),
            Some("x-litellm-api-key")
        );
        assert_eq!(
            upstream.credential_header_value_format,
            CredentialHeaderValueFormat::Bearer
        );

        let mut request = RequestHeader::build("POST", b"/v1/responses", None).expect("request");
        request
            .insert_header("authorization", "Bearer client-litellm-key")
            .expect("client authorization");
        prepare_upstream_authority_and_credentials(&mut request, &upstream, Some("x-relayna-key"))
            .expect("prepared upstream headers");
        assert!(!request.headers.contains_key("authorization"));
        assert_eq!(
            request
                .headers
                .get("x-litellm-api-key")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer client-litellm-key")
        );
    }

    #[test]
    fn routing_mode_tracks_actual_request_mode_without_billing_identity() {
        let mut ctx = new_pingora_context_for_tests();
        traffic_step(&mut ctx, "received");
        assert!(ctx.traffic.diagnostics.routing_mode.is_none());
        ctx.route = Some(Route::ChatCompletions);
        // A recognized path alone does not prove whether direct mode was selected.
        traffic_gateway_error(&mut ctx, &GatewayError::InvalidVirtualKey);
        assert!(ctx.traffic.diagnostics.routing_mode.is_none());
        ctx.route_match =
            Some(Route::resolve_match(&http::Method::POST, "/v1/chat/completions").unwrap());
        traffic_step(&mut ctx, "policy");
        assert_eq!(
            ctx.traffic.diagnostics.routing_mode.as_deref(),
            Some("managed_by_gateway")
        );
        for route in [Route::ChatCompletions, Route::LiteLlmPassthrough] {
            let mut ctx = new_pingora_context_for_tests();
            ctx.route = Some(route);
            ctx.litellm_passthrough = true;
            ctx.key = None;
            finish_traffic(&mut ctx, Some(200), None);
            assert_eq!(
                ctx.traffic.diagnostics.routing_mode.as_deref(),
                Some("litellm_passthrough")
            );
            let json = serde_json::to_value(&ctx.traffic).unwrap();
            let restored: traffic::TrafficRequest = serde_json::from_value(json).unwrap();
            assert_eq!(
                restored.diagnostics.routing_mode.as_deref(),
                Some("litellm_passthrough")
            );
        }
    }

    #[tokio::test]
    async fn direct_litellm_passthrough_terminal_usage_is_status_only() {
        let store = Arc::new(MemoryUsageStore::default());
        let control_state = Arc::new(MemoryControlState::default());
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store: store.clone(),
            control_state,
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key")
                .expect("config"),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let key = AuthenticatedKey {
            key_id: Uuid::new_v4(),
            project_id: Some(Uuid::new_v4()),
            key_prefix: "rk_live_test_key".to_owned(),
        };
        let mut ctx = new_pingora_context_for_tests();
        ctx.request_id = "req_direct_passthrough".to_owned();
        ctx.route = Some(Route::ChatCompletions);
        ctx.route_match =
            Some(Route::resolve_match(&http::Method::POST, "/v1/chat/completions").expect("route"));
        ctx.litellm_passthrough = true;
        ctx.key = Some(key.clone());

        proxy
            .record_terminal_usage(
                &mut ctx,
                &key,
                Route::ChatCompletions,
                &GatewayError::UpstreamConnection,
                Timestamp::now(),
            )
            .await;

        let events = store.events.lock().expect("events lock");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].request_id, "req_direct_passthrough");
        assert_eq!(
            events[0].diagnostics.routing_mode.as_deref(),
            Some("litellm_passthrough")
        );
        assert_eq!(events[0].estimated_cost_usd, None);
        assert_eq!(events[0].input_tokens, None);
        assert_eq!(events[0].output_tokens, None);
    }

    pub(super) struct MemoryUsageStore {
        pub(super) policy: Mutex<KeyPolicy>,
        pub(super) model_policy: Mutex<Option<(String, KeyPolicy)>>,
        pub(super) guardrail_policy: Mutex<GuardrailPolicy>,
        events: Mutex<Vec<UsageEvent>>,
        traffic_writes: std::sync::atomic::AtomicUsize,
        debug_bundles: Mutex<Vec<gateway_core::DebugBundle>>,
        guardrail_events: Mutex<Vec<GuardrailExecutionEvent>>,
        openai_routes_enabled: Mutex<bool>,
        openai_route_mode: Mutex<OpenAiRouteMode>,
        litellm_passthrough_settings: Mutex<LiteLlmPassthroughSettings>,
        active_litellm_config: Mutex<Option<gateway_core::ProviderRuntimeConfig>>,
        litellm_credential_mapping: Mutex<Option<gateway_core::LiteLlmCredentialMappingRuntime>>,
        pub(super) policy_models: Mutex<Vec<Option<String>>>,
    }

    #[async_trait]
    impl TrafficStore for MemoryUsageStore {
        async fn insert_traffic(&self, _request: &TrafficRequest) -> GatewayResult<()> {
            self.traffic_writes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        async fn traffic_history(
            &self,
            _query: traffic::TrafficQuery,
        ) -> GatewayResult<Vec<TrafficRequest>> {
            Ok(Vec::new())
        }
    }

    #[async_trait]
    impl VirtualKeyLookup for MemoryUsageStore {
        async fn find_by_prefix(
            &self,
            _: &str,
        ) -> GatewayResult<Option<gateway_core::StoredVirtualKey>> {
            Ok(None)
        }
    }

    #[async_trait]
    impl PolicyLookup for MemoryUsageStore {
        async fn policy_for_key(&self, _: Uuid) -> GatewayResult<KeyPolicy> {
            Ok(self.policy.lock().unwrap().clone())
        }

        async fn effective_policy_for_context(
            &self,
            key: Uuid,
            project: Option<Uuid>,
            team: Option<String>,
            route: Option<Route>,
            model: Option<String>,
        ) -> GatewayResult<gateway_core::EffectivePolicy> {
            Ok(gateway_core::EffectivePolicy {
                policy: self
                    .policy_for_context(key, project, team, route, model)
                    .await?,
                guardrail_policy: self.guardrail_policy.lock().unwrap().clone(),
                applied_layers: Vec::new(),
            })
        }

        async fn policy_for_context(
            &self,
            _: Uuid,
            _: Option<Uuid>,
            _: Option<String>,
            route: Option<Route>,
            model: Option<String>,
        ) -> GatewayResult<KeyPolicy> {
            self.policy_models
                .lock()
                .expect("policy models lock")
                .push(model.clone());
            let mut policy = self.policy.lock().unwrap().clone();
            if let Some((name, model_policy)) = self.model_policy.lock().unwrap().as_ref() {
                if model.as_ref() == Some(name) {
                    policy = model_policy.clone();
                }
            }
            if route == Some(Route::AnthropicMessageBatches) {
                policy.allowed_routes.push(Route::AnthropicMessageBatches);
            }
            Ok(policy)
        }
    }

    #[async_trait]
    impl ServiceRegistryLookup for MemoryUsageStore {
        async fn service_registration(
            &self,
            _: &str,
        ) -> GatewayResult<Option<ServiceRegistration>> {
            Ok(None)
        }
    }

    #[async_trait]
    impl ServiceRouteLookup for MemoryUsageStore {
        async fn service_registration_for_route(
            &self,
            _: &http::Method,
            _: &str,
        ) -> GatewayResult<Option<ServiceRegistration>> {
            Ok(None)
        }
    }

    impl Default for MemoryUsageStore {
        fn default() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
                traffic_writes: Default::default(),
                debug_bundles: Mutex::new(Vec::new()),
                guardrail_events: Mutex::new(Vec::new()),
                openai_routes_enabled: Mutex::new(true),
                openai_route_mode: Mutex::new(OpenAiRouteMode::ManagedByGateway),
                litellm_passthrough_settings: Mutex::new(
                    LiteLlmPassthroughSettings::default_with_updated_at(Timestamp::now()),
                ),
                active_litellm_config: Mutex::new(None),
                litellm_credential_mapping: Mutex::new(None),
                policy_models: Mutex::new(Vec::new()),
                policy: Mutex::new(KeyPolicy::default()),
                model_policy: Mutex::new(None),
                guardrail_policy: Mutex::new(GuardrailPolicy::default()),
            }
        }
    }

    #[tokio::test]
    async fn batch_admission_loads_each_distinct_model_policy_once() {
        let store = Arc::new(MemoryUsageStore::default());
        let proxy = RelaynaPingoraProxy::new(
            store.clone(),
            Arc::new(MemoryControlState::default()),
            PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key").unwrap(),
        );
        let key = AuthenticatedKey {
            key_id: Uuid::new_v4(),
            project_id: Some(Uuid::new_v4()),
            key_prefix: "rk_live_test_key".into(),
        };
        let matched = Route::resolve_match(&http::Method::POST, "/v1/messages/batches").unwrap();
        let entries: Vec<_> = (0..3_000)
            .map(|index| {
                serde_json::json!({"params":{
                    "model":if index % 2 == 0 {"first"} else {"second"}, "max_tokens":1
                }})
            })
            .collect();
        let body = serde_json::to_vec(&serde_json::json!({"requests":entries})).unwrap();
        let effective = proxy
            .effective_complete_policy(
                &key,
                &matched,
                false,
                &CompleteRequestBody::new(Bytes::copy_from_slice(&body)),
            )
            .await
            .unwrap();
        check_complete_request_policy(
            &effective.policy,
            &matched,
            &CompleteRequestBody::new(Bytes::copy_from_slice(&body)),
            &extract_generation_features(&body),
        )
        .unwrap();
        assert_eq!(
            *store.policy_models.lock().unwrap(),
            vec![None, Some("first".into()), Some("second".into())]
        );
    }

    #[test]
    fn service_allowlist_also_checks_the_matched_registration() {
        let policy = KeyPolicy {
            allowed_routes: vec![Route::ServiceWildcard],
            allowed_services: vec!["orders".to_owned()],
            allowed_providers: vec![Provider::InternalService],
            ..Default::default()
        };
        let body = CompleteRequestBody::new(Bytes::from_static(br#"{"service":"orders"}"#));
        let features = body.features();
        for (name, expected) in [
            ("orders", Ok(())),
            ("other", Err(GatewayError::PolicyDenied)),
        ] {
            let matched = RouteMatch::service(Route::ServiceWildcard, name);
            assert_eq!(
                check_complete_request_policy(&policy, &matched, &body, &features),
                expected
            );
        }
    }

    #[test]
    fn complete_body_input_token_limits_keep_their_estimation_boundary() {
        let body = br#"{"model":"gpt-test","input":"abcdefgh","max_tokens":12}"#;
        let matched = Route::resolve_match(&http::Method::POST, "/v1/chat/completions").unwrap();
        let features = extract_generation_features(body);
        let estimated = 16;
        assert_eq!(estimate_generation_tokens(body), i64::from(estimated));
        let body = CompleteRequestBody::new(Bytes::from_static(body));
        for limit in [None, Some(estimated), Some(estimated + 1)] {
            let policy = KeyPolicy {
                max_input_tokens_per_request: limit,
                ..KeyPolicy::default()
            };
            assert!(check_complete_request_policy(&policy, &matched, &body, &features).is_ok());
        }
        for limit in [-1, 0, estimated - 1] {
            let policy = KeyPolicy {
                max_input_tokens_per_request: Some(limit),
                ..KeyPolicy::default()
            };
            assert_eq!(
                check_complete_request_policy(&policy, &matched, &body, &features),
                Err(GatewayError::PolicyDenied)
            );
        }
    }

    #[tokio::test]
    async fn unversioned_openai_aliases_use_canonical_direct_litellm_route_mode() {
        let store = Arc::new(MemoryUsageStore::default());
        *store.openai_route_mode.lock().expect("route mode lock") =
            OpenAiRouteMode::DirectLiteLlmPassthrough;
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store,
            control_state: Arc::new(MemoryControlState::default()),
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key")
                .expect("config"),
            auth_runtime: default_auth_runtime_for_tests(),
        };

        for (path, expected_route) in [
            ("/chat/completions", Route::ChatCompletions),
            ("/responses", Route::Responses),
        ] {
            let matched = Route::resolve_match(&http::Method::POST, path).expect("alias route");
            assert_eq!(matched.route, expected_route, "alias path {path}");
            assert_eq!(
                proxy.route_mode(matched.route).await.expect("route mode"),
                OpenAiRouteMode::DirectLiteLlmPassthrough,
                "alias path {path}"
            );
        }
    }

    #[async_trait]
    impl UsageRecorder for MemoryUsageStore {
        async fn insert_usage_event(&self, event: &UsageEvent) -> GatewayResult<()> {
            self.events.lock().expect("events lock").push(event.clone());
            Ok(())
        }
    }

    #[async_trait]
    impl ProviderIntelligenceStore for MemoryUsageStore {
        async fn list_provider_health_states(
            &self,
        ) -> GatewayResult<Vec<gateway_core::ProviderHealthState>> {
            Ok(Vec::new())
        }

        async fn provider_health_check_targets(
            &self,
        ) -> GatewayResult<Vec<gateway_core::ProviderHealthCheckTarget>> {
            Ok(Vec::new())
        }

        async fn upsert_provider_health_state(
            &self,
            state: gateway_core::ProviderHealthState,
        ) -> GatewayResult<gateway_core::ProviderHealthState> {
            Ok(state)
        }

        async fn get_debug_bundle(
            &self,
            request_id: &str,
        ) -> GatewayResult<Option<gateway_core::DebugBundle>> {
            Ok(self
                .debug_bundles
                .lock()
                .expect("debug bundles lock")
                .iter()
                .find(|bundle| bundle.request_id == request_id)
                .cloned())
        }

        async fn insert_debug_bundle(
            &self,
            bundle: gateway_core::DebugBundle,
        ) -> GatewayResult<()> {
            self.debug_bundles
                .lock()
                .expect("debug bundles lock")
                .push(bundle);
            Ok(())
        }

        async fn list_service_registry_snapshots(
            &self,
        ) -> GatewayResult<Vec<gateway_core::ServiceRegistrySnapshot>> {
            Ok(Vec::new())
        }

        async fn insert_service_registry_snapshot(
            &self,
            snapshot: gateway_core::ServiceRegistrySnapshot,
        ) -> GatewayResult<gateway_core::ServiceRegistrySnapshot> {
            Ok(snapshot)
        }

        async fn service_registry_snapshot(
            &self,
            _version: i64,
        ) -> GatewayResult<Option<gateway_core::ServiceRegistrySnapshot>> {
            Ok(None)
        }

        async fn activate_service_registry_import(
            &self,
            _source: String,
            _diff: gateway_core::ServiceImportDiff,
            _services: Vec<gateway_core::StudioServiceImportRequest>,
            _rolled_back_from_version: Option<i64>,
        ) -> GatewayResult<(
            gateway_core::ServiceRegistrySnapshot,
            Vec<gateway_core::ServiceResponse>,
        )> {
            Err(GatewayError::StoreUnavailable)
        }
    }

    #[async_trait]
    impl OpenAiRouteSettingsLookup for MemoryUsageStore {
        async fn route_identity(
            &self,
            _route: Route,
        ) -> GatewayResult<gateway_core::EndpointAccess> {
            Ok(gateway_core::EndpointAccess::default())
        }

        async fn openai_route_enabled(&self, route: Route) -> GatewayResult<bool> {
            if gateway_core::openai_route_id(route).is_some() {
                Ok(*self.openai_routes_enabled.lock().expect("routes lock"))
            } else {
                Ok(true)
            }
        }

        async fn openai_route_mode(&self, route: Route) -> GatewayResult<OpenAiRouteMode> {
            if gateway_core::openai_route_id(route).is_some() {
                Ok(*self.openai_route_mode.lock().expect("route mode lock"))
            } else {
                Ok(OpenAiRouteMode::ManagedByGateway)
            }
        }

        async fn openai_route_limits(
            &self,
            _route: Route,
        ) -> GatewayResult<gateway_core::LiteLlmRouteLimits> {
            Ok(gateway_core::LiteLlmRouteLimits::default())
        }

        async fn anthropic_route_enabled(&self, route: Route) -> GatewayResult<bool> {
            if gateway_core::anthropic_route_id(route).is_some() {
                Ok(*self.openai_routes_enabled.lock().expect("routes lock"))
            } else {
                Ok(true)
            }
        }

        async fn anthropic_route_mode(&self, route: Route) -> GatewayResult<OpenAiRouteMode> {
            if gateway_core::anthropic_route_id(route).is_some() {
                Ok(*self.openai_route_mode.lock().expect("route mode lock"))
            } else {
                Ok(OpenAiRouteMode::ManagedByGateway)
            }
        }

        async fn anthropic_route_limits(
            &self,
            _route: Route,
        ) -> GatewayResult<gateway_core::LiteLlmRouteLimits> {
            Ok(gateway_core::LiteLlmRouteLimits::default())
        }

        async fn litellm_passthrough_settings(&self) -> GatewayResult<LiteLlmPassthroughSettings> {
            Ok(self
                .litellm_passthrough_settings
                .lock()
                .expect("passthrough settings lock")
                .clone())
        }
    }

    #[async_trait]
    impl ProviderConfigLookup for MemoryUsageStore {
        async fn active_litellm_config(
            &self,
        ) -> GatewayResult<Option<gateway_core::ProviderRuntimeConfig>> {
            Ok(self
                .active_litellm_config
                .lock()
                .expect("active litellm config lock")
                .clone())
        }

        async fn litellm_credential_mapping_for_context(
            &self,
            _key_id: Uuid,
            _project_id: Option<Uuid>,
        ) -> GatewayResult<Option<gateway_core::LiteLlmCredentialMappingRuntime>> {
            Ok(self
                .litellm_credential_mapping
                .lock()
                .expect("litellm mapping lock")
                .clone())
        }
    }

    #[async_trait]
    impl GuardrailStore for MemoryUsageStore {
        async fn list_guardrail_definitions(&self) -> GatewayResult<Vec<GuardrailDefinition>> {
            Ok(vec![gateway_core::pii_redact_definition()])
        }

        async fn guardrail_policy_for_key(&self, _key_id: Uuid) -> GatewayResult<GuardrailPolicy> {
            Ok(GuardrailPolicy::default())
        }

        async fn upsert_guardrail_policy_for_key(
            &self,
            _key_id: Uuid,
            _policy: &GuardrailPolicy,
        ) -> GatewayResult<()> {
            Ok(())
        }

        async fn insert_guardrail_execution_event(
            &self,
            event: &GuardrailExecutionEvent,
        ) -> GatewayResult<()> {
            self.guardrail_events
                .lock()
                .expect("guardrail events lock")
                .push(event.clone());
            Ok(())
        }
    }

    #[derive(Default)]
    pub(super) struct MemoryControlState {
        pub(super) token_calls: Mutex<Vec<(Option<i32>, i64)>>,
        token_count: Mutex<i64>,
        released: Mutex<Vec<(Uuid, String)>>,
        pub(super) delete_barrier: Mutex<Option<Arc<tokio::sync::Barrier>>>,
    }

    #[async_trait]
    impl BudgetStore for MemoryControlState {
        async fn check_budget(
            &self,
            _key_id: Uuid,
            _daily_budget_usd: Option<f64>,
            _monthly_budget_usd: Option<f64>,
            _now: Timestamp,
        ) -> GatewayResult<BudgetDecision> {
            Ok(BudgetDecision::Allowed(BudgetState {
                daily_spend_usd: 0.0,
                monthly_spend_usd: 0.0,
            }))
        }

        async fn add_budget_spend(
            &self,
            _key_id: Uuid,
            _estimated_cost_usd: f64,
            _now: Timestamp,
        ) -> GatewayResult<()> {
            Ok(())
        }

        async fn admit_budget(
            &self,
            key_id: Uuid,
            _reservation_id: &str,
            _estimated_cost_usd: f64,
            daily_budget_usd: Option<f64>,
            monthly_budget_usd: Option<f64>,
            now: Timestamp,
        ) -> GatewayResult<BudgetDecision> {
            self.check_budget(key_id, daily_budget_usd, monthly_budget_usd, now)
                .await
        }

        async fn reserve_budget(
            &self,
            _key_id: Uuid,
            _request_id: &str,
            _estimated_cost_usd: f64,
            _now: Timestamp,
        ) -> GatewayResult<()> {
            Ok(())
        }

        async fn reconcile_budget_reservation(
            &self,
            _key_id: Uuid,
            _request_id: &str,
            _actual_cost_usd: f64,
            _now: Timestamp,
        ) -> GatewayResult<()> {
            Ok(())
        }

        async fn release_budget_reservation(
            &self,
            key_id: Uuid,
            request_id: &str,
        ) -> GatewayResult<()> {
            self.released
                .lock()
                .expect("released lock")
                .push((key_id, request_id.to_owned()));
            Ok(())
        }
    }

    #[async_trait]
    impl RateLimitStore for MemoryControlState {
        async fn check_request_rate_limit(
            &self,
            _key_id: Uuid,
            _rpm_limit: Option<i32>,
            _now: Timestamp,
        ) -> GatewayResult<RateLimitDecision> {
            Ok(RateLimitDecision::Allowed { count: 1 })
        }

        async fn check_token_rate_limit(
            &self,
            _key_id: Uuid,
            tpm_limit: Option<i32>,
            estimated_tokens: i64,
            _now: Timestamp,
        ) -> GatewayResult<RateLimitDecision> {
            self.token_calls
                .lock()
                .unwrap()
                .push((tpm_limit, estimated_tokens));
            let Some(limit) = tpm_limit else {
                return Ok(RateLimitDecision::Allowed { count: 0 });
            };
            let mut count = self.token_count.lock().unwrap();
            *count += estimated_tokens.max(0);
            if *count > i64::from(limit) {
                Ok(RateLimitDecision::Exceeded {
                    count: *count,
                    retry_after_seconds: Some(60),
                })
            } else {
                Ok(RateLimitDecision::Allowed { count: *count })
            }
        }
    }

    #[tokio::test]
    async fn in_memory_proxy_dependencies_cover_their_complete_trait_contracts() {
        let store = MemoryUsageStore::default();
        assert!(store
            .list_provider_health_states()
            .await
            .unwrap()
            .is_empty());
        assert!(store
            .provider_health_check_targets()
            .await
            .unwrap()
            .is_empty());
        assert!(store
            .list_service_registry_snapshots()
            .await
            .unwrap()
            .is_empty());
        assert!(store.service_registry_snapshot(1).await.unwrap().is_none());
        assert!(store.get_debug_bundle("missing").await.unwrap().is_none());

        let mut ctx = new_pingora_context_for_tests();
        ctx.request_id = "dependency-contract".to_owned();
        let bundle = debug_bundle_for_ctx(&ctx, 500);
        store.insert_debug_bundle(bundle).await.unwrap();
        assert!(store
            .get_debug_bundle("dependency-contract")
            .await
            .unwrap()
            .is_some());

        assert!(store
            .openai_route_enabled(Route::ChatCompletions)
            .await
            .unwrap());
        assert!(store.openai_route_enabled(Route::Summary).await.unwrap());
        assert_eq!(
            store
                .openai_route_mode(Route::ChatCompletions)
                .await
                .unwrap(),
            OpenAiRouteMode::ManagedByGateway
        );
        assert_eq!(
            store.openai_route_mode(Route::Summary).await.unwrap(),
            OpenAiRouteMode::ManagedByGateway
        );
        store.openai_route_limits(Route::Responses).await.unwrap();
        assert!(store
            .anthropic_route_enabled(Route::AnthropicMessages)
            .await
            .unwrap());
        assert!(store.anthropic_route_enabled(Route::Summary).await.unwrap());
        assert_eq!(
            store
                .anthropic_route_mode(Route::AnthropicMessages)
                .await
                .unwrap(),
            OpenAiRouteMode::ManagedByGateway
        );
        assert_eq!(
            store.anthropic_route_mode(Route::Summary).await.unwrap(),
            OpenAiRouteMode::ManagedByGateway
        );
        store
            .anthropic_route_limits(Route::AnthropicMessages)
            .await
            .unwrap();
        store.litellm_passthrough_settings().await.unwrap();
        assert!(store.active_litellm_config().await.unwrap().is_none());
        assert!(store
            .litellm_credential_mapping_for_context(Uuid::new_v4(), None)
            .await
            .unwrap()
            .is_none());
        assert_eq!(store.list_guardrail_definitions().await.unwrap().len(), 1);
        store
            .guardrail_policy_for_key(Uuid::new_v4())
            .await
            .unwrap();
        store
            .upsert_guardrail_policy_for_key(Uuid::new_v4(), &GuardrailPolicy::default())
            .await
            .unwrap();

        let control = MemoryControlState::default();
        let key_id = Uuid::new_v4();
        let now = Timestamp::now();
        control
            .check_budget(key_id, Some(1.0), Some(10.0), now)
            .await
            .unwrap();
        control.add_budget_spend(key_id, 0.1, now).await.unwrap();
        control
            .reserve_budget(key_id, "request", 0.1, now)
            .await
            .unwrap();
        control
            .reconcile_budget_reservation(key_id, "request", 0.2, now)
            .await
            .unwrap();
        control
            .release_budget_reservation(key_id, "request")
            .await
            .unwrap();
        control
            .check_request_rate_limit(key_id, Some(10), now)
            .await
            .unwrap();
        control
            .check_token_rate_limit(key_id, Some(100), 10, now)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn disconnect_cleanup_records_failure_usage_and_releases_stream_reservation() {
        let store = Arc::new(MemoryUsageStore::default());
        let control_state = Arc::new(MemoryControlState::default());
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store: store.clone(),
            control_state: control_state.clone(),
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key")
                .expect("config"),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let key = AuthenticatedKey {
            key_id: Uuid::new_v4(),
            project_id: Some(Uuid::new_v4()),
            key_prefix: "rk_live_test_key".to_owned(),
        };
        let mut ctx = new_pingora_context_for_tests();
        ctx.request_id = "req_disconnect".to_owned();
        ctx.route = Some(Route::ChatCompletions);
        ctx.route_match =
            Some(Route::resolve_match(&http::Method::POST, "/v1/chat/completions").expect("route"));
        ctx.key = Some(key.clone());
        ctx.is_streaming = true;
        ctx.budget_reserved = true;

        proxy
            .record_terminal_usage(
                &mut ctx,
                &key,
                Route::ChatCompletions,
                &GatewayError::UpstreamConnection,
                Timestamp::now(),
            )
            .await;

        let events = store.events.lock().expect("events lock");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].request_id, "req_disconnect");
        assert_eq!(events[0].status_code, 502);
        drop(events);
        assert!(ctx.terminal_usage_recorded);
        assert_eq!(
            control_state
                .released
                .lock()
                .expect("released lock")
                .as_slice(),
            &[(key.key_id, ctx.reservation_id.clone())]
        );
    }

    #[tokio::test]
    async fn fallback_usage_records_final_provider_and_count() {
        let store = Arc::new(MemoryUsageStore::default());
        let control_state = Arc::new(MemoryControlState::default());
        let proxy = RelaynaPingoraProxy {
            request_log: None,
            foundry_tokens: Default::default(),
            connection_limits: Arc::new(ConnectionLimits::default()),
            store: store.clone(),
            control_state,
            config: PingoraLiteLlmConfig::from_base_url("http://127.0.0.1:4000", "service-key")
                .expect("config"),
            auth_runtime: default_auth_runtime_for_tests(),
        };
        let key = AuthenticatedKey {
            key_id: Uuid::new_v4(),
            project_id: Some(Uuid::new_v4()),
            key_prefix: "rk_live_test_key".to_owned(),
        };
        let mut ctx = new_pingora_context_for_tests();
        ctx.request_id = "req_fallback".to_owned();
        ctx.route = Some(Route::DirectOpenAi);
        ctx.route_match = Some(
            Route::resolve_match(&http::Method::POST, "/providers/openai/v1/chat/completions")
                .expect("route"),
        );
        ctx.key = Some(key.clone());
        ctx.fallback_count = 1;

        proxy
            .record_terminal_usage(
                &mut ctx,
                &key,
                Route::DirectOpenAi,
                &GatewayError::UpstreamConnection,
                Timestamp::now(),
            )
            .await;

        let events = store.events.lock().expect("events lock");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].request_id, "req_fallback");
        assert_eq!(events[0].provider, Provider::LiteLlm);
        assert_eq!(events[0].fallback_count, 1);
    }

    #[test]
    fn debug_bundle_hashes_prefixes_without_storing_prompt_text() {
        let mut ctx = new_pingora_context_for_tests();
        let project_id = Uuid::new_v4();
        ctx.request_id = "req_debug".to_owned();
        ctx.route = Some(Route::ChatCompletions);
        ctx.key = Some(AuthenticatedKey {
            key_id: Uuid::new_v4(),
            project_id: Some(project_id),
            key_prefix: "rk_live_test_key".to_owned(),
        });
        ctx.route_match =
            Some(Route::resolve_match(&http::Method::POST, "/v1/chat/completions").expect("route"));
        ctx.body_prefix = RequestPrefix::complete(br#"{"messages":[{"content":"secret prompt"}]}"#);
        ctx.response_body_prefix =
            br#"{"choices":[{"message":{"content":"secret answer"}}]}"#.to_vec();

        let bundle = debug_bundle_for_ctx(&ctx, 200);

        assert_eq!(bundle.request_id, "req_debug");
        assert_eq!(bundle.project_id, Some(project_id));
        assert!(bundle
            .request_hash
            .as_ref()
            .expect("request hash")
            .starts_with("siphash:"));
        assert!(bundle
            .response_hash
            .as_ref()
            .expect("response hash")
            .starts_with("siphash:"));
        let encoded = serde_json::to_string(&bundle).expect("json");
        assert!(!encoded.contains("secret prompt"));
        assert!(!encoded.contains("secret answer"));
    }

    #[test]
    fn service_version_capture_is_bounded_non_destructive_and_stream_safe() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.route_match = Some(service_route_match_for_persisted_registration(
            &http::Method::GET,
            "/services/orders/42",
            "orders",
        ));
        ctx.is_streaming = true;
        let mut response = ResponseHeader::build(200, Some(3)).expect("response");
        response
            .insert_header("x-relayna-service-version", "orders-2026.08+7")
            .expect("version header");
        response
            .insert_header("authorization", "Bearer upstream-secret")
            .expect("credential header");

        capture_service_version(&response, &mut ctx);

        assert_eq!(ctx.service_version.as_deref(), Some("orders-2026.08+7"));
        assert!(ctx.is_streaming);
        assert_eq!(
            response
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer upstream-secret")
        );
        assert_eq!(response.status.as_u16(), 200);
    }

    #[test]
    fn malformed_service_versions_are_ignored_without_touching_the_response() {
        for invalid in [
            "",
            " leading-space",
            "contains/slash",
            "Bearer secret",
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abc",
        ] {
            let mut ctx = new_pingora_context_for_tests();
            ctx.route_match = Some(service_route_match_for_persisted_registration(
                &http::Method::GET,
                "/services/orders/42",
                "orders",
            ));
            let mut response = ResponseHeader::build(200, Some(1)).expect("response");
            response
                .insert_header("x-relayna-service-version", invalid)
                .expect("invalid version remains a valid HTTP header");

            capture_service_version(&response, &mut ctx);

            assert_eq!(ctx.service_version, None, "invalid value {invalid:?}");
            assert_eq!(
                response
                    .headers
                    .get("x-relayna-service-version")
                    .and_then(|value| value.to_str().ok()),
                Some(invalid)
            );
        }
    }
}

#[cfg(test)]
mod traffic_regressions {
    use super::*;

    #[test]
    fn rejected_socket_attempt_is_classified_and_runtime_finishes_before_recording() {
        let before = gateway_telemetry::runtime_snapshot(60).totals;
        let mut ctx = new_pingora_context_for_tests();
        ctx.runtime_request = Some(gateway_telemetry::runtime_request_started(
            gateway_telemetry::RuntimeTransport::Http,
        ));
        // A disallowed/malformed upgrade never becomes an admitted socket.
        ctx.socket_requested = true;
        traffic_step(&mut ctx, "routing");
        assert!(!ctx.socket);
        assert_eq!(ctx.traffic.protocol(), "websocket");
        finish_traffic(&mut ctx, Some(400), None);
        assert_eq!(ctx.traffic.diagnostics.outcome.as_deref(), Some("failed"));
        assert!(ctx.traffic.completed_at.is_some());
        finish_runtime_traffic(&mut ctx);
        assert!(ctx.runtime_request.is_none());
        // Recording happens afterward and can neither prevent nor repeat finish.
        ctx.traffic.recording_failed("request_traffic");
        finish_runtime_traffic(&mut ctx);
        let after = gateway_telemetry::runtime_snapshot(60).totals;
        assert!(after.completed > before.completed);
        assert!(after.websocket_completed > before.websocket_completed);
        assert!(after.rejected > before.rejected);
        assert!(after.unattributed > before.unattributed);
    }

    #[test]
    fn terminal_capture_needs_neither_route_nor_key() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.traffic.request_id = ctx.request_id.clone();
        traffic_step(&mut ctx, "authentication");
        traffic_gateway_error(&mut ctx, &GatewayError::InvalidVirtualKey);
        finish_traffic(&mut ctx, Some(401), None);
        let snapshot = traffic::monitor().batch(None);
        let record = snapshot
            .rows
            .iter()
            .find(|row| row.id == ctx.traffic.id)
            .unwrap();
        assert!(record.completed);
        assert!(record.key_id.is_none());
        assert!(record.endpoint.is_none());
        assert_eq!(
            record.diagnostics.failure_code.as_deref(),
            Some("invalid_virtual_key")
        );
    }

    #[test]
    fn late_admission_failures_identify_the_check_after_upstream_preparation() {
        for (error, stage) in [
            (GatewayError::PolicyDenied, "policy"),
            (GatewayError::BudgetExceeded, "budget"),
            (
                GatewayError::RateLimitExceeded {
                    retry_after_seconds: None,
                },
                "rate_limit",
            ),
            (
                GatewayError::TokenRateLimitExceeded {
                    retry_after_seconds: Some(70),
                },
                "rate_limit",
            ),
        ] {
            let mut ctx = new_pingora_context_for_tests();
            traffic_step(&mut ctx, "upstream_request_prepared");
            traffic_gateway_error(&mut ctx, &error);
            assert_eq!(
                ctx.traffic.diagnostics.failure_stage.as_deref(),
                Some(stage)
            );
            assert_eq!(
                ctx.traffic.diagnostics.failure_source.as_deref(),
                Some("gateway")
            );
            assert!(ctx.traffic.diagnostics.upstream_status.is_none());
        }
    }

    #[test]
    fn control_state_error_keeps_budget_stage_and_no_upstream_attempt() {
        let mut ctx = new_pingora_context_for_tests();
        traffic_step(&mut ctx, "budget");
        traffic_gateway_error(&mut ctx, &GatewayError::ControlStateUnavailable);
        finish_traffic(&mut ctx, Some(503), None);
        assert_eq!(
            ctx.traffic.diagnostics.failure_stage.as_deref(),
            Some("budget")
        );
        assert_eq!(
            ctx.traffic.diagnostics.failure_code.as_deref(),
            Some("control_state_unavailable")
        );
        assert_eq!(ctx.traffic.attempts, 0);
    }

    #[test]
    fn stream_failure_does_not_overwrite_delivered_http_status() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.traffic.streaming = true;
        ctx.traffic.diagnostics.upstream_status = Some(200);
        traffic_step(&mut ctx, "response_body");
        let error = PingoraError::new_up(ErrorType::ConnectionClosed);
        finish_traffic(&mut ctx, Some(200), Some(&error));
        assert_eq!(ctx.traffic.client_status, Some(200));
        assert_eq!(
            ctx.traffic.diagnostics.outcome.as_deref(),
            Some("stream_interrupted")
        );
        assert_eq!(
            ctx.traffic.diagnostics.failure_code.as_deref(),
            Some("upstream_connection_closed")
        );
    }

    #[test]
    fn upstream_http_failure_and_tls_failure_are_distinct() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.traffic.diagnostics.upstream_status = Some(503);
        traffic_step(&mut ctx, "upstream_response");
        finish_traffic(&mut ctx, Some(503), None);
        assert_eq!(
            ctx.traffic.diagnostics.failure_source.as_deref(),
            Some("upstream")
        );
        assert_eq!(
            ctx.traffic.diagnostics.failure_code.as_deref(),
            Some("upstream_http_error")
        );
        assert_eq!(
            traffic_transport_error(&PingoraError::new_up(ErrorType::InvalidCert)),
            ("upstream", "upstream_certificate_invalid")
        );
    }
}

#[cfg(test)]
#[async_trait]
impl AccessaStore for tests::MemoryControlState {
    async fn accessa_get(&self, _: &str) -> GatewayResult<Option<String>> {
        Err(GatewayError::ControlStateUnavailable)
    }
    async fn accessa_put(&self, _: &str, _: &str, _: u64, _: bool) -> GatewayResult<bool> {
        Err(GatewayError::ControlStateUnavailable)
    }
    async fn accessa_delete(&self, _: &str) -> GatewayResult<()> {
        let barrier = self.delete_barrier.lock().unwrap().clone();
        if let Some(barrier) = barrier {
            barrier.wait().await;
        }
        Err(GatewayError::ControlStateUnavailable)
    }
}
