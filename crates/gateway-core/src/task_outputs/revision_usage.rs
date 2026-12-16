use super::{read_document, task_get, task_url};
use crate::{GatewayError, GatewayResult};
use serde::Deserialize;
use serde_json::{json, value::RawValue, Value};
use std::{collections::BTreeMap, time::Duration};

const MAX_PAGES: usize = 16;
const MAX_SNAPSHOTS: usize = 1024;

#[derive(Deserialize)]
struct Page<'a> {
    task_id: String,
    count: usize,
    #[serde(borrow)]
    events: Vec<&'a RawValue>,
}

#[derive(Default)]
struct History {
    // A published snapshot without measurements still counts for gap detection.
    snapshots: BTreeMap<u64, Option<Value>>,
    cursors: Vec<String>,
}

enum Next {
    More,
    End,
    Truncated,
}

impl History {
    fn consume(
        &mut self,
        bytes: &[u8],
        task_id: &str,
        credential: Option<&str>,
    ) -> GatewayResult<Next> {
        let page: Page<'_> =
            serde_json::from_slice(bytes).map_err(|_| GatewayError::UpstreamConnection)?;
        if !bytes.trim_ascii_start().starts_with(b"{")
            || page.task_id != task_id
            || page.count != page.events.len()
        {
            return Err(GatewayError::UpstreamConnection);
        }
        if page.events.is_empty() {
            return Ok(Next::End);
        }

        let mut cursor = None;
        for raw in page.events {
            let event: Value =
                serde_json::from_str(raw.get()).map_err(|_| GatewayError::UpstreamConnection)?;
            if event["task_id"] != task_id {
                return Err(GatewayError::UpstreamConnection);
            }
            cursor = event["event_id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 1024)
                .map(str::to_owned);
            let Some(revision) = snapshot_revision(&event) else {
                continue;
            };
            if self.snapshots.len() == MAX_SNAPSHOTS && !self.snapshots.contains_key(&revision) {
                return Ok(Next::Truncated);
            }
            // Immutable reannouncements are never summed. Keep the first valid report.
            let row = self.snapshots.entry(revision).or_default();
            if row.is_none() {
                *row = project_usage(revision, &event["meta"]["revision_usage"], credential);
            }
        }
        let Some(cursor) = cursor else {
            return Ok(Next::Truncated);
        };
        if self.cursors.contains(&cursor) {
            return Ok(Next::Truncated);
        }
        self.cursors.push(cursor);
        Ok(Next::More)
    }

    fn finish(self, task_id: &str, truncated: bool) -> Value {
        let gap = self
            .snapshots
            .last_key_value()
            .is_some_and(|(&revision, _)| revision != self.snapshots.len() as u64);
        let revisions: Vec<_> = self.snapshots.into_values().flatten().collect();
        json!({"task_id":task_id, "history_truncated":truncated || gap, "revisions":revisions})
    }
}

fn snapshot_revision(event: &Value) -> Option<u64> {
    let conversation = &event["meta"]["conversation"];
    let revision = conversation["content_revision"].as_u64()?;
    if revision == 0
        || !matches!(
            event["status"].as_str()?,
            "running" | "revising" | "completed"
        )
        || !event["result"]["text"].is_string()
        || conversation
            .get("partial")
            .is_some_and(|partial| partial != false)
        || conversation
            .get("parent_content_revision")
            .is_some_and(|parent| !matches!(parent.as_u64(), Some(n) if n > 0 && n < revision))
    {
        return None;
    }
    Some(revision)
}

fn project_usage(revision: u64, usage: &Value, credential: Option<&str>) -> Option<Value> {
    let latency = usage["latency_ms"].as_u64()?;
    let mut row = json!({"content_revision":revision,"latency_ms":latency});
    for field in ["input_tokens", "output_tokens", "reused_segments"] {
        if let Some(n) = usage[field].as_u64() {
            row[field] = n.into();
        }
    }
    let cost = &usage["estimated_cost_usd"];
    if cost.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0) {
        row["estimated_cost_usd"] = cost.clone();
    }
    if let Some(model) = usage["model"]
        .as_str()
        .filter(|model| safe_model(model, credential))
    {
        row["model"] = model.into();
    }
    Some(row)
}

fn safe_model(model: &str, credential: Option<&str>) -> bool {
    if model.len() > 128
        || !model.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
        || gateway_telemetry::is_sensitive_field(model)
        || credential.is_some_and(|key| !key.is_empty() && model.contains(key))
    {
        return false;
    }
    let lower = model.to_ascii_lowercase();
    ![
        "://",
        "sk-",
        "rk_live_",
        "op_live_",
        "bearer",
        "eyj",
        "ghp_",
        "github_pat_",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// Read retained SDK events with a single deadline and no caller-controlled cursor.
pub async fn read_revision_usage(
    upstream: &str,
    credential: Option<&str>,
    timeout: Duration,
    task_id: &str,
    request_id: &str,
) -> GatewayResult<Value> {
    let url = task_url(upstream, "history", task_id)?;
    tokio::time::timeout(timeout, async {
        let mut history = History::default();
        for _ in 0..MAX_PAGES {
            let mut page = url.clone();
            if let Some(cursor) = history.cursors.last() {
                page.query_pairs_mut().append_pair("after", cursor);
            }
            let response = task_get(page, credential, timeout, request_id).await?;
            if response.status() == http::StatusCode::GONE {
                break;
            }
            let bytes = read_document(response).await?;
            match history.consume(&bytes, task_id, credential)? {
                Next::End => return Ok(history.finish(task_id, false)),
                Next::Truncated => break,
                Next::More => {}
            }
        }
        Ok(history.finish(task_id, true))
    })
    .await
    .map_err(|_| GatewayError::UpstreamTimeout)?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(revision: u64) -> Value {
        json!({"task_id":"t","event_id":format!("e{revision}"),"status":"revising",
            "result":{"text":"A"},"meta":{"conversation":{"content_revision":revision},
            "revision_usage":{"latency_ms":0}}})
    }

    fn page(events: &[Value]) -> Vec<u8> {
        serde_json::to_vec(&json!({"task_id":"t","count":events.len(),"events":events})).unwrap()
    }

    #[test]
    fn require_complete_public_snapshots_and_an_integer_latency() {
        for (path, value) in [
            ("/meta/conversation/partial", json!(true)),
            ("/meta/conversation/partial", json!("false")),
            ("/meta/conversation/content_revision", json!(0)),
            ("/meta/conversation/parent_content_revision", json!(1)),
            ("/result", Value::Null),
            ("/status", json!("waiting_for_approval")),
            ("/status", json!("cancelled")),
            ("/status", json!("failed")),
            ("/meta/revision_usage", Value::Null),
            ("/meta/revision_usage/latency_ms", json!(-1)),
            ("/meta/revision_usage/latency_ms", json!(1.5)),
        ] {
            let mut event = snapshot(1);
            let (parent, key) = path.rsplit_once('/').unwrap();
            event.pointer_mut(parent).unwrap()[key] = value;
            let mut history = History::default();
            history.consume(&page(&[event]), "t", None).unwrap();
            assert_eq!(history.finish("t", false)["revisions"], json!([]), "{path}");
        }
    }

    #[test]
    fn report_only_known_measurements_and_safe_model_ids() {
        for model in [
            "bad model",
            "secret",
            "private",
            "https://example.org",
            "vendor/sk-test",
            &"x".repeat(129),
        ] {
            let usage = json!({"latency_ms":1, "model":model,"input_tokens":true,"output_tokens":-1,
                "estimated_cost_usd":-0.1,"reused_segments":"2","extra":true,"content_revision":5});
            assert_eq!(
                project_usage(2, &usage, Some("private")).unwrap(),
                json!({"content_revision":2,"latency_ms":1})
            );
        }
    }

    #[test]
    fn missing_reports_are_distinct_from_missing_snapshots() {
        let mut first = snapshot(1);
        first["meta"]["revision_usage"] = Value::Null;
        let mut history = History::default();
        history
            .consume(&page(&[snapshot(2), first]), "t", None)
            .unwrap();
        let mut duplicate = snapshot(2);
        duplicate["meta"]["revision_usage"]["latency_ms"] = json!(8);
        history.consume(&page(&[duplicate]), "t", None).unwrap();
        assert_eq!(
            history.finish("t", false),
            json!({"task_id":"t","history_truncated":false,
            "revisions":[{"content_revision":2,"latency_ms":0}]})
        );

        let mut history = History::default();
        let bytes = page(&[snapshot(2)]);
        assert!(matches!(history.consume(&bytes, "t", None), Ok(Next::More)));
        assert!(matches!(
            history.consume(&bytes, "t", None),
            Ok(Next::Truncated)
        ));
        assert_eq!(history.finish("t", false)["history_truncated"], true);
    }

    #[test]
    fn bound_snapshot_count_and_reject_mixed_task_pages() {
        let mut history = History::default();
        let events: Vec<_> = (1..=MAX_SNAPSHOTS as u64 + 1).map(snapshot).collect();
        assert!(matches!(
            history.consume(&page(&events), "t", None),
            Ok(Next::Truncated)
        ));
        assert_eq!(history.snapshots.len(), MAX_SNAPSHOTS);
        for bytes in [
            page(&[json!({"task_id":"other"})]),
            br#"{"task_id":"other","count":0,"events":[]}"#.to_vec(),
            br#"{"task_id":"t","count":1,"events":[]}"#.to_vec(),
            b"invalid".to_vec(),
        ] {
            assert!(matches!(
                History::default().consume(&bytes, "t", None),
                Err(GatewayError::UpstreamConnection)
            ));
        }
    }
}
