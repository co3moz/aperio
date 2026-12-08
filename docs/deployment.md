# Deployment

Install `aperio-server` and `aperio-client` in production, terminate HTTPS directly or behind a proxy, harden the deployment, restore backups, and upgrade safely across minor releases.

## At a Glance

| Aspect | Value |
| --- | --- |
| **Distribution** | Single server image line (`ghcr.io/co3moz/aperio-server:<version>`) + `.deb`/`.rpm` + Homebrew/Scoop + `aperio-modules-<target>` archives |
| **Linux runtime** | Dynamic `glibc` (`linux-gnu`, `debian:bookworm-slim` container) to load `.so` modules via `dlopen` |
| **HTTPS layer** | Built-in `tls` module (PEM hot-reload + ACME TLS-ALPN-01) or reverse proxy / CDN (`proxy.trusted`) |
| **Health probes** | `/aperio/healthz` (liveness) and `/aperio/readyz` (`503` during drain) |

## How It Works

```mermaid
flowchart LR
  Internet["Visitors (HTTPS :443)"] --> Edge{"TLS Termination"}
  Edge -- "Option A: Built-in tls module" --> Srv["aperio-server (Single Writer SQLite)"]
  Edge -- "Option B: Nginx / Caddy / Traefik / CDN" --> Srv
  Srv --- Vol["Persistent Volume (/app/data: aperio.db, modules/, cache/, tls/)"]
  Sidecar["aperio-client (Sidecar / Host)"] -- "WSS :443" --> Edge
```

- **Single writer per data directory:** `aperio.db` uses SQLite WAL, so run `aperio-server` as one active replica (a single-replica `StatefulSet` in Kubernetes). Use `APERIO_REUSEPORT=1` on Unix for zero-downtime in-place restarts.
- **Same-minor protocol pairing:** `aperio-server` and `aperio-client` must match on `major.minor` (for example `0.14.x` with `0.14.y`); mismatched peers receive `426` naming both versions and reconnect automatically once upgraded.

## Quick Setup

1. **Docker with persistent volume and hardened modules:**
   ```bash
   docker run -d --name aperio-server \
     -p 80:8080 -p 443:443 \
     -e APERIO_SERVER_TOKEN="$(openssl rand -hex 32)" \
     -e APERIO_MODULES="@hardened,tls,cache" \
     -v "$(pwd)/data:/app/data" \
     ghcr.io/co3moz/aperio-server:<version>
   ```
2. **Verify health probes:**
   ```bash
   curl -fsS http://127.0.0.1:8080/aperio/readyz
   # -> OK
   ```

## Installing

### Packages and systemd (`.deb`, `.rpm`, Homebrew, Scoop)

Every release ships `amd64`/`arm64` `.deb` and `.rpm` packages, Homebrew formulas, Scoop manifests, and `aperio-modules-<target>` archives:

```bash
sudo dpkg -i aperio-server_<version>_amd64.deb      # or: sudo rpm -i aperio-server-<version>-1.x86_64.rpm
brew install --formula https://github.com/co3moz/aperio/releases/latest/download/aperio-client.rb
scoop install https://github.com/co3moz/aperio/releases/latest/download/aperio-client.json
```

| Path | Purpose |
| --- | --- |
| `/usr/bin/aperio-server`, `/usr/bin/aperio-client` | Installed binaries |
| `/usr/lib/systemd/system/aperio-server.service`, `aperio-client@.service` | Hardened `systemd` units (`aperio` user, `ProtectSystem=strict`) |
| `/etc/aperio/aperio-server.env`, `server-init.yaml`, `aperio-client.yaml.example` | Boot env (`0640 root:aperio`), init seed, and client template (never overwritten on upgrade) |
| `/var/lib/aperio`, `/var/lib/aperio-client/<instance>` | Persistent state (`aperio.db`, `modules/`, `cache/`, client IDs) |

```bash
sudoedit /etc/aperio/aperio-server.env              # set APERIO_SERVER_TOKEN (and optional APERIO_MODULES)
sudo systemctl enable --now aperio-server

sudo install -o root -g aperio -m 0640 /etc/aperio/aperio-client.yaml.example /etc/aperio/myapp.yaml
sudoedit /etc/aperio/myapp.yaml
sudo systemctl enable --now aperio-client@myapp
```

Moving `APERIO_DATA_DIR` under the systemd sandbox requires a drop-in override:

```ini
# sudo systemctl edit aperio-server
[Service]
Environment=APERIO_DATA_DIR=/srv/aperio
ReadWritePaths=/srv/aperio
```

### Kubernetes (Helm Chart and Client Sidecar)

Deploy the server via the chart in [`tools/charts/aperio-server`](../tools/charts/aperio-server/) (single-replica StatefulSet):

```bash
kubectl create secret generic aperio-token --from-literal=token="$(openssl rand -hex 32)"
helm install aperio ./tools/charts/aperio-server --set existingSecret=aperio-token \
  --set image.tag=<version> --set ingress.enabled=true --set ingress.hosts[0].host=tunnel.example.com
```

- Pass `initSettings:` for first-start seed config and `extraEnv` for `APERIO_MODULES`. Roll later config changes via `/aperio/api/import`.
- Run `aperio-client` as a **sidecar** in workload pods so `127.0.0.1` reaches the app with no Kubernetes Service or Ingress; scaling replicas scales tunnel capacity automatically:
  ```yaml
  - name: aperio-client
    image: ghcr.io/co3moz/aperio-client:<version>
    env:
      - { name: APERIO_SERVER_URL, value: https://tunnel.example.com }
      - { name: APERIO_TARGET, value: http://127.0.0.1:3000 }
      - { name: APERIO_HOSTNAME, value: app.example.com }
      - { name: APERIO_ACCESS, value: public }
      - name: APERIO_SERVER_TOKEN
        valueFrom: { secretKeyRef: { name: aperio-client-token, key: token } }
  ```

## In Front of the Server

Never expose the plain HTTP `PORT` directly on the public internet. Choose either built-in HTTPS or a reverse proxy/CDN:

### Option A: Built-In HTTPS (`tls` Module)

**Module:** `tls` (optional, included in `@minimal-prod`).

```yaml
settings:
  tls:
    enabled: true
    redirect_http: true
    acme:
      enabled: true
      email: ops@example.com
      hostnames: [tunnel.example.com]
```

- **Startup setting:** Save `tls` settings and restart (requires port 443 binding via `CAP_NET_BIND_SERVICE` or container `-p 443:443`).
- **ACME TLS-ALPN-01:** Validates directly on port 443 (no port 80 or DNS API needed). Wildcard certs come from `tls.certificates` PEM files (auto-reloaded on change).
- **On-demand issuance:** `tls.acme.on_demand` (on by default) issues certs on first HTTPS visit for connected client hostnames and org panels (max 20/hour; random subdomains excluded; stored in `<data_dir>/tls/` and renewed 30 days early; audited as `tls_certificate_issued`/`tls_certificate_failed`). Test against Let's Encrypt staging first.
- **HTTPS clients:** With `tls.redirect_http`, point clients at `https://` (`ws://` upgrades return `426` naming `wss://`), and `security.secure_cookies` defaults to on.

### Option B: Reverse Proxy or CDN

Set `proxy.trusted` to your proxy/CDN CIDR ranges so visitor IPs resolve safely from `X-Forwarded-For`, or set `proxy.real_ip_header` (for example `CF-Connecting-IP`). For dynamic runtime hostnames with Caddy or Traefik, see [Behind a dynamic edge proxy](integrations.md#behind-a-dynamic-edge-proxy).

> [!WARNING]
> Never enable `proxy.trust` or trust forwarding headers when the server is directly reachable without a proxy; visitors could spoof their source IP and bypass rate limits or `allowed_ips`.

## Before Going Live

- [ ] **Modules:** Enable `@hardened` (and `@observability` if needed); disable `inspector` and `topology` on lean edge nodes.
- [ ] **Credentials:** 32-byte random `APERIO_SERVER_TOKEN`, scoped client tokens, named users with least privilege, TOTP/passkeys for admins, and seeded canary tokens (`guard-canary`).
- [ ] **HTTPS & admin fence:** HTTPS terminated (built-in `tls` or proxy), `security.secure_cookies: true`, and `security.admin_allowed_ips` restricted to your operator network.
- [ ] **Access & limits:** Decide between default `access: aperio` and strict `access: deny`; tune `limits.ip_rate`, `limits.concurrent_requests`, `limits.request_body`, and keep `security.login_lockout` on.
- [ ] **Outbound SSRF fence:** Set `outbound.allowlist` or `outbound.block_private` (`guard-outbound`) on multi-tenant servers.
- [ ] **Backups & monitoring:** Configure `retention`, off-box encrypted `backup`, webhooks on `canary_tripped`/`token_new_ip`/`alert_triggered`/`disk_usage_warning`, Prometheus scraping, and off-host `audit.jsonl` verification.
- [ ] **Startup check:** Run `aperio-server settings show` and confirm the startup log has no `ulimit -n` / `LimitNOFILE` or container memory warnings.

## Restoring a Backup

1. Stop `aperio-server`.
2. Move existing `aperio.db`, `aperio.db-wal`, and `aperio.db-shm` aside.
3. Decrypt the snapshot directly to `$APERIO_DATA_DIR/aperio.db` and ensure **no `-wal` or `-shm` file remains beside it**:
   ```bash
   aperio-server backup decrypt <snapshot> "$APERIO_DATA_DIR/aperio.db"
   ```
4. Restore file ownership (`aperio:aperio` on systemd packages), start the server, and verify clients/tokens.

## Upgrading

1. Read [CHANGELOG.md](../CHANGELOG.md) for entries marked **Breaking**.
2. Export settings and validate them against the new binary with `aperio-server check`.
3. Back up `aperio.db`.
4. Upgrade `aperio-server` (with `APERIO_REUSEPORT=1` on Unix, start the new process before sending `SIGTERM` to the old one for zero-downtime drain).
5. On a minor release, upgrade all `aperio-client` instances right after; refused clients retry automatically until paired.
6. Run `aperio-server audit verify` and verify clients reconnected.

### Upgrading to the Modular Architecture (0.14+)

- **Default visitor gate is `access: aperio`:** Live undeclared routes ask for Aperio dashboard login instead of `504`. Set `access: deny` (plus `guard-stealth`) to keep strict stealth behavior.
- **Generous Base limits:** Defaults rose to `limits.request_body: 100MB`, `limits.concurrent_requests: 1000`, `limits.tunnels: 256`, `limits.ip_rate: { burst: 500, per_second: 50 }`. Set explicit values if you relied on tighter 0.13 ceilings.
- **Linux dynamic `glibc`:** Official Linux binaries and Docker images moved from static `musl` to `linux-gnu` (`debian:bookworm-slim`) for `.so` module loading.
- **Protocol v11:** Upgrade server and clients together (`ServiceDecl` carries `cache_policy` and `modules`; handshakes negotiate `x-aperio-require-modules`).

### Upgrading from 0.12

Server configuration moved from files/env vars into `aperio.db` (`APERIO_INIT_FILE` for first start), client settings moved under `server:` / `defaults:` / `services:` / `limits:` / `health:` / `access:`, and `*: admin` became the server-wide admin grant. Run `aperio-server check` and `aperio-client check` on old configs: both name every moved key and its replacement.

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| Clients fail with `426 Upgrade Required` after upgrade | Minor release mismatch or `ws://` dialed against `tls.redirect_http` | Upgrade server and client to the same `major.minor`, and use `https://` for TLS servers |
| Restored SQLite DB looks corrupt or reverts | Stale `aperio.db-wal` or `aperio.db-shm` left next to decrypted DB | Stop server, delete stale `-wal`/`-shm`, and restart |
| ACME certificate issuance fails on port 443 | Port 443 unreachable from internet or behind an HTTP-terminating proxy | Forward raw TCP 443 to Aperio for TLS-ALPN-01, or let your proxy handle TLS |
| Linux binary fails with `not found` / `libc.so.6` error | Running `linux-gnu` release binary on an Alpine/musl image | Use `ghcr.io/co3moz/aperio-server:<version>` (`debian:bookworm-slim`) or a `glibc` host |

## Examples and Next Steps

- **Runnable examples:** [`behind_proxy`](examples/behind_proxy/) (proxy trust and real IP headers), [`modules`](examples/modules/) (module profile setup).
- **Related guides:** [Architecture](architecture.md#trust-boundaries) for security boundaries; [Operations](operations.md) for daily administration and backups.
