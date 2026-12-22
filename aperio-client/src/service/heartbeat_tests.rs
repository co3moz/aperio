//! How a connection goes when it is asked to, and how long it may take: that
//! an open stream keeps it, that a written `reload_drain` bounds it, and that
//! the longest one on a shared connection counts.

use super::*;
use crate::service::tests::{TestConnection, connect, members_of, test_shared, test_spec};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn drains(of: &[Option<u64>]) -> Option<Duration> {
  let specs = of
    .iter()
    .enumerate()
    .map(|(i, drain)| {
      let mut spec = test_spec("ws://127.0.0.1:9/", "http://127.0.0.1:9");
      spec.name = Some(format!("s{i}"));
      spec.reload_drain = drain.map(Duration::from_secs);
      spec
    })
    .collect();
  let carrier = Carrier {
    tunnel_tx: mpsc::channel(1).0,
    pauses: Default::default(),
    gate_methods: None,
  };
  let runtimes = Runtimes::default().follow(&members_of(specs));
  drain_budget(&carrier.carry(&CarriedSet::default(), runtimes))
}

#[test]
fn a_connection_goes_on_for_as_long_as_its_most_patient_service() {
  assert_eq!(drains(&[Some(5)]), Some(Duration::from_secs(5)));
  assert_eq!(drains(&[Some(5), Some(30)]), Some(Duration::from_secs(30)));
  // Nothing written is as long as it takes.
  assert_eq!(drains(&[None]), None);
  assert_eq!(drains(&[Some(5), None]), None);
}

type Tunnel = tokio_tungstenite::WebSocketStream<TcpStream>;

/// One connection to a server that answers its heartbeats, with a TCP stream
/// open to an echoing backend. Answers the running connection, the server's
/// end of the tunnel and what `reload_drain` made of it.
async fn with_an_open_stream(reload_drain: Option<Duration>) -> (TestConnection, Tunnel) {
  let backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let address = backend.local_addr().unwrap().to_string();
  tokio::spawn(async move {
    let (mut stream, _) = backend.accept().await.unwrap();
    let mut buf = [0u8; 64];
    while let Ok(n) = stream.read(&mut buf).await {
      if n == 0 || stream.write_all(&buf[..n]).await.is_err() {
        return;
      }
    }
  });
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("ws://{}/", listener.local_addr().unwrap());
  let mut spec = test_spec(&url, "");
  spec.tcp_target = Some(address);
  spec.reload_drain = reload_drain;
  let connection = connect(vec![spec], test_shared());
  let (stream, _) = listener.accept().await.unwrap();
  let mut tunnel = crate::accept_paired(stream).await.unwrap();
  let open = TunnelMessage::TcpOpen {
    stream_id: "t".to_string(),
    target: None,
    visitor: None,
    service: None,
  };
  say(&mut tunnel, &open).await;
  echo(&mut tunnel).await;
  (connection, tunnel)
}

async fn say(tunnel: &mut Tunnel, message: &TunnelMessage) {
  let json = serde_json::to_string(message).unwrap();
  tunnel.send(Message::Text(json.into())).await.unwrap();
}

/// Answers heartbeats until the connection says something `wanted` says yes
/// to; `None` when it closes first.
async fn until(tunnel: &mut Tunnel, wanted: impl Fn(&TunnelMessage) -> bool) -> Option<()> {
  let heard = async {
    loop {
      let message = match tunnel.next().await {
        Some(Ok(Message::Text(text))) => serde_json::from_str::<TunnelMessage>(&text).unwrap(),
        // Bytes of the stream, which these tests read as "it is alive".
        Some(Ok(Message::Binary(frame))) => match decode_binary_frame(&frame) {
          Some((_, id, _)) => TunnelMessage::TcpData {
            stream_id: id.to_string(),
            data: String::new(),
          },
          None => continue,
        },
        Some(Ok(Message::Close(_))) | None => return None,
        _ => continue,
      };
      if let TunnelMessage::Ping { timestamp, .. } = &message {
        let pong = TunnelMessage::Pong {
          timestamp: *timestamp,
          version: None,
          protocol: None,
        };
        say(tunnel, &pong).await;
      }
      if wanted(&message) {
        return Some(());
      }
    }
  };
  tokio::time::timeout(Duration::from_secs(8), heard)
    .await
    .expect("the connection said nothing of the kind")
}

/// Sends a few bytes over the stream and waits for the backend's echo.
async fn echo(tunnel: &mut Tunnel) {
  let data = TunnelMessage::TcpData {
    stream_id: "t".to_string(),
    data: base64::prelude::BASE64_STANDARD.encode(b"ping"),
  };
  say(tunnel, &data).await;
  until(tunnel, |m| matches!(m, TunnelMessage::TcpData { .. }))
    .await
    .expect("the stream is open");
}

#[tokio::test]
async fn a_finishing_connection_stays_until_its_stream_ends() {
  let (connection, mut tunnel) = with_an_open_stream(None).await;
  connection.stop.send_replace(Stop::Finish);
  until(&mut tunnel, |m| matches!(m, TunnelMessage::Draining {}))
    .await
    .expect("it takes nothing new");
  // Past the acknowledgement, and still relaying and still sending
  // heartbeats: the server would give up on a connection that went quiet.
  until(&mut tunnel, |m| matches!(m, TunnelMessage::Ping { .. })).await;
  tokio::time::sleep(Duration::from_millis(200)).await;
  echo(&mut tunnel).await;
  until(&mut tunnel, |m| matches!(m, TunnelMessage::Ping { .. }))
    .await
    .expect("a heartbeat while it waits");
  assert!(!connection.task.is_finished());

  let close = TunnelMessage::TcpClose {
    stream_id: "t".to_string(),
  };
  say(&mut tunnel, &close).await;
  assert!(until(&mut tunnel, |_| false).await.is_none(), "it closes");
}

#[tokio::test]
async fn a_written_drain_ends_the_wait() {
  let budget = Duration::from_millis(400);
  let (connection, mut tunnel) = with_an_open_stream(Some(budget)).await;
  connection.stop.send_replace(Stop::Finish);
  let asked = Instant::now();
  assert!(until(&mut tunnel, |_| false).await.is_none(), "it closes");
  let took = asked.elapsed();
  assert!(took >= budget, "after {took:?}");
  assert!(took < budget + Duration::from_secs(2), "after {took:?}");
}

#[tokio::test]
async fn a_drain_of_zero_does_not_wait_at_all() {
  let (connection, mut tunnel) = with_an_open_stream(Some(Duration::ZERO)).await;
  connection.stop.send_replace(Stop::Finish);
  let announced = until(&mut tunnel, |m| matches!(m, TunnelMessage::Draining {})).await;
  assert!(announced.is_none(), "it closes without a word");
}

#[tokio::test]
async fn a_connection_told_to_make_room_waits_for_a_quiet_moment() {
  let (connection, mut tunnel) = with_an_open_stream(None).await;
  connection.stop.send_replace(Stop::WhenQuiet);
  // It goes on as it was, so the next heartbeat comes with no `Draining`
  // before it.
  tokio::time::sleep(Duration::from_millis(200)).await;
  echo(&mut tunnel).await;
  let close = TunnelMessage::TcpClose {
    stream_id: "t".to_string(),
  };
  say(&mut tunnel, &close).await;
  until(&mut tunnel, |m| matches!(m, TunnelMessage::Draining {}))
    .await
    .expect("now it goes");
  assert!(until(&mut tunnel, |_| false).await.is_none(), "it closes");
}
