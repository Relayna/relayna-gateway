mod route_takeover;
use async_trait::async_trait;
use chrono::Datelike;
use gateway_core::observability::{CustomerUsageFilter, CustomerUsageRow};
use gateway_core::route_takeover::{RouteChange, RouteOwner, RuntimeOwner};
use gateway_core::{
    access::{
        ManagedIdentityBinding, ManagedIdentityCreateRequest, ManagedIdentityPatchRequest,
        ManagedIdentityProjectBinding, ManagedIdentityProjectCreateRequest,
        ManagedIdentityProjectPatchRequest, MemberPatchRequest, MemberStatus, NewPortalSession,
        OidcLoginTransaction, OwnerProjectKey, PortalAccessStore, PortalAdminBootstrapPolicy,
        PortalMember, PortalMemberLogin, ProjectMembership, ProjectMembershipUpsertRequest,
        ServiceMemberRole, ServiceMembership, ServiceMembershipUpsertRequest, StoredPortalSession,
        PORTAL_ROLE_ADMIN,
    },
    admin::{
        normalize_key_name, AdminKeyCreate, AdminKeyOwnerType, AdminKeyPatch, AdminKeyResponse,
        AdminPolicyLayerResponse, AdminPolicyLayerUpsert, AdminPolicyResponse,
    },
    auth::{StoredVirtualKey, VirtualKeyLookup},
    auth_settings::{
        AdminGatewayAuthSettingsStore, GatewayAuthSettingsPatchRequest, StoredGatewayAuthSettings,
    },
    default_route_pattern, litellm_exposure_str, openai_route_mode_str, operator_token_prefix,
    parse_litellm_exposure, parse_openai_route_mode, parse_provider_config_kind,
    projects::{ProjectCreateRequest, ProjectPatchRequest, ProjectResponse},
    provider_config_kind_str,
    provider_configs::{
        credential_header_mode_str, credential_header_value_format_str,
        credential_mapping_scope_str, parse_credential_header_mode,
        parse_credential_header_value_format, parse_credential_mapping_scope,
        AdminProviderConfigStore, LiteLlmCredentialMappingResponse,
        LiteLlmCredentialMappingRuntime, LiteLlmCredentialMappingScope,
        LiteLlmCredentialMappingUpsertRequest, ProviderConfigCreateRequest, ProviderConfigLookup,
        ProviderConfigPatchRequest, ProviderConfigResponse, ProviderRuntimeConfig,
    },
    resolve_effective_policy,
    services::{
        AdminServiceStore, ServiceCostMode, ServiceCreateRequest, ServiceEndpointPricingRule,
        ServiceOpenApiEndpoint, ServicePatchRequest, ServicePricingRule, ServiceRegistration,
        ServiceRegistryLookup, ServiceResponse, ServiceRouteLookup, ServiceSource,
        ServiceSyncStatus, ServiceSyncStatusResponse, StudioServiceImportRequest,
    },
    studio_settings::{
        normalize_base_url, normalize_secret, AdminStudioConnectionStore, PatchValue,
        StoredStudioConnection, StudioConnectionPatchRequest,
    },
    verify_stored_operator_token, AdminAuditStore, AdminGuardrailDefinitionResponse, AdminKeyStore,
    AdminKeyUsageSummary, AdminOpenAiRouteStore, AdminPolicyLayerStore, AdminProjectStore,
    AuditEvent, AuditEventCreate, AuditEventQuery, CircuitBreakerState, DebugBundle,
    EntraIdentityContext, FallbackAttempt, GatewayError, GatewayResult,
    GuardrailAdminCreateRequest, GuardrailAdminPatchRequest, GuardrailDefinition,
    GuardrailEventQuery, GuardrailExecutionEvent, GuardrailExecutionSummary, GuardrailMode,
    GuardrailObservabilityStore, GuardrailPolicy, GuardrailProviderKind, GuardrailStore, KeyPolicy,
    LiteLlmPassthroughSettings, LiteLlmPassthroughSettingsPatchRequest, LiteLlmRouteLimits,
    OpenAiRouteConfigPatchRequest, OpenAiRouteMode, OpenAiRouteSetting, OpenAiRouteSettingsLookup,
    OperatorAuthorization, OperatorTokenMaterial, OperatorTokenResponse, OperatorTokenStore,
    PolicyLayer, PolicyLayerKind, ProjectUsageSummary, Provider, ProviderHealth,
    ProviderHealthCheckTarget, ProviderHealthState, ProviderHealthStatus,
    ProviderIntelligenceStore, Route, ServiceImportDiff, ServiceRegistrySnapshot,
    StoredOperatorToken, UnusedKey, UsageBreakdown, UsageBreakdownDimension, UsageDashboard,
    UsageDashboardBreakdowns, UsageEvent, UsageEventsPage, UsageExport, UsageExportRow,
    UsageFilterValues, UsageFilterValuesQuery, UsagePage, UsageProjectKeyServiceBreakdown,
    UsageQuery, UsageQueryStore, UsageRecorder, UsageServiceTimeseriesPoint, UsageStatus,
    UsageSummary, UsageTimeseriesPoint, UsageVersionTransition, VirtualKeyMaterial,
    MAX_USAGE_VERSION_TRANSITIONS,
};
use sqlx::{
    postgres::PgPoolOptions, types::Json, PgPool, Postgres, QueryBuilder, Row, Transaction,
};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("postgres error: {0}")]
    Postgres(#[from] sqlx::Error),
    #[error("postgres migration error: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
}

#[derive(Clone)]
pub struct PostgresStore {
    pool: PgPool,
    // Usage cannot retain all authentication/write connections while PostgreSQL
    // finishes a cancelled client query. This pool never executes mutations.
    usage_pool: PgPool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BudgetCounterSeed {
    pub key_id: Uuid,
    pub daily_spend_usd: f64,
    pub monthly_spend_usd: f64,
}

impl PostgresStore {
    pub async fn connect(database_url: &str) -> Result<Self, StoreError> {
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .connect(database_url)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self::new(pool))
    }

    pub fn new(pool: PgPool) -> Self {
        let usage_pool = PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(std::time::Duration::from_secs(2))
            .after_connect(|connection, _| {
                Box::pin(async move {
                    // A server-enforced deadline remains effective if the HTTP
                    // future is dropped. It applies only to this dedicated pool.
                    sqlx::query("SET statement_timeout = '15s'")
                        .execute(&mut *connection)
                        .await?;
                    // Time/project selectivity varies widely between Usage
                    // reads. A cached generic plan can turn a 30-day ledger
                    // scan into a lossy bitmap scan after five executions.
                    sqlx::query("SET plan_cache_mode = force_custom_plan")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_lazy_with(pool.connect_options().as_ref().clone());
        Self { pool, usage_pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn has_active_operator_token(&self) -> GatewayResult<bool> {
        sqlx::query_scalar::<_, bool>(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM operator_tokens
                WHERE disabled = false AND revoked_at IS NULL
            )
            "#,
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)
    }

    pub async fn ready(&self) -> Result<(), StoreError> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    pub async fn budget_counter_seeds(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<Vec<BudgetCounterSeed>> {
        let (day_start, month_start) = budget_counter_windows(now)?;

        let rows = sqlx::query(
            r#"
            SELECT
                k.id AS key_id,
                COALESCE(
                    SUM(COALESCE(u.budget_estimated_cost, u.estimated_cost)) FILTER (
                        WHERE u.created_at >= $2
                    ),
                    0
                )::double precision AS daily_spend_usd,
                COALESCE(SUM(COALESCE(u.budget_estimated_cost, u.estimated_cost)), 0)::double precision AS monthly_spend_usd
            FROM api_keys k
            LEFT JOIN usage_events u
                ON u.key_id = k.id
               AND u.created_at >= $3
               AND COALESCE(u.budget_estimated_cost, u.estimated_cost) > 0
            WHERE k.disabled = false
              AND k.revoked_at IS NULL
              AND (k.expires_at IS NULL OR k.expires_at > $1)
            GROUP BY k.id
            "#,
        )
        .bind(now)
        .bind(day_start)
        .bind(month_start)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        rows.iter()
            .map(|row| {
                Ok(BudgetCounterSeed {
                    key_id: row.try_get("key_id")?,
                    daily_spend_usd: row.try_get("daily_spend_usd")?,
                    monthly_spend_usd: row.try_get("monthly_spend_usd")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn upsert_policy_in_tx(
        tx: &mut Transaction<'_, Postgres>,
        key_id: Uuid,
        policy: &KeyPolicy,
    ) -> GatewayResult<()> {
        sqlx::query(
            r#"
            INSERT INTO key_policies (
                key_id,
                deny,
                allowed_routes,
                allowed_models,
                allowed_providers,
                allowed_services,
                rpm_limit,
                tpm_limit,
                daily_budget_usd,
                monthly_budget_usd,
                allow_streaming,
                allow_tools,
                max_requests_per_day,
                max_tokens_per_day,
                max_cost_per_request,
                max_input_tokens_per_request,
                max_output_tokens_per_request,
                allowed_hours_utc,
                unused_key_auto_disable_after_days,
                max_request_body_bytes,
                max_response_body_bytes,
                max_stream_duration_seconds,
                max_sse_event_bytes,
                max_tool_call_count,
                max_tool_schema_bytes,
                policy_version
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26)
            ON CONFLICT (key_id) DO UPDATE SET
                deny = EXCLUDED.deny,
                allowed_routes = EXCLUDED.allowed_routes,
                allowed_models = EXCLUDED.allowed_models,
                allowed_providers = EXCLUDED.allowed_providers,
                allowed_services = EXCLUDED.allowed_services,
                rpm_limit = EXCLUDED.rpm_limit,
                tpm_limit = EXCLUDED.tpm_limit,
                daily_budget_usd = EXCLUDED.daily_budget_usd,
                monthly_budget_usd = EXCLUDED.monthly_budget_usd,
                allow_streaming = EXCLUDED.allow_streaming,
                allow_tools = EXCLUDED.allow_tools,
                max_requests_per_day = EXCLUDED.max_requests_per_day,
                max_tokens_per_day = EXCLUDED.max_tokens_per_day,
                max_cost_per_request = EXCLUDED.max_cost_per_request,
                max_input_tokens_per_request = EXCLUDED.max_input_tokens_per_request,
                max_output_tokens_per_request = EXCLUDED.max_output_tokens_per_request,
                allowed_hours_utc = EXCLUDED.allowed_hours_utc,
                unused_key_auto_disable_after_days = EXCLUDED.unused_key_auto_disable_after_days,
                max_request_body_bytes = EXCLUDED.max_request_body_bytes,
                max_response_body_bytes = EXCLUDED.max_response_body_bytes,
                max_stream_duration_seconds = EXCLUDED.max_stream_duration_seconds,
                max_sse_event_bytes = EXCLUDED.max_sse_event_bytes,
                max_tool_call_count = EXCLUDED.max_tool_call_count,
                max_tool_schema_bytes = EXCLUDED.max_tool_schema_bytes,
                policy_version = key_policies.policy_version + 1,
                updated_at = now()
            "#,
        )
        .bind(key_id)
        .bind(policy.deny)
        .bind(route_strings(&policy.allowed_routes))
        .bind(&policy.allowed_models)
        .bind(provider_strings(&policy.allowed_providers))
        .bind(&policy.allowed_services)
        .bind(policy.rpm_limit)
        .bind(policy.tpm_limit)
        .bind(policy.daily_budget_usd)
        .bind(policy.monthly_budget_usd)
        .bind(policy.allow_streaming)
        .bind(policy.allow_tools)
        .bind(policy.max_requests_per_day)
        .bind(policy.max_tokens_per_day)
        .bind(policy.max_cost_per_request)
        .bind(policy.max_input_tokens_per_request)
        .bind(policy.max_output_tokens_per_request)
        .bind(&policy.allowed_hours_utc)
        .bind(policy.unused_key_auto_disable_after_days)
        .bind(policy.max_request_body_bytes)
        .bind(policy.max_response_body_bytes)
        .bind(policy.max_stream_duration_seconds)
        .bind(policy.max_sse_event_bytes)
        .bind(policy.max_tool_call_count)
        .bind(policy.max_tool_schema_bytes)
        .bind(policy.policy_version.max(1))
        .execute(&mut **tx)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        Ok(())
    }

    async fn upsert_guardrail_policy_in_tx(
        tx: &mut Transaction<'_, Postgres>,
        key_id: Uuid,
        policy: &GuardrailPolicy,
    ) -> GatewayResult<()> {
        policy.validate()?;
        sqlx::query(
            r#"
            INSERT INTO key_guardrail_policies (
                key_id,
                mandatory_guardrails,
                optional_guardrails,
                forbidden_guardrails,
                guardrail_config_overrides
            )
            VALUES ($1, $2, $3, $4, $5)
            ON CONFLICT (key_id) DO UPDATE SET
                mandatory_guardrails = EXCLUDED.mandatory_guardrails,
                optional_guardrails = EXCLUDED.optional_guardrails,
                forbidden_guardrails = EXCLUDED.forbidden_guardrails,
                guardrail_config_overrides = EXCLUDED.guardrail_config_overrides,
                updated_at = now()
            "#,
        )
        .bind(key_id)
        .bind(&policy.mandatory_guardrails)
        .bind(&policy.optional_guardrails)
        .bind(&policy.forbidden_guardrails)
        .bind(Json(&policy.guardrail_config_overrides))
        .execute(&mut **tx)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(())
    }

    async fn response_for_key(&self, key_id: Uuid) -> GatewayResult<Option<AdminKeyResponse>> {
        let Some(row) = sqlx::query(
            r#"
            SELECT
                k.id,
                k.owner_type,
                k.project_id,
                k.key_prefix,
                k.name,
                k.disabled,
                k.revoked_at,
                k.expires_at,
                k.rotation_due_at,
                k.last_used_at,
                k.created_at,
                k.updated_at,
                COALESCE(
                    ARRAY(
                        SELECT service_name
                        FROM key_service_links
                        WHERE key_id = k.id
                        ORDER BY service_name
                    ),
                    ARRAY[]::text[]
                ) AS service_names,
                p.allowed_routes,
                p.allowed_models,
                p.allowed_providers,
                p.allowed_services,
                p.deny,
                p.rpm_limit,
                p.tpm_limit,
                p.daily_budget_usd,
                p.monthly_budget_usd,
                p.allow_streaming,
                p.allow_tools,
                p.max_requests_per_day,
                p.max_tokens_per_day,
                p.max_cost_per_request,
                p.max_input_tokens_per_request,
                p.max_output_tokens_per_request,
                p.allowed_hours_utc,
                p.unused_key_auto_disable_after_days,
                p.max_request_body_bytes,
                p.max_response_body_bytes,
                p.max_stream_duration_seconds,
                p.max_sse_event_bytes,
                p.max_tool_call_count,
                p.max_tool_schema_bytes,
                p.policy_version,
                COALESCE(gp.mandatory_guardrails, ARRAY[]::text[]) AS mandatory_guardrails,
                COALESCE(gp.optional_guardrails, ARRAY[]::text[]) AS optional_guardrails,
                COALESCE(gp.forbidden_guardrails, ARRAY[]::text[]) AS forbidden_guardrails,
                COALESCE(gp.guardrail_config_overrides, '{}'::jsonb) AS guardrail_config_overrides
            FROM api_keys k
            LEFT JOIN key_policies p ON p.key_id = k.id
            LEFT JOIN key_guardrail_policies gp ON gp.key_id = k.id
            WHERE k.id = $1
            "#,
        )
        .bind(key_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        else {
            return Ok(None);
        };

        admin_key_response_from_row(&row).map(Some)
    }

    async fn validate_guardrail_policy_catalog(
        &self,
        policy: &GuardrailPolicy,
    ) -> GatewayResult<()> {
        policy.validate()?;
        let names = referenced_guardrail_policy_names(policy);
        if names.is_empty() {
            return Ok(());
        }
        let known_count = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COUNT(*)::bigint
            FROM guardrail_definitions
            WHERE name = ANY($1)
            "#,
        )
        .bind(&names)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        if known_count != i64::try_from(names.len()).unwrap_or(i64::MAX) {
            return Err(GatewayError::InvalidGuardrailRequest);
        }
        Ok(())
    }

    async fn policy_layers_for_context(
        &self,
        project_id: Option<Uuid>,
        team_id: Option<String>,
        route: Option<Route>,
        model: Option<String>,
        fallback_policy: &KeyPolicy,
    ) -> GatewayResult<Vec<PolicyLayer>> {
        let mut rows = sqlx::query(
            r#"
            SELECT layer_kind, scope_id, policy, guardrail_policy, policy_version
            FROM policy_layers
            WHERE (layer_kind = 'global' AND scope_id IS NULL)
               OR (layer_kind = 'project' AND scope_id = $1)
               OR (layer_kind = 'team' AND scope_id = $2)
               OR (layer_kind = 'route' AND scope_id = $3)
               OR (layer_kind = 'model' AND scope_id = $4)
            ORDER BY CASE layer_kind
                WHEN 'global' THEN 1
                WHEN 'project' THEN 2
                WHEN 'team' THEN 3
                WHEN 'route' THEN 5
                WHEN 'model' THEN 6
                ELSE 99
            END
            "#,
        )
        .bind(project_id.map(|id| id.to_string()))
        .bind(team_id)
        .bind(route.map(|route| route.as_str().to_owned()))
        .bind(model)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .into_iter()
        .map(|row| {
            let kind: String = row
                .try_get("layer_kind")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let policy: Json<KeyPolicy> = row
                .try_get("policy")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let guardrail_policy: Json<GuardrailPolicy> = row
                .try_get("guardrail_policy")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            Ok(PolicyLayer {
                kind: parse_policy_layer_kind(&kind)?,
                scope_id: row.try_get("scope_id").ok().flatten(),
                policy: policy.0,
                guardrail_policy: guardrail_policy.0,
                policy_version: row.try_get("policy_version").unwrap_or(1),
            })
        })
        .collect::<GatewayResult<Vec<_>>>()?;

        if rows.is_empty() {
            rows.push(PolicyLayer {
                kind: PolicyLayerKind::Global,
                scope_id: None,
                policy: KeyPolicy {
                    policy_version: fallback_policy.policy_version,
                    ..KeyPolicy::default()
                },
                guardrail_policy: GuardrailPolicy::default(),
                policy_version: fallback_policy.policy_version,
            });
        }
        Ok(rows)
    }

    async fn stored_operator_token_by_prefix(
        &self,
        prefix: &str,
    ) -> GatewayResult<Option<StoredOperatorToken>> {
        sqlx::query(
            r#"
            SELECT id, token_prefix, token_hash, roles, scopes, disabled, revoked_at
            FROM operator_tokens
            WHERE token_prefix = $1
            "#,
        )
        .bind(prefix)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .map(|row| stored_operator_token_from_row(&row))
        .transpose()
        .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn stored_policy_for_key(&self, key_id: Uuid) -> GatewayResult<KeyPolicy> {
        let Some(row) = sqlx::query(
            r#"
            SELECT
                COALESCE(p.allowed_routes, ARRAY['/v1/chat/completions', '/v1/responses']::text[]) AS allowed_routes,
                COALESCE(p.allowed_models, ARRAY[]::text[]) AS allowed_models,
                COALESCE(p.allowed_providers, ARRAY['litellm']::text[]) AS allowed_providers,
                COALESCE(p.allowed_services, ARRAY[]::text[]) AS allowed_services,
                p.rpm_limit,
                p.tpm_limit,
                p.daily_budget_usd,
                p.monthly_budget_usd,
                COALESCE(p.allow_streaming, false) AS allow_streaming,
                COALESCE(p.allow_tools, false) AS allow_tools,
                COALESCE(p.deny, false) AS deny,
                p.max_requests_per_day,
                p.max_tokens_per_day,
                p.max_cost_per_request,
                p.max_input_tokens_per_request,
                p.max_output_tokens_per_request,
                COALESCE(p.allowed_hours_utc, ARRAY[]::integer[]) AS allowed_hours_utc,
                p.unused_key_auto_disable_after_days,
                p.max_request_body_bytes,
                p.max_response_body_bytes,
                p.max_stream_duration_seconds,
                p.max_sse_event_bytes,
                p.max_tool_call_count,
                p.max_tool_schema_bytes,
                COALESCE(p.policy_version, 1) AS policy_version
            FROM api_keys k
            LEFT JOIN key_policies p ON p.key_id = k.id
            WHERE k.id = $1
            "#,
        )
        .bind(key_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        else {
            return Ok(KeyPolicy::default());
        };

        let allowed_routes: Vec<String> = row
            .try_get("allowed_routes")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let allowed_models: Vec<String> = row
            .try_get("allowed_models")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let allowed_providers: Vec<String> = row
            .try_get("allowed_providers")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let allowed_services: Vec<String> = row
            .try_get("allowed_services")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(KeyPolicy {
            deny: row.try_get("deny").unwrap_or(false),
            allowed_routes: parse_routes(&allowed_routes)?,
            allowed_models,
            allowed_providers: parse_providers(&allowed_providers)?,
            allowed_services,
            rpm_limit: row.try_get("rpm_limit").ok().flatten(),
            tpm_limit: row.try_get("tpm_limit").ok().flatten(),
            daily_budget_usd: row.try_get("daily_budget_usd").ok().flatten(),
            monthly_budget_usd: row.try_get("monthly_budget_usd").ok().flatten(),
            allow_streaming: row.try_get("allow_streaming").unwrap_or(false),
            allow_tools: row.try_get("allow_tools").unwrap_or(false),
            max_requests_per_day: row.try_get("max_requests_per_day").ok().flatten(),
            max_tokens_per_day: row.try_get("max_tokens_per_day").ok().flatten(),
            max_cost_per_request: row.try_get("max_cost_per_request").ok().flatten(),
            max_input_tokens_per_request: row
                .try_get("max_input_tokens_per_request")
                .ok()
                .flatten(),
            max_output_tokens_per_request: row
                .try_get("max_output_tokens_per_request")
                .ok()
                .flatten(),
            allowed_hours_utc: row.try_get("allowed_hours_utc").unwrap_or_default(),
            unused_key_auto_disable_after_days: row
                .try_get("unused_key_auto_disable_after_days")
                .ok()
                .flatten(),
            max_request_body_bytes: row.try_get("max_request_body_bytes").ok().flatten(),
            max_response_body_bytes: row.try_get("max_response_body_bytes").ok().flatten(),
            max_stream_duration_seconds: row.try_get("max_stream_duration_seconds").ok().flatten(),
            max_sse_event_bytes: row.try_get("max_sse_event_bytes").ok().flatten(),
            max_tool_call_count: row.try_get("max_tool_call_count").ok().flatten(),
            max_tool_schema_bytes: row.try_get("max_tool_schema_bytes").ok().flatten(),
            policy_version: row.try_get("policy_version").unwrap_or(1),
        })
    }

    async fn apply_daily_cap_denials(
        &self,
        key_id: Uuid,
        policy: &mut KeyPolicy,
    ) -> GatewayResult<()> {
        if policy.max_requests_per_day.is_none() && policy.max_tokens_per_day.is_none() {
            return Ok(());
        }
        let (daily_requests, daily_tokens) = sqlx::query_as::<_, (i64, i64)>(
            r#"
            SELECT COUNT(*)::bigint, COALESCE(SUM(total_tokens), 0)::bigint
            FROM usage_events
            WHERE key_id = $1
              AND created_at >= date_trunc('day', now())
            "#,
        )
        .bind(key_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::ControlStateUnavailable)?;
        if policy
            .max_requests_per_day
            .is_some_and(|limit| daily_requests >= i64::from(limit))
            || policy
                .max_tokens_per_day
                .is_some_and(|limit| daily_tokens >= i64::from(limit))
        {
            policy.deny = true;
        }
        Ok(())
    }

    async fn upsert_studio_service(
        &self,
        request: StudioServiceImportRequest,
    ) -> GatewayResult<ServiceResponse> {
        request.validate()?;
        let route_pattern = request
            .route_pattern
            .clone()
            .or_else(|| default_route_pattern(&request.name))
            .unwrap_or_else(|| format!("/services/{}/*", request.name));
        let cost_mode = request
            .default_pricing
            .as_ref()
            .map(|pricing| pricing.cost_mode)
            .unwrap_or_default();
        let estimated_cost_usd = request
            .default_pricing
            .as_ref()
            .and_then(|pricing| pricing.estimated_cost_usd);
        let pricing_rules = request
            .default_pricing
            .as_ref()
            .map(|pricing| pricing.pricing_rules.clone())
            .unwrap_or_default();

        sqlx::query(
            r#"
            INSERT INTO service_registrations (
                name,
                project_id,
                studio_service_id,
                route_pattern,
                upstream_base_url,
                health_check_path,
                health_check_method,
                enabled,
                allowed_methods,
                cost_mode,
                estimated_cost_usd,
                pricing_rules,
                source,
                sync_status,
                last_synced_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, false, $8, $9, $10, $11, 'studio', 'incomplete', now())
            ON CONFLICT (studio_service_id) WHERE studio_service_id IS NOT NULL
            DO UPDATE SET
                name = EXCLUDED.name,
                studio_service_id = EXCLUDED.studio_service_id,
                health_check_path = COALESCE(service_registrations.health_check_path, EXCLUDED.health_check_path),
                health_check_method = CASE
                    WHEN service_registrations.health_check_path IS NULL
                        AND EXCLUDED.health_check_path IS NOT NULL
                    THEN EXCLUDED.health_check_method
                    ELSE service_registrations.health_check_method
                END,
                source = 'studio',
                pricing_rules = EXCLUDED.pricing_rules,
                sync_status = CASE
                    WHEN service_registrations.upstream_base_url IS NULL
                        OR service_registrations.credential_secret IS NULL
                    THEN 'incomplete'
                    ELSE 'synced'
                END,
                last_synced_at = now(),
                updated_at = now()
            "#,
        )
        .bind(&request.name)
        .bind(request.project_id)
        .bind(&request.studio_service_id)
        .bind(&route_pattern)
        .bind(&request.upstream_base_url)
        .bind(&request.health_check_path)
        .bind(&request.health_check_method)
        .bind(&request.allowed_methods)
        .bind(service_cost_mode_str(cost_mode))
        .bind(estimated_cost_usd)
        .bind(Json(pricing_rules))
        .execute(&self.pool)
        .await
        .map_err(|error| {
            if is_unique_violation(&error) {
                GatewayError::DuplicateService
            } else if is_foreign_key_violation(&error) {
                GatewayError::MissingProject
            } else {
                GatewayError::StoreUnavailable
            }
        })?;

        self.get_service(&request.name)
            .await?
            .ok_or(GatewayError::StoreUnavailable)
    }

    async fn upsert_studio_service_in_tx(
        tx: &mut Transaction<'_, Postgres>,
        request: StudioServiceImportRequest,
    ) -> GatewayResult<ServiceResponse> {
        request.validate()?;
        let route_pattern = request
            .route_pattern
            .clone()
            .or_else(|| default_route_pattern(&request.name))
            .unwrap_or_else(|| format!("/services/{}/*", request.name));
        let cost_mode = request
            .default_pricing
            .as_ref()
            .map(|pricing| pricing.cost_mode)
            .unwrap_or_default();
        let estimated_cost_usd = request
            .default_pricing
            .as_ref()
            .and_then(|pricing| pricing.estimated_cost_usd);
        let pricing_rules = request
            .default_pricing
            .as_ref()
            .map(|pricing| pricing.pricing_rules.clone())
            .unwrap_or_default();

        sqlx::query(
            r#"
            INSERT INTO service_registrations (
                name,
                project_id,
                studio_service_id,
                route_pattern,
                upstream_base_url,
                health_check_path,
                health_check_method,
                enabled,
                allowed_methods,
                cost_mode,
                estimated_cost_usd,
                pricing_rules,
                source,
                sync_status,
                last_synced_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, false, $8, $9, $10, $11, 'studio', 'incomplete', now())
            ON CONFLICT (studio_service_id) WHERE studio_service_id IS NOT NULL
            DO UPDATE SET
                name = EXCLUDED.name,
                studio_service_id = EXCLUDED.studio_service_id,
                health_check_path = COALESCE(service_registrations.health_check_path, EXCLUDED.health_check_path),
                health_check_method = CASE
                    WHEN service_registrations.health_check_path IS NULL
                        AND EXCLUDED.health_check_path IS NOT NULL
                    THEN EXCLUDED.health_check_method
                    ELSE service_registrations.health_check_method
                END,
                source = 'studio',
                pricing_rules = EXCLUDED.pricing_rules,
                sync_status = CASE
                    WHEN service_registrations.upstream_base_url IS NULL
                        OR service_registrations.credential_secret IS NULL
                    THEN 'incomplete'
                    ELSE 'synced'
                END,
                last_synced_at = now(),
                updated_at = now()
            "#,
        )
        .bind(&request.name)
        .bind(request.project_id)
        .bind(&request.studio_service_id)
        .bind(&route_pattern)
        .bind(&request.upstream_base_url)
        .bind(&request.health_check_path)
        .bind(&request.health_check_method)
        .bind(&request.allowed_methods)
        .bind(service_cost_mode_str(cost_mode))
        .bind(estimated_cost_usd)
        .bind(Json(pricing_rules))
        .execute(&mut **tx)
        .await
        .map_err(|error| {
            if is_unique_violation(&error) {
                GatewayError::DuplicateService
            } else if is_foreign_key_violation(&error) {
                GatewayError::MissingProject
            } else {
                GatewayError::StoreUnavailable
            }
        })?;

        let row = sqlx::query("SELECT * FROM service_registrations WHERE studio_service_id = $1")
            .bind(&request.studio_service_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        service_registration_from_row(&row)
            .map(|registration| registration.to_response())
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn replace_project_service_links(
        &self,
        project_id: Uuid,
        service_names: &[String],
    ) -> GatewayResult<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        sqlx::query("DELETE FROM project_service_links WHERE project_id = $1")
            .bind(project_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        for service_name in service_names {
            gateway_core::validate_service_name(service_name)?;
            sqlx::query(
                r#"
                INSERT INTO project_service_links (project_id, service_name)
                VALUES ($1, $2)
                ON CONFLICT DO NOTHING
                "#,
            )
            .bind(project_id)
            .bind(service_name)
            .execute(&mut *tx)
            .await
            .map_err(|error| {
                if is_foreign_key_violation(&error) {
                    GatewayError::MissingService
                } else {
                    GatewayError::StoreUnavailable
                }
            })?;
        }
        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn replace_key_service_links_in_tx(
        tx: &mut Transaction<'_, Postgres>,
        key_id: Uuid,
        service_names: &[String],
    ) -> GatewayResult<()> {
        sqlx::query("DELETE FROM key_service_links WHERE key_id = $1")
            .bind(key_id)
            .execute(&mut **tx)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        for service_name in service_names {
            gateway_core::validate_service_name(service_name)?;
            sqlx::query(
                r#"
                INSERT INTO key_service_links (key_id, service_name)
                VALUES ($1, $2)
                ON CONFLICT DO NOTHING
                "#,
            )
            .bind(key_id)
            .bind(service_name)
            .execute(&mut **tx)
            .await
            .map_err(|error| {
                if is_foreign_key_violation(&error) {
                    GatewayError::MissingService
                } else {
                    GatewayError::StoreUnavailable
                }
            })?;
        }
        Ok(())
    }

    pub async fn insert_usage_event(&self, event: &UsageEvent) -> GatewayResult<()> {
        self.insert_service_attributed_usage_event(event, None)
            .await
    }

    async fn insert_service_attributed_usage_event(
        &self,
        event: &UsageEvent,
        task_service: Option<&str>,
    ) -> GatewayResult<()> {
        let route = event.route.as_str();
        let provider = event.provider.as_str();
        let status = match event.status {
            UsageStatus::Success => "success",
            UsageStatus::Failure => "failure",
        };

        sqlx::query(
            r#"
            INSERT INTO usage_events (
                request_id,
                key_id,
                project_id,
                route,
                model,
                provider,
                status,
                status_code,
                latency_ms,
                input_tokens,
                output_tokens,
                total_tokens,
                estimated_cost,
                cost_source,
                cost_mode,
                pricing_rule_name,
                service_name,
                service_version,
                http_method,
                endpoint_path,
                endpoint_template,
                task_id,
                run_id,
                trace_id,
                fallback_count,
                created_at,
                diagnostics,
                pricing_rule_fingerprint,
                task_service_name,
                customer_id
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13::text::numeric, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28, $29, $30)
            "#,
        )
        .bind(&event.request_id)
        .bind(event.key_id)
        .bind(event.project_id)
        .bind(route)
        .bind(&event.model)
        .bind(provider)
        .bind(status)
        .bind(i32::from(event.status_code))
        .bind(event.latency_ms)
        .bind(event.input_tokens)
        .bind(event.output_tokens)
        .bind(event.total_tokens)
        // Preserve the accepted decimal representation: PostgreSQL's float8
        // -> numeric cast otherwise rounds to 15 significant digits.
        .bind(event.estimated_cost_usd.map(|cost| cost.to_string()))
        .bind(&event.cost_source)
        .bind(event.cost_mode.map(service_cost_mode_str))
        .bind(&event.pricing_rule_name)
        .bind(&event.service_name)
        .bind(&event.service_version)
        .bind(&event.http_method)
        .bind(&event.endpoint_path)
        .bind(&event.endpoint_template)
        .bind(&event.task_id)
        .bind(&event.run_id)
        .bind(&event.trace_id)
        .bind(event.fallback_count)
        .bind(event.created_at)
        .bind(sqlx::types::Json(&event.diagnostics))
        .bind(&event.pricing_rule_fingerprint)
        .bind(task_service)
        .bind(&event.customer_id)
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        Ok(())
    }
}

async fn reprice_service_usage_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    before: &ServiceRegistration,
    after: &ServiceRegistration,
) -> GatewayResult<gateway_core::services::HistoricalUsageRepricing> {
    let mut summary = gateway_core::services::HistoricalUsageRepricing::default();
    let mut cursor: Option<Uuid> = None;
    loop {
        let rows = sqlx::query(
            r#"SELECT id, estimated_cost::double precision AS cost, cost_mode,
                cost_source, pricing_rule_name, pricing_rule_fingerprint, http_method, endpoint_path, diagnostics
            FROM usage_events WHERE service_name = $1 AND ($2::uuid IS NULL OR id > $2)
            ORDER BY id LIMIT 1000 FOR UPDATE"#,
        )
        .bind(&after.name)
        .bind(cursor)
        .fetch_all(&mut **tx)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        if rows.is_empty() {
            break;
        }
        let mut changes = Vec::new();
        for row in &rows {
            let id: Uuid = row
                .try_get("id")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            cursor = Some(id);
            let source: Option<String> = row
                .try_get("cost_source")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let rule: Option<String> = row
                .try_get("pricing_rule_name")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let fingerprint: Option<String> = row
                .try_get("pricing_rule_fingerprint")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let mode: Option<String> = row
                .try_get("cost_mode")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let method: Option<String> = row
                .try_get("http_method")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let path: Option<String> = row
                .try_get("endpoint_path")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let cost: Option<f64> = row
                .try_get("cost")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let Json(diagnostics): Json<serde_json::Value> = row
                .try_get("diagnostics")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let resolved = matches!(mode.as_deref(), Some("fixed" | "none"))
                .then(|| {
                    gateway_core::services::reprice_recorded_service_cost(
                        before,
                        after,
                        source.as_deref(),
                        rule.as_deref(),
                        method.as_deref(),
                        path.as_deref(),
                        fingerprint.as_deref(),
                    )
                })
                .flatten()
                .filter(|_| {
                    diagnostics
                        .get("routing_mode")
                        .and_then(serde_json::Value::as_str)
                        != Some("litellm_passthrough")
                });
            let Some(resolved) = resolved else {
                summary.unchanged_requests += 1;
                continue;
            };
            let new_source = match resolved.cost_mode {
                ServiceCostMode::None => "none",
                _ if resolved.pricing_rule_name.is_some() => "service_pricing_rule_fixed",
                _ => "service_default_fixed",
            };
            if cost == resolved.estimated_cost_usd
                && mode.as_deref() == Some(service_cost_mode_str(resolved.cost_mode))
                && source.as_deref() == Some(new_source)
                && rule == resolved.pricing_rule_name
                && fingerprint == resolved.pricing_rule_fingerprint
            {
                summary.unchanged_requests += 1;
                continue;
            }
            let traffic_id = diagnostics
                .get("traffic_id")
                .and_then(serde_json::Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok());
            changes.push(serde_json::json!({
                "id": id, "cost": resolved.estimated_cost_usd,
                "mode": service_cost_mode_str(resolved.cost_mode),
                "source": new_source, "rule_name": resolved.pricing_rule_name,
                "fingerprint": resolved.pricing_rule_fingerprint,
                "traffic_id": traffic_id,
            }));
        }
        if !changes.is_empty() {
            sqlx::query(r#"
                WITH changes AS (
                    SELECT * FROM jsonb_to_recordset($1::jsonb) AS c(
                        id uuid, cost numeric, mode text, source text,
                        rule_name text, fingerprint text, traffic_id uuid)
                ), updated AS (
                    UPDATE usage_events u SET
                        budget_estimated_cost = COALESCE(u.budget_estimated_cost, u.estimated_cost, 0),
                        estimated_cost = c.cost, cost_mode = c.mode,
                        cost_source = c.source, pricing_rule_name = c.rule_name,
                        pricing_rule_fingerprint = c.fingerprint
                    FROM changes c WHERE u.id = c.id
                    RETURNING u.request_id, u.key_id, u.estimated_cost, u.cost_source,
                        u.pricing_rule_name, c.traffic_id
                )
                UPDATE request_traffic t SET record = jsonb_set(t.record, '{usage}',
                    (t.record->'usage') || jsonb_build_object(
                        'estimated_cost_usd', u.estimated_cost, 'cost_source', u.cost_source,
                        'pricing_rule_name', u.pricing_rule_name))
                FROM updated u WHERE t.id = u.traffic_id AND t.key_id = u.key_id
                    AND t.request_id = u.request_id AND t.service = $2
                    AND jsonb_typeof(t.record->'usage') = 'object'
            "#).bind(Json(&changes)).bind(&after.name).execute(&mut **tx).await
                .map_err(|_| GatewayError::StoreUnavailable)?;
            summary.updated_requests += changes.len() as u64;
        }
    }
    Ok(summary)
}

fn budget_counter_windows(
    now: chrono::DateTime<chrono::Utc>,
) -> GatewayResult<(chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>)> {
    let day_start = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map(|value| chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(value, chrono::Utc))
        .ok_or(GatewayError::StoreUnavailable)?;
    let month_start = chrono::NaiveDate::from_ymd_opt(now.year(), now.month(), 1)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|value| chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(value, chrono::Utc))
        .ok_or(GatewayError::StoreUnavailable)?;
    Ok((day_start, month_start))
}

#[async_trait]
impl UsageRecorder for PostgresStore {
    async fn insert_scoped_usage_event(
        &self,
        event: &UsageEvent,
        task_service: Option<&str>,
    ) -> GatewayResult<()> {
        self.insert_service_attributed_usage_event(event, task_service)
            .await
    }

    async fn task_usage_for_service(
        &self,
        service: &str,
        task_id: &str,
    ) -> GatewayResult<gateway_core::TaskUsage> {
        let usage = sqlx::query_scalar::<_, Json<gateway_core::TaskUsage>>(
            r#"
            WITH recent AS (
                SELECT id, request_id, trace_id, created_at, route, provider, model, http_method,
                    endpoint_path, status_code, run_id, input_tokens, output_tokens, total_tokens,
                    estimated_cost::double precision AS estimated_cost_usd
                FROM usage_events
                WHERE task_service_name = $1 AND task_id = $2
                ORDER BY created_at DESC, id DESC
                LIMIT 100
            )
            SELECT jsonb_build_object(
                'service', $1::text, 'task_id', $2::text,
                'request_count', COUNT(*), 'input_tokens', COALESCE(SUM(input_tokens), 0),
                'output_tokens', COALESCE(SUM(output_tokens), 0),
                'total_tokens', COALESCE(SUM(total_tokens), 0),
                'estimated_cost_usd', SUM(estimated_cost)::double precision,
                'observations', (SELECT COALESCE(
                    jsonb_agg(to_jsonb(recent) - 'id' ORDER BY created_at DESC, id DESC),
                    '[]'::jsonb
                ) FROM recent),
                'truncated', COUNT(*) > 100
            )
            FROM usage_events
            WHERE task_service_name = $1 AND task_id = $2
            "#,
        )
        .bind(service)
        .bind(task_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(usage.0)
    }

    async fn committed_budget_spend(
        &self,
        key_id: Uuid,
        now: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<gateway_core::BudgetState> {
        let (day_start, month_start) = budget_counter_windows(now)?;
        let row = sqlx::query(r#"
            SELECT COALESCE(SUM(COALESCE(budget_estimated_cost, estimated_cost)) FILTER (WHERE created_at >= $2), 0)::double precision AS daily,
                COALESCE(SUM(COALESCE(budget_estimated_cost, estimated_cost)), 0)::double precision AS monthly
            FROM usage_events WHERE key_id = $1 AND created_at >= $3
                AND COALESCE(budget_estimated_cost, estimated_cost) > 0
        "#).bind(key_id).bind(day_start).bind(month_start).fetch_one(&self.pool).await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(gateway_core::BudgetState {
            daily_spend_usd: row
                .try_get("daily")
                .map_err(|_| GatewayError::StoreUnavailable)?,
            monthly_spend_usd: row
                .try_get("monthly")
                .map_err(|_| GatewayError::StoreUnavailable)?,
        })
    }

    async fn insert_usage_event(&self, event: &UsageEvent) -> GatewayResult<()> {
        PostgresStore::insert_usage_event(self, event).await
    }
}

#[async_trait]
impl VirtualKeyLookup for PostgresStore {
    async fn find_by_prefix(&self, prefix: &str) -> GatewayResult<Option<StoredVirtualKey>> {
        sqlx::query(
            r#"
            UPDATE api_keys k
            SET disabled = true, updated_at = now()
            FROM key_policies p
            WHERE p.key_id = k.id
              AND k.key_prefix = $1
              AND k.disabled = false
              AND k.revoked_at IS NULL
              AND p.unused_key_auto_disable_after_days IS NOT NULL
              AND COALESCE(k.last_used_at, k.created_at)
                    <= now() - make_interval(days => p.unused_key_auto_disable_after_days)
            "#,
        )
        .bind(prefix)
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        sqlx::query_as::<
            _,
            (
                uuid::Uuid,
                Option<uuid::Uuid>,
                String,
                String,
                bool,
                Option<chrono::DateTime<chrono::Utc>>,
                Option<chrono::DateTime<chrono::Utc>>,
            ),
        >(
            r#"
            SELECT id, project_id, key_prefix, key_hash, disabled, revoked_at, expires_at
            FROM api_keys
            WHERE key_prefix = $1
            "#,
        )
        .bind(prefix)
        .fetch_optional(&self.pool)
        .await
        .map(|row| {
            row.map(
                |(id, project_id, key_prefix, key_hash, disabled, revoked_at, expires_at)| {
                    StoredVirtualKey {
                        id,
                        project_id,
                        key_prefix,
                        key_hash,
                        disabled,
                        revoked_at,
                        expires_at,
                    }
                },
            )
        })
        .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn mark_key_used(
        &self,
        key_id: Uuid,
        used_at: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<()> {
        sqlx::query(
            r#"
            UPDATE api_keys
            SET last_used_at = $2, updated_at = now()
            WHERE id = $1
              AND revoked_at IS NULL
            "#,
        )
        .bind(key_id)
        .bind(used_at)
        .execute(&self.pool)
        .await
        .map(|_| ())
        .map_err(|_| GatewayError::StoreUnavailable)
    }
}

#[async_trait]
impl gateway_core::PolicyLookup for PostgresStore {
    async fn policy_for_key(&self, key_id: Uuid) -> GatewayResult<KeyPolicy> {
        self.policy_for_context(key_id, None, None, None, None)
            .await
    }

    async fn effective_policy_for_context(
        &self,
        key_id: Uuid,
        project_id: Option<Uuid>,
        team_id: Option<String>,
        route: Option<Route>,
        model: Option<String>,
    ) -> GatewayResult<gateway_core::EffectivePolicy> {
        let loaded = self
            .load_policy_context(key_id, project_id, team_id.clone(), route, model.clone())
            .await?;
        let policy = if let Some((mut effective, resolved_project_id)) = loaded {
            if project_id == resolved_project_id {
                // Both decisions use the same freshly loaded layers. Preserve
                // the released trace's effective version on the key layer.
                if let Some(key_layer) = effective.applied_layers.last_mut() {
                    key_layer.policy_version = effective.policy.policy_version;
                }
                return Ok(effective);
            }
            effective.policy
        } else {
            KeyPolicy::default()
        };
        // A caller that omits the project retains the released distinction:
        // key policy inherits its stored project, guardrails use caller context.
        let mut guardrail_layers = self
            .policy_layers_for_context(
                project_id,
                team_id,
                route,
                model,
                &KeyPolicy::neutral_layer(policy.policy_version),
            )
            .await?;
        guardrail_layers.push(PolicyLayer {
            kind: PolicyLayerKind::Key,
            scope_id: Some(key_id.to_string()),
            policy: KeyPolicy::neutral_layer(policy.policy_version),
            guardrail_policy: self.guardrail_policy_for_key(key_id).await?,
            policy_version: policy.policy_version,
        });
        let effective_guardrails = resolve_effective_policy(guardrail_layers)?;
        Ok(gateway_core::EffectivePolicy {
            policy,
            guardrail_policy: effective_guardrails.guardrail_policy,
            applied_layers: effective_guardrails.applied_layers,
        })
    }

    async fn policy_for_context(
        &self,
        key_id: Uuid,
        context_project_id: Option<Uuid>,
        team_id: Option<String>,
        route: Option<Route>,
        model: Option<String>,
    ) -> GatewayResult<KeyPolicy> {
        Ok(self
            .load_policy_context(key_id, context_project_id, team_id, route, model)
            .await?
            .map(|(effective, _)| effective.policy)
            .unwrap_or_default())
    }
}

impl PostgresStore {
    async fn load_policy_context(
        &self,
        key_id: Uuid,
        context_project_id: Option<Uuid>,
        team_id: Option<String>,
        route: Option<Route>,
        model: Option<String>,
    ) -> GatewayResult<Option<(gateway_core::EffectivePolicy, Option<Uuid>)>> {
        let Some(row) = sqlx::query(
            r#"
            SELECT
                k.owner_type,
                k.project_id,
                COALESCE(p.allowed_routes, ARRAY['/v1/chat/completions', '/v1/responses']::text[]) AS allowed_routes,
                COALESCE(p.allowed_models, ARRAY[]::text[]) AS allowed_models,
                COALESCE(p.allowed_providers, ARRAY['litellm']::text[]) AS allowed_providers,
                COALESCE(p.allowed_services, ARRAY[]::text[]) AS allowed_services,
                COALESCE(
                    ARRAY(
                        SELECT service_name
                        FROM project_service_links
                        WHERE project_id = k.project_id
                        ORDER BY service_name
                    ),
                    ARRAY[]::text[]
                ) AS project_services,
                COALESCE(
                    ARRAY(
                        SELECT service_name
                        FROM key_service_links
                        WHERE key_id = k.id
                        ORDER BY service_name
                    ),
                    ARRAY[]::text[]
                ) AS key_services,
                p.rpm_limit,
                p.tpm_limit,
                p.daily_budget_usd,
                p.monthly_budget_usd,
                COALESCE(p.allow_streaming, false) AS allow_streaming,
                COALESCE(p.allow_tools, false) AS allow_tools,
                COALESCE(p.deny, false) AS deny,
                p.max_requests_per_day,
                p.max_tokens_per_day,
                p.max_cost_per_request,
                p.max_input_tokens_per_request,
                p.max_output_tokens_per_request,
                COALESCE(p.allowed_hours_utc, ARRAY[]::integer[]) AS allowed_hours_utc,
                p.unused_key_auto_disable_after_days,
                p.max_request_body_bytes,
                p.max_response_body_bytes,
                p.max_stream_duration_seconds,
                p.max_sse_event_bytes,
                p.max_tool_call_count,
                p.max_tool_schema_bytes,
                COALESCE(p.policy_version, 1) AS policy_version
            FROM api_keys k
            LEFT JOIN key_policies p ON p.key_id = k.id
            WHERE k.id = $1
            "#,
        )
        .bind(key_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        else {
            return Ok(None);
        };

        let owner_type: String = row
            .try_get("owner_type")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let stored_project_id: Option<Uuid> = row
            .try_get("project_id")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let project_id = context_project_id.or(stored_project_id);
        let allowed_routes: Vec<String> = row
            .try_get("allowed_routes")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let allowed_models: Vec<String> = row
            .try_get("allowed_models")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let allowed_providers: Vec<String> = row
            .try_get("allowed_providers")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let allowed_services: Vec<String> = row
            .try_get("allowed_services")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let project_services: Vec<String> = row.try_get("project_services").unwrap_or_default();
        let key_services: Vec<String> = row.try_get("key_services").unwrap_or_default();
        let rpm_limit: Option<i32> = row.try_get("rpm_limit").ok().flatten();
        let tpm_limit: Option<i32> = row.try_get("tpm_limit").ok().flatten();
        let daily_budget_usd: Option<f64> = row.try_get("daily_budget_usd").ok().flatten();
        let monthly_budget_usd: Option<f64> = row.try_get("monthly_budget_usd").ok().flatten();
        let allow_streaming: bool = row.try_get("allow_streaming").unwrap_or(false);
        let allow_tools: bool = row.try_get("allow_tools").unwrap_or(false);
        let deny: bool = row.try_get("deny").unwrap_or(false);
        let max_requests_per_day: Option<i32> = row.try_get("max_requests_per_day").ok().flatten();
        let max_tokens_per_day: Option<i32> = row.try_get("max_tokens_per_day").ok().flatten();
        let max_cost_per_request: Option<f64> = row.try_get("max_cost_per_request").ok().flatten();
        let max_input_tokens_per_request: Option<i32> =
            row.try_get("max_input_tokens_per_request").ok().flatten();
        let max_output_tokens_per_request: Option<i32> =
            row.try_get("max_output_tokens_per_request").ok().flatten();
        let allowed_hours_utc: Vec<i32> = row.try_get("allowed_hours_utc").unwrap_or_default();
        let unused_key_auto_disable_after_days: Option<i32> = row
            .try_get("unused_key_auto_disable_after_days")
            .ok()
            .flatten();
        let max_request_body_bytes: Option<i64> =
            row.try_get("max_request_body_bytes").ok().flatten();
        let max_response_body_bytes: Option<i64> =
            row.try_get("max_response_body_bytes").ok().flatten();
        let max_stream_duration_seconds: Option<i32> =
            row.try_get("max_stream_duration_seconds").ok().flatten();
        let max_sse_event_bytes: Option<i64> = row.try_get("max_sse_event_bytes").ok().flatten();
        let max_tool_call_count: Option<i32> = row.try_get("max_tool_call_count").ok().flatten();
        let max_tool_schema_bytes: Option<i64> =
            row.try_get("max_tool_schema_bytes").ok().flatten();
        let policy_version: i64 = row.try_get("policy_version").unwrap_or(1);

        let derived_services = match owner_type.as_str() {
            "project" if !project_services.is_empty() => project_services,
            "individual" if !key_services.is_empty() => key_services,
            _ => allowed_services,
        };
        let mut derived_routes = allowed_routes;
        if !derived_services.is_empty() {
            let service_route_patterns = sqlx::query_scalar::<_, String>(
                r#"
                SELECT route_pattern
                FROM service_registrations
                WHERE name = ANY($1)
                "#,
            )
            .bind(&derived_services)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
            for route_pattern in service_route_patterns {
                let policy_route = service_route_policy_route(&route_pattern);
                if !derived_routes.iter().any(|route| route == policy_route) {
                    derived_routes.push(policy_route.to_owned());
                }
            }
        }

        let key_policy = KeyPolicy {
            deny,
            allowed_routes: parse_routes(&derived_routes)?,
            allowed_models,
            allowed_providers: parse_providers(&allowed_providers)?,
            allowed_services: derived_services,
            rpm_limit,
            tpm_limit,
            daily_budget_usd,
            monthly_budget_usd,
            allow_streaming,
            allow_tools,
            max_requests_per_day,
            max_tokens_per_day,
            max_cost_per_request,
            max_input_tokens_per_request,
            max_output_tokens_per_request,
            allowed_hours_utc,
            unused_key_auto_disable_after_days,
            max_request_body_bytes,
            max_response_body_bytes,
            max_stream_duration_seconds,
            max_sse_event_bytes,
            max_tool_call_count,
            max_tool_schema_bytes,
            policy_version,
        };
        let mut layers = self
            .policy_layers_for_context(project_id, team_id, route, model, &key_policy)
            .await?;
        layers.push(PolicyLayer {
            kind: PolicyLayerKind::Key,
            scope_id: Some(key_id.to_string()),
            policy: key_policy,
            guardrail_policy: self.guardrail_policy_for_key(key_id).await?,
            policy_version,
        });
        let mut effective = resolve_effective_policy(layers)?;
        self.apply_daily_cap_denials(key_id, &mut effective.policy)
            .await?;
        Ok(Some((effective, project_id)))
    }
}

#[async_trait]
impl GuardrailStore for PostgresStore {
    async fn list_guardrail_definitions(&self) -> GatewayResult<Vec<GuardrailDefinition>> {
        let rows = sqlx::query(
            r#"
            SELECT name, description, modes, default_on, failure_policy, config_schema, config, enabled
            FROM guardrail_definitions
            WHERE enabled = true
            ORDER BY name ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        rows.iter().map(guardrail_definition_from_row).collect()
    }

    async fn guardrail_policy_for_key(&self, key_id: Uuid) -> GatewayResult<GuardrailPolicy> {
        let row = sqlx::query(
            r#"
            SELECT mandatory_guardrails, optional_guardrails, forbidden_guardrails, guardrail_config_overrides
            FROM key_guardrail_policies
            WHERE key_id = $1
            "#,
        )
        .bind(key_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        row.as_ref()
            .map(guardrail_policy_from_row)
            .transpose()
            .map(|policy| policy.unwrap_or_default())
    }

    async fn upsert_guardrail_policy_for_key(
        &self,
        key_id: Uuid,
        policy: &GuardrailPolicy,
    ) -> GatewayResult<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Self::upsert_guardrail_policy_in_tx(&mut tx, key_id, policy).await?;
        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn insert_guardrail_execution_event(
        &self,
        event: &GuardrailExecutionEvent,
    ) -> GatewayResult<()> {
        sqlx::query(
            r#"
            INSERT INTO guardrail_execution_events (
                request_id,
                key_id,
                project_id,
                route,
                model,
                provider,
                guardrail_name,
                mode,
                action,
                failure_policy,
                latency_ms,
                reason,
                metadata,
                created_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
            "#,
        )
        .bind(&event.request_id)
        .bind(event.key_id)
        .bind(event.project_id)
        .bind(event.route.map(Route::as_str))
        .bind(&event.model)
        .bind(event.provider.map(Provider::as_str))
        .bind(&event.guardrail_name)
        .bind(event.mode.as_str())
        .bind(event.action.as_str())
        .bind(event.failure_policy.as_str())
        .bind(event.latency_ms)
        .bind(&event.reason)
        .bind(Json(&event.metadata))
        .bind(event.created_at)
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(())
    }
}

#[async_trait]
impl GuardrailObservabilityStore for PostgresStore {
    async fn list_admin_guardrail_definitions(
        &self,
    ) -> GatewayResult<Vec<AdminGuardrailDefinitionResponse>> {
        let rows = sqlx::query(
            r#"
            SELECT name, description, modes, default_on, failure_policy, config_schema, config, enabled
            FROM guardrail_definitions
            ORDER BY name ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        rows.iter()
            .map(admin_guardrail_definition_from_row)
            .collect()
    }

    async fn guardrail_execution_events(
        &self,
        query: GuardrailEventQuery,
    ) -> GatewayResult<Vec<GuardrailExecutionEvent>> {
        let mut builder = QueryBuilder::<Postgres>::new(
            r#"
            SELECT request_id, key_id, project_id, route, model, provider, guardrail_name,
                   mode, action, failure_policy, latency_ms, reason, metadata, created_at
            FROM guardrail_execution_events
            "#,
        );
        append_guardrail_event_filters(&mut builder, &query);
        builder.push(" ORDER BY created_at DESC");
        builder.push(" LIMIT ");
        builder.push_bind(query.limit.unwrap_or(100).clamp(1, 500));
        builder.push(" OFFSET ");
        builder.push_bind(query.offset.unwrap_or(0).max(0));

        builder
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?
            .iter()
            .map(guardrail_execution_event_from_row)
            .collect()
    }

    async fn guardrail_execution_summary(
        &self,
        query: GuardrailEventQuery,
    ) -> GatewayResult<Vec<GuardrailExecutionSummary>> {
        let mut builder = QueryBuilder::<Postgres>::new(
            r#"
            SELECT guardrail_name, mode, action, failure_policy,
                   COUNT(*)::bigint AS count,
                   COALESCE(SUM(latency_ms), 0)::bigint AS total_latency_ms
            FROM guardrail_execution_events
            "#,
        );
        append_guardrail_event_filters(&mut builder, &query);
        builder.push(
            " GROUP BY guardrail_name, mode, action, failure_policy ORDER BY guardrail_name, mode, action",
        );

        builder
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?
            .iter()
            .map(guardrail_summary_from_row)
            .collect()
    }

    async fn create_http_guardrail(
        &self,
        request: GuardrailAdminCreateRequest,
    ) -> GatewayResult<AdminGuardrailDefinitionResponse> {
        ensure_json_object(&request.runtime_config)?;
        let modes = if request.modes.is_empty() {
            vec![GuardrailMode::PreCall, GuardrailMode::PostCall]
        } else {
            request.modes
        };
        let row = sqlx::query(
            r#"
            INSERT INTO guardrail_definitions (
                name, description, modes, default_on, failure_policy, config_schema, config, enabled
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            RETURNING name, description, modes, default_on, failure_policy, config_schema, config, enabled
            "#,
        )
        .bind(request.name.trim())
        .bind(request.description.trim())
        .bind(mode_strings(&modes))
        .bind(request.default_on)
        .bind(request.failure_policy.as_str())
        .bind(Json(&request.config_schema))
        .bind(Json(&serde_json::json!({
            "guardrail_name": request.name.trim(),
            "provider_kind": "http",
            "endpoint_url": request.endpoint_url.trim(),
            "timeout_ms": request.timeout_ms.unwrap_or(1500).clamp(100, 10_000),
            "bearer_token_secret": request.bearer_token,
            "provider_config": request.runtime_config
        })))
        .bind(request.enabled)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| {
            if is_unique_violation(&error) {
                GatewayError::InvalidGuardrailRequest
            } else {
                GatewayError::StoreUnavailable
            }
        })?;
        admin_guardrail_definition_from_row(&row)
    }

    async fn patch_admin_guardrail(
        &self,
        name: String,
        request: GuardrailAdminPatchRequest,
    ) -> GatewayResult<AdminGuardrailDefinitionResponse> {
        let current = sqlx::query(
            r#"
            SELECT name, description, modes, default_on, failure_policy, config_schema, config, enabled
            FROM guardrail_definitions
            WHERE name = $1
            "#,
        )
        .bind(&name)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .ok_or(GatewayError::InvalidGuardrailRequest)?;
        let mut definition = guardrail_definition_from_row(&current)?;
        let is_http = definition
            .config
            .get("provider_kind")
            .and_then(serde_json::Value::as_str)
            == Some("http");
        if let Some(runtime_config) = request.runtime_config.as_ref() {
            ensure_json_object(runtime_config)?;
        }
        if !is_http
            && (request.description.is_some()
                || request.endpoint_url.is_some()
                || request.timeout_ms.is_some()
                || request.bearer_token.is_some())
        {
            return Err(GatewayError::InvalidGuardrailRequest);
        }
        let mut config = definition.config.as_object().cloned().unwrap_or_default();
        if let Some(value) = request.description {
            definition.description = value;
        }
        if let Some(value) = request.modes {
            definition.modes = value;
        }
        if let Some(value) = request.default_on {
            definition.default_on = value;
        }
        if let Some(value) = request.failure_policy {
            definition.failure_policy = value;
        }
        if let Some(value) = request.config_schema {
            definition.config_schema = value;
        }
        if let Some(value) = request.runtime_config {
            if is_http {
                config.insert("provider_config".to_owned(), value);
            } else {
                definition.config = value;
            }
        }
        if let Some(value) = request.enabled {
            definition.enabled = value;
        }
        if is_http {
            if let Some(value) = request.endpoint_url {
                config.insert("endpoint_url".to_owned(), serde_json::Value::String(value));
            }
        }
        if is_http {
            if let Some(value) = request.timeout_ms {
                config.insert(
                    "timeout_ms".to_owned(),
                    serde_json::Value::Number(serde_json::Number::from(value.clamp(100, 10_000))),
                );
            }
        }
        if is_http {
            if let Some(value) = request.bearer_token {
                config.insert(
                    "bearer_token_secret".to_owned(),
                    value
                        .map(serde_json::Value::String)
                        .unwrap_or(serde_json::Value::Null),
                );
            }
        }
        if is_http {
            definition.config = serde_json::Value::Object(config);
        }

        let row = sqlx::query(
            r#"
            UPDATE guardrail_definitions
            SET description = $2,
                modes = $3,
                default_on = $4,
                failure_policy = $5,
                config_schema = $6,
                config = $7,
                enabled = $8,
                updated_at = now()
            WHERE name = $1
            RETURNING name, description, modes, default_on, failure_policy, config_schema, config, enabled
            "#,
        )
        .bind(&name)
        .bind(&definition.description)
        .bind(mode_strings(&definition.modes))
        .bind(definition.default_on)
        .bind(definition.failure_policy.as_str())
        .bind(Json(&definition.config_schema))
        .bind(Json(&definition.config))
        .bind(definition.enabled)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        admin_guardrail_definition_from_row(&row)
    }

    async fn delete_admin_guardrail(&self, name: String) -> GatewayResult<()> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let current = sqlx::query(
            r#"
            SELECT config
            FROM guardrail_definitions
            WHERE name = $1
            FOR UPDATE
            "#,
        )
        .bind(&name)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .ok_or(GatewayError::InvalidGuardrailRequest)?;
        let config: serde_json::Value = current
            .try_get("config")
            .map_err(|_| GatewayError::StoreUnavailable)?;
        if config
            .get("provider_kind")
            .and_then(serde_json::Value::as_str)
            != Some("http")
        {
            return Err(GatewayError::InvalidGuardrailRequest);
        }

        sqlx::query("DELETE FROM guardrail_definitions WHERE name = $1")
            .bind(&name)
            .execute(&mut *transaction)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;

        sqlx::query(
            r#"
            UPDATE key_guardrail_policies
            SET mandatory_guardrails = array_remove(mandatory_guardrails, $1),
                optional_guardrails = array_remove(optional_guardrails, $1),
                forbidden_guardrails = array_remove(forbidden_guardrails, $1),
                guardrail_config_overrides = guardrail_config_overrides - $1,
                updated_at = now()
            WHERE $1 = ANY(mandatory_guardrails)
               OR $1 = ANY(optional_guardrails)
               OR $1 = ANY(forbidden_guardrails)
               OR guardrail_config_overrides ? $1
            "#,
        )
        .bind(&name)
        .execute(&mut *transaction)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        transaction
            .commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(())
    }
}

#[async_trait]
impl AdminProjectStore for PostgresStore {
    async fn create_project(
        &self,
        request: ProjectCreateRequest,
    ) -> GatewayResult<ProjectResponse> {
        request.validate()?;
        let row = sqlx::query(
            r#"
            INSERT INTO projects (name)
            VALUES ($1)
            RETURNING id, name, created_at, updated_at, ARRAY[]::text[] AS service_names
            "#,
        )
        .bind(request.name.trim())
        .fetch_one(&self.pool)
        .await
        .map_err(|error| {
            if is_unique_violation(&error) {
                GatewayError::DuplicateProject
            } else {
                GatewayError::StoreUnavailable
            }
        })?;
        project_response_from_row(row)
    }

    async fn list_projects(&self) -> GatewayResult<Vec<ProjectResponse>> {
        sqlx::query(
            r#"
            SELECT
                p.id,
                p.name,
                p.created_at,
                p.updated_at,
                COALESCE(
                    ARRAY(
                        SELECT service_name
                        FROM project_service_links
                        WHERE project_id = p.id
                        ORDER BY service_name
                    ),
                    ARRAY[]::text[]
                ) AS service_names
            FROM projects p
            ORDER BY p.name ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(project_response_from_row)
                .collect::<GatewayResult<Vec<_>>>()
        })
        .map_err(|_| GatewayError::StoreUnavailable)
        .and_then(|value| value)
    }

    async fn get_project(&self, project_id: Uuid) -> GatewayResult<Option<ProjectResponse>> {
        sqlx::query(
            r#"
            SELECT
                p.id,
                p.name,
                p.created_at,
                p.updated_at,
                COALESCE(
                    ARRAY(
                        SELECT service_name
                        FROM project_service_links
                        WHERE project_id = p.id
                        ORDER BY service_name
                    ),
                    ARRAY[]::text[]
                ) AS service_names
            FROM projects p
            WHERE p.id = $1
            "#,
        )
        .bind(project_id)
        .fetch_optional(&self.pool)
        .await
        .map(|row| row.map(project_response_from_row).transpose())
        .map_err(|_| GatewayError::StoreUnavailable)
        .and_then(|value| value)
    }

    async fn patch_project(
        &self,
        project_id: Uuid,
        patch: ProjectPatchRequest,
    ) -> GatewayResult<Option<ProjectResponse>> {
        patch.validate()?;
        if let Some(name) = patch.name {
            let rows = sqlx::query(
                r#"
                UPDATE projects
                SET name = $2, updated_at = now()
                WHERE id = $1
                "#,
            )
            .bind(project_id)
            .bind(name.trim())
            .execute(&self.pool)
            .await
            .map_err(|error| {
                if is_unique_violation(&error) {
                    GatewayError::DuplicateProject
                } else {
                    GatewayError::StoreUnavailable
                }
            })?
            .rows_affected();
            if rows == 0 {
                return Ok(None);
            }
        } else if self.get_project(project_id).await?.is_none() {
            return Ok(None);
        }
        if let Some(service_names) = patch.service_names {
            self.replace_project_service_links(project_id, &service_names)
                .await?;
        }
        self.get_project(project_id).await
    }

    async fn delete_project(&self, project_id: Uuid) -> GatewayResult<bool> {
        sqlx::query("DELETE FROM projects WHERE id = $1")
            .bind(project_id)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected() > 0)
            .map_err(|error| {
                if is_foreign_key_violation(&error) {
                    GatewayError::ProjectInUse
                } else {
                    GatewayError::StoreUnavailable
                }
            })
    }
}

#[async_trait]
impl AdminKeyStore for PostgresStore {
    async fn create_admin_key(
        &self,
        request: AdminKeyCreate,
        material: &VirtualKeyMaterial,
    ) -> GatewayResult<AdminKeyResponse> {
        let key_id = Uuid::new_v4();
        let name = normalize_key_name(request.name)?;
        validate_key_owner(request.owner_type, request.project_id)?;
        let base_policy = request
            .preset
            .map(|preset| preset.apply(KeyPolicy::default()))
            .unwrap_or_default();
        let policy = apply_policy_patch(base_policy, request.policy)?;
        self.validate_guardrail_policy_catalog(&request.guardrail_policy)
            .await?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;

        sqlx::query(
            r#"
            INSERT INTO api_keys (id, owner_type, project_id, key_prefix, key_hash, expires_at, rotation_due_at, name)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
        )
        .bind(key_id)
        .bind(key_owner_type_str(request.owner_type))
        .bind(request.project_id)
        .bind(&material.key_prefix)
        .bind(&material.key_hash)
        .bind(request.expires_at)
        .bind(request.rotation_due_at)
        .bind(name)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            if is_foreign_key_violation(&error) {
                GatewayError::MissingProject
            } else {
                GatewayError::StoreUnavailable
            }
        })?;

        Self::upsert_policy_in_tx(&mut tx, key_id, &policy).await?;
        Self::upsert_guardrail_policy_in_tx(&mut tx, key_id, &request.guardrail_policy).await?;
        Self::replace_key_service_links_in_tx(&mut tx, key_id, &request.service_names).await?;
        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        self.response_for_key(key_id)
            .await?
            .ok_or(GatewayError::StoreUnavailable)
    }

    async fn list_admin_keys(&self) -> GatewayResult<Vec<AdminKeyResponse>> {
        let rows = sqlx::query(
            r#"
            SELECT
                k.id,
                k.owner_type,
                k.project_id,
                k.key_prefix,
                k.name,
                k.disabled,
                k.revoked_at,
                k.expires_at,
                k.rotation_due_at,
                k.last_used_at,
                k.created_at,
                k.updated_at,
                COALESCE(
                    ARRAY(
                        SELECT service_name
                        FROM key_service_links
                        WHERE key_id = k.id
                        ORDER BY service_name
                    ),
                    ARRAY[]::text[]
                ) AS service_names,
                p.allowed_routes,
                p.allowed_models,
                p.allowed_providers,
                p.allowed_services,
                p.deny,
                p.rpm_limit,
                p.tpm_limit,
                p.daily_budget_usd,
                p.monthly_budget_usd,
                p.allow_streaming,
                p.allow_tools,
                p.max_requests_per_day,
                p.max_tokens_per_day,
                p.max_cost_per_request,
                p.max_input_tokens_per_request,
                p.max_output_tokens_per_request,
                p.allowed_hours_utc,
                p.unused_key_auto_disable_after_days,
                p.max_request_body_bytes,
                p.max_response_body_bytes,
                p.max_stream_duration_seconds,
                p.max_sse_event_bytes,
                p.max_tool_call_count,
                p.max_tool_schema_bytes,
                p.policy_version,
                COALESCE(gp.mandatory_guardrails, ARRAY[]::text[]) AS mandatory_guardrails,
                COALESCE(gp.optional_guardrails, ARRAY[]::text[]) AS optional_guardrails,
                COALESCE(gp.forbidden_guardrails, ARRAY[]::text[]) AS forbidden_guardrails,
                COALESCE(gp.guardrail_config_overrides, '{}'::jsonb) AS guardrail_config_overrides
            FROM api_keys k
            LEFT JOIN key_policies p ON p.key_id = k.id
            LEFT JOIN key_guardrail_policies gp ON gp.key_id = k.id
            ORDER BY k.created_at DESC, k.id DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        rows.iter()
            .map(admin_key_response_from_row)
            .collect::<GatewayResult<Vec<_>>>()
    }

    async fn get_admin_key(&self, key_id: Uuid) -> GatewayResult<Option<AdminKeyResponse>> {
        self.response_for_key(key_id).await
    }

    async fn patch_admin_key(
        &self,
        key_id: Uuid,
        patch: AdminKeyPatch,
    ) -> GatewayResult<Option<AdminKeyResponse>> {
        let update_name = patch.name.is_some();
        let name = normalize_key_name(patch.name.flatten())?;
        let update_expires_at = patch.expires_at.is_some();
        let expires_at = patch.expires_at.flatten();
        let update_rotation_due_at = patch.rotation_due_at.is_some();
        let rotation_due_at = patch.rotation_due_at.flatten();
        let owner_type = patch.owner_type;
        let project_id = patch.project_id.flatten();
        let update_project_id = patch.project_id.is_some();
        if owner_type.is_some() || update_project_id {
            let Some(current) = self.response_for_key(key_id).await? else {
                return Ok(None);
            };
            validate_key_owner(
                owner_type.unwrap_or(current.owner_type),
                if update_project_id {
                    project_id
                } else {
                    current.project_id
                },
            )?;
        }

        let policy = if let Some(policy_patch) = patch.policy {
            let current = self.stored_policy_for_key(key_id).await?;
            Some(apply_policy_patch(current, policy_patch)?)
        } else {
            None
        };
        let guardrail_policy = if let Some(guardrail_patch) = patch.guardrail_policy {
            let current = self.guardrail_policy_for_key(key_id).await?;
            let policy = guardrail_patch.apply(current)?;
            self.validate_guardrail_policy_catalog(&policy).await?;
            Some(policy)
        } else {
            None
        };

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;

        let rows = sqlx::query(
            r#"
            UPDATE api_keys
            SET
                owner_type = COALESCE($5, owner_type),
                project_id = CASE WHEN $6 THEN $7 ELSE project_id END,
                expires_at = CASE WHEN $2 THEN $3 ELSE expires_at END,
                disabled = COALESCE($4, disabled),
                rotation_due_at = CASE WHEN $8 THEN $9 ELSE rotation_due_at END,
                name = CASE WHEN $10 THEN $11 ELSE name END,
                updated_at = now()
            WHERE id = $1
              AND revoked_at IS NULL
            "#,
        )
        .bind(key_id)
        .bind(update_expires_at)
        .bind(expires_at)
        .bind(patch.disabled)
        .bind(owner_type.map(key_owner_type_str))
        .bind(update_project_id)
        .bind(project_id)
        .bind(update_rotation_due_at)
        .bind(rotation_due_at)
        .bind(update_name)
        .bind(name)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            if error.as_database_error().and_then(|e| e.constraint())
                == Some("authentication_profile_key_project")
            {
                GatewayError::KeyProfileProjectConflict
            } else if is_foreign_key_violation(&error) {
                GatewayError::MissingProject
            } else {
                GatewayError::StoreUnavailable
            }
        })?
        .rows_affected();

        if rows == 0 {
            tx.rollback()
                .await
                .map_err(|_| GatewayError::StoreUnavailable)?;
            return self.response_for_key(key_id).await;
        }

        if let Some(policy) = policy {
            Self::upsert_policy_in_tx(&mut tx, key_id, &policy).await?;
        }
        if let Some(policy) = guardrail_policy {
            Self::upsert_guardrail_policy_in_tx(&mut tx, key_id, &policy).await?;
        }
        if let Some(service_names) = patch.service_names {
            Self::replace_key_service_links_in_tx(&mut tx, key_id, &service_names).await?;
        }

        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        self.response_for_key(key_id).await
    }

    async fn revoke_admin_key(&self, key_id: Uuid) -> GatewayResult<Option<AdminKeyResponse>> {
        let rows = sqlx::query(
            r#"
            UPDATE api_keys
            SET disabled = true, revoked_at = now(), updated_at = now()
            WHERE id = $1
              AND revoked_at IS NULL
            "#,
        )
        .bind(key_id)
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .rows_affected();

        if rows == 0 {
            return self.response_for_key(key_id).await;
        }
        self.response_for_key(key_id).await
    }

    async fn disable_admin_key(&self, key_id: Uuid) -> GatewayResult<Option<AdminKeyResponse>> {
        let rows = sqlx::query(
            r#"
            UPDATE api_keys
            SET disabled = true, updated_at = now()
            WHERE id = $1
              AND revoked_at IS NULL
            "#,
        )
        .bind(key_id)
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .rows_affected();

        if rows == 0 {
            return self.response_for_key(key_id).await;
        }
        self.response_for_key(key_id).await
    }

    async fn enable_admin_key(&self, key_id: Uuid) -> GatewayResult<Option<AdminKeyResponse>> {
        let rows = sqlx::query(
            r#"
            UPDATE api_keys
            SET disabled = false, updated_at = now()
            WHERE id = $1
              AND revoked_at IS NULL
            "#,
        )
        .bind(key_id)
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .rows_affected();

        if rows == 0 {
            return self.response_for_key(key_id).await;
        }
        self.response_for_key(key_id).await
    }

    async fn key_usage_summary(&self, key_id: Uuid) -> GatewayResult<Option<AdminKeyUsageSummary>> {
        let key_exists = sqlx::query_scalar::<_, bool>(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM api_keys
                WHERE id = $1
            )
            "#,
        )
        .bind(key_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        if !key_exists {
            return Ok(None);
        }

        sqlx::query_as::<_, (i64, i64, i64, Option<i64>, i64, i64, i64, Option<f64>)>(
            r#"
            SELECT
                COUNT(*)::bigint,
                COUNT(*) FILTER (WHERE status = 'success')::bigint,
                COUNT(*) FILTER (WHERE status = 'failure')::bigint,
                COALESCE(SUM(latency_ms), 0)::bigint,
                COALESCE(SUM(input_tokens), 0)::bigint,
                COALESCE(SUM(output_tokens), 0)::bigint,
                COALESCE(SUM(total_tokens), 0)::bigint,
                COALESCE(SUM(estimated_cost), 0)::double precision
            FROM usage_events
            WHERE key_id = $1
            "#,
        )
        .bind(key_id)
        .fetch_one(&self.pool)
        .await
        .map(
            |(
                request_count,
                success_count,
                failure_count,
                total_latency_ms,
                input_tokens,
                output_tokens,
                total_tokens,
                estimated_cost_usd,
            )| {
                Some(AdminKeyUsageSummary {
                    key_id,
                    request_count,
                    success_count,
                    failure_count,
                    total_latency_ms: total_latency_ms.unwrap_or(0),
                    input_tokens,
                    output_tokens,
                    total_tokens,
                    estimated_cost_usd,
                })
            },
        )
        .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn project_usage_summary(&self, project_id: Uuid) -> GatewayResult<ProjectUsageSummary> {
        sqlx::query_as::<_, (i64, i64, i64, Option<i64>, i64, i64, i64, Option<f64>)>(
            r#"
            SELECT
                COUNT(*)::bigint,
                COUNT(*) FILTER (WHERE status = 'success')::bigint,
                COUNT(*) FILTER (WHERE status = 'failure')::bigint,
                COALESCE(SUM(latency_ms), 0)::bigint,
                COALESCE(SUM(input_tokens), 0)::bigint,
                COALESCE(SUM(output_tokens), 0)::bigint,
                COALESCE(SUM(total_tokens), 0)::bigint,
                COALESCE(SUM(estimated_cost), 0)::double precision
            FROM usage_events
            WHERE project_id = $1
            "#,
        )
        .bind(project_id)
        .fetch_one(&self.pool)
        .await
        .map(
            |(
                request_count,
                success_count,
                failure_count,
                total_latency_ms,
                input_tokens,
                output_tokens,
                total_tokens,
                estimated_cost_usd,
            )| {
                ProjectUsageSummary {
                    project_id,
                    request_count,
                    success_count,
                    failure_count,
                    total_latency_ms: total_latency_ms.unwrap_or(0),
                    input_tokens,
                    output_tokens,
                    total_tokens,
                    estimated_cost_usd,
                }
            },
        )
        .map_err(|_| GatewayError::StoreUnavailable)
    }
}

#[async_trait]
impl AdminPolicyLayerStore for PostgresStore {
    async fn list_policy_layers(&self) -> GatewayResult<Vec<AdminPolicyLayerResponse>> {
        let rows = sqlx::query(
            r#"
            SELECT id, layer_kind, scope_id, policy, guardrail_policy, policy_version, created_at, updated_at
            FROM policy_layers
            ORDER BY CASE layer_kind
                WHEN 'global' THEN 1
                WHEN 'project' THEN 2
                WHEN 'team' THEN 3
                WHEN 'key' THEN 4
                WHEN 'route' THEN 5
                WHEN 'model' THEN 6
                ELSE 99
            END, scope_id NULLS FIRST
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        rows.iter()
            .map(policy_layer_response_from_row)
            .collect::<GatewayResult<Vec<_>>>()
    }

    async fn upsert_policy_layer(
        &self,
        request: AdminPolicyLayerUpsert,
    ) -> GatewayResult<AdminPolicyLayerResponse> {
        let scope_id = normalize_policy_layer_scope(request.kind, request.scope_id)?;
        let layer_kind = request.kind.as_str();
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let existing = sqlx::query(
            r#"
            SELECT id, policy, guardrail_policy, policy_version
            FROM policy_layers
            WHERE layer_kind = $1
              AND scope_id IS NOT DISTINCT FROM $2
            FOR UPDATE
            "#,
        )
        .bind(layer_kind)
        .bind(&scope_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        let (layer_id, base_policy, base_guardrail_policy, next_version) =
            if let Some(row) = existing {
                let policy: Json<KeyPolicy> = row
                    .try_get("policy")
                    .map_err(|_| GatewayError::StoreUnavailable)?;
                let guardrail_policy: Json<GuardrailPolicy> = row
                    .try_get("guardrail_policy")
                    .map_err(|_| GatewayError::StoreUnavailable)?;
                let version = row.try_get::<i64, _>("policy_version").unwrap_or(1) + 1;
                (
                    row.try_get("id")
                        .map_err(|_| GatewayError::StoreUnavailable)?,
                    policy.0,
                    guardrail_policy.0,
                    version,
                )
            } else {
                (
                    Uuid::new_v4(),
                    KeyPolicy::neutral_layer(1),
                    GuardrailPolicy::default(),
                    1,
                )
            };

        let mut policy = apply_policy_patch(base_policy, request.policy)?;
        policy.policy_version = next_version;
        let guardrail_policy = request.guardrail_policy.apply(base_guardrail_policy)?;
        self.validate_guardrail_policy_catalog(&guardrail_policy)
            .await?;

        sqlx::query(
            r#"
            INSERT INTO policy_layers (
                id, layer_kind, scope_id, policy, guardrail_policy, policy_version
            )
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (id) DO UPDATE SET
                policy = EXCLUDED.policy,
                guardrail_policy = EXCLUDED.guardrail_policy,
                policy_version = EXCLUDED.policy_version,
                updated_at = now()
            "#,
        )
        .bind(layer_id)
        .bind(layer_kind)
        .bind(&scope_id)
        .bind(Json(&policy))
        .bind(Json(&guardrail_policy))
        .bind(next_version)
        .execute(&mut *tx)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;

        sqlx::query(
            r#"
            SELECT id, layer_kind, scope_id, policy, guardrail_policy, policy_version, created_at, updated_at
            FROM policy_layers
            WHERE id = $1
            "#,
        )
        .bind(layer_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)
        .and_then(|row| policy_layer_response_from_row(&row))
    }

    async fn delete_policy_layer(&self, layer_id: Uuid) -> GatewayResult<bool> {
        sqlx::query("DELETE FROM policy_layers WHERE id = $1")
            .bind(layer_id)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected() > 0)
            .map_err(|_| GatewayError::StoreUnavailable)
    }
}

#[async_trait]
impl OperatorTokenStore for PostgresStore {
    async fn bootstrap_operator_token(
        &self,
        material: &OperatorTokenMaterial,
    ) -> GatewayResult<Option<OperatorTokenResponse>> {
        let token_id = Uuid::new_v4();
        match sqlx::query(
            r#"
            INSERT INTO operator_tokens (id, token_prefix, token_hash)
            SELECT $1, $2, $3
            WHERE NOT EXISTS (
                SELECT 1
                FROM operator_tokens
                WHERE disabled = false AND revoked_at IS NULL
            )
            RETURNING id, token_prefix, roles, scopes, disabled, revoked_at, last_used_at, created_at, updated_at
            "#,
        )
        .bind(token_id)
        .bind(&material.token_prefix)
        .bind(&material.token_hash)
        .fetch_optional(&self.pool)
        .await
        {
            Ok(row) => Ok(row.map(operator_token_response_from_row)),
            Err(error) if is_unique_violation_on(&error, "operator_tokens_one_active_idx") => {
                Ok(None)
            }
            Err(error)
                if is_unique_violation_on(&error, "operator_tokens_token_prefix_key")
                    && self.has_active_operator_token().await? =>
            {
                // Replicas bootstrapping the same configured token can collide
                // on its prefix before PostgreSQL checks the one-active index.
                // Only accept the race when another active token now exists.
                Ok(None)
            }
            Err(_) => Err(GatewayError::StoreUnavailable),
        }
    }

    async fn verify_operator_token(
        &self,
        raw_token: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<OperatorAuthorization> {
        let prefix = operator_token_prefix(raw_token)?;
        let _admission = gateway_core::auth::try_auth_lookup()?;
        let stored = self
            .stored_operator_token_by_prefix(&prefix)
            .await?
            .ok_or(GatewayError::InvalidOperatorToken)?;
        let authorization = verify_stored_operator_token(raw_token, &stored).await?;
        if self
            .stored_operator_token_by_prefix(&prefix)
            .await?
            .as_ref()
            != Some(&stored)
        {
            return Err(GatewayError::InvalidOperatorToken);
        }

        sqlx::query(
            r#"
            UPDATE operator_tokens
            SET last_used_at = $2, updated_at = now()
            WHERE id = $1
            "#,
        )
        .bind(stored.id)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(authorization)
    }

    async fn rotate_operator_token(
        &self,
        current_raw_token: &str,
        material: &OperatorTokenMaterial,
        now: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<OperatorTokenResponse> {
        let prefix = operator_token_prefix(current_raw_token)?;
        let _admission = gateway_core::auth::try_auth_lookup()?;
        let stored = self
            .stored_operator_token_by_prefix(&prefix)
            .await?
            .ok_or(GatewayError::InvalidOperatorToken)?;
        verify_stored_operator_token(current_raw_token, &stored).await?;
        if self
            .stored_operator_token_by_prefix(&prefix)
            .await?
            .as_ref()
            != Some(&stored)
        {
            return Err(GatewayError::InvalidOperatorToken);
        }

        let token_id = Uuid::new_v4();
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        sqlx::query(
            r#"
            UPDATE operator_tokens
            SET disabled = true, revoked_at = $2, updated_at = now()
            WHERE id = $1
            "#,
        )
        .bind(stored.id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        let response = sqlx::query(
            r#"
            INSERT INTO operator_tokens (id, token_prefix, token_hash, roles, scopes)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING id, token_prefix, roles, scopes, disabled, revoked_at, last_used_at, created_at, updated_at
            "#,
        )
        .bind(token_id)
        .bind(&material.token_prefix)
        .bind(&material.token_hash)
        .bind(&stored.roles)
        .bind(&stored.scopes)
        .fetch_one(&mut *tx)
        .await
        .map(operator_token_response_from_row)
        .map_err(|_| GatewayError::StoreUnavailable)?;
        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;

        Ok(response)
    }
}

async fn insert_audit_event<'a>(
    executor: impl sqlx::Executor<'a, Database = sqlx::Postgres>,
    event: AuditEventCreate,
) -> GatewayResult<AuditEvent> {
    sqlx::query(
        r#"
            INSERT INTO audit_events (
                actor_token_id,
                actor_member_id,
                action,
                target_type,
                target_id,
                before_json,
                after_json,
                request_id,
                ip,
                user_agent
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            RETURNING
                id,
                actor_token_id,
                actor_member_id,
                action,
                target_type,
                target_id,
                before_json,
                after_json,
                request_id,
                ip,
                user_agent,
                created_at
            "#,
    )
    .bind(event.actor_token_id)
    .bind(event.actor_member_id)
    .bind(event.action)
    .bind(event.target_type)
    .bind(event.target_id)
    .bind(event.before.map(Json))
    .bind(event.after.map(Json))
    .bind(event.request_id)
    .bind(event.ip)
    .bind(event.user_agent)
    .fetch_one(executor)
    .await
    .and_then(audit_event_from_row)
    .map_err(|_| GatewayError::StoreUnavailable)
}

#[async_trait]
impl AdminAuditStore for PostgresStore {
    async fn record_audit_event(&self, event: AuditEventCreate) -> GatewayResult<AuditEvent> {
        insert_audit_event(&self.pool, event).await
    }

    async fn list_audit_events(&self, query: AuditEventQuery) -> GatewayResult<Vec<AuditEvent>> {
        let limit = query.limit.clamp(1, 500);
        let rows = sqlx::query(
            r#"
            SELECT
                id,
                actor_token_id,
                actor_member_id,
                action,
                target_type,
                target_id,
                before_json,
                after_json,
                request_id,
                ip,
                user_agent,
                created_at
            FROM audit_events
            WHERE ($1::uuid IS NULL OR actor_token_id = $1)
              AND ($2::uuid IS NULL OR actor_member_id = $2)
              AND ($3::text IS NULL OR action = $3)
              AND ($4::text IS NULL OR target_type = $4)
              AND ($5::text IS NULL OR target_id = $5)
            ORDER BY created_at DESC
            LIMIT $6
            "#,
        )
        .bind(query.actor_token_id)
        .bind(query.actor_member_id)
        .bind(query.action)
        .bind(query.target_type)
        .bind(query.target_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        rows.into_iter()
            .map(audit_event_from_row)
            .collect::<Result<Vec<_>, sqlx::Error>>()
            .map_err(|_| GatewayError::StoreUnavailable)
    }
}

#[async_trait]
impl AdminOpenAiRouteStore for PostgresStore {
    async fn list_route_identities(
        &self,
    ) -> GatewayResult<Vec<gateway_core::endpoint_access::RouteIdentitySetting>> {
        let rows = sqlx::query("SELECT route, access FROM route_identity_settings")
            .fetch_all(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let mut values = std::collections::HashMap::new();
        for row in rows {
            values.insert(
                row.try_get::<String, _>("route")
                    .map_err(|_| GatewayError::StoreUnavailable)?,
                row.try_get::<Json<gateway_core::EndpointAccess>, _>("access")
                    .map_err(|_| GatewayError::StoreUnavailable)?
                    .0,
            );
        }
        Ok(gateway_core::endpoint_access::IDENTITY_ROUTES
            .iter()
            .map(
                |route| gateway_core::endpoint_access::RouteIdentitySetting {
                    route: route.as_str().to_owned(),
                    access: values.remove(route.as_str()).unwrap_or_default(),
                },
            )
            .collect())
    }
    async fn set_route_identity(
        &self,
        setting: gateway_core::endpoint_access::RouteIdentitySetting,
    ) -> GatewayResult<gateway_core::endpoint_access::RouteIdentitySetting> {
        setting.validate()?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 120))")
            .bind(&setting.route)
            .execute(&mut *tx)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM route_identity_settings WHERE route=$1)",
        )
        .bind(&setting.route)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        let statement = if exists {
            "UPDATE route_identity_settings SET access=$2, updated_at=now() WHERE route=$1 RETURNING access"
        } else {
            "INSERT INTO route_identity_settings (route, access) VALUES ($1,$2) RETURNING access"
        };
        let access = sqlx::query_scalar::<_, Json<gateway_core::EndpointAccess>>(statement)
            .bind(&setting.route)
            .bind(Json(&setting.access))
            .fetch_one(&mut *tx)
            .await
            .map_err(profile_write_error)?
            .0;
        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(gateway_core::endpoint_access::RouteIdentitySetting {
            route: setting.route,
            access,
        })
    }

    async fn list_openai_route_settings(&self) -> GatewayResult<Vec<OpenAiRouteSetting>> {
        let rows = sqlx::query(
            r#"
            SELECT route_id, route, enabled, mode, timeout_ms, max_request_body_bytes,
                   max_response_body_bytes, updated_at, inherits_wildcard
            FROM openai_route_settings
            ORDER BY route_id
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        rows.iter()
            .map(openai_route_setting_from_row)
            .collect::<GatewayResult<Vec<_>>>()
    }

    async fn list_anthropic_route_settings(&self) -> GatewayResult<Vec<OpenAiRouteSetting>> {
        let rows = sqlx::query(
            r#"
            SELECT route_id, route, enabled, mode, timeout_ms, max_request_body_bytes,
                   max_response_body_bytes, updated_at
            FROM anthropic_route_settings
            ORDER BY route_id
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        rows.iter()
            .map(openai_route_setting_from_row)
            .collect::<GatewayResult<Vec<_>>>()
    }

    async fn set_openai_route_enabled(
        &self,
        route_id: &str,
        enabled: bool,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        if gateway_core::openai_route_from_id(route_id).is_none() {
            return Ok(None);
        }

        sqlx::query(
            r#"
            UPDATE openai_route_settings
            SET enabled = $2,
                inherits_wildcard = false,
                updated_at = now()
            WHERE route_id = $1
            RETURNING route_id, route, enabled, mode, timeout_ms, max_request_body_bytes,
                      max_response_body_bytes, updated_at, inherits_wildcard
            "#,
        )
        .bind(route_id)
        .bind(enabled)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .map(|row| openai_route_setting_from_row(&row))
        .transpose()
    }

    async fn set_openai_route_mode(
        &self,
        route_id: &str,
        mode: OpenAiRouteMode,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        if gateway_core::openai_route_from_id(route_id).is_none() {
            return Ok(None);
        }
        gateway_core::route_settings::validate_openai_route_mode(route_id, Some(mode))?;

        sqlx::query(
            r#"
            UPDATE openai_route_settings
            SET mode = $2,
                updated_at = now()
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .bind(openai_route_mode_str(mode))
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        sqlx::query(
            r#"
            SELECT route_id, route, enabled, mode, timeout_ms, max_request_body_bytes,
                   max_response_body_bytes, updated_at, inherits_wildcard
            FROM openai_route_settings
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .map(|row| openai_route_setting_from_row(&row))
        .transpose()
    }

    async fn patch_openai_route_config(
        &self,
        route_id: &str,
        patch: OpenAiRouteConfigPatchRequest,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        if gateway_core::openai_route_from_id(route_id).is_none() {
            return Ok(None);
        }
        gateway_core::route_settings::validate_openai_route_mode(route_id, patch.mode)?;
        patch.validate()?;

        let row = sqlx::query(
            r#"
            UPDATE openai_route_settings
            SET mode = COALESCE($2, mode),
                timeout_ms = COALESCE($3, timeout_ms),
                max_request_body_bytes = COALESCE($4, max_request_body_bytes),
                max_response_body_bytes = COALESCE($5, max_response_body_bytes),
                updated_at = now()
            WHERE route_id = $1
            RETURNING route_id, route, enabled, mode, timeout_ms, max_request_body_bytes,
                      max_response_body_bytes, updated_at, inherits_wildcard
            "#,
        )
        .bind(route_id)
        .bind(patch.mode.map(openai_route_mode_str))
        .bind(patch.timeout_ms)
        .bind(patch.max_request_body_bytes)
        .bind(patch.max_response_body_bytes)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        row.map(|row| openai_route_setting_from_row(&row))
            .transpose()
    }

    async fn set_anthropic_route_enabled(
        &self,
        route_id: &str,
        enabled: bool,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        if gateway_core::anthropic_route_from_id(route_id).is_none() {
            return Ok(None);
        }

        sqlx::query(
            r#"
            UPDATE anthropic_route_settings
            SET enabled = $2,
                updated_at = now()
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .bind(enabled)
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        sqlx::query(
            r#"
            SELECT route_id, route, enabled, mode, timeout_ms, max_request_body_bytes,
                   max_response_body_bytes, updated_at
            FROM anthropic_route_settings
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .map(|row| openai_route_setting_from_row(&row))
        .transpose()
    }

    async fn set_anthropic_route_mode(
        &self,
        route_id: &str,
        mode: OpenAiRouteMode,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        if gateway_core::anthropic_route_from_id(route_id).is_none() {
            return Ok(None);
        }

        sqlx::query(
            r#"
            UPDATE anthropic_route_settings
            SET mode = $2,
                updated_at = now()
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .bind(openai_route_mode_str(mode))
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        sqlx::query(
            r#"
            SELECT route_id, route, enabled, mode, timeout_ms, max_request_body_bytes,
                   max_response_body_bytes, updated_at
            FROM anthropic_route_settings
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .map(|row| openai_route_setting_from_row(&row))
        .transpose()
    }

    async fn patch_anthropic_route_config(
        &self,
        route_id: &str,
        patch: OpenAiRouteConfigPatchRequest,
    ) -> GatewayResult<Option<OpenAiRouteSetting>> {
        if gateway_core::anthropic_route_from_id(route_id).is_none() {
            return Ok(None);
        }
        patch.validate()?;

        let row = sqlx::query(
            r#"
            UPDATE anthropic_route_settings
            SET mode = COALESCE($2, mode),
                timeout_ms = COALESCE($3, timeout_ms),
                max_request_body_bytes = COALESCE($4, max_request_body_bytes),
                max_response_body_bytes = COALESCE($5, max_response_body_bytes),
                updated_at = now()
            WHERE route_id = $1
            RETURNING route_id, route, enabled, mode, timeout_ms, max_request_body_bytes,
                      max_response_body_bytes, updated_at
            "#,
        )
        .bind(route_id)
        .bind(patch.mode.map(openai_route_mode_str))
        .bind(patch.timeout_ms)
        .bind(patch.max_request_body_bytes)
        .bind(patch.max_response_body_bytes)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        row.map(|row| openai_route_setting_from_row(&row))
            .transpose()
    }

    async fn get_litellm_passthrough_settings(&self) -> GatewayResult<LiteLlmPassthroughSettings> {
        self.litellm_passthrough_settings().await
    }

    async fn patch_litellm_passthrough_settings(
        &self,
        patch: LiteLlmPassthroughSettingsPatchRequest,
    ) -> GatewayResult<LiteLlmPassthroughSettings> {
        patch.validate()?;
        let current = self.litellm_passthrough_settings().await?;
        let authentication_mode = patch
            .authentication_mode
            .unwrap_or(current.authentication_mode);
        let blocked_paths = patch.blocked_paths.unwrap_or(current.blocked_paths);
        let enabled = patch.enabled.unwrap_or(current.enabled);
        let allowed_paths = patch.allowed_paths.unwrap_or(current.allowed_paths);
        let allowed_methods = patch
            .allowed_methods
            .map(|methods| {
                methods
                    .into_iter()
                    .map(|method| method.trim().to_ascii_uppercase())
                    .collect()
            })
            .unwrap_or(current.allowed_methods);
        let ui_exposure = patch.ui_exposure.unwrap_or(current.ui_exposure);
        let admin_api_exposure = patch
            .admin_api_exposure
            .unwrap_or(current.admin_api_exposure);
        let timeout_ms = patch.timeout_ms.unwrap_or(current.timeout_ms);
        let max_request_body_bytes = patch
            .max_request_body_bytes
            .unwrap_or(current.max_request_body_bytes);
        let max_response_body_bytes = patch
            .max_response_body_bytes
            .unwrap_or(current.max_response_body_bytes);

        let row = sqlx::query(
            r#"
            INSERT INTO litellm_passthrough_settings (
                id,
                enabled,
                allowed_paths,
                allowed_methods,
                ui_exposure,
                admin_api_exposure,
                timeout_ms,
                max_request_body_bytes,
                max_response_body_bytes,
                authentication_mode,
                blocked_paths,
                updated_at
            )
            VALUES (true, $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, now())
            ON CONFLICT (id) DO UPDATE SET
                enabled = EXCLUDED.enabled,
                allowed_paths = EXCLUDED.allowed_paths,
                allowed_methods = EXCLUDED.allowed_methods,
                ui_exposure = EXCLUDED.ui_exposure,
                admin_api_exposure = EXCLUDED.admin_api_exposure,
                timeout_ms = EXCLUDED.timeout_ms,
                max_request_body_bytes = EXCLUDED.max_request_body_bytes,
                max_response_body_bytes = EXCLUDED.max_response_body_bytes,
                authentication_mode = EXCLUDED.authentication_mode,
                blocked_paths = EXCLUDED.blocked_paths,
                updated_at = now()
            RETURNING authentication_mode, blocked_paths, enabled, allowed_paths, allowed_methods, ui_exposure, admin_api_exposure,
                      timeout_ms, max_request_body_bytes, max_response_body_bytes, updated_at
            "#,
        )
        .bind(enabled)
        .bind(&allowed_paths)
        .bind(&allowed_methods)
        .bind(litellm_exposure_str(ui_exposure))
        .bind(litellm_exposure_str(admin_api_exposure))
        .bind(timeout_ms)
        .bind(max_request_body_bytes)
        .bind(max_response_body_bytes)
        .bind(authentication_mode.as_str())
        .bind(&blocked_paths)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        litellm_passthrough_settings_from_row(&row)
    }
}

#[async_trait]
impl OpenAiRouteSettingsLookup for PostgresStore {
    async fn route_identity(&self, route: Route) -> GatewayResult<gateway_core::EndpointAccess> {
        let access = sqlx::query_scalar::<_, Json<gateway_core::EndpointAccess>>(
            "SELECT access FROM route_identity_settings WHERE route=$1",
        )
        .bind(route.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .map(|value| value.0)
        .unwrap_or_default();
        access.validate(route.as_str())?;
        Ok(access)
    }

    async fn audio_transcriptions_inherits_wildcard(&self) -> GatewayResult<bool> {
        sqlx::query_scalar(
            "SELECT inherits_wildcard FROM openai_route_settings WHERE route_id = $1",
        )
        .bind(gateway_core::route_settings::AUDIO_TRANSCRIPTIONS_ROUTE_ID)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn openai_route_enabled(&self, route: Route) -> GatewayResult<bool> {
        let Some(route_id) = gateway_core::openai_route_id(route) else {
            return Ok(true);
        };

        sqlx::query_scalar::<_, bool>(
            r#"
            SELECT enabled
            FROM openai_route_settings
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .ok_or(GatewayError::StoreUnavailable)
    }

    async fn openai_route_mode(&self, route: Route) -> GatewayResult<OpenAiRouteMode> {
        let Some(route_id) = gateway_core::openai_route_id(route) else {
            return Ok(OpenAiRouteMode::ManagedByGateway);
        };

        let mode = sqlx::query_scalar::<_, String>(
            r#"
            SELECT mode
            FROM openai_route_settings
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .ok_or(GatewayError::StoreUnavailable)?;

        parse_openai_route_mode(&mode)
    }

    async fn openai_route_limits(&self, route: Route) -> GatewayResult<LiteLlmRouteLimits> {
        let Some(route_id) = gateway_core::openai_route_id(route) else {
            return Ok(LiteLlmRouteLimits::default());
        };

        let row = sqlx::query(
            r#"
            SELECT timeout_ms, max_request_body_bytes, max_response_body_bytes
            FROM openai_route_settings
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .ok_or(GatewayError::StoreUnavailable)?;

        litellm_route_limits_from_row(&row)
    }

    async fn anthropic_route_enabled(&self, route: Route) -> GatewayResult<bool> {
        let Some(route_id) = gateway_core::anthropic_route_id(route) else {
            return Ok(true);
        };

        sqlx::query_scalar::<_, bool>(
            r#"
            SELECT enabled
            FROM anthropic_route_settings
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .ok_or(GatewayError::StoreUnavailable)
    }

    async fn anthropic_route_mode(&self, route: Route) -> GatewayResult<OpenAiRouteMode> {
        let Some(route_id) = gateway_core::anthropic_route_id(route) else {
            return Ok(OpenAiRouteMode::ManagedByGateway);
        };

        let mode = sqlx::query_scalar::<_, String>(
            r#"
            SELECT mode
            FROM anthropic_route_settings
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .ok_or(GatewayError::StoreUnavailable)?;

        parse_openai_route_mode(&mode)
    }

    async fn anthropic_route_limits(&self, route: Route) -> GatewayResult<LiteLlmRouteLimits> {
        let Some(route_id) = gateway_core::anthropic_route_id(route) else {
            return Ok(LiteLlmRouteLimits::default());
        };

        let row = sqlx::query(
            r#"
            SELECT timeout_ms, max_request_body_bytes, max_response_body_bytes
            FROM anthropic_route_settings
            WHERE route_id = $1
            "#,
        )
        .bind(route_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .ok_or(GatewayError::StoreUnavailable)?;

        litellm_route_limits_from_row(&row)
    }

    async fn litellm_passthrough_settings(&self) -> GatewayResult<LiteLlmPassthroughSettings> {
        let row = sqlx::query(
            r#"
            SELECT authentication_mode, blocked_paths, enabled, allowed_paths, allowed_methods, ui_exposure, admin_api_exposure,
                   timeout_ms, max_request_body_bytes, max_response_body_bytes, updated_at
            FROM litellm_passthrough_settings
            WHERE id = true
            "#,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        match row {
            Some(row) => litellm_passthrough_settings_from_row(&row),
            None => Ok(LiteLlmPassthroughSettings::default_with_updated_at(
                chrono::Utc::now(),
            )),
        }
    }
}

#[async_trait]
impl AdminProviderConfigStore for PostgresStore {
    async fn list_route_owners(&self) -> GatewayResult<Vec<RouteOwner>> {
        route_takeover::list(self).await
    }
    async fn change_route_owner(
        &self,
        route: Route,
        change: RouteChange,
        audit: AuditEventCreate,
    ) -> GatewayResult<Option<RouteOwner>> {
        route_takeover::change(self, route, change, audit).await
    }
    async fn foundry_config_for_check(
        &self,
        id: Uuid,
    ) -> GatewayResult<Option<gateway_core::foundry::FoundryRuntimeConfig>> {
        self.load_foundry_config(id, false).await
    }
    async fn create_provider_config(
        &self,
        mut request: ProviderConfigCreateRequest,
    ) -> GatewayResult<ProviderConfigResponse> {
        request.validate()?;
        if request.foundry.as_ref().is_some_and(|identity| {
            identity.method != gateway_core::foundry::FoundryIdentityMethod::ClientSecret
        }) {
            request.credential = None;
        }
        let service_name = request.service_name().map(str::to_owned);
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let row = sqlx::query(
            r#"
            INSERT INTO provider_configs (
                provider,
                name,
                base_url,
                enabled,
                credential_secret,
                credential_header_mode,
                credential_header_name,
                credential_header_value_format,
                foundry,
                service_name
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            RETURNING
                id,
                provider,
                name,
                base_url,
                enabled,
                credential_secret,
                credential_header_mode,
                credential_header_name,
                credential_header_value_format,
                foundry,
                created_at,
                updated_at,
                service_name
            "#,
        )
        .bind(provider_config_kind_str(request.provider))
        .bind(request.name.trim())
        .bind(request.base_url.trim())
        .bind(request.enabled)
        .bind(request.credential)
        .bind(credential_header_mode_str(request.credential_header_mode))
        .bind(
            request
                .credential_header_name
                .map(|value| value.trim().to_owned()),
        )
        .bind(credential_header_value_format_str(
            request.credential_header_value_format,
        ))
        .bind(request.foundry.map(Json))
        .bind(&service_name)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| {
            if is_unique_violation(&error) {
                GatewayError::DuplicateProviderConfig
            } else {
                GatewayError::StoreUnavailable
            }
        })?;
        let response = provider_config_response_from_row(&row)?;
        if let Some(name) = service_name.as_deref() {
            register_provider_service(&mut tx, response.id, name).await?;
        }
        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(response)
    }

    async fn list_provider_configs(&self) -> GatewayResult<Vec<ProviderConfigResponse>> {
        sqlx::query(
            r#"
            SELECT
                id,
                provider,
                name,
                base_url,
                enabled,
                credential_secret,
                credential_header_mode,
                credential_header_name,
                credential_header_value_format,
                foundry,
                created_at,
                updated_at,
                service_name
            FROM provider_configs
            ORDER BY provider ASC, name ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(|row| provider_config_response_from_row(&row))
                .collect::<GatewayResult<Vec<_>>>()
        })
        .map_err(|_| GatewayError::StoreUnavailable)?
    }

    async fn get_provider_config(
        &self,
        provider_id: Uuid,
    ) -> GatewayResult<Option<ProviderConfigResponse>> {
        sqlx::query(
            r#"
            SELECT
                id,
                provider,
                name,
                base_url,
                enabled,
                credential_secret,
                credential_header_mode,
                credential_header_name,
                credential_header_value_format,
                foundry,
                created_at,
                updated_at,
                service_name
            FROM provider_configs
            WHERE id = $1
            "#,
        )
        .bind(provider_id)
        .fetch_optional(&self.pool)
        .await
        .map(|row| {
            row.map(|row| provider_config_response_from_row(&row))
                .transpose()
        })
        .map_err(|_| GatewayError::StoreUnavailable)?
    }

    async fn patch_provider_config(
        &self,
        provider_id: Uuid,
        patch: ProviderConfigPatchRequest,
    ) -> GatewayResult<Option<ProviderConfigResponse>> {
        patch.validate()?;
        // Derive merged identity/credential state from the latest locked row.
        // A concurrent rename must not restore a superseded identity snapshot.
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let Some(row) = sqlx::query(
            r#"
            SELECT
                id,
                provider,
                name,
                base_url,
                enabled,
                credential_secret,
                credential_header_mode,
                credential_header_name,
                credential_header_value_format,
                foundry,
                created_at,
                updated_at,
                service_name
            FROM provider_configs
            WHERE id = $1
            FOR UPDATE
            "#,
        )
        .bind(provider_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        else {
            return Ok(None);
        };
        let mut response = provider_config_response_from_row(&row)?;
        if let Some(name) = patch.name {
            response.name = name.trim().to_owned();
        }
        if let Some(base_url) = patch.base_url {
            response.base_url = base_url.trim().to_owned();
        }
        if let Some(enabled) = patch.enabled {
            response.enabled = enabled;
        }
        if let Some(mode) = patch.credential_header_mode {
            response.credential_header_mode = mode;
        }
        if let Some(header) = patch.credential_header_name {
            response.credential_header_name = header.map(|value| value.trim().to_owned());
        }
        if let Some(format) = patch.credential_header_value_format {
            response.credential_header_value_format = format;
        }
        if let Some(foundry) = patch.foundry {
            response.foundry = Some(foundry);
        }
        // Non-secret identities must never retain or reactivate an old client secret.
        let credential_secret = if response.foundry.as_ref().is_some_and(|identity| {
            identity.method != gateway_core::foundry::FoundryIdentityMethod::ClientSecret
        }) {
            Some(None)
        } else {
            patch.credential
        };
        gateway_core::provider_configs::validate_foundry_config(
            response.provider,
            response.foundry.as_ref(),
            &response.base_url,
            credential_secret
                .as_ref()
                .map_or(response.credential_configured, |value| {
                    value.as_ref().is_some_and(|v| !v.trim().is_empty())
                }),
        )?;
        if let Some(name) = patch.service_name.as_deref() {
            if response.provider != gateway_core::ProviderConfigKind::LiteLlm
                || response.service_name.is_some()
            {
                return Err(GatewayError::InvalidProviderConfigPayload);
            }
            // Moving a legacy owner to a service changes its authorization contract.
            if sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM provider_route_takeovers WHERE provider_id=$1)",
            )
            .bind(provider_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?
            {
                return Err(GatewayError::ProviderConfigInUse);
            }
            response.service_name = Some(name.to_owned());
        }
        if response.service_name.is_some() {
            gateway_core::provider_configs::validate_service_provider_url(&response.base_url)?;
        }
        if response.provider.is_native() {
            let current: Option<String> = row
                .try_get("credential_secret")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            let effective = credential_secret.as_ref().unwrap_or(&current);
            response.provider.validate_native_connection(
                &response.base_url,
                effective.as_deref(),
                response.credential_header_mode,
            )?;
        }
        response.validate_header_settings()?;

        let updated = sqlx::query(
            r#"
            UPDATE provider_configs
            SET name = $2,
                base_url = $3,
                enabled = $4,
                credential_secret = CASE WHEN $5::boolean THEN $6 ELSE credential_secret END,
                credential_header_mode = $7,
                credential_header_name = $8,
                credential_header_value_format = $9,
                foundry = $10,
                service_name = $11,
                updated_at = now()
            WHERE id = $1
            RETURNING
                id,
                provider,
                name,
                base_url,
                enabled,
                credential_secret,
                credential_header_mode,
                credential_header_name,
                credential_header_value_format,
                foundry,
                created_at,
                updated_at,
                service_name
            "#,
        )
        .bind(provider_id)
        .bind(&response.name)
        .bind(&response.base_url)
        .bind(response.enabled)
        .bind(credential_secret.is_some())
        .bind(credential_secret.flatten())
        .bind(credential_header_mode_str(response.credential_header_mode))
        .bind(&response.credential_header_name)
        .bind(credential_header_value_format_str(
            response.credential_header_value_format,
        ))
        .bind(response.foundry.map(Json))
        .bind(response.service_name)
        .fetch_optional(&mut *tx)
        .await
        .map(|row| {
            row.map(|row| provider_config_response_from_row(&row))
                .transpose()
        })
        .map_err(|error| {
            if is_unique_violation(&error) {
                GatewayError::DuplicateProviderConfig
            } else {
                GatewayError::StoreUnavailable
            }
        })??;
        if let Some(name) = patch.service_name.as_deref() {
            register_provider_service(&mut tx, provider_id, name).await?;
        }
        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(updated)
    }

    async fn delete_provider_config(&self, provider_id: Uuid) -> GatewayResult<bool> {
        sqlx::query("DELETE FROM provider_configs WHERE id = $1")
            .bind(provider_id)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected() > 0)
            .map_err(|error| {
                if is_foreign_key_violation(&error) {
                    GatewayError::ProviderConfigInUse
                } else {
                    GatewayError::StoreUnavailable
                }
            })
    }

    async fn set_provider_config_enabled(
        &self,
        provider_id: Uuid,
        enabled: bool,
    ) -> GatewayResult<Option<ProviderConfigResponse>> {
        sqlx::query(
            r#"
            UPDATE provider_configs
            SET enabled = $2, updated_at = now()
            WHERE id = $1
            RETURNING
                id,
                provider,
                name,
                base_url,
                enabled,
                credential_secret,
                credential_header_mode,
                credential_header_name,
                credential_header_value_format,
                foundry,
                created_at,
                updated_at,
                service_name
            "#,
        )
        .bind(provider_id)
        .bind(enabled)
        .fetch_optional(&self.pool)
        .await
        .map(|row| {
            row.map(|row| provider_config_response_from_row(&row))
                .transpose()
        })
        .map_err(|error| {
            if is_unique_violation(&error) {
                GatewayError::DuplicateProviderConfig
            } else {
                GatewayError::StoreUnavailable
            }
        })?
    }

    async fn upsert_litellm_credential_mapping(
        &self,
        request: LiteLlmCredentialMappingUpsertRequest,
    ) -> GatewayResult<LiteLlmCredentialMappingResponse> {
        let scope = credential_mapping_scope_str(request.scope);
        let credential = request.credential.map(|value| value.trim().to_owned());
        if credential.as_deref().is_some_and(str::is_empty) {
            return Err(GatewayError::InvalidProviderConfigPayload);
        }

        let (key_id, project_id) = match request.scope {
            LiteLlmCredentialMappingScope::Key => (Some(request.target_id), None),
            LiteLlmCredentialMappingScope::Project => (None, Some(request.target_id)),
        };

        let conflict_clause = match request.scope {
            LiteLlmCredentialMappingScope::Key => "ON CONFLICT (key_id) WHERE scope = 'key'",
            LiteLlmCredentialMappingScope::Project => {
                "ON CONFLICT (project_id) WHERE scope = 'project'"
            }
        };
        let query = format!(
            r#"
            INSERT INTO litellm_credential_mappings (
                scope,
                key_id,
                project_id,
                enabled,
                credential_secret
            )
            VALUES ($1, $2, $3, $4, $5)
            {conflict_clause}
            DO UPDATE SET
                enabled = EXCLUDED.enabled,
                credential_secret = COALESCE(EXCLUDED.credential_secret, litellm_credential_mappings.credential_secret),
                updated_at = now()
            RETURNING
                id,
                scope,
                key_id,
                project_id,
                enabled,
                credential_secret,
                created_at,
                updated_at
            "#
        );
        // The only SQL fragment comes from the two fixed conflict targets above.
        let row = sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(scope)
            .bind(key_id)
            .bind(project_id)
            .bind(request.enabled)
            .bind(credential)
            .fetch_one(&self.pool)
            .await
            .map_err(|error| {
                if is_foreign_key_violation(&error) {
                    GatewayError::InvalidProviderConfigPayload
                } else {
                    GatewayError::StoreUnavailable
                }
            })?;
        litellm_mapping_response_from_row(&self.pool, &row).await
    }

    async fn list_litellm_credential_mappings(
        &self,
    ) -> GatewayResult<Vec<LiteLlmCredentialMappingResponse>> {
        let rows = sqlx::query(
            r#"
            SELECT
                id,
                scope,
                key_id,
                project_id,
                enabled,
                credential_secret,
                created_at,
                updated_at
            FROM litellm_credential_mappings
            ORDER BY scope ASC, updated_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        let mut responses = Vec::with_capacity(rows.len());
        for row in rows {
            responses.push(litellm_mapping_response_from_row(&self.pool, &row).await?);
        }
        Ok(responses)
    }

    async fn delete_litellm_credential_mapping(&self, mapping_id: Uuid) -> GatewayResult<bool> {
        sqlx::query("DELETE FROM litellm_credential_mappings WHERE id = $1")
            .bind(mapping_id)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected() > 0)
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn set_litellm_credential_mapping_enabled(
        &self,
        mapping_id: Uuid,
        enabled: bool,
    ) -> GatewayResult<Option<LiteLlmCredentialMappingResponse>> {
        let row = sqlx::query(
            r#"
            UPDATE litellm_credential_mappings
            SET enabled = $2, updated_at = now()
            WHERE id = $1
            RETURNING
                id,
                scope,
                key_id,
                project_id,
                enabled,
                credential_secret,
                created_at,
                updated_at
            "#,
        )
        .bind(mapping_id)
        .bind(enabled)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        match row {
            Some(row) => Ok(Some(
                litellm_mapping_response_from_row(&self.pool, &row).await?,
            )),
            None => Ok(None),
        }
    }
}

impl PostgresStore {
    async fn load_foundry_config(
        &self,
        id: Uuid,
        enabled_only: bool,
    ) -> GatewayResult<Option<gateway_core::foundry::FoundryRuntimeConfig>> {
        let row = sqlx::query("SELECT id, base_url, foundry, credential_secret, config_revision FROM provider_configs WHERE id=$1 AND provider='azure-foundry' AND (NOT $2 OR enabled)")
            .bind(id).bind(enabled_only).fetch_optional(&self.pool).await.map_err(|_| GatewayError::StoreUnavailable)?;
        row.map(|r| {
            Ok(gateway_core::foundry::FoundryRuntimeConfig {
                id,
                base_url: r
                    .try_get("base_url")
                    .map_err(|_| GatewayError::StoreUnavailable)?,
                identity: r
                    .try_get::<Json<gateway_core::foundry::FoundryIdentity>, _>("foundry")
                    .map_err(|_| GatewayError::StoreUnavailable)?
                    .0,
                secret: r
                    .try_get("credential_secret")
                    .map_err(|_| GatewayError::StoreUnavailable)?,
                revision: r
                    .try_get("config_revision")
                    .map_err(|_| GatewayError::StoreUnavailable)?,
            })
        })
        .transpose()
    }
}

fn runtime_config_from_row(
    row: &sqlx::postgres::PgRow,
    provider: Provider,
) -> GatewayResult<ProviderRuntimeConfig> {
    Ok(ProviderRuntimeConfig {
        provider,
        base_url: row
            .try_get("base_url")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        credential: row
            .try_get("credential_secret")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        credential_header_mode: parse_credential_header_mode(
            row.try_get::<String, _>("credential_header_mode")
                .map_err(|_| GatewayError::StoreUnavailable)?
                .as_str(),
        )?,
        credential_header_name: row.try_get("credential_header_name").ok().flatten(),
        credential_header_value_format: parse_credential_header_value_format(
            row.try_get::<String, _>("credential_header_value_format")
                .map_err(|_| GatewayError::StoreUnavailable)?
                .as_str(),
        )?,
    })
}

impl PostgresStore {
    async fn active_provider_config(
        &self,
        provider: Provider,
        include_service_connections: bool,
    ) -> GatewayResult<Option<ProviderRuntimeConfig>> {
        let row = sqlx::query(
            r#"
            SELECT
                base_url,
                credential_secret,
                credential_header_mode,
                credential_header_name,
                credential_header_value_format
            FROM provider_configs
            WHERE provider = $1
              AND enabled
              AND ($2 OR service_name IS NULL)
            ORDER BY service_name IS NOT NULL, updated_at DESC
            LIMIT 1
            "#,
        )
        .bind(provider.as_str())
        .bind(include_service_connections)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        row.as_ref()
            .map(|row| runtime_config_from_row(row, provider))
            .transpose()
    }
}

#[async_trait]
impl ProviderConfigLookup for PostgresStore {
    async fn route_owner(&self, route: Route) -> GatewayResult<Option<RuntimeOwner>> {
        route_takeover::resolve(self, route).await
    }
    async fn foundry_config(
        &self,
        id: Uuid,
    ) -> GatewayResult<Option<gateway_core::foundry::FoundryRuntimeConfig>> {
        self.load_foundry_config(id, true).await
    }

    async fn active_litellm_config(&self) -> GatewayResult<Option<ProviderRuntimeConfig>> {
        self.active_provider_config(Provider::LiteLlm, true).await
    }

    async fn active_legacy_litellm_config(&self) -> GatewayResult<Option<ProviderRuntimeConfig>> {
        self.active_provider_config(Provider::LiteLlm, false).await
    }

    async fn active_native_config(
        &self,
        provider: Provider,
    ) -> GatewayResult<Option<ProviderRuntimeConfig>> {
        match provider {
            Provider::OpenAiCompatible | Provider::Anthropic => {
                self.active_provider_config(provider, false).await
            }
            _ => Ok(None),
        }
    }

    async fn litellm_credential_mapping_for_context(
        &self,
        key_id: Uuid,
        project_id: Option<Uuid>,
    ) -> GatewayResult<Option<LiteLlmCredentialMappingRuntime>> {
        let row = sqlx::query(
            r#"
            SELECT scope, credential_secret
            FROM litellm_credential_mappings
            WHERE enabled
              AND credential_secret IS NOT NULL
              AND (
                  (scope = 'key' AND key_id = $1)
                  OR (scope = 'project' AND project_id = $2)
              )
            ORDER BY CASE scope WHEN 'key' THEN 1 WHEN 'project' THEN 2 ELSE 99 END
            LIMIT 1
            "#,
        )
        .bind(key_id)
        .bind(project_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        row.map(|row| {
            let scope: String = row
                .try_get("scope")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            Ok(LiteLlmCredentialMappingRuntime {
                scope: parse_credential_mapping_scope(&scope)?,
                credential: row
                    .try_get("credential_secret")
                    .map_err(|_| GatewayError::StoreUnavailable)?,
            })
        })
        .transpose()
    }
}

#[async_trait]
impl AdminStudioConnectionStore for PostgresStore {
    async fn studio_connection_settings(&self) -> GatewayResult<Option<StoredStudioConnection>> {
        sqlx::query(
            r#"
            SELECT base_url, bearer_token_secret, updated_at
            FROM studio_connection_settings
            WHERE singleton = true
            "#,
        )
        .fetch_optional(&self.pool)
        .await
        .map(|row| row.map(|row| studio_connection_from_row(&row)).transpose())
        .map_err(|_| GatewayError::StoreUnavailable)?
    }

    async fn patch_studio_connection_settings(
        &self,
        patch: StudioConnectionPatchRequest,
    ) -> GatewayResult<StoredStudioConnection> {
        patch.validate()?;
        let current = self.studio_connection_settings().await?.unwrap_or_default();

        let mut base_url = current.base_url;
        let mut bearer_token_secret = current.bearer_token_secret;

        match patch.base_url {
            PatchValue::Unchanged => {}
            PatchValue::Clear => {
                base_url = None;
                bearer_token_secret = None;
            }
            PatchValue::Set(value) => {
                base_url = Some(normalize_base_url(&value)?);
            }
        }

        match patch.token {
            PatchValue::Unchanged => {}
            PatchValue::Clear => {
                bearer_token_secret = None;
            }
            PatchValue::Set(value) => {
                bearer_token_secret = Some(normalize_secret(&value)?);
            }
        }

        let row = sqlx::query(
            r#"
            INSERT INTO studio_connection_settings (
                singleton,
                base_url,
                bearer_token_secret
            )
            VALUES (true, $1, $2)
            ON CONFLICT (singleton) DO UPDATE SET
                base_url = EXCLUDED.base_url,
                bearer_token_secret = EXCLUDED.bearer_token_secret,
                updated_at = now()
            RETURNING base_url, bearer_token_secret, updated_at
            "#,
        )
        .bind(base_url)
        .bind(bearer_token_secret)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        studio_connection_from_row(&row)
    }
}

#[async_trait]
impl AdminGatewayAuthSettingsStore for PostgresStore {
    async fn gateway_auth_settings(&self) -> GatewayResult<Option<StoredGatewayAuthSettings>> {
        sqlx::query(
            r#"
            SELECT
                unverified_bearer_enabled,
                entra_enabled,
                tenant_id,
                audience,
                issuer,
                oidc_discovery_url,
                required_scope,
                required_role,
                allowed_groups,
                accepted_algorithms,
                relayna_key_header,
                jwks_cache_ttl_seconds,
                clock_skew_seconds,
                apigee_trusted_header_enabled,
                apigee_trusted_header_secret,
                updated_at
            FROM gateway_auth_settings
            WHERE singleton = true
            "#,
        )
        .fetch_optional(&self.pool)
        .await
        .map(|row| {
            row.map(|row| gateway_auth_settings_from_row(&row))
                .transpose()
        })
        .map_err(|_| GatewayError::StoreUnavailable)?
    }

    async fn patch_gateway_auth_settings(
        &self,
        patch: GatewayAuthSettingsPatchRequest,
    ) -> GatewayResult<StoredGatewayAuthSettings> {
        let current = self.gateway_auth_settings().await?.unwrap_or_default();
        let next = current.apply_patch(patch)?;

        let row = sqlx::query(
            r#"
            INSERT INTO gateway_auth_settings (
                singleton,
                unverified_bearer_enabled,
                entra_enabled,
                tenant_id,
                audience,
                issuer,
                oidc_discovery_url,
                required_scope,
                required_role,
                allowed_groups,
                accepted_algorithms,
                relayna_key_header,
                jwks_cache_ttl_seconds,
                clock_skew_seconds,
                apigee_trusted_header_enabled,
                apigee_trusted_header_secret
            )
            VALUES (true, $15, $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
            ON CONFLICT (singleton) DO UPDATE SET
                unverified_bearer_enabled = EXCLUDED.unverified_bearer_enabled,
                entra_enabled = EXCLUDED.entra_enabled,
                tenant_id = EXCLUDED.tenant_id,
                audience = EXCLUDED.audience,
                issuer = EXCLUDED.issuer,
                oidc_discovery_url = EXCLUDED.oidc_discovery_url,
                required_scope = EXCLUDED.required_scope,
                required_role = EXCLUDED.required_role,
                allowed_groups = EXCLUDED.allowed_groups,
                accepted_algorithms = EXCLUDED.accepted_algorithms,
                relayna_key_header = EXCLUDED.relayna_key_header,
                jwks_cache_ttl_seconds = EXCLUDED.jwks_cache_ttl_seconds,
                clock_skew_seconds = EXCLUDED.clock_skew_seconds,
                apigee_trusted_header_enabled = EXCLUDED.apigee_trusted_header_enabled,
                apigee_trusted_header_secret = EXCLUDED.apigee_trusted_header_secret,
                updated_at = now()
            RETURNING
                unverified_bearer_enabled,
                entra_enabled,
                tenant_id,
                audience,
                issuer,
                oidc_discovery_url,
                required_scope,
                required_role,
                allowed_groups,
                accepted_algorithms,
                relayna_key_header,
                jwks_cache_ttl_seconds,
                clock_skew_seconds,
                apigee_trusted_header_enabled,
                apigee_trusted_header_secret,
                updated_at
            "#,
        )
        .bind(next.entra_enabled)
        .bind(next.tenant_id)
        .bind(next.audience)
        .bind(next.issuer)
        .bind(next.oidc_discovery_url)
        .bind(next.required_scope)
        .bind(next.required_role)
        .bind(next.allowed_groups)
        .bind(next.accepted_algorithms)
        .bind(next.relayna_key_header)
        .bind(next.jwks_cache_ttl_seconds)
        .bind(next.clock_skew_seconds)
        .bind(next.apigee_trusted_header_enabled)
        .bind(next.apigee_trusted_header_secret)
        .bind(next.unverified_bearer_enabled)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        gateway_auth_settings_from_row(&row)
    }
}

#[async_trait]
impl AdminServiceStore for PostgresStore {
    async fn create_service(
        &self,
        request: ServiceCreateRequest,
    ) -> GatewayResult<ServiceResponse> {
        request.validate()?;
        if let Some(binding) = &request.foundry {
            if !self
                .get_provider_config(binding.provider_id())
                .await?
                .is_some_and(|provider| {
                    provider.provider
                        == gateway_core::provider_configs::ProviderConfigKind::AzureFoundry
                })
            {
                return Err(GatewayError::InvalidFoundryConfiguration);
            }
        }
        let route_pattern = request
            .route_pattern
            .clone()
            .or_else(|| default_route_pattern(&request.name))
            .unwrap_or_else(|| format!("/services/{}/*", request.name));
        let sync_status = if request.studio_service_id.is_some() {
            service_sync_status_for_runtime(
                request.upstream_base_url.as_deref(),
                request.credential.as_deref(),
                ServiceSyncStatus::Synced,
            )
        } else {
            ServiceSyncStatus::Local
        };

        sqlx::query(
            r#"
            INSERT INTO service_registrations (
                name,
                project_id,
                studio_service_id,
                route_pattern,
                upstream_base_url,
                health_check_path,
                health_check_method,
                enabled,
                allowed_methods,
                timeout_ms,
                max_body_bytes,
                cost_mode,
                estimated_cost_usd,
                pricing_rules,
                openapi_source_path,
                openapi_endpoints,
                endpoint_pricing_rules,
                credential_secret,
                fallback_services,
                source,
                sync_status,
                last_synced_at,
                disabled_at,
                access,
                foundry
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, CASE WHEN $3 IS NULL THEN NULL ELSE now() END, CASE WHEN $8 THEN NULL ELSE now() END, $22, $23)
            "#,
        )
        .bind(&request.name)
        .bind(request.project_id)
        .bind(&request.studio_service_id)
        .bind(&route_pattern)
        .bind(&request.upstream_base_url)
        .bind(&request.health_check_path)
        .bind(&request.health_check_method)
        .bind(request.enabled)
        .bind(&request.allowed_methods)
        .bind(request.timeout_ms)
        .bind(request.effective_max_body_bytes())
        .bind(service_cost_mode_str(request.cost_mode))
        .bind(request.estimated_cost_usd)
        .bind(Json(request.pricing_rules))
        .bind(&request.openapi_source_path)
        .bind(Json(request.openapi_endpoints))
        .bind(Json(request.endpoint_pricing_rules))
        .bind(&request.credential)
        .bind(&request.fallback_services)
        .bind(if request.studio_service_id.is_some() { "studio" } else { "gateway" })
        .bind(service_sync_status_str(sync_status))
        .bind(Json(&request.access))
        .bind(request.foundry.as_ref().map(Json))
        .execute(&self.pool)
        .await
        .map_err(|error| {
            if matches!(error.as_database_error().and_then(|e| e.code()).as_deref(), Some("40001" | "22023")) {
                profile_write_error(error)
            } else if is_unique_violation(&error) {
                GatewayError::DuplicateService
            } else if is_foreign_key_violation(&error) {
                GatewayError::MissingProject
            } else {
                GatewayError::StoreUnavailable
            }
        })?;

        self.get_service(&request.name)
            .await?
            .ok_or(GatewayError::StoreUnavailable)
    }

    async fn list_services(&self) -> GatewayResult<Vec<ServiceResponse>> {
        sqlx::query("SELECT * FROM effective_service_registrations ORDER BY name ASC")
            .fetch_all(&self.pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(|row| service_registration_from_row(&row).map(|row| row.to_response()))
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(|_| GatewayError::StoreUnavailable)?
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn get_service(&self, name: &str) -> GatewayResult<Option<ServiceResponse>> {
        self.service_registration(name)
            .await
            .map(|registration| registration.map(|registration| registration.to_response()))
    }

    async fn patch_service(
        &self,
        name: &str,
        patch: ServicePatchRequest,
    ) -> GatewayResult<Option<ServiceResponse>> {
        gateway_core::validate_service_name(name)?;
        patch.validate()?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        // Serialize route edits with provider registration before taking the transaction snapshot.
        sqlx::query("LOCK TABLE service_registrations IN ROW EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let Some(row) =
            sqlx::query("SELECT * FROM service_registrations WHERE name = $1 FOR UPDATE")
                .bind(name)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|_| GatewayError::StoreUnavailable)?
        else {
            return Ok(None);
        };
        if row
            .try_get::<Option<Uuid>, _>("provider_config_id")
            .map_err(|_| GatewayError::StoreUnavailable)?
            .is_some()
        {
            return Err(GatewayError::ProviderManagedService);
        }
        let mut registration =
            service_registration_from_row(&row).map_err(|_| GatewayError::StoreUnavailable)?;
        let before = registration.clone();
        let reprice_existing_usage = patch.reprice_existing_usage;

        if let Some(studio_service_id) = patch.studio_service_id {
            registration.studio_service_id = studio_service_id;
            registration.source = if registration.studio_service_id.is_some() {
                ServiceSource::Studio
            } else {
                ServiceSource::Gateway
            };
        }
        if let Some(project_id) = patch.project_id {
            registration.project_id = project_id;
        }
        if let Some(route_pattern) = patch.route_pattern {
            registration.route_pattern = route_pattern;
        }
        if let Some(upstream_base_url) = patch.upstream_base_url {
            registration.upstream_base_url = upstream_base_url;
        }
        if let Some(health_check_path) = patch.health_check_path {
            registration.health_check_path = health_check_path;
        }
        if let Some(health_check_method) = patch.health_check_method {
            registration.health_check_method = health_check_method;
        }
        if let Some(enabled) = patch.enabled {
            registration.enabled = enabled;
            registration.disabled_at = None;
        }
        if let Some(allowed_methods) = patch.allowed_methods {
            registration.allowed_methods = allowed_methods;
        }
        if let Some(credential) = patch.credential {
            registration.credential_secret = credential;
        }
        if let Some(timeout_ms) = patch.timeout_ms {
            registration.timeout_ms = timeout_ms;
        }
        if let Some(max_body_bytes) = patch.max_body_bytes {
            registration.max_body_bytes = max_body_bytes;
        }
        if let Some(cost_mode) = patch.cost_mode {
            registration.cost_mode = cost_mode;
        }
        if let Some(estimated_cost_usd) = patch.estimated_cost_usd {
            registration.estimated_cost_usd = estimated_cost_usd;
        }
        if let Some(mut access) = patch.access {
            // Preserve opt-ins omitted by older clients editing identity. Disabling
            // task mode also clears its conversation contract.
            // An old client must not silently remove task ownership on a live origin.
            if registration.enabled
                && registration.access.relayna_bridge.is_some()
                && access.relayna_bridge.is_none()
            {
                return Err(GatewayError::InvalidServicePayload);
            }
            access.relayna_tasks = access.relayna_tasks.or(registration.access.relayna_tasks);
            if access.is_task_service() {
                access.relayna_conversation = access
                    .relayna_conversation
                    .or(registration.access.relayna_conversation);
            }
            registration.access = access;
        }
        registration.access.validate(&registration.route_pattern)?;
        registration.validate_cost()?;
        if let Some(pricing_rules) = patch.pricing_rules {
            registration.pricing_rules = pricing_rules;
        }
        registration.validate_pricing_rules()?;
        if let Some(openapi_source_path) = patch.openapi_source_path {
            registration.openapi_source_path = openapi_source_path;
        }
        if let Some(openapi_schema_hash) = patch.openapi_schema_hash {
            registration.openapi_schema_hash = openapi_schema_hash;
        }
        if let Some(openapi_synced_at) = patch.openapi_synced_at {
            registration.openapi_synced_at = openapi_synced_at;
        }
        if let Some(openapi_endpoints) = patch.openapi_endpoints {
            registration.openapi_endpoints = openapi_endpoints;
        }
        if let Some(endpoint_pricing_rules) = patch.endpoint_pricing_rules {
            registration.endpoint_pricing_rules = endpoint_pricing_rules;
        }
        registration.validate_openapi_configuration()?;
        if let Some(fallback_services) = patch.fallback_services {
            registration.fallback_services = fallback_services;
        }
        if let Some(binding) = patch.foundry {
            registration.foundry = binding;
        }
        registration.validate_foundry()?;
        if let Some(binding) = &registration.foundry {
            let provider = sqlx::query_scalar::<_, String>(
                "SELECT provider FROM provider_configs WHERE id = $1",
            )
            .bind(binding.provider_id())
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
            if provider.as_deref() != Some("azure-foundry") {
                return Err(GatewayError::InvalidFoundryConfiguration);
            }
        }
        registration.sync_status = patch.sync_status.unwrap_or_else(|| {
            if registration.source == ServiceSource::Studio {
                service_sync_status_for_runtime(
                    registration.upstream_base_url.as_deref(),
                    registration.credential_secret.as_deref(),
                    ServiceSyncStatus::Synced,
                )
            } else {
                ServiceSyncStatus::Local
            }
        });

        let saved = sqlx::query(
            r#"
            UPDATE service_registrations
            SET
                studio_service_id = $2,
                project_id = $3,
                route_pattern = $4,
                upstream_base_url = $5,
                health_check_path = $6,
                health_check_method = $7,
                enabled = $8,
                allowed_methods = $9,
                timeout_ms = $10,
                max_body_bytes = $11,
                cost_mode = $12,
                estimated_cost_usd = $13,
                pricing_rules = $14,
                openapi_source_path = $15,
                openapi_schema_hash = $16,
                openapi_synced_at = $17,
                openapi_endpoints = $18,
                endpoint_pricing_rules = $19,
                credential_secret = $20,
                fallback_services = $21,
                source = $22,
                sync_status = $23,
                access = $24,
                foundry = $25,
                disabled_at = CASE WHEN $8 THEN NULL ELSE COALESCE(disabled_at, now()) END,
                updated_at = now()
            WHERE name = $1
            RETURNING *
            "#,
        )
        .bind(name)
        .bind(&registration.studio_service_id)
        .bind(registration.project_id)
        .bind(&registration.route_pattern)
        .bind(&registration.upstream_base_url)
        .bind(&registration.health_check_path)
        .bind(&registration.health_check_method)
        .bind(registration.enabled)
        .bind(&registration.allowed_methods)
        .bind(registration.timeout_ms)
        .bind(registration.max_body_bytes)
        .bind(service_cost_mode_str(registration.cost_mode))
        .bind(registration.estimated_cost_usd)
        .bind(Json(registration.pricing_rules.clone()))
        .bind(&registration.openapi_source_path)
        .bind(&registration.openapi_schema_hash)
        .bind(registration.openapi_synced_at)
        .bind(Json(registration.openapi_endpoints.clone()))
        .bind(Json(registration.endpoint_pricing_rules.clone()))
        .bind(&registration.credential_secret)
        .bind(&registration.fallback_services)
        .bind(service_source_str(registration.source))
        .bind(service_sync_status_str(registration.sync_status))
        .bind(Json(&registration.access))
        .bind(registration.foundry.as_ref().map(Json))
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| {
            if matches!(
                error.as_database_error().and_then(|e| e.code()).as_deref(),
                Some("40001" | "22023")
            ) {
                profile_write_error(error)
            } else if is_unique_violation(&error) {
                GatewayError::DuplicateService
            } else if error.as_database_error().and_then(|e| e.constraint())
                == Some("pinned_deployment")
            {
                GatewayError::ProviderConfigInUse
            } else if is_foreign_key_violation(&error) {
                GatewayError::MissingProject
            } else {
                GatewayError::StoreUnavailable
            }
        })?;

        let mut response = service_registration_from_row(&saved)
            .map_err(|_| GatewayError::StoreUnavailable)?
            .to_response();
        if reprice_existing_usage {
            response.historical_usage_repricing =
                Some(reprice_service_usage_in_tx(&mut tx, &before, &registration).await?);
        }
        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(Some(response))
    }

    async fn delete_service(&self, name: &str) -> GatewayResult<bool> {
        gateway_core::validate_service_name(name)?;
        let result = sqlx::query(
            "DELETE FROM service_registrations WHERE name = $1 AND provider_config_id IS NULL",
        )
        .bind(name)
        .execute(&self.pool)
        .await
        .map(|result| result.rows_affected() > 0)
        .map_err(|e| {
            if is_foreign_key_violation(&e) {
                GatewayError::ProviderConfigInUse
            } else {
                GatewayError::StoreUnavailable
            }
        })?;
        if !result
            && self
                .get_service(name)
                .await?
                .is_some_and(|service| service.provider_config_id.is_some())
        {
            return Err(GatewayError::ProviderManagedService);
        }
        Ok(result)
    }

    async fn set_service_enabled(
        &self,
        name: &str,
        enabled: bool,
    ) -> GatewayResult<Option<ServiceResponse>> {
        gateway_core::validate_service_name(name)?;
        let rows = sqlx::query(
            r#"
            UPDATE service_registrations
            SET enabled = $2,
                disabled_at = CASE WHEN $2 THEN NULL ELSE COALESCE(disabled_at, now()) END,
                updated_at = now()
            WHERE name = $1 AND provider_config_id IS NULL
            "#,
        )
        .bind(name)
        .bind(enabled)
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .rows_affected();

        let service = self.get_service(name).await?;
        if rows == 0
            && service
                .as_ref()
                .is_some_and(|service| service.provider_config_id.is_some())
        {
            return Err(GatewayError::ProviderManagedService);
        }
        Ok(service.filter(|_| rows > 0))
    }

    async fn import_studio_service(
        &self,
        request: StudioServiceImportRequest,
    ) -> GatewayResult<ServiceResponse> {
        self.upsert_studio_service(request).await
    }

    async fn sync_studio_service(
        &self,
        request: StudioServiceImportRequest,
    ) -> GatewayResult<ServiceResponse> {
        self.upsert_studio_service(request).await
    }

    async fn service_sync_status(
        &self,
        name: &str,
    ) -> GatewayResult<Option<ServiceSyncStatusResponse>> {
        self.service_registration(name).await.map(|registration| {
            registration.map(|registration| registration.sync_status_response())
        })
    }
}

#[async_trait]
impl ServiceRegistryLookup for PostgresStore {
    async fn service_registration(&self, name: &str) -> GatewayResult<Option<ServiceRegistration>> {
        gateway_core::validate_service_name(name)?;
        sqlx::query("SELECT * FROM effective_service_registrations WHERE name = $1")
            .bind(name)
            .fetch_optional(&self.pool)
            .await
            .map(|row| {
                row.map(|row| service_registration_from_row(&row))
                    .transpose()
            })
            .map_err(|_| GatewayError::StoreUnavailable)?
            .map_err(|_| GatewayError::StoreUnavailable)
    }
}

#[async_trait]
impl ServiceRouteLookup for PostgresStore {
    async fn service_registration_for_route(
        &self,
        method: &http::Method,
        path: &str,
    ) -> GatewayResult<Option<ServiceRegistration>> {
        let rows =
            sqlx::query("SELECT * FROM effective_service_registrations ORDER BY provider_config_id IS NOT NULL DESC, length(route_pattern) DESC")
                .fetch_all(&self.pool)
                .await
                .map_err(|_| GatewayError::StoreUnavailable)?;

        rows.into_iter()
            .map(|row| service_registration_from_row(&row))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| GatewayError::StoreUnavailable)
            .map(|services| {
                services.into_iter().find(|service| {
                    route_pattern_matches(&service.route_pattern, path)
                        && (service.provider_binding.is_some()
                            || service
                                .allowed_methods
                                .iter()
                                .any(|allowed| allowed.eq_ignore_ascii_case(method.as_str())))
                })
            })
    }
}

#[async_trait]
impl UsageQueryStore for PostgresStore {
    async fn customer_usage_snapshot(&self) -> GatewayResult<String> {
        sqlx::query_scalar("SELECT pg_current_snapshot()::text")
            .fetch_one(&self.usage_pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn customer_usage_page(
        &self,
        filter: &CustomerUsageFilter,
        after: Option<&str>,
        limit: i64,
        snapshot: Option<&str>,
    ) -> GatewayResult<Vec<CustomerUsageRow>> {
        let mut query = QueryBuilder::<Postgres>::new(
            "SELECT customer_id, count(*), sum(total_tokens)::bigint,
             sum(estimated_cost)::double precision, count(estimated_cost)
             FROM usage_events u WHERE customer_id IS NOT NULL AND created_at >= ",
        );
        query.push_bind(filter.from).push(" AND created_at < ");
        query.push_bind(filter.to).push(" AND project_id ");
        if let Some(project_id) = filter.project_id {
            query.push("= ").push_bind(project_id);
        } else {
            query.push("IS NULL");
        }
        if let Some(key_id) = filter.key_id {
            query.push(" AND key_id = ").push_bind(key_id);
        }
        if let Some(customer_id) = &filter.customer_id {
            query.push(" AND customer_id = ").push_bind(customer_id);
        }
        if let Some(after) = after {
            query.push(" AND customer_id > ").push_bind(after);
        }
        if let Some(snapshot) = snapshot {
            append_usage_snapshot(&mut query, snapshot, "u");
        }
        query
            .push(" GROUP BY customer_id ORDER BY customer_id LIMIT ")
            .push_bind(limit.clamp(1, 101));
        query
            .build_query_as::<(String, i64, Option<i64>, Option<f64>, i64)>()
            .fetch_all(&self.usage_pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(
                        |(
                            customer_id,
                            requests,
                            total_tokens,
                            recorded_cost_usd,
                            requests_with_cost,
                        )| CustomerUsageRow {
                            customer_id,
                            requests,
                            total_tokens,
                            recorded_cost_usd,
                            requests_with_cost,
                        },
                    )
                    .collect()
            })
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn usage_summary(&self, query: UsageQuery) -> GatewayResult<UsageSummary> {
        let mut builder = QueryBuilder::<Postgres>::new(
            r#"
            SELECT
                COUNT(*)::bigint,
                COUNT(*) FILTER (WHERE status = 'success')::bigint,
                COUNT(*) FILTER (WHERE status = 'failure')::bigint,
                COALESCE(SUM(input_tokens), 0)::bigint,
                COALESCE(SUM(output_tokens), 0)::bigint,
                COALESCE(SUM(total_tokens), 0)::bigint,
                COALESCE(SUM(estimated_cost), 0)::double precision,
                COALESCE(SUM(latency_ms), 0)::bigint,
                percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms)::double precision,
                COALESCE(SUM(fallback_count), 0)::bigint,
                COUNT(*) FILTER (WHERE status_code = 403)::bigint,
                COUNT(*) FILTER (WHERE status_code = 429)::bigint,
                COUNT(*) FILTER (WHERE status_code = 402)::bigint,
                COUNT(*) FILTER (WHERE estimated_cost >=
            "#,
        );
        if let Some(min_cost_usd) = query.min_cost_usd {
            builder.push_bind(min_cost_usd.max(0.0));
        } else {
            // Keep the fixed default numeric: a float8 parameter converts each
            // numeric(20,8) cost to float8. At 1.0 its eight-decimal precision
            // gives the same comparison without that per-event conversion.
            builder.push("1.0");
        }
        builder.push(")::bigint FROM usage_events");
        append_usage_filters(&mut builder, &query);
        if let Some(cursor) = query.cursor.as_deref().filter(|value| *value != "start") {
            append_usage_snapshot(
                &mut builder,
                &UsageCursor::decode(cursor)?.snapshot,
                "usage_events",
            );
        }
        let mut summary = builder
            .build_query_as::<(
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                Option<f64>,
                i64,
                Option<f64>,
                i64,
                i64,
                i64,
                i64,
                i64,
            )>()
            .fetch_one(&self.usage_pool)
            .await
            .map(
                |(
                    requests,
                    successes,
                    failures,
                    input,
                    output,
                    tokens,
                    cost,
                    latency,
                    p95,
                    fallbacks,
                    policy,
                    rate,
                    budget,
                    expensive,
                )| {
                    let mut summary = summary_from_row((
                        requests, successes, failures, input, output, tokens, cost, latency, p95,
                        fallbacks,
                    ));
                    summary.policy_denial_count = policy;
                    summary.rate_limit_denial_count = rate;
                    summary.budget_denial_count = budget;
                    summary.expensive_request_count = expensive;
                    summary
                },
            )
            .map_err(|_| GatewayError::StoreUnavailable)?;
        enrich_usage_summary(&self.usage_pool, &query, &mut summary).await?;
        Ok(summary)
    }

    async fn usage_timeseries(
        &self,
        query: UsageQuery,
    ) -> GatewayResult<Vec<UsageTimeseriesPoint>> {
        usage_timeseries_page(&self.usage_pool, query)
            .await
            .map(|page| page.rows)
    }

    async fn usage_breakdown(
        &self,
        query: UsageQuery,
        dimension: UsageBreakdownDimension,
    ) -> GatewayResult<Vec<UsageBreakdown>> {
        let (column, endpoint_only) = match dimension {
            UsageBreakdownDimension::Key => ("key_id::text", false),
            UsageBreakdownDimension::Project => {
                ("COALESCE(project_id::text, 'individual')", false)
            }
            UsageBreakdownDimension::Model => ("COALESCE(model, 'unknown')", false),
            UsageBreakdownDimension::Provider => ("provider", false),
            UsageBreakdownDimension::Service => ("COALESCE(service_name, 'none')", false),
            UsageBreakdownDimension::Endpoint => (
                "CONCAT(COALESCE(http_method, 'UNKNOWN'), ' ', COALESCE(endpoint_template, endpoint_path))",
                true,
            ),
            UsageBreakdownDimension::Task => ("COALESCE(task_id, 'none')", false),
        };
        let mut builder = QueryBuilder::<Postgres>::new("SELECT ");
        builder.push(column);
        builder.push(
            r#" AS name,
                COUNT(*)::bigint AS request_count,
                COUNT(*) FILTER (WHERE status = 'success')::bigint AS success_count,
                COUNT(*) FILTER (WHERE status = 'failure')::bigint AS failure_count,
                COALESCE(SUM(input_tokens), 0)::bigint AS input_tokens,
                COALESCE(SUM(output_tokens), 0)::bigint AS output_tokens,
                COALESCE(SUM(total_tokens), 0)::bigint AS total_tokens,
                COALESCE(SUM(estimated_cost), 0)::double precision AS estimated_cost_usd,
                COALESCE(SUM(latency_ms), 0)::bigint AS total_latency_ms,
                percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms)::double precision AS p95_latency_ms,
                COALESCE(SUM(fallback_count), 0)::bigint AS fallback_count
            FROM usage_events
            "#,
        );
        append_usage_filters(&mut builder, &query);
        if endpoint_only {
            builder.push(" AND endpoint_path IS NOT NULL");
        }
        builder.push(" GROUP BY name ORDER BY ");
        builder.push(usage_breakdown_sort_column(query.sort_by.as_deref()));
        builder.push(if usage_sort_desc(query.sort_order.as_deref()) {
            " DESC, name ASC"
        } else {
            " ASC, name ASC"
        });
        builder.push(" LIMIT ");
        builder.push_bind(query.breakdown_limit.unwrap_or(20).clamp(1, 500));
        builder.push(" OFFSET ");
        builder.push_bind(query.breakdown_offset.unwrap_or_default().max(0));

        builder
            .build_query_as::<(
                String,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                Option<f64>,
                i64,
                Option<f64>,
                i64,
            )>()
            .fetch_all(&self.usage_pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(
                        |(
                            name,
                            request_count,
                            success_count,
                            failure_count,
                            input_tokens,
                            output_tokens,
                            total_tokens,
                            estimated_cost_usd,
                            total_latency_ms,
                            p95_latency_ms,
                            fallback_count,
                        )| UsageBreakdown {
                            name,
                            summary: UsageSummary {
                                request_count,
                                success_count,
                                failure_count,
                                input_tokens,
                                output_tokens,
                                total_tokens,
                                estimated_cost_usd,
                                total_latency_ms,
                                average_latency_ms: average_latency_ms(
                                    request_count,
                                    total_latency_ms,
                                ),
                                p95_latency_ms,
                                fallback_count,
                                fallback_rate: fallback_rate(request_count, fallback_count),
                                ..UsageSummary::default()
                            },
                        },
                    )
                    .collect()
            })
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn usage_export(&self, query: UsageQuery) -> GatewayResult<UsageExport> {
        let summary = self.usage_summary(query.clone()).await?;
        let rows = self.usage_export_page(query).await?.rows;
        Ok(UsageExport { summary, rows })
    }

    async fn usage_export_page(&self, query: UsageQuery) -> GatewayResult<UsageEventsPage> {
        usage_rows_page(&self.usage_pool, query, true).await
    }

    async fn usage_section(
        &self,
        mut query: UsageQuery,
        section: gateway_core::observability::UsageSectionKind,
    ) -> GatewayResult<gateway_core::observability::UsageSection> {
        use gateway_core::observability::{UsageSection, UsageSectionKind};
        match section {
            UsageSectionKind::Timeseries => {
                query.timeseries_limit = Some(query.timeseries_limit.unwrap_or(50));
                let page = usage_timeseries_page(&self.usage_pool, query).await?;
                Ok(UsageSection::Timeseries {
                    rows: page.rows,
                    page: page.page,
                })
            }
            UsageSectionKind::ServiceTimeseries => {
                query.service_timeseries_limit = Some(query.service_timeseries_limit.unwrap_or(50));
                let page = usage_service_timeseries(&self.usage_pool, query).await?;
                Ok(UsageSection::ServiceTimeseries {
                    rows: page.rows,
                    page: page.page,
                })
            }
            UsageSectionKind::ProjectKeyServices => Ok(UsageSection::ProjectKeyServices {
                rows: usage_project_key_services(&self.usage_pool, &query).await?,
            }),
            UsageSectionKind::UnusedKeys => Ok(UsageSection::UnusedKeys {
                rows: self.unused_keys(query).await?,
            }),
            _ => {
                let dimension = match section {
                    UsageSectionKind::Projects => UsageBreakdownDimension::Project,
                    UsageSectionKind::Keys => UsageBreakdownDimension::Key,
                    UsageSectionKind::Services => UsageBreakdownDimension::Service,
                    UsageSectionKind::Endpoints => UsageBreakdownDimension::Endpoint,
                    UsageSectionKind::Providers => UsageBreakdownDimension::Provider,
                    UsageSectionKind::Models => UsageBreakdownDimension::Model,
                    UsageSectionKind::Tasks => UsageBreakdownDimension::Task,
                    _ => unreachable!("non-breakdown sections handled above"),
                };
                Ok(UsageSection::Breakdown {
                    rows: self.usage_breakdown(query, dimension).await?,
                })
            }
        }
    }

    async fn usage_dashboard(&self, query: UsageQuery) -> GatewayResult<UsageDashboard> {
        let timeseries = usage_timeseries_page(&self.usage_pool, query.clone()).await?;
        let service_timeseries = usage_service_timeseries(&self.usage_pool, query.clone()).await?;
        Ok(UsageDashboard {
            summary: self.usage_summary(query.clone()).await?,
            breakdowns: UsageDashboardBreakdowns {
                projects: self
                    .usage_breakdown(query.clone(), UsageBreakdownDimension::Project)
                    .await?,
                keys: self
                    .usage_breakdown(query.clone(), UsageBreakdownDimension::Key)
                    .await?,
                services: self
                    .usage_breakdown(query.clone(), UsageBreakdownDimension::Service)
                    .await?,
                project_key_services: usage_project_key_services(&self.usage_pool, &query).await?,
                endpoints: self
                    .usage_breakdown(query.clone(), UsageBreakdownDimension::Endpoint)
                    .await?,
                providers: self
                    .usage_breakdown(query.clone(), UsageBreakdownDimension::Provider)
                    .await?,
                models: self
                    .usage_breakdown(query.clone(), UsageBreakdownDimension::Model)
                    .await?,
                tasks: self
                    .usage_breakdown(query.clone(), UsageBreakdownDimension::Task)
                    .await?,
            },
            timeseries: timeseries.rows,
            service_timeseries: service_timeseries.rows,
            timeseries_page: timeseries.page,
            service_timeseries_page: service_timeseries.page,
            unused_keys: self.unused_keys(query).await?,
        })
    }

    async fn usage_events(&self, query: UsageQuery) -> GatewayResult<UsageEventsPage> {
        usage_rows_page(&self.usage_pool, query, false).await
    }

    async fn usage_status_codes(&self, query: UsageQuery) -> GatewayResult<Vec<i32>> {
        let mut builder =
            QueryBuilder::<Postgres>::new("SELECT DISTINCT status_code FROM usage_events");
        append_usage_filters(&mut builder, &query);
        builder.push(" ORDER BY status_code ASC");
        builder
            .build_query_scalar::<i32>()
            .fetch_all(&self.usage_pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn usage_version_transitions(
        &self,
        query: UsageQuery,
    ) -> GatewayResult<Vec<UsageVersionTransition>> {
        let mut builder = QueryBuilder::<Postgres>::new(
            r#"
            WITH scoped AS (
                SELECT
                    service_version,
                    created_at,
                    request_id,
                    lag(service_version) OVER (ORDER BY created_at ASC, request_id ASC) AS previous_version
                FROM usage_events
            "#,
        );
        append_usage_filters(&mut builder, &query);
        builder.push(
            r#"
                AND service_version IS NOT NULL
            )
            SELECT service_version, first_observed_at
            FROM (
                SELECT service_version, created_at AS first_observed_at, request_id
                FROM scoped
                WHERE previous_version IS NULL OR previous_version IS DISTINCT FROM service_version
                ORDER BY first_observed_at DESC, request_id DESC
                LIMIT
            "#,
        );
        builder.push_bind(MAX_USAGE_VERSION_TRANSITIONS);
        builder.push(
            r#"
            ) AS recent_transitions
            ORDER BY first_observed_at ASC, request_id ASC
            "#,
        );
        builder
            .build_query_as::<(String, chrono::DateTime<chrono::Utc>)>()
            .fetch_all(&self.usage_pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(
                        |(service_version, first_observed_at)| UsageVersionTransition {
                            service_version,
                            first_observed_at,
                        },
                    )
                    .collect()
            })
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn usage_filter_values(
        &self,
        query: UsageFilterValuesQuery,
    ) -> GatewayResult<UsageFilterValues> {
        let Some(column) = usage_filter_value_column(&query.field) else {
            return Err(GatewayError::InvalidUsageQuery);
        };
        let limit = query.usage.limit.unwrap_or(50).clamp(1, 100);
        let mut builder = QueryBuilder::<Postgres>::new("SELECT DISTINCT ");
        builder.push(column);
        builder.push(" AS value FROM usage_events");
        append_usage_filters(&mut builder, &query.usage);
        builder.push(" AND ");
        builder.push(column);
        builder.push(" IS NOT NULL");
        if let Some(q) = query.q.as_deref().filter(|value| !value.is_empty()) {
            builder.push(" AND ");
            builder.push(column);
            builder.push(" ILIKE ");
            builder.push_bind(format!(
                "{}%",
                q.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            ));
        }
        builder.push(" ORDER BY value ASC LIMIT ");
        builder.push_bind(limit);
        let values = builder
            .build_query_scalar::<String>()
            .fetch_all(&self.usage_pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(UsageFilterValues {
            field: query.field,
            values,
        })
    }

    async fn provider_health(&self, query: UsageQuery) -> GatewayResult<Vec<ProviderHealth>> {
        let mut builder = QueryBuilder::<Postgres>::new(
            r#"
            SELECT
                COALESCE(service_name, provider) AS name,
                COUNT(*)::bigint,
                COUNT(*) FILTER (WHERE status = 'failure')::bigint,
                COUNT(*) FILTER (WHERE status_code = 504)::bigint,
                COALESCE(SUM(fallback_count), 0)::bigint,
                COALESCE(SUM(latency_ms), 0)::bigint
            FROM usage_events
            "#,
        );
        append_usage_filters(&mut builder, &query);
        builder.push(" GROUP BY name ORDER BY name ASC");

        builder
            .build_query_as::<(String, i64, i64, i64, i64, i64)>()
            .fetch_all(&self.usage_pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(
                        |(
                            name,
                            request_count,
                            error_count,
                            timeout_count,
                            fallback_count,
                            total_latency_ms,
                        )| ProviderHealth {
                            name,
                            request_count,
                            error_count,
                            timeout_count,
                            fallback_count,
                            total_latency_ms,
                        },
                    )
                    .collect()
            })
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn unused_keys(&self, query: UsageQuery) -> GatewayResult<Vec<UnusedKey>> {
        let mut builder = QueryBuilder::<Postgres>::new(
            r#"
            SELECT k.id, k.key_prefix, k.project_id, k.created_at, k.last_used_at
            FROM api_keys k
            WHERE k.disabled = false
              AND k.revoked_at IS NULL
              AND NOT EXISTS (
                  SELECT 1
                  FROM usage_events u
                  WHERE u.key_id = k.id
            "#,
        );
        if let Some(from) = query.from {
            builder.push(" AND u.created_at >= ");
            builder.push_bind(from);
        }
        if let Some(to) = query.to {
            builder.push(" AND u.created_at < ");
            builder.push_bind(to);
        }
        builder.push(")");
        if let Some(project_id) = query.project_id {
            builder.push(" AND k.project_id = ");
            builder.push_bind(project_id);
        }
        builder.push(" ORDER BY k.created_at ASC LIMIT ");
        builder.push_bind(query.limit.unwrap_or(100).clamp(1, 1_000));

        builder
            .build()
            .fetch_all(&self.usage_pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?
            .into_iter()
            .map(|row| {
                Ok(UnusedKey {
                    key_id: row.try_get("id")?,
                    key_prefix: row.try_get("key_prefix")?,
                    project_id: row.try_get("project_id")?,
                    created_at: row.try_get("created_at")?,
                    last_used_at: row.try_get("last_used_at")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
            .map_err(|_| GatewayError::StoreUnavailable)
    }
}

#[async_trait]
impl ProviderIntelligenceStore for PostgresStore {
    async fn list_provider_health_states(&self) -> GatewayResult<Vec<ProviderHealthState>> {
        sqlx::query(
            r#"
            SELECT
                name,
                provider,
                status,
                circuit_state,
                active_check_ok,
                passive_success_count,
                passive_failure_count,
                consecutive_failures,
                average_latency_ms,
                last_error_code,
                cooldown_until,
                checked_at,
                updated_at
            FROM provider_health_states
            ORDER BY name ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(|row| provider_health_state_from_row(&row))
                .collect::<GatewayResult<Vec<_>>>()
        })
        .map_err(|_| GatewayError::StoreUnavailable)?
    }

    async fn provider_health_check_targets(&self) -> GatewayResult<Vec<ProviderHealthCheckTarget>> {
        let mut targets = Vec::new();
        let provider_rows = sqlx::query(
            r#"
            SELECT provider, name, base_url, credential_secret
            FROM provider_configs
            WHERE enabled AND provider != 'azure-foundry'
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        for row in provider_rows {
            let provider: String = row
                .try_get("provider")
                .map_err(|_| GatewayError::StoreUnavailable)?;
            targets.push(ProviderHealthCheckTarget {
                name: row
                    .try_get("name")
                    .map_err(|_| GatewayError::StoreUnavailable)?,
                provider: match parse_provider_config_kind(&provider)? {
                    gateway_core::ProviderConfigKind::LiteLlm => Provider::LiteLlm,
                    gateway_core::ProviderConfigKind::OpenAiCompatible => {
                        Provider::OpenAiCompatible
                    }
                    gateway_core::ProviderConfigKind::Anthropic => Provider::Anthropic,
                    gateway_core::ProviderConfigKind::InternalService
                    | gateway_core::ProviderConfigKind::AzureFoundry
                    | gateway_core::ProviderConfigKind::Vllm
                    | gateway_core::ProviderConfigKind::Sglang
                    | gateway_core::ProviderConfigKind::Ollama => Provider::InternalService,
                },
                base_url: row.try_get("base_url").ok(),
                health_check_path: None,
                health_check_method: "GET".to_owned(),
                credential: row.try_get("credential_secret").ok().flatten(),
            });
        }

        let service_rows = sqlx::query(
            r#"
            SELECT name, upstream_base_url, health_check_path, health_check_method, credential_secret
            FROM service_registrations
            WHERE enabled AND upstream_base_url IS NOT NULL
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        for row in service_rows {
            targets.push(ProviderHealthCheckTarget {
                name: row
                    .try_get("name")
                    .map_err(|_| GatewayError::StoreUnavailable)?,
                provider: Provider::InternalService,
                base_url: row.try_get("upstream_base_url").ok().flatten(),
                health_check_path: row.try_get("health_check_path").ok().flatten(),
                health_check_method: row
                    .try_get("health_check_method")
                    .unwrap_or_else(|_| "GET".to_owned()),
                credential: row.try_get("credential_secret").ok().flatten(),
            });
        }

        Ok(targets)
    }

    async fn upsert_provider_health_state(
        &self,
        state: ProviderHealthState,
    ) -> GatewayResult<ProviderHealthState> {
        let row = sqlx::query(
            r#"
            INSERT INTO provider_health_states (
                name,
                provider,
                status,
                circuit_state,
                active_check_ok,
                passive_success_count,
                passive_failure_count,
                consecutive_failures,
                average_latency_ms,
                last_error_code,
                cooldown_until,
                checked_at,
                updated_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now())
            ON CONFLICT (provider, name) DO UPDATE SET
                provider = EXCLUDED.provider,
                status = EXCLUDED.status,
                circuit_state = EXCLUDED.circuit_state,
                active_check_ok = EXCLUDED.active_check_ok,
                passive_success_count = EXCLUDED.passive_success_count,
                passive_failure_count = EXCLUDED.passive_failure_count,
                consecutive_failures = EXCLUDED.consecutive_failures,
                average_latency_ms = EXCLUDED.average_latency_ms,
                last_error_code = EXCLUDED.last_error_code,
                cooldown_until = EXCLUDED.cooldown_until,
                checked_at = EXCLUDED.checked_at,
                updated_at = now()
            RETURNING
                name,
                provider,
                status,
                circuit_state,
                active_check_ok,
                passive_success_count,
                passive_failure_count,
                consecutive_failures,
                average_latency_ms,
                last_error_code,
                cooldown_until,
                checked_at,
                updated_at
            "#,
        )
        .bind(&state.name)
        .bind(provider_str(state.provider))
        .bind(provider_health_status_str(state.status))
        .bind(circuit_state_str(state.circuit_state))
        .bind(state.active_check_ok)
        .bind(state.passive_success_count)
        .bind(state.passive_failure_count)
        .bind(state.consecutive_failures)
        .bind(state.average_latency_ms)
        .bind(&state.last_error_code)
        .bind(state.cooldown_until)
        .bind(state.checked_at)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        provider_health_state_from_row(&row)
    }

    async fn get_debug_bundle(&self, request_id: &str) -> GatewayResult<Option<DebugBundle>> {
        sqlx::query(
            r#"
            SELECT
                request_id,
                project_id,
                route,
                provider,
                service_name,
                trace_id,
                policy_trace,
                guardrail_trace,
                selection_trace,
                fallback_history,
                upstream_latency_ms,
                request_hash,
                response_hash,
                redaction_version,
                created_at
            FROM request_debug_bundles
            WHERE request_id = $1
            "#,
        )
        .bind(request_id)
        .fetch_optional(&self.pool)
        .await
        .map(|row| row.map(|row| debug_bundle_from_row(&row)).transpose())
        .map_err(|_| GatewayError::StoreUnavailable)?
    }

    async fn insert_debug_bundle(&self, bundle: DebugBundle) -> GatewayResult<()> {
        sqlx::query(
            r#"
            INSERT INTO request_debug_bundles (
                request_id,
                project_id,
                route,
                provider,
                service_name,
                trace_id,
                policy_trace,
                guardrail_trace,
                selection_trace,
                fallback_history,
                upstream_latency_ms,
                request_hash,
                response_hash,
                redaction_version,
                created_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
            ON CONFLICT (request_id) DO UPDATE SET
                project_id = EXCLUDED.project_id,
                route = EXCLUDED.route,
                provider = EXCLUDED.provider,
                service_name = EXCLUDED.service_name,
                trace_id = EXCLUDED.trace_id,
                policy_trace = EXCLUDED.policy_trace,
                guardrail_trace = EXCLUDED.guardrail_trace,
                selection_trace = EXCLUDED.selection_trace,
                fallback_history = EXCLUDED.fallback_history,
                upstream_latency_ms = EXCLUDED.upstream_latency_ms,
                request_hash = EXCLUDED.request_hash,
                response_hash = EXCLUDED.response_hash,
                redaction_version = EXCLUDED.redaction_version
            "#,
        )
        .bind(&bundle.request_id)
        .bind(bundle.project_id)
        .bind(bundle.route.map(route_str))
        .bind(bundle.provider.map(provider_str))
        .bind(&bundle.service_name)
        .bind(&bundle.trace_id)
        .bind(Json(&bundle.policy_trace))
        .bind(Json(&bundle.guardrail_trace))
        .bind(Json(&bundle.selection_trace))
        .bind(Json(&bundle.fallback_history))
        .bind(bundle.upstream_latency_ms)
        .bind(&bundle.request_hash)
        .bind(&bundle.response_hash)
        .bind(bundle.redaction_version)
        .bind(bundle.created_at)
        .execute(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        Ok(())
    }

    async fn list_service_registry_snapshots(&self) -> GatewayResult<Vec<ServiceRegistrySnapshot>> {
        sqlx::query(
            r#"
            SELECT
                version,
                source,
                diff,
                services_json,
                activated_at,
                rolled_back_from_version,
                created_at
            FROM service_registry_snapshots
            ORDER BY version DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(|row| service_registry_snapshot_from_row(&row))
                .collect::<GatewayResult<Vec<_>>>()
        })
        .map_err(|_| GatewayError::StoreUnavailable)?
    }

    async fn insert_service_registry_snapshot(
        &self,
        snapshot: ServiceRegistrySnapshot,
    ) -> GatewayResult<ServiceRegistrySnapshot> {
        let row = sqlx::query(
            r#"
            INSERT INTO service_registry_snapshots (
                source,
                diff,
                services_json,
                activated_at,
                rolled_back_from_version,
                created_at
            )
            VALUES ($1, $2, $3, $4, $5, $6)
            RETURNING
                version,
                source,
                diff,
                services_json,
                activated_at,
                rolled_back_from_version,
                created_at
            "#,
        )
        .bind(&snapshot.source)
        .bind(Json(&snapshot.diff))
        .bind(Json(&snapshot.services_json))
        .bind(snapshot.activated_at)
        .bind(snapshot.rolled_back_from_version)
        .bind(snapshot.created_at)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

        service_registry_snapshot_from_row(&row)
    }

    async fn service_registry_snapshot(
        &self,
        version: i64,
    ) -> GatewayResult<Option<ServiceRegistrySnapshot>> {
        sqlx::query(
            r#"
            SELECT
                version,
                source,
                diff,
                services_json,
                activated_at,
                rolled_back_from_version,
                created_at
            FROM service_registry_snapshots
            WHERE version = $1
            "#,
        )
        .bind(version)
        .fetch_optional(&self.pool)
        .await
        .map(|row| {
            row.map(|row| service_registry_snapshot_from_row(&row))
                .transpose()
        })
        .map_err(|_| GatewayError::StoreUnavailable)?
    }

    async fn activate_service_registry_import(
        &self,
        source: String,
        diff: ServiceImportDiff,
        services: Vec<StudioServiceImportRequest>,
        rolled_back_from_version: Option<i64>,
    ) -> GatewayResult<(ServiceRegistrySnapshot, Vec<ServiceResponse>)> {
        let services_json =
            serde_json::to_value(&services).map_err(|_| GatewayError::InvalidServicePayload)?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        let mut activated = Vec::new();
        for service in services {
            activated.push(Self::upsert_studio_service_in_tx(&mut tx, service).await?);
        }
        let row = sqlx::query(
            r#"
            INSERT INTO service_registry_snapshots (
                source,
                diff,
                services_json,
                activated_at,
                rolled_back_from_version,
                created_at
            )
            VALUES ($1, $2, $3, now(), $4, now())
            RETURNING
                version,
                source,
                diff,
                services_json,
                activated_at,
                rolled_back_from_version,
                created_at
            "#,
        )
        .bind(source)
        .bind(Json(&diff))
        .bind(Json(&services_json))
        .bind(rolled_back_from_version)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        let snapshot = service_registry_snapshot_from_row(&row)?;
        tx.commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok((snapshot, activated))
    }
}

fn apply_policy_patch(
    mut policy: KeyPolicy,
    patch: gateway_core::admin::KeyPolicyPatch,
) -> GatewayResult<KeyPolicy> {
    if let Some(deny) = patch.deny {
        policy.deny = deny;
    }
    if let Some(allowed_routes) = patch.allowed_routes {
        policy.allowed_routes = parse_routes(&allowed_routes)?;
    }
    if let Some(allowed_models) = patch.allowed_models {
        policy.allowed_models = allowed_models;
    }
    if let Some(allowed_providers) = patch.allowed_providers {
        policy.allowed_providers = parse_providers(&allowed_providers)?;
    }
    if let Some(allowed_services) = patch.allowed_services {
        policy.allowed_services = allowed_services;
    }
    if let Some(rpm_limit) = patch.rpm_limit {
        policy.rpm_limit = rpm_limit;
    }
    if let Some(tpm_limit) = patch.tpm_limit {
        policy.tpm_limit = tpm_limit;
    }
    if let Some(daily_budget_usd) = patch.daily_budget_usd {
        policy.daily_budget_usd = daily_budget_usd;
    }
    if let Some(monthly_budget_usd) = patch.monthly_budget_usd {
        policy.monthly_budget_usd = monthly_budget_usd;
    }
    if let Some(allow_streaming) = patch.allow_streaming {
        policy.allow_streaming = allow_streaming;
    }
    if let Some(allow_tools) = patch.allow_tools {
        policy.allow_tools = allow_tools;
    }
    if let Some(max_requests_per_day) = patch.max_requests_per_day {
        policy.max_requests_per_day = max_requests_per_day;
    }
    if let Some(max_tokens_per_day) = patch.max_tokens_per_day {
        policy.max_tokens_per_day = max_tokens_per_day;
    }
    if let Some(max_cost_per_request) = patch.max_cost_per_request {
        policy.max_cost_per_request = max_cost_per_request;
    }
    if let Some(max_input_tokens_per_request) = patch.max_input_tokens_per_request {
        policy.max_input_tokens_per_request = max_input_tokens_per_request;
    }
    if let Some(max_output_tokens_per_request) = patch.max_output_tokens_per_request {
        policy.max_output_tokens_per_request = max_output_tokens_per_request;
    }
    if let Some(allowed_hours_utc) = patch.allowed_hours_utc {
        if allowed_hours_utc
            .iter()
            .any(|hour| !(0..=23).contains(hour))
        {
            return Err(GatewayError::PolicyDenied);
        }
        policy.allowed_hours_utc = allowed_hours_utc;
    }
    if let Some(unused_key_auto_disable_after_days) = patch.unused_key_auto_disable_after_days {
        policy.unused_key_auto_disable_after_days = unused_key_auto_disable_after_days;
    }
    if let Some(max_request_body_bytes) = patch.max_request_body_bytes {
        policy.max_request_body_bytes = max_request_body_bytes;
    }
    if let Some(max_response_body_bytes) = patch.max_response_body_bytes {
        policy.max_response_body_bytes = max_response_body_bytes;
    }
    if let Some(max_stream_duration_seconds) = patch.max_stream_duration_seconds {
        policy.max_stream_duration_seconds = max_stream_duration_seconds;
    }
    if let Some(max_sse_event_bytes) = patch.max_sse_event_bytes {
        policy.max_sse_event_bytes = max_sse_event_bytes;
    }
    if let Some(max_tool_call_count) = patch.max_tool_call_count {
        policy.max_tool_call_count = max_tool_call_count;
    }
    if let Some(max_tool_schema_bytes) = patch.max_tool_schema_bytes {
        policy.max_tool_schema_bytes = max_tool_schema_bytes;
    }
    Ok(policy)
}

fn route_strings(routes: &[Route]) -> Vec<String> {
    routes
        .iter()
        .map(|route| route.as_str().to_owned())
        .collect()
}

fn provider_strings(providers: &[Provider]) -> Vec<String> {
    providers
        .iter()
        .map(|provider| provider.as_str().to_owned())
        .collect()
}

fn mode_strings(modes: &[GuardrailMode]) -> Vec<String> {
    modes.iter().map(|mode| mode.as_str().to_owned()).collect()
}

fn parse_route_value(value: &str) -> GatewayResult<Route> {
    parse_routes(&[value.to_owned()])?
        .into_iter()
        .next()
        .ok_or(GatewayError::StoreUnavailable)
}

fn parse_provider_value(value: &str) -> GatewayResult<Provider> {
    parse_providers(&[value.to_owned()])?
        .into_iter()
        .next()
        .ok_or(GatewayError::StoreUnavailable)
}

fn key_owner_type_str(owner_type: AdminKeyOwnerType) -> &'static str {
    match owner_type {
        AdminKeyOwnerType::Project => "project",
        AdminKeyOwnerType::Individual => "individual",
    }
}

fn parse_key_owner_type(value: &str) -> GatewayResult<AdminKeyOwnerType> {
    match value {
        "project" => Ok(AdminKeyOwnerType::Project),
        "individual" => Ok(AdminKeyOwnerType::Individual),
        _ => Err(GatewayError::StoreUnavailable),
    }
}

fn parse_policy_layer_kind(value: &str) -> GatewayResult<PolicyLayerKind> {
    match value {
        "global" => Ok(PolicyLayerKind::Global),
        "project" => Ok(PolicyLayerKind::Project),
        "team" => Ok(PolicyLayerKind::Team),
        "key" => Ok(PolicyLayerKind::Key),
        "route" => Ok(PolicyLayerKind::Route),
        "model" => Ok(PolicyLayerKind::Model),
        _ => Err(GatewayError::StoreUnavailable),
    }
}

fn normalize_policy_layer_scope(
    kind: PolicyLayerKind,
    scope_id: Option<String>,
) -> GatewayResult<Option<String>> {
    let scope_id = scope_id
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    match kind {
        PolicyLayerKind::Global => Ok(None),
        PolicyLayerKind::Project
        | PolicyLayerKind::Team
        | PolicyLayerKind::Key
        | PolicyLayerKind::Route
        | PolicyLayerKind::Model => scope_id.map(Some).ok_or(GatewayError::PolicyDenied),
    }
}

fn validate_key_owner(
    owner_type: AdminKeyOwnerType,
    project_id: Option<Uuid>,
) -> GatewayResult<()> {
    match (owner_type, project_id) {
        (AdminKeyOwnerType::Project, Some(_)) => Ok(()),
        (AdminKeyOwnerType::Individual, None) => Ok(()),
        _ => Err(GatewayError::InvalidProjectPayload),
    }
}

fn service_route_policy_route(route_pattern: &str) -> &'static str {
    match route_pattern {
        "/summary" => "/summary",
        "/translation" => "/translation",
        "/ocr" => "/ocr",
        "/embeddings" => "/embeddings",
        _ => "/services/*",
    }
}

fn parse_routes(values: &[String]) -> GatewayResult<Vec<Route>> {
    values
        .iter()
        .map(|value| match value.as_str() {
            "/v1/chat/completions" => Ok(Route::ChatCompletions),
            "/v1/responses" => Ok(Route::Responses),
            "/v1/embeddings" => Ok(Route::LiteLlmEmbeddings),
            "/v1/rerank" => Ok(Route::LiteLlmRerank),
            "/v1/audio/transcriptions" => Ok(Route::LiteLlmAudioTranscriptions),
            "/litellm/*" => Ok(Route::LiteLlmPassthrough),
            "/v1/messages" => Ok(Route::AnthropicMessages),
            "/v1/messages/count_tokens" => Ok(Route::AnthropicMessagesCountTokens),
            "/v1/messages/batches" => Ok(Route::AnthropicMessageBatches),
            "/v1/messages/batches/*" => Ok(Route::AnthropicMessageBatch),
            "/v1/messages/batches/*/results" => Ok(Route::AnthropicMessageBatchResults),
            "/v1/messages/batches/*/cancel" => Ok(Route::AnthropicMessageBatchCancel),
            "/v1/models" => Ok(Route::AnthropicModels),
            "/providers/openai/*" => Ok(Route::DirectOpenAi),
            "/summary" => Ok(Route::Summary),
            "/translation" => Ok(Route::Translation),
            "/ocr" => Ok(Route::Ocr),
            "/embeddings" => Ok(Route::Embeddings),
            "/services/*" => Ok(Route::ServiceWildcard),
            _ => Err(GatewayError::PolicyDenied),
        })
        .collect()
}

fn parse_providers(values: &[String]) -> GatewayResult<Vec<Provider>> {
    values
        .iter()
        .map(|value| match value.as_str() {
            "litellm" => Ok(Provider::LiteLlm),
            "openai-compatible" => Ok(Provider::OpenAiCompatible),
            "anthropic" => Ok(Provider::Anthropic),
            "internal-service" => Ok(Provider::InternalService),
            _ => Err(GatewayError::PolicyDenied),
        })
        .collect()
}

fn parse_guardrail_modes(values: &[String]) -> GatewayResult<Vec<GuardrailMode>> {
    values.iter().map(|value| value.parse()).collect()
}

fn guardrail_definition_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<GuardrailDefinition> {
    let modes: Vec<String> = row
        .try_get("modes")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let failure_policy: String = row
        .try_get("failure_policy")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let config_schema: Json<serde_json::Value> = row
        .try_get("config_schema")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let config: Json<serde_json::Value> = row
        .try_get("config")
        .map_err(|_| GatewayError::StoreUnavailable)?;

    Ok(GuardrailDefinition {
        name: row
            .try_get("name")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        description: row
            .try_get("description")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        modes: parse_guardrail_modes(&modes)?,
        default_on: row
            .try_get("default_on")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        failure_policy: failure_policy.parse()?,
        config_schema: config_schema.0,
        config: config.0,
        enabled: row
            .try_get("enabled")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn admin_guardrail_definition_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<AdminGuardrailDefinitionResponse> {
    let definition = guardrail_definition_from_row(row)?;
    let provider_kind = if definition
        .config
        .get("provider_kind")
        .and_then(serde_json::Value::as_str)
        == Some("http")
    {
        GuardrailProviderKind::Http
    } else {
        GuardrailProviderKind::BuiltIn
    };
    Ok(AdminGuardrailDefinitionResponse {
        name: definition.name,
        description: definition.description,
        runtime_config: runtime_config_for_admin(&definition.config, &provider_kind),
        provider_kind,
        modes: definition.modes,
        default_on: definition.default_on,
        failure_policy: definition.failure_policy,
        config_schema: definition.config_schema,
        enabled: definition.enabled,
        endpoint_configured: definition
            .config
            .get("endpoint_url")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| !value.is_empty()),
        endpoint_url: definition
            .config
            .get("endpoint_url")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        timeout_ms: definition.config.get("timeout_ms").and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_i64().and_then(|value| u64::try_from(value).ok()))
        }),
        token_configured: definition
            .config
            .get("bearer_token_secret")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| !value.is_empty()),
    })
}

fn runtime_config_for_admin(
    config: &serde_json::Value,
    provider_kind: &GuardrailProviderKind,
) -> serde_json::Value {
    match provider_kind {
        GuardrailProviderKind::BuiltIn => config.clone(),
        GuardrailProviderKind::Http => config
            .get("provider_config")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({})),
    }
}

fn ensure_json_object(value: &serde_json::Value) -> GatewayResult<()> {
    if value.is_object() {
        Ok(())
    } else {
        Err(GatewayError::InvalidGuardrailRequest)
    }
}

fn guardrail_execution_event_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<GuardrailExecutionEvent> {
    let mode: String = row
        .try_get("mode")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let action: String = row
        .try_get("action")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let failure_policy: String = row
        .try_get("failure_policy")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let metadata: Json<serde_json::Value> = row
        .try_get("metadata")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let route: Option<String> = row.try_get("route").ok().flatten();
    let provider: Option<String> = row.try_get("provider").ok().flatten();
    Ok(GuardrailExecutionEvent {
        request_id: row
            .try_get("request_id")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        key_id: row.try_get("key_id").ok().flatten(),
        project_id: row.try_get("project_id").ok().flatten(),
        route: route.as_deref().map(parse_route_value).transpose()?,
        model: row.try_get("model").ok().flatten(),
        provider: provider.as_deref().map(parse_provider_value).transpose()?,
        guardrail_name: row
            .try_get("guardrail_name")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        mode: mode.parse()?,
        action: action.parse()?,
        failure_policy: failure_policy.parse()?,
        latency_ms: row
            .try_get("latency_ms")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        reason: row.try_get("reason").ok().flatten(),
        metadata: metadata.0,
        created_at: row
            .try_get("created_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn guardrail_summary_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<GuardrailExecutionSummary> {
    let mode: String = row
        .try_get("mode")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let action: String = row
        .try_get("action")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let failure_policy: String = row
        .try_get("failure_policy")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    Ok(GuardrailExecutionSummary {
        guardrail_name: row
            .try_get("guardrail_name")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        mode: mode.parse()?,
        action: action.parse()?,
        failure_policy: failure_policy.parse()?,
        count: row
            .try_get("count")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        total_latency_ms: row
            .try_get("total_latency_ms")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn guardrail_policy_from_row(row: &sqlx::postgres::PgRow) -> GatewayResult<GuardrailPolicy> {
    let policy = GuardrailPolicy {
        mandatory_guardrails: row.try_get("mandatory_guardrails").unwrap_or_default(),
        optional_guardrails: row.try_get("optional_guardrails").unwrap_or_default(),
        forbidden_guardrails: row.try_get("forbidden_guardrails").unwrap_or_default(),
        guardrail_config_overrides: guardrail_config_overrides_from_row(row)?,
    };
    policy.validate()?;
    Ok(policy)
}

fn admin_policy_response_from_policy(policy: &KeyPolicy) -> AdminPolicyResponse {
    AdminPolicyResponse {
        deny: policy.deny,
        allowed_routes: route_strings(&policy.allowed_routes),
        allowed_models: policy.allowed_models.clone(),
        allowed_providers: provider_strings(&policy.allowed_providers),
        allowed_services: policy.allowed_services.clone(),
        rpm_limit: policy.rpm_limit,
        tpm_limit: policy.tpm_limit,
        daily_budget_usd: policy.daily_budget_usd,
        monthly_budget_usd: policy.monthly_budget_usd,
        allow_streaming: policy.allow_streaming,
        allow_tools: policy.allow_tools,
        max_requests_per_day: policy.max_requests_per_day,
        max_tokens_per_day: policy.max_tokens_per_day,
        max_cost_per_request: policy.max_cost_per_request,
        max_input_tokens_per_request: policy.max_input_tokens_per_request,
        max_output_tokens_per_request: policy.max_output_tokens_per_request,
        allowed_hours_utc: policy.allowed_hours_utc.clone(),
        unused_key_auto_disable_after_days: policy.unused_key_auto_disable_after_days,
        max_request_body_bytes: policy.max_request_body_bytes,
        max_response_body_bytes: policy.max_response_body_bytes,
        max_stream_duration_seconds: policy.max_stream_duration_seconds,
        max_sse_event_bytes: policy.max_sse_event_bytes,
        max_tool_call_count: policy.max_tool_call_count,
        max_tool_schema_bytes: policy.max_tool_schema_bytes,
        policy_version: policy.policy_version,
    }
}

fn policy_layer_response_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<AdminPolicyLayerResponse> {
    let kind: String = row
        .try_get("layer_kind")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let policy: Json<KeyPolicy> = row
        .try_get("policy")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let guardrail_policy: Json<GuardrailPolicy> = row
        .try_get("guardrail_policy")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    Ok(AdminPolicyLayerResponse {
        id: row
            .try_get("id")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        kind: parse_policy_layer_kind(&kind)?,
        scope_id: row.try_get("scope_id").ok().flatten(),
        policy: admin_policy_response_from_policy(&policy.0),
        guardrail_policy: guardrail_policy.0,
        created_at: row
            .try_get("created_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn guardrail_config_overrides_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<BTreeMap<String, serde_json::Value>> {
    let value: Json<serde_json::Value> = row
        .try_get("guardrail_config_overrides")
        .unwrap_or_else(|_| Json(serde_json::json!({})));
    value
        .0
        .as_object()
        .map(|object| {
            object
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .ok_or(GatewayError::InvalidGuardrailRequest)
}

fn openai_route_setting_from_row(row: &sqlx::postgres::PgRow) -> GatewayResult<OpenAiRouteSetting> {
    let mode = row
        .try_get::<String, _>("mode")
        .unwrap_or_else(|_| "managed_by_gateway".to_owned());
    Ok(OpenAiRouteSetting {
        route_id: row
            .try_get("route_id")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        route: row
            .try_get("route")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        enabled: row
            .try_get("enabled")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        inherits_wildcard: row.try_get("inherits_wildcard").unwrap_or(false),
        mode: parse_openai_route_mode(&mode)?,
        timeout_ms: row
            .try_get("timeout_ms")
            .unwrap_or(gateway_core::DEFAULT_LITELLM_ROUTE_TIMEOUT_MS),
        max_request_body_bytes: row
            .try_get("max_request_body_bytes")
            .unwrap_or(gateway_core::DEFAULT_LITELLM_ROUTE_REQUEST_BODY_BYTES),
        max_response_body_bytes: row
            .try_get("max_response_body_bytes")
            .unwrap_or(gateway_core::DEFAULT_LITELLM_ROUTE_RESPONSE_BODY_BYTES),
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn litellm_route_limits_from_row(row: &sqlx::postgres::PgRow) -> GatewayResult<LiteLlmRouteLimits> {
    Ok(LiteLlmRouteLimits {
        timeout_ms: row
            .try_get("timeout_ms")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        max_request_body_bytes: row
            .try_get("max_request_body_bytes")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        max_response_body_bytes: row
            .try_get("max_response_body_bytes")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn litellm_passthrough_settings_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<LiteLlmPassthroughSettings> {
    let ui_exposure: String = row
        .try_get("ui_exposure")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let admin_api_exposure: String = row
        .try_get("admin_api_exposure")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    Ok(LiteLlmPassthroughSettings {
        authentication_mode: match row
            .try_get::<&str, _>("authentication_mode")
            .map_err(|_| GatewayError::StoreUnavailable)?
        {
            "gateway" => gateway_core::LiteLlmAuthenticationMode::Gateway,
            "litellm_bearer" => gateway_core::LiteLlmAuthenticationMode::LitellmBearer,
            _ => return Err(GatewayError::InvalidConfiguration),
        },
        blocked_paths: row
            .try_get("blocked_paths")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        enabled: row
            .try_get("enabled")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        allowed_paths: row
            .try_get("allowed_paths")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        allowed_methods: row
            .try_get("allowed_methods")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        ui_exposure: parse_litellm_exposure(&ui_exposure)?,
        admin_api_exposure: parse_litellm_exposure(&admin_api_exposure)?,
        timeout_ms: row
            .try_get("timeout_ms")
            .unwrap_or(gateway_core::DEFAULT_LITELLM_ROUTE_TIMEOUT_MS),
        max_request_body_bytes: row
            .try_get("max_request_body_bytes")
            .unwrap_or(gateway_core::DEFAULT_LITELLM_ROUTE_REQUEST_BODY_BYTES),
        max_response_body_bytes: row
            .try_get("max_response_body_bytes")
            .unwrap_or(gateway_core::DEFAULT_LITELLM_ROUTE_RESPONSE_BODY_BYTES),
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn project_response_from_row(row: sqlx::postgres::PgRow) -> GatewayResult<ProjectResponse> {
    Ok(ProjectResponse {
        id: row
            .try_get("id")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        name: row
            .try_get("name")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        service_names: row.try_get("service_names").unwrap_or_default(),
        created_at: row
            .try_get("created_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

async fn register_provider_service(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    provider_id: Uuid,
    name: &str,
) -> GatewayResult<()> {
    let prefix = format!("/services/{name}");
    let pattern = format!("{prefix}/*");
    sqlx::query("LOCK TABLE service_registrations IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut **tx)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let occupied: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM service_registrations WHERE name = $1 OR route_pattern = $2 OR starts_with(route_pattern, $2 || '/'))",
    )
    .bind(name)
    .bind(&prefix)
    .fetch_one(&mut **tx)
    .await
    .map_err(|_| GatewayError::StoreUnavailable)?;
    if occupied {
        return Err(GatewayError::DuplicateService);
    }

    sqlx::query(
        r#"
        INSERT INTO service_registrations (name, route_pattern, allowed_methods, provider_config_id, access)
        VALUES ($1, $2, ARRAY['GET','HEAD','POST','PUT','PATCH','DELETE','OPTIONS'], $3, $4)
        "#,
    )
    .bind(name)
    .bind(pattern)
    .bind(provider_id)
    .bind(Json(gateway_core::EndpointAccess {
        websocket: Some(gateway_core::endpoint_access::WebSocketSettings::default()),
        ..Default::default()
    }))
    .execute(&mut **tx)
    .await
    .map_err(|error| {
        if is_unique_violation(&error) {
            GatewayError::DuplicateService
        } else {
            GatewayError::StoreUnavailable
        }
    })?;
    Ok(())
}

fn provider_config_response_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<ProviderConfigResponse> {
    let provider: String = row
        .try_get("provider")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let credential_header_mode: String = row
        .try_get("credential_header_mode")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let credential_header_value_format: String = row
        .try_get("credential_header_value_format")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let credential_secret: Option<String> = row
        .try_get("credential_secret")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    Ok(ProviderConfigResponse {
        service_name: row
            .try_get("service_name")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        foundry: row
            .try_get::<Option<Json<gateway_core::foundry::FoundryIdentity>>, _>("foundry")
            .map_err(|_| GatewayError::StoreUnavailable)?
            .map(|v| v.0),
        id: row
            .try_get("id")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        provider: parse_provider_config_kind(&provider)?,
        name: row
            .try_get("name")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        base_url: row
            .try_get("base_url")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        enabled: row
            .try_get("enabled")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        credential_configured: credential_secret
            .as_deref()
            .is_some_and(|value| !value.is_empty()),
        credential_header_mode: parse_credential_header_mode(&credential_header_mode)?,
        credential_header_name: row
            .try_get("credential_header_name")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        credential_header_value_format: parse_credential_header_value_format(
            &credential_header_value_format,
        )?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

async fn litellm_mapping_response_from_row(
    pool: &PgPool,
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<LiteLlmCredentialMappingResponse> {
    let scope_value: String = row
        .try_get("scope")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let scope = parse_credential_mapping_scope(&scope_value)?;
    let key_id: Option<Uuid> = row
        .try_get("key_id")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let project_id: Option<Uuid> = row
        .try_get("project_id")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let target_id = match scope {
        LiteLlmCredentialMappingScope::Key => {
            key_id.ok_or(GatewayError::InvalidProviderConfigPayload)?
        }
        LiteLlmCredentialMappingScope::Project => {
            project_id.ok_or(GatewayError::InvalidProviderConfigPayload)?
        }
    };
    let target_label = match scope {
        LiteLlmCredentialMappingScope::Key => {
            sqlx::query_scalar::<_, String>("SELECT key_prefix FROM api_keys WHERE id = $1")
                .bind(target_id)
                .fetch_optional(pool)
                .await
                .map_err(|_| GatewayError::StoreUnavailable)?
        }
        LiteLlmCredentialMappingScope::Project => {
            sqlx::query_scalar::<_, String>("SELECT name FROM projects WHERE id = $1")
                .bind(target_id)
                .fetch_optional(pool)
                .await
                .map_err(|_| GatewayError::StoreUnavailable)?
        }
    };
    let credential_secret: Option<String> = row
        .try_get("credential_secret")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    Ok(LiteLlmCredentialMappingResponse {
        id: row
            .try_get("id")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        scope,
        target_id,
        target_label,
        enabled: row
            .try_get("enabled")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        credential_configured: credential_secret
            .as_deref()
            .is_some_and(|value| !value.is_empty()),
        created_at: row
            .try_get("created_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn studio_connection_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<StoredStudioConnection> {
    Ok(StoredStudioConnection {
        base_url: row
            .try_get("base_url")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        bearer_token_secret: row
            .try_get("bearer_token_secret")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn gateway_auth_settings_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<StoredGatewayAuthSettings> {
    Ok(StoredGatewayAuthSettings {
        unverified_bearer_enabled: row
            .try_get("unverified_bearer_enabled")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        entra_enabled: row
            .try_get("entra_enabled")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        tenant_id: row
            .try_get("tenant_id")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        audience: row
            .try_get("audience")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        issuer: row
            .try_get("issuer")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        oidc_discovery_url: row
            .try_get("oidc_discovery_url")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        required_scope: row
            .try_get("required_scope")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        required_role: row
            .try_get("required_role")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        allowed_groups: row
            .try_get("allowed_groups")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        accepted_algorithms: row
            .try_get("accepted_algorithms")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        relayna_key_header: row
            .try_get("relayna_key_header")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        jwks_cache_ttl_seconds: row
            .try_get("jwks_cache_ttl_seconds")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        clock_skew_seconds: row
            .try_get("clock_skew_seconds")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        apigee_trusted_header_enabled: row
            .try_get("apigee_trusted_header_enabled")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        apigee_trusted_header_secret: row
            .try_get("apigee_trusted_header_secret")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn admin_key_response_from_row(row: &sqlx::postgres::PgRow) -> GatewayResult<AdminKeyResponse> {
    let owner_type: String = row
        .try_get("owner_type")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    Ok(AdminKeyResponse {
        name: row
            .try_get("name")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        id: row
            .try_get("id")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        owner_type: parse_key_owner_type(&owner_type)?,
        project_id: row
            .try_get("project_id")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        service_names: row.try_get("service_names").unwrap_or_default(),
        key_prefix: row
            .try_get("key_prefix")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        disabled: row
            .try_get("disabled")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        revoked_at: row
            .try_get("revoked_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        expires_at: row
            .try_get("expires_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        rotation_due_at: row.try_get("rotation_due_at").ok().flatten(),
        last_used_at: row.try_get("last_used_at").ok().flatten(),
        policy: AdminPolicyResponse {
            deny: row.try_get("deny").unwrap_or(false),
            allowed_routes: row
                .try_get("allowed_routes")
                .unwrap_or_else(|_| route_strings(&KeyPolicy::default().allowed_routes)),
            allowed_models: row.try_get("allowed_models").unwrap_or_default(),
            allowed_providers: row
                .try_get("allowed_providers")
                .unwrap_or_else(|_| provider_strings(&KeyPolicy::default().allowed_providers)),
            allowed_services: row.try_get("allowed_services").unwrap_or_default(),
            rpm_limit: row.try_get("rpm_limit").ok(),
            tpm_limit: row.try_get("tpm_limit").ok(),
            daily_budget_usd: row.try_get("daily_budget_usd").ok(),
            monthly_budget_usd: row.try_get("monthly_budget_usd").ok(),
            allow_streaming: row.try_get("allow_streaming").unwrap_or(false),
            allow_tools: row.try_get("allow_tools").unwrap_or(false),
            max_requests_per_day: row.try_get("max_requests_per_day").ok().flatten(),
            max_tokens_per_day: row.try_get("max_tokens_per_day").ok().flatten(),
            max_cost_per_request: row.try_get("max_cost_per_request").ok().flatten(),
            max_input_tokens_per_request: row
                .try_get("max_input_tokens_per_request")
                .ok()
                .flatten(),
            max_output_tokens_per_request: row
                .try_get("max_output_tokens_per_request")
                .ok()
                .flatten(),
            allowed_hours_utc: row.try_get("allowed_hours_utc").unwrap_or_default(),
            unused_key_auto_disable_after_days: row
                .try_get("unused_key_auto_disable_after_days")
                .ok()
                .flatten(),
            max_request_body_bytes: row.try_get("max_request_body_bytes").ok().flatten(),
            max_response_body_bytes: row.try_get("max_response_body_bytes").ok().flatten(),
            max_stream_duration_seconds: row.try_get("max_stream_duration_seconds").ok().flatten(),
            max_sse_event_bytes: row.try_get("max_sse_event_bytes").ok().flatten(),
            max_tool_call_count: row.try_get("max_tool_call_count").ok().flatten(),
            max_tool_schema_bytes: row.try_get("max_tool_schema_bytes").ok().flatten(),
            policy_version: row.try_get("policy_version").unwrap_or(1),
        },
        guardrail_policy: GuardrailPolicy {
            mandatory_guardrails: row.try_get("mandatory_guardrails").unwrap_or_default(),
            optional_guardrails: row.try_get("optional_guardrails").unwrap_or_default(),
            forbidden_guardrails: row.try_get("forbidden_guardrails").unwrap_or_default(),
            guardrail_config_overrides: guardrail_config_overrides_from_row(row)?,
        },
        created_at: row
            .try_get("created_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn operator_token_response_from_row(row: sqlx::postgres::PgRow) -> OperatorTokenResponse {
    OperatorTokenResponse {
        id: row.try_get("id").expect("operator token id"),
        token_prefix: row.try_get("token_prefix").expect("operator token prefix"),
        roles: row.try_get("roles").expect("operator token roles"),
        scopes: row.try_get("scopes").expect("operator token scopes"),
        disabled: row.try_get("disabled").expect("operator token disabled"),
        revoked_at: row
            .try_get("revoked_at")
            .expect("operator token revoked_at"),
        last_used_at: row
            .try_get("last_used_at")
            .expect("operator token last_used_at"),
        created_at: row
            .try_get("created_at")
            .expect("operator token created_at"),
        updated_at: row
            .try_get("updated_at")
            .expect("operator token updated_at"),
    }
}

fn stored_operator_token_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<StoredOperatorToken, sqlx::Error> {
    Ok(StoredOperatorToken {
        id: row.try_get("id")?,
        token_prefix: row.try_get("token_prefix")?,
        token_hash: row.try_get("token_hash")?,
        roles: row.try_get("roles")?,
        scopes: row.try_get("scopes")?,
        disabled: row.try_get("disabled")?,
        revoked_at: row.try_get("revoked_at")?,
    })
}

fn audit_event_from_row(row: sqlx::postgres::PgRow) -> Result<AuditEvent, sqlx::Error> {
    let before: Option<Json<serde_json::Value>> = row.try_get("before_json")?;
    let after: Option<Json<serde_json::Value>> = row.try_get("after_json")?;
    Ok(AuditEvent {
        id: row.try_get("id")?,
        actor_token_id: row.try_get("actor_token_id")?,
        actor_member_id: row.try_get("actor_member_id")?,
        action: row.try_get("action")?,
        target_type: row.try_get("target_type")?,
        target_id: row.try_get("target_id")?,
        before: before.map(|value| value.0),
        after: after.map(|value| value.0),
        request_id: row.try_get("request_id")?,
        ip: row.try_get("ip")?,
        user_agent: row.try_get("user_agent")?,
        created_at: row.try_get("created_at")?,
    })
}

fn service_registration_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<ServiceRegistration, sqlx::Error> {
    let cost_mode: String = row.try_get("cost_mode")?;
    let source: String = row.try_get("source")?;
    let sync_status: String = row.try_get("sync_status")?;
    let pricing_rules = row
        .try_get::<Json<Vec<ServicePricingRule>>, _>("pricing_rules")?
        .0;
    let openapi_endpoints = row
        .try_get::<Json<Vec<ServiceOpenApiEndpoint>>, _>("openapi_endpoints")?
        .0;
    let endpoint_pricing_rules = row
        .try_get::<Json<Vec<ServiceEndpointPricingRule>>, _>("endpoint_pricing_rules")?
        .0;
    let provider_binding = row
        .try_get::<Option<Uuid>, _>("provider_config_id")?
        .map(|id| -> Result<_, sqlx::Error> {
            Ok(gateway_core::services::ServiceProviderBinding {
                id,
                kind: parse_provider_config_kind(&row.try_get::<String, _>("connection_kind")?)
                    .map_err(|error| sqlx::Error::Decode(Box::new(error)))?,
                credential_header_mode: parse_credential_header_mode(
                    &row.try_get::<String, _>("credential_header_mode")?,
                )
                .map_err(|error| sqlx::Error::Decode(Box::new(error)))?,
                credential_header_name: row.try_get("credential_header_name")?,
                credential_header_value_format: parse_credential_header_value_format(
                    &row.try_get::<String, _>("credential_header_value_format")?,
                )
                .map_err(|error| sqlx::Error::Decode(Box::new(error)))?,
            })
        })
        .transpose()?;
    Ok(ServiceRegistration {
        provider_binding,
        foundry: row
            .try_get::<Option<Json<gateway_core::foundry::FoundryBinding>>, _>("foundry")?
            .map(|v| v.0),
        access: row
            .try_get::<Json<gateway_core::EndpointAccess>, _>("access")?
            .0,
        name: row.try_get("name")?,
        project_id: row.try_get("project_id")?,
        studio_service_id: row.try_get("studio_service_id")?,
        route_pattern: row.try_get("route_pattern")?,
        upstream_base_url: row.try_get("upstream_base_url")?,
        health_check_path: row.try_get("health_check_path")?,
        health_check_method: row.try_get("health_check_method")?,
        enabled: row.try_get("enabled")?,
        allowed_methods: row.try_get("allowed_methods")?,
        timeout_ms: row.try_get("timeout_ms")?,
        max_body_bytes: row.try_get("max_body_bytes")?,
        cost_mode: parse_service_cost_mode(&cost_mode).map_err(sqlx::Error::Decode)?,
        estimated_cost_usd: row.try_get("estimated_cost_usd")?,
        pricing_rules,
        openapi_source_path: row.try_get("openapi_source_path")?,
        openapi_schema_hash: row.try_get("openapi_schema_hash")?,
        openapi_synced_at: row.try_get("openapi_synced_at")?,
        openapi_endpoints,
        endpoint_pricing_rules,
        credential_secret: row.try_get("credential_secret")?,
        fallback_services: row.try_get("fallback_services")?,
        source: parse_service_source(&source).map_err(sqlx::Error::Decode)?,
        sync_status: parse_service_sync_status(&sync_status).map_err(sqlx::Error::Decode)?,
        last_synced_at: row.try_get("last_synced_at")?,
        disabled_at: row.try_get("disabled_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn referenced_guardrail_policy_names(policy: &GuardrailPolicy) -> Vec<String> {
    policy
        .mandatory_guardrails
        .iter()
        .chain(policy.optional_guardrails.iter())
        .chain(policy.forbidden_guardrails.iter())
        .chain(policy.guardrail_config_overrides.keys())
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn route_pattern_matches(route_pattern: &str, path: &str) -> bool {
    if let Some(prefix) = route_pattern.strip_suffix("/*") {
        path == prefix
            || path
                .strip_prefix(prefix)
                .is_some_and(|suffix| suffix.starts_with('/'))
    } else {
        path == route_pattern
    }
}

fn service_cost_mode_str(cost_mode: ServiceCostMode) -> &'static str {
    match cost_mode {
        ServiceCostMode::Fixed => "fixed",
        ServiceCostMode::Passthrough => "passthrough",
        ServiceCostMode::None => "none",
    }
}

fn parse_service_cost_mode(
    value: &str,
) -> Result<ServiceCostMode, Box<dyn std::error::Error + Send + Sync>> {
    match value {
        "fixed" => Ok(ServiceCostMode::Fixed),
        "passthrough" => Ok(ServiceCostMode::Passthrough),
        "none" => Ok(ServiceCostMode::None),
        _ => Err("invalid service cost mode".into()),
    }
}

fn service_source_str(source: ServiceSource) -> &'static str {
    match source {
        ServiceSource::Gateway => "gateway",
        ServiceSource::Studio => "studio",
    }
}

fn parse_service_source(
    value: &str,
) -> Result<ServiceSource, Box<dyn std::error::Error + Send + Sync>> {
    match value {
        "gateway" => Ok(ServiceSource::Gateway),
        "studio" => Ok(ServiceSource::Studio),
        _ => Err("invalid service source".into()),
    }
}

fn service_sync_status_str(sync_status: ServiceSyncStatus) -> &'static str {
    match sync_status {
        ServiceSyncStatus::Local => "local",
        ServiceSyncStatus::Synced => "synced",
        ServiceSyncStatus::Incomplete => "incomplete",
        ServiceSyncStatus::Stale => "stale",
        ServiceSyncStatus::Failed => "failed",
    }
}

fn parse_service_sync_status(
    value: &str,
) -> Result<ServiceSyncStatus, Box<dyn std::error::Error + Send + Sync>> {
    match value {
        "local" => Ok(ServiceSyncStatus::Local),
        "synced" => Ok(ServiceSyncStatus::Synced),
        "incomplete" => Ok(ServiceSyncStatus::Incomplete),
        "stale" => Ok(ServiceSyncStatus::Stale),
        "failed" => Ok(ServiceSyncStatus::Failed),
        _ => Err("invalid service sync status".into()),
    }
}

fn service_sync_status_for_runtime(
    upstream_base_url: Option<&str>,
    credential: Option<&str>,
    complete_status: ServiceSyncStatus,
) -> ServiceSyncStatus {
    if upstream_base_url.is_some_and(|value| !value.is_empty())
        && credential.is_some_and(|value| !value.is_empty())
    {
        complete_status
    } else {
        ServiceSyncStatus::Incomplete
    }
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|database_error| database_error.code().as_deref() == Some("23505"))
}

fn is_foreign_key_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|database_error| database_error.code().as_deref() == Some("23503"))
}

fn is_unique_violation_on(error: &sqlx::Error, constraint: &str) -> bool {
    error.as_database_error().is_some_and(|database_error| {
        database_error.code().as_deref() == Some("23505")
            && database_error.constraint() == Some(constraint)
    })
}

fn append_usage_filters(builder: &mut QueryBuilder<Postgres>, query: &UsageQuery) {
    append_usage_filters_with_alias(builder, query, "");
}

fn append_usage_filters_with_alias(
    builder: &mut QueryBuilder<Postgres>,
    query: &UsageQuery,
    alias: &str,
) {
    let column = |name: &str| {
        if alias.is_empty() {
            name.to_owned()
        } else {
            format!("{alias}.{name}")
        }
    };
    builder.push(" WHERE ");
    let mut separated = builder.separated(" AND ");
    separated.push("true");
    if let Some(from) = query.from {
        separated.push(format!("{} >= ", column("created_at")));
        separated.push_bind_unseparated(from);
    }
    if let Some(to) = query.to {
        separated.push(format!("{} < ", column("created_at")));
        separated.push_bind_unseparated(to);
    }
    if let Some(project_id) = query.project_id {
        separated.push(format!("{} = ", column("project_id")));
        separated.push_bind_unseparated(project_id);
    }
    if let Some(key_id) = query.key_id {
        separated.push(format!("{} = ", column("key_id")));
        separated.push_bind_unseparated(key_id);
    }
    if let Some(route) = query.route.as_deref() {
        separated.push(format!("{} = ", column("route")));
        separated.push_bind_unseparated(route);
    }
    if let Some(provider) = query.provider.as_deref() {
        separated.push(format!("{} = ", column("provider")));
        separated.push_bind_unseparated(provider);
    }
    if let Some(service) = query.service.as_deref() {
        if query.task_id.is_some() {
            separated.push(format!("({} = ", column("service_name")));
            separated.push_bind_unseparated(service);
            separated.push_unseparated(format!(" OR {} = ", column("task_service_name")));
            separated.push_bind_unseparated(service);
            separated.push_unseparated(")");
        } else {
            separated.push(format!("{} = ", column("service_name")));
            separated.push_bind_unseparated(service);
        }
    }
    if let Some(request_id) = query.request_id.as_deref() {
        separated.push(format!("{} = ", column("request_id")));
        separated.push_bind_unseparated(request_id);
    }
    if let Some(method) = query.method.as_deref() {
        separated.push(format!("{} = ", column("http_method")));
        separated.push_bind_unseparated(method.to_ascii_uppercase());
    }
    if let Some(endpoint) = query.endpoint.as_deref() {
        separated.push(format!(
            "md5(COALESCE({}, {})) = md5(",
            column("endpoint_template"),
            column("endpoint_path")
        ));
        separated.push_bind_unseparated(endpoint);
        separated.push_unseparated(") AND COALESCE(");
        separated.push_unseparated(column("endpoint_template"));
        separated.push_unseparated(", ");
        separated.push_unseparated(column("endpoint_path"));
        separated.push_unseparated(") = ");
        separated.push_bind_unseparated(endpoint);
    }
    if let Some(task_id) = query.task_id.as_deref() {
        separated.push(format!("{} = ", column("task_id")));
        separated.push_bind_unseparated(task_id);
    }
    if let Some(run_id) = query.run_id.as_deref() {
        separated.push(format!("{} = ", column("run_id")));
        separated.push_bind_unseparated(run_id);
    }
    if let Some(model) = query.model.as_deref() {
        separated.push(format!("{} = ", column("model")));
        separated.push_bind_unseparated(model);
    }
    if let Some(status) = query.status.as_deref() {
        separated.push(format!("{} = ", column("status")));
        separated.push_bind_unseparated(status);
    }
    if let Some(status_code) = query.status_code {
        separated.push(format!("{} = ", column("status_code")));
        separated.push_bind_unseparated(status_code);
    }
    if let Some(trace_id) = query.trace_id.as_deref() {
        separated.push(format!("{} = ", column("trace_id")));
        separated.push_bind_unseparated(trace_id);
    }
    if let Some(min_cost_usd) = query.min_cost_usd {
        separated.push(format!("{} >= ", column("estimated_cost")));
        separated.push_bind_unseparated(min_cost_usd.max(0.0));
    }
}

fn append_usage_export_order(builder: &mut QueryBuilder<Postgres>) {
    builder.push(" ORDER BY u.created_at ASC, u.request_id ASC, u.id ASC");
}

// This cursor describes visibility, not merely an event-time cutoff. A request
// completing later can carry an older created_at; it must not enter an existing
// traversal. pg_visible_in_snapshot also excludes inserts still uncommitted at
// the first page. No transaction/connection is retained between pages.
struct UsageCursor {
    snapshot: String,
    descending: bool,
    after: Option<(chrono::DateTime<chrono::Utc>, String, Uuid)>,
}

impl UsageCursor {
    fn decode(value: &str) -> GatewayResult<Self> {
        if value.len() > 65_536 {
            return Err(GatewayError::InvalidUsageQuery);
        }
        let decode = || -> Option<Self> {
            let value: serde_json::Value = serde_json::from_str(value).ok()?;
            if value["v"].as_u64()? != 1 {
                return None;
            }
            let snapshot = value["snapshot"].as_str()?.to_owned();
            let parts = snapshot.split(':').collect::<Vec<_>>();
            if parts.len() != 3 {
                return None;
            }
            let xmin = parts[0].parse::<u64>().ok()?;
            let xmax = parts[1].parse::<u64>().ok()?;
            if xmin > xmax {
                return None;
            }
            let mut previous = None;
            if !parts[2].is_empty() {
                for xid in parts[2].split(',') {
                    let xid = xid.parse::<u64>().ok()?;
                    if xid < xmin || xid >= xmax || previous.is_some_and(|last| last >= xid) {
                        return None;
                    }
                    previous = Some(xid);
                }
            }
            let after = if value["after"].is_null() {
                None
            } else {
                Some((
                    value["after"]["at"].as_str()?.parse().ok()?,
                    value["after"]["request_id"].as_str()?.to_owned(),
                    value["after"]["id"].as_str()?.parse().ok()?,
                ))
            };
            Some(Self {
                snapshot,
                descending: value["descending"].as_bool()?,
                after,
            })
        };
        decode().ok_or(GatewayError::InvalidUsageQuery)
    }

    fn encode(&self) -> String {
        let after = self.after.as_ref().map(|(at, request_id, id)| {
            serde_json::json!({
                "at": at, "request_id": request_id, "id": id,
            })
        });
        serde_json::json!({ "v": 1, "snapshot": self.snapshot, "descending": self.descending, "after": after }).to_string()
    }
}

fn append_usage_snapshot(builder: &mut QueryBuilder<Postgres>, snapshot: &str, alias: &str) {
    // Historical NULL markers predate the migration. New markers retain the
    // full insertion XID across epoch wrap and later reporting-cost updates.
    builder.push(format!(
        " AND ({alias}.ingestion_xid IS NULL OR pg_visible_in_snapshot({alias}.ingestion_xid, "
    ));
    builder.push_bind(snapshot.to_owned());
    builder.push("::pg_snapshot))");
}

fn usage_rows_page_query(
    query: &UsageQuery,
    export: bool,
    cursor: Option<&UsageCursor>,
    limit: i64,
    offset: i64,
) -> QueryBuilder<Postgres> {
    let descending = !export && usage_sort_desc(query.sort_order.as_deref());
    let mut builder =
        QueryBuilder::<Postgres>::new("WITH page AS MATERIALIZED (SELECT u.* FROM usage_events u");
    append_usage_filters_with_alias(&mut builder, query, "u");
    if let Some(cursor) = cursor {
        append_usage_snapshot(&mut builder, &cursor.snapshot, "u");
        if let Some((at, request_id, id)) = cursor.after.as_ref() {
            if descending {
                // Event time desc, request ID asc, UUID asc: reverse only the
                // first component to preserve the released chronological sort.
                builder.push(" AND u.created_at <= ");
                builder.push_bind(*at);
                builder.push(" AND (u.created_at < ");
                builder.push_bind(*at);
                builder.push(" OR (u.created_at = ");
                builder.push_bind(*at);
                builder.push(" AND (u.request_id, u.id) > (");
                builder.push_bind(request_id);
                builder.push(", ");
                builder.push_bind(*id);
                builder.push(")))");
            } else {
                builder.push(" AND (u.created_at, u.request_id, u.id) > (");
                builder.push_bind(*at);
                builder.push(", ");
                builder.push_bind(request_id);
                builder.push(", ");
                builder.push_bind(*id);
                builder.push(")");
            }
        }
    }
    if export {
        append_usage_export_order(&mut builder);
    } else {
        builder.push(" ORDER BY ");
        builder.push(usage_event_sort_column(query.sort_by.as_deref()));
        builder.push(if descending {
            " DESC, u.request_id ASC, u.id ASC"
        } else {
            " ASC, u.request_id ASC, u.id ASC"
        });
    }
    builder.push(" LIMIT ");
    builder.push_bind(limit + 1);
    builder.push(" OFFSET ");
    builder.push_bind(offset);
    builder.push(
        r#") SELECT u.id, u.request_id, u.key_id, u.project_id, u.route, u.model, u.provider,
        u.status, u.status_code, u.latency_ms,
        COALESCE(u.input_tokens, 0)::bigint AS input_tokens,
        COALESCE(u.output_tokens, 0)::bigint AS output_tokens,
        COALESCE(u.total_tokens, 0)::bigint AS total_tokens,
        u.estimated_cost::double precision AS estimated_cost_usd,
        u.cost_source, u.cost_mode, u.pricing_rule_name, u.service_name, u.service_version,
        u.http_method, u.endpoint_path, u.endpoint_template, u.task_id, u.run_id, u.trace_id,
        u.diagnostics, u.fallback_count, u.created_at,
        (SELECT COUNT(*)::bigint FROM guardrail_execution_events g
         WHERE g.request_id = u.request_id
           AND g.key_id IS NOT DISTINCT FROM u.key_id
           AND g.project_id IS NOT DISTINCT FROM u.project_id"#,
    );
    if let Some(cursor) = cursor {
        append_usage_snapshot(&mut builder, &cursor.snapshot, "g");
    }
    builder.push(") AS guardrail_action_count FROM page u");
    if export {
        append_usage_export_order(&mut builder);
    } else {
        builder.push(" ORDER BY ");
        builder.push(usage_event_sort_column(query.sort_by.as_deref()));
        builder.push(if descending {
            " DESC, u.request_id ASC, u.id ASC"
        } else {
            " ASC, u.request_id ASC, u.id ASC"
        });
    }
    builder
}

async fn usage_rows_page(
    pool: &PgPool,
    query: UsageQuery,
    export: bool,
) -> GatewayResult<UsageEventsPage> {
    let limit = if export {
        query.limit.unwrap_or(1_000).clamp(1, 10_000)
    } else {
        query.limit.unwrap_or(50).clamp(1, 500)
    };
    let mut offset = query.offset.unwrap_or_default().max(0);
    let descending = !export && usage_sort_desc(query.sort_order.as_deref());
    let mut cursor = match query.cursor.as_deref() {
        None => None,
        Some("start") => {
            if !export && usage_event_sort_column(query.sort_by.as_deref()) != "u.created_at" {
                return Err(GatewayError::InvalidUsageQuery);
            }
            Some(UsageCursor {
                snapshot: sqlx::query_scalar::<_, String>("SELECT pg_current_snapshot()::text")
                    .fetch_one(pool)
                    .await
                    .map_err(|_| GatewayError::StoreUnavailable)?,
                descending,
                after: None,
            })
        }
        Some(value) => {
            let cursor = UsageCursor::decode(value)?;
            if cursor.descending != descending
                || (!export && usage_event_sort_column(query.sort_by.as_deref()) != "u.created_at")
            {
                return Err(GatewayError::InvalidUsageQuery);
            }
            Some(cursor)
        }
    };
    if cursor.is_some() {
        if offset != 0 {
            return Err(GatewayError::InvalidUsageQuery);
        }
        offset = 0;
    }
    let snapshot_cursor = cursor.as_ref().map(|cursor| {
        UsageCursor {
            snapshot: cursor.snapshot.clone(),
            descending: cursor.descending,
            after: None,
        }
        .encode()
    });
    let builder = usage_rows_page_query(&query, export, cursor.as_ref(), limit, offset);
    let mut rows = usage_export_rows_from_query(pool, builder).await?;
    let has_more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let next_cursor = if has_more {
        cursor.as_mut().and_then(|cursor| {
            rows.last().map(|(id, row)| {
                cursor.after = Some((row.created_at, row.request_id.clone(), *id));
                cursor.encode()
            })
        })
    } else {
        None
    };
    Ok(UsageEventsPage {
        rows: rows.into_iter().map(|(_, row)| row).collect(),
        limit,
        offset,
        has_more,
        next_cursor,
        snapshot_cursor,
    })
}

async fn usage_export_rows_from_query(
    pool: &PgPool,
    mut builder: QueryBuilder<Postgres>,
) -> GatewayResult<Vec<(Uuid, UsageExportRow)>> {
    builder
        .build()
        .fetch_all(pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .into_iter()
        .map(|row| {
            Ok((
                row.try_get("id")?,
                UsageExportRow {
                    diagnostics: row
                        .try_get::<sqlx::types::Json<gateway_core::traffic::RequestDiagnostics>, _>(
                            "diagnostics",
                        )?
                        .0,
                    request_id: row.try_get("request_id")?,
                    key_id: row.try_get("key_id")?,
                    project_id: row.try_get("project_id")?,
                    route: row.try_get("route")?,
                    model: row.try_get("model")?,
                    provider: row.try_get("provider")?,
                    status: row.try_get("status")?,
                    status_code: row.try_get("status_code")?,
                    latency_ms: row.try_get("latency_ms")?,
                    input_tokens: row.try_get("input_tokens")?,
                    output_tokens: row.try_get("output_tokens")?,
                    total_tokens: row.try_get("total_tokens")?,
                    estimated_cost_usd: row.try_get("estimated_cost_usd")?,
                    cost_source: row.try_get("cost_source")?,
                    cost_mode: row.try_get("cost_mode")?,
                    pricing_rule_name: row.try_get("pricing_rule_name")?,
                    service_name: row.try_get("service_name")?,
                    service_version: row.try_get("service_version")?,
                    http_method: row.try_get("http_method")?,
                    endpoint_path: row.try_get("endpoint_path")?,
                    endpoint_template: row.try_get("endpoint_template")?,
                    task_id: row.try_get("task_id")?,
                    run_id: row.try_get("run_id")?,
                    trace_id: row.try_get("trace_id")?,
                    fallback_count: row.try_get("fallback_count")?,
                    guardrail_action_count: row.try_get("guardrail_action_count")?,
                    created_at: row.try_get("created_at")?,
                },
            ))
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(|_| GatewayError::StoreUnavailable)
}

struct UsageRowsPage<T> {
    rows: Vec<T>,
    page: UsagePage,
}

async fn usage_timeseries_page(
    pool: &PgPool,
    query: UsageQuery,
) -> GatewayResult<UsageRowsPage<UsageTimeseriesPoint>> {
    let interval = match query.interval.as_deref() {
        Some("day") => "day",
        _ => "hour",
    };
    let paged = query.timeseries_limit.is_some();
    let limit = query.timeseries_limit.unwrap_or(0).clamp(1, 500);
    let offset = query.timeseries_offset.unwrap_or_default().max(0);
    let mut builder = QueryBuilder::<Postgres>::new("SELECT date_trunc(");
    builder.push_bind(interval);
    builder.push(
        r#", created_at) AS bucket,
            COUNT(*)::bigint,
            COUNT(*) FILTER (WHERE status = 'success')::bigint,
            COUNT(*) FILTER (WHERE status = 'failure')::bigint,
            COALESCE(SUM(input_tokens), 0)::bigint,
            COALESCE(SUM(output_tokens), 0)::bigint,
            COALESCE(SUM(total_tokens), 0)::bigint,
            COALESCE(SUM(estimated_cost), 0)::double precision,
            COALESCE(SUM(latency_ms), 0)::bigint,
            percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms)::double precision,
            COALESCE(SUM(fallback_count), 0)::bigint
        FROM usage_events
        "#,
    );
    append_usage_filters(&mut builder, &query);
    builder.push(" GROUP BY bucket ORDER BY bucket ASC");
    if paged {
        builder.push(" LIMIT ");
        builder.push_bind(limit + 1);
        builder.push(" OFFSET ");
        builder.push_bind(offset);
    }

    let mut rows: Vec<UsageTimeseriesPoint> = builder
        .build_query_as::<(
            chrono::DateTime<chrono::Utc>,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            Option<f64>,
            i64,
            Option<f64>,
            i64,
        )>()
        .fetch_all(pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(
                    |(
                        bucket,
                        request_count,
                        success_count,
                        failure_count,
                        input_tokens,
                        output_tokens,
                        total_tokens,
                        estimated_cost_usd,
                        total_latency_ms,
                        p95_latency_ms,
                        fallback_count,
                    )| UsageTimeseriesPoint {
                        bucket,
                        summary: UsageSummary {
                            request_count,
                            success_count,
                            failure_count,
                            input_tokens,
                            output_tokens,
                            total_tokens,
                            estimated_cost_usd,
                            total_latency_ms,
                            average_latency_ms: average_latency_ms(request_count, total_latency_ms),
                            p95_latency_ms,
                            fallback_count,
                            fallback_rate: fallback_rate(request_count, fallback_count),
                            ..UsageSummary::default()
                        },
                    },
                )
                .collect::<Vec<_>>()
        })
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let has_more = paged && rows.len() > limit as usize;
    if paged {
        rows.truncate(limit as usize);
    }
    let page = UsagePage {
        limit: if paged { limit } else { rows.len() as i64 },
        offset: if paged { offset } else { 0 },
        has_more,
    };
    Ok(UsageRowsPage { rows, page })
}

async fn usage_service_timeseries(
    pool: &PgPool,
    query: UsageQuery,
) -> GatewayResult<UsageRowsPage<UsageServiceTimeseriesPoint>> {
    let interval = match query.interval.as_deref() {
        Some("day") => "day",
        _ => "hour",
    };
    let paged = query.service_timeseries_limit.is_some();
    let limit = query.service_timeseries_limit.unwrap_or(0).clamp(1, 500);
    let offset = query.service_timeseries_offset.unwrap_or_default().max(0);
    let mut builder = QueryBuilder::<Postgres>::new("SELECT date_trunc(");
    builder.push_bind(interval);
    builder.push(
        r#", created_at) AS bucket,
            COALESCE(service_name, 'none') AS service_name,
            COUNT(*)::bigint,
            COUNT(*) FILTER (WHERE status = 'success')::bigint,
            COUNT(*) FILTER (WHERE status = 'failure')::bigint,
            COALESCE(SUM(input_tokens), 0)::bigint,
            COALESCE(SUM(output_tokens), 0)::bigint,
            COALESCE(SUM(total_tokens), 0)::bigint,
            COALESCE(SUM(estimated_cost), 0)::double precision,
            COALESCE(SUM(latency_ms), 0)::bigint,
            percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms)::double precision,
            COALESCE(SUM(fallback_count), 0)::bigint
        FROM usage_events
        "#,
    );
    append_usage_filters(&mut builder, &query);
    builder.push(" GROUP BY bucket, service_name ORDER BY bucket ASC, service_name ASC");
    if paged {
        builder.push(" LIMIT ");
        builder.push_bind(limit + 1);
        builder.push(" OFFSET ");
        builder.push_bind(offset);
    }

    let mut rows: Vec<UsageServiceTimeseriesPoint> = builder
        .build_query_as::<(
            chrono::DateTime<chrono::Utc>,
            String,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            Option<f64>,
            i64,
            Option<f64>,
            i64,
        )>()
        .fetch_all(pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(
                    |(
                        bucket,
                        service_name,
                        request_count,
                        success_count,
                        failure_count,
                        input_tokens,
                        output_tokens,
                        total_tokens,
                        estimated_cost_usd,
                        total_latency_ms,
                        p95_latency_ms,
                        fallback_count,
                    )| UsageServiceTimeseriesPoint {
                        bucket,
                        service_name,
                        summary: UsageSummary {
                            request_count,
                            success_count,
                            failure_count,
                            input_tokens,
                            output_tokens,
                            total_tokens,
                            estimated_cost_usd,
                            total_latency_ms,
                            average_latency_ms: average_latency_ms(request_count, total_latency_ms),
                            p95_latency_ms,
                            fallback_count,
                            fallback_rate: fallback_rate(request_count, fallback_count),
                            ..UsageSummary::default()
                        },
                    },
                )
                .collect()
        })
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let has_more = paged && rows.len() > limit as usize;
    if paged {
        rows.truncate(limit as usize);
    }
    let page = UsagePage {
        limit: if paged { limit } else { rows.len() as i64 },
        offset: if paged { offset } else { 0 },
        has_more,
    };
    Ok(UsageRowsPage { rows, page })
}

async fn usage_project_key_services(
    pool: &PgPool,
    query: &UsageQuery,
) -> GatewayResult<Vec<UsageProjectKeyServiceBreakdown>> {
    let mut builder = QueryBuilder::<Postgres>::new(
        r#"
        SELECT
            project_id,
            key_id,
            service_name,
            COUNT(*)::bigint AS request_count,
            COUNT(*) FILTER (WHERE status = 'success')::bigint AS success_count,
            COUNT(*) FILTER (WHERE status = 'failure')::bigint AS failure_count,
            COALESCE(SUM(input_tokens), 0)::bigint AS input_tokens,
            COALESCE(SUM(output_tokens), 0)::bigint AS output_tokens,
            COALESCE(SUM(total_tokens), 0)::bigint AS total_tokens,
            COALESCE(SUM(estimated_cost), 0)::double precision AS estimated_cost_usd,
            COALESCE(SUM(latency_ms), 0)::bigint AS total_latency_ms,
            percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms)::double precision AS p95_latency_ms,
            COALESCE(SUM(fallback_count), 0)::bigint AS fallback_count
        FROM usage_events
        "#,
    );
    append_usage_filters(&mut builder, query);
    builder.push(" GROUP BY project_id, key_id, service_name ORDER BY ");
    builder.push(usage_breakdown_sort_column(query.sort_by.as_deref()));
    builder.push(if usage_sort_desc(query.sort_order.as_deref()) {
        " DESC"
    } else {
        " ASC"
    });
    builder.push(", project_id ASC NULLS FIRST, key_id ASC, service_name ASC LIMIT ");
    builder.push_bind(query.breakdown_limit.unwrap_or(20).clamp(1, 500));
    builder.push(" OFFSET ");
    builder.push_bind(query.breakdown_offset.unwrap_or_default().max(0));

    builder
        .build_query_as::<(
            Option<Uuid>,
            Uuid,
            Option<String>,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            Option<f64>,
            i64,
            Option<f64>,
            i64,
        )>()
        .fetch_all(pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(
                    |(
                        project_id,
                        key_id,
                        service_name,
                        request_count,
                        success_count,
                        failure_count,
                        input_tokens,
                        output_tokens,
                        total_tokens,
                        estimated_cost_usd,
                        total_latency_ms,
                        p95_latency_ms,
                        fallback_count,
                    )| UsageProjectKeyServiceBreakdown {
                        project_id,
                        key_id,
                        service_name,
                        summary: UsageSummary {
                            request_count,
                            success_count,
                            failure_count,
                            input_tokens,
                            output_tokens,
                            total_tokens,
                            estimated_cost_usd,
                            total_latency_ms,
                            average_latency_ms: average_latency_ms(request_count, total_latency_ms),
                            p95_latency_ms,
                            fallback_count,
                            fallback_rate: fallback_rate(request_count, fallback_count),
                            ..UsageSummary::default()
                        },
                    },
                )
                .collect()
        })
        .map_err(|_| GatewayError::StoreUnavailable)
}

async fn enrich_usage_summary(
    pool: &PgPool,
    query: &UsageQuery,
    summary: &mut UsageSummary,
) -> GatewayResult<()> {
    let mut guardrail_builder = QueryBuilder::<Postgres>::new(
        r#"
        SELECT COUNT(DISTINCT u.request_id)::bigint
        FROM usage_events u
        INNER JOIN guardrail_execution_events g
            ON g.request_id = u.request_id
           AND g.key_id IS NOT DISTINCT FROM u.key_id
           AND g.project_id IS NOT DISTINCT FROM u.project_id
        "#,
    );
    append_usage_filters_with_alias(&mut guardrail_builder, query, "u");
    if let Some(cursor) = query.cursor.as_deref().filter(|value| *value != "start") {
        let cursor = UsageCursor::decode(cursor)?;
        append_usage_snapshot(&mut guardrail_builder, &cursor.snapshot, "u");
        append_usage_snapshot(&mut guardrail_builder, &cursor.snapshot, "g");
    }
    guardrail_builder.push(" AND g.action = 'block'");
    summary.guardrail_block_count = guardrail_builder
        .build_query_scalar::<i64>()
        .fetch_one(pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;

    Ok(())
}

fn append_guardrail_event_filters(
    builder: &mut QueryBuilder<Postgres>,
    query: &GuardrailEventQuery,
) {
    builder.push(" WHERE true");
    if let Some(from) = query.from {
        builder.push(" AND created_at >= ");
        builder.push_bind(from);
    }
    if let Some(to) = query.to {
        builder.push(" AND created_at < ");
        builder.push_bind(to);
    }
    if let Some(project_id) = query.project_id {
        builder.push(" AND project_id = ");
        builder.push_bind(project_id);
    }
    if let Some(key_id) = query.key_id {
        builder.push(" AND key_id = ");
        builder.push_bind(key_id);
    }
    if let Some(route) = query.route.as_deref() {
        builder.push(" AND route = ");
        builder.push_bind(route);
    }
    if let Some(provider) = query.provider.as_deref() {
        builder.push(" AND provider = ");
        builder.push_bind(provider);
    }
    if let Some(model) = query.model.as_deref() {
        builder.push(" AND model = ");
        builder.push_bind(model);
    }
    if let Some(guardrail) = query.guardrail.as_deref() {
        builder.push(" AND guardrail_name = ");
        builder.push_bind(guardrail);
    }
    if let Some(mode) = query.mode.as_deref() {
        builder.push(" AND mode = ");
        builder.push_bind(mode);
    }
    if let Some(action) = query.action.as_deref() {
        builder.push(" AND action = ");
        builder.push_bind(action);
    }
}

type UsageSummaryRow = (
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    Option<f64>,
    i64,
    Option<f64>,
    i64,
);

fn summary_from_row(
    (
        request_count,
        success_count,
        failure_count,
        input_tokens,
        output_tokens,
        total_tokens,
        estimated_cost_usd,
        total_latency_ms,
        p95_latency_ms,
        fallback_count,
    ): UsageSummaryRow,
) -> UsageSummary {
    UsageSummary {
        request_count,
        success_count,
        failure_count,
        input_tokens,
        output_tokens,
        total_tokens,
        estimated_cost_usd,
        total_latency_ms,
        average_latency_ms: average_latency_ms(request_count, total_latency_ms),
        p95_latency_ms,
        fallback_count,
        fallback_rate: fallback_rate(request_count, fallback_count),
        ..UsageSummary::default()
    }
}

fn average_latency_ms(request_count: i64, total_latency_ms: i64) -> Option<f64> {
    if request_count <= 0 {
        None
    } else {
        Some(total_latency_ms as f64 / request_count as f64)
    }
}

fn usage_breakdown_sort_column(sort_by: Option<&str>) -> &'static str {
    match sort_by {
        Some("cost") => "estimated_cost_usd",
        Some("failures") => "failure_count",
        Some("success") => "success_count",
        Some("latency") => "total_latency_ms",
        Some("tokens") => "total_tokens",
        Some("fallbacks") => "fallback_count",
        Some("requests") => "request_count",
        _ => "request_count",
    }
}

fn usage_event_sort_column(sort_by: Option<&str>) -> &'static str {
    match sort_by {
        Some("cost") => "u.estimated_cost",
        Some("latency") => "u.latency_ms",
        Some("tokens") => "u.total_tokens",
        Some("status_code") => "u.status_code",
        Some("created_at") => "u.created_at",
        _ => "u.created_at",
    }
}

fn usage_filter_value_column(field: &str) -> Option<&'static str> {
    match field {
        "route" => Some("route"),
        "provider" => Some("provider"),
        "service" => Some("service_name"),
        "endpoint" => Some("COALESCE(endpoint_template, endpoint_path)"),
        "model" => Some("model"),
        "task_id" => Some("task_id"),
        "run_id" => Some("run_id"),
        _ => None,
    }
}

fn usage_sort_desc(sort_order: Option<&str>) -> bool {
    !matches!(sort_order, Some("asc"))
}

fn fallback_rate(request_count: i64, fallback_count: i64) -> f64 {
    if request_count <= 0 {
        0.0
    } else {
        fallback_count as f64 / request_count as f64
    }
}

fn provider_str(provider: Provider) -> &'static str {
    provider.as_str()
}

fn route_str(route: Route) -> &'static str {
    route.as_str()
}

fn provider_health_status_str(status: ProviderHealthStatus) -> &'static str {
    match status {
        ProviderHealthStatus::Healthy => "healthy",
        ProviderHealthStatus::Degraded => "degraded",
        ProviderHealthStatus::Unhealthy => "unhealthy",
        ProviderHealthStatus::Unknown => "unknown",
    }
}

fn parse_provider_health_status(value: &str) -> GatewayResult<ProviderHealthStatus> {
    match value {
        "healthy" => Ok(ProviderHealthStatus::Healthy),
        "degraded" => Ok(ProviderHealthStatus::Degraded),
        "unhealthy" => Ok(ProviderHealthStatus::Unhealthy),
        "unknown" => Ok(ProviderHealthStatus::Unknown),
        _ => Err(GatewayError::StoreUnavailable),
    }
}

fn circuit_state_str(state: CircuitBreakerState) -> &'static str {
    match state {
        CircuitBreakerState::Closed => "closed",
        CircuitBreakerState::Open => "open",
        CircuitBreakerState::HalfOpen => "half_open",
    }
}

fn parse_circuit_state(value: &str) -> GatewayResult<CircuitBreakerState> {
    match value {
        "closed" => Ok(CircuitBreakerState::Closed),
        "open" => Ok(CircuitBreakerState::Open),
        "half_open" => Ok(CircuitBreakerState::HalfOpen),
        _ => Err(GatewayError::StoreUnavailable),
    }
}

fn provider_health_state_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<ProviderHealthState> {
    let provider: String = row
        .try_get("provider")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let status: String = row
        .try_get("status")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let circuit_state: String = row
        .try_get("circuit_state")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    Ok(ProviderHealthState {
        name: row
            .try_get("name")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        provider: parse_provider_value(&provider)?,
        status: parse_provider_health_status(&status)?,
        circuit_state: parse_circuit_state(&circuit_state)?,
        active_check_ok: row.try_get("active_check_ok").ok().flatten(),
        passive_success_count: row
            .try_get("passive_success_count")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        passive_failure_count: row
            .try_get("passive_failure_count")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        consecutive_failures: row
            .try_get("consecutive_failures")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        average_latency_ms: row.try_get("average_latency_ms").ok().flatten(),
        last_error_code: row.try_get("last_error_code").ok().flatten(),
        cooldown_until: row.try_get("cooldown_until").ok().flatten(),
        checked_at: row.try_get("checked_at").ok().flatten(),
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn debug_bundle_from_row(row: &sqlx::postgres::PgRow) -> GatewayResult<DebugBundle> {
    let route: Option<String> = row.try_get("route").ok().flatten();
    let provider: Option<String> = row.try_get("provider").ok().flatten();
    let policy_trace: Json<Vec<String>> = row
        .try_get("policy_trace")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let guardrail_trace: Json<Vec<String>> = row
        .try_get("guardrail_trace")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let selection_trace: Json<Vec<String>> = row
        .try_get("selection_trace")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let fallback_history: Json<Vec<FallbackAttempt>> = row
        .try_get("fallback_history")
        .map_err(|_| GatewayError::StoreUnavailable)?;

    Ok(DebugBundle {
        request_id: row
            .try_get("request_id")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        project_id: row.try_get("project_id").ok().flatten(),
        route: route.as_deref().map(parse_route_value).transpose()?,
        provider: provider.as_deref().map(parse_provider_value).transpose()?,
        service_name: row.try_get("service_name").ok().flatten(),
        trace_id: row.try_get("trace_id").ok().flatten(),
        policy_trace: policy_trace.0,
        guardrail_trace: guardrail_trace.0,
        selection_trace: selection_trace.0,
        fallback_history: fallback_history.0,
        upstream_latency_ms: row.try_get("upstream_latency_ms").ok().flatten(),
        request_hash: row.try_get("request_hash").ok().flatten(),
        response_hash: row.try_get("response_hash").ok().flatten(),
        redaction_version: row
            .try_get("redaction_version")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

fn service_registry_snapshot_from_row(
    row: &sqlx::postgres::PgRow,
) -> GatewayResult<ServiceRegistrySnapshot> {
    let diff: Json<ServiceImportDiff> = row
        .try_get("diff")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    let services_json: Json<serde_json::Value> = row
        .try_get("services_json")
        .map_err(|_| GatewayError::StoreUnavailable)?;
    Ok(ServiceRegistrySnapshot {
        version: row
            .try_get("version")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        source: row
            .try_get("source")
            .map_err(|_| GatewayError::StoreUnavailable)?,
        diff: diff.0,
        services_json: services_json.0,
        activated_at: row.try_get("activated_at").ok().flatten(),
        rolled_back_from_version: row.try_get("rolled_back_from_version").ok().flatten(),
        created_at: row
            .try_get("created_at")
            .map_err(|_| GatewayError::StoreUnavailable)?,
    })
}

#[async_trait]
impl PortalAccessStore for PostgresStore {
    async fn upsert_oidc_member(
        &self,
        identity: &EntraIdentityContext,
        bootstrap_policy: &PortalAdminBootstrapPolicy,
        now: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<PortalMember> {
        let login = PortalMemberLogin::from_identity(identity, bootstrap_policy)?;
        sqlx::query(
            r#"
            INSERT INTO portal_members (
                tenant_id, object_id, email, display_name, status, roles, last_sign_in_at
            )
            VALUES (
                $1,
                $2,
                $3,
                $4,
                CASE WHEN $5 THEN 'active' ELSE 'pending' END,
                CASE WHEN $5 THEN ARRAY[$6]::text[] ELSE ARRAY[]::text[] END,
                $7
            )
            ON CONFLICT (tenant_id, object_id) DO UPDATE SET
                email = COALESCE(EXCLUDED.email, portal_members.email),
                display_name = COALESCE(EXCLUDED.display_name, portal_members.display_name),
                status = CASE
                    WHEN $5 AND portal_members.status = 'pending' THEN 'active'
                    ELSE portal_members.status
                END,
                roles = CASE
                    WHEN $5 AND portal_members.status = 'pending'
                        THEN array_append(array_remove(portal_members.roles, $6), $6)
                    ELSE portal_members.roles
                END,
                last_sign_in_at = EXCLUDED.last_sign_in_at,
                updated_at = now()
            RETURNING *
            "#,
        )
        .bind(&login.tenant_id)
        .bind(&login.object_id)
        .bind(login.email.as_deref())
        .bind(login.display_name.as_deref())
        .bind(login.bootstrap_admin)
        .bind(PORTAL_ROLE_ADMIN)
        .bind(now)
        .fetch_one(&self.pool)
        .await
        .and_then(|row| portal_member_from_row(&row))
        .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn list_members(&self) -> GatewayResult<Vec<PortalMember>> {
        sqlx::query("SELECT * FROM portal_members ORDER BY created_at DESC, id")
            .fetch_all(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?
            .iter()
            .map(portal_member_from_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn get_member(&self, member_id: Uuid) -> GatewayResult<Option<PortalMember>> {
        sqlx::query("SELECT * FROM portal_members WHERE id = $1")
            .bind(member_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?
            .map(|row| portal_member_from_row(&row))
            .transpose()
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn patch_member(
        &self,
        member_id: Uuid,
        patch: MemberPatchRequest,
    ) -> GatewayResult<Option<PortalMember>> {
        let status = patch.status.map(MemberStatus::as_str);
        sqlx::query(
            r#"
            UPDATE portal_members
            SET status = COALESCE($2, status),
                roles = CASE
                    WHEN $3::boolean IS NULL THEN roles
                    WHEN $3 THEN array_append(array_remove(roles, $4), $4)
                    ELSE array_remove(roles, $4)
                END,
                updated_at = now()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(member_id)
        .bind(status)
        .bind(patch.admin)
        .bind(PORTAL_ROLE_ADMIN)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .map(|row| portal_member_from_row(&row))
        .transpose()
        .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn list_service_memberships(
        &self,
        member_id: Uuid,
    ) -> GatewayResult<Vec<ServiceMembership>> {
        sqlx::query("SELECT * FROM service_memberships WHERE member_id = $1 ORDER BY service_name")
            .bind(member_id)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?
            .iter()
            .map(service_membership_from_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn upsert_service_membership(
        &self,
        member_id: Uuid,
        request: ServiceMembershipUpsertRequest,
    ) -> GatewayResult<ServiceMembership> {
        if request.service_name.trim().is_empty() {
            return Err(GatewayError::InvalidAccessPayload);
        }
        sqlx::query(
            r#"
            INSERT INTO service_memberships (member_id, service_name, role)
            VALUES ($1, $2, $3)
            ON CONFLICT (member_id, service_name) DO UPDATE SET
                role = EXCLUDED.role,
                updated_at = now()
            RETURNING *
            "#,
        )
        .bind(member_id)
        .bind(request.service_name.trim())
        .bind(request.role.as_str())
        .fetch_one(&self.pool)
        .await
        .and_then(|row| service_membership_from_row(&row))
        .map_err(|error| {
            if is_foreign_key_violation(&error) {
                GatewayError::InvalidAccessPayload
            } else {
                GatewayError::StoreUnavailable
            }
        })
    }

    async fn delete_service_membership(
        &self,
        member_id: Uuid,
        service_name: &str,
    ) -> GatewayResult<bool> {
        sqlx::query("DELETE FROM service_memberships WHERE member_id = $1 AND service_name = $2")
            .bind(member_id)
            .bind(service_name)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected() > 0)
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn list_project_memberships(
        &self,
        member_id: Uuid,
    ) -> GatewayResult<Vec<ProjectMembership>> {
        sqlx::query("SELECT * FROM project_memberships WHERE member_id = $1 ORDER BY project_id")
            .bind(member_id)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?
            .iter()
            .map(project_membership_from_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn upsert_project_membership(
        &self,
        member_id: Uuid,
        request: ProjectMembershipUpsertRequest,
    ) -> GatewayResult<ProjectMembership> {
        sqlx::query(
            r#"
            INSERT INTO project_memberships (member_id, project_id, role)
            VALUES ($1, $2, $3)
            ON CONFLICT (member_id, project_id) DO UPDATE SET
                role = EXCLUDED.role,
                updated_at = now()
            RETURNING *
            "#,
        )
        .bind(member_id)
        .bind(request.project_id)
        .bind(request.role.as_str())
        .fetch_one(&self.pool)
        .await
        .and_then(|row| project_membership_from_row(&row))
        .map_err(|error| {
            if is_foreign_key_violation(&error) {
                GatewayError::InvalidAccessPayload
            } else {
                GatewayError::StoreUnavailable
            }
        })
    }

    async fn delete_project_membership(
        &self,
        member_id: Uuid,
        project_id: Uuid,
    ) -> GatewayResult<bool> {
        sqlx::query("DELETE FROM project_memberships WHERE member_id = $1 AND project_id = $2")
            .bind(member_id)
            .bind(project_id)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected() > 0)
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn list_managed_identities(&self) -> GatewayResult<Vec<ManagedIdentityBinding>> {
        sqlx::query("SELECT * FROM managed_identity_bindings ORDER BY display_name, id")
            .fetch_all(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?
            .iter()
            .map(managed_identity_from_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn create_managed_identity(
        &self,
        request: ManagedIdentityCreateRequest,
    ) -> GatewayResult<ManagedIdentityBinding> {
        validate_managed_identity_fields(
            &request.tenant_id,
            &request.client_id,
            &request.display_name,
            &request.service_name,
            &request.required_role,
        )?;
        sqlx::query(
            r#"
            INSERT INTO managed_identity_bindings (
                tenant_id, client_id, object_id, display_name, service_name,
                required_role, enabled
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            RETURNING *
            "#,
        )
        .bind(request.tenant_id.trim())
        .bind(request.client_id.trim())
        .bind(
            request
                .object_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty()),
        )
        .bind(request.display_name.trim())
        .bind(request.service_name.trim())
        .bind(request.required_role.trim())
        .bind(request.enabled)
        .fetch_one(&self.pool)
        .await
        .and_then(|row| managed_identity_from_row(&row))
        .map_err(|error| {
            if is_unique_violation_on(&error, "managed_identity_binding_unique")
                || is_foreign_key_violation(&error)
            {
                GatewayError::InvalidAccessPayload
            } else {
                GatewayError::StoreUnavailable
            }
        })
    }

    async fn patch_managed_identity(
        &self,
        identity_id: Uuid,
        patch: ManagedIdentityPatchRequest,
    ) -> GatewayResult<Option<ManagedIdentityBinding>> {
        if patch
            .display_name
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
            || patch
                .service_name
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
            || patch
                .required_role
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
        {
            return Err(GatewayError::InvalidAccessPayload);
        }
        let object_id_present = patch.object_id.is_some();
        let object_id = patch.object_id.flatten();
        sqlx::query(
            r#"
            UPDATE managed_identity_bindings
            SET display_name = COALESCE($2, display_name),
                object_id = CASE WHEN $3 THEN $4 ELSE object_id END,
                service_name = COALESCE($5, service_name),
                required_role = COALESCE($6, required_role),
                enabled = COALESCE($7, enabled),
                updated_at = now()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(identity_id)
        .bind(patch.display_name.map(|value| value.trim().to_owned()))
        .bind(object_id_present)
        .bind(
            object_id
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
        )
        .bind(patch.service_name.map(|value| value.trim().to_owned()))
        .bind(patch.required_role.map(|value| value.trim().to_owned()))
        .bind(patch.enabled)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| {
            if is_unique_violation_on(&error, "managed_identity_binding_unique")
                || is_foreign_key_violation(&error)
            {
                GatewayError::InvalidAccessPayload
            } else {
                GatewayError::StoreUnavailable
            }
        })?
        .map(|row| managed_identity_from_row(&row))
        .transpose()
        .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn delete_managed_identity(&self, identity_id: Uuid) -> GatewayResult<bool> {
        sqlx::query("DELETE FROM managed_identity_bindings WHERE id = $1")
            .bind(identity_id)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected() > 0)
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn list_managed_identity_projects(
        &self,
    ) -> GatewayResult<Vec<ManagedIdentityProjectBinding>> {
        sqlx::query("SELECT * FROM managed_identity_project_bindings ORDER BY display_name, id")
            .fetch_all(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?
            .iter()
            .map(managed_identity_project_from_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn create_managed_identity_project(
        &self,
        request: ManagedIdentityProjectCreateRequest,
    ) -> GatewayResult<ManagedIdentityProjectBinding> {
        validate_managed_identity_project_fields(
            &request.tenant_id,
            &request.client_id,
            &request.display_name,
            &request.required_role,
        )?;
        sqlx::query(
            r#"
            INSERT INTO managed_identity_project_bindings (
                tenant_id, client_id, object_id, display_name, project_id,
                required_role, enabled
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            RETURNING *
            "#,
        )
        .bind(request.tenant_id.trim())
        .bind(request.client_id.trim())
        .bind(
            request
                .object_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty()),
        )
        .bind(request.display_name.trim())
        .bind(request.project_id)
        .bind(request.required_role.trim())
        .bind(request.enabled)
        .fetch_one(&self.pool)
        .await
        .and_then(|row| managed_identity_project_from_row(&row))
        .map_err(|error| {
            if is_unique_violation_on(&error, "managed_identity_project_binding_unique")
                || is_foreign_key_violation(&error)
            {
                GatewayError::InvalidAccessPayload
            } else {
                GatewayError::StoreUnavailable
            }
        })
    }

    async fn patch_managed_identity_project(
        &self,
        identity_id: Uuid,
        patch: ManagedIdentityProjectPatchRequest,
    ) -> GatewayResult<Option<ManagedIdentityProjectBinding>> {
        if patch
            .display_name
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
            || patch
                .required_role
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
        {
            return Err(GatewayError::InvalidAccessPayload);
        }
        let object_id_present = patch.object_id.is_some();
        let object_id = patch.object_id.flatten();
        sqlx::query(
            r#"
            UPDATE managed_identity_project_bindings
            SET display_name = COALESCE($2, display_name),
                object_id = CASE WHEN $3 THEN $4 ELSE object_id END,
                project_id = COALESCE($5, project_id),
                required_role = COALESCE($6, required_role),
                enabled = COALESCE($7, enabled),
                updated_at = now()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(identity_id)
        .bind(patch.display_name.map(|value| value.trim().to_owned()))
        .bind(object_id_present)
        .bind(
            object_id
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
        )
        .bind(patch.project_id)
        .bind(patch.required_role.map(|value| value.trim().to_owned()))
        .bind(patch.enabled)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| {
            if is_unique_violation_on(&error, "managed_identity_project_binding_unique")
                || is_foreign_key_violation(&error)
            {
                GatewayError::InvalidAccessPayload
            } else {
                GatewayError::StoreUnavailable
            }
        })?
        .map(|row| managed_identity_project_from_row(&row))
        .transpose()
        .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn delete_managed_identity_project(&self, identity_id: Uuid) -> GatewayResult<bool> {
        sqlx::query("DELETE FROM managed_identity_project_bindings WHERE id = $1")
            .bind(identity_id)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected() > 0)
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn create_oidc_login_transaction(
        &self,
        transaction: OidcLoginTransaction,
    ) -> GatewayResult<()> {
        let mut database_transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        sqlx::query("DELETE FROM oidc_login_transactions WHERE expires_at <= now()")
            .execute(&mut *database_transaction)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        sqlx::query(
            r#"
            INSERT INTO oidc_login_transactions (
                state_hash, binding_hash, nonce, pkce_verifier, return_to, expires_at
            ) VALUES ($1, $2, $3, $4, $5, $6)
            "#,
        )
        .bind(transaction.state_hash)
        .bind(transaction.binding_hash)
        .bind(transaction.nonce)
        .bind(transaction.pkce_verifier)
        .bind(transaction.return_to)
        .bind(transaction.expires_at)
        .execute(&mut *database_transaction)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        database_transaction
            .commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn consume_oidc_login_transaction(
        &self,
        state_hash: &str,
        binding_hash: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<Option<OidcLoginTransaction>> {
        sqlx::query(
            r#"
            DELETE FROM oidc_login_transactions
            WHERE state_hash = $1 AND binding_hash = $2 AND expires_at > $3
            RETURNING state_hash, binding_hash, nonce, pkce_verifier, return_to, expires_at
            "#,
        )
        .bind(state_hash)
        .bind(binding_hash)
        .bind(now)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .map(|row| {
            Ok(OidcLoginTransaction {
                state_hash: row.try_get("state_hash")?,
                binding_hash: row.try_get("binding_hash")?,
                nonce: row.try_get("nonce")?,
                pkce_verifier: row.try_get("pkce_verifier")?,
                return_to: row.try_get("return_to")?,
                expires_at: row.try_get("expires_at")?,
            })
        })
        .transpose()
        .map_err(|_: sqlx::Error| GatewayError::StoreUnavailable)
    }

    async fn create_portal_session(&self, session: NewPortalSession) -> GatewayResult<()> {
        let mut database_transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        sqlx::query("DELETE FROM portal_sessions WHERE expires_at <= now()")
            .execute(&mut *database_transaction)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        sqlx::query(
            r#"
            INSERT INTO portal_sessions (session_hash, member_id, csrf_hash, expires_at)
            VALUES ($1, $2, $3, $4)
            "#,
        )
        .bind(session.session_hash)
        .bind(session.member_id)
        .bind(session.csrf_hash)
        .bind(session.expires_at)
        .execute(&mut *database_transaction)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        database_transaction
            .commit()
            .await
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn resolve_portal_session(
        &self,
        session_hash: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<Option<StoredPortalSession>> {
        let row = sqlx::query(
            r#"
            UPDATE portal_sessions s
            SET last_seen_at = $2
            FROM portal_members m
            WHERE s.session_hash = $1
              AND s.expires_at > $2
              AND m.id = s.member_id
            RETURNING
                s.session_hash,
                s.csrf_hash,
                s.expires_at,
                s.last_seen_at,
                m.id,
                m.tenant_id,
                m.object_id,
                m.email,
                m.display_name,
                m.status,
                m.roles,
                m.last_sign_in_at,
                m.created_at,
                m.updated_at
            "#,
        )
        .bind(session_hash)
        .bind(now)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        row.map(|row| {
            Ok(StoredPortalSession {
                session_hash: row.try_get("session_hash")?,
                csrf_hash: row.try_get("csrf_hash")?,
                expires_at: row.try_get("expires_at")?,
                last_seen_at: row.try_get("last_seen_at")?,
                member: portal_member_from_row(&row)?,
            })
        })
        .transpose()
        .map_err(|_: sqlx::Error| GatewayError::StoreUnavailable)
    }

    async fn delete_portal_session(&self, session_hash: &str) -> GatewayResult<bool> {
        sqlx::query("DELETE FROM portal_sessions WHERE session_hash = $1")
            .bind(session_hash)
            .execute(&self.pool)
            .await
            .map(|result| result.rows_affected() > 0)
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn member_service_role(
        &self,
        member_id: Uuid,
        service_name: &str,
    ) -> GatewayResult<Option<ServiceMemberRole>> {
        sqlx::query_scalar::<_, String>(
            r#"
            SELECT sm.role
            FROM service_memberships sm
            INNER JOIN portal_members m ON m.id = sm.member_id
            INNER JOIN service_registrations s ON s.name = sm.service_name
            WHERE sm.member_id = $1
              AND sm.service_name = $2
              AND m.status = 'active'
              AND s.enabled = true
            "#,
        )
        .bind(member_id)
        .bind(service_name)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .map(|role| ServiceMemberRole::parse(&role))
        .transpose()
    }

    async fn member_project_role(
        &self,
        member_id: Uuid,
        project_id: Uuid,
    ) -> GatewayResult<Option<ServiceMemberRole>> {
        sqlx::query_scalar::<_, String>(
            r#"
            SELECT pm.role
            FROM project_memberships pm
            INNER JOIN portal_members m ON m.id = pm.member_id
            INNER JOIN projects p ON p.id = pm.project_id
            WHERE pm.member_id = $1
              AND pm.project_id = $2
              AND m.status = 'active'
            "#,
        )
        .bind(member_id)
        .bind(project_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .map(|role| ServiceMemberRole::parse(&role))
        .transpose()
    }

    async fn workload_service_binding(
        &self,
        tenant_id: &str,
        client_id: &str,
        object_id: Option<&str>,
        service_name: &str,
        token_roles: &[String],
    ) -> GatewayResult<Option<ManagedIdentityBinding>> {
        let row = sqlx::query(
            r#"
            SELECT b.*
            FROM managed_identity_bindings b
            INNER JOIN service_registrations s ON s.name = b.service_name
            WHERE b.tenant_id = $1
              AND b.client_id = $2
              AND b.service_name = $3
              AND b.enabled = true
              AND s.enabled = true
              AND (b.object_id IS NULL OR b.object_id = $4)
            "#,
        )
        .bind(tenant_id)
        .bind(client_id)
        .bind(service_name)
        .bind(object_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        let binding = row
            .map(|row| managed_identity_from_row(&row))
            .transpose()
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(binding.filter(|binding| {
            token_roles
                .iter()
                .any(|role| role == &binding.required_role)
        }))
    }

    async fn workload_projects(
        &self,
        tenant_id: &str,
        client_id: &str,
        object_id: Option<&str>,
        token_roles: &[String],
    ) -> GatewayResult<Vec<ProjectResponse>> {
        sqlx::query(
            r#"
            SELECT p.id, p.name, p.created_at, p.updated_at,
                ARRAY(
                    SELECT service_name FROM project_service_links
                    WHERE project_id = p.id ORDER BY service_name
                ) AS service_names
            FROM projects p
            WHERE EXISTS (
                SELECT 1 FROM managed_identity_project_bindings b
                WHERE b.project_id = p.id
                  AND b.tenant_id = $1 AND b.client_id = $2
                  AND (b.object_id IS NULL OR b.object_id = $3)
                  AND b.enabled = true
                  AND b.required_role = ANY($4::text[])
            )
            ORDER BY p.name, p.id
            "#,
        )
        .bind(tenant_id)
        .bind(client_id)
        .bind(object_id)
        .bind(token_roles)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?
        .into_iter()
        .map(project_response_from_row)
        .collect()
    }

    async fn list_project_keys(&self, project_id: Uuid) -> GatewayResult<Vec<OwnerProjectKey>> {
        let rows = sqlx::query(
            r#"
            SELECT id, project_id, name, key_prefix, disabled, revoked_at, expires_at
            FROM api_keys WHERE project_id = $1
            ORDER BY created_at, id
            "#,
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        rows.into_iter()
            .map(|row| {
                Ok(OwnerProjectKey {
                    id: row.try_get("id")?,
                    project_id: row.try_get("project_id")?,
                    name: row.try_get("name")?,
                    key_prefix: row.try_get("key_prefix")?,
                    disabled: row.try_get("disabled")?,
                    revoked_at: row.try_get("revoked_at")?,
                    expires_at: row.try_get("expires_at")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
            .map_err(|_| GatewayError::StoreUnavailable)
    }

    async fn workload_project_binding(
        &self,
        tenant_id: &str,
        client_id: &str,
        object_id: Option<&str>,
        project_id: Uuid,
        token_roles: &[String],
    ) -> GatewayResult<Option<ManagedIdentityProjectBinding>> {
        let row = sqlx::query(
            r#"
            SELECT b.*
            FROM managed_identity_project_bindings b
            INNER JOIN projects p ON p.id = b.project_id
            WHERE b.tenant_id = $1
              AND b.client_id = $2
              AND b.project_id = $3
              AND b.enabled = true
              AND (b.object_id IS NULL OR b.object_id = $4)
            "#,
        )
        .bind(tenant_id)
        .bind(client_id)
        .bind(project_id)
        .bind(object_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| GatewayError::StoreUnavailable)?;
        let binding = row
            .map(|row| managed_identity_project_from_row(&row))
            .transpose()
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(binding.filter(|binding| {
            token_roles
                .iter()
                .any(|role| role == &binding.required_role)
        }))
    }
}

fn portal_member_from_row(row: &sqlx::postgres::PgRow) -> Result<PortalMember, sqlx::Error> {
    let status: String = row.try_get("status")?;
    Ok(PortalMember {
        id: row.try_get("id")?,
        tenant_id: row.try_get("tenant_id")?,
        object_id: row.try_get("object_id")?,
        email: row.try_get("email")?,
        display_name: row.try_get("display_name")?,
        status: MemberStatus::parse(&status).map_err(|_| sqlx::Error::ColumnDecode {
            index: "status".into(),
            source: "invalid portal member status".into(),
        })?,
        roles: row.try_get("roles")?,
        last_sign_in_at: row.try_get("last_sign_in_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn service_membership_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<ServiceMembership, sqlx::Error> {
    let role: String = row.try_get("role")?;
    Ok(ServiceMembership {
        member_id: row.try_get("member_id")?,
        service_name: row.try_get("service_name")?,
        role: ServiceMemberRole::parse(&role).map_err(|_| sqlx::Error::ColumnDecode {
            index: "role".into(),
            source: "invalid service member role".into(),
        })?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn project_membership_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<ProjectMembership, sqlx::Error> {
    let role: String = row.try_get("role")?;
    Ok(ProjectMembership {
        member_id: row.try_get("member_id")?,
        project_id: row.try_get("project_id")?,
        role: ServiceMemberRole::parse(&role).map_err(|_| sqlx::Error::ColumnDecode {
            index: "role".into(),
            source: "invalid project member role".into(),
        })?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn managed_identity_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<ManagedIdentityBinding, sqlx::Error> {
    Ok(ManagedIdentityBinding {
        id: row.try_get("id")?,
        tenant_id: row.try_get("tenant_id")?,
        client_id: row.try_get("client_id")?,
        object_id: row.try_get("object_id")?,
        display_name: row.try_get("display_name")?,
        service_name: row.try_get("service_name")?,
        required_role: row.try_get("required_role")?,
        enabled: row.try_get("enabled")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn managed_identity_project_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<ManagedIdentityProjectBinding, sqlx::Error> {
    Ok(ManagedIdentityProjectBinding {
        id: row.try_get("id")?,
        tenant_id: row.try_get("tenant_id")?,
        client_id: row.try_get("client_id")?,
        object_id: row.try_get("object_id")?,
        display_name: row.try_get("display_name")?,
        project_id: row.try_get("project_id")?,
        required_role: row.try_get("required_role")?,
        enabled: row.try_get("enabled")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn validate_managed_identity_fields(
    tenant_id: &str,
    client_id: &str,
    display_name: &str,
    service_name: &str,
    required_role: &str,
) -> GatewayResult<()> {
    if [
        tenant_id,
        client_id,
        display_name,
        service_name,
        required_role,
    ]
    .iter()
    .any(|value| value.trim().is_empty())
    {
        return Err(GatewayError::InvalidAccessPayload);
    }
    Ok(())
}

fn validate_managed_identity_project_fields(
    tenant_id: &str,
    client_id: &str,
    display_name: &str,
    required_role: &str,
) -> GatewayResult<()> {
    if [tenant_id, client_id, display_name, required_role]
        .iter()
        .any(|value| value.trim().is_empty())
    {
        return Err(GatewayError::InvalidAccessPayload);
    }
    Ok(())
}

#[async_trait]
impl gateway_core::traffic::TrafficStore for PostgresStore {
    async fn insert_traffic(
        &self,
        request: &gateway_core::traffic::TrafficRequest,
    ) -> GatewayResult<()> {
        sqlx::query("INSERT INTO request_traffic (id, instance_id, request_id, started_at, project_id, key_id, service, client_status, failed, record, completed_at, protocol) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) ON CONFLICT (id) DO UPDATE SET record = EXCLUDED.record, failed = EXCLUDED.failed, client_status = EXCLUDED.client_status, completed_at = EXCLUDED.completed_at, protocol = EXCLUDED.protocol")
            .bind(request.id).bind(&request.instance_id).bind(&request.request_id)
            .bind(request.started_at).bind(request.project_id).bind(request.key_id)
            .bind(&request.service).bind(request.client_status.map(i32::from))
            .bind(request.diagnostics.failure_code.is_some())
            .bind(sqlx::types::Json(request)).bind(request.completed_at)
            .bind((request.protocol() != "unknown").then_some(request.protocol()))
            .execute(&self.pool).await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        Ok(())
    }

    async fn traffic_history(
        &self,
        query: gateway_core::traffic::TrafficQuery,
    ) -> GatewayResult<Vec<gateway_core::traffic::TrafficRequest>> {
        query.validate()?;
        let completed_time = query.time_basis.as_deref() == Some("completed");
        let time_column = if completed_time {
            "completed_at"
        } else {
            "started_at"
        };
        let mut sql =
            QueryBuilder::<Postgres>::new("SELECT record FROM request_traffic WHERE TRUE");
        if let Some(value) = query.id {
            sql.push(" AND id = ").push_bind(value);
        }
        if let Some(value) = query.request_id {
            sql.push(" AND request_id = ").push_bind(value);
        }
        if let Some(value) = query.service {
            sql.push(" AND service = ").push_bind(value);
        }
        if let Some(value) = query.project_id {
            sql.push(" AND project_id = ").push_bind(value);
        }
        if let Some(value) = query.key_id {
            sql.push(" AND key_id = ").push_bind(value);
        }
        if let Some(value) = query.protocol {
            let legacy_protocol = "CASE WHEN record #>> '{diagnostics,protocol}' IN ('http','websocket') THEN record #>> '{diagnostics,protocol}' WHEN jsonb_typeof(record #> '{diagnostics,websocket}') = 'object' THEN 'websocket' ELSE NULL END";
            if value == "unknown" {
                sql.push(" AND protocol IS NULL AND (")
                    .push(legacy_protocol)
                    .push(") IS NULL");
            } else {
                sql.push(" AND (protocol = ")
                    .push_bind(value.clone())
                    .push(" OR (protocol IS NULL AND (")
                    .push(legacy_protocol)
                    .push(") = ")
                    .push_bind(value)
                    .push("))");
            }
        }
        if let Some(value) = query.status {
            sql.push(" AND client_status = ")
                .push_bind(i32::from(value));
        }
        if let Some(value) = query.failure_code {
            sql.push(" AND record #>> '{diagnostics,failure_code}' = ")
                .push_bind(value);
        }
        if query.failures_only == Some(true) {
            sql.push(" AND failed");
        }
        // Default lookback bounds ordinary queries; operators can specify a range.
        if query.id.is_none() || query.from.is_some() {
            sql.push(" AND ")
                .push(time_column)
                .push(" >= ")
                .push_bind(query.from.unwrap_or_else(|| {
                    chrono::Utc::now()
                        - if completed_time {
                            chrono::Duration::minutes(30)
                        } else {
                            chrono::Duration::days(1)
                        }
                }));
        }
        if let Some(value) = query.to {
            sql.push(" AND ")
                .push(time_column)
                .push(" <= ")
                .push_bind(value);
        }
        if let Some((time, id)) = query.before.zip(query.before_id) {
            sql.push(" AND (")
                .push(time_column)
                .push(", id) < (")
                .push_bind(time)
                .push(",")
                .push_bind(id)
                .push(")");
        }
        sql.push(" ORDER BY ")
            .push(time_column)
            .push(" DESC, id DESC LIMIT ")
            .push_bind(query.limit.unwrap_or(100));
        let rows = sql
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(|_| GatewayError::StoreUnavailable)?;
        rows.into_iter()
            .map(|row| {
                row.try_get::<sqlx::types::Json<gateway_core::traffic::TrafficRequest>, _>("record")
                    .map(|value| value.0)
                    .map_err(|_| GatewayError::StoreUnavailable)
            })
            .collect()
    }
}

fn profile_write_error(error: sqlx::Error) -> GatewayError {
    match error.as_database_error().and_then(|e| e.code()).as_deref() {
        Some("40001") => GatewayError::AuthenticationProfileConflict,
        Some("22023") => GatewayError::InvalidServicePayload,
        _ => GatewayError::StoreUnavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use gateway_core::PolicyLookup;
    use http::Method;

    #[test]
    fn profile_write_transport_errors_remain_unavailable() {
        assert_eq!(
            profile_write_error(sqlx::Error::PoolClosed),
            GatewayError::StoreUnavailable
        );
    }

    #[test]
    fn summary_from_row_preserves_zero_cost_aggregate() {
        let summary = summary_from_row((0, 0, 0, 0, 0, 0, Some(0.0), 0, None, 0));

        assert_eq!(summary.estimated_cost_usd, Some(0.0));
    }

    #[test]
    fn budget_counter_windows_use_current_utc_day_and_month() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-05-22T16:45:11Z")
            .expect("time")
            .with_timezone(&chrono::Utc);

        let (day_start, month_start) = budget_counter_windows(now).expect("windows");

        assert_eq!(day_start.to_rfc3339(), "2026-05-22T00:00:00+00:00");
        assert_eq!(month_start.to_rfc3339(), "2026-05-01T00:00:00+00:00");
    }

    #[test]
    fn usage_filters_emit_complete_sql_predicates() {
        let mut builder = QueryBuilder::<Postgres>::new("SELECT * FROM usage_events u");
        let query = UsageQuery {
            project_id: Some(
                Uuid::parse_str("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").expect("uuid"),
            ),
            key_id: Some(Uuid::parse_str("33333333-3333-4333-8333-333333333333").expect("uuid")),
            route: Some("/v1/responses".to_owned()),
            min_cost_usd: Some(0.01),
            ..UsageQuery::default()
        };
        append_usage_filters_with_alias(&mut builder, &query, "u");

        let sql = builder.sql().as_str().to_owned();

        assert!(sql.contains(
            "WHERE true AND u.project_id = $1 AND u.key_id = $2 AND u.route = $3 AND u.estimated_cost >= $4"
        ));
        assert!(!sql.contains("u.project_id AND  ="));
        assert!(!sql.contains("u.route AND  ="));
    }

    #[test]
    fn usage_export_order_has_a_unique_tie_breaker() {
        let mut builder = QueryBuilder::<Postgres>::new("SELECT * FROM usage_events u");
        append_usage_export_order(&mut builder);

        assert!(builder
            .sql()
            .as_str()
            .ends_with("ORDER BY u.created_at ASC, u.request_id ASC, u.id ASC"));
    }

    #[tokio::test]
    async fn usage_pool_bounds_server_work_without_reserving_primary_connections() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            return;
        };
        let store = PostgresStore::connect(&url).await.unwrap();
        let before: String = sqlx::query_scalar("SHOW statement_timeout")
            .fetch_one(store.pool())
            .await
            .unwrap();
        let primary_plan_mode: String = sqlx::query_scalar("SHOW plan_cache_mode")
            .fetch_one(store.pool())
            .await
            .unwrap();
        let mut leases = Vec::new();
        for _ in 0..4 {
            let mut connection = store.usage_pool.acquire().await.unwrap();
            let timeout: String = sqlx::query_scalar("SHOW statement_timeout")
                .fetch_one(&mut *connection)
                .await
                .unwrap();
            assert_eq!(timeout, "15s");
            let plan_mode: String = sqlx::query_scalar("SHOW plan_cache_mode")
                .fetch_one(&mut *connection)
                .await
                .unwrap();
            assert_eq!(plan_mode, "force_custom_plan");
            // Cross PostgreSQL's five-custom-plan decision point on every
            // analytics connection, without depending on timing or table size.
            for value in 0..6_i64 {
                let actual: i64 = sqlx::query_scalar("SELECT $1::bigint AS usage_plan_probe")
                    .bind(value)
                    .fetch_one(&mut *connection)
                    .await
                    .unwrap();
                assert_eq!(actual, value);
            }
            let (generic, custom): (i64, i64) = sqlx::query_as(
                "SELECT generic_plans, custom_plans FROM pg_prepared_statements WHERE statement = 'SELECT $1::bigint AS usage_plan_probe'",
            )
            .fetch_one(&mut *connection)
            .await
            .unwrap();
            assert_eq!((generic, custom), (0, 6));
            leases.push(connection);
        }
        assert!(store.usage_pool.try_acquire().is_none());
        let after: String = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            sqlx::query_scalar("SHOW statement_timeout").fetch_one(store.pool()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            before, after,
            "Usage must not alter primary connection deadlines"
        );
        let after_plan_mode: String = sqlx::query_scalar("SHOW plan_cache_mode")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(primary_plan_mode, after_plan_mode);
        // Exercise the same PostgreSQL timeout setting with a short local test
        // override; SQL cancellation must be enforced by the server itself.
        sqlx::query("BEGIN").execute(&mut *leases[0]).await.unwrap();
        sqlx::query("SET LOCAL statement_timeout = '25ms'")
            .execute(&mut *leases[0])
            .await
            .unwrap();
        let error = sqlx::query("SELECT pg_sleep(1)")
            .execute(&mut *leases[0])
            .await
            .unwrap_err();
        assert_eq!(
            error
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref(),
            Some("57014")
        );
        sqlx::query("ROLLBACK")
            .execute(&mut *leases[0])
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn usage_query_plan_bounds_guardrail_work_to_the_selected_page() {
        use sqlx::Execute;
        let Ok(url) = std::env::var("DATABASE_URL") else {
            return;
        };
        let store = PostgresStore::connect(&url).await.expect("test PostgreSQL");
        let mut connection = store.pool().acquire().await.unwrap();
        // Session-local tables keep the scale observation isolated from other
        // integration lanes and use the same columns/index orders as production.
        sqlx::raw_sql("CREATE TEMP TABLE usage_events (LIKE public.usage_events INCLUDING DEFAULTS); CREATE TEMP TABLE guardrail_execution_events (LIKE public.guardrail_execution_events INCLUDING DEFAULTS); CREATE INDEX ON usage_events (created_at DESC, request_id ASC, id ASC); CREATE INDEX ON guardrail_execution_events (request_id,key_id,project_id);")
            .execute(&mut *connection).await.unwrap();
        sqlx::query("INSERT INTO usage_events (request_id,key_id,project_id,route,provider,status,status_code,latency_ms,created_at) SELECT 'scale-'||n, '00000000-0000-0000-0000-000000000001'::uuid, '00000000-0000-0000-0000-000000000002'::uuid, '/v1/messages','litellm','success',200,10,now()-n*interval '1 millisecond' FROM generate_series(1,100000) n")
            .execute(&mut *connection).await.unwrap();
        sqlx::query("INSERT INTO guardrail_execution_events (request_id,key_id,project_id,guardrail_name,mode,action,failure_policy,latency_ms) SELECT request_id,key_id,project_id,'test','enforce','allow','closed',1 FROM usage_events CROSS JOIN generate_series(1,3)")
            .execute(&mut *connection).await.unwrap();
        sqlx::raw_sql("ANALYZE usage_events; ANALYZE guardrail_execution_events;")
            .execute(&mut *connection)
            .await
            .unwrap();
        let query = UsageQuery::default();
        let mut builder = usage_rows_page_query(&query, false, None, 50, 0);
        let sql = format!(
            "EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {}",
            builder.sql().as_str()
        );
        let arguments = builder.build().take_arguments().unwrap().unwrap();
        // The prefix and query structure are internal; filter values stay bound.
        let plan: serde_json::Value =
            sqlx::query_scalar_with(sqlx::AssertSqlSafe(sql.as_str()), arguments)
                .fetch_one(&mut *connection)
                .await
                .unwrap();
        fn nodes<'a>(node: &'a serde_json::Value, result: &mut Vec<&'a serde_json::Value>) {
            result.push(node);
            if let Some(children) = node["Plans"].as_array() {
                for child in children {
                    nodes(child, result);
                }
            }
        }
        let mut all = Vec::new();
        nodes(&plan[0]["Plan"], &mut all);
        let scans = all
            .iter()
            .filter(|node| node["Relation Name"] == "guardrail_execution_events")
            .collect::<Vec<_>>();
        assert!(!scans.is_empty());
        for scan in scans {
            assert!(
                scan["Actual Loops"].as_u64().unwrap() <= 51,
                "guardrail work escaped the bounded page: {scan}"
            );
            assert!(
                scan["Actual Rows"].as_u64().unwrap() <= 3,
                "guardrail work scanned the ledger: {scan}"
            );
            assert_ne!(scan["Node Type"], "Seq Scan");
        }
        assert!(all.iter().any(
            |node| node["Relation Name"] == "usage_events" && node["Node Type"] == "Index Scan"
        ));
        eprintln!(
            "Usage page plan: 100000 events / 300000 guardrail actions, 50+1 rows; execution={} ms",
            plan[0]["Execution Time"]
        );
        let evidence = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/monitoring-usage-query-plan.json");
        std::fs::write(evidence, serde_json::to_vec_pretty(&serde_json::json!({"events":100000,"guardrail_actions":300000,"page_limit":50,"sql":sql,"plan":plan})).unwrap()).unwrap();
        // TEMP tables persist on pooled connections, so remove them before the
        // connection can return to another test/query.
        sqlx::raw_sql(
            "DROP TABLE pg_temp.guardrail_execution_events; DROP TABLE pg_temp.usage_events;",
        )
        .execute(&mut *connection)
        .await
        .unwrap();
    }

    #[test]
    fn endpoint_filter_uses_bounded_hash_and_exact_verification() {
        let mut builder = QueryBuilder::<Postgres>::new("SELECT * FROM usage_events u");
        let query = UsageQuery {
            endpoint: Some("/jobs/{job_id}".to_owned()),
            ..UsageQuery::default()
        };
        append_usage_filters_with_alias(&mut builder, &query, "u");

        let sql = builder.sql().as_str().to_owned();

        assert!(sql.contains(
            "md5(COALESCE(u.endpoint_template, u.endpoint_path)) = md5($1) AND COALESCE(u.endpoint_template, u.endpoint_path) = $2"
        ));
    }

    #[test]
    fn persistence_mappings_and_complete_filter_sets_cover_every_supported_value() {
        assert_eq!(
            key_owner_type_str(AdminKeyOwnerType::Individual),
            "individual"
        );
        assert_eq!(
            parse_key_owner_type("project").unwrap(),
            AdminKeyOwnerType::Project
        );
        assert_eq!(
            parse_key_owner_type("individual").unwrap(),
            AdminKeyOwnerType::Individual
        );
        assert!(parse_key_owner_type("unknown").is_err());
        for kind in [
            PolicyLayerKind::Global,
            PolicyLayerKind::Project,
            PolicyLayerKind::Team,
            PolicyLayerKind::Key,
            PolicyLayerKind::Route,
            PolicyLayerKind::Model,
        ] {
            assert_eq!(parse_policy_layer_kind(kind.as_str()).unwrap(), kind);
        }
        assert!(parse_policy_layer_kind("unknown").is_err());
        assert_eq!(
            normalize_policy_layer_scope(PolicyLayerKind::Global, Some("ignored".to_owned()))
                .unwrap(),
            None
        );
        assert!(normalize_policy_layer_scope(PolicyLayerKind::Team, None).is_err());
        validate_key_owner(AdminKeyOwnerType::Individual, None).expect("individual owner");
        assert!(validate_key_owner(AdminKeyOwnerType::Individual, Some(Uuid::new_v4())).is_err());

        for mode in [
            ServiceCostMode::Fixed,
            ServiceCostMode::Passthrough,
            ServiceCostMode::None,
        ] {
            assert_eq!(
                parse_service_cost_mode(service_cost_mode_str(mode)).unwrap(),
                mode
            );
        }
        assert!(parse_service_cost_mode("unknown").is_err());
        for source in [ServiceSource::Gateway, ServiceSource::Studio] {
            assert_eq!(
                parse_service_source(service_source_str(source)).unwrap(),
                source
            );
        }
        assert!(parse_service_source("unknown").is_err());
        for status in [
            ServiceSyncStatus::Local,
            ServiceSyncStatus::Synced,
            ServiceSyncStatus::Incomplete,
            ServiceSyncStatus::Stale,
            ServiceSyncStatus::Failed,
        ] {
            assert_eq!(
                parse_service_sync_status(service_sync_status_str(status)).unwrap(),
                status
            );
        }
        assert!(parse_service_sync_status("unknown").is_err());
        assert_eq!(
            service_sync_status_for_runtime(
                Some("http://service"),
                Some("secret"),
                ServiceSyncStatus::Stale
            ),
            ServiceSyncStatus::Stale
        );
        assert_eq!(
            service_sync_status_for_runtime(None, Some("secret"), ServiceSyncStatus::Synced),
            ServiceSyncStatus::Incomplete
        );

        let now = chrono::Utc::now();
        let query = UsageQuery {
            from: Some(now - Duration::hours(1)),
            to: Some(now),
            project_id: Some(Uuid::new_v4()),
            key_id: Some(Uuid::new_v4()),
            route: Some("/v1/responses".to_owned()),
            provider: Some("litellm".to_owned()),
            service: Some("ocr".to_owned()),
            task_id: Some("task".to_owned()),
            run_id: Some("run".to_owned()),
            model: Some("model".to_owned()),
            status: Some("success".to_owned()),
            trace_id: Some("trace".to_owned()),
            min_cost_usd: Some(-1.0),
            ..UsageQuery::default()
        };
        let mut builder = QueryBuilder::<Postgres>::new("SELECT * FROM usage_events");
        append_usage_filters(&mut builder, &query);
        let sql = builder.sql().as_str().to_owned();
        for column in [
            "created_at",
            "project_id",
            "key_id",
            "route",
            "provider",
            "service_name",
            "task_id",
            "run_id",
            "model",
            "status",
            "trace_id",
            "estimated_cost",
        ] {
            assert!(sql.contains(column), "missing usage filter {column}: {sql}");
        }

        let guardrail_query = GuardrailEventQuery {
            from: Some(now - Duration::hours(1)),
            to: Some(now),
            project_id: Some(Uuid::new_v4()),
            key_id: Some(Uuid::new_v4()),
            route: Some("/v1/responses".to_owned()),
            provider: Some("litellm".to_owned()),
            model: Some("model".to_owned()),
            guardrail: Some("pii-redact".to_owned()),
            mode: Some("pre_call".to_owned()),
            action: Some("modify".to_owned()),
            ..GuardrailEventQuery::default()
        };
        let mut builder = QueryBuilder::<Postgres>::new("SELECT * FROM guardrail_events");
        append_guardrail_event_filters(&mut builder, &guardrail_query);
        let sql = builder.sql().as_str().to_owned();
        for column in [
            "created_at",
            "project_id",
            "key_id",
            "route",
            "provider",
            "model",
            "guardrail_name",
            "mode",
            "action",
        ] {
            assert!(
                sql.contains(column),
                "missing guardrail filter {column}: {sql}"
            );
        }

        for status in [
            ProviderHealthStatus::Healthy,
            ProviderHealthStatus::Degraded,
            ProviderHealthStatus::Unhealthy,
            ProviderHealthStatus::Unknown,
        ] {
            assert_eq!(
                parse_provider_health_status(provider_health_status_str(status)).unwrap(),
                status
            );
        }
        assert!(parse_provider_health_status("unknown-status").is_err());
    }

    #[test]
    fn persisted_service_route_patterns_match_exact_and_wildcard_paths() {
        assert!(route_pattern_matches("/summary", "/summary"));
        assert!(route_pattern_matches(
            "/services/demo/*",
            "/services/demo/run"
        ));
        assert!(route_pattern_matches("/services/demo/*", "/services/demo"));
        assert!(!route_pattern_matches("/summary", "/summary/extra"));
    }

    #[test]
    fn linked_service_routes_expand_to_policy_routes() {
        assert_eq!(service_route_policy_route("/summary"), "/summary");
        assert_eq!(service_route_policy_route("/translation"), "/translation");
        assert_eq!(service_route_policy_route("/custom/*"), "/services/*");
    }

    #[test]
    fn parses_anthropic_policy_routes() {
        let routes = parse_routes(&[
            "/v1/messages".to_owned(),
            "/v1/messages/count_tokens".to_owned(),
            "/v1/messages/batches".to_owned(),
            "/v1/messages/batches/*".to_owned(),
            "/v1/messages/batches/*/results".to_owned(),
            "/v1/messages/batches/*/cancel".to_owned(),
            "/v1/models".to_owned(),
        ])
        .expect("routes");

        assert_eq!(
            routes,
            vec![
                Route::AnthropicMessages,
                Route::AnthropicMessagesCountTokens,
                Route::AnthropicMessageBatches,
                Route::AnthropicMessageBatch,
                Route::AnthropicMessageBatchResults,
                Route::AnthropicMessageBatchCancel,
                Route::AnthropicModels,
            ]
        );
    }

    #[test]
    fn referenced_guardrail_policy_names_include_all_policy_fields() {
        let names = referenced_guardrail_policy_names(&GuardrailPolicy {
            mandatory_guardrails: vec!["pii-redact".to_owned(), "shared".to_owned()],
            optional_guardrails: vec!["brand".to_owned(), "shared".to_owned()],
            forbidden_guardrails: vec!["debug".to_owned()],
            guardrail_config_overrides: BTreeMap::from([
                ("brand".to_owned(), serde_json::json!({})),
                ("custom".to_owned(), serde_json::json!({})),
            ]),
        });

        assert_eq!(
            names,
            vec!["brand", "custom", "debug", "pii-redact", "shared"]
        );
    }

    async fn dependency_backed_store() -> Option<PostgresStore> {
        let database_url = std::env::var("DATABASE_URL").ok()?;
        Some(
            PostgresStore::connect(&database_url)
                .await
                .expect("connect dependency-backed test store"),
        )
    }

    fn deserialize<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
        serde_json::from_value(value).expect("deserialize test request")
    }

    #[tokio::test]
    async fn owner_discovery_queries_exact_bindings_and_current_project_keys() {
        let Some(store) = dependency_backed_store().await else {
            eprintln!("skipping owner discovery PostgreSQL coverage: DATABASE_URL is not set");
            return;
        };
        let suffix = Uuid::new_v4().simple().to_string();
        let tenant = format!("discovery-tenant-{suffix}");
        let client = format!("discovery-client-{suffix}");
        let object = format!("discovery-object-{suffix}");
        let roles = vec![gateway_core::OWNER_WORKLOAD_ROLE.to_owned()];
        let mut projects = Vec::new();
        for label in [
            "allowed",
            "optional-object",
            "tenant",
            "client",
            "object",
            "disabled",
            "role",
            "unbound",
        ] {
            let project = store
                .create_project(ProjectCreateRequest {
                    name: format!("{label}-{suffix}"),
                })
                .await
                .unwrap();
            if label != "unbound" {
                store
                    .create_managed_identity_project(ManagedIdentityProjectCreateRequest {
                        tenant_id: if label == "tenant" {
                            format!("other-{tenant}")
                        } else {
                            tenant.clone()
                        },
                        client_id: if label == "client" {
                            format!("other-{client}")
                        } else {
                            client.clone()
                        },
                        object_id: match label {
                            "optional-object" => None,
                            "object" => Some(format!("other-{object}")),
                            _ => Some(object.clone()),
                        },
                        display_name: format!("Monitor {label}"),
                        project_id: project.id,
                        required_role: if label == "role" {
                            "additional.monitor.role".into()
                        } else {
                            roles[0].clone()
                        },
                        enabled: label != "disabled",
                    })
                    .await
                    .unwrap();
            }
            projects.push(project);
        }
        let discovered = store
            .workload_projects(&tenant, &client, Some(&object), &roles)
            .await
            .unwrap();
        assert_eq!(discovered, projects[..2]);
        for (tenant, client, object, roles) in [
            (
                tenant.as_str(),
                "unbound-client",
                Some(object.as_str()),
                roles.as_slice(),
            ),
            (
                "unbound-tenant",
                client.as_str(),
                Some(object.as_str()),
                roles.as_slice(),
            ),
            (tenant.as_str(), client.as_str(), Some(object.as_str()), &[]),
        ] {
            assert!(store
                .workload_projects(tenant, client, object, roles)
                .await
                .unwrap()
                .is_empty());
        }
        assert_eq!(
            store
                .workload_projects(&tenant, &client, None, &roles)
                .await
                .unwrap(),
            vec![projects[1].clone()]
        );
        assert_eq!(
            store
                .workload_projects(&tenant, &client, Some("unbound-object"), &roles)
                .await
                .unwrap(),
            vec![projects[1].clone()]
        );
        let mut both_roles = roles.clone();
        both_roles.push("additional.monitor.role".into());
        let with_role = store
            .workload_projects(&tenant, &client, Some(&object), &both_roles)
            .await
            .unwrap();
        assert_eq!(with_role.len(), 3);
        assert!(with_role.iter().any(|p| p.id == projects[6].id));
        // Exact authorization and discovery must agree for every candidate project.
        for project in &projects {
            assert_eq!(
                store
                    .workload_project_binding(&tenant, &client, Some(&object), project.id, &roles)
                    .await
                    .unwrap()
                    .is_some(),
                discovered.iter().any(|p| p.id == project.id)
            );
        }
        let now = chrono::Utc::now();
        let mut key_ids = Vec::new();
        for (index, project_id) in [projects[0].id, projects[0].id, projects[7].id]
            .into_iter()
            .enumerate()
        {
            let key_id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO api_keys (id, project_id, owner_type, key_prefix, key_hash, name, disabled, revoked_at, expires_at) VALUES ($1, $2, 'project', $3, $4, $5, $6, $7, $8)"
            )
            .bind(key_id).bind(project_id).bind(format!("rk_live_metadata_{index}_{suffix}"))
            .bind("metadata-only-test-verifier").bind(if index == 0 { Some("Unused key") } else { None })
            .bind(index == 1).bind(if index == 1 { Some(now) } else { None })
            .bind(if index == 1 { Some(now - Duration::days(1)) } else { None })
            .execute(store.pool()).await.unwrap();
            key_ids.push(key_id);
        }
        // No usage or policy row exists for these keys: inventory must still contain them.
        let keys = store.list_project_keys(projects[0].id).await.unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].id, key_ids[0]);
        assert_eq!(keys[0].name.as_deref(), Some("Unused key"));
        assert!(!keys[0].disabled);
        assert_eq!(keys[0].revoked_at, None);
        assert_eq!(keys[0].expires_at, None);
        assert_eq!(keys[1].id, key_ids[1]);
        assert!(keys[1].disabled);
        assert!(keys[1].revoked_at.is_some());
        assert!(keys[1].expires_at.unwrap() < now);
        assert!(keys.iter().all(|key| key.project_id == projects[0].id));
        let encoded = serde_json::to_value(&keys).unwrap();
        assert_eq!(
            encoded[0]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec![
                "disabled",
                "expires_at",
                "id",
                "key_prefix",
                "name",
                "project_id",
                "revoked_at"
            ]
        );
        sqlx::query("UPDATE api_keys SET project_id = $2 WHERE id = $1")
            .bind(key_ids[0])
            .bind(projects[7].id)
            .execute(store.pool())
            .await
            .unwrap();
        assert_eq!(
            store.list_project_keys(projects[0].id).await.unwrap().len(),
            1
        );
        assert_eq!(
            store.list_project_keys(projects[7].id).await.unwrap().len(),
            2
        );
        assert!(store
            .list_project_keys(projects[1].id)
            .await
            .unwrap()
            .is_empty());
        sqlx::query("DELETE FROM api_keys WHERE id = ANY($1)")
            .bind(&key_ids)
            .execute(store.pool())
            .await
            .unwrap();
        let project_ids = projects.iter().map(|p| p.id).collect::<Vec<_>>();
        sqlx::query("DELETE FROM projects WHERE id = ANY($1)")
            .bind(&project_ids)
            .execute(store.pool())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn dependency_backed_store_exercises_admin_and_runtime_contracts() {
        let Some(store) = dependency_backed_store().await else {
            eprintln!("skipping dependency-backed store coverage: DATABASE_URL is not set");
            return;
        };
        // This test mutates singleton auth/provider settings also used by the
        // process and Admin API integration tests under nextest.
        let mut database_lock = store.pool().acquire().await.expect("integration lock");
        sqlx::query("SELECT pg_advisory_lock(82120260808)")
            .execute(&mut *database_lock)
            .await
            .expect("serialize shared control-plane integration state");
        let suffix = Uuid::new_v4().simple().to_string();
        // Exercise sub-microsecond precision even on clocks that only return microseconds.
        let now = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp(), 123_456_789)
            .expect("valid test timestamp");

        store.ready().await.expect("store ready");
        let has_active_operator = store
            .has_active_operator_token()
            .await
            .expect("active token query");
        let actor_token_id = if has_active_operator {
            sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM operator_tokens WHERE disabled = false AND revoked_at IS NULL LIMIT 1",
            )
            .fetch_one(store.pool())
            .await
            .expect("load active operator token")
        } else {
            let operator = OperatorTokenMaterial::generate().expect("operator material");
            store
                .bootstrap_operator_token(&operator)
                .await
                .expect("bootstrap operator token")
                .expect("operator token created");
            store
                .verify_operator_token(&operator.raw_token, now)
                .await
                .expect("verify operator token");
            let rotated = OperatorTokenMaterial::generate().expect("rotated material");
            let rotated_response = store
                .rotate_operator_token(&operator.raw_token, &rotated, now)
                .await
                .expect("rotate operator token");
            store
                .verify_operator_token(&rotated.raw_token, now)
                .await
                .expect("verify rotated token");
            rotated_response.id
        };

        let project = store
            .create_project(ProjectCreateRequest {
                name: format!("coverage-{suffix}"),
            })
            .await
            .expect("create project");
        store.list_projects().await.expect("list projects");
        store
            .get_project(project.id)
            .await
            .expect("get project")
            .expect("project exists");

        let service_name = format!("coverage-{suffix}");
        let service = store
            .create_service(deserialize(serde_json::json!({
                "name": service_name,
                "project_id": project.id,
                "route_pattern": format!("/services/{service_name}/*"),
                "upstream_base_url": "http://coverage.internal:8080",
                "health_check_path": "/health",
                "health_check_method": "GET",
                "allowed_methods": ["GET", "POST"],
                "credential": "coverage-secret",
                "cost_mode": "fixed",
                "estimated_cost_usd": 0.1,
                "pricing_rules": [{
                    "name": "premium",
                    "json_pointer": "/tier",
                    "equals": "premium",
                    "cost_mode": "fixed",
                    "estimated_cost_usd": 0.3
                }],
                "openapi_source_path": "/openapi.json",
                "openapi_endpoints": [{
                    "method": "POST",
                    "path_template": "/run",
                    "operation_id": "run",
                    "summary": "Run coverage request",
                    "relayna_default": false
                }],
                "endpoint_pricing_rules": [{
                    "method": "POST",
                    "path_template": "/run",
                    "operation_id": "run",
                    "cost_mode": "fixed",
                    "estimated_cost_usd": 0.1
                }]
            })))
            .await
            .expect("create service");
        assert!(service.credential_configured);
        store.list_services().await.expect("list services");
        store
            .get_service(&service_name)
            .await
            .expect("get service")
            .expect("service exists");
        store
            .patch_service(
                &service_name,
                deserialize(serde_json::json!({
                    "health_check_method": "HEAD",
                    "timeout_ms": 30000,
                    "max_body_bytes": 1048576,
                    "credential": "updated-coverage-secret",
                    "fallback_services": []
                })),
            )
            .await
            .expect("patch service")
            .expect("service exists");
        store
            .set_service_enabled(&service_name, false)
            .await
            .expect("disable service");
        store
            .set_service_enabled(&service_name, true)
            .await
            .expect("enable service");
        store
            .service_sync_status(&service_name)
            .await
            .expect("service sync status");
        store
            .service_registration(&service_name)
            .await
            .expect("service registration");
        store
            .service_registration_for_route(&Method::POST, &format!("/services/{service_name}/run"))
            .await
            .expect("service route lookup");

        store
            .patch_project(
                project.id,
                ProjectPatchRequest {
                    name: Some(format!("coverage-renamed-{suffix}")),
                    service_names: Some(vec![service_name.clone()]),
                },
            )
            .await
            .expect("patch project");

        let key_material = VirtualKeyMaterial::generate().expect("key material");
        let key = store
            .create_admin_key(
                deserialize(serde_json::json!({
                    "owner_type": "project",
                    "project_id": project.id,
                    "service_names": [service_name],
                    "expires_at": null,
                    "rotation_due_at": now + Duration::days(30),
                    "policy": {
                        "allowed_routes": ["/services/*"],
                        "allowed_providers": ["internal-service"],
                        "allowed_services": [service_name],
                        "rpm_limit": 100,
                        "tpm_limit": 10000,
                        "daily_budget_usd": 10.0,
                        "monthly_budget_usd": 100.0,
                        "allow_streaming": true,
                        "allow_tools": true,
                        "max_requests_per_day": 1000,
                        "max_tokens_per_day": 100000,
                        "max_cost_per_request": 1.0,
                        "max_input_tokens_per_request": 1000,
                        "max_output_tokens_per_request": 1000,
                        "allowed_hours_utc": [0, 12, 23],
                        "unused_key_auto_disable_after_days": 90,
                        "max_request_body_bytes": 1048576,
                        "max_response_body_bytes": 2097152,
                        "max_stream_duration_seconds": 300,
                        "max_sse_event_bytes": 65536,
                        "max_tool_call_count": 10,
                        "max_tool_schema_bytes": 65536
                    },
                    "guardrail_policy": {}
                })),
                &key_material,
            )
            .await
            .expect("create key");
        store.list_admin_keys().await.expect("list keys");
        store
            .get_admin_key(key.id)
            .await
            .expect("get key")
            .expect("key exists");
        store
            .find_by_prefix(&key_material.key_prefix)
            .await
            .expect("key lookup")
            .expect("stored key exists");
        store
            .mark_key_used(key.id, now)
            .await
            .expect("mark key used");
        store
            .patch_admin_key(
                key.id,
                deserialize(serde_json::json!({
                    "rotation_due_at": null,
                    "disabled": false,
                    "policy": {"rpm_limit": 50, "allow_tools": false},
                    "guardrail_policy": {"mandatory_guardrails": ["pii-redact"]}
                })),
            )
            .await
            .expect("patch key");
        store.disable_admin_key(key.id).await.expect("disable key");
        store.enable_admin_key(key.id).await.expect("enable key");
        store
            .stored_policy_for_key(key.id)
            .await
            .expect("stored policy");
        store
            .policy_for_context(
                key.id,
                Some(project.id),
                Some(format!("team-{suffix}")),
                Some(Route::ServiceWildcard),
                Some("model".to_owned()),
            )
            .await
            .expect("context policy");
        store
            .effective_policy_for_context(
                key.id,
                Some(project.id),
                None,
                Some(Route::ServiceWildcard),
                None,
            )
            .await
            .expect("effective context policy");

        let policy_layer = store
            .upsert_policy_layer(deserialize(serde_json::json!({
                "kind": "project",
                "scope_id": project.id.to_string(),
                "policy": {"rpm_limit": 40},
                "guardrail_policy": {}
            })))
            .await
            .expect("upsert policy layer");
        // Preserve policy inheritance, guardrail caller context, and the
        // effective key trace version while reusing a single layer read.
        store
            .upsert_guardrail_policy_for_key(key.id, &GuardrailPolicy::default())
            .await
            .unwrap();
        let layer_guardrails = GuardrailPolicy {
            mandatory_guardrails: vec!["pii-redact".to_owned()],
            ..GuardrailPolicy::default()
        };
        sqlx::query("UPDATE policy_layers SET guardrail_policy = $1, policy_version = 17, policy = jsonb_set(policy, '{policy_version}', '17') WHERE id = $2")
            .bind(Json(&layer_guardrails)).bind(policy_layer.id).execute(store.pool()).await.unwrap();
        let explicit = store
            .effective_policy_for_context(key.id, Some(project.id), None, None, None)
            .await
            .unwrap();
        assert_eq!(explicit.policy.rpm_limit, Some(40));
        assert_eq!(explicit.guardrail_policy, layer_guardrails);
        assert_eq!(
            explicit.applied_layers.last().unwrap().policy_version,
            explicit.policy.policy_version
        );
        let implicit = store
            .effective_policy_for_context(key.id, None, None, None, None)
            .await
            .unwrap();
        assert_eq!(implicit.policy, explicit.policy);
        assert!(!implicit
            .guardrail_policy
            .mandatory_guardrails
            .contains(&"pii-redact".to_owned()));
        assert!(!implicit
            .applied_layers
            .iter()
            .any(|layer| layer.kind == PolicyLayerKind::Project));
        sqlx::query("UPDATE policy_layers SET policy = jsonb_set(policy, '{rpm_limit}', '23') WHERE id = $1")
            .bind(policy_layer.id).execute(store.pool()).await.unwrap();
        let changed = store
            .effective_policy_for_context(key.id, Some(project.id), None, None, None)
            .await
            .unwrap();
        assert_eq!(changed.policy.rpm_limit, Some(23));
        store
            .upsert_guardrail_policy_for_key(key.id, &layer_guardrails)
            .await
            .unwrap();
        store
            .list_policy_layers()
            .await
            .expect("list policy layers");

        let provider_kind = if store
            .active_litellm_config()
            .await
            .expect("query existing LiteLLM config")
            .is_some()
        {
            "internal-service"
        } else {
            "litellm"
        };
        let provider = store
            .create_provider_config(deserialize(serde_json::json!({
                "provider": provider_kind,
                "name": format!("coverage-{suffix}"),
                "base_url": "http://litellm.internal:4000",
                "credential": "master-key",
                "credential_header_mode": "custom_header",
                "credential_header_name": "x-litellm-key",
                "credential_header_value_format": "bearer"
            })))
            .await
            .expect("create provider");
        store.list_provider_configs().await.expect("list providers");
        store
            .get_provider_config(provider.id)
            .await
            .expect("get provider");
        store
            .patch_provider_config(
                provider.id,
                deserialize(serde_json::json!({
                    "name": format!("coverage-updated-{suffix}"),
                    "base_url": "http://litellm.internal:4001",
                    "credential_header_value_format": "raw"
                })),
            )
            .await
            .expect("patch provider");
        store
            .set_provider_config_enabled(provider.id, false)
            .await
            .expect("disable provider");
        store
            .set_provider_config_enabled(provider.id, true)
            .await
            .expect("enable provider");
        store
            .active_litellm_config()
            .await
            .expect("active LiteLLM config");

        let mapping = store
            .upsert_litellm_credential_mapping(LiteLlmCredentialMappingUpsertRequest {
                scope: LiteLlmCredentialMappingScope::Key,
                target_id: key.id,
                enabled: true,
                credential: Some("virtual-litellm-key".to_owned()),
            })
            .await
            .expect("upsert credential mapping");
        store
            .list_litellm_credential_mappings()
            .await
            .expect("list mappings");
        store
            .litellm_credential_mapping_for_context(key.id, Some(project.id))
            .await
            .expect("runtime mapping");
        store
            .set_litellm_credential_mapping_enabled(mapping.id, false)
            .await
            .expect("disable mapping");
        store
            .set_litellm_credential_mapping_enabled(mapping.id, true)
            .await
            .expect("enable mapping");

        let project_mapping = store
            .upsert_litellm_credential_mapping(LiteLlmCredentialMappingUpsertRequest {
                scope: LiteLlmCredentialMappingScope::Project,
                target_id: project.id,
                enabled: true,
                credential: Some("project-litellm-key".to_owned()),
            })
            .await
            .expect("project mapping");
        let effective = store
            .litellm_credential_mapping_for_context(key.id, Some(project.id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(effective.scope, LiteLlmCredentialMappingScope::Key);
        assert_eq!(effective.credential, "virtual-litellm-key");
        store
            .set_litellm_credential_mapping_enabled(mapping.id, false)
            .await
            .unwrap();
        let effective = store
            .litellm_credential_mapping_for_context(key.id, Some(project.id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(effective.scope, LiteLlmCredentialMappingScope::Project);
        assert_eq!(effective.credential, "project-litellm-key");
        assert!(store
            .litellm_credential_mapping_for_context(key.id, None)
            .await
            .unwrap()
            .is_none());
        assert!(store
            .litellm_credential_mapping_for_context(Uuid::new_v4(), None)
            .await
            .unwrap()
            .is_none());
        store
            .set_litellm_credential_mapping_enabled(project_mapping.id, false)
            .await
            .unwrap();
        assert!(store
            .litellm_credential_mapping_for_context(key.id, Some(project.id))
            .await
            .unwrap()
            .is_none());
        store
            .set_litellm_credential_mapping_enabled(mapping.id, true)
            .await
            .unwrap();
        store
            .delete_litellm_credential_mapping(project_mapping.id)
            .await
            .unwrap();

        let openai_routes = store
            .list_openai_route_settings()
            .await
            .expect("list OpenAI routes");
        assert!(openai_routes.iter().any(|route| {
            route.route_id == "rerank" && route.route == "/v1/rerank" && route.enabled
        }));
        store
            .list_anthropic_route_settings()
            .await
            .expect("list Anthropic routes");
        store
            .set_openai_route_enabled("chat-completions", false)
            .await
            .expect("disable OpenAI route");
        store
            .set_openai_route_enabled("chat-completions", true)
            .await
            .expect("enable OpenAI route");
        store
            .set_openai_route_mode("responses", OpenAiRouteMode::DirectLiteLlmPassthrough)
            .await
            .expect("set OpenAI route mode");
        store
            .patch_openai_route_config(
                "embeddings",
                OpenAiRouteConfigPatchRequest {
                    mode: Some(OpenAiRouteMode::ManagedByGateway),
                    timeout_ms: Some(30_000),
                    max_request_body_bytes: Some(500_000),
                    max_response_body_bytes: Some(600_000),
                },
            )
            .await
            .expect("patch OpenAI route");
        store
            .set_anthropic_route_enabled("messages", false)
            .await
            .expect("disable Anthropic route");
        store
            .set_anthropic_route_enabled("messages", true)
            .await
            .expect("enable Anthropic route");
        store
            .set_anthropic_route_mode("messages", OpenAiRouteMode::ManagedByGateway)
            .await
            .expect("set Anthropic route mode");
        store
            .patch_anthropic_route_config(
                "messages",
                OpenAiRouteConfigPatchRequest {
                    mode: None,
                    timeout_ms: Some(31_000),
                    max_request_body_bytes: Some(510_000),
                    max_response_body_bytes: Some(610_000),
                },
            )
            .await
            .expect("patch Anthropic route");
        store
            .openai_route_enabled(Route::ChatCompletions)
            .await
            .expect("OpenAI enabled lookup");
        store
            .openai_route_mode(Route::Responses)
            .await
            .expect("OpenAI mode lookup");
        store
            .openai_route_limits(Route::LiteLlmEmbeddings)
            .await
            .expect("OpenAI limits lookup");
        store
            .openai_route_limits(Route::LiteLlmRerank)
            .await
            .expect("rerank limits lookup");
        store
            .anthropic_route_enabled(Route::AnthropicMessages)
            .await
            .expect("Anthropic enabled lookup");
        store
            .anthropic_route_mode(Route::AnthropicMessages)
            .await
            .expect("Anthropic mode lookup");
        store
            .anthropic_route_limits(Route::AnthropicMessages)
            .await
            .expect("Anthropic limits lookup");
        store
            .patch_litellm_passthrough_settings(deserialize(serde_json::json!({
                "enabled": true,
                "allowed_paths": ["/models"],
                "allowed_methods": ["GET"],
                "ui_exposure": "operator_only",
                "admin_api_exposure": "disabled",
                "timeout_ms": 30000,
                "max_request_body_bytes": 100000,
                "max_response_body_bytes": 200000
            })))
            .await
            .expect("patch passthrough settings");
        store
            .get_litellm_passthrough_settings()
            .await
            .expect("get passthrough settings");
        store
            .litellm_passthrough_settings()
            .await
            .expect("runtime passthrough settings");

        store
            .patch_studio_connection_settings(StudioConnectionPatchRequest {
                base_url: PatchValue::Set("https://studio.example/v1/".to_owned()),
                token: PatchValue::Set("studio-secret".to_owned()),
            })
            .await
            .expect("patch Studio connection");
        store
            .studio_connection_settings()
            .await
            .expect("get Studio connection");
        store
            .patch_gateway_auth_settings(deserialize(serde_json::json!({
                "relayna_key_header": "x-relayna-key",
                "entra_enabled": false,
                "apigee_trusted_header_enabled": false
            })))
            .await
            .expect("patch gateway auth settings");
        store
            .gateway_auth_settings()
            .await
            .expect("get gateway auth settings");

        let guardrail_name = format!("coverage-{suffix}");
        store
            .create_http_guardrail(deserialize(serde_json::json!({
                "name": guardrail_name,
                "description": "coverage guardrail",
                "endpoint_url": "https://guardrail.example/check",
                "modes": ["pre_call", "post_call"],
                "default_on": false,
                "failure_policy": "fail_open",
                "timeout_ms": 1000,
                "bearer_token": "guardrail-secret",
                "config_schema": {"type": "object"},
                "runtime_config": {"mode": "coverage"},
                "enabled": true
            })))
            .await
            .expect("create guardrail");
        store
            .patch_admin_guardrail(
                guardrail_name.clone(),
                deserialize(serde_json::json!({
                    "description": "updated coverage guardrail",
                    "timeout_ms": 1500,
                    "bearer_token": null,
                    "enabled": true
                })),
            )
            .await
            .expect("patch guardrail");
        store
            .list_guardrail_definitions()
            .await
            .expect("runtime guardrails");
        store
            .list_admin_guardrail_definitions()
            .await
            .expect("admin guardrails");
        store
            .upsert_guardrail_policy_for_key(
                key.id,
                &GuardrailPolicy {
                    mandatory_guardrails: vec![guardrail_name.clone()],
                    ..GuardrailPolicy::default()
                },
            )
            .await
            .expect("upsert key guardrail policy");
        store
            .guardrail_policy_for_key(key.id)
            .await
            .expect("key guardrail policy");
        store
            .insert_guardrail_execution_event(&GuardrailExecutionEvent {
                request_id: format!("guardrail-{suffix}"),
                key_id: Some(key.id),
                project_id: Some(project.id),
                route: None,
                model: Some("coverage-model".to_owned()),
                provider: None,
                guardrail_name: guardrail_name.clone(),
                mode: GuardrailMode::PreCall,
                action: gateway_core::GuardrailAction::Allow,
                failure_policy: gateway_core::GuardrailFailurePolicy::FailOpen,
                latency_ms: 12,
                reason: Some("coverage".to_owned()),
                metadata: serde_json::json!({"safe": true}),
                created_at: now,
            })
            .await
            .expect("insert guardrail event");
        let guardrail_query = GuardrailEventQuery {
            guardrail: Some(guardrail_name.clone()),
            limit: Some(20),
            ..GuardrailEventQuery::default()
        };
        let guardrail_row = sqlx::query(
            r#"
            SELECT request_id, key_id, project_id, route, model, provider, guardrail_name,
                   mode, action, failure_policy, latency_ms, reason, metadata, created_at
            FROM guardrail_execution_events
            WHERE guardrail_name = $1
            "#,
        )
        .bind(&guardrail_name)
        .fetch_one(store.pool())
        .await
        .expect("load guardrail event row");
        let _: String = guardrail_row.try_get("request_id").expect("request id");
        let _: Option<Uuid> = guardrail_row.try_get("key_id").expect("key id");
        let _: Option<Uuid> = guardrail_row.try_get("project_id").expect("project id");
        let _: Option<String> = guardrail_row.try_get("route").expect("route");
        let _: Option<String> = guardrail_row.try_get("model").expect("model");
        let _: Option<String> = guardrail_row.try_get("provider").expect("provider");
        let _: String = guardrail_row
            .try_get("guardrail_name")
            .expect("guardrail name");
        let _: String = guardrail_row.try_get("mode").expect("mode");
        let _: String = guardrail_row.try_get("action").expect("action");
        let _: String = guardrail_row
            .try_get("failure_policy")
            .expect("failure policy");
        let _: i64 = guardrail_row.try_get("latency_ms").expect("latency");
        let _: Option<String> = guardrail_row.try_get("reason").expect("reason");
        let _: Json<serde_json::Value> = guardrail_row.try_get("metadata").expect("metadata");
        let _: chrono::DateTime<chrono::Utc> =
            guardrail_row.try_get("created_at").expect("created at");
        guardrail_execution_event_from_row(&guardrail_row).expect("map guardrail event row");
        store
            .guardrail_execution_events(guardrail_query.clone())
            .await
            .expect("guardrail events");
        store
            .guardrail_execution_summary(guardrail_query)
            .await
            .expect("guardrail summary");

        let usage = UsageEvent {
            diagnostics: Default::default(),
            request_id: format!("usage-{suffix}"),
            key_id: key.id,
            project_id: Some(project.id),
            customer_id: None,
            route: Route::ServiceWildcard,
            model: Some("coverage-model".to_owned()),
            provider: Provider::InternalService,
            status: UsageStatus::Success,
            status_code: 200,
            latency_ms: 42,
            input_tokens: Some(10),
            output_tokens: Some(5),
            total_tokens: Some(15),
            estimated_cost_usd: Some(0.3),
            cost_source: Some("service_fixed".to_owned()),
            cost_mode: Some(ServiceCostMode::Fixed),
            pricing_rule_name: Some("premium".to_owned()),
            pricing_rule_fingerprint: None,
            service_name: Some(service_name.clone()),
            service_version: Some("2026.08.09".to_owned()),
            http_method: Some("POST".to_owned()),
            endpoint_path: Some("/jobs/coverage-123".to_owned()),
            endpoint_template: Some("/jobs/{job_id}".to_owned()),
            task_id: Some(format!("task-{suffix}")),
            run_id: Some(format!("run-{suffix}")),
            trace_id: Some(format!("trace-{suffix}")),
            fallback_count: 1,
            created_at: now,
        };
        store
            .insert_usage_event(&usage)
            .await
            .expect("insert usage");
        let usage_query = UsageQuery {
            project_id: Some(project.id),
            interval: Some("hour".to_owned()),
            limit: Some(20),
            timeseries_limit: Some(20),
            service_timeseries_limit: Some(20),
            breakdown_limit: Some(20),
            sort_by: Some("cost".to_owned()),
            sort_order: Some("desc".to_owned()),
            ..UsageQuery::default()
        };
        let usage_summary = store
            .usage_summary(usage_query.clone())
            .await
            .expect("usage summary");
        assert_eq!(usage_summary.p95_latency_ms, Some(42.0));
        store
            .usage_timeseries(usage_query.clone())
            .await
            .expect("usage timeseries");
        for dimension in [
            UsageBreakdownDimension::Key,
            UsageBreakdownDimension::Project,
            UsageBreakdownDimension::Model,
            UsageBreakdownDimension::Provider,
            UsageBreakdownDimension::Service,
            UsageBreakdownDimension::Endpoint,
            UsageBreakdownDimension::Task,
        ] {
            store
                .usage_breakdown(usage_query.clone(), dimension)
                .await
                .expect("usage breakdown");
        }
        let usage_export = store
            .usage_export(usage_query.clone())
            .await
            .expect("usage export");
        assert_eq!(usage_export.rows[0].http_method.as_deref(), Some("POST"));
        assert_eq!(
            usage_export.rows[0].endpoint_path.as_deref(),
            Some("/jobs/coverage-123")
        );
        assert_eq!(
            usage_export.rows[0].endpoint_template.as_deref(),
            Some("/jobs/{job_id}")
        );
        assert_eq!(
            usage_export.rows[0].service_version.as_deref(),
            Some("2026.08.09")
        );
        let endpoint_query = UsageQuery {
            project_id: Some(project.id),
            method: Some("post".to_owned()),
            endpoint: Some("/jobs/{job_id}".to_owned()),
            status_code: Some(200),
            ..UsageQuery::default()
        };
        assert_eq!(
            store
                .usage_summary(endpoint_query.clone())
                .await
                .expect("endpoint usage summary")
                .request_count,
            1
        );
        let endpoint_breakdown = store
            .usage_breakdown(endpoint_query, UsageBreakdownDimension::Endpoint)
            .await
            .expect("endpoint breakdown");
        assert_eq!(endpoint_breakdown[0].name, "POST /jobs/{job_id}");
        store
            .insert_usage_event(&UsageEvent {
                diagnostics: Default::default(),
                request_id: format!("usage-none-service-{suffix}"),
                service_name: Some("none".to_owned()),
                service_version: None,
                estimated_cost_usd: Some(0.2),
                ..usage.clone()
            })
            .await
            .expect("insert literal none service usage");
        store
            .insert_usage_event(&UsageEvent {
                diagnostics: Default::default(),
                request_id: format!("usage-unattributed-{suffix}"),
                service_name: None,
                service_version: None,
                estimated_cost_usd: Some(0.1),
                ..usage.clone()
            })
            .await
            .expect("insert unattributed service usage");
        let usage_dashboard = store
            .usage_dashboard(usage_query.clone())
            .await
            .expect("usage dashboard");
        assert_eq!(usage_dashboard.breakdowns.project_key_services.len(), 3);
        let project_key_service = usage_dashboard
            .breakdowns
            .project_key_services
            .iter()
            .find(|row| row.service_name.as_deref() == Some(service_name.as_str()))
            .expect("registered service usage");
        assert_eq!(project_key_service.project_id, Some(project.id));
        assert_eq!(project_key_service.key_id, key.id);
        assert_eq!(project_key_service.summary.request_count, 1);
        assert_eq!(project_key_service.summary.total_tokens, 15);
        assert_eq!(project_key_service.summary.estimated_cost_usd, Some(0.3));
        assert!(usage_dashboard
            .breakdowns
            .project_key_services
            .iter()
            .any(|row| row.service_name.as_deref() == Some("none")));
        assert!(usage_dashboard
            .breakdowns
            .project_key_services
            .iter()
            .any(|row| row.service_name.is_none()));
        store
            .usage_events(usage_query.clone())
            .await
            .expect("usage events");
        assert_eq!(
            store
                .usage_status_codes(usage_query.clone())
                .await
                .expect("usage status codes"),
            [200]
        );
        assert_eq!(
            store
                .usage_version_transitions(usage_query.clone())
                .await
                .expect("usage version transitions"),
            [UsageVersionTransition {
                service_version: "2026.08.09".to_owned(),
                // PostgreSQL timestamps retain microseconds, not nanoseconds.
                first_observed_at: chrono::DateTime::from_timestamp_micros(now.timestamp_micros())
                    .expect("valid persisted timestamp"),
            }]
        );
        store
            .usage_filter_values(UsageFilterValuesQuery {
                field: "service".to_owned(),
                q: Some("coverage".to_owned()),
                usage: usage_query.clone(),
            })
            .await
            .expect("usage filter values");
        let endpoint_values = store
            .usage_filter_values(UsageFilterValuesQuery {
                field: "endpoint".to_owned(),
                q: Some("/jobs".to_owned()),
                usage: usage_query.clone(),
            })
            .await
            .expect("endpoint filter values");
        assert_eq!(endpoint_values.values, ["/jobs/{job_id}"]);
        store
            .provider_health(usage_query.clone())
            .await
            .expect("provider health");
        store
            .unused_keys(usage_query.clone())
            .await
            .expect("unused keys");
        store.key_usage_summary(key.id).await.expect("key usage");
        store
            .project_usage_summary(project.id)
            .await
            .expect("project usage");
        store
            .budget_counter_seeds(now)
            .await
            .expect("budget counter seeds");

        let health_state = ProviderHealthState {
            name: service_name.clone(),
            provider: Provider::InternalService,
            status: ProviderHealthStatus::Degraded,
            circuit_state: CircuitBreakerState::HalfOpen,
            active_check_ok: Some(true),
            passive_success_count: 3,
            passive_failure_count: 1,
            consecutive_failures: 1,
            average_latency_ms: Some(44),
            last_error_code: Some("timeout".to_owned()),
            cooldown_until: Some(now + Duration::seconds(30)),
            checked_at: Some(now),
            updated_at: now,
        };
        store
            .upsert_provider_health_state(health_state)
            .await
            .expect("upsert provider health state");
        store
            .list_provider_health_states()
            .await
            .expect("list provider health states");
        store
            .provider_health_check_targets()
            .await
            .expect("health check targets");

        let debug_bundle = DebugBundle {
            request_id: format!("debug-{suffix}"),
            project_id: Some(project.id),
            route: Some(Route::ServiceWildcard),
            provider: Some(Provider::InternalService),
            service_name: Some(service_name.clone()),
            trace_id: Some(format!("trace-{suffix}")),
            policy_trace: vec!["global".to_owned(), "key".to_owned()],
            guardrail_trace: vec![guardrail_name.clone()],
            selection_trace: vec![service_name.clone()],
            fallback_history: vec![FallbackAttempt {
                from_provider: "primary".to_owned(),
                to_provider: "fallback".to_owned(),
                reason: "timeout".to_owned(),
                status_code: Some(504),
                latency_ms: Some(1000),
            }],
            upstream_latency_ms: Some(42),
            request_hash: Some("request-hash".to_owned()),
            response_hash: Some("response-hash".to_owned()),
            redaction_version: 1,
            created_at: now,
        };
        store
            .insert_debug_bundle(debug_bundle.clone())
            .await
            .expect("insert debug bundle");
        store
            .get_debug_bundle(&debug_bundle.request_id)
            .await
            .expect("get debug bundle");

        let diff = ServiceImportDiff {
            added: vec![service_name.clone()],
            changed: Vec::new(),
            removed: Vec::new(),
            invalid: Vec::new(),
        };
        let snapshot = store
            .insert_service_registry_snapshot(ServiceRegistrySnapshot {
                version: 0,
                source: format!("coverage-{suffix}"),
                diff: diff.clone(),
                services_json: serde_json::json!([]),
                activated_at: None,
                rolled_back_from_version: None,
                created_at: now,
            })
            .await
            .expect("insert registry snapshot");
        store
            .list_service_registry_snapshots()
            .await
            .expect("list registry snapshots");
        store
            .service_registry_snapshot(snapshot.version)
            .await
            .expect("get registry snapshot");
        store
            .activate_service_registry_import(
                format!("activate-{suffix}"),
                diff,
                vec![deserialize(serde_json::json!({
                    "studio_service_id": format!("studio-{suffix}"),
                    "name": format!("studio-{suffix}"),
                    "route_pattern": format!("/services/studio-{suffix}/*"),
                    "upstream_base_url": "http://studio-service.internal:8080"
                }))],
                Some(snapshot.version),
            )
            .await
            .expect("activate registry import");

        store
            .record_audit_event(AuditEventCreate {
                actor_token_id: Some(actor_token_id),
                actor_member_id: None,
                action: "coverage.complete".to_owned(),
                target_type: "coverage".to_owned(),
                target_id: Some(suffix.clone()),
                before: None,
                after: Some(serde_json::json!({"covered": true})),
                request_id: format!("request-{suffix}"),
                ip: Some("127.0.0.1".to_owned()),
                user_agent: Some("coverage-test".to_owned()),
            })
            .await
            .expect("record audit event");
        store
            .list_audit_events(AuditEventQuery {
                actor_token_id: Some(actor_token_id),
                actor_member_id: None,
                action: Some("coverage.complete".to_owned()),
                target_type: Some("coverage".to_owned()),
                target_id: Some(suffix.clone()),
                limit: 20,
            })
            .await
            .expect("list audit events");

        store
            .delete_policy_layer(policy_layer.id)
            .await
            .expect("delete policy layer");
        store
            .delete_litellm_credential_mapping(mapping.id)
            .await
            .expect("delete mapping");
        store
            .delete_admin_guardrail(guardrail_name)
            .await
            .expect("delete guardrail");
        store.revoke_admin_key(key.id).await.expect("revoke key");
        store
            .delete_provider_config(provider.id)
            .await
            .expect("delete provider");
        store
            .delete_service(&service_name)
            .await
            .expect("delete service");
        assert!(matches!(
            store.delete_project(project.id).await,
            Err(GatewayError::ProjectInUse)
        ));
    }
}
