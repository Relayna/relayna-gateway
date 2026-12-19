use crate::GatewayResult;
use async_trait::async_trait;
use gateway_time::Timestamp;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitDecision {
    Allowed {
        count: i64,
    },
    Exceeded {
        count: i64,
        retry_after_seconds: Option<u64>,
    },
}

#[async_trait]
pub trait RateLimitStore: Send + Sync {
    async fn check_request_rate_limit(
        &self,
        key_id: Uuid,
        rpm_limit: Option<i32>,
        now: Timestamp,
    ) -> GatewayResult<RateLimitDecision>;

    async fn check_token_rate_limit(
        &self,
        key_id: Uuid,
        tpm_limit: Option<i32>,
        estimated_tokens: i64,
        now: Timestamp,
    ) -> GatewayResult<RateLimitDecision>;
}

#[async_trait]
impl<T> RateLimitStore for std::sync::Arc<T>
where
    T: RateLimitStore + ?Sized,
{
    async fn check_request_rate_limit(
        &self,
        key_id: Uuid,
        rpm_limit: Option<i32>,
        now: Timestamp,
    ) -> GatewayResult<RateLimitDecision> {
        (**self)
            .check_request_rate_limit(key_id, rpm_limit, now)
            .await
    }

    async fn check_token_rate_limit(
        &self,
        key_id: Uuid,
        tpm_limit: Option<i32>,
        estimated_tokens: i64,
        now: Timestamp,
    ) -> GatewayResult<RateLimitDecision> {
        (**self)
            .check_token_rate_limit(key_id, tpm_limit, estimated_tokens, now)
            .await
    }
}

pub fn request_rate_limit_key(key_id: Uuid, now: Timestamp) -> String {
    format!(
        "rl:req:{key_id}:{}",
        now.utc()
            .format(time::macros::format_description!(
                "[year][month][day][hour][minute]"
            ))
            .unwrap()
    )
}

pub fn token_rate_limit_key(key_id: Uuid, now: Timestamp) -> String {
    format!(
        "rl:tpm:{key_id}:{}",
        now.utc()
            .format(time::macros::format_description!(
                "[year][month][day][hour][minute]"
            ))
            .unwrap()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_rpm_counter_key() {
        let key_id = Uuid::parse_str("018f8d31-86a7-7c48-8f36-4d1fa4d99101").expect("uuid");
        let now = "2026-05-09T14:03:02Z".parse::<Timestamp>().expect("time");

        assert_eq!(
            request_rate_limit_key(key_id, now),
            "rl:req:018f8d31-86a7-7c48-8f36-4d1fa4d99101:202605091403"
        );
    }

    #[test]
    fn builds_tpm_counter_key() {
        let key_id = Uuid::parse_str("018f8d31-86a7-7c48-8f36-4d1fa4d99101").expect("uuid");
        let now = "2026-05-09T14:03:02Z".parse::<Timestamp>().expect("time");

        assert_eq!(
            token_rate_limit_key(key_id, now),
            "rl:tpm:018f8d31-86a7-7c48-8f36-4d1fa4d99101:202605091403"
        );
    }
}
