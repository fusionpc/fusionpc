//! Updating a program installed for everyone when WinGet cannot, from a FusionPC running as
//! administrator: the case where WinGet, at normal rights, runs a Windows Installer package just
//! for the person and Windows refuses (error 1603).
//!
//! WinGet serves only normal rights, so the package is downloaded as the person, into a folder
//! any program they run can change. Before Windows Installer installs it for everyone, it is
//! copied into a folder only administrators can change and held open so that nothing can change
//! or replace it, and that copy must be:
//! - a Windows Installer package for a product installed for everyone here (its `UpgradeCode`
//!   leads to it), and
//! - signed, validly, by the same publisher as Windows Installer's own copy of the installed
//!   version, which Windows keeps where only administrators can change it.
//!
//! A swapped package cannot pass without its maker's own signature. A product whose installed
//! version is not signed is left to the command a person runs as administrator.

use std::io;
use std::path::{Path, PathBuf};

use fusionpc_win::net::Signature;

/// How an install for everyone ended.
pub use fusionpc_win::msi::Outcome;

/// The folder under ProgramData's `FusionPC` the copies are made in.
const FOLDER: &str = "installers";

/// Only Windows and administrators may do anything in the folder; nobody else may even read it.
const FOLDER_SDDL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// Whether a package signed as `new` may update a product whose installed versions Windows keeps
/// copies of signed as `installed`: `new` must be valid and from the same publisher (the
/// certificate's full subject) as one of them. The reason in plain words when not.
pub fn same_maker(new: &Signature, installed: &[Signature]) -> Result<(), String> {
    let subject = match new {
        Signature::Valid { subject, .. } => subject,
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
    let new_signer = match new {
        Signature::Valid { signer, .. } => signer.as_str(),
        _ => "",
    };
    Err(format!(
        "the download is signed by {new_signer}, not by {}, who signed the version installed now",
        signers.join(" or ")
    ))
}

/// Installs the package `downloaded` for everyone, after the checks above. Needs an
/// administrator. The error says why in plain words; nothing was changed when it comes before
/// the install itself.
pub fn install_for_everyone(downloaded: &Path) -> Result<Outcome, String> {
    let program_data = fusionpc_win::system::program_data_folder()
        .map_err(|e| format!("Windows would not say where ProgramData is: {e}"))?;
    let folder = protected_folder(&program_data)
        .map_err(|e| format!("could not prepare a folder only administrators can change: {e}"))?;
    let copy = folder.join(format!(
        "update-{}-{}.msi",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::copy(downloaded, &copy).map_err(|e| format!("could not copy the package: {e}"))?;
    let result = locked(&copy).and_then(|_held| check_and_install(&copy));
    remove_own(&copy);
    result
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

fn check_and_install(copy: &Path) -> Result<Outcome, String> {
    let code = fusionpc_win::msi::upgrade_code(copy)
        .map_err(|e| format!("the download is not a Windows Installer package: {e}"))?
        .ok_or("the package does not say which product it updates")?;
    let installed = fusionpc_win::msi::installed_for_everyone(&code);
    let signature = fusionpc_win::net::signature(copy)
        .map_err(|e| format!("could not check its signature: {e}"))?;
    let installed_signatures: Vec<Signature> = installed
        .iter()
        .filter_map(|i| fusionpc_win::net::signature(&i.cached_package).ok())
        .collect();
    same_maker(&signature, &installed_signatures)?;
    fusionpc_win::msi::install_for_everyone(copy).map_err(|e| e.to_string())
}

/// `ProgramData\FusionPC\installers`, made if needed, with [`FOLDER_SDDL`] and emptied. Neither
/// folder may be a link (Windows follows those when setting permissions or writing).
// Empties only FusionPC's own protected folder, of copies it made itself.
#[allow(clippy::disallowed_methods)]
fn protected_folder(program_data: &Path) -> io::Result<PathBuf> {
    let base = program_data.join("FusionPC");
    let folder = base.join(FOLDER);
    for path in [&base, &folder] {
        if crate::schedule::is_link(path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is a link to another place", path.display()),
            ));
        }
        if !path.is_dir() {
            std::fs::create_dir(path)?;
        }
    }
    fusionpc_win::security::set_folder_permissions(&base, crate::audit::FOLDER_SDDL)?;
    fusionpc_win::security::set_folder_permissions(&folder, FOLDER_SDDL)?;
    for entry in std::fs::read_dir(&folder)?.take(256) {
        let path = entry?.path();
        if path.is_dir() && !crate::schedule::is_link(&path) {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(folder)
}

/// Removes FusionPC's own copy of a package, made by [`install_for_everyone`].
#[allow(clippy::disallowed_methods)]
fn remove_own(copy: &Path) {
    let _ = std::fs::remove_file(copy);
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
    fn a_package_that_is_not_one_installs_nothing() {
        let dir = std::env::temp_dir().join(format!("fusionpc-msi-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch folder");
        let fake = dir.join("fake.msi");
        std::fs::write(&fake, b"not a package").expect("written");
        let held = locked(&fake).expect("held");
        // Held: nothing may write or remove it meanwhile.
        assert!(std::fs::OpenOptions::new().write(true).open(&fake).is_err());
        let refused = check_and_install(&fake).unwrap_err();
        assert!(
            refused.contains("not a Windows Installer package"),
            "{refused}"
        );
        drop(held);
        #[allow(clippy::disallowed_methods)] // test-only cleanup of its own scratch folder
        let _ = std::fs::remove_dir_all(&dir);
    }
}
