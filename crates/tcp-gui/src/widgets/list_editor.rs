//! Addons.TMemo TextHint/WMPaste, its `EditMenu` and Functions memo sorting/validation.

use egui::{Color32, TextBuffer, TextFormat, Ui, text::LayoutJob};

use super::grid::natural_cmp;
use crate::i18n_shim::tr;

#[derive(Default)]
pub struct ListEditor {
    pub text: String,
}

pub fn normalize_paste(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\u{a0}', " ")
}

fn sorted(text: &str) -> String {
    let mut lines: Vec<_> = text.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
    lines.sort_by(|a, b| natural_cmp(a, b));
    lines.join("\n")
}

fn without_duplicates(text: &str) -> String {
    let mut seen = std::collections::HashSet::new();
    text.lines().map(str::trim).filter(|s| !s.is_empty() && seen.insert(*s)).collect::<Vec<_>>().join("\n")
}

impl ListEditor {
    /// Fills the space of `ui`. Lines do not wrap (`WordWrap = False`); sorting and cleaning
    /// are in the context menu.
    pub fn show(&mut self, ui: &mut Ui, id: &str, hint: &str, read_only: bool, validate: impl Fn(&str) -> bool) -> bool {
        let mut changed = false;
        let visuals = ui.visuals();
        let color = visuals.text_color();
        let error_bg = visuals.error_fg_color.gamma_multiply(0.18);
        let frame = egui::Frame::new()
            .fill(visuals.extreme_bg_color)
            .stroke(visuals.widgets.noninteractive.bg_stroke)
            .inner_margin(2);
        let font_id = egui::TextStyle::Monospace.resolve(ui.style());
        let mut layouter = |ui: &Ui, text: &dyn TextBuffer, _width: f32| {
            let mut job = LayoutJob::default();
            job.wrap.max_width = f32::INFINITY;
            for line in text.as_str().split_inclusive('\n') {
                let valid = line.trim().is_empty() || validate(line.trim());
                let format = TextFormat {
                    font_id: font_id.clone(),
                    color: if valid { color } else { Color32::from_rgb(225, 90, 85) },
                    background: if valid { Color32::TRANSPARENT } else { error_bg },
                    ..Default::default()
                };
                job.append(line, 0.0, format);
            }
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        let shown = if read_only { self.text.clone() } else { String::new() };
        let mut fixed = shown.as_str();
        let response = frame
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt(id)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let size = ui.available_size();
                        let buffer: &mut dyn TextBuffer = if read_only { &mut fixed } else { &mut self.text };
                        ui.add(
                            egui::TextEdit::multiline(buffer)
                                .id_salt(id)
                                .frame(egui::Frame::NONE)
                                .hint_text(egui::RichText::new(hint).monospace())
                                .desired_width(size.x)
                                .min_size(size)
                                .layouter(&mut layouter),
                        )
                    })
                    .inner
            })
            .inner;
        if read_only {
            return false;
        }
        if response.changed() {
            self.text = normalize_paste(&self.text);
            changed = true;
        }
        response.context_menu(|ui| {
            type Edit = fn(&str) -> String;
            let items: [(&str, &str, Edit); 3] = [
                ("525", "Sort", sorted),
                ("671", "Remove duplicates", without_duplicates),
                ("278", "Clear", |_| String::new()),
            ];
            for (id, text, edit) in items {
                if ui.button(tr(id, text)).clicked() {
                    self.text = edit(&self.text);
                    changed = true;
                    ui.close();
                }
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_windows_and_mac_lines_are_normalized() {
        assert_eq!(normalize_paste("a\r\nb\rc\u{a0}d"), "a\nb\nc d");
    }

    #[test]
    fn menu_edits_keep_the_lines() {
        assert_eq!(sorted("b10\n\n b2\na"), "a\nb2\nb10");
        assert_eq!(without_duplicates("b\na\n b\n"), "b\na");
    }
}
