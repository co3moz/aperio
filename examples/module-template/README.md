# Aperio Third-Party Module Template

This directory is a complete starting point for writing a dynamic `.so`, `.dylib`, or `.dll` module for `aperio-server` using `aperio-sdk` and the C-ABI v1 contract (`aperio-abi`).

## Build

```bash
cargo build --release
```

This produces:

- Linux: `target/release/libaperio_mod_hello.so`
- macOS: `target/release/libaperio_mod_hello.dylib`
- Windows: `target/release/aperio_mod_hello.dll`

## Install Into `aperio-server`

```bash
aperio-server module install target/release/libaperio_mod_hello.so --id hello-header
aperio-server module enable hello-header
```

When the server starts (or reloads settings), `hello-header` will:

1. Inject `x-aperio-hello: world` on incoming requests.
2. Expose `GET /aperio/api/modules/hello-header/stats`.
3. Register a sandboxed iframe UI page under the **Modules** group in the dashboard.
