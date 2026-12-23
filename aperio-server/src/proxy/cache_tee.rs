//! The streaming tee: a response body on its way to the visitor, stored in the
//! response cache as it goes past, and the visitor's part of it when that is
//! not all of it.

use aperio_config::CacheStorage;
use axum::body::Body;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::cache::{
  CacheTeeWriter, DiskCache, DiskCommit, MemInsert, OriginValidators, ResponseCacheDecision,
  TeeFinished,
};
use crate::state::{AppState, BodyFrame, StreamSlot};

/// Metadata carried into the streaming tee unfold state so clean EOF commits
/// the streamed body to memory or persistent disk without delaying TTFB.
pub(crate) struct StreamTeeCommit {
  pub(crate) state: Arc<AppState>,
  pub(crate) disk: Option<Arc<DiskCache>>,
  pub(crate) ctx: ResolvedRequestCache,
  pub(crate) status: u16,
  pub(crate) headers: Vec<(String, String)>,
  pub(crate) ttl: Duration,
  pub(crate) swr: Duration,
  pub(crate) surrogate_keys: Vec<String>,
  pub(crate) validators: OriginValidators,
}

/// How many bodies may be stored after their visitor has left, over every
/// file. Past it a visitor leaving ends the download, as it does without a
/// slice rule.
static FINISHING_ALONE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);

/// How long a body that is not to be finished alone may take to end once its
/// visitor has let go: one that has every byte does so just before the end is
/// seen here, and one that left is not coming back.
const LAST_BYTE_GRACE: Duration = Duration::from_millis(250);

/// How a streamed body reaches the visitor while it is stored.
#[derive(Default)]
pub(crate) struct Delivery {
  /// The visitor gets these bytes of the body only, both ends included.
  pub(crate) cut: Option<(u64, u64)>,
  /// Store the rest of the body once the visitor is gone, giving up when the
  /// origin says nothing for this long.
  pub(crate) finish_alone: Option<Duration>,
}

/// The part of `chunk`, which starts `offset` bytes into the body, that falls
/// inside `cut`.
pub(crate) fn cut_chunk(
  chunk: &axum::body::Bytes,
  offset: u64,
  cut: Option<(u64, u64)>,
) -> axum::body::Bytes {
  let Some((first, last)) = cut else {
    return chunk.clone();
  };
  let len = chunk.len() as u64;
  let from = first.saturating_sub(offset).min(len);
  let to = (last + 1).saturating_sub(offset).min(len);
  chunk.slice(from as usize..to.max(from) as usize)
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
  let Some(tee) = prepare_tee(&state, &ctx, status, headers).await else {
    drop(single_flight);
    return passthrough_stream(chunk_rx, stream_slot);
  };
  // A file a slice rule keeps whole is refreshed the way it was first stored:
  // by whoever holds the flight, to the end.
  let finish_alone = (ctx.slice_mode().is_some() && single_flight.is_some())
    .then(|| state.config().gateway_response_timeout);
  let delivery = Delivery {
    cut: None,
    finish_alone,
  };
  deliver(chunk_rx, Some(tee), delivery, single_flight, stream_slot)
}

/// Where this response is to be stored as it streams, or `None` when it is
/// not: its headers forbid it, or it is larger than the tier takes.
pub(crate) async fn prepare_tee(
  state: &Arc<AppState>,
  ctx: &ResolvedRequestCache,
  status: u16,
  headers: &[(String, String)],
) -> Option<(CacheTeeWriter, StreamTeeCommit)> {
  let ResponseCacheDecision::Store { ttl, swr, .. } = decide_response_caching(status, headers, ctx)
  else {
    return None;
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
        return None;
      }
      CacheTeeWriter::memory(cfg.cache_max_object_bytes as usize, synth_etag)
    }
    CacheStorage::Persistent => match disk.as_ref() {
      Some(d) => {
        if declared_len.is_some_and(|l| l > cfg.cache_persistent_max_file_bytes) {
          return None;
        }
        CacheTeeWriter::disk(d.root(), cfg.cache_persistent_max_file_bytes, synth_etag).await
      }
      None => {
        if declared_len.is_some_and(|l| l > cfg.cache_max_object_bytes) {
          return None;
        }
        CacheTeeWriter::memory(cfg.cache_max_object_bytes as usize, synth_etag)
      }
    },
    CacheStorage::Auto => match disk.as_ref() {
      Some(d) => {
        if declared_len.is_some_and(|l| l > cfg.cache_persistent_max_file_bytes) {
          return None;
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
          return None;
        }
        CacheTeeWriter::memory(cfg.cache_max_object_bytes as usize, synth_etag)
      }
    },
  };

  let validators = crate::cache::extract_origin_validators(headers);
  let commit = StreamTeeCommit {
    state: state.clone(),
    disk,
    ctx: ctx.clone(),
    status,
    headers: headers.to_vec(),
    ttl,
    swr,
    surrogate_keys: crate::cache::response_surrogate_keys(headers),
    validators,
  };
  Some((tee, commit))
}

/// Hands a streamed body to the visitor, storing it on the way when there is
/// a `tee`, and holds `single_flight` until it is stored or given up on.
///
/// Pumps `chunk_rx` in a dedicated task rather than coupling the commit to the
/// visitor `Body` being polled past the final byte. With a known
/// `Content-Length`, hyper stops polling the response body the moment the last
/// byte is emitted and drops the stream without polling for `None`; a spawned
/// pump still observes `chunk_rx` closing cleanly on `ResponseEnd`, commits
/// the staged memory/disk entry, and only then releases `single_flight` (so an
/// immediate follow-up request coalesces onto the newly committed entry) and
/// closes `out_tx`.
pub(crate) fn deliver(
  mut chunk_rx: tokio::sync::mpsc::Receiver<Result<BodyFrame, std::io::Error>>,
  tee: Option<(CacheTeeWriter, StreamTeeCommit)>,
  delivery: Delivery,
  mut single_flight: Option<CacheSingleFlight>,
  stream_slot: Option<StreamSlot>,
) -> Body {
  let (out_tx, out_rx) = tokio::sync::mpsc::channel::<Result<BodyFrame, std::io::Error>>(32);
  tokio::spawn(async move {
    let (mut tee, commit) = tee.unzip();
    // `None` once the visitor has left, or has every byte they asked for.
    let mut visitor = Some(out_tx);
    let mut alone: Option<tokio::sync::SemaphorePermit<'static>> = None;
    let mut offset = 0u64;
    let mut complete = false;

    loop {
      let item = match &visitor {
        // Noticed here and not at the next chunk, which an origin that went
        // quiet never sends.
        Some(tx) => tokio::select! {
          biased;
          item = chunk_rx.recv() => item,
          () = tx.closed() => {
            visitor = None;
            continue;
          }
        },
        // Nobody is left to hang up on that origin.
        None => {
          let patience = delivery.finish_alone.unwrap_or(LAST_BYTE_GRACE);
          match tokio::time::timeout(patience, chunk_rx.recv()).await {
            Ok(item) => item,
            Err(_) => break,
          }
        }
      };
      match item {
        None => {
          complete = true;
          break;
        }
        Some(Ok(BodyFrame::Data(bytes))) => {
          if bytes.is_empty() {
            continue;
          }
          if let Some(t) = tee.as_mut() {
            t.write_chunk(&bytes).await;
          }
          let start = offset;
          offset += bytes.len() as u64;
          if let Some(tx) = &visitor {
            let part = cut_chunk(&bytes, start, delivery.cut);
            let left = tx.is_closed()
              || (!part.is_empty() && tx.send(Ok(BodyFrame::Data(part))).await.is_err());
            if left || delivery.cut.is_some_and(|(_, last)| offset > last) {
              visitor = None;
            }
          }
          if visitor.is_none() {
            let storing = tee.as_ref().is_some_and(CacheTeeWriter::is_storing);
            if storing && delivery.finish_alone.is_some() && alone.is_none() {
              alone = FINISHING_ALONE.try_acquire().ok();
            }
            if !storing || alone.is_none() {
              // Dropping `chunk_rx` is what stops the origin.
              break;
            }
          }
        }
        Some(Ok(BodyFrame::Trailers(trailers))) => {
          // A body with trailers is not stored: a hit could not repeat them.
          tee = None;
          single_flight = None;
          if let Some(tx) = &visitor {
            let _ = tx.send(Ok(BodyFrame::Trailers(trailers))).await;
          }
        }
        Some(Err(e)) => {
          tee = None;
          single_flight = None;
          if let Some(tx) = &visitor {
            let _ = tx.send(Err(e)).await;
          }
          break;
        }
      }
    }

    if complete && let (Some(tee), Some(commit)) = (tee.take(), commit) {
      commit_finished_tee(tee.finish().await, commit).await;
    }
    // An unfinished tee removes its temporary file as it goes, before the
    // next request is let in to start its own.
    drop(tee);
    drop(single_flight);
    drop(visitor);
  });

  passthrough_stream(out_rx, stream_slot)
}

pub(crate) async fn commit_finished_tee(finished: TeeFinished, mut commit: StreamTeeCommit) {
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

pub(crate) fn passthrough_stream(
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

#[cfg(test)]
#[path = "cache_tee_tests.rs"]
mod tests;
