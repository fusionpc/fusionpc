//! Traces: the history lists Windows and Office keep of what you typed, searched and opened, and
//! the clipboard, as a page shows them (`crate::history` does the reading and clearing). Selected
//! lists are cleared after their entries are saved to a backup, which can be restored.

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::history;
use crate::registry::Registry;

/// One history list and what it holds right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub group: &'static str,
    /// Entries in the list. A list with none has nothing to clear and cannot be selected.
    pub count: usize,
    pub selected: bool,
}

/// What happened the last time something was cleared or restored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub headline: String,
    /// What could not be done, one line each.
    pub problems: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrivacyState {
    pub rows: Vec<Row>,
    /// Empty the clipboard too.
    pub clipboard: bool,
    /// The confirmation is showing.
    pub asking: bool,
    pub note: Option<Note>,
    /// Saved backups, newest first: the file and when it was made (seconds since 1970).
    pub backups: Vec<(PathBuf, u64)>,
}

/// Counts every list in the registry. Only reads.
pub fn read(reg: &dyn Registry) -> PrivacyState {
    PrivacyState {
        rows: history::scan(reg)
            .into_iter()
            .map(|(item, count)| Row {
                id: item.id,
                name: item.name,
                description: item.description,
                group: item.group,
                count,
                selected: false,
            })
            .collect(),
        ..PrivacyState::default()
    }
}

pub fn backup_dir() -> Option<PathBuf> {
    Some(crate::appsettings::data_dir()?.join("privacy-backups"))
}

/// The backups in `dir`, newest first. Only reads.
pub fn backups_in(dir: &Path) -> Vec<(PathBuf, u64)> {
    crate::regclean::list_backups(dir)
}

pub fn entries(count: usize) -> String {
    if count == 1 {
        "1 entry".to_string()
    } else {
        format!("{count} entries")
    }
}

/// Entries in the selected lists.
pub fn selected_entries(state: &PrivacyState) -> usize {
    state
        .rows
        .iter()
        .filter(|row| row.selected)
        .map(|row| row.count)
        .sum()
}

/// Whether there is anything to clear: a selected list, or the clipboard.
pub fn can_clear(state: &PrivacyState) -> bool {
    state.clipboard || state.rows.iter().any(|row| row.selected && row.count > 0)
}

/// What the Overview's Privacy row says.
pub fn overview_line(state: &PrivacyState) -> String {
    let total: usize = state.rows.iter().map(|row| row.count).sum();
    let lists = state.rows.iter().filter(|row| row.count > 0).count();
    if total == 0 {
        "No history lists to clear".to_string()
    } else {
        format!("{} in {lists} lists", entries(total))
    }
}

/// Selects or deselects list `index`. A list with nothing in it stays unselected.
pub fn set_selected(state: &mut PrivacyState, index: usize, on: bool) {
    if let Some(row) = state.rows.get_mut(index) {
        row.selected = on && row.count > 0;
    }
}

/// The "Select all" box: selected when every list that holds something and the clipboard are, empty
/// when none is, partly filled otherwise.
pub fn select_state(state: &PrivacyState) -> Option<bool> {
    // The clipboard counts as one more thing that can be selected, so "Select all" is full when
    // every list with something in it and the clipboard are selected.
    let selectable = state.rows.iter().filter(|row| row.count > 0).count() + 1;
    let selected =
        state.rows.iter().filter(|row| row.selected).count() + usize::from(state.clipboard);
    match selected {
        0 => Some(false),
        n if n == selectable => Some(true),
        _ => None,
    }
}

/// What clicking "Select all" does: clears the selections when all are selected, otherwise selects every
/// list that holds something, and the clipboard with them.
pub fn toggle_all(state: &mut PrivacyState) {
    let on = select_state(state) != Some(true);
    for row in &mut state.rows {
        row.selected = on && row.count > 0;
    }
    state.clipboard = on;
}

/// The question shown before anything is cleared, and what it would do.
pub fn confirm_lines(state: &PrivacyState) -> (String, Vec<String>) {
    let names: Vec<&str> = state
        .rows
        .iter()
        .filter(|row| row.selected)
        .map(|row| row.name)
        .collect();
    let mut what = names.join(", ");
    if state.clipboard {
        if !what.is_empty() {
            what.push_str(", ");
        }
        what.push_str("the clipboard");
    }
    let mut lines = vec![format!("{what}.")];
    if !names.is_empty() {
        lines.push(
            "The entries are saved to a backup first, and you can restore them below.".to_string(),
        );
    }
    if state.clipboard {
        lines.push("What is on the clipboard cannot be restored.".to_string());
    }
    (format!("Clear {}?", what_is_selected(state, true)), lines)
}

/// What the selections add up to in words: "3 entries", "the clipboard", or both. Empty when nothing is
/// selected. `article` says "the clipboard" for a sentence and "clipboard" for a button.
pub fn what_is_selected(state: &PrivacyState, article: bool) -> String {
    let clipboard = if article {
        "the clipboard"
    } else {
        "clipboard"
    };
    let lists = state.rows.iter().any(|row| row.selected && row.count > 0);
    match (lists, state.clipboard) {
        (true, false) => entries(selected_entries(state)),
        (false, true) => clipboard.to_string(),
        (true, true) => format!("{} and {clipboard}", entries(selected_entries(state))),
        (false, false) => String::new(),
    }
}

/// Clears the selected lists, after saving them to a backup in `dir`, and the clipboard if it is
/// selected. `empty_clipboard` is how the clipboard is emptied. This changes the registry.
pub fn clear_selected(
    reg: &dyn Registry,
    dir: &Path,
    now: SystemTime,
    state: &PrivacyState,
    empty_clipboard: &dyn Fn() -> io::Result<()>,
) -> Note {
    let ids: Vec<&str> = state
        .rows
        .iter()
        .filter(|row| row.selected && row.count > 0)
        .map(|row| row.id)
        .collect();
    let name_of = |id: &str| {
        state
            .rows
            .iter()
            .find(|row| row.id == id)
            .map_or(id.to_string(), |row| row.name.to_string())
    };
    let mut parts: Vec<String> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    if !ids.is_empty() {
        match history::clear(reg, &ids, dir, now) {
            Ok(report) => {
                let removed: usize = report.cleared.iter().map(|(_, n)| n).sum();
                parts.push(format!("Cleared {}.", entries(removed)));
                if report.backup.is_some() {
                    parts.push("A backup was saved, and you can restore it below.".to_string());
                }
                problems.extend(
                    report
                        .failed
                        .into_iter()
                        .map(|(id, why)| format!("{}: {why}", name_of(&id))),
                );
            }
            // The backup could not be saved, so nothing was changed.
            Err(error) => {
                parts.push("Nothing was cleared.".to_string());
                problems.push(format!("The backup could not be saved: {error}"));
            }
        }
    }
    if state.clipboard {
        match empty_clipboard() {
            Ok(()) => parts.push("The clipboard is empty.".to_string()),
            Err(error) => problems.push(format!("The clipboard could not be emptied: {error}")),
        }
    }
    Note {
        headline: parts.join(" "),
        problems,
    }
}

/// Puts a backup back and says how it went. This changes the registry.
pub fn restore_backup(reg: &dyn Registry, file: &Path) -> Note {
    match history::restore_file(reg, file) {
        Ok(count) => Note {
            headline: if count == 1 {
                "The entry in this backup is back in place.".to_string()
            } else {
                format!("All {count} entries in this backup are back in place.")
            },
            problems: Vec::new(),
        },
        Err(error) => Note {
            headline: "The backup could not be put back.".to_string(),
            problems: vec![error.to_string()],
        },
    }
}

/// When a backup was made, as a date.
pub fn date(created: u64) -> String {
    crate::dates::Date::local_seconds(created).to_string()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::time::Duration;

    use crate::registry::{Hive, Value, View as RegistryView};

    use super::*;

    /// A registry that lives in memory, so no test touches the real one. Keys are matched without
    /// regard to case, like Windows does.
    #[derive(Default)]
    struct Memory {
        keys: RefCell<BTreeMap<String, Vec<(String, Value)>>>,
    }

    fn norm(path: &str) -> String {
        path.to_lowercase()
    }

    impl Memory {
        fn put(&self, path: &str, name: &str, value: Value) {
            self.set(Hive::CurrentUser, RegistryView::Native, path, name, &value)
                .expect("in memory");
        }

        fn names(&self, path: &str) -> Vec<String> {
            self.keys
                .borrow()
                .get(&norm(path))
                .map(|values| values.iter().map(|(name, _)| name.clone()).collect())
                .unwrap_or_default()
        }
    }

    impl Registry for Memory {
        fn subkeys(&self, _: Hive, _: RegistryView, path: &str) -> io::Result<Vec<String>> {
            let prefix = format!("{}\\", norm(path));
            let mut found: Vec<String> = self
                .keys
                .borrow()
                .keys()
                .filter_map(|key| key.strip_prefix(&prefix))
                .map(|rest| rest.split('\\').next().unwrap_or(rest).to_string())
                .collect();
            found.sort();
            found.dedup();
            Ok(found)
        }
        fn values(&self, _: Hive, _: RegistryView, path: &str) -> io::Result<Vec<(String, Value)>> {
            Ok(self
                .keys
                .borrow()
                .get(&norm(path))
                .cloned()
                .unwrap_or_default())
        }
        fn get(
            &self,
            _: Hive,
            _: RegistryView,
            path: &str,
            name: &str,
        ) -> io::Result<Option<Value>> {
            Ok(self.keys.borrow().get(&norm(path)).and_then(|values| {
                values
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, value)| value.clone())
            }))
        }
        fn set(
            &self,
            _: Hive,
            _: RegistryView,
            path: &str,
            name: &str,
            value: &Value,
        ) -> io::Result<()> {
            let mut keys = self.keys.borrow_mut();
            let values = keys.entry(norm(path)).or_default();
            values.retain(|(n, _)| n != name);
            values.push((name.to_string(), value.clone()));
            Ok(())
        }
        fn delete_value(&self, _: Hive, _: RegistryView, path: &str, name: &str) -> io::Result<()> {
            if let Some(values) = self.keys.borrow_mut().get_mut(&norm(path)) {
                values.retain(|(n, _)| n != name);
            }
            Ok(())
        }
        fn delete_key(&self, _: Hive, _: RegistryView, path: &str) -> io::Result<()> {
            let key = norm(path);
            let prefix = format!("{key}\\");
            self.keys
                .borrow_mut()
                .retain(|k, _| *k != key && !k.starts_with(&prefix));
            Ok(())
        }
    }

    /// A folder for the backups that no other test shares.
    /// A folder for the backups no other run shares: a process id comes back on Windows, and with
    /// it the backups an earlier run left, so the time goes in the name and the folder is a new one.
    fn scratch(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::env::temp_dir().join(format!(
            "fusionpc-traces-{}-{stamp}-{name}",
            std::process::id()
        ))
    }

    /// Three Run-box entries and one recent-documents sub-list, so two lists hold something.
    fn seeded() -> Memory {
        let reg = Memory::default();
        let run = history::find("run-history").expect("item").key;
        reg.put(run, "a", Value::string("cmd"));
        reg.put(run, "b", Value::string("notepad"));
        reg.put(run, "MRUList", Value::string("ab"));
        let docs = history::find("recent-documents-list").expect("item").key;
        reg.put(&format!("{docs}\\.txt"), "0", Value::binary(&[1, 2, 3]));
        reg
    }

    fn at() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)
    }

    fn selected(reg: &Memory, ids: &[&str], clipboard: bool) -> PrivacyState {
        let mut state = read(reg);
        for row in &mut state.rows {
            row.selected = ids.contains(&row.id) && row.count > 0;
        }
        state.clipboard = clipboard;
        state
    }

    #[test]
    fn every_list_is_counted_and_none_starts_selected() {
        let state = read(&seeded());
        assert_eq!(state.rows.len(), history::ITEMS.len());
        let run = state
            .rows
            .iter()
            .find(|r| r.id == "run-history")
            .expect("row");
        assert_eq!(run.count, 3);
        assert!(state.rows.iter().all(|row| !row.selected));
        assert!(!state.clipboard && !state.asking && state.note.is_none());
        assert_eq!(overview_line(&state), "4 entries in 2 lists");
        assert_eq!(
            overview_line(&read(&Memory::default())),
            "No history lists to clear"
        );
    }

    #[test]
    fn an_empty_list_cannot_be_selected_and_nothing_can_be_cleared_until_something_is_selected() {
        let mut state = read(&seeded());
        assert!(!can_clear(&state));
        let empty = state.rows.iter().position(|r| r.count == 0).expect("empty");
        set_selected(&mut state, empty, true);
        assert!(!state.rows[empty].selected);
        assert!(!can_clear(&state));
        set_selected(&mut state, 0, true);
        assert!(can_clear(&state));
        set_selected(&mut state, 0, false);
        state.clipboard = true;
        assert!(can_clear(&state));
    }

    #[test]
    fn select_all_selects_what_holds_something_and_the_clipboard_then_clears_them() {
        let mut state = read(&seeded());
        assert_eq!(select_state(&state), Some(false));
        set_selected(&mut state, 0, true);
        assert_eq!(select_state(&state), None);
        toggle_all(&mut state);
        assert_eq!(select_state(&state), Some(true));
        assert!(state.clipboard);
        assert_eq!(selected_entries(&state), 4);
        toggle_all(&mut state);
        assert_eq!(select_state(&state), Some(false));
        assert!(!state.clipboard);
        // Only the clipboard selected is "partly", not "nothing".
        state.clipboard = true;
        assert_eq!(select_state(&state), None);
    }

    #[test]
    fn with_every_list_empty_the_clipboard_alone_decides_select_all() {
        let mut state = read(&Memory::default());
        assert_eq!(select_state(&state), Some(false));
        state.clipboard = true;
        assert_eq!(select_state(&state), Some(true));
        // Clicking it clears the clipboard selection, and clicking again selects it.
        toggle_all(&mut state);
        assert!(!state.clipboard);
        toggle_all(&mut state);
        assert!(state.clipboard);
        assert_eq!(select_state(&state), Some(true));
    }

    #[test]
    fn the_button_and_the_question_say_what_will_be_cleared_even_when_only_the_clipboard_is() {
        let reg = seeded();
        let button = |ids: &[&str], clipboard: bool| {
            what_is_selected(&selected(&reg, ids, clipboard), false)
        };
        assert_eq!(button(&[], false), "");
        assert_eq!(button(&["run-history"], false), "3 entries");
        assert_eq!(button(&[], true), "clipboard");
        assert_eq!(button(&["run-history"], true), "3 entries and clipboard");
        // With every list already empty, selecting all leaves only the clipboard, and says so.
        let mut empty = read(&Memory::default());
        toggle_all(&mut empty);
        assert!(can_clear(&empty));
        assert_eq!(confirm_lines(&empty).0, "Clear the clipboard?");
    }

    #[test]
    fn the_question_names_what_goes_and_what_cannot_come_back() {
        let reg = seeded();
        let (title, lines) = confirm_lines(&selected(&reg, &["run-history"], false));
        assert_eq!(title, "Clear 3 entries?");
        assert!(lines[0].contains("Run box history"));
        assert!(lines.iter().any(|l| l.contains("saved to a backup first")));
        assert!(!lines.iter().any(|l| l.contains("clipboard")));
        let (_, with_clipboard) = confirm_lines(&selected(&reg, &["run-history"], true));
        assert!(with_clipboard[0].ends_with("the clipboard."));
        assert!(
            with_clipboard
                .iter()
                .any(|l| l.contains("cannot be restored"))
        );
    }

    #[test]
    fn clearing_saves_a_backup_first_removes_only_the_selected_lists_and_restoring_puts_them_back()
    {
        let reg = seeded();
        let dir = scratch("clear");
        let run = history::find("run-history").expect("item").key;
        let docs = history::find("recent-documents-list").expect("item").key;
        let state = selected(&reg, &["run-history"], false);

        let note = clear_selected(&reg, &dir, at(), &state, &|| Ok(()));
        assert!(
            note.headline.starts_with("Cleared 3 entries."),
            "{}",
            note.headline
        );
        assert!(note.headline.contains("A backup was saved"));
        assert!(note.problems.is_empty());
        // The Run box list is empty; the list that was not selected is untouched.
        assert!(reg.names(run).is_empty());
        assert_eq!(reg.names(&format!("{docs}\\.txt")), ["0"]);

        let saved = backups_in(&dir);
        assert_eq!(saved.len(), 1);
        let restored = restore_backup(&reg, &saved[0].0);
        assert_eq!(
            restored.headline,
            "All 3 entries in this backup are back in place."
        );
        assert_eq!(reg.names(run).len(), 3);
    }

    #[test]
    fn the_clipboard_is_emptied_only_when_selected_and_a_failure_is_reported() {
        let reg = seeded();
        let dir = scratch("clipboard");
        let emptied = RefCell::new(0);
        let state = selected(&reg, &[], true);
        let note = clear_selected(&reg, &dir, at(), &state, &|| {
            *emptied.borrow_mut() += 1;
            Ok(())
        });
        assert_eq!(*emptied.borrow(), 1);
        assert_eq!(note.headline, "The clipboard is empty.");
        // No list was selected, so no backup was made and nothing in the registry changed.
        assert!(backups_in(&dir).is_empty());
        assert_eq!(read(&reg).rows.iter().map(|r| r.count).sum::<usize>(), 4);

        let failed = clear_selected(&reg, &dir, at(), &state, &|| Err(io::Error::other("busy")));
        assert!(failed.headline.is_empty());
        assert_eq!(
            failed.problems,
            ["The clipboard could not be emptied: busy"]
        );

        let not_selected = selected(&reg, &[], false);
        clear_selected(&reg, &dir, at(), &not_selected, &|| {
            *emptied.borrow_mut() += 1;
            Ok(())
        });
        assert_eq!(
            *emptied.borrow(),
            1,
            "a clipboard that is not selected is left alone"
        );
    }

    #[test]
    fn a_backup_that_cannot_be_saved_means_nothing_is_cleared() {
        let reg = seeded();
        // A file where the backup folder should be, so the folder cannot be made.
        let blocked = scratch("blocked");
        std::fs::write(&blocked, "not a folder").expect("write");
        let state = selected(&reg, &["run-history"], false);
        let note = clear_selected(&reg, &blocked, at(), &state, &|| Ok(()));
        assert_eq!(note.headline, "Nothing was cleared.");
        assert!(note.problems[0].starts_with("The backup could not be saved"));
        let run = history::find("run-history").expect("item").key;
        assert_eq!(reg.names(run).len(), 3, "the list is untouched");
    }

    #[test]
    fn a_missing_backup_file_is_reported_and_changes_nothing() {
        let reg = seeded();
        let note = restore_backup(&reg, &scratch("no-such-file.json"));
        assert_eq!(note.headline, "The backup could not be put back.");
        assert_eq!(note.problems.len(), 1);
    }

    #[test]
    fn entries_read_in_the_singular_and_the_plural() {
        assert_eq!(entries(0), "0 entries");
        assert_eq!(entries(1), "1 entry");
        assert_eq!(entries(2), "2 entries");
    }

    /// Counts this PC's lists (read-only); run with `--ignored --nocapture`.
    #[test]
    #[ignore = "reads the real registry"]
    fn the_real_lists_can_be_counted() {
        let state = read(&crate::registry::SystemRegistry);
        for row in &state.rows {
            println!("{:>4}  [{}] {}", row.count, row.group, row.name);
        }
        assert!(!state.rows.is_empty());
    }
}
