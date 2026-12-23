//! Runs `aperio-client`, the program that does the work, beside the window.
//!
//! A process of its own rather than a library call: it ends itself on a
//! configuration it cannot run, and a window must outlive that to show why.
//! It is told what to do on stdin and says what happens on stdout
//! (`aperio-client --events`). When this app is gone, however it went, its
//! end of that stdin is gone too and the client stops.
//!
//! There is one engine for each [`Job`], so that starting to share something
//! does not touch a connection somebody is working over.

use crate::log::Log;
use crate::settings::plan::Plan;
use crate::settings::{Refused, Server, refused, write_private};
use crate::status::{Board, Learned};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Wait before starting a client that ended by itself again.
const RESTART_AFTER: Duration = Duration::from_secs(5);
/// How long a stopped client may finish what is open.
const STOP_WITHIN: Duration = Duration::from_secs(3);

/// Told after every change, with what the server handed out if it did.
type OnChange = Box<dyn Fn(Option<Learned>) + Send + Sync>;

/// What a client is run for.
#[derive(Clone, Copy)]
pub enum Job {
  /// Sharing websites with visitors.
  Share,
  /// Letting other computers connect to something here.
  Offer,
  /// Using what other computers share.
  Use,
}

impl Job {
  fn config(self) -> &'static str {
    match self {
      Job::Share => "aperio.yaml",
      Job::Offer => "tunnels.yaml",
      Job::Use => "binds.yaml",
    }
  }

  fn arguments(self) -> &'static [&'static str] {
    match self {
      Job::Share | Job::Offer => &[],
      Job::Use => &["bind"],
    }
  }

  /// What the log calls it.
  fn name(self) -> &'static str {
    match self {
      Job::Share => "share",
      Job::Offer => "offer",
      Job::Use => "use",
    }
  }

  fn board(self, names: Vec<String>) -> Board {
    match self {
      // All tunnels of a client are on its one connection.
      Job::Offer => Board::of_one_connection(names),
      _ => Board::connecting(names),
    }
  }
}

#[derive(Clone)]
pub struct Engine(Arc<Inner>);

struct Inner {
  job: Job,
  client: PathBuf,
  dir: PathBuf,
  log: Log,
  state: Mutex<State>,
  on_change: OnChange,
}

#[derive(Default)]
struct State {
  running: Option<Running>,
  /// Counts the starts, so what an earlier client still says is told apart
  /// from what the current one says.
  run: u64,
  /// The configuration to start again with after a crash.
  wanted: Option<Plan>,
  board: Board,
}

struct Running {
  child: Child,
  stdin: ChildStdin,
}

impl Engine {
  /// `dir` keeps the configuration and what the client keeps for itself.
  pub fn new(job: Job, client: PathBuf, dir: PathBuf, log: Log, on_change: OnChange) -> Engine {
    Engine(Arc::new(Inner {
      job,
      client,
      dir,
      log,
      state: Mutex::default(),
      on_change,
    }))
  }

  pub fn board(&self) -> Board {
    self.0.state().board.clone()
  }

  /// Brings the client in line with `plan`: started, told to read its file
  /// again, or stopped when there is none.
  pub fn apply(&self, plan: Option<Plan>) -> Result<(), String> {
    let Some(wanted) = plan else {
      self.stop();
      return Ok(());
    };
    let mut state = self.0.state();
    if state.running.is_some() && state.wanted.as_ref() == Some(&wanted) {
      return Ok(());
    }
    write_private(&self.0.config(), &wanted.yaml)?;
    let same_server = state
      .wanted
      .as_ref()
      .is_some_and(|w| w.server == wanted.server);
    let names = wanted.names.clone();
    state.wanted = Some(wanted);
    if same_server
      && let Some(running) = &mut state.running
      && writeln!(running.stdin, "reload").is_ok()
    {
      state.board.rename(names);
      return Ok(());
    }
    // Another server is a fresh start: nobody who switched servers expects
    // the old one to go on until its last visitor has left.
    let old = state.running.take();
    self.0.start(&mut state);
    drop(state);
    end(old);
    (self.0.on_change)(None);
    Ok(())
  }

  /// Stops the client and waits for it, a moment at most.
  pub fn stop(&self) {
    let old = {
      let mut state = self.0.state();
      if state.wanted.is_none() && state.running.is_none() {
        return;
      }
      state.wanted = None;
      state.board = Board::default();
      state.run += 1;
      state.running.take()
    };
    end(old);
    (self.0.on_change)(None);
  }

  /// Asks a server whether it takes a token, before anything is saved.
  pub fn try_server(&self, server: &Server) -> Result<(), Refused> {
    let answer = self.ask(Some(server), &["check"])?;
    match answer["event"].as_str() {
      Some("accepted") => Ok(()),
      _ => Err(refusal(&answer)),
    }
  }

  /// The release of a server, which one that refuses this one says too.
  pub fn server_release(&self, server: &Server) -> Option<String> {
    let answer = self.ask(Some(server), &["check"]).ok()?;
    answer["server_version"].as_str().map(str::to_string)
  }

  /// Whether the client would start with `plan`. Asked before it is given to
  /// a client that is running, and before anything is kept: the client is the
  /// one that knows every rule there is about its settings.
  pub fn check(&self, plan: &Plan) -> Result<(), Refused> {
    let file = self.0.dir.join(format!("check-{}.yaml", self.0.job.name()));
    write_private(&file, &plan.yaml).map_err(|e| (e, String::new()))?;
    let path = file.to_string_lossy();
    let answer = self.ask(None, &["check", "--config-only", "--config", &path]);
    let _ = std::fs::remove_file(&file);
    let answer = answer?;
    match answer["event"].as_str() {
      Some("configured") => Ok(()),
      _ => {
        // The file is this app's business, and gone by now.
        let said = answer["message"].as_str().unwrap_or_default();
        let said = said.replace(&format!("{path}: "), "");
        Err(("settings_unusable".into(), said))
      }
    }
  }

  /// What the server's token may use of the things others share.
  pub fn shared_by_others(&self, server: &Server) -> Result<serde_json::Value, Refused> {
    let mut answer = self.ask(Some(server), &["bind", "--list"])?;
    match answer["event"].as_str() {
      Some("tunnels") => Ok(answer["tunnels"].take()),
      _ => Err(refusal(&answer)),
    }
  }

  /// Runs the client for one answer.
  fn ask(&self, server: Option<&Server>, what: &[&str]) -> Result<serde_json::Value, Refused> {
    let broken = |e: std::io::Error| ("client_broken".to_string(), e.to_string());
    let mut command = self.0.command().map_err(broken)?;
    if let Some(server) = server {
      // In the environment, where a list of running programs does not show it.
      command
        .env("APERIO_SERVER_URL", &server.url)
        .env("APERIO_SERVER_TOKEN", &server.token);
    }
    let out = command
      .arg("--events")
      .args(what)
      .stdin(Stdio::null())
      .output()
      .map_err(broken)?;
    String::from_utf8_lossy(&out.stdout)
      .lines()
      .find_map(|l| serde_json::from_str(l).ok())
      .ok_or_else(|| {
        let log = String::from_utf8_lossy(&out.stderr);
        (
          "client_broken".to_string(),
          last_error(log.lines().map(str::to_string)),
        )
      })
  }
}

/// The client's word for what is wrong, and its detail.
fn refusal(answer: &serde_json::Value) -> Refused {
  let (reason, _) = refused(answer["reason"].as_str().unwrap_or("client_broken"));
  let message = answer["message"].as_str().unwrap_or_default();
  (reason, message.to_string())
}

impl Inner {
  fn state(&self) -> MutexGuard<'_, State> {
    self.state.lock().unwrap_or_else(|e| e.into_inner())
  }

  fn config(&self) -> PathBuf {
    self.dir.join(self.job.config())
  }

  /// The client, cut off from whatever else on this computer configures one:
  /// a variable set for a project, or a file the person keeps for the command
  /// line, is not something this window could show.
  fn command(&self) -> std::io::Result<Command> {
    let home = self.dir.join("client");
    std::fs::create_dir_all(&home)?;
    let mut command = Command::new(&self.client);
    for (name, _) in std::env::vars_os() {
      if name.to_string_lossy().starts_with("APERIO_") {
        command.env_remove(name);
      }
    }
    command
      .env_remove("RUST_LOG")
      .env("HOME", &home)
      .env("USERPROFILE", &home)
      .current_dir(&home);
    #[cfg(windows)]
    {
      use std::os::windows::process::CommandExt;
      const CREATE_NO_WINDOW: u32 = 0x0800_0000;
      command.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(command)
  }

  /// Starts the client, or says on every card why it could not.
  fn start(self: &Arc<Self>, state: &mut State) {
    let names = state.wanted.iter().flat_map(|w| w.names.clone());
    state.board = self.job.board(names.collect());
    if let Err(why) = self.spawn(state) {
      state.board.all_down("client_broken", &why);
      // The next change in the window tries again.
      state.wanted = None;
    }
  }

  fn spawn(self: &Arc<Self>, state: &mut State) -> Result<(), String> {
    let mut child = self
      .command()
      .and_then(|mut c| {
        c.arg("--events")
          .arg("--config")
          .arg(self.config())
          .args(self.job.arguments())
          .stdin(Stdio::piped())
          .stdout(Stdio::piped())
          .stderr(Stdio::piped())
          .spawn()
      })
      .map_err(|e| format!("{}: {e}", self.client.display()))?;
    let (Some(stdin), Some(stdout), Some(stderr)) =
      (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
      return Err("the client was started without its pipes".into());
    };
    state.run += 1;
    let run = state.run;
    state.running = Some(Running { child, stdin });

    // Read to its end whatever is made of it: a client whose log nobody takes
    // stops at a full pipe.
    let (log, job) = (self.log.clone(), self.job.name());
    let log = std::thread::spawn(move || {
      let lines = BufReader::new(stderr).lines().map_while(Result::ok);
      last_error(lines.inspect(|line| log.client_said(job, line)))
    });
    let inner = self.clone();
    std::thread::spawn(move || {
      for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        let mut state = inner.state();
        if state.run != run {
          return;
        }
        let learned = state.board.take(&line);
        drop(state);
        (inner.on_change)(learned);
      }
      inner.ended(run, &log.join().unwrap_or_default());
    });
    Ok(())
  }

  /// The client of `run` is gone. Unless it was asked to go, that is a
  /// problem to show, and one that may pass.
  fn ended(self: Arc<Self>, run: u64, last_words: &str) {
    {
      let mut state = self.state();
      if state.run != run {
        return;
      }
      if let Some(mut old) = state.running.take() {
        let _ = old.child.wait();
      }
      // One that could not start has said why, which is more than its log.
      if !state.board.is_rejected() {
        state.board.all_down("client_ended", last_words);
      }
    }
    self
      .log
      .app_said(&format!("the client to {} ended", self.job.name()));
    (self.on_change)(None);
    std::thread::sleep(RESTART_AFTER);
    let mut state = self.state();
    if state.run == run && state.wanted.is_some() {
      self.start(&mut state);
    }
  }
}

/// Lets a client finish, if there is one, and ends it when it takes too long.
fn end(running: Option<Running>) {
  let Some(mut running) = running else { return };
  let _ = writeln!(running.stdin, "stop");
  drop(running.stdin);
  let deadline = Instant::now() + STOP_WITHIN;
  while Instant::now() < deadline {
    if !matches!(running.child.try_wait(), Ok(None)) {
      return;
    }
    std::thread::sleep(Duration::from_millis(50));
  }
  let _ = running.child.kill();
  let _ = running.child.wait();
}

/// The last error in a client's log, which on the way out is the reason.
fn last_error(lines: impl Iterator<Item = String>) -> String {
  lines
    .filter_map(|line| {
      let entry: serde_json::Value = serde_json::from_str(&line).ok()?;
      (entry["level"] == "ERROR").then(|| entry["message"].as_str().map(str::to_string))?
    })
    .last()
    .unwrap_or_default()
}

/// The client this app came with, beside it.
pub fn bundled_client(app: &Path) -> PathBuf {
  let name = if cfg!(windows) {
    "aperio-client.exe"
  } else {
    "aperio-client"
  };
  app.with_file_name(name)
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
