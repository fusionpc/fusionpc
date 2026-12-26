//! The Overview's five area cards, under the reactor: each area's icon and name, its reading in a few
//! words, and a bar of the points it keeps. A card opens the page that deals with its area; pointing
//! at one lights its stretch of the reactor, and pointing at the reactor lights its card.

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;

/// One card.
pub struct Card<'a> {
    pub glyph: &'a str,
    pub title: &'a str,
    pub reading: String,
    /// The points it keeps, as the reactor shows them, and its colour; `None` while it is measured.
    pub kept: Option<(f32, Color32)>,
    /// What a screen reader and the tooltip say.
    pub explained: String,
}

/// What was pointed at and what was pressed.
#[derive(Default)]
pub struct Told {
    pub hovered: Option<usize>,
    pub pressed: Option<usize>,
}

const GAP: f32 = 8.0;
const PAD: f32 = 14.0;
/// The least width of a card: "17 of 18 protections on" in two lines at most.
const LEAST: f32 = 150.0;
const BAR: f32 = 4.0;

/// How many cards share a line in `room` points: all five, else three, two or one.
fn columns(room: f32) -> usize {
    [5, 3, 2]
        .into_iter()
        .find(|n| room >= *n as f32 * LEAST + (*n as f32 - 1.0) * GAP)
        .unwrap_or(1)
}

/// Draws the cards; `lit` is the one the reactor is pointed at. `of` is what an area is worth.
pub fn show(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    cards: &[Card<'_>],
    of: i32,
    lit: Option<usize>,
) -> Told {
    let mut told = Told::default();
    let ctx = ui.ctx().clone();
    let room = ui.available_width();
    let columns = columns(room);
    let width = (room - GAP * (columns as f32 - 1.0)) / columns as f32;
    let words = width - PAD * 2.0;
    let quiet = Ink::new(t.secondary, t.card);
    let ink = Ink::new(t.text, t.card);
    let head = text.measure(&ctx, "Ag", Role::BodyStrong, ink, None).y;
    // Two lines are kept for every reading, so nothing moves when one arrives; only a longer one
    // makes all the cards taller.
    let one = text.measure(&ctx, "Ag", Role::Caption, quiet, None).y;
    let reading = cards
        .iter()
        .map(|card| {
            text.measure(&ctx, &card.reading, Role::Caption, quiet, Some(words))
                .y
        })
        .fold(one * 2.0, f32::max);
    let height = PAD + head + 6.0 + reading + 8.0 + one + PAD - 2.0;
    let lines = cards.len().div_ceil(columns);
    let (all, _) = ui.allocate_exact_size(
        Vec2::new(
            room,
            lines as f32 * height + lines.saturating_sub(1) as f32 * GAP,
        ),
        Sense::hover(),
    );
    for (k, card) in cards.iter().enumerate() {
        let (line, column) = (k / columns, k % columns);
        let rect = Rect::from_min_size(
            all.min + Vec2::new(column as f32 * (width + GAP), line as f32 * (height + GAP)),
            Vec2::new(width, height),
        );
        let response = ui.interact(rect, ui.scope_id().with(("area-card", k)), Sense::click());
        let fill = if response.hovered() || lit == Some(k) {
            t.selected
        } else {
            t.card
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(8),
            fill,
            Stroke::new(1.0, t.border),
            StrokeKind::Inside,
        );
        crate::widgets::focus_ring(ui, &response, rect, 8, t);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                format!("{}: {}. {}", card.title, card.reading, card.explained),
            )
        });
        if response.hovered() {
            told.hovered = Some(k);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.hovered() || response.has_focus() {
            crate::widgets::Tooltip::new(&card.explained)
                .title(card.title)
                .silent()
                .show(ui, &response, text, t);
        }
        if response.clicked() {
            told.pressed = Some(k);
        }

        let ink = Ink::new(t.text, fill);
        let quiet = Ink::new(t.secondary, fill);
        let left = rect.min.x + PAD;
        let mut y = rect.min.y + PAD;
        let icon = text.measure(&ctx, card.glyph, Role::Icon, ink, None);
        let at = Pos2::new(left, y + (head - icon.y) / 2.0);
        text.paint(ui, at, card.glyph, Role::Icon, ink, None);
        let at = Pos2::new(left + 24.0, y);
        text.paint(ui, at, card.title, Role::BodyStrong, ink, None);
        y += head + 6.0;
        let at = Pos2::new(left, y);
        text.paint(ui, at, &card.reading, Role::Caption, quiet, Some(words));
        y += reading + 8.0;

        // The bar always has room for "20 / 20" beside it, so it keeps its length.
        let widest = format!("{of} / {of}");
        let widest = text.measure(&ctx, &widest, Role::Caption, quiet, None).x;
        let points = card.kept.map_or_else(
            || "\u{2026}".to_string(),
            |(kept, _)| format!("{} / {of}", kept.round()),
        );
        let size = text.measure(&ctx, &points, Role::Caption, quiet, None);
        let at = Pos2::new(rect.max.x - PAD - size.x, y);
        text.paint(ui, at, &points, Role::Caption, quiet, None);
        let track = Rect::from_min_size(
            Pos2::new(left, y + (one - BAR) / 2.0),
            Vec2::new((words - widest - 8.0).max(0.0), BAR),
        );
        ui.painter().rect_filled(track, BAR / 2.0, t.track);
        if let Some((kept, color)) = card.kept {
            // An area with nothing left still shows its colour, as a dot.
            let share = (kept / of.max(1) as f32).clamp(0.0, 1.0);
            let filled = (track.width() * share).max(BAR).min(track.width());
            let bar = Rect::from_min_size(track.min, Vec2::new(filled, BAR));
            ui.painter().rect_filled(bar, BAR / 2.0, color);
        }
    }
    told
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cards_share_a_line_while_each_keeps_its_room() {
        assert_eq!(columns(1000.0), 5);
        assert_eq!(columns(700.0), 3);
        assert_eq!(columns(400.0), 2);
        assert_eq!(columns(200.0), 1);
        assert_eq!(columns(0.0), 1);
        for room in 150..=1400 {
            let room = room as f32;
            let n = columns(room) as f32;
            assert!((room - GAP * (n - 1.0)) / n >= LEAST - 0.01, "{room}");
        }
    }
}
