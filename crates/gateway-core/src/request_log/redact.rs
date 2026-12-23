//! Structural projection precedes reversible masking. No restoration map or
//! raw transport bytes are written. Fail closed on ambiguous/binary content.
use super::{Action, Compiled, Format, Rule, Side, MAX_BYTES};
use regex::Regex;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::LazyLock};
use zeroize::Zeroizing;

const MAX_NODES: usize = 4096;
const REMOVED: &str = "[REMOVED]";

static SECRETS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)",
        r"(?:\b(?:bearer|basic)\s+\S+|(?:rk|op)_(?:live|test)_|sk[-_][a-z0-9_-]{6,}|",
        r"(?:gh[pousr]_|github_pat_|xox[baprs]-|AKIA|ASIA|AIza|glpat-)[\w-]{8,}|",
        r"eyJ[\w-]+\.[\w-]+\.[\w-]+|-----BEGIN[ A-Z]+PRIVATE[ ]KEY|",
        r"(?:https?|postgres(?:ql)?|redis|mongodb|mysql)://\S*[?@]|",
        r"(?:password|passphrase|passwd|authorization|cookie|credential|secret|api[-_ ]?key|",
        r"token|signature|(?:access|private|signing|virtual|subscription)[-_ ]?key|session[-_ ]?id|",
        r"\b(?:cvv2?|cvc2?|pin|otp|pwd|auth|sig))",
        r#"["'\\\s:=>]+(?:\S+|$)|data:[^,]*;base64,|[a-z0-9_+/=-]{48,})"#
    )).expect("built-in secret detector")
});

static PERSONAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)",
        r"(?P<EMAIL>[\w.%+-]+@[\w.-]+\.[a-z]{2,})|",
        r"(?P<SSN>\b[0-9]{3}-[0-9]{2}-[0-9]{4}\b)|",
        r"(?P<THAI_ID>\b[0-9][- ]?[0-9]{4}[- ]?[0-9]{5}[- ]?[0-9]{2}[- ]?[0-9]\b)|",
        r"(?P<CARD>\b[0-9](?:[- ]?[0-9]){13,18}\b)|",
        r"(?P<BANK_ACCOUNT>\b[a-z]{2}[0-9]{2}(?:[ ]?[a-z0-9]){11,30}\b)|",
        r"(?P<PASSPORT>\b[A-Z]{1,2}[0-9]{6,9}\b)|",
        r"(?P<PHONE>\+?[0-9][0-9(). -]{5,24}[0-9])"
    ))
    .expect("built-in personal data detector")
});

fn normalized(key: &str) -> String {
    key.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn excluded(key: &str, include_tools: bool) -> bool {
    const SENSITIVE: &[&str] = &[
        "password",
        "passwd",
        "passphrase",
        "securitycode",
        "authorizationcode",
        "authheader",
        "verificationcode",
        "onetimepassword",
        "subscriptionkey",
        "clientassertion",
        "systeminstruction",
        "paymentcryptogram",
        "cardverification",
        "secret",
        "credential",
        "token",
        "authorization",
        "apikey",
        "cookie",
        "privatekey",
        "signingkey",
        "accesskey",
        "virtualkey",
        "sessionid",
        "connectionstring",
        "signature",
        "headers",
        "base64",
        "attachment",
        "imagedata",
        "audio",
        "binary",
        "filedata",
        "reasoning",
        "thinking",
        "chainofthought",
        "systemprompt",
    ];
    SENSITIVE.iter().any(|s| key.contains(s))
        || matches!(
            key,
            "key"
                | "auth"
                | "pwd"
                | "otp"
                | "pin"
                | "cvv"
                | "cvc"
                | "cvv2"
                | "cvc2"
                | "sig"
                | "session"
                | "accesscode"
                | "authcode"
                | "jwt"
                | "proxy"
                | "imagebase64"
                | "embedding"
                | "embeddings"
                | "system"
                | "developer"
                | "instructions"
                | "file"
                | "files"
                | "image"
                | "imageurl"
                | "url"
                | "querystring"
                | "rawbody"
                | "environment"
                | "env"
        )
        || !include_tools
            && matches!(
                key,
                "tools"
                    | "toolcalls"
                    | "toolcall"
                    | "toolresult"
                    | "toolresults"
                    | "functioncall"
                    | "arguments"
                    | "functions"
            )
}

fn identifier(key: &str) -> Option<&'static str> {
    Some(match key {
        "email" | "emailaddress" => "EMAIL",
        "firstname" | "lastname" | "fullname" | "givenname" | "surname" => "NAME",
        "birthdate" | "dateofbirth" | "dob" => "DATE_OF_BIRTH",
        "address" | "shippingaddress" | "billingaddress" | "homeaddress" | "postalcode"
        | "postcode" | "location" | "latitude" | "longitude" => "LOCATION",
        "orderid" | "ordernumber" => "ORDER",
        "documentid" | "trackingid" | "customerid" | "employeeid" | "patientid" => "ID",
        "mobile" | "phone" | "telephone" | "phonenumber" => "PHONE",
        "ssn" | "socialsecuritynumber" => "SSN",
        "cardnumber" | "creditcard" | "creditcardnumber" => "CARD",
        "nationalid" | "thaiid" | "citizenid" | "thainationalid" => "THAI_ID",
        "passport" | "passportnumber" => "PASSPORT",
        "bankaccount" | "accountnumber" | "iban" | "bankaccountnumber" => "BANK_ACCOUNT",
        _ => return None,
    })
}

fn message_hidden(obj: &Map<String, Value>, tools: bool) -> bool {
    let field = |k: &str| {
        obj.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
    };
    let role = field("role");
    let kind = field("type");
    matches!(role.as_str(), "system" | "developer")
        || matches!(
            kind.as_str(),
            "reasoning"
                | "thinking"
                | "redacted_thinking"
                | "image"
                | "input_image"
                | "input_file"
                | "file"
                | "input_audio"
                | "audio"
                | "video"
                | "document"
                | "image_url"
                | "base64"
        )
        || !tools
            && (matches!(role.as_str(), "tool" | "function")
                || kind.contains("tool")
                || kind.starts_with("function_call"))
}

/// Only visible protocol fields. Never copy a whole provider envelope (it can
/// include hidden instructions, credentials, provider metadata and binary data).
fn llm_projection(value: Value, side: Side, tools: bool) -> Option<Value> {
    let Value::Object(mut obj) = value else {
        return None;
    };
    if message_hidden(&obj, tools) {
        return None;
    }
    let keys: &[&str] = match side {
        Side::Request => &[
            "messages",
            "input",
            "prompt",
            "model",
            "temperature",
            "top_p",
            "stream",
            "max_tokens",
            "max_output_tokens",
            "max_completion_tokens",
            "query",
            "documents",
            "stop",
            "tools",
        ],
        Side::Response => &[
            "choices",
            "output",
            "content",
            "output_text",
            "text",
            "completion",
            "model",
            "stop_reason",
            "results",
            "error",
        ],
    };
    obj.retain(|k, _| keys.contains(&k.as_str()));
    if let Some(error) = obj.get_mut("error") {
        if let Some(e) = error.as_object_mut() {
            e.retain(|k, _| matches!(k.as_str(), "code" | "type" | "message"));
        } else {
            *error = Value::String(REMOVED.into());
        }
    }
    for k in ["messages", "input", "output", "content", "choices"] {
        if let Some(Value::Array(items)) = obj.get_mut(k) {
            items.retain_mut(|item| {
                if let Some(block) = item.as_object_mut() {
                    if message_hidden(block, tools) {
                        return false;
                    }
                    block.retain(|key, _| {
                        matches!(
                            key.as_str(),
                            "role"
                                | "content"
                                | "text"
                                | "type"
                                | "message"
                                | "finish_reason"
                                | "index"
                                | "refusal"
                        ) || tools
                            && matches!(
                                key.as_str(),
                                "name" | "input" | "arguments" | "tool_calls" | "output"
                            )
                    });
                }
                true
            })
        }
    }
    (!obj.is_empty()).then_some(Value::Object(obj))
}

/// Reassemble visible deltas before detection, even if a secret spans many
/// events. Never decode a partial event or store raw event data.
fn stream(bytes: &str, interrupted: bool, llm: bool) -> Option<Value> {
    let input = bytes.replace("\r\n", "\n");
    let input = if interrupted {
        input.rsplit_once("\n\n")?.0
    } else {
        &input
    };
    let mut choices = std::collections::BTreeMap::<u64, (String, Option<String>)>::new();
    let mut events = vec![];
    for (i, frame) in input.split("\n\n").enumerate() {
        if i >= MAX_NODES {
            return None;
        }
        let line = frame
            .lines()
            .filter_map(|s| s.strip_prefix("data:"))
            .map(str::trim_start)
            .collect::<Vec<_>>()
            .join("\n");
        if line.is_empty() || line == "[DONE]" {
            continue;
        }
        let event = serde_json::from_str::<Value>(&line).ok()?;
        if let Some(parts) = event["choices"].as_array() {
            for (position, choice) in parts.iter().enumerate() {
                let index = choice["index"].as_u64().unwrap_or(position as u64);
                let (text, finish) = choices.entry(index).or_default();
                if choice["delta"]
                    .as_object()
                    .is_some_and(|o| message_hidden(o, false))
                {
                    return None;
                }
                if let Some(delta) = choice
                    .pointer("/delta/content")
                    .or_else(|| choice.get("text"))
                    .and_then(Value::as_str)
                {
                    text.push_str(delta);
                }
                if let Some(reason) = choice["finish_reason"].as_str() {
                    *finish = Some(reason.to_owned());
                }
            }
        } else if event["type"] == "response.output_text.delta" {
            let output = event["output_index"].as_u64().unwrap_or(0);
            choices
                .entry(output)
                .or_default()
                .0
                .push_str(event["delta"].as_str()?);
        } else if event["type"] == "content_block_delta" && event["delta"]["type"] == "text_delta" {
            choices
                .entry(0)
                .or_default()
                .0
                .push_str(event["delta"]["text"].as_str()?);
        } else if !llm {
            events.push(event);
        }
    }
    choices.retain(|_, (text, _)| !text.is_empty());
    if choices.len() == 1 {
        let (_, (text, finish)) = choices.pop_first()?;
        Some(json!({"text":text,"finish_reason":finish}))
    } else if !choices.is_empty() {
        let items = choices.into_iter().map(|(index,(text,finish))|
           json!({"index":index,"message":{"role":"assistant","content":text},"finish_reason":finish})
        ).collect::<Vec<_>>();
        Some(json!({"choices":items}))
    } else if !events.is_empty() {
        Some(Value::Array(events))
    } else {
        None
    }
}

// A client may split one text value across consecutive typed content
// blocks. A secret that spans blocks must never survive in either copy.
fn spans_blocks(list: &[Value], pattern: &Regex, across_messages: bool) -> bool {
    if list.len() < 2 {
        return false;
    }
    let mut combined = Zeroizing::new(String::new());
    let mut ends = Vec::new();
    for item in list {
        // Consecutive speaker turns are independent text, unlike chunks
        // in a single message. Always check across turns for credentials.
        if !across_messages && item.get("role").is_some() {
            combined.push('\n');
        }
        let fragment = item.as_str().or_else(|| {
            ["text", "content", "delta", "data"]
                .iter()
                .find_map(|k| item.get(k)?.as_str())
        });
        if let Some(text) = fragment {
            combined.push_str(text);
            ends.push(combined.len());
        }
    }
    ends.len() > 1
        && pattern.find_iter(&combined).enumerate().any(|(index, m)| {
            // Cap repeated scans even when an administrator supplies a
            // pattern with many short matches.
            if index >= 128 {
                return true;
            }
            let first = ends.partition_point(|end| *end <= m.start());
            ends.get(first).is_some_and(|end| *end < m.end())
        })
}

pub(super) struct Sanitizer<'a> {
    policy: &'a Compiled,
    llm: bool,
    allowlist: Option<&'a Vec<String>>,
    aliases: HashMap<(&'static str, [u8; 32]), usize>,
    counters: HashMap<&'static str, usize>,
    summary: Map<String, Value>,
    nodes: usize,
}

pub(super) struct Sanitized {
    pub preview: Value,
    pub original: Option<Zeroizing<Vec<u8>>>,
    pub summary: Value,
}

impl<'a> Sanitizer<'a> {
    pub fn new(policy: &'a Compiled, llm: bool, service: Option<&str>) -> Self {
        Self {
            policy,
            llm,
            allowlist: service.and_then(|s| policy.settings.service_allowlists.get(s)),
            aliases: HashMap::new(),
            counters: HashMap::new(),
            summary: Map::new(),
            nodes: 0,
        }
    }

    fn count(&mut self, name: &str) {
        let n = self
            .summary
            .get(name)
            .and_then(Value::as_u64)
            .unwrap_or_default();
        self.summary.insert(name.into(), (n + 1).into());
    }
    fn alias(&mut self, kind: &'static str, value: &str) -> String {
        self.count(kind);
        let number = self
            .aliases
            .entry((kind, Sha256::digest(value.as_bytes()).into()))
            .or_insert_with(|| {
                let counter = self.counters.entry(kind).or_default();
                *counter += 1;
                *counter
            });
        format!("[{kind}_{number}]")
    }

    pub fn process(
        &mut self,
        side: Side,
        format: Format,
        bytes: &[u8],
        incomplete: bool,
        retain: bool,
    ) -> Option<Sanitized> {
        self.nodes = 0;
        self.summary.clear();
        let input = std::str::from_utf8(bytes).ok()?;
        if input.contains('\0') || incomplete && format != Format::Stream {
            return None;
        }
        let mut value = match format {
            Format::Binary => return None,
            Format::Json => {
                let value = serde_json::from_str(input).ok()?;
                if self.llm {
                    llm_projection(value, side, self.policy.settings.include_tools)?
                } else {
                    value
                }
            }
            Format::Text if !self.llm && self.allowlist.is_none() => {
                Value::String(input.to_owned())
            }
            Format::Stream if side == Side::Response => stream(input, incomplete, self.llm)?,
            _ => return None,
        };
        // Even encrypted copies are projected and scrubbed of credentials.
        self.clean(&mut value, "", 0)?;
        let original = if retain {
            let raw = Zeroizing::new(serde_json::to_vec(&value).ok()?);
            if raw.len() > MAX_BYTES {
                return None;
            }
            Some(raw)
        } else {
            None
        };
        self.mask(&mut value, "", "")?;
        if serde_json::to_vec(&value).ok()?.len() > MAX_BYTES {
            return None;
        }
        Some(Sanitized {
            preview: value,
            original,
            summary: Value::Object(std::mem::take(&mut self.summary)),
        })
    }

    fn allowed(&self, path: &str) -> bool {
        self.allowlist.is_none_or(|fields| {
            fields.iter().any(|p| {
                path == p
                    || path
                        .strip_prefix(p)
                        .is_some_and(|v| v.starts_with('.') || v.starts_with("[*]"))
                    || p.strip_prefix(path)
                        .is_some_and(|v| v.starts_with('.') || v.starts_with("[*]"))
            })
        })
    }

    fn matches(&self, key: &str, path: &str, action: Action) -> bool {
        self.policy.settings.rules.iter().any(|rule| {
            matches!(rule,Rule::Field{path:p,action:a}
            if *a==action && (p.eq_ignore_ascii_case(key)||p.eq_ignore_ascii_case(path)))
        })
    }

    fn clean(&mut self, value: &mut Value, path: &str, depth: usize) -> Option<()> {
        self.nodes += 1;
        if depth > 32 || self.nodes > MAX_NODES {
            return None;
        }
        // Array elements enter here without a parent object key. Apply a
        // permanent path exclusion before either copy can be produced.
        if path.ends_with("[*]") && self.matches("", path, Action::Remove) {
            self.count("REMOVED");
            *value = Value::String(REMOVED.into());
            return Some(());
        }
        let tools = self.policy.settings.include_tools;
        match value {
            Value::Object(map) if message_hidden(map, tools) => {
                self.count("REMOVED");
                *value = Value::String(REMOVED.into());
            }
            Value::Object(map) => {
                let mut visible = Map::new();
                for (k, mut child) in std::mem::take(map) {
                    let key = normalized(&k);
                    let next = if path.is_empty() {
                        k.clone()
                    } else {
                        format!("{path}.{k}")
                    };
                    let safe_key = !k.is_empty()
                        && k.len() <= 128
                        && k.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                        && !SECRETS.is_match(&k)
                        && !PERSONAL.is_match(&k);
                    let parameter = self.llm
                        && matches!(
                            k.as_str(),
                            "max_tokens" | "max_output_tokens" | "max_completion_tokens"
                        )
                        && child.is_u64();
                    if !safe_key
                        || !self.allowed(&next)
                        || !parameter && excluded(&key, tools)
                        || self.matches(&k, &next, Action::Remove)
                    {
                        self.count("REMOVED");
                        continue;
                    }
                    // OpenAI tools often encode a second JSON document as a
                    // string. Open it before field rules or drop malformed data.
                    if tools && key == "arguments" {
                        if let Value::String(raw) = &child {
                            match serde_json::from_str(raw) {
                                Ok(value @ (Value::Object(_) | Value::Array(_))) => child = value,
                                _ => {
                                    self.count("REMOVED");
                                    continue;
                                }
                            }
                        }
                    }
                    self.clean(&mut child, &next, depth + 1)?;
                    visible.insert(k, child);
                }
                *map = visible;
            }
            Value::Array(list) if spans_blocks(list, &SECRETS, true) => {
                self.count("REMOVED");
                *value = Value::String(REMOVED.into());
            }
            Value::Array(list) => {
                let next = format!("{path}[*]");
                for child in list {
                    self.clean(child, &next, depth + 1)?
                }
            }
            Value::String(s) if SECRETS.is_match(s) || s.contains('\0') => {
                self.count("REMOVED");
                *s = REMOVED.to_owned();
            }
            _ => {}
        }
        if !value.is_object()
            && !value.is_array()
            && self.allowlist.is_some_and(|fields| {
                !fields.iter().any(|p| {
                    path == p
                        || path.strip_prefix(p).is_some_and(|suffix| {
                            suffix.starts_with('.') || suffix.starts_with("[*]")
                        })
                })
            })
        {
            *value = Value::String(REMOVED.into());
            self.count("REMOVED");
        }
        Some(())
    }

    fn mask(&mut self, value: &mut Value, key: &str, path: &str) -> Option<()> {
        if *value == REMOVED || value.is_null() {
            return Some(());
        }
        if self.matches(key, path, Action::Redact) {
            self.count("REDACTED");
            *value = Value::String("[REDACTED]".into());
            return Some(());
        }
        if self.matches(key, path, Action::Pseudonymize) {
            *value = Value::String(self.alias("ID", &value.to_string()));
            return Some(());
        }
        if let Some(kind) = identifier(&normalized(key)) {
            *value = Value::String(
                self.alias(
                    kind,
                    &value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| value.to_string()),
                ),
            );
            return Some(());
        }
        match value {
            Value::Object(obj) => {
                for (k, v) in obj {
                    let next = if path.is_empty() {
                        k.clone()
                    } else {
                        format!("{path}.{k}")
                    };
                    self.mask(v, k, &next)?;
                }
            }
            Value::Array(list)
                if spans_blocks(list, &PERSONAL, false)
                    || self
                        .policy
                        .patterns
                        .iter()
                        .any(|re| spans_blocks(list, re, false)) =>
            {
                self.count("REDACTED");
                *value = Value::String("[REDACTED]".into());
            }
            Value::Array(list) => {
                for item in list {
                    self.mask(item, "", &format!("{path}[*]"))?
                }
            }
            Value::String(_) | Value::Number(_) => {
                let raw = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                if self.policy.patterns.iter().any(|re| re.is_match(&raw)) {
                    *value = Value::String("[REDACTED]".into());
                    self.count("REDACTED");
                } else {
                    let mut output = String::new();
                    let mut start = 0;
                    for (i, caps) in PERSONAL.captures_iter(&raw).enumerate() {
                        if i > MAX_NODES {
                            return None;
                        }
                        let m = caps.get(0)?;
                        let kind = [
                            "EMAIL",
                            "SSN",
                            "THAI_ID",
                            "CARD",
                            "BANK_ACCOUNT",
                            "PASSPORT",
                            "PHONE",
                        ]
                        .into_iter()
                        .find(|k| caps.name(k).is_some())?;
                        output.push_str(&raw[start..m.start()]);
                        output.push_str(&self.alias(kind, m.as_str()));
                        start = m.end();
                    }
                    if start > 0 {
                        output.push_str(&raw[start..]);
                        *value = Value::String(output);
                    }
                }
            }
            _ => {}
        }
        Some(())
    }
}
