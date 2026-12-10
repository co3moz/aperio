//! Asking a connected client about a visitor (`planned_features.md` #157):
//! the endpoint that decides lives on the client's network, so the server,
//! holding a request it cannot yet admit, asks the connection that would
//! serve it, the client calls its own internal endpoint, and the answer comes
//! back the way a response does.
//!
//! This is the transport only. What the question says and what its answer
//! means is the `auth-forward` module's (the `forward` method with
//! `via: client`); the server owns the two things a module cannot: **which
//! connection** is asked, the one the request would be dispatched to through
//! the same pick the proxy makes, so one client's endpoint failing takes down
//! nothing another client is serving; and **what it spends**, the visitor's
//! own IP bucket at the price of a credential attempt and a small ceiling of
//! open asks per connection, never the service's request permits, so a flood
//! of unauthenticated visitors cannot be a denial of service performed by the
//! site's own gate.
//!
//! **Every shape "unreachable" takes over a tunnel fails**: disconnected,
//! draining, saturated, too old to answer, or simply slow. A gate that opens
//! when its check cannot be reached is not a gate.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::Duration;

use aperio_sdk::types::ClientAsk;
use axum::http::HeaderMap;
use tokio::sync::oneshot;

use crate::protocol::TunnelMessage;
use crate::routing::PickOutcome;
use crate::state::AppState;

/// Open asks one connection may hold at once. Past it, a visitor is refused
/// rather than queued: the ceiling is what keeps pre-auth traffic from
/// reaching the client's network faster than its endpoint can answer.
pub(crate) const MAX_ASKS_PER_CONNECTION: usize = 32;

/// An ask the server is waiting on: who was asked, and where the answer goes.
pub(crate) struct PendingAsk {
  pub(crate) client_id: String,
  pub(crate) tx: oneshot::Sender<AskAnswer>,
}

/// What a client answers an ask with.
#[derive(Debug, Clone)]
pub(crate) struct AskAnswer {
  pub(crate) status: u16,
  pub(crate) headers: Vec<(String, String)>,
  /// Why the endpoint could not be asked, when it could not; the status is
  /// meaningless then and the request is refused.
  pub(crate) error: Option<String>,
}

/// Why an ask got no answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AskError {
  /// The visitor's bucket is spent; nothing crossed the tunnel.
  RateLimited,
  /// No answer, and why.
  Failed(String),
}

/// The connection that would serve `(host, path)` for this visitor, chosen
/// with the same sticky and canary inputs the dispatch uses, so the gate's
/// admission is for the connection that will carry the request.
pub(crate) async fn serving_client(
  state: &AppState,
  method: &axum::http::Method,
  headers: &HeaderMap,
  host: Option<&str>,
  path: &str,
  visitor_ip: IpAddr,
) -> Option<String> {
  let affinity = if state.config().lb_strategy == crate::settings::LbStrategy::Sticky {
    crate::share::cookie_value(headers, "aperio_affinity")
  } else {
    None
  };
  let canary_side = (method != axum::http::Method::CONNECT)
    .then(|| {
      state.config().sites.canary_for(host, path).map(|rule| {
        let sent = rule
          .header
          .as_deref()
          .and_then(|name| headers.get(name))
          .and_then(|v| v.to_str().ok());
        (rule.service.clone(), rule.side_for(sent, Some(visitor_ip)))
      })
    })
    .flatten();
  let canary = canary_side
    .as_ref()
    .map(|(service, side)| (service.as_str(), *side));
  match crate::routing::pick_proxy_client(
    state,
    path,
    host,
    None,
    affinity.as_deref(),
    Some(visitor_ip),
    canary,
  )
  .await
  {
    PickOutcome::Selected(client) => Some(client.id.clone()),
    _ => None,
  }
}

/// Asks `ask.client_id` the question and waits for its answer.
pub(crate) async fn ask(state: &AppState, ask: &ClientAsk) -> Result<AskAnswer, AskError> {
  let visitor_ip: IpAddr = ask
    .visitor_ip
    .parse()
    .map_err(|_| AskError::Failed(format!("bad visitor address `{}`", ask.visitor_ip)))?;
  let tx = state
    .clients
    .read()
    .await
    .get(&ask.client_id)
    .map(|c| c.tx.clone())
    .ok_or_else(|| AskError::Failed(format!("client {} is not connected", ask.client_id)))?;

  // Priced as a credential attempt, from the visitor's own bucket: this is
  // the first method that lets a visitor nobody has admitted cause work on
  // the client's network, and the bucket is what bounds how much.
  if !state
    .check_rate_limit_cost(visitor_ip, crate::state::RateCost::Guessable)
    .await
  {
    return Err(AskError::RateLimited);
  }

  let id = uuid::Uuid::new_v4().to_string();
  let (answer_tx, rx) = oneshot::channel();
  {
    let mut pending = state.pending_auth_asks.lock().await;
    let open = pending
      .values()
      .filter(|p| p.client_id == ask.client_id)
      .count();
    if open >= MAX_ASKS_PER_CONNECTION {
      return Err(AskError::Failed(format!(
        "client {} already has {open} open auth checks",
        ask.client_id
      )));
    }
    pending.insert(
      id.clone(),
      PendingAsk {
        client_id: ask.client_id.clone(),
        tx: answer_tx,
      },
    );
  }

  let frame = TunnelMessage::AuthAsk {
    id: id.clone(),
    url: ask.url.clone(),
    method: ask.method.clone(),
    uri: ask.uri.clone(),
    host: ask.host.clone(),
    visitor_ip: ask.visitor_ip.clone(),
    request_headers: ask.request_headers.clone(),
    response_headers: ask.response_headers.clone(),
    timeout_ms: ask.timeout_ms,
  };
  let sent = match serde_json::to_string(&frame) {
    Ok(json) => tx
      .send(axum::extract::ws::Message::Text(json.into()))
      .await
      .is_ok(),
    Err(_) => false,
  };
  if !sent {
    state.pending_auth_asks.lock().await.remove(&id);
    return Err(AskError::Failed(format!(
      "client {} could not be asked (its connection is gone)",
      ask.client_id
    )));
  }

  // A little past the endpoint's own budget, which the client applies; this
  // is for the frame never coming back at all.
  let wait = Duration::from_millis(ask.timeout_ms) + Duration::from_millis(500);
  match tokio::time::timeout(wait, rx).await {
    Ok(Ok(answer)) => Ok(answer),
    Ok(Err(_)) => Err(AskError::Failed(format!(
      "client {} disconnected before answering",
      ask.client_id
    ))),
    Err(_) => {
      state.pending_auth_asks.lock().await.remove(&id);
      Err(AskError::Failed(format!(
        "client {} did not answer within {}s",
        ask.client_id,
        wait.as_secs()
      )))
    }
  }
}

/// Delivers a client's answer to the ask waiting for it, when `client_id` is
/// the connection that was asked. An answer nobody is waiting for (a late
/// one, or one for an ask that timed out) is dropped, and so is one from any
/// other connection: an ask id is handed to one client, and the verdict it
/// carries opens a gate, so a second client that learned the id must not be
/// able to answer for the first. The check and the removal share one lock,
/// so a refused answer does not leave the genuine one looking for an ask that
/// is momentarily gone.
pub(crate) async fn resolve(state: &AppState, client_id: &str, id: &str, answer: AskAnswer) {
  let pending = {
    let mut pending = state.pending_auth_asks.lock().await;
    match pending.get(id) {
      Some(ask) if ask.client_id == client_id => pending.remove(id),
      Some(ask) => {
        tracing::warn!(
          "Client {} answered an auth check that was asked of {}; ignoring it",
          client_id,
          ask.client_id
        );
        None
      }
      None => None,
    }
  };
  if let Some(ask) = pending {
    let _ = ask.tx.send(answer);
  }
}

/// Drops every ask waiting on `client_id`: its connection is gone, and each
/// waiting visitor is refused at once rather than after the timeout.
pub(crate) async fn forget_client(state: &AppState, client_id: &str) -> usize {
  let mut pending = state.pending_auth_asks.lock().await;
  let before = pending.len();
  pending.retain(|_, ask| ask.client_id != client_id);
  before - pending.len()
}

/// The pending map's type, for the state.
pub(crate) type PendingAsks = HashMap<String, PendingAsk>;

#[cfg(test)]
#[path = "client_ask_tests.rs"]
mod tests;
