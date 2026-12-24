//! What is on and has nothing behind it, and when a public port is asked for.

use super::*;
use crate::settings::tests::{connected, offer, service};

#[test]
fn what_is_shared_without_its_program_is_asleep() {
  let mut account = connected();
  let at = |port: u16| Service {
    source: Source::Port { port },
    ..service("a")
  };
  let printer = Source::Address {
    url: "http://192.168.1.20".into(),
  };
  for one in [
    at(1),
    at(2),
    Service { on: false, ..at(2) },
    Service {
      source: printer,
      ..at(0)
    },
  ] {
    account.save_service(one).unwrap();
  }
  let game = |target: &str, protocol: Protocol| Offer {
    protocol,
    ..offer("game", target)
  };
  let mut offers = Vec::new();
  for one in [
    game("localhost:1", Protocol::Tcp),
    game("localhost:1", Protocol::Udp),
    game("127.0.0.1:3", Protocol::Udp),
    game("127.0.0.1:3", Protocol::Both),
    game("192.168.1.20:3", Protocol::Tcp),
  ] {
    offers.push(account.save_offer(one).unwrap());
  }
  let listening = Listening::at(&[(1, false), (3, true)]);
  let expected: BTreeSet<String> = ["a_2".to_string(), offers[1].clone()].into();
  assert_eq!(asleep(&account, &listening), expected);
}

/// With no client there is nothing up, and nobody to ask.
fn session(name: &str) -> (Session, std::path::PathBuf) {
  let dir = std::env::temp_dir().join(format!("aperio-session-{name}-{}", std::process::id()));
  let place = Place {
    program: dir.join("no-such-client"),
    dir: dir.clone(),
    home: dir.join("client"),
    log: crate::log::Log::new(dir.join("log.txt")),
    name: "test".into(),
  };
  (Session::new(place, Arc::new(|_| {})), dir)
}

#[test]
fn a_port_is_asked_for_once_unless_something_is_different() {
  let (session, dir) = session("ports");
  let wanted = Public {
    port: Some(20000),
    host: None,
  };
  assert!(session.is_due("game", &wanted));
  let ask = |answer, at| Asked {
    wanted: wanted.clone(),
    answer,
    at,
  };
  let open = Ok(OpenPort {
    host: "a".into(),
    port: 20000,
  });
  let put = |asked| lock(&session.ports).insert("game".into(), asked);
  put(ask(open, Instant::now()));
  assert!(!session.is_due("game", &wanted));
  let moved = Public {
    port: Some(20001),
    host: None,
  };
  assert!(session.is_due("game", &moved));

  // A refusal is not for ever: somebody may allow it on the server.
  let no = || Err(("expose_forbidden".to_string(), String::new()));
  put(ask(no(), Instant::now()));
  assert!(!session.is_due("game", &wanted));
  if let Some(before) = Instant::now().checked_sub(ASK_AGAIN_AFTER) {
    put(ask(no(), before));
    assert!(session.is_due("game", &wanted));
  }
  let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_port_waits_for_its_connection_and_a_closed_one_for_the_server() {
  let (session, dir) = session("waits");
  let mut account = connected();
  let game = Offer {
    public: Some(Public::default()),
    ..offer("game", "localhost:1")
  };
  account.save_offer(game).unwrap();
  // One that is gone from here, and cannot be closed without a client.
  account.open_ports = vec!["old".into()];
  assert_eq!(session.keep_ports(&account), []);
  let view = serde_json::to_value(session.view(account)).unwrap();
  assert_eq!(view["offers"][0]["port"]["state"], "opening");
  let _ = std::fs::remove_dir_all(dir);
}
