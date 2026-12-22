//! The services one connection is carrying right now.
//!
//! Three layers, by how long each lives. A [`Member`] is the supervisor's and
//! is shared by every connection. A [`ServiceRuntime`] is one connection's
//! view of it and outlives a reconnect, since a backend's concurrency limit
//! has nothing to do with the socket. A [`Carried`] is that runtime on one
//! established socket: how a request reaches the backend from here, and the
//! gate this server agreed to.
//!
//! The set is replaced as a whole when the supervisor publishes a new list, so
//! a frame is always answered from one consistent list, and whatever was
//! opened under an earlier one keeps the version it was opened with.

use super::*;

/// One service, and everything this connection needs to serve it across
/// reconnects.
pub(crate) struct ServiceRuntime {
  /// The [`Member`] this was made from.
  pub(crate) id: u64,
  pub(crate) spec: ServiceSpec,
  /// Shared with this service's other parallel connections: the backend is
  /// probed once per service, not once per connection.
  pub(crate) health: BackendHealth,
  pub(crate) lineage: Lineage,
  /// Per service rather than per connection, because `max_concurrent:` is what
  /// a *backend* will take: one service's slow backend must not hold up
  /// permits another service's requests are waiting for.
  pub(crate) limiter: Option<Arc<tokio::sync::Semaphore>>,
  /// The controller that moves `limiter` with backend pressure, when this
  /// service asked for one (#65).
  pub(crate) adaptive: Option<Arc<crate::adaptive::Adaptive>>,
}

impl ServiceRuntime {
  /// Builds this connection's view of `member`. `previous` is the version of
  /// the same service it takes over from: a limit that did not change is
  /// carried over rather than started again, since the requests the old
  /// version let through are still on the same backend.
  pub(crate) fn new(member: &Member, previous: Option<&ServiceRuntime>) -> Self {
    let spec = member.spec.clone();
    let (limiter, adaptive) = match previous {
      Some(p)
        if p.spec.max_concurrent == spec.max_concurrent
          && p.spec.adaptive_concurrency == spec.adaptive_concurrency =>
      {
        (p.limiter.clone(), p.adaptive.clone())
      }
      _ => limits_for(&spec),
    };
    Self {
      id: member.id,
      spec,
      health: member.probe.health.clone(),
      lineage: member.lineage.clone(),
      limiter,
      adaptive,
    }
  }
}

type Limits = (
  Option<Arc<tokio::sync::Semaphore>>,
  Option<Arc<crate::adaptive::Adaptive>>,
);

fn limits_for(spec: &ServiceSpec) -> Limits {
  let limiter = spec
    .max_concurrent
    .map(|n| Arc::new(tokio::sync::Semaphore::new(n as usize)));
  let adaptive = match (spec.adaptive_concurrency, &limiter, spec.max_concurrent) {
    (true, Some(limiter), Some(configured)) => {
      let adaptive = Arc::new(crate::adaptive::Adaptive::new(configured, limiter.clone()));
      crate::adaptive::spawn(&adaptive, spec.label());
      Some(adaptive)
    }
    (true, _, _) => {
      warn!(
        "[{}] limits.adaptive_concurrency needs limits.concurrent_requests to be set; there is no number to move",
        spec.label()
      );
      None
    }
    _ => None,
  };
  (limiter, adaptive)
}

/// This connection's runtimes, kept across reconnects.
#[derive(Default)]
pub(crate) struct Runtimes(Vec<Arc<ServiceRuntime>>);

impl Runtimes {
  /// Brings the runtimes in line with `members`, keeping every one whose
  /// member did not change.
  pub(crate) fn follow(&mut self, members: &[Arc<Member>]) -> Vec<Arc<ServiceRuntime>> {
    self.0 = members
      .iter()
      .map(|member| {
        let named = self.0.iter().find(|r| r.spec.name == member.spec.name);
        match named {
          Some(same) if same.id == member.id => same.clone(),
          previous => Arc::new(ServiceRuntime::new(member, previous.map(Arc::as_ref))),
        }
      })
      .collect();
    self.0.clone()
  }
}

/// One service on an established connection.
pub(crate) struct Carried {
  pub(crate) runtime: Arc<ServiceRuntime>,
  /// How a request is forwarded. Everything in it is the service's own, the
  /// backend URL and its TLS floor, the timeouts, the path bind, the header
  /// rules and the circuit breaker, so a connection carrying several needs one
  /// each.
  pub(crate) ctx: Arc<ForwardContext>,
  /// What to declare as this service's visitor gate; see
  /// [`negotiate_visitor_gate`].
  gate: Option<Vec<aperio_config::AuthMethodSpec>>,
  /// This server cannot carry the gate that was written, so the service is
  /// not declared on this connection at all.
  pub(crate) withheld: bool,
  /// Held while the server knows of this service on this connection.
  up: std::sync::Mutex<Option<Up>>,
}

/// A service being up on one connection: counted for the supervisor, which
/// closes what this replaces, and for whatever waits on it by `depends_on`.
struct Up {
  _pool: PoolConnection,
  _ready: Option<Ready>,
}

/// One connection's place in [`Shared::ready_services`]. Counted by name, so
/// the first connection of a pool is enough and the last one to go takes the
/// name with it: a service that connected once and then went away must not be
/// reported ready to anything that starts later.
struct Ready {
  name: String,
  live: watch::Sender<HashMap<String, usize>>,
}

impl Ready {
  fn new(shared: &Shared, name: &str) -> Self {
    let live = shared.ready_services.clone();
    live.send_modify(|live| *live.entry(name.to_string()).or_insert(0) += 1);
    Ready {
      name: name.to_string(),
      live,
    }
  }
}

impl Drop for Ready {
  fn drop(&mut self) {
    self.live.send_modify(|live| {
      if let Some(count) = live.get_mut(&self.name) {
        *count -= 1;
        if *count == 0 {
          live.remove(&self.name);
        }
      }
    });
  }
}

impl Carried {
  /// Marks the service up: the server has answered a heartbeat naming it.
  pub(crate) fn mark_up(&self, shared: &Shared) {
    let mut up = self.up.lock().unwrap_or_else(|e| e.into_inner());
    if up.is_none() {
      *up = Some(Up {
        _pool: self.runtime.spec.pool_load.connection_up(),
        _ready: self
          .runtime
          .spec
          .name
          .as_deref()
          .map(|name| Ready::new(shared, name)),
      });
    }
  }

  /// The server no longer knows of the service on this connection.
  pub(crate) fn mark_down(&self) {
    self.up.lock().unwrap_or_else(|e| e.into_inner()).take();
  }

  /// What the heartbeat says about this service, read now.
  pub(crate) fn declaration(&self) -> crate::protocol::ServiceDecl {
    let s = &self.runtime.spec;
    // One read, so the pair in this heartbeat is one observation.
    let (backend_healthy, backend_probed) = self.runtime.health.report();
    crate::protocol::ServiceDecl {
      service: s.name.clone(),
      service_custom_name: s.custom_name.clone(),
      path_bind: s.path.clone(),
      hostname_bind: s.hostnames.first().cloned(),
      hostname_binds: s.hostnames.clone(),
      // A web target, so the server can say so when nothing
      // routes to it; a carrier or a raw TCP service has none.
      http: !s.target.is_empty() && s.tcp_target.is_none(),
      // Not the configured number: what this service will take
      // right now, which adaptive concurrency may have lowered.
      max_concurrent: self
        .runtime
        .adaptive
        .as_ref()
        .map(|a| a.announced())
        .or(s.max_concurrent),
      tcp: s.tcp_target.is_some(),
      backend_healthy,
      backend_probed,
      priority: s.priority,
      bandwidth_bps: s.bandwidth_bps,
      public: s.public,
      server_side_target: s.server_side_target.clone(),
      visitor_auth: s.visitor_auth.clone(),
      visitor_auth_methods: self.gate.clone(),
      allowed_ips: s.allowed_ips.clone(),
      tunnels: s.tunnels.clone(),
      cache: s.cache,
      cache_policy: s.cache_policy.clone(),
      resilience: s.resilience,
      no_capture: !s.capture,
      max_request_body: s.max_request_body,
      response_timeout: s.response_timeout,
      webhook_inbox: s.webhook_inbox,
      denied: s.denied.clone(),
      scaling: s.scaling.clone(),
      // What the pool is running right now, not what it may grow to. The
      // dashboard reads this as "this service has N connections", and an
      // elastic pool sitting at its floor would otherwise claim its ceiling
      // and look like connections had gone missing.
      connections: Some(s.pool_load.open().unwrap_or(s.connections)),
      // Only meaningful as a range; a fixed `connections: N`
      // announces nothing rather than a min and max that are the
      // same number.
      connections_min: (s.connections_min < s.connections).then_some(s.connections_min),
      connections_max: (s.connections_min < s.connections).then_some(s.connections),
      config_notes: s.config_notes.clone(),
      metrics_labels: s.metrics_labels.clone(),
      modules: s.modules.clone(),
    }
  }
}

/// Every service on one established connection.
#[derive(Default)]
pub(crate) struct CarriedSet {
  /// In the order they are declared. A service that stays keeps its place, so
  /// a frame that names none (a raw TCP stream) means the same service before
  /// and after a change.
  pub(crate) current: Vec<Arc<Carried>>,
  /// What this connection declared earlier and no longer does. The server goes
  /// on sending a service work until it has read the heartbeat that leaves it
  /// out, and that work belongs to the service, not to whichever is left.
  pub(crate) withdrawn: Vec<Arc<Carried>>,
}

impl CarriedSet {
  /// The services this connection declares.
  pub(crate) fn announced(&self) -> impl Iterator<Item = &Arc<Carried>> {
    self.current.iter().filter(|c| !c.withheld)
  }

  /// The service a server-named dispatch is for.
  ///
  /// The server matched a route to a service and put its name in the frame, so
  /// this is a lookup rather than a decision. A name this client has never
  /// carried falls back to the first service it *announced*, which is the only
  /// answer that keeps a connection serving: the alternative is dropping a
  /// request the server has already committed to.
  ///
  /// Announced, not simply first, because the two differ: a service whose
  /// visitor gate this server could not carry is held back, and falling back
  /// onto it would forward a request to a backend this connection deliberately
  /// did not offer.
  pub(crate) fn named(&self, name: &Option<String>) -> Option<&Arc<Carried>> {
    let is_it = |c: &&Arc<Carried>| name.is_some() && c.runtime.spec.name == *name;
    self
      .announced()
      .find(is_it)
      .or_else(|| self.withdrawn.iter().find(is_it))
      .or_else(|| self.announced().next())
  }

  /// How a log line calls the connection: by how many services it carries, or
  /// by the one. Every line about the connection would otherwise read as being
  /// about the first of them.
  pub(crate) fn label(&self) -> String {
    label_of(self.current.iter().map(|c| &c.runtime.spec))
  }
}

pub(crate) fn label_of<'a>(mut specs: impl ExactSizeIterator<Item = &'a ServiceSpec>) -> String {
  match specs.len() {
    1 => specs.next().map(ServiceSpec::label).unwrap_or_default(),
    n => format!("{n} services"),
  }
}

/// Puts services onto one established connection.
pub(crate) struct Carrier {
  pub(crate) tunnel_tx: mpsc::Sender<Message>,
  /// Pause switches for the streams this connection produces (server flow
  /// control, protocol v3). Per connection: stream ids do not survive a
  /// reconnect.
  pub(crate) pauses: crate::flow::PauseRegistry,
  /// What this server accepts as a client-declared visitor gate, read from the
  /// handshake response because that is the only moment where the answer is
  /// known and nothing has been declared yet.
  pub(crate) gate_methods: Option<String>,
}

impl Carrier {
  /// The set for `runtimes`, taking over from `previous`: a service that did
  /// not change is the same value, and one that is gone is remembered as
  /// withdrawn.
  pub(crate) fn carry(
    &self,
    previous: &CarriedSet,
    runtimes: Vec<Arc<ServiceRuntime>>,
  ) -> CarriedSet {
    let current: Vec<Arc<Carried>> = runtimes
      .into_iter()
      .map(|runtime| {
        previous
          .current
          .iter()
          .find(|c| Arc::ptr_eq(&c.runtime, &runtime))
          .cloned()
          .unwrap_or_else(|| Arc::new(self.put_on(runtime)))
      })
      .collect();
    let is_current = |c: &Arc<Carried>| {
      current
        .iter()
        .any(|now| now.runtime.spec.name == c.runtime.spec.name)
    };
    for left in &previous.current {
      if !current.iter().any(|now| Arc::ptr_eq(now, left)) {
        left.mark_down();
      }
    }
    let withdrawn = previous
      .current
      .iter()
      .chain(&previous.withdrawn)
      .filter(|c| !is_current(c))
      .cloned()
      .collect();
    CarriedSet { current, withdrawn }
  }

  fn put_on(&self, runtime: Arc<ServiceRuntime>) -> Carried {
    let label = runtime.spec.label();
    // Asked once per service, because the answer depends on the policy each
    // one was written with. A service whose gate this server cannot carry is
    // withheld and the rest are served.
    let (gate, withheld) = match negotiate_visitor_gate(
      self.gate_methods.as_deref(),
      runtime.spec.visitor_auth_policy.as_ref(),
    ) {
      GateNegotiation::Scalar => (None, false),
      GateNegotiation::Methods(methods) => (Some(methods), false),
      // Withholding it is the only safe answer: this client cannot serve the
      // route under the gate that was written, and serving it without one
      // would be worse than being absent.
      GateNegotiation::Unsupported { wanted, accepted } => {
        if accepted.is_empty() {
          // The server named no method at all, which it does for a connection
          // that may not declare a gate rather than for one whose method it
          // does not know. Its own log says which token and why; from here the
          // honest thing is to name the usual cause without asserting it.
          error!(
            "[{}] This server accepts no client-declared visitor gate on this connection, which is what it answers when the token may not control the visitor gate. Not serving this service: grant the token that permission, or write the gate on the server.",
            label
          );
        } else {
          error!(
            "[{}] This server does not accept `{}` as a client-declared visitor gate (it accepts: {}). Not serving this service: upgrade the server, or write a gate it understands.",
            label,
            wanted.join(", "),
            accepted.join(", ")
          );
        }
        (None, true)
      }
    };
    let ctx = Arc::new(forward_context(
      &runtime.spec,
      &self.tunnel_tx,
      &self.pauses,
    ));
    Carried {
      runtime,
      ctx,
      gate,
      withheld,
      up: std::sync::Mutex::new(None),
    }
  }
}

#[cfg(test)]
#[path = "carried_tests.rs"]
mod tests;
