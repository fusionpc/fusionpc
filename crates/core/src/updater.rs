//! Software updater: programs with a newer version available, through Windows Package Manager
//! (WinGet's COM interface) when it is installed. FusionPC never downloads an installer itself;
//! WinGet fetches from its own `winget` source.
//!
//! Listing asks WinGet which installed programs it matches to its catalog and which of those have
//! a newer version (what `winget upgrade` shows), and from which catalog. Updating asks WinGet to
//! update exactly one package, by an id that looks like a package id, silently. "Update all" takes
//! every update but the Microsoft Store's, which the Store updates itself.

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
    /// The catalog the newer version comes from (`winget`, `msstore`); empty when WinGet did not say.
    pub source: String,
}

/// The Microsoft Store's catalog, as WinGet names it.
pub const STORE: &str = "msstore";

impl Update {
    /// Whether the newer version comes from the Microsoft Store, which updates its apps itself.
    pub fn from_store(&self) -> bool {
        self.source.eq_ignore_ascii_case(STORE)
    }
}

/// What "Update all" updates: every update but the Store's.
pub fn update_all(list: &[Update]) -> Vec<Update> {
    list.iter().filter(|u| !u.from_store()).cloned().collect()
}

/// The review before updating: a line per program, with its version now and the new one.
pub fn review_lines(list: &[Update]) -> Vec<String> {
    list.iter()
        .map(|u| format!("{}: {} \u{2192} {}", u.name, u.version, u.available))
        .collect()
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
                source: p.source.unwrap_or_default(),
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

/// The last updates: a headline with how many worked, then a line for each program with whether
/// it failed (one program alone has only its failure, as the headline names it).
pub fn done_lines(done: &[(String, Result<(), String>)]) -> (Option<String>, Vec<(String, bool)>) {
    let all = done.len();
    let worked = done.iter().filter(|(_, r)| r.is_ok()).count();
    let headline = match (worked, all) {
        (_, 0) | (0, 1) => None,
        (1, 1) => done.first().map(|(name, _)| format!("Updated {name}.")),
        (0, _) => Some("No program could be updated.".to_string()),
        (w, a) if w == a => Some(format!("Updated all {a} programs.")),
        (w, a) => Some(format!("Updated {w} of {a} programs.")),
    };
    let lines = done
        .iter()
        .filter(|(_, r)| all > 1 || r.is_err())
        .map(|(name, r)| match r {
            Ok(()) => (format!("{name}: updated."), false),
            Err(why) => (format!("{name}: {why}"), true),
        })
        .collect();
    (headline, lines)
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
            source: update.map(|_| "winget".to_string()),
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
    fn each_update_says_its_catalog_and_update_all_leaves_the_store_out() {
        let mut store = program("9NBLGGH5R558", "Microsoft To Do", Some("2.1"));
        store.source = Some("msstore".into());
        let mut unknown = program("Zoom.Zoom", "Zoom", Some("6.0"));
        unknown.source = None;
        let list = updates(vec![
            program("Mozilla.Firefox", "Mozilla Firefox", Some("132.0")),
            store,
            unknown,
        ]);
        let sources: Vec<&str> = list.iter().map(|u| u.source.as_str()).collect();
        assert_eq!(
            sources,
            ["msstore", "winget", ""],
            "by name, as WinGet said"
        );
        assert!(list[0].from_store() && !list[1].from_store() && !list[2].from_store());
        let every = update_all(&list);
        let all: Vec<&str> = every.iter().map(|u| u.id.as_str()).collect();
        assert_eq!(all, ["Mozilla.Firefox", "Zoom.Zoom"]);
        assert_eq!(
            review_lines(&list[1..2]),
            ["Mozilla Firefox: 1.0 \u{2192} 132.0"]
        );
    }

    #[test]
    fn each_program_has_a_result_and_the_headline_counts_them() {
        let ok = |name: &str| (name.to_string(), Ok(()));
        let failed = |name: &str| (name.to_string(), Err("busy".to_string()));
        assert_eq!(done_lines(&[]), (None, vec![]));
        assert_eq!(
            done_lines(&[ok("Firefox")]),
            (Some("Updated Firefox.".into()), vec![])
        );
        assert_eq!(
            done_lines(&[failed("Zoom")]),
            (None, vec![("Zoom: busy".into(), true)])
        );
        assert_eq!(
            done_lines(&[ok("Firefox"), failed("Zoom"), ok("7-Zip")]),
            (
                Some("Updated 2 of 3 programs.".into()),
                vec![
                    ("Firefox: updated.".into(), false),
                    ("Zoom: busy".into(), true),
                    ("7-Zip: updated.".into(), false)
                ]
            )
        );
        assert_eq!(
            done_lines(&[ok("A"), ok("B")]).0.as_deref(),
            Some("Updated all 2 programs.")
        );
        assert_eq!(
            done_lines(&[failed("A"), failed("B")]).0.as_deref(),
            Some("No program could be updated.")
        );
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
