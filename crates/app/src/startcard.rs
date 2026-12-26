//! The Overview's "Startup" card: the last starts as bars from Windows' own log, their average, and
//! how many apps start with Windows. The dashed line is the time expected once the slow apps still
//! switched on are stopped. Without the log, why there is none, and Run as administrator when that
//! would show it.

use eframe::egui::{CornerRadius, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};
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
            let on = start
                .on
                .map(|on| format!("{} with Windows.", plural(on, "app starts", "apps start")))
                .unwrap_or_default();
            let recorded = match start.boot {
                BootState::Ready(report) if !report.boots.is_empty() => Some(report),
                _ => None,
            };
            let Some(report) = recorded else {
                // No starts to draw: why, and what would show them.
                let why = match start.boot {
                    BootState::Ready(_) => "Windows has not recorded a start yet.",
                    BootState::Reading => "Reading Windows' start-up log\u{2026}",
                    BootState::NeedsAdmin => {
                        "Windows shows start times, and which apps slow them, to administrators only."
                    }
                    BootState::Unavailable => "Windows would not say how long it takes to start.",
                };
                let admin = (matches!(start.boot, BootState::NeedsAdmin) && !elevated)
                    .then_some("Run as administrator");
                let title = if on.is_empty() {
                    "Start time"
                } else {
                    on.trim_end_matches('.')
                };
                if crate::widgets::section::line(ui, text, t, "\u{E916}", title, why, false, admin)
                {
                    go = Some(Go::RunAsAdmin);
                }
                return;
            };
            let mut seconds: Vec<u64> =
                report.boots.iter().take(SHOWN).map(|b| b.seconds).collect();
            seconds.reverse();
            let slow: u64 = start.slow.iter().sum();
            let latest = seconds.last().copied().unwrap_or(0);
            let target = (slow > 0).then(|| latest.saturating_sub(slow).max(1));
            let caption = caption(seconds.len(), report.average(), target, &on);
            crate::widgets::section::row(ui, t, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                bars(ui, text, t, &seconds, target);
                let quiet = Ink::new(t.secondary, t.card);
                let width = ui.available_width();
                text.label(ui, &caption, Role::Caption, quiet, Some(width));
            });
        },
    );
    if linked {
        go = Some(Go::Startup);
    }
    go
}

/// The words under the bars: what they are, their average, the dashed line, and `on`.
fn caption(count: usize, average: Option<u64>, target: Option<u64>, on: &str) -> String {
    let starts = if count == 1 {
        "The last start, in seconds".to_string()
    } else {
        format!("The last {count} starts, in seconds")
    };
    let average = average
        .filter(|_| count > 1)
        .map(|average| format!("; {average} on average"))
        .unwrap_or_default();
    let target = target
        .map(|target| format!(" Dashed line: about {target} s once the slow apps are stopped."))
        .unwrap_or_default();
    format!("{starts}{average}.{target} {on}")
        .trim_end()
        .to_string()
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
        let color = crate::theme::with_alpha(crate::theme::DATA, alpha);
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
        Stroke::new(1.0, crate::theme::CHART_BASELINE),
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
    fn the_words_under_the_bars_say_only_what_is_known() {
        assert_eq!(
            caption(10, Some(24), None, "12 apps start with Windows."),
            "The last 10 starts, in seconds; 24 on average. 12 apps start with Windows."
        );
        assert_eq!(
            caption(1, Some(21), Some(15), ""),
            "The last start, in seconds. Dashed line: about 15 s once the slow apps are stopped."
        );
    }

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
