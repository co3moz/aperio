// A window, not a console program: without this a double click opens a black
// terminal beside it. Kept in debug builds, where the terminal is the log.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
  let mut arguments: Vec<_> = std::env::args_os().collect();
  if arguments
    .get(1)
    .is_some_and(|a| a == aperio_desktop::CLIENT)
  {
    arguments.remove(1);
    return aperio_client::run_with(arguments);
  }
  aperio_desktop::run();
}
