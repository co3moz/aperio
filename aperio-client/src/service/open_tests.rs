//! The two counts a closing connection waits on, and that a stream is not in
//! the one a process shutdown waits on.

use super::*;

#[tokio::test]
async fn a_connection_is_quiet_when_its_requests_and_its_streams_are_done() {
  let process = Arc::new(AtomicUsize::new(0));
  let open = Arc::new(OpenWork::default());
  open.quiet().await;

  let request = InflightGuard::enter(process.clone(), open.clone());
  let socket = open.stream();
  assert_eq!(
    open.counts(),
    Counts {
      requests: 1,
      streams: 1
    }
  );
  // A shutdown waits for requests: a WebSocket has no reason to end.
  assert_eq!(process.load(Ordering::SeqCst), 1);

  let waiting = {
    let open = open.clone();
    tokio::spawn(async move { open.quiet().await })
  };
  drop(request);
  assert_eq!(process.load(Ordering::SeqCst), 0);
  tokio::time::sleep(Duration::from_millis(50)).await;
  assert!(!waiting.is_finished(), "the socket is still open");
  drop(socket);
  tokio::time::timeout(Duration::from_secs(2), waiting)
    .await
    .expect("woken by the last stream ending")
    .unwrap();
}
