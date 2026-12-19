//! Managed Responses sockets. Only one admitted generation can be outstanding.
//! The synchronous response hook hands at most one settlement to Tokio and
//! the next request or terminal logger waits for it before proceeding.
use super::*;
use crate::accessa_transport::Messages;
use serde_json::Value;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Managed {
    pub(super) downstream: Messages,
    pub(super) upstream: Messages,
    turn: Option<Turn>,
    previous: Option<String>,
    pending: Option<tokio::task::JoinHandle<GatewayResult<()>>>,
}

struct Turn {
    id: String,
    model: String,
    reserved: bool,
    response_bytes: usize,
    started: Instant,
    admitted: Timestamp,
}

impl Managed {
    async fn settled(&mut self) -> GatewayResult<()> {
        if let Some(task) = self.pending.take() {
            // Fail closed on a stalled write. Dropping the handle leaves the write
            // running, but never holds the next generation or cleanup indefinitely.
            tokio::time::timeout(Duration::from_secs(4), task)
                .await
                .map_err(|_| GatewayError::StoreUnavailable)?
                .map_err(|_| GatewayError::StoreUnavailable)??;
        }
        Ok(())
    }
}

fn invalid() -> GatewayError {
    GatewayError::InvalidServicePayload
}

// After reassembly or rewriting, generate a fresh unpredictable client mask.
fn encode(out: &mut Vec<u8>, opcode: u8, data: &[u8]) {
    out.push(128 | opcode);
    match data.len() {
        0..=125 => out.push(128 | data.len() as u8),
        126..=65535 => {
            out.push(254);
            out.extend_from_slice(&(data.len() as u16).to_be_bytes());
        }
        n => {
            out.push(255);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    let key = Uuid::new_v4();
    let mask = &key.as_bytes()[..4];
    out.extend_from_slice(mask);
    out.extend(data.iter().enumerate().map(|(i, b)| *b ^ mask[i % 4]));
}

impl<S, R> RelaynaPingoraProxy<S, R>
where
    S: VirtualKeyLookup
        + PolicyLookup
        + UsageRecorder
        + GuardrailStore
        + ProviderIntelligenceStore
        + OpenAiRouteSettingsLookup
        + Send
        + Sync
        + 'static,
    R: RateLimitStore + BudgetStore + Send + Sync + 'static,
{
    pub(super) async fn managed_request(
        &self,
        ctx: &mut PingoraContext,
        body: &mut Option<Bytes>,
    ) -> GatewayResult<()> {
        let socket = ctx.managed.as_mut().ok_or_else(invalid)?;
        let mut out = Vec::new();
        for (opcode, data) in std::mem::take(&mut socket.downstream.ready) {
            if opcode != 1 {
                encode(&mut out, opcode, &data);
                continue;
            }
            socket.settled().await?;
            if socket.turn.is_some() {
                return Err(invalid());
            }
            let mut event: Value = serde_json::from_slice(&data).map_err(|_| invalid())?;
            let obj = event.as_object_mut().ok_or_else(invalid)?;
            if obj.get("type").and_then(Value::as_str) != Some("response.create")
                || obj
                    .get("model")
                    .and_then(Value::as_str)
                    .is_none_or(|m| m.trim().is_empty() || m.len() > 256)
                || [
                    "guardrails",
                    "conversation",
                    "agent_reference",
                    "agent",
                    "background",
                    "response",
                ]
                .iter()
                .any(|k| obj.contains_key(*k))
                || obj.get("store").is_some_and(|v| v != false)
                || obj.get("stream").is_some_and(|v| v != true)
            {
                return Err(invalid());
            }
            let previous = obj.remove("previous_response_id");
            if let Some(id) = &previous {
                if id.as_str().is_none() || id.as_str() != socket.previous.as_deref() {
                    return Err(GatewayError::PolicyDenied);
                }
            }
            obj.insert("store".into(), false.into());
            obj.remove("stream");
            let key = ctx.key.as_ref().ok_or(GatewayError::MissingAuthorization)?;
            let route = ctx.route_match.as_ref().ok_or_else(invalid)?;
            let limit = ctx
                .access
                .websocket
                .as_ref()
                .ok_or_else(invalid)?
                .max_frame_bytes
                .min(route.max_body_bytes);
            let mut outgoing = if let Some((binding, _)) = &ctx.foundry {
                serde_json::from_slice::<Value>(
                    &binding.deployment_body(event.to_string().as_bytes())?,
                )
                .map_err(|_| invalid())?
            } else {
                event.clone()
            };
            if let Some(id) = previous {
                outgoing["previous_response_id"] = id.clone();
                event["previous_response_id"] = id;
            }
            let bytes = serde_json::to_vec(&outgoing).map_err(|_| invalid())?;
            if bytes.len() > limit || data.len() > limit {
                return Err(GatewayError::RequestBodyTooLarge);
            }
            let analyzed = CompleteRequestBody::new(Bytes::from(event.to_string()));
            let mut features = analyzed.features();
            features.stream = true;
            features.service_name = route.service_name.clone();
            let model = features.model.clone().ok_or_else(invalid)?;
            let now = Timestamp::now();
            let id = Uuid::new_v4().to_string();
            socket.turn = Some(Turn {
                id: id.clone(),
                model,
                started: Instant::now(),
                admitted: now,
                reserved: false,
                response_bytes: 0,
            });
            let stored = self
                .store
                .find_by_prefix(&key.key_prefix)
                .await?
                .ok_or(GatewayError::PolicyDenied)?;
            if stored.id != key.key_id
                || stored.project_id != key.project_id
                || stored.revoked_at.is_some()
                || stored.disabled
                || stored.expires_at.is_some_and(|d| d <= now)
            {
                return Err(GatewayError::PolicyDenied);
            }
            self.ensure_litellm_canonical_route_enabled(route.route)
                .await?;
            let effective = self
                .effective_complete_policy(key, route, &analyzed)
                .await?;
            let policy = &effective.policy;
            if ctx.provider_managed_service {
                require_service_grant(policy, route)?;
            }
            check_complete_request_policy(policy, route, &analyzed, &features)?;
            websocket::check_socket_guardrails(
                &self.store.list_guardrail_definitions().await?,
                &effective.guardrail_policy,
            )?;
            if let Some(seconds) = policy.max_stream_duration_seconds {
                ctx.socket_expires_at = ctx
                    .socket_expires_at
                    .min(now.unix_timestamp() + i64::from(seconds));
            }
            if Timestamp::now().unix_timestamp() >= ctx.socket_expires_at {
                return Err(GatewayError::PolicyDenied);
            }
            if let RateLimitDecision::Exceeded {
                retry_after_seconds,
                ..
            } = self
                .control_state
                .check_request_rate_limit(key.key_id, policy.rpm_limit, now)
                .await?
            {
                return Err(GatewayError::RateLimitExceeded {
                    retry_after_seconds,
                });
            }
            let tokens = policy.tpm_limit.map_or(0, |_| analyzed.estimated_tokens());
            if let RateLimitDecision::Exceeded {
                retry_after_seconds,
                ..
            } = self
                .control_state
                .check_token_rate_limit(key.key_id, policy.tpm_limit, tokens, now)
                .await?
            {
                return Err(GatewayError::TokenRateLimitExceeded {
                    retry_after_seconds,
                });
            }
            if matches!(
                self.admit_request_budget(
                    key.key_id,
                    &id,
                    route.estimated_cost_usd.unwrap_or_default(),
                    policy,
                    now
                )
                .await?,
                BudgetDecision::Exceeded(_)
            ) {
                return Err(GatewayError::BudgetExceeded);
            }
            socket.turn.as_mut().ok_or_else(invalid)?.reserved = true;
            ctx.policy = Some(effective.policy);
            socket.previous = None;
            encode(&mut out, 1, &bytes);
        }
        *body = (!out.is_empty()).then(|| Bytes::from(out));
        Ok(())
    }

    pub(super) fn managed_response(&self, ctx: &mut PingoraContext) -> GatewayResult<()> {
        let ready = std::mem::take(&mut ctx.managed.as_mut().ok_or_else(invalid)?.upstream.ready);
        for (opcode, data) in ready {
            if opcode != 1 {
                continue;
            }
            if let Some(turn) = ctx.managed.as_mut().and_then(|m| m.turn.as_mut()) {
                turn.response_bytes = turn.response_bytes.saturating_add(data.len());
                if ctx
                    .route_match
                    .as_ref()
                    .is_none_or(|route| turn.response_bytes > route.max_response_body_bytes)
                {
                    return Err(GatewayError::ResponseBodyTooLarge);
                }
                evaluate_policy_limits(
                    ctx.policy.as_ref().ok_or_else(invalid)?,
                    Timestamp::now(),
                    None,
                    i64::try_from(turn.response_bytes).ok(),
                    None,
                    None,
                    None,
                )?;
            }
            let event: Value = serde_json::from_slice(&data).map_err(|_| invalid())?;
            let status = match event["type"].as_str().ok_or_else(invalid)? {
                "response.completed" => 200,
                "response.incomplete" => 206,
                "response.failed" | "error" => 502,
                "response.cancelled" => 499,
                _ => continue,
            };
            self.finish_turn(ctx, status, &event["response"]);
        }
        Ok(())
    }

    fn finish_turn(&self, ctx: &mut PingoraContext, status: u16, response: &Value) {
        let Some(socket) = ctx.managed.as_mut() else {
            return;
        };
        let Some(turn) = socket.turn.take() else {
            return;
        };
        let (Some(key), Some(route)) = (&ctx.key, &ctx.route_match) else {
            return;
        };
        if status < 400 {
            socket.previous = response["id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 512)
                .map(str::to_owned);
        }
        let raw = response.to_string();
        let (input, output, total) = extract_usage_tokens(raw.as_bytes());
        let upstream_cost = extract_estimated_cost_usd(raw.as_bytes());
        let cost = upstream_cost.or(if status < 400 {
            route.estimated_cost_usd
        } else {
            None
        });
        let source = cost.map(|_| {
            if upstream_cost.is_some() {
                "upstream_passthrough"
            } else {
                "route_default"
            }
            .to_owned()
        });
        let event = UsageEvent::new(
            &turn.id,
            key,
            route.route,
            Some(turn.model),
            status,
            turn.started.elapsed().as_millis() as i64,
            turn.admitted,
        )
        .with_customer_id(ctx.customer_id.clone())
        .with_provider(route.provider)
        .with_usage_tokens(input, output, total)
        .with_estimated_cost_usd(cost)
        .with_cost_metadata(source, None, None)
        .with_service_name(route.service_name.clone())
        .with_trace_id(ctx.trace_id.clone())
        .with_endpoint_context(
            ctx.http_method.clone(),
            ctx.endpoint_path.clone(),
            ctx.endpoint_template.clone(),
        )
        .with_diagnostics(ctx.traffic.diagnostics.clone());
        ctx.traffic.usage = Some(TrafficUsage::from(&event));
        if let Some(count) = total {
            gateway_telemetry::record_tokens(count);
        }
        if let Some(amount) = cost {
            gateway_telemetry::record_estimated_cost_usd(amount);
        }
        let state = self.control_state.clone();
        let store = self.store.clone();
        socket.pending = Some(tokio::spawn(async move {
            let budget = if !turn.reserved {
                Ok(())
            } else if let Some(amount) = cost {
                state
                    .reconcile_budget_reservation(event.key_id, &turn.id, amount, Timestamp::now())
                    .await
                    .map(|_| ())
            } else {
                state
                    .release_budget_reservation(event.key_id, &turn.id)
                    .await
                    .map(|_| ())
            };
            store.insert_usage_event(&event).await?;
            budget
        }));
    }

    pub(super) fn rejected_turn(&self, ctx: &mut PingoraContext, error: &GatewayError) {
        if ctx
            .managed
            .as_ref()
            .and_then(|s| s.turn.as_ref())
            .is_some_and(|t| !t.reserved)
        {
            self.finish_turn(ctx, error.status_code().as_u16(), &Value::Null);
        }
    }

    pub(super) async fn close_managed(&self, ctx: &mut PingoraContext) {
        self.finish_turn(
            ctx,
            ctx.guardrail_error
                .as_ref()
                .map_or(499, |e| e.status_code().as_u16()),
            &Value::Null,
        );
        if let Some(socket) = &mut ctx.managed {
            if socket.settled().await.is_err() {
                ctx.traffic.recording_failed("usage_events");
            }
        }
    }
}

impl std::fmt::Debug for Managed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Managed")
            .field("in_flight", &self.turn.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reassembles_text_across_reads_and_interleaved_controls() {
        let mut bytes = Vec::new();
        encode(&mut bytes, 1, b"fir");
        bytes[0] &= 0x7f;
        encode(&mut bytes, 9, b"ping");
        encode(&mut bytes, 0, b"st");
        encode(&mut bytes, 1, &[b'a'; 256]);
        let mut frames = FrameLimit::new(256, true);
        let mut sink = Messages::default();
        for b in bytes {
            frames.decode(&[b], Some(&mut sink)).unwrap();
        }
        assert_eq!(
            sink.ready,
            vec![
                (9, b"ping".to_vec()),
                (1, b"first".to_vec()),
                (1, vec![b'a'; 256])
            ]
        );
        let mut binary = Vec::new();
        encode(&mut binary, 2, b"bad");
        assert!(frames.decode(&binary, Some(&mut sink)).is_err());
    }
}
