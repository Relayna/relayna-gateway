//! Only the portable SDK routes, status subscription and stateless Tasks RPCs.
use super::*;
use gateway_core::endpoint_access::BridgeSettings;

pub(super) fn configure(ctx: &mut PingoraContext, req: &RequestHeader) -> GatewayResult<()> {
    let Some(settings) = &ctx.access.relayna_bridge else {
        return Ok(());
    };
    let path = ctx
        .endpoint_path
        .as_deref()
        .ok_or(GatewayError::UnsupportedRoute)?;
    // Do not pass alternate cancellation modes, query credentials or ambiguous
    // replay/protocol selectors into the service. Global submit consumes its
    // service selector locally before this check.
    let query = ctx
        .global_task
        .as_ref()
        .map_or_else(|| req.uri.query(), |route| route.query.as_deref());
    if query.is_some_and(|q| {
        !(path.starts_with("/history/") || path.starts_with("/ws/")) || !valid_cursor(q)
    }) || [
        "last-event-id",
        "mcp-method",
        "mcp-protocol-version",
        "mcp-name",
        "origin",
    ]
    .iter()
    .any(|name| req.headers.get_all(*name).iter().nth(1).is_some())
        || req.headers.contains_key("content-encoding")
    {
        return Err(GatewayError::UnsupportedRoute);
    }
    if websocket::upgrade_requested(req) {
        if req.method != http::Method::GET
            || !path.strip_prefix("/ws/").is_some_and(valid_task_id)
            || req.headers.contains_key("sec-websocket-protocol")
        {
            return Err(GatewayError::UnsupportedRoute);
        }
        ctx.access.websocket = settings.websocket.clone();
        ctx.task_operation = Some(TaskOperation::Events);
    } else if settings.mcp_tasks && path == "/mcp" && req.method == http::Method::POST {
        let method = header_value(req, "mcp-method").ok_or(GatewayError::UnsupportedRoute)?;
        if header_value(req, "mcp-protocol-version") != Some("2026-07-28")
            || !matches!(
                method,
                "server/discover" | "tools/list" | "tools/call" | "tasks/get" | "tasks/cancel"
            )
        {
            return Err(GatewayError::UnsupportedRoute);
        }
        ctx.task_operation = Some(TaskOperation::Mcp(method.to_owned()));
    }
    Ok(())
}

fn valid_cursor(query: &str) -> bool {
    let mut pairs = url::form_urlencoded::parse(query.as_bytes());
    matches!(pairs.next(), Some((key,val)) if key=="after" && !val.is_empty() && val.len()<=512)
        && pairs.next().is_none()
}

pub(super) fn authorize(ctx: &mut PingoraContext, service: &str) -> GatewayResult<()> {
    let identity = ctx
        .entra_identity
        .as_ref()
        .ok_or(GatewayError::PolicyDenied)?;
    let principal = BridgeSettings::principal(service, identity)?;
    let path = ctx
        .endpoint_path
        .as_deref()
        .ok_or(GatewayError::UnsupportedRoute)?;
    match ctx
        .task_operation
        .as_ref()
        .ok_or(GatewayError::UnsupportedRoute)?
    {
        TaskOperation::Submit | TaskOperation::Mcp(_) => {}
        TaskOperation::Read if path == "/relayna/capabilities" => {}
        _ => {
            // All validated resource paths are /{operation}/{task_id}[/...].
            check_owner(&principal, path.split('/').nth(2).unwrap_or_default())?;
        }
    }
    ctx.bridge_principal = Some(principal);
    Ok(())
}

fn check_owner(principal: &str, task: &str) -> GatewayResult<()> {
    if task
        .strip_prefix(principal)
        .and_then(|suffix| suffix.strip_prefix('.'))
        .is_some_and(valid_task_id)
    {
        Ok(())
    } else {
        Err(GatewayError::PolicyDenied)
    }
}

pub(super) fn check_body(ctx: &PingoraContext, bytes: &[u8]) -> GatewayResult<Option<String>> {
    // Preserve the qualified ID check on ordinary global task submissions.
    let Some(principal) = &ctx.bridge_principal else {
        return match (&ctx.global_task, &ctx.task_operation) {
            (Some(route), Some(TaskOperation::Submit)) => {
                task_api::submission_id(bytes, &route.service).map(Some)
            }
            _ => Ok(None),
        };
    };
    match &ctx.task_operation {
        Some(TaskOperation::Submit) => {
            let service = principal.split('~').next().unwrap_or_default();
            let id = task_api::submission_id(bytes, service)?;
            check_owner(principal, &id)?;
            Ok(Some(id))
        }
        Some(TaskOperation::Mcp(method)) => {
            #[derive(serde::Deserialize)]
            struct Rpc {
                method: String,
                jsonrpc: String,
            }
            if bytes.trim_ascii_start().starts_with(b"{")
                && serde_json::from_slice::<Rpc>(bytes)
                    .is_ok_and(|rpc| rpc.method == *method && rpc.jsonrpc == "2.0")
            {
                Ok(None)
            } else {
                Err(GatewayError::InvalidTaskSubmission)
            }
        }
        _ => Ok(None),
    }
}

pub(super) fn prepare(req: &mut RequestHeader, principal: &str) -> PingoraResult<()> {
    // Begin with protocol headers only. Authentication and tracing are added later.
    let remove: Vec<_> = req
        .headers
        .keys()
        .filter(|name| {
            !matches!(
                name.as_str(),
                "accept"
                    | "content-type"
                    | "content-length"
                    | "transfer-encoding"
                    | "last-event-id"
                    | "connection"
                    | "upgrade"
                    | "sec-websocket-key"
                    | "sec-websocket-version"
                    | "origin"
                    | "mcp-protocol-version"
                    | "mcp-method"
                    | "mcp-name"
            )
        })
        .cloned()
        .collect();
    for name in remove {
        req.remove_header(&name);
    }
    req.insert_header("x-relayna-bridge-principal", principal)?;
    Ok(())
}

pub(super) fn record(ctx: &mut PingoraContext) {
    use gateway_core::traffic::bridge::{BridgeDiagnostics, BridgeTransport};
    if ctx.access.relayna_bridge.is_none() {
        return;
    }
    let transport = match &ctx.task_operation {
        _ if ctx.socket_requested => BridgeTransport::Websocket,
        Some(TaskOperation::Events) => BridgeTransport::Sse,
        Some(TaskOperation::Mcp(_)) => BridgeTransport::McpTasks,
        _ => BridgeTransport::Http,
    };
    let timing = ctx
        .traffic
        .upstream_timings
        .last()
        .and_then(|t| t.response_headers_ms);
    let mut row = BridgeDiagnostics::new(transport, ctx.traffic.attempts, timing);
    if ctx.traffic.client_status == Some(200)
        && ctx.traffic.diagnostics.upstream_status == Some(200)
        && ctx.traffic.diagnostics.failure_code.is_none()
        && ctx.response_body_prefix.len() == ctx.response_bytes_seen
    {
        if let Some((resource @ ("/status" | "/history"), id)) = ctx
            .endpoint_path
            .as_deref()
            .and_then(|p| p.rsplit_once('/'))
        {
            row.observe(id, resource == "/history", &ctx.response_body_prefix);
        }
    }
    ctx.traffic.diagnostics.bridge = Some(row);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bridge_evidence_requires_a_complete_successful_document() {
        let mut ctx = new_pingora_context_for_tests();
        record(&mut ctx);
        assert!(ctx.traffic.diagnostics.bridge.is_none());
        ctx.access.relayna_bridge = Some(Default::default());
        ctx.traffic.attempts = 3;
        ctx.endpoint_path = Some("/status/t".into());
        ctx.traffic.client_status = Some(200);
        ctx.traffic.diagnostics.upstream_status = Some(200);
        ctx.response_body_prefix =
            br#"{"event":{"task_id":"t","meta":{"bridge":{"phase":"polling"}}}}"#.to_vec();
        ctx.response_bytes_seen = ctx.response_body_prefix.len() + 1;
        record(&mut ctx);
        let row = ctx.traffic.diagnostics.bridge.as_ref().unwrap();
        assert_eq!(row.gateway_retries, Some(2));
        assert_eq!(row.poll_events, None);
        ctx.response_bytes_seen -= 1;
        record(&mut ctx);
        assert_eq!(ctx.traffic.diagnostics.bridge.unwrap().poll_events, Some(1));
    }

    #[test]
    fn bridge_rejects_ambiguous_headers_and_out_of_contract_queries() {
        let mut ctx = new_pingora_context_for_tests();
        ctx.access.relayna_bridge = Some(Default::default());
        ctx.endpoint_path = Some("/tasks/t/cancel".into());
        let mut request = RequestHeader::build("POST", b"/tasks/t/cancel?mode=hard", None).unwrap();
        assert!(configure(&mut ctx, &request).is_err());
        request.set_uri("/v1/tasks?service=example".parse().unwrap());
        ctx.global_task = GlobalTaskRoute::resolve(&request.method, &request.uri).unwrap();
        ctx.endpoint_path = Some("/tasks".into());
        configure(&mut ctx, &request).unwrap();
        request.append_header("mcp-method", "tools/list").unwrap();
        request.append_header("mcp-method", "tools/call").unwrap();
        assert!(configure(&mut ctx, &request).is_err());
    }

    #[test]
    fn one_opaque_replay_cursor() {
        assert!(valid_cursor("after=one%2Ftwo%3D"));
        for query in ["after=", "after=1&after=2", "token=x", ""] {
            assert!(!valid_cursor(query));
        }
    }

    #[test]
    fn bridge_only_routes_exact_sdk_endpoints() {
        let mut ctx = new_pingora_context_for_tests();
        let mut req = RequestHeader::build("GET", b"/ws/t?after=e1", None).unwrap();
        req.insert_header("upgrade", "websocket").unwrap();
        configure(&mut ctx, &req).unwrap();
        assert!(ctx.access.websocket.is_none());
        assert!(check_body(&ctx, b"").unwrap().is_none());
        ctx.global_task = GlobalTaskRoute::resolve(
            &http::Method::POST,
            &"/v1/tasks?service=report".parse().unwrap(),
        )
        .unwrap();
        ctx.task_operation = Some(TaskOperation::Submit);
        assert_eq!(
            check_body(&ctx, br#"{"task_id":"report~task"}"#)
                .unwrap()
                .as_deref(),
            Some("report~task")
        );
        ctx.global_task = None;
        ctx.access.relayna_bridge = Some(BridgeSettings {
            websocket: Some(Default::default()),
            mcp_tasks: true,
        });
        for path in ["/ws/", "/ws/t/events", "/events/t", "/ws/%2Ft", "/mcp"] {
            ctx.endpoint_path = Some(path.into());
            assert!(configure(&mut ctx, &req).is_err());
        }
        ctx.endpoint_path = Some("/ws/t".into());
        configure(&mut ctx, &req).unwrap();
        assert!(ctx.access.websocket.is_some());
        req.insert_header("sec-websocket-protocol", "other")
            .unwrap();
        assert!(configure(&mut ctx, &req).is_err());
        let mut req = RequestHeader::build("POST", b"/mcp", None).unwrap();
        ctx.endpoint_path = Some("/mcp".into());
        assert!(configure(&mut ctx, &req).is_err());
        req.insert_header("mcp-method", "other").unwrap();
        req.insert_header("mcp-protocol-version", "2026-07-28")
            .unwrap();
        assert!(configure(&mut ctx, &req).is_err());
        req.insert_header("mcp-method", "tasks/get").unwrap();
        configure(&mut ctx, &req).unwrap();
        ctx.bridge_principal = Some("report~one".into());
        assert!(check_body(&ctx, br#"{"jsonrpc":"2.0","method":"tasks/get"}"#).is_ok());
        for invalid in [r#"{"jsonrpc":"2.0","method":"tasks/cancel"}"#, "[]", "{}"] {
            assert!(check_body(&ctx, invalid.as_bytes()).is_err());
        }
        ctx.task_operation = Some(TaskOperation::Submit);
        assert!(check_body(&ctx, br#"{"task_id":"report~two.t"}"#).is_err());
        assert_eq!(
            check_body(&ctx, br#"{"task_id":"report~one.t"}"#)
                .unwrap()
                .unwrap(),
            "report~one.t"
        );
    }
}
