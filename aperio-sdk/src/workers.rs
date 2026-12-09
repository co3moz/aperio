//! Background threads a module owns.
//!
//! A module's threads run code of the module's library, so the library must
//! not be unloaded while one is alive. [`Workers`] keeps every handle; a
//! module calls [`Workers::stop_and_join`] from its `Drop` (which runs inside
//! `destroy`, before the host unloads the library), and its threads use
//! [`Workers::sleep`] for every wait so that stopping wakes them at once.

use std::sync::{Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Default)]
pub struct Workers {
  stopping: Mutex<bool>,
  wake: Condvar,
  handles: Mutex<Vec<JoinHandle<()>>>,
}

impl Workers {
  /// Waits `delay`, or less if the module stops; `false` when it is stopping.
  pub fn sleep(&self, delay: Duration) -> bool {
    let Ok(guard) = self.stopping.lock() else {
      return false;
    };
    match self
      .wake
      .wait_timeout_while(guard, delay, |stopping| !*stopping)
    {
      Ok((guard, _)) => !*guard,
      Err(_) => false,
    }
  }

  /// Whether [`Workers::stop_and_join`] has been called.
  pub fn stopping(&self) -> bool {
    self.stopping.lock().map(|g| *g).unwrap_or(true)
  }

  /// Runs `work` on a thread of its own, kept until it is joined. Does
  /// nothing once stopping.
  pub fn spawn(&self, work: impl FnOnce() + Send + 'static) {
    if self.stopping() {
      return;
    }
    if let Ok(mut handles) = self.handles.lock() {
      handles.retain(|h| !h.is_finished());
      handles.push(std::thread::spawn(work));
    }
  }

  /// Wakes every sleeping thread with `false` and joins them all.
  pub fn stop_and_join(&self) {
    if let Ok(mut stopping) = self.stopping.lock() {
      *stopping = true;
    }
    self.wake.notify_all();
    let handles = self
      .handles
      .lock()
      .map(|mut h| std::mem::take(&mut *h))
      .unwrap_or_default();
    for handle in handles {
      let _ = handle.join();
    }
  }
}

#[cfg(test)]
#[path = "workers_tests.rs"]
mod tests;
