use crate::PingoraUpstreamConfig;
use bytes::Bytes;
use gateway_core::{
    task_outputs::{read_revision_usage, read_status, valid_artifact_name, valid_task_id},
    validate_service_name, GatewayError, GatewayResult,
};
use http::{Method, Uri};
use serde::Deserialize;
use serde_json::{json, value::RawValue, Value};
use std::{borrow::Cow, num::NonZeroU64, time::Duration};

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
            (&Method::GET, "usage" | "revisions/usage" | "result" | "artifacts")
            | (&Method::POST, "cancel" | "interactions") => {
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

/// Guardrails may rewrite input, but must preserve the action and its target.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InteractionTarget {
    interaction_id: String,
    action: String,
    question_id: Option<String>,
    expected_revision: Option<u64>,
    restore_revision: Option<NonZeroU64>,
    bridge_decision: Option<bool>,
}

// Optional fields may be omitted, but an explicit null is not a string or revision.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

impl InteractionTarget {
    pub fn for_service(body: &[u8], access: &gateway_core::EndpointAccess) -> GatewayResult<Self> {
        let mut target = Self::parse(body, access.is_conversation_service())?;
        if access.relayna_bridge.is_some() {
            // EffectBridge 1.19 only accepts approve on the original question.
            // Preserve the decision through any content guardrail rewrite.
            if target.action != "approve" || target.expected_revision != Some(0) {
                return Err(GatewayError::InvalidTaskInteraction);
            }
            #[derive(Deserialize)]
            struct Decision {
                input: Approval,
            }
            let decision = serde_json::from_slice::<Decision>(body)
                .map_err(|_| GatewayError::InvalidTaskInteraction)?;
            target.bridge_decision = Some(decision.input.approved);
        }
        Ok(target)
    }

    pub fn parse(body: &[u8], conversation: bool) -> GatewayResult<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Interaction<'a> {
            interaction_id: String,
            action: String,
            #[serde(borrow)]
            input: &'a RawValue,
            #[serde(default, deserialize_with = "present")]
            question_id: Option<String>,
            #[serde(default, deserialize_with = "present")]
            expected_revision: Option<u64>,
        }

        // Serde also accepts positional arrays for structs. Require a JSON object.
        if !body.trim_ascii_start().starts_with(b"{") {
            return Err(GatewayError::InvalidTaskInteraction);
        }
        let request: Interaction<'_> =
            serde_json::from_slice(body).map_err(|_| GatewayError::InvalidTaskInteraction)?;
        let action = &request.action;
        if !valid_task_id(&request.interaction_id)
            || request
                .question_id
                .as_deref()
                .is_some_and(|id| !valid_task_id(id))
            || !action.starts_with(|c: char| c.is_ascii_lowercase())
            || !action.split('_').all(|word| {
                !word.is_empty()
                    && word
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
            || !valid_interaction_input(action, request.input.get(), request.question_id.is_some())
        {
            return Err(GatewayError::InvalidTaskInteraction);
        }
        let restore_revision = if conversation {
            request
                .expected_revision
                .ok_or(GatewayError::InvalidTaskInteraction)?;
            conversation_target(action, request.input.get())?
        } else {
            None
        };
        Ok(Self {
            bridge_decision: None,
            restore_revision,
            interaction_id: request.interaction_id,
            action: request.action,
            question_id: request.question_id,
            expected_revision: request.expected_revision,
        })
    }

    pub fn matches_receipt(&self, task_id: &str, body: &[u8]) -> bool {
        #[derive(Deserialize)]
        struct Receipt {
            task_id: String,
            interaction_id: String,
            status: String,
            #[serde(rename = "offset")]
            _offset: u64,
        }
        body.trim_ascii_start().starts_with(b"{")
            && serde_json::from_slice::<Receipt>(body).is_ok_and(|receipt| {
                receipt.task_id == task_id
                    && receipt.interaction_id == self.interaction_id
                    && receipt.status == "received"
            })
    }
}

// Retain the immutable restore target for the post-guardrail comparison.
// Message text may be redacted and must never enter the request context.
fn conversation_target(action: &str, input: &str) -> GatewayResult<Option<NonZeroU64>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Message<'a> {
        #[serde(borrow)]
        text: Cow<'a, str>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Restore {
        content_revision: NonZeroU64,
    }

    match action {
        "message" => {
            let message: Message<'_> =
                serde_json::from_str(input).map_err(|_| GatewayError::InvalidTaskInteraction)?;
            if message.text.trim().is_empty() {
                return Err(GatewayError::InvalidTaskInteraction);
            }
            Ok(None)
        }
        "restore" => serde_json::from_str::<Restore>(input)
            .map(|restore| Some(restore.content_revision))
            .map_err(|_| GatewayError::InvalidTaskInteraction),
        _ => Ok(None),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    approved: bool,
}

fn valid_interaction_input(action: &str, input: &str, has_question: bool) -> bool {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Answer {
        #[serde(rename = "answer")]
        _answer: String,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}

    // Custom action schemas and live question/revision checks belong to the SDK.
    input.starts_with('{')
        && match action {
            "answer" => has_question && serde_json::from_str::<Answer>(input).is_ok(),
            "approve" => has_question && serde_json::from_str::<Approval>(input).is_ok(),
            "pause" | "resume" => serde_json::from_str::<Empty>(input).is_ok(),
            "cancel" => false,
            _ => true,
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
    RevisionUsage,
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
    let credential = Some(upstream.service_key.as_str());
    let status = || read_status(&origin, credential, timeout, task_id, request_id);
    match output {
        Output::RevisionUsage => json_response(
            read_revision_usage(&origin, credential, timeout, task_id, request_id).await?,
        ),
        Output::Result => {
            json_response(json!({"task_id": task_id, "result": status().await?.into_result()?}))
        }
        Output::Artifacts => json_response(
            json!({"task_id": task_id, "artifacts": status().await?.artifact_names()?}),
        ),
        Output::Download(name) => Ok(OutputResponse {
            body: Bytes::from(status().await?.download(name)?),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_approvals_are_explicit_and_cannot_be_rewritten() {
        let access: gateway_core::EndpointAccess =
            serde_json::from_value(json!({"relayna_bridge":{}})).unwrap();
        let parse = |body: &Value| {
            InteractionTarget::for_service(&serde_json::to_vec(body).unwrap(), &access)
        };
        let mut body = json!({"interaction_id":"first","question_id":"q","action":"approve","input":{"approved":false}});
        assert!(parse(&body).is_err());
        body["expected_revision"] = json!(1);
        assert!(parse(&body).is_err());
        body["expected_revision"] = json!(0);
        let decline = parse(&body).unwrap();
        body["input"]["approved"] = json!(true);
        assert_ne!(decline, parse(&body).unwrap());
        body["action"] = json!("custom");
        assert!(parse(&body).is_err());
        assert!(InteractionTarget::for_service(
            &serde_json::to_vec(&body).unwrap(),
            &Default::default()
        )
        .is_ok());
    }

    #[test]
    fn interactions_require_a_qualified_global_route_and_post() {
        let uri = "/v1/tasks/translate~a.b-1/interactions".parse().unwrap();
        let route = GlobalTaskRoute::resolve(&Method::POST, &uri)
            .unwrap()
            .unwrap();
        assert_eq!(route.service, "translate");
        assert_eq!(route.endpoint, "/tasks/translate~a.b-1/interactions");
        assert!(GlobalTaskRoute::resolve(&Method::GET, &uri).is_err());
        for id in ["local", "translate~", "translate~a%2Fb", "translate~../a"] {
            let uri = format!("/v1/tasks/{id}/interactions").parse().unwrap();
            assert!(GlobalTaskRoute::resolve(&Method::POST, &uri).is_err());
        }
    }

    #[test]
    fn interaction_envelope_is_an_unambiguous_object() {
        let request = json!({"interaction_id":"i~2","action":"change_language",
            "input":{"language":"es","options":[true,1]},"expected_revision":0});
        let parse =
            |value: &Value| InteractionTarget::parse(&serde_json::to_vec(value).unwrap(), false);
        let target = parse(&request).unwrap();
        for (field, invalid) in [
            ("interaction_id", json!("a".repeat(257))),
            ("interaction_id", json!("../i")),
            ("question_id", json!("q/1")),
            ("question_id", Value::Null),
            ("expected_revision", json!(-1)),
            ("expected_revision", json!(1.5)),
            ("expected_revision", json!(true)),
            ("expected_revision", Value::Null),
            ("input", json!([])),
            ("input", Value::Null),
            ("service", json!("other")),
            ("task_id", json!("elsewhere")),
            ("action", json!("ChangeLanguage")),
            ("action", json!("change__language")),
            ("action", json!("change-english")),
            ("action", json!("2nd")),
            ("action", json!("")),
        ] {
            let mut bad = request.clone();
            bad[field] = invalid;
            assert_eq!(
                parse(&bad),
                Err(GatewayError::InvalidTaskInteraction),
                "{field}"
            );
        }
        for invalid in [
            r#"["i","pause",{}]"#,
            r#"{"interaction_id":"i","action":"pause","action":"resume","input":{}}"#,
            r#"{"interaction_id":"i","action":"pause"}"#,
            r#"{"interaction_id":"i","action":"pause","input":{}"#,
        ] {
            assert_eq!(
                InteractionTarget::parse(invalid.as_bytes(), false),
                Err(GatewayError::InvalidTaskInteraction)
            );
        }
        let mut rewritten = request.clone();
        rewritten["input"]["language"] = json!("th");
        assert_eq!(parse(&rewritten).unwrap(), target);
        for (field, value) in [
            ("interaction_id", json!("i2")),
            ("action", json!("revise")),
            ("question_id", json!("q1")),
            ("expected_revision", json!(1)),
        ] {
            let mut changed = request.clone();
            changed[field] = value;
            assert_ne!(parse(&changed).unwrap(), target);
        }
    }

    #[test]
    fn conversation_commands_bind_revisions_without_retaining_message_text() {
        let parse = |action: &str, input: Value| {
            let body =
                json!({"interaction_id":"i","action":action,"input":input,"expected_revision":0});
            InteractionTarget::parse(&serde_json::to_vec(&body).unwrap(), true)
        };
        let message = parse("message", json!({"text":"a\nb"})).unwrap();
        assert_eq!(message, parse("message", json!({"text":"c"})).unwrap());
        let restore = parse("restore", json!({"content_revision":1})).unwrap();
        assert_ne!(
            restore,
            parse("restore", json!({"content_revision":2})).unwrap()
        );
        for input in [
            json!({}),
            json!({"text":" \n\t"}),
            json!({"text":1}),
            json!({"text":"a","extra":true}),
        ] {
            assert_eq!(
                parse("message", input),
                Err(GatewayError::InvalidTaskInteraction)
            );
        }
        for revision in [
            json!(0),
            json!(-1),
            json!(1.5),
            json!("1"),
            json!(true),
            Value::Null,
        ] {
            assert_eq!(
                parse("restore", json!({"content_revision":revision})),
                Err(GatewayError::InvalidTaskInteraction)
            );
        }
        for body in [
            r#"{"interaction_id":"i","action":"restore","input":{"content_revision":1,"content_revision":2},"expected_revision":3}"#,
            r#"{"interaction_id":"i","action":"message","input":{"text":"a","text":"b"},"expected_revision":0}"#,
            r#"{"interaction_id":"i","action":"finish","input":{}}"#,
            r#"{"interaction_id":"i","action":"restore","input":{"content_revision":1}}"#,
            r#"{"interaction_id":"i","action":"message","input":{"text":"a"}}"#,
        ] {
            assert_eq!(
                InteractionTarget::parse(body.as_bytes(), true),
                Err(GatewayError::InvalidTaskInteraction)
            );
        }
    }

    #[test]
    fn legacy_task_services_own_their_custom_action_schemas() {
        for action in ["message", "restore"] {
            let body = json!({"interaction_id":"i","action":action,"input":{"custom":true}});
            assert!(InteractionTarget::parse(&serde_json::to_vec(&body).unwrap(), false).is_ok());
        }
    }

    #[test]
    fn built_in_actions_have_defined_inputs_and_cancellation_has_its_own_route() {
        for (action, input, question, valid) in [
            ("pause", json!({}), false, true),
            ("resume", json!({}), false, true),
            ("pause", json!({"extra":true}), false, false),
            ("cancel", json!({}), false, false),
            ("answer", json!({"answer":"A"}), true, true),
            ("answer", json!({"answer":"A"}), false, false),
            ("answer", json!({"answer":false}), true, false),
            ("approve", json!({"approved":false}), true, true),
            ("approve", json!({"approved":true}), false, false),
            ("approve", json!({"approved":"true"}), true, false),
            (
                "approve",
                json!({"approved":false,"approved_by":"user"}),
                true,
                false,
            ),
        ] {
            let mut body = json!({"interaction_id":"i","action":action,"input":input});
            if question {
                body["question_id"] = json!("q1");
            }
            assert_eq!(
                InteractionTarget::parse(&serde_json::to_vec(&body).unwrap(), false).is_ok(),
                valid,
                "{action}"
            );
        }
    }
}
