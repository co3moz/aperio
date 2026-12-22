//! What is open on one connection: the requests it is answering and the
//! long-lived streams it relays. A connection that has been asked to go counts
//! both, and closes when there is nothing left.
//!
//! The streams used not to be counted. A reload waited for the requests in
//! flight and then closed the socket, so every WebSocket and TCP session on it
//! ended the moment the last request did, however long `reload_drain` was.

use super::*;

/// The counts, and a way to wait for them to reach zero.
#[derive(Debug)]
pub(crate) struct OpenWork(watch::Sender<Counts>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
  pub(crate) requests: usize,
  /// WebSockets, TCP streams and UDP relays.
  pub(crate) streams: usize,
}

impl Counts {
  pub(crate) fn is_quiet(self) -> bool {
    self.requests == 0 && self.streams == 0
  }
}

impl std::fmt::Display for Counts {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(
      f,
      "{} request(s) and {} open stream(s)",
      self.requests, self.streams
    )
  }
}

impl Default for OpenWork {
  fn default() -> Self {
    OpenWork(watch::channel(Counts::default()).0)
  }
}

impl OpenWork {
  pub(crate) fn counts(&self) -> Counts {
    *self.0.borrow()
  }

  /// Resolves while nothing is open.
  pub(crate) async fn quiet(&self) {
    let _ = self.0.subscribe().wait_for(|c| c.is_quiet()).await;
  }

  /// Counts a stream in, until the guard is dropped.
  pub(crate) fn stream(self: &Arc<Self>) -> StreamGuard {
    self.0.send_modify(|c| c.streams += 1);
    StreamGuard(self.clone())
  }
}

/// One stream's place in the count.
pub(crate) struct StreamGuard(Arc<OpenWork>);

impl Drop for StreamGuard {
  fn drop(&mut self) {
    self.0.0.send_modify(|c| c.streams -= 1);
  }
}

/// One proxied request's place in the in-flight counts: the process's, which
/// the shutdown drain and the idle clock read, and the connection's, which its
/// own closing waits on (`planned_features.md` #156). Taken when the request
/// is accepted and given back when this is dropped, so a panic on the
/// forwarding path gives it back too; the bare `fetch_sub` at the end of the
/// task it replaced did not, and one leaked count made every later drain wait
/// out its whole budget.
///
/// A stream is not in the process's count: a shutdown would then wait its
/// whole budget for sockets that have no reason to end.
pub(crate) struct InflightGuard {
  process: Arc<AtomicUsize>,
  connection: Arc<OpenWork>,
}

impl InflightGuard {
  pub(crate) fn enter(process: Arc<AtomicUsize>, connection: Arc<OpenWork>) -> InflightGuard {
    process.fetch_add(1, Ordering::SeqCst);
    connection.0.send_modify(|c| c.requests += 1);
    InflightGuard {
      process,
      connection,
    }
  }
}

impl Drop for InflightGuard {
  fn drop(&mut self) {
    self.process.fetch_sub(1, Ordering::SeqCst);
    self.connection.0.send_modify(|c| c.requests -= 1);
  }
}

#[cfg(test)]
#[path = "open_tests.rs"]
mod tests;
