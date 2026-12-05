//! WinGet calls that work whether FusionPC runs as administrator or not. WinGet's COM interface
//! refuses elevated callers ("Class not registered"), so an elevated FusionPC hands each call to
//! its own command line started at normal rights (`fusionpc winget-call ...`, through
//! [`crate::process::run_own_command_line_unelevated`]), which makes the call and writes the
//! answer to a file this side reads back. Unelevated, the calls go straight to WinGet.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fusionpc_win::winget::Installed;
use serde::{Deserialize, Serialize};

/// What the helper writes back.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Answer {
    pub error: Option<String>,
    #[serde(default)]
    pub installed: Vec<Installed>,
}

/// How long one install, update or removal may take through the helper.
const LONG: Duration = Duration::from_secs(60 * 60);

fn elevated() -> bool {
    fusionpc_win::is_elevated() == Some(true)
}

/// A fresh file for the helper's answer, in this person's temporary folder.
fn answer_file() -> io::Result<PathBuf> {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let folder = std::env::temp_dir().join("FusionPC");
    std::fs::create_dir_all(&folder)?;
    Ok(folder.join(format!("winget-{}-{n}.json", std::process::id())))
}

/// Runs the helper with `args` (before `--out`) and reads its answer.
fn through_helper(args: &[&str]) -> Result<Answer, String> {
    let file = answer_file().map_err(|e| e.to_string())?;
    let path = file.to_string_lossy().into_owned();
    let mut all: Vec<&str> = vec!["winget-call"];
    all.extend_from_slice(args);
    all.extend(["--out", path.as_str()]);
    let ran = crate::process::run_own_command_line_unelevated(&all, LONG);
    let answer = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str::<Answer>(&text).ok());
    remove_answer(&file);
    match (ran, answer) {
        (_, Some(answer)) => Ok(answer),
        (Err(e), None) => Err(format!("WinGet could not be asked at normal rights: {e}")),
        (Ok(code), None) => Err(format!(
            "the WinGet helper gave no answer (exit code {code})"
        )),
    }
}

/// Removes the helper's answer file, which this module created a name for; nothing else.
#[allow(clippy::disallowed_methods)]
fn remove_answer(path: &Path) {
    let _ = std::fs::remove_file(path);
}

pub fn installed() -> Result<Vec<Installed>, String> {
    if !elevated() {
        return fusionpc_win::winget::installed();
    }
    let answer = through_helper(&["installed"])?;
    match answer.error {
        Some(e) => Err(e),
        None => Ok(answer.installed),
    }
}

pub fn install(id: &str) -> Result<(), String> {
    let result = if elevated() {
        through_helper(&["install", id]).and_then(|a| a.error.map_or(Ok(()), Err))
    } else {
        fusionpc_win::winget::install(id)
    };
    record("install", id, &result);
    result
}

/// [`install`] from the Microsoft Store's catalog.
pub fn install_from_store(id: &str) -> Result<(), String> {
    let result = if elevated() {
        through_helper(&["install-store", id]).and_then(|a| a.error.map_or(Ok(()), Err))
    } else {
        fusionpc_win::winget::install_from_store(id)
    };
    record("install", id, &result);
    result
}

/// Installs a program that is already there once more (`winget install --force`), to repair a
/// half removed one. `store` picks the Microsoft Store's catalog.
pub fn reinstall(id: &str, store: bool) -> Result<(), String> {
    let op = if store {
        "reinstall-store"
    } else {
        "reinstall"
    };
    let result = if elevated() {
        through_helper(&[op, id]).and_then(|a| a.error.map_or(Ok(()), Err))
    } else {
        fusionpc_win::winget::reinstall(id, store)
    };
    record("reinstall", id, &result);
    result
}

pub fn upgrade(id: &str) -> Result<(), String> {
    let result = if elevated() {
        through_helper(&["upgrade", id]).and_then(|a| a.error.map_or(Ok(()), Err))
    } else {
        fusionpc_win::winget::upgrade(id)
    };
    record("update", id, &result);
    result
}

/// [`upgrade`], to exactly the version the person reviewed, from its catalog (`""`: whichever
/// catalog WinGet has it from), never a newer one that came out since.
pub fn upgrade_to(id: &str, version: &str, catalog: &str) -> Result<(), String> {
    let result = if elevated() {
        let mut args = vec!["upgrade", id, "--version", version];
        if !catalog.is_empty() {
            args.extend(["--source", catalog]);
        }
        through_helper(&args).and_then(|a| a.error.map_or(Ok(()), Err))
    } else {
        fusionpc_win::winget::upgrade_to(id, version, catalog)
    };
    record("update", id, &result);
    result
}

/// Whether a version and catalog are ones FusionPC passes to the WinGet helper: a version as WinGet
/// writes them ([`crate::updater::valid_version`]) and a catalog name, or none (`""`).
pub fn exact_target(version: &str, catalog: &str) -> bool {
    crate::updater::valid_version(version)
        && (catalog.is_empty() || crate::updater::valid_id(catalog))
}

/// Removes a program WinGet installed (a portable one, whose registered uninstall command is
/// `winget uninstall ...`), silently, through WinGet's own interface.
pub fn uninstall(id: &str) -> Result<(), String> {
    let result = if elevated() {
        through_helper(&["uninstall", id]).and_then(|a| a.error.map_or(Ok(()), Err))
    } else {
        fusionpc_win::winget::uninstall(id)
    };
    record("uninstall", id, &result);
    result
}

/// Puts an install, update or removal in the audit log, so Activity shows it.
fn record(action: &str, id: &str, result: &Result<(), String>) {
    crate::audit::record(
        crate::audit::Kind::Program,
        action,
        id,
        None,
        Some("through WinGet".into()),
        result.clone(),
    );
}

/// What `fusionpc winget-call` does: the call itself, at normal rights, its answer in `out`.
/// Refuses to run elevated, so it can never hand the call on again.
pub fn answer_call(
    op: &str,
    id: Option<&str>,
    to: Option<(&str, &str)>,
    out: &Path,
) -> io::Result<()> {
    let answer = if elevated() {
        Answer {
            error: Some("the WinGet helper must run at normal rights".into()),
            ..Answer::default()
        }
    } else {
        match (op, id) {
            ("installed", None) => match fusionpc_win::winget::installed() {
                Ok(list) => Answer {
                    error: None,
                    installed: list,
                },
                Err(e) => Answer {
                    error: Some(e),
                    ..Answer::default()
                },
            },
            ("install", Some(id)) if crate::updater::valid_id(id) => Answer {
                error: fusionpc_win::winget::install(id).err(),
                ..Answer::default()
            },
            ("install-store", Some(id)) if crate::updater::valid_id(id) => Answer {
                error: fusionpc_win::winget::install_from_store(id).err(),
                ..Answer::default()
            },
            ("reinstall", Some(id)) if crate::updater::valid_id(id) => Answer {
                error: fusionpc_win::winget::reinstall(id, false).err(),
                ..Answer::default()
            },
            ("reinstall-store", Some(id)) if crate::updater::valid_id(id) => Answer {
                error: fusionpc_win::winget::reinstall(id, true).err(),
                ..Answer::default()
            },
            ("upgrade", Some(id)) if crate::updater::valid_id(id) => Answer {
                error: match to {
                    None => fusionpc_win::winget::upgrade(id).err(),
                    Some((version, catalog)) if exact_target(version, catalog) => {
                        fusionpc_win::winget::upgrade_to(id, version, catalog).err()
                    }
                    Some(_) => Some("not a version and catalog FusionPC passes".into()),
                },
                ..Answer::default()
            },
            ("uninstall", Some(id)) if crate::updater::valid_id(id) => Answer {
                error: fusionpc_win::winget::uninstall(id).err(),
                ..Answer::default()
            },
            _ => Answer {
                error: Some(format!("{op:?} is not a WinGet call FusionPC makes")),
                ..Answer::default()
            },
        }
    };
    std::fs::write(
        out,
        serde_json::to_string(&answer).map_err(io::Error::other)?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn an_update_to_a_version_takes_only_a_version_and_a_catalog_name() {
        assert!(exact_target("0.23.2", "winget") && exact_target("2024.1+b7", ""));
        // WinGet's manifests allow spaces and brackets (the review of PR #8).
        assert!(exact_target("2.0 (stable)", "winget"));
        assert!(!exact_target("", "winget") && !exact_target("-1.0", "winget"));
        assert!(!exact_target("1.0\" --force", "winget") && !exact_target("1.0\\", "winget"));
        assert!(!exact_target("1.0", "winget; calc") && !exact_target("1.0", "-s"));
        let dir = TempDir::new();
        let out = dir.path().join("a.json");
        answer_call("upgrade", Some("7zip.7zip"), Some(("1.0", "--force")), &out).expect("writes");
        let answer: Answer =
            serde_json::from_str(&std::fs::read_to_string(&out).expect("read")).expect("json");
        assert!(answer.error.is_some());
    }

    #[test]
    fn an_unknown_call_is_answered_with_an_error_not_run() {
        let dir = TempDir::new();
        let out = dir.path().join("a.json");
        answer_call("format-disk", Some("7zip.7zip"), None, &out).expect("writes");
        let answer: Answer =
            serde_json::from_str(&std::fs::read_to_string(&out).expect("reads")).expect("parses");
        assert!(answer.error.is_some());
        answer_call("install", Some("bad id; calc"), None, &out).expect("writes");
        let answer: Answer =
            serde_json::from_str(&std::fs::read_to_string(&out).expect("reads")).expect("parses");
        assert!(answer.error.is_some());
    }
}
