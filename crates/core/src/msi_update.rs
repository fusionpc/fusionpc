//! Updating a program installed for everyone when WinGet cannot, from a FusionPC running as
//! administrator: the case where WinGet, at normal rights, runs a Windows Installer package just
//! for the person and Windows refuses (error 1603).
//!
//! WinGet serves only normal rights, so the package is downloaded as the person, into a folder
//! any program they run can change. Before Windows Installer installs it for everyone, it is
//! copied into a new folder that only administrators can use from the moment it exists, and held
//! open so that nothing can change or replace it. That copy must be:
//! - a Windows Installer package for a product installed for everyone here (its `UpgradeCode`
//!   leads to it);
//! - the version the person reviewed, and newer than the version installed now (never a
//!   downgrade, never the same version again);
//! - signed, validly, by the same publisher as Windows Installer's own copy of the installed
//!   version, which Windows keeps where only administrators can change it.
//!
//! A swapped package cannot pass without its maker's own signature, and an older signed one does
//! not pass the version checks. A product whose installed version is not signed is left to the
//! command a person runs as administrator. Like every update, it cannot be undone by FusionPC;
//! an older version comes from its maker.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use fusionpc_win::msi::Outcome;
use fusionpc_win::net::Signature;

/// Only Windows and administrators may do anything in the folder; nobody else may even read it.
const FOLDER_SDDL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// What a successful install that still needs a restart says (Windows Installer 3010).
pub const RESTART_TO_FINISH: &str = "Installed for everyone; restart Windows to finish the update.";

/// Whether a package signed as `new` may update a product whose installed versions Windows keeps
/// copies of signed as `installed`: `new` must be valid and from the same publisher (the
/// certificate's full subject) as one of them. The reason in plain words when not.
pub fn same_maker(new: &Signature, installed: &[Signature]) -> Result<(), String> {
    let (new_signer, subject) = match new {
        Signature::Valid { signer, subject } => (signer, subject),
        Signature::Unsigned => return Err("the downloaded package is not signed".into()),
        Signature::Untrusted { code } => {
            return Err(format!(
                "Windows does not trust the downloaded package's signature (0x{code:08X})"
            ));
        }
    };
    if installed.is_empty() {
        return Err("the program is not installed for everyone on this PC".into());
    }
    if installed
        .iter()
        .any(|s| matches!(s, Signature::Valid { subject: s, .. } if s == subject))
    {
        return Ok(());
    }
    let signers: Vec<&str> = installed
        .iter()
        .filter_map(|s| match s {
            Signature::Valid { signer, .. } => Some(signer.as_str()),
            _ => None,
        })
        .collect();
    if signers.is_empty() {
        return Err(
            "the version installed now is not signed, so FusionPC cannot tell that the \
                    download comes from the same maker"
                .into(),
        );
    }
    Err(format!(
        "the download is signed by {new_signer}, not by {}, who signed the version installed now",
        signers.join(" or ")
    ))
}

/// A version as Windows Installer compares it: its first three numbers (major, minor, build), a
/// missing one counting as 0 and a fourth ignored. `None` for anything but numbers and dots.
fn installer_version(text: &str) -> Option<[u32; 3]> {
    let mut parts = [0u32; 3];
    let mut count = 0;
    for part in text.trim().split('.') {
        let number: u32 = part.parse().ok()?;
        if let Some(slot) = parts.get_mut(count) {
            *slot = number;
        }
        count += 1;
    }
    (1..=4).contains(&count).then_some(parts)
}

/// Whether the package's `ProductVersion` `package` is the version `reviewed` the person saw
/// (as WinGet writes it), and newer than every version in `installed`. The reason when not.
pub fn right_version(reviewed: &str, package: &str, installed: &[String]) -> Result<(), String> {
    let (Some(wanted), Some(got)) = (installer_version(reviewed), installer_version(package))
    else {
        return Err(format!(
            "the package's version {package} cannot be matched to version {reviewed}"
        ));
    };
    if wanted != got {
        return Err(format!(
            "the package is version {package}, not version {reviewed}, which was reviewed"
        ));
    }
    for now in installed {
        match installer_version(now) {
            Some(now_parts) if got > now_parts => {}
            _ => {
                return Err(format!(
                    "the package's version {package} is not newer than version {now}, \
                     installed now"
                ));
            }
        }
    }
    Ok(())
}

/// Installs the package `downloaded`, version `reviewed`, for everyone, after the checks above.
/// Needs an administrator. The error says why in plain words; nothing was changed when it comes
/// before the install itself. A restart still needed is an error too ([`RESTART_TO_FINISH`]), so
/// nobody takes a pending update for a finished one.
pub fn install_for_everyone(downloaded: &Path, reviewed: &str) -> Result<(), String> {
    let program_data = fusionpc_win::system::program_data_folder()
        .map_err(|e| format!("Windows would not say where ProgramData is: {e}"))?;
    install_in(&program_data, FOLDER_SDDL, downloaded, reviewed)
}

/// [`install_for_everyone`], with its new folder made in `base` with the permissions `sddl`.
fn install_in(base: &Path, sddl: &str, downloaded: &Path, reviewed: &str) -> Result<(), String> {
    let folder = new_protected_folder(base, sddl)?;
    let copy = folder.join("package.msi");
    let result = std::fs::copy(downloaded, &copy)
        .map_err(|e| format!("could not copy the package: {e}"))
        .and_then(|_| locked(&copy))
        .and_then(|held| {
            let outcome = check_and_install(&copy, reviewed);
            drop(held);
            outcome
        });
    let _ = crate::delete::delete_path(&folder, &AtomicBool::new(false));
    match result? {
        Outcome::Done => Ok(()),
        Outcome::RestartNeeded => Err(RESTART_TO_FINISH.into()),
    }
}

/// A new folder `<base>\FusionPC-update-<n>` (`base` is ProgramData), made with `sddl` from the
/// moment it exists. ProgramData itself is Windows' and cannot be swapped; a name already taken
/// (by anyone, or a link) is never used.
fn new_protected_folder(program_data: &Path, sddl: &str) -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut last = None;
    for attempt in 0..8u32 {
        let folder = program_data.join(format!(
            "FusionPC-update-{}-{stamp}-{attempt}",
            std::process::id()
        ));
        match fusionpc_win::security::create_folder_with_permissions(&folder, sddl) {
            Ok(()) => return Ok(folder),
            Err(e) => last = Some(e),
        }
    }
    Err(format!(
        "could not make a folder only administrators can use: {}",
        last.map_or_else(String::new, |e| e.to_string())
    ))
}

/// Opens `path` so that, while the handle lives, nothing can write, rename or remove it; others
/// (the signature check, Windows Installer) may still read it.
fn locked(path: &Path) -> Result<std::fs::File, String> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    options
        .open(path)
        .map_err(|e| format!("could not hold the package's copy: {e}"))
}

fn check_and_install(copy: &Path, reviewed: &str) -> Result<Outcome, String> {
    let not_a_package =
        |e: std::io::Error| format!("the download is not a Windows Installer package: {e}");
    let code = fusionpc_win::msi::upgrade_code(copy)
        .map_err(not_a_package)?
        .ok_or("the package does not say which product it updates")?;
    let version = fusionpc_win::msi::product_version(copy)
        .map_err(not_a_package)?
        .ok_or("the package does not say its version")?;
    let installed = fusionpc_win::msi::installed_for_everyone(&code);
    if installed.is_empty() {
        return Err("the program is not installed for everyone on this PC".into());
    }
    let installed_versions: Vec<String> = installed.iter().map(|i| i.version.clone()).collect();
    right_version(reviewed, &version, &installed_versions)?;
    let signature = fusionpc_win::net::signature(copy)
        .map_err(|e| format!("could not check its signature: {e}"))?;
    let installed_signatures: Vec<Signature> = installed
        .iter()
        .filter_map(|i| fusionpc_win::net::signature(&i.cached_package).ok())
        .collect();
    same_maker(&signature, &installed_signatures)?;
    fusionpc_win::msi::install_for_everyone(copy).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid(signer: &str, subject: &str) -> Signature {
        Signature::Valid {
            signer: signer.into(),
            subject: subject.into(),
        }
    }

    #[test]
    fn only_a_valid_package_from_the_installed_versions_maker_may_update_it() {
        let vlc = valid("VideoLAN", "C=FR, L=Paris, O=VideoLAN, CN=VideoLAN");
        // The same maker, as Windows' copy of the installed version is signed.
        assert_eq!(same_maker(&vlc, std::slice::from_ref(&vlc)), Ok(()));
        assert_eq!(
            same_maker(&vlc, &[Signature::Unsigned, vlc.clone()]),
            Ok(())
        );
        // Signed by someone else, even with the same name but another subject.
        let other = valid("VideoLAN", "C=US, O=Someone, CN=VideoLAN");
        let refused = same_maker(&other, std::slice::from_ref(&vlc)).unwrap_err();
        assert!(refused.contains("not by VideoLAN"), "{refused}");
        // Not signed, or not trusted.
        assert!(same_maker(&Signature::Unsigned, std::slice::from_ref(&vlc)).is_err());
        assert!(
            same_maker(
                &Signature::Untrusted { code: -1 },
                std::slice::from_ref(&vlc)
            )
            .is_err()
        );
        // The installed version not signed: nothing to compare with.
        let unsigned = same_maker(&vlc, &[Signature::Unsigned]).unwrap_err();
        assert!(unsigned.contains("not signed"), "{unsigned}");
        // Not installed for everyone.
        let none = same_maker(&vlc, &[]).unwrap_err();
        assert!(none.contains("not installed for everyone"), "{none}");
    }

    #[test]
    fn only_the_reviewed_version_newer_than_the_installed_one_may_install() {
        let installed = vec!["0.23.2".to_string()];
        assert_eq!(right_version("0.24.0", "0.24.0", &installed), Ok(()));
        // WinGet and Windows Installer write the same version differently.
        assert_eq!(
            right_version("26.07", "26.07.00.0", &["26.06.00.0".into()]),
            Ok(())
        );
        assert_eq!(
            right_version("3.0.25", "3.0.25.0", &["3.0.24.0".into()]),
            Ok(())
        );
        // Another version than the one reviewed, even a newer one.
        let other = right_version("0.24.0", "0.25.0", &installed).unwrap_err();
        assert!(other.contains("not version 0.24.0"), "{other}");
        // The same version again, or an older one: never.
        assert!(right_version("0.23.2", "0.23.2", &installed).is_err());
        assert!(right_version("0.22.0", "0.22.0", &installed).is_err());
        // Windows Installer ignores a fourth number, so it cannot make a version newer.
        assert!(right_version("0.23.2.9", "0.23.2.9", &installed).is_err());
        // Anything but numbers cannot be matched.
        assert!(right_version("1.0-beta", "1.0", &[]).is_err());
        assert!(right_version("1.0", "", &[]).is_err());
        assert!(right_version("1.0", "1.0", &["unknown".into()]).is_err());
    }

    /// Permissions that let the test, at normal rights, clear what it made.
    const OPEN_SDDL: &str = "D:P(A;OICI;FA;;;WD)";

    #[cfg(windows)]
    #[test]
    fn the_copy_goes_into_a_new_folder_that_is_removed_whatever_the_outcome() {
        let base = crate::testutil::TempDir::new();
        let download = crate::testutil::TempDir::new();
        let fake = download.path().join("fake.msi");
        std::fs::write(&fake, b"not a package").expect("written");
        let refused = install_in(base.path(), OPEN_SDDL, &fake, "1.0").unwrap_err();
        assert!(
            refused.contains("not a Windows Installer package"),
            "{refused}"
        );
        // Missing: the copy fails, and nothing is installed.
        let missing = download.path().join("missing.msi");
        let refused = install_in(base.path(), OPEN_SDDL, &missing, "1.0").unwrap_err();
        assert!(refused.contains("could not copy"), "{refused}");
        // Each time a new folder, and none is left behind.
        let left = std::fs::read_dir(base.path()).expect("read").count();
        assert_eq!(left, 0);
        // The download itself is not touched.
        assert!(fake.exists());
        // Permissions Windows cannot read: no folder at all.
        let refused = install_in(base.path(), "O:BA", &fake, "1.0").unwrap_err();
        assert!(refused.contains("could not make a folder"), "{refused}");
    }

    #[test]
    fn a_package_that_is_not_one_installs_nothing() {
        let dir = crate::testutil::TempDir::new();
        let fake = dir.path().join("fake.msi");
        std::fs::write(&fake, b"not a package").expect("written");
        let held = locked(&fake).expect("held");
        // Held: nothing may write or remove it meanwhile.
        #[cfg(windows)]
        assert!(std::fs::OpenOptions::new().write(true).open(&fake).is_err());
        let refused = check_and_install(&fake, "1.0").unwrap_err();
        assert!(
            refused.contains("not a Windows Installer package"),
            "{refused}"
        );
        drop(held);
    }
}
