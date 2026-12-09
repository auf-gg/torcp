//! Options editors that are not a single field: bridges/fallback-dir lists (`meBridges`,
//! `meFallbackDirs`), builtin bridge list choice (`cbxBridgesList`), the country filter
//! grid (`sgFilter`), favourite/exclude node lists (`meNodesList` + `lbFavorites*`) and the
//! hidden services table (`sgHs` + `sgHsPorts`).

use tcp_core::model::{COUNTRY_CODES, MAX_COUNTRIES};
use tcp_core::settings::{
    BridgesType, BuiltinDefaults, ExitProxySettings, FallbackDirsType, HiddenServicePort,
    HiddenServiceSettings, Settings, TransportKind, TransportSettings, TransportState,
};

use super::Tab;
use crate::i18n_shim::tr;
use crate::widgets::grid::{GridCell, GridRow};

/// Paths rendered here, which the options layout must not place (checked by its test).
#[cfg(test)]
pub fn handled(path: &str) -> bool {
    matches!(
        path,
        "network.bridges_list"
            | "lists.use_favorites_entry"
            | "lists.use_favorites_middle"
            | "lists.use_favorites_exit"
            | "lists.use_exclude_nodes"
            | "filter.entry_nodes"
            | "filter.middle_nodes"
            | "filter.exit_nodes"
    )
}

pub fn before_fields(ui: &mut egui::Ui, tab: Tab, draft: &mut Settings) {
    if tab == Tab::Other {
        language(ui, draft);
    }
    if tab == Tab::Filter {
        templates(ui, draft);
    }
}

/// `miSaveTemplateClick` / template part of `FilterLoadClick` / `FilterDeleteClick`.
fn templates(ui: &mut egui::Ui, draft: &mut Settings) {
    use tcp_core::templates::{TPL_COUNTRIES, TPL_EXCLUDES, TPL_ROUTERS, Template};
    let id = ui.scope_id().with("template-name");
    let mut name: String = ui.data_mut(|d| d.get_temp(id).unwrap_or_default());
    ui.group(|ui| {
        ui.set_width(ui.available_width() - 8.0);
        ui.strong(tr("gui.tpl", "Templates"));
        ui.horizontal(|ui| {
            for (label_id, text, bit) in [
                ("gui.tpl.countries", "Countries", TPL_COUNTRIES),
                ("gui.tpl.routers", "Favourite nodes", TPL_ROUTERS),
                ("gui.tpl.excludes", "Excluded nodes", TPL_EXCLUDES),
            ] {
                let mut save = draft.filter.tpl_save.0 & bit != 0;
                if ui.checkbox(&mut save, tr(label_id, text)).changed() {
                    draft.filter.tpl_save.0 ^= bit;
                    draft.filter.tpl_load.0 = draft.filter.tpl_save.0;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut name).hint_text(tr("257", "Template name")).desired_width(200.0));
            let valid = Template::valid_name(&name);
            if ui.add_enabled(valid, egui::Button::new(tr("256", "Save template"))).clicked() {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let template = Template::capture(&name, draft);
                tcp_core::templates::save(draft, &template, now);
                name.clear();
            }
        });
        let mut load = None;
        let mut delete = None;
        for (key, template) in tcp_core::templates::list(draft) {
            ui.horizontal(|ui| {
                ui.label(&template.name);
                if ui.small_button(tr("gui.tpl.load", "Load")).clicked() {
                    load = Some(template.clone());
                }
                if crate::icons::menu_button(ui, crate::icons::menu::DELETE).clicked() {
                    delete = Some(key.clone());
                }
            });
        }
        if let Some(template) = load {
            template.apply(draft);
        }
        if let Some(key) = delete {
            draft.templates.remove(&key);
        }
    });
    ui.data_mut(|d| d.insert_temp(id, name));
}

pub fn after_fields(ui: &mut egui::Ui, tab: Tab, draft: &mut Settings, countries: &[GridRow]) {
    match tab {
        Tab::Filter => country_filter(ui, draft, countries),
        Tab::Network => {
            bridges(ui, draft);
            transports(ui, draft);
        }
        Tab::HiddenServices => hidden_services(ui, draft),
        Tab::Lists => {
            node_lists(ui, draft);
            fallback_dirs(ui, draft);
        }
        _ => {}
    }
}

fn list_text(lines: &[String]) -> String {
    lines.join("\n")
}

fn text_lines(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect()
}

fn memo(ui: &mut egui::Ui, id: &str, text: &mut String, hint: &str, valid: impl Fn(&str) -> bool) -> bool {
    let mut editor = crate::widgets::list_editor::ListEditor { text: std::mem::take(text) };
    let changed = editor.show(ui, id, hint, valid);
    *text = editor.text;
    changed
}

fn bridges(ui: &mut egui::Ui, draft: &mut Settings) {
    ui.group(|ui| {
        ui.set_width(ui.available_width() - 8.0);
        ui.strong(tr("155", "Use bridges"));
        if draft.network.bridges_type == BridgesType::Builtin {
            let names: Vec<String> = BuiltinDefaults::get().bridges.keys().cloned().collect();
            ui.horizontal(|ui| {
                ui.label(tr("gui.bridges.list", "Builtin bridges"));
                egui::ComboBox::from_id_salt("builtin-bridges")
                    .selected_text(draft.network.bridges_list.clone())
                    .show_ui(ui, |ui| {
                        for name in names {
                            ui.selectable_value(&mut draft.network.bridges_list, name.clone(), name);
                        }
                    });
            });
        }
        if draft.network.bridges_type != BridgesType::Builtin {
            get_bridges_menu(ui, draft);
        }
        if draft.network.bridges_type == BridgesType::User {
            let mut text = list_text(&draft.bridges);
            if memo(ui, "bridges", &mut text, &tr("210", "Click here to add bridges"), tcp_core::validate::valid_bridge) {
                draft.bridges = text_lines(&text);
            }
        }
    });
}

/// `miGetBridges`: request bridges from the Tor Project site, Telegram bot or e-mail.
fn get_bridges_menu(ui: &mut egui::Ui, draft: &mut Settings) {
    use tcp_core::settings::RequestBridgesType as R;
    ui.menu_button(tr("291", "Get bridges"), |ui| {
        let n = &mut draft.network;
        let o = &draft.user_overrides;
        if ui.button(tr("501", "Web site")).clicked() {
            // miGetBridgesSiteClick
            let transport = match n.request_bridges_type {
                R::Vanilla => "vanilla",
                R::Obfs4 => "obfs4",
                R::Webtunnel => "webtunnel",
            };
            let ipv6 = if n.request_ipv6_bridges { "&ipv6=yes" } else { "" };
            let _ = crate::shell::open(format!("{}?transport={transport}{ipv6}", o.bridges_site));
            ui.close();
        }
        if ui.button(tr("502", "Telegram channel")).clicked() {
            let base = if n.prefer_web_telegram { "https://t.me/" } else { "tg://resolve?domain=" };
            let _ = crate::shell::open(format!("{base}{}", o.bridges_bot));
            ui.close();
        }
        if ui.button(tr("503", "E-mail (Riseup/Gmail)")).clicked() {
            let body = if n.request_ipv6_bridges {
                "get ipv6"
            } else if n.request_bridges_type == R::Obfs4 {
                "get transport obfs4"
            } else {
                "get vanilla"
            };
            let _ = crate::shell::open(format!("mailto:{}?Body={}", o.bridges_email, body.replace(' ', "%20")));
            ui.close();
        }
        ui.separator();
        for (kind, id, text) in [
            (R::Obfs4, "505", "Obfuscating traffic (obfs4)"),
            (R::Webtunnel, "691", "Imitating web activity (webtunnel)"),
            (R::Vanilla, "690", "Without pluggable transports"),
        ] {
            ui.radio_value(&mut n.request_bridges_type, kind, tr(id, text));
        }
        ui.separator();
        ui.checkbox(&mut n.prefer_web_telegram, tr("504", "Prefer the web version of Telegram"));
        ui.checkbox(&mut n.request_ipv6_bridges, tr("506", "Request IPv6 bridges"));
    });
}

fn fallback_dirs(ui: &mut egui::Ui, draft: &mut Settings) {
    if draft.lists.fallback_dirs_type != FallbackDirsType::User {
        return;
    }
    ui.group(|ui| {
        ui.set_width(ui.available_width() - 8.0);
        ui.strong("FallbackDir");
        let mut text = list_text(&draft.fallback_dirs);
        if memo(ui, "fallback-dirs", &mut text, "", tcp_core::validate::valid_fallback_dir) {
            draft.fallback_dirs = text_lines(&text);
        }
    });
}

fn codes(list: &str) -> Vec<String> {
    list.split(',')
        .map(|s| s.trim().trim_start_matches('{').trim_end_matches('}').to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn set_code(list: &mut String, code: &str, on: bool) {
    let mut items = codes(list);
    items.retain(|c| c != code);
    if on {
        items.push(code.to_owned());
    }
    items.sort();
    *list = items.iter().map(|c| format!("{{{c}}}")).collect::<Vec<_>>().join(",");
}

/// Adds or removes the `{cc}` item of a node list, keeping its other items as they are.
fn set_country_item(list: &mut String, code: &str, on: bool) {
    let item = format!("{{{code}}}");
    let mut items: Vec<String> = list
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&item))
        .map(str::to_owned)
        .collect();
    if on {
        items.push(item);
    }
    *list = items.join(",");
}

/// sgFilter columns after ID, flag and name: `CountryTotals` cells of a `GridKind::Countries`
/// row (relays, guards, exits, bridges, alive, ping), then the four node-type columns.
const FILTER_STATS: usize = 6;
const FILTER_LISTS: usize = 4;

/// One sgFilter row.
struct FilterRow<'a> {
    code: &'static str,
    name: String,
    stats: Option<&'a [GridCell]>,
    /// Entry, middle, exit, exclude.
    lists: [bool; FILTER_LISTS],
}

impl FilterRow<'_> {
    fn stat(&self, i: usize) -> (&str, i128) {
        self.stats
            .and_then(|cells| cells.get(1 + i))
            .map_or((NONE, 0), |c| (c.text.as_str(), c.number.unwrap_or(0)))
    }
}

const NONE: &str = "-";

/// `ShowFilter`/`ChangeFilter`: countries with their relay totals and the entry, middle, exit
/// and exclude switches. An excluded country is in none of the other lists.
fn country_filter(ui: &mut egui::Ui, draft: &mut Settings, countries: &[GridRow]) {
    use crate::icons::main as icon;
    use egui_extras::{Column, TableBuilder};

    let lists = [
        codes(&draft.filter.entry_nodes),
        codes(&draft.filter.middle_nodes),
        codes(&draft.filter.exit_nodes),
        country_items(&draft.routers.exclude_nodes),
    ];
    let stats: std::collections::HashMap<&str, &[GridCell]> =
        countries.iter().map(|r| (r.id.as_str(), r.cells.as_slice())).collect();
    let query_id = ui.scope_id().with("filter-query");
    let mut query: String = ui.data_mut(|d| d.get_temp(query_id).unwrap_or_default());
    let terms: Vec<String> = query
        .split([',', ' '])
        .map(|t| t.trim().trim_matches(['{', '}']).to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    let any_selected = lists.iter().any(|l| !l.is_empty());
    let hide_unused = draft.filter.filter_hide_unused && any_selected;
    let all: Vec<FilterRow> = COUNTRY_CODES[..MAX_COUNTRIES]
        .iter()
        .map(|code| FilterRow {
            code,
            name: tr(code, code),
            stats: stats.get(code).copied(),
            lists: std::array::from_fn(|i| lists[i].iter().any(|c| c == code)),
        })
        .collect();
    let total = all.len();
    let mut rows: Vec<FilterRow> = all
        .into_iter()
        .filter(|row| {
            if terms.is_empty() {
                !hide_unused || row.stat(0).1 > 0 || row.lists.iter().any(|on| *on)
            } else {
                terms.iter().any(|t| row.code.starts_with(t.as_str()) || row.name.to_lowercase().contains(t.as_str()))
            }
        })
        .collect();

    // GridSort: a header click sorts by that column, a second click reverses it.
    let sort_id = ui.scope_id().with("filter-sort");
    let (sort_col, descending): (usize, bool) = ui.data_mut(|d| d.get_temp(sort_id).unwrap_or((3, true)));
    rows.sort_by(|a, b| {
        let order = match sort_col {
            0 => a.code.cmp(b.code),
            2 => a.name.cmp(&b.name),
            c @ 3..=8 => a.stat(c - 3).1.cmp(&b.stat(c - 3).1).then_with(|| a.name.cmp(&b.name)),
            c @ 9..=12 => a.lists[c - 9].cmp(&b.lists[c - 9]).then_with(|| a.name.cmp(&b.name)),
            _ => a.name.cmp(&b.name),
        };
        if descending { order.reverse() } else { order }
    });

    // lbFilterEntry/Middle/Exit/Exclude, edFilterQuery and lbFilterCount.
    ui.horizontal(|ui| {
        ui.label(format!("{}:", tr("643", "Total selected")));
        for (i, image) in [icon::ENTRY, icon::MIDDLE, icon::EXIT, icon::EXCLUDE].into_iter().enumerate() {
            ui.add(crate::icons::main(ui, image));
            ui.label(lists[i].len().to_string());
            ui.add_space(6.0);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let shown = tr("321", "Shown: %d of %d").replacen("%d", &rows.len().to_string(), 1).replacen("%d", &total.to_string(), 1);
            ui.label(shown);
            ui.add(egui::TextEdit::singleline(&mut query).hint_text(tr("706", "Quick search")).desired_width(150.0));
        });
    });
    ui.data_mut(|d| d.insert_temp(query_id, query));

    let header = tcp_core::i18n::current().array("FilterHeader").to_vec();
    let caption = |i: usize, fallback: &str| header.get(i).cloned().unwrap_or_else(|| fallback.to_owned());
    // The table takes the rest of the visible options page.
    let height = (ui.clip_rect().bottom() - ui.cursor().top() - 12.0).max(200.0);
    let mut toggles: Vec<(&'static str, usize, bool)> = Vec::new();
    let mut sort_click = None;
    TableBuilder::new(ui)
        .id_salt("country-filter")
        .striped(true)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(32.0))
        .column(Column::exact(24.0))
        .column(Column::remainder().at_least(140.0).clip(true))
        .columns(Column::exact(54.0), FILTER_STATS)
        .columns(Column::exact(24.0), FILTER_LISTS)
        .min_scrolled_height(height)
        .max_scroll_height(height)
        .header(22.0, |mut row| {
            let mut head = |row: &mut egui_extras::TableRow, col: usize, content: &dyn Fn(&mut egui::Ui) -> egui::Response| {
                row.col(|ui| {
                    let response = content(ui).interact(egui::Sense::click());
                    if response.clicked() {
                        sort_click = Some(col);
                    }
                    if sort_col == col {
                        ui.add(crate::icons::main(ui, if descending { icon::SORT_DESC } else { icon::SORT_ASC }));
                    }
                });
            };
            head(&mut row, 0, &|ui| ui.strong(caption(0, "ID")));
            head(&mut row, 1, &|ui| ui.add(crate::icons::main(ui, icon::FLAG)));
            head(&mut row, 2, &|ui| ui.strong(caption(2, "Country")));
            for (i, fallback) in ["Total", "Entry", "Exit", "Bridges", "Alive", "Σ ping"].iter().enumerate() {
                head(&mut row, 3 + i, &|ui| ui.strong(caption(3 + i, fallback)));
            }
            for (i, image) in [icon::ENTRY, icon::MIDDLE, icon::EXIT, icon::EXCLUDE].into_iter().enumerate() {
                head(&mut row, 9 + i, &|ui| ui.add(crate::icons::main(ui, image)));
            }
        })
        .body(|body| {
            body.rows(20.0, rows.len(), |mut row| {
                let r = &rows[row.index()];
                row.col(|ui| {
                    ui.label(r.code.to_uppercase());
                });
                row.col(|ui| {
                    if let Some(flag) = crate::icons::flag(ui.ctx(), r.code) {
                        ui.add(flag);
                    }
                });
                row.col(|ui| {
                    ui.label(&r.name);
                });
                for i in 0..FILTER_STATS {
                    row.col(|ui| {
                        ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                            ui.label(r.stat(i).0);
                        });
                    });
                }
                for i in 0..FILTER_LISTS {
                    row.col(|ui| {
                        let mut on = r.lists[i];
                        if ui.checkbox(&mut on, "").changed() {
                            toggles.push((r.code, i, on));
                        }
                    });
                }
            });
        });
    if let Some(col) = sort_click {
        let next = if col == sort_col { (col, !descending) } else { (col, col >= 3) };
        ui.data_mut(|d| d.insert_temp(sort_id, next));
    }
    for (code, list, on) in toggles {
        let f = &mut draft.filter;
        if list == 3 {
            // Excluding a country clears its other columns and switches the exclude list on.
            set_country_item(&mut draft.routers.exclude_nodes, code, on);
            if on {
                for l in [&mut f.entry_nodes, &mut f.middle_nodes, &mut f.exit_nodes] {
                    set_code(l, code, false);
                }
                if draft.lists.use_exclude_nodes == 0 {
                    draft.lists.use_exclude_nodes = 1;
                }
            }
        } else {
            let target = [&mut f.entry_nodes, &mut f.middle_nodes, &mut f.exit_nodes];
            if let Some(l) = target.into_iter().nth(list) {
                set_code(l, code, on);
            }
            if on {
                set_country_item(&mut draft.routers.exclude_nodes, code, false);
            }
        }
    }
}

/// Country codes among the items of a node list (`{cc}`).
fn country_items(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|s| s.starts_with('{') && s.ends_with('}'))
        .map(|s| s.trim_matches(['{', '}']).to_lowercase())
        .collect()
}

/// `meNodesList` per list type with the `lbFavorites*` enable switches.
fn node_lists(ui: &mut egui::Ui, draft: &mut Settings) {
    let lists = [
        ("gui.fav.entry", "Favourite entry nodes", 0),
        ("gui.fav.middle", "Favourite middle nodes", 1),
        ("gui.fav.exit", "Favourite exit nodes", 2),
        ("gui.fav.exclude", "Excluded nodes", 3),
    ];
    for (id, title, which) in lists {
        ui.group(|ui| {
            ui.set_width(ui.available_width() - 8.0);
            let (enabled, text) = match which {
                0 => (&mut draft.lists.use_favorites_entry, &mut draft.routers.entry_nodes),
                1 => (&mut draft.lists.use_favorites_middle, &mut draft.routers.middle_nodes),
                2 => (&mut draft.lists.use_favorites_exit, &mut draft.routers.exit_nodes),
                _ => (&mut draft.lists.use_exclude_nodes, &mut draft.routers.exclude_nodes),
            };
            let mut on = *enabled != 0;
            if ui.checkbox(&mut on, tr(id, title)).changed() {
                *enabled = i64::from(on);
            }
            let mut lines = text.split(',').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
            if memo(ui, id, &mut lines, &tr("209", "Click here to add nodes"), |l| {
                tcp_core::validate::valid_node(l).is_some()
            }) {
                *text = text_lines(&lines).join(",");
            }
        });
    }
}

/// `sgHs`/`sgHsPorts`: hidden services with their port mappings.
/// Profile paths (`HsDir`, transports), set once the profile is known.
pub static PATHS: std::sync::OnceLock<tcp_core::paths::Paths> = std::sync::OnceLock::new();

/// The service's `hostname` file (written by tor once it publishes the service).
fn onion_address(name: &str) -> Option<String> {
    let dir = PATHS.get()?.services_dir.join(name);
    let text = std::fs::read_to_string(dir.join("hostname")).ok()?;
    Some(text.trim().to_owned()).filter(|s| s.ends_with(".onion"))
}

fn hidden_services(ui: &mut egui::Ui, draft: &mut Settings) {
    let mut remove = None;
    for (i, hs) in draft.hidden_services.iter_mut().enumerate() {
        ui.group(|ui| {
            ui.set_width(ui.available_width() - 8.0);
            // gbHsEdit: name, introduction points, the streams limit and the state.
            ui.horizontal(|ui| {
                ui.label(tr("190", "Name"));
                ui.add(egui::TextEdit::singleline(&mut hs.name).hint_text(tr("191", "Directory name")).desired_width(160.0));
                ui.label(tr("195", "Introduction points"));
                ui.add(egui::DragValue::new(&mut hs.introduction_points).range(3..=20));
                ui.label(tr("199", "State"));
                let states = tr("436", "Enabled,Disabled");
                let states: Vec<&str> = states.split(',').map(str::trim).collect();
                egui::ComboBox::from_id_salt(("hs-state", i))
                    .selected_text(states.get(usize::from(!hs.enabled)).copied().unwrap_or_default())
                    .show_ui(ui, |ui| {
                        for (index, text) in states.iter().enumerate() {
                            if ui.selectable_label(usize::from(!hs.enabled) == index, *text).clicked() {
                                hs.enabled = index == 0;
                            }
                        }
                    });
                if crate::icons::menu_button(ui, crate::icons::menu::DELETE).clicked() {
                    remove = Some(i);
                }
            });
            // cbHsMaxStreams / HsMaxStreamsEnable: 0 means no limit, switching it on starts at 32.
            ui.horizontal(|ui| {
                let mut limited = hs.max_streams > 0;
                if ui.checkbox(&mut limited, tr("192", "Limit the number of connections")).changed() {
                    hs.max_streams = if limited { 32 } else { 0 };
                }
                ui.add_enabled_ui(limited, |ui| {
                    ui.label(tr("193", "Connections per circuit"));
                    let mut streams = hs.max_streams.max(1);
                    if ui.add(egui::DragValue::new(&mut streams).range(1..=65535)).changed() && limited {
                        hs.max_streams = streams;
                    }
                });
            });
            // mnHs: copy the onion address, open it in a browser, open the service folder.
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                if let Some(onion) = onion_address(&hs.name) {
                    ui.monospace(&onion);
                    if crate::icons::menu_button(ui, crate::icons::menu::COPY).on_hover_text(tr("274", "Copy")).clicked() {
                        ui.ctx().copy_text(onion.clone());
                    }
                    let port = hs.ports.first().map_or(80, |p| p.virtual_port);
                    if crate::icons::menu_button(ui, crate::icons::menu::OPEN_IN_BROWSER).on_hover_text(format!("http://{onion}:{port}")).clicked() {
                        let _ = crate::shell::open(format!("http://{onion}:{port}"));
                    }
                }
                if let Some(dir) = PATHS.get().map(|p| p.services_dir.join(&hs.name)).filter(|d| d.is_dir())
                    && crate::icons::menu_button(ui, crate::icons::menu::OPEN_FOLDER).on_hover_text(tr("273", "Service Folder")).clicked()
                {
                    let _ = crate::shell::open_path(&dir);
                }
            });
            let mut remove_port = None;
            for (j, p) in hs.ports.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    ui.label(tr("198", "Service"));
                    ui.add(egui::TextEdit::singleline(&mut p.address).desired_width(120.0));
                    ui.label(":");
                    ui.add(egui::DragValue::new(&mut p.real_port).range(1..=65535));
                    ui.label(tr("200", "Virtual port"));
                    ui.add(egui::DragValue::new(&mut p.virtual_port).range(1..=65535));
                    if crate::icons::menu_button(ui, crate::icons::menu::DELETE).clicked() {
                        remove_port = Some(j);
                    }
                });
            }
            if let Some(j) = remove_port {
                hs.ports.remove(j);
            }
            if ui.small_button(tr("gui.hs.add_port", "+ port")).clicked() {
                hs.ports.push(HiddenServicePort::default());
            }
        });
    }
    if let Some(i) = remove {
        draft.hidden_services.remove(i);
    }
    if ui.button(tr("gui.hs.add", "+ Hidden service")).clicked() {
        let n = draft.hidden_services.len() + 1;
        draft.hidden_services.push(HiddenServiceSettings {
            name: format!("service{n}"),
            ports: vec![HiddenServicePort::default()],
            ..HiddenServiceSettings::default()
        });
    }
}

/// ExitProxyForm: the exit proxy list (host, port, user, password, active) with checks.
pub fn exit_proxies(
    ui: &mut egui::Ui,
    draft: &mut Settings,
    checks: &std::collections::HashMap<String, String>,
    commands: &mut Vec<crate::view_model::AppCommand>,
) {
    ui.group(|ui| {
        ui.set_width(ui.available_width() - 8.0);
        ui.strong(tr("709", "Exit chain"));
        let mut remove = None;
        egui::Grid::new("exit-proxies").num_columns(7).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("");
            ui.strong(tr("gui.host", "Host"));
            ui.strong(tr("153", "Port"));
            ui.strong(tr("gui.user", "User"));
            ui.strong(tr("130", "Password"));
            ui.strong(tr("199", "State"));
            ui.label("");
            ui.end_row();
            for (i, p) in draft.exit_proxies.iter_mut().enumerate() {
                ui.checkbox(&mut p.active, "");
                ui.add(egui::TextEdit::singleline(&mut p.host).desired_width(170.0));
                ui.add(egui::DragValue::new(&mut p.port).range(1..=65535));
                ui.add(egui::TextEdit::singleline(&mut p.user).desired_width(90.0));
                ui.add(egui::TextEdit::singleline(&mut p.password).password(true).desired_width(90.0));
                let key = format!("{}:{}:{}", p.host.trim_start_matches('[').trim_end_matches(']').to_lowercase(), p.port, p.user);
                ui.label(checks.get(&key).cloned().unwrap_or_else(|| "-".into()));
                if crate::icons::menu_button(ui, crate::icons::menu::DELETE).clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            draft.exit_proxies.remove(i);
        }
        ui.horizontal(|ui| {
            if ui.button(tr("gui.exit_proxy.add", "+ Proxy")).clicked() {
                draft.exit_proxies.push(ExitProxySettings { active: true, ..ExitProxySettings::default() });
            }
            if ui.button(tr("gui.exit_proxy.check", "Check through Tor")).clicked() {
                commands.push(crate::view_model::AppCommand::CheckExitProxies);
            }
        });
    });
}

/// `sgTransports` (`ChangeTransportTable`, `miTransportsInsert/Delete/Reset`): pluggable
/// transports, their handler program, type, state and command-line parameters.
fn transports(ui: &mut egui::Ui, draft: &mut Settings) {
    ui.group(|ui| {
        ui.set_width(ui.available_width() - 8.0);
        ui.strong(tr("gui.transports", "Pluggable transports"));
        let mut remove = None;
        egui::Grid::new("transports").num_columns(6).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.strong(tr("gui.transports.names", "Transports"));
            ui.strong(tr("gui.transports.handler", "Handler"));
            ui.strong(tr("151", "Type"));
            ui.strong(tr("199", "State"));
            ui.strong(tr("gui.transports.params", "Parameters"));
            ui.label("");
            ui.end_row();
            for (i, t) in draft.transports.iter_mut().enumerate() {
                let mut names = t.names.join(",");
                if ui.add(egui::TextEdit::singleline(&mut names).desired_width(140.0)).changed() {
                    t.names = names.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
                }
                ui.add(egui::TextEdit::singleline(&mut t.handler).desired_width(170.0));
                egui::ComboBox::from_id_salt(("pt-kind", i))
                    .selected_text(match t.kind {
                        TransportKind::Client => tr("gui.pt.client", "Client"),
                        TransportKind::Server => tr("gui.pt.server", "Server"),
                        TransportKind::Both => tr("gui.pt.both", "Both"),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut t.kind, TransportKind::Client, tr("gui.pt.client", "Client"));
                        ui.selectable_value(&mut t.kind, TransportKind::Server, tr("gui.pt.server", "Server"));
                        ui.selectable_value(&mut t.kind, TransportKind::Both, tr("gui.pt.both", "Both"));
                    });
                egui::ComboBox::from_id_salt(("pt-state", i))
                    .selected_text(match t.state {
                        TransportState::Auto => tr("gui.pt.auto", "Auto"),
                        TransportState::Enabled => tr("gui.pt.enabled", "Enabled"),
                        TransportState::Disabled => tr("gui.pt.disabled", "Disabled"),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut t.state, TransportState::Auto, tr("gui.pt.auto", "Auto"));
                        ui.selectable_value(&mut t.state, TransportState::Enabled, tr("gui.pt.enabled", "Enabled"));
                        ui.selectable_value(&mut t.state, TransportState::Disabled, tr("gui.pt.disabled", "Disabled"));
                    });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut t.params_enabled, "");
                    ui.add_enabled(
                        t.params_enabled,
                        egui::TextEdit::singleline(&mut t.params).desired_width(160.0),
                    );
                });
                ui.horizontal(|ui| {
                    // miTransportsOpenDirClick: the folder of the handler program.
                    let folder = PATHS
                        .get()
                        .and_then(|p| p.find_transport(t.handler.trim()))
                        .and_then(|f| f.parent().map(std::path::Path::to_path_buf));
                    if let Some(folder) = folder
                        && crate::icons::menu_button(ui, crate::icons::menu::OPEN_FOLDER).on_hover_text(tr("587", "Transport Folder")).clicked()
                    {
                        let _ = crate::shell::open_path(&folder);
                    }
                    if crate::icons::menu_button(ui, crate::icons::menu::DELETE).clicked() {
                        remove = Some(i);
                    }
                });
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            draft.transports.remove(i);
        }
        ui.horizontal(|ui| {
            if ui.button(tr("gui.pt.add", "+ Transport")).clicked() {
                draft.transports.push(TransportSettings::default());
            }
            if ui.button(tr("gui.pt.reset", "Reset to defaults")).clicked() {
                draft.transports = BuiltinDefaults::get().transports.clone();
            }
        });
    });
}

/// `cbxLanguage`: built-in and external language files.
fn language(ui: &mut egui::Ui, draft: &mut Settings) {
    let languages = tcp_core::i18n::available_languages(None).unwrap_or_default();
    let current = languages
        .iter()
        .find(|(_, info)| i64::from(info.locale) == draft.main.language)
        .map(|(_, info)| info.name.clone())
        .unwrap_or_else(|| draft.main.language.to_string());
    ui.group(|ui| {
        ui.set_width(ui.available_width() - 8.0);
        ui.horizontal(|ui| {
            ui.label(tr("132", "Language"));
            egui::ComboBox::from_id_salt("language").selected_text(current).show_ui(ui, |ui| {
                for (_, info) in &languages {
                    ui.selectable_value(&mut draft.main.language, i64::from(info.locale), &info.name);
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excluding_a_country_keeps_the_other_items_of_the_list() {
        let mut list = "ABCDEF0123456789ABCDEF0123456789ABCDEF01,{ru},192.0.2.1".to_owned();
        set_country_item(&mut list, "de", true);
        assert_eq!(list, "ABCDEF0123456789ABCDEF0123456789ABCDEF01,{ru},192.0.2.1,{de}");
        set_country_item(&mut list, "ru", false);
        assert_eq!(list, "ABCDEF0123456789ABCDEF0123456789ABCDEF01,192.0.2.1,{de}");
        assert_eq!(country_items(&list), ["de"]);
    }
}
