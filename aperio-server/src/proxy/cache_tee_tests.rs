//! When a body on its way to a visitor is let go of: as soon as the visitor
//! is, unless the rest of it is wanted without them.

use super::*;

type Chunks = tokio::sync::mpsc::Sender<Result<BodyFrame, std::io::Error>>;

/// An origin that has sent one chunk and gone quiet, and the visitor's body.
async fn a_quiet_origin(finish_alone: Option<Duration>) -> (Chunks, Body) {
  let (origin, chunk_rx) = tokio::sync::mpsc::channel(8);
  let delivery = Delivery {
    cut: None,
    finish_alone,
  };
  let body = deliver(chunk_rx, None, delivery, None, None);
  origin
    .send(Ok(BodyFrame::Data(vec![1].into())))
    .await
    .unwrap();
  // On its way to the visitor before anything else happens.
  tokio::time::sleep(Duration::from_millis(50)).await;
  (origin, body)
}

#[tokio::test]
async fn a_visitor_leaving_a_quiet_origin_lets_go_of_it() {
  let (origin, body) = a_quiet_origin(None).await;
  assert!(!origin.is_closed(), "somebody is reading");
  drop(body);
  tokio::time::timeout(Duration::from_secs(2), origin.closed())
    .await
    .expect("nobody is left to read it");
}

#[tokio::test]
async fn a_body_wanted_without_its_visitor_gets_the_time_it_was_given() {
  let (origin, body) = a_quiet_origin(Some(Duration::from_millis(900))).await;
  drop(body);
  tokio::time::sleep(Duration::from_millis(500)).await;
  assert!(!origin.is_closed(), "the origin may still go on");
  tokio::time::timeout(Duration::from_secs(2), origin.closed())
    .await
    .expect("and is given up on when it does not");
}
