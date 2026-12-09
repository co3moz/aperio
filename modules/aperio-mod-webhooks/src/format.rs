//! What a delivery looks like on the wire: the payload formats (raw JSON or a
//! chat service's card) and the HMAC signature.

use serde::{Deserialize, Serialize};

/// Delivery payload format of a webhook: raw JSON, or a ready-made message
/// for a chat service's incoming-webhook endpoint.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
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

impl WebhookFormat {
  pub fn parse(raw: &str) -> Option<Self> {
    match raw.trim().to_ascii_lowercase().as_str() {
      "" | "generic" => Some(WebhookFormat::Generic),
      "slack" => Some(WebhookFormat::Slack),
      "discord" => Some(WebhookFormat::Discord),
      "teams" => Some(WebhookFormat::Teams),
      _ => None,
    }
  }

  pub fn as_str(&self) -> &'static str {
    match self {
      WebhookFormat::Generic => "generic",
      WebhookFormat::Slack => "slack",
      WebhookFormat::Discord => "discord",
      WebhookFormat::Teams => "teams",
    }
  }
}

/// The delivery signature: hex HMAC-SHA256 of `"<timestamp>.<body>"` with the
/// webhook's secret. The timestamp is bound into the MAC so a captured
/// delivery cannot be replayed later without the receiver noticing the stale
/// `X-Aperio-Timestamp`.
pub fn sign_payload(secret: &str, timestamp: u64, body: &str) -> String {
  use hmac::{Hmac, Mac};
  use sha2::Sha256;
  let mut mac =
    Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
  mac.update(timestamp.to_string().as_bytes());
  mac.update(b".");
  mac.update(body.as_bytes());
  let out = mac.finalize().into_bytes();
  out.iter().map(|b| format!("{:02x}", b)).collect()
}

/// The event payload's top-level fields as `(key, value)` string pairs, for the
/// chat-service cards. A non-object payload becomes a single `data` entry.
/// Empty values become a dash so a card field is never blank (Discord rejects
/// an empty field value outright).
fn data_entries(data: &serde_json::Value) -> Vec<(String, String)> {
  let stringify = |v: &serde_json::Value| -> String {
    let s = match v {
      serde_json::Value::String(s) => s.clone(),
      other => other.to_string(),
    };
    if s.is_empty() { "-".to_string() } else { s }
  };
  match data.as_object() {
    Some(map) => map.iter().map(|(k, v)| (k.clone(), stringify(v))).collect(),
    None => vec![("data".to_string(), stringify(data))],
  }
}

/// Turns an event slug into a human title: `client_connected` → `Client
/// connected`.
fn pretty_event(event: &str) -> String {
  let spaced = event.replace('_', " ");
  let mut chars = spaced.chars();
  match chars.next() {
    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    None => spaced,
  }
}

/// Card colour (hex RGB, no `#`) encoding an event's nature, shared by every
/// chat format: green for a good/recovered state, red for a failure, amber for
/// something needing attention, and a neutral blue for everything else. New
/// events fall through to neutral.
pub fn event_hex(event: &str) -> &'static str {
  match event {
    "client_connected" | "alert_resolved" | "maintenance_off" | "tunnel_created"
    | "share_created" | "token_created" | "db_backup" | "import_applied" => "2ecc71",
    "client_disconnected"
    | "alert_triggered"
    | "canary_tripped"
    | "token_revoked"
    | "token_pin_mismatch" => "e74c3c",
    "client_draining" | "maintenance_on" | "token_expiring" | "token_new_ip" | "org_usage" => {
      "f1c40f"
    }
    _ => "5865f2",
  }
}

/// Builds the delivery body for one webhook: the raw event JSON for
/// `generic`, or a ready-made message for the chat service's
/// incoming-webhook endpoint.
pub fn render_payload(
  format: WebhookFormat,
  event: &str,
  timestamp: &str,
  data: &serde_json::Value,
) -> String {
  match format {
    WebhookFormat::Generic => serde_json::json!({
      "event": event,
      "timestamp": timestamp,
      "data": data,
    })
    .to_string(),
    WebhookFormat::Slack => {
      let fields: Vec<serde_json::Value> = data_entries(data)
        .into_iter()
        .map(|(k, v)| serde_json::json!({ "title": k, "value": v, "short": true }))
        .collect();
      serde_json::json!({
        "attachments": [{
          "color": format!("#{}", event_hex(event)),
          "title": pretty_event(event),
          "fields": fields,
          "footer": "aperio",
        }],
      })
      .to_string()
    }
    WebhookFormat::Discord => {
      let fields: Vec<serde_json::Value> = data_entries(data)
        .into_iter()
        .map(|(k, v)| serde_json::json!({ "name": k, "value": v, "inline": true }))
        .collect();
      let color = u32::from_str_radix(event_hex(event), 16).unwrap_or(0x5865f2);
      serde_json::json!({
        "username": "aperio",
        "embeds": [{
          "title": pretty_event(event),
          "color": color,
          "fields": fields,
          "timestamp": timestamp,
        }],
      })
      .to_string()
    }
    WebhookFormat::Teams => {
      let facts: Vec<serde_json::Value> = data_entries(data)
        .into_iter()
        .map(|(k, v)| serde_json::json!({ "name": k, "value": v }))
        .collect();
      serde_json::json!({
        "@type": "MessageCard",
        "@context": "https://schema.org/extensions",
        "themeColor": event_hex(event),
        "summary": format!("aperio: {event}"),
        "title": pretty_event(event),
        "sections": [{ "facts": facts, "text": timestamp }],
      })
      .to_string()
    }
  }
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
