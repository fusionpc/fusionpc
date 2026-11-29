//! Remove for good: force delete (for a file or folder Windows will not delete, naming the program
//! that holds it, or removing it at the next restart) and the shredder (overwrite, then delete).
//! Neither uses the Recycle Bin. Both refuse Windows, Program Files, drive roots, the user folders
//! themselves, links, cloud-only files and anything excluded (`fusionpc_core::files`); the page
//! says what a path is, or why it would be refused, as it is typed or dropped on the window.
//! Each asks first (the one question, Cancel by default) and runs in the background.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use fusionpc_core::files::{self, PASSES, Tool};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, CheckBox, DropDown, ProgressBar, Question, TextField};
use fusionpc_win::picker::Kind;

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`FilesPage::go`].
    Ask(Question),
}

#[derive(Default)]
pub struct FilesPage {
    path: String,
    at_restart: bool,
    /// Index into [`PASSES`].
    passes: usize,
    /// The tool asked about.
    asked: Option<Tool>,
    running: Option<Receiver<Result<String, String>>>,
    note: Option<Result<String, String>>,
    elevated: Option<bool>,
    /// The path last looked at and what it is; looked at again only when the path changes,
    /// since it reads the exclusions file.
    looked: Option<(String, Option<Result<String, String>>)>,
    /// Windows' picker, behind the two Browse buttons.
    picker: crate::widgets::picker::Picker,
}

impl FilesPage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.running.as_ref().map(|_| "removing files for good")
    }

    /// Runs the tool asked about, after the person said yes.
    pub fn go(&mut self, ctx: &egui::Context) {
        let Some(tool) = self.asked.take() else {
            return;
        };
        if self.running.is_some() {
            return;
        }
        let (path, at_restart, passes) = (self.path.clone(), self.at_restart, self.passes);
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(files::carry_out(tool, &path, at_restart, passes));
            ctx.request_repaint();
        });
        self.note = None;
        self.running = Some(receive);
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        let elevated = *self
            .elevated
            .get_or_insert_with(|| fusionpc_win::is_elevated() == Some(true));
        if let Some(running) = &self.running
            && let Ok(done) = running.try_recv()
        {
            if done.is_ok() {
                self.path.clear();
            }
            // What was there may be gone now.
            self.looked = None;
            self.note = Some(done);
            self.running = None;
        }
        // A file or folder dropped on the window fills the box.
        let dropped = ui
            .ctx()
            .input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped
            && self.running.is_none()
        {
            self.path = path.to_string_lossy().into_owned();
            self.note = None;
        }
        // So is one chosen with Browse.
        match self.picker.chosen() {
            Some(Ok(path)) if self.running.is_none() => {
                self.path = path.to_string_lossy().into_owned();
                self.note = None;
            }
            Some(Err(why)) => {
                self.note = Some(Err(format!("Windows' picker did not open: {why}")));
            }
            _ => {}
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let caution = Ink::new(t.caution, ground);
        let wrap = ui.available_width();
        let busy = self.running.is_some();
        let said = "For the rare file Windows will not delete, or one that must not be recoverable. Nothing here uses the Recycle Bin: what you remove is gone.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        ui.add_space(16.0);
        text.label(ui, "File or folder", Role::BodyStrong, ink, None);
        ui.add_space(8.0);
        let picking = self.picker.open_now();
        let mut browse = None;
        ui.horizontal_wrapped(|ui| {
            TextField::new(
                &mut self.path,
                "The full path, like C:\\Users\\you\\Documents\\old-file.txt",
            )
            .width(wrap.min(640.0))
            .enabled(!busy)
            .show(ui, text, t);
            if Button::new("Browse file")
                .enabled(!busy && !picking)
                .show(ui, text, t)
                .clicked()
            {
                browse = Some(Kind::File);
            }
            if Button::new("Browse folder")
                .enabled(!busy && !picking)
                .show(ui, text, t)
                .clicked()
            {
                browse = Some(Kind::Folder);
            }
        });
        if let Some(kind) = browse {
            let title = match kind {
                Kind::File => "Choose the file to remove for good",
                Kind::Folder => "Choose the folder to remove for good",
            };
            self.picker.open(ui.ctx(), kind, title);
        }
        ui.add_space(4.0);
        if self
            .looked
            .as_ref()
            .is_none_or(|(path, _)| *path != self.path)
        {
            self.looked = Some((self.path.clone(), files::inspect(&self.path)));
        }
        let looked = self.looked.as_ref().and_then(|(_, l)| l.clone());
        match &looked {
            Some(Ok(line)) => text.label(ui, line, Role::Body, quiet, Some(wrap)),
            Some(Err(why)) => text.label(ui, why, Role::Body, caution, Some(wrap)),
            None => {
                let said = "Type a path, choose one with Browse, or drop a file or folder on this window. Windows, Program Files, drive roots, your user folder and your exclusions are always refused.";
                text.label(ui, said, Role::Body, quiet, Some(wrap))
            }
        };
        if busy {
            ui.add_space(8.0);
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                ProgressBar::new(None).show(ui, t);
            });
        }
        if let Some(note) = &self.note {
            ui.add_space(8.0);
            match note {
                Ok(line) => text.label(ui, line, Role::Body, ink, Some(wrap)),
                Err(why) => text.label(ui, why, Role::Body, caution, Some(wrap)),
            };
        }
        crate::widgets::body(ui, |ui| {
            let ready = !busy && matches!(looked, Some(Ok(_)));
            let mut asked = None;

            ui.add_space(24.0);
            text.label(ui, "Force delete", Role::BodyStrong, ink, None);
            let said = "For a file or folder Windows will not let you delete. If a program has it open, FusionPC names the program so you can close it.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            ui.add_space(8.0);
            let label = if elevated {
                "If it is in use, remove it at the next restart"
            } else {
                "If it is in use, remove it at the next restart (needs administrator rights)"
            };
            CheckBox::new(&mut self.at_restart, label)
                .ground(t.window)
                .enabled(elevated && !busy)
                .show(ui, text, t);
            ui.add_space(8.0);
            if Button::new("Force delete")
                .enabled(ready)
                .show(ui, text, t)
                .clicked()
            {
                asked = Some(Tool::Force);
            }

            ui.add_space(24.0);
            text.label(ui, "Shredder", Role::BodyStrong, ink, None);
            let said = "Overwrites a file before deleting it, so it cannot be recovered. On an SSD or in a cloud-synced folder this cannot be guaranteed, because the drive keeps copies on its own; there, encrypting the drive (BitLocker) is what protects you.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let names: Vec<&str> = PASSES.iter().map(|(label, _)| *label).collect();
                DropDown::new("files-passes", &mut self.passes, &names)
                    .name("How many times to overwrite")
                    .enabled(!busy)
                    .width(340.0)
                    .show(ui, text, t);
                if Button::new("Shred")
                    .enabled(ready)
                    .show(ui, text, t)
                    .clicked()
                {
                    asked = Some(Tool::Shred);
                }
            });
            let tool = asked?;
            self.asked = Some(tool);
            Some(Action::Ask(question(tool, &self.path)))
        })
    }
}

/// The question before something goes for good: Cancel is the default.
fn question(tool: Tool, path: &str) -> Question {
    let (title, yes) = match tool {
        Tool::Force => ("Delete it for good?", "Delete for good"),
        Tool::Shred => ("Shred it?", "Shred"),
    };
    let mut question = Question::new(title, vec![path.trim().to_string()], yes);
    question.warning = Some("This cannot be undone.".to_string());
    question.final_step = true;
    question
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_cannot_be_undone_does_not_go_ahead_on_enter() {
        for tool in [Tool::Force, Tool::Shred] {
            let q = question(tool, r" C:\old.txt ");
            assert!(q.final_step);
            assert_eq!(q.lines, [r"C:\old.txt"]);
            assert_eq!(q.warning.as_deref(), Some("This cannot be undone."));
        }
    }
}
