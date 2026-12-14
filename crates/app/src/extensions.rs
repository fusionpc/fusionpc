//! Browser extensions: what is installed in Chrome, Edge, Brave and Firefox, browser by browser,
//! with the ones that can read every site you visit marked (`fusionpc_core::extensions`).
//! FusionPC never changes a browser: Open shows an extension's store page, which has the Remove
//! button, and the browser's own extensions page switches it off. One kept on purpose can be
//! trusted, and the health score stops counting it.
//!
//! "Added by other programs" lists the registry entries that make a browser install an extension
//! (`fusionpc_core::extregs`): an uninstaller that forgets its entry leaves the browser bringing
//! the extension back. Remove takes the entry away after the question, keeping a copy; Put back
//! restores it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use eframe::egui::Ui;
use fusionpc_core::extensions::{self, Browser, Extension};
use fusionpc_core::extregs::{self, Kept, Registration};
use fusionpc_core::registry::SystemRegistry;
use fusionpc_core::scan::system_env;

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, Question, Row, row};

#[derive(Default)]
pub struct ExtensionsPage {
    list: Option<Vec<Extension>>,
    reading: Option<Receiver<Vec<Extension>>>,
    /// The keys of the extensions kept on purpose, saved between runs.
    trusted: Vec<String>,
    /// Why the last change or opening failed.
    note: Option<String>,
    /// The registry entries other programs made, and the removed ones whose copy is kept.
    entries: Vec<Registration>,
    kept: Vec<(Kept, PathBuf)>,
    elevated: bool,
    /// The entry the question asked about.
    asked: Option<Registration>,
    /// What the last Remove or Put back did.
    done: Option<Result<String, String>>,
}

impl ExtensionsPage {
    fn read_entries(&mut self) {
        self.entries = extregs::list(&SystemRegistry);
        self.kept = extregs::all_kept();
    }

    /// Removes the entry asked about, after the person said yes. Returns whether it changed.
    pub fn answered(&mut self) -> bool {
        let Some(entry) = self.asked.take() else {
            return false;
        };
        let done = extregs::file_for(&entry)
            .and_then(|file| extregs::remove(&SystemRegistry, &entry, &file, SystemTime::now()));
        self.read_entries();
        self.done = Some(match &done {
            Ok(()) => Ok(format!(
                "Removed the entry. Now remove the extension in {}: type {} in its address bar.",
                entry.browser.label(),
                entry.browser.page()
            )),
            Err(e) => Err(format!("Could not remove the entry: {e}")),
        });
        done.is_ok()
    }

    fn put_back(&mut self, at: usize) {
        let Some((kept, file)) = self.kept.get(at).cloned() else {
            return;
        };
        let protected = fusionpc_core::regclean::is_protected_backup(&file);
        let done = extregs::put_back(&SystemRegistry, &file, &kept.entry, protected);
        self.read_entries();
        self.done = Some(match done {
            Ok(()) => Ok(format!(
                "Put back: {} installs it again.",
                kept.entry.browser.label()
            )),
            Err(e) => Err(format!("Could not put it back: {e}")),
        });
    }

    /// Draws the page. Returns a question to ask, and whether something changed (so the
    /// Overview checks again).
    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> (Option<Question>, bool) {
        if self.list.is_none() && self.reading.is_none() {
            self.elevated = fusionpc_win::is_elevated() == Some(true);
            self.read_entries();
            self.trusted = extensions::trusted_path()
                .map_or_else(Vec::new, |path| extensions::load_trusted(&path));
            let (send, receive) = channel();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let _ = send.send(extensions::list(&system_env));
                ctx.request_repaint();
            });
            self.reading = Some(receive);
        }
        if let Some(reading) = &self.reading
            && let Ok(list) = reading.try_recv()
        {
            self.list = Some(list);
            self.reading = None;
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let line = extensions::summary(self.list.as_deref(), &self.trusted);
        text.label(ui, &line, Role::Body, ink, Some(wrap));
        let Some(list) = self.list.clone() else {
            return (None, false);
        };
        if list.iter().any(|e| e.enabled && e.all_sites) {
            let said = "Reading every site is what a password manager or an ad blocker needs, and also what a harmful extension would use. One you do not recognise is worth removing: Open shows its store page, where Remove takes it off. One you keep on purpose can be trusted, and the health score stops counting it.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
        }
        if let Some(note) = &self.note {
            ui.add_space(8.0);
            text.label(
                ui,
                note,
                Role::Body,
                Ink::new(t.caution, ground),
                Some(wrap),
            );
        }
        crate::widgets::body(ui, |ui| {
            let mut trust = None;
            let mut open = None;
            let mut browser: Option<Browser> = None;
            for (index, ext) in list.iter().enumerate() {
                if browser != Some(ext.browser) {
                    browser = Some(ext.browser);
                    ui.add_space(20.0);
                    text.label(ui, ext.browser.label(), Role::BodyStrong, ink, None);
                    let said = format!(
                        "To switch one off without removing it, type {} in {}\u{2019}s address bar.",
                        ext.browser.page(),
                        ext.browser.label()
                    );
                    text.label(ui, &said, Role::Body, quiet, Some(wrap));
                    ui.add_space(8.0);
                }
                ui.spacing_mut().item_spacing.y = row::SPACING;
                let trusted = self.trusted.contains(&ext.key());
                let detail = format!("{} \u{b7} version {}", ext.profile, ext.version);
                let status = status(ext, trusted);
                Row::new("\u{E774}", &ext.name, &detail)
                    .status(&status)
                    .show(ui, text, t, |ui, text| {
                        if ext.open().is_some() {
                            let label = format!("Open in {}", ext.browser.label());
                            if Button::new(&label).show(ui, text, t).clicked() {
                                open = Some(index);
                            }
                        }
                        if ext.enabled && ext.all_sites {
                            let (label, again) = if trusted {
                                ("Count it again", false)
                            } else {
                                ("Trust", true)
                            };
                            if Button::new(label)
                                .fits(&["Count it again", "Trust"])
                                .show(ui, text, t)
                                .clicked()
                            {
                                trust = Some((ext.key(), again));
                            }
                        }
                    });
            }
            let asked = self.registered(ui, text, t, &list);
            ui.add_space(12.0);
            let said = "FusionPC never changes a browser\u{2019}s own files: it reads this list, opens store pages, and removes only the registry entries above.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            if let Some(index) = open
                && let Some((program, arguments)) = list.get(index).and_then(Extension::open)
            {
                self.note = fusionpc_win::shell_open(program, &arguments)
                    .err()
                    .map(|why| format!("The browser could not be opened: {why}"));
            }
            if let Some((key, on)) = trust {
                self.note = extensions::set_trusted(&mut self.trusted, key, on)
                    .err()
                    .map(|why| format!("The choice could not be saved: {why}"));
                return (asked, true);
            }
            (asked, false)
        })
    }

    /// The "Added by other programs" section: the registry entries, Remove (a question), and the
    /// removed ones with Put back.
    fn registered(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        list: &[Extension],
    ) -> Option<Question> {
        if self.entries.is_empty() && self.kept.is_empty() {
            return None;
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        ui.add_space(20.0);
        text.label(ui, "Added by other programs", Role::BodyStrong, ink, None);
        let said = "Programs can tell a browser to install an extension. An uninstaller that forgets its entry leaves the browser bringing the extension back, even after you remove it there. Remove takes the entry away (FusionPC keeps a copy); then remove the extension in the browser.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        if let Some(done) = &self.done {
            let (line, color) = match done {
                Ok(line) => (line, crate::theme::AREA_FINE),
                Err(line) => (line, t.caution),
            };
            text.label(ui, line, Role::Body, Ink::new(color, ground), Some(wrap));
        }
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = row::SPACING;
        let mut asked = None;
        for entry in &self.entries {
            let title = entry_title(entry, list);
            let detail = entry_detail(entry, self.elevated, &|p: &Path| p.exists());
            let can = self.elevated || !entry.needs_admin();
            let spoken = format!("Remove the entry for {title}");
            let (_, clicked) =
                Row::new("\u{E774}", &title, &detail).show(ui, text, t, |ui, text| {
                    Button::new("Remove")
                        .spoken(&spoken)
                        .enabled(can)
                        .show(ui, text, t)
                        .clicked()
                });
            if clicked {
                asked = Some((entry.clone(), title));
            }
        }
        let mut back = None;
        if !self.kept.is_empty() {
            ui.add_space(12.0);
            text.label(ui, "Removed entries", Role::BodyStrong, ink, None);
            ui.add_space(8.0);
            for (at, (kept, _)) in self.kept.iter().enumerate() {
                let entry = &kept.entry;
                let title = entry_title(entry, list);
                let can = self.elevated || !entry.needs_admin();
                let mut detail = format!("{} \u{b7} {}", entry.browser.label(), entry.place());
                if !can {
                    detail.push_str(" \u{b7} needs administrator rights to put back");
                }
                let spoken = format!("Put back the entry for {title}");
                let (_, clicked) =
                    Row::new("\u{E774}", &title, &detail).show(ui, text, t, |ui, text| {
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
        }
        if let Some(at) = back {
            self.put_back(at);
        }
        let (entry, title) = asked?;
        let question = remove_question(&entry, &title);
        self.asked = Some(entry);
        Some(question)
    }
}

/// An entry's name: the extension's own when the browser has it, else its id.
fn entry_title(entry: &Registration, list: &[Extension]) -> String {
    list.iter()
        .find(|e| e.browser == entry.browser && e.id.eq_ignore_ascii_case(&entry.id))
        .map_or_else(|| entry.id.clone(), |e| e.name.clone())
}

/// The line under an entry: its browser, whether it is a policy or its file is gone, where it is.
fn entry_detail(entry: &Registration, elevated: bool, exists: &dyn Fn(&Path) -> bool) -> String {
    let mut parts = vec![entry.browser.label().to_string()];
    if entry.policy {
        parts.push("set by a policy".to_string());
    }
    if entry.file_gone(exists) {
        parts.push("its file is gone".to_string());
    }
    if !elevated && entry.needs_admin() {
        parts.push("needs administrator rights to remove".to_string());
    }
    parts.push(entry.place());
    parts.join(" \u{b7} ")
}

/// The question before removing an entry.
fn remove_question(entry: &Registration, title: &str) -> Question {
    let mut question = Question::new(
        format!("Remove the entry for {title}?"),
        vec![
            format!(
                "{} installs it because of this entry: {}",
                entry.browser.label(),
                entry.place()
            ),
            format!("From: {}", entry.source),
        ],
        "Remove",
    );
    if entry.policy {
        question.warning = Some(
            "A policy: an organisation that manages this PC may have set it, and may set it again."
                .to_string(),
        );
    }
    question.notes = vec![format!(
        "FusionPC keeps a copy: Put back, under Removed entries on this page, restores it. The extension itself stays until you remove it in {} ({}).",
        entry.browser.label(),
        entry.browser.page()
    )];
    question.final_step = true;
    question
}

/// What an extension says beside its buttons: on or off, and whether it reads every site.
fn status(ext: &Extension, trusted: bool) -> String {
    let state = if ext.enabled { "On" } else { "Off" };
    match (ext.all_sites, trusted) {
        (false, _) => state.to_string(),
        (true, false) => format!("Reads every site \u{b7} {state}"),
        (true, true) => format!("Reads every site, trusted \u{b7} {state}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_named_after_its_extension_and_says_what_is_odd_about_it() {
        use fusionpc_core::registry::{Hive, View};
        let entry = Registration {
            browser: Browser::Edge,
            id: "abc".into(),
            hive: Hive::LocalMachine,
            view: View::Native,
            key: r"Software\Microsoft\Edge\Extensions".into(),
            value: None,
            source: r"C:\Gone\x.crx".into(),
            policy: false,
        };
        assert_eq!(entry_title(&entry, &[]), "abc");
        let installed = Extension {
            browser: Browser::Edge,
            profile: "Default".into(),
            id: "ABC".into(),
            name: "Safe Shopping".into(),
            version: "1".into(),
            enabled: false,
            all_sites: false,
            store: None,
        };
        assert_eq!(entry_title(&entry, &[installed]), "Safe Shopping");
        let detail = entry_detail(&entry, false, &|_: &Path| false);
        assert!(detail.contains("its file is gone"), "{detail}");
        assert!(detail.contains("needs administrator rights"), "{detail}");
        let q = remove_question(&entry, "Safe Shopping");
        assert_eq!(q.title, "Remove the entry for Safe Shopping?");
        assert!(q.final_step);
        assert!(q.warning.is_none());
    }

    #[test]
    fn the_status_says_on_or_off_and_whether_it_reads_every_site() {
        let mut ext = Extension {
            browser: Browser::Edge,
            profile: "Default".into(),
            id: "id".into(),
            name: "Helper".into(),
            version: "1.0".into(),
            enabled: true,
            all_sites: false,
            store: None,
        };
        assert_eq!(status(&ext, false), "On");
        ext.all_sites = true;
        assert_eq!(status(&ext, false), "Reads every site \u{b7} On");
        ext.enabled = false;
        assert_eq!(status(&ext, true), "Reads every site, trusted \u{b7} Off");
    }
}
