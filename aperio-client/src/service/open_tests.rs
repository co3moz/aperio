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

#[test]
fn a_service_takes_as_many_sockets_as_it_may_and_one_more_when_one_goes() {
  let sockets = Sockets::default();
  // Counted before there is a limit, so one written later knows about them.
  let first = sockets.take(None).unwrap();
  // A second connection of the service counts into the same number.
  let elsewhere = sockets.clone();
  let second = elsewhere.take(Some(2)).unwrap();
  assert!(sockets.take(Some(2)).is_none());
  // Lowered below what is open: nobody is thrown out, and nobody gets in.
  assert!(sockets.take(Some(1)).is_none());
  drop(first);
  assert!(sockets.take(Some(1)).is_none());
  let third = sockets.take(Some(2)).unwrap();
  drop((second, third));
  assert!(sockets.take(Some(1)).is_some());
}

#[test]
fn a_service_at_its_limit_says_so_once_and_not_for_every_visitor() {
  let sockets = Sockets::default();
  assert!(sockets.is_news());
  assert!(!sockets.is_news());
}

#[tokio::test]
async fn a_request_is_called_off_while_it_is_answered_and_not_after() {
  let answering = Arc::new(Answering::default());
  let mut one = answering.begin("one");
  let mut two = answering.begin("two");
  answering.call_off("one");
  tokio::time::timeout(Duration::from_secs(2), one.wait())
    .await
    .expect("called off");
  assert!(
    tokio::time::timeout(Duration::from_millis(50), two.wait())
      .await
      .is_err(),
    "the other one goes on"
  );
  drop((one, two));
  assert!(answering.entries().is_empty());
  answering.call_off("two");
}
