//! The app of the Store is told from every other copy, also from one that a
//! packaged program has started. What a package does is tried in one, by
//! scripts/try-store.ps1.

use super::*;
use std::path::Path;

#[test]
fn a_program_is_a_packages_own_when_it_is_in_its_folder() {
  let own =
    Path::new(r"C:\Program Files\WindowsApps\co3moz.Aperio_1.14.7.0_x64__abc\aperio-desktop.exe");
  let folder = |path: &str| is_inside(own, path.as_ref());
  assert!(folder(
    r"C:\Program Files\WindowsApps\co3moz.Aperio_1.14.7.0_x64__abc"
  ));
  assert!(folder(
    r"\\?\c:\program files\windowsapps\CO3MOZ.APERIO_1.14.7.0_X64__ABC"
  ));
  assert!(!folder(
    r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.23_x64__abc"
  ));
  // Part of a name is not a folder.
  assert!(!folder(
    r"C:\Program Files\WindowsApps\co3moz.Aperio_1.14.7.0_x64__a"
  ));
}

#[test]
fn a_copy_that_is_in_no_package_is_left_to_the_others() {
  assert!(!is_from_store());
  assert!(!started_with_computer());
  assert_eq!(autostart(), None);
  assert_eq!(set_autostart(true), None);
  assert_eq!(notify("title", "body"), None);
}
