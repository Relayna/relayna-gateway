use bytes::Bytes;
use gateway_core::{GatewayError, GatewayResult};
use pingora_http::{RequestHeader, ResponseHeader};

/// Bound serialization growth before allocating rewritten output. The body
/// budget still checks final serialized length; the separate working-set budget
/// covers this temporary output alongside the input/JSON workspace estimate.
pub(crate) fn serialize_with_admission<T: serde::Serialize>(
    value: &T,
    maximum: usize,
    mut lease: Option<&mut crate::BodyAdmissionLease>,
    too_large: GatewayError,
) -> GatewayResult<Vec<u8>> {
    if let Some(lease) = lease.as_mut() {
        lease.begin_processing()?;
    }
    struct Writer<'a> {
        bytes: Vec<u8>,
        maximum: usize,
        lease: Option<&'a mut crate::BodyAdmissionLease>,
        error: Option<GatewayError>,
        too_large: GatewayError,
    }
    impl std::io::Write for Writer<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let result = (|| {
                let length = self
                    .bytes
                    .len()
                    .checked_add(bytes.len())
                    .filter(|length| *length <= self.maximum)
                    .ok_or_else(|| self.too_large.clone())?;
                if length > self.bytes.capacity() {
                    let capacity = self
                        .bytes
                        .capacity()
                        .saturating_mul(2)
                        .max(length)
                        .min(self.maximum);
                    if let Some(lease) = self.lease.as_mut() {
                        lease.prepare_rewrite(capacity)?;
                    }
                    self.bytes
                        .try_reserve_exact(capacity - self.bytes.len())
                        .map_err(|_| GatewayError::GatewayOverloaded)?;
                    if let Some(lease) = self.lease.as_mut() {
                        lease.prepare_rewrite(self.bytes.capacity())?;
                    }
                }
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            })();
            result.map_err(|error| {
                self.error = Some(error);
                std::io::Error::other("rewritten body capacity unavailable")
            })
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Writer {
        bytes: Vec::new(),
        maximum,
        lease,
        error: None,
        too_large,
    };
    serde_json::to_writer(&mut writer, value).map_err(|_| {
        writer
            .error
            .take()
            .unwrap_or(GatewayError::InvalidGuardrailRequest)
    })?;
    Ok(writer.bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyRewriteOutcome {
    Suppressed,
    Emitted,
}

#[derive(Debug, Clone)]
pub struct BoundedBodyRewriter {
    max_bytes: usize,
    allocation_hint: usize,
    expected_length: Option<usize>,
    buffer: Vec<u8>,
}

impl BoundedBodyRewriter {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            allocation_hint: max_bytes,
            expected_length: None,
            buffer: Vec::new(),
        }
    }

    pub(crate) fn with_expected_length(mut self, expected_length: Option<usize>) -> Self {
        self.expected_length = expected_length.map(|length| length.min(self.max_bytes));
        self.allocation_hint = expected_length
            .unwrap_or(self.max_bytes)
            .min(self.max_bytes);
        self
    }

    pub fn buffered_len(&self) -> usize {
        self.buffer.len()
    }

    pub(crate) fn expected_length(&self) -> Option<usize> {
        self.expected_length
    }

    pub(crate) fn capacity(&self) -> usize {
        self.buffer.capacity()
    }

    pub(crate) fn next_capacity(&self, additional_bytes: usize) -> GatewayResult<usize> {
        let length = self
            .buffer
            .len()
            .checked_add(additional_bytes)
            .filter(|length| *length <= self.max_bytes)
            .ok_or(GatewayError::RequestBodyTooLarge)?;
        if length <= self.buffer.capacity() {
            return Ok(self.buffer.capacity());
        }
        let hint = if length > self.allocation_hint {
            self.max_bytes
        } else {
            self.allocation_hint
        };
        Ok(self
            .buffer
            .capacity()
            .saturating_mul(2)
            .max(length)
            .min(hint))
    }

    pub fn append_chunk(&mut self, body: Option<&Bytes>) -> GatewayResult<()> {
        if let Some(chunk) = body {
            let capacity = self.next_capacity(chunk.len())?;
            let next_len = self.buffer.len().saturating_add(chunk.len());
            if next_len > self.max_bytes {
                return Err(GatewayError::RequestBodyTooLarge);
            }
            // Content-Length guides allocation only: an underestimated hint
            // must not replace the actual-byte limit or cause tiny reallocations.
            if next_len > self.allocation_hint {
                self.allocation_hint = self.max_bytes;
            }
            if next_len > self.buffer.capacity() {
                self.buffer
                    .try_reserve_exact(capacity - self.buffer.len())
                    .map_err(|_| GatewayError::GatewayOverloaded)?;
            }
            self.buffer.extend_from_slice(chunk);
        }
        Ok(())
    }

    pub fn take_buffer(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buffer)
    }

    /// Finish a buffered response without copying the complete body. Even when
    /// the entire response arrives at once, enforce the same actual-byte limit.
    pub(crate) fn finish_with_chunk(&mut self, chunk: Option<Bytes>) -> GatewayResult<Bytes> {
        if self.buffer.is_empty() {
            let chunk = chunk.unwrap_or_default();
            self.next_capacity(chunk.len())?;
            return Ok(chunk);
        }
        self.append_chunk(chunk.as_ref())?;
        Ok(Bytes::from(self.take_buffer()))
    }

    pub fn preview_with_chunk(&self, body: Option<&Bytes>) -> GatewayResult<Vec<u8>> {
        let chunk_len = body.map(Bytes::len).unwrap_or(0);
        let next_len = self.buffer.len().saturating_add(chunk_len);
        if next_len > self.max_bytes {
            return Err(GatewayError::RequestBodyTooLarge);
        }
        let mut preview = Vec::with_capacity(next_len);
        preview.extend_from_slice(&self.buffer);
        if let Some(chunk) = body {
            preview.extend_from_slice(chunk);
        }
        Ok(preview)
    }

    pub fn filter_chunk<F>(
        &mut self,
        body: &mut Option<Bytes>,
        end_of_stream: bool,
        rewrite: F,
    ) -> GatewayResult<BodyRewriteOutcome>
    where
        F: FnOnce(&[u8]) -> GatewayResult<Vec<u8>>,
    {
        self.append_chunk(body.as_ref())?;

        if end_of_stream {
            let rewritten = rewrite(&self.buffer)?;
            *body = Some(Bytes::from(rewritten));
            self.buffer = Vec::new();
            return Ok(BodyRewriteOutcome::Emitted);
        }

        // Pingora treats `None` as upstream end-of-body. Suppress by emitting
        // an empty chunk instead so callers can continue collecting later chunks.
        *body = Some(Bytes::new());
        Ok(BodyRewriteOutcome::Suppressed)
    }
}

pub fn prepare_rewritten_request_headers(request: &mut RequestHeader, rewritten_len: usize) {
    request.remove_header("Content-Length");
    request.remove_header("Transfer-Encoding");
    let _ = request.insert_header("Content-Length", rewritten_len.to_string());
}

pub fn prepare_http1_rewritten_response_headers(response: &mut ResponseHeader) {
    prepare_rewritten_response_headers(response, true);
}

pub fn prepare_rewritten_response_headers(response: &mut ResponseHeader, use_http1_chunked: bool) {
    response.remove_header("Content-Length");
    response.remove_header("Transfer-Encoding");
    if use_http1_chunked {
        let _ = response.insert_header("Transfer-Encoding", "Chunked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pingora_http::{RequestHeader, ResponseHeader};

    #[test]
    fn serialization_keeps_live_input_workspace_during_small_output_writes() {
        struct Probe(crate::BodyAdmissionController);
        impl serde::Serialize for Probe {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                assert!(matches!(
                    self.0.try_acquire_sized(Some(1)),
                    Err(GatewayError::GatewayOverloaded)
                ));
                serializer.serialize_bool(true)
            }
        }
        #[derive(serde::Serialize)]
        struct Envelope {
            // The opening object/key writes occur before this capacity probe.
            probe: Probe,
        }
        let input = 512 * 1024;
        for elastic_max_requests in [None, Some(8)] {
            for expected in [None, Some(16), Some(input)] {
                let controller = crate::BodyAdmissionController::with_size_policy(
                    2,
                    1024 * 1024,
                    Some(crate::SizeAwareBodyPolicy {
                        elastic_max_requests,
                        max_working_bytes: 64 * 1024 + input * 3 + 64,
                        reserved_small_requests: 0,
                        workspace_multiplier: 2,
                        upload_timeout: std::time::Duration::from_secs(30),
                    }),
                )
                .unwrap();
                let mut lease = controller.try_acquire_sized(expected).unwrap();
                lease.prepare_buffer(input, input).unwrap();
                let output = serialize_with_admission(
                    &Envelope {
                        probe: Probe(controller.clone()),
                    },
                    input,
                    Some(&mut lease),
                    GatewayError::RequestBodyTooLarge,
                )
                .unwrap();
                assert_eq!(output, br#"{"probe":true}"#);
                drop(lease);
                assert!(controller.try_acquire_sized(Some(input)).is_ok());
            }
        }
    }

    #[test]
    fn serialization_reserves_output_in_addition_to_live_input() {
        let input = 512 * 1024;
        let controller = crate::BodyAdmissionController::with_size_policy(
            2,
            1024 * 1024,
            Some(crate::SizeAwareBodyPolicy {
                elastic_max_requests: None,
                max_working_bytes: 64 * 1024 + input * 3 + 64,
                reserved_small_requests: 0,
                workspace_multiplier: 2,
                upload_timeout: std::time::Duration::from_secs(30),
            }),
        )
        .unwrap();
        let mut lease = controller.try_acquire_sized(Some(input)).unwrap();
        lease.prepare_buffer(input, input).unwrap();
        assert_eq!(
            serialize_with_admission(
                &"x".repeat(1024),
                input,
                Some(&mut lease),
                GatewayError::RequestBodyTooLarge,
            ),
            Err(GatewayError::GatewayOverloaded)
        );
        assert!(controller.try_acquire_sized(Some(1)).is_err());
        drop(lease);
        assert_eq!(controller.active_requests(), 0);
        assert!(controller.try_acquire_sized(Some(input)).is_ok());
    }

    #[test]
    fn serialization_checks_expansion_before_growing_output() {
        let value = serde_json::json!({"expanded": "x".repeat(200_000)});
        assert_eq!(
            serialize_with_admission(&value, 1024, None, GatewayError::RequestBodyTooLarge)
                .unwrap_err(),
            GatewayError::RequestBodyTooLarge
        );
        let controller = crate::BodyAdmissionController::with_size_policy(
            2,
            1024 * 1024,
            Some(crate::SizeAwareBodyPolicy {
                elastic_max_requests: None,
                max_working_bytes: 128 * 1024,
                reserved_small_requests: 0,
                workspace_multiplier: 2,
                upload_timeout: std::time::Duration::from_secs(30),
            }),
        )
        .unwrap();
        let mut lease = controller.try_acquire_sized(Some(16)).unwrap();
        assert_eq!(
            serialize_with_admission(
                &value,
                1024 * 1024,
                Some(&mut lease),
                GatewayError::RequestBodyTooLarge
            )
            .unwrap_err(),
            GatewayError::GatewayOverloaded
        );
        drop(lease);
        assert_eq!(controller.active_requests(), 0);
        assert_eq!(controller.active_bytes(), 0);
    }

    #[test]
    fn chunked_growth_avoids_capacity_overshoot_for_known_length_bodies() {
        let length = 10 * 1024 * 1024;
        let mut rewriter =
            BoundedBodyRewriter::new(100 * 1024 * 1024).with_expected_length(Some(length));
        assert_eq!(rewriter.buffer.capacity(), 0, "do not preallocate the hint");
        let chunk = Bytes::from(vec![b'x'; 64 * 1024]);
        for _ in 0..length / chunk.len() {
            rewriter.append_chunk(Some(&chunk)).unwrap();
        }
        let body = rewriter.take_buffer();
        assert_eq!(body.len(), length);
        assert_eq!(body.capacity(), length);
        assert!(body.iter().all(|byte| *byte == b'x'));
    }

    #[test]
    fn unknown_length_growth_is_capped_at_the_route_body_limit() {
        let mut rewriter = BoundedBodyRewriter::new(10);
        let chunk = Bytes::from_static(b"abcd");
        rewriter.append_chunk(Some(&chunk)).unwrap();
        rewriter.append_chunk(Some(&chunk)).unwrap();
        rewriter
            .append_chunk(Some(&Bytes::from_static(b"ef")))
            .unwrap();
        let body = rewriter.take_buffer();
        assert_eq!(body, b"abcdabcdef");
        assert_eq!(body.capacity(), 10);
    }

    #[test]
    fn length_hints_do_not_change_actual_body_limits() {
        for hint in [Some(0), Some(3), Some(usize::MAX), None] {
            let mut rewriter = BoundedBodyRewriter::new(10).with_expected_length(hint);
            rewriter
                .append_chunk(Some(&Bytes::from_static(b"abcd")))
                .unwrap();
            rewriter
                .append_chunk(Some(&Bytes::from_static(b"efghij")))
                .unwrap();
            assert_eq!(
                rewriter.append_chunk(Some(&Bytes::from_static(b"k"))),
                Err(GatewayError::RequestBodyTooLarge)
            );
            assert_eq!(rewriter.take_buffer(), b"abcdefghij");
        }
    }

    #[test]
    fn irregular_chunks_cross_exact_hint_and_keep_geometric_growth() {
        let mut rewriter = BoundedBodyRewriter::new(37).with_expected_length(Some(9));
        let mut expected = Vec::new();
        for size in [1, 2, 6, 1, 1, 7, 1, 16, 2] {
            let chunk = Bytes::from(vec![size as u8; size]);
            expected.extend_from_slice(&chunk);
            rewriter.append_chunk(Some(&chunk)).unwrap();
            assert_eq!(rewriter.buffer, expected);
            assert!(rewriter.buffer.capacity() <= 37);
            if expected.len() == 9 {
                assert_eq!(rewriter.buffer.capacity(), 9);
            }
            if expected.len() == 10 || expected.len() == 11 {
                assert_eq!(rewriter.buffer.capacity(), 18);
            }
        }
        assert_eq!(rewriter.buffer.capacity(), 37);
        assert_eq!(
            rewriter.append_chunk(Some(&Bytes::from_static(b"x"))),
            Err(GatewayError::RequestBodyTooLarge)
        );
        assert_eq!(rewriter.take_buffer(), expected);
    }

    #[test]
    fn oversized_hint_is_lazy_and_response_growth_preserves_final_short_chunk() {
        let rewriter = BoundedBodyRewriter::new(100).with_expected_length(Some(usize::MAX));
        assert_eq!(rewriter.buffer.capacity(), 0);
        let mut response = BoundedBodyRewriter::new(13);
        for size in [1, 3, 8, 1] {
            let mut chunk = Some(Bytes::from(vec![b'x'; size]));
            let final_chunk = response.buffered_len() + size == 13;
            response
                .filter_chunk(&mut chunk, final_chunk, |raw| Ok(raw.to_vec()))
                .unwrap();
            if final_chunk {
                assert_eq!(chunk.unwrap().as_ref(), b"xxxxxxxxxxxxx");
                assert_eq!(
                    response.buffer.capacity(),
                    0,
                    "release the original response allocation after rewriting"
                );
            } else {
                assert!(chunk.unwrap().is_empty());
            }
        }
    }

    #[test]
    fn finishing_a_response_reuses_storage_and_checks_actual_length() {
        let mut rewriter = BoundedBodyRewriter::new(6).with_expected_length(Some(2));
        let too_large = Bytes::from_static(b"1234567");
        assert_eq!(
            rewriter.finish_with_chunk(Some(too_large)),
            Err(GatewayError::RequestBodyTooLarge)
        );

        let prefix = Bytes::from_static(b"123456");
        rewriter.append_chunk(Some(&prefix)).unwrap();
        let allocation = rewriter.buffer.as_ptr();
        assert_eq!(
            rewriter.finish_with_chunk(Some(Bytes::from_static(b"7"))),
            Err(GatewayError::RequestBodyTooLarge)
        );
        let complete = rewriter.finish_with_chunk(None).unwrap();
        assert_eq!(complete, prefix);
        assert_eq!(complete.as_ptr(), allocation);
        assert_eq!(rewriter.capacity(), 0);
    }

    #[test]
    fn buffers_multi_chunk_request_and_emits_rewritten_final_body() {
        let mut rewriter = BoundedBodyRewriter::new(32);
        let mut first = Some(Bytes::from_static(b"{\"a\""));

        let outcome = rewriter
            .filter_chunk(&mut first, false, |_| unreachable!("not final"))
            .expect("first chunk");

        assert_eq!(outcome, BodyRewriteOutcome::Suppressed);
        assert_eq!(first, Some(Bytes::new()));
        assert_eq!(rewriter.buffered_len(), 4);

        let mut second = Some(Bytes::from_static(b":1}"));
        let outcome = rewriter
            .filter_chunk(&mut second, true, |body| {
                assert_eq!(body, br#"{"a":1}"#);
                Ok(br#"{"a":2}"#.to_vec())
            })
            .expect("final chunk");

        assert_eq!(outcome, BodyRewriteOutcome::Emitted);
        assert_eq!(second, Some(Bytes::from_static(br#"{"a":2}"#)));
        assert_eq!(rewriter.buffered_len(), 0);
    }

    #[test]
    fn previews_buffered_body_with_current_chunk_without_mutating() {
        let mut rewriter = BoundedBodyRewriter::new(32);
        let mut first = Some(Bytes::from_static(b"{\"model\""));
        rewriter
            .filter_chunk(&mut first, false, |_| unreachable!("not final"))
            .expect("first chunk");

        let second = Bytes::from_static(br#":"gpt-4.1"}"#);
        let preview = rewriter
            .preview_with_chunk(Some(&second))
            .expect("preview body");

        assert_eq!(preview, br#"{"model":"gpt-4.1"}"#);
        assert_eq!(rewriter.buffered_len(), 8);
    }

    #[test]
    fn takes_the_owned_buffer_without_retaining_body_capacity() {
        let mut rewriter = BoundedBodyRewriter::new(32);
        rewriter
            .append_chunk(Some(&Bytes::from_static(b"unchanged")))
            .expect("append");

        let body = rewriter.take_buffer();

        assert_eq!(body, b"unchanged");
        assert_eq!(rewriter.buffered_len(), 0);
    }

    #[test]
    fn suppresses_intermediate_chunks_without_using_none() {
        let mut rewriter = BoundedBodyRewriter::new(32);
        let mut body = Some(Bytes::from_static(b"abc"));

        rewriter
            .filter_chunk(&mut body, false, |_| unreachable!("not final"))
            .expect("chunk");

        assert_eq!(body, Some(Bytes::new()));
    }

    #[test]
    fn response_rewrite_buffers_chunks_and_replaces_final_body() {
        let mut rewriter = BoundedBodyRewriter::new(32);
        let mut first = Some(Bytes::from_static(b"hello "));
        rewriter
            .filter_chunk(&mut first, false, |_| unreachable!("not final"))
            .expect("first chunk");
        assert_eq!(first, Some(Bytes::new()));

        let mut second = Some(Bytes::from_static(b"world"));
        rewriter
            .filter_chunk(&mut second, true, |body| {
                assert_eq!(body, b"hello world");
                Ok(body.iter().map(u8::to_ascii_uppercase).collect())
            })
            .expect("final chunk");

        assert_eq!(second, Some(Bytes::from_static(b"HELLO WORLD")));
    }

    #[test]
    fn body_limit_overflow_returns_gateway_error() {
        let mut rewriter = BoundedBodyRewriter::new(3);
        let mut body = Some(Bytes::from_static(b"abcd"));

        let error = rewriter
            .filter_chunk(&mut body, false, |_| unreachable!("not final"))
            .unwrap_err();

        assert_eq!(error, GatewayError::RequestBodyTooLarge);
    }

    #[test]
    fn empty_and_single_chunk_bodies_emit_final_body() {
        let mut empty_rewriter = BoundedBodyRewriter::new(8);
        let mut empty = None;
        empty_rewriter
            .filter_chunk(&mut empty, true, |body| {
                assert!(body.is_empty());
                Ok(b"{}".to_vec())
            })
            .expect("empty final");
        assert_eq!(empty, Some(Bytes::from_static(b"{}")));

        let mut single_rewriter = BoundedBodyRewriter::new(8);
        let mut single = Some(Bytes::from_static(b"ping"));
        single_rewriter
            .filter_chunk(&mut single, true, |body| {
                assert_eq!(body, b"ping");
                Ok(b"pong".to_vec())
            })
            .expect("single final");
        assert_eq!(single, Some(Bytes::from_static(b"pong")));
    }

    #[test]
    fn request_header_helper_sets_rewritten_content_length() {
        let mut request = RequestHeader::build("POST", b"/v1/responses", None).expect("request");
        request.insert_header("Content-Length", "100").expect("cl");
        request
            .insert_header("Transfer-Encoding", "Chunked")
            .expect("te");

        prepare_rewritten_request_headers(&mut request, 7);

        assert_eq!(
            request
                .headers
                .get("Content-Length")
                .and_then(|v| v.to_str().ok()),
            Some("7")
        );
        assert!(!request.headers.contains_key("Transfer-Encoding"));
    }

    #[test]
    fn response_header_helper_removes_content_length_and_sets_chunked() {
        let mut response = ResponseHeader::build(200, None).expect("response");
        response.insert_header("Content-Length", "100").expect("cl");
        response
            .insert_header("Transfer-Encoding", "Chunked")
            .expect("te");

        prepare_http1_rewritten_response_headers(&mut response);

        assert!(!response.headers.contains_key("Content-Length"));
        assert_eq!(
            response
                .headers
                .get("Transfer-Encoding")
                .and_then(|v| v.to_str().ok()),
            Some("Chunked")
        );
    }

    #[test]
    fn response_header_helper_omits_transfer_encoding_for_non_http1() {
        let mut response = ResponseHeader::build(200, None).expect("response");
        response.insert_header("Content-Length", "100").expect("cl");
        response
            .insert_header("Transfer-Encoding", "Chunked")
            .expect("te");

        prepare_rewritten_response_headers(&mut response, false);

        assert!(!response.headers.contains_key("Content-Length"));
        assert!(!response.headers.contains_key("Transfer-Encoding"));
    }
}
