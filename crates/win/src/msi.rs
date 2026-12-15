//! Windows Installer (`msi.dll`) for updating a program installed for everyone: what product a
//! package updates (its `UpgradeCode`), which installed products share it and where Windows keeps
//! its own copy of each one's package, and installing a package for everyone on the PC. No
//! `msiexec` or other program is started.

use std::io;
use std::path::{Path, PathBuf};

/// A product installed for everyone on this PC (Windows Installer's machine context).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// Its product code, `{GUID}`.
    pub product_code: String,
    /// Its version, as Windows Installer writes it.
    pub version: String,
    /// Windows Installer's own copy of the package it was installed from, in a folder only
    /// administrators and Windows can change (`C:\Windows\Installer`).
    pub cached_package: PathBuf,
}

/// How an install ended when Windows Installer said it worked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Done.
    Done,
    /// Done; Windows needs a restart to finish (3010).
    RestartNeeded,
}

/// The `UpgradeCode` property of the package at `package`: what identifies the product across its
/// versions. `None` when the package has none.
pub fn upgrade_code(package: &Path) -> io::Result<Option<String>> {
    imp::property(package, "UpgradeCode")
}

/// The `ProductVersion` property of the package at `package`: the version it installs.
pub fn product_version(package: &Path) -> io::Result<Option<String>> {
    imp::property(package, "ProductVersion")
}

/// The products installed for everyone that share `upgrade_code` (normally one: the version
/// installed now).
pub fn installed_for_everyone(upgrade_code: &str) -> Vec<Installed> {
    imp::related(upgrade_code)
}

/// Installs the package at `package` for everyone on this PC, silently, with no restart:
/// `ALLUSERS=1` and `MSIINSTALLPERUSER` empty, so a package that would otherwise install just for
/// the person running it updates the copy installed for everyone. Needs an administrator.
pub fn install_for_everyone(package: &Path) -> io::Result<Outcome> {
    imp::install(package)
}

/// Windows Installer's own words for a result code, for the error a person sees.
pub fn explain(code: u32) -> String {
    match code {
        1602 => "the install was cancelled (Windows Installer 1602)".into(),
        1603 => "the installer failed (Windows Installer 1603)".into(),
        1618 => "another program is being installed; wait for it to finish and try again \
                 (Windows Installer 1618)"
            .into(),
        1619 => "Windows Installer could not open the package (1619)".into(),
        1620 => "the package is not a valid Windows Installer package (1620)".into(),
        1625 | 1643 => "the PC's policy does not allow this install (Windows Installer {code})"
            .replace("{code}", &code.to_string()),
        1638 => "another version of this program is already installed and cannot be updated \
                 from this package (Windows Installer 1638)"
            .into(),
        _ => format!("Windows Installer error {code}"),
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::{Installed, Outcome, explain};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
        INSTALLPROPERTY_LOCALPACKAGE, INSTALLPROPERTY_VERSIONSTRING, INSTALLUILEVEL_NONE,
        MSIDBOPEN_READONLY, MSIHANDLE, MSIINSTALLCONTEXT_MACHINE, MsiCloseHandle,
        MsiDatabaseOpenViewW, MsiEnumRelatedProductsW, MsiGetProductInfoExW, MsiInstallProductW,
        MsiOpenDatabaseW, MsiRecordGetStringW, MsiSetInternalUI, MsiViewExecute, MsiViewFetch,
    };

    const ERROR_SUCCESS: u32 = 0;
    const ERROR_MORE_DATA: u32 = 234;
    const ERROR_NO_MORE_ITEMS: u32 = 259;
    const ERROR_SUCCESS_REBOOT_REQUIRED: u32 = 3010;
    /// A product code is a GUID in braces: 38 characters.
    const GUID_LEN: usize = 38;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn wide_path(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn fail(what: &str, code: u32) -> io::Error {
        io::Error::other(format!("{what}: {}", explain(code)))
    }

    /// Closes a Windows Installer handle when dropped.
    struct Handle(MSIHANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: the handle came from Windows Installer and is closed once.
                unsafe { MsiCloseHandle(self.0) };
            }
        }
    }

    pub fn property(package: &Path, name: &str) -> io::Result<Option<String>> {
        let path_w = wide_path(package);
        let mut database = Handle(0);
        // SAFETY: `path_w` is zero-terminated and outlives the call; read-only is asked for; the
        // handle is written to `database.0`.
        let status =
            unsafe { MsiOpenDatabaseW(path_w.as_ptr(), MSIDBOPEN_READONLY, &mut database.0) };
        if status != ERROR_SUCCESS {
            return Err(fail("Windows Installer could not open the package", status));
        }
        // `name` is one of FusionPC's own constants, never input; it is checked anyway.
        if !name.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(io::Error::other("not a property name"));
        }
        let query = wide(&format!(
            "SELECT `Value` FROM `Property` WHERE `Property` = '{name}'"
        ));
        let mut view = Handle(0);
        // SAFETY: the database handle is open; `query` is zero-terminated and outlives the call.
        let status = unsafe { MsiDatabaseOpenViewW(database.0, query.as_ptr(), &mut view.0) };
        if status != ERROR_SUCCESS {
            return Err(fail("Windows Installer could not read the package", status));
        }
        // SAFETY: the view handle is open; no parameters are bound.
        let status = unsafe { MsiViewExecute(view.0, 0) };
        if status != ERROR_SUCCESS {
            return Err(fail("Windows Installer could not read the package", status));
        }
        let mut record = Handle(0);
        // SAFETY: the view was executed; the record handle is written to `record.0`.
        let status = unsafe { MsiViewFetch(view.0, &mut record.0) };
        if status == ERROR_NO_MORE_ITEMS {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(fail("Windows Installer could not read the package", status));
        }
        let mut buffer = vec![0u16; 64];
        loop {
            let mut length = (buffer.len() - 1) as u32;
            // SAFETY: the record is open; `buffer` holds `length` characters and a terminator.
            let status =
                unsafe { MsiRecordGetStringW(record.0, 1, buffer.as_mut_ptr(), &mut length) };
            if status == ERROR_MORE_DATA && length < 4096 {
                buffer = vec![0u16; length as usize + 2];
                continue;
            }
            if status != ERROR_SUCCESS {
                return Err(fail("Windows Installer could not read the package", status));
            }
            let text = String::from_utf16_lossy(buffer.get(..length as usize).unwrap_or(&[]));
            return Ok((!text.is_empty()).then_some(text));
        }
    }

    fn product_info(product: &[u16], property: windows_sys::core::PCWSTR) -> Option<String> {
        let mut buffer = vec![0u16; 300];
        let mut length = (buffer.len() - 1) as u32;
        // SAFETY: `product` is a zero-terminated product code; the user is none (machine
        // context); `buffer` holds `length` characters and a terminator.
        let status = unsafe {
            MsiGetProductInfoExW(
                product.as_ptr(),
                std::ptr::null(),
                MSIINSTALLCONTEXT_MACHINE,
                property,
                buffer.as_mut_ptr(),
                &mut length,
            )
        };
        if status == ERROR_MORE_DATA && length < 32_768 {
            buffer = vec![0u16; length as usize + 2];
            length = (buffer.len() - 1) as u32;
            // SAFETY: as above, with a buffer of the size Windows asked for.
            let again = unsafe {
                MsiGetProductInfoExW(
                    product.as_ptr(),
                    std::ptr::null(),
                    MSIINSTALLCONTEXT_MACHINE,
                    property,
                    buffer.as_mut_ptr(),
                    &mut length,
                )
            };
            if again != ERROR_SUCCESS {
                return None;
            }
        } else if status != ERROR_SUCCESS {
            return None;
        }
        let text = String::from_utf16_lossy(buffer.get(..length as usize)?);
        (!text.is_empty()).then_some(text)
    }

    pub fn related(upgrade_code: &str) -> Vec<Installed> {
        let code_w = wide(upgrade_code);
        let mut found = Vec::new();
        // Bounded: an upgrade code is shared by a handful of products at most.
        for index in 0..64u32 {
            let mut product = [0u16; GUID_LEN + 1];
            // SAFETY: `code_w` is zero-terminated; `product` holds a GUID and its terminator,
            // the size Windows Installer requires.
            let status =
                unsafe { MsiEnumRelatedProductsW(code_w.as_ptr(), 0, index, product.as_mut_ptr()) };
            if status != ERROR_SUCCESS {
                break;
            }
            let Some(cached) = product_info(&product, INSTALLPROPERTY_LOCALPACKAGE) else {
                // Not installed for everyone (only for one person), or no cached package.
                continue;
            };
            found.push(Installed {
                product_code: String::from_utf16_lossy(&product[..GUID_LEN]),
                version: product_info(&product, INSTALLPROPERTY_VERSIONSTRING).unwrap_or_default(),
                cached_package: PathBuf::from(cached),
            });
        }
        found
    }

    pub fn install(package: &Path) -> io::Result<Outcome> {
        let path_w = wide_path(package);
        let command = wide("ALLUSERS=1 MSIINSTALLPERUSER=\"\" REBOOT=ReallySuppress");
        // SAFETY: no window is passed; the level only stops Windows Installer showing its own UI.
        unsafe { MsiSetInternalUI(INSTALLUILEVEL_NONE, std::ptr::null_mut()) };
        // SAFETY: both strings are zero-terminated and outlive the call, which waits until the
        // install has ended.
        let status = unsafe { MsiInstallProductW(path_w.as_ptr(), command.as_ptr()) };
        match status {
            ERROR_SUCCESS => Ok(Outcome::Done),
            ERROR_SUCCESS_REBOOT_REQUIRED | 1641 => Ok(Outcome::RestartNeeded),
            code => Err(io::Error::other(explain(code))),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{Installed, Outcome};
    use std::io;
    use std::path::Path;

    pub fn property(_: &Path, _: &str) -> io::Result<Option<String>> {
        Err(io::Error::other("Windows Installer is only on Windows"))
    }

    pub fn related(_: &str) -> Vec<Installed> {
        Vec::new()
    }

    pub fn install(_: &Path) -> io::Result<Outcome> {
        Err(io::Error::other("Windows Installer is only on Windows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_installer_codes_read_as_words() {
        assert!(explain(1618).contains("another program is being installed"));
        assert!(explain(1643).contains("policy") && explain(1643).contains("1643"));
        assert_eq!(explain(9999), "Windows Installer error 9999");
    }

    #[test]
    fn a_file_that_is_not_a_package_is_an_error_and_an_unknown_code_finds_nothing() {
        let dir = std::env::temp_dir().join(format!("fusionpc-msi-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("not-a-package.msi");
        let _ = std::fs::write(&file, b"plain text, not a Windows Installer database");
        assert!(upgrade_code(&file).is_err());
        assert!(product_version(&file).is_err());
        // Windows Installer refuses it before installing anything (1620), without a window.
        let refused = install_for_everyone(&file).expect_err("not a package");
        assert!(
            refused.to_string().contains("Windows Installer"),
            "{refused}"
        );
        #[allow(clippy::disallowed_methods)] // test-only cleanup of its own scratch folder
        let _ = std::fs::remove_dir_all(&dir);
        assert!(installed_for_everyone("{00000000-0000-0000-0000-000000000000}").is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn an_installed_package_names_its_product_and_windows_keeps_its_copy() {
        // Any product installed for everyone whose cached package Windows still has: its own
        // upgrade code leads back to it. Skipped on a PC with none.
        let root =
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData\S-1-5-18\Products";
        use crate::registry::{Hive, View};
        let Ok(products) = crate::registry::subkeys(Hive::LocalMachine, View::Native, root) else {
            return;
        };
        for product in products.iter().take(40) {
            let key = format!(r"{root}\{product}\InstallProperties");
            let Some(cached) =
                crate::registry::get(Hive::LocalMachine, View::Native, &key, "LocalPackage")
                    .ok()
                    .flatten()
                    .and_then(|v| v.as_string())
            else {
                continue;
            };
            let Ok(Some(code)) = upgrade_code(Path::new(&cached)) else {
                continue;
            };
            let related = installed_for_everyone(&code);
            assert!(
                related
                    .iter()
                    .any(|i| i.cached_package.as_path() == Path::new(&cached)),
                "{cached} is not found again through its upgrade code {code}"
            );
            return;
        }
    }
}
