//! The streamed-response path as a client drives it: one chunk delivered
//! directly, then every response frame in sequence, and the compressed frame
//! the writer produces once a connection has negotiated it.

use super::super::tests::*;
use super::super::*;
use crate::protocol::TunnelMessage;
use crate::protocol::compress_frame;
use crate::protocol::encode_binary_frame;
use crate::state::*;
use crate::test_support::*;
use base64::prelude::*;
use futures_util::SinkExt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as TMessage;

// --- deliver_response_chunk (direct) ---------------------------------------

/// A `ConnCtx` detached from any real socket, for driving the delivery path
/// directly.
fn test_ctx(state: &Arc<AppState>, client_id: &str) -> ConnCtx {
  let (tx_write, _rx) = mpsc::channel::<Message>(8);
  ConnCtx {
    state: state.clone(),
    client_id: client_id.into(),
    client_ip: "127.0.0.1".into(),
    tx_write,
    compress_out: Arc::new(AtomicBool::new(false)),
    codec: Arc::new(std::sync::OnceLock::new()),
    disconnect: Arc::new(tokio::sync::Notify::new()),
    perms: ClientPerms::master(),
    server_max_connections: 0,
    max_inflated: 8 * 1024 * 1024,
    stream_cache: std::sync::Mutex::new(HashMap::new()),
    otel_refusal_noticed: std::sync::atomic::AtomicBool::new(false),
  }
}

#[tokio::test]
async fn deliver_chunk_owned_attributes_bytes_when_the_stream_ends() {
  let state = Arc::new(test_state());
  let mut ctx = test_ctx(&state, "owner");
  ctx.perms.org_id = Some("org1".into());
  ctx.perms.token_id = Some("tok1".into());

  let (tx, mut rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(4);
  state.response_streams.lock().await.insert(
    "r1".into(),
    ResponseStreamHandle {
      tx: crate::state::test_pump(tx),
      client_id: "owner".into(),
    },
  );

  ctx.deliver_response_chunk("r1", vec![1, 2, 3].into()).await;

  match rx.recv().await.unwrap().unwrap() {
    BodyFrame::Data(d) => assert_eq!(d.as_ref(), &[1, 2, 3]),
    _ => panic!("expected data frame"),
  }
  // Accounting is batched: below the flush threshold nothing is charged yet;
  // settling the stream flushes the remainder to every counter.
  assert_eq!(state.stats.lock().await.total_bytes_transferred, 0);
  ctx.finish_stream_accounting("r1").await;
  assert_eq!(state.stats.lock().await.total_bytes_transferred, 3);
  assert_eq!(
    *state
      .token_daily_bytes
      .lock()
      .await
      .get("tok1")
      .map(|v| &v.1)
      .unwrap_or(&0),
    3
  );
}

#[tokio::test]
async fn deliver_chunk_crossing_the_batch_threshold_flushes_inline() {
  let state = Arc::new(test_state());
  let mut ctx = test_ctx(&state, "owner");
  ctx.perms.org_id = Some("org1".into());
  ctx.perms.token_id = Some("tok1".into());

  let (tx, mut rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(4);
  state.response_streams.lock().await.insert(
    "r1".into(),
    ResponseStreamHandle {
      tx: crate::state::test_pump(tx),
      client_id: "owner".into(),
    },
  );

  let big = STREAM_ACCOUNT_FLUSH_BYTES as usize;
  ctx
    .deliver_response_chunk("r1", vec![0u8; big].into())
    .await;
  let _ = rx.recv().await.unwrap().unwrap();

  // At the threshold the charge lands without waiting for the stream to end.
  assert_eq!(state.stats.lock().await.total_bytes_transferred, big as u64);
  // Settling afterwards adds nothing twice.
  ctx.finish_stream_accounting("r1").await;
  assert_eq!(state.stats.lock().await.total_bytes_transferred, big as u64);
}

#[tokio::test]
async fn deliver_chunk_not_owned_is_rejected() {
  let state = Arc::new(test_state());
  let (tx, mut rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(4);
  state.response_streams.lock().await.insert(
    "r1".into(),
    ResponseStreamHandle {
      tx: crate::state::test_pump(tx),
      client_id: "owner".into(),
    },
  );

  let ctx = test_ctx(&state, "intruder");
  ctx.deliver_response_chunk("r1", vec![9].into()).await;

  assert!(rx.try_recv().is_err());
  assert!(state.response_streams.lock().await.contains_key("r1"));
  // A rejected sender must not gain a cached handle to the stream either.
  assert!(ctx.stream_cache.lock().unwrap().is_empty());
}

#[tokio::test]
async fn deliver_chunk_unknown_stream_is_noop() {
  let state = Arc::new(test_state());
  let ctx = test_ctx(&state, "owner");
  ctx.deliver_response_chunk("missing", vec![1].into()).await;
  assert!(state.response_streams.lock().await.is_empty());
}

#[tokio::test]
async fn deliver_chunk_consumer_gone_drops_stream() {
  let state = Arc::new(test_state());
  let (tx, rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(1);
  drop(rx); // consumer gone: the pump ends as soon as it tries to forward.
  state.response_streams.lock().await.insert(
    "r1".into(),
    ResponseStreamHandle {
      tx: crate::state::test_pump(tx),
      client_id: "owner".into(),
    },
  );

  // The first chunk may still be accepted into the pump's queue before the
  // pump notices the dead consumer; the stream must be gone shortly after.
  let ctx = test_ctx(&state, "owner");
  for _ in 0..100 {
    ctx.deliver_response_chunk("r1", vec![1].into()).await;
    if !state.response_streams.lock().await.contains_key("r1") {
      break;
    }
    tokio::time::sleep(Duration::from_millis(10)).await;
  }
  assert!(!state.response_streams.lock().await.contains_key("r1"));
  // The failed push evicted the cached handle too.
  assert!(ctx.stream_cache.lock().unwrap().is_empty());
}

#[tokio::test]
async fn stalled_consumer_never_blocks_the_read_loop() {
  let state = Arc::new(test_state());
  state
    .clients
    .write()
    .await
    .insert("owner".into(), mock_client(None, None));

  // A visitor that has stopped reading: the consumer channel is never
  // drained. A short stall timeout stands in for gateway_response_timeout.
  let (tx, _held_rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(2);
  let tx = crate::state::spawn_consumer_pump(
    tx,
    Duration::from_millis(100),
    crate::state::StreamFlow::detached("r1"),
  );
  state.response_streams.lock().await.insert(
    "r1".into(),
    ResponseStreamHandle {
      tx,
      client_id: "owner".into(),
    },
  );

  // Every chunk must be handled promptly regardless. Before the pump, the
  // read loop waited here for gateway_response_timeout once the channel
  // filled, stalling every other stream on the same tunnel. The chunks are
  // buffered (well under the backlog cap), NOT dropped: a slow-but-alive
  // visitor must not lose its stream just because the producer ran ahead.
  let ctx = test_ctx(&state, "owner");
  for _ in 0..10 {
    tokio::time::timeout(
      Duration::from_secs(5),
      ctx.deliver_response_chunk("r1", vec![1, 2, 3].into()),
    )
    .await
    .expect("a stalled visitor must not block the tunnel read loop");
  }
  assert!(
    state.response_streams.lock().await.contains_key("r1"),
    "buffered chunks under the cap must not kill the stream"
  );

  // Only once the consumer has accepted nothing for the whole stall timeout
  // does the pump give up; the next chunk then reports the stream gone and
  // removes it, exactly as the old blocking send's timeout did.
  tokio::time::sleep(Duration::from_millis(300)).await;
  for _ in 0..100 {
    ctx.deliver_response_chunk("r1", vec![1, 2, 3].into()).await;
    if !state.response_streams.lock().await.contains_key("r1") {
      break;
    }
    tokio::time::sleep(Duration::from_millis(10)).await;
  }
  assert!(!state.response_streams.lock().await.contains_key("r1"));
}

#[tokio::test]
async fn backlog_cap_drops_a_producer_that_cannot_be_paused() {
  let state = Arc::new(test_state());
  state
    .clients
    .write()
    .await
    .insert("owner".into(), mock_client(None, None));

  // A stalled consumer and a pre-v3 producer (detached flow: pause cannot be
  // delivered): the only guard left is the hard byte cap.
  let (tx, _held_rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(2);
  let tx = crate::state::spawn_consumer_pump(
    tx,
    Duration::from_secs(30),
    crate::state::StreamFlow::detached("r1"),
  );
  state.response_streams.lock().await.insert(
    "r1".into(),
    ResponseStreamHandle {
      tx,
      client_id: "owner".into(),
    },
  );

  // Push past STREAM_BACKLOG_LIMIT (16 MiB) in 4 MiB chunks; the read loop
  // stays unblocked throughout and the stream is dropped at the cap.
  let ctx = test_ctx(&state, "owner");
  for _ in 0..6 {
    tokio::time::timeout(
      Duration::from_secs(5),
      ctx.deliver_response_chunk("r1", vec![0u8; 4 * 1024 * 1024].into()),
    )
    .await
    .expect("the backlog cap must not block the read loop");
  }
  assert!(!state.response_streams.lock().await.contains_key("r1"));
}

#[tokio::test]
async fn slow_consumer_pauses_and_resumes_a_v3_producer() {
  use crate::state::{PumpCost, StreamFlow, spawn_consumer_pump};

  // The producing client's tunnel writer, observed by the test.
  let (client_tx, mut client_rx) = mpsc::channel::<Message>(8);
  // A consumer that accepts two chunks and then sits on them.
  let (out_tx, mut out_rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(2);
  let pumped = spawn_consumer_pump(
    out_tx,
    Duration::from_secs(30),
    StreamFlow::new(
      "r1".into(),
      client_tx,
      crate::state::StreamLimits::default(),
    ),
  );

  // 1 MiB chunks: two land in the consumer channel, the next two build up
  // 2 MiB of backlog and cross STREAM_PAUSE_BYTES -> StreamPause goes out.
  let chunk = || Ok(BodyFrame::Data(vec![0u8; 1024 * 1024].into()));
  assert_eq!(chunk().cost(), 1024 * 1024);
  for _ in 0..4 {
    pumped.push(chunk()).unwrap();
    // Give the pump a moment to move what it can into the consumer channel,
    // so backlog only counts what is genuinely stuck.
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
  let paused = tokio::time::timeout(Duration::from_secs(2), client_rx.recv())
    .await
    .expect("expected a StreamPause")
    .expect("client channel open");
  match paused {
    Message::Text(json) => assert!(json.contains("StreamPause"), "got {json}"),
    other => panic!("expected a text frame, got {other:?}"),
  }

  // The visitor drains everything: the backlog falls below the resume mark
  // and the producer is released.
  for _ in 0..4 {
    let _ = tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
      .await
      .expect("consumer must receive the buffered chunks");
  }
  let resumed = tokio::time::timeout(Duration::from_secs(2), client_rx.recv())
    .await
    .expect("expected a StreamResume")
    .expect("client channel open");
  match resumed {
    Message::Text(json) => assert!(json.contains("StreamResume"), "got {json}"),
    other => panic!("expected a text frame, got {other:?}"),
  }
}

// --- Response / ResponseStart / ResponseChunk / ResponseEnd -----------------

#[tokio::test]
async fn response_frame_owned_resolves_pending() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  let (tx, rx) = oneshot::channel::<TunnelResponse>();
  state.pending_requests.lock().await.insert(
    "req1".into(),
    PendingRequest {
      tx,
      client_id: cid.clone(),
    },
  );
  send(
    &mut ws,
    &TunnelMessage::Response {
      id: "req1".into(),
      status: 201,
      headers: vec![("x".into(), "y".into())],
      body: None,
      trailers: None,
      timings: None,
    },
  )
  .await;

  let resp = tokio::time::timeout(Duration::from_secs(2), rx)
    .await
    .expect("resolve timeout")
    .expect("sender dropped");
  assert_eq!(resp.status, 201);
  assert!(state.pending_requests.lock().await.is_empty());

  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;
}

#[tokio::test]
async fn response_frame_not_owned_is_kept() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let _cid = wait_client_id(&state).await;

  let (tx, _rx) = oneshot::channel::<TunnelResponse>();
  state.pending_requests.lock().await.insert(
    "req1".into(),
    PendingRequest {
      tx,
      client_id: "foreign".into(),
    },
  );
  send(
    &mut ws,
    &TunnelMessage::Response {
      id: "req1".into(),
      status: 200,
      headers: vec![],
      body: None,
      trailers: None,
      timings: None,
    },
  )
  .await;
  // Round-trip a Ping to guarantee the Response frame was processed first.
  send(&mut ws, &base_ping()).await;
  read_until_pong(&mut ws).await;

  assert!(state.pending_requests.lock().await.contains_key("req1"));
}

#[tokio::test]
async fn response_frame_dropped_receiver_warns() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  let (tx, rx) = oneshot::channel::<TunnelResponse>();
  drop(rx);
  state.pending_requests.lock().await.insert(
    "req1".into(),
    PendingRequest {
      tx,
      client_id: cid.clone(),
    },
  );
  send(
    &mut ws,
    &TunnelMessage::Response {
      id: "req1".into(),
      status: 200,
      headers: vec![],
      body: None,
      trailers: None,
      timings: None,
    },
  )
  .await;
  send(&mut ws, &base_ping()).await;
  read_until_pong(&mut ws).await;
  assert!(state.pending_requests.lock().await.is_empty());
}

#[tokio::test]
async fn response_stream_lifecycle() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  let (tx, rx) = oneshot::channel::<TunnelResponse>();
  state.pending_requests.lock().await.insert(
    "s1".into(),
    PendingRequest {
      tx,
      client_id: cid.clone(),
    },
  );
  send(
    &mut ws,
    &TunnelMessage::ResponseStart {
      id: "s1".into(),
      status: 200,
      headers: vec![],
      timings: None,
    },
  )
  .await;
  let mut resp = tokio::time::timeout(Duration::from_secs(2), rx)
    .await
    .expect("start timeout")
    .expect("dropped");
  let mut body_rx = resp.stream_rx.take().expect("expected stream_rx");
  assert!(state.response_streams.lock().await.contains_key("s1"));

  // Base64 chunk path.
  send(
    &mut ws,
    &TunnelMessage::ResponseChunk {
      id: "s1".into(),
      data: BASE64_STANDARD.encode([7u8, 8, 9]),
    },
  )
  .await;
  match tokio::time::timeout(Duration::from_secs(2), body_rx.recv())
    .await
    .unwrap()
    .unwrap()
    .unwrap()
  {
    BodyFrame::Data(d) => assert_eq!(d, vec![7, 8, 9]),
    _ => panic!("expected data"),
  }

  // Binary frame chunk path (FRAME_RESPONSE_CHUNK).
  ws.send(TMessage::Binary(
    encode_binary_frame(FRAME_RESPONSE_CHUNK, "s1", &[1, 2])
      .unwrap()
      .into(),
  ))
  .await
  .unwrap();
  match tokio::time::timeout(Duration::from_secs(2), body_rx.recv())
    .await
    .unwrap()
    .unwrap()
    .unwrap()
  {
    BodyFrame::Data(d) => assert_eq!(d, vec![1, 2]),
    _ => panic!("expected data"),
  }

  // End with trailers.
  send(
    &mut ws,
    &TunnelMessage::ResponseEnd {
      id: "s1".into(),
      trailers: Some(vec![("grpc-status".into(), "0".into())]),
    },
  )
  .await;
  match tokio::time::timeout(Duration::from_secs(2), body_rx.recv())
    .await
    .unwrap()
    .unwrap()
    .unwrap()
  {
    BodyFrame::Trailers(t) => assert_eq!(t[0].0, "grpc-status"),
    _ => panic!("expected trailers"),
  }
  assert!(!state.response_streams.lock().await.contains_key("s1"));

  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;
}

#[tokio::test]
async fn response_start_dropped_receiver_removes_stream() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  let (tx, rx) = oneshot::channel::<TunnelResponse>();
  drop(rx);
  state.pending_requests.lock().await.insert(
    "s1".into(),
    PendingRequest {
      tx,
      client_id: cid.clone(),
    },
  );
  send(
    &mut ws,
    &TunnelMessage::ResponseStart {
      id: "s1".into(),
      status: 200,
      headers: vec![],
      timings: None,
    },
  )
  .await;
  send(&mut ws, &base_ping()).await;
  read_until_pong(&mut ws).await;
  assert!(!state.response_streams.lock().await.contains_key("s1"));
}

#[tokio::test]
async fn response_chunk_bad_base64_removes_stream() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  let (tx, _rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(4);
  state.response_streams.lock().await.insert(
    "s1".into(),
    ResponseStreamHandle {
      tx: crate::state::test_pump(tx),
      client_id: cid.clone(),
    },
  );
  send(
    &mut ws,
    &TunnelMessage::ResponseChunk {
      id: "s1".into(),
      data: "not base64!!!".into(),
    },
  )
  .await;
  send(&mut ws, &base_ping()).await;
  read_until_pong(&mut ws).await;
  assert!(!state.response_streams.lock().await.contains_key("s1"));
}

#[tokio::test]
async fn response_end_not_owned_is_reinserted() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let _cid = wait_client_id(&state).await;

  let (tx, _rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(4);
  state.response_streams.lock().await.insert(
    "s1".into(),
    ResponseStreamHandle {
      tx: crate::state::test_pump(tx),
      client_id: "foreign".into(),
    },
  );
  send(
    &mut ws,
    &TunnelMessage::ResponseEnd {
      id: "s1".into(),
      trailers: None,
    },
  )
  .await;
  send(&mut ws, &base_ping()).await;
  read_until_pong(&mut ws).await;
  assert!(state.response_streams.lock().await.contains_key("s1"));
}

// --- compressed frame + CompressionAck --------------------------------------

#[tokio::test]
async fn compressed_ping_is_decoded_once_compression_is_agreed() {
  let state = Arc::new(test_state());
  if !crate::modules::tests::load_compression(&state.modules) {
    return;
  }
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let _cid = wait_client_id(&state).await;

  send(&mut ws, &TunnelMessage::CompressionAck {}).await;
  let json = serde_json::to_string(&base_ping()).unwrap();
  ws.send(TMessage::Binary(compress_frame(&json).into()))
    .await
    .unwrap();
  // A decoded Ping still yields a Pong (too short to be worth compressing).
  read_until_pong(&mut ws).await;

  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;
}

#[tokio::test]
async fn an_ack_without_the_compression_module_closes_the_connection() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let _cid = wait_client_id(&state).await;

  // Nothing here can read the frames a client sends after its ack, so the
  // server hangs up and the client reconnects to a server that does not offer.
  send(&mut ws, &TunnelMessage::CompressionAck {}).await;
  let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
    while let Some(Ok(msg)) = ws.next().await {
      if matches!(msg, TMessage::Close(_)) {
        return true;
      }
    }
    true
  })
  .await
  .unwrap_or(false);
  assert!(closed, "the server closes the connection");
  wait_no_clients(&state).await;
}

#[tokio::test]
async fn compression_ack_compresses_outgoing() {
  let state = Arc::new(test_state());
  if !crate::modules::tests::load_compression(&state.modules) {
    return;
  }
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let _cid = wait_client_id(&state).await;

  // With the module loaded the ack pins its codec and the connection stays:
  // the next heartbeat is answered. (What the writer then compresses is the
  // codec's call, pinned by `writer_transform_compresses_what_it_should_and_only_that`.)
  send(&mut ws, &TunnelMessage::CompressionAck {}).await;
  send(&mut ws, &base_ping()).await;
  read_until_pong(&mut ws).await;

  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;
}

/// A client takes a pause for thirty seconds and then carries on by itself.
/// Paused once and never again, a stream to a visitor on a slow link filled
/// its backlog at that point and was cut off, most of the file unsent.
#[tokio::test(start_paused = true)]
async fn a_producer_that_carries_on_while_the_visitor_is_behind_is_paused_again() {
  use crate::state::{StreamFlow, spawn_consumer_pump};

  let (client_tx, mut client_rx) = mpsc::channel::<Message>(64);
  // The visitor takes nothing at all, within the time that is allowed.
  let (out_tx, _out_rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(1);
  let pumped = spawn_consumer_pump(
    out_tx,
    Duration::from_secs(3_600),
    StreamFlow::new(
      "r1".into(),
      client_tx,
      crate::state::StreamLimits::default(),
    ),
  );
  let chunk = || Ok(BodyFrame::Data(vec![0u8; 128 * 1024].into()));
  let mut pauses = || std::iter::from_fn(|| client_rx.try_recv().ok()).count();

  // Up to the mark, and what was already on its way when the pause went out.
  for _ in 0..24 {
    pumped.push(chunk()).unwrap();
    tokio::time::advance(Duration::from_millis(10)).await;
  }
  assert_eq!(pauses(), 1, "one pause, not one per chunk in flight");

  // Ten rounds of a client carrying on: each is stopped again at once.
  for round in 0..10 {
    tokio::time::advance(Duration::from_secs(30)).await;
    pumped.push(chunk()).unwrap();
    pumped.push(chunk()).unwrap();
    assert_eq!(pauses(), 1, "round {round}");
  }
}

// --- a response whose reader left -------------------------------------------

type Item = Result<BodyFrame, std::io::Error>;
type BeingRead = (
  PumpedSender<Item>,
  mpsc::Receiver<Item>,
  mpsc::Receiver<Message>,
);

/// A pumped response, the reader's end of it and the client's.
fn a_response_being_read() -> BeingRead {
  let (client_tx, client_rx) = mpsc::channel::<Message>(8);
  let (out, reader) = mpsc::channel(8);
  let flow = StreamFlow::new("r1".into(), client_tx, StreamLimits::default()).of_response();
  let pumped = spawn_consumer_pump(out, Duration::from_secs(30), flow);
  (pumped, reader, client_rx)
}

/// What the client is told within `time`, if anything.
async fn told(client: &mut mpsc::Receiver<Message>, time: Duration) -> Option<TunnelMessage> {
  match tokio::time::timeout(time, client.recv()).await.ok()?? {
    Message::Text(json) => serde_json::from_str(&json).ok(),
    other => panic!("expected a text frame, got {other:?}"),
  }
}

#[tokio::test]
async fn a_visitor_leaving_a_quiet_stream_calls_it_off() {
  // An event stream between two events. Nothing arrives that would find out
  // that the visitor is gone, so it has to be noticed.
  let (pumped, mut reader, mut client) = a_response_being_read();
  pumped
    .push(Ok(BodyFrame::Data(vec![1].into())))
    .expect("the stream is open");
  assert!(reader.recv().await.is_some());
  assert!(
    told(&mut client, Duration::from_millis(100))
      .await
      .is_none()
  );

  drop(reader);
  match told(&mut client, Duration::from_secs(2)).await {
    Some(TunnelMessage::ResponseAbort { id }) => assert_eq!(id, "r1"),
    other => panic!("the client was told {other:?}"),
  }
}

#[tokio::test]
async fn a_reader_with_every_byte_is_not_a_visitor_leaving() {
  // With a known length the reader lets go at the last byte, before the frame
  // that ends the response has been read.
  let (pumped, reader, mut client) = a_response_being_read();
  drop(reader);
  tokio::time::sleep(Duration::from_millis(20)).await;
  let _ = pumped.push(Ok(BodyFrame::Trailers(vec![])));
  drop(pumped);
  assert!(
    told(&mut client, Duration::from_millis(600))
      .await
      .is_none()
  );
}

#[tokio::test]
async fn only_a_response_is_called_off() {
  // A WebSocket and a TCP stream say goodbye with a message of their own.
  let (client_tx, mut client) = mpsc::channel::<Message>(8);
  let (out, reader) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(8);
  let flow = StreamFlow::new("s1".into(), client_tx, StreamLimits::default());
  let _pumped = spawn_consumer_pump(out, Duration::from_secs(30), flow);
  drop(reader);
  assert!(
    told(&mut client, Duration::from_millis(600))
      .await
      .is_none()
  );
}

#[tokio::test]
async fn an_answer_that_begins_after_its_visitor_left_is_called_off() {
  let state = Arc::new(test_state());
  let (tx_write, mut client) = mpsc::channel::<Message>(8);
  let ctx = ConnCtx {
    tx_write,
    ..test_ctx(&state, "owner")
  };
  let start = |id: &str| TunnelMessage::ResponseStart {
    id: id.into(),
    status: 200,
    headers: vec![],
    timings: None,
  };
  ctx.on_response_start(start("gone")).await;
  match told(&mut client, Duration::from_secs(2)).await {
    Some(TunnelMessage::ResponseAbort { id }) => assert_eq!(id, "gone"),
    other => panic!("the client was told {other:?}"),
  }

  // Another client's request is not this one's to have called off.
  let (tx, _answer) = oneshot::channel();
  state.pending_requests.lock().await.insert(
    "theirs".into(),
    PendingRequest {
      tx,
      client_id: "somebody".into(),
    },
  );
  ctx.on_response_start(start("theirs")).await;
  assert!(
    told(&mut client, Duration::from_millis(200))
      .await
      .is_none()
  );
}
