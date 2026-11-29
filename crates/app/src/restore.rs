//! Restore points: the System Restore points on this PC, newest first, Make a restore point, Go
//! back to one (Windows' System Restore), Remove any but the newest (after the one question; it
//! cannot be put back), and how much of the drive they may use (`fusionpc_core::restorepoints`).
//! Windows shows them to administrators only.
//! Reading and every change run in the background.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use fusionpc_core::restorepoints::{self, RestorePoint, Space, Work};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, DropDown, ProgressBar, Question, Row, row};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`RestorePage::remove_oldest`].
    Ask(Question),
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
}

type Points = Result<Vec<RestorePoint>, String>;
/// The points, the room for them, and whether System Protection is on.
type Reading = (Points, Result<Space, String>, Option<bool>);

#[derive(Default)]
pub struct RestorePage {
    points: Option<Points>,
    space: Option<Result<Space, String>>,
    reading: Option<Receiver<Reading>>,
    /// Whether System Protection is on for the system drive, as last read.
    protected: Option<bool>,
    /// Whether FusionPC's window had the focus last frame: coming back to it (from Windows'
    /// System Protection settings, say) reads everything again.
    focused: bool,
    running: Option<(Work, Receiver<Result<String, String>>)>,
    note: Option<Result<String, String>>,
    /// The room list's choice, as last shown.
    room: usize,
    /// The restore point a Remove question is about.
    asked: Option<u64>,
    /// Whether FusionPC runs as administrator, asked once.
    elevated: Option<bool>,
}

impl RestorePage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.running.as_ref().map(|_| "working on restore points")
    }

    fn read(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send((
                restorepoints::read(),
                restorepoints::read_space(),
                restorepoints::protected(),
            ));
            ctx.request_repaint();
        });
        self.reading = Some(receive);
    }

    fn start(&mut self, ctx: &egui::Context, work: Work) {
        if self.running.is_some() {
            return;
        }
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(restorepoints::carry_out(work));
            ctx.request_repaint();
        });
        self.note = None;
        self.running = Some((work, receive));
    }

    /// Removes the restore point the person asked about, after they said yes.
    pub fn remove_asked(&mut self, ctx: &egui::Context) {
        if let Some(number) = self.asked.take() {
            self.start(ctx, Work::Remove(number));
        }
    }

    /// Forgets the restore point asked about, after the person said no.
    pub fn cancelled(&mut self) {
        self.asked = None;
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        let elevated = *self
            .elevated
            .get_or_insert_with(|| fusionpc_win::is_elevated() == Some(true));
        if elevated && self.points.is_none() && self.reading.is_none() {
            self.read(ui.ctx());
        }
        let focused = ui.ctx().input(|i| i.focused);
        if elevated && focused && !self.focused && self.reading.is_none() && self.running.is_none()
        {
            self.note = self.note.take().filter(Result::is_ok);
            self.read(ui.ctx());
        }
        self.focused = focused;
        if let Some(reading) = &self.reading
            && let Ok((points, space, protected)) = reading.try_recv()
        {
            self.points = Some(points);
            self.protected = protected;
            if let Ok(space) = &space {
                self.room = restorepoints::room_items(space.max_percent()).1;
            }
            self.space = Some(space);
            self.reading = None;
        }
        if let Some((_, running)) = &self.running
            && let Ok(done) = running.try_recv()
        {
            self.note = Some(done);
            self.running = None;
            self.read(ui.ctx());
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let today = fusionpc_core::system::today();
        let mut action = None;
        if elevated {
            let line = restorepoints::summary(self.points.as_ref(), self.protected, today);
            text.label(ui, &line, Role::Body, ink, Some(wrap));
        } else {
            let said = "Windows shows restore points to administrators only.";
            text.label(ui, said, Role::Body, ink, Some(wrap));
        }
        let said = "A restore point lets Windows go back to how it was if an update or a program breaks something. Your files are not changed by going back.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        ui.add_space(12.0);
        if !elevated {
            if Button::new("Run as administrator")
                .shield(true)
                .show(ui, text, t)
                .clicked()
            {
                action = Some(Action::RunAsAdmin);
            }
            return action;
        }
        let busy = self.running.is_some() || self.reading.is_some();
        let any = matches!(&self.points, Some(Ok(p)) if !p.is_empty());
        let mut work = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if Button::new("Make a restore point")
                .accent()
                .enabled(!busy)
                .show(ui, text, t)
                .clicked()
            {
                work = Some(Work::Create);
            }
            if Button::new("Go back to a restore point")
                .enabled(any)
                .show(ui, text, t)
                .clicked()
            {
                // Windows' own System Restore, which picks the point and restarts the PC.
                let _ = fusionpc_win::shell_open("rstrui.exe", "");
            }
            if self.protected == Some(false)
                && Button::new("Open System Protection settings")
                    .show(ui, text, t)
                    .clicked()
            {
                // Windows' own System Protection tab, where it is turned on for a drive.
                let _ = fusionpc_win::shell_open("SystemPropertiesProtection.exe", "");
            }
        });
        if let Some((work, _)) = &self.running {
            ui.add_space(8.0);
            let said = match work {
                Work::Create => "Making a restore point. This can take a minute.",
                Work::Remove(_) => "Removing the restore point.",
                Work::Room(_) => "Changing the room for restore points.",
            };
            text.label(ui, said, Role::Body, quiet, Some(wrap));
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
            if let Some(Ok(space)) = &self.space {
                let gb = |bytes: u64| format!("{:.1} GB", bytes as f64 / 1e9);
                let now = space.max_percent();
                let (items, _) = restorepoints::room_items(now);
                let names: Vec<&str> = items.iter().map(String::as_str).collect();
                let title = format!(
                    "{} of {} may be used, {} is used now",
                    gb(space.max),
                    gb(space.drive),
                    gb(space.used)
                );
                ui.add_space(20.0);
                text.label(ui, "Room for restore points", Role::BodyStrong, ink, None);
                ui.add_space(8.0);
                let before = self.room;
                Row::new(
                "\u{EDA2}",
                &title,
                "When the room is full, Windows deletes the oldest points by itself. More room keeps more of them.",
            )
            .show(ui, text, t, |ui, text| {
                DropDown::new("restore-room", &mut self.room, &names)
                    .name("Room for restore points")
                    .enabled(!busy)
                    .width(180.0)
                    .show(ui, text, t);
            });
                if self.room != before
                    && let Some(percent) =
                        restorepoints::room_of(now, self.room).filter(|p| *p != now)
                {
                    work = Some(Work::Room(percent));
                }
            }
            match &self.points {
                Some(Err(why)) => {
                    ui.add_space(8.0);
                    text.label(ui, why, Role::Body, Ink::new(t.caution, ground), Some(wrap));
                }
                Some(Ok(points)) if !points.is_empty() => {
                    ui.add_space(20.0);
                    text.label(ui, "On this PC", Role::BodyStrong, ink, None);
                    ui.add_space(8.0);
                    ui.spacing_mut().item_spacing.y = row::SPACING;
                    for (index, point) in points.iter().enumerate() {
                        let title = if point.description.is_empty() {
                            "Restore point".to_string()
                        } else {
                            point.description.clone()
                        };
                        let when = restorepoints::when(point, today);
                        let spoken = format!("Remove {title}, {when}");
                        let mut remove = false;
                        // The newest is kept, so the PC always has one to go back to.
                        Row::new("\u{E777}", &title, &when)
                            .status(if index == 0 { "Newest" } else { "" })
                            .show(ui, text, t, |ui, text| {
                                if index > 0 {
                                    remove = Button::new("Remove")
                                        .spoken(&spoken)
                                        .enabled(!busy)
                                        .show(ui, text, t)
                                        .clicked();
                                }
                            });
                        if remove {
                            let mut question = Question::new(
                                format!("Remove the restore point from {when}?"),
                                vec![format!("{title}. It cannot be put back.")],
                                "Remove it",
                            );
                            question.final_step = true;
                            self.asked = Some(point.number);
                            action = Some(Action::Ask(question));
                        }
                    }
                }
                _ => {}
            }
            if let Some(work) = work {
                self.start(ui.ctx(), work);
            }
            action
        })
    }
}
