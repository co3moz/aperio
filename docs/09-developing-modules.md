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
| `CAP_DASHBOARD_UI` | Contribute a dashboard view (`declarative` JSON table, sandboxed `iframe` served from `/aperio/api/modules/{id}/ui/{*path}`, or, for official modules only, an embedded `esm` bundle) |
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

## Dashboard UI, Navigation, and i18n

Every module, including official shipped modules, applies its UI, settings schema, widgets, and translations only while loaded and active. While disabled or on-demand, it appears solely as a catalog reference on **Settings -> Modules**. Enabling or disabling a module loads or unloads the library and pushes a live `capabilities` SSE event so every open dashboard tab updates immediately.

A module declares dashboard navigation and widgets inside `Manifest`:

- **Menu entry (`Manifest.ui`):** Set `placement` to `NavPage` (adds a link under **Modules** in the sidebar with `?tab=mod:<id>` deep-linking), `SettingsPane` (mounts directly inside **Settings**), or `ToolsPane` (mounts directly inside **Tools**), with `min_role`, `icon`, and `kind: Declarative` or `Iframe`. `Esm` is reserved for official modules: an `esm` bundle runs in the dashboard's own origin with the operator's session, so the server drops an `esm` page from a third-party module's manifest (and logs why) rather than mount it. Active pages also register in the `⌘K` command palette.
- **Settings schema (`Manifest.settings_schema`):** Exposed under `modules.config.<id>` in `/aperio/api/config/schema/server`, **Server Settings**, and **Config Builder** only while the module is active.
- **What a module sees of the settings (`on_settings(ModuleSettings)`):** called on load and on every change with `config`, the module's own `modules.config.<id>` (read it with `settings.config::<T>()`), and, for an official module only, `sections`: the parts of the settings document the catalog assigns to that module, keyed by dotted path (`settings.section::<T>("alerts")`). A module is never handed another module's config or any other section. This scopes what the host gives a module; it is not a sandbox, since a native module runs inside the server process, so install only modules you trust.
- **Host slots (`Manifest.ui_slots`):** Attach widgets into existing screens (`overview.widgets`, `token.form`, `client.detail`, etc.). The dashboard asks the slot's `endpoint` every ten seconds and shows a JSON array as one line per item, the first field standing out, and any other JSON as it came. A widget whose endpoint answers an error is not shown.
- **Translations (`Manifest.i18n`):** Supply an optional per-language dictionary keyed by ISO 639-1 code (`"tr"`, `"de"`, `"fr"`, etc.):
  ```rust
  i18n: BTreeMap::from([(
    "tr".to_string(),
    BTreeMap::from([
      ("Hello Module".to_string(), "Merhaba Modülü".to_string()),
      ("Refresh Stats".to_string(), "İstatistikleri Yenile".to_string()),
    ]),
  )]),
  ```
  - **Sidebar, Settings/Tools panes, Declarative views, and Slots:** Automatically resolve labels, column headers, row actions, and descriptions against `i18n[lang]`, falling back to `i18n["en"]`, then the dashboard's built-in dictionary (`Delete`, `Refresh`, etc.).
  - **ESM bundles (official modules):** Receive `{ lang, messages, t }` on the `sdk` passed to `mount(root, sdk)` and an optional `onLocaleChange(lang, t, messages)` callback when the user switches languages.
  - **Sandboxed Iframes:** Render inside `<iframe sandbox="allow-scripts allow-forms">` with `?lang=<lang>` in the URL and receive live `{ type: "aperio:locale", lang, messages }` messages (or request them anytime via `postMessage({ type: "aperio:locale:get" }, "*")`). API calls stay strictly scoped to `/aperio/api/modules/{id}/*`.

---

**Previous:** [08. Architecture](08-architecture.md) | **Next:** [10. The Embedded Profile](10-embedded-profile.md) (minimal protocol for microcontrollers)
