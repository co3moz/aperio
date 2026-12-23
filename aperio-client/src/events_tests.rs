//! What a program running the client relies on: one event is one line, the
//! names in it do not change, and a stdin that ends stops the client.

use super::*;

fn line(event: Event) -> String {
  let mut out = Vec::new();
  write_line(&mut out, &event);
  String::from_utf8(out).unwrap()
}

fn read(input: &str) -> Vec<Command> {
  let mut got = Vec::new();
  read_commands(input.as_bytes(), |c| {
    got.push(c);
    true
  });
  got
}

fn names(of: &[&str]) -> BTreeSet<String> {
  of.iter().map(|s| s.to_string()).collect()
}

#[test]
fn an_event_is_one_line_named_by_its_event_field() {
  assert_eq!(
    line(Event::Up {
      service: "shop".into()
    }),
    "{\"event\":\"up\",\"service\":\"shop\"}\n"
  );
  assert_eq!(
    line(Event::HostnameAssigned {
      services: vec!["shop".into()],
      hostname: "a1.example.com".into()
    }),
    "{\"event\":\"hostname_assigned\",\"services\":[\"shop\"],\"hostname\":\"a1.example.com\"}\n"
  );
}

#[test]
fn a_message_of_several_lines_stays_one_line() {
  let written = line(Event::Refused {
    services: vec!["shop".into()],
    reason: Reason::Release,
    message: "upgrade\nthe client".into(),
    server_version: None,
  });
  assert_eq!(written.matches('\n').count(), 1);
  assert!(written.contains("\"reason\":\"release\""), "{written}");
}

#[test]
fn a_refusal_is_told_by_its_status() {
  for (code, reason) in [
    (401, Reason::Token),
    (403, Reason::Token),
    (424, Reason::Modules),
    (426, Reason::Release),
    (503, Reason::Full),
    (500, Reason::Answer),
  ] {
    assert_eq!(Reason::of_status(code), reason, "{code}");
  }
}

/// The desktop app has a sentence for every reason, and shows the bare word
/// for one it does not know. Asked from here because this is the side a new
/// reason is added on.
#[test]
fn the_desktop_app_has_a_sentence_for_every_reason() {
  let page = include_str!("../../aperio-desktop/src/reasons.ts");
  let all = [
    Reason::Token,
    Reason::Full,
    Reason::Release,
    Reason::Modules,
    Reason::Access,
    Reason::Answer,
    Reason::Unreachable,
    Reason::Missing,
    Reason::Offline,
    Reason::Port,
  ];
  for reason in all {
    // A reason that is not in the list above does not compile here.
    match reason {
      Reason::Token
      | Reason::Full
      | Reason::Release
      | Reason::Modules
      | Reason::Access
      | Reason::Answer
      | Reason::Unreachable
      | Reason::Missing
      | Reason::Offline
      | Reason::Port => {}
    }
    let word = serde_json::to_value(reason).unwrap();
    let entry = format!("  {}: '", word.as_str().unwrap());
    assert!(page.contains(&entry), "no sentence for {word}");
  }
}

/// The same for the server's words about a public port, which reach the app
/// through this client.
#[test]
fn the_desktop_app_has_a_sentence_for_every_refused_port() {
  let page = include_str!("../../aperio-desktop/src/reasons.ts");
  let words = aperio_config::expose::ExposeRefusal::ALL.iter().map(|r| {
    serde_json::to_value(r)
      .unwrap()
      .as_str()
      .unwrap()
      .to_string()
  });
  for word in words.chain([crate::expose::UNSUPPORTED.to_string()]) {
    let entry = format!("  {word}: '");
    assert!(page.contains(&entry), "no sentence for {word}");
  }
}

/// The app brings the client of this checkout and shows its own version as if
/// it were that one's. It is a workspace of its own, which a version bump over
/// this one does not reach.
#[test]
fn the_desktop_app_has_this_release() {
  let line = format!("version = \"{}\"", env!("CARGO_PKG_VERSION"));
  for file in [
    include_str!("../../aperio-desktop/src-tauri/Cargo.toml"),
    include_str!("../../aperio-desktop/src-tauri/Cargo.lock"),
  ] {
    let after = file
      .split_once("name = \"aperio-desktop\"")
      .map_or("", |(_, after)| after);
    assert_eq!(after.lines().nth(1), Some(line.as_str()));
  }
}

#[test]
fn commands_are_read_a_line_at_a_time() {
  assert_eq!(
    read("reload\r\n  requests \nstop\n"),
    [
      Command::Reload,
      Command::Requests,
      Command::Stop,
      // The end of the input.
      Command::Stop
    ]
  );
}

#[test]
fn the_end_of_stdin_stops_the_client() {
  assert_eq!(read(""), [Command::Stop]);
}

#[test]
fn a_command_this_release_does_not_know_is_passed_over() {
  assert_eq!(read("dance\nreload\n"), [Command::Reload, Command::Stop]);
}

#[test]
fn nothing_is_read_past_a_client_that_is_gone() {
  let mut taken = 0;
  read_commands("reload\nreload\n".as_bytes(), |_| {
    taken += 1;
    false
  });
  assert_eq!(taken, 1);
}

#[test]
fn services_are_reported_as_they_come_and_go() {
  assert_eq!(
    changes(&names(&["a", "b"]), &names(&["b", "c"])),
    [
      Event::Down {
        service: "a".into()
      },
      Event::Up {
        service: "c".into()
      }
    ]
  );
  assert_eq!(changes(&names(&["a"]), &names(&["a"])), []);
}
