use super::*;
use chrono::NaiveDate;
use futures_util::{stream, StreamExt};
use gateway_core::{
    observability::{CustomerUsageFilter, CustomerUsageRow},
    usage::valid_customer_id,
};
use std::fmt::Write as _;
use tokio::sync::Semaphore;
use uuid::Uuid;

const PAGE_SIZE: i64 = 50;
const EXPORT_BATCH: i64 = 100;
const CSV_HEADER: &str = "source,project_id,key_id,customer_id,requests,total_tokens,recorded_cost_usd,requests_with_cost,start_date,end_date\n";
static EXPORTS: Semaphore = Semaphore::const_new(2);

#[derive(Deserialize)]
pub(super) struct CustomerQuery {
    project_id: Option<Uuid>,
    key_id: Option<Uuid>,
    start_date: Option<String>,
    end_date: Option<String>,
    customer_id: Option<String>,
    after: Option<String>,
}

impl CustomerQuery {
    fn dates(&self) -> GatewayResult<(NaiveDate, NaiveDate)> {
        if self.project_id.is_none() && self.key_id.is_none()
            || [&self.customer_id, &self.after]
                .into_iter()
                .flatten()
                .any(|value| !valid_customer_id(value))
        {
            return Err(GatewayError::InvalidUsageQuery);
        }
        litellm_spend::customer_dates(self.start_date.as_deref(), self.end_date.as_deref())
    }

    async fn filter(
        &self,
        store: &dyn GatewayData,
        start: NaiveDate,
        end: NaiveDate,
    ) -> GatewayResult<CustomerUsageFilter> {
        let project_id = match (self.project_id, self.key_id) {
            (None, Some(key_id)) => {
                store
                    .get_admin_key(key_id)
                    .await?
                    .ok_or(GatewayError::InvalidUsageQuery)?
                    .project_id
            }
            (project_id, _) => project_id,
        };
        Ok(CustomerUsageFilter {
            project_id,
            key_id: self.key_id,
            from: start.and_hms_opt(0, 0, 0).unwrap().and_utc(),
            to: end
                .succ_opt()
                .ok_or(GatewayError::InvalidUsageQuery)?
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc(),
            customer_id: self.customer_id.clone(),
        })
    }
}

#[derive(Serialize)]
struct CustomerPage {
    source: &'static str,
    customers: Vec<CustomerUsageRow>,
    next_after: Option<String>,
}

pub(super) async fn page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CustomerQuery>,
) -> Response {
    usage_read_query(headers, &state, |store| async move {
        let (start, end) = query.dates()?;
        let filter = query.filter(store.as_ref(), start, end).await?;
        let mut customers = store
            .customer_usage_page(&filter, query.after.as_deref(), PAGE_SIZE + 1, None)
            .await?;
        let has_more = customers.len() > PAGE_SIZE as usize;
        customers.truncate(PAGE_SIZE as usize);
        let next_after = customers
            .last()
            .filter(|_| has_more)
            .map(|row| row.customer_id.clone());
        Ok(CustomerPage {
            source: "gateway",
            customers,
            next_after,
        })
    })
    .await
}

pub(super) async fn sources(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key_id): Path<Uuid>,
) -> Response {
    usage_read_query(headers, &state, |store| {
        let state = state.clone();
        async move {
            let Some(key) = store.get_admin_key(key_id).await? else {
                return Ok(JsonSource { litellm: false });
            };
            let litellm = if store
                .litellm_credential_mapping_for_context(key_id, key.project_id)
                .await?
                .is_some()
            {
                match resolve_litellm_ui_upstream(&state).await {
                    Ok(_) => true,
                    Err(GatewayError::InvalidConfiguration) => false,
                    Err(error) => return Err(error),
                }
            } else {
                false
            };
            Ok(JsonSource { litellm })
        }
    })
    .await
}

#[derive(Serialize)]
struct JsonSource {
    litellm: bool,
}

pub(super) async fn export(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CustomerQuery>,
) -> Response {
    if let Err(response) = require_admin_scope(&state, &headers, SCOPE_USAGE_EXPORT).await {
        return response;
    }
    match export_response(state.store, query).await {
        Ok(response) => response,
        Err(error) => error_response(&headers, error),
    }
}

async fn export_response(
    store: Arc<dyn GatewayData>,
    query: CustomerQuery,
) -> GatewayResult<Response> {
    let (start, end) = query.dates()?;
    if query.after.is_some() {
        return Err(GatewayError::InvalidUsageQuery);
    }
    let permit = EXPORTS
        .try_acquire()
        .map_err(|_| GatewayError::GatewayOverloaded)?;
    let (filter, snapshot, first_rows) = usage_analytics(async {
        let filter = query.filter(store.as_ref(), start, end).await?;
        let snapshot = store.customer_usage_snapshot().await?;
        let rows = store
            .customer_usage_page(&filter, None, EXPORT_BATCH, Some(&snapshot))
            .await?;
        Ok((filter, snapshot, rows))
    })
    .await?;
    let first = csv_rows(&first_rows, &filter, start, end);
    let rows = stream::try_unfold(
        (store, filter, snapshot, export_cursor(&first_rows), permit),
        move |(store, filter, snapshot, cursor, permit)| async move {
            let Some(cursor) = cursor else {
                return Ok::<_, std::io::Error>(None);
            };
            let rows = usage_analytics(store.customer_usage_page(
                &filter,
                Some(&cursor),
                EXPORT_BATCH,
                Some(&snapshot),
            ))
            .await
            .map_err(|_| std::io::Error::other("Customer usage export unavailable"))?;
            if rows.is_empty() {
                return Ok(None);
            }
            let chunk = Bytes::from(csv_rows(&rows, &filter, start, end));
            Ok(Some((
                chunk,
                (store, filter, snapshot, export_cursor(&rows), permit),
            )))
        },
    );
    let body =
        stream::once(async move { Ok(Bytes::from(format!("{CSV_HEADER}{first}"))) }).chain(rows);
    Ok((
        [
            ("content-type", "text/csv; charset=utf-8"),
            (
                "content-disposition",
                "attachment; filename=relayna-customer-usage.csv",
            ),
            ("cache-control", "no-store"),
        ],
        Body::from_stream(body),
    )
        .into_response())
}

fn export_cursor(rows: &[CustomerUsageRow]) -> Option<String> {
    rows.last()
        .filter(|_| rows.len() == EXPORT_BATCH as usize)
        .map(|row| row.customer_id.clone())
}

fn csv_rows(
    rows: &[CustomerUsageRow],
    filter: &CustomerUsageFilter,
    start: NaiveDate,
    end: NaiveDate,
) -> String {
    let project = filter
        .project_id
        .map(|value| value.to_string())
        .unwrap_or_default();
    let key = filter
        .key_id
        .map(|value| value.to_string())
        .unwrap_or_default();
    let mut csv = String::new();
    for row in rows {
        let tokens = row
            .total_tokens
            .map(|value| value.to_string())
            .unwrap_or_default();
        let cost = row
            .recorded_cost_usd
            .map(|value| value.to_string())
            .unwrap_or_default();
        let id = csv_escape(row.customer_id.clone());
        let _ = writeln!(
            csv,
            "gateway,{project},{key},{id},{},{tokens},{cost},{},{start},{end}",
            row.requests, row.requests_with_cost
        );
    }
    csv
}
