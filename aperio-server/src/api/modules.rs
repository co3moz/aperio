//! Admin API endpoints for module discovery, lifecycle management, dynamic
//! module HTTP API routing, and embedded module UI assets.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use aperio_sdk::types::ApiRequest;
use axum::{
  Json,
  body::Body,
  extract::{ConnectInfo, Path, Query, State},
  http::{HeaderMap, Method, StatusCode},
  response::{IntoResponse, Response},
};
use serde::Deserialize;

use crate::modules::{CapabilitiesPayload, ModuleMode, ModulesInventory};
use crate::routing::extract_client_ip;
use crate::state::AppState;

/// Payload for `POST /aperio/api/modules/{id}/mode`.
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct ModuleModeRequest {
  pub(crate) mode: ModuleMode,
}

/// Returns active, on-demand, and disabled server capabilities plus dynamic
/// module UI manifests and slot definitions.
#[utoipa::path(get, path = "/aperio/api/capabilities", tag = "dashboard",
  description = "Active server modules, ABI version, dynamic UI manifests, and dashboard slot contributions.",
  responses((status = 200, description = "Capabilities payload", body = CapabilitiesPayload)))]
pub(crate) async fn capabilities_handler(
  State(state): State<Arc<AppState>>,
) -> Json<CapabilitiesPayload> {
  Json(state.modules.capabilities())
}

/// Lists all official and dynamic modules and pending client module requests.
#[utoipa::path(get, path = "/aperio/api/modules", tag = "dashboard",
  description = "Full module inventory, lifecycle states, and pending client requests (server admin).",
  responses((status = 200, description = "Module inventory", body = ModulesInventory)))]
pub(crate) async fn modules_list_handler(
  State(state): State<Arc<AppState>>,
  headers: HeaderMap,
) -> Response {
  if let Err(resp) = crate::auth::require_server_admin(&state, &headers).await {
    return resp;
  }
  Json(state.modules.inventory()).into_response()
}

/// Switches a module between `enabled`, `on-demand`, and `disabled`, persisting
/// the change in `ServerSettings.modules`.
#[utoipa::path(post, path = "/aperio/api/modules/{id}/mode", tag = "dashboard",
  description = "Sets a module's lifecycle mode (`enabled`, `on-demand`, or `disabled`) and persists it in server settings.",
  params(("id" = String, Path, description = "Module id")),
  request_body = ModuleModeRequest,
  responses((status = 200, description = "Updated inventory", body = ModulesInventory), (status = 400, description = "Invalid module"), (status = 403, description = "Server admin required")))]
pub(crate) async fn module_set_mode_handler(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  Path(id): Path<String>,
  headers: HeaderMap,
  Json(payload): Json<ModuleModeRequest>,
) -> Response {
  if let Err(resp) = crate::auth::require_server_admin(&state, &headers).await {
    return resp;
  }
  let target = id.trim().to_string();
  if target.is_empty() {
    return (StatusCode::BAD_REQUEST, "module id cannot be empty").into_response();
  }
  let ids = match aperio_config::resolve_with_dependencies(std::slice::from_ref(&target)) {
    Ok(v) if !v.is_empty() => v,
    Ok(_) => return (StatusCode::BAD_REQUEST, "empty module selection").into_response(),
    Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
  };

  let mut next = (*crate::live::current()).clone();
  for mid in &ids {
    next.modules.enabled.retain(|x| x != mid);
    next.modules.on_demand.retain(|x| x != mid);
    next.modules.disabled.retain(|x| x != mid);
    match payload.mode {
      ModuleMode::Enabled => next.modules.enabled.push(mid.clone()),
      ModuleMode::OnDemand => next.modules.on_demand.push(mid.clone()),
      ModuleMode::Disabled => next.modules.disabled.push(mid.clone()),
    }
  }

  let applied = match crate::api::settings::apply_settings(&state, next).await {
    Ok(a) => a,
    Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
  };
  let _ = applied;

  let actor = state.session_actor(&headers).await;
  let ip = extract_client_ip(
    &headers,
    addr.ip(),
    state.config().trust_proxy,
    state.config().real_ip_header.as_deref(),
    &state.config().trusted_proxies,
  )
  .to_string();
  state
    .audit(
      "module_mode_changed",
      &actor,
      &ip,
      &format!("module={} mode={:?}", target, payload.mode),
    )
    .await;
  state
    .emit_event(
      "capabilities_changed",
      serde_json::json!({ "module": target, "mode": payload.mode }),
    )
    .await;

  Json(state.modules.inventory()).into_response()
}

/// Dispatches `/aperio/api/modules/{id}` (root path) to a loaded dynamic module.
pub(crate) async fn module_api_root_handler(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  Path(id): Path<String>,
  Query(query): Query<BTreeMap<String, String>>,
  method: Method,
  headers: HeaderMap,
  body: String,
) -> Response {
  dispatch_module_api(
    state,
    addr,
    id,
    "/".to_string(),
    query,
    method,
    headers,
    body,
  )
  .await
}

/// Dispatches `/aperio/api/modules/{id}/{*rest}` to a loaded dynamic module.
pub(crate) async fn module_api_subpath_handler(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  Path((id, rest)): Path<(String, String)>,
  Query(query): Query<BTreeMap<String, String>>,
  method: Method,
  headers: HeaderMap,
  body: String,
) -> Response {
  let sub = if rest.starts_with('/') {
    rest
  } else {
    format!("/{rest}")
  };
  dispatch_module_api(state, addr, id, sub, query, method, headers, body).await
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_module_api(
  state: Arc<AppState>,
  addr: SocketAddr,
  id: String,
  path: String,
  query: BTreeMap<String, String>,
  method: Method,
  headers: HeaderMap,
  body: String,
) -> Response {
  let org_id = crate::auth::effective_org(&state, &headers).await;
  let role = match crate::auth::resolve_caller(&state, &headers).await {
    Some(caller) => match caller.role_in(org_id.as_deref()) {
      Some(crate::store::users::Role::Admin) => "admin",
      Some(crate::store::users::Role::Operator) => "operator",
      _ => "viewer",
    },
    None => "viewer",
  }
  .to_string();
  let actor = state.session_actor(&headers).await;
  let caller_ip = extract_client_ip(
    &headers,
    addr.ip(),
    state.config().trust_proxy,
    state.config().real_ip_header.as_deref(),
    &state.config().trusted_proxies,
  )
  .to_string();

  let req = ApiRequest {
    method: method.to_string(),
    path,
    query,
    org_id,
    role,
    actor,
    caller_ip,
    body: (!body.is_empty()).then_some(body),
    headers: Vec::new(),
  };

  let modules = state.modules.clone();
  let mod_id = id.clone();
  // Long enough for a module that dispatches over a tunnel itself (inbox
  // re-fire) to get its answer, bounded so a module that never replies
  // cannot hold a blocking thread.
  let timeout = state.config().gateway_response_timeout + std::time::Duration::from_secs(5);
  let resp = tokio::task::spawn_blocking(move || modules.handle_api(&mod_id, req, timeout))
    .await
    .ok()
    .flatten();

  match resp {
    Some(r) => {
      let status = StatusCode::from_u16(r.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
      Response::builder()
        .status(status)
        .header("content-type", r.content_type)
        .body(Body::from(r.body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    }
    None => (
      StatusCode::NOT_FOUND,
      format!("module `{id}` is not active or does not expose an HTTP API"),
    )
      .into_response(),
  }
}

/// A `GET` the host serves outside the dashboard session on a module's
/// behalf (the edge paths): the module gets the request headers and
/// authenticates the caller itself. Without the module, 404.
pub(crate) async fn public_module_api(
  state: &Arc<AppState>,
  id: &str,
  path: &str,
  query: BTreeMap<String, String>,
  headers: &HeaderMap,
  addr: SocketAddr,
) -> Response {
  let caller_ip = extract_client_ip(
    headers,
    addr.ip(),
    state.config().trust_proxy,
    state.config().real_ip_header.as_deref(),
    &state.config().trusted_proxies,
  )
  .to_string();
  let req = ApiRequest {
    method: "GET".to_string(),
    path: path.to_string(),
    query,
    org_id: None,
    role: "public".to_string(),
    actor: String::new(),
    caller_ip,
    body: None,
    headers: headers
      .iter()
      .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
      .collect(),
  };
  let modules = state.modules.clone();
  let id_owned = id.to_string();
  let timeout = state.config().gateway_response_timeout;
  let resp = tokio::task::spawn_blocking(move || modules.handle_api(&id_owned, req, timeout))
    .await
    .ok()
    .flatten();
  match resp {
    Some(r) => {
      let status = StatusCode::from_u16(r.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
      Response::builder()
        .status(status)
        .header("content-type", r.content_type)
        .body(Body::from(r.body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    }
    None => (
      StatusCode::NOT_FOUND,
      format!("`{id}` is not enabled (its module is not running)"),
    )
      .into_response(),
  }
}

/// The JSON a module answers `GET path` with for the caller in `headers`,
/// for a stream topic whose document is a module's. `None` while the module
/// is not active or does not answer 200.
pub(crate) async fn module_document(
  state: &Arc<AppState>,
  id: &str,
  path: &str,
  headers: &HeaderMap,
) -> Option<serde_json::Value> {
  let org_id = crate::auth::effective_org(state, headers).await;
  let req = ApiRequest {
    method: "GET".to_string(),
    path: path.to_string(),
    query: BTreeMap::new(),
    org_id,
    role: "viewer".to_string(),
    actor: state.session_actor(headers).await,
    caller_ip: String::new(),
    body: None,
    headers: Vec::new(),
  };
  let modules = state.modules.clone();
  let id = id.to_string();
  let timeout = state.config().gateway_response_timeout;
  let resp = tokio::task::spawn_blocking(move || modules.handle_api(&id, req, timeout))
    .await
    .ok()
    .flatten()?;
  (resp.status == 200)
    .then(|| serde_json::from_str(&resp.body).ok())
    .flatten()
}

/// Serves embedded static UI assets from a loaded dynamic module at
/// `GET /aperio/api/modules/{id}/ui/{*path}`.
pub(crate) async fn module_ui_asset_handler(
  State(state): State<Arc<AppState>>,
  Path((id, path)): Path<(String, String)>,
) -> Response {
  let clean = path.trim_start_matches('/').to_string();
  if clean.contains("..") {
    return (StatusCode::BAD_REQUEST, "invalid asset path").into_response();
  }
  match state.modules.serve_ui_asset(&id, &clean) {
    Some(asset) => Response::builder()
      .status(StatusCode::OK)
      .header("content-type", asset.content_type)
      .header("cache-control", "no-cache")
      .body(Body::from(asset.body_utf8))
      .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
    None => (StatusCode::NOT_FOUND, "module UI asset not found").into_response(),
  }
}

#[cfg(test)]
#[path = "modules_tests.rs"]
mod tests;
