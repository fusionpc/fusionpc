//! The Startup page's lower sections, as in the WinUI app (`fusionpc_core::bgpage`): Windows
//! services that can start later (each put back exactly), then the scheduled tasks and services
//! other programs added, with "Also show Windows' own". Windows' own are never changed and
//! nothing is deleted. Reading and each change run in the background; changes need
//! administrator rights.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use fusionpc_core::background::{Service, StartMode, Task};
use fusionpc_core::bgpage::{self, BgState, Change, Read};
use fusionpc_core::tuning::Status;

use crate::text::{Ink, Role, Text};
use crate::theme::{self, Theme};
use crate::widgets::{Button, CheckBox, Row, Toggle, row};

#[derive(Default)]
pub struct Sections {
    state: BgState,
    reading: Option<Receiver<Read>>,
    applying: Option<Receiver<Result<String, String>>>,
    /// The switch being changed (its key) and where it was put: it shows there at once, and
    /// until Windows has been read again, so the switch moves when it is clicked.
    pending: Option<(String, bool)>,
    /// The switch changed last and what came of it, said on its own row so nothing above the
    /// list moves.
    last: Option<(String, Result<String, String>)>,
}

/// Each switch's key: what it changes, by the name Windows knows it by.
fn change_key(change: &Change) -> String {
    match change {
        Change::Task(task, _) => format!("task:{}", task.full_name()),
        Change::Service(service, _) | Change::Delay(service) => {
            format!("service:{}", service.name)
        }
        Change::Suggested(name, _) => format!("suggested:{name}"),
    }
}

/// What a row says beside its switch: that it is changing, that it changed, or that it could
/// not. The full words of a failure are in the row's tooltip.
fn row_status<'a>(
    key: &str,
    pending: &Option<(String, bool)>,
    last: &'a Option<(String, Result<String, String>)>,
) -> (&'a str, bool) {
    if pending.as_ref().is_some_and(|(k, _)| k == key) {
        return ("Changing\u{2026}", false);
    }
    match last {
        Some((k, Ok(_))) if k == key => ("Changed", false),
        Some((k, Err(_))) if k == key => ("Could not change", true),
        _ => ("", false),
    }
}

/// Where a switch shows: where it was just put while that change is under way, else as
/// Windows has it.
fn shown_on(key: &str, actual: bool, pending: &Option<(String, bool)>) -> bool {
    match pending {
        Some((k, on)) if k == key => *on,
        _ => actual,
    }
}

impl Sections {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.applying
            .as_ref()
            .map(|_| "changing a startup task or service")
    }

    fn read(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(bgpage::read());
            ctx.request_repaint();
        });
        self.state.loaded = true;
        self.reading = Some(receive);
    }

    fn apply(&mut self, ctx: &egui::Context, change: Change, to: bool) {
        if self.state.busy || self.state.read.is_none() {
            return;
        }
        self.state.busy = true;
        self.state.note = None;
        let key = change_key(&change);
        self.pending = Some((key.clone(), to));
        self.last = Some((key, Ok(String::new())));
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(bgpage::apply(&change));
            ctx.request_repaint();
        });
        self.applying = Some(receive);
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme, elevated: bool) {
        if !self.state.loaded {
            self.read(ui.ctx());
        }
        if let Some(job) = &self.reading
            && let Ok(read) = job.try_recv()
        {
            self.reading = None;
            self.state.read = Some(read);
            // Windows has been read again, so the switches show what it now holds.
            if self.applying.is_none() {
                self.pending = None;
            }
        }
        if let Some(job) = &self.applying
            && let Ok(result) = job.try_recv()
        {
            self.applying = None;
            self.state.busy = false;
            if let Some((key, _)) = &self.last {
                self.last = Some((key.clone(), result.clone()));
            }
            // A failure is also said above the list, in full; success only on its row.
            self.state.note = result.err().map(Err);
            // Ask again, so every switch shows what Windows now says.
            self.read(ui.ctx());
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        ui.add_space(24.0);
        text.label(
            ui,
            &bgpage::summary(&self.state),
            Role::Body,
            quiet,
            Some(wrap),
        );
        if let Some(note) = &self.state.note {
            let (line, color) = match note {
                Ok(line) => (line, theme::AREA_FINE),
                Err(line) => (line, t.caution),
            };
            text.label(ui, line, Role::Body, Ink::new(color, ground), Some(wrap));
        }
        // Inside the Startup page's own scrolling part, so it draws in place.
        ui.vertical(|ui| {
            let Some((tasks, services, suggested)) = self.state.read.clone() else {
                return;
            };
            let idle = !self.state.busy;
            let can = idle && elevated;
            let mut change: Option<(Change, bool)> = None;
            let caution = t.caution;
            let (pending, last) = (&self.pending, &self.last);

            // The reviewed Windows services that can wait.
            let shown: Vec<&Status> = suggested
                .as_ref()
                .map(|l| l.iter().filter(|s| s.present).collect())
                .unwrap_or_default();
            if !shown.is_empty() {
                heading(ui, text, t, "Windows services that can start later");
                for s in shown {
                    // On: it starts with Windows. Off: only when something needs it.
                    let starts = !s.changed && !s.manual;
                    let detail = if s.manual && !s.changed {
                        format!("{} It already starts only when needed.", s.why)
                    } else {
                        format!(
                            "{} Off: starts only when something needs it. {}",
                            s.why, s.cost
                        )
                    };
                    let key = format!("suggested:{}", s.name);
                    let mut on = shown_on(&key, starts, pending);
                    let (status, failed) = row_status(&key, pending, last);
                    let mut row = Row::new("\u{E912}", s.display, &detail).status(status);
                    if failed {
                        row = row.status_color(caution);
                    }
                    let (_, response) = row.show(ui, text, t, |ui, text| {
                        Toggle::new(&mut on, "")
                            .name(s.display)
                            .enabled(can && (starts || s.changed))
                            .show(ui, text, t)
                    });
                    if response.changed() {
                        change = Some((Change::Suggested(s.name, starts), on));
                    }
                }
                ui.add_space(4.0);
                let said = "On means it starts with Windows; Off means it starts only when something needs it. Switching it back on sets it exactly as it was.";
                text.label(ui, said, Role::Body, quiet, Some(wrap));
            }

            ui.add_space(20.0);
            // One line as tall as the check box, the heading centred on it.
            let line = egui::vec2(ui.available_width(), 32.0);
            let centred = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(line, centred, |ui| {
                text.label(ui, "Tasks from other programs", Role::BodyStrong, ink, None);
                ui.add_space(16.0);
                CheckBox::new(
                    &mut self.state.show_windows,
                    "Also show Windows\u{2019} own tasks and services",
                )
                .ground(ground)
                .show(ui, text, t);
            });
            ui.add_space(8.0);
            ui.spacing_mut().item_spacing.y = row::SPACING;
            match &tasks {
                Err(why) => {
                    text.label(ui, why, Role::Body, Ink::new(t.caution, ground), Some(wrap));
                }
                Ok(list) => {
                    let shown: Vec<&Task> = list
                        .iter()
                        .filter(|t| self.state.show_windows || !t.is_windows())
                        .collect();
                    if shown.is_empty() {
                        let said = "No other program runs a task at sign-in or start.";
                        text.label(ui, said, Role::Body, quiet, None);
                    }
                    for task in shown {
                        let key = format!("task:{}", task.full_name());
                        let mut on = shown_on(&key, task.enabled, pending);
                        let (status, failed) = row_status(&key, pending, last);
                        let line = bgpage::task_line(task);
                        let name = task.shown_name();
                        let mut row = Row::new("\u{E787}", &name, &line).status(status);
                        if failed {
                            row = row.status_color(caution);
                        }
                        let (_, response) = row.show(ui, text, t, |ui, text| {
                            Toggle::new(&mut on, "")
                                .name(&task.full_name())
                                .enabled(can && task.can_change())
                                .show(ui, text, t)
                        });
                        if response.changed() {
                            change = Some((Change::Task(task.clone(), !task.enabled), on));
                        }
                    }
                }
            }

            heading(ui, text, t, "Services from other programs");
            match &services {
                Err(why) => {
                    text.label(ui, why, Role::Body, Ink::new(t.caution, ground), Some(wrap));
                }
                Ok(list) => {
                    let shown: Vec<&Service> = list
                        .iter()
                        .filter(|s| self.state.show_windows || s.third_party)
                        .collect();
                    if shown.is_empty() {
                        text.label(
                            ui,
                            "No services besides Windows\u{2019} own.",
                            Role::Body,
                            quiet,
                            None,
                        );
                    }
                    for service in shown {
                        let auto = service.start == StartMode::Auto;
                        let key = format!("service:{}", service.name);
                        let mut on = shown_on(&key, auto, pending);
                        let mut later = false;
                        let (status, failed) = row_status(&key, pending, last);
                        let line = bgpage::service_line(service);
                        let mut row = Row::new("\u{E912}", &service.display, &line).status(status);
                        if failed {
                            row = row.status_color(caution);
                        }
                        let (_, response) = row.show(ui, text, t, |ui, text| {
                                    let response = Toggle::new(&mut on, "")
                                        .name(&service.display)
                                        .enabled(can && service.can_change())
                                        .show(ui, text, t);
                                    if service.can_change()
                                        && auto
                                        && !service.delayed
                                        && Button::new("Start later")
                                            .enabled(can)
                                            .show(ui, text, t)
                                            .clicked()
                                    {
                                        later = true;
                                    }
                                    response
                                });
                        if response.changed() {
                            change = Some((Change::Service(service.clone(), !auto), on));
                        }
                        if later {
                            change = Some((Change::Delay(service.clone()), auto));
                        }
                    }
                    ui.add_space(4.0);
                    let said = "On means it starts with Windows; Off means it starts only when something needs it. Changes take effect from the next restart.";
                    text.label(ui, said, Role::Body, quiet, Some(wrap));
                }
            }
            if let Some((change, to)) = change {
                self.apply(ui.ctx(), change, to);
            }
        });
    }
}

fn heading(ui: &mut Ui, text: &mut Text, t: &Theme, title: &str) {
    ui.add_space(20.0);
    text.label(
        ui,
        title,
        Role::BodyStrong,
        Ink::new(t.text, t.window),
        None,
    );
    ui.add_space(8.0);
    ui.spacing_mut().item_spacing.y = row::SPACING;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_moves_at_once_and_its_row_says_how_it_went() {
        let key = "suggested:MapsBroker";
        let pending = Some((key.to_string(), false));
        assert!(!shown_on(key, true, &pending), "shows where it was put");
        assert!(
            shown_on("suggested:Other", true, &pending),
            "others as Windows has them"
        );
        assert_eq!(
            row_status(key, &pending, &None),
            ("Changing\u{2026}", false)
        );
        let done = Some((key.to_string(), Ok("done".to_string())));
        assert_eq!(row_status(key, &None, &done), ("Changed", false));
        let failed = Some((key.to_string(), Err("denied".to_string())));
        assert_eq!(row_status(key, &None, &failed), ("Could not change", true));
        assert_eq!(row_status("suggested:Other", &None, &failed), ("", false));
        assert_eq!(
            change_key(&Change::Suggested("MapsBroker", true)),
            "suggested:MapsBroker"
        );
    }
}
