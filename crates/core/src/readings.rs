//! What the health score is measured from (`crate::score::Inputs`), one reading at a time, so a
//! caller can run them side by side and show each as it arrives. Everything here only reads,
//! apart from the Health check's note of the day's free space (`crate::trend`). The slow ones say
//! how long they take.

use std::sync::atomic::AtomicBool;

use crate::health::{self, Severity, Tool};
use crate::registry::SystemRegistry;
use crate::scan::system_env;
use crate::score::{Category, Inputs};
use crate::tweaks::{self, State};

/// One reading, as it arrives.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    /// Memory in use, 0 to 1.
    Memory(f32),
    /// The system drive in use, 0 to 1.
    Disk(f32),
    /// Startup apps on that Windows says slow the start; `None` without administrator rights.
    SlowStartup(Option<Vec<SlowApp>>),
    /// Protections that are off; `None` when none could be read.
    ProtectionsOff(Option<usize>),
    /// "Privacy first" settings still sharing data, and whether automatic updates are stopped.
    Sharing {
        left_on: usize,
        updates_stopped: Option<bool>,
    },
    /// Browser extensions on that can read every site and are not trusted.
    BroadExtensions(usize),
    /// The Health check's Up to date findings: their place in its report, title and urgency.
    UpToDate(Vec<(usize, String, Severity)>),
    /// What the cleaner would find, each rule selected as the person last left it; `None` when
    /// the scan could not run.
    Junk(Option<Vec<crate::junk::Found>>),
}

/// A startup app that is on and that Windows says slows the start, with the seconds it adds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlowApp {
    pub entry: crate::startup::StartupEntry,
    pub seconds: u64,
}

impl Reading {
    /// Puts the reading where the score looks for it.
    pub fn apply(self, inputs: &mut Inputs) {
        match self {
            Reading::Memory(used) => inputs.memory_used = used,
            Reading::Disk(used) => inputs.disk_used = used,
            Reading::SlowStartup(apps) => inputs.slow_startup = apps.map(|a| a.len()),
            Reading::ProtectionsOff(n) => inputs.protections_off = n,
            Reading::Sharing {
                left_on,
                updates_stopped,
            } => {
                inputs.privacy_left_on = left_on;
                inputs.updates_stopped = updates_stopped;
            }
            Reading::BroadExtensions(n) => inputs.broad_extensions = Some(n),
            Reading::UpToDate(findings) => inputs.up_to_date = Some(findings),
            Reading::Junk(found) => {
                inputs.cleanable = found.map(|f| {
                    f.iter()
                        .filter(|row| row.is_junk())
                        .map(|row| row.size)
                        .sum()
                });
            }
        }
    }
}

/// Every reading, quick ones first: run each on its own thread and apply them as they come.
pub fn all(elevated: bool) -> Vec<Box<dyn FnOnce() -> Reading + Send>> {
    let mut all = all_but_up_to_date(elevated);
    all.push(Box::new(|| Reading::UpToDate(up_to_date())));
    all
}

/// [`all`] without the Up to date reading, for a caller that runs the Health check anyway and
/// takes that reading from it ([`up_to_date_in`]).
pub fn all_but_up_to_date(elevated: bool) -> Vec<Box<dyn FnOnce() -> Reading + Send>> {
    vec![
        Box::new(|| Reading::Memory(memory_used().unwrap_or(0.0))),
        Box::new(|| Reading::Disk(disk_used().unwrap_or(0.0))),
        Box::new(sharing),
        Box::new(|| Reading::BroadExtensions(broad_extensions())),
        Box::new(|| Reading::ProtectionsOff(protections_off())),
        Box::new(move || Reading::SlowStartup(slow_startup(elevated))),
        Box::new(|| Reading::Junk(junk())),
    ]
}

/// Memory in use, 0 to 1. Instant.
pub fn memory_used() -> Option<f32> {
    let memory = fusionpc_win::monitor::memory().ok()?;
    fraction(memory.total.saturating_sub(memory.available), memory.total)
}

/// The system drive in use, 0 to 1. Instant.
pub fn disk_used() -> Option<f32> {
    let usage = crate::disk::system_drive_usage().ok()?;
    fraction(usage.total.saturating_sub(usage.free), usage.total)
}

fn fraction(part: u64, whole: u64) -> Option<f32> {
    (whole > 0).then(|| (part as f64 / whole as f64).clamp(0.0, 1.0) as f32)
}

/// Startup apps on that Windows' start-up log says slow the start, leaving out those that should
/// keep starting (the antivirus, a virtual machine's tools). Windows shows the log only to
/// administrators. A few seconds.
pub fn slow_startup(elevated: bool) -> Option<Vec<SlowApp>> {
    let report = crate::boot::read(&system_env).ok()?;
    if report.boots.is_empty() && report.slow.is_empty() && !elevated {
        return None;
    }
    let entries = crate::startup::list(&SystemRegistry, &system_env);
    Some(
        entries
            .into_iter()
            .filter(|e| e.enabled && crate::startup::needed(e).is_none())
            .filter_map(|entry| {
                let seconds = crate::boot::impact_of(&report, &entry.name, &entry.command)?.seconds;
                Some(SlowApp { entry, seconds })
            })
            .collect(),
    )
}

/// Protections that are off (`crate::security`). About a second.
pub fn protections_off() -> Option<usize> {
    crate::security::off_count(&crate::security::read(&SystemRegistry))
}

/// The "Privacy first" settings that fit this PC and still share data, and whether automatic
/// updates are stopped. Settings an administrator copy cannot see (another user's) count as off,
/// as on the Optimizations page. Instant.
pub fn sharing() -> Reading {
    let build = crate::system::read_here().build;
    let machine_only = crate::elevation::current().machine_only();
    let states: Vec<(&str, State)> = tweaks::available(build)
        .into_iter()
        .map(|tweak| {
            let elsewhere = machine_only
                && tweak
                    .changes
                    .iter()
                    .any(|c| c.hive == crate::registry::Hive::CurrentUser);
            let state = if elsewhere {
                State::Off
            } else {
                tweaks::state(&SystemRegistry, tweak)
            };
            (tweak.id, state)
        })
        .collect();
    let (left_on, updates_stopped) = sharing_from(&states);
    Reading::Sharing {
        left_on,
        updates_stopped,
    }
}

/// From each setting's id and state: how many of the "Privacy first" bundle are not fully on,
/// and whether "Stop automatic updates" is on (`None` when this Windows has no such setting).
fn sharing_from(states: &[(&str, State)]) -> (usize, Option<bool>) {
    let bundle = tweaks::presets().iter().find(|p| p.id == "privacy-first");
    let left_on = bundle.map_or(0, |bundle| {
        states
            .iter()
            .filter(|(id, state)| bundle.tweaks.contains(id) && *state != State::On)
            .count()
    });
    let stopped = states
        .iter()
        .find(|(id, _)| *id == "no-automatic-updates")
        .map(|(_, state)| *state == State::On);
    (left_on, stopped)
}

/// Extensions switched on that can read every site and that the person has not trusted.
/// Instant.
pub fn broad_extensions() -> usize {
    let trusted = crate::extensions::trusted_path()
        .map(|path| crate::extensions::load_trusted(&path))
        .unwrap_or_default();
    crate::extensions::broad_count(&crate::extensions::list(&system_env), &trusted)
}

/// The Health check's findings that keep Windows up to date (support, updates, drivers, disk
/// health, restore points). Several seconds: it runs the whole check (`crate::checkup::run`).
pub fn up_to_date() -> Vec<(usize, String, Severity)> {
    up_to_date_in(&crate::checkup::run(None, None).0)
}

/// [`up_to_date`] from a Health check already run, so a caller showing that check need not run
/// it twice.
pub fn up_to_date_in(report: &health::HealthReport) -> Vec<(usize, String, Severity)> {
    report
        .findings
        .iter()
        .enumerate()
        .filter(|(_, f)| category_of(f.tool) == Category::UpToDate)
        .map(|(index, f)| (index, f.title.clone(), f.severity))
        .collect()
}

/// The piece of the score ring a Health check finding belongs to, from the page that deals
/// with it.
pub fn category_of(tool: Option<Tool>) -> Category {
    match tool {
        Some(Tool::Startup | Tool::Restart) => Category::Speed,
        Some(Tool::Cleaner | Tool::Space | Tool::Programs | Tool::Duplicates) => Category::Space,
        Some(Tool::WindowsSecurity) => Category::Security,
        Some(Tool::WindowsUpdate | Tool::Drivers | Tool::Disk | Tool::RestorePoints) | None => {
            Category::UpToDate
        }
    }
}

/// What the cleaner would find with every rule of this PC's catalog, the person's own rules
/// included, minus their exclusions, each rule selected as they last left it on a Junk files page
/// (the settings both apps share), else as the catalog says. Seconds, more on a PC full of junk.
pub fn junk() -> Option<Vec<crate::junk::Found>> {
    let choices = crate::appsettings::default_path()
        .map(|path| crate::appsettings::load(&path).cleanup_choices)
        .unwrap_or_default();
    match crate::junk::scan(&choices, &AtomicBool::new(false)) {
        crate::junk::CleanupState::Ready { found, .. } => Some(found),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_land_where_the_score_looks() {
        let mut inputs = Inputs {
            memory_used: 0.0,
            disk_used: 0.0,
            slow_startup: None,
            cleanable: None,
            protections_off: None,
            privacy_left_on: 0,
            broad_extensions: None,
            up_to_date: None,
            updates_stopped: None,
        };
        Reading::Memory(0.5).apply(&mut inputs);
        let app = SlowApp {
            entry: crate::startup::StartupEntry {
                name: "Slow".into(),
                command: "slow.exe".into(),
                source: crate::startup::Source::UserRegistry,
                enabled: true,
            },
            seconds: 4,
        };
        Reading::SlowStartup(Some(vec![app.clone(), app])).apply(&mut inputs);
        Reading::Sharing {
            left_on: 3,
            updates_stopped: Some(false),
        }
        .apply(&mut inputs);
        Reading::BroadExtensions(1).apply(&mut inputs);
        Reading::UpToDate(vec![]).apply(&mut inputs);
        let row = |size| crate::junk::Found {
            id: "t".into(),
            name: "T".into(),
            description: String::new(),
            size,
            files: 1,
            selected: true,
            risk: crate::catalog::Risk::Low,
            category: crate::catalog::Category::SystemTemp,
            recommended: true,
            paths: Vec::new(),
            handler: None,
            needs_admin: false,
        };
        let mut old_windows = row(1000);
        old_windows.handler = Some("Previous Installations".to_string());
        Reading::Junk(Some(vec![row(3), row(4), old_windows])).apply(&mut inputs);
        assert_eq!(inputs.memory_used, 0.5);
        assert_eq!(inputs.slow_startup, Some(2));
        assert_eq!(inputs.privacy_left_on, 3);
        assert_eq!(inputs.updates_stopped, Some(false));
        assert_eq!(inputs.broad_extensions, Some(1));
        assert_eq!(inputs.up_to_date, Some(vec![]));
        assert_eq!(inputs.cleanable, Some(7));
    }

    #[test]
    fn a_fraction_of_nothing_is_unknown() {
        assert_eq!(fraction(1, 0), None);
        assert_eq!(fraction(1, 4), Some(0.25));
        assert_eq!(fraction(9, 4), Some(1.0), "never more than all");
    }

    #[test]
    fn sharing_counts_the_privacy_bundle_left_on_and_reads_updates() {
        let bundle = tweaks::presets()
            .iter()
            .find(|p| p.id == "privacy-first")
            .expect("the bundle exists");
        let first = bundle.tweaks.first().copied().expect("it has settings");
        let all_on: Vec<(&str, State)> = bundle.tweaks.iter().map(|id| (*id, State::On)).collect();
        assert_eq!(sharing_from(&all_on), (0, None));
        let mut one_off = all_on.clone();
        one_off[0] = (first, State::Off);
        one_off.push(("no-automatic-updates", State::On));
        assert_eq!(sharing_from(&one_off), (1, Some(true)));
        assert_eq!(sharing_from(&[("unrelated", State::Off)]), (0, None));
    }

    #[test]
    fn findings_go_to_the_area_that_deals_with_them() {
        assert_eq!(category_of(Some(Tool::Startup)), Category::Speed);
        assert_eq!(category_of(Some(Tool::Cleaner)), Category::Space);
        assert_eq!(category_of(Some(Tool::WindowsSecurity)), Category::Security);
        assert_eq!(category_of(Some(Tool::Drivers)), Category::UpToDate);
        assert_eq!(category_of(None), Category::UpToDate);
    }
}
