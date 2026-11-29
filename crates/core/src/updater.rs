//! Software updater: programs with a newer version available, through Windows Package Manager
//! (WinGet's COM interface) when it is installed. FusionPC never downloads an installer itself;
//! WinGet fetches from its own `winget` source.
//!
//! Listing asks WinGet which installed programs it matches to its catalog and which of those have
//! a newer version (what `winget upgrade` shows). Updating asks WinGet to update exactly one
//! package, by an id that looks like a package id, silently.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use fusionpc_win::winget::Installed;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Update {
    pub name: String,
    pub id: String,
    pub version: String,
    pub available: String,
    pub source: String,
}

/// Package ids start with a letter or digit and continue with letters, digits and `. + - _`, like `Mozilla.Firefox` or `7zip.7zip`.
pub fn valid_id(id: &str) -> bool {
    id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && id.len() <= 120
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-' | b'_'))
}

/// Programs that have a newer version available. Seconds; read-only.
pub fn list() -> io::Result<Vec<Update>> {
    crate::winget::installed()
        .map(updates)
        .map_err(io::Error::other)
}

/// The installed programs WinGet has a newer version of, by name.
fn updates(installed: Vec<Installed>) -> Vec<Update> {
    let mut list: Vec<Update> = installed
        .into_iter()
        .filter(|p| valid_id(&p.id))
        .filter_map(|p| {
            Some(Update {
                available: p.update?,
                name: p.name,
                id: p.id,
                version: p.version,
                source: "winget".into(),
            })
        })
        .collect();
    list.sort_by_key(|u| u.name.to_lowercase());
    list
}

/// The installed packages winget recognises, however each was installed: their ids in lower case
/// (winget ids ignore case), each with the name Windows lists the program under. Packages winget
/// only knows by a local id (`MSIX\…`, `ARP\…`) are left out. Asks WinGet's COM interface, not
/// `winget.exe`. Seconds; read-only.
pub fn installed_ids() -> io::Result<std::collections::BTreeMap<String, String>> {
    crate::winget::installed()
        .map(winget_ids)
        .map_err(io::Error::other)
}

/// What is installed and what has a newer version, from one WinGet call: the installed ids as
/// [`installed_ids`] gives them, and the newer version of each that has one, by the same ids.
pub type OnPc = (
    std::collections::BTreeMap<String, String>,
    std::collections::BTreeMap<String, String>,
);

/// [`OnPc`] for this PC. Seconds; read-only.
pub fn on_pc() -> io::Result<OnPc> {
    crate::winget::installed()
        .map(|installed| {
            let newer = updates(installed.clone())
                .into_iter()
                .map(|u| (u.id.to_lowercase(), u.available))
                .collect();
            (winget_ids(installed), newer)
        })
        .map_err(io::Error::other)
}

/// The programs WinGet matched to its catalog, by lower-case id, with their names.
fn winget_ids(installed: Vec<Installed>) -> std::collections::BTreeMap<String, String> {
    installed
        .into_iter()
        .filter(|p| valid_id(&p.id))
        .map(|p| (p.id.to_lowercase(), p.name))
        .collect()
}

/// `%APPDATA%\FusionPC\winget-last.json`, if `APPDATA` is known: WinGet's last [`OnPc`], kept so
/// the app can show what is on this PC at once while WinGet is asked again (seconds).
pub fn last_answer_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(base)
            .join("FusionPC")
            .join("winget-last.json"),
    )
}

#[derive(Serialize, Deserialize)]
struct LastAnswer {
    installed: BTreeMap<String, String>,
    newer: BTreeMap<String, String>,
}

/// The answer [`save_last_answer`] kept; `None` when there is none or it cannot be read (it is only
/// a head start, WinGet's new answer replaces it).
pub fn read_last_answer(path: &Path) -> Option<OnPc> {
    let text = std::fs::read_to_string(path).ok()?;
    let last: LastAnswer = serde_json::from_str(&text).ok()?;
    Some((last.installed, last.newer))
}

/// Keeps WinGet's answer for the next start.
pub fn save_last_answer(path: &Path, answer: &OnPc) -> io::Result<()> {
    let last = LastAnswer {
        installed: answer.0.clone(),
        newer: answer.1.clone(),
    };
    let text = serde_json::to_string(&last).map_err(io::Error::other)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path)
}

/// Updates one program by its package id. Minutes.
pub fn upgrade(id: &str) -> io::Result<()> {
    upgrade_with(id, &crate::winget::upgrade)
}

/// `upgrade`, with the call that does the updating passed in (so tests update nothing).
fn upgrade_with(id: &str, updater: &dyn Fn(&str) -> Result<(), String>) -> io::Result<()> {
    if !valid_id(id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{id:?} is not a package id"),
        ));
    }
    updater(id).map_err(io::Error::other)
}

/// The line over the list: still asking, why WinGet did not answer, or how many have a newer
/// version.
pub fn status_line(list: Option<&Result<Vec<Update>, String>>) -> String {
    match list {
        None => "Asking winget what has a newer version\u{2026}".into(),
        Some(Err(why)) if why.contains("is not installed") => {
            "Windows Package Manager (winget) is not installed. Get \"App Installer\" from the Microsoft Store to use this page.".into()
        }
        Some(Err(why)) if why.contains("administrator") => {
            "winget does not answer programs running as administrator. Open FusionPC without administrator rights to see updates.".into()
        }
        Some(Err(why)) => format!("winget did not answer: {why}"),
        Some(Ok(list)) if list.is_empty() => "Everything winget knows about is up to date.".into(),
        Some(Ok(list)) => format!(
            "{} {} a newer version.",
            list.len(),
            if list.len() == 1 {
                "program has"
            } else {
                "programs have"
            }
        ),
    }
}

/// The line about the last updates: how many worked, then each that did not.
pub fn done_lines(done: &[(String, Result<(), String>)]) -> (Option<String>, Vec<String>) {
    let worked: Vec<&str> = done
        .iter()
        .filter(|(_, r)| r.is_ok())
        .map(|(n, _)| n.as_str())
        .collect();
    let headline = match worked.len() {
        0 => None,
        1 => Some(format!("Updated {}.", worked[0])),
        n => Some(format!("Updated {n} programs.")),
    };
    let failed = done
        .iter()
        .filter_map(|(name, r)| r.as_ref().err().map(|why| format!("{name}: {why}")))
        .collect();
    (headline, failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::cell::RefCell;

    #[test]
    fn the_last_answer_comes_back() {
        let dir = TempDir::new();
        let path = dir.path().join("sub").join("winget-last.json");
        assert_eq!(read_last_answer(&path), None);
        let answer: OnPc = (
            BTreeMap::from([("mozilla.firefox".into(), "Mozilla Firefox".into())]),
            BTreeMap::from([("mozilla.firefox".into(), "145.0".into())]),
        );
        save_last_answer(&path, &answer).expect("save");
        assert_eq!(read_last_answer(&path), Some(answer));
        std::fs::write(&path, "not json").expect("write");
        assert_eq!(read_last_answer(&path), None);
    }

    fn program(id: &str, name: &str, update: Option<&str>) -> Installed {
        Installed {
            id: id.into(),
            name: name.into(),
            version: "1.0".into(),
            update: update.map(String::from),
        }
    }

    #[test]
    fn installed_ids_are_the_winget_ones_and_local_ids_are_left_out() {
        let ids = winget_ids(vec![
            program("Brave.Brave", "Brave", None),
            program("MSIX\\NotepadPlusPlus_1.0.0.0_neutral", "Notepad++", None),
            program(
                "ARP\\Machine\\X64\\{6F320B93}",
                "Visual Studio Installer",
                None,
            ),
            program("7zip.7zip", "7-Zip 26.05 (x64)", None),
        ]);
        assert_eq!(ids.keys().collect::<Vec<_>>(), ["7zip.7zip", "brave.brave"]);
        assert_eq!(ids["7zip.7zip"], "7-Zip 26.05 (x64)");
    }

    #[test]
    fn only_programs_with_a_newer_version_are_updates() {
        let list = updates(vec![
            program("Mozilla.Firefox", "Mozilla Firefox", Some("132.0")),
            program("7zip.7zip", "7-Zip", None),
            program("ARP\\Machine\\X64\\Thing", "Thing", Some("2.0")),
            program("Brave.Brave", "brave", Some("157.0")),
        ]);
        let ids: Vec<&str> = list.iter().map(|u| u.id.as_str()).collect();
        assert_eq!(ids, ["Brave.Brave", "Mozilla.Firefox"], "by name");
        assert_eq!(list[1].version, "1.0");
        assert_eq!(list[1].available, "132.0");
        assert_eq!(list[1].source, "winget");
    }

    #[test]
    fn ids_are_checked_exactly_before_winget_is_asked() {
        assert!(valid_id("Mozilla.Firefox") && valid_id("7zip.7zip") && valid_id("Foo_Bar-1.2+x"));
        let asked = RefCell::new(Vec::new());
        let updater = |id: &str| {
            asked.borrow_mut().push(id.to_string());
            Ok(())
        };
        for bad in [
            "", "-x", ".x", "+x", "a b", "a;b", "a&b", "a|b", "\"x\"", "x$(y)", "a/b", "..", "a\nb",
        ] {
            assert!(!valid_id(bad), "{bad:?}");
            assert!(upgrade_with(bad, &updater).is_err(), "{bad:?}");
        }
        upgrade_with("Mozilla.Firefox", &updater).expect("updated");
        assert_eq!(
            *asked.borrow(),
            ["Mozilla.Firefox"],
            "bad ids never reached WinGet"
        );
        let failed = upgrade_with("Mozilla.Firefox", &|_| {
            Err("Installer failed with exit code 1603.".into())
        })
        .expect_err("WinGet said no");
        assert_eq!(failed.to_string(), "Installer failed with exit code 1603.");
    }
}
