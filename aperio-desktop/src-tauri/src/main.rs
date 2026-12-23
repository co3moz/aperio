// A window, not a console program: without this a double click opens a black
// terminal beside it. Kept in debug builds, where the terminal is the log.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
  aperio_desktop::run();
}
