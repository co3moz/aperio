# Share Links

Mint an expiring, signed URL granting temporary access past a `basic` visitor gate without creating an account.

- **Feature:** [`share-links`](../../modules/identity.md#share-links) (built in)
- **Guide:** [04. Access and Tenants](../../04-access-and-tenants.md#share-links)

## Run

```bash
APERIO_SERVER_TOKEN=apr_share_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
aperio-client api share --hostname app.example.com --path /docs --expire 1d
```
