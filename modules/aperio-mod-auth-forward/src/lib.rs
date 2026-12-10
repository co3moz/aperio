//! Official Aperio dynamic module: `auth-forward`, the `forward` visitor-auth
//! method.
//!
//! What nginx spells `auth_request` and Traefik spells ForwardAuth: before
//! a request is dispatched, an endpoint the operator runs is asked about it.
//! It is the escape hatch that lets the method set stay closed: anything
//! deliberately left out of it, LDAP, SAML, a rule nobody anticipated, is
//! thirty lines behind this URL, in a process that is not Aperio's, with a
//! contract that is two HTTP messages rather than an ABI.
//!
//! The five things this method *is*:
//!
//! 1. **Which headers cross.** To the endpoint: the original method, protocol,
//!    host, path and the visitor's address, as the `X-Forwarded-*` names that
//!    pattern already uses, plus the request headers the operator names,
//!    defaulting to `cookie` and `authorization`. Back from it: only the
//!    response headers the operator names, empty by default, because that
//!    list is how an identity is delivered and an open one is how it becomes
//!    a header injection.
//! 2. **A timeout refuses.** An auth gate that opens when its check is
//!    unreachable is not a gate, so the endpoint's availability becomes the
//!    route's, and that is the trade being made rather than an accident.
//! 3. **The verdict is cacheable**, keyed on everything the question carries,
//!    because a round trip per request is unusable on anything busy and a key
//!    made of less than the answer depends on is willing to be wrong.
//! 4. **The destination is an outbound callback**: a server-side endpoint is
//!    asked through the host's outbound policy, and one on a client's network
//!    (`via: client`) through the connection the host picked, never dialed.
//! 5. **A refusal is the endpoint's own answer**, relayed, so it can send a
//!    browser to a login of its own instead of being flattened into a 401.

use aperio_sdk::prelude::*;

pub mod forward;

use forward::{Forward, ForwardConfig};

pub struct AuthForwardModule {
  host: Host,
  forward: Forward,
}

impl AperioPlugin for AuthForwardModule {
  const ID: &'static str = "auth-forward";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_VISITOR_GATE;

  fn new(host: Host) -> Self {
    Self {
      host,
      forward: Forward::default(),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description:
        "The `forward` visitor-auth method: an endpoint, server-side or on a client's network, decides"
          .to_string(),
      requires: Vec::new(),
      settings_schema: None,
      ui: None,
      ui_slots: Vec::new(),
      routes: Vec::new(),
      i18n: Default::default(),
    }
  }

  fn on_gate(&self, req: &GateRequest) -> GateVerdict {
    if req.method_name != "forward" {
      return GateVerdict::Pass;
    }
    let Ok(cfg) = serde_json::from_value::<ForwardConfig>(req.config.clone()) else {
      self.host.warn(
        "auth-forward",
        "a `forward` method arrived unreadable; refusing",
      );
      return forward::refusal();
    };
    let warn = |msg: &str| self.host.warn("auth-forward", msg);
    self.forward.decide(
      &cfg,
      req,
      &|r| self.host.http_request(r),
      &|a| self.host.ask_client(a),
      &warn,
    )
  }
}

aperio_export_module!(AuthForwardModule);
