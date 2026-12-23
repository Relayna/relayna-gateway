use super::*;
use axum::extract::{rejection::JsonRejection, DefaultBodyLimit};
use gateway_core::request_log::{Side, MANAGE, READ, REVEAL};
use gateway_store::postgres::request_log::{LogQuery, Reason, RequestLogs, UpdateError, Versioned};
use serde_json::json;
use uuid::Uuid;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin-ui/admin/request-logs/search", post(search))
        .route(
            "/admin-ui/admin/request-logs/settings",
            get(settings).put(save),
        )
        .route("/admin-ui/admin/request-logs/{id}/preview", post(preview))
        .route("/admin-ui/admin/request-logs/{id}/reveal", post(reveal))
        .layer(DefaultBodyLimit::max(128 * 1024))
        .layer(axum::middleware::map_response(
            |mut response: Response| async move {
                response.headers_mut().insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, no-store"),
                );
                response.headers_mut().insert(
                    header::X_CONTENT_TYPE_OPTIONS,
                    HeaderValue::from_static("nosniff"),
                );
                response
            },
        ))
}

async fn search(
    State(state): State<AppState>,
    Extension(logs): Extension<RequestLogs>,
    headers: HeaderMap,
    input: Result<Json<LogQuery>, JsonRejection>,
) -> Response {
    let actor = match require_admin_scope(&state, &headers, SCOPE_USAGE_READ).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Ok(Json(query)) = input else {
        return error_response(&headers, GatewayError::InvalidUsageQuery);
    };
    let can_read = actor.has_scope(READ);
    let can_reveal = can_read && actor.has_scope(REVEAL) && logs.can_reveal(actor.member_id);
    match logs.search(query, can_read, can_reveal).await {
        Ok(page) => Json(page).into_response(),
        Err(error) => error_response(&headers, error),
    }
}

fn config(logs: &RequestLogs, v: Versioned) -> Response {
    Json(json!({
        "settings": v.settings,
        "revision": v.revision,
        "encryption_ready": logs.encryption_ready(),
        "reveal_ready": logs.reveal_ready(),
    }))
    .into_response()
}

async fn settings(
    State(state): State<AppState>,
    Extension(logs): Extension<RequestLogs>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = require_admin_scope(&state, &headers, MANAGE).await {
        return r;
    }
    match logs.settings().await {
        Ok(v) => config(&logs, v),
        Err(error) => error_response(&headers, error),
    }
}

fn problem(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({"error":{"code":code,"message":message}})),
    )
        .into_response()
}

async fn save(
    State(state): State<AppState>,
    Extension(logs): Extension<RequestLogs>,
    headers: HeaderMap,
    input: Result<Json<Versioned>, JsonRejection>,
) -> Response {
    let actor = match require_admin_scope(&state, &headers, MANAGE).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Ok(Json(value)) = input else {
        return problem(
            StatusCode::BAD_REQUEST,
            "invalid_log_settings",
            "Check all fields and the settings size.",
        );
    };
    let mut event = admin_audit_event(
        &headers,
        &actor,
        "request_logs:configure",
        "request_log_settings",
        None,
    );
    event.request_id = Uuid::new_v4().to_string();
    event.user_agent = None;
    event.ip = None;
    match logs.update(value, event).await {
        Ok(v) => config(&logs, v),
        Err(UpdateError::Conflict) => problem(
            StatusCode::CONFLICT,
            "log_settings_changed",
            "Settings changed in another session. Reload and review before saving.",
        ),
        Err(UpdateError::Invalid(msg)) => {
            problem(StatusCode::BAD_REQUEST, "invalid_log_settings", msg)
        }
        Err(UpdateError::Unavailable) => error_response(&headers, GatewayError::StoreUnavailable),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    side: Side,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reveal {
    side: Side,
    reason: Reason,
    confirm: bool,
}

async fn preview(
    State(state): State<AppState>,
    Extension(logs): Extension<RequestLogs>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    input: Result<Json<Preview>, JsonRejection>,
) -> Response {
    content(
        &state,
        &logs,
        &headers,
        id,
        false,
        input.ok().map(|Json(v)| (v.side, None)),
    )
    .await
}
async fn reveal(
    State(state): State<AppState>,
    Extension(logs): Extension<RequestLogs>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    input: Result<Json<Reveal>, JsonRejection>,
) -> Response {
    content(
        &state,
        &logs,
        &headers,
        id,
        true,
        input
            .ok()
            .and_then(|Json(v)| v.confirm.then_some((v.side, Some(v.reason)))),
    )
    .await
}

async fn content(
    state: &AppState,
    logs: &RequestLogs,
    headers: &HeaderMap,
    id: Uuid,
    reveal: bool,
    request: Option<(Side, Option<Reason>)>,
) -> Response {
    let actor = match require_admin_scopes(state, headers, &[]).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let action = if reveal {
        "request_logs:reveal"
    } else {
        "request_logs:preview"
    };
    let mut audit = admin_audit_event(
        headers,
        &actor,
        action,
        "request_traffic",
        Some(id.to_string()),
    );
    // Only typed choices enter the audit trail. No free-text explanations,
    // client-supplied correlation IDs or user-agent strings on this surface.
    audit.request_id = Uuid::new_v4().to_string();
    audit.user_agent = None;
    audit.ip = None;
    let authorized = actor.has_scope(SCOPE_USAGE_READ)
        && actor.has_scope(READ)
        && (!reveal || actor.has_scope(REVEAL));
    if !authorized || request.is_none() {
        audit.after = Some(
            json!({"result":"denied","side":request.map(|v|v.0),"reason":request.and_then(|v|v.1)}),
        );
        if let Err(error) = state.store.record_audit_event(audit).await {
            return error_response(headers, error);
        }
        if !authorized {
            return error_response(headers, GatewayError::InsufficientOperatorScope);
        }
        return problem(
            StatusCode::BAD_REQUEST,
            "invalid_log_access",
            "Select one side. Reveals also require a reason and confirmation.",
        );
    }
    let (side, reason) = request.expect("validated request");
    match logs.content(id, side, reason, audit).await {
        Ok(part) => Json(part).into_response(),
        Err(error) => error_response(headers, error),
    }
}
