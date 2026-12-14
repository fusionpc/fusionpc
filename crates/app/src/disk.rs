//! Disk: one card per physical disk, with its health as Windows reports it, and inside it each
//! drive with how full it is, when Windows last optimized it, and its buttons: Optimize (trim on
//! an SSD, defragment on a hard disk), Check for errors and Wipe free space (after the one
//! question), with a list under the cards of what each does (`fusionpc_core::diskpage`). A USB
//! drive gets Check for errors only. Optimizing and checking run in FusionPC's command line and
//! are followed through its status file each second; wiping runs here. Windows' own optimizer
//! running elsewhere shows too, and can be stopped. Drives plugged in or taken out show within a
//! few seconds.

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, Sense, Ui, vec2};
use fusionpc_core::dates::Date;
use fusionpc_core::describe::human;
use fusionpc_core::diskpage::{self, DiskState, Group, Reading, Task};
use fusionpc_core::hardware::Media;
use fusionpc_core::optimize::{self, Action as RunAction, Drive, RunStatus};

use crate::text::{Ink, Role, Text};
use crate::theme::{self, Theme};
use crate::widgets::{Button, ProgressBar, Question, card};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`DiskPage::wipe`].
    Ask(Question),
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
}

/// How often the page checks for a drive plugged in or taken out while it is open.
const WATCH_EVERY: Duration = Duration::from_secs(3);
/// How often a running analyze or optimize's status file is read.
const POLL_EVERY: Duration = Duration::from_secs(1);
/// The width of a drive's letter, and of the disk's icon above it.
const LETTER: f32 = 36.0;
/// The Details button's width, the same for "Details" and "Hide details".
const DETAILS_WIDTH: f32 = 110.0;

pub struct DiskPage {
    state: DiskState,
    opened: bool,
    reading: Option<Receiver<Reading>>,
    next_poll: Option<Instant>,
    watched: Option<Instant>,
    starting: Option<Receiver<Result<(), String>>>,
    stopping: Option<Receiver<Result<String, String>>>,
    wiping: Option<Receiver<(String, Result<String, String>)>>,
    elevated: bool,
}

impl Default for DiskPage {
    fn default() -> Self {
        Self {
            state: DiskState::default(),
            opened: false,
            reading: None,
            next_poll: None,
            watched: None,
            starting: None,
            stopping: None,
            wiping: None,
            elevated: fusionpc_win::is_elevated() == Some(true),
        }
    }
}

fn spawn<T: Send + 'static>(
    ctx: &egui::Context,
    job: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (send, receive) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = send.send(job());
        ctx.request_repaint();
    });
    receive
}

fn letter(root: &str) -> String {
    root.trim_end_matches(['\\', '/']).to_uppercase()
}

impl DiskPage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        if self.wiping.is_some() {
            Some("wiping free space")
        } else if self.starting.is_some() || self.stopping.is_some() {
            Some("starting or stopping a drive job")
        } else {
            None
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if self.reading.is_none() {
            self.reading = Some(spawn(ctx, diskpage::read));
        }
    }

    fn start(&mut self, ctx: &egui::Context, root: &str, task: Task) {
        if diskpage::busy(&self.state) {
            return;
        }
        self.state.starting = Some(diskpage::now());
        self.state.start_root = Some(root.to_string());
        self.state.last = None;
        self.state.stop_note = None;
        let root = root.to_string();
        self.starting = Some(spawn(ctx, move || diskpage::start(&root, task)));
    }

    /// Wipes the free space of the drive asked about, after the person said yes.
    pub fn wipe(&mut self, ctx: &egui::Context) {
        let Some(root) = self.state.wipe_asking.take() else {
            return;
        };
        if self.state.running.is_some() {
            return;
        }
        self.state.running = Some((root.clone(), Task::Wipe));
        self.state.last = None;
        self.state.system_ok = false;
        self.wiping = Some(spawn(ctx, move || {
            let result = diskpage::run(&root, Task::Wipe);
            (root, result)
        }));
    }

    /// The wipe question was cancelled.
    pub fn cancelled(&mut self) {
        self.state.wipe_asking = None;
        self.state.system_ok = false;
    }

    fn stop(&mut self, ctx: &egui::Context) {
        if self.state.stopping {
            return;
        }
        self.state.stopping = true;
        self.state.stop_note = None;
        // A wipe runs in this process; the others in the command line.
        if matches!(self.state.running, Some((_, Task::Wipe))) {
            fusionpc_core::wipe::request_stop();
        } else {
            self.stopping = Some(spawn(ctx, diskpage::stop));
        }
    }

    fn take_in(&mut self, ctx: &egui::Context) {
        if !self.opened {
            self.opened = true;
            diskpage::refresh_drives(&mut self.state);
            diskpage::remove_wipe_leftovers(&self.state);
            self.poll(ctx);
        }
        if let Some(job) = &self.starting
            && let Ok(result) = job.try_recv()
        {
            self.starting = None;
            match result {
                Ok(()) => self.poll(ctx),
                Err(why) => {
                    self.state.starting = None;
                    self.state.last =
                        Some((format!("It could not start: {why}"), false, Vec::new()));
                    self.state.last_drive = self.state.start_root.clone();
                }
            }
        }
        if let Some(job) = &self.reading
            && let Ok(reading) = job.try_recv()
        {
            self.reading = None;
            let arrived = diskpage::arrived(&mut self.state, reading);
            if arrived.ended {
                diskpage::refresh_drives(&mut self.state);
            }
            if arrived.again {
                self.next_poll = Some(Instant::now() + POLL_EVERY);
            }
        }
        if self.next_poll.is_some_and(|at| Instant::now() >= at) {
            self.next_poll = None;
            self.poll(ctx);
        }
        if let Some(job) = &self.stopping
            && let Ok(result) = job.try_recv()
        {
            self.stopping = None;
            self.state.stopping = false;
            if let Err(why) = result {
                self.state.stop_note = Some(why);
            }
        }
        if let Some(job) = &self.wiping
            && let Ok((root, result)) = job.try_recv()
        {
            self.wiping = None;
            self.state.running = None;
            self.state.stopping = false;
            self.state.last = Some(diskpage::outcome(&root, Task::Wipe, &result));
            self.state.last_drive = Some(root);
            self.state.details = false;
            diskpage::refresh_drives(&mut self.state);
        }
        if self.watched.is_none_or(|at| at.elapsed() >= WATCH_EVERY) {
            self.watched = Some(Instant::now());
            if diskpage::drives_changed(&self.state) {
                diskpage::refresh_drives(&mut self.state);
            }
        }
        ctx.request_repaint_after(if self.next_poll.is_some() {
            POLL_EVERY
        } else {
            WATCH_EVERY
        });
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        self.take_in(ui.ctx());
        let ground = t.window;
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let mut action = None;
        let said = "Keep each drive in shape and see how healthy the disks are.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        if !self.elevated {
            let said = "Optimizing and wiping a drive need administrator rights.";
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
        ui.add_space(12.0);
        crate::widgets::body(ui, |ui| {
            let mut pressed: Option<Pressed> = None;
            if self.state.elsewhere {
                card(ui, t, |ui| {
                    let on_card = Ink::new(t.text, t.card);
                    text.label(
                        ui,
                        "Windows is optimizing or checking a drive",
                        Role::BodyStrong,
                        on_card,
                        None,
                    );
                    let room = ui.available_width();
                    let said = "Started outside FusionPC, probably Windows\u{2019} own weekly run. The buttons here wait for it.";
                    text.label(
                        ui,
                        said,
                        Role::Body,
                        Ink::new(t.secondary, t.card),
                        Some(room),
                    );
                    if let Some(note) = &self.state.stop_note {
                        let said = format!("Could not stop it: {note}");
                        text.label(
                            ui,
                            &said,
                            Role::Body,
                            Ink::new(t.caution, t.card),
                            Some(room),
                        );
                    }
                    ui.add_space(6.0);
                    if self.stop_button(ui, text, t) {
                        pressed = Some(Pressed::Stop);
                    }
                });
                ui.add_space(8.0);
            }
            // A result no drive can show, like a run that did not start.
            if let Some((headline, fine, lines)) = self
                .state
                .last
                .clone()
                .filter(|_| self.state.last_drive.is_none())
            {
                card(ui, t, |ui| {
                    let color = if fine { theme::AREA_FINE } else { t.caution };
                    text.label(
                        ui,
                        &headline,
                        Role::BodyStrong,
                        Ink::new(color, t.card),
                        None,
                    );
                    for line in &lines {
                        text.label(ui, line, Role::Body, Ink::new(t.secondary, t.card), None);
                    }
                });
                ui.add_space(8.0);
            }
            if self.state.drives.is_empty() {
                text.label(
                    ui,
                    "Windows did not list any drives.",
                    Role::Body,
                    quiet,
                    None,
                );
            }
            let today = fusionpc_core::system::today();
            let busy = diskpage::busy(&self.state);
            let drives = self.state.drives.clone();
            let disks = self.state.disks.clone();
            for group in diskpage::groups(&drives, disks.as_deref()) {
                card(ui, t, |ui| {
                    self.disk_head(ui, text, t, &group);
                    if group.drives.is_empty() {
                        hairline(ui, t);
                        let said = "No drive with a letter on this disk.";
                        text.label(ui, said, Role::Body, Ink::new(t.secondary, t.card), None);
                    }
                    for drive in &group.drives {
                        hairline(ui, t);
                        let media = group.disk.map(|d| d.media);
                        if let Some(p) = self.drive_section(ui, text, t, drive, media, busy, today)
                        {
                            pressed = Some(p);
                        }
                    }
                });
                ui.add_space(8.0);
            }
            ui.add_space(8.0);
            for (name, what) in diskpage::LEGEND {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(140.0, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(140.0);
                            text.label(ui, name, Role::BodyStrong, Ink::new(t.text, ground), None);
                        },
                    );
                    let room = ui.available_width();
                    text.label(ui, what, Role::Body, quiet, Some(room));
                });
                ui.add_space(6.0);
            }
            match pressed {
                Some(Pressed::Task(root, task)) => {
                    if !self.elevated && needs_admin(&self.state.drives, &root, task) {
                        action = Some(Action::RunAsAdmin);
                    } else if task == Task::Wipe {
                        self.state.wipe_asking = Some(root);
                        self.state.system_ok = false;
                        if let Some(ask) = diskpage::wipe_ask(&self.state) {
                            action = Some(Action::Ask(Question {
                                title: ask.title,
                                lines: ask.lines,
                                warning: ask.warning,
                                yes: Some("Wipe it".to_string()),
                                final_step: true,
                                check: ask.check.map(|words| (words, false)),
                                ..Question::default()
                            }));
                        }
                    } else {
                        self.start(ui.ctx(), &root, task);
                    }
                }
                Some(Pressed::Stop) => {
                    if self.elevated {
                        self.stop(ui.ctx());
                    } else {
                        action = Some(Action::RunAsAdmin);
                    }
                }
                Some(Pressed::Details) => self.state.details = !self.state.details,
                None => {}
            }
            action
        })
    }

    fn stop_button(&self, ui: &mut Ui, text: &mut Text, t: &Theme) -> bool {
        let label = if self.state.stopping {
            "Stopping\u{2026}"
        } else {
            "Stop"
        };
        let mut button = Button::new(label)
            .fits(&["Stop", "Stopping\u{2026}"])
            .enabled(!self.state.stopping);
        if !self.elevated {
            button = button.shield(true);
        }
        button.show(ui, text, t).clicked()
    }

    /// The top of a disk's card: its name, kind, size, wear and temperature, and its health.
    fn disk_head(&self, ui: &mut Ui, text: &mut Text, t: &Theme, group: &Group) {
        let removable = group.drives.iter().any(|d| d.removable);
        let (name, line) = match group.disk {
            Some(disk) if removable => (
                disk.name.clone(),
                format!("USB drive or memory card \u{b7} {}", human(disk.size)),
            ),
            Some(disk) => (disk.name.clone(), diskpage::disk_line(disk)),
            None if removable => ("USB drive or memory card".to_string(), String::new()),
            None => ("Disk".to_string(), String::new()),
        };
        let health: Option<(String, Color32)> = match group.disk {
            _ if removable => Some(("No health data over USB".into(), t.secondary)),
            Some(disk) if disk.health.is_empty() => None,
            Some(disk) => Some((
                disk.health.clone(),
                if disk.healthy() {
                    theme::AREA_FINE
                } else {
                    t.caution
                },
            )),
            None => None,
        };
        let on_card = Ink::new(t.text, t.card);
        let quiet = Ink::new(t.secondary, t.card);
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2(LETTER, 32.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_width(LETTER);
                    let glyph = if removable { "\u{E88E}" } else { "\u{EDA2}" };
                    text.label(ui, glyph, Role::IconLarge, on_card, None);
                },
            );
            ui.add_space(12.0);
            ui.vertical(|ui| {
                text.label(ui, &name, Role::BodyStrong, on_card, None);
                if !line.is_empty() {
                    text.label(ui, &line, Role::Caption, quiet, None);
                }
            });
            if let Some((words, color)) = health {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    text.label(ui, &words, Role::Body, Ink::new(color, t.card), None);
                });
            }
        });
    }

    /// One drive: letter, what it holds and how full, then the run going on it, or its last
    /// result and its buttons.
    #[allow(clippy::too_many_arguments)]
    fn drive_section(
        &self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        drive: &Drive,
        media: Option<Media>,
        busy: bool,
        today: Date,
    ) -> Option<Pressed> {
        let me = letter(&drive.root);
        let on_card = Ink::new(t.text, t.card);
        let quiet = Ink::new(t.secondary, t.card);
        let used = drive.usage.map_or(0.0, |u| {
            if u.total == 0 {
                0.0
            } else {
                1.0 - u.free as f32 / u.total as f32
            }
        });
        let free = drive.usage.map_or(String::new(), |u| {
            format!("{} free of {}", human(u.free), human(u.total))
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2(LETTER, 32.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_width(LETTER);
                    text.label(ui, &me, Role::BodyStrong, on_card, None);
                },
            );
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    text.label(ui, &diskpage::drive_kind(drive), Role::Caption, quiet, None);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        text.label(ui, &free, Role::Caption, quiet, None);
                    });
                });
                let width = ui.available_width();
                let (rect, _) = ui.allocate_exact_size(vec2(width, 4.0), Sense::hover());
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(2), t.track);
                let mut fill = rect;
                fill.set_width(rect.width() * used.clamp(0.0, 1.0));
                let color = if used > 0.9 {
                    t.nearly_full()
                } else {
                    t.accent
                };
                ui.painter().rect_filled(fill, CornerRadius::same(2), color);
            });
        });
        let mut pressed = None;
        let indent = LETTER + 12.0;
        ui.horizontal(|ui| {
            ui.add_space(indent);
            ui.vertical(|ui| {
                let room = ui.available_width();
                let run = diskpage::running_run(&self.state).filter(|r| letter(&r.drive) == me);
                let starting = self.state.starting.is_some()
                    && self.state.start_root.as_deref().is_some_and(|r| letter(r) == me);
                let wiping = self.state.running.as_ref().filter(|(r, _)| letter(r) == me);
                if let Some(run) = run {
                    if self.running_block(ui, text, t, drive, run, room) {
                        pressed = Some(Pressed::Stop);
                    }
                } else if starting {
                    text.label(ui, "Starting\u{2026}", Role::BodyStrong, on_card, None);
                    bar(ui, t);
                } else if let Some((root, _)) = wiping {
                    let title = format!("Wiping the free space of {root}");
                    text.label(ui, &title, Role::BodyStrong, on_card, None);
                    text.label(ui, "Overwriting the empty space", Role::Caption, quiet, None);
                    bar(ui, t);
                    text.label(ui, "This takes hours; keep FusionPC open.", Role::Caption, quiet, None);
                    if self.stop_button(ui, text, t) {
                        pressed = Some(Pressed::Stop);
                    }
                } else {
                    if let Some(p) = self.drive_status(ui, text, t, drive, media, today, room) {
                        pressed = Some(p);
                    }
                    ui.add_space(6.0);
                    // The buttons wrap in a narrow window instead of widening the page.
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        let tasks: &[(&str, Task)] = if drive.removable {
                            &[("Check for errors", Task::Check)]
                        } else {
                            &[
                                ("Optimize", Task::Optimize),
                                ("Check for errors", Task::Check),
                                ("Wipe free space", Task::Wipe),
                            ]
                        };
                        for (label, task) in tasks {
                            let shield = !self.elevated && needs_admin(std::slice::from_ref(drive), &drive.root, *task);
                            let mut button = Button::new(label).enabled(!busy || shield);
                            if shield {
                                button = button.shield(true);
                            }
                            if button.show(ui, text, t).clicked() {
                                pressed = Some(Pressed::Task(drive.root.clone(), *task));
                            }
                        }
                    });
                    if drive.removable {
                        let said = "No Optimize: a USB stick or card gets no trim over USB, and defragmenting it only wears it.";
                        text.label(ui, said, Role::Caption, quiet, Some(room));
                    }
                }
            });
        });
        ui.add_space(10.0);
        pressed
    }

    /// A run going on this drive: what, which step, how long so far, Stop, and what it means.
    #[allow(clippy::too_many_arguments)]
    fn running_block(
        &self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        drive: &Drive,
        run: &RunStatus,
        room: f32,
    ) -> bool {
        let (title, line) = diskpage::run_phase(run, diskpage::now());
        let note = if RunAction::from_id(&run.action) == Some(RunAction::Check) && drive.removable {
            if self.elevated {
                "The drive is locked while it is checked: files on it cannot be opened until it ends."
            } else {
                "The drive stays usable meanwhile."
            }
        } else {
            "Closing FusionPC does not stop it; Stop does."
        };
        let on_card = Ink::new(t.text, t.card);
        let quiet = Ink::new(t.secondary, t.card);
        text.label(ui, &title, Role::BodyStrong, on_card, None);
        text.label(ui, &line, Role::Caption, quiet, Some(room));
        bar(ui, t);
        text.label(ui, note, Role::Caption, quiet, Some(room));
        if let Some(note) = &self.state.stop_note {
            let said = format!("Could not stop it: {note}");
            text.label(
                ui,
                &said,
                Role::Caption,
                Ink::new(t.caution, t.card),
                Some(room),
            );
        }
        self.stop_button(ui, text, t)
    }

    /// The result of the last run on this drive, with its details when opened; otherwise when
    /// Windows last optimized it.
    #[allow(clippy::too_many_arguments)]
    fn drive_status(
        &self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        drive: &Drive,
        media: Option<Media>,
        today: Date,
        room: f32,
    ) -> Option<Pressed> {
        let me = letter(&drive.root);
        let last = self.state.last.as_ref().filter(|_| {
            self.state
                .last_drive
                .as_deref()
                .is_some_and(|d| letter(d) == me)
        });
        let (fine, words, lines): (bool, String, Vec<String>) =
            if let Some((headline, fine, lines)) = last {
                (*fine, headline.clone(), lines.clone())
            } else if drive.removable {
                return None;
            } else {
                let history = self.state.history.as_deref()?;
                let days = history
                    .iter()
                    .find(|(d, _)| *d == me)
                    .map(|(_, day)| day.days_until(today));
                let (fine, words) = diskpage::optimize_status(days, self.state.weekly);
                (fine, words, Vec::new())
            };
        let color = if fine { theme::AREA_FINE } else { t.caution };
        let mut pressed = None;
        // The mark, the words and Details on one line, centred on each other; Details at the right
        // end, one width for both its labels, so it never moves.
        {
            let ctx = ui.ctx().clone();
            let mark = if fine { "\u{E73E}" } else { "\u{E7BA}" };
            let mark_ink = Ink::new(color, t.card);
            let ink = Ink::new(t.text, t.card);
            let mark_size = text.measure(&ctx, mark, Role::IconSmall, mark_ink, None);
            let gap = 8.0;
            // What is left of the line, so a long status wraps instead of running off the card.
            let details = if lines.is_empty() {
                0.0
            } else {
                DETAILS_WIDTH + 12.0
            };
            let left = (ui.available_width() - details - mark_size.x - gap).max(120.0);
            let size = text.measure(&ctx, &words, Role::Body, ink, Some(left));
            let button = if lines.is_empty() {
                0.0
            } else {
                crate::widgets::BUTTON_HEIGHT
            };
            let height = size.y.max(button).max(mark_size.y);
            let (row, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            let middle = row.center().y;
            text.paint(
                ui,
                egui::pos2(row.left(), middle - mark_size.y / 2.0),
                mark,
                Role::IconSmall,
                mark_ink,
                None,
            );
            let at = egui::pos2(row.left() + mark_size.x + gap, middle - size.y / 2.0);
            text.paint(ui, at, &words, Role::Body, ink, Some(left));
            if !lines.is_empty() {
                let label = if self.state.details {
                    "Hide details"
                } else {
                    "Details"
                };
                let spot = egui::Rect::from_min_max(
                    egui::pos2(
                        row.right() - DETAILS_WIDTH,
                        middle - crate::widgets::BUTTON_HEIGHT / 2.0,
                    ),
                    egui::pos2(row.right(), middle + crate::widgets::BUTTON_HEIGHT / 2.0),
                );
                let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(spot));
                if Button::new(label)
                    .width(DETAILS_WIDTH)
                    .show(&mut inside, text, t)
                    .clicked()
                {
                    pressed = Some(Pressed::Details);
                }
            }
        }
        // An SSD Windows defragmented instead of trimming: say why, or it reads as a mistake.
        if media == Some(Media::Ssd) && last.is_some() && words.starts_with("Defragmented") {
            let said = "Windows cannot trim this disk (common for a virtual one), so it defragments it instead.";
            text.label(
                ui,
                said,
                Role::Caption,
                Ink::new(t.secondary, t.card),
                Some(room),
            );
        }
        if self.state.details && !lines.is_empty() {
            for line in &lines {
                let shown = match line.split_once(" = ") {
                    Some((name, value)) => format!("{}: {}", name.trim(), value.trim()),
                    None => line.clone(),
                };
                text.label(
                    ui,
                    &shown,
                    Role::Caption,
                    Ink::new(t.secondary, t.card),
                    Some(room),
                );
            }
        }
        pressed
    }
}

/// What was pressed on a drive.
enum Pressed {
    Task(String, Task),
    Stop,
    Details,
}

/// Whether a task on this drive needs administrator rights: all of them, except checking a USB
/// stick's exFAT or FAT, which is read-only.
fn needs_admin(drives: &[Drive], root: &str, task: Task) -> bool {
    match task {
        Task::Check => drives
            .iter()
            .find(|d| d.root == root)
            .is_none_or(|d| optimize::check_needs_admin(d.file_system.as_deref())),
        _ => true,
    }
}

fn hairline(ui: &mut Ui, t: &Theme) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, t.border);
}

/// A bar that keeps moving: none of Windows' tools says reliably how much is left.
fn bar(ui: &mut Ui, t: &Theme) {
    ui.scope(|ui| {
        ui.set_max_width(320.0);
        ProgressBar::new(None).show(ui, t);
    });
}
