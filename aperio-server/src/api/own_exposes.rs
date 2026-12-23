//! Public ports a client opens for its own tunnels, with its tunnel token.
//!
//! Everything else about public listeners needs an account of the dashboard.
//! Somebody who shares a game from their own computer has none, and what they
//! ask for is small: a port, for a tunnel that is theirs. So the token says
//! whether it may (`allow_expose`), the organization's port allocation says
//! which, and the listener is bound to the token that opened it, which is what
//! keeps a tunnel of the same name somebody else declares off that port.
//!
//! What is opened here is an ordinary expose: it is on the dashboard with the
//! others, counts towards the organization's ceilings, and stays until it is
//! closed, so that the address is the same one tomorrow.

// Handler guards return ready Axum responses, matching api/exposes.rs.
#![allow(clippy::result_large_err)]

use aperio_config::expose::*;
use aperio_config::expose_policy::ExposePolicy;
use axum::{
  Json,
  extract::{ConnectInfo, Path, State},
  http::{HeaderMap, StatusCode},
  response::{IntoResponse, Response},
};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use crate::auth::authorize_tunnel_token;
use crate::expose_manager::{ExposeManager, ExposeView};
use crate::routing::extract_client_ip;
use crate::state::{AppState, ClientPerms, RateCost};
use crate::store::exposes::ExposeDocument;

/// Ports tried when none was named and what is free here turns out to be taken
/// by another program of the machine.
const TRIES: usize = 16;

fn refuse(why: ExposeRefusal, message: impl Into<String>) -> Response {
  let status = match why {
    ExposeRefusal::ExposeForbidden | ExposeRefusal::ExposeOutside => StatusCode::FORBIDDEN,
    ExposeRefusal::ExposeUnknown => StatusCode::NOT_FOUND,
    ExposeRefusal::ExposeTaken | ExposeRefusal::ExposeFull | ExposeRefusal::ExposeNoPorts => {
      StatusCode::CONFLICT
    }
    ExposeRefusal::ExposeEncrypted
    | ExposeRefusal::ExposePortNeeded
    | ExposeRefusal::ExposeFailed => StatusCode::BAD_REQUEST,
  };
  let body = serde_json::json!({ "code": why, "message": message.into() });
  (status, Json(body)).into_response()
}

/// Who is asking, and from where.
async fn caller(
  state: &AppState,
  headers: &HeaderMap,
  addr: SocketAddr,
  cost: RateCost,
) -> Result<(ClientPerms, IpAddr), Response> {
  let config = state.config();
  let ip = extract_client_ip(
    headers,
    addr.ip(),
    config.trust_proxy,
    config.real_ip_header.as_deref(),
    &config.trusted_proxies,
  );
  if !state.check_rate_limit_cost(ip, cost).await {
    return Err(StatusCode::TOO_MANY_REQUESTS.into_response());
  }
  match authorize_tunnel_token(state, headers, ip).await {
    Some(perms) => Ok((perms, ip)),
    None => Err((StatusCode::UNAUTHORIZED, "Unauthorized").into_response()),
  }
}

fn org_of(perms: &ClientPerms) -> &str {
  perms.org_id.as_deref().unwrap_or("master")
}

fn is_own(spec: &ExposeSpec, perms: &ClientPerms) -> bool {
  spec.org_id == org_of(perms) && spec.declared_by.as_deref() == Some(perms.identity())
}

/// The listeners `perms` opened, one entry a tunnel: a `tcp/udp` tunnel has
/// two on one port.
fn own(views: Vec<ExposeView>, perms: &ClientPerms) -> Vec<OwnExpose> {
  let mut own: Vec<OwnExpose> = Vec::new();
  for view in views {
    let spec = &view.resource.spec;
    if !is_own(spec, perms) {
      continue;
    }
    let listening = view.state == ExposeListenerState::Listening;
    let protocol = spec.listener.protocol.as_str();
    let twin = own
      .iter_mut()
      .find(|o| o.tunnel == spec.tunnel && o.port == spec.listener.port);
    match twin {
      Some(twin) => {
        twin.protocol = aperio_config::PROTOCOL_BOTH.to_string();
        twin.listening &= listening;
        twin.error = twin.error.take().or(view.error);
      }
      None => own.push(OwnExpose {
        tunnel: spec.tunnel.clone(),
        protocol: protocol.to_string(),
        port: spec.listener.port,
        advertised_host: spec.advertised_host.clone(),
        listening,
        error: view.error,
      }),
    }
  }
  own
}

/// Lists the public ports opened with the presented token.
#[utoipa::path(get, path = "/aperio/exposes", tag = "tunnels",
  description = "Lists the public ports opened with the presented tunnel token.",
  responses((status = 200, description = "Public ports of this token's tunnels", body = Vec<OwnExpose>), (status = 401, description = "Unauthorized")))]
pub(crate) async fn list(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  headers: HeaderMap,
) -> Response {
  let (perms, _) = match caller(&state, &headers, addr, RateCost::Cheap).await {
    Ok(caller) => caller,
    Err(response) => return response,
  };
  let views = state.exposes.lock().await.views(&state).await;
  Json(own(views, &perms)).into_response()
}

/// Opens a public port for a tunnel a client of the presented token declares.
#[utoipa::path(put, path = "/aperio/exposes/{tunnel}", tag = "tunnels",
  description = "Opens a public port for a tunnel that a client connected with the presented token declares, or changes the one it has. Within the organization's port allocation; the master token is not bound by one.",
  params(("tunnel" = String, Path)),
  request_body = OwnExposeRequest,
  responses((status = 200, description = "The port that is open", body = OwnExpose), (status = 401, description = "Unauthorized"), (status = 403, description = "The token does not carry allow_expose, or the port is not the organization's"), (status = 404, description = "No client of this token declares the tunnel"), (status = 409, description = "The port is taken, or there is no room for another")))]
pub(crate) async fn open(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  Path(tunnel): Path<String>,
  headers: HeaderMap,
  Json(wanted): Json<OwnExposeRequest>,
) -> Response {
  let (perms, ip) = match caller(&state, &headers, addr, RateCost::Expensive).await {
    Ok(caller) => caller,
    Err(response) => return response,
  };
  if !perms.allow_expose {
    return refuse(
      ExposeRefusal::ExposeForbidden,
      "this token may not open public ports (set allow_expose on it)",
    );
  }
  let Some(declared) = declaration(&state, &perms, &tunnel).await else {
    return refuse(
      ExposeRefusal::ExposeUnknown,
      format!("no client connected with this token declares the tunnel '{tunnel}'"),
    );
  };
  if declared.encrypt {
    return refuse(
      ExposeRefusal::ExposeEncrypted,
      "the tunnel is encrypted between two clients, and a visitor of a public port is neither",
    );
  }
  let mut manager = state.exposes.lock().await;
  let before = manager.store.document.clone();
  let choice = Choice {
    perms: &perms,
    tunnel: &tunnel,
    protocols: protocols_of(&declared.protocol),
    wanted: &wanted,
    document: &before,
  };
  let ports = match choice.ports(&declared.target) {
    Ok(ports) => ports,
    Err((why, message)) => return refuse(why, message),
  };
  let mut failure = None;
  for (address, port) in ports.into_iter().take(TRIES) {
    let (document, touched) = choice.document(address, port);
    if document.resources == before.resources {
      failure = None;
      break;
    }
    if let Err(refused) = choice.fits(&manager, &document) {
      return refused;
    }
    failure = manager.replace(&state, document, false).await.err();
    if failure.is_none() {
      audit(&state, &perms, ip, "open", &touched).await;
      break;
    }
  }
  if let Some(error) = failure {
    return refused_by_manager(&error, wanted.port);
  }
  let opened = own(manager.views(&state).await, &perms);
  match opened.into_iter().find(|o| o.tunnel == tunnel) {
    Some(opened) => Json(opened).into_response(),
    None => refuse(ExposeRefusal::ExposeFailed, "the port was not opened"),
  }
}

/// Closes the public port of a tunnel, opened with the presented token.
#[utoipa::path(delete, path = "/aperio/exposes/{tunnel}", tag = "tunnels",
  description = "Closes the public port the presented tunnel token opened for this tunnel. The tunnel does not have to be connected.",
  params(("tunnel" = String, Path)),
  responses((status = 204, description = "It is closed, or was not open"), (status = 401, description = "Unauthorized")))]
pub(crate) async fn close(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  Path(tunnel): Path<String>,
  headers: HeaderMap,
) -> Response {
  let (perms, ip) = match caller(&state, &headers, addr, RateCost::Cheap).await {
    Ok(caller) => caller,
    Err(response) => return response,
  };
  let mut manager = state.exposes.lock().await;
  let mut document = manager.store.document.clone();
  let is_it = |r: &ExposeResource| r.spec.tunnel == tunnel && is_own(&r.spec, &perms);
  let closing: Vec<ExposeResource> = document
    .resources
    .iter()
    .filter(|r| is_it(r))
    .cloned()
    .collect();
  if !closing.is_empty() {
    document.resources.retain(|r| !is_it(r));
    if let Err(error) = manager.replace(&state, document, true).await {
      return refused_by_manager(&error, None);
    }
    audit(&state, &perms, ip, "close", &closing).await;
  }
  StatusCode::NO_CONTENT.into_response()
}

/// The tunnel of this name that a client of this very token declares.
async fn declaration(
  state: &AppState,
  perms: &ClientPerms,
  tunnel: &str,
) -> Option<crate::protocol::TunnelDecl> {
  let clients = state.clients.read().await;
  clients
    .values()
    .filter(|c| c.perms.identity() == perms.identity() && c.perms.org_id == perms.org_id)
    .flat_map(|c| c.tunnels().iter())
    .find(|d| crate::tunnel::registry::name_of(d) == tunnel)
    .cloned()
}

fn protocols_of(declared: &str) -> Vec<ExposeProtocol> {
  [ExposeProtocol::Tcp, ExposeProtocol::Udp]
    .into_iter()
    .filter(|p| aperio_config::protocol_serves(declared, p.as_str()))
    .collect()
}

/// Where a tunnel may be opened, and what that makes of the document.
struct Choice<'a> {
  perms: &'a ClientPerms,
  tunnel: &'a str,
  protocols: Vec<ExposeProtocol>,
  wanted: &'a OwnExposeRequest,
  document: &'a ExposeDocument,
}

impl Choice<'_> {
  fn policy(&self) -> Option<&ExposePolicy> {
    let org = org_of(self.perms);
    self.document.policies.iter().find(|p| p.org_id == org)
  }

  /// The places to try, best first.
  fn ports(&self, target: &str) -> Result<Vec<(IpAddr, u16)>, (ExposeRefusal, String)> {
    let everywhere = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    let has = self.document.resources.iter().find(|r| self.is_it(r));
    let has = has.map(|r| r.spec.listener.port);
    // A tunnel's own port is what its visitors expect, unless only the system
    // may use it.
    let target = target.rsplit_once(':').and_then(|(_, p)| p.parse().ok());
    let target = target.filter(|p: &u16| *p >= 1024);

    let Some(policy) = self.policy() else {
      if !self.perms.master {
        return Err((
          ExposeRefusal::ExposeNoPorts,
          "the server admin has not allocated any public ports to this organization".into(),
        ));
      }
      // The server's own token: nothing bounds it, so there is no range to
      // pick from either.
      let port = self.wanted.port.or(has).or(target);
      return match port.filter(|p| *p > 0) {
        Some(port) => Ok(vec![(everywhere, port)]),
        None => Err((ExposeRefusal::ExposePortNeeded, "name a port".into())),
      };
    };
    // Every address one of the ranges is for, and the ports of it that are
    // allocated for all of the protocols.
    let allowed = |address: IpAddr, port: u16| {
      self
        .protocols
        .iter()
        .all(|protocol| policy.allows(&self.spec(address, port, *protocol)))
    };
    let mut places: Vec<(IpAddr, u16)> = Vec::new();
    for range in &policy.allocations {
      for port in range.first_port..=range.last_port {
        let place = (range.address, port);
        if allowed(range.address, port) && !places.contains(&place) {
          places.push(place);
        }
        // Enough to choose from, out of what may be every port there is.
        if self.wanted.port.is_none() && places.len() >= 4096 {
          break;
        }
      }
    }
    if places.is_empty() {
      return Err((
        ExposeRefusal::ExposeNoPorts,
        "none of the organization's public ports is for this protocol".into(),
      ));
    }
    if let Some(port) = self.wanted.port {
      places.retain(|(_, p)| *p == port);
      return match places.is_empty() {
        false => Ok(places),
        true => Err((
          ExposeRefusal::ExposeOutside,
          format!("port {port} is not one of the organization's public ports"),
        )),
      };
    }
    places.retain(|(address, port)| self.is_free(*address, *port));
    if places.is_empty() {
      return Err((
        ExposeRefusal::ExposeFull,
        "all of the organization's public ports are in use".into(),
      ));
    }
    // Stable, so the rest stays in the order it was allocated in.
    places.sort_by_key(|(_, port)| (Some(*port) != has, Some(*port) != target));
    Ok(places)
  }

  fn is_it(&self, resource: &ExposeResource) -> bool {
    resource.spec.tunnel == self.tunnel && is_own(&resource.spec, self.perms)
  }

  /// Whether no other rule has it.
  fn is_free(&self, address: IpAddr, port: u16) -> bool {
    let others = self.document.resources.iter().filter(|r| !self.is_it(r));
    let mut others = others.filter(|r| r.spec.enabled);
    !others.any(|r| {
      let listener = |protocol| ExposeListener {
        address,
        port,
        protocol,
      };
      self
        .protocols
        .iter()
        .any(|p| r.spec.listener.conflicts_with(&listener(*p)))
    })
  }

  fn spec(&self, address: IpAddr, port: u16, protocol: ExposeProtocol) -> ExposeSpec {
    ExposeSpec {
      org_id: org_of(self.perms).to_string(),
      tunnel: self.tunnel.to_string(),
      listener: ExposeListener {
        address,
        port,
        protocol,
      },
      enabled: true,
      limits: ExposeLimits::defaults(protocol),
      allowed_ips: self.wanted.allowed_ips.clone(),
      advertised_host: self.wanted.advertised_host.clone(),
      declared_by: Some(self.perms.identity().to_string()),
    }
  }

  /// The document with this tunnel at that place, and the resources that are
  /// different for it.
  fn document(&self, address: IpAddr, port: u16) -> (ExposeDocument, Vec<ExposeResource>) {
    let mut document = self.document.clone();
    let mut had: Vec<ExposeResource> = Vec::new();
    document.resources.retain(|r| {
      let is_it = self.is_it(r);
      if is_it {
        had.push(r.clone());
      }
      !is_it
    });
    let mut touched = Vec::new();
    for protocol in &self.protocols {
      let mut spec = self.spec(address, port, *protocol);
      let known = had.iter().find(|r| r.spec.listener.protocol == *protocol);
      let resource = match known {
        Some(known) => {
          // Limits somebody set on the dashboard stay.
          spec.limits = known.spec.limits.clone();
          let changed = spec != known.spec;
          ExposeResource {
            revision: known.revision + u64::from(changed),
            spec,
            ..known.clone()
          }
        }
        None => ExposeResource {
          id: uuid::Uuid::new_v4().to_string(),
          revision: 1,
          source: ExposeSource::Api,
          spec,
        },
      };
      if known != Some(&resource) {
        touched.push(resource.clone());
      }
      document.resources.push(resource);
    }
    // Where they were, so that a document nothing changed in is the same one.
    let place = |id: &str| self.document.resources.iter().position(|r| r.id == id);
    document
      .resources
      .sort_by_key(|r| place(&r.id).unwrap_or(usize::MAX));
    (document, touched)
  }

  /// Whether the request is well formed and within the organization's
  /// ceilings, which the listeners' manager would refuse in its own words.
  fn fits(&self, manager: &ExposeManager, document: &ExposeDocument) -> Result<(), Response> {
    let own = document.resources.iter().filter(|r| self.is_it(r));
    let wrong: Vec<String> = own
      .flat_map(|r| r.spec.validate())
      .map(|e| e.to_string())
      .collect();
    if let Some(first) = wrong.first() {
      return Err(refuse(ExposeRefusal::ExposeFailed, first));
    }
    let specs = manager.quota_specs(&document.resources);
    match self.policy() {
      Some(policy) if !policy.fits(&specs) => Err(refuse(
        ExposeRefusal::ExposeFull,
        "the organization has as many public listeners or connections as it may",
      )),
      _ => Ok(()),
    }
  }
}

fn refused_by_manager(error: &str, wanted: Option<u16>) -> Response {
  let taken = error.contains("bind") || error.contains("port conflict");
  match (taken, wanted) {
    (true, Some(port)) => refuse(
      ExposeRefusal::ExposeTaken,
      format!("port {port} is in use on the server"),
    ),
    (true, None) => refuse(ExposeRefusal::ExposeTaken, error),
    _ => refuse(ExposeRefusal::ExposeFailed, error),
  }
}

async fn audit(
  state: &AppState,
  perms: &ClientPerms,
  ip: IpAddr,
  action: &str,
  resources: &[ExposeResource],
) {
  let actor = perms.token_name.as_deref().unwrap_or("master");
  for resource in resources {
    let details = serde_json::json!({
      "id": resource.id, "revision": resource.revision, "action": action,
      "outcome": "success", "by": "token", "resource": resource,
    });
    state
      .audit_in(
        "expose_changed",
        actor,
        &ip.to_string(),
        perms.org_id.clone(),
        &details.to_string(),
      )
      .await;
  }
}

#[cfg(test)]
#[path = "own_exposes_tests.rs"]
mod tests;
