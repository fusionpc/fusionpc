//! WinGet calls that work whether FusionPC runs as administrator or not. WinGet's COM interface
//! refuses elevated callers ("Class not registered"), so an elevated FusionPC hands each call to
//! its own command line started at normal rights (`fusionpc winget-call ...`, through
//! [`crate::process::run_own_command_line_unelevated`]), which makes the call and writes the
//! answer to a file this side reads back. Unelevated, the calls go straight to WinGet.
//!
//! An update that only an administrator can make (a program installed for everyone) fails at
//! normal rights; an elevated FusionPC then runs it once more through `winget.exe`, the one
//! program it starts for WinGet, with exactly [`crate::commands::winget_upgrade_args`].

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

/// Updates the package `id`. As administrator, the update first runs at normal rights (WinGet's
/// interface answers nothing else); when that fails because the program takes administrator
/// rights to change (one installed for everyone), `winget.exe` runs it again with FusionPC's own.
pub fn upgrade(id: &str) -> Result<(), String> {
    let result = if elevated() {
        match through_helper(&["upgrade", id]).and_then(|a| a.error.map_or(Ok(()), Err)) {
            Err(why) if fusionpc_win::winget::admin_command(&why).is_some() => {
                let env = crate::scan::system_env;
                let runner = crate::process::SystemRunner { env: &env };
                upgrade_as_admin(id, &why, &runner, &env)
            }
            other => other,
        }
    } else {
        fusionpc_win::winget::upgrade(id)
    };
    record("update", id, &result);
    result
}

/// Runs the update of `id` through `winget.exe` with this process's administrator rights, after
/// the update at normal rights said only an administrator can (`earlier`). Without `winget.exe`
/// (an administrator account other than the person's own has no alias), `earlier` stands.
fn upgrade_as_admin(
    id: &str,
    earlier: &str,
    runner: &dyn crate::process::CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let Ok(program) = crate::commands::resolve_system_program("winget.exe", env) else {
        return Err(earlier.to_string());
    };
    let detail = match runner.run(&program, &crate::commands::winget_upgrade_args(id), LONG) {
        Ok(output) if output.success() => return Ok(()),
        Ok(output) => {
            // WinGet redraws its progress on one line with carriage returns: keep the last state.
            let line = output.last_line();
            let said = line.rsplit('\r').next().unwrap_or_default().trim();
            let code = crate::process::exit_detail(output.code);
            if said.is_empty() {
                code
            } else {
                format!("{said}; {code}")
            }
        }
        Err(e) => e.to_string(),
    };
    let command = fusionpc_win::winget::admin_command(earlier).unwrap_or_default();
    Err(format!(
        "WinGet could not update it even with administrator rights ({detail}). {}{command}",
        fusionpc_win::winget::RUN_AS_ADMIN
    ))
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
pub fn answer_call(op: &str, id: Option<&str>, out: &Path) -> io::Result<()> {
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
                error: fusionpc_win::winget::upgrade(id).err(),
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
    fn an_unknown_call_is_answered_with_an_error_not_run() {
        let dir = TempDir::new();
        let out = dir.path().join("a.json");
        answer_call("format-disk", Some("7zip.7zip"), &out).expect("writes");
        let answer: Answer =
            serde_json::from_str(&std::fs::read_to_string(&out).expect("reads")).expect("parses");
        assert!(answer.error.is_some());
        answer_call("install", Some("bad id; calc"), &out).expect("writes");
        let answer: Answer =
            serde_json::from_str(&std::fs::read_to_string(&out).expect("reads")).expect("parses");
        assert!(answer.error.is_some());
    }

    /// Records what it was asked to run and answers with `code` and `printed`.
    struct FakeWinget {
        code: i32,
        printed: &'static str,
        ran: std::cell::RefCell<Vec<(PathBuf, Vec<String>)>>,
    }

    impl crate::process::CommandRunner for FakeWinget {
        fn run(
            &self,
            program: &Path,
            args: &[String],
            _timeout: Duration,
        ) -> io::Result<crate::process::ProgramOutput> {
            self.ran
                .borrow_mut()
                .push((program.to_path_buf(), args.to_vec()));
            Ok(crate::process::ProgramOutput {
                code: Some(self.code),
                stdout: self.printed.to_string(),
                stderr: String::new(),
            })
        }
    }

    fn fake(code: i32, printed: &'static str) -> FakeWinget {
        FakeWinget {
            code,
            printed,
            ran: Default::default(),
        }
    }

    #[test]
    fn an_update_that_needs_admin_rights_runs_again_through_winget_as_administrator() {
        let dir = TempDir::new();
        let alias = dir.write(r"Microsoft\WindowsApps\winget.exe", 1);
        let root = dir.path().to_string_lossy().into_owned();
        let env = move |name: &str| (name == "LOCALAPPDATA").then(|| root.clone());
        let earlier = format!(
            "Windows needs administrator rights. {}winget upgrade --id Microsoft.WSL --exact",
            fusionpc_win::winget::RUN_AS_ADMIN
        );

        // It works: exactly the one allowed command, from the person's own alias.
        let winget = fake(0, "Successfully installed");
        assert_eq!(
            upgrade_as_admin("Microsoft.WSL", &earlier, &winget, &env),
            Ok(())
        );
        let ran = winget.ran.borrow();
        assert_eq!(ran.len(), 1);
        assert_eq!(ran[0].0, alias);
        assert_eq!(
            ran[0].1,
            crate::commands::winget_upgrade_args("Microsoft.WSL")
        );
        assert!(crate::commands::arguments_allowed("winget.exe", &ran[0].1));

        // It fails too: WinGet's last word and code, and the command to copy is still there.
        let winget = fake(
            -1_978_335_215,
            "Installing\r 50%\rInstaller failed with exit code: 1603",
        );
        let said = upgrade_as_admin("Microsoft.WSL", &earlier, &winget, &env).expect_err("failed");
        assert!(said.contains("even with administrator rights"), "{said}");
        assert!(
            said.contains("Installer failed with exit code: 1603"),
            "{said}"
        );
        assert!(!said.contains("50%"), "{said}");
        assert!(said.contains("0x8A150011"), "{said}");
        assert_eq!(
            fusionpc_win::winget::admin_command(&said),
            Some("winget upgrade --id Microsoft.WSL --exact")
        );

        // No alias (another administrator account): nothing runs, the first answer stands.
        let none = |_: &str| None;
        let winget = fake(0, "");
        assert_eq!(
            upgrade_as_admin("Microsoft.WSL", &earlier, &winget, &none),
            Err(earlier.clone())
        );
        assert!(winget.ran.borrow().is_empty());
    }

    #[test]
    fn only_the_one_winget_update_command_is_allowed() {
        let allowed = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            crate::commands::arguments_allowed("winget.exe", &args)
        };
        let good = crate::commands::winget_upgrade_args("Git.Git");
        let good: Vec<&str> = good.iter().map(String::as_str).collect();
        assert!(allowed(&good));
        assert!(!allowed(&["list"]));
        assert!(!allowed(&["install", "--id", "Git.Git", "--exact"]));
        assert!(!allowed(&["upgrade", "--all"]));
        let mut bad_id = good.clone();
        bad_id[2] = "Git.Git & calc";
        assert!(!allowed(&bad_id));
        let mut extra = good.clone();
        extra.push("--force");
        assert!(!allowed(&extra));
    }
}
