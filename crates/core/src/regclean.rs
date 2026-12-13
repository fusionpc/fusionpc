//! The Registry cleaner: entries that point at files that no longer exist.
//!
//! This is deliberately narrow. It only looks at places where a missing file is a reliable sign
//! the entry is dead, and it never guesses:
//!
//! - **Startup entries** (`Run` keys) whose program is gone.
//! - **App Paths** keys (what lets you type a program's name in Run) whose program is gone.
//! - **Shared DLLs** counters for files that are gone.
//! - **MUI cache** names Windows remembers for programs that are gone.
//! - **Fonts** and **installed-programs** entries whose files are gone.
//! - **COM servers** (`CLSID` entries) whose DLL or program is gone.
//! - **File types** whose every action starts a program that is gone.
//! - **Shell extensions** (the approved list and the right-click menu handlers) whose server is
//!   gone.
//! - **Empty keys** directly under `HKCU\Software`.
//! - **Folders on the PATH** (yours and the one for everyone) that no longer exist, often left by
//!   a program that was removed. Only that folder is taken out of the list; the rest stays as it
//!   is, and putting it back inserts it where it was, keeping anything added since.
//!
//! Files under the Windows folder are never judged, paths on a drive that is not connected right
//! now are never judged, and relative or unclear paths are skipped. Each finding has a risk:
//! low for entries that only FusionPC-style tidying touches, medium for classes and extensions that
//! other programs may look up. Before anything is changed, everything that will be changed is
//! saved to a backup file that [`restore`] can put back exactly. A forged request cannot delete
//! anything else: [`fix`] only acts on entries in those places, and checks each again first.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::registry::{Hive, REG_EXPAND_SZ, Registry, Value, View, expanded_string};
use crate::uninstall::split_command_line;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP_PATHS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
const SHARED_DLLS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\SharedDLLs";
const MUI_CACHE: &str =
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";
const FONTS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts";
const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const CLASSES_MACHINE: &str = r"SOFTWARE\Classes";
const CLASSES_USER: &str = r"Software\Classes";
const APPROVED: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Shell Extensions\Approved";
const USER_SOFTWARE: &str = "Software";
const ENV_USER: &str = "Environment";
const ENV_MACHINE: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
const PATH_NAME: &str = "Path";
/// Kinds of thing that sit directly under `Classes` but are not file types.
const NOT_FILE_TYPES: &[&str] = &[
    "clsid",
    "interface",
    "typelib",
    "appid",
    "wow6432node",
    "applications",
    "directory",
    "drive",
    "folder",
    "allfilesystemobjects",
    "*",
    "mime",
    "installer",
    "licenses",
    "local settings",
    "system.filesystem",
];
/// Keys directly under `HKCU\Software` that are never offered even when empty.
const KEEP_EMPTY: &[&str] = &[
    "classes",
    "clients",
    "microsoft",
    "policies",
    "registeredapplications",
    "wow6432node",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    MissingStartupProgram,
    MissingAppPath,
    MissingSharedDll,
    StaleMuiCache,
    MissingFont,
    OrphanedUninstall,
    /// A COM class whose DLL or program is gone.
    MissingComServer,
    /// A file type whose actions all start programs that are gone.
    BrokenFileType,
    /// A shell extension (approved list or right-click handler) whose server is gone.
    MissingShellExtension,
    /// A key directly under `HKCU\Software` with nothing in it.
    EmptyKey,
    /// Settings a removed program left (found by the leftover review after an uninstall).
    LeftoverKey,
    /// A folder on the PATH that no longer exists (`missing` is the folder).
    DeadPathFolder,
}

const ALL_KINDS: [Kind; 12] = [
    Kind::MissingStartupProgram,
    Kind::MissingAppPath,
    Kind::MissingSharedDll,
    Kind::StaleMuiCache,
    Kind::MissingFont,
    Kind::OrphanedUninstall,
    Kind::MissingComServer,
    Kind::BrokenFileType,
    Kind::MissingShellExtension,
    Kind::EmptyKey,
    Kind::LeftoverKey,
    Kind::DeadPathFolder,
];

/// How much care a finding needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Risk {
    /// Only a lookup that nothing else relies on.
    Low,
    /// A class, file type or extension that other programs may look up; it is backed up like the
    /// rest, but worth a look before it is removed.
    Medium,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Risk::Low => "Low risk",
            Risk::Medium => "Check first",
        }
    }
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::MissingStartupProgram => "Startup entry for a missing program",
            Kind::MissingAppPath => "App path for a missing program",
            Kind::MissingSharedDll => "Shared file that no longer exists",
            Kind::StaleMuiCache => "Remembered name of a missing program",
            Kind::MissingFont => "Font entry whose file is gone",
            Kind::OrphanedUninstall => "Installed-programs entry for a program that is gone",
            Kind::MissingComServer => "Component whose file is gone",
            Kind::BrokenFileType => "File type that opens a program that is gone",
            Kind::MissingShellExtension => "Right-click or shell extension whose file is gone",
            Kind::EmptyKey => "Empty settings key",
            Kind::LeftoverKey => "Settings left by a program that was removed",
            Kind::DeadPathFolder => "Folder on the PATH that no longer exists",
        }
    }

    pub fn risk(self) -> Risk {
        match self {
            Kind::MissingComServer
            | Kind::BrokenFileType
            | Kind::MissingShellExtension
            | Kind::LeftoverKey => Risk::Medium,
            _ => Risk::Low,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub kind: Kind,
    pub hive: Hive,
    pub view: View,
    pub key: String,
    /// The value, or `None` when the whole key is the problem.
    pub name: Option<String>,
    /// The file that is missing.
    pub missing: String,
}

impl Issue {
    pub fn needs_admin(&self) -> bool {
        self.hive == Hive::LocalMachine
    }

    pub fn risk(&self) -> Risk {
        self.kind.risk()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exists {
    Yes,
    No,
    /// Cannot tell (the drive is not connected, access denied).
    Unknown,
}

/// The real check: a path on a drive that is not there is `Unknown`, not `No`.
pub fn disk_exists(path: &Path) -> Exists {
    let mut root = PathBuf::new();
    for component in path.components().take(2) {
        root.push(component);
    }
    if root.components().count() > 0 && fs::metadata(&root).is_err() {
        return Exists::Unknown;
    }
    match fs::symlink_metadata(path) {
        Ok(_) => Exists::Yes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Exists::No,
        Err(_) => Exists::Unknown,
    }
}

fn is_absolute_local(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
        && !path.contains('%')
}

/// The program a command line starts, if it can be told with confidence.
fn program_of(command: &str) -> Option<String> {
    let (program, _) = split_command_line(command)?;
    is_absolute_local(&program).then_some(program)
}

/// Whether the file is missing. An entry of the 32-bit registry view is read the way a 32-bit
/// program reads it: `System32` is `SysWOW64`, and `Program Files` may be `Program Files (x86)`,
/// because `%ProgramFiles%` and `%CommonProgramFiles%` name that folder for a 32-bit program while
/// FusionPC, a 64-bit program, expands them to `Program Files`. A file found either way is not
/// missing.
fn missing(path: &str, view: View, exists: &dyn Fn(&Path) -> Exists) -> bool {
    if exists(Path::new(path)) != Exists::No {
        return false;
    }
    if view == View::Wow32 {
        for (native, wow) in [
            (r"\system32\", r"\SysWOW64\"),
            (r"\program files\", r"\Program Files (x86)\"),
        ] {
            let lower = path.to_lowercase();
            if let Some(at) = lower.find(native)
                && let (Some(head), Some(tail)) = (path.get(..at), path.get(at + native.len()..))
                && exists(Path::new(&format!("{head}{wow}{tail}"))) != Exists::No
            {
                return false;
            }
        }
    }
    true
}

/// Fonts: `Name (TrueType)` = `file.ttf` (in the Fonts folder) or a full path.
fn font_path(file: &str, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let file = file.trim();
    if file.is_empty() {
        return None;
    }
    if is_absolute_local(file) {
        return Some(file.to_string());
    }
    if file.contains(['\\', '/', '%', ':']) {
        return None;
    }
    let root = env("SystemRoot")?;
    Some(format!(r"{}\Fonts\{file}", root.trim_end_matches('\\')))
}

/// The file a COM server entry names: the quoted part, or up to the first `.dll`, `.exe`, `.ocx`
/// or `.ax` (so paths with spaces work), when it is a full local path.
fn server_file(text: &str) -> Option<String> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('"') {
        let (path, _) = rest.split_once('"')?;
        return is_absolute_local(path).then(|| path.to_string());
    }
    let lower = text.to_lowercase();
    let end = [".dll", ".exe", ".ocx", ".ax"]
        .iter()
        .filter_map(|ext| {
            let at = lower.find(ext)? + ext.len();
            lower[at..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
                .then_some(at)
        })
        .min()?;
    let path = &text[..end];
    is_absolute_local(path).then(|| path.to_string())
}

fn under(path: &str, folder: &str) -> bool {
    let folder = folder.trim_end_matches('\\').to_lowercase();
    let path = path.to_lowercase();
    !folder.is_empty() && path.starts_with(&folder) && path[folder.len()..].starts_with('\\')
}

/// Whether the COM class at `key` can be judged dead: it has at least one local server, every one
/// is a full path outside the Windows folder, and every one is missing. Returns the first.
fn dead_com_server(
    reg: &dyn Registry,
    hive: Hive,
    view: View,
    key: &str,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> Exists,
) -> Option<String> {
    let windows = env("SystemRoot").unwrap_or_default();
    let mut found = Vec::new();
    for sub in reg.subkeys(hive, view, key).ok()? {
        let is_server =
            sub.eq_ignore_ascii_case("InprocServer32") || sub.eq_ignore_ascii_case("LocalServer32");
        if !is_server {
            continue;
        }
        let value = reg
            .get(hive, view, &format!("{key}\\{sub}"), "")
            .ok()
            .flatten()?;
        let path = server_file(&expanded_string(&value, env)?)?;
        if under(&path, &windows) {
            return None;
        }
        found.push(path);
    }
    if found.is_empty() || !found.iter().all(|p| missing(p, view, exists)) {
        return None;
    }
    found.into_iter().next()
}

/// A GUID in braces, as a COM class key is named.
fn is_guid(text: &str) -> bool {
    text.len() == 38 && text.starts_with('{') && text.ends_with('}')
}

fn scan_classes(
    reg: &dyn Registry,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> Exists,
    issues: &mut Vec<Issue>,
) {
    let windows = env("SystemRoot").unwrap_or_default();

    // COM classes.
    for (hive, view, root) in [
        (Hive::LocalMachine, View::Native, CLASSES_MACHINE),
        (Hive::LocalMachine, View::Wow32, CLASSES_MACHINE),
        (Hive::CurrentUser, View::Native, CLASSES_USER),
    ] {
        let clsid_root = format!("{root}\\CLSID");
        for class in reg.subkeys(hive, view, &clsid_root).unwrap_or_default() {
            if !is_guid(&class) {
                continue;
            }
            let key = format!("{clsid_root}\\{class}");
            if let Some(missing_file) = dead_com_server(reg, hive, view, &key, env, exists) {
                issues.push(Issue {
                    kind: Kind::MissingComServer,
                    hive,
                    view,
                    key,
                    name: None,
                    missing: missing_file,
                });
            }
        }
    }

    // File types: every action starts a program that is gone.
    for (hive, root) in [
        (Hive::LocalMachine, CLASSES_MACHINE),
        (Hive::CurrentUser, CLASSES_USER),
    ] {
        for name in reg.subkeys(hive, View::Native, root).unwrap_or_default() {
            let lower = name.to_lowercase();
            if name.starts_with('.')
                || name.starts_with('{')
                || NOT_FILE_TYPES.contains(&lower.as_str())
            {
                continue;
            }
            let shell = format!("{root}\\{name}\\shell");
            let Ok(verbs) = reg.subkeys(hive, View::Native, &shell) else {
                continue;
            };
            let mut programs = Vec::new();
            let mut judged = true;
            for verb in verbs {
                let command = reg
                    .get(hive, View::Native, &format!("{shell}\\{verb}\\command"), "")
                    .ok()
                    .flatten();
                let Some(command) = command else { continue };
                match expanded_string(&command, env).and_then(|c| program_of(&c)) {
                    Some(program) => programs.push(program),
                    // A command that is not a plain program (a shell hand-off, a variable) means
                    // this file type cannot be judged.
                    None => judged = false,
                }
            }
            if !judged
                || programs.is_empty()
                || programs.iter().any(|p| under(p, &windows))
                || !programs.iter().all(|p| missing(p, View::Native, exists))
            {
                continue;
            }
            issues.push(Issue {
                kind: Kind::BrokenFileType,
                hive,
                view: View::Native,
                key: format!("{root}\\{name}"),
                name: None,
                missing: programs.remove(0),
            });
        }
    }

    // Shell extensions: the approved list.
    for (name, _) in reg
        .values(Hive::LocalMachine, View::Native, APPROVED)
        .unwrap_or_default()
    {
        if !is_guid(&name) {
            continue;
        }
        let dead = [(Hive::LocalMachine, View::Native, CLASSES_MACHINE)]
            .into_iter()
            .find_map(|(hive, view, root)| {
                dead_com_server(
                    reg,
                    hive,
                    view,
                    &format!("{root}\\CLSID\\{name}"),
                    env,
                    exists,
                )
            });
        if let Some(missing_file) = dead {
            issues.push(Issue {
                kind: Kind::MissingShellExtension,
                hive: Hive::LocalMachine,
                view: View::Native,
                key: APPROVED.to_string(),
                name: Some(name),
                missing: missing_file,
            });
        }
    }

    // Shell extensions: right-click menu handlers.
    for (hive, root) in [
        (Hive::LocalMachine, CLASSES_MACHINE),
        (Hive::CurrentUser, CLASSES_USER),
    ] {
        for place in ["*", "Directory", "Folder"] {
            let handlers = format!("{root}\\{place}\\shellex\\ContextMenuHandlers");
            for handler in reg
                .subkeys(hive, View::Native, &handlers)
                .unwrap_or_default()
            {
                let key = format!("{handlers}\\{handler}");
                let target = reg
                    .get(hive, View::Native, &key, "")
                    .ok()
                    .flatten()
                    .and_then(|v| v.as_string())
                    .map(|s| s.trim().to_string())
                    .filter(|s| is_guid(s))
                    .or_else(|| is_guid(&handler).then(|| handler.clone()));
                let Some(class) = target else { continue };
                let dead = [
                    (Hive::LocalMachine, View::Native, CLASSES_MACHINE),
                    (Hive::CurrentUser, View::Native, CLASSES_USER),
                ]
                .into_iter()
                .find_map(|(h, v, r)| {
                    dead_com_server(reg, h, v, &format!("{r}\\CLSID\\{class}"), env, exists)
                });
                // A handler is dead only if its class is dead everywhere it is registered.
                let alive_somewhere = [
                    (Hive::LocalMachine, View::Native, CLASSES_MACHINE),
                    (Hive::LocalMachine, View::Wow32, CLASSES_MACHINE),
                    (Hive::CurrentUser, View::Native, CLASSES_USER),
                ]
                .into_iter()
                .any(|(h, v, r)| {
                    let class_key = format!("{r}\\CLSID\\{class}");
                    reg.subkeys(h, v, &class_key).is_ok_and(|s| !s.is_empty())
                        && dead_com_server(reg, h, v, &class_key, env, exists).is_none()
                });
                if let (Some(missing_file), false) = (dead, alive_somewhere) {
                    issues.push(Issue {
                        kind: Kind::MissingShellExtension,
                        hive,
                        view: View::Native,
                        key,
                        name: None,
                        missing: missing_file,
                    });
                }
            }
        }
    }

    // Empty keys directly under HKCU\Software.
    for name in reg
        .subkeys(Hive::CurrentUser, View::Native, USER_SOFTWARE)
        .unwrap_or_default()
    {
        if KEEP_EMPTY.contains(&name.to_lowercase().as_str()) {
            continue;
        }
        let key = format!("{USER_SOFTWARE}\\{name}");
        if is_empty_key(reg, Hive::CurrentUser, View::Native, &key) {
            issues.push(Issue {
                kind: Kind::EmptyKey,
                hive: Hive::CurrentUser,
                view: View::Native,
                key: key.clone(),
                name: None,
                missing: key,
            });
        }
    }
}

/// Whether the key can be read and has no values and no sub-keys.
fn is_empty_key(reg: &dyn Registry, hive: Hive, view: View, key: &str) -> bool {
    matches!(reg.subkeys(hive, view, key), Ok(s) if s.is_empty())
        && matches!(reg.values(hive, view, key), Ok(v) if v.is_empty())
}

/// Looks for dead entries. Read-only.
pub fn scan(
    reg: &dyn Registry,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> Exists,
) -> Vec<Issue> {
    let mut issues = Vec::new();

    for (hive, view) in [
        (Hive::CurrentUser, View::Native),
        (Hive::LocalMachine, View::Native),
        (Hive::LocalMachine, View::Wow32),
    ] {
        for (name, value) in reg.values(hive, view, RUN).unwrap_or_default() {
            let Some(program) = expanded_string(&value, env).and_then(|c| program_of(&c)) else {
                continue;
            };
            if missing(&program, view, exists) {
                issues.push(Issue {
                    kind: Kind::MissingStartupProgram,
                    hive,
                    view,
                    key: RUN.to_string(),
                    name: Some(name),
                    missing: program,
                });
            }
        }
    }

    for view in [View::Native, View::Wow32] {
        for sub in reg
            .subkeys(Hive::LocalMachine, view, APP_PATHS)
            .unwrap_or_default()
        {
            let key = format!("{APP_PATHS}\\{sub}");
            let Ok(Some(default)) = reg.get(Hive::LocalMachine, view, &key, "") else {
                continue;
            };
            let Some(path) = expanded_string(&default, env) else {
                continue;
            };
            let path = path.trim().trim_matches('"').to_string();
            if is_absolute_local(&path) && missing(&path, view, exists) {
                issues.push(Issue {
                    kind: Kind::MissingAppPath,
                    hive: Hive::LocalMachine,
                    view,
                    key,
                    name: None,
                    missing: path,
                });
            }
        }
        for (name, _) in reg
            .values(Hive::LocalMachine, view, SHARED_DLLS)
            .unwrap_or_default()
        {
            if is_absolute_local(&name) && missing(&name, view, exists) {
                issues.push(Issue {
                    kind: Kind::MissingSharedDll,
                    hive: Hive::LocalMachine,
                    view,
                    key: SHARED_DLLS.to_string(),
                    name: Some(name.clone()),
                    missing: name,
                });
            }
        }
    }

    for (hive, view) in [
        (Hive::LocalMachine, View::Native),
        (Hive::CurrentUser, View::Native),
    ] {
        for (name, value) in reg.values(hive, view, FONTS).unwrap_or_default() {
            let Some(path) = expanded_string(&value, env).and_then(|f| font_path(&f, env)) else {
                continue;
            };
            if missing(&path, view, exists) {
                issues.push(Issue {
                    kind: Kind::MissingFont,
                    hive,
                    view,
                    key: FONTS.to_string(),
                    name: Some(name),
                    missing: path,
                });
            }
        }
    }

    for (hive, view) in [
        (Hive::CurrentUser, View::Native),
        (Hive::LocalMachine, View::Native),
        (Hive::LocalMachine, View::Wow32),
    ] {
        for sub in reg.subkeys(hive, view, UNINSTALL).unwrap_or_default() {
            let key = format!("{UNINSTALL}\\{sub}");
            let values = reg.values(hive, view, &key).unwrap_or_default();
            let text = |name: &str| {
                values
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(name))
                    .and_then(|(_, v)| expanded_string(v, env))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            };
            let number = |name: &str| {
                values
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(name))
                    .and_then(|(_, v)| v.as_dword())
            };
            // Only whole programs with their own uninstaller. Windows Installer entries,
            // hidden components, updates and anything without a plain uninstall command are left
            // alone.
            if text("DisplayName").is_none()
                || number("SystemComponent") == Some(1)
                || number("WindowsInstaller") == Some(1)
                || text("ParentKeyName").is_some()
                || text("ReleaseType").is_some()
            {
                continue;
            }
            let Some(program) = text("UninstallString").and_then(|c| program_of(&c)) else {
                continue;
            };
            if !missing(&program, view, exists) {
                continue;
            }
            // If the program's folder is still there, it may still be installed.
            if let Some(location) = text("InstallLocation")
                && is_absolute_local(&location)
                && exists(Path::new(&location)) != Exists::No
            {
                continue;
            }
            issues.push(Issue {
                kind: Kind::OrphanedUninstall,
                hive,
                view,
                key,
                name: None,
                missing: program,
            });
        }
    }

    for (name, _) in reg
        .values(Hive::CurrentUser, View::Native, MUI_CACHE)
        .unwrap_or_default()
    {
        // Names look like `C:\path\app.exe.FriendlyAppName`.
        let lower = name.to_lowercase();
        let Some(end) = lower.rfind(".exe").map(|i| i + 4) else {
            continue;
        };
        let program = &name[..end];
        if is_absolute_local(program) && missing(program, View::Native, exists) {
            issues.push(Issue {
                kind: Kind::StaleMuiCache,
                hive: Hive::CurrentUser,
                view: View::Native,
                key: MUI_CACHE.to_string(),
                name: Some(name.clone()),
                missing: program.to_string(),
            });
        }
    }
    scan_classes(reg, env, exists, &mut issues);
    scan_path(reg, env, exists, &mut issues);
    issues
}

/// Where each PATH lives: yours, and the one for everyone on this PC.
fn path_places() -> [(Hive, &'static str); 2] {
    [
        (Hive::CurrentUser, ENV_USER),
        (Hive::LocalMachine, ENV_MACHINE),
    ]
}

/// The folder one PATH entry names, when it can be judged: a full local path written out (no
/// `%VARIABLES%`), without quotes or a closing backslash. Anything else is never judged.
fn path_folder(entry: &str) -> Option<String> {
    let entry = entry.trim();
    let entry = entry
        .strip_prefix('"')
        .and_then(|e| e.strip_suffix('"'))
        .unwrap_or(entry)
        .trim();
    let folder = entry.trim_end_matches(['\\', '/']);
    // A folder spelled with `.` or `..`, forward slashes or a short (8.3) name could be the
    // Windows folder in disguise; such an entry is never judged.
    let plain = !folder.contains(['"', '/', '~'])
        && !folder.split('\\').any(|part| part == "." || part == "..");
    (is_absolute_local(folder) && plain).then(|| folder.to_string())
}

/// Whether a PATH entry names `folder` (ignoring case, quotes and a closing backslash).
fn names_folder(entry: &str, folder: &str) -> bool {
    path_folder(entry).is_some_and(|f| f.eq_ignore_ascii_case(folder))
}

/// The PATH value at `key`, its entries and its registry type, when it is text.
fn path_entries(
    reg: &dyn Registry,
    hive: Hive,
    key: &str,
) -> io::Result<Option<(Vec<String>, u32)>> {
    Ok(reg
        .get(hive, View::Native, key, PATH_NAME)?
        .and_then(|value| {
            let text = value.as_string()?;
            Some((text.split(';').map(str::to_string).collect(), value.kind))
        }))
}

/// The PATH value made from `entries`, of the registry type `kind` (text or expandable text).
fn path_value(entries: &[String], kind: u32) -> Value {
    let mut value = Value::string(&entries.join(";"));
    value.kind = kind;
    value
}

fn scan_path(
    reg: &dyn Registry,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> Exists,
    issues: &mut Vec<Issue>,
) {
    let windows = env("SystemRoot").unwrap_or_default();
    for (hive, key) in path_places() {
        let Ok(Some((entries, _))) = path_entries(reg, hive, key) else {
            continue;
        };
        let mut seen: Vec<String> = Vec::new();
        for folder in entries.iter().filter_map(|e| path_folder(e)) {
            if seen.iter().any(|s| s.eq_ignore_ascii_case(&folder))
                || (!windows.is_empty()
                    && (under(&folder, &windows)
                        || folder.eq_ignore_ascii_case(windows.trim_end_matches('\\'))))
                || exists(Path::new(&folder)) != Exists::No
            {
                continue;
            }
            seen.push(folder.clone());
            issues.push(Issue {
                kind: Kind::DeadPathFolder,
                hive,
                view: View::Native,
                key: key.to_string(),
                name: Some(PATH_NAME.to_string()),
                missing: folder,
            });
        }
    }
}

/// Takes `issue`'s folder out of the PATH, leaving every other entry as it is. A PATH that would
/// be left empty is not written.
fn remove_path_folder(reg: &dyn Registry, issue: &Issue) -> io::Result<()> {
    let Some((entries, kind)) = path_entries(reg, issue.hive, &issue.key)? else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the PATH is no longer there",
        ));
    };
    let kept: Vec<String> = entries
        .iter()
        .filter(|e| !names_folder(e, &issue.missing))
        .cloned()
        .collect();
    if kept.len() == entries.len() {
        return Ok(());
    }
    if kept.iter().all(|e| e.trim().is_empty()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the PATH would be left empty",
        ));
    }
    reg.set(
        issue.hive,
        View::Native,
        &issue.key,
        PATH_NAME,
        &path_value(&kept, kind),
    )
    .map(|()| announce_path_change())
}

/// Tells running programs the PATH changed, so programs started from now on see it. Best effort:
/// the change is made either way, and shows after signing out at the latest. Tests leave the
/// running desktop alone.
fn announce_path_change() {
    if !cfg!(test) {
        let _ = fusionpc_win::system::announce_environment_change();
    }
}

/// The PATH as it should be after putting back `saved` (the whole value when it was backed up):
/// today's entries, with each saved entry that is missing now inserted after the saved entry
/// before it, so entries added since stay and nothing is written twice.
fn merged_path(saved: &[String], now: &[String]) -> Vec<String> {
    // Only to tell entries apart: without quotes or a closing backslash, ignoring case. An entry
    // the scan never judges (a short name, `..`) is still compared this way.
    let plain = |entry: &str| {
        let entry = entry.trim();
        let entry = entry
            .strip_prefix('"')
            .and_then(|e| e.strip_suffix('"'))
            .unwrap_or(entry)
            .trim();
        // A drive's root keeps its backslash: `C:` alone means that drive's current folder.
        let trimmed = entry.trim_end_matches(['\\', '/']);
        let kept = if trimmed.len() == 2 && trimmed.ends_with(':') && entry.len() > 2 {
            entry.get(..3).unwrap_or(trimmed)
        } else {
            trimmed
        };
        kept.replace('/', "\\").to_lowercase()
    };
    let same = |a: &str, b: &str| plain(a) == plain(b);
    let mut out: Vec<String> = now.to_vec();
    let mut at = 0;
    for entry in saved.iter().filter(|e| !e.trim().is_empty()) {
        // An entry written twice anchors at its next copy, so what follows it stays after it.
        let found = out
            .get(at..)
            .and_then(|rest| rest.iter().position(|e| same(e, entry)))
            .map(|i| i + at)
            .or_else(|| out.iter().position(|e| same(e, entry)));
        match found {
            Some(i) => at = i + 1,
            None => {
                out.insert(at.min(out.len()), entry.clone());
                at = at.min(out.len() - 1) + 1;
            }
        }
    }
    out
}

/// Whether a saved entry is a PATH value, put back by [`merged_path`] rather than as it was.
fn is_path_entry(entry: &BackupEntry) -> bool {
    entry.view == View::Native
        && path_places()
            .iter()
            .any(|(hive, key)| entry.hive == *hive && entry.key.eq_ignore_ascii_case(key))
}

/// Puts a saved PATH back by merging it into today's (see [`merged_path`]).
fn restore_path(reg: &dyn Registry, entry: &BackupEntry) -> Vec<(String, io::Result<()>)> {
    let mut results = Vec::new();
    for (relative, values) in &entry.keys {
        for (name, value) in values {
            let target = format!("{}\\{name}", entry.key);
            if !relative.is_empty() || !name.eq_ignore_ascii_case(PATH_NAME) {
                results.push((
                    target,
                    Err(io::Error::new(io::ErrorKind::InvalidInput, "not the PATH")),
                ));
                continue;
            }
            let Some(text) = value.as_string() else {
                results.push((
                    target,
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the saved PATH is not text",
                    )),
                ));
                continue;
            };
            let saved: Vec<String> = text.split(';').map(str::to_string).collect();
            let result = path_entries(reg, entry.hive, &entry.key).and_then(|now| {
                let (now, kind) = now.unwrap_or((Vec::new(), value.kind));
                let merged = merged_path(&saved, &now);
                if merged == now {
                    return Ok(());
                }
                // A %VARIABLE% put back into a plain-text PATH would no longer expand.
                let kind = if value.kind == REG_EXPAND_SZ
                    && merged
                        .iter()
                        .filter(|e| !now.contains(e))
                        .any(|e| e.contains('%'))
                {
                    REG_EXPAND_SZ
                } else {
                    kind
                };
                reg.set(
                    entry.hive,
                    View::Native,
                    &entry.key,
                    PATH_NAME,
                    &path_value(&merged, kind),
                )
                .map(|()| announce_path_change())
            });
            results.push((target, result));
        }
    }
    results
}

/// Whether `issue` is in one of the four places this tool is allowed to change.
fn is_allowed(issue: &Issue) -> bool {
    match (issue.kind, &issue.name) {
        (Kind::MissingStartupProgram, Some(_)) => issue.key == RUN,
        (Kind::MissingSharedDll, Some(_)) => {
            issue.key == SHARED_DLLS && issue.hive == Hive::LocalMachine
        }
        (Kind::StaleMuiCache, Some(_)) => issue.key == MUI_CACHE && issue.hive == Hive::CurrentUser,
        (Kind::MissingFont, Some(_)) => issue.key == FONTS,
        (Kind::OrphanedUninstall, None) => issue
            .key
            .strip_prefix(&format!("{UNINSTALL}\\"))
            .is_some_and(|rest| !rest.is_empty() && !rest.contains('\\')),
        (Kind::MissingAppPath, None) => {
            issue.hive == Hive::LocalMachine
                && issue
                    .key
                    .strip_prefix(&format!("{APP_PATHS}\\"))
                    .is_some_and(|rest| !rest.is_empty() && !rest.contains('\\'))
        }
        (Kind::MissingComServer, None) => {
            let root = class_root(issue.hive);
            issue
                .key
                .strip_prefix(&format!("{root}\\CLSID\\"))
                .is_some_and(is_guid)
        }
        (Kind::BrokenFileType, None) => {
            let root = class_root(issue.hive);
            issue.view == View::Native
                && issue
                    .key
                    .strip_prefix(&format!("{root}\\"))
                    .is_some_and(|name| {
                        !name.is_empty()
                            && !name.contains('\\')
                            && !name.starts_with(['.', '{'])
                            && !NOT_FILE_TYPES.contains(&name.to_lowercase().as_str())
                    })
        }
        (Kind::MissingShellExtension, Some(name)) => {
            issue.hive == Hive::LocalMachine && issue.key == APPROVED && is_guid(name)
        }
        (Kind::MissingShellExtension, None) => {
            let root = class_root(issue.hive);
            ["*", "Directory", "Folder"].iter().any(|place| {
                issue
                    .key
                    .strip_prefix(&format!("{root}\\{place}\\shellex\\ContextMenuHandlers\\"))
                    .is_some_and(|rest| !rest.is_empty() && !rest.contains('\\'))
            })
        }
        (Kind::LeftoverKey, None) => {
            // `Software\Name` or `Software\Publisher\Name` (and the same under HKLM), outside the
            // shared groups.
            let root = if issue.hive == Hive::LocalMachine {
                "SOFTWARE"
            } else {
                USER_SOFTWARE
            };
            issue
                .key
                .strip_prefix(&format!("{root}\\"))
                .is_some_and(|rest| {
                    let parts: Vec<&str> = rest.split('\\').collect();
                    (1..=2).contains(&parts.len())
                        && parts
                            .iter()
                            .all(|p| !p.is_empty() && !crate::uninstall::is_shared_settings_name(p))
                })
                && !issue.missing.is_empty()
        }
        (Kind::EmptyKey, None) => {
            issue.hive == Hive::CurrentUser
                && issue
                    .key
                    .strip_prefix(&format!("{USER_SOFTWARE}\\"))
                    .is_some_and(|name| {
                        !name.is_empty()
                            && !name.contains('\\')
                            && !KEEP_EMPTY.contains(&name.to_lowercase().as_str())
                    })
        }
        (Kind::DeadPathFolder, Some(name)) => {
            name.eq_ignore_ascii_case(PATH_NAME)
                && issue.view == View::Native
                && path_places()
                    .iter()
                    .any(|(hive, key)| issue.hive == *hive && issue.key == *key)
                && path_folder(&issue.missing).as_deref() == Some(issue.missing.as_str())
        }
        _ => false,
    }
}

fn class_root(hive: Hive) -> &'static str {
    if hive == Hive::LocalMachine {
        CLASSES_MACHINE
    } else {
        CLASSES_USER
    }
}

// ----- backups -----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Backup {
    /// Unix seconds.
    pub created: u64,
    pub entries: Vec<BackupEntry>,
    /// Text files saved with the registry entries (PowerShell's command history). Backups made
    /// before there were any have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SavedFile>,
}

/// A text file's full contents, saved so it can be put back.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedFile {
    pub path: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupEntry {
    pub hive: Hive,
    pub view: View,
    pub key: String,
    /// Keys saved: the key itself (empty relative path) and anything below it, with their values.
    pub keys: Vec<SavedKey>,
}

/// One key's values, with its path relative to the key being saved.
pub type SavedKey = (String, Vec<(String, Value)>);

/// Everything under `key`: the key itself (empty relative path) and every sub-key, with values.
pub fn dump_tree(
    reg: &dyn Registry,
    hive: Hive,
    view: View,
    key: &str,
) -> io::Result<Vec<SavedKey>> {
    let mut out = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(relative) = stack.pop() {
        let path = if relative.is_empty() {
            key.to_string()
        } else {
            format!("{key}\\{relative}")
        };
        out.push((relative.clone(), reg.values(hive, view, &path)?));
        for sub in reg.subkeys(hive, view, &path)? {
            stack.push(if relative.is_empty() {
                sub
            } else {
                format!("{relative}\\{sub}")
            });
        }
    }
    Ok(out)
}

fn backup_of(reg: &dyn Registry, issues: &[&Issue], now: SystemTime) -> io::Result<Backup> {
    let mut entries = Vec::new();
    for issue in issues {
        let keys = match &issue.name {
            Some(name) => {
                let value = reg.get(issue.hive, issue.view, &issue.key, name)?;
                vec![(
                    String::new(),
                    value.map(|v| (name.clone(), v)).into_iter().collect(),
                )]
            }
            None => dump_tree(reg, issue.hive, issue.view, &issue.key)?,
        };
        entries.push(BackupEntry {
            hive: issue.hive,
            view: issue.view,
            key: issue.key.clone(),
            keys,
        });
    }
    Ok(Backup {
        created: now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        entries,
        files: Vec::new(),
    })
}

/// Saves a backup as `registry-<time>.json` in `dir`, or `registry-<time>-2.json` and so on when
/// one from the same second is there already, so no backup ever replaces another. The name is
/// taken first (a file made only if none is there), then the backup written to a temporary file
/// is renamed over it.
pub fn save_backup(dir: &Path, backup: &Backup) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let text = serde_json::to_string_pretty(backup).map_err(io::Error::other)?;
    let mut number = 1_u32;
    let path = loop {
        let name = if number == 1 {
            format!("registry-{}.json", backup.created)
        } else {
            format!("registry-{}-{number}.json", backup.created)
        };
        let path = dir.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => break path,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && number < 1000 => number += 1,
            Err(e) => return Err(e),
        }
    };
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, &path)?;
    Ok(path)
}

pub fn load_backup(path: &Path) -> io::Result<Backup> {
    let text = fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Saved backups, newest first.
pub fn list_backups(dir: &Path) -> Vec<(PathBuf, u64)> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(PathBuf, u64, u32)> = read
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_name()?.to_string_lossy().into_owned();
            let stamp = name.strip_prefix("registry-")?.strip_suffix(".json")?;
            // `registry-<time>.json`, or `registry-<time>-<n>.json` for a later one that second.
            let (time, number) = match stamp.split_once('-') {
                Some((time, number)) => (time, number.parse::<u32>().ok()?),
                None => (stamp, 1),
            };
            Some((path.clone(), time.parse().ok()?, number))
        })
        .collect();
    found.sort_by_key(|(_, created, number)| std::cmp::Reverse((*created, *number)));
    found
        .into_iter()
        .map(|(path, created, _)| (path, created))
        .collect()
}

/// Puts everything in `backup` back. Only places this tool can change are restored, and
/// machine-wide entries only when the backup was read from the protected folder
/// (`from_protected`, see [`is_protected_backup`]): a file anywhere else may have been changed by
/// any program, and a machine-wide startup entry or COM server it holds would run for everyone.
pub fn restore(
    reg: &dyn Registry,
    backup: &Backup,
    from_protected: bool,
) -> Vec<(String, io::Result<()>)> {
    let mut results = Vec::new();
    for entry in &backup.entries {
        if entry.hive == Hive::LocalMachine && !from_protected {
            results.push((entry.key.clone(), Err(unprotected_machine_entry())));
            continue;
        }
        // A saved entry may be put back if this tool could have removed something at that place.
        let allowed = is_path_entry(entry)
            || ALL_KINDS.iter().any(|kind| {
                [
                    None,
                    Some("{00000000-0000-0000-0000-000000000000}".to_string()),
                ]
                .into_iter()
                .chain([Some("value".to_string())])
                .any(|name| {
                    is_allowed(&Issue {
                        kind: *kind,
                        hive: entry.hive,
                        view: entry.view,
                        key: entry.key.clone(),
                        name,
                        missing: "(restore)".to_string(),
                    })
                })
            });
        if !allowed {
            results.push((
                entry.key.clone(),
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "not a place the Registry cleaner changes",
                )),
            ));
            continue;
        }
        if is_path_entry(entry) {
            results.extend(restore_path(reg, entry));
        } else {
            results.extend(write_back(reg, entry));
        }
    }
    results
}

fn unprotected_machine_entry() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "a machine-wide entry, and this backup is in a folder any program can change, so it is not put back",
    )
}

// ----- the protected folder for backups of machine-wide entries -----

/// Set in a test sandbox: this process has no machine-wide backup folder ([`hide_machine_data`]).
static MACHINE_DATA_HIDDEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Leaves this process without the machine-wide backup folder, as if Windows would not say where
/// ProgramData is: what a test sandbox asks for, so that no test lists, reads or puts back the
/// PC's real backups. The folder is found through Windows, not the environment a sandbox changes;
/// this switch can only take it away, never point it elsewhere, so it is safe to honour even
/// with administrator rights.
pub fn hide_machine_data() {
    MACHINE_DATA_HIDDEN.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// `%ProgramData%\FusionPC\registry-backups`, where backups holding machine-wide entries are
/// kept: only administrators and Windows may change it. `None` when Windows will not say where
/// ProgramData is, or in a test sandbox ([`hide_machine_data`]).
pub fn machine_backup_dir() -> Option<PathBuf> {
    if MACHINE_DATA_HIDDEN.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    fusionpc_win::system::program_data_folder()
        .ok()
        .map(|data| data.join("FusionPC").join("registry-backups"))
}

/// The protected folder, made when it is not there yet, with its permissions. Needs an
/// administrator; refuses a folder on the way that is a link.
pub fn protected_backup_dir() -> io::Result<PathBuf> {
    if fusionpc_win::is_elevated() != Some(true) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "only an administrator can save to the protected backup folder",
        ));
    }
    let dir = machine_backup_dir()
        .ok_or_else(|| io::Error::other("Windows would not say where ProgramData is"))?;
    let base = dir
        .parent()
        .ok_or_else(|| io::Error::other("no folder for the backups"))?;
    for folder in [base, dir.as_path()] {
        if fs::symlink_metadata(folder).is_ok_and(|m| crate::paths::is_link(&m)) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is a link to another place", folder.display()),
            ));
        }
        if !folder.is_dir() {
            fs::create_dir(folder)?;
            let sddl = if folder == base {
                crate::audit::FOLDER_SDDL
            } else {
                crate::schedule::BIN_SDDL
            };
            fusionpc_win::security::set_folder_permissions(folder, sddl)?;
        }
    }
    Ok(dir)
}

/// Whether `path` is a backup in the protected folder, with no link on the way to it.
pub fn is_protected_backup(path: &Path) -> bool {
    let Some(dir) = machine_backup_dir() else {
        return false;
    };
    path.parent().is_some_and(|parent| {
        parent.to_string_lossy().to_lowercase() == dir.to_string_lossy().to_lowercase()
    }) && crate::paths::first_link_component(path).is_none()
}

/// The backups in `user_dir` and in the protected folder, newest first.
pub fn list_all_backups(user_dir: &Path) -> Vec<(PathBuf, u64)> {
    let mut found = list_backups(user_dir);
    if let Some(dir) = machine_backup_dir() {
        found.extend(list_backups(&dir));
    }
    found.sort_by_key(|(_, created)| std::cmp::Reverse(*created));
    found
}

/// Which of the two folders holds `backup`, for deleting it.
pub fn folder_of_backup(user_dir: &Path, backup: &Path) -> PathBuf {
    match machine_backup_dir() {
        Some(dir) if is_protected_backup(backup) => dir,
        _ => user_dir.to_path_buf(),
    }
}

/// Like [`fix`], keeping the backup where it is safe: in the protected folder when a machine-wide
/// entry is among `issues`, otherwise in `user_dir`. When the protected folder cannot be used (no
/// administrator), the machine-wide entries are left alone and the rest is fixed.
pub fn fix_kept_safe(
    reg: &dyn Registry,
    issues: &[Issue],
    exists: &dyn Fn(&Path) -> Exists,
    user_dir: &Path,
    now: SystemTime,
) -> FixReport {
    if !issues.iter().any(|i| i.hive == Hive::LocalMachine) {
        return fix(reg, issues, exists, user_dir, now);
    }
    match protected_backup_dir() {
        Ok(dir) => fix(reg, issues, exists, &dir, now),
        Err(e) => {
            let mine: Vec<Issue> = issues
                .iter()
                .filter(|i| i.hive != Hive::LocalMachine)
                .cloned()
                .collect();
            let mut done = fix(reg, &mine, exists, user_dir, now).results.into_iter();
            let why = format!("machine-wide, and its backup could not be kept safe ({e})");
            let results = issues
                .iter()
                .map(|issue| {
                    if issue.hive == Hive::LocalMachine {
                        Err(why.clone())
                    } else {
                        done.next().unwrap_or_else(|| Err("not checked".into()))
                    }
                })
                .collect();
            FixReport {
                backup: None,
                results,
            }
        }
    }
}

/// What restoring `backup` would write, one line per value (`HKLM\key\name = data`), and the
/// keys it would make again, with the machine-wide ones marked when they would be refused.
pub fn restore_preview(backup: &Backup, from_protected: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for entry in &backup.entries {
        let hive = match entry.hive {
            Hive::LocalMachine => "HKLM",
            Hive::CurrentUser => "HKCU",
        };
        let refused = entry.hive == Hive::LocalMachine && !from_protected;
        for (relative, values) in &entry.keys {
            let key = if relative.is_empty() {
                entry.key.clone()
            } else {
                format!("{}\\{relative}", entry.key)
            };
            let mark = if refused {
                " (not put back: machine-wide)"
            } else {
                ""
            };
            if values.is_empty() {
                lines.push(format!("{hive}\\{key}{mark}"));
            }
            for (name, value) in values {
                let name = if name.is_empty() { "(Default)" } else { name };
                lines.push(format!(
                    "{hive}\\{key}\\{name} = {}{mark}",
                    value_text(value)
                ));
            }
        }
    }
    lines
}

fn value_text(value: &Value) -> String {
    match value.as_string() {
        Some(text) => format!("\"{text}\""),
        None => format!("{value:?}"),
    }
}

/// Writes one saved entry back exactly as it was. Callers decide whether the entry is a place
/// they are allowed to restore; this does not check.
pub fn write_back(reg: &dyn Registry, entry: &BackupEntry) -> Vec<(String, io::Result<()>)> {
    let mut results = Vec::new();
    for (relative, values) in &entry.keys {
        let path = if relative.is_empty() {
            entry.key.clone()
        } else {
            format!("{}\\{relative}", entry.key)
        };
        if values.is_empty() {
            // A key with no values still has to exist again.
            results.push((
                path.clone(),
                reg.set(entry.hive, entry.view, &path, "", &Value::string(""))
                    .and_then(|()| reg.delete_value(entry.hive, entry.view, &path, "")),
            ));
        }
        for (name, value) in values {
            results.push((
                format!("{path}\\{name}"),
                reg.set(entry.hive, entry.view, &path, name, value),
            ));
        }
    }
    results
}

#[derive(Debug)]
pub struct FixReport {
    /// Where the backup was written; `None` if nothing was changed.
    pub backup: Option<PathBuf>,
    /// For each issue given: fixed, or why not.
    pub results: Vec<Result<(), String>>,
}

/// Removes the dead entries in `issues`, after saving a backup of exactly those entries to
/// `backup_dir`. If the backup cannot be made nothing is changed. Each issue is checked again
/// first: it must be in one of the four places and the file must still be missing.
pub fn fix(
    reg: &dyn Registry,
    issues: &[Issue],
    exists: &dyn Fn(&Path) -> Exists,
    backup_dir: &Path,
    now: SystemTime,
) -> FixReport {
    let still_bad = |issue: &Issue| -> Result<(), String> {
        if !is_allowed(issue) {
            return Err("not an entry this tool changes".to_string());
        }
        if issue.kind == Kind::LeftoverKey {
            return if crate::uninstall::is_installed(reg, &issue.missing) {
                Err("the program is installed again".to_string())
            } else {
                Ok(())
            };
        }
        if issue.kind == Kind::EmptyKey {
            return if is_empty_key(reg, issue.hive, issue.view, &issue.key) {
                Ok(())
            } else {
                Err("the key is no longer empty, or cannot be read now".to_string())
            };
        }
        if !missing(&issue.missing, issue.view, exists) {
            return Err("the file is back, or cannot be checked now".to_string());
        }
        Ok(())
    };
    let checked: Vec<Result<(), String>> = issues.iter().map(still_bad).collect();
    let to_fix: Vec<&Issue> = issues
        .iter()
        .zip(&checked)
        .filter(|(_, c)| c.is_ok())
        .map(|(i, _)| i)
        .collect();
    if to_fix.is_empty() {
        return FixReport {
            backup: None,
            results: checked,
        };
    }
    let saved = backup_of(reg, &to_fix, now).and_then(|b| save_backup(backup_dir, &b));
    let path = match saved {
        Ok(path) => path,
        Err(e) => {
            let why = format!("no backup could be saved, so nothing was changed ({e})");
            return FixReport {
                backup: None,
                results: checked
                    .into_iter()
                    .map(|c| c.and(Err(why.clone())))
                    .collect(),
            };
        }
    };
    let results = issues
        .iter()
        .zip(checked)
        .map(|(issue, check)| {
            check?;
            let outcome = match &issue.name {
                Some(_) if issue.kind == Kind::DeadPathFolder => remove_path_folder(reg, issue),
                Some(name) => reg.delete_value(issue.hive, issue.view, &issue.key, name),
                None => reg.delete_key(issue.hive, issue.view, &issue.key),
            };
            outcome.map_err(|e| e.to_string())
        })
        .collect();
    FixReport {
        backup: Some(path),
        results,
    }
}

// ----- the ignore list -----

/// A stable name for an issue, so "ignore this" survives between scans.
pub fn issue_id(issue: &Issue) -> String {
    format!(
        "{:?}|{:?}|{}|{}|{}",
        issue.hive,
        issue.view,
        issue.key.to_lowercase(),
        issue.name.as_deref().unwrap_or("").to_lowercase(),
        issue.missing.to_lowercase()
    )
}

/// The ignored issue ids. No file means none; a damaged file is an error, so entries the person
/// chose to keep are never offered for removal by accident.
pub fn load_ignored(path: &Path) -> io::Result<Vec<String>> {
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

pub fn save_ignored(path: &Path, ids: &[String]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(ids).map_err(io::Error::other)?;
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path)
}

/// Where the ignore list lives next to the backups.
pub fn ignore_path(dir: &Path) -> PathBuf {
    dir.join("registry-ignored.json")
}

/// Removes issues the person chose to ignore.
pub fn without_ignored(issues: Vec<Issue>, ignored: &[String]) -> Vec<Issue> {
    issues
        .into_iter()
        .filter(|i| !ignored.contains(&issue_id(i)))
        .collect()
}

// ----- deleting old backups -----

/// Deletes one saved backup file. Only files `list_backups` would list in `dir` qualify.
/// The note that `backup` was put back: `registry-<time>.restored` beside it, holding when (Unix
/// seconds). It is not a backup, so [`list_backups`] passes over it.
pub fn restored_note(backup: &Path) -> PathBuf {
    backup.with_extension("restored")
}

/// Notes that `backup` was put back at `now`, replacing an earlier note.
pub fn mark_restored(backup: &Path, now: SystemTime) -> io::Result<()> {
    let seconds = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let note = restored_note(backup);
    // The backup folder can be written by the signed-in user: whatever is at the note's place,
    // a link included, is removed without being followed, and the note is made new.
    if let Ok(meta) = fs::symlink_metadata(&note) {
        // A real folder there is someone's: refused rather than deleted.
        if meta.is_dir() && !crate::paths::is_link(&meta) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "a folder has the put-back note's name",
            ));
        }
        crate::delete::delete_path(&note, &std::sync::atomic::AtomicBool::new(false))?;
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&note)?;
    io::Write::write_all(&mut file, seconds.to_string().as_bytes())
}

/// When `backup` was last put back, if it was and the note can be read.
pub fn restored_at(backup: &Path) -> Option<u64> {
    fs::read_to_string(restored_note(backup))
        .ok()?
        .trim()
        .parse()
        .ok()
}

pub fn delete_backup(dir: &Path, backup: &Path) -> io::Result<()> {
    let listed = list_backups(dir);
    let wanted = backup.to_string_lossy().to_lowercase();
    if !listed
        .iter()
        .any(|(p, _)| p.to_string_lossy().to_lowercase() == wanted)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "that is not one of FusionPC's registry backups",
        ));
    }
    let outcome = crate::delete::delete_path(backup, &std::sync::atomic::AtomicBool::new(false))?;
    if outcome.root_removed {
        // The note only says when the backup was put back; without the backup it means nothing.
        // A real folder with the note's name is someone else's and stays (see `mark_restored`).
        let note = restored_note(backup);
        if let Ok(meta) = fs::symlink_metadata(&note)
            && !(meta.is_dir() && !crate::paths::is_link(&meta))
        {
            let _ = crate::delete::delete_path(&note, &std::sync::atomic::AtomicBool::new(false));
        }
        Ok(())
    } else {
        Err(io::Error::other("the backup could not be deleted"))
    }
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

    /// Files "exist" only if they are in this list.
    fn present<'a>(files: &'a [&'a str]) -> impl Fn(&Path) -> Exists + 'a {
        move |path| {
            let text = path.to_string_lossy().to_lowercase();
            if text.starts_with("z:") {
                return Exists::Unknown;
            }
            if files.iter().any(|f| f.to_lowercase() == text) {
                Exists::Yes
            } else {
                Exists::No
            }
        }
    }

    fn seeded() -> FakeRegistry {
        let reg = FakeRegistry::default();
        let (cu, lm) = (Hive::CurrentUser, Hive::LocalMachine);
        reg.put_string(cu, View::Native, RUN, "Gone", r#""C:\Gone\gone.exe" --x"#);
        reg.put_string(cu, View::Native, RUN, "Here", r"C:\Here\here.exe");
        reg.put_string(cu, View::Native, RUN, "Usb", r"Z:\Portable\tool.exe");
        reg.put_string(cu, View::Native, RUN, "Relative", r"tool.exe");
        reg.put_string(
            lm,
            View::Native,
            &format!("{APP_PATHS}\\old.exe"),
            "",
            r"C:\Old\old.exe",
        );
        reg.put_string(
            lm,
            View::Native,
            &format!("{APP_PATHS}\\new.exe"),
            "",
            r"C:\Here\here.exe",
        );
        reg.put_string(
            lm,
            View::Native,
            &format!("{APP_PATHS}\\old.exe"),
            "Path",
            r"C:\Old",
        );
        reg.put(
            lm,
            View::Native,
            SHARED_DLLS,
            r"C:\Old\old.dll",
            Value::dword(1),
        );
        reg.put(
            lm,
            View::Native,
            SHARED_DLLS,
            r"C:\Here\here.exe",
            Value::dword(2),
        );
        reg.put_string(
            cu,
            View::Native,
            MUI_CACHE,
            r"C:\Old\old.exe.FriendlyAppName",
            "Old",
        );
        reg.put_string(
            cu,
            View::Native,
            MUI_CACHE,
            r"C:\Old\old.exe.ApplicationCompany",
            "Old Inc",
        );
        reg.put_string(cu, View::Native, MUI_CACHE, "LangID", "x");
        reg
    }

    const FILES: &[&str] = &[r"C:\Here\here.exe"];

    #[test]
    fn only_dead_entries_in_the_four_places_are_found() {
        let issues = scan(&seeded(), &no_env, &present(FILES));
        let found: Vec<(Kind, &str)> = issues
            .iter()
            .map(|i| (i.kind, i.missing.as_str()))
            .collect();
        assert!(found.contains(&(Kind::MissingStartupProgram, r"C:\Gone\gone.exe")));
        assert!(found.contains(&(Kind::MissingAppPath, r"C:\Old\old.exe")));
        assert!(found.contains(&(Kind::MissingSharedDll, r"C:\Old\old.dll")));
        assert!(found.contains(&(Kind::StaleMuiCache, r"C:\Old\old.exe")));
        assert_eq!(
            issues.len(),
            5,
            "two MUI names for the same program: {found:?}"
        );
        assert!(
            issues
                .iter()
                .all(|i| !i.missing.to_lowercase().contains("here"))
        );
        assert!(
            !issues.iter().any(|i| i.missing.starts_with("Z:")),
            "disconnected drives are never judged"
        );
        assert!(
            !issues.iter().any(|i| i.missing == "tool.exe"),
            "relative paths are skipped"
        );
    }

    #[test]
    fn fixing_backs_up_first_then_removes_only_the_chosen_entries() {
        let reg = seeded();
        let dir = TempDir::new();
        let issues = scan(&reg, &no_env, &present(FILES));
        let report = fix(
            &reg,
            &issues,
            &present(FILES),
            dir.path(),
            UNIX_EPOCH + Duration::from_secs(1234),
        );
        assert!(
            report.results.iter().all(Result::is_ok),
            "{:?}",
            report.results
        );
        let backup = report.backup.expect("backup written");
        assert!(backup.ends_with("registry-1234.json"));

        assert!(
            reg.get(Hive::CurrentUser, View::Native, RUN, "Gone")
                .expect("get")
                .is_none()
        );
        assert!(
            reg.get(Hive::CurrentUser, View::Native, RUN, "Here")
                .expect("get")
                .is_some()
        );
        assert!(
            reg.get(Hive::CurrentUser, View::Native, RUN, "Usb")
                .expect("get")
                .is_some()
        );
        assert!(!reg.has_key(
            Hive::LocalMachine,
            View::Native,
            &format!("{APP_PATHS}\\old.exe")
        ));
        assert!(reg.has_key(
            Hive::LocalMachine,
            View::Native,
            &format!("{APP_PATHS}\\new.exe")
        ));
        assert!(scan(&reg, &no_env, &present(FILES)).is_empty());
    }

    #[test]
    fn machine_wide_entries_come_back_only_from_the_protected_folder() {
        // Any program the person runs may edit a backup in their own AppData; restored from an
        // administrator window, a machine-wide startup entry would run for every account.
        let reg = FakeRegistry::default();
        let run = RUN;
        let planted = Backup {
            created: 1,
            entries: vec![
                BackupEntry {
                    hive: Hive::LocalMachine,
                    view: View::Native,
                    key: run.to_string(),
                    keys: vec![(
                        String::new(),
                        vec![("Planted".to_string(), Value::string(r"C:\evil.exe"))],
                    )],
                },
                BackupEntry {
                    hive: Hive::CurrentUser,
                    view: View::Native,
                    key: run.to_string(),
                    keys: vec![(
                        String::new(),
                        vec![("Mine".to_string(), Value::string(r"C:\mine.exe"))],
                    )],
                },
            ],
            files: Vec::new(),
        };
        let results = restore(&reg, &planted, false);
        assert!(
            reg.get(Hive::LocalMachine, View::Native, run, "Planted")
                .expect("get")
                .is_none(),
            "{results:?}"
        );
        assert!(results.iter().any(|(_, r)| r.is_err()));
        // The person's own entry still comes back.
        assert!(
            reg.get(Hive::CurrentUser, View::Native, run, "Mine")
                .expect("get")
                .is_some(),
            "{results:?}"
        );
        // The question says which values would come back, and which would not.
        let preview = restore_preview(&planted, false);
        assert_eq!(preview.len(), 2, "{preview:?}");
        assert!(preview[0].starts_with(r"HKLM\Software") && preview[0].contains("not put back"));
        assert!(
            preview[1].contains(r#"Mine = "C:\mine.exe""#),
            "{preview:?}"
        );
        // From the protected folder, both do.
        restore(&reg, &planted, true);
        assert!(
            reg.get(Hive::LocalMachine, View::Native, run, "Planted")
                .expect("get")
                .is_some()
        );
    }

    #[test]
    fn restoring_a_backup_puts_everything_back_exactly() {
        let reg = seeded();
        let before = scan(&reg, &no_env, &present(FILES));
        let dir = TempDir::new();
        let report = fix(
            &reg,
            &before,
            &present(FILES),
            dir.path(),
            UNIX_EPOCH + Duration::from_secs(5),
        );
        let backup = load_backup(&report.backup.expect("backup")).expect("loads");
        assert!(scan(&reg, &no_env, &present(FILES)).is_empty());
        let results = restore(&reg, &backup, true);
        assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
        let mut after = scan(&reg, &no_env, &present(FILES));
        let mut before = before;
        let key = |i: &Issue| format!("{:?}{}{:?}", i.kind, i.key, i.name);
        after.sort_by_key(key);
        before.sort_by_key(key);
        assert_eq!(after, before);
        // The App Paths key came back with its extra "Path" value too.
        assert!(
            reg.get(
                Hive::LocalMachine,
                View::Native,
                &format!("{APP_PATHS}\\old.exe"),
                "Path"
            )
            .expect("get")
            .is_some()
        );
    }

    #[test]
    fn nothing_is_changed_if_the_backup_cannot_be_saved() {
        let reg = seeded();
        let dir = TempDir::new();
        // A file where the backup folder should be makes saving fail.
        let blocker = dir.write("blocked", 1);
        let issues = scan(&reg, &no_env, &present(FILES));
        let report = fix(&reg, &issues, &present(FILES), &blocker, UNIX_EPOCH);
        assert!(report.backup.is_none());
        assert!(
            report
                .results
                .iter()
                .all(|r| r.as_ref().is_err_and(|e| e.contains("nothing was changed")))
        );
        assert!(
            reg.writes.borrow().is_empty(),
            "no registry change was made"
        );
    }

    #[test]
    fn forged_issues_and_files_that_came_back_are_refused() {
        let reg = seeded();
        let dir = TempDir::new();
        let forged = Issue {
            kind: Kind::MissingStartupProgram,
            hive: Hive::LocalMachine,
            view: View::Native,
            key: r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon".to_string(),
            name: Some("Shell".to_string()),
            missing: r"C:\Gone\x.exe".to_string(),
        };
        let whole_branch = Issue {
            kind: Kind::MissingAppPath,
            name: None,
            key: APP_PATHS.to_string(),
            ..forged.clone()
        };
        let back = Issue {
            key: RUN.to_string(),
            hive: Hive::CurrentUser,
            name: Some("Here".to_string()),
            missing: r"C:\Here\here.exe".to_string(),
            ..forged.clone()
        };
        let report = fix(
            &reg,
            &[forged, whole_branch, back],
            &present(FILES),
            dir.path(),
            UNIX_EPOCH,
        );
        assert!(
            report.results.iter().all(Result::is_err),
            "{:?}",
            report.results
        );
        assert!(report.backup.is_none());
        assert!(reg.writes.borrow().is_empty());
    }

    #[test]
    fn the_32_bit_view_looks_in_syswow64_for_system32_files() {
        let reg = FakeRegistry::default();
        reg.put(
            Hive::LocalMachine,
            View::Wow32,
            SHARED_DLLS,
            r"C:\Windows\System32\real.dll",
            Value::dword(1),
        );
        reg.put(
            Hive::LocalMachine,
            View::Wow32,
            SHARED_DLLS,
            r"C:\Windows\System32\gone.dll",
            Value::dword(1),
        );
        let files = [r"C:\Windows\SysWOW64\real.dll"];
        let issues = scan(&reg, &no_env, &present(&files));
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].missing.ends_with("gone.dll"));
    }

    #[test]
    fn the_32_bit_view_looks_in_program_files_x86_too() {
        // A 32-bit COM server written as `%CommonProgramFiles%\...` (DAO, OLE DB) means the
        // `Program Files (x86)` folder, but a 64-bit FusionPC expands it to `Program Files`.
        let reg = FakeRegistry::default();
        for name in [
            r"C:\Program Files\Common Files\Microsoft Shared\DAO\dao360.dll",
            r"C:\Program Files\Gone\gone.dll",
        ] {
            reg.put(
                Hive::LocalMachine,
                View::Wow32,
                SHARED_DLLS,
                name,
                Value::dword(1),
            );
        }
        let files = [r"C:\Program Files (x86)\Common Files\Microsoft Shared\DAO\dao360.dll"];
        let issues = scan(&reg, &no_env, &present(&files));
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].missing.ends_with("gone.dll"));
    }

    #[test]
    fn backups_are_listed_newest_first() {
        let reg = seeded();
        let dir = TempDir::new();
        let issues = scan(&reg, &no_env, &present(FILES));
        fix(
            &reg,
            &issues[..1],
            &present(FILES),
            dir.path(),
            UNIX_EPOCH + Duration::from_secs(10),
        );
        fix(
            &reg,
            &issues[1..2],
            &present(FILES),
            dir.path(),
            UNIX_EPOCH + Duration::from_secs(20),
        );
        let found = list_backups(dir.path());
        assert_eq!(found.iter().map(|(_, t)| *t).collect::<Vec<_>>(), [20, 10]);
    }

    #[test]
    fn two_fixes_in_the_same_second_keep_both_backups() {
        // Removing several programs' leftovers in a row writes backups in the same second.
        let reg = seeded();
        let dir = TempDir::new();
        let issues = scan(&reg, &no_env, &present(FILES));
        let now = UNIX_EPOCH + Duration::from_secs(30);
        let first = fix(&reg, &issues[..1], &present(FILES), dir.path(), now);
        let second = fix(&reg, &issues[1..2], &present(FILES), dir.path(), now);
        let (first, second) = (first.backup.expect("first"), second.backup.expect("second"));
        assert_ne!(first, second);
        let found = list_backups(dir.path());
        assert_eq!(found.len(), 2, "{found:?}");
        // Each backup puts back its own entries.
        for (path, issue) in [(&first, &issues[0]), (&second, &issues[1])] {
            let backup = load_backup(path).expect("loads");
            assert_eq!(backup.entries.len(), 1);
            assert_eq!(backup.entries[0].key, issue.key);
            assert!(restore(&reg, &backup, true).iter().all(|(_, r)| r.is_ok()));
        }
        assert_eq!(scan(&reg, &no_env, &present(FILES)).len(), issues.len());
    }

    #[test]
    fn the_real_existence_check_does_not_judge_missing_drives() {
        assert_eq!(
            disk_exists(Path::new(r"Q:\definitely\not\here.exe")),
            Exists::Unknown
        );
        let dir = TempDir::new();
        let file = dir.write("a.exe", 1);
        assert_eq!(disk_exists(&file), Exists::Yes);
        assert_eq!(disk_exists(&dir.path().join("b.exe")), Exists::No);
    }

    fn windows_root(name: &str) -> Option<String> {
        (name == "SystemRoot").then(|| r"C:\Windows".to_string())
    }

    fn seeded_more() -> FakeRegistry {
        let reg = FakeRegistry::default();
        let (cu, lm) = (Hive::CurrentUser, Hive::LocalMachine);
        reg.put_string(lm, View::Native, FONTS, "Arial (TrueType)", "arial.ttf");
        reg.put_string(lm, View::Native, FONTS, "Gone (TrueType)", "gone.ttf");
        reg.put_string(
            cu,
            View::Native,
            FONTS,
            "Mine (TrueType)",
            r"C:\Users\me\fonts\mine.ttf",
        );
        reg.put_string(lm, View::Native, FONTS, "Odd", r"..\..\evil.ttf");
        let entry = |key: &str, values: &[(&str, &str)], hive: Hive| {
            for (name, value) in values {
                reg.put_string(
                    hive,
                    View::Native,
                    &format!("{UNINSTALL}\\{key}"),
                    name,
                    value,
                );
            }
        };
        entry(
            "Dead",
            &[
                ("DisplayName", "Dead App"),
                ("UninstallString", r#""C:\Dead\unins000.exe""#),
            ],
            lm,
        );
        entry(
            "StillThere",
            &[
                ("DisplayName", "Moved App"),
                ("UninstallString", r"C:\Moved\unins.exe"),
                ("InstallLocation", r"C:\Here"),
            ],
            lm,
        );
        entry(
            "Msi",
            &[
                ("DisplayName", "Msi App"),
                ("UninstallString", r"C:\Gone\setup.exe"),
            ],
            lm,
        );
        reg.put(
            lm,
            View::Native,
            &format!("{UNINSTALL}\\Msi"),
            "WindowsInstaller",
            Value::dword(1),
        );
        entry(
            "Update",
            &[
                ("DisplayName", "An update"),
                ("UninstallString", r"C:\Gone\upd.exe"),
                ("ParentKeyName", "Dead"),
            ],
            lm,
        );
        entry(
            "Relative",
            &[
                ("DisplayName", "Rel"),
                ("UninstallString", "msiexec /x{1234}"),
            ],
            lm,
        );
        reg
    }

    #[test]
    fn missing_fonts_and_orphaned_uninstall_entries_are_found_with_care() {
        let files = [
            r"C:\Windows\Fonts\arial.ttf",
            r"C:\Here",
            r"C:\Users\me\fonts\mine.ttf",
        ];
        let issues = scan(&seeded_more(), &windows_root, &present(&files));
        let found: Vec<(Kind, &str)> = issues
            .iter()
            .map(|i| (i.kind, i.missing.as_str()))
            .collect();
        assert!(
            found.contains(&(Kind::MissingFont, r"C:\Windows\Fonts\gone.ttf")),
            "{found:?}"
        );
        assert!(
            found.contains(&(Kind::OrphanedUninstall, r"C:\Dead\unins000.exe")),
            "{found:?}"
        );
        assert_eq!(issues.len(), 2, "{found:?}");
        let orphan = issues
            .iter()
            .find(|i| i.kind == Kind::OrphanedUninstall)
            .expect("orphan");
        assert!(orphan.name.is_none() && orphan.key.to_lowercase().ends_with(r"\dead"));
        assert!(is_allowed(orphan));
        assert!(issues.iter().all(is_allowed));
    }

    #[test]
    fn the_new_kinds_cannot_reach_outside_their_places() {
        let mut bad = Issue {
            kind: Kind::OrphanedUninstall,
            hive: Hive::LocalMachine,
            view: View::Native,
            key: format!("{UNINSTALL}\\A\\B"),
            name: None,
            missing: r"C:\x.exe".into(),
        };
        assert!(!is_allowed(&bad), "nested keys are refused");
        bad.key = UNINSTALL.to_string();
        assert!(!is_allowed(&bad), "the whole Uninstall key is refused");
        bad.kind = Kind::MissingFont;
        bad.key = r"SOFTWARE\Microsoft\Windows".to_string();
        bad.name = Some("x".into());
        assert!(!is_allowed(&bad));
    }

    #[test]
    fn ignored_issues_stay_out_of_the_list_and_a_damaged_ignore_file_is_an_error() {
        let files = [
            r"C:\Windows\Fonts\arial.ttf",
            r"C:\Here",
            r"C:\Users\me\fonts\mine.ttf",
        ];
        let issues = scan(&seeded_more(), &windows_root, &present(&files));
        let dir = TempDir::new();
        let file = ignore_path(dir.path());
        assert!(load_ignored(&file).expect("none yet").is_empty());
        let keep = vec![issue_id(&issues[0])];
        save_ignored(&file, &keep).expect("saves");
        let loaded = load_ignored(&file).expect("loads");
        assert_eq!(loaded, keep);
        let left = without_ignored(issues.clone(), &loaded);
        assert_eq!(left.len(), issues.len() - 1);
        fs::write(&file, "{ not a list").expect("damage");
        assert_eq!(
            load_ignored(&file).expect_err("damaged").kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn only_listed_backups_can_be_deleted() {
        let dir = TempDir::new();
        let backup = Backup {
            created: 55,
            entries: Vec::new(),
            files: Vec::new(),
        };
        let saved = save_backup(dir.path(), &backup).expect("saves");
        let other = dir.write("notes.txt", 3);
        assert!(delete_backup(dir.path(), &other).is_err());
        assert!(other.exists());
        let outside = TempDir::new();
        let stranger = outside.write("registry-1.json", 3);
        assert!(delete_backup(dir.path(), &stranger).is_err());
        assert!(stranger.exists());
        delete_backup(dir.path(), &saved).expect("deletes");
        assert!(!saved.exists());
        assert!(list_backups(dir.path()).is_empty());
    }

    mod hostile_ignore_list {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(64))]

            /// The ignore list is either read fully or refused; it never panics.
            #[test]
            fn any_content_is_read_or_refused(content in ".{0,200}") {
                let dir = TempDir::new();
                let file = ignore_path(dir.path());
                fs::write(&file, content).expect("write");
                let _ = load_ignored(&file);
            }
        }
    }

    // ----- classes, file types, shell extensions, empty keys -----

    fn windows_env(name: &str) -> Option<String> {
        name.eq_ignore_ascii_case("SystemRoot")
            .then(|| r"C:\Windows".to_string())
    }

    const GONE_CLASS: &str = "{11111111-1111-1111-1111-111111111111}";
    const HERE_CLASS: &str = "{22222222-2222-2222-2222-222222222222}";
    const WINDOWS_CLASS: &str = "{33333333-3333-3333-3333-333333333333}";

    fn with_classes() -> FakeRegistry {
        let reg = FakeRegistry::default();
        let (lm, cu) = (Hive::LocalMachine, Hive::CurrentUser);
        let clsid = |class: &str| format!(r"{CLASSES_MACHINE}\CLSID\{class}");
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{}\InprocServer32", clsid(GONE_CLASS)),
            "",
            r"C:\Program Files\Old App\shell ext.dll",
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{}\InprocServer32", clsid(HERE_CLASS)),
            "",
            r"C:\Program Files\New App\ext.dll",
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{}\InprocServer32", clsid(WINDOWS_CLASS)),
            "",
            r"C:\Windows\System32\gone-but-windows.dll",
        );
        // A class with a relative server (cannot be judged) and one on an unplugged drive.
        reg.put_string(
            lm,
            View::Native,
            &format!(
                r"{}\InprocServer32",
                clsid("{44444444-4444-4444-4444-444444444444}")
            ),
            "",
            "ole32.dll",
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(
                r"{}\LocalServer32",
                clsid("{55555555-5555-5555-5555-555555555555}")
            ),
            "",
            r#""Z:\Portable\srv.exe" /Embedding"#,
        );
        // A class with two servers where one is present: not dead.
        reg.put_string(
            lm,
            View::Native,
            &format!(
                r"{}\InprocServer32",
                clsid("{66666666-6666-6666-6666-666666666666}")
            ),
            "",
            r"C:\Gone\a.dll",
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(
                r"{}\LocalServer32",
                clsid("{66666666-6666-6666-6666-666666666666}")
            ),
            "",
            r"C:\Program Files\New App\ext.dll",
        );
        // The same dead server in the user's own classes.
        reg.put_string(
            cu,
            View::Native,
            &format!(r"{CLASSES_USER}\CLSID\{GONE_CLASS}\InprocServer32"),
            "",
            r"C:\Users\me\gone.dll",
        );

        // File types.
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\OldViewer.File\shell\open\command"),
            "",
            r#""C:\Program Files\Old App\viewer.exe" "%1""#,
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\NewViewer.File\shell\open\command"),
            "",
            r#""C:\Program Files\New App\ext.dll" "%1""#,
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\Mixed.File\shell\open\command"),
            "",
            r#""C:\Gone\a.exe" "%1""#,
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\Mixed.File\shell\edit\command"),
            "",
            r#""C:\Program Files\New App\ext.dll" "%1""#,
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\Shell.File\shell\open\command"),
            "",
            "rundll32.exe something",
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\WinTool.File\shell\open\command"),
            "",
            r#""C:\Windows\gone-tool.exe" "%1""#,
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\.old"),
            "",
            "OldViewer.File",
        );

        // Shell extensions.
        reg.put_string(
            lm,
            View::Native,
            APPROVED,
            GONE_CLASS,
            "Old shell extension",
        );
        reg.put_string(
            lm,
            View::Native,
            APPROVED,
            HERE_CLASS,
            "New shell extension",
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\*\shellex\ContextMenuHandlers\OldMenu"),
            "",
            GONE_CLASS,
        );
        reg.put_string(
            lm,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\*\shellex\ContextMenuHandlers\NewMenu"),
            "",
            HERE_CLASS,
        );

        // Empty keys.
        reg.put_string(cu, View::Native, r"Software\Leftover", "x", "1");
        reg.delete_value(cu, View::Native, r"Software\Leftover", "x")
            .expect("empty it");
        reg.put_string(cu, View::Native, r"Software\Keeper", "x", "1");
        reg.put_string(cu, View::Native, r"Software\Policies", "x", "1");
        reg.delete_value(cu, View::Native, r"Software\Policies", "x")
            .expect("empty it");
        reg
    }

    fn classes_scan(reg: &FakeRegistry) -> Vec<Issue> {
        let files = [r"C:\Program Files\New App\ext.dll"];
        scan(reg, &windows_env, &present(&files))
            .into_iter()
            .filter(|i| {
                matches!(
                    i.kind,
                    Kind::MissingComServer
                        | Kind::BrokenFileType
                        | Kind::MissingShellExtension
                        | Kind::EmptyKey
                )
            })
            .collect()
    }

    #[test]
    fn dead_components_file_types_extensions_and_empty_keys_are_found_and_the_rest_is_left_alone() {
        let issues = classes_scan(&with_classes());
        let of = |kind: Kind| -> Vec<&Issue> { issues.iter().filter(|i| i.kind == kind).collect() };

        let com = of(Kind::MissingComServer);
        let com_keys: Vec<&str> = com.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(com.len(), 2, "{com_keys:?}");
        assert!(com.iter().any(|i| i.hive == Hive::LocalMachine
            && i.key.to_lowercase().ends_with(GONE_CLASS)
            && i.missing.contains("shell ext.dll")));
        assert!(
            com.iter().any(|i| i.hive == Hive::CurrentUser),
            "the user's own class too"
        );

        let types = of(Kind::BrokenFileType);
        assert_eq!(types.len(), 1, "{types:?}");
        assert!(
            types[0].key.ends_with("OldViewer.File")
                || types[0].key.to_lowercase().ends_with("oldviewer.file")
        );

        let ext = of(Kind::MissingShellExtension);
        assert_eq!(
            ext.len(),
            2,
            "one approved entry and one menu handler: {ext:?}"
        );
        assert!(ext.iter().any(|i| {
            i.name
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(GONE_CLASS))
        }));
        assert!(
            ext.iter()
                .any(|i| i.name.is_none() && i.key.to_lowercase().ends_with("oldmenu"))
        );

        let empty = of(Kind::EmptyKey);
        assert_eq!(empty.len(), 1, "{empty:?}");
        assert_eq!(empty[0].key.to_lowercase(), r"software\leftover");

        for issue in &issues {
            assert!(is_allowed(issue), "{issue:?}");
        }
        assert_eq!(Kind::MissingComServer.risk(), Risk::Medium);
        assert_eq!(Kind::EmptyKey.risk(), Risk::Low);
        assert_eq!(Risk::Medium.label(), "Check first");
    }

    #[test]
    fn fixing_the_new_kinds_backs_up_then_removes_and_restore_puts_it_all_back() {
        let reg = with_classes();
        let issues = classes_scan(&reg);
        let dir = TempDir::new();
        let files = [r"C:\Program Files\New App\ext.dll"];
        let report = fix(
            &reg,
            &issues,
            &present(&files),
            dir.path(),
            SystemTime::now(),
        );
        assert!(
            report.results.iter().all(Result::is_ok),
            "{:?}",
            report.results
        );
        let backup_path = report.backup.expect("a backup");
        assert!(!reg.has_key(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\CLSID\{GONE_CLASS}")
        ));
        assert!(!reg.has_key(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\OldViewer.File")
        ));
        assert!(!reg.has_key(Hive::CurrentUser, View::Native, r"Software\Leftover"));
        assert!(
            reg.has_key(
                Hive::LocalMachine,
                View::Native,
                &format!(r"{CLASSES_MACHINE}\CLSID\{HERE_CLASS}")
            ),
            "a live class is untouched"
        );
        assert!(reg.has_key(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\NewViewer.File")
        ));
        assert!(reg.has_key(Hive::CurrentUser, View::Native, r"Software\Keeper"));
        assert!(
            reg.get(Hive::LocalMachine, View::Native, APPROVED, GONE_CLASS)
                .expect("get")
                .is_none(),
            "the approved entry is gone"
        );
        assert!(
            reg.get(Hive::LocalMachine, View::Native, APPROVED, HERE_CLASS)
                .expect("get")
                .is_some()
        );

        let backup = load_backup(&backup_path).expect("load");
        let restored = restore(&reg, &backup, true);
        assert!(restored.iter().all(|(_, r)| r.is_ok()), "{restored:?}");
        assert!(reg.has_key(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\CLSID\{GONE_CLASS}\InprocServer32")
        ));
        assert!(reg.has_key(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\OldViewer.File\shell\open\command")
        ));
        assert!(
            reg.has_key(Hive::CurrentUser, View::Native, r"Software\Leftover"),
            "an empty key comes back empty"
        );
        assert!(
            reg.get(Hive::LocalMachine, View::Native, APPROVED, GONE_CLASS)
                .expect("get")
                .is_some()
        );
        // And the scan finds them again, which shows the restore was exact.
        assert_eq!(classes_scan(&reg).len(), issues.len());
    }

    #[test]
    fn a_key_that_is_no_longer_empty_or_a_file_that_came_back_is_not_removed() {
        let reg = with_classes();
        let issues = classes_scan(&reg);
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Software\Leftover",
            "now",
            "used",
        );
        let dir = TempDir::new();
        let back = [
            r"C:\Program Files\New App\ext.dll",
            r"C:\Program Files\Old App\shell ext.dll",
            r"C:\Users\me\gone.dll",
        ];
        let report = fix(
            &reg,
            &issues,
            &present(&back),
            dir.path(),
            SystemTime::now(),
        );
        for (issue, result) in issues.iter().zip(&report.results) {
            match issue.kind {
                Kind::EmptyKey | Kind::MissingComServer => {
                    assert!(result.is_err(), "{issue:?} should be refused: {result:?}");
                }
                _ => {}
            }
        }
        assert!(reg.has_key(Hive::CurrentUser, View::Native, r"Software\Leftover"));
        assert!(reg.has_key(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{CLASSES_MACHINE}\CLSID\{GONE_CLASS}")
        ));
    }

    #[test]
    fn forged_issues_outside_the_allowed_places_are_refused() {
        let mk = |kind: Kind, hive: Hive, key: &str, name: Option<&str>| Issue {
            kind,
            hive,
            view: View::Native,
            key: key.to_string(),
            name: name.map(str::to_string),
            missing: r"C:\Gone\x.dll".to_string(),
        };
        let bad = [
            mk(
                Kind::EmptyKey,
                Hive::CurrentUser,
                r"Software\Microsoft",
                None,
            ),
            mk(Kind::EmptyKey, Hive::CurrentUser, r"Software\A\B", None),
            mk(Kind::EmptyKey, Hive::LocalMachine, r"SOFTWARE\Vendor", None),
            mk(
                Kind::MissingComServer,
                Hive::LocalMachine,
                r"SOFTWARE\Classes\CLSID",
                None,
            ),
            mk(
                Kind::MissingComServer,
                Hive::LocalMachine,
                r"SOFTWARE\Classes\CLSID\{x}",
                None,
            ),
            mk(
                Kind::MissingComServer,
                Hive::LocalMachine,
                r"SOFTWARE\Microsoft\Windows",
                None,
            ),
            mk(
                Kind::BrokenFileType,
                Hive::LocalMachine,
                r"SOFTWARE\Classes\.txt",
                None,
            ),
            mk(
                Kind::BrokenFileType,
                Hive::LocalMachine,
                r"SOFTWARE\Classes\CLSID",
                None,
            ),
            mk(
                Kind::BrokenFileType,
                Hive::LocalMachine,
                r"SOFTWARE\Classes\Folder",
                None,
            ),
            mk(
                Kind::BrokenFileType,
                Hive::LocalMachine,
                r"SOFTWARE\Classes\Vendor.File\shell",
                None,
            ),
            mk(
                Kind::MissingShellExtension,
                Hive::LocalMachine,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
                Some(GONE_CLASS),
            ),
            mk(
                Kind::MissingShellExtension,
                Hive::LocalMachine,
                APPROVED,
                Some("not-a-guid"),
            ),
            mk(
                Kind::MissingShellExtension,
                Hive::LocalMachine,
                r"SOFTWARE\Classes\*\shellex\ContextMenuHandlers",
                None,
            ),
        ];
        for issue in &bad {
            assert!(!is_allowed(issue), "{issue:?}");
        }
        let reg = with_classes();
        reg.writes.borrow_mut().clear();
        let dir = TempDir::new();
        let report = fix(&reg, &bad, &present(&[]), dir.path(), SystemTime::now());
        assert!(report.results.iter().all(Result::is_err));
        assert!(report.backup.is_none(), "nothing was backed up or changed");
        assert!(reg.writes.borrow().is_empty());
    }

    #[test]
    fn server_paths_are_taken_whole_even_with_spaces_and_quotes() {
        assert_eq!(
            server_file(r"C:\Program Files\App\a b.dll").as_deref(),
            Some(r"C:\Program Files\App\a b.dll")
        );
        assert_eq!(
            server_file(r#""C:\Program Files\App\srv.exe" /Embedding"#).as_deref(),
            Some(r"C:\Program Files\App\srv.exe")
        );
        assert_eq!(
            server_file(r"C:\App\srv.exe /Embedding").as_deref(),
            Some(r"C:\App\srv.exe")
        );
        assert_eq!(server_file("ole32.dll"), None);
        assert_eq!(server_file(r"%SystemRoot%\system32\x.dll"), None);
        assert_eq!(server_file(r"C:\App\x.dllx"), None);
        assert!(under(r"C:\Windows\System32\x.dll", r"C:\Windows"));
        assert!(!under(r"C:\WindowsApps\x.dll", r"C:\Windows"));
    }

    #[test]
    fn leftover_settings_are_removed_with_a_backup_restored_exactly_and_refused_when_unsafe() {
        let reg = FakeRegistry::default();
        let cu = Hive::CurrentUser;
        reg.put_string(
            cu,
            View::Native,
            r"Software\Acme\Widget Pro",
            "Setting",
            "1",
        );
        reg.put_string(
            cu,
            View::Native,
            r"Software\Acme\Widget Pro\Deep",
            "Other",
            "2",
        );
        let issue = |key: &str| Issue {
            kind: Kind::LeftoverKey,
            hive: cu,
            view: View::Native,
            key: key.to_string(),
            name: None,
            missing: "Widget Pro".to_string(),
        };
        let good = issue(r"Software\Acme\Widget Pro");
        assert!(is_allowed(&good));
        for key in [
            r"Software",
            r"Software\Microsoft\Widget Pro",
            r"Software\Acme\Widget Pro\Deep\Deeper",
            r"Software\Classes",
            r"Software\Acme\Microsoft",
        ] {
            assert!(!is_allowed(&issue(key)), "{key}");
        }
        let mut without_program = issue(r"Software\Acme\Widget Pro");
        without_program.missing = String::new();
        assert!(!is_allowed(&without_program));

        let dir = TempDir::new();
        let report = fix(
            &reg,
            std::slice::from_ref(&good),
            &present(&[]),
            dir.path(),
            SystemTime::now(),
        );
        assert!(
            report.results.iter().all(Result::is_ok),
            "{:?}",
            report.results
        );
        assert!(!reg.has_key(cu, View::Native, r"Software\Acme\Widget Pro"));
        let backup = load_backup(&report.backup.expect("a backup")).expect("load");
        let restored = restore(&reg, &backup, true);
        assert!(restored.iter().all(|(_, r)| r.is_ok()), "{restored:?}");
        assert!(reg.has_key(cu, View::Native, r"Software\Acme\Widget Pro\Deep"));
        assert_eq!(
            reg.get(cu, View::Native, r"Software\Acme\Widget Pro", "Setting")
                .expect("get")
                .and_then(|v| v.as_string()),
            Some("1".to_string())
        );

        // If the program has been installed again, nothing is removed.
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{UNINSTALL}\{{W}}"),
            "DisplayName",
            "Widget Pro",
        );
        let again = fix(&reg, &[good], &present(&[]), dir.path(), SystemTime::now());
        assert!(again.results[0].is_err());
        assert!(reg.has_key(cu, View::Native, r"Software\Acme\Widget Pro"));
    }

    fn put_path(reg: &FakeRegistry, hive: Hive, key: &str, text: &str) {
        let mut value = Value::string(text);
        value.kind = REG_EXPAND_SZ;
        reg.put(hive, View::Native, key, PATH_NAME, value);
    }

    fn path_text(reg: &FakeRegistry, hive: Hive, key: &str) -> (String, u32) {
        let value = reg
            .get(hive, View::Native, key, PATH_NAME)
            .expect("get")
            .expect("a PATH");
        (value.as_string().expect("text"), value.kind)
    }

    /// Folders that exist; `Z:` is a drive that is not connected.
    const FOLDERS: &[&str] = &[r"C:\Here\bin", r"C:\Tools"];

    fn with_paths() -> FakeRegistry {
        let reg = FakeRegistry::default();
        put_path(
            &reg,
            Hive::CurrentUser,
            ENV_USER,
            r#"C:\Here\bin;C:\Gone\bin\;%USERPROFILE%\Gone;"C:\Old Tool";Z:\Usb;relative\bin;;C:\Gone\bin;C:\Windows\Gone"#,
        );
        put_path(
            &reg,
            Hive::LocalMachine,
            ENV_MACHINE,
            r"C:\Tools;C:\Removed\Program",
        );
        reg
    }

    #[test]
    fn dead_path_folders_are_found_once_and_unclear_entries_are_never_judged() {
        let issues = scan(&with_paths(), &windows_env, &present(FOLDERS));
        let found: Vec<(Hive, &str)> = issues
            .iter()
            .filter(|i| i.kind == Kind::DeadPathFolder)
            .map(|i| (i.hive, i.missing.as_str()))
            .collect();
        assert_eq!(
            found,
            vec![
                (Hive::CurrentUser, r"C:\Gone\bin"),
                (Hive::CurrentUser, r"C:\Old Tool"),
                (Hive::LocalMachine, r"C:\Removed\Program"),
            ]
        );
        assert!(issues.iter().all(|i| i.kind != Kind::DeadPathFolder
            || (i.name.as_deref() == Some(PATH_NAME) && i.risk() == Risk::Low)));
    }

    #[test]
    fn removing_a_dead_path_folder_keeps_the_rest_and_putting_it_back_keeps_what_came_since() {
        let reg = with_paths();
        let dir = TempDir::new();
        let issues = scan(&reg, &windows_env, &present(FOLDERS));
        let report = fix(
            &reg,
            &issues,
            &present(FOLDERS),
            dir.path(),
            UNIX_EPOCH + Duration::from_secs(77),
        );
        assert!(
            report.results.iter().all(Result::is_ok),
            "{:?}",
            report.results
        );
        let (user, kind) = path_text(&reg, Hive::CurrentUser, ENV_USER);
        assert_eq!(
            user,
            r"C:\Here\bin;%USERPROFILE%\Gone;Z:\Usb;relative\bin;;C:\Windows\Gone"
        );
        assert_eq!(kind, crate::registry::REG_EXPAND_SZ, "the type is kept");
        assert_eq!(
            path_text(&reg, Hive::LocalMachine, ENV_MACHINE).0,
            r"C:\Tools"
        );
        assert!(
            scan(&reg, &windows_env, &present(FOLDERS))
                .iter()
                .all(|i| i.kind != Kind::DeadPathFolder)
        );

        // A program adds itself to the PATH afterwards; putting the backup back keeps it.
        put_path(
            &reg,
            Hive::CurrentUser,
            ENV_USER,
            &format!(r"{user};C:\New"),
        );
        let backup = load_backup(&report.backup.expect("backup")).expect("load");
        let results = restore(&reg, &backup, true);
        assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
        assert_eq!(
            path_text(&reg, Hive::CurrentUser, ENV_USER).0,
            r#"C:\Here\bin;C:\Gone\bin\;%USERPROFILE%\Gone;"C:\Old Tool";Z:\Usb;relative\bin;;C:\Windows\Gone;C:\New"#
        );
        assert_eq!(
            path_text(&reg, Hive::LocalMachine, ENV_MACHINE).0,
            r"C:\Tools;C:\Removed\Program"
        );
        // Putting it back again writes nothing twice.
        let before = path_text(&reg, Hive::CurrentUser, ENV_USER);
        restore(&reg, &backup, true);
        assert_eq!(path_text(&reg, Hive::CurrentUser, ENV_USER), before);
    }

    #[test]
    fn forged_path_issues_a_folder_that_came_back_and_an_emptied_path_are_refused() {
        let reg = with_paths();
        let dir = TempDir::new();
        let forged = |key: &str, name: &str, missing: &str| Issue {
            kind: Kind::DeadPathFolder,
            hive: Hive::CurrentUser,
            view: View::Native,
            key: key.to_string(),
            name: Some(name.to_string()),
            missing: missing.to_string(),
        };
        let issues = [
            forged(RUN, PATH_NAME, r"C:\Gone\bin"),
            forged(ENV_USER, "TEMP", r"C:\Gone\bin"),
            forged(ENV_USER, PATH_NAME, r"%USERPROFILE%\Gone"),
            forged(ENV_USER, PATH_NAME, r"C:\Here\bin"),
        ];
        let report = fix(&reg, &issues, &present(FOLDERS), dir.path(), UNIX_EPOCH);
        assert!(
            report.results.iter().all(Result::is_err),
            "{:?}",
            report.results
        );
        assert!(report.backup.is_none());

        let only = FakeRegistry::default();
        put_path(&only, Hive::CurrentUser, ENV_USER, r"C:\Gone\bin;");
        let issues = scan(&only, &windows_env, &present(FOLDERS));
        let report = fix(&only, &issues, &present(FOLDERS), dir.path(), UNIX_EPOCH);
        assert!(
            report.results.iter().all(Result::is_err),
            "{:?}",
            report.results
        );
        assert_eq!(
            path_text(&only, Hive::CurrentUser, ENV_USER).0,
            r"C:\Gone\bin;"
        );
    }

    #[test]
    fn the_put_back_note_is_kept_beside_its_backup_and_goes_with_it() {
        let dir = TempDir::new();
        let backup = Backup {
            created: 500,
            entries: Vec::new(),
            files: Vec::new(),
        };
        let path = save_backup(dir.path(), &backup).expect("saved");
        assert_eq!(restored_at(&path), None);
        mark_restored(&path, UNIX_EPOCH + Duration::from_secs(900)).expect("noted");
        assert_eq!(restored_at(&path), Some(900));
        assert_eq!(
            list_backups(dir.path()),
            vec![(path.clone(), 500)],
            "the note is not a backup"
        );
        delete_backup(dir.path(), &path).expect("deleted");
        assert!(!restored_note(&path).exists());

        // A real folder with the note's name is not the note, and stays with what it holds.
        let other = save_backup(
            dir.path(),
            &Backup {
                created: 600,
                entries: Vec::new(),
                files: Vec::new(),
            },
        )
        .expect("saved");
        let folder = restored_note(&other);
        fs::create_dir(&folder).expect("mkdir");
        fs::write(folder.join("kept.txt"), "kept").expect("write");
        delete_backup(dir.path(), &other).expect("deleted");
        assert!(!other.exists());
        assert!(folder.join("kept.txt").exists());
    }

    #[test]
    fn a_saved_path_is_merged_in_order_without_duplicates() {
        let v = |s: &str| -> Vec<String> { s.split(';').map(str::to_string).collect() };
        assert_eq!(
            merged_path(&v("A:\\a;C:\\b;C:\\c"), &v("A:\\a;C:\\c")),
            v("A:\\a;C:\\b;C:\\c")
        );
        assert_eq!(
            merged_path(&v("C:\\b;C:\\a"), &v("C:\\a;C:\\n")),
            v("C:\\b;C:\\a;C:\\n")
        );
        assert_eq!(merged_path(&v("C:\\a\\"), &v("c:\\A")), v("c:\\A"));
        assert_eq!(merged_path(&v("C:\\a;C:\\b"), &[]), v("C:\\a;C:\\b"));
        // A drive's root is not the drive's current folder.
        assert_eq!(
            merged_path(&v(r"C:\;C:\Gone;C:\Keep"), &v(r"C:;C:\Keep")),
            v(r"C:\;C:\Gone;C:;C:\Keep")
        );
        // Spellings the scan never judges still match themselves.
        assert_eq!(
            merged_path(
                &v(r#"C:\Tools~1\bin\;"C:\x\..\y""#),
                &v(r"C:\Tools~1\bin;C:\x\..\y")
            ),
            v(r"C:\Tools~1\bin;C:\x\..\y")
        );
        // An entry written twice: what followed each copy is put back after that copy.
        assert_eq!(
            merged_path(&v("C:\\a;C:\\b;C:\\a;C:\\c"), &v("C:\\a;C:\\a")),
            v("C:\\a;C:\\b;C:\\a;C:\\c")
        );
    }

    #[test]
    fn a_folder_spelled_round_the_windows_folder_is_never_judged() {
        let reg = FakeRegistry::default();
        put_path(
            &reg,
            Hive::CurrentUser,
            ENV_USER,
            r"C:\Temp\..\Windows\Gone;C:\Temp\.\Gone;C:/Windows/Gone;C:\WINDOW~1\Gone;C:\Gone",
        );
        let found: Vec<String> = scan(&reg, &windows_env, &present(&[]))
            .into_iter()
            .filter(|i| i.kind == Kind::DeadPathFolder)
            .map(|i| i.missing)
            .collect();
        assert_eq!(found, [r"C:\Gone"]);
    }

    #[test]
    fn a_variable_put_back_into_a_plain_text_path_keeps_expanding() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        put_path(
            &reg,
            Hive::CurrentUser,
            ENV_USER,
            r"C:\Here\bin;%USERPROFILE%\bin;C:\Gone",
        );
        let issues = scan(&reg, &windows_env, &present(FOLDERS));
        let report = fix(
            &reg,
            &issues,
            &present(FOLDERS),
            dir.path(),
            SystemTime::now(),
        );
        let backup = load_backup(&report.backup.expect("backup")).expect("load");
        // Since then, another tool rewrote the PATH as plain text without the variable.
        reg.put(
            Hive::CurrentUser,
            View::Native,
            ENV_USER,
            PATH_NAME,
            Value::string(r"C:\Here\bin"),
        );
        restore(&reg, &backup, true);
        let (text, kind) = path_text(&reg, Hive::CurrentUser, ENV_USER);
        assert_eq!(text, r"C:\Here\bin;%USERPROFILE%\bin;C:\Gone");
        assert_eq!(kind, REG_EXPAND_SZ);
        // Without a variable to put back, the type stays as it is now.
        reg.put(
            Hive::CurrentUser,
            View::Native,
            ENV_USER,
            PATH_NAME,
            Value::string(r"C:\Here\bin;%USERPROFILE%\bin"),
        );
        restore(&reg, &backup, true);
        assert_eq!(
            path_text(&reg, Hive::CurrentUser, ENV_USER).1,
            crate::registry::REG_SZ
        );
    }

    #[test]
    fn the_put_back_note_never_writes_through_a_link() {
        // A hard link needs no special rights and shares the file's contents, as a file link
        // (Developer Mode) points at them: writing through either changes the other file.
        let dir = TempDir::new();
        let backup = dir.path().join("registry-1.json");
        let target = dir.path().join("precious.txt");
        fs::write(&target, "keep me").expect("write");
        fs::hard_link(&target, restored_note(&backup)).expect("link");
        mark_restored(&backup, UNIX_EPOCH + Duration::from_secs(5)).expect("noted");
        assert_eq!(fs::read_to_string(&target).expect("read"), "keep me");
        assert_eq!(restored_at(&backup), Some(5));

        // A folder with the note's name is left whole.
        let other = dir.path().join("registry-2.json");
        dir.write("registry-2.restored/kept.txt", 3);
        assert!(mark_restored(&other, UNIX_EPOCH).is_err());
        assert!(dir.path().join("registry-2.restored/kept.txt").exists());
    }
}
