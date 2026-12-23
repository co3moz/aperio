//! What the clients said, for the day something does not work.
//!
//! One file, readable as it is, that somebody can send to whoever helps them.
//! The client writes its log as JSON for programs; here it becomes lines.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A full file becomes the old one, whose predecessor goes: a computer that
/// shares something for a year should not have a year of this.
const FULL: u64 = 2 * 1024 * 1024;

#[derive(Clone)]
pub struct Log(Arc<Mutex<Inner>>);

struct Inner {
  path: PathBuf,
  file: Option<File>,
  written: u64,
}

impl Log {
  pub fn new(path: PathBuf) -> Log {
    Log(Arc::new(Mutex::new(Inner {
      path,
      file: None,
      written: 0,
    })))
  }

  /// A line of a client's log.
  pub fn client_said(&self, job: &str, line: &str) {
    self.write(&readable(job, line));
  }

  /// Something about this app itself.
  pub fn app_said(&self, what: &str) {
    self.write(&format!("{} INFO  app: {what}", now()));
  }

  fn write(&self, line: &str) {
    let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
    // A log that cannot be written is no reason to stop sharing.
    let _ = inner.write(line);
  }

  /// The last lines, oldest first.
  pub fn tail(&self, lines: usize) -> String {
    let path = self.path();
    let read = |path: &Path| std::fs::read(path).unwrap_or_default();
    let mut bytes = read(&old(&path));
    bytes.extend(read(&path));
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
  }

  pub fn path(&self) -> PathBuf {
    let inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
    inner.path.clone()
  }
}

impl Inner {
  fn write(&mut self, line: &str) -> std::io::Result<()> {
    if self.written >= FULL {
      self.file = None;
      std::fs::rename(&self.path, old(&self.path))?;
    }
    let file = match &mut self.file {
      Some(file) => file,
      None => {
        if let Some(dir) = self.path.parent() {
          std::fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new()
          .create(true)
          .append(true)
          .open(&self.path)?;
        self.written = file.metadata()?.len();
        self.file.insert(file)
      }
    };
    writeln!(file, "{line}")?;
    self.written += line.len() as u64 + 1;
    Ok(())
  }
}

fn old(path: &Path) -> PathBuf {
  path.with_extension("old.txt")
}

/// `2026-12-23 07:40:01Z WARN  aperio.example.com share: Connection lost.`
fn readable(job: &str, line: &str) -> String {
  let entry: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
  let text = |key: &str| entry[key].as_str();
  let (Some(time), Some(level), Some(message)) =
    (text("timestamp"), text("level"), text("message"))
  else {
    return format!("{} ERROR {job}: {line}", now());
  };
  let time = time.get(..19).unwrap_or(time).replace('T', " ");
  format!("{time}Z {level:<5} {job}: {message}")
}

/// The time as the client writes it, which is that of Greenwich.
fn now() -> String {
  let since = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap_or_default()
    .as_secs();
  let (days, second) = (since / 86400, since % 86400);
  // Civil date from days since 1970, by Howard Hinnant's algorithm.
  let shifted = days + 719_468;
  let era = shifted / 146_097;
  let day_of_era = shifted % 146_097;
  let year_of_era =
    (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
  let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
  let shifted_month = (5 * day_of_year + 2) / 153;
  let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
  let month = match shifted_month {
    0..=9 => shifted_month + 3,
    _ => shifted_month - 9,
  };
  let year = year_of_era + era * 400 + u64::from(month <= 2);
  format!(
    "{year}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
    second / 3600,
    second / 60 % 60,
    second % 60
  )
}

#[cfg(test)]
#[path = "log_tests.rs"]
mod tests;
