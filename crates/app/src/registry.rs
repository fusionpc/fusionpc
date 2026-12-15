//! Registry: dead entries (ones that point to a file that is gone, and empty settings keys),
//! removed only after a backup of exactly what changes, the backups to put back, and a way to
//! keep an entry out of future scans (`fusionpc_core::deadentries`, `fusionpc_core::regclean`).
//! Entries for all users need administrator rights; without them they are listed but cannot be
//! selected. Scanning, removing and putting back run in the background; each change asks first.
//! What a scan found shows as a table (Entry, Where, Kind) with a box per entry and one over
//! them that selects all; the whole path and key are in each line's tooltip.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use fusionpc_core::deadentries::{self, BackupAction, Busy, RegState, count};
use fusionpc_core::regclean::{Issue, Risk};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::table::{Column, Line};
use crate::widgets::{Button, ProgressBar, Question, Row, Table, row};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`RegistryPage::go`].
    Ask(Question),
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
}

/// The findings table's columns after the entry.
const COLUMNS: [Column; 2] = [Column::new("Where", 240.0), Column::new("Kind", 240.0)];

/// What the question on screen is about.
enum Asked {
    Remove,
    Backup(PathBuf, BackupAction),
}

enum Done {
    Scanned(Result<Vec<Issue>, String>),
    Removed(deadentries::Removed),
    Restored(Result<String, String>),
}

pub struct RegistryPage {
    state: RegState,
    asked: Option<Asked>,
    working: Option<Receiver<Done>>,
    elevated: bool,
}

impl Default for RegistryPage {
    fn default() -> Self {
        Self {
            state: RegState::default(),
            asked: None,
            working: None,
            elevated: fusionpc_win::is_elevated() == Some(true),
        }
    }
}

impl RegistryPage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        // A scan only reads; removing and putting back change the registry.
        (self.working.is_some() && self.state.busy != Busy::Scanning)
            .then_some("changing the registry")
    }

    fn work(
        &mut self,
        ctx: &egui::Context,
        busy: Busy,
        job: impl FnOnce() -> Done + Send + 'static,
    ) {
        if self.working.is_some() {
            return;
        }
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(job());
            ctx.request_repaint();
        });
        self.state.busy = busy;
        self.state.note = None;
        self.state.problems.clear();
        self.working = Some(receive);
    }

    /// Does what the question asked about, after the person said yes.
    pub fn go(&mut self, ctx: &egui::Context) {
        match self.asked.take() {
            Some(Asked::Remove) => {
                let chosen = deadentries::selected(&self.state);
                self.work(ctx, Busy::Removing, move || {
                    Done::Removed(deadentries::remove(&chosen))
                });
            }
            Some(Asked::Backup(path, BackupAction::Restore)) => {
                self.work(ctx, Busy::Restoring, move || {
                    Done::Restored(deadentries::restore(&path))
                });
            }
            Some(Asked::Backup(path, BackupAction::Delete)) => {
                match deadentries::delete_backup(&path) {
                    Ok(()) => self.state.note = Some("The backup was deleted.".into()),
                    Err(why) => self.state.problems = vec![why],
                }
                deadentries::refresh_saved(&mut self.state);
            }
            None => {}
        }
    }

    /// Draws the page. Returns what to do, and whether the registry changed (so the Overview
    /// checks again).
    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> (Option<Action>, bool) {
        let mut changed = false;
        if let Some(working) = &self.working
            && let Ok(done) = working.try_recv()
        {
            self.working = None;
            self.state.busy = Busy::Idle;
            match done {
                Done::Scanned(result) => deadentries::found(&mut self.state, result, self.elevated),
                Done::Removed(removed) => {
                    self.state.note = Some(removed.note);
                    self.state.problems = removed.problems;
                    self.state.issues = None;
                    changed = true;
                }
                Done::Restored(result) => {
                    match result {
                        Ok(line) => self.state.note = Some(line),
                        Err(why) => self.state.problems = vec![why],
                    }
                    self.state.issues = None;
                    changed = true;
                }
            }
            deadentries::refresh_saved(&mut self.state);
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let caution = Ink::new(t.caution, ground);
        let wrap = ui.available_width();
        let mut action = None;
        let idle = self.state.busy == Busy::Idle;
        text.label(
            ui,
            &deadentries::summary(&self.state),
            Role::Body,
            ink,
            Some(wrap),
        );
        if !idle {
            ui.add_space(8.0);
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                ProgressBar::new(None).show(ui, t);
            });
        }
        if let Some(note) = &self.state.note {
            ui.add_space(8.0);
            text.label(ui, note, Role::Body, ink, Some(wrap));
        }
        for problem in &self.state.problems {
            text.label(ui, problem, Role::Body, caution, Some(wrap));
        }
        ui.add_space(12.0);
        let chosen = deadentries::selected(&self.state).len();
        let mut scan = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = eframe::egui::vec2(8.0, 8.0);
            let label = if self.state.issues.is_some() {
                "Scan again"
            } else {
                "Scan"
            };
            scan = Button::new(label)
                .fits(&["Scan", "Scan again"])
                .enabled(idle)
                .show(ui, text, t)
                .clicked();
            if self.state.issues.is_some() {
                let label = format!("Remove {}", count(chosen, "entry", "entries"));
                if Button::new(&label)
                    .accent()
                    .enabled(idle && chosen > 0)
                    .show(ui, text, t)
                    .clicked()
                {
                    self.asked = Some(Asked::Remove);
                    action = Some(Action::Ask(Question::new(
                        format!("Remove {}?", count(chosen, "entry", "entries")),
                        vec![
                            "A backup is saved first, so you can put them back below.".to_string(),
                        ],
                        "Remove",
                    )));
                }
            }
            if !self.elevated
                && Button::new("Run as administrator")
                    .shield(true)
                    .show(ui, text, t)
                    .clicked()
            {
                action = Some(Action::RunAsAdmin);
            }
        });
        if !self.elevated {
            let said = "Entries for all users need administrator rights; without them they are listed but cannot be selected.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
        }
        if scan {
            self.work(ui.ctx(), Busy::Scanning, || {
                Done::Scanned(deadentries::scan())
            });
        }

        crate::widgets::body(ui, |ui| {
            if let Some(issues) = self.state.issues.clone()
                && !issues.is_empty()
            {
                ui.add_space(12.0);
                let table = Table::new("registry", &COLUMNS).first("Entry").check();
                let mut all = deadentries::all_selected(&self.state, self.elevated);
                if table.heading(ui, text, t, None, Some((&mut all, idle))) {
                    deadentries::select_all(&mut self.state, all, self.elevated);
                }
                let mut switched = None;
                let mut ignore = None;
                let quiet_on_card = Ink::new(t.secondary, t.card);
                table.card(ui, t, |ui| {
                    let order = deadentries::table_order(&issues);
                    let names = entry_names(&issues);
                    for (line_index, index) in order.into_iter().enumerate() {
                        let Some((issue, on)) = issues.get(index) else {
                            continue;
                        };
                        let short = names.get(index).cloned().unwrap_or_default();
                        let tip = format!(
                            "{}\n{}",
                            deadentries::shown_missing(issue),
                            deadentries::place(issue)
                        );
                        let mut selected = *on;
                        let can = idle && deadentries::can_select(issue, self.elevated);
                        let line = Line {
                            name: &short,
                            values: vec![
                                deadentries::short_place(issue),
                                issue.kind.label().to_string(),
                            ],
                            picture: None,
                            glyph: "",
                            tip: &tip,
                            check: Some((&mut selected, can)),
                        };
                        table.line(ui, text, t, line_index, line, |ui, text| {
                            let said = format!("Ignore {short}");
                            if Button::new("Ignore")
                                .spoken(&said)
                                .enabled(idle)
                                .show(ui, text, t)
                                .clicked()
                            {
                                ignore = Some(index);
                            }
                            if issue.risk() == Risk::Medium {
                                text.label(ui, "Check first", Role::Caption, quiet_on_card, None);
                            }
                        });
                        if selected != *on {
                            switched = Some((index, selected));
                        }
                    }
                });
                if let Some((index, on)) = switched
                    && let Some(list) = &mut self.state.issues
                    && let Some(slot) = list.get_mut(index)
                {
                    slot.1 = on;
                }
                if let Some(index) = ignore
                    && let Some((issue, _)) = issues.get(index)
                {
                    match deadentries::ignore(issue) {
                        Ok(()) => {
                            if let Some(list) = &mut self.state.issues {
                                list.remove(index);
                            }
                            self.state.note = Some("It is left out of future scans.".into());
                        }
                        Err(why) => self.state.problems = vec![why],
                    }
                    deadentries::refresh_saved(&mut self.state);
                }
            }

            if self.state.ignored > 0 {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let said = format!(
                        "{} left out of scans.",
                        count(self.state.ignored, "entry is", "entries are")
                    );
                    text.label(ui, &said, Role::Body, quiet, None);
                    if Button::new("Include them again")
                        .enabled(idle)
                        .show(ui, text, t)
                        .clicked()
                    {
                        if let Err(why) = deadentries::clear_ignored() {
                            self.state.problems = vec![why];
                        }
                        deadentries::refresh_saved(&mut self.state);
                    }
                });
            }

            if !self.state.backups.is_empty() {
                ui.add_space(20.0);
                text.label(ui, "Backups", Role::BodyStrong, ink, None);
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.y = row::SPACING;
                let mut asked = None;
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let offset = fusionpc_win::utc_offset_seconds();
                for (path, created) in &self.state.backups {
                    let title = format!(
                        "Saved {}",
                        fusionpc_core::dates::Date::local_seconds(*created)
                    );
                    let put_back = self
                        .state
                        .put_back
                        .iter()
                        .find(|(p, _)| p == path)
                        .map(|(_, at)| *at);
                    let name = deadentries::backup_subtitle(path, put_back, now, offset);
                    Row::new("\u{E777}", &title, &name).show(ui, text, t, |ui, text| {
                        if Button::new("Delete")
                            .enabled(idle)
                            .show(ui, text, t)
                            .clicked()
                        {
                            asked = Some((path.clone(), BackupAction::Delete));
                        }
                        if Button::new("Put back")
                            .enabled(idle)
                            .show(ui, text, t)
                            .clicked()
                        {
                            asked = Some((path.clone(), BackupAction::Restore));
                        }
                    });
                }
                if let Some((path, what)) = asked {
                    let mut question = match what {
                        BackupAction::Restore => Question::new(
                            "Put this backup back?",
                            std::iter::once("These values return to the registry:".to_string())
                                .chain(deadentries::restore_preview(&path))
                                .collect(),
                            "Put back",
                        ),
                        BackupAction::Delete => Question::new(
                            "Delete this backup?",
                            vec!["The entries it holds can no longer be put back.".to_string()],
                            "Delete",
                        ),
                    };
                    // It writes to the registry or removes the way back: Enter alone must not do it.
                    question.final_step = true;
                    self.asked = Some(Asked::Backup(path, what));
                    action = Some(Action::Ask(question));
                }
            }
            (action, changed)
        })
    }
}

/// Each entry as the Entry column shows it: the missing file's name, with its folder when
/// another entry has a file of the same name (`mscoree.tlb (v1.1.4322)`), so they tell apart.
fn entry_names(issues: &[(Issue, bool)]) -> Vec<String> {
    let short: Vec<String> = issues
        .iter()
        .map(|(issue, _)| deadentries::short_missing(issue))
        .collect();
    issues
        .iter()
        .zip(&short)
        .map(|((issue, _), name)| {
            let shared = short.iter().filter(|other| *other == name).count() > 1;
            let folder = std::path::Path::new(&issue.missing)
                .parent()
                .and_then(|p| p.file_name())
                .map(|f| f.to_string_lossy().into_owned());
            match folder {
                Some(folder) if shared && name.as_str() != issue.missing => {
                    format!("{name} ({folder})")
                }
                _ => name.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod table_tests {
    use super::*;
    use fusionpc_core::regclean::Kind;
    use fusionpc_core::registry::{Hive, View};

    fn shared(path: &str) -> (Issue, bool) {
        let issue = Issue {
            kind: Kind::MissingSharedDll,
            hive: Hive::LocalMachine,
            view: View::Wow32,
            key: r"SOFTWARE\Microsoft\Windows\CurrentVersion\SharedDLLs".into(),
            name: Some(path.into()),
            missing: path.into(),
        };
        (issue, false)
    }

    #[test]
    fn files_of_the_same_name_say_their_folder() {
        let issues = [
            shared(r"C:\Windows\Microsoft.NET\Framework\v1.0.3705\mscoree.tlb"),
            shared(r"C:\Windows\Microsoft.NET\Framework\v1.1.4322\mscoree.tlb"),
            shared(r"C:\Windows\Microsoft.NET\Framework\v1.1.4322\System.tlb"),
        ];
        assert_eq!(
            entry_names(&issues),
            [
                "mscoree.tlb (v1.0.3705)",
                "mscoree.tlb (v1.1.4322)",
                "System.tlb"
            ]
        );
    }
}
