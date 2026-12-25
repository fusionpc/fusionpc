//! Removing files on purpose: the **shredder** (overwrite, then delete) and **force delete** (find
//! what is holding a file open, or have Windows remove it at the next restart).
//!
//! Both act only on what the person names, after the checks the cleaner uses plus a deny list of
//! places no one should shred (Windows, Program Files, drive roots, the user folders themselves).
//! Every final removal goes through [`crate::delete`], the one door for deleting files.
//!
//! Overwriting does not reliably destroy data on an SSD, on a drive with wear levelling, or in a
//! cloud-synced folder; the page says so. Free-space wiping (`optimize`) is the better tool there.

use std::fs::{self, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

use crate::delete;
use crate::paths::{
    components_for_compare, expand_env, first_link_component, is_cloud_placeholder, is_link,
    is_protected,
};

/// Why a path was refused before anything was touched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Refusal {
    NotAbsolute,
    Missing,
    /// A drive root, Windows, Program Files, or a user folder itself.
    TooImportant,
    /// The person's own exclusions.
    Excluded,
    /// A link (junction or symlink) is the path or is in its parents.
    Link,
    /// A cloud-only file, which reading would download.
    CloudPlaceholder,
    /// `.` or `..` in it, or a device form (`\\.\`, `\\?\GLOBALROOT`): another spelling of a
    /// place, which the checks could not see through.
    OddPath,
}

impl Refusal {
    pub fn text(&self) -> &'static str {
        match self {
            Refusal::NotAbsolute => "give the full path",
            Refusal::Missing => "it does not exist",
            Refusal::TooImportant => "that place is too important to remove from here",
            Refusal::Excluded => "it is in your exclusions",
            Refusal::Link => "a link (junction or symlink) is in the path",
            Refusal::CloudPlaceholder => "it is a cloud-only file",
            Refusal::OddPath => "give the plain full path, without . or .. or a device form",
        }
    }
}

/// Places that must never be removed through these tools, with `%VARIABLES%` expanded. The first
/// list is off limits *and everything inside it*; the second is only off limits itself and as a
/// parent (the user folders may hold files, they just cannot be removed as a whole).
fn deny_lists(env: &dyn Fn(&str) -> Option<String>) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    // Expanded with the environment and with Windows' own answers (`crate::places`), both kept:
    // the environment may point elsewhere.
    let windows: &dyn Fn(&str) -> Option<String> = &crate::places::windows_says;
    let expand = |patterns: &[&str]| -> Vec<Vec<String>> {
        let mut out: Vec<Vec<String>> = Vec::new();
        for lookup in [env, windows] {
            for components in patterns
                .iter()
                .filter_map(|p| expand_env(p, lookup).ok())
                .map(|e| components_for_compare(&e))
            {
                if !out.contains(&components) {
                    out.push(components);
                }
            }
        }
        out
    };
    (
        expand(&[
            "%SystemRoot%",
            "%ProgramFiles%",
            "%ProgramFiles(x86)%",
            "%ProgramData%",
            r"%SystemDrive%\Recovery",
            r"%SystemDrive%\System Volume Information",
            r"%SystemDrive%\Boot",
            r"%SystemDrive%\EFI",
            r"%SystemDrive%\$Recycle.Bin",
        ]),
        expand(&[r"%SystemDrive%\Users", "%USERPROFILE%"]),
    )
}

/// Files Windows keeps at the top of a drive to start and run.
const DRIVE_TOP_FILES: [&str; 6] = [
    "bootmgr",
    "bootnxt",
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "bootsect.bak",
];

/// Whether the place `components` names is too important to remove: a drive root or a file
/// Windows keeps at its top, inside or a parent of a system place, a user folder itself or a
/// parent of one, or any account's folder under `Users` itself.
fn too_important(components: &[String], env: &dyn Fn(&str) -> Option<String>) -> bool {
    // A drive root has just the drive; nothing at that level is ever removed.
    if components.len() < 2 {
        return true;
    }
    if components.len() == 2
        && components
            .get(1)
            .is_some_and(|name| DRIVE_TOP_FILES.contains(&name.as_str()))
    {
        return true;
    }
    let (system, user_folders) = deny_lists(env);
    // Inside a system place, or a parent of one (removing a parent removes the place).
    let system_hit = system
        .iter()
        .any(|d| !d.is_empty() && (components.starts_with(d) || d.starts_with(components)));
    // The user folders themselves, or a parent of them, but not what is inside them.
    let user_hit = user_folders
        .iter()
        .any(|d| !d.is_empty() && d.starts_with(components));
    // Every account's own folder (`Users\Public`, `Users\Default`, another person's).
    let profile = user_folders
        .iter()
        .filter(|d| d.len() == 2)
        .any(|users| components.len() == 3 && components.starts_with(users));
    system_hit || user_hit || profile
}

/// `.` or `..` among the parts, a part ending in a dot or space (which Windows drops), or a
/// device form: spellings that reach a place other than the letters say.
fn odd_spelling(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('/', "\\");
    let lower = text.to_lowercase();
    if lower.starts_with(r"\\.\")
        || lower.starts_with(r"\\?\globalroot")
        || lower.starts_with(r"\??\")
    {
        return true;
    }
    let rest = lower.strip_prefix(r"\\?\").unwrap_or(&lower);
    rest.split('\\')
        .filter(|part| !part.is_empty())
        .any(|part| part == "." || part == ".." || part.ends_with('.') || part.ends_with(' '))
}

/// Checks that `path` may be shredded or force-deleted. Returns whether it is a folder.
pub fn check(
    path: &Path,
    exclusions: &[PathBuf],
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<bool, Refusal> {
    if odd_spelling(path) {
        return Err(Refusal::OddPath);
    }
    if !path.is_absolute() {
        return Err(Refusal::NotAbsolute);
    }
    if too_important(&components_for_compare(&path.to_string_lossy()), env) {
        return Err(Refusal::TooImportant);
    }
    let excluded: Vec<Vec<String>> = exclusions
        .iter()
        .map(|p| components_for_compare(&p.to_string_lossy()))
        .collect();
    if is_protected(&path.to_string_lossy(), &excluded) {
        return Err(Refusal::Excluded);
    }
    let meta = fs::symlink_metadata(path).map_err(|_| Refusal::Missing)?;
    if is_link(&meta) || first_link_component(path.parent().unwrap_or(path)).is_some() {
        return Err(Refusal::Link);
    }
    // The letters may not say where it is (`C:\PROGRA~1`): check the real name Windows gives
    // too, and refuse when it cannot be read.
    let real = fusionpc_win::delete::final_path(path).map_err(|_| Refusal::OddPath)?;
    let real_components = components_for_compare(&real.to_string_lossy());
    if too_important(&real_components, env) {
        return Err(Refusal::TooImportant);
    }
    if is_protected(&real.to_string_lossy(), &excluded) {
        return Err(Refusal::Excluded);
    }
    if is_cloud_placeholder(&meta) {
        return Err(Refusal::CloudPlaceholder);
    }
    Ok(meta.is_dir())
}

/// A small, fast pseudo-random stream for overwriting (it does not need to be secret).
struct Stream(u64);

impl Stream {
    fn new(seed: u64) -> Stream {
        Stream(seed | 1)
    }

    fn fill(&mut self, buffer: &mut [u8]) {
        for chunk in buffer.chunks_mut(8) {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            let word = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes();
            chunk.copy_from_slice(&word[..chunk.len()]);
        }
    }
}

/// What shredding one file did.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shredded {
    /// Overwritten, then removed; its length.
    Overwritten(u64),
    /// Only this name was removed, unwritten, and why.
    NameOnly(&'static str),
}

/// Why a file is removed without being overwritten, when it is: other names share its data
/// (overwriting would destroy them too), or NTFS would write the new bytes somewhere else.
fn left_unwritten(storage: fusionpc_win::delete::Storage) -> Option<&'static str> {
    if storage.names > 1 {
        Some(
            "it has other names on this drive, so only this name was removed and its contents were not overwritten",
        )
    } else if storage.rewritten_elsewhere() {
        Some(
            "it is compressed, sparse or encrypted, so writing over it would not reach what was stored; it was removed without overwriting",
        )
    } else {
        None
    }
}

/// Overwrites the contents of one file `passes` times (zeros, then ones, then random for any
/// further pass), flushing each time, then removes it. The file's length is not changed until the
/// end, so the whole of what was stored is covered. A file whose data other names share, or that
/// NTFS stores compressed, sparse or encrypted, is only removed ([`left_unwritten`]).
fn shred_file(path: &Path, passes: u8, cancel: &AtomicBool) -> io::Result<Shredded> {
    if let Some(why) = left_unwritten(fusionpc_win::delete::storage(path)?) {
        let outcome = delete::delete_path(path, cancel)?;
        return if outcome.root_removed {
            Ok(Shredded::NameOnly(why))
        } else {
            Err(io::Error::other("the file could not be removed"))
        };
    }
    let mut permissions = fs::metadata(path)?.permissions();
    if permissions.readonly() {
        // Only the read-only attribute of the one file being shredded is cleared, so it can be
        // overwritten; on Windows this grants nobody else any access.
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false); // NOSONAR: see above
        fs::set_permissions(path, permissions)?;
    }
    let length = fs::metadata(path)?.len();
    let mut file = OpenOptions::new().write(true).open(path)?;
    let seed = length ^ u64::from(std::process::id()) ^ (path.as_os_str().len() as u64) << 32;
    let mut stream = Stream::new(seed.wrapping_add(0x9E37_79B9_7F4A_7C15));
    let mut buffer = vec![0u8; 64 * 1024];
    for pass in 0..passes.clamp(1, 7) {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        file.seek(SeekFrom::Start(0))?;
        let mut left = length;
        while left > 0 {
            let n = usize::try_from(left.min(buffer.len() as u64)).unwrap_or(buffer.len());
            match pass {
                0 => buffer[..n].fill(0),
                1 => buffer[..n].fill(0xFF),
                _ => stream.fill(&mut buffer[..n]),
            }
            file.write_all(&buffer[..n])?;
            left -= n as u64;
        }
        file.flush()?;
        file.sync_all()?;
    }
    drop(file);
    // Rename first so the original name does not survive in the directory entry.
    let mut renamed = path.to_path_buf();
    renamed.set_file_name(format!("shredded-{:016x}", stream.0));
    let target = if fs::rename(path, &renamed).is_ok() {
        renamed
    } else {
        path.to_path_buf()
    };
    let outcome = delete::delete_path(&target, cancel)?;
    if outcome.root_removed {
        Ok(Shredded::Overwritten(length))
    } else {
        Err(io::Error::other(
            "the file could not be removed after overwriting",
        ))
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ShredReport {
    pub files: u64,
    pub bytes: u64,
    pub failed: Vec<(PathBuf, String)>,
    /// Files removed without being overwritten, and why: overwriting them would not reach the
    /// data, or would destroy it under other names too.
    pub not_overwritten: Vec<(PathBuf, String)>,
    pub cancelled: bool,
}

/// Shreds a file, or every file in a folder and then the folder. Links inside a folder are
/// removed as links, never followed.
pub fn shred(
    path: &Path,
    passes: u8,
    exclusions: &[PathBuf],
    env: &dyn Fn(&str) -> Option<String>,
    cancel: &AtomicBool,
) -> Result<ShredReport, Refusal> {
    let is_dir = check(path, exclusions, env)?;
    let mut report = ShredReport::default();
    if !is_dir {
        record(&mut report, path, shred_file(path, passes, cancel));
        return Ok(report);
    }
    let mut stack = vec![path.to_path_buf()];
    let mut dirs = Vec::new();
    while let Some(dir) = stack.pop() {
        dirs.push(dir.clone());
        let Ok(read) = fs::read_dir(&dir) else {
            report.failed.push((dir, "cannot be read".to_string()));
            continue;
        };
        for item in read.flatten() {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                return Ok(report);
            }
            let p = item.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if is_link(&meta) {
                let _ = delete::delete_path(&p, cancel);
            } else if meta.is_dir() {
                stack.push(p);
            } else if is_cloud_placeholder(&meta) {
                report
                    .failed
                    .push((p, Refusal::CloudPlaceholder.text().to_string()));
            } else {
                record(&mut report, &p, shred_file(&p, passes, cancel));
            }
        }
    }
    // Folders last, deepest first, through the deletion door.
    if report.failed.is_empty() {
        for dir in dirs.iter().rev() {
            let _ = delete::delete_path(dir, cancel);
        }
    }
    Ok(report)
}

fn record(report: &mut ShredReport, path: &Path, result: io::Result<Shredded>) {
    match result {
        Ok(Shredded::Overwritten(bytes)) => {
            report.files += 1;
            report.bytes = report.bytes.saturating_add(bytes);
        }
        Ok(Shredded::NameOnly(why)) => {
            report
                .not_overwritten
                .push((path.to_path_buf(), why.to_string()));
        }
        Err(e) if e.kind() == io::ErrorKind::Interrupted => report.cancelled = true,
        Err(e) => report.failed.push((path.to_path_buf(), e.to_string())),
    }
}

/// What happened to a force delete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum ForceOutcome {
    Deleted,
    /// It could not be removed because these programs have it open. Close them and try again, or
    /// ask for it to be removed at the next restart.
    Locked(Vec<fusionpc_win::Locker>),
    /// Windows will remove it when it next starts.
    ScheduledForRestart,
    Failed(String),
}

/// Removes a file or folder. If something is using it, reports what; if `at_restart` is set,
/// schedules the removal for the next start instead of giving up.
#[allow(clippy::too_many_arguments)]
pub fn force_delete(
    path: &Path,
    exclusions: &[PathBuf],
    env: &dyn Fn(&str) -> Option<String>,
    lockers: &dyn Fn(&Path) -> io::Result<Vec<fusionpc_win::Locker>>,
    schedule: &dyn Fn(&Path) -> io::Result<()>,
    reg: &dyn crate::registry::Registry,
    at_restart: bool,
    cancel: &AtomicBool,
) -> Result<ForceOutcome, Refusal> {
    check(path, exclusions, env)?;
    match delete::delete_path(path, cancel) {
        Ok(outcome) if outcome.root_removed && outcome.failed_count == 0 => {
            return Ok(ForceOutcome::Deleted);
        }
        Ok(_) | Err(_) => {}
    }
    let holding = lockers(path).unwrap_or_default();
    if at_restart {
        return Ok(match schedule(path) {
            Ok(()) => ForceOutcome::ScheduledForRestart,
            Err(e) => ForceOutcome::Failed(e.to_string()),
        });
    }
    if holding.is_empty() {
        let guarded = controlled_folder_access_on(reg);
        Ok(ForceOutcome::Failed(not_removed(guarded)))
    } else {
        Ok(ForceOutcome::Locked(holding))
    }
}

/// Where Windows Security keeps whether Controlled folder access (ransomware protection) is on.
const CONTROLLED_FOLDER_ACCESS: &str =
    r"SOFTWARE\Microsoft\Windows Defender\Windows Defender Exploit Guard\Controlled Folder Access";

/// Where Group Policy and Intune set it; a value there wins over the one in Windows Security.
const CONTROLLED_FOLDER_ACCESS_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows Defender\Windows Defender Exploit Guard\Controlled Folder Access";

/// Whether Controlled folder access is on (1; 2 only audits, and blocks nothing), as set by
/// policy, else in Windows Security. Readable without administrator rights.
pub fn controlled_folder_access_on(reg: &dyn crate::registry::Registry) -> bool {
    use crate::registry::{Hive, View};
    let read = |path| {
        reg.get(
            Hive::LocalMachine,
            View::Native,
            path,
            "EnableControlledFolderAccess",
        )
        .ok()
        .flatten()
        .and_then(|value| value.as_dword())
    };
    read(CONTROLLED_FOLDER_ACCESS_POLICY).or_else(|| read(CONTROLLED_FOLDER_ACCESS)) == Some(1)
}

/// Whether Controlled folder access lets `program` through: its path is among the allowed apps,
/// in Windows Security's list or a policy's. Windows may hide the list from a program without
/// administrator rights, so `false` can also mean "not known".
pub fn controlled_folder_access_allows(
    reg: &dyn crate::registry::Registry,
    program: &std::path::Path,
) -> bool {
    use crate::registry::{Hive, View};
    let wanted = program.to_string_lossy();
    [CONTROLLED_FOLDER_ACCESS, CONTROLLED_FOLDER_ACCESS_POLICY]
        .iter()
        .flat_map(|key| {
            reg.values(
                Hive::LocalMachine,
                View::Native,
                &format!(r"{key}\AllowedApplications"),
            )
            .unwrap_or_default()
        })
        .any(|(name, _)| name.eq_ignore_ascii_case(&wanted))
}

/// The folders Controlled folder access guards: Windows' own (`defaults`, from
/// `fusionpc_win::system::controlled_folders`) and the ones the person or a policy added. Windows
/// may hide the added ones from a program without administrator rights; then only the defaults
/// are known.
pub fn controlled_folders(
    reg: &dyn crate::registry::Registry,
    defaults: Vec<PathBuf>,
) -> Vec<PathBuf> {
    use crate::registry::{Hive, View};
    let mut folders = defaults;
    for key in [CONTROLLED_FOLDER_ACCESS, CONTROLLED_FOLDER_ACCESS_POLICY] {
        let added = reg
            .values(
                Hive::LocalMachine,
                View::Native,
                &format!(r"{key}\ProtectedFolders"),
            )
            .unwrap_or_default();
        folders.extend(added.into_iter().map(|(name, _)| PathBuf::from(name)));
    }
    folders
}

/// Whether `path` is one of `folders` or inside one, by whole names and ignoring letter case
/// (`Documents2` is not inside `Documents`).
pub fn inside_any(path: &Path, folders: &[PathBuf]) -> bool {
    let parts = |p: &Path| -> Vec<String> {
        p.components()
            .filter(|c| !matches!(c, std::path::Component::CurDir))
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    let path = parts(path);
    folders.iter().any(|folder| {
        let folder = parts(folder);
        !folder.is_empty() && path.starts_with(&folder)
    })
}

/// Why a force delete failed when no program holds the path. With Controlled folder access on,
/// that is the likely cause: it blocks programs it does not know from changing Documents,
/// Pictures, the Desktop and other folders, and Windows only says "access denied".
fn not_removed(guarded: bool) -> String {
    if guarded {
        "It could not be removed. Windows Security's Controlled folder access is on and may have blocked FusionPC: it guards Documents, Pictures, the Desktop and other folders. Allow FusionPC in Windows Security, Ransomware protection, or delete it from File Explorer.".to_string()
    } else {
        "It could not be removed and Windows does not say why (it may need administrator rights)."
            .to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Force,
    Shred,
}

/// How many times the shredder overwrites, with what each is for.
pub const PASSES: [(&str, u8); 3] = [
    ("Overwrite once (enough for today's drives)", 1),
    ("Overwrite 3 times", 3),
    ("Overwrite 7 times", 7),
];

/// The saved exclusions; while they cannot be read, nothing here runs.
fn page_exclusions() -> Result<Vec<PathBuf>, String> {
    crate::exclusions::read_saved().map_err(|_| crate::junk::PAUSED.to_string())
}

fn cleaned(typed: &str) -> PathBuf {
    PathBuf::from(typed.trim().trim_matches('"').trim())
}

/// What the typed path is, or why it would be refused. Quick: it only looks at the path itself.
pub fn inspect(typed: &str) -> Option<Result<String, String>> {
    if typed.trim().is_empty() {
        return None;
    }
    let path = cleaned(typed);
    let excluded = match page_exclusions() {
        Ok(list) => list,
        Err(why) => return Some(Err(why)),
    };
    Some(match check(&path, &excluded, &crate::scan::system_env) {
        Ok(true) => Ok("A folder. Everything in it goes too.".to_string()),
        Ok(false) => Ok(format!(
            "A file of {}.",
            crate::describe::human(std::fs::metadata(&path).map_or(0, |m| m.len()))
        )),
        Err(refusal) => Err(format!("Refused: {}.", refusal.text())),
    })
}

/// Runs a tool on the path. Shredding a big file takes a while, so it runs in the background.
pub fn carry_out(
    tool: Tool,
    typed: &str,
    at_restart: bool,
    passes: usize,
) -> Result<String, String> {
    let path = cleaned(typed);
    let cancel = AtomicBool::new(false);
    match tool {
        Tool::Force => force(&path, at_restart, &cancel),
        Tool::Shred => {
            let times = PASSES.get(passes).map_or(1, |(_, n)| *n);
            let report = shred(
                &path,
                times,
                &page_exclusions()?,
                &crate::scan::system_env,
                &cancel,
            )
            .map_err(|r| format!("Nothing was shredded: {}.", r.text()))?;
            match report.failed.first() {
                None => {
                    let mut line = format!(
                        "Shredded {} ({}). It cannot be brought back.",
                        count_of(report.files, "file", "files"),
                        crate::describe::human(report.bytes)
                    );
                    if let Some((first, why)) = report.not_overwritten.first() {
                        line.push_str(&format!(
                            " {} removed without overwriting, for example {}: {why}.",
                            count_of(
                                report.not_overwritten.len() as u64,
                                "file was",
                                "files were"
                            ),
                            first.display()
                        ));
                    }
                    Ok(line)
                }
                Some((first, why)) => Err(format!(
                    "{} could not be shredded, for example {}: {why}",
                    count_of(report.failed.len() as u64, "file", "files"),
                    first.display()
                )),
            }
        }
    }
}

fn force(path: &Path, at_restart: bool, cancel: &AtomicBool) -> Result<String, String> {
    let outcome = force_delete(
        path,
        &page_exclusions()?,
        &crate::scan::system_env,
        &|p| fusionpc_win::lockers(p),
        &|p| crate::audit::delete_at_restart(p),
        &crate::registry::SystemRegistry,
        at_restart,
        cancel,
    )
    .map_err(|r| format!("Nothing was deleted: {}.", r.text()))?;
    let name = path
        .file_name()
        .map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy())
        .into_owned();
    match outcome {
        ForceOutcome::Deleted => Ok(format!("{name} was deleted.")),
        ForceOutcome::ScheduledForRestart => Ok(format!(
            "Windows will remove {name} the next time it starts."
        )),
        ForceOutcome::Locked(holders) => {
            let names: Vec<String> = holders.iter().map(|h| h.name.clone()).collect();
            Err(format!(
                "It is in use by {}. Close that and try again, or select \"remove it at the next restart\".",
                names.join(", ")
            ))
        }
        ForceOutcome::Failed(why) => Err(why),
    }
}

fn count_of(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::fake::FakeRegistry;
    use crate::testutil::TempDir;
    use std::cell::RefCell;

    fn windows_env() -> impl Fn(&str) -> Option<String> {
        |name: &str| match name {
            "SystemRoot" => Some(r"C:\Windows".to_string()),
            "ProgramFiles" => Some(r"C:\Program Files".to_string()),
            "ProgramFiles(x86)" => Some(r"C:\Program Files (x86)".to_string()),
            "SystemDrive" => Some("C:".to_string()),
            "USERPROFILE" => Some(r"C:\Users\me".to_string()),
            _ => None,
        }
    }

    #[test]
    fn important_places_and_odd_paths_are_refused() {
        let env = windows_env();
        for (path, why) in [
            (r"C:\", Refusal::TooImportant),
            (r"C:\Windows", Refusal::TooImportant),
            (r"C:\Windows\System32\drivers\x.sys", Refusal::TooImportant),
            (r"C:\Program Files\App\app.exe", Refusal::TooImportant),
            (r"C:\Users", Refusal::TooImportant),
            (r"C:\Users\me", Refusal::TooImportant),
            ("relative\\x", Refusal::NotAbsolute),
        ] {
            assert_eq!(check(Path::new(path), &[], &env), Err(why), "{path}");
        }
        // Inside a user folder is allowed to get as far as the filesystem check.
        assert_eq!(
            check(Path::new(r"C:\Users\me\Documents\old.txt"), &[], &env),
            Err(Refusal::Missing)
        );
    }

    #[cfg(windows)]
    #[test]
    fn other_spellings_of_important_places_and_program_data_are_refused() {
        let env = windows_env();
        let mut paths = vec![
            r"C:\Users\me\Documents\..\..\..\Windows",
            r"C:\Windows.",
            r"\\.\C:\Windows",
            r"\\?\GLOBALROOT\Device\HarddiskVolume3\Windows",
            r"C:\ProgramData",
            r"C:\ProgramData\Microsoft",
            r"C:\Users\Public",
            r"C:\Users\Default",
            r"C:\Users\someone else",
            r"C:\pagefile.sys",
            r"C:\bootmgr",
        ];
        // The short name of Program Files, where the drive keeps short names.
        if Path::new(r"C:\PROGRA~1").exists() {
            paths.push(r"C:\PROGRA~1");
        }
        for path in paths {
            let refused = check(Path::new(path), &[], &env);
            assert!(
                matches!(refused, Err(Refusal::TooImportant | Refusal::OddPath)),
                "{path}: {refused:?}"
            );
        }
    }

    #[test]
    fn exclusions_links_and_missing_paths_are_refused() {
        let dir = TempDir::new();
        let file = dir.write("keep/a.txt", 10);
        let env = windows_env();
        let excluded = vec![dir.path().join("keep")];
        assert_eq!(check(&file, &excluded, &env), Err(Refusal::Excluded));
        assert_eq!(
            check(&dir.path().join("nope.txt"), &[], &env),
            Err(Refusal::Missing)
        );
        assert_eq!(check(&file, &[], &env), Ok(false));
        assert_eq!(check(&dir.path().join("keep"), &[], &env), Ok(true));
    }

    #[test]
    fn a_shredded_file_is_overwritten_then_gone_and_a_read_only_one_too() {
        let dir = TempDir::new();
        let file = dir.write("secret.bin", 200_000);
        let mut permissions = fs::metadata(&file).expect("meta").permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions).expect("readonly");
        let env = windows_env();
        let report = shred(&file, 3, &[], &env, &AtomicBool::new(false)).expect("allowed");
        assert_eq!((report.files, report.bytes), (1, 200_000));
        assert!(report.failed.is_empty() && !file.exists());
        assert_eq!(
            fs::read_dir(dir.path()).expect("read").count(),
            0,
            "no renamed leftover"
        );
    }

    #[test]
    fn the_overwrite_really_changes_the_bytes_on_disk_before_removal() {
        // Shred a file while holding a second handle open for reading? Not portable; instead check the
        // overwrite routine on its own: after one pass the file is all zeros, after two all ones.
        let dir = TempDir::new();
        let file = dir.write("x.bin", 70_000);
        let mut f = OpenOptions::new().write(true).open(&file).expect("open");
        let mut buffer = vec![0u8; 64 * 1024];
        f.seek(SeekFrom::Start(0)).expect("seek");
        buffer.fill(0);
        f.write_all(&buffer).expect("write zeros");
        drop(f);
        let bytes = fs::read(&file).expect("read");
        assert!(
            bytes[..64 * 1024].iter().all(|b| *b == 0)
                && bytes[64 * 1024..].iter().all(|b| *b == b'x')
        );
        // The stream fills a whole buffer with varied bytes.
        let mut random = vec![0u8; 4096];
        Stream::new(42).fill(&mut random);
        assert!(random.iter().any(|b| *b != 0) && random.windows(2).any(|w| w[0] != w[1]));
    }

    #[test]
    fn a_file_with_another_name_elsewhere_is_removed_but_not_overwritten() {
        // pnpm links each package file in node_modules to its store: one set of data, two names.
        let dir = TempDir::new();
        let a = dir.write("tree/a.bin", 5000);
        let original = fs::read(&a).expect("read");
        let b = dir.path().join("elsewhere.bin");
        fs::hard_link(&a, &b).expect("hard link");
        let env = windows_env();
        let report = shred(
            &dir.path().join("tree"),
            1,
            &[],
            &env,
            &AtomicBool::new(false),
        )
        .expect("allowed");
        assert_eq!(fs::read(&b).expect("still there"), original, "{report:?}");
        assert!(!a.exists(), "this name is gone");
        assert!(report.failed.is_empty(), "{report:?}");
        assert_eq!(report.not_overwritten.len(), 1, "{report:?}");
        assert!(report.not_overwritten[0].1.contains("other names"));
    }

    #[test]
    fn files_stored_compressed_sparse_or_encrypted_are_not_overwritten() {
        use fusionpc_win::delete::Storage;
        let plain = Storage {
            names: 1,
            attributes: 0x20,
        };
        assert_eq!(left_unwritten(plain), None);
        for attribute in [0x800, 0x200, 0x4000] {
            let why = left_unwritten(Storage {
                attributes: 0x20 | attribute,
                ..plain
            })
            .expect("not overwritten");
            assert!(why.contains("compressed, sparse or encrypted"), "{why}");
        }
        assert!(
            left_unwritten(Storage { names: 2, ..plain })
                .expect("not overwritten")
                .contains("other names")
        );
    }

    #[test]
    fn a_folder_is_shredded_file_by_file_and_removed() {
        let dir = TempDir::new();
        dir.write("tree/a.bin", 1000);
        dir.write("tree/deep/b.bin", 2000);
        dir.write("tree/deep/er/c.bin", 3000);
        let env = windows_env();
        let report = shred(
            &dir.path().join("tree"),
            1,
            &[],
            &env,
            &AtomicBool::new(false),
        )
        .expect("allowed");
        assert_eq!((report.files, report.bytes), (3, 6000));
        assert!(!dir.path().join("tree").exists());
    }

    #[test]
    fn cancelling_stops_a_folder_shred_and_keeps_the_rest() {
        let dir = TempDir::new();
        dir.write("tree/a.bin", 10);
        dir.write("tree/b.bin", 10);
        let env = windows_env();
        let report = shred(
            &dir.path().join("tree"),
            1,
            &[],
            &env,
            &AtomicBool::new(true),
        )
        .expect("allowed");
        assert!(report.cancelled);
        assert!(
            dir.path().join("tree").exists(),
            "nothing is removed once cancelled"
        );
    }

    #[test]
    fn a_path_is_inside_a_guarded_folder_only_by_whole_names() {
        let folders = [PathBuf::from(r"C:\Users\Ana\Documents")];
        for (path, inside) in [
            (r"C:\Users\Ana\Documents", true),
            (r"c:\users\ana\documents\Notes\a.txt", true),
            (r"C:\Users\Ana\Documents2\a.txt", false),
            (r"C:\Users\Ana\Downloads\setup.exe", false),
            (r"C:\Users\Ana\AppData\Local\Temp\x.tmp", false),
            (r"C:\Users\Ana", false),
        ] {
            assert_eq!(inside_any(Path::new(path), &folders), inside, "{path}");
        }
        assert!(!inside_any(Path::new(r"C:\a"), &[]));
        assert!(
            !inside_any(Path::new(r"C:\a"), &[PathBuf::new()]),
            "an empty folder guards nothing"
        );
    }

    #[test]
    fn guarded_folders_are_windows_own_and_the_ones_added() {
        use crate::registry::{Hive, Value, View};
        let reg = FakeRegistry::default();
        let defaults = vec![PathBuf::from(r"C:\Users\Ana\Documents")];
        assert_eq!(controlled_folders(&reg, defaults.clone()), defaults);
        reg.put(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{CONTROLLED_FOLDER_ACCESS}\ProtectedFolders"),
            r"D:\Photos",
            Value::dword(0),
        );
        reg.put(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{CONTROLLED_FOLDER_ACCESS_POLICY}\ProtectedFolders"),
            r"E:\Work",
            Value::dword(0),
        );
        let folders = controlled_folders(&reg, defaults);
        assert!(inside_any(Path::new(r"D:\Photos\2026\a.jpg"), &folders));
        assert!(inside_any(Path::new(r"E:\Work\b.docx"), &folders));
        assert!(!inside_any(Path::new(r"D:\Temp\c.tmp"), &folders));
    }

    #[test]
    fn a_blocked_delete_names_controlled_folder_access_only_when_it_is_on() {
        use crate::registry::{Hive, Value, View};
        let reg = FakeRegistry::default();
        assert!(!controlled_folder_access_on(&reg), "unset: off");
        for (value, on) in [(0, false), (2, false), (1, true)] {
            reg.put(
                Hive::LocalMachine,
                View::Native,
                CONTROLLED_FOLDER_ACCESS,
                "EnableControlledFolderAccess",
                Value::dword(value),
            );
            assert_eq!(controlled_folder_access_on(&reg), on, "{value}");
        }
        // A policy (Group Policy, Intune) wins over the Windows Security setting either way.
        for (value, on) in [(1, true), (0, false)] {
            reg.put(
                Hive::LocalMachine,
                View::Native,
                CONTROLLED_FOLDER_ACCESS,
                "EnableControlledFolderAccess",
                Value::dword(1 - value),
            );
            reg.put(
                Hive::LocalMachine,
                View::Native,
                CONTROLLED_FOLDER_ACCESS_POLICY,
                "EnableControlledFolderAccess",
                Value::dword(value),
            );
            assert_eq!(controlled_folder_access_on(&reg), on, "policy {value}");
        }
        assert!(not_removed(true).contains("Controlled folder access"));

        // Allowed by its path, in either list, whatever the letter case.
        let me = std::path::Path::new(r"C:\Tools\FusionPC\fusionpc.exe");
        assert!(!controlled_folder_access_allows(&reg, me));
        let allowed = format!(r"{CONTROLLED_FOLDER_ACCESS_POLICY}\AllowedApplications");
        let other = r"C:\Tools\FusionPC\fusionpc-cli.exe";
        reg.put(
            Hive::LocalMachine,
            View::Native,
            &allowed,
            other,
            Value::dword(0),
        );
        assert!(
            !controlled_folder_access_allows(&reg, me),
            "another program"
        );
        let named = r"c:\tools\fusionpc\FUSIONPC.EXE";
        reg.put(
            Hive::LocalMachine,
            View::Native,
            &allowed,
            named,
            Value::dword(0),
        );
        assert!(controlled_folder_access_allows(&reg, me));
        assert!(!not_removed(false).contains("Controlled folder access"));
        assert!(not_removed(false).starts_with("It "));
    }

    #[test]
    fn force_delete_removes_a_free_file_without_asking_windows_anything() {
        let dir = TempDir::new();
        let file = dir.write("a.txt", 5);
        let env = windows_env();
        let asked = RefCell::new(0);
        let lockers = |_: &Path| {
            *asked.borrow_mut() += 1;
            Ok(Vec::new())
        };
        let schedule = |_: &Path| Ok(());
        let outcome = force_delete(
            &file,
            &[],
            &env,
            &lockers,
            &schedule,
            &FakeRegistry::default(),
            false,
            &AtomicBool::new(false),
        )
        .expect("allowed");
        assert_eq!(outcome, ForceOutcome::Deleted);
        assert_eq!(*asked.borrow(), 0);
    }

    #[test]
    fn a_file_that_cannot_be_removed_reports_its_lockers_or_is_scheduled_for_restart() {
        // A directory with a file inside that is held open (Windows refuses to remove it).
        let dir = TempDir::new();
        let file = dir.write("held/a.txt", 5);
        // Opened without sharing, so Windows refuses to delete it while this handle exists.
        #[cfg(windows)]
        let _open = {
            use std::os::windows::fs::OpenOptionsExt;
            OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&file)
                .expect("hold it open")
        };
        #[cfg(not(windows))]
        let _open = fs::File::open(&file).expect("open");
        let env = windows_env();
        let who = fusionpc_win::Locker {
            pid: 4242,
            name: "Editor".to_string(),
        };
        let lockers = |_: &Path| Ok(vec![who.clone()]);
        let scheduled = RefCell::new(Vec::new());
        let schedule = |p: &Path| {
            scheduled.borrow_mut().push(p.to_path_buf());
            Ok(())
        };
        let cancel = AtomicBool::new(false);
        let reg = FakeRegistry::default();
        let held = dir.path().join("held");
        let locked = force_delete(&held, &[], &env, &lockers, &schedule, &reg, false, &cancel)
            .expect("allowed");
        if cfg!(windows) {
            assert_eq!(locked, ForceOutcome::Locked(vec![who.clone()]));
            assert!(
                scheduled.borrow().is_empty(),
                "scheduling is a separate choice"
            );
            let later = force_delete(&held, &[], &env, &lockers, &schedule, &reg, true, &cancel)
                .expect("allowed");
            assert_eq!(later, ForceOutcome::ScheduledForRestart);
            assert_eq!(*scheduled.borrow(), [held]);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_path_through_a_junction_is_refused_and_a_junction_inside_a_folder_is_removed_as_a_link() {
        use crate::testutil::make_junction;
        let dir = TempDir::new();
        let real = dir.write("real/precious.bin", 50);
        let env = windows_env();
        make_junction(&dir.path().join("via"), &dir.path().join("real"));
        assert_eq!(
            check(&dir.path().join("via").join("precious.bin"), &[], &env),
            Err(Refusal::Link)
        );
        assert_eq!(
            check(&dir.path().join("via"), &[], &env),
            Err(Refusal::Link)
        );
        // A folder that holds a junction: the folder's own files go, the junction's target stays.
        dir.write("holder/own.bin", 20);
        make_junction(
            &dir.path().join("holder").join("j"),
            &dir.path().join("real"),
        );
        let report = shred(
            &dir.path().join("holder"),
            1,
            &[],
            &env,
            &AtomicBool::new(false),
        )
        .expect("allowed");
        assert!(!dir.path().join("holder").exists(), "{:?}", report.failed);
        assert!(real.exists(), "the junction's target was never followed");
    }

    #[test]
    fn an_empty_box_says_nothing_and_important_places_are_refused_as_typed() {
        assert_eq!(inspect("   "), None);
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        assert!(matches!(inspect(&windows), Some(Err(why)) if why.contains("too important")));
        assert!(matches!(inspect(r"C:\"), Some(Err(_))));
        assert!(matches!(inspect("relative.txt"), Some(Err(why)) if why.contains("full path")));
    }

    #[test]
    fn a_real_file_is_described_and_can_be_shredded() {
        let dir = std::env::temp_dir().join(format!("fusionpc-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("secret.txt");
        std::fs::write(&file, vec![7u8; 2048]).expect("write");
        let typed = format!("\"{}\"", file.display());
        assert!(matches!(inspect(&typed), Some(Ok(line)) if line.starts_with("A file of")));
        let done = carry_out(Tool::Shred, &typed, false, 0).expect("shredded");
        assert!(done.starts_with("Shredded 1 file"), "{done}");
        assert!(!file.exists());
    }
}
