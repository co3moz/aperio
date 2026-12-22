//! What the supervisor hands a connection, and what it can still say to it.
//!
//! A connection used to be given its services once and replaced when the file
//! changed. It is given a *list it follows* now: the supervisor publishes the
//! members a connection carries, and an edited file publishes a new list to the
//! connection that is already up. What a connection cannot change while it is
//! open is its [`Link`]; everything else is a [`Member`].

use std::sync::atomic::AtomicU64;

use super::*;

/// One version of one service, shared by every connection that carries it.
///
/// A reload that changes the service makes a new one; a reload that does not
/// keeps this very value, which is how a connection tells the two apart.
pub(crate) struct Member {
  /// Tells one version from the next, since two versions share a name.
  pub(crate) id: u64,
  pub(crate) spec: ServiceSpec,
  pub(crate) probe: Arc<Probe>,
  pub(crate) lineage: Lineage,
}

/// The services a connection carries, in the order it declares them.
pub(crate) type Members = Arc<Vec<Arc<Member>>>;

impl Member {
  pub(crate) fn new(spec: ServiceSpec, probe: Arc<Probe>, lineage: Lineage) -> Arc<Member> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    Arc::new(Member {
      id: NEXT.fetch_add(1, Ordering::Relaxed),
      spec,
      probe,
      lineage,
    })
  }

  /// Whether a connection carrying this member is up: the server has read the
  /// declaration that names it and answered.
  pub(crate) fn is_up(&self) -> bool {
    *self.spec.pool_load.readiness().borrow() > 0
  }
}

/// Fires once, when what it belongs to has been taken out of the
/// configuration and its time to finish is over.
#[derive(Clone, Debug)]
pub(crate) struct EndSignal(Arc<watch::Sender<bool>>);

impl Default for EndSignal {
  fn default() -> Self {
    EndSignal(Arc::new(watch::channel(false).0))
  }
}

impl EndSignal {
  pub(crate) fn fire(&self) {
    self.0.send_replace(true);
  }

  pub(crate) fn has_fired(&self) -> bool {
    *self.0.borrow()
  }

  /// Resolves once the signal has fired, whether that was before or after the
  /// call.
  pub(crate) async fn fired(&self) {
    let mut rx = self.0.subscribe();
    // The sender is held by `self`, so this cannot fail.
    let _ = rx.wait_for(|ended| *ended).await;
  }
}

/// What every version of a service has in common: when it ends, and one such
/// signal for each tunnel, by the tunnel's target, and the WebSockets open on
/// it. What an earlier version opened ends with the service, and counts
/// towards the limit the present one sets.
#[derive(Clone, Debug, Default)]
pub(crate) struct Lineage {
  pub(crate) service: EndSignal,
  pub(crate) tunnels: Vec<(String, EndSignal)>,
  pub(crate) sockets: Sockets,
}

impl Lineage {
  /// The signal a stream opened to `target` ends on: the tunnel's when it is
  /// one, and otherwise the service's.
  pub(crate) fn for_target(&self, target: Option<&str>) -> EndSignal {
    target
      .and_then(|t| self.tunnels.iter().find(|(known, _)| known == t))
      .map(|(_, signal)| signal.clone())
      .unwrap_or_else(|| self.service.clone())
  }
}

/// The checks that decide whether a service's backend is up, and their
/// verdict.
///
/// Belongs to the service rather than to a connection, so a reload that does
/// not touch the backend keeps the verdict: a service that was routable stays
/// routable, instead of being held out until a first probe has passed again.
pub(crate) struct Probe {
  pub(crate) health: BackendHealth,
  /// The part of the spec the checks are made from; see [`Probe::serves`].
  subject: ProbeSubject,
  spec: ServiceSpec,
  tasks: std::sync::Mutex<Option<Vec<tokio::task::JoinHandle<()>>>>,
}

#[derive(PartialEq)]
struct ProbeSubject {
  target: String,
  endpoint: Option<String>,
  wait_for_backend: bool,
  interval: u64,
  timeout: u64,
  threshold: u32,
  min_tls_version: Option<String>,
}

impl ProbeSubject {
  fn of(spec: &ServiceSpec) -> Self {
    ProbeSubject {
      target: spec.target.clone(),
      endpoint: spec.target_health.clone(),
      wait_for_backend: spec.wait_for_backend,
      interval: spec.health_interval,
      timeout: spec.health_timeout,
      threshold: spec.health_threshold,
      min_tls_version: spec.min_tls_version.clone(),
    }
  }
}

impl Probe {
  pub(crate) fn new(spec: &ServiceSpec) -> Arc<Probe> {
    Arc::new(Probe {
      health: BackendHealth::for_spec(spec),
      subject: ProbeSubject::of(spec),
      spec: spec.clone(),
      tasks: std::sync::Mutex::new(None),
    })
  }

  /// Whether these checks answer for `spec` as well: the same backend, asked
  /// the same way.
  pub(crate) fn serves(&self, spec: &ServiceSpec) -> bool {
    self.subject == ProbeSubject::of(spec)
  }

  /// Starts the checks, the first time it is called. Every connection of a
  /// service calls it; the backend is still probed once.
  pub(crate) fn start(&self) {
    let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
    if tasks.is_none() {
      *tasks = Some(
        [
          spawn_health_probe(&self.spec, &self.health),
          spawn_backend_wait(&self.spec, &self.health),
        ]
        .into_iter()
        .flatten()
        .collect(),
      );
    }
  }
}

impl Drop for Probe {
  fn drop(&mut self) {
    if let Ok(Some(tasks)) = self.tasks.get_mut().map(Option::take) {
      for task in tasks {
        task.abort();
      }
    }
  }
}

/// What a connection is opened with and keeps until it closes: where it goes,
/// who it says it is, and what it asks of the server in the handshake. A
/// change to any of it needs another connection.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Link {
  pub(crate) client_id: String,
  pub(crate) instance_group: String,
  pub(crate) token: String,
  pub(crate) ws_url: String,
  pub(crate) ws_urls: Vec<String>,
  pub(crate) max_message_size: usize,
  /// The pool this connection belongs to: `connections_min` are kept open and
  /// up to `connections` run.
  pub(crate) connections_min: u32,
  pub(crate) connections: u32,
  /// The server modules asked for, merged over the services it opened with.
  pub(crate) requires: Vec<String>,
}

impl Link {
  /// The link for the services in `specs`, which share one connection. The
  /// first stands for the connection: its id is the connection's.
  pub(crate) fn of(specs: &[&ServiceSpec]) -> Link {
    let first = specs[0];
    Link {
      client_id: first.client_id.clone(),
      instance_group: first.instance_group.clone(),
      token: first.token.clone(),
      ws_url: first.ws_url.clone(),
      ws_urls: first.ws_urls.clone(),
      max_message_size: first.max_message_size,
      connections_min: first.connections_min,
      connections: first.connections,
      requires: merge_requires(specs),
    }
  }

  /// Whether a connection opened with this link can carry `spec`: the same
  /// server under the same token, a pool of the same shape, and no module the
  /// handshake did not ask for.
  pub(crate) fn carries(&self, spec: &ServiceSpec) -> bool {
    self.instance_group == spec.instance_group
      && self.token == spec.token
      && self.ws_url == spec.ws_url
      && self.ws_urls == spec.ws_urls
      && self.max_message_size == spec.max_message_size
      && self.connections_min == spec.connections_min
      && self.connections == spec.connections
      && spec.requires.iter().all(|raw| self.asked_for(raw))
  }

  fn asked_for(&self, raw: &str) -> bool {
    let (id, required) = aperio_config::parse_require_spec(raw);
    id.is_empty()
      || self.requires.iter().any(|sent| {
        let (known, strictly) = aperio_config::parse_require_spec(sent);
        known == id && (strictly || !required)
      })
  }
}

/// One module list for the handshake, from every service on the connection. A
/// module one of them needs and another merely likes is needed.
fn merge_requires(specs: &[&ServiceSpec]) -> Vec<String> {
  let mut merged: Vec<String> = Vec::new();
  for raw in specs.iter().flat_map(|s| &s.requires) {
    let (id, required) = aperio_config::parse_require_spec(raw);
    if id.is_empty() {
      continue;
    }
    match merged
      .iter_mut()
      .find(|known| aperio_config::parse_require_spec(known).0 == id)
    {
      Some(known) if required => *known = raw.clone(),
      Some(_) => {}
      None => merged.push(raw.clone()),
    }
  }
  merged
}

/// How long what is open on a service may go on once the service has been
/// taken out of the configuration, unless `reload_drain` says.
pub(crate) const REMOVED_SERVICE_DRAIN: Duration = Duration::from_secs(10);

/// What the supervisor wants of a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
  /// Nothing: serve.
  No,
  /// Go on serving, and close at the first moment nothing is open. For a
  /// connection whose replacement is waiting for the room it takes up.
  WhenQuiet,
  /// Take nothing new, and close once what is open has finished.
  Finish,
}

/// What a set of connections has learned from the server and the supervisor
/// acts on.
#[derive(Default)]
pub(crate) struct Progress {
  full: AtomicBool,
  unanswered: AtomicBool,
  /// The visitor-gate methods the server said this token may declare.
  gate_methods: std::sync::Mutex<Option<Option<String>>>,
}

impl Progress {
  /// The server had no room for another connection.
  pub(crate) fn found_it_full(&self) {
    self.full.store(true, Ordering::Relaxed);
  }

  /// The server took the connection and closed it on hearing what it carries.
  pub(crate) fn closed_unanswered(&self) {
    self.unanswered.store(true, Ordering::Relaxed);
  }

  /// The server answered a heartbeat.
  pub(crate) fn welcomed(&self) {
    self.full.store(false, Ordering::Relaxed);
    self.unanswered.store(false, Ordering::Relaxed);
  }

  /// Whether what keeps these connections out is the ones already there.
  /// `one_too_many` says whether the server's announced ceiling for one
  /// service is reached with them: a server that closes on the declaration
  /// may be refusing it for any reason, and that is the one reason that goes
  /// away when another connection does.
  pub(crate) fn needs_room(&self, one_too_many: bool) -> bool {
    self.full.load(Ordering::Relaxed) || (one_too_many && self.unanswered.load(Ordering::Relaxed))
  }

  pub(crate) fn learned_gate_methods(&self, announced: Option<&str>) {
    *self.gate_methods.lock().unwrap_or_else(|e| e.into_inner()) =
      Some(announced.map(str::to_string));
  }

  /// Whether the server would take `spec`'s visitor gate from this
  /// connection. A connection that has not been up yet has no reason to say
  /// no.
  pub(crate) fn accepts_gate(&self, spec: &ServiceSpec) -> bool {
    match &*self.gate_methods.lock().unwrap_or_else(|e| e.into_inner()) {
      None => true,
      Some(announced) => !matches!(
        negotiate_visitor_gate(announced.as_deref(), spec.visitor_auth_policy.as_ref()),
        GateNegotiation::Unsupported { .. }
      ),
    }
  }
}

#[cfg(test)]
#[path = "member_tests.rs"]
mod tests;
