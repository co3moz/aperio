//! The streaming tee: a response body on its way to the visitor, stored in the
//! response cache as it goes past.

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
