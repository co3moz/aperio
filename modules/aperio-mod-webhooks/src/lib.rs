//! Official Aperio dynamic module: `webhooks` (outbound event delivery).
//!
//! Delivers the server's events to the URLs operators subscribe, each in its
//! own organization: raw JSON or a Slack/Discord/Teams card, signed with an
//! optional HMAC secret, retried on 5xx, 429 and transport errors per
//! `webhooks.retry_schedule`, and every final outcome kept in a delivery log
//! that can be redelivered from.
//!
//! The requests themselves are the host's (`http_request`), which applies the
//! server's outbound policy at send time and never follows a redirect, so a
//! module cannot reach a destination the policy refuses. Definitions and the
//! delivery log live in the module's KV namespace (`w:<id>`, and
//! `d:<millis>:<id>` so the store's newest-first order is the log's).
//!
//! The API is under `/aperio/api/modules/webhooks`: `GET /`, `POST /`,
//! `DELETE /{id}`, `POST /{id}/test`, `GET /deliveries` and
//! `POST /deliveries/{id}/redeliver`.

use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aperio_config::server_settings::Webhooks;
use aperio_sdk::prelude::*;
use serde::{Deserialize, Serialize};

pub mod format;
pub use format::{WebhookFormat, render_payload, sign_payload};

const KV_NS: &str = "webhooks";
const HOOK_PREFIX: &str = "w:";
const DELIVERY_PREFIX: &str = "d:";
/// Delivery records kept, oldest dropped past this.
pub const DELIVERY_LOG_CAP: usize = 500;
/// Largest payload kept with a delivery record.
pub const DELIVERY_BODY_CAP: usize = 8 * 1024;
/// Event name of a test delivery: distinct from every real event, so a
/// receiver can ignore it and the log does not claim something happened.
pub const TEST_EVENT: &str = "webhook_test";

/// A webhook definition: which events to deliver to which URL.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Webhook {
  pub id: String,
  pub name: String,
  pub url: String,
  /// Subscribed event names; `["*"]` (or empty) = all events.
  pub events: Vec<String>,
  pub enabled: bool,
  pub created_at: u64,
  #[serde(default)]
  pub format: WebhookFormat,
  /// Optional HMAC signing secret; never returned by the list.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub secret: Option<String>,
  /// Owning organization (`None` = master); fires only for its events.
  #[serde(default)]
  pub org_id: Option<String>,
}

impl Webhook {
  pub fn subscribes_to(&self, event: &str) -> bool {
    self.events.is_empty() || self.events.iter().any(|e| e == "*" || e == event)
  }
}

/// Outcome of delivering one event to one webhook, all attempts included.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Delivery {
  pub id: String,
  pub webhook_id: String,
  pub webhook_name: String,
  #[serde(default)]
  pub org_id: Option<String>,
  pub event: String,
  /// RFC3339 time of the first attempt.
  pub timestamp: String,
  pub success: bool,
  /// HTTP status of the last attempt (`None` = it never completed).
  pub status: Option<u16>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub error: Option<String>,
  /// Attempts made (`0` = the outbound policy refused it).
  pub attempts: u32,
  pub duration_ms: u64,
  /// The payload sent, kept for redelivery (capped at [`DELIVERY_BODY_CAP`]).
  pub body: String,
  /// Unix seconds of the first attempt.
  pub created_at: u64,
}

/// The storage key of a delivery made at `created_ms`.
pub fn delivery_key(created_ms: u64, id: &str) -> String {
  format!("{DELIVERY_PREFIX}{created_ms:015}:{id}")
}

fn now_ms() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

fn now_rfc3339() -> String {
  chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

/// Whether an attempt is worth repeating: transport errors, 5xx and 429.
/// Other 4xx are permanent; a misconfigured receiver does not heal.
pub fn retryable(outcome: &Result<u16, String>) -> bool {
  match outcome {
    Ok(status) => *status >= 500 || *status == 429,
    Err(_) => true,
  }
}

fn delivered(outcome: &Result<u16, String>) -> bool {
  matches!(outcome, Ok(status) if (200..300).contains(status))
}

/// Makes the first attempt and then one per entry of `schedule`, waiting that
/// long first, until one delivers or fails for good, or `sleep` answers
/// `false` (the module is stopping). Returns how many were made and the last
/// outcome.
pub fn run_attempts(
  schedule: &[Duration],
  mut sleep: impl FnMut(Duration) -> bool,
  mut attempt: impl FnMut() -> Result<u16, String>,
) -> (u32, Result<u16, String>) {
  let mut attempts = 0;
  let mut outcome = Err("not attempted".to_string());
  for (i, delay) in std::iter::once(&Duration::ZERO)
    .chain(schedule.iter())
    .enumerate()
  {
    if i > 0 && !sleep(*delay) {
      break;
    }
    attempts += 1;
    outcome = attempt();
    if delivered(&outcome) || !retryable(&outcome) {
      break;
    }
  }
  (attempts, outcome)
}

/// The module's storage and delivery, over a host.
#[derive(Clone, Copy)]
struct Store {
  host: Host,
}

impl Store {
  fn hooks(&self) -> Vec<Webhook> {
    self
      .host
      .kv_list(KV_NS, HOOK_PREFIX, 5000)
      .into_iter()
      .filter_map(|r| serde_json::from_str(&r.value).ok())
      .collect()
  }

  fn hook(&self, id: &str) -> Option<Webhook> {
    self
      .host
      .kv_get(KV_NS, &format!("{HOOK_PREFIX}{id}"))
      .and_then(|v| serde_json::from_str(&v).ok())
  }

  fn deliveries(&self) -> Vec<(String, Delivery)> {
    self
      .host
      .kv_list(KV_NS, DELIVERY_PREFIX, DELIVERY_LOG_CAP as u32 * 2)
      .into_iter()
      .filter_map(|r| Some((r.key, serde_json::from_str(&r.value).ok()?)))
      .collect()
  }

  /// Keeps the newest `keep` deliveries; returns how many went.
  fn prune(&self, keep: usize) -> usize {
    let rows = self.host.kv_list(KV_NS, DELIVERY_PREFIX, 100_000);
    rows
      .iter()
      .skip(keep)
      .filter(|r| self.host.kv_delete(KV_NS, &r.key))
      .count()
  }

  /// Bookkeeping: a failed write is logged, not reported.
  fn record(&self, mut delivery: Delivery, created_ms: u64) {
    if delivery.body.len() > DELIVERY_BODY_CAP {
      let mut cut = DELIVERY_BODY_CAP;
      while !delivery.body.is_char_boundary(cut) {
        cut -= 1;
      }
      delivery.body.truncate(cut);
    }
    let key = delivery_key(created_ms, &delivery.id);
    match serde_json::to_string(&delivery) {
      Ok(json) if self.host.kv_put(KV_NS, &key, &json) => {}
      _ => self.host.warn(
        "webhooks",
        &format!("could not record the delivery of {}", delivery.event),
      ),
    }
    self.prune(DELIVERY_LOG_CAP);
    self
      .host
      .notify_changed(delivery.org_id.as_deref(), "deliveries");
  }

  /// One attempt: POSTs `body` to the hook, signed when it has a secret.
  fn send_once(&self, hook: &Webhook, body: &str) -> Result<u16, String> {
    let mut headers = vec![("content-type".to_string(), "application/json".to_string())];
    if let Some(secret) = &hook.secret {
      let ts = now_ms() / 1000;
      headers.push(("x-aperio-timestamp".to_string(), ts.to_string()));
      headers.push((
        "x-aperio-signature".to_string(),
        format!("sha256={}", sign_payload(secret, ts, body)),
      ));
    }
    self.host.http_request(&HttpRequest {
      method: "POST".to_string(),
      url: hook.url.clone(),
      headers,
      body: Some(body.to_string()),
      timeout_ms: 10_000,
      check_only: false,
    })
  }

  /// Delivers one payload with retries and records the outcome. The policy
  /// is checked first: a refusal is recorded without contacting anybody and
  /// is not retried.
  fn deliver(
    &self,
    hook: &Webhook,
    event: &str,
    body: String,
    schedule: &[Duration],
    sleep: impl FnMut(Duration) -> bool,
  ) -> Delivery {
    let started = std::time::Instant::now();
    let created_ms = now_ms();
    let timestamp = now_rfc3339();
    let (attempts, outcome) = match self.host.outbound_check(&hook.url) {
      Err(reason) => {
        self.host.warn(
          "webhooks",
          &format!(
            "Webhook '{}' delivery of event {event} refused by the outbound policy: {reason}",
            hook.name
          ),
        );
        (0, Err(reason))
      }
      Ok(()) => run_attempts(schedule, sleep, || self.send_once(hook, &body)),
    };
    let success = delivered(&outcome);
    if !success {
      self.host.warn(
        "webhooks",
        &format!(
          "Webhook '{}' delivery of event {event} gave up after {attempts} attempt(s)",
          hook.name
        ),
      );
    }
    let delivery = Delivery {
      id: uuid::Uuid::new_v4().to_string(),
      webhook_id: hook.id.clone(),
      webhook_name: hook.name.clone(),
      org_id: hook.org_id.clone(),
      event: event.to_string(),
      timestamp,
      success,
      status: outcome.as_ref().ok().copied(),
      error: outcome.err(),
      attempts,
      duration_ms: started.elapsed().as_millis() as u64,
      body,
      created_at: created_ms / 1000,
    };
    self.record(delivery.clone(), created_ms);
    delivery
  }
}

/// The module's delivery threads. They run code of this library, so the
/// library must not be unloaded under them: dropping the module stops their
/// retries and joins every one before `destroy` returns.
#[derive(Default)]
struct Workers {
  stopping: Mutex<bool>,
  wake: Condvar,
  handles: Mutex<Vec<JoinHandle<()>>>,
}

impl Workers {
  /// Waits `delay`, or less if the module stops; `false` when it is stopping.
  fn sleep(&self, delay: Duration) -> bool {
    let Ok(guard) = self.stopping.lock() else {
      return false;
    };
    match self
      .wake
      .wait_timeout_while(guard, delay, |stopping| !*stopping)
    {
      Ok((guard, _)) => !*guard,
      Err(_) => false,
    }
  }

  fn spawn(&self, work: impl FnOnce() + Send + 'static) {
    if let Ok(mut handles) = self.handles.lock() {
      handles.retain(|h| !h.is_finished());
      handles.push(std::thread::spawn(work));
    }
  }

  fn stop_and_join(&self) {
    if let Ok(mut stopping) = self.stopping.lock() {
      *stopping = true;
    }
    self.wake.notify_all();
    let handles = self
      .handles
      .lock()
      .map(|mut h| std::mem::take(&mut *h))
      .unwrap_or_default();
    for handle in handles {
      let _ = handle.join();
    }
  }
}

/// Payload for creating a webhook.
#[derive(Deserialize)]
struct CreateRequest {
  name: String,
  url: String,
  #[serde(default)]
  events: Vec<String>,
  #[serde(default)]
  secret: Option<String>,
  #[serde(default)]
  format: Option<String>,
}

/// A validated new webhook, or the 400 to answer with. The outbound policy
/// is checked by the caller.
fn validate(req: CreateRequest, org: Option<String>) -> Result<Webhook, String> {
  let name = req.name.trim().to_string();
  if name.is_empty() || name.len() > 64 {
    return Err("Webhook name must be 1-64 characters".to_string());
  }
  let url = req.url.trim().to_string();
  if !(url.starts_with("http://") || url.starts_with("https://")) {
    return Err("Webhook URL must be http(s)".to_string());
  }
  let secret = req
    .secret
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string);
  if secret
    .as_deref()
    .is_some_and(|s| s.len() < 16 || s.len() > 128)
  {
    return Err("Webhook signing secret must be 16-128 characters".to_string());
  }
  let Some(format) = WebhookFormat::parse(req.format.as_deref().unwrap_or("")) else {
    return Err("Webhook format must be generic, slack, discord, or teams".to_string());
  };
  Ok(Webhook {
    id: uuid::Uuid::new_v4().to_string(),
    name,
    url,
    events: req
      .events
      .iter()
      .map(|e| e.trim().to_string())
      .filter(|e| !e.is_empty())
      .collect(),
    enabled: true,
    created_at: now_ms() / 1000,
    format,
    secret,
    org_id: org,
  })
}

pub struct WebhooksModule {
  store: Store,
  retry: RwLock<Vec<Duration>>,
  workers: Arc<Workers>,
}

impl Drop for WebhooksModule {
  fn drop(&mut self) {
    self.workers.stop_and_join();
  }
}

impl WebhooksModule {
  /// Delivers in the background, on a thread of its own: retries sleep.
  fn deliver_in_background(&self, hook: Webhook, event: String, body: String) {
    let store = self.store;
    let schedule = self.schedule();
    let workers = self.workers.clone();
    self.workers.spawn(move || {
      store.deliver(&hook, &event, body, &schedule, |d| workers.sleep(d));
    });
  }

  fn schedule(&self) -> Vec<Duration> {
    self.retry.read().map(|g| g.clone()).unwrap_or_default()
  }

  fn list(&self, org: Option<&str>) -> ApiResponse {
    let rows: Vec<serde_json::Value> = self
      .store
      .hooks()
      .into_iter()
      .filter(|w| w.org_id.as_deref() == org)
      .map(|w| {
        serde_json::json!({
          "id": w.id,
          "name": w.name,
          "url": w.url,
          "events": w.events,
          "enabled": w.enabled,
          "created_at": w.created_at,
          "format": w.format.as_str(),
          "signed": w.secret.is_some(),
        })
      })
      .collect();
    ApiResponse::ok_json(&rows)
  }

  fn create(&self, req: &ApiRequest) -> ApiResponse {
    let payload: CreateRequest = match serde_json::from_str(req.body.as_deref().unwrap_or("")) {
      Ok(p) => p,
      Err(e) => return ApiResponse::bad_request(format!("invalid webhook: {e}")),
    };
    let hook = match validate(payload, req.org_id.clone()) {
      Ok(h) => h,
      Err(msg) => return ApiResponse::bad_request(msg),
    };
    // Refused here rather than discovered as refused rows in the log;
    // deliveries check again at send time.
    if let Err(reason) = self.store.host.outbound_check(&hook.url) {
      return ApiResponse::bad_request(format!("Webhook URL refused: {reason}"));
    }
    let Ok(json) = serde_json::to_string(&hook) else {
      return ApiResponse::text(500, "the webhook could not be encoded");
    };
    if !self
      .store
      .host
      .kv_put(KV_NS, &format!("{HOOK_PREFIX}{}", hook.id), &json)
    {
      return ApiResponse::text(500, "The change could not be saved and was rolled back");
    }
    self.store.host.info(
      "webhooks",
      &format!("Webhook created: {} -> {}", hook.name, hook.url),
    );
    self.store.host.audit_log(
      req.org_id.as_deref(),
      "webhook_created",
      &req.actor,
      &req.caller_ip,
      &format!(
        "name={} url={} events={:?}",
        hook.name, hook.url, hook.events
      ),
    );
    self
      .store
      .host
      .notify_changed(req.org_id.as_deref(), "webhooks");
    ApiResponse::ok_json(&serde_json::json!({"status": "ok", "id": hook.id}))
  }

  fn delete(&self, req: &ApiRequest, id: &str) -> ApiResponse {
    let org = req.org_id.as_deref();
    if self
      .store
      .hook(id)
      .is_none_or(|w| w.org_id.as_deref() != org)
    {
      return ApiResponse::not_found("Webhook not found");
    }
    if !self
      .store
      .host
      .kv_delete(KV_NS, &format!("{HOOK_PREFIX}{id}"))
    {
      return ApiResponse::text(500, "The change could not be saved and was rolled back");
    }
    self.store.host.audit_log(
      org,
      "webhook_deleted",
      &req.actor,
      &req.caller_ip,
      &format!("id={id}"),
    );
    self.store.host.notify_changed(org, "webhooks");
    ApiResponse::ok_json(&serde_json::json!({"status": "ok"}))
  }

  fn deliveries(&self, req: &ApiRequest) -> ApiResponse {
    let org = req.org_id.as_deref();
    let limit = req
      .query
      .get("limit")
      .and_then(|l| l.parse::<usize>().ok())
      .unwrap_or(50)
      .min(200);
    let only = req.query.get("webhook_id");
    let rows: Vec<Delivery> = self
      .store
      .deliveries()
      .into_iter()
      .map(|(_, d)| d)
      .filter(|d| only.is_none_or(|id| &d.webhook_id == id))
      .filter(|d| d.org_id.as_deref() == org)
      .take(limit)
      .collect();
    ApiResponse::ok_json(&rows)
  }

  fn redeliver(&self, req: &ApiRequest, id: &str) -> ApiResponse {
    let org = req.org_id.as_deref();
    let Some(delivery) = self
      .store
      .deliveries()
      .into_iter()
      .map(|(_, d)| d)
      .find(|d| d.id == id && d.org_id.as_deref() == org)
    else {
      return ApiResponse::not_found("unknown delivery id");
    };
    let Some(hook) = self.store.hook(&delivery.webhook_id) else {
      return ApiResponse::not_found("the webhook this delivery belonged to no longer exists");
    };
    self.store.host.audit_log(
      org,
      "webhook_redelivered",
      &req.actor,
      &req.caller_ip,
      &format!("webhook={} event={}", hook.name, delivery.event),
    );
    self.store.host.info(
      "webhooks",
      &format!(
        "Redelivering event {} to webhook '{}' on operator request",
        delivery.event, hook.name
      ),
    );
    self.deliver_in_background(hook, delivery.event, delivery.body);
    ApiResponse::json(202, &serde_json::json!({"queued": true}))
  }

  /// One synthetic event through the real path, one attempt, and the
  /// outcome answered: the operator is waiting to see it.
  fn test_fire(&self, req: &ApiRequest, id: &str) -> ApiResponse {
    let org = req.org_id.as_deref();
    let Some(hook) = self.store.hook(id).filter(|w| w.org_id.as_deref() == org) else {
      return ApiResponse::not_found("unknown webhook id");
    };
    self.store.host.audit_log(
      org,
      "webhook_tested",
      &req.actor,
      &req.caller_ip,
      &format!("webhook={}", hook.name),
    );
    let body = serde_json::json!({
      "event": TEST_EVENT,
      "timestamp": now_rfc3339(),
      "data": {
        "message": "Test delivery from the Aperio dashboard. Nothing happened; this event exists to prove the webhook is reachable.",
        "webhook": hook.name,
      }
    })
    .to_string();
    let outcome = self.store.deliver(&hook, TEST_EVENT, body, &[], |_| false);
    ApiResponse::ok_json(&serde_json::json!({
      "ok": outcome.success,
      "status": outcome.status,
      "error": outcome.error,
      "duration_ms": outcome.duration_ms,
      "delivery_id": outcome.id,
    }))
  }
}

impl AperioPlugin for WebhooksModule {
  const ID: &'static str = "webhooks";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_EVENTS | CAP_HTTP_API | CAP_QUERY;

  fn new(host: Host) -> Self {
    Self {
      store: Store { host },
      retry: RwLock::new(
        Webhooks::default()
          .retry_schedule
          .iter()
          .map(|s| s.0)
          .collect(),
      ),
      workers: Arc::new(Workers::default()),
    }
  }

  fn manifest(&self) -> Manifest {
    let route = |method: &str, path: &str, min_role: &str, description: &str| RouteSpec {
      method: method.to_string(),
      path: path.to_string(),
      min_role: min_role.to_string(),
      description: description.to_string(),
    };
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Outbound signed webhook delivery with retries and a delivery log".to_string(),
      requires: Vec::new(),
      settings_schema: None,
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![
        route(
          "GET",
          "/",
          "viewer",
          "Webhook definitions (secrets never returned)",
        ),
        route("POST", "/", "operator", "Create a webhook"),
        route("DELETE", "/{id}", "operator", "Delete a webhook"),
        route(
          "POST",
          "/{id}/test",
          "operator",
          "Send one test event and report the answer",
        ),
        route(
          "GET",
          "/deliveries",
          "viewer",
          "Recent delivery outcomes, newest first",
        ),
        route(
          "POST",
          "/deliveries/{id}/redeliver",
          "operator",
          "Redeliver a logged payload",
        ),
      ],
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let section: Webhooks = settings.section("webhooks")?.unwrap_or_default();
    if let Ok(mut guard) = self.retry.write() {
      *guard = section.retry_schedule.iter().map(|s| s.0).collect();
    }
    Ok(())
  }

  fn on_event(&self, ev: &EventView) {
    let subscribers: Vec<Webhook> = self
      .store
      .hooks()
      .into_iter()
      .filter(|w| w.enabled && w.org_id == ev.org_id && w.subscribes_to(&ev.event))
      .collect();
    if subscribers.is_empty() {
      return;
    }
    for hook in subscribers {
      let body = render_payload(hook.format, &ev.event, &ev.timestamp, &ev.data);
      self.deliver_in_background(hook, ev.event.clone(), body);
    }
  }

  fn on_query(&self, name: &str, input: &serde_json::Value) -> Option<serde_json::Value> {
    match name {
      // The disk guard sheds the oldest deliveries.
      "webhooks.truncate" => {
        let keep = input.get("keep").and_then(|v| v.as_u64()).unwrap_or(100) as usize;
        Some(serde_json::json!({ "removed": self.store.prune(keep) }))
      }
      _ => None,
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    let path = req.path.trim_matches('/').to_string();
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    match (req.method.as_str(), parts.as_slice()) {
      ("GET", []) => self.list(req.org_id.as_deref()),
      ("POST", []) => self.create(&req),
      ("GET", ["deliveries"]) => self.deliveries(&req),
      ("POST", ["deliveries", id, "redeliver"]) => self.redeliver(&req, id),
      ("DELETE", [id]) => self.delete(&req, id),
      ("POST", [id, "test"]) => self.test_fire(&req, id),
      _ => ApiResponse::not_found("unknown webhooks endpoint"),
    }
  }
}

aperio_export_module!(WebhooksModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
