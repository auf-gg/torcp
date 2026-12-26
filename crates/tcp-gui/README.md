# tcp-gui shell

`cargo run -p tcp-gui -- --demo` renders deterministic, synthetic relay/circuit/log/traffic
data. Without `--demo`, no Tor process or networking is started; commands report that
the runtime adapter is not connected.

## Options

Every tab is one page of Main.dfm's size (`page::SIZE`), visible without scrolling in the
800×604 window. `tools/gen_options.py` reads Main.dfm and Languages.pas and generates
`ui/options/spec.rs`: the fields (kind, range, placeholder, Delphi string IDs, place), the
group boxes, the constant labels and, in `spec::place`, the places of the remaining
controls. `ui/options/page.rs` draws controls at such a place. `ui/options/layout.rs` holds
the enable and visibility rules of the `Check*Controls` procedures; its tests check that
fields stay inside the page and do not cover each other. Collections and the country
filter grid have editors in `ui/options/special.rs`.

The header and the Status panel use the same `Page`; Log, Circuits and Relays follow the
Main.dfm order but take the size of the window. `theme::install_style` sets the 11 px font
and the spacing of the VCL controls; keep new controls to these metrics (rows about 23 px
apart, 21 px high). On Windows the font is the system's Tahoma.

## Not in the original

* The Proxy panel (`ui/proxies.rs`) replaces the `btnExitProxy` dialog; its button ends the
  panel row, so `sbStayOnTop` and `sbDecreaseForm` stand above it. A check asks
  `https://check.torproject.org/api/ip` through Tor and the proxy for the exit address.
* The application icon (`icons::Shield`, drawn by `tools/gen_icon.py`) glows by state in the
  title bar, the task bar and the tray: grey stopped, amber connecting, green connected, red
  when `ClientStatus::failed` is set (tor did not start, exited, or reports that it cannot
  connect).

* "Start with the system" on the General tab (`shell::{autostart, set_autostart}`) changes at
  once, like the theme; the system keeps the state, not `settings.toml`.

## Integration boundary

Domain types, including `SpeedSample`, come from `tcp_core::model`. Presentation rows
do not duplicate domain records. Data lanes implement:

```rust,ignore
trait CommandSink: Send {
    fn send(&self, command: AppCommand); // enqueue, never block
}

App::attach_runtime(&mut self, commands: Box<dyn CommandSink>) -> EventSink;
EventSink::send(&self, event: AppEvent) -> Result<(), std::sync::mpsc::SendError<AppEvent>>;
```

`EventSink` is cloneable and invokes the egui repaint waker after a send. `App::logic`
drains events (bounded to 8192 per frame without dropping any), including when hidden.
The shell owns a tokio runtime ready for runtime task adapters. Do not parse a
consensus, wait for a socket, or write configuration in a UI callback.

Commands: `Start`, `Stop`, `ChangeCircuit`, `CloseCircuit(String)`, `RefreshRelays`,
`ApplyOptions`, `ToggleVisible`, `ShowPanel(Panel)`, `Exit`.
`ApplyOptions` is only a placeholder signal: replace the preview draft with typed
settings and validation before attaching it to a real settings writer.

Events:

```rust,ignore
Status(ClientStatus)
Rows { kind: GridKind, revision: u64, rows: Vec<GridRow> }
Traffic(tcp_core::model::SpeedSample) // one second, bytes/sec
Log(LogLine)
Error(String)
TrayReady(bool)
Command(AppCommand) // tray -> UI
```

`ClientStatus` fields: `state: ConnectionState` (`Stopped`, `Connecting(u8)`, `Running`),
`version/exit_ip/country/profile: String`, `received/sent: u64`.
Use stable IDs (relay fingerprint/control-port circuit or stream ID) in `GridRow.id`.
Increment a grid revision whenever rows or any cell values change.

Cell order by `GridKind`:

* `Relays`: nickname, IPv4 address, country, bandwidth, port, version, ping, params.
* `Countries`: country, relay count, guard count.
* `Circuits`: ID, flags/purpose, downloaded, uploaded, stream count.
* `CircuitInfo`: nickname, IPv4 address, country, bandwidth, ping.
* `Streams`: target, circuit ID, downloaded, uploaded.
* `StreamInfo`: source, destination, protocol, downloaded, uploaded.

`i18n_shim::tr(id: &str, en_default: &str) -> String` translates through the
current `tcp_core::i18n` language. Strings the Delphi program has keep their Delphi
IDs (including comma-delimited headers); prefer an existing ID over a new one.
Port-only strings use `gui.*` IDs, with en/ru/de/es/zh texts in
`assets/gui-strings.toml`. A test fails when a `gui.*` ID used in the code lacks a
language or its English text differs from the code default, so add the table entry
together with the code.

## Widgets

* `DataGrid { id, columns, rows, revision, multi_select }.show(ui, &mut GridState,
  impl FnMut(&mut Ui, &GridRow))`: virtualized/resizable table, horizontal scrolling,
  three-state header sorting, natural text ordering, stable-ID Ctrl/Shift selection,
  Ctrl+A/C, arrows/Home/End/PageUp/PageDown and incremental column-prefix search.
  Click a cell or use Left/Right to choose the find column. The callback is the row
  context menu. `GridColumn` defines type/alignment/initial width.
  For integer/size/params/flags cells supply `GridCell.number: Option<i128>` using the
  raw numeric value, **not** the formatted bytes/ping/flag text. `CellIcon` accepts
  country codes (drawn from the `lsFlags` atlas), glyphs, or caller-owned texture IDs.
  `GridState.sort` and `scroll_top_on_sort` are serializable; egui persists column
  widths. Mutate sorting through `cycle_sort` to invalidate the order cache.
* `ListEditor { text }.show(ui, id, hint, read_only, impl Fn(&str) -> bool) -> bool`:
  fills its place; multiline hint, per-line invalid highlighting, normalized CRLF/CR/NBSP
  paste; natural sort, deduplication and clearing in the context menu. The result means
  text changed.
* `TrafficGraph::show(&mut self, ui, &[SpeedSample])`: fills its place;
  period (1 minute through 24 hours) and DL/UL toggles in the context menu, grid/axes/maxima and hover rates. `sample_down(&[[f64; 2]],
  usize) -> Vec<[f64; 2]>` ports Delphi's LTTB downsampling.
* `LogView::append(LogLine)`, `show(&mut self, ui)`, `find_next() -> Option<usize>`:
  bounded deque, virtualized unwrapped rows, wrap, autoscroll, copy, case-insensitive
  wraparound search, level separators. Wrapped rows currently render all lines.
* `helpers::{split_button, number_edit, reset_checkbox, reset_combo, labeled_hint,
  ellipsis_label}`: right/middle-click reset to defaults; numeric ranges are enforced.

## Icons

`assets/icons` holds the image lists of the Delphi `TorControlPanel.icons.res` as PNG
strips (MIT, abysshint & contributors, `assets/icons/LICENSE`). `icons::{button, main,
menu, flag}` return `egui::Image`s from them; light visuals use the `*_DARK` strips and
dark visuals the `*_LIGHT` ones, like `SetIconsColor`. Do not put symbol glyphs such as
`⚙ ☰ ▾` in labels: egui 0.38 embeds no symbol font, so Windows shows them as boxes.

## Window / tray / persistence

The shell exposes compact/expanded modes, panel split menus, theme/accent/zoom controls,
stay-on-top, Delphi `MINIMIZE_ON_*` rules and independent compact/expanded positions.
UI state is persisted with eframe storage, not the future core settings file. A settings
adapter can consume `WindowState` later.

Linux speaks StatusNotifierItem through `ksni` (no GTK); its `async-io` feature must match
accesskit, which shares zbus. Windows uses `tray-icon`, whose objects stay on the window
thread. A left click toggles the window; the second click of a double click is ignored.

Wayland cannot hide a window. On Linux `app::run` therefore closes it and opens a new one
later, while `App::run_hidden` keeps handling events; elsewhere `ViewportCommand::Visible`
is used. Without a working tray the window is never hidden. wine lacks
`Shell_NotifyIconGetRect`, so `tray-icon` drops every click there.

## Visual capture

Use a private compositor, never the user's screen. `examples/capture.rs` refuses to
run unless `TCP_GUI_CAPTURE_HEADLESS=1`; it renders every panel/Options tab and writes
PNG files, including dark, connecting and compact previews. For example:

```sh
cargo build -p tcp-gui --example capture
hyprcage create -name tcp-gui-port -size 800x604 -no-mirror -json
hyprcage launch -cwd "$PWD" -env TCP_GUI_CAPTURE_HEADLESS=1 \
  -env LIBGL_ALWAYS_SOFTWARE=1 hc-tcp-gui-port -- \
  "$PWD/target/debug/examples/capture" "$PWD/docs/screenshots"
hyprcage destroy hc-tcp-gui-port
```

Cage is a kiosk compositor and makes the native window fullscreen. The compact
preview is cropped to the compact UI's 335×91 area; native resize/position and
stay-on-top behavior require a conventional window manager for full verification.

### Side by side with the Delphi original

To compare with the original `TorControlPanel.exe`, run it and a `x86_64-pc-windows-gnu`
build of the port in one wine virtual desktop on a private screen: start each with
`wine explorer /desktop=cmp,1990x1090 <exe>` (same `WINEPREFIX`, `LANG` of the language
to compare). Cage keeps that desktop fullscreen, but the two programs float in it at their
own sizes. Wine has no symbol font such as Segoe UI Symbol, so a character missing from
egui's fonts shows as a box there, as on a Windows system without that font. A new prefix
has no Tahoma: copy `tahoma.ttf` of wine's own fonts to its `windows/Fonts`.
