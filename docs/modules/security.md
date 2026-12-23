# Security Modules

Optional defense-in-depth modules.

---

## `waf`

**What it does:** Evaluates every site's `waf` rules (path, method and header patterns answer `403`; a `max_body` rule answers `413` for a larger body) and its own global rules from `modules.config.waf`, before requests reach your backend. The server enforces no waf rule itself: a route that site rules cover while this module is not running is answered `503` rather than served unprotected. `security.denied_ips` and per-service `allowed_ips` are the server's own and apply with or without this module.

**Enable:** `aperio-server module enable waf`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [waf]
  security:
    denied_ips: ["198.51.100.0/24"]
  sites:
    - hostname: "*"
      waf:
        - path: "^/(\\.git|wp-admin)"
        - header: { name: user-agent, regex: "(?i)sqlmap|nikto" }
    - hostname: api.example.com
      path: /upload
      waf:
        - methods: [POST, PUT]
          max_body: 1MB
```

---

## `guard-pinning`

**What it does:** Pins only while `security.token_pinning` is on or the module has a `modules.config.guard-pinning` of its own; loaded and unconfigured, it pins nothing. Binds each tunnel token to the first client machine's `device_key` (trust-on-first-use). A client that presents a different key, or none, has its connection closed and is audited as `token_pin_mismatch`. Rotating or revoking a token drops its pin, so the next machine to connect with it pins. `security.token_pinning: true` also refuses clients that announce no device key; with that setting on and this module not loaded, the server refuses dynamic-token clients instead of admitting them unpinned. The pins are listed (and cleared) under `/aperio/api/modules/guard-pinning`.

**Enable:** `aperio-server module enable guard-pinning`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [guard-pinning]
  security:
    token_pinning: true
```

In containers, pass a persistent `APERIO_DEVICE_KEY` environment variable so restarts keep the same device identity.

---

## `guard-canary`

**What it does:** Supports decoy canary tokens (using one immediately raises `canary_tripped`), token expiry early warnings (`security.token_expiry_warning`), and new-IP alerts (`token_new_ip`).

**Enable:** `aperio-server module enable guard-canary`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [guard-canary]
  security:
    token_expiry_warning: 7d
```

---

## `guard-stealth`

**What it does:** Masks closed (`access: deny`) and IP-fenced routes behind the exact same `504 Nothing is published at this address` response as unclaimed hostnames so private services cannot be enumerated.

**Enable:** `aperio-server module enable guard-stealth`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [guard-stealth]
  access: deny
```

---

## `guard-strict`

**What it does:** Enforces a strict operational posture: requires `allow_public` on tokens to set `access:`, requires multi-client policy agreement, enables escalating login lockout, requires recent re-auth for security settings, and enforces `security.admin_allowed_ips`.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml`):**

```yaml
settings:
  security:
    admin_allowed_ips: ["10.0.0.0/8", "203.0.113.7"]
    login_lockout: { threshold: 5, duration: 60s }   # the default
```

---

## `guard-outbound`

**What it does:** Protects against SSRF on server-initiated callbacks (webhooks, autoscaling, JWKS, `forward` auth, OIDC, ACME) via `outbound.allowlist`, `outbound.block_private`, and optional egress proxy.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml`):**

```yaml
settings:
  outbound:
    block_private: true
    allowlist: ["hooks.slack.com", "api.provider.example"]
```

---

**Back to:** [Module Catalog](README.md) | [03. Modules](../03-modules.md)
