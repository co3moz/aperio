//! The wire shape of a delivery: the signature's inputs, format parsing, and
//! each chat service's card (title, colour by the event's nature, fields).

use super::*;

#[test]
fn the_signature_is_stable_and_key_dependent() {
  let body = r#"{"event":"token_created","data":{}}"#;
  let sig = sign_payload("super-secret-key!", 1_700_000_000, body);
  assert_eq!(sig, sign_payload("super-secret-key!", 1_700_000_000, body));
  assert_eq!(sig.len(), 64);
  assert_ne!(sig, sign_payload("other-secret-key!", 1_700_000_000, body));
  assert_ne!(sig, sign_payload("super-secret-key!", 1_700_000_001, body));
  assert_ne!(sig, sign_payload("super-secret-key!", 1_700_000_000, "{}"));
}

#[test]
fn formats_parse_case_and_space_insensitively() {
  assert_eq!(WebhookFormat::parse("slack"), Some(WebhookFormat::Slack));
  assert_eq!(WebhookFormat::parse(" TEAMS "), Some(WebhookFormat::Teams));
  assert_eq!(WebhookFormat::parse(""), Some(WebhookFormat::Generic));
  assert_eq!(WebhookFormat::parse("telegram"), None);
}

#[test]
fn an_empty_value_is_never_a_blank_card_field() {
  let data = serde_json::json!({"reason": ""});
  let discord: serde_json::Value = serde_json::from_str(&render_payload(
    WebhookFormat::Discord,
    "client_connected",
    "t",
    &data,
  ))
  .unwrap();
  assert_eq!(discord["embeds"][0]["fields"][0]["value"], "-");
}

#[test]
fn every_format_renders_its_card() {
  let data = serde_json::json!({"client_id": "abc", "ip": "10.0.0.1"});
  let ts = "2026-01-01T00:00:00+00:00";

  let generic: serde_json::Value = serde_json::from_str(&render_payload(
    WebhookFormat::Generic,
    "client_connected",
    ts,
    &data,
  ))
  .unwrap();
  assert_eq!(generic["event"], "client_connected");
  assert_eq!(generic["data"]["client_id"], "abc");

  let slack: serde_json::Value = serde_json::from_str(&render_payload(
    WebhookFormat::Slack,
    "client_connected",
    ts,
    &data,
  ))
  .unwrap();
  let att = &slack["attachments"][0];
  assert_eq!(att["title"], "Client connected");
  assert_eq!(att["color"], "#2ecc71"); // green for a "connected" event
  let sfields = att["fields"].as_array().unwrap();
  assert_eq!(sfields.len(), 2);
  assert!(
    sfields
      .iter()
      .any(|f| f["title"] == "client_id" && f["value"] == "abc"),
    "got: {sfields:?}"
  );

  let discord: serde_json::Value = serde_json::from_str(&render_payload(
    WebhookFormat::Discord,
    "client_connected",
    ts,
    &data,
  ))
  .unwrap();
  // A rich embed: title from the event, colour by nature, one field per datum.
  let embed = &discord["embeds"][0];
  assert_eq!(embed["title"], "Client connected");
  assert_eq!(embed["color"], 0x2ecc71); // green for a "connected" event
  assert_eq!(embed["timestamp"], ts);
  let fields = embed["fields"].as_array().unwrap();
  assert_eq!(fields.len(), 2);
  let ip = fields
    .iter()
    .find(|f| f["name"] == "ip")
    .expect("ip field present");
  assert_eq!(ip["value"], "10.0.0.1");
  // A failure event gets the red colour instead.
  let down: serde_json::Value = serde_json::from_str(&render_payload(
    WebhookFormat::Discord,
    "client_disconnected",
    ts,
    &data,
  ))
  .unwrap();
  assert_eq!(down["embeds"][0]["color"], 0xe74c3c);

  let teams: serde_json::Value = serde_json::from_str(&render_payload(
    WebhookFormat::Teams,
    "client_connected",
    ts,
    &data,
  ))
  .unwrap();
  assert_eq!(teams["@type"], "MessageCard");
  assert_eq!(teams["title"], "Client connected");
  assert_eq!(teams["themeColor"], "2ecc71"); // green, no longer a fixed colour
  let facts = teams["sections"][0]["facts"].as_array().unwrap();
  assert_eq!(facts.len(), 2);
  assert_eq!(facts[0]["name"], "client_id");
  assert_eq!(facts[0]["value"], "abc");
}
