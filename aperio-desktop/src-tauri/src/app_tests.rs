//! What is on and has nothing behind it.

use super::*;
use crate::settings::tests::{connected, offer, service};

#[test]
fn what_is_shared_without_its_program_is_asleep() {
  let mut settings = connected();
  let at = |port: u16| Service {
    source: Source::Port { port },
    ..service("a")
  };
  let printer = Source::Address {
    url: "http://192.168.1.20".into(),
  };
  for one in [
    at(1),
    at(2),
    Service { on: false, ..at(2) },
    Service {
      source: printer,
      ..at(0)
    },
  ] {
    settings.save_service(one).unwrap();
  }
  let game = |target: &str, protocol: Protocol| Offer {
    protocol,
    ..offer("game", target)
  };
  let mut offers = Vec::new();
  for one in [
    game("localhost:1", Protocol::Tcp),
    game("localhost:1", Protocol::Udp),
    game("127.0.0.1:3", Protocol::Udp),
    game("127.0.0.1:3", Protocol::Both),
    game("192.168.1.20:3", Protocol::Tcp),
  ] {
    offers.push(settings.save_offer(one).unwrap());
  }
  let listening = Listening::at(&[(1, false), (3, true)]);
  let expected: BTreeSet<String> = ["a_2".to_string(), offers[1].clone()].into();
  assert_eq!(asleep(&settings, &listening), expected);
}

#[test]
fn a_place_is_filled_once() {
  let mut place = None;
  assert!(fill(&mut place, &1));
  assert!(!fill(&mut place, &2));
  assert_eq!(place, Some(1));
}
