//! The Windows features tab of Applications: the reviewed list from `fusionpc_core::features`
//! (.NET 3.5, WSL, Windows Sandbox, Hyper-V and the rest), each with a switch. Switching runs
//! FusionPC's own `feature` action (the DISM API) in the background, needs administrator rights
//! and most often a restart. Without the rights the switches are greyed and the tab offers to run
//! FusionPC as administrator.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use fusionpc_core::features::{self, Status};
use fusionpc_core::scan::system_env;

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, ProgressBar, Row, Toggle, row};

type List = Result<Vec<Status>, String>;

#[derive(Default)]
pub struct FeaturesTab {
    list: Option<List>,
    reading: Option<Receiver<List>>,
    /// The entry being switched now, and what the switch will say.
    running: Option<(&'static str, Receiver<Result<String, String>>)>,
    note: Option<Result<String, String>>,
    elevated: Option<bool>,
}

impl FeaturesTab {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.running.as_ref().map(|_| "changing a Windows feature")
    }

    fn read(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(features::read(&system_env).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
        self.list = None;
        self.reading = Some(receive);
    }

    /// Draws the tab. Returns true when Run as administrator was pressed.
    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> bool {
        let elevated = *self
            .elevated
            .get_or_insert_with(|| fusionpc_win::is_elevated() == Some(true));
        if self.list.is_none() && self.reading.is_none() {
            self.read(ui.ctx());
        }
        if let Some(reading) = &self.reading
            && let Ok(list) = reading.try_recv()
        {
            self.list = Some(list);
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
        let wrap = ui.available_width();
        let running = self.running.as_ref().map(|(id, _)| *id);
        let line = features::status_line(self.list.as_ref(), running);
        text.label(ui, &line, Role::Body, Ink::new(t.text, ground), Some(wrap));
        let mut to_admin = false;
        if !elevated {
            let said = "Windows features can only be switched as administrator.";
            text.label(
                ui,
                said,
                Role::Body,
                Ink::new(t.secondary, ground),
                Some(wrap),
            );
            ui.add_space(8.0);
            to_admin = Button::new("Run as administrator")
                .shield(true)
                .show(ui, text, t)
                .clicked();
        }
        let busy = self.running.is_some() || self.reading.is_some();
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
            ui.add_space(12.0);
            let Some(Ok(list)) = &self.list else {
                if let Some(Err(why)) = &self.list {
                    text.label(ui, why, Role::Body, Ink::new(t.caution, ground), Some(wrap));
                }
                return to_admin;
            };
            ui.spacing_mut().item_spacing.y = row::SPACING;
            let mut switched = None;
            for status in list {
                let entry = status.entry;
                let mut detail = entry.description.to_string();
                if let Some(note) = entry.note {
                    detail.push(' ');
                    detail.push_str(note);
                }
                let state = if status.absent {
                    "Not on this edition"
                } else if status.partly {
                    "Partly on"
                } else {
                    ""
                };
                let mut on = status.on;
                let (_, response) = Row::new("\u{E74C}", entry.name, &detail)
                    .status(state)
                    .show(ui, text, t, |ui, text| {
                        if status.absent {
                            return None;
                        }
                        Some(
                            Toggle::new(&mut on, "")
                                .name(entry.name)
                                .enabled(elevated && !busy)
                                .show(ui, text, t),
                        )
                    });
                if response.is_some_and(|r| r.changed()) {
                    switched = Some((entry.id, on));
                }
            }
            if let Some((id, on)) = switched {
                let (send, receive) = channel();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ = send.send(features::switch(id, on));
                    ctx.request_repaint();
                });
                self.note = None;
                self.running = Some((id, receive));
            }
            to_admin
        })
    }
}
