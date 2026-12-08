# Tuning

Per-service connection pools, concurrency queues, bandwidth pacing, slow-endpoint timeouts, and server-wide capacity ceilings.

- **Modules:** [`quotas`](../../modules/traffic-and-cache.md#quotas) (for `bandwidth:`)
- **Guide:** [05. Traffic and Tunnels](../../05-traffic-and-tunnels.md#limits-and-backpressure)

## Run

```bash
APERIO_SERVER_TOKEN=apr_tuning_multi_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
