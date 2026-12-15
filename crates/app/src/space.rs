//! Space: what fills a folder or drive, biggest first (`fusionpc_core::space`,
//! `fusionpc_core::spacepage`). A tree map shows the biggest items (a blue box is a folder to
//! look inside, a grey one a file), a bar splits the space by kind of file, and the largest files
//! below can be shown in Explorer or moved to the Recycle Bin after the one question. Measuring
//! is read-only and runs in the background with Stop. Below the folder box, the space Windows
//! keeps for itself (the hibernation file, reserved storage) has a switch each (administrator).
//!
//! Clicking a folder's box, Up, or a folder in the path above the map shows it at once from what
//! was measured; Back and Forward (the buttons, Alt+Left and Alt+Right, the mouse's side buttons)
//! go through the folders looked at. A folder shown from inside another one has its kinds of file
//! and largest files measured in the background.

use crate::theme::space::{self as map, FILE, FOLDER, FOLDER_HOVER};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Rect, Sense, TextureHandle, TextureOptions, Ui, pos2,
    vec2,
};
use fusionpc_core::dates::Date;
use fusionpc_core::describe::human;
use fusionpc_core::devicebackups;
use fusionpc_core::space::{self, BigFile, Kind, SpaceReport};
use fusionpc_core::spacepage::{self, Reserve, Reserves, SIZE_FILTERS, SpaceState};

use crate::text::{Ink, Role, Text};
use crate::theme::{self, Theme};
use crate::widgets::table::{Column, Line, Sorted, known_first, runs_descending};
use crate::widgets::{
    Button, CheckBox, DropDown, PathBar, ProgressBar, Question, Row, Table, TextField, Toggle,
    card, row,
};

/// The Largest files table's columns after the name.
const FILE_COLUMNS: [Column; 3] = [
    Column::new("Size", 90.0).descending(),
    Column::new("Changed", 110.0).descending(),
    Column::new("Folder", 320.0),
];
/// Each column's place in the sort, the name being 0.
const BY_NAME: usize = 0;
const BY_SIZE: usize = 1;
const BY_CHANGED: usize = 2;

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`SpacePage::recycle`].
    Ask(Question),
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
}

const MAP_HEIGHT: f32 = 320.0;
/// The progress bar's height, kept free while nothing is measured.
const PROGRESS_HEIGHT: f32 = 16.0;
const MAP_GAP: f32 = 2.0;

/// One colour per kind of file, fixed so a kind keeps its colour whatever else is there.
fn kind_color(kind: Kind) -> Color32 {
    match kind {
        Kind::Pictures => map::PICTURES,
        Kind::Video => map::VIDEO,
        Kind::Audio => map::AUDIO,
        Kind::Documents => map::DOCUMENTS,
        Kind::Archives => map::ARCHIVES,
        Kind::Programs => map::PROGRAMS,
        Kind::Code => map::CODE,
        Kind::Other => FILE,
    }
}

pub struct SpacePage {
    state: SpaceState,
    measuring: Option<Receiver<SpaceReport>>,
    /// A folder shown from inside another, being measured for its kinds and largest files.
    filling: Option<(PathBuf, Receiver<SpaceReport>, Arc<AtomicBool>)>,
    reserves: Option<Receiver<Reserves>>,
    /// iPhone and iPad backups: being looked for, then what was found (shown only when any).
    device_job: Option<Receiver<devicebackups::Found>>,
    device_backups: Option<devicebackups::Found>,
    switching: Option<Receiver<Result<String, String>>>,
    elevated: bool,
    /// Windows' folder picker, behind Browse.
    picker: crate::widgets::picker::Picker,
    /// When the drives were last looked at, to notice one plugged in or taken out.
    watched: Option<std::time::Instant>,
    /// Whether the folder was analyzed once on opening; the page lives for the session.
    started: bool,
    /// The tallest the part under the map has been, kept as its least height.
    below: f32,
    /// Where the folder looked at is remembered for next time; `None` keeps nothing.
    settings: Option<PathBuf>,
    /// The Largest files table's order; biggest first until a heading is pressed.
    sorted: Sorted,
    /// Each file type's icon by lower-case extension, read once; `None` when Windows gave none.
    icons: HashMap<String, Option<TextureHandle>>,
}

/// How often the page looks for a drive plugged in or taken out.
const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(3);

impl Default for SpacePage {
    fn default() -> Self {
        let saved = fusionpc_core::appsettings::default_path()
            .map(|p| fusionpc_core::appsettings::load(&p))
            .and_then(|s| s.space_folder);
        let state = SpaceState {
            folder: spacepage::start_folder(saved.as_deref()),
            drives: spacepage::drives(),
            ..SpaceState::default()
        };
        Self {
            state,
            measuring: None,
            filling: None,
            reserves: None,
            device_job: None,
            device_backups: None,
            switching: None,
            elevated: fusionpc_win::is_elevated() == Some(true),
            picker: Default::default(),
            watched: None,
            started: false,
            below: 0.0,
            settings: fusionpc_core::appsettings::default_path(),
            sorted: Sorted::by(BY_SIZE),
            icons: HashMap::new(),
        }
    }
}

impl SpacePage {
    /// The icon Windows shows for `file`'s type, read the first time the type is seen.
    fn type_icon(&mut self, ctx: &egui::Context, file: &BigFile) -> Option<&TextureHandle> {
        let extension = file
            .path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        self.icons
            .entry(extension)
            .or_insert_with_key(|extension| {
                let icon = fusionpc_win::icon::type_icon(extension).ok()?;
                let size = [icon.width as usize, icon.height as usize];
                (icon.rgba.len() == size[0] * size[1] * 4).then(|| {
                    let image = ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
                    ctx.load_texture(
                        format!("file-type-{extension}"),
                        image,
                        TextureOptions::LINEAR,
                    )
                })
            })
            .as_ref()
    }

    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.switching.as_ref().map(|_| "changing reserved storage")
    }

    /// Looks for iPhone and iPad backups again (the first time, and with every Analyze), showing
    /// what was found before until the answer comes.
    fn look_for_device_backups(&mut self, ctx: &egui::Context) {
        if self.device_job.is_some() {
            return;
        }
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(devicebackups::on_this_pc());
            ctx.request_repaint();
        });
        self.device_job = Some(receive);
    }

    fn analyze(&mut self, ctx: &egui::Context) {
        self.look_for_device_backups(ctx);
        let Some((folder, cancel)) = spacepage::begin(&mut self.state) else {
            return;
        };
        self.remember();
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(spacepage::analyze(&folder, &cancel));
            ctx.request_repaint();
        });
        self.measuring = Some(receive);
    }

    /// Keeps the folder looked at for next time, as the WinUI app does.
    fn remember(&self) {
        let Some(path) = &self.settings else {
            return;
        };
        let mut settings = fusionpc_core::appsettings::load(path);
        settings.space_folder = Some(self.state.folder.clone());
        let _ = fusionpc_core::appsettings::save(path, &settings);
    }

    /// Measures the folder shown in the background when it was shown from inside another, so its
    /// kinds of file and largest files are its own; one started for another folder is stopped.
    fn fill(&mut self, ctx: &egui::Context) {
        let wanted = spacepage::needs_details(&self.state);
        if self.filling.as_ref().map(|(p, _, _)| p) == wanted.as_ref() {
            return;
        }
        if let Some((_, _, cancel)) = self.filling.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        let Some(folder) = wanted else {
            return;
        };
        let (send, receive) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (ctx, stop, at) = (ctx.clone(), cancel.clone(), folder.clone());
        std::thread::spawn(move || {
            let _ = send.send(spacepage::analyze(&at, &stop));
            ctx.request_repaint();
        });
        self.filling = Some((folder, receive, cancel));
    }

    /// Goes to `folder`, from what was measured if it can, else by measuring it.
    fn open(&mut self, ctx: &egui::Context, folder: &Path) {
        if self.state.running {
            return;
        }
        if spacepage::go(&mut self.state, folder) {
            self.analyze(ctx);
        } else {
            self.remember();
        }
    }

    /// Goes back (or `forward`) a folder. Returns whether there is one to go to, even while
    /// measuring, when it waits: Back then stays on this page.
    fn step(&mut self, ctx: &egui::Context, forward: bool) -> bool {
        if self.state.history.next(forward).is_none() {
            return false;
        }
        if self.state.running {
            return true;
        }
        if spacepage::step(&mut self.state, forward) {
            self.analyze(ctx);
        } else {
            self.remember();
        }
        true
    }

    /// The keys and the mouse's side buttons: a folder back (or `forward`) while there is one;
    /// for Back the shell then goes back a page. Returns whether a folder took it.
    pub fn step_folder(&mut self, ctx: &egui::Context, forward: bool) -> bool {
        self.step(ctx, forward)
    }

    fn read_reserves(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        let elevated = self.elevated;
        std::thread::spawn(move || {
            let _ = send.send(spacepage::read_reserves(elevated));
            ctx.request_repaint();
        });
        self.state.reserves_loaded = true;
        self.reserves = Some(receive);
    }

    /// Moves the file asked about to the Recycle Bin, after the person said yes.
    pub fn recycle(&mut self) {
        spacepage::recycle(&mut self.state);
    }

    /// The question was cancelled.
    pub fn cancelled(&mut self) {
        self.state.asking = None;
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        if self.watched.is_none_or(|at| at.elapsed() >= WATCH_EVERY) {
            self.watched = Some(std::time::Instant::now());
            self.state.drives = spacepage::drives();
        }
        ui.ctx().request_repaint_after(WATCH_EVERY);
        if !self.state.reserves_loaded {
            self.read_reserves(ui.ctx());
        }
        if self.device_backups.is_none() {
            self.look_for_device_backups(ui.ctx());
        }
        if let Some(job) = &self.device_job
            && let Ok(found) = job.try_recv()
        {
            self.device_job = None;
            self.device_backups = Some(found);
        }
        // The first visit looks at the folder at once: the person's own, or the last one looked at.
        if !self.started {
            self.started = true;
            self.analyze(ui.ctx());
        }
        if let Some(job) = &self.measuring
            && let Ok(report) = job.try_recv()
        {
            self.measuring = None;
            self.state.running = false;
            spacepage::arrived(&mut self.state, report);
        }
        if let Some((_, job, _)) = &self.filling
            && let Ok(report) = job.try_recv()
        {
            self.filling = None;
            if !report.cancelled {
                spacepage::filled(&mut self.state, report);
            }
        }
        if let Some(job) = &self.reserves
            && let Ok(read) = job.try_recv()
        {
            self.reserves = None;
            self.state.reserves = Some(read);
        }
        if let Some(job) = &self.switching
            && let Ok(result) = job.try_recv()
        {
            self.switching = None;
            self.state.switching = None;
            self.state.reserve_note = Some(result);
            self.read_reserves(ui.ctx());
        }
        let ground = t.window;
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let mut action = None;
        let said = "What fills a folder or drive, biggest first. Looking changes nothing.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        // The progress bar's place is kept while nothing runs, so the page never moves down
        // when measuring starts.
        ui.add_space(8.0);
        ui.scope(|ui| {
            ui.set_max_width(320.0);
            if self.state.running {
                ProgressBar::new(None).show(ui, t);
            } else {
                ui.allocate_exact_size(vec2(320.0, PROGRESS_HEIGHT), Sense::hover());
            }
        });
        ui.add_space(12.0);
        let mut go: Option<PathBuf> = None;
        let mut stepped: Option<bool> = None;
        let mut analyze = false;
        let running = self.state.running;
        let mut browse = false;
        let picking = self.picker.open_now();
        match self.picker.chosen() {
            Some(Ok(folder)) if !running => go = Some(folder),
            Some(Err(why)) => {
                self.state.problem = Some(format!("Windows' picker did not open: {why}"))
            }
            _ => {}
        }
        card(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // What Browse, Up and Analyze leave: three buttons at least 96 wide, with their
                // gaps.
                let room = (ui.available_width() - 3.0 * (96.0 + 8.0)).max(120.0);
                let field = TextField::new(
                    &mut self.state.folder,
                    "A folder, like C:\\Users\\you\\Downloads",
                )
                .width(room)
                .enabled(!running)
                .show(ui, text, t);
                // Enter in the box looks at what was typed or pasted, as Analyze does.
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if Button::new("Browse")
                    .enabled(!running && !picking)
                    .show(ui, text, t)
                    .clicked()
                {
                    browse = true;
                }
                let parent = spacepage::parent_of(&self.state.folder);
                if Button::new("Up")
                    .enabled(!running && parent.is_some())
                    .show(ui, text, t)
                    .clicked()
                {
                    go = parent.map(PathBuf::from);
                }
                if running {
                    let stopping = self.state.cancel.load(Ordering::Relaxed);
                    let label = if stopping { "Stopping\u{2026}" } else { "Stop" };
                    if Button::new(label)
                        .fits(&["Stop", "Stopping\u{2026}"])
                        .enabled(!stopping)
                        .show(ui, text, t)
                        .clicked()
                    {
                        spacepage::stop(&self.state);
                    }
                } else {
                    analyze =
                        Button::new("Analyze").accent().show(ui, text, t).clicked() || entered;
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                text.label(
                    ui,
                    "Look at",
                    Role::Caption,
                    Ink::new(t.secondary, t.card),
                    None,
                );
                if let Some(home) = spacepage::home()
                    && Button::new("Your folder")
                        .enabled(!running)
                        .show(ui, text, t)
                        .clicked()
                {
                    go = Some(PathBuf::from(home));
                }
                for drive in &self.state.drives {
                    if Button::new(drive)
                        .enabled(!running)
                        .show(ui, text, t)
                        .clicked()
                    {
                        go = Some(PathBuf::from(drive));
                    }
                }
            });
        });
        if let Some(problem) = &self.state.problem {
            ui.add_space(6.0);
            text.label(
                ui,
                problem,
                Role::Body,
                Ink::new(t.caution, ground),
                Some(wrap),
            );
        }
        crate::widgets::body(ui, |ui| {
            if let Some(asked) = self.reserves_section(ui, text, t) {
                action = Some(asked);
            }
            let report = self.state.report.clone();
            match &report {
                None => {
                    if !running {
                        ui.add_space(8.0);
                        let said = "Pick a place and press Analyze. Every folder and file below it is measured.";
                        text.label(ui, said, Role::Body, quiet, Some(wrap));
                    }
                }
                Some(report) => {
                    let at = self.state.at;
                    let here = report.tree.path(&report.root, at);
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if Button::new("Back")
                            .glyph("\u{e72b}")
                            .enabled(!running && self.state.history.can_back())
                            .show(ui, text, t)
                            .clicked()
                        {
                            stepped = Some(false);
                        }
                        if Button::new("Forward")
                            .glyph("\u{e72a}")
                            .enabled(!running && self.state.history.can_forward())
                            .show(ui, text, t)
                            .clicked()
                        {
                            stepped = Some(true);
                        }
                    });
                    ui.add_space(8.0);
                    // The path, each folder in it a place to go; the last is the one shown.
                    let crumbs = spacepage::crumbs(&here);
                    if let Some(path) = PathBar::new(&crumbs).enabled(!running).show(ui, text, t) {
                        go = Some(path);
                    }
                    text.label(
                        ui,
                        &spacepage::summary(report, at),
                        Role::Body,
                        quiet,
                        Some(wrap),
                    );
                    heading(ui, text, t, "Biggest here");
                    let owned = spacepage::map_items(report, at);
                    let items: Vec<&space::Entry> = owned.iter().collect();
                    if items.is_empty() {
                        // The map's place, so what is below stays where it was.
                        ui.allocate_ui(vec2(ui.available_width(), MAP_HEIGHT), |ui| {
                            ui.set_min_height(MAP_HEIGHT);
                            let said = "This folder is empty or cannot be read.";
                            text.label(ui, said, Role::Body, quiet, None);
                        });
                    } else if let Some(folder) = tree_map(ui, text, t, &items) {
                        go = Some(PathBuf::from(folder));
                    }
                    ui.add_space(4.0);
                    let said = "Each box is as big as what it holds. Blue boxes are folders: click one to look inside. Grey boxes are files.";
                    text.label(ui, said, Role::Body, quiet, Some(wrap));
                    // What is under the map never gets shorter while folders are looked at, so the
                    // page cannot scroll back and move the map when a smaller folder is shown.
                    let below = self.below;
                    let under = ui.scope(|ui| {
                        ui.set_min_height(below);
                        // The report already copied when it was measured here, else one measured here in
                        // the background.
                        let measured_here = (at > 0)
                            .then(|| spacepage::details(&self.state).cloned())
                            .flatten();
                        let details = if at == 0 {
                            Some(report)
                        } else {
                            measured_here.as_ref()
                        };
                        if details.is_none() {
                            ui.add_space(8.0);
                            let said =
                                "Measuring this folder's kinds of file and largest files\u{2026}";
                            text.label(ui, said, Role::Body, quiet, Some(wrap));
                        }
                        let report = details.unwrap_or(report);
                        if details.is_some() && !report.kinds.is_empty() {
                            heading(ui, text, t, "By kind of file");
                            kinds_card(ui, text, t, report);
                        }
                        if details.is_some() && !report.largest.is_empty() {
                            heading(ui, text, t, "Largest files");
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                let names: Vec<&str> =
                                    SIZE_FILTERS.iter().map(|(l, _)| *l).collect();
                                DropDown::new("space-size", &mut self.state.min_size, &names)
                                    .name("Size")
                                    .width(200.0)
                                    .show(ui, text, t);
                                CheckBox::new(
                                    &mut self.state.only_old,
                                    "Not changed for over a year",
                                )
                                .ground(ground)
                                .show(ui, text, t);
                            });
                            ui.add_space(6.0);
                            if let Some(note) = &self.state.note {
                                text.label(
                                    ui,
                                    note,
                                    Role::Body,
                                    Ink::new(theme::AREA_FINE, ground),
                                    Some(wrap),
                                );
                            }
                            let files: Vec<_> =
                                spacepage::shown_files(&self.state, SystemTime::now())
                                    .into_iter()
                                    .cloned()
                                    .collect();
                            if files.is_empty() {
                                text.label(
                                    ui,
                                    "No files match these filters.",
                                    Role::Body,
                                    quiet,
                                    None,
                                );
                            }
                            let mut files = files;
                            sort_files(&mut files, self.sorted);
                            let mut ask: Option<PathBuf> = None;
                            let table = Table::new("space-largest", &FILE_COLUMNS).picture();
                            if !files.is_empty() {
                                table.heading(ui, text, t, Some(&mut self.sorted), None);
                                table.card(ui, t, |ui| {
                                    for (index, file) in files.iter().enumerate() {
                                        let picture = self
                                            .type_icon(ui.ctx(), file)
                                            .map(|icon| (icon.id(), None));
                                        let name = file_name(file);
                                        let tip = file.path.to_string_lossy().into_owned();
                                        let line = Line {
                                            name: &name,
                                            values: file_values(file),
                                            picture,
                                            glyph: "\u{E8A5}",
                                            tip: &tip,
                                            check: None,
                                        };
                                        table.line(ui, text, t, index, line, |ui, text| {
                                            let said = format!("Recycle {name}");
                                            if Button::new("Recycle")
                                                .spoken(&said)
                                                .show(ui, text, t)
                                                .clicked()
                                            {
                                                ask = Some(file.path.clone());
                                            }
                                            let said = format!("Show {name} in File Explorer");
                                            if Button::new("Show")
                                                .spoken(&said)
                                                .show(ui, text, t)
                                                .clicked()
                                            {
                                                self.state.problem =
                                                    spacepage::show_in_explorer(&file.path).err();
                                            }
                                        });
                                    }
                                });
                            }
                            if let Some(path) = ask {
                                self.state.note = None;
                                let line = path.to_string_lossy().into_owned();
                                self.state.asking = Some(path);
                                action = Some(Action::Ask(Question::new(
                                    "Move this file to the Recycle Bin?",
                                    vec![line],
                                    "Move it",
                                )));
                            }
                        }
                        if report.unreadable > 0 {
                            ui.add_space(8.0);
                            let said = format!(
                                "{} could not be read; they may need administrator rights.",
                                spacepage::count(report.unreadable, "folder", "folders")
                            );
                            text.label(ui, &said, Role::Body, quiet, Some(wrap));
                        }
                    });
                    self.below = self.below.max(under.response.rect.height());
                }
            }
            // Below the report, so a list that arrives later never moves what is already there.
            self.device_backups_section(ui, text, t);
            if let Some(folder) = go {
                self.open(ui.ctx(), &folder);
            }
            if let Some(forward) = stepped {
                self.step(ui.ctx(), forward);
            }
            if browse {
                let title = "Choose the folder to look at";
                self.picker
                    .open(ui.ctx(), fusionpc_win::picker::Kind::Folder, title);
            }
            if analyze {
                self.analyze(ui.ctx());
            }
            self.fill(ui.ctx());
            action
        })
    }

    /// The space Windows keeps for itself, a switch each. Without administrator rights each
    /// control is a shield button that offers the restart.
    fn reserves_section(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        use fusionpc_core::reserves;
        heading(ui, text, t, "Space Windows keeps for itself");
        let quiet = Ink::new(t.secondary, t.window);
        let Some(read) = self.state.reserves.clone() else {
            text.label(ui, "Asking Windows\u{2026}", Role::Body, quiet, None);
            return None;
        };
        let busy = self.state.switching.is_some();
        let mut action = None;
        let mut flip: Option<(Reserve, bool)> = None;
        let elevated = self.elevated;
        let mut control = |ui: &mut Ui, text: &mut Text, which: Reserve, on: bool| {
            if elevated {
                let mut value = on;
                if Toggle::new(&mut value, "")
                    .name(which.name())
                    .enabled(!busy)
                    .show(ui, text, t)
                    .changed()
                {
                    flip = Some((which, value));
                }
            } else if Button::new(if on { "Turn off" } else { "Turn on" })
                .fits(&["Turn off", "Turn on"])
                .shield(true)
                .show(ui, text, t)
                .clicked()
            {
                action = Some(Action::RunAsAdmin);
            }
        };
        match &read.hibernation {
            Ok(h) => {
                let detail = reserves::hibernation_detail(h);
                Row::new("\u{E708}", "Hibernation file", &detail).show(ui, text, t, |ui, text| {
                    control(ui, text, Reserve::Hibernation, h.on)
                });
            }
            Err(why) => {
                let detail = format!("Windows would not say: {why}");
                Row::new("\u{E708}", "Hibernation file", &detail)
                    .status("Unknown")
                    .show(ui, text, t, |_, _| ());
            }
        }
        match &read.reserved {
            Some(Ok(on)) => {
                let detail = reserves::reserved_detail(*on);
                Row::new("\u{E7B8}", "Reserved storage", &detail).show(ui, text, t, |ui, text| {
                    control(ui, text, Reserve::ReservedStorage, *on)
                });
            }
            Some(Err(why)) => {
                let detail = format!("Windows would not say: {why}");
                Row::new("\u{E7B8}", "Reserved storage", &detail)
                    .status("Unknown")
                    .show(ui, text, t, |_, _| ());
            }
            None => {
                let detail = format!(
                    "{} kept aside for updates. Only an administrator can see or change it.",
                    reserves::RESERVED_STORAGE_SIZE
                );
                Row::new("\u{E7B8}", "Reserved storage", &detail).show(ui, text, t, |ui, text| {
                    if Button::new("Show").shield(true).show(ui, text, t).clicked() {
                        action = Some(Action::RunAsAdmin);
                    }
                });
            }
        }
        if let Some((which, on)) = self.state.switching {
            let said = format!(
                "Turning {} {}\u{2026}",
                which.name(),
                if on { "on" } else { "off" }
            );
            text.label(ui, &said, Role::Body, quiet, None);
        } else if let Some(note) = &self.state.reserve_note {
            let (line, color) = match note {
                Ok(done) => (done.as_str(), theme::AREA_FINE),
                Err(why) => (why.as_str(), t.caution),
            };
            text.label(ui, line, Role::Body, Ink::new(color, t.window), None);
        }
        if let Some((which, on)) = flip
            && spacepage::reserve_on(Some(&read), which).is_some_and(|now| now != on)
        {
            self.state.switching = Some((which, on));
            self.state.reserve_note = None;
            let (send, receive) = channel();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let _ = send.send(spacepage::switch_reserve(which, on));
                ctx.request_repaint();
            });
            self.switching = Some(receive);
        }
        action
    }
}

impl SpacePage {
    /// iPhone and iPad backups on this PC, each with a way to open its folder, and Apple's way to
    /// delete one. Nothing is shown when there are none.
    fn device_backups_section(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) {
        let Some(found) = self
            .device_backups
            .as_ref()
            .filter(|f| !f.backups.is_empty() || !f.problems.is_empty())
        else {
            return;
        };
        ui.add_space(20.0);
        heading(ui, text, t, "iPhone and iPad backups");
        let quiet = Ink::new(t.secondary, t.window);
        let mut problem = None;
        for backup in &found.backups {
            let title = devicebackups::title(backup);
            let detail = devicebackups::detail(backup);
            Row::new("\u{E8EA}", &title, &detail).show(ui, text, t, |ui, text| {
                if Button::new("Open in File Explorer")
                    .show(ui, text, t)
                    .clicked()
                    && let Err(e) =
                        fusionpc_win::shell_open(&backup.folder.display().to_string(), "")
                {
                    problem = Some(format!("The folder could not be opened: {e}"));
                }
            });
        }
        let wrap = ui.available_width();
        for said in &found.problems {
            ui.add_space(6.0);
            text.label(
                ui,
                said,
                Role::Body,
                Ink::new(t.caution, t.window),
                Some(wrap),
            );
        }
        if !found.backups.is_empty() {
            ui.add_space(6.0);
            text.label(
                ui,
                devicebackups::HOW_TO_DELETE,
                Role::Body,
                quiet,
                Some(wrap),
            );
        }
        if let Some(problem) = problem {
            self.state.problem = Some(problem);
        }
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
    ui.spacing_mut().item_spacing.y = row::SPACING;
}

/// The tree map: each box as big as what it holds. Returns the folder clicked.
fn tree_map(ui: &mut Ui, text: &mut Text, t: &Theme, items: &[&space::Entry]) -> Option<String> {
    let width = ui.available_width();
    let (area, _) = ui.allocate_exact_size(vec2(width, MAP_HEIGHT), Sense::hover());
    let sizes: Vec<u64> = items.iter().map(|e| e.size).collect();
    let mut clicked = None;
    for tile in space::treemap(&sizes, width, MAP_HEIGHT) {
        let Some(entry) = items.get(tile.index) else {
            continue;
        };
        let rect = Rect::from_min_size(
            pos2(area.left() + tile.x, area.top() + tile.y),
            vec2(tile.w, tile.h),
        )
        .shrink(MAP_GAP / 2.0);
        if rect.width() < 1.0 || rect.height() < 1.0 {
            continue;
        }
        let id = ui.scope_id().with(("map", tile.index));
        let sense = if entry.is_dir {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(rect, id, sense);
        let fill = match (entry.is_dir, response.hovered()) {
            (true, true) => FOLDER_HOVER,
            (true, false) => FOLDER,
            _ => FILE,
        };
        let radius = if rect.width() > 40.0 && rect.height() > 26.0 {
            4
        } else {
            2
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius), fill);
        let detail = if entry.is_dir {
            format!(
                "{} \u{b7} {}",
                human(entry.size),
                spacepage::count(entry.files, "file", "files")
            )
        } else {
            human(entry.size)
        };
        let white = Ink::new(Color32::WHITE, fill);
        if rect.width() >= 64.0 && rect.height() >= 26.0 {
            let room = rect.width() - 16.0;
            let (name, _) = text.fit(ui.ctx(), &entry.name, Role::Caption, white, room);
            let clip = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            text.paint(
                &clip,
                pos2(rect.left() + 8.0, rect.top() + 6.0),
                &name,
                Role::Caption,
                white,
                None,
            );
            if rect.height() >= 44.0 {
                let (line, _) = text.fit(ui.ctx(), &detail, Role::Caption, white, room);
                text.paint(
                    &clip,
                    pos2(rect.left() + 8.0, rect.top() + 22.0),
                    &line,
                    Role::Caption,
                    white,
                    None,
                );
            }
        }
        let tip = if entry.is_dir {
            format!("{}, {detail}. Click to look inside.", entry.name)
        } else {
            format!("{}, {detail}", entry.name)
        };
        crate::widgets::Tooltip::new(&tip)
            .silent()
            .show(ui, &response, text, t);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &tip));
        if response.clicked() {
            clicked = Some(entry.path.to_string_lossy().into_owned());
        }
    }
    clicked
}

/// The space split by kind of file: a bar, then each kind with its size and count.
fn kinds_card(ui: &mut Ui, text: &mut Text, t: &Theme, report: &SpaceReport) {
    card(ui, t, |ui| {
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(width, 12.0), Sense::hover());
        let total: u64 = report.kinds.iter().map(|k| k.bytes).sum();
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), t.track);
        let mut x = rect.left();
        for kind in &report.kinds {
            if total == 0 {
                break;
            }
            let w = rect.width() * (kind.bytes as f32 / total as f32);
            let piece = Rect::from_min_max(pos2(x, rect.top()), pos2(x + w, rect.bottom()));
            ui.painter()
                .rect_filled(piece, CornerRadius::ZERO, kind_color(kind.kind));
            x += w;
        }
        ui.add_space(8.0);
        for kind in &report.kinds {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                ui.painter()
                    .rect_filled(dot, CornerRadius::same(2), kind_color(kind.kind));
                ui.add_space(4.0);
                ui.allocate_ui_with_layout(
                    vec2(120.0, 20.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(120.0);
                        text.label(
                            ui,
                            kind.kind.label(),
                            Role::Body,
                            Ink::new(t.text, t.card),
                            None,
                        );
                    },
                );
                let said = format!(
                    "{} \u{b7} {}",
                    human(kind.bytes),
                    spacepage::count(kind.files, "file", "files")
                );
                text.label(ui, &said, Role::Body, Ink::new(t.secondary, t.card), None);
            });
        }
        if report.stale_files > 0 {
            ui.add_space(4.0);
            let said = format!(
                "{} in {} not changed for over a year.",
                human(report.stale_bytes),
                spacepage::count(report.stale_files, "file", "files")
            );
            let room = ui.available_width();
            text.label(
                ui,
                &said,
                Role::Body,
                Ink::new(t.secondary, t.card),
                Some(room),
            );
        }
    });
}

/// A file's name as the table's first column shows it.
fn file_name(file: &BigFile) -> String {
    file.path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// A file's values under the Largest files headings: size, when it was changed, its folder.
fn file_values(file: &BigFile) -> Vec<String> {
    vec![
        human(file.size),
        changed(file).map(|d| d.to_string()).unwrap_or_default(),
        file.path
            .parent()
            .map_or_else(String::new, |p| p.to_string_lossy().into_owned()),
    ]
}

/// The day `file` was last changed; `None` when Windows did not say.
fn changed(file: &BigFile) -> Option<Date> {
    (file.modified > 0).then(|| Date::local_seconds(file.modified))
}

/// Puts `files` in the table's order; a tie keeps the order by name.
fn sort_files(files: &mut [BigFile], sorted: Sorted) {
    let down = runs_descending(&FILE_COLUMNS, sorted);
    files.sort_by_cached_key(|file| file_name(file).to_lowercase());
    if sorted.column == BY_NAME {
        if down {
            files.reverse();
        }
        return;
    }
    files.sort_by(|a, b| match sorted.column {
        BY_SIZE => known_first(Some(a.size), Some(b.size), down),
        BY_CHANGED => known_first(changed(a).map(Date::days), changed(b).map(Date::days), down),
        _ => known_first(a.path.parent(), b.path.parent(), down),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_of_file_has_its_own_colour_on_the_map() {
        let colours: Vec<Color32> = Kind::ALL.iter().map(|k| kind_color(*k)).collect();
        for (i, a) in colours.iter().enumerate() {
            for b in colours.iter().skip(i + 1) {
                assert_ne!(a, b, "two kinds share a colour");
            }
        }
        assert_ne!(
            kind_color(Kind::Other),
            FOLDER,
            "files never look like folders"
        );
    }

    fn file(path: &str, size: u64, modified: u64) -> BigFile {
        BigFile {
            path: PathBuf::from(path),
            size,
            modified,
        }
    }

    fn names(files: &[BigFile]) -> Vec<String> {
        files.iter().map(file_name).collect()
    }

    fn pressed_twice(column: usize) -> Sorted {
        let mut by = Sorted::by(column);
        by.press(column);
        by
    }

    #[test]
    fn largest_files_sort_by_each_column_and_turn_round() {
        let mut files = vec![
            file(r"C:\b\small.txt", 10, 200_000),
            file(r"C:\a\Big.iso", 900, 100_000),
            file(r"C:\c\unknown.bin", 500, 0),
        ];
        sort_files(&mut files, Sorted::by(BY_SIZE));
        assert_eq!(names(&files), ["Big.iso", "unknown.bin", "small.txt"]);
        sort_files(&mut files, pressed_twice(BY_SIZE));
        assert_eq!(names(&files), ["small.txt", "unknown.bin", "Big.iso"]);
        sort_files(&mut files, Sorted::by(BY_NAME));
        assert_eq!(names(&files), ["Big.iso", "small.txt", "unknown.bin"]);
        sort_files(&mut files, pressed_twice(BY_NAME));
        assert_eq!(names(&files), ["unknown.bin", "small.txt", "Big.iso"]);
        // Newest first; a file Windows gave no time for comes last either way.
        sort_files(&mut files, Sorted::by(BY_CHANGED));
        assert_eq!(names(&files), ["small.txt", "Big.iso", "unknown.bin"]);
        sort_files(&mut files, pressed_twice(BY_CHANGED));
        assert_eq!(names(&files), ["Big.iso", "small.txt", "unknown.bin"]);
        // By folder: C:\a, C:\b, C:\c.
        sort_files(&mut files, Sorted::by(3));
        assert_eq!(names(&files), ["Big.iso", "small.txt", "unknown.bin"]);
    }

    /// A folder of its own under the temporary folder, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = std::env::temp_dir().join(format!(
                "fusionpc-space-{name}-{}-{nanos}",
                std::process::id()
            ));
            Self(dir)
        }

        fn write(&self, relative: &str, bytes: usize) {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            std::fs::write(path, vec![0u8; bytes]).expect("file");
        }
    }

    impl Drop for Scratch {
        // Test-only: removes the scratch folder this test made under the temporary folder.
        // `remove_dir_all` does not follow junctions, so a link inside it is removed, not its
        // target.
        #[allow(clippy::disallowed_methods)]
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The page with `root` measured and shown, keeping nothing in the settings.
    fn page_at(root: &Path) -> SpacePage {
        let mut page = SpacePage {
            settings: None,
            started: true,
            ..SpacePage::default()
        };
        page.state.reserves_loaded = true;
        page.device_backups = Some(devicebackups::Found::default());
        page.state.folder = root.to_string_lossy().into_owned();
        let report = spacepage::analyze(root, &AtomicBool::new(false));
        spacepage::arrived(&mut page.state, report);
        page
    }

    /// One frame of the page; returns what a screen reader hears of it.
    fn frame(page: &mut SpacePage, ctx: &egui::Context) -> Vec<String> {
        ctx.enable_accesskit();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let mut text = Text::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 1400.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let _ = page.show(ui, &mut text, &t);
        });
        out.textures_delta.clear();
        let tree = out.platform_output.accesskit_update.expect("a tree");
        tree.nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()).map(str::to_string))
            .collect()
    }

    /// Where `label` is drawn from the top of the window, in one frame.
    fn top_of(page: &mut SpacePage, ctx: &egui::Context, label: &str) -> f64 {
        ctx.enable_accesskit();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let mut text = Text::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 1400.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let _ = page.show(ui, &mut text, &t);
        });
        out.textures_delta.clear();
        let tree = out.platform_output.accesskit_update.expect("a tree");
        tree.nodes
            .iter()
            .find(|(_, n)| n.label().or(n.value()) == Some(label))
            .and_then(|(_, n)| n.bounds())
            .map(|b| b.y0)
            .expect("drawn")
    }

    #[test]
    fn the_map_stays_where_it_was_when_a_folder_opens_or_is_measured() {
        let dir = Scratch::new("still");
        for i in 0..12 {
            dir.write(&format!("big/f{i}.bin"), 1000 + i);
        }
        dir.write("small/x.bin", 10);
        let root = dir.0.clone();
        let ctx = egui::Context::default();
        let mut page = page_at(&root);
        let _ = frame(&mut page, &ctx);
        let before = top_of(&mut page, &ctx, "Biggest here");
        page.open(&ctx, &root.join("small"));
        assert_eq!(top_of(&mut page, &ctx, "Biggest here"), before);
        let _ = filled(&mut page, &ctx);
        assert_eq!(top_of(&mut page, &ctx, "Biggest here"), before);
        page.state.running = true;
        assert_eq!(
            top_of(&mut page, &ctx, "Biggest here"),
            before,
            "the progress bar has its place"
        );
        page.state.running = false;
    }

    /// Waits for the background measuring of the folder shown, then draws it.
    fn filled(page: &mut SpacePage, ctx: &egui::Context) -> Vec<String> {
        for _ in 0..500 {
            if spacepage::details(&page.state).is_some() {
                break;
            }
            let _ = frame(page, ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        frame(page, ctx)
    }

    #[test]
    fn device_backups_that_arrive_late_do_not_move_the_report() {
        let dir = Scratch::new("phones");
        for i in 0..4 {
            dir.write(&format!("big/f{i}.bin"), 1000 + i);
        }
        let root = dir.0.clone();
        let ctx = egui::Context::default();
        let mut page = page_at(&root);
        let _ = frame(&mut page, &ctx);
        let before = top_of(&mut page, &ctx, "Biggest here");
        page.device_backups = Some(devicebackups::Found {
            backups: vec![devicebackups::DeviceBackup {
                folder: root.join("phone"),
                device: Some("Test iPhone".to_string()),
                last: None,
                bytes: 5,
                partial: false,
                encrypted: None,
            }],
            problems: Vec::new(),
        });
        let said = frame(&mut page, &ctx);
        assert!(
            said.iter().any(|l| l.starts_with("Test iPhone")),
            "{said:?}"
        );
        assert_eq!(top_of(&mut page, &ctx, "Biggest here"), before);
    }

    #[test]
    fn a_folder_opens_from_the_map_and_back_and_forward_return() {
        let dir = Scratch::new("map");
        dir.write("big/inner/a.bin", 4000);
        dir.write("big/b.bin", 3000);
        dir.write("c.bin", 1000);
        let root = dir.0.clone();
        let big = root.join("big");
        let ctx = egui::Context::default();
        let mut page = page_at(&root);
        let said = frame(&mut page, &ctx);
        assert!(
            said.iter()
                .any(|l| l == "By kind of file" || l == "Largest files")
        );
        assert!(!page.step_folder(&ctx, false), "nothing to go back to");

        page.open(&ctx, &big);
        assert!(!page.state.running, "shown from what was measured");
        assert_eq!(spacepage::here(&page.state), Some(big.clone()));
        let said = frame(&mut page, &ctx);
        assert!(
            said.iter().any(|l| l.starts_with("Measuring this folder")),
            "{said:?}"
        );
        assert!(page.filling.is_some(), "its details are measured");
        assert!(
            said.iter().any(|l| l == "big"),
            "the folder shown is read by name"
        );
        let said = filled(&mut page, &ctx);
        assert!(said.iter().any(|l| l == "Largest files"), "{said:?}");
        assert!(page.filling.is_none());
        assert!(
            said.iter()
                .any(|l| l == &format!("Go to {}", root.display()))
        );

        assert!(page.step_folder(&ctx, false));
        assert_eq!(spacepage::here(&page.state), Some(root.clone()));
        assert!(page.step_folder(&ctx, true));
        assert_eq!(spacepage::here(&page.state), Some(big));
        let _ = frame(&mut page, &ctx);
    }

    #[test]
    fn back_while_measuring_stays_on_the_page_and_waits() {
        let dir = Scratch::new("busy");
        dir.write("a/x.bin", 10);
        let root = dir.0.clone();
        let ctx = egui::Context::default();
        let mut page = page_at(&root);
        page.open(&ctx, &root.join("a"));
        page.state.running = true;
        assert!(page.step_folder(&ctx, false), "taken, so the shell stays");
        assert_eq!(spacepage::here(&page.state), Some(root.join("a")));
        page.open(&ctx, &root);
        assert_eq!(spacepage::here(&page.state), Some(root.join("a")));
        page.state.running = false;
        assert!(!page.step_folder(&ctx, true), "nothing ahead");
    }

    #[test]
    fn a_folder_not_measured_is_measured_and_shown() {
        let dir = Scratch::new("above");
        dir.write("a/x.bin", 10);
        let root = dir.0.clone();
        let ctx = egui::Context::default();
        let mut page = page_at(&root.join("a"));
        page.open(&ctx, &root);
        assert!(page.state.running, "above what was measured");
        for _ in 0..500 {
            let _ = frame(&mut page, &ctx);
            if !page.state.running {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(spacepage::here(&page.state), Some(root.clone()));
        assert!(page.state.history.can_back());
        assert!(page.step_folder(&ctx, false));
        assert_eq!(spacepage::here(&page.state), Some(root.join("a")));
    }

    #[test]
    fn a_file_says_its_size_day_and_folder() {
        let values = file_values(&file(r"C:\Users\me\Downloads\a.iso", 2048, 0));
        assert_eq!(values.len(), FILE_COLUMNS.len());
        assert_eq!(values[0], human(2048));
        assert_eq!(values[1], "", "no time from Windows: no day");
        assert_eq!(values[2], r"C:\Users\me\Downloads");
    }
}
