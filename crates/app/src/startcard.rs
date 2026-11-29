//! The Overview's "Startup" card, as in the WinUI app: how long the last start took and the
//! average, how many startup apps slow it, and the last starts as bars from Windows' own log. The
//! dashed line is the time expected once the slow apps still switched on are stopped.

use eframe::egui::{Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};
use fusionpc_core::boot::BootState;
use fusionpc_core::describe::plural;

use crate::text::{Ink, Role, Text};
use crate::theme::{AREA_FINE, Theme};

/// What the card shows: the start-up log, how many startup apps are on, and the slow ones still on
/// (their seconds each).
pub struct Start<'a> {
    pub boot: &'a BootState,
    pub on: Option<usize>,
    pub slow: &'a [u64],
}

/// What the card asks for.
pub enum Go {
    Startup,
    RunAsAdmin,
}

pub fn show(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    start: &Start<'_>,
    elevated: bool,
) -> Option<Go> {
    let mut go = None;
    let linked = crate::widgets::section(
        ui,
        text,
        t,
        "Startup",
        Some("Startup apps"),
        |ui, text| {
            let (title, detail) = match start.boot {
                BootState::Ready(report) => match (report.latest(), report.average()) {
                    (Some(last), Some(average)) => (
                        format!("The last start took {} s", last.seconds),
                        format!("Average {average} s"),
                    ),
                    _ => (
                        "Start time".to_string(),
                        "Windows has not recorded a start yet.".to_string(),
                    ),
                },
                BootState::Reading => (
                    "Start time".to_string(),
                    "Reading Windows' start-up log\u{2026}".to_string(),
                ),
                BootState::NeedsAdmin => (
                    "Start time".to_string(),
                    "Windows keeps start times for administrators only.".to_string(),
                ),
                BootState::Unavailable => (
                    "Start time".to_string(),
                    "Windows would not say how long it takes to start.".to_string(),
                ),
            };
            let admin = (matches!(start.boot, BootState::NeedsAdmin) && !elevated)
                .then_some("Run as administrator");
            if crate::widgets::section::line(ui, text, t, "\u{E916}", &title, &detail, false, admin)
            {
                go = Some(Go::RunAsAdmin);
            }

            let ready = matches!(start.boot, BootState::Ready(_));
            let (title, detail, look) = match (ready, start.slow.len()) {
            (true, 0) => (
                "No startup app slows Windows down".to_string(),
                "FusionPC checks again at each start.".to_string(),
                false,
            ),
            (true, n) => (
                format!("{n} {}", if n == 1 { "app slows the start" } else { "apps slow the start" }),
                "Ignite can stop them starting with Windows; they still open when you start them."
                    .to_string(),
                true,
            ),
            (false, _) => (
                match start.on {
                    Some(on) => format!("{} with Windows", plural(on, "app starts", "apps start")),
                    None => "Startup apps".to_string(),
                },
                match start.boot {
                    BootState::Reading => "Reading Windows' start-up log\u{2026}",
                    BootState::NeedsAdmin => {
                        "Which of them slow the start is in Windows' start-up log, which it shows to administrators only."
                    }
                    _ => "Windows' start-up log would say which of them slow the start; it gives none on this PC.",
                }
                .to_string(),
                false,
            ),
        };
            crate::widgets::section::line(ui, text, t, "\u{E945}", &title, &detail, look, None);

            if let BootState::Ready(report) = start.boot
                && !report.boots.is_empty()
            {
                let mut seconds: Vec<u64> =
                    report.boots.iter().take(SHOWN).map(|b| b.seconds).collect();
                seconds.reverse();
                let slow: u64 = start.slow.iter().sum();
                let latest = seconds.last().copied().unwrap_or(0);
                let target = (slow > 0).then(|| latest.saturating_sub(slow).max(1));
                let count = seconds.len();
                let caption = match target {
                    Some(target) => format!(
                        "The last {count} starts, in seconds. Dashed line: about {target} s once the slow apps are stopped."
                    ),
                    None => format!("The last {count} starts, in seconds."),
                };
                crate::widgets::section::row(ui, t, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    bars(ui, text, t, &seconds, target);
                    let quiet = Ink::new(t.secondary, t.card);
                    let width = ui.available_width();
                    text.label(ui, &caption, Role::Caption, quiet, Some(width));
                });
            }
        },
    );
    if linked {
        go = Some(Go::Startup);
    }
    go
}

/// How many starts the chart shows. It always has room for this many, so a bar keeps its width
/// and the newest stays at the right however few starts Windows has recorded.
const SHOWN: usize = 10;

/// The slot a bar sits in, from the left, when `count` bars fill the last of [`SHOWN`] slots.
fn slot_of(index: usize, count: usize) -> usize {
    SHOWN.max(count).saturating_sub(count) + index
}

/// The bars, the newest at the right in full blue, each with its seconds over it.
fn bars(ui: &mut Ui, text: &mut Text, t: &Theme, seconds: &[u64], target: Option<u64>) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 110.0), Sense::hover());
    let label_room = 16.0;
    let base = rect.max.y - 1.0;
    let top_value = seconds
        .iter()
        .copied()
        .chain(target)
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    let y = |value: f32| base - (base - rect.min.y - label_room) * value / top_value;
    let slot = width / SHOWN.max(seconds.len()) as f32;
    let bar_w = (slot * 0.62).min(36.0);
    let quiet = Ink::new(t.secondary, t.card);
    let last = seconds.len().saturating_sub(1);
    let painter = ui.painter().clone();
    for (i, &value) in seconds.iter().enumerate() {
        let at = slot_of(i, seconds.len()) as f32;
        let alpha = if i == last { 255 } else { 89 };
        let [r, g, b, _] = crate::theme::DATA.to_array();
        let color = Color32::from_rgba_unmultiplied(r, g, b, alpha);
        let x = rect.min.x + slot * at + (slot - bar_w) / 2.0;
        let top = y(value as f32);
        if base - top > 1.0 {
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x, top), Pos2::new(x + bar_w, base)),
                CornerRadius {
                    nw: 3,
                    ne: 3,
                    sw: 0,
                    se: 0,
                },
                color,
            );
        }
        let words = value.to_string();
        let size = text.measure(ui.ctx(), &words, Role::Caption, quiet, None);
        let centre = rect.min.x + slot * (at + 0.5);
        text.paint(
            ui,
            Pos2::new(centre - size.x / 2.0, top - size.y - 1.0),
            &words,
            Role::Caption,
            quiet,
            None,
        );
    }
    painter.hline(
        rect.x_range(),
        base,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(128, 128, 128, 115)),
    );
    if let Some(target) = target {
        let line_y = y(target as f32);
        painter.extend(Shape::dashed_line(
            &[Pos2::new(rect.min.x, line_y), Pos2::new(rect.max.x, line_y)],
            Stroke::new(1.5, AREA_FINE),
            6.0,
            4.0,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn few_starts_sit_at_the_right_in_full_width_slots() {
        assert_eq!(slot_of(0, 3), 7);
        assert_eq!(slot_of(2, 3), SHOWN - 1);
        assert_eq!(slot_of(0, SHOWN), 0);
        assert_eq!(slot_of(0, 1), SHOWN - 1);
        // More than the chart is meant to hold: they still start at the left edge.
        assert_eq!(slot_of(0, SHOWN + 2), 0);
    }
}
