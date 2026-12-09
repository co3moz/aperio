//! What the module reads from the host: the observed entities with their
//! organizations, and a request URI's path without its query.

use super::*;

#[test]
fn the_observed_entities_become_what_uptime_tracks() {
  let row = |name: &str, status: &str, org: Option<&str>| ServiceAvailability {
    name: name.to_string(),
    status: status.to_string(),
    org_id: org.map(str::to_string),
  };
  let live = live_entities(vec![
    row("web", "up", None),
    row("db", "degraded", Some("acme")),
    row("old", "down", None),
  ]);
  assert_eq!(live["web"], (Availability::Up, None));
  assert_eq!(
    live["db"],
    (Availability::Degraded, Some("acme".to_string()))
  );
  assert_eq!(live["old"].0, Availability::Down);
}

#[test]
fn an_endpoint_is_its_path_without_the_query() {
  assert_eq!(path_of("/api/users?page=2"), "/api/users");
  assert_eq!(path_of("/plain"), "/plain");
}
