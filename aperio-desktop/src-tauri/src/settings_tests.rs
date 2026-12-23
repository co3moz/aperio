//! What the window writes has to be a configuration the client takes, whatever
//! somebody typed: one bad service would keep all of them from starting.

use super::*;

fn service(title: &str) -> Service {
  Service {
    id: String::new(),
    title: title.into(),
    source: Source::Port { port: 3000 },
    hostname: None,
    visitors: Visitors::Members,
    on: true,
  }
}

fn connected() -> Settings {
  Settings {
    server: Some(Server {
      url: "https://aperio.example.com".into(),
      token: "secret".into(),
    }),
    ..Settings::default()
  }
}

fn connection(tunnel: &str) -> Connection {
  Connection {
    tunnel: tunnel.into(),
    title: "Database".into(),
    port: None,
    encrypted: false,
    secret: None,
    on: true,
  }
}

/// What the window says for a word it is given. Asked from here because this is
/// the side a new word is added on.
fn has_a_sentence(word: &str) -> bool {
  include_str!("../../src/reasons.ts").contains(&format!("  {word}: '"))
}

/// The configuration as the client itself reads it.
fn as_the_client_reads_it(plan: Option<Plan>) -> aperio_config::FileConfig {
  serde_yaml::from_str(&plan.expect("something to run").yaml).unwrap()
}

#[test]
fn the_client_reads_every_kind_of_service() {
  let folder = std::env::temp_dir();
  let mut settings = connected();
  settings.save(service("Shop")).unwrap();
  settings
    .save(Service {
      source: Source::Folder {
        path: folder.to_string_lossy().into_owned(),
      },
      visitors: Visitors::Password {
        user: "aile".into(),
        password: "a: b #\"'".into(),
      },
      ..service("Tatil Fotoğrafları")
    })
    .unwrap();
  settings
    .save(Service {
      hostname: Some("https://Blog.Example.com/".into()),
      visitors: Visitors::Everyone,
      ..service("Blog")
    })
    .unwrap();

  let config = as_the_client_reads_it(settings.sharing());
  let services = config.services.unwrap();
  let names: Vec<_> = services.keys().map(String::as_str).collect();
  assert_eq!(names, ["blog", "shop", "tatil_fotograflari"]);
  assert_eq!(
    services["shop"].target.as_deref(),
    Some("http://localhost:3000")
  );
  assert_eq!(
    services["blog"].policy.access,
    Some(aperio_config::Access::Public)
  );
  for (name, entry) in &services {
    aperio_config::validate_name("service", name).unwrap();
    aperio_config::validate_auth_setting(&entry.policy.access.as_ref().unwrap().auth_setting())
      .unwrap();
  }
  let yaml = settings.sharing().unwrap().yaml;
  assert!(yaml.contains("hostname: blog.example.com"), "{yaml}");
  assert!(yaml.contains("a: b #"), "{yaml}");
}

#[test]
fn a_service_that_is_off_is_not_in_the_configuration() {
  let mut settings = connected();
  let id = settings.save(service("Shop")).unwrap();
  settings.save(service("Blog")).unwrap();
  settings.services[0].on = false;
  assert_eq!(settings.services[0].id, id);
  let yaml = settings.sharing().unwrap().yaml;
  assert!(yaml.contains("blog:") && !yaml.contains("shop:"), "{yaml}");
  settings.services[1].on = false;
  assert!(settings.sharing().is_none());
}

#[test]
fn there_is_nothing_to_run_without_a_server() {
  let mut settings = connected();
  settings.save(service("Shop")).unwrap();
  settings.server = None;
  assert!(settings.sharing().is_none());
}

#[test]
fn every_title_gets_an_id_of_its_own_and_keeps_it() {
  let mut settings = connected();
  assert_eq!(settings.save(service("My Shop!")).unwrap(), "my_shop");
  assert_eq!(settings.save(service("my shop")).unwrap(), "my_shop_2");
  assert_eq!(settings.save(service("写真")).unwrap(), "unnamed");
  let long = settings.save(service(&"a".repeat(200))).unwrap();
  aperio_config::validate_name("service", &long).unwrap();

  let renamed = Service {
    title: "Another name".into(),
    ..settings.services[0].clone()
  };
  assert_eq!(settings.save(renamed).unwrap(), "my_shop");
  assert_eq!(settings.services.len(), 4);
  assert_eq!(settings.services[0].title, "Another name");
}

#[test]
fn what_the_client_would_refuse_is_refused_here() {
  let password = |user: &str, password: &str| Visitors::Password {
    user: user.into(),
    password: password.into(),
  };
  for (wrong, why) in [
    (service("  "), "title_missing"),
    (
      Service {
        source: Source::Port { port: 0 },
        ..service("a")
      },
      "port_missing",
    ),
    (
      Service {
        source: Source::Folder {
          path: "/no/such/folder".into(),
        },
        ..service("a")
      },
      "folder_missing",
    ),
    (
      Service {
        visitors: password("", "x"),
        ..service("a")
      },
      "password_missing",
    ),
    (
      Service {
        visitors: password("a:b", "x"),
        ..service("a")
      },
      "password_unusable",
    ),
    (
      Service {
        visitors: password("a", "${HOME}"),
        ..service("a")
      },
      "password_unusable",
    ),
    (
      Service {
        hostname: Some("*.example.com".into()),
        ..service("a")
      },
      "address_unusable",
    ),
    (
      Service {
        hostname: Some("my photos".into()),
        ..service("a")
      },
      "address_unusable",
    ),
  ] {
    assert_eq!(
      connected().save(wrong.clone()),
      Err(why.into()),
      "{wrong:?}"
    );
    assert!(has_a_sentence(why), "{why}");
  }
}

#[test]
fn a_server_is_found_in_whatever_was_pasted() {
  for (pasted, url) in [
    ("aperio.example.com", "https://aperio.example.com"),
    (
      " https://Aperio.example.com/aperio/?tab=clients ",
      "https://aperio.example.com",
    ),
    (
      "wss://aperio.example.com/aperio/ws",
      "https://aperio.example.com",
    ),
    ("aperio.example.com:8443", "https://aperio.example.com:8443"),
    ("localhost:8080", "http://localhost:8080"),
    ("http://10.0.0.5:8080/", "http://10.0.0.5:8080"),
  ] {
    assert_eq!(server_url(pasted).as_deref(), Ok(url), "{pasted}");
  }
  assert_eq!(server_url(" "), Err("server_missing".into()));
  assert_eq!(
    server_url("ftp://example.com"),
    Err("server_unusable".into())
  );
  assert_eq!(server_url("my server"), Err("server_unusable".into()));
}

#[test]
fn a_file_that_makes_no_sense_is_moved_aside_not_lost() {
  let dir = std::env::temp_dir().join(format!("aperio-desktop-{}", std::process::id()));
  let file = dir.join("settings.json");
  assert_eq!(Settings::read(&file), Settings::default());
  let mut settings = connected();
  settings.save(service("Shop")).unwrap();
  settings.write(&file).unwrap();
  assert_eq!(Settings::read(&file), settings);

  std::fs::write(&file, "{ \"server\": ").unwrap();
  assert_eq!(Settings::read(&file), Settings::default());
  assert_eq!(
    std::fs::read_to_string(dir.join("settings.broken.json")).unwrap(),
    "{ \"server\": "
  );
  std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_connection_is_a_bind_of_the_client() {
  let mut settings = connected();
  settings.save_connection(connection("acme@pg")).unwrap();
  settings
    .save_connection(Connection {
      port: Some(25565),
      secret: Some("a: b #".into()),
      encrypted: true,
      ..connection("master@minecraft")
    })
    .unwrap();
  settings
    .save_connection(Connection {
      on: false,
      ..connection("master@off")
    })
    .unwrap();
  // Two commands of the client, so neither is in the other's file.
  assert!(settings.sharing().is_none());

  let plan = settings.using().unwrap();
  assert_eq!(plan.names, ["acme@pg", "master@minecraft"]);
  let binds = as_the_client_reads_it(Some(plan)).binds.unwrap();
  assert_eq!(binds["acme@pg"].entry().port, None);
  let minecraft = binds["master@minecraft"].entry();
  assert_eq!(minecraft.port, Some(25565));
  assert_eq!(minecraft.psk.as_deref(), Some("a: b #"));
}

#[test]
fn a_tunnel_is_used_once() {
  let mut settings = connected();
  settings.save_connection(connection("acme@pg")).unwrap();
  let renamed = Connection {
    title: " Orders ".into(),
    port: Some(0),
    secret: Some(String::new()),
    ..connection("acme@pg")
  };
  settings.save_connection(renamed).unwrap();
  let [kept] = settings.connections.as_slice() else {
    panic!("{:?}", settings.connections);
  };
  assert_eq!((kept.title.as_str(), kept.port), ("Orders", None));
  assert_eq!(kept.secret, None);
}

#[test]
fn a_connection_the_client_would_refuse_is_refused_here() {
  let nameless = Connection {
    title: " ".into(),
    ..connection("acme@pg")
  };
  let expanding = Connection {
    secret: Some("${HOME}".into()),
    ..connection("acme@pg")
  };
  for (wrong, why) in [
    (nameless, "title_missing"),
    (connection(""), "tunnel_missing"),
    (expanding, "secret_unusable"),
  ] {
    assert_eq!(connected().save_connection(wrong), Err(why.into()));
    assert!(has_a_sentence(why), "{why}");
  }
}

/// The first try of this app kept no connections.
#[test]
fn a_file_from_before_connections_is_read() {
  let dir = std::env::temp_dir().join(format!("aperio-desktop-old-{}", std::process::id()));
  std::fs::create_dir_all(&dir).unwrap();
  let file = dir.join("settings.json");
  std::fs::write(&file, r#"{ "server": null, "services": [] }"#).unwrap();
  assert_eq!(Settings::read(&file), Settings::default());
  assert!(file.exists());
  std::fs::remove_dir_all(&dir).unwrap();
}
