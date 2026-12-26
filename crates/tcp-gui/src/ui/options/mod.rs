//! Main.dfm `pcOptions` (tabs General, Network, Filter, Server, Hidden services, Lists,
//! Other) and `EnableOptionButtons`/`btnApplyOptionsClick`/`btnCancelOptionsClick`.
//!
//! Every tab is one page with the controls at their Main.dfm places. Plain fields, labels and
//! group boxes are rendered from the generated tables of [`spec`] (place, kind, range, Delphi
//! string IDs). Collections and the country filter grid have editors in [`special`].

mod layout;
pub(crate) mod page;
mod spec;
pub(crate) mod spec_types;
pub(crate) mod special;

use tcp_core::settings::Settings;

use crate::{i18n_shim::tr, theme::Theme};
use page::Page;

pub use spec_types::{Field, Kind, Tab};

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OptionsViewState {
    pub tab: usize,
    #[serde(skip)]
    pub applied: Settings,
    #[serde(skip)]
    pub draft: Settings,
    /// `btnCreateProfileClick` input box: the name and the error of the last attempt.
    #[serde(skip)]
    pub new_profile: Option<(String, Option<String>)>,
    #[serde(skip)]
    autostart: special::Autostart,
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
    /// True when "Apply" was clicked.
    pub fn show(&mut self, ui: &mut egui::Ui, theme: &mut Theme, countries: &[crate::widgets::grid::GridRow]) -> bool {
        use crate::icons::main as icon;
        let tabs = [
            (Tab::General, icon::GENERAL, tr("118", "General")),
            (Tab::Network, icon::NETWORK, tr("119", "Network")),
            (Tab::Filter, icon::FILTER, tr("120", "Filter")),
            (Tab::Server, icon::SERVER, tr("121", "Server")),
            (Tab::HiddenServices, icon::HIDDEN_SERVICES, tr("122", "Hidden services")),
            (Tab::Lists, icon::LISTS, tr("546", "Lists")),
            (Tab::Other, icon::OTHER, tr("123", "Other")),
        ];
        let tab = tabs[self.tab.min(tabs.len() - 1)].0;
        // The page fits the smallest window; it scrolls only when the desktop shrinks it.
        egui::ScrollArea::both()
            .id_salt(("options-page", tab as u8))
            .max_height((ui.available_height() - TAB_BAR).max(100.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut page = Page::new(ui, page::SIZE);
                captions(&mut page, tab, &self.draft);
                fields(&mut page, tab, &mut self.draft);
                match tab {
                    Tab::General => {
                        special::general(&mut page, &mut self.draft, theme, &mut self.new_profile, &mut self.autostart);
                    }
                    Tab::Network => special::bridges(&mut page, &mut self.draft),
                    Tab::Filter => special::country_filter(&mut page, &mut self.draft, countries),
                    Tab::Server => special::server(&mut page, &mut self.draft),
                    Tab::HiddenServices => special::hidden_services(&mut page, &mut self.draft),
                    Tab::Lists => special::lists(&mut page, &mut self.draft),
                    Tab::Other => special::transports(&mut page, &mut self.draft),
                }
            });
        special::new_profile_dialog(ui.ctx(), &mut self.new_profile);
        // TabPosition = tpBottom; btnApplyOptions and btnCancelOptions are right of the tabs.
        let mut apply = false;
        ui.horizontal(|ui| {
            ui.set_height(TAB_BAR - 4.0);
            ui.spacing_mut().item_spacing.x = 2.0;
            for (i, (_, image, label)) in tabs.iter().enumerate() {
                let face = egui::Button::image_and_text(crate::icons::main(ui, *image), label)
                    .selected(self.tab == i)
                    .frame_when_inactive(self.tab == i)
                    .min_size(egui::vec2(0.0, 24.0));
                if ui.add(face).clicked() {
                    self.tab = i;
                }
            }
            let changed = self.changed();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let face = |text| egui::Button::new(text).min_size(egui::vec2(72.0, 21.0));
                if ui.add_enabled(changed, face(tr("116", "Cancel"))).clicked() {
                    self.draft = self.applied.clone();
                }
                if ui.add_enabled(changed, face(tr("115", "Apply"))).clicked() {
                    special::tidy_lists(&mut self.draft);
                    self.applied = self.draft.clone();
                    apply = true;
                }
            });
        });
        apply
    }
}

/// Height of the tab buttons below the page (`TabHeight`, with a margin).
const TAB_BAR: f32 = 30.0;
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
    // cbxProxyType: untranslated names.
    choices.iter().map(|c| if list_id.is_empty() { c.to_uppercase() } else { (*c).to_owned() }).collect()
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
    match field.label_id.strip_prefix('=') {
        Some(literal) => literal.to_owned(),
        None if field.label_id.is_empty() => fallback,
        None => tr(field.label_id, &fallback).replace(['\n', '\r'], " ").trim_end_matches(':').to_owned(),
    }
}

/// A `TextHint` without its Windows line ends and its `%s` place.
fn hint_text(id: &str) -> String {
    if id.is_empty() { String::new() } else { tr(id, "").replace('\r', "").replace("%s", "") }
}

fn slot<'a>(root: &'a mut toml::Value, path: &str) -> Option<&'a mut toml::Value> {
    let mut cur = root;
    for part in path.split('.') {
        cur = cur.get_mut(part)?;
    }
    Some(cur)
}

/// The group boxes and labels of `tab`; a label is disabled with its field.
fn captions(page: &mut Page, tab: Tab, draft: &Settings) {
    for group in spec::GROUPS.iter().filter(|g| g.tab == tab) {
        page.group(group.bounds, &tr(group.title_id, ""));
    }
    for label in spec::LABELS.iter().filter(|l| l.tab == tab) {
        let text = match label.text {
            spec_types::Text::Id(id) => tr(id, "").replace(['\n', '\r'], " "),
            spec_types::Text::Unit(unit) => unit.text(),
        };
        let enabled = label.field.is_empty() || layout::enabled(label.field, draft);
        page.label(label.bounds, label.right, enabled, &text);
    }
}

/// Renders the [`spec::FIELDS`] of `tab` and writes edits back through serde (so
/// normalisation and ranges stay in one place).
fn fields(page: &mut Page, tab: Tab, draft: &mut Settings) {
    let Ok(mut value) = toml::Value::try_from(&*draft) else { return };
    let mut mask = draft.auto_sel_nodes.auto_sel_nodes_type.0;
    let mut changed = false;
    for field in spec::FIELDS.iter().filter(|f| f.tab == tab && !special::handled(f.path)) {
        if !layout::visible(field.path, draft) {
            continue;
        }
        if let Some((bit, place)) = layout::auto_sel_box(field.path) {
            // cbAutoSel*Enabled: the box switches the count beside it.
            let mut on = mask & bit != 0;
            if page.at(place, true, |ui| page::checkbox_right(ui, &mut on, &label_of(field))) {
                mask ^= bit;
            }
        }
        let Some(v) = slot(&mut value, field.path) else { continue };
        let enabled = layout::enabled(field.path, draft);
        changed |= match field.kind {
            Kind::Multiline => page.area(field.bounds, enabled, |ui| multiline(ui, field, v)),
            _ if field.path == "server.bridge_type" => {
                let types = bridge_types(draft);
                page.at(field.bounds, enabled, |ui| bridge_type(ui, v, types))
            }
            _ => page.at(field.bounds, enabled, |ui| control(ui, field, v)),
        };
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
fn bridge_type(ui: &mut egui::Ui, v: &mut toml::Value, mut types: Vec<String>) -> bool {
    let current = v.as_str().unwrap_or_default().to_owned();
    if !types.contains(&current) {
        types.push(current.clone());
    }
    let captions: Vec<String> =
        types.iter().map(|t| if t.is_empty() { tr("206", "Vanilla") } else { t.clone() }).collect();
    let mut index = types.iter().position(|t| *t == current).unwrap_or(0);
    let changed = page::combo(ui, &mut index, &captions);
    if changed {
        *v = toml::Value::String(types.swap_remove(index));
    }
    changed
}

/// The image of a `TSpeedButton` that stays down (`GroupIndex`), for a switch without a caption.
fn switch_image(ui: &egui::Ui, control: &str) -> Option<egui::Image<'static>> {
    match control {
        "sbBridgesFileReadOnly" => Some(crate::icons::main(ui, crate::icons::main::READ_ONLY)),
        "sbAutoSelUniqueByNodeType" => Some(crate::icons::menu(ui, crate::icons::menu::NODES)),
        _ => None,
    }
}

/// The control of a single value, over its whole place.
fn control(ui: &mut egui::Ui, field: &Field, v: &mut toml::Value) -> bool {
    match field.kind {
        Kind::Bool => {
            let mut on = v.as_bool().unwrap_or(false);
            let changed = if let Some(image) = switch_image(ui, field.control) {
                ui.spacing_mut().button_padding = egui::vec2(2.0, 2.0);
                let face = egui::Button::image(image).selected(on).min_size(ui.max_rect().size());
                let clicked = ui.add(face).on_hover_text(label_of(field)).clicked();
                on ^= clicked;
                clicked
            } else {
                let response = page::checkbox(ui, &mut on, &label_of(field));
                if field.path == "network.use_exit_chain" {
                    // String 710 of the original names a button that is a panel here.
                    let hint = tr("gui.exit_proxy.hint", "Local SOCKS5 port: application → Tor → selected proxy → Internet. The proxies are listed on the Proxy panel.");
                    response.on_hover_text(hint).changed()
                } else {
                    response.changed()
                }
            };
            if changed {
                *v = toml::Value::Boolean(on);
            }
            changed
        }
        Kind::Int { min, max } => {
            let mut n = v.as_integer().unwrap_or(min);
            let changed = page::spin(ui, &mut n, min..=max);
            if changed {
                *v = toml::Value::Integer(n.clamp(min, max));
            }
            changed
        }
        Kind::Text | Kind::Multiline => {
            let mut text = v.as_str().unwrap_or_default().to_owned();
            let changed = page::edit(ui, &mut text, &hint_text(field.hint_id)).changed();
            if changed {
                *v = toml::Value::String(text);
            }
            changed
        }
        Kind::Choice { list_id, choices } => {
            let current = v.as_str().unwrap_or_default();
            let mut index = choices.iter().position(|c| *c == current).unwrap_or(0);
            let changed = page::combo(ui, &mut index, &choice_labels(list_id, choices));
            if changed {
                *v = toml::Value::String(choices[index].to_owned());
            }
            changed
        }
    }
}

/// A `TMemo` whose lines are stored as one comma-separated value.
fn multiline(ui: &mut egui::Ui, field: &Field, v: &mut toml::Value) -> bool {
    let mut text = v.as_str().unwrap_or_default().replace(',', "\n");
    let changed = special::memo(ui, field.path, &mut text, &hint_text(field.hint_id), false, |_| true);
    if changed {
        *v = toml::Value::String(text.replace('\n', ","));
    }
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
