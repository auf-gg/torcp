# Tor Control Panel (Rust)

Cross-platform (Windows + Linux) rewrite of the Delphi/VCL Windows application
[Tor Control Panel](https://github.com/abysshint/tor-control-panel), with an egui interface.

Architecture and Delphi → Rust module map:
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md). Every setting, its default and the torrc
options it drives: [`docs/SETTINGS_MAP.md`](docs/SETTINGS_MAP.md).

## Build and run

```bash
cargo build --release
./target/release/tor-control-panel                 # profile "User"
./target/release/tor-control-panel --profile=Work  # another profile
./target/release/tor-control-panel --demo          # synthetic data, never starts tor
```

A left click on the tray icon hides or shows the window. On Linux the tray is used only
while a StatusNotifier host is running; otherwise the window is never hidden.
`TCP_NO_TRAY=1` disables the tray at run time, `cargo build --no-default-features` builds
without it.

### Windows build from Linux

Needs the MinGW-w64 cross compiler (`x86_64-w64-mingw32-gcc`) and a Rust toolchain
(1.95 or newer) with the standard library for `x86_64-pc-windows-gnu`
(`rustup target add x86_64-pc-windows-gnu`). A separate target directory keeps the
Linux build cache intact:

```bash
CARGO_TARGET_DIR=target/win cargo build --release --target x86_64-pc-windows-gnu -p tcp-gui
# → target/win/x86_64-pc-windows-gnu/release/tor-control-panel.exe
```

The executable needs only system DLLs (Windows 10 or newer). Release builds use the
GUI subsystem, so no console window opens.

`tools/package_windows.sh` builds the executable and packs it with the latest stable
Tor Expert Bundle (signature checked; `tor\` holds `tor.exe` and the pluggable
transports) and the country database into `target/win/dist/TorControlPanel-win64.zip`.

## Where things live

* Profile directory: `<program dir>/Data/<profile>/` when the program directory is
  writable (portable mode), otherwise the per-user config directory
  (`~/.config/torcontrolpanel/<profile>/`, `%APPDATA%\TorControlPanel\<profile>\`).
  It holds `settings.toml`, `torrc`, `network-cache.toml`, the tor `DataDirectory`
  (`tor/`), hidden services and `logs/`. One running instance per profile.
* "Start with the system" (Options → General) writes
  `~/.config/autostart/tor-control-panel-<profile>.desktop` or a value of the `Run` registry
  key of the current user. The program must stay where it was when the box was ticked.
* tor is looked up in `<program dir>/Tor/`, `<program dir>/`, then `PATH`. A Tor Expert
  Bundle unpacked there works as is (its bundled libraries and `pluggable_transports/`
  are picked up automatically on Linux).
* GeoIP files: the profile directory, `<program dir>/Data/`, `<program dir>/Data/Tor/`,
  `<program dir>/`, `/usr/share/tor/`. `tools/fetch_geoip.sh <directory>` downloads the
  current `user-country` database of
  [ip-location-db](https://github.com/sapics/ip-location-db) (public domain) in tor's
  format; tor and the panel then use the same one.

## Crates

| Crate | Contents |
|---|---|
| `tcp-core` | model, IP/CIDR trees, validation, bridges, torrc editor, paths/profile lock, settings (TOML), i18n, GeoIP, consensus/descriptor parsing, relay database, settings → torrc (`apply`) |
| `tcp-tor` | tor process (job object / PDEATHSIG), control port (SAFECOOKIE, events, circuit state), scanner, exit proxy chain, network helpers (exit check, DNS, UPnP) |
| `tcp-gui` | egui application: main window, Options (7 tabs), Log, Status, Circuits, Relays, Proxy, tray, runtime controller |

Regenerators (they read the original Delphi sources; pass the `source/` directory of a
[Delphi checkout](https://github.com/abysshint/tor-control-panel)):
`tools/gen_settings.py` (settings schema + SETTINGS_MAP.md), `tools/gen_i18n.py`
(language files), `tools/gen_options.py` (Options tab field table), e.g.
`python3 tools/gen_options.py --source ../tor-control-panel/source`.

## Checks

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```
