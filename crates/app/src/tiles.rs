//! The Overview's three status tiles, as in the WinUI app: the system drive, updates and security.
//! Low and wide, as Settings Home's: the icon at the left, the name and a line beside it, amber
//! when it wants a look. Each opens its page.

use eframe::egui::{self, CornerRadius, Pos2, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;

/// One tile.
pub struct Tile<'a> {
    pub glyph: &'a str,
    pub title: &'a str,
    pub detail: &'a str,
    pub look: bool,
}

const GAP: f32 = 8.0;
const PAD: f32 = 14.0;

/// Draws the tiles side by side, sharing the width; returns the one clicked.
pub fn show(ui: &mut Ui, text: &mut Text, t: &Theme, tiles: &[Tile<'_>]) -> Option<usize> {
    let count = tiles.len().max(1) as f32;
    let width = (ui.available_width() - GAP * (count - 1.0)) / count;
    let words = width - PAD * 2.0 - 24.0 - PAD;
    let ctx = ui.ctx().clone();
    let ink = Ink::new(t.text, t.card);
    let quiet = Ink::new(t.secondary, t.card);
    let caution = Ink::new(t.caution, t.card);
    // All as tall as the tallest.
    let height = tiles
        .iter()
        .map(|tile| {
            text.measure(&ctx, tile.title, Role::BodyStrong, ink, Some(words))
                .y
                + 2.0
                + text
                    .measure(&ctx, tile.detail, Role::Caption, quiet, Some(words))
                    .y
        })
        .fold(0.0, f32::max)
        + PAD * 2.0;
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for (at, tile) in tiles.iter().enumerate() {
            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
            let fill = if response.hovered() {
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
            let ink = Ink::new(t.text, fill);
            let line = if tile.look { caution } else { quiet };
            let line = Ink::new(line.color, fill);
            let icon = text.measure(&ctx, tile.glyph, Role::IconLarge, ink, None);
            let mid = rect.center().y;
            text.paint(
                ui,
                Pos2::new(rect.min.x + PAD, mid - icon.y / 2.0),
                tile.glyph,
                Role::IconLarge,
                ink,
                None,
            );
            let a = text.measure(&ctx, tile.title, Role::BodyStrong, ink, Some(words));
            let b = text.measure(&ctx, tile.detail, Role::Caption, line, Some(words));
            let x = rect.min.x + PAD + 24.0 + PAD;
            let top = mid - (a.y + 2.0 + b.y) / 2.0;
            text.paint(
                ui,
                Pos2::new(x, top),
                tile.title,
                Role::BodyStrong,
                ink,
                Some(words),
            );
            text.paint(
                ui,
                Pos2::new(x, top + a.y + 2.0),
                tile.detail,
                Role::Caption,
                line,
                Some(words),
            );
            let name = format!("{}: {}", tile.title, tile.detail);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            if response.clicked() {
                clicked = Some(at);
            }
        }
    });
    clicked
}
