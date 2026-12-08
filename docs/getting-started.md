# Getting Started

Publish a local service through one outbound WebSocket connection in under five minutes, with zero inbound ports on your backend network.

```mermaid
flowchart LR
  V["Visitor (HTTP/HTTPS)"] --> S["aperio-server (Public Host)"]
  C["aperio-client (Private Network)"] -- "Outbound WebSocket Tunnel" --> S
  C --> B["Local Backend (:3000)"]
```

## Prerequisites

- A host with a public IP or domain for **`aperio-server`** (Docker, `.deb`/`.rpm`, or binary).
- A local service you want to expose (for example `http://localhost:3000`) and **`aperio-client`**.

## Step 1: Start the Server

Run `aperio-server` with a master token and a persistent `/app/data` volume:

```bash
docker run -d --name aperio-server -p 8080:8080 \
  -e APERIO_SERVER_TOKEN="change-me-to-a-long-random-string" \
  -v "$(pwd)/data:/app/data" \
  ghcr.io/co3moz/aperio-server:latest
```

- `APERIO_SERVER_TOKEN` authenticates tunnel clients and serves as the password for the built-in `aperio` dashboard admin user.
- `/app/data` stores `aperio.db`, `audit.jsonl`, installed dynamic modules (`modules/`), and persistent cache (`cache/`).
- Everything else is configured at runtime from **Settings** in the dashboard at `http://your-server-ip:8080/aperio`, or seeded once via [`APERIO_INIT_FILE`](configuration.md#the-first-start).

> [!TIP]
> To enable optional capabilities or curated `@meta-packs` at boot, pass `-e APERIO_MODULES=@hardened,cache`. See [Modules](modules.md).

## Step 2: Connect a Client

Expose your local app on port `3000` using Docker or the standalone binary:

```bash
# Option A: Docker (Linux host networking; on Docker Desktop use http://host.docker.internal:3000)
docker run -d --name aperio-client --network host \
  -e APERIO_SERVER_URL="http://your-server-ip:8080" \
  -e APERIO_SERVER_TOKEN="change-me-to-a-long-random-string" \
  -e APERIO_TARGET="http://localhost:3000" \
  -e APERIO_HOSTNAME='*' \
  -e APERIO_ACCESS=public \
  ghcr.io/co3moz/aperio-client:latest

# Option B: Native binary (install via install.sh, Homebrew, Scoop, .deb, or .rpm)
curl -sSf https://raw.githubusercontent.com/co3moz/aperio/master/install.sh | sh
aperio-client 3000 \
  --server-url http://your-server-ip:8080 \
  --server-token change-me-to-a-long-random-string \
  --hostname '*' --access public
```

- `APERIO_HOSTNAME='*'` claims every hostname no other service owns, including the server's raw IP. Replace it with your domain once DNS points to the server.
- `APERIO_ACCESS=public` opens the route to anonymous visitors.

> [!NOTE]
> By default (`access: aperio`), any live service that omits `access:` is protected behind your Aperio dashboard login: browsers redirect to `/aperio/auth` and non-browser callers receive `401`. See [Access](access.md) to configure `basic`, `bearer`, `jwt`, `sso`, or stealth `deny`.

## Step 3: Verify End to End

1. **Test the proxied route:**
   ```bash
   curl -i http://your-server-ip:8080/
   # -> HTTP/1.1 200 OK (response from localhost:3000)
   ```
2. **Open the dashboard:** visit `http://your-server-ip:8080/aperio` and sign in as `aperio` with your `APERIO_SERVER_TOKEN`.
3. **Run the built-in preflight check** whenever something does not connect:
   ```bash
   aperio-client check
   # -> Checks server health, release pairing, required modules, token handshake, and backend target
   ```

## Step 4: Expose Multiple Services

For more than one backend, write an `aperio.yaml` with a `services:` map. Multiple services share a single WebSocket tunnel connection automatically:

```yaml
server:
  url: https://tunnel.example.com
  token: ${APERIO_SERVER_TOKEN}

defaults:
  access: public

services:
  web:
    target: http://localhost:3000
    hostname: app.example.com
  api:
    target: http://localhost:4000
    hostname: api.example.com
```

See [Configuration](configuration.md#a-file) for layering, includes, static directories, and hot-reload.

## Where to Go Next

| If You Want To | Read |
| --- | --- |
| Enable WAF, TLS, cache, alerts, or OIDC modules | [Modules](modules.md) |
| Serve HTTPS with Let's Encrypt or behind a proxy | [Deployment](deployment.md#in-front-of-the-server) |
| Replace the master token with scoped per-client tokens | [Tokens and Organizations](tokens-and-organizations.md) |
| Put authentication or IP allowlists in front of a service | [Access](access.md) |
| Copy a ready-made scenario folder | [`examples/simple`](examples/simple/) and [`examples/modules`](examples/modules/) |
