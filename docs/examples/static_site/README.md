# Static Sites (`serve:`)

Publish two local HTML directories on two hostnames directly from `aperio-client` with no external web server.

- **Modules:** Base (no extra modules required)
- **Guide:** [02. Configuration](../../02-configuration.md#static-files-serve)

## Run

Start the client from inside this folder so `./sites/a` and `./sites/b` resolve:

```bash
APERIO_SERVER_TOKEN=apr_static_change_me aperio-server
aperio-client
```
