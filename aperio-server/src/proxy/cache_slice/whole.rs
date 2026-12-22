//! A slice rule in front of an origin that does not support `Range`.
//!
//! Such an origin answers the request for one slice with all of the file. The
//! visitor still gets the range they asked for: it is cut here from the body
//! going past, while all of it is stored, and once it is stored everything is
//! answered from the store ([`stored_or_soon`]).
//!
//! The download is finished whether or not the visitor stays for it. The
//! origin offers no way to resume one, so a file nobody reads to the end
//! would otherwise never be stored, and each request for it would start the
//! same download again. That is work a visitor can cause and walk away from,
//! so it is one download per file, and
//! [`FINISHING_ALONE`](crate::proxy::cache_tee) bounds how many go on alone.

use super::*;
use crate::cache::{CacheTier, RangeOutcome};

/// Whether the whole object is in the cache, waiting a moment for it (up to
/// `cache.lock_timeout`) when another request is storing it right now.
pub(super) async fn stored_or_soon(
  state: &Arc<AppState>,
  disk: &Arc<DiskCache>,
  ctx: &ResolvedRequestCache,
) -> bool {
  if stored(state, disk, ctx).await {
    return true;
  }
  let downloading = state
    .cache_inflight
    .lock()
    .unwrap_or_else(|e| e.into_inner())
    .get(&ctx.cache_key)
    .cloned();
  let Some(mut done) = downloading else {
    return false;
  };
  let cfg = state.config();
  let budget = cfg.cache_lock_timeout.min(cfg.gateway_response_timeout);
  let _ = tokio::time::timeout(budget, done.changed()).await;
  stored(state, disk, ctx).await
}

/// Looked for in the tiers the full-object path will look in, which is who
/// serves it.
async fn stored(state: &Arc<AppState>, disk: &Arc<DiskCache>, ctx: &ResolvedRequestCache) -> bool {
  use aperio_config::CacheStorage;
  if ctx.storage != CacheStorage::Persistent
    && state
      .response_cache
      .lock()
      .await
      .stored_entry_meta(CacheTier::Memory, &ctx.cache_key)
      .is_some()
  {
    return true;
  }
  if ctx.storage == CacheStorage::Memory {
    return false;
  }
  let (disk, key) = (disk.clone(), ctx.cache_key.clone());
  tokio::task::spawn_blocking(move || disk.stored_entry_meta(&key).is_some())
    .await
    .unwrap_or(false)
}

/// Answers with what the origin sent instead of a slice, without asking it
/// again: a `200` that may be cached is stored, and cut to the visitor's
/// `Range`; anything else (`404`, an uncacheable `200`) is passed on.
#[allow(clippy::too_many_arguments)]
pub(super) async fn serve_whole(
  state: &Arc<AppState>,
  selected: &SelectedClient,
  ctx: &ResolvedRequestCache,
  mut tunnel_res: TunnelResponse,
  visitor_headers: &HeaderMap,
  method_str: &str,
  uri_str: &str,
  request_host: Option<&str>,
  start_time: Instant,
) -> Response {
  let stream = tunnel_res.stream_rx.take();
  let buffered = match stream {
    Some(_) => None,
    None => Some(buffered_body(&mut tunnel_res)),
  };
  let headers = &tunnel_res.headers;
  let total = match &buffered {
    Some(bytes) => Some(bytes.len() as u64),
    None => header(headers, "content-length").and_then(|v| v.trim().parse::<u64>().ok()),
  };

  let storable = tunnel_res.status == 200
    && !ctx.head_only
    && matches!(
      decide_response_caching(200, headers, ctx),
      ResponseCacheDecision::Store { .. }
    );
  // Cutting needs to say where in the file the bytes are, so it needs the
  // length. A chunked body goes out whole, as `Range` allows.
  let range = match total {
    Some(total) if storable => requested_range(visitor_headers, header(headers, "etag"), total),
    _ => RangeOutcome::Full,
  };
  let cut = match range {
    RangeOutcome::Partial(start, end) => Some((start, end)),
    RangeOutcome::Full => None,
    RangeOutcome::Unsatisfiable => return unsatisfiable_response(total.unwrap_or(0)),
  };

  let status = match cut {
    Some(_) => StatusCode::PARTIAL_CONTENT,
    None => StatusCode::from_u16(tunnel_res.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
  };
  let mut builder = Response::builder()
    .status(status)
    .header("x-aperio-cache", "miss");
  if storable && total.is_some() {
    // Said for the origin, which cannot: a visitor cut off here may resume.
    builder = builder.header("accept-ranges", "bytes");
  }
  if let (Some((start, end)), Some(total)) = (cut, total) {
    builder = builder
      .header("content-range", format!("bytes {start}-{end}/{total}"))
      .header("content-length", (end - start + 1).to_string());
  }
  let mut out = headers.clone();
  crate::cache::apply_browser_ttl(&mut out, ctx.browser_ttl());
  for (k, v) in &out {
    let replaced = match k.to_ascii_lowercase().as_str() {
      "connection" | "keep-alive" | "transfer-encoding" => true,
      "accept-ranges" => storable && total.is_some(),
      "content-length" => cut.is_some(),
      _ => false,
    };
    if !replaced
      && let (Ok(name), Ok(val)) = (
        HeaderName::from_bytes(k.as_bytes()),
        HeaderValue::from_str(v),
      )
    {
      builder = builder.header(name, val);
    }
  }

  let (wire_bytes, body) = match (stream, buffered) {
    _ if ctx.head_only => (0, Body::empty()),
    (Some(chunk_rx), _) if storable => (
      0,
      store_and_deliver(state, ctx, headers, chunk_rx, cut).await,
    ),
    (Some(chunk_rx), _) => {
      let ctx = Some(ctx.clone());
      let body = wrap_stream_with_cache_tee(
        state.clone(),
        ctx,
        tunnel_res.status,
        headers,
        chunk_rx,
        None,
        None,
      );
      (0, body.await)
    }
    (None, buffered) => {
      let bytes = buffered.unwrap_or_default();
      let _ = store_buffered_response(state, ctx, tunnel_res.status, headers, &bytes).await;
      let part = cut_chunk(&bytes, 0, cut);
      (part.len() as u64, Body::from(part))
    }
  };

  record_slice_telemetry(
    state,
    selected,
    method_str,
    uri_str,
    request_host,
    status.as_u16(),
    wire_bytes,
    start_time,
  )
  .await;
  builder
    .body(body)
    .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, "slice fallback error").into_response())
}

/// Streams a cacheable body to the visitor. The first request for a file
/// stores it, and sees that through; one that arrives while it does, and
/// could not wait for it, only takes its own bytes.
async fn store_and_deliver(
  state: &Arc<AppState>,
  ctx: &ResolvedRequestCache,
  headers: &[(String, String)],
  chunk_rx: tokio::sync::mpsc::Receiver<Result<BodyFrame, std::io::Error>>,
  cut: Option<(u64, u64)>,
) -> Body {
  let mut flight = CacheSingleFlight::claim(state, &ctx.cache_key).ok();
  let tee = match flight {
    Some(_) => prepare_tee(state, ctx, 200, headers).await,
    None => None,
  };
  if tee.is_none() {
    flight = None;
  }
  let delivery = Delivery {
    cut,
    finish_alone: tee
      .is_some()
      .then(|| state.config().gateway_response_timeout),
  };
  deliver(chunk_rx, tee, delivery, flight, None)
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
  headers
    .iter()
    .find(|(k, _)| k.eq_ignore_ascii_case(name))
    .map(|(_, v)| v.as_str())
}

fn buffered_body(tunnel_res: &mut TunnelResponse) -> axum::body::Bytes {
  use base64::prelude::*;
  match tunnel_res.body_raw.take() {
    Some(raw) => raw,
    None => tunnel_res
      .body
      .as_deref()
      .and_then(|b| BASE64_STANDARD.decode(b).ok())
      .unwrap_or_default()
      .into(),
  }
}

#[cfg(test)]
#[path = "whole_tests.rs"]
mod tests;
