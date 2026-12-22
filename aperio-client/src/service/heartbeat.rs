//! The heartbeat of an established connection, and everything decided at its
//! pace: what the connection declares, whether the link is alive, and how the
//! connection goes when the supervisor asks it to.
//!
//! The server reads a connection's services from every heartbeat, not only the
//! first, so this is also where an edited configuration takes effect on a
//! connection that is already up: the new list is given to the read loop, and
//! a heartbeat declaring it goes out right behind.

use super::*;

/// How often a heartbeat goes out when nothing asks for one sooner.
const HEARTBEAT: Duration = Duration::from_secs(5);
/// How long the link may go without a Pong before it is presumed gone.
const LIVENESS: Duration = Duration::from_secs(15);
/// How long a closing connection waits for the server to acknowledge its
/// `Draining` before it believes its own count of what is open. A round trip
/// is milliseconds; a server that has not answered in this long is not going
/// to.
const DRAIN_ACK_BUDGET: Duration = Duration::from_secs(2);

/// The Pongs this connection has read. The server answers heartbeats in the
/// order it reads them, so the number of Pongs says exactly which heartbeats
/// it has acted on.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pongs {
  pub(crate) count: u64,
  pub(crate) last: Instant,
}

impl Pongs {
  pub(crate) fn none_yet() -> Self {
    Pongs {
      count: 0,
      last: Instant::now(),
    }
  }
}

pub(crate) struct Heartbeat {
  pub(crate) shared: Shared,
  pub(crate) client_id: String,
  /// This connection's key on the message bus.
  pub(crate) bus_key: String,
  pub(crate) members: watch::Receiver<Members>,
  pub(crate) runtimes: Arc<std::sync::Mutex<Runtimes>>,
  pub(crate) carrier: Carrier,
  /// What the read loop answers from.
  pub(crate) set: watch::Sender<Arc<CarriedSet>>,
  pub(crate) stop: watch::Receiver<Stop>,
  pub(crate) pongs: watch::Receiver<Pongs>,
  pub(crate) open: Arc<OpenWork>,
  pub(crate) tx: mpsc::Sender<Message>,
  pub(crate) abort_tx: mpsc::Sender<AbortReason>,
  pub(crate) health_report: Arc<crate::health_report::HealthReport>,
  pub(crate) progress: Arc<Progress>,
  /// The task carrying telemetry on this connection, which has to let go of
  /// the queue before another connection can take it.
  pub(crate) otel_task: Option<tokio::task::AbortHandle>,
}

/// How far a connection that was asked to go has come.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Closing {
  No,
  /// `Draining` is out, and this heartbeat behind it is not answered yet.
  Announced {
    heartbeat: u64,
    until: Instant,
  },
  /// The server sends nothing new. Waiting for what is open.
  Waiting {
    /// When to stop waiting, for a client that wrote `reload_drain`.
    until: Option<Instant>,
  },
}

impl Heartbeat {
  /// Runs until the connection should end.
  pub(crate) async fn run(mut self) {
    let mut sent: u64 = 0;
    // The first heartbeat that named the whole set, once it is out, and
    // whether its Pong has been seen.
    let mut named_by: Option<u64> = None;
    let mut confirmed = false;
    let mut closing = Closing::No;
    let mut due = Instant::now();
    let mut reported: Vec<(bool, bool)> = Vec::new();
    // Set when the supervisor is gone (a test that dropped its end): the
    // value it left stands, and there is nothing more to wait for.
    let (mut members_gone, mut stop_gone) = (false, false);
    loop {
      if self.members.has_changed().unwrap_or(false) {
        self.follow_members();
        named_by = None;
        confirmed = false;
        due = Instant::now();
      }
      // Listened to before the verdicts are read below, so a flip between the
      // two is still seen.
      let carried = self.set.borrow().clone();
      let flips: Vec<_> = carried
        .announced()
        .map(|c| c.runtime.health.changed.clone())
        .collect();
      let mut flips: Vec<_> = flips.iter().map(|n| Box::pin(n.notified())).collect();
      for flip in &mut flips {
        flip.as_mut().enable();
      }

      let pongs = *self.pongs.borrow_and_update();
      if !confirmed && named_by.is_some_and(|n| pongs.count >= n) {
        // The server has read a heartbeat naming every service in the set.
        confirmed = true;
        self.progress.welcomed();
        for c in carried.announced() {
          c.mark_up(&self.shared);
        }
      }
      if pongs.last.elapsed() > LIVENESS {
        warn!(
          "Liveness check failed: no Pong received for {} seconds. Resetting connection.",
          pongs.last.elapsed().as_secs()
        );
        let _ = self.abort_tx.send(AbortReason::Liveness).await;
        return;
      }

      let stop = *self.stop.borrow_and_update();
      let leave =
        stop == Stop::Finish || (stop == Stop::WhenQuiet && self.open.counts().is_quiet());
      match closing {
        Closing::No if leave => {
          let drain = drain_budget(&carried);
          if drain == Some(Duration::ZERO) {
            info!("[{}] Closing this connection...", carried.label());
            return self.close().await;
          }
          self.announce_draining(&carried).await;
          // A heartbeat right behind the `Draining`, and its Pong is the proof
          // the server has read it. The server reads one connection's frames
          // in order and answers in that order, so by the time the Pong is
          // here, anything it dispatched before reading the `Draining` is
          // already in the count below. Without it the count was read the
          // moment the `Draining` was queued, usually as zero, and a request
          // that crossed it on the wire was closed on: a 502 for a visitor,
          // from a reload written to be invisible (`planned_features.md`
          // #156).
          if !self.beat(&carried, &mut sent).await {
            return;
          }
          named_by.get_or_insert(sent);
          due = Instant::now() + HEARTBEAT;
          closing = Closing::Announced {
            heartbeat: sent,
            until: Instant::now() + DRAIN_ACK_BUDGET,
          };
          continue;
        }
        Closing::Announced { heartbeat, until }
          if pongs.count >= heartbeat || Instant::now() >= until =>
        {
          if pongs.count < heartbeat {
            warn!(
              "No Pong within {:?} of announcing the drain; counting what is open anyway.",
              DRAIN_ACK_BUDGET
            );
          }
          let open = self.open.counts();
          if !open.is_quiet() {
            info!(
              "[{}] This connection takes nothing new and closes when what is open on it has \
               finished: {}",
              carried.label(),
              open
            );
          }
          closing = Closing::Waiting {
            until: drain_budget(&carried).map(|d| Instant::now() + d),
          };
          continue;
        }
        Closing::Waiting { until } => {
          let open = self.open.counts();
          let expired = until.is_some_and(|at| Instant::now() >= at);
          if open.is_quiet() || expired {
            if !open.is_quiet() {
              warn!(
                "[{}] `reload_drain` is over with {} left on this connection; closing anyway.",
                carried.label(),
                open
              );
            }
            return self.close().await;
          }
        }
        _ => {}
      }

      let health: Vec<(bool, bool)> = carried
        .announced()
        .map(|c| c.runtime.health.report())
        .collect();
      // A verdict that flipped is worth a heartbeat now rather than up to 5s
      // later.
      if Instant::now() >= due || health != reported {
        reported = health;
        if !self.beat(&carried, &mut sent).await {
          return;
        }
        named_by.get_or_insert(sent);
        due = Instant::now() + HEARTBEAT;
      }

      let deadline = match closing {
        Closing::Announced { until, .. } => Some(until),
        Closing::Waiting { until } => until,
        Closing::No => None,
      };
      let waits_for_quiet = matches!(closing, Closing::Waiting { .. })
        || (closing == Closing::No && stop == Stop::WhenQuiet);
      let flipped = async {
        if flips.is_empty() {
          std::future::pending::<()>().await;
        } else {
          futures_util::future::select_all(flips).await;
        }
      };
      tokio::select! {
        _ = tokio::time::sleep_until(due.into()) => {}
        _ = flipped => {}
        _ = self.pongs.changed() => {}
        changed = self.members.changed(), if !members_gone => {
          members_gone = changed.is_err();
          // `changed` marks the value as seen, and the head of the loop asks
          // whether it is new.
          self.members.mark_changed();
        }
        changed = self.stop.changed(), if !stop_gone => stop_gone = changed.is_err(),
        _ = self.open.quiet(), if waits_for_quiet => {}
        _ = async {
          match deadline {
            Some(at) => tokio::time::sleep_until(at.into()).await,
            None => std::future::pending().await,
          }
        } => {}
      }
    }
  }

  /// Takes the supervisor's latest list onto this connection.
  fn follow_members(&mut self) {
    let members = self.members.borrow_and_update().clone();
    for member in members.iter() {
      member.probe.start();
    }
    let runtimes = self
      .runtimes
      .lock()
      .unwrap_or_else(|e| e.into_inner())
      .follow(&members);
    let next = self.carrier.carry(&self.set.borrow(), runtimes);
    self.set.send_replace(Arc::new(next));
  }

  /// Sends one heartbeat. `false` means the connection's writer is gone.
  async fn beat(&self, carried: &CarriedSet, sent: &mut u64) -> bool {
    // Everything self-reported in one heartbeat describes the same moment.
    let (rtt_ms, jitter_ms, reconnects) = self.health_report.link();
    let first = carried.current.first().map(|c| &c.runtime.spec);
    let ping = TunnelMessage::Ping {
      services: carried.announced().map(|c| c.declaration()).collect(),
      cpu_percent: self.health_report.cpu_percent(),
      rss_bytes: crate::health_report::rss_bytes(),
      rtt_ms,
      jitter_ms,
      reconnects: Some(reconnects),
      client_id: self.client_id.clone(),
      name: first.and_then(|s| s.client_name.clone()),
      timestamp: std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs(),
      version: Some(env!("CARGO_PKG_VERSION").to_string()),
      protocol: Some(PROTOCOL_VERSION),
      client_key: device_key::device_key(),
      drain_secs: Some(
        drain_budget(carried)
          .unwrap_or(REMOVED_SERVICE_DRAIN)
          .as_secs(),
      ),
    };
    let Ok(json) = serde_json::to_string(&ping) else {
      return true;
    };
    // Timed from the moment it is queued, which is the same queue every other
    // frame waits in: a round trip that excluded the writer's backlog would
    // report the link as healthy while the connection was the thing falling
    // behind.
    self.health_report.ping_sent();
    *sent += 1;
    self.tx.send(Message::Text(json.into())).await.is_ok()
  }

  /// Tells the server to send nothing new here, and hands what belongs to the
  /// process rather than to a visitor to the connection that takes over.
  async fn announce_draining(&self, carried: &CarriedSet) {
    info!(
      "[{}] Draining before closing this connection...",
      carried.label()
    );
    if let Some(task) = &self.otel_task {
      task.abort();
    }
    self.shared.messages.detach(&self.bus_key).await;
    self.shared.messages.unsubscribe_on(&self.tx).await;
    if let Ok(json) = serde_json::to_string(&TunnelMessage::Draining {}) {
      let _ = self.tx.send(Message::Text(json.into())).await;
    }
  }

  /// Ends the connection with a Close frame, so the server learns at once
  /// rather than when the operating system gets round to it. Dropping the
  /// socket is noticed immediately on a direct connection and minutes later
  /// through a proxy chain, and until then the server believed this connection
  /// alive, kept its slot and refused the replacement as one connection too
  /// many.
  async fn close(&self) {
    let _ = self.tx.send(Message::Close(None)).await;
    let _ = self.abort_tx.send(AbortReason::Requested).await;
  }
}

/// How long this connection may go on with what is open once it has been asked
/// to go: what the file says, and as long as it takes when the file says
/// nothing.
///
/// The connection closes once, so it is the longest any of its services asked
/// for: cutting one short to honour another's shorter number would end work
/// the file promised to let finish.
fn drain_budget(carried: &CarriedSet) -> Option<Duration> {
  carried
    .current
    .iter()
    .map(|c| c.runtime.spec.reload_drain)
    .reduce(|a, b| match (a, b) {
      (Some(a), Some(b)) => Some(a.max(b)),
      _ => None,
    })
    .flatten()
}

#[cfg(test)]
#[path = "heartbeat_tests.rs"]
mod tests;
