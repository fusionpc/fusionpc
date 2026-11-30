//! The one place in FusionPC that deletes files.
//!
//! `clippy.toml` bans `std::fs::remove_*` everywhere else; the removing itself is done by handle
//! in `fusionpc_win::delete`, which only this module calls. It makes no policy decisions:
//! the caller ([`crate::clean`]) has already checked that the path is allowed. What it guarantees:
//!
//! - links (symlinks and junctions) are never followed: a link inside a tree is removed itself,
//!   and its target is untouched, even when a folder is swapped for one during the walk (the
//!   walk goes by handle, in `fusionpc_win::delete`);
//! - cloud-only placeholder files are skipped, because deleting them can delete the cloud copy;
//! - a file that cannot be removed (in use, access denied) is recorded and skipped, never forced;
//! - the walk uses an explicit stack, so a deep tree cannot overflow the call stack;
//! - a read-only file is removed like any other;
//! - cancellation is checked between files, never in the middle of one;
//! - the list of recorded failures is capped, so a huge tree cannot exhaust memory.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::Serialize;

/// At most this many individual failures are kept; the rest are only counted.
pub const MAX_RECORDED_FAILURES: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum FailureKind {
    /// Another process has the file open.
    InUse,
    /// Access denied. May succeed when run as administrator.
    PermissionDenied,
    /// A cloud-only file; skipped so the cloud copy is not deleted.
    CloudPlaceholder,
    /// A bug: the code handling this item panicked. The panic was contained.
    Panicked(String),
    Other(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct FileFailure {
    pub path: PathBuf,
    pub kind: FailureKind,
}

#[derive(Debug, Default, Serialize)]
pub struct TreeOutcome {
    /// Bytes of regular files that were removed.
    pub freed: u64,
    pub files_removed: u64,
    /// Total failures, including those not recorded in `failures`.
    pub failed_count: u64,
    pub failures: Vec<FileFailure>,
    pub cancelled: bool,
    /// The path itself no longer exists.
    pub root_removed: bool,
}

impl TreeOutcome {
    fn fail(&mut self, path: PathBuf, kind: FailureKind) {
        self.failed_count += 1;
        if self.failures.len() < MAX_RECORDED_FAILURES {
            self.failures.push(FileFailure { path, kind });
        }
    }
}

/// Maps an I/O error to a failure kind. Windows reports a file in use as
/// `ERROR_SHARING_VIOLATION` (32) or `ERROR_LOCK_VIOLATION` (33), and access denied as 5.
pub fn classify(err: &io::Error) -> FailureKind {
    #[cfg(windows)]
    match err.raw_os_error() {
        Some(32 | 33) => return FailureKind::InUse,
        Some(5) => return FailureKind::PermissionDenied,
        _ => {}
    }
    match err.kind() {
        io::ErrorKind::PermissionDenied => FailureKind::PermissionDenied,
        _ => FailureKind::Other(err.to_string()),
    }
}

/// Removes `path` and everything under it. An `Err` means the path itself could not be examined;
/// problems with individual files are reported in the returned [`TreeOutcome`]. The removal is
/// recorded in the audit log, as one line with what it came to.
pub fn delete_path(path: &Path, cancel: &AtomicBool) -> io::Result<TreeOutcome> {
    audited(path, delete_tree(path, cancel))
}

/// [`delete_path`] with the backup and restore privileges on for the walk, so what Windows'
/// permissions refuse even an administrator is removed too; no owner or permission is changed.
/// Only for [`crate::junk::remove_previous_windows`], which decides it is allowed. Needs
/// administrator rights.
pub fn delete_path_past_permissions(path: &Path, cancel: &AtomicBool) -> io::Result<TreeOutcome> {
    let result =
        fusionpc_win::delete::with_backup_rights(|| delete_tree(path, cancel)).and_then(|r| r);
    audited(path, result)
}

fn audited(path: &Path, result: io::Result<TreeOutcome>) -> io::Result<TreeOutcome> {
    let (detail, outcome) = match &result {
        Ok(out) => (
            Some(format!(
                "{} files, {} bytes removed; {} not removed{}",
                out.files_removed,
                out.freed,
                out.failed_count,
                if out.cancelled { "; stopped" } else { "" }
            )),
            if out.failed_count == 0 {
                Ok(())
            } else {
                Err(format!("{} could not be removed", out.failed_count))
            },
        ),
        Err(e) => (None, Err(e.to_string())),
    };
    crate::audit::record(
        crate::audit::Kind::File,
        "delete",
        &path.display().to_string(),
        None,
        detail,
        outcome,
    );
    result
}

fn delete_tree(path: &Path, cancel: &AtomicBool) -> io::Result<TreeOutcome> {
    delete_tree_with(path, cancel, &mut |_| {})
}

/// [`delete_tree`], with `after_listing` called once a folder has been listed and before what is
/// in it is removed (tests use it to change the tree in the middle of the walk).
fn delete_tree_with(
    path: &Path,
    cancel: &AtomicBool,
    after_listing: &mut dyn FnMut(&Path),
) -> io::Result<TreeOutcome> {
    use fusionpc_win::delete::Event;
    let mut out = TreeOutcome::default();
    // By handle, never following a link, so a folder swapped for a junction mid-walk is removed
    // as a link and its target is untouched (`fusionpc_win::delete`).
    out.cancelled = fusionpc_win::delete::remove_tree(path, cancel, after_listing, &mut |event| {
        match event {
            Event::File { bytes, .. } => {
                out.freed = out.freed.saturating_add(bytes);
                out.files_removed += 1;
            }
            Event::Link { .. } => out.files_removed += 1,
            Event::Folder { .. } => {}
            Event::Cloud { path } => out.fail(path.to_path_buf(), FailureKind::CloudPlaceholder),
            // Gone already, or a folder still holding what is recorded as failed inside it.
            Event::Failed { error, .. }
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Event::Failed { path, error } => out.fail(path.to_path_buf(), classify(&error)),
        }
    })?;
    out.root_removed = std::fs::symlink_metadata(path).is_err();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn not_cancelled() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[test]
    fn removes_a_tree_and_counts_bytes() {
        let dir = TempDir::new();
        dir.write("t/a.bin", 100);
        dir.write("t/sub/b.bin", 50);
        dir.write("t/sub/deep/c.bin", 25);
        let out = delete_path(&dir.path().join("t"), &not_cancelled()).expect("delete");
        assert_eq!(out.freed, 175);
        assert_eq!(out.files_removed, 3);
        assert_eq!(out.failed_count, 0);
        assert!(out.root_removed);
        assert!(!dir.path().join("t").exists());
    }

    #[test]
    fn removes_a_single_file() {
        let dir = TempDir::new();
        let file = dir.write("one.bin", 10);
        let out = delete_path(&file, &not_cancelled()).expect("delete");
        assert_eq!((out.freed, out.files_removed), (10, 1));
        assert!(!file.exists());
    }

    #[test]
    fn removes_read_only_files() {
        let dir = TempDir::new();
        let file = dir.write("t/ro.bin", 10);
        let mut permissions = std::fs::metadata(&file).expect("meta").permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file, permissions).expect("set readonly");
        let out = delete_path(&dir.path().join("t"), &not_cancelled()).expect("delete");
        assert_eq!(out.failed_count, 0, "{:?}", out.failures);
        assert!(!dir.path().join("t").exists());
    }

    #[test]
    fn missing_path_is_an_error_for_the_caller_to_interpret() {
        let dir = TempDir::new();
        let err = delete_path(&dir.path().join("nope"), &not_cancelled()).expect_err("missing");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn cancel_stops_before_removing_anything_more() {
        let dir = TempDir::new();
        dir.write("t/a.bin", 10);
        dir.write("t/b.bin", 10);
        let cancel = AtomicBool::new(true);
        let out = delete_path(&dir.path().join("t"), &cancel).expect("delete");
        assert!(out.cancelled);
        assert_eq!(out.files_removed, 0);
        assert!(dir.path().join("t/a.bin").exists() && dir.path().join("t/b.bin").exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_inside_the_tree_is_removed_but_its_target_is_not() {
        let dir = TempDir::new();
        let precious = dir.write("outside/precious.bin", 1000);
        dir.write("t/plain.bin", 10);
        std::fs::create_dir_all(dir.path().join("t")).expect("mkdir");
        make_junction(&dir.path().join("t").join("j"), &dir.path().join("outside"));
        let out = delete_path(&dir.path().join("t"), &not_cancelled()).expect("delete");
        assert_eq!(out.failed_count, 0, "{:?}", out.failures);
        assert!(!dir.path().join("t").exists(), "tree and the link are gone");
        assert!(precious.exists(), "the junction target must be untouched");
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_held_open_by_another_program_is_still_emptied() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let dir = TempDir::new();
        dir.write("t/held/a.bin", 10);
        // As a program's current folder is held: open, without sharing delete access.
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir.path().join("t/held"))
            .expect("hold the folder");
        let out = delete_path(&dir.path().join("t"), &not_cancelled()).expect("delete");
        assert_eq!(out.files_removed, 1, "{out:?}");
        assert!(!dir.path().join("t/held/a.bin").exists());
        assert_eq!(out.failed_count, 1, "{out:?}");
        assert_eq!(out.failures[0].kind, FailureKind::InUse, "{out:?}");
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_given_as_the_path_is_removed_itself() {
        let dir = TempDir::new();
        let precious = dir.write("outside/precious.bin", 1000);
        let link = dir.path().join("j");
        make_junction(&link, &dir.path().join("outside"));
        let out = delete_path(&link, &not_cancelled()).expect("delete");
        assert_eq!((out.files_removed, out.failed_count), (1, 0), "{out:?}");
        assert!(out.root_removed);
        assert!(precious.exists(), "the junction's target must be untouched");
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_swapped_for_a_junction_during_the_walk_is_not_followed() {
        // A standard account can write where an administrator's clean goes (C:\Windows\Temp) and
        // can swap a folder for a junction after it was checked and before it is entered.
        let dir = TempDir::new();
        let precious = dir.write("outside/precious.bin", 1000);
        dir.write("t/sub/plain.bin", 10);
        let root = dir.path().join("t");
        let sub = root.join("sub");
        let outside = dir.path().join("outside");
        let mut swapped = false;
        let out = delete_tree_with(&root, &not_cancelled(), &mut |listed| {
            if listed == root && !swapped {
                swapped = true;
                std::fs::rename(&sub, dir.path().join("moved")).expect("move sub away");
                make_junction(&sub, &outside);
            }
        })
        .expect("delete");
        assert!(swapped, "the walk listed the root");
        assert!(
            precious.exists(),
            "the junction's target must be untouched: {out:?}"
        );
        assert!(
            !root.exists(),
            "the tree and the junction are gone: {out:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_file_in_use_is_skipped_and_the_rest_is_removed() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new();
        let locked = dir.write("t/locked.bin", 10);
        dir.write("t/free.bin", 20);
        // share_mode(0) denies other handles, including delete, until this one is dropped.
        let _handle = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .expect("open exclusively");
        let out = delete_path(&dir.path().join("t"), &not_cancelled()).expect("delete");
        assert_eq!(out.files_removed, 1);
        assert_eq!(out.freed, 20);
        assert_eq!(out.failed_count, 1);
        assert_eq!(
            out.failures[0].kind,
            FailureKind::InUse,
            "{:?}",
            out.failures
        );
        assert!(locked.exists());
        assert!(!out.root_removed);
    }

    #[cfg(windows)]
    #[test]
    fn classifies_windows_error_codes() {
        assert_eq!(
            classify(&io::Error::from_raw_os_error(32)),
            FailureKind::InUse
        );
        assert_eq!(
            classify(&io::Error::from_raw_os_error(33)),
            FailureKind::InUse
        );
        assert_eq!(
            classify(&io::Error::from_raw_os_error(5)),
            FailureKind::PermissionDenied
        );
        assert!(matches!(
            classify(&io::Error::from_raw_os_error(2)),
            FailureKind::Other(_)
        ));
    }

    #[test]
    fn recorded_failures_are_capped() {
        let mut out = TreeOutcome::default();
        for i in 0..(MAX_RECORDED_FAILURES + 25) {
            out.fail(PathBuf::from(format!("f{i}")), FailureKind::InUse);
        }
        assert_eq!(out.failures.len(), MAX_RECORDED_FAILURES);
        assert_eq!(out.failed_count, (MAX_RECORDED_FAILURES + 25) as u64);
    }
}
