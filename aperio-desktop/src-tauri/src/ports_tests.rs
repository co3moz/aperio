//! What ends up in the list of programs: websites, by a name a person knows
//! them by, and not the many other things that listen.

use super::*;
use std::net::TcpListener;

fn found(port: u16, name: &str) -> Found {
  Found {
    at: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port),
    name: name.into(),
  }
}

fn kept(all: Vec<Found>) -> Vec<(u16, String)> {
  worth_asking(all.into_iter())
    .into_iter()
    .map(|f| (f.at.port(), f.name))
    .collect()
}

/// A program that answers one request with `answer`.
fn answering(answer: &'static [u8]) -> SocketAddr {
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let at = listener.local_addr().unwrap();
  std::thread::spawn(move || {
    let (mut stream, _) = listener.accept().unwrap();
    let mut request = [0; 1024];
    let _ = stream.read(&mut request);
    let _ = stream.write_all(answer);
  });
  at
}

#[test]
fn what_listens_for_itself_is_left_out() {
  assert_eq!(
    kept(vec![
      found(5173, "node.exe"),
      found(445, "System"),
      found(6379, "redis-server.exe"),
      found(3000, "node"),
      found(51234, "Code.exe"),
      found(4000, ""),
    ]),
    [(3000, "node".to_string()), (5173, "node".to_string())]
  );
}

#[test]
fn a_program_on_both_address_families_is_one_entry() {
  let mut v6 = found(3000, "node");
  v6.at.set_ip(Ipv6Addr::LOCALHOST.into());
  assert_eq!(kept(vec![found(3000, "node"), v6]).len(), 1);
}

#[test]
fn a_website_is_known_by_its_title() {
  let page = front_page(answering(
    b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\n\r\n<html><head><TITLE lang=en>\n  Ben &amp; Jerry\n</TITLE>",
  ));
  assert_eq!(title_of(&page.unwrap()).as_deref(), Some("Ben & Jerry"));
}

#[test]
fn an_api_without_a_page_is_offered_without_a_title() {
  let page = front_page(answering(b"HTTP/1.1 404 Not Found\r\n\r\n{}")).unwrap();
  assert_eq!(title_of(&page), None);
}

#[test]
fn what_does_not_speak_http_is_not_offered() {
  assert_eq!(front_page(answering(b"-ERR unknown command\r\n")), None);
  assert_eq!(front_page(answering(b"")), None);
}

#[test]
fn a_program_that_says_nothing_is_not_waited_for() {
  let silent = TcpListener::bind("127.0.0.1:0").unwrap();
  let started = Instant::now();
  assert_eq!(front_page(silent.local_addr().unwrap()), None);
  assert!(started.elapsed() < ANSWER_WITHIN * 3);
}

#[test]
fn only_a_websites_own_title_counts() {
  let title = |status: &str, page: &str| title_of(&format!("HTTP/1.1 {status}\r\n\r\n{page}"));
  assert_eq!(title("200 OK", "<title>never closed"), None);
  assert_eq!(title("200 OK", "<title>  </title>"), None);
  // A letter whose lower case is longer must not shift the positions.
  assert_eq!(
    title("200 OK", "İİİ<title>İyi</title>").as_deref(),
    Some("İyi")
  );
  assert_eq!(
    title("200 OK", "<!-- the <title> tag --><title>Shop</title>").as_deref(),
    Some("Shop")
  );
  assert_eq!(title("404 Not Found", "<title>Not Found</title>"), None);
}

#[test]
fn websites_are_offered_and_the_rest_is_not() {
  let all = vec![
    found(3000, "node"),
    found(4000, "api"),
    found(5000, "mail"),
    found(6000, "slow"),
  ];
  let answers = BTreeMap::from([
    (
      3000,
      Some("HTTP/1.1 200 OK\r\n\r\n<title>Shop</title>".into()),
    ),
    (4000, Some("HTTP/1.1 404 Not Found\r\n\r\n".into())),
    (5000, None),
  ]);
  let offered: Vec<_> = offer(all, answers)
    .into_iter()
    .map(|p| (p.port, p.title))
    .collect();
  assert_eq!(offered, [(3000, Some("Shop".to_string())), (4000, None)]);
}

#[test]
fn everything_is_offered_when_nothing_can_be_asked() {
  let all = vec![found(3000, "node"), found(4000, "api")];
  assert_eq!(offer(all, BTreeMap::new()).len(), 2);
}

#[test]
fn asking_that_is_held_up_does_not_hold_up_the_list() {
  // As security software does to a program it has not seen before.
  let held = |_| {
    std::thread::sleep(Duration::from_secs(30));
    None
  };
  let started = Instant::now();
  let answers = ask_all(&[found(3000, "node")], held, Duration::from_millis(100));
  assert!(answers.is_empty());
  assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn what_programs_connect_to_is_listed_by_what_it_is() {
  let found = [
    (3389, false, "svchost.exe"),
    (135, false, "svchost.exe"),
    (25565, false, "java.exe"),
    (25565, true, "java.exe"),
    (5353, true, "chrome.exe"),
    (6379, false, "redis-server"),
    (2456, true, "valheim_server.exe"),
    (50000, false, "java.exe"),
    (8080, false, "aperio-client.exe"),
  ];
  let listed = servers(found.into_iter().map(|(p, u, n)| (p, u, n.to_string())));
  let short: Vec<_> = listed
    .iter()
    .map(|s| (s.port, s.protocol, s.known.unwrap_or(&s.name)))
    .collect();
  assert_eq!(
    short,
    [
      (3389, "tcp", "Remote Desktop"),
      (6379, "tcp", "Redis"),
      (25565, "tcp/udp", "Minecraft"),
      (2456, "udp", "valheim_server"),
    ]
  );
}
