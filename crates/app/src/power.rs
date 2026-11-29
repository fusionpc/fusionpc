//! Power plan: the plans Windows has, which one is in use, Use to switch, and the plan in use
//! before FusionPC's first switch put back with one more (`fusionpc_core::power`, through
//! Windows' own `powercfg`). Nothing here edits a plan's settings. Reading and switching run in
//! the background; both take a moment.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use fusionpc_core::power::{self, Read, Work};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, ProgressBar, Row, row};

#[derive(Default)]
pub struct PowerPage {
    read: Option<Read>,
    reading: Option<Receiver<Read>>,
    working: Option<Receiver<Result<String, String>>>,
    note: Option<Result<String, String>>,
}

impl PowerPage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.working.as_ref().map(|_| "changing the power plan")
    }

    fn read(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(power::read());
            ctx.request_repaint();
        });
        self.reading = Some(receive);
    }

    fn start(&mut self, ctx: &egui::Context, work: Work) {
        let Some(Ok((plans, _))) = &self.read else {
            return;
        };
        if self.working.is_some() {
            return;
        }
        let plans = plans.clone();
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(power::carry_out(work, &plans));
            ctx.request_repaint();
        });
        self.note = None;
        self.working = Some(receive);
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) {
        if self.read.is_none() && self.reading.is_none() {
            self.read(ui.ctx());
        }
        if let Some(reading) = &self.reading
            && let Ok(read) = reading.try_recv()
        {
            self.read = Some(read);
            self.reading = None;
        }
        if let Some(working) = &self.working
            && let Ok(done) = working.try_recv()
        {
            self.note = Some(done);
            self.working = None;
            self.read(ui.ctx());
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let line = power::status_line(self.read.as_ref());
        text.label(ui, &line, Role::Body, ink, Some(wrap));
        let busy = self.working.is_some() || self.reading.is_some();
        if self.working.is_some() {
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
            let Some(Ok((plans, original))) = self.read.clone() else {
                return;
            };
            let mut work = None;
            ui.add_space(20.0);
            text.label(ui, "Plans on this PC", Role::BodyStrong, ink, None);
            ui.add_space(8.0);
            ui.spacing_mut().item_spacing.y = row::SPACING;
            for (index, plan) in plans.iter().enumerate() {
                Row::new("\u{E945}", &plan.name, power::about(plan))
                    .status(if plan.active { "In use" } else { "" })
                    .show(ui, text, t, |ui, text| {
                        let said = format!("Use {}", plan.name);
                        if !plan.active
                            && Button::new("Use")
                                .spoken(&said)
                                .enabled(!busy)
                                .show(ui, text, t)
                                .clicked()
                        {
                            work = Some(Work::Use(index));
                        }
                    });
            }
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                if let Some(guid) = &original {
                    let name = plans
                        .iter()
                        .find(|p| p.guid.eq_ignore_ascii_case(guid))
                        .map_or("the plan you had", |p| p.name.as_str());
                    let label = format!("Put back {name}");
                    if Button::new(&label)
                        .enabled(!busy)
                        .show(ui, text, t)
                        .clicked()
                    {
                        work = Some(Work::PutBack);
                    }
                }
                if !plans.iter().any(power::is_ultimate)
                    && Button::new("Add Ultimate Performance")
                        .enabled(!busy)
                        .show(ui, text, t)
                        .clicked()
                {
                    work = Some(Work::AddUltimate);
                }
                if Button::new("Open Windows\u{2019} power settings")
                    .show(ui, text, t)
                    .clicked()
                {
                    let _ = fusionpc_win::shell_open("ms-settings:powersleep", "");
                }
            });
            ui.add_space(12.0);
            let said = "FusionPC remembers the plan you had before its first switch, so you can always go back.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            if plans.len() == 1 {
                let said = "Many newer PCs have only one plan; Windows\u{2019} power mode (Best performance, Balanced, Best power efficiency) is in its power settings.";
                text.label(ui, said, Role::Body, quiet, Some(wrap));
            }
            if let Some(work) = work {
                self.start(ui.ctx(), work);
            }
        })
    }
}
