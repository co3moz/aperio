//! Stopping must wake a sleeping thread and join it, and nothing new may
//! start afterwards: the library is about to be unloaded.

use super::*;
use std::sync::Arc;

#[test]
fn stopping_wakes_a_sleeping_thread_and_joins_it() {
  let workers = Arc::new(Workers::default());
  let w = workers.clone();
  let started = std::time::Instant::now();
  workers.spawn(move || {
    assert!(!w.sleep(Duration::from_secs(60)));
  });
  workers.stop_and_join();
  assert!(started.elapsed() < Duration::from_secs(10));
  assert!(!workers.sleep(Duration::from_secs(60)), "stays stopped");
  let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
  let r = ran.clone();
  workers.spawn(move || r.store(true, std::sync::atomic::Ordering::SeqCst));
  workers.stop_and_join();
  assert!(
    !ran.load(std::sync::atomic::Ordering::SeqCst),
    "nothing starts once stopping"
  );
}

#[test]
fn a_running_module_sleeps_the_whole_delay() {
  let workers = Workers::default();
  let started = std::time::Instant::now();
  assert!(workers.sleep(Duration::from_millis(30)));
  assert!(started.elapsed() >= Duration::from_millis(30));
}
