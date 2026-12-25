//! The Overview's Health check card: the full check behind the score (`fusionpc_core::health`,
//! `fusionpc_core::checkup`) run with each check of the Overview, the facts about this PC, each
//! finding the Recommended list does not already show (with its button), each area's checks that
//! are fine behind a line that opens, and Save report. The card is one line until opened, which
//! counts what Recommended does not show, so nothing found stays unsaid. Save report which writes the same Markdown as
//! `fusionpc-cli health --export`. It takes a few seconds, so it runs in the background;
//! read-only, apart from the daily free-space note it shares with the command line.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use eframe::egui::{self, Align, Layout, Ui, vec2};
use fusionpc_core::checkup::{self, Go, PcFacts};
use fusionpc_core::health::{HealthReport, Severity};
use fusionpc_core::score::Category;
use fusionpc_core::system::SystemInfo;

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, ProgressBar};

/// The ring's areas, in its order.
const AREAS: [Category; 5] = [
    Category::Speed,
    Category::Space,
    Category::Security,
    Category::Privacy,
    Category::UpToDate,
];

/// The width of the PC lines' labels.
const LABEL: f32 = 140.0;

type Checked = (HealthReport, SystemInfo, checkup::Slow);

#[derive(Default)]
pub struct Health {
    result: Option<(HealthReport, SystemInfo)>,
    checking: Option<Receiver<Checked>>,
    /// The areas whose fine checks are open.
    fine_open: Vec<Category>,
    /// The card itself is open.
    open: bool,
    saved: Option<Result<PathBuf, String>>,
    /// The PC lines' facts, read with each check.
    pc: Option<PcFacts>,
}

/// Days since the last real clean, from this account's cleaning history.
fn days_since_clean() -> Option<i64> {
    let path = fusionpc_core::runlog::default_path()?;
    let (runs, _) = fusionpc_core::runlog::load(&path).ok()?;
    let then = fusionpc_core::runlog::last_cleaned(&runs)?;
    Some(fusionpc_core::runlog::days_since(then, SystemTime::now()))
}

fn pc_facts() -> PcFacts {
    let gib = 1024.0 * 1024.0 * 1024.0;
    let memory = fusionpc_win::monitor::memory().ok();
    let drive = fusionpc_core::disk::system_drive_usage().ok();
    PcFacts {
        memory_used: fusionpc_core::readings::memory_used().unwrap_or(0.0),
        memory_gib: memory.map_or(0.0, |m| m.total as f64 / gib),
        drive_free_gib: drive.as_ref().map_or(0.0, |d| d.free as f64 / gib),
        drive_total_gib: drive.as_ref().map_or(0.0, |d| d.total as f64 / gib),
        uptime: fusionpc_win::uptime(),
        processor: checkup::processor_name(),
    }
}

/// The link for a page the Overview offers jobs for first: it opens a question, not the page.
fn asking_label(page: &str, label: &'static str) -> &'static str {
    match page {
        "security" => "Protect this PC\u{2026}",
        "updates" => "Update apps\u{2026}",
        _ => label,
    }
}

/// "Speed: 3 checks are fine".
fn fine_line(area: Category, count: usize) -> String {
    format!("{}: {}", area.label(), checkup::fine_title(count))
}

/// The card's one line, and whether it wants a look: what the report found beyond what Recommended
/// shows (`shown`, by the readings' own words), and how many checks are fine.
fn folded_line(report: Option<&HealthReport>, shown: &[String]) -> (String, bool) {
    let Some(report) = report else {
        return (checkup::plain_summary(None), false);
    };
    let more = report
        .findings
        .iter()
        .filter(|f| f.severity != Severity::Info && !shown.contains(&f.title))
        .count();
    let fine = checkup::fine_title(report.fine.len());
    match more {
        0 => (
            format!("{fine}. This PC's details and the full report."),
            false,
        ),
        n => (
            format!(
                "{} worth a look. {fine}.",
                fusionpc_core::describe::plural(n, "more thing is", "more things are")
            ),
            true,
        ),
    }
}

impl Health {
    /// Runs the check again in the background, replacing one still running; `also` hears the
    /// report as soon as it is ready.
    pub fn check(
        &mut self,
        ctx: &egui::Context,
        also: impl FnOnce(&HealthReport) + Send + 'static,
    ) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let checked = checkup::run(days_since_clean(), None);
            also(&checked.0);
            // A newer check may have replaced this one; nothing to tell then.
            let _ = send.send(checked);
            ctx.request_repaint();
        });
        // One still running is left to finish unheard: what changed since is in the new one.
        self.checking = Some(receive);
    }

    /// Takes in the check once it is done.
    pub fn take_in(&mut self) {
        if let Some(checking) = &self.checking
            && let Ok((report, info, _)) = checking.try_recv()
        {
            self.result = Some((report, info));
            self.pc = Some(pc_facts());
            self.checking = None;
        }
    }

    /// A check already done, with this report, for tests.
    #[cfg(test)]
    pub fn read(report: HealthReport) -> Self {
        let info = SystemInfo {
            name: "Windows 11 Pro".into(),
            display_version: "25H2".into(),
            build: Some(26200),
            revision: None,
            installed: None,
            platform: fusionpc_win::platform(),
        };
        Self {
            result: Some((report, info)),
            ..Self::default()
        }
    }

    /// The last full report, once there is one.
    pub fn report(&self) -> Option<&HealthReport> {
        self.result.as_ref().map(|(report, _)| report)
    }

    /// Draws the card; `shown` are the readings the Recommended list already shows, which the card
    /// leaves out. Scrolls the card into view when `bring_into_view`. Returns a page of this app
    /// to open, when a finding's button was pressed (Windows' own pages open from here).
    pub fn show(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        shown: &[String],
        asks: &[&str],
        bring_into_view: bool,
    ) -> Option<&'static str> {
        let mut open = None;
        let mut save = false;
        let mut toggled = None;
        let mut unfolded = self.open || bring_into_view;
        let (line, look) = folded_line(self.report(), shown);
        let card = ui.scope(|ui| {
            crate::widgets::section::fold(
                ui,
                text,
                t,
                "\u{E9D9}",
                "Health check",
                (&line, look),
                self.result.is_some(),
                &mut unfolded,
                |ui, text| {
                    let width = ui.available_width();
                    let quiet = Ink::new(t.secondary, t.card);
                    let ink = Ink::new(t.text, t.card);
                    crate::widgets::section::row(ui, t, |ui| {
                        save = Button::new("Save report").show(ui, text, t).clicked();
                        if self.checking.is_some() {
                            ui.add_space(8.0);
                            ui.scope(|ui| {
                                ui.set_max_width(320.0);
                                ProgressBar::new(None).show(ui, t);
                            });
                        }
                        match &self.saved {
                            Some(Ok(path)) => {
                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    let said = fusionpc_core::saved::saved_line(path);
                                    text.label(ui, &said, Role::Body, quiet, None);
                                    if Button::new("Show in folder").show(ui, text, t).clicked() {
                                        fusionpc_core::saved::show(path);
                                    }
                                });
                            }
                            Some(Err(why)) => {
                                ui.add_space(8.0);
                                let said = format!("The report could not be saved: {why}");
                                let caution = Ink::new(t.caution, t.card);
                                text.label(ui, &said, Role::Body, caution, Some(width));
                            }
                            None => {}
                        }
                    });
                    let Some((report, info)) = &self.result else {
                        return;
                    };
                    // This PC, as Windows Settings' About says it.
                    crate::widgets::section::row(ui, t, |ui| {
                        let pc = self.pc.clone().unwrap_or_default();
                        for (label, value) in checkup::pc_lines(info, &pc) {
                            ui.horizontal_top(|ui| {
                                ui.allocate_ui_with_layout(
                                    vec2(LABEL, 0.0),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(LABEL);
                                        text.label(ui, label, Role::Body, quiet, None);
                                    },
                                );
                                let room = ui.available_width();
                                text.label(ui, &value, Role::Body, ink, Some(room));
                            });
                            ui.add_space(6.0);
                        }
                    });
                    for area in AREAS {
                        let (found, fine) = checkup::in_area(report, area);
                        for index in found {
                            let Some(finding) = report.findings.get(index) else {
                                continue;
                            };
                            if shown.contains(&finding.title) {
                                continue;
                            }
                            let go = finding.tool.and_then(checkup::go_for).map(|(go, label)| {
                                let label = match go {
                                    Go::Page(page) if asks.contains(&page) => {
                                        asking_label(page, label)
                                    }
                                    _ => label,
                                };
                                (go, label)
                            });
                            let look = finding.severity != Severity::Info;
                            let pressed = crate::widgets::section::line(
                                ui,
                                text,
                                t,
                                "\u{E7BA}",
                                &finding.title,
                                &finding.detail,
                                look,
                                go.as_ref().map(|(_, label)| *label),
                            );
                            if pressed {
                                match go {
                                    Some((Go::Page(page), _)) => open = Some(page),
                                    Some((Go::Windows(page), _)) => {
                                        let _ = fusionpc_win::shell_open(page, "");
                                    }
                                    None => {}
                                }
                            }
                        }
                        if fine.is_empty() {
                            continue;
                        }
                        let is_open = self.fine_open.contains(&area);
                        let words = if is_open { "Hide" } else { "Show" };
                        let title = fine_line(area, fine.len());
                        if crate::widgets::section::line(
                            ui,
                            text,
                            t,
                            "\u{E73E}",
                            &title,
                            "",
                            false,
                            Some(words),
                        ) {
                            toggled = Some(area);
                        }
                        if is_open {
                            crate::widgets::section::row(ui, t, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                for line in fine {
                                    let said = format!("\u{2713} {line}");
                                    text.label(ui, &said, Role::Body, quiet, Some(width));
                                }
                            });
                        }
                    }
                },
            );
        });
        self.open = unfolded;
        if bring_into_view {
            ui.scroll_to_rect(card.response.rect, Some(Align::Min));
        }
        if let Some(area) = toggled {
            if self.fine_open.contains(&area) {
                self.fine_open.retain(|a| *a != area);
            } else {
                self.fine_open.push(area);
            }
        }
        if save && let Some((report, info)) = &self.result {
            let today = fusionpc_core::system::today();
            let markdown = report.markdown(&info.summary(), today, None);
            self.saved = Some(fusionpc_core::saved::save("health check", &markdown));
        }
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folded_card_counts_what_recommended_does_not_show() {
        use fusionpc_core::health::Finding;
        let finding = |title: &str, severity| Finding {
            id: "x",
            severity,
            title: title.into(),
            detail: String::new(),
            tool: None,
        };
        let report = HealthReport {
            findings: vec![
                finding("Shown", Severity::Warning),
                finding("Not shown", Severity::Notice),
                finding("Good to know", Severity::Info),
            ],
            ..HealthReport::default()
        };
        let (line, look) = folded_line(Some(&report), &["Shown".to_string()]);
        assert!(line.starts_with("1 more thing is worth a look."), "{line}");
        assert!(look);
        let all = ["Shown".to_string(), "Not shown".to_string()];
        assert!(!folded_line(Some(&report), &all).1);
        assert!(folded_line(None, &[]).0.starts_with("Checking"));
    }

    #[test]
    fn a_fine_line_names_its_area_and_count() {
        assert_eq!(fine_line(Category::Speed, 1), "Speed: 1 check is fine");
        assert_eq!(
            fine_line(Category::UpToDate, 3),
            "Up to date: 3 checks are fine"
        );
    }
}
