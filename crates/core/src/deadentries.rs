//! Dead registry entries as the Registry page shows them (`crate::regclean` finds and fixes
//! them): the scan's list with what starts selected, removing after a backup, the backups to put
//! back, and the entries kept out of future scans. Entries for all users need administrator rights.

use std::path::{Path, PathBuf};

use crate::regclean::{self, Issue, Kind, Risk};
use crate::registry::{Hive, SystemRegistry};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Busy {
    Idle,
    Scanning,
    Removing,
    Restoring,
}

/// What a backup's second button is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupAction {
    Restore,
    Delete,
}

#[derive(Clone, Debug)]
pub struct RegState {
    pub busy: Busy,
    /// The dead entries found and whether each is selected; `None` before the first scan.
    pub issues: Option<Vec<(Issue, bool)>>,
    pub asking: bool,
    pub backups: Vec<(PathBuf, u64)>,
    /// When each backup that was put back was put back (Unix seconds).
    pub put_back: Vec<(PathBuf, u64)>,
    /// The backup whose "Yes" is showing, and for what.
    pub backup_asking: Option<(PathBuf, BackupAction)>,
    /// What putting the asked-about backup back would write, for its question.
    pub restore_preview: Vec<String>,
    pub ignored: usize,
    pub note: Option<String>,
    pub problems: Vec<String>,
}

impl Default for RegState {
    fn default() -> Self {
        let mut state = RegState {
            busy: Busy::Idle,
            issues: None,
            asking: false,
            backups: Vec::new(),
            put_back: Vec::new(),
            backup_asking: None,
            restore_preview: Vec::new(),
            ignored: 0,
            note: None,
            problems: Vec::new(),
        };
        refresh_saved(&mut state);
        state
    }
}

pub fn backup_dir() -> Option<PathBuf> {
    crate::appsettings::data_dir().map(|d| d.join("registry-backups"))
}

/// Reads the list of backups and how many entries are ignored.
pub fn refresh_saved(state: &mut RegState) {
    let dir = backup_dir();
    state.backups = dir
        .as_deref()
        .map(regclean::list_all_backups)
        .unwrap_or_default();
    state.put_back = state
        .backups
        .iter()
        .filter_map(|(path, _)| Some((path.clone(), regclean::restored_at(path)?)))
        .collect();
    state.ignored = dir
        .map(|d| regclean::load_ignored(&regclean::ignore_path(&d)).map_or(0, |ids| ids.len()))
        .unwrap_or(0);
}

/// Looks for dead entries, leaving out the ignored ones. Seconds; read-only.
pub fn scan() -> Result<Vec<Issue>, String> {
    let ignored = match backup_dir() {
        Some(dir) => {
            regclean::load_ignored(&regclean::ignore_path(&dir)).map_err(|e| e.to_string())?
        }
        None => Vec::new(),
    };
    Ok(regclean::without_ignored(
        regclean::scan(
            &SystemRegistry,
            &crate::scan::system_env,
            &regclean::disk_exists,
        ),
        &ignored,
    ))
}

/// Whether an entry can be selected: entries for all users need administrator rights.
pub fn can_select(issue: &Issue, elevated: bool) -> bool {
    elevated || !issue.needs_admin()
}

/// The scan's list with its first selections: only low-risk entries this window can remove.
pub fn found(state: &mut RegState, result: Result<Vec<Issue>, String>, elevated: bool) {
    state.busy = Busy::Idle;
    match result {
        Ok(list) => {
            state.issues = Some(
                list.into_iter()
                    .map(|i| {
                        let on = i.risk() == Risk::Low && can_select(&i, elevated);
                        (i, on)
                    })
                    .collect(),
            );
        }
        Err(why) => state.problems = vec![format!("The scan did not finish: {why}")],
    }
}

/// Selects every entry this window can remove (`on`), or deselects them all.
pub fn select_all(state: &mut RegState, on: bool, elevated: bool) {
    for (issue, slot) in state.issues.iter_mut().flatten() {
        *slot = on && can_select(issue, elevated);
    }
}

/// Whether every entry this window can remove is selected (and there is at least one).
pub fn all_selected(state: &RegState, elevated: bool) -> bool {
    let mut selectable = state
        .issues
        .iter()
        .flatten()
        .filter(|(i, _)| can_select(i, elevated))
        .peekable();
    selectable.peek().is_some() && selectable.all(|(_, on)| *on)
}

pub fn selected(state: &RegState) -> Vec<Issue> {
    state
        .issues
        .iter()
        .flatten()
        .filter(|(_, on)| *on)
        .map(|(i, _)| i.clone())
        .collect()
}

/// What removing did, to show on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removed {
    pub note: String,
    pub problems: Vec<String>,
}

/// Saves a backup of the selected entries and removes them. Nothing changes if the backup fails.
pub fn remove(issues: &[Issue]) -> Removed {
    let Some(dir) = backup_dir() else {
        return Removed {
            note: "Nothing was removed.".into(),
            problems: vec!["FusionPC could not find its data folder for the backup.".into()],
        };
    };
    let report = regclean::fix_kept_safe(
        &SystemRegistry,
        issues,
        &regclean::disk_exists,
        &dir,
        std::time::SystemTime::now(),
    );
    removed_note(issues, &report)
}

pub fn removed_note(issues: &[Issue], report: &regclean::FixReport) -> Removed {
    let mut fixed = 0;
    let mut problems = Vec::new();
    for (issue, result) in issues.iter().zip(&report.results) {
        match result {
            Ok(()) => fixed += 1,
            Err(why) => problems.push(format!("{}: {why}", shown_missing(issue))),
        }
    }
    let mut note = format!("Removed {}.", count(fixed, "entry", "entries"));
    if report.backup.is_some() {
        note.push_str(" A backup was saved first; it is listed below.");
    }
    Removed { note, problems }
}

pub fn restore(backup: &Path) -> Result<String, String> {
    let loaded = regclean::load_backup(backup).map_err(|e| e.to_string())?;
    let results = regclean::restore(
        &SystemRegistry,
        &loaded,
        regclean::is_protected_backup(backup),
    );
    let note = restored_note(&results);
    if note.is_ok() {
        // Only for the backup's row; the registry is back whatever happens to the note.
        let _ = regclean::mark_restored(backup, std::time::SystemTime::now());
    }
    note
}

/// What putting a backup back did, in words: everything is back, or which values are not.
pub fn restored_note(results: &[(String, std::io::Result<()>)]) -> Result<String, String> {
    let failed: Vec<String> = results
        .iter()
        .filter_map(|(what, r)| r.as_ref().err().map(|e| format!("{what} ({e})")))
        .collect();
    match (results.len(), failed.len()) {
        (_, 0) if results.len() == 1 => Ok("The entry in this backup is back in place.".into()),
        (n, 0) => Ok(format!("All {n} entries in this backup are back in place.")),
        (n, f) => Err(format!(
            "{f} of {n} could not be put back: {}.",
            failed.join("; ")
        )),
    }
}

/// The second line of a backup's row: when it was put back, if it was, then its file name.
pub fn backup_subtitle(path: &Path, put_back: Option<u64>, now: u64, offset: i64) -> String {
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    match put_back {
        Some(at) => {
            let when = crate::lastignition::when(at, now, offset);
            let mut chars = when.chars();
            let when = match chars.next() {
                Some(first) => format!("{}{}", first.to_lowercase(), chars.as_str()),
                None => when,
            };
            format!("Put back {when} \u{b7} {name}")
        }
        None => name,
    }
}

/// Each value restoring `backup` would write, for the question (at most [`PREVIEW_LINES`]).
pub fn restore_preview(backup: &Path) -> Vec<String> {
    match regclean::load_backup(backup) {
        Ok(loaded) => {
            let mut lines =
                regclean::restore_preview(&loaded, regclean::is_protected_backup(backup));
            if lines.len() > PREVIEW_LINES {
                let more = lines.len() - PREVIEW_LINES;
                lines.truncate(PREVIEW_LINES);
                lines.push(format!("and {} more.", count(more, "value", "values")));
            }
            lines
        }
        Err(e) => vec![format!("The backup cannot be read: {e}")],
    }
}

/// How many values the restore question lists before "and N more".
pub const PREVIEW_LINES: usize = 40;

pub fn delete_backup(backup: &Path) -> Result<(), String> {
    let dir = backup_dir().ok_or("FusionPC could not find its data folder.")?;
    regclean::delete_backup(&regclean::folder_of_backup(&dir, backup), backup)
        .map_err(|e| e.to_string())
}

/// Keeps this entry out of future scans.
pub fn ignore(issue: &Issue) -> Result<(), String> {
    let dir = backup_dir().ok_or("FusionPC could not find its data folder.")?;
    let file = regclean::ignore_path(&dir);
    let mut ids = regclean::load_ignored(&file).map_err(|e| e.to_string())?;
    let id = regclean::issue_id(issue);
    if !ids.contains(&id) {
        ids.push(id);
    }
    regclean::save_ignored(&file, &ids).map_err(|e| e.to_string())
}

pub fn clear_ignored() -> Result<(), String> {
    let dir = backup_dir().ok_or("FusionPC could not find its data folder.")?;
    regclean::save_ignored(&regclean::ignore_path(&dir), &[]).map_err(|e| e.to_string())
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What is gone, in words: the missing file, or the program for settings it left.
pub fn shown_missing(issue: &Issue) -> String {
    match issue.kind {
        Kind::EmptyKey => "An empty key".into(),
        Kind::LeftoverKey => format!("Left by {}", issue.missing),
        _ => issue.missing.clone(),
    }
}

/// What is gone, short enough for a table column: a missing file by its name alone (the whole
/// path is in the hover text).
pub fn short_missing(issue: &Issue) -> String {
    match issue.kind {
        // A folder's last part ("bin") says nothing; the whole folder does.
        Kind::EmptyKey | Kind::LeftoverKey | Kind::DeadPathFolder => shown_missing(issue),
        _ => issue
            .missing
            .rsplit(['\\', '/'])
            .find(|part| !part.is_empty())
            .unwrap_or(&issue.missing)
            .to_string(),
    }
}

/// The same, short enough for a table column: the hive and the key's last part, then the value
/// unless it only names the missing file again, like `HKCU\…\Run · Updater`. Entries in the
/// 32-bit view say so, since the same entry is often in both.
pub fn short_place(issue: &Issue) -> String {
    let hive = match issue.hive {
        Hive::CurrentUser => "HKCU",
        Hive::LocalMachine => "HKLM",
    };
    let parts: Vec<&str> = issue.key.split('\\').filter(|p| !p.is_empty()).collect();
    let mut said = match parts.as_slice() {
        [] => hive.to_string(),
        [only] => format!("{hive}\\{only}"),
        [.., last] => format!("{hive}\\\u{2026}\\{last}"),
    };
    let wow = issue.view == crate::registry::View::Wow32
        || parts.iter().any(|p| p.eq_ignore_ascii_case("WOW6432Node"));
    if wow {
        said.push_str(" (32-bit)");
    }
    if let Some(name) = issue.name.as_deref().filter(|n| *n != issue.missing) {
        said.push_str(&format!(" \u{b7} {name}"));
    }
    said
}

/// Where the entry is, like `HKEY_CURRENT_USER\Software\Old · Value`.
pub fn place(issue: &Issue) -> String {
    let hive = match issue.hive {
        Hive::CurrentUser => "HKEY_CURRENT_USER",
        Hive::LocalMachine => "HKEY_LOCAL_MACHINE",
    };
    match &issue.name {
        Some(name) => format!("{hive}\\{} \u{b7} {name}", issue.key),
        None => format!("{hive}\\{}", issue.key),
    }
}

pub fn kinds_in_order(issues: &[(Issue, bool)]) -> Vec<Kind> {
    let mut kinds: Vec<Kind> = Vec::new();
    for (issue, _) in issues {
        if !kinds.contains(&issue.kind) {
            kinds.push(issue.kind);
        }
    }
    // Low-risk kinds first, so what starts selected leads.
    kinds.sort_by_key(|k| k.risk());
    kinds
}

/// The entries in the order the table shows them (low-risk kinds first), with their index in
/// the state's list.
pub fn table_order(issues: &[(Issue, bool)]) -> Vec<usize> {
    let kinds = kinds_in_order(issues);
    let mut order: Vec<usize> = (0..issues.len()).collect();
    order.sort_by_key(|&i| {
        (
            kinds.iter().position(|k| *k == issues[i].0.kind),
            shown_missing(&issues[i].0).to_lowercase(),
        )
    });
    order
}

/// The line under the title: what is happening, or what the last scan found.
pub fn summary(state: &RegState) -> String {
    match (&state.busy, &state.issues) {
        (Busy::Scanning, _) => "Checking registry entries…".into(),
        (Busy::Removing, _) => {
            "Saving a backup and removing the entries… This takes a moment and cannot be stopped.".into()
        }
        (Busy::Restoring, _) => {
            "Putting the backup back… This takes a moment and cannot be stopped.".into()
        }
        (_, Some(list)) if !list.is_empty() => format!(
            "{} found. Only entries whose file is gone; a backup is saved before anything is removed.",
            count(list.len(), "dead entry", "dead entries")
        ),
        (_, Some(_)) => "No dead entries found. The registry looks tidy.".into(),
        (_, None) => "Entries that point to files that are gone. Everything removed is backed up first and can be put back.".into(),
    }
}

#[cfg(test)]
mod tests {
    use crate::registry::View;

    use super::*;

    fn issue(kind: Kind, hive: Hive) -> Issue {
        Issue {
            kind,
            hive,
            view: View::Native,
            key: r"Software\Old".into(),
            name: Some("Run".into()),
            missing: r"C:\gone.exe".into(),
        }
    }

    #[test]
    fn only_low_risk_entries_this_window_can_remove_start_selected() {
        let mut state = RegState {
            backups: vec![],
            ..RegState::default()
        };
        found(
            &mut state,
            Ok(vec![
                issue(Kind::MissingStartupProgram, Hive::CurrentUser),
                issue(Kind::MissingComServer, Hive::CurrentUser),
                issue(Kind::MissingAppPath, Hive::LocalMachine),
            ]),
            false,
        );
        let selections: Vec<bool> = state.issues.iter().flatten().map(|(_, on)| *on).collect();
        assert_eq!(selections, [true, false, false]);
        assert_eq!(selected(&state).len(), 1);
        assert!(!can_select(
            &issue(Kind::MissingAppPath, Hive::LocalMachine),
            false
        ));
        assert!(can_select(
            &issue(Kind::MissingAppPath, Hive::LocalMachine),
            true
        ));
    }

    #[test]
    fn the_place_and_what_is_gone_read_plainly() {
        let i = issue(Kind::MissingStartupProgram, Hive::CurrentUser);
        assert_eq!(place(&i), "HKEY_CURRENT_USER\\Software\\Old \u{b7} Run");
        assert_eq!(shown_missing(&i), r"C:\gone.exe");
        let mut left = issue(Kind::LeftoverKey, Hive::CurrentUser);
        left.missing = "Old App".into();
        assert_eq!(shown_missing(&left), "Left by Old App");
    }

    #[test]
    fn the_note_counts_what_was_removed_and_names_the_rest() {
        let issues = [
            issue(Kind::MissingFont, Hive::CurrentUser),
            issue(Kind::MissingFont, Hive::CurrentUser),
        ];
        let report = regclean::FixReport {
            backup: Some(PathBuf::from("b.json")),
            results: vec![Ok(()), Err("the file is back".into())],
        };
        let done = removed_note(&issues, &report);
        assert_eq!(
            done.note,
            "Removed 1 entry. A backup was saved first; it is listed below."
        );
        assert_eq!(done.problems, [r"C:\gone.exe: the file is back"]);
    }

    #[test]
    fn putting_back_says_plainly_whether_everything_is_back() {
        let ok = || Ok(());
        let bad = || Err(std::io::Error::other("access denied"));
        assert_eq!(
            restored_note(&[("HKCU\\Environment\\Path".into(), ok())]),
            Ok("The entry in this backup is back in place.".to_string())
        );
        assert_eq!(
            restored_note(&[("a".into(), ok()), ("b".into(), ok())]),
            Ok("All 2 entries in this backup are back in place.".to_string())
        );
        assert_eq!(
            restored_note(&[("a".into(), ok()), ("HKLM\\X".into(), bad())]),
            Err("1 of 2 could not be put back: HKLM\\X (access denied).".to_string())
        );
    }

    #[test]
    fn a_backup_that_was_put_back_says_when() {
        let path = PathBuf::from(r"C:\b\registry-100.json");
        assert_eq!(backup_subtitle(&path, None, 0, 0), "registry-100.json");
        let day = 86_400;
        let said = backup_subtitle(
            &path,
            Some(day * 10 + 3_600 * 20 + 7 * 60),
            day * 10 + 3_600 * 21,
            0,
        );
        assert_eq!(said, "Put back today at 20:07 \u{b7} registry-100.json");
    }

    #[test]
    fn a_dead_path_folder_is_named_whole() {
        let mut i = issue(Kind::DeadPathFolder, Hive::CurrentUser);
        i.missing = r"C:\FusionPCTest\bin".into();
        assert_eq!(short_missing(&i), r"C:\FusionPCTest\bin");
    }

    #[test]
    fn selecting_all_selects_only_what_this_window_can_remove() {
        let mut state = RegState {
            backups: vec![],
            ..RegState::default()
        };
        found(
            &mut state,
            Ok(vec![
                issue(Kind::MissingStartupProgram, Hive::CurrentUser),
                issue(Kind::MissingAppPath, Hive::LocalMachine),
            ]),
            false,
        );
        select_all(&mut state, true, false);
        assert_eq!(
            selected(&state).len(),
            1,
            "the all-users entry needs administrator rights"
        );
        assert!(all_selected(&state, false));
        assert!(!all_selected(&state, true));
        select_all(&mut state, false, false);
        assert!(selected(&state).is_empty());
    }

    #[test]
    fn the_table_shows_low_risk_kinds_first_and_keeps_each_index() {
        let list = vec![
            (issue(Kind::BrokenFileType, Hive::CurrentUser), false),
            (issue(Kind::MissingFont, Hive::CurrentUser), true),
        ];
        assert_eq!(table_order(&list), [1, 0]);
        assert_eq!(short_missing(&list[0].0), "gone.exe");
        assert_eq!(short_place(&list[0].0), "HKCU\\\u{2026}\\Old \u{b7} Run");
        let mut shared = list[0].0.clone();
        shared.hive = Hive::LocalMachine;
        shared.key = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\SharedDLLs".into();
        shared.name = Some(shared.missing.clone());
        assert_eq!(short_place(&shared), "HKLM\\\u{2026}\\SharedDLLs (32-bit)");
        shared.key = "Top".into();
        assert_eq!(short_place(&shared), r"HKLM\Top");
        shared.view = crate::registry::View::Wow32;
        assert_eq!(short_place(&shared), r"HKLM\Top (32-bit)");
    }

    #[test]
    fn low_risk_kinds_are_listed_first() {
        let list = vec![
            (issue(Kind::BrokenFileType, Hive::CurrentUser), false),
            (issue(Kind::MissingFont, Hive::CurrentUser), true),
        ];
        assert_eq!(
            kinds_in_order(&list),
            [Kind::MissingFont, Kind::BrokenFileType]
        );
    }
}
