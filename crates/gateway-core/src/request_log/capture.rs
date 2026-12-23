use super::{redact::Sanitizer, Compiled, Effective, Side};
use gateway_time::Timestamp;
use serde_json::Value;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;
use zeroize::Zeroizing;

// A single budget covers active requests and queued capture work. Proxy hooks
// never wait for disk, pool capacity, compilation or a worker.
const CAPACITY: usize = 64;
const FRESH_FOR: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct CapturePolicy {
    pub revision: i64,
    pub policy: Arc<Compiled>,
    pub checked: Instant,
}

#[derive(Clone)]
pub struct CaptureSink {
    policy: watch::Receiver<Option<CapturePolicy>>,
    slots: Arc<Semaphore>,
    jobs: mpsc::Sender<CaptureJob>,
}

pub fn channel() -> (
    CaptureSink,
    watch::Sender<Option<CapturePolicy>>,
    mpsc::Receiver<CaptureJob>,
) {
    let (tx, rx) = watch::channel(None);
    let (jobs, worker) = mpsc::channel(CAPACITY);
    (
        CaptureSink {
            policy: rx,
            slots: Arc::new(Semaphore::new(CAPACITY)),
            jobs,
        },
        tx,
        worker,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Text,
    Stream,
    Binary,
}

impl Format {
    pub fn classify(content_type: Option<&str>, encoded: bool) -> Self {
        if encoded {
            return Self::Binary;
        }
        let mime = content_type
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match mime.as_str() {
            "application/json" => Self::Json,
            "text/plain" => Self::Text,
            "text/event-stream" => Self::Stream,
            _ if mime.starts_with("application/") && mime.ends_with("+json") => Self::Json,
            _ => Self::Binary,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Text => "text",
            Self::Stream => "sse",
            Self::Binary => "binary",
        }
    }
}

struct Buffer {
    format: Format,
    bytes: Zeroizing<Vec<u8>>,
    total: usize,
    ended: bool,
}

impl Buffer {
    fn new(format: Format) -> Self {
        Self {
            format,
            bytes: Zeroizing::new(Vec::new()),
            total: 0,
            ended: false,
        }
    }
    fn observe(&mut self, chunk: &[u8], end: bool, limit: usize) {
        self.total = self.total.saturating_add(chunk.len());
        self.ended |= end;
        if self.format == Format::Binary || limit == 0 {
            return;
        }
        let take = chunk.len().min(limit.saturating_sub(self.bytes.len()));
        if take > 0 {
            if self.bytes.is_empty() {
                self.bytes.reserve_exact(limit);
            }
            self.bytes.extend_from_slice(&chunk[..take]);
        }
    }
}

pub struct Capture {
    _permit: OwnedSemaphorePermit,
    policy: CapturePolicy,
    effective: Effective,
    llm: bool,
    service: Option<String>,
    request: Buffer,
    response: Buffer,
}

// Never derive Debug on a buffer, prepared payload or encryption material.
impl std::fmt::Debug for Capture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Capture([hidden])")
    }
}

pub struct CaptureJob {
    id: Uuid,
    completed_at: Timestamp,
    interrupted: bool,
    capture: Capture,
}

pub struct Prepared {
    pub id: Uuid,
    pub completed_at: Timestamp,
    pub revision: i64,
    pub effective: Effective,
    pub parts: [Part; 2],
}

pub struct Part {
    pub side: Side,
    pub format: &'static str,
    pub bytes: i64,
    pub state: &'static str,
    pub reason: Option<&'static str>,
    pub summary: Value,
    pub preview: Option<Value>,
    pub original: Option<Zeroizing<Vec<u8>>>,
}

impl CaptureSink {
    pub fn start(
        &self,
        provider: &str,
        connection: Option<Uuid>,
        service: Option<&str>,
        llm: bool,
        format: Format,
    ) -> Option<Capture> {
        let policy = self.policy.borrow().clone()?;
        if policy.checked.elapsed() > FRESH_FOR {
            return None;
        }
        let effective = policy
            .policy
            .settings
            .effective(provider, connection, service);
        let permit = self.slots.clone().try_acquire_owned().ok()?;
        Some(Capture {
            _permit: permit,
            policy,
            effective,
            llm,
            service: service.map(str::to_owned),
            request: Buffer::new(format),
            response: Buffer::new(Format::Binary),
        })
    }

    pub fn submit(
        &self,
        id: Uuid,
        completed_at: Timestamp,
        interrupted: bool,
        capture: Capture,
    ) -> bool {
        self.jobs
            .try_send(CaptureJob {
                id,
                completed_at,
                interrupted,
                capture,
            })
            .is_ok()
    }
}

impl Capture {
    pub fn fallback(&mut self, provider: &str) {
        let limits = self
            .policy
            .policy
            .settings
            .effective(provider, None, self.service.as_deref());
        self.effective.intersect(limits);
        if !self.effective.request {
            self.request.bytes = Zeroizing::new(vec![]);
        }
        self.response = Buffer::new(Format::Binary);
    }
    pub fn request(&mut self, chunk: &[u8], end: bool) {
        let limit = if self.effective.request {
            self.policy.policy.settings.max_bytes
        } else {
            0
        };
        self.request.observe(chunk, end, limit)
    }
    pub fn response_headers(&mut self, format: Format) {
        self.response = Buffer::new(format)
    }
    pub fn response(&mut self, chunk: &[u8], end: bool) {
        let limit = if self.effective.response {
            self.policy.policy.settings.max_bytes
        } else {
            0
        };
        self.response.observe(chunk, end, limit)
    }
}

impl CaptureJob {
    // CPU work, JSON parsing and secret detection run only off the proxy path.
    pub fn prepare(self) -> Prepared {
        let c = self.capture;
        let mut scrub = Sanitizer::new(&c.policy.policy, c.llm, c.service.as_deref());
        let mut part = |b: &Buffer, side: Side| {
            let mut result = Part {
                side,
                format: b.format.name(),
                bytes: b.total as i64,
                state: "not_captured",
                reason: None,
                summary: Value::Null,
                preview: None,
                original: None,
            };
            let overflow = b.total > b.bytes.len();
            let incomplete = (!b.ended || self.interrupted) && side == Side::Response;
            if !c.effective.allows(side) {
                result.state = "disabled";
            } else if b.total == 0 {
                result.reason = Some("empty");
            } else if b.format == Format::Binary {
                result.reason = Some("unsupported_media");
            } else if overflow || !b.ended && side == Side::Request {
                // Cutting a JSON value or secret in half defeats redaction.
                result.reason = Some(if overflow { "size_limit" } else { "incomplete" });
            } else if let Some(value) = scrub.process(
                side,
                b.format,
                &b.bytes,
                incomplete,
                c.effective.retain_originals,
            ) {
                result.summary = value.summary;
                result.preview = Some(value.preview);
                result.original = value.original;
                result.state = if incomplete { "partial" } else { "redacted" };
                if incomplete {
                    result.reason = Some("interrupted")
                }
            } else {
                result.state = "unavailable";
                result.reason = Some("unsafe_or_invalid");
            }
            result
        };
        let parts = [
            part(&c.request, Side::Request),
            part(&c.response, Side::Response),
        ];
        Prepared {
            id: self.id,
            completed_at: self.completed_at,
            revision: c.policy.revision,
            effective: c.effective,
            parts,
        }
    }
}
