//! The shipped "Rust build folders" and "node_modules folders" rules against a pretend user
//! folder: they find only build folders a project tool made, only in projects left alone for 30
//! days, never in hidden folders, AppData or a program's folder, and are never preselected.

#![allow(clippy::expect_used, clippy::disallowed_methods)]

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fusionpc_core::catalog::{Category, Risk};
use fusionpc_core::{ScanOptions, default_catalog, scan};

struct Profile(PathBuf);

impl Profile {
    fn new(tag: &str) -> Profile {
        let dir =
            std::env::temp_dir().join(format!("fusionpc-projects-{tag}-{}", std::process::id()));
        // A run that was killed leaves its folder behind; a later run with the same process id
        // starts from an empty one, not from the old projects.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch");
        Profile(dir)
    }

    /// A file at `rel` last changed `days` ago.
    fn file(&self, rel: &str, days: u64) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, b"data").expect("write");
        let file = std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("open");
        file.set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))
            .expect("set time");
    }

    fn rust_project(&self, at: &str, days: u64) {
        self.file(&format!("{at}/Cargo.toml"), days);
        self.file(&format!("{at}/target/CACHEDIR.TAG"), days);
        self.file(&format!("{at}/target/debug/app.exe"), days);
    }

    fn node_project(&self, at: &str, lock: &str, days: u64) {
        self.file(&format!("{at}/package.json"), days);
        self.file(&format!("{at}/{lock}"), days);
        self.file(&format!("{at}/node_modules/.package-lock.json"), days);
        self.file(&format!("{at}/node_modules/left-pad/index.js"), days);
    }

    fn found(&self, rule: &str) -> Vec<PathBuf> {
        let catalog = default_catalog().expect("catalog");
        let root = self.0.to_string_lossy().into_owned();
        let env = move |name: &str| (name == "USERPROFILE").then(|| root.clone());
        let report = scan(
            &catalog,
            &ScanOptions {
                env: &env,
                now: SystemTime::now(),
                exclusions: &[],
            },
        );
        let mut paths: Vec<PathBuf> = report
            .rules
            .iter()
            .filter(|r| r.rule_id == rule)
            .flat_map(|r| r.items.iter().map(|i| i.path.clone()))
            .collect();
        paths.sort();
        paths
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.0.join(Path::new(rel))
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_rules_are_chosen_by_hand_and_say_what_they_cost() {
    let catalog = default_catalog().expect("catalog");
    for id in ["rust-build-folders", "node-modules-folders"] {
        let rule = catalog.rules.iter().find(|r| r.id == id).expect("rule");
        assert_eq!(rule.risk, Risk::Medium, "{id}");
        assert_eq!(rule.category, Category::Developer, "{id}");
        assert!(!rule.default_selected, "{id} is never preselected");
        assert!(rule.regenerates, "{id}");
        assert!(rule.side_effects.is_some(), "{id}");
        assert!(!rule.verified, "{id} has not been tried by hand yet");
    }
}

#[test]
fn rust_build_folders_finds_old_builds_only() {
    let profile = Profile::new("rust");
    profile.rust_project(r"repos\old", 60);
    profile.rust_project(r"repos\fresh", 1);
    profile.rust_project(r".rustup\toolchains\x", 60);
    profile.rust_project(r"AppData\Local\tool", 60);
    // An older target folder: Cargo made it before it wrote CACHEDIR.TAG, but it keeps
    // .rustc_info.json there.
    profile.file(r"repos\older\Cargo.toml", 60);
    profile.file(r"repos\older\target\.rustc_info.json", 60);
    profile.file(r"repos\older\target\debug\app.exe", 60);
    // A folder called target that Cargo did not make.
    profile.file(r"repos\notes\Cargo.toml", 60);
    profile.file(r"repos\notes\target\plan.txt", 60);
    assert_eq!(
        profile.found("rust-build-folders"),
        [
            profile.at(r"repos\old\target"),
            profile.at(r"repos\older\target"),
        ]
    );
}

#[test]
fn node_modules_folders_needs_a_lock_file_and_skips_programs() {
    let profile = Profile::new("node");
    profile.node_project(r"code\npm", "package-lock.json", 60);
    profile.node_project(r"code\pnpm", "pnpm-lock.yaml", 60);
    profile.node_project(r"code\yarn", "yarn.lock", 60);
    profile.node_project(r"code\busy", "package-lock.json", 2);
    // No lock file: maybe not installed by a package manager.
    profile.file(r"code\bare\package.json", 60);
    profile.file(r"code\bare\node_modules\x\index.js", 60);
    // A portable app that ships its own packages.
    profile.file(r"tools\editor\editor.exe", 60);
    profile.file(r"tools\editor\ffmpeg.dll", 60);
    profile.node_project(r"tools\editor\resources\app", "package-lock.json", 60);
    // VS Code's extensions keep the packages they run on.
    profile.node_project(r".vscode\extensions\ext", "package-lock.json", 60);
    assert_eq!(
        profile.found("node-modules-folders"),
        [
            profile.at(r"code\npm\node_modules"),
            profile.at(r"code\pnpm\node_modules"),
            profile.at(r"code\yarn\node_modules"),
        ]
    );
}
