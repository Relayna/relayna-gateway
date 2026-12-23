//! Bounded, metadata-only queries. Group totals cover the entire filtered
//! interval. Project and virtual-key grouping uses immutable IDs, not labels.
use super::*;
use gateway_core::request_log::Side;
use sqlx::{Postgres, QueryBuilder};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    Project,
    Key,
    Provider,
    Connection,
    Service,
    Model,
    Kind,
    Outcome,
    Http,
    Status,
    Latency,
    Content,
}
impl Dimension {
    fn column(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Key => "key",
            Self::Provider => "provider",
            Self::Connection => "connection",
            Self::Service => "service",
            Self::Model => "model",
            Self::Kind => "kind",
            Self::Outcome => "outcome",
            Self::Http => "http",
            Self::Status => "status",
            Self::Latency => "latency",
            Self::Content => "content",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Project => "project_label",
            Self::Key => "key_label",
            Self::Connection => "connection_label",
            _ => self.column(),
        }
    }
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Order {
    #[default]
    Newest,
    Oldest,
    Slowest,
    Failures,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogQuery {
    from: Timestamp,
    to: Timestamp,
    project_id: Option<Uuid>,
    #[serde(default)]
    search: String,
    #[serde(default)]
    filters: BTreeMap<Dimension, Vec<String>>,
    #[serde(default)]
    group_by: Vec<Dimension>,
    #[serde(default)]
    order: Order,
    #[serde(default)]
    offset: u32,
    facet: Option<Dimension>,
    #[serde(default)]
    find: String,
}

const PAGE_SIZE: u32 = 100;
#[derive(Serialize)]
pub struct LogPage {
    pub rows: Vec<Value>,
    pub total: i64,
    pub failures: i64,
    pub page_size: u32,
    pub can_read: bool,
    pub can_reveal: bool,
}

impl LogQuery {
    fn validate(&self, can_read: bool) -> GatewayResult<()> {
        let restricted = |d: &Dimension| *d == Dimension::Content && !can_read;
        if self.from >= self.to
            || self.to - self.from > time::Duration::days(7)
            || self.group_by.len() > 2
            || self.group_by.windows(2).any(|v| v[0] == v[1])
            || self.search.len() > 128
            || self.find.len() > 128
            || self
                .filters
                .values()
                .any(|values| values.len() > 64 || values.iter().any(|s| s.len() > 256))
            || self
                .filters
                .keys()
                .chain(self.group_by.iter())
                .chain(self.facet.iter())
                .any(restricted)
        {
            return Err(GatewayError::InvalidUsageQuery);
        }
        Ok(())
    }
}

const BASE: &str = "WITH candidates AS (
    SELECT t.id,t.completed_at,t.request_id,t.failed,
    coalesce(t.project_id::text,'') AS project,coalesce(p.name,'Unassigned') AS project_label,
    coalesce(t.key_id::text,'') AS key,
    coalesce(k.name,CASE WHEN t.key_id IS NOT NULL THEN 'Key · '||right(t.key_id::text,8) ELSE 'No key' END) AS key_label,
    coalesce(t.service,'') AS service,coalesce(t.record->>'provider_kind',t.record->>'provider','') AS provider,
    coalesce(t.record->>'connection_id','') AS connection,coalesce(c.name,'') AS connection_label,
    coalesce(t.record#>>'{usage,model}','') AS model,
    CASE WHEN t.service IS NOT NULL THEN 'service' WHEN t.record->>'provider' IS NOT NULL THEN 'llm' ELSE 'unknown' END AS kind,
    CASE WHEN t.record#>>'{diagnostics,outcome}'='stream_interrupted' THEN 'interrupted'
         WHEN t.failed AND t.record#>>'{diagnostics,failure_source}'='gateway'
             AND t.record#>>'{diagnostics,upstream_status}' IS NULL THEN 'blocked'
         WHEN t.failed THEN 'failed' ELSE 'succeeded' END AS outcome,
    coalesce(t.client_status::text,'') AS status,coalesce((t.client_status/100)::text||'xx','') AS http,
    (t.record->>'elapsed_ms')::bigint AS duration,
    CASE WHEN (t.record->>'elapsed_ms')::bigint<500 THEN 'fast'
         WHEN (t.record->>'elapsed_ms')::bigint<2000 THEN 'normal'
         WHEN t.record->>'elapsed_ms' IS NULL THEN '' ELSE 'slow' END AS latency,
    t.record->>'endpoint' AS endpoint, t.record->>'method' AS method, t.protocol, ";

const CONTENT: &str = "a.state AS request_state, b.state AS response_state,
    CASE WHEN a.state NOT IN ('expired','disabled') THEN rq.reason END AS request_reason,
    CASE WHEN b.state NOT IN ('expired','disabled') THEN rs.reason END AS response_reason,
    CASE WHEN 'partial' IN (a.state,b.state) THEN 'partial'
         WHEN 'redacted' IN (a.state,b.state) THEN 'redacted'
         WHEN 'unavailable' IN (a.state,b.state) THEN 'unavailable'
         WHEN 'expired' IN (a.state,b.state) THEN 'expired'
         WHEN 'disabled' IN (a.state,b.state) THEN 'disabled'
         ELSE 'not_captured' END AS content ";
const JOINS: &str = " FROM request_traffic t
    LEFT JOIN projects p ON p.id=t.project_id
    LEFT JOIN api_keys k ON k.id=t.key_id AND k.project_id=t.project_id
    LEFT JOIN provider_configs c ON c.id=(t.record->>'connection_id')::uuid ";
const PARTS: &str = " CROSS JOIN request_log_settings cfg
    LEFT JOIN request_log_parts rq ON rq.traffic_id=t.id AND rq.side='request'
    LEFT JOIN request_log_parts rs ON rs.traffic_id=t.id AND rs.side='response' ";

// Keep the facet, badge and inspector in agreement after an administrator
// changes a scope. For older revisions only, mirror Settings::effective.
// LEAST ignores NULL (inherit), and a single explicit false wins. Access is
// independently re-checked in the audited transaction before any content read.
fn availability(side: Side) -> String {
    let (part, alias) = match side {
        Side::Request => ("rq", "a"),
        Side::Response => ("rs", "b"),
    };
    let name = side.name();
    format!("CROSS JOIN LATERAL (SELECT CASE
       WHEN {part}.revision IS NULL THEN 'not_captured'
       WHEN {part}.revision < cfg.visible_from THEN 'disabled'
       WHEN {part}.revision <> cfg.revision AND (
         NOT (cfg.settings->>'enabled')::boolean OR NOT COALESCE(LEAST(
           (cfg.settings #>> ARRAY['providers',COALESCE(t.record->>'provider_kind', t.record->>'provider'),'{name}'])::boolean,
           (cfg.settings #>> ARRAY['connections',t.record->>'connection_id','{name}'])::boolean,
           (cfg.settings #>> ARRAY['services',t.service,'{name}'])::boolean),
           (cfg.settings->>'{name}')::boolean, true)) THEN 'disabled'
       WHEN {part}.expires_at <= now() AND {part}.state IN ('partial','redacted') THEN 'expired'
       ELSE {part}.state END AS state OFFSET 0) {alias} ")
}

impl RequestLogs {
    pub async fn search(
        &self,
        q: LogQuery,
        can_read: bool,
        can_reveal: bool,
    ) -> GatewayResult<LogPage> {
        q.validate(can_read)?;
        let mut sql = QueryBuilder::<Postgres>::new(BASE);
        if can_read {
            sql.push(CONTENT)
                .push(JOINS)
                .push(PARTS)
                .push(availability(Side::Request))
                .push(availability(Side::Response));
        } else {
            sql.push(
                "'restricted' AS content,'restricted' AS request_state,'restricted' AS response_state,
                 NULL::text AS request_reason, NULL::text AS response_reason ",
            )
            .push(JOINS);
        }
        sql.push(" WHERE t.completed_at>=")
            .push_bind(q.from)
            .push(" AND t.completed_at<=")
            .push_bind(q.to);
        if let Some(id) = q.project_id {
            sql.push(" AND t.project_id=").push_bind(id);
        }
        sql.push("), filtered AS (SELECT * FROM candidates WHERE true");
        if !q.search.trim().is_empty() {
            sql.push(
                " AND strpos(lower(concat_ws(' ',id,request_id,project,project_label,key,key_label,
                   service,provider,connection,connection_label,model,endpoint,status)),lower(",
            )
            .push_bind(q.search.trim())
            .push("))>0");
        }
        for (&d, values) in &q.filters {
            if Some(d) == q.facet || values.is_empty() {
                continue;
            }
            sql.push(" AND ")
                .push(d.column())
                .push("=ANY(")
                .push_bind(values)
                .push(")");
        }
        sql.push(")");
        if let Some(dim) = q.facet {
            sql.push(", options AS (SELECT ")
                .push(dim.column())
                .push(" AS value, max(")
                .push(dim.label())
                .push(") AS label, count(*) AS count FROM filtered");
            if !q.find.trim().is_empty() {
                sql.push(" WHERE strpos(lower(concat_ws(' ',")
                    .push(dim.column())
                    .push(",")
                    .push(dim.label())
                    .push(")),lower(")
                    .push_bind(q.find.trim())
                    .push("))>0");
            }
            sql.push(
                " GROUP BY 1)
                 SELECT to_jsonb(options),count(*) OVER (),0::bigint
                 FROM options ORDER BY count DESC,value LIMIT 100",
            );
        } else {
            sql.push(
                ", page AS MATERIALIZED (SELECT filtered.*,count(*) OVER () AS total_count,
                   count(*) FILTER(WHERE failed) OVER () AS failed_count",
            );
            for level in 0..q.group_by.len() {
                let partition = q.group_by[..=level]
                    .iter()
                    .map(|d| d.column())
                    .collect::<Vec<_>>()
                    .join(",");
                sql.push(format!(
                    ",count(*) OVER (PARTITION BY {partition}) AS group_{level},
                      count(*) FILTER(WHERE failed) OVER (PARTITION BY {partition}) AS failures_{level}",
                ));
            }
            // The sort expression is assembled solely from enum constants.
            let mut order = q.group_by.iter().map(|d| d.column()).collect::<Vec<_>>();
            order.push(match q.order {
                Order::Newest => "completed_at DESC,id DESC",
                Order::Oldest => "completed_at,id",
                Order::Slowest => "duration DESC NULLS LAST,completed_at DESC,id DESC",
                Order::Failures => "failed DESC,completed_at DESC,id DESC",
            });
            let order = order.join(",");
            sql.push(" FROM filtered ORDER BY ")
                .push(&order)
                .push(" LIMIT ")
                .push_bind(i64::from(PAGE_SIZE))
                .push(" OFFSET ")
                .push_bind(i64::from(q.offset));
            // Materialize only the requested page before fetching the timing
            // and cost projection. No body, auth or debug bundle is selected.
            sql.push(
                ") SELECT (to_jsonb(page)-'total_count'-'failed_count') || jsonb_build_object(
                'usage',detail.record->'usage','streaming',detail.record->'streaming',
                'timings',CASE WHEN jsonb_typeof(detail.record->'upstream_timings')='array'
                    THEN detail.record->'upstream_timings' ELSE '[]'::jsonb END,
                'attempts',detail.record->'attempts',
                'failure_code',detail.record#>'{diagnostics,failure_code}',
                'failure_stage',detail.record#>'{diagnostics,failure_stage}',
                'failure_source',detail.record#>'{diagnostics,failure_source}',
                'upstream_status',detail.record#>'{diagnostics,upstream_status}',
                'routing_mode',detail.record#>'{diagnostics,routing_mode}'),
                total_count,failed_count
                FROM page CROSS JOIN LATERAL
                   (SELECT record FROM request_traffic WHERE id=page.id) detail ORDER BY ",
            )
            .push(&order);
        }
        let result = sql
            .build_query_as::<(Json<Value>, i64, i64)>()
            .persistent(false)
            .fetch_all(&self.read_pool)
            .await
            .map_err(unavailable)?;
        let (total, failures) = result.first().map(|r| (r.1, r.2)).unwrap_or_default();
        Ok(LogPage {
            rows: result.into_iter().map(|(Json(row), _, _)| row).collect(),
            total,
            failures,
            page_size: PAGE_SIZE,
            can_read,
            can_reveal,
        })
    }
}
