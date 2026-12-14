//! Security: what Windows protects (`fusionpc_core::security`), as the WinUI page shows it. A
//! Turn on button for what FusionPC can switch back on itself (the firewall and real-time
//! protection, `fusionpc_core::protect`), a switch for the personal choices (unwanted-app
//! blocking, sample submission, ransomware and network protection, AutoPlay), Defender's scans
//! and definitions, what it found, safer DNS and User Account Control. Tamper protection and
//! memory integrity open Windows Security instead, the only place Windows lets them change.
//!
//! Switches run one at a time in the background and show where they were put until Windows is
//! read again (`security::Switching`). Turning off what leaves the PC open asks first. While the
//! page is open, Windows is read again every 15 seconds.

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Ui};
use fusionpc_core::defender::{self, ScanEnd, ScanRun};
use fusionpc_core::protect::Protection;
use fusionpc_core::registry::SystemRegistry;
use fusionpc_core::security::{self, Check, Findings, State, Switching};

use crate::text::{Ink, Role, Text};
use crate::theme::{self, Theme};
use crate::widgets::{Button, DropDown, ProgressBar, Question, Row, Toggle, row};

/// What the page asks the shell to do.
pub enum Action {
    /// Ask this question; a yes goes back through [`SecurityPage::confirmed`].
    Ask(Question),
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
    /// Open the Catalog of programs to install.
    Catalog,
}

/// How often the page reads Windows again while it is open.
const REFRESH_EVERY: Duration = Duration::from_secs(15);
/// How often Defender's log is read while a scan runs.
const SCAN_POLL_EVERY: Duration = Duration::from_secs(1);
/// How long the last scan's result stays under its row.
const SCAN_SHOWN_FOR: u64 = 24 * 3600;

type Job = Receiver<Result<String, String>>;

/// The scan's Stop button, before and after it is pressed: it keeps the width of the wider.
const STOP_LABELS: [&str; 2] = ["Stop", "Stopping\u{2026}"];

/// The speed test's slot under Safer DNS: two lines of status and two of the note.
const SPEED_HEIGHT: f32 = 72.0;

pub struct SecurityPage {
    findings: Option<Findings>,
    reading: Option<(u32, Receiver<Findings>)>,
    last_read: Option<Instant>,
    switching: Switching,
    switch_job: Option<Job>,
    /// A protection that leaves the PC open is about to change: the question is showing.
    confirm: Option<(Protection, bool)>,
    dns_job: Option<Job>,
    /// Safer DNS's speed test: running, then its line (or why it could not run).
    speed_job: Option<Receiver<Result<String, String>>>,
    speed: Option<Result<String, String>>,
    update_job: Option<Job>,
    last_scan: Option<ScanRun>,
    scan_asked: Option<(bool, u64)>,
    scan_read: Option<Receiver<Option<ScanRun>>>,
    scan_next: Option<Instant>,
    scan_stopping: Option<Receiver<Result<(), String>>>,
    note: Option<Result<String, String>>,
    elevated: bool,
    /// The lists' choices, as shown.
    dns: usize,
    uac: usize,
}

impl Default for SecurityPage {
    fn default() -> Self {
        Self {
            findings: None,
            reading: None,
            last_read: None,
            switching: Switching::default(),
            switch_job: None,
            confirm: None,
            dns_job: None,
            speed_job: None,
            speed: None,
            update_job: None,
            last_scan: None,
            scan_asked: None,
            scan_read: None,
            scan_next: None,
            scan_stopping: None,
            note: None,
            elevated: fusionpc_win::is_elevated() == Some(true),
            dns: 0,
            uac: 1,
        }
    }
}

fn spawn<T: Send + 'static>(
    ctx: &egui::Context,
    job: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (send, receive) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = send.send(job());
        ctx.request_repaint();
    });
    receive
}

/// The mark and colour a state shows with.
fn look(state: State, t: &Theme) -> (&'static str, Color32) {
    match state {
        State::On => ("\u{E73E}", theme::AREA_FINE),
        State::Off => ("\u{E7BA}", t.caution),
        State::Unknown => ("\u{E897}", t.secondary),
    }
}

impl SecurityPage {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        (self.switch_job.is_some()
            || self.dns_job.is_some()
            || self.update_job.is_some()
            || self.scan_stopping.is_some())
        .then_some("changing Windows Security")
    }

    /// What Windows said last, for the search box.
    pub fn findings(&self) -> Option<&Findings> {
        self.findings.as_ref()
    }

    fn read(&mut self, ctx: &egui::Context) {
        if self.reading.is_some() {
            return;
        }
        let started = self.switching.read_started();
        let job = spawn(ctx, || security::read(&SystemRegistry));
        self.reading = Some((started, job));
        self.last_read = Some(Instant::now());
    }

    fn poll_scan(&mut self, ctx: &egui::Context) {
        if self.scan_read.is_none() {
            self.scan_read = Some(spawn(ctx, security::read_scan));
        }
    }

    /// Runs the next moved switch, or reads Windows again after the last.
    fn next_switch(&mut self, ctx: &egui::Context) {
        if self.switch_job.is_some() {
            return;
        }
        match self.switching.next_move() {
            Some((fix, on)) => {
                self.switch_job = Some(spawn(ctx, move || security::switch(fix, on)))
            }
            None if self.switching.idle() => self.read(ctx),
            None => {}
        }
    }

    /// A switch moved or a button was pressed: `on` is where it should go. Turning off what
    /// leaves the PC open asks first, unless `confirmed`.
    fn fix(
        &mut self,
        ctx: &egui::Context,
        fix: Protection,
        on: bool,
        confirmed: bool,
    ) -> Option<Action> {
        if fix == Protection::MemoryIntegrity && on {
            let _ = fusionpc_win::shell_open("windowsdefender://coreisolation", "");
            self.note = Some(Ok(
                "Windows Security switches memory integrity on after checking your drivers.".into(),
            ));
            return None;
        }
        if fix.asks_before(on) && !confirmed {
            let findings = self.findings.clone().unwrap_or_default();
            let yes = match (fix, on) {
                (Protection::UacLevel(_), _) => "Never notify",
                (_, true) => "Turn on",
                _ => "Turn off",
            };
            self.confirm = Some((fix, on));
            return Some(Action::Ask(Question::new(
                "Are you sure?",
                vec![security::confirm_text(fix, on, &findings)],
                yes,
            )));
        }
        if self.switching.idle() {
            self.note = None;
        }
        self.switching.moved(fix, on);
        self.next_switch(ctx);
        None
    }

    /// The person said yes to turning off what leaves the PC open.
    pub fn confirmed(&mut self, ctx: &egui::Context) {
        if let Some((fix, on)) = self.confirm.take() {
            self.fix(ctx, fix, on, true);
        }
    }

    /// The person said no: the switch goes back to where Windows has it.
    pub fn cancelled(&mut self) {
        self.confirm = None;
    }

    /// Where a switch shows: where the person put it while that is on its way.
    fn shown(&self, fix: Protection) -> Option<bool> {
        self.confirm
            .filter(|(asked, _)| *asked == fix)
            .map(|(_, on)| on)
            .or_else(|| self.switching.shown(fix))
    }

    fn take_in(&mut self, ctx: &egui::Context) {
        if let Some((started, reading)) = &self.reading
            && let Ok(mut found) = reading.try_recv()
        {
            let started = *started;
            self.reading = None;
            if self.switching.read_arrived(started) {
                // Defender may not answer while it updates; its rows must not vanish meanwhile.
                if found.defender_status.is_none()
                    && let Some(old) = &mut self.findings
                {
                    found.defender_status = old.defender_status.take();
                }
                self.dns = security::dns_index(found.dns.as_ref()).unwrap_or(0);
                self.uac = found.uac_level.unwrap_or(4);
                self.findings = Some(found);
            } else {
                self.read(ctx);
            }
        }
        if let Some(job) = &self.switch_job
            && let Ok(result) = job.try_recv()
        {
            self.switch_job = None;
            self.switching.finished();
            // When several ran, a failure stays on screen over a later success.
            if result.is_err() || !matches!(self.note, Some(Err(_))) {
                self.note = Some(result);
            }
            self.next_switch(ctx);
        }
        if let Some(job) = &self.speed_job
            && let Ok(result) = job.try_recv()
        {
            self.speed_job = None;
            self.speed = Some(result);
        }
        for slot in [&mut self.dns_job, &mut self.update_job] {
            if let Some(job) = slot
                && let Ok(result) = job.try_recv()
            {
                *slot = None;
                self.note = Some(result);
                self.last_read = None;
            }
        }
        if let Some(job) = &self.scan_stopping
            && let Ok(result) = job.try_recv()
        {
            self.scan_stopping = None;
            if let Err(why) = result {
                self.note = Some(Err(format!("The scan could not be stopped: {why}")));
            }
        }
        if let Some(job) = &self.scan_read
            && let Ok(run) = job.try_recv()
        {
            self.scan_read = None;
            let was_running = self.last_scan.as_ref().is_some_and(|r| r.ended.is_none());
            let now = security::seconds_now();
            if let Some((_, asked)) = self.scan_asked {
                if run.as_ref().is_some_and(|r| r.started + 2 >= asked) {
                    self.scan_asked = None;
                } else if now.saturating_sub(asked) > 30 {
                    self.scan_asked = None;
                    self.note = Some(Err(
                        "Defender did not start the scan. Windows Security can say why.".into(),
                    ));
                }
            }
            let running = run.as_ref().is_some_and(|r| r.ended.is_none());
            self.last_scan = run;
            if running || self.scan_asked.is_some() {
                self.scan_next = Some(Instant::now() + SCAN_POLL_EVERY);
                ctx.request_repaint_after(SCAN_POLL_EVERY);
            } else if was_running {
                self.last_read = None;
            }
        }
        if self.scan_next.is_some_and(|at| Instant::now() >= at) {
            self.scan_next = None;
            self.poll_scan(ctx);
        }
        // Read again every so often, so an antivirus installed outside FusionPC shows.
        if self.switching.idle()
            && self.switch_job.is_none()
            && self
                .last_read
                .is_none_or(|at| at.elapsed() >= REFRESH_EVERY)
        {
            self.read(ctx);
        }
        ctx.request_repaint_after(REFRESH_EVERY);
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        if self.findings.is_none() && self.last_scan.is_none() && self.scan_read.is_none() {
            self.poll_scan(ui.ctx());
        }
        self.take_in(ui.ctx());
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let mut action = None;
        let Some(findings) = self.findings.clone() else {
            text.label(
                ui,
                "Reading Windows Security\u{2026}",
                Role::Body,
                quiet,
                None,
            );
            ui.add_space(8.0);
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                ProgressBar::new(None).show(ui, t);
            });
            return None;
        };
        let line = format!(
            "{} Windows Security checks more than FusionPC does yet.",
            security::overview_line(&findings)
        );
        text.label(ui, &line, Role::Body, ink, Some(wrap));
        if let Some(note) = &self.note {
            let (line, color) = match note {
                Ok(line) => (line, theme::AREA_FINE),
                Err(line) => (line, t.caution),
            };
            text.label(ui, line, Role::Body, Ink::new(color, ground), Some(wrap));
        }
        if !self.elevated {
            ui.add_space(8.0);
            let said = "Windows Security\u{2019}s settings can only be changed as administrator.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            ui.add_space(6.0);
            if Button::new("Run as administrator")
                .shield(true)
                .show(ui, text, t)
                .clicked()
            {
                action = Some(Action::RunAsAdmin);
            }
        }
        crate::widgets::body(ui, |ui| {
            let mut wanted: Option<(Protection, bool)> = None;

            // ----- Virus & threat protection -----
            heading(ui, text, t, "Virus & threat protection");
            let none_on =
                !findings.antivirus.is_empty() && findings.antivirus.iter().all(|p| !p.on);
            for product in &findings.antivirus {
                let (state, word) = match (product.on, product.up_to_date) {
                    (true, true) => (State::On, "On"),
                    (true, false) => (State::Off, "Definitions out of date"),
                    (false, _) if none_on => (State::Off, "Off"),
                    (false, _) => (State::Unknown, "Off"),
                };
                let detail = if product.is_defender() {
                    if product.on {
                        "Windows\u{2019} own antivirus"
                    } else {
                        "Windows\u{2019} own antivirus. It steps aside when another antivirus is in charge."
                    }
                } else if none_on {
                    "Antivirus. It is off, and so is every other antivirus, so nothing protects this PC."
                } else {
                    "Antivirus"
                };
                Row::new("\u{E83D}", &product.name, detail)
                    .status(word)
                    .status_color(look(state, t).1)
                    .show(ui, text, t, |ui, text| {
                        let said = format!("Open {}", product.name);
                        if fusionpc_core::antivirus::can_open(&product.open)
                            && Button::new("Open")
                                .spoken(&said)
                                .show(ui, text, t)
                                .clicked()
                        {
                            open_antivirus(&product.open);
                        }
                    });
            }
            let defender_on = findings
                .defender
                .first()
                .is_some_and(|c| c.state == State::On);
            if let Some(status) = findings.defender_status.as_ref().filter(|_| defender_on) {
                self.scans_row(ui, text, t, status, &mut action);
            }
            let glyphs = ["\u{EA18}", "\u{E72E}", "\u{E898}", "\u{E71C}", "\u{E753}"];
            if let Some(product) = findings.in_charge() {
                let detail = format!(
                    "{} is in charge, so Defender\u{2019}s real-time protection and its settings are off. They are not counted as warnings; they return if {} is removed.",
                    product.name, product.name
                );
                let status = format!("Managed by {}", product.name);
                Row::new(
                    "\u{EA18}",
                    "Windows Defender\u{2019}s own settings",
                    &detail,
                )
                .status(&status)
                .show(ui, text, t, |_, _| ());
            } else {
                for (check, glyph) in findings.defender.iter().zip(glyphs) {
                    self.check_row(
                        ui,
                        text,
                        t,
                        check,
                        glyph,
                        security::DEFENDER_PAGE,
                        &mut wanted,
                        &mut action,
                    );
                }
            }
            if let Some(status) = findings.defender_status.as_ref().filter(|_| defender_on) {
                for (name, detail, glyph, on, fix) in [
                    (
                        "Ransomware protection",
                        "Only programs you allow may change files in Documents, Pictures and the like. Some programs may need allowing.",
                        "\u{E8D7}",
                        status.ransomware,
                        Protection::RansomwareProtection,
                    ),
                    (
                        "Network protection",
                        "Blocks connections to sites Microsoft knows are harmful, in every program, not only the browser.",
                        "\u{E774}",
                        status.network,
                        Protection::NetworkProtection,
                    ),
                ] {
                    if let Some(on) = on {
                        self.choice_row(ui, text, t, name, detail, glyph, on, fix, &mut wanted);
                    }
                }
                self.detection_rows(ui, text, t, status);
            }
            Row::new(
            "\u{E719}",
            "Another antivirus",
            "The catalog has Malwarebytes, ESET, Bitdefender and on-demand scanners, installed through WinGet. A full antivirus makes Windows\u{2019} own Defender step aside; a scanner such as Malwarebytes or AdwCleaner works next to it.",
        )
        .show(ui, text, t, |ui, text| {
            if Button::new("Browse").show(ui, text, t).clicked() {
                action = Some(Action::Catalog);
            }
        });

            // ----- App & browser control -----
            heading(ui, text, t, "App & browser control");
            for check in &findings.app_control {
                self.check_row(
                    ui,
                    text,
                    t,
                    check,
                    "\u{E8A1}",
                    security::APP_BROWSER_PAGE,
                    &mut wanted,
                    &mut action,
                );
            }
            if let Some(state) = findings.smart_app_control {
                let (word, detail) = match state {
                    1 => ("On", "Windows runs only apps it knows to be safe"),
                    2 => (
                        "Learning",
                        "Windows is learning whether this PC suits it; it switches itself on or off",
                    ),
                    _ => (
                        "Off",
                        "Off. Windows only lets you turn it on again by reinstalling Windows.",
                    ),
                };
                let button = if state == 0 || state > 2 {
                    "Learn more"
                } else {
                    "Open settings"
                };
                Row::new("\u{E83D}", "Smart App Control", detail)
                    .status(word)
                    .show(ui, text, t, |ui, text| {
                        if Button::new(button)
                            .fits(&["Learn more", "Open settings"])
                            .show(ui, text, t)
                            .clicked()
                        {
                            let _ = fusionpc_win::shell_open(security::APP_BROWSER_PAGE, "");
                        }
                    });
            }
            if let Some(blocked) = findings.autoplay_blocked {
                self.choice_row(
                ui,
                text,
                t,
                "Block AutoPlay",
                "A USB stick, disc or phone starts nothing by itself when plugged in; you open it yourself.",
                "\u{E7F1}",
                blocked,
                Protection::AutoPlayBlocked,
                &mut wanted,
            );
            }

            // ----- Firewall & network -----
            heading(ui, text, t, "Firewall & network");
            for check in &findings.firewall {
                self.check_row(
                    ui,
                    text,
                    t,
                    check,
                    "\u{E839}",
                    security::FIREWALL_PAGE,
                    &mut wanted,
                    &mut action,
                );
            }
            if let Some(current) = &findings.dns {
                let (items, _) = security::dns_choices(current);
                let names: Vec<&str> = items.iter().map(String::as_str).collect();
                let detail = match current {
                    fusionpc_core::dns::Current::Provider(p) => p.description,
                    _ => {
                        "Your router answers which address a name has, unencrypted. A public resolver over DNS over HTTPS keeps the lookups private on the way and can block known bad sites."
                    }
                };
                if security::dns_index(Some(current)).is_none() {
                    self.dns = items.len() - 1;
                }
                let before = self.dns;
                let busy = self.dns_job.is_some();
                let mut test = false;
                let testing = self.speed_job.is_some();
                Row::new("\u{E774}", "Safer DNS", detail).show(ui, text, t, |ui, text| {
                    // Right to left: the list sits at the edge, the test beside it.
                    DropDown::new("security-dns", &mut self.dns, &names)
                        .name("DNS resolver")
                        .enabled(self.elevated && !busy)
                        .width(260.0)
                        .show(ui, text, t);
                    test = Button::new("Test speed")
                        .enabled(!testing)
                        .show(ui, text, t)
                        .clicked();
                });
                if test {
                    self.speed = None;
                    self.speed_job = Some(spawn(ui.ctx(), || {
                        fusionpc_core::dns::speed_test_here()
                            .map(|timings| fusionpc_core::dns::speed_line(&timings))
                            .map_err(|e| e.to_string())
                    }));
                }
                // One slot for the status and the note in every state, so the rows below never
                // move: a longer line scrolls inside it.
                let wrap = ui.available_width();
                let quiet = Ink::new(t.secondary, t.window);
                let (status, ink) = if testing {
                    ("Timing each resolver\u{2026}".to_string(), quiet)
                } else {
                    match &self.speed {
                        None => (
                            "Test speed asks each resolver a few times from this PC; nothing changes."
                                .to_string(),
                            quiet,
                        ),
                        Some(Ok(line)) => (line.clone(), Ink::new(t.text, t.window)),
                        Some(Err(why)) => (
                            format!("The speed test could not run: {why}"),
                            Ink::new(t.caution, t.window),
                        ),
                    }
                };
                egui::ScrollArea::vertical()
                    .id_salt("security-dns-speed")
                    .max_height(SPEED_HEIGHT)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_height(SPEED_HEIGHT);
                        text.label(ui, &status, Role::Body, ink, Some(wrap));
                        text.label(
                            ui,
                            fusionpc_core::dns::SPEED_NOTE,
                            Role::Caption,
                            quiet,
                            Some(wrap),
                        );
                    });
                if self.dns != before && self.dns <= fusionpc_core::dns::PROVIDERS.len() {
                    let index = self.dns;
                    self.note = None;
                    self.dns_job = Some(spawn(ui.ctx(), move || security::set_dns(index)));
                }
            }
            for check in &findings.network_more {
                let (glyph, page) = if check.name == "Hosts file" {
                    ("\u{E8A5}", security::HOSTS_FOLDER)
                } else {
                    ("\u{E8AF}", security::FIREWALL_PAGE)
                };
                self.check_row(ui, text, t, check, glyph, page, &mut wanted, &mut action);
            }

            // ----- Device security -----
            heading(ui, text, t, "Device security");
            for check in findings.device_more.iter().chain(&findings.device) {
                self.check_row(
                    ui,
                    text,
                    t,
                    check,
                    "\u{E770}",
                    security::DEVICE_PAGE,
                    &mut wanted,
                    &mut action,
                );
            }
            if let Some(encrypted) = findings.bitlocker {
                let detail = if encrypted {
                    "The system drive is encrypted: a lost or stolen PC does not give away its files"
                } else {
                    "The system drive is not encrypted. Turn it on in Control Panel > BitLocker Drive Encryption, and keep the recovery key safe."
                };
                Row::new("\u{E72E}", "BitLocker drive encryption", detail)
                    .status(if encrypted { "On" } else { "Off" })
                    .show(ui, text, t, |ui, text| {
                        if Button::new("Open settings").show(ui, text, t).clicked() {
                            let _ = fusionpc_win::shell_open(security::BITLOCKER_PAGE, "");
                        }
                    });
            }

            // ----- Account -----
            heading(ui, text, t, "Account");
            for check in &findings.account {
                let word = match check.state {
                    State::On => "Microsoft account",
                    State::Off => "Local account",
                    State::Unknown => "Unknown",
                };
                Row::new("\u{E77B}", "Account type", &check.detail)
                    .status(word)
                    .show(ui, text, t, |ui, text| {
                        if Button::new("Open settings").show(ui, text, t).clicked() {
                            let _ = fusionpc_win::shell_open(security::ACCOUNT_PAGE, "");
                        }
                    });
            }
            if let Some(check) = findings.uac.first() {
                let mut items: Vec<&str> = security::UAC_NAMES.to_vec();
                if findings.uac_level.is_none() {
                    items.push("Off or set by hand");
                }
                let before = self.uac;
                let pending = self.switching.uac_pending();
                Row::new("\u{E7EF}", "User Account Control", &check.detail).show(
                    ui,
                    text,
                    t,
                    |ui, text| {
                        DropDown::new("security-uac", &mut self.uac, &items)
                            .name("User Account Control level")
                            .enabled(self.elevated && !pending)
                            .width(260.0)
                            .show(ui, text, t);
                    },
                );
                if self.uac != before && self.uac < 4 && Some(self.uac) != findings.uac_level {
                    let level = u8::try_from(self.uac).unwrap_or(1);
                    wanted = Some((Protection::UacLevel(level), true));
                }
            }
            if security::offers_local_account(&findings) {
                Row::new(
                "\u{E77B}",
                "Switch to a local account",
                "Windows asks for your Microsoft account password or PIN, then for a new local user name and password.",
            )
            .show(ui, text, t, |ui, text| {
                if Button::new("Open account settings").show(ui, text, t).clicked() {
                    let _ = fusionpc_win::shell_open("ms-settings:otherusers", "");
                }
            });
                for line in [
                    "Before you start, check that your files are in OneDrive and that you have saved your BitLocker recovery key.",
                    "If the option is missing, turn off \u{201c}only allow Windows Hello sign-in for Microsoft accounts\u{201d} under Sign-in options.",
                ] {
                    text.label(ui, line, Role::Body, quiet, Some(wrap));
                }
            }
            ui.add_space(12.0);
            let said = "Tamper protection opens Windows Security: Windows lets only it change it. Switching memory integrity on opens Windows Security too, because it checks that every driver works with it first; switching it off takes effect after a restart.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));

            if let Some((fix, on)) = wanted
                && let Some(asked) = self.fix(ui.ctx(), fix, on, false)
            {
                action = Some(asked);
            }
            action
        })
    }

    /// One protection: its state, and a switch for a choice, Turn on for what FusionPC can switch
    /// back on, or the Windows page that changes it.
    #[allow(clippy::too_many_arguments)]
    fn check_row(
        &self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        check: &Check,
        glyph: &str,
        page: &'static str,
        wanted: &mut Option<(Protection, bool)>,
        action: &mut Option<Action>,
    ) {
        let word = security::state_word(check);
        let choice = check
            .fix
            .filter(|f| f.is_choice() && check.state != State::Unknown);
        Row::new(glyph, check.name, &check.detail)
            .status(if choice.is_some() { "" } else { word })
            .status_color(look(check.state, t).1)
            .show(ui, text, t, |ui, text| {
                if let Some(fix) = choice {
                    let mut on = self
                        .shown(fix)
                        .unwrap_or_else(|| security::switch_on(check));
                    if Toggle::new(&mut on, "")
                        .name(check.name)
                        .enabled(self.elevated)
                        .show(ui, text, t)
                        .changed()
                    {
                        *wanted = Some((fix, on));
                    }
                    return;
                }
                let off = check.state == State::Off;
                if let (true, Some(fix)) = (off, check.fix) {
                    let waiting = self.switching.shown(fix).is_some();
                    if !self.elevated {
                        if Button::new(fix.fix_label())
                            .shield(true)
                            .show(ui, text, t)
                            .clicked()
                        {
                            *action = Some(Action::RunAsAdmin);
                        }
                    } else if Button::new(fix.fix_label())
                        .enabled(!waiting)
                        .show(ui, text, t)
                        .clicked()
                    {
                        *wanted = Some((fix, true));
                    }
                    return;
                }
                let always = matches!(check.name, "Tamper protection" | "Hosts file");
                let label = match check.name {
                    "Secure Boot" => None,
                    "Hosts file" => Some("Open folder"),
                    _ => Some("Open settings"),
                };
                if let Some(label) = label
                    && (off || always)
                    && Button::new(label).show(ui, text, t).clicked()
                {
                    let _ = fusionpc_win::shell_open(page, "");
                }
            });
    }

    /// A personal choice with a switch.
    #[allow(clippy::too_many_arguments)]
    fn choice_row(
        &self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        name: &str,
        detail: &str,
        glyph: &str,
        on: bool,
        fix: Protection,
        wanted: &mut Option<(Protection, bool)>,
    ) {
        let mut shown = self.shown(fix).unwrap_or(on);
        let (_, response) = Row::new(glyph, name, detail).show(ui, text, t, |ui, text| {
            Toggle::new(&mut shown, "")
                .name(name)
                .enabled(self.elevated)
                .show(ui, text, t)
        });
        if response.changed() {
            *wanted = Some((fix, shown));
        }
    }

    /// Defender's scans and definitions in one line, with buttons to scan and update, and the
    /// running scan or the last one's result under it.
    fn scans_row(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        status: &defender::Status,
        action: &mut Option<Action>,
    ) {
        let now = security::seconds_now();
        let running_scan = self.last_scan.as_ref().filter(|r| r.ended.is_none());
        let scanning = self.scan_asked.is_some() || running_scan.is_some();
        let updating = self.update_job.is_some();
        let line = match (self.scan_asked, running_scan) {
            (Some((true, _)), _) => "Starting the full scan\u{2026}".to_string(),
            (Some((false, _)), _) => "Starting the quick scan\u{2026}".to_string(),
            (None, Some(run)) => defender::scan_words(run, now),
            (None, None) if updating => {
                "Asking Windows Update for Defender\u{2019}s newest definitions.".to_string()
            }
            (None, None) => format!(
                "Quick scan {} \u{b7} full scan {} \u{b7} definitions updated {}",
                defender::age_words(status.quick_scan_age_days),
                defender::age_words(status.full_scan_age_days),
                defender::age_words(status.definitions_age_days)
            ),
        };
        let started = running_scan.is_some();
        let mut clicked: Option<&str> = None;
        Row::new("\u{E721}", "Scans and definitions", &line).show(ui, text, t, |ui, text| {
            let enabled = !scanning && !updating;
            // `fits`: the labels a button switches between, so it keeps one width.
            let mut button = |label: &'static str, fits: &'static [&'static str], enabled: bool| {
                let mut b = Button::new(label)
                    .fits(fits)
                    .enabled(enabled || !self.elevated);
                if !self.elevated {
                    b = b.shield(true);
                }
                if b.show(ui, text, t).clicked() {
                    clicked = Some(label);
                }
            };
            if scanning {
                let [stop, stopping] = STOP_LABELS;
                let label = if self.scan_stopping.is_some() {
                    stopping
                } else {
                    stop
                };
                button(label, &STOP_LABELS, started && self.scan_stopping.is_none());
            } else {
                // Laid out from the right: the last first.
                button("Update", &[], enabled);
                button("Full scan", &[], enabled);
                button("Quick scan", &[], enabled);
            }
        });
        if let Some(label) = clicked {
            if !self.elevated {
                *action = Some(Action::RunAsAdmin);
            } else {
                match label {
                    "Quick scan" | "Full scan" => {
                        let full = label == "Full scan";
                        match security::start_scan(full) {
                            Ok(()) => {
                                self.scan_asked = Some((full, now));
                                self.poll_scan(ui.ctx());
                            }
                            Err(why) => {
                                self.note = Some(Err(format!("The scan could not start: {why}")));
                            }
                        }
                    }
                    "Update" => {
                        self.note = None;
                        self.update_job = Some(spawn(ui.ctx(), security::update_defender));
                    }
                    _ => {
                        self.scan_stopping = Some(spawn(ui.ctx(), security::stop_scan));
                    }
                }
            }
        }
        let wrap = ui.available_width();
        if scanning {
            ui.add_space(4.0);
            ui.scope(|ui| {
                ui.set_max_width(320.0);
                ProgressBar::new(None).show(ui, t);
            });
        } else if let Some(run) = self
            .last_scan
            .as_ref()
            .filter(|run| now.saturating_sub(run.started) < SCAN_SHOWN_FOR)
        {
            let fine = matches!(run.ended, Some((ScanEnd::Finished, _))) && run.threats == 0;
            let color = if fine { theme::AREA_FINE } else { t.caution };
            let said = defender::scan_words(run, now);
            text.label(ui, &said, Role::Body, Ink::new(color, t.window), Some(wrap));
        }
        ui.add_space(4.0);
    }

    /// What Defender found lately: the newest few, or a calm line when nothing was.
    fn detection_rows(&self, ui: &mut Ui, text: &mut Text, t: &Theme, status: &defender::Status) {
        if status.detections.is_empty() {
            Row::new(
                "\u{E73E}",
                "Threats found",
                "Defender has found nothing it keeps a record of.",
            )
            .status("None")
            .show(ui, text, t, |_, _| ());
            return;
        }
        for found in status.detections.iter().take(5) {
            let when = found
                .date
                .map_or_else(String::new, |d| format!("{d} \u{b7} "));
            let detail = format!("{when}{}", found.resource);
            let word = if found.handled {
                "Dealt with"
            } else {
                "Needs a look"
            };
            Row::new("\u{E7BA}", &found.name, &detail)
                .status(word)
                .show(ui, text, t, |ui, text| {
                    if Button::new("Details").show(ui, text, t).clicked() {
                        let _ = fusionpc_win::shell_open(security::PROTECTION_HISTORY_PAGE, "");
                    }
                });
        }
    }
}

/// A group's heading.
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

/// Opens an antivirus program's own window, by what it registered with Security Center.
fn open_antivirus(open_with: &str) {
    // Windows Security has no program of its own to start: its page opens.
    if open_with.eq_ignore_ascii_case("windowsdefender://") {
        let _ = fusionpc_win::shell_open("windowsdefender://", "");
        return;
    }
    let program = fusionpc_core::antivirus::launcher(open_with);
    let _ = fusionpc_win::shell_open(
        &program,
        fusionpc_core::antivirus::launch_arguments(&program),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2, vec2};

    /// Where `label` is drawn on one frame of the page.
    fn top_of(page: &mut SecurityPage, ctx: &egui::Context, label: &str) -> f64 {
        ctx.enable_accesskit();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let mut text = Text::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 4000.0))),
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

    /// Where the left edge of the button named `label` is drawn on one frame of the scans row.
    fn left_of_scan_button(page: &mut SecurityPage, label: &str) -> f64 {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let mut text = Text::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 400.0))),
            ..Default::default()
        };
        let status = defender::Status::default();
        let mut out = ctx.run_ui(input, |ui| {
            let mut action = None;
            page.scans_row(ui, &mut text, &t, &status, &mut action);
        });
        out.textures_delta.clear();
        let tree = out.platform_output.accesskit_update.expect("a tree");
        tree.nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .and_then(|(_, n)| n.bounds())
            .map(|b| b.x0)
            .expect("drawn")
    }

    #[test]
    fn stopping_a_scan_does_not_move_the_stop_button() {
        let mut page = SecurityPage {
            scan_asked: Some((false, 0)),
            elevated: true,
            ..SecurityPage::default()
        };
        let [stop, stopping] = STOP_LABELS;
        let before = left_of_scan_button(&mut page, stop);
        let (_keep, job) = channel();
        page.scan_stopping = Some(job);
        let after = left_of_scan_button(&mut page, stopping);
        assert_eq!(before, after, "Stop keeps its place while it stops");
    }

    #[test]
    fn the_speed_test_never_moves_the_rows_below_it() {
        let ctx = egui::Context::default();
        let mut page = SecurityPage {
            findings: Some(Findings {
                dns: Some(fusionpc_core::dns::Current::Automatic),
                ..Findings::default()
            }),
            last_read: Some(Instant::now()),
            ..SecurityPage::default()
        };
        let below = "Device security";
        let _ = top_of(&mut page, &ctx, below);
        let idle = top_of(&mut page, &ctx, below);
        let (_keep, waiting) = channel();
        page.speed_job = Some(waiting);
        assert_eq!(top_of(&mut page, &ctx, below), idle, "testing");
        page.speed_job = None;
        page.speed = Some(Ok("Now (192.168.1.1) 2 ms \u{b7} Quad9 (9.9.9.9) 6 ms \u{b7} Cloudflare (1.1.1.1) 7 ms \u{b7} Google (8.8.8.8) 14 ms".to_string()));
        assert_eq!(top_of(&mut page, &ctx, below), idle, "results");
        page.speed = Some(Err("the network is unreachable".to_string()));
        assert_eq!(top_of(&mut page, &ctx, below), idle, "a failure");
    }
}
