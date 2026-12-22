//! Aligned range-slice caching (`range: {mode: slice, slice_size: 4MB}`).
//!
//! Splits incoming full `GET` or single-range `Range: bytes=start-end`
//! requests into fixed-size aligned slices stored independently in the
//! persistent disk tier (`parent_key` + `slice_index` + `entity_size` +
//! `origin_etag`).
//!
//! Benefits:
//! - Seeking to the middle of a multi-gigabyte object fetches only the
//!   touched slice(s) over the tunnel.
//! - Each slice stays well below client `limits.response_body` and timeout
//!   ceilings.
//! - Expired slices revalidate individually with `Range` + `If-None-Match` ->
//!   `304 Not Modified` (zero bytes transferred).
//! - If the origin's ETag changes while assembling multiple slices, all
//!   sibling slices under `parent_key` are purged immediately and the stream
//!   aborts rather than mixing bytes from two object versions.
//! - If the origin ignores `Range` and replies `200 OK`, the response is
//!   served and cached directly as a full persistent object without re-fetching,
//!   and requests after it are answered from that object, not sliced.

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::oneshot;

use super::*;
use crate::cache::{
  CacheBody, CacheTeeWriter, DiskCache, DiskCommit, DiskLease, DiskLookup, ResponseCacheDecision,
  TeeFinished,
};
use crate::routing::select::SelectedClient;
use crate::state::{AppState, BodyFrame, PendingRequest, TunnelResponse};

/// Result of attempting to serve a request via aligned range-slice caching.
pub(crate) enum SliceOutcome {
  /// The request was completely answered (200, 206, 304, 416, or fallback 200).
  Served(Response),
  /// Slice mode does not apply (persistent disk cache disabled, unsupported
  /// multi-range request, or an object already stored whole): continue on the
  /// regular full-object cache path.
  Fallback,
}

/// Parsed visitor `Range` header before `entity_size` is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VisitorRange {
  Full,
  Explicit { start: u64, end: Option<u64> },
  Suffix(u64),
  Unsatisfiable,
}

/// Parses a single-range `Range: bytes=...` header. Multi-ranges or non-byte
/// units return `None` (caller falls back to non-sliced path).
pub(crate) fn parse_visitor_range(headers: &HeaderMap) -> Option<VisitorRange> {
  let Some(raw) = headers.get("range").and_then(|v| v.to_str().ok()) else {
    return Some(VisitorRange::Full);
  };
  let spec = raw.trim().strip_prefix("bytes=")?;
  if spec.contains(',') {
    return None;
  }
  let (start_raw, end_raw) = spec.split_once('-')?;
  let (start_raw, end_raw) = (start_raw.trim(), end_raw.trim());
  if start_raw.is_empty() {
    let suffix = end_raw.parse::<u64>().ok()?;
    return if suffix == 0 {
      Some(VisitorRange::Unsatisfiable)
    } else {
      Some(VisitorRange::Suffix(suffix))
    };
  }
  let start = start_raw.parse::<u64>().ok()?;
  let end = if end_raw.is_empty() {
    None
  } else {
    let e = end_raw.parse::<u64>().ok()?;
    if e < start {
      return Some(VisitorRange::Full);
    }
    Some(e)
  };
  Some(VisitorRange::Explicit { start, end })
}

/// Parses `Content-Range: bytes START-END/TOTAL`. Returns `None` when the
/// total size is `*` or malformed.
pub(crate) fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
  let rest = value.trim().strip_prefix("bytes ")?;
  let (span, total_str) = rest.split_once('/')?;
  let total = total_str.trim().parse::<u64>().ok()?;
  let (start_str, end_str) = span.split_once('-')?;
  let start = start_str.trim().parse::<u64>().ok()?;
  let end = end_str.trim().parse::<u64>().ok()?;
  if total == 0 || end < start || end >= total {
    return None;
  }
  Some((start, end, total))
}

/// One loaded or fetched slice ready to stream bytes from disk.
struct ReadySlice {
  lease: DiskLease,
  body_len: u64,
  entity_size: u64,
  headers: Vec<(String, String)>,
  origin_etag: Option<String>,
  cache_status: &'static str,
}

enum SliceFetchOutcome {
  Ready(ReadySlice),
  /// Origin ignored `Range` and answered `200 OK` (or non-206 status like 404/416).
  NonSliceResponse(TunnelResponse),
  /// Origin's ETag changed mid-assembly; sibling slices have been purged.
  EtagMismatch,
  /// Origin failed / timed out / uncacheable error.
  OriginFailed,
}

/// Context shared across slice fetches for a single visitor request.
#[derive(Clone)]
struct SliceSession {
  state: Arc<AppState>,
  disk: Arc<DiskCache>,
  ctx: ResolvedRequestCache,
  slice_size: u64,
  base_headers: Vec<(String, String)>,
  uri: String,
  client_id: String,
  client_tx: tokio::sync::mpsc::Sender<Message>,
  service_name: Option<String>,
  server_side_target: Option<String>,
  response_timeout: Duration,
}

/// Attempts to answer a visitor request using aligned range slices stored in
/// the persistent disk tier.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn try_serve_sliced(
  state: &Arc<AppState>,
  selected: &SelectedClient,
  ctx: &ResolvedRequestCache,
  slice_size: u64,
  headers: &HeaderMap,
  method_str: &str,
  uri_str: &str,
  uri_path: &str,
  request_host: Option<&str>,
  visitor: Option<&VisitorIdentity>,
  start_time: Instant,
) -> SliceOutcome {
  let cfg = state.config();
  if !cfg.cache_enabled || !cfg.cache_persistent_enabled {
    return SliceOutcome::Fallback;
  }
  let Some(disk) = state.response_cache.lock().await.disk_handle() else {
    return SliceOutcome::Fallback;
  };
  let Some(visitor_range) = parse_visitor_range(headers) else {
    return SliceOutcome::Fallback;
  };
  // Stored whole, because its origin answered a slice with all of it. The
  // full-object path serves and revalidates that entry, ranges included;
  // asking for a slice again would only fetch and store all of it again.
  let whole_key = ctx.cache_key.clone();
  let disk_whole = disk.clone();
  let stored_whole =
    tokio::task::spawn_blocking(move || disk_whole.stored_entry_meta(&whole_key).is_some())
      .await
      .unwrap_or(false);
  if stored_whole {
    return SliceOutcome::Fallback;
  }

  let base_headers = build_slice_origin_headers(
    state,
    headers,
    uri_path,
    request_host,
    ctx.ignore_cookies,
    visitor,
  );
  let route_timeout = cfg.sites.timeout_for(request_host, uri_path);
  let response_timeout = route_timeout
    .or(selected.response_timeout.filter(|s| *s > 0))
    .map(Duration::from_secs)
    .unwrap_or(cfg.gateway_response_timeout);

  let session = SliceSession {
    state: state.clone(),
    disk: disk.clone(),
    ctx: ctx.clone(),
    slice_size,
    base_headers,
    uri: uri_str.to_string(),
    client_id: selected.id.clone(),
    client_tx: selected.tx.clone(),
    service_name: selected.service_name.clone(),
    server_side_target: selected.server_side_target.clone(),
    response_timeout,
  };

  // Check if we already know this object's total size and ETag from existing slices.
  let parent_key = ctx.cache_key.clone();
  let disk_meta = disk.clone();
  let group_meta = tokio::task::spawn_blocking(move || disk_meta.slice_group_meta(&parent_key))
    .await
    .ok()
    .flatten();

  // Decide which slice to fetch/lookup first.
  let mut expected_etag = group_meta.as_ref().and_then(|m| m.origin_etag.clone());
  let (first_slice_idx, pre_entity_size) = match (visitor_range, group_meta.as_ref()) {
    (VisitorRange::Unsatisfiable, Some(meta)) => {
      return SliceOutcome::Served(unsatisfiable_response(meta.entity_size));
    }
    (VisitorRange::Explicit { start, .. }, Some(meta)) if start >= meta.entity_size => {
      return SliceOutcome::Served(unsatisfiable_response(meta.entity_size));
    }
    (VisitorRange::Explicit { start, .. }, Some(meta)) => {
      (start / slice_size, Some(meta.entity_size))
    }
    (VisitorRange::Explicit { start, .. }, None) => (start / slice_size, None),
    (VisitorRange::Suffix(n), Some(meta)) => {
      let start = meta.entity_size.saturating_sub(n);
      (start / slice_size, Some(meta.entity_size))
    }
    (VisitorRange::Full, Some(meta)) => (0, Some(meta.entity_size)),
    (VisitorRange::Full | VisitorRange::Suffix(_) | VisitorRange::Unsatisfiable, None) => (0, None),
  };

  let mut first_slice = match fetch_or_lookup_slice(
    &session,
    first_slice_idx,
    pre_entity_size,
    expected_etag.as_deref(),
  )
  .await
  {
    SliceFetchOutcome::Ready(s) => s,
    SliceFetchOutcome::EtagMismatch => {
      // Group meta pointed at an older ETag; sibling slices were purged, so
      // retry this first slice cleanly as the new generation.
      expected_etag = None;
      match fetch_or_lookup_slice(&session, first_slice_idx, None, None).await {
        SliceFetchOutcome::Ready(s) => s,
        SliceFetchOutcome::NonSliceResponse(res) => {
          return SliceOutcome::Served(
            serve_non_slice_fallback(
              state,
              selected,
              ctx,
              res,
              method_str,
              uri_str,
              request_host,
              start_time,
            )
            .await,
          );
        }
        SliceFetchOutcome::EtagMismatch | SliceFetchOutcome::OriginFailed => {
          return SliceOutcome::Fallback;
        }
      }
    }
    SliceFetchOutcome::NonSliceResponse(res) => {
      return SliceOutcome::Served(
        serve_non_slice_fallback(
          state,
          selected,
          ctx,
          res,
          method_str,
          uri_str,
          request_host,
          start_time,
        )
        .await,
      );
    }
    SliceFetchOutcome::OriginFailed => return SliceOutcome::Fallback,
  };

  let entity_size = first_slice.entity_size;
  if entity_size == 0 {
    return SliceOutcome::Fallback;
  }
  if expected_etag.is_none() {
    expected_etag = first_slice.origin_etag.clone();
  }

  // Evaluate visitor `If-None-Match` against the slice's ETag (304 wins).
  let resp_etag = first_slice
    .headers
    .iter()
    .find(|(k, _)| k.eq_ignore_ascii_case("etag"))
    .map(|(_, v)| v.clone());
  if let Some(inm) = headers.get("if-none-match").and_then(|v| v.to_str().ok())
    && let Some(ref tag) = resp_etag
    && crate::cache::if_none_match_matches(inm, tag)
  {
    let resp = build_304_response(&first_slice, ctx.browser_ttl());
    record_slice_telemetry(
      state,
      selected,
      method_str,
      uri_str,
      request_host,
      304,
      0,
      start_time,
    )
    .await;
    return SliceOutcome::Served(resp);
  }

  // Evaluate `If-Range`: mismatch degrades a partial request to full 200.
  let if_range_ok = match headers.get("if-range").and_then(|v| v.to_str().ok()) {
    Some(v) => resp_etag.as_deref() == Some(v.trim()),
    None => true,
  };
  let effective_range = if if_range_ok {
    visitor_range
  } else {
    VisitorRange::Full
  };

  let (is_partial, req_start, req_end) = match effective_range {
    VisitorRange::Full => (false, 0u64, entity_size - 1),
    VisitorRange::Unsatisfiable => {
      return SliceOutcome::Served(unsatisfiable_response(entity_size));
    }
    VisitorRange::Suffix(n) => {
      let start = entity_size.saturating_sub(n);
      (true, start, entity_size - 1)
    }
    VisitorRange::Explicit { start, end } => {
      if start >= entity_size {
        return SliceOutcome::Served(unsatisfiable_response(entity_size));
      }
      let end = end
        .map(|e| e.min(entity_size - 1))
        .unwrap_or(entity_size - 1);
      (true, start, end)
    }
  };

  let needed_first_idx = req_start / slice_size;
  let last_idx = req_end / slice_size;

  // If we probed slice 0 for a Suffix range or degraded If-Range, fetch the
  // actual starting slice before writing headers.
  if needed_first_idx != first_slice_idx {
    match fetch_or_lookup_slice(
      &session,
      needed_first_idx,
      Some(entity_size),
      expected_etag.as_deref(),
    )
    .await
    {
      SliceFetchOutcome::Ready(s) => first_slice = s,
      _ => return SliceOutcome::Fallback,
    }
  }

  let status = if is_partial { 206u16 } else { 200u16 };
  let total_out_bytes = req_end.saturating_sub(req_start).saturating_add(1);

  let mut builder = Response::builder()
    .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
    .header("x-aperio-cache", first_slice.cache_status)
    .header("x-aperio-cache-tier", "persistent")
    .header("accept-ranges", "bytes")
    .header("content-length", total_out_bytes.to_string());
  if is_partial {
    builder = builder.header(
      "content-range",
      format!("bytes {req_start}-{req_end}/{entity_size}"),
    );
  }

  let mut out_headers = first_slice.headers.clone();
  crate::cache::apply_browser_ttl(&mut out_headers, ctx.browser_ttl());
  for (k, v) in out_headers.iter() {
    let lower = k.to_ascii_lowercase();
    if matches!(
      lower.as_str(),
      "content-length" | "content-range" | "connection" | "keep-alive" | "transfer-encoding"
    ) {
      continue;
    }
    if let (Ok(name), Ok(val)) = (
      HeaderName::from_bytes(k.as_bytes()),
      HeaderValue::from_str(v),
    ) {
      builder = builder.header(name, val);
    }
  }

  let (wire_bytes, body) = if ctx.head_only {
    (0u64, Body::empty())
  } else {
    let body = stream_slices(
      session,
      first_slice,
      needed_first_idx,
      last_idx,
      req_start,
      req_end,
      entity_size,
      expected_etag,
    );
    (total_out_bytes, body)
  };

  record_slice_telemetry(
    state,
    selected,
    method_str,
    uri_str,
    request_host,
    status,
    wire_bytes,
    start_time,
  )
  .await;

  let resp = builder
    .body(body)
    .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, "slice cache error").into_response());
  SliceOutcome::Served(resp)
}

#[allow(clippy::too_many_arguments)]
fn stream_slices(
  session: SliceSession,
  first_slice: ReadySlice,
  first_idx: u64,
  last_idx: u64,
  req_start: u64,
  req_end: u64,
  entity_size: u64,
  expected_etag: Option<String>,
) -> Body {
  const CHUNK: usize = 64 * 1024;
  struct State {
    session: SliceSession,
    cur_idx: u64,
    last_idx: u64,
    req_start: u64,
    req_end: u64,
    entity_size: u64,
    expected_etag: Option<String>,
    cur_slice: Option<ReadySlice>,
    cur_file: Option<tokio::fs::File>,
    cur_offset: u64,
    cur_remaining: u64,
    done: bool,
  }

  let (init_off, init_rem) = slice_subrange(
    first_idx,
    session.slice_size,
    first_slice.body_len,
    req_start,
    req_end,
  );
  let init = State {
    session,
    cur_idx: first_idx,
    last_idx,
    req_start,
    req_end,
    entity_size,
    expected_etag,
    cur_slice: Some(first_slice),
    cur_file: None,
    cur_offset: init_off,
    cur_remaining: init_rem,
    done: false,
  };

  let stream = futures_util::stream::unfold(init, |mut st| async move {
    loop {
      if st.done {
        return None;
      }
      if st.cur_remaining == 0 {
        if st.cur_idx >= st.last_idx {
          return None;
        }
        st.cur_idx += 1;
        st.cur_file = None;
        st.cur_slice = None;
        match fetch_or_lookup_slice(
          &st.session,
          st.cur_idx,
          Some(st.entity_size),
          st.expected_etag.as_deref(),
        )
        .await
        {
          SliceFetchOutcome::Ready(next_slice) => {
            if next_slice.entity_size != st.entity_size {
              let disk = st.session.disk.clone();
              let pk = st.session.ctx.cache_key.clone();
              let _ = tokio::task::spawn_blocking(move || disk.purge_parent(&pk)).await;
              st.done = true;
              return Some((
                Err(Box::new(std::io::Error::other(
                  "origin entity size changed mid-transfer",
                )) as axum::BoxError),
                st,
              ));
            }
            let (off, rem) = slice_subrange(
              st.cur_idx,
              st.session.slice_size,
              next_slice.body_len,
              st.req_start,
              st.req_end,
            );
            st.cur_offset = off;
            st.cur_remaining = rem;
            st.cur_slice = Some(next_slice);
            continue;
          }
          SliceFetchOutcome::EtagMismatch => {
            st.done = true;
            return Some((
              Err(Box::new(std::io::Error::other(
                "origin ETag changed mid-transfer; sibling slices purged",
              )) as axum::BoxError),
              st,
            ));
          }
          SliceFetchOutcome::NonSliceResponse(_) | SliceFetchOutcome::OriginFailed => {
            st.done = true;
            return Some((
              Err(Box::new(std::io::Error::other(
                "failed to fetch next range slice from origin",
              )) as axum::BoxError),
              st,
            ));
          }
        }
      }

      if st.cur_file.is_none() {
        let slice = st.cur_slice.as_ref()?;
        match tokio::fs::File::open(slice.lease.path()).await {
          Ok(mut f) => {
            if st.cur_offset > 0
              && let Err(e) = f.seek(std::io::SeekFrom::Start(st.cur_offset)).await
            {
              st.done = true;
              return Some((Err(Box::new(e) as axum::BoxError), st));
            }
            st.cur_file = Some(f);
          }
          Err(e) => {
            st.done = true;
            return Some((Err(Box::new(e) as axum::BoxError), st));
          }
        }
      }

      let to_read = (st.cur_remaining as usize).min(CHUNK);
      let mut buf = vec![0u8; to_read];
      let f = st.cur_file.as_mut().unwrap();
      match f.read(&mut buf).await {
        Ok(0) => {
          st.cur_remaining = 0;
          continue;
        }
        Ok(n) => {
          buf.truncate(n);
          st.cur_remaining = st.cur_remaining.saturating_sub(n as u64);
          return Some((Ok(http_body::Frame::data(axum::body::Bytes::from(buf))), st));
        }
        Err(e) => {
          st.done = true;
          return Some((Err(Box::new(e) as axum::BoxError), st));
        }
      }
    }
  });
  Body::new(http_body_util::StreamBody::new(stream))
}

fn slice_subrange(
  slice_idx: u64,
  slice_size: u64,
  slice_len: u64,
  req_start: u64,
  req_end: u64,
) -> (u64, u64) {
  if slice_len == 0 {
    return (0, 0);
  }
  let origin_start = slice_idx.saturating_mul(slice_size);
  let sub_start = req_start.saturating_sub(origin_start);
  if sub_start >= slice_len {
    return (0, 0);
  }
  let sub_end = req_end
    .saturating_sub(origin_start)
    .min(slice_len.saturating_sub(1));
  if sub_end < sub_start {
    return (0, 0);
  }
  (sub_start, sub_end - sub_start + 1)
}

async fn fetch_or_lookup_slice(
  session: &SliceSession,
  slice_idx: u64,
  known_entity_size: Option<u64>,
  expected_etag: Option<&str>,
) -> SliceFetchOutcome {
  let cfg = session.state.config();
  let skey = crate::cache::slice_cache_key(&session.ctx.cache_key, session.slice_size, slice_idx);
  let max_stale = Duration::from_secs(cfg.cache_max_stale);
  let retention = Duration::from_secs(cfg.cache_persistent_revalidate_retention);
  let revalidate = session.ctx.revalidate;

  let disk = session.disk.clone();
  let skey_lookup = skey.clone();
  let lookup = tokio::task::spawn_blocking(move || {
    let l = disk.lookup(&skey_lookup, max_stale, retention, revalidate);
    let meta = disk.slice_group_meta(&skey_lookup);
    (l, meta)
  })
  .await
  .ok();

  let mut reval_etag: Option<String> = None;
  let mut reval_lm: Option<String> = None;
  if let Some((lookup_res, _)) = lookup {
    match lookup_res {
      DiskLookup::Fresh(hit) | DiskLookup::StaleRevalidate { hit, .. } => {
        if let Some(ready) = ready_from_hit(session, hit, "hit", known_entity_size).await {
          if etag_conflicts(expected_etag, ready.origin_etag.as_deref()) {
            purge_parent_async(&session.disk, &session.ctx.cache_key).await;
            return SliceFetchOutcome::EtagMismatch;
          }
          return SliceFetchOutcome::Ready(ready);
        }
      }
      DiskLookup::NeedsRevalidate {
        origin_etag,
        origin_last_modified,
      } => {
        reval_etag = origin_etag;
        reval_lm = origin_last_modified;
      }
      DiskLookup::Miss => {}
    }
  }

  let range_start = slice_idx.saturating_mul(session.slice_size);
  let range_end = match known_entity_size {
    Some(total) if total > 0 => range_start
      .saturating_add(session.slice_size)
      .saturating_sub(1)
      .min(total - 1),
    _ => range_start
      .saturating_add(session.slice_size)
      .saturating_sub(1),
  };

  let mut req_headers = session.base_headers.clone();
  req_headers.push((
    "range".to_string(),
    format!("bytes={range_start}-{range_end}"),
  ));
  let is_reval = reval_etag.is_some() || reval_lm.is_some();
  if let Some(ref etag) = reval_etag {
    req_headers.push(("if-none-match".to_string(), etag.clone()));
  }
  if let Some(ref lm) = reval_lm {
    req_headers.push(("if-modified-since".to_string(), lm.clone()));
  }

  let Some(mut tunnel_res) = dispatch_slice_request(session, req_headers).await else {
    return SliceFetchOutcome::OriginFailed;
  };

  // Apply site response header edits so Cache-Control overrides are honored.
  tunnel_res.headers = cfg.sites.response_headers(
    session.ctx.host.as_deref(),
    session
      .ctx
      .uri_str
      .split('?')
      .next()
      .unwrap_or(&session.ctx.uri_str),
    std::mem::take(&mut tunnel_res.headers),
  );

  // Per-slice 304 Not Modified: refresh this slice in-place, zero body transfer!
  if tunnel_res.status == 304 && is_reval {
    let disk = session.disk.clone();
    let skey_r = skey.clone();
    let res_hdrs = tunnel_res.headers.clone();
    let ctx_clone = session.ctx.clone();
    let stored_meta = tokio::task::spawn_blocking({
      let disk = disk.clone();
      let skey = skey.clone();
      move || disk.stored_entry_meta(&skey)
    })
    .await
    .ok()
    .flatten();
    if let Some((_, stored_headers)) = stored_meta {
      let merged = crate::cache::merge_revalidated_headers(&stored_headers, &res_hdrs);
      let (new_ttl, new_swr) = match decide_response_caching(200, &merged, &ctx_clone) {
        ResponseCacheDecision::Store { ttl, swr, .. } => (ttl, swr),
        ResponseCacheDecision::Bypass => (Duration::ZERO, Duration::ZERO),
      };
      let refreshed = tokio::task::spawn_blocking(move || {
        disk.refresh_revalidated(&skey_r, &res_hdrs, new_ttl, new_swr)
      })
      .await
      .ok()
      .flatten();
      if let Some(hit) = refreshed
        && let Some(ready) = ready_from_hit(session, hit, "revalidated", known_entity_size).await
      {
        if etag_conflicts(expected_etag, ready.origin_etag.as_deref()) {
          purge_parent_async(&session.disk, &session.ctx.cache_key).await;
          return SliceFetchOutcome::EtagMismatch;
        }
        return SliceFetchOutcome::Ready(ready);
      }
    }
    return SliceFetchOutcome::OriginFailed;
  }

  // Non-206 (e.g. 200 OK from an origin that does not support Range, or 404/416).
  if tunnel_res.status != 206 {
    return SliceFetchOutcome::NonSliceResponse(tunnel_res);
  }

  let Some((cr_start, cr_end, entity_size)) = tunnel_res
    .headers
    .iter()
    .find(|(k, _)| k.eq_ignore_ascii_case("content-range"))
    .and_then(|(_, v)| parse_content_range(v))
  else {
    return SliceFetchOutcome::NonSliceResponse(tunnel_res);
  };
  if cr_start != range_start || cr_end > range_end {
    return SliceFetchOutcome::NonSliceResponse(tunnel_res);
  }

  let validators = crate::cache::extract_origin_validators(&tunnel_res.headers);
  if etag_conflicts(expected_etag, validators.etag.as_deref()) {
    purge_parent_async(&session.disk, &session.ctx.cache_key).await;
    return SliceFetchOutcome::EtagMismatch;
  }
  if let Some(known) = known_entity_size
    && known != entity_size
  {
    purge_parent_async(&session.disk, &session.ctx.cache_key).await;
    return SliceFetchOutcome::EtagMismatch;
  }

  let (ttl, swr) = match decide_response_caching(200, &tunnel_res.headers, &session.ctx) {
    ResponseCacheDecision::Store { ttl, swr, .. } => (ttl, swr),
    ResponseCacheDecision::Bypass => {
      // Origin explicitly forbade caching (e.g. `Cache-Control: no-store` / `private`).
      return SliceFetchOutcome::NonSliceResponse(tunnel_res);
    }
  };

  // Write the slice body straight to a disk temp file via CacheTeeWriter::disk.
  let max_slice = session.slice_size.min(cfg.cache_persistent_max_file_bytes);
  let mut tee = CacheTeeWriter::disk(session.disk.root(), max_slice, false).await;
  if let Some(mut rx) = tunnel_res.stream_rx.take() {
    while let Some(item) = rx.recv().await {
      match item {
        Ok(BodyFrame::Data(bytes)) => tee.write_chunk(&bytes).await,
        Ok(BodyFrame::Trailers(_)) | Err(_) => {
          tee.abandon();
          return SliceFetchOutcome::OriginFailed;
        }
      }
    }
  } else {
    use base64::prelude::*;
    let body: axum::body::Bytes = match tunnel_res.body_raw.take() {
      Some(raw) => raw,
      None => tunnel_res
        .body
        .as_deref()
        .and_then(|b| BASE64_STANDARD.decode(b).ok())
        .unwrap_or_default()
        .into(),
    };
    tee.write_chunk(&body).await;
  }

  let TeeFinished::Disk {
    tmp_path, body_len, ..
  } = tee.finish().await
  else {
    return SliceFetchOutcome::OriginFailed;
  };

  let expected_len = cr_end.saturating_sub(cr_start).saturating_add(1);
  if body_len != expected_len {
    let _ = std::fs::remove_file(&tmp_path);
    return SliceFetchOutcome::OriginFailed;
  }

  let surrogate_keys = crate::cache::response_surrogate_keys(&tunnel_res.headers);
  let clean_headers: Vec<(String, String)> = tunnel_res
    .headers
    .into_iter()
    .filter(|(k, _)| !k.eq_ignore_ascii_case("content-range"))
    .collect();
  let origin_etag = validators.etag.clone();
  let commit = DiskCommit {
    key: skey,
    parent_key: session.ctx.cache_key.clone(),
    slice_index: slice_idx as i64,
    entity_size,
    host: session.ctx.host.clone().unwrap_or_default(),
    uri: session.ctx.uri_str.clone(),
    status: 200,
    headers: clean_headers.clone(),
    body_len,
    ttl,
    swr,
    resilient: session.ctx.offline,
    revalidate: session.ctx.revalidate,
    surrogate_keys,
    validators,
  };

  let disk = session.disk.clone();
  let max_bytes = cfg.cache_persistent_max_bytes;
  let max_file = cfg.cache_persistent_max_file_bytes;
  let lease = tokio::task::spawn_blocking(move || {
    disk.commit_temp_file_and_lease(&tmp_path, commit, max_bytes, max_file)
  })
  .await
  .ok()
  .flatten();

  let Some(lease) = lease else {
    return SliceFetchOutcome::OriginFailed;
  };
  SliceFetchOutcome::Ready(ReadySlice {
    lease,
    body_len,
    entity_size,
    headers: clean_headers,
    origin_etag,
    cache_status: "miss",
  })
}

async fn ready_from_hit(
  session: &SliceSession,
  hit: crate::cache::CacheHit,
  cache_status: &'static str,
  known_entity_size: Option<u64>,
) -> Option<ReadySlice> {
  let CacheBody::Disk { lease, len } = hit.body else {
    return None;
  };
  let origin_etag = crate::cache::extract_origin_validators(&hit.headers).etag;
  let entity_size = match known_entity_size {
    Some(sz) => sz,
    None => {
      let disk = session.disk.clone();
      let pk = session.ctx.cache_key.clone();
      tokio::task::spawn_blocking(move || disk.slice_group_meta(&pk))
        .await
        .ok()
        .flatten()?
        .entity_size
    }
  };
  Some(ReadySlice {
    lease,
    body_len: len,
    entity_size,
    headers: hit.headers,
    origin_etag,
    cache_status,
  })
}

fn etag_conflicts(expected: Option<&str>, actual: Option<&str>) -> bool {
  match (expected, actual) {
    (Some(e), Some(a)) => e.trim() != a.trim(),
    _ => false,
  }
}

async fn purge_parent_async(disk: &Arc<DiskCache>, parent_key: &str) {
  let d = disk.clone();
  let pk = parent_key.to_string();
  let _ = tokio::task::spawn_blocking(move || d.purge_parent(&pk)).await;
}

async fn dispatch_slice_request(
  session: &SliceSession,
  headers: Vec<(String, String)>,
) -> Option<TunnelResponse> {
  if let Some(ref target) = session.server_side_target {
    return tokio::time::timeout(
      session.response_timeout,
      super::forward::server_side::fetch(
        session.state.clone(),
        target,
        "GET",
        &session.uri,
        headers,
        super::forward::server_side::RequestBody::Buffered(Vec::new()),
      ),
    )
    .await
    .ok()
    .flatten();
  }

  let req_id = uuid::Uuid::new_v4().to_string();
  let (tx, rx) = oneshot::channel::<TunnelResponse>();
  session.state.pending_requests.lock().await.insert(
    req_id.clone(),
    PendingRequest {
      tx,
      client_id: session.client_id.clone(),
    },
  );
  let _guard = crate::state::PendingGuard::new(
    session.state.clone(),
    crate::state::PendingMap::Requests,
    req_id.clone(),
  );
  let msg = TunnelMessage::Request {
    id: req_id.clone(),
    service: session.service_name.clone(),
    method: "GET".to_string(),
    uri: session.uri.clone(),
    headers,
    body: None,
  };
  let json = serde_json::to_string(&msg).ok()?;
  if session
    .client_tx
    .send(Message::Text(json.into()))
    .await
    .is_err()
  {
    return None;
  }
  tokio::time::timeout(session.response_timeout, rx)
    .await
    .ok()
    .and_then(Result::ok)
}

/// Serves a non-206 origin response (such as `200 OK` when an origin does not
/// support `Range`, or `404`/`416`) without re-fetching it. When the response
/// is `200 OK` and cacheable, stores it in the full-object persistent cache.
#[allow(clippy::too_many_arguments)]
async fn serve_non_slice_fallback(
  state: &Arc<AppState>,
  selected: &SelectedClient,
  ctx: &ResolvedRequestCache,
  mut tunnel_res: TunnelResponse,
  method_str: &str,
  uri_str: &str,
  request_host: Option<&str>,
  start_time: Instant,
) -> Response {
  let status_code =
    StatusCode::from_u16(tunnel_res.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
  let mut builder = Response::builder()
    .status(status_code)
    .header("x-aperio-cache", "miss");

  let mut visitor_headers = tunnel_res.headers.clone();
  crate::cache::apply_browser_ttl(&mut visitor_headers, ctx.browser_ttl());
  for (k, v) in visitor_headers.iter() {
    let lower = k.to_ascii_lowercase();
    if matches!(
      lower.as_str(),
      "connection" | "keep-alive" | "transfer-encoding"
    ) {
      continue;
    }
    if let (Ok(name), Ok(val)) = (
      HeaderName::from_bytes(k.as_bytes()),
      HeaderValue::from_str(v),
    ) {
      builder = builder.header(name, val);
    }
  }

  let (wire_bytes, body) = if let Some(chunk_rx) = tunnel_res.stream_rx.take() {
    if ctx.head_only {
      (0u64, Body::empty())
    } else {
      let body = wrap_stream_with_cache_tee(
        state.clone(),
        Some(ctx.clone()),
        tunnel_res.status,
        &tunnel_res.headers,
        chunk_rx,
        None,
        None,
      )
      .await;
      (0u64, body)
    }
  } else {
    use base64::prelude::*;
    let bytes: axum::body::Bytes = match tunnel_res.body_raw.take() {
      Some(raw) => raw,
      None => tunnel_res
        .body
        .as_deref()
        .and_then(|b| BASE64_STANDARD.decode(b).ok())
        .unwrap_or_default()
        .into(),
    };
    let _ =
      store_buffered_response(state, ctx, tunnel_res.status, &tunnel_res.headers, &bytes).await;
    if ctx.head_only {
      (0u64, Body::empty())
    } else {
      (bytes.len() as u64, Body::from(bytes))
    }
  };

  record_slice_telemetry(
    state,
    selected,
    method_str,
    uri_str,
    request_host,
    tunnel_res.status,
    wire_bytes,
    start_time,
  )
  .await;
  builder
    .body(body)
    .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, "slice fallback error").into_response())
}

fn build_slice_origin_headers(
  state: &AppState,
  headers: &HeaderMap,
  uri_path: &str,
  request_host: Option<&str>,
  ignore_cookies: bool,
  visitor: Option<&VisitorIdentity>,
) -> Vec<(String, String)> {
  let carried_names = carried_identity_names(state);
  let consumed_auth = visitor.is_some_and(|v| v.consumed_authorization);
  let mut out = Vec::new();
  for (k, v) in headers.iter() {
    let Ok(val_str) = v.to_str() else {
      continue;
    };
    let lower = k.as_str().to_ascii_lowercase();
    if header_is_aperios(k.as_str(), &carried_names, consumed_auth) {
      continue;
    }
    if matches!(
      lower.as_str(),
      "range" | "if-range" | "if-none-match" | "if-modified-since"
    ) {
      continue;
    }
    if lower == "cookie" {
      if ignore_cookies {
        continue;
      }
      let filtered = cookies_without_aperios(val_str);
      if !filtered.is_empty() {
        out.push((k.to_string(), filtered));
      }
      continue;
    }
    out.push((k.to_string(), val_str.to_string()));
  }
  state
    .config()
    .sites
    .request_headers(request_host, uri_path, out)
}

fn unsatisfiable_response(entity_size: u64) -> Response {
  Response::builder()
    .status(StatusCode::RANGE_NOT_SATISFIABLE)
    .header("content-range", format!("bytes */{entity_size}"))
    .header("content-length", "0")
    .body(Body::empty())
    .unwrap_or_else(|_| StatusCode::RANGE_NOT_SATISFIABLE.into_response())
}

fn build_304_response(
  slice: &ReadySlice,
  browser_ttl: Option<aperio_config::units::Span>,
) -> Response {
  let mut builder = Response::builder()
    .status(StatusCode::NOT_MODIFIED)
    .header("x-aperio-cache", slice.cache_status)
    .header("x-aperio-cache-tier", "persistent");
  let mut hdrs = slice.headers.clone();
  crate::cache::apply_browser_ttl(&mut hdrs, browser_ttl);
  for (k, v) in hdrs.iter() {
    let lower = k.to_ascii_lowercase();
    if !matches!(
      lower.as_str(),
      "etag" | "cache-control" | "expires" | "last-modified" | "vary"
    ) {
      continue;
    }
    if let (Ok(name), Ok(val)) = (
      HeaderName::from_bytes(k.as_bytes()),
      HeaderValue::from_str(v),
    ) {
      builder = builder.header(name, val);
    }
  }
  builder
    .body(Body::empty())
    .unwrap_or_else(|_| StatusCode::NOT_MODIFIED.into_response())
}

#[allow(clippy::too_many_arguments)]
async fn record_slice_telemetry(
  state: &Arc<AppState>,
  selected: &SelectedClient,
  method_str: &str,
  uri_str: &str,
  request_host: Option<&str>,
  status: u16,
  body_len: u64,
  start_time: Instant,
) {
  let duration = start_time.elapsed();
  {
    let mut stats = state.stats.lock().await;
    stats.total_requests += 1;
    if status >= 500 {
      stats.failed_requests += 1;
    } else {
      stats.successful_requests += 1;
    }
    stats.total_bytes_transferred += body_len;
  }
  state.persistent_stats.lock().await.record_request_labeled(
    status < 500,
    0,
    body_len,
    duration.as_millis() as u64,
    Some(selected.token_name.as_deref().unwrap_or("master")),
    request_host,
    selected.org_id.as_deref(),
  );
  log_request_success(
    state,
    uuid::Uuid::new_v4().to_string(),
    method_str,
    uri_str,
    status,
    duration,
    request_host,
    Some(&selected.id),
    selected.token_name.as_deref(),
    selected.org_id.clone(),
  )
  .await;
  telemetry::record_status(&tracing::Span::current(), status);
}

#[cfg(test)]
#[path = "cache_slice_tests.rs"]
mod tests;
