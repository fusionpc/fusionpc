//! What FusionPC's own installs put on the PC. Before each install the places installers write
//! to are listed (program folders, Start menu and desktop shortcuts, the uninstall and App Paths
//! registry keys, Run entries, services and scheduled tasks); after it they are listed again, and
//! what is new is kept with the winget id in `%APPDATA%\FusionPC\installed.json`. That record is
//! the exact answer to "what did this install create", for a later, complete uninstall.
//!
//! Listing only reads. Something else that changes the PC during an install (another program
//! updating itself) can end up in the record too; the uninstall reviews each item before removing.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::registry::{Hive, Registry, View};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const APP_PATHS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
const RUN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";
const TASKS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Schedule\TaskCache\Tree";

/// How deep the Start menu is walked; installers put shortcuts one or two folders down.
const SHORTCUT_DEPTH: usize = 3;

/// One listing of the places installers write to. Each entry is a full path or a full registry
/// path (`HKLM\...`, `HKCU\...`, with `(32-bit)` for the 32-bit view), so a record reads plainly.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub folders: BTreeSet<String>,
    pub shortcuts: BTreeSet<String>,
    pub uninstall_keys: BTreeSet<String>,
    pub app_paths: BTreeSet<String>,
    pub run_entries: BTreeSet<String>,
    pub services: BTreeSet<String>,
    pub tasks: BTreeSet<String>,
}

impl Snapshot {
    /// What is in `after` and was not in `self`.
    pub fn added(&self, after: &Snapshot) -> Snapshot {
        let new = |before: &BTreeSet<String>, now: &BTreeSet<String>| -> BTreeSet<String> {
            now.difference(before).cloned().collect()
        };
        Snapshot {
            folders: new(&self.folders, &after.folders),
            shortcuts: new(&self.shortcuts, &after.shortcuts),
            uninstall_keys: new(&self.uninstall_keys, &after.uninstall_keys),
            app_paths: new(&self.app_paths, &after.app_paths),
            run_entries: new(&self.run_entries, &after.run_entries),
            services: new(&self.services, &after.services),
            tasks: new(&self.tasks, &after.tasks),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.folders.len()
            + self.shortcuts.len()
            + self.uninstall_keys.len()
            + self.app_paths.len()
            + self.run_entries.len()
            + self.services.len()
            + self.tasks.len()
    }
}

fn hive_name(hive: Hive, view: View) -> String {
    let base = match hive {
        Hive::CurrentUser => "HKCU",
        Hive::LocalMachine => "HKLM",
    };
    match view {
        View::Native => base.to_string(),
        View::Wow32 => format!("{base} (32-bit)"),
    }
}

/// The places to look in each hive and view: per-user ones in HKCU, and both views of HKLM for
/// what 32-bit installers write.
const PLACES: [(Hive, View); 3] = [
    (Hive::CurrentUser, View::Native),
    (Hive::LocalMachine, View::Native),
    (Hive::LocalMachine, View::Wow32),
];

fn keys_under(reg: &dyn Registry, path: &str, out: &mut BTreeSet<String>) {
    for (hive, view) in PLACES {
        for key in reg.subkeys(hive, view, path).unwrap_or_default() {
            out.insert(format!("{}\\{path}\\{key}", hive_name(hive, view)));
        }
    }
}

fn values_under(reg: &dyn Registry, path: &str, out: &mut BTreeSet<String>) {
    for (hive, view) in PLACES {
        for (name, _) in reg.values(hive, view, path).unwrap_or_default() {
            out.insert(format!("{}\\{path} \u{b7} {name}", hive_name(hive, view)));
        }
    }
}

/// The folders directly inside `dir`.
fn folders_in(dir: &Path, out: &mut BTreeSet<String>) {
    for item in fs::read_dir(dir).into_iter().flatten().flatten() {
        if item.file_type().is_ok_and(|t| t.is_dir()) {
            out.insert(item.path().to_string_lossy().into_owned());
        }
    }
}

/// The shortcuts (`.lnk`, `.url`) inside `dir`, down to `depth` folders.
fn shortcuts_in(dir: &Path, depth: usize, out: &mut BTreeSet<String>) {
    for item in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = item.path();
        let Ok(kind) = item.file_type() else {
            continue;
        };
        if kind.is_dir() && !kind.is_symlink() && depth > 0 {
            shortcuts_in(&path, depth - 1, out);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"))
        {
            out.insert(path.to_string_lossy().into_owned());
        }
    }
}

/// The shortcuts in this user's and everyone's Start menu, which is what starts most programs.
/// Read-only.
pub fn start_menu_shortcuts(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let start_menu = PathBuf::from(r"Microsoft\Windows\Start Menu\Programs");
    let mut found = BTreeSet::new();
    for dir in ["APPDATA", "ProgramData"]
        .into_iter()
        .filter_map(|name| env(name).map(|p| PathBuf::from(p).join(&start_menu)))
    {
        shortcuts_in(&dir, SHORTCUT_DEPTH, &mut found);
    }
    found.into_iter().map(PathBuf::from).collect()
}

/// Lists the places installers write to. Read-only; a second or two.
pub fn take(reg: &dyn Registry, env: &dyn Fn(&str) -> Option<String>) -> Snapshot {
    let var = |name: &str| env(name).map(PathBuf::from);
    let mut snap = Snapshot::default();
    for dir in [
        var("ProgramFiles"),
        var("ProgramFiles(x86)"),
        var("LOCALAPPDATA").map(|p| p.join("Programs")),
    ]
    .into_iter()
    .flatten()
    {
        folders_in(&dir, &mut snap.folders);
    }
    let start_menu = PathBuf::from(r"Microsoft\Windows\Start Menu\Programs");
    for dir in [
        var("APPDATA").map(|p| p.join(&start_menu)),
        var("ProgramData").map(|p| p.join(&start_menu)),
    ]
    .into_iter()
    .flatten()
    {
        shortcuts_in(&dir, SHORTCUT_DEPTH, &mut snap.shortcuts);
    }
    for dir in [
        var("USERPROFILE").map(|p| p.join("Desktop")),
        var("PUBLIC").map(|p| p.join("Desktop")),
    ]
    .into_iter()
    .flatten()
    {
        shortcuts_in(&dir, 0, &mut snap.shortcuts);
    }
    keys_under(reg, UNINSTALL, &mut snap.uninstall_keys);
    keys_under(reg, APP_PATHS, &mut snap.app_paths);
    values_under(reg, RUN, &mut snap.run_entries);
    for key in reg
        .subkeys(Hive::LocalMachine, View::Native, SERVICES)
        .unwrap_or_default()
    {
        snap.services.insert(key);
    }
    for key in reg
        .subkeys(Hive::LocalMachine, View::Native, TASKS)
        .unwrap_or_default()
    {
        snap.tasks.insert(key);
    }
    snap
}

/// One install FusionPC did, and what it added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The winget package id.
    pub id: String,
    pub name: String,
    /// When it was installed, in seconds since 1970.
    pub time: u64,
    pub added: Snapshot,
}

/// `%APPDATA%\FusionPC\installed.json`.
pub fn default_path(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    env("APPDATA").map(|a| PathBuf::from(a).join("FusionPC").join("installed.json"))
}

/// The records, oldest first. A missing file means none; a damaged one is an error, so a record
/// is never lost by being written over.
pub fn load(path: &Path) -> io::Result<Vec<Record>> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {e}", path.display()),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Adds a record, writing the file in one step (a temporary file renamed over it).
pub fn append(path: &Path, record: Record) -> io::Result<()> {
    let mut records = load(path)?;
    // A reinstall replaces the earlier record of the same program, keeping what both added.
    if let Some(old) = records
        .iter()
        .position(|r| r.id.eq_ignore_ascii_case(&record.id))
    {
        let earlier = records.remove(old);
        let mut merged = record;
        merged.added = merge(&earlier.added, &merged.added);
        records.push(merged);
    } else {
        records.push(record);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    fs::write(
        &temporary,
        serde_json::to_string_pretty(&records).map_err(io::Error::other)?,
    )?;
    fs::rename(&temporary, path)
}

fn merge(a: &Snapshot, b: &Snapshot) -> Snapshot {
    let both = |x: &BTreeSet<String>, y: &BTreeSet<String>| x.union(y).cloned().collect();
    Snapshot {
        folders: both(&a.folders, &b.folders),
        shortcuts: both(&a.shortcuts, &b.shortcuts),
        uninstall_keys: both(&a.uninstall_keys, &b.uninstall_keys),
        app_paths: both(&a.app_paths, &b.app_paths),
        run_entries: both(&a.run_entries, &b.run_entries),
        services: both(&a.services, &b.services),
        tasks: both(&a.tasks, &b.tasks),
    }
}

/// Installs one catalog program with `installer` (normally [`crate::install::install`]) and
/// records what it added. The install's own result comes back whatever happens to the record; a
/// record that cannot be saved is reported in the second value.
pub fn install_recorded(
    installer: &dyn Fn(&str) -> io::Result<()>,
    reg: &dyn Registry,
    env: &dyn Fn(&str) -> Option<String>,
    id: &str,
    now: SystemTime,
) -> (io::Result<()>, Option<String>) {
    let catalog = crate::install::catalog();
    let Some(program) = catalog.find(id) else {
        return (
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{id:?} is not in FusionPC's program list"),
            )),
            None,
        );
    };
    let before = take(reg, env);
    let result = installer(&program.id);
    if result.is_err() {
        return (result, None);
    }
    let added = before.added(&take(reg, env));
    let record = Record {
        id: program.id.clone(),
        name: program.name.clone(),
        time: now
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        added,
    };
    let problem = match default_path(env) {
        Some(path) => append(&path, record)
            .err()
            .map(|e| format!("what it added could not be recorded: {e}")),
        None => Some("what it added could not be recorded: no APPDATA folder".to_string()),
    };
    (result, problem)
}

/// The record of an installed program, found by its uninstall key name (what the Programs list
/// knows it by) or, failing that, by a program name that starts with the recorded name ("7-Zip"
/// for "7-Zip 24.08 (x64)").
pub fn record_for<'a>(records: &'a [Record], key: &str, name: &str) -> Option<&'a Record> {
    let suffix = format!("\\{}", key.to_lowercase());
    records
        .iter()
        .find(|r| {
            !key.is_empty()
                && r.added
                    .uninstall_keys
                    .iter()
                    .any(|k| k.to_lowercase().ends_with(&suffix))
        })
        .or_else(|| {
            let name = name.to_lowercase();
            records
                .iter()
                .find(|r| !r.name.is_empty() && name.starts_with(&r.name.to_lowercase()))
        })
}

/// The folders and shortcuts the install created that are still there, for the review after the
/// program's own uninstaller.
pub fn paths_still_there(record: &Record, exists: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    record
        .added
        .folders
        .iter()
        .chain(&record.added.shortcuts)
        .map(PathBuf::from)
        .filter(|p| exists(p))
        .collect()
}

/// Whether a registry entry is one the install created, compared the way the record writes it
/// (`HKLM (32-bit)\key` or `HKCU\key · value`), ignoring case as Windows does.
pub fn holds_issue(record: &Record, issue: &crate::regclean::Issue) -> bool {
    let place = format!("{}\\{}", hive_name(issue.hive, issue.view), issue.key);
    let wanted = match &issue.name {
        Some(name) => format!("{place} \u{b7} {name}"),
        None => place,
    }
    .to_lowercase();
    let a = &record.added;
    a.uninstall_keys
        .iter()
        .chain(&a.app_paths)
        .chain(&a.run_entries)
        .any(|entry| entry.to_lowercase() == wanted)
}

/// Services and scheduled tasks the install added that are still there. FusionPC does not remove
/// them (a program's own uninstaller does); the review only says so.
pub fn services_and_tasks(record: &Record, reg: &dyn Registry) -> Vec<String> {
    let present = |path: &str, name: &str| {
        reg.subkeys(Hive::LocalMachine, View::Native, path)
            .unwrap_or_default()
            .iter()
            .any(|k| k.eq_ignore_ascii_case(name))
    };
    record
        .added
        .services
        .iter()
        .filter(|s| present(SERVICES, s))
        .map(|s| format!("the service {s}"))
        .chain(
            record
                .added
                .tasks
                .iter()
                .filter(|t| present(TASKS, t))
                .map(|t| format!("the scheduled task {t}")),
        )
        .collect()
}

/// Drops a program's record once it is uninstalled.
pub fn forget(path: &Path, id: &str) -> io::Result<()> {
    let mut records = load(path)?;
    let before = records.len();
    records.retain(|r| !r.id.eq_ignore_ascii_case(id));
    if records.len() == before {
        return Ok(());
    }
    let temporary = path.with_extension("json.tmp");
    fs::write(
        &temporary,
        serde_json::to_string_pretty(&records).map_err(io::Error::other)?,
    )?;
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Value;
    use crate::registry::fake::FakeRegistry;
    use crate::testutil::TempDir;
    use std::time::Duration;

    #[test]
    fn a_snapshot_lists_folders_shortcuts_and_registry_places() {
        let dir = TempDir::new();
        dir.write(r"pf\Old App\a.exe", 1);
        dir.write(
            r"appdata\Microsoft\Windows\Start Menu\Programs\Tools\Thing.lnk",
            1,
        );
        dir.write(
            r"appdata\Microsoft\Windows\Start Menu\Programs\readme.txt",
            1,
        );
        dir.write(r"home\Desktop\Game.url", 1);
        let root = dir.path().to_path_buf();
        let env = move |name: &str| {
            let sub = match name {
                "ProgramFiles" => "pf",
                "APPDATA" => "appdata",
                "USERPROFILE" => "home",
                _ => return None,
            };
            Some(root.join(sub).to_string_lossy().into_owned())
        };
        let reg = FakeRegistry::default();
        reg.put_string(
            Hive::LocalMachine,
            View::Wow32,
            &format!(r"{UNINSTALL}\OldApp"),
            "DisplayName",
            "Old App",
        );
        reg.put(
            Hive::CurrentUser,
            View::Native,
            RUN,
            "Helper",
            Value::string("x.exe"),
        );
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{SERVICES}\OldSvc"),
            "Start",
            "2",
        );

        let snap = take(&reg, &env);
        assert_eq!(snap.folders.len(), 1);
        assert!(snap.folders.iter().all(|f| f.ends_with("Old App")));
        assert_eq!(snap.shortcuts.len(), 2, "{:?}", snap.shortcuts);
        // Registry names compare ignoring case (the fake gives them back in lowercase).
        let wanted = format!(r"HKLM (32-bit)\{UNINSTALL}\OldApp");
        assert!(
            snap.uninstall_keys
                .iter()
                .any(|k| k.eq_ignore_ascii_case(&wanted)),
            "{:?}",
            snap.uninstall_keys
        );
        assert!(
            snap.run_entries
                .contains(&format!("HKCU\\{RUN} \u{b7} Helper"))
        );
        assert!(snap.services.contains("oldsvc"));
    }

    #[test]
    fn added_keeps_only_what_is_new() {
        let mut before = Snapshot::default();
        before.folders.insert("C:\\A".into());
        let mut after = before.clone();
        after.folders.insert("C:\\B".into());
        after.services.insert("NewSvc".into());
        let added = before.added(&after);
        assert_eq!(added.len(), 2);
        assert!(added.folders.contains("C:\\B") && !added.folders.contains("C:\\A"));
        assert!(before.added(&before).is_empty());
    }

    #[test]
    fn records_are_kept_and_a_reinstall_merges_into_one() {
        let dir = TempDir::new();
        let path = dir.path().join("installed.json");
        assert!(load(&path).expect("no file is fine").is_empty());
        let record = |folder: &str| {
            let mut added = Snapshot::default();
            added.folders.insert(folder.into());
            Record {
                id: "7zip.7zip".into(),
                name: "7-Zip".into(),
                time: 1,
                added,
            }
        };
        append(&path, record("C:\\7-Zip")).expect("saved");
        append(&path, record("C:\\7-Zip extra")).expect("saved");
        let records = load(&path).expect("read");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].added.folders.len(), 2);
        std::fs::write(&path, "{ broken").expect("write");
        assert!(load(&path).is_err());
        assert!(
            append(&path, record("C:\\x")).is_err(),
            "a damaged file is not written over"
        );
    }

    /// On a real PC: run with `--ignored` to see how long a listing takes and how big it is.
    #[test]
    #[ignore = "reads this PC"]
    fn a_real_snapshot_is_quick() {
        let start = std::time::Instant::now();
        let snap = take(&crate::registry::SystemRegistry, &crate::scan::system_env);
        let took = start.elapsed();
        println!("{} items in {took:?}", snap.len());
        assert!(!snap.is_empty());
        assert!(took < Duration::from_secs(10), "{took:?}");
    }

    fn seven_zip() -> Record {
        let mut added = Snapshot::default();
        added.folders.insert(r"C:\Program Files\7-Zip".into());
        added
            .shortcuts
            .insert(r"C:\Start\7-Zip File Manager.lnk".into());
        added
            .uninstall_keys
            .insert(format!(r"HKLM\{UNINSTALL}\7-Zip"));
        added
            .run_entries
            .insert(format!("HKCU\\{RUN} \u{b7} 7zHelper"));
        added.services.insert("SevenSvc".into());
        Record {
            id: "7zip.7zip".into(),
            name: "7-Zip".into(),
            time: 1,
            added,
        }
    }

    #[test]
    fn a_program_finds_its_record_by_key_or_by_name() {
        let records = vec![seven_zip()];
        assert!(record_for(&records, "7-Zip", "anything").is_some());
        assert!(record_for(&records, "{GUID}", "7-Zip 24.08 (x64)").is_some());
        assert!(record_for(&records, "{GUID}", "Other").is_none());
    }

    #[test]
    fn what_is_still_there_and_which_registry_entries_it_made_are_known() {
        let record = seven_zip();
        let left = paths_still_there(&record, &|p| p.to_string_lossy().ends_with("7-Zip"));
        assert_eq!(left, [PathBuf::from(r"C:\Program Files\7-Zip")]);
        let issue = |key: &str, name: Option<&str>, hive| crate::regclean::Issue {
            kind: crate::regclean::Kind::MissingStartupProgram,
            hive,
            view: View::Native,
            key: key.into(),
            name: name.map(String::from),
            missing: r"C:\gone.exe".into(),
        };
        // Same entry, different case in the key path, as Windows allows.
        assert!(holds_issue(
            &record,
            &issue(
                r"Software\Microsoft\Windows\CurrentVersion\Run",
                Some("7zHelper"),
                Hive::CurrentUser
            )
        ));
        assert!(holds_issue(
            &record,
            &issue(&format!(r"{UNINSTALL}\7-Zip"), None, Hive::LocalMachine)
        ));
        assert!(!holds_issue(
            &record,
            &issue(
                r"Software\Microsoft\Windows\CurrentVersion\Run",
                Some("Other"),
                Hive::CurrentUser
            )
        ));
        let reg = FakeRegistry::default();
        assert!(
            services_and_tasks(&record, &reg).is_empty(),
            "gone, so not mentioned"
        );
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{SERVICES}\SevenSvc"),
            "Start",
            "2",
        );
        assert_eq!(services_and_tasks(&record, &reg), ["the service SevenSvc"]);
    }

    #[test]
    fn a_record_is_forgotten_once_the_program_is_gone() {
        let dir = TempDir::new();
        let path = dir.path().join("installed.json");
        append(&path, seven_zip()).expect("saved");
        forget(&path, "7ZIP.7ZIP").expect("forgotten");
        assert!(load(&path).expect("read").is_empty());
        forget(&path, "Not.There").expect("nothing to forget is fine");
    }

    #[test]
    fn an_install_records_the_folder_it_created() {
        let dir = TempDir::new();
        dir.write(r"pf\Existing\x.exe", 1);
        let root = dir.path().to_path_buf();
        let env = {
            let root = root.clone();
            move |name: &str| {
                let sub = match name {
                    "ProgramFiles" => "pf",
                    "LOCALAPPDATA" => "local",
                    "APPDATA" => "appdata",
                    _ => return None,
                };
                Some(root.join(sub).to_string_lossy().into_owned())
            }
        };
        let reg = FakeRegistry::default();
        let program_files = root.join("pf");
        let runner = |id: &str| {
            assert_eq!(id, "7zip.7zip");
            fs::create_dir_all(program_files.join("7-Zip"))
        };
        let (result, problem) =
            install_recorded(&runner, &reg, &env, "7zip.7zip", SystemTime::UNIX_EPOCH);
        assert!(result.is_ok() && problem.is_none(), "{problem:?}");
        let records = load(&root.join(r"appdata\FusionPC\installed.json")).expect("read");
        assert_eq!(records.len(), 1);
        let folders: Vec<&String> = records[0].added.folders.iter().collect();
        assert_eq!(folders.len(), 1);
        assert!(folders[0].ends_with("7-Zip"), "{folders:?}");

        let (refused, _) =
            install_recorded(&runner, &reg, &env, "Evil.Thing", SystemTime::UNIX_EPOCH);
        assert!(refused.is_err());
    }
}
