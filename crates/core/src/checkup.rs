//! The Health check as the Overview runs and reads it: the check itself (the slow parts kept for a quiet
//! re-read), where each finding's button goes, the findings and fine checks of each area of the
//! score ring, and the facts about the PC.

use crate::health::{Finding, HealthReport, Severity, Tool};
use crate::score::Category;

/// The parts of the check that take seconds and rarely change: the drivers (with the devices
/// that have a problem) and the start-up log's average.
#[derive(Clone, Debug, Default)]
pub struct Slow {
    pub drivers: Option<crate::drivers::DriverReport>,
    pub boot_seconds: Option<u64>,
}

/// Runs the check: the whole of it, or with `slow` the quick parts only, reusing the drivers
/// and the start-up time. A few seconds; reads only, apart from the free-space note of the day.
pub fn run(
    days_since_clean: Option<i64>,
    slow: Option<Slow>,
) -> (HealthReport, crate::system::SystemInfo, Slow) {
    // The drivers and the hardware (WMI) are the slow parts, a second or two each: read side by
    // side.
    let (slow, hardware) = std::thread::scope(|scope| {
        let hardware = scope.spawn(|| crate::hardware::read(&crate::scan::system_env).ok());
        let slow = slow.unwrap_or_else(|| Slow {
            drivers: crate::drivers::read().ok(),
            boot_seconds: crate::boot::read(&crate::scan::system_env)
                .ok()
                .and_then(|r| r.average()),
        });
        // A panic while reading loses only the hardware's checks.
        (slow, hardware.join().ok().flatten())
    });
    let drivers = slow.drivers.clone();
    let boot_seconds = slow.boot_seconds;
    let drives: Vec<_> = crate::optimize::drives()
        .into_iter()
        .filter_map(|d| {
            d.usage
                .map(|u| (d.root, crate::disk::DiskUsage::new(u.total, u.free)))
        })
        .collect();
    let space_trends = crate::appsettings::data_dir()
        .map(|dir| {
            crate::trend::update(
                &dir.join("space-history.json"),
                crate::system::today(),
                &drives,
            )
        })
        .unwrap_or_default();
    let probe = crate::health::SystemProbe {
        driver_problems: drivers
            .as_ref()
            .map(|r| r.problems.clone())
            .unwrap_or_default(),
        space_trends,
        boot_seconds,
        hardware,
        reg: &crate::registry::SystemRegistry,
        env: &crate::scan::system_env,
        drivers: drivers.map(|r| r.drivers.into_iter().map(|a| a.driver).collect()),
        days_since_clean,
    };
    (
        crate::health::analyze(&probe, crate::system::today()),
        crate::system::read_here(),
        slow,
    )
}

/// Where a finding's button goes: a page of this app by its menu tag, or a Windows page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Go {
    Page(&'static str),
    Windows(&'static str),
}

pub fn go_for(tool: Tool) -> Option<(Go, &'static str)> {
    Some(match tool {
        Tool::Cleaner => (Go::Page("cleanup"), "Open Junk files"),
        Tool::Drivers => (Go::Page("drivers"), "Open Drivers"),
        Tool::Startup => (Go::Page("startup"), "Open Startup"),
        Tool::Programs => (Go::Page("programs"), "Open Installed apps"),
        Tool::Space => (Go::Page("space"), "Open Space"),
        Tool::Duplicates => (Go::Page("duplicates"), "Open Duplicates"),
        Tool::Disk => (Go::Page("disk"), "Open Disk"),
        Tool::WindowsUpdate => (
            Go::Windows("ms-settings:windowsupdate"),
            "Open Windows Update",
        ),
        Tool::WindowsSecurity => (Go::Page("security"), "Open Security"),
        Tool::RestorePoints => (Go::Page("restore"), "Open Restore points"),
        Tool::Restart => return None,
    })
}

/// Where the Updates tile and the "Up to date" piece go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateGo {
    /// A page of this app by its menu tag.
    Page(&'static str),
    /// The finding at this index, through its own button (Windows Update opens in Settings).
    Finding(usize),
}

/// The most important update to deal with, given the Health check's findings and how many
/// programs have an update waiting: a finding to do soon first (in the report's order, most
/// urgent first), then the program updates, then a finding worth doing when convenient. Only
/// "Up to date" findings count; with nothing to do, the updates page.
pub fn first_update(findings: &[Finding], programs_waiting: usize) -> UpdateGo {
    let go = |index: usize, finding: &Finding| match finding.tool.and_then(go_for) {
        Some((Go::Page(page), _)) => UpdateGo::Page(page),
        Some((Go::Windows(_), _)) => UpdateGo::Finding(index),
        None => UpdateGo::Page("home"),
    };
    let of = |severity: Severity| {
        findings
            .iter()
            .enumerate()
            .find(|(_, f)| {
                f.severity == severity && crate::readings::category_of(f.tool) == Category::UpToDate
            })
            .map(|(index, f)| go(index, f))
    };
    of(Severity::Warning)
        .or_else(|| (programs_waiting > 0).then_some(UpdateGo::Page("updates")))
        .or_else(|| of(Severity::Notice))
        .unwrap_or(UpdateGo::Page("updates"))
}

/// The findings (by their place in the report) and the fine lines of one area of the ring.
pub fn in_area(report: &HealthReport, area: Category) -> (Vec<usize>, Vec<&str>) {
    let found = report
        .findings
        .iter()
        .enumerate()
        .filter(|(_, f)| crate::readings::category_of(f.tool) == area)
        .map(|(index, _)| index)
        .collect();
    let fine = report
        .fine
        .iter()
        .filter(|line| tool_category(line.tool) == area)
        .map(|line| line.text.as_str())
        .collect();
    (found, fine)
}

/// The area a page belongs to, as for a finding.
pub fn tool_category(tool: Option<Tool>) -> Category {
    crate::readings::category_of(tool)
}

/// What the PC card says besides Windows itself: memory, the system drive, how long since the
/// last restart, and the processor.
#[derive(Clone, Debug, Default)]
pub struct PcFacts {
    pub memory_used: f32,
    pub memory_gib: f64,
    pub drive_free_gib: f64,
    pub drive_total_gib: f64,
    pub uptime: std::time::Duration,
    pub processor: Option<String>,
}

/// The processor's name as Windows shows it in Settings > System > About.
pub fn processor_name() -> Option<String> {
    use crate::registry::{Hive, Registry, View as RegView};
    crate::registry::SystemRegistry
        .get(
            Hive::LocalMachine,
            RegView::Native,
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "ProcessorNameString",
        )
        .ok()
        .flatten()
        .and_then(|v| v.as_string())
        .map(|name| name.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// "3 days", "5 hours", "12 minutes".
pub fn since(uptime: std::time::Duration) -> String {
    let minutes = uptime.as_secs() / 60;
    let (n, one, many) = match minutes {
        0..60 => (minutes, "minute", "minutes"),
        60..1440 => (minutes / 60, "hour", "hours"),
        _ => (minutes / 1440, "day", "days"),
    };
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The words of the closed row that holds an area's fine checks.
pub fn fine_title(count: usize) -> String {
    match count {
        1 => "1 check is fine".to_string(),
        n => format!("{n} checks are fine"),
    }
}

/// The PC card's lines, as Windows Settings' About: a label and its value each.
pub fn pc_lines(info: &crate::system::SystemInfo, pc: &PcFacts) -> Vec<(&'static str, String)> {
    let mut lines = vec![("Windows", info.summary())];
    if let Some(processor) = &pc.processor {
        lines.push((
            "Processor",
            format!(
                "{processor} ({}{})",
                crate::system::architecture_label(info.platform.native),
                if info.platform.emulated {
                    "; FusionPC runs emulated, install the native build"
                } else {
                    ""
                }
            ),
        ));
    }
    if pc.memory_gib > 0.0 {
        lines.push((
            "Memory",
            format!(
                "{:.0} GB, {:.0}% in use now",
                pc.memory_gib,
                pc.memory_used * 100.0
            ),
        ));
    }
    if pc.drive_total_gib > 0.0 {
        lines.push((
            "System drive",
            format!(
                "{:.0} GB free of {:.0} GB",
                pc.drive_free_gib, pc.drive_total_gib
            ),
        ));
    }
    lines.push(("Last restart", format!("{} ago", since(pc.uptime))));
    lines
}

/// The line under the page's title when the score's areas are not at hand: how many findings are
/// worth doing something about.
pub fn plain_summary(report: Option<&HealthReport>) -> String {
    let Some(report) = report else {
        return "Checking this PC. This takes a few seconds.".into();
    };
    match report
        .findings
        .iter()
        .filter(|f| f.severity != Severity::Info)
        .count()
    {
        0 => "Nothing needs attention.".into(),
        1 => "1 thing is worth a look.".into(),
        n => format!("{n} things are worth a look."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(severity: Severity, tool: Option<Tool>) -> Finding {
        Finding {
            id: "x",
            severity,
            title: "t".into(),
            detail: "d".into(),
            tool,
        }
    }

    #[test]
    fn the_summary_counts_what_is_worth_a_look_and_buttons_go_somewhere() {
        assert!(plain_summary(None).starts_with("Checking"));
        let mut report = HealthReport::default();
        assert_eq!(plain_summary(Some(&report)), "Nothing needs attention.");
        report.findings = vec![
            finding(Severity::Warning, Some(Tool::Startup)),
            finding(Severity::Info, None),
        ];
        assert_eq!(plain_summary(Some(&report)), "1 thing is worth a look.");
        assert_eq!(go_for(Tool::Restart), None);
        assert_eq!(first_update(&[], 0), UpdateGo::Page("updates"));
        let (found, _) = in_area(&report, Category::Speed);
        assert_eq!(found, [0]);
    }
}
