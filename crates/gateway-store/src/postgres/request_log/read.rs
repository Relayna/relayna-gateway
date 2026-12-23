use super::*;
use gateway_core::PORTAL_ROLE_ADMIN;

#[derive(Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Incident,
    Support,
    RedactionReview,
}

#[derive(Serialize)]
pub struct Content {
    pub side: Side,
    pub state: String,
    pub reason: Option<String>,
    pub format: String,
    pub source_bytes: i64,
    pub summary: Option<Value>,
    pub value: Option<Value>,
    pub expires_at: Option<Timestamp>,
    pub can_reveal: bool,
}

#[derive(sqlx::FromRow)]
struct Metadata {
    project_id: Option<Uuid>,
    service: Option<String>,
    provider: String,
    connection_id: Option<Uuid>,
    revision: i64,
    state: String,
    reason: Option<String>,
    format: String,
    source_bytes: i64,
    expires_at: Timestamp,
    expired: bool,
    key_id: Option<String>,
    original_expires: Option<Timestamp>,
}

impl RequestLogs {
    /// Commit the access decision before releasing any content. A failed
    /// audit write or commit drops the result, including successful decryptions.
    pub async fn content(
        &self,
        id: Uuid,
        side: Side,
        reason: Option<Reason>,
        mut audit: AuditEventCreate,
    ) -> GatewayResult<Content> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let mut context = json!({"side":side, "reason":reason});
        let outcome = self
            .read_part(
                &mut tx,
                id,
                side,
                reason.is_some(),
                audit.actor_member_id,
                &mut context,
            )
            .await;
        context["result"] = json!(match &outcome {
            Ok(c) if c.value.is_some() => "granted",
            Ok(_) => "unavailable",
            Err(GatewayError::StoreUnavailable) => "failed",
            Err(_) => "denied",
        });
        audit.after = Some(context);
        insert_audit_event(&mut *tx, audit).await?;
        tx.commit().await.map_err(unavailable)?;
        // An audit write may have waited for a database lock.
        if outcome.as_ref().is_ok_and(|part| {
            part.expires_at
                .is_some_and(|until| until <= Timestamp::now())
        }) {
            return Err(GatewayError::MissingUsageEvent);
        }
        outcome
    }

    async fn read_part(
        &self,
        db: &mut sqlx::PgConnection,
        id: Uuid,
        side: Side,
        reveal: bool,
        member: Option<Uuid>,
        context: &mut Value,
    ) -> GatewayResult<Content> {
        let human = self.can_reveal(member);
        if reveal {
            if !human {
                return Err(GatewayError::InsufficientOperatorScope);
            }
            // A membership edit or a policy change cannot race the decision.
            sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM portal_members
                 WHERE id=$1 AND status='active' AND $2=ANY(roles) FOR SHARE",
            )
            .bind(member)
            .bind(PORTAL_ROLE_ADMIN)
            .fetch_optional(&mut *db)
            .await
            .map_err(unavailable)?
            .ok_or(GatewayError::InsufficientOperatorScope)?;
        }
        let (floor, saved) = sqlx::query_as::<_, (i64, Option<Json<Settings>>)>(
            "SELECT visible_from,settings FROM request_log_settings WHERE singleton FOR SHARE",
        )
        .fetch_one(&mut *db)
        .await
        .map_err(unavailable)?;
        let settings = saved.map(|s| s.0).unwrap_or_default();
        let row = sqlx::query_as::<_, Metadata>(
            "SELECT t.project_id,t.service,
                    COALESCE(t.record->>'provider_kind', t.record->>'provider','') AS provider,
                    (t.record->>'connection_id')::uuid AS connection_id,
                    p.revision,p.state,p.reason,p.format,p.source_bytes,p.expires_at,
                    p.expires_at <= clock_timestamp() AS expired,
                    o.key_id, o.expires_at AS original_expires
             FROM request_traffic t
             JOIN request_log_parts p ON p.traffic_id=t.id
             LEFT JOIN request_log_originals o ON o.traffic_id=p.traffic_id
                AND o.side=p.side AND o.expires_at > clock_timestamp()
             WHERE t.id=$1 AND p.side=$2",
        )
        .bind(id)
        .bind(side.name())
        .fetch_optional(&mut *db)
        .await
        .map_err(unavailable)?
        .ok_or(GatewayError::MissingUsageEvent)?;

        context["project_id"] = json!(row.project_id);
        context["provider"] = json!(row.provider);
        context["service"] = json!(row.service);
        context["revision"] = json!(row.revision);
        let limits = settings.effective(&row.provider, row.connection_id, row.service.as_deref());
        let mut part = Content {
            side,
            state: row.state,
            reason: row.reason,
            format: row.format,
            source_bytes: row.source_bytes,
            summary: None,
            value: None,
            expires_at: None,
            can_reveal: false,
        };
        if row.revision < floor || !limits.allows(side) {
            part.state = "disabled".into();
            part.reason = None;
        } else if row.expired && matches!(part.state.as_str(), "redacted" | "partial") {
            part.state = "expired".into();
            part.reason = None;
        }
        if !matches!(part.state.as_str(), "redacted" | "partial") {
            return if reveal {
                Err(GatewayError::MissingUsageEvent)
            } else {
                Ok(part)
            };
        }
        let key = self
            .keys
            .as_ref()
            .zip(row.key_id.as_deref())
            .filter(|(keys, kid)| human && limits.allow_reveal && keys.contains(kid));

        // Only the selected representation is fetched, after authorization.
        if reveal {
            let ((keys, kid), expires) = key
                .zip(row.original_expires)
                .ok_or(GatewayError::MissingUsageEvent)?;
            let ciphertext = sqlx::query_scalar::<_, Vec<u8>>(
                "SELECT ciphertext FROM request_log_originals
                 WHERE traffic_id=$1 AND side=$2 AND expires_at>clock_timestamp() AND key_id=$3",
            )
            .bind(id)
            .bind(side.name())
            .bind(kid)
            .fetch_optional(db)
            .await
            .map_err(unavailable)?
            .ok_or(GatewayError::MissingUsageEvent)?;
            let binding = Binding {
                id,
                side,
                revision: row.revision,
                expires,
            };
            let value = keys.open(kid, &binding, ciphertext).ok_or_else(|| {
                request_log_event(LogEvent::EncryptionFailed);
                GatewayError::StoreUnavailable
            })?;
            part.value = Some(value);
            part.state = "revealed".into();
            part.expires_at = Some(expires);
        } else {
            let (preview, summary) = sqlx::query_as::<_, (Json<Value>, Option<Json<Value>>)>(
                "SELECT preview,summary FROM request_log_parts
                 WHERE traffic_id=$1 AND side=$2
                   AND expires_at>clock_timestamp() AND preview IS NOT NULL",
            )
            .bind(id)
            .bind(side.name())
            .fetch_optional(db)
            .await
            .map_err(unavailable)?
            .ok_or(GatewayError::MissingUsageEvent)?;
            part.value = Some(preview.0);
            part.summary = summary.map(|v| v.0);
            part.can_reveal = key.is_some();
            part.expires_at = Some(row.expires_at);
        }
        Ok(part)
    }
}
