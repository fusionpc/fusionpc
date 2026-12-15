//! Automatic care: FusionPC cleans on a schedule through Windows Task Scheduler (the
//! `fusionpc-cli.exe` command-line program runs as a task; `fusionpc_core::schedule`). The clean
//! is the same careful one as the Junk files page's, it skips anything in use, and each run goes
//! into the cleaning history. Optionally it also optimizes the drives and runs the health check.
//! Task Scheduler is asked and changed in the background; Turn off asks first.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use fusionpc_core::schedule::{
    self as core, CareSettings, CareSummary, DAY_NAMES, KINDS, MINUTES, Task,
};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, CheckBox, DropDown, ProgressBar, Question, card};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`SchedulePage::turn_off`].
    Ask(Question),
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
}

pub struct SchedulePage {
    task: Task,
    asking: Option<Receiver<Task>>,
    /// 0 every day, 1 every week, 2 every month.
    kind: usize,
    /// 0 is Monday.
    weekday: usize,
    /// 0 is the first of the month.
    month_day: usize,
    hour: usize,
    minute: usize,
    highest: bool,
    care: CareSettings,
    summary: Option<CareSummary>,
    working: Option<Receiver<Result<String, String>>>,
    note: Option<Result<String, String>>,
    elevated: bool,
}

impl Default for SchedulePage {
    fn default() -> Self {
        Self {
            task: Task::Asking,
            asking: None,
            kind: 1,
            weekday: 6,
            month_day: 0,
            hour: 12,
            minute: 0,
            highest: false,
            care: core::care_path()
                .and_then(|p| core::load_care(&p).ok())
                .unwrap_or_default(),
            summary: core::summary_path().and_then(|p| core::load_summary(&p)),
            working: None,
            note: None,
            elevated: fusionpc_win::is_elevated() == Some(true),
        }
    }
}

const HOURS: [&str; 24] = [
    "00", "01", "02", "03", "04", "05", "06", "07", "08", "09", "10", "11", "12", "13", "14", "15",
    "16", "17", "18", "19", "20", "21", "22", "23",
];
const MONTH_DAYS: [&str; 28] = [
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17",
    "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28",
];

impl SchedulePage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.working.as_ref().map(|_| "setting up automatic care")
    }

    fn ask(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(core::read_task());
            ctx.request_repaint();
        });
        self.asking = Some(receive);
    }

    fn work(
        &mut self,
        ctx: &egui::Context,
        job: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        if self.working.is_some() {
            return;
        }
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(job());
            ctx.request_repaint();
        });
        self.note = None;
        self.working = Some(receive);
    }

    /// Turns automatic care off, after the person said yes.
    pub fn turn_off(&mut self, ctx: &egui::Context) {
        self.work(ctx, core::turn_off);
    }

    fn schedule(&self) -> Option<core::Schedule> {
        core::schedule_from(
            self.kind,
            u8::try_from(self.weekday).unwrap_or(0),
            u8::try_from(self.month_day + 1).unwrap_or(1),
            u8::try_from(self.hour).unwrap_or(12),
            MINUTES.get(self.minute).copied().unwrap_or(0),
            self.highest,
        )
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        if self.task == Task::Asking && self.asking.is_none() {
            self.ask(ui.ctx());
        }
        if let Some(asking) = &self.asking
            && let Ok(task) = asking.try_recv()
        {
            self.task = task;
            self.asking = None;
        }
        if let Some(working) = &self.working
            && let Ok(done) = working.try_recv()
        {
            self.note = Some(done);
            self.working = None;
            self.summary = core::summary_path().and_then(|p| core::load_summary(&p));
            self.ask(ui.ctx());
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let busy = self.working.is_some();
        text.label(
            ui,
            &core::status_line(&self.task),
            Role::Body,
            ink,
            Some(wrap),
        );
        let said = "Let FusionPC look after this PC on its own: on each run it cleans the same things a click on Clean would, skips anything in use, and adds the run to the cleaning history.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        if busy {
            ui.add_space(8.0);
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                ProgressBar::new(None).show(ui, t);
            });
        }
        if let Some(note) = &self.note {
            ui.add_space(8.0);
            let (line, color) = match note {
                Ok(line) => (line, t.text),
                Err(line) => (line, t.caution),
            };
            text.label(ui, line, Role::Body, Ink::new(color, ground), Some(wrap));
        }
        crate::widgets::body(ui, |ui| {
            match &self.task {
                Task::Scheduled(status) => {
                    ui.add_space(12.0);
                    card(ui, t, |ui| {
                        let on_card = Ink::new(t.text, t.card);
                        let quiet = Ink::new(t.secondary, t.card);
                        text.label(ui, "It is on", Role::BodyStrong, on_card, None);
                        let next = format!("Next run: {}", status.next_run);
                        text.label(ui, &next, Role::Body, on_card, None);
                        let last = format!(
                            "Last run: {} (result {})",
                            status.last_run, status.last_result
                        );
                        text.label(ui, &last, Role::Body, quiet, None);
                    });
                }
                Task::Failed(why) => {
                    text.label(ui, why, Role::Body, Ink::new(t.caution, ground), Some(wrap));
                }
                _ => {}
            }

            ui.add_space(20.0);
            text.label(ui, "When", Role::BodyStrong, ink, None);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                labelled(ui, text, t, "How often", |ui, text| {
                    DropDown::new("care-kind", &mut self.kind, &KINDS)
                        .name("How often")
                        .width(160.0)
                        .show(ui, text, t);
                });
                match self.kind {
                    1 => labelled(ui, text, t, "Day", |ui, text| {
                        DropDown::new("care-weekday", &mut self.weekday, &DAY_NAMES)
                            .name("Day")
                            .width(140.0)
                            .show(ui, text, t);
                    }),
                    2 => labelled(ui, text, t, "Day of the month", |ui, text| {
                        DropDown::new("care-monthday", &mut self.month_day, &MONTH_DAYS)
                            .name("Day of the month")
                            .width(140.0)
                            .show(ui, text, t);
                    }),
                    _ => {}
                }
                labelled(ui, text, t, "Hour", |ui, text| {
                    DropDown::new("care-hour", &mut self.hour, &HOURS)
                        .name("Hour")
                        .width(90.0)
                        .show(ui, text, t);
                });
                let minutes = ["00", "15", "30", "45"];
                labelled(ui, text, t, "Minute", |ui, text| {
                    DropDown::new("care-minute", &mut self.minute, &minutes)
                        .name("Minute")
                        .width(90.0)
                        .show(ui, text, t);
                });
            });
            ui.add_space(12.0);
            CheckBox::new(
                &mut self.highest,
                "Run with the highest rights, so it can clean places shared by every account",
            )
            .ground(ground)
            .enabled(self.elevated)
            .show(ui, text, t);
            if self.highest {
                let said = "With the highest rights, the task runs a copy of FusionPC's command-line program kept in ProgramData\\FusionPC\\bin, where only an administrator can change it, and cleans only FusionPC's own rules, not ones you wrote.";
                text.label(ui, said, Role::Body, quiet, Some(wrap));
            }
            let mut action = None;
            if !self.elevated {
                let said = "The highest rights can only be set up from an administrator window.";
                text.label(ui, said, Role::Body, quiet, Some(wrap));
                ui.add_space(6.0);
                if Button::new("Run as administrator")
                    .shield(true)
                    .show(ui, text, t)
                    .clicked()
                {
                    action = Some(Action::RunAsAdmin);
                }
            }

            ui.add_space(20.0);
            text.label(
                ui,
                "Also do this after cleaning",
                Role::BodyStrong,
                ink,
                None,
            );
            ui.add_space(8.0);
            let optimize = CheckBox::new(
                &mut self.care.optimize_drives,
                "Optimize my drives (trims SSDs, defragments hard disks; needs the highest rights)",
            )
            .ground(ground)
            .show(ui, text, t)
            .changed();
            let health = CheckBox::new(
                &mut self.care.health_check,
                "Run the health check and keep what it finds",
            )
            .ground(ground)
            .show(ui, text, t)
            .changed();
            if optimize || health {
                self.note = core::save_extras(&self.care).err().map(Err);
            }
            if let Some(summary) = &self.summary {
                ui.add_space(8.0);
                for line in core::summary_lines(summary) {
                    text.label(ui, &line, Role::Body, quiet, Some(wrap));
                }
            }

            ui.add_space(20.0);
            let scheduled = matches!(self.task, Task::Scheduled(_));
            let ready = self.schedule().is_some() && !busy && self.task != Task::Asking;
            let mut save = false;
            let mut run = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let label = if scheduled { "Save changes" } else { "Turn on" };
                save = Button::new(label)
                    .fits(&["Save changes", "Turn on"])
                    .accent()
                    .enabled(ready)
                    .show(ui, text, t)
                    .clicked();
                if scheduled {
                    run = Button::new("Run now")
                        .enabled(!busy)
                        .show(ui, text, t)
                        .clicked();
                    if Button::new("Turn off")
                        .enabled(!busy)
                        .show(ui, text, t)
                        .clicked()
                    {
                        action = Some(Action::Ask(Question::new(
                            "Turn off automatic care?",
                            vec![
                            "FusionPC then cleans only when you ask. You can set it up again here."
                                .to_string(),
                        ],
                            "Turn off",
                        )));
                    }
                }
            });
            if save && let Some(schedule) = self.schedule() {
                self.work(ui.ctx(), move || {
                    let beside = std::env::current_exe().map_err(|e| e.to_string())?;
                    core::save_task(schedule, &beside)
                });
            }
            if run {
                self.work(ui.ctx(), core::start_now);
            }
            action
        })
    }
}

/// A control with its small label above it.
fn labelled(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    label: &str,
    control: impl FnOnce(&mut Ui, &mut Text),
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        text.label(
            ui,
            label,
            Role::Caption,
            Ink::new(t.secondary, t.window),
            None,
        );
        control(ui, text);
    });
}
