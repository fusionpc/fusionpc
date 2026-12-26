//! Applications: the Catalog, Windows features, Updates and Installed tabs, in that order.
//! Installed lists the programs Windows has as installed and the Windows apps (`crate::winapps`)
//! in one table, read in the background when the page first opens: the names arrive at once and
//! each icon follows. The table has Name, Publisher, Size, Installed and Last used; a heading
//! sorts by its column, a search box filters as you type, and Show picks programs, Windows apps or
//! both. A program's Uninstall asks first (the one question dialog), then starts its own
//! uninstaller and waits for it to end; FusionPC never removes a program itself. A Windows app's
//! Remove removes it for this account. One line above the table says what is running or how the
//! last one ended.
//!
//! Updates asks WinGet which programs have a newer version, the first time the tab opens, and
//! shows them as a table (Name, Installed, Available, Source) with a box per program and one
//! over them that selects all; Update asks first, naming each program, then they update one after
//! another through WinGet (FusionPC never downloads an installer itself), with a result for each;
//! Stop lets the one updating finish and skips the rest. Update all selects every update but the
//! Microsoft Store's (the Store updates its apps itself) and asks the same way.
//!
//! Catalog and Windows features are their own modules (`crate::catalog`, `crate::features`).

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Instant, SystemTime};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Ui};
use fusionpc_core::apps::App;
use fusionpc_core::dates::{Date, ago};
use fusionpc_core::describe::human;
use fusionpc_core::describe::plural;
use fusionpc_core::leftover::Found;
use fusionpc_core::registry::SystemRegistry;
use fusionpc_core::scan::system_env;
use fusionpc_core::uninstall::{self, Ended, Program};
use fusionpc_core::updater::{self, Update};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::table::{self, Column, Line, Sorted, known_first};
use crate::widgets::{Button, DropDown, ProgressBar, Question, Table, Tabs, TextField};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`AppsPage::uninstall`].
    Ask(Question),
    /// Ask this question; a yes goes back through [`AppsPage::update`].
    AskUpdate(Question),
    /// Ask this question; a yes goes back through [`AppsPage::install`].
    AskInstall(Question),
    /// A Catalog program's details; the answer goes back through [`AppsPage::details_answered`].
    Details(Question),
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
    /// The leftover review; a yes goes back through [`AppsPage::remove_leftovers`].
    AskLeftovers(Question),
    /// Open About, where FusionPC's own update is.
    OpenAbout,
}

/// Whether the Updates tab, drawn in egui pass `now`, was not drawn in the pass before (`last`):
/// the person has just come to it.
fn came_back(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|last| now > last.saturating_add(1))
}

/// What an update run says as it goes.
enum Run {
    Started(String),
    Done(String, Result<(), String>),
    Finished,
}

enum Arrived {
    Programs(Vec<Program>),
    /// A program's icon: its key, then the picture.
    Icon(String, u32, u32, Vec<u8>),
    /// A program's uninstall ended: its name, how, and what it left (looked for only once it
    /// was removed).
    Uninstalled(Program, Result<Ended, String>, Option<Found>),
}

/// The tabs, in the order the WinUI app had them: the Catalog first.
const TABS: [(&str, &str); 4] = [
    ("\u{E719}", "Catalog"),
    ("\u{E74C}", "Windows features"),
    ("\u{E777}", "Updates"),
    ("\u{E71D}", "Installed"),
];
/// Each tab's place in [`TABS`].
pub const CATALOG: usize = 0;
pub const FEATURES: usize = 1;
pub const UPDATES: usize = 2;
pub const INSTALLED: usize = 3;

/// The key the stand-in icon is kept under; no registry key looks like it.
const GENERIC: &str = "*generic*";

/// The Installed table's columns after the name; the Windows apps under it share them.
pub const COLUMNS: [Column; 4] = [
    Column::new("Publisher", 170.0),
    Column::new("Size", 90.0).descending(),
    Column::new("Installed", 100.0).descending(),
    Column::new("Last used", 110.0).descending(),
];
/// Each column's place in the sort, the name being 0.
const BY_NAME: usize = 0;
const BY_PUBLISHER: usize = 1;
const BY_SIZE: usize = 2;
const BY_INSTALLED: usize = 3;

/// The Updates table's columns after the name.
const UPDATE_COLUMNS: [Column; 3] = [
    Column::new("Installed", 120.0),
    Column::new("Available", 120.0),
    Column::new("Source", 80.0),
];

/// The Installed table, programs and Windows apps in one card.
fn installed_table() -> Table<'static> {
    Table::new("installed", &COLUMNS).picture()
}

/// What the Installed table shows, in the Show drop-down's order.
const SHOW: [&str; 3] = ["Programs and Windows apps", "Programs", "Windows apps"];
const SHOW_PROGRAMS: usize = 1;
const SHOW_APPS: usize = 2;

#[derive(Default)]
pub struct AppsPage {
    tab: usize,
    /// The person asked for updates on the Updates tab (opened it, or pressed Check again): the
    /// shell asks FusionPC's own release feed too. Taken by [`AppsPage::take_asked_updates`].
    asked_updates: bool,
    /// The egui pass in which the Updates tab was last drawn, to tell a return to it from staying.
    updates_seen: Option<u64>,
    /// FusionPC's own newer version, in a sentence, shown at the top of the Updates tab.
    own_update: Option<String>,
    programs: Option<Vec<Program>>,
    /// Whether Last used has little to go on: Windows records no app starts for this person and
    /// FusionPC is not administrator, so the records that still work are closed. Read once.
    untracked: Option<bool>,
    icons: HashMap<String, TextureHandle>,
    reading: Option<Receiver<Arrived>>,
    search: String,
    /// Which lines the Installed table shows, a place in [`SHOW`].
    show: usize,
    /// The Installed table's order; `None` is the usual one, what was installed last first.
    sorted: Option<Sorted>,
    /// The program asked about, then being uninstalled.
    asked: Option<Program>,
    removing: Option<(String, Receiver<Arrived>)>,
    note: Option<Result<String, String>>,
    /// The leftover review waiting to be asked, then what its boxes stand for.
    review: Option<Question>,
    review_items: Vec<crate::leftovers::Item>,
    /// Removing the leftovers chosen, then what each removal said.
    clearing: Option<Receiver<Vec<Result<String, String>>>>,
    cleared: Vec<Result<String, String>>,
    /// What WinGet said has a newer version; `None` while it is asked.
    updates: Option<Result<Vec<Update>, String>>,
    /// WinGet's newest answer, for the Overview, whose Ignite offers the same updates. Taken by
    /// [`AppsPage::take_fresh_updates`], with when it was asked.
    fresh_updates: Option<(Instant, Result<Vec<Update>, String>)>,
    asking: Option<Receiver<Result<Vec<Update>, String>>>,
    /// When the question `asking` waits on was asked.
    asked_at: Option<Instant>,
    /// Repair WinGet, offered when WinGet did not answer.
    winget_fix: crate::wingetfix::WingetFix,
    picked: BTreeSet<String>,
    /// An update run: what it says, how many it has, the one updating now, what each did.
    run: Option<(Receiver<Run>, usize)>,
    stop: Arc<AtomicBool>,
    updating: Option<String>,
    done: Vec<(String, Result<(), String>)>,
    /// How many the last run was asked to update, so a stopped run says what it never tried.
    planned: usize,
    catalog: crate::catalog::Catalog,
    /// A dialog is open over the window: the leftover review waits for it to close.
    dialog_open: bool,
    features: crate::features::FeaturesTab,
    /// The Windows apps, in the Installed table with the programs.
    winapps: crate::winapps::WinApps,
}

impl AppsPage {
    /// Whether a dialog is open over the window, so Catalog holds back messages that would
    /// replace it.
    pub fn set_dialog_open(&mut self, open: bool) {
        self.dialog_open = open;
        self.hold_catalog();
    }

    /// Catalog holds its messages while a dialog is open and while the leftover review waits to
    /// be asked, so neither takes the other's place.
    fn hold_catalog(&mut self) {
        self.catalog
            .set_dialog_open(self.dialog_open || self.review.is_some());
    }

    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        if self.removing.is_some() {
            return Some("uninstalling a program");
        }
        if self.clearing.is_some() {
            return Some("removing what a program left behind");
        }
        if self.run.is_some() {
            return Some("updating apps");
        }
        self.catalog
            .running_now()
            .or_else(|| self.winapps.running_now())
            .or_else(|| self.features.running_now())
    }

    /// The installed programs, once read; none before.
    pub fn programs(&self) -> &[Program] {
        self.programs.as_deref().unwrap_or_default()
    }

    fn read(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut programs = uninstall::list(&SystemRegistry, &system_env);
            let usage = uninstall::usage(&SystemRegistry, &system_env);
            uninstall::annotate_last_used(&mut programs, &usage);
            let _ = send.send(Arrived::Programs(programs.clone()));
            ctx.request_repaint();
            // Windows' own program icon stands in for those that have none.
            if let Ok(icon) = fusionpc_win::icon::generic_program_icon() {
                let _ = send.send(Arrived::Icon(
                    GENERIC.to_string(),
                    icon.width,
                    icon.height,
                    icon.rgba,
                ));
            }
            let registered = uninstall::display_icons(&SystemRegistry, &system_env);
            for program in &programs {
                let Some(path) = uninstall::icon_source(program, &registered) else {
                    continue;
                };
                if let Ok(icon) = fusionpc_win::icon::file_icon(&path) {
                    let _ = send.send(Arrived::Icon(
                        program.key.clone(),
                        icon.width,
                        icon.height,
                        icon.rgba,
                    ));
                    ctx.request_repaint();
                }
            }
        });
        self.reading = Some(receive);
    }

    fn ask_updates(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(updater::list().map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
        self.updates = None;
        self.asking = Some(receive);
        self.asked_at = Some(Instant::now());
    }

    /// Whether the person asked for updates since the last call: FusionPC's own feed is asked
    /// then, on their say, even with the daily check off.
    pub fn take_asked_updates(&mut self) -> bool {
        std::mem::take(&mut self.asked_updates)
    }

    /// FusionPC's own newer version, in a sentence, or `None` when there is none.
    pub fn set_own_update(&mut self, notice: Option<String>) {
        self.own_update = notice;
    }

    /// Shows tab `index` (0 Installed, 1 Updates, 2 Catalog, 3 Windows features).
    pub fn open_tab(&mut self, index: usize) {
        self.tab = index.min(TABS.len() - 1);
    }

    /// Installs what is selected on the Catalog tab, after the person said yes.
    pub fn install(&mut self, ctx: &egui::Context) {
        if self.run.is_none() {
            self.catalog.install(ctx);
        }
    }

    /// What the person chose in a Catalog program's details.
    pub fn details_answered(&mut self, ctx: &egui::Context, answer: crate::widgets::Answer) {
        // WinGet does one thing at a time: no install again while updates run.
        let answer = match answer {
            crate::widgets::Answer::Yes if self.run.is_some() => crate::widgets::Answer::Cancel,
            other => other,
        };
        self.catalog.details_answered(ctx, answer);
    }

    /// Updates what is selected, one after another, after the person said yes.
    pub fn update(&mut self, ctx: &egui::Context) {
        if self.run.is_some() || self.catalog.busy() {
            return;
        }
        let chosen: Vec<Update> = match &self.updates {
            Some(Ok(list)) => list
                .iter()
                .filter(|u| self.picked.contains(&u.id))
                .cloned()
                .collect(),
            _ => return,
        };
        if chosen.is_empty() {
            return;
        }
        let (send, receive) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        let ctx = ctx.clone();
        let count = chosen.len();
        std::thread::spawn(move || {
            for update in chosen {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let _ = send.send(Run::Started(update.name.clone()));
                ctx.request_repaint();
                let result = updater::upgrade_reviewed(&update).map_err(|e| e.to_string());
                let _ = send.send(Run::Done(update.name, result));
                ctx.request_repaint();
            }
            let _ = send.send(Run::Finished);
            ctx.request_repaint();
        });
        self.done.clear();
        self.planned = count;
        self.run = Some((receive, count));
    }

    /// Whether the last run's results show: once it is over, also when it was stopped before
    /// any program was tried.
    fn shows_results(&self) -> bool {
        self.run.is_none() && (!self.done.is_empty() || self.planned > 0)
    }

    /// WinGet's answer that arrived since the last call, once, so the Overview offers what the
    /// Updates tab shows (an update made outside FusionPC drops out of both after Check again).
    /// Comes with when it was asked, so an older answer never replaces a newer reading.
    pub fn take_fresh_updates(&mut self) -> Option<(Instant, Result<Vec<Update>, String>)> {
        self.fresh_updates.take()
    }

    /// Takes in WinGet's answer, if it came: every frame, so it reaches the Overview even when
    /// the person left the Applications page before WinGet answered.
    pub fn take_in_answer(&mut self) {
        if let Some(asking) = &self.asking
            && let Ok(answer) = asking.try_recv()
        {
            // What is no longer offered cannot stay selected.
            if let Ok(list) = &answer {
                self.picked.retain(|id| list.iter().any(|u| &u.id == id));
            }
            let asked = self.asked_at.take().unwrap_or_else(Instant::now);
            self.fresh_updates = Some((asked, answer.clone()));
            self.updates = Some(answer);
            self.asking = None;
        }
    }

    fn take_in_updates(&mut self, ctx: &egui::Context) {
        self.take_in_answer();
        let mut finished = false;
        if let Some((run, _)) = &self.run {
            while let Ok(said) = run.try_recv() {
                match said {
                    Run::Started(name) => self.updating = Some(name),
                    Run::Done(name, result) => self.done.push((name, result)),
                    Run::Finished => finished = true,
                }
            }
        }
        if finished {
            self.run = None;
            self.updating = None;
            self.picked.clear();
            self.ask_updates(ctx);
            // Versions changed: the Installed tab reads again too.
            self.read(ctx);
        }
    }

    /// Forgets the program or Windows app asked about, after the person said no.
    pub fn uninstall_cancelled(&mut self) {
        self.asked = None;
        self.winapps.forget_asked();
    }

    /// Starts the uninstaller of the program asked about, after the person said yes.
    pub fn uninstall(&mut self, ctx: &egui::Context) {
        // A Windows app asked about is removed for this account instead.
        if self.winapps.has_asked() {
            self.asked = None;
            self.note = None;
            self.cleared.clear();
            self.winapps.remove(ctx);
            return;
        }
        let Some(program) = self.asked.take() else {
            return;
        };
        if self.removing.is_some() {
            return;
        }
        let (send, receive) = channel();
        let name = program.name.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = uninstall::start(&program).map(|launched| {
                uninstall::wait(
                    &program,
                    launched.as_ref(),
                    &std::sync::atomic::AtomicBool::new(false),
                )
            });
            let found = matches!(result, Ok(Ended::Removed)).then(|| {
                // Uninstallers drop their registry entry before the last files go.
                std::thread::sleep(std::time::Duration::from_secs(2));
                fusionpc_core::leftover::find(&program)
            });
            let _ = send.send(Arrived::Uninstalled(program, result, found));
            ctx.request_repaint();
        });
        self.note = None;
        self.cleared.clear();
        self.winapps.clear_note();
        self.removing = Some((name, receive));
    }

    fn take_in(&mut self, ctx: &egui::Context) {
        if let Some(reading) = &self.reading {
            while let Ok(arrived) = reading.try_recv() {
                match arrived {
                    Arrived::Programs(list) => self.programs = Some(list),
                    Arrived::Icon(key, width, height, rgba) => {
                        let size = [width as usize, height as usize];
                        if rgba.len() == size[0] * size[1] * 4 {
                            let image = ColorImage::from_rgba_unmultiplied(size, &rgba);
                            let texture = ctx.load_texture(
                                format!("program-{key}"),
                                image,
                                TextureOptions::LINEAR,
                            );
                            self.icons.insert(key, texture);
                        }
                    }
                    Arrived::Uninstalled(..) => {}
                }
            }
        }
        let mut done = None;
        if let Some((_, removing)) = &self.removing
            && let Ok(Arrived::Uninstalled(program, result, found)) = removing.try_recv()
        {
            done = Some((program, result, found));
        }
        if let Some((program, result, found)) = done {
            let name = program.name.clone();
            let review = found.as_ref().and_then(|found| {
                crate::leftovers::review(
                    &program,
                    found,
                    fusionpc_win::is_elevated().unwrap_or(false),
                    &system_env,
                    &crate::leftovers::cli_in_terminal(),
                )
            });
            let nothing_left = found.is_some() && review.is_none();
            if let Some(review) = review {
                self.review = Some(review.question);
                self.review_items = review.items;
                self.hold_catalog();
            }
            self.note = Some(match result {
                Ok(Ended::Removed) if nothing_left => Ok(format!(
                    "{name} was uninstalled. Nothing was left behind in the usual places."
                )),
                Ok(Ended::Removed) => Ok(format!("{name} was uninstalled.")),
                Ok(Ended::Aborted) => Err(format!(
                    "{name} is still installed: its uninstaller was cancelled or failed."
                )),
                Ok(Ended::Stopped) => Err(format!(
                    "FusionPC stopped waiting for {name}'s uninstaller."
                )),
                Err(why) => Err(format!("{name} could not be uninstalled: {why}.")),
            });
            self.removing = None;
            self.read(ctx);
            // The Catalog says what is installed: it asks WinGet again.
            self.catalog.recheck();
        }
    }

    /// Draws the page. Returns a question to ask: the leftover review first, once an uninstall
    /// found something and no dialog is open.
    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        let action = self.show_page(ui, text, t);
        self.first_question(action)
    }

    /// The leftover review goes before what the page asked this frame, but only once no dialog
    /// is open; until then it waits, and Catalog's messages wait behind it.
    fn first_question(&mut self, action: Option<Action>) -> Option<Action> {
        if self.dialog_open {
            return action;
        }
        self.review.take().map(Action::AskLeftovers).or(action)
    }

    /// Removes what the leftover review's selected boxes stand for, in the background.
    pub fn remove_leftovers(&mut self, ctx: &egui::Context, picked: &[bool]) {
        let chosen = crate::leftovers::chosen(&self.review_items, picked);
        self.review_items.clear();
        if self.clearing.is_some() {
            return;
        }
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(fusionpc_core::leftover::remove(&chosen));
            ctx.request_repaint();
        });
        self.cleared.clear();
        self.clearing = Some(receive);
    }

    /// The leftover review was closed without removing anything.
    pub fn leftovers_kept(&mut self) {
        self.review_items.clear();
    }

    fn take_in_cleared(&mut self) {
        if let Some(said) = self.clearing.as_ref().and_then(|r| r.try_recv().ok()) {
            self.cleared = said;
            self.clearing = None;
        }
    }

    fn show_page(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        self.take_in_cleared();
        if self.programs.is_none() && self.reading.is_none() {
            self.read(ui.ctx());
        }
        self.take_in(ui.ctx());
        self.take_in_updates(ui.ctx());
        if self.catalog.take_changed() {
            // What was installed shows on the other tabs too.
            self.read(ui.ctx());
            self.ask_updates(ui.ctx());
        }
        Tabs::new("apps-tabs", &mut self.tab, &TABS).show(ui, text, t);
        ui.add_space(16.0);
        let ground = t.window;
        if self.tab == UPDATES {
            // Each time the person comes to the tab, FusionPC's own feed is asked again; WinGet's
            // list is kept until Check again.
            let pass = ui.ctx().cumulative_pass_nr();
            if came_back(self.updates_seen, pass) {
                self.asked_updates = true;
            }
            self.updates_seen = Some(pass);
            if self.updates.is_none() && self.asking.is_none() {
                self.ask_updates(ui.ctx());
            }
            return self.updates_tab(ui, text, t);
        }
        if self.tab == FEATURES {
            return self
                .features
                .show(ui, text, t)
                .then_some(Action::RunAsAdmin);
        }
        if self.tab == CATALOG {
            let programs = self.programs.as_deref().unwrap_or_default();
            let icons = &self.icons;
            let icon_of = |name: &str| {
                programs
                    .iter()
                    .find(|p| p.name == name)
                    .and_then(|p| icons.get(&p.key))
                    .map(TextureHandle::id)
            };
            let blocked = self.run.is_some();
            let installed = self.programs.as_deref().unwrap_or_default();
            return self
                .catalog
                .show(ui, text, t, &icon_of, blocked, installed)
                .map(from_catalog);
        }
        let _ = ground;
        self.installed(ui, text, t)
    }

    fn installed(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        let ground = t.window;
        let quiet = Ink::new(t.secondary, ground);
        self.winapps.tick(ui.ctx());
        let Some(programs) = &self.programs else {
            text.label(
                ui,
                "Reading the installed programs\u{2026}",
                Role::Body,
                quiet,
                None,
            );
            return None;
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            TextField::new(&mut self.search, "Search programs and apps")
                .search()
                .width(ui.available_width().min(320.0))
                .show(ui, text, t);
            DropDown::new("installed-show", &mut self.show, &SHOW)
                .name("Show")
                .width(240.0)
                .show(ui, text, t);
        });
        ui.add_space(8.0);
        let wrap = ui.available_width();
        let sorted = *self.sorted.get_or_insert(Sorted::by(BY_INSTALLED));
        let listed = self.winapps.listed();
        let (apps, kept): (&[App], usize) = match listed {
            Some(Ok((list, kept))) => (list, *kept),
            _ => (&[], 0),
        };
        let shown = shown(programs, apps, self.show, &self.search, sorted);
        let count = matches!(listed, Some(Ok(_))).then_some(apps.len());
        let mut said = count_line(self.show, programs.len(), count, shown.len());
        if self.show != SHOW_PROGRAMS {
            match listed {
                None => said.push_str(" Asking Windows for its apps\u{2026}"),
                Some(Ok(_)) => {
                    let often = apps.iter().filter(|a| a.often_removed).count();
                    said.push_str(&format!(
                        " {often} of the Windows apps are ones people often remove; {kept} parts of Windows are never offered."
                    ));
                }
                Some(Err(why)) => {
                    said.push_str(&format!(" Windows could not list its apps: {why}"));
                }
            }
        }
        // One line whatever it says, so the table never moves when it changes.
        let failed = self.show != SHOW_PROGRAMS && matches!(listed, Some(Err(_)));
        let ink = if failed {
            Ink::new(t.caution, ground)
        } else {
            quiet
        };
        one_line(ui, text, t, &said, ink);
        let untracked = *self.untracked.get_or_insert_with(|| {
            fusionpc_win::is_elevated() != Some(true)
                && uninstall::launch_tracking_off(&SystemRegistry)
        });
        if untracked {
            text.label(ui, UNTRACKED, Role::Body, quiet, Some(wrap));
        }
        // One line for what runs or how the last one ended, always the same room so the table
        // never moves when it changes.
        let room =
            text.measure(ui.ctx(), "Ag", Role::Body, quiet, None).y + ui.spacing().item_spacing.y;
        let top = ui.cursor().top();
        if let Some((line, caution)) = self.status() {
            let color = if caution { t.caution } else { t.text };
            one_line(ui, text, t, &line, Ink::new(color, ground));
        }
        let used = ui.cursor().top() - top;
        if used < room {
            ui.add_space(room - used);
        }
        ui.add_space(4.0);
        let busy =
            self.removing.is_some() || self.clearing.is_some() || self.winapps.removing().is_some();
        let mut pressed = None;
        let quiet_on_card = Ink::new(t.secondary, t.card);
        let mut sorted = sorted;
        crate::widgets::body(ui, |ui| {
            let table = installed_table();
            table.heading(ui, text, t, Some(&mut sorted), None);
            table.card(ui, t, |ui| {
                for (index, entry) in shown.into_iter().enumerate() {
                    match entry {
                        Entry::Program(program) => {
                            let picture = self
                                .icons
                                .get(&program.key)
                                .or_else(|| self.icons.get(GENERIC))
                                .map(|icon| (icon.id(), None));
                            let tip = detail(program);
                            let line = Line {
                                name: &program.name,
                                values: values(program),
                                picture,
                                glyph: "\u{E7B8}",
                                tip: &tip,
                                check: None,
                            };
                            table.line(ui, text, t, index, line, |ui, text| {
                                let can = program.uninstall.is_some() && !busy;
                                let said = format!("Uninstall {}", program.name);
                                let button = Button::new("Uninstall").spoken(&said).enabled(can);
                                if button.show(ui, text, t).clicked() {
                                    pressed = Some(Pressed::Program(program.clone()));
                                }
                            });
                        }
                        Entry::App(app) => {
                            let name = crate::winapps::display_name(app);
                            let mut tip = crate::winapps::detail_line(app);
                            if app.often_removed {
                                tip.push_str(" \u{b7} often removed");
                            }
                            // A white logo sits on its own tile colour, as Windows shows it.
                            let line = Line {
                                name: &name,
                                values: crate::winapps::values(app),
                                picture: self.winapps.logo(&app.full_name),
                                glyph: "\u{E71D}",
                                tip: &tip,
                                check: None,
                            };
                            table.line(ui, text, t, index, line, |ui, text| {
                                let said = format!("Remove {name}");
                                if Button::new("Remove")
                                    .spoken(&said)
                                    .enabled(!busy)
                                    .show(ui, text, t)
                                    .clicked()
                                {
                                    pressed = Some(Pressed::App(app.clone()));
                                }
                                if app.often_removed {
                                    text.label(
                                        ui,
                                        "Often removed",
                                        Role::Caption,
                                        quiet_on_card,
                                        None,
                                    );
                                }
                            });
                        }
                    }
                }
            });
        });
        self.sorted = Some(sorted);
        match pressed? {
            Pressed::Program(program) => {
                let asked = question(&program);
                self.winapps.forget_asked();
                self.asked = Some(program);
                Some(Action::Ask(asked))
            }
            Pressed::App(app) => {
                self.asked = None;
                Some(Action::Ask(self.winapps.ask(&app)))
            }
        }
    }

    /// What the line above the Installed table says: what is running, else how the last uninstall
    /// or removal ended; and whether it went wrong.
    fn status(&self) -> Option<(String, bool)> {
        if let Some((name, _)) = &self.removing {
            return Some((
                format!("Waiting for {name}'s uninstaller to finish\u{2026}"),
                false,
            ));
        }
        if let Some(name) = self.winapps.removing() {
            return Some((format!("Removing {name}\u{2026}"), false));
        }
        if self.clearing.is_some() {
            return Some(("Removing what was left behind\u{2026}".to_string(), false));
        }
        let split = |note: &Result<String, String>| match note {
            Ok(line) => (line.clone(), false),
            Err(line) => (line.clone(), true),
        };
        if let Some(note) = self.winapps.note() {
            return Some(split(note));
        }
        let (mut line, mut caution) = split(self.note.as_ref()?);
        if let Some((more, failed)) = left_behind(&self.cleared) {
            line.push(' ');
            line.push_str(&more);
            caution |= failed;
        }
        Some((line, caution))
    }
}

/// A button pressed on an Installed line.
enum Pressed {
    Program(Program),
    App(App),
}

/// A line of the Installed table: a program, or an app that came with Windows or the Store.
#[derive(Clone, Copy)]
enum Entry<'a> {
    Program(&'a Program),
    App(&'a App),
}

impl Entry<'_> {
    fn name(&self) -> String {
        match self {
            Entry::Program(p) => p.name.clone(),
            Entry::App(a) => crate::winapps::display_name(a),
        }
    }

    fn publisher(&self) -> String {
        match self {
            Entry::Program(p) => p.publisher.clone(),
            Entry::App(a) => crate::winapps::publisher(a),
        }
    }

    /// Windows does not say a Windows app's size.
    fn size(&self) -> Option<u64> {
        match self {
            Entry::Program(p) => p.size.filter(|s| *s > 0),
            Entry::App(_) => None,
        }
    }

    /// The day it was installed, as a day count that sorts.
    fn installed(&self) -> Option<i64> {
        match self {
            Entry::Program(p) => Date::parse(&p.installed).map(Date::days),
            Entry::App(a) => a.installed.map(|s| Date::local_seconds(s).days()),
        }
    }

    fn last_used(&self) -> Option<u64> {
        match self {
            Entry::Program(p) => p.last_used,
            Entry::App(a) => a.last_used,
        }
    }

    /// The words a search looks in: the name and publisher, and an app's package name.
    fn words(&self) -> String {
        let words = match self {
            Entry::Program(p) => format!("{} {}", p.name, p.publisher),
            Entry::App(a) => format!(
                "{} {} {}",
                crate::winapps::display_name(a),
                a.name,
                crate::winapps::publisher(a)
            ),
        };
        words.to_lowercase()
    }
}

/// The line over the Installed table: how many there are of what `show` shows, or how many of
/// them the search left. `apps` is `None` until Windows has listed its apps.
fn count_line(show: usize, programs: usize, apps: Option<usize>, shown: usize) -> String {
    let some_programs = plural(programs, "program", "programs");
    let (what, all) = match (show, apps) {
        (SHOW_PROGRAMS, _) => (some_programs, programs),
        (SHOW_APPS, apps) => {
            let apps = apps.unwrap_or(0);
            (plural(apps, "Windows app", "Windows apps"), apps)
        }
        (_, None) => (some_programs, programs),
        (_, Some(apps)) => (
            format!(
                "{some_programs} and {}",
                plural(apps, "Windows app", "Windows apps")
            ),
            programs.saturating_add(apps),
        ),
    };
    if shown == all {
        format!("{what}.")
    } else {
        format!("Showing {shown} of {what}.")
    }
}

/// What Catalog asks, as the page asks it.
fn from_catalog(asked: crate::catalog::Action) -> Action {
    match asked {
        crate::catalog::Action::Ask(q) => Action::AskInstall(q),
        crate::catalog::Action::Details(q) => Action::Details(q),
    }
}

/// What the removals after the leftover review said, in one sentence, and whether any failed.
fn left_behind(cleared: &[Result<String, String>]) -> Option<(String, bool)> {
    if cleared.is_empty() {
        return None;
    }
    let all = cleared.len();
    let failed: Vec<&String> = cleared.iter().filter_map(|c| c.as_ref().err()).collect();
    let Some(first) = failed.first() else {
        let said = format!("Removed {} it left behind.", plural(all, "thing", "things"));
        return Some((said, false));
    };
    let removed = all.saturating_sub(failed.len());
    let more = match failed.len() {
        1 => String::new(),
        n => format!(" {} more could not be removed either.", n - 1),
    };
    let first = first.trim_end_matches('.');
    let said = format!("Removed {removed} of {all} things it left behind. {first}.{more}");
    Some((said, true))
}

impl AppsPage {
    fn updates_tab(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        text.label(
            ui,
            &updater::status_line(self.updates.as_ref()),
            Role::Body,
            ink,
            Some(wrap),
        );
        // Once offered, the row stays (with what the repair said), so nothing under it moves.
        let offered = self
            .updates
            .as_ref()
            .is_some_and(updater::winget_may_need_repair);
        if (offered || self.winget_fix.active()) && self.winget_fix.show(ui, text, t) {
            // WinGet answers again: both tabs ask it again.
            self.updates = None;
            self.catalog.winget_repaired();
        }
        // Windows Update, and FusionPC's own update: a row of its own, there whether or not
        // FusionPC has a newer version, so nothing under it moves when a check finds one.
        let mut open_about = false;
        ui.add_space(8.0);
        let row = egui::vec2(ui.available_width(), crate::widgets::BUTTON_HEIGHT);
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(row);
                ui.spacing_mut().item_spacing.x = 8.0;
                // Windows' own updates are on its own page. First, so it never moves.
                if Button::new("Open Windows Update")
                    .show(ui, text, t)
                    .clicked()
                {
                    let _ = fusionpc_win::shell_open("ms-settings:windowsupdate", "");
                }
                if let Some(own) = &self.own_update {
                    // The button beside it says where, so the notice need not; cut before it could
                    // push that button out of a narrow window.
                    let own = own.trim_end_matches(" (About).");
                    let about = text
                        .measure(ui.ctx(), "Open About", Role::Body, ink, None)
                        .x;
                    let room = (ui.available_width() - about - 40.0).max(0.0);
                    one_line_in(ui, text, t, own, Role::BodyStrong, ink, room);
                    open_about = Button::new("Open About").show(ui, text, t).clicked();
                }
            },
        );
        if open_about {
            return Some(Action::OpenAbout);
        }
        if let (Some((_, count)), Some(name)) = (&self.run, &self.updating) {
            ui.add_space(8.0);
            let at = self.done.len() + 1;
            let said = format!("Updating {name} ({at} of {count})\u{2026}");
            text.label(ui, &said, Role::Body, quiet, Some(wrap));
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                ProgressBar::new(None).show(ui, t);
            });
        }
        if self.shows_results() {
            let (headline, lines) = updater::done_lines(&self.done, self.planned);
            if let Some(headline) = headline {
                ui.add_space(8.0);
                text.label(ui, &headline, Role::Body, ink, Some(wrap));
            }
            // However many programs ran, their lines scroll in a box of at most this height, so
            // the buttons and the table under them stay where they are.
            if !lines.is_empty() {
                egui::ScrollArea::vertical()
                    .id_salt("update-results")
                    .max_height(RESULTS_HEIGHT)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (line, failed) in &lines {
                            let color = if *failed { t.caution } else { t.text };
                            text.label(ui, line, Role::Body, Ink::new(color, ground), Some(wrap));
                            if *failed {
                                copy_admin_command(ui, text, t, line);
                            }
                        }
                    });
            }
        }
        let Some(Ok(list)) = &self.updates else {
            return None;
        };
        let list = list.clone();
        let mut action = None;
        let busy = self.run.is_some();
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            // What is selected, less the Store's: the run would refuse those, so the button
            // counts and the question offers only what will be updated.
            let picked: Vec<Update> = list
                .iter()
                .filter(|u| self.picked.contains(&u.id))
                .cloned()
                .collect();
            let (updatable, left_out) = updater::selected_updates(&picked);
            let label = match updatable.len() {
                0 => "Update".to_string(),
                1 => "Update 1 program".to_string(),
                n => format!("Update {n} programs"),
            };
            let go = Button::new(&label)
                .accent()
                .enabled(!busy && !self.catalog.busy() && !updatable.is_empty());
            if go.show(ui, text, t).clicked() {
                self.picked = updatable.iter().map(|u| u.id.clone()).collect();
                action = Some(Action::AskUpdate(update_question(&updatable, &left_out)));
            }
            // Always there, so the buttons never move; it selects what it will update, so the
            // table shows it, then asks the same question.
            let every = updater::update_all(&list);
            let all = Button::new("Update all")
                .enabled(!busy && !self.catalog.busy() && !every.is_empty());
            if all.show(ui, text, t).clicked() {
                self.picked = every.iter().map(|u| u.id.clone()).collect();
                let left_out = updater::left_out_lines(&list);
                action = Some(Action::AskUpdate(update_question(&every, &left_out)));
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
            } else {
                if Button::new("Check again").show(ui, text, t).clicked() {
                    self.done.clear();
                    self.planned = 0;
                    self.ask_updates(ui.ctx());
                    self.asked_updates = true;
                }
            }
        });
        if list.is_empty() {
            return action;
        }
        crate::widgets::body(ui, |ui| {
            ui.add_space(12.0);
            let table = Table::new("updates", &UPDATE_COLUMNS).check().picture();
            let mut all = list.iter().all(|u| self.picked.contains(&u.id));
            if table.heading(ui, text, t, None, Some((&mut all, !busy))) {
                self.picked = if all {
                    list.iter().map(|u| u.id.clone()).collect()
                } else {
                    BTreeSet::new()
                };
            }
            table.card(ui, t, |ui| {
                for (index, update) in list.iter().enumerate() {
                    // The Installed tab's icon for the program of the same name, when it has one.
                    let picture = self
                        .programs
                        .as_ref()
                        .and_then(|p| p.iter().find(|p| p.name == update.name))
                        .and_then(|p| self.icons.get(&p.key))
                        .or_else(|| self.icons.get(GENERIC))
                        .map(|icon| (icon.id(), None));
                    let tip = format!(
                        "{} \u{b7} {} \u{2192} {}",
                        update.id, update.version, update.available
                    );
                    let mut on = self.picked.contains(&update.id);
                    let line = Line {
                        name: &update.name,
                        values: vec![
                            update.version.clone(),
                            update.available.clone(),
                            update.source.clone(),
                        ],
                        picture,
                        glyph: "\u{E895}",
                        tip: &tip,
                        check: Some((&mut on, !busy)),
                    };
                    table.line(ui, text, t, index, line, |_, _| ());
                    if on {
                        self.picked.insert(update.id.clone());
                    } else {
                        self.picked.remove(&update.id);
                    }
                }
            });
            action
        })
    }
}

/// The most the update results take before they scroll: about six lines.
const RESULTS_HEIGHT: f32 = 150.0;

/// The question before updating `chosen`: each program with its versions, and what Update all
/// left out.
fn update_question(chosen: &[Update], left_out: &[String]) -> Question {
    let mut lines = updater::review_lines(chosen);
    lines.push(
        "Each one is updated through WinGet, one after another; it can take a few minutes."
            .to_string(),
    );
    lines.extend(left_out.iter().cloned());
    let mut question = Question::new(
        format!("Update {}?", plural(chosen.len(), "program", "programs")),
        lines,
        "Update",
    );
    question.notes = vec!["Updates cannot be put back.".to_string()];
    question
}

/// The lines that match every word of the search, of what `show` shows, in the chosen order.
fn shown<'a>(
    programs: &'a [Program],
    apps: &'a [App],
    show: usize,
    search: &str,
    sorted: Sorted,
) -> Vec<Entry<'a>> {
    let words: Vec<String> = search.split_whitespace().map(str::to_lowercase).collect();
    let mut list: Vec<Entry<'a>> = Vec::new();
    if show != SHOW_APPS {
        list.extend(programs.iter().map(Entry::Program));
    }
    if show != SHOW_PROGRAMS {
        list.extend(apps.iter().map(Entry::App));
    }
    list.retain(|entry| {
        let hay = entry.words();
        words.iter().all(|w| hay.contains(w.as_str()))
    });
    let down = table::runs_descending(&COLUMNS, sorted);
    // Each entry's keys are worked out once, not at every comparison: this runs every frame.
    let mut keyed: Vec<(Option<Key>, String, Entry<'a>)> = list
        .into_iter()
        .map(|entry| {
            let tie = entry.name().to_lowercase();
            let key = match sorted.column {
                BY_NAME => (!tie.is_empty()).then(|| Key::Text(tie.clone())),
                BY_PUBLISHER => {
                    let publisher = entry.publisher();
                    (!publisher.is_empty()).then(|| Key::Text(publisher.to_lowercase()))
                }
                BY_SIZE => entry.size().map(|n| Key::Number(i128::from(n))),
                BY_INSTALLED => entry.installed().map(|n| Key::Number(i128::from(n))),
                // No record of use is not the same as not used, so it never comes first.
                _ => entry.last_used().map(|n| Key::Number(i128::from(n))),
            };
            (key, tie, entry)
        })
        .collect();
    keyed.sort_by(|(a, a_tie, _), (b, b_tie, _)| {
        known_first(a.as_ref(), b.as_ref(), down).then_with(|| a_tie.cmp(b_tie))
    });
    keyed.into_iter().map(|(_, _, entry)| entry).collect()
}

/// `said` on one line of the room there is, cut with an ellipsis when it does not fit; the whole
/// of it then opens under the pointer, and a screen reader always hears all of it.
fn one_line(ui: &mut Ui, text: &mut Text, t: &Theme, said: &str, ink: Ink) {
    let room = ui.available_width();
    one_line_in(ui, text, t, said, Role::Body, ink, room);
}

/// [`one_line`] in `room` points and in `role`'s type.
fn one_line_in(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    said: &str,
    role: Role,
    ink: Ink,
    room: f32,
) {
    let (line, cut) = text.fit(ui.ctx(), said, role, ink, room);
    let response = text.label(ui, &line, role, ink, None);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, said));
    if cut {
        crate::widgets::Tooltip::new(said)
            .silent()
            .show(ui, &response, text, t);
    }
}

/// What the Installed table sorts an entry by; one column's keys are all of one kind.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Text(String),
    Number(i128),
}

/// A program's values under the Installed table's headings.
fn values(program: &Program) -> Vec<String> {
    vec![
        program.publisher.clone(),
        program
            .size
            .filter(|s| *s > 0)
            .map(human)
            .unwrap_or_default(),
        Date::parse(&program.installed)
            .map(|d| d.to_string())
            .unwrap_or_default(),
        last_used(program.last_used),
    ]
}

/// Why Last used says No record for most programs, when Windows keeps no record of app starts.
const UNTRACKED: &str = "Windows is not recording which apps you open (\u{201c}Do not track the apps you open\u{201d} is on in Optimizations), so Last used says No record for most programs. Run as administrator to read Windows' other records.";

/// When something was last started, as the Last used column says it.
pub fn last_used(seconds: Option<u64>) -> String {
    let Some(seconds) = seconds else {
        return "No record".to_string();
    };
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = i64::try_from(now.saturating_sub(seconds) / 86_400).unwrap_or(i64::MAX);
    let said = ago(days);
    let mut chars = said.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The line under a program's name: publisher, version, size, when installed and last used.
fn detail(program: &Program) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !program.publisher.is_empty() {
        parts.push(program.publisher.clone());
    }
    if !program.version.is_empty() {
        parts.push(format!("version {}", program.version));
    }
    if let Some(size) = program.size.filter(|s| *s > 0) {
        parts.push(human(size));
    }
    if let Some(date) = Date::parse(&program.installed) {
        parts.push(format!("installed {date}"));
    }
    if let Some(seconds) = program.last_used {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let days = i64::try_from(now.saturating_sub(seconds) / 86_400).unwrap_or(i64::MAX);
        parts.push(format!("last used {}", ago(days)));
    }
    parts.join(" \u{b7} ")
}

fn question(program: &Program) -> Question {
    Question::new(
        format!("Uninstall {}?", program.name),
        vec![
            format!(
                "FusionPC starts {}'s own uninstaller. Follow its steps; when it ends, the list is read again.",
                program.name
            ),
            "FusionPC never removes a program itself.".to_string(),
        ],
        "Uninstall",
    )
}

/// Under a WinGet error that only a terminal opened as administrator can get past, a button that
/// copies the command, ready to paste; nothing for any other error.
pub fn copy_admin_command(ui: &mut Ui, text: &mut Text, t: &Theme, error: &str) {
    let Some(command) = fusionpc_win::winget::admin_command(error) else {
        return;
    };
    ui.add_space(4.0);
    let spoken = format!("Copy {command}");
    if Button::new("Copy command")
        .spoken(&spoken)
        .show(ui, text, t)
        .clicked()
    {
        ui.ctx().copy_text(command.to_string());
    }
    ui.add_space(4.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame as the window runs it: it says whether its dialog is open, Catalog may say
    /// something, and the page picks the question to ask.
    fn frame(page: &mut AppsPage, dialog_open: bool) -> Option<String> {
        page.set_dialog_open(dialog_open);
        let said = page.catalog.next_message().map(from_catalog);
        match page.first_question(said)? {
            Action::AskLeftovers(q) | Action::AskInstall(q) => Some(q.title),
            _ => None,
        }
    }

    #[test]
    fn repair_winget_shows_when_winget_fails_stays_put_and_refreshes_both_tabs() {
        let place = |page: &mut AppsPage, label: &str| {
            updates_button_places(page)
                .into_iter()
                .find(|(l, _)| l == label)
                .map(|(_, top)| top)
        };
        // WinGet's refusal of an elevated FusionPC: no repair offered.
        let mut page = AppsPage {
            updates: Some(Err(
                "WinGet does not answer programs running as administrator".into(),
            )),
            ..AppsPage::default()
        };
        assert_eq!(place(&mut page, "Repair WinGet"), None);
        // WinGet missing: offered.
        page.updates = Some(Err("WinGet is not installed".into()));
        let before = place(&mut page, "Repair WinGet").expect("offered");
        // A repair that worked: both tabs ask WinGet again, and the row stays where it was.
        page.winget_fix = crate::wingetfix::WingetFix::ended(Ok("WinGet answers.".into()));
        let after = place(&mut page, "Repair WinGet");
        assert!(page.updates.is_none(), "Updates asks again");
        assert!(page.catalog.rechecking(), "Catalog asks again");
        assert_eq!(after, Some(before));
        // Next frame, still asking WinGet: the row is still there, in the same place.
        assert_eq!(place(&mut page, "Repair WinGet"), Some(before));

        // App Installer not on the PC: nothing is asked again, and the Store button is there.
        let mut page = AppsPage {
            updates: Some(Err("WinGet is not installed".into())),
            winget_fix: crate::wingetfix::WingetFix::ended(Err(
                fusionpc_core::winget_repair::NOT_ON_THIS_PC.into(),
            )),
            ..AppsPage::default()
        };
        assert!(place(&mut page, "Open in the Microsoft Store").is_some());
        assert!(page.updates.is_some(), "a failed repair asks nothing again");
        assert!(!page.catalog.rechecking());
    }

    /// The buttons one frame of the Updates tab draws, as a screen reader hears them.
    fn updates_buttons(page: &mut AppsPage) -> Vec<String> {
        updates_button_places(page)
            .into_iter()
            .map(|(label, _)| label)
            .collect()
    }

    /// The buttons one frame of the Updates tab draws, each with the top of its place.
    fn updates_button_places(page: &mut AppsPage) -> Vec<(String, f64)> {
        updates_button_bounds(page, 900.0)
            .into_iter()
            .map(|(label, at)| (label, at.y0))
            .collect()
    }

    /// The buttons one frame of the Updates tab draws `width` wide, each with its place.
    fn updates_button_bounds(
        page: &mut AppsPage,
        width: f32,
    ) -> Vec<(String, egui::accesskit::Rect)> {
        use egui::accesskit;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let mut text = Text::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(width, 900.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let _ = page.updates_tab(ui, &mut text, &t);
        });
        out.textures_delta.clear();
        let tree = out.platform_output.accesskit_update.expect("a tree");
        tree.nodes
            .iter()
            .filter(|(_, n)| n.role() == accesskit::Role::Button)
            .filter_map(|(_, n)| Some((n.label()?.to_string(), n.bounds()?)))
            .collect()
    }

    #[test]
    fn fusionpcs_own_update_opens_in_the_narrowest_window() {
        let mut page = AppsPage {
            updates: Some(Ok(Vec::new())),
            ..AppsPage::default()
        };
        page.set_own_update(Some("FusionPC 0.12.10 is available (About).".to_string()));
        // The narrowest window, less the folded menu and the page's margins.
        let width = crate::shell::MIN_SIZE[0] - crate::widgets::nav::RAIL - 2.0 * 40.0 - 16.0;
        let buttons = updates_button_bounds(&mut page, width);
        let about = buttons.iter().find(|(label, _)| label == "Open About");
        assert!(
            about.is_some_and(|(_, at)| at.x1 <= f64::from(width)),
            "{width}: {buttons:?}"
        );
    }

    #[test]
    fn a_cut_line_is_still_heard_whole() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut text = Text::new();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let ink = Ink::new(t.text, t.card);
        let said = "FusionPC 99.1234567890.1234567890 is available";
        let whole = text.measure(&ctx, said, Role::BodyStrong, ink, None).x;
        assert!(whole > 200.0, "{whole}");
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            one_line_in(ui, &mut text, &t, said, Role::BodyStrong, ink, 200.0);
        });
        out.textures_delta.clear();
        let tree = out.platform_output.accesskit_update.expect("a tree");
        let heard = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(said) || n.value() == Some(said));
        let width = heard.and_then(|(_, n)| n.bounds()).map(|b| b.width());
        assert!(width.is_some_and(|w| w <= 200.0), "{width:?}");
    }

    #[test]
    fn the_buttons_stay_put_when_fusionpcs_own_update_appears() {
        let mut page = AppsPage {
            updates: Some(Ok(Vec::new())),
            ..AppsPage::default()
        };
        let top = |places: &[(String, f64)]| {
            places
                .iter()
                .find(|(l, _)| l == "Check again")
                .map(|(_, y)| *y)
                .expect("Check again is drawn")
        };
        let before = top(&updates_button_places(&mut page));
        page.set_own_update(Some("FusionPC 0.2.0 is available (About).".to_string()));
        let after = top(&updates_button_places(&mut page));
        assert!((before - after).abs() < 0.5, "{before} then {after}");
    }

    #[test]
    fn a_run_stopped_before_its_first_program_still_says_so() {
        let mut page = AppsPage {
            planned: 3,
            ..AppsPage::default()
        };
        assert!(page.shows_results(), "stopped before the first program");
        page.planned = 0;
        assert!(!page.shows_results(), "no run yet");
    }

    #[test]
    fn many_results_scroll_and_never_push_the_buttons_down() {
        let update = Update {
            name: "Firefox".into(),
            id: "Mozilla.Firefox".into(),
            version: "1".into(),
            available: "2".into(),
            source: "winget".into(),
        };
        let check_again_after = |count: usize| {
            let mut page = AppsPage {
                updates: Some(Ok(vec![update.clone()])),
                done: (0..count)
                    .map(|i| (format!("Program {i}"), Ok(())))
                    .collect(),
                planned: count,
                ..AppsPage::default()
            };
            updates_button_places(&mut page)
                .into_iter()
                .find(|(l, _)| l == "Check again")
                .map(|(_, y)| y)
                .expect("Check again is drawn")
        };
        let ten = check_again_after(10);
        let forty = check_again_after(40);
        assert!((ten - forty).abs() < 0.5, "{ten} then {forty}");
    }

    #[test]
    fn winget_s_answer_is_handed_to_the_overview_once() {
        let update = Update {
            name: "Windows Subsystem for Linux".into(),
            id: "Microsoft.WSL".into(),
            version: "2.6".into(),
            available: "3.0.5".into(),
            source: "winget".into(),
        };
        let (send, receive) = channel();
        let mut page = AppsPage {
            asking: Some(receive),
            ..AppsPage::default()
        };
        let ctx = egui::Context::default();
        page.take_in_updates(&ctx);
        assert_eq!(page.take_fresh_updates(), None, "WinGet has not answered");
        send.send(Ok(vec![update.clone()])).unwrap();
        page.take_in_updates(&ctx);
        assert_eq!(
            page.take_fresh_updates().map(|(_, list)| list),
            Some(Ok(vec![update]))
        );
        assert_eq!(page.take_fresh_updates(), None, "handed on once");
    }

    #[test]
    fn winget_s_answer_is_taken_in_while_the_page_is_hidden() {
        let (send, receive) = channel();
        let asked = Instant::now();
        let mut page = AppsPage {
            asking: Some(receive),
            asked_at: Some(asked),
            ..AppsPage::default()
        };
        send.send(Ok(Vec::new())).unwrap();
        // The shell calls this every frame, whichever page shows.
        page.take_in_answer();
        assert_eq!(page.take_fresh_updates(), Some((asked, Ok(Vec::new()))));
        assert!(page.asking.is_none());
    }

    #[test]
    fn coming_back_to_the_updates_tab_asks_again_and_staying_does_not() {
        assert!(came_back(None, 0), "the first time");
        assert!(
            !came_back(Some(7), 8),
            "drawn in the pass before: still there"
        );
        assert!(!came_back(Some(8), 8), "the same pass drawn twice");
        assert!(
            came_back(Some(7), 9),
            "a pass without it: the person left and came back"
        );
        assert!(!came_back(Some(u64::MAX), u64::MAX), "no overflow");
    }

    #[test]
    fn the_updates_tab_names_fusionpcs_own_update_while_one_waits() {
        let mut page = AppsPage {
            updates: Some(Ok(Vec::new())),
            ..AppsPage::default()
        };
        assert!(!updates_buttons(&mut page).iter().any(|b| b == "Open About"));
        assert!(
            updates_buttons(&mut page)
                .iter()
                .any(|b| b == "Open Windows Update")
        );
        page.set_own_update(Some("FusionPC 0.2.0 is available (About).".to_string()));
        let buttons = updates_buttons(&mut page);
        assert!(buttons.iter().any(|b| b == "Open About"), "{buttons:?}");
        assert!(buttons.iter().any(|b| b == "Check again"), "{buttons:?}");
        page.set_own_update(None);
        assert!(!updates_buttons(&mut page).iter().any(|b| b == "Open About"));
        // Asking for updates is told once, then forgotten.
        page.asked_updates = true;
        assert!(page.take_asked_updates());
        assert!(!page.take_asked_updates());
    }

    #[test]
    fn a_leftover_review_and_a_failed_open_are_both_asked_one_after_the_other() {
        // Both arrive in the same frame: the uninstall's review is found first, then Catalog's
        // failure, which waits behind it.
        let mut page = AppsPage::default();
        page.set_dialog_open(false);
        page.catalog.failed_open("Slack", "access denied");
        page.review = Some(Question::new("Leftovers", vec![], "Remove"));
        page.hold_catalog();
        assert_eq!(frame(&mut page, false).as_deref(), Some("Leftovers"));
        for _ in 0..3 {
            assert_eq!(frame(&mut page, true), None, "the review is on screen");
        }
        assert_eq!(
            frame(&mut page, false).as_deref(),
            Some("Slack did not open")
        );
        assert_eq!(frame(&mut page, false), None);

        // The failure is on screen when the review arrives: the review waits for it to close.
        page.catalog.failed_open("Zoom", "access denied");
        assert_eq!(
            frame(&mut page, false).as_deref(),
            Some("Zoom did not open")
        );
        page.set_dialog_open(true);
        page.review = Some(Question::new("Leftovers", vec![], "Remove"));
        page.hold_catalog();
        for _ in 0..3 {
            assert_eq!(frame(&mut page, true), None, "the failure is on screen");
        }
        assert_eq!(frame(&mut page, false).as_deref(), Some("Leftovers"));
    }

    fn program(name: &str, publisher: &str, installed: &str, size: u64) -> Program {
        Program {
            key: name.to_lowercase(),
            name: name.into(),
            publisher: publisher.into(),
            installed: installed.into(),
            size: Some(size),
            ..Program::default()
        }
    }

    #[test]
    fn the_search_matches_every_word_in_name_or_publisher_and_the_list_sorts() {
        let all = [
            program("7-Zip", "Igor Pavlov", "20240101", 5),
            program("VLC media player", "VideoLAN", "20250301", 90),
            program("Visual Studio Code", "Microsoft", "20251010", 400),
        ];
        let names = |list: Vec<Entry>| list.iter().map(Entry::name).collect::<Vec<_>>();
        let usual = Sorted::by(BY_INSTALLED);
        assert_eq!(
            names(shown(&all, &[], SHOW_PROGRAMS, "", usual)),
            ["Visual Studio Code", "VLC media player", "7-Zip"]
        );
        let by_name = Sorted::by(BY_NAME);
        assert_eq!(
            names(shown(&all, &[], SHOW_PROGRAMS, "v micro", by_name)),
            ["Visual Studio Code"]
        );
        assert_eq!(
            names(shown(&all, &[], SHOW_PROGRAMS, "VIDEO", by_name)),
            ["VLC media player"]
        );
        assert_eq!(
            names(shown(&all, &[], SHOW_PROGRAMS, "", by_name)),
            ["7-Zip", "Visual Studio Code", "VLC media player"]
        );
        let mut size = Sorted::by(BY_SIZE);
        assert_eq!(
            names(shown(&all, &[], SHOW_PROGRAMS, "", size)),
            ["Visual Studio Code", "VLC media player", "7-Zip"]
        );
        size.press(BY_SIZE);
        assert_eq!(
            names(shown(&all, &[], SHOW_PROGRAMS, "", size)),
            ["7-Zip", "VLC media player", "Visual Studio Code"]
        );
        assert!(shown(&all, &[], SHOW_PROGRAMS, "nothing like it", usual).is_empty());
    }

    fn app(name: &str, about: Option<&'static str>, installed: u64) -> App {
        App {
            name: name.into(),
            full_name: format!("{name}_1.0_x64__8wekyb3d8bbwe"),
            publisher: "Microsoft Corporation".into(),
            version: "1.0".into(),
            removable: true,
            kept: None,
            about,
            title: None,
            often_removed: false,
            install_location: None,
            installed: Some(installed),
            last_used: None,
        }
    }

    #[test]
    fn programs_and_windows_apps_share_one_list_and_show_picks_either() {
        let programs = [
            program("7-Zip", "Igor Pavlov", "20240101", 5),
            program("Visual Studio Code", "Microsoft", "20251010", 400),
        ];
        // 2025-06-01 and 2026-01-01, at noon UTC so the local day is the same everywhere.
        let apps = [
            app("Microsoft.BingNews", Some("News"), 1_748_779_200),
            app("Microsoft.ZuneMusic", Some("Media Player"), 1_767_268_800),
        ];
        let names = |list: Vec<Entry>| list.iter().map(Entry::name).collect::<Vec<_>>();
        let usual = Sorted::by(BY_INSTALLED);
        assert_eq!(
            names(shown(&programs, &apps, 0, "", usual)),
            ["Media Player", "Visual Studio Code", "News", "7-Zip"]
        );
        assert_eq!(
            names(shown(&programs, &apps, SHOW_PROGRAMS, "", usual)),
            ["Visual Studio Code", "7-Zip"]
        );
        assert_eq!(
            names(shown(&programs, &apps, SHOW_APPS, "", usual)),
            ["Media Player", "News"]
        );
        // A search finds an app by its package name and a program by its publisher together.
        assert_eq!(names(shown(&programs, &apps, 0, "bing", usual)), ["News"]);
        assert_eq!(
            names(shown(&programs, &apps, 0, "microsoft", Sorted::by(BY_NAME))),
            ["Media Player", "News", "Visual Studio Code"]
        );
        // Windows does not say an app's size: by size, apps come after every program.
        assert_eq!(
            names(shown(&programs, &apps, 0, "", Sorted::by(BY_SIZE))),
            ["Visual Studio Code", "7-Zip", "Media Player", "News"]
        );
    }

    #[test]
    fn the_count_says_what_is_shown() {
        assert_eq!(
            count_line(0, 47, Some(50), 97),
            "47 programs and 50 Windows apps."
        );
        assert_eq!(count_line(0, 47, None, 47), "47 programs.");
        assert_eq!(
            count_line(0, 47, Some(50), 3),
            "Showing 3 of 47 programs and 50 Windows apps."
        );
        assert_eq!(count_line(SHOW_PROGRAMS, 1, Some(50), 1), "1 program.");
        assert_eq!(count_line(SHOW_APPS, 47, Some(50), 50), "50 Windows apps.");
        assert_eq!(count_line(SHOW_APPS, 47, None, 0), "0 Windows apps.");
    }

    #[test]
    fn what_was_left_behind_is_said_in_one_sentence() {
        assert_eq!(left_behind(&[]), None);
        let ok = |s: &str| Ok(s.to_string());
        let failed = |s: &str| Err(s.to_string());
        assert_eq!(
            left_behind(&[ok("Removed a."), ok("Removed b.")]),
            Some(("Removed 2 things it left behind.".to_string(), false))
        );
        assert_eq!(
            left_behind(&[
                ok("Removed a."),
                failed("folder x could not be removed: denied")
            ]),
            Some((
                "Removed 1 of 2 things it left behind. folder x could not be removed: denied."
                    .to_string(),
                true
            ))
        );
        let (said, went_wrong) = left_behind(&[
            failed("a could not be removed: x"),
            failed("b could not be removed: y"),
        ])
        .unwrap_or_default();
        assert!(went_wrong);
        assert!(
            said.ends_with(" 1 more could not be removed either."),
            "{said}"
        );
        // A reason that already ends a sentence gets no second period.
        let (said, _) = left_behind(&[failed("x could not be removed: The file is missing.")])
            .unwrap_or_default();
        assert!(said.ends_with("The file is missing."), "{said}");
    }

    #[test]
    fn last_used_sorts_the_most_recent_first_and_no_record_last() {
        let mut all = [
            program("Old", "", "", 0),
            program("Never seen", "", "", 0),
            program("Today", "", "", 0),
        ];
        all[0].last_used = Some(1_790_000_000);
        all[2].last_used = Some(1_795_000_000);
        let names = |list: Vec<Entry>| list.iter().map(Entry::name).collect::<Vec<_>>();
        let mut last_used = Sorted::by(COLUMNS.len());
        assert_eq!(
            names(shown(&all, &[], SHOW_PROGRAMS, "", last_used)),
            ["Today", "Old", "Never seen"]
        );
        last_used.press(COLUMNS.len());
        assert_eq!(
            names(shown(&all, &[], SHOW_PROGRAMS, "", last_used)),
            ["Old", "Today", "Never seen"]
        );
    }

    #[test]
    fn the_update_question_names_each_program_and_warns_it_cannot_be_put_back() {
        let update = |name: &str, source: &str| Update {
            name: name.into(),
            id: format!("{name}.{name}"),
            version: "1.0".into(),
            available: "2.0".into(),
            source: source.into(),
        };
        let one = update_question(&[update("Firefox", "winget")], &[]);
        assert_eq!(one.title, "Update 1 program?");
        assert_eq!(
            one.lines.first().map(String::as_str),
            Some("Firefox: 1.0 \u{2192} 2.0 (from winget)")
        );
        assert!(!one.lines.iter().any(|l| l.contains("Microsoft Store")));
        let list = [
            update("Firefox", "winget"),
            update("Paint", "msstore"),
            update("Zoom", "winget"),
        ];
        let every = updater::update_all(&list);
        let three = update_question(&every, &updater::left_out_lines(&list));
        assert_eq!(
            three.title, "Update 2 programs?",
            "the Store's app is left out"
        );
        assert!(three.lines.iter().any(|l| l == "1 app from the Microsoft Store is left out: the Store updates its apps itself."), "{:?}", three.lines);
        assert!(!three.lines.iter().any(|l| l.starts_with("Paint")));
        assert!(three.notes.iter().any(|l| l.contains("cannot be put back")));
        assert!(three.ready() && !three.final_step);
    }

    #[test]
    fn the_line_says_only_what_is_known() {
        let mut p = program("App", "", "", 0);
        assert_eq!(detail(&p), "");
        p.publisher = "Maker".into();
        p.version = "1.2".into();
        p.installed = "20250102".into();
        assert!(
            detail(&p).starts_with("Maker \u{b7} version 1.2 \u{b7} installed"),
            "{}",
            detail(&p)
        );
    }
}
