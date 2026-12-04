//! Addons.TUpDown/TCheckBox/TComboBox reset semantics, split buttons and ellipsis hints.

use egui::{Response, Ui};

pub fn split_button(ui: &mut Ui, text: &str, menu: impl FnOnce(&mut Ui)) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let clicked = ui.button(text).clicked();
        ui.menu_button("▾", menu);
        clicked
    })
    .inner
}

pub fn number_edit(
    ui: &mut Ui,
    value: &mut i32,
    range: std::ops::RangeInclusive<i32>,
    default: i32,
) -> Response {
    let mut response = ui.add(egui::DragValue::new(value).range(range.clone()).speed(1));
    if response.secondary_clicked() || response.middle_clicked() {
        *value = default.clamp(*range.start(), *range.end());
        response.mark_changed();
    }
    response
}

pub fn reset_checkbox(ui: &mut Ui, value: &mut bool, text: String, default: bool) -> Response {
    let mut response = ui.checkbox(value, text);
    if response.secondary_clicked() || response.middle_clicked() {
        *value = default;
        response.mark_changed();
    }
    response
}

pub fn reset_combo(
    ui: &mut Ui,
    id: &str,
    value: &mut usize,
    options: &[String],
    default: usize,
) -> Response {
    let mut response = egui::ComboBox::from_id_salt(id)
        .selected_text(options.get(*value).cloned().unwrap_or_default())
        .show_ui(ui, |ui| {
            let mut changed = false;
            for (index, text) in options.iter().enumerate() {
                changed |= ui.selectable_value(value, index, text).changed();
            }
            changed
        });
    if response.inner == Some(true) {
        response.response.mark_changed();
    }
    if response.response.secondary_clicked() || response.response.middle_clicked() {
        *value = default.min(options.len().saturating_sub(1));
        response.response.mark_changed();
    }
    response.response
}

pub fn labeled_hint(ui: &mut Ui, label: String, hint: String) -> Response {
    ui.label(label).on_hover_text(hint)
}

pub fn ellipsis_label(ui: &mut Ui, text: impl Into<String>) -> Response {
    let text = text.into();
    ui.add(egui::Label::new(&text).truncate())
        .on_hover_text(text)
}
