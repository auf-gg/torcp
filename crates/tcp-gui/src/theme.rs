//! LoadThemesList/LoadStyle: native egui visuals, accent presets and DPI-aware zoom.

use egui::{Color32, Context};
use serde::{Deserialize, Serialize};

use crate::i18n_shim::tr;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub dark: bool,
    pub accent: usize,
    pub zoom: f32,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            dark: false,
            accent: 0,
            zoom: 1.0,
        }
    }
}

impl Theme {
    pub fn apply(&self, ctx: &Context) {
        let colors = [
            Color32::from_rgb(30, 125, 205),
            Color32::from_rgb(135, 85, 185),
            Color32::from_rgb(35, 150, 115),
        ];
        let mut visuals = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        let accent = colors[self.accent.min(colors.len() - 1)];
        visuals.selection.bg_fill = accent.gamma_multiply(if self.dark { 0.6 } else { 0.25 });
        visuals.selection.stroke.color = if self.dark {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        visuals.widgets.active.bg_fill = accent;
        visuals.hyperlink_color = accent;
        ctx.set_visuals(visuals);
        ctx.set_zoom_factor(self.zoom.clamp(0.75, 2.0));
    }

    pub fn menu(&mut self, ui: &mut egui::Ui) {
        let previous = self.clone();
        ui.checkbox(&mut self.dark, tr("gui.dark", "Dark theme"));
        for (i, name) in ["Blue", "Violet", "Green"].iter().enumerate() {
            ui.selectable_value(&mut self.accent, i, tr(&format!("gui.accent.{i}"), name));
        }
        ui.add(egui::Slider::new(&mut self.zoom, 0.75..=2.0).text(tr("gui.zoom", "Zoom")));
        if *self != previous {
            self.apply(ui.ctx());
        }
    }
}
