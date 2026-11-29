//! A card: the raised surface a group of text and controls sits on, as Windows 11's settings
//! cards. Text on it is drawn on `Theme::card`.

use eframe::egui::{CornerRadius, Frame, Margin, Stroke, Ui};

use crate::theme::Theme;

/// Draws `contents` on a card as wide as the column.
pub fn card<R>(ui: &mut Ui, t: &Theme, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(16));
    let mut prepared = frame.begin(ui);
    prepared
        .content_ui
        .set_width(prepared.content_ui.available_width());
    let out = contents(&mut prepared.content_ui);
    prepared.end(ui);
    out
}
