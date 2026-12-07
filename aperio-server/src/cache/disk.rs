//! Tier 2: NGINX-style persistent on-disk response cache.
//!
//! Layout under `<cache_dir>`:
//! - `index.db`: SQLite metadata and LRU index (WAL mode, survives restarts).
//! - `tmp/<uuid>.part`: in-progress streamed writes before atomic commit.
//! - `<ab>/<cd>/<sha256_hex>-<gen>.body`: immutable raw payload files (2-level
//!   hashed subdirectories prevent slow flat directories).
//!
//! Active file readers hold a [`DiskLease`]; retiring a superseded or evicted
//! generation defers unlinking until the last reader finishes, keeping
//! concurrent streaming and eviction safe on both Unix and Windows.

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::{debug, warn};

use super::memory::REVALIDATE_RETRY;
use super::policy::{
  OriginValidators, extract_origin_validators, merge_revalidated_headers, response_surrogate_keys,
};
use super::{CacheBody, CacheHit, CacheTier, TierStats};

/// Current wall-clock time in Unix milliseconds.
pub(crate) fn now_unix_ms() -> i64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_millis() as i64)
    .unwrap_or(0)
}

/// Tracks open body files so an eviction, purge, or generation replacement
/// never deletes a file still being streamed to a visitor (critical on
/// Windows and clean on Unix).
#[derive(Default)]
struct ActiveFiles {
  inner: Mutex<HashMap<PathBuf, FileRef>>,
}

struct FileRef {
  readers: usize,
  pending_delete: bool,
}

impl ActiveFiles {
  fn acquire(self: &Arc<Self>, path: PathBuf) -> DiskLease {
    let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(path.clone()).or_insert(FileRef {
      readers: 0,
      pending_delete: false,
    });
    entry.readers += 1;
    DiskLease {
      path,
      active: Arc::clone(self),
    }
  }

  fn retire(&self, path: &Path) {
    let remove_now = {
      let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
      match map.get_mut(path) {
        Some(r) if r.readers > 0 => {
          r.pending_delete = true;
          false
        }
        _ => {
          map.remove(path);
          true
        }
      }
    };
    if remove_now {
      let _ = std::fs::remove_file(path);
    }
  }
}

/// RAII lease keeping a cached disk body file alive while a visitor streams it.
#[derive(Clone)]
pub(crate) struct DiskLease {
  path: PathBuf,
  active: Arc<ActiveFiles>,
}

impl DiskLease {
  pub(crate) fn path(&self) -> &Path {
    &self.path
  }
}

impl Drop for DiskLease {
  fn drop(&mut self) {
    let remove_now = {
      let mut map = self.active.inner.lock().unwrap_or_else(|e| e.into_inner());
      if let Some(r) = map.get_mut(&self.path) {
        r.readers = r.readers.saturating_sub(1);
        if r.readers == 0 {
          let pending = r.pending_delete;
          map.remove(&self.path);
          pending
        } else {
          false
        }
      } else {
        false
      }
    };
    if remove_now {
      let _ = std::fs::remove_file(&self.path);
    }
  }
}

/// Metadata passed when committing a finished temp file into the disk cache.
pub(crate) struct DiskCommit {
  pub(crate) key: String,
  pub(crate) parent_key: String,
  pub(crate) slice_index: i64,
  pub(crate) entity_size: u64,
  pub(crate) host: String,
  pub(crate) uri: String,
  pub(crate) status: u16,
  pub(crate) headers: Vec<(String, String)>,
  pub(crate) body_len: u64,
  pub(crate) ttl: Duration,
  pub(crate) swr: Duration,
  pub(crate) resilient: bool,
  pub(crate) revalidate: bool,
  pub(crate) surrogate_keys: Vec<String>,
  pub(crate) validators: OriginValidators,
}

/// Outcome of a persistent disk lookup.
pub(crate) enum DiskLookup {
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

/// Summary metadata of cached slices under one `parent_key`.
#[derive(Debug, Clone)]
pub(crate) struct SliceGroupMeta {
  pub(crate) entity_size: u64,
  pub(crate) origin_etag: Option<String>,
}

/// Persistent on-disk cache backed by a SQLite index and 2-level hashed body
/// files.
pub(crate) struct DiskCache {
  root: PathBuf,
  conn: Mutex<Connection>,
  active: Arc<ActiveFiles>,
  swr_inflight: Mutex<HashMap<String, Instant>>,
  hits: AtomicU64,
  misses: AtomicU64,
  revalidated: AtomicU64,
}

impl DiskCache {
  /// Opens or initializes the persistent cache under `root`, cleaning any
  /// leftover `.part` files from an earlier crash.
  pub(crate) fn open(root: PathBuf) -> Result<Self, String> {
    std::fs::create_dir_all(root.join("tmp"))
      .map_err(|e| format!("cannot create persistent cache dir {:?}: {e}", root))?;
    let db_path = root.join("index.db");
    let conn = open_index_db(&db_path).map_err(|e| format!("cannot open cache index: {e}"))?;

    // Clean orphaned temp files left behind by an unclean shutdown.
    if let Ok(entries) = std::fs::read_dir(root.join("tmp")) {
      for entry in entries.flatten() {
        let _ = std::fs::remove_file(entry.path());
      }
    }

    let cache = DiskCache {
      root,
      conn: Mutex::new(conn),
      active: Arc::new(ActiveFiles::default()),
      swr_inflight: Mutex::new(HashMap::new()),
      hits: AtomicU64::new(0),
      misses: AtomicU64::new(0),
      revalidated: AtomicU64::new(0),
    };
    cache.reconcile_missing_files();
    Ok(cache)
  }

  /// Root directory of this persistent cache (used by [`CacheTeeWriter`] to
  /// stage `<root>/tmp/<uuid>.part` files on the same filesystem for atomic
  /// rename).
  pub(crate) fn root(&self) -> &Path {
    &self.root
  }

  /// Drops index rows whose `.body` file vanished on disk.
  fn reconcile_missing_files(&self) {
    let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
    let rows: Vec<(String, String)> = conn
      .prepare("SELECT key, body_relpath FROM entries")
      .and_then(|mut s| {
        s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
          .collect::<Result<Vec<_>, _>>()
      })
      .unwrap_or_default();
    let mut removed = 0usize;
    for (key, rel) in rows {
      if !self.root.join(&rel).exists() {
        let _ = conn.execute("DELETE FROM entries WHERE key = ?1", [key]);
        removed += 1;
      }
    }
    if removed > 0 {
      debug!(
        "Persistent cache reconciliation dropped {removed} index row(s) with missing body files"
      );
    }
  }

  /// Writes an in-memory byte slice atomically into the disk cache.
  pub(crate) fn insert_bytes(
    &self,
    body: &[u8],
    commit: DiskCommit,
    max_bytes: u64,
    max_file_bytes: u64,
  ) -> bool {
    if body.len() as u64 > max_file_bytes || body.len() as u64 > max_bytes {
      return false;
    }
    let tmp = self
      .root
      .join("tmp")
      .join(format!("{}.part", uuid::Uuid::new_v4()));
    if std::fs::write(&tmp, body).is_err() {
      let _ = std::fs::remove_file(&tmp);
      return false;
    }
    self.commit_temp_file(&tmp, commit, max_bytes, max_file_bytes)
  }

  /// Atomically moves a completed temp file into the 2-level cache tree,
  /// updates `index.db`, retires any previous generation, and enforces the
  /// disk budget. Always removes `tmp_path` on failure.
  pub(crate) fn commit_temp_file(
    &self,
    tmp_path: &Path,
    commit: DiskCommit,
    max_bytes: u64,
    max_file_bytes: u64,
  ) -> bool {
    self
      .commit_temp_file_and_lease(tmp_path, commit, max_bytes, max_file_bytes)
      .is_some()
  }

  /// Like [`commit_temp_file`], returning an active [`DiskLease`] held before
  /// budget eviction runs so the caller can immediately stream the committed
  /// file (used by aligned range-slice caching).
  pub(crate) fn commit_temp_file_and_lease(
    &self,
    tmp_path: &Path,
    commit: DiskCommit,
    max_bytes: u64,
    max_file_bytes: u64,
  ) -> Option<DiskLease> {
    if commit.body_len > max_file_bytes || commit.body_len > max_bytes {
      let _ = std::fs::remove_file(tmp_path);
      return None;
    }
    let hash_hex = sha256_hex(&commit.key);
    let now_ms = now_unix_ms();
    let expires_ms = now_ms.saturating_add(commit.ttl.as_millis() as i64);
    let swr_ms = commit.swr.as_millis() as i64;
    let headers_json = match serde_json::to_string(&commit.headers) {
      Ok(j) => j,
      Err(_) => {
        let _ = std::fs::remove_file(tmp_path);
        return None;
      }
    };
    let surrogate_str = commit.surrogate_keys.join(" ");

    let (old_rel, next_gen) = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      let existing: Option<(String, i64)> = conn
        .query_row(
          "SELECT body_relpath, gen FROM entries WHERE key = ?1",
          [&commit.key],
          |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap_or(None);
      match existing {
        Some((rel, g)) => (Some(rel), g + 1),
        None => (None, 1),
      }
    };

    let rel_path = format!(
      "{}/{}/{}-{}.body",
      &hash_hex[0..2],
      &hash_hex[2..4],
      hash_hex,
      next_gen
    );
    let dest = self.root.join(&rel_path);
    if let Some(parent) = dest.parent()
      && std::fs::create_dir_all(parent).is_err()
    {
      let _ = std::fs::remove_file(tmp_path);
      return None;
    }
    if let Err(e) = std::fs::rename(tmp_path, &dest) {
      warn!(
        "Persistent cache failed to rename {:?} -> {:?}: {}",
        tmp_path, dest, e
      );
      let _ = std::fs::remove_file(tmp_path);
      return None;
    }
    let lease = self.active.acquire(dest.clone());

    let retired = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      let res = conn.execute(
        "INSERT INTO entries (
           key, parent_key, slice_index, entity_size, host, uri, status,
           headers_json, body_relpath, body_len, gen, origin_etag,
           origin_last_modified, surrogate_keys, resilient, revalidate,
           stored_at, expires_at, swr_secs, last_accessed
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)
         ON CONFLICT(key) DO UPDATE SET
           parent_key=excluded.parent_key,
           slice_index=excluded.slice_index,
           entity_size=excluded.entity_size,
           host=excluded.host,
           uri=excluded.uri,
           status=excluded.status,
           headers_json=excluded.headers_json,
           body_relpath=excluded.body_relpath,
           body_len=excluded.body_len,
           gen=excluded.gen,
           origin_etag=excluded.origin_etag,
           origin_last_modified=excluded.origin_last_modified,
           surrogate_keys=excluded.surrogate_keys,
           resilient=excluded.resilient,
           revalidate=excluded.revalidate,
           stored_at=excluded.stored_at,
           expires_at=excluded.expires_at,
           swr_secs=excluded.swr_secs,
           last_accessed=excluded.last_accessed",
        params![
          commit.key,
          commit.parent_key,
          commit.slice_index,
          commit.entity_size as i64,
          commit.host,
          commit.uri,
          commit.status as i64,
          headers_json,
          rel_path,
          commit.body_len as i64,
          next_gen,
          commit.validators.etag,
          commit.validators.last_modified,
          surrogate_str,
          i64::from(commit.resilient),
          i64::from(commit.revalidate),
          now_ms,
          expires_ms,
          swr_ms,
          now_ms,
        ],
      );
      if let Err(e) = res {
        warn!("Persistent cache index write failed: {}", e);
        drop(lease);
        let _ = std::fs::remove_file(&dest);
        return None;
      }
      self.evict_over_budget_locked(&conn, max_bytes, now_ms)
    };

    if let Some(old) = old_rel {
      self.active.retire(&self.root.join(old));
    }
    for rel in retired {
      self.active.retire(&self.root.join(rel));
    }
    Some(lease)
  }

  /// Looks up `key` in the persistent index.
  pub(crate) fn lookup(
    &self,
    key: &str,
    max_stale: Duration,
    revalidate_retention: Duration,
    allow_revalidate: bool,
  ) -> DiskLookup {
    let now_ms = now_unix_ms();
    let row = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      load_entry(&conn, key)
    };
    let Some(e) = row else {
      self.misses.fetch_add(1, Ordering::Relaxed);
      return DiskLookup::Miss;
    };
    let full_path = self.root.join(&e.body_relpath);
    if !full_path.exists() {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      let _ = conn.execute("DELETE FROM entries WHERE key = ?1", [key]);
      self.misses.fetch_add(1, Ordering::Relaxed);
      return DiskLookup::Miss;
    }

    let age_secs = now_ms.saturating_sub(e.stored_at_ms).max(0) as u64 / 1000;

    if e.expires_at_ms > now_ms {
      self.touch_accessed(key, now_ms);
      let lease = self.active.acquire(full_path);
      self.hits.fetch_add(1, Ordering::Relaxed);
      return DiskLookup::Fresh(CacheHit {
        status: e.status,
        headers: e.headers,
        body: CacheBody::Disk {
          lease,
          len: e.body_len,
        },
        age_secs,
        stale: false,
        tier: CacheTier::Persistent,
        revalidated: false,
      });
    }

    if e.swr_ms > 0 && now_ms < e.expires_at_ms.saturating_add(e.swr_ms) {
      self.touch_accessed(key, now_ms);
      let lead = {
        let mut inflight = self.swr_inflight.lock().unwrap_or_else(|e| e.into_inner());
        let now_inst = Instant::now();
        let is_lead = match inflight.get(key) {
          None => true,
          Some(started) => now_inst.duration_since(*started) >= REVALIDATE_RETRY,
        };
        if is_lead {
          inflight.insert(key.to_string(), now_inst);
        }
        is_lead
      };
      let lease = self.active.acquire(full_path);
      self.hits.fetch_add(1, Ordering::Relaxed);
      return DiskLookup::StaleRevalidate {
        hit: CacheHit {
          status: e.status,
          headers: e.headers,
          body: CacheBody::Disk {
            lease,
            len: e.body_len,
          },
          age_secs,
          stale: true,
          tier: CacheTier::Persistent,
          revalidated: false,
        },
        lead,
        origin_etag: e.origin_etag,
        origin_last_modified: e.origin_last_modified,
      };
    }

    let has_validator = e.origin_etag.is_some() || e.origin_last_modified.is_some();
    let retention_ms = revalidate_retention.max(max_stale).as_millis() as i64;
    if allow_revalidate
      && e.revalidate
      && has_validator
      && now_ms < e.expires_at_ms.saturating_add(retention_ms)
    {
      self.misses.fetch_add(1, Ordering::Relaxed);
      return DiskLookup::NeedsRevalidate {
        origin_etag: e.origin_etag,
        origin_last_modified: e.origin_last_modified,
      };
    }

    let max_stale_ms = max_stale.as_millis() as i64;
    if !(e.resilient && now_ms < e.expires_at_ms.saturating_add(max_stale_ms)) {
      self.remove(key);
    }
    self.misses.fetch_add(1, Ordering::Relaxed);
    DiskLookup::Miss
  }

  /// Returns the status and stored headers of an existing disk entry, used to
  /// evaluate merged headers on a `304 Not Modified` revalidation.
  pub(crate) fn stored_entry_meta(&self, key: &str) -> Option<(u16, Vec<(String, String)>)> {
    let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
    let e = load_entry(&conn, key)?;
    Some((e.status, e.headers))
  }

  /// Refreshes an expired disk entry in-place after an origin `304 Not
  /// Modified` response: zero bytes rewritten on disk!
  pub(crate) fn refresh_revalidated(
    &self,
    key: &str,
    res_304_headers: &[(String, String)],
    new_ttl: Duration,
    new_swr: Duration,
  ) -> Option<CacheHit> {
    let now_ms = now_unix_ms();
    let expires_ms = now_ms.saturating_add(new_ttl.as_millis() as i64);
    let swr_ms = new_swr.as_millis() as i64;

    let entry = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      let mut e = load_entry(&conn, key)?;
      let full_path = self.root.join(&e.body_relpath);
      if !full_path.exists() {
        let _ = conn.execute("DELETE FROM entries WHERE key = ?1", [key]);
        return None;
      }
      let merged = merge_revalidated_headers(&e.headers, res_304_headers);
      let new_vals = extract_origin_validators(res_304_headers);
      let etag = new_vals.etag.or(e.origin_etag.take());
      let lm = new_vals.last_modified.or(e.origin_last_modified.take());
      let new_tags = response_surrogate_keys(&merged);
      let headers_json = serde_json::to_string(&merged).ok()?;
      if !new_tags.is_empty() {
        let tags_str = new_tags.join(" ");
        let _ = conn.execute(
          "UPDATE entries SET headers_json=?1, origin_etag=?2, origin_last_modified=?3,
             surrogate_keys=?4, stored_at=?5, expires_at=?6, swr_secs=?7, last_accessed=?8
           WHERE key=?9",
          params![
            headers_json,
            etag,
            lm,
            tags_str,
            now_ms,
            expires_ms,
            swr_ms,
            now_ms,
            key
          ],
        );
      } else {
        let _ = conn.execute(
          "UPDATE entries SET headers_json=?1, origin_etag=?2, origin_last_modified=?3,
             stored_at=?4, expires_at=?5, swr_secs=?6, last_accessed=?7
           WHERE key=?8",
          params![
            headers_json,
            etag,
            lm,
            now_ms,
            expires_ms,
            swr_ms,
            now_ms,
            key
          ],
        );
      }
      e.headers = merged;
      e
    };

    self
      .swr_inflight
      .lock()
      .unwrap_or_else(|e| e.into_inner())
      .remove(key);
    let lease = self.active.acquire(self.root.join(&entry.body_relpath));
    self.revalidated.fetch_add(1, Ordering::Relaxed);
    self.hits.fetch_add(1, Ordering::Relaxed);
    Some(CacheHit {
      status: entry.status,
      headers: entry.headers,
      body: CacheBody::Disk {
        lease,
        len: entry.body_len,
      },
      age_secs: 0,
      stale: false,
      tier: CacheTier::Persistent,
      revalidated: true,
    })
  }

  /// Outage path: returns a resilient disk entry inside `max_stale`.
  pub(crate) fn get_for_outage(&self, key: &str, max_stale: Duration) -> Option<CacheHit> {
    let now_ms = now_unix_ms();
    let max_stale_ms = max_stale.as_millis() as i64;
    let e = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      load_entry(&conn, key)?
    };
    if !e.resilient || now_ms >= e.expires_at_ms.saturating_add(max_stale_ms) {
      return None;
    }
    let full_path = self.root.join(&e.body_relpath);
    if !full_path.exists() {
      return None;
    }
    let lease = self.active.acquire(full_path);
    let age_secs = now_ms.saturating_sub(e.stored_at_ms).max(0) as u64 / 1000;
    Some(CacheHit {
      status: e.status,
      headers: e.headers,
      body: CacheBody::Disk {
        lease,
        len: e.body_len,
      },
      age_secs,
      stale: e.expires_at_ms <= now_ms,
      tier: CacheTier::Persistent,
      revalidated: false,
    })
  }

  /// Known entity size and origin ETag for a sliced object's `parent_key`.
  pub(crate) fn slice_group_meta(&self, parent_key: &str) -> Option<SliceGroupMeta> {
    let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
    conn
      .query_row(
        "SELECT entity_size, origin_etag FROM entries WHERE parent_key = ?1 AND entity_size > 0 LIMIT 1",
        [parent_key],
        |r| {
          Ok(SliceGroupMeta {
            entity_size: r.get::<_, i64>(0)? as u64,
            origin_etag: r.get(1)?,
          })
        },
      )
      .optional()
      .unwrap_or(None)
  }

  /// Removes every slice entry belonging to `parent_key` (e.g. when the origin
  /// ETag changes mid-download).
  pub(crate) fn purge_parent(&self, parent_key: &str) -> usize {
    let rels: Vec<String> = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      let list: Vec<String> = conn
        .prepare("SELECT body_relpath FROM entries WHERE parent_key = ?1")
        .and_then(|mut s| {
          s.query_map([parent_key], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default();
      let _ = conn.execute("DELETE FROM entries WHERE parent_key = ?1", [parent_key]);
      list
    };
    let count = rels.len();
    for rel in rels {
      self.active.retire(&self.root.join(rel));
    }
    count
  }

  pub(crate) fn remove(&self, key: &str) -> bool {
    let rel: Option<String> = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      let rel = conn
        .query_row(
          "SELECT body_relpath FROM entries WHERE key = ?1",
          [key],
          |r| r.get::<_, String>(0),
        )
        .optional()
        .unwrap_or(None);
      if rel.is_some() {
        let _ = conn.execute("DELETE FROM entries WHERE key = ?1", [key]);
      }
      rel
    };
    if let Some(r) = rel {
      self.active.retire(&self.root.join(r));
      true
    } else {
      false
    }
  }

  pub(crate) fn clear(&self) -> usize {
    let rels: Vec<String> = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      let list: Vec<String> = conn
        .prepare("SELECT body_relpath FROM entries")
        .and_then(|mut s| {
          s.query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default();
      let _ = conn.execute("DELETE FROM entries", []);
      list
    };
    let count = rels.len();
    for rel in rels {
      self.active.retire(&self.root.join(rel));
    }
    count
  }

  pub(crate) fn purge_host(&self, host: &str) -> usize {
    self.purge_matching(Some(host), None)
  }

  pub(crate) fn purge_by_surrogate(&self, tag: &str) -> usize {
    let (keys, rels): (Vec<String>, Vec<String>) = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      let rows: Vec<(String, String, String)> = conn
        .prepare("SELECT key, body_relpath, surrogate_keys FROM entries WHERE surrogate_keys != ''")
        .and_then(|mut s| {
          s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default();
      let mut ks = Vec::new();
      let mut rs = Vec::new();
      for (k, rel, tags) in rows {
        if tags.split_whitespace().any(|t| t == tag) {
          let _ = conn.execute("DELETE FROM entries WHERE key = ?1", [&k]);
          ks.push(k);
          rs.push(rel);
        }
      }
      (ks, rs)
    };
    for rel in rels {
      self.active.retire(&self.root.join(rel));
    }
    keys.len()
  }

  pub(crate) fn purge_matching(&self, host: Option<&str>, path_prefix: Option<&str>) -> usize {
    if host.is_none() && path_prefix.is_none() {
      return self.clear();
    }
    let rels: Vec<String> = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      let rows: Vec<(String, String, String, String)> = conn
        .prepare("SELECT key, host, uri, body_relpath FROM entries")
        .and_then(|mut s| {
          s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default();
      let mut removed = Vec::new();
      for (k, h, u, rel) in rows {
        if host.is_none_or(|want| h.eq_ignore_ascii_case(want))
          && path_prefix.is_none_or(|p| u.starts_with(p))
        {
          let _ = conn.execute("DELETE FROM entries WHERE key = ?1", [&k]);
          removed.push(rel);
        }
      }
      removed
    };
    let count = rels.len();
    for rel in rels {
      self.active.retire(&self.root.join(rel));
    }
    count
  }

  /// Background sweep: drops expired entries past both `max_stale` and
  /// `revalidate_retention`, then enforces `max_bytes` via LRU.
  pub(crate) fn sweep(
    &self,
    max_bytes: u64,
    max_stale: Duration,
    revalidate_retention: Duration,
  ) -> usize {
    let now_ms = now_unix_ms();
    let max_stale_ms = max_stale.as_millis() as i64;
    let retention_ms = revalidate_retention.as_millis() as i64;
    let rels = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      let mut dropped: Vec<String> = Vec::new();
      struct SweepRow {
        key: String,
        rel: String,
        exp: i64,
        swr: i64,
        resilient: i64,
        reval: i64,
        etag: Option<String>,
        lm: Option<String>,
      }
      let rows: Vec<SweepRow> = conn
        .prepare(
          "SELECT key, body_relpath, expires_at, swr_secs, resilient, revalidate, origin_etag, origin_last_modified
           FROM entries WHERE expires_at <= ?1",
        )
        .and_then(|mut s| {
          s.query_map([now_ms], |r| {
            Ok(SweepRow {
              key: r.get(0)?,
              rel: r.get(1)?,
              exp: r.get(2)?,
              swr: r.get(3)?,
              resilient: r.get(4)?,
              reval: r.get(5)?,
              etag: r.get(6)?,
              lm: r.get(7)?,
            })
          })?
          .collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default();
      for SweepRow {
        key,
        rel,
        exp,
        swr,
        resilient,
        reval,
        etag,
        lm,
      } in rows
      {
        let in_swr = swr > 0 && now_ms < exp.saturating_add(swr);
        let in_offline = resilient != 0 && now_ms < exp.saturating_add(max_stale_ms);
        let in_reval = reval != 0
          && (etag.is_some() || lm.is_some())
          && now_ms < exp.saturating_add(retention_ms);
        if !in_swr && !in_offline && !in_reval {
          let _ = conn.execute("DELETE FROM entries WHERE key = ?1", [&key]);
          dropped.push(rel);
        }
      }
      dropped.extend(self.evict_over_budget_locked(&conn, max_bytes, now_ms));
      dropped
    };
    let count = rels.len();
    for rel in rels {
      self.active.retire(&self.root.join(rel));
    }
    count
  }

  pub(crate) fn stats(&self) -> TierStats {
    let (entries, bytes) = {
      let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
      conn
        .query_row(
          "SELECT COUNT(*), COALESCE(SUM(body_len), 0) FROM entries",
          [],
          |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as u64)),
        )
        .unwrap_or((0, 0))
    };
    let hits = self.hits.load(Ordering::Relaxed);
    let misses = self.misses.load(Ordering::Relaxed);
    let revalidated = self.revalidated.load(Ordering::Relaxed);
    let total = hits + misses;
    TierStats {
      entries,
      bytes,
      hits,
      misses,
      revalidated,
      hit_ratio: if total == 0 {
        0.0
      } else {
        hits as f64 / total as f64
      },
    }
  }

  fn touch_accessed(&self, key: &str, now_ms: i64) {
    let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
    let _ = conn.execute(
      "UPDATE entries SET last_accessed = ?1 WHERE key = ?2",
      params![now_ms, key],
    );
  }

  fn evict_over_budget_locked(
    &self,
    conn: &Connection,
    max_bytes: u64,
    now_ms: i64,
  ) -> Vec<String> {
    let mut total: u64 = conn
      .query_row("SELECT COALESCE(SUM(body_len), 0) FROM entries", [], |r| {
        Ok(r.get::<_, i64>(0)? as u64)
      })
      .unwrap_or(0);
    if total <= max_bytes {
      return Vec::new();
    }
    // Evict expired entries first, then least recently accessed.
    let candidates: Vec<(String, String, u64)> = conn
      .prepare(
        "SELECT key, body_relpath, body_len FROM entries
         ORDER BY (expires_at <= ?1) DESC, last_accessed ASC",
      )
      .and_then(|mut s| {
        s.query_map([now_ms], |r| {
          Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)? as u64,
          ))
        })?
        .collect::<Result<Vec<_>, _>>()
      })
      .unwrap_or_default();
    let mut retired = Vec::new();
    for (k, rel, len) in candidates {
      if total <= max_bytes {
        break;
      }
      let _ = conn.execute("DELETE FROM entries WHERE key = ?1", [&k]);
      total = total.saturating_sub(len);
      retired.push(rel);
    }
    retired
  }
}

struct StoredDiskRow {
  status: u16,
  headers: Vec<(String, String)>,
  body_relpath: String,
  body_len: u64,
  origin_etag: Option<String>,
  origin_last_modified: Option<String>,
  resilient: bool,
  revalidate: bool,
  stored_at_ms: i64,
  expires_at_ms: i64,
  swr_ms: i64,
}

fn load_entry(conn: &Connection, key: &str) -> Option<StoredDiskRow> {
  conn
    .query_row(
      "SELECT status, headers_json, body_relpath, body_len, origin_etag,
              origin_last_modified, resilient, revalidate, stored_at, expires_at, swr_secs
       FROM entries WHERE key = ?1",
      [key],
      |r| {
        let headers_json: String = r.get(1)?;
        let headers: Vec<(String, String)> =
          serde_json::from_str(&headers_json).unwrap_or_default();
        Ok(StoredDiskRow {
          status: r.get::<_, i64>(0)? as u16,
          headers,
          body_relpath: r.get(2)?,
          body_len: r.get::<_, i64>(3)? as u64,
          origin_etag: r.get(4)?,
          origin_last_modified: r.get(5)?,
          resilient: r.get::<_, i64>(6)? != 0,
          revalidate: r.get::<_, i64>(7)? != 0,
          stored_at_ms: r.get(8)?,
          expires_at_ms: r.get(9)?,
          swr_ms: r.get(10)?,
        })
      },
    )
    .optional()
    .unwrap_or(None)
}

fn open_index_db(path: &Path) -> rusqlite::Result<Connection> {
  let conn = Connection::open(path)?;
  conn.busy_timeout(Duration::from_secs(5))?;
  conn.pragma_update(None, "journal_mode", "WAL")?;
  conn.pragma_update(None, "synchronous", "NORMAL")?;
  conn.execute_batch(
    "CREATE TABLE IF NOT EXISTS entries (
       key TEXT PRIMARY KEY,
       parent_key TEXT NOT NULL DEFAULT '',
       slice_index INTEGER NOT NULL DEFAULT -1,
       entity_size INTEGER NOT NULL DEFAULT 0,
       host TEXT NOT NULL,
       uri TEXT NOT NULL,
       status INTEGER NOT NULL,
       headers_json TEXT NOT NULL,
       body_relpath TEXT NOT NULL,
       body_len INTEGER NOT NULL,
       gen INTEGER NOT NULL,
       origin_etag TEXT,
       origin_last_modified TEXT,
       surrogate_keys TEXT NOT NULL DEFAULT '',
       resilient INTEGER NOT NULL DEFAULT 0,
       revalidate INTEGER NOT NULL DEFAULT 1,
       stored_at INTEGER NOT NULL,
       expires_at INTEGER NOT NULL,
       swr_secs INTEGER NOT NULL DEFAULT 0,
       last_accessed INTEGER NOT NULL
     );
     CREATE INDEX IF NOT EXISTS idx_entries_host ON entries(host);
     CREATE INDEX IF NOT EXISTS idx_entries_parent ON entries(parent_key);
     CREATE INDEX IF NOT EXISTS idx_entries_lru ON entries(last_accessed);
     CREATE INDEX IF NOT EXISTS idx_entries_expires ON entries(expires_at);",
  )?;
  Ok(conn)
}

fn sha256_hex(input: &str) -> String {
  let mut hasher = Sha256::new();
  hasher.update(input.as_bytes());
  hasher
    .finalize()
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect()
}

#[cfg(test)]
#[path = "disk_tests.rs"]
mod tests;
