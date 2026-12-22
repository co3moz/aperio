//! What a connection asks the server for when it opens, when a backend's
//! verdict may be carried over, and which of a server's refusals mean that the
//! connection already there is in the way.

use super::*;
use crate::service::tests::test_spec;

fn spec_requiring(requires: &[&str]) -> ServiceSpec {
  let mut spec = test_spec("ws://127.0.0.1:9/", "http://127.0.0.1:9");
  spec.requires = requires.iter().map(|r| r.to_string()).collect();
  spec
}

#[test]
fn a_module_one_service_needs_is_needed_by_the_connection() {
  let (a, b) = (
    spec_requiring(&["waf?optional", "edge"]),
    spec_requiring(&["waf", "edge?optional", "inbox?optional"]),
  );
  assert_eq!(
    Link::of(&[&a, &b]).requires,
    ["waf", "edge", "inbox?optional"]
  );
}

#[test]
fn a_verdict_is_carried_over_only_for_the_same_backend_asked_the_same_way() {
  let mut spec = test_spec("ws://127.0.0.1:9/", "http://127.0.0.1:9");
  spec.target_health = Some("/health".to_string());
  let probe = Probe::new(&spec);

  let mut renamed = spec.clone();
  renamed.custom_name = Some("Shop".to_string());
  renamed.timeout_secs = 90;
  assert!(probe.serves(&renamed));

  let mut moved = spec.clone();
  moved.target = "http://127.0.0.1:10".to_string();
  assert!(!probe.serves(&moved));
  let mut stricter = spec;
  stricter.health_threshold = 5;
  assert!(!probe.serves(&stricter));
}

#[tokio::test]
async fn an_end_signal_reaches_those_who_came_before_and_after() {
  let lineage = Lineage {
    service: EndSignal::default(),
    tunnels: vec![("db:5432".to_string(), EndSignal::default())],
    sockets: Sockets::default(),
  };
  let early = lineage.for_target(Some("db:5432"));
  let waiting = tokio::spawn(async move { early.fired().await });
  tokio::task::yield_now().await;
  lineage.tunnels[0].1.fire();
  tokio::time::timeout(Duration::from_secs(2), waiting)
    .await
    .expect("woken by the signal")
    .unwrap();
  lineage.for_target(Some("db:5432")).fired().await;
  // The service it was declared by has not ended with it, and is what a
  // stream that names no tunnel belongs to.
  assert!(!lineage.for_target(None).has_fired());
  assert!(!lineage.for_target(Some("elsewhere:1")).has_fired());
}

#[test]
fn only_a_refusal_for_want_of_room_goes_away_with_the_connection_in_the_way() {
  let progress = Progress::default();
  assert!(!progress.needs_room(true));
  // Closed on hearing what it carries: the ceiling, if it is reached, and
  // otherwise anything at all.
  progress.closed_unanswered();
  assert!(progress.needs_room(true));
  assert!(!progress.needs_room(false));
  progress.found_it_full();
  assert!(progress.needs_room(false));
  progress.welcomed();
  assert!(!progress.needs_room(true));
}
