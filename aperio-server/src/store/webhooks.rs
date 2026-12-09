//! The webhook record format, kept for what crosses releases: the
//! `webhooks` section of a dump, and the rows an earlier release left in the
//! server's own `webhooks` and `webhook_deliveries` tables.
//!
//! Webhooks themselves are the `webhooks` module's, which stores each
//! definition in its KV namespace as this same JSON under [`hook_key`], and
//! each delivery under `d:<millis>:<id>`. Nothing here delivers, lists or
//! deletes; the server only translates between a dump (or an old table) and
//! the module's storage.

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// The module that owns webhooks, and the key prefixes of its records.
pub const MODULE: &str = "webhooks";
pub const HOOK_PREFIX: &str = "w:";
pub const DELIVERY_PREFIX: &str = "d:";

/// Delivery payload format of a webhook: raw JSON, or a ready-made message
/// for a chat service's incoming-webhook endpoint.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum WebhookFormat {
  /// Raw `{event, timestamp, data}` JSON (default).
  #[default]
  Generic,
  /// Slack incoming-webhook message: a coloured attachment (card with fields).
  Slack,
  /// Discord webhook message: a rich embed (coloured card with title + fields).
  Discord,
  /// Microsoft Teams incoming-webhook MessageCard.
  Teams,
}

/// A webhook definition: which events to deliver to which URL.
#[derive(Serialize, Deserialize, Clone, utoipa::ToSchema)]
pub struct Webhook {
  pub id: String,
  pub name: String,
  pub url: String,
  /// Subscribed event names; `["*"]` (or empty) = all events.
  pub events: Vec<String>,
  pub enabled: bool,
  pub created_at: u64,
  /// Delivery payload format (rows predating the field are `generic`).
  #[serde(default)]
  pub format: WebhookFormat,
  /// Optional HMAC signing secret. When set, deliveries carry
  /// `X-Aperio-Timestamp` and `X-Aperio-Signature: sha256=<hex>` computed over
  /// `"<timestamp>.<body>"`, so the receiver can verify origin and freshness.
  /// Never exposed through the list API (only persisted here).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub secret: Option<String>,
  /// Organization that owns this webhook (`None` = the implicit master org).
  /// Deliveries fire only for events in the same organization, and the webhook
  /// is visible/manageable only within it.
  #[serde(default)]
  pub org_id: Option<String>,
}

/// The module's storage key for a webhook. Must match the module's.
pub fn hook_key(id: &str) -> String {
  format!("{HOOK_PREFIX}{id}")
}

/// The module's storage key for a delivery row an earlier release kept:
/// its first attempt in milliseconds, zero-padded, then its id. Must match
/// `delivery_key` in the module.
fn delivery_key(row: &serde_json::Value) -> Option<String> {
  let id = row.get("id")?.as_str()?;
  let secs = row.get("created_at").and_then(|v| v.as_u64()).unwrap_or(0);
  Some(format!("{DELIVERY_PREFIX}{:015}:{id}", secs * 1000))
}

/// Takes the definitions and deliveries an earlier release kept in the
/// server's own tables and empties them, as `(key, json)` rows for the caller
/// to hand to the module. Empty once done.
pub fn take_legacy_rows(data_dir: &str) -> Vec<(String, String)> {
  let conn = crate::store::open_db(data_dir);
  let mut rows: Vec<(String, String)> = Vec::new();
  let hooks: Vec<serde_json::Value> = crate::store::load_all(&conn, "webhooks");
  for hook in &hooks {
    if let Some(id) = hook.get("id").and_then(|v| v.as_str()) {
      rows.push((hook_key(id), hook.to_string()));
    }
  }
  let deliveries: Vec<serde_json::Value> = crate::store::load_all(&conn, "webhook_deliveries");
  for d in &deliveries {
    if let Some(key) = delivery_key(d) {
      rows.push((key, d.to_string()));
    }
  }
  if rows.is_empty() {
    return rows;
  }
  for table in ["webhooks", "webhook_deliveries"] {
    if let Err(e) = conn.execute(&format!("DELETE FROM {table}"), []) {
      warn!("Could not empty the old {table} table after moving it to the webhooks module: {e}");
    }
  }
  info!(
    "Moved {} webhook(s) and {} delivery record(s) to the webhooks module",
    hooks.len(),
    deliveries.len()
  );
  rows
}

#[cfg(test)]
#[path = "webhooks_tests.rs"]
mod tests;
