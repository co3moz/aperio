//! Bodies that do not fit in one frame: the coalescer's partial and full
//! frames, the threshold that depends on what the peer can take, streaming in
//! both directions, and the two caps that refuse a body rather than truncating
//! it silently.

use super::super::http_tests::*;
use super::*;

#[tokio::test]
async fn test_handle_incoming_request_streams_large_body() {
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  use tokio::net::TcpListener;

  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let port = listener.local_addr().unwrap().port();
  let target_url = format!("http://127.0.0.1:{}", port);

  // Body larger than STREAM_THRESHOLD (256 KB) → must be streamed.
  let body_size = 600 * 1024;

  tokio::spawn(async move {
    if let Ok((mut socket, _)) = listener.accept().await {
      let mut buf = [0; 1024];
      let _ = socket.read(&mut buf).await.unwrap();
      let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\n\r\n",
        body_size
      );
      socket.write_all(header.as_bytes()).await.unwrap();
      let payload = vec![0xABu8; body_size];
      socket.write_all(&payload).await.unwrap();
      // Do NOT shutdown here: on Windows, queueing a FIN while the tail of
      // the payload is still undelivered (peer window transiently zero) puts
      // the closing connection into zero-window probing, and the stack
      // aborts it with a RST after ~5 probes (~19 s), truncating the body.
      // Keep the socket fully open and wait for the peer to finish reading;
      // the task (and socket) is dropped when the test runtime shuts down.
      let mut sink = [0u8; 1024];
      while matches!(socket.read(&mut sink).await, Ok(n) if n > 0) {}
    }
  });

  let (tx, mut rx) = mpsc::channel::<Message>(256);
  let ctx = ForwardContext {
    max_response_body_size: 10 * 1024 * 1024,
    ..test_ctx(&target_url, tx)
  };
  let result = handle_incoming_request(
    &ctx,
    ForwardRequest {
      id: "req-stream-1".to_string(),
      method: "GET".to_string(),
      uri: "/big".to_string(),
      headers: vec![],
      body: None,
      raw_body: None,
    },
    None,
  )
  .await;

  // Streamed responses return None; the messages went through the channel.
  assert!(result.is_none(), "large body should be streamed");

  let mut got_start = false;
  let mut got_end = false;
  let mut total_bytes = 0usize;
  while let Some(frame) = rx.recv().await {
    match crate::protocol::decode_sent(&frame).unwrap() {
      TunnelMessage::ResponseStart { id, status, .. } => {
        assert_eq!(id, "req-stream-1");
        assert_eq!(status, 200);
        got_start = true;
      }
      TunnelMessage::ResponseChunk { data, .. } => {
        assert!(got_start, "chunk before start");
        total_bytes += BASE64_STANDARD.decode(data).unwrap().len();
      }
      TunnelMessage::ResponseEnd { .. } => {
        got_end = true;
        break;
      }
      other => panic!("unexpected message: {:?}", other),
    }
  }
  assert!(got_start && got_end);
  assert_eq!(total_bytes, body_size);
}

#[tokio::test]
async fn test_streamed_request_body_forwarded() {
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  use tokio::net::TcpListener;
  use tokio::sync::oneshot;

  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let port = listener.local_addr().unwrap().port();
  let target_url = format!("http://127.0.0.1:{}", port);
  let (tx, rx) = oneshot::channel::<String>();

  tokio::spawn(async move {
    let _tx = tx;
    if let Ok((mut socket, _)) = listener.accept().await {
      let mut buf = vec![0u8; 4096];
      let n = socket.read(&mut buf).await.unwrap();
      let req_str = String::from_utf8_lossy(&buf[..n]).to_string();
      let _ = _tx.send(req_str);
      let response = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
      let _ = socket.write_all(response.as_bytes()).await;
    }
  });

  // Feed the request body through the streamed-body channel.
  let (btx, brx) = crate::upload::upload();
  btx
    .feed(b"stream-".to_vec().into(), Default::default())
    .await;
  btx
    .feed(b"payload".to_vec().into(), Default::default())
    .await;
  drop(btx);

  let (tunnel_tx, mut tunnel_rx) = mpsc::channel::<Message>(64);
  let ctx = test_ctx(&target_url, tunnel_tx);
  let result = answered(
    &mut tunnel_rx,
    handle_incoming_request(
      &ctx,
      ForwardRequest {
        id: "req-sbody".to_string(),
        method: "POST".to_string(),
        uri: "/upload".to_string(),
        headers: vec![],
        body: None,
        raw_body: None,
      },
      Some(brx),
    ),
  )
  .await
  .expect("expected buffered response");

  let observed = rx.await.unwrap();
  // The body arrives chunk-encoded (transfer-encoding: chunked); assert both
  // parts reached the backend.
  assert!(
    observed.contains("transfer-encoding: chunked")
      && observed.contains("stream-")
      && observed.contains("payload"),
    "streamed body must reach the backend, got: {observed}"
  );
  let TunnelMessage::Response { status, .. } = result else {
    panic!("Expected Response variant");
  };
  assert_eq!(status, 200);
}

#[tokio::test]
async fn test_stream_truncated_at_limit() {
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  use tokio::net::TcpListener;

  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let port = listener.local_addr().unwrap().port();
  let target_url = format!("http://127.0.0.1:{}", port);
  let body_size = 600 * 1024;

  tokio::spawn(async move {
    if let Ok((mut socket, _)) = listener.accept().await {
      let mut buf = [0; 1024];
      let _ = socket.read(&mut buf).await.unwrap();
      // No length: one that is declared is refused before a byte of it goes
      // out, and this is about a body found out to be too large on the way.
      let header =
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\n\r\n";
      socket.write_all(header.as_bytes()).await.unwrap();
      // Written in paced slices so the client genuinely reads several chunks:
      // sent back to back they arrive coalesced into a couple of large ones,
      // and then the cap is passed before streaming ever starts, which is the
      // other test's case rather than this one's.
      let payload = vec![0xCDu8; body_size];
      for part in payload.chunks(32 * 1024) {
        if socket.write_all(part).await.is_err() {
          break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
      }
      let mut sink = [0u8; 1024];
      while matches!(socket.read(&mut sink).await, Ok(n) if n > 0) {}
    }
  });

  let (tx, mut rx) = mpsc::channel::<Message>(256);
  // Above the 256 KB streaming threshold and below the payload, so the
  // response is already streaming when it passes the cap. Below the threshold
  // the cap is reached while still buffering, and nothing has been sent yet:
  // that case is a clean refusal, and it is the test below this one.
  let ctx = ForwardContext {
    max_response_body_size: 400 * 1024,
    ..test_ctx(&target_url, tx)
  };
  let result = handle_incoming_request(
    &ctx,
    ForwardRequest {
      id: "req-trunc".to_string(),
      method: "GET".to_string(),
      uri: "/big".to_string(),
      headers: vec![],
      body: None,
      raw_body: None,
    },
    None,
  )
  .await;
  assert!(result.is_none(), "large body streams, got {result:?}");

  let mut got_abort = false;
  while let Some(frame) = rx.recv().await {
    if let Some(TunnelMessage::ResponseAbort { .. }) = crate::protocol::decode_sent(&frame) {
      got_abort = true;
      break;
    }
  }
  assert!(
    got_abort,
    "a truncated stream must terminate with ResponseAbort, not a clean ResponseEnd"
  );
}

/// An 80 MB file behind a 50 MB limit used to reach the visitor as a `200`
/// that stopped at 50 MB, although its length was known from the start.
#[tokio::test]
async fn a_response_that_declares_too_much_is_refused_before_it_starts() {
  use tokio::io::{AsyncReadExt, AsyncWriteExt};

  for (method, expected) in [("GET", 502), ("HEAD", 200)] {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
      let (mut socket, _) = listener.accept().await.unwrap();
      let mut buf = [0; 1024];
      let _ = socket.read(&mut buf).await.unwrap();
      // The head alone: an answer that needed any of the body would hang.
      socket
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 81588685\r\n\r\n")
        .await
        .unwrap();
      while matches!(socket.read(&mut buf).await, Ok(n) if n > 0) {}
    });
    let (tx, mut rx) = mpsc::channel::<Message>(256);
    let ctx = ForwardContext {
      max_response_body_size: 50 * 1024 * 1024,
      ..test_ctx(&target_url, tx)
    };
    let result = handle_incoming_request(
      &ctx,
      ForwardRequest {
        id: "req-declared".to_string(),
        method: method.to_string(),
        uri: "/ui.pack".to_string(),
        headers: vec![],
        body: None,
        raw_body: None,
      },
      None,
    )
    .await;
    let Some(TunnelMessage::Response { status, .. }) = result else {
      panic!("{method}: expected a buffered answer, got {result:?}");
    };
    assert_eq!(status, expected, "{method}");
    drop(ctx);
    assert!(rx.recv().await.is_none(), "{method}: nothing was streamed");
  }
}

#[tokio::test]
async fn a_body_over_the_cap_before_streaming_is_refused_whole() {
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  use tokio::net::TcpListener;

  // The cap was only ever consulted in the streaming arm, so it was enforced
  // from the second chunk onwards: a body delivered in one chunk larger than
  // the cap was buffered, made into the head of a stream and sent in full,
  // and the visitor got a successful response several times the size the
  // operator allowed.
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let port = listener.local_addr().unwrap().port();
  let target_url = format!("http://127.0.0.1:{}", port);
  let body_size = 600 * 1024;

  tokio::spawn(async move {
    if let Ok((mut socket, _)) = listener.accept().await {
      let mut buf = [0; 1024];
      let _ = socket.read(&mut buf).await.unwrap();
      let header =
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\n\r\n";
      socket.write_all(header.as_bytes()).await.unwrap();
      let _ = socket.write_all(&vec![0xCDu8; body_size]).await;
      let mut sink = [0u8; 1024];
      while matches!(socket.read(&mut sink).await, Ok(n) if n > 0) {}
    }
  });

  let (tx, mut rx) = mpsc::channel::<Message>(256);
  let ctx = ForwardContext {
    max_response_body_size: 16 * 1024,
    ..test_ctx(&target_url, tx)
  };
  let result = handle_incoming_request(
    &ctx,
    ForwardRequest {
      id: "req-cap".to_string(),
      method: "GET".to_string(),
      uri: "/big".to_string(),
      headers: vec![],
      body: None,
      raw_body: None,
    },
    None,
  )
  .await;

  // A clean failure rather than a truncated success: nothing had left yet, so
  // there is no stream to abort halfway.
  let Some(TunnelMessage::Response { status, .. }) = result else {
    panic!("expected a buffered error response, got {result:?}");
  };
  assert_eq!(status, 502);
  // And not one byte of the body went out on the tunnel.
  rx.close();
  while let Some(msg) = rx.recv().await {
    if let Some(parsed) = crate::protocol::decode_sent(&msg) {
      assert!(
        !matches!(
          parsed,
          TunnelMessage::ResponseStart { .. } | TunnelMessage::ResponseChunk { .. }
        ),
        "a refused body must not have been streamed"
      );
    }
  }
}

#[test]
fn the_streaming_threshold_depends_on_what_the_peer_can_take() {
  // Against a peer that takes binary frames, streaming also means the body
  // stops being base64: worth it from 32 KB up. Against one that cannot, a
  // streamed body is base64 either way, so the only reason left is bounded
  // memory and the threshold stays where it was. Written as a const block so
  // the relationship is checked at compile time, which is when it can break.
  const {
    assert!(BINARY_STREAM_THRESHOLD < STREAM_THRESHOLD);
    assert!(BINARY_STREAM_THRESHOLD == 32 * 1024);
    assert!(STREAM_THRESHOLD == 256 * 1024);
  }
}

#[test]
fn coalescer_holds_partial_frames_and_pops_full_ones() {
  let mut c = ChunkCoalescer::new();
  assert!(c.is_empty());
  c.add(&[1u8; 1000]);
  assert!(!c.is_empty());
  // Under a frame: nothing to pop yet.
  assert!(c.pop_full().is_none());
  // Crossing the frame size pops exactly one full frame, remainder stays.
  c.add(&vec![2u8; STREAM_CHUNK_SIZE]);
  let full = c.pop_full().expect("a full frame accumulated");
  assert_eq!(full.len(), STREAM_CHUNK_SIZE);
  assert_eq!(&full[..1000], &[1u8; 1000]);
  assert!(c.pop_full().is_none());
  let rest = c.take().expect("a remainder is held");
  assert_eq!(rest, vec![2u8; 1000]);
  assert!(c.is_empty());
}

#[test]
fn coalescer_pops_every_full_frame_of_a_large_chunk() {
  // One oversized backend chunk yields multiple full frames in order.
  let mut c = ChunkCoalescer::new();
  c.add(&vec![7u8; STREAM_CHUNK_SIZE * 2 + 5]);
  assert_eq!(c.pop_full().unwrap().len(), STREAM_CHUNK_SIZE);
  assert_eq!(c.pop_full().unwrap().len(), STREAM_CHUNK_SIZE);
  assert!(c.pop_full().is_none());
  assert_eq!(c.take().unwrap(), vec![7u8; 5]);
}

#[test]
fn coalescer_take_on_empty_is_none() {
  let mut c = ChunkCoalescer::new();
  assert!(c.take().is_none());
}

/// A backend that answers with `head`, and then one of `parts` whenever the
/// test says so.
async fn backend_on_cue(
  head: &'static str,
  parts: Vec<&'static [u8]>,
) -> (String, mpsc::Sender<()>) {
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("http://{}", listener.local_addr().unwrap());
  let (cue, mut cued) = mpsc::channel::<()>(8);
  tokio::spawn(async move {
    let (mut socket, _) = listener.accept().await.unwrap();
    let mut buf = [0; 1024];
    let _ = socket.read(&mut buf).await.unwrap();
    socket.write_all(head.as_bytes()).await.unwrap();
    for part in parts {
      if cued.recv().await.is_none() {
        break;
      }
      let _ = socket.write_all(part).await;
    }
    // Quiet, and still connected, until the test is over.
    cued.recv().await;
  });
  (url, cue)
}

fn a_get(id: &str) -> ForwardRequest {
  ForwardRequest {
    id: id.to_string(),
    method: "GET".to_string(),
    uri: "/".to_string(),
    headers: vec![],
    body: None,
    raw_body: None,
  }
}

/// Server-sent events used to be held until 32 KB of them had piled up, and a
/// stream with nothing to say for `timeout` was cut off.
#[tokio::test]
async fn events_go_out_as_they_come_and_a_quiet_stream_stays_open() {
  let (url, cue) = backend_on_cue(
    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
    vec![
      b"9\r\ndata: 1\n\n\r\n",
      b"9\r\ndata: 2\n\n\r\n",
      b"0\r\n\r\n",
    ],
  )
  .await;
  let (tx, mut rx) = mpsc::channel::<Message>(64);
  let ctx = ForwardContext {
    timeout_secs: 1,
    ..test_ctx(&url, tx)
  };
  let request = tokio::spawn(async move {
    handle_incoming_request(&ctx, a_get("req-sse"), None).await;
  });
  let mut next = async || {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
      .await
      .expect("sent without waiting for more")
      .unwrap()
  };

  // The head, before there is any event: `EventSource` is open from here.
  let head = next().await;
  assert!(matches!(
    crate::protocol::decode_sent(&head),
    Some(TunnelMessage::ResponseStart { status: 200, .. })
  ));
  for expected in ["data: 1\n\n", "data: 2\n\n"] {
    // Longer than `timeout` without a word, between every two events.
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    cue.send(()).await.unwrap();
    let Message::Binary(frame) = next().await else {
      panic!("expected a chunk");
    };
    let (_, _, payload) = crate::protocol::decode_binary_frame(&frame).unwrap();
    assert_eq!(payload, expected.as_bytes());
  }
  cue.send(()).await.unwrap();
  assert!(matches!(
    crate::protocol::decode_sent(&next().await),
    Some(TunnelMessage::ResponseEnd { .. })
  ));
  request.await.unwrap();
}

/// Quiet is allowed where nothing was promised. A file that stops half way is
/// still given up on after `timeout`.
#[tokio::test]
async fn a_declared_body_that_stalls_is_given_up_after_the_timeout() {
  let (url, _cue) = backend_on_cue("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n", vec![]).await;
  let (tx, _rx) = mpsc::channel::<Message>(64);
  let ctx = ForwardContext {
    timeout_secs: 1,
    ..test_ctx(&url, tx)
  };
  let started = std::time::Instant::now();
  let answer = handle_incoming_request(&ctx, a_get("req-stall"), None).await;
  let Some(TunnelMessage::Response { status, .. }) = answer else {
    panic!("expected an answer, got {answer:?}");
  };
  assert_eq!(status, 504);
  assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn a_short_answer_of_unknown_length_is_still_sent_in_one_piece() {
  let (url, cue) = backend_on_cue(
    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
    vec![b"5\r\nhello\r\n0\r\n\r\n"],
  )
  .await;
  cue.send(()).await.unwrap();
  let (tx, mut rx) = mpsc::channel::<Message>(64);
  let ctx = test_ctx(&url, tx);
  let answer = handle_incoming_request(&ctx, a_get("req-short"), None).await;
  drop(ctx);
  // Either as the return value or as one full-response frame, by what the
  // peer takes: never as a head and chunks.
  while let Some(sent) = rx.recv().await {
    assert!(!matches!(
      crate::protocol::decode_sent(&sent),
      Some(TunnelMessage::ResponseStart { .. })
    ));
  }
  drop(answer);
}

#[test]
fn only_a_body_of_unknown_length_may_stay_quiet() {
  let secs = Duration::from_secs;
  assert_eq!(body_patience(Some(10), secs(30)), secs(30));
  assert_eq!(body_patience(None, secs(30)), secs(600));
  assert_eq!(body_patience(None, secs(3_600)), secs(3_600));
}
