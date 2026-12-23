//! Request-log policy and bounded inspection. Payloads never become part of
//! Traffic, Usage, tracing, or the shared monitoring snapshots.
mod capture;
mod redact;
#[cfg(test)]
mod tests;

use crate::{parse_provider_config_kind, services::validate_service_name};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

pub use capture::{
    channel, Capture, CaptureJob, CapturePolicy, CaptureSink, Format, Part, Prepared,
};
pub const READ: &str = "gateway.logs.content.read";
pub const MANAGE: &str = "gateway.logs.manage";
pub const REVEAL: &str = "gateway.logs.content.reveal";
pub const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Request,
    Response,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Override {
    pub request: Option<bool>,
    pub response: Option<bool>,
    pub retain_originals: Option<bool>,
    pub allow_reveal: Option<bool>,
    pub retention_days: Option<u16>,
    pub original_hours: Option<u16>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub request: bool,
    pub response: bool,
    pub retention_days: u16,
    pub max_bytes: usize,
    pub retain_originals: bool,
    pub allow_reveal: bool,
    pub original_hours: u16,
    pub include_tools: bool,
    pub providers: BTreeMap<String, Override>,
    pub connections: BTreeMap<Uuid, Override>,
    pub services: BTreeMap<String, Override>,
    /// Service JSON paths. When configured, unlisted values are permanently
    /// excluded, including from a reveal. An empty list excludes all fields.
    pub service_allowlists: BTreeMap<String, Vec<String>>,
    pub rules: Vec<Rule>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            request: true,
            response: true,
            retention_days: 7,
            max_bytes: MAX_BYTES,
            retain_originals: false,
            allow_reveal: false,
            original_hours: 24,
            include_tools: false,
            providers: Default::default(),
            connections: Default::default(),
            services: Default::default(),
            service_allowlists: Default::default(),
            rules: vec![],
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Redact,
    Remove,
    Pseudonymize,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum Rule {
    Field { path: String, action: Action },
    Text { pattern: String },
}

pub struct Compiled {
    pub settings: Settings,
    patterns: Vec<Regex>,
}

/// Boolean overrides are independent. A scope without an explicit setting is
/// neutral. An explicit denial from any applicable scope always wins.
#[derive(Clone, Copy)]
pub struct Effective {
    pub request: bool,
    pub response: bool,
    pub retain_originals: bool,
    pub allow_reveal: bool,
    pub retention_days: u16,
    pub original_hours: u16,
}

impl Effective {
    pub fn allows(self, side: Side) -> bool {
        match side {
            Side::Request => self.request,
            Side::Response => self.response,
        }
    }

    pub fn intersect(&mut self, other: Self) {
        self.request &= other.request;
        self.response &= other.response;
        self.retain_originals &= other.retain_originals;
        self.allow_reveal &= other.allow_reveal;
        self.retention_days = self.retention_days.min(other.retention_days);
        self.original_hours = self.original_hours.min(other.original_hours);
    }
}

fn valid_path(path: &str) -> bool {
    (1..=192).contains(&path.len())
        && path.split('.').all(|p| {
            let key = p.strip_suffix("[*]").unwrap_or(p);
            !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}

impl Settings {
    pub fn needs_encryption(&self) -> bool {
        self.retain_originals
            || self.allow_reveal
            || self
                .providers
                .values()
                .chain(self.connections.values())
                .chain(self.services.values())
                .any(|v| v.retain_originals == Some(true) || v.allow_reveal == Some(true))
    }

    pub fn compile(self) -> Result<Compiled, &'static str> {
        if !(1..=30).contains(&self.retention_days)
            || !(1..=24).contains(&self.original_hours)
            || !(1024..=MAX_BYTES).contains(&self.max_bytes)
        {
            return Err("Use 1–30 days, 1–24 hours and 1024–65536 bytes.");
        }
        if self.providers.len() + self.connections.len() + self.services.len() > 512
            || self
                .providers
                .keys()
                .any(|k| parse_provider_config_kind(k).is_err())
            || self
                .services
                .keys()
                .chain(self.service_allowlists.keys())
                .any(|s| validate_service_name(s).is_err())
            || self.connections.keys().any(Uuid::is_nil)
            || self
                .providers
                .values()
                .chain(self.connections.values())
                .chain(self.services.values())
                .any(|o| {
                    o.retention_days.is_some_and(|v| !(1..=30).contains(&v))
                        || o.original_hours.is_some_and(|v| !(1..=24).contains(&v))
                })
        {
            return Err("Invalid provider, service, connection or retention override.");
        }
        if self.rules.len() > 32
            || self.service_allowlists.len() > 256
            || self
                .service_allowlists
                .values()
                .any(|paths| paths.len() > 64 || paths.iter().any(|p| !valid_path(p)))
        {
            return Err("Check the rule count and service field paths.");
        }
        let mut patterns = Vec::new();
        for rule in &self.rules {
            match rule {
                Rule::Field { path, .. } if !valid_path(path) => {
                    return Err("Invalid field path. Use dotted paths and [*] for arrays.")
                }
                Rule::Text { pattern } => {
                    if !(1..=192).contains(&pattern.len()) || patterns.len() >= 8 {
                        return Err("Use up to eight text patterns of 1–192 bytes.");
                    }
                    let re = RegexBuilder::new(pattern)
                        .size_limit(128 * 1024)
                        .dfa_size_limit(256 * 1024)
                        .build()
                        .map_err(|_| "Invalid or overly complex text pattern.")?;
                    if re.is_match("") {
                        return Err("Patterns must not match empty text.");
                    }
                    patterns.push(re);
                }
                _ => {}
            }
        }
        Ok(Compiled {
            settings: self,
            patterns,
        })
    }

    pub fn effective(
        &self,
        provider: &str,
        connection: Option<Uuid>,
        service: Option<&str>,
    ) -> Effective {
        let rules = [
            self.providers.get(provider),
            connection.and_then(|id| self.connections.get(&id)),
            service.and_then(|name| self.services.get(name)),
        ];
        let enabled = |base: bool, f: fn(&Override) -> Option<bool>| {
            self.enabled
                && rules
                    .iter()
                    .flatten()
                    .filter_map(|r| f(r))
                    .min()
                    .unwrap_or(base)
        };
        let days = rules
            .iter()
            .flatten()
            .filter_map(|r| r.retention_days)
            .min()
            .unwrap_or(self.retention_days);
        let hours = rules
            .iter()
            .flatten()
            .filter_map(|r| r.original_hours)
            .min()
            .unwrap_or(self.original_hours);
        let retain_originals = enabled(self.retain_originals, |r| r.retain_originals);
        Effective {
            request: enabled(self.request, |r| r.request),
            response: enabled(self.response, |r| r.response),
            retain_originals,
            allow_reveal: retain_originals && enabled(self.allow_reveal, |r| r.allow_reveal),
            retention_days: days,
            original_hours: hours,
        }
    }
}
