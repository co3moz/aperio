//! What the window writes has to be a configuration the client takes, and mean
//! there what it means here.

use super::super::tests::{connected, connection, map, offer, service};
use super::*;

/// The configuration as the client itself reads it.
fn as_the_client_reads_it(plan: Option<Plan>) -> aperio_config::FileConfig {
  let yaml = plan.expect("something to run").yaml;
  let doc = aperio_config::layers::parse_document(&yaml).unwrap();
  aperio_config::layers::check_document(&doc, "aperio.yaml").unwrap();
  serde_yaml::from_str(&yaml).unwrap()
}

#[test]
fn the_client_reads_every_kind_of_service() {
  let folder = std::env::temp_dir();
  let mut settings = connected();
  let mut save = |s: Service| settings.save_service(s).unwrap();
  save(service("Shop"));
  save(Service {
    source: Source::Folder {
      path: folder.to_string_lossy().into_owned(),
    },
    visitors: Visitors::Password {
      user: "aile".into(),
      password: "a: b #\"'".into(),
    },
    ..service("Tatil Fotoğrafları")
  });
  save(Service {
    source: Source::Address {
      url: "http://192.168.1.20:8080".into(),
    },
    hostname: Some("blog.example.com, www.example.com".into()),
    visitors: Visitors::Everyone,
    ..service("Blog")
  });

  let config = as_the_client_reads_it(settings.sharing());
  let services = config.services.unwrap();
  let names: Vec<_> = services.keys().map(String::as_str).collect();
  assert_eq!(names, ["shop", "tatil_fotograflari", "blog"]);
  let shop = &services["shop"];
  assert_eq!(shop.target.as_deref(), Some("http://localhost:3000"));
  let blog = &services["blog"];
  assert_eq!(blog.target.as_deref(), Some("http://192.168.1.20:8080"));
  assert_eq!(blog.policy.access, Some(aperio_config::Access::Public));
  for (name, entry) in &services {
    aperio_config::validate_name("service", name).unwrap();
    let access = entry.policy.access.as_ref().unwrap();
    aperio_config::validate_auth_setting(&access.auth_setting()).unwrap();
  }
  let yaml = settings.sharing().unwrap().yaml;
  assert!(yaml.contains("- blog.example.com"), "{yaml}");
  assert!(yaml.contains("a: b #"), "{yaml}");
}

/// A connection of its own is only what an address from the server costs.
#[test]
fn a_service_with_its_own_address_is_connected_as_the_client_likes() {
  let mut settings = connected();
  settings.save_service(service("Given")).unwrap();
  let own = Service {
    hostname: Some("shop.example.com".into()),
    ..service("Own")
  };
  settings.save_service(own).unwrap();
  let services = as_the_client_reads_it(settings.sharing()).services.unwrap();
  assert_eq!(services["given"].policy.multiplex, Some(false));
  assert_eq!(services["own"].policy.multiplex, None);
  assert!(services["own"].policy.connections.is_none());

  // The one the server gave stays as it was connected.
  settings.services[0].hostname = Some("a1.example.com".into());
  settings.services[0].assigned = true;
  let services = as_the_client_reads_it(settings.sharing()).services.unwrap();
  assert_eq!(services["given"].policy.multiplex, Some(false));
}

#[test]
fn the_other_settings_of_a_service_are_in_its_entry_in_their_order() {
  let mut settings = connected();
  let cached = Service {
    settings: map(json!({
      "limits": { "concurrent_requests": 1000, "response_body": "500MB" },
      "cache": {
        "enabled": true,
        "rules": { "/z/**": { "query": "ignore" }, "*": { "enabled": false }, "/a/**": {} }
      },
      "connections": 2
    })),
    ..service("Shop")
  };
  settings.save_service(cached).unwrap();
  let services = as_the_client_reads_it(settings.sharing()).services.unwrap();
  let policy = &services["shop"].policy;
  assert_eq!(
    policy.limits.as_ref().unwrap().concurrent_requests,
    Some(1000)
  );
  let rules = &policy.cache.as_ref().unwrap().rules;
  assert_eq!(rules.keys().collect::<Vec<_>>(), ["/z/**", "*", "/a/**"]);
  // Somebody who writes a number of connections means it.
  assert_eq!(policy.connections.as_ref().unwrap().max(), 2);
}

#[test]
fn what_is_off_or_would_not_start_is_not_in_the_configuration() {
  let mut settings = connected();
  settings.save_service(service("Shop")).unwrap();
  settings.save_service(service("Blog")).unwrap();
  settings.save_service(service("Photos")).unwrap();
  settings.services[0].on = false;
  // Deleted since.
  settings.services[2].source = Source::Folder {
    path: "/no/such/folder".into(),
  };
  assert_eq!(settings.sharing().unwrap().names, ["blog"]);
  settings.services[1].on = false;
  assert_eq!(settings.sharing(), None);
}

#[test]
fn a_proxy_is_the_way_to_the_server() {
  let mut settings = connected();
  settings.save_service(service("Shop")).unwrap();
  settings.server.proxy = Some("http://u:p@proxy.example.com:3128".into());
  let config = as_the_client_reads_it(settings.sharing());
  let proxy = config.server.unwrap();
  assert_eq!(
    serde_json::to_value(proxy).unwrap()["proxy"],
    "http://u:p@proxy.example.com:3128"
  );
}

#[test]
fn what_is_offered_is_a_tunnel_of_the_client() {
  let mut settings = connected();
  let id = settings
    .save_offer(offer("Database", "localhost:5432"))
    .unwrap();
  let game = Offer {
    protocol: Protocol::Both,
    ..offer("Oyun", "localhost:25565")
  };
  let game = settings.save_offer(game).unwrap();
  settings.offers[0].encrypted = true;
  settings.offers[0].secret = Some("a: b #".into());
  // A client each, so that neither is in the other's file.
  assert_eq!(settings.sharing(), None);

  let config = as_the_client_reads_it(settings.offering());
  let tunnels = config.tunnels.unwrap();
  let database = tunnels[&id].decl(&id);
  assert_eq!(database.target, "localhost:5432");
  assert_eq!(database.custom_name.as_deref(), Some("Database"));
  assert_eq!(
    (database.protocol.as_str(), database.encrypt),
    ("tcp", true)
  );
  assert_eq!(database.psk.as_deref(), Some("a: b #"));
  assert_eq!(tunnels[&game].decl(&game).protocol, "tcp/udp");
  let name = config.name.expect("the computer's name");
  aperio_config::validate_name("client", &name).unwrap();
}

#[test]
fn a_connection_is_a_bind_of_the_client() {
  let mut settings = connected();
  settings
    .save_connection(connection("master@minecraft"))
    .unwrap();
  settings
    .save_connection(Connection {
      port: Some(25565),
      secret: Some("a: b #".into()),
      encrypted: true,
      ..connection("acme@pg")
    })
    .unwrap();
  settings
    .save_connection(Connection {
      on: false,
      ..connection("master@off")
    })
    .unwrap();
  let plan = settings.using().unwrap();
  assert_eq!(plan.names, ["master@minecraft", "acme@pg"]);
  let binds = as_the_client_reads_it(Some(plan)).binds.unwrap();
  assert_eq!(binds["master@minecraft"].entry().port, None);
  let pg = binds["acme@pg"].entry();
  assert_eq!(pg.port, Some(25565));
  assert_eq!(pg.psk.as_deref(), Some("a: b #"));
}
