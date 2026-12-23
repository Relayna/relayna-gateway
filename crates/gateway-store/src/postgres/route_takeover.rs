use super::*;
use gateway_core::foundry::{FoundryBinding, FoundryRuntimeConfig};
use gateway_core::route_takeover::{compatible, RouteChange, RouteOwner, RuntimeOwner};

fn unavailable(_: sqlx::Error) -> GatewayError {
    GatewayError::StoreUnavailable
}

const OWNERS: &str = "SELECT t.route, t.provider_id, t.revision, t.fallback_when_disabled,t.websocket,
    p.provider, COALESCE(t.deployment_service,p.name) AS name,
    (p.enabled AND COALESCE(s.enabled,true)) AS enabled, COALESCE(t.deployment_service,p.service_name) AS service_name
    FROM provider_route_takeovers t JOIN provider_configs p ON p.id = t.provider_id
    LEFT JOIN service_registrations s ON s.name=t.deployment_service WHERE $1::text IS NULL OR t.route=$1";

fn owner(row: &sqlx::postgres::PgRow) -> GatewayResult<RouteOwner> {
    Ok(RouteOwner {
        websocket: row.try_get("websocket").map_err(unavailable)?,
        route: row.try_get("route").map_err(unavailable)?,
        provider_id: row.try_get("provider_id").map_err(unavailable)?,
        revision: row.try_get("revision").map_err(unavailable)?,
        fallback_when_disabled: row.try_get("fallback_when_disabled").map_err(unavailable)?,
        provider: parse_provider_config_kind(row.try_get("provider").map_err(unavailable)?)?,
        name: row.try_get("name").map_err(unavailable)?,
        enabled: row.try_get("enabled").map_err(unavailable)?,
        service_name: row.try_get("service_name").map_err(unavailable)?,
    })
}

pub(super) async fn list(store: &PostgresStore) -> GatewayResult<Vec<RouteOwner>> {
    sqlx::query(OWNERS)
        .bind(None::<&str>)
        .fetch_all(&store.pool)
        .await
        .map_err(unavailable)?
        .iter()
        .map(owner)
        .collect()
}

pub(super) async fn resolve(
    store: &PostgresStore,
    route: Route,
) -> GatewayResult<Option<RuntimeOwner>> {
    // Read the binding and credential in one snapshot. Never reselect by kind.
    let Some(row) = sqlx::query("SELECT p.id, p.provider, (p.enabled AND COALESCE(s.enabled,true)) AS enabled,
        COALESCE(t.deployment_service,p.service_name) AS service_name, p.base_url,
        t.websocket,t.deployment_binding, p.foundry, p.config_revision, s.access,
        p.credential_secret, p.credential_header_mode, p.credential_header_name,
        p.credential_header_value_format, t.fallback_when_disabled
        FROM provider_route_takeovers t JOIN provider_configs p ON p.id=t.provider_id LEFT JOIN service_registrations s ON s.name=t.deployment_service WHERE t.route=$1")
        .bind(route.as_str()).fetch_optional(&store.pool).await.map_err(unavailable)? else { return Ok(None) };
    if !row.try_get::<bool, _>("enabled").map_err(unavailable)? {
        if row.try_get("fallback_when_disabled").map_err(unavailable)? {
            return Ok(None);
        }
        return Err(GatewayError::DisabledService);
    }
    let kind = parse_provider_config_kind(row.try_get("provider").map_err(unavailable)?)?;
    let service_name: Option<String> = row.try_get("service_name").map_err(unavailable)?;
    let deployment = if kind == gateway_core::ProviderConfigKind::AzureFoundry {
        let binding = row
            .try_get::<Json<FoundryBinding>, _>("deployment_binding")
            .map_err(unavailable)?
            .0;
        validate_deployment(
            &binding,
            route,
            &row.try_get::<Json<gateway_core::EndpointAccess>, _>("access")
                .map_err(unavailable)?
                .0,
        )?;
        let config = FoundryRuntimeConfig {
            id: binding.provider_id(),
            base_url: row.try_get("base_url").map_err(unavailable)?,
            identity: row.try_get::<Json<_>, _>("foundry").map_err(unavailable)?.0,
            secret: row.try_get("credential_secret").map_err(unavailable)?,
            revision: row.try_get("config_revision").map_err(unavailable)?,
        };
        Some((binding, config))
    } else {
        None
    };
    if (deployment.is_none() && !compatible(kind, route))
        || (service_name.is_none() && kind != gateway_core::ProviderConfigKind::LiteLlm)
    {
        return Err(GatewayError::InvalidConfiguration);
    }
    let provider = if service_name.is_some() {
        Provider::InternalService
    } else {
        Provider::LiteLlm
    };
    Ok(Some(RuntimeOwner {
        websocket: row.try_get("websocket").map_err(unavailable)?,
        deployment,
        service_name,
        kind,
        config: runtime_config_from_row(&row, provider)?,
    }))
}

fn validate_deployment(
    binding: &FoundryBinding,
    route: Route,
    access: &gateway_core::EndpointAccess,
) -> GatewayResult<()> {
    binding.validate()?;
    if binding.deployment_route() != Some(route)
        || access.authentication_profiles.is_some()
        || access.entra.is_some()
        || access.user_token_forwarding.is_some()
    {
        return Err(GatewayError::InvalidFoundryConfiguration);
    }
    Ok(())
}

pub(super) async fn change(
    store: &PostgresStore,
    route: Route,
    change: RouteChange,
    mut audit: AuditEventCreate,
) -> GatewayResult<Option<RouteOwner>> {
    let mut tx = store.pool.begin().await.map_err(unavailable)?;
    // Serialize absent-row claims as well as replacements. Readers never block.
    sqlx::query("LOCK TABLE provider_route_takeovers IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
    let before = sqlx::query(OWNERS)
        .bind(route.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?
        .as_ref()
        .map(owner)
        .transpose()?;
    if before.as_ref().map(|o| o.revision) != change.expected_revision() {
        return Err(GatewayError::RouteOwnerConflict);
    }
    audit.before = before.as_ref().map(|o| serde_json::json!(o));
    let after = match change {
        RouteChange::Restore { .. } => {
            sqlx::query("DELETE FROM provider_route_takeovers WHERE route=$1")
                .bind(route.as_str())
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
            None
        }
        RouteChange::Assign {
            provider_id,
            deployment_service,
            websocket,
            confirmed_path,
            fallback_when_disabled,
            disable_native_id,
            ..
        } => {
            let kind: String = sqlx::query_scalar(
                "SELECT provider FROM provider_configs WHERE id=$1 AND enabled FOR UPDATE",
            )
            .bind(provider_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(unavailable)?
            .ok_or(GatewayError::MissingProviderConfig)?;
            if confirmed_path != route.as_str() || (websocket && route != Route::Responses) {
                return Err(GatewayError::InvalidProviderConfigPayload);
            }
            let binding = if let Some(service) = &deployment_service {
                if kind != "azure-foundry" {
                    return Err(GatewayError::InvalidProviderConfigPayload);
                }
                let (Json(binding),Json(access)) = sqlx::query_as::<_,(Json<FoundryBinding>,Json<gateway_core::EndpointAccess>)>(
                    "SELECT foundry,access FROM service_registrations WHERE name=$1 AND foundry_provider_id=$2 AND enabled FOR UPDATE")
                    .bind(service).bind(provider_id).fetch_optional(&mut *tx).await.map_err(unavailable)?.ok_or(GatewayError::InvalidFoundryConfiguration)?;
                validate_deployment(&binding, route, &access)?;
                Some(Json(binding))
            } else {
                if !compatible(parse_provider_config_kind(&kind)?, route) {
                    return Err(GatewayError::InvalidProviderConfigPayload);
                }
                None
            };
            if let Some(id) = disable_native_id {
                let native = if route == Route::AnthropicMessages {
                    Provider::Anthropic
                } else {
                    Provider::OpenAiCompatible
                };
                let result = sqlx::query("UPDATE provider_configs SET enabled=false, updated_at=now() WHERE id=$1 AND provider=$2 AND enabled")
                    .bind(id).bind(native.as_str()).execute(&mut *tx).await.map_err(unavailable)?;
                if result.rows_affected() != 1 {
                    return Err(GatewayError::RouteOwnerConflict);
                }
            }
            sqlx::query("INSERT INTO provider_route_takeovers (route, provider_id, revision, fallback_when_disabled, deployment_service, deployment_binding,websocket)
                VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(route) DO UPDATE SET provider_id=EXCLUDED.provider_id,
                websocket=EXCLUDED.websocket, deployment_service=EXCLUDED.deployment_service, deployment_binding=EXCLUDED.deployment_binding,
                revision=EXCLUDED.revision, fallback_when_disabled=EXCLUDED.fallback_when_disabled")
                .bind(route.as_str()).bind(provider_id).bind(Uuid::new_v4()).bind(fallback_when_disabled).bind(deployment_service).bind(binding).bind(websocket)
                .execute(&mut *tx).await.map_err(unavailable)?;
            let saved = owner(
                &sqlx::query(OWNERS)
                    .bind(route.as_str())
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(unavailable)?,
            )?;
            audit.after =
                Some(serde_json::json!({"owner":saved, "disabled_native_id":disable_native_id}));
            Some(saved)
        }
    };
    insert_audit_event(&mut *tx, audit).await?;
    tx.commit().await.map_err(unavailable)?;
    Ok(after)
}
