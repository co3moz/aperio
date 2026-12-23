//! A client opens a public port for its own tunnel with its tunnel token: who
//! may, which port it is, and that nobody else's tunnel gets there with it.

use super::*;
use crate::store::tokens::TokenSpec;
use crate::test_support::{json_body, master_token_headers, mock_client, test_peer, test_state};
use aperio_config::expose_policy::ExposeAllocation;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU32, Ordering};

const HERE: &str = "127.0.0.1";

/// Some ports in a row that nothing on this machine listens on, at this
/// address or at all of them: a port of the second kind can look free at the
/// first. No two tests of a run are given the same ones, and another run at the
/// same time starts looking somewhere else.
fn free_ports(count: u16) -> u16 {
  static NEXT: std::sync::OnceLock<AtomicU32> = std::sync::OnceLock::new();
  let next = NEXT.get_or_init(|| AtomicU32::new(uuid::Uuid::new_v4().as_fields().0 % 11_000));
  let is_free = |p: u16| {
    ["0.0.0.0", HERE].iter().all(|at| {
      std::net::TcpListener::bind((*at, p)).is_ok() && std::net::UdpSocket::bind((*at, p)).is_ok()
    })
  };
  for _ in 0..1000 {
    let first = 20_100 + (next.fetch_add(count.into(), Ordering::Relaxed) % 11_000) as u16;
    if (first..first + count).all(is_free) {
      return first;
    }
  }
  panic!("no {count} free ports in a row");
}

/// The organization's ports, for both protocols, `count` from `first` on.
async fn allocate(state: &Arc<AppState>, first: u16, count: u16) {
  let range = |protocol| ExposeAllocation {
    address: HERE.parse().unwrap(),
    protocol,
    first_port: first,
    last_port: first + count - 1,
  };
  let mut manager = state.exposes.lock().await;
  let mut document = manager.store.document.clone();
  document.policies = vec![ExposePolicy {
    org_id: "master".into(),
    revision: 1,
    allocations: vec![range(ExposeProtocol::Tcp), range(ExposeProtocol::Udp)],
    reserved: vec![],
    max_rules: 4,
    max_tcp_connections: 100_000,
    max_udp_sessions: 100_000,
    ingress_bytes_per_second: 1 << 40,
    egress_bytes_per_second: 1 << 40,
  }];
  manager.replace(state, document, false).await.unwrap();
}

/// A token that may open ports, or not, as its id and its headers.
async fn token(state: &Arc<AppState>, name: &str, allow_expose: bool) -> (String, HeaderMap) {
  let spec = TokenSpec {
    name: name.into(),
    allow_expose,
    ..TokenSpec::default()
  };
  let (record, secret) = state.token_store.lock().await.create(spec).unwrap();
  let mut headers = HeaderMap::new();
  let value = format!("Bearer {secret}").parse().unwrap();
  headers.insert("authorization", value);
  (record.id, headers)
}

/// A client connected with `token` that declares this tunnel.
async fn connect(state: &Arc<AppState>, cid: &str, token: &str, tunnel: Value) {
  let mut client = mock_client(None, None);
  client.perms.master = token == "master";
  client.perms.token_id = (token != "master").then(|| token.to_string());
  client.sole_mut().tunnels = vec![serde_json::from_value(tunnel).unwrap()];
  state.clients.write().await.insert(cid.to_string(), client);
}

fn tunnel(name: &str, port: u16) -> Value {
  json!({ "name": name, "target": format!("localhost:{port}"), "protocol": "tcp" })
}

async fn ask(
  state: &Arc<AppState>,
  headers: &HeaderMap,
  name: &str,
  request: Value,
) -> (u16, Value) {
  let response = open(
    State(state.clone()),
    ConnectInfo(test_peer()),
    Path(name.to_string()),
    headers.clone(),
    Json(serde_json::from_value(request).unwrap()),
  )
  .await;
  let status = response.status().as_u16();
  (status, json_body(response).await)
}

async fn listed(state: &Arc<AppState>, headers: &HeaderMap) -> Value {
  let peer = ConnectInfo(test_peer());
  json_body(list(State(state.clone()), peer, headers.clone()).await).await
}

async fn shut(state: &Arc<AppState>, headers: &HeaderMap, name: &str) -> u16 {
  let peer = ConnectInfo(test_peer());
  let path = Path(name.to_string());
  let response = close(State(state.clone()), peer, path, headers.clone()).await;
  response.status().as_u16()
}

#[tokio::test]
async fn a_token_has_to_be_allowed_and_the_organization_has_to_have_ports() {
  let state = Arc::new(test_state());
  let (id, plain) = token(&state, "plain", false).await;
  connect(&state, "a", &id, tunnel("game", 25565)).await;
  let (status, said) = ask(&state, &plain, "game", json!({})).await;
  assert_eq!((status, &said["code"]), (403, &json!("expose_forbidden")));

  let (id, headers) = token(&state, "sharer", true).await;
  connect(&state, "b", &id, tunnel("game", 25565)).await;
  let (status, said) = ask(&state, &headers, "game", json!({})).await;
  assert_eq!((status, &said["code"]), (409, &json!("expose_no_ports")));

  let nobody = ask(&state, &HeaderMap::new(), "game", json!({})).await;
  assert_eq!(nobody.0, 401);
}

#[tokio::test]
async fn a_port_is_found_kept_and_given_back() {
  let state = Arc::new(test_state());
  let first = free_ports(4);
  allocate(&state, first, 4).await;
  let (id, headers) = token(&state, "sharer", true).await;
  // Its own port is one of those that are allocated, and not the first.
  connect(&state, "a", &id, tunnel("game", first + 2)).await;
  connect(&state, "b", &id, tunnel("notes", 80)).await;

  let (status, game) = ask(&state, &headers, "game", json!({})).await;
  assert_eq!((status, &game["port"]), (200, &json!(first + 2)), "{game}");
  assert_eq!(game["listening"], true);
  let (_, notes) = ask(&state, &headers, "notes", json!({})).await;
  assert_eq!(notes["port"], json!(first));

  // Asked again, by a client that has come back, it is the same one, and
  // nothing has been touched.
  let revision = state.exposes.lock().await.store.document.revision;
  let (_, again) = ask(&state, &headers, "game", json!({})).await;
  assert_eq!(again, game);
  let after = state.exposes.lock().await.store.document.revision;
  assert_eq!(after, revision);

  // Moved, with a name to tell visitors.
  let moved = json!({ "port": first + 3, "advertised_host": "play.example.com" });
  let (_, moved) = ask(&state, &headers, "game", moved).await;
  assert_eq!(moved["port"], json!(first + 3));
  assert_eq!(moved["advertised_host"], "play.example.com");
  assert!(std::net::TcpListener::bind((HERE, first + 2)).is_ok());

  assert_eq!(listed(&state, &headers).await.as_array().unwrap().len(), 2);
  // It does not have to be connected for that.
  state.clients.write().await.clear();
  assert_eq!(shut(&state, &headers, "game").await, 204);
  assert_eq!(shut(&state, &headers, "game").await, 204);
  let left = listed(&state, &headers).await;
  assert_eq!(left[0]["tunnel"], "notes");
  assert_eq!(left.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_port_that_cannot_be_had_is_told_apart() {
  let state = Arc::new(test_state());
  let first = free_ports(3);
  allocate(&state, first, 3).await;
  let (id, headers) = token(&state, "sharer", true).await;
  connect(&state, "a", &id, tunnel("one", 80)).await;
  connect(&state, "b", &id, tunnel("two", 80)).await;
  let (_, one) = ask(&state, &headers, "one", json!({})).await;
  assert_eq!(one["port"], json!(first));

  let refused = async |port: Value| {
    let (_, said) = ask(&state, &headers, "two", json!({ "port": port })).await;
    said["code"].as_str().unwrap_or("opened").to_string()
  };
  assert_eq!(refused(json!(first + 3)).await, "expose_outside");
  assert_eq!(refused(json!(first)).await, "expose_taken");
  // By a program of the server that is none of Aperio's.
  let other = std::net::TcpListener::bind((HERE, first + 1)).unwrap();
  assert_eq!(refused(json!(first + 1)).await, "expose_taken");
  // Asked for any, it goes on to the next.
  let (_, two) = ask(&state, &headers, "two", json!({})).await;
  assert_eq!(two["port"], json!(first + 2), "{two}");
  drop(other);
}

#[tokio::test]
async fn only_a_tunnel_of_this_token_can_be_opened_and_only_it_is_behind_the_port() {
  let state = Arc::new(test_state());
  let first = free_ports(2);
  allocate(&state, first, 2).await;
  let (_, headers) = token(&state, "sharer", true).await;
  let (other, _) = token(&state, "other", false).await;
  connect(&state, "theirs", &other, tunnel("pg_main", 5432)).await;
  let (status, said) = ask(&state, &headers, "pg_main", json!({})).await;
  assert_eq!((status, &said["code"]), (404, &json!("expose_unknown")));

  // Somebody declares the same name for a moment, opens it and goes: the port
  // must not lead to the one that is left.
  let (id, headers) = token(&state, "sly", true).await;
  connect(&state, "sly", &id, tunnel("pg_main", 1)).await;
  assert_eq!(ask(&state, &headers, "pg_main", json!({})).await.0, 200);
  let behind = async || {
    let views = state.exposes.lock().await.views(&state).await;
    views[0].served_by.clone()
  };
  assert_eq!(behind().await.as_deref(), Some("sly"));
  state.clients.write().await.remove("sly");
  assert_eq!(behind().await, None);
}

#[tokio::test]
async fn another_tokens_port_is_neither_seen_nor_closed() {
  let state = Arc::new(test_state());
  let first = free_ports(2);
  allocate(&state, first, 2).await;
  let (id, headers) = token(&state, "one", true).await;
  let (_, others) = token(&state, "two", true).await;
  connect(&state, "a", &id, tunnel("game", 80)).await;
  ask(&state, &headers, "game", json!({})).await;
  assert_eq!(listed(&state, &others).await, json!([]));
  assert_eq!(shut(&state, &others, "game").await, 204);
  assert_eq!(listed(&state, &headers).await.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_tunnel_of_both_protocols_has_one_port_for_them() {
  let state = Arc::new(test_state());
  let first = free_ports(2);
  allocate(&state, first, 2).await;
  let (id, headers) = token(&state, "sharer", true).await;
  let both = json!({ "name": "game", "target": "localhost:19132", "protocol": "tcp/udp" });
  connect(&state, "a", &id, both).await;
  let (_, game) = ask(&state, &headers, "game", json!({})).await;
  assert_eq!(game["protocol"], "tcp/udp");
  assert_eq!(game["port"], json!(first));
  assert!(std::net::UdpSocket::bind((HERE, first)).is_err());

  // It is one of them from now on, and gives the other back.
  connect(&state, "a", &id, tunnel("game", 19132)).await;
  let (_, game) = ask(&state, &headers, "game", json!({})).await;
  assert_eq!(game["protocol"], "tcp");
  assert!(std::net::UdpSocket::bind((HERE, first)).is_ok());
}

#[tokio::test]
async fn an_encrypted_tunnel_has_no_public_port() {
  let state = Arc::new(test_state());
  allocate(&state, free_ports(1), 1).await;
  let (id, headers) = token(&state, "sharer", true).await;
  let locked = json!({ "name": "pg", "target": "localhost:1", "protocol": "tcp", "encrypt": true });
  connect(&state, "a", &id, locked).await;
  let (_, said) = ask(&state, &headers, "pg", json!({})).await;
  assert_eq!(said["code"], "expose_encrypted");
}

#[tokio::test]
async fn the_servers_own_token_is_bound_by_no_allocation() {
  let state = Arc::new(test_state());
  let port = free_ports(1);
  connect(&state, "a", "master", tunnel("game", port)).await;
  let headers = master_token_headers();
  let (status, game) = ask(&state, &headers, "game", json!({})).await;
  assert_eq!((status, &game["port"]), (200, &json!(port)), "{game}");
  // Nothing says which one it should be.
  connect(&state, "b", "master", tunnel("web", 80)).await;
  let (_, said) = ask(&state, &headers, "web", json!({})).await;
  assert_eq!(said["code"], "expose_port_needed");
}
