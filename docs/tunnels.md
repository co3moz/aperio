# Tunnels

Reach private raw TCP and UDP services (databases, SSH, DNS) without exposing them as websites, open managed public TCP/UDP ports on the server, or provision ephemeral PR preview hostnames.

## At a Glance

| Aspect | Value |
| --- | --- |
| **Layer** | Default-enabled (`tunnels` for private bind) + Optional (`exposes`, `exposes-policy`, `preview`) |
| **Meta-pack** | `@starter` (`tunnels`), `@saas` (`exposes`, `exposes-policy`) |
| **Configured via** | `aperio.yaml` (`tunnels:`, `binds:`), Dashboard (**Tunnels**), Admin API |
| **Primary commands** | `aperio-client bind`, `aperio-client api expose ...`, `aperio-client api tunnel create` |

## How It Works

```mermaid
flowchart LR
  subgraph Private Bind ["Private Peer Bind (tunnels module)"]
    App["Local Tool (mongosh / ssh)"] --> Binder["aperio-client bind (:15000)"]
    Binder -- "Tunnel WS" --> Srv["aperio-server"]
    Srv -- "Tunnel WS" --> Decl["Declaring aperio-client"] --> Target["Private Service (127.0.0.1:27017)"]
  end
```

- **Two transport modes:** Private peer binding (`aperio-client bind`) keeps the service invisible to the public internet, while public listeners (`exposes`) have `aperio-server` open a public TCP/UDP port directly.
- **Zero-trust target pinning:** The declaring client dials only the targets explicitly written in its own `tunnels:` block, so a compromised server cannot redirect it to another host or port.

## Quick Setup

1. **Declare a private service on the host next to it (`aperio.yaml`):**
   ```yaml
   tunnels:
     mongo:
       target: 127.0.0.1:27017
     ssh:
       target: 127.0.0.1:22
     dns:
       target: 127.0.0.1:53
       protocol: tcp/udp
       idle_timeout: 10
   ```
2. **Bind it locally from another machine:**
   ```bash
   aperio-client bind mongo \
     --server-url https://tunnel.example.com --server-token apr_xxxxxxxxxxxxxxxx
   # -> Listening on 127.0.0.1:27017 -> tunnel 'mongo'
   ```
3. **Connect through the local port:**
   ```bash
   mongosh mongodb://127.0.0.1:27017
   ```

## Declaring and Binding Private Tunnels

**Module:** `tunnels` (default-enabled; opt out via `modules.disabled: [tunnels]`).

A client may declare `tunnels:` with no HTTP `services:` at all. Each key is a [handle](configuration.md#names) unique within its organization. Nothing is reachable until an authorized binder connects or an operator creates a public listener.

Write a reusable `binds:` map on the binder machine:

```yaml
binds:
  mongo: 15000
  pg_main:
    port: 15432
    psk: ${PG_TUNNEL_PSK}        # for encrypt: true tunnels
  acme@postgres: 25432           # cross-org syntax (master token only)
```

- Running `aperio-client bind` with no arguments binds every entry in `binds:`, or everything the token is permitted to bind if `binds:` is absent (ports below 1024 get a deterministic unprivileged local port).
- **Authorization:** Binding requires the master token, the declaring token, or another token in the same organization carrying `allow_bind`. Streams audit as `tcp_stream_opened` and `udp_stream_opened`.
- **Discoverability:** `GET /aperio/tunnels` (with a tunnel token) and the dashboard **Tunnels** page list bindable tunnels with a ready-to-copy `binds:` snippet.

![The Tunnels page: declared tunnels with the client that declared each one](images/dashboard-tunnels.png)

## Encryption

By default, the server relays raw stream bytes. Set `encrypt: true` on a TCP tunnel to run an X25519 key exchange and ChaCha20-Poly1305 end-to-end encryption between the declaring client and the binder so the server sees only ciphertext.

- Add the same `psk:` on both sides (never sent over the wire) to defend against an active MITM server.
- Encrypted tunnels cannot use `tcp/udp` or public listeners.

## The Caller's Address and UDP

- **PROXY protocol v2:** Backends behind a TCP tunnel normally see `127.0.0.1`. Setting `proxy_protocol: true` prepends a PROXY protocol v2 header with the server-observed peer address. Enable only for backends expecting it (nginx `proxy_protocol`, HAProxy `accept-proxy`, MySQL `proxy-protocol-networks`), or the backend will drop the connection.
- **UDP relays:** Opening a UDP tunnel creates a local UDP socket on the binder with one relay per local peer (suitable for DNS, statsd, or WireGuard handshakes). Delivery is best effort: datagrams drop under congestion and payloads above 64 KiB truncate.

## Public Listeners

**Modules:** `exposes` (optional, requires `tunnels`) and `exposes-policy` (optional, per-org port allocations).

Have `aperio-server` listen directly on a public TCP or UDP port and relay traffic into a declared tunnel without a binder:

```bash
aperio-client api expose create --file ssh-expose.json
```

```json
{
  "spec": {
    "org_id": "master",
    "tunnel": "ssh",
    "listener": { "address": "0.0.0.0", "port": 2222, "protocol": "tcp" },
    "enabled": true,
    "allowed_ips": ["192.0.2.0/24"],
    "limits": { "protocol": "tcp", "max_connections": 256 }
  }
}
```

> [!WARNING]
> Creating a listener does not open firewalls, NAT, or Docker published ports (publish TCP and UDP explicitly, e.g. `"1053:1053/tcp"` and `"1053:1053/udp"`). Keep backend authentication enabled and restrict `allowed_ips`, especially for UDP services that can amplify spoofed traffic.

- **RBAC and port allocations:** Viewers read; operators enable, disable, drain, retry, and disconnect; admins create, update, and delete within their organization's port allocation (`exposes-policy`). An org with no allocation opens nothing (except `*: admin`).
- **Limits and optimistic locking:** TCP caps `max_connections`, open/drain timeouts, and byte rates; UDP caps total and per-IP sessions, idle timeout, datagram size, queue depth, new sessions/sec, and byte rates. Mutations require `--revision` to prevent concurrent overwrites.
- **Lifecycle and backup:** `drain` stops new sessions and waits for active ones; `disable`/`delete` close immediately. Export/import with `aperio-client api expose export|import` (or full server export). Monitored via `aperio_expose_*` Prometheus metrics.

## Preview Environments

**Module:** `preview` (optional).

Provision a short-lived, hostname-scoped tunnel token in one API call for CI/PR previews:

```bash
curl -X POST https://tunnel.example.com/aperio/api/tunnels \
  -H "Authorization: Bearer $APERIO_SERVER_TOKEN" -H "Content-Type: application/json" \
  -d '{"name": "pr-123", "hostname": "pr-123.example.com", "ttl_seconds": 3600}'
# -> {"id": "...", "hostname": "pr-123.example.com", "token": "apr_...", "expires_at": ...}
```

- Omit `hostname` to assign a random subdomain (`routing.random_subdomain`). `ttl_seconds` defaults to 1 hour (max 7 days); tear down early with `DELETE /aperio/api/tunnels/{id}` or `aperio-client api tunnel create|delete`.
- Set `APERIO_ACCESS=public` on the preview client for public PR links, or omit it to keep previews private behind your Aperio dashboard login (`access: aperio`). Pair with `routing.preview_noindex: true` to block search indexing.
- Use the official [GitHub Action](../aperio-tunnel-action/README.md) to automate provisioning and teardown in CI workflows:
  ```yaml
  - uses: co3moz/aperio/aperio-tunnel-action@master
    id: tunnel
    with:
      server-url: https://tunnel.example.com
      server-token: ${{ secrets.APERIO_SERVER_TOKEN }}
      port: 3000
      hostname: pr-${{ github.event.number }}.example.com
  ```

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| `aperio-client bind` sees no tunnels | Token lacks `allow_bind` or belongs to another organization | Grant `allow_bind` on a token in the declaring client's org |
| Public listener stays unreachable from outside | Port not published in Docker/Kubernetes or blocked by host firewall | Publish the TCP/UDP port on the server host and verify `allowed_ips` |
| Org admin gets `403` creating a public listener | Organization has no port allocation (`exposes-policy`) | Server admin assigns allowed addresses/port ranges via `PUT /aperio/api/exposes/policies/{org}` |
| Encrypted tunnel refuses public expose | End-to-end encrypted tunnels require a peer binder | Remove `encrypt: true` if a public server listener is required |

## Examples and Next Steps

- **Runnable examples:** [`emergency_tunnels`](examples/emergency_tunnels/) (MongoDB, SSH, TCP/UDP DNS bind), [`encrypted_tunnels`](examples/encrypted_tunnels/) (X25519 + PSK), [`public_expose`](examples/public_expose/) (public SSH listener), [`random_subdomain`](examples/random_subdomain/) (preview subdomains).
- **Related guides:** [Tokens and Organizations](tokens-and-organizations.md) for `allow_bind` and org isolation; [Modules](modules.md) for `@saas` (`exposes`, `exposes-policy`).
