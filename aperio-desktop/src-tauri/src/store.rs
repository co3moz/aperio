//! What is different about the app of the Microsoft Store.
//!
//! There it is a package. Windows keeps a registry of its own for it, so the
//! entry the installed app starts with would be written where nobody reads it,
//! and it knows whose notification one is by the package rather than by a
//! name. The Store brings the next release too, so this app has none to offer.
//!
//! Everything here answers `None`, or does nothing, for any other copy.

/// What the start with the computer is called in the package's manifest.
#[cfg(windows)]
const STARTUP_TASK: &str = "aperio";

#[cfg(windows)]
pub use package::*;

#[cfg(windows)]
mod package {
  use super::STARTUP_TASK;
  use crate::settings::{Refused, refused};
  use std::sync::OnceLock;
  use windows::ApplicationModel::Activation::ActivationKind;
  use windows::ApplicationModel::{AppInstance, Package, StartupTask, StartupTaskState};
  use windows::UI::Notifications::{
    ToastNotification, ToastNotificationManager, ToastTemplateType,
  };
  use windows::core::{HSTRING, Result};

  /// Whether this copy came from the Store.
  pub fn is_from_store() -> bool {
    static FROM_STORE: OnceLock<bool> = OnceLock::new();
    *FROM_STORE.get_or_init(|| {
      // Being in a package is not enough: a program that another package has
      // started, such as a terminal, is taken for a part of that one.
      let folder = Package::Current().and_then(|package| package.InstalledPath());
      match (folder, std::env::current_exe()) {
        (Ok(folder), Ok(own)) => super::is_inside(&own, folder.to_string().as_ref()),
        _ => false,
      }
    })
  }

  /// Whether it was the start of the computer that started this, and nobody
  /// who wants to see a window.
  pub fn started_with_computer() -> bool {
    let kind = || AppInstance::GetActivatedEventArgs()?.Kind();
    is_from_store() && kind().is_ok_and(|kind| kind == ActivationKind::StartupTask)
  }

  fn startup_task() -> Result<StartupTask> {
    StartupTask::GetAsync(&HSTRING::from(STARTUP_TASK))?.join()
  }

  fn is_on(state: StartupTaskState) -> bool {
    state == StartupTaskState::Enabled || state == StartupTaskState::EnabledByPolicy
  }

  /// Whether it starts with the computer.
  pub fn autostart() -> Option<bool> {
    let state = || startup_task()?.State();
    is_from_store().then(|| state().is_ok_and(is_on))
  }

  /// Has it start with the computer or not. Somebody who has switched it off
  /// in Windows' own settings can only switch it on there again.
  pub fn set_autostart(on: bool) -> Option<std::result::Result<(), Refused>> {
    let set = || -> Result<bool> {
      let task = startup_task()?;
      if on {
        return Ok(is_on(task.RequestEnableAsync()?.join()?));
      }
      task.Disable()?;
      Ok(true)
    };
    is_from_store().then(|| match set() {
      Ok(true) => Ok(()),
      Ok(false) => Err(refused("startup_off")),
      Err(why) => Err((why.message(), String::new())),
    })
  }

  /// Has the system say something, as this package.
  pub fn notify(title: &str, body: &str) -> Option<std::result::Result<(), String>> {
    let show = || -> Result<()> {
      let page = ToastNotificationManager::GetTemplateContent(ToastTemplateType::ToastText02)?;
      let lines = page.GetElementsByTagName(&HSTRING::from("text"))?;
      for (at, line) in [title, body].into_iter().enumerate() {
        let text = page.CreateTextNode(&HSTRING::from(line))?;
        lines.Item(at as u32)?.AppendChild(&text)?;
      }
      let toast = ToastNotification::CreateToastNotification(&page)?;
      ToastNotificationManager::CreateToastNotifier()?.Show(&toast)
    };
    is_from_store().then(|| show().map_err(|why| why.to_string()))
  }
}

/// Whether a program is one of a folder's.
#[cfg(windows)]
fn is_inside(program: &std::path::Path, folder: &std::ffi::OsStr) -> bool {
  // As the system compares names, and without the `\\?\` it may put in front.
  let plain = |path: &std::ffi::OsStr| {
    let path = path.to_string_lossy().to_lowercase();
    std::path::PathBuf::from(path.trim_start_matches(r"\\?\"))
  };
  plain(program.as_os_str()).starts_with(plain(folder))
}

#[cfg(not(windows))]
pub use elsewhere::*;

#[cfg(not(windows))]
mod elsewhere {
  use crate::settings::Refused;

  pub fn is_from_store() -> bool {
    false
  }

  pub fn started_with_computer() -> bool {
    false
  }

  pub fn autostart() -> Option<bool> {
    None
  }

  pub fn set_autostart(_on: bool) -> Option<Result<(), Refused>> {
    None
  }

  pub fn notify(_title: &str, _body: &str) -> Option<Result<(), String>> {
    None
  }
}

#[cfg(all(test, windows))]
#[path = "store_tests.rs"]
mod tests;
