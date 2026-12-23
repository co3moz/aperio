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

#[test]
fn a_missing_client_is_said_on_the_card() {
  let dir = std::env::temp_dir().join(format!("aperio-engine-{}", std::process::id()));
  let server = Server {
    url: "https://aperio.example.com".into(),
    token: "secret".into(),
  };
  for job in [Job::Share, Job::Offer, Job::Use] {
    let client = dir.join("no-such-client");
    let engine = Engine::new(
      job,
      client,
      dir.clone(),
      Log::new(dir.join("log.txt")),
      Box::new(|_| {}),
    );
    let plan = Plan {
      server: server.clone(),
      yaml: String::new(),
      names: vec!["shop".into()],
    };
    assert_eq!(engine.check(&plan).unwrap_err().0, "client_broken");
    engine.apply(Some(plan)).unwrap();
    let board = engine.board();
    assert!(
      matches!(&board.items["shop"], Status::Problem { reason, .. } if reason == "client_broken"),
      "{board:?}"
    );
    assert!(dir.join(job.config()).exists());
    assert_eq!(engine.try_server(&server).unwrap_err().0, "client_broken");
    let listed = engine.shared_by_others(&server);
    assert_eq!(listed.unwrap_err().0, "client_broken");
  }
  std::fs::remove_dir_all(&dir).unwrap();
}
