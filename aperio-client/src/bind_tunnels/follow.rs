//! `aperio-client --events bind`: tunnels bound for a program that shows how
//! each of them is doing.
//!
//! The plain command settles at the start which tunnels there are, and leaves
//! the rest to whoever reads its output. A window has nobody reading, so this
//! one looks again and again: a tunnel whose computer comes on later is bound
//! then, one whose computer went off is said to be offline and keeps its
//! port, and a changed `binds:` is applied to the tunnels it changed.

use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::watch;
use tracing::{info, warn};

use super::listen::{self, Listening};
use super::{Binding, NoList, TunnelView, http_client, look, resolve_name, tokens_of};
use crate::config::{CliArgs, ClientSettings};
use crate::events::{self, Command, Event, Reason, emit};

/// Time between two looks at what the server has.
const LOOK_EVERY: Duration = Duration::from_secs(10);

/// Binds `names`, or the tunnels in `binds:`, or with neither whatever the
/// token may bind, until the program on the other end of stdin says stop.
pub(crate) async fn run(
  cli: &CliArgs,
  config: &str,
  mut settings: ClientSettings,
  names: &[String],
) -> ! {
  crate::tcp::spawn_shutdown_watcher();
  let mut reloads = take_commands();
  let mut follower = Follower::default();
  loop {
    follower.configure(&settings, names).await;
    loop {
      follower.round(&settings).await;
      let again = tokio::select! {
        () = tokio::time::sleep(LOOK_EVERY) => true,
        _ = reloads.changed() => false,
      };
      if again {
        continue;
      }
      match crate::config::reread_settings(cli, config) {
        Ok(changed) => {
          settings = changed;
          break;
        }
        Err(message) => {
          warn!("The configuration cannot be used ({message}); keeping the previous one");
          emit(|| Event::ConfigRejected { message });
        }
      }
    }
  }
}

/// Exits on `stop` whatever else is going on, and marks every `reload` on the
/// channel.
fn take_commands() -> watch::Receiver<()> {
  let (reload, reloads) = watch::channel(());
  let mut commands = events::commands();
  tokio::spawn(async move {
    while let Some(command) = commands.recv().await {
      match command {
        Command::Reload => {
          reload.send_replace(());
        }
        // These are for a client that is asked by visitors.
        Command::Requests => {}
        Command::Stop => {
          info!("Asked to stop.");
          std::process::exit(0);
        }
      }
    }
  });
  reloads
}

#[derive(Default)]
struct Follower {
  /// What to bind, or `None` for whatever there is.
  wanted: Option<aperio_config::Named<aperio_config::BindEntry>>,
  open: HashMap<String, (Binding, Listening)>,
  /// The last thing said about each tunnel, so it is said once.
  said: HashMap<String, Event>,
  /// Whether the server has taken this release since it last went away.
  paired: bool,
}

impl Follower {
  async fn configure(&mut self, settings: &ClientSettings, names: &[String]) {
    let entry = |name: &String| match settings.binds.get(name) {
      Some(value) => value.entry(),
      None => Default::default(),
    };
    let named: Vec<&String> = match names {
      [] => settings.binds.keys().collect(),
      _ => names.iter().collect(),
    };
    self.wanted = (!named.is_empty()).then(|| {
      named
        .into_iter()
        .map(|name| (name.clone(), entry(name)))
        .collect()
    });
    // Closed first: another entry may have been given the port.
    if let Some(wanted) = self.wanted.clone() {
      let open: Vec<String> = self.open.keys().cloned().collect();
      for name in open.iter().filter(|n| !wanted.contains_key(*n)) {
        self.close(name).await;
      }
      self.said.retain(|name, _| wanted.contains_key(name));
    }
    self.paired = false;
    emit(|| Event::Binding {
      version: env!("CARGO_PKG_VERSION"),
      tunnels: self.wanted.iter().flat_map(|w| w.keys().cloned()).collect(),
    });
  }

  async fn close(&mut self, name: &str) {
    if let Some((_, listening)) = self.open.remove(name) {
      listening.close().await;
    }
  }

  /// One look at the server, and every tunnel brought in line with it.
  async fn round(&mut self, settings: &ClientSettings) {
    let server = settings.server.as_deref().unwrap_or_default();
    let tokens = tokens_of(settings);
    let (seen, failure) = look(&http_client(settings), server, &tokens).await;
    let refusal = match failure {
      _ if tokens.is_empty() => Some((Reason::Token, "no token is configured".to_string())),
      Some(why) => {
        if matches!(why, NoList::Unreachable(_)) {
          self.paired = false;
        }
        Some((why.reason(), why.message()))
      }
      // The list is an ordinary request, which any release answers. Whether
      // this one may open a tunnel is told at a handshake.
      None if !self.paired => match crate::check::check_connection(settings).await {
        Event::Refused {
          reason: Reason::Release,
          message,
          ..
        } => Some((Reason::Release, message)),
        _ => {
          self.paired = true;
          None
        }
      },
      None => None,
    };

    let wanted = self.wanted.clone().unwrap_or_else(|| {
      // With the ones that were there before, which may be gone by now.
      let known = self.said.keys().cloned();
      seen
        .iter()
        .map(TunnelView::address)
        .chain(known)
        .map(|name| (name, Default::default()))
        .collect()
    });
    for (name, entry) in &wanted {
      let event = match self
        .reach(settings, server, name, entry, &seen, &refusal)
        .await
      {
        Ok((address, port)) => Event::Bound {
          tunnel: name.clone(),
          address,
          port,
        },
        Err((reason, message)) => Event::Unbound {
          tunnel: name.clone(),
          reason,
          message,
        },
      };
      if self.said.get(name) != Some(&event) {
        self.said.insert(name.clone(), event.clone());
        emit(|| event);
      }
    }
  }

  /// Sees to it that one tunnel is reached, and says where or why not.
  async fn reach(
    &mut self,
    settings: &ClientSettings,
    server: &str,
    name: &str,
    entry: &aperio_config::BindEntry,
    seen: &[TunnelView],
    refusal: &Option<(Reason, String)>,
  ) -> Result<(String, u16), (Reason, String)> {
    if let Some(release @ (Reason::Release, _)) = refusal {
      return Err(release.clone());
    }
    let binding = resolve_name(name, entry, seen, &settings.token).map_err(|why| {
      // What a token could not be asked about is not missing.
      refusal.clone().unwrap_or((Reason::Missing, why))
    })?;
    // A port that is written now and was found before is the same one.
    let fits = |(open, listening): &(Binding, Listening)| {
      open.listens_like(&binding) && binding.port.is_none_or(|p| p == listening.port)
    };
    if !self.open.get(name).is_some_and(fits) {
      self.close(name).await;
      let listening = listen::open(server, &binding)
        .await
        .map_err(|why| (Reason::Port, why))?;
      self
        .open
        .insert(name.to_string(), (binding.clone(), listening));
    }
    if !binding.available {
      return Err((
        Reason::Offline,
        format!("no client serves {} right now", binding.label),
      ));
    }
    let port = self.open[name].1.port;
    Ok((binding.address, port))
  }
}

impl Binding {
  /// Whether what comes in for this one is relayed as `other` wants it. The
  /// target is left out: it is the declaring client that dials it, and a port
  /// here that moved because of it would leave behind whoever uses it.
  fn listens_like(&self, other: &Binding) -> bool {
    let of = |b: &Binding| {
      (
        b.name.clone(),
        b.protocol.clone(),
        b.encrypt,
        b.idle_timeout,
        b.address.clone(),
        b.token.clone(),
        b.psk.clone(),
      )
    };
    of(self) == of(other)
  }
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;
