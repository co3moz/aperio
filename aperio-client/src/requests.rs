//! The last requests, for a program that shows them to somebody.
//!
//! Kept only for a client that another program runs (`--events`), and handed
//! over when that program asks: a line of output for every request would cost
//! a busy service more than the request does. What the server answers from its
//! cache never gets here, so it is not among them. A WebSocket is one
//! request, answered when it opens.

use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// How many are kept, over all services.
const KEPT: usize = 200;

/// The longest path that is kept. What somebody reads fits in this, and what
/// a visitor may send does not have to.
const LONGEST_PATH: usize = 300;

/// One request a visitor made.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Request {
  /// Counts up, so that a reader who asks again can tell which are new.
  pub(crate) id: u64,
  pub(crate) service: String,
  /// When it came in, in milliseconds since 1970.
  pub(crate) at: u64,
  pub(crate) method: String,
  /// The path with its query, as the visitor sent it.
  pub(crate) path: String,
  /// The visitor's address, when a proxy in front of the server says it.
  pub(crate) visitor: Option<String>,
  /// What was answered. `None` while it is not, and for good when the visitor
  /// left before that.
  pub(crate) status: Option<u16>,
  /// Milliseconds until the answer began.
  pub(crate) took: Option<u64>,
}

#[derive(Default)]
struct Recent {
  next: u64,
  /// Ordered by id, without gaps.
  kept: VecDeque<Request>,
}

static WANTED: AtomicBool = AtomicBool::new(false);
static RECENT: Mutex<Recent> = Mutex::new(Recent {
  next: 0,
  kept: VecDeque::new(),
});

tokio::task_local! {
  /// The request the current task is answering.
  static CURRENT: Watched;
}

struct Watched {
  id: u64,
  since: Instant,
}

/// Starts keeping requests, for the life of the process.
pub(crate) fn keep() {
  WANTED.store(true, Ordering::Relaxed);
}

pub(crate) fn recent() -> Vec<Request> {
  lock().kept.iter().cloned().collect()
}

fn lock() -> MutexGuard<'static, Recent> {
  RECENT.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a request is told apart by, taken before it is answered.
pub(crate) struct Asked<'a> {
  pub(crate) service: &'a str,
  pub(crate) method: &'a str,
  pub(crate) uri: &'a str,
  pub(crate) headers: &'a [(String, String)],
}

impl Asked<'_> {
  /// Keeps the request, or does nothing in a client nobody asks.
  pub(crate) fn keep(&self) -> Kept {
    Kept(WANTED.load(Ordering::Relaxed).then(|| lock().begin(self)))
  }
}

/// A request that is kept, to be answered by [`watch`].
pub(crate) struct Kept(Option<u64>);

/// Runs `answering`, in which [`answered`] is about the request that was kept.
pub(crate) async fn watch<T>(kept: Kept, answering: impl Future<Output = T>) -> T {
  let Kept(Some(id)) = kept else {
    return answering.await;
  };
  let since = Instant::now();
  CURRENT.scope(Watched { id, since }, answering).await
}

/// The current request is answered with this status. Said where the answer
/// begins, which for a stream is long before it ends. Only the first counts.
pub(crate) fn answered(status: u16) {
  let _ = CURRENT.try_with(|watched| {
    let took = watched.since.elapsed().as_millis() as u64;
    lock().answer(watched.id, status, took);
  });
}

impl Recent {
  fn begin(&mut self, asked: &Asked) -> u64 {
    let id = self.next;
    self.next += 1;
    if self.kept.len() == KEPT {
      self.kept.pop_front();
    }
    self.kept.push_back(Request {
      id,
      service: asked.service.to_string(),
      at: SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64,
      method: asked.method.to_string(),
      path: asked.uri.chars().take(LONGEST_PATH).collect(),
      visitor: visitor(asked.headers),
      status: None,
      took: None,
    });
    id
  }

  /// Nothing happens to one that has made room for others by now.
  fn answer(&mut self, id: u64, status: u16, took: u64) {
    let first = self.kept.front().map_or(0, |r| r.id);
    let at = id.checked_sub(first).and_then(|n| usize::try_from(n).ok());
    if let Some(request) = at.and_then(|at| self.kept.get_mut(at))
      && request.status.is_none()
    {
      request.status = Some(status);
      request.took = Some(took);
    }
  }
}

/// Who is asking, by the headers that whatever stands in front of the server
/// writes. For somebody to read: a visitor can write them as well.
fn visitor(headers: &[(String, String)]) -> Option<String> {
  let value = |name: &str| {
    let found = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name));
    found.map(|(_, v)| v.split(',').next().unwrap_or_default().trim())
  };
  // A CDN knows better than the proxy behind it, which sees the CDN.
  let said = ["cf-connecting-ip", "x-forwarded-for", "x-real-ip"]
    .iter()
    .find_map(|name| value(name).filter(|v| !v.is_empty()));
  said.map(str::to_string)
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod tests;
