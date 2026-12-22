//! How a frame finds its service on a connection whose services change, and
//! what a changed service takes over from the version before it.

use super::*;
use crate::service::tests::{members_of, test_shared, test_spec};

fn named(name: &str) -> ServiceSpec {
  let mut spec = test_spec("ws://127.0.0.1:9/", "http://127.0.0.1:9");
  spec.name = Some(name.to_string());
  spec
}

fn carrier(gate_methods: &str) -> Carrier {
  Carrier {
    tunnel_tx: mpsc::channel(8).0,
    pauses: Default::default(),
    gate_methods: Some(gate_methods.to_string()),
  }
}

fn found<'a>(set: &'a CarriedSet, name: Option<&str>) -> &'a str {
  set
    .named(&name.map(str::to_string))
    .and_then(|c| c.runtime.spec.name.as_deref())
    .unwrap_or("nothing")
}

fn names(set: &CarriedSet) -> Vec<&str> {
  set
    .announced()
    .filter_map(|c| c.runtime.spec.name.as_deref())
    .collect()
}

#[test]
fn a_named_dispatch_finds_its_own_service_and_an_unknown_one_falls_back() {
  let mut runtimes = Runtimes::default();
  let set = carrier("").carry(
    &CarriedSet::default(),
    runtimes.follow(&members_of(vec![named("web"), named("api")])),
  );
  assert_eq!(found(&set, Some("web")), "web");
  assert_eq!(found(&set, Some("api")), "api");
  // A name this connection never carried, and a frame that names none: both
  // fall back rather than dropping work the server has committed to.
  assert_eq!(found(&set, Some("gone")), "web");
  assert_eq!(found(&set, None), "web");
}

#[test]
fn a_withheld_service_is_neither_declared_nor_dispatched_to() {
  // `web` has a gate this server does not take, so a frame naming it, and a
  // frame naming nothing, must land on a service this connection does offer
  // rather than on the backend it deliberately held back.
  let mut web = named("web");
  web.visitor_auth_policy =
    Some(serde_yaml::from_str("{method: bearer, secret: \"0123456789abcdef-secret\"}").unwrap());
  let set = carrier("none,basic").carry(
    &CarriedSet::default(),
    Runtimes::default().follow(&members_of(vec![web, named("api")])),
  );
  assert_eq!(names(&set), ["api"]);
  assert_eq!(found(&set, Some("web")), "api");
  assert_eq!(found(&set, None), "api");
}

#[test]
fn work_for_a_service_that_was_just_withdrawn_still_reaches_it() {
  // The server sends a service requests until it has read the heartbeat that
  // leaves it out. They are that service's, and handing them to whichever is
  // left would answer one site's visitor from another's backend.
  let carrier = carrier("");
  let mut runtimes = Runtimes::default();
  let members = members_of(vec![named("web"), named("api")]);
  let before = carrier.carry(&CarriedSet::default(), runtimes.follow(&members));
  let after = carrier.carry(&before, runtimes.follow(&members[1..]));
  assert_eq!(names(&after), ["api"]);
  assert_eq!(found(&after, Some("web")), "web");
  // And it is current again when it comes back.
  let back = carrier.carry(&after, runtimes.follow(&members));
  assert_eq!(names(&back), ["web", "api"]);
  assert!(back.withdrawn.is_empty());
}

#[test]
fn an_unchanged_service_is_the_same_value_and_a_changed_one_keeps_its_limit() {
  let carrier = carrier("");
  let mut runtimes = Runtimes::default();
  let mut web = named("web");
  web.max_concurrent = Some(4);
  let first = members_of(vec![web.clone(), named("api")]);
  let before = carrier.carry(&CarriedSet::default(), runtimes.follow(&first));

  web.timeout_secs = 90;
  let changed = members_of(vec![web.clone()]);
  let next = [changed[0].clone(), first[1].clone()];
  let after = carrier.carry(&before, runtimes.follow(&next));
  assert!(Arc::ptr_eq(&before.current[1], &after.current[1]));
  assert!(!Arc::ptr_eq(&before.current[0], &after.current[0]));
  assert_eq!(after.current[0].runtime.spec.timeout_secs, 90);
  // The requests the earlier version let through are on the same backend, so
  // they still count against the limit.
  let limit = |set: &CarriedSet| set.current[0].runtime.limiter.clone().unwrap();
  assert!(Arc::ptr_eq(&limit(&before), &limit(&after)));

  web.max_concurrent = Some(2);
  let lowered = members_of(vec![web]);
  let last = carrier.carry(&after, runtimes.follow(&lowered));
  assert_eq!(limit(&last).available_permits(), 2);
}

#[test]
fn a_service_is_ready_while_a_connection_has_it_up() {
  let shared = test_shared();
  let carrier = carrier("");
  let mut runtimes = Runtimes::default();
  let members = members_of(vec![named("web"), named("api")]);
  let set = carrier.carry(&CarriedSet::default(), runtimes.follow(&members));
  assert!(!members[0].is_up());
  for c in &set.current {
    c.mark_up(&shared);
    // Every heartbeat says so again.
    c.mark_up(&shared);
  }
  assert!(members[0].is_up());
  assert_eq!(shared.ready_services.borrow().get("web"), Some(&1));

  let after = carrier.carry(&set, runtimes.follow(&members[1..]));
  assert!(!members[0].is_up());
  assert_eq!(shared.ready_services.borrow().get("web"), None);
  assert!(members[1].is_up());
  after.current[0].mark_down();
  assert!(shared.ready_services.borrow().is_empty());
}
