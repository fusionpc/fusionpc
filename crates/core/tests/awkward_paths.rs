//! The file-walking tools on awkward paths: very long ones (over 260 characters), Unicode names,
//! and names with spaces and dots. These are where Windows tools quietly miss files or crash.

#![allow(clippy::expect_used, clippy::disallowed_methods)]

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use fusionpc_core::duplicates::{self, Options};
use fusionpc_core::space;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("fusionpc-awkward-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create scratch");
        Scratch(dir)
    }

    /// A folder chain whose full path is well over 260 characters.
    fn deep(&self) -> PathBuf {
        let mut path = self.0.clone();
        for i in 0..24 {
            path.push(format!("a-rather-long-folder-name-{i:02}"));
        }
        assert!(
            path.to_string_lossy().len() > 300,
            "the path must exceed the old limit"
        );
        std::fs::create_dir_all(&path).expect("create deep path");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Test-only cleanup of the scratch folder this test created.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("write file");
}

#[test]
fn space_counts_files_below_a_path_longer_than_260_characters() {
    let scratch = Scratch::new("space-long");
    let deep = scratch.deep();
    write(&deep.join("deep.bin"), &[7u8; 4096]);
    write(&scratch.0.join("top.bin"), &[7u8; 100]);
    let report = space::analyze(&scratch.0, &AtomicBool::new(false), None);
    assert_eq!(report.total, 4196, "{report:?}");
    assert_eq!(report.files, 2);
    assert!(report.largest[0].path.ends_with("deep.bin"));
}

#[test]
fn duplicates_are_found_across_a_long_path_and_a_short_one() {
    let scratch = Scratch::new("dupes-long");
    let deep = scratch.deep();
    write(&deep.join("copy.bin"), b"identical bytes, long path");
    write(&scratch.0.join("copy.bin"), b"identical bytes, long path");
    let report = duplicates::find(
        std::slice::from_ref(&scratch.0),
        &Options {
            min_size: 1,
            off_limits: &[],
        },
        &AtomicBool::new(false),
        None,
    );
    assert_eq!(report.groups.len(), 1, "{report:?}");
    assert_eq!(report.groups[0].files.len(), 2);
}

#[test]
fn unicode_and_awkward_names_are_measured_and_compared() {
    let scratch = Scratch::new("unicode");
    let folder = scratch.0.join("Ünïcödé 日本語 folder.with.dots");
    std::fs::create_dir_all(&folder).expect("create folder");
    write(&folder.join("файл 🙂.bin"), b"same unicode content");
    write(&scratch.0.join("ملف.bin"), b"same unicode content");
    let report = space::analyze(&scratch.0, &AtomicBool::new(false), None);
    assert_eq!(report.files, 2);
    assert!(
        report.entries.iter().any(|e| e.name.contains("日本語")),
        "{report:?}"
    );
    let dupes = duplicates::find(
        std::slice::from_ref(&scratch.0),
        &Options {
            min_size: 1,
            off_limits: &[],
        },
        &AtomicBool::new(false),
        None,
    );
    assert_eq!(dupes.groups.len(), 1, "{dupes:?}");
}

#[test]
fn an_empty_file_and_a_zero_byte_threshold_do_not_confuse_the_duplicate_finder() {
    let scratch = Scratch::new("empty");
    write(&scratch.0.join("a.txt"), b"");
    write(&scratch.0.join("b.txt"), b"");
    let report = duplicates::find(
        std::slice::from_ref(&scratch.0),
        &Options {
            min_size: 0,
            off_limits: &[],
        },
        &AtomicBool::new(false),
        None,
    );
    assert!(
        report.groups.is_empty(),
        "empty files are never offered as duplicates"
    );
}
