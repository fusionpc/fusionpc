//! The Catalog tab of Applications: FusionPC's reviewed list of programs (`config/programs.json`,
//! `fusionpc_core::install`) with a search box, a category and the ready-made sets. A program
//! already on this PC says so and cannot be selected; the rest have a box. Install asks first
//! (the one question dialog, with what WinGet does for each), then they install one after
//! another through WinGet, each install's additions recorded so it can be removed completely
//! later. Stop lets the one installing finish and skips the rest. FusionPC never downloads an
//! installer itself. A program on this PC has Open (when something starts it) and Details: what
//! the installed list says, where it lives, Open folder and Install again. Every program links to
//! its maker's website.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureId, TextureOptions, Ui};
use fusionpc_core::describe::plural;
use fusionpc_core::install::{self, Program, Programs};
use fusionpc_core::installed::Record;
use fusionpc_core::launch::{self, Found};
use fusionpc_core::uninstall::Program as Installed;
use fusionpc_core::updater;

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, CheckBox, DropDown, ProgressBar, Question, Row, TextField, row};

/// The size logos are made for the rows: twice the 24 points they are drawn at, so they stay
/// sharp at 200 %.
const LOGO: usize = 48;

/// One install of a run: the program's name, its result, and a note when the record failed.
pub type Done = (String, Result<(), String>, Option<String>);

/// What an install run says as it goes.
enum Run {
    Started(String),
    Done(Done),
    /// Stop was pressed: the names of what was not installed.
    Skipped(Vec<String>),
    Finished,
}

/// What Open and Details are worked out from, read in the background: FusionPC's install records,
/// the Start menu's shortcuts and the Windows apps.
/// The install records, the Start menu's shortcuts and the Windows apps (`None` when Windows
/// could not list them).
type Starters = (Vec<Record>, Vec<PathBuf>, Option<Vec<launch::WindowsApp>>);

pub struct Catalog {
    catalog: Programs,
    categories: Vec<String>,
    search: String,
    /// 0 for all categories, else the category's place plus one.
    category: usize,
    /// The set the list is narrowed to, by its place in the catalog's sets.
    pick: Option<usize>,
    selected: BTreeSet<String>,
    has_winget: bool,
    /// Repair WinGet, offered while WinGet is missing.
    winget_fix: crate::wingetfix::WingetFix,
    /// The catalog programs on this PC by lower-case id, with the name Windows lists them under;
    /// what WinGet said last time until it answers again.
    on_pc: Option<BTreeMap<String, String>>,
    asking: Option<Receiver<Option<BTreeMap<String, String>>>>,
    /// The ids FusionPC's record says it installed.
    recorded: BTreeSet<String>,
    logos: HashMap<String, TextureHandle>,
    loading: Option<Receiver<(String, ColorImage)>>,
    run: Option<(Receiver<Run>, usize)>,
    stop: Arc<AtomicBool>,
    installing: Option<String>,
    done: Vec<Done>,
    skipped: Vec<String>,
    /// A run ended since the page last asked: the other tabs read again.
    changed: bool,
    /// Cards (a grid, for browsing) or a list (one row each), as last chosen.
    cards: bool,
    /// The cards or rows laid out at least once in the view shown. Laying out a program's words
    /// the first time is slow (a card about 10 ms), so the first frames lay out those in view and
    /// [`WARM_PER_FRAME`] more, and leave the space of the others empty: the window keeps
    /// answering.
    drawn: HashSet<String>,
    /// How many cards or rows out of view this frame may still lay out for the first time.
    warm_left: usize,
    /// Something was installed or removed elsewhere: WinGet is asked again what is on this PC,
    /// the last answer shown meanwhile.
    recheck: bool,
    /// FusionPC's install records and the Start menu's shortcuts, read once in the background:
    /// what Open and Details need.
    records: Vec<Record>,
    shortcuts: Vec<PathBuf>,
    /// The Windows apps (Slack or Teams from the Store) and how each starts: they have no
    /// shortcut file to find.
    apps: Vec<launch::WindowsApp>,
    reading: Option<Receiver<Starters>>,
    /// A recheck came while a read was still out: once it lands, the records, shortcuts and
    /// Windows apps are read again, as that read may have missed what changed.
    reread: bool,
    read: bool,
    /// What is known about each program on this PC, by id, worked out once per change of what
    /// is installed (it looks at files).
    found: HashMap<String, Found>,
    /// How many installed programs `found` was worked out for.
    found_for: usize,
    /// The program whose details are open.
    details: Option<String>,
    /// The programs being started by Open, in the background (through Explorer it can take a
    /// moment): each one's name and how its start went.
    opening: Vec<(String, Receiver<std::io::Result<()>>)>,
    /// A dialog is open over the page: a failed Open waits until it is closed, so it never
    /// replaces the question being asked.
    dialog_open: bool,
}

impl Default for Catalog {
    fn default() -> Self {
        let catalog = install::catalog();
        let categories = std::iter::once("All categories".to_string())
            .chain(catalog.categories.iter().map(|c| c.name.clone()))
            .collect();
        let on_pc = updater::last_answer_path()
            .and_then(|p| updater::read_last_answer(&p))
            .map(|(ids, _)| ids);
        Self {
            catalog,
            categories,
            search: String::new(),
            category: 0,
            pick: None,
            selected: BTreeSet::new(),
            has_winget: fusionpc_win::winget::available(),
            winget_fix: Default::default(),
            on_pc,
            asking: None,
            recorded: recorded(),
            logos: HashMap::new(),
            loading: None,
            run: None,
            stop: Arc::new(AtomicBool::new(false)),
            installing: None,
            done: Vec::new(),
            skipped: Vec::new(),
            changed: false,
            records: Vec::new(),
            shortcuts: Vec::new(),
            apps: Vec::new(),
            reading: None,
            reread: false,
            read: false,
            found: HashMap::new(),
            found_for: 0,
            details: None,
            opening: Vec::new(),
            dialog_open: false,
            cards: fusionpc_core::appsettings::default_path()
                .and_then(|path| fusionpc_core::appsettings::load(&path).install_cards)
                .unwrap_or(true),
            drawn: HashSet::new(),
            warm_left: 0,
            recheck: false,
        }
    }
}

/// How many cards out of view a frame lays out for the first time.
const WARM_PER_FRAME: usize = 8;

/// Whether a card or row is laid out this frame: always when it is in view or was laid out before, else
/// while `warm_left` (taken from) lasts.
fn lay_out_now(in_view: bool, drawn_before: bool, warm_left: &mut usize) -> bool {
    if in_view || drawn_before {
        return true;
    }
    if *warm_left == 0 {
        return false;
    }
    *warm_left -= 1;
    true
}

/// What the tab asks of the page around it.
pub enum Action {
    /// Ask this question; a yes goes back through [`Catalog::install`].
    Ask(Question),
    /// Show a program's details; the answer goes back through [`Catalog::details_answered`].
    Details(Question),
}

impl Catalog {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.run.as_ref().map(|_| "installing apps")
    }

    /// Whether an install run is going; WinGet does one thing at a time.
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }

    /// Whether a run ended since this was last asked.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// WinGet was repaired (on this tab or Updates): whether it is there now, and what is on
    /// this PC, are asked again.
    pub fn winget_repaired(&mut self) {
        self.has_winget = fusionpc_win::winget::available();
        self.recheck();
    }

    /// Whether WinGet is to be asked again what is on this PC, for tests.
    #[cfg(test)]
    pub fn rechecking(&self) -> bool {
        self.recheck
    }

    /// Asks WinGet again what is on this PC, the next time the tab is drawn: a program was
    /// uninstalled or installed elsewhere in FusionPC.
    pub fn recheck(&mut self) {
        self.recheck = true;
    }

    /// Asks WinGet what is on this PC the first time and after [`Catalog::recheck`]. A recheck
    /// also reads the records, shortcuts and Windows apps again: a program installed elsewhere
    /// (Slack from the Store) has its Open only from them.
    fn ask_if_due(&mut self, ctx: &egui::Context) {
        if !self.has_winget
            || self.asking.is_some()
            || !(self.on_pc.is_none() || self.recheck)
            || self.run.is_some()
        {
            return;
        }
        if self.recheck {
            // WinGet is asked at once. A read started before the change may miss what changed:
            // it is read again once that read lands.
            if self.reading.is_some() {
                self.reread = true;
            } else {
                self.read_records(ctx);
            }
            self.recheck = false;
        }
        self.ask_winget(ctx);
    }

    fn ask_winget(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(install::on_this_pc().ok().map(|(ids, _)| ids));
            ctx.request_repaint();
        });
        self.asking = Some(receive);
    }

    fn read_records(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let env = fusionpc_core::scan::system_env;
            let records = fusionpc_core::installed::default_path(&env)
                .and_then(|p| fusionpc_core::installed::load(&p).ok())
                .unwrap_or_default();
            let shortcuts = fusionpc_core::installed::start_menu_shortcuts(&env);
            let apps = launch::windows_apps();
            let _ = send.send((records, shortcuts, apps));
            ctx.request_repaint();
        });
        self.reading = Some(receive);
        self.read = true;
    }

    /// What is known about program `id` on this PC; `None` when it is not here.
    fn found(&mut self, id: &str, programs: &[Installed]) -> Option<Found> {
        let listed = self.on_pc.as_ref()?.get(&id.to_lowercase())?.clone();
        if let Some(found) = self.found.get(id) {
            return Some(found.clone());
        }
        let program = self.catalog.find(id)?;
        let record = self.records.iter().find(|r| r.id.eq_ignore_ascii_case(id));
        let names = [program.name.as_str(), listed.as_str()];
        let found = launch::about(programs, record, &self.shortcuts, &self.apps, &names);
        self.found.insert(id.to_string(), found.clone());
        Some(found)
    }

    /// Installs program `id` once more over what is there (WinGet's `--force`), after the person
    /// asked from its details.
    fn reinstall(&mut self, ctx: &egui::Context, id: &str) {
        if self.run.is_some() {
            return;
        }
        let Some(name) = self.catalog.find(id).map(|p| p.name.clone()) else {
            return;
        };
        let (send, receive) = channel();
        let ctx = ctx.clone();
        let id = id.to_string();
        std::thread::spawn(move || {
            let _ = send.send(Run::Started(name.clone()));
            ctx.request_repaint();
            let result = install::reinstall(&id).map_err(|e| e.to_string());
            let _ = send.send(Run::Done((name, result, None)));
            let _ = send.send(Run::Finished);
            ctx.request_repaint();
        });
        self.done.clear();
        self.skipped.clear();
        self.stop = Arc::new(AtomicBool::new(false));
        self.run = Some((receive, 1));
    }

    /// What the person chose in a program's details: install it again, or open its folder.
    pub fn details_answered(&mut self, ctx: &egui::Context, answer: crate::widgets::Answer) {
        let Some(id) = self.details.take() else {
            return;
        };
        match answer {
            crate::widgets::Answer::Yes => self.reinstall(ctx, &id),
            crate::widgets::Answer::Also => {
                if let Some(folder) = self.found.get(&id).and_then(|f| f.folder.clone()) {
                    let _ = fusionpc_win::shell_open(&folder.display().to_string(), "");
                }
            }
            crate::widgets::Answer::Cancel => {}
        }
    }

    fn load_logos(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        let ids: Vec<String> = self.catalog.programs.iter().map(|p| p.id.clone()).collect();
        std::thread::spawn(move || {
            for id in ids {
                let Some(image) = crate::logos::of(&id)
                    .and_then(crate::decode_png)
                    .and_then(|(w, h, rgba)| shrink(w, h, &rgba, LOGO))
                else {
                    continue;
                };
                if send.send((id, image)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        self.loading = Some(receive);
    }

    /// Installs what is selected, one after another, after the person said yes.
    pub fn install(&mut self, ctx: &egui::Context) {
        if self.run.is_some() {
            return;
        }
        let chosen: Vec<(String, String)> = chosen(&self.catalog, &self.selected)
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        if chosen.is_empty() {
            return;
        }
        let (send, receive) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        let ctx = ctx.clone();
        let count = chosen.len();
        std::thread::spawn(move || {
            for (at, (id, name)) in chosen.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    let rest = chosen.iter().skip(at).map(|(_, n)| n.clone()).collect();
                    let _ = send.send(Run::Skipped(rest));
                    break;
                }
                let _ = send.send(Run::Started(name.clone()));
                ctx.request_repaint();
                let (result, problem) = install::install_on_this_pc(id);
                let _ = send.send(Run::Done((name.clone(), result, problem)));
                ctx.request_repaint();
            }
            let _ = send.send(Run::Finished);
            ctx.request_repaint();
        });
        self.done.clear();
        self.skipped.clear();
        self.run = Some((receive, count));
    }

    fn take_in(&mut self, ctx: &egui::Context) {
        let landed = self.reading.as_ref().map(Receiver::try_recv);
        match landed {
            Some(Ok((records, shortcuts, apps))) => {
                self.records = records;
                self.shortcuts = shortcuts;
                // When Windows could not list its apps, the last list stays: an app's Open is
                // not lost to a failed read.
                if let Some(apps) = apps {
                    self.apps = apps;
                }
                self.reading = None;
                self.found.clear();
            }
            // The read ended without an answer: what was known stays.
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => self.reading = None,
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => {}
        }
        if self.reading.is_none() && std::mem::take(&mut self.reread) {
            self.read_records(ctx);
        }
        if let Some(loading) = &self.loading {
            while let Ok((id, image)) = loading.try_recv() {
                let texture = ctx.load_texture(format!("logo-{id}"), image, TextureOptions::LINEAR);
                self.logos.insert(id, texture);
            }
        }
        if let Some(asking) = &self.asking
            && let Ok(answer) = asking.try_recv()
        {
            // Without an answer, what was known stays.
            if answer.is_some() {
                self.on_pc = answer;
            }
            self.asking = None;
            self.found.clear();
            // What is on this PC now cannot stay selected.
            let on_pc = self.on_pc.clone();
            self.selected.retain(|id| !is_on(on_pc.as_ref(), id));
        }
        let mut finished = false;
        if let Some((run, _)) = &self.run {
            while let Ok(said) = run.try_recv() {
                match said {
                    Run::Started(name) => self.installing = Some(name),
                    Run::Done(done) => self.done.push(done),
                    Run::Skipped(names) => self.skipped = names,
                    Run::Finished => finished = true,
                }
            }
        }
        if finished {
            self.run = None;
            self.installing = None;
            self.recorded = recorded();
            self.changed = true;
            // An install adds records and shortcuts: read them again.
            self.read_records(ctx);
            self.ask_winget(ctx);
        }
    }

    /// Draws the tab. `icon_of` gives the Installed tab's icon for a program by the name Windows
    /// lists it under, for programs without a bundled logo; `blocked` is set while another tab
    /// has WinGet busy.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        icon_of: &dyn Fn(&str) -> Option<TextureId>,
        blocked: bool,
        programs: &[Installed],
    ) -> Option<Action> {
        if self.loading.is_none() {
            self.load_logos(ui.ctx());
        }
        self.warm_left = WARM_PER_FRAME;
        if let Some(said) = self.next_message() {
            return Some(said);
        }
        if !self.read {
            self.read_records(ui.ctx());
        }
        if programs.len() != self.found_for {
            self.found.clear();
            self.found_for = programs.len();
        }
        self.ask_if_due(ui.ctx());
        self.take_in(ui.ctx());
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        if !self.has_winget {
            let said = "Windows Package Manager (WinGet) is not installed or not registered for this account. Repair WinGet, or get \u{201c}App Installer\u{201d} from the Microsoft Store, to install programs here.";
            text.label(ui, said, Role::Body, ink, Some(wrap));
            if self.winget_fix.show(ui, text, t) {
                self.winget_repaired();
                // The Updates tab asks WinGet again too.
                self.changed = true;
            }
            return None;
        }
        let said = format!(
            "{} people often want, each installed through WinGet from its maker\u{2019}s own package.",
            plural(self.catalog.programs.len(), "program", "programs")
        );
        text.label(ui, &said, Role::Body, quiet, Some(wrap));
        if self.on_pc.is_none() {
            let said = "Checking what is already on this PC\u{2026}";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
        }
        self.progress(ui, text, t, wrap);
        let busy = self.run.is_some();
        ui.add_space(12.0);
        // Wraps in a narrow window instead of pushing the page wider than it.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            TextField::new(
                &mut self.search,
                "Search, like \u{201c}pdf\u{201d} or \u{201c}password\u{201d}",
            )
            .search()
            .width(ui.available_width().min(320.0))
            .show(ui, text, t);
            let names: Vec<&str> = self.categories.iter().map(String::as_str).collect();
            DropDown::new("catalog-category", &mut self.category, &names)
                .name("Category")
                .width(240.0)
                .show(ui, text, t);
            // One button that says what it switches to.
            let label = if self.cards { "List view" } else { "Card view" };
            if Button::new(label).width(120.0).show(ui, text, t).clicked() {
                self.cards = !self.cards;
                self.drawn.clear();
                save_cards(self.cards);
            }
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            for (index, set) in self.catalog.sets.iter().enumerate() {
                let on = self.pick == Some(index);
                let mut button = Button::new(&set.name).enabled(!busy);
                if on {
                    button = button.accent();
                }
                if button.show(ui, text, t).clicked() {
                    if on {
                        self.pick = None;
                    } else {
                        self.selected = missing(set, self.on_pc.as_ref());
                        self.pick = Some(index);
                    }
                }
            }
        });
        ui.add_space(12.0);
        let mut action = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let picked = chosen(&self.catalog, &self.selected);
            let label = match picked.as_slice() {
                [] => "Install".to_string(),
                [one] => format!("Install {}", one.name),
                all => format!("Install {}", plural(all.len(), "program", "programs")),
            };
            let can = !busy && !blocked && !picked.is_empty();
            if Button::new(&label)
                .accent()
                .enabled(can)
                .show(ui, text, t)
                .clicked()
            {
                action = Some(Action::Ask(question(&picked)));
            }
            if busy {
                let stopping = self.stop.load(Ordering::Relaxed);
                let label = if stopping { "Stopping\u{2026}" } else { "Stop" };
                if Button::new(label)
                    .fits(&["Stop", "Stopping\u{2026}"])
                    .enabled(!stopping)
                    .show(ui, text, t)
                    .clicked()
                {
                    self.stop.store(true, Ordering::Relaxed);
                }
            } else if Button::new("Clear selection")
                .enabled(!self.selected.is_empty())
                .show(ui, text, t)
                .clicked()
            {
                self.selected.clear();
            }
        });
        if blocked && !busy {
            ui.add_space(4.0);
            let said = "Updates are running; installing can start when they finish.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
        }
        ui.add_space(12.0);
        let shown = shown(&self.catalog, &self.search, self.category, self.pick);
        if let Some(line) = pick_line(
            &self.catalog,
            self.pick,
            &self.selected,
            self.on_pc.as_ref(),
        ) {
            text.label(ui, &line, Role::Body, ink, Some(wrap));
            ui.add_space(8.0);
        } else if shown.len() != self.catalog.programs.len() {
            let line = format!("{} of {}.", shown.len(), self.catalog.programs.len());
            text.label(ui, &line, Role::Body, quiet, Some(wrap));
            ui.add_space(8.0);
        }
        let ids: Vec<String> = shown.iter().map(|p| p.id.clone()).collect();
        crate::widgets::body(ui, |ui| {
            ui.spacing_mut().item_spacing.y = row::SPACING;
            // Grouped under a heading per category, in the catalog's order, as the WinUI app had it.
            let categories: Vec<(String, String)> = self
                .catalog
                .categories
                .iter()
                .map(|c| (c.id.clone(), c.name.clone()))
                .collect();
            for (index, (category, name)) in categories.iter().enumerate() {
                let inside: Vec<String> = ids
                    .iter()
                    .filter(|id| {
                        self.catalog
                            .find(id)
                            .is_some_and(|p| p.category == *category)
                    })
                    .cloned()
                    .collect();
                if inside.is_empty() {
                    continue;
                }
                if index > 0 {
                    ui.add_space(GROUP_GAP);
                }
                text.label(ui, name, Role::BodyStrong, ink, None);
                ui.add_space(6.0);
                let asked = if self.cards {
                    self.card_grid(ui, text, t, icon_of, &inside, programs)
                } else {
                    self.list_rows(ui, text, t, icon_of, &inside, programs)
                };
                if asked.is_some() {
                    action = asked;
                }
            }
            action
        })
    }

    /// The programs as rows: the select box, the picture, the name and what it is, and its
    /// buttons.
    fn list_rows(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        icon_of: &dyn Fn(&str) -> Option<TextureId>,
        ids: &[String],
        programs: &[Installed],
    ) -> Option<Action> {
        let busy = self.run.is_some();
        let mut action = None;
        for id in ids {
            // A row not laid out yet keeps its place at the one-line height.
            let spot = egui::Rect::from_min_size(
                ui.next_widget_position(),
                egui::vec2(ui.available_width(), row::HEIGHT),
            );
            if !lay_out_now(
                ui.is_rect_visible(spot),
                self.drawn.contains(id),
                &mut self.warm_left,
            ) {
                ui.allocate_exact_size(spot.size(), egui::Sense::hover());
                ui.ctx().request_repaint();
                continue;
            }
            self.drawn.insert(id.clone());
            let Some(program) = self.catalog.find(id).cloned() else {
                continue;
            };
            let listed = self
                .on_pc
                .as_ref()
                .and_then(|ids| ids.get(&program.id.to_lowercase()));
            let picture = self
                .logos
                .get(&program.id)
                .map(TextureHandle::id)
                .or_else(|| listed.and_then(|name| icon_of(name)));
            let mut on = self.selected.contains(&program.id);
            let here = listed.is_some();
            let by_us = self.recorded.contains(&program.id);
            let found = self.found(&program.id, programs);
            let start = found.as_ref().and_then(|f| f.start.clone());
            let command = found.as_ref().and_then(|f| f.command.clone());
            let mut pressed = Pressed::default();
            Row::new(
                category_glyph(&program.category),
                &program.name,
                &program.description,
            )
            .picture(picture)
            .status(match (here, by_us) {
                (false, _) => "",
                (true, true) => "Installed by FusionPC",
                (true, false) => "Installed",
            })
            .show(ui, text, t, |ui, text| {
                pressed = buttons(
                    ui,
                    text,
                    t,
                    &program,
                    here,
                    start.is_some(),
                    command.as_deref(),
                );
                if !here {
                    let name = format!("Select {}", program.name);
                    CheckBox::new(&mut on, "")
                        .name(&name)
                        .enabled(!busy)
                        .show(ui, text, t);
                }
            });
            if let Some(asked) = self.pressed(pressed, &program, found.as_ref(), &ui.ctx().clone())
            {
                action = Some(asked);
            }
            if here || !on {
                self.selected.remove(&program.id);
            } else {
                self.selected.insert(program.id.clone());
            }
        }
        action
    }

    /// The programs as cards, as many to a row as fit: the picture and the select box at the
    /// top, the name and two lines of what it is, and whether it is on this PC at the bottom.
    /// Pressing a card selects it, as its box does.
    fn card_grid(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        icon_of: &dyn Fn(&str) -> Option<TextureId>,
        ids: &[String],
        programs: &[Installed],
    ) -> Option<Action> {
        let busy = self.run.is_some();
        let mut action = None;
        let room = ui.available_width();
        let per_row = ((room + CARD_GAP) / (CARD_WIDTH + CARD_GAP))
            .floor()
            .max(1.0);
        let width = ((room - CARD_GAP * (per_row - 1.0)) / per_row).floor();
        for line in ids.chunks(per_row as usize) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = CARD_GAP;
                for id in line {
                    let Some(program) = self.catalog.find(id).cloned() else {
                        continue;
                    };
                    let listed = self
                        .on_pc
                        .as_ref()
                        .and_then(|ids| ids.get(&program.id.to_lowercase()))
                        .cloned();
                    let picture = self
                        .logos
                        .get(&program.id)
                        .map(TextureHandle::id)
                        .or_else(|| listed.as_deref().and_then(icon_of));
                    let here = listed.is_some();
                    let by_us = self.recorded.contains(&program.id);
                    let mut on = self.selected.contains(&program.id);
                    let found = self.found(&program.id, programs);
                    let start = found.as_ref().and_then(|f| f.start.clone());
                    let command = found.as_ref().and_then(|f| f.command.clone());
                    let (rect, response) = ui
                        .allocate_exact_size(egui::vec2(width, CARD_HEIGHT), egui::Sense::click());
                    if !lay_out_now(
                        ui.is_rect_visible(rect),
                        self.drawn.contains(&program.id),
                        &mut self.warm_left,
                    ) {
                        ui.ctx().request_repaint();
                        continue;
                    }
                    self.drawn.insert(program.id.clone());
                    let hovered = response.hovered();
                    let fill = if hovered { t.selected } else { t.card };
                    let edge = if on {
                        egui::Stroke::new(2.0, t.accent)
                    } else {
                        egui::Stroke::new(1.0, t.border)
                    };
                    ui.painter().rect(
                        rect,
                        egui::CornerRadius::same(8),
                        fill,
                        edge,
                        egui::StrokeKind::Inside,
                    );
                    let inner = rect.shrink(CARD_PADDING);
                    let ink = Ink::new(t.text, fill);
                    let quiet = Ink::new(t.secondary, fill);
                    // The picture, or the category's glyph.
                    let spot = egui::Rect::from_min_size(inner.min, egui::vec2(32.0, 32.0));
                    match picture {
                        Some(picture) => {
                            let uv = egui::Rect::from_min_max(
                                egui::pos2(0.0, 0.0),
                                egui::pos2(1.0, 1.0),
                            );
                            ui.painter().image(picture, spot, uv, Color32::WHITE);
                        }
                        None => {
                            let glyph = category_glyph(&program.category);
                            text.paint(ui, spot.min, glyph, Role::IconLarge, ink, None);
                        }
                    }
                    // The box, top right, for a program not on this PC yet.
                    if !here {
                        let corner = egui::Rect::from_min_max(
                            egui::pos2(inner.right() - 24.0, inner.top()),
                            egui::pos2(inner.right(), inner.top() + 28.0),
                        );
                        let mut corner_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(corner)
                                .layout(egui::Layout::right_to_left(egui::Align::Center)),
                        );
                        let name = format!("Select {}", program.name);
                        CheckBox::new(&mut on, "").name(&name).enabled(!busy).show(
                            &mut corner_ui,
                            text,
                            t,
                        );
                    }
                    // The name on one line, what it is on up to two.
                    let mut y = spot.bottom() + 8.0;
                    let ctx = ui.ctx().clone();
                    let (name, _) =
                        text.fit(&ctx, &program.name, Role::BodyStrong, ink, inner.width());
                    y += text
                        .paint(
                            ui,
                            egui::pos2(inner.left(), y),
                            &name,
                            Role::BodyStrong,
                            ink,
                            None,
                        )
                        .y;
                    let about = two_lines(text, &ctx, &program.description, quiet, inner.width());
                    text.paint(
                        ui,
                        egui::pos2(inner.left(), y + 2.0),
                        &about,
                        Role::Caption,
                        quiet,
                        Some(inner.width()),
                    );
                    // At the bottom: Open, or whether it is here when nothing starts it, then
                    // Details and the website.
                    let bottom = egui::Rect::from_min_max(
                        egui::pos2(inner.left(), inner.bottom() - 32.0),
                        inner.max,
                    );
                    let mut bottom_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(bottom)
                            .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    );
                    bottom_ui.spacing_mut().item_spacing.x = 4.0;
                    let pressed = buttons(
                        &mut bottom_ui,
                        text,
                        t,
                        &program,
                        here,
                        start.is_some(),
                        command.as_deref(),
                    );
                    let status = match (here, by_us, start.is_some()) {
                        (false, _, _) | (true, _, true) => "",
                        (true, true, false) => "Installed by FusionPC",
                        (true, false, false) => "Installed",
                    };
                    if !status.is_empty() {
                        let size = text.measure(&ctx, status, Role::Caption, quiet, None);
                        let at = egui::pos2(inner.left(), bottom.center().y - size.y / 2.0);
                        text.paint(ui, at, status, Role::Caption, quiet, None);
                    }
                    if let Some(asked) = self.pressed(pressed, &program, found.as_ref(), &ctx) {
                        action = Some(asked);
                    }
                    if response.clicked() && !here && !busy {
                        on = !on;
                    }
                    let tip = program.description.clone();
                    response.on_hover_text(tip);
                    if here || !on {
                        self.selected.remove(&program.id);
                    } else {
                        self.selected.insert(program.id.clone());
                    }
                }
            });
            ui.add_space(CARD_GAP - row::SPACING);
        }
        action
    }

    /// Starts `start` as the person signed in, in the background; [`Catalog::opened`] tells how it
    /// went on a later frame.
    fn open(&mut self, name: &str, start: &std::path::Path, ctx: &egui::Context) {
        let (send, receive) = std::sync::mpsc::channel();
        let file = start.display().to_string();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(fusionpc_win::open_as_user(&file));
            repaint.request_repaint();
        });
        self.opening.push((name.to_string(), receive));
    }

    /// A start that failed, as a test would have it come back from Windows.
    #[cfg(test)]
    pub(crate) fn failed_open(&mut self, name: &str, why: &str) {
        let (send, receive) = channel();
        let _ = send.send(Err(std::io::Error::other(why.to_string())));
        self.opening.push((name.to_string(), receive));
    }

    /// Whether a dialog is open over the page ([`Catalog::next_message`] waits while one is).
    pub fn set_dialog_open(&mut self, open: bool) {
        self.dialog_open = open;
    }

    /// The next message about a failed Open, only when no dialog is open: failures wait, each in
    /// turn, until the person has closed the one on screen.
    pub(crate) fn next_message(&mut self) -> Option<Action> {
        if self.dialog_open {
            return None;
        }
        self.opened()
    }

    /// When a program Open started has failed, the message saying so; nothing while the starts
    /// are still going or once they started. Every start is kept until it answers, so a second
    /// Open never hides the first one's failure.
    fn opened(&mut self) -> Option<Action> {
        let mut failed = None;
        self.opening.retain(|(name, receive)| {
            // One message a frame: the others are read on later frames.
            if failed.is_some() {
                return true;
            }
            let result = match receive.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => return true,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Err(std::io::Error::other("the start ended without an answer"))
                }
            };
            if let Err(why) = result {
                failed = Some((name.clone(), why));
            }
            false
        });
        let (name, why) = failed?;
        let mut told = Question::new(
            format!("{name} did not open"),
            vec![format!("Windows said: {why}")],
            "",
        );
        told.yes = None;
        Some(Action::Ask(told))
    }

    /// Does what a program's buttons asked: Open starts it, Website opens the maker's page,
    /// Details asks the details question.
    fn pressed(
        &mut self,
        pressed: Pressed,
        program: &Program,
        found: Option<&Found>,
        ctx: &egui::Context,
    ) -> Option<Action> {
        if pressed.open
            && let Some(start) = found.and_then(|f| f.start.as_ref())
        {
            self.open(&program.name, start, ctx);
        }
        if pressed.website {
            let _ = fusionpc_win::shell_open(&program.homepage, "");
        }
        if pressed.details
            && let Some(found) = found
        {
            self.details = Some(program.id.clone());
            return Some(Action::Details(details_question(
                program,
                found,
                self.run.is_some(),
            )));
        }
        None
    }

    /// The one installing now, or what the last run did.
    fn progress(&self, ui: &mut Ui, text: &mut Text, t: &Theme, wrap: f32) {
        let ground = t.window;
        if let (Some((_, count)), Some(name)) = (&self.run, &self.installing) {
            ui.add_space(8.0);
            let at = self.done.len() + 1;
            let said = if self.stop.load(Ordering::Relaxed) {
                format!(
                    "Installing {name} ({at} of {count}). It finishes first; the rest are skipped."
                )
            } else {
                format!("Installing {name} ({at} of {count}). Answer its installer if one appears.")
            };
            text.label(ui, &said, Role::Body, Ink::new(t.text, ground), Some(wrap));
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                ProgressBar::new(None).show(ui, t);
            });
            return;
        }
        if self.run.is_some() || (self.done.is_empty() && self.skipped.is_empty()) {
            return;
        }
        let (headline, problems) = done_lines(&self.done, &self.skipped);
        ui.add_space(8.0);
        if let Some(headline) = headline {
            text.label(
                ui,
                &headline,
                Role::Body,
                Ink::new(t.text, ground),
                Some(wrap),
            );
        }
        for line in problems {
            text.label(
                ui,
                &line,
                Role::Body,
                Ink::new(t.caution, ground),
                Some(wrap),
            );
            crate::apps::copy_admin_command(ui, text, t, &line);
        }
    }
}

/// A catalog card's size, the space between cards, and the room inside each.
const CARD_WIDTH: f32 = 236.0;
const CARD_HEIGHT: f32 = 164.0;
const CARD_GAP: f32 = 8.0;
/// Room above each category's heading, as the WinUI app's group headings had.
const GROUP_GAP: f32 = 24.0;
const CARD_PADDING: f32 = 12.0;

/// `about` cut to what two lines of a card hold, with an ellipsis when cut.
fn two_lines(text: &mut Text, ctx: &egui::Context, about: &str, ink: Ink, width: f32) -> String {
    let (first, cut) = text.fit(ctx, about, Role::Caption, ink, width);
    if !cut {
        return first;
    }
    // The first line ends at a word; the second line takes the rest, fitted.
    let head = first.trim_end_matches('\u{2026}');
    let split = head.rfind(' ').unwrap_or(head.len());
    let (line, rest) = about.split_at(split.min(about.len()));
    let (second, _) = text.fit(ctx, rest.trim_start(), Role::Caption, ink, width);
    format!("{line}\n{second}")
}

/// Remembers Cards or List in the settings both apps share, reading the file again first so
/// nothing else in it is lost.
/// Which of a program's buttons was pressed this frame.
#[derive(Clone, Copy, Debug, Default)]
struct Pressed {
    open: bool,
    details: bool,
    website: bool,
}

/// The website glyph: the link, as the WinUI app had it.
const WEBSITE: &str = "\u{E71B}";
/// The details glyph.
const DETAILS: &str = "\u{E946}";

/// A program's buttons, laid out from the right: the website, Details when it is on this PC,
/// and Open when something starts it; for a command-line tool (`command`), Copy command instead,
/// since started from here it would only flash a console window.
fn buttons(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    program: &Program,
    here: bool,
    starts: bool,
    command: Option<&str>,
) -> Pressed {
    let mut pressed = Pressed::default();
    let website = format!("{} website", program.name);
    pressed.website = Button::new(&website)
        .glyph(WEBSITE)
        .show(ui, text, t)
        .clicked();
    if here {
        let details = format!("{} details", program.name);
        pressed.details = Button::new(&details)
            .glyph(DETAILS)
            .show(ui, text, t)
            .clicked();
        if let Some(command) = command {
            let said = format!("Copy the command {command}");
            let copy = Button::new("Copy command").spoken(&said).show(ui, text, t);
            let tip = format!(
                "A command-line tool: in a terminal (Windows Terminal or PowerShell), type \
                 {command}. Copy command puts it on the clipboard."
            );
            crate::widgets::Tooltip::new(&tip).show(ui, &copy, text, t);
            if copy.clicked() {
                ui.ctx().copy_text(command.to_string());
            }
        } else if starts {
            let said = format!("Open {}", program.name);
            pressed.open = Button::new("Open")
                .spoken(&said)
                .show(ui, text, t)
                .clicked();
        }
    }
    pressed
}

/// A program's details: what the installed list says, where it lives and how it starts, with
/// Install again (when nothing else is installing) and Open folder.
fn details_question(program: &Program, found: &Found, busy: bool) -> Question {
    let mut lines = vec![program.description.clone()];
    for (label, value) in &found.facts {
        lines.push(format!("{label}: {value}"));
    }
    lines.push(format!(
        "Folder: {}",
        found.folder.as_ref().map_or_else(
            || "not given by the program".to_string(),
            |f| f.display().to_string()
        )
    ));
    lines.push(match (&found.command, &found.start) {
        (Some(command), _) => format!(
            "A command-line tool: type {command} in a terminal (Windows Terminal or PowerShell)."
        ),
        (None, Some(start)) => format!("Starts from: {}", start.display()),
        (None, None) => "Starts from: no Start menu shortcut found".to_string(),
    });
    lines.push(format!("WinGet id: {}", program.id));
    lines.push(format!("Website: {}", program.homepage));
    if let Some(record) = &found.record {
        lines.push(record.clone());
    }
    let mut question = Question::new(program.name.clone(), lines, "Install again");
    question.notes = vec![
        "Windows lists it but it does not run? Install again puts the program back over what is there.".to_string(),
    ];
    if busy {
        question.yes = None;
        question.notes =
            vec!["Install again can start when the installs running now finish.".to_string()];
    }
    if found.folder.is_some() {
        question.also = Some("Open folder".to_string());
    }
    question
}

fn save_cards(cards: bool) {
    let Some(path) = fusionpc_core::appsettings::default_path() else {
        return;
    };
    let mut settings = fusionpc_core::appsettings::load(&path);
    settings.install_cards = Some(cards);
    let _ = fusionpc_core::appsettings::save(&path, &settings);
}

/// The ids FusionPC's record says it installed.
fn recorded() -> BTreeSet<String> {
    fusionpc_core::installed::default_path(&fusionpc_core::scan::system_env)
        .and_then(|p| fusionpc_core::installed::load(&p).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.id)
        .collect()
}

fn is_on(on_pc: Option<&BTreeMap<String, String>>, id: &str) -> bool {
    on_pc.is_some_and(|ids| ids.contains_key(&id.to_lowercase()))
}

/// A set's programs that are not on this PC yet: what picking the set selects.
fn missing(set: &install::Set, on_pc: Option<&BTreeMap<String, String>>) -> BTreeSet<String> {
    set.programs
        .iter()
        .filter(|id| !is_on(on_pc, id))
        .cloned()
        .collect()
}

/// The selected programs in catalog order, so a run installs in a steady order.
fn chosen<'a>(catalog: &'a Programs, selected: &BTreeSet<String>) -> Vec<&'a Program> {
    catalog
        .programs
        .iter()
        .filter(|p| selected.contains(&p.id))
        .collect()
}

/// The programs that match the search, the category (0 for all) and the set, in catalog order.
fn shown<'a>(
    catalog: &'a Programs,
    search: &str,
    category: usize,
    pick: Option<usize>,
) -> Vec<&'a Program> {
    let category = category
        .checked_sub(1)
        .and_then(|i| catalog.categories.get(i))
        .map(|c| c.id.as_str());
    let set = pick.and_then(|i| catalog.sets.get(i));
    catalog
        .search(search)
        .into_iter()
        .filter(|p| category.is_none_or(|c| p.category == c))
        .filter(|p| set.is_none_or(|s| s.programs.contains(&p.id)))
        .collect()
}

/// The line over a set's programs: how many are selected and how many are already here.
fn pick_line(
    catalog: &Programs,
    pick: Option<usize>,
    selected: &BTreeSet<String>,
    on_pc: Option<&BTreeMap<String, String>>,
) -> Option<String> {
    let set = pick.and_then(|i| catalog.sets.get(i))?;
    let here = set.programs.iter().filter(|id| is_on(on_pc, id)).count();
    let picked = set
        .programs
        .iter()
        .filter(|id| selected.contains(*id))
        .count();
    let mut line = format!(
        "{}: {} to install",
        set.name,
        plural(picked, "program", "programs")
    );
    if here > 0 {
        line.push_str(&format!(", {here} already on this PC"));
    }
    line.push('.');
    Some(line)
}

fn question(programs: &[&Program]) -> Question {
    let title = match programs {
        [one] => format!("Install {}?", one.name),
        all => format!("Install {}?", plural(all.len(), "program", "programs")),
    };
    let mut lines = vec![
        "Each one installs through WinGet from its maker\u{2019}s own package, one after another:"
            .to_string(),
    ];
    for p in programs {
        let how = install::describe(&p.id).unwrap_or_default();
        lines.push(format!("{}: {how}.", p.name));
    }
    let mut question = Question::new(title, lines, "Install");
    question.notes = vec![
        "Some programs show their own installer or ask for administrator rights; answer those as they come.".to_string(),
        "What each install adds is recorded, so it can be removed completely later.".to_string(),
    ];
    question
}

/// What a finished run says: a headline for what installed, then a line for each that did not,
/// each record that could not be saved, and what Stop skipped.
fn done_lines(done: &[Done], skipped: &[String]) -> (Option<String>, Vec<String>) {
    let worked: Vec<&str> = done
        .iter()
        .filter(|(_, r, _)| r.is_ok())
        .map(|(n, _, _)| n.as_str())
        .collect();
    let headline = match worked.as_slice() {
        [] => None,
        [one] => Some(format!("Installed {one}.")),
        all => Some(format!(
            "Installed {}.",
            plural(all.len(), "program", "programs")
        )),
    };
    let mut problems = Vec::new();
    for (name, result, note) in done {
        if let Err(why) = result {
            problems.push(format!("{name} was not installed: {why}"));
        }
        if let Some(note) = note {
            problems.push(format!("{name}: {note}"));
        }
    }
    if !skipped.is_empty() {
        let names: Vec<&str> = skipped.iter().map(String::as_str).collect();
        problems.push(format!("Stopped before {}.", and_list(&names)));
    }
    (headline, problems)
}

/// "7-Zip", "7-Zip and VLC", "7-Zip, VLC and Firefox".
fn and_list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The glyph that stands for a category, for a program with no logo that is not on this PC.
fn category_glyph(category: &str) -> &'static str {
    match category {
        "browsers" => "\u{E774}",
        "communication" => "\u{E8BD}",
        "media" => "\u{E8D6}",
        "documents" => "\u{E8A5}",
        "utilities" => "\u{E90F}",
        "security" => "\u{E72E}",
        "antivirus" => "\u{E83D}",
        "games" => "\u{E7FC}",
        "cloud" => "\u{E753}",
        "development" => "\u{E943}",
        "runtimes" => "\u{E9F5}",
        _ => "\u{E71D}",
    }
}

/// `rgba` (`width` × `height`, straight alpha) made `side` pixels square by averaging the
/// pixels under each new one, weighted by their alpha so clear pixels do not darken the edges.
/// `None` for a picture whose bytes do not match its size.
fn shrink(width: u32, height: u32, rgba: &[u8], side: usize) -> Option<ColorImage> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || side == 0 || rgba.len() != w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }
    let mut pixels = Vec::with_capacity(side * side);
    for y in 0..side {
        let (y0, y1) = (
            y * h / side,
            ((y + 1) * h).div_ceil(side).max(y * h / side + 1),
        );
        for x in 0..side {
            let (x0, x1) = (
                x * w / side,
                ((x + 1) * w).div_ceil(side).max(x * w / side + 1),
            );
            let mut sum = [0u64; 4];
            for sy in y0..y1.min(h) {
                for sx in x0..x1.min(w) {
                    let at = (sy * w + sx) * 4;
                    let Some(p) = rgba.get(at..at + 4) else {
                        continue;
                    };
                    let a = u64::from(p[3]);
                    sum[0] += u64::from(p[0]) * a;
                    sum[1] += u64::from(p[1]) * a;
                    sum[2] += u64::from(p[2]) * a;
                    sum[3] += a;
                }
            }
            let count = ((y1.min(h) - y0) * (x1.min(w) - x0)).max(1) as u64;
            // The average of the logo's pixels, not a colour of the design.
            #[allow(clippy::disallowed_methods)]
            let pixel = if sum[3] == 0 {
                Color32::TRANSPARENT
            } else {
                let c = |v: u64| u8::try_from(v / sum[3]).unwrap_or(255);
                let a = u8::try_from(sum[3] / count).unwrap_or(255);
                Color32::from_rgba_unmultiplied(c(sum[0]), c(sum[1]), c(sum[2]), a)
            };
            pixels.push(pixel);
        }
    }
    Some(ColorImage::new([side, side], pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recheck_reads_the_windows_apps_again_so_a_new_one_gets_open() {
        let ctx = egui::Context::default();
        let mut page = Catalog {
            has_winget: true,
            on_pc: Some(Default::default()),
            read: true,
            ..Catalog::default()
        };
        // Already answered and read: nothing is asked again until something changes.
        page.ask_if_due(&ctx);
        assert!(page.asking.is_none() && page.reading.is_none());
        // Slack installed elsewhere: WinGet is asked, and the apps are read again.
        page.recheck();
        page.ask_if_due(&ctx);
        assert!(page.asking.is_some(), "WinGet asked again");
        assert!(page.reading.is_some(), "apps and shortcuts read again");

        // A recheck while an older read is still out asks WinGet at once, and reads again
        // once the older read lands.
        let (send, older) = channel();
        let mut page = Catalog {
            has_winget: true,
            on_pc: Some(Default::default()),
            read: true,
            reading: Some(older),
            ..Catalog::default()
        };
        page.recheck();
        page.ask_if_due(&ctx);
        assert!(page.asking.is_some(), "WinGet not held back by the read");
        assert!(page.reread && !page.recheck);
        send.send(Default::default()).expect("sent");
        page.take_in(&ctx);
        assert!(page.reading.is_some() && !page.reread, "read again");

        // A read that ends without an answer still lets the waiting read start.
        let (send, lost) = channel::<Starters>();
        page.reading = Some(lost);
        page.reread = true;
        drop(send);
        page.take_in(&ctx);
        assert!(page.reading.is_some() && !page.reread);
    }

    #[test]
    fn a_failed_read_of_the_windows_apps_keeps_the_last_list() {
        let ctx = egui::Context::default();
        let slack = launch::WindowsApp {
            name: "Slack".into(),
            start: "com.squirrel.slack.slack_8yrtsj140pw4g!Slack".into(),
        };
        let (send, receive) = channel::<Starters>();
        let mut page = Catalog {
            apps: vec![slack.clone()],
            reading: Some(receive),
            ..Catalog::default()
        };
        send.send((Vec::new(), Vec::new(), None)).expect("sent");
        page.take_in(&ctx);
        assert_eq!(
            page.apps,
            vec![slack],
            "Open kept when Windows could not list its apps"
        );

        let (send, receive) = channel::<Starters>();
        page.reading = Some(receive);
        send.send((Vec::new(), Vec::new(), Some(Vec::new())))
            .expect("sent");
        page.take_in(&ctx);
        assert!(page.apps.is_empty(), "an app removed is gone from the list");
    }

    #[test]
    fn a_failed_open_is_told_when_it_arrives_and_a_started_one_is_not() {
        let mut page = Catalog::default();
        let (send, receive) = std::sync::mpsc::channel();
        page.opening.push(("Slack".into(), receive));
        assert!(page.opened().is_none(), "still starting");
        send.send(Err(std::io::Error::other("access denied")))
            .expect("sent");
        let Some(Action::Ask(told)) = page.opened() else {
            panic!("a failed start is told");
        };
        assert_eq!(told.title, "Slack did not open");
        assert!(told.lines[0].contains("access denied"));
        assert!(page.opening.is_empty() && page.opened().is_none());
        let (send, receive) = std::sync::mpsc::channel();
        page.opening.push(("Slack".into(), receive));
        send.send(Ok(())).expect("sent");
        assert!(page.opened().is_none(), "a start that worked says nothing");
        assert!(page.opening.is_empty());
    }

    #[test]
    fn a_second_open_never_hides_the_first_ones_failure() {
        let mut page = Catalog::default();
        let (first, first_answer) = std::sync::mpsc::channel();
        let (second, second_answer) = std::sync::mpsc::channel();
        page.opening.push(("Slack".into(), first_answer));
        page.opening.push(("Zoom".into(), second_answer));
        first.send(Err(std::io::Error::other("one"))).expect("sent");
        second
            .send(Err(std::io::Error::other("two")))
            .expect("sent");
        let titles: Vec<String> = std::iter::from_fn(|| match page.opened() {
            Some(Action::Ask(told)) => Some(told.title),
            _ => None,
        })
        .collect();
        assert_eq!(titles, vec!["Slack did not open", "Zoom did not open"]);
        assert!(page.opening.is_empty());
    }

    #[test]
    fn a_failed_open_waits_while_a_dialog_is_open() {
        let mut page = Catalog::default();
        let (first, first_answer) = std::sync::mpsc::channel();
        let (second, second_answer) = std::sync::mpsc::channel();
        page.opening.push(("Slack".into(), first_answer));
        page.opening.push(("Zoom".into(), second_answer));
        first.send(Err(std::io::Error::other("one"))).expect("sent");
        second
            .send(Err(std::io::Error::other("two")))
            .expect("sent");
        let title = |page: &mut Catalog| match page.next_message() {
            Some(Action::Ask(told)) => Some(told.title),
            _ => None,
        };
        assert_eq!(title(&mut page).as_deref(), Some("Slack did not open"));
        // Slack's message is on screen: Zoom's waits however many frames pass.
        page.set_dialog_open(true);
        for _ in 0..3 {
            assert_eq!(title(&mut page), None);
        }
        assert_eq!(page.opening.len(), 1, "Zoom's answer is still kept");
        page.set_dialog_open(false);
        assert_eq!(title(&mut page).as_deref(), Some("Zoom did not open"));
    }

    #[test]
    fn cards_out_of_view_are_laid_out_a_few_a_frame_and_then_always() {
        let mut left = 2;
        // In view, or laid out before: always, and the allowance is kept.
        assert!(lay_out_now(true, false, &mut left));
        assert!(lay_out_now(false, true, &mut left));
        assert_eq!(left, 2);
        // Out of view and new: while the allowance lasts.
        assert!(lay_out_now(false, false, &mut left));
        assert!(lay_out_now(false, false, &mut left));
        assert!(!lay_out_now(false, false, &mut left));
        assert_eq!(left, 0);
        assert!(lay_out_now(true, false, &mut left));
    }

    fn on(ids: &[&str]) -> BTreeMap<String, String> {
        ids.iter()
            .map(|id| (id.to_lowercase(), (*id).to_string()))
            .collect()
    }

    #[test]
    fn every_program_sits_under_a_category_heading() {
        let catalog = install::catalog();
        for program in &catalog.programs {
            assert!(
                catalog.categories.iter().any(|c| c.id == program.category),
                "{} has category {}, which has no heading",
                program.id,
                program.category
            );
        }
    }

    #[test]
    fn details_say_where_it_lives_and_offer_install_again_and_its_folder() {
        let program = install::catalog()
            .find("7zip.7zip")
            .cloned()
            .expect("7-Zip is in the catalog");
        let found = Found {
            start: Some(PathBuf::from(r"C:\Start\7-Zip File Manager.lnk")),
            folder: Some(PathBuf::from(r"C:\Program Files\7-Zip")),
            facts: vec![("Version", "26.05".to_string())],
            record: None,
            command: None,
        };
        let q = details_question(&program, &found, false);
        assert_eq!(q.title, "7-Zip");
        assert_eq!(q.yes.as_deref(), Some("Install again"));
        assert_eq!(q.also.as_deref(), Some("Open folder"));
        for line in [
            "Version: 26.05",
            r"Folder: C:\Program Files\7-Zip",
            r"Starts from: C:\Start\7-Zip File Manager.lnk",
            "WinGet id: 7zip.7zip",
            &format!("Website: {}", program.homepage),
        ] {
            assert!(
                q.lines.iter().any(|l| l == line),
                "{line} missing: {:?}",
                q.lines
            );
        }
        // A command-line tool says how to run it instead of where it starts from.
        let tool = Found {
            start: Some(PathBuf::from(r"C:\Tools\uv\uv.exe")),
            command: Some("uv".into()),
            ..Found::default()
        };
        let q = details_question(&program, &tool, false);
        assert!(
            q.lines.iter().any(|l| l
                == "A command-line tool: type uv in a terminal (Windows Terminal or PowerShell)."),
            "{:?}",
            q.lines
        );
        assert!(!q.lines.iter().any(|l| l.starts_with("Starts from")));
        // While installs run, nothing installs again; without a folder there is none to open.
        let q = details_question(&program, &Found::default(), true);
        assert_eq!(q.yes, None);
        assert_eq!(q.also, None);
        assert!(
            q.lines
                .iter()
                .any(|l| l == "Starts from: no Start menu shortcut found")
        );
    }

    #[test]
    fn a_set_selects_what_is_not_here_and_the_list_narrows_to_it() {
        let catalog = install::catalog();
        let index = catalog
            .sets
            .iter()
            .position(|s| s.id == "fresh-pc")
            .expect("the Fresh PC set");
        let set = &catalog.sets[index];
        let first = set.programs[0].clone();
        let here = on(&[&first]);
        let selected = missing(set, Some(&here));
        assert!(!selected.contains(&first), "already on this PC");
        assert_eq!(selected.len(), set.programs.len() - 1);
        let listed = shown(&catalog, "", 0, Some(index));
        assert_eq!(listed.len(), set.programs.len());
        let line = pick_line(&catalog, Some(index), &selected, Some(&here)).expect("a line");
        assert!(line.ends_with(", 1 already on this PC."), "{line}");
        assert_eq!(pick_line(&catalog, None, &selected, None), None);
    }

    #[test]
    fn the_list_narrows_by_search_and_category() {
        let catalog = install::catalog();
        let browsers = catalog
            .categories
            .iter()
            .position(|c| c.id == "browsers")
            .expect("a Browsers category")
            + 1;
        let all = shown(&catalog, "", 0, None);
        assert_eq!(all.len(), catalog.programs.len());
        let only = shown(&catalog, "", browsers, None);
        assert!(!only.is_empty() && only.iter().all(|p| p.category == "browsers"));
        assert!(
            shown(&catalog, "firefox", browsers, None)
                .iter()
                .any(|p| p.id == "Mozilla.Firefox")
        );
        assert!(shown(&catalog, "firefox", browsers + 1, None).is_empty());
        assert_eq!(
            shown(&catalog, "", 999, None).len(),
            all.len(),
            "unknown: all"
        );
    }

    #[test]
    fn the_question_names_what_winget_does_for_each() {
        let catalog = install::catalog();
        let firefox = catalog.find("Mozilla.Firefox").expect("Firefox");
        let one = question(&[firefox]);
        assert_eq!(one.title, format!("Install {}?", firefox.name));
        assert!(
            one.lines
                .iter()
                .any(|l| l.contains("Mozilla.Firefox from the winget source"))
        );
        assert!(!one.notes.is_empty() && one.ready());
        let vlc = catalog.find("VideoLAN.VLC").expect("VLC");
        assert_eq!(question(&[firefox, vlc]).title, "Install 2 programs?");
    }

    #[test]
    fn a_finished_run_says_what_installed_what_did_not_and_what_was_skipped() {
        let done = vec![
            ("7-Zip".to_string(), Ok(()), None),
            ("VLC".to_string(), Err("cancelled".to_string()), None),
            (
                "Firefox".to_string(),
                Ok(()),
                Some("not recorded".to_string()),
            ),
        ];
        let skipped = vec!["Steam".to_string(), "Zoom".to_string()];
        let (headline, problems) = done_lines(&done, &skipped);
        assert_eq!(headline.as_deref(), Some("Installed 2 programs."));
        assert_eq!(
            problems,
            [
                "VLC was not installed: cancelled",
                "Firefox: not recorded",
                "Stopped before Steam and Zoom."
            ]
        );
        let (headline, problems) = done_lines(&done[..1], &[]);
        assert_eq!(headline.as_deref(), Some("Installed 7-Zip."));
        assert!(problems.is_empty());
    }

    #[test]
    fn a_logo_shrinks_by_averaging_and_clear_pixels_do_not_darken_it() {
        // Two by two: one opaque red pixel, three clear black ones.
        let rgba = [255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let image = shrink(2, 2, &rgba, 1).expect("an image");
        let pixel = image.pixels()[0];
        let back = pixel.to_srgba_unmultiplied();
        assert_eq!(back[0], 255, "red stays red: {back:?}");
        assert!((60..=68).contains(&back[3]), "a quarter covered: {back:?}");
        assert!(shrink(2, 2, &rgba[..8], 1).is_none(), "too few bytes");
        assert!(shrink(0, 0, &[], 1).is_none());
        // Every bundled logo decodes and shrinks.
        for p in install::catalog().programs {
            if let Some(png) = crate::logos::of(&p.id) {
                let (w, h, rgba) = crate::decode_png(png).expect(&p.id);
                assert!(shrink(w, h, &rgba, LOGO).is_some(), "{}", p.id);
            }
        }
    }
}
