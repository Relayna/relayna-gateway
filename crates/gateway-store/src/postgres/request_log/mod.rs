//! Private request inspection storage. Never join content into the public
//! traffic record, usage ledger, analytics exports, or Redis.
mod keys;
mod read;
mod search;

use super::{insert_audit_event, PostgresStore};
use gateway_core::{
    request_log::{channel, CaptureJob, CapturePolicy, CaptureSink, Prepared, Settings, Side},
    AuditEventCreate, GatewayError, GatewayResult,
};
use gateway_telemetry::{request_log_event, LogEvent};
use gateway_time::Timestamp;
use keys::Binding;
pub use keys::KeyRing;
pub use read::{Content, Reason};
pub use search::{LogPage, LogQuery};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{postgres::PgPoolOptions, types::Json, PgPool};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};
use uuid::Uuid;

#[derive(Clone)]
pub struct RequestLogs {
    pool: PgPool,
    read_pool: PgPool,
    policy: watch::Sender<Option<CapturePolicy>>,
    keys: Option<Arc<KeyRing>>,
    reveal_members: Arc<HashSet<Uuid>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Versioned {
    pub revision: i64,
    pub settings: Settings,
}

pub enum UpdateError {
    Conflict,
    Invalid(&'static str),
    Unavailable,
}

fn unavailable(_: sqlx::Error) -> GatewayError {
    GatewayError::StoreUnavailable
}

impl RequestLogs {
    /// Dedicated writers have their own pool, queue and timeouts. A log
    /// workload must not exhaust authentication or metering connections.
    pub fn new(
        store: &PostgresStore,
        keys: Option<KeyRing>,
        members: HashSet<Uuid>,
    ) -> (Self, CaptureSink, mpsc::Receiver<CaptureJob>) {
        let (sink, policy, queue) = channel();
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(2))
            .after_connect(|conn, _| {
                Box::pin(async move {
                    sqlx::query("SET statement_timeout='4s'")
                        .execute(&mut *conn)
                        .await?;
                    sqlx::query("SET lock_timeout='1s'").execute(conn).await?;
                    Ok(())
                })
            })
            .connect_lazy_with(store.pool.connect_options().as_ref().clone());
        (
            Self {
                pool,
                read_pool: store.usage_pool.clone(),
                policy,
                keys: keys.map(Arc::new),
                reveal_members: Arc::new(members),
            },
            sink,
            queue,
        )
    }

    pub fn encryption_ready(&self) -> bool {
        self.keys.is_some()
    }
    pub fn reveal_ready(&self) -> bool {
        self.keys.is_some() && !self.reveal_members.is_empty()
    }
    pub fn can_reveal(&self, member: Option<Uuid>) -> bool {
        self.keys.is_some() && member.is_some_and(|m| self.reveal_members.contains(&m))
    }

    pub async fn settings(&self) -> GatewayResult<Versioned> {
        let (revision, value) = sqlx::query_as::<_, (i64, Option<Json<Settings>>)>(
            "SELECT revision,settings FROM request_log_settings WHERE singleton",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(unavailable)?;
        Ok(Versioned {
            revision,
            settings: value.map(|v| v.0).unwrap_or_default(),
        })
    }

    pub async fn update(
        &self,
        version: Versioned,
        mut audit: AuditEventCreate,
    ) -> Result<Versioned, UpdateError> {
        use UpdateError::Unavailable;
        let settings = version.settings;
        if settings.enabled && settings.needs_encryption() && !self.encryption_ready() {
            return Err(UpdateError::Invalid(
                "Mount a request log encryption key before retaining originals.",
            ));
        }
        let compiled = Arc::new(settings.clone().compile().map_err(UpdateError::Invalid)?);
        let mut tx = self.pool.begin().await.map_err(|_| Unavailable)?;
        let (revision, previous) = sqlx::query_as::<_, (i64, Option<Json<Settings>>)>(
            "SELECT revision,settings FROM request_log_settings WHERE singleton FOR UPDATE",
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| Unavailable)?;
        if version.revision != revision {
            return Err(UpdateError::Conflict);
        }
        let before = previous.map(|v| v.0).unwrap_or_default();
        let changed = before.rules != settings.rules
            || before.service_allowlists != settings.service_allowlists
            || before.include_tools != settings.include_tools;
        // New exclusions must not be bypassable via an older, less
        // restrictive projection. Do not attempt to reconstruct old bodies.
        let revision: i64 = sqlx::query_scalar(
            "UPDATE request_log_settings SET revision=revision+1, settings=$1, updated_at=clock_timestamp(),
             visible_from=CASE WHEN $2 THEN revision+1 ELSE visible_from END
             WHERE singleton RETURNING revision",
        )
        .bind(Json(&settings))
        .bind(changed)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| Unavailable)?;
        let summary = |v: &Settings, n: i64| {
            json!({
                "revision": n,
                "enabled": v.enabled,
                "request": v.request,
                "response": v.response,
                "retention_days": v.retention_days,
                "max_bytes": v.max_bytes,
                "original_hours": v.original_hours,
                "retain_originals": v.retain_originals,
                "allow_reveal": v.allow_reveal,
                "include_tools": v.include_tools,
                "providers": v.providers,
                "connections": v.connections,
                "services": v.services,
                "rule_count": v.rules.len(),
                "allowlist_count": v.service_allowlists.len(),
            })
        };
        audit.before = Some(summary(&before, revision - 1));
        audit.after = Some(summary(&settings, revision));
        insert_audit_event(&mut *tx, audit)
            .await
            .map_err(|_| Unavailable)?;
        tx.commit().await.map_err(|_| Unavailable)?;
        self.publish(CapturePolicy {
            revision,
            policy: compiled,
            checked: Instant::now(),
        });
        Ok(Versioned { revision, settings })
    }

    fn publish(&self, snapshot: CapturePolicy) {
        self.policy.send_if_modified(|current| {
            if current
                .as_ref()
                .is_some_and(|p| p.revision > snapshot.revision)
            {
                return false;
            }
            *current = Some(snapshot);
            true
        });
    }

    pub async fn refresh(&self) -> GatewayResult<()> {
        let checked = Instant::now();
        let previous = self.policy.borrow().clone();
        let known = previous.as_ref().map(|p| p.revision).unwrap_or_default();
        let (revision, value) = sqlx::query_as::<_, (i64, Option<Json<Settings>>)>(
            "SELECT revision, CASE WHEN revision <> $1 THEN settings END
             FROM request_log_settings WHERE singleton",
        )
        .bind(known)
        .fetch_one(&self.pool)
        .await
        .map_err(unavailable)?;
        let policy = match previous {
            Some(p) if p.revision == revision => p.policy,
            _ => Arc::new(
                value
                    .map(|v| v.0)
                    .unwrap_or_default()
                    .compile()
                    .map_err(|_| GatewayError::InvalidConfiguration)?,
            ),
        };
        self.publish(CapturePolicy {
            revision,
            policy,
            checked,
        });
        Ok(())
    }

    pub async fn run(self, queue: mpsc::Receiver<CaptureJob>) {
        // Keep the two maintenance loops independent. A large expiry backlog
        // must not prevent a policy refresh or stall the capture queue.
        let refresh = async {
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                if self.refresh().await.is_err() {
                    request_log_event(LogEvent::PolicyFailed);
                }
            }
        };
        let cleanup = async {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                if self.prune().await.is_err() {
                    request_log_event(LogEvent::CleanupFailed);
                }
            }
        };
        tokio::select! {
            _ = refresh => {},
            _ = cleanup => {},
            _ = self.drain(queue) => {},
        }
    }

    async fn drain(&self, mut queue: mpsc::Receiver<CaptureJob>) {
        let mut workers = JoinSet::new();
        let mut open = true;
        while open || !workers.is_empty() {
            tokio::select! {
                job = queue.recv(), if open && workers.len() < 2 => {
                    let Some(job) = job else {
                        open = false;
                        continue;
                    };
                    let writer = self.clone();
                    workers.spawn(async move {
                        let value = tokio::task::spawn_blocking(move || job.prepare()).await
                            .map_err(|_| GatewayError::StoreUnavailable)?;
                        writer.record(value).await
                    });
                }
                Some(result) = workers.join_next(), if !workers.is_empty() => {
                    if !matches!(result, Ok(Ok(()))) {
                        request_log_event(LogEvent::WriteFailed);
                    }
                }
            }
        }
    }

    pub async fn record(&self, prepared: Prepared) -> GatewayResult<()> {
        let Prepared {
            id,
            revision,
            effective,
            parts,
            completed_at,
        } = prepared;
        let expires = completed_at + time::Duration::days(effective.retention_days.into());
        let raw_expires = completed_at + time::Duration::hours(effective.original_hours.into());
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        // Serialize with edits. A replica with a stale snapshot may observe
        // bytes, but cannot commit a capture after the policy changed.
        let current: Option<i64> = sqlx::query_scalar(
            "SELECT revision FROM request_log_settings WHERE singleton AND revision=$1 FOR SHARE",
        )
        .bind(revision)
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?;
        if current.is_none() {
            request_log_event(LogEvent::Skipped);
            return Ok(());
        }
        for part in parts {
            if part.state == "unavailable" {
                request_log_event(LogEvent::Unavailable)
            }
            sqlx::query(
                "INSERT INTO request_log_parts
                  (traffic_id,side,revision,format,source_bytes,state,reason,summary,preview,expires_at)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
            )
            .bind(id)
            .bind(part.side.name())
            .bind(revision)
            .bind(part.format)
            .bind(part.bytes)
            .bind(part.state)
            .bind(part.reason)
            .bind(Json(part.summary))
            .bind(part.preview.map(Json))
            .bind(expires)
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
            if let Some(raw) = part.original {
                let binding = Binding {
                    id,
                    side: part.side,
                    revision,
                    expires: raw_expires,
                };
                if let Some((kid, ciphertext)) =
                    self.keys.as_ref().and_then(|k| k.seal(&binding, raw))
                {
                    sqlx::query(
                        "INSERT INTO request_log_originals (traffic_id,side,key_id,ciphertext,expires_at)
                         VALUES ($1,$2,$3,$4,$5)",
                    )
                    .bind(id)
                    .bind(part.side.name())
                    .bind(kid)
                    .bind(ciphertext)
                    .bind(raw_expires)
                    .execute(&mut *tx)
                    .await
                    .map_err(unavailable)?;
                } else {
                    request_log_event(LogEvent::EncryptionFailed)
                }
            }
        }
        tx.commit().await.map_err(unavailable)?;
        request_log_event(LogEvent::Stored);
        Ok(())
    }

    /// Reads independently enforce expiry even during maintenance outages.
    /// Each replica takes disjoint bounded batches without blocking live reads.
    pub async fn prune(&self) -> GatewayResult<()> {
        for _ in 0..32 {
            let raw = sqlx::query(
                "DELETE FROM request_log_originals WHERE ctid IN
                 (SELECT ctid FROM request_log_originals WHERE expires_at<=now()
                  ORDER BY expires_at LIMIT 500 FOR UPDATE SKIP LOCKED)",
            )
            .execute(&self.pool)
            .await
            .map_err(unavailable)?
            .rows_affected();
            let preview = sqlx::query(
                "UPDATE request_log_parts SET state='expired',preview=NULL,summary=NULL WHERE ctid IN
                 (SELECT ctid FROM request_log_parts WHERE preview IS NOT NULL AND expires_at<=now()
                  ORDER BY expires_at LIMIT 500 FOR UPDATE SKIP LOCKED)",
            )
            .execute(&self.pool)
            .await
            .map_err(unavailable)?
            .rows_affected();
            if raw < 500 && preview < 500 {
                break;
            }
        }
        Ok(())
    }
}
