use crate::PingoraUpstreamConfig;
use base64::{engine::general_purpose::STANDARD, Engine};
use bytes::Bytes;
use gateway_core::{validate_service_name, GatewayError, GatewayResult};
use http::{Method, Uri};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

pub(crate) const MAX_STATUS_BYTES: usize = 1024 * 1024;
const MAX_ARTIFACT_BYTES: usize = 512 * 1024;

#[derive(Debug)]
pub(crate) struct GlobalTaskRoute {
    pub service: String,
    pub endpoint: String,
    pub query: Option<String>,
}

impl GlobalTaskRoute {
    pub fn resolve(method: &Method, uri: &Uri) -> GatewayResult<Option<Self>> {
        let path = uri.path();
        if path == "/v1/tasks" && method == Method::POST {
            let Some(service) = uri.query().and_then(|query| query.strip_prefix("service=")) else {
                return Err(GatewayError::InvalidTaskSubmission);
            };
            validate_service_name(service).map_err(|_| GatewayError::InvalidTaskSubmission)?;
            return Ok(Some(Self {
                service: service.to_owned(),
                endpoint: "/tasks".to_owned(),
                query: None,
            }));
        }

        let Some(tail) = path.strip_prefix("/v1/tasks/") else {
            return if path == "/v1/tasks" {
                Err(GatewayError::UnsupportedRoute)
            } else {
                Ok(None)
            };
        };
        let (id, suffix) = tail.split_once('/').unwrap_or((tail, ""));
        let service = qualified_service(id).ok_or(GatewayError::UnsupportedRoute)?;
        let endpoint = match (method, suffix) {
            (&Method::GET, "") if tail == id => format!("/status/{id}"),
            (&Method::GET, "history") => format!("/history/{id}"),
            (&Method::GET, "events") => format!("/events/{id}"),
            (&Method::GET, "usage" | "result" | "artifacts") | (&Method::POST, "cancel") => {
                format!("/tasks/{id}/{suffix}")
            }
            (&Method::GET, _) => {
                let artifact = suffix
                    .strip_prefix("artifacts/")
                    .filter(|name| valid_id(name) && name.len() <= 128)
                    .ok_or(GatewayError::UnsupportedRoute)?;
                format!("/tasks/{id}/artifacts/{artifact}")
            }
            _ => return Err(GatewayError::UnsupportedRoute),
        };
        Ok(Some(Self {
            service: service.to_owned(),
            endpoint,
            query: uri.query().map(str::to_owned),
        }))
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    id.len() <= 256
        && bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
}

fn qualified_service(id: &str) -> Option<&str> {
    let (service, local_id) = id.split_once('~')?;
    (valid_id(id) && valid_id(local_id) && validate_service_name(service).is_ok())
        .then_some(service)
}

pub(crate) fn submission_id(body: &[u8], service: &str) -> GatewayResult<String> {
    #[derive(Deserialize)]
    struct Submission {
        task_id: String,
    }
    let submission: Submission =
        serde_json::from_slice(body).map_err(|_| GatewayError::InvalidTaskSubmission)?;
    if qualified_service(&submission.task_id) == Some(service) {
        Ok(submission.task_id)
    } else {
        Err(GatewayError::InvalidTaskSubmission)
    }
}

#[derive(Debug)]
pub(crate) enum Output {
    Result,
    Artifacts,
    Download(String),
}

pub(crate) struct OutputResponse {
    pub body: Bytes,
    pub filename: Option<String>,
}

pub(crate) async fn fetch_output(
    client: &reqwest::Client,
    upstream: &PingoraUpstreamConfig,
    timeout: Duration,
    task_id: &str,
    output: &Output,
    request_id: &str,
) -> GatewayResult<OutputResponse> {
    let scheme = if upstream.tls { "https" } else { "http" };
    let url = format!(
        "{scheme}://{}/status/{task_id}",
        upstream.host_header_value()
    );
    let mut request = client
        .get(url)
        .timeout(timeout)
        .header(http::header::ACCEPT, "application/json")
        .header("x-relayna-request-id", request_id);
    if !upstream.service_key.is_empty() {
        request = request.bearer_auth(&upstream.service_key);
    }
    let mut response = request.send().await.map_err(upstream_error)?;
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
    let mut status = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(upstream_error)? {
        if status.len().saturating_add(chunk.len()) > MAX_STATUS_BYTES {
            return Err(GatewayError::ResponseBodyTooLarge);
        }
        status.extend_from_slice(&chunk);
    }
    project_output(&status, task_id, output)
}

fn upstream_error(error: reqwest::Error) -> GatewayError {
    if error.is_timeout() {
        GatewayError::UpstreamTimeout
    } else {
        GatewayError::UpstreamConnection
    }
}

fn project_output(bytes: &[u8], task_id: &str, output: &Output) -> GatewayResult<OutputResponse> {
    let mut status: Value =
        serde_json::from_slice(bytes).map_err(|_| GatewayError::UpstreamConnection)?;
    if status["task_id"] != task_id || status["event"]["task_id"] != task_id {
        return Err(GatewayError::UpstreamConnection);
    }
    let event = &mut status["event"];
    match event["status"].as_str() {
        Some("completed" | "failed" | "cancelled") => {}
        Some(_) => return Err(GatewayError::TaskResultPending),
        None => return Err(GatewayError::UpstreamConnection),
    }
    let result = event["result"].take();
    if matches!(output, Output::Result) {
        let Value::Object(mut result) = result else {
            return Err(GatewayError::MissingTaskOutput);
        };
        result.remove("_relayna_artifacts");
        return json_response(json!({"task_id": task_id, "result": result}));
    }

    let artifacts = result.get("_relayna_artifacts").and_then(Value::as_object);
    match output {
        Output::Artifacts => {
            let names = artifacts
                .into_iter()
                .flat_map(|artifacts| artifacts.iter())
                .filter(|(name, value)| name.len() <= 128 && valid_id(name) && value.is_string())
                .map(|(name, _)| name)
                .collect::<Vec<_>>();
            json_response(json!({"task_id": task_id, "artifacts": names}))
        }
        Output::Download(name) => {
            let encoded = artifacts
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
            Ok(OutputResponse {
                body: Bytes::from(bytes),
                filename: Some(name.to_owned()),
            })
        }
        Output::Result => unreachable!(),
    }
}

fn json_response(value: Value) -> GatewayResult<OutputResponse> {
    Ok(OutputResponse {
        body: Bytes::from(
            serde_json::to_vec(&value).map_err(|_| GatewayError::UpstreamConnection)?,
        ),
        filename: None,
    })
}
