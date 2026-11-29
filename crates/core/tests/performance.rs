//! A performance budget. Not a benchmark: the limits are many times what a normal PC needs, so the
//! test only fails when something becomes dramatically slower (an accidental quadratic loop, a
//! tool that reads every file twice). It runs with the rest of the tests in CI.

#![allow(clippy::expect_used, clippy::disallowed_methods)]

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};

use fusionpc_core::duplicates::{self, Options};
use fusionpc_core::{ScanOptions, default_catalog, scan, space};

const FOLDERS: usize = 40;
const FILES_PER_FOLDER: usize = 50;

struct Profile(PathBuf);

impl Profile {
    /// 2,000 small files in 40 folders, one fifth of them copies of each other, laid out like a
    /// `Downloads` folder under a pretend user profile.
    fn new() -> Profile {
        let root = std::env::temp_dir().join(format!("fusionpc-perf-{}", std::process::id()));
        for folder in 0..FOLDERS {
            let dir = root.join("Downloads").join(format!("folder-{folder:03}"));
            std::fs::create_dir_all(&dir).expect("create folder");
            for file in 0..FILES_PER_FOLDER {
                // Every fifth file has the same contents as one in another folder.
                let body = if file % 5 == 0 {
                    format!("shared contents number {}", file % 7).repeat(40)
                } else {
                    format!("unique {folder}-{file}").repeat(40)
                };
                std::fs::write(dir.join(format!("file-{file:03}.dat")), body).expect("write file");
            }
        }
        Profile(root)
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn within(what: &str, limit: Duration, work: impl FnOnce()) {
    let started = Instant::now();
    work();
    let took = started.elapsed();
    assert!(
        took < limit,
        "{what} took {took:?}, over the budget of {limit:?}"
    );
}

#[test]
fn the_file_walking_tools_stay_fast_on_a_large_profile() {
    let profile = Profile::new();
    let downloads = profile.0.join("Downloads");

    within("space analysis", Duration::from_secs(20), || {
        let report = space::analyze(&downloads, &AtomicBool::new(false), None);
        assert_eq!(report.files, (FOLDERS * FILES_PER_FOLDER) as u64);
    });

    within("duplicate search", Duration::from_secs(30), || {
        let report = duplicates::find(
            std::slice::from_ref(&downloads),
            &Options {
                min_size: 1,
                off_limits: &[],
            },
            &AtomicBool::new(false),
            None,
        );
        assert!(!report.groups.is_empty());
        assert_eq!(report.files_checked, (FOLDERS * FILES_PER_FOLDER) as u64);
    });

    within(
        "cleaner scan of the whole catalog",
        Duration::from_secs(60),
        || {
            let catalog = default_catalog().expect("catalog");
            let root = profile.0.to_string_lossy().into_owned();
            let env = move |name: &str| match name {
                "USERPROFILE" | "LOCALAPPDATA" | "APPDATA" | "TEMP" | "TMP" => Some(root.clone()),
                _ => None,
            };
            let report = scan(
                &catalog,
                &ScanOptions {
                    env: &env,
                    now: SystemTime::now(),
                    exclusions: &[],
                },
            );
            assert!(!report.cancelled);
        },
    );
}
