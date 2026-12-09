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

/// A caption right-aligned in its grid column, as the Delphi `taRightJustify` labels.
fn caption(ui: &mut Ui, text: String) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.label(format!("{text}:"));
    });
}

/// `gbTraffic`/`gbMaxTraffic`/`gbSession`/`gbTotal`: a group box with two captioned values.
fn counter_group(ui: &mut Ui, id: &str, title: String, rows: [(String, String); 2], hint: Option<String>) {
    let response = ui
        .group(|ui| {
            ui.set_width(150.0);
            ui.strong(title);
            egui::Grid::new(("status-counter", id)).num_columns(2).spacing([4.0, 2.0]).show(ui, |ui| {
                for (label, value) in rows {
                    caption(ui, label);
                    ui.label(value);
                    ui.end_row();
                }
            });
        })
        .response;
    if let Some(hint) = hint {
        response.on_hover_text(hint);
    }
}

/// `paStatus`: traffic counters, the speed graph, `gbInfo` and `gbServerInfo`.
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
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            let last = samples.last().copied().unwrap_or_default();
            counter_group(
                ui,
                "speed",
                tr("211", "Speed"),
                [(download.clone(), speed(last.down.into())), (upload.clone(), speed(last.up.into()))],
                None,
            );
            // MaxDLSpeed/MaxULSpeed over the kept samples.
            let max_down = samples.iter().map(|s| s.down).max().unwrap_or(0);
            let max_up = samples.iter().map(|s| s.up).max().unwrap_or(0);
            counter_group(
                ui,
                "max",
                tr("175", "Maximum"),
                [(download, speed(max_down.into())), (upload, speed(max_up.into()))],
                None,
            );
            counter_group(
                ui,
                "session",
                tr("229", "Total per session"),
                [(received.clone(), bytes(status.received)), (sent.clone(), bytes(status.sent))],
                None,
            );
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
            counter_group(
                ui,
                "total",
                tr("403", "Total for all time"),
                [(received, total_down), (sent, total_up)],
                hint,
            );
        });
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.strong(tr("220", "Speed graph"));
            graph.show(ui, samples);
        });
    });
    ui.add_space(4.0);
    status_info(ui, status, settings);
    if let Some(server) = &status.server {
        ui.add_space(4.0);
        server_info(ui, server);
    }
}

/// `gbInfo`: two columns of right-aligned captions, as in Main.dfm.
fn status_info(ui: &mut Ui, status: &ClientStatus, settings: &tcp_core::settings::Settings) {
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
    let mut rows = vec![
        [(tr("223", "Client version"), version), (tr("225", "SOCKS proxy"), or_disabled(&status.socks))],
        [(tr("224", "Profile"), profile), (tr("593", "HTTP proxy"), or_disabled(&status.http))],
        [(tr("599", "Filter mode"), filter_mode), (tr("444", "Network scanner"), scanner)],
    ];
    if settings.network.use_exit_chain {
        rows.push([(tr("709", "Exit chain"), or_disabled(&status.exit_chain)), (String::new(), String::new())]);
    }
    ui.group(|ui| {
        ui.set_width(ui.available_width() - 16.0);
        ui.strong(tr("222", "Information"));
        egui::Grid::new("client-info").num_columns(4).spacing([6.0, 4.0]).show(ui, |ui| {
            for row in rows {
                for (column, (label, value)) in row.into_iter().enumerate() {
                    if label.is_empty() {
                        ui.label("");
                    } else {
                        caption(ui, label);
                    }
                    // The first value column keeps the second one apart, as lbClientVersion does.
                    ui.horizontal(|ui| {
                        if column == 0 {
                            ui.set_min_width(180.0);
                        }
                        ui.label(value);
                    });
                }
                ui.end_row();
            }
        });
    });
}

/// `gbServerInfo`, shown in relay and bridge modes.
fn server_info(ui: &mut Ui, server: &crate::view_model::ServerInfo) {
    let none = tr("260", "Not defined");
    let or_none = |s: &str| if s.is_empty() { none.clone() } else { s.to_owned() };
    ui.group(|ui| {
        ui.set_width(ui.available_width() - 16.0);
        ui.strong(tr("121", "Server"));
        egui::Grid::new("server-info").num_columns(2).spacing([6.0, 4.0]).show(ui, |ui| {
            caption(ui, tr("gui.server.address", "Server address"));
            ui.label(or_none(&server.address));
            ui.end_row();
            caption(ui, tr("gui.server.fingerprint", "Fingerprint"));
            ui.horizontal(|ui| {
                ui.label(or_none(&server.fingerprint));
                if !server.fingerprint.is_empty() && crate::icons::menu_button(ui, crate::icons::menu::COPY).clicked() {
                    ui.ctx().copy_text(server.fingerprint.clone());
                }
            });
            ui.end_row();
            if !server.bridge_line.is_empty() {
                caption(ui, tr("gui.server.bridge", "Bridge"));
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(&server.bridge_line).truncate());
                    if crate::icons::menu_button(ui, crate::icons::menu::COPY).clicked() {
                        ui.ctx().copy_text(server.bridge_line.clone());
                    }
                });
                ui.end_row();
            }
            if !server.upnp.is_empty() {
                caption(ui, "UPnP".to_owned());
                ui.label(&server.upnp);
                ui.end_row();
            }
        });
    });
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
    let height = ui.available_height();
    let width = ui.available_width();
    ui.horizontal_top(|ui| {
        ui.allocate_ui(egui::vec2(width * 0.29, height), |ui| {
            let mut cols = columns(&[
                ("gui.col.id", "ID", Integer, 40.0),
                ("gui.col.purpose", "Purpose", Text, 120.0),
                ("212", "↓ DL", Size, 75.0),
                ("213", "↑ UL", Size, 75.0),
                ("528", "Streams", Integer, 55.0),
            ]);
            hide_traffic(&mut cols, options.show_circuits_traffic, &[2, 3]);
            grid(ui, "circuits", &mut state.circuits, &cols, commands, GridMenu::Circuits);
        });
        ui.separator();
        ui.vertical(|ui| {
            ui.set_width((width * 0.68).max(100.0));
            ui.allocate_ui(egui::vec2(ui.available_width(), height * 0.3), |ui| {
                grid(
                    ui,
                    "circuit-path",
                    &mut state.path,
                    &super::relays::relay_columns()
                        .into_iter()
                        .enumerate()
                        .filter_map(|(i, c)| matches!(i, 0 | 1 | 2 | 3 | 6).then_some(c))
                        .collect::<Vec<_>>(),
                    commands,
                    GridMenu::Relays,
                );
            });
            ui.add_space(6.0);
            let streams_height = if options.show_streams_info { 0.38 } else { 0.64 };
            ui.allocate_ui(egui::vec2(ui.available_width(), height * streams_height), |ui| {
                let mut cols = columns(&[
                    ("330", "Target address", Text, 250.0),
                    ("327", "Circuit", Integer, 60.0),
                    ("212", "↓ DL", Size, 80.0),
                    ("213", "↑ UL", Size, 80.0),
                ]);
                hide_traffic(&mut cols, options.show_streams_traffic, &[2, 3]);
                grid(ui, "streams", &mut state.streams, &cols, commands, GridMenu::Streams);
            });
            if !options.show_streams_info {
                return;
            }
            ui.add_space(6.0);
            ui.allocate_ui(egui::vec2(ui.available_width(), height * 0.24), |ui| {
                let mut cols = columns(&[
                    ("544", "Source", Text, 130.0),
                    ("545", "Destination", Text, 150.0),
                    ("151", "Type", Text, 90.0),
                    ("212", "↓ DL", Size, 80.0),
                    ("213", "↑ UL", Size, 80.0),
                ]);
                hide_traffic(&mut cols, options.show_streams_traffic, &[3, 4]);
                grid(
                    ui,
                    "stream-info",
                    &mut state.details,
                    &cols,
                    commands,
                    GridMenu::Plain,
                );
            });
        });
    });
}
