//! The webhook inbox's record format, kept for what crosses releases: the
//! `inbox` section of a dump, and the rows an earlier release left in the
//! server's own `inbox` table.
//!
//! The inbox itself is the `inbox` module's, which stores each entry in its
//! KV namespace as this same JSON under [`module_key`]. Nothing here captures,
//! lists or deletes; the server only translates between a dump (or an old
//! table) and the module's storage.

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// The module that owns the inbox, and the key prefix of its entries.
pub const MODULE: &str = "inbox";
pub const KEY_PREFIX: &str = "e:";
/// Entries the module keeps; an import keeps the newest this many.
pub const MAX_ENTRIES: usize = 500;

/// One captured webhook.
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct InboxEntry {
  /// Entry UUID.
  pub id: String,
  /// RFC3339 arrival timestamp (with UTC offset, for the dashboard).
  pub timestamp: String,
  pub method: String,
  /// Full request URI including the query string.
  pub uri: String,
  /// Request hostname the webhook was addressed to.
  pub host: Option<String>,
  /// Request headers as forwarded to the tunnel client (raw; redacted at
  /// view time, so re-fire stays byte-accurate).
  pub headers: Vec<(String, String)>,
  /// Base64 request body (possibly truncated).
  pub body: Option<String>,
  /// True when the body exceeded the capture limit or was streamed.
  pub body_truncated: bool,
  /// Status the local backend answered with at arrival time.
  pub status: u16,
  /// Service name of the client that served it (dashboard display).
  pub service: Option<String>,
  /// Organization of the serving client (`None` = master).
  #[serde(default)]
  pub org_id: Option<String>,
}

/// The module's storage key for `entry`: its arrival time in milliseconds,
/// zero-padded, then its id, so the module's newest-first listing is the
/// store's descending key order. Must match `entry_key` in the module.
pub fn module_key(entry: &InboxEntry) -> String {
  let ms = chrono::DateTime::parse_from_rfc3339(&entry.timestamp)
    .map(|t| t.timestamp_millis().max(0) as u64)
    .unwrap_or(0);
  format!("{KEY_PREFIX}{ms:015}:{}", entry.id)
}

/// Takes the rows an earlier release kept in the server's `inbox` table and
/// empties it, for the caller to hand to the module. Empty once done.
pub fn take_legacy_rows(data_dir: &str) -> Vec<InboxEntry> {
  let conn = crate::store::open_db(data_dir);
  let rows: Vec<InboxEntry> = crate::store::load_all(&conn, "inbox");
  if rows.is_empty() {
    return rows;
  }
  if let Err(e) = conn.execute("DELETE FROM inbox", []) {
    warn!("Could not empty the old inbox table after moving it to the inbox module: {e}");
  } else {
    info!(
      "Moved {} webhook inbox entr(ies) to the inbox module",
      rows.len()
    );
  }
  rows
}

#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;
