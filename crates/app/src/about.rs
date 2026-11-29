//! About: the version, the licence (its full text), what FusionPC never does with your data, this
//! PC, and where FusionPC keeps its files, each with Open (`fusionpc_core::about`).

use eframe::egui::{Align, Layout, Ui, vec2};
use fusionpc_core::about;

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, Row, row};

/// The width of the facts' labels, so the values line up.
const LABEL: f32 = 170.0;

/// What the page asks the shell to do.
pub enum Action {
    /// From FusionPC's own updates.
    Update(crate::selfupdate::Action),
    /// Open the Report a problem dialog.
    Report,
}

#[derive(Default)]
pub struct AboutPage {
    /// What the last report did: cut to fit, saved where, or why not.
    pub report_note: Option<String>,
    /// This PC, read once.
    system: Option<String>,
    /// Why a folder did not open.
    note: Option<String>,
}

impl AboutPage {
    /// Draws the page, with FusionPC's own updates under the facts. Returns what they ask.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        updates: &mut crate::selfupdate::SelfUpdate,
    ) -> Option<Action> {
        let system = self
            .system
            .get_or_insert_with(|| fusionpc_core::system::read_here().summary())
            .clone();
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let said = "Your PC\u{2019}s fusion reactor: it keeps Windows clean, light and quick, and you can undo anything. Free and open source.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        crate::widgets::body(ui, |ui| {
            ui.add_space(16.0);
            for (label, value) in about::facts(&system) {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(LABEL, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(LABEL);
                            text.label(ui, label, Role::Body, quiet, Some(LABEL - 16.0));
                        },
                    );
                    let room = ui.available_width();
                    text.label(ui, &value, Role::Body, ink, Some(room));
                });
                ui.add_space(10.0);
            }
            let mut action = updates.show(ui, text, t).map(Action::Update);
            ui.add_space(20.0);
            text.label(ui, "Report a problem", Role::BodyStrong, ink, None);
            ui.add_space(8.0);
            crate::widgets::card(ui, t, |ui| {
                let room = ui.available_width();
                let on_card = Ink::new(t.text, t.card);
                let said = "Something went wrong? FusionPC writes the report with you; you read all of it, and nothing is sent unless you send it.";
                text.label(ui, said, Role::Body, on_card, Some(room));
                if let Some(note) = &self.report_note {
                    text.label(
                        ui,
                        note,
                        Role::Caption,
                        Ink::new(t.caution, t.card),
                        Some(room),
                    );
                }
                ui.add_space(10.0);
                if Button::new("Report a problem").show(ui, text, t).clicked() {
                    action = Some(Action::Report);
                }
            });
            ui.add_space(12.0);
            text.label(
                ui,
                "Where FusionPC keeps things",
                Role::BodyStrong,
                ink,
                None,
            );
            ui.add_space(8.0);
            ui.spacing_mut().item_spacing.y = row::SPACING;
            let mut open = None;
            for (glyph, title, detail, folder) in about::places() {
                Row::new(glyph, title, &detail).show(ui, text, t, |ui, text| {
                    if Button::new("Open").show(ui, text, t).clicked() {
                        open = Some(folder);
                    }
                });
            }
            if let Some(folder) = open {
                self.note = about::open_folder(folder).err();
            }
            ui.add_space(8.0);
            let said = "Each change also goes to the Windows Application log, under the source FusionPC, where Event Viewer shows it.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            if let Some(note) = &self.note {
                text.label(
                    ui,
                    note,
                    Role::Body,
                    Ink::new(t.caution, ground),
                    Some(wrap),
                );
            }
            ui.add_space(20.0);
            text.label(ui, "Licence", Role::BodyStrong, ink, None);
            ui.add_space(8.0);
            text.label(ui, about::LICENSE.trim(), Role::Caption, quiet, Some(wrap));
            action
        })
    }
}
