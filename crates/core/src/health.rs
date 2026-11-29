//! The health report: a short list of things on this PC that are old, full or overdue, each
//! pointing to the tool that deals with it. Read-only.
//!
//! The checks are pure functions of a [`Probe`] (what the PC looks like), so they are tested with
//! a made-up PC. [`SystemProbe`] looks at the real one.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::dates::{Date, ago};
use crate::disk::DiskUsage;
use crate::drivers::{self, Driver, Freshness};
use crate::hardware::Hardware;
use crate::registry::{Hive, Registry, View};
use crate::system::{self, SystemInfo};
use crate::trend::Trend;
use crate::{startup, uninstall};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Severity {
    /// Fine, or just good to know.
    Info,
    /// Worth doing when convenient.
    Notice,
    /// Worth doing soon.
    Warning,
}

/// Where to go to deal with a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Tool {
    Cleaner,
    Drivers,
    Startup,
    Programs,
    Space,
    Duplicates,
    Disk,
    WindowsUpdate,
    WindowsSecurity,
    RestorePoints,
    Restart,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub id: &'static str,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub tool: Option<Tool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HealthReport {
    /// Most urgent first.
    pub findings: Vec<Finding>,
    /// Things that were checked and are fine, in plain words.
    pub fine: Vec<Fine>,
}

/// The line in [`HealthReport::fine`] when Windows Update has no software update waiting.
pub const NOTHING_WAITING: &str = "No Windows update is waiting.";

/// The line in [`HealthReport::fine`] when only Defender's virus definitions are waiting (Windows
/// Update's page then says updates are available, but they install themselves).
pub const ONLY_DEFINITIONS_WAITING: &str =
    "Only a virus definitions update is waiting; Windows installs it by itself.";

/// A check that is fine: its line, and the page it belongs to (which sorts it into the score
/// ring's areas, as a finding's tool does). In JSON it is only the line, as it always was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fine {
    pub text: String,
    pub tool: Option<Tool>,
}

impl Fine {
    pub fn of(tool: Option<Tool>, text: impl Into<String>) -> Fine {
        Fine {
            text: text.into(),
            tool,
        }
    }
}

impl std::ops::Deref for Fine {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

impl std::fmt::Display for Fine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl PartialEq<str> for Fine {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for Fine {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl Serialize for Fine {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.text)
    }
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "Good to know",
            Severity::Notice => "Worth doing",
            Severity::Warning => "Do soon",
        }
    }
}

impl Tool {
    /// Where to deal with it, as the app's menu names it (for the saved report).
    pub fn label(self) -> &'static str {
        match self {
            Tool::Cleaner => "Junk files",
            Tool::Drivers => "Drivers",
            Tool::Startup => "Startup",
            Tool::Programs => "Applications",
            Tool::Space => "Space",
            Tool::Duplicates => "Duplicates",
            Tool::Disk => "Disk",
            Tool::WindowsUpdate => "Windows Update",
            Tool::WindowsSecurity => "Windows Security",
            Tool::RestorePoints => "Restore points",
            Tool::Restart => "Restart the PC",
        }
    }
}

impl HealthReport {
    /// The report as a Markdown document that can be saved or sent to someone who is helping.
    /// It holds the Windows version and the findings, and nothing about files or accounts.
    /// `score` is the app's line about the health score, the same as on the Overview, so
    /// the page and the saved report say the same; without it the findings alone decide.
    pub fn markdown(&self, system: &str, today: Date, score: Option<&str>) -> String {
        let mut out = format!("# FusionPC health report\n\n{today} · {system}\n\n");
        if let Some(score) = score {
            out.push_str(&format!("{score}\n\n"));
        }
        if self.findings.is_empty() {
            if score.is_none() {
                out.push_str("Nothing needs attention.\n");
            }
        } else {
            out.push_str("## Needs attention\n\n");
            for f in &self.findings {
                out.push_str(&format!(
                    "- **{}** ({})\n  {}",
                    f.title,
                    f.severity.label(),
                    f.detail
                ));
                if let Some(tool) = f.tool {
                    out.push_str(&format!(" Where: {}.", tool.label()));
                }
                out.push('\n');
            }
        }
        if !self.fine.is_empty() {
            out.push_str("\n## Fine\n\n");
            for line in &self.fine {
                out.push_str(&format!("- {line}\n"));
            }
        }
        out
    }

    pub fn warnings(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == Severity::Warning)
            .count()
    }
}

/// What the report needs to know about the PC.
pub trait Probe {
    fn system(&self) -> SystemInfo;
    /// Time since the last full start.
    fn uptime(&self) -> Duration;
    fn restart_pending(&self) -> bool;
    fn drives(&self) -> Vec<(String, DiskUsage)>;
    fn startup_enabled(&self) -> usize;
    /// `None` if the drivers could not be listed.
    fn drivers(&self) -> Option<Vec<Driver>>;
    /// Files in Downloads not touched for a year: how many and how big.
    fn old_downloads(&self) -> Option<(u64, u64)>;
    /// Programs installed more than five years ago.
    fn old_programs(&self) -> usize;
    /// Days since FusionPC last cleaned, if it knows.
    fn days_since_clean(&self) -> Option<i64>;
    /// Windows Security, the firewall and the disks' own health reports, if they were collected.
    fn hardware(&self) -> Option<Hardware> {
        None
    }
    /// Drives whose free space has been falling, from the saved history.
    fn space_trends(&self) -> Vec<Trend> {
        Vec::new()
    }
    /// Devices Windows reports a problem with, if they were collected.
    fn driver_problems(&self) -> Vec<crate::drivers::Problem> {
        Vec::new()
    }
    /// How long Windows has been taking to start, in seconds, if the log was read.
    fn boot_seconds(&self) -> Option<u64> {
        None
    }
    /// Whether Defender is the running antivirus but has no scheduled scan. `None` when another
    /// antivirus is in charge or it cannot be read.
    fn defender_scans_missing(&self) -> Option<bool> {
        None
    }
}

/// Where Task Scheduler lists its tasks by folder; ordinary accounts may read it.
const TASK_TREE: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Schedule\TaskCache\Tree\Microsoft\Windows";

/// Whether Defender runs here without its scheduled scan task. They can disappear while another
/// antivirus is installed, and stay gone after it is removed, with nothing saying so.
pub fn defender_scans_missing(reg: &dyn Registry) -> Option<bool> {
    let running = reg
        .get(
            Hive::LocalMachine,
            View::Native,
            r"SOFTWARE\Microsoft\Windows Defender",
            "IsServiceRunning",
        )
        .ok()
        .flatten()?;
    if running.as_dword().is_none_or(|n| n == 0) {
        return None;
    }
    // Only an answer about the whole tree says anything about a task being gone.
    let folders = reg
        .subkeys(Hive::LocalMachine, View::Native, TASK_TREE)
        .ok()?;
    if folders.is_empty() {
        return None;
    }
    let tasks = reg
        .subkeys(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{TASK_TREE}\Windows Defender"),
        )
        .unwrap_or_default();
    Some(
        !tasks
            .iter()
            .any(|t| t.eq_ignore_ascii_case("Windows Defender Scheduled Scan")),
    )
}

fn human(bytes: u64) -> String {
    crate::describe::human(bytes)
}

fn finding(
    id: &'static str,
    severity: Severity,
    title: impl Into<String>,
    detail: impl Into<String>,
    tool: Option<Tool>,
) -> Finding {
    Finding {
        id,
        severity,
        title: title.into(),
        detail: detail.into(),
        tool,
    }
}

pub fn analyze(probe: &dyn Probe, today: Date) -> HealthReport {
    let mut findings = Vec::new();
    let mut fine = Vec::new();

    // Windows itself.
    let info = probe.system();
    if let Some(end) = info.build.and_then(system::end_of_servicing) {
        let left = today.days_until(end);
        if left < 0 {
            findings.push(finding(
                "windows-unsupported",
                Severity::Warning,
                format!("{} no longer gets security updates", windows_label(&info)),
                format!(
                    "Microsoft ended support for this version on {end} ({}). Update to a newer version of Windows. (Dates are for Home and Pro editions and can change.)",
                    ago(-left)
                ),
                Some(Tool::WindowsUpdate),
            ));
        } else if left <= 120 {
            findings.push(finding(
                "windows-support-ending",
                Severity::Notice,
                format!("{} support ends in {left} days", windows_label(&info)),
                format!("Security updates for this version stop on {end}. Plan the update to the next version of Windows."),
                Some(Tool::WindowsUpdate),
            ));
        } else {
            fine.push(Fine::of(
                Some(Tool::WindowsUpdate),
                format!("{} is supported until {end}.", windows_label(&info)),
            ));
        }
    }
    if probe.restart_pending() {
        findings.push(finding(
            "restart-pending",
            Severity::Notice,
            "Windows is waiting for a restart",
            "An update or install has finished its work and needs a restart to complete.",
            Some(Tool::Restart),
        ));
    }
    let days_up = i64::try_from(probe.uptime().as_secs() / 86_400).unwrap_or(0);
    if days_up >= 60 {
        findings.push(finding(
            "long-uptime",
            Severity::Warning,
            format!("Not restarted for {days_up} days"),
            "Restarting applies updates and clears slowdowns that build up over time. Use Restart, not Shut down with Fast Startup.",
            Some(Tool::Restart),
        ));
    } else if days_up >= 30 {
        findings.push(finding(
            "long-uptime",
            Severity::Notice,
            format!("Not restarted for {days_up} days"),
            "A restart now and then applies updates and clears slowdowns.",
            Some(Tool::Restart),
        ));
    } else {
        fine.push(Fine::of(
            Some(Tool::Restart),
            "Restarted recently.".to_string(),
        ));
    }

    // Disks.
    let mut all_roomy = true;
    for (root, usage) in probe.drives() {
        let free = if usage.total == 0 {
            1.0
        } else {
            usage.free as f64 / usage.total as f64
        };
        let (severity, note) = if free < 0.10 {
            (Severity::Warning, "almost full")
        } else if free < 0.20 {
            (Severity::Notice, "getting full")
        } else {
            continue;
        };
        all_roomy = false;
        findings.push(finding(
            "disk-space",
            severity,
            format!("Drive {root} is {note}"),
            format!(
                "{} free of {} ({:.0}%). Windows slows down and cannot install updates when a drive is nearly full.",
                human(usage.free),
                human(usage.total),
                free * 100.0
            ),
            Some(Tool::Cleaner),
        ));
    }
    if all_roomy {
        fine.push(Fine::of(
            Some(Tool::Space),
            "Every drive has room to spare.".to_string(),
        ));
    }
    for trend in probe.space_trends() {
        if trend.days_left > 90 {
            continue;
        }
        findings.push(finding(
            "disk-filling",
            if trend.days_left <= 14 {
                Severity::Warning
            } else {
                Severity::Notice
            },
            format!(
                "Drive {} is filling up: about {} left at this rate",
                trend.root,
                crate::describe::plural(
                    usize::try_from(trend.days_left).unwrap_or(0),
                    "day",
                    "days"
                )
            ),
            format!(
                "It has been losing about {} a day. The Space page shows what is taking the room.",
                human(trend.lost_per_day)
            ),
            Some(Tool::Space),
        ));
    }

    // Startup.
    let startup_count = probe.startup_enabled();
    if startup_count > 15 {
        findings.push(finding(
            "startup-load",
            Severity::Notice,
            format!("{startup_count} programs start with Windows"),
            "Every one adds to sign-in time and uses memory all day. Switch off the ones you do not need straight away.",
            Some(Tool::Startup),
        ));
    } else {
        fine.push(Fine::of(
            Some(Tool::Startup),
            format!("{startup_count} programs start with Windows."),
        ));
    }

    match probe.boot_seconds() {
        Some(seconds) if seconds >= 90 => findings.push(finding(
            "slow-start",
            Severity::Warning,
            format!("Windows has been taking about {seconds} seconds to start"),
            "Switching off startup programs you do not need is the quickest fix. The Startup page lists what slowed each start.",
            Some(Tool::Startup),
        )),
        Some(seconds) if seconds >= 60 => findings.push(finding(
            "slow-start",
            Severity::Notice,
            format!("Windows has been taking about {seconds} seconds to start"),
            "Switching off startup programs you do not need usually helps. The Startup page lists what slowed each start.",
            Some(Tool::Startup),
        )),
        Some(seconds) => fine.push(Fine::of(Some(Tool::Startup), format!("Windows starts in about {seconds} seconds."))),
        None => {}
    }

    match probe.defender_scans_missing() {
        Some(true) => findings.push(finding(
            "defender-scans-missing",
            Severity::Notice,
            "Defender's scheduled scans are missing",
            "Real-time protection is not affected, but nothing starts Defender's regular scans. This can happen after another antivirus was installed and removed, and Windows may bring them back by itself. Until then, run a scan yourself now and then.",
            Some(Tool::WindowsSecurity),
        )),
        Some(false) => fine.push(Fine::of(Some(Tool::WindowsSecurity), "Defender's scheduled scans are set up.".to_string())),
        None => {}
    }

    let problems = probe.driver_problems();
    if !problems.is_empty() {
        let names: Vec<String> = problems.iter().take(3).map(|p| p.device.clone()).collect();
        findings.push(finding(
            "device-problems",
            Severity::Warning,
            format!(
                "{} with a problem",
                crate::describe::plural(problems.len(), "device", "devices")
            ),
            format!(
                "Windows reports a problem with {}. The Drivers page says what each code means.",
                names.join(", ")
            ),
            Some(Tool::Drivers),
        ));
    }

    // Drivers.
    match probe.drivers() {
        Some(list) => {
            let report = drivers::analyze(list, today);
            let shortlist: Vec<&drivers::Assessed> = report
                .drivers
                .iter()
                .filter(|a| a.important && matches!(a.freshness, Freshness::Old | Freshness::Aging))
                .collect();
            if shortlist.is_empty() {
                fine.push(Fine::of(
                    Some(Tool::Drivers),
                    "No important driver is old.".to_string(),
                ));
            } else {
                let old = shortlist
                    .iter()
                    .filter(|a| a.freshness == Freshness::Old)
                    .count();
                let names: Vec<String> = shortlist
                    .iter()
                    .take(3)
                    .map(|a| {
                        format!(
                            "{} ({})",
                            a.driver.device,
                            a.driver
                                .date
                                .map_or_else(|| "unknown date".to_string(), |d| d.to_string())
                        )
                    })
                    .collect();
                findings.push(finding(
                    "old-drivers",
                    if old > 0 {
                        Severity::Warning
                    } else {
                        Severity::Notice
                    },
                    format!(
                        "{} to check",
                        crate::describe::plural(shortlist.len(), "driver", "drivers")
                    ),
                    format!(
                        "Oldest: {}. Look for newer versions in Windows Update or from the maker.",
                        names.join(", ")
                    ),
                    Some(Tool::Drivers),
                ));
            }
        }
        None => fine.push(Fine::of(
            Some(Tool::Drivers),
            "Drivers were not checked.".to_string(),
        )),
    }

    // Security and disk health, when they were collected.
    match probe.hardware() {
        Some(hw) => {
            let mut security_fine = true;
            if let Some(d) = &hw.defender {
                if !d.antivirus_on || !d.real_time_on {
                    security_fine = false;
                    findings.push(finding(
                        "security-off",
                        Severity::Warning,
                        "Windows Security's real-time protection is off",
                        "If another antivirus is in charge this is normal. Otherwise turn protection on in Windows Security.",
                        Some(Tool::WindowsSecurity),
                    ));
                } else if d.signature_age_days.is_some_and(|days| days >= 7) {
                    security_fine = false;
                    findings.push(finding(
                        "security-definitions-old",
                        Severity::Notice,
                        format!(
                            "Virus definitions are {} old",
                            crate::describe::plural(
                                d.signature_age_days.unwrap_or(0) as usize,
                                "day",
                                "days"
                            )
                        ),
                        "Windows Security normally updates these by itself. Check for updates in Windows Security.",
                        Some(Tool::WindowsSecurity),
                    ));
                }
            }
            if !hw.firewall_off.is_empty() {
                security_fine = false;
                findings.push(finding(
                    "firewall-off",
                    Severity::Warning,
                    format!("The firewall is off for {}", hw.firewall_off.join(", ")),
                    "Turn the Windows firewall back on in Windows Security unless another firewall is in charge.",
                    Some(Tool::WindowsSecurity),
                ));
            }
            if security_fine && (hw.defender.is_some() || hw.firewall_known) {
                fine.push(Fine::of(
                    Some(Tool::WindowsSecurity),
                    "Windows Security and the firewall are on.".to_string(),
                ));
            }
            let unhealthy: Vec<&crate::hardware::PhysicalDisk> = hw
                .disks
                .iter()
                // A USB stick or memory card often gives no answer at all: that is not a warning.
                .filter(|d| {
                    let said = d.health.trim();
                    !d.healthy() && !said.is_empty() && !said.eq_ignore_ascii_case("Unknown")
                })
                .collect();
            for disk in &unhealthy {
                findings.push(finding(
                    "disk-health",
                    Severity::Warning,
                    format!("{} warns that it may fail", disk.name),
                    "The disk itself says it is failing or at risk. Back up your files now and plan to replace it.",
                    None,
                ));
            }
            if unhealthy.is_empty() && !hw.disks.is_empty() {
                fine.push(Fine::of(
                    Some(Tool::Disk),
                    "Every disk reports healthy.".to_string(),
                ));
            }
            for disk in hw.disks.iter().filter(|d| d.wear.is_some_and(|w| w >= 70)) {
                let wear = disk.wear.unwrap_or(0);
                findings.push(finding(
                    "disk-wear",
                    if wear >= 90 { Severity::Warning } else { Severity::Notice },
                    format!("{} has used {wear}% of its rated life", disk.name),
                    "Solid-state drives wear out slowly as they are written to. Keep a backup, and plan to replace it before it reaches 100%.",
                    None,
                ));
            }
            if let Some(battery) = hw.battery {
                let left = battery.health_percent();
                if left < 60 {
                    findings.push(finding(
                        "battery-worn",
                        Severity::Warning,
                        format!("The battery holds {left}% of what it did when new"),
                        "A worn battery runs out quickly and can swell with age. Plan to replace it, and keep the charger handy.",
                        None,
                    ));
                } else if left < 80 {
                    findings.push(finding(
                        "battery-aging",
                        Severity::Notice,
                        format!("The battery holds {left}% of what it did when new"),
                        "This is normal wear. Less time away from a socket is the only effect for now.",
                        None,
                    ));
                } else {
                    fine.push(Fine::of(
                        None,
                        format!("The battery holds {left}% of its original capacity."),
                    ));
                }
            }
            if hw.bitlocker == Some(false) {
                findings.push(finding(
                    "drive-not-encrypted",
                    Severity::Info,
                    "The system drive is not encrypted",
                    "If this PC is lost or stolen, anyone can read its files. BitLocker or Device encryption in Windows Settings protects them. Save the recovery key somewhere safe first.",
                    Some(Tool::WindowsSecurity),
                ));
            } else if hw.bitlocker == Some(true) {
                fine.push(Fine::of(
                    Some(Tool::WindowsSecurity),
                    "The system drive is encrypted.".to_string(),
                ));
            }
            if let Some(failed) = hw.update_failures {
                if failed > 0 {
                    findings.push(finding(
                        "updates-failing",
                        if failed >= 3 { Severity::Warning } else { Severity::Notice },
                        format!(
                            "{} failed in the last 30 days",
                            crate::describe::plural(failed as usize, "Windows update", "Windows updates")
                        ),
                        "An update that keeps failing leaves security fixes out. Open Windows Update to retry; Settings > Troubleshoot can repair it.",
                        Some(Tool::WindowsUpdate),
                    ));
                } else {
                    fine.push(Fine::of(
                        Some(Tool::WindowsUpdate),
                        "No Windows update failed recently.".to_string(),
                    ));
                }
            }
            if let Some(all_pending) = &hw.pending_updates {
                // Defender's definitions install themselves several times a day; one is nearly
                // always briefly waiting, so it is not counted.
                let pending: Vec<_> = all_pending.iter().filter(|u| !u.definitions).collect();
                let security = pending.iter().filter(|u| u.security).count();
                match pending.as_slice() {
                    [] => fine.push(Fine::of(
                        Some(Tool::WindowsUpdate),
                        if all_pending.is_empty() { NOTHING_WAITING } else { ONLY_DEFINITIONS_WAITING }
                            .to_string(),
                    )),
                    [only] => findings.push(finding(
                        "updates-waiting",
                        if security > 0 { Severity::Warning } else { Severity::Notice },
                        "1 Windows update waiting",
                        format!(
                            "{}{}. Open Windows Update to install it.",
                            only.title,
                            if security > 0 { ", which fixes security problems" } else { "" }
                        ),
                        Some(Tool::WindowsUpdate),
                    )),
                    all => findings.push(finding(
                        "updates-waiting",
                        if security > 0 { Severity::Warning } else { Severity::Notice },
                        format!("{} Windows updates waiting", all.len()),
                        match security {
                            0 => "Open Windows Update to install them.".to_string(),
                            1 => "1 of them fixes security problems. Open Windows Update to install them.".to_string(),
                            n => format!("{n} of them fix security problems. Open Windows Update to install them."),
                        },
                        Some(Tool::WindowsUpdate),
                    )),
                }
            }
            if let Some(day) = hw.last_restore_point {
                let age = day.days_until(today);
                if age > 60 {
                    findings.push(finding(
                        "restore-point-old",
                        Severity::Notice,
                        format!("The newest restore point is {}", ago(age)),
                        "A restore point lets Windows go back if an update or install goes wrong. Make a fresh one before you change things.",
                        Some(Tool::RestorePoints),
                    ));
                }
            }
        }
        None => fine.push(Fine::of(
            Some(Tool::WindowsSecurity),
            "Security and disk health were not checked.".to_string(),
        )),
    }

    // Leftovers of time.
    if let Some((files, bytes)) = probe.old_downloads()
        && bytes >= 1 << 30
    {
        findings.push(finding(
            "old-downloads",
            Severity::Notice,
            format!("{} of old files in Downloads", human(bytes)),
            format!(
                "{} in your Downloads folder have not been touched for over a year.",
                crate::describe::plural(
                    usize::try_from(files).unwrap_or(usize::MAX),
                    "file",
                    "files"
                )
            ),
            Some(Tool::Space),
        ));
    }
    let old_programs = probe.old_programs();
    if old_programs > 0 {
        findings.push(finding(
            "old-programs",
            Severity::Info,
            format!(
                "{} installed over five years ago",
                crate::describe::plural(old_programs, "program", "programs")
            ),
            "Programs you no longer use take space and may be out of date. Remove the ones you do not need.",
            Some(Tool::Programs),
        ));
    }
    if let Some(days) = probe.days_since_clean() {
        if days >= 30 {
            findings.push(finding(
                "clean-overdue",
                Severity::Notice,
                format!("Last cleanup was {}", ago(days)),
                "Junk builds up as you use the PC. A scan takes a minute.",
                Some(Tool::Cleaner),
            ));
        } else {
            fine.push(Fine::of(
                Some(Tool::Cleaner),
                "Cleaned recently.".to_string(),
            ));
        }
    }

    findings.sort_by_key(|f| std::cmp::Reverse(f.severity));
    HealthReport { findings, fine }
}

fn windows_label(info: &SystemInfo) -> String {
    if info.display_version.is_empty() {
        info.name.clone()
    } else {
        format!("{} {}", info.name, info.display_version)
    }
}

/// The real PC.
pub struct SystemProbe<'a> {
    pub reg: &'a dyn Registry,
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// The drivers, if they were collected (it takes a few seconds, so the caller decides).
    pub drivers: Option<Vec<Driver>>,
    pub days_since_clean: Option<i64>,
    /// Security and disk health, if they were collected (a few seconds, so the caller decides).
    pub hardware: Option<Hardware>,
    /// Drives that are filling up (see `trend::update`).
    pub space_trends: Vec<Trend>,
    /// Average start time in seconds, if the performance log was read.
    pub boot_seconds: Option<u64>,
    /// Devices with a problem, if they were collected with the drivers.
    pub driver_problems: Vec<crate::drivers::Problem>,
}

impl Probe for SystemProbe<'_> {
    fn system(&self) -> SystemInfo {
        system::read(self.reg, fusionpc_win::platform())
    }

    fn uptime(&self) -> Duration {
        fusionpc_win::uptime()
    }

    fn restart_pending(&self) -> bool {
        let has = |path: &str, sub: &str| {
            self.reg
                .subkeys(Hive::LocalMachine, View::Native, path)
                .is_ok_and(|keys| keys.iter().any(|k| k.eq_ignore_ascii_case(sub)))
        };
        has(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing",
            "RebootPending",
        ) || has(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update",
            "RebootRequired",
        )
    }

    fn drives(&self) -> Vec<(String, DiskUsage)> {
        crate::optimize::drives()
            .into_iter()
            .filter_map(|d| d.usage.map(|u| (d.root, DiskUsage::new(u.total, u.free))))
            .collect()
    }

    fn startup_enabled(&self) -> usize {
        startup::list(self.reg, self.env)
            .iter()
            .filter(|e| e.enabled)
            .count()
    }

    fn drivers(&self) -> Option<Vec<Driver>> {
        self.drivers.clone()
    }

    fn old_downloads(&self) -> Option<(u64, u64)> {
        let folder = PathBuf::from((self.env)("USERPROFILE")?).join("Downloads");
        let cutoff = SystemTime::now().checked_sub(Duration::from_secs(365 * 86_400))?;
        let (mut files, mut bytes) = (0u64, 0u64);
        let mut stack = vec![folder];
        let mut seen = 0u32;
        while let Some(dir) = stack.pop() {
            for item in fs::read_dir(&dir).ok()?.flatten() {
                seen += 1;
                if seen > 200_000 {
                    return Some((files, bytes));
                }
                let Ok(meta) = item.metadata() else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    stack.push(item.path());
                } else if meta.modified().is_ok_and(|m| m < cutoff) {
                    files += 1;
                    bytes += meta.len();
                }
            }
        }
        Some((files, bytes))
    }

    fn old_programs(&self) -> usize {
        let today = system::today();
        uninstall::list(self.reg, self.env)
            .iter()
            .filter(|p| Date::parse(&p.installed).is_some_and(|d| d.years_before(today) > 5.0))
            .count()
    }

    fn days_since_clean(&self) -> Option<i64> {
        self.days_since_clean
    }

    fn hardware(&self) -> Option<Hardware> {
        self.hardware.clone()
    }

    fn space_trends(&self) -> Vec<Trend> {
        self.space_trends.clone()
    }

    fn boot_seconds(&self) -> Option<u64> {
        self.boot_seconds
    }

    fn defender_scans_missing(&self) -> Option<bool> {
        defender_scans_missing(self.reg)
    }

    fn driver_problems(&self) -> Vec<crate::drivers::Problem> {
        self.driver_problems.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fusionpc_win::{Architecture, Platform};

    #[test]
    fn missing_defender_scans_are_only_said_when_defender_is_in_charge() {
        use crate::registry::Value;
        use crate::registry::fake::FakeRegistry;
        let defender = r"SOFTWARE\Microsoft\Windows Defender";
        let put_service = |reg: &FakeRegistry, running: u32| {
            reg.put(
                Hive::LocalMachine,
                View::Native,
                defender,
                "IsServiceRunning",
                Value::dword(running),
            );
        };
        let put_task = |reg: &FakeRegistry, folder: &str| {
            reg.put(
                Hive::LocalMachine,
                View::Native,
                &format!(r"{TASK_TREE}\{folder}"),
                "Id",
                Value::dword(1),
            );
        };
        // Nothing can be read: nothing is said.
        let reg = FakeRegistry::default();
        assert_eq!(defender_scans_missing(&reg), None);
        // Another antivirus is in charge.
        put_service(&reg, 0);
        put_task(&reg, "UpdateOrchestrator");
        assert_eq!(defender_scans_missing(&reg), None);
        // Defender runs, its folder is gone or empty.
        put_service(&reg, 1);
        assert_eq!(defender_scans_missing(&reg), Some(true));
        put_task(&reg, r"Windows Defender\Windows Defender Cleanup");
        assert_eq!(defender_scans_missing(&reg), Some(true));
        // The scheduled scan is there.
        put_task(&reg, r"Windows Defender\Windows Defender Scheduled Scan");
        assert_eq!(defender_scans_missing(&reg), Some(false));
    }

    #[test]
    fn the_finding_leads_to_the_security_page_and_only_when_scans_are_missing() {
        struct NoScans(Pc);
        impl Probe for NoScans {
            fn system(&self) -> SystemInfo {
                self.0.system()
            }
            fn uptime(&self) -> Duration {
                self.0.uptime()
            }
            fn restart_pending(&self) -> bool {
                self.0.restart_pending()
            }
            fn drives(&self) -> Vec<(String, DiskUsage)> {
                self.0.drives()
            }
            fn startup_enabled(&self) -> usize {
                self.0.startup_enabled()
            }
            fn drivers(&self) -> Option<Vec<Driver>> {
                self.0.drivers()
            }
            fn old_downloads(&self) -> Option<(u64, u64)> {
                self.0.old_downloads()
            }
            fn old_programs(&self) -> usize {
                self.0.old_programs()
            }
            fn days_since_clean(&self) -> Option<i64> {
                self.0.days_since_clean()
            }
            fn defender_scans_missing(&self) -> Option<bool> {
                Some(true)
            }
        }
        let today = Date::parse("2026-10-30").expect("date");
        let report = analyze(&NoScans(Pc::healthy()), today);
        let found = report
            .findings
            .iter()
            .find(|f| f.id == "defender-scans-missing")
            .expect("the finding");
        assert_eq!(found.tool, Some(Tool::WindowsSecurity));
        assert_eq!(found.severity, Severity::Notice);
        let quiet = analyze(&Pc::healthy(), today);
        assert!(
            !quiet
                .findings
                .iter()
                .any(|f| f.id == "defender-scans-missing")
        );
    }

    struct Pc {
        build: u32,
        uptime_days: u64,
        restart: bool,
        drives: Vec<(String, DiskUsage)>,
        startup: usize,
        drivers: Option<Vec<Driver>>,
        downloads: Option<(u64, u64)>,
        old_programs: usize,
        clean_days: Option<i64>,
        hardware: Option<Hardware>,
        trends: Vec<Trend>,
        boot: Option<u64>,
    }

    impl Pc {
        fn healthy() -> Pc {
            Pc {
                build: 26_200,
                uptime_days: 3,
                restart: false,
                drives: vec![("C:\\".into(), DiskUsage::new(1000, 500))],
                startup: 5,
                drivers: Some(Vec::new()),
                downloads: None,
                old_programs: 0,
                clean_days: Some(2),
                hardware: None,
                trends: Vec::new(),
                boot: None,
            }
        }
    }

    impl Probe for Pc {
        fn system(&self) -> SystemInfo {
            SystemInfo {
                name: "Windows 11 Pro".into(),
                display_version: "25H2".into(),
                build: Some(self.build),
                revision: None,
                installed: None,
                platform: Platform {
                    native: Architecture::Arm64,
                    emulated: false,
                },
            }
        }
        fn uptime(&self) -> Duration {
            Duration::from_secs(self.uptime_days * 86_400)
        }
        fn restart_pending(&self) -> bool {
            self.restart
        }
        fn drives(&self) -> Vec<(String, DiskUsage)> {
            self.drives.clone()
        }
        fn startup_enabled(&self) -> usize {
            self.startup
        }
        fn drivers(&self) -> Option<Vec<Driver>> {
            self.drivers.clone()
        }
        fn old_downloads(&self) -> Option<(u64, u64)> {
            self.downloads
        }
        fn old_programs(&self) -> usize {
            self.old_programs
        }
        fn days_since_clean(&self) -> Option<i64> {
            self.clean_days
        }
        fn hardware(&self) -> Option<Hardware> {
            self.hardware.clone()
        }
        fn space_trends(&self) -> Vec<Trend> {
            self.trends.clone()
        }
        fn boot_seconds(&self) -> Option<u64> {
            self.boot
        }
    }

    fn today() -> Date {
        Date::new(2026, 10, 18).expect("date")
    }

    fn ids(report: &HealthReport) -> Vec<&'static str> {
        report.findings.iter().map(|f| f.id).collect()
    }

    #[test]
    fn a_healthy_pc_has_no_findings_and_says_what_is_fine() {
        let report = analyze(&Pc::healthy(), today());
        assert!(report.findings.is_empty(), "{:?}", ids(&report));
        assert!(report.fine.len() >= 4);
        assert_eq!(report.warnings(), 0);
    }

    #[test]
    fn an_unsupported_windows_build_is_a_warning_and_one_about_to_end_is_a_notice() {
        let old = analyze(
            &Pc {
                build: 19_045,
                ..Pc::healthy()
            },
            today(),
        );
        assert_eq!(old.findings[0].id, "windows-unsupported");
        assert_eq!(old.findings[0].severity, Severity::Warning);
        assert!(old.findings[0].detail.contains("2025-10-14"));
        // 24H2 ends 2026-10-13: five days before "today".
        let ended = analyze(
            &Pc {
                build: 26_100,
                ..Pc::healthy()
            },
            today(),
        );
        assert_eq!(ended.findings[0].id, "windows-unsupported");
        // A build listed as ending soon: pretend today is a month before the end.
        let soon = analyze(
            &Pc {
                build: 26_100,
                ..Pc::healthy()
            },
            Date::new(2026, 9, 13).expect("date"),
        );
        assert_eq!(soon.findings[0].id, "windows-support-ending");
        assert_eq!(soon.findings[0].severity, Severity::Notice);
    }

    #[test]
    fn restart_and_uptime_findings_scale_with_how_long_it_has_been() {
        let notice = analyze(
            &Pc {
                uptime_days: 35,
                restart: true,
                ..Pc::healthy()
            },
            today(),
        );
        assert_eq!(ids(&notice), ["restart-pending", "long-uptime"]);
        assert!(
            notice
                .findings
                .iter()
                .all(|f| f.severity == Severity::Notice)
        );
        let warning = analyze(
            &Pc {
                uptime_days: 90,
                ..Pc::healthy()
            },
            today(),
        );
        assert_eq!(warning.findings[0].severity, Severity::Warning);
        assert!(warning.findings[0].title.contains("90 days"));
    }

    #[test]
    fn full_drives_are_graded_by_how_full() {
        let report = analyze(
            &Pc {
                drives: vec![
                    ("C:\\".into(), DiskUsage::new(1000, 50)),
                    ("D:\\".into(), DiskUsage::new(1000, 150)),
                    ("E:\\".into(), DiskUsage::new(1000, 900)),
                ],
                ..Pc::healthy()
            },
            today(),
        );
        let sev: Vec<(String, Severity)> = report
            .findings
            .iter()
            .map(|f| (f.title.clone(), f.severity))
            .collect();
        assert_eq!(sev.len(), 2, "{sev:?}");
        assert_eq!(sev[0].1, Severity::Warning, "most urgent first");
        assert!(sev[0].0.contains("C:") && sev[1].0.contains("D:"));
    }

    #[test]
    fn old_drivers_name_the_oldest_and_unimportant_ones_are_ignored() {
        let drivers = vec![
            Driver {
                device: "Audio".into(),
                maker: "Realtek".into(),
                version: "1".into(),
                date: Date::new(2019, 1, 1),
                class: "MEDIA".into(),
                inf: "a".into(),
                ..Driver::default()
            },
            Driver {
                device: "Dock".into(),
                maker: "Acme".into(),
                version: "1".into(),
                date: Date::new(2015, 1, 1),
                class: "SYSTEM".into(),
                inf: "b".into(),
                ..Driver::default()
            },
        ];
        let report = analyze(
            &Pc {
                drivers: Some(drivers),
                ..Pc::healthy()
            },
            today(),
        );
        assert_eq!(ids(&report), ["old-drivers"]);
        let f = &report.findings[0];
        assert!(
            f.detail.contains("Audio") && !f.detail.contains("Dock"),
            "{}",
            f.detail
        );
        assert_eq!(f.severity, Severity::Warning);
        assert_eq!(f.tool, Some(Tool::Drivers));
    }

    #[test]
    fn startup_downloads_programs_and_cleanup_findings_appear_when_they_should() {
        let report = analyze(
            &Pc {
                startup: 22,
                downloads: Some((120, 3 << 30)),
                old_programs: 4,
                clean_days: Some(75),
                ..Pc::healthy()
            },
            today(),
        );
        let found = ids(&report);
        for id in [
            "startup-load",
            "old-downloads",
            "old-programs",
            "clean-overdue",
        ] {
            assert!(found.contains(&id), "{id} in {found:?}");
        }
        assert_eq!(
            report.findings.last().map(|f| f.severity),
            Some(Severity::Info),
            "info last"
        );
        let small = analyze(
            &Pc {
                downloads: Some((5, 1000)),
                ..Pc::healthy()
            },
            today(),
        );
        assert!(
            small.findings.is_empty(),
            "a little old data is not worth a finding"
        );
    }

    #[test]
    fn the_real_probe_runs_without_changing_anything() {
        if !cfg!(windows) {
            return;
        }
        let reg = crate::registry::SystemRegistry;
        let probe = SystemProbe {
            reg: &reg,
            env: &crate::scan::system_env,
            drivers: None,
            days_since_clean: None,
            hardware: None,
            space_trends: Vec::new(),
            boot_seconds: None,
            driver_problems: Vec::new(),
        };
        let report = analyze(&probe, system::today());
        assert!(!report.fine.is_empty() || !report.findings.is_empty());
    }

    fn safe_hardware() -> Hardware {
        use crate::hardware::{Defender, Media, PhysicalDisk};
        Hardware {
            defender: Some(Defender {
                antivirus_on: true,
                real_time_on: true,
                signature_age_days: Some(1),
            }),
            firewall_off: Vec::new(),
            firewall_known: true,
            last_restore_point: None,
            battery: None,
            bitlocker: None,
            update_failures: None,
            pending_updates: None,
            disks: vec![PhysicalDisk {
                name: "Disk".into(),
                media: Media::Ssd,
                health: "Healthy".into(),
                size: 1,
                wear: None,
                temperature: None,
                letters: Vec::new(),
            }],
        }
    }

    #[test]
    fn security_and_disk_health_are_findings_only_when_collected_and_wrong() {
        let unchecked = analyze(&Pc::healthy(), today());
        assert!(unchecked.fine.iter().any(|l| l.contains("not checked")));
        let fine = analyze(
            &Pc {
                hardware: Some(safe_hardware()),
                ..Pc::healthy()
            },
            today(),
        );
        assert!(fine.findings.is_empty(), "{:?}", ids(&fine));
        assert!(fine.fine.iter().any(|l| l.contains("Windows Security")));
        assert!(fine.fine.iter().any(|l| l.contains("disk")));
    }

    #[test]
    fn protection_off_stale_definitions_firewall_off_and_a_failing_disk_are_flagged() {
        let mut hw = safe_hardware();
        if let Some(d) = hw.defender.as_mut() {
            d.real_time_on = false;
        }
        hw.firewall_off = vec!["Public".into()];
        hw.disks[0].health = "Warning".into();
        // A USB stick that gives no answer about its health is not flagged.
        let mut stick = hw.disks[0].clone();
        stick.name = "Lexar USB Flash Drive".into();
        stick.health = String::new();
        hw.disks.push(stick);
        let report = analyze(
            &Pc {
                hardware: Some(hw),
                ..Pc::healthy()
            },
            today(),
        );
        let found = ids(&report);
        for id in ["security-off", "firewall-off", "disk-health"] {
            assert!(found.contains(&id), "{found:?}");
        }
        assert_eq!(report.warnings(), 3);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.title == "Disk warns that it may fail"),
            "{:?}",
            report.findings.iter().map(|f| &f.title).collect::<Vec<_>>()
        );
        let mut stale = safe_hardware();
        if let Some(d) = stale.defender.as_mut() {
            d.signature_age_days = Some(9);
        }
        let report = analyze(
            &Pc {
                hardware: Some(stale),
                ..Pc::healthy()
            },
            today(),
        );
        assert_eq!(ids(&report), ["security-definitions-old"]);
        assert_eq!(report.warnings(), 0);
    }

    #[test]
    fn a_worn_drive_and_an_old_restore_point_are_flagged_and_a_recent_one_is_not() {
        let mut hw = safe_hardware();
        hw.disks[0].wear = Some(92);
        hw.last_restore_point = Date::new(2026, 7, 1);
        let report = analyze(
            &Pc {
                hardware: Some(hw.clone()),
                ..Pc::healthy()
            },
            today(),
        );
        let found = ids(&report);
        assert!(
            found.contains(&"disk-wear") && found.contains(&"restore-point-old"),
            "{found:?}"
        );
        assert_eq!(
            report
                .findings
                .iter()
                .find(|f| f.id == "disk-wear")
                .map(|f| f.severity),
            Some(Severity::Warning)
        );
        hw.disks[0].wear = Some(75);
        hw.last_restore_point = Date::new(2026, 10, 1);
        let report = analyze(
            &Pc {
                hardware: Some(hw),
                ..Pc::healthy()
            },
            today(),
        );
        assert_eq!(ids(&report), ["disk-wear"]);
        assert_eq!(report.findings[0].severity, Severity::Notice);
    }

    #[test]
    fn each_fine_line_says_which_tool_it_belongs_to_and_is_plain_text_in_json() {
        let mut hw = safe_hardware();
        hw.pending_updates = Some(Vec::new());
        let report = analyze(
            &Pc {
                hardware: Some(hw),
                ..Pc::healthy()
            },
            today(),
        );
        let tool_of = |text: &str| {
            report
                .fine
                .iter()
                .find(|line| line.text == text)
                .map(|line| line.tool)
        };
        assert_eq!(
            tool_of("No Windows update is waiting."),
            Some(Some(Tool::WindowsUpdate))
        );
        assert_eq!(tool_of("Restarted recently."), Some(Some(Tool::Restart)));
        assert_eq!(
            tool_of("Every disk reports healthy."),
            Some(Some(Tool::Disk))
        );
        assert_eq!(
            tool_of("Windows Security and the firewall are on."),
            Some(Some(Tool::WindowsSecurity))
        );
        // The JSON keeps the plain lines it always had.
        let json = serde_json::to_value(&report).expect("json");
        assert!(
            json["fine"]
                .as_array()
                .expect("array")
                .iter()
                .all(serde_json::Value::is_string)
        );
    }

    #[test]
    fn waiting_windows_updates_are_flagged_and_security_ones_first() {
        use crate::hardware::PendingUpdate;
        let run = |pending: Option<Vec<PendingUpdate>>| {
            let mut hw = safe_hardware();
            hw.pending_updates = pending;
            analyze(
                &Pc {
                    hardware: Some(hw),
                    ..Pc::healthy()
                },
                today(),
            )
        };
        let update = |title: &str, security: bool| PendingUpdate {
            title: title.into(),
            security,
            definitions: false,
        };
        let found = |report: &HealthReport| {
            report
                .findings
                .iter()
                .find(|f| f.id == "updates-waiting")
                .cloned()
        };
        // A security fix waiting: to do soon, opened in Windows Update.
        let report = run(Some(vec![
            update("2026-11 Cumulative Update for Windows 11", true),
            update("Microsoft Defender update", false),
        ]));
        let waiting = found(&report).expect("updates-waiting");
        assert_eq!(waiting.severity, Severity::Warning);
        assert_eq!(waiting.title, "2 Windows updates waiting");
        assert_eq!(waiting.tool, Some(Tool::WindowsUpdate));
        assert!(
            waiting.detail.contains("1 of them fixes security problems"),
            "{}",
            waiting.detail
        );
        // Only others: worth doing when convenient, and named when there is one.
        let report = run(Some(vec![update("Microsoft Defender update", false)]));
        let waiting = found(&report).expect("updates-waiting");
        assert_eq!(waiting.severity, Severity::Notice);
        assert_eq!(waiting.title, "1 Windows update waiting");
        assert!(
            waiting.detail.contains("Microsoft Defender update"),
            "{}",
            waiting.detail
        );
        // None waiting is fine; not read says nothing.
        let report = run(Some(Vec::new()));
        assert!(found(&report).is_none());
        assert!(
            report
                .fine
                .iter()
                .any(|l| l == "No Windows update is waiting.")
        );
        // Only Defender's definitions: not counted, but not called up to date either.
        let definitions = PendingUpdate {
            definitions: true,
            ..update(
                "Security Intelligence Update for Microsoft Defender Antivirus",
                true,
            )
        };
        let report = run(Some(vec![definitions]));
        assert!(found(&report).is_none());
        assert!(report.fine.iter().any(|l| l == ONLY_DEFINITIONS_WAITING));
        let report = run(None);
        assert!(found(&report).is_none());
        assert!(!report.fine.iter().any(|l| l.contains("waiting")));
    }

    #[test]
    fn a_worn_battery_missing_encryption_and_failed_updates_are_flagged() {
        use crate::hardware::Battery;
        let run = |hw: Hardware| {
            analyze(
                &Pc {
                    hardware: Some(hw),
                    ..Pc::healthy()
                },
                today(),
            )
        };
        let mut hw = safe_hardware();
        hw.battery = Some(Battery {
            full: 25_000,
            design: 50_000,
        });
        hw.bitlocker = Some(false);
        hw.update_failures = Some(4);
        let report = run(hw.clone());
        let found = ids(&report);
        for id in ["battery-worn", "drive-not-encrypted", "updates-failing"] {
            assert!(found.contains(&id), "{id} in {found:?}");
        }
        let severity = |id: &str| {
            report
                .findings
                .iter()
                .find(|f| f.id == id)
                .map(|f| f.severity)
        };
        assert_eq!(severity("battery-worn"), Some(Severity::Warning));
        assert_eq!(severity("drive-not-encrypted"), Some(Severity::Info));
        assert_eq!(severity("updates-failing"), Some(Severity::Warning));

        hw.battery = Some(Battery {
            full: 35_000,
            design: 50_000,
        });
        hw.update_failures = Some(1);
        let report = run(hw.clone());
        assert_eq!(
            report
                .findings
                .iter()
                .find(|f| f.id == "battery-aging")
                .map(|f| f.severity),
            Some(Severity::Notice)
        );
        assert_eq!(
            report
                .findings
                .iter()
                .find(|f| f.id == "updates-failing")
                .map(|f| f.severity),
            Some(Severity::Notice)
        );

        hw.battery = Some(Battery {
            full: 48_000,
            design: 50_000,
        });
        hw.bitlocker = Some(true);
        hw.update_failures = Some(0);
        let report = run(hw);
        assert!(report.findings.is_empty(), "{:?}", ids(&report));
        assert!(report.fine.iter().any(|l| l.contains("battery")));
        assert!(report.fine.iter().any(|l| l.contains("encrypted")));
        assert!(report.fine.iter().any(|l| l.contains("update failed")));
    }

    #[test]
    fn a_filling_drive_and_a_slow_start_are_flagged_by_how_bad_they_are() {
        let trend = |days: i64| Trend {
            root: "D:\\".into(),
            lost_per_day: 2 << 30,
            days_left: days,
            free: 100 << 30,
        };
        let run = |trends: Vec<Trend>, boot: Option<u64>| {
            analyze(
                &Pc {
                    trends,
                    boot,
                    ..Pc::healthy()
                },
                today(),
            )
        };
        let report = run(vec![trend(10)], Some(120));
        let severity =
            |r: &HealthReport, id: &str| r.findings.iter().find(|f| f.id == id).map(|f| f.severity);
        assert_eq!(severity(&report, "disk-filling"), Some(Severity::Warning));
        assert_eq!(severity(&report, "slow-start"), Some(Severity::Warning));
        let report = run(vec![trend(45)], Some(70));
        assert_eq!(severity(&report, "disk-filling"), Some(Severity::Notice));
        assert_eq!(severity(&report, "slow-start"), Some(Severity::Notice));
        let report = run(vec![trend(200)], Some(30));
        assert!(report.findings.is_empty(), "{:?}", ids(&report));
        assert!(report.fine.iter().any(|l| l.contains("starts in about 30")));
    }

    #[test]
    fn the_saved_report_lists_findings_with_severity_and_where_to_fix_them() {
        let report = analyze(
            &Pc {
                restart: true,
                uptime_days: 70,
                ..Pc::healthy()
            },
            today(),
        );
        let text = report.markdown("Windows 11 Pro 25H2", today(), None);
        assert!(text.starts_with("# FusionPC health report"), "{text}");
        assert!(text.contains("Windows 11 Pro 25H2"));
        assert!(
            text.contains("**Not restarted for 70 days** (Do soon)"),
            "{text}"
        );
        assert!(text.contains("Where: Restart the PC."), "{text}");
        assert!(text.contains("## Fine"));
        let clean = analyze(&Pc::healthy(), today()).markdown("x", today(), None);
        assert!(clean.contains("Nothing needs attention."));
        // With the app's score line, the report says what the page says, never "nothing" beside it.
        let scored = analyze(&Pc::healthy(), today()).markdown(
            "x",
            today(),
            Some("1 thing takes 3 points off the score: Security."),
        );
        assert!(
            scored.contains("1 thing takes 3 points off the score: Security."),
            "{scored}"
        );
        assert!(!scored.contains("Nothing needs attention."), "{scored}");
    }
}
