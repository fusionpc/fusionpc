//! The Overview's "Last ignition" card: when Ignite last ran and what it did, the PC before and after
//! it (start time, free space, apps starting with Windows, score), and Put back, which undoes
//! what can be undone after a question (`fusionpc_core::lastignition`).

use eframe::egui::{self, Ui};
use fusionpc_core::lastignition::{self, Record};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;

/// What the card shows beyond the record.
pub struct Shown<'a> {
    pub record: &'a Record,
    /// Putting it back is running.
    pub busy: bool,
    /// What putting it back said, once done.
    pub said: &'a [Result<String, String>],
    pub now: u64,
    pub offset: i64,
}

/// Draws the card. Returns whether Put back was pressed.
pub fn show(ui: &mut Ui, text: &mut Text, t: &Theme, shown: &Shown<'_>) -> bool {
    let mut pressed = false;
    let record = shown.record;
    crate::widgets::section(ui, text, t, "Last ignition", None, |ui, text| {
        let mut title = lastignition::when(record.at, shown.now, shown.offset);
        if let Some(back) = record.put_back {
            title = format!(
                "{title} \u{b7} put back {}",
                lower_first(&lastignition::when(back, shown.now, shown.offset))
            );
        } else if shown.busy {
            title = format!("{title} \u{b7} putting back\u{2026}");
        }
        let link = (lastignition::can_put_back(record) && !shown.busy).then_some("Put back");
        let summary = lastignition::summary(record);
        if crate::widgets::section::line(ui, text, t, "\u{E945}", &title, &summary, false, link) {
            pressed = true;
        }
        let rows = lastignition::rows(record);
        if !rows.is_empty() {
            crate::widgets::section::row(ui, t, |ui| comparison(ui, text, t, &rows));
        }
        if !shown.said.is_empty() {
            crate::widgets::section::row(ui, t, |ui| {
                let width = ui.available_width();
                for said in shown.said {
                    let (line, color) = match said {
                        Ok(line) => (line, t.secondary),
                        Err(line) => (line, t.caution),
                    };
                    text.label(
                        ui,
                        line,
                        Role::Caption,
                        Ink::new(color, t.card),
                        Some(width),
                    );
                }
            });
        }
    });
    pressed
}

/// "Today at 14:05" as it reads after a dot: "today at 14:05"; a date stays as it is.
fn lower_first(words: &str) -> String {
    let mut chars = words.chars();
    match chars.next() {
        Some(first) if first.is_alphabetic() => {
            format!("{}{}", first.to_lowercase(), chars.as_str())
        }
        _ => words.to_string(),
    }
}

/// Three columns: what, before, after; the headings in grey.
fn comparison(ui: &mut Ui, text: &mut Text, t: &Theme, rows: &[lastignition::Row]) {
    let width = ui.available_width();
    // The figures take a fixed share, so a narrow card keeps them readable.
    let figure = (width * 0.25).clamp(80.0, 180.0);
    let what = (width - 2.0 * figure).max(80.0);
    let ink = Ink::new(t.text, t.card);
    let quiet = Ink::new(t.secondary, t.card);
    let line = |ui: &mut Ui, text: &mut Text, cells: [&str; 3], role: Role, ink: Ink| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (cell, w) in cells.into_iter().zip([what, figure, figure]) {
                ui.allocate_ui_with_layout(
                    egui::vec2(w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(w);
                        text.label(ui, cell, role, ink, Some(w - 8.0));
                    },
                );
            }
        });
    };
    ui.spacing_mut().item_spacing.y = 6.0;
    line(ui, text, ["", "Before", "After"], Role::Caption, quiet);
    for row in rows {
        line(
            ui,
            text,
            [row.label, &row.before, &row.after],
            Role::Body,
            ink,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_reads_on_after_a_dot_but_a_date_stays() {
        assert_eq!(lower_first("Today at 14:05"), "today at 14:05");
        assert_eq!(lower_first("2026-11-18 at 09:00"), "2026-11-18 at 09:00");
        assert_eq!(lower_first(""), "");
    }
}
