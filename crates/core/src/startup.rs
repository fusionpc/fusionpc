//! Startup apps: what starts when you sign in, and a way to switch each item off and on.
//!
//! Items come from the `Run` registry keys (this user, all users, and 32-bit programs on 64-bit
//! Windows) and from the two Startup folders. Switching an item off does what Task Manager does:
//! it records the choice in the `StartupApproved` key, and Windows then skips the item. Nothing is
//! deleted, so switching it on again restores it exactly. Items for all users need administrator
//! rights to change.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::registry::{Hive, Registry, Value, View, expanded_string};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where a Store app's start-up tasks are kept for this user: one key per package, one per task,
/// with a `State` number (0 or 1 off, 2 on; 3 and 4 are decided by policy).
const PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Source {
    /// `HKCU\...\Run`: this user.
    UserRegistry,
    /// `HKLM\...\Run`: everyone.
    MachineRegistry,
    /// `HKLM\...\Run` as 32-bit programs see it.
    MachineRegistry32,
    /// The Startup folder of this user.
    UserFolder,
    /// The Startup folder for everyone.
    MachineFolder,
    /// A Store app's start-up task (Teams, Phone Link): the entry's name is the task, its command
    /// the package it belongs to.
    StoreTask,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::UserRegistry => "Your account (registry)",
            Source::MachineRegistry => "All users (registry)",
            Source::MachineRegistry32 => "All users, 32-bit (registry)",
            Source::UserFolder => "Your Startup folder",
            Source::MachineFolder => "All users' Startup folder",
            Source::StoreTask => "Store app",
        }
    }

    /// Changing items from this source needs administrator rights.
    pub fn needs_admin(self) -> bool {
        matches!(
            self,
            Source::MachineRegistry | Source::MachineRegistry32 | Source::MachineFolder
        )
    }

    fn hive(self) -> Hive {
        match self {
            Source::UserRegistry | Source::UserFolder | Source::StoreTask => Hive::CurrentUser,
            _ => Hive::LocalMachine,
        }
    }

    fn view(self) -> View {
        match self {
            Source::MachineRegistry32 => View::Wow32,
            _ => View::Native,
        }
    }

    pub fn is_folder(self) -> bool {
        matches!(self, Source::UserFolder | Source::MachineFolder)
    }

    /// The `StartupApproved` sub-key that records this source's on/off choices.
    fn approved_key(self) -> String {
        let leaf = match self {
            Source::UserRegistry | Source::MachineRegistry => "Run",
            Source::MachineRegistry32 => "Run32",
            Source::UserFolder | Source::MachineFolder => "StartupFolder",
            Source::StoreTask => "StoreTask",
        };
        format!("{APPROVED}\\{leaf}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupEntry {
    /// The value name, or the file name for a folder item.
    pub name: String,
    /// What runs: the command line, or the path of the file in the Startup folder.
    pub command: String,
    pub source: Source,
    pub enabled: bool,
}

/// Whether the 12-byte `StartupApproved` value says the item is switched off. The first byte
/// is even (2, 6) for on and odd (3, 7) for off.
fn disabled_by(value: &Value) -> bool {
    value.data.first().is_some_and(|b| b & 1 == 1)
}

fn startup_folder(source: Source, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let (variable, tail) = match source {
        Source::UserFolder => ("APPDATA", r"Microsoft\Windows\Start Menu\Programs\Startup"),
        Source::MachineFolder => (
            "ProgramData",
            r"Microsoft\Windows\Start Menu\Programs\StartUp",
        ),
        _ => return None,
    };
    env(variable).map(|base| PathBuf::from(base).join(tail))
}

/// Everything that starts with Windows, in a stable order.
pub fn list(reg: &dyn Registry, env: &dyn Fn(&str) -> Option<String>) -> Vec<StartupEntry> {
    let mut entries = Vec::new();
    for source in [
        Source::UserRegistry,
        Source::MachineRegistry,
        Source::MachineRegistry32,
    ] {
        let approved = reg
            .values(source.hive(), source.view(), &source.approved_key())
            .unwrap_or_default();
        for (name, value) in reg
            .values(source.hive(), source.view(), RUN)
            .unwrap_or_default()
        {
            if name.is_empty() {
                continue;
            }
            let enabled = !approved
                .iter()
                .any(|(n, v)| n.eq_ignore_ascii_case(&name) && disabled_by(v));
            entries.push(StartupEntry {
                command: expanded_string(&value, env).unwrap_or_default(),
                name,
                source,
                enabled,
            });
        }
    }
    for source in [Source::UserFolder, Source::MachineFolder] {
        let Some(folder) = startup_folder(source, env) else {
            continue;
        };
        let approved = reg
            .values(source.hive(), source.view(), &source.approved_key())
            .unwrap_or_default();
        let Ok(read) = fs::read_dir(&folder) else {
            continue;
        };
        let mut files: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for path in files {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let enabled = !approved
                .iter()
                .any(|(n, v)| n.eq_ignore_ascii_case(&name) && disabled_by(v));
            entries.push(StartupEntry {
                command: path.to_string_lossy().into_owned(),
                name,
                source,
                enabled,
            });
        }
    }
    for package in reg
        .subkeys(Hive::CurrentUser, View::Native, PACKAGES)
        .unwrap_or_default()
    {
        let package_path = format!(r"{PACKAGES}\{package}");
        for task in reg
            .subkeys(Hive::CurrentUser, View::Native, &package_path)
            .unwrap_or_default()
        {
            let state = reg
                .get(
                    Hive::CurrentUser,
                    View::Native,
                    &format!(r"{package_path}\{task}"),
                    "State",
                )
                .ok()
                .flatten()
                .and_then(|value| value.as_dword());
            // Other keys of a package (its URI handlers, its splash screens) have no State.
            if let Some(state @ 0..=2) = state {
                entries.push(StartupEntry {
                    name: task,
                    command: package.clone(),
                    source: Source::StoreTask,
                    enabled: state == 2,
                });
            }
        }
    }
    entries
}

/// The value Windows stores for a switched-off item: 3, then zeros, then the time as a Windows
/// FILETIME.
fn disabled_value(now: SystemTime) -> Value {
    // 100-nanosecond ticks between 1601-01-01 and 1970-01-01.
    const EPOCH_GAP: u64 = 116_444_736_000_000_000;
    let ticks = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().saturating_mul(10_000_000))
        .saturating_add(EPOCH_GAP);
    let mut data = vec![3, 0, 0, 0];
    data.extend(ticks.to_le_bytes());
    Value::binary(&data)
}

fn enabled_value() -> Value {
    Value::binary(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
}

/// Switches an item on or off.
pub fn set_enabled(
    reg: &dyn Registry,
    entry: &StartupEntry,
    enabled: bool,
    now: SystemTime,
) -> io::Result<()> {
    if entry.source == Source::StoreTask {
        return reg.set(
            Hive::CurrentUser,
            View::Native,
            &format!(r"{PACKAGES}\{}\{}", entry.command, entry.name),
            "State",
            &Value::dword(if enabled { 2 } else { 1 }),
        );
    }
    let value = if enabled {
        enabled_value()
    } else {
        disabled_value(now)
    };
    reg.set(
        entry.source.hive(),
        entry.source.view(),
        &entry.source.approved_key(),
        &entry.name,
        &value,
    )
}

/// Removes a registry item for good (its `Run` value and its on/off record) and returns what the
/// value held, so the caller can say what was removed. Items in a Startup folder are files and
/// can only be switched off here.
pub fn remove(reg: &dyn Registry, entry: &StartupEntry) -> io::Result<Value> {
    if entry.source.is_folder() || entry.source == Source::StoreTask {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "items in a Startup folder and tasks of Store apps can be switched off, not removed",
        ));
    }
    let held = reg
        .get(entry.source.hive(), entry.source.view(), RUN, &entry.name)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the item is already gone"))?;
    reg.delete_value(entry.source.hive(), entry.source.view(), RUN, &entry.name)?;
    reg.delete_value(
        entry.source.hive(),
        entry.source.view(),
        &entry.source.approved_key(),
        &entry.name,
    )?;
    Ok(held)
}

// ----- removing for good, with a copy kept to put it back -----

/// The file the copies of removed items are kept in.
pub const REMOVED_FILE: &str = "startup-removed.json";

/// A startup item removed from its `Run` key, with what it held, so it can be put back exactly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    pub entry: StartupEntry,
    /// The `Run` value as it was.
    pub run: Value,
    /// Its on/off record in `StartupApproved`, if it had one.
    pub approved: Option<Value>,
    /// When it was removed, in seconds since 1970.
    pub when: u64,
}

/// `%APPDATA%\FusionPC\startup-removed.json`: the copies of this account's own items.
pub fn user_removed_file() -> Option<PathBuf> {
    crate::appsettings::data_dir().map(|dir| dir.join(REMOVED_FILE))
}

/// The copies of items for every account, in the folder only administrators may change
/// (`regclean::machine_backup_dir`): a copy a standard account could edit would let it choose
/// what an administrator's Put back starts for everyone.
pub fn machine_removed_file() -> Option<PathBuf> {
    crate::regclean::machine_backup_dir().map(|dir| dir.join(REMOVED_FILE))
}

/// The file to keep a copy of an item from `source` in, its folder made ready (the protected
/// one needs an administrator, as changing such an item does).
pub fn file_for(source: Source) -> io::Result<PathBuf> {
    if source.needs_admin() {
        Ok(crate::regclean::protected_backup_dir()?.join(REMOVED_FILE))
    } else {
        user_removed_file()
            .ok_or_else(|| io::Error::other("Windows would not say where your AppData folder is"))
    }
}

/// The copies kept in `path`; none when there is no file yet.
pub fn load_removed(path: &Path) -> io::Result<Vec<Removed>> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the file of removed startup items is damaged: {e}"),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn save_removed(path: &Path, list: &[Removed]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("json.tmp");
    fs::write(
        &temporary,
        serde_json::to_string_pretty(list).map_err(io::Error::other)?,
    )?;
    fs::rename(&temporary, path)
}

fn same_item(a: &StartupEntry, source: Source, name: &str) -> bool {
    a.source == source && a.name.eq_ignore_ascii_case(name)
}

/// Removes a registry item for good, as [`remove`] does, after keeping a copy of its `Run` value
/// and its on/off record in `file`. Nothing is removed when the copy cannot be kept; when the
/// removal fails, the copy is taken out again.
pub fn remove_kept(
    reg: &dyn Registry,
    entry: &StartupEntry,
    file: &Path,
    now: SystemTime,
) -> io::Result<Value> {
    if entry.source.is_folder() || entry.source == Source::StoreTask {
        return remove(reg, entry);
    }
    let run = reg
        .get(entry.source.hive(), entry.source.view(), RUN, &entry.name)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the item is already gone"))?;
    let approved = reg.get(
        entry.source.hive(),
        entry.source.view(),
        &entry.source.approved_key(),
        &entry.name,
    )?;
    let before = load_removed(file)?;
    let mut list = before.clone();
    list.retain(|r| !same_item(&r.entry, entry.source, &entry.name));
    list.push(Removed {
        entry: entry.clone(),
        run,
        approved,
        when: now
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    });
    save_removed(file, &list)?;
    match remove(reg, entry) {
        Ok(held) => Ok(held),
        Err(e) => {
            let _ = save_removed(file, &before);
            Err(e)
        }
    }
}

/// Puts the removed item `name` from `source` back exactly as it was, from its copy in `file`,
/// and forgets the copy. `protected` says whether `file` is in the folder only administrators may
/// change; an item for every account is put back only from there. Refuses to overwrite an item
/// of that name that starts with Windows again.
pub fn put_back(
    reg: &dyn Registry,
    file: &Path,
    source: Source,
    name: &str,
    protected: bool,
) -> io::Result<StartupEntry> {
    let mut list = load_removed(file)?;
    let at = list
        .iter()
        .position(|r| same_item(&r.entry, source, name))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no copy of it is kept"))?;
    if source.is_folder() || source == Source::StoreTask {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the file of removed startup items is damaged: it lists an item that is not removed this way",
        ));
    }
    if source.needs_admin() && !protected {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "an item for every account, and its copy is in a folder any program can change, so it is not put back",
        ));
    }
    if reg.get(source.hive(), source.view(), RUN, name)?.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "an item of that name starts with Windows again; it is left as it is",
        ));
    }
    let removed = list.remove(at);
    reg.set(
        source.hive(),
        source.view(),
        RUN,
        &removed.entry.name,
        &removed.run,
    )?;
    if let Some(approved) = &removed.approved {
        reg.set(
            source.hive(),
            source.view(),
            &source.approved_key(),
            &removed.entry.name,
            approved,
        )?;
    }
    save_removed(file, &list)?;
    Ok(removed.entry)
}

/// Every copy kept, with the file it is in: this account's own items, then those for every
/// account from the protected folder. An item for every account found in the account's own file
/// is left out: FusionPC never keeps one there.
pub fn all_removed() -> Vec<(Removed, PathBuf)> {
    let mut found = Vec::new();
    if let Some(file) = user_removed_file() {
        for r in load_removed(&file).unwrap_or_default() {
            if !r.entry.source.needs_admin() {
                found.push((r, file.clone()));
            }
        }
    }
    if let Some(file) = machine_removed_file() {
        for r in load_removed(&file).unwrap_or_default() {
            if r.entry.source.needs_admin() {
                found.push((r, file.clone()));
            }
        }
    }
    found
}

/// Why a startup app should keep starting with Windows even when it slows the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needed {
    /// The antivirus or Windows Security: switching it off leaves the PC less protected.
    Security,
    /// A virtual machine's guest tools: the screen, mouse and shared folders need them.
    VirtualMachine,
}

impl Needed {
    /// The short reason shown beside the item.
    pub fn reason(self) -> &'static str {
        match self {
            Needed::Security => "Needed: keeps your PC protected",
            Needed::VirtualMachine => "Needed: this PC is a virtual machine and uses it",
        }
    }
}

/// Programs that protect the PC, by the file that starts or the maker's folder.
const SECURITY_FILES: &[&str] = &[
    "securityhealthsystray.exe",
    "msascuil.exe",
    "avp.exe",
    "avpui.exe",
    "egui.exe",
    "mbamtray.exe",
    "avgui.exe",
    "avastui.exe",
    "mcuicnt.exe",
    "bdagent.exe",
];
const SECURITY_MAKERS: &[&str] = &[
    "norton",
    "avast",
    "avg",
    "kaspersky",
    "eset",
    "bitdefender",
    "mcafee",
    "malwarebytes",
    "sophos",
    "avira",
    "f-secure",
    "webroot",
];
/// Virtual machine guest tools: VMware, VirtualBox, Parallels and QEMU.
const VIRTUAL_MACHINE_FILES: &[&str] = &[
    "vmtoolsd.exe",
    "vboxtray.exe",
    "prl_cc.exe",
    "prl_tools.exe",
    "qemu-ga.exe",
];

/// Whether `entry` is one that should keep starting: an antivirus or a virtual machine's guest
/// tools. Matched by whole words of the command line (file and folder names), not by parts of
/// words, so "savgame.exe" is not AVG.
pub fn needed(entry: &StartupEntry) -> Option<Needed> {
    let command = entry.command.to_lowercase();
    let words: Vec<&str> = command
        .split(|c: char| c == '\\' || c == '/' || c == '"' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect();
    let has = |list: &[&str]| words.iter().any(|word| list.contains(word));
    let pair =
        |first: &str, second: &str| words.windows(2).any(|w| w[0] == first && w[1] == second);
    if has(SECURITY_FILES) || has(SECURITY_MAKERS) || pair("trend", "micro") {
        return Some(Needed::Security);
    }
    if has(VIRTUAL_MACHINE_FILES) || pair("vmware", "tools") {
        return Some(Needed::VirtualMachine);
    }
    None
}

/// The file an item runs, found the way Windows reads a command line: a quoted path ends at the
/// closing quote, an unquoted one grows word by word until it names a file (adding `.exe` when the
/// name has no extension). `None` when nothing on the line is a file. `is_file` asks the disk, so
/// tests can use a fake.
pub fn executable(
    entry: &StartupEntry,
    env: &dyn Fn(&str) -> Option<String>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let command = crate::paths::expand_env(entry.command.trim(), env).ok()?;
    let found = |candidate: &str| -> Option<PathBuf> {
        let plain = PathBuf::from(candidate);
        if is_file(&plain) {
            return Some(plain);
        }
        let with_exe = PathBuf::from(format!("{candidate}.exe"));
        (plain.extension().is_none() && is_file(&with_exe)).then_some(with_exe)
    };
    if entry.source.is_folder() {
        return found(&command);
    }
    if let Some(quoted) = command.strip_prefix('"') {
        return found(quoted.split('"').next().unwrap_or_default());
    }
    let mut end = 0;
    for word in command.split(' ') {
        end += word.len();
        if let Some(path) = found(&command[..end]) {
            return Some(path);
        }
        end += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::fake::FakeRegistry;
    use crate::testutil::TempDir;
    use std::time::Duration;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn security_and_virtual_machine_helpers_are_needed_and_other_apps_are_not() {
        let needed_for = |name: &str, command: &str| {
            needed(&StartupEntry {
                name: name.into(),
                command: command.into(),
                source: Source::MachineRegistry,
                enabled: true,
            })
        };
        assert_eq!(
            needed_for(
                "SecurityHealth",
                r"C:\WINDOWS\system32\SecurityHealthSystray.exe"
            ),
            Some(Needed::Security)
        );
        assert_eq!(
            needed_for(
                "VMware User Process",
                r#""C:\Program Files\VMware\VMware Tools\vmtoolsd.exe" -n vmusr"#
            ),
            Some(Needed::VirtualMachine)
        );
        assert_eq!(
            needed_for(
                "Norton",
                r#""C:\Program Files\Norton Security\Engine\NortonUI.exe""#
            ),
            Some(Needed::Security)
        );
        assert_eq!(
            needed_for("VBoxTray", r"C:\Windows\System32\VBoxTray.exe"),
            Some(Needed::VirtualMachine)
        );
        assert_eq!(
            needed_for("Spotify", r"C:\Spotify\Spotify.exe --autostart"),
            None
        );
        // Not any name with "avg" in it.
        assert_eq!(needed_for("Savgame sync", r"C:\Tools\savgame.exe"), None);
    }

    fn item(command: &str, source: Source) -> StartupEntry {
        StartupEntry {
            name: "x".into(),
            command: command.into(),
            source,
            enabled: true,
        }
    }

    #[test]
    fn a_store_apps_start_up_task_is_listed_and_switched_with_its_state() {
        let reg = FakeRegistry::default();
        let package = format!(r"{PACKAGES}\MSTeams_8wekyb3d8bbwe");
        reg.put(
            Hive::CurrentUser,
            View::Native,
            &format!(r"{package}\TeamsTfwStartupTask"),
            "State",
            Value::dword(2),
        );
        // A key of the package that is not a task has no State.
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            &format!(r"{package}\SplashScreen"),
            "x",
            "y",
        );
        let listed = list(&reg, &no_env);
        assert_eq!(listed.len(), 1, "{listed:?}");
        let task = &listed[0];
        assert!(task.enabled && task.source == Source::StoreTask);
        // The fake registry keeps key names in lower case.
        assert!(task.name.eq_ignore_ascii_case("TeamsTfwStartupTask"));
        assert!(task.command.eq_ignore_ascii_case("MSTeams_8wekyb3d8bbwe"));
        set_enabled(&reg, task, false, SystemTime::now()).unwrap();
        assert!(!list(&reg, &no_env)[0].enabled);
        set_enabled(&reg, task, true, SystemTime::now()).unwrap();
        assert!(list(&reg, &no_env)[0].enabled);
        assert!(remove(&reg, task).is_err());
    }

    #[test]
    fn the_program_is_found_in_quoted_unquoted_and_expanded_commands() {
        let files = [
            r"C:\Program Files\App\app.exe",
            r"C:\Tools\tool.exe",
            r"C:\Users\me\AppData\Local\Spot\spot.exe",
        ];
        let is_file = |p: &Path| files.iter().any(|f| Path::new(f) == p);
        let env =
            |name: &str| (name == "LOCALAPPDATA").then(|| r"C:\Users\me\AppData\Local".to_string());
        let find = |command: &str, source| executable(&item(command, source), &env, &is_file);
        let user = Source::UserRegistry;

        assert_eq!(
            find(r#""C:\Program Files\App\app.exe" --background"#, user),
            Some(PathBuf::from(r"C:\Program Files\App\app.exe"))
        );
        assert_eq!(
            find(r"C:\Program Files\App\app.exe /minimized", user),
            Some(PathBuf::from(r"C:\Program Files\App\app.exe"))
        );
        assert_eq!(
            find(r"C:\Tools\tool -x", user),
            Some(PathBuf::from(r"C:\Tools\tool.exe"))
        );
        assert_eq!(
            find(r"%LOCALAPPDATA%\Spot\spot.exe --autostart", user),
            Some(PathBuf::from(r"C:\Users\me\AppData\Local\Spot\spot.exe"))
        );
        assert_eq!(find(r"C:\Gone\gone.exe", user), None);
        assert_eq!(find(r"%NOPE%\x.exe", user), None);
        assert_eq!(find("", user), None);
        assert_eq!(
            find(r"C:\Tools\tool.exe", Source::UserFolder),
            Some(PathBuf::from(r"C:\Tools\tool.exe"))
        );
    }

    fn seeded() -> FakeRegistry {
        let reg = FakeRegistry::default();
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            RUN,
            "Spotify",
            r"C:\Users\me\Spotify.exe --autostart",
        );
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            RUN,
            "Updater",
            r"C:\Program Files\App\upd.exe",
        );
        reg.put_string(
            Hive::LocalMachine,
            View::Wow32,
            RUN,
            "OldTool",
            r"C:\Program Files (x86)\Old\old.exe",
        );
        reg
    }

    #[test]
    fn items_from_all_run_keys_are_listed_with_their_source() {
        let entries = list(&seeded(), &no_env);
        let found: Vec<(&str, Source, bool)> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.source, e.enabled))
            .collect();
        assert_eq!(
            found,
            [
                ("Spotify", Source::UserRegistry, true),
                ("Updater", Source::MachineRegistry, true),
                ("OldTool", Source::MachineRegistry32, true),
            ]
        );
        assert!(entries[0].command.contains("--autostart"));
        assert!(Source::MachineRegistry.needs_admin() && !Source::UserRegistry.needs_admin());
    }

    #[test]
    fn switching_off_writes_the_approved_value_windows_reads_and_back_on_restores_it() {
        let reg = seeded();
        let entries = list(&reg, &no_env);
        let spotify = &entries[0];
        set_enabled(
            &reg,
            spotify,
            false,
            UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        )
        .expect("off");
        let stored = reg
            .get(
                Hive::CurrentUser,
                View::Native,
                &Source::UserRegistry.approved_key(),
                "Spotify",
            )
            .expect("get")
            .expect("value");
        assert_eq!(stored.kind, 3, "binary");
        assert_eq!(stored.data.len(), 12);
        assert_eq!(stored.data[0], 3);
        // 1,700,000,000 s after 1970 is this many 100 ns ticks after 1601.
        let ticks = u64::from_le_bytes(stored.data[4..12].try_into().expect("8 bytes"));
        assert_eq!(ticks, 116_444_736_000_000_000 + 1_700_000_000 * 10_000_000);
        assert!(!list(&reg, &no_env)[0].enabled);
        // The Run value itself is untouched.
        assert!(
            reg.get(Hive::CurrentUser, View::Native, RUN, "Spotify")
                .expect("get")
                .is_some()
        );

        set_enabled(&reg, spotify, true, UNIX_EPOCH).expect("on");
        assert!(list(&reg, &no_env)[0].enabled);
    }

    #[test]
    fn the_odd_and_even_first_byte_rule_matches_what_windows_writes() {
        assert!(!disabled_by(&Value::binary(&[2, 0, 0, 0])));
        assert!(!disabled_by(&Value::binary(&[6, 0, 0, 0])));
        assert!(disabled_by(&Value::binary(&[3, 0, 0, 0])));
        assert!(disabled_by(&Value::binary(&[7, 0, 0, 0])));
        assert!(!disabled_by(&Value::binary(&[])));
    }

    #[test]
    fn startup_folder_items_are_listed_and_can_be_switched_off() {
        let dir = TempDir::new();
        dir.write(
            "appdata/Microsoft/Windows/Start Menu/Programs/Startup/Tool.lnk",
            5,
        );
        dir.write(
            "appdata/Microsoft/Windows/Start Menu/Programs/Startup/desktop.ini",
            5,
        );
        let root = dir.path().join("appdata").to_string_lossy().into_owned();
        let env = move |name: &str| (name == "APPDATA").then(|| root.clone());
        let reg = FakeRegistry::default();
        let entries = list(&reg, &env);
        assert_eq!(entries.len(), 1, "desktop.ini is not an item");
        assert_eq!(entries[0].name, "Tool.lnk");
        assert_eq!(entries[0].source, Source::UserFolder);
        set_enabled(&reg, &entries[0], false, UNIX_EPOCH).expect("off");
        assert!(!list(&reg, &env)[0].enabled);
        assert!(
            remove(&reg, &entries[0]).is_err(),
            "folder items are not removed"
        );
    }

    #[test]
    fn removing_deletes_the_run_value_and_its_record_and_returns_the_command() {
        let reg = seeded();
        let entries = list(&reg, &no_env);
        set_enabled(&reg, &entries[0], false, UNIX_EPOCH).expect("off");
        let held = remove(&reg, &entries[0]).expect("removed");
        assert!(held.as_string().is_some_and(|s| s.contains("Spotify.exe")));
        assert_eq!(list(&reg, &no_env).len(), 2);
        assert!(
            reg.get(
                Hive::CurrentUser,
                View::Native,
                &Source::UserRegistry.approved_key(),
                "Spotify"
            )
            .expect("get")
            .is_none()
        );
        assert!(remove(&reg, &entries[0]).is_err(), "already gone");
    }

    #[test]
    fn a_removed_item_is_kept_and_put_back_exactly_with_its_off_record() {
        let reg = seeded();
        let dir = TempDir::new();
        let file = dir.path().join(REMOVED_FILE);
        let entries = list(&reg, &no_env);
        let spotify = entries
            .iter()
            .find(|e| e.name == "Spotify")
            .expect("Spotify");
        set_enabled(&reg, spotify, false, UNIX_EPOCH + Duration::from_secs(1000)).expect("off");
        let approved = Source::UserRegistry.approved_key();
        let record = reg
            .get(Hive::CurrentUser, View::Native, &approved, "Spotify")
            .expect("get");
        remove_kept(&reg, spotify, &file, UNIX_EPOCH + Duration::from_secs(5)).expect("removed");
        assert!(!list(&reg, &no_env).iter().any(|e| e.name == "Spotify"));
        let kept = load_removed(&file).expect("kept");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].when, 5);

        let back = put_back(&reg, &file, Source::UserRegistry, "spotify", false).expect("back");
        assert_eq!(back.name, "Spotify");
        let now = list(&reg, &no_env);
        let again = now
            .iter()
            .find(|e| e.name == "Spotify")
            .expect("listed again");
        assert_eq!(again.command, r"C:\Users\me\Spotify.exe --autostart");
        assert!(!again.enabled, "still switched off, as it was");
        assert_eq!(
            reg.get(Hive::CurrentUser, View::Native, &approved, "Spotify")
                .expect("get"),
            record
        );
        assert!(
            load_removed(&file).expect("read").is_empty(),
            "the copy is forgotten"
        );
        assert_eq!(
            put_back(&reg, &file, Source::UserRegistry, "Spotify", false)
                .expect_err("no copy")
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn put_back_never_overwrites_an_item_that_came_back() {
        let reg = seeded();
        let dir = TempDir::new();
        let file = dir.path().join(REMOVED_FILE);
        let spotify = list(&reg, &no_env)
            .into_iter()
            .find(|e| e.name == "Spotify")
            .expect("Spotify");
        remove_kept(&reg, &spotify, &file, UNIX_EPOCH).expect("removed");
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            RUN,
            "Spotify",
            r"C:\new.exe",
        );
        let refused =
            put_back(&reg, &file, Source::UserRegistry, "Spotify", false).expect_err("refused");
        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            reg.get(Hive::CurrentUser, View::Native, RUN, "Spotify")
                .expect("get")
                .and_then(|v| v.as_string()),
            Some(r"C:\new.exe".to_string())
        );
        assert_eq!(
            load_removed(&file).expect("read").len(),
            1,
            "the copy stays"
        );
    }

    #[test]
    fn an_item_for_every_account_is_put_back_only_from_the_protected_folder() {
        let reg = seeded();
        let dir = TempDir::new();
        let file = dir.path().join(REMOVED_FILE);
        let updater = list(&reg, &no_env)
            .into_iter()
            .find(|e| e.name == "Updater")
            .expect("Updater");
        remove_kept(&reg, &updater, &file, UNIX_EPOCH).expect("removed");
        let refused =
            put_back(&reg, &file, Source::MachineRegistry, "Updater", false).expect_err("refused");
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        let machine = |reg: &FakeRegistry| {
            reg.get(Hive::LocalMachine, View::Native, RUN, "Updater")
                .expect("get")
        };
        assert!(machine(&reg).is_none());
        put_back(&reg, &file, Source::MachineRegistry, "Updater", true).expect("back");
        assert!(machine(&reg).is_some());
    }

    #[test]
    fn nothing_is_removed_when_the_copy_cannot_be_kept() {
        let reg = seeded();
        let dir = TempDir::new();
        let file = dir.path().join(REMOVED_FILE);
        fs::write(&file, "not json").expect("damage");
        let spotify = list(&reg, &no_env)
            .into_iter()
            .find(|e| e.name == "Spotify")
            .expect("Spotify");
        let refused = remove_kept(&reg, &spotify, &file, UNIX_EPOCH).expect_err("refused");
        assert_eq!(refused.kind(), io::ErrorKind::InvalidData);
        assert!(list(&reg, &no_env).iter().any(|e| e.name == "Spotify"));
    }

    #[test]
    fn expandable_commands_are_expanded() {
        let reg = FakeRegistry::default();
        reg.put(
            Hive::CurrentUser,
            View::Native,
            RUN,
            "App",
            Value {
                kind: crate::registry::REG_EXPAND_SZ,
                data: Value::string(r"%LOCALAPPDATA%\app.exe").data,
            },
        );
        let env = |n: &str| (n == "LOCALAPPDATA").then(|| r"C:\Users\me\AppData\Local".to_string());
        assert_eq!(
            list(&reg, &env)[0].command,
            r"C:\Users\me\AppData\Local\app.exe"
        );
    }
}
