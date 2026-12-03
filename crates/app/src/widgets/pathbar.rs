//! A folder's path as File Explorer's address bar shows it: each folder a flat link, `›`
//! between them, the last in bold. It is one line of fixed height that never scrolls: when the
//! path is too long, the folders after the drive fold into `…` (its tooltip is the whole path),
//! so what is below it never moves.

use eframe::egui::{self, Response, Sense, Ui, pos2, vec2};

use super::{Tooltip, focus_ring};
use crate::text::{Ink, Role, Text};
use crate::theme::Theme;

/// The bar's height, a button's.
pub const HEIGHT: f32 = 32.0;
const PAD_X: f32 = 6.0;
const SEPARATOR: &str = "\u{203a}";
const MORE: &str = "\u{2026}";

pub struct PathBar<'a> {
    /// Each folder's name and where it is, from the drive down.
    crumbs: &'a [(String, std::path::PathBuf)],
    enabled: bool,
}

impl<'a> PathBar<'a> {
    pub fn new(crumbs: &'a [(String, std::path::PathBuf)]) -> Self {
        Self {
            crumbs,
            enabled: true,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Draws the bar across the width there is; returns the folder clicked, if one was.
    pub fn show(self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<std::path::PathBuf> {
        let ctx = ui.ctx().clone();
        let ink = Ink::new(t.text, t.window);
        let quiet = Ink::new(t.secondary, t.window);
        let last = self.crumbs.len().saturating_sub(1);
        let role = |i: usize| {
            if i == last {
                Role::Subtitle
            } else {
                Role::Body
            }
        };
        let widths: Vec<f32> = self
            .crumbs
            .iter()
            .enumerate()
            .map(|(i, (label, _))| text.measure(&ctx, label, role(i), ink, None).x + 2.0 * PAD_X)
            .collect();
        let separator = text.measure(&ctx, SEPARATOR, Role::Body, quiet, None).x + 2.0;
        let more = text.measure(&ctx, MORE, Role::Body, quiet, None).x + 2.0 * PAD_X;
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
        let shown = fitting(&widths, separator, more, bar.width());
        // The folder shown takes what is left when even the shortest path is too wide; its name
        // is then cut with `…` and the tooltip says it whole.
        let mut widths = widths;
        let room = last_room(&widths, &shown, separator, more, bar.width());
        if let Some(width) = widths.get_mut(last) {
            *width = room;
        }
        let mut chosen = None;
        let mut x = bar.left();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar));
        for (n, item) in shown.iter().enumerate() {
            if n > 0 {
                let size = text.measure(&ctx, SEPARATOR, Role::Body, quiet, None);
                let at = pos2(x + 1.0, bar.center().y - size.y / 2.0);
                text.paint(&child, at, SEPARATOR, Role::Body, quiet, None);
                x += separator;
            }
            let rect = |w: f32| egui::Rect::from_min_size(pos2(x, bar.top()), vec2(w, HEIGHT));
            match item {
                None => {
                    let place = rect(more);
                    let response = child.allocate_rect(place, Sense::hover());
                    let size = text.measure(&ctx, MORE, Role::Body, quiet, None);
                    let at = place.center() - size / 2.0;
                    text.paint(&child, at, MORE, Role::Body, quiet, None);
                    if let Some((_, path)) = self.crumbs.last() {
                        let whole = path.display().to_string();
                        Tooltip::new(&whole).show(&child, &response, text, t);
                    }
                    x += more;
                }
                Some(i) => {
                    let (label, path) = &self.crumbs[*i];
                    let place = rect(widths[*i]);
                    if *i == last {
                        // Not a link: it is the folder shown. Read as its name.
                        let response = child.allocate_rect(place, Sense::hover());
                        let room = (place.width() - 2.0 * PAD_X).max(0.0);
                        let (said, cut) = text.fit(&ctx, label, Role::Subtitle, ink, room);
                        let size = text.measure(&ctx, &said, Role::Subtitle, ink, None);
                        let at = pos2(place.left() + PAD_X, place.center().y - size.y / 2.0);
                        text.paint(&child, at, &said, Role::Subtitle, ink, None);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Label, true, label)
                        });
                        if cut {
                            let whole = path.display().to_string();
                            Tooltip::new(&whole).show(&child, &response, text, t);
                        }
                    } else if link(&mut child, text, t, place, label, path, self.enabled).clicked()
                    {
                        chosen = Some(path.clone());
                    }
                    x += widths[*i];
                }
            }
        }
        chosen
    }
}

/// One folder of the path: its name, a hover fill, and "Go to …" for a screen reader.
fn link(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    place: egui::Rect,
    label: &str,
    path: &std::path::Path,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.allocate_rect(place, sense);
    let hovered = enabled && response.hovered();
    if hovered {
        ui.painter().rect_filled(place, 4.0, t.selected);
    }
    focus_ring(ui, &response, place, 4, t);
    let colour = if enabled { t.text } else { t.secondary };
    // The text is drawn on what is behind it: the hover fill while hovered.
    let ground = if hovered { t.selected } else { t.window };
    let ink = Ink::new(colour, ground);
    let size = text.measure(ui.ctx(), label, Role::Body, ink, None);
    let at = pos2(place.left() + PAD_X, place.center().y - size.y / 2.0);
    text.paint(ui, at, label, Role::Body, ink, None);
    let said = format!("Go to {}", path.display());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &said));
    response
}

/// How wide the last crumb may be: its own width, or what `shown` leaves of `room` when even
/// that is too wide (never less than nothing).
pub fn last_room(
    widths: &[f32],
    shown: &[Option<usize>],
    separator: f32,
    more: f32,
    room: f32,
) -> f32 {
    let Some(last) = widths.len().checked_sub(1) else {
        return 0.0;
    };
    let others: f32 = shown
        .iter()
        .filter(|k| **k != Some(last))
        .map(|k| k.map_or(more, |i| widths.get(i).copied().unwrap_or(0.0)))
        .sum::<f32>()
        + shown.len().saturating_sub(1) as f32 * separator;
    widths[last].min(room - others).max(0.0)
}

/// Which crumbs fit in `room`, given each one's width, the separator's and `…`'s: all of them
/// when they fit, else the drive, `…` (`None`) and as many of the last ones as fit, the last
/// always. In a bar too narrow even for that, the drive goes, then the `…`, and only the last
/// is left, leaving it some room.
pub fn fitting(widths: &[f32], separator: f32, more: f32, room: f32) -> Vec<Option<usize>> {
    let total = |kept: &[Option<usize>]| -> f32 {
        let gaps = kept.len().saturating_sub(1) as f32 * separator;
        kept.iter()
            .map(|k| k.map_or(more, |i| widths.get(i).copied().unwrap_or(0.0)))
            .sum::<f32>()
            + gaps
    };
    let n = widths.len();
    let Some(last) = n.checked_sub(1) else {
        return Vec::new();
    };
    let all: Vec<Option<usize>> = (0..n).map(Some).collect();
    if total(&all) <= room {
        return all;
    }
    // The drive, `…`, and as many of the last folders as fit whole.
    let folded = (2..n).map(|start| {
        [Some(0), None]
            .into_iter()
            .chain((start..n).map(Some))
            .collect::<Vec<_>>()
    });
    if let Some(kept) = folded.into_iter().find(|kept| total(kept) <= room) {
        return kept;
    }
    // Narrower still, the last is cut to the room left; anything before it goes first if it
    // would leave the last no room at all: the drive, then the `…`.
    let cut: Vec<Vec<Option<usize>>> = if n >= 3 {
        vec![vec![Some(0), None, Some(last)], vec![None, Some(last)]]
    } else if n == 2 {
        vec![vec![Some(0), Some(last)]]
    } else {
        Vec::new()
    };
    cut.into_iter()
        .find(|kept| total(&kept[..kept.len() - 1]) + separator < room)
        .unwrap_or_else(|| vec![Some(last)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_path_folds_after_the_drive_and_keeps_the_last_folders() {
        let widths = [30.0, 50.0, 50.0, 50.0, 80.0];
        assert_eq!(fitting(&widths, 10.0, 20.0, 1000.0).len(), 5, "all fit");
        // 30 + 20 + 50 + 80 and three separators: 210.
        assert_eq!(
            fitting(&widths, 10.0, 20.0, 210.0),
            [Some(0), None, Some(3), Some(4)]
        );
        assert_eq!(
            fitting(&widths, 10.0, 20.0, 100.0),
            [Some(0), None, Some(4)],
            "the drive and the last while they fit"
        );
        let two = [30.0, 900.0];
        let shown = fitting(&two, 10.0, 20.0, 600.0);
        assert_eq!(shown.len(), 2);
        assert_eq!(
            last_room(&two, &shown, 10.0, 20.0, 600.0),
            560.0,
            "a long last name is cut to the room left"
        );
        assert_eq!(
            last_room(
                &widths,
                &fitting(&widths, 10.0, 20.0, 1000.0),
                10.0,
                20.0,
                1000.0
            ),
            80.0
        );
        // Two crumbs in a bar too narrow for the drive and a separator: only the last.
        let tight = fitting(&two, 10.0, 20.0, 25.0);
        assert_eq!(tight, [Some(1)]);
        assert_eq!(last_room(&two, &tight, 10.0, 20.0, 25.0), 25.0);
        assert_eq!(fitting(&[900.0], 10.0, 20.0, 25.0), [Some(0)]);
        // A bar too narrow for the drive, `…` and the separators: only the last, in all of it.
        let narrow = fitting(&widths, 10.0, 20.0, 50.0);
        assert_eq!(narrow, [None, Some(4)], "the drive goes first");
        assert_eq!(last_room(&widths, &narrow, 10.0, 20.0, 50.0), 20.0);
        let narrower = fitting(&widths, 10.0, 20.0, 25.0);
        assert_eq!(narrower, [Some(4)]);
        assert_eq!(last_room(&widths, &narrower, 10.0, 20.0, 25.0), 25.0);
        assert!(fitting(&[], 10.0, 20.0, 100.0).is_empty());
    }
}
