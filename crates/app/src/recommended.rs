//! The Overview's "Recommended" card, as in the WinUI app (`fusionpc_core::recommend`): what costs
//! points, the most first, each with a bar in its colour, the points, why it matters and one
//! button; then, under "Worth a look", what costs nothing.

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Stroke, Ui, UiBuilder, Vec2};
use fusionpc_core::describe::plural;
use fusionpc_core::recommend::{Act, Recommendation};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::Button;

const SIDE: f32 = 18.0;
const GAP: f32 = 14.0;
const POINTS: f32 = 48.0;
/// The buttons' width: "Ignite" and "Open" fit in a button's least width.
const BUTTON: f32 = 96.0;

/// Draws the card; returns what the pressed button does.
pub fn show(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    rows: &[Recommendation],
    checking: bool,
    enabled: bool,
    level: impl Fn(i32) -> Color32,
) -> Option<Act> {
    let mut pressed = None;
    let ground = t.card;
    let ink = Ink::new(t.text, ground);
    let quiet = Ink::new(t.secondary, ground);
    let frame = egui::Frame::new()
        .fill(ground)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(8));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();

        // The heading, and how many things on the right.
        let (head, _) = ui.allocate_exact_size(Vec2::new(width, 50.0), egui::Sense::hover());
        let title = text.measure(ui.ctx(), "Recommended", Role::BodyStrong, ink, None);
        text.paint(
            ui,
            Pos2::new(head.min.x + SIDE, head.center().y - title.y / 2.0),
            "Recommended",
            Role::BodyStrong,
            ink,
            None,
        );
        if !rows.is_empty() {
            let count = plural(rows.len(), "thing", "things");
            let words = match rows.iter().filter(|r| r.in_ignite()).count() {
                0 => count,
                n => format!("{count} \u{b7} {n} in Ignite"),
            };
            let size = text.measure(ui.ctx(), &words, Role::Caption, quiet, None);
            text.paint(
                ui,
                Pos2::new(head.max.x - 12.0 - size.x, head.center().y - size.y / 2.0),
                &words,
                Role::Caption,
                quiet,
                None,
            );
        }

        let line = |ui: &mut Ui| {
            let (rule, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), egui::Sense::hover());
            ui.painter().rect_filled(rule, 0.0, t.border);
        };

        if rows.is_empty() {
            line(ui);
            let (glyph, title, why) = if checking {
                (
                    "\u{E895}",
                    "Checking this PC",
                    "What to do shows here as FusionPC finds it.",
                )
            } else {
                (
                    "\u{E73E}",
                    "Nothing to recommend",
                    "FusionPC keeps an eye on this PC.",
                )
            };
            plain_row(ui, text, t, width, glyph, title, why);
        }

        for (at, rec) in rows.iter().enumerate() {
            let after_scored = at
                .checked_sub(1)
                .and_then(|before| rows.get(before))
                .is_none_or(|before| before.lost > 0);
            if rec.lost == 0 && after_scored {
                line(ui);
                let (band, _) =
                    ui.allocate_exact_size(Vec2::new(width, 40.0), egui::Sense::hover());
                let size = text.measure(ui.ctx(), "Worth a look", Role::BodyStrong, quiet, None);
                text.paint(
                    ui,
                    Pos2::new(band.min.x + SIDE, band.center().y - size.y / 2.0),
                    "Worth a look",
                    Role::BodyStrong,
                    quiet,
                    None,
                );
            }
            line(ui);
            if let Some(act) = row(ui, text, t, width, rec, enabled, &level) {
                pressed = Some(act);
            }
        }
    });
    pressed
}

/// One row of the card: points, icon, title and why, "In Ignite", the button.
fn row(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    width: f32,
    rec: &Recommendation,
    enabled: bool,
    level: &impl Fn(i32) -> Color32,
) -> Option<Act> {
    let ground = t.card;
    let ink = Ink::new(t.text, ground);
    let quiet = Ink::new(t.secondary, ground);
    let ctx = ui.ctx().clone();
    let pill_words = "In Ignite";
    let pill = rec
        .in_ignite()
        .then(|| text.measure(&ctx, pill_words, Role::Caption, quiet, None) + Vec2::new(16.0, 4.0));
    let right = BUTTON + pill.map_or(0.0, |p| p.x + GAP);
    let words_at = SIDE + POINTS + GAP + 20.0 + GAP;
    let wrap = (width - words_at - GAP - right - 12.0).max(80.0);
    let title = text.measure(&ctx, &rec.title, Role::Body, ink, Some(wrap));
    let why = text.measure(&ctx, &rec.why, Role::Caption, quiet, Some(wrap));
    let height = (title.y + 2.0 + why.y).max(32.0) + 24.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let mid = rect.center().y;
    let painter = ui.painter();

    if rec.lost > 0 {
        let bar = Rect::from_min_size(
            Pos2::new(rect.min.x + SIDE, mid - 16.0),
            Vec2::new(4.0, 32.0),
        );
        painter.rect_filled(bar, 2.0, level(rec.lost));
        let points = format!("\u{2212}{}", rec.lost);
        let size = text.measure(&ctx, &points, Role::BodyStrong, quiet, None);
        text.paint(
            ui,
            Pos2::new(bar.max.x + 8.0, mid - size.y / 2.0),
            &points,
            Role::BodyStrong,
            quiet,
            None,
        );
    }
    let icon_at = rect.min.x + SIDE + POINTS + GAP;
    let icon = text.measure(&ctx, rec.glyph, Role::IconLarge, ink, None);
    text.paint(
        ui,
        Pos2::new(icon_at, mid - icon.y / 2.0),
        rec.glyph,
        Role::IconLarge,
        ink,
        None,
    );
    let top = mid - (title.y + 2.0 + why.y) / 2.0;
    let x = rect.min.x + words_at;
    text.paint(
        ui,
        Pos2::new(x, top),
        &rec.title,
        Role::Body,
        ink,
        Some(wrap),
    );
    text.paint(
        ui,
        Pos2::new(x, top + title.y + 2.0),
        &rec.why,
        Role::Caption,
        quiet,
        Some(wrap),
    );

    let button_left = rect.max.x - 12.0 - BUTTON;
    if let Some(size) = pill {
        let pill_rect = Rect::from_min_size(
            Pos2::new(button_left - GAP - size.x, mid - size.y / 2.0),
            size,
        );
        ui.painter().rect_stroke(
            pill_rect,
            10.0,
            Stroke::new(1.0, t.border),
            egui::StrokeKind::Inside,
        );
        text.paint(
            ui,
            pill_rect.min + Vec2::new(8.0, 2.0),
            pill_words,
            Role::Caption,
            quiet,
            None,
        );
    }
    let words = if rec.in_ignite() { "Ignite" } else { "Open" };
    let place = Rect::from_min_max(
        Pos2::new(button_left, rect.min.y),
        Pos2::new(rect.max.x - 12.0, rect.max.y),
    );
    let clicked = ui
        .scope_builder(
            UiBuilder::new()
                .max_rect(place)
                .layout(egui::Layout::left_to_right(egui::Align::Center))
                .id_salt(("recommended", &rec.title)),
            |ui| {
                Button::new(words)
                    .width(BUTTON)
                    .enabled(enabled)
                    .show(ui, text, t)
                    .clicked()
            },
        )
        .inner;
    clicked.then(|| rec.act.clone())
}

/// A row with no button: the list is empty.
fn plain_row(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    width: f32,
    glyph: &str,
    title: &str,
    why: &str,
) {
    let quiet = Ink::new(t.secondary, t.card);
    let ctx = ui.ctx().clone();
    let a = text.measure(&ctx, title, Role::Body, quiet, None);
    let b = text.measure(&ctx, why, Role::Caption, quiet, None);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(width, a.y + b.y + 26.0), egui::Sense::hover());
    let icon = text.measure(&ctx, glyph, Role::IconLarge, quiet, None);
    let mid = rect.center().y;
    text.paint(
        ui,
        Pos2::new(rect.min.x + SIDE, mid - icon.y / 2.0),
        glyph,
        Role::IconLarge,
        quiet,
        None,
    );
    let x = rect.min.x + SIDE + 20.0 + GAP;
    text.paint(
        ui,
        Pos2::new(x, mid - (a.y + b.y + 2.0) / 2.0),
        title,
        Role::Body,
        quiet,
        None,
    );
    text.paint(
        ui,
        Pos2::new(x, mid - (a.y + b.y + 2.0) / 2.0 + a.y + 2.0),
        why,
        Role::Caption,
        quiet,
        None,
    );
}
