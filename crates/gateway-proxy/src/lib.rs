mod accessa_transport;
pub mod body_admission;
pub mod body_rewrite;
mod foundry;
pub mod pingora_plane;
mod request_timing;
mod task_api;

pub use foundry::{verify_foundry_connection, FoundryConnectionCheck};

pub use body_admission::{
    BodyAdmissionController, BodyAdmissionLease, BodyWaitPolicy, SizeAwareBodyPolicy,
    DEFAULT_MAX_BUFFERED_REQUESTS, DEFAULT_MAX_INFLIGHT_BUFFER_BYTES,
};
pub use body_rewrite::{
    prepare_http1_rewritten_response_headers, prepare_rewritten_request_headers,
    prepare_rewritten_response_headers, BodyRewriteOutcome, BoundedBodyRewriter,
};
pub use pingora_plane::{
    InferenceUpstreams, PingoraLiteLlmConfig, PingoraUpstreamConfig, RelaynaPingoraProxy,
};

#[cfg(test)]
mod tests {
    #[test]
    fn pingora_date_header_is_current_imf_fixdate() {
        use pingora_core::protocols::http::date::get_cached_date;
        use std::time::{SystemTime, UNIX_EPOCH};

        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let header = get_cached_date();
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let date = header.to_str().unwrap();
        assert_eq!(date.len(), 29);
        assert!(date.ends_with(" GMT"));
        let instant = httpdate::parse_http_date(date).unwrap();
        assert!((before..=after).contains(&instant.duration_since(UNIX_EPOCH).unwrap().as_secs()));
    }
}
