//! The local ports of a binding, and what connects to them.

use std::time::Duration;
use tokio::net::{TcpListener, UdpSocket};
use tokio::task::JoinSet;
use tracing::{error, info, warn};

use super::Binding;
use crate::config::build_ws_url_with_path;
use crate::tcp::bridge_connection;

/// The open port of one binding. Dropping it closes the port and ends every
/// connection that came in through it.
#[derive(Debug)]
pub(super) struct Listening {
  pub(super) port: u16,
  serving: JoinSet<()>,
}

impl Listening {
  /// Closes it and waits until the port is free, for whoever opens it next.
  pub(super) async fn close(mut self) {
    self.serving.shutdown().await;
  }
}

/// Listens for `binding` on the first of its ports that is free.
///
/// A `tcp/udp` tunnel is one name and one local port, opened on both
/// transports. With no other port to try, one of the two is better than none.
pub(super) async fn open(server: &str, binding: &Binding) -> Result<Listening, String> {
  let ports = binding.ports();
  let mut first_failure = None;
  for (tried, port) in ports.iter().enumerate() {
    let mut serving = JoinSet::new();
    let mut opened = Vec::new();
    let mut failures = Vec::new();
    for transport in ["tcp", "udp"] {
      if !aperio_config::protocol_serves(&binding.protocol, transport) {
        continue;
      }
      let result = match transport {
        "udp" => open_udp(server, binding, *port, &mut serving).await,
        _ => open_tcp(server, binding, *port, &mut serving).await,
      };
      match result {
        Ok(()) => opened.push(transport),
        Err(e) => failures.push(format!(
          "{transport} port {port} on {} cannot be used for {}: {e}",
          binding.address, binding.label
        )),
      }
    }
    let last = tried + 1 == ports.len();
    if !opened.is_empty() && (failures.is_empty() || last) {
      for failure in &failures {
        error!("{failure}");
      }
      log_open(binding, *port, &opened);
      return Ok(Listening {
        port: *port,
        serving,
      });
    }
    first_failure = first_failure.or(failures.into_iter().next());
  }
  Err(first_failure.unwrap_or_else(|| {
    format!(
      "{} is neither tcp nor udp but {}",
      binding.label, binding.protocol
    )
  }))
}

async fn open_tcp(
  server: &str,
  binding: &Binding,
  port: u16,
  serving: &mut JoinSet<()>,
) -> Result<(), String> {
  let ws_url = tunnel_ws_url(server, "/aperio/tcp", &binding.name)?;
  if would_shadow(port) {
    return Err("another program of this computer listens on it".to_string());
  }
  let listener = TcpListener::bind((binding.address.as_str(), port))
    .await
    .map_err(|e| e.to_string())?;
  let (token, encrypt, psk) = (binding.token.clone(), binding.encrypt, binding.psk.clone());
  serving.spawn(async move {
    let mut connections = JoinSet::new();
    loop {
      tokio::select! {
        Some(_) = connections.join_next() => {}
        accepted = listener.accept() => match accepted {
          Ok((sock, peer)) => {
            info!("Tunnel connection from {} -> {}", peer, ws_url);
            let (ws_url, token, psk) = (ws_url.clone(), token.clone(), psk.clone());
            connections.spawn(async move {
              bridge_connection(sock, &ws_url, &token, encrypt, psk).await;
            });
          }
          Err(e) => {
            error!("Tunnel accept error: {}", e);
            tokio::time::sleep(Duration::from_secs(1)).await;
          }
        }
      }
    }
  });
  Ok(())
}

async fn open_udp(
  server: &str,
  binding: &Binding,
  port: u16,
  serving: &mut JoinSet<()>,
) -> Result<(), String> {
  let ws_url = tunnel_ws_url(server, "/aperio/udp", &binding.name)?;
  let socket = UdpSocket::bind((binding.address.as_str(), port))
    .await
    .map_err(|e| e.to_string())?;
  serving.spawn(crate::udp::run_udp_bind(
    socket,
    ws_url,
    binding.token.clone(),
    crate::udp::effective_idle_timeout(binding.idle_timeout),
  ));
  Ok(())
}

/// Whether listening on one address of `port` would take connections away
/// from a program that listens on all of them. Windows allows that and gives
/// the port to the narrower address, so a tunnel to somebody's database would
/// quietly stand in front of the one that runs here. Elsewhere it is an error
/// already.
#[cfg(windows)]
fn would_shadow(port: u16) -> bool {
  use tokio::net::TcpSocket;
  // Bound and dropped without listening, which no firewall asks about.
  let taken = |socket: std::io::Result<TcpSocket>, all: std::net::IpAddr| {
    socket.is_ok_and(|s| {
      s.bind((all, port).into())
        .is_err_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)
    })
  };
  taken(TcpSocket::new_v4(), std::net::Ipv4Addr::UNSPECIFIED.into())
    || taken(TcpSocket::new_v6(), std::net::Ipv6Addr::UNSPECIFIED.into())
}

#[cfg(not(windows))]
fn would_shadow(_port: u16) -> bool {
  false
}

fn log_open(binding: &Binding, port: u16, transports: &[&str]) {
  for transport in transports {
    info!(
      "Tunnel bound: {}:{} -> {} -> {} ({})",
      binding.address, port, binding.label, binding.target, transport
    );
  }
  if binding.address != "127.0.0.1" && binding.address != "::1" && binding.address != "localhost" {
    warn!(
      "{} listens on {}, not loopback: a service deliberately kept off the network is now reachable from it",
      binding.label, binding.address
    );
  }
  if binding.encrypt {
    info!(
      "{} is end-to-end encrypted{}",
      binding.label,
      if binding.psk.is_some() {
        " (with PSK)"
      } else {
        " (no PSK, an actively hostile server could MITM; configure a psk on both sides)"
      }
    );
  } else if binding.psk.is_some() {
    warn!(
      "A psk is configured for {} but it is not declared encrypted; the psk is unused",
      binding.label
    );
  }
}

/// WebSocket URL for one binding's stream endpoint.
fn tunnel_ws_url(server: &str, path: &str, name: &str) -> Result<String, String> {
  let base = build_ws_url_with_path(server, path)?;
  let mut parsed = url::Url::parse(&base).map_err(|e| e.to_string())?;
  parsed.query_pairs_mut().append_pair("tunnel", name);
  Ok(parsed.to_string())
}

#[cfg(test)]
#[path = "listen_tests.rs"]
mod tests;
