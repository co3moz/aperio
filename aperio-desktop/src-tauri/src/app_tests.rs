//! What the server hands out and is kept.

use super::*;
use crate::settings::Public;
use crate::settings::tests::{connected, offer};

#[test]
fn a_place_is_filled_once() {
  let mut place = None;
  assert!(fill(&mut place, &1));
  assert!(!fill(&mut place, &2));
  assert_eq!(place, Some(1));
}

#[test]
fn an_open_port_is_kept_until_it_is_closed() {
  let mut account = connected();
  let mut game = offer("Game", "localhost:25565");
  game.public = Some(Public::default());
  let id = account.save_offer(game).unwrap();
  let opened = PortNews::Opened {
    offer: id.clone(),
    port: 20000,
  };
  keep_port(&mut account, &opened);
  keep_port(&mut account, &opened);
  assert_eq!(account.open_ports, std::slice::from_ref(&id));
  // The same one tomorrow.
  let public = account.offers[0].public.clone().unwrap();
  assert_eq!(public.port, Some(20000));

  // Deleted, and still to be closed.
  account.offers.clear();
  assert_eq!(account.open_ports, std::slice::from_ref(&id));
  keep_port(&mut account, &PortNews::Closed { offer: id });
  assert!(account.open_ports.is_empty());
}
