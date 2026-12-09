//! The module's own decisions, without a host: which outcomes are retried and
//! how often, what a new webhook must look like, who it fires for, and that
//! the log's keys sort the way its listing reads.

use super::*;
use std::cell::RefCell;

fn create(name: &str, url: &str, secret: Option<&str>, format: Option<&str>) -> CreateRequest {
  CreateRequest {
    name: name.to_string(),
    url: url.to_string(),
    events: vec![" client_connected ".to_string(), String::new()],
    secret: secret.map(str::to_string),
    format: format.map(str::to_string),
  }
}

#[test]
fn retryable_outcomes_are_transport_errors_5xx_and_429() {
  assert!(retryable(&Err("connection refused".to_string())));
  assert!(retryable(&Ok(500)));
  assert!(retryable(&Ok(503)));
  assert!(retryable(&Ok(429)));
  assert!(!retryable(&Ok(200)));
  assert!(!retryable(&Ok(404)));
  assert!(!retryable(&Ok(401)));
}

#[test]
fn attempts_follow_the_schedule_and_stop_at_success_or_a_permanent_refusal() {
  let schedule = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(25),
  ];
  let slept = RefCell::new(Vec::new());
  let answers = RefCell::new(vec![Ok(503), Err("reset".to_string()), Ok(204)]);
  let (n, outcome) = run_attempts(
    &schedule,
    |d| {
      slept.borrow_mut().push(d);
      true
    },
    || answers.borrow_mut().remove(0),
  );
  assert_eq!((n, outcome), (3, Ok(204)));
  assert_eq!(
    *slept.borrow(),
    vec![Duration::from_secs(1), Duration::from_secs(5)]
  );

  let (n, outcome) = run_attempts(&schedule, |_| true, || Ok(404));
  assert_eq!((n, outcome), (1, Ok(404)), "a 4xx is not retried");

  let (n, _) = run_attempts(&schedule, |_| true, || Ok(500));
  assert_eq!(n, 4, "the first attempt plus one per schedule entry");
  let (n, _) = run_attempts(&[], |_| true, || Ok(500));
  assert_eq!(n, 1, "an empty schedule means no retries");
  let (n, _) = run_attempts(&schedule, |_| false, || Ok(500));
  assert_eq!(n, 1, "a stopping module makes no further attempt");
}

#[test]
fn stopping_wakes_a_sleeping_retry_and_joins_it() {
  let workers = Arc::new(Workers::default());
  let w = workers.clone();
  let started = std::time::Instant::now();
  workers.spawn(move || {
    assert!(!w.sleep(Duration::from_secs(60)));
  });
  workers.stop_and_join();
  assert!(started.elapsed() < Duration::from_secs(10));
  assert!(!workers.sleep(Duration::from_secs(60)), "stays stopped");
}

#[test]
fn a_new_webhook_is_validated_and_belongs_to_the_callers_org() {
  let hook = validate(
    create(" ops ", " https://example.com/h ", None, Some("SLACK")),
    Some("acme".to_string()),
  )
  .unwrap();
  assert_eq!(hook.name, "ops");
  assert_eq!(hook.url, "https://example.com/h");
  assert_eq!(hook.events, vec!["client_connected"]);
  assert_eq!(hook.format, WebhookFormat::Slack);
  assert_eq!(hook.org_id.as_deref(), Some("acme"));
  assert!(hook.enabled);

  for (bad, why) in [
    (create("", "https://x", None, None), "name"),
    (create(&"n".repeat(65), "https://x", None, None), "name"),
    (create("n", "ftp://x", None, None), "http(s)"),
    (create("n", "https://x", Some("short"), None), "secret"),
    (
      create("n", "https://x", Some(&"s".repeat(129)), None),
      "secret",
    ),
    (create("n", "https://x", None, Some("telegram")), "format"),
  ] {
    let err = validate(bad, None).unwrap_err();
    assert!(err.contains(why), "{err}");
  }
}

#[test]
fn a_webhook_fires_for_its_events_or_all_of_them() {
  let mut hook = validate(create("n", "https://x", None, None), None).unwrap();
  assert!(hook.subscribes_to("client_connected"));
  assert!(!hook.subscribes_to("client_disconnected"));
  hook.events = vec!["*".to_string()];
  assert!(hook.subscribes_to("client_disconnected"));
  hook.events.clear();
  assert!(hook.subscribes_to("anything"));
}

#[test]
fn delivery_keys_sort_by_time_and_rows_without_new_fields_still_read() {
  assert!(delivery_key(999, "z") < delivery_key(1000, "a"));
  let legacy: Webhook = serde_json::from_str(
    r#"{"id":"1","name":"old","url":"http://x","events":[],"enabled":true,"created_at":0}"#,
  )
  .unwrap();
  assert_eq!(legacy.format, WebhookFormat::Generic);
  assert!(legacy.secret.is_none() && legacy.org_id.is_none());
}
