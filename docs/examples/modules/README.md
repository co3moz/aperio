# Modules

Enable `@meta-packs`, pre-approve `on_demand` modules, disable a default starter module, and declare client `requires:` and per-service `modules:` config.

- **Modules:** `@hardened`, [`inbox`](../../modules/observability-and-automation.md#inbox), [`cache`](../../modules/traffic-and-cache.md#cache), [`pubsub`](../../modules/observability-and-automation.md#pubsub)
- **Guide:** [03. Modules](../../03-modules.md)

## Run

```bash
APERIO_SERVER_TOKEN=apr_modules_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client check
aperio-client
```
