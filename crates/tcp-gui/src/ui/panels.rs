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

pub fn status(
    ui: &mut Ui,
    graph: &mut TrafficGraph,
    samples: &[tcp_core::model::SpeedSample],
    status: &ClientStatus,
) {
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(160.0);
            let last = samples.last().copied().unwrap_or_default();
            for (label, down, up) in [
                (
                    tr("211", "Speed"),
                    crate::widgets::traffic::speed(last.down.into()),
                    crate::widgets::traffic::speed(last.up.into()),
                ),
                (
                    tr("229", "Total per session"),
                    bytes(status.received),
                    bytes(status.sent),
                ),
            ]
            .into_iter()
            .chain(status.totals.map(|t| {
                let since = chrono::DateTime::from_timestamp(t.since, 0)
                    .map(|d| d.with_timezone(&chrono::Local).format("%d.%m.%Y").to_string())
                    .unwrap_or_default();
                (format!("{} ({since})", tr("203", "Total")), bytes(t.received), bytes(t.sent))
            }))
            {
                ui.group(|ui| {
                    ui.set_min_width(145.0);
                    ui.strong(label);
                    ui.label(format!("↓ {down}"));
                    ui.label(format!("↑ {up}"));
                });
                ui.add_space(8.0);
            }
        });
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.strong(tr("220", "Speed graph"));
            graph.show(ui, samples);
        });
    });
    ui.separator();
    ui.group(|ui| {
        ui.set_width(ui.available_width() - 16.0);
        ui.strong(tr("222", "Information"));
        egui::Grid::new("client-info")
            .num_columns(2)
            .spacing([40.0, 8.0])
            .show(ui, |ui| {
                ui.label(format!(
                    "{}: {}",
                    tr("223", "Client version"),
                    status.version
                ));
                ui.label(format!("{}: {}", tr("224", "Profile"), status.profile));
                ui.end_row();
                let or_disabled = |s: &str| if s.is_empty() { tr("226", "Disabled") } else { s.to_owned() };
                ui.label(format!("{}: {}", tr("225", "SOCKS proxy"), or_disabled(&status.socks)));
                ui.label(format!("{}: {}", tr("593", "HTTP proxy"), or_disabled(&status.http)));
                ui.end_row();
                ui.label(format!("{}: {}", tr("709", "Exit chain"), or_disabled(&status.exit_chain)));
                if let Some(server) = &status.server {
                    let none = tr("260", "Not defined");
                    let or_none = |s: &str| if s.is_empty() { none.clone() } else { s.to_owned() };
                    ui.end_row();
                    ui.label(format!("{}: {}", tr("gui.server.address", "Server address"), or_none(&server.address)));
                    ui.horizontal(|ui| {
                        ui.label(format!("{}: {}", tr("gui.server.fingerprint", "Fingerprint"), or_none(&server.fingerprint)));
                        if !server.fingerprint.is_empty() && crate::icons::menu_button(ui, crate::icons::menu::COPY).clicked() {
                            ui.ctx().copy_text(server.fingerprint.clone());
                        }
                    });
                    if !server.bridge_line.is_empty() {
                        ui.end_row();
                        ui.horizontal(|ui| {
                            ui.label(format!("{}: {}", tr("gui.server.bridge", "Bridge"), server.bridge_line));
                            if crate::icons::menu_button(ui, crate::icons::menu::COPY).clicked() {
                                ui.ctx().copy_text(server.bridge_line.clone());
                            }
                        });
                    }
                    if !server.upnp.is_empty() {
                        ui.end_row();
                        ui.label(format!("UPnP: {}", server.upnp));
                    }
                }
                ui.end_row();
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
    ui.label(format!(
        "{}: {}   {}: {}",
        tr("327", "Circuits"),
        state.circuits.rows.len(),
        tr("528", "Streams"),
        state.streams.rows.len()
    ));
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
