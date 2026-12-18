//! Decision requires a fixed length even for chunked uploads and rewritten JSON.
//! Pingora's normal proxy pump sends headers before filtering the body, and its
//! retry buffer is too small to replay image requests. Drive its HTTP/1 client
//! with the admitted bytes and keep the gateway's request and response filters.
use super::*;
use pingora_core::{connectors::http::v1::Connector, protocols::http::HttpTask};
use std::sync::LazyLock;

static CONNECTOR: LazyLock<Connector> = LazyLock::new(|| Connector::new(None));

pub(super) async fn forward(
    proxy: &(impl ProxyHttp<CTX = PingoraContext> + Sync),
    session: &mut Session,
    ctx: &mut PingoraContext,
) -> PingoraResult<()> {
    // Build from gateway-controlled headers only. The shared filter sets the
    // resource path, authority, Azure credential and tracing headers.
    let mut request = RequestHeader::build("POST", b"/", None)?;
    proxy
        .upstream_request_filter(session, &mut request, ctx)
        .await?;
    if header_value(session.req_header(), "expect")
        .is_some_and(|value| value.eq_ignore_ascii_case("100-continue"))
    {
        session.write_continue_response().await?;
    }
    let body = loop {
        let mut chunk = session
            .read_request_body()
            .await
            .map_err(PingoraError::into_down)?;
        let end = chunk.is_none() || session.is_body_done();
        session
            .downstream_modules_ctx
            .request_body_filter(&mut chunk, end)
            .await?;
        proxy
            .request_body_filter(session, &mut chunk, end, ctx)
            .await?;
        if end {
            break chunk.ok_or_else(|| PingoraError::new(ErrorType::InternalError))?;
        }
    };
    crate::prepare_rewritten_request_headers(&mut request, body.len());

    let peer = proxy.upstream_peer(session, ctx).await?;
    let send = async {
        let (mut upstream, reused) = CONNECTOR.get_http_session(&*peer).await?;
        upstream.read_timeout = peer.options.read_timeout;
        upstream.write_timeout = peer.options.write_timeout;
        ctx.timing_probe
            .connected(&mut ctx.traffic, reused, Some(upstream.digest()));
        traffic_step(ctx, "upstream_connected");
        upstream.write_request_header(Box::new(request)).await?;
        upstream.write_body(&body).await?;
        upstream.finish_body().await?;
        Ok(upstream)
    };
    let mut upstream = while_connected(session, send).await?;
    drop(body);

    loop {
        let mut task = while_connected(session, upstream.read_response_task()).await?;
        match &mut task {
            HttpTask::Header(header, end) => {
                if header.status.is_informational() && header.status != 101 {
                    continue;
                }
                proxy.upstream_response_filter(session, header, ctx).await?;
                if !*end
                    && !session.is_http2()
                    && !header.headers.contains_key(header::CONTENT_LENGTH)
                {
                    header.insert_header(header::TRANSFER_ENCODING, "chunked")?;
                }
                proxy.response_filter(session, header, ctx).await?;
            }
            HttpTask::Body(chunk, end) => {
                proxy.upstream_response_body_filter(session, chunk, *end, ctx)?;
                proxy.response_body_filter(session, chunk, *end, ctx)?;
            }
            HttpTask::Done => {}
            _ => return Err(PingoraError::new_up(ErrorType::InvalidHTTPHeader)),
        }
        if session
            .write_response_tasks(vec![task])
            .await
            .map_err(PingoraError::into_down)?
        {
            break;
        }
    }
    CONNECTOR
        .release_http_session(upstream, &*peer, peer.options.idle_timeout)
        .await;
    Ok(())
}

async fn while_connected<T>(
    session: &mut Session,
    operation: impl std::future::Future<Output = PingoraResult<T>>,
) -> PingoraResult<T> {
    tokio::select! {
        result = operation => result.map_err(PingoraError::into_up),
        closed = session.read_body_or_idle(true) => {
            closed.map_err(PingoraError::into_down)?;
            Err(PingoraError::new_down(ErrorType::ConnectionClosed))
        }
    }
}
