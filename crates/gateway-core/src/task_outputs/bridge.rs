//! Project portable capabilities without exposing arbitrary upstream metadata.
use super::{read_document, task_get, task_url, Duration, GatewayError, GatewayResult, Value};

pub async fn bridge_capabilities(
    origin: &str,
    credential: &str,
    timeout: Duration,
    request_id: &str,
) -> GatewayResult<Value> {
    let url = task_url(origin, "relayna", "capabilities")?;
    let response = task_get(url, Some(credential), timeout, request_id).await?;
    summarize(&read_document(response).await?)
}

fn summarize(bytes: &[u8]) -> GatewayResult<Value> {
    let invalid = GatewayError::UpstreamConnection;
    let doc: Value = serde_json::from_slice(bytes).map_err(|_| invalid.clone())?;
    let profile = &doc["service_profile"];
    let flag = |name: &str| {
        doc["feature_flags"]
            .as_array()
            .is_some_and(|flags| flags.iter().any(|f| f == name))
    };
    let backend = profile["backend"].as_str();
    let mode = profile["mode"].as_str();
    let interactive = mode == Some("interactive");
    if !flag("relayna.service.v1")
        || profile["version"] != "1.0"
        || !matches!(backend, Some("rabbitmq_redis" | "spooltail"))
        || profile["backend"] != doc["topology_kind"]
        || !matches!(mode, Some("standard" | "interactive"))
        || flag("relayna.interactions.v1") != interactive
        || (interactive && doc["interaction"]["version"] != "1.0")
        || (!interactive && !doc["interaction"].is_null())
        || flag("relayna.conversation.v1")
        || !doc["conversation"].is_null()
    {
        return Err(invalid);
    }
    let cancellation = profile["cancellation"] == true && flag("relayna.cancel.v1");
    Ok(serde_json::json!({
        "backend":backend,"mode":mode,"cancellation":cancellation,
        "history":flag("relayna.task_history.v1"),
        "mcp_eligible":!interactive && cancellation && profile["output"]=="text" && profile["side_effects"]=="read_only"
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bridge_preview_rejects_conflicts_and_never_copies_descriptions() {
        let mut doc = json!({"feature_flags":["relayna.service.v1","relayna.cancel.v1"],
            "topology_kind":"spooltail","service_profile":{"version":"1.0","mode":"standard",
            "backend":"spooltail","cancellation":true,"output":"text","side_effects":"read_only","description":"private"}});
        let parse = |doc: &Value| summarize(&serde_json::to_vec(doc).unwrap());
        assert_eq!(
            parse(&doc).unwrap(),
            json!({"backend":"spooltail","mode":"standard","cancellation":true,"history":false,"mcp_eligible":true})
        );
        doc["service_profile"]["side_effects"] = json!("external");
        assert_eq!(parse(&doc).unwrap()["mcp_eligible"], false);
        doc["service_profile"]["mode"] = json!("interactive");
        assert!(parse(&doc).is_err());
        doc["feature_flags"]
            .as_array_mut()
            .unwrap()
            .push(json!("relayna.interactions.v1"));
        assert!(parse(&doc).is_err());
        doc["interaction"] = json!({"version":"1.0"});
        assert!(parse(&doc).is_ok());
        doc["topology_kind"] = json!("rabbitmq_redis");
        assert!(parse(&doc).is_err());
        assert!(summarize(b"{}").is_err());
    }
}
