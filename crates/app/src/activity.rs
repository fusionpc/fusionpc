//! Activity: everything FusionPC did on this PC, newest first, a table card per day
//! (`fusionpc_core::activity`); a line's tooltip says all of it.
//! Cleans come from this account's cleaning history, everything else from the audit log every
//! account writes to. Show and Period narrow it; Export writes the period's audit lines to a CSV
//! in Documents. The cleaning history can be cleared after the one question; the audit log
//! cannot (only an administrator can change it).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::Ui;
use fusionpc_core::activity::{self, Item, PERIODS, Show};
use fusionpc_core::audit::{self, Entry, Kind};
use fusionpc_core::runlog::{self, Run};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::table::{Column, Line};
use crate::widgets::{Button, DropDown, Question, Table};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`ActivityPage::clear_runs`].
    Ask(Question),
}

/// A day's lines show what happened, then when (or what failed).
const COLUMNS: [Column; 1] = [Column::new("When", 150.0)];

/// What was read: the audit log, and this account's cleans (or why they could not be read).
type Read = (Vec<Entry>, Result<Vec<Run>, String>);

pub struct ActivityPage {
    read: Option<Read>,
    reading: Option<Receiver<Read>>,
    show: usize,
    period: usize,
    exported: Option<Result<PathBuf, String>>,
    runs_note: Option<Result<String, String>>,
    names: BTreeMap<String, String>,
}

impl Default for ActivityPage {
    fn default() -> Self {
        Self {
            read: None,
            reading: None,
            show: 0,
            // Last 30 days.
            period: 1,
            exported: None,
            runs_note: None,
            names: runlog::rule_names(),
        }
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl ActivityPage {
    /// Reads both again; the page opening calls it so what happened meanwhile shows.
    pub fn refresh(&mut self, ctx: &eframe::egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let entries = audit::dir(&|name| std::env::var(name).ok())
                .map(|dir| audit::read(&dir))
                .unwrap_or_default();
            let runs = match runlog::default_path() {
                Some(path) => runlog::load(&path)
                    .map(|(runs, _)| runs)
                    .map_err(|e| e.to_string()),
                None => Ok(Vec::new()),
            };
            let _ = send.send((entries, runs));
            ctx.request_repaint();
        });
        self.reading = Some(receive);
    }

    /// Deletes this account's cleaning history, after the person said yes.
    pub fn clear_runs(&mut self, ctx: &eframe::egui::Context) {
        let result = match runlog::default_path() {
            Some(path) => runlog::clear(&path).map_err(|e| e.to_string()),
            None => Ok(()),
        };
        self.runs_note = Some(match result {
            Ok(()) => Ok("The cleaning history was cleared.".to_string()),
            Err(why) => Err(format!("The cleaning history could not be cleared: {why}")),
        });
        self.refresh(ctx);
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        if self.read.is_none() && self.reading.is_none() {
            self.refresh(ui.ctx());
        }
        if let Some(reading) = &self.reading
            && let Ok(read) = reading.try_recv()
        {
            self.read = Some(read);
            self.reading = None;
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let since = activity::since(self.period, now());
        let show = Show::ALL.get(self.show).copied().unwrap_or_default();
        let empty: Read = (Vec::new(), Ok(Vec::new()));
        let (entries, runs) = self.read.as_ref().unwrap_or(&empty);
        let runs: &[Run] = runs.as_deref().unwrap_or_default();
        let items = activity::timeline(entries, runs, since, show);
        let line = activity::summary(self.read.is_some(), items.len());
        text.label(ui, &line, Role::Body, ink, Some(wrap));
        ui.add_space(12.0);
        let mut export = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = eframe::egui::vec2(8.0, 8.0);
            let shows: Vec<&str> = Show::ALL.iter().map(|s| s.label()).collect();
            DropDown::new("activity-show", &mut self.show, &shows)
                .name("Show")
                .width(160.0)
                .show(ui, text, t);
            let periods: Vec<&str> = PERIODS.iter().map(|(label, _)| *label).collect();
            DropDown::new("activity-period", &mut self.period, &periods)
                .name("Period")
                .width(160.0)
                .show(ui, text, t);
            if Button::new("Export")
                .enabled(self.read.is_some())
                .show(ui, text, t)
                .clicked()
            {
                export = true;
            }
        });
        if export {
            let chosen = audit::select(entries, since, None, true);
            self.exported = Some(fusionpc_core::saved::save_as(
                "activity",
                "csv",
                &audit::csv(&chosen),
            ));
        }
        match &self.exported {
            Some(Ok(path)) => {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let said = fusionpc_core::saved::saved_line(path);
                    text.label(ui, &said, Role::Body, ink, None);
                    if Button::new("Show in folder").show(ui, text, t).clicked() {
                        fusionpc_core::saved::show(path);
                    }
                });
            }
            Some(Err(why)) => {
                let said = format!("The file could not be saved: {why}");
                text.label(
                    ui,
                    &said,
                    Role::Body,
                    Ink::new(t.caution, ground),
                    Some(wrap),
                );
            }
            None => {}
        }
        crate::widgets::body(ui, |ui| {
            let offset = fusionpc_win::utc_offset_seconds();
            let today = activity::local_day(now(), offset);
            let table = Table::new("activity", &COLUMNS).picture();
            // The items come newest first, so each day's are together.
            let mut days: Vec<(i64, Vec<&Item>)> = Vec::new();
            for item in &items {
                let day = activity::local_day(item.time(), offset);
                match days.last_mut() {
                    Some((last, list)) if *last == day => list.push(item),
                    _ => days.push((day, vec![item])),
                }
            }
            for (day, list) in days {
                ui.add_space(20.0);
                let label = activity::day_label(day, today);
                text.label(ui, &label, Role::BodyStrong, ink, None);
                ui.add_space(8.0);
                table.card(ui, t, |ui| {
                    for (index, item) in list.into_iter().enumerate() {
                        let detail = activity::detail(item, &self.names);
                        let title = if detail.is_empty() {
                            item.title()
                        } else {
                            format!("{} \u{b7} {detail}", item.title())
                        };
                        let full = activity::full_text(item, &self.names);
                        let line = Line {
                            name: &title,
                            values: vec![status(item, offset)],
                            picture: None,
                            glyph: glyph(item),
                            tip: &full,
                            check: None,
                        };
                        table.line(ui, text, t, index, line, |_, _| ());
                    }
                });
            }
            let mut action = None;
            if !runs.is_empty() {
                ui.add_space(24.0);
                if Button::new("Clear the cleaning history")
                    .show(ui, text, t)
                    .clicked()
                {
                    let mut question = Question::new(
                    "Clear the cleaning history?",
                    vec![
                        "Your own list of cleans is deleted. The audit log of the PC stays; only an administrator can change it.".to_string(),
                    ],
                    "Clear",
                );
                    question.final_step = true;
                    action = Some(Action::Ask(question));
                }
                let said = "This clears your own list of cleans. The audit log of the PC stays; only an administrator can change it.";
                text.label(ui, said, Role::Body, quiet, Some(wrap));
            }
            if let Some(note) = &self.runs_note {
                let (line, color) = match note {
                    Ok(line) => (line, t.secondary),
                    Err(line) => (line, t.caution),
                };
                text.label(ui, line, Role::Body, Ink::new(color, ground), Some(wrap));
            }
            action
        })
    }
}

/// The glyph for an item: a broom for cleans, then by kind.
fn glyph(item: &Item) -> &'static str {
    match item {
        Item::Clean { .. } => "\u{E74D}",
        Item::Done { entries } => match entries.first().map(|e| e.kind) {
            Some(Kind::Registry) => "\u{E713}",
            Some(Kind::Program) => "\u{E756}",
            _ => "\u{E8E5}",
        },
    }
}

/// What an item says at the right: how many failed, then the time.
fn status(item: &Item, offset: i64) -> String {
    let time = audit::time_text(item.time(), offset);
    let clock = time.rsplit(' ').next().unwrap_or(&time).to_string();
    match item.failed() {
        0 => clock,
        1 => format!("Failed \u{b7} {clock}"),
        n => format!("{n} failed \u{b7} {clock}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_says_what_failed_then_the_time() {
        let entry = |ok: bool| Entry {
            time: 3_600,
            user: "me".into(),
            elevated: false,
            version: "0.1.0".into(),
            kind: Kind::Registry,
            action: "set value".into(),
            target: r"HKCU\Software\X\Y".into(),
            before: None,
            detail: None,
            ok,
            error: (!ok).then(|| "denied".to_string()),
            reads_only: false,
        };
        let fine = Item::Done {
            entries: vec![entry(true)],
        };
        let clock = status(&fine, 0);
        assert!(!clock.contains("failed") && !clock.is_empty(), "{clock}");
        let failed = Item::Done {
            entries: vec![entry(false), entry(false)],
        };
        assert!(status(&failed, 0).starts_with("2 failed \u{b7} "));
        assert_eq!(glyph(&fine), "\u{E713}");
    }
}
