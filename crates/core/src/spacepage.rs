//! The Space page's state and words (`crate::space` measures, `crate::reserves` reads what
//! Windows keeps for itself): the folder looked at, the filters on the largest files, moving one
//! to the Recycle Bin, and the hibernation file and reserved storage switches.
//!
//! Moving around the map does not measure again: a measured folder keeps the [`space::Tree`] of
//! everything below it, the last few measured folders are kept too, and Back and Forward go
//! through the folders looked at, as in File Explorer.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::describe::human;
use crate::space::{self, BigFile, Entry, SpaceReport};

/// "Bigger than" choices for the largest files, in megabytes (0 is any size).
pub const SIZE_FILTERS: [(&str, u64); 4] = [
    ("Any size", 0),
    ("Bigger than 100 MB", 100),
    ("Bigger than 1 GB", 1024),
    ("Bigger than 10 GB", 10240),
];

/// How many of the biggest items the tree map shows, and how many files the list shows.
pub const MAP_ITEMS: usize = 40;

pub const FILES_SHOWN: usize = 20;

/// How many measured folders are kept besides the one shown, so going back needs no measuring.
pub const EARLIER: usize = 4;

/// How many folders Back remembers.
pub const HISTORY: usize = 100;

/// The folders looked at before and after the one shown, for Back and Forward.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}

impl History {
    /// Going from `from` to `to` (not by Back or Forward): `from` is where Back returns, and
    /// whatever Forward had is gone, as in File Explorer.
    pub fn visit(&mut self, from: Option<PathBuf>, to: &Path) {
        if let Some(from) = from.filter(|f| f != to) {
            self.back.push(from);
            if self.back.len() > HISTORY {
                self.back.remove(0);
            }
            self.forward.clear();
        }
    }

    /// Where Back (or `forward`) would go, without going.
    pub fn next(&self, forward: bool) -> Option<&PathBuf> {
        if forward {
            self.forward.last()
        } else {
            self.back.last()
        }
    }

    /// Goes back (or `forward`) from `here`.
    fn take(&mut self, forward: bool, here: Option<PathBuf>) -> Option<PathBuf> {
        if forward {
            self.forward(here)
        } else {
            self.back(here)
        }
    }

    /// Where Back goes from `here`, which Forward then returns to.
    pub fn back(&mut self, here: Option<PathBuf>) -> Option<PathBuf> {
        let to = self.back.pop()?;
        self.forward.extend(here);
        Some(to)
    }

    /// Where Forward goes from `here`, which Back then returns to.
    pub fn forward(&mut self, here: Option<PathBuf>) -> Option<PathBuf> {
        let to = self.forward.pop()?;
        self.back.extend(here);
        Some(to)
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct SpaceState {
    /// What is in the folder box.
    pub folder: String,
    pub running: bool,
    /// Set by Stop; the measuring ends early and shows what it had.
    pub cancel: Arc<AtomicBool>,
    pub report: Option<SpaceReport>,
    /// The folder shown, as a place in the report's tree (0 is the folder measured).
    pub at: usize,
    /// Folders measured before, newest first, for going back without measuring again.
    pub earlier: Vec<SpaceReport>,
    pub history: History,
    /// Back (`Some(false)`) or Forward (`Some(true)`) waiting for its folder to be measured: the
    /// history moves only once the measuring starts.
    pub stepping: Option<bool>,
    /// Why Analyze did not start, or why Show or Recycle failed.
    pub problem: Option<String>,
    /// Index into [`SIZE_FILTERS`], and whether to list only files not changed for a year.
    pub min_size: usize,
    pub only_old: bool,
    /// The file whose "Yes, move it" button is showing.
    pub asking: Option<PathBuf>,
    pub note: Option<String>,
    /// The drives, like `C:\`, for the buttons under the box.
    pub drives: Vec<String>,
    /// The space Windows keeps for itself; `None` until read.
    pub reserves: Option<Reserves>,
    pub reserves_loaded: bool,
    /// The switch being changed now, and what the last change did.
    pub switching: Option<(Reserve, bool)>,
    pub reserve_note: Option<Result<String, String>>,
}

/// One of the two things Windows keeps space for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reserve {
    Hibernation,
    ReservedStorage,
}

impl Reserve {
    pub fn name(self) -> &'static str {
        match self {
            Reserve::Hibernation => "hibernation",
            Reserve::ReservedStorage => "reserved storage",
        }
    }
}

/// What Windows said about both. Reserved storage is only asked as administrator (DISM refuses
/// otherwise), so it is `None` without the rights.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reserves {
    pub hibernation: Result<crate::reserves::Hibernation, String>,
    pub reserved: Option<Result<bool, String>>,
}

/// Asks Windows. A second or two; read-only.
pub fn read_reserves(elevated: bool) -> Reserves {
    let env = crate::scan::system_env;
    Reserves {
        hibernation: crate::reserves::hibernation(&env).map_err(|e| e.to_string()),
        reserved: elevated
            .then(|| crate::reserves::reserved_storage(&env).map_err(|e| e.to_string())),
    }
}

/// Whether `which` is on, as last read.
pub fn reserve_on(reserves: Option<&Reserves>, which: Reserve) -> Option<bool> {
    let reserves = reserves?;
    match which {
        Reserve::Hibernation => reserves.hibernation.as_ref().ok().map(|h| h.on),
        Reserve::ReservedStorage => reserves.reserved.as_ref()?.as_ref().ok().copied(),
    }
}

/// Switches one through FusionPC's allowlisted action and says what happened.
pub fn switch_reserve(which: Reserve, on: bool) -> Result<String, String> {
    use crate::process::CommandRunner;
    let env = crate::scan::system_env;
    let runner = crate::process::SystemRunner { env: &env };
    let program = crate::commands::resolve_system_program(crate::builtin::PROGRAM, &env)
        .map_err(|e| format!("{e:?}"))?;
    let action = match which {
        Reserve::Hibernation => "hibernate",
        Reserve::ReservedStorage => "reserved-storage",
    };
    let state = if on { "on" } else { "off" };
    let args = [action.to_string(), state.to_string()];
    let output = runner
        .run(&program, &args, std::time::Duration::from_secs(120))
        .map_err(|e| e.to_string())?;
    let mut name = which.name().to_string();
    name[..1].make_ascii_uppercase();
    if output.success() {
        Ok(format!("{name} is {state}."))
    } else {
        Err(format!("{name}: {}", output.last_line()))
    }
}

/// Where the page starts: the folder looked at last time if it is still there, else the person's
/// own folder, else the drive Windows is on.
pub fn start_folder(saved: Option<&str>) -> String {
    saved
        .filter(|folder| Path::new(folder).is_dir())
        .map(str::to_string)
        .or_else(home)
        .unwrap_or_else(|| {
            crate::disk::system_drive_root()
                .to_string_lossy()
                .into_owned()
        })
}

/// The person's own folder, like `C:\Users\you`.
pub fn home() -> Option<String> {
    std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).to_string_lossy().into_owned())
}

/// The drives to look at: the fixed ones, then USB sticks and memory cards. Quick, so the page
/// can ask again to notice one plugged in or taken out.
pub fn drives() -> Vec<String> {
    crate::optimize::drive_letters()
}

/// The folder typed in the box, without stray quotes or spaces, if it is one.
pub fn folder_from(typed: &str) -> Result<PathBuf, String> {
    let cleaned = typed.trim().trim_matches('"').trim();
    if cleaned.is_empty() {
        return Err("Type a folder or pick a drive to look at.".into());
    }
    let path = PathBuf::from(cleaned);
    if path.is_dir() {
        Ok(path)
    } else {
        Err(format!("There is no folder at {cleaned}."))
    }
}

/// The folder one level up from the one in the box, if there is one.
pub fn parent_of(typed: &str) -> Option<String> {
    Path::new(typed.trim().trim_matches('"'))
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_string_lossy().into_owned())
}

/// Gets ready to measure what is in the box: returns the folder and the stop flag to hand to
/// [`analyze`] in the background, or says on the page why it cannot start.
pub fn begin(state: &mut SpaceState) -> Option<(PathBuf, Arc<AtomicBool>)> {
    if state.running {
        return None;
    }
    state.note = None;
    state.asking = None;
    let stepping = state.stepping.take();
    match folder_from(&state.folder) {
        Ok(folder) => {
            let from = here(state);
            match stepping {
                Some(forward) => {
                    state.history.take(forward, from);
                }
                None => state.history.visit(from, &folder),
            }
            state.problem = None;
            state.folder = folder.to_string_lossy().into_owned();
            state.running = true;
            state.cancel = Arc::new(AtomicBool::new(false));
            Some((folder, state.cancel.clone()))
        }
        Err(why) => {
            state.problem = Some(why);
            None
        }
    }
}

/// Measures a folder. Slow on a big drive, so it runs in the background; nothing is changed.
pub fn analyze(folder: &Path, cancel: &AtomicBool) -> SpaceReport {
    space::analyze(folder, cancel, None)
}

/// The folder shown, if one was measured.
pub fn here(state: &SpaceState) -> Option<PathBuf> {
    let report = state.report.as_ref()?;
    Some(report.tree.path(&report.root, state.at))
}

/// Shows `report`, just measured, and keeps the one shown before for going back to it.
pub fn arrived(state: &mut SpaceState, report: SpaceReport) {
    state.earlier.retain(|r| r.root != report.root);
    if let Some(before) = state.report.take()
        && before.root != report.root
    {
        state.earlier.insert(0, before);
        state.earlier.truncate(EARLIER);
    }
    state.folder = report.root.to_string_lossy().into_owned();
    state.report = Some(report);
    state.at = 0;
}

/// Keeps `report`, measured in the background for a folder looked at inside another: its kinds
/// and largest files are shown under the map, which stays as it is, and the folder box is left
/// alone.
pub fn filled(state: &mut SpaceState, report: SpaceReport) {
    state.earlier.retain(|r| r.root != report.root);
    state.earlier.insert(0, report);
    state.earlier.truncate(EARLIER);
}

/// Shows `path` from what was measured, if it is there: the report measured at that folder
/// first (it has the kinds and the largest files), else any whose tree holds it. Returns
/// whether it was; if not, the box says `path` and it needs measuring.
fn show(state: &mut SpaceState, path: &Path) -> bool {
    state.note = None;
    state.asking = None;
    state.problem = None;
    state.folder = path.to_string_lossy().into_owned();
    if state.report.as_ref().is_some_and(|r| r.root == path) {
        state.at = 0;
        return true;
    }
    if let Some(i) = state.earlier.iter().position(|r| r.root == path) {
        let report = state.earlier.remove(i);
        arrived(state, report);
        return true;
    }
    if let Some(at) = state
        .report
        .as_ref()
        .and_then(|r| r.tree.find(&r.root, path))
    {
        state.at = at;
        return true;
    }
    let found = state
        .earlier
        .iter()
        .enumerate()
        .find_map(|(i, r)| r.tree.find(&r.root, path).map(|at| (i, at)));
    if let Some((i, at)) = found {
        let report = state.earlier.remove(i);
        arrived(state, report);
        state.at = at;
        state.folder = path.to_string_lossy().into_owned();
        return true;
    }
    false
}

/// Goes to `path` (a box on the map, Up, or a folder in the path above the map). Returns whether
/// it has to be measured first; Back then returns to the folder shown now.
pub fn go(state: &mut SpaceState, path: &Path) -> bool {
    if state.running {
        return false;
    }
    state.stepping = None;
    let from = here(state);
    let shown = show(state, path);
    if shown {
        state.history.visit(from, path);
    }
    !shown
}

/// Goes back (or `forward`) through the folders looked at. Returns whether the folder has to be
/// measured again, which happens only once it is no longer kept; the history then moves when
/// the measuring starts, so a folder that cannot be opened stays where Back finds it.
pub fn step(state: &mut SpaceState, forward: bool) -> bool {
    if state.running {
        return false;
    }
    let Some(to) = state.history.next(forward).cloned() else {
        return false;
    };
    let from = here(state);
    if show(state, &to) {
        state.history.take(forward, from);
        state.stepping = None;
        false
    } else {
        state.stepping = Some(forward);
        true
    }
}

/// The folder shown when it was not measured itself (it is inside one that was) and its kinds of
/// file and largest files are not known yet: they are measured in the background.
pub fn needs_details(state: &SpaceState) -> Option<PathBuf> {
    if state.at == 0 || state.running || details(state).is_some() {
        return None;
    }
    here(state)
}

/// The report whose kinds and largest files belong to the folder shown: the one shown when it
/// was measured there, else one measured there in the background.
pub fn details(state: &SpaceState) -> Option<&SpaceReport> {
    if state.at == 0 {
        return state.report.as_ref();
    }
    let here = here(state)?;
    state.earlier.iter().find(|r| r.root == here)
}

/// Each folder in `path`, from the drive down, with where it is: `C:\`, `Users`, `you`.
pub fn crumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let mut crumbs: Vec<(String, PathBuf)> = path
        .ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| {
            let label = p.file_name().map_or_else(
                || p.to_string_lossy().into_owned(),
                |n| n.to_string_lossy().into_owned(),
            );
            (label, p.to_path_buf())
        })
        .collect();
    crumbs.reverse();
    crumbs
}

pub fn stop(state: &SpaceState) {
    state.cancel.store(true, Ordering::Relaxed);
}

/// The largest files that pass the filters, biggest first.
pub fn shown_files(state: &SpaceState, now: SystemTime) -> Vec<&BigFile> {
    let Some(report) = details(state) else {
        return Vec::new();
    };
    let min_bytes = SIZE_FILTERS
        .get(state.min_size)
        .map_or(0, |(_, mb)| mb * 1024 * 1024);
    report
        .largest
        .iter()
        .filter(|f| f.size >= min_bytes && (!state.only_old || f.is_stale(now)))
        .take(FILES_SHOWN)
        .collect()
}

/// Opens the folder that holds `path` in Explorer.
pub fn show_in_explorer(path: &Path) -> Result<(), String> {
    let folder = path.parent().unwrap_or(path);
    fusionpc_win::shell_open(&folder.to_string_lossy(), "").map_err(|e| e.to_string())
}

/// Moves the file being asked about to the Recycle Bin and takes it off the list.
pub fn recycle(state: &mut SpaceState) {
    let Some(path) = state.asking.take() else {
        return;
    };
    match crate::audit::recycle(&path) {
        Ok(()) => {
            for report in state.report.iter_mut().chain(state.earlier.iter_mut()) {
                report.largest.retain(|f| f.path != path);
            }
            state.problem = None;
            state.note = Some(format!(
                "Moved {} to the Recycle Bin. Analyze again to update the sizes.",
                name_of(&path)
            ));
        }
        Err(why) => {
            state.problem = Some(format!("{} was not moved: {why}", name_of(&path)));
        }
    }
}

pub fn name_of(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy())
        .into_owned()
}

pub fn count(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", grouped(n), if n == 1 { one } else { many })
}

/// A number with a comma between each group of three digits, like 32,775.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The line under the folder's name: how much and how many files, for folder `at` of the tree.
pub fn summary(report: &SpaceReport, at: usize) -> String {
    let (total, files) = match report.tree.folders.get(at).filter(|_| at > 0) {
        Some(folder) => (folder.size, folder.files),
        None => (report.total, report.files),
    };
    let mut line = format!("{} in {}", human(total), count(files, "file", "files"));
    if report.cancelled {
        line.push_str(" (stopped early, so this is only part of it)");
    }
    line
}

/// The map's boxes for folder `at` of the tree: the biggest items that have any size.
pub fn map_items(report: &SpaceReport, at: usize) -> Vec<Entry> {
    if at == 0 {
        return report
            .entries
            .iter()
            .filter(|e| e.size > 0)
            .take(MAP_ITEMS)
            .cloned()
            .collect();
    }
    report
        .tree
        .entries(&report.root, at)
        .into_iter()
        .filter(|e| e.size > 0)
        .take(MAP_ITEMS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reserve_is_on_only_when_windows_said_so() {
        let read = Reserves {
            hibernation: Ok(crate::reserves::Hibernation {
                on: true,
                size: None,
            }),
            reserved: None,
        };
        assert_eq!(reserve_on(Some(&read), Reserve::Hibernation), Some(true));
        assert_eq!(reserve_on(Some(&read), Reserve::ReservedStorage), None);
        assert_eq!(reserve_on(None, Reserve::Hibernation), None);
        let read = Reserves {
            hibernation: Err("no".into()),
            reserved: Some(Ok(false)),
        };
        assert_eq!(reserve_on(Some(&read), Reserve::Hibernation), None);
        assert_eq!(
            reserve_on(Some(&read), Reserve::ReservedStorage),
            Some(false)
        );
    }

    fn big(path: &str, size: u64, modified: u64) -> BigFile {
        BigFile {
            path: PathBuf::from(path),
            size,
            modified,
        }
    }

    const MB: u64 = 1024 * 1024;

    #[test]
    fn the_filters_pick_the_files_listed() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000 * 86_400);
        let old = 100 * 86_400;
        let recent = 990 * 86_400;
        let state = SpaceState {
            report: Some(SpaceReport {
                largest: vec![
                    big(r"C:\a.iso", 2048 * MB, old),
                    big(r"C:\b.mp4", 500 * MB, recent),
                    big(r"C:\c.zip", 50 * MB, old),
                ],
                ..SpaceReport::default()
            }),
            ..SpaceState::default()
        };
        let names = |s: &SpaceState| -> Vec<String> {
            shown_files(s, now)
                .iter()
                .map(|f| name_of(&f.path))
                .collect()
        };
        assert_eq!(names(&state), ["a.iso", "b.mp4", "c.zip"]);
        let bigger = SpaceState {
            min_size: 1,
            ..state.clone()
        };
        assert_eq!(names(&bigger), ["a.iso", "b.mp4"]);
        let old_only = SpaceState {
            only_old: true,
            ..state.clone()
        };
        assert_eq!(names(&old_only), ["a.iso", "c.zip"]);
        let both = SpaceState {
            min_size: 2,
            only_old: true,
            ..state
        };
        assert_eq!(names(&both), ["a.iso"]);
    }

    #[test]
    fn a_typed_folder_is_tidied_and_checked() {
        let here = std::env::temp_dir();
        let typed = format!("  \"{}\" ", here.display());
        assert_eq!(folder_from(&typed), Ok(here.clone()));
        assert!(folder_from("   ").is_err());
        assert!(
            folder_from(&here.join("no-such-folder-fusionpc").to_string_lossy())
                .is_err_and(|why| why.starts_with("There is no folder at"))
        );
        assert_eq!(parent_of(r"C:\Users\you"), Some(r"C:\Users".to_string()));
        assert_eq!(parent_of(r"C:\"), None);
        assert_eq!(parent_of(""), None);
    }

    #[test]
    fn analyze_does_not_start_on_a_bad_folder_or_twice() {
        let mut state = SpaceState {
            folder: "   ".into(),
            ..SpaceState::default()
        };
        assert!(begin(&mut state).is_none());
        assert!(state.problem.is_some() && !state.running);
        state.folder = std::env::temp_dir().to_string_lossy().into_owned();
        assert!(begin(&mut state).is_some());
        assert!(state.running && state.problem.is_none());
        assert!(begin(&mut state).is_none(), "already measuring");
    }

    #[test]
    fn big_numbers_get_commas() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000), "1,000");
        assert_eq!(grouped(32_775), "32,775");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    #[test]
    fn the_summary_says_when_it_was_stopped() {
        let mut report = SpaceReport {
            total: 3 * 1024 * MB,
            files: 1,
            ..SpaceReport::default()
        };
        assert_eq!(summary(&report, 0), "3.0 GB in 1 file");
        report.cancelled = true;
        report.files = 2;
        assert!(summary(&report, 0).starts_with("3.0 GB in 2 files (stopped early"));
    }

    fn measure(folder: &Path) -> SpaceReport {
        analyze(folder, &AtomicBool::new(false))
    }

    #[test]
    fn going_into_a_folder_and_back_needs_no_measuring() {
        let dir = crate::testutil::TempDir::new();
        dir.write("a/b/c.bin", 100);
        dir.write("a/d.bin", 50);
        let root = dir.path().to_path_buf();
        let b = root.join("a").join("b");
        let mut state = SpaceState::default();
        arrived(&mut state, measure(&root));
        assert_eq!(here(&state), Some(root.clone()));
        assert!(!state.history.can_back());

        assert!(!go(&mut state, &b), "shown from the tree");
        assert_eq!(here(&state), Some(b.clone()));
        assert_eq!(state.folder, b.to_string_lossy());
        assert_eq!(needs_details(&state), Some(b.clone()));
        assert!(details(&state).is_none());
        let report = state.report.as_ref().expect("report");
        let names: Vec<String> = map_items(report, state.at)
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["c.bin"]);
        assert_eq!(summary(report, state.at), "100 B in 1 file");

        assert!(!step(&mut state, false), "back");
        assert_eq!(here(&state), Some(root.clone()));
        assert!(state.history.can_forward());
        assert!(!step(&mut state, true), "forward");
        assert_eq!(here(&state), Some(b.clone()));

        // Its own measuring arrives: the kinds and largest files are now that folder's, and the
        // map stays as it was.
        let map = |s: &SpaceState| -> Vec<(String, u64)> {
            map_items(s.report.as_ref().expect("report"), s.at)
                .into_iter()
                .map(|e| (e.name, e.size))
                .collect()
        };
        let map_before = map(&state);
        let typed = "typed while it measured".to_string();
        state.folder = typed.clone();
        filled(&mut state, measure(&b));
        assert_eq!(state.folder, typed, "the folder box is left alone");
        state.folder = b.to_string_lossy().into_owned();
        assert_eq!(here(&state), Some(b.clone()));
        assert_eq!(map(&state), map_before);
        assert_eq!(details(&state).map(|r| r.root.clone()), Some(b.clone()));
        assert!(needs_details(&state).is_none());

        // The folder above is in the one measured before, which was kept.
        assert!(!go(&mut state, &root.join("a")));
        assert_eq!(here(&state), Some(root.join("a")));
        assert!(!step(&mut state, false));
        assert_eq!(here(&state), Some(b));
        assert_eq!(state.at, 0, "back at the report measured there");
    }

    #[test]
    fn back_to_a_folder_no_longer_kept_measures_it_and_forward_still_returns() {
        let dir = crate::testutil::TempDir::new();
        let folders: Vec<PathBuf> = (0..=EARLIER + 1)
            .map(|i| {
                dir.write(&format!("f{i}/x.bin"), 10);
                dir.path().join(format!("f{i}"))
            })
            .collect();
        let mut state = SpaceState::default();
        for folder in &folders {
            state.folder = folder.to_string_lossy().into_owned();
            let (at, _) = begin(&mut state).expect("starts");
            state.running = false;
            arrived(&mut state, measure(&at));
        }
        let last = folders.last().expect("last").clone();
        for folder in folders.iter().rev().skip(1) {
            let kept = state.earlier.iter().any(|r| &r.root == folder);
            let measure_again = step(&mut state, false);
            assert_eq!(measure_again, !kept, "{}", folder.display());
            if measure_again {
                assert_eq!(state.stepping, Some(false));
                assert_eq!(state.folder, folder.to_string_lossy());
                let (at, _) = begin(&mut state).expect("starts");
                state.running = false;
                arrived(&mut state, measure(&at));
            }
            assert_eq!(here(&state).as_ref(), Some(folder));
        }
        assert!(!state.history.can_back());
        // Forward goes all the way back to where Back started.
        while state.history.can_forward() {
            if step(&mut state, true) {
                let (at, _) = begin(&mut state).expect("starts");
                state.running = false;
                arrived(&mut state, measure(&at));
            }
        }
        assert_eq!(here(&state), Some(last));
    }

    #[test]
    fn back_to_a_folder_that_cannot_be_opened_keeps_it_for_later() {
        let dir = crate::testutil::TempDir::new();
        dir.write("here/y.bin", 10);
        let (gone, there) = (dir.path().join("gone"), dir.path().join("here"));
        let mut state = SpaceState::default();
        state.history.visit(Some(gone.clone()), &there);
        arrived(&mut state, measure(&there));
        // `gone` was never made: a drive taken out looks the same.
        assert!(step(&mut state, false), "not kept, so measured");
        assert!(begin(&mut state).is_none(), "it is not there");
        assert!(state.problem.is_some());
        assert_eq!(state.stepping, None);
        assert_eq!(state.history.next(false), Some(&gone));
        assert!(!state.history.can_forward());
    }

    #[test]
    fn a_folder_not_measured_has_to_be_and_nothing_moves_while_measuring() {
        let dir = crate::testutil::TempDir::new();
        dir.write("a/x.bin", 10);
        let root = dir.path().to_path_buf();
        let mut state = SpaceState::default();
        arrived(&mut state, measure(&root.join("a")));
        assert!(go(&mut state, &root), "above what was measured");
        assert_eq!(state.folder, root.to_string_lossy());
        assert!(
            !state.history.can_back(),
            "Analyze records the step once it starts"
        );
        state.running = true;
        assert!(!go(&mut state, &root.join("a")));
        assert!(!step(&mut state, false));
    }

    #[test]
    fn opening_somewhere_new_forgets_forward() {
        let mut history = History::default();
        let (a, b, c) = (
            PathBuf::from(r"C:\a"),
            PathBuf::from(r"C:\b"),
            PathBuf::from(r"C:\c"),
        );
        history.visit(Some(a.clone()), &b);
        history.visit(Some(b.clone()), &b);
        assert_eq!(history.back(Some(b.clone())), Some(a.clone()));
        assert!(history.can_forward() && !history.can_back());
        history.visit(Some(a.clone()), &c);
        assert!(!history.can_forward());
        assert_eq!(history.back(Some(c)), Some(a));
        assert_eq!(history.back(None), None);
    }

    #[test]
    fn the_path_above_the_map_has_each_folder_from_the_drive_down() {
        let crumbs = crumbs(Path::new(r"C:\Users\you"));
        let labels: Vec<&str> = crumbs.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, [r"C:\", "Users", "you"]);
        assert_eq!(crumbs[1].1, PathBuf::from(r"C:\Users"));
    }
}
