//! Startup apps: what starts with Windows (`fusionpc_core::startup`), slowest first by Windows'
//! own start-up log (`fusionpc_core::boot`), each with its icon and a switch. A switch records the
//! choice in `StartupApproved`, as Task Manager does; nothing is deleted, and it switches back
//! the same way. "Turn off the slow ones" asks first (the one question dialog), then switches
//! off every app that is on and that Windows says slows the start, leaving the antivirus and a
//! virtual machine's tools alone.
//!
//! A registry item can also be removed, after the question; a copy is kept first
//! (`startup::remove_kept`) and "Removed from startup" puts it back exactly.
//!
//! The list and the log are read in the background when the page first opens; the log takes a
//! few seconds and fills the times in when it arrives.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Ui};
use fusionpc_core::boot::{self, BootState};
use fusionpc_core::describe::plural;
use fusionpc_core::registry::{Registry, SystemRegistry};
use fusionpc_core::scan::system_env;
use fusionpc_core::startup::{self, StartupEntry};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, Question, Row, Toggle, row};

/// The key the stand-in icon is kept under; no item's key looks like it.
const GENERIC: &str = "*generic*";

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`StartupPage::answered`].
    Ask(Question),
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
}

enum Arrived {
    Entries(Vec<StartupEntry>),
    Icon(String, ColorImage),
    Boot(BootState),
}

/// What a yes to the page's question does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pending {
    TurnOffSlow,
    /// Remove the item with this key.
    Remove(String),
}

#[derive(Default)]
pub struct StartupPage {
    entries: Option<Vec<StartupEntry>>,
    boot: BootState,
    /// The order the rows show in, settled when the list or the start times arrive and kept
    /// while the page is open, so a row switched off stays under the pointer.
    shown: Vec<usize>,
    icons: HashMap<String, TextureHandle>,
    reading: Option<Receiver<Arrived>>,
    elevated: bool,
    /// Why switching an item failed, by its key.
    errors: HashMap<String, String>,
    /// What "Turn off the slow ones" did.
    note: Option<String>,
    /// The sections under the startup apps: services that can wait, other programs' tasks and
    /// services.
    background: crate::background::Sections,
    /// The question asked, for when the answer is yes.
    pending: Option<Pending>,
    /// The items removed here whose copy is kept, with the file each is in.
    removed: Vec<(startup::Removed, PathBuf)>,
}

/// Whether an item can be removed for good (a registry item; a Startup folder's file and a Store
/// app's task are only switched off).
fn removable(entry: &StartupEntry) -> bool {
    !entry.source.is_folder() && entry.source != startup::Source::StoreTask
}

/// An item's key: where it is registered and its name, which together are unique.
fn key(entry: &StartupEntry) -> String {
    format!("{}\u{1}{}", entry.source.label(), entry.name)
}

impl StartupPage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.background.running_now()
    }

    fn read(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        self.elevated = fusionpc_win::is_elevated() == Some(true);
        let elevated = self.elevated;
        self.removed = startup::all_removed();
        // Removed items keep their program's icon under Removed from startup.
        let removed: Vec<StartupEntry> =
            self.removed.iter().map(|(r, _)| r.entry.clone()).collect();
        let list_ctx = ctx.clone();
        let list_send = send.clone();
        std::thread::spawn(move || {
            let entries = startup::list(&SystemRegistry, &system_env);
            let _ = list_send.send(Arrived::Entries(entries.clone()));
            list_ctx.request_repaint();
            let picture = |icon: fusionpc_win::icon::Icon| {
                let size = [icon.width as usize, icon.height as usize];
                (icon.rgba.len() == size[0] * size[1] * 4)
                    .then(|| ColorImage::from_rgba_unmultiplied(size, &icon.rgba))
            };
            if let Some(image) = fusionpc_win::icon::generic_program_icon()
                .ok()
                .and_then(picture)
            {
                let _ = list_send.send(Arrived::Icon(GENERIC.to_string(), image));
            }
            for entry in entries.iter().chain(&removed) {
                let image = startup::executable(entry, &system_env, &|p: &Path| p.is_file())
                    .and_then(|path| fusionpc_win::icon::file_icon(&path).ok())
                    .and_then(picture);
                if let Some(image) = image {
                    let _ = list_send.send(Arrived::Icon(key(entry), image));
                    list_ctx.request_repaint();
                }
            }
        });
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(Arrived::Boot(boot::read_state(elevated)));
            ctx.request_repaint();
        });
        self.boot = BootState::Reading;
        self.reading = Some(receive);
    }

    /// Does what the question asked about, after the person said yes. Returns whether anything
    /// changed.
    pub fn answered(&mut self) -> bool {
        match self.pending.take() {
            Some(Pending::TurnOffSlow) => self.turn_off_slow(),
            Some(Pending::Remove(item_key)) => self.remove(&item_key),
            None => false,
        }
    }

    /// Removes the item with this key for good, keeping a copy first.
    fn remove(&mut self, item_key: &str) -> bool {
        let Some(entries) = &mut self.entries else {
            return false;
        };
        let Some(at) = entries.iter().position(|e| key(e) == item_key) else {
            return false;
        };
        let Some(entry) = entries.get(at).cloned() else {
            return false;
        };
        let done = startup::file_for(entry.source).and_then(|file| {
            startup::remove_kept(&SystemRegistry, &entry, &file, SystemTime::now())
        });
        match done {
            Ok(_) => {
                entries.remove(at);
                self.shown.clear();
                self.errors.remove(item_key);
                self.note = Some(format!(
                    "Removed {}. Put back, under Removed from startup, restores it.",
                    entry.name
                ));
                self.removed = startup::all_removed();
                true
            }
            Err(e) => {
                self.errors
                    .insert(item_key.to_string(), format!("Could not remove it: {e}"));
                false
            }
        }
    }

    /// Puts a removed item back and reads the list again.
    fn put_back(&mut self, at: usize) -> bool {
        let Some((removed, file)) = self.removed.get(at).cloned() else {
            return false;
        };
        let protected = fusionpc_core::regclean::is_protected_backup(&file);
        let done = startup::put_back(
            &SystemRegistry,
            &file,
            removed.entry.source,
            &removed.entry.name,
            protected,
        );
        self.removed = startup::all_removed();
        match done {
            Ok(entry) => {
                self.entries = Some(startup::list(&SystemRegistry, &system_env));
                self.shown.clear();
                self.note = Some(format!("{} starts with Windows again.", entry.name));
                true
            }
            Err(e) => {
                self.note = Some(format!("Could not put {} back: {e}", removed.entry.name));
                false
            }
        }
    }

    fn take_in(&mut self, ctx: &egui::Context) {
        let Some(reading) = &self.reading else {
            return;
        };
        while let Ok(arrived) = reading.try_recv() {
            match arrived {
                Arrived::Entries(entries) => {
                    self.entries = Some(entries);
                    self.shown.clear();
                }
                Arrived::Icon(key, image) => {
                    let texture =
                        ctx.load_texture(format!("startup-{key}"), image, TextureOptions::LINEAR);
                    self.icons.insert(key, texture);
                }
                Arrived::Boot(state) => {
                    self.boot = state;
                    self.shown.clear();
                }
            }
        }
    }

    /// Switches off every slow app that can be changed, after the person said yes. Returns
    /// whether anything changed.
    pub fn turn_off_slow(&mut self) -> bool {
        let Some(entries) = &mut self.entries else {
            return false;
        };
        let (off, failed) = turn_off(
            &SystemRegistry,
            entries,
            &self.boot,
            self.elevated,
            SystemTime::now(),
        );
        for (key, why) in &failed {
            self.errors.insert(key.clone(), why.clone());
        }
        self.note = Some(match (off, failed.len()) {
            (0, 0) => "Nothing was switched off.".to_string(),
            (n, 0) => format!(
                "Switched off {}. Windows starts faster from the next start.",
                plural(n, "app", "apps")
            ),
            (n, f) => format!(
                "Switched off {}; {} could not be changed.",
                plural(n, "app", "apps"),
                plural(f, "app", "apps")
            ),
        });
        off > 0
    }

    /// Draws the page. Returns a question to ask, and whether a switch changed something (so the
    /// Overview checks again).
    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> (Option<Action>, bool) {
        if self.reading.is_none() {
            self.read(ui.ctx());
        }
        self.take_in(ui.ctx());
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let Some(entries) = &self.entries else {
            let said = "Reading what starts with Windows\u{2026}";
            text.label(ui, said, Role::Body, quiet, None);
            return (None, false);
        };
        let slow = slow(entries, &self.boot, self.elevated);
        text.label(
            ui,
            &summary(entries, &self.boot),
            Role::Body,
            ink,
            Some(wrap),
        );
        let shared = entries.iter().any(|e| e.source.needs_admin());
        let line = boot_and_admin_line(&self.boot, shared, self.elevated);
        text.label(ui, &line, Role::Body, quiet, Some(wrap));
        let mut action = None;
        let unlocks = matches!(self.boot, BootState::NeedsAdmin) || shared;
        if !self.elevated && unlocks {
            ui.add_space(8.0);
            if Button::new("Run as administrator")
                .shield(true)
                .show(ui, text, t)
                .clicked()
            {
                action = Some(Action::RunAsAdmin);
            }
        }
        // Without Windows' times there is nothing to judge slow by.
        let timed = matches!(self.boot, BootState::Ready(_));
        if timed {
            ui.add_space(16.0);
            let label = match slow.len() {
                0 => "Turn off the slow ones".to_string(),
                n => format!("Turn off the slow ones ({n})"),
            };
            if Button::new(&label)
                .accent()
                .enabled(!slow.is_empty())
                .show(ui, text, t)
                .clicked()
            {
                let apps: Vec<(String, u64)> = slow
                    .iter()
                    .filter_map(|&(i, s)| entries.get(i).map(|e| (e.name.clone(), s)))
                    .collect();
                action = Some(Action::Ask(question(&apps)));
                self.pending = Some(Pending::TurnOffSlow);
            }
        }
        if let Some(note) = &self.note {
            ui.add_space(8.0);
            text.label(ui, note, Role::Body, ink, Some(wrap));
        }
        ui.add_space(12.0);
        crate::widgets::body(ui, |ui| {
            let Some(entries) = &self.entries else {
                return (action, false);
            };
            ui.spacing_mut().item_spacing.y = row::SPACING;
            let order = kept_order(&mut self.shown, entries, &self.boot).to_vec();
            let mut switched = None;
            let mut remove = None;
            for index in order {
                let Some(entry) = entries.get(index) else {
                    continue;
                };
                let item_key = key(entry);
                let picture = self
                    .icons
                    .get(&item_key)
                    .or_else(|| self.icons.get(GENERIC))
                    .map(TextureHandle::id);
                let seconds = boot::slowed_by(&self.boot, entry);
                let detail = match self.errors.get(&item_key) {
                    Some(why) => why.clone(),
                    None => detail(entry, seconds, self.elevated),
                };
                let mut on = entry.enabled;
                let can = self.elevated || !entry.source.needs_admin();
                let spoken = format!("Remove {}", entry.name);
                let mut remove_clicked = false;
                let (_, response) = Row::new("\u{E7E8}", &entry.name, &detail)
                    .picture(picture)
                    .show(ui, text, t, |ui, text| {
                        let response = Toggle::new(&mut on, "")
                            .name(&entry.name)
                            .enabled(can)
                            .show(ui, text, t);
                        if removable(entry)
                            && Button::new("Remove")
                                .spoken(&spoken)
                                .enabled(can)
                                .show(ui, text, t)
                                .clicked()
                        {
                            remove_clicked = true;
                        }
                        response
                    });
                if response.changed() {
                    switched = Some((index, on));
                }
                if remove_clicked {
                    remove = Some(entry.clone());
                }
            }
            if let Some(entry) = remove {
                action = Some(Action::Ask(remove_question(&entry)));
                self.pending = Some(Pending::Remove(key(&entry)));
            }
            let mut changed = false;
            if let Some((index, on)) = switched
                && let Some(entries) = &mut self.entries
                && let Some(entry) = entries.get_mut(index)
            {
                let item_key = key(entry);
                match startup::set_enabled(&SystemRegistry, entry, on, SystemTime::now()) {
                    Ok(()) => {
                        entry.enabled = on;
                        self.errors.remove(&item_key);
                        changed = true;
                    }
                    Err(e) => {
                        self.errors
                            .insert(item_key, format!("Could not change it: {e}"));
                    }
                }
                self.note = None;
            }
            if !self.removed.is_empty() {
                ui.add_space(20.0);
                let ink = Ink::new(t.text, t.window);
                text.label(ui, "Removed from startup", Role::BodyStrong, ink, None);
                ui.add_space(8.0);
                let mut back = None;
                for (at, (removed, _)) in self.removed.iter().enumerate() {
                    let entry = &removed.entry;
                    let can = self.elevated || !entry.source.needs_admin();
                    let mut line = format!("{} \u{b7} {}", entry.source.label(), entry.command);
                    if !can {
                        line.push_str(" \u{b7} needs administrator rights to put back");
                    }
                    let spoken = format!("Put back {}", entry.name);
                    let picture = self
                        .icons
                        .get(&key(entry))
                        .or_else(|| self.icons.get(GENERIC))
                        .map(TextureHandle::id);
                    let (_, clicked) = Row::new("\u{E7E8}", &entry.name, &line)
                        .picture(picture)
                        .show(ui, text, t, |ui, text| {
                            Button::new("Put back")
                                .spoken(&spoken)
                                .enabled(can)
                                .show(ui, text, t)
                                .clicked()
                        });
                    if clicked {
                        back = Some(at);
                    }
                }
                if let Some(at) = back {
                    changed |= self.put_back(at);
                }
            }
            let elevated = self.elevated;
            self.background.show(ui, text, t, elevated);
            (action, changed)
        })
    }
}

/// The apps that are on, slow the start by Windows' record, can be changed here, and are not ones
/// that should keep starting: their places in the list, slowest first.
fn slow(entries: &[StartupEntry], boot: &BootState, elevated: bool) -> Vec<(usize, u64)> {
    let mut list: Vec<(usize, u64)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.enabled && startup::needed(e).is_none())
        .filter(|(_, e)| elevated || !e.source.needs_admin())
        .filter_map(|(i, e)| boot::slowed_by(boot, e).map(|s| (i, s)))
        .collect();
    list.sort_by_key(|&(_, s)| std::cmp::Reverse(s));
    list
}

/// Switches off the slow apps (see [`slow`]). Returns how many went off and, for each that did
/// not, its key and why.
fn turn_off(
    reg: &dyn Registry,
    entries: &mut [StartupEntry],
    boot: &BootState,
    elevated: bool,
    now: SystemTime,
) -> (usize, Vec<(String, String)>) {
    let mut off = 0;
    let mut failed = Vec::new();
    for (index, _) in slow(entries, boot, elevated) {
        let Some(entry) = entries.get_mut(index) else {
            continue;
        };
        match startup::set_enabled(reg, entry, false, now) {
            Ok(()) => {
                entry.enabled = false;
                off += 1;
            }
            Err(e) => failed.push((key(entry), format!("Could not change it: {e}"))),
        }
    }
    (off, failed)
}

/// The order kept in `shown`, worked out again only when it no longer fits the list.
fn kept_order<'a>(
    shown: &'a mut Vec<usize>,
    entries: &[StartupEntry],
    boot: &BootState,
) -> &'a [usize] {
    if shown.len() != entries.len() {
        *shown = order(entries, boot);
    }
    shown
}

/// The order the rows show in: the slowest first, then those that are on, then by name.
fn order(entries: &[StartupEntry], boot: &BootState) -> Vec<usize> {
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&i| {
        let e = &entries[i];
        (
            std::cmp::Reverse(boot::slowed_by(boot, e).unwrap_or(0)),
            !e.enabled,
            e.name.to_lowercase(),
        )
    });
    order
}

/// The line over the list: how many start and, once the log is read, what the slow ones cost.
fn summary(entries: &[StartupEntry], boot: &BootState) -> String {
    let on = entries.iter().filter(|e| e.enabled).count();
    let mut line = match (entries.len(), on) {
        (0, _) => return "Nothing starts with Windows.".to_string(),
        (all, on) if all == on => format!("{} start with Windows.", plural(all, "app", "apps")),
        (all, on) => format!(
            "{} can start with Windows; {on} {} on.",
            plural(all, "app", "apps"),
            if on == 1 { "is" } else { "are" }
        ),
    };
    if matches!(boot, BootState::Ready(_)) {
        let slow: Vec<u64> = entries
            .iter()
            .filter(|e| e.enabled && startup::needed(e).is_none())
            .filter_map(|e| boot::slowed_by(boot, e))
            .collect();
        let seconds: u64 = slow.iter().sum();
        line.push(' ');
        line.push_str(&match slow.len() {
            0 => "None of those on slows the start.".to_string(),
            1 => format!("1 of them adds about {seconds} s to the start."),
            n => format!("{n} of them add about {seconds} s to the start."),
        });
    }
    line
}

/// The line about Windows' start-up times and, when FusionPC is not an administrator and that
/// matters, what running as one would unlock: one sentence, not two that both say it.
fn boot_and_admin_line(boot: &BootState, shared: bool, elevated: bool) -> String {
    match (boot, shared && !elevated) {
        (BootState::NeedsAdmin, true) => "Run FusionPC as administrator to see how long each app adds to the start and to switch apps for every account.".to_string(),
        (_, true) => format!(
            "{} Apps for every account can be switched only when FusionPC runs as administrator.",
            boot::boot_line(boot)
        ),
        _ => boot::boot_line(boot),
    }
}

/// The line under an app's name: what it costs, why it should stay, where it is registered and
/// what it runs.
fn detail(entry: &StartupEntry, seconds: Option<u64>, elevated: bool) -> String {
    let mut parts = Vec::new();
    if let Some(s) = seconds {
        parts.push(format!("adds about {s} s to the start"));
    }
    if let Some(needed) = startup::needed(entry) {
        parts.push(needed.reason().to_string());
    }
    parts.push(entry.source.label().to_string());
    if !elevated && entry.source.needs_admin() {
        parts.push("needs administrator rights to change".to_string());
    }
    parts.push(entry.command.clone());
    parts.join(" \u{b7} ")
}

/// The question for switching off these apps, by name and the seconds each adds.
fn question(apps: &[(String, u64)]) -> Question {
    let title = match apps {
        [(name, _)] => format!("Stop {name} starting with Windows?"),
        all => format!(
            "Stop {} starting with Windows?",
            plural(all.len(), "app", "apps")
        ),
    };
    let mut lines = vec!["Windows says these slow the start:".to_string()];
    for (name, seconds) in apps {
        lines.push(format!("{name}: about {seconds} s"));
    }
    let mut question = Question::new(title, lines, "Turn off");
    question.notes = vec![
        "Each one can be switched back on here; nothing is deleted. Open an app yourself when you need it."
            .to_string(),
    ];
    question
}

/// The question before removing an item for good.
fn remove_question(entry: &StartupEntry) -> Question {
    let mut question = Question::new(
        format!("Remove {} from startup?", entry.name),
        vec![
            format!("It runs: {}", entry.command),
            entry.source.label().to_string(),
        ],
        "Remove",
    );
    question.notes = vec![
        "FusionPC keeps a copy: Put back, under Removed from startup on this page, restores it exactly. Switching it off instead keeps it where it is."
            .to_string(),
    ];
    question.final_step = true;
    question
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    use fusionpc_core::boot::BootReport;
    use fusionpc_core::registry::{Hive, Value, View};
    use fusionpc_core::startup::Source;

    fn entry(name: &str, source: Source, enabled: bool) -> StartupEntry {
        StartupEntry {
            name: name.into(),
            command: format!(r"C:\Apps\{name}.exe"),
            source,
            enabled,
        }
    }

    fn report(slow: &[(&str, u64)]) -> BootState {
        BootState::Ready(BootReport {
            boots: Vec::new(),
            slow: slow
                .iter()
                .map(|&(name, seconds)| boot::SlowItem {
                    name: name.into(),
                    seconds,
                    times: 1,
                })
                .collect(),
        })
    }

    #[test]
    fn a_row_switched_off_stays_where_it_was_until_the_list_is_read_again() {
        let mut entries = vec![
            entry("Brave", Source::UserRegistry, false),
            entry("Slack", Source::UserRegistry, true),
        ];
        let boot = BootState::default();
        let mut shown = Vec::new();
        assert_eq!(kept_order(&mut shown, &entries, &boot), [1, 0], "on first");
        entries[1].enabled = false;
        assert_eq!(kept_order(&mut shown, &entries, &boot), [1, 0], "kept");
        shown.clear();
        assert_eq!(
            kept_order(&mut shown, &entries, &boot),
            [0, 1],
            "read again"
        );
    }

    #[test]
    fn the_slow_ones_are_on_changeable_not_needed_and_slowest_first() {
        let entries = vec![
            entry("Chat", Source::UserRegistry, true),
            entry("Sync", Source::UserRegistry, true),
            entry("Old", Source::UserRegistry, false),
            entry("Shared", Source::MachineRegistry, true),
            entry("Quiet", Source::UserRegistry, true),
        ];
        let boot = report(&[("Chat", 2), ("Sync", 6), ("Old", 9), ("Shared", 4)]);
        let picked: Vec<usize> = slow(&entries, &boot, false).iter().map(|s| s.0).collect();
        assert_eq!(
            picked,
            [1, 0],
            "not Old (off), not Shared (needs administrator)"
        );
        let picked: Vec<usize> = slow(&entries, &boot, true).iter().map(|s| s.0).collect();
        assert_eq!(picked, [1, 3, 0]);
        assert!(slow(&entries, &BootState::Reading, true).is_empty());
        assert_eq!(order(&entries, &boot), [2, 1, 3, 0, 4]);
        assert_eq!(
            summary(&entries, &boot),
            "5 apps can start with Windows; 4 are on. 3 of them add about 12 s to the start."
        );
        assert_eq!(
            summary(&entries, &BootState::Reading),
            "5 apps can start with Windows; 4 are on."
        );
    }

    /// Remembers what was written and refuses values named "Locked", so no test touches the real
    /// registry.
    #[derive(Default)]
    struct Fake {
        written: std::cell::RefCell<Vec<String>>,
    }

    impl Registry for Fake {
        fn subkeys(&self, _: Hive, _: View, _: &str) -> io::Result<Vec<String>> {
            Ok(Vec::new())
        }
        fn values(&self, _: Hive, _: View, _: &str) -> io::Result<Vec<(String, Value)>> {
            Ok(Vec::new())
        }
        fn get(&self, _: Hive, _: View, _: &str, _: &str) -> io::Result<Option<Value>> {
            Ok(None)
        }
        fn set(&self, _: Hive, _: View, _: &str, name: &str, _: &Value) -> io::Result<()> {
            if name == "Locked" {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            self.written.borrow_mut().push(name.to_string());
            Ok(())
        }
        fn delete_value(&self, _: Hive, _: View, _: &str, _: &str) -> io::Result<()> {
            Ok(())
        }
        fn delete_key(&self, _: Hive, _: View, _: &str) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn turning_off_the_slow_ones_switches_only_those_and_says_what_failed() {
        let mut entries = vec![
            entry("Chat", Source::UserRegistry, true),
            entry("Locked", Source::UserRegistry, true),
            entry("Quiet", Source::UserRegistry, true),
        ];
        let boot = report(&[("Chat", 2), ("Locked", 5)]);
        let reg = Fake::default();
        let (off, failed) = turn_off(&reg, &mut entries, &boot, false, SystemTime::UNIX_EPOCH);
        assert_eq!(off, 1);
        assert_eq!(*reg.written.borrow(), ["Chat"]);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, key(&entries[1]));
        assert!(!entries[0].enabled && entries[1].enabled && entries[2].enabled);
    }

    #[test]
    fn running_as_administrator_is_asked_for_once() {
        let both = boot_and_admin_line(&BootState::NeedsAdmin, true, false);
        assert_eq!(both.matches("administrator").count(), 1, "{both}");
        let times = boot_and_admin_line(&BootState::NeedsAdmin, false, false);
        assert_eq!(times, boot::boot_line(&BootState::NeedsAdmin));
        let shared = boot_and_admin_line(&BootState::Unavailable, true, false);
        assert!(shared.ends_with("runs as administrator."), "{shared}");
        assert!(
            !boot_and_admin_line(&BootState::Unavailable, true, true).contains("administrator")
        );
    }

    #[test]
    fn only_registry_items_can_be_removed_and_the_question_says_a_copy_is_kept() {
        assert!(removable(&entry("A", Source::UserRegistry, true)));
        assert!(removable(&entry("B", Source::MachineRegistry32, true)));
        assert!(!removable(&entry("C", Source::UserFolder, true)));
        assert!(!removable(&entry("D", Source::StoreTask, true)));
        let q = remove_question(&entry("Spotify", Source::UserRegistry, true));
        assert_eq!(q.title, "Remove Spotify from startup?");
        assert!(q.lines.iter().any(|l| l.contains(r"C:\Apps\Spotify.exe")));
        assert!(q.notes.iter().any(|n| n.contains("Put back")));
        assert!(q.final_step, "Cancel is the default");
    }

    #[test]
    fn a_yes_with_no_question_pending_does_nothing() {
        let mut page = StartupPage::default();
        assert!(!page.answered());
        page.pending = Some(Pending::Remove("nothing".into()));
        assert!(!page.answered(), "no list read yet");
        assert!(page.pending.is_none(), "the answer is used once");
    }

    #[test]
    fn the_question_names_each_app_with_its_seconds() {
        let one = question(&[("Sync".into(), 6)]);
        assert_eq!(one.title, "Stop Sync starting with Windows?");
        let two = question(&[("Sync".into(), 6), ("Chat".into(), 2)]);
        assert_eq!(two.title, "Stop 2 apps starting with Windows?");
        assert!(two.lines.contains(&"Chat: about 2 s".to_string()));
        assert!(two.ready() && !two.final_step);
    }
}
