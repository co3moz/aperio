# Public TCP Listener (`exposes`)

Open port `2222` on `aperio-server` and relay connections straight into a client's declared `ssh` tunnel (`ssh -p 2222 user@tunnel.example.com`).

- **Modules:** [`exposes`](../../modules/transport-and-routing.md#exposes) (plus default [`tunnels`](../../modules/starter.md#tunnels))
- **Guide:** [05. Traffic and Tunnels](../../05-traffic-and-tunnels.md#public-listeners)

## Run

Allow port `2222` through the server firewall or Docker, then:

```bash
aperio-server module enable exposes
APERIO_SERVER_TOKEN=apr_expose_change_me aperio-server
aperio-client
aperio-client api expose create --file expose.json
```
