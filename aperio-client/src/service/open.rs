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

/// The requests one connection is answering, by id, so the server can call one
/// off: its visitor left, and nobody reads what the backend goes on sending.
#[derive(Debug, Default)]
pub(crate) struct Answering(std::sync::Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>);

impl Answering {
  /// Enters `id`, until the answer is dropped.
  pub(crate) fn begin(self: &Arc<Self>, id: &str) -> CalledOff {
    let (tx, asked) = tokio::sync::oneshot::channel();
    self.entries().insert(id.to_string(), tx);
    CalledOff {
      asked,
      id: id.to_string(),
      among: self.clone(),
    }
  }

  /// Calls `id` off. One that is not being answered (any more) is none of
  /// anybody's business.
  pub(crate) fn call_off(&self, id: &str) {
    if let Some(asked) = self.entries().remove(id) {
      let _ = asked.send(());
    }
  }

  fn entries(
    &self,
  ) -> std::sync::MutexGuard<'_, HashMap<String, tokio::sync::oneshot::Sender<()>>> {
    self.0.lock().unwrap_or_else(|e| e.into_inner())
  }
}

/// One request's end of [`Answering`].
#[derive(Debug)]
pub(crate) struct CalledOff {
  asked: tokio::sync::oneshot::Receiver<()>,
  id: String,
  among: Arc<Answering>,
}

impl CalledOff {
  /// Resolves when the server calls the request off.
  pub(crate) async fn wait(&mut self) {
    if (&mut self.asked).await.is_err() {
      std::future::pending::<()>().await;
    }
  }
}

impl Drop for CalledOff {
  fn drop(&mut self) {
    self.among.entries().remove(&self.id);
  }
}

/// The WebSockets open on one service, over every connection that carries it.
/// The limit on them is the service's, so neither a second connection nor a
/// changed configuration starts the count again.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sockets(Arc<SocketCount>);

#[derive(Debug, Default)]
struct SocketCount {
  open: AtomicUsize,
  /// When the log last said that the limit is reached.
  said: std::sync::Mutex<Option<Instant>>,
}

/// How often the log says that a service is at its limit. A visitor whose
/// socket is refused tries again, and so does every other one.
const LIMIT_NOTICE: Duration = Duration::from_secs(60);

impl Sockets {
  /// A place for one more socket until the answer is dropped, or `None` when
  /// `most` are open. Counted with no limit as well, so one that is set later
  /// knows what is already there.
  pub(crate) fn take(&self, most: Option<u32>) -> Option<SocketGuard> {
    let most = most.map_or(usize::MAX, |n| n as usize);
    let taken = &self.0.open;
    let mut open = taken.load(Ordering::SeqCst);
    while open < most {
      match taken.compare_exchange_weak(open, open + 1, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => return Some(SocketGuard(self.clone())),
        Err(now) => open = now,
      }
    }
    None
  }

  /// Whether a refusal is worth a line in the log.
  pub(crate) fn is_news(&self) -> bool {
    let mut said = self.0.said.lock().unwrap_or_else(|e| e.into_inner());
    let news = said.is_none_or(|at| at.elapsed() >= LIMIT_NOTICE);
    if news {
      *said = Some(Instant::now());
    }
    news
  }
}

/// One WebSocket's place in its service's count.
#[derive(Debug)]
pub(crate) struct SocketGuard(Sockets);

impl Drop for SocketGuard {
  fn drop(&mut self) {
    self.0.0.open.fetch_sub(1, Ordering::SeqCst);
  }
}

#[cfg(test)]
#[path = "open_tests.rs"]
mod tests;
