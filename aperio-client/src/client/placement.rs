//! Which connection carries which service, when some connections are already
//! running.
//!
//! The first start has no question to answer: the groups the configuration
//! settled are the connections. A reload has one for every service, and the
//! answer it is after is the one that touches least: a service stays on the
//! connection it is on, a new one joins a connection that is up, and a new
//! connection is opened only for what an open one cannot take.

use crate::service::{Link, MAX_MULTIPLEXED_SERVICES, ServiceSpec};

/// A running connection (or the pool of them that carries one service), as
/// far as deciding where a service goes needs to know it.
pub(crate) struct Standing<'a> {
  pub(crate) id: usize,
  /// Carries services that share a connection, rather than one that has its
  /// own.
  pub(crate) shares: bool,
  pub(crate) link: &'a Link,
  pub(crate) carries: Vec<Carries<'a>>,
  /// Whether the server takes a service's visitor gate from this connection.
  pub(crate) accepts_gate: Box<dyn Fn(&ServiceSpec) -> bool + 'a>,
}

pub(crate) struct Carries<'a> {
  pub(crate) spec: &'a ServiceSpec,
  /// Kept only until the version that replaces it is up elsewhere.
  pub(crate) superseded: bool,
}

/// Where a service goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
  /// The running connection with this id.
  On(usize),
  /// A connection to open. Services with the same number share it.
  Opened(usize),
}

/// Finds a place for every one of `specs`, in order.
pub(crate) fn place(standing: &[Standing<'_>], specs: &[ServiceSpec]) -> Vec<Place> {
  let mut room: Vec<usize> = standing
    .iter()
    .map(|s| MAX_MULTIPLEXED_SERVICES.saturating_sub(s.carries.len()))
    .collect();
  // The number of the new connection each group of sharers got.
  let mut opened: Vec<Option<usize>> = Vec::new();
  specs
    .iter()
    .map(|spec| {
      if let Some(at) = stays(standing, spec) {
        return Place::On(standing[at].id);
      }
      if let Some(at) = (0..standing.len()).find(|&i| room[i] > 0 && joins(&standing[i], spec)) {
        room[at] -= 1;
        return Place::On(standing[at].id);
      }
      let group = spec.multiplex_group;
      let known = opened.iter().position(|g| group.is_some() && *g == group);
      Place::Opened(known.unwrap_or_else(|| {
        opened.push(group);
        opened.len() - 1
      }))
    })
    .collect()
}

/// The connection already carrying the service, when it can go on with `spec`.
/// The one still serving an earlier version is asked first: a change that is
/// taken back is then a return to a connection that never stopped.
fn stays(standing: &[Standing<'_>], spec: &ServiceSpec) -> Option<usize> {
  let mut homes: Vec<(usize, &Carries<'_>)> = standing
    .iter()
    .enumerate()
    .flat_map(|(i, s)| s.carries.iter().map(move |c| (i, c)))
    .filter(|(_, c)| c.spec.name == spec.name)
    .collect();
  homes.sort_by_key(|(_, c)| !c.superseded);
  homes
    .into_iter()
    .find(|(i, c)| can_carry(&standing[*i], spec) && !lingers_on_the_server(c.spec, spec))
    .map(|(i, _)| i)
}

/// Whether a service that is not on `standing` can be added to it while it is
/// open.
fn joins(standing: &Standing<'_>, spec: &ServiceSpec) -> bool {
  standing.shares
    && can_carry(standing, spec)
    && !standing.carries.iter().any(|c| c.spec.name == spec.name)
    // Both are gates a connection passes before it opens, and this one has.
    && spec.startup_delay == 0
    && spec.depends_on.is_empty()
}

fn can_carry(standing: &Standing<'_>, spec: &ServiceSpec) -> bool {
  standing.shares == spec.multiplex_group.is_some()
    && standing.link.carries(spec)
    && (standing.accepts_gate)(spec)
}

/// Whether the server would go on applying something of `old` to `new` on the
/// same connection. It reads a service from every heartbeat, but takes three
/// things as settled once they have been said: a path and a hostname are
/// replaced and never taken back, and a concurrency limit only moves below the
/// first one announced.
fn lingers_on_the_server(old: &ServiceSpec, new: &ServiceSpec) -> bool {
  let names_one = |s: &ServiceSpec| s.hostnames.iter().any(|h| h.trim() != "*");
  (old.path.is_some() && new.path.is_none())
    || (names_one(old) && !names_one(new))
    || (old.max_concurrent.is_some() && old.max_concurrent != new.max_concurrent)
}

#[cfg(test)]
#[path = "placement_tests.rs"]
mod tests;
