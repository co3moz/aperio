//! Forwarding one request over the tunnel and streaming the answer back.
//!
//! Two phases. Here are the five gates a request passes before anything is
//! sent: the per-IP rate limit, the visitor-auth gate, the wait for a client
//! (including the cold start that may wake one), the admission slot, and
//! picking who serves it. Then it reads the body, and hands everything to
//! [`attempt`], which dispatches and maps the answer back.
//!
//! This file used to say it was one function "deliberately whole", because
//! cutting it would mean a piece returning early without releasing the
//! dispatch slot or the pending-response registration. That was the wrong
//! reason: both are RAII guards, and both are released on every exit by the
//! same `Drop` this file already relied on. The admission permit stays here as
//! `_permit` for exactly that reason, and holding it across the call below is
//! all the "one scope" ever actually bought.

use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use std::sync::Arc;

use super::*;
use crate::state::AppState;

pub(crate) mod attempt;
pub(super) mod server_side;

/// Header changes a module's `ModifyHeaders` asked for, held until the
/// visitor gate has decided: headers to add, then header names to remove.
type ModuleHeaderChanges = (Vec<(String, String)>, Vec<String>);

/// Forwards a buffered/streamed HTTP request over the tunnel and maps the
/// response back. Split out of [`proxy_handler`] so the whole flow runs inside
/// one instrumented request span.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn proxy_http_request(
  state: Arc<AppState>,
  method: Method,
  uri: axum::http::Uri,
  headers: HeaderMap,
  body: Body,
  caller_ip: std::net::IpAddr,
  trace_headers: Vec<(String, String)>,
) -> Response {
  let method_str = method.to_string();
  // The gate's own query parameter is stripped before anything downstream
  // sees it: it is a credential for Aperio, and a backend has no more business
  // reading it than it has reading the session cookie, which is stripped for
  // the same reason. The access log already keeps only the path, and the
  // inspector masks the value, so this closes the last place it travelled.
  let uri_str = uri_without_token(&uri);
  let start_time = Instant::now();

  // 0. Dynamic module pre-request hooks (`CAP_REQUEST_PRE`, e.g. WAF / custom guards).
  // A module sees the request without its credentials: the gate's token is
  // taken off the query as it is for the backend, and credential headers
  // keep their name (a rule can still ask whether one is there) but not
  // their value.
  let mod_pre_req = aperio_sdk::types::RequestView {
    method: method_str.clone(),
    host: extract_request_host(&headers),
    path: uri.path().to_string(),
    query: uri_str.split_once('?').map(|(_, q)| q.to_string()),
    caller_ip: caller_ip.to_string(),
    headers: headers
      .iter()
      .filter_map(|(k, v)| {
        let value = if crate::modules::is_credential_header(k.as_str()) {
          crate::modules::REDACTED.to_string()
        } else {
          v.to_str().ok()?.to_string()
        };
        Some((k.as_str().to_string(), value))
      })
      .collect(),
    content_length: headers
      .get("content-length")
      .and_then(|v| v.to_str().ok())
      .and_then(|s| s.parse::<u64>().ok()),
  };
  let mut headers = headers;
  // A module may refuse the request here, before anything else is spent on
  // it. Header changes it asks for are only applied once the visitor gate
  // has decided, so a module can shape what the backend receives but never
  // what the gate authenticates.
  let mut module_header_changes: Option<ModuleHeaderChanges> = None;
  match state.modules.run_request_pre(&mod_pre_req) {
    aperio_sdk::types::RequestDecision::Allow => {}
    aperio_sdk::types::RequestDecision::Deny {
      status,
      body: deny_body,
      headers: deny_headers,
    } => return module_refusal(status, deny_body, deny_headers),
    aperio_sdk::types::RequestDecision::ModifyHeaders { add, remove } => {
      module_header_changes = Some((add, remove));
    }
  }

  // 1. Per-IP Rate Limiting (Token Bucket): the server's own admission, the
  // same bucket its login, admin API and tunnel endpoints charge.
  if !state.check_rate_limit(caller_ip).await {
    log_request_failure(
      &state,
      &method_str,
      &uri_str,
      429,
      start_time.elapsed(),
      Some(&format!("{} (IP {})", Limit::Ip.log_detail(), caller_ip)),
      None,
    )
    .await;
    return refuse(&state, Limit::Ip);
  }

  // 2. Visitor-auth gate: a client-declared per-service password (if any)
  // supersedes the server's own visitor password / OIDC; public routes skip it.
  // Held rather than returned when the verdict is `Undeclared`: the thing
  // that would declare this route open is a client, and under scale-to-zero
  // it is asleep. The question is asked again below, once the cold start has
  // had its chance to wake one.
  let mut undeclared: Option<Response> = None;
  let mut visitor = match check_visitor_gate(
    &state,
    &method,
    &headers,
    &uri,
    extract_request_host(&headers).as_deref(),
    caller_ip,
  )
  .await
  {
    VisitorGate::Deny(resp) => return resp,
    VisitorGate::Allow(identity) => identity,
    VisitorGate::Undeclared(resp) => {
      undeclared = Some(resp);
      None
    }
  };

  // Client-declared visitor IP allowlists are enforced per candidate during
  // client selection below: the request dispatches to any candidate whose
  // own list admits the visitor, and a fully rejected visitor gets the
  // winning `denied:` redirect, or a stealth answer identical to an
  // unclaimed route, so blocked traffic still never enters the tunnel.

  // 3. Wait for the route to become answerable.
  // Take a consistent snapshot of connection state under a single lock to avoid TOCTOU.
  //
  // Two reasons a request is held rather than answered now: the route has no
  // candidate but one may arrive (a recent disconnect, or scale-to-zero), and
  // a connection has opened but not yet sent the first heartbeat that
  // declares it (`declaration_pending`, planned_features #168). The second is
  // the one the closed posture gets wrong: the socket opens at the upgrade and
  // the binds, `public:` and `auth:` arrive with the first Ping a few
  // milliseconds later, so a request landing in between finds a route nothing
  // declares and is refused although the client is right there.
  //
  // Asked of *this route*, not of the server. See `worth_waiting_for_route`
  // for why "does this route have a candidate" and "could it come back" are
  // two questions: one flag answering both is what let a dead route skip the
  // wait because a neighbour was up, and what made a long-dead one wait anyway.
  let (_, last_disconnect) = {
    let conn = state.connection_state.lock().await;
    (conn.connected, conn.last_disconnect)
  };
  let host_for_route = extract_request_host(&headers);
  let route_up = || {
    crate::routing::route_exists(
      &state,
      uri.path(),
      host_for_route.as_deref(),
      Some(caller_ip),
    )
  };
  let scaling_enabled = state.config().scaling_enabled;
  let declaration_pending = || crate::routing::route_declaration_pending(&state);
  let declaration_pending_at_entry = declaration_pending().await;
  // A declaration is worth waiting for only when the gate above refused the
  // route for "nothing declares this": a route already answerable needs
  // nothing from the arriving connection.
  let wait_for_declaration = undeclared.is_some() && declaration_pending_at_entry;
  if (!route_up().await
    && worth_waiting_for_route(
      last_disconnect,
      Instant::now(),
      state.config().gateway_timeout,
      scaling_enabled,
      declaration_pending_at_entry,
    ))
    || wait_for_declaration
  {
    // A declaration that has not arrived within the server's own down
    // threshold is not *arriving*: the connection is down by then, so the
    // hold is capped there rather than at the full gateway timeout. A client
    // that reconnects and declares ends the wait long before either bound.
    let wait_budget = if declaration_pending_at_entry {
      state
        .config()
        .client_down_threshold
        .min(state.config().gateway_timeout)
    } else {
      state.config().gateway_timeout
    };
    let mut rx = state.client_connected.subscribe();
    let timeout_fut = tokio::time::sleep(wait_budget);
    tokio::pin!(timeout_fut);

    let mut reconnected = false;
    loop {
      // Answerable means a candidate exists and no declaration is still in
      // flight. The fallback pool makes `route_up` true for a bound
      // connection that has not declared, and that is not the recovery this
      // wait is for.
      if route_up().await && !declaration_pending().await {
        reconnected = true;
        break;
      }
      // The declaration this request was held for has landed, or the client
      // declared somewhere else: stop rather than sleep for a route that is
      // not coming. Guarded on what was pending at entry, so a pure reconnect
      // wait (nothing has connected yet) is not cut short before anyone does.
      if declaration_pending_at_entry && !declaration_pending().await {
        break;
      }
      tokio::select! {
          _ = &mut timeout_fut => {
              break;
          }
          res = rx.changed() => {
              if res.is_err() {
                  break;
              }
          }
      }
    }

    // Scale-to-zero means *no* client is connected, so this global wait is
    // exactly where a cold start has to happen: without it the request would
    // 504 here and never reach the per-route check further down.
    let mut recovered = reconnected;
    if !recovered && state.config().scaling_enabled {
      crate::scaling::cold_start_wait(
        &state,
        extract_request_host(&headers).as_deref(),
        uri.path(),
        caller_ip,
      )
      .await;
      recovered = route_up().await;
    }

    if !recovered {
      // A resilient cached answer (possibly stale) beats the 504.
      if let Some(resp) =
        stale_cache_response(&state, &method_str, &uri_str, &headers, start_time).await
      {
        return resp;
      }
      log_request_failure(
        &state,
        &method_str,
        &uri_str,
        504,
        start_time.elapsed(),
        Some("Gateway Timeout - Reconnect wait expired"),
        None,
      )
      .await;
      return gateway_timeout_response(
        &state,
        extract_request_host(&headers).as_deref(),
        crate::proxy::NOT_PUBLISHED,
      );
    }
  }

  // The second asking. A client may have arrived while the cold start ran, and
  // if it has, its own declaration decides exactly as it would have done had
  // it never slept. If none arrived, the answer held from the first asking is
  // the one to give, which is the same 504 an unclaimed hostname gets.
  if let Some(resp) = undeclared {
    match check_visitor_gate(
      &state,
      &method,
      &headers,
      &uri,
      extract_request_host(&headers).as_deref(),
      caller_ip,
    )
    .await
    {
      VisitorGate::Allow(identity) => visitor = identity,
      VisitorGate::Deny(denied) => return denied,
      VisitorGate::Undeclared(_) => {
        // Nothing declares this route open, which under the closed posture is
        // a stealth refusal. Except that a *resilient* cached answer is
        // itself the declaration, and this is the one condition it exists
        // for: an entry is only consulted here once its client is gone, so
        // refusing makes `cache.offline` work exactly while nobody needs
        // it.
        //
        // This is #119. The intermittent 504 was this refusal, reached
        // whenever the request arrived with the route unserved and the
        // posture closed; the runs that passed had taken the reconnect path
        // and served the entry from further down.
        //
        // It cannot disclose a route nothing declared: `get_for_outage`
        // returns nothing for a key whose client never asked for serve-stale,
        // which the second test beside this one pins.
        if let Some(stale) =
          stale_cache_response(&state, &method_str, &uri_str, &headers, start_time).await
        {
          return stale;
        }
        return resp;
      }
    }
  }

  // The gate has decided: now the header changes modules asked for.
  if let Some((add, remove)) = module_header_changes {
    for name in remove {
      if let Ok(hn) = HeaderName::from_bytes(name.as_bytes()) {
        headers.remove(&hn);
      }
    }
    for (k, v) in add {
      if let (Ok(hn), Ok(hv)) = (
        HeaderName::from_bytes(k.as_bytes()),
        HeaderValue::from_str(&v),
      ) {
        headers.insert(hn, hv);
      }
    }
  }

  // A connected client is available (or was never waited for). Trace boundary
  // for the pre-dispatch sub-phases (no-op unless OTLP is on).
  let client_ready_at = Instant::now();

  // 4. Limit concurrency to prevent resource starvation / DoS.
  // Kept in an Option so the cold-start hold below can *release* it: waiting
  // up to a minute for a service to start while holding a global concurrency
  // slot would starve every healthy service on the server.
  let mut permit = match state.try_acquire_request_slot() {
    Some(p) => Some(p),
    None => {
      log_request_failure(
        &state,
        &method_str,
        &uri_str,
        429,
        start_time.elapsed(),
        Some(&Limit::ServerConcurrency.log_detail()),
        None,
      )
      .await;
      return refuse(&state, Limit::ServerConcurrency);
    }
  };

  // Admitted past the server-wide concurrency limit.
  let admitted_at = Instant::now();

  // 4. Get an active client, preferring hostname- and path-bound matches
  // with per-group round-robin.
  let request_host = extract_request_host(&headers);
  let uri_path_owned = uri_str.split('?').next().unwrap_or(&uri_str).to_string();

  // A site's `waf` rules and `rate_limit` are the `waf` and `rate-limit`
  // modules' to enforce. A route that has them while the module that holds
  // them is not running (disabled, faulted, not installed) is refused rather
  // than served unprotected.
  if let Some(missing) = missing_site_module(&state, request_host.as_deref(), &uri_path_owned) {
    log_request_failure(
      &state,
      &method_str,
      &uri_str,
      503,
      start_time.elapsed(),
      Some(&format!(
        "site rules need the `{missing}` module, which is not running"
      )),
      None,
    )
    .await;
    return (
      StatusCode::SERVICE_UNAVAILABLE,
      format!("503 Service Unavailable - this route's rules need the `{missing}` module\n"),
    )
      .into_response();
  }

  // Modules' decisions on a request the gate and admission let through
  // (`on_request_admitted`): a site's route rate limit, for one.
  if let aperio_sdk::types::RequestDecision::Deny {
    status,
    body: deny_body,
    headers: deny_headers,
  } = state.modules.run_request_admitted(&mod_pre_req)
  {
    log_request_failure(
      &state,
      &method_str,
      &uri_str,
      status,
      start_time.elapsed(),
      Some("refused by a module"),
      None,
    )
    .await;
    return module_refusal(status, deny_body, deny_headers);
  }

  // Sticky strategy: a returning visitor carries an affinity cookie naming
  // the client that served them before.
  let affinity = if state.config().lb_strategy == LbStrategy::Sticky {
    cookie_value(&headers, "aperio_affinity")
  } else {
    None
  };
  // Cold start (scale-to-zero): when nothing serves this route and an
  // autoscaling record is armed for it, ask for capacity and hold the request
  // for the record's budget instead of answering 504. The request was never
  // dispatched, so holding it is safe for any method, unlike a failover
  // re-dispatch.
  // This only asks whether anything serves the route, so it must not go
  // through `pick_proxy_client`, which rotates the group's round-robin cursor.
  if state.modules.is_active("scaling")
    && state.config().scaling_enabled
    && !crate::routing::route_exists(
      &state,
      &uri_path_owned,
      request_host.as_deref(),
      Some(caller_ip),
    )
    .await
  {
    // Release the global slot first: the hold can last tens of seconds.
    drop(permit.take());
    crate::scaling::cold_start_wait(&state, request_host.as_deref(), &uri_path_owned, caller_ip)
      .await;
    permit = match state.try_acquire_request_slot() {
      Some(p) => Some(p),
      None => {
        log_request_failure(
          &state,
          &method_str,
          &uri_str,
          429,
          start_time.elapsed(),
          Some(&format!(
            "{} (after a cold start)",
            Limit::ServerConcurrency.log_detail()
          )),
          None,
        )
        .await;
        return refuse(&state, Limit::ServerConcurrency);
      }
    };
  }
  // From here the slot is held for the rest of the request; the binding keeps
  // the guard alive without the cold-start branch being able to touch it again.
  let _permit = permit;

  // Canary split for this route, decided once and reused for every re-dispatch
  // below: a failover that landed a visitor on the other version would make
  // the split mean nothing precisely when something is going wrong.
  let canary_side = state
    .config()
    .sites
    .canary_for(request_host.as_deref(), &uri_path_owned)
    .map(|rule| {
      let sent = rule
        .header
        .as_deref()
        .and_then(|name| headers.get(name))
        .and_then(|v| v.to_str().ok());
      (rule.service.clone(), rule.side_for(sent, Some(caller_ip)))
    });
  let canary = canary_side
    .as_ref()
    .map(|(service, side)| (service.as_str(), *side));

  let selected = match pick_proxy_client(
    &state,
    &uri_path_owned,
    request_host.as_deref(),
    visitor
      .as_ref()
      .and_then(|identity| identity.forward_client_id.as_deref())
      .map(crate::routing::SelectionRequirement::Client),
    affinity.as_deref(),
    Some(caller_ip),
    canary,
  )
  .await
  {
    PickOutcome::Selected(client) => *client,
    PickOutcome::Denied(Some(redirect)) => {
      log_request_failure(
        &state,
        &method_str,
        &uri_str,
        302,
        start_time.elapsed(),
        Some(&format!(
          "Visitor IP {} rejected by every candidate; redirected to the denied page",
          caller_ip
        )),
        None,
      )
      .await;
      return Response::builder()
        .status(StatusCode::FOUND)
        .header("Location", redirect)
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::FOUND.into_response());
    }
    outcome @ (PickOutcome::NoRoute | PickOutcome::Denied(None)) => {
      // Stealth: a fully rejected visitor gets exactly the unclaimed-route
      // answer, so the route's existence never leaks to blocked IPs.
      let denied = matches!(outcome, PickOutcome::Denied(_));
      let reason = if denied {
        "Visitor IP rejected by every candidate (stealth answer)"
      } else {
        "No active client connection available"
      };
      // A resilient cached answer (possibly stale) beats the 504, but never
      // for a denied visitor: serving cache would leak the route's existence.
      if !denied
        && !visitor
          .as_ref()
          .is_some_and(|v| v.forward_client_id.is_some())
        && let Some(resp) =
          stale_cache_response(&state, &method_str, &uri_str, &headers, start_time).await
      {
        return resp;
      }
      // A site's `fallback`: redirect an unclaimed hostname to a configured
      // origin/status page instead of 504. Never for a denied visitor
      // (stealth), the redirect would leak the route's existence.
      if !denied {
        let cfg = state.config();
        if let Some(rule) = cfg.sites.fallback_for(request_host.as_deref()) {
          let path = uri_str.split('?').next().unwrap_or(&uri_str);
          let query = uri_str.split_once('?').map(|(_, q)| q);
          let location = rule.location(path, query);
          let status = rule.status();
          log_request_success(
            &state,
            uuid::Uuid::new_v4().to_string(),
            &method_str,
            &uri_str,
            status.as_u16(),
            start_time.elapsed(),
            request_host.as_deref(),
            None,
            None,
            None,
          )
          .await;
          return Response::builder()
            .status(status)
            .header("location", location)
            .body(Body::empty())
            .unwrap_or_else(|_| status.into_response());
        }
      }
      log_request_failure(
        &state,
        &method_str,
        &uri_str,
        504,
        start_time.elapsed(),
        Some(reason),
        None,
      )
      .await;
      return gateway_timeout_response(
        &state,
        request_host.as_deref(),
        crate::proxy::NOT_PUBLISHED,
      );
    }
  };

  // Attribute the request span to the selected client (initial pick; failover
  // may re-dispatch to another client below).
  // A serving client is chosen (routing done).
  let selected_at = Instant::now();
  tracing::Span::current().record("aperio.client.id", selected.id.as_str());

  // Per-token rate limit / daily quota of the serving token (dynamic tokens
  // only). Enforced once at admission; failover re-dispatches of an already
  // admitted request are not double-counted.
  if let Err(limit) = state.check_token_limits(selected.token_id.as_deref()).await {
    log_request_failure(
      &state,
      &method_str,
      &uri_str,
      429,
      start_time.elapsed(),
      Some(&limit.log_detail()),
      selected.org_id.clone(),
    )
    .await;
    return refuse(&state, limit);
  }

  // Per-organization monthly byte quota (max_bytes_month): once the serving
  // org is over budget for the calendar month, its traffic is refused.
  if state.org_over_month_bytes(selected.org_id.as_deref()).await {
    log_request_failure(
      &state,
      &method_str,
      &uri_str,
      429,
      start_time.elapsed(),
      Some(&Limit::OrgQuota.log_detail()),
      selected.org_id.clone(),
    )
    .await;
    return refuse(&state, Limit::OrgQuota);
  }

  // Server-side response cache (cache.enabled + service/rule policy):
  // a fresh cached GET/HEAD answer skips the tunnel round-trip entirely.
  // Expired entries with an origin validator trigger conditional revalidation
  // (`If-None-Match` / `If-Modified-Since` -> `304 Not Modified`).
  let mut cache_ctx = if state.modules.is_active("cache") {
    resolve_request_cache(
      &state,
      &selected,
      &method_str,
      &uri_str,
      &uri_path_owned,
      request_host.as_deref(),
      &headers,
      visitor.as_ref(),
    )
  } else {
    None
  };
  // Aligned range-slice caching (`range: {mode: slice}`): splits large media
  // or blob reads into independently cached persistent disk slices.
  if let Some(ref ctx) = cache_ctx
    && let Some(slice_size) = ctx.slice_mode()
  {
    match super::cache_slice::try_serve_sliced(
      &state,
      &selected,
      ctx,
      slice_size,
      &headers,
      &method_str,
      &uri_str,
      &uri_path_owned,
      request_host.as_deref(),
      visitor.as_ref(),
      start_time,
    )
    .await
    {
      super::cache_slice::SliceOutcome::Served(resp) => return resp,
      super::cache_slice::SliceOutcome::Fallback => {}
    }
  }
  // Single-flight coalescing: the first cacheable miss or revalidation for a
  // key becomes the leader; concurrent identical misses wait up to
  // `cache.lock_timeout` and re-check the cache instead of stampeding the
  // backend. Moved into `Attempt` (and into the streaming tee on streamed
  // responses) so followers wake once the entry is actually committed.
  let mut cache_single_flight: Option<CacheSingleFlight> = None;
  if let Some(ref mut ctx) = cache_ctx {
    let mut waited = false;
    loop {
      let cfg = state.config();
      let effective_storage = if cfg.cache_persistent_enabled {
        ctx.storage
      } else {
        aperio_config::CacheStorage::Memory
      };
      let lookup = state.response_cache.lock().await.lookup_tiered(
        &ctx.cache_key,
        effective_storage,
        std::time::Duration::from_secs(cfg.cache_max_stale),
        std::time::Duration::from_secs(cfg.cache_persistent_revalidate_retention),
        ctx.revalidate,
      );
      let (served_hit, reval_ctx) = match lookup {
        crate::cache::TieredLookup::Fresh(hit) => (Some(hit), None),
        crate::cache::TieredLookup::StaleRevalidate {
          hit,
          lead,
          origin_etag,
          origin_last_modified,
          tier,
        } => {
          if lead {
            let ignore_cookies = ctx.ignore_cookies;
            let reval_headers: Vec<(String, String)> = headers
              .iter()
              .filter_map(|(k, v)| {
                let name = k.as_str().to_ascii_lowercase();
                if matches!(
                  name.as_str(),
                  "if-none-match"
                    | "if-modified-since"
                    | "connection"
                    | "keep-alive"
                    | "upgrade"
                    | "accept-encoding"
                ) || (ignore_cookies && name == "cookie")
                {
                  return None;
                }
                v.to_str().ok().map(|val| (k.to_string(), val.to_string()))
              })
              .collect();
            spawn_swr_revalidation(SwrRevalidationCtx {
              state: state.clone(),
              cache_ctx: ctx.clone(),
              uri: uri_str.clone(),
              headers: reval_headers,
              client_id: selected.id.clone(),
              client_tx: selected.tx.clone(),
              service_name: selected.service_name.clone(),
              server_side_target: selected.server_side_target.clone(),
              tier,
              origin_etag,
              origin_last_modified,
            });
          }
          (Some(hit), None)
        }
        crate::cache::TieredLookup::NeedsRevalidate {
          tier,
          origin_etag,
          origin_last_modified,
        } => (
          None,
          Some(RevalidationCtx {
            tier,
            origin_etag,
            origin_last_modified,
          }),
        ),
        crate::cache::TieredLookup::Miss => (None, None),
      };
      if let Some(hit) = served_hit {
        let duration = start_time.elapsed();
        let (status, body_len, response) =
          cache_hit_response_with(hit, &headers, ctx.head_only, ctx.browser_ttl());
        {
          let mut stats = state.stats.lock().await;
          stats.total_requests += 1;
          stats.successful_requests += 1;
          stats.total_bytes_transferred += body_len;
        }
        state.persistent_stats.lock().await.record_request_labeled(
          true,
          0,
          body_len,
          duration.as_millis() as u64,
          Some(selected.token_name.as_deref().unwrap_or("master")),
          request_host.as_deref(),
          selected.org_id.as_deref(),
        );
        let request_id = uuid::Uuid::new_v4().to_string();
        log_request_success(
          &state,
          request_id,
          &method_str,
          &uri_str,
          status,
          duration,
          request_host.as_deref(),
          Some(&selected.id),
          selected.token_name.as_deref(),
          selected.org_id.clone(),
        )
        .await;
        telemetry::record_status(&tracing::Span::current(), status);
        return response;
      }
      // HEAD misses never claim single-flight leadership (they do not store).
      if ctx.head_only {
        break;
      }
      // Followers wait at most once: if the leader's response turned out to
      // be uncacheable (or lock_timeout elapsed), dispatch normally.
      if waited {
        ctx.revalidation = reval_ctx;
        break;
      }
      let follow_rx = {
        let mut inflight = state
          .cache_inflight
          .lock()
          .unwrap_or_else(|e| e.into_inner());
        match inflight.get(&ctx.cache_key) {
          Some(rx) => Some(rx.clone()),
          None => {
            let (tx, rx) = tokio::sync::watch::channel(false);
            inflight.insert(ctx.cache_key.clone(), rx);
            cache_single_flight = Some(CacheSingleFlight {
              state: state.clone(),
              key: ctx.cache_key.clone(),
              _done: tx,
            });
            None
          }
        }
      };
      match follow_rx {
        // Leader: carry any revalidation validators into Attempt.
        None => {
          ctx.revalidation = reval_ctx;
          break;
        }
        Some(mut rx) => {
          waited = true;
          let wait_budget = state
            .config()
            .cache_lock_timeout
            .min(state.config().gateway_response_timeout);
          let _ = tokio::time::timeout(wait_budget, rx.changed()).await;
        }
      }
    }
  }

  // Protocol v2 upload streaming: large (or chunked) request bodies are
  // forwarded as RequestStart/Chunk/End frames instead of being buffered,
  // when the selected client speaks v2. Streamed requests cannot fail over
  // (the body is consumed as it is forwarded).
  let content_length = headers
    .get("content-length")
    .and_then(|v| v.to_str().ok())
    .and_then(|v| v.parse::<u64>().ok());
  let chunked_upload = headers
    .get("transfer-encoding")
    .and_then(|v| v.to_str().ok())
    .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
  // Effective request body cap: the service's own declared limit (Ping
  // `max_request_body`) can only tighten the global limits.request_body.
  let body_limit = effective_body_limit(state.config().max_body_size, selected.max_request_body);
  // Declared over-limit bodies keep failing fast with 413 even when they
  // would otherwise be streamed.
  if content_length.is_some_and(|l| l > body_limit as u64) {
    log_request_failure(
      &state,
      &method_str,
      &uri_str,
      413,
      start_time.elapsed(),
      Some("Declared content-length exceeds the body size limit"),
      selected.org_id.clone(),
    )
    .await;
    return (
      StatusCode::PAYLOAD_TOO_LARGE,
      "413 Payload Too Large - Request body size exceeds limit",
    )
      .into_response();
  }
  // A service served from this server buffers its request body instead of
  // streaming it: streaming exists to avoid holding a large upload while it
  // crosses the tunnel, and there is no tunnel here. Deciding it at this one
  // place rather than in the dispatch keeps the two from disagreeing, which
  // would have shown up as a body pumped into a socket nobody is reading.
  let stream_request =
    chunked_upload || content_length.is_some_and(|l| l > REQUEST_STREAM_THRESHOLD);
  // Bytes forwarded by the streamed-body pump (for stats attribution).
  let streamed_bytes = Arc::new(AtomicU64::new(0));

  // 5. Read body with limit to prevent OOM / DoS (buffered requests only)
  let mut streamed_body: Option<Body> = None;
  let body_bytes = if stream_request {
    streamed_body = Some(body);
    axum::body::Bytes::new()
  } else {
    match axum::body::to_bytes(body, body_limit).await {
      Ok(bytes) => bytes,
      Err(e) => {
        log_request_failure(
          &state,
          &method_str,
          &uri_str,
          413,
          start_time.elapsed(),
          Some(&format!("Payload too large or read failure: {}", e)),
          selected.org_id.clone(),
        )
        .await;
        return (
          StatusCode::PAYLOAD_TOO_LARGE,
          "413 Payload Too Large - Request body size exceeds limit",
        )
          .into_response();
      }
    }
  };

  // Modules' decisions once the body length is known (`on_request_body`): a
  // site's `waf` size rules, for one. Streamed request bodies are governed
  // only by the global body limit.
  if !stream_request
    && let aperio_sdk::types::RequestDecision::Deny {
      status,
      body: deny_body,
      headers: deny_headers,
    } = state
      .modules
      .run_request_body(&mod_pre_req, body_bytes.len() as u64)
  {
    log_request_failure(
      &state,
      &method_str,
      &uri_str,
      status,
      start_time.elapsed(),
      Some("refused by a module once its body was read"),
      selected.org_id.clone(),
    )
    .await;
    return module_refusal(status, deny_body, deny_headers);
  }

  // Map headers (preserve duplicates by collecting into a Vec).
  // Filter out internal aperio session cookies to prevent leaking dashboard
  // session tokens to tunnel clients.
  // When OTLP export is on we replace any inbound W3C trace headers with this
  // span's context; when off, `trace_headers` is empty and inbound headers
  // pass through unchanged.
  let inject_trace = !trace_headers.is_empty();
  // The request-id header the server manages: any inbound copy is dropped
  // here and exactly one value is added below, so a visitor can neither
  // smuggle a second one to the backend nor have an untrusted value
  // forwarded when `trust_inbound` is off.
  let request_id_header = state.config().request_id_header.clone();
  let manage_request_id = state.config().request_id_enabled;
  let carried_names = carried_identity_names(&state);
  let consumed_authorization = visitor.as_ref().is_some_and(|v| v.consumed_authorization);
  let mut serialized_headers: Vec<(String, String)> = Vec::new();
  for (k, v) in headers.iter() {
    if let Ok(val_str) = v.to_str() {
      // Aperio's own: the namespace it speaks in, the credential that opened
      // its gate, the name an endpoint delivers an identity under.
      if header_is_aperios(k.as_str(), &carried_names, consumed_authorization) {
        continue;
      }
      if inject_trace {
        let k_lower = k.as_str().to_ascii_lowercase();
        if k_lower == "traceparent" || k_lower == "tracestate" {
          continue;
        }
      }
      if manage_request_id && k.as_str().eq_ignore_ascii_case(&request_id_header) {
        continue;
      }
      if k.as_str() == "cookie" {
        // When `ignore_cookies: true` is active on the matched cache rule,
        // never send cookies to the origin so personalized content cannot
        // enter a shared cache entry.
        if cache_ctx.as_ref().is_some_and(|c| c.ignore_cookies) {
          continue;
        }
        let filtered = cookies_without_aperios(val_str);
        if !filtered.is_empty() {
          serialized_headers.push((k.to_string(), filtered));
        }
        continue;
      }
      serialized_headers.push((k.to_string(), val_str.to_string()));
    }
  }
  // Forward this span's trace context to the backend (empty when OTLP is off).
  serialized_headers.extend(trace_headers);

  // A visitor-supplied request id is only adopted where the operator says the
  // header is trustworthy, and only in a shape that is safe to log and to
  // forward. Resolved once per visitor request, so every failover attempt
  // carries the same value.
  let adopted_request_id = (manage_request_id && state.config().request_id_trust_inbound)
    .then(|| {
      headers
        .get(&request_id_header)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| is_safe_request_id(v))
        .map(str::to_string)
    })
    .flatten();

  // The matching sites' request header edits, broadest first so the
  // narrowest has the last word, applied before the inspector capture so
  // replay and capture match what was sent.
  let serialized_headers = state.config().sites.request_headers(
    request_host.as_deref(),
    &uri_path_owned,
    serialized_headers,
  );

  // Capture (truncated) request data for the dashboard inspector before the
  // originals are moved into the tunnel message. Streamed bodies are not
  // captured (marked truncated, which also disables replay).
  let capture_req_headers = serialized_headers.clone();
  let (capture_req_body, capture_req_truncated) = if stream_request {
    (None, true)
  } else {
    use base64::prelude::*;
    if body_bytes.is_empty() {
      (None, false)
    } else if body_bytes.len() > CAPTURE_BODY_LIMIT {
      (
        Some(BASE64_STANDARD.encode(&body_bytes[..CAPTURE_BODY_LIMIT])),
        true,
      )
    } else {
      (Some(BASE64_STANDARD.encode(&body_bytes)), false)
    }
  };

  // Update traffic metrics once per visitor request, regardless of how many
  // failover attempts it takes.
  {
    let mut stats = state.stats.lock().await;
    stats.total_requests += 1;
    stats.total_bytes_transferred += body_bytes.len() as u64;
  }

  // 6. Dispatch and await the response, re-dispatching to another client while
  // failover allows it. Everything the five gates above produced travels as
  // one value; `_permit` deliberately does not, it stays here so the admission
  // slot is held for as long as this call runs.
  attempt::Attempt {
    state,
    method_str,
    uri_str,
    uri_path_owned,
    caller_ip,
    request_host,
    selected,
    canary,
    visitor,
    body_bytes,
    body_limit,
    stream_request,
    streamed_body,
    streamed_bytes,
    serialized_headers,
    cache_ctx,
    cache_single_flight,
    marks: attempt::Marks {
      start: start_time,
      client_ready_at,
      admitted_at,
      selected_at,
    },
    capture: attempt::Capture {
      req_headers: capture_req_headers,
      req_body: capture_req_body,
      req_truncated: capture_req_truncated,
    },
    request_id: attempt::RequestIdPolicy {
      header: request_id_header,
      manage: manage_request_id,
      adopted: adopted_request_id,
    },
  }
  .run()
  .await
}

/// The response a module's `Deny` asked for.
fn module_refusal(status: u16, body: String, headers: Vec<(String, String)>) -> Response {
  let code = StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN);
  let mut builder = Response::builder().status(code);
  for (k, v) in headers {
    builder = builder.header(k, v);
  }
  builder
    .body(Body::from(body))
    .unwrap_or_else(|_| (code, "Denied by module").into_response())
}

/// The module a site rule on this route needs and that is not running, if
/// any: `waf` for a site's `waf` rules, `rate-limit` for its `rate_limit`.
fn missing_site_module(state: &AppState, host: Option<&str>, path: &str) -> Option<&'static str> {
  let cfg = state.config();
  if cfg.sites.waf_on_route(host, path) && !state.modules.has_dynamic_module("waf") {
    return Some("waf");
  }
  if cfg.sites.rate_limit_for(host, path, None).is_some()
    && !state.modules.has_dynamic_module("rate-limit")
  {
    return Some("rate-limit");
  }
  None
}
