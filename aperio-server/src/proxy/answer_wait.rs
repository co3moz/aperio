//! How long a dispatched request waits for the client's answer, and from when.
//!
//! The wait is the client's: `gateway.response_timeout`, or what the route or
//! the service says instead. While the visitor is still uploading there is
//! nothing to answer yet, and counted from the dispatch the same thirty
//! seconds failed every upload that takes longer than that, however steadily
//! it moved.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::state::AppState;

/// What an upload has to move in one wait to be given another. A few hundred
/// bytes a second, which no real upload is under: what this turns away is a
/// request kept open by a byte now and then, each holding one of
/// `limits.concurrent_requests`.
const UPLOAD_MOVES: u64 = 16 * 1024;

/// How long the client serving this route has to answer, most specific first:
/// the most specific matching site's `timeout`, then what the serving client
/// declared for the service, then `gateway.response_timeout`. The route wins
/// over the service because it is the operator's own server-side
/// configuration, while the service value is announced by the client.
///
/// A declared 0 means "use the global value", not a zero-second timeout that
/// would fail every request instantly.
pub(crate) fn answer_within(
  state: &AppState,
  host: Option<&str>,
  path: &str,
  declared: Option<u64>,
) -> Duration {
  let config = state.config();
  config
    .sites
    .timeout_for(host, path)
    .or(declared.filter(|s| *s > 0))
    .map(Duration::from_secs)
    .unwrap_or(config.gateway_response_timeout)
}

/// An upload on its way to the client while its request is waited for.
pub(crate) struct Upload {
  /// Bytes handed to the client so far.
  pub(crate) relayed: Arc<AtomicU64>,
  /// Resolves, either way, once the last of them has been, or the upload was
  /// given up: whoever relays it holds the other end.
  pub(crate) done: tokio::sync::oneshot::Receiver<()>,
}

/// Completes when the client has had `limit` to answer and has not: from now,
/// or from the end of the upload for as long as that keeps moving.
pub(crate) async fn answer_overdue(limit: Duration, upload: Option<Upload>) {
  if let Some(Upload { relayed, mut done }) = upload {
    loop {
      let before = relayed.load(Ordering::Relaxed);
      if tokio::time::timeout(limit, &mut done).await.is_ok() {
        break;
      }
      if relayed.load(Ordering::Relaxed) - before < UPLOAD_MOVES {
        return;
      }
    }
  }
  tokio::time::sleep(limit).await;
}

#[cfg(test)]
#[path = "answer_wait_tests.rs"]
mod tests;
