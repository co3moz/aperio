//! What this pins down: whose number the wait for an answer is, and that an
//! upload is not part of it while it moves.

use super::*;
use crate::test_support::*;
use tokio::time::Instant;

const LIMIT: Duration = Duration::from_secs(30);

#[test]
fn the_route_wins_over_the_service_and_the_service_over_the_server() {
  let mut config = test_config();
  config.gateway_response_timeout = LIMIT;
  config.sites = crate::sites::Sites::compile(&[aperio_config::Site {
    hostname: "slow.test".to_string(),
    timeout: Some(aperio_config::units::Span::secs(120)),
    ..Default::default()
  }])
  .unwrap();
  let state = test_state_with(config);
  let wait = |host, declared| answer_within(&state, Some(host), "/x", declared).as_secs();
  assert_eq!(wait("app.test", None), 30);
  assert_eq!(wait("app.test", Some(0)), 30);
  assert_eq!(wait("app.test", Some(300)), 300);
  assert_eq!(wait("slow.test", Some(300)), 120);
}

fn upload() -> (Arc<AtomicU64>, tokio::sync::oneshot::Sender<()>, Upload) {
  let relayed = Arc::new(AtomicU64::new(0));
  let (finished, done) = tokio::sync::oneshot::channel();
  let upload = Upload {
    relayed: relayed.clone(),
    done,
  };
  (relayed, finished, upload)
}

#[tokio::test(start_paused = true)]
async fn without_an_upload_the_wait_starts_at_once() {
  let start = Instant::now();
  answer_overdue(LIMIT, None).await;
  assert_eq!(start.elapsed().as_secs(), 30);
}

/// Forty seconds of upload used to be a `504` at thirty.
#[tokio::test(start_paused = true)]
async fn a_moving_upload_does_not_spend_the_clients_time() {
  let (relayed, finished, upload) = upload();
  let start = Instant::now();
  tokio::spawn(async move {
    for _ in 0..200 {
      tokio::time::sleep(Duration::from_secs(1)).await;
      relayed.fetch_add(10_000, Ordering::Relaxed);
    }
    drop(finished);
  });
  answer_overdue(LIMIT, Some(upload)).await;
  assert_eq!(start.elapsed().as_secs(), 200 + 30);
}

#[tokio::test(start_paused = true)]
async fn an_upload_that_only_trickles_is_overdue() {
  let (relayed, _finished, upload) = upload();
  let start = Instant::now();
  tokio::spawn(async move {
    loop {
      tokio::time::sleep(Duration::from_secs(1)).await;
      relayed.fetch_add(1, Ordering::Relaxed);
    }
  });
  answer_overdue(LIMIT, Some(upload)).await;
  assert_eq!(start.elapsed().as_secs(), 30);
}
