//! Where a binding ends up listening when its first port is taken, and that
//! closing it closes everything.

use super::*;
use tokio::net::TcpStream;

fn binding(protocol: &str, target: &str, port: Option<u16>) -> Binding {
  Binding {
    name: "master@pg_main".into(),
    protocol: protocol.into(),
    target: target.into(),
    encrypt: false,
    idle_timeout: None,
    available: true,
    label: "tunnel pg_main".into(),
    address: "127.0.0.1".into(),
    port,
    token: "t".into(),
    psk: None,
  }
}

const SERVER: &str = "http://127.0.0.1:9";

/// A port nothing listens on.
async fn free_port() -> u16 {
  let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
  probe.local_addr().unwrap().port()
}

#[tokio::test]
async fn a_taken_declared_port_gives_way_to_the_derived_one() {
  // The machine that wants somebody else's Postgres often has its own.
  let own = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let target = format!("10.0.0.1:{}", own.local_addr().unwrap().port());
  // Derived ports are always the same ones, and this machine may be using some.
  let mut wanted = binding("tcp", &target, None);
  for n in 0.. {
    wanted.name = format!("master@pg_{n}");
    if TcpListener::bind(("127.0.0.1", wanted.ports()[1]))
      .await
      .is_ok()
    {
      break;
    }
  }
  let open = open(SERVER, &wanted).await.unwrap();
  assert_eq!(open.port, wanted.ports()[1]);
}

/// Windows lets the narrower address have the port, and the program that was
/// there gets no more connections.
#[tokio::test]
async fn a_program_listening_on_every_address_is_not_shadowed() {
  for everywhere in ["0.0.0.0:0", "[::]:0"] {
    let Ok(own) = TcpListener::bind(everywhere).await else {
      continue; // No IPv6 here.
    };
    let port = own.local_addr().unwrap().port();
    let refused = open(SERVER, &binding("tcp", "10.0.0.1:1", Some(port))).await;
    assert!(refused.is_err(), "{everywhere}");
  }
}

#[tokio::test]
async fn a_written_port_that_is_taken_is_an_error_naming_it() {
  let own = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let port = own.local_addr().unwrap().port();
  let why = open(SERVER, &binding("tcp", "10.0.0.1:5432", Some(port)))
    .await
    .unwrap_err();
  assert!(why.contains(&port.to_string()), "{why}");
  assert!(why.contains("pg_main"), "{why}");
}

#[tokio::test]
async fn half_of_a_combined_tunnel_is_better_than_none() {
  let own = UdpSocket::bind("127.0.0.1:0").await.unwrap();
  let port = own.local_addr().unwrap().port();
  let open = open(SERVER, &binding("tcp/udp", "10.0.0.1:53", Some(port)))
    .await
    .unwrap();
  assert!(TcpStream::connect(("127.0.0.1", open.port)).await.is_ok());
}

#[tokio::test]
async fn a_dropped_listener_frees_its_port_and_ends_its_connections() {
  use tokio::io::AsyncReadExt;
  // A server that takes the connection and never answers, so what is open
  // stays open until something ends it.
  let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let server = format!("http://{}", silent.local_addr().unwrap());
  let port = free_port().await;
  let open = open(&server, &binding("tcp/udp", "10.0.0.1:1", Some(port)))
    .await
    .unwrap();
  let mut connection = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
  let _held = silent.accept().await.unwrap();

  drop(open);
  let ended = tokio::time::timeout(Duration::from_secs(5), connection.read_u8()).await;
  assert!(ended.expect("the connection ended").is_err());
  TcpListener::bind(("127.0.0.1", port)).await.unwrap();
  UdpSocket::bind(("127.0.0.1", port)).await.unwrap();
}

#[test]
fn the_stream_is_asked_for_by_the_tunnels_name() {
  let url = tunnel_ws_url("https://tunnel.example.com", "/aperio/tcp", "acme@pg_main").unwrap();
  assert_eq!(
    url,
    "wss://tunnel.example.com/aperio/tcp?tunnel=acme%40pg_main"
  );
  assert!(tunnel_ws_url("not a url", "/aperio/tcp", "x").is_err());
}
