# Tor Control Panel — Rust port: architecture

Port of the Delphi/VCL application [Tor Control Panel](https://github.com/abysshint/tor-control-panel)
(≈40k lines in its `source/` directory) to Rust. Targets: **Windows and Linux**. GUI:
**egui/eframe**. Settings: **TOML** (no migration of the old `Settings.ini`).
The Delphi sources are the behavioural reference. `Main.pas`/`Functions.pas` line numbers
quoted in this repository are approximate (upstream `7bdb827` plus the unreleased
exit-proxy work) and only help to find the original routine by name.

## Workspace

```
./
  Cargo.toml                 workspace, shared dependency versions
  crates/tcp-core            pure logic: model, parsing, validation, torrc, settings, i18n (no GUI, no tokio)
  crates/tcp-tor             runtime: tor process, control port, scanner, exit proxy, network helpers (tokio)
  crates/tcp-gui             eframe desktop app, binary `torcp`
  assets/                    i18n TOML files, icons (embedded with include_str!/include_bytes!)
  docs/                      this file, porting notes
```

Dependency direction: `tcp-gui → tcp-tor → tcp-core`. `tcp-core` never depends on tokio or egui.
`tcp-tor` never depends on egui: it reports to the GUI through channels plus a
`Waker = Arc<dyn Fn() + Send + Sync>` callback (the GUI passes `ctx.request_repaint`).

## Runtime model

* The GUI runs on the main thread (eframe). It owns a multi-thread tokio runtime.
* Long-running work (tor process, control connection, scanner, exit proxy, HTTP/DNS checks,
  consensus parsing) runs as tokio tasks / blocking tasks and sends typed events
  (`tcp_tor::...::Event`) to the GUI. The **producer** calls the waker right after
  enqueueing (the GUI passes `ctx.request_repaint`); the GUI drains every channel at the
  start of each frame with a `try_recv` loop.
* Event delivery is bounded and coalesced: high-rate state (bandwidth per second,
  bootstrap progress, scan progress) goes through `tokio::sync::watch` (latest value wins);
  discrete events (circuit/stream changes, log lines) use a bounded `mpsc`; when it is full
  the producer drops the oldest log lines / marks "resync needed" so the GUI re-reads a full
  snapshot (`GETINFO circuit-status`/`stream-status`) instead of blocking the control actor.
* The control connection is a single actor task owning the socket: it serialises commands,
  matches synchronous replies (`250-`/`250+` multi-line with dot-encoded data, `5xx`) in
  order, and routes asynchronous `650` events (incl. multi-line `650+`) to the event stream.
* GUI → runtime requests are method calls on cheap cloneable handles (`ControlHandle`,
  `ScannerHandle`, ...) that enqueue commands.
* No `Rc<RefCell>` across threads, no blocking in the UI thread (file parsing of the
  consensus may take ~1 s → `spawn_blocking`).

## Data layout (profiles)

Mirrors `TorControlPanel.dpr`, adapted per OS:

* Profile name from `--profile=<name>` (default `User`).
* Portable mode: `<exe_dir>/Data/<profile>/` when `<exe_dir>` is writable, holds no copy
  that the Windows installer made and the per-user dir does not exist yet; otherwise the per-user dir
  (`directories::ProjectDirs("", "", "TorControlPanel")` config dir + `/<profile>/`;
  e.g. `%APPDATA%\TorControlPanel\config\User\`, `~/.config/torcontrolpanel/User/`).
* Single instance per profile: exclusive `fs4` lock on `<user_dir>/lock.tcp`; second
  instance exits.
* Files in the user dir: `settings.toml` (program settings), `torrc` (tor config, edited
  in place preserving comments — tor's own format), `network-cache.toml` (GeoIP/ping/ports
  cache), `bridges-cache.toml`, tor `DataDirectory` (`<user_dir>/tor/`), hidden services,
  `logs/`.
* Tor binary search order: `<exe_dir>/Tor/`, `<exe_dir>/` (as `TorDirs`), then `PATH`
  (Linux packaged tor). Pluggable transports: `TransportDirs`, then `PATH`. GeoIP files:
  `GeoIpDirs`, then `/usr/share/tor/` on Linux.

## Platform specifics

| Delphi feature | Rust approach |
|---|---|
| Job object kills tor with the panel | Windows: Job Object `KILL_ON_JOB_CLOSE` (windows-sys). Linux: `prctl(PR_SET_PDEATHSIG)` in `pre_exec`. Both: tor started with `__OwningControllerProcess <pid>`, killed on drop. |
| Hidden console window, stdout pipe | `std::process`/`tokio::process` with piped stdout; Windows `CREATE_NO_WINDOW`. |
| Tray icon + balloon hints | Windows: `tray-icon` crate. Linux: `ksni` (StatusNotifierItem on its own thread, no GTK), events forwarded over a channel + repaint. Wayland cannot hide a window, so on Linux it is closed and opened again. Without a working tray the window is never hidden (minimize-to-tray disabled). |
| Updates (not in Delphi) | Windows only, `tcp-gui/src/update.rs`: the redirect of `releases/latest` names the version, the installer of the release replaces the files of an installed or portable copy. |
| VCL styles / themes | egui light/dark visuals + accent color presets. |
| UPnP (COM NATUPnP) | `igd-next`. |
| ICMP ping (Synapse pingsend) | Windows: `IcmpSendEcho`; Linux: unprivileged ICMP datagram socket. Optional TCP-connect RTT fallback is labelled as such, never stored as ICMP ping. |
| Registry, shortcuts, `ExtractShortPathName` | Dropped or Windows-only behind `cfg(windows)`. |

## Conventions

* Code, identifiers, comments, commit messages: English. UI strings: only through
  `tcp_core::i18n` (string IDs identical to the Delphi IDs, e.g. `"100"` = Start).
* Errors: `thiserror` enums in libraries; the GUI reports them as user-facing notices. No `unwrap()` on
  data that comes from files, tor or the network.
* Every parser/validator gets unit tests; fixtures under `crates/<crate>/tests/fixtures/`
  (small, hand-made or trimmed real tor files).
* Each module starts with a `//!` doc naming the Delphi routines it ports.
* Keep files under ~1500 lines; split into submodules (`foo/mod.rs` + parts).
* Shared data shapes live in `tcp_core::model` — extend it, do not duplicate.
* Port behaviour, not structure: VCL control juggling (enable/disable, captions) becomes
  egui state rendering; global mutable state becomes owned structs.

## Module map (Delphi → Rust)

### tcp-core
| Module | Delphi sources |
|---|---|
| `model` | records/enums from `Main.pas` 17–103 and `ConstData.pas` (done, shared) |
| `consts` | remaining `ConstData.pas` constants/static tables (purposes tables, reserved ranges, URLs, defaults, plot intervals, log levels, policy/mask types) |
| `net` | `ClassData.pas` (IPv4/IPv6 radix trees), address helpers from `Functions.pas` (`GetAddressType`, `IpInReservedRanges`, `IpToMask`, `IsIPv4/6`, `FormatHost`, `GetAddressFromSocket`, `GetPortFromSocket`, `TryParseSocket`, `ExtractDomain`, `RemoveBrackets`/`HasBrackets`) |
| `validate` | `Valid*` functions of `Functions.pas` (`ValidHost`, `ValidNode`, `ValidAddress`, `ValidBridge`, `ValidTransport`, `ValidSocket`, `ValidPolicy`, `ValidFallbackDir`, `ValidHash`, `ValidInt`, `ValidFloat`, `ValidKeyValue`, `ValidData`, `CheckEditString`) |
| `bridge` | `TBridge`, `TFallbackDir`, `TTarget`: `TryParseBridge`, `TryParseFallbackDir`, `TryParseTarget`, `GetBridgeIp`, bridge string formatting (`GetBridgeStr`, `GetFallbackStr` from Main.pas 11426–11568) |
| `torrc` | `TConfigFile` + `LoadConfig/SaveConfig/GetConfig/SetConfig/AddConfig/DeleteConfig/TryGetOption/GetOptionName/AddOptionToIndex` (comment-preserving line editor with option index) |
| `format` | `BytesFormat`, `FormatSizeToBytes`, `CompareNaturalText` and the `Comp*` comparators, `SortHostsList`, `SortNodesList`, `DeleteDuplicates*`, `SampleDown`, `CheckFileVersion`, `GetLogFileName`, `TranslateTime` logic (pluralisation) |
| `paths` | `TorControlPanel.dpr` path logic, `IsDirectoryWritable`, `FindFileStatic`, `GetRealDir` (`%ProgramDir%`/`%UserDir%` expansion), profile lock |
| `crypto` | `GetPasswordHash` (tor S2K `16:` hashed control password), `RandomString`, `Crypt`/`Decrypt` (only if still needed for stored secrets), `BytesToHex`/`StrToHex`/`HexToStr` |
| `geoip` | tor `geoip`/`geoip6` file parsing and lookup → `CountryId` (Main.pas `GetCountryValue`, `UpdateGeoFileID`, GeoIP loading in `LoadConsensusData`/FormCreate) |
| `consensus` | `LoadConsensusData` (2590–2812), `LoadDescriptorsData` (2813–3080): parse `cached-microdesc-consensus`/`cached-consensus`, `cached-descriptors(.new)`/`cached-microdescs` into `RouterInfo` maps |
| `routers` | relay filtering/selection logic: `ChangeRouters` (4777), `ShowRouters` (13939 — the filtering part), `ShowFilter`/`ChangeFilter`, `CalculateFilterNodes`/`CalculateTotalNodes`, `RouterInNodesList`, `SetNodes`, `CheckRouterFlags`, `LoadRoutersFilterData`/`SaveRoutersFilterdata`, `RoutersAutoSelect` (18971) + `GetUniqueKey`/`GetSortCompareByPriority`, network cache (`LoadNetworkCache`/`SaveNetworkCache`), bridges cache, `ExcludeUnsuitableBridges`, `LimitBridgesList`, `ExcludeUnsuitableFallbackDirs`, `GetRouterCsvData`, extract formats (`InsertExtractMenu` data part) |
| `i18n` | `Languages.pas` (built-in Russian defaults) + `Translations.ini` (en/de/es/zh) → `assets/i18n/*.toml`; `tr(id)`, plural time helpers, list headers, language switching, external language files |
| `settings` | every `GetSettings/SetSettings` key in `Main.pas` (311 keys, sections `Main`, `Network`, `Filter`, `Server`, `Lists`, `Log`, `Routers`, `Circuits`, `Scanner`, `Status`, `AutoSelNodes`, `Extractor`, `Templates`, `UserOverrides`, `Transports`, `Bridges`, `FallbackDirs`, `ServerTransportOptions`, `HiddenServices`) with defaults from `ResetOptions`/`LoadOptions`/`Defaults.ini`; `Defaults.ini` content as embedded defaults (builtin bridges, fallback dirs, transports) |

### tcp-tor
| Module | Delphi sources |
|---|---|
| `process` | `StartTor` (5935), `StopTor` (6150), `RestartTor`, `GetTorVersion` (20117), `TReadPipeThread` (1872–2046), `ExecuteProcess`/`ProcessExists`/`CreateJob` (Functions.pas), `CheckRequiredFiles` |
| `control` | `TControlThread` (3086–3870: auth, `GetData` event parsing, dir fetches, circuit flags), `GetControlEvents`, `ControlPortConnect`, `SendCommand`, `ChangeCircuit` (NEWNYM), `CloseCircuitInternal`/`CloseStreams`, `GetTorHs` (6816, ADD_ONION/hs info), bootstrap progress (`UpdateConnectProgress`), `ResetGuards` |
| `scanner` | `TScanThread` (2171), `TScanItemThread` (2111), `TPing`/`SendPing`, `ScanNetwork` (13402), `tmScannerTimer` (13510) scheduling logic, `PortTCPIsOpen` |
| `exit_proxy` | `ExitProxy.pas` (SOCKS5 chain through tor to an external SOCKS5 proxy, proxy checks) |
| `net` | `TSendHttpThread`/`SendDataThroughProxy` (external IP check through tor), `TDNSSendThread`/`GetDNSExternalAddress`, `GetServerInfo`, UPnP (`AddUPnPEntry`/`RemoveUPnPEntry`/`InitPortForwarding`), `GetLocalInterfaces` |

### tcp-gui
Window layout follows `Main.dfm`: main page (Start/Stop, change circuit, status/exit info,
buttons to the panels), panels **Options** (tabs General, Network, Filter, Server, Hidden
services, Lists, Other), **Log**, **Status** (traffic graph + counters), **Circuits**
(circuits / streams / circuit info / streams info grids), **Relays** (routers grid + filter
grid), tray icon and menus. Reusable widgets: sortable multi-select data grid (replaces
`TStringGrid` + `Addons.pas`), list editor (replaces `TMemo` with hints/validation), traffic
plot (`pbTrafficPaint`), log view.

## Persistence safety

* `settings.toml`, `torrc` and caches are written atomically (write temp file in the same
  dir → fsync → rename); a failed save never truncates the previous file. There is one
  API for this: `tcp_core::paths::atomic_write(path, bytes)`; lanes that needed it before
  the merge keep a private copy marked `TODO(integrate)` to be replaced.
* Ownership: tor options (anything tor reads) live **only in torrc**; `settings.toml`
  holds program options only (UI state, scanner, filters, lists, templates…). The GUI reads
  tor options back from torrc, as the Delphi code does with `GetTorConfig`. See
  `docs/SETTINGS_MAP.md` for the split.
* Control port: SAFECOOKIE auth by default (verify the server hash; expected 32-byte cookie
  read from this profile's own `CookieAuthFile`, re-read after each tor start; no fallback
  to raw COOKIE, NULL auth refused). Password auth uses tor's hashed password in torrc and
  the clear password only in memory/settings (settings file gets user-only permissions; the
  UI warns that it is stored in plain text). Secrets are never logged. Loopback only.
* torrc edits preserve repeated options, grouped hidden-service blocks and comments; the
  panel never sends `SAVECONF`. If torrc changed on disk since it was loaded, the GUI
  reports the conflict instead of overwriting silently. Failed `SIGNAL RELOAD`/`SETCONF`
  is shown to the user.
* Process lifecycle: tor starts with `__OwningControllerProcess`, then the panel
  authenticates and sends `TAKEOWNERSHIP` + `RESETCONF __OwningControllerProcess`. The
  profile lock is held until the tor child is reaped; lock and Job handles are not
  inheritable. No PID-only kills of stale processes.
* Exit proxy and every SOCKS client: connect only to tor's SOCKS port, pass hostnames as
  SOCKS5 domain names (no local DNS), bounded handshakes/buffers/sessions, fail closed.
* Persisted data stores country codes (`"de"`), never `CountryId` indices.
