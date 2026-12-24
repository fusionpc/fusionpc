//! Junk files: a scan of the cleaning catalog starts when the page first opens, and each rule's
//! row appears the moment it finishes, biggest first. A box per row says what the next clean
//! removes; the boxes are saved to the settings file both apps share. Quick picks select by kind,
//! Clean asks first (the one question dialog), then says what was freed and what stayed and why.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use fusionpc_core::catalog::{Category, Risk};
use fusionpc_core::describe::human;
use fusionpc_core::junk::{self, CleanNote, CleanupState, Found, Pick, Progress};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, CheckBox, ProgressBar, Question, Row, row};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`JunkPage::clean`].
    Ask(Question),
    /// Start FusionPC again as administrator, for what needs those rights.
    RunAsAdmin,
}

enum Arrived {
    Progress(Progress),
    Done(CleanupState),
    Cleaned(CleanNote),
}

#[derive(Default)]
pub struct JunkPage {
    rows: Vec<Found>,
    /// Rules done of how many, while scanning.
    progress: Option<(usize, usize)>,
    /// Every kind is checked and Windows is still measuring its own caches.
    waiting: bool,
    scanning: Option<Receiver<Arrived>>,
    stop: Arc<AtomicBool>,
    /// The scan finished: was it stopped part way, or did it fail.
    stopped: bool,
    failed: Option<String>,
    scanned: bool,
    cleaning: Option<Receiver<Arrived>>,
    note: Option<CleanNote>,
    /// FusionPC runs as administrator; read when a scan starts.
    elevated: bool,
    /// The folders Windows Security's ransomware protection (Controlled folder access) guards,
    /// when it is on and FusionPC is not among the apps it allows (else empty): a clean inside one
    /// may be stopped partway. Read when a scan starts.
    guarded: Vec<std::path::PathBuf>,
}

impl JunkPage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.cleaning.as_ref().map(|_| "cleaning junk files")
    }

    /// What the last scan found, for the search box.
    pub fn rows(&self) -> &[Found] {
        &self.rows
    }

    /// Starts a scan, unless one is running. `choices` are the saved boxes.
    pub fn scan(&mut self, ctx: &egui::Context) {
        if self.scanning.is_some() || self.cleaning.is_some() {
            return;
        }
        let choices = saved_choices();
        self.elevated = fusionpc_win::is_elevated() == Some(true);
        self.guarded = {
            use fusionpc_core::files::{
                controlled_folder_access_allows, controlled_folder_access_on, controlled_folders,
            };
            let reg = fusionpc_core::registry::SystemRegistry;
            if controlled_folder_access_on(&reg)
                && !std::env::current_exe()
                    .is_ok_and(|me| controlled_folder_access_allows(&reg, &me))
            {
                controlled_folders(&reg, fusionpc_win::system::controlled_folders())
            } else {
                Vec::new()
            }
        };
        let (send, receive) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let sender = std::sync::Mutex::new(send.clone());
            let ctx_in = ctx.clone();
            let state = junk::scan_live(&choices, &stop, &move |progress| {
                if let Ok(sender) = sender.lock() {
                    let _ = sender.send(Arrived::Progress(progress));
                }
                ctx_in.request_repaint();
            });
            let _ = send.send(Arrived::Done(state));
            ctx.request_repaint();
        });
        self.rows.clear();
        self.progress = Some((0, 0));
        self.stopped = false;
        self.failed = None;
        self.scanning = Some(receive);
    }

    /// Removes what is selected, after the person said yes.
    pub fn clean(&mut self, ctx: &egui::Context) {
        if self.cleaning.is_some() || self.scanning.is_some() {
            return;
        }
        // What needs administrator rights FusionPC lacks is left out rather than tried.
        let rows = junk::cleanable(&self.rows, self.elevated);
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let note = junk::clean_selected(&rows, &AtomicBool::new(false));
            let _ = send.send(Arrived::Cleaned(note));
            ctx.request_repaint();
        });
        self.note = None;
        self.cleaning = Some(receive);
    }

    /// Takes in what arrived. Returns true when a clean has just finished, so the Overview can
    /// check again.
    fn take_in(&mut self, ctx: &egui::Context) -> bool {
        let mut cleaned = false;
        if let Some(scanning) = &self.scanning {
            let mut done = None;
            while let Ok(arrived) = scanning.try_recv() {
                match arrived {
                    Arrived::Progress(Progress::Rules { done, total }) => {
                        self.progress = Some((done, total));
                    }
                    Arrived::Progress(Progress::Waiting) => self.waiting = true,
                    Arrived::Progress(Progress::Found(row)) => {
                        self.rows.push(row);
                        junk::sort(&mut self.rows);
                    }
                    Arrived::Done(state) => done = Some(state),
                    Arrived::Cleaned(_) => {}
                }
            }
            if let Some(state) = done {
                match state {
                    CleanupState::Ready { found, stopped, .. } => {
                        self.rows = found;
                        self.stopped = stopped;
                    }
                    CleanupState::Failed(why) => self.failed = Some(why),
                    _ => {}
                }
                self.scanning = None;
                self.progress = None;
                self.waiting = false;
                self.scanned = true;
            }
        }
        if let Some(cleaning) = &self.cleaning
            && let Ok(Arrived::Cleaned(note)) = cleaning.try_recv()
        {
            self.note = Some(note);
            self.cleaning = None;
            cleaned = true;
            // What is left is measured again, so the list never shows what is gone.
            self.scan(ctx);
        }
        cleaned
    }

    /// Draws the page. Returns a question to ask, and whether a clean just finished.
    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> (Option<Action>, bool) {
        if !self.scanned && self.scanning.is_none() {
            self.scan(ui.ctx());
        }
        let cleaned = self.take_in(ui.ctx());
        let mut action = None;
        let ground = t.window;
        let quiet = Ink::new(t.secondary, ground);
        let ink = Ink::new(t.text, ground);
        let wrap = ui.available_width();

        // Where things stand, then the buttons.
        text.label(ui, &self.status(), Role::Body, ink, Some(wrap));
        if let Some((done, total)) = self.progress {
            ui.add_space(8.0);
            // While Windows measures what its own cleanup would free, the bar keeps moving.
            let share = (total > 0 && !self.waiting).then_some(done as f32 / total as f32);
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                ProgressBar::new(share).show(ui, t);
            });
        }
        // Said whenever Windows.old is in the list, so nothing moves when a clean starts or ends.
        if self.rows.iter().any(|r| !r.is_junk()) {
            ui.add_space(8.0);
            let said = "Removing the previous Windows installation takes several minutes; FusionPC keeps working until it is done.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
        }
        if let Some(note) = &self.note {
            ui.add_space(8.0);
            text.label(ui, &note.headline, Role::Body, ink, Some(wrap));
            for line in &note.stuck {
                text.label(ui, line, Role::Caption, quiet, Some(wrap));
            }
        }
        if let Some(why) = &self.failed {
            ui.add_space(8.0);
            text.label(ui, why, Role::Body, Ink::new(t.caution, ground), Some(wrap));
        }
        let (need, need_size) = junk::needing_admin(&self.rows, self.elevated);
        if need > 0 {
            ui.add_space(8.0);
            let said = if need == 1 {
                format!(
                    "1 place needs administrator rights ({}), so Clean leaves it out.",
                    human(need_size)
                )
            } else {
                format!(
                    "{need} places need administrator rights ({}), so Clean leaves them out.",
                    human(need_size)
                )
            };
            text.label(ui, &said, Role::Body, ink, Some(wrap));
            ui.add_space(6.0);
            if Button::new("Run as administrator")
                .shield(true)
                .show(ui, text, t)
                .clicked()
            {
                action = Some(Action::RunAsAdmin);
            }
        }
        if junk::reaches_guarded(&self.rows, self.elevated, &self.guarded) {
            ui.add_space(8.0);
            let said = "Windows Security's ransomware protection (Controlled folder access) is on and may stop FusionPC partway through a clean. Allow FusionPC once: Virus & threat protection settings, Manage Controlled folder access, Allow an app through Controlled folder access. Then press Scan again.";
            text.label(ui, said, Role::Body, ink, Some(wrap));
            ui.add_space(6.0);
            if Button::new("Open Windows Security")
                .show(ui, text, t)
                .clicked()
            {
                let _ = fusionpc_win::shell_open(fusionpc_core::security::DEFENDER_PAGE, "");
            }
        }
        ui.add_space(16.0);
        let busy = self.scanning.is_some() || self.cleaning.is_some();
        let selected = junk::cleanable_size(&self.rows, self.elevated);
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let label = if self.cleaning.is_some() {
                "Cleaning\u{2026}".to_string()
            } else {
                format!("Clean {}", human(selected))
            };
            let go = Button::new(&label).accent().enabled(!busy && selected > 0);
            if go.show(ui, text, t).clicked() {
                let cleanable = junk::cleanable(&self.rows, self.elevated);
                let (title, lines) = junk::confirm_lines(&cleanable);
                let mut question = Question::new(title, lines, "Clean");
                // High risk is selected: the person must say so, and Enter alone does nothing.
                if cleanable.iter().any(|r| r.selected && r.risk == Risk::High) {
                    question.final_step = true;
                }
                action = Some(Action::Ask(question));
            }
            if self.scanning.is_some() {
                if Button::new("Stop").show(ui, text, t).clicked() {
                    self.stop.store(true, Ordering::Relaxed);
                }
            } else if Button::new("Scan again")
                .enabled(!busy)
                .show(ui, text, t)
                .clicked()
            {
                self.note = None;
                self.scan(ui.ctx());
            }
        });
        ui.add_space(12.0);
        // The picks wrap onto a second line when the window is narrow.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            // As tall as the buttons, the word in its middle.
            let size = text.measure(ui.ctx(), "Select:", Role::Body, quiet, None);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(size.x, 32.0), egui::Sense::hover());
            let at = egui::pos2(rect.left(), rect.center().y - size.y / 2.0);
            text.paint(ui, at, "Select:", Role::Body, quiet, None);
            for pick in [
                Pick::Recommended,
                Pick::Safe,
                Pick::Browsers,
                Pick::WindowsTemp,
            ] {
                if Button::new(pick.label())
                    .enabled(!busy)
                    .show(ui, text, t)
                    .clicked()
                {
                    junk::apply_pick_rows(&mut self.rows, pick);
                    changed = true;
                }
            }
            if Button::new("Everything")
                .enabled(!busy)
                .show(ui, text, t)
                .clicked()
            {
                self.rows.iter_mut().for_each(|r| r.selected = true);
                changed = true;
            }
            if Button::new("Nothing")
                .enabled(!busy)
                .show(ui, text, t)
                .clicked()
            {
                self.rows.iter_mut().for_each(|r| r.selected = false);
                changed = true;
            }
        });

        ui.add_space(16.0);
        crate::widgets::body(ui, |ui| {
            ui.spacing_mut().item_spacing.y = row::SPACING;
            for found in &mut self.rows {
                let rights = if found.can_clean(self.elevated) {
                    ""
                } else {
                    " \u{00B7} Needs administrator"
                };
                let detail = format!(
                    "{} \u{00B7} {}{rights} \u{00B7} {}",
                    human(found.size),
                    risk_word(found.risk),
                    found.description
                );
                let name = found.name.clone();
                Row::new(glyph(found.category), &found.name, &detail).show(
                    ui,
                    text,
                    t,
                    |ui, text| {
                        let before = found.selected;
                        CheckBox::new(&mut found.selected, "")
                            .name(&name)
                            .enabled(!busy)
                            .show(ui, text, t);
                        if found.selected != before {
                            changed = true;
                        }
                    },
                );
            }
            if changed {
                save_choices(&self.rows);
            }
            (action, cleaned)
        })
    }

    fn status(&self) -> String {
        let total: u64 = self.rows.iter().map(|r| r.size).sum();
        let places = match self.rows.len() {
            1 => "1 place".to_string(),
            n => format!("{n} places"),
        };
        if let Some((done, of)) = self.progress {
            if self.waiting {
                return format!(
                    "All {of} kinds checked, {} found so far. Windows is still measuring the previous Windows installation and its own caches\u{2026}",
                    human(total)
                );
            }
            return if of == 0 {
                "Looking for junk\u{2026}".into()
            } else {
                format!(
                    "Looking for junk: {done} of {of} kinds checked, {} found so far.",
                    human(total)
                )
            };
        }
        if self.rows.is_empty() {
            return "No junk found.".into();
        }
        let part = if self.stopped {
            " (stopped before the end)"
        } else {
            ""
        };
        format!(
            "Found {} in {places}{part}; {} selected.",
            human(total),
            human(junk::selected_size(&self.rows))
        )
    }
}

fn risk_word(risk: Risk) -> &'static str {
    match risk {
        Risk::Safe => "Safe",
        Risk::Low => "Low risk",
        Risk::Medium => "Medium risk",
        Risk::High => "High risk",
    }
}

fn glyph(category: Category) -> &'static str {
    match category {
        Category::Browser => "\u{E774}",
        Category::Developer => "\u{E943}",
        Category::RecycleBin => "\u{E74D}",
        Category::WindowsUpdate => "\u{E895}",
        Category::SystemLogs | Category::Diagnostics => "\u{E9F9}",
        Category::GpuCache => "\u{E7F4}",
        Category::Apps => "\u{E71D}",
        _ => "\u{E8B7}",
    }
}

/// The boxes as the person last left them, from the settings both apps share.
fn saved_choices() -> BTreeMap<String, bool> {
    fusionpc_core::appsettings::default_path()
        .map(|path| fusionpc_core::appsettings::load(&path).cleanup_choices)
        .unwrap_or_default()
}

/// Writes the boxes into the settings, reading the file again first so nothing else in it is
/// lost (the WinUI app shares it). A file that cannot be written leaves the boxes as they are.
fn save_choices(rows: &[Found]) {
    let Some(path) = fusionpc_core::appsettings::default_path() else {
        return;
    };
    let mut settings = fusionpc_core::appsettings::load(&path);
    for row in rows {
        settings
            .cleanup_choices
            .insert(row.id.clone(), row.selected);
    }
    let _ = fusionpc_core::appsettings::save(&path, &settings);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, size: u64, selected: bool) -> Found {
        Found {
            id: name.to_lowercase(),
            name: name.into(),
            description: String::new(),
            size,
            files: 1,
            selected,
            risk: Risk::Low,
            category: Category::SystemTemp,
            recommended: true,
            paths: Vec::new(),
            handler: None,
            needs_admin: false,
        }
    }

    #[test]
    fn the_status_says_what_is_going_on() {
        let mut page = JunkPage {
            progress: Some((0, 0)),
            ..JunkPage::default()
        };
        assert!(page.status().starts_with("Looking for junk"));
        page.progress = Some((3, 10));
        page.rows = vec![row("Temp", 2048, true)];
        assert!(page.status().contains("3 of 10"), "{}", page.status());
        // Every kind checked, Windows still counting: the line says what it waits for.
        page.progress = Some((10, 10));
        page.waiting = true;
        assert!(
            page.status().contains("still measuring"),
            "{}",
            page.status()
        );
        page.waiting = false;
        page.progress = None;
        page.rows.push(row("Logs", 1024, false));
        let said = page.status();
        assert!(said.starts_with("Found 3.0 KB in 2 places"), "{said}");
        assert!(said.ends_with("2.0 KB selected."), "{said}");
        page.rows.clear();
        assert_eq!(page.status(), "No junk found.");
    }

    /// The labels of the buttons one frame of the page draws, as a screen reader hears them.
    fn buttons(page: &mut JunkPage) -> (Vec<String>, Option<Action>) {
        use egui::accesskit;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let mut text = Text::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(900.0, 1400.0),
            )),
            ..Default::default()
        };
        let mut action = None;
        let mut out = ctx.run_ui(input, |ui| {
            action = page.show(ui, &mut text, &t).0;
        });
        out.textures_delta.clear();
        let tree = out.platform_output.accesskit_update.expect("a tree");
        let labels = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == accesskit::Role::Button)
            .filter_map(|(_, n)| n.label().map(str::to_string))
            .collect();
        (labels, action)
    }

    #[test]
    fn the_page_offers_what_each_finding_needs() {
        let mut admin = row("System logs", 4096, true);
        admin.needs_admin = true;
        let mut old = row("Previous Windows", 8192, false);
        old.handler = Some("Previous Installations".to_string());
        old.risk = Risk::High;
        let mut shortcuts = row("Desktop shortcuts", 2048, true);
        shortcuts.paths = vec![(r"C:\Users\Ana\Desktop\old.lnk".into(), 2048)];
        let mut page = JunkPage {
            // Already scanned: drawing the page must not start a real scan.
            scanned: true,
            rows: vec![shortcuts, admin.clone(), old],
            note: Some(CleanNote {
                headline: "Cleaned 2.0 KB.".to_string(),
                stuck: vec!["One file was in use.".to_string()],
            }),
            failed: Some("The scan stopped.".to_string()),
            guarded: vec![std::path::PathBuf::from(r"C:\Users\Ana\Desktop")],
            ..JunkPage::default()
        };
        let (labels, action) = buttons(&mut page);
        assert!(action.is_none(), "nothing was pressed");
        for wanted in [
            "Run as administrator",
            "Open Windows Security",
            "Scan again",
            "Recommended",
            "Everything",
            "Nothing",
        ] {
            assert!(labels.iter().any(|l| l == wanted), "{wanted}: {labels:?}");
        }
        // Only the row FusionPC may clean counts towards Clean.
        assert!(labels.iter().any(|l| l == "Clean 2.0 KB"), "{labels:?}");
        assert!(page.scanning.is_none(), "no scan started");

        // Clearing the guarded row's box keeps the notice, so nothing below it moves.
        page.rows[0].selected = false;
        let (labels, _) = buttons(&mut page);
        assert!(
            labels.iter().any(|l| l == "Open Windows Security"),
            "{labels:?}"
        );

        // Controlled folder access says nothing when the clean stays out of what it guards.
        let mut temp = row("Temp", 2048, true);
        temp.paths = vec![(r"C:\Users\Ana\AppData\Local\Temp\a.tmp".into(), 2048)];
        page.rows = vec![temp];
        let (labels, _) = buttons(&mut page);
        assert!(
            !labels.iter().any(|l| l == "Open Windows Security"),
            "{labels:?}"
        );

        // With the rights, nothing asks for them and the other notices go with their causes.
        page.elevated = true;
        page.guarded.clear();
        page.rows = vec![admin];
        let (labels, _) = buttons(&mut page);
        assert!(
            !labels.iter().any(|l| l == "Run as administrator"),
            "{labels:?}"
        );
        assert!(
            !labels.iter().any(|l| l == "Open Windows Security"),
            "{labels:?}"
        );
        assert!(labels.iter().any(|l| l == "Clean 4.0 KB"), "{labels:?}");
    }
}
