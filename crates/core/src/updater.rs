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

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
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

/// What "Update all" updates: every update whose catalog WinGet named, but the Store's.
pub fn update_all(list: &[Update]) -> Vec<Update> {
    list.iter()
        .filter(|u| !u.source.is_empty() && !u.from_store())
        .cloned()
        .collect()
}

/// What "Update all" leaves out: the Store's updates, and those whose catalog WinGet did not name
/// (which can still be updated one by one).
pub fn left_out(list: &[Update]) -> (usize, usize) {
    let store = list.iter().filter(|u| u.from_store()).count();
    let unnamed = list.iter().filter(|u| u.source.is_empty()).count();
    (store, unnamed)
}

/// What the Update button updates of the selected updates (`chosen`): all but the Store's, which
/// the run would refuse, and the line saying they were left out, if any were.
pub fn selected_updates(chosen: &[Update]) -> (Vec<Update>, Vec<String>) {
    let (store, rest): (Vec<Update>, Vec<Update>) =
        chosen.iter().cloned().partition(Update::from_store);
    let left_out = store_line(store.len()).into_iter().collect();
    (rest, left_out)
}

/// The line saying `store` apps from the Microsoft Store were left out; `None` for none.
fn store_line(store: usize) -> Option<String> {
    (store > 0).then(|| {
        format!(
            "{} from the Microsoft Store {} left out: the Store updates its apps itself.",
            crate::describe::plural(store, "app", "apps"),
            if store == 1 { "is" } else { "are" }
        )
    })
}

/// The lines saying what "Update all" left out, if anything.
pub fn left_out_lines(list: &[Update]) -> Vec<String> {
    let (store, unnamed) = left_out(list);
    let mut lines: Vec<String> = store_line(store).into_iter().collect();
    if unnamed > 0 {
        lines.push(format!(
            "{} {} left out: WinGet did not say which catalog the newer version comes from. \
             Select {} to update {} on its own.",
            crate::describe::plural(unnamed, "program", "programs"),
            if unnamed == 1 { "is" } else { "are" },
            if unnamed == 1 { "it" } else { "each" },
            if unnamed == 1 { "it" } else { "one" },
        ));
    }
    lines
}

/// The review before updating: a line per program, with its version now and the new one.
pub fn review_lines(list: &[Update]) -> Vec<String> {
    list.iter()
        .map(|u| {
            let from = if u.source.is_empty() {
                String::new()
            } else {
                format!(" (from {})", u.source)
            };
            format!("{}: {} \u{2192} {}{from}", u.name, u.version, u.available)
        })
        .collect()
}

/// A version as WinGet's manifests write them: it starts with a letter or digit and continues
/// with letters, digits, spaces and `. + - _ ( )`, like `133.0.3` or `2.0 (stable)`. No quote or
/// backslash, so it stays one argument inside quotes.
pub fn valid_version(version: &str) -> bool {
    version
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric())
        && version.len() <= 128
        && version.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-' | b'_' | b' ' | b'(' | b')')
        })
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
    // The programs in the update's way are named first, as for a reviewed update; the name comes
    // from WinGet's list of updates (none found: the update goes ahead as before).
    let offered = list().unwrap_or_default();
    if let Some(update) = offered.iter().find(|u| u.id.eq_ignore_ascii_case(id))
        && let Some(why) = in_use(update)
    {
        return Err(io::Error::other(why));
    }
    upgrade_with(id, &crate::winget::upgrade)
}

/// Updates a program the person reviewed, only while WinGet still offers what the review showed:
/// the same version from the same catalog, and not from the Store. WinGet is asked again just
/// before, so a version that came out since, or a catalog that changed, stops it. Minutes.
pub fn upgrade_reviewed(update: &Update) -> io::Result<()> {
    upgrade_reviewed_with(update, &|| list().map_err(|e| e.to_string()), &|u| {
        // A program that runs from the folder the update replaces makes its installer cancel
        // (Git's, while Git Bash is open, ends with code 1 and says nothing more): say which one.
        if let Some(why) = in_use(u) {
            return Err(why);
        }
        crate::winget::upgrade_to(&u.id, &u.available, &u.source)
    })
    .map_err(io::Error::other)
}

/// Why `update` cannot go ahead now: the programs running from the folder it is installed in.
/// `None` when none run, or when the folder or the running programs cannot be told.
fn in_use(update: &Update) -> Option<String> {
    let programs =
        crate::uninstall::list(&crate::registry::SystemRegistry, &crate::scan::system_env);
    let folder = install_folder(&update.name, &programs)?;
    let running = fusionpc_win::process_paths().ok()?;
    in_use_message(
        &update.name,
        &running_from(&folder, &running, std::process::id()),
    )
}

/// The folder a program WinGet names `name` is installed in, from its uninstall entry: the entry
/// named the same, or that name and more ("7-Zip" is "7-Zip 26.06 (x64 edition)"). `None` when
/// no entry, or entries in different folders, match.
pub fn install_folder(name: &str, programs: &[crate::uninstall::Program]) -> Option<PathBuf> {
    let name = name.trim().to_lowercase();
    if name.is_empty() {
        return None;
    }
    let mut folders = programs
        .iter()
        .filter(|p| {
            let entry = p.name.trim().to_lowercase();
            entry == name || entry.starts_with(&format!("{name} "))
        })
        .filter_map(|p| p.location.clone())
        .filter(|l| !l.as_os_str().is_empty());
    let first = folders.next()?;
    let key = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_lowercase();
    folders
        .all(|other| key(&other) == key(&first))
        .then_some(first)
}

/// The file names (`bash.exe`) of the programs in `running` (id, name, full path) that run from
/// `folder` or a folder inside it, once each and sorted; `own` (this process) is left out.
pub fn running_from(folder: &Path, running: &[(u32, String, PathBuf)], own: u32) -> Vec<String> {
    let base = format!("{}\\", comparable(folder));
    let mut names: Vec<String> = running
        .iter()
        .filter(|(pid, _, path)| *pid != own && comparable(path).starts_with(&base))
        .map(|(_, name, _)| name.clone())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// A path as Windows compares it: lower case, backslashes, `.` and `..` worked out from the text
/// alone (`C:\Program Files\Git\..\Git\` is `c:\program files\git`), no trailing backslash. `..`
/// never climbs above the root: the drive, or a network share's `\\server\share`.
fn comparable(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let share = text.starts_with("\\\\");
    let root = if share { 2 } else { 1 };
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.len() > root {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("\\");
    if share {
        format!("\\\\{joined}")
    } else {
        joined
    }
}

/// What to tell the person when `users` run from the program's folder; `None` when none do.
pub fn in_use_message(program: &str, users: &[String]) -> Option<String> {
    let (last, rest) = users.split_last()?;
    let named = if rest.is_empty() {
        last.clone()
    } else {
        format!("{} and {last}", rest.join(", "))
    };
    let them = if rest.is_empty() { "it" } else { "them" };
    Some(format!(
        "{program} is in use by {named}, so its installer cannot replace its files. Close {them} \
         and update again."
    ))
}

/// `upgrade_reviewed`, with the listing and the updating passed in (so tests update nothing).
fn upgrade_reviewed_with(
    update: &Update,
    offered: &dyn Fn() -> Result<Vec<Update>, String>,
    upgrade: &dyn Fn(&Update) -> Result<(), String>,
) -> Result<(), String> {
    still_as_reviewed(update, &offered()?)?;
    if !valid_id(&update.id) || !crate::winget::exact_target(&update.available, &update.source) {
        return Err(format!(
            "{:?} is not a package FusionPC can update",
            update.id
        ));
    }
    // The reviewed version and catalog go to WinGet too, so a version that comes out between
    // this check and WinGet's own choice is never the one installed.
    upgrade(update)
}

/// Whether WinGet still offers what the review showed for this program; why not when it does not.
pub fn still_as_reviewed(reviewed: &Update, now: &[Update]) -> Result<(), String> {
    let Some(now) = now.iter().find(|u| u.id.eq_ignore_ascii_case(&reviewed.id)) else {
        return Err("No newer version is waiting any more; nothing was changed.".into());
    };
    if now.from_store() {
        return Err("The Microsoft Store updates this app itself; nothing was changed.".into());
    }
    // Both unnamed is allowed: such a program is updated only one by one, never by Update all.
    if !now.source.eq_ignore_ascii_case(&reviewed.source) {
        return Err(format!(
            "The newer version now comes from {}, not {} as reviewed; nothing was changed.",
            catalog_name(&now.source),
            catalog_name(&reviewed.source)
        ));
    }
    if now.available != reviewed.available {
        return Err(format!(
            "Version {} came out since the review showed {}; check again before updating.",
            now.available, reviewed.available
        ));
    }
    Ok(())
}

/// A catalog as the person reads it.
fn catalog_name(source: &str) -> &str {
    if source.is_empty() {
        "a catalog WinGet did not name"
    } else {
        source
    }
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
/// Whether WinGet's answer is a failure Repair WinGet may fix: WinGet missing or not answering,
/// but not the refusal of a FusionPC running as administrator, which a repair cannot change.
pub fn winget_may_need_repair(list: &Result<Vec<Update>, String>) -> bool {
    matches!(list, Err(why) if !why.contains("administrator"))
}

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
/// it failed (one program alone has only its failure, as the headline names it). `planned` is how
/// many the person chose; a run stopped before the end says how many it never reached.
pub fn done_lines(
    done: &[(String, Result<(), String>)],
    planned: usize,
) -> (Option<String>, Vec<(String, bool)>) {
    let all = done.len();
    let worked = done.iter().filter(|(_, r)| r.is_ok()).count();
    let skipped = planned.saturating_sub(all);
    let headline = if skipped > 0 {
        Some(format!(
            "Stopped: updated {worked} of {planned} programs; {} not tried.",
            skipped
        ))
    } else {
        match (worked, all) {
            (_, 0) | (0, 1) => None,
            (1, 1) => done.first().map(|(name, _)| format!("Updated {name}.")),
            (0, _) => Some("No program could be updated.".to_string()),
            (w, a) if w == a => Some(format!("Updated all {a} programs.")),
            (w, a) => Some(format!("Updated {w} of {a} programs.")),
        }
    };
    let lines = done
        .iter()
        .filter(|(_, r)| all > 1 || skipped > 0 || r.is_err())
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
    fn repair_winget_is_offered_when_winget_fails_but_not_for_the_administrator_refusal() {
        assert!(winget_may_need_repair(&Err(
            "WinGet is not installed".into()
        )));
        assert!(winget_may_need_repair(&Err("Class not registered".into())));
        assert!(!winget_may_need_repair(&Err(
            "WinGet does not answer programs running as administrator".into()
        )));
        assert!(!winget_may_need_repair(&Ok(Vec::new())));
    }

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
        assert_eq!(
            all,
            ["Mozilla.Firefox"],
            "the Store's and an unnamed catalog are left out"
        );
        assert_eq!(left_out(&list), (1, 1));
        let said = left_out_lines(&list);
        assert_eq!(said.len(), 2);
        assert!(
            said[0].contains("1 app from the Microsoft Store"),
            "{said:?}"
        );
        assert!(said[1].contains("1 program is left out"), "{said:?}");
        assert!(left_out_lines(&list[1..2]).is_empty());
        assert_eq!(
            review_lines(&list[1..2]),
            ["Mozilla Firefox: 1.0 \u{2192} 132.0 (from winget)"]
        );
        // Selected by hand: the Store's is left out and said so; an unnamed catalog stays, as it
        // can be updated one by one.
        let (chosen, said) = selected_updates(&list);
        let ids: Vec<&str> = chosen.iter().map(|u| u.id.as_str()).collect();
        assert_eq!(ids, ["Mozilla.Firefox", "Zoom.Zoom"]);
        assert_eq!(said.len(), 1);
        assert!(
            said[0].contains("1 app from the Microsoft Store"),
            "{said:?}"
        );
        let (chosen, said) = selected_updates(&list[1..]);
        assert_eq!(chosen.len(), 2);
        assert!(said.is_empty());
    }

    #[test]
    fn each_program_has_a_result_and_the_headline_counts_them() {
        let ok = |name: &str| (name.to_string(), Ok(()));
        let failed = |name: &str| (name.to_string(), Err("busy".to_string()));
        let done_lines =
            |done: &[(String, Result<(), String>)]| super::done_lines(done, done.len());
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
    fn a_stopped_run_says_how_many_it_never_tried() {
        let ok = |name: &str| (name.to_string(), Ok(()));
        let (headline, lines) = done_lines(&[ok("A"), ok("B")], 5);
        assert_eq!(
            headline.as_deref(),
            Some("Stopped: updated 2 of 5 programs; 3 not tried.")
        );
        assert_eq!(lines.len(), 2);
        assert_eq!(
            done_lines(&[], 2).0.as_deref(),
            Some("Stopped: updated 0 of 2 programs; 2 not tried.")
        );
        // One program done before the stop still says which one.
        assert_eq!(
            done_lines(&[ok("Firefox")], 3),
            (
                Some("Stopped: updated 1 of 3 programs; 2 not tried.".into()),
                vec![("Firefox: updated.".into(), false)]
            )
        );
    }

    #[test]
    fn an_update_goes_ahead_only_as_it_was_reviewed() {
        let reviewed = Update {
            name: "Mozilla Firefox".into(),
            id: "Mozilla.Firefox".into(),
            version: "131.0".into(),
            available: "132.0".into(),
            source: "winget".into(),
        };
        let same = vec![reviewed.clone()];
        assert_eq!(still_as_reviewed(&reviewed, &same), Ok(()));
        let newer = vec![Update {
            available: "133.0".into(),
            ..reviewed.clone()
        }];
        assert!(
            still_as_reviewed(&reviewed, &newer)
                .unwrap_err()
                .contains("133.0")
        );
        let store = vec![Update {
            source: STORE.into(),
            ..reviewed.clone()
        }];
        assert!(
            still_as_reviewed(&reviewed, &store)
                .unwrap_err()
                .contains("Store")
        );
        let unnamed = vec![Update {
            source: String::new(),
            ..reviewed.clone()
        }];
        assert!(
            still_as_reviewed(&reviewed, &unnamed)
                .unwrap_err()
                .contains("did not name")
        );
        // A program WinGet names no catalog for can still be updated on its own, as Update all's
        // note says, while WinGet still names none.
        let reviewed_unnamed = Update {
            source: String::new(),
            ..reviewed.clone()
        };
        assert_eq!(still_as_reviewed(&reviewed_unnamed, &unnamed), Ok(()));
        assert!(still_as_reviewed(&reviewed_unnamed, &same).is_err());
        assert!(
            still_as_reviewed(&reviewed, &[])
                .unwrap_err()
                .contains("any more")
        );
        // Only when it still matches does WinGet update it, and to exactly the reviewed version
        // from the reviewed catalog (the review of PR #8).
        let called = RefCell::new(Vec::new());
        let upgrade = |u: &Update| {
            called
                .borrow_mut()
                .push(format!("{} {} {}", u.id, u.available, u.source));
            Ok(())
        };
        assert!(upgrade_reviewed_with(&reviewed, &|| Ok(newer.clone()), &upgrade).is_err());
        assert!(called.borrow().is_empty(), "nothing updated");
        assert_eq!(
            upgrade_reviewed_with(&reviewed, &|| Ok(same.clone()), &upgrade),
            Ok(())
        );
        assert_eq!(
            called.into_inner(),
            [format!(
                "Mozilla.Firefox {} {}",
                reviewed.available, reviewed.source
            )]
        );
        assert_eq!(
            upgrade_reviewed_with(&reviewed, &|| Err("offline".into()), &|_| Ok(())),
            Err("offline".into())
        );
    }

    #[test]
    fn an_update_says_which_programs_keep_it_from_replacing_files() {
        use crate::uninstall::Program;
        let entry = |name: &str, location: Option<&str>| Program {
            name: name.into(),
            location: location.map(PathBuf::from),
            ..Program::default()
        };
        let programs = vec![
            entry("Git", Some(r"C:\Program Files\Git\")),
            entry(
                "7-Zip 26.06 (x64 edition)",
                Some(r"C:\Program Files\7-Zip\"),
            ),
            entry("Gitter", Some(r"C:\Gitter")),
            entry("No Folder", None),
        ];
        assert_eq!(
            install_folder("Git", &programs),
            Some(PathBuf::from(r"C:\Program Files\Git\"))
        );
        assert!(
            install_folder("7-Zip", &programs).is_some(),
            "the name and more"
        );
        assert_eq!(install_folder("No Folder", &programs), None);
        assert_eq!(install_folder("Firefox", &programs), None);
        assert_eq!(install_folder("", &programs), None);
        // Two entries of the name in different folders: none is chosen.
        let twice = vec![entry("Tool", Some(r"C:\A")), entry("Tool", Some(r"C:\B"))];
        assert_eq!(install_folder("Tool", &twice), None);

        let running = vec![
            (
                10,
                "bash.exe".to_string(),
                PathBuf::from(r"C:\Program Files\Git\usr\bin\bash.exe"),
            ),
            (
                11,
                "bash.exe".to_string(),
                PathBuf::from(r"C:\PROGRAM FILES\GIT\bin\bash.exe"),
            ),
            (
                12,
                "git.exe".to_string(),
                PathBuf::from(r"C:\Program Files\Git\cmd\git.exe"),
            ),
            (
                13,
                "gitk.exe".to_string(),
                PathBuf::from(r"C:\Program Files\Gitter\gitk.exe"),
            ),
            (
                14,
                "fusionpc.exe".to_string(),
                PathBuf::from(r"C:\Program Files\Git\fusionpc.exe"),
            ),
        ];
        let folder = Path::new(r"C:\Program Files\Git\");
        assert_eq!(running_from(folder, &running, 14), ["bash.exe", "git.exe"]);
        // A folder or a program path written with `.` and `..` is the same place.
        let roundabout = Path::new(r"C:\Program Files\Git\..\Git\.");
        assert_eq!(
            running_from(roundabout, &running, 14),
            ["bash.exe", "git.exe"]
        );
        let via = vec![(
            20,
            "bash.exe".to_string(),
            PathBuf::from(r"C:\Program Files\Git\bin\..\usr\bin\bash.exe"),
        )];
        assert_eq!(running_from(folder, &via, 0), ["bash.exe"]);
        // `..` never climbs above the drive, and a neighbour with the same start is not inside.
        assert_eq!(comparable(Path::new(r"C:\..\..\Git")), r"c:\git");
        // Nor above a network share: `\\server\share\..\Git` is `\\server\share\git`, so a
        // program in `\\server\Git` is not inside it.
        assert_eq!(
            comparable(Path::new(r"\\server\share\..\Git")),
            r"\\server\share\git"
        );
        let elsewhere = vec![(
            30,
            "bash.exe".to_string(),
            PathBuf::from(r"\\server\Git\bash.exe"),
        )];
        assert!(running_from(Path::new(r"\\server\share\..\Git"), &elsewhere, 0).is_empty());
        let inside = vec![(
            31,
            "bash.exe".to_string(),
            PathBuf::from(r"\\SERVER\share\Git\bin\bash.exe"),
        )];
        assert_eq!(
            running_from(Path::new(r"\\server\share\..\Git"), &inside, 0),
            ["bash.exe"]
        );
        assert!(running_from(Path::new(r"C:\Program Files\Gi"), &running, 0).is_empty());
        // Not installed: nothing to name, and the update goes ahead as before.
        assert_eq!(
            in_use(&Update {
                name: "FusionPC No Such Program".into(),
                ..Update::default()
            }),
            None
        );
        assert!(running_from(Path::new(r"C:\Program Files\7-Zip"), &running, 0).is_empty());

        assert_eq!(in_use_message("Git", &[]), None);
        assert_eq!(
            in_use_message("Git", &["bash.exe".into()]).as_deref(),
            Some(
                "Git is in use by bash.exe, so its installer cannot replace its files. Close it \
                 and update again."
            )
        );
        let three = ["a.exe".to_string(), "b.exe".into(), "c.exe".into()];
        assert!(
            in_use_message("Git", &three)
                .is_some_and(|m| m.contains("a.exe, b.exe and c.exe") && m.contains("Close them"))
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
