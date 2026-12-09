//! Third-party Aperio dynamic module template (`hello-header`).
//!
//! Demonstrates:
//! - Reading module-specific settings (`on_settings`)
//! - Inspecting or annotating visitor HTTP requests (`on_request_pre`)
//! - Serving a scoped Admin API endpoint under `/aperio/api/modules/hello-header/*`
//! - Serving a sandboxed iframe UI asset from `/aperio/api/modules/hello-header/ui/index.html`

use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

use aperio_sdk::prelude::*;
use serde::{Deserialize, Serialize};

const INDEX_HTML: &str = include_str!("../ui/index.html");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct HelloSettings {
  header_name: String,
  header_value: String,
}

impl Default for HelloSettings {
  fn default() -> Self {
    Self {
      header_name: "x-aperio-hello".to_string(),
      header_value: "world".to_string(),
    }
  }
}

pub struct HelloModule {
  host: Host,
  settings: RwLock<HelloSettings>,
  seen_requests: AtomicU64,
}

impl AperioPlugin for HelloModule {
  const ID: &'static str = "hello-header";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_REQUEST_PRE | CAP_HTTP_API | CAP_UI;

  fn new(host: Host) -> Self {
    host.info("hello-header", "initialized third-party template module");
    Self {
      host,
      settings: RwLock::new(HelloSettings::default()),
      seen_requests: AtomicU64::new(0),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Example third-party module adding a configurable request header".to_string(),
      requires: Vec::new(),
      settings_schema: Some(serde_json::json!({
        "type": "object",
        "properties": {
          "header_name": { "type": "string", "default": "x-aperio-hello" },
          "header_value": { "type": "string", "default": "world" }
        }
      })),
      ui: Some(UiSpec {
        placement: UiPlacement::NavPage,
        label: "Hello Module".to_string(),
        icon: "blocks".to_string(),
        min_role: "viewer".to_string(),
        kind: UiKind::Iframe,
        entry: Some("index.html".to_string()),
        view: None,
      }),
      ui_slots: Vec::new(),
      routes: vec![RouteSpec {
        method: "GET".to_string(),
        path: "/stats".to_string(),
        min_role: "viewer".to_string(),
        description: "Return active header configuration and request counter".to_string(),
      }],
      i18n: std::collections::BTreeMap::from([
        (
          "en".to_string(),
          std::collections::BTreeMap::from([
            ("Hello Module".to_string(), "Hello Module".to_string()),
            ("Refresh Stats".to_string(), "Refresh Stats".to_string()),
          ]),
        ),
        (
          "tr".to_string(),
          std::collections::BTreeMap::from([
            ("Hello Module".to_string(), "Merhaba Modülü".to_string()),
            (
              "Example third-party module adding a configurable request header".to_string(),
              "Yapılandırılabilir bir istek başlığı ekleyen örnek üçüncü parti modül".to_string(),
            ),
            (
              "Refresh Stats".to_string(),
              "İstatistikleri Yenile".to_string(),
            ),
          ]),
        ),
      ]),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let value = settings.config;
    if value.is_null() {
      return Ok(());
    }
    let parsed: HelloSettings =
      serde_json::from_value(value).map_err(|e| format!("invalid settings: {e}"))?;
    if let Ok(mut guard) = self.settings.write() {
      *guard = parsed;
    }
    Ok(())
  }

  fn on_request_pre(&self, _req: &RequestView) -> RequestDecision {
    self.seen_requests.fetch_add(1, Ordering::Relaxed);
    let Ok(cfg) = self.settings.read() else {
      return RequestDecision::Allow;
    };
    if cfg.header_name.trim().is_empty() {
      return RequestDecision::Allow;
    }
    RequestDecision::ModifyHeaders {
      add: vec![(cfg.header_name.clone(), cfg.header_value.clone())],
      remove: Vec::new(),
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    if req.method == "GET" && req.path.trim_matches('/') == "stats" {
      let cfg = self.settings.read().map(|g| g.clone()).unwrap_or_default();
      return ApiResponse::ok_json(&serde_json::json!({
        "module": Self::ID,
        "header_name": cfg.header_name,
        "header_value": cfg.header_value,
        "seen_requests": self.seen_requests.load(Ordering::Relaxed),
      }));
    }
    self.host.debug("hello-header", "unhandled api path");
    ApiResponse::not_found("unknown endpoint")
  }

  fn serve_ui_asset(&self, path: &str) -> Option<UiAsset> {
    if path.trim_matches('/') == "index.html" {
      Some(UiAsset {
        content_type: "text/html; charset=utf-8".to_string(),
        body_utf8: INDEX_HTML.to_string(),
      })
    } else {
      None
    }
  }
}

aperio_export_module!(HelloModule);
