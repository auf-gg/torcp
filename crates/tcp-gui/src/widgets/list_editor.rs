//! Addons.TMemo TextHint/WMPaste and Functions memo sorting/validation.

use egui::{Color32, FontId, TextFormat, Ui, text::LayoutJob};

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

impl ListEditor {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: &str,
        hint: &str,
        validate: impl Fn(&str) -> bool,
    ) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui.button(tr("525", "Sort")).clicked() {
                let mut lines: Vec<_> = self
                    .text
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                lines.sort_by(|a, b| natural_cmp(a, b));
                self.text = lines.join("\n");
                changed = true;
            }
            if ui.button(tr("671", "Remove duplicates")).clicked() {
                let mut seen = std::collections::HashSet::new();
                self.text = self
                    .text
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && seen.insert((*s).to_owned()))
                    .collect::<Vec<_>>()
                    .join("\n");
                changed = true;
            }
            if ui.button(tr("278", "Clear")).clicked() {
                self.text.clear();
                changed = true;
            }
        });
        let color = ui.visuals().text_color();
        let error_bg = ui.visuals().error_fg_color.gamma_multiply(0.18);
        let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| {
            let mut job = LayoutJob::default();
            job.wrap.max_width = width;
            for line in text.as_str().split_inclusive('\n') {
                let valid = line.trim().is_empty() || validate(line.trim());
                job.append(
                    line,
                    0.0,
                    TextFormat {
                        font_id: FontId::monospace(13.0),
                        color: if valid {
                            color
                        } else {
                            Color32::from_rgb(225, 90, 85)
                        },
                        background: if valid {
                            Color32::TRANSPARENT
                        } else {
                            error_bg
                        },
                        ..Default::default()
                    },
                );
            }
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        let response = ui.add(
            egui::TextEdit::multiline(&mut self.text)
                .id_salt(id)
                .hint_text(hint)
                .desired_rows(8)
                .desired_width(f32::INFINITY)
                .layouter(&mut layouter),
        );
        if response.changed() {
            self.text = normalize_paste(&self.text);
            changed = true;
        }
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
}
