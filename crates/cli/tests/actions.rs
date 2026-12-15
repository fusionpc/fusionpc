//! Holds the table of changes (`fusionpc_core::actions`) to the code: every command it names must
//! exist in `fusionpc-cli`, every test it names must exist, and every FusionPC step, audit word and
//! undo file must be one the code really uses. A wrong claim fails here instead of misleading.
//!
//! Test code may start the real binary (with `--help` only) and read the sources.
#![allow(clippy::disallowed_methods, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

use fusionpc_core::actions::{ALL, Audit, Cli, Covered, Undo};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// The text of every `.rs` file under `dir`, with its path.
fn sources(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("readable folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).expect("readable source");
                out.push((path, text));
            }
        }
    }
    out
}

/// Every source but the table itself, which would otherwise vouch for its own words.
fn code() -> Vec<(PathBuf, String)> {
    let root = workspace();
    let mut all = Vec::new();
    for krate in ["core", "app", "cli", "win"] {
        all.extend(sources(&root.join("crates").join(krate)));
    }
    all.into_iter()
        .filter(|(path, _)| !path.ends_with("actions.rs"))
        .collect()
}

#[test]
fn every_id_is_unique_and_says_its_area() {
    let mut ids: Vec<&str> = ALL.iter().map(|a| a.id).collect();
    for id in &ids {
        let (area, what) = id
            .split_once('.')
            .unwrap_or_else(|| panic!("{id}: not area.what"));
        assert!(!area.is_empty() && !what.is_empty(), "{id}");
    }
    ids.sort_unstable();
    let before = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), before, "an id is listed twice");
}

#[test]
fn every_command_the_table_names_exists() {
    // Even `--help` starts the program: every folder it could write to is a scratch one.
    let sandbox =
        std::env::temp_dir().join(format!("fusionpc-actions-test-{}", std::process::id()));
    for action in ALL {
        let Cli::Command(words) = action.cli else {
            continue;
        };
        let out = Command::new(env!("CARGO_BIN_EXE_fusionpc-cli"))
            .args(words)
            .arg("--help")
            .env("SystemRoot", sandbox.join("windows"))
            .env("APPDATA", sandbox.join("appdata"))
            .env("LOCALAPPDATA", sandbox.join("localappdata"))
            .env("ProgramData", sandbox.join("programdata"))
            .env("FUSIONPC_NO_EVENTS", "1")
            .env("FUSIONPC_SANDBOX", "1")
            .output()
            .expect("fusionpc runs");
        assert!(
            out.status.success(),
            "{}: `fusionpc {} --help` failed ({}):\n{}{}",
            action.id,
            words.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(&sandbox);
}

#[test]
fn every_test_the_table_names_exists_where_it_says() {
    let code = code();
    for action in ALL {
        let (name, end_to_end) = match action.covered {
            Covered::EndToEnd(name) => (name, true),
            Covered::Unit(name) => (name, false),
        };
        let wanted = format!("fn {name}(");
        let found: Vec<&PathBuf> = code
            .iter()
            .filter(|(_, text)| text.contains(&wanted))
            .map(|(p, _)| p)
            .collect();
        assert!(!found.is_empty(), "{}: no test named {name}", action.id);
        if end_to_end {
            let in_cli_tests = found.iter().any(|p| {
                p.components().any(|c| c.as_os_str() == "cli")
                    && p.components().any(|c| c.as_os_str() == "tests")
            });
            assert!(
                in_cli_tests,
                "{}: {name} is not a command line test",
                action.id
            );
        }
    }
}

#[test]
fn every_step_audit_word_and_undo_file_is_used_by_the_code() {
    let code = code();
    let builtin = std::fs::read_to_string(workspace().join("crates/core/src/builtin.rs"))
        .expect("builtin.rs");
    let used = |word: &str| {
        code.iter()
            .any(|(_, text)| text.contains(&format!("\"{word}\"")))
    };
    for action in ALL {
        match action.audit {
            Audit::Step(step) => {
                assert!(
                    builtin.contains(&format!("\"{step}\"")),
                    "{}: no FusionPC step {step}",
                    action.id
                );
            }
            Audit::Named(word) => assert!(
                used(word),
                "{}: nothing writes the audit word {word:?}",
                action.id
            ),
            Audit::Registry | Audit::Program | Audit::Files => {}
        }
        match action.undo {
            Undo::Record(file) | Undo::Backup(file) => {
                let named = code.iter().any(|(_, text)| text.contains(file));
                assert!(named, "{}: nothing keeps {file}", action.id);
            }
            Undo::None(why) => assert!(
                !why.is_empty(),
                "{}: say why it cannot be undone",
                action.id
            ),
            Undo::Switch | Undo::RecycleBin => {}
        }
    }
}

#[test]
fn the_gaps_are_said_in_words() {
    let mut missing = Vec::new();
    for action in ALL {
        if let Cli::Missing(why) = action.cli {
            assert!(!why.is_empty(), "{}: say what is missing", action.id);
            missing.push(action.id);
        }
    }
    let unit_only = ALL
        .iter()
        .filter(|a| matches!(a.covered, Covered::Unit(_)))
        .count();
    println!(
        "{} kinds of change; no command line command yet: {missing:?}; covered by unit tests only: {unit_only}",
        ALL.len()
    );
}
