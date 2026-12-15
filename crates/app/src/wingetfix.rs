//! The Repair WinGet row, under a message that WinGet is missing or does not answer (Catalog and
//! Updates): registers App Installer again for this account ([`fusionpc_core::winget_repair`]),
//! and when App Installer is not on the PC, opens its Microsoft Store page.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use fusionpc_core::winget_repair;

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::Button;

/// The message's height: three lines of body text; a longer one scrolls inside it, so nothing
/// under the row moves when the message changes.
const MESSAGE_HEIGHT: f32 = 60.0;

#[derive(Default)]
pub struct WingetFix {
    running: Option<Receiver<Result<String, String>>>,
    said: Option<Result<String, String>>,
}

impl WingetFix {
    /// Whether a repair runs or has said something: the page keeps the row while so, also once
    /// WinGet answers again.
    pub fn active(&self) -> bool {
        self.running.is_some() || self.said.is_some()
    }

    /// The buttons and what the last repair said. True once, when a repair has just worked: the
    /// page asks WinGet again.
    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> bool {
        let mut worked = false;
        if let Some(running) = &self.running
            && let Ok(result) = running.try_recv()
        {
            worked = result.is_ok();
            self.said = Some(result);
            self.running = None;
            ui.ctx().request_repaint();
        }
        let missing = matches!(&self.said, Some(Err(e)) if e == winget_repair::NOT_ON_THIS_PC);
        ui.add_space(8.0);
        // One row whatever state it is in, so nothing under it moves.
        let row = egui::vec2(ui.available_width(), crate::widgets::BUTTON_HEIGHT);
        let (mut repair, mut store) = (false, false);
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(row);
                ui.spacing_mut().item_spacing.x = 8.0;
                repair = Button::new("Repair WinGet")
                    .enabled(self.running.is_none())
                    .show(ui, text, t)
                    .clicked();
                store = Button::new("Open in the Microsoft Store")
                    .enabled(missing)
                    .show(ui, text, t)
                    .clicked();
            },
        );
        if repair {
            self.start(ui.ctx());
        }
        if store {
            let _ = fusionpc_win::shell_open(winget_repair::STORE_PAGE, "");
        }
        let ground = t.window;
        let wrap = ui.available_width();
        let (line, color) = match (&self.running, &self.said) {
            (Some(_), _) => (
                "Registering App Installer again for this account\u{2026}".to_string(),
                t.secondary,
            ),
            (None, Some(Ok(said))) => (said.clone(), t.text),
            (None, Some(Err(why))) => (why.clone(), t.caution),
            (None, None) => (
                "Repair WinGet registers App Installer, which brings WinGet, again for this \
                 account. It needs no administrator rights."
                    .to_string(),
                t.secondary,
            ),
        };
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("winget-fix-message")
            .max_height(MESSAGE_HEIGHT)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_height(MESSAGE_HEIGHT);
                text.label(ui, &line, Role::Body, Ink::new(color, ground), Some(wrap));
            });
        worked
    }

    /// A row whose repair has just ended with `result`, for tests.
    #[cfg(test)]
    pub fn ended(result: Result<String, String>) -> Self {
        let (send, receive) = channel();
        let _ = send.send(result);
        WingetFix {
            running: Some(receive),
            said: None,
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(winget_repair::repair());
            ctx.request_repaint();
        });
        self.running = Some(receive);
        self.said = None;
    }
}
