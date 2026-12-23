//! What somebody can type in the window, and what is kept of it.

use super::*;
use serde_json::json;

pub fn service(title: &str) -> Service {
  Service {
    id: String::new(),
    title: title.into(),
    source: Source::Port { port: 3000 },
    hostname: None,
    assigned: false,
    visitors: Visitors::Members,
    settings: Map::new(),
    on: true,
  }
}

pub fn offer(title: &str, target: &str) -> Offer {
  Offer {
    id: String::new(),
    title: title.into(),
    target: target.into(),
    protocol: Protocol::Tcp,
    encrypted: false,
    secret: None,
    public: None,
    settings: Map::new(),
    on: true,
  }
}

pub fn connection(tunnel: &str) -> Connection {
  Connection {
    tunnel: tunnel.into(),
    title: "Database".into(),
    port: None,
    encrypted: false,
    secret: None,
    settings: Map::new(),
    on: true,
  }
}

pub fn server(url: &str) -> Server {
  Server {
    url: url.into(),
    token: "secret".into(),
    proxy: None,
  }
}

pub fn connected() -> Account {
  Account::new("home".into(), server("https://aperio.example.com"))
}

pub fn map(value: serde_json::Value) -> Map<String, Value> {
  value.as_object().cloned().unwrap()
}

/// What the window says for a word it is given. Asked from here because this is
/// the side a new word is added on.
fn has_a_sentence(word: &str) -> bool {
  include_str!("../../src/reasons.ts").contains(&format!("  {word}: '"))
}

#[test]
fn every_title_gets_an_id_of_its_own_and_keeps_it() {
  let mut settings = connected();
  let mut save = |s: Service| settings.save_service(s).unwrap();
  assert_eq!(save(service("My Shop!")), "my_shop");
  assert_eq!(save(service("my shop")), "my_shop_2");
  assert_eq!(save(service("写真")), "unnamed");
  let long = save(service(&"a".repeat(200)));
  aperio_config::validate_name("service", &long).unwrap();

  let renamed = Service {
    title: "Another name".into(),
    ..settings.services[0].clone()
  };
  assert_eq!(settings.save_service(renamed).unwrap(), "my_shop");
  assert_eq!(settings.services.len(), 4);
  assert_eq!(settings.services[0].title, "Another name");
}

#[test]
fn a_service_the_client_would_refuse_is_refused_here() {
  let password = |user: &str, password: &str| Visitors::Password {
    user: user.into(),
    password: password.into(),
  };
  let from = |source: Source| Service {
    source,
    ..service("a")
  };
  let gate = |visitors: Visitors| Service {
    visitors,
    ..service("a")
  };
  let at = |hostname: &str| Service {
    hostname: Some(hostname.into()),
    ..service("a")
  };
  let folder = Source::Folder {
    path: "/no/such/folder".into(),
  };
  let address = Source::Address {
    url: "the printer".into(),
  };
  let twice = Service {
    settings: map(json!({ "cache": { "enabled": true }, "target": 3000 })),
    ..service("a")
  };
  for (wrong, why) in [
    (service("  "), "title_missing"),
    (from(Source::Port { port: 0 }), "port_missing"),
    (from(folder), "folder_missing"),
    (from(address), "target_unusable"),
    (gate(password("", "x")), "password_missing"),
    (gate(password("a:b", "x")), "password_unusable"),
    (gate(password("a", "${HOME}")), "password_unusable"),
    (at("*.example.com"), "address_unusable"),
    (at("my photos"), "address_unusable"),
    (at("a.example.com, my photos"), "address_unusable"),
    (twice, "settings_twice"),
  ] {
    let said = connected().save_service(wrong.clone()).unwrap_err();
    assert_eq!(said.0, why, "{wrong:?}");
    assert!(has_a_sentence(why), "{why}");
  }
}

#[test]
fn addresses_are_found_in_what_was_pasted() {
  let mut settings = connected();
  for (pasted, kept) in [
    ("https://Blog.Example.com/", Some("blog.example.com")),
    (
      "a.example.com,https://b.example.com:8443/x\n, a.example.com",
      Some("a.example.com, b.example.com"),
    ),
    ("*", Some("*")),
    (" , ", None),
  ] {
    let at = Service {
      hostname: Some(pasted.into()),
      ..service("a")
    };
    settings.save_service(at).unwrap();
    let last = settings.services.last().unwrap();
    assert_eq!(last.hostname.as_deref(), kept, "{pasted}");
  }
}

#[test]
fn an_address_the_server_gave_is_so_until_another_is_written() {
  let mut settings = connected();
  settings.save_service(service("Shop")).unwrap();
  settings.services[0].hostname = Some("a1.example.com".into());
  settings.services[0].assigned = true;
  let mut again = settings.services[0].clone();
  again.title = "The Shop".into();
  // The page hands back what it was given, and is not asked about this.
  again.assigned = false;
  settings.save_service(again.clone()).unwrap();
  assert!(settings.services[0].assigned);
  again.hostname = Some("shop.example.com".into());
  settings.save_service(again).unwrap();
  assert!(!settings.services[0].assigned);
}

#[test]
fn what_is_offered_has_a_name_no_other_computer_has() {
  let mut settings = connected();
  let id = settings
    .save_offer(offer("Minecraft", "localhost:25565"))
    .unwrap();
  aperio_config::validate_tunnel_name(&id).unwrap();
  let other = connected().save_offer(offer("Minecraft", "localhost:25565"));
  assert!(
    id.starts_with("minecraft_") && Ok(&id) != other.as_ref(),
    "{id}"
  );

  let renamed = Offer {
    title: "The game".into(),
    ..settings.offers[0].clone()
  };
  assert_eq!(settings.save_offer(renamed), Ok(id));
  assert_eq!(settings.offers.len(), 1);
}

#[test]
fn only_what_the_client_encrypts_is_encrypted() {
  let mut settings = connected();
  let locked = |protocol: Protocol, target: &str| Offer {
    protocol,
    encrypted: true,
    secret: Some("s".into()),
    ..offer("a", target)
  };
  settings
    .save_offer(locked(Protocol::Tcp, "localhost:1"))
    .unwrap();
  settings
    .save_offer(locked(Protocol::Both, "localhost:2"))
    .unwrap();
  let kept: Vec<_> = settings
    .offers
    .iter()
    .map(|o| (o.encrypted, o.secret.is_some()))
    .collect();
  assert_eq!(kept, [(true, true), (false, false)]);
}

#[test]
fn an_offer_the_client_would_refuse_is_refused_here() {
  let mut settings = connected();
  settings
    .save_offer(offer("The game", "localhost:1"))
    .unwrap();
  let udp = Offer {
    protocol: Protocol::Udp,
    ..offer("a", "localhost:1")
  };
  assert!(settings.clone().save_offer(udp).is_ok());
  let expanding = Offer {
    encrypted: true,
    secret: Some("${HOME}".into()),
    ..offer("a", "localhost:2")
  };
  for (wrong, why) in [
    (offer(" ", "localhost:2"), "title_missing"),
    (offer("a", "localhost"), "port_missing"),
    (offer("a", "localhost:0"), "port_missing"),
    (offer("a", ":25565"), "port_missing"),
    (offer("a", "http://localhost:80"), "port_missing"),
    (offer("a", "localhost:1"), "offered_already"),
    (expanding, "secret_unusable"),
  ] {
    let said = settings.clone().save_offer(wrong.clone()).unwrap_err();
    assert_eq!(said.0, why, "{wrong:?}");
    assert!(has_a_sentence(why), "{why}");
  }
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
    assert_eq!(connected().save_connection(wrong), Err(refused(why)));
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
  for (wrong, why) in [
    (" ", "server_missing"),
    ("ftp://example.com", "server_unusable"),
    ("my server", "server_unusable"),
  ] {
    assert_eq!(server_url(wrong), Err(refused(why)));
  }
}

fn temp(name: &str) -> PathBuf {
  std::env::temp_dir().join(format!("aperio-desktop-{name}-{}", std::process::id()))
}

#[test]
fn a_file_that_makes_no_sense_is_moved_aside_not_lost() {
  let dir = temp("broken");
  let file = dir.join("settings.json");
  assert_eq!(Settings::read(&file), Settings::default());
  let mut settings = Settings::default();
  let id = settings.sign_in(server("https://aperio.example.com"));
  let account = settings.account_mut(&id).unwrap();
  account.save_service(service("Shop")).unwrap();
  settings.notifications = false;
  settings.language = Some("tr".into());
  settings.write(&file).unwrap();
  assert_eq!(Settings::read(&file), settings);

  std::fs::write(&file, "{ \"accounts\": ").unwrap();
  assert_eq!(Settings::read(&file), Settings::default());
  assert_eq!(
    std::fs::read_to_string(dir.join("settings.broken.json")).unwrap(),
    "{ \"accounts\": "
  );
  std::fs::remove_dir_all(&dir).unwrap();
}

/// The first tries of this app were signed in to one server, or to none.
#[test]
fn a_file_of_one_server_is_read() {
  let dir = temp("old");
  std::fs::create_dir_all(&dir).unwrap();
  let file = dir.join("settings.json");
  let old = json!({
    "server": { "url": "https://aperio.example.com", "token": "t" },
    "services": [{
      "id": "shop", "title": "Shop", "source": { "kind": "port", "port": 3000 },
      "hostname": "a1.example.com", "visitors": { "who": "members" }, "on": true
    }]
  });
  std::fs::write(&file, old.to_string()).unwrap();
  let settings = Settings::read(&file);
  let [account] = settings.accounts.as_slice() else {
    panic!("{settings:?}");
  };
  assert_eq!(account.id, "aperio_example_com");
  assert_eq!(account.server.token, "t");
  assert_eq!(account.services[0].title, "Shop");
  assert!(settings.notifications);
  assert_eq!(settings.language, None);

  std::fs::write(&file, r#"{ "server": null, "services": [] }"#).unwrap();
  assert_eq!(Settings::read(&file), Settings::default());
  assert!(file.exists());
  std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_server_is_signed_in_to_once() {
  let mut settings = Settings::default();
  let one = settings.sign_in(server("https://aperio.example.com"));
  let other = settings.sign_in(server("https://aperio.example.com:8443"));
  assert_eq!(
    [one.as_str(), &other],
    ["aperio_example_com", "aperio_example_com_8443"]
  );
  let account = settings.account_mut(&one).unwrap();
  account.save_service(service("Shop")).unwrap();

  // Another token, and all that was set up stays.
  let again = Server {
    token: "new".into(),
    proxy: Some("proxy.example.com:3128".into()),
    ..server("https://aperio.example.com")
  };
  assert_eq!(settings.sign_in(again.clone()), one);
  assert_eq!(settings.accounts.len(), 2);
  let account = settings.account(&one).unwrap();
  assert_eq!((&account.server, account.services.len()), (&again, 1));
  assert_eq!(
    settings.account_mut("gone").unwrap_err().0,
    "server_missing"
  );
}

#[test]
fn a_public_port_is_for_something_the_server_can_read() {
  let mut account = connected();
  let public = |port, host: &str| Offer {
    public: Some(Public {
      port,
      host: Some(host.into()),
    }),
    ..offer("game", "localhost:25565")
  };
  let id = account
    .save_offer(public(Some(0), " https://play.example.com:1/ "))
    .unwrap();
  let kept = account.offers[0].public.clone().unwrap();
  assert_eq!(
    (kept.port, kept.host.as_deref()),
    (None, Some("play.example.com"))
  );
  let on = |account: &Account| account.public_offers().count();
  assert_eq!(on(&account), 1);
  account.offers[0].on = false;
  assert_eq!(on(&account), 0);

  let locked = Offer {
    id,
    encrypted: true,
    ..public(None, "")
  };
  assert_eq!(account.save_offer(locked), Err(refused("expose_encrypted")));
}

#[test]
fn the_page_for_what_is_not_found_is_beside_the_files() {
  let dir = temp("page");
  std::fs::create_dir_all(&dir).unwrap();
  let site = Service {
    source: Source::Folder {
      path: dir.to_string_lossy().into_owned(),
    },
    settings: map(json!({ "serve_404": "gone.html" })),
    ..service("Site")
  };
  let mut account = connected();
  let said = account.save_service(site.clone()).unwrap_err();
  assert_eq!(said, refused("page_missing"));
  assert!(has_a_sentence("page_missing"));
  std::fs::write(dir.join("gone.html"), "gone").unwrap();
  account.save_service(site).unwrap();
  // It is no reason to take the site down later.
  std::fs::remove_file(dir.join("gone.html")).unwrap();
  let yaml = account.sharing().unwrap().yaml;
  let page = dir.join("gone.html").to_string_lossy().into_owned();
  assert!(yaml.contains(&page), "{yaml}");
  std::fs::remove_dir_all(&dir).unwrap();
}
