//! Streaming tee-to-cache writer (`CacheTeeWriter`).
//!
//! Feeds response body chunks into memory or a temporary on-disk `.part` file
//! while those same chunks stream immediately to the visitor. Supports:
//! - `Memory`: buffers in RAM up to `mem_limit`.
//! - `Persistent`: streams straight into `<disk_dir>/tmp/<uuid>.part` up to
//!   `disk_max_file`.
//! - `Auto`: starts in RAM up to `mem_limit` and spills seamlessly to a disk
//!   `.part` file the moment a body grows past the memory cap.
//!
//! Computes an incremental SHA-256 ETag when the origin did not provide one,
//! and removes any unfinished `.part` file automatically on `Drop` if the
//! stream aborts or the visitor disconnects.

use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;

use super::policy::finalize_etag;

/// Where a finished [`CacheTeeWriter`] ended up storing the body.
pub(crate) enum TeeFinished {
  Memory {
    body: axum::body::Bytes,
    synthesized_etag: Option<String>,
  },
  Disk {
    tmp_path: PathBuf,
    body_len: u64,
    synthesized_etag: Option<String>,
  },
  /// Exceeded size caps or hit a disk I/O error; visitor stream continued
  /// unaffected, nothing is committed to cache.
  Abandoned,
}

enum TeeState {
  Memory {
    buf: Vec<u8>,
    mem_limit: usize,
  },
  Auto {
    buf: Vec<u8>,
    mem_limit: usize,
    disk_tmp_dir: PathBuf,
    disk_max_file: u64,
  },
  Disk {
    writer: tokio::io::BufWriter<tokio::fs::File>,
    tmp_path: PathBuf,
    written: u64,
    disk_max_file: u64,
  },
  Abandoned,
}

/// Incremental response-body tee for caching streamed responses (>32 KB and
/// `server_side` targets) without delaying the visitor.
pub(crate) struct CacheTeeWriter {
  state: TeeState,
  hasher: Option<Sha256>,
  /// Tracked separately so `Drop` can unlink an uncommitted temp file even
  /// after an error transitioned `state` or the stream was cancelled.
  pending_tmp: Option<PathBuf>,
}

impl CacheTeeWriter {
  /// Starts a memory-only tee bounded by `mem_limit`.
  pub(crate) fn memory(mem_limit: usize, synthesize_etag: bool) -> Self {
    CacheTeeWriter {
      state: TeeState::Memory {
        buf: Vec::new(),
        mem_limit,
      },
      hasher: synthesize_etag.then(Sha256::new),
      pending_tmp: None,
    }
  }

  /// Starts a persistent-disk tee writing into `<disk_root>/tmp/<uuid>.part`,
  /// bounded by `disk_max_file`.
  pub(crate) async fn disk(
    disk_root: &std::path::Path,
    disk_max_file: u64,
    synthesize_etag: bool,
  ) -> Self {
    let tmp_dir = disk_root.join("tmp");
    let tmp_path = tmp_dir.join(format!("{}.part", uuid::Uuid::new_v4()));
    match tokio::fs::File::create(&tmp_path).await {
      Ok(file) => CacheTeeWriter {
        state: TeeState::Disk {
          writer: tokio::io::BufWriter::with_capacity(64 * 1024, file),
          tmp_path: tmp_path.clone(),
          written: 0,
          disk_max_file,
        },
        hasher: synthesize_etag.then(Sha256::new),
        pending_tmp: Some(tmp_path),
      },
      Err(_) => CacheTeeWriter {
        state: TeeState::Abandoned,
        hasher: None,
        pending_tmp: None,
      },
    }
  }

  /// Starts an `auto` tee: buffers in RAM up to `mem_limit`, spilling to
  /// `<disk_root>/tmp/<uuid>.part` if the stream grows larger.
  pub(crate) fn auto(
    mem_limit: usize,
    disk_root: &std::path::Path,
    disk_max_file: u64,
    synthesize_etag: bool,
  ) -> Self {
    CacheTeeWriter {
      state: TeeState::Auto {
        buf: Vec::new(),
        mem_limit,
        disk_tmp_dir: disk_root.join("tmp"),
        disk_max_file,
      },
      hasher: synthesize_etag.then(Sha256::new),
      pending_tmp: None,
    }
  }

  /// Appends one chunk from the stream. Never returns an error to the caller:
  /// on overflow or I/O failure it silently abandons caching so the visitor's
  /// response stream is never disrupted.
  pub(crate) async fn write_chunk(&mut self, chunk: &[u8]) {
    if chunk.is_empty() || matches!(self.state, TeeState::Abandoned) {
      return;
    }
    if let Some(ref mut h) = self.hasher {
      h.update(chunk);
    }

    let state = std::mem::replace(&mut self.state, TeeState::Abandoned);
    match state {
      TeeState::Memory { mut buf, mem_limit } => {
        if buf.len().saturating_add(chunk.len()) > mem_limit {
          self.abandon();
        } else {
          buf.extend_from_slice(chunk);
          self.state = TeeState::Memory { buf, mem_limit };
        }
      }
      TeeState::Auto {
        mut buf,
        mem_limit,
        disk_tmp_dir,
        disk_max_file,
      } => {
        let next_len = buf.len() as u64 + chunk.len() as u64;
        if next_len <= mem_limit as u64 {
          buf.extend_from_slice(chunk);
          self.state = TeeState::Auto {
            buf,
            mem_limit,
            disk_tmp_dir,
            disk_max_file,
          };
        } else if next_len > disk_max_file {
          self.abandon();
        } else {
          // Spill accumulated RAM bytes + this chunk to a disk temp file.
          let tmp_path = disk_tmp_dir.join(format!("{}.part", uuid::Uuid::new_v4()));
          match tokio::fs::File::create(&tmp_path).await {
            Ok(file) => {
              let mut writer = tokio::io::BufWriter::with_capacity(64 * 1024, file);
              self.pending_tmp = Some(tmp_path.clone());
              if writer.write_all(&buf).await.is_ok() && writer.write_all(chunk).await.is_ok() {
                self.state = TeeState::Disk {
                  writer,
                  tmp_path,
                  written: next_len,
                  disk_max_file,
                };
              } else {
                drop(writer);
                self.abandon();
              }
            }
            Err(_) => {
              self.abandon();
            }
          }
        }
      }
      TeeState::Disk {
        mut writer,
        tmp_path,
        written,
        disk_max_file,
      } => {
        let next_len = written.saturating_add(chunk.len() as u64);
        if next_len > disk_max_file || writer.write_all(chunk).await.is_err() {
          drop(writer);
          self.abandon();
        } else {
          self.state = TeeState::Disk {
            writer,
            tmp_path,
            written: next_len,
            disk_max_file,
          };
        }
      }
      TeeState::Abandoned => {}
    }
  }

  /// False once nothing will come of it: the body outgrew its cap, or a write
  /// failed.
  pub(crate) fn is_storing(&self) -> bool {
    !matches!(self.state, TeeState::Abandoned)
  }

  /// Finalizes the tee after a clean end-of-stream (`ResponseEnd`), flushing
  /// any buffered disk bytes and returning the ready payload for commit.
  pub(crate) async fn finish(mut self) -> TeeFinished {
    let etag = self.hasher.take().map(finalize_etag);
    let state = std::mem::replace(&mut self.state, TeeState::Abandoned);
    match state {
      TeeState::Memory { buf, .. } | TeeState::Auto { buf, .. } => TeeFinished::Memory {
        body: buf.into(),
        synthesized_etag: etag,
      },
      TeeState::Disk {
        mut writer,
        tmp_path,
        written,
        ..
      } => {
        if writer.flush().await.is_err() {
          drop(writer);
          self.abandon();
          return TeeFinished::Abandoned;
        }
        drop(writer);
        // Caller now owns `tmp_path` (commits or deletes it).
        self.pending_tmp = None;
        TeeFinished::Disk {
          tmp_path,
          body_len: written,
          synthesized_etag: etag,
        }
      }
      TeeState::Abandoned => TeeFinished::Abandoned,
    }
  }

  /// Explicitly aborts caching (e.g. on `ResponseAbort` or backend stream
  /// error) and cleans up any staged `.part` file immediately.
  pub(crate) fn abandon(&mut self) {
    self.state = TeeState::Abandoned;
    self.hasher = None;
    if let Some(path) = self.pending_tmp.take() {
      let _ = std::fs::remove_file(path);
    }
  }
}

impl Drop for CacheTeeWriter {
  fn drop(&mut self) {
    if let Some(path) = self.pending_tmp.take() {
      let _ = std::fs::remove_file(path);
    }
  }
}

#[cfg(test)]
#[path = "tee_tests.rs"]
mod tests;
