//! Main.dfm paRouters: filter bar (`SetRoutersFilter`, `cbxRoutersCountry`,
//! `edRoutersWeight`, `cbxRoutersQuery`/`edRoutersQuery`), the relays grid with node-list
//! markers and its context menu (`InsertNodesMenu`, `InsertNodesListMenu`), and the
//! per-country totals grid.

use egui::Ui;
use tcp_core::model::{COUNTRY_CODES, NodeType, ScanPurpose, ScanType};

use crate::{
    i18n_shim::tr,
    view_model::{AppCommand, RelaysFilterView},
    widgets::grid::{DataGrid, DataType, GridColumn},
};

use super::RelaysViewState;
use super::panels::{GridMenu, columns, grid};

pub(crate) fn relay_columns() -> Vec<GridColumn> {
    use DataType::*;
    let headers = tr(
        "320",
        "Nickname,IPv4 address,,Country,IPv6 address,Weight,Port,Version,Ping,Flags",
    );
    let headers: Vec<_> = headers.split(',').collect();
    let mut cols: Vec<GridColumn> = [
        (0, Text, 120.0),
        (1, Text, 115.0),
        (3, Text, 125.0),
        (5, Size, 85.0),
        (6, Integer, 50.0),
        (7, Text, 70.0),
        (8, Integer, 65.0),
        (9, Params, 100.0),
    ]
    .iter()
    .map(|&(index, kind, width)| {
        GridColumn::new(headers.get(index).unwrap_or(&"").to_string(), kind, width)
    })
    .collect();
    cols.push(GridColumn::new(tr("546", "Lists"), Text, 70.0));
    cols
}

const QUERY_TYPES: [(u8, &str); 7] = [
    (0, "Hash"),
    (1, "Nickname"),
    (2, "IPv4"),
    (3, "IPv6"),
    (6, "Version"),
    (7, "Ping"),
    (8, "Transport"),
];

fn filter_bar(ui: &mut Ui, filter: &mut RelaysFilterView, commands: &mut Vec<AppCommand>) {
    let before = filter.clone();
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut filter.guard, "Guard");
        ui.checkbox(&mut filter.exit, "Exit");
        ui.checkbox(&mut filter.fast, "Fast");
        ui.checkbox(&mut filter.stable, "Stable");
        ui.checkbox(&mut filter.hsdir, "HSDir");
        ui.checkbox(&mut filter.alive, tr("gui.alive", "Alive"));
        ui.checkbox(&mut filter.reverse, tr("gui.reverse", "Invert"));
        ui.separator();
        let country_text = match &filter.country {
            None => tr("gui.all_countries", "All countries"),
            Some(c) if c == "*" => tr("120", "Filter"),
            Some(c) => tr(c, c),
        };
        egui::ComboBox::from_id_salt("relays-country")
            .selected_text(country_text)
            .height(400.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut filter.country, None, tr("gui.all_countries", "All countries"));
                ui.selectable_value(&mut filter.country, Some("*".into()), tr("120", "Filter"));
                let mut countries: Vec<(String, &str)> =
                    COUNTRY_CODES.iter().map(|c| (tr(c, c), *c)).collect();
                countries.sort();
                for (name, code) in countries {
                    ui.selectable_value(&mut filter.country, Some(code.to_owned()), name);
                }
            });
        ui.label(tr("gui.min_weight", "Weight ≥ MB"));
        ui.add(egui::DragValue::new(&mut filter.min_weight_mib).range(0..=10240));
        let list_text = match filter.list {
            None => tr("gui.all_lists", "Any list"),
            Some(NodeType::Entry) => tr("gui.fav.entry", "Favourite entry nodes"),
            Some(NodeType::Middle) => tr("gui.fav.middle", "Favourite middle nodes"),
            Some(NodeType::Exit) => tr("gui.fav.exit", "Favourite exit nodes"),
            Some(_) => tr("gui.fav.exclude", "Excluded nodes"),
        };
        egui::ComboBox::from_id_salt("relays-list").selected_text(list_text).show_ui(ui, |ui| {
            ui.selectable_value(&mut filter.list, None, tr("gui.all_lists", "Any list"));
            for (kind, id, text) in [
                (NodeType::Entry, "gui.fav.entry", "Favourite entry nodes"),
                (NodeType::Middle, "gui.fav.middle", "Favourite middle nodes"),
                (NodeType::Exit, "gui.fav.exit", "Favourite exit nodes"),
                (NodeType::Exclude, "gui.fav.exclude", "Excluded nodes"),
            ] {
                ui.selectable_value(&mut filter.list, Some(kind), tr(id, text));
            }
        });
    });
    ui.horizontal(|ui| {
        let current = QUERY_TYPES.iter().find(|q| q.0 == filter.query_type).map_or("Nickname", |q| q.1);
        egui::ComboBox::from_id_salt("relays-query-type").selected_text(current).show_ui(ui, |ui| {
            for (id, name) in QUERY_TYPES {
                ui.selectable_value(&mut filter.query_type, id, name);
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut filter.query)
                .hint_text(tr("gui.search", "Search…"))
                .desired_width(260.0),
        );
    });
    if *filter != before {
        commands.push(AppCommand::RelaysFilter(filter.clone()));
    }
}

/// `InsertExtractMenu` formats.
pub(crate) const EXTRACT_FORMATS: [(tcp_core::routers::ExtractFormat, &str, &str); 16] = {
    use tcp_core::routers::ExtractFormat as F;
    [
        (F::Ipv4Port, "gui.ex.ipv4_port", "IPv4:port"),
        (F::Ipv4, "gui.ex.ipv4", "IPv4 addresses"),
        (F::Ipv6, "gui.ex.ipv6", "IPv6 addresses"),
        (F::Ipv6Port, "gui.ex.ipv6_port", "[IPv6]:port"),
        (F::Ipv4Socket, "gui.ex.ipv4_socket", "IPv4 sockets"),
        (F::Ipv6Socket, "gui.ex.ipv6_socket", "IPv6 sockets"),
        (F::Ipv4Cidr, "gui.ex.ipv4_cidr", "IPv4 CIDR"),
        (F::Hash, "gui.ex.hash", "Fingerprints"),
        (F::Nickname, "gui.ex.nickname", "Nicknames"),
        (F::CountryCode, "gui.ex.country", "Country codes"),
        (F::Ipv4CountryCode, "gui.ex.ipv4_country", "IPv4 + country code"),
        (F::Ipv6CountryCode, "gui.ex.ipv6_country", "IPv6 + country code"),
        (F::Ipv4Bridge, "gui.ex.ipv4_bridge", "Bridges (IPv4)"),
        (F::Ipv6Bridge, "gui.ex.ipv6_bridge", "Bridges (IPv6)"),
        (F::FallbackDir, "gui.ex.fallback", "Fallback directories (FallbackDir)"),
        (F::Csv, "gui.ex.csv", "CSV"),
    ]
};

pub(crate) fn extract_menu(ui: &mut Ui, ids: &[String], commands: &mut Vec<AppCommand>) {
    ui.menu_button(tr("669", "Extract data"), |ui| {
        for (format, id, text) in EXTRACT_FORMATS {
            if ui.button(tr(id, text)).clicked() {
                commands.push(AppCommand::Extract { ids: ids.to_vec(), format });
                ui.close();
            }
        }
    });
}

fn node_menu(ui: &mut Ui, ids: Vec<String>, commands: &mut Vec<AppCommand>) {
    for (kind, id, text) in [
        (NodeType::Entry, "gui.fav.entry", "Favourite entry nodes"),
        (NodeType::Middle, "gui.fav.middle", "Favourite middle nodes"),
        (NodeType::Exit, "gui.fav.exit", "Favourite exit nodes"),
        (NodeType::Exclude, "gui.fav.exclude", "Excluded nodes"),
    ] {
        ui.menu_button(tr(id, text), |ui| {
            if ui.button(tr("gui.add", "Add")).clicked() {
                commands.push(AppCommand::NodeAction { ids: ids.clone(), kind, add: true });
                ui.close();
            }
            if ui.button(tr("gui.remove", "Remove")).clicked() {
                commands.push(AppCommand::NodeAction { ids: ids.clone(), kind, add: false });
                ui.close();
            }
        });
    }
}

/// `miStartScan`: scan purposes, the manual ping/reachability switches and stop.
/// `selected` adds the port-only "Selected relays" item when not empty.
pub(crate) fn scan_menu(
    ui: &mut Ui,
    scanner: &mut tcp_core::settings::ScannerSettings,
    scanning: bool,
    selected: &[String],
    commands: &mut Vec<AppCommand>,
) {
    let ping = scanner.enable_ping_measure && scanner.manual_ping_measure;
    let alive = scanner.enable_detect_alive_nodes && scanner.manual_detect_alive_nodes;
    let scan_type = match (ping, alive) {
        (true, true) => ScanType::Both,
        (true, false) => ScanType::Ping,
        (false, true) => ScanType::Alive,
        (false, false) => ScanType::None,
    };
    let can_start = !scanning && scan_type != ScanType::None;
    for (id, text, purpose) in [
        ("489", "New nodes", ScanPurpose::New),
        ("490", "Non-responding nodes", ScanPurpose::Failed),
        ("491", "Cached bridges", ScanPurpose::Bridges),
        ("602", "Guard nodes", ScanPurpose::Guards),
        ("605", "Alive nodes", ScanPurpose::Alive),
        ("492", "All nodes", ScanPurpose::All),
    ] {
        if ui.add_enabled(can_start, egui::Button::new(tr(id, text))).clicked() {
            commands.push(AppCommand::Scan { scan_type, purpose, ids: Vec::new() });
            ui.close();
        }
    }
    if !selected.is_empty()
        && ui.add_enabled(can_start, egui::Button::new(tr("gui.scan.selected", "Selected relays"))).clicked()
    {
        commands.push(AppCommand::Scan { scan_type, purpose: ScanPurpose::Selected, ids: selected.to_vec() });
        ui.close();
    }
    ui.separator();
    ui.add_enabled_ui(scanner.enable_ping_measure && !scanning, |ui| {
        ui.checkbox(&mut scanner.manual_ping_measure, tr("493", "Measure ping"));
    });
    ui.add_enabled_ui(scanner.enable_detect_alive_nodes && !scanning, |ui| {
        ui.checkbox(&mut scanner.manual_detect_alive_nodes, tr("494", "Check reachability"));
    });
    ui.separator();
    if ui.add_enabled(scanning, egui::Button::new(tr("495", "Stop scanning"))).clicked() {
        commands.push(AppCommand::StopScan);
        ui.close();
    }
}

pub fn relays(
    ui: &mut Ui,
    state: &mut RelaysViewState,
    scanner: &mut tcp_core::settings::ScannerSettings,
    commands: &mut Vec<AppCommand>,
) {
    filter_bar(ui, &mut state.filter, commands);
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut state.show_countries, tr("526", "Country filter"));
        ui.label(format!("{}: {}", tr("203", "Total"), state.relays.rows.len()));
        if ui.button(tr("284", "Refresh")).clicked() {
            commands.push(AppCommand::RefreshRelays);
        }
        ui.label(format!("{}: {}", tr("643", "Selected"), state.relays.state.selected.len()));
        ui.separator();
        let selected: Vec<String> = state.relays.state.selected.iter().cloned().collect();
        let scanning = state.scan.is_some();
        ui.menu_button(tr("488", "Start the network scanner"), |ui| {
            scan_menu(ui, scanner, scanning, &selected, commands);
        });
        if ui.button(tr("gui.autosel", "Auto-select nodes")).clicked() {
            commands.push(AppCommand::AutoSelect);
        }
        if let Some(text) = &state.scan {
            ui.spinner();
            ui.label(text);
        }
    });
    if state.show_countries {
        ui.allocate_ui(egui::vec2(ui.available_width(), 135.0), |ui| {
            let cols = columns(&[
                ("114", "Country", DataType::Text, 150.0),
                ("323", "Relays", DataType::Integer, 100.0),
                ("288", "Guards", DataType::Integer, 100.0),
                ("gui.exits", "Exits", DataType::Integer, 100.0),
            ]);
            grid(ui, "countries", &mut state.countries, &cols, commands, GridMenu::Plain);
        });
        ui.separator();
    }
    let columns = relay_columns();
    let selected: Vec<String> = state.relays.state.selected.iter().cloned().collect();
    let view = &mut state.relays;
    DataGrid {
        id: "relays",
        columns: &columns,
        rows: &view.rows,
        revision: view.revision,
        multi_select: true,
    }
    .show(ui, &mut view.state, |ui, row| {
        let ids = if selected.contains(&row.id) { selected.clone() } else { vec![row.id.clone()] };
        extract_menu(ui, &ids, commands);
        node_menu(ui, ids, commands);
        ui.separator();
        if ui.button(tr("228", "Copy")).clicked() {
            ui.ctx().copy_text(row.cells.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("\t"));
            ui.close();
        }
        if ui.button(tr("gui.copy_fingerprint", "Copy fingerprint")).clicked() {
            ui.ctx().copy_text(row.id.clone());
            ui.close();
        }
    });
}
