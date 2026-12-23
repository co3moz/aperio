//! A request the server calls off in the middle of its answer: the backend is
//! let go of, and the place the request had is free.

use super::*;
use crate::service::tests::{connect, test_shared, test_spec};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A backend whose `/events` never ends and never says more than its first
/// event, and which answers everything else at once. The second value resolves
/// when an event stream's connection has been closed on it.
async fn backend() -> (String, mpsc::UnboundedReceiver<()>) {
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let target = format!("http://{}", listener.local_addr().unwrap());
  let (closed_tx, closed) = mpsc::unbounded_channel();
  tokio::spawn(async move {
    while let Ok((mut stream, _)) = listener.accept().await {
      let closed_tx = closed_tx.clone();
      tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).await.unwrap_or(0);
        if !buf[..n].starts_with(b"GET /events") {
          let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok")
            .await;
          return;
        }
        let _ = stream
          .write_all(
            b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n9\r\ndata: 1\n\n\r\n",
          )
          .await;
        while stream.read(&mut buf).await.is_ok_and(|n| n > 0) {}
        let _ = closed_tx.send(());
      });
    }
  });
  (target, closed)
}

#[tokio::test]
async fn a_request_called_off_lets_go_of_the_backend_and_of_its_place() {
  let (target, mut closed) = backend().await;
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("ws://{}/", listener.local_addr().unwrap());
  let mut spec = test_spec(&url, &target);
  spec.max_concurrent = Some(1);
  let connection = connect(vec![spec], test_shared());
  let (stream, _) = listener.accept().await.unwrap();
  let (mut to_client, mut from_client) = crate::accept_paired(stream).await.unwrap().split();
  // What the client says about each request, as `<id> <message>`.
  let (said_tx, mut said) = mpsc::unbounded_channel::<String>();
  tokio::spawn(async move {
    while let Some(Ok(frame)) = from_client.next().await {
      let line = match frame {
        Message::Text(text) => match serde_json::from_str(&text) {
          Ok(TunnelMessage::ResponseStart { id, .. }) => format!("{id} started"),
          Ok(TunnelMessage::ResponseAbort { id }) => format!("{id} aborted"),
          _ => continue,
        },
        Message::Binary(frame) => match decode_binary_frame(&frame) {
          Some((FRAME_RESPONSE_FULL | FRAME_RESPONSE_FULL_ZLIB, id, _)) => format!("{id} answered"),
          _ => continue,
        },
        _ => continue,
      };
      let _ = said_tx.send(line);
    }
  });
  let mut hears = async |wanted: &str| {
    let line = tokio::time::timeout(Duration::from_secs(5), said.recv()).await;
    assert_eq!(line.expect(wanted).as_deref(), Some(wanted));
  };
  let request = |id: &str, uri: &str| TunnelMessage::Request {
    service: None,
    id: id.to_string(),
    method: "GET".to_string(),
    uri: uri.to_string(),
    headers: vec![],
    body: None,
  };
  let mut say = async |message: TunnelMessage| {
    let json = serde_json::to_string(&message).unwrap();
    to_client.send(Message::Text(json.into())).await.unwrap();
  };

  say(request("events", "/events")).await;
  hears("events started").await;
  // The one place there is has been taken.
  say(request("next", "/")).await;
  tokio::time::sleep(Duration::from_millis(200)).await;
  assert!(closed.try_recv().is_err());

  // Nobody the client knows, and then the one whose visitor left.
  say(TunnelMessage::ResponseAbort {
    id: "unknown".to_string(),
  })
  .await;
  say(TunnelMessage::ResponseAbort {
    id: "events".to_string(),
  })
  .await;
  hears("events aborted").await;
  hears("next answered").await;
  tokio::time::timeout(Duration::from_secs(5), closed.recv())
    .await
    .expect("the backend's connection was closed")
    .unwrap();
  connection.stop.send_replace(Stop::Finish);
}
