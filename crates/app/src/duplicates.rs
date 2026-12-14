//! Duplicates: files stored more than once, as the WinUI page has them (`fusionpc_core::duppage`):
//! exact copies found by their contents (never their names), pictures that look alike, the same
//! song in any format, and empty folders. One copy is kept in each group and the rest go to the
//! Recycle Bin after the one question. Windows, program folders and the person's exclusions are
//! never searched, and every file is checked again just before it is moved. Searching and moving
//! run in the background; Stop ends a search early.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{
    self, ColorImage, CornerRadius, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui,
    vec2,
};
use fusionpc_core::describe::human;
use fusionpc_core::duplicates::DuplicateReport;
use fusionpc_core::duppage::{
    self, DupState, EMPTY, GROUPS_SHOWN, MODES, Outcome, PICTURES, RULES, Removing, SIZES, SONGS,
    empties, pictures, songs,
};
use fusionpc_core::emptyfolders::EmptyReport;
use fusionpc_core::music::MusicReport;
use fusionpc_core::similar::SimilarReport;

use crate::text::{Ink, Role, Text};
use crate::theme::{self, Theme};
use crate::widgets::{
    Button, CheckBox, DropDown, ProgressBar, Question, Row, TextField, card, row,
};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`DuplicatesPage::remove`].
    Ask(Question),
}

/// What a search found, by kind.
enum Found {
    Copies(DuplicateReport),
    Pictures(pictures::Found, Vec<(PathBuf, ColorImage)>),
    Songs(MusicReport),
    Empty(EmptyReport),
}

const CARD_WIDTH: f32 = 176.0;
const CARD_HEIGHT: f32 = 236.0;

#[derive(Default)]
pub struct DuplicatesPage {
    state: DupState,
    searching: Option<Receiver<Found>>,
    removing: Option<Receiver<Outcome>>,
    thumbs: HashMap<PathBuf, TextureHandle>,
    /// Windows' folder picker, behind Browse.
    picker: crate::widgets::picker::Picker,
}

impl DuplicatesPage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.removing.as_ref().map(|_| "removing duplicate copies")
    }

    fn search(&mut self, ctx: &egui::Context) {
        let Some((folders, min_size, cancel)) = duppage::begin(&mut self.state) else {
            return;
        };
        let mode = self.state.mode;
        let alike = self.state.alike;
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let off = duppage::off_limits();
            let found = match mode {
                SONGS => Found::Songs(songs::find(&folders, &off, &cancel)),
                EMPTY => Found::Empty(empties::find(&folders, &off, &cancel)),
                PICTURES => {
                    let found = pictures::find(&folders, min_size, alike, &off, &cancel);
                    let images = found
                        .1
                        .iter()
                        .filter_map(|(path, png)| {
                            let (w, h, rgba) = crate::decode_png(png)?;
                            let size = [w as usize, h as usize];
                            Some((
                                path.clone(),
                                ColorImage::from_rgba_unmultiplied(size, &rgba),
                            ))
                        })
                        .collect();
                    Found::Pictures(found, images)
                }
                _ => Found::Copies(duppage::find(&folders, min_size, &cancel)),
            };
            let _ = send.send(found);
            ctx.request_repaint();
        });
        self.searching = Some(receive);
    }

    /// Moves what is not kept to the Recycle Bin, after the person said yes.
    pub fn remove(&mut self, ctx: &egui::Context) {
        if self.state.removing != Removing::Asking {
            return;
        }
        self.state.removing = Removing::Running;
        let (send, receive) = channel();
        let ctx = ctx.clone();
        let job: Box<dyn FnOnce() -> Outcome + Send> = match self.state.mode {
            SONGS => {
                let plan = songs::plan(&self.state);
                Box::new(move || songs::remove(&plan))
            }
            EMPTY => {
                let folders = empties::selected(&self.state);
                Box::new(move || empties::remove(&folders))
            }
            PICTURES => {
                let plan = pictures::plan(&self.state);
                Box::new(move || pictures::remove(&plan))
            }
            _ => {
                let plan = duppage::plan(&self.state);
                Box::new(move || duppage::remove(&plan))
            }
        };
        std::thread::spawn(move || {
            let _ = send.send(job());
            ctx.request_repaint();
        });
        self.removing = Some(receive);
    }

    /// The question was cancelled.
    pub fn cancelled(&mut self) {
        self.state.removing = Removing::Idle;
    }

    fn ask(&mut self) -> Option<Action> {
        let what = match self.state.mode {
            EMPTY => empties::what_goes(&self.state),
            PICTURES => pictures::what_goes(self.state.similar.as_ref()?),
            SONGS => songs::what_goes(self.state.songs.as_ref()?),
            _ => duppage::count(
                duppage::extra_copies(self.state.report.as_ref()?),
                "file",
                "files",
            ),
        };
        self.state.removing = Removing::Asking;
        Some(Action::Ask(Question::new(
            format!("Move {what} to the Recycle Bin?"),
            vec!["You can get them back from there until it is emptied.".to_string()],
            "Move them",
        )))
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        if let Some(job) = &self.searching
            && let Ok(found) = job.try_recv()
        {
            self.searching = None;
            match found {
                Found::Copies(report) => duppage::found(&mut self.state, report),
                Found::Songs(report) => songs::found(&mut self.state, report),
                Found::Empty(report) => empties::found(&mut self.state, report),
                Found::Pictures(found, images) => {
                    self.thumbs = images
                        .into_iter()
                        .map(|(path, image)| {
                            let name = format!("thumb-{}", path.display());
                            let texture =
                                ui.ctx().load_texture(name, image, TextureOptions::LINEAR);
                            (path, texture)
                        })
                        .collect();
                    pictures::found(&mut self.state, found);
                }
            }
        }
        if let Some(job) = &self.removing
            && let Ok(outcome) = job.try_recv()
        {
            self.removing = None;
            duppage::removed(&mut self.state, outcome);
            self.thumbs.clear();
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        text.label(
            ui,
            &duppage::summary(&self.state),
            Role::Body,
            ink,
            Some(wrap),
        );
        let busy = self.state.searching || self.state.removing == Removing::Running;
        if busy {
            ui.add_space(8.0);
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                ProgressBar::new(None).show(ui, t);
            });
        }
        ui.add_space(12.0);
        if self.where_card(ui, text, t) {
            self.search(ui.ctx());
        }
        if let Some(note) = &self.state.note {
            ui.add_space(8.0);
            text.label(
                ui,
                note,
                Role::Body,
                Ink::new(theme::AREA_FINE, ground),
                Some(wrap),
            );
        }
        for problem in &self.state.problems {
            let line = format!("\u{2022} {problem}");
            text.label(
                ui,
                &line,
                Role::Body,
                Ink::new(t.caution, ground),
                Some(wrap),
            );
        }
        if self.state.searching {
            return None;
        }
        crate::widgets::body(ui, |ui| {
            let mut ask = false;
            match self.state.mode {
                SONGS => {
                    if let Some(report) = self.state.songs.clone() {
                        ask = self.songs(ui, text, t, &report);
                    }
                }
                EMPTY => {
                    if let Some(report) = self.state.empty.clone() {
                        ask = self.empties(ui, text, t, &report);
                    }
                }
                PICTURES => {
                    if let Some(report) = self.state.similar.clone() {
                        ask = self.pictures(ui, text, t, &report);
                    }
                }
                _ => {
                    if let Some(report) = self.state.report.clone() {
                        ask = self.copies(ui, text, t, &report);
                        if report.unreadable > 0 || report.cancelled {
                            let mut line = String::new();
                            if report.cancelled {
                                line.push_str("Stopped early, so only part was compared. ");
                            }
                            if report.unreadable > 0 {
                                line.push_str(&format!(
                                    "{} could not be read.",
                                    duppage::count(
                                        report.unreadable,
                                        "file or folder",
                                        "files or folders"
                                    )
                                ));
                            }
                            ui.add_space(8.0);
                            text.label(ui, line.trim(), Role::Body, quiet, Some(wrap));
                        }
                    }
                }
            }
            if ask { self.ask() } else { None }
        })
    }

    /// What to look for and where. Returns whether Search was pressed.
    fn where_card(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> bool {
        let busy = self.state.searching || self.state.removing == Removing::Running;
        let mut search = false;
        card(ui, t, |ui| {
            let on_card = Ink::new(t.text, t.card);
            let quiet = Ink::new(t.secondary, t.card);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                text.label(ui, "Look for", Role::Body, on_card, None);
                let before = self.state.mode;
                DropDown::new("dup-mode", &mut self.state.mode, &MODES)
                    .name("Look for")
                    .enabled(!busy)
                    .width(220.0)
                    .show(ui, text, t);
                if self.state.mode != before {
                    self.state.removing = Removing::Idle;
                    self.state.note = None;
                }
                if self.state.mode == PICTURES {
                    let names: Vec<&str> = pictures::ALIKE.iter().map(|(l, _)| *l).collect();
                    DropDown::new("dup-alike", &mut self.state.alike, &names)
                        .name("How alike")
                        .enabled(!busy)
                        .width(160.0)
                        .show(ui, text, t);
                }
            });
            ui.add_space(8.0);
            let mut add = false;
            let mut browse = false;
            // A folder chosen with Browse fills the box, as one typed does.
            match self.picker.chosen() {
                Some(Ok(folder)) => self.state.typed = folder.to_string_lossy().into_owned(),
                Some(Err(why)) => self
                    .state
                    .problems
                    .push(format!("Windows' picker did not open: {why}")),
                None => {}
            }
            let picking = self.picker.open_now();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // What Browse and Add leave: two buttons at least 96 wide, with their gaps.
                let room = (ui.available_width() - 2.0 * (96.0 + 8.0)).max(200.0);
                let field = TextField::new(
                    &mut self.state.typed,
                    "Add a folder, like C:\\Users\\you\\Documents",
                )
                .width(room)
                .enabled(!busy)
                .show(ui, text, t);
                // Enter in the box adds what was typed or pasted, as Add does.
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                browse = Button::new("Browse")
                    .enabled(!busy && !picking)
                    .show(ui, text, t)
                    .clicked();
                add = Button::new("Add")
                    .enabled(!busy)
                    .show(ui, text, t)
                    .clicked()
                    || entered;
            });
            if add {
                duppage::add_folder(&mut self.state);
            }
            if browse {
                let kind = fusionpc_win::picker::Kind::Folder;
                self.picker
                    .open(ui.ctx(), kind, "Choose a folder to search");
            }
            ui.add_space(6.0);
            if self.state.folders.is_empty() {
                text.label(
                    ui,
                    "Add at least one folder to search.",
                    Role::Body,
                    quiet,
                    None,
                );
            }
            let mut drop = None;
            for (index, folder) in self.state.folders.iter().enumerate() {
                ui.horizontal(|ui| {
                    text.label(ui, &folder.to_string_lossy(), Role::Body, on_card, None);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if Button::new("Remove")
                            .enabled(!busy)
                            .show(ui, text, t)
                            .clicked()
                        {
                            drop = Some(index);
                        }
                    });
                });
            }
            if let Some(index) = drop {
                self.state.folders.remove(index);
            }
            ui.add_space(6.0);
            // Search follows the size choice and wraps under it in a narrow window, never over it.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                // Empty folders and songs have no size choice.
                if self.state.mode == PICTURES {
                    let names: Vec<&str> = pictures::SIZES.iter().map(|(l, _)| *l).collect();
                    DropDown::new("dup-picsize", &mut self.state.picture_size, &names)
                        .name("Smallest picture")
                        .enabled(!busy)
                        .width(260.0)
                        .show(ui, text, t);
                } else if self.state.mode != EMPTY && self.state.mode != SONGS {
                    let names: Vec<&str> = SIZES.iter().map(|(l, _)| *l).collect();
                    DropDown::new("dup-size", &mut self.state.min_size, &names)
                        .name("Smallest file")
                        .enabled(!busy)
                        .width(260.0)
                        .show(ui, text, t);
                }
                if self.state.searching {
                    let stopping = self.state.cancel.load(Ordering::Relaxed);
                    let label = if stopping { "Stopping\u{2026}" } else { "Stop" };
                    if Button::new(label)
                        .fits(&["Stop", "Stopping\u{2026}"])
                        .enabled(!stopping)
                        .show(ui, text, t)
                        .clicked()
                    {
                        duppage::stop(&self.state);
                    }
                } else {
                    search = Button::new("Search")
                        .accent()
                        .enabled(!busy && !self.state.folders.is_empty())
                        .show(ui, text, t)
                        .clicked();
                }
            });
            ui.add_space(6.0);
            let said = if self.state.mode == EMPTY {
                "Windows, program folders, AppData and your exclusions are never searched."
            } else {
                "Windows, program folders and your exclusions are never searched."
            };
            text.label(ui, said, Role::Caption, quiet, None);
        });
        search
    }

    /// The bar over the groups: which copy to keep (exact copies only) and the Remove button.
    fn remove_bar(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        label: &str,
        rule: bool,
        enabled: bool,
    ) -> bool {
        let mut pressed = false;
        card(ui, t, |ui| {
            ui.horizontal(|ui| {
                if rule {
                    let before = self.state.rule;
                    let names: Vec<&str> = RULES.iter().map(|(l, _)| *l).collect();
                    DropDown::new("dup-rule", &mut self.state.rule, &names)
                        .name("Which copy to keep")
                        .enabled(self.state.removing == Removing::Idle)
                        .width(240.0)
                        .show(ui, text, t);
                    if self.state.rule != before {
                        let rule = self.state.rule;
                        duppage::set_rule(&mut self.state, rule);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.state.removing == Removing::Running {
                        let ink = Ink::new(t.text, t.card);
                        text.label(
                            ui,
                            "Moving to the Recycle Bin\u{2026}",
                            Role::Body,
                            ink,
                            None,
                        );
                    } else {
                        pressed = Button::new(label)
                            .enabled(enabled && !self.state.searching)
                            .show(ui, text, t)
                            .clicked();
                    }
                });
            });
        });
        pressed
    }

    fn copies(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        report: &DuplicateReport,
    ) -> bool {
        if report.groups.is_empty() {
            return false;
        }
        heading(ui, text, t, "Which copy to keep");
        let extra = duppage::extra_copies(report);
        let label = format!(
            "Remove {}",
            duppage::count(extra, "extra copy", "extra copies")
        );
        let ask = self.remove_bar(ui, text, t, &label, true, true);
        let can_pick = self.state.removing == Removing::Idle;
        let ink = Ink::new(t.text, t.window);
        let mut keep = None;
        for (group_index, group) in report.groups.iter().enumerate().take(GROUPS_SHOWN) {
            ui.add_space(12.0);
            let line = format!(
                "{} each \u{b7} {} copies \u{b7} {} to free",
                human(group.size),
                group.files.len(),
                human(group.wasted())
            );
            text.label(ui, &line, Role::BodyStrong, ink, None);
            ui.add_space(6.0);
            ui.spacing_mut().item_spacing.y = row::SPACING;
            let kept = self.state.keep.get(group_index).copied();
            for (file_index, file) in group.files.iter().enumerate() {
                let (inside, _) = duppage::place(file, &self.state.folders);
                let detail = duppage::detail_line(file, &self.state.folders);
                let keeping = kept == Some(file_index);
                Row::new("\u{E8A5}", &inside, &detail)
                    .status(if keeping { "Keeping" } else { "" })
                    .status_color(theme::AREA_FINE)
                    .show(ui, text, t, |ui, text| {
                        if !keeping
                            && Button::new("Keep this one")
                                .enabled(can_pick)
                                .show(ui, text, t)
                                .clicked()
                        {
                            keep = Some((group_index, file_index));
                        }
                    });
            }
        }
        if let Some((group, file)) = keep
            && let Some(slot) = self.state.keep.get_mut(group)
        {
            *slot = file;
        }
        more(ui, text, t, report.groups.len(), GROUPS_SHOWN, "groups");
        ask
    }

    fn pictures(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        report: &SimilarReport,
    ) -> bool {
        if report.groups.is_empty() {
            return false;
        }
        heading(ui, text, t, "Which picture to keep");
        let total: u64 = report
            .groups
            .iter()
            .map(|g| g.pictures.len().saturating_sub(1) as u64)
            .sum();
        let label = if total == 1 {
            "Remove the other picture".to_string()
        } else {
            format!("Remove the other {total} pictures")
        };
        let ask = self.remove_bar(ui, text, t, &label, false, true);
        let quiet = Ink::new(t.secondary, t.window);
        let wrap = ui.available_width();
        ui.add_space(6.0);
        let said = "Look before removing: alike is not always the same. The biggest picture of each group is kept unless you pick another.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        let can_pick = self.state.removing == Removing::Idle;
        let ink = Ink::new(t.text, t.window);
        let mut keep = None;
        for (group_index, group) in report
            .groups
            .iter()
            .enumerate()
            .take(pictures::GROUPS_SHOWN)
        {
            ui.add_space(12.0);
            let line = format!(
                "{} pictures that look alike \u{b7} {} to free",
                group.pictures.len(),
                human(group.wasted())
            );
            text.label(ui, &line, Role::BodyStrong, ink, None);
            ui.add_space(6.0);
            let kept = self.state.similar_keep.get(group_index).copied();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                for (index, picture) in group.pictures.iter().enumerate() {
                    let keeping = kept == Some(index);
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(CARD_WIDTH, CARD_HEIGHT), Sense::hover());
                    let border = if keeping { theme::AREA_FINE } else { t.border };
                    let width = if keeping { 2.0 } else { 1.0 };
                    ui.painter().rect(
                        rect,
                        CornerRadius::same(8),
                        t.card,
                        Stroke::new(width, border),
                        StrokeKind::Inside,
                    );
                    let mut inner = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(rect.shrink(8.0))
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    inner.set_clip_rect(rect);
                    let on_card = Ink::new(t.text, t.card);
                    let quiet = Ink::new(t.secondary, t.card);
                    let room = CARD_WIDTH - 16.0;
                    match self.thumbs.get(&picture.path) {
                        Some(texture) => {
                            let [w, h] = texture.resolution();
                            let scale = (room / w as f32).min(110.0 / h as f32).min(1.0);
                            inner.add(egui::Image::new((
                                texture.id(),
                                vec2(w as f32 * scale, h as f32 * scale),
                            )));
                        }
                        None => {
                            text.label(&mut inner, "No preview", Role::Caption, quiet, None);
                        }
                    }
                    let top = rect.top() + 124.0;
                    let mut lines =
                        inner.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(
                            egui::pos2(rect.left() + 8.0, top),
                            rect.max - vec2(8.0, 8.0),
                        )));
                    let name = picture
                        .path
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    let (name, _) = text.fit(ui.ctx(), &name, Role::Caption, on_card, room);
                    text.label(&mut lines, &name, Role::Caption, on_card, None);
                    let size = format!(
                        "{}\u{d7}{} \u{b7} {}",
                        picture.width,
                        picture.height,
                        human(picture.size)
                    );
                    text.label(&mut lines, &size, Role::Caption, quiet, None);
                    let folder = picture
                        .path
                        .parent()
                        .map_or_else(String::new, |p| p.to_string_lossy().into_owned());
                    let (folder, _) = text.fit(ui.ctx(), &folder, Role::Caption, quiet, room);
                    text.label(&mut lines, &folder, Role::Caption, quiet, None);
                    lines.add_space(6.0);
                    if keeping {
                        text.label(
                            &mut lines,
                            "Keeping",
                            Role::Caption,
                            Ink::new(theme::AREA_FINE, t.card),
                            None,
                        );
                    } else if Button::new("Keep this one")
                        .enabled(can_pick)
                        .show(&mut lines, text, t)
                        .clicked()
                    {
                        keep = Some((group_index, index));
                    }
                }
            });
        }
        if let Some((group, picture)) = keep
            && let Some(slot) = self.state.similar_keep.get_mut(group)
        {
            *slot = picture;
        }
        more(
            ui,
            text,
            t,
            report.groups.len(),
            pictures::GROUPS_SHOWN,
            "groups",
        );
        if report.cancelled {
            let said = "Only the first part of a very large collection was compared; search a smaller folder for the rest.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
        }
        ask
    }

    fn songs(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme, report: &MusicReport) -> bool {
        let quiet = Ink::new(t.secondary, t.window);
        let wrap = ui.available_width();
        if report.untagged > 0 {
            ui.add_space(8.0);
            let said = if report.untagged == 1 {
                "1 music file has no artist and title in its tags, so it could not be compared."
                    .to_string()
            } else {
                format!(
                    "{} music files have no artist and title in their tags, so they could not be compared.",
                    report.untagged
                )
            };
            text.label(ui, &said, Role::Body, quiet, Some(wrap));
        }
        if report.groups.is_empty() {
            return false;
        }
        heading(ui, text, t, "Which copy to keep");
        let total: u64 = report
            .groups
            .iter()
            .map(|g| g.songs.len().saturating_sub(1) as u64)
            .sum();
        let label = format!(
            "Remove {}",
            duppage::count(total, "extra copy", "extra copies")
        );
        let ask = self.remove_bar(ui, text, t, &label, false, true);
        ui.add_space(6.0);
        let said = "Matched by artist, title and length, so different formats of one song count. The best quality copy of each is kept unless you pick another.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        let can_pick = self.state.removing == Removing::Idle;
        let ink = Ink::new(t.text, t.window);
        let mut keep = None;
        for (group_index, group) in report.groups.iter().enumerate().take(songs::SHOWN) {
            let Some(first) = group.songs.first() else {
                continue;
            };
            ui.add_space(12.0);
            let line = format!(
                "{} \u{2013} {} \u{b7} {} \u{b7} {} to free",
                first.artist,
                first.title,
                songs::length(first.seconds),
                human(group.wasted())
            );
            text.label(ui, &line, Role::BodyStrong, ink, None);
            ui.add_space(6.0);
            ui.spacing_mut().item_spacing.y = row::SPACING;
            let kept = self.state.song_keep.get(group_index).copied();
            for (index, song) in group.songs.iter().enumerate() {
                let keeping = kept == Some(index);
                let (inside, _) = duppage::place(&song.path, &self.state.folders);
                let detail = songs::detail(song, &self.state.folders);
                Row::new("\u{E8D6}", &inside, &detail)
                    .status(if keeping { "Keeping" } else { "" })
                    .status_color(theme::AREA_FINE)
                    .show(ui, text, t, |ui, text| {
                        if !keeping
                            && Button::new("Keep this one")
                                .enabled(can_pick)
                                .show(ui, text, t)
                                .clicked()
                        {
                            keep = Some((group_index, index));
                        }
                    });
            }
        }
        if let Some((group, song)) = keep
            && let Some(slot) = self.state.song_keep.get_mut(group)
        {
            *slot = song;
        }
        more(ui, text, t, report.groups.len(), songs::SHOWN, "songs");
        ask
    }

    fn empties(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme, report: &EmptyReport) -> bool {
        if report.folders.is_empty() {
            return false;
        }
        heading(ui, text, t, "Empty folders");
        let chosen = self.state.empty_selected.iter().filter(|on| **on).count();
        let label = format!("Remove selected ({chosen})");
        let ask = self.remove_bar(ui, text, t, &label, false, chosen > 0);
        let quiet = Ink::new(t.secondary, t.window);
        let wrap = ui.available_width();
        ui.add_space(6.0);
        let said = "Some programs expect an empty folder to be there; clear any you do not recognise. Each one is checked again before it goes to the Recycle Bin.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = row::SPACING;
        let busy = self.state.removing != Removing::Idle;
        let mut switched = None;
        for (index, folder) in report.folders.iter().enumerate().take(empties::SHOWN) {
            let (inside, within) = duppage::place(folder, &self.state.folders);
            let detail = if within.is_empty() {
                String::new()
            } else {
                format!("In {within}")
            };
            let mut on = self
                .state
                .empty_selected
                .get(index)
                .copied()
                .unwrap_or(false);
            let (_, response) =
                Row::new("\u{E8B7}", &inside, &detail).show(ui, text, t, |ui, text| {
                    CheckBox::new(&mut on, "")
                        .name(&inside)
                        .enabled(!busy)
                        .show(ui, text, t)
                });
            if response.changed() {
                switched = Some((index, on));
            }
        }
        if let Some((index, on)) = switched
            && let Some(slot) = self.state.empty_selected.get_mut(index)
        {
            *slot = on;
        }
        if report.folders.len() > empties::SHOWN {
            let said = format!(
                "{} more are not shown; remove these and search again.",
                report.folders.len() - empties::SHOWN
            );
            text.label(ui, &said, Role::Body, quiet, Some(wrap));
        }
        ask
    }
}

fn heading(ui: &mut Ui, text: &mut Text, t: &Theme, title: &str) {
    ui.add_space(20.0);
    text.label(
        ui,
        title,
        Role::BodyStrong,
        Ink::new(t.text, t.window),
        None,
    );
    ui.add_space(8.0);
}

/// "N more groups are not shown", when the list was cut.
fn more(ui: &mut Ui, text: &mut Text, t: &Theme, total: usize, shown: usize, what: &str) {
    if total > shown {
        ui.add_space(8.0);
        let said = format!(
            "{} more {what} are not shown; remove these and search again.",
            total - shown
        );
        let wrap = ui.available_width();
        text.label(
            ui,
            &said,
            Role::Body,
            Ink::new(t.secondary, t.window),
            Some(wrap),
        );
    }
}
