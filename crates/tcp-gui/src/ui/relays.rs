//! Main.dfm paRouters: filter bar (`SetRoutersFilter`, `cbxRoutersCountry`,
//! `edRoutersWeight`, `cbxRoutersQuery`/`edRoutersQuery`), the relays grid with node-list
//! markers and its context menu (`InsertNodesMenu`, `InsertNodesListMenu`), and the
//! per-country totals grid.

use egui::Ui;
use tcp_core::routers::{QueryType, RoutersFilterState};
use tcp_core::model::{COUNTRY_CODES, NodeType, ScanPurpose, ScanType};

use crate::{
    i18n_shim::tr,
    icons,
    view_model::AppCommand,
    widgets::{
        grid::{DataGrid, DataType, GridColumn},
        helpers::toggle,
    },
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
        (0, Text, 125.0),
        (1, Text, 100.0),
        (3, Text, 125.0),
        (5, Size, 70.0),
        (6, Integer, 38.0),
        (7, Text, 65.0),
        (8, Integer, 48.0),
        (9, Params, 75.0),
    ]
    .iter()
    .map(|&(index, kind, width)| {
        GridColumn::new(headers.get(index).unwrap_or(&"").to_string(), kind, width)
    })
    .collect();
    cols.push(GridColumn::new(tr("546", "Lists"), Params, 60.0));
    cols
}

/// `mnShowNodes`: node type bits of `RoutersFilterState::node_types`.
const NODE_TYPES: [(i32, &str, &str); 13] = [
    (1, "550", "Exit"),
    (2, "551", "Guard"),
    (8, "552", "Ordinary"),
    (4, "553", "Authority"),
    (8192, "606", "Consensus node"),
    (16, "554", "Cached bridge"),
    (32, "555", "Fast"),
    (64, "556", "Stable"),
    (128, "557", "2nd Directory version"),
    (256, "558", "Hidden service directory"),
    (512, "560", "Recommended version"),
    (2048, "561", "Alive node"),
    (4096, "562", "Reverse filter conditions"),
];

/// `RoutersCustomFilter` lists: Entry, Middle, Exit, Excluded, favourites, used
/// bridges, used fallback directories.
const CUSTOM_FILTERS: [(i32, &str, &str); 8] = [
    (0, "gui.all_lists", "Any list"),
    (1, "288", "Entry"),
    (2, "289", "Middle"),
    (3, "290", "Exit"),
    (4, "287", "Excluded"),
    (5, "584", "All favorites"),
    (6, "644", "Used bridges"),
    (7, "649", "Used fallback directories"),
];

/// The list filter (`sbFavorites*`, `sbExcludeNodes`) and `miRtFilters`.
fn list_filter(ui: &mut Ui, filter: &mut RoutersFilterState, commands: &mut Vec<AppCommand>) {
    let before = filter.clone();
    let list_text = CUSTOM_FILTERS
        .iter()
        .find(|f| f.0 == filter.current_custom)
        .map_or_else(|| tr("567", "User query"), |f| tr(f.1, f.2));
    egui::ComboBox::from_id_salt("relays-list").width(120.0).selected_text(list_text).show_ui(ui, |ui| {
        for (value, id, text) in CUSTOM_FILTERS {
            ui.selectable_value(&mut filter.current_custom, value, tr(id, text));
        }
    });
    ui.menu_button(tr("526", "Filters"), |ui| {
        for (bit, id, text) in [(1, "547", "Node type"), (2, "114", "Country"), (4, "566", "Consensus weight"), (8, "567", "User query")] {
            let mut on = filter.current_types & bit != 0;
            if ui.checkbox(&mut on, tr(id, text)).changed() {
                filter.current_types ^= bit;
            }
        }
        ui.separator();
        if ui.button(tr("368", "Select All")).clicked() {
            filter.current_types = 15;
        }
        if ui.button(tr("369", "Unselect All")).clicked() {
            filter.current_types = 0;
        }
    });
    if *filter != before {
        commands.push(AppCommand::RelaysFilter(filter.clone()));
    }
}

/// `paRouters` filter controls over the Delphi filter state (`Routers/CurrentFilter`).
fn filter_bar(
    ui: &mut Ui,
    filter: &mut RoutersFilterState,
    routers: &tcp_core::settings::RoutersSettings,
    count: String,
    commands: &mut Vec<AppCommand>,
) {
    let before = filter.clone();
    let mut apply_query = false;
    ui.horizontal(|ui| {
        ui.menu_button(tr("547", "Node type"), |ui| {
            for (mask, id, text) in NODE_TYPES {
                if mask == 2048 {
                    ui.separator();
                }
                let mut on = filter.node_types & mask != 0;
                if ui.checkbox(&mut on, tr(id, text)).changed() {
                    filter.set_type(mask, on, routers.disable_filters_on_authority_or_bridge);
                }
            }
            ui.separator();
            if ui.button(tr("369", "Unselect All")).clicked() {
                filter.node_types = 0;
            }
        });
        let country_text = match filter.country {
            -1 => tr("gui.all_countries", "All countries"),
            -2 => tr("120", "Filter"),
            id => {
                let code = tcp_core::model::country_code(id.clamp(0, 255) as u8);
                tr(code, code)
            }
        };
        egui::ComboBox::from_id_salt("relays-country")
            .width(146.0)
            .truncate()
            .selected_text(country_text)
            .height(400.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut filter.country, -1, tr("gui.all_countries", "All countries"));
                ui.selectable_value(&mut filter.country, -2, tr("120", "Filter"));
                let mut countries: Vec<(String, i32)> = COUNTRY_CODES
                    .iter()
                    .filter_map(|c| tcp_core::model::country_id(c).map(|id| (tr(c, c), i32::from(id))))
                    .collect();
                countries.sort();
                for (name, id) in countries {
                    ui.selectable_value(&mut filter.country, id, name);
                }
            });
        let weight = ui.add(egui::DragValue::new(&mut filter.weight_mib).range(0..=10240));
        weight.on_hover_text(tr("566", "Consensus weight"));
        ui.label(tr("gui.min_weight", "MB/s"));
        let names: Vec<String> = tr("548", "Hash,Nickname,IPv4 address,IPv6 address,IPv4 port,IPv6 port,Version,Ping,Transport")
            .split(',')
            .map(str::to_owned)
            .collect();
        let current = names.get(filter.query_type as usize).cloned().unwrap_or_default();
        egui::ComboBox::from_id_salt("relays-query-type").width(88.0).truncate().selected_text(current).show_ui(ui, |ui| {
            for (index, name) in names.iter().enumerate() {
                if let Some(kind) = QueryType::from_id(index as u8) {
                    ui.selectable_value(&mut filter.query_type, kind, name);
                }
            }
        });
        let edit = ui.add(
            egui::TextEdit::singleline(&mut filter.query_text)
                .hint_text(tr("gui.search", "Search…"))
                .desired_width(190.0),
        );
        apply_query = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if edit.changed() && filter.query_text.trim().is_empty() {
            apply_query = true;
        }
        // lbRoutersCount
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            crate::widgets::helpers::ellipsis_label(ui, count);
        });
    });
    if apply_query {
        // edRoutersQueryKeyDown: Enter resets the list filter; with DisableFiltersOnUserQuery
        // (Ctrl inverts it) a query searches every relay (FILTER_BY_QUERY).
        let ctrl = ui.input(|i| i.modifiers.ctrl);
        if filter.query_text.trim().is_empty() {
            filter.query_text.clear();
            if filter.current_custom == FILTER_BY_QUERY {
                filter.current_custom = 0;
            }
        } else {
            filter.current_custom = if routers.disable_filters_on_user_query != ctrl { FILTER_BY_QUERY } else { 0 };
        }
        commands.push(AppCommand::RelaysFilter(filter.clone()));
        return;
    }
    let query_edit_only = RoutersFilterState { query_text: before.query_text.clone(), ..filter.clone() } == before;
    if *filter != before && !query_edit_only {
        commands.push(AppCommand::RelaysFilter(filter.clone()));
    }
}

const FILTER_BY_QUERY: i32 = 30;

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

const LISTS: [(NodeType, &str, &str); 4] = [
    (NodeType::Entry, "288", "Entry"),
    (NodeType::Middle, "289", "Middle"),
    (NodeType::Exit, "290", "Exit"),
    (NodeType::Exclude, "287", "Excluded"),
];

fn entry_caption(entry: &tcp_core::routers::NodeEntry) -> String {
    match entry {
        tcp_core::routers::NodeEntry::Country(cc) => {
            let code = tcp_core::model::country_code(*cc);
            format!("{{{code}}} {}", tr(code, code))
        }
        other => other.to_string(),
    }
}

/// `InsertNodesMenu`: add one relay to a list as a fingerprint, address, range or
/// country, remove its entries, auto-select. Several selected relays are added or
/// removed by fingerprint.
/// The relay's menu data, asking the runtime for it once.
fn loaded_menu(ui: &Ui, id: &str, commands: &mut Vec<AppCommand>) -> Option<tcp_core::routers::NodeMenu> {
    let (data_id, requested_id) = *NODE_MENU;
    let menu: Option<tcp_core::routers::NodeMenu> = ui.data(|d| d.get_temp(data_id)).filter(|m: &tcp_core::routers::NodeMenu| m.id == id);
    let requested: Option<String> = ui.data(|d| d.get_temp(requested_id));
    if menu.is_none() && requested.as_deref() != Some(id) {
        ui.data_mut(|d| d.insert_temp(requested_id, id.to_owned()));
        commands.push(AppCommand::NodeMenu(id.to_owned()));
    }
    menu
}

/// `InsertRelayMenu` ("Relay operations"): Tor Metrics page, scan this relay, use it as
/// the preferred bridge, turn bridges off.
pub(crate) fn relay_operations(
    ui: &mut Ui,
    id: &str,
    settings: &tcp_core::settings::Settings,
    scanning: bool,
    ask: &mut Option<(String, AppCommand)>,
    commands: &mut Vec<AppCommand>,
) {
    ui.menu_button(tr("310", "Relay Operations"), |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        if ui.button(tr("281", "Get Information")).clicked() {
            let url = format!("{}#details/{id}", settings.user_overrides.metrics_url);
            let _ = crate::shell::open(url);
            ui.close();
        }
        ui.separator();
        let s = &settings.scanner;
        for (enabled, scan_type, label, text) in [
            (s.enable_detect_alive_nodes, ScanType::Alive, "687", "Check reachability"),
            (s.enable_ping_measure, ScanType::Ping, "686", "Measure ping"),
        ] {
            if ui.add_enabled(enabled && !scanning, egui::Button::new(tr(label, text))).clicked() {
                commands.push(AppCommand::Scan { scan_type, purpose: ScanPurpose::Selected, ids: vec![id.to_owned()] });
                ui.close();
            }
        }
        let Some(menu) = loaded_menu(ui, id, commands) else {
            ui.spinner();
            return;
        };
        let n = &settings.network;
        let allowed = settings.server.server_mode == tcp_core::settings::ServerMode::Disabled
            && (menu.suitable_bridge || !settings.routers.disable_selection_un_suitable_as_bridge);
        ui.separator();
        ui.label(tr("564", "Use as bridge"));
        for line in &menu.bridge_lines {
            if !line.is_empty() && ui.add_enabled(allowed, egui::Button::new(line.as_str())).clicked() {
                commands.push(AppCommand::UseAsBridge(line.clone()));
                ui.close();
            }
        }
        ui.separator();
        for (enabled, preferred_only, label, text) in [
            (n.use_bridges && n.use_preferred_bridge, true, "694", "Disable preferred bridge"),
            (n.use_bridges, false, "565", "Disable bridges"),
        ] {
            if ui.add_enabled(enabled, egui::Button::new(tr(label, text))).clicked() {
                *ask = Some((tr(label, text), AppCommand::DisableBridges { preferred_only }));
                ui.close();
            }
        }
    });
}

/// egui memory keys: the relay's menu data from the runtime, and the pending request.
pub(crate) static NODE_MENU: std::sync::LazyLock<(egui::Id, egui::Id)> =
    std::sync::LazyLock::new(|| (egui::Id::unique("node-menu"), egui::Id::unique("node-menu-requested")));

pub(crate) fn node_menu(ui: &mut Ui, ids: Vec<String>, commands: &mut Vec<AppCommand>) {
    let (data_id, requested_id) = *NODE_MENU;
    let forget = |ui: &Ui| {
        ui.data_mut(|d| {
            d.remove::<tcp_core::routers::NodeMenu>(data_id);
            d.remove::<String>(requested_id);
        })
    };
    let invert = ui.input(|i| i.modifiers.ctrl);
    ui.menu_button(tr("285", "Change node lists"), |ui| {
        // The first frame may only hold a spinner: never let that width wrap the items.
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        if let [id] = ids.as_slice() {
            let Some(menu) = loaded_menu(ui, id, commands) else {
                ui.spinner();
                return;
            };
            for (index, (kind, label, text)) in LISTS.into_iter().enumerate() {
                ui.menu_button(tr(label, text), |ui| {
                    for item in &menu.items {
                        if !item.suitable[index] {
                            continue;
                        }
                        if item.group_start {
                            ui.separator();
                        }
                        let present = item.lists.contains(tcp_core::model::NodeTypes::from(kind));
                        if ui.add_enabled(!present, egui::Button::new(entry_caption(&item.entry))).clicked() {
                            commands.push(AppCommand::NodeAction {
                                entries: vec![item.entry.to_string()],
                                kind,
                                add: true,
                                invert,
                            });
                            forget(ui);
                            ui.close();
                        }
                    }
                });
            }
            ui.separator();
            ui.add_enabled_ui(!menu.matches.is_empty(), |ui| {
                ui.menu_button(tr("359", "Remove from lists"), |ui| {
                    for (entry, _) in &menu.matches {
                        if ui.button(entry_caption(entry)).clicked() {
                            commands.push(AppCommand::NodeAction {
                                entries: vec![entry.to_string()],
                                kind: NodeType::None,
                                add: false,
                                invert,
                            });
                            forget(ui);
                            ui.close();
                        }
                    }
                });
            });
        } else {
            for (kind, label, text) in LISTS {
                ui.menu_button(tr(label, text), |ui| {
                    for (add, id, text) in [(true, "gui.add", "Add"), (false, "gui.remove", "Remove")] {
                        if ui.button(tr(id, text)).clicked() {
                            commands.push(AppCommand::NodeAction { entries: ids.clone(), kind, add, invert });
                            ui.close();
                        }
                    }
                });
            }
        }
        ui.separator();
        if ui.button(tr("360", "Perform auto-selection")).clicked() {
            commands.push(AppCommand::AutoSelect);
            ui.close();
        }
    });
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

/// `settings` is a copy of the applied settings; the caller saves interface changes.
/// `ask` receives an operation that needs confirmation (caption, command).
pub fn relays(
    ui: &mut Ui,
    state: &mut RelaysViewState,
    settings: &mut tcp_core::settings::Settings,
    ask: &mut Option<(String, AppCommand)>,
    commands: &mut Vec<AppCommand>,
) {
    // lbRoutersCount: every relay is counted once in the country totals.
    let all: i128 = state.countries.rows.iter().filter_map(|r| r.cells.get(1)?.number).sum();
    let shown = state.relays.rows.len();
    let count = tr("321", "Shown: %d of %d")
        .replacen("%d", &shown.to_string(), 1)
        .replacen("%d", &all.max(shown as i128).to_string(), 1);
    filter_bar(ui, &mut state.filter, &settings.routers, count, commands);
    let grids = egui::vec2(ui.available_width(), (ui.available_height() - 26.0).max(100.0));
    ui.allocate_ui(grids, |ui| {
        ui.set_min_height(grids.y);
        relay_grids(ui, state, settings, ask, commands);
    });
    let scanner = &mut settings.scanner;
    ui.horizontal(|ui| {
        toggle(ui, icons::main::FLAG, &mut state.show_countries, &tr("114", "Country"));
        list_filter(ui, &mut state.filter, commands);
        ui.separator();
        let selected: Vec<String> = state.relays.state.selected.iter().cloned().collect();
        let scanning = state.scan.is_some();
        ui.menu_button(tr("488", "Start the network scanner"), |ui| {
            scan_menu(ui, scanner, scanning, &selected, commands);
        });
        if ui.button(tr("gui.autosel", "Auto-select nodes")).clicked() {
            commands.push(AppCommand::AutoSelect);
        }
        if ui.button(tr("284", "Refresh")).clicked() {
            commands.push(AppCommand::RefreshRelays);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(format!("{}: {}", tr("643", "Selected"), selected.len()));
        });
    });
}

/// The optional country totals and `sgRouters`.
fn relay_grids(
    ui: &mut Ui,
    state: &mut RelaysViewState,
    settings: &tcp_core::settings::Settings,
    ask: &mut Option<(String, AppCommand)>,
    commands: &mut Vec<AppCommand>,
) {
    if state.show_countries {
        ui.allocate_ui(egui::vec2(ui.available_width(), 120.0), |ui| {
            let cols = columns(&[
                ("114", "Country", DataType::Text, 150.0),
                ("323", "Relays", DataType::Integer, 100.0),
                ("288", "Guards", DataType::Integer, 100.0),
                ("gui.exits", "Exits", DataType::Integer, 100.0),
            ]);
            grid(ui, "countries", &mut state.countries, &cols, commands, GridMenu::Plain);
        });
    }
    let columns = relay_columns();
    let selected: Vec<String> = state.relays.state.selected.iter().cloned().collect();
    let scanning = state.scan.is_some();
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
        if let [id] = ids.as_slice() {
            relay_operations(ui, id, settings, scanning, ask, commands);
        }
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
