//! Tier 1: bounded in-memory response cache with conditional origin
//! revalidation (`If-None-Match` / `304`), SWR, serve-stale, and tag/host/path
//! purging.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::policy::{
  OriginValidators, extract_origin_validators, merge_revalidated_headers, response_surrogate_keys,
  synthesize_etag,
};
use super::{CacheBody, CacheHit, CacheTier, TierStats};

/// A stale-while-revalidate leader that has not refreshed the entry within
/// this long is presumed failed; the next stale hit triggers a new one.
pub(crate) const REVALIDATE_RETRY: Duration = Duration::from_secs(15);

/// How long an expired in-memory entry carrying an origin validator stays
/// eligible for `304` conditional revalidation before eviction if memory
/// allows.
const MEM_REVALIDATE_RETENTION: Duration = Duration::from_secs(3600);

/// Metadata for storing one response in memory.
pub(crate) struct MemInsert {
  pub(crate) key: String,
  pub(crate) host: String,
  pub(crate) uri: String,
  pub(crate) status: u16,
  pub(crate) headers: Vec<(String, String)>,
  pub(crate) body: axum::body::Bytes,
  pub(crate) ttl: Duration,
  pub(crate) max_bytes: u64,
  pub(crate) max_object_bytes: u64,
  pub(crate) resilient: bool,
  pub(crate) revalidate: bool,
  pub(crate) swr: Duration,
  pub(crate) surrogate_keys: Vec<String>,
  pub(crate) validators: OriginValidators,
}

/// One cached response held in memory.
struct CachedMemEntry {
  host: String,
  uri: String,
  status: u16,
  headers: Vec<(String, String)>,
  body: axum::body::Bytes,
  origin_etag: Option<String>,
  origin_last_modified: Option<String>,
  stored_at: Instant,
  expires_at: Instant,
  last_accessed: Instant,
  surrogate_keys: Vec<String>,
  resilient: bool,
  revalidate: bool,
  swr: Duration,
  revalidate_started: Option<Instant>,
}

/// Outcome of an in-memory lookup.
pub(crate) enum MemLookup {
  Fresh(CacheHit),
  StaleRevalidate {
    hit: CacheHit,
    lead: bool,
    origin_etag: Option<String>,
    origin_last_modified: Option<String>,
  },
  NeedsRevalidate {
    origin_etag: Option<String>,
    origin_last_modified: Option<String>,
  },
  Miss,
}

/// Bounded in-memory response cache.
#[derive(Default)]
pub(crate) struct MemoryCache {
  entries: HashMap<String, CachedMemEntry>,
  total_bytes: u64,
  hits: u64,
  misses: u64,
  revalidated: u64,
}

impl MemoryCache {
  pub(crate) fn clear(&mut self) {
    self.entries.clear();
    self.total_bytes = 0;
  }

  pub(crate) fn stats(&self) -> TierStats {
    let total = self.hits + self.misses;
    TierStats {
      entries: self.entries.len(),
      bytes: self.total_bytes,
      hits: self.hits,
      misses: self.misses,
      revalidated: self.revalidated,
      hit_ratio: if total == 0 {
        0.0
      } else {
        self.hits as f64 / total as f64
      },
    }
  }

  pub(crate) fn lookup(
    &mut self,
    key: &str,
    max_stale: Duration,
    allow_revalidate: bool,
  ) -> MemLookup {
    let now = Instant::now();
    let Some(e) = self.entries.get_mut(key) else {
      self.misses += 1;
      return MemLookup::Miss;
    };
    let make_hit = |e: &CachedMemEntry, stale: bool, revalidated: bool| CacheHit {
      status: e.status,
      headers: e.headers.clone(),
      body: CacheBody::Memory(e.body.clone()),
      age_secs: now.duration_since(e.stored_at).as_secs(),
      stale,
      tier: CacheTier::Memory,
      revalidated,
    };

    if e.expires_at > now {
      e.last_accessed = now;
      let h = make_hit(e, false, false);
      self.hits += 1;
      return MemLookup::Fresh(h);
    }

    if now < e.expires_at + e.swr {
      e.last_accessed = now;
      let lead = match e.revalidate_started {
        None => true,
        Some(started) => now.duration_since(started) >= REVALIDATE_RETRY,
      };
      if lead {
        e.revalidate_started = Some(now);
      }
      let h = make_hit(e, true, false);
      let origin_etag = e.origin_etag.clone();
      let origin_last_modified = e.origin_last_modified.clone();
      self.hits += 1;
      return MemLookup::StaleRevalidate {
        hit: h,
        lead,
        origin_etag,
        origin_last_modified,
      };
    }

    // Expired: if it carries an origin validator and revalidation is enabled,
    // keep it for conditional `304` revalidation within the retention window.
    let has_validator = e.origin_etag.is_some() || e.origin_last_modified.is_some();
    let retention = max_stale.max(MEM_REVALIDATE_RETENTION);
    if allow_revalidate && e.revalidate && has_validator && now < e.expires_at + retention {
      let origin_etag = e.origin_etag.clone();
      let origin_last_modified = e.origin_last_modified.clone();
      self.misses += 1;
      return MemLookup::NeedsRevalidate {
        origin_etag,
        origin_last_modified,
      };
    }

    // Past all windows: drop unless resilient serve-stale still covers it.
    if !(e.resilient && now < e.expires_at + max_stale)
      && let Some(removed) = self.entries.remove(key)
    {
      self.total_bytes = self.total_bytes.saturating_sub(removed.body.len() as u64);
    }
    self.misses += 1;
    MemLookup::Miss
  }

  /// Returns the status and stored headers of an existing entry, used to
  /// evaluate merged headers on a `304 Not Modified` revalidation.
  pub(crate) fn stored_entry_meta(&self, key: &str) -> Option<(u16, Vec<(String, String)>)> {
    let e = self.entries.get(key)?;
    Some((e.status, e.headers.clone()))
  }

  /// Refreshes an existing in-memory entry in-place after an origin `304 Not
  /// Modified` response, returning the refreshed hit without copying the body.
  pub(crate) fn refresh_revalidated(
    &mut self,
    key: &str,
    res_304_headers: &[(String, String)],
    new_ttl: Duration,
    new_swr: Duration,
  ) -> Option<CacheHit> {
    let now = Instant::now();
    let e = self.entries.get_mut(key)?;
    let merged = merge_revalidated_headers(&e.headers, res_304_headers);
    let new_vals = extract_origin_validators(res_304_headers);
    if new_vals.etag.is_some() {
      e.origin_etag = new_vals.etag;
    }
    if new_vals.last_modified.is_some() {
      e.origin_last_modified = new_vals.last_modified;
    }
    let new_tags = response_surrogate_keys(&merged);
    if !new_tags.is_empty() {
      e.surrogate_keys = new_tags;
    }
    e.headers = merged;
    e.stored_at = now;
    e.expires_at = now + new_ttl;
    e.last_accessed = now;
    e.swr = new_swr;
    e.revalidate_started = None;
    self.revalidated += 1;
    self.hits += 1;
    Some(CacheHit {
      status: e.status,
      headers: e.headers.clone(),
      body: CacheBody::Memory(e.body.clone()),
      age_secs: 0,
      stale: false,
      tier: CacheTier::Memory,
      revalidated: true,
    })
  }

  /// Outage path: returns a resilient entry still inside `max_stale`.
  pub(crate) fn get_for_outage(&mut self, key: &str, max_stale: Duration) -> Option<CacheHit> {
    let now = Instant::now();
    let e = self.entries.get(key)?;
    if !e.resilient || now >= e.expires_at + max_stale {
      if now >= e.expires_at
        && !(e.revalidate && (e.origin_etag.is_some() || e.origin_last_modified.is_some()))
        && let Some(removed) = self.entries.remove(key)
      {
        self.total_bytes = self.total_bytes.saturating_sub(removed.body.len() as u64);
      }
      return None;
    }
    Some(CacheHit {
      status: e.status,
      headers: e.headers.clone(),
      body: CacheBody::Memory(e.body.clone()),
      age_secs: now.duration_since(e.stored_at).as_secs(),
      stale: e.expires_at <= now,
      tier: CacheTier::Memory,
      revalidated: false,
    })
  }

  /// Stores a response in memory if it fits within `max_object_bytes` and
  /// `max_bytes / 4`, evicting expired entries first and then soonest-to-expire.
  pub(crate) fn insert(&mut self, item: MemInsert) -> bool {
    let size = item.body.len() as u64;
    let per_entry_cap = item.max_object_bytes.min(item.max_bytes / 4);
    if size > per_entry_cap {
      return false;
    }
    if let Some(old) = self.entries.remove(&item.key) {
      self.total_bytes = self.total_bytes.saturating_sub(old.body.len() as u64);
    }
    if self.total_bytes + size > item.max_bytes {
      let now = Instant::now();
      let mut victims: Vec<(String, Instant)> = self
        .entries
        .iter()
        .map(|(k, e)| (k.clone(), e.expires_at))
        .collect();
      victims.sort_by_key(|(_, exp)| *exp);
      for (k, exp) in victims {
        if self.total_bytes + size <= item.max_bytes && exp > now {
          break;
        }
        if let Some(e) = self.entries.remove(&k) {
          self.total_bytes = self.total_bytes.saturating_sub(e.body.len() as u64);
        }
      }
    }
    if self.total_bytes + size > item.max_bytes {
      return false;
    }
    self.total_bytes += size;
    let mut headers = item.headers;
    if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("etag")) {
      headers.push(("etag".to_string(), synthesize_etag(&item.body)));
    }
    let now = Instant::now();
    self.entries.insert(
      item.key,
      CachedMemEntry {
        host: item.host,
        uri: item.uri,
        status: item.status,
        headers,
        body: item.body,
        origin_etag: item.validators.etag,
        origin_last_modified: item.validators.last_modified,
        stored_at: now,
        expires_at: now + item.ttl,
        last_accessed: now,
        surrogate_keys: item.surrogate_keys,
        resilient: item.resilient,
        revalidate: item.revalidate,
        swr: item.swr,
        revalidate_started: None,
      },
    );
    true
  }

  pub(crate) fn remove(&mut self, key: &str) -> bool {
    if let Some(e) = self.entries.remove(key) {
      self.total_bytes = self.total_bytes.saturating_sub(e.body.len() as u64);
      return true;
    }
    false
  }

  pub(crate) fn purge_host(&mut self, host: &str) -> usize {
    let keys: Vec<String> = self
      .entries
      .iter()
      .filter(|(k, e)| {
        if !e.host.is_empty() {
          e.host.eq_ignore_ascii_case(host)
        } else {
          k.split_once('|')
            .is_some_and(|(h, _)| h.eq_ignore_ascii_case(host))
        }
      })
      .map(|(k, _)| k.clone())
      .collect();
    for key in &keys {
      self.remove(key);
    }
    keys.len()
  }

  pub(crate) fn purge_by_surrogate(&mut self, tag: &str) -> usize {
    let keys: Vec<String> = self
      .entries
      .iter()
      .filter(|(_, e)| e.surrogate_keys.iter().any(|t| t == tag))
      .map(|(k, _)| k.clone())
      .collect();
    for key in &keys {
      self.remove(key);
    }
    keys.len()
  }

  pub(crate) fn purge_matching(&mut self, host: Option<&str>, path_prefix: Option<&str>) -> usize {
    if host.is_none() && path_prefix.is_none() {
      let removed = self.entries.len();
      self.clear();
      return removed;
    }
    let keys: Vec<String> = self
      .entries
      .iter()
      .filter(|(k, e)| {
        let (key_host, key_uri) = if !e.host.is_empty() || !e.uri.is_empty() {
          (e.host.as_str(), e.uri.as_str())
        } else {
          k.split_once('|').unwrap_or(("", k.as_str()))
        };
        host.is_none_or(|h| key_host.eq_ignore_ascii_case(h))
          && path_prefix.is_none_or(|p| key_uri.starts_with(p))
      })
      .map(|(k, _)| k.clone())
      .collect();
    for key in &keys {
      self.remove(key);
    }
    keys.len()
  }
}

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;
