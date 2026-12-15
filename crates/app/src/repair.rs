//! Repair: four repairs for when something is not working (`fusionpc_core::repair`). Each says
//! when to use it and what it does; it starts after the one question, and every repair needs
//! administrator rights. A repair runs in FusionPC's command line, left running on its own, so
//! closing the window does not stop it halfway; the page reads how far it is from the status file
//! each second while one runs, and shows the last one's result when it opens.
//!
//! Below, Windows' own tools (Device Manager, Disk Management and the rest) open the way the Run
//! box would, each with the icon Windows gives its file; FusionPC only links to them.

use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Ui};
use fusionpc_core::repair::{self, CLASSIC_TOOLS, Reading, Repair, Tracker};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, ProgressBar, Question, Row, row};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`RepairPage::start`].
    Ask(Question),
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
}

pub struct RepairPage {
    tracker: Tracker,
    /// The repair asked about.
    asked: Option<Repair>,
    reading: Option<Receiver<Reading>>,
    /// Read once when the page opens, then each second while a repair runs.
    looked: bool,
    icons: Vec<Option<TextureHandle>>,
    loading: Option<Receiver<(usize, ColorImage)>>,
    elevated: bool,
    /// The places in `CLASSIC_TOOLS` of the tools this Windows has.
    tools: Vec<usize>,
}

impl Default for RepairPage {
    fn default() -> Self {
        Self {
            tracker: Tracker::default(),
            asked: None,
            reading: None,
            looked: false,
            icons: vec![None; CLASSIC_TOOLS.len()],
            loading: None,
            elevated: fusionpc_win::is_elevated() == Some(true),
            tools: fusionpc_win::windows_folder()
                .map(|w| repair::tools_here(&w.join("System32")))
                .unwrap_or_default(),
        }
    }
}

/// How often the status file is read while a repair runs.
const POLL_EVERY: Duration = Duration::from_secs(1);

impl RepairPage {
    fn read(&mut self, ctx: &egui::Context) {
        if self.reading.is_some() {
            return;
        }
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(repair::read_reading());
            ctx.request_repaint();
        });
        self.reading = Some(receive);
    }

    fn load_icons(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let Some(system32) = fusionpc_win::windows_folder().map(|w| w.join("System32")) else {
                return;
            };
            for (index, (_, _, _, target)) in CLASSIC_TOOLS.iter().enumerate() {
                let (file, at) = repair::tool_icon_source(target);
                if file.is_empty() {
                    continue;
                }
                let Ok(icon) = fusionpc_win::icon::resource_icon(&system32.join(file), at) else {
                    continue;
                };
                let size = [icon.width as usize, icon.height as usize];
                if icon.rgba.len() != size[0] * size[1] * 4 {
                    continue;
                }
                let image = ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
                if send.send((index, image)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        self.loading = Some(receive);
    }

    /// Starts the repair asked about, after the person said yes.
    pub fn start(&mut self, ctx: &egui::Context) {
        if let Some(chosen) = self.asked.take()
            && self.tracker.begin(chosen)
        {
            self.read(ctx);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        if !self.looked {
            self.looked = true;
            self.read(ui.ctx());
            self.load_icons(ui.ctx());
        }
        if let Some(reading) = &self.reading
            && let Ok(arrived) = reading.try_recv()
        {
            self.reading = None;
            if self.tracker.arrived(arrived) {
                // Read again in a second, while the repair runs.
                let ctx = ui.ctx().clone();
                let (send, receive) = channel();
                std::thread::spawn(move || {
                    std::thread::sleep(POLL_EVERY);
                    let _ = send.send(repair::read_reading());
                    ctx.request_repaint();
                });
                self.reading = Some(receive);
            }
        }
        if let Some(loading) = &self.loading {
            while let Ok((index, image)) = loading.try_recv() {
                let name = format!("tool-{index}");
                let texture = ui.ctx().load_texture(name, image, TextureOptions::LINEAR);
                if let Some(slot) = self.icons.get_mut(index) {
                    *slot = Some(texture);
                }
            }
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let caution = Ink::new(t.caution, ground);
        let wrap = ui.available_width();
        let mut action = None;
        let said = "For when something is not working. Each repair uses Windows\u{2019} own tools.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        if !self.elevated {
            let said = "Repairs need administrator rights.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            ui.add_space(8.0);
            if Button::new("Run as administrator")
                .shield(true)
                .show(ui, text, t)
                .clicked()
            {
                action = Some(Action::RunAsAdmin);
            }
        }
        if let (Some(program), None) = (self.tracker.windows_busy, self.tracker.running) {
            ui.add_space(8.0);
            let said = format!(
                "Windows is repairing its files now ({program}), started outside FusionPC. Wait for it to end before starting a repair here."
            );
            text.label(ui, &said, Role::Body, caution, Some(wrap));
        }
        ui.add_space(16.0);
        crate::widgets::body(ui, |ui| {
            let busy = self.tracker.running.is_some() || self.tracker.windows_busy.is_some();
            for chosen in Repair::ALL {
                ui.spacing_mut().item_spacing.y = row::SPACING;
                let running = self.tracker.running == Some(chosen);
                let (title, detail) = repair::question_words(chosen);
                let glyph = glyph(chosen);
                Row::new(glyph, chosen.title(), &detail)
                    .status(if running { "Working\u{2026}" } else { "" })
                    .show(ui, text, t, |ui, text| {
                        if !running
                            && Button::new(repair::verb(chosen))
                                .enabled(self.elevated && !busy)
                                .show(ui, text, t)
                                .clicked()
                        {
                            self.asked = Some(chosen);
                            action = Some(Action::Ask(Question::new(
                                title.clone(),
                                vec![detail.clone()],
                                "Start",
                            )));
                        }
                    });
                ui.spacing_mut().item_spacing.y = 4.0;
                if running {
                    ui.add_space(4.0);
                    let status = self
                        .tracker
                        .status
                        .as_ref()
                        .filter(|s| s.finished.is_none());
                    ui.scope(|ui| {
                        ui.set_max_width(320.0);
                        let value = status.and_then(|s| s.percent).map(|p| p / 100.0);
                        ProgressBar::new(value).show(ui, t);
                    });
                    if let Some(status) = status {
                        let line = format!("{}: {}", repair::running_line(status), status.doing);
                        text.label(ui, &line, Role::Body, quiet, Some(wrap));
                    }
                    let said = "It cannot be stopped, because stopping a repair halfway is not known to be safe. It keeps going if you close FusionPC; keep the PC on until it is done.";
                    text.label(ui, said, Role::Body, quiet, Some(wrap));
                }
                if let Some(status) = &self.tracker.cut_off
                    && status.repair == chosen.id()
                {
                    let said = format!(
                        "The one started at {} stopped before it finished, at step {} of {}: the PC was restarted or it was ended. Start it again.",
                        repair::clock(status.started),
                        status.step.max(1),
                        status.steps
                    );
                    text.label(ui, &said, Role::Body, caution, Some(wrap));
                }
                if let Some((done, result)) = &self.tracker.last
                    && *done == chosen
                {
                    let (mut headline, fine) = repair::result_line(chosen, result);
                    if let Some(status) = &self.tracker.status
                        && let Some(finished) = status.finished
                        && status.repair == chosen.id()
                    {
                        headline.push_str(&format!(" (finished {})", repair::when(finished)));
                    }
                    let color = if fine { ink } else { caution };
                    text.label(ui, &headline, Role::Body, color, Some(wrap));
                    if let Ok(outcome) = result {
                        for line in &outcome.lines {
                            let line = format!("\u{2022} {line}");
                            text.label(ui, &line, Role::Body, quiet, Some(wrap));
                        }
                    }
                }
                ui.add_space(4.0);
            }

            ui.add_space(20.0);
            text.label(ui, "Windows\u{2019} own tools", Role::BodyStrong, ink, None);
            ui.add_space(8.0);
            ui.spacing_mut().item_spacing.y = row::SPACING;
            for &index in &self.tools {
                let Some((glyph, name, detail, target)) = CLASSIC_TOOLS.get(index) else {
                    continue;
                };
                let picture = self
                    .icons
                    .get(index)
                    .and_then(Option::as_ref)
                    .map(TextureHandle::id);
                Row::new(glyph, name, detail)
                    .picture(picture)
                    .show(ui, text, t, |ui, text| {
                        let said = format!("Open {name}");
                        let button = Button::new("Open").spoken(&said).show(ui, text, t);
                        if button.clicked() {
                            let _ = fusionpc_win::shell_open(target, "");
                        }
                    });
            }
            action
        })
    }
}

/// The glyph on each repair's row.
fn glyph(chosen: Repair) -> &'static str {
    match chosen {
        Repair::SystemFiles => "\u{E90F}",
        Repair::WindowsUpdate => "\u{E895}",
        Repair::Network => "\u{E968}",
        Repair::Clock => "\u{E823}",
    }
}
