# aperio-desktop

Aperio for people who do not use a terminal: a window to connect to one or more
servers, share a program or a folder of this computer, and let others connect
to something here, such as a database or a game, or connect to
[theirs](../docs/05-traffic-and-tunnels.md#part-2-private-tcpudp-tunnels). What
is shared can have a [public port](../docs/05-traffic-and-tunnels.md#public-listeners)
too, for people without Aperio. It takes over an `aperio.yaml` that is there
already. It is in the [Microsoft Store](https://apps.microsoft.com/detail/9PHGPJ27J3FF),
and the installers for Windows and the Mac are with every
[release](https://github.com/co3moz/aperio/releases/latest).

The client is in the same program. Started as `aperio-desktop client`, it is
`aperio-client` with that one's command line and no window, and the window runs
it that way, for every server up to three of them: one for the websites, one for
the connections it offers and one for the ones it uses, so that a change to one
leaves the others alone. They stay until there is nothing left for them to do.
What takes only an answer, such as whether a server takes a token, starts none:
security software may look at a program again every time it is started. The window writes their configurations, tells them to
read them again and shows what they report
([`--events`](../docs/02-configuration.md#running-the-client-from-another-program)).

The page is there for as long as the app is, for it says what stopped working,
but it is drawn only in a window that somebody can see. On Windows `lib.rs`
tells WebView2 so when the window is closed or minimized; on a Mac the system
does it. A browser slows the timers of such a page down, so one that has to be
on time is `api.wait`, which is Rust's. What moves without an end is drawn again
for every refresh of the screen, also when nothing else happens: keep it to what
somebody waits for, and to the window they work in.

| Where | What |
| --- | --- |
| `src/` | The page in the window: React. `moves.tsx` is how things move, `busy.tsx` the screen for what takes a while |
| `src/languages/` | What it says in the languages of the dashboard. The key is the English sentence, and tests on both sides keep the list the same |
| `src-tauri/src/lib.rs` | The window and the icon beside the clock |
| `src-tauri/src/commands.rs` | What the page may ask for |
| `src-tauri/src/app.rs` | What is set up, for every server |
| `src-tauri/src/session.rs` | What runs for one of them |
| `src-tauri/src/link.rs` | The `aperio://` links with which the dashboard signs the app in |
| `src-tauri/src/engine.rs` | Starts, reloads and stops the client, and asks what needs none |
| `src-tauri/src/settings.rs` | What was set up. `settings/plan.rs` is the configurations it means, `settings/import.rs` reads one |
| `src-tauri/src/status.rs` | The client's events, as the state of each card |
| `src-tauri/src/ports.rs` | The programs of this computer that can be shared |
| `src-tauri/src/log.rs` | What the clients said, in one readable file |

Everything is kept in `~/.aperio/desktop`. The configurations are in a folder
for each server under `servers/`, and also run from a terminal:
`aperio-client --config aperio.yaml` and `aperio-client --config tunnels.yaml`
share, and `aperio-client --config binds.yaml bind` uses.

A change is tried the way `aperio-client check --config-only` does it before it
is kept, so a setting the client does not take never reaches one that is
running. The forms
for a service's settings come from the client's own schema, by way of the
dashboard's snapshot of it, and what they have no field for is edited as YAML.

## Development

Needs Rust, Node, and what [Tauri asks for](https://v2.tauri.app/start/prerequisites/).

```bash
npm install --legacy-peer-deps
npm run dev      # the app, with the page reloading as it is edited
npm run build    # the installer, in the target directory under release/bundle
npm run build:mac  # on a Mac: a .dmg for Apple's processors and Intel's
npm run pack:msix  # after a build: the package for the Microsoft Store
npm test         # the page's sentences and their translations
```

The Rust side is a Cargo workspace of its own, so run `cargo test` and
`cargo clippy` in `src-tauri/`. Its version is the one in
`src-tauri/Cargo.toml` and has to be the client's, which one of the client's
tests holds it to.

`APERIO_DESKTOP_DIR` names another folder than `~/.aperio/desktop`, for trying
something apart from your own settings. Only one copy runs at a time; one built
with `--config '{"identifier":"io.github.co3moz.aperio.try"}'` runs beside an
installed one.

The installer tells the system that `aperio://` links are this app's. A build
that is run from its folder takes one as its argument:
`aperio-desktop "aperio://connect?server=https://aperio.example.com&token=..."`.

## The Microsoft Store

A release run packs `Aperio_<version>_x64.msix` and keeps it as the artifact
`microsoft-store-package`. Somebody uploads it in Partner Center, and Microsoft
signs what it accepts, so it is not an asset of the release. The manifest is
`src-tauri/store/AppxManifest.xml`, and what to enter beside the package is in
`src-tauri/store/listing.md`. Its version has one more in front, `1.14.7.0` for
0.14.7: the Store takes none that starts with a 0.

`src-tauri/src/store.rs` is what that copy does in another way: how it starts
with the computer, how it shows a notification, and that it does not look for
updates. The `desktop_store` box of the `Chore` workflow installs a package and
uses it with `scripts/try-store.ps1`, and runs Microsoft's own checks. Do not
run that script on a computer you want to keep as it is.

## Not there yet

- The installers are not signed, only the Store's copy is. Windows warns before
  the installer runs, and security software may hold a program it has never seen
  for a while at its first start.
- Only a release builds it: CI neither compiles nor tests it on a push. For the
  Mac there is a trial besides, the `desktop_mac` box of the `Chore` workflow's
  Run button. It installs the `.dmg` and uses it with `scripts/try-mac.sh`, once
  by hand and once with Homebrew, and keeps it with pictures of the screen.
- Apple has not notarized the app, so macOS does not open one that was
  downloaded until somebody presses Open Anyway in System Settings, Privacy &
  Security. `xattr -cr /Applications/Aperio.app` takes the mark of the download
  off instead, and so does the cask that `tools/packaging/render-manifests.sh`
  writes.
- It asks GitHub for the newest release that fits the server and offers to
  download it, and does not install it by itself.
- Of an `aperio.yaml` it takes `services:`, `tunnels:`, `binds:`, `defaults:`,
  `serve_spa` and `serve_404`. It names the other keys it leaves out.
