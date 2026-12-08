# Security Modules

Optional defense-in-depth modules. All six are bundled together in the `@hardened` meta-pack (`aperio-server module enable @hardened`).

---

## `waf`

**What it does:** Evaluates regex firewall rules (path, method, header, `max_body`), global `security.denied_ips`, and per-service visitor `allowed_ips` before requests reach your backend. Included in `@minimal-prod` and `@hardened`.

**Enable:** `aperio-server module enable waf`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [sites, waf]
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

**What it does:** Binds each tunnel token to the first client machine's `device_key` (trust-on-first-use). Connections from another machine are refused and audited as `token_pin_mismatch`. Included in `@hardened`.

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

**What it does:** Supports decoy canary tokens (using one immediately raises `canary_tripped`), token expiry early warnings (`security.token_expiry_warning`), and new-IP alerts (`token_new_ip`). Included in `@hardened`.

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

**What it does:** Masks closed (`access: deny`) and IP-fenced routes behind the exact same `504 Nothing is published at this address` response as unclaimed hostnames so private services cannot be enumerated. Included in `@hardened`.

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

**What it does:** Enforces a strict operational posture: requires `allow_public` on tokens to set `access:`, requires multi-client policy agreement, enables escalating login lockout, requires recent re-auth for security settings, and enforces `security.admin_allowed_ips`. Included in `@hardened`.

**Enable:** `aperio-server module enable guard-strict`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [guard-strict]
  security:
    admin_allowed_ips: ["10.0.0.0/8", "203.0.113.7"]
    login_lockout: true
```

---

## `guard-outbound`

**What it does:** Protects against SSRF on server-initiated callbacks (webhooks, autoscaling, JWKS, `forward` auth, OIDC, ACME) via `outbound.allowlist`, `outbound.block_private`, and optional egress proxy. Included in `@hardened`.

**Enable:** `aperio-server module enable guard-outbound`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [guard-outbound]
  outbound:
    block_private: true
    allowlist: ["hooks.slack.com", "api.provider.example"]
```

---

**Back to:** [Module Catalog](README.md) | [03. Modules](../03-modules.md)
