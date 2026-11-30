use crate::{AuthenticatedKey, Provider, Route, ServiceCostMode};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::GatewayResult;

pub const CUSTOMER_ID_HEADER: &str = "x-customer-id";

pub fn valid_customer_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 128
        && !value.starts_with(crate::auth::RELAYNA_KEY_PREFIX)
        && !value.starts_with(crate::operators::OPERATOR_TOKEN_PREFIX)
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageStatus {
    Success,
    Failure,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageEvent {
    pub diagnostics: crate::traffic::RequestDiagnostics,
    pub request_id: String,
    pub key_id: Uuid,
    pub project_id: Option<Uuid>,
    pub customer_id: Option<String>,
    pub route: Route,
    pub model: Option<String>,
    pub provider: Provider,
    pub status: UsageStatus,
    pub status_code: u16,
    pub latency_ms: i64,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub estimated_cost_usd: Option<f64>,
    pub cost_source: Option<String>,
    pub cost_mode: Option<ServiceCostMode>,
    pub pricing_rule_name: Option<String>,
    pub pricing_rule_fingerprint: Option<String>,
    pub service_name: Option<String>,
    pub service_version: Option<String>,
    pub http_method: Option<String>,
    pub endpoint_path: Option<String>,
    pub endpoint_template: Option<String>,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub trace_id: Option<String>,
    pub fallback_count: i32,
    pub created_at: DateTime<Utc>,
}

#[async_trait]
pub trait UsageRecorder: Send + Sync {
    async fn insert_usage_event(&self, event: &UsageEvent) -> GatewayResult<()>;

    async fn insert_scoped_usage_event(
        &self,
        event: &UsageEvent,
        _task_service: Option<&str>,
    ) -> GatewayResult<()> {
        self.insert_usage_event(event).await
    }

    async fn task_usage_for_service(
        &self,
        _service: &str,
        _task_id: &str,
    ) -> GatewayResult<TaskUsage> {
        Err(crate::GatewayError::StoreUnavailable)
    }

    async fn committed_budget_spend(
        &self,
        _key_id: Uuid,
        _now: DateTime<Utc>,
    ) -> GatewayResult<crate::BudgetState> {
        Err(crate::GatewayError::StoreUnavailable)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskUsage {
    pub service: String,
    pub task_id: String,
    pub request_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub estimated_cost_usd: Option<f64>,
    pub observations: Vec<TaskUsageObservation>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskUsageObservation {
    pub request_id: String,
    pub trace_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub route: String,
    pub provider: String,
    pub model: Option<String>,
    pub http_method: Option<String>,
    pub endpoint_path: Option<String>,
    pub status_code: i32,
    pub run_id: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub estimated_cost_usd: Option<f64>,
}

impl UsageEvent {
    pub fn with_diagnostics(mut self, diagnostics: crate::traffic::RequestDiagnostics) -> Self {
        if diagnostics.failure_code.is_some() {
            self.status = UsageStatus::Failure;
        }
        self.diagnostics = diagnostics;
        self
    }

    pub fn new(
        request_id: impl Into<String>,
        key: &AuthenticatedKey,
        route: Route,
        model: Option<String>,
        status_code: u16,
        latency_ms: i64,
        created_at: DateTime<Utc>,
    ) -> Self {
        let status = if status_code < 400 {
            UsageStatus::Success
        } else {
            UsageStatus::Failure
        };

        Self {
            diagnostics: Default::default(),
            request_id: request_id.into(),
            key_id: key.key_id,
            project_id: key.project_id,
            customer_id: None,
            route,
            model,
            provider: Provider::LiteLlm,
            status,
            status_code,
            latency_ms,
            input_tokens: None,
            output_tokens: None,
            total_tokens: None,
            estimated_cost_usd: None,
            cost_source: None,
            cost_mode: None,
            pricing_rule_name: None,
            pricing_rule_fingerprint: None,
            service_name: None,
            service_version: None,
            http_method: None,
            endpoint_path: None,
            endpoint_template: None,
            task_id: None,
            run_id: None,
            trace_id: None,
            fallback_count: 0,
            created_at,
        }
    }

    pub fn with_estimated_cost_usd(mut self, estimated_cost_usd: Option<f64>) -> Self {
        self.estimated_cost_usd = estimated_cost_usd;
        self
    }

    pub fn with_customer_id(mut self, customer_id: Option<String>) -> Self {
        self.customer_id = customer_id;
        self
    }

    pub fn with_cost_metadata(
        mut self,
        cost_source: Option<String>,
        cost_mode: Option<ServiceCostMode>,
        pricing_rule_name: Option<String>,
    ) -> Self {
        self.cost_source = cost_source;
        self.cost_mode = cost_mode;
        self.pricing_rule_name = pricing_rule_name;
        self
    }

    pub fn with_pricing_rule_fingerprint(mut self, fingerprint: Option<String>) -> Self {
        self.pricing_rule_fingerprint = fingerprint;
        self
    }

    pub fn with_provider(mut self, provider: Provider) -> Self {
        self.provider = provider;
        self
    }

    pub fn with_usage_tokens(
        mut self,
        input_tokens: Option<i64>,
        output_tokens: Option<i64>,
        total_tokens: Option<i64>,
    ) -> Self {
        self.input_tokens = input_tokens;
        self.output_tokens = output_tokens;
        self.total_tokens = total_tokens.or_else(|| match (input_tokens, output_tokens) {
            (Some(input), Some(output)) => Some(input + output),
            _ => None,
        });
        self
    }

    pub fn with_service_name(mut self, service_name: Option<String>) -> Self {
        self.service_name = service_name;
        self
    }

    pub fn with_service_version(mut self, service_version: Option<String>) -> Self {
        self.service_version = service_version;
        self
    }

    pub fn with_endpoint_context(
        mut self,
        http_method: Option<String>,
        endpoint_path: Option<String>,
        endpoint_template: Option<String>,
    ) -> Self {
        self.http_method = http_method;
        self.endpoint_path = endpoint_path;
        self.endpoint_template = endpoint_template;
        self
    }

    pub fn with_task_context(mut self, task_id: Option<String>, run_id: Option<String>) -> Self {
        self.task_id = task_id;
        self.run_id = run_id;
        self
    }

    pub fn with_trace_id(mut self, trace_id: Option<String>) -> Self {
        self.trace_id = trace_id;
        self
    }

    pub fn with_fallback_count(mut self, fallback_count: i32) -> Self {
        self.fallback_count = fallback_count.max(0);
        self
    }
}

pub fn extract_model(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    value
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(ToOwned::to_owned)
}

pub fn extract_estimated_cost_usd(body: &[u8]) -> Option<f64> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let cost = [
        value.get("estimated_cost"),
        value.get("response_cost"),
        value.pointer("/usage/estimated_cost"),
        value.pointer("/usage/total_cost"),
        value.pointer("/usage/cost"),
        value.pointer("/_hidden_params/response_cost"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_f64)
    .find(|cost| cost.is_finite() && *cost > 0.0);
    cost
}

pub fn extract_usage_tokens(body: &[u8]) -> (Option<i64>, Option<i64>, Option<i64>) {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return (None, None, None);
    };
    let input = [
        value.pointer("/usage/prompt_tokens"),
        value.pointer("/usage/input_tokens"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_i64)
    .find(|tokens| *tokens >= 0);
    let output = [
        value.pointer("/usage/completion_tokens"),
        value.pointer("/usage/output_tokens"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_i64)
    .find(|tokens| *tokens >= 0);
    let total = value
        .pointer("/usage/total_tokens")
        .and_then(Value::as_i64)
        .filter(|tokens| *tokens >= 0)
        .or_else(|| match (input, output) {
            (Some(input), Some(output)) => Some(input + output),
            _ => None,
        });
    (input, output, total)
}

pub fn estimate_generation_tokens(body: &[u8]) -> i64 {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return estimate_text_tokens(body.len());
    };
    let input_tokens = estimate_value_tokens(&value);
    let reserved_output_tokens = value
        .get("max_completion_tokens")
        .or_else(|| value.get("max_tokens"))
        .or_else(|| value.get("max_output_tokens"))
        .and_then(Value::as_i64)
        .filter(|tokens| *tokens > 0)
        .unwrap_or(0);

    (input_tokens + reserved_output_tokens).max(1)
}

fn estimate_value_tokens(value: &Value) -> i64 {
    match value {
        Value::String(value) => estimate_text_tokens(value.len()),
        Value::Array(values) => values.iter().map(estimate_value_tokens).sum(),
        Value::Object(values) => values
            .iter()
            .filter(|(key, _)| {
                key.as_str() != "max_tokens"
                    && key.as_str() != "max_completion_tokens"
                    && key.as_str() != "max_output_tokens"
            })
            .map(|(_, value)| estimate_value_tokens(value))
            .sum(),
        Value::Number(_) | Value::Bool(_) => 1,
        Value::Null => 0,
    }
}

fn estimate_text_tokens(byte_len: usize) -> i64 {
    i64::try_from(byte_len.div_ceil(4))
        .unwrap_or(i64::MAX)
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_model_from_generation_request() {
        assert_eq!(
            extract_model(br#"{"model":"gpt-4o-mini","messages":[]}"#),
            Some("gpt-4o-mini".to_owned())
        );
    }

    #[test]
    fn ignores_missing_model() {
        assert_eq!(extract_model(br#"{"input":"ping"}"#), None);
    }

    #[test]
    fn extracts_estimated_cost_from_common_upstream_shapes() {
        assert_eq!(
            extract_estimated_cost_usd(br#"{"usage":{"total_cost":0.0125}}"#),
            Some(0.0125)
        );
        assert_eq!(
            extract_estimated_cost_usd(br#"{"_hidden_params":{"response_cost":0.5}}"#),
            Some(0.5)
        );
        assert_eq!(extract_estimated_cost_usd(br#"{"usage":{"cost":0}}"#), None);
    }

    #[test]
    fn extracts_usage_tokens_from_openai_and_responses_shapes() {
        assert_eq!(
            extract_usage_tokens(
                br#"{"usage":{"prompt_tokens":10,"completion_tokens":8,"total_tokens":18}}"#
            ),
            (Some(10), Some(8), Some(18))
        );
        assert_eq!(
            extract_usage_tokens(br#"{"usage":{"input_tokens":4,"output_tokens":6}}"#),
            (Some(4), Some(6), Some(10))
        );
    }

    #[test]
    fn estimates_generation_tokens_from_prompt_and_reserved_output() {
        assert_eq!(
            estimate_generation_tokens(
                br#"{"messages":[{"role":"user","content":"abcdefgh"}],"max_tokens":12}"#
            ),
            15
        );
        assert_eq!(
            estimate_generation_tokens(br#"{"input":"abcdefgh","max_output_tokens":12}"#),
            14
        );
        assert_eq!(
            estimate_generation_tokens(br#"{"input":"abcdefgh","max_output_tokens":0}"#),
            2
        );
        assert_eq!(estimate_generation_tokens(b"not json"), 2);
    }
}
