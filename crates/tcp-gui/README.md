# tcp-gui shell

`cargo run -p tcp-gui -- --demo` renders deterministic, synthetic relay/circuit/log/traffic
data. Without `--demo`, no Tor process or networking is started; commands report that
the runtime adapter is not connected.

## Options

Plain settings come from the generated `ui/options/spec.rs` (`tools/gen_options.py`:
tab, group box, kind, range, unit label, placeholder and Delphi string IDs, read from
Main.dfm and Languages.pas). `ui/options/layout.rs` is written by hand: the tabs stay one
scrolling column (a deliberate choice over Main.dfm's fixed multi-column pages), so it
lists the sections and their field order, indents sub-options as Main.dfm does and holds
the enable rules of the `Check*Controls` procedures. A test fails when a generated field is
neither placed nor listed as hidden. Collections and the country filter grid have editors
in `ui/options/special.rs`.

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
* `ListEditor { text }.show(ui, id, hint, impl Fn(&str) -> bool) -> bool`:
  multiline hint, per-line invalid highlighting, natural sort, deduplication,
  normalized CRLF/CR/NBSP paste. The result means text changed.
* `TrafficGraph::show(&mut self, ui, &[SpeedSample])`: DL/UL toggles, 1 minute
  through 24 hours, grid/axes/maxima and hover rates. `sample_down(&[[f64; 2]],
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
adapter can consume `WindowState` later. Turning off the `tray` feature removes GTK:

```sh
cargo build -p tcp-gui --no-default-features
```

Default Linux builds need GTK3 and appindicator development packages; GTK and its tray
objects live on a dedicated thread. Windows tray objects stay on the window thread.
Initialization failure keeps normal desktop minimize/close behavior. Some desktops
without an appindicator host may initialize a tray but not display it; explicit Exit
is always in the window menu. Windows behavior still needs a native Windows check.

## Visual capture

Use a private compositor, never the user's screen. `examples/capture.rs` refuses to
run unless `TCP_GUI_CAPTURE_HEADLESS=1`; it renders every panel/Options tab and writes
PNG files, including dark, connecting and compact previews. For example:

```sh
cargo build -p tcp-gui --example capture
hyprcage create -name tcp-gui-port -size 1100x760 -no-mirror -json
hyprcage launch -cwd "$PWD" -env TCP_GUI_CAPTURE_HEADLESS=1 \
  -env LIBGL_ALWAYS_SOFTWARE=1 hc-tcp-gui-port -- \
  "$PWD/target/debug/examples/capture" "$PWD/docs/screenshots"
hyprcage destroy hc-tcp-gui-port
```

Cage is a kiosk compositor and makes the native window fullscreen. The compact
preview is cropped to the compact UI's 380×112 area; native resize/position and
stay-on-top behavior require a conventional window manager for full verification.

### Side by side with the Delphi original

To compare with the original `TorControlPanel.exe`, run it and a `x86_64-pc-windows-gnu`
build of the port in one wine virtual desktop on a private screen: start each with
`wine explorer /desktop=cmp,1990x1090 <exe>` (same `WINEPREFIX`, `LANG` of the language
to compare). Cage keeps that desktop fullscreen, but the two programs float in it at their
own sizes. Wine has no symbol font such as Segoe UI Symbol, so a character missing from
egui's fonts shows as a box there, as on a Windows system without that font.
