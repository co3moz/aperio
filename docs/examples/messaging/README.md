# Messages Between Clients (`pubsub`)

Organization-scoped topic messaging over existing tunnels with `run:` command triggers and local HTTP/MQTT listeners.

- **Modules:** [`pubsub`](../../modules/observability-and-automation.md#pubsub)
- **Guide:** [06. Operations and Observability](../../06-operations-and-observability.md#part-4-integrations)

## Run

```bash
aperio-server module enable pubsub
APERIO_SERVER_TOKEN=apr_messaging_change_me aperio-server
aperio-client
aperio-client --config aperio-publisher.yaml
```
