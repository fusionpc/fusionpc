//! Privacy: the lists Windows and Office keep of what you typed, searched and opened (the Run box,
//! the Explorer address bar, the search box, recent documents, Open/Save dialogs, Office recent
//! files, Remote Desktop connections, PowerShell commands), and the clipboard.
//!
//! These live in the registry, so they are handled like the Registry cleaner: everything that will
//! change is saved to a backup file first, and [`restore`] puts it back exactly. Only the entries
//! under the listed keys are removed; the keys themselves stay, and Windows recreates the lists as
//! you work. The one exception is PowerShell's history, a text file: its whole text goes into the
//! backup, the file is emptied, and a restore puts the old text back in front of anything typed
//! since. Nothing outside [`ITEMS`] can be cleared or restored.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::regclean::{
    Backup, BackupEntry, SavedFile, delete_backup, dump_tree, list_backups, load_backup,
    save_backup, write_back,
};
use crate::registry::{Hive, Registry, View};

#[derive(Debug, Clone, Copy)]
pub struct Item {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub group: &'static str,
    /// Under `HKEY_CURRENT_USER`. Empty for a list kept in a file.
    pub key: &'static str,
    /// For a list kept in a text file: its path under the roaming AppData folder.
    pub file: Option<&'static str>,
}

const fn item(
    id: &'static str,
    name: &'static str,
    description: &'static str,
    group: &'static str,
    key: &'static str,
) -> Item {
    Item {
        id,
        name,
        description,
        group,
        key,
        file: None,
    }
}

const fn file_item(
    id: &'static str,
    name: &'static str,
    description: &'static str,
    group: &'static str,
    file: &'static str,
) -> Item {
    Item {
        id,
        name,
        description,
        group,
        key: "",
        file: Some(file),
    }
}

pub const ITEMS: &[Item] = &[
    item(
        "run-history",
        "Run box history",
        "The commands you typed in Win+R.",
        "Windows",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\RunMRU",
    ),
    item(
        "typed-paths",
        "Explorer address bar history",
        "The folder paths you typed in File Explorer's address bar.",
        "Windows",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\TypedPaths",
    ),
    item(
        "search-history",
        "File Explorer search history",
        "What you searched for in File Explorer's search box.",
        "Windows",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\WordWheelQuery",
    ),
    item(
        "recent-documents-list",
        "Recent documents (registry lists)",
        "The lists behind Recent files, by file type. The shortcuts in your Recent folder are a separate cleanup rule.",
        "Windows",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\RecentDocs",
    ),
    item(
        "open-save-history",
        "Open and Save dialog history",
        "The files and folders you opened or saved through the standard Open and Save windows.",
        "Windows",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32\OpenSavePidlMRU",
    ),
    item(
        "last-visited-folders",
        "Last-used folders in Open and Save dialogs",
        "The folder each program last used in its Open and Save windows.",
        "Windows",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32\LastVisitedPidlMRU",
    ),
    item(
        "network-drive-history",
        "Map network drive history",
        "The network folders you typed when connecting a drive.",
        "Windows",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Map Network Drive MRU",
    ),
    item(
        "office-word-recent",
        "Word recent files",
        "Word's Recent list.",
        "Microsoft Office",
        r"Software\Microsoft\Office\16.0\Word\File MRU",
    ),
    item(
        "office-excel-recent",
        "Excel recent files",
        "Excel's Recent list.",
        "Microsoft Office",
        r"Software\Microsoft\Office\16.0\Excel\File MRU",
    ),
    item(
        "office-powerpoint-recent",
        "PowerPoint recent files",
        "PowerPoint's Recent list.",
        "Microsoft Office",
        r"Software\Microsoft\Office\16.0\PowerPoint\File MRU",
    ),
    item(
        "rdp-computers",
        "Remote Desktop computers",
        "The computer names you typed in Remote Desktop Connection.",
        "Remote Desktop",
        r"Software\Microsoft\Terminal Server Client\Default",
    ),
    item(
        "rdp-servers",
        "Remote Desktop saved user names",
        "The computers you connected to, and the user name remembered for each.",
        "Remote Desktop",
        r"Software\Microsoft\Terminal Server Client\Servers",
    ),
    file_item(
        "powershell-history",
        "PowerShell command history",
        "The commands you typed in PowerShell, kept in a text file. Windows that are already open keep theirs until they are closed.",
        "PowerShell",
        r"Microsoft\Windows\PowerShell\PSReadLine\ConsoleHost_history.txt",
    ),
];

pub fn find(id: &str) -> Option<&'static Item> {
    ITEMS.iter().find(|i| i.id == id)
}

/// Where an item's file is, for a list kept in a file.
fn file_path(reg: &dyn Registry, item: &Item) -> Option<PathBuf> {
    Some(reg.app_data()?.join(item.file?))
}

/// How many entries (values and sub-keys, or lines of a file) an item holds right now. Zero means
/// nothing to clear.
pub fn count(reg: &dyn Registry, item: &Item) -> usize {
    if item.file.is_some() {
        return file_path(reg, item)
            .and_then(|path| std::fs::read(path).ok())
            .map_or(0, |bytes| {
                String::from_utf8_lossy(&bytes)
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count()
            });
    }
    let values = reg
        .values(Hive::CurrentUser, View::Native, item.key)
        .map_or(0, |v| v.len());
    let subkeys = reg
        .subkeys(Hive::CurrentUser, View::Native, item.key)
        .map_or(0, |k| k.len());
    values + subkeys
}

/// Every item with its entry count, in list order.
pub fn scan(reg: &dyn Registry) -> Vec<(&'static Item, usize)> {
    ITEMS.iter().map(|i| (i, count(reg, i))).collect()
}

#[derive(Debug, Default, Serialize)]
pub struct ClearReport {
    /// Where the backup was written; `None` if nothing was cleared.
    pub backup: Option<PathBuf>,
    /// Entries removed, per item id.
    pub cleared: Vec<(String, usize)>,
    /// Items that could not be cleared, and why.
    pub failed: Vec<(String, String)>,
}

/// Clears the named items. The entries are saved to a backup in `backup_dir` first; if that cannot
/// be done, nothing is changed. Unknown ids are reported, not guessed at.
pub fn clear(
    reg: &dyn Registry,
    ids: &[&str],
    backup_dir: &Path,
    now: SystemTime,
) -> io::Result<ClearReport> {
    // Run as another account than the person at the desktop, the traces are that account's.
    if let Some(note) = crate::elevation::current().note() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, note));
    }
    let mut report = ClearReport::default();
    let mut chosen: Vec<&'static Item> = Vec::new();
    for id in ids {
        match find(id) {
            Some(item) if !chosen.iter().any(|c| c.id == item.id) => chosen.push(item),
            Some(_) => {}
            None => report.failed.push((
                (*id).to_string(),
                "not a history list FusionPC knows".to_string(),
            )),
        }
    }
    let chosen: Vec<&'static Item> = chosen
        .into_iter()
        .filter(|item| count(reg, item) > 0)
        .collect();
    if chosen.is_empty() {
        return Ok(report);
    }

    let mut entries = Vec::new();
    let mut files = Vec::new();
    let mut backed_up: Vec<&'static Item> = Vec::new();
    for item in &chosen {
        if item.file.is_some() {
            // A file that cannot be saved whole (not UTF-8) is left alone: no backup, no clearing.
            match saved_file(reg, item) {
                Ok(file) => files.push(file),
                Err(e) => {
                    report.failed.push((
                        item.id.to_string(),
                        format!("it could not be saved to the backup: {e}"),
                    ));
                    continue;
                }
            }
        } else {
            entries.push(BackupEntry {
                hive: Hive::CurrentUser,
                view: View::Native,
                key: item.key.to_string(),
                keys: dump_tree(reg, Hive::CurrentUser, View::Native, item.key)?,
            });
        }
        backed_up.push(item);
    }
    if backed_up.is_empty() {
        return Ok(report);
    }
    let chosen = backed_up;
    let backup = Backup {
        created: now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        entries,
        files,
    };
    report.backup = Some(save_backup(backup_dir, &backup)?);
    prune_backups(backup_dir);

    for item in chosen {
        let before = count(reg, item);
        match clear_item(reg, item) {
            Ok(()) => report.cleared.push((item.id.to_string(), before)),
            Err(e) => report.failed.push((item.id.to_string(), e.to_string())),
        }
    }
    Ok(report)
}

/// How many backups of cleared lists are kept; older ones are deleted after a clear.
pub const KEPT_BACKUPS: usize = 10;

/// Deletes all but the newest [`KEPT_BACKUPS`] backups in `dir`. A file that cannot be deleted
/// stays; it is only an old backup.
fn prune_backups(dir: &Path) {
    for (path, _) in list_backups(dir).into_iter().skip(KEPT_BACKUPS) {
        let _ = delete_backup(dir, &path);
    }
}

/// The whole text of an item's file, for the backup.
fn saved_file(reg: &dyn Registry, item: &Item) -> io::Result<SavedFile> {
    let path = file_path(reg, item).ok_or_else(|| io::Error::other("no AppData folder"))?;
    Ok(SavedFile {
        text: std::fs::read_to_string(&path)?,
        path: path.to_string_lossy().into_owned(),
    })
}

/// Removes everything under the item's key but keeps the key itself, or empties the item's file.
fn clear_item(reg: &dyn Registry, item: &Item) -> io::Result<()> {
    if item.file.is_some() {
        let path = file_path(reg, item).ok_or_else(|| io::Error::other("no AppData folder"))?;
        return std::fs::write(path, "");
    }
    for (name, _) in reg.values(Hive::CurrentUser, View::Native, item.key)? {
        reg.delete_value(Hive::CurrentUser, View::Native, item.key, &name)?;
    }
    for sub in reg.subkeys(Hive::CurrentUser, View::Native, item.key)? {
        reg.delete_key(
            Hive::CurrentUser,
            View::Native,
            &format!("{}\\{sub}", item.key),
        )?;
    }
    Ok(())
}

/// Puts a saved file back, but only a file FusionPC clears. Commands typed since are kept after the
/// saved ones, so restoring never loses newer history.
fn restore_file_text(reg: &dyn Registry, saved: &SavedFile) -> io::Result<()> {
    let path = Path::new(&saved.path);
    let known = ITEMS
        .iter()
        .filter_map(|item| file_path(reg, item))
        .any(|known| known.as_os_str().eq_ignore_ascii_case(path.as_os_str()));
    if !known {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a history file FusionPC clears",
        ));
    }
    let newer = std::fs::read_to_string(path).unwrap_or_default();
    let mut text = saved.text.clone();
    if !newer.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&newer);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)
}

/// Puts a backup back. Only keys that are history lists FusionPC knows are restored.
pub fn restore(reg: &dyn Registry, backup: &Backup) -> Vec<(String, io::Result<()>)> {
    let mut results = Vec::new();
    for file in &backup.files {
        results.push((file.path.clone(), restore_file_text(reg, file)));
    }
    for entry in &backup.entries {
        let known = entry.hive == Hive::CurrentUser
            && ITEMS
                .iter()
                .any(|i| i.file.is_none() && i.key.eq_ignore_ascii_case(&entry.key));
        if known {
            results.extend(write_back(reg, entry));
        } else {
            results.push((
                entry.key.clone(),
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "not a history list FusionPC clears",
                )),
            ));
        }
    }
    results
}

/// Restores a backup file.
pub fn restore_file(reg: &dyn Registry, path: &Path) -> io::Result<usize> {
    let backup = load_backup(path)?;
    let results = restore(reg, &backup);
    let failed: Vec<String> = results
        .iter()
        .filter_map(|(what, r)| r.as_ref().err().map(|e| format!("{what}: {e}")))
        .collect();
    if failed.is_empty() {
        Ok(results.len())
    } else {
        Err(io::Error::other(failed.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Value;
    use crate::registry::fake::FakeRegistry;
    use crate::testutil::TempDir;
    use std::time::Duration;

    fn seeded() -> FakeRegistry {
        let reg = FakeRegistry::default();
        let run = find("run-history").expect("item").key;
        reg.put_string(Hive::CurrentUser, View::Native, run, "a", "cmd\\1");
        reg.put_string(Hive::CurrentUser, View::Native, run, "b", "notepad\\1");
        reg.put(
            Hive::CurrentUser,
            View::Native,
            run,
            "MRUList",
            Value::string("ab"),
        );
        let docs = find("recent-documents-list").expect("item").key;
        reg.put(
            Hive::CurrentUser,
            View::Native,
            &format!("{docs}\\.txt"),
            "0",
            Value::binary(&[1, 2, 3]),
        );
        reg.put(
            Hive::CurrentUser,
            View::Native,
            docs,
            "MRUListEx",
            Value::binary(&[0, 0, 0, 0]),
        );
        reg
    }

    #[test]
    fn every_item_is_unique_and_under_the_users_own_registry() {
        let mut ids: Vec<&str> = ITEMS.iter().map(|i| i.id).collect();
        ids.sort_unstable();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n);
        for item in ITEMS.iter().filter(|i| i.file.is_none()) {
            assert!(item.key.starts_with(r"Software\Microsoft\"), "{}", item.id);
            // Remote Desktop keeps its two lists one level higher than the rest.
            assert!(
                item.key.split('\\').count() >= 5 || item.id.starts_with("rdp-"),
                "{}: deep enough not to be a whole branch",
                item.id
            );
        }
    }

    fn with_powershell_history(text: &str) -> (FakeRegistry, TempDir, PathBuf) {
        let reg = FakeRegistry::default();
        let home = TempDir::new();
        let file = home.path().join(
            find("powershell-history")
                .expect("item")
                .file
                .expect("a file"),
        );
        std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
        std::fs::write(&file, text).expect("history");
        *reg.app_data.borrow_mut() = Some(home.path().to_path_buf());
        (reg, home, file)
    }

    #[test]
    fn powershell_history_is_counted_by_line_cleared_to_an_empty_file_and_restored() {
        let (reg, _home, file) = with_powershell_history("Get-Process\r\n\r\ndir\n");
        let item = find("powershell-history").expect("item");
        assert_eq!(count(&reg, item), 2, "blank lines are not commands");

        let backups = TempDir::new();
        let report = clear(
            &reg,
            &["powershell-history"],
            backups.path(),
            UNIX_EPOCH + Duration::from_secs(5),
        )
        .expect("cleared");
        assert_eq!(report.cleared, [("powershell-history".to_string(), 2)]);
        assert!(file.exists(), "the file stays");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "");

        // A command typed after the clear is kept when the old ones come back.
        std::fs::write(&file, "ls").expect("typed");
        let path = report.backup.expect("a backup");
        assert_eq!(restore_file(&reg, &path).expect("restored"), 1);
        assert_eq!(
            std::fs::read_to_string(&file).expect("read"),
            "Get-Process\r\n\r\ndir\nls"
        );
    }

    #[test]
    fn a_history_file_that_cannot_be_saved_whole_is_left_alone() {
        let (reg, _home, file) = with_powershell_history("");
        std::fs::write(&file, [0x67u8, 0xff, 0xfe, b'\n']).expect("not utf-8");
        let backups = TempDir::new();
        let report = clear(
            &reg,
            &["powershell-history"],
            backups.path(),
            UNIX_EPOCH + Duration::from_secs(6),
        )
        .expect("no error");
        assert_eq!(report.failed.len(), 1);
        assert!(report.backup.is_none(), "nothing to back up, nothing done");
        assert_eq!(std::fs::read(&file).expect("read").len(), 4);
    }

    #[test]
    fn a_backup_cannot_write_a_file_fusionpc_does_not_clear() {
        let (reg, home, _file) = with_powershell_history("x");
        let other = home.path().join("notes.txt");
        let backup = Backup {
            created: 0,
            entries: Vec::new(),
            files: vec![SavedFile {
                path: other.to_string_lossy().into_owned(),
                text: "evil".into(),
            }],
        };
        let results = restore(&reg, &backup);
        assert!(results[0].1.is_err());
        assert!(!other.exists());
    }

    #[test]
    fn without_an_app_data_folder_the_file_list_is_empty() {
        let reg = FakeRegistry::default();
        assert_eq!(count(&reg, find("powershell-history").expect("item")), 0);
    }

    #[test]
    fn only_the_newest_backups_are_kept() {
        let reg = FakeRegistry::default();
        let run = find("run-history").expect("item").key;
        let dir = TempDir::new();
        for second in 1..=KEPT_BACKUPS as u64 + 3 {
            reg.put_string(Hive::CurrentUser, View::Native, run, "a", "cmd");
            clear(
                &reg,
                &["run-history"],
                dir.path(),
                UNIX_EPOCH + Duration::from_secs(second),
            )
            .expect("cleared");
        }
        let kept = list_backups(dir.path());
        assert_eq!(kept.len(), KEPT_BACKUPS);
        assert_eq!(kept[0].1, KEPT_BACKUPS as u64 + 3, "the newest is kept");
        assert_eq!(kept[KEPT_BACKUPS - 1].1, 4, "the oldest ones are gone");
    }

    #[test]
    fn remote_desktop_history_counts_the_typed_names_and_the_remembered_servers() {
        let reg = FakeRegistry::default();
        let typed = find("rdp-computers").expect("item").key;
        reg.put_string(Hive::CurrentUser, View::Native, typed, "MRU0", "pc-1");
        let servers = find("rdp-servers").expect("item").key;
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            &format!("{servers}\\pc-1"),
            "UsernameHint",
            "me",
        );
        let counts: Vec<(&str, usize)> = scan(&reg).into_iter().map(|(i, n)| (i.id, n)).collect();
        assert!(counts.contains(&("rdp-computers", 1)));
        assert!(
            counts.contains(&("rdp-servers", 1)),
            "one sub-key per computer"
        );
        let dir = TempDir::new();
        let report = clear(
            &reg,
            &["rdp-computers", "rdp-servers"],
            dir.path(),
            UNIX_EPOCH + Duration::from_secs(7),
        )
        .expect("cleared");
        assert_eq!(report.cleared.len(), 2);
        assert_eq!(count(&reg, find("rdp-servers").expect("item")), 0);
    }

    #[test]
    fn scan_counts_values_and_subkeys() {
        let counts: Vec<(&str, usize)> = scan(&seeded())
            .into_iter()
            .map(|(i, n)| (i.id, n))
            .collect();
        assert!(counts.contains(&("run-history", 3)));
        assert!(
            counts.contains(&("recent-documents-list", 2)),
            "one value and one sub-key"
        );
        assert!(counts.contains(&("typed-paths", 0)));
    }

    #[test]
    fn clearing_backs_up_first_removes_entries_but_keeps_the_keys() {
        let reg = seeded();
        let dir = TempDir::new();
        let report = clear(
            &reg,
            &["run-history", "recent-documents-list", "typed-paths"],
            dir.path(),
            UNIX_EPOCH + Duration::from_secs(99),
        )
        .expect("cleared");
        assert!(
            report
                .backup
                .as_ref()
                .is_some_and(|b| b.ends_with("registry-99.json"))
        );
        let cleared: Vec<(&str, usize)> = report
            .cleared
            .iter()
            .map(|(i, n)| (i.as_str(), *n))
            .collect();
        assert_eq!(
            cleared,
            [("run-history", 3), ("recent-documents-list", 2)],
            "an empty list is not touched"
        );
        assert!(report.failed.is_empty());
        let run = find("run-history").expect("item").key;
        assert_eq!(count(&reg, find("run-history").expect("item")), 0);
        assert!(
            reg.has_key(Hive::CurrentUser, View::Native, run),
            "the key itself stays"
        );
    }

    #[test]
    fn a_restore_puts_every_entry_back_exactly() {
        let reg = seeded();
        let dir = TempDir::new();
        let report = clear(
            &reg,
            &["run-history", "recent-documents-list"],
            dir.path(),
            UNIX_EPOCH,
        )
        .expect("cleared");
        let backup = report.backup.expect("backup");
        assert_eq!(
            restore_file(&reg, &backup).expect("restored"),
            5,
            "three Run values, one list value, one sub-key value"
        );
        assert_eq!(count(&reg, find("run-history").expect("item")), 3);
        assert_eq!(count(&reg, find("recent-documents-list").expect("item")), 2);
    }

    #[test]
    fn unknown_ids_and_a_failed_backup_change_nothing() {
        let reg = seeded();
        let dir = TempDir::new();
        let report = clear(
            &reg,
            &["Software\\Evil", "run-history"],
            dir.path(),
            UNIX_EPOCH,
        )
        .expect("runs");
        assert_eq!(report.failed.len(), 1, "the unknown id is reported");
        assert_eq!(report.cleared.len(), 1);

        let reg2 = seeded();
        let blocker = dir.write("blocked", 1);
        assert!(clear(&reg2, &["run-history"], &blocker, UNIX_EPOCH).is_err());
        assert_eq!(
            count(&reg2, find("run-history").expect("item")),
            3,
            "nothing was removed"
        );
        assert!(reg2.writes.borrow().is_empty());
    }

    #[test]
    fn restore_refuses_keys_that_are_not_history_lists() {
        let reg = FakeRegistry::default();
        let backup = Backup {
            created: 0,
            entries: vec![BackupEntry {
                hive: Hive::CurrentUser,
                view: View::Native,
                key: r"Software\Microsoft\Windows\CurrentVersion\Run".to_string(),
                keys: vec![(
                    String::new(),
                    vec![("evil".to_string(), Value::string("calc.exe"))],
                )],
            }],
            files: Vec::new(),
        };
        let results = restore(&reg, &backup);
        assert!(results[0].1.is_err());
        assert!(reg.writes.borrow().is_empty());
    }
}
