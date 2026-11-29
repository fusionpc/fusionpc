//! Help: the built-in guide (`fusionpc_core::help`), the same text as `fusionpc-cli guide` and
//! `docs/guide.md`. Each topic says what that part does, what it never does, how to undo it,
//! whether it needs administrator rights and the command-line way in, with a button to its page.
//! Every kind of change FusionPC can make follows. The search needs every typed word.

use eframe::egui::{Align, Layout, Ui, vec2};
use fusionpc_core::help::{self, Topic};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, TextField, card};

/// The width of a topic's labels, so the values line up.
const LABEL: f32 = 130.0;

#[derive(Default)]
pub struct HelpPage {
    typed: String,
}

impl HelpPage {
    /// Draws the page. Returns the page to open when a topic's button was pressed.
    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<&'static str> {
        let ground = t.window;
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let said = "How FusionPC looks after your PC: what each part does, what it never does, and how to undo it. The command line shows the same with fusionpc-cli guide.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        ui.add_space(12.0);
        TextField::new(
            &mut self.typed,
            "Search the help, like \u{201c}undo\u{201d} or \u{201c}Recycle Bin\u{201d}",
        )
        .search()
        .width(wrap.min(480.0))
        .show(ui, text, t);
        crate::widgets::body(ui, |ui| {
            ui.add_space(16.0);
            let found = help::matching(&self.typed);
            if found.is_empty() {
                text.label(
                    ui,
                    "Nothing in the help mentions that.",
                    Role::Body,
                    quiet,
                    None,
                );
            }
            let mut open = None;
            for topic in found {
                if let Some(tag) = topic_card(ui, text, t, topic) {
                    open = Some(tag);
                }
                ui.add_space(8.0);
            }
            let changes = help::changes_matching(&self.typed);
            if !changes.is_empty() {
                ui.add_space(12.0);
                let ink = Ink::new(t.text, ground);
                text.label(
                    ui,
                    "Every change FusionPC can make",
                    Role::BodyStrong,
                    ink,
                    None,
                );
                ui.add_space(8.0);
                for action in changes {
                    card(ui, t, |ui| {
                        let ink = Ink::new(t.text, t.card);
                        let room = ui.available_width();
                        text.label(ui, action.what, Role::Body, ink, Some(room));
                        ui.add_space(6.0);
                        line(ui, text, t, "Administrator", &action.rights.words());
                        line(ui, text, t, "Undo", &action.undo.words());
                        line(ui, text, t, "Command line", &action.cli.words());
                    });
                    ui.add_space(4.0);
                }
            }
            // Old page names (the app pages became the tabs of Applications) open where they live now.
            open.map(crate::menu::chosen_static)
        })
    }
}

/// One topic on a card; returns the page to open when its button was pressed.
fn topic_card(ui: &mut Ui, text: &mut Text, t: &Theme, topic: &Topic) -> Option<&'static str> {
    card(ui, t, |ui| {
        let ink = Ink::new(t.text, t.card);
        let mut open = None;
        ui.horizontal(|ui| {
            text.label(ui, topic.title, Role::BodyStrong, ink, None);
            if let Some(tag) = help::page_of(topic.id) {
                let page = crate::menu::chosen_static(tag);
                let label = crate::menu::label_of(page).unwrap_or(topic.title);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let said = format!("Open {label}");
                    if Button::new(&said).show(ui, text, t).clicked() {
                        open = Some(tag);
                    }
                });
            }
        });
        ui.add_space(6.0);
        let room = ui.available_width();
        text.label(ui, topic.what, Role::Body, ink, Some(room));
        ui.add_space(6.0);
        line(ui, text, t, "It never", topic.never);
        line(ui, text, t, "Undo", topic.undo);
        line(ui, text, t, "Administrator", topic.admin);
        line(ui, text, t, "Command line", topic.command);
        open
    })
}

/// A label and its value, the value wrapping beside the label.
fn line(ui: &mut Ui, text: &mut Text, t: &Theme, label: &str, value: &str) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(vec2(LABEL, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(LABEL);
            let quiet = Ink::new(t.secondary, t.card);
            text.label(ui, label, Role::Caption, quiet, Some(LABEL - 12.0));
        });
        let room = ui.available_width();
        text.label(
            ui,
            value,
            Role::Caption,
            Ink::new(t.text, t.card),
            Some(room),
        );
    });
    ui.add_space(4.0);
}

#[cfg(test)]
mod tests {
    use fusionpc_core::help::TOPICS;

    #[test]
    fn every_topic_opens_a_page_in_this_menu() {
        for topic in TOPICS {
            if let Some(tag) = fusionpc_core::help::page_of(topic.id) {
                let page = crate::menu::chosen_static(tag);
                assert!(crate::menu::is_page(page), "{}: {tag}", topic.id);
                // Only the Health check lives on the Overview; anything else landing there is lost.
                assert!(
                    page != "home" || tag == "home" && topic.id == "health",
                    "{}: {tag} lands nowhere",
                    topic.id
                );
            }
        }
    }
}
