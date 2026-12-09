//! Main.dfm `pcOptions` (tabs General, Network, Filter, Server, Hidden services, Lists,
//! Other) and `EnableOptionButtons`/`btnApplyOptionsClick`/`btnCancelOptionsClick`.
//!
//! Plain fields are rendered generically from the generated [`spec::FIELDS`] table
//! (tab, group box, kind, range, Delphi string IDs). Collections and the country
//! filter grid have dedicated editors in [`special`].

mod layout;
mod spec;
mod spec_types;
pub(crate) mod special;

use tcp_core::settings::Settings;

use crate::{i18n_shim::tr, view_model::AppCommand};

pub use spec_types::{Field, Kind, Tab};

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OptionsViewState {
    pub tab: usize,
    #[serde(skip)]
    pub applied: Settings,
    #[serde(skip)]
    pub draft: Settings,
    /// Set by the runtime when tor applied/rejected settings (shown under the buttons).
    #[serde(skip)]
    pub message: Option<String>,
    /// Exit proxy check results by `host:port:user`.
    #[serde(skip)]
    pub exit_checks: std::collections::HashMap<String, String>,
}

impl OptionsViewState {
    pub fn load(&mut self, settings: &Settings) {
        self.applied = settings.clone();
        self.draft = settings.clone();
    }

    pub fn changed(&self) -> bool {
        self.draft != self.applied
    }

    /// `countries`: the `GridKind::Countries` rows, the relay totals of the filter tab.
    pub fn show(&mut self, ui: &mut egui::Ui, commands: &mut Vec<AppCommand>, countries: &[crate::widgets::grid::GridRow]) {
        let tabs = [
            (Tab::General, tr("118", "General")),
            (Tab::Network, tr("119", "Network")),
            (Tab::Filter, tr("120", "Filter")),
            (Tab::Server, tr("121", "Server")),
            (Tab::HiddenServices, tr("122", "Hidden services")),
            (Tab::Lists, tr("546", "Lists")),
            (Tab::Other, tr("123", "Other")),
        ];
        ui.horizontal_wrapped(|ui| {
            for (i, (_, label)) in tabs.iter().enumerate() {
                ui.selectable_value(&mut self.tab, i, label);
            }
        });
        ui.separator();
        let tab = tabs[self.tab.min(tabs.len() - 1)].0;
        let footer = 34.0;
        egui::ScrollArea::vertical()
            .id_salt(("options-body", tab as u8))
            .max_height((ui.available_height() - footer).max(100.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                special::before_fields(ui, tab, &mut self.draft);
                generic_fields(ui, tab, &mut self.draft);
                special::after_fields(ui, tab, &mut self.draft, countries);
                if tab == Tab::Network {
                    special::exit_proxies(ui, &mut self.draft, &self.exit_checks, commands);
                }
            });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.add_enabled(self.changed(), egui::Button::new(tr("115", "Apply"))).clicked() {
                self.applied = self.draft.clone();
                self.message = None;
                commands.push(AppCommand::ApplySettings(Box::new(self.draft.clone())));
            }
            if ui.add_enabled(self.changed(), egui::Button::new(tr("116", "Cancel"))).clicked() {
                self.draft = self.applied.clone();
            }
            if self.changed() {
                ui.colored_label(ui.visuals().warn_fg_color, tr("gui.options.changed", "Settings changed"));
            } else if let Some(message) = &self.message {
                ui.label(message);
            }
        });
    }
}

/// Splits a Delphi `LoadList` value ("Авто,Включено,...") into item labels; falls back
/// to the stable choice names when the catalog entry does not match.
fn choice_labels(list_id: &str, choices: &[&str]) -> Vec<String> {
    if !list_id.is_empty() {
        let text = tr(list_id, "");
        let items: Vec<String> = text.split(',').map(|s| s.trim().to_owned()).collect();
        if items.len() == choices.len() && items.iter().all(|s| !s.is_empty()) {
            return items;
        }
    }
    choices.iter().map(|c| (*c).to_owned()).collect()
}

fn humanize(path: &str) -> String {
    let last = path.rsplit('.').next().unwrap_or(path).replace('_', " ");
    let mut chars = last.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => last,
    }
}

fn label_of(field: &Field) -> String {
    let fallback = humanize(field.path);
    if field.label_id.is_empty() {
        fallback
    } else {
        tr(field.label_id, &fallback).replace(['\n', '\r'], " ").trim_end_matches(':').to_owned()
    }
}

fn slot<'a>(root: &'a mut toml::Value, path: &str) -> Option<&'a mut toml::Value> {
    let mut cur = root;
    for part in path.split('.') {
        cur = cur.get_mut(part)?;
    }
    Some(cur)
}

/// Renders the [`spec::FIELDS`] of `tab` in the order and sections of [`layout`], and writes
/// edits back through serde (so normalisation and ranges stay in one place).
fn generic_fields(ui: &mut egui::Ui, tab: Tab, draft: &mut Settings) {
    let Ok(mut value) = toml::Value::try_from(&*draft) else { return };
    let mut mask = draft.auto_sel_nodes.auto_sel_nodes_type.0;
    let bridge_types = bridge_types(draft);
    let mut changed = false;
    for (index, section) in layout::sections(tab).iter().enumerate() {
        let fields: Vec<(&Field, u8)> = section
            .items
            .iter()
            .filter_map(|item| {
                spec::FIELDS.iter().find(|f| f.tab == tab && f.path == item.path).map(|f| (f, item.indent))
            })
            .collect();
        if fields.is_empty() {
            continue;
        }
        ui.group(|ui| {
            ui.set_width(ui.available_width() - 8.0);
            if !section.title_id.is_empty() {
                ui.strong(tr(section.title_id, "").replace(['\n', '\r'], " ").trim_end_matches(':').to_owned());
            }
            egui::Grid::new(("opt-group", tab as u8, index))
                .num_columns(2)
                .spacing([16.0, 6.0])
                .striped(false)
                .show(ui, |ui| {
                    for (field, indent) in fields {
                        let enabled = layout::enabled(field.path, draft);
                        if let Some(v) = slot(&mut value, field.path) {
                            changed |= if field.path == "server.bridge_type" {
                                bridge_type_row(ui, field, enabled, v, &bridge_types)
                            } else {
                                field_row(ui, field, indent, enabled, v, &mut mask)
                            };
                        }
                    }
                });
        });
        ui.add_space(6.0);
    }
    if mask != draft.auto_sel_nodes.auto_sel_nodes_type.0 {
        draft.auto_sel_nodes.auto_sel_nodes_type.0 = mask;
        if let Some(v) = slot(&mut value, "auto_sel_nodes.auto_sel_nodes_type") {
            *v = toml::Value::Integer(i64::from(mask));
        }
        changed = true;
    }
    if changed
        && let Ok(updated) = value.try_into::<Settings>() {
            *draft = updated;
        }
}

/// `cbxBridgeType` items: vanilla (an empty value), then the enabled server transports.
fn bridge_types(draft: &Settings) -> Vec<String> {
    use tcp_core::settings::{TransportKind, TransportState};
    let mut types = vec![String::new()];
    for t in &draft.transports {
        if t.kind != TransportKind::Client && t.state != TransportState::Disabled {
            types.extend(t.names.iter().filter(|n| !types.contains(n)).cloned().collect::<Vec<_>>());
        }
    }
    types
}

/// `cbxBridgeType`: "Vanilla" or a server transport; an unknown saved value stays listed.
fn bridge_type_row(ui: &mut egui::Ui, field: &Field, enabled: bool, v: &mut toml::Value, types: &[String]) -> bool {
    let current = v.as_str().unwrap_or_default().to_owned();
    let mut items = types.to_vec();
    if !items.contains(&current) {
        items.push(current.clone());
    }
    let caption = |t: &str| if t.is_empty() { tr("206", "Vanilla") } else { t.to_owned() };
    let mut selected = current.clone();
    ui.add_enabled_ui(enabled, |ui| ui.label(label_of(field)));
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt(("opt", field.path)).selected_text(caption(&current)).show_ui(ui, |ui| {
            for item in &items {
                ui.selectable_value(&mut selected, item.clone(), caption(item));
            }
        });
    });
    ui.end_row();
    if selected != current {
        *v = toml::Value::String(selected);
        return true;
    }
    false
}

/// Width of one indent step of a sub-option.
const INDENT: f32 = 18.0;

/// One grid row: the caption (or nothing for a checkbox or memo) and the control with its
/// unit, both greyed out when Main.pas disables them.
fn field_row(
    ui: &mut egui::Ui,
    field: &Field,
    indent: u8,
    enabled: bool,
    v: &mut toml::Value,
    mask: &mut u32,
) -> bool {
    let label = label_of(field);
    let pad = f32::from(indent) * INDENT;
    let hint = (!field.hint_id.is_empty()).then(|| tr(field.hint_id, "").replace(['\r'], ""));
    let mut changed = false;
    // Caption column.
    match (field.kind, layout::auto_sel_bit(field.path)) {
        (_, Some(bit)) => {
            // cbAutoSel*Enabled: the box switches the count beside it.
            ui.horizontal(|ui| {
                ui.add_space(pad);
                let mut on = *mask & bit != 0;
                if ui.checkbox(&mut on, label.clone()).changed() {
                    *mask ^= bit;
                }
            });
        }
        (Kind::Bool | Kind::Multiline, _) => {
            ui.label("");
        }
        _ => {
            ui.add_enabled_ui(enabled, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.label(label.clone());
                });
            });
        }
    }
    // Control column.
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            match field.kind {
                Kind::Bool => {
                    ui.add_space(pad);
                    let mut b = v.as_bool().unwrap_or(false);
                    if ui.checkbox(&mut b, label).changed() {
                        *v = toml::Value::Boolean(b);
                        changed = true;
                    }
                }
                Kind::Int { min, max } => {
                    let mut n = v.as_integer().unwrap_or(min);
                    if ui.add(egui::DragValue::new(&mut n).range(min..=max)).changed() {
                        *v = toml::Value::Integer(n.clamp(min, max));
                        changed = true;
                    }
                }
                Kind::Text => {
                    let mut s = v.as_str().unwrap_or_default().to_owned();
                    let mut edit = egui::TextEdit::singleline(&mut s).desired_width(260.0);
                    if let Some(hint) = &hint {
                        edit = edit.hint_text(hint.as_str());
                    }
                    if ui.add(edit).changed() {
                        *v = toml::Value::String(s);
                        changed = true;
                    }
                }
                Kind::Multiline => {
                    ui.add_space(pad);
                    let mut s = v.as_str().unwrap_or_default().replace(',', "\n");
                    let mut edit = egui::TextEdit::multiline(&mut s).desired_rows(4).desired_width(360.0);
                    if let Some(hint) = &hint {
                        edit = edit.hint_text(hint.as_str());
                    }
                    if ui.add(edit).changed() {
                        let joined =
                            s.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(",");
                        *v = toml::Value::String(joined);
                        changed = true;
                    }
                }
                Kind::Choice { list_id, choices } => {
                    let labels = choice_labels(list_id, choices);
                    let current = v.as_str().unwrap_or_default().to_owned();
                    let mut index = choices.iter().position(|c| *c == current).unwrap_or(0);
                    let before = index;
                    egui::ComboBox::from_id_salt(("opt", field.path))
                        .selected_text(labels.get(index).cloned().unwrap_or_default())
                        .show_ui(ui, |ui| {
                            for (i, text) in labels.iter().enumerate() {
                                ui.selectable_value(&mut index, i, text);
                            }
                        });
                    if index != before {
                        *v = toml::Value::String(choices[index].to_owned());
                        changed = true;
                    }
                }
            }
            if let Some(unit) = field.unit.text() {
                ui.label(unit);
            }
        });
    });
    ui.end_row();
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_cancel_and_apply_are_separate() {
        let mut state = OptionsViewState::default();
        state.draft.network.use_bridges = true;
        assert!(state.changed());
        state.draft = state.applied.clone();
        assert!(!state.changed());
    }

    #[test]
    fn every_spec_path_exists_in_settings() {
        let value = toml::Value::try_from(Settings::default()).expect("settings to toml");
        for field in spec::FIELDS {
            let mut cur = &value;
            for part in field.path.split('.') {
                cur = cur.get(part).unwrap_or_else(|| panic!("missing {}", field.path));
            }
        }
    }

    #[test]
    fn generic_edit_round_trips_through_serde() {
        let mut value = toml::Value::try_from(Settings::default()).expect("to toml");
        *slot(&mut value, "network.socks_port").expect("slot") = toml::Value::Integer(9150);
        let s: Settings = value.try_into().expect("back");
        assert_eq!(s.network.socks_port, 9150);
    }
}
