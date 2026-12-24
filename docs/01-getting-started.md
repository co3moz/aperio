# 01. Getting Started

Install Aperio, start a server on a public host, connect a client next to your local app, and verify that traffic flows end to end.

```mermaid
flowchart LR
  V["Visitor"] --> S["aperio-server (Public Host)"]
  C["aperio-client (Your Machine)"] -- "Outbound WebSocket" --> S
  C --> B["Local App (:3000)"]
```

## 1. Install

Pick the method that fits your machine:

### Linux / macOS (install script)

```bash
curl -sSf https://raw.githubusercontent.com/co3moz/aperio/master/install.sh | sh
```

### Homebrew (macOS / Linux)

```bash
brew install co3moz/tap/aperio-client
```

### Aperio Desktop (no terminal)

A window for the client: sign in to a server, pick a running program or a folder, and share it.

- **Windows 10 (version 2004) or later:** from the [Microsoft Store](https://apps.microsoft.com/detail/9PHGPJ27J3FF), which also keeps it up to date. Without the Store, `Aperio_<version>_x64-setup.exe` of the [latest release](https://github.com/co3moz/aperio/releases/latest). That one is not signed yet, so Windows asks before it runs.
- **macOS 13.3 or later:** `Aperio_<version>_universal.dmg` of the [latest release](https://github.com/co3moz/aperio/releases/latest), or `brew install --cask co3moz/tap/aperio`. Apple has not notarized it yet, so macOS does not open the app of the `.dmg` the first time: press **Done**, then **Open Anyway** at the bottom of System Settings, Privacy & Security. The cask spares you that.

### Scoop (Windows)

```powershell
scoop install https://github.com/co3moz/aperio/releases/latest/download/aperio-client.json
```

### Linux Packages (`.deb` / `.rpm`)

Download the package for `amd64` or `arm64` from the [latest release](https://github.com/co3moz/aperio/releases/latest):

```bash
sudo dpkg -i aperio-server_<version>_amd64.deb
# or: sudo rpm -i aperio-server-<version>-1.x86_64.rpm
```

### Docker

```bash
docker pull ghcr.io/co3moz/aperio-server:latest
docker pull ghcr.io/co3moz/aperio-client:latest
```

## 2. Start the Server

Run `aperio-server` on a machine with a public IP or domain. The only required setting is `APERIO_SERVER_TOKEN`:

```bash
# Native binary
APERIO_SERVER_TOKEN="change-me-to-a-long-random-string" aperio-server

# Or Docker
docker run -d --name aperio-server -p 8080:8080 \
  -e APERIO_SERVER_TOKEN="change-me-to-a-long-random-string" \
  -v "$(pwd)/data:/app/data" \
  ghcr.io/co3moz/aperio-server:latest
```

- `APERIO_SERVER_TOKEN` authenticates tunnel clients and is the password for the built-in `aperio` admin account at `/aperio`.
- `./data` (or `/app/data`) stores your database, settings, and tokens across restarts.

## 3. Connect a Client

On the machine running your local app (for example on port `3000`):

```bash
# Native binary
aperio-client 3000 \
  --server-url http://your-server-ip:8080 \
  --server-token change-me-to-a-long-random-string \
  --hostname '*' \
  --access public

# Or Docker (Linux host networking; on Docker Desktop use http://host.docker.internal:3000)
docker run -d --name aperio-client --network host \
  -e APERIO_SERVER_URL="http://your-server-ip:8080" \
  -e APERIO_SERVER_TOKEN="change-me-to-a-long-random-string" \
  -e APERIO_TARGET="http://localhost:3000" \
  -e APERIO_HOSTNAME='*' \
  -e APERIO_ACCESS=public \
  ghcr.io/co3moz/aperio-client:latest
```

- `--hostname '*'` catches any hostname not claimed by another service, including the server's bare IP. Replace it with your domain once DNS points to the server.
- `--access public` lets anyone visit the route.

> [!NOTE]
> If you omit `--access public`, live routes default to `access: aperio` and ask visitors to sign in with your Aperio dashboard account.

## 4. Verify

```bash
# 1. Test the proxied app
curl -i http://your-server-ip:8080/

# 2. Check every hop (server reachability, release match, token, modules, local target)
aperio-client check
```

Then open `http://your-server-ip:8080/aperio` and sign in as `aperio` with your token to see live traffic and connected clients.

---

**Next:** [02. Configuration](02-configuration.md) (writing `aperio.yaml` for multiple services and configuring the server)
