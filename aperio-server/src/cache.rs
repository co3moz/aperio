//! Two-tier server-side response cache: bounded in-memory tier + NGINX-style
//! persistent on-disk tier, with conditional origin revalidation
//! (`If-None-Match` / `If-Modified-Since` -> `304 Not Modified`), streaming
//! tee-to-cache, SWR, serve-stale, and aligned range slices.
//!
//! Deliberately free of `crate::` references so `benches/hot_paths.rs` can
//! include `cache/key.rs` and `cache/policy.rs` directly.

// Temporary while Phase 3/4/5 wire the two-tier engine into proxy, slice, and API layers.
#![allow(dead_code, unused_imports)]

use aperio_config::CacheStorage;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

pub(crate) mod disk;
pub(crate) mod key;
pub(crate) mod memory;
pub(crate) mod policy;
pub(crate) mod tee;

pub(crate) use disk::{DiskCache, DiskCommit, DiskLease, DiskLookup, SliceGroupMeta};
pub(crate) use key::{
  build_cache_key, cache_key, normalize_uri_with_policy, response_vary_allowed, slice_cache_key,
  vary_lookup_fingerprint,
};
pub(crate) use memory::{MemInsert, MemLookup, MemoryCache};
pub(crate) use policy::{
  OriginValidators, RangeOutcome, ResponseCacheDecision, apply_browser_ttl, evaluate_range,
  evaluate_response_cacheability, extract_origin_validators, if_none_match_matches,
  merge_revalidated_headers, request_cacheable, request_cacheable_with_rule, response_cache_ttl,
  response_surrogate_keys, response_swr_window, response_uncacheable, synthesize_etag,
};
pub(crate) use tee::{CacheTeeWriter, TeeFinished};

/// Which tier served or stored a cached response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CacheTier {
  Memory,
  Persistent,
}

impl CacheTier {
  pub(crate) fn as_str(self) -> &'static str {
    match self {
      CacheTier::Memory => "memory",
      CacheTier::Persistent => "persistent",
    }
  }
}

/// Which tier(s) a purge call targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PurgeTier {
  All,
  Memory,
  Persistent,
}

/// Payload of a cache hit: either refcounted bytes in RAM or a lease-guarded
/// immutable file on disk streamed asynchronously without full buffering.
pub(crate) enum CacheBody {
  Memory(axum::body::Bytes),
  Disk { lease: DiskLease, len: u64 },
}

impl CacheBody {
  pub(crate) fn len(&self) -> u64 {
    match self {
      CacheBody::Memory(b) => b.len() as u64,
      CacheBody::Disk { len, .. } => *len,
    }
  }

  #[cfg(test)]
  pub(crate) fn as_bytes(&self) -> Option<&axum::body::Bytes> {
    match self {
      CacheBody::Memory(b) => Some(b),
      CacheBody::Disk { .. } => None,
    }
  }

  /// Turns this cached body into an `axum::body::Body` honoring `range` and
  /// `head_only`. Disk bodies stream in 64 KiB chunks while holding their
  /// [`DiskLease`] until EOF or disconnect.
  pub(crate) fn into_http_body(
    self,
    range: RangeOutcome,
    head_only: bool,
  ) -> (u64, axum::body::Body) {
    if head_only {
      let bytes = match range {
        RangeOutcome::Partial(start, end) => end - start + 1,
        RangeOutcome::Unsatisfiable => 0,
        RangeOutcome::Full => self.len(),
      };
      return (bytes, axum::body::Body::empty());
    }
    match (self, range) {
      (_, RangeOutcome::Unsatisfiable) => (0, axum::body::Body::empty()),
      (CacheBody::Memory(bytes), RangeOutcome::Full) => {
        (bytes.len() as u64, axum::body::Body::from(bytes))
      }
      (CacheBody::Memory(bytes), RangeOutcome::Partial(start, end)) => {
        let slice = bytes.slice(start as usize..=end as usize);
        (slice.len() as u64, axum::body::Body::from(slice))
      }
      (CacheBody::Disk { lease, len }, RangeOutcome::Full) => {
        (len, stream_disk_range(lease, 0, len))
      }
      (CacheBody::Disk { lease, .. }, RangeOutcome::Partial(start, end)) => {
        let count = end - start + 1;
        (count, stream_disk_range(lease, start, count))
      }
    }
  }
}

/// Streams `count` bytes starting at `offset` from a lease-guarded disk file
/// in 64 KiB chunks without loading the file into RAM.
pub(crate) fn stream_disk_range(lease: DiskLease, offset: u64, count: u64) -> axum::body::Body {
  const CHUNK: usize = 64 * 1024;
  struct ReaderState {
    lease: DiskLease,
    file: Option<tokio::fs::File>,
    offset: u64,
    remaining: u64,
  }
  let init = ReaderState {
    lease,
    file: None,
    offset,
    remaining: count,
  };
  let stream = futures_util::stream::unfold(init, |mut st| async move {
    if st.remaining == 0 {
      return None;
    }
    if st.file.is_none() {
      let mut f = match tokio::fs::File::open(st.lease.path()).await {
        Ok(f) => f,
        Err(e) => {
          st.remaining = 0;
          return Some((
            Err::<http_body::Frame<axum::body::Bytes>, std::io::Error>(e),
            st,
          ));
        }
      };
      if st.offset > 0
        && let Err(e) = f.seek(std::io::SeekFrom::Start(st.offset)).await
      {
        st.remaining = 0;
        return Some((Err(e), st));
      }
      st.file = Some(f);
    }
    let to_read = (st.remaining as usize).min(CHUNK);
    let mut buf = vec![0u8; to_read];
    let file = st.file.as_mut().expect("opened above");
    match file.read(&mut buf).await {
      Ok(0) => None,
      Ok(n) => {
        buf.truncate(n);
        st.remaining = st.remaining.saturating_sub(n as u64);
        Some((Ok(http_body::Frame::data(axum::body::Bytes::from(buf))), st))
      }
      Err(e) => {
        st.remaining = 0;
        Some((Err(e), st))
      }
    }
  });
  axum::body::Body::new(http_body_util::StreamBody::new(stream))
}

/// A response served from cache.
pub(crate) struct CacheHit {
  pub(crate) status: u16,
  pub(crate) headers: Vec<(String, String)>,
  pub(crate) body: CacheBody,
  /// Seconds since the entry was stored (the `Age` header).
  pub(crate) age_secs: u64,
  /// True when the entry is past its advertised lifetime (SWR or outage).
  pub(crate) stale: bool,
  /// Tier that satisfied this hit.
  pub(crate) tier: CacheTier,
  /// True when this response was refreshed in-place via an origin `304`.
  pub(crate) revalidated: bool,
}

/// Legacy SWR lookup outcome (kept for unit tests and compatibility).
pub(crate) enum SwrLookup {
  Fresh(CacheHit),
  StaleRevalidate { hit: CacheHit, lead: bool },
  Miss,
}

/// Full two-tier lookup outcome including conditional origin revalidation.
pub(crate) enum TieredLookup {
  Fresh(CacheHit),
  StaleRevalidate {
    hit: CacheHit,
    lead: bool,
    origin_etag: Option<String>,
    origin_last_modified: Option<String>,
    tier: CacheTier,
  },
  NeedsRevalidate {
    tier: CacheTier,
    origin_etag: Option<String>,
    origin_last_modified: Option<String>,
  },
  Miss,
}

/// Per-tier occupancy and hit-rate counters.
#[derive(serde::Serialize, Clone, Default)]
pub(crate) struct TierStats {
  pub(crate) entries: usize,
  pub(crate) bytes: u64,
  pub(crate) hits: u64,
  pub(crate) misses: u64,
  pub(crate) revalidated: u64,
  pub(crate) hit_ratio: f64,
}

/// Persistent tier stats, adding enabled flag and configured budget.
#[derive(serde::Serialize, Clone, Default)]
pub(crate) struct PersistentTierStats {
  pub(crate) enabled: bool,
  pub(crate) entries: usize,
  pub(crate) bytes: u64,
  pub(crate) hits: u64,
  pub(crate) misses: u64,
  pub(crate) revalidated: u64,
  pub(crate) hit_ratio: f64,
}

/// Aggregate + per-tier cache stats snapshot for `/aperio/api/cache/stats` and
/// `/aperio/api/self-health`. Top-level fields stay backward-compatible.
#[derive(serde::Serialize, Clone)]
pub(crate) struct CacheStats {
  pub(crate) entries: usize,
  pub(crate) bytes: u64,
  pub(crate) hits: u64,
  pub(crate) misses: u64,
  pub(crate) revalidated: u64,
  pub(crate) hit_ratio: f64,
  pub(crate) memory: TierStats,
  pub(crate) persistent: PersistentTierStats,
}

/// Two-tier response cache combining [`MemoryCache`] and optional
/// [`DiskCache`].
#[derive(Default)]
pub(crate) struct ResponseCache {
  memory: MemoryCache,
  disk: Option<Arc<DiskCache>>,
}

impl ResponseCache {
  /// Builds a response cache with the persistent disk tier opened under `dir`.
  pub(crate) fn with_disk(dir: PathBuf) -> Result<Self, String> {
    let disk = DiskCache::open(dir)?;
    Ok(ResponseCache {
      memory: MemoryCache::default(),
      disk: Some(Arc::new(disk)),
    })
  }

  /// Opens (or keeps open) the persistent disk tier at runtime.
  pub(crate) fn ensure_disk(&mut self, dir: PathBuf) -> Result<(), String> {
    if self.disk.is_some() {
      return Ok(());
    }
    self.disk = Some(Arc::new(DiskCache::open(dir)?));
    Ok(())
  }

  /// Shared handle to the persistent disk tier (allows async file staging and
  /// commits without holding the `ResponseCache` mutex across disk I/O).
  pub(crate) fn disk_handle(&self) -> Option<Arc<DiskCache>> {
    self.disk.clone()
  }

  /// Drops every cached entry across both tiers.
  pub(crate) fn clear(&mut self) {
    self.memory.clear();
    if let Some(ref disk) = self.disk {
      disk.clear();
    }
  }

  /// Drops entries matching a tier selector.
  pub(crate) fn clear_tier(&mut self, tier: PurgeTier) -> usize {
    let mut removed = 0;
    if matches!(tier, PurgeTier::All | PurgeTier::Memory) {
      removed += self.memory.stats().entries;
      self.memory.clear();
    }
    if matches!(tier, PurgeTier::All | PurgeTier::Persistent)
      && let Some(ref disk) = self.disk
    {
      removed += disk.clear();
    }
    removed
  }

  /// Drops every cached entry for one hostname across both tiers.
  pub(crate) fn purge_host(&mut self, host: &str) -> usize {
    let mut removed = self.memory.purge_host(host);
    if let Some(ref disk) = self.disk {
      removed += disk.purge_host(host);
    }
    removed
  }

  /// Purges entries carrying `Surrogate-Key` `tag` across selected tier(s).
  pub(crate) fn purge_by_surrogate_tier(&mut self, tag: &str, tier: PurgeTier) -> usize {
    let mut removed = 0;
    if matches!(tier, PurgeTier::All | PurgeTier::Memory) {
      removed += self.memory.purge_by_surrogate(tag);
    }
    if matches!(tier, PurgeTier::All | PurgeTier::Persistent)
      && let Some(ref disk) = self.disk
    {
      removed += disk.purge_by_surrogate(tag);
    }
    removed
  }

  pub(crate) fn purge_by_surrogate(&mut self, tag: &str) -> usize {
    self.purge_by_surrogate_tier(tag, PurgeTier::All)
  }

  /// Purges entries by optional hostname + path prefix across selected tier(s).
  pub(crate) fn purge_matching_tier(
    &mut self,
    host: Option<&str>,
    path_prefix: Option<&str>,
    tier: PurgeTier,
  ) -> usize {
    let mut removed = 0;
    if matches!(tier, PurgeTier::All | PurgeTier::Memory) {
      removed += self.memory.purge_matching(host, path_prefix);
    }
    if matches!(tier, PurgeTier::All | PurgeTier::Persistent)
      && let Some(ref disk) = self.disk
    {
      removed += disk.purge_matching(host, path_prefix);
    }
    removed
  }

  pub(crate) fn purge_matching(&mut self, host: Option<&str>, path_prefix: Option<&str>) -> usize {
    self.purge_matching_tier(host, path_prefix, PurgeTier::All)
  }

  /// Two-tier lookup honoring `storage` preference (`memory`, `persistent`,
  /// `auto`) and conditional origin revalidation.
  pub(crate) fn lookup_tiered(
    &mut self,
    key: &str,
    storage: CacheStorage,
    max_stale: Duration,
    revalidate_retention: Duration,
    allow_revalidate: bool,
  ) -> TieredLookup {
    let check_mem = matches!(storage, CacheStorage::Memory | CacheStorage::Auto);
    let check_disk =
      matches!(storage, CacheStorage::Persistent | CacheStorage::Auto) && self.disk.is_some();

    let mut mem_reval: Option<(Option<String>, Option<String>)> = None;
    if check_mem {
      match self.memory.lookup(key, max_stale, allow_revalidate) {
        MemLookup::Fresh(hit) => return TieredLookup::Fresh(hit),
        MemLookup::StaleRevalidate {
          hit,
          lead,
          origin_etag,
          origin_last_modified,
        } => {
          return TieredLookup::StaleRevalidate {
            hit,
            lead,
            origin_etag,
            origin_last_modified,
            tier: CacheTier::Memory,
          };
        }
        MemLookup::NeedsRevalidate {
          origin_etag,
          origin_last_modified,
        } => {
          mem_reval = Some((origin_etag, origin_last_modified));
        }
        MemLookup::Miss => {}
      }
    }

    if check_disk && let Some(ref disk) = self.disk {
      match disk.lookup(key, max_stale, revalidate_retention, allow_revalidate) {
        DiskLookup::Fresh(hit) => return TieredLookup::Fresh(hit),
        DiskLookup::StaleRevalidate {
          hit,
          lead,
          origin_etag,
          origin_last_modified,
        } => {
          return TieredLookup::StaleRevalidate {
            hit,
            lead,
            origin_etag,
            origin_last_modified,
            tier: CacheTier::Persistent,
          };
        }
        DiskLookup::NeedsRevalidate {
          origin_etag,
          origin_last_modified,
        } => {
          return TieredLookup::NeedsRevalidate {
            tier: CacheTier::Persistent,
            origin_etag,
            origin_last_modified,
          };
        }
        DiskLookup::Miss => {}
      }
    }

    if let Some((origin_etag, origin_last_modified)) = mem_reval {
      return TieredLookup::NeedsRevalidate {
        tier: CacheTier::Memory,
        origin_etag,
        origin_last_modified,
      };
    }
    TieredLookup::Miss
  }

  /// Returns the stored status and headers of an entry in `tier` so a `304
  /// Not Modified` revalidation can compute TTL on the merged header set.
  pub(crate) fn stored_entry_meta(
    &self,
    tier: CacheTier,
    key: &str,
  ) -> Option<(u16, Vec<(String, String)>)> {
    match tier {
      CacheTier::Memory => self.memory.stored_entry_meta(key),
      CacheTier::Persistent => self.disk.as_ref()?.stored_entry_meta(key),
    }
  }

  /// Refreshes a revalidated entry in `tier` after an origin `304 Not Modified`.
  pub(crate) fn refresh_revalidated(
    &mut self,
    tier: CacheTier,
    key: &str,
    res_304_headers: &[(String, String)],
    new_ttl: Duration,
    new_swr: Duration,
  ) -> Option<CacheHit> {
    match tier {
      CacheTier::Memory => self
        .memory
        .refresh_revalidated(key, res_304_headers, new_ttl, new_swr),
      CacheTier::Persistent => {
        self
          .disk
          .as_ref()?
          .refresh_revalidated(key, res_304_headers, new_ttl, new_swr)
      }
    }
  }

  /// Stores a response in the in-memory tier.
  pub(crate) fn insert_memory(&mut self, item: MemInsert) -> bool {
    self.memory.insert(item)
  }

  /// Legacy memory-only `lookup` (preserves existing proxy & unit tests).
  pub(crate) fn lookup(&mut self, key: &str, max_stale: Duration) -> SwrLookup {
    match self.memory.lookup(key, max_stale, false) {
      MemLookup::Fresh(hit) => SwrLookup::Fresh(hit),
      MemLookup::StaleRevalidate { hit, lead, .. } => SwrLookup::StaleRevalidate { hit, lead },
      MemLookup::NeedsRevalidate { .. } | MemLookup::Miss => SwrLookup::Miss,
    }
  }

  #[cfg(test)]
  pub(crate) fn get(&mut self, key: &str, max_stale: Duration) -> Option<CacheHit> {
    match self.lookup(key, max_stale) {
      SwrLookup::Fresh(hit) => Some(hit),
      _ => None,
    }
  }

  /// Outage path: checks memory first, then persistent disk.
  pub(crate) fn get_for_outage(&mut self, key: &str, max_stale: Duration) -> Option<CacheHit> {
    if let Some(hit) = self.memory.get_for_outage(key, max_stale) {
      return Some(hit);
    }
    self
      .disk
      .as_ref()
      .and_then(|d| d.get_for_outage(key, max_stale))
  }

  /// Legacy memory insert helper (preserves existing unit tests and callers).
  #[allow(clippy::too_many_arguments)]
  pub(crate) fn insert(
    &mut self,
    key: String,
    status: u16,
    headers: Vec<(String, String)>,
    body: axum::body::Bytes,
    ttl: Duration,
    max_bytes: u64,
    resilient: bool,
    swr: Duration,
    surrogate_keys: Vec<String>,
  ) {
    let (host, uri) = key
      .split_once('|')
      .map(|(h, u)| (h.to_string(), u.to_string()))
      .unwrap_or_else(|| (String::new(), key.clone()));
    let validators = extract_origin_validators(&headers);
    self.memory.insert(MemInsert {
      key,
      host,
      uri,
      status,
      headers,
      body,
      ttl,
      max_bytes,
      max_object_bytes: max_bytes / 4,
      resilient,
      revalidate: true,
      swr,
      surrogate_keys,
      validators,
    });
  }

  /// Aggregate + per-tier occupancy and hit-rate snapshot.
  pub(crate) fn stats(&self) -> CacheStats {
    let mem = self.memory.stats();
    let (disk_enabled, disk_stats) = match &self.disk {
      Some(d) => (true, d.stats()),
      None => (false, TierStats::default()),
    };
    let hits = mem.hits + disk_stats.hits;
    let misses = mem.misses + disk_stats.misses;
    let revalidated = mem.revalidated + disk_stats.revalidated;
    let total = hits + misses;
    CacheStats {
      entries: mem.entries + disk_stats.entries,
      bytes: mem.bytes + disk_stats.bytes,
      hits,
      misses,
      revalidated,
      hit_ratio: if total == 0 {
        0.0
      } else {
        hits as f64 / total as f64
      },
      memory: mem,
      persistent: PersistentTierStats {
        enabled: disk_enabled,
        entries: disk_stats.entries,
        bytes: disk_stats.bytes,
        hits: disk_stats.hits,
        misses: disk_stats.misses,
        revalidated: disk_stats.revalidated,
        hit_ratio: disk_stats.hit_ratio,
      },
    }
  }
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
