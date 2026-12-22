//! The connections this client runs, and what a changed configuration does to
//! them.
//!
//! A reload used to replace every connection: the new ones came up, the old
//! ones were given ten seconds for the requests in flight, and every WebSocket
//! and TCP session on them ended there, for an edit that may have been a
//! comment. Now the file's services are compared with the ones running, and
//! only what differs is touched:
//!
//! - **A service that did not change** is not touched at all, and neither is
//!   the connection it is on.
//! - **A service that was added, changed or removed** is added, changed or
//!   removed on the connection that is up. What is already open on a changed
//!   service goes on under the version it was opened with; what is open on a
//!   removed one has `reload_drain` to finish.
//! - **What an open connection cannot take** (another server or token, a pool
//!   of another size, see [`placement`]) is a new connection. The old one goes
//!   on serving until the new one is up, however long that takes, so a
//!   configuration the server refuses costs nothing. It then takes nothing new
//!   and closes when what is open on it has finished.
//!
//! [`placement`]: super::placement

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;
use tracing::{info, warn};

use super::placement::{Carries, Place, Standing, place};
use crate::client::pool::{Running, Start, spawn_connections};
use crate::client::specs::settle_multiplexed_bandwidth;
use crate::service::{
  ConnectionCeiling, EndSignal, Lineage, Link, Member, Members, Probe, Progress,
  REMOVED_SERVICE_DRAIN, ServiceSpec, Shared, Sockets, Stop,
};

/// How long a new connection may take before the log says that the previous
/// configuration is still the one serving.
const HANDOVER_NOTICE: Duration = Duration::from_secs(10);
/// How often a handover that is taking longer is looked at again.
const HANDOVER_RECHECK: Duration = Duration::from_secs(5);

pub(crate) struct Fleet {
  shared: Shared,
  units: Vec<Unit>,
  next_id: usize,
  lineages: Lineages,
  /// When the running handover is next looked at, whatever else happens.
  check_at: Instant,
  /// The services the log has said are still on the previous configuration.
  noticed: bool,
}

/// One connection, or the pool of them that carries one service.
struct Unit {
  id: usize,
  shares: bool,
  start: Start,
  members: watch::Sender<Members>,
  running: Vec<Running>,
  carries: Vec<Carry>,
  /// The services it carried last, once it is leaving.
  carried: Vec<Option<String>>,
  phase: Phase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
  Serving,
  /// Asked to close at the first quiet moment, to make room.
  MakingRoom,
  /// Finishing what is open. Carries nothing any more, and goes on declaring
  /// what it last did; see [`Fleet::see_off`].
  Leaving,
}

/// One service on a unit.
#[derive(Clone)]
struct Carry {
  member: Arc<Member>,
  /// An earlier version, serving until the one that replaces it is up on
  /// another unit.
  superseded: bool,
}

/// What a configuration changed, by the services' names for the log.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Applied {
  pub(crate) added: Vec<String>,
  pub(crate) changed: Vec<String>,
  pub(crate) removed: Vec<String>,
}

impl Applied {
  /// Whether the service was added or changed.
  pub(crate) fn touched(&self, label: &str) -> bool {
    self.added.iter().chain(&self.changed).any(|l| l == label)
  }
}

impl std::fmt::Display for Applied {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    let said: Vec<String> = [
      ("added", &self.added),
      ("changed", &self.changed),
      ("removed", &self.removed),
    ]
    .iter()
    .filter(|(_, names)| !names.is_empty())
    .map(|(what, names)| format!("{what} {}", names.join(", ")))
    .collect();
    match said.is_empty() {
      true => write!(f, "no service changed"),
      false => write!(f, "{}", said.join("; ")),
    }
  }
}

impl Fleet {
  pub(crate) fn new(shared: Shared) -> Fleet {
    Fleet {
      shared,
      units: Vec::new(),
      next_id: 0,
      lineages: Lineages::default(),
      check_at: Instant::now(),
      noticed: false,
    }
  }

  /// Brings what is running in line with `specs`. `drain` is what the file
  /// says about how long the things it ends may go on.
  pub(crate) fn apply(&mut self, mut specs: Vec<ServiceSpec>, drain: Option<Duration>) -> Applied {
    self.units.retain(Unit::is_running);
    let places = place(&self.standing(), &specs);
    // The id of each new unit, by the number its services share.
    let mut opened: Vec<usize> = Vec::new();
    let homes: Vec<usize> = places
      .iter()
      .map(|p| match *p {
        Place::On(id) => id,
        Place::Opened(n) => {
          while opened.len() <= n {
            opened.push(self.next_id);
            self.next_id += 1;
          }
          opened[n]
        }
      })
      .collect();
    // Sharing is by the connection a service is on from here, which is what
    // the server paces.
    for (spec, home) in specs.iter_mut().zip(&homes) {
      if spec.multiplex_group.is_some() {
        spec.multiplex_group = Some(*home);
      }
    }
    settle_multiplexed_bandwidth(&mut specs);
    self.lineages.follow(&specs, drain);

    let placed: HashMap<Option<String>, usize> = specs
      .iter()
      .map(|s| s.name.clone())
      .zip(homes.iter().copied())
      .collect();
    let mut applied = Applied {
      removed: self.names_not_in(&specs),
      ..Applied::default()
    };
    let mut wanted: HashMap<usize, Vec<Arc<Member>>> = HashMap::new();
    for (spec, home) in specs.into_iter().zip(&homes) {
      let label = spec.label();
      match self.serving(&spec.name) {
        None => applied.added.push(label),
        Some(now) if !same_service(&now.spec, &spec) => applied.changed.push(label),
        Some(_) => {}
      }
      let member = self.member_for(spec, *home);
      wanted.entry(*home).or_default().push(member);
    }

    let plans: Vec<Vec<Carry>> = self
      .units
      .iter()
      .map(|unit| self.plan(unit, wanted.remove(&unit.id).unwrap_or_default(), &placed))
      .collect();
    let mut touched = !opened.is_empty();
    for (unit, plan) in self.units.iter_mut().zip(plans) {
      touched |= if plan.is_empty() {
        unit.leave()
      } else {
        unit.carry(plan)
      };
    }
    for id in opened {
      if let Some(members) = wanted.remove(&id) {
        let unit = self.open(id, members);
        self.units.push(unit);
      }
    }
    self.see_off();
    if touched {
      self.nudge();
    }
    self.check_at = Instant::now() + HANDOVER_NOTICE;
    self.noticed = false;
    applied
  }

  /// Resolves when [`settle`](Self::settle) has something to do: a
  /// replacement came up, or it is time to look at one that has not.
  pub(crate) async fn handover_due(&self) {
    let arriving: Vec<_> = self
      .superseded()
      .filter_map(|(_, c)| self.successor(&c.member.spec.name))
      .map(|m| m.spec.pool_load.readiness())
      .collect();
    if self.is_settled() {
      return std::future::pending().await;
    }
    let any_up = async {
      if arriving.is_empty() {
        return std::future::pending().await;
      }
      let waits = arriving.into_iter().map(|mut up| {
        Box::pin(async move {
          if up.wait_for(|n| *n > 0).await.is_err() {
            std::future::pending::<()>().await;
          }
        })
      });
      futures_util::future::select_all(waits).await;
    };
    tokio::select! {
      _ = any_up => {}
      _ = tokio::time::sleep_until(self.check_at) => {}
    }
  }

  /// Whether every service is served by the version the configuration names.
  pub(crate) fn is_settled(&self) -> bool {
    self.superseded().next().is_none()
  }

  /// Hands over every service whose replacement is up, and deals with the
  /// ones that are taking long.
  pub(crate) fn settle(&mut self) {
    let mut over: Vec<String> = Vec::new();
    for at in 0..self.units.len() {
      if !self.units[at].is_running() {
        // It made room, or its connections gave up: there is nothing here to
        // hand over from.
        self.units[at].carries.clear();
        continue;
      }
      let (done, kept): (Vec<Carry>, Vec<Carry>) =
        self.units[at].carries.iter().cloned().partition(|c| {
          c.superseded
            && self
              .successor(&c.member.spec.name)
              .is_none_or(|m| m.is_up())
        });
      if done.is_empty() {
        continue;
      }
      over.extend(done.iter().map(|c| c.member.spec.label()));
      if kept.is_empty() {
        self.units[at].leave();
      } else {
        self.units[at].carry(kept);
      }
    }
    if !over.is_empty() {
      info!("The new configuration of {} is serving", over.join(", "));
      self.see_off();
      self.units.retain(Unit::is_running);
      self.nudge();
    }
    if Instant::now() >= self.check_at {
      self.check_at = Instant::now() + HANDOVER_RECHECK;
      self.look_at_what_is_late();
    }
  }

  /// Asks every connection that is leaving to finish, and keeps what it
  /// declares in line with the configuration while it does. It stays for as
  /// long as somebody is on it, and a service declared one way there and
  /// another way on the connection that serves it is a disagreement about one
  /// route, which a server before 0.14.5 settles in favour of the older one.
  fn see_off(&mut self) {
    for at in 0..self.units.len() {
      if self.units[at].phase != Phase::Leaving {
        continue;
      }
      let unit = &self.units[at];
      let now: Vec<Arc<Member>> = unit
        .carried
        .iter()
        .filter_map(|name| self.successor(name).cloned())
        .collect();
      unit.members.send_if_modified(|declared| {
        // A connection has to declare something, so one whose services are
        // all gone goes on with the last it had.
        let differs = !now.is_empty()
          && (now.len() != declared.len()
            || now
              .iter()
              .zip(declared.iter())
              .any(|(a, b)| !Arc::ptr_eq(a, b)));
        if differs {
          *declared = Arc::new(now);
        }
        differs
      });
      for (stop, _) in &unit.running {
        stop.send_if_modified(|stop| std::mem::replace(stop, Stop::Finish) != Stop::Finish);
      }
    }
  }

  /// Waits for every connection to end, which they do when the process is
  /// told to stop.
  pub(crate) async fn wait(self) {
    for unit in self.units {
      for (_stop, task) in unit.running {
        let _ = task.await;
      }
    }
  }

  fn look_at_what_is_late(&mut self) {
    let late: Vec<(usize, String)> = self
      .superseded()
      .map(|(at, c)| (at, c.member.spec.label()))
      .collect();
    if late.is_empty() {
      return;
    }
    if !self.noticed {
      self.noticed = true;
      let names: Vec<&str> = late.iter().map(|(_, name)| name.as_str()).collect();
      warn!(
        "The connection for the new configuration of {} is not up yet (the lines above say why); the previous configuration keeps serving until it is",
        names.join(", ")
      );
    }
    for at in 0..self.units.len() {
      let unit = &self.units[at];
      let leaves_whole = !unit.carries.is_empty() && unit.carries.iter().all(|c| c.superseded);
      if unit.phase != Phase::Serving || !leaves_whole || !self.stands_in_the_way(unit) {
        continue;
      }
      let unit = &mut self.units[at];
      unit.phase = Phase::MakingRoom;
      warn!(
        "The server has no room for another connection of {}, so the one serving now closes as soon as nothing is open on it and the new one takes its place",
        unit.label()
      );
      for (stop, _) in &unit.running {
        stop.send_replace(Stop::WhenQuiet);
      }
    }
  }

  /// Whether what would replace `unit` is kept out by `unit` being there.
  fn stands_in_the_way(&self, unit: &Unit) -> bool {
    unit.carries.iter().any(|c| {
      let name = &c.member.spec.name;
      self
        .units
        .iter()
        .find(|u| u.id != unit.id && u.carries.iter().any(|n| !n.superseded && n.is(name)))
        .is_some_and(|new| {
          let here = unit.running.len() as u32;
          let one_too_many = new
            .start
            .ceiling
            .permitted()
            .is_some_and(|most| here.max(unit.start.link.connections_min) >= most);
          new.start.progress.needs_room(one_too_many)
        })
    })
  }

  fn standing(&self) -> Vec<Standing<'_>> {
    self
      .units
      .iter()
      .filter(|u| u.phase == Phase::Serving)
      .map(|u| Standing {
        id: u.id,
        shares: u.shares,
        link: &u.start.link,
        carries: u
          .carries
          .iter()
          .map(|c| Carries {
            spec: &c.member.spec,
            superseded: c.superseded,
          })
          .collect(),
        accepts_gate: Box::new(|spec| u.start.progress.accepts_gate(spec)),
      })
      .collect()
  }

  fn superseded(&self) -> impl Iterator<Item = (usize, &Carry)> {
    self
      .units
      .iter()
      .enumerate()
      .flat_map(|(at, u)| u.carries.iter().map(move |c| (at, c)))
      .filter(|(_, c)| c.superseded)
  }

  /// The version of a service the configuration names.
  fn successor(&self, name: &Option<String>) -> Option<&Arc<Member>> {
    self
      .units
      .iter()
      .flat_map(|u| &u.carries)
      .find(|c| !c.superseded && c.is(name))
      .map(|c| &c.member)
  }

  /// The version of a service that visitors reach now: the earlier one while
  /// there still is one.
  fn serving(&self, name: &Option<String>) -> Option<&Arc<Member>> {
    let carries = || self.units.iter().flat_map(|u| &u.carries);
    carries()
      .find(|c| c.superseded && c.is(name))
      .or_else(|| carries().find(|c| c.is(name)))
      .map(|c| &c.member)
  }

  fn names_not_in(&self, specs: &[ServiceSpec]) -> Vec<String> {
    let mut gone: Vec<String> = self
      .units
      .iter()
      .flat_map(|u| &u.carries)
      .filter(|c| !specs.iter().any(|s| c.is(&s.name)))
      .map(|c| c.member.spec.label())
      .collect();
    gone.sort();
    gone.dedup();
    gone
  }

  /// The member for `spec` on the unit `home`: the one already there when
  /// nothing about it changed, and otherwise a new version of it.
  fn member_for(&self, mut spec: ServiceSpec, home: usize) -> Arc<Member> {
    let name = spec.name.clone();
    let known = |c: &&Carry| c.is(&name);
    let there = self
      .units
      .iter()
      .find(|u| u.id == home)
      .and_then(|u| u.carries.iter().find(known))
      .map(|c| &c.member);
    if let Some(member) = there
      && same_service(&member.spec, &spec)
    {
      return member.clone();
    }
    // The same connections go on carrying it, or others have yet to come up:
    // a handover waits for this counter, and must not read it off the
    // connection it is replacing.
    spec.pool_load = there
      .map(|member| member.spec.pool_load.clone())
      .unwrap_or_default();
    // The backend's verdict carries over wherever the service goes, as long
    // as it is the same backend asked the same way.
    let probe = self
      .units
      .iter()
      .flat_map(|u| &u.carries)
      .filter(known)
      .map(|c| &c.member.probe)
      .find(|probe| probe.serves(&spec))
      .cloned()
      .unwrap_or_else(|| Probe::new(&spec));
    let lineage = self.lineages.of(&spec);
    Member::new(spec, probe, lineage)
  }

  /// What `unit` carries next: what it is wanted for, in the places those
  /// services already have, and what has to go on until it is up elsewhere.
  /// `placed` is where every service of the configuration goes.
  fn plan(
    &self,
    unit: &Unit,
    mut wanted: Vec<Arc<Member>>,
    placed: &HashMap<Option<String>, usize>,
  ) -> Vec<Carry> {
    let mut next: Vec<Carry> = Vec::new();
    for carry in &unit.carries {
      let name = &carry.member.spec.name;
      if let Some(at) = wanted.iter().position(|m| m.spec.name == *name) {
        next.push(Carry {
          member: wanted.remove(at),
          superseded: false,
        });
        continue;
      }
      // One version of a service serves while another is on its way. A
      // replacement that is itself replaced before it came up is not it.
      let is_the_one_serving = carry.superseded || !self.superseded().any(|(_, c)| c.is(name));
      if placed.contains_key(name) && is_the_one_serving {
        next.push(Carry {
          member: carry.member.clone(),
          superseded: true,
        });
      }
    }
    next.extend(wanted.into_iter().map(|member| Carry {
      member,
      superseded: false,
    }));
    next
  }

  fn open(&self, id: usize, members: Vec<Arc<Member>>) -> Unit {
    let specs: Vec<&ServiceSpec> = members.iter().map(|m| &m.spec).collect();
    let mut link = Link::of(&specs);
    link.client_id = self.free_client_id(&link);
    let shares = specs[0].multiplex_group.is_some();
    let carries: Vec<Carry> = members
      .iter()
      .map(|member| Carry {
        member: member.clone(),
        superseded: false,
      })
      .collect();
    let (members, following) = watch::channel(Arc::new(members));
    let start = Start {
      link,
      members: following,
      shared: self.shared.clone(),
      ceiling: ConnectionCeiling::new(),
      progress: Arc::new(Progress::default()),
    };
    let running = spawn_connections(&start);
    Unit {
      id,
      shares,
      start,
      members,
      running,
      carries,
      carried: Vec::new(),
      phase: Phase::Serving,
    }
  }

  /// The id a new connection announces: its first service's, which is what a
  /// connection it replaces announced as well, so the server recognizes it. An
  /// id whose connection stays is somebody else's, and this one gets the first
  /// that is not.
  fn free_client_id(&self, link: &Link) -> String {
    let taken = |id: &str| {
      self
        .units
        .iter()
        .any(|u| u.start.link.client_id == id && u.carries.iter().any(|c| !c.superseded))
    };
    if !taken(&link.client_id) {
      return link.client_id.clone();
    }
    (0..)
      .map(|n| format!("{}-{n}", link.instance_group))
      .find(|id| !taken(id))
      .unwrap_or_default()
  }

  /// Has every connection send a heartbeat shortly. The server settles what a
  /// route's policy is when it hears from the connections serving it, one at a
  /// time, and a connection that spoke before the others changed is only asked
  /// again when it speaks next.
  fn nudge(&self) {
    let links: Vec<watch::Sender<Members>> = self.units.iter().map(|u| u.members.clone()).collect();
    tokio::spawn(async move {
      for wait in [Duration::from_millis(250), Duration::from_secs(1)] {
        tokio::time::sleep(wait).await;
        for members in &links {
          members.send_modify(|_| {});
        }
      }
    });
  }
}

impl Carry {
  fn is(&self, name: &Option<String>) -> bool {
    self.member.spec.name == *name
  }
}

impl Unit {
  fn is_running(&self) -> bool {
    self.running.iter().any(|(_, task)| !task.is_finished())
  }

  fn label(&self) -> String {
    crate::service::label_of(self.carries.iter().map(|c| &c.member.spec))
  }

  /// Puts `next` on the unit's connections. `false` when that is what they
  /// carry already.
  fn carry(&mut self, next: Vec<Carry>) -> bool {
    let changes = next.len() != self.carries.len()
      || next
        .iter()
        .zip(&self.carries)
        .any(|(a, b)| !Arc::ptr_eq(&a.member, &b.member));
    self.carries = next;
    if changes {
      let members = self.carries.iter().map(|c| c.member.clone()).collect();
      self.members.send_replace(Arc::new(members));
    }
    changes
  }

  /// Carries nothing from here on. `false` when it was leaving already.
  fn leave(&mut self) -> bool {
    if self.phase == Phase::Leaving {
      return false;
    }
    self.phase = Phase::Leaving;
    self.carried = self
      .carries
      .drain(..)
      .map(|c| c.member.spec.name.clone())
      .collect();
    true
  }
}

/// Whether two specs describe the same service on the same connection. Where
/// the service stands in the file is not part of it, and neither are the
/// counters it keeps.
fn same_service(a: &ServiceSpec, b: &ServiceSpec) -> bool {
  let mut b = b.clone();
  b.client_id = a.client_id.clone();
  b.pool_load = a.pool_load.clone();
  b.multiplex_group = a.multiplex_group;
  *a == b
}

/// What outlives a version of a service or a tunnel, for everything the
/// configuration names and for what it named until a moment ago.
#[derive(Default)]
struct Lineages(HashMap<Subject, Kept>);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Subject {
  Service(Option<String>),
  /// By target, which is what a stream opened through a tunnel names.
  Tunnel(String),
}

#[derive(Default)]
struct Kept {
  signal: EndSignal,
  /// The WebSockets open on a service.
  sockets: Sockets,
  /// Running while what this belongs to is out of the configuration.
  timer: Option<tokio::task::AbortHandle>,
}

impl Lineages {
  /// Starts the clock on what `specs` no longer names, and stops it for what
  /// came back before it ran out.
  fn follow(&mut self, specs: &[ServiceSpec], drain: Option<Duration>) {
    self.0.retain(|_, kept| !kept.signal.has_fired());
    let mut named: Vec<Subject> = Vec::new();
    for spec in specs {
      named.push(Subject::Service(spec.name.clone()));
      named.extend(
        spec
          .tunnels
          .iter()
          .map(|t| Subject::Tunnel(t.target.clone())),
      );
    }
    for subject in &named {
      let kept = self.0.entry(subject.clone()).or_default();
      if let Some(timer) = kept.timer.take() {
        timer.abort();
      }
    }
    let left = drain.unwrap_or(REMOVED_SERVICE_DRAIN);
    for (subject, kept) in &mut self.0 {
      if kept.timer.is_none() && !named.contains(subject) {
        let signal = kept.signal.clone();
        let timer = tokio::spawn(async move {
          tokio::time::sleep(left).await;
          signal.fire();
        });
        kept.timer = Some(timer.abort_handle());
      }
    }
  }

  fn of(&self, spec: &ServiceSpec) -> Lineage {
    let signal = |subject: Subject| {
      self
        .0
        .get(&subject)
        .map(|kept| kept.signal.clone())
        .unwrap_or_default()
    };
    let service = Subject::Service(spec.name.clone());
    Lineage {
      sockets: self
        .0
        .get(&service)
        .map(|kept| kept.sockets.clone())
        .unwrap_or_default(),
      service: signal(service),
      tunnels: spec
        .tunnels
        .iter()
        .map(|t| (t.target.clone(), signal(Subject::Tunnel(t.target.clone()))))
        .collect(),
    }
  }
}

#[cfg(test)]
#[path = "fleet_tests.rs"]
mod tests;
