//! Asking for a public port: what goes to the server, and how its answers and
//! its refusals reach whoever asked.

use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A server that answers one request, and what it was asked.
async fn server(status: u16, body: &str) -> (String, tokio::task::JoinHandle<String>) {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("http://{}", listener.local_addr().unwrap());
  let answer = format!(
    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
    body.len()
  );
  let asked = tokio::spawn(async move {
    let (mut sock, _) = listener.accept().await.unwrap();
    let mut buf = vec![0u8; 4096];
    let mut text = String::new();
    // Head and body may come in two pieces.
    while !text.ends_with('}') && !(text.ends_with("\r\n\r\n") && !text.starts_with("PUT")) {
      let n = sock.read(&mut buf).await.unwrap();
      text.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    sock.write_all(answer.as_bytes()).await.unwrap();
    text
  });
  (url, asked)
}

fn settings(server: &str) -> ClientSettings {
  let mut settings = crate::tests::settings("");
  settings.server = Some(server.to_string());
  settings.token = Some("secret".into());
  settings
}

fn open(tunnel: &str) -> Ask {
  Ask::Open {
    tunnel: tunnel.into(),
    request: OwnExposeRequest {
      port: Some(25565),
      ..OwnExposeRequest::default()
    },
  }
}

#[tokio::test]
async fn a_port_is_asked_for_and_its_address_is_said() {
  let body = r#"{"tunnel":"my/game","protocol":"tcp","port":25565,"listening":true}"#;
  let (url, asked) = server(200, body).await;
  let Ok(Event::Exposed { expose }) = carry_out(&settings(&url), &open("my/game")).await else {
    panic!("not exposed");
  };
  assert_eq!(
    (expose.host.as_str(), expose.expose.port),
    ("127.0.0.1", 25565)
  );
  let asked = asked.await.unwrap();
  assert!(
    asked.starts_with("PUT /aperio/exposes/my%2Fgame "),
    "{asked}"
  );
  assert!(asked.contains("Bearer secret"), "{asked}");
  assert!(asked.ends_with(r#"{"port":25565}"#), "{asked}");
}

#[tokio::test]
async fn the_name_to_tell_visitors_goes_before_the_servers() {
  let body = r#"[{"tunnel":"a","protocol":"udp","port":1,"advertised_host":"play.example.com","listening":false,"error":"in use"}]"#;
  let (url, _) = server(200, body).await;
  let event = carry_out(&settings(&url), &Ask::List).await.unwrap();
  assert_eq!(
    sentence(&event),
    "a  play.example.com:1 (udp), not open: in use\n"
  );
}

#[tokio::test]
async fn a_refusal_keeps_the_servers_word_for_it() {
  let (url, _) = server(
    409,
    r#"{"code":"expose_taken","message":"port 1 is in use"}"#,
  )
  .await;
  let refused = carry_out(&settings(&url), &open("a")).await.unwrap_err();
  let taken = Refusal::Expose("expose_taken".into(), "port 1 is in use".into());
  assert_eq!(refused, taken);
}

#[test]
fn a_server_without_this_and_one_that_does_not_know_the_token_are_told_apart() {
  assert!(matches!(refusal(404, b"Not Found"), Refusal::Expose(word, _) if word == UNSUPPORTED));
  assert!(matches!(
    refusal(401, b""),
    Refusal::Connection(Reason::Token, _)
  ));
  assert!(matches!(
    refusal(502, b""),
    Refusal::Connection(Reason::Answer, _)
  ));
}
