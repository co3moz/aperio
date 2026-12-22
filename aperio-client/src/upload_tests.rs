//! What this pins down: a backend that stops reading for a while keeps its
//! upload and does not hold up the tunnel, room is given back as it reads, and
//! its time to answer runs from the last chunk it took.
//!
//! One test, because the shared room is the process's: two at once would take
//! it from each other.

use super::*;
use futures_util::StreamExt;

const PATIENCE: Duration = Duration::from_secs(2);
const LIMIT: Duration = Duration::from_secs(30);
const MB: usize = 1024 * 1024;

fn chunk() -> Bytes {
  Bytes::from(vec![7u8; MB])
}

#[tokio::test(start_paused = true)]
async fn a_backend_that_is_busy_for_a_while_keeps_its_upload() {
  let (feeder, body) = upload();
  // Sixty megabytes with nobody reading, and the loop is never kept waiting.
  let start = Instant::now();
  for _ in 0..60 {
    assert_eq!(feeder.feed(chunk(), PATIENCE).await, Fed::Taken);
  }
  assert_eq!(start.elapsed(), Duration::ZERO);

  // Another upload still has the room that is its own, so one busy backend
  // cannot fail everybody else's.
  let (other, other_body) = upload();
  for _ in 0..4 {
    assert_eq!(other.feed(chunk(), PATIENCE).await, Fed::Taken);
  }
  drop(other_body);

  // Room does run out, and then the wait is the tunnel's to bound.
  for _ in 0..8 {
    assert_eq!(feeder.feed(chunk(), PATIENCE).await, Fed::Taken);
  }
  assert_eq!(start.elapsed(), Duration::ZERO);
  assert_eq!(feeder.feed(chunk(), PATIENCE).await, Fed::Full);
  assert_eq!(start.elapsed(), PATIENCE);

  // Reading makes room again, and nothing was lost or reordered.
  let mut stream = Box::pin(body.into_stream());
  for _ in 0..4 {
    assert_eq!(stream.next().await.unwrap().unwrap().len(), MB);
  }
  assert_eq!(feeder.feed(chunk(), PATIENCE).await, Fed::Taken);
  feeder.fail("over");
  let mut rest = 0;
  let end = loop {
    match stream.next().await {
      Some(Ok(bytes)) => rest += bytes.len(),
      end => break end,
    }
  };
  assert_eq!(rest, 65 * MB);
  assert!(
    matches!(end, Some(Err(_))),
    "it does not end as if complete"
  );

  // Everything is given back, and a request that is over says so.
  drop(stream);
  assert_eq!(SHARED.available_permits(), SHARED_ROOM);
  assert_eq!(feeder.feed(chunk(), PATIENCE).await, Fed::Gone);
}

#[tokio::test(start_paused = true)]
async fn the_time_to_answer_starts_over_while_the_backend_reads() {
  let (feeder, body) = upload();
  let progress = body.progress();
  let backend = async move {
    let mut stream = Box::pin(body.into_stream());
    while stream.next().await.is_some() {}
    tokio::time::sleep(Duration::from_secs(20)).await;
    "answered"
  };
  tokio::spawn(async move {
    for _ in 0..100 {
      tokio::time::sleep(Duration::from_secs(1)).await;
      feeder.feed(Bytes::from_static(b"x"), PATIENCE).await;
    }
  });
  let start = Instant::now();
  let answer = answer_in_time(LIMIT, Some(&progress), backend).await;
  assert_eq!(answer, Some("answered"));
  assert_eq!(start.elapsed().as_secs(), 120);
}

#[tokio::test(start_paused = true)]
async fn a_backend_that_stops_reading_or_never_answers_runs_out_of_time() {
  let start = Instant::now();
  let never = std::future::pending::<()>;
  assert_eq!(answer_in_time(LIMIT, None, never()).await, None);
  assert_eq!(start.elapsed(), LIMIT);

  let (feeder, body) = upload();
  let progress = body.progress();
  feeder.feed(Bytes::from_static(b"x"), PATIENCE).await;
  let start = Instant::now();
  assert_eq!(answer_in_time(LIMIT, Some(&progress), never()).await, None);
  assert_eq!(start.elapsed(), LIMIT);
  drop(body);
}
