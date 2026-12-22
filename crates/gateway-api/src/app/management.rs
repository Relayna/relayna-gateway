use super::*;
use gateway_core::management::{
    Change, GrantPatch, GrantRequest, IssueRequest, KeyScope, ManagedKey, NewProject, Principal,
    ProjectIssueRequest, ServiceAssignment, MANAGE_KEYS, MANAGE_PROJECTS, READ_SERVICES,
};
use uuid::Uuid;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/admin-ui/admin/management-grants",
            get(grants).post(add_grant),
        )
        .route(
            "/admin-ui/admin/management-grants/{id}",
            delete(remove_grant).patch(edit_grant),
        )
        .route(
            "/admin-ui/admin/management-grants/{id}/keys",
            get(grant_keys),
        )
        .route(
            "/management/v1/projects",
            get(projects).post(create_project),
        )
        .route(
            "/management/v1/projects/{project_id}/services",
            axum::routing::put(assign_project_services),
        )
        .route(
            "/management/v1/projects/{project_id}/keys",
            get(project_keys).post(create_project_key),
        )
        .route(
            "/management/v1/projects/{project_id}/keys/{id}/services",
            axum::routing::put(assign_key_services).delete(inherit_services),
        )
        .route("/management/v1/services", get(services))
        .route("/management/v1/services/{name}", get(service))
        .route("/management/v1/services/{name}/endpoints", get(endpoints))
        .route(
            "/management/v1/services/{name}/keys",
            get(keys).post(create),
        )
        .nest(
            "/management/v1/services/{name}/keys",
            actions(KeyScope::Service),
        )
        .nest(
            "/management/v1/projects/{project_id}/keys",
            actions(KeyScope::Project),
        )
}

fn actions<T: serde::de::DeserializeOwned + Send + 'static>(
    scope: fn(T) -> KeyScope,
) -> Router<AppState> {
    let action = |change: fn(Uuid) -> Change| {
        post(
            move |State(state), headers: HeaderMap, Path((target, id)): Path<(T, Uuid)>| {
                mutate(state, headers, scope(target), change(id))
            },
        )
    };
    Router::new()
        .route("/{id}/disable", action(Change::Disable))
        .route("/{id}/enable", action(Change::Enable))
        .route("/{id}/revoke", action(Change::Revoke))
        .route("/{id}/rotate", action(Change::Rotate))
}

async fn grants(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(response) = require_admin(&state, &headers).await {
        return response;
    }
    let result = async { state.store.management()?.grants().await }.await;
    respond(&headers, result)
}

async fn grant_keys(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    if let Some(response) = require_admin(&state, &headers).await {
        return response;
    }
    match async { state.store.management()?.grant_keys(id).await }.await {
        Ok(Some(keys)) => ([(header::CACHE_CONTROL, "no-store")], Json(keys)).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => error_response(&headers, error),
    }
}

async fn add_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<GrantRequest>,
) -> Response {
    let actor = match require_admin_scope(&state, &headers, SCOPE_OPERATORS_MANAGE).await {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let audit = admin_audit_event(
        &headers,
        &actor,
        "management_grants:create",
        "management_grant",
        None,
    );
    match async { state.store.management()?.add_grant(request, audit).await }.await {
        Ok(value) => (StatusCode::CREATED, Json(value)).into_response(),
        Err(error) => error_response(&headers, error),
    }
}

async fn edit_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(patch): Json<GrantPatch>,
) -> Response {
    let actor = match require_admin_scope(&state, &headers, SCOPE_OPERATORS_MANAGE).await {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let audit = admin_audit_event(
        &headers,
        &actor,
        "management_grants:update",
        "management_grant",
        Some(id.to_string()),
    );
    match async { state.store.management()?.edit_grant(id, patch, audit).await }.await {
        Ok(Some(value)) => Json(value).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => error_response(&headers, error),
    }
}

async fn remove_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    let actor = match require_admin_scope(&state, &headers, SCOPE_OPERATORS_MANAGE).await {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let audit = admin_audit_event(
        &headers,
        &actor,
        "management_grants:delete",
        "management_grant",
        Some(id.to_string()),
    );
    match async { state.store.management()?.remove_grant(id, audit).await }.await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => error_response(&headers, error),
    }
}

async fn principal(state: &AppState, headers: &HeaderMap, role: &str) -> GatewayResult<Principal> {
    let verifier = state
        .owner_entra_verifier
        .as_ref()
        .ok_or(GatewayError::MissingEntraAuthorization)?;
    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    let request_id = request_id_from_headers(headers);
    let identity = verifier
        .verify_authorization_with_context(
            authorization,
            Timestamp::now(),
            EntraAuthDebugContext::new("management", Some(&request_id)),
        )
        .await?;
    Principal::authorize(&identity, role)
}

fn respond<T: Serialize>(headers: &HeaderMap, result: GatewayResult<T>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => error_response(headers, error),
    }
}

async fn services(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let result = async {
        let p = principal(&state, &headers, READ_SERVICES).await?;
        state.store.management()?.services(p, None).await
    }
    .await;
    respond(&headers, result)
}

async fn lookup(
    state: &AppState,
    headers: &HeaderMap,
    name: &str,
) -> GatewayResult<gateway_core::management::Service> {
    let p = principal(state, headers, READ_SERVICES).await?;
    state
        .store
        .management()?
        .services(p, Some(name))
        .await?
        .pop()
        .ok_or(GatewayError::InsufficientEntraAuthorization)
}

async fn service(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    respond(&headers, lookup(&state, &headers, &name).await)
}

async fn endpoints(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    respond(
        &headers,
        lookup(&state, &headers, &name).await.map(|s| s.endpoints),
    )
}

async fn projects(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let result = async {
        let p = principal(&state, &headers, MANAGE_PROJECTS).await?;
        state.store.management()?.management_projects(p).await
    }
    .await;
    respond(&headers, result)
}

async fn create_project(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<NewProject>,
) -> Response {
    let result = async {
        let p = principal(&state, &headers, MANAGE_PROJECTS).await?;
        state
            .store
            .management()?
            .new_management_project(p, request, &request_id_from_headers(&headers))
            .await
    }
    .await;
    match result {
        Ok(project) => (StatusCode::CREATED, Json(project)).into_response(),
        Err(error) => error_response(&headers, error),
    }
}

async fn assign_project_services(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(request): Json<ServiceAssignment>,
) -> Response {
    let result = async {
        let p = principal(&state, &headers, MANAGE_PROJECTS).await?;
        state
            .store
            .management()?
            .assign_project_services(
                p,
                id,
                request.service_names,
                &request_id_from_headers(&headers),
            )
            .await
    }
    .await;
    respond(&headers, result)
}

async fn keys(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    list_keys(state, headers, KeyScope::Service(name)).await
}

async fn project_keys(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    list_keys(state, headers, KeyScope::Project(id)).await
}

async fn list_keys(state: AppState, headers: HeaderMap, scope: KeyScope) -> Response {
    let result = async {
        let p = principal(&state, &headers, MANAGE_KEYS).await?;
        state.store.management()?.managed_keys(p, scope).await
    }
    .await;
    respond(&headers, result)
}

async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(request): Json<IssueRequest>,
) -> Response {
    mutate(
        state,
        headers,
        KeyScope::Service(name),
        Change::Create(request, None),
    )
    .await
}

async fn create_project_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(request): Json<ProjectIssueRequest>,
) -> Response {
    mutate(state, headers, KeyScope::Project(id), request.into_change()).await
}

async fn assign_key_services(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
    Json(request): Json<ServiceAssignment>,
) -> Response {
    mutate(
        state,
        headers,
        KeyScope::Project(project),
        Change::Assign(id, Some(request.service_names)),
    )
    .await
}

async fn inherit_services(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
) -> Response {
    mutate(
        state,
        headers,
        KeyScope::Project(project),
        Change::Assign(id, None),
    )
    .await
}

#[derive(Serialize)]
struct IssuedKey {
    key: ManagedKey,
    raw_key: String,
}

async fn mutate(state: AppState, headers: HeaderMap, scope: KeyScope, change: Change) -> Response {
    let created = matches!(change, Change::Create(..));
    let result = async {
        let p = principal(&state, &headers, MANAGE_KEYS).await?;
        state
            .store
            .management()?
            .change_key(p, scope, change, &request_id_from_headers(&headers))
            .await
    }
    .await;
    match result {
        Ok(Some((key, Some(material)))) => {
            let status = if created {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            (
                status,
                [(header::CACHE_CONTROL, "no-store")],
                Json(IssuedKey {
                    key,
                    raw_key: material.raw_key,
                }),
            )
                .into_response()
        }
        Ok(Some((key, None))) => Json(key).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => error_response(&headers, error),
    }
}
