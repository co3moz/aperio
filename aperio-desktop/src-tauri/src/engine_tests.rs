//! Running the client: what is read out of its last words, and what a card
//! says when there is no client to run. The rest needs the real one and is
//! tried with it.

use super::*;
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

fn place(dir: &Path) -> Place {
  Place {
    client: dir.join("no-such-client"),
    dir: dir.to_path_buf(),
    home: dir.join("client"),
    log: Log::new(dir.join("log.txt")),
    name: "test".into(),
  }
}

fn plan() -> Plan {
  Plan {
    server: Server {
      url: "https://aperio.example.com".into(),
      token: "secret".into(),
      proxy: None,
    },
    yaml: String::new(),
    names: vec!["shop".into()],
  }
}

#[test]
fn a_missing_client_is_said_on_the_card() {
  let dir = std::env::temp_dir().join(format!("aperio-engine-{}", std::process::id()));
  let server = plan().server;
  for job in [Job::Share, Job::Offer, Job::Use] {
    let engine = Engine::new(job, place(&dir), Box::new(|_| {}));
    assert_eq!(engine.check(&plan()).unwrap_err().0, "client_broken");
    engine.apply(Some(plan())).unwrap();
    let board = engine.board();
    assert!(
      matches!(&board.items["shop"], Status::Problem { reason, .. } if reason == "client_broken"),
      "{board:?}"
    );
    assert!(dir.join(job.config()).exists());
    let answers = [
      engine.try_server(&server).unwrap_err(),
      engine.shared_by_others(&server).unwrap_err(),
      engine.close_port(&server, "game").unwrap_err(),
    ];
    assert!(answers.iter().all(|(reason, _)| reason == "client_broken"));
    // There is nobody to ask, and no waiting for them.
    assert!(engine.requests().is_null());
  }
  std::fs::remove_dir_all(&dir).unwrap();
}

/// A client can be held back for half a minute as it is started. The window
/// is drawn from this, and stood still for as long.
#[test]
fn how_things_are_is_read_while_a_client_is_starting() {
  let dir = std::env::temp_dir().join(format!("aperio-engine-busy-{}", std::process::id()));
  let engine = Engine::new(Job::Share, place(&dir), Box::new(|_| {}));
  let starting = engine.0.state();
  let other = engine.clone();
  let (tx, rx) = std::sync::mpsc::channel();
  std::thread::spawn(move || tx.send(other.board()));
  assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
  drop(starting);
}

#[test]
fn the_last_requests_are_for_whoever_asked_and_change_no_card() {
  let dir = std::env::temp_dir().join(format!("aperio-engine-asked-{}", std::process::id()));
  let engine = Engine::new(Job::Share, place(&dir), Box::new(|_| {}));
  assert!(!engine.0.is_requests(r#"{"event":"up","service":"shop"}"#));
  assert!(
    engine
      .0
      .is_requests(r#"{"event":"requests","requests":[{"id":1}]}"#)
  );
  assert_eq!(engine.requests()[0]["id"], 1);
}
