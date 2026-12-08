# Failover

Re-dispatch idempotent requests when a client drops mid-request (`resilience.failover.mode: retry-wait`).

- **Modules:** [`resilience-tuning`](../../modules/transport-and-routing.md#resilience-tuning)
- **Guide:** [05. Traffic and Tunnels](../../05-traffic-and-tunnels.md#failover-health-probes-and-resilience)

## Run

```bash
APERIO_SERVER_TOKEN=apr_failover_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
