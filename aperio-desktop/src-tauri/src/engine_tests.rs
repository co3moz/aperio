//! Running the client: what is read out of its last words, and what a card
//! says when there is no client to run. The rest needs the real one and is
//! tried with it.

use super::*;
use crate::settings::{Service, Source, Visitors};
use crate::status::Status;

#[test]
fn the_reason_a_client_ended_is_its_last_error() {
  let log = [
    r#"{"level":"INFO","message":"Starting"}"#,
    r#"{"level":"ERROR","message":"first"}"#,
    "not json",
    r#"{"level":"ERROR","message":"last"}"#,
    r#"{"level":"INFO","message":"bye"}"#,
  ];
  assert_eq!(last_error(log.iter().map(|l| l.to_string())), "last");
  assert_eq!(last_error(std::iter::empty()), "");
}

#[test]
fn a_missing_client_is_said_on_the_card() {
  let dir = std::env::temp_dir().join(format!("aperio-engine-{}", std::process::id()));
  let engine = Engine::new(dir.join("no-such-client"), dir.clone(), Box::new(|_| {}));
  let settings = Settings {
    server: Some(Server {
      url: "https://aperio.example.com".into(),
      token: "secret".into(),
    }),
    services: vec![Service {
      id: "shop".into(),
      title: "Shop".into(),
      source: Source::Port { port: 3000 },
      hostname: None,
      visitors: Visitors::Members,
      on: true,
    }],
  };
  engine.apply(&settings).unwrap();
  let board = engine.board();
  assert!(
    matches!(&board.services["shop"], Status::Problem { reason, .. } if reason == "client_broken"),
    "{board:?}"
  );
  let (reason, _) = engine
    .try_server(settings.server.as_ref().unwrap())
    .unwrap_err();
  assert_eq!(reason, "client_broken");
  std::fs::remove_dir_all(&dir).unwrap();
}
