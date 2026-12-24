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
    /// Cleaning it needs administrator rights (the catalog's `requires_elevation`).
    pub needs_admin: bool,
}

impl Found {
    /// Whether cleaning it can work with the rights FusionPC has (`elevated`).
    pub fn can_clean(&self, elevated: bool) -> bool {
        elevated || !self.needs_admin
    }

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
        needs_admin: rule.requires_elevation,
        // Every path the rule found: the row is what is selected. The scan marks each item as the
        // catalog's default, so keeping only those would leave a row the person selected against
        // its default with nothing to clean.
        paths: result
            .items
            .iter()
            .map(|item| (item.path.clone(), item.size))
            .collect(),
        handler: None,
    })
}

/// The Disk Cleanup handler a rule runs, when a command of it is `fusionpc disk-cleanup <handler>`.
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
    fusionpc_win::diskcleanup::space_used(name, &system_volume()).ok()
}

/// The drive the running Windows is on (`C:`), as Windows itself says, never as the environment
/// says: what FusionPC removes past permissions is found from it.
fn system_drive(windows: &Path) -> Option<String> {
    let text = windows.to_string_lossy();
    let drive = text.get(..2)?;
    drive.ends_with(':').then(|| drive.to_string())
}

/// The running Windows' drive as a volume for Disk Cleanup handlers: `C:\`.
pub fn system_volume() -> String {
    let drive = fusionpc_win::windows_folder()
        .and_then(|windows| system_drive(&windows))
        .unwrap_or_else(|| "C:".to_string());
    format!("{drive}\\")
}

/// The folder Windows keeps the earlier Windows in after an upgrade: `C:\Windows.old` on the
/// running Windows' drive.
pub fn previous_windows_folder() -> PathBuf {
    PathBuf::from(format!("{}Windows.old", system_volume()))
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

/// Why Windows.old at `folder` must not be removed by FusionPC itself, if it must not: it is not
/// `Windows.old` at the top of the system drive, it is a link (whose target could be anything), or
/// the running Windows is in it. `windows` is the running Windows' folder as Windows says.
fn windows_old_refusal(folder: &Path, is_link: bool, windows: Option<&Path>) -> Option<String> {
    let Some(windows) = windows else {
        return Some("Windows did not say which folder it runs from".to_string());
    };
    let Some(drive) = system_drive(windows) else {
        return Some(format!("{} is not on a drive", windows.display()));
    };
    let expected = PathBuf::from(format!("{drive}\\Windows.old"));
    let trimmed = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_string();
    let same = |a: &Path, b: &Path| trimmed(a).eq_ignore_ascii_case(&trimmed(b));
    if !same(folder, &expected) {
        return Some(format!(
            "{} is not the system drive's Windows.old",
            folder.display()
        ));
    }
    if is_link {
        return Some("Windows.old is a link, so FusionPC leaves it alone".to_string());
    }
    let running = trimmed(windows);
    let old = trimmed(folder);
    let inside = running.len() >= old.len()
        && running.is_char_boundary(old.len())
        && running[..old.len()].eq_ignore_ascii_case(&old)
        && (running.len() == old.len() || running[old.len()..].starts_with('\\'));
    if inside {
        return Some("Windows runs from that folder".to_string());
    }
    None
}

/// Removes Windows.old when Windows' own cleanup left it (it does not count every copy as a
/// previous installation it may remove). Its files are owned by TrustedInstaller, so the walk runs
/// with the backup and restore privileges ([`crate::delete::delete_path_past_permissions`]);
/// links inside, which point into the running Windows, are removed themselves and never followed.
/// Only ever this one folder, after the person confirmed the high-risk clean.
pub fn remove_previous_windows(cancel: &AtomicBool) -> Result<u64, String> {
    remove_windows_old_at(
        &previous_windows_folder(),
        fusionpc_win::windows_folder().as_deref(),
        cancel,
    )
}

/// [`remove_previous_windows`] for the folder at `folder`, with `windows` the running Windows'
/// folder: nothing there is nothing to do; a folder [`windows_old_refusal`] refuses is left as it is.
fn remove_windows_old_at(
    folder: &Path,
    windows: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<u64, String> {
    let meta = match std::fs::symlink_metadata(folder) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(format!("cannot look at Windows.old: {e}")),
    };
    if let Some(why) = windows_old_refusal(folder, is_link_or_reparse(&meta), windows) {
        return Err(why);
    }
    let out = crate::delete::delete_path_past_permissions(folder, cancel)
        .map_err(|e| format!("FusionPC could not remove Windows.old: {e}"))?;
    windows_old_removal_said(&out)
}

/// Whether `meta` is a link of any kind (symbolic link, junction or another reparse point), whose
/// target could be anywhere.
fn is_link_or_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const REPARSE_POINT: u32 = 0x400;
    meta.file_type().is_symlink() || meta.file_attributes() & REPARSE_POINT != 0
}

/// What came of removing Windows.old: the bytes freed when the folder is gone, or why not.
fn windows_old_removal_said(out: &crate::delete::TreeOutcome) -> Result<u64, String> {
    if out.root_removed {
        Ok(out.freed)
    } else if out.cancelled {
        Err("stopped before Windows.old was all removed".to_string())
    } else {
        Err(format!(
            "FusionPC removed {} files but {} items in Windows.old could not be removed",
            out.files_removed, out.failed_count
        ))
    }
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
                needs_admin: rule.requires_elevation,
            })
        })
        .collect()
}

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

/// Bytes in the selected rows.
pub fn selected_size(found: &[Found]) -> u64 {
    found
        .iter()
        .filter(|item| item.selected)
        .map(|item| item.size)
        .sum()
}

/// What a clean with these rights (`elevated`) would remove of the selection, without copying
/// the rows (the page asks every frame): [`selected_size`] of [`cleanable`].
pub fn cleanable_size(found: &[Found], elevated: bool) -> u64 {
    found
        .iter()
        .filter(|row| row.selected && row.can_clean(elevated))
        .map(|row| row.size)
        .sum()
}

/// Whether the scan found something a clean with these rights (`elevated`) could remove inside one
/// of `guarded` (the folders Controlled folder access guards, [`crate::files::controlled_folders`]):
/// only then can it stop a clean partway, so only then is it worth a word. Selected or not, so the
/// notice does not come and go, moving the page, as boxes change; a found folder counts when it
/// holds a guarded one, because the clean goes into it.
pub fn reaches_guarded(found: &[Found], elevated: bool, guarded: &[PathBuf]) -> bool {
    found
        .iter()
        .filter(|row| row.can_clean(elevated))
        .flat_map(|row| &row.paths)
        .any(|(path, _)| {
            crate::files::inside_any(path, guarded)
                || guarded
                    .iter()
                    .any(|folder| crate::files::inside_any(folder, std::slice::from_ref(path)))
        })
}

/// The rows as a clean with these rights (`elevated`) would take them: the selected ones that need
/// administrator rights are left out, so nothing is tried that can only fail.
pub fn cleanable(found: &[Found], elevated: bool) -> Vec<Found> {
    found
        .iter()
        .cloned()
        .map(|mut row| {
            row.selected &= row.can_clean(elevated);
            row
        })
        .collect()
}

/// The rows that need administrator rights FusionPC does not have, and their size, selected or
/// not: the page says so in a line that does not come and go as boxes change.
pub fn needing_admin(found: &[Found], elevated: bool) -> (usize, u64) {
    found
        .iter()
        .filter(|row| !row.can_clean(elevated))
        .fold((0, 0), |(n, size), row| (n + 1, size + row.size))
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
            // The tools' caches only: a medium-risk row (a project's build folders) is chosen by
            // hand after reading what it removes.
            Pick::Developer => {
                row.category == Category::Developer && matches!(row.risk, Risk::Safe | Risk::Low)
            }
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
) -> Vec<crate::execute::RunOutcome> {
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
}

/// What a run of Windows' own cleanup says, for the page: done, or why not.
fn handler_said(run: crate::execute::RunOutcome) -> (String, Result<(), String>) {
    let said = match run.status {
        crate::execute::RunStatus::Succeeded => Ok(()),
        // "fusionpc disk-cleanup … exited with 1: why" says only "why" on the page.
        crate::execute::RunStatus::Failed(why) => Err(match why.split_once(" exited with ") {
            Some((_, rest)) => rest
                .split_once(": ")
                .map_or(why.clone(), |(_, said)| said.to_string()),
            None => why,
        }),
        crate::execute::RunStatus::RestorePointFailed(why) => Err(why),
        // Stopped between steps: what ran before the stop is done (Windows' own cleanup may
        // already have removed Windows.old, or part of it).
        crate::execute::RunStatus::Cancelled if run.steps_run > 0 => {
            Err("stopped partway: Windows' own cleanup ran, FusionPC's removal did not".to_string())
        }
        crate::execute::RunStatus::Cancelled => Err("stopped before it started".to_string()),
        crate::execute::RunStatus::NotPlanned(why) => {
            Err(crate::describe::command_refusal_text(&why))
        }
    };
    (run.rule_id, said)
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
    let runs = run_handlers(&catalog, found, cancel);
    // Into the cleaning history, Windows' own cleanups included; a history that cannot be written
    // never fails the clean.
    if let Some(path) = crate::runlog::default_path() {
        let run = crate::runlog::from_report(&report, &runs, "app", SystemTime::now());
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
    let mut removed = Vec::new();
    for (id, said) in runs.into_iter().map(handler_said) {
        match said {
            Ok(()) => removed.push(
                found
                    .iter()
                    .find(|row| row.id == id)
                    .map_or((id.clone(), 0), |row| (row.name.clone(), row.size)),
            ),
            Err(why) => stuck.push(format!("{}: {why}", name_of(&id))),
        }
    }
    CleanNote {
        headline: headline(&report, &removed),
        stuck,
    }
}

/// The first line after a clean: what the files freed, then each place removed whole (Windows.old,
/// Windows' own caches) with the size it had. Those are not files the walk counted, so they are
/// named on their own, and only they are said when the walk had nothing to do.
fn headline(report: &CleanReport, removed: &[(String, u64)]) -> String {
    let whole = removed
        .iter()
        .map(|(name, size)| match size {
            0 => format!("Removed {name}."),
            size => format!("Removed {name} ({}).", human(*size)),
        })
        .collect::<Vec<_>>()
        .join(" ");
    let files = summary(report);
    if whole.is_empty() {
        files
    } else if files == "Nothing to remove." {
        whole
    } else {
        format!("{files} {whole}")
    }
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
                needs_admin: false,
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
                needs_admin: false,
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
    fn a_row_selected_against_its_default_cleans_what_it_found() {
        let catalog = catalog();
        let rule = catalog
            .rules
            .iter()
            .find(|rule| rule.id == "old-installers")
            .expect("old-installers is in the catalog");
        assert!(!rule.default_selected, "the case: off unless selected");
        // As the scan reports it: each item marked as the rule's default.
        let mut found_by_scan = result(&rule.id, 2_000, 1);
        found_by_scan.items[0].selected = rule.default_selected;
        let report = ScanReport {
            rules: vec![found_by_scan],
            ..ScanReport::default()
        };
        let mut choices = BTreeMap::new();
        choices.insert(rule.id.clone(), true);
        let found = found_from(&catalog, &report, &choices);
        let items = items_to_clean(&found);
        assert_eq!(items.len(), 1);
        assert_eq!(
            (items[0].rule_id.as_str(), items[0].size),
            ("old-installers", 2_000)
        );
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
        let mut dev = row("d", "Dev cache", true, Risk::Low, &[("d", 30)]);
        dev.category = Category::Developer;
        let mut builds = row("p", "Build folders", false, Risk::Medium, &[("p", 900)]);
        builds.category = Category::Developer;
        let mut state = ready(vec![browser, temp, dev, builds]);
        let selections = |state: &CleanupState| -> Vec<bool> {
            let CleanupState::Ready { found, .. } = state else {
                return Vec::new();
            };
            found.iter().map(|row| row.selected).collect()
        };
        apply_pick(&mut state, Pick::Browsers);
        assert_eq!(selections(&state), [true, false, false, false]);
        apply_pick(&mut state, Pick::Safe);
        assert_eq!(selections(&state), [false, true, false, false]);
        apply_pick(&mut state, Pick::Recommended);
        assert_eq!(selections(&state), [false, true, false, false]);
        apply_pick(&mut state, Pick::Developer);
        assert_eq!(selections(&state), [false, false, true, false]);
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

    #[test]
    fn windows_old_is_removed_in_two_steps_so_a_stop_can_come_between() {
        let catalog = catalog();
        let rule = catalog
            .rules
            .iter()
            .find(|r| r.id == "previous-windows")
            .expect("rule");
        let steps: Vec<Vec<&str>> = rule
            .targets
            .iter()
            .filter_map(|t| match t {
                crate::catalog::Target::Command { command, .. } => {
                    Some(command.iter().map(String::as_str).collect())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            steps,
            vec![
                vec!["fusionpc", "disk-cleanup", "Previous Installations"],
                vec!["fusionpc", "remove-windows-old"],
            ]
        );
        assert!(crate::builtin::allowed(&["remove-windows-old"]));
        assert!(!crate::builtin::allowed(&["remove-windows-old", "D:"]));
        assert_eq!(handler_of(rule), Some("Previous Installations"));
    }

    #[test]
    fn only_the_system_drives_own_windows_old_may_be_removed_past_permissions() {
        let windows = PathBuf::from(r"C:\Windows");
        let root = Some(windows.as_path());
        let old = PathBuf::from(r"C:\Windows.old");
        assert_eq!(windows_old_refusal(&old, false, root), None);
        // The drive comes from where Windows runs, not from the environment.
        let on_d = Some(Path::new(r"D:\Windows"));
        assert!(windows_old_refusal(&old, false, on_d).is_some());
        assert_eq!(
            windows_old_refusal(Path::new(r"D:\Windows.old"), false, on_d),
            None
        );
        // Windows running from inside it.
        let within = old.join("Windows");
        assert!(windows_old_refusal(&old, false, Some(&within)).is_some());
        let beside = PathBuf::from(r"C:\Windows.oldX\Windows");
        assert_eq!(windows_old_refusal(&old, false, Some(&beside)), None);
        // Spelled differently, still the same folder.
        let upper = PathBuf::from(old.to_string_lossy().to_uppercase() + "\\");
        assert_eq!(windows_old_refusal(&upper, false, root), None);
        assert!(windows_old_refusal(&old, true, root).is_some(), "a link");
        let other = old.with_file_name("Windows.old2");
        assert!(windows_old_refusal(&other, false, root).is_some());
        let inside = old.join("Windows");
        assert!(windows_old_refusal(&inside, false, root).is_some());
        assert!(
            windows_old_refusal(&old, false, None).is_some(),
            "no Windows folder known"
        );
        assert!(windows_old_refusal(&old, false, Some(&old)).is_some());
    }

    #[test]
    fn windows_own_cleanup_failing_says_why_without_the_command() {
        let run = |status| crate::execute::RunOutcome {
            rule_id: "previous-windows".into(),
            status,
            steps_run: 1,
        };
        let failed = crate::execute::RunStatus::Failed(
            "fusionpc disk-cleanup Previous Installations exited with 1: Windows' own cleanup did not remove it".into(),
        );
        assert_eq!(
            handler_said(run(failed)).1,
            Err("Windows' own cleanup did not remove it".to_string())
        );
        let timed_out = crate::execute::RunStatus::Failed("x did not finish in time".into());
        assert_eq!(
            handler_said(run(timed_out)).1,
            Err("x did not finish in time".to_string())
        );
        assert_eq!(
            handler_said(run(crate::execute::RunStatus::Succeeded)).1,
            Ok(())
        );
        // A stop between the two steps: Windows' step ran, so it did not stop "before it started".
        let partway = handler_said(run(crate::execute::RunStatus::Cancelled)).1;
        assert!(partway.is_err_and(|why| why.contains("Windows' own cleanup ran")));
        let before = crate::execute::RunOutcome {
            steps_run: 0,
            ..run(crate::execute::RunStatus::Cancelled)
        };
        assert_eq!(
            handler_said(before).1,
            Err("stopped before it started".to_string())
        );
    }

    #[test]
    fn without_administrator_rights_a_clean_leaves_out_what_needs_them() {
        let mut old = row(
            "old",
            "Previous Windows installation",
            true,
            Risk::High,
            &[],
        );
        old.size = 25_000;
        old.needs_admin = true;
        let mut idle = row("wu", "Windows Update cache", false, Risk::Low, &[]);
        idle.needs_admin = true;
        let mine = row(
            "tmp",
            "User temporary files",
            true,
            Risk::Safe,
            &[("a", 300)],
        );
        let rows = vec![old, idle, mine];

        assert_eq!(
            needing_admin(&rows, false),
            (2, 25_000 + rows[1].size),
            "selected or not, so the page's line does not come and go"
        );
        assert_eq!(selected_size(&cleanable(&rows, false)), 300);
        for elevated in [false, true] {
            assert_eq!(
                cleanable_size(&rows, elevated),
                selected_size(&cleanable(&rows, elevated))
            );
        }
        assert_eq!(needing_admin(&rows, true), (0, 0));
        assert_eq!(
            cleanable(&rows, true),
            rows,
            "as administrator nothing changes"
        );
    }

    #[test]
    fn only_a_clean_that_reaches_a_guarded_folder_is_one_controlled_folder_access_can_stop() {
        let guarded = [PathBuf::from(r"C:\Users\Ana\Desktop")];
        let temp = row(
            "temp",
            "Temp",
            true,
            Risk::Safe,
            &[(r"C:\Users\Ana\AppData\Local\Temp\a.tmp", 1)],
        );
        let mut desk = row(
            "desk",
            "Desktop shortcuts",
            false,
            Risk::Low,
            &[(r"C:\Users\Ana\Desktop\old.lnk", 1)],
        );
        assert!(!reaches_guarded(
            std::slice::from_ref(&temp),
            false,
            &guarded
        ));
        // Selected or not: the notice stays put while boxes change.
        assert!(reaches_guarded(
            &[temp.clone(), desk.clone()],
            false,
            &guarded
        ));
        desk.selected = true;
        assert!(reaches_guarded(
            &[temp.clone(), desk.clone()],
            false,
            &guarded
        ));
        desk.needs_admin = true;
        assert!(
            !reaches_guarded(&[temp.clone(), desk.clone()], false, &guarded),
            "left out without the rights"
        );
        assert!(reaches_guarded(&[temp.clone(), desk], true, &guarded));
        assert!(
            !reaches_guarded(std::slice::from_ref(&temp), true, &[]),
            "nothing guarded"
        );

        // A found folder that holds a guarded one: the clean goes into it.
        let users = row(
            "users",
            "Old profile",
            false,
            Risk::Low,
            &[(r"C:\Users\Ana", 1)],
        );
        assert!(reaches_guarded(&[users], false, &guarded));
        let sibling = row(
            "dl",
            "Downloads",
            false,
            Risk::Low,
            &[(r"C:\Users\Ana\Downloads", 1)],
        );
        assert!(!reaches_guarded(&[sibling], false, &guarded));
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
            needs_admin: false,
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

        // Places removed whole are named with their size, never as "Windows cleaned".
        let old = [("Previous Windows installation".to_string(), 10 << 20)];
        let both = headline(&report, &old);
        assert!(both.starts_with(&format!("Freed {} from 2 items.", human(1024))));
        assert!(both.ends_with(&format!(
            "Removed Previous Windows installation ({}).",
            human(10 << 20)
        )));
        assert!(!both.contains("Windows cleaned"));
        assert_eq!(
            headline(&CleanReport::default(), &old),
            format!(
                "Removed Previous Windows installation ({}).",
                human(10 << 20)
            )
        );
        assert_eq!(headline(&report, &[]), summary(&report));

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

    #[test]
    fn windows_old_is_only_ever_removed_from_its_own_place() {
        let dir = crate::testutil::TempDir::new();
        let cancel = AtomicBool::new(false);
        let windows = PathBuf::from(r"C:\Windows");
        // Nothing there: nothing to do, and no error.
        let folder = dir.path().join("Windows.old");
        assert_eq!(
            remove_windows_old_at(&folder, Some(&windows), &cancel),
            Ok(0)
        );
        // A Windows.old somewhere else is refused and left whole.
        let elsewhere = dir.write(r"Windows.old\Windows\notepad.exe", 10);
        let refused = remove_windows_old_at(&folder, Some(&windows), &cancel);
        assert!(
            refused
                .as_ref()
                .is_err_and(|why| why.contains("not the system drive's Windows.old")),
            "{refused:?}"
        );
        assert!(elsewhere.exists());
        // Without the running Windows' folder, nothing is removed.
        assert!(remove_windows_old_at(&folder, None, &cancel).is_err());
        assert!(elsewhere.exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_old_that_is_a_link_is_never_followed() {
        let dir = crate::testutil::TempDir::new();
        let target = dir.write(r"real\keep.txt", 10);
        let link = dir.path().join("Windows.old");
        crate::testutil::make_junction(&link, &dir.path().join("real"));
        // The junction is seen as a link, and the folder it points at is not.
        let meta = |p: &Path| std::fs::symlink_metadata(p).expect("metadata");
        assert!(is_link_or_reparse(&meta(&link)));
        assert!(!is_link_or_reparse(&meta(&dir.path().join("real"))));
        // A link in Windows.old's own place is refused for being a link.
        let said = windows_old_refusal(
            Path::new(r"C:\Windows.old"),
            true,
            Some(Path::new(r"C:\Windows")),
        );
        assert!(said.is_some_and(|why| why.contains("is a link")));
        // And one anywhere else is never followed into what it points at.
        let windows = dir.path().join("Windows");
        assert!(remove_windows_old_at(&link, Some(&windows), &AtomicBool::new(false)).is_err());
        assert!(target.exists(), "what the link points at stays");
    }

    #[test]
    fn the_removal_says_what_came_of_it() {
        use crate::delete::TreeOutcome;
        let done = TreeOutcome {
            freed: 4096,
            root_removed: true,
            ..TreeOutcome::default()
        };
        assert_eq!(windows_old_removal_said(&done), Ok(4096));
        let stopped = TreeOutcome {
            cancelled: true,
            ..TreeOutcome::default()
        };
        assert!(
            windows_old_removal_said(&stopped).is_err_and(|why| why.starts_with("stopped before"))
        );
        let stuck = TreeOutcome {
            files_removed: 7,
            failed_count: 2,
            ..TreeOutcome::default()
        };
        assert_eq!(
            windows_old_removal_said(&stuck),
            Err(
                "FusionPC removed 7 files but 2 items in Windows.old could not be removed"
                    .to_string()
            )
        );
    }
}
