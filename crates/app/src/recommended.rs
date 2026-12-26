//! The Overview's "Recommended" list (`fusionpc_core::recommend`): what costs points, the most first,
//! then what is only worth a look. Each row says what to do, why, the points it brings back, and has
//! one button.

use eframe::egui::{self, CornerRadius, Pos2, Rect, Stroke, Ui, UiBuilder, Vec2};
use fusionpc_core::describe::plural;
use fusionpc_core::recommend::{Act, Recommendation};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::Button;

const SIDE: f32 = 18.0;
const GAP: f32 = 14.0;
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
) -> Option<Act> {
    let mut pressed = None;
    let ground = t.card;
    let count = match rows.iter().filter(|r| r.in_ignite()).count() {
        _ if rows.is_empty() => String::new(),
        0 => plural(rows.len(), "thing", "things"),
        n => format!(
            "{} \u{b7} {n} in Ignite",
            plural(rows.len(), "thing", "things")
        ),
    };
    crate::widgets::section::heading(ui, text, t, "Recommended", &count);
    let frame = egui::Frame::new()
        .fill(ground)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(8));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();

        let line = |ui: &mut Ui| {
            let (rule, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), egui::Sense::hover());
            ui.painter().rect_filled(rule, 0.0, t.border);
        };

        if rows.is_empty() {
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
            if at > 0 {
                line(ui);
            }
            if let Some(act) = row(ui, text, t, width, rec, enabled) {
                pressed = Some(act);
            }
        }
    });
    pressed
}

/// One row of the card: icon, what to do and why, the points it brings back, the button.
fn row(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    width: f32,
    rec: &Recommendation,
    enabled: bool,
) -> Option<Act> {
    let ground = t.card;
    let ink = Ink::new(t.text, ground);
    let quiet = Ink::new(t.secondary, ground);
    let ctx = ui.ctx().clone();
    let gain = rec.gain().unwrap_or_default();
    let gain_size = text.measure(&ctx, &gain, Role::Caption, quiet, None);
    let right = BUTTON + gain_size.x + GAP;
    let words_at = SIDE + 20.0 + GAP;
    let wrap = (width - words_at - GAP - right - 12.0).max(80.0);
    let title = text.measure(&ctx, &rec.title, Role::Body, ink, Some(wrap));
    let why = text.measure(&ctx, &rec.why, Role::Caption, quiet, Some(wrap));
    let height = (title.y + 2.0 + why.y).max(32.0) + 24.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let said = match rec.gain() {
        Some(gain) => format!("{}, {gain}: {}", rec.title, rec.why),
        None => format!("{}: {}", rec.title, rec.why),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
    let mid = rect.center().y;
    let icon_at = rect.min.x + SIDE;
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
    text.paint(
        ui,
        Pos2::new(button_left - GAP - gain_size.x, mid - gain_size.y / 2.0),
        &gain,
        Role::Caption,
        quiet,
        None,
    );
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
