//! `--events`: the client as another program runs it.
//!
//! A program that starts the client, such as the desktop app, has two needs a
//! log does not meet: to know what state it is in without reading sentences,
//! and to stop it without killing it. So with `--events` the client writes one
//! JSON object a line on stdout for everything that changes, sends its log to
//! stderr, and takes commands on stdin, one a line. The end of stdin is a
//! command too, which is what keeps a client from outliving a program that
//! crashed.

use serde::Serialize;
use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{mpsc, watch};

/// Something that changed. A field is only ever added: a reader ignores the
/// events and the fields it does not know.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub(crate) enum Event {
  /// The configuration in force, at the start and after every reload.
  Configured {
    version: &'static str,
    services: Vec<Service>,
  },
  /// The configuration cannot be used. After a reload the previous one goes
  /// on; at the start the client ends.
  ConfigRejected { message: String },
  /// A connection is being opened for these services.
  Connecting {
    services: Vec<String>,
    server: String,
  },
  /// The server has taken the service: visitors reach it from now on.
  Up { service: String },
  /// The service has no connection any more.
  Down { service: String },
  /// The server gave the connection a hostname of its own choosing.
  HostnameAssigned {
    services: Vec<String>,
    hostname: String,
  },
  /// These services could not be connected. It is tried again until it works
  /// or the client is stopped.
  Refused {
    services: Vec<String>,
    reason: Reason,
    message: String,
    /// The release of a server that refused this one, from `check`.
    #[serde(skip_serializing_if = "Option::is_none")]
    server_version: Option<String>,
  },
  /// Something the server says about this client's configuration.
  Notice {
    service: Option<String>,
    message: String,
  },
  /// The answer to `expose`: the port that is open.
  Exposed { expose: crate::expose::Exposed },
  /// The answer to `expose --close`. It may not have been open.
  ExposeClosed { tunnel: String },
  /// The answer to `expose --list`.
  Exposes {
    exposes: Vec<crate::expose::Exposed>,
  },
  /// The server opens no port for the tunnel; `reason` is the server's word
  /// for why. A server that cannot be asked at all is [`Event::Refused`].
  ExposeRefused { reason: String, message: String },
  /// The answer to `requests`: the last ones, oldest first.
  Requests {
    requests: Vec<crate::requests::Request>,
  },
  /// The answer to `--events check` when the server takes the token. The
  /// other answer is [`Event::Refused`], with no services.
  Accepted { server_version: Option<String> },
  /// `bind`: the tunnels to listen for, at the start and after every reload.
  Binding {
    version: &'static str,
    tunnels: Vec<String>,
  },
  /// Programs of this computer reach the tunnel at this address.
  Bound {
    tunnel: String,
    address: String,
    port: u16,
  },
  /// They do not. It is tried again until it works.
  Unbound {
    tunnel: String,
    reason: Reason,
    message: String,
  },
  /// The answer to `bind --list`. The other answer is [`Event::Refused`],
  /// with no services.
  Tunnels { tunnels: Vec<Tunnel> },
}

/// One tunnel the token may bind, as [`Event::Tunnels`] lists it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Tunnel {
  /// What to write in `binds:`, with the organization.
  pub(crate) name: String,
  pub(crate) custom_name: Option<String>,
  pub(crate) client_name: Option<String>,
  pub(crate) protocol: String,
  pub(crate) target: String,
  pub(crate) encrypt: bool,
  pub(crate) available: bool,
}

/// One service of the configuration, as [`Event::Configured`] lists it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Service {
  pub(crate) name: String,
  pub(crate) hostnames: Vec<String>,
}

/// Why a connection was refused, for a reader to act on or translate.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reason {
  /// The server does not take the token.
  Token,
  /// The server has no room for another connection.
  Full,
  /// The two releases do not pair; the message names both.
  Release,
  /// A server module the configuration requires is not running.
  Modules,
  /// The server takes none of the visitor gates that were written.
  Access,
  /// Any other answer.
  Answer,
  /// No answer at all.
  Unreachable,
  /// No tunnel of that name that the token may bind.
  Missing,
  /// The tunnel is there, and no client to serve it.
  Offline,
  /// The local port cannot be listened on.
  Port,
}

impl Reason {
  /// What a status answered to the upgrade means.
  pub(crate) fn of_status(code: u16) -> Reason {
    match code {
      401 | 403 => Reason::Token,
      503 => Reason::Full,
      426 => Reason::Release,
      424 => Reason::Modules,
      _ => Reason::Answer,
    }
  }
}

/// What the program running this client asks of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
  /// Read the configuration again now instead of at the next look.
  Reload,
  /// Finish what is open and exit.
  Stop,
  /// Say what the last requests were.
  Requests,
}

/// The configuration that `specs` came of.
pub(crate) fn configured(specs: &[crate::service::ServiceSpec]) -> Event {
  Event::Configured {
    version: env!("CARGO_PKG_VERSION"),
    services: specs
      .iter()
      .map(|s| Service {
        name: s.label(),
        hostnames: s.hostnames.clone(),
      })
      .collect(),
  }
}

/// What the log puts before a reason to end, and a reader has no use for.
pub(crate) const FATAL: &str = "CRITICAL ERROR: ";

/// The configuration that cannot be used, and why.
pub(crate) fn rejected(why: &str) -> Event {
  Event::ConfigRejected {
    message: why.strip_prefix(FATAL).unwrap_or(why).to_string(),
  }
}

/// A question the server did not answer, and why.
pub(crate) fn refused(reason: Reason, message: String) -> Event {
  Event::Refused {
    services: Vec::new(),
    reason,
    message,
    server_version: None,
  }
}

static WANTED: AtomicBool = AtomicBool::new(false);

/// Turns events on for the process.
pub(crate) fn enable() {
  WANTED.store(true, Ordering::Relaxed);
}

/// Writes `event` on stdout when they are wanted. The closure keeps a client
/// nobody asked for events from putting one together.
pub(crate) fn emit(event: impl FnOnce() -> Event) {
  if WANTED.load(Ordering::Relaxed) {
    write_line(&mut std::io::stdout().lock(), &event());
  }
}

/// A reader that is gone is not this function's to report: the end of stdin
/// says so as well.
fn write_line(out: &mut impl Write, event: &Event) {
  if let Ok(json) = serde_json::to_string(event) {
    let _ = writeln!(out, "{json}");
    let _ = out.flush();
  }
}

/// Reads commands from stdin until it ends.
///
/// On a thread of its own rather than a runtime task: a read of stdin cannot
/// be called off, and a runtime waits for its blocking tasks before it ends.
pub(crate) fn commands() -> mpsc::Receiver<Command> {
  let (tx, rx) = mpsc::channel(4);
  std::thread::spawn(move || {
    read_commands(std::io::stdin().lock(), |c| tx.blocking_send(c).is_ok())
  });
  rx
}

/// Hands on each command of `input`, and [`Command::Stop`] at its end, until
/// `take` wants no more.
fn read_commands(input: impl BufRead, mut take: impl FnMut(Command) -> bool) {
  for line in input.lines().map_while(Result::ok) {
    let command = match line.trim() {
      "reload" => Command::Reload,
      "stop" => Command::Stop,
      "requests" => Command::Requests,
      // From a later release; this one cannot do it and says nothing.
      _ => continue,
    };
    if !take(command) {
      return;
    }
  }
  take(Command::Stop);
}

/// Reports services as they come up and go down.
pub(crate) async fn follow_services(
  mut ready: watch::Receiver<std::collections::HashMap<String, usize>>,
) {
  let mut before = BTreeSet::new();
  loop {
    let now: BTreeSet<String> = ready.borrow_and_update().keys().cloned().collect();
    for event in changes(&before, &now) {
      emit(|| event);
    }
    before = now;
    if ready.changed().await.is_err() {
      return;
    }
  }
}

fn changes(before: &BTreeSet<String>, now: &BTreeSet<String>) -> Vec<Event> {
  let gone = before
    .difference(now)
    .map(|s| Event::Down { service: s.clone() });
  let come = now
    .difference(before)
    .map(|s| Event::Up { service: s.clone() });
  gone.chain(come).collect()
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
