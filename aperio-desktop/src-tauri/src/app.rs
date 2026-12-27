//! What is set up, for every server, and what carries it out.

use crate::engine::Place;
use crate::log::Log;
use crate::session::{AccountView, PortNews, Session};
use crate::settings::{Account, Refused, Server, Settings, refused};
use crate::status::Learned;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

/// The window's name for the message that something changed.
const CHANGED: &str = "changed";

/// Time between two looks at whether what is shared is there, and whether the
/// ports that should be open are.
const LOOK_EVERY: Duration = Duration::from_secs(4);

pub struct App {
  handle: AppHandle,
  dir: PathBuf,
  /// This program, which is the client too.
  program: PathBuf,
  settings: Mutex<Settings>,
  /// Held over a whole change, which asks the client and takes a moment. The
  /// settings can be read all the while.
  changing: Mutex<()>,
  sessions: Mutex<BTreeMap<String, Arc<Session>>>,
  pub log: Log,
  /// What a link asks to sign in to, until the person has answered.
  pub link: Mutex<Option<Result<Server, Refused>>>,
  /// The file that was chosen to be taken over.
  pub picked: Mutex<Option<PathBuf>>,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl App {
  /// Reads what was set up in `dir` and puts it in force: what was on when
  /// the app was closed is on again.
  pub fn start(handle: &AppHandle, dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let log = Log::new(dir.join("log.txt"));
    log.app_said(&format!("started, version {}", env!("CARGO_PKG_VERSION")));
    handle.manage(App {
      handle: handle.clone(),
      settings: Mutex::new(Settings::read(&dir.join("settings.json"))),
      program: std::env::current_exe()?,
      dir,
      changing: Mutex::default(),
      sessions: Mutex::default(),
      log,
      link: Mutex::default(),
      picked: Mutex::default(),
    });
    // Beside the window rather than before it: security software may hold a
    // new program for a while, and that is what this starts.
    let starting = handle.clone();
    std::thread::spawn(move || {
      let app = starting.state::<App>();
      app.apply();
      app.changed();
      loop {
        if app.look() {
          app.changed();
        }
        std::thread::sleep(LOOK_EVERY);
      }
    });
    // Apart from the looking, for asking a server that does not answer takes
    // its time.
    let asking = handle.clone();
    std::thread::spawn(move || {
      loop {
        std::thread::sleep(LOOK_EVERY);
        asking.state::<App>().keep_ports();
      }
    });
    Ok(())
  }

  pub fn settings(&self) -> Settings {
    lock(&self.settings).clone()
  }

  fn changed(&self) {
    let _ = self.handle.emit(CHANGED, ());
  }

  /// What runs for an account, made when there is nothing yet.
  pub fn session(&self, account: &Account) -> Arc<Session> {
    let mut sessions = lock(&self.sessions);
    let known = sessions.get(&account.id).cloned();
    known.unwrap_or_else(|| {
      let url = &account.server.url;
      let place = Place {
        program: self.program.clone(),
        dir: self.dir.join("servers").join(&account.id),
        home: self.dir.join("client"),
        log: self.log.clone(),
        name: url
          .split_once("://")
          .map_or(url.as_str(), |(_, h)| h)
          .into(),
      };
      let (handle, id) = (self.handle.clone(), account.id.clone());
      let session = Arc::new(Session::new(
        place,
        Arc::new(move |learned| {
          let app = handle.state::<App>();
          if let Some(learned) = learned {
            app.learned(&id, learned);
          }
          app.changed();
        }),
      ));
      sessions.insert(account.id.clone(), session.clone());
      session
    })
  }

  /// The account of that id and what runs for it.
  pub fn account(&self, id: &str) -> Result<(Account, Arc<Session>), Refused> {
    let settings = self.settings();
    let account = settings.account(id).cloned();
    let account = account.ok_or_else(|| refused("server_missing"))?;
    let session = self.session(&account);
    Ok((account, session))
  }

  /// Makes a change to an account, keeps it and puts it in force. A change
  /// the client would not start with is not made.
  pub fn change<T>(
    &self,
    id: &str,
    make: impl FnOnce(&mut Account) -> Result<T, Refused>,
  ) -> Result<T, Refused> {
    let _alone = lock(&self.changing);
    let mut next = self.settings();
    let account = next.account_mut(id)?;
    let before = account.clone();
    let made = make(account)?;
    let account = account.clone();
    self.session(&account).check(Some(&before), &account)?;
    self.keep(next)?;
    Ok(made)
  }

  /// Signs in to a server, once it has said that it takes the token. Returns
  /// the account's id.
  pub fn sign_in(&self, server: Server) -> Result<String, Refused> {
    let _alone = lock(&self.changing);
    let mut next = self.settings();
    let id = next.sign_in(server);
    let account = next.account_mut(&id)?.clone();
    let session = self.session(&account);
    if let Err(why) = session.sharing.try_server(&account.server) {
      if self.settings().account(&id).is_none() {
        lock(&self.sessions).remove(&id);
      }
      return Err(why);
    }
    self.keep(next)?;
    Ok(id)
  }

  /// Leaves a server, with everything that goes over it.
  pub fn leave(&self, id: &str) -> Result<(), Refused> {
    let _alone = lock(&self.changing);
    let mut next = self.settings();
    let (account, session) = self.account(id)?;
    next.accounts.retain(|a| a.id != id);
    self.keep(next)?;
    lock(&self.sessions).remove(id);
    // The token is about to be forgotten, so there is no later for these.
    for offer in &account.open_ports {
      let _ = session.offering.close_port(&account.server, offer);
    }
    session.stop();
    let _ = std::fs::remove_dir_all(self.dir.join("servers").join(id));
    self.changed();
    Ok(())
  }

  /// Changes something that concerns no client.
  pub fn prefer(&self, make: impl FnOnce(&mut Settings)) -> Result<(), Refused> {
    let _alone = lock(&self.changing);
    let mut next = self.settings();
    make(&mut next);
    self.keep(next)
  }

  fn keep(&self, next: Settings) -> Result<(), Refused> {
    next
      .write(&self.dir.join("settings.json"))
      .map_err(|e| (e, String::new()))?;
    *lock(&self.settings) = next;
    self.apply();
    Ok(())
  }

  fn apply(&self) {
    for account in &self.settings().accounts {
      if let Err(why) = self.session(account).apply(account) {
        self.log.app_said(&why);
      }
    }
  }

  pub fn stop(&self) {
    let sessions = lock(&self.sessions).clone();
    // At once: each of them may take its time.
    std::thread::scope(|scope| {
      for session in sessions.values() {
        scope.spawn(|| session.stop());
      }
    });
  }

  /// Keeps the address the server gave a service, or the port a connection
  /// was opened at, so that it is the same one tomorrow.
  fn learned(&self, id: &str, learned: Learned) {
    let _alone = lock(&self.changing);
    let mut next = self.settings();
    let Ok(account) = next.account_mut(id) else {
      return;
    };
    let news = match &learned {
      Learned::Address { service, hostname } => {
        let found = account.services.iter_mut().find(|s| s.id == *service);
        found.is_some_and(|s| {
          let news = fill(&mut s.hostname, hostname);
          s.assigned |= news;
          news
        })
      }
      Learned::Port { tunnel, port } => {
        let found = account.connections.iter_mut().find(|c| c.tunnel == *tunnel);
        found.is_some_and(|c| fill(&mut c.port, port))
      }
    };
    if news {
      let _ = self.keep(next);
    }
  }

  fn look(&self) -> bool {
    // Not in the middle of a change, whose settings these are about to be.
    let Ok(_alone) = self.changing.try_lock() else {
      return false;
    };
    let settings = self.settings();
    let news = settings
      .accounts
      .iter()
      .filter(|a| self.session(a).look(a))
      .count();
    news > 0
  }

  fn keep_ports(&self) {
    for account in self.settings().accounts {
      let news = self.session(&account).keep_ports(&account);
      if news.is_empty() {
        continue;
      }
      let _alone = lock(&self.changing);
      let mut next = self.settings();
      if let Ok(kept) = next.account_mut(&account.id) {
        news.iter().for_each(|news| keep_port(kept, news));
        let _ = self.keep(next);
      }
      drop(_alone);
      self.changed();
    }
  }

  pub fn view(&self) -> View {
    let settings = self.settings();
    let accounts = settings.accounts.into_iter();
    View {
      accounts: accounts
        .map(|account| self.session(&account).view(account))
        .collect(),
      notifications: settings.notifications,
      language: settings.language,
    }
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

fn keep_port(account: &mut Account, news: &PortNews) {
  match news {
    PortNews::Opened { offer, port } => {
      if !account.open_ports.contains(offer) {
        account.open_ports.push(offer.clone());
      }
      let found = account.offers.iter_mut().find(|o| o.id == *offer);
      if let Some(public) = found.and_then(|o| o.public.as_mut()) {
        fill(&mut public.port, port);
      }
    }
    PortNews::Closed { offer } => account.open_ports.retain(|o| o != offer),
    PortNews::Refused => {}
  }
}

/// Everything the page shows.
#[derive(Serialize)]
pub struct View {
  accounts: Vec<AccountView>,
  notifications: bool,
  language: Option<String>,
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
