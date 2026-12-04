//! Main.dfm `pcOptions` (tabs General, Network, Filter, Server, Hidden services, Lists,
//! Other) and `EnableOptionButtons`/`btnApplyOptionsClick`/`btnCancelOptionsClick`.
//!
//! Plain fields are rendered generically from the generated [`spec::FIELDS`] table
//! (tab, group box, kind, range, Delphi string IDs). Collections and the country
//! filter grid have dedicated editors in [`special`].

mod spec;
mod spec_types;
pub(crate) mod special;

use std::collections::BTreeMap;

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

    pub fn show(&mut self, ui: &mut egui::Ui, commands: &mut Vec<AppCommand>) {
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
            .id_salt("options-body")
            .max_height((ui.available_height() - footer).max(100.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                special::before_fields(ui, tab, &mut self.draft);
                generic_fields(ui, tab, &mut self.draft);
                special::after_fields(ui, tab, &mut self.draft);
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

/// Renders every [`spec::FIELDS`] entry of `tab`, grouped by Delphi group box, and writes
/// edits back through serde (so normalisation and ranges stay in one place).
fn generic_fields(ui: &mut egui::Ui, tab: Tab, draft: &mut Settings) {
    let Ok(mut value) = toml::Value::try_from(&*draft) else { return };
    let mut groups: BTreeMap<usize, (&str, Vec<&Field>)> = BTreeMap::new();
    let mut order: Vec<&str> = Vec::new();
    for field in spec::FIELDS.iter().filter(|f| f.tab == tab && !special::handled(f.path)) {
        let index = order.iter().position(|g| *g == field.group).unwrap_or_else(|| {
            order.push(field.group);
            order.len() - 1
        });
        groups.entry(index).or_insert((field.group_id, Vec::new())).1.push(field);
    }
    let mut changed = false;
    for (index, (group_id, fields)) in groups {
        let title = if group_id.is_empty() { String::new() } else { tr(group_id, "") };
        ui.group(|ui| {
            ui.set_width(ui.available_width() - 8.0);
            if !title.is_empty() {
                ui.strong(title.replace(['\n', '\r'], " "));
            }
            egui::Grid::new(("opt-group", tab as u8, index))
                .num_columns(2)
                .spacing([16.0, 6.0])
                .striped(false)
                .show(ui, |ui| {
                    for field in fields {
                        if let Some(v) = slot(&mut value, field.path) {
                            changed |= field_row(ui, field, v);
                        }
                    }
                });
        });
        ui.add_space(6.0);
    }
    if changed
        && let Ok(updated) = value.try_into::<Settings>() {
            *draft = updated;
        }
}

fn field_row(ui: &mut egui::Ui, field: &Field, v: &mut toml::Value) -> bool {
    let label = label_of(field);
    let mut changed = false;
    match field.kind {
        Kind::Bool => {
            let mut b = v.as_bool().unwrap_or(false);
            ui.label("");
            if ui.checkbox(&mut b, label).changed() {
                *v = toml::Value::Boolean(b);
                changed = true;
            }
        }
        Kind::Int { min, max } => {
            ui.label(label);
            let mut n = v.as_integer().unwrap_or(min);
            if ui.add(egui::DragValue::new(&mut n).range(min..=max)).changed() {
                *v = toml::Value::Integer(n.clamp(min, max));
                changed = true;
            }
        }
        Kind::Text => {
            ui.label(label);
            let mut s = v.as_str().unwrap_or_default().to_owned();
            if ui.add(egui::TextEdit::singleline(&mut s).desired_width(260.0)).changed() {
                *v = toml::Value::String(s);
                changed = true;
            }
        }
        Kind::Multiline => {
            ui.label(label);
            let mut s = v.as_str().unwrap_or_default().replace(',', "\n");
            if ui.add(egui::TextEdit::multiline(&mut s).desired_rows(4).desired_width(320.0)).changed() {
                let joined = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(",");
                *v = toml::Value::String(joined);
                changed = true;
            }
        }
        Kind::Choice { list_id, choices } => {
            ui.label(label);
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
