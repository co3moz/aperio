//! What a program that has the client built in asks it for one answer.
//!
//! The desktop app is such a program. Each question is one that the command
//! line answers too and then exits (`check`, `bind --list`, `expose`), and the
//! answer is the event `--events` prints for it. Asked here it takes no new
//! process, which matters on a computer whose security software looks at every
//! program again each time it is started.
//!
//! An answer comes of the question alone: `APERIO_*` variables and a
//! `~/.aperio.yaml` of whoever is at the computer have no say in it. Nothing is
//! kept for the next question either, for that may be about another server.

use std::future::Future;
use std::path::Path;

use aperio_config::expose::OwnExposeRequest;
use aperio_config::layers::{self, Layer};
use serde_json::Value;
use serde_yaml::Mapping;

use crate::config::{ClientSettings, load_file_config_tree, settings_from};
use crate::events::{self, Event};
use crate::expose::Ask;

/// The server a question is for.
#[derive(Clone, Copy, Debug)]
pub struct Server<'a> {
  pub url: &'a str,
  pub token: &'a str,
  /// The HTTP proxy it is reached through.
  pub proxy: Option<&'a str>,
}

impl Server<'_> {
  fn settings(&self) -> Result<ClientSettings, String> {
    let mut server = Mapping::new();
    server.insert("url".into(), self.url.into());
    server.insert("token".into(), self.token.into());
    if let Some(proxy) = self.proxy {
      server.insert("proxy".into(), proxy.into());
    }
    let mut file = Mapping::new();
    file.insert("server".into(), server.into());
    settings(file)
  }
}

/// `check`: whether the server takes the token.
pub fn connection(server: &Server) -> Result<Value, String> {
  answer(async {
    match server.settings() {
      Ok(settings) => crate::check::check_connection(&settings).await,
      Err(e) => events::rejected(&e),
    }
  })
}

/// `check --config-only`: whether a client would start with this file.
pub fn config(file: &Path) -> Result<Value, String> {
  answer(async {
    let read = load_file_config_tree(Some(&file.to_string_lossy()));
    let checked = match read.and_then(|(file, _)| settings(file)) {
      Ok(mut settings) => crate::check::check_config(&mut settings).await,
      Err(e) => Err(e),
    };
    match checked {
      Ok(specs) => events::configured(&specs),
      Err(e) => events::rejected(&e),
    }
  })
}

/// `bind --list`: the tunnels the token may bind.
pub fn tunnels(server: &Server) -> Result<Value, String> {
  answer(async {
    match server.settings() {
      Ok(settings) => match crate::bind_tunnels::listing(&settings, server.url).await {
        Ok(seen) => crate::bind_tunnels::listed(&seen),
        Err((reason, message)) => events::refused(reason, message),
      },
      Err(e) => events::rejected(&e),
    }
  })
}

/// `expose`: a public port for a tunnel of this token's clients.
pub fn open_port(
  server: &Server,
  tunnel: &str,
  port: Option<u16>,
  host: Option<&str>,
) -> Result<Value, String> {
  let request = OwnExposeRequest {
    port,
    advertised_host: host.map(str::to_string),
    ..OwnExposeRequest::default()
  };
  let tunnel = tunnel.to_string();
  expose(server, Ask::Open { tunnel, request })
}

/// `expose --close`.
pub fn close_port(server: &Server, tunnel: &str) -> Result<Value, String> {
  let tunnel = tunnel.to_string();
  expose(server, Ask::Close { tunnel })
}

fn expose(server: &Server, ask: Ask) -> Result<Value, String> {
  answer(async {
    match server.settings() {
      Ok(settings) => crate::expose::answer(&settings, &ask)
        .await
        .unwrap_or_else(Event::from),
      Err(e) => events::rejected(&e),
    }
  })
}

/// One file and nothing over it.
fn settings(file: Mapping) -> Result<ClientSettings, String> {
  settings_from(layers::assemble(vec![(Layer::Local, file)], Vec::new())?)
}

/// Waits for an answer. `Err` is that there is none: a panic is this
/// program's own mistake, and no reason for the one that asked to end.
///
/// On a thread of its own, for who asks may be in a runtime already, where
/// another one cannot be waited for.
fn answer(question: impl Future<Output = Event> + Send) -> Result<Value, String> {
  std::thread::scope(|scope| {
    let asked = scope.spawn(|| {
      let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
      let event = runtime.block_on(question);
      // Whatever it started ends here, such as the server for a folder that a
      // check of the configuration starts. A name that is still being looked
      // up is not waited for.
      runtime.shutdown_background();
      serde_json::to_value(event).map_err(|e| e.to_string())
    });
    asked
      .join()
      .unwrap_or_else(|_| Err("the question was not answered".to_string()))
  })
}

#[cfg(test)]
#[path = "ask_tests.rs"]
mod tests;
