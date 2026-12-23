//! What is set up, and the three clients that carry it out.

use crate::engine::{Engine, Job, bundled_client};
use crate::log::Log;
use crate::ports::Listening;
use crate::settings::plan::Plan;
use crate::settings::{Connection, Offer, Protocol, Refused, Server, Service, Settings, Source};
use crate::status::{Learned, Status};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

/// The window's name for the message that something changed.
const CHANGED: &str = "changed";

/// Time between two looks at whether what is shared is there.
const LOOK_EVERY: Duration = Duration::from_secs(4);

pub struct App {
  file: PathBuf,
  settings: Mutex<Settings>,
  /// Held over a whole change, which asks the client and takes a moment. The
  /// settings can be read all the while.
  changing: Mutex<()>,
  /// The services and offers whose program is not running.
  asleep: Mutex<BTreeSet<String>>,
  pub log: Log,
  pub sharing: Engine,
  offering: Engine,
  pub using: Engine,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl App {
  /// Reads what was set up in `dir` and puts it in force: what was on when
  /// the app was closed is on again.
  pub fn start(handle: &AppHandle, dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let file = dir.join("settings.json");
    let settings = Settings::read(&file);
    let client = bundled_client(&std::env::current_exe()?);
    let log = Log::new(dir.join("log.txt"));
    log.app_said(&format!("started, version {}", env!("CARGO_PKG_VERSION")));
    let engine = |job| {
      let notify = handle.clone();
      Engine::new(
        job,
        client.clone(),
        dir.clone(),
        log.clone(),
        Box::new(move |learned| {
          if let Some(learned) = learned {
            notify.state::<App>().learned(learned);
          }
          let _ = notify.emit(CHANGED, ());
        }),
      )
    };
    handle.manage(App {
      file,
      settings: Mutex::new(settings),
      changing: Mutex::default(),
      asleep: Mutex::default(),
      sharing: engine(Job::Share),
      offering: engine(Job::Offer),
      using: engine(Job::Use),
      log,
    });
    handle.state::<App>().apply()?;
    let watched = handle.clone();
    std::thread::spawn(move || {
      loop {
        if watched.state::<App>().look() {
          let _ = watched.emit(CHANGED, ());
        }
        std::thread::sleep(LOOK_EVERY);
      }
    });
    Ok(())
  }

  pub fn settings(&self) -> Settings {
    lock(&self.settings).clone()
  }

  /// Makes a change, keeps it and puts it in force. A change the client would
  /// not start with is not made.
  pub fn change<T>(
    &self,
    make: impl FnOnce(&mut Settings) -> Result<T, Refused>,
  ) -> Result<T, Refused> {
    let _alone = lock(&self.changing);
    let before = self.settings();
    let mut next = before.clone();
    let made = make(&mut next)?;
    for (engine, was, is) in [
      (&self.sharing, before.sharing(), next.sharing()),
      (&self.offering, before.offering(), next.offering()),
      (&self.using, before.using(), next.using()),
    ] {
      if let Some(plan) = is
        && was.as_ref() != Some(&plan)
      {
        engine.check(&plan)?;
      }
    }
    self.keep(next)?;
    Ok(made)
  }

  /// Whether the client would start with `plan`, whatever is on.
  pub fn check(&self, engine: &Engine, plan: Option<Plan>) -> Result<(), Refused> {
    plan.map_or(Ok(()), |plan| engine.check(&plan))
  }

  pub fn offering(&self) -> &Engine {
    &self.offering
  }

  fn keep(&self, next: Settings) -> Result<(), Refused> {
    let plainly = |e: String| (e, String::new());
    next.write(&self.file).map_err(plainly)?;
    *lock(&self.settings) = next;
    self.apply().map_err(plainly)
  }

  fn apply(&self) -> Result<(), String> {
    let settings = self.settings();
    self.sharing.apply(settings.sharing())?;
    self.offering.apply(settings.offering())?;
    self.using.apply(settings.using())
  }

  pub fn stop(&self) {
    self.sharing.stop();
    self.offering.stop();
    self.using.stop();
  }

  /// Keeps the address the server gave a service, or the port a connection
  /// was opened at, so that it is the same one tomorrow.
  fn learned(&self, learned: Learned) {
    let _alone = lock(&self.changing);
    let mut next = self.settings();
    let news = match &learned {
      Learned::Address { service, hostname } => {
        let found = next.services.iter_mut().find(|s| s.id == *service);
        found.is_some_and(|s| {
          let news = fill(&mut s.hostname, hostname);
          s.assigned |= news;
          news
        })
      }
      Learned::Port { tunnel, port } => {
        let found = next.connections.iter_mut().find(|c| c.tunnel == *tunnel);
        found.is_some_and(|c| fill(&mut c.port, port))
      }
    };
    if news {
      let _ = self.keep(next);
    }
  }

  /// Sees which of the things that are shared have nothing behind them, and
  /// says whether that is different from the last time.
  fn look(&self) -> bool {
    // Not in the middle of a change, whose settings these are about to be.
    let Ok(_alone) = self.changing.try_lock() else {
      return false;
    };
    let settings = self.settings();
    let wants_a_look =
      settings.services.iter().any(|s| s.on) || settings.offers.iter().any(|o| o.on);
    if !wants_a_look {
      return !std::mem::take(&mut *lock(&self.asleep)).is_empty();
    }
    // A folder that is gone, or back again, is another configuration.
    let _ = self.sharing.apply(settings.sharing());
    let now = asleep(&settings, &Listening::now());
    let mut asleep = lock(&self.asleep);
    let news = *asleep != now;
    *asleep = now;
    news
  }

  pub fn view(&self) -> View {
    let settings = self.settings();
    let asleep = lock(&self.asleep).clone();
    let (sharing, offering, using) = (
      self.sharing.board(),
      self.offering.board(),
      self.using.board(),
    );
    let services = settings.services.into_iter().map(|service| {
      let status = match service.check() {
        Err((reason, message)) => Some(Status::Problem { reason, message }),
        Ok(()) => sharing.items.get(&service.id).cloned(),
      };
      ServiceView {
        status: status.filter(|_| service.on),
        notice: sharing
          .notices
          .get(&service.id)
          .cloned()
          .filter(|_| service.on),
        asleep: asleep.contains(&service.id),
        service,
      }
    });
    let offers = settings.offers.into_iter().map(|offer| OfferView {
      status: offering.items.get(&offer.id).cloned().filter(|_| offer.on),
      asleep: asleep.contains(&offer.id),
      offer,
    });
    let connections = settings
      .connections
      .into_iter()
      .map(|connection| ConnectionView {
        status: using
          .items
          .get(&connection.tunnel)
          .cloned()
          .filter(|_| connection.on),
        connection,
      });
    View {
      server: settings.server.map(|s| s.url),
      services: services.collect(),
      offers: offers.collect(),
      connections: connections.collect(),
    }
  }

  pub fn server(&self) -> Result<Server, Refused> {
    let server = self.settings().server;
    server.ok_or_else(|| crate::settings::refused("server_missing"))
  }
}

/// Puts `value` where there is none yet, and says whether it did.
fn fill<T: Clone>(place: &mut Option<T>, value: &T) -> bool {
  if place.is_some() {
    return false;
  }
  *place = Some(value.clone());
  true
}

/// The services and offers that are on, on this computer, and not running.
fn asleep(settings: &Settings, listening: &Listening) -> BTreeSet<String> {
  let services = settings.services.iter().filter(|s| s.on);
  let services = services.filter_map(|s| match s.source {
    Source::Port { port } if !listening.tcp(port) => Some(s.id.clone()),
    _ => None,
  });
  let offers = settings.offers.iter().filter(|o| o.on);
  let offers = offers.filter_map(|o| {
    let (host, port) = o.target.rsplit_once(':')?;
    let port = port.parse().ok()?;
    // Somebody else's computer is not looked at.
    let here = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    let awake = match o.protocol {
      Protocol::Tcp => listening.tcp(port),
      Protocol::Udp => listening.udp(port),
      Protocol::Both => listening.udp(port) || listening.tcp(port),
    };
    (here && !awake).then(|| o.id.clone())
  });
  services.chain(offers).collect()
}

/// Everything the first screen shows. The token stays here.
#[derive(Serialize)]
pub struct View {
  server: Option<String>,
  services: Vec<ServiceView>,
  offers: Vec<OfferView>,
  connections: Vec<ConnectionView>,
}

#[derive(Serialize)]
struct ServiceView {
  #[serde(flatten)]
  service: Service,
  /// `None` while it is switched off.
  status: Option<Status>,
  notice: Option<String>,
  /// Whether visitors find nothing behind it.
  asleep: bool,
}

#[derive(Serialize)]
struct OfferView {
  #[serde(flatten)]
  offer: Offer,
  status: Option<Status>,
  asleep: bool,
}

#[derive(Serialize)]
struct ConnectionView {
  #[serde(flatten)]
  connection: Connection,
  status: Option<Status>,
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
