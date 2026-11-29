//! The Space page's state and words (`crate::space` measures, `crate::reserves` reads what
//! Windows keeps for itself): the folder looked at, the filters on the largest files, moving one
//! to the Recycle Bin, and the hibernation file and reserved storage switches.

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

#[derive(Clone, Debug, Default)]
pub struct SpaceState {
    /// What is in the folder box.
    pub folder: String,
    pub running: bool,
    /// Set by Stop; the measuring ends early and shows what it had.
    pub cancel: Arc<AtomicBool>,
    pub report: Option<SpaceReport>,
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
    match folder_from(&state.folder) {
        Ok(folder) => {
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

pub fn stop(state: &SpaceState) {
    state.cancel.store(true, Ordering::Relaxed);
}

/// The largest files that pass the filters, biggest first.
pub fn shown_files(state: &SpaceState, now: SystemTime) -> Vec<&BigFile> {
    let Some(report) = &state.report else {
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
            if let Some(report) = state.report.as_mut() {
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

/// The line under the folder's name: how much and how many files.
pub fn summary(report: &SpaceReport) -> String {
    let mut line = format!(
        "{} in {}",
        human(report.total),
        count(report.files, "file", "files")
    );
    if report.cancelled {
        line.push_str(" (stopped early, so this is only part of it)");
    }
    line
}

/// The map's boxes: the biggest items that have any size.
pub fn map_items(report: &SpaceReport) -> Vec<&Entry> {
    report
        .entries
        .iter()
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
        assert_eq!(summary(&report), "3.0 GB in 1 file");
        report.cancelled = true;
        report.files = 2;
        assert!(summary(&report).starts_with("3.0 GB in 2 files (stopped early"));
    }
}
