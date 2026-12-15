//! Uninstalling: the programs Windows lists as installed, the command each one's own
//! uninstaller uses, and a way to find what a program left behind.
//!
//! FusionPC never removes a program itself. It starts the uninstaller the program registered
//! (the same command Settings runs) and, afterwards, can list leftover folders for the person to
//! review; those go to the Recycle Bin, never straight to deletion.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::regclean::{Issue, Kind};
use crate::registry::{Hive, Registry, View, expanded_string};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
/// Marks a usage entry that is a shortcut's name rather than a program path.
const SHORTCUT_PREFIX: &str = "shortcut:";
/// Marks a usage entry that is an app id (what a pinned icon or Start launches by), like `MSEdge`,
/// `Brave.ABC123…` or a Windows app's `Family_PublisherId!App`.
const APP_ID_PREFIX: &str = "app:";
const USER_ASSIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist";
/// Marks a usage entry from Windows' Prefetch folder: an exe's name as Prefetch writes it (upper
/// case, at most [`PREFETCH_NAME`] characters), not a path.
const PREFETCH_PREFIX: &str = "prefetch:";
/// The most characters of an exe's name Prefetch keeps in its file names.
const PREFETCH_NAME: usize = 29;
/// This person's Explorer settings, among them whether Windows records the apps they open.
const EXPLORER_ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
/// Windows' own record of every program each person ran, command-line ones too (Background
/// Activity Moderator). Only administrators can read it.
const BAM: [&str; 2] = [
    r"SYSTEM\CurrentControlSet\Services\bam\State\UserSettings",
    r"SYSTEM\CurrentControlSet\Services\bam\UserSettings",
];
const PROFILE_LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Program {
    /// The registry key name (often a GUID or the program's short name).
    pub key: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    /// As the program records it, usually `YYYYMMDD`.
    pub installed: String,
    /// What the program says it uses, in bytes. Often missing or rough.
    pub size: Option<u64>,
    pub location: Option<PathBuf>,
    /// The command that uninstalls it, with prompts.
    pub uninstall: Option<String>,
    /// The command for a quieter uninstall, if the program has one.
    pub quiet_uninstall: Option<String>,
    /// Installed for this user only.
    pub per_user: bool,
    /// When Windows last saw one of its programs started from Explorer, the Start menu or Run, in
    /// seconds since 1970. `None` means no record, not "never used": programs started in other ways
    /// (a command line, a scheduled task) are not in Windows' record.
    pub last_used: Option<u64>,
}

/// Installed programs, sorted by name. Updates, hidden system components and entries without a
/// name or an uninstall command are left out.
pub fn list(reg: &dyn Registry, env: &dyn Fn(&str) -> Option<String>) -> Vec<Program> {
    let mut programs: Vec<Program> = Vec::new();
    for (hive, view) in [
        (Hive::LocalMachine, View::Native),
        (Hive::LocalMachine, View::Wow32),
        (Hive::CurrentUser, View::Native),
    ] {
        for key in reg.subkeys(hive, view, UNINSTALL).unwrap_or_default() {
            let path = format!("{UNINSTALL}\\{key}");
            let values = reg.values(hive, view, &path).unwrap_or_default();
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
            let Some(name) = text("DisplayName") else {
                continue;
            };
            if number("SystemComponent") == Some(1)
                || text("ParentKeyName").is_some()
                || text("ReleaseType").is_some()
            {
                continue;
            }
            let uninstall = text("UninstallString");
            let quiet = text("QuietUninstallString");
            if uninstall.is_none() && quiet.is_none() {
                continue;
            }
            let location = text("InstallLocation").map(PathBuf::from);
            // A program that records no date (Norton 360 does not) gets the day its install folder
            // was made, so it sorts with the rest instead of last.
            let installed = text("InstallDate")
                .or_else(|| location.as_deref().and_then(folder_created))
                .or_else(|| {
                    uninstall
                        .as_deref()
                        .or(quiet.as_deref())
                        .and_then(command_folder_created)
                })
                .unwrap_or_default();
            let program = Program {
                key,
                name,
                publisher: text("Publisher").unwrap_or_default(),
                version: text("DisplayVersion").unwrap_or_default(),
                installed,
                size: number("EstimatedSize").map(|kb| u64::from(kb) * 1024),
                location,
                uninstall,
                quiet_uninstall: quiet,
                per_user: hive == Hive::CurrentUser,
                last_used: None,
            };
            // The same program often appears in both the 64-bit and 32-bit views.
            if !programs
                .iter()
                .any(|p| p.name == program.name && p.version == program.version)
            {
                programs.push(program);
            }
        }
    }
    programs.sort_by_key(|p| p.name.to_lowercase());
    programs
}

/// The day the folder of the program a command runs was created, for a program that records
/// neither a date nor a folder (Avira's helper entries). A program in Windows' own folders is
/// not the program's own place, so it gives nothing (`MsiExec.exe`, `rundll32.exe`).
fn command_folder_created(command: &str) -> Option<String> {
    let (program, _) = split_command_line(command)?;
    let folder = Path::new(&program).parent()?;
    if std::env::var_os("SystemRoot").is_some_and(|root| folder.starts_with(root)) {
        return None;
    }
    folder_created(folder)
}

/// The day a folder was created, as `YYYY-MM-DD`; `None` when it is not there.
fn folder_created(folder: &Path) -> Option<String> {
    let created = fs::metadata(folder).ok()?.created().ok()?;
    Some(crate::dates::Date::local(created).to_string())
}

/// The file a `DisplayIcon` value points at: `"C:\App\app.exe",0`, `C:\App\app.exe,-101` or just
/// `C:\App\app.ico`. The icon number after the comma is dropped, because Windows is asked for the
/// file's own icon.
fn icon_file(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    let path = match value.strip_prefix('"') {
        Some(rest) => rest.split_once('"')?.0,
        None => match value.rsplit_once(',') {
            Some((path, number)) if number.trim().parse::<i32>().is_ok() => path,
            _ => value,
        },
    };
    let path = path.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Where each program keeps its own icon, by the registry key name, from its `DisplayIcon` value.
/// Programs that did not register one are left out.
pub fn display_icons(
    reg: &dyn Registry,
    env: &dyn Fn(&str) -> Option<String>,
) -> Vec<(String, PathBuf)> {
    let mut icons: Vec<(String, PathBuf)> = Vec::new();
    for (hive, view) in [
        (Hive::LocalMachine, View::Native),
        (Hive::LocalMachine, View::Wow32),
        (Hive::CurrentUser, View::Native),
    ] {
        for key in reg.subkeys(hive, view, UNINSTALL).unwrap_or_default() {
            let path = format!("{UNINSTALL}\\{key}");
            let icon = reg
                .get(hive, view, &path, "DisplayIcon")
                .ok()
                .flatten()
                .and_then(|value| expanded_string(&value, env))
                .and_then(|text| icon_file(&text));
            if let Some(icon) = icon
                && !icons.iter().any(|(k, _)| *k == key)
            {
                icons.push((key, icon));
            }
        }
    }
    icons
}

/// Splits a registered command line into the program and its arguments. A quoted program path
/// ends at the closing quote; an unquoted one ends at the first `.exe` (so paths with spaces
/// still work). `MsiExec.exe /X{GUID}` and `"C:\Program Files\App\unins000.exe" /SILENT` are the
/// usual shapes.
pub fn split_command_line(command: &str) -> Option<(String, String)> {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        let (program, tail) = rest.split_once('"')?;
        return (!program.is_empty()).then(|| (program.to_string(), tail.trim().to_string()));
    }
    let lower = command.to_lowercase();
    let end = lower.find(".exe").map(|i| i + 4)?;
    let (program, tail) = command.split_at(end);
    // `.exe` must end the program name, not start a longer one like `.exe2`.
    if tail.chars().next().is_some_and(|c| !c.is_whitespace()) {
        return None;
    }
    Some((program.to_string(), tail.trim().to_string()))
}

/// The command to run for `program`. `quiet` prefers the program's quiet uninstall when it has one.
/// Puts the start of a program's own uninstaller in the audit log, so Activity shows it.
pub fn record_start(program: &Program, file: &str, arguments: &str, result: &Result<(), String>) {
    crate::audit::record(
        crate::audit::Kind::Program,
        "uninstall",
        format!("{} {}", program.name, program.version).trim(),
        None,
        Some(format!("{file} {arguments}").trim().to_string()),
        result.clone(),
    );
}

pub fn command_for(program: &Program, quiet: bool) -> Option<(String, String)> {
    let chosen = if quiet {
        program
            .quiet_uninstall
            .as_ref()
            .or(program.uninstall.as_ref())
    } else {
        program.uninstall.as_ref()
    }?;
    split_command_line(&msi_remove(chosen))
}

/// The WinGet package id of a program that WinGet installed itself and registered as
/// `winget uninstall --product-code <id>_<source>` (portable programs such as AdwCleaner), or
/// `winget uninstall --id <id>`. There is no uninstaller file to start for these; WinGet is asked
/// to remove the package instead. `None` for every other program, and for an id WinGet could
/// not be asked about safely.
pub fn winget_package_id(program: &Program) -> Option<String> {
    let command = program.uninstall.as_deref()?.trim();
    let mut words = command.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("winget")
        || !words.next()?.eq_ignore_ascii_case("uninstall")
    {
        return None;
    }
    let mut id = None;
    while let Some(word) = words.next() {
        match word.to_ascii_lowercase().as_str() {
            "--product-code" => {
                let code = words.next()?;
                // `<package id>_<source id>`; WinGet's own source is `Microsoft.Winget.Source_8wekyb3d8bbwe`.
                id = Some(code.split_once("_Microsoft.Winget.Source_")?.0.to_string());
            }
            "--id" => id = Some(words.next()?.to_string()),
            _ => {}
        }
    }
    id.filter(|id| crate::updater::valid_id(id))
}

/// Many MSI packages register `MsiExec /I{code}`, which only opens the Change, Repair or Remove
/// dialog. Windows' own program list turns that into `/X`, which is a real uninstall.
fn msi_remove(command: &str) -> String {
    let lower = command.to_lowercase();
    if lower.contains("msiexec")
        && let Some(at) = lower.find("/i{")
    {
        return format!("{}/X{}", &command[..at], &command[at + 2..]);
    }
    command.to_string()
}

// ----- when a program was last used -----

/// One program Windows has seen the person start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub path: String,
    /// Seconds since 1970.
    pub last_run: u64,
    pub runs: u32,
}

fn rot13(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'a'..='z' => char::from((c as u8 - b'a' + 13) % 26 + b'a'),
            'A'..='Z' => char::from((c as u8 - b'A' + 13) % 26 + b'A'),
            other => other,
        })
        .collect()
}

/// The folder a UserAssist `{GUID}` prefix stands for.
fn known_folder(guid: &str, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let guid = guid.trim_matches(['{', '}']).to_lowercase();
    let windows = || env("SystemRoot");
    match guid.as_str() {
        "7c5a40ef-a0fb-4bfc-874a-c0f2e0b9fa8e" => env("ProgramFiles(x86)"),
        "905e63b6-c1bf-494e-b29c-65b732d3d21a" => {
            env("ProgramW6432").or_else(|| env("ProgramFiles"))
        }
        "f38bf404-1d43-42f2-9305-67de0b28fc23" => windows(),
        "1ac14e77-02e7-4e5d-b744-2eb1ae5198b7" => windows().map(|w| format!(r"{w}\System32")),
        "d65231b0-b2f1-4857-a4ce-a8e7c6ea7d27" => windows().map(|w| format!(r"{w}\SysWOW64")),
        "f1b32785-6fba-4fcf-9d55-7b8e7f157091" => env("LOCALAPPDATA"),
        "3eb685db-65f9-4cf6-a03a-e3ef65729f3d" => env("APPDATA"),
        "5e6c858f-0e22-4760-9afe-ea3317b67173" => env("USERPROFILE"),
        _ => None,
    }
}

/// Seconds since 1970 from a Windows FILETIME (100 ns ticks since 1601), or `None` for zero or
/// a time before 1970.
fn filetime_seconds(ticks: u64) -> Option<u64> {
    (ticks / 10_000_000)
        .checked_sub(11_644_473_600)
        .filter(|s| *s > 0)
}

/// What Windows' own UserAssist record says about programs the person started: where, when last
/// and how many times. Read-only, per user, no administrator rights.
pub fn usage(reg: &dyn Registry, env: &dyn Fn(&str) -> Option<String>) -> Vec<Usage> {
    let mut found: Vec<Usage> = Vec::new();
    for group in reg
        .subkeys(Hive::CurrentUser, View::Native, USER_ASSIST)
        .unwrap_or_default()
    {
        let key = format!("{USER_ASSIST}\\{group}\\Count");
        for (name, value) in reg
            .values(Hive::CurrentUser, View::Native, &key)
            .unwrap_or_default()
        {
            let data = &value.data;
            if data.len() < 68 {
                continue;
            }
            let runs = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
            let mut ticks = [0u8; 8];
            ticks.copy_from_slice(&data[60..68]);
            let Some(last_run) = filetime_seconds(u64::from_le_bytes(ticks)) else {
                continue;
            };
            let mut path = rot13(&name);
            // A shortcut (Start menu, taskbar) has no program path; it is matched by its name.
            if path.to_lowercase().ends_with(".lnk") {
                let file = path.rsplit('\\').next().unwrap_or(&path);
                let stem = file[..file.len() - 4].trim();
                if stem.is_empty() {
                    continue;
                }
                path = format!("{SHORTCUT_PREFIX}{stem}");
            } else if let Some(rest) = path.strip_prefix('{')
                && let Some((guid, tail)) = rest.split_once('}')
            {
                let Some(folder) = known_folder(guid, env) else {
                    continue;
                };
                path = format!(
                    "{}\\{}",
                    folder.trim_end_matches('\\'),
                    tail.trim_start_matches('\\')
                );
            }
            let bytes = path.as_bytes();
            let absolute = bytes.len() > 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\';
            if !absolute && !path.starts_with(SHORTCUT_PREFIX) {
                // An app id (no path at all); Windows' own counters (UEME_…) are not programs.
                if path.contains('\\') || path.starts_with("UEME_") || path.trim().is_empty() {
                    continue;
                }
                path = format!("{APP_ID_PREFIX}{path}");
            }
            match found
                .iter_mut()
                .find(|u| u.path.eq_ignore_ascii_case(&path))
            {
                Some(existing) => {
                    existing.runs = existing.runs.saturating_add(runs);
                    existing.last_run = existing.last_run.max(last_run);
                }
                None => found.push(Usage {
                    path,
                    last_run,
                    runs,
                }),
            }
        }
    }
    if let Some(root) = env("SystemRoot") {
        found.extend(prefetch_usage(&Path::new(&root).join("Prefetch")));
    }
    for entry in bam_usage(reg, env) {
        match found
            .iter_mut()
            .find(|u| u.path.eq_ignore_ascii_case(&entry.path))
        {
            Some(existing) => existing.last_run = existing.last_run.max(entry.last_run),
            None => found.push(entry),
        }
    }
    found
}

/// The security id of the person `USERPROFILE` belongs to, from Windows' list of profiles.
fn current_sid(reg: &dyn Registry, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let profile = env("USERPROFILE")?;
    reg.subkeys(Hive::LocalMachine, View::Native, PROFILE_LIST)
        .ok()?
        .into_iter()
        .find(|sid| {
            reg.get(
                Hive::LocalMachine,
                View::Native,
                &format!(r"{PROFILE_LIST}\{sid}"),
                "ProfileImagePath",
            )
            .ok()
            .flatten()
            .and_then(|value| value.as_string())
            .is_some_and(|path| path.eq_ignore_ascii_case(&profile))
        })
}

/// When this person last ran each program, from Windows' Background Activity Moderator, which
/// sees programs started from a terminal too. Only an administrator can read it; for anyone else
/// this is empty. Its paths name the disk (`\Device\HarddiskVolume3\…`), which is taken to be the
/// system drive; a Windows app is named by its package family (`Microsoft.ScreenSketch_8wekyb3d8bbwe`)
/// and counts as that app's id. Read-only.
fn bam_usage(reg: &dyn Registry, env: &dyn Fn(&str) -> Option<String>) -> Vec<Usage> {
    let Some(sid) = current_sid(reg, env) else {
        return Vec::new();
    };
    let drive = env("SystemDrive").unwrap_or_else(|| "C:".to_string());
    let mut found = Vec::new();
    for base in BAM {
        for (name, value) in reg
            .values(Hive::LocalMachine, View::Native, &format!(r"{base}\{sid}"))
            .unwrap_or_default()
        {
            let path = if let Some(rest) = name.strip_prefix(r"\Device\HarddiskVolume") {
                let Some(tail) = rest.find('\\').map(|i| &rest[i..]) else {
                    continue;
                };
                format!("{drive}{tail}")
            } else if !name.contains('\\') && name.contains('_') {
                format!("{APP_ID_PREFIX}{name}!")
            } else {
                continue;
            };
            let Some(ticks) = value.data.get(..8) else {
                continue;
            };
            let ticks = u64::from_le_bytes(ticks.try_into().unwrap_or([0; 8]));
            if let Some(last_run) = filetime_seconds(ticks) {
                found.push(Usage {
                    path,
                    last_run,
                    runs: 1,
                });
            }
        }
    }
    found
}

/// When each exe last started, from Windows' Prefetch folder (`NAME.EXE-1A2B3C4D.pf`, written
/// each time the exe starts, kept for many programs and for months). Unlike UserAssist it does not
/// stop when "Do not track the apps you open" is on. Only an administrator can read the folder;
/// for anyone else this is empty. Read-only.
pub fn prefetch_usage(folder: &Path) -> Vec<Usage> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<Usage> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_uppercase();
        let Some(stem) = name.strip_suffix(".PF") else {
            continue;
        };
        let Some((exe, _hash)) = stem.rsplit_once('-') else {
            continue;
        };
        let Some(last_run) = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
        else {
            continue;
        };
        let path = format!("{PREFETCH_PREFIX}{exe}");
        match found.iter_mut().find(|u| u.path == path) {
            Some(existing) => existing.last_run = existing.last_run.max(last_run),
            None => found.push(Usage {
                path,
                last_run,
                runs: 1,
            }),
        }
    }
    found
}

/// The names many programs give an exe (their setup, updater, uninstaller, crash reporter):
/// another program's run of one says nothing about this one.
fn generic_exe(name: &str) -> bool {
    const GENERIC: [&str; 6] = ["UNINS", "SETUP", "UPDATE", "INSTALL", "CRASH", "ELEVATE"];
    GENERIC.iter().any(|g| name.starts_with(g))
}

/// The exe names in `folder` and two levels of folders under it, as Prefetch writes them, without
/// the generic ones. Links are not followed, and a huge folder is looked at only in part.
fn exe_names(folder: &Path) -> HashSet<String> {
    const MOST: usize = 5_000;
    let mut names = HashSet::new();
    let mut folders = vec![(folder.to_path_buf(), 0)];
    let mut looked = 0usize;
    while let Some((dir, depth)) = folders.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            looked += 1;
            if looked > MOST {
                return names;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < 2 {
                    folders.push((entry.path(), depth + 1));
                }
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_uppercase();
            if kind.is_file() && name.ends_with(".EXE") && !generic_exe(&name) {
                names.insert(name.chars().take(PREFETCH_NAME).collect());
            }
        }
    }
    names
}

/// Whether Windows keeps no record of the apps this person opens (`Start_TrackProgs` is 0, as the
/// Privacy optimization "Do not track the apps you open" sets): Last used then has only what an
/// administrator can read.
pub fn launch_tracking_off(reg: &dyn Registry) -> bool {
    reg.get(
        Hive::CurrentUser,
        View::Native,
        EXPLORER_ADVANCED,
        "Start_TrackProgs",
    )
    .ok()
    .flatten()
    .and_then(|value| value.as_dword())
        == Some(0)
}

/// Letters and digits only, in lower case, so "Visual Studio Code" and "VisualStudioCode" compare.
fn plain(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_lowercase()
}

/// The names an app id can stand for: `Brave.MUM4…` (a name, then a random code) is Brave,
/// `Microsoft.VisualStudioCode` is its whole self, and the few ids that name a program
/// differently are listed. A Windows app's id (`Family_Publisher!App`) is for apps, not programs.
fn app_id_names(id: &str) -> Vec<String> {
    let id = id.split('!').next().unwrap_or(id);
    if id.contains('_') {
        return Vec::new();
    }
    // Ids that say nothing of the program's name, and what they are.
    const ALIASES: [(&str, &str); 2] = [("MSEdge", "Microsoft Edge"), ("Chrome", "Google Chrome")];
    let mut names: Vec<String> = ALIASES
        .iter()
        .filter(|(alias, _)| alias.eq_ignore_ascii_case(id))
        .map(|(_, name)| plain(name))
        .collect();
    match id.split_once('.') {
        Some((first, code))
            if code.len() >= 16
                && code
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) =>
        {
            names.push(plain(first));
        }
        _ => names.push(plain(id)),
    }
    names.retain(|n| n.len() >= 4);
    names
}

/// When a Windows app was last started, from its app id (`Family_PublisherId!App`), by the app's
/// full package name (`Name_Version_Arch_Resource_PublisherId`), and from Prefetch by the exes in
/// its package `folder`.
pub fn package_last_used(full_name: &str, folder: Option<&Path>, usage: &[Usage]) -> Option<u64> {
    let parts: Vec<&str> = full_name.split('_').collect();
    let (name, publisher) = (parts.first()?, parts.last()?);
    let family = format!("{APP_ID_PREFIX}{name}_{publisher}!").to_lowercase();
    let by_id = usage
        .iter()
        .filter(|u| u.path.to_lowercase().starts_with(&family))
        .map(|u| u.last_run)
        .max();
    let prefetched: Vec<(&str, u64)> = usage
        .iter()
        .filter_map(|u| Some((u.path.strip_prefix(PREFETCH_PREFIX)?, u.last_run)))
        .collect();
    let by_prefetch = folder
        .filter(|_| !prefetched.is_empty())
        .and_then(|folder| {
            let names = exe_names(folder);
            prefetched
                .iter()
                .filter(|(exe, _)| names.contains(*exe))
                .map(|(_, last_run)| *last_run)
                .max()
        });
    by_id.max(by_prefetch)
}

fn inside(path: &str, folder: &str) -> bool {
    let folder = folder.trim().trim_end_matches('\\').to_lowercase();
    let path = path.to_lowercase();
    !folder.is_empty() && path.starts_with(&folder) && path[folder.len()..].starts_with('\\')
}

/// Fills in `last_used` from what Windows has seen started inside each program's folder (its
/// install location, or the folder of its uninstaller when that is not recorded), by its
/// shortcut's name, by its app id, and from Prefetch by the names of the exes in its folder.
pub fn annotate_last_used(programs: &mut [Program], usage: &[Usage]) {
    let prefetched: Vec<(&str, u64)> = usage
        .iter()
        .filter_map(|u| Some((u.path.strip_prefix(PREFETCH_PREFIX)?, u.last_run)))
        .collect();
    for program in programs {
        let by_name = usage
            .iter()
            .filter(|u| {
                u.path
                    .strip_prefix(SHORTCUT_PREFIX)
                    .is_some_and(|stem| program.name.eq_ignore_ascii_case(stem))
            })
            .map(|u| u.last_run)
            .max();
        let folder = program
            .location
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| {
                let (file, _) = command_for(program, false)?;
                Path::new(&file)
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
            });
        // A folder like C:\ or C:\Program Files holds many programs; it says nothing about one.
        let usable = folder
            .as_deref()
            .is_some_and(|f| f.trim_end_matches('\\').matches('\\').count() >= 2);
        let folder = folder.filter(|_| usable);
        let by_folder = folder.as_deref().and_then(|folder| {
            usage
                .iter()
                .filter(|u| inside(&u.path, folder))
                .map(|u| u.last_run)
                .max()
        });
        let by_prefetch = folder
            .as_deref()
            .filter(|_| !prefetched.is_empty())
            .and_then(|folder| {
                let names = exe_names(Path::new(folder));
                prefetched
                    .iter()
                    .filter(|(exe, _)| names.contains(*exe))
                    .map(|(_, last_run)| *last_run)
                    .max()
            });
        // What a pinned icon or Start started by its app id, matched by the program's name.
        let name = plain(&program.name);
        let by_app_id = usage
            .iter()
            .filter(|u| {
                u.path.strip_prefix(APP_ID_PREFIX).is_some_and(|id| {
                    app_id_names(id)
                        .iter()
                        .any(|candidate| name.starts_with(candidate.as_str()))
                })
            })
            .map(|u| u.last_run)
            .max();
        program.last_used = by_folder.max(by_name).max(by_app_id).max(by_prefetch);
    }
}

// ----- the uninstall log -----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Seconds since 1970.
    pub when: u64,
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub quiet: bool,
}

const MOST_LOG_LINES: usize = 500;

pub fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(base)
            .join("FusionPC")
            .join("uninstall-log.jsonl"),
    )
}

/// Notes that an uninstaller was started (not that it finished: Windows does not tell us).
pub fn log_append(path: &Path, entry: &LogEntry) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let line = serde_json::to_string(entry).map_err(io::Error::other)?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{line}")?;
    drop(file);
    // Keep the file short.
    let text = fs::read_to_string(path)?;
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > MOST_LOG_LINES {
        let keep = lines[lines.len() - MOST_LOG_LINES..].join("\n");
        fs::write(path, format!("{keep}\n"))?;
    }
    Ok(())
}

/// The log, newest first. Lines that cannot be read are skipped.
pub fn log_load(path: &Path) -> Vec<LogEntry> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut entries: Vec<LogEntry> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    entries.reverse();
    entries
}

// ----- registry keys a program left -----

/// Whether any installed program has this display name.
pub fn is_installed(reg: &dyn Registry, name: &str) -> bool {
    [
        (Hive::LocalMachine, View::Native),
        (Hive::LocalMachine, View::Wow32),
        (Hive::CurrentUser, View::Native),
    ]
    .into_iter()
    .any(|(hive, view)| {
        reg.subkeys(hive, view, UNINSTALL)
            .unwrap_or_default()
            .iter()
            .any(|key| {
                reg.get(hive, view, &format!("{UNINSTALL}\\{key}"), "DisplayName")
                    .ok()
                    .flatten()
                    .and_then(|v| v.as_string())
                    .is_some_and(|n| n.trim().eq_ignore_ascii_case(name))
            })
    })
}

/// Names that are never offered as a program's leftover settings: Windows' own places and the
/// shared groups other programs keep their settings under.
pub fn is_shared_settings_name(name: &str) -> bool {
    matches!(
        name.trim().to_lowercase().as_str(),
        "microsoft"
            | "windows"
            | "classes"
            | "policies"
            | "wow6432node"
            | "clients"
            | "registeredapplications"
            | "google"
            | "mozilla"
            | "adobe"
            | "apple"
            | "intel"
            | "nvidia"
            | "amd"
            | "oracle"
            | "javasoft"
            | "python"
            | "setup"
            | "odbc"
            | "partner"
            | "volatile environment"
    )
}

/// Settings keys the program may have left in the registry: `Software\<name>` and
/// `Software\<publisher>\<name>`, for the current user and the machine, named exactly like the
/// program and holding something. Nothing is offered while the program is installed, for short
/// names, for the shared groups other programs use, or for a name another installed program in
/// `installed` still goes by. The person reviews them, and removing them
/// goes through the Registry cleaner's backup.
pub fn registry_leftovers(
    reg: &dyn Registry,
    program: &Program,
    still_installed: bool,
    installed: &[Program],
) -> Vec<Issue> {
    if still_installed {
        return Vec::new();
    }
    let publisher = program.publisher.trim();
    let mut found = Vec::new();
    for name in own_variants(program, installed) {
        if is_installed(reg, &name) {
            continue;
        }
        for (hive, view, root) in [
            (Hive::CurrentUser, View::Native, "Software"),
            (Hive::LocalMachine, View::Native, "SOFTWARE"),
            (Hive::LocalMachine, View::Wow32, "SOFTWARE"),
        ] {
            let mut candidates = vec![format!("{root}\\{name}")];
            if !publisher.is_empty()
                && !publisher.contains(['\\', '/'])
                && !is_shared_settings_name(publisher)
            {
                candidates.push(format!("{root}\\{publisher}\\{name}"));
            }
            for key in candidates {
                let holds_something = reg.values(hive, view, &key).is_ok_and(|v| !v.is_empty())
                    || reg.subkeys(hive, view, &key).is_ok_and(|s| !s.is_empty());
                if holds_something
                    && !found
                        .iter()
                        .any(|f: &Issue| f.hive == hive && f.view == view && f.key == key)
                {
                    found.push(Issue {
                        kind: Kind::LeftoverKey,
                        hive,
                        view,
                        key,
                        name: None,
                        missing: name.clone(),
                    });
                }
            }
        }
    }
    if let Some(vendor) = vendor_name(program)
        && !vendor_has_programs(reg, &vendor)
    {
        for (hive, view, root) in [
            (Hive::CurrentUser, View::Native, "Software"),
            (Hive::LocalMachine, View::Native, "SOFTWARE"),
            (Hive::LocalMachine, View::Wow32, "SOFTWARE"),
        ] {
            let key = format!("{root}\\{vendor}");
            let holds_something = reg.values(hive, view, &key).is_ok_and(|v| !v.is_empty())
                || reg.subkeys(hive, view, &key).is_ok_and(|s| !s.is_empty());
            if holds_something
                && !found
                    .iter()
                    .any(|f: &Issue| f.hive == hive && f.view == view && f.key == key)
            {
                found.push(Issue {
                    kind: Kind::LeftoverKey,
                    hive,
                    view,
                    key,
                    name: None,
                    missing: vendor.clone(),
                });
            }
        }
    }
    found
}

/// The first word of a publisher's name without punctuation ("ESET" for "ESET, spol. s r.o."),
/// when the program's own name starts with it too: the short name a vendor keeps all its settings
/// under. `None` for short or shared names, or when the name does not start with it.
fn vendor_name(program: &Program) -> Option<String> {
    let vendor = first_word(&program.publisher)?;
    let same = first_word(&program.name)?.eq_ignore_ascii_case(&vendor);
    (same && vendor.chars().count() >= 4 && !is_shared_settings_name(&vendor)).then_some(vendor)
}

fn first_word(text: &str) -> Option<String> {
    let word = text
        .split_whitespace()
        .next()?
        .trim_matches(|c: char| !c.is_alphanumeric());
    (!word.is_empty() && !word.contains(['\\', '/'])).then(|| word.to_string())
}

/// Whether an installed program is by this vendor (its publisher starts with the word) or is named
/// like it: then the vendor's settings key still belongs to something.
fn vendor_has_programs(reg: &dyn Registry, vendor: &str) -> bool {
    [
        (Hive::LocalMachine, View::Native),
        (Hive::LocalMachine, View::Wow32),
        (Hive::CurrentUser, View::Native),
    ]
    .into_iter()
    .any(|(hive, view)| {
        reg.subkeys(hive, view, UNINSTALL)
            .unwrap_or_default()
            .iter()
            .any(|key| {
                let read = |value: &str| {
                    reg.get(hive, view, &format!("{UNINSTALL}\\{key}"), value)
                        .ok()
                        .flatten()
                        .and_then(|v| v.as_string())
                        .and_then(|s| first_word(&s))
                        .is_some_and(|w| w.eq_ignore_ascii_case(vendor))
                };
                read("Publisher") || read("DisplayName")
            })
    })
}

/// Whether `path` (a file a registry entry points to) belongs to `program`: it is inside the folder
/// the program was installed to, or in a folder named like it.
pub fn points_into(program: &Program, path: &str) -> bool {
    let lower = path.to_lowercase().replace('/', "\\");
    if let Some(location) = &program.location {
        let folder = location.to_string_lossy().to_lowercase();
        let folder = folder.trim_end_matches('\\');
        if folder.chars().count() > 3
            && lower.starts_with(folder)
            && lower[folder.len()..].starts_with('\\')
        {
            return true;
        }
    }
    let names: Vec<String> = name_variants(&program.name)
        .iter()
        .map(|name| name.to_lowercase())
        .collect();
    lower
        .split('\\')
        .any(|part| names.iter().any(|n| n == part))
}

/// The names a program's folders and settings may go by. The display name is often longer than
/// the name it keeps its data under: "Notepad++ (x64)" keeps `Notepad++`, "7-Zip 26.04 (x64
/// edition)" keeps `7-Zip`. So the name as shown, without any parenthesis, and without the version
/// after it, in that order. Names that are too short or that other programs share are left out.
pub fn name_variants(name: &str) -> Vec<String> {
    let mut plain = String::new();
    let mut depth = 0_u32;
    for c in name.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    let mut words: Vec<&str> = plain.split_whitespace().collect();
    let without_parentheses = words.join(" ");
    while words.len() > 1
        && words.last().is_some_and(|w| {
            let digits = w.strip_prefix(['v', 'V']).unwrap_or(w);
            digits.starts_with(|c: char| c.is_ascii_digit())
        })
    {
        words.pop();
    }
    let mut variants: Vec<String> = Vec::new();
    for candidate in [
        name.trim().to_string(),
        without_parentheses,
        words.join(" "),
    ] {
        if candidate.chars().count() >= 4
            && !candidate.contains(['\\', '/'])
            && !is_shared_settings_name(&candidate)
            && !variants.contains(&candidate)
        {
            variants.push(candidate);
        }
    }
    variants
}

/// The names `program` goes by ([`name_variants`]) that no other installed program goes by too:
/// "Zed Editor 1.2" and "Zed Editor 1.3" both go by "Zed Editor", and while 1.3 is installed that
/// folder and settings key are its own. `installed` may list `program` itself (same key).
fn own_variants(program: &Program, installed: &[Program]) -> Vec<String> {
    let others: Vec<String> = installed
        .iter()
        .filter(|other| program.key.is_empty() || other.key != program.key)
        .flat_map(|other| name_variants(&other.name))
        .map(|name| name.to_lowercase())
        .collect();
    name_variants(&program.name)
        .into_iter()
        .filter(|name| !others.contains(&name.to_lowercase()))
        .collect()
}

/// Why a leftover was offered, which decides whether the review starts with it selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Named exactly like the program (as shown, or without its parenthesis), in the usual
    /// per-program places.
    FullName,
    /// A shortcut named like the program, in the Start menu or on a desktop.
    Shortcut,
    /// The folder the program's uninstall entry recorded as where it was installed.
    Location,
    /// Named like the program without its version ("Zed Editor" for "Zed Editor 1.2").
    ShortName,
    /// A folder named like the program at the top of the system drive (`C:\AdwCleaner`), where
    /// a person's own `C:\Games` or `C:\Steam` may be too.
    TopOfDrive,
    /// The vendor's own folder (`Avast Software`).
    Vendor,
}

impl Why {
    /// Whether the person should look before it goes: the review starts with it cleared.
    pub fn check_first(self) -> bool {
        !matches!(self, Why::FullName | Why::Shortcut)
    }
}

/// Folders that look like what `program` left behind, for the person to review, with why each was
/// found. Only existing folders are listed: folders named like the program in the usual
/// per-program places, the recorded install location, and shortcuts. Nothing is listed while the
/// program is still installed, and no name another program in `installed` still goes by.
pub fn leftovers(
    program: &Program,
    still_installed: bool,
    installed: &[Program],
    env: &dyn Fn(&str) -> Option<String>,
) -> Vec<(PathBuf, Why)> {
    let names = own_variants(program, installed);
    if still_installed || names.is_empty() {
        return Vec::new();
    }
    let full: Vec<&String> = names
        .iter()
        .filter(|name| full_names(&program.name).contains(name))
        .collect();
    let mut roots: Vec<PathBuf> = PROGRAM_ROOTS
        .iter()
        .filter_map(|v| env(v).map(PathBuf::from))
        .collect();
    // Where the Start menu keeps its folders, and where shortcuts are put on the desktop.
    let start_menu = r"Microsoft\Windows\Start Menu\Programs";
    let menus: Vec<PathBuf> = ["APPDATA", "ProgramData"]
        .iter()
        .filter_map(|v| env(v).map(|base| PathBuf::from(base).join(start_menu)))
        .collect();
    let desktops: Vec<PathBuf> = [("USERPROFILE", "Desktop"), ("PUBLIC", "Desktop")]
        .iter()
        .filter_map(|(v, folder)| env(v).map(|base| PathBuf::from(base).join(folder)))
        .collect();
    roots.extend(menus.iter().cloned());

    let mut found: Vec<(PathBuf, Why)> = Vec::new();
    let mut consider = |path: PathBuf, why: Why| {
        if path.is_dir()
            && !roots.iter().any(|r| same(r, &path))
            && path.components().count() >= 3
            && !found.iter().any(|(f, _)| same(f, &path))
        {
            found.push((path, why));
        }
    };
    for root in &roots {
        for name in &names {
            let why = if full.contains(&name) {
                Why::FullName
            } else {
                Why::ShortName
            };
            consider(root.join(name), why);
            if !program.publisher.is_empty() {
                consider(root.join(&program.publisher).join(name), why);
            }
        }
    }
    if let Some(location) = &program.location
        && location_is_a_program_folder(location, env)
    {
        consider(location.clone(), Why::Location);
    }
    // A few programs keep a folder named like themselves at the top of the system drive
    // (AdwCleaner's `C:\AdwCleaner`). Only an exact name match counts, never a folder Windows
    // itself uses.
    if let Some(drive) = env("SystemDrive") {
        const SYSTEM_FOLDERS: [&str; 10] = [
            "windows",
            "users",
            "program files",
            "program files (x86)",
            "programdata",
            "temp",
            "intel",
            "perflogs",
            "recovery",
            "documents and settings",
        ];
        for name in &names {
            if !SYSTEM_FOLDERS.contains(&name.to_lowercase().as_str()) {
                consider(
                    PathBuf::from(format!("{drive}\\")).join(name),
                    Why::TopOfDrive,
                );
            }
        }
    }
    // Shortcuts named like the program, in the Start menu and on the desktops.
    for dir in menus.iter().chain(&desktops) {
        for name in &names {
            let shortcut = dir.join(format!("{name}.lnk"));
            if shortcut.is_file() && !found.iter().any(|(f, _)| same(f, &shortcut)) {
                found.push((shortcut, Why::Shortcut));
            }
        }
    }
    found
}

/// Whether a recorded install location (whatever the installer wrote) can be a program's own
/// folder: strictly inside one of the usual places ([`PROGRAM_ROOTS`], or the per-user
/// `%LOCALAPPDATA%\Programs`), not in a folder other programs share there (`Common Files`,
/// `Microsoft`), and neither one of the person's own folders nor holding one.
fn location_is_a_program_folder(location: &Path, env: &dyn Fn(&str) -> Option<String>) -> bool {
    use crate::paths::components_for_compare as parts;
    const SHARED: [&str; 6] = [
        "common files",
        "windowsapps",
        "programs",
        "packages",
        "temp",
        "windows nt",
    ];
    let place = parts(&location.to_string_lossy());
    let mut roots: Vec<Vec<String>> = PROGRAM_ROOTS
        .iter()
        .filter_map(|v| env(v))
        .map(|root| parts(&root))
        .collect();
    if let Some(local) = env("LOCALAPPDATA") {
        roots.push(parts(&format!(r"{local}\Programs")));
    }
    // The deepest place it is inside, and the first folder below that place.
    let Some(first) = roots
        .iter()
        .filter(|root| !root.is_empty() && place.len() > root.len() && place.starts_with(root))
        .max_by_key(|root| root.len())
        .and_then(|root| place.get(root.len()))
    else {
        return false;
    };
    if SHARED.contains(&first.as_str()) || is_shared_settings_name(first) {
        return false;
    }
    let mut personal: Vec<Vec<String>> = fusionpc_win::system::personal_folders()
        .iter()
        .map(|folder| parts(&folder.to_string_lossy()))
        .collect();
    personal.extend(
        ["USERPROFILE", "APPDATA", "LOCALAPPDATA"]
            .iter()
            .filter_map(|v| env(v))
            .map(|folder| parts(&folder)),
    );
    !personal
        .iter()
        .any(|folder| !folder.is_empty() && folder.starts_with(&place))
}

/// The usual per-program places, as environment variables.
const PROGRAM_ROOTS: [&str; 5] = [
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramData",
    "APPDATA",
    "LOCALAPPDATA",
];

/// The program's name as shown and without its parenthesis: the [`name_variants`] that are not
/// only a shorter name.
fn full_names(name: &str) -> Vec<String> {
    let mut plain = String::new();
    let mut depth = 0_u32;
    for c in name.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    let without_parentheses = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    vec![name.trim().to_string(), without_parentheses]
}

/// The vendor's own folders (`Avast Software`, `Bitdefender`) a product leaves in the usual
/// per-program places, which no exact-name match finds. The vendor is the first word of the
/// program's name when the publisher starts with it too ("Avast One" by "AVAST Software"). Nothing
/// is listed while the program, or another installed program of that vendor, is still there, or for
/// the shared groups other programs use.
pub fn vendor_leftovers(
    program: &Program,
    installed: &[Program],
    env: &dyn Fn(&str) -> Option<String>,
) -> Vec<PathBuf> {
    let first = |text: &str| {
        text.split_whitespace()
            .next()
            .map(str::to_lowercase)
            .unwrap_or_default()
    };
    let vendor = first(&program.name);
    if vendor.chars().count() < 4
        || is_shared_settings_name(&vendor)
        || first(&program.publisher) != vendor
        || installed.iter().any(|other| {
            other.key == program.key
                || first(&other.name) == vendor
                || first(&other.publisher) == vendor
        })
    {
        return Vec::new();
    }
    let mut found: Vec<PathBuf> = Vec::new();
    for variable in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        let Some(root) = env(variable).map(PathBuf::from) else {
            continue;
        };
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let is_vendor = name == vendor || name == format!("{vendor} software");
            if is_vendor && entry.path().is_dir() && !found.iter().any(|f| same(f, &entry.path())) {
                found.push(entry.path());
            }
        }
    }
    found
}

fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().trim_end_matches('\\').to_lowercase()
        == b.to_string_lossy().trim_end_matches('\\').to_lowercase()
}

/// Says in plain words why Windows would not start an uninstaller. The code is kept at the end for
/// anyone who wants to look it up; an unknown one gets Windows' own text.
pub fn refused_in_words(error: &std::io::Error) -> String {
    let why = match error.raw_os_error() {
        Some(2 | 3) => "its uninstaller file is no longer where the program says it is",
        Some(5) => "Windows refused to start it. Running FusionPC as administrator may help",
        Some(193) => "its uninstaller is not a program Windows can run",
        Some(740) => "it needs administrator rights. Run FusionPC as administrator and try again",
        Some(1155) => "Windows has no program set to open its uninstaller",
        Some(1223) => "the start was cancelled before the uninstaller opened",
        _ => return error.to_string(),
    };
    let code = error.raw_os_error().unwrap_or_default();
    format!("{why} (Windows code {code})")
}

/// Whether a program's uninstaller is started through Windows' "Run as administrator": a program
/// installed for everyone, from a FusionPC without administrator rights. Its uninstaller needs them,
/// and some (Zotero's) do not ask: started plainly they end at once, reporting success, and remove
/// nothing. Elevated, or for a program installed just for the person, it starts as it is.
pub fn asks_for_admin(program: &Program, elevated: Option<bool>) -> bool {
    !program.per_user && elevated != Some(true)
}

/// Starts `file` with `arguments`, the uninstall command of `program`, the way
/// [`asks_for_admin`] says.
pub fn open_uninstaller(
    program: &Program,
    file: &str,
    arguments: &str,
) -> std::io::Result<Option<fusionpc_win::Launched>> {
    open_uninstaller_with(
        program,
        file,
        arguments,
        fusionpc_win::is_elevated(),
        &fusionpc_win::shell_open_process,
        &fusionpc_win::shell_open_process_as_admin,
    )
}

/// The way a program is started: `(file, arguments)` to the process, when Windows says which.
type Launch<'a> = &'a dyn Fn(&str, &str) -> std::io::Result<Option<fusionpc_win::Launched>>;

/// [`open_uninstaller`], with whether FusionPC is elevated and the two ways of starting passed in
/// (`plain`, and `as_admin` through "Run as administrator"), so tests start nothing.
fn open_uninstaller_with(
    program: &Program,
    file: &str,
    arguments: &str,
    elevated: Option<bool>,
    plain: Launch<'_>,
    as_admin: Launch<'_>,
) -> std::io::Result<Option<fusionpc_win::Launched>> {
    if asks_for_admin(program, elevated) {
        as_admin(file, arguments)
    } else {
        plain(file, arguments)
    }
}

/// Starts the program's own uninstaller, with prompts, and records that in the log. This opens
/// another program. Returns the process that was started, when Windows says which.
pub fn start(program: &Program) -> Result<Option<fusionpc_win::Launched>, String> {
    let (file, arguments) = command_for(program, false)
        .ok_or("this program did not register a usable uninstall command")?;
    let started = open_uninstaller(program, &file, &arguments).map_err(|e| refused_in_words(&e));
    record_start(
        program,
        &file,
        &arguments,
        &started.as_ref().map(|_| ()).map_err(Clone::clone),
    );
    let started = started?;
    log_removal(program);
    Ok(started)
}

/// Puts a removed program in the uninstall log, which the leftovers lists on Programs and Junk
/// files go by. The log is a record for the person; failing to write it does not undo the removal.
pub fn log_removal(program: &Program) {
    if let Some(path) = log_path() {
        let when = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let _ = log_append(
            &path,
            &LogEntry {
                when,
                name: program.name.clone(),
                version: program.version.clone(),
                publisher: program.publisher.clone(),
                quiet: false,
            },
        );
    }
}

/// How often the uninstaller is looked at, and for how many looks a finished uninstaller may
/// still show the program as installed before that counts as cancelled (the entry can lag). An
/// uninstaller that ends with an error code, as a cancelled one usually does, needs no such wait.
const POLL: Duration = Duration::from_millis(500);

const GRACE_LOOKS: u32 = 6;

/// For this long after the start, an ended process still counts as the parent of what it started:
/// many uninstallers copy themselves elsewhere, start the copy and end.
const HANDOVER: Duration = Duration::from_secs(20);

/// Notes which of the `tracked` processes are running now, and adds the ones they started. Says
/// whether any tracked process is still running.
fn follow(tracked: &mut HashSet<u32>, table: &[(u32, u32)]) -> bool {
    loop {
        let before = tracked.len();
        for (pid, parent) in table {
            if tracked.contains(parent) {
                tracked.insert(*pid);
            }
        }
        if tracked.len() == before {
            break;
        }
    }
    table.iter().any(|(pid, _)| tracked.contains(pid))
}

fn still_listed(program: &Program) -> bool {
    list(&crate::registry::SystemRegistry, &crate::scan::system_env)
        .iter()
        .any(|p| p.key == program.key)
}

/// Exit codes that mean success although they are not zero: a restart is needed.
const RESTART_NEEDED: [u32; 2] = [1641, 3010];

/// How an uninstaller ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// The program left the installed list.
    Removed,
    /// The uninstaller ended and the program is still installed: cancelled or failed.
    Aborted,
    /// `cancel` was set, or 45 minutes went by.
    Stopped,
}

/// Waits for the uninstaller `launched` (and whatever it started) to end, or, without a process
/// to follow, for the program to leave the installed list. Blocks, so it runs in the background.
pub fn wait(
    program: &Program,
    launched: Option<&fusionpc_win::Launched>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Ended {
    use std::sync::atomic::Ordering;
    let started = std::time::Instant::now();
    let mut tracked: HashSet<u32> = launched
        .map(fusionpc_win::Launched::pid)
        .into_iter()
        .collect();
    let mut ended_looks = 0;
    while started.elapsed() < Duration::from_secs(45 * 60) {
        if cancel.load(Ordering::Relaxed) {
            return Ended::Stopped;
        }
        let installed = still_listed(program);
        let running = if launched.is_some() {
            let table = fusionpc_win::process_parents().unwrap_or_default();
            if started.elapsed() > HANDOVER {
                // Process ids are reused: past the handover, only running processes count.
                tracked.retain(|pid| table.iter().any(|(p, _)| p == pid));
            }
            follow(&mut tracked, &table)
        } else {
            installed
        };
        if running {
            ended_looks = 0;
        } else if !installed {
            return Ended::Removed;
        } else {
            ended_looks += 1;
            let failed = launched
                .and_then(fusionpc_win::Launched::exit_code)
                .is_some_and(|code| code != 0 && !RESTART_NEEDED.contains(&code));
            if failed || ended_looks >= GRACE_LOOKS {
                return Ended::Aborted;
            }
        }
        std::thread::sleep(POLL);
    }
    Ended::Stopped
}

/// The file whose icon stands for `program`: the one it registered, or else its own uninstaller
/// when that sits in the folder the program says it was installed to (an uninstaller anywhere else
/// is often a generic setup program with an icon that is not the program's).
pub fn icon_source(program: &Program, registered: &[(String, PathBuf)]) -> Option<PathBuf> {
    let registered = registered
        .iter()
        .find(|(key, _)| *key == program.key)
        .map(|(_, path)| path.clone())
        .filter(|path| path.is_file());
    registered.or_else(|| {
        let (file, _) = command_for(program, false)?;
        let file = PathBuf::from(file);
        let location = program.location.as_ref()?;
        let inside = file
            .to_string_lossy()
            .to_lowercase()
            .starts_with(&location.to_string_lossy().to_lowercase());
        (inside && file.is_file()).then_some(file)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_uninstaller_for_everyone_asks_for_administrator_rights_unless_fusionpc_has_them() {
        let everyone = Program {
            name: "Zotero".into(),
            per_user: false,
            ..Program::default()
        };
        let just_me = Program {
            per_user: true,
            ..everyone.clone()
        };
        // Zotero's uninstaller ends at once without them, reporting success: Windows must ask.
        assert!(asks_for_admin(&everyone, Some(false)));
        assert!(
            asks_for_admin(&everyone, None),
            "when Windows cannot say, it asks"
        );
        assert!(!asks_for_admin(&everyone, Some(true)), "already elevated");
        assert!(
            !asks_for_admin(&just_me, Some(false)),
            "installed just for the person"
        );
        assert!(!asks_for_admin(&just_me, None));
        // And the launcher follows: "Run as administrator" exactly when it asks, with the
        // uninstaller's own file and arguments.
        let used = std::cell::RefCell::new(Vec::new());
        let plain = |file: &str, arguments: &str| {
            used.borrow_mut().push(format!("plain {file} {arguments}"));
            Ok(None)
        };
        let as_admin = |file: &str, arguments: &str| {
            used.borrow_mut().push(format!("admin {file} {arguments}"));
            Ok(None)
        };
        for (program, elevated) in [
            (&everyone, Some(false)),
            (&everyone, Some(true)),
            (&just_me, Some(false)),
            (&everyone, None),
        ] {
            open_uninstaller_with(program, "helper.exe", "/x", elevated, &plain, &as_admin)
                .expect("started");
        }
        assert_eq!(
            *used.borrow(),
            [
                "admin helper.exe /x",
                "plain helper.exe /x",
                "plain helper.exe /x",
                "admin helper.exe /x"
            ]
        );
        // A missing uninstaller is an error either way, and is said in plain words (on Windows).
        #[cfg(windows)]
        {
            let missing = r"C:\FusionPC-no-such-folder\uninstall.exe";
            let why = open_uninstaller(&just_me, missing, "").expect_err("missing");
            assert!(refused_in_words(&why).contains("no longer where"), "{why}");
            assert!(open_uninstaller(&everyone, missing, "").is_err());
        }
    }
    use crate::registry::Value;
    use crate::registry::fake::FakeRegistry;
    use crate::testutil::TempDir;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn a_winget_registered_uninstall_names_the_package_to_remove() {
        let with = |command: &str| Program {
            uninstall: Some(command.into()),
            ..Program::default()
        };
        assert_eq!(
            winget_package_id(&with(
                "winget uninstall --product-code Malwarebytes.AdwCleaner_Microsoft.Winget.Source_8wekyb3d8bbwe"
            ))
            .as_deref(),
            Some("Malwarebytes.AdwCleaner")
        );
        assert_eq!(
            winget_package_id(&with("WINGET uninstall --id 7zip.7zip")).as_deref(),
            Some("7zip.7zip")
        );
        for other in [
            r#""C:\a\unins000.exe" /SILENT"#,
            "winget install --id 7zip.7zip",
            "winget uninstall --product-code Some.Thing_OtherSource_abc",
            "winget uninstall --id bad;calc",
            "winget uninstall",
        ] {
            assert_eq!(winget_package_id(&with(other)), None, "{other}");
        }
        assert_eq!(winget_package_id(&Program::default()), None);
    }

    fn add(reg: &FakeRegistry, hive: Hive, view: View, key: &str, values: &[(&str, &str)]) {
        let path = format!("{UNINSTALL}\\{key}");
        for (name, value) in values {
            reg.put_string(hive, view, &path, name, value);
        }
    }

    #[test]
    fn programs_are_listed_with_their_details_and_sorted() {
        let reg = FakeRegistry::default();
        add(
            &reg,
            Hive::LocalMachine,
            View::Native,
            "{ZZZ}",
            &[
                ("DisplayName", "Zed Editor"),
                ("DisplayVersion", "2.1"),
                ("Publisher", "Zed Inc"),
                ("UninstallString", r#""C:\Program Files\Zed\unins000.exe""#),
                ("InstallLocation", r"C:\Program Files\Zed"),
            ],
        );
        reg.put(
            Hive::LocalMachine,
            View::Native,
            &format!("{UNINSTALL}\\{{ZZZ}}"),
            "EstimatedSize",
            Value::dword(2048),
        );
        add(
            &reg,
            Hive::CurrentUser,
            View::Native,
            "Alpha",
            &[
                ("DisplayName", "alpha tool"),
                ("UninstallString", r"C:\Users\me\Alpha\uninst.exe /S"),
            ],
        );
        let programs = list(&reg, &no_env);
        let names: Vec<&str> = programs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["alpha tool", "Zed Editor"]);
        assert_eq!(programs[1].size, Some(2048 * 1024));
        assert_eq!(programs[1].version, "2.1");
        assert!(programs[0].per_user && !programs[1].per_user);
    }

    #[test]
    fn updates_system_components_and_unremovable_entries_are_left_out() {
        let reg = FakeRegistry::default();
        let h = Hive::LocalMachine;
        add(
            &reg,
            h,
            View::Native,
            "update",
            &[
                ("DisplayName", "Security Update"),
                ("ParentKeyName", "OperatingSystem"),
                ("UninstallString", "x.exe"),
            ],
        );
        add(
            &reg,
            h,
            View::Native,
            "hidden",
            &[("DisplayName", "Hidden"), ("UninstallString", "x.exe")],
        );
        reg.put(
            h,
            View::Native,
            &format!("{UNINSTALL}\\hidden"),
            "SystemComponent",
            Value::dword(1),
        );
        add(
            &reg,
            h,
            View::Native,
            "nocmd",
            &[("DisplayName", "No Command")],
        );
        add(
            &reg,
            h,
            View::Native,
            "noname",
            &[("UninstallString", "x.exe")],
        );
        add(
            &reg,
            h,
            View::Native,
            "good",
            &[("DisplayName", "Good"), ("UninstallString", "good.exe")],
        );
        let names: Vec<String> = list(&reg, &no_env).into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Good"]);
    }

    #[test]
    fn a_program_in_both_registry_views_is_listed_once() {
        let reg = FakeRegistry::default();
        let values = [
            ("DisplayName", "Twice"),
            ("DisplayVersion", "1"),
            ("UninstallString", "t.exe"),
        ];
        add(&reg, Hive::LocalMachine, View::Native, "a", &values);
        add(&reg, Hive::LocalMachine, View::Wow32, "a", &values);
        assert_eq!(list(&reg, &no_env).len(), 1);
    }

    #[test]
    fn command_lines_split_into_program_and_arguments() {
        let cases = [
            (
                r#""C:\Program Files\App\unins000.exe" /SILENT /NORESTART"#,
                r"C:\Program Files\App\unins000.exe",
                "/SILENT /NORESTART",
            ),
            (r"MsiExec.exe /X{ABC-123}", "MsiExec.exe", "/X{ABC-123}"),
            (
                r"C:\Program Files\Old App\uninst.exe -u",
                r"C:\Program Files\Old App\uninst.exe",
                "-u",
            ),
            (r#""C:\x\u.exe""#, r"C:\x\u.exe", ""),
        ];
        for (command, program, args) in cases {
            assert_eq!(
                split_command_line(command),
                Some((program.to_string(), args.to_string())),
                "{command}"
            );
        }
        assert_eq!(split_command_line(""), None);
        assert_eq!(split_command_line(r"C:\x\thing.exe2 /s"), None);
        assert_eq!(split_command_line(r#""" /s"#), None);
        assert_eq!(split_command_line("no program here"), None);
    }

    #[test]
    fn a_display_icon_is_the_file_without_the_icon_number_or_quotes() {
        for (value, file) in [
            (r#""C:\App\app.exe",0"#, r"C:\App\app.exe"),
            (r"C:\App\app.exe,-101", r"C:\App\app.exe"),
            (r"C:\App\app.ico", r"C:\App\app.ico"),
            (
                r#"  "C:\Program Files\App\a.exe"  "#,
                r"C:\Program Files\App\a.exe",
            ),
            (r"C:\Odd, Name\app.exe", r"C:\Odd, Name\app.exe"),
        ] {
            assert_eq!(icon_file(value), Some(PathBuf::from(file)), "{value}");
        }
        assert_eq!(icon_file(""), None);
        assert_eq!(icon_file(r#""",0"#), None);
    }

    #[test]
    fn icons_are_found_by_registry_key_and_programs_without_one_are_left_out() {
        let reg = FakeRegistry::default();
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            // The in-memory registry hands key names back in lower case, as a case-blind lookup.
            &format!(r"{UNINSTALL}\with"),
            "DisplayIcon",
            r#""C:\App\app.exe",0"#,
        );
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{UNINSTALL}\without"),
            "DisplayName",
            "No icon",
        );
        let icons = display_icons(&reg, &|_| None);
        assert_eq!(
            icons,
            [("with".to_string(), PathBuf::from(r"C:\App\app.exe"))]
        );
    }

    #[test]
    fn the_quiet_command_is_used_only_when_asked_for_and_present() {
        let program = Program {
            key: "k".into(),
            name: "App".into(),
            publisher: String::new(),
            version: String::new(),
            installed: String::new(),
            size: None,
            location: None,
            uninstall: Some(r#""C:\a\u.exe""#.into()),
            quiet_uninstall: Some(r#""C:\a\u.exe" /S"#.into()),
            per_user: false,
            last_used: None,
        };
        assert_eq!(
            command_for(&program, false).map(|c| c.1),
            Some(String::new())
        );
        assert_eq!(
            command_for(&program, true).map(|c| c.1),
            Some("/S".to_string())
        );
        let plain = Program {
            quiet_uninstall: None,
            ..program
        };
        assert_eq!(command_for(&plain, true).map(|c| c.1), Some(String::new()));
    }

    #[test]
    fn a_program_is_also_looked_for_under_its_name_without_the_edition_and_version() {
        assert_eq!(
            name_variants("Notepad++ (x64)"),
            ["Notepad++ (x64)", "Notepad++"]
        );
        assert_eq!(
            name_variants("7-Zip 26.04 (x64 edition)"),
            ["7-Zip 26.04 (x64 edition)", "7-Zip 26.04", "7-Zip"]
        );
        assert!(name_variants("Zed").is_empty());
        // A name other programs share is never offered.
        assert_eq!(
            name_variants("Python 3.14.7 (64-bit)"),
            ["Python 3.14.7 (64-bit)", "Python 3.14.7"]
        );

        let dir = TempDir::new();
        dir.write("roaming/Notepad++/config.xml", 1);
        let roaming = dir.path().join("roaming").to_string_lossy().into_owned();
        let env = move |v: &str| (v == "APPDATA").then(|| roaming.clone());
        let program = Program {
            key: "k".into(),
            name: "Notepad++ (x64)".into(),
            publisher: "Notepad++ team".into(),
            version: String::new(),
            installed: String::new(),
            size: None,
            location: None,
            uninstall: None,
            quiet_uninstall: None,
            per_user: false,
            last_used: None,
        };
        let found = leftovers(&program, false, &[], &env);
        assert_eq!(found.len(), 1);
        assert!(found[0].0.ends_with("Notepad++"));
        assert_eq!(found[0].1, Why::FullName);
    }

    #[test]
    fn registry_entries_belong_to_a_program_by_its_folder_or_its_name() {
        let program = Program {
            key: "k".into(),
            name: "Notepad++ (x64)".into(),
            publisher: String::new(),
            version: String::new(),
            installed: String::new(),
            size: None,
            location: Some(PathBuf::from(r"C:\Tools\Notes")),
            uninstall: None,
            quiet_uninstall: None,
            per_user: false,
            last_used: None,
        };
        assert!(points_into(&program, r"C:\Tools\Notes\app.exe"));
        assert!(points_into(
            &program,
            r"c:\program files\notepad++\notepad++.exe"
        ));
        assert!(!points_into(&program, r"C:\Tools\Notes2\app.exe"));
        assert!(!points_into(&program, r"C:\Program Files\Other\app.exe"));
        assert!(!points_into(&program, ""));
    }

    #[test]
    fn shortcuts_named_like_the_program_are_leftovers() {
        let dir = TempDir::new();
        dir.write(
            "roaming/Microsoft/Windows/Start Menu/Programs/Notepad++.lnk",
            1,
        );
        dir.write("home/Desktop/Notepad++.lnk", 1);
        dir.write("home/Desktop/Other.lnk", 1);
        let roaming = dir.path().join("roaming").to_string_lossy().into_owned();
        let home = dir.path().join("home").to_string_lossy().into_owned();
        let env = move |v: &str| match v {
            "APPDATA" => Some(roaming.clone()),
            "USERPROFILE" => Some(home.clone()),
            _ => None,
        };
        let program = Program {
            key: "k".into(),
            name: "Notepad++ (x64)".into(),
            publisher: String::new(),
            version: String::new(),
            installed: String::new(),
            size: None,
            location: None,
            uninstall: None,
            quiet_uninstall: None,
            per_user: false,
            last_used: None,
        };
        let found = leftovers(&program, false, &[], &env);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found
                .iter()
                .all(|(f, why)| f.extension().is_some_and(|e| e == "lnk") && *why == Why::Shortcut)
        );
    }

    #[test]
    fn an_msi_modify_command_becomes_a_real_uninstall() {
        let program = |command: &str| Program {
            key: "k".into(),
            name: "App".into(),
            publisher: String::new(),
            version: String::new(),
            installed: String::new(),
            size: None,
            location: None,
            uninstall: Some(command.into()),
            quiet_uninstall: None,
            per_user: false,
            last_used: None,
        };
        let args = |command: &str| command_for(&program(command), false).map(|c| c.1);
        assert_eq!(
            args("MsiExec.exe /I{5C6F8543-7EA8-40B9-B78F-04C78300DE7F}"),
            Some("/X{5C6F8543-7EA8-40B9-B78F-04C78300DE7F}".to_string())
        );
        // Already an uninstall, or not an MSI at all: left as it is.
        assert_eq!(args("MsiExec.exe /X{AAAA}"), Some("/X{AAAA}".to_string()));
        assert_eq!(
            args(r#""C:\setup.exe" /I{AAAA}"#),
            Some("/I{AAAA}".to_string())
        );
    }

    #[test]
    fn a_recorded_location_outside_the_program_places_is_never_offered() {
        // Installers record whatever they like as InstallLocation: the profile, Documents,
        // AppData, a shared folder.
        let dir = TempDir::new();
        dir.write("profile/Documents/letter.docx", 1);
        dir.write("profile/AppData/Local/Microsoft/x.bin", 1);
        dir.write("profile/AppData/Local/Gizmo Tools/x.bin", 1);
        dir.write("PF/Common Files/shared.dll", 1);
        let profile = dir.path().join("profile");
        let local = profile.join(r"AppData\Local");
        let pf = dir.path().join("PF");
        let (p, l, f) = (
            profile.to_string_lossy().into_owned(),
            local.to_string_lossy().into_owned(),
            pf.to_string_lossy().into_owned(),
        );
        let env = move |n: &str| match n {
            "USERPROFILE" => Some(p.clone()),
            "LOCALAPPDATA" => Some(l.clone()),
            "ProgramFiles" => Some(f.clone()),
            _ => None,
        };
        let at = |location: PathBuf| Program {
            key: "k".into(),
            name: "Gizmo".into(),
            location: Some(location),
            ..Program::default()
        };
        for location in [
            profile.join("Documents"),
            profile.join("AppData"),
            local.join("Microsoft"),
            pf.join("Common Files"),
        ] {
            let found = leftovers(&at(location.clone()), false, &[], &env);
            assert!(found.is_empty(), "{location:?}: {found:?}");
        }
        // Inside a program place, under a name of its own, it is offered, to be checked first.
        let found = leftovers(&at(local.join("Gizmo Tools")), false, &[], &env);
        assert_eq!(found, [(local.join("Gizmo Tools"), Why::Location)]);
        assert!(Why::Location.check_first());
    }

    #[test]
    fn a_name_another_installed_program_still_goes_by_is_never_a_leftover() {
        // Zed Editor 1.2 removed, 1.3 still installed: both go by "Zed Editor", and that folder
        // and settings key are 1.3's.
        let dir = TempDir::new();
        dir.write("roaming/Zed Editor/settings.json", 1);
        dir.write("roaming/Zed Editor 1.2/old.json", 1);
        let roaming = dir.path().join("roaming").to_string_lossy().into_owned();
        let env = move |n: &str| (n == "APPDATA").then(|| roaming.clone());
        let removed = Program {
            key: "zed-1.2".into(),
            name: "Zed Editor 1.2".into(),
            ..Program::default()
        };
        let kept = Program {
            key: "zed-1.3".into(),
            name: "Zed Editor 1.3".into(),
            ..Program::default()
        };
        let installed = [kept.clone()];
        let found = leftovers(&removed, false, &installed, &env);
        assert_eq!(
            found,
            [(
                dir.path().join("roaming").join("Zed Editor 1.2"),
                Why::FullName
            )],
            "only the removed version's own folder"
        );
        let reg = FakeRegistry::default();
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Software\Zed Editor",
            "x",
            "1",
        );
        assert!(
            registry_leftovers(&reg, &removed, false, &installed).is_empty(),
            "the settings key is the installed version's"
        );
        // With nothing else installed that goes by the name, both are offered.
        assert_eq!(leftovers(&removed, false, &[], &env).len(), 2);
        assert_eq!(registry_leftovers(&reg, &removed, false, &[]).len(), 1);
        // The program itself, still listed under its own key, does not count as another.
        assert_eq!(
            leftovers(&removed, false, std::slice::from_ref(&removed), &env).len(),
            2
        );
    }

    #[test]
    fn leftovers_are_existing_folders_named_like_the_program_and_never_while_installed() {
        let dir = TempDir::new();
        dir.write("PF/Zed Editor/a.dll", 1);
        dir.write("local/Zed Inc/Zed Editor/cache.bin", 1);
        dir.write("PF/Other/b.dll", 1);
        let pf = dir.path().join("PF").to_string_lossy().into_owned();
        let local = dir.path().join("local").to_string_lossy().into_owned();
        let env = move |n: &str| match n {
            "ProgramFiles" => Some(pf.clone()),
            "LOCALAPPDATA" => Some(local.clone()),
            _ => None,
        };
        let program = Program {
            key: "k".into(),
            name: "Zed Editor".into(),
            publisher: "Zed Inc".into(),
            version: String::new(),
            installed: String::new(),
            size: None,
            location: Some(dir.path().join("PF").join("Zed Editor")),
            uninstall: None,
            quiet_uninstall: None,
            per_user: false,
            last_used: None,
        };
        let found = leftovers(&program, false, &[], &env);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            leftovers(&program, true, &[], &env).is_empty(),
            "still installed"
        );
        let short = Program {
            name: "Zed".into(),
            ..program.clone()
        };
        assert!(
            leftovers(&short, false, &[], &env).is_empty(),
            "short names are too ambiguous"
        );
        // A location that is the whole Program Files folder is never offered.
        let sloppy = Program {
            location: Some(dir.path().join("PF")),
            name: "Nothing Here".into(),
            ..program
        };
        assert!(leftovers(&sloppy, false, &[], &env).is_empty());
    }

    #[test]
    fn a_folder_named_like_the_program_at_the_top_of_the_system_drive_is_a_leftover() {
        let dir = TempDir::new();
        dir.write("drive/AdwCleaner/settings", 1);
        dir.write("drive/Windows/a.dll", 1);
        let drive = dir.path().join("drive").to_string_lossy().into_owned();
        let env = move |n: &str| (n == "SystemDrive").then(|| drive.clone());
        let named = |name: &str| Program {
            name: name.into(),
            ..Program::default()
        };
        let found = leftovers(&named("AdwCleaner"), false, &[], &env);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].0.ends_with("AdwCleaner"));
        // A person's own `C:\Games` could match too, so it is to be checked first.
        assert_eq!(found[0].1, Why::TopOfDrive);
        assert!(Why::TopOfDrive.check_first());
        assert!(
            leftovers(&named("Windows"), false, &[], &env).is_empty(),
            "a folder Windows uses is never offered"
        );
    }

    #[test]
    fn a_vendors_own_folders_are_offered_only_when_none_of_its_products_remain() {
        let dir = TempDir::new();
        dir.write("PD/Avast Software/a.bin", 1);
        dir.write("PD/Misc/b.bin", 1);
        dir.write("local/AVAST Software/c.bin", 1);
        let pd = dir.path().join("PD").to_string_lossy().into_owned();
        let local = dir.path().join("local").to_string_lossy().into_owned();
        let env = move |n: &str| match n {
            "ProgramData" => Some(pd.clone()),
            "LOCALAPPDATA" => Some(local.clone()),
            _ => None,
        };
        let program = |key: &str, name: &str, publisher: &str| Program {
            key: key.into(),
            name: name.into(),
            publisher: publisher.into(),
            version: String::new(),
            installed: String::new(),
            size: None,
            location: None,
            uninstall: None,
            quiet_uninstall: None,
            per_user: false,
            last_used: None,
        };
        let one = program("one", "Avast One", "AVAST Software");
        assert_eq!(vendor_leftovers(&one, &[], &env).len(), 2);
        let browser = program("browser", "Avast Secure Browser", "AVAST Software");
        assert!(vendor_leftovers(&one, &[browser], &env).is_empty());
        let other_vendor = program("o", "Other Tool", "Other");
        assert!(vendor_leftovers(&other_vendor, &[], &env).is_empty());
        let microsoft = program("m", "Microsoft Edge", "Microsoft Corporation");
        assert!(vendor_leftovers(&microsoft, &[], &env).is_empty());
    }

    // ----- last used, the log and leftover keys -----

    fn user_assist(reg: &FakeRegistry, group: &str, path: &str, runs: u32, unix_secs: u64) {
        let mut data = vec![0u8; 72];
        data[4..8].copy_from_slice(&runs.to_le_bytes());
        let ticks = (unix_secs + 11_644_473_600) * 10_000_000;
        data[60..68].copy_from_slice(&ticks.to_le_bytes());
        reg.put(
            Hive::CurrentUser,
            View::Native,
            &format!(r"{USER_ASSIST}\{group}\Count"),
            &rot13(path),
            Value::binary(&data),
        );
    }

    fn ran_at(path: &Path, unix_secs: u64) {
        fs::File::options()
            .write(true)
            .open(path)
            .expect("opens")
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(unix_secs))
            .expect("dates");
    }

    #[test]
    fn prefetch_gives_each_exe_its_newest_start() {
        let temp = crate::testutil::TempDir::new();
        ran_at(&temp.write("NOTEPAD++.EXE-1A2B3C4D.pf", 10), 1_790_000_000);
        ran_at(&temp.write("NOTEPAD++.EXE-99999999.pf", 10), 1_791_000_000);
        ran_at(&temp.write("obsidian.exe-12345678.PF", 10), 1_780_000_000);
        temp.write("Layout.ini", 10);
        temp.write("ReadyBoot.etl", 10);
        let mut found = prefetch_usage(temp.path());
        found.sort_by(|a, b| a.path.cmp(&b.path));
        let said: Vec<(&str, u64)> = found
            .iter()
            .map(|u| (u.path.as_str(), u.last_run))
            .collect();
        assert_eq!(
            said,
            [
                ("prefetch:NOTEPAD++.EXE", 1_791_000_000),
                ("prefetch:OBSIDIAN.EXE", 1_780_000_000)
            ]
        );
        // No folder (not an administrator): nothing, no error.
        assert!(prefetch_usage(&temp.path().join("missing")).is_empty());
    }

    #[test]
    fn prefetch_dates_a_program_by_its_own_exes_not_its_uninstaller() {
        let temp = crate::testutil::TempDir::new();
        let programs_dir = temp.path().join("Programs");
        let usage = |exe: &str, when: u64| Usage {
            path: format!("{PREFETCH_PREFIX}{exe}"),
            last_run: when,
            runs: 1,
        };
        temp.write(r"Programs\Joplin\Joplin.exe", 10);
        temp.write(r"Programs\Joplin\Uninstall Joplin.exe", 10);
        temp.write(
            r"Programs\Joplin\resources\bin\a-very-long-helper-name-for-tests.exe",
            10,
        );
        let mut programs = vec![
            program_at("Joplin", &programs_dir.join("Joplin").to_string_lossy()),
            program_at("Other", &programs_dir.join("Other").to_string_lossy()),
        ];
        annotate_last_used(
            &mut programs,
            &[
                usage("JOPLIN.EXE", 1_780_000_000),
                // Newer, but uninstallers and setups are named alike across programs.
                usage("UNINSTALL JOPLIN.EXE", 1_795_000_000),
                usage("SETUP.EXE", 1_795_000_000),
            ],
        );
        assert_eq!(programs[0].last_used, Some(1_780_000_000));
        assert_eq!(programs[1].last_used, None, "no folder, no exes");
        // Prefetch cuts long names at 29 characters; so does the match.
        annotate_last_used(
            &mut programs,
            &[usage("A-VERY-LONG-HELPER-NAME-FOR-T", 1_790_000_000)],
        );
        assert_eq!(programs[0].last_used, Some(1_790_000_000));
    }

    #[test]
    fn launch_tracking_is_off_only_when_windows_is_told_so() {
        let reg = FakeRegistry::default();
        assert!(!launch_tracking_off(&reg), "unset: Windows records");
        for (value, off) in [(1, false), (0, true)] {
            reg.put(
                Hive::CurrentUser,
                View::Native,
                EXPLORER_ADVANCED,
                "Start_TrackProgs",
                Value::dword(value),
            );
            assert_eq!(launch_tracking_off(&reg), off, "{value}");
        }
    }

    fn program_at(name: &str, folder: &str) -> Program {
        Program {
            name: name.to_string(),
            location: Some(PathBuf::from(folder)),
            ..Program::default()
        }
    }

    fn env_with_program_files(name: &str) -> Option<String> {
        match name {
            "ProgramFiles(x86)" => Some(r"C:\Program Files (x86)".to_string()),
            "ProgramW6432" => Some(r"C:\Program Files".to_string()),
            _ => None,
        }
    }

    #[test]
    fn windows_run_records_give_each_program_a_last_used_time() {
        let reg = FakeRegistry::default();
        user_assist(
            &reg,
            "{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}",
            r"C:\Tools\Zed\zed.exe",
            5,
            1_700_000_000,
        );
        user_assist(
            &reg,
            "{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}",
            r"C:\Tools\Zed\helper.exe",
            1,
            1_760_000_000,
        );
        user_assist(
            &reg,
            "{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}",
            r"{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\Old Tool\old.exe",
            2,
            1_650_000_000,
        );
        user_assist(
            &reg,
            "{F4E57C4B-2036-45F0-A9AB-443BCFE33D9F}",
            "Microsoft.Windows.Explorer",
            9,
            1_700_000_000,
        );
        user_assist(
            &reg,
            "{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}",
            r"{00000000-0000-0000-0000-000000000000}\unknown.exe",
            1,
            1_700_000_000,
        );
        let usage = usage(&reg, &env_with_program_files);
        // The three programs, and Explorer by its app id.
        assert_eq!(usage.len(), 4, "{usage:?}");

        let mut programs = vec![
            program_at("Zed", r"C:\Tools\Zed"),
            program_at("Old Tool", r"C:\Program Files (x86)\Old Tool"),
            program_at("Never Run", r"C:\Tools\NeverRun"),
            program_at("Broad", r"C:\Tools"),
        ];
        annotate_last_used(&mut programs, &usage);
        assert_eq!(
            programs[0].last_used,
            Some(1_760_000_000),
            "the newest of its programs"
        );
        assert_eq!(
            programs[1].last_used,
            Some(1_650_000_000),
            "found through a known-folder name"
        );
        assert_eq!(programs[2].last_used, None);
        assert_eq!(
            programs[3].last_used, None,
            "a folder that holds many programs says nothing"
        );
    }

    #[test]
    fn app_ids_count_for_the_programs_and_windows_apps_they_name() {
        let reg = FakeRegistry::default();
        let group = "{F4E57C4B-2036-45F0-A9AB-443BCFE33D9F}";
        user_assist(&reg, group, "MSEdge", 3, 1_790_000_000);
        user_assist(
            &reg,
            group,
            "Brave.MUM4RDK5B6RJQUZZW3AYXXGQNM",
            2,
            1_780_000_000,
        );
        user_assist(&reg, group, "Microsoft.VisualStudioCode", 2, 1_770_000_000);
        user_assist(
            &reg,
            group,
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            8,
            1_760_000_000,
        );
        user_assist(&reg, group, "UEME_CTLSESSION", 9, 1_750_000_000);
        // An old taskbar shortcut is older than the app id; the newer one wins.
        user_assist(
            &reg,
            group,
            r"{9E3995AB-1F9C-4F13-B827-48B24B6C7174}\TaskBar\Microsoft Edge.lnk",
            2,
            1_700_000_000,
        );
        let usage = usage(&reg, &|_| None);
        let mut programs = vec![
            program_at(
                "Microsoft Edge",
                r"C:\Program Files (x86)\Microsoft\Edge\Application",
            ),
            program_at(
                "Brave",
                r"C:\Program Files\BraveSoftware\Brave-Browser\Application",
            ),
            program_at(
                "Microsoft Visual Studio Code (User)",
                r"C:\Users\a\AppData\Local\Programs\Microsoft VS Code",
            ),
            program_at("Microsoft Teams", r"C:\Program Files\Teams"),
        ];
        annotate_last_used(&mut programs, &usage);
        assert_eq!(programs[0].last_used, Some(1_790_000_000), "MSEdge is Edge");
        assert_eq!(
            programs[1].last_used,
            Some(1_780_000_000),
            "Brave by its name before the code"
        );
        assert_eq!(programs[2].last_used, Some(1_770_000_000));
        assert_eq!(
            programs[3].last_used, None,
            "Microsoft alone names no program"
        );
        assert_eq!(
            package_last_used(
                "Microsoft.WindowsCalculator_11.2502.2.0_x64__8wekyb3d8bbwe",
                None,
                &usage
            ),
            Some(1_760_000_000)
        );
        assert_eq!(
            package_last_used("Microsoft.Paint_1.0_x64__8wekyb3d8bbwe", None, &usage),
            None
        );
    }

    #[test]
    fn a_windows_app_is_dated_by_prefetch_and_by_windows_record_of_what_ran() {
        let temp = crate::testutil::TempDir::new();
        let full = "Microsoft.ScreenSketch_11.2609.15.0_x64__8wekyb3d8bbwe";
        temp.write(&format!(r"{full}\SnippingTool.exe"), 10);
        let folder = temp.path().join(full);
        let prefetch = Usage {
            path: format!("{PREFETCH_PREFIX}SNIPPINGTOOL.EXE"),
            last_run: 1_795_000_000,
            runs: 1,
        };
        assert_eq!(
            package_last_used(full, Some(&folder), std::slice::from_ref(&prefetch)),
            Some(1_795_000_000)
        );
        assert_eq!(package_last_used(full, None, &[prefetch]), None);

        let reg = FakeRegistry::default();
        let sid = "S-1-5-21-1-2-3-1001";
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{PROFILE_LIST}\{sid}"),
            "ProfileImagePath",
            r"C:\Users\a",
        );
        let ticks = (1_796_000_000u64 + 11_644_473_600) * 10_000_000;
        let mut data = ticks.to_le_bytes().to_vec();
        data.extend_from_slice(&[0; 16]);
        reg.put(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{}\{sid}", BAM[0]),
            "Microsoft.ScreenSketch_8wekyb3d8bbwe",
            Value::binary(&data),
        );
        let env = |name: &str| (name == "USERPROFILE").then(|| r"C:\Users\a".to_string());
        assert_eq!(
            package_last_used(full, None, &usage(&reg, &env)),
            Some(1_796_000_000),
            "a Windows app, seen by BAM by its package family"
        );
    }

    #[test]
    fn windows_record_of_what_ran_counts_for_an_administrator() {
        let reg = FakeRegistry::default();
        let sid = "S-1-5-21-1-2-3-1001";
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{PROFILE_LIST}\{sid}"),
            "ProfileImagePath",
            r"C:\Users\a",
        );
        let ticks = (1_795_000_000u64 + 11_644_473_600) * 10_000_000;
        let mut data = ticks.to_le_bytes().to_vec();
        data.extend_from_slice(&[0; 16]);
        reg.put(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{}\{sid}", BAM[0]),
            r"\Device\HarddiskVolume3\Users\a\AppData\Local\Claude\claude.exe",
            Value::binary(&data),
        );
        let env = |name: &str| match name {
            "USERPROFILE" => Some(r"C:\Users\a".to_string()),
            "SystemDrive" => Some("C:".to_string()),
            _ => None,
        };
        let usage = usage(&reg, &env);
        let mut programs = vec![program_at(
            "Claude Code",
            r"C:\Users\a\AppData\Local\Claude",
        )];
        annotate_last_used(&mut programs, &usage);
        assert_eq!(
            programs[0].last_used,
            Some(1_795_000_000),
            "a terminal program, seen by BAM"
        );
        // Someone else's record, or none readable, adds nothing.
        assert!(bam_usage(&reg, &|_| None).is_empty());
    }

    #[test]
    fn a_program_without_a_location_is_judged_by_the_folder_of_its_uninstaller() {
        let reg = FakeRegistry::default();
        user_assist(
            &reg,
            "{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}",
            r"D:\Apps\Gamma\gamma.exe",
            3,
            1_720_000_000,
        );
        let mut programs = vec![Program {
            name: "Gamma".into(),
            uninstall: Some(r#""D:\Apps\Gamma\unins000.exe" /SILENT"#.into()),
            ..Program::default()
        }];
        annotate_last_used(&mut programs, &usage(&reg, &no_env));
        assert_eq!(programs[0].last_used, Some(1_720_000_000));
    }

    #[test]
    fn rot13_round_trips_and_leaves_symbols_alone() {
        assert_eq!(rot13("C:\\Tools"), "P:\\Gbbyf");
        assert_eq!(
            rot13(&rot13("Mixed Case 123 {GUID}")),
            "Mixed Case 123 {GUID}"
        );
    }

    #[test]
    fn the_uninstall_log_keeps_the_newest_first_skips_junk_and_stays_short() {
        let dir = TempDir::new();
        let path = dir.path().join("FusionPC").join("uninstall-log.jsonl");
        assert!(log_load(&path).is_empty());
        for n in 0..3u64 {
            log_append(
                &path,
                &LogEntry {
                    when: 100 + n,
                    name: format!("App {n}"),
                    version: "1.0".into(),
                    publisher: "Acme".into(),
                    quiet: n == 2,
                },
            )
            .expect("append");
        }
        let mut text = std::fs::read_to_string(&path).expect("read");
        text.push_str("this is not json\n");
        std::fs::write(&path, text).expect("write");
        let entries = log_load(&path);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "App 2");
        assert!(entries[0].quiet && !entries[2].quiet);
        for n in 0..(MOST_LOG_LINES as u64 + 20) {
            log_append(
                &path,
                &LogEntry {
                    when: n,
                    name: "x".into(),
                    version: String::new(),
                    publisher: String::new(),
                    quiet: false,
                },
            )
            .expect("append");
        }
        assert!(
            std::fs::read_to_string(&path)
                .expect("read")
                .lines()
                .count()
                <= MOST_LOG_LINES
        );
    }

    fn leftover_registry() -> FakeRegistry {
        let reg = FakeRegistry::default();
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Software\Acme\Widget Pro",
            "Setting",
            "1",
        );
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Software\Widget Pro\Sub",
            "x",
            "1",
        );
        reg.put_string(
            Hive::LocalMachine,
            View::Wow32,
            r"SOFTWARE\Acme\Widget Pro",
            "InstallDir",
            r"C:\Gone",
        );
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Software\Acme\Other Product",
            "Setting",
            "1",
        );
        reg
    }

    #[test]
    fn settings_a_removed_program_left_are_found_by_its_exact_name_only() {
        let reg = leftover_registry();
        let program = Program {
            name: "Widget Pro".into(),
            publisher: "Acme".into(),
            ..Program::default()
        };
        let found = registry_leftovers(&reg, &program, false, &[]);
        let keys: Vec<String> = found.iter().map(|i| i.key.to_lowercase()).collect();
        assert_eq!(found.len(), 3, "{keys:?}");
        assert!(keys.contains(&r"software\acme\widget pro".to_string()));
        assert!(keys.contains(&r"software\widget pro".to_string()));
        assert!(
            found
                .iter()
                .any(|i| i.hive == Hive::LocalMachine && i.view == View::Wow32)
        );
        assert!(
            found.iter().all(|i| i.kind == Kind::LeftoverKey
                && i.missing == "Widget Pro"
                && i.name.is_none())
        );
        assert_eq!(Kind::LeftoverKey.risk(), crate::regclean::Risk::Medium);
    }

    #[test]
    fn nothing_is_offered_while_installed_for_short_or_shared_names_or_after_it_came_back() {
        let reg = leftover_registry();
        let widget = Program {
            name: "Widget Pro".into(),
            publisher: "Acme".into(),
            ..Program::default()
        };
        assert!(
            registry_leftovers(&reg, &widget, true, &[]).is_empty(),
            "still installed"
        );
        for name in ["Win", "Microsoft", "Classes", "Google"] {
            let p = Program {
                name: name.into(),
                ..Program::default()
            };
            assert!(
                registry_leftovers(&reg, &p, false, &[]).is_empty(),
                "{name}"
            );
        }
        // A publisher that is a shared group is not used as a parent key.
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Software\Microsoft\Widget Pro",
            "x",
            "1",
        );
        let by_microsoft = Program {
            name: "Widget Pro".into(),
            publisher: "Microsoft".into(),
            ..Program::default()
        };
        let found = registry_leftovers(&reg, &by_microsoft, false, &[]);
        assert!(
            found
                .iter()
                .all(|i| !i.key.to_lowercase().starts_with(r"software\microsoft")),
            "{found:?}"
        );
        // Installed again under the same name: nothing is offered.
        add(
            &reg,
            Hive::LocalMachine,
            View::Native,
            "{W}",
            &[("DisplayName", "widget pro"), ("UninstallString", "x.exe")],
        );
        assert!(is_installed(&reg, "Widget Pro"));
        assert!(registry_leftovers(&reg, &widget, false, &[]).is_empty());
    }

    #[test]
    fn a_vendors_short_settings_key_is_offered_only_when_none_of_its_programs_remain() {
        let reg = FakeRegistry::default();
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            r"SOFTWARE\ESET\Setup",
            "x",
            "1",
        );
        let eset = Program {
            name: "ESET Security".into(),
            publisher: "ESET, spol. s r.o.".into(),
            ..Program::default()
        };
        let found = registry_leftovers(&reg, &eset, false, &[]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].key, r"SOFTWARE\ESET");
        assert!(registry_leftovers(&reg, &eset, true, &[]).is_empty());
        // Another program from the vendor is still installed: the key stays.
        add(
            &reg,
            Hive::LocalMachine,
            View::Native,
            "{E}",
            &[
                ("DisplayName", "ESET Remote Tool"),
                ("Publisher", "ESET, spol. s r.o."),
                ("UninstallString", "x.exe"),
            ],
        );
        assert!(registry_leftovers(&reg, &eset, false, &[]).is_empty());
        // A program whose name does not start with its publisher's name gets no vendor key.
        let other = Program {
            name: "Scanner".into(),
            publisher: "ESET, spol. s r.o.".into(),
            ..Program::default()
        };
        assert!(registry_leftovers(&FakeRegistry::default(), &other, false, &[]).is_empty());
    }

    #[test]
    fn a_shortcut_that_was_used_counts_for_the_program_with_the_same_name() {
        let reg = FakeRegistry::default();
        let group = "{F4E57C4B-2036-45F0-A9AB-443BCFE33D9F}";
        user_assist(
            &reg,
            group,
            r"{9E3995AB-1F9C-4F13-B827-48B24B6C7174}\TaskBar\Microsoft Edge.lnk",
            3,
            1_730_000_000,
        );
        user_assist(
            &reg,
            group,
            r"{9E3995AB-1F9C-4F13-B827-48B24B6C7174}\TaskBar\File Explorer.lnk",
            3,
            1_740_000_000,
        );
        let usage = usage(&reg, &no_env);
        assert_eq!(usage.len(), 2, "{usage:?}");
        let mut programs = vec![
            Program {
                name: "microsoft edge".into(),
                ..Program::default()
            },
            Program {
                name: "Microsoft Edge Update".into(),
                ..Program::default()
            },
            Program {
                name: "Explorer Tools".into(),
                ..Program::default()
            },
        ];
        annotate_last_used(&mut programs, &usage);
        assert_eq!(
            programs[0].last_used,
            Some(1_730_000_000),
            "same name, any case"
        );
        // Only an exact name: support components of the same family are not guessed at.
        assert_eq!(programs[1].last_used, None);
        assert_eq!(programs[2].last_used, None);
    }

    #[test]
    fn the_uninstaller_is_followed_through_the_programs_it_starts() {
        // 10 is the uninstaller, 11 the copy of itself it started and then ended; 12 is what the
        // copy started; 99 has nothing to do with it.
        let table = [(1, 0), (11, 10), (12, 11), (99, 1)];
        let mut tracked: HashSet<u32> = [10].into_iter().collect();
        assert!(follow(&mut tracked, &table));
        assert!(tracked.contains(&11) && tracked.contains(&12) && !tracked.contains(&99));
        // Once those have ended too, nothing tracked is running any more.
        assert!(!follow(&mut tracked, &[(1, 0), (99, 1)]));
        // A process that is not in the table at all, and has no children, is not running.
        assert!(!follow(&mut [7].into_iter().collect(), &table));
    }
}
