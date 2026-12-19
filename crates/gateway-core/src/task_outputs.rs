use crate::{GatewayError, GatewayResult};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{sync::OnceLock, time::Duration};

mod bridge;
pub use bridge::bridge_capabilities;
mod revision_usage;
pub use revision_usage::read_revision_usage;

pub const MAX_STATUS_BYTES: usize = 1024 * 1024;
const MAX_ARTIFACT_BYTES: usize = 512 * 1024;

#[derive(Deserialize)]
struct StatusEnvelope {
    task_id: String,
    event: TaskStatus,
}

#[derive(Deserialize)]
pub struct TaskStatus {
    task_id: String,
    status: String,
    timestamp: Option<String>,
    attempt_id: Option<String>,
    result: Option<Value>,
}

#[derive(Serialize)]
pub struct TaskDetail {
    pub task_id: String,
    pub status: String,
    pub timestamp: Option<String>,
    pub attempt_id: Option<String>,
    pub result: Option<Map<String, Value>>,
    pub artifacts: Vec<String>,
}

pub fn valid_task_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    id.len() <= 256
        && bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
}

pub fn valid_artifact_name(name: &str) -> bool {
    name.len() <= 128 && valid_task_id(name)
}

pub async fn read_status(
    upstream: &str,
    credential: Option<&str>,
    timeout: Duration,
    task_id: &str,
    request_id: &str,
) -> GatewayResult<TaskStatus> {
    let url = task_url(upstream, "status", task_id)?;
    let response = task_get(url, credential, timeout, request_id).await?;
    decode_status(&read_document(response).await?, task_id)
}

fn task_url(upstream: &str, resource: &str, task_id: &str) -> GatewayResult<url::Url> {
    if !valid_task_id(task_id) {
        return Err(GatewayError::UnsupportedRoute);
    }
    let mut url = url::Url::parse(upstream)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .ok_or(GatewayError::InvalidServiceUpstream)?;
    url.set_username("")
        .map_err(|_| GatewayError::InvalidServiceUpstream)?;
    url.set_password(None)
        .map_err(|_| GatewayError::InvalidServiceUpstream)?;
    url.set_query(None);
    url.set_fragment(None);
    url.set_path(&format!("/{resource}/{task_id}"));
    Ok(url)
}

async fn task_get(
    url: url::Url,
    credential: Option<&str>,
    timeout: Duration,
    request_id: &str,
) -> GatewayResult<reqwest::Response> {
    static CLIENT: OnceLock<Result<reqwest::Client, reqwest::Error>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
        })
        .as_ref()
        .map_err(|_| GatewayError::InvalidConfiguration)?;
    let mut request = client
        .get(url)
        .timeout(timeout)
        .header(http::header::ACCEPT, "application/json")
        .header("x-relayna-request-id", request_id);
    if let Some(credential) = credential.filter(|value| !value.is_empty()) {
        request = request.bearer_auth(credential);
    }
    request.send().await.map_err(upstream_error)
}

async fn read_document(mut response: reqwest::Response) -> GatewayResult<Vec<u8>> {
    match response.status() {
        http::StatusCode::OK => {}
        http::StatusCode::NOT_FOUND => return Err(GatewayError::MissingTaskOutput),
        _ => return Err(GatewayError::UpstreamConnection),
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_STATUS_BYTES as u64)
    {
        return Err(GatewayError::ResponseBodyTooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(upstream_error)? {
        if body.len().saturating_add(chunk.len()) > MAX_STATUS_BYTES {
            return Err(GatewayError::ResponseBodyTooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn upstream_error(error: reqwest::Error) -> GatewayError {
    if error.is_timeout() {
        GatewayError::UpstreamTimeout
    } else {
        GatewayError::UpstreamConnection
    }
}

fn decode_status(bytes: &[u8], task_id: &str) -> GatewayResult<TaskStatus> {
    let envelope: StatusEnvelope =
        serde_json::from_slice(bytes).map_err(|_| GatewayError::UpstreamConnection)?;
    if envelope.task_id != task_id || envelope.event.task_id != task_id {
        return Err(GatewayError::UpstreamConnection);
    }
    Ok(envelope.event)
}

impl TaskStatus {
    fn terminal(&self) -> bool {
        matches!(self.status.as_str(), "completed" | "failed" | "cancelled")
    }

    fn require_terminal(&self) -> GatewayResult<()> {
        if self.terminal() {
            Ok(())
        } else {
            Err(GatewayError::TaskResultPending)
        }
    }

    fn attachments(&self) -> Option<&Map<String, Value>> {
        self.result.as_ref()?.get("_relayna_artifacts")?.as_object()
    }

    fn names(&self) -> Vec<String> {
        self.attachments()
            .into_iter()
            .flatten()
            .filter(|(name, value)| valid_artifact_name(name) && value.is_string())
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn take_result(&mut self) -> Option<Map<String, Value>> {
        let Some(Value::Object(mut result)) = self.result.take() else {
            return None;
        };
        result.remove("_relayna_artifacts");
        Some(result)
    }

    pub fn into_detail(mut self) -> TaskDetail {
        let (result, artifacts) = if self.terminal() {
            let names = self.names();
            (self.take_result(), names)
        } else {
            (None, Vec::new())
        };
        TaskDetail {
            task_id: self.task_id,
            status: self.status,
            timestamp: self.timestamp,
            attempt_id: self.attempt_id,
            result,
            artifacts,
        }
    }

    pub fn into_result(mut self) -> GatewayResult<Map<String, Value>> {
        self.require_terminal()?;
        self.take_result().ok_or(GatewayError::MissingTaskOutput)
    }

    pub fn artifact_names(&self) -> GatewayResult<Vec<String>> {
        self.require_terminal()?;
        Ok(self.names())
    }

    pub fn download(&self, name: &str) -> GatewayResult<Vec<u8>> {
        self.require_terminal()?;
        if !valid_artifact_name(name) {
            return Err(GatewayError::UnsupportedRoute);
        }
        let encoded = self
            .attachments()
            .and_then(|artifacts| artifacts.get(name))
            .and_then(Value::as_str)
            .ok_or(GatewayError::MissingTaskOutput)?;
        if encoded.len() > MAX_ARTIFACT_BYTES.div_ceil(3) * 4 {
            return Err(GatewayError::ResponseBodyTooLarge);
        }
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| GatewayError::UpstreamConnection)?;
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(GatewayError::ResponseBodyTooLarge);
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_detail_exposes_status_result_and_names_without_inline_artifact_bytes() {
        let body = br#"{
            "task_id":"sample",
            "event":{
                "task_id":"sample",
                "status":"completed",
                "timestamp":"2026-11-28T12:34:56Z",
                "attempt_id":"attempt-1",
                "result":{"ok":true,"_relayna_artifacts":{"report.txt":"b2sK","../unsafe":"Zg=="}}
            }
        }"#;
        let status = decode_status(body, "sample").unwrap();
        assert_eq!(status.download("report.txt").unwrap(), b"ok\n");
        assert!(matches!(
            status.download("../unsafe"),
            Err(GatewayError::UnsupportedRoute)
        ));
        let detail = serde_json::to_value(status.into_detail()).unwrap();
        assert_eq!(
            detail,
            serde_json::json!({
                "task_id":"sample", "status":"completed",
                "timestamp":"2026-11-28T12:34:56Z", "attempt_id":"attempt-1",
                "result":{"ok":true}, "artifacts":["report.txt"]
            })
        );
        assert!(matches!(
            decode_status(body, "other-task"),
            Err(GatewayError::UpstreamConnection)
        ));
    }

    #[test]
    fn pending_task_has_status_without_published_outputs() {
        let body = br#"{"task_id":"sample","event":{"task_id":"sample","status":"processing"}}"#;
        let status = decode_status(body, "sample").unwrap();
        assert!(matches!(
            status.artifact_names(),
            Err(GatewayError::TaskResultPending)
        ));
        let detail = status.into_detail();
        assert_eq!(detail.status, "processing");
        assert!(detail.result.is_none());
        assert!(detail.artifacts.is_empty());
    }
}
