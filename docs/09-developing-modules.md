# 09. Developing Modules

This page is for **plugin authors** who want to extend `aperio-server` with custom native modules. If you just want to enable built-in features, read [03. Modules](03-modules.md) instead.

## How Custom Modules Work

`aperio-server` embeds a `ModuleHost` backed by a stable C-ABI (`aperio-abi`, ABI v1). A custom module compiles into a dynamic shared library (`.so` on Linux, `.dylib` on macOS, `.dll` on Windows), exports a single `aperio_module_v1()` entry point, and registers only the capability hooks it needs:

| Capability Flag | Purpose |
| --- | --- |
| `CAP_REQUEST_PRE` | Inspect, mutate headers, or short-circuit incoming visitor requests before routing |
| `CAP_RESPONSE_POST` | Observe or transform proxied responses |
| `CAP_CLIENT_DECLARE` | Receive per-service `services.<name>.modules.<id>` blobs from connecting clients |
| `CAP_API_ROUTES` | Mount authenticated Admin API handlers under `/aperio/api/modules/{id}/*` |
| `CAP_DASHBOARD_UI` | Contribute a dashboard view (`declarative` JSON table, embedded `esm`, or sandboxed `iframe` served from `/aperio/api/modules/{id}/ui/{*path}`) |
| `CAP_EVENT_SUB` | Subscribe to server lifecycle and traffic events |
| `CAP_KV_STORE` | Read/write persistent namespaced state in `aperio.db`'s `module_kv` table via host vtable callbacks |

Every FFI call is wrapped in `catch_unwind` so a panic inside a module cannot crash `aperio-server`.

## Quick Start with Rust (`aperio-sdk`)

Start from the ready-to-build starter project in [`examples/module-template/`](../examples/module-template/) (includes a working `on_request_pre` hook, Admin API route, sandboxed iframe dashboard UI, and multi-platform GitHub Actions build):

```rust
use aperio_sdk::{AperioPlugin, HostContext, PluginManifest, RequestContext, RequestVerdict};

#[derive(Default)]
struct MyModule;

impl AperioPlugin for MyModule {
  fn manifest(&self) -> PluginManifest {
    PluginManifest::new("my-module", "0.1.0", "Example custom module")
  }

  fn on_request_pre(&self, _host: &HostContext, req: &RequestContext) -> RequestVerdict {
    if req.path.starts_with("/blocked") {
      return RequestVerdict::respond(403, "text/plain", b"blocked by my-module");
    }
    RequestVerdict::allow()
  }
}

aperio_sdk::aperio_export_module!(MyModule);
```

Compile with `crate-type = ["cdylib"]`, or target the zero-dependency C header at [`aperio-abi/include/aperio_module.h`](../aperio-abi/include/aperio_module.h) directly from C, C++, Go, or Zig.

## Installing and Testing Locally

```bash
# Compute checksum and install into <data_dir>/modules/
aperio-server module install ./target/release/libaperio_mod_my_module.so --sha256 <hex>
aperio-server module enable my-module

# Or during local development without checksum sidecars:
# set `modules.allow_unsigned: true` in server settings
```

Remove an installed library and its `.sha256` sidecar with:

```bash
aperio-server module remove my-module
```

## Dashboard UI Sandboxing

Third-party module UIs declared as `iframe` render inside `<iframe sandbox="allow-scripts allow-forms">` and communicate with the dashboard shell over a `postMessage` bridge restricted strictly to `/aperio/api/modules/{id}/*`, preventing cross-module API access.

---

**Previous:** [08. Architecture](08-architecture.md) | **Next:** [10. The Embedded Profile](10-embedded-profile.md) (minimal protocol for microcontrollers)
