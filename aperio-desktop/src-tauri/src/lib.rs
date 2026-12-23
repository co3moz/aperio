//! The Aperio desktop app: a window for people who do not use a terminal.
//!
//! It keeps what was set up ([`settings`]), runs `aperio-client` with it
//! ([`engine`]) and shows how that goes ([`status`]). The window itself is the
//! web page in `../src`, and what it can ask for are the [`commands`].

mod app;
mod commands;
mod engine;
mod log;
mod ports;
mod settings;
mod status;

use app::App;
use std::path::PathBuf;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WindowEvent, Wry};
use tauri_plugin_autostart::MacosLauncher;

/// Given to a start that nobody asked for: the computer's own. The window
/// stays closed then, and the icon beside the clock says that it runs.
const HIDDEN: &str = "--hidden";

struct TrayMenu {
  open: MenuItem<Wry>,
  quit: MenuItem<Wry>,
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
  build_tray(handle)?;
  App::start(handle, data_dir(handle)?)?;
  if !std::env::args().any(|a| a == HIDDEN) {
    show_window(handle);
  }
  Ok(())
}

pub fn run() {
  tauri::Builder::default()
    // First, as its documentation asks: a second double click brings the
    // window that is there to the front.
    .plugin(tauri_plugin_single_instance::init(|handle, _, _| {
      show_window(handle)
    }))
    .plugin(tauri_plugin_autostart::init(
      MacosLauncher::LaunchAgent,
      Some(vec![HIDDEN]),
    ))
    .plugin(tauri_plugin_dialog::init())
    .plugin(tauri_plugin_opener::init())
    .invoke_handler(tauri::generate_handler![
      commands::view,
      commands::connect,
      commands::disconnect,
      commands::server_release,
      commands::save_service,
      commands::remove_service,
      commands::switch_service,
      commands::save_offer,
      commands::remove_offer,
      commands::switch_offer,
      commands::shared_by_others,
      commands::save_connection,
      commands::remove_connection,
      commands::switch_connection,
      commands::local_programs,
      commands::local_servers,
      commands::pick_folder,
      commands::pick_import,
      commands::settings_to_yaml,
      commands::settings_from_yaml,
      commands::open_service,
      commands::open_download,
      commands::log,
      commands::show_log,
      commands::about,
      commands::set_autostart,
      commands::name_tray,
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
        app.stop();
      }
    });
}
