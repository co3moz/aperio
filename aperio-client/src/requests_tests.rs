//! What is kept of a request, for how long, and that an answer finds the
//! request it is to.

use super::*;

fn asked<'a>(uri: &'a str, headers: &'a [(String, String)]) -> Asked<'a> {
  Asked {
    service: "shop",
    method: "GET",
    uri,
    headers,
  }
}

fn headers(of: &[(&str, &str)]) -> Vec<(String, String)> {
  of.iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

#[test]
fn a_request_is_answered_once() {
  let mut recent = Recent::default();
  let one = recent.begin(&asked("/a?b=1", &[]));
  let two = recent.begin(&asked("/b", &[]));
  recent.answer(two, 200, 7);
  recent.answer(two, 500, 9);
  let kept: Vec<_> = recent
    .kept
    .iter()
    .map(|r| (r.id, r.path.as_str(), r.status, r.took))
    .collect();
  assert_eq!(
    kept,
    [(one, "/a?b=1", None, None), (two, "/b", Some(200), Some(7))]
  );
}

#[test]
fn old_ones_make_room_and_their_answers_go_nowhere() {
  let mut recent = Recent::default();
  let first = recent.begin(&asked("/first", &[]));
  for _ in 0..KEPT {
    recent.begin(&asked("/", &[]));
  }
  assert_eq!(recent.kept.len(), KEPT);
  recent.answer(first, 200, 1);
  assert!(recent.kept.iter().all(|r| r.status.is_none()));
  let last = recent.next - 1;
  recent.answer(last, 404, 1);
  assert_eq!(recent.kept.back().unwrap().status, Some(404));
  // Nobody asked this one.
  recent.answer(last + 1, 200, 1);
}

#[test]
fn an_endless_path_is_cut() {
  let mut recent = Recent::default();
  recent.begin(&asked(&"ş".repeat(5000), &[]));
  assert_eq!(recent.kept[0].path.chars().count(), LONGEST_PATH);
}

#[test]
fn the_visitor_is_who_the_outermost_proxy_says() {
  let who = |of: &[(&str, &str)]| visitor(&headers(of));
  assert_eq!(who(&[]), None);
  assert_eq!(who(&[("x-real-ip", " ")]), None);
  assert_eq!(
    who(&[
      ("X-Forwarded-For", "203.0.113.7, 10.0.0.1"),
      ("x-real-ip", "10.0.0.1")
    ]),
    Some("203.0.113.7".into())
  );
  assert_eq!(
    who(&[
      ("x-forwarded-for", "172.64.0.1"),
      ("CF-Connecting-IP", "203.0.113.7")
    ]),
    Some("203.0.113.7".into())
  );
}

/// One test for what is process-wide, so that no other sees it half done.
#[tokio::test]
async fn only_a_client_that_is_asked_keeps_any() {
  let before = asked("/unwanted", &[]).keep();
  assert!(before.0.is_none());
  watch(before, async { answered(200) }).await;
  // Outside of any request it is about none.
  answered(500);

  keep();
  let kept = asked("/wanted", &[]).keep();
  watch(kept, async {
    tokio::task::yield_now().await;
    answered(204);
  })
  .await;
  let found = recent().into_iter().find(|r| r.path == "/wanted").unwrap();
  assert_eq!((found.status, found.service.as_str()), (Some(204), "shop"));
  assert!(found.took.is_some() && found.at > 0);
}
