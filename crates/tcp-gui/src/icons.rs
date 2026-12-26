//! The image lists of `TorControlPanel.icons.res` (`lsButtons`, `lsMain`, `lsMenus`,
//! `lsFlags`), uploaded once per egui context. The PNG strips in `assets/icons` are the
//! original resources (MIT, abysshint & contributors; see `assets/icons/LICENSE`).
//!
//! As `SetIconsColor` does, light visuals take the `*_DARK` strips (black glyphs) and
//! dark visuals the `*_LIGHT` ones (white glyphs).

use std::sync::Arc;

use egui::{ColorImage, Context, Id, Image, Rect, TextureHandle, TextureOptions, Ui, Vec2, load::SizedTexture, pos2, vec2};

/// `lsButtons` (20×20): main page buttons.
pub mod button {
    pub const START: usize = 0;
    pub const CONNECTING: usize = 1;
    pub const STOP: usize = 2;
    pub const CHANGE_CIRCUIT: usize = 3;
    pub const OPTIONS: usize = 4;
    pub const LOG: usize = 5;
    pub const RELAYS: usize = 6;
    pub const STATUS: usize = 7;
    pub const CIRCUITS: usize = 8;
    pub const DECREASE_FORM: usize = 9;
    pub const STAY_ON_TOP: usize = 10;
    /// Not in `lsButtons`: drawn by `tools/gen_icon.py`.
    pub const PROXY: usize = 11;
}

/// The application icon, a shield that glows in the colour of the connection state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shield {
    Stopped,
    Connecting,
    Running,
    Error,
}

impl Shield {
    pub fn of(status: &crate::view_model::ClientStatus) -> Self {
        use crate::view_model::ConnectionState as S;
        match status.state {
            _ if status.failed => Self::Error,
            S::Stopped => Self::Stopped,
            S::Connecting(_) => Self::Connecting,
            S::Running => Self::Running,
        }
    }

    /// `size`×`size` pixels.
    pub fn image(self, size: u32) -> image::RgbaImage {
        let png: &[u8] = match self {
            Self::Stopped => include_bytes!("../assets/icons/shield-stopped.png"),
            Self::Connecting => include_bytes!("../assets/icons/shield-connecting.png"),
            Self::Running => include_bytes!("../assets/icons/shield-running.png"),
            Self::Error => include_bytes!("../assets/icons/shield-error.png"),
        };
        // Embedded assets, decoded by a test.
        let image = image::load_from_memory_with_format(png, image::ImageFormat::Png).unwrap_or_default();
        image::imageops::resize(&image.to_rgba8(), size, size, image::imageops::FilterType::Lanczos3)
    }
}

/// `lsMain` (16×16): options tabs and grid headers.
pub mod main {
    pub const GENERAL: usize = 0;
    pub const NETWORK: usize = 1;
    pub const FILTER: usize = 2;
    pub const SERVER: usize = 3;
    pub const HIDDEN_SERVICES: usize = 4;
    pub const OTHER: usize = 5;
    pub const FLAG: usize = 6;
    pub const ENTRY: usize = 7;
    pub const MIDDLE: usize = 8;
    pub const EXIT: usize = 9;
    pub const EXCLUDE: usize = 10;
    pub const LISTS: usize = 12;
    pub const SORT_ASC: usize = 13;
    pub const SORT_DESC: usize = 14;
    pub const BYTES_READ: usize = 15;
    pub const BYTES_WRITTEN: usize = 16;
    pub const HS_STATE: usize = 17;
    pub const READ_ONLY: usize = 11;
    pub const PASSWORD: usize = 21;
    pub const WORD_WRAP: usize = 22;
    pub const AUTO_SCROLL: usize = 23;
    pub const SAFE_LOGGING: usize = 24;
    pub const LINES_LIMIT: usize = 25;
}

/// `lsMenus` (16×16): popup menu items.
pub mod menu {
    pub const SETTINGS: usize = 11;
    pub const COPY: usize = 12;
    pub const SAVE: usize = 14;
    pub const DELETE: usize = 17;
    pub const RESET: usize = 18;
    pub const INSERT: usize = 19;
    pub const OPEN_IN_BROWSER: usize = 25;
    pub const NODES: usize = 31;
    pub const OPEN_FOLDER: usize = 39;
}

const BUTTON: [usize; 2] = [20, 20];
const SMALL: [usize; 2] = [16, 16];
const FLAG: [usize; 2] = [20, 13];

/// Widest texture row: a strip is folded into rows so that no texture side exceeds the
/// 2048 px egui allows by default (`lsFlags` is 5040 px wide).
const ATLAS_WIDTH: usize = 1024;

struct Strip {
    texture: TextureHandle,
    cell: Vec2,
    count: usize,
    per_row: usize,
    rows: usize,
}

impl Strip {
    fn load(ctx: &Context, name: &str, png: &[u8], cell: [usize; 2]) -> Self {
        const RGBA: usize = 4;
        let [w, h] = cell;
        // Embedded assets, decoded by a test; on failure draw nothing rather than fail.
        let strip = image::load_from_memory_with_format(png, image::ImageFormat::Png)
            .map(|decoded| decoded.to_rgba8())
            .inspect_err(|e| tracing::error!("icons: {name}: {e}"))
            .ok();
        let (stride, height, count) = strip
            .as_ref()
            .map_or((w, h, 1), |s| (s.width() as usize, s.height() as usize, (s.width() as usize / w).max(1)));
        let per_row = (ATLAS_WIDTH / w).clamp(1, count);
        let rows = count.div_ceil(per_row);
        let mut atlas = vec![0u8; per_row * w * rows * h * RGBA];
        if let Some(strip) = &strip {
            let src = strip.as_raw();
            for i in 0..count {
                let (ax, ay) = ((i % per_row) * w, (i / per_row) * h);
                for y in 0..h.min(height) {
                    let from = (y * stride + i * w) * RGBA;
                    let to = ((ay + y) * per_row * w + ax) * RGBA;
                    atlas[to..to + w * RGBA].copy_from_slice(&src[from..from + w * RGBA]);
                }
            }
        }
        let atlas = ColorImage::from_rgba_unmultiplied([per_row * w, rows * h], &atlas);
        let texture = ctx.load_texture(name, atlas, TextureOptions::LINEAR);
        Self { texture, cell: vec2(w as f32, h as f32), count, per_row, rows }
    }

    fn image(&self, index: usize) -> Image<'static> {
        let index = index.min(self.count - 1);
        let (col, row) = ((index % self.per_row) as f32, (index / self.per_row) as f32);
        let (cols, rows) = (self.per_row as f32, self.rows as f32);
        Image::new(SizedTexture::new(self.texture.id(), self.cell))
            .uv(Rect::from_min_max(pos2(col / cols, row / rows), pos2((col + 1.0) / cols, (row + 1.0) / rows)))
    }
}

struct Icons {
    buttons: [Strip; 2],
    main: [Strip; 2],
    menus: [Strip; 2],
    /// White, tinted with the text colour.
    proxy: Strip,
    flags: Strip,
}

macro_rules! strip {
    ($ctx:expr, $name:literal, $cell:expr) => {
        Strip::load($ctx, $name, include_bytes!(concat!("../assets/icons/", $name, ".png")), $cell)
    };
}

impl Icons {
    fn load(ctx: &Context) -> Self {
        Self {
            buttons: [strip!(ctx, "ICON_BUTTONS_DARK", BUTTON), strip!(ctx, "ICON_BUTTONS_LIGHT", BUTTON)],
            main: [strip!(ctx, "ICON_MAIN_DARK", SMALL), strip!(ctx, "ICON_MAIN_LIGHT", SMALL)],
            menus: [strip!(ctx, "ICON_MENUS_DARK", SMALL), strip!(ctx, "ICON_MENUS_LIGHT", SMALL)],
            proxy: strip!(ctx, "proxy", BUTTON),
            flags: strip!(ctx, "ICON_FLAGS", FLAG),
        }
    }

    fn get(ctx: &Context) -> Arc<Self> {
        let id = Id::unique("tcp-gui-icons");
        if let Some(icons) = ctx.data(|d| d.get_temp::<Arc<Self>>(id)) {
            return icons;
        }
        let icons = Arc::new(Self::load(ctx));
        ctx.data_mut(|d| d.insert_temp(id, icons.clone()));
        icons
    }
}

fn shade(ui: &Ui) -> usize {
    usize::from(ui.visuals().dark_mode)
}

/// A 20×20 `lsButtons` icon for the current visuals.
pub fn button(ui: &Ui, index: usize) -> Image<'static> {
    let icons = Icons::get(ui.ctx());
    if index == button::PROXY {
        let color = if ui.visuals().dark_mode { egui::Color32::WHITE } else { egui::Color32::BLACK };
        return icons.proxy.image(0).tint(color);
    }
    icons.buttons[shade(ui)].image(index)
}

/// A 16×16 `lsMain` icon for the current visuals.
pub fn main(ui: &Ui, index: usize) -> Image<'static> {
    Icons::get(ui.ctx()).main[shade(ui)].image(index)
}

/// A 16×16 `lsMenus` icon for the current visuals.
pub fn menu(ui: &Ui, index: usize) -> Image<'static> {
    Icons::get(ui.ctx()).menus[shade(ui)].image(index)
}

/// A small image-only button with an `lsMenus` icon, the same as the matching menu item.
pub fn menu_button(ui: &mut Ui, index: usize) -> egui::Response {
    let image = menu(ui, index);
    ui.add(egui::Button::image(image).small())
}

/// The 20×13 `lsFlags` flag of a two-letter country code (`CountryCodes` order).
pub fn flag(ctx: &Context, code: &str) -> Option<Image<'static>> {
    let id = tcp_core::model::country_id(code)?;
    Some(Icons::get(ctx).flags.image(usize::from(id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_strips_decode_with_the_expected_cell_counts() {
        let ctx = Context::default();
        let icons = Icons::load(&ctx);
        for (strip, count) in [
            (&icons.buttons[0], 11),
            (&icons.buttons[1], 11),
            (&icons.main[0], 26),
            (&icons.main[1], 26),
            (&icons.menus[0], 83),
            (&icons.menus[1], 83),
            (&icons.proxy, 1),
            (&icons.flags, tcp_core::model::MAX_COUNTRIES),
        ] {
            assert_eq!(strip.count, count);
        }
        // The centre of the shield glows in the colour of the state.
        let glow = |shield: Shield| shield.image(64).get_pixel(32, 33).0;
        let [r, g, b, a] = glow(Shield::Running);
        assert!(g > r && g > b && a == 255);
        let [r, g, b, a] = glow(Shield::Error);
        assert!(r > g && r > b && a == 255);
    }

    #[test]
    fn every_country_code_has_a_flag() {
        let ctx = Context::default();
        for code in tcp_core::model::COUNTRY_CODES {
            assert!(flag(&ctx, code).is_some(), "{code}");
        }
    }
}
