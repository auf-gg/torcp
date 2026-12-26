//! Options controls that are not a single field: language and theme, bridge and fallback-dir
//! lists (`meBridges`, `meFallbackDirs`), the country filter grid (`sgFilter`), favourite/exclude
//! node lists (`meNodesList`), the hidden services tables (`sgHs`, `sgHsPorts`) and the
//! pluggable transports (`sgTransports`).

use egui::Ui;
use tcp_core::model::{COUNTRY_CODES, MAX_COUNTRIES};
use tcp_core::settings::{
    BridgesType, BuiltinDefaults, ExitProxySettings, FallbackDirsType, HiddenServicePort, HiddenServiceSettings,
    NodesListType, ServerMode, Settings, TransportKind, TransportSettings, TransportState,
};

use super::page::{self, Page};
use super::spec::place;
use super::spec_types::Bounds;
use super::{hint_text, layout};
use crate::i18n_shim::tr;
use crate::icons;
use crate::theme::Theme;
use crate::widgets::grid::{GridCell, GridRow};

/// Paths rendered here and not by the field table.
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

/// `cbxLanguage`, `cbxThemes`, `sbGeneratePassword` and `gbProfile`.
pub fn general(page: &mut Page, draft: &mut Settings, theme: &mut Theme, new_profile: &mut Option<(String, Option<String>)>) {
    let languages = tcp_core::i18n::available_languages(None).unwrap_or_default();
    let names: Vec<&str> = languages.iter().map(|(_, info)| info.name.as_str()).collect();
    let mut index = languages
        .iter()
        .position(|(_, info)| i64::from(info.locale) == draft.main.language)
        .unwrap_or(usize::MAX);
    if page.at(place::CBX_LANGUAGE, true, |ui| page::combo(ui, &mut index, &names)) {
        draft.main.language = i64::from(languages[index].1.locale);
    }
    // LoadStyle: the theme changes at once, it is not one of the applied options.
    page.at(place::CBX_THEMES, true, |ui| {
        let names = Theme::names();
        let mut index = theme.index();
        if page::combo(ui, &mut index, &names) {
            theme.select(index);
            theme.apply(ui.ctx());
        }
    });
    let password = layout::enabled("main.control_password", draft);
    page.at(place::SB_GENERATE_PASSWORD, password, |ui| {
        let image = icons::main(ui, icons::main::PASSWORD);
        if page::icon_button(ui, image, &tr("131", "Generate random password")).clicked() {
            draft.main.control_password = tcp_core::crypto::random_string(15);
        }
    });
    page.area(place::LB_CREATE_PROFILE, true, |ui| {
        ui.add(egui::Label::new(tr("133", "Program shortcut on desktop with a new profile")).halign(egui::Align::Max));
    });
    page.at(place::BTN_CREATE_PROFILE, true, |ui| {
        if page::button(ui, &tr("117", "Create..")) {
            *new_profile = Some(Default::default());
        }
    });
}

/// `btnCreateProfileClick`: asks for the name and puts a shortcut on the desktop.
pub fn new_profile_dialog(ctx: &egui::Context, state: &mut Option<(String, Option<String>)>) {
    let Some((name, error)) = state else { return };
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("new-profile")).show(ctx, |ui| {
        ui.set_width(260.0);
        ui.strong(tr("265", "Create shortcut"));
        ui.label(tr("266", "Enter profile name"));
        ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY)).request_focus();
        if let Some(error) = error {
            ui.colored_label(ui.visuals().error_fg_color, error.as_str());
        }
        ui.horizontal(|ui| {
            let valid = tcp_core::paths::validate_profile(name.trim()).is_ok();
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add_enabled(valid, egui::Button::new("OK")).clicked() || valid && enter {
                match crate::shell::create_profile_shortcut(name.trim()) {
                    Ok(()) => close = true,
                    Err(e) => *error = Some(e.to_string()),
                }
            }
            close |= ui.button(tr("116", "Cancel")).clicked();
        });
    });
    if close || modal.should_close() {
        *state = None;
    }
}

/// The lines of a memo as they are typed; [`tidy_lists`] cleans them on "Apply".
fn raw_lines(text: &str) -> Vec<String> {
    if text.is_empty() { Vec::new() } else { text.split('\n').map(str::to_owned).collect() }
}

/// Drops the empty lines and outer spaces that memos keep while they are edited.
pub fn tidy_lists(draft: &mut Settings) {
    for lines in [&mut draft.bridges, &mut draft.fallback_dirs] {
        *lines = lines.iter().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect();
    }
    for list in [
        &mut draft.lists.track_host_exits,
        &mut draft.server.custom_exit_policy,
        &mut draft.server.my_family,
        &mut draft.routers.entry_nodes,
        &mut draft.routers.middle_nodes,
        &mut draft.routers.exit_nodes,
        &mut draft.routers.exclude_nodes,
    ] {
        *list = list.split(',').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(",");
    }
}

pub fn memo(ui: &mut Ui, id: &str, text: &mut String, hint: &str, read_only: bool, valid: impl Fn(&str) -> bool) -> bool {
    let mut editor = crate::widgets::list_editor::ListEditor { text: std::mem::take(text) };
    let changed = editor.show(ui, id, hint, read_only, valid);
    *text = editor.text;
    changed
}

/// `lbTotal*`: "Total: n", right-aligned.
fn total(page: &mut Page, place: Bounds, enabled: bool, count: usize) {
    page.label(place, true, enabled, &format!("{}: {count}", tr("203", "Total")));
}

fn filled<'a>(lines: impl Iterator<Item = &'a str>) -> usize {
    lines.filter(|l| !l.trim().is_empty()).count()
}

/// `cbxBridgesList` or `edBridgesFile`, `meBridges` and the request menu.
pub fn bridges(page: &mut Page, draft: &mut Settings) {
    let state = draft.network.use_bridges;
    let kind = draft.network.bridges_type;
    let (id, text) = if kind == BridgesType::File { ("647", "File name") } else { ("419", "List") };
    page.label(place::LB_BRIDGES_SUB_TYPE, true, state && kind != BridgesType::User, &tr(id, text));
    let builtin = &BuiltinDefaults::get().bridges;
    if kind != BridgesType::File {
        let names: Vec<&String> = builtin.keys().collect();
        let mut index = names.iter().position(|n| **n == draft.network.bridges_list).unwrap_or(usize::MAX);
        if page.at(CBX_BRIDGES_LIST, state && kind == BridgesType::Builtin, |ui| page::combo(ui, &mut index, &names)) {
            draft.network.bridges_list = names[index].clone();
        }
    }
    let lines: &[String] = match kind {
        BridgesType::Builtin => builtin.get(&draft.network.bridges_list).map_or(&[], Vec::as_slice),
        BridgesType::User => &draft.bridges,
        BridgesType::File => &[],
    };
    if kind != BridgesType::File {
        total(page, place::LB_TOTAL_BRIDGES, state, filled(lines.iter().map(String::as_str)));
    }
    let mut text = if kind == BridgesType::User { draft.bridges.join("\n") } else { lines.join("\n") };
    let hint = if kind == BridgesType::User { hint_text("210") } else { String::new() };
    let changed = page.area(place::ME_BRIDGES, state, |ui| {
        memo(ui, "bridges", &mut text, &hint, kind != BridgesType::User, tcp_core::validate::valid_bridge)
    });
    if changed {
        draft.bridges = raw_lines(&text);
    }
    if kind == BridgesType::User {
        page.at(BTN_GET_BRIDGES, state, |ui| get_bridges_menu(ui, draft));
    }
}

/// `cbxBridgesList`, in the place of `edBridgesFile`.
const CBX_BRIDGES_LIST: Bounds = Bounds::new(240, 148, 126, 21);
/// `miGetBridges` is a submenu of the memo in Main.dfm; the port shows it as a button.
const BTN_GET_BRIDGES: Bounds = Bounds::new(374, 148, 130, 21);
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

/// `miSaveTemplateClick` / template part of `FilterLoadClick` / `FilterDeleteClick`.
fn templates(ui: &mut Ui, draft: &mut Settings) {
    use tcp_core::templates::{TPL_COUNTRIES, TPL_EXCLUDES, TPL_ROUTERS, Template};
    let id = ui.scope_id().with("template-name");
    let mut name: String = ui.data_mut(|d| d.get_temp(id).unwrap_or_default());
    {
        ui.set_width(300.0);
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
    }
    ui.data_mut(|d| d.insert_temp(id, name));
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
/// `sgFilter` reaches past the tab sheet in Main.dfm.
const GRID: Bounds = Bounds::new(0, 31, 786, 442);
const BTN_TEMPLATES: Bounds = Bounds::new(362, 5, 24, 21);

/// `ShowFilter`/`ChangeFilter`: countries with their relay totals and the entry, middle, exit
/// and exclude switches. An excluded country is in none of the other lists.
pub fn country_filter(page: &mut Page, draft: &mut Settings, countries: &[GridRow]) {
    use icons::main as icon;
    use egui_extras::{Column, TableBuilder};

    let lists = [
        codes(&draft.filter.entry_nodes),
        codes(&draft.filter.middle_nodes),
        codes(&draft.filter.exit_nodes),
        country_items(&draft.routers.exclude_nodes),
    ];
    let stats: std::collections::HashMap<&str, &[GridCell]> =
        countries.iter().map(|r| (r.id.as_str(), r.cells.as_slice())).collect();
    let query_id = page.ui.scope_id().with("filter-query");
    let mut query: String = page.ui.data_mut(|d| d.get_temp(query_id).unwrap_or_default());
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
    let sort_id = page.ui.scope_id().with("filter-sort");
    let (sort_col, descending): (usize, bool) = page.ui.data_mut(|d| d.get_temp(sort_id).unwrap_or((3, true)));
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

    // imFilter*/lbFilter* (Entry, Middle, Exit, Exclude), edFilterQuery and lbFilterCount.
    let totals = [
        (place::IM_FILTER_ENTRY, place::LB_FILTER_ENTRY, icon::ENTRY),
        (place::IM_FILTER_MIDDLE, place::LB_FILTER_MIDDLE, icon::MIDDLE),
        (place::IM_FILTER_EXIT, place::LB_FILTER_EXIT, icon::EXIT),
        (place::IM_FILTER_EXCLUDE, place::LB_FILTER_EXCLUDE, icon::EXCLUDE),
    ];
    for (list, (image, label, index)) in lists.iter().zip(totals) {
        page.at(image, true, |ui| ui.add(icons::main(ui, index)));
        page.label(label, false, true, &list.len().to_string());
    }
    let shown = tr("321", "Shown: %d of %d")
        .replacen("%d", &rows.len().to_string(), 1)
        .replacen("%d", &total.to_string(), 1);
    page.label(place::LB_FILTER_COUNT, true, true, &shown);
    page.at(place::ED_FILTER_QUERY, true, |ui| page::edit(ui, &mut query, &tr("706", "Quick search")));
    page.ui.data_mut(|d| d.insert_temp(query_id, query));
    // mnFilter: the templates.
    page.at(BTN_TEMPLATES, true, |ui| {
        ui.spacing_mut().button_padding = egui::vec2(2.0, 2.0);
        let face = egui::Button::image(icons::menu(ui, icons::menu::SAVE)).min_size(egui::vec2(22.0, 21.0));
        let config = egui::containers::menu::MenuConfig::new()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        egui::containers::menu::MenuButton::from_button(face).config(config).ui(ui, |ui| templates(ui, draft));
    });

    let header = tcp_core::i18n::current().array("FilterHeader").to_vec();
    let caption = |i: usize, fallback: &str| header.get(i).cloned().unwrap_or_else(|| fallback.to_owned());
    let mut toggles: Vec<(&'static str, usize, bool)> = Vec::new();
    let mut sort_click = None;
    page.area(GRID, true, |ui| TableBuilder::new(ui)
        .id_salt("country-filter")
        .striped(true)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(35.0))
        .column(Column::exact(23.0))
        .column(Column::remainder().at_least(140.0).clip(true))
        .columns(Column::exact(55.0), FILTER_STATS)
        .columns(Column::exact(23.0), FILTER_LISTS)
        .min_scrolled_height(0.0)
        .max_scroll_height(f32::from(GRID.height) - 22.0)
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
            body.rows(18.0, rows.len(), |mut row| {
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
        }));
    if let Some(col) = sort_click {
        let next = if col == sort_col { (col, !descending) } else { (col, col >= 3) };
        page.ui.data_mut(|d| d.insert_temp(sort_id, next));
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

/// `lbTotalMyFamily` and `meServerTransportOptions`, the options of the selected bridge type.
pub fn server(page: &mut Page, draft: &mut Settings) {
    let family = layout::enabled("server.my_family", draft);
    total(page, place::LB_TOTAL_MY_FAMILY, family, filled(draft.server.my_family.split(',')));
    let enabled = draft.server.server_mode == ServerMode::Bridge
        && !draft.server.bridge_type.is_empty()
        && draft.server.use_server_transport_options;
    let mut text = draft.server_transport_options.get(&draft.server.bridge_type).cloned().unwrap_or_default();
    let hint = hint_text("682");
    if page.area(place::ME_SERVER_TRANSPORT_OPTIONS, enabled, |ui| page::wrapped_edit(ui, &mut text, hint.trim_start())) {
        draft.server_transport_options.insert(draft.server.bridge_type.clone(), text);
    }
}

/// `meNodesList` with its switch, `meFallbackDirs` and the totals.
pub fn lists(page: &mut Page, draft: &mut Settings) {
    let track = draft.lists.use_track_host_exits;
    total(page, place::LB_TOTAL_HOSTS, track, filled(draft.lists.track_host_exits.split(',')));

    let state = draft.lists.use_fallback_dirs;
    let user = draft.lists.fallback_dirs_type == FallbackDirsType::User;
    let lines = if user { &draft.fallback_dirs } else { &BuiltinDefaults::get().fallback_dirs };
    total(page, place::LB_TOTAL_FALLBACK_DIRS, state, filled(lines.iter().map(String::as_str)));
    let mut text = lines.join("\n");
    let changed = page.area(place::ME_FALLBACK_DIRS, state, |ui| {
        memo(ui, "fallback-dirs", &mut text, &hint_text("654"), !user, tcp_core::validate::valid_fallback_dir)
    });
    if changed {
        draft.fallback_dirs = raw_lines(&text);
    }

    // lbFavorites*.HelpContext: every list has its own switch.
    let (enabled, list) = match draft.lists.nodes_list_type {
        NodesListType::Entry => (&mut draft.lists.use_favorites_entry, &mut draft.routers.entry_nodes),
        NodesListType::Middle => (&mut draft.lists.use_favorites_middle, &mut draft.routers.middle_nodes),
        NodesListType::Exit => (&mut draft.lists.use_favorites_exit, &mut draft.routers.exit_nodes),
        NodesListType::Exclude => (&mut draft.lists.use_exclude_nodes, &mut draft.routers.exclude_nodes),
    };
    let mut on = *enabled != 0;
    if page.at(place::CB_ENABLE_NODES_LIST, true, |ui| page::checkbox(ui, &mut on, &tr("443", "Enable"))).changed() {
        *enabled = i64::from(on);
    }
    total(page, place::LB_TOTAL_NODES_LIST, on, filled(list.split(',')));
    let mut text = list.replace(',', "\n");
    let changed = page.area(place::ME_NODES_LIST, on, |ui| {
        memo(ui, "nodes", &mut text, &hint_text("209"), false, |l| tcp_core::validate::valid_node(l).is_some())
    });
    if changed {
        *list = text.replace('\n', ",");
    }
}

/// The selected row of a table, kept while the window is open.
fn selection(page: &Page, id: &str, rows: usize) -> usize {
    let index: usize = page.ui.data(|d| d.get_temp(page.ui.scope_id().with(id))).unwrap_or(0);
    index.min(rows.saturating_sub(1))
}

fn select(page: &mut Page, id: &str, index: usize) {
    let id = page.ui.scope_id().with(id);
    page.ui.data_mut(|d| d.insert_temp(id, index));
}

fn headers(name: &str) -> Vec<String> {
    tcp_core::i18n::current().array(name).to_vec()
}

fn split_list(id: &str, default: &str) -> Vec<String> {
    tr(id, default).split(',').map(|s| s.trim().to_owned()).collect()
}

/// Buttons under `sgHs` and `sgHsPorts` for the items of the `mnHs` menu; the grids are
/// shorter than in Main.dfm by their height.
const HS_GRID: Bounds = Bounds::new(10, 11, 464, 316);
const HS_BUTTONS: Bounds = Bounds::new(10, 331, 464, 22);
const PORTS_GRID: Bounds = Bounds::new(484, 11, 296, 316);
const PORTS_BUTTONS: Bounds = Bounds::new(484, 331, 296, 22);

/// `sgHs`/`sgHsPorts` and `gbHsEdit`, which edits the selected service and port.
pub fn hidden_services(page: &mut Page, draft: &mut Settings) {
    let services = &mut draft.hidden_services;
    let mut current = selection(page, "hs", services.len());
    let states = split_list("436", "Enabled,Disabled");
    let state_text = |on: bool| states.get(usize::from(!on)).cloned().unwrap_or_default();
    let rows: Vec<Vec<String>> = services
        .iter()
        .map(|hs| {
            let streams = if hs.max_streams > 0 { hs.max_streams.to_string() } else { NONE.to_owned() };
            vec![hs.name.clone(), hs.version.to_string(), hs.introduction_points.to_string(), streams, state_text(hs.enabled)]
        })
        .collect();
    let mut titles = headers("HsHeader");
    titles.push(tr("199", "State"));
    page.area(HS_GRID, true, |ui| page::table(ui, &titles, &[0.0, 50.0, 84.0, 90.0, 75.0], &rows, &mut current));

    page.at(HS_BUTTONS, true, |ui| {
        let image = icons::menu(ui, icons::menu::INSERT);
        if page::icon_button(ui, image, &tr("gui.hs.add", "+ Hidden service")).clicked() {
            services.push(HiddenServiceSettings {
                name: format!("service{}", services.len() + 1),
                ports: vec![HiddenServicePort::default()],
                ..HiddenServiceSettings::default()
            });
            current = services.len() - 1;
        }
        if services.is_empty() {
            return;
        }
        let image = icons::menu(ui, icons::menu::DELETE);
        if page::icon_button(ui, image, &tr("280", "Delete")).clicked() {
            services.remove(current);
            current = current.min(services.len().saturating_sub(1));
        }
        // mnHs: open the service folder, copy the onion address, open it in a browser.
        let Some(hs) = services.get(current) else { return };
        if let Some(dir) = PATHS.get().map(|p| p.services_dir.join(&hs.name)).filter(|d| d.is_dir()) {
            let image = icons::menu(ui, icons::menu::OPEN_FOLDER);
            if page::icon_button(ui, image, &tr("273", "Service Folder")).clicked() {
                let _ = crate::shell::open_path(&dir);
            }
        }
        if let Some(onion) = onion_address(&hs.name) {
            let image = icons::menu(ui, icons::menu::COPY);
            if page::icon_button(ui, image, &tr("274", "Copy")).clicked() {
                ui.ctx().copy_text(onion.clone());
            }
            let url = format!("http://{onion}:{}", hs.ports.first().map_or(80, |p| p.virtual_port));
            let image = icons::menu(ui, icons::menu::OPEN_IN_BROWSER);
            if page::icon_button(ui, image, &url).clicked() {
                let _ = crate::shell::open(&url);
            }
            ui.add(egui::Label::new(egui::RichText::new(onion).monospace()).truncate());
        }
    });
    select(page, "hs", current);

    // HsControlsEnable: without a service the editors show the defaults, disabled.
    let mut none = HiddenServiceSettings::default();
    let exists = !services.is_empty();
    let hs = services.get_mut(current).unwrap_or(&mut none);
    let mut port_row = selection(page, "hs-port", hs.ports.len());
    let rows: Vec<Vec<String>> = hs
        .ports
        .iter()
        .map(|p| vec![p.address.clone(), p.real_port.to_string(), p.virtual_port.to_string()])
        .collect();
    page.area(PORTS_GRID, exists, |ui| {
        page::table(ui, &headers("HsPortsHeader"), &[0.0, 45.0, 100.0], &rows, &mut port_row);
    });
    page.at(PORTS_BUTTONS, exists, |ui| {
        let image = icons::menu(ui, icons::menu::INSERT);
        if page::icon_button(ui, image, &tr("gui.hs.add_port", "+ port")).clicked() {
            hs.ports.push(HiddenServicePort::default());
            port_row = hs.ports.len() - 1;
        }
        let image = icons::menu(ui, icons::menu::DELETE);
        if !hs.ports.is_empty() && page::icon_button(ui, image, &tr("280", "Delete")).clicked() {
            hs.ports.remove(port_row);
            port_row = port_row.min(hs.ports.len().saturating_sub(1));
        }
    });
    select(page, "hs-port", port_row);

    page.at(place::ED_HS_NAME, exists, |ui| page::edit(ui, &mut hs.name, &tr("191", "Directory name")));
    page.at(place::CBX_HS_VERSION, exists, |ui| page::combo(ui, &mut 0, &[hs.version.to_string()]));
    page.at(place::UD_HS_NUM_INTRODUCTION_POINTS, exists, |ui| page::spin(ui, &mut hs.introduction_points, 3..=20));
    // cbHsMaxStreams / HsMaxStreamsEnable: 0 means no limit, switching it on starts at 32.
    let mut limited = hs.max_streams > 0;
    let caption = tr("192", "Limit the number of connections");
    if page.at(place::CB_HS_MAX_STREAMS, exists, |ui| page::checkbox(ui, &mut limited, &caption)).changed() {
        hs.max_streams = if limited { 32 } else { 0 };
    }
    let mut streams = if limited { hs.max_streams } else { 32 };
    if page.at(place::UD_HS_MAX_STREAMS, exists && limited, |ui| page::spin(ui, &mut streams, 1..=65535)) {
        hs.max_streams = streams;
    }
    let mut state = usize::from(!hs.enabled);
    if page.at(place::CBX_HS_STATE, exists, |ui| page::combo(ui, &mut state, &states)) {
        hs.enabled = state == 0;
    }
    let mut none = HiddenServicePort::default();
    let port_exists = exists && !hs.ports.is_empty();
    let port = hs.ports.get_mut(port_row).unwrap_or(&mut none);
    page.at(place::CBX_HS_ADDRESS, port_exists, |ui| page::edit(ui, &mut port.address, ""));
    page.at(place::UD_HS_REAL_PORT, port_exists, |ui| page::spin(ui, &mut port.real_port, 1..=65535));
    page.at(place::UD_HS_VIRTUAL_PORT, port_exists, |ui| page::spin(ui, &mut port.virtual_port, 1..=65535));
}

/// `miTransportsInsert/Delete/Reset`, in the free space left of `meHandlerParams`.
const TRANSPORT_BUTTONS: Bounds = Bounds::new(387, 206, 72, 22);

/// `sgTransports` (`ChangeTransportTable`) and the editors of the selected transport.
pub fn transports(page: &mut Page, draft: &mut Settings) {
    let list = &mut draft.transports;
    let mut current = selection(page, "pt", list.len());
    let kinds = split_list("466", "Client,Server,Combined");
    let states = split_list("689", "Auto,Enabled,Disabled");
    const KINDS: [TransportKind; 3] = [TransportKind::Client, TransportKind::Server, TransportKind::Both];
    const STATES: [TransportState; 3] = [TransportState::Auto, TransportState::Enabled, TransportState::Disabled];
    let kind_index = |t: &TransportSettings| KINDS.iter().position(|k| *k == t.kind).unwrap_or(0);
    let state_index = |t: &TransportSettings| STATES.iter().position(|s| *s == t.state).unwrap_or(0);
    let text = |items: &[String], i: usize| items.get(i).cloned().unwrap_or_default();
    let rows: Vec<Vec<String>> = list
        .iter()
        .map(|t| vec![t.names.join(","), t.handler.clone(), text(&kinds, kind_index(t)), text(&states, state_index(t))])
        .collect();
    let titles = [tr("461", "Transports"), tr("463", "Handler"), tr("151", "Type"), tr("199", "State")];
    page.area(place::SG_TRANSPORTS, true, |ui| page::table(ui, &titles, &[0.0, 125.0, 70.0, 65.0], &rows, &mut current));

    page.at(TRANSPORT_BUTTONS, true, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let image = icons::menu(ui, icons::menu::INSERT);
        if page::icon_button(ui, image, &tr("gui.pt.add", "+ Transport")).clicked() {
            list.push(TransportSettings::default());
            current = list.len() - 1;
        }
        let image = icons::menu(ui, icons::menu::DELETE);
        if page::icon_button(ui, image, &tr("280", "Delete")).clicked() && !list.is_empty() {
            list.remove(current);
            current = current.min(list.len().saturating_sub(1));
        }
        let image = icons::menu(ui, icons::menu::RESET);
        if page::icon_button(ui, image, &tr("gui.pt.reset", "Reset to defaults")).clicked() {
            *list = BuiltinDefaults::get().transports.clone();
            current = 0;
        }
    });
    select(page, "pt", current);

    // TransportsEnable.
    let mut none = TransportSettings::default();
    let exists = !list.is_empty();
    let t = list.get_mut(current).unwrap_or(&mut none);
    let mut names = t.names.join(",");
    let hint = tr("462", "List of supported transports");
    if page.at(place::ED_TRANSPORTS, exists, |ui| page::edit(ui, &mut names, &hint)).changed() {
        t.names = if names.is_empty() { Vec::new() } else { names.split(',').map(|s| s.trim().to_owned()).collect() };
    }
    let hint = tr("464", "Enter file name");
    page.at(place::ED_TRANSPORTS_HANDLER, exists, |ui| page::edit(ui, &mut t.handler, &hint));
    // miTransportsOpenDirClick: the folder of the handler program.
    let folder = PATHS
        .get()
        .and_then(|p| p.find_transport(t.handler.trim()))
        .and_then(|f| f.parent().map(std::path::Path::to_path_buf));
    page.at(place::SB_OPEN_TRANSPORT_HANDLER, exists && folder.is_some(), |ui| {
        let image = icons::menu(ui, icons::menu::OPEN_FOLDER);
        if page::icon_button(ui, image, &tr("587", "Transport Folder")).clicked()
            && let Some(folder) = &folder
        {
            let _ = crate::shell::open_path(folder);
        }
    });
    let mut kind = kind_index(t);
    if page.at(place::CBX_TRANSPORT_TYPE, exists, |ui| page::combo(ui, &mut kind, &kinds)) {
        t.kind = KINDS[kind.min(2)];
    }
    let mut state = state_index(t);
    if page.at(place::CBX_TRANSPORT_STATE, exists, |ui| page::combo(ui, &mut state, &states)) {
        t.state = STATES[state.min(2)];
    }
    let caption = tr("465", "Parameters");
    page.at(place::CB_HANDLER_PARAMS_STATE, exists, |ui| page::checkbox_right(ui, &mut t.params_enabled, &caption));
    page.area(place::ME_HANDLER_PARAMS, exists && t.params_enabled, |ui| page::wrapped_edit(ui, &mut t.params, ""));
}
/// Profile paths (`HsDir`, transports), set once the profile is known.
pub static PATHS: std::sync::OnceLock<tcp_core::paths::Paths> = std::sync::OnceLock::new();

/// The service's `hostname` file (written by tor once it publishes the service).
fn onion_address(name: &str) -> Option<String> {
    let dir = PATHS.get()?.services_dir.join(name);
    let text = std::fs::read_to_string(dir.join("hostname")).ok()?;
    Some(text.trim().to_owned()).filter(|s| s.ends_with(".onion"))
}

/// ExitProxyForm: the exit proxy list (host, port, user, password, active) with checks.
/// True when the check was asked for.
pub fn exit_proxies(ui: &mut Ui, proxies: &mut Vec<ExitProxySettings>, checks: &std::collections::HashMap<String, String>) -> bool {
    let mut check = false;
    {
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
            for (i, p) in proxies.iter_mut().enumerate() {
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
            proxies.remove(i);
        }
        ui.horizontal(|ui| {
            if ui.button(tr("gui.exit_proxy.add", "+ Proxy")).clicked() {
                proxies.push(ExitProxySettings { active: true, ..ExitProxySettings::default() });
            }
            if ui.button(tr("gui.exit_proxy.check", "Check through Tor")).clicked() {
                check = true;
            }
        });
    }
    check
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
