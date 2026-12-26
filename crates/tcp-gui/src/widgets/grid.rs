//! TStringGrid, sgSort/GridSort/SortPrepare, GridKeyDown, FindInGridColumn, SaveRowID.

use std::{cmp::Ordering, collections::BTreeSet};

use egui::{Align, Key, Layout, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use serde::{Deserialize, Serialize};

pub type RowId = String;

#[derive(Clone, Copy, Debug)]
pub enum DataType {
    Integer,
    Text,
    Size,
    Params,
    Flags,
}

pub struct GridColumn {
    pub title: String,
    pub kind: DataType,
    pub align: Align,
    pub width: f32,
    /// Index of the row cell shown in this column; `None` = the column's position.
    /// Lets a caller drop columns without re-building the rows.
    pub field: Option<usize>,
    /// `lsMain` image shown in the header in place of the title, which becomes the hint.
    pub icon: Option<usize>,
}

impl GridColumn {
    pub fn new(title: String, kind: DataType, width: f32) -> Self {
        Self {
            title,
            kind,
            align: if matches!(kind, DataType::Integer | DataType::Size) {
                Align::RIGHT
            } else {
                Align::LEFT
            },
            width,
            field: None,
            icon: None,
        }
    }

    pub fn icon(mut self, icon: usize) -> Self {
        self.icon = Some(icon);
        self
    }

    fn cell<'r>(&self, row: &'r GridRow, position: usize) -> Option<&'r GridCell> {
        row.cells.get(self.field.unwrap_or(position))
    }
}

#[derive(Clone, Debug, Default)]
pub struct GridCell {
    pub text: String,
    /// Numeric sort key: bytes, parameter mask or flag mask, not the formatted label.
    pub number: Option<i128>,
    pub icon: Option<CellIcon>,
    pub hint: String,
}

impl From<String> for GridCell {
    fn from(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

impl GridCell {
    pub fn number(text: String, number: impl Into<i128>) -> Self {
        Self {
            text,
            number: Some(number.into()),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
pub enum CellIcon {
    Country(String),
    Glyph(String),
    /// A row of `lsMenus` images (router parameters).
    Menus(Vec<usize>),
    /// A row of `lsMain` images (node lists).
    Mains(Vec<usize>),
    Image {
        texture: egui::TextureId,
        size: egui::Vec2,
    },
}

#[derive(Clone, Debug)]
pub struct GridRow {
    pub id: RowId,
    pub cells: Vec<GridCell>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortDirection {
    #[default]
    None,
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct SortState {
    pub column: usize,
    pub direction: SortDirection,
}

/// Persist this alongside panel settings. Selection/focus use IDs, never row offsets.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GridState {
    pub sort: SortState,
    pub scroll_top_on_sort: bool,
    #[serde(skip)]
    pub selected: BTreeSet<RowId>,
    #[serde(skip)]
    pub focus: Option<RowId>,
    #[serde(skip)]
    anchor: Option<RowId>,
    #[serde(skip)]
    pub find_column: usize,
    #[serde(skip)]
    find_text: String,
    #[serde(skip)]
    find_time: f64,
    #[serde(skip)]
    order: Vec<usize>,
    #[serde(skip)]
    revision: Option<u64>,
    #[serde(skip)]
    scroll_to: Option<usize>,
}

impl GridState {
    pub fn cycle_sort(&mut self, column: usize) {
        self.sort.direction = if column != self.sort.column {
            SortDirection::Asc
        } else {
            match self.sort.direction {
                SortDirection::None => SortDirection::Asc,
                SortDirection::Asc => SortDirection::Desc,
                SortDirection::Desc => SortDirection::None,
            }
        };
        self.sort.column = column;
        self.revision = None;
        if self.scroll_top_on_sort {
            self.scroll_to = Some(0);
        }
    }

    pub fn select(&mut self, ids: &[&str], index: usize, ctrl: bool, shift: bool, multi: bool) {
        let Some(id) = ids.get(index) else { return };
        if shift && multi {
            let anchor = self
                .anchor
                .as_ref()
                .and_then(|anchor| ids.iter().position(|id| *id == anchor))
                .unwrap_or(index);
            if !ctrl {
                self.selected.clear();
            }
            self.selected.extend(
                ids[anchor.min(index)..=anchor.max(index)]
                    .iter()
                    .map(|s| (*s).to_owned()),
            );
        } else if ctrl && multi {
            if !self.selected.remove(*id) {
                self.selected.insert((*id).to_owned());
            }
            self.anchor = Some((*id).to_owned());
        } else {
            self.selected.clear();
            self.selected.insert((*id).to_owned());
            self.anchor = Some((*id).to_owned());
        }
        self.focus = Some((*id).to_owned());
    }

    pub fn refresh(&mut self, rows: &[GridRow], columns: &[GridColumn], revision: u64) {
        if self.revision == Some(revision) && self.order.len() == rows.len() {
            return;
        }
        let ids: BTreeSet<_> = rows.iter().map(|r| r.id.as_str()).collect();
        self.selected.retain(|id| ids.contains(id.as_str()));
        if self
            .focus
            .as_ref()
            .is_some_and(|id| !ids.contains(id.as_str()))
        {
            self.focus = None;
        }
        if self
            .anchor
            .as_ref()
            .is_some_and(|id| !ids.contains(id.as_str()))
        {
            self.anchor = None;
        }
        self.order = (0..rows.len()).collect();
        if self.sort.direction != SortDirection::None
            && let Some(column) = columns.get(self.sort.column)
        {
            let index = self.sort.column;
            self.order.sort_by(|&a, &b| {
                let ordering = compare_cells(
                    column.cell(&rows[a], index),
                    column.cell(&rows[b], index),
                    column.kind,
                );
                if self.sort.direction == SortDirection::Desc {
                    ordering.reverse()
                } else {
                    ordering
                }
            });
        }
        if self.scroll_to.is_none() {
            self.scroll_to = self
                .focus
                .as_ref()
                .and_then(|id| self.order.iter().position(|&i| rows[i].id == *id));
        }
        self.revision = Some(revision);
    }
}

pub fn compare_cells(a: Option<&GridCell>, b: Option<&GridCell>, kind: DataType) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => match kind {
            DataType::Text => natural_cmp(&a.text, &b.text),
            _ => a
                .number
                .or_else(|| a.text.parse().ok())
                .cmp(&b.number.or_else(|| b.text.parse().ok())),
        },
        _ => a.is_some().cmp(&b.is_some()),
    }
}

/// Compare arbitrary-length digit runs without integer overflow; Unicode text is case-insensitive.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut a, mut b) = (a.as_str(), b.as_str());
    while !a.is_empty() && !b.is_empty() {
        if a.as_bytes()[0].is_ascii_digit() && b.as_bytes()[0].is_ascii_digit() {
            let an = a.bytes().take_while(u8::is_ascii_digit).count();
            let bn = b.bytes().take_while(u8::is_ascii_digit).count();
            let (av, bv) = (
                a[..an].trim_start_matches('0'),
                b[..bn].trim_start_matches('0'),
            );
            let cmp = av.len().cmp(&bv.len()).then_with(|| av.cmp(bv));
            if cmp != Ordering::Equal {
                return cmp;
            }
            a = &a[an..];
            b = &b[bn..];
        } else {
            let (ac, bc) = (
                a.chars().next().expect("nonempty"),
                b.chars().next().expect("nonempty"),
            );
            let cmp = ac.cmp(&bc);
            if cmp != Ordering::Equal {
                return cmp;
            }
            a = &a[ac.len_utf8()..];
            b = &b[bc.len_utf8()..];
        }
    }
    a.len().cmp(&b.len())
}

/// Only visible rows are rendered. Increment `revision` whenever rows/cell values change.
pub struct DataGrid<'a> {
    pub id: &'a str,
    pub columns: &'a [GridColumn],
    pub rows: &'a [GridRow],
    pub revision: u64,
    pub multi_select: bool,
}

impl DataGrid<'_> {
    pub fn show(
        &self,
        ui: &mut Ui,
        state: &mut GridState,
        mut context_menu: impl FnMut(&mut Ui, &GridRow),
    ) {
        state.refresh(self.rows, self.columns, self.revision);
        let grid_id = ui.make_persistent_id(self.id);
        let focused = ui
            .interact(
                ui.available_rect_before_wrap(),
                grid_id,
                Sense::focusable_noninteractive(),
            )
            .has_focus();
        if focused {
            self.keyboard(ui, state);
        }
        // TStringGrid: a sunken field with a border.
        let visuals = ui.visuals();
        let frame = egui::Frame::new()
            .fill(visuals.extreme_bg_color)
            .stroke(visuals.widgets.noninteractive.bg_stroke)
            .inner_margin(1);
        frame.show(ui, |ui| egui::ScrollArea::horizontal()
            .id_salt((self.id, "horizontal"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    ui.set_min_width(
                        self.columns.iter().map(|c| c.width).sum::<f32>()
                            + ui.visuals().table.cell_margin.sum().x * self.columns.len() as f32,
                    );
                    let mut table = TableBuilder::new(ui)
                        .id_salt(self.id)
                        .striped(true)
                        .resizable(true)
                        .sense(Sense::click())
                        .cell_layout(Layout::left_to_right(Align::Center))
                        .min_scrolled_height(60.0);
                    for column in self.columns {
                        table =
                            table.column(Column::initial(column.width).at_least(35.0).clip(true));
                    }
                    if let Some(index) = state.scroll_to.take() {
                        table = table.scroll_to_row(index, Some(Align::Center));
                    }
                    let mut sort_clicked = None;
                    table
                        .header(19.0, |mut header| {
                            for (index, column) in self.columns.iter().enumerate() {
                                header.col(|ui| {
                                    let arrow = if state.sort.column == index {
                                        match state.sort.direction {
                                            SortDirection::None => "",
                                            SortDirection::Asc => " ↑",
                                            SortDirection::Desc => " ↓",
                                        }
                                    } else {
                                        ""
                                    };
                                    let title = match column.icon {
                                        Some(icon) => {
                                            ui.spacing_mut().item_spacing.x = 0.0;
                                            let image = crate::icons::main(ui, icon).sense(Sense::click());
                                            let clicked = ui.add(image).on_hover_text(&column.title).clicked();
                                            if clicked {
                                                sort_clicked = Some(index);
                                            }
                                            arrow.trim().to_owned()
                                        }
                                        None => format!("{}{arrow}", column.title),
                                    };
                                    let title = egui::Label::new(title).truncate().selectable(false);
                                    if ui.add(title.sense(Sense::click())).clicked() {
                                        sort_clicked = Some(index);
                                    }
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(18.0, state.order.len(), |mut row| {
                                let index = row.index();
                                let data = &self.rows[state.order[index]];
                                row.set_selected(state.selected.contains(&data.id));
                                for (col, column) in self.columns.iter().enumerate() {
                                    let (_, cell_response) = row.col(|ui| {
                                        if let Some(cell) = column.cell(data, col) {
                                            ui.with_layout(
                                                if column.align == Align::RIGHT {
                                                    Layout::right_to_left(Align::Center)
                                                } else {
                                                    Layout::left_to_right(Align::Center)
                                                        .with_main_align(column.align)
                                                },
                                                |ui| {
                                                    if let Some(icon) = &cell.icon {
                                                        paint_icon(ui, icon);
                                                    }
                                                    let response = ui.add(
                                                        egui::Label::new(&cell.text).truncate().selectable(false),
                                                    );
                                                    response.on_hover_text(
                                                        if cell.hint.is_empty() {
                                                            &cell.text
                                                        } else {
                                                            &cell.hint
                                                        },
                                                    );
                                                },
                                            );
                                        }
                                    });
                                    if cell_response.clicked() || cell_response.secondary_clicked()
                                    {
                                        state.find_column = col;
                                    }
                                }
                                let response = row.response();
                                if response.clicked() || response.secondary_clicked() {
                                    response.ctx.memory_mut(|m| m.request_focus(grid_id));
                                    let modifiers = response.ctx.input(|i| i.modifiers);
                                    if !response.secondary_clicked()
                                        || !state.selected.contains(&data.id)
                                    {
                                        let ids: Vec<_> = state
                                            .order
                                            .iter()
                                            .map(|&i| self.rows[i].id.as_str())
                                            .collect();
                                        state.select(
                                            &ids,
                                            index,
                                            modifiers.command,
                                            modifiers.shift,
                                            self.multi_select,
                                        );
                                    }
                                }
                                response.context_menu(|ui| context_menu(ui, data));
                            });
                        });
                    if let Some(col) = sort_clicked {
                        state.cycle_sort(col);
                    }
                });
            }));
    }

    fn keyboard(&self, ui: &mut Ui, state: &mut GridState) {
        let ids: Vec<_> = state
            .order
            .iter()
            .map(|&i| self.rows[i].id.as_str())
            .collect();
        if ids.is_empty() {
            return;
        }
        let (events, modifiers, now) = ui.input(|i| (i.events.clone(), i.modifiers, i.time));
        for event in events {
            let current = state
                .focus
                .as_ref()
                .and_then(|id| ids.iter().position(|v| *v == id))
                .unwrap_or(0);
            match event {
                egui::Event::Key {
                    key, pressed: true, ..
                } => {
                    let target = match key {
                        Key::ArrowUp => Some(current.saturating_sub(1)),
                        Key::ArrowDown => Some((current + 1).min(ids.len() - 1)),
                        Key::PageUp => Some(current.saturating_sub(15)),
                        Key::PageDown => Some((current + 15).min(ids.len() - 1)),
                        Key::Home => Some(0),
                        Key::End => Some(ids.len() - 1),
                        Key::ArrowLeft => {
                            state.find_column = state.find_column.saturating_sub(1);
                            None
                        }
                        Key::ArrowRight => {
                            state.find_column =
                                (state.find_column + 1).min(self.columns.len().saturating_sub(1));
                            None
                        }
                        Key::A if modifiers.command && self.multi_select => {
                            state.selected.extend(ids.iter().map(|s| (*s).to_owned()));
                            None
                        }
                        _ => None,
                    };
                    if let Some(target) = target {
                        if modifiers.command && !modifiers.shift {
                            state.focus = Some(ids[target].to_owned());
                        } else {
                            state.select(
                                &ids,
                                target,
                                modifiers.command,
                                modifiers.shift,
                                self.multi_select,
                            );
                        }
                        state.scroll_to = Some(target);
                    }
                }
                egui::Event::Copy => {
                    let text = state
                        .order
                        .iter()
                        .map(|&i| &self.rows[i])
                        .filter(|r| state.selected.contains(&r.id))
                        .map(|r| {
                            r.cells
                                .iter()
                                .map(|c| c.text.as_str())
                                .collect::<Vec<_>>()
                                .join("\t")
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    ui.ctx().copy_text(text);
                }
                egui::Event::Text(text) if !modifiers.command => {
                    if now - state.find_time > 1.0 {
                        state.find_text.clear();
                    }
                    state.find_text.push_str(&text.to_lowercase());
                    state.find_time = now;
                    if let Some(found) = (0..ids.len())
                        .map(|offset| (current + offset) % ids.len())
                        .find(|&index| {
                            self.columns
                                .get(state.find_column)
                                .and_then(|column| column.cell(&self.rows[state.order[index]], state.find_column))
                                .is_some_and(|c| {
                                    c.text.to_lowercase().starts_with(&state.find_text)
                                })
                        })
                    {
                        state.select(&ids, found, false, false, self.multi_select);
                        state.scroll_to = Some(found);
                    }
                }
                _ => {}
            }
        }
    }
}

fn paint_icon(ui: &mut Ui, icon: &CellIcon) {
    match icon {
        CellIcon::Image { texture, size } => {
            ui.image((*texture, *size));
        }
        CellIcon::Glyph(glyph) => {
            ui.label(glyph);
        }
        CellIcon::Menus(indices) | CellIcon::Mains(indices) => {
            ui.spacing_mut().item_spacing.x = 0.0;
            for &index in indices {
                let image = if matches!(icon, CellIcon::Menus(_)) {
                    crate::icons::menu(ui, index)
                } else {
                    crate::icons::main(ui, index)
                };
                ui.add(image);
            }
        }
        CellIcon::Country(code) => {
            // lsFlags; an unknown code shows as text.
            let response = match crate::icons::flag(ui.ctx(), code) {
                Some(flag) => ui.add(flag),
                None => {
                    let (rect, response) = ui.allocate_exact_size(egui::vec2(20.0, 13.0), Sense::hover());
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        code.to_uppercase(),
                        egui::FontId::proportional(10.0),
                        ui.visuals().text_color(),
                    );
                    response
                }
            };
            response.on_hover_text(code.to_uppercase());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_numbers_unicode_and_overflow() {
        assert_eq!(natural_cmp("Relay2", "relay10"), Ordering::Less);
        assert_eq!(natural_cmp("Узел2", "узел10"), Ordering::Less);
        assert_eq!(natural_cmp("a0002", "a2"), Ordering::Equal);
        assert_eq!(
            natural_cmp("9".repeat(80).as_str(), "1".repeat(81).as_str()),
            Ordering::Less
        );
    }

    #[test]
    fn numeric_types_use_raw_keys() {
        let a = GridCell::number("1 MiB".into(), 1_048_576_i64);
        let b = GridCell::number("900 KiB".into(), 921_600_i64);
        for kind in [
            DataType::Integer,
            DataType::Size,
            DataType::Params,
            DataType::Flags,
        ] {
            assert_eq!(compare_cells(Some(&a), Some(&b), kind), Ordering::Greater);
        }
    }

    #[test]
    fn ctrl_shift_and_single_selection() {
        let mut state = GridState::default();
        let ids = ["a", "b", "c", "d"];
        state.select(&ids, 1, false, false, true);
        state.select(&ids, 3, false, true, true);
        assert_eq!(state.selected.len(), 3);
        state.select(&ids, 2, true, false, true);
        assert!(!state.selected.contains("c"));
        state.select(&ids, 0, true, true, false);
        assert_eq!(state.selected, BTreeSet::from(["a".to_owned()]));
    }

    #[test]
    fn refresh_keeps_ids_and_none_restores_source_order() {
        let mut state = GridState::default();
        let rows: Vec<_> = ["relay10", "relay2", "relay1"]
            .iter()
            .map(|id| GridRow {
                id: (*id).into(),
                cells: vec![(*id).to_owned().into()],
            })
            .collect();
        let cols = [GridColumn::new("name".into(), DataType::Text, 100.0)];
        state.select(&["relay10", "relay2", "relay1"], 1, false, false, true);
        state.cycle_sort(0);
        state.refresh(&rows, &cols, 1);
        assert_eq!(state.order, [2, 1, 0]);
        assert!(state.selected.contains("relay2"));
        state.cycle_sort(0);
        state.refresh(&rows, &cols, 1);
        assert_eq!(state.order, [0, 1, 2]);
        state.cycle_sort(0);
        let mut rows = rows;
        rows.reverse();
        state.refresh(&rows, &cols, 2);
        assert_eq!(state.order, [0, 1, 2]);
        assert!(state.selected.contains("relay2"));
        rows.retain(|r| r.id != "relay2");
        state.refresh(&rows, &cols, 3);
        assert!(state.selected.is_empty());
        assert!(state.focus.is_none());
    }
}
