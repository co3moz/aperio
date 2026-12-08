# Autoscaling

Scale-to-zero and demand-driven scale-out using `scaling:` on the server and `idle_timeout` on clients.

- **Modules:** [`scaling`](../../modules/observability-and-automation.md#scaling)
- **Guide:** [06. Operations and Observability](../../06-operations-and-observability.md#part-4-integrations)

## Run

```bash
export SCALE_SECRET="$(openssl rand -hex 32)"
APERIO_SERVER_TOKEN=apr_autoscaling_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
