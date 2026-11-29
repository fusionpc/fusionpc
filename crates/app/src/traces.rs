//! Traces: the history lists Windows and Office keep of what you typed, searched and opened, and
//! the clipboard (`fusionpc_core::traces`). Selected lists are cleared after the one question,
//! their entries saved to a backup first; each backup can be restored from the same page.

use std::time::SystemTime;

use eframe::egui::Ui;
use fusionpc_core::registry::SystemRegistry;
use fusionpc_core::traces::{self, Note, PrivacyState};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, CheckBox, Question, Row, row};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`TracesPage::clear`].
    Ask(Question),
}

#[derive(Default)]
pub struct TracesPage {
    state: Option<PrivacyState>,
}

impl TracesPage {
    /// Counts the lists again, keeping the selections of lists that still hold something, and
    /// shows `note` (or the one already showing).
    fn refresh(&mut self, note: Option<Note>) {
        let mut fresh = traces::read(&SystemRegistry);
        if let Some(old) = &self.state {
            for (row, before) in fresh.rows.iter_mut().zip(&old.rows) {
                row.selected = before.selected && row.count > 0;
            }
            fresh.clipboard = old.clipboard;
            fresh.note = note.or_else(|| old.note.clone());
        } else {
            fresh.note = note;
        }
        fresh.backups = traces::backup_dir()
            .map(|dir| traces::backups_in(&dir))
            .unwrap_or_default();
        self.state = Some(fresh);
    }

    /// Saves a backup, then clears what is selected, after the person said yes. Nothing changes
    /// if the backup fails. Returns whether anything was cleared.
    pub fn clear(&mut self) -> bool {
        let Some(state) = &mut self.state else {
            return false;
        };
        let note = match traces::backup_dir() {
            Some(dir) => {
                traces::clear_selected(&SystemRegistry, &dir, SystemTime::now(), state, &|| {
                    fusionpc_win::clear_clipboard()
                })
            }
            None => Note {
                headline: "Nothing was cleared.".into(),
                problems: vec!["FusionPC could not find its data folder for the backup.".into()],
            },
        };
        state.clipboard = false;
        self.refresh(Some(note));
        true
    }

    /// Draws the page. Returns a question to ask, and whether a backup was restored (so the
    /// Overview checks again).
    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> (Option<Action>, bool) {
        if self.state.is_none() {
            // A few registry reads: quick, so here.
            self.refresh(None);
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let caution = Ink::new(t.caution, ground);
        let wrap = ui.available_width();
        let mut action = None;
        let mut count_again = false;
        let mut restore = None;
        let Some(state) = &mut self.state else {
            return (None, false);
        };
        let said = format!(
            "{}. The history lists Windows and Office keep of what you typed, searched and opened.",
            traces::overview_line(state)
        );
        text.label(ui, &said, Role::Body, ink, Some(wrap));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let what = traces::what_is_selected(state, false);
            let label = if what.is_empty() {
                "Clear".to_string()
            } else {
                format!("Clear {what}")
            };
            if Button::new(&label)
                .accent()
                .enabled(traces::can_clear(state))
                .show(ui, text, t)
                .clicked()
            {
                let (title, lines) = traces::confirm_lines(state);
                action = Some(Action::Ask(Question::new(title, lines, "Clear")));
            }
            count_again = Button::new("Count again").show(ui, text, t).clicked();
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 24.0;
            let mut all = traces::select_state(state) == Some(true);
            if CheckBox::new(&mut all, "Select all")
                .ground(ground)
                .show(ui, text, t)
                .changed()
            {
                traces::toggle_all(state);
            }
            CheckBox::new(&mut state.clipboard, "The clipboard too")
                .ground(ground)
                .show(ui, text, t);
        });
        if let Some(note) = &state.note {
            ui.add_space(8.0);
            text.label(ui, &note.headline, Role::Body, ink, Some(wrap));
            for problem in &note.problems {
                text.label(ui, problem, Role::Body, caution, Some(wrap));
            }
        }
        let to_restore = crate::widgets::body(ui, |ui| {
            let mut group = "";
            let mut switched = None;
            for (index, item) in state.rows.iter().enumerate() {
                if item.group != group {
                    group = item.group;
                    ui.add_space(20.0);
                    text.label(ui, group, Role::BodyStrong, ink, None);
                    ui.add_space(8.0);
                }
                ui.spacing_mut().item_spacing.y = row::SPACING;
                let mut on = item.selected;
                let count = if item.count == 0 {
                    "Empty".to_string()
                } else {
                    traces::entries(item.count)
                };
                let (_, response) = Row::new("\u{E81C}", item.name, item.description)
                    .status(&count)
                    .show(ui, text, t, |ui, text| {
                        CheckBox::new(&mut on, "")
                            .name(item.name)
                            .enabled(item.count > 0)
                            .show(ui, text, t)
                    });
                if response.changed() {
                    switched = Some((index, on));
                }
            }
            if let Some((index, on)) = switched {
                traces::set_selected(state, index, on);
            }
            if !state.backups.is_empty() {
                ui.add_space(20.0);
                text.label(ui, "Backups", Role::BodyStrong, ink, None);
                let said =
                    "Each clear saves what it removed first. Restoring puts those entries back.";
                text.label(ui, said, Role::Body, quiet, Some(wrap));
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.y = row::SPACING;
                for (index, (file, created)) in state.backups.iter().enumerate() {
                    let name = file
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    let title = format!("Saved {}", traces::date(*created));
                    Row::new("\u{E777}", &title, &name).show(ui, text, t, |ui, text| {
                        if Button::new("Restore").show(ui, text, t).clicked() {
                            restore = Some(index);
                        }
                    });
                }
            }
            restore.and_then(|index| state.backups.get(index).map(|(file, _)| file.clone()))
        });
        let mut restored = false;
        if let Some(file) = to_restore {
            let note = traces::restore_backup(&SystemRegistry, &file);
            self.refresh(Some(note));
            restored = true;
        } else if count_again {
            self.refresh(None);
        }
        (action, restored)
    }
}
