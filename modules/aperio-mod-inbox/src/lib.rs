//! Official Aperio dynamic module: `inbox` (the webhook inbox).
//!
//! Every inbound `POST` to a service that declared `webhook_inbox: true` is
//! kept, newest first, for browsing and re-firing. Entries are scoped to the
//! organization of the client that served them. The API under
//! `/aperio/api/modules/inbox` answers in the shapes the dashboard's inbox
//! page reads:
//!
//! - `GET /` lists entries without payloads.
//! - `GET /{id}` returns one entry, redacted unless `inspector.redact` is
//!   off.
//! - `DELETE /` and `DELETE /{id}` remove entries.
//! - `POST /{id}/refire` sends the raw capture through a tunnel again.
//!
//! Kept at most [`MAX_ENTRIES`], and no longer than `retention.captures`.

use std::sync::RwLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use aperio_sdk::prelude::*;
use serde::{Deserialize, Serialize};

const KV_NS: &str = "inbox";
/// Entries kept across all organizations, oldest dropped first.
pub const MAX_ENTRIES: usize = 500;

/// One captured webhook, stored as the server's own inbox stored it, so a
/// dump made before the inbox became a module imports unchanged.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxEntry {
  pub id: String,
  /// RFC3339 arrival time.
  pub timestamp: String,
  pub method: String,
  /// Full request URI including the query string.
  pub uri: String,
  pub host: Option<String>,
  /// Raw request headers (redacted at view time, so a re-fire is exact).
  pub headers: Vec<(String, String)>,
  /// Base64 request body (possibly truncated).
  pub body: Option<String>,
  pub body_truncated: bool,
  /// Status the backend answered with at arrival.
  pub status: u16,
  pub service: Option<String>,
  #[serde(default)]
  pub org_id: Option<String>,
}

/// The storage key of an entry: arrival time first, zero-padded, so a
/// newest-first listing is the store's descending key order.
pub fn entry_key(arrived_ms: u64, id: &str) -> String {
  format!("e:{arrived_ms:015}:{id}")
}

fn arrived_ms(key: &str) -> Option<u64> {
  key.strip_prefix("e:")?.split(':').next()?.parse().ok()
}

fn now_ms() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

#[derive(Debug, Clone)]
struct Settings {
  redact: bool,
  /// `retention.captures`, in milliseconds.
  keep_ms: Option<u64>,
}

impl Default for Settings {
  fn default() -> Self {
    Settings {
      redact: true,
      keep_ms: None,
    }
  }
}

pub struct InboxModule {
  host: Host,
  settings: RwLock<Settings>,
}

impl InboxModule {
  /// Every stored entry with its key, newest first.
  fn all(&self) -> Vec<(String, InboxEntry)> {
    self
      .host
      .kv_list(KV_NS, "e:", (MAX_ENTRIES * 2) as u32)
      .into_iter()
      .filter_map(|row| {
        serde_json::from_str::<InboxEntry>(&row.value)
          .ok()
          .map(|e| (row.key, e))
      })
      .collect()
  }

  fn find(&self, id: &str, org: Option<&str>) -> Option<(String, InboxEntry)> {
    self
      .all()
      .into_iter()
      .find(|(_, e)| e.id == id && e.org_id.as_deref() == org)
  }

  /// Drops what is past the cap or past `retention.captures`.
  fn prune(&self) {
    let keep_ms = self.settings.read().map(|s| s.keep_ms).unwrap_or(None);
    let cutoff = keep_ms.map(|k| now_ms().saturating_sub(k));
    for (i, (key, _)) in self.all().into_iter().enumerate() {
      let too_old = cutoff.is_some_and(|c| arrived_ms(&key).is_some_and(|t| t < c));
      if i >= MAX_ENTRIES || too_old {
        let _ = self.host.kv_delete(KV_NS, &key);
      }
    }
  }

  fn redacted(&self, e: &InboxEntry) -> serde_json::Value {
    let redact = self.settings.read().map(|s| s.redact).unwrap_or(true);
    let (uri, headers, body) = if redact {
      (
        aperio_config::redact::redact_uri(&e.uri),
        aperio_config::redact::redact_headers(&e.headers),
        e.body
          .as_deref()
          .map(aperio_config::redact::redact_body_b64),
      )
    } else {
      (e.uri.clone(), e.headers.clone(), e.body.clone())
    };
    serde_json::json!({
      "id": e.id,
      "timestamp": e.timestamp,
      "method": e.method,
      "uri": uri,
      "host": e.host,
      "headers": headers,
      "body": body,
      "body_truncated": e.body_truncated,
      "status": e.status,
      "service": e.service,
    })
  }

  fn refire(&self, req: &ApiRequest, id: &str) -> ApiResponse {
    let org = req.org_id.as_deref();
    let Some((_, entry)) = self.find(id, org) else {
      return ApiResponse::not_found("Inbox entry not found");
    };
    if entry.body_truncated {
      return ApiResponse::text(
        400,
        "The body was truncated at capture time; a re-fire would be incomplete",
      );
    }
    let start = Instant::now();
    let dispatch = DispatchRequest {
      method: entry.method.clone(),
      uri: entry.uri.clone(),
      host: entry.host.clone(),
      headers: entry.headers.clone(),
      body_b64: entry.body.clone(),
    };
    match self.host.dispatch_request(org, &dispatch) {
      Ok(resp) => {
        self.host.audit_log(
          org,
          "webhook_refired",
          &req.actor,
          &req.caller_ip,
          &format!(
            "id={} {} {} -> {}",
            id, entry.method, entry.uri, resp.status
          ),
        );
        ApiResponse::ok_json(&serde_json::json!({
          "refired_id": id,
          "status": resp.status,
          "duration_ms": start.elapsed().as_millis() as u64,
        }))
      }
      Err(e) => ApiResponse::text(504, format!("Re-fire failed: {e}")),
    }
  }
}

impl AperioPlugin for InboxModule {
  const ID: &'static str = "inbox";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_REQUEST_POST | CAP_TICK | CAP_HTTP_API;

  fn new(host: Host) -> Self {
    Self {
      host,
      settings: RwLock::new(Settings::default()),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Webhook inbox: keep, inspect and re-fire inbound webhooks".to_string(),
      requires: Vec::new(),
      settings_schema: None,
      // The dashboard's inbox page reads this module's API.
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![
        RouteSpec {
          method: "GET".to_string(),
          path: "/".to_string(),
          min_role: "viewer".to_string(),
          description: "Entries of the caller's organization, newest first, without payloads"
            .to_string(),
        },
        RouteSpec {
          method: "GET".to_string(),
          path: "/{id}".to_string(),
          min_role: "viewer".to_string(),
          description: "One entry with redacted headers and payload".to_string(),
        },
        RouteSpec {
          method: "DELETE".to_string(),
          path: "/".to_string(),
          min_role: "operator".to_string(),
          description: "Delete every entry of the caller's organization".to_string(),
        },
        RouteSpec {
          method: "DELETE".to_string(),
          path: "/{id}".to_string(),
          min_role: "operator".to_string(),
          description: "Delete one entry".to_string(),
        },
        RouteSpec {
          method: "POST".to_string(),
          path: "/{id}/refire".to_string(),
          min_role: "operator".to_string(),
          description: "Send the captured request through a tunnel again".to_string(),
        },
      ],
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let redact = settings
      .section::<bool>("inspector.redact")?
      .unwrap_or(true);
    let keep_ms = settings
      .section::<aperio_config::units::Span>("retention.captures")?
      .map(|s| s.0.as_millis() as u64);
    if let Ok(mut s) = self.settings.write() {
      *s = Settings { redact, keep_ms };
    }
    Ok(())
  }

  fn on_request_post(&self, tx: &TxView) {
    if !tx.webhook_inbox || !tx.method.eq_ignore_ascii_case("POST") {
      return;
    }
    let entry = InboxEntry {
      id: tx.id.clone(),
      timestamp: tx.timestamp.clone(),
      method: tx.method.clone(),
      uri: tx.uri.clone(),
      host: tx.host.clone(),
      headers: tx.request_headers.clone(),
      body: tx.request_body_b64.clone(),
      body_truncated: tx.body_truncated,
      status: tx.status,
      service: tx.service.clone(),
      org_id: tx.org_id.clone(),
    };
    let Ok(json) = serde_json::to_string(&entry) else {
      return;
    };
    if self
      .host
      .kv_put(KV_NS, &entry_key(now_ms(), &entry.id), &json)
    {
      self.prune();
      self.host.notify_changed(entry.org_id.as_deref(), "inbox");
    }
  }

  fn on_tick(&self, _now_unix_ms: u64) {
    self.prune();
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    let org = req.org_id.as_deref();
    let path = req.path.trim_matches('/').to_string();
    match (req.method.as_str(), path.as_str()) {
      ("GET", "") => {
        let rows: Vec<serde_json::Value> = self
          .all()
          .into_iter()
          .filter(|(_, e)| e.org_id.as_deref() == org)
          .map(|(_, e)| {
            serde_json::json!({
              "id": e.id,
              "timestamp": e.timestamp,
              "method": e.method,
              "uri": e.uri,
              "host": e.host,
              "status": e.status,
              "service": e.service,
              "body_bytes": e.body.as_deref().map(|b| b.len() * 3 / 4).unwrap_or(0),
              "body_truncated": e.body_truncated,
            })
          })
          .collect();
        ApiResponse::ok_json(&rows)
      }
      ("DELETE", "") => {
        let mine: Vec<String> = self
          .all()
          .into_iter()
          .filter(|(_, e)| e.org_id.as_deref() == org)
          .map(|(k, _)| k)
          .collect();
        let deleted = mine
          .iter()
          .filter(|k| self.host.kv_delete(KV_NS, k))
          .count();
        self.host.audit_log(
          org,
          "inbox_cleared",
          &req.actor,
          &req.caller_ip,
          &format!("deleted={deleted}"),
        );
        self.host.notify_changed(org, "inbox");
        ApiResponse::ok_json(&serde_json::json!({ "deleted": deleted }))
      }
      ("POST", rest) if rest.ends_with("/refire") => {
        let id = rest.trim_end_matches("/refire");
        self.refire(&req, id)
      }
      ("GET", id) if !id.contains('/') => match self.find(id, org) {
        Some((_, e)) => ApiResponse::ok_json(&self.redacted(&e)),
        None => ApiResponse::not_found("Inbox entry not found"),
      },
      ("DELETE", id) if !id.contains('/') => match self.find(id, org) {
        Some((key, _)) => {
          if !self.host.kv_delete(KV_NS, &key) {
            return ApiResponse::text(500, "the entry could not be deleted");
          }
          self.host.notify_changed(org, "inbox");
          ApiResponse::ok_json(&serde_json::json!({ "deleted": id }))
        }
        None => ApiResponse::not_found("Inbox entry not found"),
      },
      _ => ApiResponse::not_found("unknown inbox endpoint"),
    }
  }
}

aperio_export_module!(InboxModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
