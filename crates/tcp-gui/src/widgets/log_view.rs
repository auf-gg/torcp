//! Main.paLog, FindDialogFind and bounded append-only logging.

use std::collections::VecDeque;

use egui::{Color32, Ui};

use crate::{i18n_shim::tr, widgets::helpers::toggle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Notice,
    Warn,
    Error,
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub time: String,
    pub level: LogLevel,
    pub text: String,
}

pub struct LogView {
    pub lines: VecDeque<LogLine>,
    pub limit: usize,
    pub autoscroll: bool,
    pub word_wrap: bool,
    pub search: String,
    pub separators: bool,
    found: Option<usize>,
    scroll_to_match: bool,
}

impl Default for LogView {
    fn default() -> Self {
        Self {
            lines: VecDeque::new(),
            limit: 10_000,
            autoscroll: true,
            word_wrap: false,
            search: String::new(),
            separators: true,
            found: None,
            scroll_to_match: false,
        }
    }
}

impl LogView {
    pub fn append(&mut self, line: LogLine) {
        self.lines.push_back(line);
        while self.lines.len() > self.limit {
            self.lines.pop_front();
        }
        self.found = None;
    }

    pub fn find_next(&mut self) -> Option<usize> {
        if self.search.is_empty() || self.lines.is_empty() {
            self.found = None;
            return None;
        }
        let start = self.found.map_or(0, |i| i + 1);
        let query = self.search.to_lowercase();
        self.found = (0..self.lines.len())
            .map(|i| (start + i) % self.lines.len())
            .find(|&i| self.lines[i].text.to_lowercase().contains(&query));
        self.scroll_to_match = self.found.is_some();
        self.found
    }

    pub fn show(&mut self, ui: &mut Ui) {
        self.show_with(ui, |_| {});
    }

    /// As [`show`](Self::show); `extra` adds controls to the toolbar from its right end.
    pub fn show_with(&mut self, ui: &mut Ui, extra: impl FnOnce(&mut Ui)) {
        let height = (ui.available_height() - 33.0).max(60.0);
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| self.lines(ui));
        ui.separator();
        ui.horizontal(|ui| {
            use crate::icons::main as icon;
            toggle(ui, icon::AUTO_SCROLL, &mut self.autoscroll, &tr("294", "Autoscroll"));
            toggle(ui, icon::WORD_WRAP, &mut self.word_wrap, &tr("300", "Word wrap"));
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .desired_width(160.0)
                    .hint_text(tr("423", "Find…")),
            );
            if edit.changed() {
                self.found = None;
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.find_next();
                edit.request_focus();
            }
            let copy = crate::icons::menu_button(ui, crate::icons::menu::COPY);
            if copy.on_hover_text(tr("228", "Copy")).clicked() {
                ui.ctx().copy_text(
                    self.lines
                        .iter()
                        .map(|l| format!("{} [{:?}] {}", l.time, l.level, l.text))
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), extra);
        });
    }

    fn lines(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let row_height = 15.0;
        let mut scroll = egui::ScrollArea::both()
            .id_salt("log-scroll")
            .auto_shrink([false, false])
            .stick_to_bottom(self.autoscroll && !self.scroll_to_match);
        if self.scroll_to_match && !self.word_wrap {
            scroll = scroll.vertical_scroll_offset(self.found.unwrap_or(0) as f32 * row_height);
        }
        let lines = &self.lines;
        let found = self.found;
        let separators = self.separators;
        let draw = |ui: &mut Ui, index: usize, wrap: bool| {
            let line = &lines[index];
            let color = match line.level {
                LogLevel::Error => ui.visuals().error_fg_color,
                LogLevel::Warn => ui.visuals().warn_fg_color,
                LogLevel::Debug => ui.visuals().weak_text_color(),
                _ => ui.visuals().text_color(),
            };
            if separators && index > 0 && lines[index - 1].level != line.level {
                let y = ui.cursor().top();
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    y,
                    egui::Stroke::new(0.5, ui.visuals().widgets.noninteractive.bg_stroke.color),
                );
            }
            let text =
                egui::RichText::new(format!("{} [{:?}] {}", line.time, line.level, line.text))
                    .monospace()
                    .color(color)
                    .background_color(if found == Some(index) {
                        ui.visuals().selection.bg_fill
                    } else {
                        Color32::TRANSPARENT
                    });
            let label = egui::Label::new(text).selectable(true);
            let response = ui.add(if wrap { label.wrap() } else { label.extend() });
            if self.scroll_to_match && wrap && found == Some(index) {
                response.scroll_to_me(Some(egui::Align::Center));
            }
        };
        if self.word_wrap {
            // shortcut: wrapped rows have variable heights; virtualize if 10k wrapped lines become slow.
            scroll.show(ui, |ui| {
                for i in 0..lines.len() {
                    draw(ui, i, true);
                }
            });
        } else {
            scroll.show_rows(ui, row_height, lines.len(), |ui, range| {
                for i in range {
                    ui.allocate_ui(egui::vec2(ui.available_width(), row_height), |ui| {
                        draw(ui, i, false)
                    });
                }
            });
        }
        self.scroll_to_match = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_log_and_find_wrap() {
        let mut view = LogView {
            limit: 2,
            ..Default::default()
        };
        for text in ["discard", "Bootstrapped 100%", "Ready"] {
            view.append(LogLine {
                time: String::new(),
                level: LogLevel::Notice,
                text: text.into(),
            });
        }
        assert_eq!(view.lines.len(), 2);
        view.search = "BOOT".into();
        assert_eq!(view.find_next(), Some(0));
        assert_eq!(view.find_next(), Some(0));
        view.search = "absent".into();
        assert_eq!(view.find_next(), None);
    }
}
