use super::{error_response, request_id_from_headers, require_admin_scope, AppState};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap},
    response::{IntoResponse, Response},
    Json,
};
use gateway_core::{
    task_outputs::{read_status, valid_artifact_name, valid_task_id, TaskStatus},
    validate_service_name, GatewayError, GatewayResult, SCOPE_TASKS_READ,
};
use std::time::Duration;

static TASK_READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);

pub(super) async fn detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((service, task_id)): Path<(String, String)>,
) -> Response {
    if let Err(response) = require_admin_scope(&state, &headers, SCOPE_TASKS_READ).await {
        return response;
    }
    let Ok(_permit) = TASK_READS.try_acquire() else {
        return error_response(&headers, GatewayError::GatewayOverloaded);
    };
    match task_status(&state, &headers, &service, &task_id).await {
        Ok(status) => (
            [(header::CACHE_CONTROL, "private, no-store")],
            Json(status.into_detail()),
        )
            .into_response(),
        Err(error) => error_response(&headers, error),
    }
}

pub(super) async fn artifact(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((service, task_id, name)): Path<(String, String, String)>,
) -> Response {
    if let Err(response) = require_admin_scope(&state, &headers, SCOPE_TASKS_READ).await {
        return response;
    }
    if !valid_artifact_name(&name) {
        return error_response(&headers, GatewayError::UnsupportedRoute);
    }
    let Ok(_permit) = TASK_READS.try_acquire() else {
        return error_response(&headers, GatewayError::GatewayOverloaded);
    };
    let result = task_status(&state, &headers, &service, &task_id)
        .await
        .and_then(|status| status.download(&name));
    match result {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream".into()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{name}\""),
                ),
                (header::CACHE_CONTROL, "private, no-store".into()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
            ],
            bytes,
        )
            .into_response(),
        Err(error) => error_response(&headers, error),
    }
}

async fn task_status(
    state: &AppState,
    headers: &HeaderMap,
    service: &str,
    task_id: &str,
) -> GatewayResult<TaskStatus> {
    if !valid_task_id(task_id) || validate_service_name(service).is_err() {
        return Err(GatewayError::UnsupportedRoute);
    }
    let registration = task_registration(state, service).await?;
    let upstream = registration
        .upstream_base_url
        .as_deref()
        .ok_or(GatewayError::InvalidServiceUpstream)?;
    let timeout_ms =
        u64::try_from(registration.timeout_ms).map_err(|_| GatewayError::InvalidServiceUpstream)?;
    let request_id = request_id_from_headers(headers);
    read_status(
        upstream,
        registration.credential_secret.as_deref(),
        Duration::from_millis(timeout_ms.min(7_000)),
        task_id,
        &request_id,
    )
    .await
}

pub(super) async fn bridge_preview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(service): Path<String>,
) -> Response {
    if let Err(response) =
        require_admin_scope(&state, &headers, gateway_core::SCOPE_SERVICES_UPDATE).await
    {
        return response;
    }
    let Ok(_permit) = TASK_READS.try_acquire() else {
        return error_response(&headers, GatewayError::GatewayOverloaded);
    };
    let result = async {
        let registration = task_registration(&state, &service).await?;
        gateway_core::task_outputs::bridge_capabilities(
            registration
                .upstream_base_url
                .as_deref()
                .ok_or(GatewayError::IncompleteService)?,
            registration
                .credential_secret
                .as_deref()
                .ok_or(GatewayError::IncompleteService)?,
            Duration::from_millis(registration.timeout_ms.clamp(1, 7000) as u64),
            &request_id_from_headers(&headers),
        )
        .await
    }
    .await;
    match result {
        Ok(summary) => (
            [(header::CACHE_CONTROL, "private, no-store")],
            Json(summary),
        )
            .into_response(),
        Err(error) => error_response(&headers, error),
    }
}

async fn task_registration(
    state: &AppState,
    service: &str,
) -> GatewayResult<gateway_core::ServiceRegistration> {
    validate_service_name(service)?;
    let registration = state
        .store
        .service_registration(service)
        .await?
        .filter(|registration| {
            registration.access.is_task_service()
                && registration
                    .allowed_methods
                    .iter()
                    .any(|method| method == "GET")
        })
        .ok_or(GatewayError::MissingService)?;
    registration.ensure_routable()?;
    Ok(registration)
}
