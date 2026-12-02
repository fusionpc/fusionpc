//! What the About page says: the version, the licence, what FusionPC never does with your data,
//! this PC, and the two folders FusionPC keeps things in, which it can open in Explorer.

use std::path::PathBuf;

/// The licence FusionPC is shared under, shown in full.
pub const LICENSE: &str = include_str!("../../../LICENSE");

/// `%APPDATA%\FusionPC`, where FusionPC keeps settings, exclusions, histories and backups.
pub fn data_folder() -> Option<PathBuf> {
    crate::appsettings::data_dir()
}

/// `%ProgramData%\FusionPC\audit`, where the audit log of everything FusionPC did on this PC is.
pub fn audit_folder() -> Option<PathBuf> {
    crate::audit::dir(&|name| std::env::var(name).ok())
}

/// The two folders FusionPC keeps things in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    /// This account's settings, histories, undo records and backups.
    Yours,
    /// The PC's audit log, shared by every account.
    Audit,
}

/// Opens one of FusionPC's folders in Explorer. The data folder is made first if FusionPC has not
/// written anything yet; the audit folder only exists once something was logged.
pub fn open_folder(folder: Folder) -> Result<(), String> {
    let path = match folder {
        Folder::Yours => data_folder(),
        Folder::Audit => audit_folder(),
    }
    .ok_or("Windows did not say where the folder is")?;
    match folder {
        Folder::Yours => std::fs::create_dir_all(&path).map_err(|e| e.to_string())?,
        Folder::Audit if !path.is_dir() => {
            return Err("Nothing has been logged yet, so the folder is not there.".to_string());
        }
        Folder::Audit => {}
    }
    fusionpc_win::shell_open(&path.to_string_lossy(), "").map_err(|e| e.to_string())
}

/// What the section about FusionPC's folders lists: glyph, title, where, what is in it.
pub fn places() -> Vec<(&'static str, &'static str, String, Folder)> {
    let path = |p: Option<PathBuf>, fallback: &str| {
        p.map_or_else(
            || fallback.to_string(),
            |p| p.to_string_lossy().into_owned(),
        )
    };
    vec![
        (
            "\u{E77B}",
            "Your settings and records",
            format!(
                "{} \u{b7} this account's settings, histories, undo records and backups",
                path(data_folder(), r"%APPDATA%\FusionPC")
            ),
            Folder::Yours,
        ),
        (
            "\u{E9F9}",
            "Audit log of this PC",
            format!(
                "{} \u{b7} everything FusionPC did here; only administrators can change it",
                path(audit_folder(), r"%ProgramData%\FusionPC\audit")
            ),
            Folder::Audit,
        ),
    ]
}

/// The licence's warranty and liability clause in plain words (README.md, "Disclaimer", says the same).
pub const NO_WARRANTY: &str = "FusionPC comes as is, with no warranty. It shows what it will do first and \
     keeps a way back, but you use it at your own risk: its authors are not responsible for lost data, \
     damage to your PC or any other harm. Back up what matters and make a restore point before large \
     changes.";

/// The facts the page lists, as label and value.
pub fn facts(system: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Version", env!("CARGO_PKG_VERSION").to_string()),
        (
            "Licence",
            "MIT: free to use, change and share. The full text is below.".to_string(),
        ),
        ("No warranty", NO_WARRANTY.to_string()),
        (
            "Privacy",
            "No telemetry, no accounts, no ads. Everything FusionPC learns stays on this PC; it asks the internet whether a newer FusionPC exists only when you check for updates, or once a day if you switch that on in About.".to_string(),
        ),
        ("This PC", system.to_string()),
        (
            "Third-party software",
            "Listed with its licences in THIRD-PARTY-NOTICES.md, next to the program.".to_string(),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_facts_name_the_version_licence_and_this_pc() {
        let facts = facts("Windows 11 Pro 25H2");
        assert_eq!(facts[0], ("Version", env!("CARGO_PKG_VERSION").to_string()));
        assert!(
            facts
                .iter()
                .any(|(l, v)| *l == "This PC" && v == "Windows 11 Pro 25H2")
        );
        assert!(LICENSE.starts_with("MIT License"));
        assert!(
            facts
                .iter()
                .any(|(l, v)| *l == "No warranty" && v.contains("at your own risk"))
        );
        assert!(LICENSE.contains(r#"PROVIDED "AS IS", WITHOUT WARRANTY"#));
    }
}
