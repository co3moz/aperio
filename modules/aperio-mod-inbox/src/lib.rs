//! Official Aperio dynamic module: `inbox` (inbound webhook capture, storage,
//! inspection, and one-click re-fire through live tunnels).

use std::sync::RwLock;

use aperio_sdk::prelude::*;
use serde::{Deserialize, Serialize};

const KV_NS: &str = "inbox";
const DEFAULT_MAX_ENTRIES: usize = 500;
const DEFAULT_MAX_BODY_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct InboxSettings {
  max_entries: usize,
  max_body_bytes: usize,
}

impl Default for InboxSettings {
  fn default() -> Self {
    Self {
      max_entries: DEFAULT_MAX_ENTRIES,
      max_body_bytes: DEFAULT_MAX_BODY_BYTES,
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxRecord {
  pub id: String,
  pub timestamp: String,
  pub org_id: String,
  pub method: String,
  pub hostname: String,
  pub path: String,
  pub status: u16,
  pub duration_ms: u64,
  pub caller_ip: String,
  pub headers: Vec<(String, String)>,
  pub body_b64: Option<String>,
  pub body_truncated: bool,
}

pub struct InboxModule {
  host: Host,
  settings: RwLock<InboxSettings>,
}

impl InboxModule {
  fn org_prefix(org: Option<&str>) -> String {
    let clean = org
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or("master");
    format!("org:{clean}:")
  }

  fn record_key(org: Option<&str>, id: &str) -> String {
    format!("{}{id}", Self::org_prefix(org))
  }

  fn list_records(&self, org: Option<&str>, limit: u32) -> Vec<InboxRecord> {
    let prefix = Self::org_prefix(org);
    let mut records: Vec<InboxRecord> = self
      .host
      .kv_list(KV_NS, &prefix, limit)
      .into_iter()
      .filter_map(|e| serde_json::from_str::<InboxRecord>(&e.value).ok())
      .collect();
    records.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then_with(|| b.id.cmp(&a.id)));
    records
  }
}

impl AperioPlugin for InboxModule {
  const ID: &'static str = "inbox";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_REQUEST_POST | CAP_HTTP_API | CAP_UI;

  fn new(host: Host) -> Self {
    Self {
      host,
      settings: RwLock::new(InboxSettings::default()),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Persistent inbound webhook inbox with inspection and re-fire".to_string(),
      requires: Vec::new(),
      settings_schema: Some(serde_json::json!({
        "type": "object",
        "properties": {
          "max_entries": {
            "type": "integer",
            "minimum": 10,
            "maximum": 10000,
            "default": DEFAULT_MAX_ENTRIES,
            "description": "Maximum captured inbound webhooks kept per organization"
          },
          "max_body_bytes": {
            "type": "integer",
            "minimum": 1024,
            "maximum": 10485760,
            "default": DEFAULT_MAX_BODY_BYTES,
            "description": "Maximum request body size stored per webhook"
          }
        }
      })),
      ui: Some(UiSpec {
        placement: UiPlacement::SettingsPane,
        label: "Webhook Inbox".to_string(),
        icon: "inbox".to_string(),
        min_role: "viewer".to_string(),
        kind: UiKind::Declarative,
        entry: None,
        view: Some(DeclarativeView {
          list_endpoint: "/".to_string(),
          detail_endpoint: Some("/{id}".to_string()),
          clear_endpoint: Some("/".to_string()),
          columns: vec![
            "timestamp".to_string(),
            "method".to_string(),
            "hostname".to_string(),
            "path".to_string(),
            "status".to_string(),
          ],
          row_actions: vec![
            RowAction {
              label: "Refire".to_string(),
              method: "POST".to_string(),
              endpoint: "/{id}/refire".to_string(),
              min_role: "operator".to_string(),
              confirm: false,
            },
            RowAction {
              label: "Delete".to_string(),
              method: "DELETE".to_string(),
              endpoint: "/{id}".to_string(),
              min_role: "operator".to_string(),
              confirm: true,
            },
          ],
        }),
      }),
      ui_slots: Vec::new(),
      routes: vec![
        RouteSpec {
          method: "GET".to_string(),
          path: "/".to_string(),
          min_role: "viewer".to_string(),
          description: "List captured inbound webhooks for the active organization".to_string(),
        },
        RouteSpec {
          method: "GET".to_string(),
          path: "/{id}".to_string(),
          min_role: "viewer".to_string(),
          description: "Fetch one captured inbound webhook including headers and body".to_string(),
        },
        RouteSpec {
          method: "POST".to_string(),
          path: "/{id}/refire".to_string(),
          min_role: "operator".to_string(),
          description: "Re-deliver a captured webhook through a connected client tunnel"
            .to_string(),
        },
        RouteSpec {
          method: "DELETE".to_string(),
          path: "/{id}".to_string(),
          min_role: "operator".to_string(),
          description: "Delete one captured webhook".to_string(),
        },
        RouteSpec {
          method: "DELETE".to_string(),
          path: "/".to_string(),
          min_role: "operator".to_string(),
          description: "Clear all captured webhooks for the active organization".to_string(),
        },
      ],
      i18n: std::collections::BTreeMap::from([(
        "tr".to_string(),
        std::collections::BTreeMap::from([
          (
            "Webhook Inbox".to_string(),
            "Webhook Gelen Kutusu".to_string(),
          ),
          ("Refire".to_string(), "Yeniden Gönder".to_string()),
          ("Delete".to_string(), "Sil".to_string()),
        ]),
      )]),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let value = settings.config;
    if value.is_null() {
      return Ok(());
    }
    let parsed: InboxSettings =
      serde_json::from_value(value).map_err(|e| format!("invalid inbox settings: {e}"))?;
    if let Ok(mut guard) = self.settings.write() {
      *guard = parsed;
    }
    Ok(())
  }

  fn on_request_post(&self, tx: &TxView) {
    if !tx.webhook_inbox {
      return;
    }
    if !matches!(tx.method.as_str(), "POST" | "PUT" | "PATCH") {
      return;
    }
    let cfg = self.settings.read().map(|g| g.clone()).unwrap_or_default();
    let max_b64_len = (cfg.max_body_bytes / 3 + 1) * 4;
    let (body_b64, truncated) = match tx.request_body_b64.as_ref() {
      Some(b64) if b64.len() > max_b64_len => (None, true),
      Some(b64) => (Some(b64.clone()), tx.body_truncated),
      None => (None, tx.body_truncated),
    };
    let org_id = tx
      .org_id
      .as_deref()
      .filter(|s| !s.is_empty())
      .unwrap_or("master")
      .to_string();
    let record = InboxRecord {
      id: tx.id.clone(),
      timestamp: tx.timestamp.clone(),
      org_id: org_id.clone(),
      method: tx.method.clone(),
      hostname: tx.host.clone().unwrap_or_default(),
      path: tx.uri.clone(),
      status: tx.status,
      duration_ms: tx.duration_ms,
      caller_ip: tx.caller_ip.clone(),
      headers: tx.request_headers.clone(),
      body_b64,
      body_truncated: truncated,
    };
    let Ok(json) = serde_json::to_string(&record) else {
      return;
    };
    let key = Self::record_key(Some(&org_id), &record.id);
    if !self.host.kv_put(KV_NS, &key, &json) {
      self
        .host
        .warn("inbox", "failed to persist inbound webhook record");
      return;
    }
    // Enforce max_entries cap by pruning oldest keys.
    let existing = self.list_records(Some(&org_id), (cfg.max_entries + 64) as u32);
    if existing.len() > cfg.max_entries {
      for old in existing.iter().skip(cfg.max_entries) {
        let old_key = Self::record_key(Some(&org_id), &old.id);
        let _ = self.host.kv_delete(KV_NS, &old_key);
      }
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    let trimmed = req.path.trim_matches('/');
    let org = req.org_id.as_deref();
    match (req.method.as_str(), trimmed) {
      ("GET", "") => {
        let limit = req
          .query
          .get("limit")
          .and_then(|s| s.parse::<u32>().ok())
          .unwrap_or(200)
          .min(1000);
        let items = self.list_records(org, limit);
        ApiResponse::ok_json(&items)
      }
      ("DELETE", "") => {
        if req.role == "viewer" {
          return ApiResponse::forbidden("operator or admin role required");
        }
        let items = self.list_records(org, 2000);
        for item in &items {
          let _ = self.host.kv_delete(KV_NS, &Self::record_key(org, &item.id));
        }
        self.host.audit_log(
          org,
          "inbox.clear",
          &req.actor,
          &req.caller_ip,
          &format!("cleared {} inbox entries", items.len()),
        );
        ApiResponse::ok_json(&serde_json::json!({ "deleted": items.len() }))
      }
      ("GET", id) if !id.contains('/') => {
        let key = Self::record_key(org, id);
        match self
          .host
          .kv_get(KV_NS, &key)
          .and_then(|raw| serde_json::from_str::<InboxRecord>(&raw).ok())
        {
          Some(rec) => ApiResponse::ok_json(&rec),
          None => ApiResponse::not_found("inbox entry not found"),
        }
      }
      ("DELETE", id) if !id.contains('/') => {
        if req.role == "viewer" {
          return ApiResponse::forbidden("operator or admin role required");
        }
        let key = Self::record_key(org, id);
        let _ = self.host.kv_delete(KV_NS, &key);
        ApiResponse::ok_json(&serde_json::json!({ "deleted": id }))
      }
      ("POST", rest) if rest.ends_with("/refire") => {
        if req.role == "viewer" {
          return ApiResponse::forbidden("operator or admin role required");
        }
        let id = rest.trim_end_matches("/refire");
        let key = Self::record_key(org, id);
        let Some(rec) = self
          .host
          .kv_get(KV_NS, &key)
          .and_then(|raw| serde_json::from_str::<InboxRecord>(&raw).ok())
        else {
          return ApiResponse::not_found("inbox entry not found");
        };
        let dispatch = DispatchRequest {
          method: rec.method.clone(),
          uri: rec.path.clone(),
          host: (!rec.hostname.is_empty()).then_some(rec.hostname.clone()),
          headers: rec.headers.clone(),
          body_b64: rec.body_b64.clone(),
        };
        match self.host.dispatch_request(org, &dispatch) {
          Ok(resp) => {
            self.host.audit_log(
              org,
              "inbox.refire",
              &req.actor,
              &req.caller_ip,
              &format!("refired {} -> HTTP {}", id, resp.status),
            );
            ApiResponse::ok_json(&serde_json::json!({
              "id": id,
              "status": resp.status,
              "headers": resp.headers,
            }))
          }
          Err(e) => ApiResponse::text(502, format!("refire failed: {e}")),
        }
      }
      _ => ApiResponse::not_found("unknown inbox endpoint"),
    }
  }
}

aperio_export_module!(InboxModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
