//! The app is the client too, when its first argument says so: it answers the
//! client's command line, reports on stdout, and opens no window.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What it writes on stdout until it ends. A window would never do that.
fn client(arguments: &[&str]) -> (bool, String) {
  let mut app = Command::new(env!("CARGO_BIN_EXE_aperio-desktop"))
    .arg(aperio_desktop::CLIENT)
    .args(arguments)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
  let deadline = Instant::now() + Duration::from_secs(60);
  let ended = loop {
    if let Some(ended) = app.try_wait().unwrap() {
      break ended;
    }
    if Instant::now() > deadline {
      app.kill().unwrap();
      panic!("it does not end: {arguments:?}");
    }
    std::thread::sleep(Duration::from_millis(20));
  };
  let mut said = String::new();
  let mut out = app.stdout.take().unwrap();
  out.read_to_string(&mut said).unwrap();
  (ended.success(), said)
}

#[test]
fn the_app_is_the_client_of_its_own_release() {
  let (well, said) = client(&["--version"]);
  assert!(well);
  assert_eq!(
    said.trim(),
    format!("aperio-client {}", env!("CARGO_PKG_VERSION"))
  );
}

#[test]
fn it_reports_what_happens_the_way_the_window_reads_it() {
  let (well, said) = client(&["--events", "--config", "no-such-file.yaml"]);
  assert!(!well);
  assert!(said.starts_with(r#"{"event":"config_rejected","#), "{said}");
}
