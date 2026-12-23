# 07. Deployment

Put Aperio into production with containers, Linux packages, or Kubernetes, terminate HTTPS safely, run backups, and upgrade without downtime.

## Production Installations

### Docker

Run one `aperio-server:<version>` container with a persistent `/app/data` volume. Modules are settings like any other: a first-start file enables them on a fresh volume, and **Settings -> Modules** changes them later.

```yaml
# server-init.yaml
settings:
  modules:
    enabled: [waf, rate-limit]
```

```bash
docker run -d --name aperio-server \
  -p 80:8080 -p 443:443 \
  -e APERIO_SERVER_TOKEN="$(openssl rand -hex 32)" \
  -e APERIO_INIT_FILE=/app/server-init.yaml \
  -v "$(pwd)/server-init.yaml:/app/server-init.yaml:ro" \
  -v "$(pwd)/data:/app/data" \
  ghcr.io/co3moz/aperio-server:<version>
```

> [!NOTE]
> The image carries every official module in `/app/modules`, off until `modules.enabled` or `modules.on_demand` names it. Modules of your own go into the volume, under `/app/data/modules`.

In Compose, probe `/aperio/healthz` with the image's `wget`. Traefik's Docker provider sends no traffic to a container whose healthcheck fails, so a probe that cannot run takes the server offline as surely as a failing one:

```yaml
healthcheck:
  test: ["CMD", "wget", "-qO-", "http://127.0.0.1:8080/aperio/healthz"]
  interval: 30s
  timeout: 5s
  retries: 3
  start_period: 10s
```

### Linux Packages & `systemd` (`.deb` / `.rpm`)

```bash
sudo dpkg -i aperio-server_<version>_amd64.deb      # or: sudo rpm -i aperio-server-<version>-1.x86_64.rpm
sudoedit /etc/aperio/aperio-server.env              # set APERIO_SERVER_TOKEN
sudo systemctl enable --now aperio-server

sudo install -o root -g aperio -m 0640 /etc/aperio/aperio-client.yaml.example /etc/aperio/myapp.yaml
sudoedit /etc/aperio/myapp.yaml
sudo systemctl enable --now aperio-client@myapp
```

- Binaries: `/usr/bin/aperio-server`, `/usr/bin/aperio-client`
- Official modules: `/usr/lib/aperio/modules`, off until enabled (`modules` in `/etc/aperio/server-init.yaml` before the first start, **Settings -> Modules** after it). Modules of your own: `/var/lib/aperio/modules`
- State: `/var/lib/aperio`, `/var/lib/aperio-client/<instance>`
- Upgrades never overwrite `/etc/aperio/*`. Moving `APERIO_DATA_DIR` under the hardened systemd unit needs `sudo systemctl edit aperio-server` with `Environment=APERIO_DATA_DIR=...` and `ReadWritePaths=...`.

### Kubernetes (Helm Chart & Sidecars)

Deploy `aperio-server` as a single-replica StatefulSet (SQLite takes one writer) using [`tools/charts/aperio-server`](../tools/charts/aperio-server/):

```bash
kubectl create secret generic aperio-token --from-literal=token="$(openssl rand -hex 32)"
helm install aperio ./tools/charts/aperio-server --set existingSecret=aperio-token \
  --set image.tag=<version> --set ingress.enabled=true --set ingress.hosts[0].host=tunnel.example.com
```

- Liveness probe: `/aperio/healthz`; readiness probe: `/aperio/readyz` (`503` immediately on shutdown).
- Run `aperio-client` as a sidecar inside workload pods pointing at `http://127.0.0.1:<port>` so scaling replicas scales tunnel capacity automatically.

## In Front of the Server (HTTPS)

Never expose the plain HTTP `PORT` directly to the internet. Pick one of two options:

1. **Built-in HTTPS ([`tls`](modules/transport-and-routing.md#tls) module):** Aperio terminates TLS on port 443 with PEM hot-reload and automatic Let's Encrypt ACME TLS-ALPN-01 certificates (including on-demand certificates for connected client hostnames). Point clients at `https://`.
2. **Reverse proxy or CDN (Nginx, Caddy, Traefik, Cloudflare):** Say who may name the visitor's address, see [Real Visitor Addresses](#real-visitor-addresses). For dynamic hostnames with Caddy/Traefik, enable [`edge`](modules/observability-and-automation.md#edge).

### Real Visitor Addresses

Rate limits, `allowed_ips`, the login lockout, the audit log and the new-address alerts for tokens all work with the address the server resolves, for visitors and for tunnel clients alike:

```yaml
settings:
  proxy:
    trusted: [172.16.0.0/12]            # the proxies that connect to this server
    real_ip_header: CF-Connecting-IP    # behind Cloudflare
```

- **`proxy.trusted`** lists the proxies in front. The server reads `X-Forwarded-For` from the last hop back and takes the first address that is not one of them.
- **`proxy.real_ip_header`** is needed as well when a CDN sits in front of your own proxy. Traefik, for one, replaces the `X-Forwarded-For` of a sender it does not know, so all that arrives is the CDN's address. The header is only believed when a trusted proxy sends it.

Accept connections to your own proxy from the CDN alone: whoever reaches it directly can write that header too.

> [!WARNING]
> Never trust `X-Forwarded-For` unless `aperio-server` is reachable **only** through your trusted proxy; otherwise visitors can spoof their IP.

| Symptom | Fix |
| --- | --- |
| Clients or visitors show up with a Cloudflare address (`172.64.0.0/13`, `104.16.0.0/13`, ...), and tokens keep "connecting from a new IP" | Set `proxy.real_ip_header: CF-Connecting-IP` |

## Before Going Live

- [ ] Choose which modules to enable (`waf`, `rate-limit`, `alerts`, ...), and consider `inspector.enabled: false` on a busy server.
- [ ] Use a 32-byte random `APERIO_SERVER_TOKEN`, scoped client tokens, named users with MFA, and seeded canary tokens ([`guard-canary`](modules/security.md#guard-canary)).
- [ ] Terminate HTTPS and restrict `security.admin_allowed_ips` to your operator network.
- [ ] Decide between default `access: aperio` and strict `access: deny`; review `limits.*`.
- [ ] On multi-tenant servers, set `outbound.allowlist` or `outbound.block_private` ([`guard-outbound`](modules/security.md#guard-outbound)).
- [ ] Schedule encrypted backups ([`ops-data`](modules/observability-and-automation.md#ops-data)), scrape `/aperio/metrics`, and ship `audit.jsonl` off-host.
- [ ] Check `aperio-server settings show` and ensure startup logs report no `ulimit -n` or memory warnings.

## Restoring a Backup

1. Stop `aperio-server`.
2. Move existing `aperio.db`, `aperio.db-wal`, and `aperio.db-shm` aside.
3. Decrypt directly to `$APERIO_DATA_DIR/aperio.db` and make sure **no `-wal` or `-shm` file remains beside it**:
   ```bash
   aperio-server backup decrypt <snapshot> "$APERIO_DATA_DIR/aperio.db"
   ```
4. Restore file ownership (`aperio:aperio` on systemd) and start the server.

## Upgrading

**Same-minor pairing:** `aperio-server` and `aperio-client` pair strictly within the same `major.minor` release (`0.14.x` with `0.14.y`). Mismatched peers get `426` naming both versions and reconnect automatically once updated.

1. Read [CHANGELOG.md](../CHANGELOG.md) for **Breaking** entries.
2. Export settings and validate them with the new binary (`aperio-server check`).
3. Back up `aperio.db`.
4. Upgrade `aperio-server` (with `APERIO_REUSEPORT=1` on Unix, start the new process before sending `SIGTERM` to the old one for zero-downtime drain).
5. On a minor jump, upgrade all `aperio-client` instances right after.
6. Run `aperio-server audit verify`.

### Upgrading to 0.14+ (Modular)

- **Default visitor gate is now `access: aperio`** (live undeclared routes ask for Aperio login instead of `504`). A database 0.13 configured keeps `access: deny` when it is upgraded to 0.14.1 or later. Under 0.14.0 itself it moved to `aperio`, even where `deny` had been written, so set `access: deny` again on a server that went through that release. A document exported by 0.13 leaves `access: deny` out for the same reason: write it in before importing it.
- **Generous Base limits:** `request_body: 100MB`, `tunnels: 256`, `ip_rate: 500/50`. Requests and WebSockets at once have no limit unless you set one (`1000` and `10000` up to 0.14.4).
- **Linux `glibc` binaries:** Official Linux builds switched from static `musl` to `linux-gnu` (`debian:bookworm-slim`). The 0.14.0 server image has no `wget`, so a healthcheck that calls it reports the container unhealthy there; 0.14.1 has it again.
- **Protocol v11:** Upgrade server and clients together.
- **Name the modules you use.** Webhooks, alerts, maintenance mode, the webhook inbox, uptime and latency analytics, site `waf` and `rate_limit` rules, device-key pinning, edge integration and the `jwt` / `forward` visitor-auth methods are modules now, and they arrive **off**. Routes covered by site `waf` or `rate_limit` rules, or by `jwt` / `forward`, answer `503` until their module runs; the others stop acting, with a line in the startup log for those that had data or settings. Enable them right after the upgrade, or before the first start of the new version with `aperio-server module enable`:
  ```bash
  aperio-server module enable webhooks alerts maintenance inbox analytics waf rate-limit
  ```

### Upgrading Within 0.14

Patches pair with each other and need no configuration change, but these defaults moved. Write the old value to keep the old behavior:

| Since | Changed default | Old behavior |
| --- | --- | --- |
| 0.14.4 | A client relays responses of any size | `limits.response_body: 50MB` in `aperio.yaml` |
| 0.14.5 | The server does not limit requests or WebSockets at once | `limits: {concurrent_requests: 1000, websockets: 10000}` in the server settings |
| 0.14.5 | A connection that a reload replaces stays until what is open on it has finished | `reload_drain: 10s` in `aperio.yaml` |

### Upgrading from 0.12

Run `aperio-server check` and `aperio-client check` on your 0.12 configs; both binaries name every moved key and replacement.

---

**Previous:** [06. Operations and Observability](06-operations-and-observability.md) | **Next:** [08. Architecture](08-architecture.md) (wire protocol, request pipeline, and trust boundaries)
