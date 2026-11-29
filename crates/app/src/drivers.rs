//! Drivers: how old each installed driver is (a bar and its legend), the devices Windows reports
//! a problem with, a web search for a newer driver when the person asks (FusionPC never
//! downloads drivers), Save report, and a backup of the drivers the person installed, to put
//! back on a fresh Windows (`fusionpc_core::drivers`; `pnputil` through the allowlist,
//! administrator only). Reading, backing up and restoring run in the background; Restore asks
//! first.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Color32, CornerRadius, Rect, Sense, Ui, pos2, vec2};
use fusionpc_core::describe::plural;
use fusionpc_core::drivers::{self, DriverReport, Freshness};

use crate::text::{Ink, Role, Text};
use crate::theme::{self, Theme};
use crate::widgets::{Button, CheckBox, ProgressBar, Question, Row, TextField, card, row};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`DriversPage::restore`].
    Ask(Question),
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
}

type Report = Result<DriverReport, String>;

pub struct DriversPage {
    report: Option<Report>,
    reading: Option<Receiver<Report>>,
    show_all: bool,
    folder: String,
    copying: Option<Receiver<Result<String, String>>>,
    note: Option<Result<String, String>>,
    saved: Option<Result<PathBuf, String>>,
    elevated: bool,
}

impl Default for DriversPage {
    fn default() -> Self {
        Self {
            report: None,
            reading: None,
            show_all: false,
            folder: drivers::suggested_backup_folder(),
            copying: None,
            note: None,
            saved: None,
            elevated: fusionpc_win::is_elevated() == Some(true),
        }
    }
}

/// The width of the legend's names, so the counts line up.
const LEGEND: f32 = 120.0;

/// Windows' own drivers: kept current by Windows Update.
const WINDOWS_DRIVERS: Color32 = crate::theme::DATA;

fn freshness_color(freshness: Freshness, t: &Theme) -> Color32 {
    match freshness {
        Freshness::Windows => WINDOWS_DRIVERS,
        Freshness::Current => theme::AREA_FINE,
        Freshness::Aging => theme::AREA_LOOK,
        Freshness::Old => theme::AREA_NEEDS_ACTION,
        Freshness::Unknown => t.secondary,
    }
}

impl DriversPage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.copying
            .as_ref()
            .map(|_| "backing up or restoring drivers")
    }

    fn read(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(drivers::read());
            ctx.request_repaint();
        });
        self.report = None;
        self.reading = Some(receive);
    }

    fn copy(&mut self, ctx: &egui::Context, restore: bool) {
        if self.copying.is_some() {
            return;
        }
        let folder = self.folder.clone();
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(drivers::copy_drivers(&folder, restore));
            ctx.request_repaint();
        });
        self.note = None;
        self.copying = Some(receive);
    }

    /// Installs the drivers from the folder, after the person said yes.
    pub fn restore(&mut self, ctx: &egui::Context) {
        self.copy(ctx, true);
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        if self.report.is_none() && self.reading.is_none() {
            self.read(ui.ctx());
        }
        if let Some(reading) = &self.reading
            && let Ok(report) = reading.try_recv()
        {
            self.report = Some(report);
            self.reading = None;
        }
        if let Some(copying) = &self.copying
            && let Ok(done) = copying.try_recv()
        {
            self.note = Some(done);
            self.copying = None;
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let caution = Ink::new(t.caution, ground);
        let wrap = ui.available_width();
        let mut action = None;
        text.label(
            ui,
            &drivers::summary(self.report.as_ref()),
            Role::Body,
            ink,
            Some(wrap),
        );
        if self.reading.is_some() {
            ui.add_space(8.0);
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                ProgressBar::new(None).show(ui, t);
            });
        }
        ui.add_space(12.0);
        let mut refresh = false;
        let mut save = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            refresh = Button::new("Check again")
                .enabled(self.reading.is_none())
                .show(ui, text, t)
                .clicked();
            save = Button::new("Save report")
                .enabled(matches!(self.report, Some(Ok(_))))
                .show(ui, text, t)
                .clicked();
            if Button::new("Open Windows Update")
                .show(ui, text, t)
                .clicked()
            {
                let _ = fusionpc_win::shell_open("ms-settings:windowsupdate", "");
            }
        });
        if refresh {
            self.read(ui.ctx());
        }
        if save && let Some(Ok(report)) = &self.report {
            let today = fusionpc_core::system::today();
            self.saved = Some(fusionpc_core::saved::save(
                "drivers",
                &report.markdown(today),
            ));
        }
        match &self.saved {
            Some(Ok(path)) => {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let said = fusionpc_core::saved::saved_line(path);
                    text.label(ui, &said, Role::Body, ink, None);
                    if Button::new("Show in folder").show(ui, text, t).clicked() {
                        fusionpc_core::saved::show(path);
                    }
                });
            }
            Some(Err(why)) => {
                let said = format!("The report could not be saved: {why}");
                text.label(ui, &said, Role::Body, caution, Some(wrap));
            }
            None => {}
        }

        crate::widgets::body(ui, |ui| {
            if let Some(Ok(report)) = self.report.clone() {
                ui.add_space(20.0);
                text.label(ui, "How old they are", Role::BodyStrong, ink, None);
                ui.add_space(8.0);
                card(ui, t, |ui| {
                    let mix = drivers::mix(&report);
                    bar(ui, t, &mix);
                    ui.add_space(8.0);
                    for (freshness, count) in &mix {
                        legend(
                            ui,
                            text,
                            t,
                            freshness_color(*freshness, t),
                            freshness.label(),
                            *count,
                        );
                    }
                    ui.add_space(4.0);
                    let said = "Windows drivers are kept current by Windows Update. Old ones from other makers are worth a look when they are for graphics, network, sound or storage.";
                    let room = ui.available_width();
                    text.label(
                        ui,
                        said,
                        Role::Body,
                        Ink::new(t.secondary, t.card),
                        Some(room),
                    );
                });

                if !report.problems.is_empty() {
                    ui.add_space(20.0);
                    let heading = format!(
                        "{} with a problem",
                        plural(report.problems.len(), "device", "devices")
                    );
                    text.label(ui, &heading, Role::BodyStrong, ink, None);
                    ui.add_space(8.0);
                    ui.spacing_mut().item_spacing.y = row::SPACING;
                    for problem in &report.problems {
                        let code = format!("Code {}", problem.code);
                        Row::new("\u{E7BA}", &problem.device, problem.meaning())
                            .status(&code)
                            .show(ui, text, t, |_, _| ());
                    }
                }

                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    let heading = if self.show_all {
                        "All drivers"
                    } else {
                        "Worth a look"
                    };
                    text.label(ui, heading, Role::BodyStrong, ink, None);
                    ui.add_space(16.0);
                    CheckBox::new(&mut self.show_all, "Show all drivers")
                        .ground(ground)
                        .show(ui, text, t);
                });
                ui.add_space(8.0);
                let today = fusionpc_core::system::today();
                let list = drivers::shown(&report, self.show_all);
                if list.is_empty() {
                    let said = "No driver is old, getting old or unsigned.";
                    text.label(ui, said, Role::Body, quiet, None);
                }
                ui.spacing_mut().item_spacing.y = row::SPACING;
                let mut find = None;
                for (index, item) in list {
                    let word = if item.unsigned {
                        "Not signed"
                    } else {
                        item.freshness.label()
                    };
                    let line = drivers::driver_line(item, today);
                    Row::new("\u{E964}", &item.driver.device, &line)
                        .status(word)
                        .show(ui, text, t, |ui, text| {
                            if item.freshness != Freshness::Windows
                                && Button::new("Find a newer driver")
                                    .show(ui, text, t)
                                    .clicked()
                            {
                                find = Some(index);
                            }
                        });
                }
                if let Some(item) = find.and_then(|i| report.drivers.get(i)) {
                    drivers::find_newer(item);
                }
                ui.add_space(8.0);
                let said = "\u{201c}Find a newer driver\u{201d} searches the web in your browser. Get drivers from Windows Update or the maker\u{2019}s own site.";
                text.label(ui, said, Role::Body, quiet, Some(wrap));
            }

            ui.add_space(20.0);
            text.label(ui, "Back up and restore", Role::BodyStrong, ink, None);
            ui.add_space(8.0);
            let busy = self.copying.is_some();
            let mut backup = false;
            card(ui, t, |ui| {
                let on_card = Ink::new(t.secondary, t.card);
                let room = ui.available_width();
                let said = "Copies the drivers you installed (not Windows\u{2019} own) into a folder, so a fresh Windows can get them back.";
                text.label(ui, said, Role::Body, on_card, Some(room));
                ui.add_space(8.0);
                TextField::new(&mut self.folder, "A folder, like D:\\Backups\\Drivers")
                    .width(room.min(560.0))
                    .enabled(!busy)
                    .show(ui, text, t);
                ui.add_space(8.0);
                let ready = self.elevated && !busy && !self.folder.trim().is_empty();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    backup = Button::new("Back up drivers")
                        .enabled(ready)
                        .show(ui, text, t)
                        .clicked();
                    if Button::new("Restore from this folder")
                        .enabled(ready)
                        .show(ui, text, t)
                        .clicked()
                    {
                        action = Some(Action::Ask(Question::new(
                            "Install the drivers from this folder?",
                            vec![self.folder.trim().to_string()],
                            "Install them",
                        )));
                    }
                    if !self.elevated
                        && Button::new("Run as administrator")
                            .shield(true)
                            .show(ui, text, t)
                            .clicked()
                    {
                        action = Some(Action::RunAsAdmin);
                    }
                });
                if !self.elevated {
                    ui.add_space(6.0);
                    let said = "Backing up and restoring need administrator rights.";
                    text.label(ui, said, Role::Body, on_card, Some(room));
                }
                if busy {
                    ui.add_space(6.0);
                    let said = "Working on drivers. This can take a few minutes.";
                    text.label(ui, said, Role::Body, on_card, Some(room));
                    ui.scope(|ui| {
                        ui.set_max_width(320.0);
                        ProgressBar::new(None).show(ui, t);
                    });
                }
                if let Some(note) = &self.note {
                    ui.add_space(6.0);
                    let (line, color) = match note {
                        Ok(line) => (line, t.text),
                        Err(line) => (line, t.caution),
                    };
                    text.label(ui, line, Role::Body, Ink::new(color, t.card), Some(room));
                }
            });
            if backup {
                self.copy(ui.ctx(), false);
            }
            action
        })
    }
}

/// A bar split into the kinds of driver, each as wide as its share.
fn bar(ui: &mut Ui, t: &Theme, mix: &[(Freshness, usize)]) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 12.0), Sense::hover());
    let total: usize = mix.iter().map(|(_, n)| n).sum();
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), t.track);
    if total == 0 {
        return;
    }
    let mut x = rect.left();
    for (index, (freshness, count)) in mix.iter().enumerate() {
        let w = rect.width() * (*count as f32 / total as f32);
        let piece = Rect::from_min_max(pos2(x, rect.top()), pos2(x + w, rect.bottom()));
        let first = index == 0;
        let last = index + 1 == mix.len();
        let corner = CornerRadius {
            nw: if first { 6 } else { 0 },
            sw: if first { 6 } else { 0 },
            ne: if last { 6 } else { 0 },
            se: if last { 6 } else { 0 },
        };
        ui.painter()
            .rect_filled(piece, corner, freshness_color(*freshness, t));
        x += w;
    }
}

/// One line of the legend: the colour, the kind and how many.
fn legend(ui: &mut Ui, text: &mut Text, t: &Theme, color: Color32, label: &str, count: usize) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(2), color);
        ui.add_space(4.0);
        let ink = Ink::new(t.text, t.card);
        // The counts line up in a column.
        ui.allocate_ui_with_layout(
            vec2(LEGEND, 20.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(LEGEND);
                text.label(ui, label, Role::Body, ink, None);
            },
        );
        text.label(
            ui,
            &count.to_string(),
            Role::Body,
            Ink::new(t.secondary, t.card),
            None,
        );
    });
}
