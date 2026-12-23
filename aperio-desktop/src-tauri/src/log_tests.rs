//! The log is for people, and does not grow for ever.

use super::*;

fn log(name: &str) -> (Log, PathBuf) {
  let dir = std::env::temp_dir().join(format!("aperio-log-{name}-{}", std::process::id()));
  let _ = std::fs::remove_dir_all(&dir);
  (Log::new(dir.join("log.txt")), dir)
}

#[test]
fn a_line_of_the_client_is_readable() {
  let line =
    r#"{"timestamp":"2026-12-23T07:40:01.123Z","level":"WARN","message":"lost","target":"x"}"#;
  assert_eq!(
    readable("share", line),
    "2026-12-23 07:40:01Z share  WARN  lost"
  );
  // A panic is no JSON, and the last thing to lose.
  assert!(readable("use", "thread main panicked").ends_with(" use    thread main panicked"));
}

#[test]
fn the_time_is_written_as_the_client_writes_it() {
  let now = now();
  assert_eq!(now.len(), "2026-12-23 07:40:01Z".len(), "{now}");
  let year: u64 = now[..4].parse().unwrap();
  let month: u64 = now[5..7].parse().unwrap();
  let day: u64 = now[8..10].parse().unwrap();
  // The number of days by the plain count, against the clever one.
  let by = |y: u64, n: u64| y.is_multiple_of(n);
  let leap = |y: u64| by(y, 4) && (!by(y, 100) || by(y, 400));
  let lengths = [
    31,
    28 + u64::from(leap(year)),
    31,
    30,
    31,
    30,
    31,
    31,
    30,
    31,
    30,
    31,
  ];
  let days: u64 = (1970..year).map(|y| 365 + u64::from(leap(y))).sum::<u64>()
    + lengths[..month as usize - 1].iter().sum::<u64>()
    + day
    - 1;
  let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
  assert_eq!(days, since.unwrap().as_secs() / 86400);
}

#[test]
fn the_last_lines_are_shown_and_a_full_file_makes_room() {
  let (log, dir) = log("tail");
  assert_eq!(log.tail(5), "");
  let long = "x".repeat(1000);
  let lines = FULL as usize / 1000 + 10;
  for n in 0..lines {
    log.write(&format!("{n} {long}"));
  }
  let first = |line: &str| line.split(' ').next().unwrap().to_string();
  let tail = log.tail(20);
  let shown: Vec<String> = tail.lines().map(first).collect();
  let wanted: Vec<String> = (lines - 20..lines).map(|n| n.to_string()).collect();
  assert_eq!(shown, wanted);
  assert!(std::fs::metadata(log.path()).unwrap().len() < FULL);
  assert!(dir.join("log.old.txt").exists());

  // Another start goes on where this one was.
  let again = Log::new(dir.join("log.txt"));
  again.app_said("started");
  assert!(again.tail(2).starts_with(&(lines - 1).to_string()));
  std::fs::remove_dir_all(&dir).unwrap();
}
