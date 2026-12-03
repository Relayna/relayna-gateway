use crate::PingoraUpstreamConfig;
use bytes::Bytes;
use gateway_core::{
    task_outputs::{read_status, valid_artifact_name, valid_task_id},
    validate_service_name, GatewayError, GatewayResult,
};
use http::{Method, Uri};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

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
                    .filter(|name| valid_artifact_name(name))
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

fn qualified_service(id: &str) -> Option<&str> {
    let (service, local_id) = id.split_once('~')?;
    (valid_task_id(id) && valid_task_id(local_id) && validate_service_name(service).is_ok())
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
    upstream: &PingoraUpstreamConfig,
    timeout: Duration,
    task_id: &str,
    output: &Output,
    request_id: &str,
) -> GatewayResult<OutputResponse> {
    let scheme = if upstream.tls { "https" } else { "http" };
    let origin = format!("{scheme}://{}", upstream.host_header_value());
    let status = read_status(
        &origin,
        Some(&upstream.service_key),
        timeout,
        task_id,
        request_id,
    )
    .await?;
    match output {
        Output::Result => {
            json_response(json!({"task_id": task_id, "result": status.into_result()?}))
        }
        Output::Artifacts => {
            json_response(json!({"task_id": task_id, "artifacts": status.artifact_names()?}))
        }
        Output::Download(name) => Ok(OutputResponse {
            body: Bytes::from(status.download(name)?),
            filename: Some(name.clone()),
        }),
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
