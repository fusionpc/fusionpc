//! What a program left behind once its own uninstaller ran, for the person to review: folders
//! and shortcuts named like it, its vendor's folders, registry settings named like it, registry
//! entries pointing into its folder, the browser extensions it registered, and, for a program
//! FusionPC installed, whatever its install record lists that is still there.
//!
//! Each kind goes the way its own page sends it: folders to the Recycle Bin, registry entries
//! through the Registry cleaner's backup, extension entries through the copy Browser extensions
//! keeps, so every removal here can be put back.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::dates::Date;
use crate::extregs::{self, Registration};
use crate::regclean::{self, Issue};
use crate::registry::SystemRegistry;
use crate::scan::system_env;
use crate::uninstall::{self, Program, Why};

/// How sure the review is that an extension entry is the program's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionWhy {
    /// It installs the extension from a file in the program's folder.
    FromItsFolder,
    /// It installs from a store and was written the day the program was installed, as another
    /// program installed that day may have done: to be looked at first.
    SameDay,
}

impl ExtensionWhy {
    /// Whether the person should look before it goes: the review starts with it cleared.
    pub fn check_first(self) -> bool {
        self == ExtensionWhy::SameDay
    }
}

/// Whether a registry entry of the review is surely the program's: settings named like it, or an
/// entry nothing else would look up (components and file types may be shared, so they wait).
pub fn key_is_sure(issue: &Issue) -> bool {
    issue.kind == regclean::Kind::LeftoverKey || issue.risk() == regclean::Risk::Low
}

/// What the review found.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub folders: Vec<(PathBuf, Why)>,
    pub keys: Vec<Issue>,
    pub extensions: Vec<(Registration, ExtensionWhy)>,
    /// Services and scheduled tasks FusionPC's install record lists that are still there: said,
    /// not removed here (the Startup page switches them).
    pub still: Vec<String>,
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty()
            && self.keys.is_empty()
            && self.extensions.is_empty()
            && self.still.is_empty()
    }

    /// What is surely the program's, which the review starts with selected.
    pub fn sure(&self) -> Chosen {
        Chosen {
            folders: self
                .folders
                .iter()
                .filter(|(_, why)| !why.check_first())
                .map(|(path, _)| path.clone())
                .collect(),
            keys: self
                .keys
                .iter()
                .filter(|k| key_is_sure(k))
                .cloned()
                .collect(),
            extensions: self
                .extensions
                .iter()
                .filter(|(_, why)| !why.check_first())
                .map(|(entry, _)| entry.clone())
                .collect(),
        }
    }
}

/// The browser extension entries in `entries` that look like `program`'s: one that installs from
/// a file inside its folder, or one from a store whose key `written` says was written (seconds
/// since 1970) on the day the program says it was installed, `day` turning a time into this
/// PC's day.
pub fn extension_entries(
    program: &Program,
    entries: &[Registration],
    written: &dyn Fn(&Registration) -> Option<u64>,
    day: &dyn Fn(u64) -> Date,
) -> Vec<(Registration, ExtensionWhy)> {
    let installed = Date::parse(&program.installed);
    let mut found = Vec::new();
    for entry in entries {
        let source = entry.source.trim();
        let why = if source.is_empty() {
            None
        } else if !source.contains("://") {
            uninstall::points_into(program, source).then_some(ExtensionWhy::FromItsFolder)
        } else {
            installed
                .filter(|&on| written(entry).map(day) == Some(on))
                .map(|_| ExtensionWhy::SameDay)
        };
        if let Some(why) = why {
            found.push((entry.clone(), why));
        }
    }
    found
}

/// When the key holding `entry` was last written, in seconds since 1970.
fn entry_written(entry: &Registration) -> Option<u64> {
    let key = match &entry.value {
        None => format!(r"{}\{}", entry.key, entry.id),
        Some(_) => entry.key.clone(),
    };
    fusionpc_win::registry::written(entry.hive, entry.view, &key)
        .ok()
        .flatten()
}

fn same_issue(a: &Issue, b: &Issue) -> bool {
    a.hive == b.hive && a.view == b.view && a.key == b.key && a.name == b.name
}

/// Looks on this PC for what `program`, no longer installed, left behind. Reads the registry and
/// folders for a few seconds, so it runs in the background. When FusionPC installed it, its
/// install record is dropped, since the program is gone.
pub fn find(program: &Program) -> Found {
    let reg = SystemRegistry;
    let installed = uninstall::list(&reg, &system_env);
    let mut keys = uninstall::registry_leftovers(&reg, program, false, &installed);
    let dead = regclean::scan(&reg, &system_env, &regclean::disk_exists);
    // Entries that point at files of this program, which are gone now: its startup entry, app
    // path, components, file types and so on.
    for issue in &dead {
        if issue.kind != regclean::Kind::EmptyKey
            && uninstall::points_into(program, &issue.missing)
            && !keys.iter().any(|k| same_issue(k, issue))
        {
            keys.push(issue.clone());
        }
    }
    let mut folders = uninstall::leftovers(program, false, &installed, &system_env);
    for vendor in uninstall::vendor_leftovers(program, &installed, &system_env) {
        if !folders.iter().any(|(path, _)| *path == vendor) {
            folders.push((vendor, Why::Vendor));
        }
    }
    let extensions = extension_entries(
        program,
        &extregs::list(&reg),
        &entry_written,
        &Date::local_seconds,
    );
    let mut still = Vec::new();
    // When FusionPC installed it, its record says exactly what the install created: whatever is
    // still there is surely the program's.
    let record_path = crate::installed::default_path(&system_env);
    let records = record_path
        .as_deref()
        .and_then(|p| crate::installed::load(p).ok())
        .unwrap_or_default();
    if let Some(record) = crate::installed::record_for(&records, &program.key, &program.name) {
        let recorded = crate::installed::paths_still_there(record, &|p| p.exists());
        folders.retain(|(path, _)| !recorded.contains(path));
        folders.extend(recorded.into_iter().map(|path| (path, Why::FullName)));
        for issue in &dead {
            if crate::installed::holds_issue(record, issue)
                && !keys.iter().any(|k| same_issue(k, issue))
            {
                keys.push(issue.clone());
            }
        }
        still = crate::installed::services_and_tasks(record, &reg);
        if let Some(path) = &record_path {
            let _ = crate::installed::forget(path, &record.id);
        }
    }
    Found {
        folders,
        keys,
        extensions,
        still,
    }
}

/// Whether removing `folder` needs administrator rights: Program Files, ProgramData and Windows
/// are the administrators' (a standard user may add files there but not remove another's).
pub fn folder_needs_admin(folder: &Path, env: &dyn Fn(&str) -> Option<String>) -> bool {
    [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "ProgramData",
        "SystemRoot",
    ]
    .iter()
    .filter_map(|name| env(name))
    .any(|root| folder.starts_with(root))
}

/// What the person chose to remove.
#[derive(Debug, Clone, Default)]
pub struct Chosen {
    pub folders: Vec<PathBuf>,
    pub keys: Vec<Issue>,
    pub extensions: Vec<Registration>,
}

/// Removes what was chosen, each kind the way its own page does, and says how each went.
pub fn remove(chosen: &Chosen) -> Vec<Result<String, String>> {
    let mut said = Vec::new();
    for folder in &chosen.folders {
        said.push(
            crate::audit::recycle(folder)
                .map(|()| format!("{} went to the Recycle Bin.", folder.display()))
                .map_err(|e| format!("{} could not be removed: {e}", folder.display())),
        );
    }
    if !chosen.keys.is_empty() {
        match crate::appsettings::data_dir() {
            Some(data) => {
                let report = regclean::fix_kept_safe(
                    &SystemRegistry,
                    &chosen.keys,
                    &regclean::disk_exists,
                    &data.join("registry-backups"),
                    SystemTime::now(),
                );
                for (issue, result) in chosen.keys.iter().zip(&report.results) {
                    said.push(
                        result
                            .as_ref()
                            .map(|()| format!("Removed {} from the registry.", issue.key))
                            .map_err(|why| format!("{} could not be removed: {why}", issue.key)),
                    );
                }
            }
            None => said.push(Err(
                "There is no folder to keep the registry backup in, so nothing was removed from the registry."
                    .to_string(),
            )),
        }
    }
    for entry in &chosen.extensions {
        let place = entry.place();
        said.push(
            extregs::file_for(entry)
                .and_then(|file| extregs::remove(&SystemRegistry, entry, &file, SystemTime::now()))
                .map(|()| format!("Removed the browser extension entry {place}."))
                .map_err(|e| format!("{place} could not be removed: {e}")),
        );
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::Browser;
    use crate::registry::{Hive, View};

    fn program() -> Program {
        Program {
            name: "Avira Security".into(),
            publisher: "Avira".into(),
            installed: "20261101".into(),
            location: Some(PathBuf::from(r"C:\Program Files\Avira\Security")),
            ..Program::default()
        }
    }

    fn entry(id: &str, source: &str) -> Registration {
        Registration {
            browser: Browser::Edge,
            id: id.into(),
            hive: Hive::LocalMachine,
            view: View::Wow32,
            key: r"Software\Microsoft\Edge\Extensions".into(),
            value: None,
            source: source.into(),
            policy: false,
        }
    }

    #[test]
    fn extension_entries_are_the_programs_by_its_folder_or_the_day_it_was_installed() {
        let store = "https://edge.microsoft.com/extensionwebstorebase/v1/crx";
        let entries = [
            entry("fromfolder", r"C:\Program Files\Avira\Security\safe.crx"),
            entry("elsewhere", r"C:\Other\thing.crx"),
            entry("sameday", store),
            entry("otherday", store),
            entry("unknown", store),
        ];
        // Seconds standing for days: 1 is the install day, 2 another.
        let written = |e: &Registration| match e.id.as_str() {
            "sameday" | "fromfolder" | "elsewhere" => Some(1),
            "otherday" => Some(2),
            _ => None,
        };
        let day = |seconds: u64| {
            if seconds == 1 {
                Date::new(2026, 11, 1).expect("a day")
            } else {
                Date::new(2026, 11, 2).expect("a day")
            }
        };
        let found = extension_entries(&program(), &entries, &written, &day);
        let ids: Vec<(&str, ExtensionWhy)> =
            found.iter().map(|(e, why)| (e.id.as_str(), *why)).collect();
        assert_eq!(
            ids,
            [
                ("fromfolder", ExtensionWhy::FromItsFolder),
                ("sameday", ExtensionWhy::SameDay),
            ]
        );
        // Without an install date, only what installs from its folder is the program's.
        let undated = Program {
            installed: String::new(),
            ..program()
        };
        let found = extension_entries(&undated, &entries, &written, &day);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, ExtensionWhy::FromItsFolder);
    }

    #[test]
    fn folders_in_the_administrators_places_need_administrator_rights() {
        let env = |name: &str| match name {
            "ProgramFiles" => Some(r"C:\Program Files".to_string()),
            "ProgramData" => Some(r"C:\ProgramData".to_string()),
            _ => None,
        };
        assert!(folder_needs_admin(
            Path::new(r"C:\Program Files\Avira"),
            &env
        ));
        assert!(folder_needs_admin(Path::new(r"C:\ProgramData\Avira"), &env));
        assert!(!folder_needs_admin(
            Path::new(r"C:\Users\me\AppData\Local\Avira"),
            &env
        ));
    }
}
