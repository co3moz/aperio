//! Where a service goes when connections are already running: that one stays
//! where it is, joins what is open, or gets a connection of its own, and that
//! nothing is put where the server would misread it.

use super::*;
use crate::service::tests::test_spec;

const URL: &str = "ws://127.0.0.1:9/";

/// A service that shares its connection.
fn shared(name: &str) -> ServiceSpec {
  let mut spec = test_spec(URL, "http://127.0.0.1:9");
  spec.name = Some(name.to_string());
  spec.hostnames = vec![format!("{name}.example.com")];
  spec.multiplex_group = Some(0);
  spec
}

/// A service on connections of its own.
fn alone(name: &str) -> ServiceSpec {
  ServiceSpec {
    multiplex_group: None,
    ..shared(name)
  }
}

/// An edit, and what to call it when it lands in the wrong place.
type Change = (&'static str, fn(&mut ServiceSpec));

struct Running {
  link: Link,
  carries: Vec<(ServiceSpec, bool)>,
}

fn running(carries: &[&ServiceSpec]) -> Running {
  Running {
    link: Link::of(carries),
    carries: carries.iter().map(|s| ((*s).clone(), false)).collect(),
  }
}

/// Places `specs` with `units` running, which get the ids 10, 11, ...
fn placed(units: &[Running], specs: &[ServiceSpec]) -> Vec<Place> {
  placed_where(units, specs, |_| true)
}

fn placed_where(
  units: &[Running],
  specs: &[ServiceSpec],
  accepts_gate: impl Fn(&ServiceSpec) -> bool + Copy,
) -> Vec<Place> {
  let standing: Vec<Standing<'_>> = units
    .iter()
    .enumerate()
    .map(|(i, u)| Standing {
      id: 10 + i,
      shares: u.carries[0].0.multiplex_group.is_some(),
      link: &u.link,
      carries: u
        .carries
        .iter()
        .map(|(spec, superseded)| Carries {
          spec,
          superseded: *superseded,
        })
        .collect(),
      accepts_gate: Box::new(accepts_gate),
    })
    .collect();
  place(&standing, specs)
}

#[test]
fn a_first_start_opens_one_connection_for_a_group_and_one_for_each_other() {
  assert_eq!(
    placed(&[], &[shared("a"), alone("b"), shared("c"), alone("d")]),
    [
      Place::Opened(0),
      Place::Opened(1),
      Place::Opened(0),
      Place::Opened(2)
    ]
  );
}

#[test]
fn services_stay_and_a_new_one_joins_them() {
  let (a, b) = (shared("a"), shared("b"));
  let units = [running(&[&a, &b])];
  // Wherever in the file it is written.
  assert_eq!(
    placed(&units, &[shared("c"), a, b]),
    [Place::On(10), Place::On(10), Place::On(10)]
  );
}

#[test]
fn what_a_heartbeat_can_say_is_changed_in_place() {
  let a = shared("a");
  let units = [running(&[&a])];
  let mut changed = a.clone();
  changed.target = "http://127.0.0.1:10".to_string();
  changed.timeout_secs = 90;
  changed.public = true;
  changed.allowed_ips = vec!["10.0.0.0/8".to_string()];
  changed.hostnames = vec!["other.example.com".to_string()];
  changed.path = Some("/app".to_string());
  changed.bandwidth_bps = Some(1_000);
  changed.max_concurrent = Some(4);
  assert_eq!(placed(&units, &[changed]), [Place::On(10)]);
}

#[test]
fn what_a_connection_is_opened_with_needs_another_one() {
  let a = shared("a");
  let units = [running(&[&a])];
  let changes: [Change; 4] = [
    ("token", |s| s.token = "apr_other".to_string()),
    ("server", |s| {
      s.ws_urls = vec!["ws://127.0.0.1:8/".to_string()]
    }),
    ("message size", |s| s.max_message_size += 1),
    ("a module", |s| {
      s.requires = vec!["inbox?optional".to_string()]
    }),
  ];
  for (what, change) in changes {
    let mut changed = a.clone();
    change(&mut changed);
    assert_eq!(placed(&units, &[changed]), [Place::Opened(0)], "{what}");
  }
}

#[test]
fn what_the_server_would_not_take_back_moves_the_service_and_only_it() {
  // The server replaces a path and a hostname and never clears them, and holds
  // a concurrency limit to the first it was told. Changed in place, the
  // service would go on answering where the file no longer puts it.
  let mut a = shared("a");
  a.path = Some("/app".to_string());
  a.max_concurrent = Some(4);
  let b = shared("b");
  let units = [running(&[&a, &b])];
  let changes: [Change; 5] = [
    ("no path", |s| s.path = None),
    ("no hostname", |s| s.hostnames.clear()),
    ("every hostname", |s| s.hostnames = vec!["*".to_string()]),
    ("a higher limit", |s| s.max_concurrent = Some(8)),
    ("no limit", |s| s.max_concurrent = None),
  ];
  for (what, change) in changes {
    let mut changed = a.clone();
    change(&mut changed);
    assert_eq!(
      placed(&units, &[changed, b.clone()]),
      [Place::Opened(0), Place::On(10)],
      "{what}"
    );
  }
}

#[test]
fn a_module_the_connection_asked_for_strictly_covers_one_that_is_merely_liked() {
  let mut a = shared("a");
  a.requires = vec!["waf".to_string()];
  let units = [running(&[&a])];
  let mut b = shared("b");
  b.requires = vec!["waf?optional".to_string()];
  assert_eq!(placed(&units, &[a.clone(), b]), [Place::On(10); 2]);

  // The other way round the server was never told that it has to be there.
  let mut a = shared("a");
  a.requires = vec!["waf?optional".to_string()];
  let units = [running(&[&a])];
  let mut b = shared("b");
  b.requires = vec!["waf".to_string()];
  assert_eq!(placed(&units, &[a, b]), [Place::On(10), Place::Opened(0)]);
}

#[test]
fn a_service_with_a_start_of_its_own_does_not_join_late() {
  // An open connection has been through those gates.
  let a = shared("a");
  let units = [running(&[&a])];
  let mut delayed = shared("b");
  delayed.startup_delay = 30;
  let mut ordered = shared("c");
  ordered.depends_on = vec!["a".to_string()];
  assert_eq!(
    placed(&units, &[a.clone(), delayed.clone(), ordered]),
    [Place::On(10), Place::Opened(0), Place::Opened(0)]
  );
  // One that is already there is not starting.
  let units = [running(&[&a, &delayed])];
  let mut changed = delayed;
  changed.timeout_secs = 90;
  assert_eq!(placed(&units, &[a, changed]), [Place::On(10); 2]);
}

#[test]
fn sharing_and_pools_are_not_mixed() {
  // One service had a pool of its own; a second one makes the two share.
  let web = alone("web");
  let units = [running(&[&web])];
  assert_eq!(
    placed(&units, &[shared("web"), shared("api")]),
    [Place::Opened(0); 2]
  );
  // A pool of another size is other connections.
  let mut wider = web.clone();
  wider.connections = 4;
  assert_eq!(placed(&units, &[wider]), [Place::Opened(0)]);
  // And a new service of its own never lands on somebody else's.
  assert_eq!(
    placed(&units, &[web, alone("api")]),
    [Place::On(10), Place::Opened(0)]
  );
}

#[test]
fn a_gate_the_server_refuses_here_is_not_put_here() {
  let a = shared("a");
  let units = [running(&[&a])];
  let mut gated = shared("b");
  gated.visitor_auth = Some("user:pass".to_string());
  assert_eq!(
    placed_where(&units, &[a, gated], |s| s.visitor_auth.is_none()),
    [Place::On(10), Place::Opened(0)]
  );
}

#[test]
fn a_change_taken_back_returns_to_the_connection_that_never_stopped() {
  // `a` got a new token, whose connection (11) is not up yet, so the one
  // under the old token (10) still serves it.
  let a = shared("a");
  let mut retokened = a.clone();
  retokened.token = "apr_typo".to_string();
  let mut serving = running(&[&a]);
  serving.carries[0].1 = true;
  let units = [serving, running(&[&retokened])];
  assert_eq!(placed(&units, std::slice::from_ref(&a)), [Place::On(10)]);
  // Left as it is, it goes on waiting for the one on its way.
  assert_eq!(placed(&units, &[retokened]), [Place::On(11)]);
}

#[test]
fn a_full_connection_takes_no_more() {
  let many: Vec<ServiceSpec> = (0..MAX_MULTIPLEXED_SERVICES - 1)
    .map(|i| shared(&format!("s{i}")))
    .collect();
  let units = [running(&many.iter().collect::<Vec<_>>())];
  assert_eq!(
    placed(&units, &[shared("x"), shared("y")]),
    [Place::On(10), Place::Opened(0)]
  );
}
