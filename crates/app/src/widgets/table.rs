//! A table, as PowerToys lists its utilities and as the lists that depend on what is on the PC
//! show (installed programs, updates, registry findings): every line inside one card, a hairline
//! between lines, 44 points tall, with column headings over the values. A heading that sorts is
//! a button: pressing it sorts by that column, pressing it again turns the order round, and an
//! arrow says which way it runs. In a narrow window the last columns go first, so the name keeps
//! room; a line's tooltip says all of it.

use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Id, Layout, Margin, Rect, Response, Sense, Stroke,
    StrokeKind, TextureId, Ui, UiBuilder, pos2, vec2,
};

use crate::text::{Ink, Role, Text};
use crate::theme::{Mode, Theme, mix};

/// Every line is this tall.
pub const LINE: f32 = 44.0;
/// How far the lines sit inside the card's edge, so their hover tint keeps rounded corners.
const INSET: f32 = 4.0;
/// The room inside a line, left and right, and between columns.
const PAD: f32 = 12.0;
const GAP: f32 = 12.0;
/// The check box's and the picture's columns.
const SLOT: f32 = 28.0;
/// The least room the name keeps; with less, columns are left out from the last, and when even
/// that is not enough the controls go on a second line, [`SECOND_LINE`] tall, under the name.
const MIN_NAME: f32 = 160.0;
const SECOND_LINE: f32 = 40.0;

/// A column after the name: its heading, its width, and whether it first sorts biggest or
/// newest first (sizes, dates) rather than A to Z.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub label: &'static str,
    pub width: f32,
    pub descending: bool,
}

impl Column {
    pub const fn new(label: &'static str, width: f32) -> Self {
        Self {
            label,
            width,
            descending: false,
        }
    }

    /// Sorts biggest or newest first the first time its heading is pressed.
    pub const fn descending(mut self) -> Self {
        self.descending = true;
        self
    }
}

/// The column a table is sorted by (0 is the name, then the columns in order) and whether its
/// usual order is turned round.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sorted {
    pub column: usize,
    pub reversed: bool,
}

impl Sorted {
    pub const fn by(column: usize) -> Self {
        Self {
            column,
            reversed: false,
        }
    }

    /// What pressing `column`'s heading does: sorts by it, or turns the order round.
    pub fn press(&mut self, column: usize) {
        if self.column == column {
            self.reversed = !self.reversed;
        } else {
            *self = Self::by(column);
        }
    }
}

/// What a line shows: its name, a value per column (missing ones show a dash), and what the
/// tooltip says.
pub struct Line<'a> {
    pub name: &'a str,
    pub values: Vec<String>,
    /// A picture in the picture's column, with the tile colour it sits on when it has one.
    pub picture: Option<(TextureId, Option<Color32>)>,
    /// A Segoe Fluent Icons glyph when there is no picture.
    pub glyph: &'a str,
    pub tip: &'a str,
    /// The line's check box, and whether it can be changed.
    pub check: Option<(&'a mut bool, bool)>,
}

/// A table's shape: which columns it has, and whether lines start with a check box and a
/// picture. Draw [`Table::heading`], then the lines inside [`Table::card`].
pub struct Table<'a> {
    id: &'a str,
    /// The first column's heading.
    first: &'a str,
    columns: &'a [Column],
    check: bool,
    picture: bool,
}

/// Where everything goes across a line, from its inner left edge.
#[derive(Clone, Debug, PartialEq)]
struct Places {
    check: Option<f32>,
    picture: Option<f32>,
    name: (f32, f32),
    /// The columns that fit, each with where it starts.
    columns: Vec<(usize, f32)>,
    /// The controls go on a second line.
    stacked: bool,
}

impl<'a> Table<'a> {
    pub fn new(id: &'a str, columns: &'a [Column]) -> Self {
        Self {
            id,
            first: "Name",
            columns,
            check: false,
            picture: false,
        }
    }

    /// The first column's heading, when "Name" is not the word.
    pub fn first(mut self, label: &'a str) -> Self {
        self.first = label;
        self
    }

    /// Lines start with a check box.
    pub fn check(mut self) -> Self {
        self.check = true;
        self
    }

    /// Lines have a picture (or a glyph) before the name.
    pub fn picture(mut self) -> Self {
        self.picture = true;
        self
    }

    fn memo(&self) -> Id {
        Id::NULL.with(("table-controls", self.id))
    }

    /// How wide the controls at the end of the lines were last time.
    fn controls(&self, ui: &Ui) -> f32 {
        ui.ctx()
            .data(|d| d.get_temp::<f32>(self.memo()))
            .unwrap_or(0.0)
    }

    /// The places across a line `inner` wide with `controls` points of controls at the end, or
    /// with the controls on a second line when beside them the name would keep too little.
    fn places(&self, inner: f32, controls: f32) -> Places {
        let beside = self.places_beside(inner, controls);
        if controls > 0.0 && beside.name.1 < MIN_NAME {
            Places {
                stacked: true,
                ..self.places_beside(inner, 0.0)
            }
        } else {
            beside
        }
    }

    fn places_beside(&self, inner: f32, controls: f32) -> Places {
        let mut x = 0.0;
        let check = self.check.then(|| {
            let at = x;
            x += SLOT + GAP / 2.0;
            at
        });
        let picture = self.picture.then(|| {
            let at = x;
            x += SLOT + GAP / 2.0;
            at
        });
        let end = if controls > 0.0 {
            inner - controls - GAP
        } else {
            inner
        };
        let mut shown = self.columns.len();
        let taken = |n: usize| -> f32 { self.columns[..n].iter().map(|c| c.width + GAP).sum() };
        while shown > 0 && end - x - taken(shown) < MIN_NAME {
            shown -= 1;
        }
        let name_end = end - taken(shown);
        let mut at = name_end + GAP;
        let columns = (0..shown)
            .map(|i| {
                let start = at;
                at += self.columns[i].width + GAP;
                (i, start)
            })
            .collect();
        Places {
            check,
            picture,
            name: (x, (name_end - x).max(0.0)),
            columns,
            stacked: false,
        }
    }

    /// The headings over the table. With `sorted`, each is a button that sorts by its column.
    /// With `all`, a box over the check boxes selects every line shown or clears them; it says
    /// whether it was pressed.
    pub fn heading(
        &self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        mut sorted: Option<&mut Sorted>,
        all: Option<(&mut bool, bool)>,
    ) -> bool {
        let width = ui.available_width();
        // Its own id: one table may show its headings over more than one card.
        let (rect, band) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
        let left = rect.left() + 1.0 + INSET + PAD;
        let inner = width - 2.0 * (1.0 + INSET + PAD);
        let places = self.places(inner, self.controls(ui));
        let mut toggled = false;
        if let (Some(at), Some((on, enabled))) = (places.check, all) {
            let cell = Rect::from_min_size(pos2(left + at, rect.top()), vec2(SLOT, rect.height()));
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(cell)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            toggled = super::CheckBox::new(on, "")
                .name("Select all shown")
                .ground(t.window)
                .enabled(enabled)
                .show(&mut child, text, t)
                .changed();
        }
        let mut cells = vec![(0, self.first, places.name.0, places.name.1)];
        for &(i, at) in &places.columns {
            let column = &self.columns[i];
            cells.push((i + 1, column.label, at, column.width));
        }
        for (index, label, at, room) in cells {
            let cell = Rect::from_min_size(pos2(left + at, rect.top()), vec2(room, rect.height()));
            // Up when the column runs A to Z (or smallest, oldest first) as shown.
            let arrow = sorted.as_deref().and_then(|s| {
                (s.column == index).then(|| {
                    if runs_descending(self.columns, *s) {
                        "\u{E70D}"
                    } else {
                        "\u{E70E}"
                    }
                })
            });
            let ink = Ink::new(t.secondary, t.window);
            let size = text.measure(ui.ctx(), label, Role::Caption, ink, None);
            let arrow_room = if arrow.is_some() { 16.0 } else { 0.0 };
            let hit = Rect::from_min_size(
                pos2(cell.left() - 6.0, cell.center().y - 12.0),
                vec2((size.x + arrow_room + 12.0).min(room + 6.0), 24.0),
            );
            let Some(sorted) = sorted.as_deref_mut() else {
                text.paint(
                    ui,
                    pos2(cell.left(), cell.center().y - size.y / 2.0),
                    label,
                    Role::Caption,
                    ink,
                    None,
                );
                continue;
            };
            let response = ui.interact(hit, band.id.with(("heading", index)), Sense::click());
            if response.hovered() || response.is_pointer_button_down_on() {
                let tint = if response.is_pointer_button_down_on() {
                    0.08
                } else {
                    0.05
                };
                ui.painter()
                    .rect_filled(hit, CornerRadius::same(4), mix(t.window, t.text, tint));
            }
            super::focus_ring(ui, &response, hit, 4, t);
            let ink = Ink::new(t.text, t.window);
            text.paint(
                ui,
                pos2(cell.left(), cell.center().y - size.y / 2.0),
                label,
                Role::Caption,
                ink,
                None,
            );
            if let Some(arrow) = arrow {
                let glyph = text.measure(ui.ctx(), arrow, Role::IconSmall, ink, None);
                let at = pos2(cell.left() + size.x + 6.0, cell.center().y - glyph.y / 2.0);
                text.paint(ui, at, arrow, Role::IconSmall, ink, None);
            }
            let said = format!("Sort by {label}");
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &said));
            if response.clicked() {
                sorted.press(index);
            }
        }
        toggled
    }

    /// The card the lines sit on.
    pub fn card<R>(&self, ui: &mut Ui, t: &Theme, lines: impl FnOnce(&mut Ui) -> R) -> R {
        let frame = Frame::new()
            .fill(t.card)
            .stroke(Stroke::new(1.0, t.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(INSET as i8));
        let mut prepared = frame.begin(ui);
        let content = &mut prepared.content_ui;
        content.set_width(content.available_width());
        content.spacing_mut().item_spacing.y = 0.0;
        // The widest controls this frame, for the next one's columns.
        content
            .ctx()
            .data_mut(|d| d.insert_temp(self.memo().with("now"), 0.0f32));
        let out = lines(content);
        prepared.end(ui);
        let now = ui
            .ctx()
            .data(|d| d.get_temp::<f32>(self.memo().with("now")))
            .unwrap_or(0.0);
        if (now - self.controls(ui)).abs() > 0.5 {
            // The columns were laid out for other controls: once more, with these.
            ui.ctx().request_repaint();
        }
        ui.ctx().data_mut(|d| d.insert_temp(self.memo(), now));
        out
    }

    /// One line, the `index`th in the card, with `controls` laid out from its right edge. Returns
    /// the line's response and what `controls` returned.
    pub fn line<R>(
        &self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        index: usize,
        line: Line<'_>,
        controls: impl FnOnce(&mut Ui, &mut Text) -> R,
    ) -> (Response, R) {
        let width = ui.available_width();
        // Laid out with last frame's controls, so the height is known before they are drawn.
        let places = self.places(width - 2.0 * PAD, self.controls(ui));
        let height = if places.stacked {
            LINE + SECOND_LINE
        } else {
            LINE
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        // The first line: the box, the picture, the name and the columns.
        let band = Rect::from_min_size(rect.min, vec2(width, LINE));
        let hovered = ui.rect_contains_pointer(rect);
        let fill = match (t.mode, hovered) {
            (Mode::HighContrast, _) | (_, false) => t.card,
            (_, true) => mix(t.card, t.text, 0.035),
        };
        if hovered {
            let stroke = if t.mode == Mode::HighContrast {
                Stroke::new(1.0, t.selected)
            } else {
                Stroke::NONE
            };
            ui.painter().rect(
                rect,
                CornerRadius::same(4),
                fill,
                stroke,
                StrokeKind::Inside,
            );
        }
        if index > 0 {
            let y = rect.top();
            ui.painter().line_segment(
                [pos2(rect.left() + 8.0, y), pos2(rect.right() - 8.0, y)],
                Stroke::new(1.0, t.border),
            );
        }
        super::highlight::row(ui, rect, line.name, t);
        let inside = band.shrink2(vec2(PAD, 0.0));
        let control_band = if places.stacked {
            Rect::from_min_max(
                pos2(inside.left(), band.bottom() - 4.0),
                pos2(inside.right(), rect.bottom() - 8.0),
            )
        } else {
            inside
        };
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(control_band)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let out = controls(&mut right, text);
        let used = right.min_rect().width();
        let now = self.memo().with("now");
        ui.ctx().data_mut(|d| {
            let widest = d.get_temp::<f32>(now).unwrap_or(0.0).max(used);
            d.insert_temp(now, widest);
        });
        let left = inside.left();
        let mid = band.center().y;
        if let (Some(at), Some((on, enabled))) = (places.check, line.check) {
            let cell = Rect::from_min_size(pos2(left + at, band.top()), vec2(SLOT, LINE));
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(cell)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let said = format!("Select {}", line.name);
            super::CheckBox::new(on, "")
                .name(&said)
                .ground(fill)
                .enabled(enabled)
                .show(&mut child, text, t);
        }
        if let Some(at) = places.picture {
            let center = pos2(left + at + SLOT / 2.0, mid);
            if let Some((picture, plate)) = line.picture {
                let square = Rect::from_center_size(center, vec2(24.0, 24.0));
                if let Some(plate) = plate {
                    ui.painter().rect_filled(square, 3.0, plate);
                }
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(picture, square, uv, Color32::WHITE);
            } else if !line.glyph.is_empty() {
                let ink = Ink::new(t.text, fill);
                let size = text.measure(ui.ctx(), line.glyph, Role::IconLarge, ink, None);
                let at = pos2(center.x - size.x / 2.0, mid - size.y / 2.0);
                text.paint(ui, at, line.glyph, Role::IconLarge, ink, None);
            }
        }
        let ctx = ui.ctx().clone();
        let mut cut = false;
        let mut cell = |text: &mut Text, value: &str, at: f32, room: f32, role, color| {
            let ink = Ink::new(color, fill);
            let (shown, was_cut) = text.fit(&ctx, value, role, ink, room);
            cut |= was_cut;
            let size = text.measure(&ctx, &shown, role, ink, None);
            text.paint(
                ui,
                pos2(left + at, mid - size.y / 2.0),
                &shown,
                role,
                ink,
                None,
            );
        };
        let (at, room) = places.name;
        cell(text, line.name, at, room, Role::Body, t.text);
        let mut spoken = line.name.to_string();
        for (i, value) in line.values.iter().enumerate() {
            let Some(column) = self.columns.get(i) else {
                break;
            };
            let value = if value.is_empty() { "\u{2014}" } else { value };
            if let Some(&(_, at)) = places.columns.iter().find(|(c, _)| *c == i) {
                cell(text, value, at, column.width, Role::Caption, t.secondary);
            }
            if value != "\u{2014}" {
                spoken.push_str(&format!(", {}: {value}", column.label));
            }
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &spoken));
        let hidden = places.columns.len() < self.columns.len();
        if !line.tip.is_empty() || cut || hidden {
            let body = if line.tip.is_empty() {
                spoken
                    .trim_start_matches(line.name)
                    .trim_start_matches(", ")
            } else {
                line.tip
            };
            super::Tooltip::new(body)
                .title(line.name)
                .silent()
                .show(ui, &response, text, t);
        }
        (response, out)
    }
}

/// Orders two values with what is known before what is not, whichever way the known ones go
/// (`descending` turns them round): what Windows does not report always comes last.
pub fn known_first<T: Ord>(a: Option<T>, b: Option<T>, descending: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering::{Equal, Greater, Less};
    match (a, b) {
        (Some(x), Some(y)) if descending => y.cmp(&x),
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Less,
        (None, Some(_)) => Greater,
        (None, None) => Equal,
    }
}

/// A column's order: its usual way (A to Z, or biggest and newest first for a descending
/// column), or turned round.
pub fn runs_descending(columns: &[Column], sorted: Sorted) -> bool {
    let descending = sorted
        .column
        .checked_sub(1)
        .and_then(|i| columns.get(i))
        .is_some_and(|c| c.descending);
    descending != sorted.reversed
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLUMNS: [Column; 3] = [
        Column::new("Publisher", 170.0),
        Column::new("Size", 90.0).descending(),
        Column::new("Installed", 100.0).descending(),
    ];

    #[test]
    fn pressing_a_heading_sorts_by_it_and_again_turns_it_round() {
        let mut sorted = Sorted::by(3);
        sorted.press(3);
        assert_eq!(
            sorted,
            Sorted {
                column: 3,
                reversed: true
            }
        );
        sorted.press(0);
        assert_eq!(sorted, Sorted::by(0));
    }

    #[test]
    fn tables_with_their_own_ids_keep_their_own_controls_width() {
        let ctx = egui::Context::default();
        let (programs, apps) = (Table::new("a", &COLUMNS), Table::new("b", &COLUMNS));
        let t = crate::theme::Theme::light(egui::Color32::BLUE);
        for _ in 0..3 {
            let mut out = ctx.run_pass(egui::RawInput::default(), |ctx| {
                egui::Area::new(egui::Id::unique("t")).show(ctx, |ui| {
                    for (table, wide) in [(&programs, 100.0f32), (&apps, 230.0)] {
                        table.card(ui, &t, |ui| {
                            let now = table.memo().with("now");
                            ui.ctx().data_mut(|d| d.insert_temp(now, wide));
                        });
                    }
                });
            });
            out.textures_delta.clear();
        }
        ctx.run_pass(egui::RawInput::default(), |ctx| {
            egui::Area::new(egui::Id::unique("t")).show(ctx, |ui| {
                assert_eq!(programs.controls(ui), 100.0);
                assert_eq!(apps.controls(ui), 230.0);
            });
        })
        .textures_delta
        .clear();
    }

    #[test]
    fn columns_go_from_the_last_so_the_name_keeps_room() {
        let table = Table::new("t", &COLUMNS).picture();
        let wide = table.places(900.0, 90.0);
        assert_eq!(wide.columns.len(), 3);
        assert!(wide.name.1 >= MIN_NAME);
        let narrow = table.places(500.0, 90.0);
        assert_eq!(narrow.columns.len(), 1, "{narrow:?}");
        assert!(narrow.name.1 >= MIN_NAME);
        let tiny = table.places(200.0, 90.0);
        assert!(tiny.columns.is_empty());
        // Every column starts after the one before it ends, and the last ends before the controls.
        let (last, at) = *wide.columns.last().expect("a column");
        assert!(at + COLUMNS[last].width <= 900.0 - 90.0 - GAP + 0.01);
        for pair in wide.columns.windows(2) {
            assert!(pair[0].1 + COLUMNS[pair[0].0].width < pair[1].1);
        }
    }

    #[test]
    fn what_is_not_known_comes_last_either_way() {
        use std::cmp::Ordering::{Greater, Less};
        assert_eq!(known_first(Some(1), Some(2), false), Less);
        assert_eq!(known_first(Some(1), Some(2), true), Greater);
        assert_eq!(known_first(None, Some(2), false), Greater);
        assert_eq!(known_first(None, Some(2), true), Greater);
        assert!(runs_descending(&COLUMNS, Sorted::by(2)));
        assert!(!runs_descending(
            &COLUMNS,
            Sorted {
                column: 2,
                reversed: true
            }
        ));
        assert!(!runs_descending(&COLUMNS, Sorted::by(0)));
    }

    #[test]
    fn controls_that_would_squeeze_the_name_go_on_a_second_line() {
        let table = Table::new("t", &COLUMNS).picture();
        assert!(!table.places(900.0, 90.0).stacked);
        let narrow = table.places(260.0, 90.0);
        assert!(narrow.stacked && narrow.columns.is_empty());
        assert!(narrow.name.1 > 200.0, "{narrow:?}");
        // No controls, no second line, however narrow.
        assert!(!table.places(120.0, 0.0).stacked);
    }

    #[test]
    fn the_check_box_and_picture_come_before_the_name() {
        let table = Table::new("t", &COLUMNS).check().picture();
        let places = table.places(900.0, 0.0);
        let (check, picture) = (places.check.expect("box"), places.picture.expect("picture"));
        assert!(check < picture && picture < places.name.0);
    }
}
