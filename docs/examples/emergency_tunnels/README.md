# Private TCP and UDP Tunnels

Expose private MongoDB, SSH, and TCP/UDP DNS services via `tunnels:` and bind them locally on another machine with `aperio-client bind`.

- **Modules:** [`tunnels`](../../modules/starter.md#tunnels) (enabled by default)
- **Guide:** [05. Traffic and Tunnels](../../05-traffic-and-tunnels.md#part-2-private-tcpudp-tunnels)

## Run

```bash
# Machine next to the private services:
aperio-client

# Machine reaching them (token needs allow_bind or same token):
aperio-client --config aperio-binder.yaml bind
```
