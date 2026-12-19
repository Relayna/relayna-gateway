//! Per-response evidence. History pages can overlap and must never be summed for billing.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BridgeTransport {
    Http,
    Sse,
    Websocket,
    McpTasks,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOutcome {
    Waiting,
    Applied,
    Rejected,
    Denied,
}

/// Only bounded counters and closed vocabularies may enter persisted diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BridgeDiagnostics {
    pub transport: BridgeTransport,
    pub upstream_headers_ms: Option<i64>,
    pub gateway_retries: Option<u32>,
    pub worker_retry_attempt: Option<u64>,
    pub poll_events: Option<u32>,
    pub stream_sequence: Option<u64>,
    pub approval: Option<ApprovalOutcome>,
}

impl BridgeDiagnostics {
    pub fn new(transport: BridgeTransport, attempts: u32, headers_ms: Option<i64>) -> Self {
        Self {
            transport,
            upstream_headers_ms: headers_ms,
            gateway_retries: attempts.checked_sub(1),
            worker_retry_attempt: None,
            poll_events: None,
            stream_sequence: None,
            approval: None,
        }
    }

    /// Observe one complete bounded SDK document. Never inspect subscriber frames.
    pub fn observe(&mut self, task: &str, history: bool, body: &[u8]) {
        let Ok(document) = serde_json::from_slice::<Value>(body) else {
            return;
        };
        let events = if history {
            if document["task_id"].as_str() != Some(task) {
                return;
            }
            let Some(events) = document["events"].as_array() else {
                return;
            };
            events.as_slice()
        } else {
            std::slice::from_ref(&document["event"])
        };
        if events
            .iter()
            .any(|event| event["task_id"].as_str() != Some(task))
        {
            return;
        }
        for event in events {
            let meta = &event["meta"];
            let bridge = &meta["bridge"];
            match bridge["phase"].as_str() {
                Some("polling") => *self.poll_events.get_or_insert(0) += 1,
                Some("streaming") => {
                    self.stream_sequence = self.stream_sequence.max(bridge["sequence"].as_u64())
                }
                _ => {}
            }
            let interaction = &meta["interaction"];
            if event["status"] == "waiting_for_approval" {
                self.approval = Some(ApprovalOutcome::Waiting);
            } else if event["status"] == "feedback" && interaction["action"] == "approve" {
                self.approval = match interaction["disposition"].as_str() {
                    Some("applied") => Some(ApprovalOutcome::Applied),
                    Some("rejected") => Some(ApprovalOutcome::Rejected),
                    _ => None,
                };
            } else if event["status"] == "failed" {
                self.worker_retry_attempt = meta["spooltail_retry"]["attempt"].as_u64();
                if bridge["code"] == "approval_denied" {
                    self.approval = Some(ApprovalOutcome::Denied);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bridge_evidence_is_bounded_and_redacted() {
        let mut row = BridgeDiagnostics::new(BridgeTransport::Http, 0, None);
        let empty = row.clone();
        for invalid in [
            b"{".as_slice(),
            br#"{"task_id":"other","events":[]}"#,
            br#"{"task_id":"t"}"#,
            br#"{"task_id":"t","events":[{"task_id":"other"}]}"#,
        ] {
            row.observe("t", true, invalid);
            assert_eq!(row, empty);
        }
        let history = json!({"task_id":"t","events":[
            {"task_id":"t","meta":{"bridge":{"phase":"polling","progress":"private"}}},
            {"task_id":"t","meta":{"bridge":{"phase":"polling"}}},
            {"task_id":"t","meta":{"bridge":{"phase":"streaming","sequence":8,"delta":"private"}}},
            {"task_id":"t","status":"waiting_for_approval","meta":{"interaction":{"question":{"id":"private"}}}},
            {"task_id":"t","status":"feedback","meta":{"interaction":{"action":"approve","disposition":"applied"}}}
        ]});
        row.observe("t", true, &serde_json::to_vec(&history).unwrap());
        assert_eq!(row.poll_events, Some(2));
        assert_eq!(row.stream_sequence, Some(8));
        assert_eq!(row.approval, Some(ApprovalOutcome::Applied));
        assert!(!serde_json::to_string(&row).unwrap().contains("private"));
        assert_eq!(row.worker_retry_attempt, None);
        assert_eq!(row.gateway_retries, None);
        for (disposition, expected) in [
            ("rejected", Some(ApprovalOutcome::Rejected)),
            ("private", None),
        ] {
            let status = json!({"event":{"task_id":"t","status":"feedback","meta":{"interaction":{"action":"approve","disposition":disposition}}}});
            row.observe("t", false, &serde_json::to_vec(&status).unwrap());
            assert_eq!(row.approval, expected);
        }
        row.observe("t",false,br#"{"event":{"task_id":"t","status":"failed","meta":{"spooltail_retry":{"attempt":0},"bridge":{"code":"approval_denied"}}}}"#);
        assert_eq!(row.approval, Some(ApprovalOutcome::Denied));
        assert_eq!(row.worker_retry_attempt, Some(0));
    }
}
