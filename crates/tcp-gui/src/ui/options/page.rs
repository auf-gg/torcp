//! A tab sheet of `pcOptions`: controls stand at their Main.dfm coordinates, so that a whole
//! tab is visible at once.

use egui::{Align, Button, Color32, Layout, Pos2, Rect, Response, Sense, Stroke, TextWrapMode, Ui, UiBuilder, Vec2, vec2};

use super::spec_types::Bounds;

/// Client size of a `pcOptions` tab sheet.
pub const SIZE: Vec2 = vec2(786.0, 474.0);

pub struct Page<'a> {
    pub ui: &'a mut Ui,
    origin: Pos2,
}

impl<'a> Page<'a> {
    /// Takes the space of a parent control of `size`.
    pub fn new(ui: &'a mut Ui, size: Vec2) -> Self {
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.style_mut().interaction.selectable_labels = false;
        Self { ui, origin: rect.min }
    }

    fn child(&mut self, b: Bounds, enabled: bool, layout: Layout) -> Ui {
        let min = self.origin + vec2(b.left.into(), b.top.into());
        let rect = Rect::from_min_size(min, vec2(b.width.into(), b.height.into()));
        let mut builder = UiBuilder::new().id_salt((b.left, b.top, b.width)).max_rect(rect).layout(layout);
        if !enabled {
            builder = builder.disabled();
        }
        let mut ui = self.ui.new_child(builder);
        ui.spacing_mut().interact_size.y = ui.spacing().interact_size.y.min(rect.height());
        ui
    }

    /// One control in its place.
    pub fn at<R>(&mut self, b: Bounds, enabled: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
        add(&mut self.child(b, enabled, Layout::left_to_right(Align::Center)))
    }

    /// Several rows in one place.
    pub fn area<R>(&mut self, b: Bounds, enabled: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
        add(&mut self.child(b, enabled, Layout::top_down(Align::Min)))
    }

    /// A `TLabel`: it keeps the edge it is aligned to and may be longer than in Main.dfm.
    pub fn label(&mut self, b: Bounds, right: bool, enabled: bool, text: &str) {
        let align = if right { Align::Max } else { Align::Min };
        let layout = if right { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) };
        self.child(b, enabled, layout).add(egui::Label::new(text).extend().halign(align));
    }

    /// A `TGroupBox`: the caption interrupts the top line of the frame.
    pub fn group(&mut self, b: Bounds, title: &str) {
        let visuals = self.ui.visuals();
        let (stroke, back, color) = (visuals.widgets.noninteractive.bg_stroke, visuals.panel_fill, visuals.text_color());
        let rect = Rect::from_min_size(
            self.origin + vec2(b.left.into(), f32::from(b.top) + 6.0),
            vec2(b.width.into(), f32::from(b.height) - 6.0),
        );
        let painter = self.ui.painter();
        painter.rect_stroke(rect, 3.0, stroke, egui::StrokeKind::Inside);
        let font = egui::TextStyle::Body.resolve(self.ui.style());
        let galley = painter.layout_no_wrap(title.to_owned(), font, color);
        let text = Rect::from_min_size(rect.left_top() + vec2(9.0, -galley.size().y / 2.0), galley.size());
        painter.rect_filled(text.expand2(vec2(3.0, 0.0)), 0.0, back);
        painter.galley(text.min, galley, color);
    }
}

fn text_width(ui: &Ui, text: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    ui.painter().layout_no_wrap(text.to_owned(), font, Color32::WHITE).size().x
}

/// A `TCheckBox`; a caption that does not fit is cut and shown in full as the hint.
pub fn checkbox(ui: &mut Ui, value: &mut bool, text: &str) -> Response {
    let room = ui.available_width() - ui.spacing().icon_width - ui.spacing().icon_spacing;
    let cut = text_width(ui, text) > room;
    ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
    let response = ui.checkbox(value, text);
    if cut { response.on_hover_text(text) } else { response }
}

/// A `TCheckBox` with `BiDiMode = bdRightToLeft`: the box stands right of its caption.
pub fn checkbox_right(ui: &mut Ui, value: &mut bool, text: &str) -> bool {
    let mut clicked = false;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        clicked = ui.checkbox(value, "").changed();
        let label = ui.add(egui::Label::new(text).truncate().sense(Sense::click()));
        if label.clicked() {
            *value = !*value;
            clicked = true;
        }
    });
    clicked
}

/// Numbers look like the other input fields, not like buttons.
fn input_visuals(ui: &mut Ui) {
    let visuals = ui.visuals_mut();
    let back = visuals.extreme_bg_color;
    visuals.widgets.inactive.weak_bg_fill = back;
    visuals.widgets.hovered.weak_bg_fill = back;
    visuals.widgets.active.weak_bg_fill = back;
}

/// A `TEdit` with its `TUpDown`, over the whole place.
pub fn spin(ui: &mut Ui, value: &mut i64, range: std::ops::RangeInclusive<i64>) -> bool {
    const ARROWS: f32 = 15.0;
    let before = *value;
    let rect = ui.max_rect();
    let (edit, arrows) = rect.split_left_right_at_x(rect.right() - ARROWS);
    ui.scope(|ui| {
        input_visuals(ui);
        ui.spacing_mut().button_padding.x = 2.0;
        ui.put(edit, egui::DragValue::new(value).range(range.clone()).min_size(edit.size()));
    });
    let (up, down) = arrows.split_top_bottom_at_y(arrows.center().y);
    for (half, step) in [(up, 1), (down, -1)] {
        let response = ui.interact(half, ui.scope_id().with(("spin", step)), Sense::click());
        let look = ui.style().interact(&response);
        ui.painter().rect(half.shrink(0.5), 1.0, look.weak_bg_fill, look.bg_stroke, egui::StrokeKind::Inside);
        let (c, d) = (half.center(), step as f32 * 1.5);
        let points = vec![c + vec2(-3.0, d), c + vec2(3.0, d), c + vec2(0.0, -d)];
        ui.painter().add(egui::Shape::convex_polygon(points, look.fg_stroke.color, Stroke::NONE));
        if response.clicked() {
            *value = (*value + step).clamp(*range.start(), *range.end());
        }
    }
    *value != before
}

/// A `csDropDownList` combobox over the whole place.
pub fn combo<T: AsRef<str>>(ui: &mut Ui, selected: &mut usize, items: &[T]) -> bool {
    let before = *selected;
    let size = ui.max_rect().size();
    ui.spacing_mut().interact_size.y = size.y;
    ui.spacing_mut().icon_width = 9.0;
    ui.spacing_mut().icon_spacing = 2.0;
    ui.spacing_mut().button_padding.x = 3.0;
    input_visuals(ui);
    egui::ComboBox::from_id_salt("combo")
        .width(size.x)
        .height(320.0)
        .truncate()
        .selected_text(items.get(*selected).map_or("", AsRef::as_ref))
        .show_ui(ui, |ui| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
            for (i, text) in items.iter().enumerate() {
                ui.selectable_value(selected, i, text.as_ref());
            }
        });
    *selected != before
}

/// A `TEdit` over the whole place.
pub fn edit(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    let size = ui.max_rect().size();
    ui.add_sized(size, egui::TextEdit::singleline(text).hint_text(hint).align(egui::Align2::LEFT_CENTER))
}

/// A `TMemo` for one value that is wrapped over several lines.
pub fn wrapped_edit(ui: &mut Ui, text: &mut String, hint: &str) -> bool {
    let size = ui.max_rect().size();
    let changed = egui::ScrollArea::vertical()
        .max_height(size.y)
        .show(ui, |ui| ui.add(egui::TextEdit::multiline(text).hint_text(hint).desired_width(size.x).min_size(size)).changed())
        .inner;
    if changed {
        *text = text.replace(['\r', '\n'], " ");
    }
    changed
}

/// A `TButton` over the whole place.
pub fn button(ui: &mut Ui, text: &str) -> bool {
    let size = ui.max_rect().size();
    ui.add(Button::new(text).truncate().min_size(size)).clicked()
}

/// A small `TSpeedButton`.
pub fn icon_button(ui: &mut Ui, image: egui::Image<'static>, hint: &str) -> Response {
    ui.spacing_mut().button_padding = vec2(2.0, 2.0);
    ui.add(Button::image(image).min_size(vec2(22.0, 21.0))).on_hover_text(hint)
}

/// A `TStringGrid` with row selection. A width of 0 takes the rest of the grid.
pub fn table(ui: &mut Ui, headers: &[String], widths: &[f32], rows: &[Vec<String>], selected: &mut usize) {
    use egui_extras::{Column, TableBuilder};
    let visuals = ui.visuals();
    let frame = egui::Frame::new()
        .fill(visuals.extreme_bg_color)
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .inner_margin(1);
    frame.show(ui, |ui| {
        let height = ui.available_height();
        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
        let mut table = TableBuilder::new(ui)
            .striped(true)
            .sense(Sense::click())
            .auto_shrink([false, false])
            .cell_layout(Layout::left_to_right(Align::Center))
            .min_scrolled_height(0.0)
            .max_scroll_height(height - 18.0);
        for width in widths {
            table = table.column(if *width > 0.0 { Column::exact(*width) } else { Column::remainder() }.clip(true));
        }
        table
            .header(18.0, |mut header| {
                for text in headers {
                    header.col(|ui| {
                        ui.add(egui::Label::new(text).truncate());
                    });
                }
            })
            .body(|body| {
                body.rows(17.0, rows.len(), |mut row| {
                    let index = row.index();
                    row.set_selected(index == *selected);
                    for text in &rows[index] {
                        row.col(|ui| {
                            ui.add(egui::Label::new(text).truncate().selectable(false));
                        });
                    }
                    if row.response().clicked() {
                        *selected = index;
                    }
                });
            });
    });
}
