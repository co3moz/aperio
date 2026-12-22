//! One streamed upload between the tunnel and the backend.
//!
//! The tunnel's read loop is shared by every request on the connection and by
//! its heartbeat, so it cannot wait for one backend to read. What that backend
//! has not taken yet is held here instead: four megabytes for every upload,
//! and as much of a shared sixty-four as is free, which covers a backend busy
//! with something else for a few seconds. Only past that does the loop wait,
//! for as long as the tunnel can afford, and then it is the upload that is
//! given up and not the connection.
//!
//! The backend's `timeout` is counted from the last chunk it took. Counted
//! from the start, it failed every upload that takes longer than that.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures_util::Stream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, SemaphorePermit, mpsc};
use tokio::time::Instant;

/// What room is counted in.
const UNIT: usize = 1024;
/// Held for one upload whatever the others are doing.
const OWN_ROOM: usize = 4 * 1024 * 1024 / UNIT;
/// Shared by every upload of this process that needs more.
const SHARED_ROOM: usize = 64 * 1024 * 1024 / UNIT;

static SHARED: Semaphore = Semaphore::const_new(SHARED_ROOM);

/// A chunk nobody has taken yet, and the room it takes up until then.
struct Held {
  bytes: Bytes,
  _room: Room,
}

enum Room {
  Own { _permit: OwnedSemaphorePermit },
  Shared { _permit: SemaphorePermit<'static> },
}

/// What became of a chunk.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fed {
  Taken,
  /// The backend request is over.
  Gone,
  /// No room came free in the time the caller had.
  Full,
}

/// The read loop's end.
#[derive(Clone)]
pub(crate) struct UploadFeeder {
  tx: mpsc::UnboundedSender<Result<Held, std::io::Error>>,
  own: Arc<Semaphore>,
}

/// The backend request's end.
pub(crate) struct UploadBody {
  rx: mpsc::UnboundedReceiver<Result<Held, std::io::Error>>,
  progress: UploadProgress,
}

pub(crate) fn upload() -> (UploadFeeder, UploadBody) {
  let (tx, rx) = mpsc::unbounded_channel();
  let feeder = UploadFeeder {
    tx,
    own: Arc::new(Semaphore::new(OWN_ROOM)),
  };
  let progress = UploadProgress(Arc::new(Mutex::new(Instant::now())));
  (feeder, UploadBody { rx, progress })
}

impl UploadFeeder {
  /// Hands over one chunk, waiting at most `patience` for room.
  pub(crate) async fn feed(&self, bytes: Bytes, patience: Duration) -> Fed {
    let units = bytes.len().div_ceil(UNIT).clamp(1, OWN_ROOM) as u32;
    let room = if let Ok(permit) = self.own.clone().try_acquire_many_owned(units) {
      Room::Own { _permit: permit }
    } else if let Ok(permit) = SHARED.try_acquire_many(units) {
      Room::Shared { _permit: permit }
    } else {
      match tokio::time::timeout(patience, self.own.clone().acquire_many_owned(units)).await {
        Ok(Ok(permit)) => Room::Own { _permit: permit },
        _ => return Fed::Full,
      }
    };
    match self.tx.send(Ok(Held { bytes, _room: room })) {
      Ok(()) => Fed::Taken,
      Err(_) => Fed::Gone,
    }
  }

  /// Ends the body with an error, so the backend request fails instead of
  /// ending in a body that looks complete and is not.
  pub(crate) fn fail(&self, why: &'static str) {
    let _ = self.tx.send(Err(std::io::Error::other(why)));
  }
}

impl UploadBody {
  pub(crate) fn progress(&self) -> UploadProgress {
    self.progress.clone()
  }

  /// The body as the backend request reads it, which is what makes room.
  pub(crate) fn into_stream(self) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    futures_util::stream::unfold(self, |mut body| async move {
      let item = body.rx.recv().await?;
      body.progress.moved();
      Some((item.map(|held| held.bytes), body))
    })
  }
}

/// When the backend last took a chunk.
#[derive(Clone)]
pub(crate) struct UploadProgress(Arc<Mutex<Instant>>);

impl UploadProgress {
  fn moved(&self) {
    *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
  }

  fn last(&self) -> Instant {
    *self.0.lock().unwrap_or_else(|e| e.into_inner())
  }
}

/// Waits for `answer`, the backend's response head, for `limit` from now or
/// from the last chunk of `upload` it took. `None` when that has passed.
pub(crate) async fn answer_in_time<F: Future>(
  limit: Duration,
  upload: Option<&UploadProgress>,
  answer: F,
) -> Option<F::Output> {
  let mut since = Instant::now();
  tokio::pin!(answer);
  loop {
    if let Ok(answered) = tokio::time::timeout_at(since + limit, &mut answer).await {
      return Some(answered);
    }
    match upload.map(UploadProgress::last) {
      Some(moved) if moved > since => since = moved,
      _ => return None,
    }
  }
}

#[cfg(test)]
#[path = "upload_tests.rs"]
mod tests;
