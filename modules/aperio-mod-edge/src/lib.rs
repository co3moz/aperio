//! Official Aperio dynamic module: `edge` (edge proxy integration).
//!
//! Publishes the hostnames this server serves to a dynamic reverse proxy in
//! front of it. Aperio's hostnames are born at runtime, when a client claims a
//! bind, so an edge configured from static files cannot know them. Two
//! endpoints close that gap, both requiring `edge.token` (unset = they answer
//! 404), presented as `Authorization: Bearer <token>` or `?token=`:
//!
//! * `GET /aperio/api/edge/ask?domain=<host>` answers 200 when the hostname
//!   is served and 404 when it is not: Caddy's on-demand TLS `ask` contract,
//!   and a probe any script can use.
//! * `GET /aperio/api/edge/traefik` returns a Traefik dynamic-configuration
//!   document, one router per served hostname, all pointing at
//!   `edge.service_url`.
//!
//! The server keeps those two paths (edges are configured with them) and
//! hands them to this module outside the dashboard session; the hostname
//! inventory comes from the host (`served_hostnames`).

use std::sync::RwLock;

use aperio_config::server_settings::Edge;
use aperio_config::site_rules::normalize_hostname_bind;
use aperio_sdk::prelude::*;

pub struct EdgeModule {
  host: Host,
  settings: RwLock<Edge>,
}

/// Compares two secrets in time independent of where they first differ.
fn constant_time_eq(a: &str, b: &str) -> bool {
  let (a, b) = (a.as_bytes(), b.as_bytes());
  if a.len() != b.len() {
    return false;
  }
  a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The value of an `Authorization: Bearer <token>` header, if it is one.
fn bearer(headers: &[(String, String)]) -> Option<&str> {
  let value = headers
    .iter()
    .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
    .map(|(_, v)| v.trim())?;
  let (scheme, rest) = value.split_once(' ')?;
  scheme.eq_ignore_ascii_case("bearer").then(|| rest.trim())
}

/// `Err` with the answer when the caller may not use the endpoints: 404
/// while `edge.token` is unset, 401 for a missing or wrong token.
pub fn authorize(edge: &Edge, req: &ApiRequest) -> Result<(), ApiResponse> {
  let Some(token) = edge.token.as_deref().filter(|t| !t.trim().is_empty()) else {
    return Err(ApiResponse::not_found("edge integration is not enabled"));
  };
  let bearer_ok = bearer(&req.headers).is_some_and(|t| constant_time_eq(t, token));
  let query_ok = req
    .query
    .get("token")
    .is_some_and(|t| constant_time_eq(t, token));
  if bearer_ok || query_ok {
    Ok(())
  } else {
    Err(ApiResponse::text(401, "Unauthorized"))
  }
}

/// The Traefik HTTP-provider document for `hostnames`.
pub fn traefik_document(
  hostnames: &[String],
  service_url: &str,
  entrypoints: &[String],
  cert_resolver: Option<&str>,
) -> serde_json::Value {
  let mut routers = serde_json::Map::new();
  for host in hostnames {
    let mut router = serde_json::Map::new();
    router.insert(
      "rule".into(),
      serde_json::Value::String(format!("Host(`{host}`)")),
    );
    router.insert("service".into(), serde_json::Value::String("aperio".into()));
    if !entrypoints.is_empty() {
      router.insert("entryPoints".into(), serde_json::json!(entrypoints));
    }
    if let Some(resolver) = cert_resolver {
      router.insert(
        "tls".into(),
        serde_json::json!({ "certResolver": resolver }),
      );
    }
    routers.insert(format!("aperio-{host}"), serde_json::Value::Object(router));
  }
  serde_json::json!({
    "http": {
      "routers": routers,
      "services": {
        "aperio": {
          "loadBalancer": {
            "passHostHeader": true,
            "servers": [{ "url": service_url }],
          }
        }
      }
    }
  })
}

/// The answer to one edge request, given the hostnames served right now.
pub fn answer(
  edge: &Edge,
  req: &ApiRequest,
  hostnames: impl FnOnce() -> Vec<String>,
) -> ApiResponse {
  if let Err(resp) = authorize(edge, req) {
    return resp;
  }
  match req.path.trim_matches('/') {
    "ask" => {
      let Some(raw) = req.query.get("domain") else {
        return ApiResponse::text(400, "missing domain parameter");
      };
      let Some(domain) = normalize_hostname_bind(raw) else {
        return ApiResponse::text(400, "malformed domain parameter");
      };
      if hostnames().contains(&domain) {
        ApiResponse::text(200, "ok")
      } else {
        ApiResponse::text(404, "not served")
      }
    }
    "traefik" => {
      let Some(service_url) = edge.service_url.as_deref().filter(|v| !v.trim().is_empty()) else {
        return ApiResponse::text(
          503,
          "edge.service_url must be set to the URL the edge proxy should forward to",
        );
      };
      let entrypoints: Vec<String> = edge
        .entrypoints
        .iter()
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
        .collect();
      let resolver = edge
        .cert_resolver
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty());
      ApiResponse::ok_json(&traefik_document(
        &hostnames(),
        service_url,
        &entrypoints,
        resolver,
      ))
    }
    _ => ApiResponse::not_found("unknown edge endpoint"),
  }
}

impl AperioPlugin for EdgeModule {
  const ID: &'static str = "edge";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_HTTP_API;

  fn new(host: Host) -> Self {
    Self {
      host,
      settings: RwLock::new(Edge::default()),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description:
        "Edge proxy integration: Caddy on-demand TLS ask and Traefik dynamic configuration"
          .to_string(),
      requires: Vec::new(),
      settings_schema: None,
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![
        RouteSpec {
          method: "GET".to_string(),
          path: "/ask".to_string(),
          min_role: "viewer".to_string(),
          description: "200 when ?domain= is served, 404 otherwise (edge.token)".to_string(),
        },
        RouteSpec {
          method: "GET".to_string(),
          path: "/traefik".to_string(),
          min_role: "viewer".to_string(),
          description: "Traefik dynamic configuration for the served hostnames (edge.token)"
            .to_string(),
        },
      ],
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let edge: Edge = settings.section("edge")?.unwrap_or_default();
    if edge.token.as_deref().is_some_and(|t| !t.trim().is_empty()) {
      self.host.info(
        "edge",
        &format!(
          "Edge integration enabled at /aperio/api/edge/ask and /aperio/api/edge/traefik{}",
          if edge.service_url.is_some() {
            ""
          } else {
            " (set edge.service_url for the Traefik document)"
          }
        ),
      );
    }
    if let Ok(mut guard) = self.settings.write() {
      *guard = edge;
    }
    Ok(())
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    let Ok(edge) = self.settings.read().map(|g| g.clone()) else {
      return ApiResponse::text(500, "edge state poisoned");
    };
    answer(&edge, &req, || {
      self.host.served_hostnames(edge.include_offline)
    })
  }
}

aperio_export_module!(EdgeModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
