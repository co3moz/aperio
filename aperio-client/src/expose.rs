//! `aperio-client expose`: a public port on the server for a tunnel this
//! token's clients declare.
//!
//! `bind` needs a client on both sides. A game's players have none, so this
//! asks the server to listen for them. It is asked for with the tunnel token,
//! and the server decides: the token has to carry `allow_expose`, and the port
//! has to be one of its organization's. The port stays open until it is
//! closed, whether or not the client is connected, so the address is kept.

use aperio_config::expose::{OwnExpose, OwnExposeRequest};
use serde::Serialize;

use crate::config::{ClientSettings, build_http_url};
use crate::events::{Event, Reason, emit};

/// What is asked of the server.
pub(crate) enum Ask {
  Open {
    tunnel: String,
    request: OwnExposeRequest,
  },
  Close {
    tunnel: String,
  },
  List,
}

/// An open port, with the address somebody connects to.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Exposed {
  /// The advertised name, or the server's own.
  pub(crate) host: String,
  #[serde(flatten)]
  pub(crate) expose: OwnExpose,
}

/// What the server answered instead of doing it.
#[derive(Debug, PartialEq)]
pub(crate) enum Refusal {
  /// It did not get as far as the port.
  Connection(Reason, String),
  /// By its own word for why, one of `aperio_config::expose::ExposeRefusal`.
  Expose(String, String),
}

/// The word for a server that knows nothing of this.
pub(crate) const UNSUPPORTED: &str = "expose_unsupported";

impl From<Refusal> for Event {
  fn from(refusal: Refusal) -> Event {
    match refusal {
      Refusal::Connection(reason, message) => crate::events::refused(reason, message),
      Refusal::Expose(reason, message) => Event::ExposeRefused { reason, message },
    }
  }
}

/// Asks, says what came of it, and returns whether it was done.
pub(crate) async fn run(settings: &ClientSettings, ask: &Ask, events: bool) -> bool {
  match (answer(settings, ask).await, events) {
    (Ok(event), true) => {
      emit(|| event);
      true
    }
    (Ok(event), false) => {
      print!("{}", sentence(&event));
      true
    }
    (Err(refusal), true) => {
      emit(|| refusal.into());
      false
    }
    (Err(Refusal::Connection(_, message) | Refusal::Expose(_, message)), false) => {
      eprintln!("{message}");
      false
    }
  }
}

pub(crate) async fn answer(settings: &ClientSettings, ask: &Ask) -> Result<Event, Refusal> {
  let unreachable = |e: String| Refusal::Connection(Reason::Unreachable, e);
  let server = settings.server.as_deref().unwrap_or_default();
  let token = settings.token.as_deref().unwrap_or_default().trim();
  if token.is_empty() {
    let message = "no token is configured".to_string();
    return Err(Refusal::Connection(Reason::Token, message));
  }
  let host = url::Url::parse(server).ok();
  let host = host.as_ref().and_then(|u| u.host_str()).unwrap_or(server);
  let exposed = |expose: OwnExpose| Exposed {
    host: expose
      .advertised_host
      .clone()
      .unwrap_or_else(|| host.to_string()),
    expose,
  };

  let base = build_http_url(server, "/aperio/exposes").map_err(unreachable)?;
  let http = crate::bind_tunnels::http_client(settings);
  // A name goes into the path as one segment, whatever is in it.
  let at = |tunnel: &str| -> Result<url::Url, Refusal> {
    let mut url = url::Url::parse(&base).map_err(|e| unreachable(e.to_string()))?;
    if let Ok(mut path) = url.path_segments_mut() {
      path.push(tunnel);
    }
    Ok(url)
  };
  let request = match ask {
    Ask::Open { tunnel, request } => http.put(at(tunnel)?).json(request),
    Ask::Close { tunnel } => http.delete(at(tunnel)?),
    Ask::List => http.get(&base),
  };
  let answer = request
    .bearer_auth(token)
    .send()
    .await
    .map_err(|e| unreachable(e.to_string()))?;
  let status = answer.status();
  let body = answer.bytes().await.unwrap_or_default();
  if !status.is_success() {
    return Err(refusal(status.as_u16(), &body));
  }
  let garbled =
    |e: serde_json::Error| Refusal::Connection(Reason::Answer, format!("unreadable answer: {e}"));
  Ok(match ask {
    Ask::Open { .. } => Event::Exposed {
      expose: exposed(serde_json::from_slice(&body).map_err(garbled)?),
    },
    Ask::Close { tunnel } => Event::ExposeClosed {
      tunnel: tunnel.clone(),
    },
    Ask::List => {
      let all: Vec<OwnExpose> = serde_json::from_slice(&body).map_err(garbled)?;
      Event::Exposes {
        exposes: all.into_iter().map(exposed).collect(),
      }
    }
  })
}

fn refusal(status: u16, body: &[u8]) -> Refusal {
  let said: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
  if let Some(code) = said["code"].as_str() {
    let message = said["message"].as_str().unwrap_or_default();
    return Refusal::Expose(code.to_string(), message.to_string());
  }
  match status {
    // Refusals of ours have a code, so this is a server without the route.
    404 | 405 => Refusal::Expose(
      UNSUPPORTED.to_string(),
      "this server does not open ports for a client; it has to be 0.14.6 or later".to_string(),
    ),
    401 => {
      let message = "the server rejected the token (401)".to_string();
      Refusal::Connection(Reason::Token, message)
    }
    _ => Refusal::Connection(Reason::Answer, format!("the server answered HTTP {status}")),
  }
}

/// What a person reads.
fn sentence(event: &Event) -> String {
  let line = |e: &Exposed| {
    let state = match (&e.expose.error, e.expose.listening) {
      (Some(error), _) => format!(", not open: {error}"),
      (None, false) => ", not open".to_string(),
      (None, true) => String::new(),
    };
    format!(
      "{}  {}:{} ({}){state}\n",
      e.expose.tunnel, e.host, e.expose.port, e.expose.protocol
    )
  };
  match event {
    Event::Exposed { expose } => line(expose),
    Event::Exposes { exposes } if exposes.is_empty() => "No public port is open.\n".to_string(),
    Event::Exposes { exposes } => exposes.iter().map(line).collect(),
    Event::ExposeClosed { tunnel } => format!("{tunnel} has no public port any more.\n"),
    _ => String::new(),
  }
}

#[cfg(test)]
#[path = "expose_tests.rs"]
mod tests;
