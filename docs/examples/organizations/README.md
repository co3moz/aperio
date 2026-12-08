# Organizations (Multi-Tenancy)

Isolate a client inside a child organization using a scoped tunnel token.

- **Modules:** Base (no extra modules required)
- **Guide:** [04. Access and Tenants](../../04-access-and-tenants.md#part-4-organizations-multi-tenancy)

## Run

Create the organization and mint a scoped token, then place it in `aperio.yaml`:

```bash
aperio-client api org create --name acme
aperio-client api org select <acme-id>
aperio-client api token create --name acme_app --hostname app.acme.example.com --allow-public
aperio-client
```
