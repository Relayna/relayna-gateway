use super::*;
use gateway_time::Timestamp;
use serde_json::{json, Value};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

fn inspect(
    settings: Settings,
    llm: bool,
    request: &[u8],
    response: &[u8],
    format: Format,
    interrupted: bool,
) -> [Part; 2] {
    let (sink, policy, mut receiver) = channel();
    policy.send_replace(Some(CapturePolicy {
        revision: 1,
        policy: Arc::new(settings.compile().unwrap()),
        checked: Instant::now(),
    }));
    let mut c = sink
        .start("litellm", None, Some("reports"), llm, Format::Json)
        .unwrap();
    for chunk in request.chunks(5) {
        c.request(chunk, false)
    }
    c.request(&[], true);
    c.response_headers(format);
    for chunk in response.chunks(3) {
        c.response(chunk, false)
    }
    if !interrupted {
        c.response(&[], true);
    }
    assert!(!format!("{c:?}").contains("example"));
    assert!(sink.submit(Uuid::new_v4(), Timestamp::now(), interrupted, c));
    receiver.try_recv().unwrap().prepare().parts
}

#[test]
fn capture_default_and_more_restrictive_overrides() {
    let mut s = Settings::default();
    let base = s.effective("litellm", None, None);
    assert!(base.request && base.response && !base.retain_originals && !base.allow_reveal);
    assert!(!s.needs_encryption());
    s.providers.insert(
        "litellm".into(),
        Override {
            response: Some(false),
            retention_days: Some(3),
            ..Default::default()
        },
    );
    s.services.insert(
        "reports".into(),
        Override {
            response: Some(true),
            request: Some(false),
            retention_days: Some(5),
            retain_originals: Some(true),
            allow_reveal: Some(true),
            ..Default::default()
        },
    );
    assert!(s.needs_encryption());
    let id = Uuid::new_v4();
    s.connections.insert(
        id,
        Override {
            allow_reveal: Some(false),
            original_hours: Some(2),
            ..Default::default()
        },
    );
    let p = s.effective("litellm", Some(id), Some("reports"));
    assert!(!p.request && !p.response && p.retain_originals && !p.allow_reveal);
    assert_eq!((p.retention_days, p.original_hours), (3, 2));
    assert!(s.effective("litellm", None, Some("reports")).allow_reveal);
    s.enabled = false;
    assert!(!s.effective("anthropic", None, Some("reports")).response);
    let [a, b] = inspect(s, false, b"{}", b"{}", Format::Json, false);
    assert_eq!(a.state, "disabled");
    assert_eq!(b.state, "disabled");
}

#[test]
fn invalid_policy_never_weakens_defaults() {
    let valid = serde_json::to_value(Settings::default()).unwrap();
    for (field, value) in [
        ("enabled", json!("true")),
        ("unknown", json!(true)),
        ("max_bytes", json!(65537)),
        ("original_hours", json!(25)),
        ("retention_days", json!(0)),
        ("services", json!({"bad/route":{}})),
        ("providers", json!({"typo":{}})),
        ("connections", json!({Uuid::nil().to_string():{}})),
        ("services", json!({"reports":{"retention_days":31}})),
        ("services", json!({"reports":{"original_hours":0}})),
        ("service_allowlists", json!({"reports":["patients..id"]})),
        (
            "rules",
            json!([{"kind":"field","action":"redact","path":"*"}]),
        ),
        ("rules", json!([{"kind":"text","pattern":"("}])),
        ("rules", json!([{"kind":"text","pattern":"a*"}])),
        ("rules", json!([{"kind":"text","pattern":"a".repeat(193)}])),
    ] {
        let mut copy = valid.clone();
        copy[field] = value;
        assert!(
            serde_json::from_value::<Settings>(copy)
                .ok()
                .and_then(|s| s.compile().ok())
                .is_none(),
            "{field}"
        );
    }
}

#[test]
fn structured_content_is_projected_before_both_copies_and_masked_across_sides() {
    let mut s = Settings {
        retain_originals: true,
        ..Default::default()
    };
    s.rules = vec![
        Rule::Field {
            path: "items[*].salary".into(),
            action: Action::Remove,
        },
        Rule::Field {
            path: "customer_id".into(),
            action: Action::Pseudonymize,
        },
        Rule::Field {
            path: "department".into(),
            action: Action::Redact,
        },
        Rule::Text {
            pattern: "private-[0-9]+".into(),
        },
    ];
    let body = json!({"email":"visitor@example.invalid","items":[{"salary":1,"department":"team","code":"private-12"}],
        "customer_id":"customer", "sensitive":{"password":"removed","authorization":"removed","apiKey":"removed","accessToken":"removed"},
        "url":"removed","notes":"https://example.invalid/path?removed","image":"removed","asset":"data:image/png;base64,removed","cookie":"removed",
        "accountNumber":123,"phone":"0123456789","national_id":1234567890123i64,"passport":"ZZ0000000","credit_card":"0000","ssn":"0000"});
    let [a, b] = inspect(
        s,
        false,
        body.to_string().as_bytes(),
        br#"{"id":"visitor@example.invalid","customer_id":"customer"}"#,
        Format::Json,
        false,
    );
    let v = a.preview.unwrap();
    assert_eq!(v["email"], "[EMAIL_1]");
    assert_eq!(v["customer_id"], "[ID_1]");
    assert_eq!(
        v["items"][0],
        json!({"department":"[REDACTED]","code":"[REDACTED]"})
    );
    assert_eq!(v["sensitive"], json!({}));
    assert_eq!(v["notes"], REMOVED_VALUE);
    assert_eq!(v["asset"], REMOVED_VALUE);
    for part in [
        "PHONE",
        "THAI_ID",
        "PASSPORT",
        "CARD",
        "SSN",
        "BANK_ACCOUNT",
    ] {
        assert_eq!(a.summary[part], 1)
    }
    assert_eq!(
        b.preview.unwrap(),
        json!({"id":"[EMAIL_1]","customer_id":"[ID_1]"})
    );
    let original = String::from_utf8(a.original.unwrap().to_vec()).unwrap();
    assert!(original.contains("visitor@") && original.contains("private-12"));
    assert!(!original.contains("removed") && !original.contains("salary"));
}
const REMOVED_VALUE: &str = "[REMOVED]";

#[test]
fn allowlist_and_exclusions_apply_before_encryption() {
    let mut s = Settings {
        retain_originals: true,
        ..Default::default()
    };
    s.service_allowlists.insert(
        "reports".into(),
        vec!["items[*].status".into(), "secret".into()],
    );
    let [a, b] = inspect(
        s,
        false,
        br#"{"items":[{"status":"ok","other":1}],"secret":1,"unknown":2}"#,
        b"undocumented",
        Format::Text,
        false,
    );
    let allowed = json!({"items":[{"status":"ok"}]});
    assert_eq!(a.preview.unwrap(), allowed);
    assert_eq!(
        serde_json::from_slice::<Value>(&a.original.unwrap()).unwrap(),
        allowed
    );
    assert!(b.original.is_none() && b.preview.is_none());
}

#[test]
fn canonical_projection_drops_system_tools_binaries_and_provider_metadata() {
    let request = json!({"model":"test", "max_tokens":12,"instructions":"excluded","tools":[{"type":"excluded"}],
        "messages":[{"role":"system","content":"excluded"},{"role":"developer","content":"excluded"},{"role":"tool","content":"excluded"},
        {"role":"user","content":[{"type":"image","source":"excluded"},{"type":"text","text":"demo@example.invalid"}]}]});
    let response = json!({"choices":[{"message":{"role":"assistant","content":"demo@example.invalid","reasoning_content":"excluded","tool_calls":["excluded"]}}],"credentials":"excluded"});
    let [a, b] = inspect(
        Settings {
            retain_originals: true,
            ..Default::default()
        },
        true,
        request.to_string().as_bytes(),
        response.to_string().as_bytes(),
        Format::Json,
        false,
    );
    assert_eq!(a.preview.as_ref().unwrap()["max_tokens"], 12);
    for p in [a, b] {
        assert!(p.preview.unwrap().to_string().contains("[EMAIL_1]"));
        assert!(!std::str::from_utf8(&p.original.unwrap())
            .unwrap()
            .contains("excluded"));
    }
}

#[test]
fn sse_reassembles_before_scanning_and_never_joins_incomplete_tail() {
    let body=b"data: {\"choices\":[{\"delta\":{\"content\":\"demo@\"}}]}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"example.invalid\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let [a, b] = inspect(Default::default(), true, b"{}", body, Format::Stream, false);
    assert!(a.original.is_none() && b.original.is_none());
    assert_eq!(
        b.preview.unwrap(),
        json!({"text":"[EMAIL_1]","finish_reason":"stop"})
    );
    let partial=b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"12\"}\n\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"34\"}}\n\ndata: {";
    let [_, b] = inspect(Default::default(), true, b"", partial, Format::Stream, true);
    assert_eq!(b.state, "partial");
    assert_eq!(b.preview.unwrap()["text"], "1234");
    let [_, b] = inspect(
        Default::default(),
        false,
        b"",
        b"data: {\"status\":\"ok\"}\n\n",
        Format::Stream,
        false,
    );
    assert_eq!(b.preview.unwrap(), json!([{"status":"ok"}]));
}

#[test]
fn malformed_oversized_and_unsupported_payloads_do_not_leak() {
    for (media, expected) in [
        ("application/json; charset=utf-8", "json"),
        ("application/vnd.demo+json", "json"),
        ("Text/Plain", "text"),
        ("text/event-stream", "sse"),
        ("multipart/form-data", "binary"),
    ] {
        let req = Format::classify(Some(media), false);
        let [_, b] = inspect(Default::default(), false, b"", b"{bad", req, false);
        assert_eq!(b.format, expected);
        assert_eq!(b.preview.is_some(), expected == "text");
        assert!(Format::classify(Some(media), true) == Format::Binary);
    }
    let [a, b] = inspect(
        Default::default(),
        false,
        &vec![1; MAX_BYTES + 1],
        b"\xff",
        Format::Json,
        false,
    );
    assert_eq!(a.reason, Some("size_limit"));
    assert_eq!(b.state, "unavailable");
    let [a, b] = inspect(
        Default::default(),
        false,
        b"[",
        b"data: bad\n\n",
        Format::Stream,
        false,
    );
    assert!(a.preview.is_none() && b.preview.is_none());
}

#[test]
fn stale_overloaded_or_closed_worker_cannot_block_a_request() {
    let (sink, policy, receiver) = channel();
    let start = || sink.start("openai-compatible", None, None, true, Format::Json);
    assert!(start().is_none());
    let mut settings = Settings::default();
    settings.providers.insert(
        "litellm".into(),
        Override {
            request: Some(false),
            ..Default::default()
        },
    );
    let mut p = CapturePolicy {
        policy: Arc::new(settings.compile().unwrap()),
        revision: 2,
        checked: Instant::now() - Duration::from_secs(30),
    };
    policy.send_replace(Some(p.clone()));
    assert!(start().is_none());
    p.checked = Instant::now();
    policy.send_replace(Some(p));
    let mut active = (0..64).map(|_| start().unwrap()).collect::<Vec<_>>();
    assert!(start().is_none());
    let mut c = active.pop().unwrap();
    c.request(b"{}", true);
    c.fallback("litellm");
    assert!(sink.submit(Uuid::new_v4(), Timestamp::now(), false, c));
    let mut receiver = receiver;
    let p = receiver.try_recv().unwrap().prepare();
    assert!(!p.effective.request && p.parts[0].preview.is_none());
    drop(receiver);
    assert!(!sink.submit(Uuid::new_v4(), Timestamp::now(), false, start().unwrap()));
}

#[test]
fn array_exclusions_and_protected_fields_are_absent_from_both_copies() {
    let settings = Settings {
        retain_originals: true,
        include_tools: true,
        rules: vec![Rule::Field {
            path: "records[*]".into(),
            action: Action::Remove,
        }],
        ..Default::default()
    };
    let data = json!({
        "records":[{"notes":"blocked"}, "blocked"],
        "ok":"public",
        "cvc":"blocked","cvv2":"blocked","pin":"blocked","security_code":"blocked",
        "subscriptionKey":"blocked","jwt":"blocked","system_instruction":"blocked",
        "nested": [{"role":" SYSTEM ","content":"blocked"},{"type":"input_audio","data":"blocked"}],
        "tool_calls":[{"arguments":json!({"refresh_token":"blocked"}).to_string()}],
        "fragments":[{"text":"Bea"},{"text":"rer blocked"}],
        "wrapped": "https://example.invalid/path?sig=blocked",
        "attachment": "blocked",
        "embedding": [10,20,30]
    });
    let [p, _] = inspect(
        settings,
        false,
        &serde_json::to_vec(&data).unwrap(),
        b"",
        Format::Text,
        false,
    );
    let original: Value = serde_json::from_slice(&p.original.unwrap()).unwrap();
    let preview = p.preview.unwrap();
    for v in [original, preview] {
        assert_eq!(v["ok"], "public");
        assert_eq!(v["records"][0], REMOVED_VALUE);
        assert_eq!(v["fragments"], REMOVED_VALUE);
        assert!(v.get("embedding").is_none());
        assert!(!v.to_string().contains("blocked"));
    }
}

#[test]
fn personal_values_crossing_text_blocks_are_masked_without_affecting_other_fields() {
    let settings = Settings {
        retain_originals: true,
        rules: vec![Rule::Text {
            pattern: "test[0-9]+".into(),
        }],
        ..Default::default()
    };
    let data = json!({"mail":[{"text":"qa@"},{"text":"example.invalid"}],
       "code":["te","st123"],"account":"GB82WEST12345698765432","ok":"public"});
    let [p, _] = inspect(
        settings,
        false,
        &serde_json::to_vec(&data).unwrap(),
        b"",
        Format::Text,
        false,
    );
    let original: Value = serde_json::from_slice(&p.original.unwrap()).unwrap();
    assert_eq!(original, data);
    let v = p.preview.unwrap();
    assert_eq!(v["mail"], "[REDACTED]");
    assert_eq!(v["code"], "[REDACTED]");
    assert_eq!(v["account"], "[BANK_ACCOUNT_1]");
    assert_eq!(v["ok"], "public");
}

#[test]
fn interleaved_stream_choices_are_never_combined_and_hidden_roles_are_excluded() {
    let first = json!({"choices":[{"index":1,"delta":{"content":"sample"}},{"index":0,"delta":{"content":"qa@"}}]});
    let last = json!({"choices":[{"index":1,"delta":{"content":"."}},{"index":0,"delta":{"content":"example.invalid"}}]});
    let sse = format!("data: {first}\n\ndata: {last}\n\ndata: [DONE]\n\n");
    let [_, b] = inspect(
        Settings::default(),
        true,
        b"{}",
        sse.as_bytes(),
        Format::Stream,
        false,
    );
    let result = b.preview.unwrap();
    assert_eq!(result["choices"][0]["message"]["content"], "[EMAIL_1]");
    assert_eq!(result["choices"][1]["message"]["content"], "sample.");
    let event = json!({"choices":[{"delta":{"role":"developer","content":"excluded"}}]});
    let [a, b] = inspect(
        Settings {
            retain_originals: true,
            ..Default::default()
        },
        true,
        br#"{"role":"system","input":"excluded"}"#,
        format!("data: {event}\n\n").as_bytes(),
        Format::Stream,
        false,
    );
    for side in [a, b] {
        assert!(side.original.is_none() && side.preview.is_none());
    }
}

#[test]
fn opted_in_tool_arguments_still_obey_nested_exclusions_and_identifier_masks() {
    let input = json!({"messages":[{"role":"assistant","tool_calls":[
        {"function":{"name":"sample","arguments":json!({
            "password":"excluded","order_id":"synthetic","shippingAddress":{"city":"sample"},
            "customer_id":"demo","full_name":"example","birthDate":"date","private_note":"excluded"
        }).to_string()}},{"function":{"name":"other","arguments":"excluded"}}]}]});
    let settings = Settings {
        retain_originals: true,
        include_tools: true,
        rules: vec![Rule::Field {
            path: "private_note".into(),
            action: Action::Remove,
        }],
        ..Default::default()
    };
    let [part, _] = inspect(
        settings,
        true,
        &serde_json::to_vec(&input).unwrap(),
        b"",
        Format::Text,
        false,
    );
    let preview = part.preview.unwrap();
    let args = &preview["messages"][0]["tool_calls"][0]["function"]["arguments"];
    assert_eq!(args["order_id"], "[ORDER_1]");
    assert_eq!(args["customer_id"], "[ID_1]");
    assert_eq!(args["full_name"], "[NAME_1]");
    assert_eq!(args["birthDate"], "[DATE_OF_BIRTH_1]");
    assert_eq!(args["shippingAddress"], "[LOCATION_1]");
    let original = serde_json::from_slice::<Value>(&part.original.unwrap()).unwrap();
    assert!(!original.to_string().contains("excluded"));
    assert_eq!(
        original["messages"][0]["tool_calls"][0]["function"]["arguments"]["order_id"],
        "synthetic"
    );
}

#[test]
fn masking_a_complete_identifier_preserves_neighboring_speaker_turns() {
    let input = json!({"messages":[
        {"role":"user", "content":"sample@example.invalid"},
        {"role":"assistant", "content":"example"}
    ]});
    let [request, _] = inspect(
        Settings::default(),
        true,
        &serde_json::to_vec(&input).unwrap(),
        b"",
        Format::Text,
        false,
    );
    let messages = &request.preview.unwrap()["messages"];
    assert_eq!(messages[0]["content"], "[EMAIL_1]");
    assert_eq!(messages[1]["content"], "example");
}
