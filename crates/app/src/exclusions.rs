//! Exclusions: folders and files FusionPC never cleans, searches or removes
//! (`%APPDATA%\FusionPC\exclusions.json`, shared with the command line;
//! `fusionpc_core::exclusions`). Type a full path and Add, or drop folders and files onto the
//! window. A file that exists but cannot be read is an error, never "no exclusions": cleaning
//! and searching stop until it is fixed, and Start over keeps the damaged file beside the new one.

use std::path::PathBuf;

use eframe::egui::Ui;
use fusionpc_core::exclusions;

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, Row, TextField, row};

pub struct ExclusionsPage {
    list: Result<Vec<PathBuf>, String>,
    typed: String,
    problem: Option<String>,
    /// Windows' picker, behind the two Browse buttons.
    picker: crate::widgets::picker::Picker,
}

impl Default for ExclusionsPage {
    fn default() -> Self {
        Self {
            list: exclusions::read_saved(),
            typed: String::new(),
            problem: None,
            picker: Default::default(),
        }
    }
}

impl ExclusionsPage {
    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) {
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let said = "Folders and files FusionPC never cleans, searches or removes. The command line uses the same list.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        ui.add_space(16.0);
        let list = match &mut self.list {
            Ok(list) => list,
            Err(why) => {
                let why = why.clone();
                text.label(
                    ui,
                    "Your exclusions list could not be read",
                    Role::BodyStrong,
                    ink,
                    None,
                );
                text.label(
                    ui,
                    &why,
                    Role::Body,
                    Ink::new(t.caution, ground),
                    Some(wrap),
                );
                let said = "Cleaning and searching are paused until this is fixed, so nothing you excluded is touched by accident. Starting over keeps the damaged file beside the new one (exclusions.json.damaged), so nothing is lost.";
                text.label(ui, said, Role::Body, quiet, Some(wrap));
                ui.add_space(8.0);
                if Button::new("Start a new, empty list")
                    .show(ui, text, t)
                    .clicked()
                {
                    match exclusions::start_over() {
                        Ok(()) => *self = Self::default(),
                        Err(why) => self.problem = Some(why),
                    }
                }
                if let Some(problem) = &self.problem {
                    text.label(
                        ui,
                        problem,
                        Role::Body,
                        Ink::new(t.caution, ground),
                        Some(wrap),
                    );
                }
                return;
            }
        };
        // Folders and files dropped on the window are added as they are.
        let dropped: Vec<PathBuf> = ui.ctx().input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        for path in dropped {
            let typed = path.to_string_lossy().into_owned();
            self.problem = exclusions::add_typed(list, &typed, &exclusions::save_list).err();
        }
        text.label(ui, "Add a folder or file", Role::BodyStrong, ink, None);
        ui.add_space(8.0);
        let mut add = false;
        let mut browse = None;
        // A path chosen with Browse fills the box, as one typed does.
        match self.picker.chosen() {
            Some(Ok(path)) => {
                self.typed = path.to_string_lossy().into_owned();
                self.problem = None;
            }
            Some(Err(why)) => self.problem = Some(format!("Windows' picker did not open: {why}")),
            None => {}
        }
        let picking = self.picker.open_now();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let field = TextField::new(
                &mut self.typed,
                "The full path, like C:\\Users\\you\\Documents\\Taxes",
            )
            .width(480.0)
            .show(ui, text, t);
            if field.changed() {
                self.problem = None;
            }
            for (label, kind) in [
                ("Browse folder", fusionpc_win::picker::Kind::Folder),
                ("Browse file", fusionpc_win::picker::Kind::File),
            ] {
                if Button::new(label)
                    .enabled(!picking)
                    .show(ui, text, t)
                    .clicked()
                {
                    browse = Some(kind);
                }
            }
            let entered =
                field.lost_focus() && ui.input(|i| i.key_pressed(eframe::egui::Key::Enter));
            let can = !self.typed.trim().is_empty();
            if Button::new("Add")
                .accent()
                .enabled(can)
                .show(ui, text, t)
                .clicked()
                || (entered && can)
            {
                add = true;
            }
        });
        if let Some(kind) = browse {
            let title = match kind {
                fusionpc_win::picker::Kind::Folder => "Choose a folder FusionPC must never touch",
                fusionpc_win::picker::Kind::File => "Choose a file FusionPC must never touch",
            };
            self.picker.open(ui.ctx(), kind, title);
        }
        if add {
            match exclusions::add_typed(list, &self.typed, &exclusions::save_list) {
                Ok(()) => {
                    self.typed.clear();
                    self.problem = None;
                }
                Err(why) => self.problem = Some(why),
            }
        }
        ui.add_space(4.0);
        match &self.problem {
            Some(problem) => {
                text.label(
                    ui,
                    problem,
                    Role::Body,
                    Ink::new(t.caution, ground),
                    Some(wrap),
                );
            }
            None => {
                let said = "Or drop folders and files onto this window. Anything inside a folder you add is left alone, and so is any folder that holds it.";
                text.label(ui, said, Role::Body, quiet, Some(wrap));
            }
        }
        crate::widgets::body(ui, |ui| {
            ui.add_space(20.0);
            let heading = format!("Excluded ({})", list.len());
            text.label(ui, &heading, Role::BodyStrong, ink, None);
            ui.add_space(8.0);
            if list.is_empty() {
                text.label(ui, "Nothing is excluded yet.", Role::Body, quiet, None);
            }
            ui.spacing_mut().item_spacing.y = row::SPACING;
            let mut remove = None;
            for (index, path) in list.iter().enumerate() {
                let name = path.to_string_lossy();
                let glyph = if path.is_file() {
                    "\u{E8A5}"
                } else {
                    "\u{E8B7}"
                };
                Row::new(glyph, &name, exclusions::kind(path)).show(ui, text, t, |ui, text| {
                    if Button::new("Remove").show(ui, text, t).clicked() {
                        remove = Some(index);
                    }
                });
            }
            if let Some(index) = remove {
                self.problem = exclusions::remove_at(list, index, &exclusions::save_list).err();
            }
        })
    }
}
