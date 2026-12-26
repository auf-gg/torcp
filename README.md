# Tor Control Panel (Rust)

Cross-platform (Windows + Linux) rewrite of the Delphi/VCL Windows application
[Tor Control Panel](https://github.com/abysshint/tor-control-panel), with an egui interface.

Architecture and Delphi → Rust module map:
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md). Every setting, its default and the torrc
options it drives: [`docs/SETTINGS_MAP.md`](docs/SETTINGS_MAP.md).

## Install

Packages are on the [releases page](https://github.com/auf-gg/torcp/releases), for x86_64 and
aarch64 (ARM):

| System | Package |
|---|---|
| Arch Linux | AUR: `torcp` (builds the sources) or `torcp-bin` |
| Debian, Ubuntu | `torcp-<version>-<arch>-linux.deb` (Ubuntu 22.04, Debian 12 or newer) |
| Fedora, openSUSE | `torcp-<version>-<arch>-linux.rpm` |
| Windows 10/11 | `torcp-<version>-<arch>-setup.exe`, or the portable zip |

The Linux packages use the tor of the system. Debian and Ubuntu start it as a service on
port 9050, which the panel needs too: `sudo systemctl disable --now tor`, or choose another
SOCKS port in Options → Network. The Windows packages bring the Tor Expert Bundle; there is
none for ARM, so that package holds the x86_64 one, which Windows 11 emulates.

The Windows build looks for a new release while tor is connected, and only through tor. The
menu of the gear button checks at any time, directly when tor is not connected, and installs
the new version. Options → General switches the check off or lets the program install updates
by itself, at its next start. Every download is compared with `SHA256SUMS` of the release.

## Build and run

```bash
cargo build --release
./target/release/torcp                 # profile "User"
./target/release/torcp --profile=Work  # another profile
./target/release/torcp --demo          # synthetic data, never starts tor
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
# → target/win/x86_64-pc-windows-gnu/release/torcp.exe
```

The executable needs only system DLLs (Windows 10 or newer). Release builds use the
GUI subsystem, so no console window opens.

### Packages

* `tools/package_windows.sh <arch> <torcp.exe> <output directory>`: the installer
  (`dist/windows/installer.nsi`) and the portable zip, with the latest stable Tor Expert
  Bundle (signature checked) and the country database.
* `tools/package_linux.sh <arch> <torcp> <output directory>`: tar.gz, deb and rpm.

A tag `v<version>`, equal to the version in `Cargo.toml`, runs `.github/workflows/build.yml`
(all packages and the GitHub release) and `aur.yml` (both AUR packages from `dist/aur`; needs
the secret `AUR_SSH_PRIVATE_KEY`).

## Where things live

* Profile directory: `<program dir>/Data/<profile>/` when the program directory is
  writable (portable mode) and holds no installed copy, otherwise the per-user config
  directory (`~/.config/torcontrolpanel/<profile>/`,
  `%APPDATA%\TorControlPanel\config\<profile>\`). Uninstalling keeps it.
  It holds `settings.toml`, `torrc`, `network-cache.toml`, the tor `DataDirectory`
  (`tor/`), hidden services and `logs/`. One running instance per profile.
* "Start with the system" (Options → General) writes
  `~/.config/autostart/torcp-<profile>.desktop` or a value of the `Run` registry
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
