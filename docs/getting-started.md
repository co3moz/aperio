# Getting Started

Aperio publishes a local service through one **outbound** connection: the client dials the server, and visitor requests travel back over that tunnel. Two binaries do the work:

- **`aperio-server`** on a machine with a public address, terminating HTTPS itself (`tls` module) or sitting behind a reverse proxy.
- **`aperio-client`** next to the service you want to expose.

## 1. Start the server

```bash
docker run -d --name aperio-server -p 8080:8080 \
  -e APERIO_SERVER_TOKEN="change-me-to-a-long-random-string" \
  -v "$(pwd)/data:/app/data" \
  ghcr.io/co3moz/aperio-server:latest
```

The master token authenticates clients and is the dashboard password for the built-in `aperio` admin account. Mounting `/app/data` keeps settings, tokens, modules, and statistics across restarts.

Everything else is changed from the dashboard at `http://your-server-ip:8080/aperio`, under **Settings**, without restarting the server. To boot a fresh server with settings already in place, see [The first start](configuration.md#the-first-start). To enable optional capabilities or `@meta-packs` at startup, pass `APERIO_MODULES` (see [Modules](modules.md)).

## 2. Connect a client

```bash
docker run -d --name aperio-client --network host \
  -e APERIO_SERVER_URL="http://your-server-ip:8080" \
  -e APERIO_SERVER_TOKEN="change-me-to-a-long-random-string" \
  -e APERIO_TARGET="http://localhost:3000" \
  -e APERIO_HOSTNAME='*' \
  -e APERIO_ACCESS=public \
  ghcr.io/co3moz/aperio-client:latest
```

`--network host` lets a Linux container reach the host's `localhost`; on Docker Desktop, use `http://host.docker.internal:3000` instead.

Two settings control how visitors reach the service:

- `APERIO_HOSTNAME='*'` serves every hostname no other service claims, including the server's bare address. Once DNS points at the server, give the service its real hostname instead.
- `APERIO_ACCESS=public` opens the route to anonymous visitors. If you omit `APERIO_ACCESS`, the server defaults to `access: aperio`, which keeps the route private behind your Aperio dashboard login (browsers are sent to `/aperio/auth`, scripts receive `401`). See [Access](access.md) for all visitor gate options, including `access: deny` for strict stealth mode.

Or install the client (`curl -sSf https://raw.githubusercontent.com/co3moz/aperio/master/install.sh | sh`) and run a one-liner directly:

```bash
aperio-client 3000 --server-url https://tunnel.example.com \
  --server-token change-me-to-a-long-random-string --hostname '*' --access public
```

## 3. Check it

Open `http://your-server-ip:8080` to reach the service on port 3000, and `/aperio` for the dashboard. If anything looks wrong, run `aperio-client check` to test every hop (server reachability, release pairing, required server modules, token handshake, and backend target).

## More than one service

Write an `aperio.yaml` with a `services:` map, one entry per backend, each with its own hostname or path. Services share a single WebSocket tunnel connection by default. See [Configuration](configuration.md#a-file).

## Next

- Enable optional modules or `@meta-packs` (WAF, TLS, cache, alerts, OIDC, webhook inbox): [Modules](modules.md).
- Serve HTTPS directly with Let's Encrypt or behind a reverse proxy: [Deployment](deployment.md#in-front-of-the-server).
- Issue scoped tokens per client instead of sharing the master token: [Tokens and Organizations](tokens-and-organizations.md).
- Route by hostname, path, failover tier, or canary weight: [Traffic](traffic.md#routing).

Runnable examples start with [`simple`](examples/simple/) and [`modules`](examples/modules/).
