//! The server-side response cache on the request path: rule resolution,
//! single-flight coalescing, conditional origin `304` revalidation, streaming
//! tee-to-cache (memory + persistent disk), SWR background refresh, and
//! turning cached hits (including `HEAD` and `Range`) into visitor responses.

use aperio_config::units::Span;
use aperio_config::{CacheStorage, RangeMode, RangePolicy, ServiceCache, TtlPolicy, VaryPolicy};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::cache::{
  CacheHit, CacheTeeWriter, CacheTier, DiskCache, DiskCommit, MemInsert, OriginValidators,
  ResponseCacheDecision, TeeFinished,
};
use crate::routing::select::SelectedClient;
use crate::state::{AppState, BodyFrame, StreamSlot};

/// Single-flight leadership over one cache key: held by the first request
/// that misses the cache for a coalescable GET while followers wait. Drop
/// removes the key from the in-flight table and (by dropping the watch
/// sender) wakes every waiting follower, on all exit paths.
pub(crate) struct CacheSingleFlight {
  pub(crate) state: Arc<AppState>,
  pub(crate) key: String,
  pub(crate) _done: tokio::sync::watch::Sender<bool>,
}

impl Drop for CacheSingleFlight {
  fn drop(&mut self) {
    if let Ok(mut inflight) = self.state.cache_inflight.lock() {
      inflight.remove(&self.key);
    }
  }
}

/// Origin validator context carried from an expired cache entry into the
/// origin request so Aperio can send `If-None-Match` / `If-Modified-Since`
/// and handle `304 Not Modified` with zero body transfer.
#[derive(Clone, Debug)]
pub(crate) struct RevalidationCtx {
  pub(crate) tier: CacheTier,
  pub(crate) origin_etag: Option<String>,
  pub(crate) origin_last_modified: Option<String>,
}

/// Effective cache settings resolved for one visitor request.
#[derive(Clone)]
pub(crate) struct ResolvedRequestCache {
  pub(crate) cache_key: String,
  pub(crate) host: Option<String>,
  pub(crate) uri_str: String,
  pub(crate) head_only: bool,
  pub(crate) storage: CacheStorage,
  pub(crate) offline: bool,
  pub(crate) revalidate: bool,
  pub(crate) ignore_cookies: bool,
  pub(crate) ttl: Option<TtlPolicy>,
  pub(crate) vary: Option<VaryPolicy>,
  pub(crate) range: Option<RangePolicy>,
  pub(crate) revalidation: Option<RevalidationCtx>,
  pub(crate) visitor_headers: HeaderMap,
}

impl ResolvedRequestCache {
  /// Configured browser TTL override (`ttl.browser`), if any.
  pub(crate) fn browser_ttl(&self) -> Option<Span> {
    self.ttl.as_ref().and_then(|t| t.browser)
  }

  /// Slice size when this request qualifies for aligned range-slice caching.
  pub(crate) fn slice_mode(&self) -> Option<u64> {
    let (mode, size) = self.range.as_ref()?.resolved();
    (mode == RangeMode::Slice).then_some(size)
  }
}

/// Resolves the effective cache policy for one visitor request, returning
/// `None` when the server cache is off, the service/rule disables caching for
/// this path, or the request headers disqualify caching.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_request_cache(
  state: &AppState,
  selected: &SelectedClient,
  method_str: &str,
  uri_str: &str,
  _uri_path: &str,
  request_host: Option<&str>,
  headers: &HeaderMap,
  visitor: Option<&VisitorIdentity>,
) -> Option<ResolvedRequestCache> {
  if !state.config().cache_enabled {
    return None;
  }
  if visitor.is_some_and(|v| v.forward_client_id.is_some()) {
    return None;
  }

  let policy = match selected.cache_policy.as_ref() {
    Some(p) => std::borrow::Cow::Borrowed(p),
    None if selected.cache => std::borrow::Cow::Owned(ServiceCache {
      enabled: Some(true),
      offline: Some(selected.resilience),
      ..Default::default()
    }),
    None => return None,
  };

  let resolved = policy.resolve(method_str, uri_str, |name| {
    headers.get(name).and_then(|v| v.to_str().ok())
  });
  if !resolved.enabled {
    return None;
  }

  // `range: off` bypasses cache for Range requests so the origin answers
  // partial requests directly.
  if resolved
    .range
    .is_some_and(|r| r.resolved().0 == RangeMode::Off)
    && headers.contains_key("range")
  {
    return None;
  }

  if !crate::cache::request_cacheable_with_rule(method_str, headers, resolved.ignore_cookies) {
    return None;
  }

  let vary_fp = crate::cache::vary_lookup_fingerprint(headers, resolved.vary);
  let cache_key = crate::cache::build_cache_key(
    selected.org_id.as_deref(),
    request_host,
    uri_str,
    resolved.query,
    vary_fp.as_deref(),
  );

  Some(ResolvedRequestCache {
    cache_key,
    host: request_host.map(str::to_string),
    uri_str: uri_str.to_string(),
    head_only: method_str.eq_ignore_ascii_case("HEAD"),
    storage: resolved.storage,
    offline: resolved.offline,
    revalidate: resolved.revalidate,
    ignore_cookies: resolved.ignore_cookies,
    ttl: resolved.ttl.cloned(),
    vary: resolved.vary.cloned(),
    range: resolved.range.cloned(),
    revalidation: None,
    visitor_headers: headers.clone(),
  })
}

/// Replaces any visitor conditional/range headers with the cached entry's
/// origin validators so the origin answers `304 Not Modified` for our stored
/// representation.
pub(crate) fn apply_revalidation_headers(
  headers: &mut Vec<(String, String)>,
  rev: &RevalidationCtx,
) {
  headers.retain(|(k, _)| {
    !matches!(
      k.to_ascii_lowercase().as_str(),
      "if-none-match" | "if-modified-since" | "range" | "if-range"
    )
  });
  if let Some(ref etag) = rev.origin_etag {
    headers.push(("if-none-match".to_string(), etag.clone()));
  }
  if let Some(ref lm) = rev.origin_last_modified {
    headers.push(("if-modified-since".to_string(), lm.clone()));
  }
}

/// Evaluates an origin response against the resolved rule and server negative
/// TTL setting.
pub(crate) fn decide_response_caching(
  status: u16,
  headers: &[(String, String)],
  ctx: &ResolvedRequestCache,
) -> ResponseCacheDecision {
  let neg = crate::live::current().cache.negative_ttl.0;
  crate::cache::evaluate_response_cacheability(
    status,
    headers,
    ctx.ttl.as_ref(),
    ctx.vary.as_ref(),
    ctx.revalidate,
    neg,
  )
}

/// Refreshes an expired cache entry in-place after an origin `304 Not
/// Modified` response, evaluating the new TTL on the merged header set so
/// omitted `Cache-Control` headers keep their stored lifetime per RFC 9111.
pub(crate) async fn handle_origin_304(
  state: &Arc<AppState>,
  ctx: &ResolvedRequestCache,
  rev: &RevalidationCtx,
  res_304_headers: &[(String, String)],
) -> Option<CacheHit> {
  let (stored_status, stored_headers) = {
    let cache = state.response_cache.lock().await;
    cache.stored_entry_meta(rev.tier, &ctx.cache_key)?
  };
  let merged = crate::cache::merge_revalidated_headers(&stored_headers, res_304_headers);
  let (new_ttl, new_swr) = match decide_response_caching(stored_status, &merged, ctx) {
    ResponseCacheDecision::Store { ttl, swr, .. } => (ttl, swr),
    // Origin answered 304 (confirming the copy is still valid), even if the
    // merged headers have no explicit TTL; keep zero TTL so the next hit
    // validates again rather than dropping the entry.
    ResponseCacheDecision::Bypass => (Duration::ZERO, Duration::ZERO),
  };

  match rev.tier {
    CacheTier::Memory => state.response_cache.lock().await.refresh_revalidated(
      CacheTier::Memory,
      &ctx.cache_key,
      res_304_headers,
      new_ttl,
      new_swr,
    ),
    CacheTier::Persistent => {
      let disk = state.response_cache.lock().await.disk_handle()?;
      let key = ctx.cache_key.clone();
      let hdrs = res_304_headers.to_vec();
      tokio::task::spawn_blocking(move || disk.refresh_revalidated(&key, &hdrs, new_ttl, new_swr))
        .await
        .ok()
        .flatten()
    }
  }
}

/// Stores a buffered origin response into the configured tier(s) when
/// cacheable. Returns `true` when the response was stored.
pub(crate) async fn store_buffered_response(
  state: &Arc<AppState>,
  ctx: &ResolvedRequestCache,
  status: u16,
  headers: &[(String, String)],
  body: &axum::body::Bytes,
) -> bool {
  if ctx.head_only {
    return false;
  }
  let ResponseCacheDecision::Store { ttl, swr, .. } = decide_response_caching(status, headers, ctx)
  else {
    return false;
  };

  let cfg = state.config();
  let validators = crate::cache::extract_origin_validators(headers);
  let surrogate_keys = crate::cache::response_surrogate_keys(headers);
  let body_len = body.len() as u64;

  let disk = if cfg.cache_persistent_enabled
    && matches!(ctx.storage, CacheStorage::Persistent | CacheStorage::Auto)
  {
    state.response_cache.lock().await.disk_handle()
  } else {
    None
  };

  let use_disk = match ctx.storage {
    CacheStorage::Persistent => disk.is_some(),
    CacheStorage::Auto => disk.is_some() && body_len > cfg.cache_max_object_bytes,
    CacheStorage::Memory => false,
  };

  if use_disk {
    let Some(disk) = disk else {
      return false;
    };
    let mut stored_headers = headers.to_vec();
    if !stored_headers
      .iter()
      .any(|(k, _)| k.eq_ignore_ascii_case("etag"))
    {
      stored_headers.push(("etag".to_string(), crate::cache::synthesize_etag(body)));
    }
    let commit = DiskCommit {
      key: ctx.cache_key.clone(),
      parent_key: String::new(),
      slice_index: 0,
      entity_size: body_len,
      host: ctx.host.clone().unwrap_or_default(),
      uri: ctx.uri_str.clone(),
      status,
      headers: stored_headers,
      body_len,
      ttl,
      swr,
      resilient: ctx.offline,
      revalidate: ctx.revalidate,
      surrogate_keys,
      validators,
    };
    let bytes = body.clone();
    let max_bytes = cfg.cache_persistent_max_bytes;
    let max_file = cfg.cache_persistent_max_file_bytes;
    return tokio::task::spawn_blocking(move || {
      disk.insert_bytes(&bytes, commit, max_bytes, max_file)
    })
    .await
    .unwrap_or(false);
  }

  state.response_cache.lock().await.insert_memory(MemInsert {
    key: ctx.cache_key.clone(),
    host: ctx.host.clone().unwrap_or_default(),
    uri: ctx.uri_str.clone(),
    status,
    headers: headers.to_vec(),
    body: body.clone(),
    ttl,
    max_bytes: cfg.cache_max_bytes,
    max_object_bytes: cfg.cache_max_object_bytes,
    resilient: ctx.offline,
    revalidate: ctx.revalidate,
    swr,
    surrogate_keys,
    validators,
  })
}

/// Metadata carried into the streaming tee unfold state so clean EOF commits
/// the streamed body to memory or persistent disk without delaying TTFB.
struct StreamTeeCommit {
  state: Arc<AppState>,
  disk: Option<Arc<DiskCache>>,
  ctx: ResolvedRequestCache,
  status: u16,
  headers: Vec<(String, String)>,
  ttl: Duration,
  swr: Duration,
  surrogate_keys: Vec<String>,
  validators: OriginValidators,
}

/// Wraps a streamed origin body (`chunk_rx`) with a zero-TTFB tee into the
/// response cache when the response is cacheable, returning the visitor-facing
/// `Body`. Holds `single_flight` until the streamed body finishes committing
/// (or aborts) so concurrent followers coalesce cleanly.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn wrap_stream_with_cache_tee(
  state: Arc<AppState>,
  cache_ctx: Option<ResolvedRequestCache>,
  status: u16,
  headers: &[(String, String)],
  chunk_rx: tokio::sync::mpsc::Receiver<Result<BodyFrame, std::io::Error>>,
  stream_slot: Option<StreamSlot>,
  single_flight: Option<CacheSingleFlight>,
) -> Body {
  let Some(ctx) = cache_ctx.filter(|c| !c.head_only) else {
    drop(single_flight);
    return passthrough_stream(chunk_rx, stream_slot);
  };

  let ResponseCacheDecision::Store { ttl, swr, .. } =
    decide_response_caching(status, headers, &ctx)
  else {
    drop(single_flight);
    return passthrough_stream(chunk_rx, stream_slot);
  };

  let cfg = state.config();
  let declared_len = headers
    .iter()
    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
    .and_then(|(_, v)| v.trim().parse::<u64>().ok());

  let disk = if cfg.cache_persistent_enabled
    && matches!(ctx.storage, CacheStorage::Persistent | CacheStorage::Auto)
  {
    state.response_cache.lock().await.disk_handle()
  } else {
    None
  };

  let synth_etag = !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("etag"));
  let tee = match ctx.storage {
    CacheStorage::Memory => {
      if declared_len.is_some_and(|l| l > cfg.cache_max_object_bytes) {
        drop(single_flight);
        return passthrough_stream(chunk_rx, stream_slot);
      }
      CacheTeeWriter::memory(cfg.cache_max_object_bytes as usize, synth_etag)
    }
    CacheStorage::Persistent => match disk.as_ref() {
      Some(d) => {
        if declared_len.is_some_and(|l| l > cfg.cache_persistent_max_file_bytes) {
          drop(single_flight);
          return passthrough_stream(chunk_rx, stream_slot);
        }
        CacheTeeWriter::disk(d.root(), cfg.cache_persistent_max_file_bytes, synth_etag).await
      }
      None => {
        if declared_len.is_some_and(|l| l > cfg.cache_max_object_bytes) {
          drop(single_flight);
          return passthrough_stream(chunk_rx, stream_slot);
        }
        CacheTeeWriter::memory(cfg.cache_max_object_bytes as usize, synth_etag)
      }
    },
    CacheStorage::Auto => match disk.as_ref() {
      Some(d) => {
        if declared_len.is_some_and(|l| l > cfg.cache_persistent_max_file_bytes) {
          drop(single_flight);
          return passthrough_stream(chunk_rx, stream_slot);
        }
        CacheTeeWriter::auto(
          cfg.cache_max_object_bytes as usize,
          d.root(),
          cfg.cache_persistent_max_file_bytes,
          synth_etag,
        )
      }
      None => {
        if declared_len.is_some_and(|l| l > cfg.cache_max_object_bytes) {
          drop(single_flight);
          return passthrough_stream(chunk_rx, stream_slot);
        }
        CacheTeeWriter::memory(cfg.cache_max_object_bytes as usize, synth_etag)
      }
    },
  };

  let validators = crate::cache::extract_origin_validators(headers);
  let commit = StreamTeeCommit {
    state,
    disk,
    ctx,
    status,
    headers: headers.to_vec(),
    ttl,
    swr,
    surrogate_keys: crate::cache::response_surrogate_keys(headers),
    validators,
  };

  // Pump `chunk_rx` in a dedicated task rather than coupling commit to the
  // visitor `Body` stream being polled past the final byte. With a known
  // `Content-Length`, hyper stops polling the response body the moment the
  // last byte is emitted and drops the stream without polling for `None`; a
  // spawned pump still observes `chunk_rx` closing cleanly on `ResponseEnd`,
  // commits the staged memory/disk entry, and only then releases
  // `single_flight` (so an immediate follow-up request coalesces onto the
  // newly committed entry) and closes `out_tx`.
  let (out_tx, out_rx) = tokio::sync::mpsc::channel::<Result<BodyFrame, std::io::Error>>(32);
  tokio::spawn(async move {
    let mut chunk_rx = chunk_rx;
    let mut tee = Some(tee);
    let mut single_flight = single_flight;
    let mut aborted = false;

    while let Some(item) = chunk_rx.recv().await {
      match item {
        Ok(BodyFrame::Data(bytes)) => {
          if bytes.is_empty() {
            continue;
          }
          if let Some(ref mut t) = tee {
            t.write_chunk(&bytes).await;
          }
          if out_tx.send(Ok(BodyFrame::Data(bytes))).await.is_err() {
            // Visitor disconnected mid-stream while more body bytes are still
            // arriving: abort caching and drop `chunk_rx` to stop upstream.
            aborted = true;
            if let Some(mut t) = tee.take() {
              t.abandon();
            }
            single_flight.take();
            break;
          }
        }
        Ok(BodyFrame::Trailers(trailers)) => {
          aborted = true;
          if let Some(mut t) = tee.take() {
            t.abandon();
          }
          single_flight.take();
          let _ = out_tx.send(Ok(BodyFrame::Trailers(trailers))).await;
        }
        Err(e) => {
          aborted = true;
          if let Some(mut t) = tee.take() {
            t.abandon();
          }
          single_flight.take();
          let _ = out_tx.send(Err(e)).await;
          break;
        }
      }
    }

    if !aborted && let Some(t) = tee.take() {
      commit_finished_tee(t.finish().await, commit).await;
    }
    drop(single_flight);
    drop(out_tx);
  });

  passthrough_stream(out_rx, stream_slot)
}

async fn commit_finished_tee(finished: TeeFinished, mut commit: StreamTeeCommit) {
  let cfg = commit.state.config();
  match finished {
    TeeFinished::Memory {
      body,
      synthesized_etag,
    } => {
      if let Some(tag) = synthesized_etag
        && !commit
          .headers
          .iter()
          .any(|(k, _)| k.eq_ignore_ascii_case("etag"))
      {
        commit.headers.push(("etag".to_string(), tag));
      }
      commit
        .state
        .response_cache
        .lock()
        .await
        .insert_memory(MemInsert {
          key: commit.ctx.cache_key,
          host: commit.ctx.host.unwrap_or_default(),
          uri: commit.ctx.uri_str,
          status: commit.status,
          headers: commit.headers,
          body,
          ttl: commit.ttl,
          max_bytes: cfg.cache_max_bytes,
          max_object_bytes: cfg.cache_max_object_bytes,
          resilient: commit.ctx.offline,
          revalidate: commit.ctx.revalidate,
          swr: commit.swr,
          surrogate_keys: commit.surrogate_keys,
          validators: commit.validators,
        });
    }
    TeeFinished::Disk {
      tmp_path,
      body_len,
      synthesized_etag,
    } => {
      let Some(disk) = commit.disk else {
        let _ = std::fs::remove_file(&tmp_path);
        return;
      };
      if let Some(tag) = synthesized_etag
        && !commit
          .headers
          .iter()
          .any(|(k, _)| k.eq_ignore_ascii_case("etag"))
      {
        commit.headers.push(("etag".to_string(), tag));
      }
      let disk_commit = DiskCommit {
        key: commit.ctx.cache_key,
        parent_key: String::new(),
        slice_index: 0,
        entity_size: body_len,
        host: commit.ctx.host.unwrap_or_default(),
        uri: commit.ctx.uri_str,
        status: commit.status,
        headers: commit.headers,
        body_len,
        ttl: commit.ttl,
        swr: commit.swr,
        resilient: commit.ctx.offline,
        revalidate: commit.ctx.revalidate,
        surrogate_keys: commit.surrogate_keys,
        validators: commit.validators,
      };
      let max_bytes = cfg.cache_persistent_max_bytes;
      let max_file = cfg.cache_persistent_max_file_bytes;
      let _ = tokio::task::spawn_blocking(move || {
        disk.commit_temp_file(&tmp_path, disk_commit, max_bytes, max_file)
      })
      .await;
    }
    TeeFinished::Abandoned => {}
  }
}

fn passthrough_stream(
  chunk_rx: tokio::sync::mpsc::Receiver<Result<BodyFrame, std::io::Error>>,
  stream_slot: Option<StreamSlot>,
) -> Body {
  let stream = futures_util::stream::unfold((chunk_rx, stream_slot), |(mut rx, slot)| async move {
    rx.recv()
      .await
      .map(|item| (frame_from_body_item(item), (rx, slot)))
  });
  Body::new(http_body_util::StreamBody::new(stream))
}

/// Parameters for one background SWR revalidation task.
pub(crate) struct SwrRevalidationCtx {
  pub(crate) state: Arc<AppState>,
  pub(crate) cache_ctx: ResolvedRequestCache,
  pub(crate) uri: String,
  pub(crate) headers: Vec<(String, String)>,
  pub(crate) client_id: String,
  pub(crate) client_tx: tokio::sync::mpsc::Sender<Message>,
  pub(crate) service_name: Option<String>,
  pub(crate) server_side_target: Option<String>,
  pub(crate) tier: CacheTier,
  pub(crate) origin_etag: Option<String>,
  pub(crate) origin_last_modified: Option<String>,
}

/// Background stale-while-revalidate refresh: sends a conditional GET (when
/// the stale entry has an origin validator) through the tunnel or server-side
/// target, handling both `304 Not Modified` (in-place refresh) and buffered or
/// streamed `200` responses (memory or persistent disk).
pub(crate) fn spawn_swr_revalidation(mut swr: SwrRevalidationCtx) {
  tokio::spawn(async move {
    let rev = RevalidationCtx {
      tier: swr.tier,
      origin_etag: swr.origin_etag.take(),
      origin_last_modified: swr.origin_last_modified.take(),
    };
    if rev.origin_etag.is_some() || rev.origin_last_modified.is_some() {
      apply_revalidation_headers(&mut swr.headers, &rev);
    }

    let timeout = swr.state.config().gateway_response_timeout;
    let tunnel_res = if let Some(ref target) = swr.server_side_target {
      tokio::time::timeout(
        timeout,
        super::forward::server_side::fetch(
          swr.state.clone(),
          target,
          "GET",
          &swr.uri,
          swr.headers.clone(),
          super::forward::server_side::RequestBody::Buffered(Vec::new()),
        ),
      )
      .await
      .ok()
      .flatten()
    } else {
      let revalidate_id = uuid::Uuid::new_v4().to_string();
      let (tx_response, rx_response) = oneshot::channel::<TunnelResponse>();
      swr.state.pending_requests.lock().await.insert(
        revalidate_id.clone(),
        PendingRequest {
          tx: tx_response,
          client_id: swr.client_id.clone(),
        },
      );
      let msg = TunnelMessage::Request {
        id: revalidate_id.clone(),
        service: swr.service_name.clone(),
        method: "GET".to_string(),
        uri: swr.uri.clone(),
        headers: swr.headers.clone(),
        body: None,
      };
      let Ok(json) = serde_json::to_string(&msg) else {
        swr
          .state
          .pending_requests
          .lock()
          .await
          .remove(&revalidate_id);
        return;
      };
      if swr
        .client_tx
        .send(Message::Text(json.into()))
        .await
        .is_err()
      {
        swr
          .state
          .pending_requests
          .lock()
          .await
          .remove(&revalidate_id);
        return;
      }
      let res = tokio::time::timeout(timeout, rx_response)
        .await
        .ok()
        .and_then(Result::ok);
      swr
        .state
        .pending_requests
        .lock()
        .await
        .remove(&revalidate_id);
      res
    };

    let Some(mut tunnel_res) = tunnel_res else {
      return;
    };

    if tunnel_res.status == 304 && (rev.origin_etag.is_some() || rev.origin_last_modified.is_some())
    {
      let _ = handle_origin_304(&swr.state, &swr.cache_ctx, &rev, &tunnel_res.headers).await;
      return;
    }

    if let Some(mut rx) = tunnel_res.stream_rx.take() {
      let ResponseCacheDecision::Store {
        ttl, swr: swr_win, ..
      } = decide_response_caching(tunnel_res.status, &tunnel_res.headers, &swr.cache_ctx)
      else {
        return;
      };
      let cfg = swr.state.config();
      let disk = if cfg.cache_persistent_enabled
        && matches!(
          swr.cache_ctx.storage,
          CacheStorage::Persistent | CacheStorage::Auto
        ) {
        swr.state.response_cache.lock().await.disk_handle()
      } else {
        None
      };
      let synth_etag = !tunnel_res
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("etag"));
      let mut tee = match (swr.cache_ctx.storage, disk.as_ref()) {
        (CacheStorage::Persistent, Some(d)) => {
          CacheTeeWriter::disk(d.root(), cfg.cache_persistent_max_file_bytes, synth_etag).await
        }
        (CacheStorage::Auto, Some(d)) => CacheTeeWriter::auto(
          cfg.cache_max_object_bytes as usize,
          d.root(),
          cfg.cache_persistent_max_file_bytes,
          synth_etag,
        ),
        _ => CacheTeeWriter::memory(cfg.cache_max_object_bytes as usize, synth_etag),
      };
      let mut ok = true;
      while let Some(item) = rx.recv().await {
        match item {
          Ok(BodyFrame::Data(bytes)) => tee.write_chunk(&bytes).await,
          Ok(BodyFrame::Trailers(_)) | Err(_) => {
            ok = false;
            tee.abandon();
            break;
          }
        }
      }
      if ok {
        let validators = crate::cache::extract_origin_validators(&tunnel_res.headers);
        let surrogate_keys = crate::cache::response_surrogate_keys(&tunnel_res.headers);
        let commit = StreamTeeCommit {
          state: swr.state.clone(),
          disk,
          ctx: swr.cache_ctx,
          status: tunnel_res.status,
          headers: tunnel_res.headers,
          ttl,
          swr: swr_win,
          surrogate_keys,
          validators,
        };
        commit_finished_tee(tee.finish().await, commit).await;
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
      let _ = store_buffered_response(
        &swr.state,
        &swr.cache_ctx,
        tunnel_res.status,
        &tunnel_res.headers,
        &body,
      )
      .await;
    }
  });
}

/// Builds the visitor response for a cache hit: a full 200 (or 206 partial
/// range, or bodyless HEAD), or a bodyless 304 when the request's
/// `If-None-Match` matches the entry's validator.
#[cfg(test)]
pub(crate) fn cache_hit_response(
  hit: CacheHit,
  request_headers: &HeaderMap,
) -> (u16, u64, Response) {
  cache_hit_response_with(hit, request_headers, false, None)
}

/// Extended variant supporting `HEAD` responses and `ttl.browser` overrides.
pub(crate) fn cache_hit_response_with(
  hit: CacheHit,
  request_headers: &HeaderMap,
  head_only: bool,
  browser_ttl: Option<Span>,
) -> (u16, u64, Response) {
  let etag = hit
    .headers
    .iter()
    .find(|(n, _)| n.eq_ignore_ascii_case("etag"))
    .map(|(_, v)| v.clone());
  let not_modified = request_headers
    .get("if-none-match")
    .and_then(|v| v.to_str().ok())
    .zip(etag.as_deref())
    .is_some_and(|(inm, tag)| crate::cache::if_none_match_matches(inm, tag));

  // Range requests (video scrubbing, resumable downloads) are satisfied
  // straight from the cached full body, a 304 still wins, and an `If-Range`
  // validator that no longer matches degrades to the full 200 per RFC 9110.
  let total_len = hit.body.len();
  let range_outcome = if not_modified || hit.status != 200 {
    crate::cache::RangeOutcome::Full
  } else {
    let if_range_ok = match request_headers
      .get("if-range")
      .and_then(|v| v.to_str().ok())
    {
      // An If-Range with a date (or a stale validator) means "full body".
      Some(validator) => etag.as_deref() == Some(validator.trim()),
      None => true,
    };
    match request_headers.get("range").and_then(|v| v.to_str().ok()) {
      Some(range) if if_range_ok => crate::cache::evaluate_range(range, total_len),
      _ => crate::cache::RangeOutcome::Full,
    }
  };

  let status = match range_outcome {
    _ if not_modified => 304,
    crate::cache::RangeOutcome::Partial(_, _) => 206,
    crate::cache::RangeOutcome::Unsatisfiable => 416,
    crate::cache::RangeOutcome::Full => hit.status,
  };
  let cache_status_hdr = if hit.revalidated {
    "revalidated"
  } else {
    "hit"
  };
  let mut builder = Response::builder()
    .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
    .header("x-aperio-cache", cache_status_hdr)
    .header("x-aperio-cache-tier", hit.tier.as_str())
    .header("age", hit.age_secs.to_string());
  if hit.stale {
    builder = builder.header("x-aperio-stale", "true");
  }
  if hit.status == 200 && !not_modified {
    builder = builder.header("accept-ranges", "bytes");
  }
  let declared_len: Option<u64> = if not_modified {
    None
  } else {
    match range_outcome {
      crate::cache::RangeOutcome::Partial(start, end) => {
        builder = builder.header(
          "content-range",
          format!("bytes {}-{}/{}", start, end, total_len),
        );
        Some(end.saturating_sub(start).saturating_add(1))
      }
      crate::cache::RangeOutcome::Unsatisfiable => {
        builder = builder.header("content-range", format!("bytes */{}", total_len));
        Some(0)
      }
      crate::cache::RangeOutcome::Full => Some(total_len),
    }
  };
  if let Some(len) = declared_len {
    builder = builder.header("content-length", len.to_string());
  }

  let mut out_headers = hit.headers;
  crate::cache::apply_browser_ttl(&mut out_headers, browser_ttl);
  for (k, v) in out_headers.iter() {
    let k_lower = k.to_ascii_lowercase();
    if not_modified
      && !matches!(
        k_lower.as_str(),
        "etag" | "cache-control" | "expires" | "last-modified" | "vary"
      )
    {
      continue;
    }
    // We already set the exact Content-Length above for full, partial, HEAD,
    // and streamed disk responses.
    if k_lower == "content-length" {
      continue;
    }
    if let (Ok(name), Ok(value)) = (
      HeaderName::from_bytes(k.as_bytes()),
      HeaderValue::from_str(v),
    ) {
      builder = builder.header(name, value);
    }
  }
  let (bytes, body) = if not_modified || head_only {
    (0u64, Body::empty())
  } else {
    hit.body.into_http_body(range_outcome, false)
  };
  let response = builder
    .body(body)
    .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, "cache error").into_response());
  (status, bytes, response)
}

/// Serve-stale fallback: when a route has no client to dispatch to, a
/// resilient cached response (fresh, or expired within the max-stale window)
/// beats a 504. Checks both memory and persistent disk tiers.
pub(crate) async fn stale_cache_response(
  state: &Arc<AppState>,
  method: &str,
  uri: &str,
  headers: &HeaderMap,
  start_time: Instant,
) -> Option<Response> {
  let cfg = state.config();
  if !cfg.cache_enabled || !crate::cache::request_cacheable(method, headers) {
    return None;
  }
  let host = extract_request_host(headers);
  let key = crate::cache::cache_key(host.as_deref(), uri);
  let max_stale = Duration::from_secs(cfg.cache_max_stale);
  let hit = state
    .response_cache
    .lock()
    .await
    .get_for_outage(&key, max_stale)?;

  let duration = start_time.elapsed();
  let head_only = method.eq_ignore_ascii_case("HEAD");
  let (status, body_len, response) = cache_hit_response_with(hit, headers, head_only, None);
  {
    let mut stats = state.stats.lock().await;
    stats.total_requests += 1;
    stats.successful_requests += 1;
    stats.total_bytes_transferred += body_len;
  }
  state.persistent_stats.lock().await.record_request_labeled(
    true,
    0,
    body_len,
    duration.as_millis() as u64,
    None,
    host.as_deref(),
    None,
  );
  log_request_success(
    state,
    uuid::Uuid::new_v4().to_string(),
    method,
    uri,
    status,
    duration,
    host.as_deref(),
    None,
    None,
    None,
  )
  .await;
  telemetry::record_status(&tracing::Span::current(), status);
  Some(response)
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
