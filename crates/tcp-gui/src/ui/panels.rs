//! Main.dfm paStatus/paCircuits/paRouters grids and traffic counters.

use egui::Ui;

use crate::{
    i18n_shim::tr,
    view_model::{AppCommand, ClientStatus},
    widgets::{
        grid::{DataGrid, DataType, GridColumn},
        traffic::{TrafficGraph, bytes},
    },
};

use super::options::{page::Page, spec_types::Bounds};
use super::{CircuitsViewState, GridView};

pub(crate) fn columns(specs: &[(&str, &str, DataType, f32)]) -> Vec<GridColumn> {
    specs
        .iter()
        .map(|(id, title, kind, width)| GridColumn::new(tr(id, title), *kind, *width))
        .collect()
}

/// Extra context-menu items of a grid.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GridMenu {
    Plain,
    Circuits,
    Streams,
    /// Rows are relays (circuit path): offer the extract menu.
    Relays,
}

pub(crate) fn grid(
    ui: &mut Ui,
    id: &str,
    view: &mut GridView,
    columns: &[GridColumn],
    commands: &mut Vec<AppCommand>,
    menu: GridMenu,
) {
    let selected: Vec<String> = view.state.selected.iter().cloned().collect();
    DataGrid {
        id,
        columns,
        rows: &view.rows,
        revision: view.revision,
        multi_select: true,
    }
    .show(ui, &mut view.state, |ui, row| {
        if ui.button(tr("228", "Copy")).clicked() {
            ui.ctx().copy_text(
                row.cells
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\t"),
            );
            ui.close();
        }
        if menu == GridMenu::Circuits {
            // miCircuitsDestroy: the circuit, its connections, all exit circuits.
            ui.menu_button(tr("524", "Destroy"), |ui| {
                if ui.button(tr("527", "Circuit")).clicked() {
                    commands.push(AppCommand::CloseCircuit(row.id.clone()));
                    ui.close();
                }
                if ui.button(tr("528", "Connections")).clicked() {
                    commands.push(AppCommand::CloseCircuitStreams(row.id.clone()));
                    ui.close();
                }
                if ui.button(tr("529", "All exit circuits")).clicked() {
                    commands.push(AppCommand::DestroyExitCircuits);
                    ui.close();
                }
            });
            if ui.button(tr("284", "Refresh")).clicked() {
                commands.push(AppCommand::RefreshCircuits);
                ui.close();
            }
        }
        if menu == GridMenu::Relays {
            let ids = if selected.contains(&row.id) { selected.clone() } else { vec![row.id.clone()] };
            super::relays::extract_menu(ui, &ids, commands);
            super::relays::node_menu(ui, ids, commands);
        }
        if menu == GridMenu::Streams
            && let Some(target) = row.cells.first().map(|c| c.text.clone()).filter(|t| !t.is_empty())
            && ui.button(tr("542", "Open in browser")).clicked()
        {
            // miStreamsOpenInBrowserClick
            let url = if target.contains("://") { target } else { format!("http://{target}") };
            let _ = crate::shell::open(url);
            ui.close();
        }
        if menu == GridMenu::Streams && ui.button(tr("524", "Destroy")).clicked() {
            let ids = if selected.contains(&row.id) { selected.clone() } else { vec![row.id.clone()] };
            commands.push(AppCommand::CloseStreams(ids));
            ui.close();
        }
    });
}

/// Drops the traffic columns when their counters are off; the others keep their cells.
fn hide_traffic(cols: &mut Vec<GridColumn>, show: bool, indexes: &[usize]) {
    for (i, col) in cols.iter_mut().enumerate() {
        col.field = Some(i);
    }
    if !show {
        let mut i = 0;
        cols.retain(|_| {
            i += 1;
            !indexes.contains(&(i - 1))
        });
    }
}

/// A `taRightJustify` caption that ends at `right`, and its value beside it.
fn value_row(page: &mut Page, right: i16, top: i16, width: i16, label: &str, value: &str) {
    page.label(Bounds::new(right - 1, top, 1, 13), true, true, &format!("{label}:"));
    page.at(Bounds::new(right + 3, top, width, 13), true, |ui| {
        ui.add(egui::Label::new(value).truncate().selectable(true));
    });
}

/// `gbTraffic`/`gbMaxTraffic`/`gbSession`/`gbTotal`: a group box with two captioned values.
fn counter_group(page: &mut Page, top: i16, title: &str, rows: [(&str, String); 2], hint: Option<&str>) {
    let place = Bounds::new(12, top, 161, 57);
    page.group(place, title);
    if let Some(hint) = hint {
        page.at(place, true, |ui| ui.response().on_hover_text(hint));
    }
    for (i, (label, value)) in rows.into_iter().enumerate() {
        value_row(page, 107, top + 16 + 16 * i as i16, 62, label, &value);
    }
}

/// `paStatus`: traffic counters, the speed graph, `gbInfo` and `gbServerInfo` at their
/// Main.dfm places; a wider window widens the graph and the lower boxes.
pub fn status(
    ui: &mut Ui,
    graph: &mut TrafficGraph,
    samples: &[tcp_core::model::SpeedSample],
    status: &ClientStatus,
    settings: &tcp_core::settings::Settings,
) {
    use crate::widgets::traffic::speed;
    let (download, upload) = (tr("212", "Download"), tr("213", "Upload"));
    let (received, sent) = (tr("214", "Received"), tr("215", "Sent"));
    let size = ui.available_size().max(egui::vec2(793.0, 508.0));
    let width = size.x as i16 - 23;
    let page = &mut Page::new(ui, size);

    let last = samples.last().copied().unwrap_or_default();
    let rows = [(&*download, speed(last.down.into())), (&*upload, speed(last.up.into()))];
    counter_group(page, 6, &tr("211", "Speed"), rows, None);
    let max_down = samples.iter().map(|s| s.down).max().unwrap_or(0);
    let max_up = samples.iter().map(|s| s.up).max().unwrap_or(0);
    let rows = [(&*download, speed(max_down.into())), (&*upload, speed(max_up.into()))];
    counter_group(page, 66, &tr("175", "Maximum"), rows, None);
    let rows = [(&*received, bytes(status.received)), (&*sent, bytes(status.sent))];
    counter_group(page, 126, &tr("229", "Total per session"), rows, None);
    // miEnableTotalsCounter off: ∞ and no hint; on: the start date as the hint.
    let infinity = tcp_core::consts::INFINITY_CHAR.to_string();
    let (total_down, total_up, hint) = match status.totals {
        Some(t) => {
            let since = (t.since > 0)
                .then(|| chrono::DateTime::from_timestamp(t.since, 0))
                .flatten()
                .map(|d| d.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M:%S").to_string())
                .map(|date| tr("402", "Accounting start: %s").replace("%s", &date));
            (bytes(t.received), bytes(t.sent), since)
        }
        None => (infinity.clone(), infinity, None),
    };
    let rows = [(&*received, total_down), (&*sent, total_up)];
    counter_group(page, 187, &tr("403", "Total for all time"), rows, hint.as_deref());

    page.group(Bounds::new(182, 6, width - 170, 238), &tr("220", "Speed graph"));
    page.area(Bounds::new(184, 21, width - 174, 221), true, |ui| graph.show(ui, samples));

    status_info(page, width, status, settings);
    if let Some(server) = &status.server {
        server_info(page, width, server);
    }
}

/// `gbInfo`: two columns of right-aligned captions, as in Main.dfm.
fn status_info(page: &mut Page, width: i16, status: &ClientStatus, settings: &tcp_core::settings::Settings) {
    let or_disabled = |s: &str| if s.is_empty() { tr("226", "Disabled") } else { s.to_owned() };
    let version = if status.version.is_empty() { tr("110", "Not defined") } else { status.version.clone() };
    let profile = if status.profile == "User" { tr("104", "Default") } else { status.profile.clone() };
    let filter_mode = {
        use tcp_core::settings::FilterMode;
        let index = match settings.filter.filter_mode {
            FilterMode::None => 0,
            FilterMode::Countries => 1,
            FilterMode::Favorites => 2,
        };
        let modes = tr("165", "No filtering,Selected countries,Favorite nodes");
        modes.split(',').nth(index).unwrap_or_default().trim().to_owned()
    };
    let s = &settings.scanner;
    let scanner = if s.enable_ping_measure || s.enable_detect_alive_nodes {
        if s.auto_scan_new_nodes { tr("380", "Automatic mode") } else { tr("381", "Manual mode") }
    } else {
        tr("226", "Disabled")
    };
    const TOP: i16 = 247;
    page.group(Bounds::new(12, TOP, width, 70), &tr("222", "Information"));
    value_row(page, 112, TOP + 16, 190, &tr("223", "Client version"), &version);
    value_row(page, 112, TOP + 32, 190, &tr("224", "Profile"), &profile);
    value_row(page, 112, TOP + 48, 190, &tr("599", "Filter mode"), &filter_mode);
    value_row(page, 419, TOP + 16, 150, &tr("225", "SOCKS proxy"), &or_disabled(&status.socks));
    value_row(page, 419, TOP + 32, 150, &tr("593", "HTTP proxy"), &or_disabled(&status.http));
    value_row(page, 419, TOP + 48, 150, &tr("444", "Network scanner"), &scanner);
    if settings.network.use_exit_chain {
        // Not in Main.dfm: the local port of the exit proxy chain.
        value_row(page, 640, TOP + 16, 130, &tr("709", "Exit chain"), &or_disabled(&status.exit_chain));
    }
}

/// `gbServerInfo`, shown in relay and bridge modes.
fn server_info(page: &mut Page, width: i16, server: &crate::view_model::ServerInfo) {
    const TOP: i16 = 320;
    page.group(Bounds::new(12, TOP, width, 177), &tr("121", "Server"));
    let none = tr("260", "Not defined");
    let rows = [
        (tr("gui.server.address", "Server address"), &server.address, false),
        (tr("gui.server.fingerprint", "Fingerprint"), &server.fingerprint, true),
        (tr("gui.server.bridge", "Bridge"), &server.bridge_line, true),
        ("UPnP".to_owned(), &server.upnp, false),
    ];
    let mut top = TOP + 16;
    for (i, (label, value, copy)) in rows.into_iter().enumerate() {
        // The bridge line and UPnP are shown only when they are known.
        if value.is_empty() && i > 1 {
            continue;
        }
        let copy = copy && !value.is_empty();
        let text = if value.is_empty() { &none } else { value };
        value_row(page, 112, top, width - 112 - if copy { 32 } else { 8 }, &label, text);
        if copy {
            page.at(Bounds::new(width - 18, top - 3, 24, 19), true, |ui| {
                let button = crate::icons::menu_button(ui, crate::icons::menu::COPY);
                if button.on_hover_text(tr("228", "Copy")).clicked() {
                    ui.ctx().copy_text(value.clone());
                }
            });
        }
        top += 20;
    }
}
/// Shows the selected circuit's details (Delphi `sgCircuitsSelectCell` → `ShowCircuitInfo`).
fn sync_selected_circuit(state: &mut CircuitsViewState) {
    let selected = state
        .circuits
        .state
        .focus
        .clone()
        .filter(|id| state.by_circuit.contains_key(id))
        .or_else(|| state.circuits.state.selected.iter().next().cloned())
        .or_else(|| state.circuits.rows.first().map(|r| r.id.clone()));
    let key = selected.clone().map(|id| (id, state.circuits.revision));
    if key == state.shown {
        return;
    }
    state.shown = key;
    let revision = state.circuits.revision;
    let detail = selected.and_then(|id| state.by_circuit.get(&id).cloned()).unwrap_or_default();
    state.path.replace(detail.path, revision);
    state.streams.replace(detail.streams, revision);
    state.details.replace(detail.info, revision);
}

/// `paCircuits`. `options` hides traffic columns and the connection details as
/// `miShowCircuitsTraffic`, `miShowStreamsTraffic` and `miShowStreamsInfo` do.
pub fn circuits(
    ui: &mut Ui,
    state: &mut CircuitsViewState,
    options: &tcp_core::settings::CircuitsSettings,
    commands: &mut Vec<AppCommand>,
) {
    use DataType::*;
    sync_selected_circuit(state);
    // lbCircuitsCount, lbStreamsCount, lbCircuitPurpose and lbCircuitInfoTime.
    let selected = state.shown.as_ref().and_then(|(id, _)| state.by_circuit.get(id));
    ui.horizontal(|ui| {
        let (all, streams) = state.totals;
        let shown = state.circuits.rows.len();
        ui.label(
            tr("349", "Circuits: %d of %d")
                .replacen("%d", &shown.to_string(), 1)
                .replacen("%d", &all.max(shown).to_string(), 1),
        );
        ui.add_space(24.0);
        ui.label(format!("{}: {streams}", tr("350", "Connections")));
        ui.add_space(24.0);
        ui.label(selected.map_or_else(|| tr("662", "Not defined"), |d| d.purpose.clone()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let created = selected
                .and_then(|d| d.created)
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .map(|d| d.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M:%S").to_string())
                .unwrap_or_else(|| tr("110", "Not defined"));
            ui.label(format!("{}: {created}", tr("221", "Created")));
        });
    });
    // Main.dfm: sgCircuits is 220 px wide; sgCircuitInfo, sgStreams and sgStreamsInfo take
    // 108, 209 and 125 px of the 464 px beside it.
    const GAP: f32 = 10.0;
    use crate::icons::main as icon;
    let size = ui.available_size().max(egui::vec2(400.0, 200.0));
    let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let left = (size.x * 0.28).clamp(224.0, 330.0);
    let mut place = |ui: &mut Ui, rect: egui::Rect, id: &str, view: &mut GridView, cols: &[GridColumn], menu| {
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect));
        grid(&mut ui, id, view, cols, commands, menu);
    };
    let mut cols = columns(&[
        ("gui.col.id", "ID", Integer, 26.0),
        ("gui.col.purpose", "Purpose", Text, left - 193.0),
    ]);
    cols.extend([
        GridColumn::new(tr("212", "Download"), Size, 48.0).icon(icon::BYTES_READ),
        GridColumn::new(tr("213", "Upload"), Size, 48.0).icon(icon::BYTES_WRITTEN),
        GridColumn::new(tr("528", "Connections"), Integer, 35.0).icon(icon::MIDDLE),
    ]);
    if !options.show_circuits_traffic {
        cols[1].width += 108.0;
    }
    hide_traffic(&mut cols, options.show_circuits_traffic, &[2, 3]);
    let (circuits, rest) = area.split_left_right_at_x(area.left() + left);
    place(ui, circuits, "circuits", &mut state.circuits, &cols, GridMenu::Circuits);

    let rest = rest.with_min_x(rest.left() + GAP);
    let (path, rest) = rest.split_top_bottom_at_y(rest.top() + rest.height() * 0.24);
    let cols: Vec<_> = super::relays::relay_columns()
        .into_iter()
        .enumerate()
        .filter_map(|(i, c)| matches!(i, 0 | 1 | 2 | 3 | 6).then_some(c))
        .collect();
    place(ui, path, "circuit-path", &mut state.path, &cols, GridMenu::Relays);

    let rest = rest.with_min_y(rest.top() + GAP);
    let info_height = if options.show_streams_info { rest.height() * 0.37 } else { -GAP };
    let (streams, info) = rest.split_top_bottom_at_y(rest.bottom() - info_height - GAP);
    let mut cols = columns(&[
        ("330", "Target address", Text, rest.width() - 210.0),
        ("327", "Circuit", Integer, 50.0),
        ("212", "↓ DL", Size, 55.0),
        ("213", "↑ UL", Size, 55.0),
    ]);
    hide_traffic(&mut cols, options.show_streams_traffic, &[2, 3]);
    place(ui, streams, "streams", &mut state.streams, &cols, GridMenu::Streams);
    if !options.show_streams_info {
        return;
    }
    let mut cols = columns(&[
        ("544", "Source", Text, 143.0),
        ("545", "Destination", Text, 143.0),
        ("151", "Type", Text, rest.width() - 450.0),
        ("212", "↓ DL", Size, 55.0),
        ("213", "↑ UL", Size, 55.0),
    ]);
    hide_traffic(&mut cols, options.show_streams_traffic, &[3, 4]);
    let info = info.with_min_y(info.top() + GAP);
    place(ui, info, "stream-info", &mut state.details, &cols, GridMenu::Plain);
}
