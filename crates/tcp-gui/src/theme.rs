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

const ACCENTS: [&str; 3] = ["Blue", "Violet", "Green"];

/// Tahoma 8 pt of Main.dfm (`Font.Height = -11`).
const FONT_SIZE: f32 = 11.0;

/// Tahoma, where the system has it, and the metrics of the VCL controls in Main.dfm.
pub fn install_style(ctx: &Context) {
    use egui::{FontFamily, FontId, TextStyle, vec2};
    #[cfg(windows)]
    {
        let folder = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        if let Ok(mut bytes) = std::fs::read(std::path::Path::new(&folder).join(r"Fonts\tahoma.ttf")) {
            hide_bitmap_glyphs(&mut bytes);
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert("Tahoma".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "Tahoma".into());
            ctx.set_fonts(fonts);
        }
    }
    ctx.all_styles_mut(|style| {
        for (text, size, family) in [
            (TextStyle::Small, 10.0, FontFamily::Proportional),
            (TextStyle::Body, FONT_SIZE, FontFamily::Proportional),
            (TextStyle::Button, FONT_SIZE, FontFamily::Proportional),
            (TextStyle::Heading, 15.0, FontFamily::Proportional),
            (TextStyle::Monospace, FONT_SIZE, FontFamily::Monospace),
        ] {
            style.text_styles.insert(text, FontId::new(size, family));
        }
        let spacing = &mut style.spacing;
        spacing.item_spacing = vec2(5.0, 3.0);
        spacing.button_padding = vec2(5.0, 1.0);
        spacing.interact_size = vec2(24.0, 19.0);
        spacing.icon_width = 13.0;
        spacing.icon_width_inner = 7.0;
        spacing.icon_spacing = 4.0;
    });
}

/// egui draws the glyphs of a font with an `EBDT` table (bitmaps for small sizes, as in
/// Tahoma) like color emoji, without the text color. Renames that table; its new tag keeps
/// the table directory sorted.
#[cfg_attr(not(windows), allow(dead_code))]
fn hide_bitmap_glyphs(font: &mut [u8]) {
    let Some((header, records)) = font.split_at_mut_checked(12) else { return };
    let tables = u16::from_be_bytes([header[4], header[5]]);
    for record in records.as_chunks_mut::<16>().0.iter_mut().take(tables.into()) {
        if record.starts_with(b"EBDT") {
            record[3] = b't';
        }
    }
}

impl Theme {
    /// `LoadThemesList`: every accent in the light and the dark variant.
    pub fn names() -> Vec<String> {
        [("gui.light", "Light"), ("gui.dark_short", "Dark")]
            .iter()
            .flat_map(|(id, base)| {
                let base = tr(id, base);
                ACCENTS.iter().enumerate().map(move |(i, name)| format!("{base}, {}", tr(&format!("gui.accent.{i}"), name)))
            })
            .collect()
    }

    /// Position in [`names`](Self::names).
    pub fn index(&self) -> usize {
        usize::from(self.dark) * ACCENTS.len() + self.accent.min(ACCENTS.len() - 1)
    }

    pub fn select(&mut self, index: usize) {
        self.dark = index >= ACCENTS.len();
        self.accent = index % ACCENTS.len();
    }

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
        if !self.dark {
            // White buttons and boxes, as in the default style of the original.
            visuals.widgets.inactive.weak_bg_fill = Color32::WHITE;
            visuals.widgets.inactive.bg_fill = Color32::WHITE;
        }
        let accent = colors[self.accent.min(colors.len() - 1)];
        visuals.selection.bg_fill = accent.gamma_multiply(if self.dark { 0.6 } else { 0.25 });
        visuals.selection.stroke.color = if self.dark {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        visuals.widgets.active.bg_fill = accent;
        visuals.hyperlink_color = accent;
        // VCL-like controls: a thin border and nearly square corners.
        let border = visuals.widgets.noninteractive.bg_stroke;
        visuals.widgets.inactive.bg_stroke = border;
        visuals.table.cell_margin = egui::Margin::symmetric(3, 0);
        for widget in [
            &mut visuals.widgets.noninteractive,
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
            &mut visuals.widgets.open,
        ] {
            widget.corner_radius = 2.into();
            widget.expansion = 0.0;
        }
        // The chosen theme, not the one of the system.
        let theme = if self.dark { egui::Theme::Dark } else { egui::Theme::Light };
        ctx.set_theme(theme);
        ctx.set_visuals_of(theme, visuals);
        ctx.set_zoom_factor(self.zoom.clamp(0.75, 2.0));
    }

    pub fn menu(&mut self, ui: &mut egui::Ui) {
        let previous = self.clone();
        ui.checkbox(&mut self.dark, tr("gui.dark", "Dark theme"));
        for (i, name) in ACCENTS.iter().enumerate() {
            ui.selectable_value(&mut self.accent, i, tr(&format!("gui.accent.{i}"), name));
        }
        ui.add(egui::Slider::new(&mut self.zoom, 0.75..=2.0).text(tr("gui.zoom", "Zoom")));
        if *self != previous {
            self.apply(ui.ctx());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_bitmap_table_is_renamed() {
        let mut font = vec![0; 12];
        font[5] = 2;
        for tag in [b"EBDT", b"glyf", b"EBDT"] {
            font.extend_from_slice(tag);
            font.extend_from_slice(&[0; 12]);
        }
        hide_bitmap_glyphs(&mut font);
        assert_eq!([&font[12..16], &font[28..32]], [b"EBDt", b"glyf"]);
        // Not a table record: past the count of the header.
        assert_eq!(&font[44..48], b"EBDT");
        hide_bitmap_glyphs(&mut [0; 3]);
    }

    #[test]
    fn theme_names_and_positions_match() {
        let mut theme = Theme::default();
        for index in 0..Theme::names().len() {
            theme.select(index);
            assert_eq!(theme.index(), index);
        }
    }
}
