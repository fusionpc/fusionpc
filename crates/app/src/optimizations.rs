//! Optimizations, and Taskbar and Start: the small, reversible Windows settings FusionPC knows
//! about (`fusionpc_core::optimizations`), in their groups, each with a switch. A switch applies
//! or takes back one setting at once; what it replaces is saved first, so switching it off puts
//! that back. Taskbar and Start shows the Taskbar group alone.
//!
//! Bundles come first on Optimizations: several settings applied or taken back together
//! (`fusionpc_core::bundles`). Pressing one asks first (the one question dialog), naming what
//! changes and what is left alone. Under them, a settings file (`fusionpc_core::settings_file`):
//! Save writes which settings are on to a file, Load switches on what a file names after the
//! same kind of question, and never switches anything off.
//!
//! Each setting says its risk beside its switch unless it is Safe, and a drop-down narrows the
//! list by risk (`fusionpc_core::optimizations::Show`); it only hides rows, nothing is switched.
//!
//! Each setting's Details button opens a dialog with what exactly it changes: every registry
//! value, what is there now and what switching it off puts back
//! (`fusionpc_core::tweaks::what_changes`, the same catalog data as `docs/tweaks.md`).
//!
//! A setting that only shows after a sign-out says so beside its switch once it is changed;
//! FusionPC never restarts Explorer or signs out for the person.

use eframe::egui::Ui;
use fusionpc_core::bundles::{self, Bundle, Prompt};
use fusionpc_core::optimizations::{self, Entry, Show};
use fusionpc_core::registry::{Registry, SystemRegistry};
use fusionpc_core::settings_file::{self, Review};
use fusionpc_core::tweaks::{self, Risk, State};
use fusionpc_win::picker::Kind;

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, DropDown, Question, Row, Toggle, row};

/// The group Taskbar and Start shows.
pub const TASKBAR_GROUP: &str = "Taskbar";

/// What the page asks the shell to do.
pub enum Action {
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
    /// Ask this question (a bundle, or loading a settings file); a yes goes back through
    /// [`OptimizationsPage::run_bundle`].
    Ask(Question),
    /// Show what a setting changes; there is nothing to answer.
    Details(Question),
    /// A bundle's Details with a box per optimization; a yes goes back through
    /// [`OptimizationsPage::save_members`].
    Members(Question),
}

pub struct OptimizationsPage {
    entries: Option<Vec<Entry>>,
    elevated: bool,
    bundles: Vec<Bundle>,
    /// The bundle asked about, with the plan the question showed.
    prompt: Option<Prompt>,
    /// What the last bundle did.
    note: Option<String>,
    /// The bundle whose Details are open with boxes, and each box's optimization with whether it
    /// was on when the dialog opened.
    members: Option<(Bundle, Vec<(&'static str, bool)>)>,
    /// Which risks the list shows, as an index into [`Show::ALL`].
    show: usize,
    /// Whether FusionPC's window had the focus last frame: coming back to it, Windows is asked
    /// again whether it is activated (the person may have activated it meanwhile).
    focused: bool,
    /// Windows' picker for the settings file, and what it was opened for.
    picker: crate::widgets::picker::Picker,
    saving: bool,
    /// The settings file asked about, with the review the question showed.
    loading: Option<Review>,
}

/// The settings file's type, as the pickers list it.
const FILE_LABEL: &str = "FusionPC settings";
const FILE_PATTERN: &str = "*.fusionpc.json";

impl Default for OptimizationsPage {
    fn default() -> Self {
        Self {
            entries: None,
            elevated: false,
            bundles: bundles::all(),
            prompt: None,
            note: None,
            members: None,
            show: 0,
            focused: true,
            picker: crate::widgets::picker::Picker::default(),
            saving: false,
            loading: None,
        }
    }
}

impl OptimizationsPage {
    /// Switches on what was selected and off what was cleared in a bundle's Details (`choices`, in
    /// the order the dialog listed them), each through its own undo, and says what happened above
    /// the bundles. Returns whether anything was tried, so Overview counts again: even a failed
    /// change can leave a setting changed halfway.
    pub fn save_members(&mut self, choices: &[(String, bool)]) -> bool {
        let Some((bundle, members)) = self.members.take() else {
            return false;
        };
        let (Some(entries), Some(dir)) =
            (&mut self.entries, fusionpc_core::appsettings::data_dir())
        else {
            return false;
        };
        let saved = bundles::save_members(&SystemRegistry, &dir, entries, &members, choices);
        self.note = Some(bundles::members_saved(&bundle, &saved));
        saved.touched
    }

    /// Carries out the bundle or settings file asked about, after the person said yes, and reads
    /// the settings again so the page shows what Windows now holds. Returns whether anything
    /// changed.
    pub fn run_bundle(&mut self) -> bool {
        if let Some(review) = self.loading.take() {
            let Some(dir) = fusionpc_core::appsettings::data_dir() else {
                return false;
            };
            let outcome = settings_file::load(&review, &SystemRegistry, &dir);
            self.note = Some(settings_file::summary(&outcome));
            self.read_again();
            // A failed one can still have changed a value halfway: the Overview counts again.
            return outcome.changed > 0 || !outcome.failed.is_empty();
        }
        let Some(prompt) = self.prompt.take() else {
            return false;
        };
        let (Some(bundle), Some(dir)) = (
            self.bundles.get(prompt.bundle),
            fusionpc_core::appsettings::data_dir(),
        ) else {
            return false;
        };
        let outcome = bundles::run(&prompt.plan, prompt.action, &SystemRegistry, &dir);
        self.note = Some(bundles::summary(bundle, &outcome));
        self.read_again();
        outcome.changed > 0 || !outcome.failed.is_empty()
    }

    /// Reads every setting again after several changed at once, keeping what each started as.
    fn read_again(&mut self) {
        let fresh = optimizations::read();
        self.entries = Some(match &self.entries {
            Some(old) => optimizations::carry_over(old, fresh),
            None => fresh,
        });
    }

    /// The bundles: each with how much of it is on and the buttons that do something.
    fn bundles_section(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        states: &[(&'static str, State)],
        can: bool,
    ) -> Option<Action> {
        let ink = Ink::new(t.text, t.window);
        // The picker answers on a later frame; what it chose is said where a bundle's result is.
        let mut load_asked = None;
        match self.picker.chosen() {
            Some(Ok(path)) if self.saving => {
                // Read now, not the page's list: a setting may have changed since it was read.
                let now = optimizations::states(&optimizations::read());
                self.note = Some(save_file(&path, &now));
            }
            Some(Ok(path)) => match settings_file::read(&path) {
                Ok(file) => {
                    let build = fusionpc_core::system::read_here().build;
                    let review =
                        settings_file::review(&file, &SystemRegistry, build, self.elevated);
                    load_asked = Some(load_question(&review));
                    self.loading = Some(review);
                    self.prompt = None;
                    self.note = None;
                }
                Err(why) => self.note = Some(why),
            },
            Some(Err(why)) => self.note = Some(format!("Windows' picker did not open: {why}")),
            None => {}
        }
        ui.add_space(20.0);
        text.label(ui, "Bundles", Role::BodyStrong, ink, None);
        ui.add_space(8.0);
        // The note's line is kept while there is no note, so the bundles below never move when
        // one comes or goes.
        match &self.note {
            Some(note) => {
                text.label(ui, note, Role::Body, ink, Some(ui.available_width()));
            }
            None => {
                let line = text.measure(ui.ctx(), "Ag", Role::Body, ink, None).y;
                ui.allocate_exact_size(
                    eframe::egui::vec2(ui.available_width(), line),
                    eframe::egui::Sense::hover(),
                );
            }
        }
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = row::SPACING;
        let mut asked = None;
        let mut details = None;
        for (index, bundle) in self.bundles.iter().enumerate() {
            let (on, total) = bundles::counts_in(bundle, states.iter().copied());
            let status = format!("{on} of {total} on");
            let actions = bundles::actions(bundle.can_apply(), on, total);
            Row::new(bundle.glyph(), bundle.name(), bundle.description())
                .status(&status)
                .show(ui, text, t, |ui, text| {
                    // Laid out from the right: the last button first.
                    for &(action, works) in actions.iter().rev() {
                        let verb = bundles::verb(bundle, action);
                        // "Apply Quieter Windows", not just "Apply", for a screen reader.
                        let said = format!("{verb} {}", bundle.name());
                        let mut button = Button::new(verb).spoken(&said).enabled(can && works);
                        if action == bundles::Action::Apply {
                            button = button.accent();
                        }
                        if button.show(ui, text, t).clicked() {
                            asked = Some((index, action));
                        }
                    }
                    // Left of Apply and Undo, as Details sits left of each optimization's switch;
                    // it only shows, so it works even while the buttons cannot.
                    let said = format!("{} details", bundle.name());
                    if Button::new("Details")
                        .spoken(&said)
                        .show(ui, text, t)
                        .clicked()
                    {
                        details = Some(index);
                    }
                });
        }
        // Save and Load: Load writes to the registry, so it needs what the bundles need; Save
        // only reads, and is held only while the picker is open.
        let picking = self.picker.open_now();
        let (mut save, mut load) = (false, false);
        Row::new(
            "\u{E74E}",
            "Settings file",
            "Save which optimizations are on to a file, or switch on the ones a saved file names on this PC or another. Loading never switches anything off.",
        )
        .show(ui, text, t, |ui, text| {
            load = Button::new("Load")
                .spoken("Load a settings file")
                .enabled(can && !picking)
                .show(ui, text, t)
                .clicked();
            save = Button::new("Save")
                .spoken("Save a settings file")
                .enabled(!picking)
                .show(ui, text, t)
                .clicked();
        });
        if save || load {
            self.saving = save;
            self.note = None;
            let (kind, title) = if save {
                let kind = Kind::Save {
                    name: "My optimizations.fusionpc.json",
                    label: FILE_LABEL,
                    pattern: FILE_PATTERN,
                };
                (kind, "Save the optimizations that are on")
            } else {
                let kind = Kind::Typed {
                    label: FILE_LABEL,
                    pattern: FILE_PATTERN,
                };
                (kind, "Load a settings file")
            };
            self.picker.open(ui.ctx(), kind, title);
        }
        if let Some(question) = load_asked {
            return Some(Action::Ask(question));
        }
        if let Some(bundle) = details.and_then(|i| self.bundles.get(i)).copied() {
            let entries = self.entries.as_deref().unwrap_or_default();
            let can_keep_undo = fusionpc_core::appsettings::data_dir().is_some();
            let contents = bundles::contents(&bundle, entries, self.elevated, can_keep_undo);
            let question = contents_question(&contents);
            if contents.members.is_empty() {
                return Some(Action::Details(question));
            }
            self.members = Some((
                bundle,
                contents.members.iter().map(|m| (m.id, m.on)).collect(),
            ));
            self.note = None;
            return Some(Action::Members(question));
        }
        let (index, action) = asked?;
        let bundle = self.bundles.get(index)?;
        let build = fusionpc_core::system::read_here().build;
        let plan = bundles::plan(bundle, action, &SystemRegistry, build, self.elevated);
        let prompt = Prompt {
            bundle: index,
            action,
            plan,
        };
        let question = question(bundle, &prompt);
        self.prompt = Some(prompt);
        self.loading = None;
        self.note = None;
        Some(Action::Ask(question))
    }

    /// Draws the page: every group, or only `group`. Returns what to do, and whether a setting
    /// changed (so the Overview checks again).
    pub fn show(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        group: Option<&str>,
    ) -> (Option<Action>, bool) {
        if self.entries.is_none() {
            // Reading the registry is instant, so it happens here, not on a thread.
            self.entries = Some(optimizations::read());
            self.elevated = fusionpc_win::is_elevated() == Some(true);
        }
        let focused = ui.ctx().input(|i| i.focused);
        if focused
            && !self.focused
            && let Some(entries) = &mut self.entries
        {
            optimizations::refresh_locks(entries);
        }
        self.focused = focused;
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let undo_dir = fusionpc_core::appsettings::data_dir();
        let elevated = self.elevated;
        let Some(entries) = &mut self.entries else {
            return (None, false);
        };
        let awaited = crate::widgets::highlight::awaited(ui.ctx());
        let (in_group, shown, show) = rows(entries, group, self.show, awaited.as_deref());
        self.show = show;
        let subset: Vec<Entry> = in_group.iter().map(|&i| entries[i].clone()).collect();
        text.label(
            ui,
            &optimizations::subtitle(&subset),
            Role::Body,
            ink,
            Some(wrap),
        );
        if group.is_some() {
            let said = "Changes show after you sign out or restart Explorer. FusionPC never restarts it for you.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
        }
        if undo_dir.is_none() {
            let said = "Windows does not say where FusionPC keeps its files, so it cannot keep what a switch replaces; the switches are off.";
            text.label(
                ui,
                said,
                Role::Body,
                Ink::new(t.caution, ground),
                Some(wrap),
            );
        }
        let mut action = None;
        if optimizations::offers_admin(&subset, elevated) {
            let said = "A few settings change the whole PC and need administrator rights.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            ui.add_space(8.0);
            if Button::new("Run as administrator")
                .shield(true)
                .show(ui, text, t)
                .clicked()
            {
                action = Some(Action::RunAsAdmin);
            }
        }
        crate::widgets::body(ui, |ui| {
            if group.is_none() {
                let states = optimizations::states(self.entries.as_deref().unwrap_or_default());
                if let Some(asked) = self.bundles_section(ui, text, t, &states, undo_dir.is_some())
                {
                    action = Some(asked);
                }
            }
            if group.is_none() {
                ui.add_space(20.0);
                let labels: Vec<&str> = Show::ALL.iter().map(|s| s.label()).collect();
                DropDown::new("optimizations-risk", &mut self.show, &labels)
                    .name("Show risks")
                    .width(200.0)
                    .show(ui, text, t);
                if shown.is_empty() {
                    ui.add_space(8.0);
                    let said = "No settings at this risk.";
                    text.label(ui, said, Role::Body, quiet, Some(wrap));
                }
            }
            let Some(entries) = &mut self.entries else {
                return (action, false);
            };
            let mut switched = None;
            let mut details = None;
            let mut last_group = "";
            for &index in &shown {
                let entry = &entries[index];
                if group.is_none() && entry.group != last_group {
                    last_group = &entry.group;
                    ui.add_space(20.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let glyph = group_glyph(&entry.group);
                        text.label(ui, glyph, Role::Icon, ink, None);
                        text.label(ui, &entry.group, Role::BodyStrong, ink, None);
                    });
                    ui.add_space(8.0);
                } else if shown.first() == Some(&index) {
                    ui.add_space(16.0);
                }
                ui.spacing_mut().item_spacing.y = row::SPACING;
                let can = optimizations::can_change(entry, elevated, undo_dir.is_some());
                // Partly on shows on (with "Partly on" beside it), so it can be switched off.
                let mut on = entry.state != State::Off;
                let detail = optimizations::detail(entry);
                let said = status(entry);
                let mut row =
                    Row::new(group_glyph(&entry.group), &entry.name, &detail).status(&said);
                if warns(entry) {
                    row = row.status_color(t.caution);
                }
                let (_, (response, asked)) = row.show(ui, text, t, |ui, text| {
                    // Laid out from the right: the switch, then Details.
                    let response = Toggle::new(&mut on, "")
                        .name(&entry.name)
                        .enabled(can)
                        .show(ui, text, t);
                    // A word, not an icon: an ⓘ here would read as a tooltip.
                    let said = format!("{} details", entry.name);
                    let asked = Button::new("Details")
                        .spoken(&said)
                        .show(ui, text, t)
                        .clicked();
                    (response, asked)
                });
                if response.changed() {
                    switched = Some((index, on));
                }
                if asked {
                    details = Some(index);
                }
            }
            if let Some(entry) = details.and_then(|i| entries.get(i)) {
                let q = details_question(entry, &SystemRegistry, undo_dir.as_deref());
                action = Some(Action::Details(q));
            }
            let mut changed = false;
            if let (Some((index, on)), Some(dir)) = (switched, &undo_dir) {
                optimizations::set(&SystemRegistry, dir, entries, index, on);
                changed = true;
            }
            (action, changed)
        })
    }
}

/// What the page lists, by index into `entries`: the settings of `group` (every one when `None`),
/// then those of them at the risks the drop-down's choice `show` admits. Taskbar and Start (a
/// group) has no Caution or Moderate settings, so it has no drop-down and lists them all. The
/// setting a search chose (`awaited`, its title) is listed whatever the drop-down says: the
/// drop-down goes back to every risk. Returns the group's settings, those listed, and the choice.
fn rows(
    entries: &[Entry],
    group: Option<&str>,
    show: usize,
    awaited: Option<&str>,
) -> (Vec<usize>, Vec<usize>, usize) {
    let in_group: Vec<usize> = (0..entries.len())
        .filter(|&i| group.is_none_or(|g| entries[i].group == g))
        .collect();
    let choice = |show: usize| Show::ALL.get(show).copied().unwrap_or_default();
    let hidden = |i: usize| !choice(show).admits(entries[i].risk);
    let show = match awaited {
        Some(title)
            if in_group
                .iter()
                .any(|&i| entries[i].name == title && hidden(i)) =>
        {
            0
        }
        _ => show,
    };
    let risks = if group.is_none() {
        choice(show)
    } else {
        Show::Everything
    };
    let shown = in_group
        .iter()
        .copied()
        .filter(|&i| risks.admits(entries[i].risk))
        .collect();
    (in_group, shown, show)
}

/// Writes the settings file for what is on and says what happened, as a bundle's result is said.
fn save_file(path: &std::path::Path, states: &[(&'static str, State)]) -> String {
    let today = fusionpc_core::dates::Date::local(std::time::SystemTime::now());
    let build = fusionpc_core::system::read_here().build;
    let (file, partly) = settings_file::current(states.iter().copied(), build, today);
    let name = shown_name(path);
    // Windows' save picker already asked before replacing a file that was there.
    match settings_file::write(path, &file, true) {
        Ok(()) => {
            let count = file.optimizations.len();
            let mut said = format!(
                "Settings file: saved {count} {} that {} on to {name}.",
                if count == 1 {
                    "optimization"
                } else {
                    "optimizations"
                },
                if count == 1 { "is" } else { "are" },
            );
            if partly > 0 {
                said.push_str(&format!(" Left out {partly} only partly on."));
            }
            said
        }
        Err(e) => format!("Settings file: {name} could not be written: {e}."),
    }
}

/// A file's name as the note says it: long ones shortened in the middle, so the note stays the
/// one line the page keeps for it.
fn shown_name(path: &std::path::Path) -> String {
    const LONGEST: usize = 40;
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= LONGEST {
        return name;
    }
    let half = (LONGEST - 1) / 2;
    let head: String = chars.iter().take(half).collect();
    let tail: String = chars.iter().skip(chars.len() - half).collect();
    format!("{head}…{tail}")
}

/// The question before a settings file switches settings on; with nothing to switch on it only
/// says why.
fn load_question(review: &Review) -> Question {
    let mut lines = review.lines();
    if !review.changes_anything() {
        lines.push("Nothing to switch on.".to_string());
    }
    Question {
        title: "Load a settings file".to_string(),
        lines,
        notes: vec![
            "Nothing is switched off. What each one replaces is saved first, so its switch puts it back."
                .to_string(),
        ],
        yes: review
            .changes_anything()
            .then(|| "Switch on".to_string()),
        // It writes to the registry: Cancel is the default button.
        final_step: true,
        ..Question::default()
    }
}

/// The question before a bundle changes settings; with nothing to change it only says so.
fn question(bundle: &Bundle, prompt: &Prompt) -> Question {
    let (title, lines) = bundles::prompt_lines(bundle, prompt);
    Question {
        title,
        lines,
        yes: (!prompt.plan.change.is_empty())
            .then(|| bundles::verb(bundle, prompt.action).to_string()),
        ..Question::default()
    }
}

/// A bundle's Details: a box per optimization it can switch here, and Save changes when there is
/// any. Saving writes to the registry, so Cancel is the default button.
fn contents_question(contents: &bundles::Contents) -> Question {
    Question {
        title: contents.title.clone(),
        lines: contents.lines.clone(),
        choices: contents
            .members
            .iter()
            .map(|m| (m.label.clone(), m.on))
            .collect(),
        choices_optional: true,
        notes: contents.notes.clone(),
        yes: (!contents.members.is_empty()).then(|| "Save changes".to_string()),
        final_step: true,
        ..Question::default()
    }
}

/// What a setting changes, as a dialog with only Close: each registry value, what is there now
/// and what switching it off puts back. A setting of the person's own while FusionPC runs as
/// another account says only why it cannot be shown.
fn details_question(
    entry: &Entry,
    reg: &dyn Registry,
    undo_dir: Option<&std::path::Path>,
) -> Question {
    let lines = match tweaks::find(entry.id) {
        Some(tweak) if !entry.elsewhere => {
            let mut lines = vec![entry.description.clone()];
            lines.extend(tweaks::what_changes(reg, tweak, undo_dir).lines());
            lines
        }
        _ => vec![optimizations::detail(entry)],
    };
    Question {
        title: entry.name.clone(),
        lines,
        ..Question::default()
    }
}

/// What a setting says beside its switch: that FusionPC does not recommend it, or else its risk
/// (nothing for Safe), then that it waits for a sign-out or is only partly on. The risk stays
/// while a setting waits or is partly on.
fn status(entry: &Entry) -> String {
    let risk = if optimizations::warning(entry).is_some() {
        "Not recommended"
    } else {
        optimizations::risk_status(entry.risk)
    };
    let now = if entry.restart_pending {
        optimizations::finish_words(
            optimizations::finish(entry.id).unwrap_or(fusionpc_core::tweaks::Finish::SignOut),
        )
    } else if entry.state == State::Partly {
        "Partly on"
    } else {
        ""
    };
    match (risk.is_empty(), now.is_empty()) {
        (true, _) => now.to_string(),
        (false, true) => risk.to_string(),
        (false, false) => format!("{risk} \u{b7} {now}"),
    }
}

/// Whether the status is drawn in the caution colour: Not recommended or Caution, whatever else
/// it says.
fn warns(entry: &Entry) -> bool {
    optimizations::warning(entry).is_some() || entry.risk == Risk::Caution
}

/// The Segoe Fluent Icons glyph for a group; a group without its own gets the settings one.
fn group_glyph(group: &str) -> &'static str {
    match group {
        "Explorer" => "\u{E8B7}",
        "Speed" => "\u{E945}",
        "Privacy" => "\u{E72E}",
        "Taskbar" => "\u{E7C4}",
        "Gaming" => "\u{E7FC}",
        "Notifications" => "\u{E7E7}",
        "Behaviour" => "\u{E713}",
        "AI" => "\u{E99A}",
        "Updates" => "\u{E895}",
        _ => "\u{E9E9}",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fusionpc_core::registry::{Hive, Value, View};

    #[test]
    fn a_bundle_s_details_make_cancel_the_default_button() {
        let contents = bundles::Contents {
            title: "What is in Quieter Windows".to_string(),
            members: vec![bundles::Member {
                id: "faster-menus",
                label: "Faster menus".to_string(),
                on: true,
            }],
            ..bundles::Contents::default()
        };
        let q = contents_question(&contents);
        assert_eq!(q.yes.as_deref(), Some("Save changes"));
        assert_eq!(q.choices, [("Faster menus".to_string(), true)]);
        assert!(q.final_step, "saving writes to the registry");
        let only_notes = contents_question(&bundles::Contents::default());
        assert!(only_notes.yes.is_none(), "nothing to save, only Close");
    }

    /// Where the bundles section ends, drawn once with `note`.
    fn bundles_end(note: Option<&str>) -> f32 {
        use eframe::egui::{Context, RawInput, Rect, pos2, vec2};
        let ctx = Context::default();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let mut text = Text::new();
        let mut page = OptimizationsPage {
            note: note.map(str::to_string),
            ..OptimizationsPage::default()
        };
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 900.0))),
            ..Default::default()
        };
        let mut end = 0.0;
        let mut out = ctx.run_ui(input, |ui| {
            let _ = page.bundles_section(ui, &mut text, &t, &[], true);
            end = ui.cursor().min.y;
        });
        // No renderer here takes the text textures; dropping them unread is the point.
        out.textures_delta.clear();
        end
    }

    #[test]
    fn the_bundles_do_not_move_when_the_note_comes_or_goes() {
        let without = bundles_end(None);
        assert!(without > 0.0);
        assert_eq!(bundles_end(Some("Quieter Windows: 6 changed.")), without);
    }

    #[test]
    fn every_group_in_the_catalog_has_its_own_icon_and_taskbar_is_one() {
        let general = group_glyph("no such group");
        for tweak in tweaks::all() {
            assert_ne!(group_glyph(tweak.group), general, "{}", tweak.group);
        }
        assert!(tweaks::all().iter().any(|t| t.group == TASKBAR_GROUP));
    }

    #[test]
    fn loading_a_settings_file_asks_only_when_something_would_switch_on() {
        let mut review = Review::default();
        review.already_on.push("Show file extensions");
        review.unknown.push("gone-since-0-3".to_string());
        let nothing = load_question(&review);
        assert_eq!(nothing.yes, None, "only Close when nothing would change");
        assert_eq!(
            nothing.lines.last().map(String::as_str),
            Some("Nothing to switch on.")
        );
        review.plan.change.push("hide-task-view");
        review.plan.names.push("Hide the Task View button");
        let asked = load_question(&review);
        assert_eq!(asked.yes.as_deref(), Some("Switch on"));
        assert_eq!(
            asked.lines.first().map(String::as_str),
            Some("Will switch on (1):")
        );
        assert!(
            asked
                .notes
                .iter()
                .any(|n| n.starts_with("Nothing is switched off."))
        );
        assert!(
            asked.final_step,
            "it writes to the registry: Cancel is the default"
        );
    }

    #[test]
    fn saving_writes_what_is_on_and_says_so_in_one_short_line() {
        let dir = std::env::temp_dir().join(format!("fusionpc-app-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch folder");
        let path = dir.join("mine.fusionpc.json");
        let states = [
            ("taskbar-no-badges", State::On),
            ("no-sign-in-blur", State::Partly),
            ("hide-task-view", State::On),
        ];
        assert_eq!(
            save_file(&path, &states),
            "Settings file: saved 2 optimizations that are on to mine.fusionpc.json. Left out 1 only partly on."
        );
        let saved = settings_file::read(&path).expect("read back");
        assert_eq!(saved.optimizations, ["taskbar-no-badges", "hide-task-view"]);
        let one = save_file(&path, &states[..1]);
        assert!(one.contains("saved 1 optimization that is on"), "{one}");
        let missing = save_file(&dir.join("no-such-folder").join("x.fusionpc.json"), &states);
        assert!(missing.contains("could not be written"), "{missing}");
        let long = std::path::Path::new(&"a".repeat(100)).with_extension("fusionpc.json");
        let shown = shown_name(&long);
        assert_eq!(shown.chars().count(), 39);
        assert!(
            shown.contains('…') && shown.ends_with(".fusionpc.json"),
            "{shown}"
        );
    }

    #[test]
    fn a_bundle_question_goes_ahead_only_when_something_would_change() {
        let all = bundles::all();
        let bundle = all.first().expect("a bundle");
        let mut prompt = Prompt {
            bundle: 0,
            action: bundles::Action::Apply,
            plan: bundles::Plan::default(),
        };
        let nothing = question(bundle, &prompt);
        assert_eq!(nothing.yes, None);
        assert!(nothing.lines.iter().any(|l| l == "Nothing would change."));
        prompt.plan.change.push("some-id");
        prompt.plan.names.push("Some setting");
        let something = question(bundle, &prompt);
        assert_eq!(something.yes.as_deref(), Some("Apply"));
        assert!(something.title.ends_with('?'));
    }

    #[test]
    fn the_status_says_the_most_pressing_thing() {
        let tweak = tweaks::all().first().expect("a tweak");
        let mut entry = Entry {
            id: tweak.id,
            error: None,
            name: "Game Mode".into(),
            description: "Gives games priority.".into(),
            note: None,
            group: "Gaming".into(),
            risk: tweak.risk,
            state: State::Partly,
            needs_admin: false,
            restart_pending: false,
            started_as: State::Off,
            elsewhere: false,
            locked: false,
        };
        entry.risk = Risk::Safe;
        let warned = tweak.warning.is_some();
        let before = if warned {
            "Not recommended \u{b7} "
        } else {
            ""
        };
        assert_eq!(status(&entry), format!("{before}Partly on"));
        entry.restart_pending = true;
        let words = optimizations::finish_words(
            optimizations::finish(entry.id).unwrap_or(fusionpc_core::tweaks::Finish::SignOut),
        );
        assert_eq!(status(&entry), format!("{before}{words}"));
        entry.restart_pending = false;
        entry.risk = tweak.risk;
        entry.state = State::On;
        let expected = if tweak.warning.is_some() {
            "Not recommended"
        } else {
            optimizations::risk_status(tweak.risk)
        };
        assert_eq!(status(&entry), expected);
        entry.risk = Risk::Moderate;
        if tweak.warning.is_none() {
            assert_eq!(status(&entry), "Moderate");
            assert!(!warns(&entry));
            entry.risk = Risk::Caution;
            assert_eq!(status(&entry), "Caution");
            assert!(warns(&entry));
            entry.risk = Risk::Safe;
            assert_eq!(status(&entry), "");
        }
    }

    #[test]
    fn caution_stays_while_a_setting_waits_or_is_partly_on() {
        let tweak = tweaks::all()
            .iter()
            .find(|t| t.risk == Risk::Caution && t.warning.is_none())
            .or_else(|| tweaks::all().iter().find(|t| t.risk == Risk::Caution))
            .expect("a Caution tweak");
        let mut entry = entry("Hardware clock in UTC", "Speed", Risk::Caution);
        entry.id = tweak.id;
        let risk = if tweak.warning.is_some() {
            "Not recommended"
        } else {
            "Caution"
        };
        entry.state = State::On;
        entry.restart_pending = true;
        let words = optimizations::finish_words(
            optimizations::finish(entry.id).unwrap_or(fusionpc_core::tweaks::Finish::SignOut),
        );
        assert_eq!(status(&entry), format!("{risk} \u{b7} {words}"));
        assert!(warns(&entry));
        entry.restart_pending = false;
        entry.state = State::Partly;
        assert_eq!(status(&entry), format!("{risk} \u{b7} Partly on"));
        assert!(warns(&entry));
    }

    fn entry(name: &str, group: &str, risk: Risk) -> Entry {
        Entry {
            id: "x",
            error: None,
            name: name.into(),
            description: String::new(),
            note: None,
            group: group.into(),
            risk,
            state: State::Off,
            needs_admin: false,
            restart_pending: false,
            started_as: State::Off,
            elsewhere: false,
            locked: false,
        }
    }

    /// A registry that holds nothing and refuses every write.
    struct Empty;

    impl Registry for Empty {
        fn subkeys(&self, _: Hive, _: View, _: &str) -> std::io::Result<Vec<String>> {
            Ok(Vec::new())
        }
        fn values(&self, _: Hive, _: View, _: &str) -> std::io::Result<Vec<(String, Value)>> {
            Ok(Vec::new())
        }
        fn get(&self, _: Hive, _: View, _: &str, _: &str) -> std::io::Result<Option<Value>> {
            Ok(None)
        }
        fn set(&self, _: Hive, _: View, _: &str, _: &str, _: &Value) -> std::io::Result<()> {
            Err(std::io::Error::other("read only"))
        }
        fn delete_value(&self, _: Hive, _: View, _: &str, _: &str) -> std::io::Result<()> {
            Err(std::io::Error::other("read only"))
        }
        fn delete_key(&self, _: Hive, _: View, _: &str) -> std::io::Result<()> {
            Err(std::io::Error::other("read only"))
        }
    }

    #[test]
    fn the_drop_down_narrows_the_list_but_never_hides_what_a_search_chose() {
        let entries = [
            entry("Show seconds", "Taskbar", Risk::Cosmetic),
            entry("Faster menus", "Speed", Risk::Safe),
            entry("No Fast startup", "Speed", Risk::Moderate),
            entry("Clock in UTC", "Speed", Risk::Caution),
        ];
        let safe = Show::ALL
            .iter()
            .position(|s| *s == Show::SafeOnly)
            .expect("safe");
        let no_caution = Show::ALL
            .iter()
            .position(|s| *s == Show::NoCaution)
            .expect("no caution");
        // Every risk lists every setting.
        assert_eq!(
            rows(&entries, None, 0, None),
            (vec![0, 1, 2, 3], vec![0, 1, 2, 3], 0)
        );
        assert_eq!(rows(&entries, None, safe, None).1, [0, 1]);
        assert_eq!(rows(&entries, None, no_caution, None).1, [0, 1, 2]);
        // A choice past the list is every risk.
        assert_eq!(rows(&entries, None, 99, None).1, [0, 1, 2, 3]);
        // A search that chose a hidden setting brings back every risk; one already listed changes nothing.
        assert_eq!(
            rows(&entries, None, safe, Some("Clock in UTC")),
            (vec![0, 1, 2, 3], vec![0, 1, 2, 3], 0)
        );
        assert_eq!(rows(&entries, None, safe, Some("Faster menus")).2, safe);
        assert_eq!(rows(&entries, None, safe, Some("Not a setting")).2, safe);
        // A group's page has no drop-down: all of its settings, whatever was chosen elsewhere.
        assert_eq!(
            rows(&entries, Some("Taskbar"), safe, None),
            (vec![0], vec![0], safe)
        );
        assert_eq!(rows(&entries, Some("Speed"), safe, None).1, [1, 2, 3]);
    }

    #[test]
    fn details_say_each_value_unless_the_setting_belongs_to_another_account() {
        let tweak = tweaks::find("show-file-extensions").expect("tweak");
        let mut entry = optimizations::read()
            .into_iter()
            .find(|e| e.id == tweak.id)
            .expect("listed");
        let q = details_question(&entry, &Empty, None);
        assert_eq!(q.title, tweak.name);
        assert_eq!(q.yes, None, "only Close");
        assert_eq!(q.lines.first(), Some(&entry.description));
        assert!(
            q.lines
                .iter()
                .any(|l| l.contains(r"Explorer\Advanced\HideFileExt: sets 0, now not set")),
            "{:?}",
            q.lines
        );
        entry.elsewhere = true;
        let q = details_question(&entry, &Empty, None);
        assert_eq!(q.lines, [optimizations::detail(&entry)]);
    }
}
