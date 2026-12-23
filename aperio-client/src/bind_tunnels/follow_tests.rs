//! Binding for a program that watches: what is said about a tunnel as its
//! computer comes and goes, and what a changed configuration does to the
//! ports that are open.

use super::*;
use std::sync::{Arc, Mutex};
use tokio::net::{TcpListener, TcpStream};

/// A server whose list of tunnels, and release, a test can change.
#[derive(Clone)]
struct Server {
  url: String,
  /// Status and body of the list.
  list: Arc<Mutex<(u16, String)>>,
}

impl Server {
  async fn start(release: &'static str) -> Server {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let list = Arc::new(Mutex::new((200, "[]".to_string())));
    let answers = list.clone();
    tokio::spawn(async move {
      while let Ok((mut sock, _)) = listener.accept().await {
        let mut buf = vec![0u8; 4096];
        let n = sock.read(&mut buf).await.unwrap_or(0);
        let listing = String::from_utf8_lossy(&buf[..n]).starts_with("GET /aperio/tunnels ");
        let (status, body) = match listing {
          true => answers.lock().unwrap().clone(),
          // The handshake that asks whether the releases pair.
          false => (426, format!("this server is {release}")),
        };
        let status = match (listing, release) {
          (false, "paired") => 503,
          _ => status,
        };
        let answer = format!(
          "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
          body.len()
        );
        let _ = sock.write_all(answer.as_bytes()).await;
      }
    });
    Server { url, list }
  }

  fn lists(&self, tunnels: &[(&str, bool)]) {
    let list: Vec<_> = tunnels
      .iter()
      .map(|(name, available)| {
        // Its own port is where it is bound when none is written, so one that
        // is free here.
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let target = probe.local_addr().unwrap().to_string();
        serde_json::json!({
          "name": name, "protocol": "tcp", "target": target, "available": available
        })
      })
      .collect();
    *self.list.lock().unwrap() = (200, serde_json::to_string(&list).unwrap());
  }

  fn answers(&self, status: u16) {
    *self.list.lock().unwrap() = (status, String::new());
  }

  fn settings(&self, binds: &[(&str, u16)]) -> ClientSettings {
    let mut settings = crate::tests::settings("");
    settings.server = Some(self.url.clone());
    settings.token = Some("t".into());
    settings.binds = binds
      .iter()
      .map(|(name, port)| (name.to_string(), aperio_config::BindValue::Port(*port)))
      .collect();
    settings
  }
}

async fn free_port() -> u16 {
  let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
  probe.local_addr().unwrap().port()
}

fn reason(follower: &Follower, tunnel: &str) -> Option<Reason> {
  match &follower.said[tunnel] {
    Event::Unbound { reason, .. } => Some(*reason),
    _ => None,
  }
}

async fn listens(port: u16) -> bool {
  let connect = TcpStream::connect(("127.0.0.1", port));
  matches!(
    tokio::time::timeout(Duration::from_millis(500), connect).await,
    Ok(Ok(_))
  )
}

#[tokio::test]
async fn a_tunnel_is_bound_when_its_computer_comes_on() {
  let server = Server::start("paired").await;
  let port = free_port().await;
  let settings = server.settings(&[("master@pg", port)]);
  let mut follower = Follower::default();
  follower.configure(&settings, &[]).await;

  follower.round(&settings).await;
  assert_eq!(reason(&follower, "master@pg"), Some(Reason::Missing));
  assert!(!listens(port).await);

  server.lists(&[("pg", true)]);
  follower.round(&settings).await;
  assert_eq!(
    follower.said["master@pg"],
    Event::Bound {
      tunnel: "master@pg".into(),
      address: "127.0.0.1".into(),
      port
    }
  );
  assert!(listens(port).await);

  // Gone again, one way and the other. The port stays with the tunnel, so
  // that nothing else has it when the tunnel is back.
  server.lists(&[("pg", false)]);
  follower.round(&settings).await;
  assert_eq!(reason(&follower, "master@pg"), Some(Reason::Offline));
  server.lists(&[]);
  follower.round(&settings).await;
  assert_eq!(reason(&follower, "master@pg"), Some(Reason::Missing));
  assert!(listens(port).await);
}

#[tokio::test]
async fn a_server_that_does_not_answer_is_not_a_missing_tunnel() {
  let server = Server::start("paired").await;
  let settings = server.settings(&[("pg", free_port().await)]);
  let mut follower = Follower::default();
  follower.configure(&settings, &[]).await;
  server.answers(401);
  follower.round(&settings).await;
  assert_eq!(reason(&follower, "pg"), Some(Reason::Token));

  let mut elsewhere = server.settings(&[]);
  elsewhere.server = Some("http://127.0.0.1:9".into());
  follower.round(&elsewhere).await;
  assert_eq!(reason(&follower, "pg"), Some(Reason::Unreachable));
}

#[tokio::test]
async fn a_server_of_another_release_is_told_before_a_port_is_opened() {
  let server = Server::start("another release").await;
  server.lists(&[("pg", true)]);
  let port = free_port().await;
  let settings = server.settings(&[("pg", port)]);
  let mut follower = Follower::default();
  follower.configure(&settings, &[]).await;
  follower.round(&settings).await;
  assert_eq!(reason(&follower, "pg"), Some(Reason::Release));
  assert!(!listens(port).await);
}

#[tokio::test]
async fn a_changed_configuration_touches_only_what_it_changed() {
  let server = Server::start("paired").await;
  server.lists(&[("a", true), ("b", true), ("c", true)]);
  let ports = [free_port().await, free_port().await, free_port().await];
  let before = server.settings(&[("a", ports[0]), ("b", ports[1])]);
  let mut follower = Follower::default();
  follower.configure(&before, &[]).await;
  follower.round(&before).await;

  // `b` goes and `c` gets the port it had.
  let after = server.settings(&[("a", ports[0]), ("c", ports[1])]);
  follower.configure(&after, &[]).await;
  follower.round(&after).await;
  assert_eq!(reason(&follower, "a"), None);
  assert_eq!(reason(&follower, "c"), None);
  assert!(!follower.said.contains_key("b"));
  assert!(listens(ports[1]).await);

  assert_eq!(follower.open.len(), 2);

  let moved = server.settings(&[("a", ports[2])]);
  follower.configure(&moved, &[]).await;
  follower.round(&moved).await;
  assert!(listens(ports[2]).await && !listens(ports[0]).await);
}

#[tokio::test]
async fn a_taken_port_is_said_and_tried_again() {
  let server = Server::start("paired").await;
  server.lists(&[("pg", true)]);
  let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let settings = server.settings(&[("pg", taken.local_addr().unwrap().port())]);
  let mut follower = Follower::default();
  follower.configure(&settings, &[]).await;
  follower.round(&settings).await;
  assert_eq!(reason(&follower, "pg"), Some(Reason::Port));
  drop(taken);
  follower.round(&settings).await;
  assert_eq!(reason(&follower, "pg"), None);
}

#[tokio::test]
async fn with_nothing_named_everything_is_bound_and_what_leaves_is_said() {
  let server = Server::start("paired").await;
  server.lists(&[("a", true), ("b", true)]);
  let settings = server.settings(&[]);
  let mut follower = Follower::default();
  follower.configure(&settings, &[]).await;
  follower.round(&settings).await;
  assert_eq!(follower.open.len(), 2);
  server.lists(&[("a", true)]);
  follower.round(&settings).await;
  assert_eq!(reason(&follower, "master@a"), None);
  assert_eq!(reason(&follower, "master@b"), Some(Reason::Missing));
}

/// A program that shows the port writes it down, so that it is the same one
/// tomorrow. That is no reason to end what is connected through it.
#[tokio::test]
async fn a_found_port_that_is_written_down_stays_open() {
  let server = Server::start("paired").await;
  server.lists(&[("pg", true)]);
  let mut settings = server.settings(&[]);
  let any = aperio_config::BindValue::Entry(Default::default());
  settings.binds.insert("pg".into(), any);
  let mut follower = Follower::default();
  follower.configure(&settings, &[]).await;
  follower.round(&settings).await;
  let port = follower.open["pg"].1.port;
  // Told apart by what a reopened one would have: this value of its own.
  follower.open.get_mut("pg").unwrap().0.label = "the first one".into();

  let written = server.settings(&[("pg", port)]);
  follower.configure(&written, &[]).await;
  follower.round(&written).await;
  assert_eq!(follower.open["pg"].0.label, "the first one");

  // Another secret is: at the same port, at once.
  let mut secret = server.settings(&[]);
  let entry = aperio_config::BindEntry {
    port: Some(port),
    psk: Some("s".into()),
    ..Default::default()
  };
  secret
    .binds
    .insert("pg".into(), aperio_config::BindValue::Entry(entry));
  follower.configure(&secret, &[]).await;
  follower.round(&secret).await;
  assert_eq!(reason(&follower, "pg"), None);
  assert_ne!(follower.open["pg"].0.label, "the first one");
}
