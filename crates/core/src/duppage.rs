//! The Duplicates page's state and words (`crate::duplicates`, `crate::similar`, `crate::music` and
//! `crate::emptyfolders` do the finding): exact copies by their contents, pictures that look alike,
//! the same song in any format, and empty folders. One copy is kept in each group and the rest go to
//! the Recycle Bin after the one question; Windows, program folders and the person's exclusions are
//! never searched, and every file is checked again just before it is moved.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::dates::Date;
use crate::describe::human;
use crate::duplicates::{self, DuplicateReport, KeepRule, RemoveStatus};

/// "Ignore files smaller than" choices, in kilobytes.
pub const SIZES: [(&str, u64); 4] = [
    ("Ignore files under 100 KB", 100),
    ("Ignore files under 1 MB", 1024),
    ("Ignore files under 10 MB", 10 * 1024),
    ("Ignore files under 100 MB", 100 * 1024),
];

/// Which copy to keep in every group, as offered on the page.
pub const RULES: [(&str, KeepRule); 4] = [
    ("Keep the newest copy", KeepRule::Newest),
    ("Keep the oldest copy", KeepRule::Oldest),
    (
        "Keep the copy with the shortest path",
        KeepRule::ShortestPath,
    ),
    ("Keep the first copy listed", KeepRule::First),
];

/// How many groups the page lists; the rest wait for the next search.
pub const GROUPS_SHOWN: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Removing {
    Idle,
    Asking,
    Running,
}

#[derive(Clone, Debug)]
pub struct DupState {
    /// What is in the folder box, and the folders to search.
    pub typed: String,
    pub folders: Vec<PathBuf>,
    /// Indexes into [`SIZES`] and [`RULES`].
    pub min_size: usize,
    pub rule: usize,
    pub searching: bool,
    pub cancel: Arc<AtomicBool>,
    pub report: Option<DuplicateReport>,
    /// For each group, the index of the copy to keep.
    pub keep: Vec<usize>,
    pub removing: Removing,
    /// What the last removal did, or why a folder could not be added.
    pub note: Option<String>,
    pub problems: Vec<String>,
    /// What is looked for: 0 for exact copies, 1 for pictures that look alike.
    pub mode: usize,
    /// Index into [`pictures::ALIKE`] and [`pictures::SIZES`].
    pub alike: usize,
    pub picture_size: usize,
    pub similar: Option<crate::similar::SimilarReport>,
    /// For each group of similar pictures, the one to keep.
    pub similar_keep: Vec<usize>,
    /// The listed pictures' thumbnails as PNG, by path.
    pub thumbs: std::collections::HashMap<PathBuf, Vec<u8>>,
    /// Empty folders found, and whether each is selected.
    pub empty: Option<crate::emptyfolders::EmptyReport>,
    pub empty_selected: Vec<bool>,
    /// Songs stored more than once, and for each the copy to keep.
    pub songs: Option<crate::music::MusicReport>,
    pub song_keep: Vec<usize>,
}

/// What can be looked for.
pub const MODES: [&str; 4] = [
    "Exact copies",
    "Pictures that look alike",
    "The same song",
    "Empty folders",
];

/// The index of each choice in [`MODES`] after exact copies (0).
pub const PICTURES: usize = 1;

pub const SONGS: usize = 2;

pub const EMPTY: usize = 3;

impl Default for DupState {
    fn default() -> Self {
        DupState {
            typed: String::new(),
            folders: home().into_iter().collect(),
            min_size: 1,
            rule: 0,
            searching: false,
            cancel: Arc::default(),
            report: None,
            keep: Vec::new(),
            removing: Removing::Idle,
            note: None,
            problems: Vec::new(),
            mode: 0,
            alike: 1,
            picture_size: 1,
            similar: None,
            similar_keep: Vec::new(),
            thumbs: std::collections::HashMap::new(),
            empty: None,
            empty_selected: Vec::new(),
            songs: None,
            song_keep: Vec::new(),
        }
    }
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

pub fn add_folder(state: &mut DupState) {
    let cleaned = state.typed.trim().trim_matches('"').trim();
    let path = PathBuf::from(cleaned);
    state.problems.clear();
    if cleaned.is_empty() || !path.is_absolute() || !path.is_dir() {
        state.problems = vec![format!(
            r"There is no folder at {cleaned}. Type its full path, like C:\Users\you\Documents."
        )];
        return;
    }
    // A folder inside one already listed takes its place (the bigger one would search it again
    // and more); one that holds listed folders takes theirs. Windows paths ignore case.
    state
        .folders
        .retain(|listed| !within(&path, listed) && !within(listed, &path));
    state.folders.push(path);
    state.typed.clear();
}

/// Whether `path` is `folder` or below it, ignoring case as Windows does.
fn within(path: &Path, folder: &Path) -> bool {
    let parts = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    parts(path).starts_with(&parts(folder))
}

/// The folders never searched: Windows, the program folders, and the person's exclusions.
pub fn off_limits() -> Vec<PathBuf> {
    // `begin` refuses to search when the list cannot be read, so it is known to be fine here.
    let mut folders = crate::exclusions::read_saved().unwrap_or_default();
    for variable in [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ] {
        if let Some(value) = std::env::var_os(variable) {
            folders.push(PathBuf::from(value));
        }
    }
    folders
}

/// Gets ready to search: returns the folders, smallest size and stop flag to hand to [`find`] in
/// the background, or `None` when there is nothing to search or a search is running.
pub fn begin(state: &mut DupState) -> Option<(Vec<PathBuf>, u64, Arc<AtomicBool>)> {
    if state.searching || state.folders.is_empty() || state.removing == Removing::Running {
        return None;
    }
    if crate::exclusions::read_saved().is_err() {
        state.problems = vec![crate::junk::PAUSED.to_string()];
        return None;
    }
    state.searching = true;
    state.removing = Removing::Idle;
    state.note = None;
    state.problems.clear();
    state.cancel = Arc::new(AtomicBool::new(false));
    let min_kb = if state.mode == PICTURES {
        pictures::SIZES
            .get(state.picture_size)
            .map_or(50, |(_, kb)| *kb)
    } else {
        SIZES.get(state.min_size).map_or(1024, |(_, kb)| *kb)
    };
    Some((state.folders.clone(), min_kb * 1024, state.cancel.clone()))
}

/// Reads every candidate file; slow on big folders, so it runs in the background. Read-only.
pub fn find(folders: &[PathBuf], min_size: u64, cancel: &AtomicBool) -> DuplicateReport {
    let off = off_limits();
    duplicates::find(
        folders,
        &duplicates::Options {
            min_size,
            off_limits: &off,
        },
        cancel,
        None,
    )
}

pub fn stop(state: &DupState) {
    state.cancel.store(true, Ordering::Relaxed);
}

pub fn modified(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Picks the copy to keep in every group by the chosen rule.
pub fn apply_rule(state: &mut DupState, modified: &dyn Fn(&Path) -> Option<std::time::SystemTime>) {
    let rule = RULES.get(state.rule).map_or(KeepRule::Newest, |(_, r)| *r);
    state.keep = state
        .report
        .as_ref()
        .map(|report| {
            report
                .groups
                .iter()
                .map(|g| duplicates::choose(&g.files, rule, &[], modified))
                .collect()
        })
        .unwrap_or_default();
}

pub fn found(state: &mut DupState, report: DuplicateReport) {
    state.searching = false;
    state.report = Some(report);
    apply_rule(state, &modified);
}

pub fn set_rule(state: &mut DupState, rule: usize) {
    state.rule = rule;
    state.removing = Removing::Idle;
    apply_rule(state, &modified);
}

/// For each group, the copy kept and the extra copies to move.
pub fn plan(state: &DupState) -> Vec<(PathBuf, Vec<PathBuf>)> {
    let Some(report) = &state.report else {
        return Vec::new();
    };
    report
        .groups
        .iter()
        .zip(&state.keep)
        .filter_map(|(group, keep)| {
            let kept = group.files.get(*keep)?.clone();
            let extras = group
                .files
                .iter()
                .enumerate()
                .filter(|(i, _)| i != keep)
                .map(|(_, f)| f.clone())
                .collect();
            Some((kept, extras))
        })
        .collect()
}

/// What moving the extra copies did: how many moved, and a line for each that did not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub moved: usize,
    pub not_moved: Vec<String>,
}

/// Moves the extra copies to the Recycle Bin, each checked again against the copy kept.
pub fn remove(plan: &[(PathBuf, Vec<PathBuf>)]) -> Outcome {
    let recycle = |p: &Path| crate::audit::recycle(p);
    let mut outcome = Outcome {
        moved: 0,
        not_moved: Vec::new(),
    };
    for (keep, extras) in plan {
        for (path, status) in duplicates::remove(keep, extras, &recycle) {
            match status {
                RemoveStatus::Removed => outcome.moved += 1,
                RemoveStatus::Refused(why) | RemoveStatus::Failed(why) => {
                    outcome.not_moved.push(format!("{}: {why}", path.display()))
                }
            }
        }
    }
    outcome
}

/// Shows what moving did; the list is cleared so the next search shows what is left.
pub fn removed(state: &mut DupState, outcome: Outcome) {
    state.removing = Removing::Idle;
    state.report = None;
    state.keep.clear();
    state.similar = None;
    state.similar_keep.clear();
    state.thumbs.clear();
    state.empty = None;
    state.empty_selected.clear();
    state.songs = None;
    state.song_keep.clear();
    state.note = Some(format!(
        "Moved {} to the Recycle Bin. Search again to see what is left.",
        count(outcome.moved as u64, "file", "files")
    ));
    state.problems = outcome.not_moved;
}

pub fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub fn extra_copies(report: &DuplicateReport) -> u64 {
    report
        .groups
        .iter()
        .map(|g| g.files.len().saturating_sub(1) as u64)
        .sum()
}

pub fn summary(state: &DupState) -> String {
    if state.mode == SONGS {
        return match (&state.songs, state.searching) {
            (_, true) => "Reading the music files' tags. Large libraries take a while.".into(),
            (Some(report), false) => songs::subtitle(report),
            (None, false) => "The same song stored more than once, in any format, found by artist, title and length.".into(),
        };
    }
    if state.mode == EMPTY {
        return match (&state.empty, state.searching) {
            (_, true) => "Looking for empty folders…".into(),
            (Some(report), false) => empties::subtitle(report),
            (None, false) => "Folders with nothing at all in them. They go to the Recycle Bin after you look at the list.".into(),
        };
    }
    if state.mode == PICTURES && !state.searching {
        if let Some(report) = &state.similar {
            return pictures::subtitle(report);
        }
        return "Resized or re-saved copies of the same photo, found by how they look. You see them side by side before anything is removed.".into();
    }
    if state.mode == PICTURES {
        return "Looking at every picture. This opens each one, so large collections take a while."
            .into();
    }
    match &state.report {
        _ if state.searching => {
            "Comparing files. Every possible copy is read, so big folders take a while.".into()
        }
        Some(report) if !report.groups.is_empty() => format!(
            "{} could be freed: {} in {}.",
            human(report.wasted()),
            count(extra_copies(report), "extra copy", "extra copies"),
            count(report.groups.len() as u64, "group", "groups")
        ),
        Some(report) => format!(
            "No copies found among {}.",
            count(report.files_checked, "file", "files")
        ),
        None => "Files stored more than once, found by their contents. Extra copies go to the Recycle Bin, so you can get them back.".into(),
    }
}

/// A copy's place below the searched folder it was found in, so the part that differs between
/// copies is what shows, and that folder, named in the line under it. A copy outside every
/// searched folder (it cannot be, but just in case) shows its full path.
pub fn place(file: &Path, folders: &[PathBuf]) -> (String, String) {
    for folder in folders {
        if let Ok(inside) = file.strip_prefix(folder)
            && !inside.as_os_str().is_empty()
        {
            return (
                inside.to_string_lossy().into_owned(),
                folder.to_string_lossy().into_owned(),
            );
        }
    }
    (file.to_string_lossy().into_owned(), String::new())
}

pub fn detail_line(file: &Path, folders: &[PathBuf]) -> String {
    let (_, within) = place(file, folders);
    let changed = modified(file).map(|t| format!("Changed {}", Date::local(t)));
    match (changed, within.is_empty()) {
        (Some(changed), false) => format!("{changed} \u{b7} in {within}"),
        (Some(changed), true) => changed,
        (None, false) => format!("In {within}"),
        (None, true) => String::new(),
    }
}

/// Pictures that look alike.
pub mod pictures {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    use super::{DupState, Outcome};
    use crate::describe::human;
    use crate::similar::{self, Picture, SimilarReport};

    /// How alike pictures must be: how many of the fingerprint's 64 bits may differ.
    pub const ALIKE: [(&str, u32); 3] = [("Very alike", 2), ("Alike", 5), ("Loosely alike", 10)];

    /// "Ignore pictures smaller than" choices, in kilobytes: shared and resized photos are often a
    /// few hundred, so these start lower than for exact copies; icons stay out.
    pub const SIZES: [(&str, u64); 4] = [
        ("Ignore pictures under 10 KB", 10),
        ("Ignore pictures under 50 KB", 50),
        ("Ignore pictures under 200 KB", 200),
        ("Ignore pictures under 1 MB", 1024),
    ];

    /// How many groups get thumbnails and are listed.
    pub const GROUPS_SHOWN: usize = 40;

    /// The thumbnails' longest side, and the size of a picture's card.
    pub const THUMB: u32 = 150;

    /// What a search found: the report, and a thumbnail (PNG) for each listed picture.
    pub type Found = (SimilarReport, Vec<(PathBuf, Vec<u8>)>);

    /// Looks at every picture under the folders and makes thumbnails of the ones in listed groups.
    /// Slow on a big collection (every picture is opened); read-only.
    pub fn find(
        folders: &[PathBuf],
        min_size: u64,
        alike: usize,
        off_limits: &[PathBuf],
        cancel: &AtomicBool,
    ) -> Found {
        let report = similar::find(
            folders,
            &similar::Options {
                min_size,
                max_distance: ALIKE.get(alike).map_or(5, |(_, d)| *d),
                off_limits,
            },
            cancel,
            None,
        );
        let thumbs = report
            .groups
            .iter()
            .take(GROUPS_SHOWN)
            .flat_map(|g| g.pictures.iter())
            .filter_map(|p| Some((p.path.clone(), similar::thumbnail_png(&p.path, THUMB)?)))
            .collect();
        (report, thumbs)
    }

    pub fn found(state: &mut DupState, (report, thumbs): Found) {
        state.searching = false;
        state.similar_keep = vec![0; report.groups.len()];
        state.thumbs = thumbs.into_iter().collect();
        state.similar = Some(report);
    }

    /// For each group, the picture kept and the others to move.
    pub fn plan(state: &DupState) -> Vec<(Picture, Vec<Picture>)> {
        let Some(report) = &state.similar else {
            return Vec::new();
        };
        report
            .groups
            .iter()
            .zip(&state.similar_keep)
            .filter_map(|(group, keep)| {
                let kept = group.pictures.get(*keep)?.clone();
                let others = group
                    .pictures
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| i != keep)
                    .map(|(_, p)| p.clone())
                    .collect();
                Some((kept, others))
            })
            .collect()
    }

    pub fn remove(plan: &[(Picture, Vec<Picture>)]) -> Outcome {
        let recycle = |p: &Path| crate::audit::recycle(p);
        let mut outcome = Outcome {
            moved: 0,
            not_moved: Vec::new(),
        };
        for (keep, others) in plan {
            for (path, status) in similar::remove(keep, others, &recycle) {
                match status {
                    crate::duplicates::RemoveStatus::Removed => outcome.moved += 1,
                    crate::duplicates::RemoveStatus::Refused(why)
                    | crate::duplicates::RemoveStatus::Failed(why) => {
                        outcome.not_moved.push(format!("{}: {why}", path.display()))
                    }
                }
            }
        }
        outcome
    }

    pub fn count(n: u64, one: &str, many: &str) -> String {
        format!("{n} {}", if n == 1 { one } else { many })
    }

    pub fn others(report: &SimilarReport) -> u64 {
        report
            .groups
            .iter()
            .map(|g| g.pictures.len().saturating_sub(1) as u64)
            .sum()
    }

    /// What removing the other pictures takes away, for the question.
    pub fn what_goes(report: &SimilarReport) -> String {
        count(others(report), "picture", "pictures")
    }

    pub fn subtitle(report: &SimilarReport) -> String {
        if report.groups.is_empty() {
            return format!(
                "No pictures look alike among {}.",
                count(report.pictures_checked, "picture", "pictures")
            );
        }
        format!(
            "{} could be freed: {} like another, in {}.",
            human(report.wasted()),
            count(others(report), "picture that looks", "pictures that look"),
            count(report.groups.len() as u64, "group", "groups")
        )
    }

    #[cfg(test)]
    mod tests {
        use crate::similar::SimilarGroup;

        use super::*;

        fn picture(name: &str, width: u32, size: u64) -> Picture {
            Picture {
                path: PathBuf::from(format!(r"C:\Photos\{name}")),
                size,
                width,
                height: width * 3 / 4,
                modified: 0,
            }
        }

        fn report() -> SimilarReport {
            SimilarReport {
                groups: vec![SimilarGroup {
                    pictures: vec![
                        picture("big.jpg", 4000, 5_000_000),
                        picture("small.jpg", 1000, 400_000),
                        picture("copy.jpg", 4000, 4_800_000),
                    ],
                }],
                pictures_checked: 10,
                ..SimilarReport::default()
            }
        }

        #[test]
        fn the_biggest_is_kept_unless_another_is_picked() {
            let mut state = DupState::default();
            found(&mut state, (report(), vec![]));
            let plan = plan(&state);
            assert_eq!(plan[0].0.path, PathBuf::from(r"C:\Photos\big.jpg"));
            assert_eq!(plan[0].1.len(), 2);
            state.similar_keep[0] = 2;
            let plan = super::plan(&state);
            assert_eq!(plan[0].0.path, PathBuf::from(r"C:\Photos\copy.jpg"));
            assert!(plan[0].1.iter().all(|p| p.path != plan[0].0.path));
        }

        #[test]
        fn the_subtitle_counts_pictures_and_groups() {
            assert_eq!(
                subtitle(&report()),
                "5.0 MB could be freed: 2 pictures that look like another, in 1 group."
                    .replace("5.0 MB", &human(5_200_000))
            );
            assert!(subtitle(&SimilarReport::default()).starts_with("No pictures look alike"));
        }
    }
}

/// The same song stored more than once.
pub mod songs {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    use super::{DupState, Outcome, place};
    use crate::describe::human;
    use crate::duplicates::RemoveStatus;
    use crate::music::{self, MusicReport, Song};

    /// Two versions whose lengths differ by more than this are different songs (a live take, a
    /// radio edit).
    pub const SECONDS_APART: u32 = 3;

    /// How many groups the page lists.
    pub const SHOWN: usize = 60;

    /// Reads the tags of every music file under the folders. Slow on a big library; read-only.
    pub fn find(folders: &[PathBuf], off_limits: &[PathBuf], cancel: &AtomicBool) -> MusicReport {
        music::find(
            folders,
            &music::Options {
                seconds_apart: SECONDS_APART,
                off_limits,
            },
            cancel,
            None,
        )
    }

    pub fn found(state: &mut DupState, report: MusicReport) {
        state.searching = false;
        state.song_keep = vec![0; report.groups.len()];
        state.songs = Some(report);
    }

    /// For each group, the song kept and the others to move.
    pub fn plan(state: &DupState) -> Vec<(Song, Vec<Song>)> {
        let Some(report) = &state.songs else {
            return Vec::new();
        };
        report
            .groups
            .iter()
            .zip(&state.song_keep)
            .filter_map(|(group, keep)| {
                let kept = group.songs.get(*keep)?.clone();
                let others = group
                    .songs
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| i != keep)
                    .map(|(_, s)| s.clone())
                    .collect();
                Some((kept, others))
            })
            .collect()
    }

    pub fn remove(plan: &[(Song, Vec<Song>)]) -> Outcome {
        let recycle = |p: &Path| crate::audit::recycle(p);
        let mut outcome = Outcome {
            moved: 0,
            not_moved: Vec::new(),
        };
        for (keep, others) in plan {
            for (path, status) in music::remove(keep, others, &recycle) {
                match status {
                    RemoveStatus::Removed => outcome.moved += 1,
                    RemoveStatus::Refused(why) | RemoveStatus::Failed(why) => {
                        outcome.not_moved.push(format!("{}: {why}", path.display()))
                    }
                }
            }
        }
        outcome
    }

    pub fn count(n: u64, one: &str, many: &str) -> String {
        format!("{n} {}", if n == 1 { one } else { many })
    }

    /// What removing the extra copies takes away, for the question.
    pub fn what_goes(report: &MusicReport) -> String {
        count(others(report), "file", "files")
    }

    pub fn others(report: &MusicReport) -> u64 {
        report
            .groups
            .iter()
            .map(|g| g.songs.len().saturating_sub(1) as u64)
            .sum()
    }

    pub fn subtitle(report: &MusicReport) -> String {
        if report.groups.is_empty() {
            return format!(
                "No song is stored twice among {}.",
                count(report.songs_checked, "music file", "music files")
            );
        }
        format!(
            "{} could be freed: {} of {} you already have.",
            human(report.wasted()),
            count(others(report), "extra copy", "extra copies"),
            count(report.groups.len() as u64, "song", "songs")
        )
    }

    /// `3:45`.
    pub fn length(seconds: u32) -> String {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }

    /// The line under a copy: its format, quality, size, and where it is.
    pub fn detail(song: &Song, folders: &[PathBuf]) -> String {
        let format = song
            .path
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        let mut parts: Vec<String> = Vec::new();
        if !format.is_empty() {
            parts.push(format);
        }
        if song.kbps > 0 {
            parts.push(format!("{} kbps", song.kbps));
        }
        parts.push(human(song.size));
        let (_, within) = place(&song.path, folders);
        if !within.is_empty() {
            parts.push(format!("in {within}"));
        }
        parts.join(" \u{b7} ")
    }

    #[cfg(test)]
    mod tests {
        use crate::music::SongGroup;

        use super::*;

        fn song(name: &str, kbps: u32, size: u64) -> Song {
            Song {
                path: PathBuf::from(format!(r"C:\Music\{name}")),
                size,
                artist: "Band".into(),
                title: "Tune".into(),
                album: String::new(),
                seconds: 225,
                kbps,
                modified: 0,
            }
        }

        fn report() -> MusicReport {
            MusicReport {
                groups: vec![SongGroup {
                    songs: vec![
                        song("tune.flac", 900, 30_000_000),
                        song("tune.mp3", 128, 3_600_000),
                    ],
                }],
                songs_checked: 8,
                ..MusicReport::default()
            }
        }

        #[test]
        fn the_best_copy_is_kept_unless_another_is_picked() {
            let mut state = DupState::default();
            found(&mut state, report());
            assert_eq!(plan(&state)[0].0.path, PathBuf::from(r"C:\Music\tune.flac"));
            state.song_keep[0] = 1;
            let plan = plan(&state);
            assert_eq!(plan[0].0.path, PathBuf::from(r"C:\Music\tune.mp3"));
            assert_eq!(plan[0].1.len(), 1);
        }

        #[test]
        fn a_copy_says_its_format_quality_and_size() {
            let folders = [PathBuf::from(r"C:\Music")];
            assert_eq!(
                detail(&song("tune.mp3", 128, 3_600_000), &folders),
                format!(
                    "MP3 \u{b7} 128 kbps \u{b7} {} \u{b7} in C:\\Music",
                    human(3_600_000)
                )
            );
            assert_eq!(length(225), "3:45");
            assert_eq!(length(59), "0:59");
        }

        #[test]
        fn the_subtitle_counts_extra_copies_and_songs() {
            assert!(subtitle(&report()).contains("1 extra copy of 1 song you already have."));
            assert!(subtitle(&MusicReport::default()).starts_with("No song is stored twice"));
        }
    }
}

/// Empty folders.
pub mod empties {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    use super::{DupState, Outcome};
    use crate::emptyfolders::{self, EmptyReport};

    /// How many folders the page lists.
    pub const SHOWN: usize = 300;

    /// Looks under the folders. Quick unless the folders are huge; read-only. Besides what every search
    /// leaves alone, `AppData` is never looked in: programs keep folders there that are empty until
    /// they need them, and expect them to stay.
    pub fn find(folders: &[PathBuf], off_limits: &[PathBuf], cancel: &AtomicBool) -> EmptyReport {
        let mut off_limits = off_limits.to_vec();
        off_limits.extend(emptyfolders::app_data_folders(&crate::scan::system_env));
        emptyfolders::find(
            folders,
            &emptyfolders::Options {
                off_limits: &off_limits,
            },
            cancel,
        )
    }

    /// Takes in what was found, every folder selected.
    pub fn found(state: &mut DupState, report: EmptyReport) {
        state.searching = false;
        state.empty_selected = vec![true; report.folders.len()];
        state.empty = Some(report);
    }

    pub fn selected(state: &DupState) -> Vec<PathBuf> {
        state
            .empty
            .iter()
            .flat_map(|r| r.folders.iter())
            .zip(&state.empty_selected)
            .filter(|(_, on)| **on)
            .map(|(f, _)| f.clone())
            .collect()
    }

    /// Moves the folders to the Recycle Bin, each checked again to be still empty.
    pub fn remove(folders: &[PathBuf]) -> Outcome {
        let recycle = |p: &std::path::Path| crate::audit::recycle(p);
        let mut outcome = Outcome {
            moved: 0,
            not_moved: Vec::new(),
        };
        for (path, status) in emptyfolders::remove(folders, &recycle) {
            match status {
                crate::duplicates::RemoveStatus::Removed => outcome.moved += 1,
                crate::duplicates::RemoveStatus::Refused(why)
                | crate::duplicates::RemoveStatus::Failed(why) => {
                    outcome.not_moved.push(format!("{}: {why}", path.display()))
                }
            }
        }
        outcome
    }

    pub fn count(n: usize, one: &str, many: &str) -> String {
        format!("{n} {}", if n == 1 { one } else { many })
    }

    pub fn subtitle(report: &EmptyReport) -> String {
        if report.folders_checked == 0 {
            return "Nothing was searched: those folders are ones FusionPC leaves alone (Windows, program folders, AppData or your exclusions).".into();
        }
        if report.folders.is_empty() {
            format!(
                "No empty folders among {}.",
                count(report.folders_checked as usize, "folder", "folders")
            )
        } else {
            format!(
                "{} with nothing in {}. They take no space, but tidy them away if you like.",
                count(report.folders.len(), "empty folder", "empty folders"),
                if report.folders.len() == 1 {
                    "it"
                } else {
                    "them"
                }
            )
        }
    }

    /// What removing the selected folders takes away, for the question.
    pub fn what_goes(state: &DupState) -> String {
        count(selected(state).len(), "folder", "folders")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn every_folder_starts_selected_and_only_selected_ones_are_removed() {
            let mut state = DupState::default();
            found(
                &mut state,
                EmptyReport {
                    folders: vec![PathBuf::from(r"C:\a"), PathBuf::from(r"C:\b")],
                    folders_checked: 9,
                    ..EmptyReport::default()
                },
            );
            assert_eq!(selected(&state).len(), 2);
            state.empty_selected[0] = false;
            assert_eq!(selected(&state), [PathBuf::from(r"C:\b")]);
        }

        #[test]
        fn the_subtitle_says_how_many() {
            let one = EmptyReport {
                folders: vec![PathBuf::from(r"C:\a")],
                folders_checked: 5,
                ..EmptyReport::default()
            };
            assert!(subtitle(&EmptyReport::default()).starts_with("Nothing was searched"));
            assert!(subtitle(&one).starts_with("1 empty folder with nothing in it."));
            let none = EmptyReport {
                folders_checked: 3,
                ..EmptyReport::default()
            };
            assert_eq!(subtitle(&none), "No empty folders among 3 folders.");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use crate::duplicates::DuplicateGroup;

    use super::*;

    fn report() -> DuplicateReport {
        DuplicateReport {
            groups: vec![
                DuplicateGroup {
                    size: 100,
                    files: vec![PathBuf::from(r"C:\a\x.iso"), PathBuf::from(r"C:\b\c\x.iso")],
                },
                DuplicateGroup {
                    size: 10,
                    files: vec![
                        PathBuf::from(r"C:\long\path\y.jpg"),
                        PathBuf::from(r"C:\y.jpg"),
                        PathBuf::from(r"C:\z\y.jpg"),
                    ],
                },
            ],
            files_checked: 9,
            ..DuplicateReport::default()
        }
    }

    #[test]
    fn the_rule_picks_one_copy_per_group_and_the_plan_moves_the_rest() {
        let mut state = DupState {
            folders: vec![],
            report: Some(report()),
            rule: 2,
            ..DupState::default()
        };
        apply_rule(&mut state, &|_| None);
        assert_eq!(state.keep, [0, 1], "shortest path");
        let plan = plan(&state);
        assert_eq!(plan[1].0, PathBuf::from(r"C:\y.jpg"));
        assert_eq!(plan[1].1.len(), 2);
        assert!(plan.iter().all(|(keep, extras)| !extras.contains(keep)));

        // Newest: the copy in C:\z was changed last.
        state.rule = 0;
        let newer = |p: &Path| {
            let secs = if p.starts_with(r"C:\z") || p.starts_with(r"C:\b") {
                2_000
            } else {
                1_000
            };
            Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
        };
        apply_rule(&mut state, &newer);
        assert_eq!(state.keep, [1, 2]);
    }

    #[test]
    fn a_copy_shows_where_it_is_below_the_searched_folder() {
        let folders = [PathBuf::from(r"C:\Users\you"), PathBuf::from(r"D:\")];
        assert_eq!(
            place(Path::new(r"C:\Users\you\Photos\x.jpg"), &folders),
            (r"Photos\x.jpg".to_string(), r"C:\Users\you".to_string())
        );
        assert_eq!(place(Path::new(r"D:\x.jpg"), &folders).0, "x.jpg");
        assert_eq!(
            place(Path::new(r"E:\x.jpg"), &folders),
            (r"E:\x.jpg".to_string(), String::new())
        );
    }

    #[test]
    fn the_subtitle_counts_extra_copies_and_groups() {
        let mut state = DupState {
            report: Some(report()),
            ..DupState::default()
        };
        assert_eq!(
            summary(&state),
            "120 B could be freed: 3 extra copies in 2 groups."
        );
        state.report = Some(DuplicateReport {
            files_checked: 1,
            ..DuplicateReport::default()
        });
        assert_eq!(summary(&state), "No copies found among 1 file.");
    }

    #[test]
    fn a_search_needs_a_folder_and_only_runs_once() {
        let mut state = DupState {
            folders: vec![],
            ..DupState::default()
        };
        assert!(begin(&mut state).is_none());
        state.folders.push(std::env::temp_dir());
        let (folders, min, _) = begin(&mut state).expect("starts");
        assert_eq!((folders.len(), min), (1, 1024 * 1024));
        assert!(begin(&mut state).is_none(), "already searching");
    }

    #[test]
    fn only_real_folders_are_added_once() {
        let mut state = DupState {
            folders: vec![],
            ..DupState::default()
        };
        state.typed = "not a folder".into();
        add_folder(&mut state);
        assert!(state.folders.is_empty() && !state.problems.is_empty());
        let here = std::env::temp_dir();
        for _ in 0..2 {
            state.typed = format!("\"{}\"", here.display());
            add_folder(&mut state);
        }
        assert_eq!(state.folders, [here]);
        assert!(state.problems.is_empty() && state.typed.is_empty());
    }

    // Windows only: a path typed in capitals names the same folder there.
    #[cfg(windows)]
    #[test]
    fn a_folder_inside_a_listed_one_takes_its_place_and_the_other_way_round() {
        let dir = crate::testutil::TempDir::new();
        let inner = dir.path().join("inner");
        std::fs::create_dir_all(&inner).expect("folder");
        let mut state = DupState {
            folders: vec![dir.path().to_path_buf()],
            ..DupState::default()
        };
        // Typed in capitals: Windows paths ignore case.
        state.typed = inner.to_string_lossy().to_uppercase();
        add_folder(&mut state);
        assert_eq!(state.folders.len(), 1);
        assert!(within(&state.folders[0], &inner), "{:?}", state.folders);
        state.typed = dir.path().to_string_lossy().into_owned();
        add_folder(&mut state);
        assert_eq!(state.folders, [dir.path().to_path_buf()]);
        // A name that only starts the same is another folder.
        assert!(!within(Path::new(r"C:\Users\a2"), Path::new(r"C:\Users\a")));
    }

    #[test]
    fn after_removing_the_list_is_cleared_and_problems_are_shown() {
        let mut state = DupState {
            report: Some(report()),
            removing: Removing::Running,
            ..DupState::default()
        };
        removed(
            &mut state,
            Outcome {
                moved: 2,
                not_moved: vec![r"C:\z\y.jpg: its contents changed since the search".into()],
            },
        );
        assert!(state.report.is_none() && state.removing == Removing::Idle);
        assert_eq!(
            state.note.as_deref(),
            Some("Moved 2 files to the Recycle Bin. Search again to see what is left.")
        );
        assert_eq!(state.problems.len(), 1);
    }
}
