//! Junk files: what a scan of the cleaning catalog found, rule by rule, which of it is selected
//! (the person's saved choices, else the catalog's default), the quick picks, and cleaning what is
//! selected with its summary and the reasons anything stayed. Shared by the apps' Junk files pages
//! and the Overview's Ignite.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};

use crate::catalog::{Catalog, Category, Risk};
use crate::clean::{CleanItem, CleanOptions, CleanReport, ItemOutcome, Refusal, Status, clean};
use crate::delete::FailureKind;
use crate::describe::human;
use crate::process::{SystemRunner, SystemServices, running_processes};
use crate::scan::{ScanOptions, ScanReport};

/// Said instead of cleaning when the exclusions list is damaged.
pub const PAUSED: &str = "Your exclusions list could not be read, so this is paused until it is fixed on the Exclusions page.";

/// This PC's catalog with the person's own rules added.
pub fn catalog() -> Result<Catalog, String> {
    let mut catalog = crate::default_catalog()
        .map(crate::system::catalog_for_this_pc)
        .map_err(|e| e.to_string())?;
    let rules = match crate::custom::default_path() {
        Some(path) => crate::custom::load(&path).map_err(|_| "Your custom rules could not be read, so this is paused until they are fixed on the Custom rules page.".to_string())?,
        None => Vec::new(),
    };
    crate::custom::apply(&mut catalog, &rules).map_err(|e| e.to_string())?;
    Ok(catalog)
}

/// The saved exclusions; a damaged list is an error.
pub fn exclusions() -> Result<Vec<PathBuf>, String> {
    match crate::exclusions::default_path() {
        Some(path) => crate::exclusions::load(&path).map_err(|e| e.to_string()),
        None => Ok(Vec::new()),
    }
}

/// One kind of leftover that was found on this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The catalog rule's id, which is how a choice is remembered.
    pub id: String,
    pub name: String,
    pub description: String,
    pub size: u64,
    pub files: u64,
    /// Selected for the next clean. Starts as the catalog's own default for the rule.
    pub selected: bool,
    pub risk: Risk,
    /// What kind of leftover it is, which the quick picks go by.
    pub category: Category,
    /// The catalog's own default for the rule, which "Recommended" restores.
    pub recommended: bool,
    /// What the scan found under this rule that is marked for cleaning, with each size.
    pub paths: Vec<(PathBuf, u64)>,
    /// The Windows Disk Cleanup handler that cleans this rule ("Previous Installations" is
    /// Windows.old), which measured `size` itself; cleaning runs it instead of removing paths.
    pub handler: Option<String>,
}

impl Found {
    /// Whether it counts as junk in the score and the Overview's totals. The earlier Windows kept
    /// after an upgrade does not: it is there so the person can go back, and has its own line.
    pub fn is_junk(&self) -> bool {
        self.handler.as_deref() != Some("Previous Installations")
    }
}

/// Nothing is measured until the person presses Analyze.
#[derive(Clone, Debug, Default)]
pub enum CleanupState {
    #[default]
    NotScanned,
    Scanning,
    /// Files are being removed.
    Cleaning,
    Ready {
        found: Vec<Found>,
        took: Duration,
        /// Stop was pressed, so only part of the PC was measured.
        stopped: bool,
    },
    Failed(String),
}

/// Measures every rule that applies to this PC, the person's own included. Reads folder sizes only.
pub fn scan(choices: &BTreeMap<String, bool>, cancel: &AtomicBool) -> CleanupState {
    scan_live(choices, cancel, &|_| {})
}

/// What a live scan says as it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Rules done so far, of how many.
    Rules { done: usize, total: usize },
    /// A rule that found something, as its row will show.
    Found(Found),
    /// Every kind is checked; Windows is still measuring what its own cleanup would free (the
    /// previous Windows installation takes a while to count).
    Waiting,
}

/// [`scan`], telling `on` about each rule as it finishes, so a page can fill in as it goes.
pub fn scan_live(
    choices: &BTreeMap<String, bool>,
    cancel: &AtomicBool,
    on: &(dyn Fn(Progress) + Sync),
) -> CleanupState {
    let catalog = match catalog() {
        Ok(catalog) => catalog,
        Err(why) => return CleanupState::Failed(why),
    };
    let exclusions = match exclusions() {
        Ok(list) => list,
        Err(_) => return CleanupState::Failed(PAUSED.to_string()),
    };
    let started = Instant::now();
    // Windows' own cleanup handlers (Windows.old among them, slow to count) are measured beside
    // the scan, not after it, so they add little to the wait.
    std::thread::scope(|scope| {
        let handlers =
            scope.spawn(|| handler_rows(&catalog, choices, &|name| measure_handler(name, cancel)));
        let report = crate::scan::scan_with_progress(
            &catalog,
            &ScanOptions {
                env: &crate::scan::system_env,
                now: std::time::SystemTime::now(),
                exclusions: &exclusions,
            },
            cancel,
            &|event| {
                if let crate::scan::ScanEvent::Finished {
                    rule,
                    result,
                    index,
                    total,
                } = event
                {
                    if let Some(row) = row_of(rule, result, choices) {
                        on(Progress::Found(row));
                    }
                    on(Progress::Rules {
                        done: index + 1,
                        total: *total,
                    });
                }
            },
        );
        let mut found = found_from(&catalog, &report, choices);
        if !handlers.is_finished() && !report.cancelled {
            on(Progress::Waiting);
        }
        // A panic while measuring loses only those rows.
        let rows = handlers.join().unwrap_or_default();
        if !report.cancelled {
            for row in rows {
                on(Progress::Found(row.clone()));
                found.push(row);
            }
            sort(&mut found);
        }
        CleanupState::Ready {
            found,
            took: started.elapsed(),
            stopped: report.cancelled,
        }
    })
}

/// The rules that found something, biggest first. A row is selected as the person last left it, or
/// as the catalog says when they never chose.
fn found_from(
    catalog: &Catalog,
    report: &ScanReport,
    choices: &BTreeMap<String, bool>,
) -> Vec<Found> {
    let mut found: Vec<Found> = report
        .rules
        .iter()
        .filter_map(|result| {
            let rule = catalog
                .rules
                .iter()
                .find(|rule| rule.id == result.rule_id)?;
            row_of(rule, result, choices)
        })
        .collect();
    sort(&mut found);
    found
}

/// Biggest first, then by name: the order the rows show in.
pub fn sort(found: &mut [Found]) {
    found.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
}

/// A rule's row, selected as the person last left it or as the catalog says; `None` when the
/// rule found nothing.
fn row_of(
    rule: &crate::catalog::Rule,
    result: &crate::scan::RuleResult,
    choices: &BTreeMap<String, bool>,
) -> Option<Found> {
    (result.total_size > 0).then(|| Found {
        id: rule.id.clone(),
        name: rule.name.clone(),
        description: rule.description.clone(),
        size: result.total_size,
        files: result.items.iter().map(|item| item.files).sum(),
        selected: choices
            .get(&rule.id)
            .copied()
            .unwrap_or(rule.default_selected),
        risk: rule.risk,
        category: rule.category,
        recommended: rule.default_selected,
        paths: result
            .items
            .iter()
            .filter(|item| item.selected)
            .map(|item| (item.path.clone(), item.size))
            .collect(),
        handler: None,
    })
}

/// The Disk Cleanup handler a rule runs, when its one command is `fusionpc disk-cleanup <handler>`.
pub fn handler_of(rule: &crate::catalog::Rule) -> Option<&str> {
    rule.targets.iter().find_map(|target| match target {
        crate::catalog::Target::Command { command, .. } => match command.as_slice() {
            [program, step, handler] if program == "fusionpc" && step == "disk-cleanup" => {
                Some(handler.as_str())
            }
            _ => None,
        },
        _ => None,
    })
}

/// How much Disk Cleanup handler `name` could free on the Windows drive; `None` when it cannot
/// say (it is not registered, or it needs administrator rights to look). Changes nothing.
pub fn handler_size(name: &str) -> Option<u64> {
    let drive = crate::scan::system_env("SystemDrive").unwrap_or_else(|| "C:".to_string());
    let volume = format!("{}\\", drive.trim_end_matches('\\'));
    fusionpc_win::diskcleanup::space_used(name, &volume).ok()
}

/// The folder Windows keeps the earlier Windows in after an upgrade: `C:\Windows.old`.
pub fn previous_windows_folder() -> PathBuf {
    let drive = crate::scan::system_env("SystemDrive").unwrap_or_else(|| "C:".to_string());
    PathBuf::from(format!("{}\\Windows.old", drive.trim_end_matches('\\')))
}

/// What a handler would free, as the scan shows it. Without administrator rights the "Previous
/// Installations" handler says 0 even when Windows.old is there, so that folder is then counted
/// directly (what can be read of it; it changes nothing).
fn measure_handler(name: &str, cancel: &AtomicBool) -> Option<u64> {
    if name != "Previous Installations" {
        return handler_size(name);
    }
    let folder = previous_windows_folder();
    let Some(stamp) = folder_stamp(&folder) else {
        return handler_size(name);
    };
    // Windows takes many seconds to measure Windows.old, which does not change once there, so
    // the size is kept until the folder is replaced or changed (cleaning it removes it).
    let file = crate::appsettings::data_dir().map(|dir| dir.join(PREVIOUS_WINDOWS_SIZE));
    remembered(file.as_deref(), stamp, || {
        let said = handler_size(name);
        if said.is_some_and(|size| size > 0) {
            return said;
        }
        let counted = crate::space::analyze(&folder, cancel, None);
        (!counted.cancelled).then_some(counted.total)
    })
}

/// Where the last measured size of Windows.old is kept, in FusionPC's folder.
const PREVIOUS_WINDOWS_SIZE: &str = "previous-windows-size.json";

/// A folder's creation and last change, in 100-nanosecond steps since 1970; `None` when it is
/// not a folder or Windows cannot say.
fn folder_stamp(folder: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(folder).ok().filter(|m| m.is_dir())?;
    let since = |at: SystemTime| -> Option<u64> {
        let steps = at.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos() / 100;
        u64::try_from(steps).ok()
    };
    Some((since(meta.created().ok()?)?, since(meta.modified().ok()?)?))
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
struct Remembered {
    stamp: (u64, u64),
    size: u64,
}

/// The size kept in `file` for a folder last seen as `stamp`, else what `measure` says, then
/// kept for next time. Nothing is kept when `measure` has no answer (it was cancelled, or Windows
/// could not say) or there is no `file`; a damaged file is measured again.
fn remembered(
    file: Option<&Path>,
    stamp: (u64, u64),
    measure: impl FnOnce() -> Option<u64>,
) -> Option<u64> {
    let kept = file
        .and_then(|f| std::fs::read(f).ok())
        .and_then(|bytes| serde_json::from_slice::<Remembered>(&bytes).ok())
        .filter(|kept| kept.stamp == stamp);
    if let Some(kept) = kept {
        return Some(kept.size);
    }
    let size = measure()?;
    if let Some(file) = file
        && let Ok(bytes) = serde_json::to_vec(&Remembered { stamp, size })
    {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Only a shortcut: failing to keep it costs the next scan its wait, nothing else.
        let _ = std::fs::write(file, bytes);
    }
    Some(size)
}

/// The rows of rules that a Windows Disk Cleanup handler cleans, as each handler measures them.
/// Only those with something to free.
fn handler_rows(
    catalog: &Catalog,
    choices: &BTreeMap<String, bool>,
    measure: &dyn Fn(&str) -> Option<u64>,
) -> Vec<Found> {
    catalog
        .rules
        .iter()
        .filter_map(|rule| {
            let handler = handler_of(rule)?;
            let size = measure(handler).filter(|size| *size > 0)?;
            Some(Found {
                id: rule.id.clone(),
                name: rule.name.clone(),
                description: rule.description.clone(),
                size,
                files: 0,
                selected: choices
                    .get(&rule.id)
                    .copied()
                    .unwrap_or(rule.default_selected),
                risk: rule.risk,
                category: rule.category,
                recommended: rule.default_selected,
                paths: Vec::new(),
                handler: Some(handler.to_string()),
            })
        })
        .collect()
}

/// Bytes in the selected rows.
/// What a clean would remove now: the selected size and the names of the selected rules that found
/// something. `None` until an analysis has finished.
pub fn selected(state: &CleanupState) -> Option<(u64, Vec<String>)> {
    let CleanupState::Ready { found, .. } = state else {
        return None;
    };
    let names = found
        .iter()
        .filter(|item| item.selected && item.size > 0)
        .map(|item| item.name.clone())
        .collect();
    Some((selected_size(found), names))
}

pub fn selected_size(found: &[Found]) -> u64 {
    found
        .iter()
        .filter(|item| item.selected)
        .map(|item| item.size)
        .sum()
}

/// Bytes the last analysis found, or `None` before one has finished.
pub fn cleanable_bytes(state: &CleanupState) -> Option<u64> {
    match state {
        CleanupState::Ready { found, .. } => Some(found.iter().map(|item| item.size).sum()),
        _ => None,
    }
}

/// Writes what is selected into `choices`, the part of the settings that is saved.
pub fn remember(state: &CleanupState, choices: &mut BTreeMap<String, bool>) {
    if let CleanupState::Ready { found, .. } = state {
        for item in found {
            choices.insert(item.id.clone(), item.selected);
        }
    }
}

/// Selects or deselects row `index`. Nothing else changes, and nothing on disk is touched.
pub fn set_selected(state: &mut CleanupState, index: usize, on: bool) {
    if let CleanupState::Ready { found, .. } = state
        && let Some(item) = found.get_mut(index)
    {
        item.selected = on;
    }
}

/// The "Select all" checkbox: selected when every row is, empty when none is, partly otherwise.
pub fn select_state(found: &[Found]) -> Option<bool> {
    let selected = found.iter().filter(|row| row.selected).count();
    match selected {
        0 => Some(false),
        n if n == found.len() => Some(true),
        _ => None,
    }
}

/// What clicking "Select all" does: clear everything when every row is selected, otherwise select all.
pub fn toggle_all(state: &mut CleanupState) {
    if let CleanupState::Ready { found, .. } = state {
        let on = select_state(found) != Some(true);
        set_all_selected(state, on);
    }
}

/// Selects or deselects every row at once.
pub fn set_all_selected(state: &mut CleanupState, on: bool) {
    if let CleanupState::Ready { found, .. } = state {
        for item in found {
            item.selected = on;
        }
    }
}

/// The common choices above the list: each selects the rows it names and deselects the rest, and the
/// rows can still be changed by hand afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// What the catalog selects for a person who never chose.
    Recommended,
    /// Only what is marked safe: nothing that can matter if it goes.
    Safe,
    Browsers,
    /// Temporary files, logs and shell caches Windows makes again.
    WindowsTemp,
    Developer,
}

pub const PICKS: [Pick; 5] = [
    Pick::Recommended,
    Pick::Safe,
    Pick::Browsers,
    Pick::WindowsTemp,
    Pick::Developer,
];

impl Pick {
    pub fn label(self) -> &'static str {
        match self {
            Pick::Recommended => "Recommended",
            Pick::Safe => "Safe only",
            Pick::Browsers => "Browsers",
            Pick::WindowsTemp => "Windows temporary files",
            Pick::Developer => "Developer tools",
        }
    }

    fn names(self, row: &Found) -> bool {
        match self {
            Pick::Recommended => row.recommended,
            Pick::Safe => row.risk == Risk::Safe,
            Pick::Browsers => row.category == Category::Browser,
            Pick::WindowsTemp => matches!(
                row.category,
                Category::SystemTemp | Category::SystemLogs | Category::ShellCache
            ),
            Pick::Developer => row.category == Category::Developer,
        }
    }
}

/// Selects exactly the rows `pick` names. Nothing on disk is touched.
pub fn apply_pick(state: &mut CleanupState, pick: Pick) {
    if let CleanupState::Ready { found, .. } = state {
        apply_pick_rows(found, pick);
    }
}

/// Selects exactly the rows `pick` names.
pub fn apply_pick_rows(rows: &mut [Found], pick: Pick) {
    for row in rows {
        row.selected = pick.names(row);
    }
}

/// How much the rows a pick names hold, and how many there are; a pick that names nothing is not
/// offered.
pub fn pick_size(found: &[Found], pick: Pick) -> (u64, usize) {
    found
        .iter()
        .filter(|row| pick.names(row))
        .fold((0, 0), |(size, n), row| (size + row.size, n + 1))
}

/// The items of every selected row, as core's `clean` takes them.
pub fn items_to_clean(found: &[Found]) -> Vec<CleanItem> {
    found
        .iter()
        .filter(|row| row.selected)
        .flat_map(|row| {
            row.paths.iter().map(|(path, size)| CleanItem {
                rule_id: row.id.clone(),
                path: path.clone(),
                size: *size,
            })
        })
        .collect()
}

/// The question shown before anything is removed, and what it would do.
pub fn confirm_lines(found: &[Found]) -> (String, Vec<String>) {
    let selected: Vec<&Found> = found.iter().filter(|row| row.selected).collect();
    let title = format!("Remove {}?", human(selected_size(found)));
    let names: Vec<&str> = selected.iter().map(|row| row.name.as_str()).collect();
    let mut lines = vec![format!("{}: {}.", selected.len(), names.join(", "))];
    let risky: Vec<&str> = selected
        .iter()
        .filter(|row| row.risk == Risk::High)
        .map(|row| row.name.as_str())
        .collect();
    if !risky.is_empty() {
        lines.push(format!("High risk is selected: {}.", risky.join(", ")));
    }
    lines.push("Files that are in use or protected are skipped.".to_string());
    (title, lines)
}

/// What happened, in one or two sentences.
pub fn summary(report: &CleanReport) -> String {
    let done = report.count(|status| {
        matches!(
            status,
            Status::Cleaned | Status::AlreadyGone | Status::Partial
        )
    });
    let left = report.count(|status| {
        matches!(
            status,
            Status::Failed(_) | Status::Refused(_) | Status::Partial
        )
    });
    // What Stop left was never tried, so it is not among what could not be removed.
    let mut line = if report.cancelled {
        format!(
            "Stopped. Freed {} from {done} items; the rest was left as it was.",
            human(report.freed())
        )
    } else if done == 0 && left == 0 {
        "Nothing to remove.".to_string()
    } else if done == 0 {
        // Nothing went: say so plainly, then why, rather than "Freed 0 B from 0 items".
        format!(
            "Nothing was removed: {} could not be.",
            crate::describe::plural(left, "item", "items")
        )
    } else {
        format!("Freed {} from {done} items.", human(report.freed()))
    };
    if left > 0 && done > 0 {
        line.push_str(&format!(" {left} could not be fully removed:"));
    }
    if !report.services_not_restarted.is_empty() {
        line.push_str(&format!(
            " These services were stopped and did not start again: {}.",
            report.services_not_restarted.join(", ")
        ));
    }
    line
}

/// Why an item was left, in words; `None` when it is gone.
fn why_left(outcome: &ItemOutcome, elevated: bool) -> Option<String> {
    let kind_text = |kind: &FailureKind| match kind {
        FailureKind::InUse => "in use by another program".to_string(),
        // Running as administrator does not lift every denial: Windows keeps some files for itself.
        FailureKind::PermissionDenied if elevated => {
            "access denied, even as administrator".to_string()
        }
        FailureKind::PermissionDenied => "needs administrator".to_string(),
        FailureKind::CloudPlaceholder => "online-only file, left alone".to_string(),
        FailureKind::Panicked(_) => "internal error".to_string(),
        FailureKind::Other(text) => text.clone(),
    };
    match &outcome.status {
        Status::Cleaned | Status::AlreadyGone | Status::DryRun => None,
        Status::Failed(kind) => Some(kind_text(kind)),
        Status::Partial => Some(
            outcome
                .failures
                .first()
                .map_or("some files could not be removed".to_string(), |failure| {
                    kind_text(&failure.kind)
                }),
        ),
        Status::Cancelled => None,
        Status::Refused(refusal) => Some(match refusal {
            Refusal::ProcessRunning(program) => format!("close {program} first"),
            Refusal::HighRiskNotConfirmed => "high risk, not confirmed".to_string(),
            Refusal::Protected | Refusal::UserExcluded => "protected".to_string(),
            Refusal::TooRecent => "changed too recently".to_string(),
            Refusal::NeedsServiceStop(_) | Refusal::ServiceStopFailed { .. } => {
                "a Windows service needs stopping".to_string()
            }
            Refusal::CloudPlaceholder => "online-only file, left alone".to_string(),
            _ => "refused for safety".to_string(),
        }),
    }
}

/// The name of one file that stayed, so the person can look at it.
fn example_file(outcome: &ItemOutcome) -> Option<String> {
    let path = outcome
        .failures
        .first()
        .map_or(&outcome.path, |failure| &failure.path);
    Some(path.file_name()?.to_string_lossy().into_owned())
}

/// One line per kind of leftover and reason, like "Temporary files: in use by another program (3),
/// for example a.tmp".
pub fn stuck_lines(
    report: &CleanReport,
    elevated: bool,
    name_of: &dyn Fn(&str) -> String,
) -> Vec<String> {
    const SHOWN: usize = 8;
    let mut groups: BTreeMap<(String, String), (usize, Option<String>)> = BTreeMap::new();
    for outcome in &report.outcomes {
        if let Some(why) = why_left(outcome, elevated) {
            let group = groups.entry((name_of(&outcome.rule_id), why)).or_default();
            group.0 += 1;
            if group.1.is_none() {
                group.1 = example_file(outcome);
            }
        }
    }
    let mut lines: Vec<String> = groups
        .iter()
        .take(SHOWN)
        .map(|((name, why), (count, example))| match example {
            Some(file) => format!("{name}: {why} ({count}), for example {file}"),
            None => format!("{name}: {why} ({count})"),
        })
        .collect();
    if groups.len() > SHOWN {
        lines.push(format!("and {} more", groups.len() - SHOWN));
    }
    lines
}

/// What the page says after a clean: a sentence and, when some items stayed, why.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanNote {
    pub headline: String,
    pub stuck: Vec<String>,
}

/// Runs the Disk Cleanup handlers of the selected rows (through the allowlisted runner, with a
/// restore point first), each with what came of it.
fn run_handlers(
    catalog: &Catalog,
    found: &[Found],
    cancel: &AtomicBool,
) -> Vec<(String, Result<(), String>)> {
    let ids: Vec<String> = found
        .iter()
        .filter(|row| row.selected && row.handler.is_some())
        .map(|row| row.id.clone())
        .collect();
    if ids.is_empty() {
        return Vec::new();
    }
    let env = crate::scan::system_env;
    let plans = crate::commands::plan_commands(
        catalog,
        &ids,
        &crate::commands::CommandOptions {
            env: &env,
            running: &running_processes,
            // The confirmation named every high-risk row that is selected.
            confirm_high_risk: true,
            elevated: fusionpc_win::is_elevated(),
        },
    );
    let runner = SystemRunner { env: &env };
    let opts = crate::execute::ExecuteOptions::new(&runner, &env, cancel);
    crate::execute::execute_plans(&plans, &opts)
        .into_iter()
        .map(|run| {
            let said = match run.status {
                crate::execute::RunStatus::Succeeded => Ok(()),
                crate::execute::RunStatus::Failed(why)
                | crate::execute::RunStatus::RestorePointFailed(why) => Err(why),
                crate::execute::RunStatus::Cancelled => {
                    Err("stopped before it started".to_string())
                }
                crate::execute::RunStatus::NotPlanned(why) => {
                    Err(crate::describe::command_refusal_text(&why))
                }
            };
            (run.rule_id, said)
        })
        .collect()
}

/// Removes what is selected and says what happened. This deletes files.
pub fn clean_selected(found: &[Found], cancel: &AtomicBool) -> CleanNote {
    let catalog = match catalog() {
        Ok(catalog) => catalog,
        Err(why) => {
            return CleanNote {
                headline: format!("Nothing was cleaned. {why}"),
                stuck: Vec::new(),
            };
        }
    };
    let exclusions = match exclusions() {
        Ok(list) => list,
        Err(_) => {
            return CleanNote {
                headline: format!("Nothing was cleaned. {}", PAUSED),
                stuck: Vec::new(),
            };
        }
    };
    let env = crate::scan::system_env;
    // The runner only starts allowlisted programs under %SystemRoot%; see `crate::process`.
    let runner = SystemRunner { env: &env };
    let services = SystemServices::new(&runner, &env);
    let recycle = |path: &Path| crate::audit::recycle(path);
    let opts = CleanOptions {
        // The confirmation named every high-risk row that is selected.
        confirm_high_risk: found
            .iter()
            .any(|row| row.selected && row.risk == Risk::High),
        exclusions: &exclusions,
        services: Some(&services),
        recycle: Some(&recycle),
        ..CleanOptions::new(&env, &running_processes, cancel)
    };
    let report = clean(&catalog, &items_to_clean(found), &opts);
    let handled = run_handlers(&catalog, found, cancel);
    // Into the cleaning history; a history that cannot be written never fails the clean.
    if let Some(path) = crate::runlog::default_path() {
        let run = crate::runlog::from_report(&report, &[], "app", SystemTime::now());
        _ = crate::runlog::append(&path, &run);
    }
    let name_of = |id: &str| {
        found
            .iter()
            .find(|row| row.id == id)
            .map_or_else(|| id.to_string(), |row| row.name.clone())
    };
    let mut stuck = stuck_lines(
        &report,
        fusionpc_win::is_elevated().unwrap_or(false),
        &name_of,
    );
    let mut headline = summary(&report);
    for (id, said) in handled {
        match said {
            Ok(()) => {
                headline.push_str(&format!(" Windows cleaned {}.", name_of(&id)));
            }
            Err(why) => stuck.push(format!("{}: {why}", name_of(&id))),
        }
    }
    CleanNote { headline, stuck }
}

#[cfg(test)]
mod tests {
    use crate::scan::{Item, RuleResult};

    use super::*;

    fn catalog() -> Catalog {
        crate::default_catalog().expect("catalog")
    }

    #[test]
    fn windows_old_is_measured_once_until_it_changes_and_an_unanswered_measure_is_not_kept() {
        let dir = crate::testutil::TempDir::new();
        let file = dir.path().join("FusionPC").join(PREVIOUS_WINDOWS_SIZE);
        let measured = std::cell::Cell::new(0);
        let measure = |size: Option<u64>| {
            measured.set(measured.get() + 1);
            size
        };
        // Cancelled or unanswered: said as such and measured again next time.
        assert_eq!(remembered(Some(&file), (1, 2), || measure(None)), None);
        assert!(!file.exists());
        assert_eq!(
            remembered(Some(&file), (1, 2), || measure(Some(70))),
            Some(70)
        );
        assert_eq!(
            remembered(Some(&file), (1, 2), || measure(Some(99))),
            Some(70)
        );
        assert_eq!(measured.get(), 2);
        // The folder changed or was replaced: measured again.
        assert_eq!(
            remembered(Some(&file), (1, 3), || measure(Some(50))),
            Some(50)
        );
        assert_eq!(
            remembered(Some(&file), (1, 3), || measure(Some(99))),
            Some(50)
        );
        assert_eq!(measured.get(), 3);
        std::fs::write(&file, b"{damaged").unwrap();
        assert_eq!(
            remembered(Some(&file), (1, 3), || measure(Some(40))),
            Some(40)
        );
        assert_eq!(remembered(None, (1, 3), || measure(Some(30))), Some(30));
        assert_eq!(measured.get(), 5);
    }

    #[test]
    fn a_folder_has_a_stamp_and_a_file_or_nothing_has_none() {
        let dir = crate::testutil::TempDir::new();
        assert!(folder_stamp(dir.path()).is_some());
        let file = dir.write("a.txt", 3);
        assert_eq!(folder_stamp(&file), None);
        assert_eq!(folder_stamp(&dir.path().join("gone")), None);
    }

    fn result(rule_id: &str, size: u64, files: u64) -> RuleResult {
        RuleResult {
            rule_id: rule_id.to_string(),
            items: vec![Item {
                path: PathBuf::from("x"),
                name: "x".into(),
                size,
                files,
                modified: None,
                selected: true,
            }],
            total_size: size,
        }
    }

    #[test]
    fn what_was_found_is_listed_biggest_first_and_empty_rules_are_left_out() {
        let catalog = catalog();
        let ids: Vec<&str> = catalog
            .rules
            .iter()
            .take(3)
            .map(|r| r.id.as_str())
            .collect();
        let report = ScanReport {
            rules: vec![
                result(ids[0], 1_000, 3),
                result(ids[1], 0, 0),
                result(ids[2], 5_000, 7),
                result("no-such-rule", 9_999, 1),
            ],
            ..ScanReport::default()
        };
        let found = found_from(&catalog, &report, &BTreeMap::new());
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].size, found[0].files), (5_000, 7));
        assert_eq!((found[1].size, found[1].files), (1_000, 3));
        assert!(found[0].name == catalog.rules[2].name);
    }

    fn ready(found: Vec<Found>) -> CleanupState {
        CleanupState::Ready {
            found,
            took: Duration::from_millis(2_900),
            stopped: false,
        }
    }

    #[test]
    fn rows_start_as_the_catalog_says_and_selecting_changes_only_that_row() {
        let catalog = catalog();
        let rule = &catalog.rules[0];
        let report = ScanReport {
            rules: vec![result(&rule.id, 4_000, 4)],
            ..ScanReport::default()
        };
        let found = found_from(&catalog, &report, &BTreeMap::new());
        assert_eq!(found[0].selected, rule.default_selected);

        let mut state = ready(vec![
            Found {
                name: "A".into(),
                description: String::new(),
                size: 100,
                files: 1,
                selected: false,
                risk: Risk::Safe,
                category: Category::SystemTemp,
                recommended: false,
                id: String::new(),
                paths: Vec::new(),
                handler: None,
            },
            Found {
                name: "B".into(),
                description: String::new(),
                size: 50,
                files: 1,
                selected: false,
                risk: Risk::Safe,
                category: Category::SystemTemp,
                recommended: false,
                id: String::new(),
                paths: Vec::new(),
                handler: None,
            },
        ]);
        set_selected(&mut state, 1, true);
        set_selected(&mut state, 9, true);
        let CleanupState::Ready { found, .. } = &state else {
            panic!("still ready");
        };
        assert_eq!(
            found.iter().map(|f| f.selected).collect::<Vec<_>>(),
            [false, true]
        );
        assert_eq!(selected_size(found), 50);
        set_selected(&mut CleanupState::NotScanned, 0, true);

        set_all_selected(&mut state, true);
        let CleanupState::Ready { found, .. } = &state else {
            panic!("still ready");
        };
        assert_eq!(selected_size(found), 150);
        let mut state = state.clone();
        set_all_selected(&mut state, false);
        let CleanupState::Ready { found, .. } = &state else {
            panic!("still ready");
        };
        assert_eq!(selected_size(found), 0);
        set_all_selected(&mut CleanupState::Scanning, true);
    }

    #[test]
    fn the_cleanable_size_is_known_only_after_an_analysis() {
        assert_eq!(cleanable_bytes(&CleanupState::NotScanned), None);
        assert_eq!(cleanable_bytes(&CleanupState::Scanning), None);
        assert_eq!(cleanable_bytes(&ready(Vec::new())), Some(0));
    }

    #[test]
    fn what_the_person_selected_comes_back_after_the_next_analysis() {
        let catalog = catalog();
        let (first, second) = (&catalog.rules[0], &catalog.rules[1]);
        let report = ScanReport {
            rules: vec![result(&first.id, 4_000, 4), result(&second.id, 1_000, 1)],
            ..ScanReport::default()
        };
        // They flipped the first rule against its default and never touched the second.
        let mut choices = BTreeMap::new();
        choices.insert(first.id.clone(), !first.default_selected);
        let found = found_from(&catalog, &report, &choices);
        assert_eq!(found[0].id, first.id);
        assert_eq!(found[0].selected, !first.default_selected);
        assert_eq!(found[1].selected, second.default_selected);

        // Selecting in the list is written back to the choices that get saved.
        let mut state = ready(found);
        set_all_selected(&mut state, true);
        let mut saved = BTreeMap::new();
        remember(&state, &mut saved);
        assert_eq!(saved.get(&first.id), Some(&true));
        assert_eq!(saved.get(&second.id), Some(&true));
        remember(&CleanupState::Scanning, &mut saved);
        assert_eq!(saved.len(), 2);
    }

    #[test]
    fn a_quick_pick_selects_exactly_the_rows_it_names() {
        let mut browser = row("b", "Browser cache", false, Risk::Low, &[("b", 100)]);
        browser.category = Category::Browser;
        let mut temp = row("t", "Temp", true, Risk::Safe, &[("t", 50)]);
        temp.recommended = true;
        let mut dev = row("d", "Dev cache", true, Risk::Medium, &[("d", 30)]);
        dev.category = Category::Developer;
        let mut state = ready(vec![browser, temp, dev]);
        let selections = |state: &CleanupState| -> Vec<bool> {
            let CleanupState::Ready { found, .. } = state else {
                return Vec::new();
            };
            found.iter().map(|row| row.selected).collect()
        };
        apply_pick(&mut state, Pick::Browsers);
        assert_eq!(selections(&state), [true, false, false]);
        apply_pick(&mut state, Pick::Safe);
        assert_eq!(selections(&state), [false, true, false]);
        apply_pick(&mut state, Pick::Recommended);
        assert_eq!(selections(&state), [false, true, false]);
        apply_pick(&mut state, Pick::Developer);
        assert_eq!(selections(&state), [false, false, true]);
        let CleanupState::Ready { found, .. } = &state else {
            return;
        };
        assert_eq!(pick_size(found, Pick::Developer), (30, 1));
        assert_eq!(pick_size(found, Pick::WindowsTemp), (50, 1));
    }

    #[test]
    fn windows_old_shows_as_its_handler_measures_it_and_starts_cleared() {
        let catalog = crate::default_catalog().expect("catalog");
        let rule = catalog
            .rules
            .iter()
            .find(|r| r.id == "previous-windows")
            .expect("rule");
        assert_eq!(handler_of(rule), Some("Previous Installations"));
        let measure = |name: &str| match name {
            "Previous Installations" => Some(20_000_000_000),
            _ => Some(0),
        };
        let rows = handler_rows(&catalog, &BTreeMap::new(), &measure);
        assert_eq!(
            rows.len(),
            1,
            "only a handler with something to free: {rows:?}"
        );
        let old = &rows[0];
        assert_eq!(old.id, "previous-windows");
        assert_eq!(old.size, 20_000_000_000);
        assert!(
            !old.selected,
            "removing it ends going back, so it is never chosen for you"
        );
        assert_eq!(old.risk, Risk::High);
        assert!(old.paths.is_empty());
        // It is cleaned by its handler, never as files.
        assert!(items_to_clean(&rows).is_empty());
        // A handler that cannot say adds no row.
        assert!(handler_rows(&catalog, &BTreeMap::new(), &|_| None).is_empty());
    }

    fn row(id: &str, name: &str, selected: bool, risk: Risk, paths: &[(&str, u64)]) -> Found {
        Found {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            size: paths.iter().map(|(_, size)| size).sum(),
            files: paths.len() as u64,
            selected,
            risk,
            category: Category::SystemTemp,
            recommended: false,
            paths: paths
                .iter()
                .map(|(path, size)| (PathBuf::from(path), *size))
                .collect(),
            handler: None,
        }
    }

    #[test]
    fn the_select_all_box_is_full_empty_or_partly_and_a_click_selects_all_or_clears() {
        let rows = |selections: [bool; 2]| {
            ready(vec![
                row("a", "A", selections[0], Risk::Safe, &[]),
                row("b", "B", selections[1], Risk::Safe, &[]),
            ])
        };
        let state_of = |state: &CleanupState| match state {
            CleanupState::Ready { found, .. } => select_state(found),
            _ => None,
        };
        assert_eq!(state_of(&rows([true, true])), Some(true));
        assert_eq!(state_of(&rows([false, false])), Some(false));
        assert_eq!(state_of(&rows([true, false])), None);

        let mut state = rows([true, false]);
        toggle_all(&mut state);
        assert_eq!(state_of(&state), Some(true));
        toggle_all(&mut state);
        assert_eq!(state_of(&state), Some(false));
        toggle_all(&mut CleanupState::Scanning);
    }

    #[test]
    fn only_selected_rows_are_handed_to_the_cleaner() {
        let found = [
            row("a", "A", true, Risk::Safe, &[("a1", 10), ("a2", 20)]),
            row("b", "B", false, Risk::Safe, &[("b1", 99)]),
            row("c", "C", true, Risk::Low, &[("c1", 5)]),
        ];
        let items = items_to_clean(&found);
        let seen: Vec<(&str, u64)> = items
            .iter()
            .map(|item| (item.rule_id.as_str(), item.size))
            .collect();
        assert_eq!(seen, [("a", 10), ("a", 20), ("c", 5)]);
        assert!(items_to_clean(&[]).is_empty());
    }

    #[test]
    fn the_question_names_what_goes_and_warns_about_high_risk() {
        let found = [
            row("a", "Temp", true, Risk::Safe, &[("a1", 2048)]),
            row("b", "Old", false, Risk::Safe, &[("b1", 99)]),
        ];
        let (title, lines) = confirm_lines(&found);
        assert_eq!(title, format!("Remove {}?", human(2048)));
        assert!(lines[0].contains("Temp") && !lines[0].contains("Old"));
        assert!(!lines.iter().any(|line| line.contains("High risk")));

        let risky = [row("h", "Hibernation", true, Risk::High, &[("h1", 1)])];
        assert!(
            confirm_lines(&risky)
                .1
                .iter()
                .any(|l| l.contains("High risk is selected: Hibernation"))
        );
    }

    #[test]
    fn the_summary_counts_freed_bytes_and_what_was_left() {
        use crate::clean::{ItemOutcome, Refusal};
        let outcome = |status, freed| ItemOutcome {
            rule_id: "r".into(),
            path: PathBuf::from("p"),
            status,
            freed,
            files_removed: 0,
            failures: Vec::new(),
            failures_total: 0,
        };
        let report = CleanReport {
            outcomes: vec![
                outcome(Status::Cleaned, 1024),
                outcome(Status::AlreadyGone, 0),
                outcome(Status::Refused(Refusal::Protected), 0),
            ],
            ..CleanReport::default()
        };
        let text = summary(&report);
        assert!(text.starts_with(&format!("Freed {} from 2 items.", human(1024))));
        assert!(text.contains("1 could not be fully removed"));
        assert_eq!(summary(&CleanReport::default()), "Nothing to remove.");
        let none_went = CleanReport {
            outcomes: vec![outcome(Status::Refused(Refusal::Protected), 0)],
            ..CleanReport::default()
        };
        assert_eq!(
            summary(&none_went),
            "Nothing was removed: 1 item could not be."
        );
        let stopped = CleanReport {
            cancelled: true,
            ..CleanReport::default()
        };
        assert_eq!(
            summary(&stopped),
            "Stopped. Freed 0 B from 0 items; the rest was left as it was."
        );

        let name_of = |id: &str| format!("Rule {id}");
        assert_eq!(
            stuck_lines(&report, false, &name_of),
            ["Rule r: protected (1), for example p"]
        );
        assert!(stuck_lines(&CleanReport::default(), false, &name_of).is_empty());

        // Access denied reads differently once the person is already an administrator.
        let denied = CleanReport {
            outcomes: vec![outcome(Status::Failed(FailureKind::PermissionDenied), 0)],
            ..CleanReport::default()
        };
        assert!(stuck_lines(&denied, false, &name_of)[0].contains("needs administrator"));
        assert!(stuck_lines(&denied, true, &name_of)[0].contains("even as administrator"));
    }

    /// Measures this PC for real (read-only, may take a while); run with `--ignored --nocapture`.
    #[test]
    #[ignore = "scans the real disk"]
    fn the_real_scan_runs() {
        let started = std::time::Instant::now();
        let state = scan(&BTreeMap::new(), &AtomicBool::new(false));
        println!(
            "{:?} bytes in {:?}",
            cleanable_bytes(&state),
            started.elapsed()
        );
        if let CleanupState::Ready { found, .. } = &state {
            for item in found {
                println!("{:>10}  {}", human(item.size), item.name);
            }
        }
        assert!(matches!(state, CleanupState::Ready { .. }));
    }
}
