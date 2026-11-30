//! Duplicate finder: files with identical contents.
//!
//! [`find`] is read-only. It groups files by size, then by a hash of the first 64 KiB, then by a
//! hash of the whole file, so only files that could really match are read in full. Links and
//! cloud-only placeholders are skipped, and so is anything inside a folder the caller marks off
//! limits (Windows itself, program folders, the person's exclusions).
//!
//! [`remove`] never deletes by itself: it sends files to the Recycle Bin through a function the
//! caller provides, and only after checking again that the file to keep still exists and that
//! every file to remove is still a plain file with exactly the same contents. At least one copy
//! always remains.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use rayon::prelude::*;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::paths::{components_for_compare, is_cloud_placeholder, is_link};

const PARTIAL_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DuplicateGroup {
    /// Size of each file.
    pub size: u64,
    /// Two or more files with identical contents, sorted by path.
    pub files: Vec<PathBuf>,
}

impl DuplicateGroup {
    /// Bytes that deleting all but one copy would free.
    pub fn wasted(&self) -> u64 {
        self.size
            .saturating_mul(self.files.len().saturating_sub(1) as u64)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DuplicateReport {
    /// Largest waste first.
    pub groups: Vec<DuplicateGroup>,
    /// Files that were looked at (at least `min_size` bytes).
    pub files_checked: u64,
    pub unreadable: u64,
    pub cancelled: bool,
}

impl DuplicateReport {
    pub fn wasted(&self) -> u64 {
        self.groups.iter().map(DuplicateGroup::wasted).sum()
    }
}

pub struct Options<'a> {
    /// Files smaller than this are ignored (tiny files are rarely worth the trouble).
    pub min_size: u64,
    /// Folders that are never searched, compared by path component, ignoring case.
    pub off_limits: &'a [PathBuf],
}

/// What the search is doing, for a progress display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Listing { files: u64 },
    Comparing { done: usize, total: usize },
}

fn is_inside(path: &Path, off_limits: &[Vec<String>]) -> bool {
    let components = components_for_compare(&path.to_string_lossy());
    off_limits
        .iter()
        .any(|bad| !bad.is_empty() && components.starts_with(bad))
}

fn hash_file(path: &Path, limit: Option<usize>) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut left = limit.unwrap_or(usize::MAX);
    while left > 0 {
        let want = buffer.len().min(left);
        let read = file.read(&mut buffer[..want])?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        left -= read;
    }
    Ok(hasher.finalize().into())
}

/// Searches `roots` for duplicates.
pub fn find(
    roots: &[PathBuf],
    opts: &Options<'_>,
    cancel: &AtomicBool,
    progress: Option<&(dyn Fn(Stage) + Sync)>,
) -> DuplicateReport {
    let mut report = DuplicateReport::default();
    let off_limits: Vec<Vec<String>> = opts
        .off_limits
        .iter()
        .map(|p| components_for_compare(&p.to_string_lossy()))
        .collect();

    // 1. List files by size.
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    // Each folder to read, with whether it is in a program's folder (see `paths::holds_program`).
    let mut stack: Vec<(PathBuf, bool)> = roots
        .iter()
        .filter_map(|r| crate::paths::search_root(r))
        .filter(|r| !is_inside(r, &off_limits))
        .map(|r| {
            let in_program = crate::paths::in_program_folder(&r);
            (r, in_program)
        })
        .collect();
    let mut listed = 0u64;
    while let Some((dir, in_program)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            return report;
        }
        let Ok(read) = fs::read_dir(&dir) else {
            report.unreadable += 1;
            continue;
        };
        let items: Vec<PathBuf> = read.flatten().map(|item| item.path()).collect();
        let in_program = in_program || crate::paths::holds_program(&items);
        for path in items {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_link(&meta) || is_inside(&path, &off_limits) {
                continue;
            }
            if meta.is_dir() {
                // A tool's folder (a repository store, downloaded packages, a build cache).
                if !crate::paths::is_tool_folder(&path) {
                    stack.push((path, in_program));
                }
            } else if meta.is_file()
                && meta.len() >= opts.min_size.max(1)
                && !is_cloud_placeholder(&meta)
                // What a program loads, kept anywhere (a portable app in D:\Tools): two
                // programs may ship the same file, and each needs its own.
                && !(in_program && crate::paths::is_program_part(&path))
            {
                by_size.entry(meta.len()).or_default().push(path);
                listed += 1;
                if listed.is_multiple_of(500)
                    && let Some(progress) = progress
                {
                    progress(Stage::Listing { files: listed });
                }
            }
        }
    }
    report.files_checked = listed;

    // 2. Only sizes shared by two or more files can hold duplicates.
    let candidates: Vec<(u64, Vec<PathBuf>)> = by_size
        .into_iter()
        .filter(|(_, files)| files.len() > 1)
        .collect();
    let total = candidates.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let unreadable = std::sync::atomic::AtomicU64::new(0);

    let mut groups: Vec<DuplicateGroup> = candidates
        .par_iter()
        .flat_map(|(size, files)| {
            if cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let found = compare_same_size(*size, files, &unreadable);
            let now = done.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(progress) = progress {
                progress(Stage::Comparing { done: now, total });
            }
            found
        })
        .collect();

    report.unreadable += unreadable.load(Ordering::Relaxed);
    report.cancelled = cancel.load(Ordering::Relaxed);
    groups.sort_by(|a, b| {
        b.wasted()
            .cmp(&a.wasted())
            .then_with(|| a.files.cmp(&b.files))
    });
    report.groups = groups;
    report
}

/// Splits files of one size into groups with identical contents.
fn compare_same_size(
    size: u64,
    files: &[PathBuf],
    unreadable: &std::sync::atomic::AtomicU64,
) -> Vec<DuplicateGroup> {
    let partial_limit = usize::try_from(size).map_or(PARTIAL_BYTES, |s| s.min(PARTIAL_BYTES));
    let mut by_partial: HashMap<[u8; 32], Vec<&PathBuf>> = HashMap::new();
    for path in files {
        match hash_file(path, Some(partial_limit)) {
            Ok(hash) => by_partial.entry(hash).or_default().push(path),
            Err(_) => {
                unreadable.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    let mut groups = Vec::new();
    for same_start in by_partial.into_values().filter(|g| g.len() > 1) {
        let mut by_full: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
        if usize::try_from(size).is_ok_and(|s| s <= PARTIAL_BYTES) {
            // The partial hash already covered the whole file.
            by_full.insert([0; 32], same_start.into_iter().cloned().collect());
        } else {
            for path in same_start {
                match hash_file(path, None) {
                    Ok(hash) => by_full.entry(hash).or_default().push(path.clone()),
                    Err(_) => {
                        unreadable.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
        for mut same in by_full.into_values().filter(|g| g.len() > 1) {
            same.sort();
            groups.push(DuplicateGroup { size, files: same });
        }
    }
    groups
}

/// Which copy of a group to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepRule {
    /// The first one listed.
    First,
    /// The one changed most recently.
    Newest,
    /// The one changed longest ago.
    Oldest,
    /// The one with the shortest path (usually the one closest to the top of a folder tree).
    ShortestPath,
}

/// The index of the copy to keep in `files`. A copy inside one of the `prefer` folders is chosen
/// over copies elsewhere (when several are, the rule picks among them); ties go to the one listed
/// first. `modified` says when a file was last changed (unknown counts as oldest).
pub fn choose(
    files: &[PathBuf],
    rule: KeepRule,
    prefer: &[PathBuf],
    modified: &dyn Fn(&Path) -> Option<SystemTime>,
) -> usize {
    let preferred: Vec<Vec<String>> = prefer
        .iter()
        .map(|p| components_for_compare(&p.to_string_lossy()))
        .filter(|c| !c.is_empty())
        .collect();
    let inside = |f: &PathBuf| {
        let c = components_for_compare(&f.to_string_lossy());
        preferred.iter().any(|p| c.starts_with(p))
    };
    let mut pool: Vec<usize> = (0..files.len()).filter(|i| inside(&files[*i])).collect();
    if pool.is_empty() {
        pool = (0..files.len()).collect();
    }
    let key = |i: &usize| -> (i128, usize) {
        let time = |f: &Path| {
            modified(f)
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map_or(-1, |d| i128::from(d.as_secs()))
        };
        let primary = match rule {
            KeepRule::First => 0,
            KeepRule::Newest => -time(&files[*i]),
            KeepRule::Oldest => time(&files[*i]),
            KeepRule::ShortestPath => files[*i].to_string_lossy().chars().count() as i128,
        };
        (primary, *i)
    };
    pool.into_iter().min_by_key(key).unwrap_or(0)
}

/// One CSV field: quoted when it holds a comma, quote or line break, with quotes doubled. A field
/// that begins with `=`, `+`, `-` or `@` gets a leading apostrophe so a spreadsheet shows it as
/// text and never runs it as a formula.
pub fn csv_field(text: &str) -> String {
    let safe: String = if text.starts_with(['=', '+', '-', '@']) {
        format!("'{text}")
    } else {
        text.to_string()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

/// One CSV line from fields.
pub fn csv_line(fields: &[String]) -> String {
    let mut line = fields
        .iter()
        .map(|f| csv_field(f))
        .collect::<Vec<_>>()
        .join(",");
    line.push_str("\r\n");
    line
}

/// The groups as a CSV file: one row per file, saying which is kept. `kept` holds, for each group,
/// the index of the file to keep.
pub fn csv(groups: &[DuplicateGroup], kept: &[usize]) -> String {
    let mut out = csv_line(&["group", "action", "size_bytes", "path"].map(String::from));
    for (index, group) in groups.iter().enumerate() {
        let keep = kept.get(index).copied().unwrap_or(0);
        for (file_index, file) in group.files.iter().enumerate() {
            out.push_str(&csv_line(&[
                (index + 1).to_string(),
                if file_index == keep { "keep" } else { "extra" }.to_string(),
                group.size.to_string(),
                file.to_string_lossy().into_owned(),
            ]));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum RemoveStatus {
    Removed,
    /// Not touched, and why.
    Refused(String),
    Failed(String),
}

/// Sends `remove` to the Recycle Bin, keeping `keep`. Each file is checked again first.
pub fn remove(
    keep: &Path,
    remove: &[PathBuf],
    recycle: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<(PathBuf, RemoveStatus)> {
    let refuse_all = |why: &str| -> Vec<(PathBuf, RemoveStatus)> {
        remove
            .iter()
            .map(|p| (p.clone(), RemoveStatus::Refused(why.to_string())))
            .collect()
    };
    let keep_ok = fs::symlink_metadata(keep).is_ok_and(|m| m.is_file() && !is_link(&m));
    if !keep_ok {
        return refuse_all("the copy to keep is missing or is not a plain file");
    }
    let Ok(keep_hash) = hash_file(keep, None) else {
        return refuse_all("the copy to keep cannot be read");
    };
    let keep_key = components_for_compare(&keep.to_string_lossy());
    remove
        .iter()
        .map(|path| {
            let status = (|| {
                if components_for_compare(&path.to_string_lossy()) == keep_key {
                    return RemoveStatus::Refused("that is the copy being kept".to_string());
                }
                let Ok(meta) = fs::symlink_metadata(path) else {
                    return RemoveStatus::Refused("the file is already gone".to_string());
                };
                if !meta.is_file() || is_link(&meta) || is_cloud_placeholder(&meta) {
                    return RemoveStatus::Refused("not a plain local file".to_string());
                }
                if crate::paths::inside_program(path) {
                    return RemoveStatus::Refused("a program in that folder needs it".to_string());
                }
                match hash_file(path, None) {
                    Ok(hash) if hash == keep_hash => {}
                    Ok(_) => {
                        return RemoveStatus::Refused(
                            "its contents changed since the search".to_string(),
                        );
                    }
                    Err(e) => return RemoveStatus::Failed(e.to_string()),
                }
                match recycle(path) {
                    Ok(()) => RemoveStatus::Removed,
                    Err(e) => RemoveStatus::Failed(e.to_string()),
                }
            })();
            (path.clone(), status)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use std::cell::RefCell;

    fn search(dir: &TempDir, min_size: u64, off_limits: &[PathBuf]) -> DuplicateReport {
        find(
            &[dir.path().to_path_buf()],
            &Options {
                min_size,
                off_limits,
            },
            &AtomicBool::new(false),
            None,
        )
    }

    fn write_bytes(dir: &TempDir, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, bytes).expect("write");
        path
    }

    #[test]
    fn files_programs_keep_in_the_profile_are_never_offered() {
        // As on 2026-11-24: a search of the whole profile found Slack's, Obsidian's and VS
        // Code's identical icudtl.dat and offered all but one, which broke Slack and Obsidian.
        let home = TempDir::new();
        let env = |name: &str| match name {
            "USERPROFILE" => Some(home.path().to_string_lossy().into_owned()),
            "LOCALAPPDATA" => Some(
                home.path()
                    .join(r"AppData\Local")
                    .to_string_lossy()
                    .into_owned(),
            ),
            _ => None,
        };
        let icu = b"the same ICU data in every Electron program";
        write_bytes(&home, r"AppData\Local\slack\app-4\icudtl.dat", icu);
        write_bytes(&home, r"AppData\Local\Programs\Obsidian\icudtl.dat", icu);
        write_bytes(&home, r".cargo\registry\a.rs", icu);
        write_bytes(&home, r"code\site\node_modules\x\a.js", icu);
        write_bytes(&home, r"code\app\target\debug\a.exe", icu);
        write_bytes(
            &home,
            r"code\app\target\CACHEDIR.TAG",
            b"Signature: 8a477f597d28d172789f06886806bc55",
        );
        // The person's own copies are still found.
        let mine = write_bytes(&home, r"Documents\report.pdf", b"the person's own file");
        let copy = write_bytes(&home, r"Downloads\report.pdf", b"the person's own file");
        let report = search(&home, 1, &crate::paths::never_searched(&env));
        assert_eq!(report.groups.len(), 1, "{:?}", report.groups);
        assert_eq!(report.groups[0].files, vec![mine, copy]);
    }

    #[test]
    fn what_portable_programs_load_is_never_offered_but_duplicate_installers_are() {
        let dir = TempDir::new();
        for app in ["Tools/EditorA", "Tools/EditorB"] {
            write_bytes(&dir, &format!("{app}/editor.exe"), b"the same program");
            write_bytes(&dir, &format!("{app}/ffmpeg.dll"), b"the same library");
            write_bytes(&dir, &format!("{app}/icudtl.dat"), b"the same ICU data");
            write_bytes(&dir, &format!("{app}/resources/app.asar"), b"the same app");
            // The person's own file kept beside a program is still theirs.
            write_bytes(&dir, &format!("{app}/notes.txt"), b"the same notes");
        }
        let one = write_bytes(&dir, "Downloads/setup.exe", b"the same installer");
        let two = write_bytes(&dir, "Downloads/setup (1).exe", b"the same installer");
        let report = search(&dir, 1, &[]);
        let groups: Vec<Vec<String>> = report
            .groups
            .iter()
            .map(|g| {
                g.files
                    .iter()
                    .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
                    .collect()
            })
            .collect();
        assert_eq!(groups.len(), 2, "{groups:?}");
        assert!(
            report
                .groups
                .iter()
                .any(|g| g.files == vec![two.clone(), one.clone()]
                    || g.files == vec![one.clone(), two.clone()])
        );
        assert!(
            groups
                .iter()
                .any(|g| g == &vec!["notes.txt".to_string(), "notes.txt".to_string()])
        );
    }

    #[test]
    fn a_programs_file_is_refused_at_removal_even_from_an_old_list() {
        let dir = TempDir::new();
        let keep = write_bytes(&dir, "A/icudtl.dat", b"the same ICU data");
        let theirs = write_bytes(&dir, "B/icudtl.dat", b"the same ICU data");
        write_bytes(&dir, "B/slack.exe", b"a program");
        write_bytes(&dir, "B/ffmpeg.dll", b"its library");
        let deep = write_bytes(&dir, "B/resources/app.dat", b"the same ICU data");
        let removed = RefCell::new(Vec::new());
        let recycle = |p: &Path| {
            removed.borrow_mut().push(p.to_path_buf());
            Ok(())
        };
        let said = remove(&keep, &[theirs, deep], &recycle);
        assert!(removed.borrow().is_empty(), "{said:?}");
        assert!(
            said.iter()
                .all(|(_, s)| matches!(s, RemoveStatus::Refused(why) if why.contains("program")))
        );
    }

    #[test]
    fn a_search_started_inside_a_program_or_a_tool_folder_offers_none_of_its_files() {
        let dir = TempDir::new();
        write_bytes(&dir, "App/app.exe", b"a program");
        write_bytes(&dir, "App/ffmpeg.dll", b"its library");
        write_bytes(&dir, "App/resources/a/icudtl.dat", b"the same data");
        write_bytes(&dir, "App/resources/b/icudtl.dat", b"the same data");
        write_bytes(&dir, "site/node_modules/pkg/a.js", b"the same script");
        write_bytes(&dir, "site/node_modules/pkg/lib/a.js", b"the same script");
        for root in [
            "App/resources",
            "site/node_modules/pkg",
            "site/node_modules",
        ] {
            let report = find(
                &[dir.path().join(root)],
                &Options {
                    min_size: 1,
                    off_limits: &[],
                },
                &AtomicBool::new(false),
                None,
            );
            assert!(report.groups.is_empty(), "{root}: {:?}", report.groups);
        }
        // A relative folder is compared as the absolute one it names.
        let here = crate::paths::search_root(Path::new(".")).expect("not a tool folder");
        assert!(here.is_absolute());
    }

    #[test]
    fn identical_files_are_grouped_and_different_ones_are_not() {
        let dir = TempDir::new();
        write_bytes(&dir, "a/one.bin", b"same content");
        write_bytes(&dir, "b/two.bin", b"same content");
        write_bytes(&dir, "c/three.bin", b"same content");
        write_bytes(&dir, "d/other.bin", b"differ content"); // same length is not required
        write_bytes(&dir, "e/alike.bin", b"same_content"); // same length, different bytes
        let report = search(&dir, 1, &[]);
        assert_eq!(report.groups.len(), 1, "{:?}", report.groups);
        assert_eq!(report.groups[0].files.len(), 3);
        assert_eq!(report.groups[0].wasted(), 24);
        assert_eq!(report.wasted(), 24);
    }

    #[test]
    fn files_with_the_same_start_but_different_ends_are_told_apart() {
        let dir = TempDir::new();
        let mut a = vec![7u8; PARTIAL_BYTES + 500];
        let mut b = a.clone();
        a[PARTIAL_BYTES + 100] = 1;
        b[PARTIAL_BYTES + 100] = 2;
        write_bytes(&dir, "a.bin", &a);
        write_bytes(&dir, "b.bin", &b);
        write_bytes(&dir, "c.bin", &a);
        let report = search(&dir, 1, &[]);
        assert_eq!(report.groups.len(), 1);
        let names: Vec<_> = report.groups[0]
            .files
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names, ["a.bin", "c.bin"]);
    }

    #[test]
    fn small_files_and_off_limits_folders_are_skipped() {
        let dir = TempDir::new();
        write_bytes(&dir, "a/x.bin", b"12345678901234567890");
        write_bytes(&dir, "b/x.bin", b"12345678901234567890");
        write_bytes(&dir, "tiny/1", b"ab");
        write_bytes(&dir, "tiny/2", b"ab");
        write_bytes(&dir, "private/x.bin", b"12345678901234567890");
        let report = search(&dir, 10, &[dir.path().join("private")]);
        assert_eq!(report.groups.len(), 1);
        assert_eq!(
            report.groups[0].files.len(),
            2,
            "private is off limits, tiny is too small"
        );
        let all = search(&dir, 1, &[]);
        assert_eq!(all.groups.len(), 2, "with no limits the small pair counts");
    }

    #[test]
    fn groups_come_largest_waste_first() {
        let dir = TempDir::new();
        write_bytes(&dir, "s1", &[1u8; 100]);
        write_bytes(&dir, "s2", &[1u8; 100]);
        write_bytes(&dir, "b1", &[2u8; 9000]);
        write_bytes(&dir, "b2", &[2u8; 9000]);
        let report = search(&dir, 1, &[]);
        assert_eq!(report.groups[0].size, 9000);
    }

    #[test]
    fn cancelling_returns_what_it_has_and_says_so() {
        let dir = TempDir::new();
        write_bytes(&dir, "a", b"xx");
        write_bytes(&dir, "b", b"xx");
        let report = find(
            &[dir.path().to_path_buf()],
            &Options {
                min_size: 1,
                off_limits: &[],
            },
            &AtomicBool::new(true),
            None,
        );
        assert!(report.cancelled);
        assert!(report.groups.is_empty());
    }

    #[test]
    fn removal_checks_contents_again_and_keeps_one_copy() {
        let dir = TempDir::new();
        let keep = write_bytes(&dir, "keep.bin", b"payload");
        let same = write_bytes(&dir, "same.bin", b"payload");
        let changed = write_bytes(&dir, "changed.bin", b"payloaX");
        let removed = RefCell::new(Vec::new());
        let recycle = |p: &Path| {
            removed.borrow_mut().push(p.to_path_buf());
            Ok(())
        };
        let results = remove(
            &keep,
            &[same.clone(), changed.clone(), keep.clone()],
            &recycle,
        );
        assert_eq!(results[0].1, RemoveStatus::Removed);
        assert!(
            matches!(results[1].1, RemoveStatus::Refused(_)),
            "contents differ"
        );
        assert!(
            matches!(results[2].1, RemoveStatus::Refused(_)),
            "never the kept copy"
        );
        assert_eq!(*removed.borrow(), [same]);
    }

    #[test]
    fn nothing_is_removed_if_the_copy_to_keep_is_gone() {
        let dir = TempDir::new();
        let other = write_bytes(&dir, "other.bin", b"payload");
        let called = RefCell::new(0);
        let recycle = |_: &Path| {
            *called.borrow_mut() += 1;
            Ok(())
        };
        let results = remove(&dir.path().join("gone.bin"), &[other], &recycle);
        assert!(matches!(results[0].1, RemoveStatus::Refused(_)));
        assert_eq!(*called.borrow(), 0);
    }

    #[test]
    fn a_failing_recycler_is_reported_per_file() {
        let dir = TempDir::new();
        let keep = write_bytes(&dir, "keep.bin", b"payload");
        let same = write_bytes(&dir, "same.bin", b"payload");
        let recycle = |_: &Path| Err(io::Error::other("bin full"));
        let results = remove(&keep, std::slice::from_ref(&same), &recycle);
        assert!(matches!(&results[0].1, RemoveStatus::Failed(why) if why.contains("bin full")));
        assert!(same.exists());
    }

    #[test]
    fn the_keep_rules_pick_the_expected_copy_and_preferred_folders_win() {
        use std::time::Duration;
        let files: Vec<PathBuf> = [r"C:\a\deep\er\x.txt", r"C:\b\x.txt", r"C:\keep\sub\x.txt"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let at = |secs: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
        let modified = |p: &Path| -> Option<SystemTime> {
            match p.to_string_lossy().as_ref() {
                r"C:\a\deep\er\x.txt" => Some(at(300)),
                r"C:\b\x.txt" => Some(at(100)),
                _ => None,
            }
        };
        assert_eq!(choose(&files, KeepRule::First, &[], &modified), 0);
        assert_eq!(choose(&files, KeepRule::Newest, &[], &modified), 0);
        assert_eq!(
            choose(&files, KeepRule::Oldest, &[], &modified),
            2,
            "unknown time is oldest"
        );
        assert_eq!(choose(&files[..2], KeepRule::Oldest, &[], &modified), 1);
        assert_eq!(choose(&files, KeepRule::ShortestPath, &[], &modified), 1);
        let prefer = [PathBuf::from(r"C:\KEEP")];
        assert_eq!(
            choose(&files, KeepRule::Newest, &prefer, &modified),
            2,
            "case-insensitive, beats the rule"
        );
        let nowhere = [PathBuf::from(r"C:\elsewhere")];
        assert_eq!(
            choose(&files, KeepRule::ShortestPath, &nowhere, &modified),
            1
        );
        assert_eq!(choose(&[], KeepRule::First, &[], &modified), 0);
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_not_followed_so_nothing_is_counted_twice() {
        let dir = TempDir::new();
        dir.write("real/a.bin", 400);
        // If the junction were followed, `a.bin` would be found twice and match itself.
        make_junction(&dir.path().join("via"), &dir.path().join("real"));
        let report = search(&dir, 1, &[]);
        assert!(report.groups.is_empty(), "{:?}", report.groups);
        assert_eq!(report.files_checked, 1);
    }

    #[test]
    fn csv_quotes_what_needs_it_and_keeps_spreadsheets_from_running_a_file_name_as_a_formula() {
        assert_eq!(csv_field("plain"), "plain");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("=HYPERLINK(\"x\")"), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!(csv_field("-cmd"), "'-cmd");
        assert_eq!(csv_field("two\nlines"), "\"two\nlines\"");
        assert_eq!(csv_line(&["a".into(), "b,c".into()]), "a,\"b,c\"\r\n");
    }

    #[test]
    fn the_csv_lists_every_file_and_marks_the_one_kept() {
        let groups = vec![
            DuplicateGroup {
                size: 10,
                files: vec![PathBuf::from(r"C:\a\x.bin"), PathBuf::from(r"C:\b\x.bin")],
            },
            DuplicateGroup {
                size: 7,
                files: vec![PathBuf::from(r"C:\c,d\y.bin"), PathBuf::from(r"C:\e\y.bin")],
            },
        ];
        let text = csv(&groups, &[1, 0]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "group,action,size_bytes,path");
        assert_eq!(lines[1], r"1,extra,10,C:\a\x.bin");
        assert_eq!(lines[2], r"1,keep,10,C:\b\x.bin");
        assert_eq!(lines[3], "2,keep,7,\"C:\\c,d\\y.bin\"");
        assert_eq!(lines.len(), 5);
    }
}
