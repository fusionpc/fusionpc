//! A card with a heading band and rows under it, each row parted from the one above by a line, as
//! the Overview's "What fills the system drive" and "Startup". The heading may carry a link at its
//! right that opens the page the card comes from. [`fold`] is a card that is one line until opened,
//! and [`heading`] names a group of cards.

use eframe::egui::{self, CornerRadius, Pos2, Sense, Stroke, Ui, Vec2};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;

/// The space at the left of the heading and each row, and at the right.
pub const SIDE: f32 = 18.0;
pub const END: f32 = 12.0;

/// Where a card keeps its own height (what its heading and rows take) and the height it is asked
/// to stretch to.
fn natural_id(title: &str) -> egui::Id {
    egui::Id::NULL.with(("section-natural", title))
}
fn stretch_id(title: &str) -> egui::Id {
    egui::Id::NULL.with(("section-stretch", title))
}

/// The height the card titled `title` took on the last frame without stretching, if drawn.
pub fn natural_height(ctx: &egui::Context, title: &str) -> Option<f32> {
    ctx.data(|d| d.get_temp(natural_id(title)))
}

/// Asks the card titled `title` to stretch to `height` (empty space under its rows), so two
/// columns of cards end level; `None` stops it. Returns whether that changed anything.
pub fn stretch(ctx: &egui::Context, title: &str, height: Option<f32>) -> bool {
    let id = stretch_id(title);
    let before: Option<f32> = ctx.data(|d| d.get_temp(id));
    let changed = match (before, height) {
        (Some(a), Some(b)) => (a - b).abs() > 0.5,
        (None, None) => false,
        _ => true,
    };
    if changed {
        ctx.data_mut(|d| match height {
            Some(h) => {
                d.insert_temp(id, h);
            }
            None => d.remove::<f32>(id),
        });
    }
    changed
}

/// Draws the card: its heading, an optional link at the heading's right, then `body`, which adds
/// its rows through [`row`]. Returns whether the link was pressed.
pub fn section(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    title: &str,
    link: Option<&str>,
    body: impl FnOnce(&mut Ui, &mut Text),
) -> bool {
    let mut pressed = false;
    let frame = egui::Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(8));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        let ink = Ink::new(t.text, t.card);
        let (head, _) = ui.allocate_exact_size(Vec2::new(width, 50.0), Sense::hover());
        let size = text.measure(ui.ctx(), title, Role::BodyStrong, ink, None);
        text.paint(
            ui,
            Pos2::new(head.min.x + SIDE, head.center().y - size.y / 2.0),
            title,
            Role::BodyStrong,
            ink,
            None,
        );
        if let Some(link) = link {
            let blue = Ink::new(t.accent, t.card);
            let size = text.measure(ui.ctx(), link, Role::Body, blue, None);
            let at = Pos2::new(head.max.x - END - size.x, head.center().y - size.y / 2.0);
            let rect = egui::Rect::from_min_size(at, size);
            let response = ui.interact(
                rect,
                ui.scope_id().with(("section-link", title)),
                Sense::click(),
            );
            text.paint(ui, at, link, Role::Body, blue, None);
            if response.hovered() {
                ui.painter()
                    .hline(rect.x_range(), rect.max.y, Stroke::new(1.0, t.accent));
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, link));
            pressed = response.clicked();
        }
        let top = ui.min_rect().top();
        body(ui, text);
        let natural = ui.min_rect().bottom() - top;
        let ctx = ui.ctx().clone();
        ctx.data_mut(|d| d.insert_temp(natural_id(title), natural));
        let wanted: Option<f32> = ctx.data(|d| d.get_temp(stretch_id(title)));
        if let Some(wanted) = wanted
            && wanted > natural
        {
            ui.add_space(wanted - natural);
        }
    });
    pressed
}

/// One row of a section: a line above, then `contents` with the row's margins.
pub fn row<R>(ui: &mut Ui, t: &Theme, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    let (rule, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter().rect_filled(rule, 0.0, t.border);
    padded(ui, contents)
}

/// `contents` with a row's margins, and no line above.
fn padded<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: SIDE as i8,
            right: END as i8,
            top: 12,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui)
        })
        .inner
}

/// A row of icon, title and a line under it, with a link at its end; returns whether the link was
/// pressed. `look` puts the line in the caution colour.
#[allow(clippy::too_many_arguments)]
pub fn line(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    glyph: &str,
    title: &str,
    detail: &str,
    look: bool,
    link: Option<&str>,
) -> bool {
    row(ui, t, |ui| {
        line_in(ui, text, t, glyph, title, detail, look, link)
    })
}

/// The name of a group of cards, on the page itself, with a few quiet words at the right.
pub fn heading(ui: &mut Ui, text: &mut Text, t: &Theme, title: &str, right: &str) {
    let ink = Ink::new(t.text, t.window);
    let quiet = Ink::new(t.secondary, t.window);
    let size = text.measure(ui.ctx(), title, Role::BodyStrong, ink, None);
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), size.y + 8.0),
        Sense::hover(),
    );
    text.paint(ui, rect.min, title, Role::BodyStrong, ink, None);
    let aside = text.measure(ui.ctx(), right, Role::Caption, quiet, None);
    let at = Pos2::new(rect.max.x - aside.x, rect.min.y + (size.y - aside.y) / 2.0);
    text.paint(ui, at, right, Role::Caption, quiet, None);
    let said = if right.is_empty() {
        title.to_string()
    } else {
        format!("{title}, {right}")
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
}

/// A card that is one line until it is opened: icon, title, what it holds in a few words, and Show or
/// Hide; `body` adds its rows through [`row`] while it is open. Without `ready` there is nothing to
/// open yet.
#[allow(clippy::too_many_arguments)]
pub fn fold(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    glyph: &str,
    title: &str,
    (detail, look): (&str, bool),
    ready: bool,
    open: &mut bool,
    body: impl FnOnce(&mut Ui, &mut Text),
) {
    egui::Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let link = ready.then_some(if *open { "Hide" } else { "Show" });
            if padded(ui, |ui| {
                line_in(ui, text, t, glyph, title, detail, look, link)
            }) {
                *open = !*open;
            }
            if ready && *open {
                body(ui, text);
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn line_in(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    glyph: &str,
    title: &str,
    detail: &str,
    look: bool,
    link: Option<&str>,
) -> bool {
    let ctx = ui.ctx().clone();
    let width = ui.available_width();
    let ink = Ink::new(t.text, t.card);
    let quiet = Ink::new(if look { t.caution } else { t.secondary }, t.card);
    let blue = Ink::new(t.accent, t.card);
    let link_size = link.map_or(Vec2::ZERO, |l| {
        text.measure(&ctx, l, Role::Body, blue, None)
    });
    let words = (width - 20.0 - 14.0 - link_size.x - 14.0).max(60.0);
    let a = text.measure(&ctx, title, Role::Body, ink, Some(words));
    let b = text.measure(&ctx, detail, Role::Caption, quiet, Some(words));
    let height = (a.y + 2.0 + b.y).max(24.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    // The words are painted, so they are said here; the link says only what it does.
    let said = if detail.is_empty() {
        title.to_string()
    } else {
        format!("{title}: {detail}")
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
    let mid = rect.center().y;
    let icon = text.measure(&ctx, glyph, Role::IconLarge, ink, None);
    text.paint(
        ui,
        Pos2::new(rect.min.x, mid - icon.y / 2.0),
        glyph,
        Role::IconLarge,
        ink,
        None,
    );
    let x = rect.min.x + 20.0 + 14.0;
    let top = mid - (a.y + 2.0 + b.y) / 2.0;
    text.paint(ui, Pos2::new(x, top), title, Role::Body, ink, Some(words));
    text.paint(
        ui,
        Pos2::new(x, top + a.y + 2.0),
        detail,
        Role::Caption,
        quiet,
        Some(words),
    );
    let Some(link) = link else {
        return false;
    };
    let at = Pos2::new(rect.max.x - link_size.x, mid - link_size.y / 2.0);
    let hit = egui::Rect::from_min_size(at, link_size);
    let response = ui.interact(
        hit,
        ui.scope_id().with(("section-line", title)),
        Sense::click(),
    );
    text.paint(ui, at, link, Role::Body, blue, None);
    if response.hovered() {
        ui.painter()
            .hline(hit.x_range(), hit.max.y, Stroke::new(1.0, t.accent));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let name = format!("{link}: {title}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &name));
    response.clicked()
}
