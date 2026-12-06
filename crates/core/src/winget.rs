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
    /// For `download-msi`: where the package was downloaded.
    #[serde(default)]
    pub path: Option<PathBuf>,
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
///
/// From an elevated FusionPC, when WinGet (at normal rights) fails in a way only an administrator
/// can get past, a program installed for everyone through Windows Installer is updated by
/// [`crate::msi_update`]: downloaded through WinGet, checked, and installed for everyone. When
/// that cannot be done, WinGet's error stays, with the command to run as administrator and why.
pub fn upgrade_to(id: &str, version: &str, catalog: &str) -> Result<(), String> {
    let result = if elevated() {
        let mut args = vec!["upgrade", id, "--version", version];
        if !catalog.is_empty() {
            args.extend(["--source", catalog]);
        }
        match through_helper(&args).and_then(|a| a.error.map_or(Ok(()), Err)) {
            Err(e) if fusionpc_win::winget::admin_command(&e).is_some() => {
                update_for_everyone(id, version, catalog).map_err(|why| with_reason(&e, &why))
            }
            other => other,
        }
    } else {
        fusionpc_win::winget::upgrade_to(id, version, catalog)
    };
    record("update", id, &result);
    result
}

/// WinGet's error `error` with, on a line of its own, why FusionPC could not update the program
/// for everyone itself.
fn with_reason(error: &str, why: &str) -> String {
    format!("{error}\nFusionPC could not install it for everyone itself: {why}.")
}

/// Downloads exactly this version's Windows Installer package through the helper and installs it
/// for everyone ([`crate::msi_update::install_for_everyone`]). Needs an elevated FusionPC.
fn update_for_everyone(id: &str, version: &str, catalog: &str) -> Result<(), String> {
    let mut args = vec!["download-msi", id, "--version", version];
    if !catalog.is_empty() {
        args.extend(["--source", catalog]);
    }
    let answer = through_helper(&args)?;
    if let Some(e) = answer.error {
        return Err(e);
    }
    let package = answer
        .path
        .filter(|p| in_download_folder(p))
        .ok_or("the WinGet helper did not say where it put the package")?;
    // The download stays where the helper put it: this side, with administrator rights, never
    // deletes in the person's folders. The helper clears it at normal rights next time.
    crate::msi_update::install_for_everyone(&package, version)
}

/// Where the helper makes its download folders: FusionPC's folder in this person's temporary
/// folder.
fn downloads_base() -> PathBuf {
    std::env::temp_dir().join("FusionPC")
}

/// Whether `path` is a file in a download folder the helper makes ([`download_folder`]).
fn in_download_folder(path: &Path) -> bool {
    in_download_folder_of(&downloads_base(), path)
}

/// [`in_download_folder`], for download folders in `base`.
fn in_download_folder_of(base: &Path, path: &Path) -> bool {
    path.parent()
        .filter(|folder| folder.parent() == Some(base))
        .and_then(|folder| folder.file_name())
        .is_some_and(|name| name.to_string_lossy().starts_with("download-"))
}

/// How old a download folder must be before the helper clears it: well past any download and
/// install it was made for, so another update running at the same time keeps its own.
const STALE_DOWNLOAD: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// A new, empty folder for one download, in this person's temporary folder. Called by the helper
/// at normal rights, which first clears the download folders it made more than a day ago.
fn download_folder() -> io::Result<PathBuf> {
    download_folder_in(&downloads_base())
}

/// [`download_folder`], in `base`.
fn download_folder_in(base: &Path) -> io::Result<PathBuf> {
    std::fs::create_dir_all(base)?;
    clear_stale_downloads(base, std::time::SystemTime::now());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let folder = base.join(format!("download-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&folder)?;
    Ok(folder)
}

/// Removes the download folders in `base` last changed more than [`STALE_DOWNLOAD`] before `now`.
fn clear_stale_downloads(base: &Path, now: std::time::SystemTime) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.take(256).flatten() {
        let path = entry.path();
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|changed| now.duration_since(changed).ok())
            .is_some_and(|age| age > STALE_DOWNLOAD);
        if stale {
            remove_download_in(base, &path);
        }
    }
}

/// Removes a download folder the helper made, with the package and WinGet's notes in it; only
/// one [`in_download_folder`] accepts, through [`crate::delete`], which never follows a link.
/// Only at normal rights.
fn remove_download(folder: &Path) {
    remove_download_in(&downloads_base(), folder);
}

/// [`remove_download`], for a download folder in `base`.
fn remove_download_in(base: &Path, folder: &Path) {
    if !elevated() && in_download_folder_of(base, &folder.join("x")) {
        let _ = crate::delete::delete_path(folder, &std::sync::atomic::AtomicBool::new(false));
    }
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
                    installed: list,
                    ..Answer::default()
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
            ("download-msi", Some(id)) if crate::updater::valid_id(id) => match to {
                Some((version, catalog)) if exact_target(version, catalog) => {
                    match download_folder() {
                        Ok(folder) => {
                            match fusionpc_win::winget::download_msi(id, version, catalog, &folder)
                            {
                                Ok(path) => Answer {
                                    path: Some(path),
                                    ..Answer::default()
                                },
                                Err(e) => {
                                    remove_download(&folder);
                                    Answer {
                                        error: Some(e),
                                        ..Answer::default()
                                    }
                                }
                            }
                        }
                        Err(e) => Answer {
                            error: Some(format!("could not make a download folder: {e}")),
                            ..Answer::default()
                        },
                    }
                }
                _ => Answer {
                    error: Some("not a version and catalog FusionPC passes".into()),
                    ..Answer::default()
                },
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
    fn a_download_for_everyone_takes_only_a_reviewed_version_and_stays_in_its_own_folder() {
        let dir = TempDir::new();
        let out = dir.path().join("a.json");
        let read = |out: &Path| -> Answer {
            serde_json::from_str(&std::fs::read_to_string(out).expect("reads")).expect("parses")
        };
        // No version, or one shaped otherwise: refused before WinGet is asked. (Run as
        // administrator, as on CI, the helper refuses everything: it works at normal rights only.)
        answer_call("download-msi", Some("VideoLAN.VLC"), None, &out).expect("writes");
        assert!(
            read(&out)
                .error
                .is_some_and(|e| elevated() || e.contains("not a version"))
        );
        answer_call(
            "download-msi",
            Some("VideoLAN.VLC"),
            Some(("1\" --x", "")),
            &out,
        )
        .expect("writes");
        assert!(read(&out).error.is_some() && read(&out).path.is_none());
        answer_call(
            "download-msi",
            Some("bad id; calc"),
            Some(("1.0", "")),
            &out,
        )
        .expect("writes");
        assert!(read(&out).error.is_some());
        // Only a file directly in a `download-` folder of FusionPC's temporary folder is taken.
        let base = std::env::temp_dir().join("FusionPC");
        assert!(in_download_folder(
            &base.join("download-1-2").join("VLC.msi")
        ));
        assert!(!in_download_folder(&base.join("winget-1.json")));
        assert!(!in_download_folder(&base.join("other").join("VLC.msi")));
        assert!(!in_download_folder(
            &base.join("download-1").join("x").join("VLC.msi")
        ));
        assert!(!in_download_folder(Path::new(
            r"C:\Windows\download-1\evil.msi"
        )));
        // A folder the helper makes is one it accepts. Another update's fresh download is kept;
        // a day-old one is cleared at normal rights, with what is in it, and as administrator
        // nothing in the person's folders is removed.
        // In a folder of the test's own, so no real download is touched.
        let own = TempDir::new();
        let base = own.path();
        let folder = download_folder_in(base).expect("made");
        std::fs::write(folder.join("p.msi"), b"x").expect("written");
        assert!(in_download_folder_of(base, &folder.join("p.msi")));
        let next = download_folder_in(base).expect("made");
        assert!(folder.exists(), "another update's download is kept");
        let later = std::time::SystemTime::now() + STALE_DOWNLOAD * 2;
        clear_stale_downloads(base, later);
        assert_eq!(folder.exists(), elevated());
        assert_eq!(next.exists(), elevated());
    }

    #[test]
    fn an_update_for_everyone_without_a_helper_installs_nothing() {
        // The test binary has no fusionpc-cli.exe beside it (or, as administrator, the helper
        // refuses): the download is never made, so nothing is installed.
        assert!(update_for_everyone("VideoLAN.VLC", "3.0.24", "").is_err());
        assert!(update_for_everyone("VideoLAN.VLC", "3.0.24", "winget").is_err());
    }

    #[test]
    fn why_the_update_for_everyone_failed_keeps_the_command_to_copy() {
        let winget = format!(
            "Windows Installer failed. {}winget upgrade --id ArtCraft.PdfCraft --exact",
            fusionpc_win::winget::RUN_AS_ADMIN
        );
        let both = with_reason(&winget, "the version installed now is not signed");
        assert_eq!(
            fusionpc_win::winget::admin_command(&both),
            Some("winget upgrade --id ArtCraft.PdfCraft --exact")
        );
        assert!(both.ends_with(
            "could not install it for everyone itself: the version installed now is not signed."
        ));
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
