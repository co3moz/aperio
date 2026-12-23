//! How the client's events turn into what a card shows.

use super::*;

fn board(lines: &[&str]) -> Board {
  let mut board = Board::connecting(["shop".to_string()].into_iter());
  for line in lines {
    board.take(line);
  }
  board
}

const REFUSED: &str =
  r#"{"event":"refused","services":["shop"],"reason":"token","message":"HTTP 401"}"#;

#[test]
fn a_service_comes_up_and_goes_down() {
  let up = r#"{"event":"up","service":"shop"}"#;
  assert_eq!(board(&[up]).services["shop"], Status::Up);
  let down = r#"{"event":"down","service":"shop"}"#;
  assert_eq!(board(&[up, down]).services["shop"], Status::Connecting);
}

#[test]
fn a_problem_stays_until_the_service_is_up() {
  let again = r#"{"event":"connecting","services":["shop"],"server":"wss://x"}"#;
  let problem = Status::Problem {
    reason: "token".into(),
    message: "HTTP 401".into(),
  };
  assert_eq!(board(&[REFUSED, again]).services["shop"], problem);
  let up = r#"{"event":"up","service":"shop"}"#;
  assert_eq!(board(&[REFUSED, again, up]).services["shop"], Status::Up);
}

#[test]
fn a_service_taken_out_of_the_configuration_is_forgotten() {
  let configured =
    r#"{"event":"configured","version":"0.14.5","services":[{"name":"blog","hostnames":[]}]}"#;
  let board = board(&[REFUSED, configured]);
  assert_eq!(board.services.keys().collect::<Vec<_>>(), ["blog"]);
}

#[test]
fn an_address_is_only_taken_for_one_service() {
  let mut board = Board::default();
  let one = r#"{"event":"hostname_assigned","services":["shop"],"hostname":"a1.example.com"}"#;
  assert_eq!(
    board.take(one),
    Some(Learned::Address {
      service: "shop".into(),
      hostname: "a1.example.com".into()
    })
  );
  let two = r#"{"event":"hostname_assigned","services":["a","b"],"hostname":"a1.example.com"}"#;
  assert_eq!(board.take(two), None);
}

#[test]
fn a_later_client_may_say_things_this_app_does_not_know() {
  let before = board(&[]);
  assert_eq!(board(&["not json", "{}", r#"{"event":"danced"}"#]), before);
}

#[test]
fn a_client_that_ended_is_shown_on_every_card() {
  let mut board = board(&[]);
  board.all_down("client_ended", "no such thing");
  assert!(
    matches!(&board.services["shop"], Status::Problem { reason, .. } if reason == "client_ended")
  );
}
