use super::*;
use gateway_core::management::{
    Change, Grant, GrantKey, GrantPatch, GrantRequest, KeyScope, Limits, ManagedKey,
    ManagementStore, NewProject, Principal, Service,
};

fn unavailable(_: sqlx::Error) -> GatewayError {
    GatewayError::StoreUnavailable
}

fn grant(row: sqlx::postgres::PgRow) -> Result<Grant, sqlx::Error> {
    let principal = Principal {
        tenant_id: row.try_get("tenant_id")?,
        client_id: row.try_get("client_id")?,
        object_id: row.try_get("object_id")?,
    };
    let limits = row
        .try_get::<Option<Json<Limits>>, _>("limits")?
        .map(|j| j.0);
    let request = match row.try_get("max_projects")? {
        Some(max_projects) => GrantRequest::Projects {
            principal,
            max_projects,
            limits,
            project_ids: row.try_get("project_ids")?,
            service_names: row.try_get("service_names")?,
        },
        None => GrantRequest::Service {
            principal,
            limits,
            project_id: row.try_get("project_id")?,
            service_name: row.try_get("service_name")?,
        },
    };
    Ok(Grant {
        id: row.try_get("id")?,
        request,
    })
}

fn key(row: sqlx::postgres::PgRow) -> Result<ManagedKey, sqlx::Error> {
    Ok(ManagedKey {
        id: row.try_get("id")?,
        project_id: row.try_get("project_id")?,
        service_names: row.try_get("service_names")?,
        inherit_project_services: row.try_get("managed_inherit")?,
        name: row.try_get("name")?,
        key_prefix: row.try_get("key_prefix")?,
        disabled: row.try_get("disabled")?,
        expires_at: row.try_get("expires_at")?,
        revoked_at: row.try_get("revoked_at")?,
    })
}

async fn audit(
    tx: &mut Transaction<'_, Postgres>,
    grant_id: Uuid,
    action: &str,
    target: (&str, Uuid),
    snapshot: serde_json::Value,
    request_id: &str,
) -> GatewayResult<()> {
    sqlx::query(
        "INSERT INTO audit_events
         (actor_management_grant_id,action,target_type,target_id,after_json,request_id)
         VALUES ($1,$2,$3,$4,$5,$6)",
    )
    .bind(grant_id)
    .bind(action)
    .bind(target.0)
    .bind(target.1.to_string())
    .bind(Json(snapshot))
    .bind(request_id)
    .execute(&mut **tx)
    .await
    .map_err(unavailable)?;
    Ok(())
}

// Check the exact project/service before reserving crypto capacity. Mutations
// lock the grant again and recheck current limits and project delegation.
async fn key_grant(pool: &PgPool, p: Principal, scope: &KeyScope) -> GatewayResult<(Uuid, Uuid)> {
    let (service, project) = match scope {
        KeyScope::Service(name) => (Some(name.as_str()), None),
        KeyScope::Project(id) => (None, Some(*id)),
    };
    sqlx::query_as(
        "SELECT g.id, COALESCE(g.project_id,p.id) FROM service_management_grants g
         LEFT JOIN projects p ON p.management_grant_id=g.id AND p.id=$5
         WHERE g.tenant_id=$1 AND g.client_id=$2 AND g.object_id=$3 AND g.limits IS NOT NULL
           AND (g.service_name=$4 OR (g.max_projects IS NOT NULL AND p.id IS NOT NULL))",
    )
    .bind(p.tenant_id)
    .bind(p.client_id)
    .bind(p.object_id)
    .bind(service)
    .bind(project)
    .fetch_optional(pool)
    .await
    .map_err(unavailable)?
    .ok_or(GatewayError::InsufficientEntraAuthorization)
}

async fn validate_links(
    tx: &mut Transaction<'_, Postgres>,
    grant_id: Uuid,
    names: &[String],
) -> GatewayResult<()> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM management_grant_services a
         JOIN effective_service_registrations s ON s.name=a.service_name
         WHERE a.grant_id=$1 AND s.enabled AND a.service_name=ANY($2)",
    )
    .bind(grant_id)
    .bind(names)
    .fetch_one(&mut **tx)
    .await
    .map_err(unavailable)?;
    if count != names.len() as i64 {
        return Err(GatewayError::InsufficientEntraAuthorization);
    }
    Ok(())
}

async fn project_links(
    tx: &mut Transaction<'_, Postgres>,
    grant_id: Uuid,
    project_id: Uuid,
    names: &[String],
) -> GatewayResult<ProjectResponse> {
    validate_links(tx, grant_id, names).await?;
    // Preserve any admin-only links outside the workload's delegated set.
    sqlx::query(
        "DELETE FROM project_service_links l USING management_grant_services a
        WHERE l.project_id=$1 AND a.grant_id=$2 AND a.service_name=l.service_name
        AND NOT (l.service_name=ANY($3))",
    )
    .bind(project_id)
    .bind(grant_id)
    .bind(names)
    .execute(&mut **tx)
    .await
    .map_err(unavailable)?;
    sqlx::query(
        "INSERT INTO project_service_links (project_id,service_name)
        SELECT $1,unnest($2::text[]) ON CONFLICT DO NOTHING",
    )
    .bind(project_id)
    .bind(names)
    .execute(&mut **tx)
    .await
    .map_err(unavailable)?;
    let row = sqlx::query(
        "SELECT * FROM management_project_details WHERE id=$1 AND management_grant_id=$2",
    )
    .bind(project_id)
    .bind(grant_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(unavailable)?;
    project_response_from_row(row)
}

async fn read_grant(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> GatewayResult<Grant> {
    sqlx::query("SELECT * FROM management_grant_details WHERE id=$1")
        .bind(id)
        .try_map(grant)
        .fetch_one(&mut **tx)
        .await
        .map_err(unavailable)
}

// Only change delegation. Project and key links survive narrowing the grant,
// and the management_key_services view enforces the new intersection.
async fn set_grant_scope(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    request: &GrantRequest,
) -> GatewayResult<()> {
    let GrantRequest::Projects {
        service_names,
        project_ids,
        ..
    } = request
    else {
        return Ok(());
    };
    sqlx::query("DELETE FROM management_grant_services WHERE grant_id=$1")
        .bind(id)
        .execute(&mut **tx)
        .await
        .map_err(unavailable)?;
    let count = sqlx::query(
        "INSERT INTO management_grant_services (grant_id,service_name)
         SELECT $1,name FROM service_registrations WHERE name=ANY($2)",
    )
    .bind(id)
    .bind(service_names)
    .execute(&mut **tx)
    .await
    .map_err(unavailable)?
    .rows_affected();
    if count != service_names.len() as u64 {
        return Err(GatewayError::InvalidManagementRequest);
    }

    sqlx::query("UPDATE projects SET management_grant_id=NULL WHERE management_grant_id=$1 AND NOT (id=ANY($2))")
        .bind(id)
        .bind(project_ids)
        .execute(&mut **tx)
        .await
        .map_err(unavailable)?;
    let assigned = sqlx::query(
        "UPDATE projects SET management_grant_id=$1
         WHERE id=ANY($2) AND (management_grant_id IS NULL OR management_grant_id=$1)",
    )
    .bind(id)
    .bind(project_ids)
    .execute(&mut **tx)
    .await
    .map_err(unavailable)?
    .rows_affected();
    if assigned != project_ids.len() as u64 {
        return Err(GatewayError::ManagementConflict);
    }
    Ok(())
}

#[async_trait]
impl ManagementStore for PostgresStore {
    async fn grants(&self) -> GatewayResult<Vec<Grant>> {
        sqlx::query("SELECT * FROM management_grant_details ORDER BY service_name, id")
            .try_map(grant)
            .fetch_all(&self.pool)
            .await
            .map_err(unavailable)
    }

    async fn grant_keys(&self, id: Uuid) -> GatewayResult<Option<Vec<GrantKey>>> {
        // Issuance provenance survives scope changes. Do not filter on current
        // project delegation, grant limits or the key's lifecycle state.
        let keys = sqlx::query(
            "SELECT d.*, a.created_at, a.last_used_at, p.name AS project_name,
                    d.managed_inherit IS NOT NULL AND
                    p.management_grant_id IS DISTINCT FROM d.management_grant_id AS project_detached
             FROM management_key_details d
             JOIN api_keys a ON a.id=d.id
             JOIN projects p ON p.id=d.project_id
             WHERE d.management_grant_id=$1
             ORDER BY a.created_at DESC, d.id",
        )
        .bind(id)
        .try_map(|row| {
            Ok(GrantKey {
                project_name: row.try_get("project_name")?,
                project_detached: row.try_get("project_detached")?,
                created_at: row.try_get("created_at")?,
                last_used_at: row.try_get("last_used_at")?,
                key: key(row)?,
            })
        })
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        if keys.is_empty()
            && sqlx::query("SELECT id FROM service_management_grants WHERE id=$1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .map_err(unavailable)?
                .is_none()
        {
            return Ok(None);
        }
        Ok(Some(keys))
    }

    async fn add_grant(
        &self,
        request: GrantRequest,
        mut audit: AuditEventCreate,
    ) -> GatewayResult<Grant> {
        request.validate()?;
        let (p, service, project, max_projects, limits) = match &request {
            GrantRequest::Service {
                principal,
                service_name,
                project_id,
                limits,
            } => (
                *principal,
                Some(service_name),
                Some(*project_id),
                None,
                limits,
            ),
            GrantRequest::Projects {
                principal,
                max_projects,
                limits,
                ..
            } => (*principal, None, None, Some(*max_projects), limits),
        };
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO service_management_grants
                (tenant_id,client_id,object_id,service_name,project_id,max_projects,limits)
             VALUES ($1,$2,$3,$4,$5,$6,$7) RETURNING id",
        )
        .bind(p.tenant_id)
        .bind(p.client_id)
        .bind(p.object_id)
        .bind(service)
        .bind(project)
        .bind(max_projects)
        .bind(limits.as_ref().map(Json))
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            if is_foreign_key_violation(&e) {
                GatewayError::InvalidManagementRequest
            } else if is_unique_violation(&e) {
                GatewayError::ManagementConflict
            } else {
                unavailable(e)
            }
        })?;
        set_grant_scope(&mut tx, id, &request).await?;
        let value = read_grant(&mut tx, id).await?;
        audit.target_id = Some(id.to_string());
        audit.after = Some(serde_json::json!(value));
        insert_audit_event(&mut *tx, audit).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(value)
    }

    async fn edit_grant(
        &self,
        id: Uuid,
        patch: GrantPatch,
        mut audit: AuditEventCreate,
    ) -> GatewayResult<Option<Grant>> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        // Take the issuance lock before reading scope in a fresh statement.
        // A workload may have provisioned another project while we waited.
        if sqlx::query("SELECT id FROM service_management_grants WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(unavailable)?
            .is_none()
        {
            return Ok(None);
        }
        let mut current = read_grant(&mut tx, id).await?;
        audit.before = Some(serde_json::json!(current));
        let changes_scope = patch.project_ids.is_some() || patch.service_names.is_some();
        current.request.apply_patch(patch)?;
        let (max_projects, limits) = match &current.request {
            GrantRequest::Service { limits, .. } => (None, limits),
            GrantRequest::Projects {
                max_projects,
                limits,
                ..
            } => (Some(*max_projects), limits),
        };
        sqlx::query("UPDATE service_management_grants SET max_projects=$2, limits=$3 WHERE id=$1")
            .bind(id)
            .bind(max_projects)
            .bind(limits.as_ref().map(Json))
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        if changes_scope {
            set_grant_scope(&mut tx, id, &current.request).await?;
        }
        let value = read_grant(&mut tx, id).await?;
        audit.after = Some(serde_json::json!(value));
        insert_audit_event(&mut *tx, audit).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(Some(value))
    }

    async fn remove_grant(&self, id: Uuid, mut audit: AuditEventCreate) -> GatewayResult<bool> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let Some(value) =
            sqlx::query("SELECT * FROM management_grant_details WHERE id=$1 FOR UPDATE")
                .bind(id)
                .try_map(grant)
                .fetch_optional(&mut *tx)
                .await
                .map_err(unavailable)?
        else {
            return Ok(false);
        };
        sqlx::query("DELETE FROM service_management_grants WHERE id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        audit.before = Some(serde_json::json!(value));
        insert_audit_event(&mut *tx, audit).await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(true)
    }

    async fn services(&self, p: Principal, name: Option<&str>) -> GatewayResult<Vec<Service>> {
        sqlx::query(
            "SELECT s.name, s.route_pattern, s.allowed_methods,
                CASE WHEN $4::text IS NULL THEN '[]'::jsonb
                     ELSE s.openapi_endpoints END AS openapi_endpoints
             FROM effective_service_registrations s
             WHERE s.enabled AND ($4 IS NULL OR s.name=$4) AND EXISTS (
                 SELECT 1 FROM service_management_grants g
                 LEFT JOIN management_grant_services a ON a.grant_id=g.id
                 WHERE g.tenant_id=$1 AND g.client_id=$2 AND g.object_id=$3
                   AND COALESCE(g.service_name,a.service_name)=s.name)
             ORDER BY s.name",
        )
        .bind(p.tenant_id)
        .bind(p.client_id)
        .bind(p.object_id)
        .bind(name)
        .try_map(|row| {
            let allowed_methods: Vec<String> = row.try_get("allowed_methods")?;
            let Json(mut endpoints): Json<Vec<ServiceOpenApiEndpoint>> =
                row.try_get("openapi_endpoints")?;
            endpoints.retain(|e| {
                allowed_methods
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(&e.method))
            });
            Ok(Service {
                name: row.try_get("name")?,
                route_pattern: row.try_get("route_pattern")?,
                allowed_methods,
                endpoints,
            })
        })
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)
    }

    async fn management_projects(&self, p: Principal) -> GatewayResult<Vec<ProjectResponse>> {
        let rows = sqlx::query(
            "SELECT p.* FROM management_project_details p
            JOIN service_management_grants g ON p.management_grant_id=g.id
            WHERE g.tenant_id=$1 AND g.client_id=$2 AND g.object_id=$3 ORDER BY p.name",
        )
        .bind(p.tenant_id)
        .bind(p.client_id)
        .bind(p.object_id)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)?;
        rows.into_iter().map(project_response_from_row).collect()
    }

    async fn new_management_project(
        &self,
        p: Principal,
        request: NewProject,
        request_id: &str,
    ) -> GatewayResult<ProjectResponse> {
        gateway_core::projects::validate_project_name(&request.name)?;
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let (grant_id, max_projects): (Uuid, i32) = sqlx::query_as(
            "SELECT id, max_projects FROM service_management_grants
             WHERE tenant_id=$1 AND client_id=$2 AND object_id=$3
             AND max_projects IS NOT NULL FOR UPDATE",
        )
        .bind(p.tenant_id)
        .bind(p.client_id)
        .bind(p.object_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?
        .ok_or(GatewayError::InsufficientEntraAuthorization)?;
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM projects WHERE management_grant_id=$1")
                .bind(grant_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
        if count >= i64::from(max_projects) {
            return Err(GatewayError::ManagementConflict);
        }
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO projects(name,management_grant_id,created_by_grant_id,created_by_client_id)
             VALUES($1,$2,$2,$3) RETURNING id",
        )
        .bind(request.name.trim())
        .bind(grant_id)
        .bind(p.client_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            if is_unique_violation(&e) {
                GatewayError::DuplicateProject
            } else {
                unavailable(e)
            }
        })?;
        // New projects need a service-only layer to replace the LiteLLM fallback.
        // Never overwrite policies on an existing delegated project.
        let policy = KeyPolicy {
            allowed_providers: vec![Provider::InternalService],
            ..KeyPolicy::neutral_layer(1)
        };
        sqlx::query(
            "INSERT INTO policy_layers(id,layer_kind,scope_id,policy,guardrail_policy)
             VALUES ($1,'project',$2,$3,$4)",
        )
        .bind(Uuid::new_v4())
        .bind(id.to_string())
        .bind(Json(policy))
        .bind(Json(GuardrailPolicy::default()))
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
        let result = project_links(&mut tx, grant_id, id, &request.service_names).await?;
        audit(
            &mut tx,
            grant_id,
            "management.projects:create",
            ("project", id),
            serde_json::json!({"principal":p,"project":result}),
            request_id,
        )
        .await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }

    async fn assign_project_services(
        &self,
        p: Principal,
        project_id: Uuid,
        services: Vec<String>,
        request_id: &str,
    ) -> GatewayResult<ProjectResponse> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let grant_id: Uuid = sqlx::query_scalar(
            "SELECT g.id FROM service_management_grants g
            JOIN projects p ON p.management_grant_id=g.id
            WHERE g.tenant_id=$1 AND g.client_id=$2 AND g.object_id=$3 AND p.id=$4
            FOR UPDATE OF g,p",
        )
        .bind(p.tenant_id)
        .bind(p.client_id)
        .bind(p.object_id)
        .bind(project_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?
        .ok_or(GatewayError::InsufficientEntraAuthorization)?;
        sqlx::query("UPDATE projects SET updated_at=now() WHERE id=$1")
            .bind(project_id)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        let result = project_links(&mut tx, grant_id, project_id, &services).await?;
        audit(
            &mut tx,
            grant_id,
            "management.projects:services",
            ("project", project_id),
            serde_json::json!({"principal":p,"service_names":result.service_names}),
            request_id,
        )
        .await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(result)
    }

    async fn managed_keys(&self, p: Principal, scope: KeyScope) -> GatewayResult<Vec<ManagedKey>> {
        let (grant_id, project_id) = key_grant(&self.pool, p, &scope).await?;
        sqlx::query(
            "SELECT k.* FROM management_key_details k
             JOIN service_management_grants g ON k.management_grant_id=g.id
             JOIN projects p ON p.id=k.project_id
             WHERE g.id=$1 AND k.project_id=$2 AND g.limits IS NOT NULL
               AND (g.project_id=p.id OR p.management_grant_id=g.id) ORDER BY k.id",
        )
        .bind(grant_id)
        .bind(project_id)
        .try_map(key)
        .fetch_all(&self.pool)
        .await
        .map_err(unavailable)
    }

    async fn change_key(
        &self,
        p: Principal,
        scope: KeyScope,
        change: Change,
        request_id: &str,
    ) -> GatewayResult<Option<(ManagedKey, Option<VirtualKeyMaterial>)>> {
        let (grant_id, project_id) = key_grant(&self.pool, p, &scope).await?;
        let material = if matches!(change, Change::Create(..) | Change::Rotate(_)) {
            Some(gateway_core::auth::run_key_crypto(VirtualKeyMaterial::generate).await?)
        } else {
            None
        };
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        // Serialize issuance across every project covered by the same ceiling.
        let Json(limits): Json<Limits> = sqlx::query_scalar(
            "SELECT limits FROM service_management_grants WHERE id=$1 AND limits IS NOT NULL FOR UPDATE",
        )
        .bind(grant_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?
        .ok_or(GatewayError::InsufficientEntraAuthorization)?;
        let service = match &scope {
            KeyScope::Service(name) => {
                if matches!(change, Change::Assign(..)) {
                    return Err(GatewayError::InsufficientEntraAuthorization);
                }
                let (pattern, enabled): (String, bool) = sqlx::query_as(
                    "SELECT route_pattern,enabled
                    FROM effective_service_registrations WHERE name=$1",
                )
                .bind(name)
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
                if !enabled && !matches!(change, Change::Disable(_) | Change::Revoke(_)) {
                    return Err(GatewayError::DisabledService);
                }
                Some((name, service_route_policy_route(&pattern)))
            }
            KeyScope::Project(_) => {
                sqlx::query(
                    "SELECT id FROM projects WHERE id=$1 AND management_grant_id=$2 FOR SHARE",
                )
                .bind(project_id)
                .bind(grant_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(unavailable)?
                .ok_or(GatewayError::InsufficientEntraAuthorization)?;
                None
            }
        };
        let (action, id) = match change {
            Change::Create(request, links) => {
                let (names, routes) = match service {
                    Some((name, route)) => (vec![name.clone()], vec![route]),
                    None => (vec![], vec![]),
                };
                let issuance = limits.issue(request, names, routes)?;
                let active: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM api_keys
                    WHERE management_grant_id=$1 AND revoked_at IS NULL AND expires_at>now()",
                )
                .bind(grant_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
                if active >= i64::from(limits.max_active_keys) {
                    return Err(GatewayError::ManagementConflict);
                }
                let m = material
                    .as_ref()
                    .ok_or(GatewayError::InvalidConfiguration)?;
                let id: Uuid = sqlx::query_scalar(
                    "INSERT INTO api_keys (owner_type,project_id,management_grant_id,key_prefix,
                        key_hash,name,expires_at,managed_service,managed_inherit)
                     VALUES ('project',$1,$2,$3,$4,$5,now()+make_interval(secs => $6),$7,$8)
                     RETURNING id",
                )
                .bind(project_id)
                .bind(grant_id)
                .bind(&m.key_prefix)
                .bind(&m.key_hash)
                .bind(issuance.name)
                .bind(f64::from(issuance.ttl_seconds))
                .bind(service.map(|(name, _)| name))
                .bind(service.is_none().then_some(links.is_none()))
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?;
                if let Some(names) = links {
                    validate_links(&mut tx, grant_id, &names).await?;
                    Self::replace_key_service_links_in_tx(&mut tx, id, &names).await?;
                }
                Self::upsert_policy_in_tx(&mut tx, id, &issuance.policy).await?;
                Self::upsert_guardrail_policy_in_tx(&mut tx, id, &GuardrailPolicy::default())
                    .await?;
                ("create", id)
            }
            _ => {
                let (id, action, paused, revoke, assignment) = match change {
                    Change::Enable(id) => (id, "enable", Some(false), false, None),
                    Change::Disable(id) => (id, "disable", Some(true), false, None),
                    Change::Revoke(id) => (id, "revoke", None, true, None),
                    Change::Rotate(id) => (id, "rotate", None, false, None),
                    Change::Assign(id, links) => (id, "services", None, false, Some(links)),
                    Change::Create(..) => unreachable!(),
                };
                let Some((revoked, expired, disabled)): Option<(bool, bool, bool)> =
                    sqlx::query_as(
                        "SELECT revoked_at IS NOT NULL,expires_at<=now(),disabled FROM api_keys
                     WHERE id=$1 AND management_grant_id=$2 AND project_id=$3 FOR UPDATE",
                    )
                    .bind(id)
                    .bind(grant_id)
                    .bind(project_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(unavailable)?
                else {
                    return Ok(None);
                };
                if revoked || ((disabled || expired) && !revoke && paused != Some(true)) {
                    return Err(GatewayError::ManagementConflict);
                }
                let inherit = assignment.as_ref().map(Option::is_none);
                if let Some(links) = assignment {
                    let names = links.unwrap_or_default();
                    validate_links(&mut tx, grant_id, &names).await?;
                    Self::replace_key_service_links_in_tx(&mut tx, id, &names).await?;
                }
                sqlx::query(
                    "UPDATE api_keys SET management_disabled=COALESCE($2,management_disabled),
                     disabled=disabled OR $3, revoked_at=CASE WHEN $3 THEN now() ELSE revoked_at END,
                     key_prefix=COALESCE($4,key_prefix), key_hash=COALESCE($5,key_hash),
                     updated_at=now(),
                     managed_inherit=COALESCE($6,managed_inherit) WHERE id=$1",
                )
                .bind(id)
                .bind(paused)
                .bind(revoke)
                .bind(material.as_ref().map(|m| &m.key_prefix))
                .bind(material.as_ref().map(|m| &m.key_hash))
                .bind(inherit)
                .execute(&mut *tx)
                .await
                .map_err(unavailable)?;
                (action, id)
            }
        };
        let value = sqlx::query("SELECT * FROM management_key_details WHERE id=$1")
            .bind(id)
            .try_map(key)
            .fetch_one(&mut *tx)
            .await
            .map_err(unavailable)?;
        let snapshot = serde_json::json!({
            "grant_id": grant_id,
            "principal": p,
            "project_id": project_id,
            "service_names": value.service_names,
            "inherit_project_services": value.inherit_project_services,
            "disabled": value.disabled,
            "expires_at": value.expires_at,
        });
        audit(
            &mut tx,
            grant_id,
            &format!("management.keys:{action}"),
            ("key", id),
            snapshot,
            request_id,
        )
        .await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(Some((value, material)))
    }
}
