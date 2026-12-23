//! The Aperio desktop app: a window for people who do not use a terminal.
//!
//! It keeps what was set up ([`settings`]), runs `aperio-client` with it
//! ([`engine`]) and shows how that goes ([`status`]). The window itself is the
//! web page in `../src`, and what it can ask for are the commands below.

mod engine;
mod ports;
mod settings;
mod status;

use engine::{Engine, bundled_client};
use serde::Serialize;
use settings::{Server, Service, Settings, server_url};
use status::{Learned, Status};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent, Wry};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

/// The window's name for the message that something changed.
const CHANGED: &str = "changed";

struct App {
  file: PathBuf,
  settings: Mutex<Settings>,
  engine: Engine,
}

impl App {
  fn settings(&self) -> MutexGuard<'_, Settings> {
    self.settings.lock().unwrap_or_else(|e| e.into_inner())
  }

  /// Makes a change, keeps it and puts it in force. A change that cannot be
  /// kept is not made.
  fn change<T>(&self, make: impl FnOnce(&mut Settings) -> Result<T, String>) -> Result<T, String> {
    let (made, now) = {
      let mut settings = self.settings();
      let mut next = settings.clone();
      let made = make(&mut next)?;
      next.write(&self.file)?;
      *settings = next.clone();
      (made, next)
    };
    self.engine.apply(&now)?;
    Ok(made)
  }

  /// Keeps the address the server gave a service, so that it is the same one
  /// tomorrow: the server gives another at every connection.
  fn learned(&self, learned: Learned) {
    let Learned::Address { service, hostname } = learned;
    let wants_one = |s: &Service| s.id == service && s.hostname.is_none();
    if !self.settings().services.iter().any(wants_one) {
      return;
    }
    let _ = self.change(|settings| {
      if let Some(s) = settings.services.iter_mut().find(|s| wants_one(s)) {
        s.hostname = Some(hostname);
      }
      Ok(())
    });
  }

  fn view(&self) -> View {
    let settings = self.settings();
    let board = self.engine.board();
    View {
      server: settings.server.as_ref().map(|s| s.url.clone()),
      services: settings
        .services
        .iter()
        .map(|s| ServiceView {
          status: board.services.get(&s.id).cloned().filter(|_| s.on),
          notice: board.notices.get(&s.id).cloned().filter(|_| s.on),
          service: s.clone(),
        })
        .collect(),
    }
  }
}

/// Everything the window shows. The token stays here.
#[derive(Serialize)]
struct View {
  server: Option<String>,
  services: Vec<ServiceView>,
}

#[derive(Serialize)]
struct ServiceView {
  #[serde(flatten)]
  service: Service,
  /// `None` while it is switched off.
  status: Option<Status>,
  notice: Option<String>,
}

/// Why something was not done: a word the window has a sentence for, or a
/// sentence of its own.
#[derive(Serialize)]
struct Refusal {
  reason: String,
  message: String,
}

impl From<String> for Refusal {
  fn from(reason: String) -> Self {
    Refusal {
      reason,
      message: String::new(),
    }
  }
}

#[tauri::command]
fn view(app: State<'_, App>) -> View {
  app.view()
}

/// Signs in to a server, once it has said that it takes the token.
#[tauri::command(async)]
fn connect(app: State<'_, App>, url: String, token: String) -> Result<(), Refusal> {
  let server = Server {
    url: server_url(&url)?,
    token: token.trim().to_string(),
  };
  if server.token.is_empty() {
    return Err("token_missing".to_string().into());
  }
  app
    .engine
    .try_server(&server)
    .map_err(|(reason, message)| Refusal { reason, message })?;
  app.change(|s| {
    s.server = Some(server);
    Ok(())
  })?;
  Ok(())
}

/// Forgets the server and its token. The services stay, switched off.
#[tauri::command(async)]
fn disconnect(app: State<'_, App>) -> Result<(), Refusal> {
  app.change(|s| {
    s.server = None;
    for service in &mut s.services {
      service.on = false;
    }
    Ok(())
  })?;
  Ok(())
}

#[tauri::command(async)]
fn save_service(app: State<'_, App>, service: Service) -> Result<String, Refusal> {
  Ok(app.change(|s| s.save(service))?)
}

#[tauri::command(async)]
fn remove_service(app: State<'_, App>, id: String) -> Result<(), Refusal> {
  app.change(|s| {
    s.services.retain(|s| s.id != id);
    Ok(())
  })?;
  Ok(())
}

#[tauri::command(async)]
fn switch_service(app: State<'_, App>, id: String, on: bool) -> Result<(), Refusal> {
  app.change(|s| {
    if let Some(service) = s.services.iter_mut().find(|s| s.id == id) {
      service.on = on;
    }
    Ok(())
  })?;
  Ok(())
}

#[tauri::command(async)]
fn local_programs() -> Vec<ports::LocalProgram> {
  ports::local_programs()
}

#[tauri::command(async)]
fn pick_folder(handle: AppHandle) -> Option<String> {
  let picked = handle.dialog().file().blocking_pick_folder()?;
  Some(picked.into_path().ok()?.to_string_lossy().into_owned())
}

/// Opens a service's address in the browser. By the service rather than by a
/// URL, so the page cannot ask for anything else to be opened.
#[tauri::command]
fn open_service(handle: AppHandle, app: State<'_, App>, id: String) -> Result<(), Refusal> {
  let url = {
    let settings = app.settings();
    let secure = settings
      .server
      .as_ref()
      .is_none_or(|s| s.url.starts_with("https://"));
    settings
      .services
      .iter()
      .find(|s| s.id == id)
      .and_then(|s| s.hostname.as_ref())
      .map(|h| format!("{}://{h}", if secure { "https" } else { "http" }))
  };
  if let Some(url) = url {
    handle
      .opener()
      .open_url(url, None::<&str>)
      .map_err(|e| e.to_string())?;
  }
  Ok(())
}

struct TrayMenu {
  open: MenuItem<Wry>,
  quit: MenuItem<Wry>,
}

/// The window knows the language; the icon beside the clock is told.
#[tauri::command]
fn name_tray(menu: State<'_, TrayMenu>, open: String, quit: String) {
  let _ = menu.open.set_text(open);
  let _ = menu.quit.set_text(quit);
}

fn show_window(handle: &AppHandle) {
  if let Some(window) = handle.get_webview_window("main") {
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
  }
}

fn build_tray(handle: &AppHandle) -> tauri::Result<()> {
  let open = MenuItem::with_id(handle, "open", "Open Aperio", true, None::<&str>)?;
  let quit = MenuItem::with_id(handle, "quit", "Quit", true, None::<&str>)?;
  let menu = Menu::with_items(handle, &[&open, &quit])?;
  handle.manage(TrayMenu { open, quit });
  let mut tray = TrayIconBuilder::with_id("aperio")
    .tooltip("Aperio")
    .menu(&menu)
    .show_menu_on_left_click(false)
    .on_menu_event(|handle, event| match event.id.as_ref() {
      "open" => show_window(handle),
      "quit" => handle.exit(0),
      _ => {}
    })
    .on_tray_icon_event(|tray, event| {
      if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
      } = event
      {
        show_window(tray.app_handle());
      }
    });
  if let Some(icon) = handle.default_window_icon() {
    tray = tray.icon(icon.clone());
  }
  tray.build(handle)?;
  Ok(())
}

/// `~/.aperio/desktop`, beside what the command line keeps in `~/.aperio`.
/// `APERIO_DESKTOP_DIR` names another one, for running a second copy apart
/// from the first.
fn data_dir(handle: &AppHandle) -> tauri::Result<PathBuf> {
  match std::env::var_os("APERIO_DESKTOP_DIR") {
    Some(dir) => Ok(dir.into()),
    None => Ok(handle.path().home_dir()?.join(".aperio").join("desktop")),
  }
}

fn set_up(handle: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
  let dir = data_dir(handle)?;
  let file = dir.join("settings.json");
  let settings = Settings::read(&file);
  let notify = handle.clone();
  let engine = Engine::new(
    bundled_client(&std::env::current_exe()?),
    dir,
    Box::new(move |learned| {
      if let Some(learned) = learned {
        notify.state::<App>().learned(learned);
      }
      let _ = notify.emit(CHANGED, ());
    }),
  );
  handle.manage(App {
    file,
    settings: Mutex::new(settings.clone()),
    engine: engine.clone(),
  });
  build_tray(handle)?;
  // What was on when the app was closed is on again.
  engine.apply(&settings)?;
  Ok(())
}

pub fn run() {
  tauri::Builder::default()
    // First, as its documentation asks: a second double click brings the
    // window that is there to the front.
    .plugin(tauri_plugin_single_instance::init(|handle, _, _| {
      show_window(handle)
    }))
    .plugin(tauri_plugin_dialog::init())
    .plugin(tauri_plugin_opener::init())
    .invoke_handler(tauri::generate_handler![
      view,
      connect,
      disconnect,
      save_service,
      remove_service,
      switch_service,
      local_programs,
      pick_folder,
      open_service,
      name_tray,
    ])
    .setup(|app| set_up(app.handle()))
    // Closing the window is not switching anything off: the icon beside the
    // clock stays, and so does what is shared.
    .on_window_event(|window, event| {
      if let WindowEvent::CloseRequested { api, .. } = event {
        api.prevent_close();
        let _ = window.hide();
      }
    })
    .build(tauri::generate_context!())
    .expect("the window could not be built")
    .run(|handle, event| {
      if let tauri::RunEvent::Exit = event
        && let Some(app) = handle.try_state::<App>()
      {
        app.engine.stop();
      }
    });
}
