//! Applying one service declaration from a heartbeat.
//!
//! One pass of what the Ping loop does per entry: take a `ServiceDecl`, decide
//! field by field what this token actually permits, and write the result onto
//! that service. It is long because a declaration is wide, not because it does
//! several things.
//!
//! Extracted from `on_ping` on the measurement the file above records: the
//! loop body re-binds every field from its own `ServiceDecl`, so nothing of
//! the Ping's forty locals crosses into it. What does cross is named in the
//! signature, and the three `&mut Option<_>` are the decisions that cannot be
//! acted on under the `clients` write lock and are carried out to the caller.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use tracing::{info, warn};

use super::*;
use crate::protocol::ServiceDecl;
use crate::routing::{normalize_hostname_bind, normalize_path_bind};
use crate::state::ClientHandle;
use tokio::sync::Semaphore;

/// What a declaration decides that cannot be acted on where it is decided.
///
/// Both are settled under the `clients` write lock and need it released before
/// they can be carried out: pinning writes to the token store, and arming a
/// scaling record calls out to another one. Carried together rather than as
/// two loose out-parameters, which is also what says they are one kind of
/// thing.
#[derive(Default)]
pub(super) struct Deferred {
  /// A module asked for the whole connection to be refused, and why.
  pub(super) disconnect: Option<(String, String)>,
  /// The autoscaling block a service declared, with the binds it was for.
  pub(super) scaling: Option<ScalingBindCtx>,
}

impl ConnCtx {
  /// Applies one declaration to `handle`'s service at `service_index`.
  ///
  /// `protocol` is the one Ping field that is the *connection's* rather than a
  /// service's and is still needed here, for the version-skew warning.
  pub(super) fn apply_declaration(
    &self,
    handle: &mut ClientHandle,
    declaration: &ServiceDecl,
    service_index: usize,
    deferred: &mut Deferred,
    protocol: Option<u32>,
    device_key: Option<&str>,
  ) {
    let state = &self.state;
    let client_id = &self.client_id;
    let d0 = declaration.clone();
    let (
      service,
      service_custom_name,
      path_bind,
      hostname_bind,
      hostname_binds,
      max_concurrent,
      tcp,
      backend_healthy,
      backend_probed,
      priority,
      bandwidth_bps,
      public,
      server_side_target,
      visitor_auth,
      visitor_auth_methods,
      allowed_ips,
      tunnels,
      cache,
      cache_policy,
      resilience,
      no_capture,
      max_request_body,
      response_timeout,
      webhook_inbox,
      denied,
      scaling,
      connections,
      connections_min,
      connections_max,
      config_notes,
      metrics_labels,
    ) = (
      d0.service,
      d0.service_custom_name,
      d0.path_bind,
      d0.hostname_bind,
      d0.hostname_binds,
      d0.max_concurrent,
      d0.tcp,
      d0.backend_healthy,
      d0.backend_probed,
      d0.priority,
      d0.bandwidth_bps,
      d0.public,
      d0.server_side_target,
      d0.visitor_auth,
      d0.visitor_auth_methods,
      d0.allowed_ips,
      d0.tunnels,
      d0.cache,
      d0.cache_policy,
      d0.resilience,
      d0.no_capture,
      d0.max_request_body,
      d0.response_timeout,
      d0.webhook_inbox,
      d0.denied,
      d0.scaling,
      d0.connections,
      d0.connections_min,
      d0.connections_max,
      d0.config_notes,
      d0.metrics_labels,
    );
    // `*` is not a hostname but the ask for every hostname no other service
    // claims, so it is taken off the binds before they are normalized. Only a
    // token that may bind any hostname may ask for all of them.
    let is_star = |h: &str| h.trim() == "*";
    let wants_catch_all =
      hostname_bind.as_deref().is_some_and(is_star) || hostname_binds.iter().any(|h| is_star(h));
    let hostname_bind = hostname_bind.filter(|h| !is_star(h));
    let hostname_binds: Vec<String> = hostname_binds.into_iter().filter(|h| !is_star(h)).collect();
    let catch_all = wants_catch_all && handle.perms.hostname_allowed("*");
    handle.service_at_mut(service_index).catch_all = catch_all;
    handle.service_at_mut(service_index).serves_http = declaration.http;

    let normalized_path = path_bind.and_then(|b| normalize_path_bind(&b));
    let normalized_host = hostname_bind.and_then(|h| normalize_hostname_bind(&h));

    // Declared binds must be permitted by the token used to connect.
    if let Some(p) = normalized_path {
      if handle.perms.path_allowed(&p) {
        handle.service_at_mut(service_index).declared_path = Some(p);
      } else if self.notify_once(
        handle,
        service_index,
        declaration.service.as_deref(),
        format!("`path: {p}` was not applied: this client's token does not permit that path"),
      ) {
        warn!(
          "Client {} declared path bind {} not permitted by its token; ignored",
          client_id, p
        );
      }
    }
    if let Some(h) = normalized_host {
      if state.is_panel_hostname(&h) {
        if self.notify_once(
          handle,
          service_index,
          declaration.service.as_deref(),
          panel_refusal(&h),
        ) {
          warn!(
            "Client {} declared hostname bind {} which is a dashboard panel and serves nothing else; ignored",
            client_id, h
          );
        }
      } else if handle.perms.hostname_allowed(&h) {
        handle.service_at_mut(service_index).declared_hostname = Some(h);
      } else if self.notify_once(
        handle,
        service_index,
        declaration.service.as_deref(),
        hostname_refusal(&h),
      ) {
        warn!(
          "Client {} declared hostname bind {} not permitted by its token; ignored",
          client_id, h
        );
      }
    }
    // Additional multi-hostname binds: normalize and admit each
    // that the token permits (others are dropped with a warning).
    if !hostname_binds.is_empty() {
      let mut admitted = Vec::new();
      for raw in &hostname_binds {
        let Some(h) = normalize_hostname_bind(raw) else {
          continue;
        };
        if state.is_panel_hostname(&h) {
          if self.notify_once(
            handle,
            service_index,
            declaration.service.as_deref(),
            panel_refusal(&h),
          ) {
            warn!(
              "Client {} declared hostname bind {} which is a dashboard panel and serves nothing else; ignored",
              client_id, h
            );
          }
        } else if handle.perms.hostname_allowed(&h) {
          if !admitted.contains(&h) {
            admitted.push(h);
          }
        } else if self.notify_once(
          handle,
          service_index,
          declaration.service.as_deref(),
          hostname_refusal(&h),
        ) {
          warn!(
            "Client {} declared hostname bind {} not permitted by its token; ignored",
            client_id, h
          );
        }
      }
      handle.service_at_mut(service_index).declared_hostnames = admitted;
    }
    // The concurrency limit, which moves: `adaptive_concurrency` (#65)
    // lowers the announced number when the client's backend falls behind
    // and climbs back when it recovers, and the whole point of
    // announcing it is that the server acts on it.
    if let Some(n) = max_concurrent
      && n > 0
    {
      let service = handle.service_at_mut(service_index);
      match (
        service.inflight_limiter.clone(),
        service.max_concurrent_ceiling,
      ) {
        // First announcement on this connection: it is both the limit
        // and the ceiling the client may climb back to.
        (None, _) => {
          // Clamp to the semaphore's permit ceiling: a client
          // announcing an absurd limit must not panic Semaphore::new
          // (its max is below u32::MAX on 32-bit targets).
          let permits = (n as usize).min(Semaphore::MAX_PERMITS);
          service.max_concurrent = Some(permits as u32);
          service.max_concurrent_ceiling = Some(permits as u32);
          service.inflight_limiter = Some(Arc::new(Semaphore::new(permits)));
          info!(
            "Client {} announced concurrency limit: {}, excess requests will be queued",
            client_id, n
          );
        }
        (Some(limiter), Some(ceiling)) => {
          let enforced = service.max_concurrent.unwrap_or(ceiling);
          // Never above what this connection first asked for. The client
          // lowers a ceiling under pressure and climbs back towards it;
          // it does not raise one, and a peer that says otherwise is not
          // running the feature this is here to serve.
          let want = n.min(ceiling);
          let now = match want.cmp(&enforced) {
            std::cmp::Ordering::Equal => enforced,
            std::cmp::Ordering::Less => {
              // Forgetting takes at most what is free, so a shrink under
              // load takes fewer than it asked for. What it actually
              // took is the new limit: claiming the target would put a
              // number on screen the semaphore is not enforcing, and the
              // rest is taken next heartbeat, when requests have
              // finished and there are permits to take.
              let taken = limiter.forget_permits((enforced - want) as usize) as u32;
              enforced - taken
            }
            std::cmp::Ordering::Greater => {
              // Only ever handing back what was forgotten, which is what
              // keeps the limiter from ending up above the ceiling.
              limiter.add_permits((want - enforced) as usize);
              want
            }
          };
          if now != enforced {
            service.max_concurrent = Some(now);
            info!(
              "Client {} moved its concurrency limit from {} to {} (adaptive concurrency); \
                 dispatch follows it",
              client_id, enforced, now
            );
          }
        }
        // A limiter with no ceiling beside it is not a state anything
        // builds: both are written together above. Left alone rather
        // than guessed at, since inventing a ceiling here would be
        // inventing a limit the client never announced.
        (Some(_), None) => {}
      }
    }
    handle.service_at_mut(service_index).tcp_enabled = tcp;
    if handle.service_at(service_index).cache != cache {
      handle.service_at_mut(service_index).cache = cache;
      if cache {
        info!(
          "Client {} opted into the server-side response cache",
          client_id
        );
      }
    }
    if handle.service_at(service_index).cache_policy != cache_policy {
      handle.service_at_mut(service_index).cache_policy = cache_policy.clone();
    }
    // The service asked to be cached but the server's cache is
    // off, so the opt-in silently does nothing, warn once so the
    // operator can enable cache.enabled (or the owner can drop the
    // flag). Surfaced in the dashboard as a badge too.
    if cache
      && !state.config().cache_enabled
      && !handle.service_at(service_index).cache_ignored_warned
    {
      handle.service_at_mut(service_index).cache_ignored_warned = true;
      warn!(
        "Client {} requested response caching (cache.enabled) but the server cache is disabled (cache.enabled off); the opt-in is ignored",
        client_id
      );
      self.notify_once(
        handle,
        service_index,
        declaration.service.as_deref(),
        "`cache:` is not applied: this server's response cache is off (`cache.enabled`), so \
         nothing of this service is cached"
          .to_string(),
      );
    }
    if state.config().cache_enabled
      && !state.config().cache_persistent_enabled
      && cache_policy
        .as_ref()
        .is_some_and(aperio_config::ServiceCache::uses_persistent)
      && !handle
        .service_at(service_index)
        .persistent_cache_ignored_warned
    {
      handle
        .service_at_mut(service_index)
        .persistent_cache_ignored_warned = true;
      warn!(
        "Client {} requested persistent disk caching but cache.persistent.enabled is off; \
         entries will stay in memory when under cache.max_object_size",
        client_id
      );
      self.notify_once(
        handle,
        service_index,
        declaration.service.as_deref(),
        "`cache:` requested persistent disk storage, but this server's persistent cache is off \
         (`cache.persistent.enabled`), so entries stay in memory when under the memory object cap"
          .to_string(),
      );
    }
    if handle.service_at(service_index).max_request_body != max_request_body {
      handle.service_at_mut(service_index).max_request_body = max_request_body;
      if let Some(limit) = max_request_body {
        info!(
          "Client {} declared a request body cap of {} bytes; bigger uploads are rejected with 413 before dispatch",
          client_id, limit
        );
      }
    }
    if handle.service_at(service_index).response_timeout != response_timeout {
      handle.service_at_mut(service_index).response_timeout = response_timeout;
      if let Some(secs) = response_timeout {
        info!(
          "Client {} declared a per-service response timeout of {}s (overrides the global gateway response timeout)",
          client_id, secs
        );
      }
    }
    // Denied-redirect declaration: only well-formed absolute
    // http(s) URLs are honored; anything else stays stealth.
    let denied = denied
      .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
      .filter(|u| url::Url::parse(u).is_ok());
    if handle.service_at(service_index).denied != denied {
      if let Some(url) = &denied {
        info!(
          "Client {} declares a denied-visitor redirect: {}",
          client_id, url
        );
      }
      handle.service_at_mut(service_index).denied = denied;
    }
    // Parallel-connection count and the client's own record of
    // what it resolved differently: display-only, for the
    // dashboard's per-connection config view.
    handle.service_at_mut(service_index).connections = connections;
    handle.service_at_mut(service_index).connections_min = connections_min;
    handle.service_at_mut(service_index).connections_max = connections_max;
    handle.service_at_mut(service_index).capture = !no_capture;
    if handle.service_at(service_index).config_notes != config_notes {
      handle.service_at_mut(service_index).config_notes = config_notes;
    }
    // Sanitized on arrival rather than on the way out: a series, once
    // scraped, is in the metrics backend whatever the server does later.
    let metrics_labels = crate::metrics_labels::sanitize(&metrics_labels);
    if handle.service_at(service_index).metrics_labels != metrics_labels {
      handle.service_at_mut(service_index).metrics_labels = metrics_labels;
    }
    if handle.service_at(service_index).webhook_inbox != webhook_inbox {
      handle.service_at_mut(service_index).webhook_inbox = webhook_inbox;
      if webhook_inbox {
        info!(
          "Client {} opted into the webhook inbox: inbound POSTs are persisted for re-firing",
          client_id
        );
      }
    }
    if handle.service_at(service_index).resilience != resilience {
      handle.service_at_mut(service_index).resilience = resilience;
      if resilience {
        info!(
          "Client {} asked for serve-stale resilience: cached responses outlive its disconnects",
          client_id
        );
      }
    }
    // Serve-stale is served out of the response cache, for as long as the
    // server keeps a stale copy: with either missing, the client's
    // `cache.offline` keeps nothing, and its author would only find out on
    // the day the backend is down.
    if resilience && (!state.config().cache_enabled || state.config().cache_max_stale == 0) {
      self.notify_once(
        handle,
        service_index,
        declaration.service.as_deref(),
        if state.config().cache_enabled {
          "`cache.offline` is not applied: this server keeps no stale copy to serve \
           (`cache.max_stale` is 0)"
            .to_string()
        } else {
          "`cache.offline` is not applied: this server's response cache is off \
           (`cache.enabled`), so there is no copy to serve while the backend is down"
            .to_string()
        },
      );
    }
    if handle.service_at(service_index).tunnels != tunnels {
      info!(
        "Client {} declares {} bindable tunnel(s)",
        client_id,
        tunnels.len()
      );
      handle.service_at_mut(service_index).tunnels = tunnels;
    }
    // Log backend health transitions reported by the client's
    // own probe; the eligibility filter honours the flag.
    handle.service_at_mut(service_index).backend_probed = backend_probed;
    if handle.service_at(service_index).backend_healthy != backend_healthy {
      handle.service_at_mut(service_index).backend_healthy = backend_healthy;
      if backend_healthy {
        info!(
          "Client {} reports its backend is healthy again; back in routing",
          client_id
        );
      } else {
        warn!(
          "Client {} reports its backend as unhealthy; excluded from routing (tunnel stays connected)",
          client_id
        );
      }
    }
    if handle.service_at(service_index).priority != priority {
      info!(
        "Client {} announced load-balancing priority {}",
        client_id, priority
      );
      handle.service_at_mut(service_index).priority = priority;
    }
    // Announced link capacity feeds the writer task's shaper.
    let announced_bw = bandwidth_bps.unwrap_or(0);
    if handle
      .service_at(service_index)
      .bandwidth_bps
      .swap(announced_bw, Ordering::Relaxed)
      != announced_bw
      && announced_bw > 0
    {
      info!(
        "Client {} announced a bandwidth limit of {} bytes/s; pacing outgoing frames",
        client_id, announced_bw
      );
    }
    if service.is_some() {
      handle.service_at_mut(service_index).service_name = service;
      handle.service_at_mut(service_index).service_custom_name = service_custom_name;
    }
    // Public declaration: honored only when the token permits
    // publishing public services.
    let effective_public = public && handle.perms.allow_public;
    if public
      && !handle.perms.allow_public
      && !handle.service_at(service_index).public_denied_warned
    {
      handle.service_at_mut(service_index).public_denied_warned = true;
      warn!(
        "Client {} declared itself public but its token does not permit publishing public services; keeping the visitor auth gate",
        client_id
      );
      self.notify(
        declaration.service.as_deref(),
        "`access: public` was not applied: this client's token does not permit publishing \
         public services, so the server's visitor gate stays on"
          .to_string(),
      );
    }
    if handle.service_at(service_index).public != effective_public {
      handle.service_at_mut(service_index).public = effective_public;
      if effective_public {
        info!(
          "Client {} serves public traffic: the visitor auth gate is skipped for its routes",
          client_id
        );
      }
    }
    // Served from this server rather than relayed: the token has to allow the
    // asking and the operator's `server_side_targets:` has to allow the
    // address, and both are checked every heartbeat rather than once, so a
    // list edited under a live connection takes effect on the next beat.
    //
    // A refusal excludes the service from routing instead of relaying it.
    // Relaying looks like the kind thing to do and is not: a client asks for
    // this when the *server* can reach the target and it cannot, so the
    // fallback would serve errors from a backend nobody can see, and the
    // operator would be reading a connection failure instead of the
    // permission problem that caused it.
    {
      let refusal = match &server_side_target {
        None => None,
        Some(_) if !handle.perms.allow_server_side => Some(
          "its token does not allow being served from the server (allow_server_side)".to_string(),
        ),
        Some(target) => {
          crate::outbound::server_side_allows(&state.config().server_side_targets, target).err()
        }
      };
      let service = handle.service_at_mut(service_index);
      let was_refused = service.server_side_refused.is_some();
      match (&server_side_target, &refusal) {
        (Some(target), None) => {
          if service.server_side_target.as_deref() != Some(target.as_str()) {
            info!(
              "Client {} serves {} from this server: requests go straight to the target, not \
               over the tunnel",
              client_id, target
            );
          }
          service.server_side_target = Some(target.clone());
          service.server_side_refused = None;
        }
        (Some(target), Some(why)) => {
          service.server_side_target = None;
          service.server_side_refused = Some(why.clone());
          if !was_refused {
            warn!(
              "Client {} asked this server to reach {} itself and it is refused ({}); the \
               service is not routed, because a client that asks for this usually cannot reach \
               the target either",
              client_id, target, why
            );
          }
          let (target, why) = (target.clone(), why.clone());
          self.notify_once(
            handle,
            service_index,
            declaration.service.as_deref(),
            format!(
              "`server_side` is refused for {target}: {why}. The service is not routed until \
               that changes or `server_side` is taken off it"
            ),
          );
        }
        (None, _) => {
          service.server_side_target = None;
          service.server_side_refused = None;
        }
      }
    }
    // Client-declared visitor password override: honored only
    // when the token may control the visitor gate (same
    // permission as `public`) and the value is a well-formed
    // "user:password". None/empty clears any previous override.
    let requested_auth = visitor_auth
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string);
    let effective_auth = match requested_auth {
      Some(_) if !handle.perms.allow_public => {
        if !handle.service_at(service_index).visitor_auth_denied_warned {
          handle
            .service_at_mut(service_index)
            .visitor_auth_denied_warned = true;
          warn!(
            "Client {} declared a visitor password but its token does not permit controlling the visitor gate; ignoring it",
            client_id
          );
          self.notify(
            declaration.service.as_deref(),
            "`access:` was not applied: this client's token does not permit controlling the \
             visitor gate, so the server's own gate applies"
              .to_string(),
          );
        }
        None
      }
      Some(ref creds) if !crate::routing::valid_visitor_creds(creds) => {
        if !handle.service_at(service_index).visitor_auth_denied_warned {
          handle
            .service_at_mut(service_index)
            .visitor_auth_denied_warned = true;
          warn!(
            "Client {} declared an invalid visitor password (expected user:password); ignoring it",
            client_id
          );
        }
        None
      }
      other => other,
    };
    // The full policy, when the client sent one. Same permission as the
    // scalar and as `public`, and the same silent-drop rule: a method
    // this build does not know, or one a client has no business
    // declaring, is dropped rather than guessed at, and the methods
    // beside it stay in force.
    let declared_policy = visitor_auth_methods.as_ref().and_then(|specs| {
      if !handle.perms.allow_public {
        // Said out loud, like the scalar case beside it. The handshake
        // already refused this connection the right to declare a gate (it
        // announced an empty list), so a client that is up to date is not
        // serving this route at all; a client that sent one anyway is
        // reading an announcement it should have refused on, and the
        // reason belongs in the operator's log either way.
        if !handle.service_at(service_index).visitor_auth_denied_warned {
          handle.service_at_mut(service_index).visitor_auth_denied_warned = true;
          warn!(
            "Client {} declared a visitor-auth policy but its token does not permit controlling the visitor gate; ignoring it",
            client_id
          );
          self.notify(
            declaration.service.as_deref(),
            "`access:` was not applied: this client's token does not permit controlling the \
             visitor gate, so the server's own gate applies"
              .to_string(),
          );
        }
        return None;
      }
      let usable: Vec<aperio_config::AuthMethodSpec> = specs
        .iter()
        .filter(|spec| {
          CLIENT_DECLARABLE_METHODS.contains(&spec.method.trim().to_ascii_lowercase().as_str())
        })
        .cloned()
        .collect();
      if usable.len() != specs.len() && !handle.service_at(service_index).visitor_auth_denied_warned {
        handle.service_at_mut(service_index).visitor_auth_denied_warned = true;
        warn!(
          "Client {} declared a visitor-auth method this server does not accept from a client; ignoring it",
          client_id
        );
        let dropped: Vec<&str> = specs
          .iter()
          .map(|spec| spec.method.trim())
          .filter(|m| !CLIENT_DECLARABLE_METHODS.contains(&m.to_ascii_lowercase().as_str()))
          .collect();
        self.notify(
          declaration.service.as_deref(),
          format!(
            "`access:` method(s) not applied: {} cannot be declared by a client on this \
             server; the other methods stay in force",
            dropped.join(", ")
          ),
        );
      }
      (!usable.is_empty())
        .then(|| {
          // `true`: these specs arrived over the tunnel, so a `jwks_url`
          // among them is a destination a client chose for this server to
          // fetch, and is fenced as one.
          crate::visitor_auth::Policy::compile_from(
            &aperio_config::AuthSetting::Any(usable),
            true,
          )
        })
        .filter(|p| p.gates() || p.admits_everyone())
    });
    if handle.service_at(service_index).visitor_auth_policy != declared_policy {
      if let Some(ref p) = declared_policy {
        info!(
          "Client {} gates its service with method(s): {}",
          client_id,
          p.method_names().join(", ")
        );
      }
      handle.service_at_mut(service_index).visitor_auth_policy = declared_policy;
    }
    if handle.service_at(service_index).visitor_auth != effective_auth {
      let now_set = effective_auth.is_some();
      handle.service_at_mut(service_index).visitor_auth = effective_auth;
      if now_set {
        info!(
          "Client {} gates its service behind a client-set visitor login",
          client_id
        );
      }
    }
    // A service nothing routes to, said once per connection and to the
    // client: a catch-all its token may not claim, or no hostname at all.
    // Naming no hostname used to mean every unclaimed one; now it means none,
    // and the client is the one that has to find out.
    if !handle.service_at(service_index).route_noticed {
      let service = handle.service_at(service_index);
      let unrouted =
        service.serves_http && !service.catch_all && service.effective_hostnames().is_empty();
      let message = if wants_catch_all && !catch_all {
        Some(
          "`hostname: \"*\"` was not applied: this client's token is limited to particular \
           hostnames, and every hostname is more than it may claim"
            .to_string(),
        )
      } else if unrouted {
        Some(
          "nothing routes to this service: it names no hostname and none was granted. Write \
           `hostname: \"*\"` to serve every hostname no other service claims, or a hostname \
           of its own"
            .to_string(),
        )
      } else {
        None
      };
      if let Some(message) = message {
        handle.service_at_mut(service_index).route_noticed = true;
        warn!("Client {}: {}", client_id, message);
        self.notify(declaration.service.as_deref(), message);
      }
    }
    // Who decides this service's route, said once per connection. A site's
    // `access` covering it is the operator's word and wins over the
    // service's own, which a client author would otherwise go on editing
    // without effect; say so to them, not only in this log.
    let site_host = {
      let service = handle.service_at(service_index);
      let path = service.declared_path.as_deref().unwrap_or("/");
      let cfg = state.config();
      service
        .declared_hostname
        .iter()
        .chain(service.declared_hostnames.iter())
        .find(|h| cfg.sites.access_for(Some(h), path).is_some())
        .cloned()
    };
    let declares_access = {
      let service = handle.service_at(service_index);
      service.visitor_auth.is_some() || service.visitor_auth_policy.is_some() || service.public
    };
    if !handle.service_at(service_index).ungated_warned
      && let Some(host) = site_host
    {
      handle.service_at_mut(service_index).ungated_warned = true;
      if declares_access {
        info!(
          "Client {} declares `access:` for {}, where a site's `access` decides who may reach it",
          client_id, host
        );
        self.notify(
          declaration.service.as_deref(),
          format!(
            "`access:` is not what decides who reaches {host}: the server's site for it sets \
             `access`, which wins over what a client declares"
          ),
        );
      }
    }
    // The service nothing gates, said once per connection. Under `access:
    // deny` it is refused, and the client is told which line opens it; under
    // the default, `aperio`, its visitors sign in; under an open default it is
    // reachable by anyone, and the log says so.
    //
    // Only a service with a web target is told. The gate stands in front of
    // HTTP routes, so a carrier of tunnels or messages has nothing a visitor
    // reaches, and telling it to write `access: public` would ask for a line
    // that opens nothing and that its author should not write.
    if !handle.service_at(service_index).ungated_warned
      && handle.service_at(service_index).serves_http
      && !declares_access
      && !state.config().visitor_auth.gates()
    {
      handle.service_at_mut(service_index).ungated_warned = true;
      if state.config().default_access == crate::settings::DefaultAccess::Deny {
        // The one message that turns "the site went dark after we
        // upgraded" from an afternoon into a minute. It fires where the
        // cause is, on the connection whose service is being refused,
        // and it names the line to write rather than the state it found.
        warn!(
          "Client {} declares no gate and is not declared open, so its traffic is refused (the server's `access` is `deny`). Write `access: public` on the service if it is meant to be reachable by anyone, or give it an `access:` method.",
          client_id
        );
        self.notify(
          declaration.service.as_deref(),
          "visitors are refused: this service declares no `access:` and the server is closed \
           by default (its `access` is `deny`), so it answers as an unclaimed hostname does. \
           Write `access: public` if it is meant to be reachable by anyone, or an `access:` method."
            .to_string(),
        );
      } else if state.config().default_access == crate::settings::DefaultAccess::Aperio {
        info!(
          "Client {} declares no `access:`, so its visitors are asked for this server's own sign-in (the server's `access` is `aperio`)",
          client_id
        );
      } else {
        warn!(
          "Client {} serves traffic that nothing gates: the server's `access` is `public` and the service declares no `access:`, so it is reachable by anyone. Declare it (an `access:` method, or `access: public`), or set the server's `access` to `deny` to refuse what nothing declares.",
          client_id
        );
      }
    }
    // Client-declared visitor IP allowlist. Purely restrictive
    // (it can only narrow who reaches the client), so no token
    // permission is required; invalid entries are dropped so a
    // typo can never widen access.
    let mut effective_ips: Vec<String> = allowed_ips
      .iter()
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty())
      .collect();
    let dropped: Vec<String> = effective_ips
      .iter()
      .filter(|e| !crate::auth::valid_ip_entry(e))
      .cloned()
      .collect();
    effective_ips.retain(|e| crate::auth::valid_ip_entry(e));
    if !dropped.is_empty() && !handle.service_at(service_index).allowed_ips_invalid_warned {
      handle
        .service_at_mut(service_index)
        .allowed_ips_invalid_warned = true;
      warn!(
        "Client {} declared allowed_ips with invalid entries; dropping them",
        client_id
      );
      self.notify_once(
        handle,
        service_index,
        declaration.service.as_deref(),
        format!(
          "`allowed_ips` entries {} are not addresses or CIDRs and were dropped; the others stay \
           in force",
          dropped.join(", ")
        ),
      );
    }
    if handle.service_at(service_index).allowed_ips != effective_ips {
      if !effective_ips.is_empty() {
        info!(
          "Client {} restricts visitors to {:?}",
          client_id, effective_ips
        );
      }
      handle.service_at_mut(service_index).allowed_ips = effective_ips;
    }
    if protocol.is_some() {
      handle.client_protocol = protocol;
    }
    // Dynamic module declaration hooks (`CAP_CLIENT_DECLARE`, e.g. guard-pinning,
    // guard-canary, custom 3rd-party service policies).
    let mod_decl = aperio_sdk::types::DeclareView {
      client_id: client_id.clone(),
      client_ip: handle.client_ip.clone(),
      org_id: handle.perms.org_id.clone(),
      token_id: handle.perms.token_id.clone(),
      token_name: handle.perms.token_name.clone(),
      device_key: device_key.map(str::to_string),
      service_name: declaration.service.clone(),
      hostnames: handle
        .service_at(service_index)
        .effective_hostnames()
        .into_iter()
        .cloned()
        .collect(),
      path: handle
        .service_at(service_index)
        .effective_path_bind()
        .cloned(),
      public: handle.service_at(service_index).public,
      canary_token: false,
      module_config: if declaration.modules.is_empty() {
        serde_json::Value::Null
      } else {
        serde_json::to_value(&declaration.modules).unwrap_or(serde_json::Value::Null)
      },
    };
    for (mod_id, decision) in state.modules.run_client_declare(&mod_decl) {
      match decision {
        aperio_sdk::types::DeclareDecision::Allow => {}
        aperio_sdk::types::DeclareDecision::Notice { message } => {
          self.notify_once(
            handle,
            service_index,
            declaration.service.as_deref(),
            format!("[{mod_id}] {message}"),
          );
        }
        aperio_sdk::types::DeclareDecision::Disconnect { reason } => {
          if deferred.disconnect.is_none() {
            deferred.disconnect = Some((mod_id.clone(), reason));
          }
        }
        aperio_sdk::types::DeclareDecision::Veto { reason } => {
          warn!(
            "Client {} service vetoed by module `{}`: {}",
            client_id, mod_id, reason
          );
          handle.service_at_mut(service_index).policy_conflict =
            Some(format!("[{mod_id}] {reason}"));
          self.notify_once(
            handle,
            service_index,
            declaration.service.as_deref(),
            format!("[{mod_id}] {reason}"),
          );
        }
      }
    }
    if let Some(ref declared_scaling) = scaling {
      deferred.scaling = Some((
        declared_scaling.clone(),
        // The declaring service's own binds, not the connection's
        // union: an autoscaling record is armed per hostname of the
        // service that asked for it.
        handle
          .service_at(service_index)
          .effective_hostnames()
          .into_iter()
          .cloned()
          .collect::<Vec<String>>(),
        handle
          .service_at(service_index)
          .effective_path_bind()
          .cloned(),
        handle.perms.org_id.clone(),
        handle.perms.token_id.clone(),
        service_index,
      ));
    }
  }
}

/// What a client is told about a hostname a dashboard panel owns.
fn panel_refusal(host: &str) -> String {
  format!(
    "`hostname: {host}` is not served: it is a dashboard panel, which serves the dashboard and nothing else"
  )
}

/// What a client is told about a hostname its token does not grant.
fn hostname_refusal(host: &str) -> String {
  format!("`hostname: {host}` was not applied: this client's token does not permit that hostname")
}
