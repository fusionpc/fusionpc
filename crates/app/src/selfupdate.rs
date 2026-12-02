//! FusionPC's own updates on the About page, as the WinUI app shows them
//! (`fusionpc_core::updatepage`): the state in a line, one button for the next step (Check for
//! updates, Download, Install now, or Get it from the release page while releases are not
//! signed), What's new, and the older unpacked copies an update left behind, removed after the
//! one question. At start, older copies are trimmed and the feed is asked at most once a day.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Ui};
use fusionpc_core::selfupdate::{OldCopy, State, Status};
use fusionpc_core::updatepage::{self, UpdateState};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, Question, Toggle, card};

/// What the section asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`SelfUpdate::remove_old`].
    Ask(Question),
}

pub struct SelfUpdate {
    state: UpdateState,
    job: Option<Receiver<Status>>,
    trimmed: Option<Receiver<Vec<OldCopy>>>,
    /// Whether the person switched the daily check on in About; `None` (never chosen) is off.
    checks: Option<bool>,
}

impl SelfUpdate {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        // Checking for a newer version only reads; anything else it runs changes FusionPC.
        self.state
            .busy
            .filter(|busy| !busy.starts_with("Checking"))
            .map(|_| "updating FusionPC")
    }

    /// A newer FusionPC, in a few words, once the check found one.
    pub fn notice(&self) -> Option<String> {
        fusionpc_core::updatepage::notice(&self.state)
    }

    /// Reads what earlier runs remembered, trims older copies and asks the feed if it is due.
    pub fn start(ctx: &egui::Context) -> Self {
        let mut page = Self {
            state: updatepage::load(),
            job: None,
            trimmed: None,
            checks: updatepage::checks_allowed(),
        };
        let (send, receive) = channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(updatepage::trim_old());
            repaint.request_repaint();
        });
        page.trimmed = Some(receive);
        if updatepage::due(&page.state) {
            page.run(ctx, "Checking for updates\u{2026}", updatepage::check);
        }
        page
    }

    fn run(&mut self, ctx: &egui::Context, busy: &'static str, job: fn() -> Status) {
        if self.state.busy.is_some() {
            return;
        }
        self.state.busy = Some(busy);
        self.state.note = None;
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(job());
            ctx.request_repaint();
        });
        self.job = Some(receive);
    }

    /// Asks the release feed now, because the person asked for updates (the Updates tab); does
    /// nothing while another job runs.
    pub fn check_now(&mut self, ctx: &egui::Context) {
        self.run(ctx, "Checking for updates\u{2026}", updatepage::check);
    }

    /// Takes in what a running job or the trim of older copies found. Called every frame, so the
    /// badge on About follows a check started from any page.
    pub fn poll(&mut self) {
        if let Some(job) = &self.job
            && let Ok(status) = job.try_recv()
        {
            self.job = None;
            self.state.busy = None;
            self.state.status = status;
        }
        if let Some(job) = &self.trimmed
            && let Ok(old) = job.try_recv()
        {
            self.trimmed = None;
            self.state.old = old;
        }
    }

    /// Whether the last check found a newer FusionPC, for the badge on About in the menu.
    pub fn update_available(&self) -> bool {
        self.state.status.available().is_some()
    }

    /// Remembers the choice; with it on, saved and a check due, checks now. Only the choice just
    /// made starts a check: a saved "on" that "off" could not replace never does.
    /// When the choice cannot be saved, the switch goes back to what is saved, which is what the
    /// next start goes by.
    fn set_checks(&mut self, ctx: &egui::Context, on: bool) {
        let before = self.checks;
        self.checks = Some(on);
        match updatepage::set_checks_allowed(on) {
            Ok(()) if on && updatepage::due(&self.state) => {
                self.run(ctx, "Checking for updates\u{2026}", updatepage::check);
            }
            Ok(()) => {}
            Err(why) => {
                self.checks = before;
                self.state.note = Some(format!("FusionPC could not remember this: {why}"));
            }
        }
    }

    /// Moves the older copies to the Recycle Bin, after the person said yes.
    pub fn remove_old(&mut self) {
        self.state.note = updatepage::remove_old(&self.state.old);
        self.state.old = updatepage::read_old();
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        self.poll();
        let idle = self.state.busy.is_none();
        let installs = updatepage::installs();
        let page = self
            .state
            .status
            .available()
            .filter(|r| r.page.starts_with("https://"))
            .map(|r| (r.version.clone(), r.page.clone()));
        let mut action = None;
        ui.add_space(20.0);
        text.label(
            ui,
            "Updates",
            Role::BodyStrong,
            Ink::new(t.text, t.window),
            None,
        );
        ui.add_space(8.0);
        card(ui, t, |ui| {
            let room = ui.available_width();
            let on_card = Ink::new(t.text, t.card);
            let quiet = Ink::new(t.secondary, t.card);
            let line = self.state.busy.map_or_else(
                || updatepage::line(&self.state.status, installs),
                str::to_string,
            );
            text.label(ui, &line, Role::Body, on_card, Some(room));
            let checked = match self.state.status.last_checked {
                0 => "Never checked.".to_string(),
                seconds => format!(
                    "Last checked {}.",
                    fusionpc_core::dates::Date::local_seconds(seconds.max(0) as u64)
                ),
            };
            // One sentence for both settings, so the switch below never moves when it changes.
            let when = "With the switch below on, FusionPC asks its release page on GitHub once a day whether a newer version exists; otherwise only when you press Check for updates.";
            let how = if installs {
                format!(
                    "{checked} {when} An update is downloaded only when you ask, its checksum and signature are checked, and it installs only when you press Install now."
                )
            } else {
                format!(
                    "{checked} {when} Its releases are not signed yet, so it does not download or install them itself: you get the new version from the release page."
                )
            };
            text.label(ui, &how, Role::Caption, quiet, Some(room));
            ui.add_space(6.0);
            let mut daily = self.checks == Some(true);
            if Toggle::new(&mut daily, "Check for a newer FusionPC once a day")
                .show(ui, text, t)
                .changed()
            {
                self.set_checks(ui.ctx(), daily);
            }
            if let Some(note) = &self.state.note {
                text.label(
                    ui,
                    note,
                    Role::Caption,
                    Ink::new(t.caution, t.card),
                    Some(room),
                );
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let open_page = |url: &str| {
                    let _ = fusionpc_win::shell_open(url, "");
                };
                // One button for the next step, each with its own condition.
                #[allow(clippy::collapsible_match)]
                match self.state.status.state {
                    State::ReadyToDownload | State::ErrorDownloading(_) if !installs => {
                        if let Some((version, url)) = &page {
                            let label = format!("Get FusionPC {version}");
                            if Button::new(&label).accent().show(ui, text, t).clicked() {
                                open_page(url);
                            }
                        }
                    }
                    State::ReadyToDownload | State::ErrorDownloading(_) => {
                        if Button::new("Download")
                            .accent()
                            .enabled(idle)
                            .show(ui, text, t)
                            .clicked()
                        {
                            self.run(
                                ui.ctx(),
                                "Downloading and checking the update\u{2026}",
                                updatepage::download,
                            );
                        }
                    }
                    State::ReadyToInstall => {
                        if Button::new("Install now")
                            .accent()
                            .enabled(idle)
                            .show(ui, text, t)
                            .clicked()
                        {
                            match updatepage::install() {
                                // The installer replaces FusionPC's files, so FusionPC gets out of its way.
                                Ok(()) => std::process::exit(0),
                                Err(why) => self.state.note = Some(why),
                            }
                        }
                    }
                    _ => {}
                }
                if Button::new("Check for updates")
                    .enabled(idle)
                    .show(ui, text, t)
                    .clicked()
                {
                    self.run(ui.ctx(), "Checking for updates\u{2026}", updatepage::check);
                }
                if installs
                    && let Some((_, url)) = &page
                    && Button::new("What\u{2019}s new").show(ui, text, t).clicked()
                {
                    open_page(url);
                }
            });
            if !self.state.old.is_empty() {
                ui.add_space(10.0);
                let versions: Vec<&str> =
                    self.state.old.iter().map(|c| c.version.as_str()).collect();
                let how = match versions.as_slice() {
                    [one] => format!(
                        "FusionPC {one} is kept beside this one, in case you need to go back to it."
                    ),
                    _ => format!(
                        "Older copies of FusionPC are still on this PC: {}.",
                        versions.join(", ")
                    ),
                };
                text.label(ui, &how, Role::Caption, quiet, Some(room));
                ui.add_space(6.0);
                if Button::new("Remove older copies")
                    .enabled(idle)
                    .show(ui, text, t)
                    .clicked()
                {
                    let lines = self
                        .state
                        .old
                        .iter()
                        .map(|c| format!("FusionPC {}", c.version))
                        .chain(["They go to the Recycle Bin. The copy you are using stays.".into()])
                        .collect();
                    action = Some(Action::Ask(Question::new(
                        "Remove older copies of FusionPC?",
                        lines,
                        "Move to Recycle Bin",
                    )));
                }
            }
        });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(checks: Option<bool>) -> SelfUpdate {
        SelfUpdate {
            state: UpdateState::default(),
            job: None,
            trimmed: None,
            checks,
        }
    }

    #[test]
    fn the_badge_shows_only_while_a_newer_version_waits() {
        use fusionpc_core::selfupdate::Release;
        let mut update = page(None);
        assert!(!update.update_available(), "never checked");
        update.state.status.release = Some(Release {
            version: "0.2.0".to_string(),
            page: "https://github.com/fusionpc/fusionpc/releases/tag/v0.2.0".to_string(),
            prerelease: false,
            asset: None,
            zip: None,
        });
        update.state.status.state = State::UpToDate;
        assert!(!update.update_available(), "a release this copy already is");
        for waiting in [
            State::ReadyToDownload,
            State::ReadyToInstall,
            State::ErrorDownloading("x".to_string()),
        ] {
            update.state.status.state = waiting.clone();
            assert!(update.update_available(), "{waiting:?}");
        }
        update.state.status.state = State::NetworkError("offline".to_string());
        assert!(
            !update.update_available(),
            "a failed check says nothing new"
        );
    }

    fn checked() -> Status {
        Status {
            last_checked: 42,
            ..Status::default()
        }
    }

    fn found_newer() -> Status {
        Status {
            state: State::ReadyToDownload,
            release: Some(fusionpc_core::selfupdate::Release {
                version: "9.9.9".to_string(),
                page: "https://github.com/fusionpc/fusionpc/releases".to_string(),
                prerelease: false,
                asset: None,
                zip: None,
            }),
            ..Status::default()
        }
    }

    #[test]
    fn a_check_started_from_any_page_reaches_the_badge() {
        let ctx = egui::Context::default();
        let mut update = page(None);
        // Never the real feed from a test: a job that answers at once.
        update.run(&ctx, "Checking for updates\u{2026}", Status::default);
        assert!(update.state.busy.is_some());
        // Its answer is replaced by one that found a newer version.
        let (send, receive) = channel();
        let _ = send.send(found_newer());
        update.job = Some(receive);
        update.poll();
        assert!(update.state.busy.is_none(), "the job is taken in");
        assert!(update.update_available());
        assert_eq!(
            update.notice().as_deref(),
            Some("FusionPC 9.9.9 is available (About).")
        );
    }

    #[test]
    fn one_job_runs_at_a_time_and_says_what_it_does() {
        let ctx = egui::Context::default();
        let mut update = page(Some(true));
        assert!(update.running_now().is_none());
        update.state.note = Some("old news".to_string());
        update.run(&ctx, "Checking for updates\u{2026}", checked);
        assert_eq!(update.state.busy, Some("Checking for updates\u{2026}"));
        assert!(
            update.state.note.is_none(),
            "a new job clears the last note"
        );
        // Checking only reads, so closing FusionPC cuts nothing short.
        assert!(update.running_now().is_none());
        // A second job waits for the first.
        update.run(&ctx, "Downloading\u{2026}", Status::default);
        assert_eq!(update.state.busy, Some("Checking for updates\u{2026}"));
        let status = update
            .job
            .as_ref()
            .expect("a job")
            .recv()
            .expect("the job answers");
        assert_eq!(status.last_checked, 42);
        update.state.busy = Some("Downloading\u{2026}");
        assert_eq!(update.running_now(), Some("updating FusionPC"));
    }
}
