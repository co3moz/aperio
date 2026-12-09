//! Service availability as the server observes it, and the availability
//! history's record format, kept for the `uptime` section of a dump. The
//! history itself is the `analytics` module's.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Availability state of a service entity at observation time.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Availability {
  /// At least one tunnel connection is healthy and its backend probe passes.
  Up,
  /// Connected, but every connection reports an unhealthy backend (or is
  /// draining/disabled), reachable tunnel, unserved traffic.
  Degraded,
  /// No live tunnel connection.
  Down,
}

/// Seconds spent in each availability state during one calendar day.
#[derive(Serialize, Deserialize, Default, Clone, utoipa::ToSchema)]
pub struct DayAvailability {
  pub up_secs: u64,
  pub degraded_secs: u64,
  pub down_secs: u64,
}

/// Availability history of one service entity (keyed by service name or
/// stable client instance id).
#[derive(Serialize, Deserialize, Clone)]
pub struct EntityUptime {
  /// Current status as of the last tick.
  pub status: Availability,
  /// Unix seconds when the entity was last observed connected (up/degraded).
  pub last_seen: u64,
  /// Organization serving this entity (`None` = master), from the client's
  /// token. The dashboard filters the uptime view to the caller's org.
  #[serde(default)]
  pub org_id: Option<String>,
  /// Daily accrual buckets keyed `YYYY-MM-DD`.
  pub days: HashMap<String, DayAvailability>,
}

/// Takes the availability history an earlier release kept in the `stats`
/// table's `uptime` row and deletes the row, for the caller to hand to the
/// `analytics` module (its KV row `uptime`, the same JSON). `None` once done.
pub fn take_legacy_history(data_dir: &str) -> Option<String> {
  let conn = crate::store::open_db(data_dir);
  let raw: String = conn
    .query_row("SELECT data FROM stats WHERE key = 'uptime'", [], |row| {
      row.get(0)
    })
    .ok()?;
  if let Err(e) = conn.execute("DELETE FROM stats WHERE key = 'uptime'", []) {
    tracing::warn!(
      "Could not remove the old uptime history after moving it to the analytics module: {e}"
    );
  }
  Some(raw)
}

#[cfg(test)]
#[path = "uptime_tests.rs"]
mod tests;
