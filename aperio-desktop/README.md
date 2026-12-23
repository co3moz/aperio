# aperio-desktop

Aperio for people who do not use a terminal: a window to connect to a server,
share a program or a folder of this computer, and use a
[tunnel](../docs/05-traffic-and-tunnels.md#part-2-private-tcpudp-tunnels) of
another one, such as its database. **A first try, not released yet.** Windows
is the first target.

It does not tunnel anything itself. `aperio-client` comes with it and runs
beside it, once for what is shared and once for what is used. The window writes
its configuration, tells it to read it again and shows what it reports
([`--events`](../docs/02-configuration.md#running-the-client-from-another-program)).

| Where | What |
| --- | --- |
| `src/` | The page in the window: React, English and Turkish |
| `src-tauri/src/lib.rs` | What the page may ask for, the window, the icon beside the clock |
| `src-tauri/src/engine.rs` | Starts, reloads and stops the client |
| `src-tauri/src/settings.rs` | What was set up, and the configurations it means |
| `src-tauri/src/status.rs` | The client's events, as the state of each card |
| `src-tauri/src/ports.rs` | The programs of this computer that answer like a website |

Everything is kept in `~/.aperio/desktop`. The two configurations there also
run from a terminal: `aperio-client --config aperio.yaml` shares, and
`aperio-client --config binds.yaml bind` uses.

## Development

Needs Rust, Node, and what [Tauri asks for](https://v2.tauri.app/start/prerequisites/).

```bash
npm install --legacy-peer-deps
npm run dev      # the app, with the page reloading as it is edited
npm run build    # the installer, in the target directory under release/bundle
npm test         # the page's sentences and their translations
```

The Rust side is a Cargo workspace of its own, so run `cargo test` and
`cargo clippy` in `src-tauri/`. Its version is the one in
`src-tauri/Cargo.toml` and has to be the client's, which one of the client's
tests holds it to.

`APERIO_DESKTOP_DIR` names another folder than `~/.aperio/desktop`, for trying
something apart from your own settings.

## Not there yet

- It shares websites and folders only. A connection for others to use, such as
  a database, still has to be declared in an `aperio.yaml`.
- A program that is shared and not running is shown as shared.
- There is no log to look at or send along when something does not work.
- Nothing is signed. Windows warns before the installer runs, and security
  software may hold a program it has never seen for a while at its first start.
- It is not built or tested in CI, and has not been run on a Mac.
- It does not start with the computer, update itself, or open `aperio://` links.
