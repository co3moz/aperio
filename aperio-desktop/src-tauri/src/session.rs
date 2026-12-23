//! One server this computer is signed in to, while the app runs: the three
//! clients that carry out what is set up for it, and what is known beyond what
//! they say.

use crate::engine::{Engine, Job, OpenPort, Place};
use crate::ports::Listening;
use crate::settings::{Account, Connection, Offer, Protocol, Public, Refused, Service, Source};
use crate::status::{Learned, Status};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Time before a port the server did not open is asked for again.
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(30);

/// Told after every change of any of the clients, with what the server handed
/// out if it did.
pub type OnChange = Arc<dyn Fn(Option<Learned>) + Send + Sync>;

pub struct Session {
  pub sharing: Engine,
  pub offering: Engine,
  pub using: Engine,
  /// The services and offers whose program is not running.
  asleep: Mutex<BTreeSet<String>>,
  /// What came of asking for a public port, by offer.
  ports: Mutex<BTreeMap<String, Asked>>,
}

#[derive(Clone)]
struct Asked {
  wanted: Public,
  answer: Result<OpenPort, Refused>,
  at: Instant,
}

/// What [`Session::keep_ports`] did, for the settings to keep.
#[derive(Debug, PartialEq)]
pub enum PortNews {
  Opened {
    offer: String,
    port: u16,
  },
  Closed {
    offer: String,
  },
  /// Nothing to keep, and something to show.
  Refused,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Session {
  pub fn new(place: Place, on_change: OnChange) -> Session {
    let engine = |job| {
      let tell = on_change.clone();
      Engine::new(job, place.clone(), Box::new(move |learned| tell(learned)))
    };
    Session {
      sharing: engine(Job::Share),
      offering: engine(Job::Offer),
      using: engine(Job::Use),
      asleep: Mutex::default(),
      ports: Mutex::default(),
    }
  }

  pub fn apply(&self, account: &Account) -> Result<(), String> {
    self.sharing.apply(account.sharing())?;
    self.offering.apply(account.offering())?;
    self.using.apply(account.using())
  }

  /// Whether the clients would start with what `next` has and `before` had
  /// not.
  pub fn check(&self, before: Option<&Account>, next: &Account) -> Result<(), Refused> {
    for (engine, was, is) in [
      (
        &self.sharing,
        before.and_then(Account::sharing),
        next.sharing(),
      ),
      (
        &self.offering,
        before.and_then(Account::offering),
        next.offering(),
      ),
      (&self.using, before.and_then(Account::using), next.using()),
    ] {
      if let Some(plan) = is
        && was.as_ref() != Some(&plan)
      {
        engine.check(&plan)?;
      }
    }
    Ok(())
  }

  pub fn stop(&self) {
    self.sharing.stop();
    self.offering.stop();
    self.using.stop();
  }

  /// Sees which of the things that are shared have nothing behind them, and
  /// says whether that is different from the last time.
  pub fn look(&self, account: &Account) -> bool {
    let shares = account.services.iter().any(|s| s.on) || account.offers.iter().any(|o| o.on);
    if !shares {
      return !std::mem::take(&mut *lock(&self.asleep)).is_empty();
    }
    // A folder that is gone, or back again, is another configuration.
    let _ = self.sharing.apply(account.sharing());
    let now = asleep(account, &Listening::now());
    let mut asleep = lock(&self.asleep);
    let news = *asleep != now;
    *asleep = now;
    news
  }

  /// Opens the public ports that are wanted and closes the ones that are not
  /// any more. It asks the server, which takes as long as that takes.
  pub fn keep_ports(&self, account: &Account) -> Vec<PortNews> {
    let mut news = Vec::new();
    let up = self.offering.board();
    let wanted: BTreeMap<&str, &Public> = account
      .public_offers()
      .map(|(offer, public)| (offer.id.as_str(), public))
      .collect();
    lock(&self.ports).retain(|id, _| wanted.contains_key(id.as_str()));
    for id in &account.open_ports {
      if !wanted.contains_key(id.as_str()) && self.offering.close_port(&account.server, id).is_ok()
      {
        news.push(PortNews::Closed { offer: id.clone() });
      }
    }
    for (id, public) in wanted {
      // The server opens a port only for something that is there.
      if up.items.get(id) != Some(&Status::Up) || !self.is_due(id, public) {
        continue;
      }
      let answer = self.offering.open_port(&account.server, id, public);
      news.push(match &answer {
        Ok(open) => PortNews::Opened {
          offer: id.to_string(),
          port: open.port,
        },
        Err(_) => PortNews::Refused,
      });
      let wanted = Public {
        // The one that was found is written down, and no reason to ask again.
        port: answer.as_ref().map_or(public.port, |open| Some(open.port)),
        ..public.clone()
      };
      let asked = Asked {
        wanted,
        answer,
        at: Instant::now(),
      };
      lock(&self.ports).insert(id.to_string(), asked);
    }
    news
  }

  fn is_due(&self, id: &str, public: &Public) -> bool {
    match lock(&self.ports).get(id) {
      Some(asked) if asked.wanted == *public => {
        asked.answer.is_err() && asked.at.elapsed() >= ASK_AGAIN_AFTER
      }
      _ => true,
    }
  }

  pub fn view(&self, account: Account) -> AccountView {
    let asleep = lock(&self.asleep).clone();
    let ports = lock(&self.ports).clone();
    let (sharing, offering, using) = (
      self.sharing.board(),
      self.offering.board(),
      self.using.board(),
    );
    let services = account.services.into_iter().map(|service| {
      let status = match service.check() {
        Err((reason, message)) => Some(Status::Problem { reason, message }),
        Ok(()) => sharing.items.get(&service.id).cloned(),
      };
      let notice = sharing.notices.get(&service.id).cloned();
      ServiceView {
        status: status.filter(|_| service.on),
        notice: notice.filter(|_| service.on),
        asleep: asleep.contains(&service.id),
        service,
      }
    });
    let offers = account.offers.into_iter().map(|offer| {
      let status = offering.items.get(&offer.id).cloned();
      let port = offer.public.as_ref().map(|_| {
        match ports.get(&offer.id).map(|asked| asked.answer.clone()) {
          None => PortView::Opening,
          Some(Ok(open)) => PortView::Open(open),
          Some(Err((reason, message))) => PortView::Refused { reason, message },
        }
      });
      OfferView {
        status: status.filter(|_| offer.on),
        asleep: asleep.contains(&offer.id),
        port: port.filter(|_| offer.on),
        offer,
      }
    });
    let connections = account.connections.into_iter().map(|connection| {
      let status = using.items.get(&connection.tunnel).cloned();
      ConnectionView {
        status: status.filter(|_| connection.on),
        connection,
      }
    });
    AccountView {
      id: account.id,
      url: account.server.url,
      proxy: account.server.proxy,
      services: services.collect(),
      offers: offers.collect(),
      connections: connections.collect(),
    }
  }
}

/// The services and offers that are on, on this computer, and not running.
fn asleep(account: &Account, listening: &Listening) -> BTreeSet<String> {
  let services = account.services.iter().filter(|s| s.on);
  let services = services.filter_map(|s| match s.source {
    Source::Port { port } if !listening.tcp(port) => Some(s.id.clone()),
    _ => None,
  });
  let offers = account.offers.iter().filter(|o| o.on);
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

/// Everything the page shows of a server. The token stays here.
#[derive(Serialize)]
pub struct AccountView {
  id: String,
  url: String,
  proxy: Option<String>,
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
  /// The public port, for one that is to have it.
  port: Option<PortView>,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum PortView {
  Opening,
  Open(OpenPort),
  Refused { reason: String, message: String },
}

#[derive(Serialize)]
struct ConnectionView {
  #[serde(flatten)]
  connection: Connection,
  status: Option<Status>,
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
