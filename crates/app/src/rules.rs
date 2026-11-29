//! Custom rules: cleaning rules the person writes (a folder, an optional file pattern, a minimum
//! age), saved in `%APPDATA%\FusionPC\custom-rules.json` and shared with the command line
//! (`fusionpc_core::custom`). Each becomes an ordinary Junk files rule: medium risk, never
//! selected for you, through the same review. A file that cannot be read pauses cleaning until
//! it is fixed here; Start over keeps the damaged file beside the new one.

use eframe::egui::{Align, Layout, Ui, vec2};
use fusionpc_core::custom::{self, CustomRule};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, CheckBox, Question, Row, TextField, card, row};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`RulesPage::remove`].
    Ask(Question),
}

/// The width of the form's labels.
const LABEL: f32 = 150.0;

pub struct RulesPage {
    list: Result<Vec<CustomRule>, String>,
    name: String,
    folder: String,
    pattern: String,
    age: String,
    recycle: bool,
    /// The rule asked about before it is removed.
    removing: Option<usize>,
    problem: Option<String>,
}

impl Default for RulesPage {
    fn default() -> Self {
        Self {
            list: custom::read_saved(),
            name: String::new(),
            folder: String::new(),
            pattern: String::new(),
            age: String::new(),
            // The safer choice: what a new rule removes can be brought back.
            recycle: true,
            removing: None,
            problem: None,
        }
    }
}

impl RulesPage {
    /// Removes the rule asked about, after the person said yes.
    pub fn remove(&mut self) {
        let Some(index) = self.removing.take() else {
            return;
        };
        let Ok(list) = &mut self.list else {
            return;
        };
        if index >= list.len() {
            return;
        }
        let mut changed = list.clone();
        changed.remove(index);
        match custom::save_list(&changed) {
            Ok(()) => {
                *list = changed;
                self.problem = None;
            }
            Err(why) => self.problem = Some(format!("The list could not be saved: {why}")),
        }
    }

    fn add(&mut self) {
        let Ok(list) = &mut self.list else {
            return;
        };
        let rule = match custom::rule_from(
            &self.name,
            &self.folder,
            &self.pattern,
            &self.age,
            self.recycle,
        ) {
            Ok(rule) => rule,
            Err(why) => {
                self.problem = Some(why);
                return;
            }
        };
        let mut changed = list.clone();
        changed.push(rule);
        match custom::save_list(&changed) {
            Ok(()) => {
                *list = changed;
                self.name.clear();
                self.folder.clear();
                self.pattern.clear();
                self.age.clear();
                self.problem = None;
            }
            Err(why) => self.problem = Some(format!("The rule could not be saved: {why}")),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let caution = Ink::new(t.caution, ground);
        let wrap = ui.available_width();
        let said = "Your own cleaning rules. They show on the Junk files page like the others: never selected for you, reviewed and confirmed before anything goes. The command line uses the same list.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        ui.add_space(16.0);
        if let Err(why) = &self.list {
            let why = why.clone();
            text.label(
                ui,
                "Your custom rules could not be read",
                Role::BodyStrong,
                ink,
                None,
            );
            text.label(ui, &why, Role::Body, caution, Some(wrap));
            let said = "Cleaning is paused until this is fixed, so a broken file never changes what is cleaned. Starting over keeps the damaged file beside the new one (custom-rules.json.damaged), so nothing is lost.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            ui.add_space(8.0);
            if Button::new("Start a new, empty list")
                .show(ui, text, t)
                .clicked()
            {
                match custom::start_over() {
                    Ok(()) => *self = Self::default(),
                    Err(why) => self.problem = Some(why),
                }
            }
            if let Some(problem) = &self.problem {
                text.label(ui, problem, Role::Body, caution, Some(wrap));
            }
            return None;
        }
        let mut add = false;
        card(ui, t, |ui| {
            let on_card = Ink::new(t.text, t.card);
            text.label(ui, "Add a rule", Role::BodyStrong, on_card, None);
            ui.add_space(10.0);
            let fields: [(&str, &mut String, &str); 4] = [
                ("Name", &mut self.name, "Old game builds"),
                (
                    "Folder",
                    &mut self.folder,
                    "The full path, like C:\\Users\\you\\Downloads\\old-builds",
                ),
                (
                    "Files",
                    &mut self.pattern,
                    "Empty for everything, or a pattern like *.tmp",
                ),
                ("Older than (days)", &mut self.age, "Empty for any age"),
            ];
            for (label, value, hint) in fields {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(LABEL, 32.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(LABEL);
                            text.label(ui, label, Role::Body, on_card, None);
                        },
                    );
                    let room = ui.available_width().min(520.0);
                    if TextField::new(value, hint)
                        .width(room)
                        .show(ui, text, t)
                        .changed()
                    {
                        self.problem = None;
                    }
                });
                ui.add_space(8.0);
            }
            CheckBox::new(
                &mut self.recycle,
                "Send to the Recycle Bin instead of deleting for good",
            )
            .show(ui, text, t);
            ui.add_space(10.0);
            let ready = !self.name.trim().is_empty() && !self.folder.trim().is_empty();
            if Button::new("Add rule")
                .accent()
                .enabled(ready)
                .show(ui, text, t)
                .clicked()
            {
                add = true;
            }
            ui.add_space(6.0);
            let room = ui.available_width();
            match &self.problem {
                Some(problem) => {
                    let ink = Ink::new(t.caution, t.card);
                    text.label(ui, problem, Role::Body, ink, Some(room));
                }
                None => {
                    let said = "Drive roots and top-level folders like C:\\Users are refused. Your exclusions and protected places still apply.";
                    let ink = Ink::new(t.secondary, t.card);
                    text.label(ui, said, Role::Body, ink, Some(room));
                }
            }
        });
        if add {
            self.add();
        }
        crate::widgets::body(ui, |ui| {
            let list = self.list.as_ref().map(Vec::as_slice).unwrap_or_default();
            ui.add_space(20.0);
            let heading = format!("Your rules ({})", list.len());
            text.label(ui, &heading, Role::BodyStrong, ink, None);
            ui.add_space(8.0);
            if list.is_empty() {
                text.label(ui, "No rules of your own yet.", Role::Body, quiet, None);
            }
            ui.spacing_mut().item_spacing.y = row::SPACING;
            let mut asked = None;
            for (index, rule) in list.iter().enumerate() {
                Row::new("\u{E71C}", &rule.name, &custom::describe(rule)).show(
                    ui,
                    text,
                    t,
                    |ui, text| {
                        if Button::new("Remove").show(ui, text, t).clicked() {
                            asked = Some((index, rule.name.clone()));
                        }
                    },
                );
            }
            ui.add_space(12.0);
            let said = "Rule packs (sharing rules as a file) are on the command line: fusionpc-cli rules export and fusionpc-cli rules import.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            let (index, name) = asked?;
            self.removing = Some(index);
            Some(Action::Ask(Question::new(
                "Remove this rule?",
                vec![name],
                "Remove",
            )))
        })
    }
}
