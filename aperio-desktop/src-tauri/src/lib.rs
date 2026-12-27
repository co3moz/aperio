//! The Aperio desktop app: a window for people who do not use a terminal.
//!
//! It keeps what was set up ([`settings`]), runs the client with it, which is
//! this program too ([`engine`]), once a server ([`session`]) and for every kind of work, and
//! shows how that goes ([`status`]). The window itself is the web page in
//! `../src`, and what it can ask for are the [`commands`].

mod app;
mod commands;
mod engine;
mod link;
mod log;
mod ports;
mod session;
mod settings;
mod status;
mod store;

pub use engine::CLIENT;

use app::App;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::window::Color;
use tauri::{AppHandle, Emitter, Manager, Theme, Webview, WebviewWindow, Window, WindowEvent, Wry};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_deep_link::DeepLinkExt;

/// Given to a start that nobody asked for: the computer's own. The window
/// stays closed then, and the icon beside the clock says that it runs.
const HIDDEN: &str = "--hidden";

/// The window's name for the message that a link waits for an answer.
const LINK: &str = "link";

struct TrayMenu {
  open: MenuItem<Wry>,
  quit: MenuItem<Wry>,
}

/// Whether the page in the window was last told to be drawn.
static DRAWN: AtomicBool = AtomicBool::new(true);

/// Has the page in the window drawn, or not. WebView2 is not told what becomes
/// of the window around it, and goes on drawing one that nobody sees, for every
/// refresh of the screen. The page itself runs on either way: it is what says
/// that something stopped working. On a Mac the system does this by itself.
fn draw(window: &WebviewWindow, on: bool) {
  if !cfg!(windows) || DRAWN.swap(on, Ordering::Relaxed) == on {
    return;
  }
  let page: &Webview = window.as_ref();
  if !on {
    let _ = page.hide();
    return;
  }
  let _ = page.show();
  // A window that comes back from the taskbar is given the keyboard before
  // there is a page to pass it on to.
  if window.is_focused().unwrap_or(false) {
    let _ = page.set_focus();
  }
}

/// What there is to see until the page is drawn for the first time: its own
/// background (`--bg` in `../src/styles.css`), and not the white of a page that
/// has none.
fn paint(window: &WebviewWindow, theme: Theme) {
  let color = match theme {
    Theme::Dark => Color(10, 10, 9, 255),
    _ => Color(249, 251, 248, 255),
  };
  let _ = window.set_background_color(Some(color));
}

fn on_window_event(window: &Window, event: &WindowEvent) {
  let Some(page) = window.get_webview_window(window.label()) else {
    return;
  };
  match event {
    // Closing the window is not switching anything off: the icon beside the
    // clock stays, and so does what is shared.
    WindowEvent::CloseRequested { api, .. } => {
      api.prevent_close();
      let _ = window.hide();
      draw(&page, false);
    }
    // This is also how minimizing it is told, and bringing it back. A hidden
    // window can be given another size too.
    WindowEvent::Resized(_) => {
      let seen = window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false);
      draw(&page, seen);
    }
    WindowEvent::ThemeChanged(theme) => paint(&page, *theme),
    _ => {}
  }
}

fn show_window(handle: &AppHandle) {
  if let Some(window) = handle.get_webview_window("main") {
    // The page first, so that the window does not come up empty.
    draw(&window, true);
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

/// Links of the dashboard, from the browser: the one this was started with, and
/// those that come while it runs. The installer tells the system whose links
/// they are; a build that is run from its folder is given one as its argument.
fn follow_links(handle: &AppHandle) {
  let follow = {
    let handle = handle.clone();
    move |links: Vec<tauri::Url>| {
      let Some(link) = links.first() else { return };
      let app = handle.state::<App>();
      *app::lock(&app.link) = Some(link::sign_in_link(link));
      show_window(&handle);
      let _ = handle.emit(LINK, ());
    }
  };
  if let Ok(Some(links)) = handle.deep_link().get_current() {
    follow(links);
  }
  handle
    .deep_link()
    .on_open_url(move |event| follow(event.urls()));
}

/// The window is as tall as there is something to see, which is more than a
/// small screen has.
fn fit_to_screen(handle: &AppHandle) {
  /// The bar of the system and the title of the window.
  const AROUND: f64 = 90.0;
  let Some(window) = handle.get_webview_window("main") else {
    return;
  };
  let (Ok(Some(screen)), Ok(size)) = (window.current_monitor(), window.inner_size()) else {
    return;
  };
  let scale = screen.scale_factor();
  let room = screen.size().to_logical::<f64>(scale).height - AROUND;
  let size = size.to_logical::<f64>(scale);
  if size.height > room {
    let _ = window.set_size(tauri::LogicalSize::new(size.width, room));
    let _ = window.center();
  }
}

fn set_up(handle: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
  fit_to_screen(handle);
  if let Some(window) = handle.get_webview_window("main") {
    paint(&window, window.theme().unwrap_or(Theme::Light));
  }
  build_tray(handle)?;
  App::start(handle, data_dir(handle)?)?;
  follow_links(handle);
  if !std::env::args().any(|a| a == HIDDEN) && !store::started_with_computer() {
    show_window(handle);
  } else if let Some(window) = handle.get_webview_window("main") {
    draw(&window, false);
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
    .plugin(tauri_plugin_deep_link::init())
    .plugin(tauri_plugin_notification::init())
    .plugin(tauri_plugin_dialog::init())
    .plugin(tauri_plugin_opener::init())
    .invoke_handler(tauri::generate_handler![
      commands::view,
      commands::connect,
      commands::leave,
      commands::link,
      commands::answer_link,
      commands::server_release,
      commands::save_service,
      commands::save_offer,
      commands::save_connection,
      commands::remove,
      commands::switch,
      commands::shared_by_others,
      commands::requests,
      commands::local_programs,
      commands::local_servers,
      commands::pick_folder,
      commands::pick_file,
      commands::import_picked,
      commands::settings_to_yaml,
      commands::settings_from_yaml,
      commands::open_service,
      commands::open_download,
      commands::notify,
      commands::wait,
      commands::log,
      commands::show_log,
      commands::about,
      commands::set_autostart,
      commands::set_notifications,
      commands::set_language,
      commands::name_tray,
    ])
    .setup(|app| set_up(app.handle()))
    .on_window_event(on_window_event)
    .build(tauri::generate_context!())
    .expect("the window could not be built")
    .run(|handle, event| match event {
      tauri::RunEvent::Exit => {
        if let Some(app) = handle.try_state::<App>() {
          app.stop();
        }
      }
      // A click on the icon in the Dock, which on a Mac is how somebody gets
      // back to a window they closed.
      #[cfg(target_os = "macos")]
      tauri::RunEvent::Reopen { .. } => show_window(handle),
      _ => {}
    });
}
