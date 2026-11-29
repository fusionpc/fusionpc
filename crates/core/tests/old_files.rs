//! The "old downloads" and "old installers" rules against a pretend Downloads folder: they find
//! only what is old, split installers from the rest, send things to the Recycle Bin and are never
//! preselected.

#![allow(clippy::expect_used, clippy::disallowed_methods)]

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use fusionpc_core::catalog::{DeleteMode, Risk};
use fusionpc_core::{ScanOptions, default_catalog, scan};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("fusionpc-oldfiles-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Downloads")).expect("create scratch");
        Scratch(dir)
    }

    /// A file in Downloads last changed `days` ago.
    fn download(&self, name: &str, days: u64) {
        let path = self.0.join("Downloads").join(name);
        std::fs::write(&path, b"data").expect("write");
        let file = std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("open");
        file.set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))
            .expect("set time");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn found(scratch: &Scratch, rule: &str) -> Vec<String> {
    let catalog = default_catalog().expect("catalog");
    let root = scratch.0.to_string_lossy().into_owned();
    let env = move |name: &str| (name == "USERPROFILE").then(|| root.clone());
    let report = scan(
        &catalog,
        &ScanOptions {
            env: &env,
            now: SystemTime::now(),
            exclusions: &[],
        },
    );
    let mut names: Vec<String> = report
        .rules
        .iter()
        .filter(|r| r.rule_id == rule)
        .flat_map(|r| r.items.iter().map(|i| i.name.clone()))
        .collect();
    names.sort();
    names
}

#[test]
fn the_rules_are_review_only_go_to_the_recycle_bin_and_say_what_they_are() {
    let catalog = default_catalog().expect("catalog");
    for id in ["old-downloads", "old-installers"] {
        let rule = catalog.rules.iter().find(|r| r.id == id).expect("rule");
        assert_eq!(rule.risk, Risk::Medium, "{id}");
        assert!(!rule.default_selected, "{id} is never preselected");
        assert_eq!(rule.delete_mode, DeleteMode::Recycle, "{id}");
        assert!(rule.side_effects.is_some(), "{id}");
    }
}

#[test]
fn old_downloads_finds_old_files_but_leaves_new_ones_and_installers() {
    let scratch = Scratch::new("downloads");
    scratch.download("holiday.zip", 400);
    scratch.download("report.pdf", 500);
    scratch.download("fresh.pdf", 10);
    scratch.download("setup.exe", 900);
    scratch.download("tool.msi", 900);
    assert_eq!(
        found(&scratch, "old-downloads"),
        ["holiday.zip", "report.pdf"]
    );
}

#[test]
fn old_installers_finds_installers_older_than_three_months_only() {
    let scratch = Scratch::new("installers");
    scratch.download("setup.exe", 120);
    scratch.download("tool.msi", 200);
    scratch.download("recent-setup.exe", 20);
    scratch.download("notes.txt", 500);
    assert_eq!(found(&scratch, "old-installers"), ["setup.exe", "tool.msi"]);
}
