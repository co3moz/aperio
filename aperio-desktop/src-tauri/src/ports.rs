//! The programs on this computer that can be shared, so that picking one is a
//! click and nobody has to know what a port is: the ones that answer like a
//! website, and the ones other programs connect to.
//!
//! A computer in use has dozens of programs listening, and nearly all of them
//! are talking to themselves. What is left out here is what makes the list
//! readable: ports the system hands out for a moment, programs that are part
//! of it, and whatever does not speak HTTP. The rest is asked for its front
//! page, whose title says more than any program name.

use listeners::{Listener, Protocol, SocketState};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct LocalProgram {
  pub port: u16,
  /// The program's file name without its extension.
  pub name: String,
  /// The title of its front page, when it has one.
  pub title: Option<String>,
}

/// From here on up a port is one the system picked for a program that did not
/// care which. A website is started on a port somebody chose.
const FIRST_PASSING_PORT: u16 = 49152;

/// How long a program may take over its front page.
const ANSWER_WITHIN: Duration = Duration::from_millis(700);

/// How long the list is waited for, whatever becomes of the asking. A limit of
/// its own, because the one above does not always hold: security software can
/// keep every network call of a program it has never seen waiting for most of
/// a minute, and the first start of this app is when it has never seen it.
const LIST_WITHIN: Duration = Duration::from_millis(1500);

/// As much of a page as is read in search of its title.
const ENOUGH_OF_A_PAGE: usize = 64 * 1024;

/// Programs that are never what someone means to share. They are not asked
/// either: a database takes a web request for an attack and logs it. Lower
/// case, without `.exe`.
const NEVER_MEANT: &[&str] = &[
  // Windows
  "system",
  "[system process]",
  "svchost",
  "lsass",
  "services",
  "wininit",
  "spoolsv",
  "wmpnetwk",
  "mdnsresponder",
  // macOS
  "controlcenter",
  "controlce",
  "rapportd",
  "launchd",
  "sharingd",
  "identityservicesd",
  // Databases
  "redis-server",
  "postgres",
  "mysqld",
  "mariadbd",
  "mongod",
  "sqlservr",
  // This app's own.
  "aperio-client",
  "aperio-desktop",
];

/// The databases above: no website, and exactly what somebody wants to reach
/// from another computer.
const DATABASES: &[&str] = &[
  "redis-server",
  "postgres",
  "mysqld",
  "mariadbd",
  "mongod",
  "sqlservr",
];

/// What is at a port by custom, whatever the program that listens there is
/// called: Windows' own Remote Desktop is one of a dozen `svchost`s.
const BY_CUSTOM: &[(u16, &str)] = &[
  (22, "SSH"),
  (1433, "SQL Server"),
  (3306, "MySQL"),
  (3389, "Remote Desktop"),
  (5432, "PostgreSQL"),
  (5900, "VNC"),
  (6379, "Redis"),
  (19132, "Minecraft Bedrock"),
  (25565, "Minecraft"),
  (27017, "MongoDB"),
];

/// UDP ports on which computers of one network find each other. Programs of
/// every kind listen there, and none of them for a visitor.
const FINDING_EACH_OTHER: &[u16] = &[
  53, 67, 68, 123, 137, 138, 500, 1900, 3702, 4500, 5050, 5353, 5355,
];

/// Something another program can connect to.
#[derive(Serialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalServer {
  /// What is at this port by custom.
  pub known: Option<&'static str>,
  pub port: u16,
  /// `tcp`, `udp` or `tcp/udp`.
  pub protocol: &'static str,
  /// The program's file name without its extension.
  pub name: String,
}

pub fn local_servers() -> Vec<LocalServer> {
  let listening = listeners::get_all().unwrap_or_default();
  servers(listening.into_iter().filter(is_local).map(|l| {
    let udp = matches!(l.protocol, Protocol::UDP);
    (l.socket.port(), udp, l.process.name)
  }))
}

/// One entry a port, the ones with a name everybody knows first.
fn servers(found: impl Iterator<Item = (u16, bool, String)>) -> Vec<LocalServer> {
  let mut by_port: BTreeMap<u16, (BTreeSet<bool>, String)> = BTreeMap::new();
  for (port, udp, name) in found.filter(|(port, ..)| *port < FIRST_PASSING_PORT) {
    let name = plain_name(&name);
    let lower = name.to_lowercase();
    let meant = !name.is_empty()
      && (!NEVER_MEANT.contains(&lower.as_str()) || DATABASES.contains(&lower.as_str()));
    let known = known_at(port).is_some();
    if (udp && FINDING_EACH_OTHER.contains(&port)) || !(meant || known) {
      continue;
    }
    by_port
      .entry(port)
      .or_insert_with(|| (BTreeSet::new(), name))
      .0
      .insert(udp);
  }
  let mut servers: Vec<LocalServer> = by_port
    .into_iter()
    .map(|(port, (udp, name))| LocalServer {
      known: known_at(port),
      port,
      protocol: match (udp.contains(&false), udp.contains(&true)) {
        (true, true) => "tcp/udp",
        (false, true) => "udp",
        _ => "tcp",
      },
      name,
    })
    .collect();
  servers.sort_by_key(|s| (s.known.is_none(), s.port));
  servers
}

fn known_at(port: u16) -> Option<&'static str> {
  let known = BY_CUSTOM.iter().find(|(p, _)| *p == port);
  known.map(|(_, name)| *name)
}

/// The ports something listens on, for telling whether what is shared is
/// running. Looked up rather than connected to: a game or a database takes a
/// connection that says nothing for a visitor with a problem, and writes it
/// down every time.
pub struct Listening(BTreeSet<(u16, bool)>);

impl Listening {
  #[cfg(test)]
  pub fn at(ports: &[(u16, bool)]) -> Listening {
    Listening(ports.iter().copied().collect())
  }

  pub fn now() -> Listening {
    let all = listeners::get_all().unwrap_or_default();
    let local = all.into_iter().filter(is_local);
    Listening(
      local
        .map(|l| (l.socket.port(), matches!(l.protocol, Protocol::UDP)))
        .collect(),
    )
  }

  pub fn tcp(&self, port: u16) -> bool {
    // The list has gaps where another user's programs are, and one that is
    // not in it has no connection to be bothered by unless it is one of them.
    self.0.contains(&(port, false)) || answers(port)
  }

  pub fn udp(&self, port: u16) -> bool {
    self.0.contains(&(port, true))
  }
}

fn answers(port: u16) -> bool {
  let at = |ip: IpAddr| SocketAddr::new(ip, port);
  [
    at(Ipv4Addr::LOCALHOST.into()),
    at(Ipv6Addr::LOCALHOST.into()),
  ]
  .iter()
  .any(|at| TcpStream::connect_timeout(at, Duration::from_millis(200)).is_ok())
}

pub fn local_programs() -> Vec<LocalProgram> {
  let listening = listeners::get_all().unwrap_or_default();
  let found = worth_asking(
    listening
      .into_iter()
      .filter(is_reachable_tcp)
      .map(|l| Found {
        at: SocketAddr::new(loopback(l.socket.ip()), l.socket.port()),
        name: l.process.name,
      }),
  );
  let answers = ask_all(&found, front_page, LIST_WITHIN);
  offer(found, answers)
}

/// What came of asking a program for its front page: the page, or `None` from
/// something that is no website.
type Answer = Option<String>;

/// Asks everything at once and returns what has answered in time, by port.
fn ask_all(
  found: &[Found],
  ask: impl Fn(SocketAddr) -> Answer + Send + Copy + 'static,
  within: Duration,
) -> BTreeMap<u16, Answer> {
  let (tx, rx) = mpsc::channel();
  for at in found.iter().map(|f| f.at) {
    let tx = tx.clone();
    // Left to itself: one that is held up ends when it can, unheard.
    std::thread::spawn(move || tx.send((at.port(), ask(at))));
  }
  drop(tx);
  let until = Instant::now() + within;
  let mut answers = BTreeMap::new();
  while let Ok((port, answer)) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
    answers.insert(port, answer);
  }
  answers
}

/// The websites among what was asked. When nothing at all came back it is the
/// asking that does not work, and everything is offered by its name: a long
/// list is of more use than one that says nothing is running.
fn offer(found: Vec<Found>, answers: BTreeMap<u16, Answer>) -> Vec<LocalProgram> {
  let mut programs: Vec<LocalProgram> = found
    .into_iter()
    .filter_map(|f| {
      let port = f.at.port();
      let title = match answers.get(&port) {
        Some(Some(page)) => title_of(page),
        None if answers.is_empty() => None,
        _ => return None,
      };
      Some(LocalProgram {
        port,
        name: f.name,
        title,
      })
    })
    .collect();
  // Pages first: something with a title is made to be looked at.
  programs.sort_by_key(|p| (p.title.is_none(), p.port));
  programs
}

/// Something listening, at an address it can be asked at.
#[derive(Clone, Debug, PartialEq)]
struct Found {
  at: SocketAddr,
  name: String,
}

/// Something `http://localhost:<port>` reaches.
fn is_reachable_tcp(listener: &Listener) -> bool {
  matches!(listener.protocol, Protocol::TCP) && is_local(listener)
}

/// Something that waits to be reached at this computer's own address. A UDP
/// socket has no state to say that it waits.
fn is_local(listener: &Listener) -> bool {
  let ip = listener.socket.ip();
  let waits = match listener.protocol {
    Protocol::TCP => matches!(listener.state, SocketState::Listen),
    Protocol::UDP => true,
  };
  waits && (ip.is_loopback() || ip.is_unspecified())
}

fn plain_name(name: &str) -> String {
  name.strip_suffix(".exe").unwrap_or(name).trim().to_string()
}

fn loopback(ip: IpAddr) -> IpAddr {
  match ip {
    IpAddr::V4(ip) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
    IpAddr::V6(ip) if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
    ip => ip,
  }
}

/// One entry a port, without what is never meant.
fn worth_asking(found: impl Iterator<Item = Found>) -> Vec<Found> {
  let mut by_port: BTreeMap<u16, Found> = BTreeMap::new();
  for mut one in found.filter(|f| f.at.port() < FIRST_PASSING_PORT) {
    one.name = plain_name(&one.name);
    if one.name.is_empty() || NEVER_MEANT.contains(&one.name.to_lowercase().as_str()) {
      continue;
    }
    by_port.entry(one.at.port()).or_insert(one);
  }
  by_port.into_values().collect()
}

/// What the program answers a browser asking for its front page, or `None`
/// when that is no web page's answer.
fn front_page(at: SocketAddr) -> Answer {
  let until = Instant::now() + ANSWER_WITHIN;
  let mut stream = TcpStream::connect_timeout(&at, ANSWER_WITHIN).ok()?;
  stream.set_write_timeout(Some(ANSWER_WITHIN)).ok()?;
  write!(
    stream,
    "GET / HTTP/1.1\r\nHost: localhost:{}\r\nUser-Agent: aperio-desktop\r\nAccept: text/html\r\nConnection: close\r\n\r\n",
    at.port()
  )
  .ok()?;
  let mut got = Vec::new();
  let mut chunk = [0; 8192];
  while got.len() < ENOUGH_OF_A_PAGE {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
      break;
    }
    match stream.read(&mut chunk) {
      Ok(n) if n > 0 => got.extend_from_slice(&chunk[..n]),
      _ => break,
    }
    // Before the rest arrives, which for something else may be never.
    if got.len() >= 5 && !got.starts_with(b"HTTP/") {
      return None;
    }
  }
  got
    .starts_with(b"HTTP/")
    .then(|| String::from_utf8_lossy(&got).into_owned())
}

/// The text between a page's `<title>` tags, as one short line. The title of
/// an error page is that of the error, so it is none.
fn title_of(answer: &str) -> Option<String> {
  let status = answer.split(' ').nth(1)?.get(..3)?;
  if !status.starts_with(['2', '3']) {
    return None;
  }
  let page = without_comments(answer);
  // Same length as `page`, so a position in one is a position in the other.
  let lower = page.to_ascii_lowercase();
  let tag = lower.find("<title")?;
  let start = tag + lower[tag..].find('>')? + 1;
  let end = start + lower[start..].find("</title")?;
  let mut title = page[start..end]
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ");
  for (escaped, plain) in [
    ("&lt;", "<"),
    ("&gt;", ">"),
    ("&quot;", "\""),
    ("&#39;", "'"),
    ("&amp;", "&"),
  ] {
    title = title.replace(escaped, plain);
  }
  let title: String = title.chars().take(60).collect();
  (!title.is_empty()).then_some(title)
}

/// A page may talk about its title before it gives it.
fn without_comments(page: &str) -> String {
  let mut kept = String::with_capacity(page.len());
  let mut rest = page;
  while let Some((before, after)) = rest.split_once("<!--") {
    kept.push_str(before);
    rest = after.split_once("-->").map_or("", |(_, after)| after);
  }
  kept + rest
}

#[cfg(test)]
#[path = "ports_tests.rs"]
mod tests;
