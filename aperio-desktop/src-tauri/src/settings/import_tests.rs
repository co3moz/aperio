//! A configuration written by hand has to come out of the window meaning what
//! it meant, and what does not fit has to be named.

use super::super::tests::connected;
use super::*;

fn import(text: &str) -> Imported {
  read(text, Path::new("/etc/aperio")).unwrap()
}

/// The configuration this was asked for with.
const KNIGHT: &str = "
services:
  knight:
    target: http://localhost:15510
    hostname: server.example.com
    access: public
    limits:
      concurrent_requests: 1000
      response_body: 500MB
    cache:
      enabled: true
      offline: true
      storage: persistent
      revalidate: true
      rules:
        '*':
          enabled: false
        '/folders/**':
          enabled: true
          query: ignore
          storage: persistent
          offline: true
          ignore_cookies: true
        '/client/**':
          enabled: true
          query: ignore
          storage: persistent
          offline: true
          ignore_cookies: true
  admin:
    target: http://localhost:15210
    hostname: admin.example.com
    access: public
    limits:
      concurrent_requests: 1000
      response_body: 500MB
    headers:
      request:
        remove:
          - Origin
";

#[test]
fn a_file_goes_through_the_window_and_comes_out_the_same() {
  let imported = import(KNIGHT);
  assert_eq!(imported.left_out, Vec::<String>::new());
  assert!(imported.services.iter().all(|s| !s.on));
  assert_eq!(imported.services[0].source, Source::Port { port: 15510 });
  assert_eq!(imported.services[0].visitors, Visitors::Everyone);

  let mut settings = connected();
  assert_eq!(settings.add(imported), Vec::<String>::new());
  settings.services.iter_mut().for_each(|s| s.on = true);
  let written = settings.sharing().unwrap().yaml;

  let entry = |text: &str, name: &str| {
    let config: aperio_config::FileConfig = serde_yaml::from_str(text).unwrap();
    let mut entry = config.services.unwrap().shift_remove(name).unwrap();
    // The window has a name for everything.
    entry.custom_name = None;
    serde_yaml::to_string(&entry).unwrap()
  };
  for name in ["knight", "admin"] {
    assert_eq!(entry(&written, name), entry(KNIGHT, name), "{name}");
  }
}

#[test]
fn defaults_are_laid_under_every_service() {
  let imported = import(
    "
defaults:
  access: {method: aperio}
  limits: {concurrent_requests: 8, websockets: 5}
services:
  a: {target: 3000}
  b: {target: 3001, access: public, limits: {websockets: 9}}
",
  );
  let [a, b] = imported.services.as_slice() else {
    panic!("{imported:?}");
  };
  assert_eq!(a.visitors, Visitors::Members);
  assert_eq!(b.visitors, Visitors::Everyone);
  assert_eq!(
    b.settings["limits"],
    json!({ "concurrent_requests": 8, "websockets": 9 })
  );
}

#[test]
fn a_target_is_a_program_here_or_an_address() {
  for (written, source) in [
    ("3000", Source::Port { port: 3000 }),
    ("localhost:3000", Source::Port { port: 3000 }),
    ("http://localhost:3000/", Source::Port { port: 3000 }),
    (
      "https://localhost:3000",
      Source::Address {
        url: "https://localhost:3000".into(),
      },
    ),
    (
      "http://192.168.1.20",
      Source::Address {
        url: "http://192.168.1.20".into(),
      },
    ),
  ] {
    let imported = import(&format!("services: {{a: {{target: '{written}'}}}}"));
    assert_eq!(imported.services[0].source, source, "{written}");
  }
  let folder = import("services: {a: {serve: ./dist}}").services.remove(0);
  let Source::Folder { path } = folder.source else {
    panic!("{folder:?}");
  };
  // Beside the file, wherever this app was started.
  assert_eq!(Path::new(&path), Path::new("/etc/aperio/./dist"));
}

#[test]
fn who_gets_in_is_a_choice_of_the_window_or_kept_as_it_is() {
  let gate = |access: &str| {
    let text = format!("services: {{a: {{target: 1, access: {access}}}}}");
    import(&text).services.remove(0).visitors
  };
  let password = Visitors::Password {
    user: "admin".into(),
    password: "s:e".into(),
  };
  assert_eq!(gate("{method: basic, users: 'admin:s:e'}"), password);
  assert_eq!(gate("{method: basic, users: ['admin:s:e']}"), password);
  assert_eq!(gate("aperio"), Visitors::Members);
  assert_eq!(gate("{method: aperio}"), Visitors::Members);
  for kept in [
    "{method: basic, users: 'a:1,b:2'}",
    "{method: basic, users: 'admin:${ADMIN_PASSWORD}'}",
    "{method: basic, users: 'admin:x', realm: Shop}",
    "[{method: aperio}, {method: bearer, tokens: abc}]",
  ] {
    let Visitors::Custom { access } = gate(kept) else {
      panic!("{kept}");
    };
    let written: Value = serde_yaml::from_str(kept).unwrap();
    assert_eq!(access, written);
  }
  // Unset is the server's to decide, and stays so.
  let unset = import("services: {a: {target: 1}}").services.remove(0);
  assert_eq!(
    unset.visitors,
    Visitors::Custom {
      access: Value::Null
    }
  );
}

#[test]
fn tunnels_and_binds_come_along() {
  let imported = import(
    "
tunnels:
  pg_main: {target: 127.0.0.1:5432, custom_name: Orders, encrypt: true, psk: s}
  dns: {target: 127.0.0.1:53, protocol: tcp/udp, idle_timeout: 5m}
binds:
  redis: 16379
  acme@pg: {port: 15432, address: 0.0.0.0}
",
  );
  let [pg, dns] = imported.offers.as_slice() else {
    panic!("{imported:?}");
  };
  assert_eq!((pg.id.as_str(), pg.title.as_str()), ("pg_main", "Orders"));
  assert_eq!((pg.encrypted, pg.secret.as_deref()), (true, Some("s")));
  assert_eq!(dns.protocol, Protocol::Both);
  assert_eq!(dns.settings["idle_timeout"], "5m");
  let [redis, pg] = imported.connections.as_slice() else {
    panic!("{imported:?}");
  };
  assert_eq!((redis.tunnel.as_str(), redis.port), ("redis", Some(16379)));
  assert_eq!(
    (pg.port, &pg.settings["address"]),
    (Some(15432), &json!("0.0.0.0"))
  );
}

#[test]
fn what_has_no_place_in_the_window_is_named() {
  let imported = import(
    "
x-common: &c {timeout: 5s}
server: {url: https://a.example.com, token: t}
bandwidth: 8mbit
services:
  raw: {tcp_target: 127.0.0.1:5432}
  web: {<<: *c, target: 1}
",
  );
  assert_eq!(imported.left_out, ["server", "bandwidth", "services.raw"]);
  assert_eq!(imported.services[0].settings["timeout"], "5s");
}

#[test]
fn a_second_import_changes_nothing_that_is_here() {
  let mut settings = connected();
  settings.add(import(KNIGHT));
  settings.services[0].title = "Mine".into();
  let here = settings.add(import(KNIGHT));
  assert_eq!(here, ["services.knight", "services.admin"]);
  assert_eq!(settings.services.len(), 2);
  assert_eq!(settings.services[0].title, "Mine");
}

#[test]
fn a_file_that_is_no_yaml_says_so() {
  assert!(read("services: [", Path::new(".")).is_err());
}

#[test]
fn what_is_said_once_for_all_folders_is_said_for_each() {
  let imported = import(
    "
serve_spa: true
serve_404: ./404.html
services:
  app: {serve: ./app}
  docs: {serve: ./docs, serve_spa: false}
  api: {target: 3000}
",
  );
  assert_eq!(imported.left_out, Vec::<String>::new());
  let settings: Vec<_> = imported.services.iter().map(|s| &s.settings).collect();
  assert_eq!(settings[0]["serve_spa"], true);
  assert_eq!(settings[1]["serve_spa"], false);
  // From where the file is, not from where the folder is.
  let page = settings[1]["serve_404"].as_str().unwrap();
  assert_eq!(Path::new(page), Path::new("/etc/aperio/./404.html"));
  assert!(settings[2].is_empty());
}
