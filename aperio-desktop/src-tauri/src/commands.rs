//! What the page may ask for.

use crate::app::{App, View};
use crate::settings::import::{self, Imported};
use crate::settings::plan::to_yaml;
use crate::settings::{Connection, Offer, Refused, Server, Service, Settings, refused, server_url};
use crate::{TrayMenu, ports};
use serde::Serialize;
use serde_json::{Map, Value};
use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;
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

#[tauri::command]
pub fn view(app: State<'_, App>) -> View {
  app.view()
}

/// Signs in to a server, once it has said that it takes the token.
#[tauri::command(async)]
pub fn connect(app: State<'_, App>, url: String, token: String) -> Answer<()> {
  let server = Server {
    url: server_url(&url)?,
    token: token.trim().to_string(),
  };
  if server.token.is_empty() {
    return Err(refused("token_missing").into());
  }
  app.sharing.try_server(&server)?;
  app.change(|s| {
    s.server = Some(server);
    Ok(())
  })?;
  Ok(())
}

/// Forgets the server and its token. Everything else stays, switched off.
#[tauri::command(async)]
pub fn disconnect(app: State<'_, App>) -> Answer<()> {
  app.change(|s| {
    s.server = None;
    s.switch_everything_off();
    Ok(())
  })?;
  Ok(())
}

/// The release of the server, which this app has to be of the same line as.
#[tauri::command(async)]
pub fn server_release(app: State<'_, App>) -> Option<String> {
  app.sharing.server_release(&app.server().ok()?)
}

#[tauri::command(async)]
pub fn save_service(app: State<'_, App>, service: Service) -> Answer<String> {
  // One that is off is in no configuration yet, and is asked about all the
  // same: better now than on the day it is switched on.
  let mut alone = Settings {
    server: app.settings().server,
    ..Settings::default()
  };
  alone.save_service(Service {
    on: true,
    ..service.clone()
  })?;
  app.check(&app.sharing, alone.sharing())?;
  Ok(app.change(|s| s.save_service(service))?)
}

#[tauri::command(async)]
pub fn save_offer(app: State<'_, App>, offer: Offer) -> Answer<String> {
  Ok(app.change(|s| s.save_offer(offer))?)
}

#[tauri::command(async)]
pub fn save_connection(app: State<'_, App>, connection: Connection) -> Answer<()> {
  Ok(app.change(|s| s.save_connection(connection))?)
}

#[tauri::command(async)]
pub fn remove_service(app: State<'_, App>, id: String) -> Answer<()> {
  app.change(|s| {
    s.services.retain(|s| s.id != id);
    Ok(())
  })?;
  Ok(())
}

#[tauri::command(async)]
pub fn remove_offer(app: State<'_, App>, id: String) -> Answer<()> {
  app.change(|s| {
    s.offers.retain(|o| o.id != id);
    Ok(())
  })?;
  Ok(())
}

#[tauri::command(async)]
pub fn remove_connection(app: State<'_, App>, tunnel: String) -> Answer<()> {
  app.change(|s| {
    s.connections.retain(|c| c.tunnel != tunnel);
    Ok(())
  })?;
  Ok(())
}

#[tauri::command(async)]
pub fn switch_service(app: State<'_, App>, id: String, on: bool) -> Answer<()> {
  app.change(|s| {
    if let Some(service) = s.services.iter_mut().find(|s| s.id == id) {
      if on {
        service.check()?;
      }
      service.on = on;
    }
    Ok(())
  })?;
  Ok(())
}

#[tauri::command(async)]
pub fn switch_offer(app: State<'_, App>, id: String, on: bool) -> Answer<()> {
  app.change(|s| {
    if let Some(offer) = s.offers.iter_mut().find(|o| o.id == id) {
      offer.on = on;
    }
    Ok(())
  })?;
  Ok(())
}

#[tauri::command(async)]
pub fn switch_connection(app: State<'_, App>, tunnel: String, on: bool) -> Answer<()> {
  app.change(|s| {
    if let Some(connection) = s.connections.iter_mut().find(|c| c.tunnel == tunnel) {
      connection.on = on;
    }
    Ok(())
  })?;
  Ok(())
}

/// What other computers share on this server.
#[tauri::command(async)]
pub fn shared_by_others(app: State<'_, App>) -> Answer<Value> {
  Ok(app.using.shared_by_others(&app.server()?)?)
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

/// What an import did.
#[derive(Serialize)]
pub struct Import {
  /// How many things were added.
  added: usize,
  /// The keys that were not taken: some have no place here, and some are here
  /// already.
  left_out: Vec<String>,
}

/// Asks for a configuration and adds what is in it, switched off. `None` when
/// the window for it was closed without a choice.
#[tauri::command(async)]
pub fn pick_import(handle: AppHandle, app: State<'_, App>) -> Answer<Option<Import>> {
  let picked = handle
    .dialog()
    .file()
    .add_filter("aperio.yaml", &["yaml", "yml"])
    .blocking_pick_file();
  let Some(path) = picked.and_then(|p| p.into_path().ok()) else {
    return Ok(None);
  };
  let unusable = |e: String| (String::from("file_unusable"), e);
  let text = std::fs::read_to_string(&path).map_err(|e| unusable(e.to_string()))?;
  let dir = path.parent().unwrap_or(&path);
  let imported = import::read(&text, dir).map_err(unusable)?;
  Ok(Some(take(&app, imported)?))
}

fn take(app: &App, mut imported: Imported) -> Result<Import, Refused> {
  let mut left_out = std::mem::take(&mut imported.left_out);
  // Tried as if it were all on, since none of it will be.
  let mut alone = Settings {
    server: app.settings().server,
    services: imported.services.clone(),
    offers: imported.offers.clone(),
    connections: imported.connections.clone(),
  };
  alone.services.iter_mut().for_each(|s| s.on = true);
  alone.offers.iter_mut().for_each(|o| o.on = true);
  alone.connections.iter_mut().for_each(|c| c.on = true);
  for service in &alone.services {
    service
      .check()
      .map_err(|(reason, _)| (reason, format!("services.{}", service.id)))?;
  }
  app.check(&app.sharing, alone.sharing())?;
  app.check(app.offering(), alone.offering())?;
  app.check(&app.using, alone.using())?;

  let found = imported.services.len() + imported.offers.len() + imported.connections.len();
  let here = app.change(|s| Ok(s.add(imported)))?;
  let added = found - here.len();
  left_out.extend(here);
  Ok(Import { added, left_out })
}

/// The settings of a service as somebody would write them.
#[tauri::command]
pub fn settings_to_yaml(settings: Map<String, Value>) -> Answer<String> {
  match settings.is_empty() {
    true => Ok(String::new()),
    false => Ok(to_yaml(&Value::Object(settings))?),
  }
}

#[tauri::command]
pub fn settings_from_yaml(text: String) -> Answer<Value> {
  let unusable = |e: String| (String::from("settings_unusable"), e);
  let doc = aperio_config::layers::parse_document(&text).map_err(unusable)?;
  Ok(serde_json::to_value(doc).map_err(|e| unusable(e.to_string()))?)
}

/// Opens a service's address in the browser. By the service rather than by a
/// URL, so the page cannot ask for anything else to be opened.
#[tauri::command]
pub fn open_service(handle: AppHandle, app: State<'_, App>, id: String) -> Answer<()> {
  let settings = app.settings();
  let secure = settings
    .server
    .is_none_or(|s| s.url.starts_with("https://"));
  let scheme = if secure { "https" } else { "http" };
  let service = settings.services.into_iter().find(|s| s.id == id);
  if let Some(hostname) = service.and_then(|s| s.hostname) {
    let first = hostname.split(", ").next().unwrap_or_default();
    open(&handle, &format!("{scheme}://{first}"))?;
  }
  Ok(())
}

/// Downloads another release of this app with the browser. By its version, for
/// the same reason.
#[tauri::command]
pub fn open_download(handle: AppHandle, version: String) -> Answer<()> {
  let version = aperio_config::pairing::Version::parse(&version)?;
  let file = if cfg!(windows) {
    format!("Aperio_{version}_x64-setup.exe")
  } else {
    // What there is for a Mac is for the person to see.
    return open(
      &handle,
      &format!("https://github.com/co3moz/aperio/releases/tag/v{version}"),
    );
  };
  open(
    &handle,
    &format!("https://github.com/co3moz/aperio/releases/download/v{version}/{file}"),
  )
}

fn open(handle: &AppHandle, url: &str) -> Answer<()> {
  let opened = handle.opener().open_url(url, None::<&str>);
  Ok(opened.map_err(|e| e.to_string())?)
}

#[tauri::command(async)]
pub fn log(app: State<'_, App>) -> String {
  app.log.tail(400)
}

/// Shows the log's file in its folder, to be attached to a message.
#[tauri::command]
pub fn show_log(handle: AppHandle, app: State<'_, App>) -> Answer<()> {
  let shown = handle.opener().reveal_item_in_dir(app.log.path());
  Ok(shown.map_err(|e| e.to_string())?)
}

#[derive(Serialize)]
pub struct About {
  version: &'static str,
  /// Whether it starts with the computer.
  autostart: bool,
}

#[tauri::command]
pub fn about(handle: AppHandle) -> About {
  About {
    version: env!("CARGO_PKG_VERSION"),
    autostart: handle.autolaunch().is_enabled().unwrap_or(false),
  }
}

#[tauri::command]
pub fn set_autostart(handle: AppHandle, on: bool) -> Answer<()> {
  let start = handle.autolaunch();
  let set = if on { start.enable() } else { start.disable() };
  Ok(set.map_err(|e| e.to_string())?)
}

/// The window knows the language; the icon beside the clock is told.
#[tauri::command]
pub fn name_tray(menu: State<'_, TrayMenu>, open: String, quit: String) {
  let _ = menu.open.set_text(open);
  let _ = menu.quit.set_text(quit);
}
