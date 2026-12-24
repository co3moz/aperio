//! Questions asked from inside another program: the answers are the events
//! that program reads, whatever goes wrong is an answer too, and one question
//! has nothing of the one before it.

use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread::JoinHandle;

/// Something that answers one request with `answer`, and what it was asked.
fn once(answer: &str) -> (String, JoinHandle<String>) {
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let at = listener.local_addr().unwrap().to_string();
  let answer = answer.to_string();
  let asked = std::thread::spawn(move || {
    let (mut socket, _) = listener.accept().unwrap();
    let mut text = String::new();
    let mut buf = [0; 4096];
    while !text.contains("\r\n\r\n") {
      let n = socket.read(&mut buf).unwrap();
      assert!(n > 0, "it hung up: {text}");
      text.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    socket.write_all(answer.as_bytes()).unwrap();
    text
  });
  (at, asked)
}

fn http(status: u16, body: &str) -> String {
  format!(
    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
    body.len()
  )
}

fn server(url: &str) -> Server<'_> {
  Server {
    url,
    token: "secret",
    proxy: None,
  }
}

/// A server that takes the connection and says which release it is.
fn accepting(release: &'static str) -> String {
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let url = format!("http://{}", listener.local_addr().unwrap());
  std::thread::spawn(move || {
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    let (socket, _) = listener.accept().unwrap();
    // The refusal this never gives is large, and its type is the library's.
    #[allow(clippy::result_large_err)]
    let _ = tokio_tungstenite::tungstenite::accept_hdr(
      socket,
      |request: &Request, mut response: Response| {
        assert_eq!(request.headers()["authorization"], "Bearer secret");
        let name = aperio_config::pairing::RELEASE_HEADER;
        response
          .headers_mut()
          .insert(name, release.parse().unwrap());
        Ok(response)
      },
    );
  });
  url
}

/// The app asks from a worker of a runtime, where a second one cannot be
/// waited for.
#[tokio::test]
async fn a_server_that_takes_the_token_says_its_release_inside_a_runtime_too() {
  let release = env!("CARGO_PKG_VERSION");
  let answer = connection(&server(&accepting(release))).unwrap();
  assert_eq!(answer["event"], "accepted");
  assert_eq!(answer["server_version"], release);
}

#[test]
fn a_server_that_does_not_is_an_answer_too() {
  let (at, _) = once(&http(401, "no such token"));
  let answer = connection(&server(&format!("http://{at}"))).unwrap();
  assert_eq!(answer["event"], "refused");
  assert_eq!(
    (answer["reason"].as_str(), answer["message"].as_str()),
    (Some("token"), Some("no such token"))
  );

  let nobody = TcpListener::bind("127.0.0.1:0").unwrap();
  let url = format!("http://{}", nobody.local_addr().unwrap());
  drop(nobody);
  let answer = connection(&server(&url)).unwrap();
  assert_eq!(answer["reason"], "unreachable");
}

/// The proxy of a client that runs is one for its whole process. Two servers
/// of one app may have one each.
#[test]
fn every_question_goes_through_its_own_proxy() {
  for name in ["one", "two"] {
    let (proxy, asked) = once("HTTP/1.1 502 X\r\n\r\n");
    let url = format!("https://{name}.example.com");
    let through = Server {
      proxy: Some(&proxy),
      ..server(&url)
    };
    assert_eq!(connection(&through).unwrap()["reason"], "unreachable");
    let asked = asked.join().unwrap();
    assert!(
      asked.starts_with(&format!("CONNECT {name}.example.com:443 ")),
      "{asked}"
    );
  }
  let (at, asked) = once(&http(401, ""));
  assert_eq!(
    connection(&server(&format!("http://{at}"))).unwrap()["reason"],
    "token"
  );
  assert!(asked.join().unwrap().starts_with("GET /"));
}

#[test]
fn a_proxy_that_is_none_is_said() {
  let through = Server {
    proxy: Some("socks5://proxy.example.com:1080"),
    ..server("https://aperio.example.com")
  };
  for answer in [
    connection(&through),
    tunnels(&through),
    close_port(&through, "game"),
  ] {
    let answer = answer.unwrap();
    assert_eq!(answer["event"], "config_rejected", "{answer}");
    assert_ne!(answer["message"], "");
  }
}

#[test]
fn a_file_is_checked_with_the_server_of_a_folder_it_starts() {
  let dir = std::env::temp_dir().join(format!("aperio-ask-{}", std::process::id()));
  std::fs::create_dir_all(dir.join("site")).unwrap();
  let file = dir.join("aperio.yaml");
  let site = dir.join("site");
  let check = |yaml: &str| {
    std::fs::write(&file, yaml).unwrap();
    config(&file).unwrap()
  };

  let answer = check(&format!(
    "services: {{shop: {{hostname: shop.example.com, serve: '{}'}}}}",
    site.display()
  ));
  assert_eq!(answer["event"], "configured", "{answer}");
  assert_eq!(answer["services"][0]["name"], "shop");
  assert_eq!(answer["services"][0]["hostnames"][0], "shop.example.com");

  let answer = check("services: {shop: {hostname: shop.example.com, targett: 3000}}");
  assert_eq!(answer["event"], "config_rejected");
  assert!(
    answer["message"].as_str().unwrap().contains("targett"),
    "{answer}"
  );
  // The words of the log are not part of a reason.
  let answer = check("services: {}");
  assert_eq!(answer["event"], "config_rejected");
  assert!(
    !answer["message"].as_str().unwrap().contains("CRITICAL"),
    "{answer}"
  );
  std::fs::remove_dir_all(&dir).unwrap();
  assert_eq!(config(&file).unwrap()["event"], "config_rejected");
}

#[test]
fn what_others_share_and_a_port_come_the_way_the_events_have_them() {
  let (at, asked) = once(&http(200, "[]"));
  let answer = tunnels(&server(&format!("http://{at}"))).unwrap();
  assert_eq!(answer["event"], "tunnels");
  assert_eq!(answer["tunnels"], serde_json::json!([]));
  assert!(asked.join().unwrap().starts_with("GET /aperio/tunnels "));

  let (at, _) = once(&http(401, ""));
  let answer = tunnels(&server(&format!("http://{at}"))).unwrap();
  assert_eq!(answer["reason"], "token");

  let open = r#"{"tunnel":"game","protocol":"tcp","port":25565,"listening":true}"#;
  let (at, asked) = once(&http(200, open));
  let url = format!("http://{at}");
  let answer = open_port(&server(&url), "game", Some(25565), Some("play.example.com")).unwrap();
  assert_eq!(answer["event"], "exposed");
  assert_eq!(answer["expose"]["port"], 25565);
  assert_eq!(answer["expose"]["host"], "127.0.0.1");
  let asked = asked.join().unwrap();
  assert!(asked.starts_with("PUT /aperio/exposes/game "), "{asked}");

  let refused = r#"{"code":"port_taken","message":"somebody has it"}"#;
  let (at, _) = once(&http(409, refused));
  let answer = open_port(&server(&format!("http://{at}")), "game", None, None).unwrap();
  assert_eq!(answer["event"], "expose_refused");
  assert_eq!(answer["reason"], "port_taken");

  let (at, asked) = once(&http(200, ""));
  let answer = close_port(&server(&format!("http://{at}")), "game").unwrap();
  assert_eq!(answer["event"], "expose_closed");
  assert!(
    asked
      .join()
      .unwrap()
      .starts_with("DELETE /aperio/exposes/game ")
  );
}

#[test]
fn a_mistake_in_here_does_not_end_the_program_that_asked() {
  assert!(answer(async { panic!("on purpose") }).is_err());
}
