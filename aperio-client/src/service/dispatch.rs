//! The read loop of an established connection: one frame in, the work it names
//! dispatched, and the two things the reconnect loop needs to know when it ends.
//!
//! Extracted on the measurement `run_service` was put through. Twenty-one
//! values crossed into this loop, the highest count of any cut made in this
//! codebase, and all but two of them are the *same* thing said fifteen ways:
//! the live state of one socket. [`Dispatch`] is that state named once, and
//! [`Ended`] is the two flags that genuinely travel back out.
//!
//! `version_skew_warned` is in neither: it is warn-once state for the life of
//! this loop, and nothing above reads it.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, mpsc, watch};
use tracing::{debug, error, info, warn};

use super::*;
use crate::requests;

/// One established connection's live state, as its read loop needs it.
///
/// The borrows are the connection's own and outlive the loop; the `Arc`s are
/// shared with the writer and the heartbeat, which is why they are clones
/// rather than references.
pub(crate) struct Dispatch<'a> {
  /// The services this connection carries, read per frame: the heartbeat
  /// replaces the set when the configuration changes.
  pub(crate) set: watch::Receiver<Arc<CarriedSet>>,
  pub(crate) shared: &'a Shared,
  pub(crate) health_report: &'a Arc<crate::health_report::HealthReport>,
  pub(crate) tx_write: mpsc::Sender<Message>,
  pub(crate) pongs: &'a watch::Sender<Pongs>,
  pub(crate) compress_out: Arc<AtomicBool>,
  pub(crate) stream_pauses: crate::flow::PauseRegistry,
  /// The socket's frame cap. Top-level rather than per service, so it is one
  /// number rather than something to look up per declaration.
  pub(crate) max_message_size: usize,
  pub(crate) active_request_streams: Arc<Mutex<HashMap<String, UploadFeeder>>>,
  pub(crate) active_ws_streams: Arc<Mutex<HashMap<String, WsStreamHandle>>>,
  pub(crate) active_tcp_streams: Arc<Mutex<HashMap<String, TcpStreamHandle>>>,
  pub(crate) active_udp_streams: Arc<Mutex<HashMap<String, UdpStreamHandle>>>,
  /// What is open on this connection, which its closing waits on.
  pub(crate) open: Arc<OpenWork>,
  /// The requests being answered here, for the server to call one off.
  pub(crate) answering: Arc<Answering>,
}

/// Why the read loop ended, in the only two terms the reconnect loop acts on.
#[derive(Default)]
pub(crate) struct Ended {
  /// The connection was ended deliberately, so the line below reports a close
  /// rather than a loss.
  pub(crate) closed_on_request: bool,
  /// The server said it was restarting, so the next reconnect skips the
  /// exponential backoff.
  pub(crate) server_announced_shutdown: bool,
}

/// One proxied request being served: its places in the counts, and the version
/// of the service it was accepted under, which it keeps to the end.
struct Work {
  carried: Arc<Carried>,
  called_off: CalledOff,
  _inflight: InflightGuard,
  _pool: InPool,
}

/// A request's place in its service's pool load.
struct InPool(Arc<PoolLoad>);

impl Drop for InPool {
  fn drop(&mut self) {
    self.0.leave();
  }
}

impl Work {
  fn begin(
    shared: &Shared,
    open: &Arc<OpenWork>,
    called_off: CalledOff,
    carried: &Arc<Carried>,
  ) -> Work {
    let pool = carried.runtime.spec.pool_load.clone();
    pool.enter();
    Work {
      carried: carried.clone(),
      called_off,
      _inflight: InflightGuard::enter(shared.inflight_requests.clone(), open.clone()),
      _pool: InPool(pool),
    }
  }

  /// Forwards the request and sends its answer, unless the server calls it
  /// off, or the service is taken out of the configuration and its time to
  /// finish runs out first. Either way the backend is let go of here: its
  /// connection closes with the answer that is dropped.
  async fn serve(mut self, request: ForwardRequest, body: Option<crate::upload::UploadBody>) {
    let id = request.id.clone();
    let ended = self.carried.runtime.lineage.service.clone();
    let carried = self.carried.clone();
    let tx = carried.ctx.tunnel_tx.clone();
    let kept = requests::Asked {
      service: &carried.runtime.spec.label(),
      method: &request.method,
      uri: &request.uri,
      headers: &request.headers,
    }
    .keep();
    let answer = async {
      // Local concurrency guard: even a misbehaving server cannot push more
      // parallel work onto the backend. How long this waits is the evidence
      // adaptive concurrency reads: a queue here means the backend is behind,
      // whatever the host's CPU says.
      let waiting = Instant::now();
      let _permit = match carried.runtime.limiter.clone() {
        Some(sem) => sem.acquire_owned().await.ok(),
        None => None,
      };
      if let Some(a) = &carried.runtime.adaptive {
        a.record_wait(waiting.elapsed());
      }
      let response = handle_incoming_request(&carried.ctx, request, body).await;
      // None = the response was streamed through the tunnel already.
      if let Some(response) = response {
        if let TunnelMessage::Response { status, .. } = &response {
          requests::answered(*status);
        }
        send(&tx, &response).await;
      }
    };
    tokio::select! {
      _ = requests::watch(kept, answer) => {}
      () = self.called_off.wait() => {
        debug!("The server called request {id} off: nobody is reading the answer");
        // The server forgets the stream on this.
        send(&tx, &TunnelMessage::ResponseAbort { id }).await;
      }
      _ = ended.fired() => {
        // One of the two applies, and the server ignores the other: the
        // visitor is still waiting for an answer, or is in the middle of one.
        refuse_unserved(&tx, id.clone()).await;
        send(&tx, &TunnelMessage::ResponseAbort { id }).await;
      }
    }
  }
}

async fn send(tx: &mpsc::Sender<Message>, message: &TunnelMessage) {
  if let Ok(json) = serde_json::to_string(message) {
    let _ = tx.send(Message::Text(json.into())).await;
  }
}

/// Answers a request this client no longer has a service for.
async fn refuse_unserved(tx: &mpsc::Sender<Message>, id: String) {
  let refusal = crate::proxy::http::error_response(
    id,
    502,
    "502 Bad Gateway: the client no longer serves this",
  );
  send(tx, &refusal).await;
}

/// How long a stream that was told to end has to wind up before it is dropped
/// where it stands.
const END_GRACE: Duration = Duration::from_secs(5);

/// Runs a stream's relay until it ends by itself, or until what it was opened
/// for has been taken out of the configuration and its time is over: `end`
/// then tells both sides, and answers whether the relay has something to wind
/// up, which it gets a moment for.
async fn until_ended(
  relay: impl Future<Output = ()>,
  ended: EndSignal,
  end: impl Future<Output = bool>,
) {
  tokio::pin!(relay);
  tokio::select! {
    _ = &mut relay => {}
    _ = ended.fired() => {
      if end.await {
        let _ = tokio::time::timeout(END_GRACE, relay).await;
      }
    }
  }
}

/// Lineage a WebSocket: a close to the backend through its relay, and one to the
/// visitor. One the backend has not accepted yet is refused instead.
async fn end_ws(
  id: &str,
  streams: &Mutex<HashMap<String, WsStreamHandle>>,
  tx: &mpsc::Sender<Message>,
) -> bool {
  let Some(handle) = streams.lock().await.remove(id) else {
    crate::proxy::ws::send_upgrade_error(id, tx, 502).await;
    return false;
  };
  let _ = handle.abort_tx.send(()).await;
  let close = TunnelMessage::WsClose {
    stream_id: id.to_string(),
    code: 1001,
    reason: "the service was removed".to_string(),
  };
  send(tx, &close).await;
  true
}

/// Lineage a TCP stream on both sides.
async fn end_tcp(
  id: &str,
  streams: &Mutex<HashMap<String, TcpStreamHandle>>,
  tx: &mpsc::Sender<Message>,
) -> bool {
  if let Some(handle) = streams.lock().await.remove(id) {
    let _ = handle.abort_tx.send(()).await;
  }
  let close = TunnelMessage::TcpClose {
    stream_id: id.to_string(),
  };
  send(tx, &close).await;
  true
}

/// Lineage a UDP relay, which tells the server itself as it winds up.
async fn end_udp(id: &str, streams: &Mutex<HashMap<String, UdpStreamHandle>>) -> bool {
  if let Some(handle) = streams.lock().await.remove(id) {
    let _ = handle.abort_tx.send(()).await;
  }
  true
}

impl Dispatch<'_> {
  /// Reads until the socket ends, the peer goes away, or something asks this
  /// connection to stop.
  pub(crate) async fn run(
    &self,
    abort_rx: &mut mpsc::Receiver<AbortReason>,
    ws_receiver: &mut futures_util::stream::SplitStream<
      tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    >,
  ) -> Ended {
    let Dispatch {
      set,
      shared,
      health_report,
      tx_write,
      pongs,
      compress_out,
      stream_pauses,
      max_message_size: _,
      active_request_streams,
      active_ws_streams,
      active_tcp_streams,
      active_udp_streams,
      open,
      answering,
    } = self;
    // Read when a line is logged rather than once: the set can change.
    let label = || set.borrow().label();
    let named = |name: &Option<String>| set.borrow().named(name).cloned();
    let mut ended = Ended::default();
    loop {
      tokio::select! {
          reason = abort_rx.recv() => {
              match reason {
                  Some(AbortReason::Liveness) => {
                      warn!("Liveness timeout triggered. Aborting socket loop.");
                  }
                  // A reload, a shutdown or an elastic pool giving
                  // this connection back. Nothing failed.
                  _ => {
                      ended.closed_on_request = true;
                      debug!("[{}] Closing the socket loop on request.", label());
                  }
              }
              break;
          }
          _ = shutdown_requested(shared) => {
              // Announce drain, let in-flight requests finish, then exit.
              if let Ok(json) = serde_json::to_string(&TunnelMessage::Draining {}) {
                  let _ = tx_write.send(Message::Text(json.into())).await;
              }
              drain_inflight(shared).await;
              // Give the Draining frame a moment to flush before closing.
              tokio::time::sleep(Duration::from_millis(200)).await;
              crate::remove_pid_file();
              std::process::exit(0);
          }
          msg_res = ws_receiver.next() => {
              match msg_res {
                  Some(Ok(msg)) => {
                      // A frame yields the envelope text and, for a v6
                      // full-request frame, the body that travelled with it
                      // as bytes rather than base64.
                      let mut frame_body: Option<Vec<u8>> = None;
                      let text_opt = match msg {
                          Message::Text(t) => Some(t.to_string()),
                          Message::Binary(b) => {
                              // v2 binary chunk frames carry a tag byte that never
                              // collides with zlib streams (0x78).
                              // Payloads are the tail of the frame and
                              // the frame is refcounted, so each of
                              // these is a slice rather than a copy
                              // (planned_features #42).
                              match decode_binary_frame(&b) {
                                  Some((FRAME_REQUEST_CHUNK, fid, payload)) => {
                                      let payload = b.slice(b.len() - payload.len()..);
                                      feed_request_chunk(active_request_streams, fid, payload).await;
                                      None
                                  }
                                  // v7: relay payloads as raw bytes, the same
                                  // deliveries their JSON shapes make below.
                                  Some((crate::protocol::FRAME_TCP_DATA, sid, payload)) => {
                                      deliver_tcp_bytes(active_tcp_streams, sid, b.slice(b.len() - payload.len()..)).await;
                                      None
                                  }
                                  Some((crate::protocol::FRAME_UDP_DATAGRAM, sid, payload)) => {
                                      deliver_udp_bytes(active_udp_streams, sid, b.slice(b.len() - payload.len()..)).await;
                                      None
                                  }
                                  Some((crate::protocol::FRAME_WS_DATA_BIN, sid, payload)) => {
                                      deliver_ws_frame(active_ws_streams, sid, Message::Binary(b.slice(b.len() - payload.len()..))).await;
                                      None
                                  }
                                  // v6: envelope and buffered body in one frame,
                                  // deflated by the server's writer when this
                                  // connection negotiated compression.
                                  Some((tag @ (FRAME_REQUEST_FULL | FRAME_REQUEST_FULL_ZLIB), _, payload)) => {
                                      let max = self.max_message_size.saturating_mul(4);
                                      let inflated = if tag == FRAME_REQUEST_FULL_ZLIB {
                                          crate::protocol::inflate_payload(payload, max)
                                      } else {
                                          None
                                      };
                                      let payload = inflated.as_deref().unwrap_or(payload);
                                      match split_full_response(payload) {
                                          Some((json, body)) => {
                                              frame_body = Some(body.to_vec());
                                              Some(json.to_string())
                                          }
                                          None => {
                                              warn!("Dropped a malformed full-request frame");
                                              None
                                          }
                                      }
                                  }
                                  _ => decompress_frame(&b, self.max_message_size.saturating_mul(4)),
                              }
                          }
                          _ => None,
                      };
                      if let Some(text) = text_opt
                          && let Ok(tunnel_msg) = serde_json::from_str::<TunnelMessage>(&text)
                      {
                          match tunnel_msg {
                                  TunnelMessage::Request {
                                      // Which service the server routed this to, by name.
                                      service,
                                      id,
                                      method,
                                      uri,
                                      headers,
                                      body,
                                  } => {
                                      let raw_body = frame_body.take();
                                      let Some(carried) = named(&service) else {
                                          refuse_unserved(tx_write, id).await;
                                          continue;
                                      };
                                      shared.mark_request_activity();
                                      let work = Work::begin(shared, open, answering.begin(&id), &carried);
                                      // Handle incoming request concurrently
                                      tokio::spawn(work.serve(
                                          ForwardRequest { id, method, uri, headers, body, raw_body },
                                          None,
                                      ));
                                  }
                                  TunnelMessage::RequestStart {
                                      // Which service the server routed this to, by name.
                                      service,
                                      id,
                                      method,
                                      uri,
                                      headers,
                                  } => {
                                      let Some(carried) = named(&service) else {
                                          refuse_unserved(tx_write, id).await;
                                          continue;
                                      };
                                      shared.mark_request_activity();
                                      // Streamed request body (protocol v2): the backend
                                      // request starts immediately and is fed chunk-by-chunk
                                      // as RequestChunk frames arrive.
                                      let (body_tx, body_rx) = crate::upload::upload();
                                      active_request_streams.lock().await.insert(id.clone(), body_tx);
                                      let work = Work::begin(shared, open, answering.begin(&id), &carried);
                                      let streams = active_request_streams.clone();
                                      tokio::spawn(async move {
                                          let request = ForwardRequest {
                                              id: id.clone(),
                                              method,
                                              uri,
                                              headers,
                                              body: None,
                                              raw_body: None,
                                          };
                                          work.serve(request, Some(body_rx)).await;
                                          streams.lock().await.remove(&id);
                                      });
                                  }
                                  TunnelMessage::RequestChunk { id, data } => {
                                      // Base64 fallback path; v2 servers send binary frames.
                                      match BASE64_STANDARD.decode(&data) {
                                          Ok(bytes) => {
                                              feed_request_chunk(active_request_streams, &id, bytes.into()).await;
                                          }
                                          Err(_) => warn!(
                                              "Failed to decode Base64 RequestChunk for {}",
                                              id
                                          ),
                                      }
                                  }
                                  TunnelMessage::RequestEnd { id } => {
                                      // Dropping the feeder ends the streamed body.
                                      active_request_streams.lock().await.remove(&id);
                                  }
                                  TunnelMessage::UpgradeRequest {
                                      // Which service the server routed this to, by name.
                                      service,
                                      id,
                                      method,
                                      uri,
                                      headers,
                                  } => {
                                      let Some(carried) = named(&service) else {
                                          crate::proxy::ws::send_upgrade_error(&id, tx_write, 502).await;
                                          continue;
                                      };
                                      let most = carried.runtime.spec.max_websockets;
                                      let sockets = &carried.runtime.lineage.sockets;
                                      let Some(seat) = sockets.take(most) else {
                                          if sockets.is_news() {
                                              warn!(
                                                  "[{}] {} WebSockets are open, which is this service's limits.websockets; another one is refused until one of them closes",
                                                  carried.runtime.spec.label(),
                                                  most.unwrap_or_default()
                                              );
                                          }
                                          crate::proxy::ws::refuse_over_limit(&id, tx_write).await;
                                          continue;
                                      };
                                      shared.mark_request_activity();
                                      let tx = tx_write.clone();
                                      let streams = active_ws_streams.clone();
                                      let activity = shared.activity_clock();
                                      let pauses = stream_pauses.clone();
                                      let guard = open.stream();
                                      tokio::spawn(async move {
                                          let spec = &carried.runtime.spec;
                                          let kept = requests::Asked {
                                              service: &spec.label(),
                                              method: "WS",
                                              uri: &uri,
                                              headers: &headers,
                                          }
                                          .keep();
                                          let relay = handle_upgrade_request(
                                              id.clone(),
                                              method,
                                              uri,
                                              headers,
                                              &spec.target,
                                              spec.path.clone(),
                                              spec.trim_bind,
                                              tx.clone(),
                                              streams.clone(),
                                              spec.timeout_secs,
                                              activity,
                                              pauses,
                                          );
                                          let relay = requests::watch(kept, relay);
                                          let ended = carried.runtime.lineage.service.clone();
                                          until_ended(relay, ended, end_ws(&id, &streams, &tx)).await;
                                          drop((guard, seat));
                                      });
                                  }
                                  TunnelMessage::WsData {
                                      stream_id,
                                      data,
                                      is_text,
                                  } => {
                                      // Forward from tunnel → backend WS with the bounded
                                      // hand-off: the map is released first, and a consumer
                                      // that cannot take the frame within the budget loses its
                                      // own stream. Awaiting it without a bound would let one
                                      // backend that stopped reading wedge the read loop, which
                                      // also carries Pong, and take every stream on this
                                      // connection down with it.
                                      let ws_msg = if is_text {
                                          Message::Text(data.into())
                                      } else {
                                          // Base64 fallback; a v7 server sends
                                          // FRAME_WS_DATA_BIN frames.
                                          match BASE64_STANDARD.decode(&data) {
                                              Ok(bytes) => Message::Binary(bytes.into()),
                                              Err(_) => {
                                                  warn!("Failed to decode Base64 WsData for stream {}", stream_id);
                                                  continue;
                                              }
                                          }
                                      };
                                      deliver_ws_frame(active_ws_streams, &stream_id, ws_msg).await;
                                  }
                                  TunnelMessage::WsClose {
                                      stream_id,
                                      code: _,
                                      reason: _,
                                  } => {
                                      // Close the backend WS stream
                                      let mut streams = active_ws_streams.lock().await;
                                      if let Some(handle) = streams.remove(&stream_id) {
                                          let _ = handle.abort_tx.send(()).await;
                                          debug!("Closed WebSocket stream {}", stream_id);
                                      }
                                  }
                                  TunnelMessage::TcpOpen { stream_id, target, visitor, service } => {
                                      let carried = named(&service);
                                      shared.mark_request_activity();
                                      // SSRF guard: only addresses this client itself
                                      // declared are ever dialed, a named target must be
                                      // in the tunnels: list, no target means the legacy
                                      // tcp_target.
                                      let resolved = carried.and_then(|carried| {
                                          let spec = &carried.runtime.spec;
                                          let ended = carried.runtime.lineage.for_target(target.as_deref());
                                          match &target {
                                              Some(t) => spec
                                                  .tunnels
                                                  .iter()
                                                  .find(|d| {
                                                      d.target == *t
                                                          && aperio_config::protocol_serves(&d.protocol, "tcp")
                                                  })
                                                  .map(|d| (d.target.clone(), d.encrypt, d.psk.clone(), d.proxy_protocol)),
                                              None => spec.tcp_target.clone().map(|t| (t, false, None, false)),
                                          }
                                          .map(|found| (found, ended))
                                      });
                                      match resolved {
                                          Some(((target_addr, encrypt, psk, proxy_protocol), ended)) => {
                                              // Register the stream handle synchronously, BEFORE
                                              // spawning: TcpData for this stream can arrive on the
                                              // very next tunnel frame and would be dropped if the
                                              // spawned task had not registered yet. The channel
                                              // buffers bytes until the backend connect completes.
                                              let (bytes_tx, bytes_rx) = mpsc::channel::<bytes::Bytes>(64);
                                              let (abort_tx, abort_rx) = mpsc::channel::<()>(1);
                                              active_tcp_streams.lock().await.insert(
                                                  stream_id.clone(),
                                                  TcpStreamHandle { tx: bytes_tx, abort_tx, eof: tokio::sync::watch::channel(false).0 },
                                              );
                                              let tx = tx_write.clone();
                                              let streams = active_tcp_streams.clone();
                                              let activity = shared.activity_clock();
                                              let pauses = stream_pauses.clone();
                                              let guard = open.stream();
                                              tokio::spawn(async move {
                                                  let e2e = encrypt.then_some(crate::e2e::E2eParams { psk });
                                                  let announce = proxy_protocol.then_some(visitor).flatten();
                                                  let relay = handle_tcp_open(stream_id.clone(), target_addr, tx.clone(), streams.clone(), bytes_rx, abort_rx, e2e, activity, pauses, announce);
                                                  until_ended(relay, ended, end_tcp(&stream_id, &streams, &tx)).await;
                                                  drop(guard);
                                              });
                                          }
                                          None => {
                                              match target {
                                                  Some(t) => warn!("TcpOpen for undeclared target {}; refusing", t),
                                                  None => warn!("TcpOpen received but no TCP target is configured; refusing"),
                                              }
                                              let close = TunnelMessage::TcpClose { stream_id };
                                              if let Ok(json) = serde_json::to_string(&close) {
                                                  let _ = tx_write.send(Message::Text(json.into())).await;
                                              }
                                          }
                                      }
                                  }
                                  TunnelMessage::UdpOpen { stream_id, target, service } => {
                                      let carried = named(&service);
                                      shared.mark_request_activity();
                                      // SSRF guard: only declared protocol: udp targets
                                      // are ever dialed, mirroring TcpOpen.
                                      let resolved = carried.and_then(|carried| {
                                          let ended = carried.runtime.lineage.for_target(Some(&target));
                                          carried
                                              .runtime
                                              .spec
                                              .tunnels
                                              .iter()
                                              .find(|d| {
                                                  d.target == target
                                                      && aperio_config::protocol_serves(&d.protocol, "udp")
                                              })
                                              .map(|d| (d.target.clone(), crate::udp::effective_idle_timeout(d.idle_timeout), ended))
                                      });
                                      match resolved {
                                          Some((target_addr, idle_timeout, ended)) => {
                                              // Register synchronously, like TcpOpen: datagrams
                                              // can arrive on the very next tunnel frame.
                                              let (dg_tx, dg_rx) = mpsc::channel::<bytes::Bytes>(64);
                                              let (abort_tx, abort_rx) = mpsc::channel::<()>(1);
                                              active_udp_streams.lock().await.insert(
                                                  stream_id.clone(),
                                                  UdpStreamHandle { tx: dg_tx, abort_tx },
                                              );
                                              let tx = tx_write.clone();
                                              let streams = active_udp_streams.clone();
                                              let activity = shared.activity_clock();
                                              let guard = open.stream();
                                              tokio::spawn(async move {
                                                  let relay = handle_udp_open(stream_id.clone(), target_addr, tx, streams.clone(), dg_rx, abort_rx, idle_timeout, activity);
                                                  until_ended(relay, ended, end_udp(&stream_id, &streams)).await;
                                                  drop(guard);
                                              });
                                          }
                                          None => {
                                              warn!("UdpOpen for undeclared target {}; refusing", target);
                                              let close = TunnelMessage::UdpClose { stream_id };
                                              if let Ok(json) = serde_json::to_string(&close) {
                                                  let _ = tx_write.send(Message::Text(json.into())).await;
                                              }
                                          }
                                      }
                                  }
                                  TunnelMessage::UdpDatagram { stream_id, data } => {
                                      // Base64 fallback; a v7 server sends
                                      // FRAME_UDP_DATAGRAM frames.
                                      match BASE64_STANDARD.decode(&data) {
                                          Ok(bytes) => deliver_udp_bytes(active_udp_streams, &stream_id, bytes.into()).await,
                                          Err(_) => warn!("Failed to decode Base64 UdpDatagram for stream {}", stream_id),
                                      }
                                  }
                                  TunnelMessage::UdpClose { stream_id } => {
                                      let mut streams = active_udp_streams.lock().await;
                                      if let Some(handle) = streams.remove(&stream_id) {
                                          let _ = handle.abort_tx.send(()).await;
                                          debug!("Closed UDP relay {}", stream_id);
                                      }
                                  }
                                  TunnelMessage::TcpData { stream_id, data } => {
                                      // The bounded hand-off (see the WsData arm): a backend
                                      // that accepts the connection and then stops reading must
                                      // never wedge the tunnel read loop and starve the liveness
                                      // watchdog, but a merely slow one keeps its stream.
                                      // Base64 fallback; a v7 server sends
                                      // FRAME_TCP_DATA frames.
                                      match BASE64_STANDARD.decode(&data) {
                                          Ok(bytes) => deliver_tcp_bytes(active_tcp_streams, &stream_id, bytes.into()).await,
                                          Err(_) => warn!("Failed to decode Base64 TcpData for stream {}", stream_id),
                                      }
                                  }
                                  TunnelMessage::TcpEof { stream_id } => {
                                      if let Some(handle) = active_tcp_streams.lock().await.get(&stream_id) {
                                          handle.eof.send_replace(true);
                                      }
                                  }
                                  TunnelMessage::TcpClose { stream_id } => {
                                      let mut streams = active_tcp_streams.lock().await;
                                      if let Some(handle) = streams.remove(&stream_id) {
                                          let _ = handle.abort_tx.send(()).await;
                                          debug!("Closed TCP stream {}", stream_id);
                                      }
                                  }
                                  TunnelMessage::SubscribeRefused { topic, reason } => {
                                      warn!(
                                          "[{}] Not subscribed to '{}': {}",
                                          label(), topic, reason
                                      );
                                  }
                                  TunnelMessage::PublishRefused { topic, reason } => {
                                      warn!(
                                          "[{}] The message published on '{}' went nowhere: {}",
                                          label(), topic, reason
                                      );
                                  }
                                  TunnelMessage::Publish { topic, payload, id, qos } => {
                                      use base64::prelude::*;
                                      match BASE64_STANDARD.decode(&payload) {
                                          Ok(bytes) => {
                                              // Acknowledged before anything else, and
                                              // whether or not this is a duplicate: the
                                              // server resends until it hears back, and a
                                              // redelivery it already sent needs answering
                                              // too or it comes round again.
                                              if qos >= 1 && let Some(id) = &id {
                                                  shared.messages.acknowledge(id).await;
                                              }
                                              // At-least-once means the same message can
                                              // arrive twice when an acknowledgement is
                                              // lost. Acting on a deploy trigger twice is
                                              // worse than acting on it late.
                                              let duplicate = match &id {
                                                  Some(id) => shared.messages.is_duplicate(id).await,
                                                  None => false,
                                              };
                                              // A filter removed since the server was told
                                              // still delivers for a moment; dropping here
                                              // keeps a local subscriber from seeing a
                                              // topic it no longer asked for.
                                              if !duplicate && shared.messages.wants(&topic).await {
                                                  shared.messages.deliver(crate::pubsub::Delivery {
                                                      topic,
                                                      payload: bytes,
                                                      id,
                                                  });
                                              }
                                          }
                                          Err(e) => warn!("Undecodable message payload on '{}': {}", topic, e),
                                      }
                                  }
                                  TunnelMessage::ResponseAbort { id } => {
                                      // The visitor left in the middle of this answer.
                                      answering.call_off(&id);
                                  }
                                  TunnelMessage::StreamPause { id } => {
                                      // Server flow control (v3): the visitor of this
                                      // stream reads slower than we produce. An unknown
                                      // id (stream already finished) is a no-op.
                                      stream_pauses.pause(&id);
                                  }
                                  TunnelMessage::StreamResume { id } => {
                                      stream_pauses.resume(&id);
                                  }
                                  TunnelMessage::CompressionStart {} => {
                                      info!("Server offered tunnel compression; enabling zlib frames");
                                      if let Ok(json) = serde_json::to_string(&TunnelMessage::CompressionAck {}) {
                                          let _ = tx_write.send(Message::Text(json.into())).await;
                                      }
                                      compress_out.store(true, Ordering::SeqCst);
                                  }
                                  TunnelMessage::HostnameAssigned { hostname } => {
                                      info!("[{}] Server assigned hostname to this client: {}", label(), hostname);
                                      events::emit(|| Event::HostnameAssigned {
                                          services: set
                                              .borrow()
                                              .current
                                              .iter()
                                              .map(|c| c.runtime.spec.label())
                                              .collect(),
                                          hostname: hostname.clone(),
                                      });
                                  }
                                  TunnelMessage::Notice { service, message } => {
                                      // Said here as well as in the server's log, which is
                                      // not where the person editing this file is looking.
                                      match service {
                                          Some(ref name) => warn!("[{}] The server says, about {}: {}", label(), name, message),
                                          None => warn!("[{}] The server says: {}", label(), message),
                                      }
                                      events::emit(|| Event::Notice {
                                          service: service.clone(),
                                          message: message.clone(),
                                      });
                                  }
                                  TunnelMessage::AuthAsk {
                                      id,
                                      url,
                                      request_headers,
                                      response_headers,
                                      timeout_ms,
                                      ..
                                  } => {
                                      // The server is asking about a visitor it cannot yet
                                      // admit (`forward` with `via: client`, #157). The
                                      // question arrives composed; this side calls the
                                      // endpoint on its own network and sends back the
                                      // verdict, never a body. Off the read loop, so a slow
                                      // endpoint holds up nothing else on this connection.
                                      // Only an endpoint this client's own config names, unless
                                      // it agreed to call the ones the server writes.
                                      let carried = set.borrow().clone();
                                      let specs = || carried.current.iter().map(|c| &c.runtime.spec);
                                      let permitted = crate::forward_ask::may_call(
                                          &url,
                                          specs().map(|s| s.visitor_auth_policy.as_ref()),
                                          specs().any(|s| s.allow_server_forward),
                                      );
                                      let tx = tx_write.clone();
                                      tokio::spawn(async move {
                                          let out = if permitted {
                                              crate::forward_ask::answer(
                                                  &url,
                                                  &request_headers,
                                                  &response_headers,
                                                  Duration::from_millis(timeout_ms),
                                              )
                                              .await
                                          } else {
                                              crate::forward_ask::refused(&url)
                                          };
                                          let verdict = TunnelMessage::AuthVerdict {
                                              id,
                                              status: out.status,
                                              headers: out.headers,
                                              error: out.error,
                                          };
                                          if let Ok(json) = serde_json::to_string(&verdict) {
                                              let _ = tx.send(Message::Text(json.into())).await;
                                          }
                                      });
                                  }
                                  TunnelMessage::ServerShutdown {} => {
                                      // The server is restarting: skip the reconnect backoff
                                      // once the socket drops so downtime stays minimal.
                                      info!("[{}] Server announced a graceful shutdown; will reconnect aggressively.", label());
                                      ended.server_announced_shutdown = true;
                                  }
                                  TunnelMessage::Pong { timestamp, .. } => {
                                      debug!("Pong received: {}", timestamp);
                                      health_report.pong_received();
                                      pongs.send_modify(|p| {
                                          p.count += 1;
                                          p.last = Instant::now();
                                      });
                                  }
                                  _ => {}
                              }
                          }
                      }
                   Some(Err(e)) => {
                      error!("Error reading from server socket: {:?}", e);
                      break;
                  }
                  None => {
                      warn!("WebSocket stream closed by server.");
                      break;
                  }
              }
          }
      }
    }
    ended
  }
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod tests;
