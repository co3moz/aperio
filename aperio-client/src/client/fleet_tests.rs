//! What a changed configuration does to connections that are up, against a
//! tunnel server that answers heartbeats and writes down what it hears. The
//! subject throughout is what is *not* touched: the services that did not
//! change, and the sockets that are open.

use std::collections::BTreeMap;
use std::sync::Mutex;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::Message;

use super::*;
use crate::protocol::TunnelMessage;
use crate::service::tests::{test_shared, test_spec};

/// How the server answers a connection attempt.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Manner {
  Welcomes,
  /// Refuses the handshake with this status.
  Refuses(u16),
  /// Has room for this many connections and answers `503` past them.
  RoomFor(usize),
}

#[derive(Clone, Debug, PartialEq)]
enum Heard {
  Connected,
  /// A heartbeat, as `name@hostname` for each service it declares.
  Declares(Vec<String>),
  Draining,
  Says(String),
  Closed,
}

struct Server {
  url: String,
  heard: mpsc::UnboundedReceiver<(usize, Heard)>,
  /// Everything heard so far, by connection.
  log: BTreeMap<usize, Vec<Heard>>,
  say: Arc<Mutex<HashMap<usize, mpsc::UnboundedSender<TunnelMessage>>>>,
  manner: Arc<Mutex<Manner>>,
}

impl Server {
  async fn start() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let (tx, heard) = mpsc::unbounded_channel();
    let say: Arc<Mutex<HashMap<usize, mpsc::UnboundedSender<TunnelMessage>>>> = Arc::default();
    let manner = Arc::new(Mutex::new(Manner::Welcomes));
    let (say_to, how) = (say.clone(), manner.clone());
    tokio::spawn(async move {
      let mut number = 0;
      while let Ok((stream, _)) = listener.accept().await {
        let refusal = match *how.lock().unwrap() {
          Manner::Welcomes => None,
          Manner::Refuses(status) => Some(status),
          Manner::RoomFor(n) => (say_to.lock().unwrap().len() >= n).then_some(503),
        };
        if let Some(status) = refusal {
          tokio::spawn(refuse(stream, status));
          continue;
        }
        let (say_tx, say_rx) = mpsc::unbounded_channel();
        say_to.lock().unwrap().insert(number, say_tx);
        tokio::spawn(converse(stream, number, tx.clone(), say_rx, say_to.clone()));
        number += 1;
      }
    });
    Server {
      url,
      heard,
      log: BTreeMap::new(),
      say,
      manner,
    }
  }

  fn turns(&self, manner: Manner) {
    *self.manner.lock().unwrap() = manner;
  }

  fn send(&self, connection: usize, message: TunnelMessage) {
    self.say.lock().unwrap()[&connection].send(message).unwrap();
  }

  /// Waits until `connection` has been heard saying something `wanted` says
  /// yes to, while the fleet is supervised. Things already heard count.
  async fn hears(
    &mut self,
    fleet: &mut Fleet,
    connection: usize,
    what: &str,
    wanted: impl Fn(&Heard) -> bool,
  ) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while !self.log.entry(connection).or_default().iter().any(&wanted) {
      tokio::select! {
        next = self.heard.recv() => {
          let (from, heard) = next.unwrap();
          self.log.entry(from).or_default().push(heard);
        }
        _ = fleet.handover_due() => fleet.settle(),
        _ = tokio::time::sleep_until(deadline) => {
          panic!("connection {connection} never: {what}\n{:#?}", self.log)
        }
      }
    }
  }

  /// Waits until `connection` declares exactly `services`.
  async fn hears_services(&mut self, fleet: &mut Fleet, connection: usize, services: &[&str]) {
    let wanted = Heard::Declares(services.iter().map(|s| s.to_string()).collect());
    let what = format!("declares {services:?}");
    self
      .hears(fleet, connection, &what, move |h| *h == wanted)
      .await;
  }

  /// Supervises the fleet for `time`, writing down what is heard.
  async fn passes(&mut self, fleet: &mut Fleet, time: Duration) {
    let until = tokio::time::Instant::now() + time;
    loop {
      tokio::select! {
        next = self.heard.recv() => {
          let (from, heard) = next.unwrap();
          self.log.entry(from).or_default().push(heard);
        }
        _ = fleet.handover_due() => fleet.settle(),
        _ = tokio::time::sleep_until(until) => return,
      }
    }
  }

  fn forget(&mut self) {
    self.log.clear();
  }

  fn heard_from(&self, connection: usize, what: &Heard) -> bool {
    self
      .log
      .get(&connection)
      .is_some_and(|log| log.contains(what))
  }

  /// Opens a WebSocket to `service` over `connection`.
  async fn opens_socket(&mut self, fleet: &mut Fleet, connection: usize, service: &str, id: &str) {
    self.send(
      connection,
      TunnelMessage::UpgradeRequest {
        service: Some(service.to_string()),
        id: id.to_string(),
        method: "GET".to_string(),
        uri: "/".to_string(),
        headers: vec![],
      },
    );
    let accepted = Heard::Says(format!("{id} accepted"));
    self
      .hears(fleet, connection, "accepts the socket", move |h| {
        *h == accepted
      })
      .await;
  }

  /// Says `text` on a socket and waits for the backend's echo of it.
  async fn echoes(&mut self, fleet: &mut Fleet, connection: usize, id: &str, text: &str) {
    self.send(
      connection,
      TunnelMessage::WsData {
        stream_id: id.to_string(),
        data: text.to_string(),
        is_text: true,
      },
    );
    let echo = Heard::Says(format!("{id}: {text}"));
    self
      .hears(fleet, connection, "echoes on the socket", move |h| {
        *h == echo
      })
      .await;
  }

  fn closes_socket(&self, connection: usize, id: &str) {
    self.send(
      connection,
      TunnelMessage::WsClose {
        stream_id: id.to_string(),
        code: 1000,
        reason: String::new(),
      },
    );
  }
}

async fn refuse(mut stream: TcpStream, status: u16) {
  let mut buf = [0u8; 2048];
  let _ = stream.read(&mut buf).await;
  let answer = format!("HTTP/1.1 {status} Refused\r\nContent-Length: 0\r\n\r\n");
  let _ = stream.write_all(answer.as_bytes()).await;
}

/// One connection's side of the conversation.
async fn converse(
  stream: TcpStream,
  number: usize,
  heard: mpsc::UnboundedSender<(usize, Heard)>,
  mut say: mpsc::UnboundedReceiver<TunnelMessage>,
  open: Arc<Mutex<HashMap<usize, mpsc::UnboundedSender<TunnelMessage>>>>,
) {
  let mut ws = crate::accept_paired(stream).await.unwrap();
  let _ = heard.send((number, Heard::Connected));
  loop {
    let text = tokio::select! {
      message = say.recv() => {
        let json = serde_json::to_string(&message.unwrap()).unwrap();
        ws.send(Message::Text(json.into())).await.unwrap();
        continue;
      }
      frame = ws.next() => match frame {
        Some(Ok(Message::Text(text))) => text,
        Some(Ok(Message::Close(_)) | Err(_)) | None => break,
        Some(Ok(_)) => continue,
      },
    };
    let said = match serde_json::from_str::<TunnelMessage>(&text) {
      Ok(TunnelMessage::Ping {
        services,
        timestamp,
        ..
      }) => {
        let pong = TunnelMessage::Pong {
          timestamp,
          version: None,
          protocol: None,
        };
        let json = serde_json::to_string(&pong).unwrap();
        let _ = ws.send(Message::Text(json.into())).await;
        Heard::Declares(
          services
            .iter()
            .map(|s| {
              format!(
                "{}@{}",
                s.service.as_deref().unwrap_or("-"),
                s.hostname_bind.as_deref().unwrap_or("-")
              )
            })
            .collect(),
        )
      }
      Ok(TunnelMessage::Draining {}) => Heard::Draining,
      Ok(TunnelMessage::UpgradeResponse { id, status, .. }) => Heard::Says(match status {
        101 => format!("{id} accepted"),
        status => format!("{id} refused {status}"),
      }),
      Ok(TunnelMessage::WsData {
        stream_id, data, ..
      }) => Heard::Says(format!("{stream_id}: {data}")),
      Ok(TunnelMessage::WsClose { stream_id, .. }) => Heard::Says(format!("{stream_id} closed")),
      Ok(TunnelMessage::Response { id, status, .. }) => {
        Heard::Says(format!("{id} answered {status}"))
      }
      _ => continue,
    };
    let _ = heard.send((number, said));
  }
  open.lock().unwrap().remove(&number);
  let _ = heard.send((number, Heard::Closed));
}

/// A backend that echoes every text frame of every WebSocket.
async fn echo_backend() -> String {
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let target = format!("http://{}", listener.local_addr().unwrap());
  tokio::spawn(async move {
    while let Ok((stream, _)) = listener.accept().await {
      tokio::spawn(async move {
        let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
          return;
        };
        while let Some(Ok(frame)) = ws.next().await {
          if frame.is_text() && ws.send(frame).await.is_err() {
            return;
          }
        }
      });
    }
  });
  target
}

/// The services of a file, sharing one connection.
fn sharing(url: &str, target: &str, names: &[&str]) -> Vec<ServiceSpec> {
  names
    .iter()
    .enumerate()
    .map(|(i, name)| {
      let mut spec = test_spec(url, target);
      spec.name = Some(name.to_string());
      spec.hostnames = vec![name.to_string()];
      spec.client_id = format!("test-client-{i}");
      spec.multiplex_group = Some(0);
      spec
    })
    .collect()
}

fn applied(added: &[&str], changed: &[&str], removed: &[&str]) -> Applied {
  let owned = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
  Applied {
    added: owned(added),
    changed: owned(changed),
    removed: owned(removed),
  }
}

#[tokio::test]
async fn a_file_that_says_the_same_thing_touches_nothing() {
  let mut server = Server::start().await;
  let mut fleet = Fleet::new(test_shared());
  let specs = sharing(&server.url, "http://127.0.0.1:9", &["web", "api"]);
  assert_eq!(
    fleet.apply(specs.clone(), None),
    applied(&["web", "api"], &[], &[])
  );
  server
    .hears_services(&mut fleet, 0, &["web@web", "api@api"])
    .await;
  // The heartbeats that follow a change are over.
  server.passes(&mut fleet, Duration::from_millis(1500)).await;
  server.forget();

  // A comment was edited, or the services were written in another order.
  let reordered = vec![specs[1].clone(), specs[0].clone()];
  for same in [specs, reordered] {
    let said = fleet.apply(same, None);
    assert_eq!(said, Applied::default());
    assert_eq!(said.to_string(), "no service changed");
  }
  assert!(fleet.is_settled());
  server.passes(&mut fleet, Duration::from_millis(500)).await;
  assert!(server.log.is_empty(), "{:?}", server.log);
}

#[tokio::test]
async fn an_open_socket_lives_through_every_edit_around_it() {
  let mut server = Server::start().await;
  let backend = echo_backend().await;
  let mut fleet = Fleet::new(test_shared());
  let mut specs = sharing(&server.url, &backend, &["game", "admin"]);
  fleet.apply(specs.clone(), None);
  server
    .hears_services(&mut fleet, 0, &["game@game", "admin@admin"])
    .await;
  server.opens_socket(&mut fleet, 0, "game", "ws").await;
  server.echoes(&mut fleet, 0, "ws", "one").await;

  // A service is added, at the top of the file.
  let mut shop = sharing(&server.url, &backend, &["shop"]);
  shop.append(&mut specs.clone());
  assert_eq!(
    fleet.apply(shop.clone(), None),
    applied(&["shop"], &[], &[])
  );
  // At the end of the list the server is told, so a frame that names no
  // service means the same one as before.
  server
    .hears_services(&mut fleet, 0, &["game@game", "admin@admin", "shop@shop"])
    .await;
  server.echoes(&mut fleet, 0, "ws", "two").await;

  // Another one changes.
  shop[2].hostnames = vec!["back-office".to_string()];
  assert_eq!(
    fleet.apply(shop.clone(), None),
    applied(&[], &["admin"], &[])
  );
  server
    .hears_services(
      &mut fleet,
      0,
      &["game@game", "admin@back-office", "shop@shop"],
    )
    .await;

  // The socket's own service changes: its backend moves. What is open stays
  // where it was opened, and what is new goes to the new address.
  shop[1].target = "http://127.0.0.1:9".to_string();
  assert_eq!(
    fleet.apply(shop.clone(), None),
    applied(&[], &["game"], &[])
  );
  server.passes(&mut fleet, Duration::from_millis(300)).await;
  server.echoes(&mut fleet, 0, "ws", "three").await;
  server.send(
    0,
    TunnelMessage::UpgradeRequest {
      service: Some("game".to_string()),
      id: "late".to_string(),
      method: "GET".to_string(),
      uri: "/".to_string(),
      headers: vec![],
    },
  );
  server
    .hears(&mut fleet, 0, "refuses at the new address", |h| {
      *h == Heard::Says("late refused 502".to_string())
    })
    .await;

  // And the others go.
  specs[0] = shop[1].clone();
  specs.truncate(1);
  let mut left = specs;
  left[0].multiplex_group = Some(0);
  assert_eq!(
    fleet.apply(left, None),
    applied(&[], &[], &["admin", "shop"])
  );
  server.hears_services(&mut fleet, 0, &["game@game"]).await;
  server.echoes(&mut fleet, 0, "ws", "four").await;

  assert_eq!(server.log.len(), 1, "it was one connection all along");
  assert!(!server.heard_from(0, &Heard::Draining));
}

#[tokio::test]
async fn a_removed_service_finishes_for_as_long_as_the_file_says() {
  let mut server = Server::start().await;
  let backend = echo_backend().await;
  let mut fleet = Fleet::new(test_shared());
  let specs = sharing(&server.url, &backend, &["game", "admin"]);
  fleet.apply(specs.clone(), None);
  server
    .hears_services(&mut fleet, 0, &["game@game", "admin@admin"])
    .await;
  server.opens_socket(&mut fleet, 0, "game", "going").await;
  server.opens_socket(&mut fleet, 0, "admin", "staying").await;

  let drain = Some(Duration::from_millis(600));
  fleet.apply(specs[1..].to_vec(), drain);
  server.hears_services(&mut fleet, 0, &["admin@admin"]).await;
  server.echoes(&mut fleet, 0, "going", "still here").await;
  server
    .hears(&mut fleet, 0, "ends the socket", |h| {
      *h == Heard::Says("going closed".to_string())
    })
    .await;
  server.echoes(&mut fleet, 0, "staying", "me too").await;
  assert!(!server.heard_from(0, &Heard::Says("staying closed".to_string())));
}

#[tokio::test]
async fn a_service_put_back_in_time_keeps_its_sockets() {
  // A line deleted by mistake, or a file read while an editor was halfway
  // through writing it.
  let mut server = Server::start().await;
  let backend = echo_backend().await;
  let mut fleet = Fleet::new(test_shared());
  let specs = sharing(&server.url, &backend, &["game", "admin"]);
  fleet.apply(specs.clone(), None);
  server
    .hears_services(&mut fleet, 0, &["game@game", "admin@admin"])
    .await;
  server.opens_socket(&mut fleet, 0, "game", "ws").await;

  let drain = Some(Duration::from_millis(500));
  fleet.apply(specs[1..].to_vec(), drain);
  server.hears_services(&mut fleet, 0, &["admin@admin"]).await;
  fleet.apply(specs, drain);
  server
    .hears_services(&mut fleet, 0, &["admin@admin", "game@game"])
    .await;
  server.passes(&mut fleet, Duration::from_millis(900)).await;
  server.echoes(&mut fleet, 0, "ws", "still here").await;
}

#[tokio::test]
async fn a_connection_that_has_to_be_replaced_stays_for_its_sockets() {
  let mut server = Server::start().await;
  let backend = echo_backend().await;
  let mut fleet = Fleet::new(test_shared());
  let mut specs = sharing(&server.url, &backend, &["game", "admin"]);
  fleet.apply(specs.clone(), None);
  server
    .hears_services(&mut fleet, 0, &["game@game", "admin@admin"])
    .await;
  server.opens_socket(&mut fleet, 0, "game", "ws").await;

  for spec in &mut specs {
    spec.token = "apr_rotated".to_string();
  }
  fleet.apply(specs, None);
  assert!(
    !fleet.is_settled(),
    "the old one serves until the new one is up"
  );
  server
    .hears_services(&mut fleet, 1, &["game@game", "admin@admin"])
    .await;
  server
    .hears(&mut fleet, 0, "takes nothing new", |h| {
      *h == Heard::Draining
    })
    .await;
  assert!(fleet.is_settled());
  // Longer than a round trip, and then the visitor is done.
  server.passes(&mut fleet, Duration::from_millis(400)).await;
  server.echoes(&mut fleet, 0, "ws", "still here").await;
  assert!(!server.heard_from(0, &Heard::Closed));
  server.closes_socket(0, "ws");
  server
    .hears(&mut fleet, 0, "closes", |h| *h == Heard::Closed)
    .await;
  assert!(!server.heard_from(1, &Heard::Draining));
}

#[tokio::test]
async fn a_connection_staying_for_its_sockets_says_what_the_file_says() {
  // It may stay for hours, and the file may be edited again meanwhile. Two
  // connections of one client declaring one route differently is a
  // disagreement, and the one that serves would lose it.
  let mut server = Server::start().await;
  let backend = echo_backend().await;
  let mut fleet = Fleet::new(test_shared());
  let mut specs = sharing(&server.url, &backend, &["game", "admin"]);
  fleet.apply(specs.clone(), None);
  server
    .hears_services(&mut fleet, 0, &["game@game", "admin@admin"])
    .await;
  server.opens_socket(&mut fleet, 0, "game", "ws").await;
  for spec in &mut specs {
    spec.token = "apr_rotated".to_string();
  }
  fleet.apply(specs.clone(), None);
  server
    .hears(&mut fleet, 0, "takes nothing new", |h| {
      *h == Heard::Draining
    })
    .await;

  specs[1].hostnames = vec!["back-office".to_string()];
  fleet.apply(specs.clone(), None);
  for connection in [1, 0] {
    server
      .hears_services(&mut fleet, connection, &["game@game", "admin@back-office"])
      .await;
  }
  // The last of its services goes, and it still has to declare something.
  specs.truncate(1);
  specs[0].name = Some("other".to_string());
  fleet.apply(specs, Some(Duration::from_secs(30)));
  server.hears_services(&mut fleet, 1, &["other@game"]).await;
  server.echoes(&mut fleet, 0, "ws", "still here").await;
}

#[tokio::test]
async fn a_written_drain_bounds_a_replaced_connection_too() {
  let mut server = Server::start().await;
  let backend = echo_backend().await;
  let mut fleet = Fleet::new(test_shared());
  let mut specs = sharing(&server.url, &backend, &["game", "admin"]);
  for spec in &mut specs {
    spec.reload_drain = Some(Duration::from_millis(300));
  }
  fleet.apply(specs.clone(), specs[0].reload_drain);
  server
    .hears_services(&mut fleet, 0, &["game@game", "admin@admin"])
    .await;
  server.opens_socket(&mut fleet, 0, "game", "ws").await;
  for spec in &mut specs {
    spec.token = "apr_rotated".to_string();
  }
  fleet.apply(specs.clone(), specs[0].reload_drain);
  server
    .hears(&mut fleet, 0, "closes with a socket open", |h| {
      *h == Heard::Closed
    })
    .await;
}

#[tokio::test]
async fn a_configuration_the_server_refuses_leaves_the_previous_one_serving() {
  let mut server = Server::start().await;
  let mut fleet = Fleet::new(test_shared());
  let specs = sharing(&server.url, "http://127.0.0.1:9", &["web", "api"]);
  fleet.apply(specs.clone(), None);
  server
    .hears_services(&mut fleet, 0, &["web@web", "api@api"])
    .await;

  server.turns(Manner::Refuses(401));
  let mut typo = specs.clone();
  for spec in &mut typo {
    spec.token = "apr_typo".to_string();
  }
  fleet.apply(typo, None);
  // Past the point where the old one used to be closed regardless.
  fleet.check_at = Instant::now() + Duration::from_millis(300);
  server.passes(&mut fleet, Duration::from_millis(1500)).await;
  assert!(!fleet.is_settled());
  assert!(!server.heard_from(0, &Heard::Draining));
  assert!(!server.heard_from(0, &Heard::Closed));

  // The typo is taken back: nothing happened.
  server.forget();
  assert_eq!(fleet.apply(specs, None), Applied::default());
  assert!(fleet.is_settled());
  server.turns(Manner::Welcomes);
  server.passes(&mut fleet, Duration::from_millis(1500)).await;
  assert!(!server.heard_from(0, &Heard::Draining));
  assert!(!server.log.contains_key(&1), "{:?}", server.log);
}

#[tokio::test]
async fn a_service_the_server_refuses_does_not_take_the_others_along() {
  // It needs a module the server does not run. Asked for on the shared
  // connection, that would refuse all of them.
  let mut server = Server::start().await;
  let mut fleet = Fleet::new(test_shared());
  let mut specs = sharing(&server.url, "http://127.0.0.1:9", &["web", "api", "hooks"]);
  let hooks = specs.pop().unwrap();
  fleet.apply(specs.clone(), None);
  server
    .hears_services(&mut fleet, 0, &["web@web", "api@api"])
    .await;
  server.turns(Manner::Refuses(424));
  specs.push(ServiceSpec {
    requires: vec!["inbox".to_string()],
    ..hooks
  });
  fleet.apply(specs, None);
  // Nobody is waiting to be replaced by it, so there is nothing to hand over.
  assert!(fleet.is_settled());
  server.passes(&mut fleet, Duration::from_millis(500)).await;
  assert!(!server.heard_from(0, &Heard::Draining));

  server.turns(Manner::Welcomes);
  server.hears_services(&mut fleet, 1, &["hooks@hooks"]).await;
  assert!(!server.heard_from(0, &Heard::Draining));
}

#[tokio::test]
async fn a_change_the_server_would_not_take_back_moves_that_service_alone() {
  let mut server = Server::start().await;
  let backend = echo_backend().await;
  let mut fleet = Fleet::new(test_shared());
  let mut specs = sharing(&server.url, &backend, &["game", "admin"]);
  specs[1].path = Some("/admin".to_string());
  fleet.apply(specs.clone(), None);
  server
    .hears_services(&mut fleet, 0, &["game@game", "admin@admin"])
    .await;
  server.opens_socket(&mut fleet, 0, "admin", "ws").await;
  server.passes(&mut fleet, Duration::from_millis(1500)).await;
  server.forget();

  specs[1].path = None;
  fleet.apply(specs, None);
  server.hears_services(&mut fleet, 1, &["admin@admin"]).await;
  // Only then is it withdrawn where it was, with its socket still open there.
  server.hears_services(&mut fleet, 0, &["game@game"]).await;
  server.echoes(&mut fleet, 0, "ws", "still here").await;
  assert!(!server.heard_from(0, &Heard::Draining));
  assert!(fleet.is_settled());
}

#[tokio::test]
async fn with_no_room_for_two_the_old_connection_leaves_when_it_is_quiet() {
  let mut server = Server::start().await;
  let backend = echo_backend().await;
  let mut fleet = Fleet::new(test_shared());
  let mut specs = sharing(&server.url, &backend, &["game", "admin"]);
  fleet.apply(specs.clone(), None);
  server
    .hears_services(&mut fleet, 0, &["game@game", "admin@admin"])
    .await;
  server.opens_socket(&mut fleet, 0, "game", "ws").await;

  server.turns(Manner::RoomFor(1));
  for spec in &mut specs {
    spec.token = "apr_rotated".to_string();
  }
  fleet.apply(specs, None);
  fleet.check_at = Instant::now() + Duration::from_millis(500);
  server.passes(&mut fleet, Duration::from_millis(1200)).await;
  // Asked to go, and not going while somebody is on it.
  server.echoes(&mut fleet, 0, "ws", "still here").await;
  assert!(!server.heard_from(0, &Heard::Draining));

  server.closes_socket(0, "ws");
  server
    .hears(&mut fleet, 0, "makes room", |h| *h == Heard::Closed)
    .await;
  server
    .hears_services(&mut fleet, 1, &["game@game", "admin@admin"])
    .await;
}

#[tokio::test]
async fn a_second_service_makes_the_first_share_without_losing_its_socket() {
  // One service has a pool of its own and two share a connection, so the
  // first one's connection is replaced by an edit that never mentioned it.
  let mut server = Server::start().await;
  let backend = echo_backend().await;
  let mut fleet = Fleet::new(test_shared());
  let both = sharing(&server.url, &backend, &["game", "admin"]);
  let mut lone = both[0].clone();
  lone.multiplex_group = None;
  lone.client_id = "test-client".to_string();
  lone.connections = 4;
  fleet.apply(vec![lone], None);
  server.hears_services(&mut fleet, 0, &["game@game"]).await;
  server.opens_socket(&mut fleet, 0, "game", "ws").await;

  fleet.apply(both, None);
  server
    .hears_services(&mut fleet, 1, &["game@game", "admin@admin"])
    .await;
  server
    .hears(&mut fleet, 0, "takes nothing new", |h| {
      *h == Heard::Draining
    })
    .await;
  server.echoes(&mut fleet, 0, "ws", "still here").await;
  server.closes_socket(0, "ws");
  server
    .hears(&mut fleet, 0, "closes", |h| *h == Heard::Closed)
    .await;
}

#[tokio::test]
async fn a_bandwidth_is_settled_over_the_services_that_do_share() {
  // Two services paced on one connection announce its sum. One that has to
  // open a connection of its own is no part of that sum any more, and the
  // others are no part of its.
  let server = Server::start().await;
  let mut fleet = Fleet::new(test_shared());
  let mut specs = sharing(&server.url, "http://127.0.0.1:9", &["web", "api"]);
  for (spec, rate) in specs.iter_mut().zip([1_000, 2_000]) {
    spec.bandwidth_bps = Some(rate);
  }
  specs[1].path = Some("/api".to_string());
  let announced = |fleet: &Fleet| -> Vec<Option<u64>> {
    ["web", "api"]
      .iter()
      .map(|n| {
        fleet
          .successor(&Some(n.to_string()))
          .unwrap()
          .spec
          .bandwidth_bps
      })
      .collect()
  };
  fleet.apply(specs.clone(), None);
  assert_eq!(announced(&fleet), [Some(3_000), Some(3_000)]);
  specs[1].path = None;
  fleet.apply(specs, None);
  assert_eq!(announced(&fleet), [Some(1_000), Some(2_000)]);
}

#[tokio::test]
async fn a_new_connection_does_not_take_the_id_of_one_that_stays() {
  let server = Server::start().await;
  let mut fleet = Fleet::new(test_shared());
  let specs = sharing(&server.url, "http://127.0.0.1:9", &["web", "api"]);
  fleet.apply(specs.clone(), None);
  // `hooks` is written first now, so its position gives it the id `web` had.
  let mut hooks = sharing(&server.url, "http://127.0.0.1:9", &["hooks"]);
  hooks[0].requires = vec!["inbox".to_string()];
  let mut all = hooks;
  all.extend(specs);
  fleet.apply(all, None);
  let ids: Vec<&str> = fleet
    .units
    .iter()
    .map(|u| u.start.link.client_id.as_str())
    .collect();
  assert_eq!(ids, ["test-client-0", "test-client-1"]);
}

#[tokio::test]
async fn the_clock_on_a_removed_tunnel_stops_when_it_comes_back() {
  let mut lineages = Lineages::default();
  let mut with = test_spec("ws://127.0.0.1:9/", "http://127.0.0.1:9");
  with.tunnels = vec![crate::tests::tcp_tunnel("db:5432")];
  let without = test_spec("ws://127.0.0.1:9/", "http://127.0.0.1:9");
  let drain = Some(Duration::from_millis(150));

  lineages.follow(std::slice::from_ref(&with), drain);
  let first = lineages.of(&with).for_target(Some("db:5432"));
  lineages.follow(std::slice::from_ref(&without), drain);
  lineages.follow(std::slice::from_ref(&with), drain);
  tokio::time::sleep(Duration::from_millis(400)).await;
  assert!(!first.has_fired(), "it was put back in time");

  lineages.follow(std::slice::from_ref(&without), drain);
  tokio::time::timeout(Duration::from_secs(2), first.fired())
    .await
    .expect("its time is over");
  // The service that declared it goes on, and so does a tunnel of the same
  // address written later.
  lineages.follow(std::slice::from_ref(&with), drain);
  let again = lineages.of(&with);
  assert!(!again.service.has_fired());
  assert!(!again.for_target(Some("db:5432")).has_fired());
}

/// Asks for a WebSocket to `service` over `connection`.
fn asks_for_socket(server: &Server, connection: usize, service: &str, id: &str) {
  server.send(
    connection,
    TunnelMessage::UpgradeRequest {
      service: Some(service.to_string()),
      id: id.to_string(),
      method: "GET".to_string(),
      uri: "/".to_string(),
      headers: vec![],
    },
  );
}

fn says(text: &str) -> impl Fn(&Heard) -> bool {
  let wanted = Heard::Says(text.to_string());
  move |h| *h == wanted
}

#[tokio::test]
async fn a_websocket_limit_counts_the_service_through_every_edit() {
  let mut server = Server::start().await;
  let backend = echo_backend().await;
  let mut fleet = Fleet::new(test_shared());
  let mut specs = sharing(&server.url, &backend, &["game", "admin"]);
  fleet.apply(specs.clone(), None);
  server
    .hears_services(&mut fleet, 0, &["game@game", "admin@admin"])
    .await;
  server.opens_socket(&mut fleet, 0, "game", "one").await;

  // The limit is written with a socket already open, which it counts.
  specs[0].max_websockets = Some(2);
  fleet.apply(specs.clone(), None);
  server.passes(&mut fleet, Duration::from_millis(100)).await;
  server.opens_socket(&mut fleet, 0, "game", "two").await;
  asks_for_socket(&server, 0, "game", "three");
  server
    .hears(
      &mut fleet,
      0,
      "refuses the third",
      says("three refused 503"),
    )
    .await;
  // The service beside it has no limit, and the open ones go on.
  server.opens_socket(&mut fleet, 0, "admin", "other").await;
  server.echoes(&mut fleet, 0, "one", "still here").await;

  // On a connection of its own the count starts where it was: the sockets on
  // the old connection are the same service's.
  for spec in &mut specs {
    spec.token = "apr_rotated".to_string();
  }
  fleet.apply(specs, None);
  server
    .hears(&mut fleet, 0, "takes nothing new", |h| {
      *h == Heard::Draining
    })
    .await;
  asks_for_socket(&server, 1, "game", "four");
  server
    .hears(
      &mut fleet,
      1,
      "refuses it here too",
      says("four refused 503"),
    )
    .await;
  server.closes_socket(0, "one");
  server.passes(&mut fleet, Duration::from_millis(300)).await;
  server.opens_socket(&mut fleet, 1, "game", "five").await;
}
