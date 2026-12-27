//! What the page may ask for.
//!
//! All of it is answered beside the window's own thread. A command that reads
//! a file or waits for a lock there would keep the window from being drawn for
//! as long as it takes.

use crate::app::{App, View, lock};
use crate::settings::import::{self, Imported};
use crate::settings::plan::to_yaml;
use crate::settings::{Account, Connection, Offer, Refused, Server, Service, refused, server_url};
use crate::{TrayMenu, ports, store};
use serde::Serialize;
use serde_json::{Map, Value};
use std::time::Duration;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

/// How a refusal reaches the page.
#[derive(Serialize)]
pub struct Refusal {
  reason: String,
  message: String,
}

impl From<Refused> for Refusal {
  fn from((reason, message): Refused) -> Self {
    Refusal { reason, message }
  }
}

impl From<String> for Refusal {
  fn from(reason: String) -> Self {
    (reason, String::new()).into()
  }
}

type Answer<T> = Result<T, Refusal>;

#[tauri::command(async)]
pub fn view(app: State<'_, App>) -> View {
  app.view()
}

/// Signs in to a server, once it has said that it takes the token. One that is
/// known gets the new token. Returns the account's id.
#[tauri::command(async)]
pub fn connect(
  app: State<'_, App>,
  url: String,
  token: String,
  proxy: Option<String>,
) -> Answer<String> {
  let url = server_url(&url)?;
  let proxy = proxy.map(|p| p.trim().to_string());
  let mut server = Server {
    token: token.trim().to_string(),
    proxy: proxy.filter(|p| !p.is_empty()),
    url,
  };
  if server.token.is_empty() {
    // Something else about a server is changed without typing its token.
    let settings = app.settings();
    let known = settings
      .accounts
      .iter()
      .find(|a| a.server.url == server.url);
    let known = known.ok_or_else(|| refused("token_missing"))?;
    server.token = known.server.token.clone();
  }
  Ok(app.sign_in(server)?)
}

/// Leaves a server: its token and everything set up for it are forgotten.
#[tauri::command(async)]
pub fn leave(app: State<'_, App>, account: String) -> Answer<()> {
  Ok(app.leave(&account)?)
}

/// What a link of the dashboard asks for.
#[derive(Serialize)]
pub struct Link {
  url: String,
  /// Whether this computer is signed in there already.
  known: bool,
}

/// The link that waits for an answer, if one does.
#[tauri::command(async)]
pub fn link(app: State<'_, App>) -> Answer<Option<Link>> {
  let mut link = lock(&app.link);
  match link.as_ref() {
    None => Ok(None),
    Some(Ok(server)) => {
      let accounts = app.settings().accounts;
      Ok(Some(Link {
        known: accounts.iter().any(|a| a.server.url == server.url),
        url: server.url.clone(),
      }))
    }
    // Said once.
    Some(Err(_)) => match link.take() {
      Some(Err(why)) => Err(why.into()),
      _ => Ok(None),
    },
  }
}

/// Answers the link: signs in, or forgets it. Returns the account's id.
#[tauri::command(async)]
pub fn answer_link(app: State<'_, App>, accept: bool) -> Answer<Option<String>> {
  let Some(Ok(mut server)) = lock(&app.link).take() else {
    return Ok(None);
  };
  if !accept {
    return Ok(None);
  }
  // The way to a server that is known is known as well.
  let settings = app.settings();
  let known = settings
    .accounts
    .iter()
    .find(|a| a.server.url == server.url);
  server.proxy = known.and_then(|a| a.server.proxy.clone());
  Ok(Some(app.sign_in(server)?))
}

/// The release of the server, which this app has to be of the same line as.
#[tauri::command(async)]
pub fn server_release(app: State<'_, App>, account: String) -> Option<String> {
  let (account, session) = app.account(&account).ok()?;
  session.sharing.server_release(&account.server)
}

#[tauri::command(async)]
pub fn save_service(app: State<'_, App>, account: String, service: Service) -> Answer<String> {
  // One that is off is in no configuration yet, and is asked about all the
  // same: better now than on the day it is switched on.
  let (known, session) = app.account(&account)?;
  let mut alone = Account::new(known.id, known.server);
  alone.save_service(Service {
    on: true,
    ..service.clone()
  })?;
  session.check(None, &alone)?;
  Ok(app.change(&account, |a| a.save_service(service))?)
}

#[tauri::command(async)]
pub fn save_offer(app: State<'_, App>, account: String, offer: Offer) -> Answer<String> {
  Ok(app.change(&account, |a| a.save_offer(offer))?)
}

#[tauri::command(async)]
pub fn save_connection(app: State<'_, App>, account: String, connection: Connection) -> Answer<()> {
  Ok(app.change(&account, |a| a.save_connection(connection))?)
}

/// What a card is of.
#[derive(serde::Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
  Service,
  Offer,
  Connection,
}

#[tauri::command(async)]
pub fn remove(app: State<'_, App>, account: String, kind: Kind, id: String) -> Answer<()> {
  app.change(&account, |a| {
    match kind {
      Kind::Service => a.services.retain(|s| s.id != id),
      Kind::Offer => a.offers.retain(|o| o.id != id),
      Kind::Connection => a.connections.retain(|c| c.tunnel != id),
    }
    Ok(())
  })?;
  Ok(())
}

#[tauri::command(async)]
pub fn switch(
  app: State<'_, App>,
  account: String,
  kind: Kind,
  id: String,
  on: bool,
) -> Answer<()> {
  app.change(&account, |a| {
    let found = match kind {
      Kind::Service => {
        let found = a.services.iter_mut().find(|s| s.id == id);
        if let Some(service) = &found
          && on
        {
          service.check()?;
        }
        found.map(|s| &mut s.on)
      }
      Kind::Offer => a.offers.iter_mut().find(|o| o.id == id).map(|o| &mut o.on),
      Kind::Connection => {
        let found = a.connections.iter_mut().find(|c| c.tunnel == id);
        found.map(|c| &mut c.on)
      }
    };
    if let Some(is_on) = found {
      *is_on = on;
    }
    Ok(())
  })?;
  Ok(())
}

/// What other computers share on this server.
#[tauri::command(async)]
pub fn shared_by_others(app: State<'_, App>, account: String) -> Answer<Value> {
  let (account, session) = app.account(&account)?;
  Ok(session.using.shared_by_others(&account.server)?)
}

/// The last requests visitors made of what is shared on this server.
#[tauri::command(async)]
pub fn requests(app: State<'_, App>, account: String) -> Answer<Value> {
  let (_, session) = app.account(&account)?;
  Ok(session.sharing.requests())
}

#[tauri::command(async)]
pub fn local_programs() -> Vec<ports::LocalProgram> {
  ports::local_programs()
}

#[tauri::command(async)]
pub fn local_servers() -> Vec<ports::LocalServer> {
  ports::local_servers()
}

#[tauri::command(async)]
pub fn pick_folder(handle: AppHandle) -> Option<String> {
  let picked = handle.dialog().file().blocking_pick_folder()?;
  Some(picked.into_path().ok()?.to_string_lossy().into_owned())
}

/// Asks for a configuration to take over, and says whether one was chosen.
/// Apart from the taking over, so that the page knows when that begins.
#[tauri::command(async)]
pub fn pick_file(handle: AppHandle, app: State<'_, App>) -> bool {
  let picked = handle
    .dialog()
    .file()
    .add_filter("aperio.yaml", &["yaml", "yml"])
    .blocking_pick_file();
  let path = picked.and_then(|p| p.into_path().ok());
  let chosen = path.is_some();
  *lock(&app.picked) = path;
  chosen
}

/// What an import did.
#[derive(Serialize)]
pub struct Import {
  /// How many things were added.
  added: usize,
  /// The keys that were not taken: some have no place here, and some are here
  /// already.
  left_out: Vec<String>,
}

/// Adds what is in the file that was chosen, switched off.
#[tauri::command(async)]
pub fn import_picked(app: State<'_, App>, account: String) -> Answer<Option<Import>> {
  let Some(path) = lock(&app.picked).take() else {
    return Ok(None);
  };
  let unusable = |e: String| (String::from("file_unusable"), e);
  let text = std::fs::read_to_string(&path).map_err(|e| unusable(e.to_string()))?;
  let dir = path.parent().unwrap_or(&path);
  let imported = import::read(&text, dir).map_err(unusable)?;
  Ok(Some(take(&app, &account, imported)?))
}

fn take(app: &App, id: &str, mut imported: Imported) -> Result<Import, Refused> {
  let mut left_out = std::mem::take(&mut imported.left_out);
  // Tried as if it were all on, since none of it will be.
  let (known, session) = app.account(id)?;
  let mut alone = Account {
    services: imported.services.clone(),
    offers: imported.offers.clone(),
    connections: imported.connections.clone(),
    ..Account::new(known.id, known.server)
  };
  alone.services.iter_mut().for_each(|s| s.on = true);
  alone.offers.iter_mut().for_each(|o| o.on = true);
  alone.connections.iter_mut().for_each(|c| c.on = true);
  for service in &alone.services {
    service
      .check()
      .map_err(|(reason, _)| (reason, format!("services.{}", service.id)))?;
  }
  session.check(None, &alone)?;

  let found = imported.services.len() + imported.offers.len() + imported.connections.len();
  let here = app.change(id, |a| Ok(a.add(imported)))?;
  let added = found - here.len();
  left_out.extend(here);
  Ok(Import { added, left_out })
}

/// The settings of a service as somebody would write them.
#[tauri::command(async)]
pub fn settings_to_yaml(settings: Map<String, Value>) -> Answer<String> {
  match settings.is_empty() {
    true => Ok(String::new()),
    false => Ok(to_yaml(&Value::Object(settings))?),
  }
}

#[tauri::command(async)]
pub fn settings_from_yaml(text: String) -> Answer<Value> {
  let unusable = |e: String| (String::from("settings_unusable"), e);
  let doc = aperio_config::layers::parse_document(&text).map_err(unusable)?;
  Ok(serde_json::to_value(doc).map_err(|e| unusable(e.to_string()))?)
}

/// Opens a service's address in the browser. By the service rather than by a
/// URL, so the page cannot ask for anything else to be opened.
#[tauri::command(async)]
pub fn open_service(
  handle: AppHandle,
  app: State<'_, App>,
  account: String,
  id: String,
) -> Answer<()> {
  let (account, _) = app.account(&account)?;
  let secure = account.server.url.starts_with("https://");
  let scheme = if secure { "https" } else { "http" };
  let service = account.services.into_iter().find(|s| s.id == id);
  if let Some(hostname) = service.and_then(|s| s.hostname) {
    let first = hostname.split(", ").next().unwrap_or_default();
    open(&handle, &format!("{scheme}://{first}"))?;
  }
  Ok(())
}

/// Downloads another release of this app with the browser. By its version, for
/// the same reason.
#[tauri::command(async)]
pub fn open_download(handle: AppHandle, version: String) -> Answer<()> {
  let version = aperio_config::pairing::Version::parse(&version)?;
  let releases = "https://github.com/co3moz/aperio/releases";
  let file = match cfg!(windows) {
    true => "x64-setup.exe",
    false => "universal.dmg",
  };
  open(
    &handle,
    &format!("{releases}/download/v{version}/Aperio_{version}_{file}"),
  )
}

fn open(handle: &AppHandle, url: &str) -> Answer<()> {
  let opened = handle.opener().open_url(url, None::<&str>);
  Ok(opened.map_err(|e| e.to_string())?)
}

/// Has the system say something, for somebody who is not looking: with the
/// window in front they read it there. The page knows what to say, in which
/// language.
#[tauri::command(async)]
pub fn notify(handle: AppHandle, app: State<'_, App>, title: String, body: String) {
  let window = handle.get_webview_window("main");
  let looking = window.is_some_and(|w| w.is_focused().unwrap_or(false));
  if app.settings().notifications && !looking {
    let shown = store::notify(&title, &body).unwrap_or_else(|| {
      let notification = handle.notification().builder().title(title).body(body);
      notification.show().map_err(|why| why.to_string())
    });
    if let Err(why) = shown {
      app
        .log
        .app_said(&format!("a notification was not shown: {why}"));
    }
  }
}

/// Answers after that long. The page has a clock too, but one that a window
/// nobody sees has the browser slow down to a look a minute.
#[tauri::command]
pub async fn wait(milliseconds: u64) {
  tokio::time::sleep(Duration::from_millis(milliseconds)).await;
}

#[tauri::command(async)]
pub fn log(app: State<'_, App>) -> String {
  app.log.tail(400)
}

/// Shows the log's file in its folder, to be attached to a message.
#[tauri::command(async)]
pub fn show_log(handle: AppHandle, app: State<'_, App>) -> Answer<()> {
  let shown = handle.opener().reveal_item_in_dir(app.log.path());
  Ok(shown.map_err(|e| e.to_string())?)
}

#[derive(Serialize)]
pub struct About {
  version: &'static str,
  /// Whether it starts with the computer.
  autostart: bool,
  /// Whether the Microsoft Store keeps it up to date.
  from_store: bool,
}

#[tauri::command(async)]
pub fn about(handle: AppHandle) -> About {
  About {
    version: env!("CARGO_PKG_VERSION"),
    autostart: store::autostart()
      .unwrap_or_else(|| handle.autolaunch().is_enabled().unwrap_or(false)),
    from_store: store::is_from_store(),
  }
}

#[tauri::command(async)]
pub fn set_autostart(handle: AppHandle, on: bool) -> Answer<()> {
  if let Some(set) = store::set_autostart(on) {
    return Ok(set?);
  }
  let start = handle.autolaunch();
  let set = if on { start.enable() } else { start.disable() };
  Ok(set.map_err(|e| e.to_string())?)
}

#[tauri::command(async)]
pub fn set_notifications(app: State<'_, App>, on: bool) -> Answer<()> {
  Ok(app.prefer(|settings| settings.notifications = on)?)
}

#[tauri::command(async)]
pub fn set_language(app: State<'_, App>, language: Option<String>) -> Answer<()> {
  Ok(app.prefer(|settings| settings.language = language)?)
}

/// The window knows the language; the icon beside the clock is told.
#[tauri::command(async)]
pub fn name_tray(menu: State<'_, TrayMenu>, open: String, quit: String) {
  let _ = menu.open.set_text(open);
  let _ = menu.quit.set_text(quit);
}
