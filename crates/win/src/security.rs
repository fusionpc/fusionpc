//! Who may do what to a folder: sets its permissions from an SDDL string, replacing what it would
//! otherwise take from its parent folder.

use std::io;
use std::path::Path;

/// Sets `path`'s permissions to the ones `sddl` describes (only its `D:` part is used) and stops it
/// taking any from its parent. Files and folders inside take the inheritable ones. Needs the right
/// to change permissions: an administrator, or the owner while the current permissions allow it.
pub fn set_folder_permissions(path: &Path, sddl: &str) -> io::Result<()> {
    imp::set_folder_permissions(path, sddl)
}

/// Makes the new folder `path` with the permissions `sddl` describes from the moment it exists
/// (and its owner as Windows gives it: for an administrator, the Administrators group). Fails if
/// anything is already there, so a folder someone else made, or a link, is never taken over.
pub fn create_folder_with_permissions(path: &Path, sddl: &str) -> io::Result<()> {
    imp::create_folder_with_permissions(path, sddl)
}

/// Whether Windows can read `sddl` as permissions.
pub fn is_valid_sddl(sddl: &str) -> bool {
    imp::is_valid_sddl(sddl)
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
        SetNamedSecurityInfoW,
    };
    use windows_sys::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The security descriptor `sddl` describes, freed when dropped.
    struct Descriptor(PSECURITY_DESCRIPTOR);

    impl Descriptor {
        fn parse(sddl: &str) -> io::Result<Self> {
            let sddl_w = wide(sddl);
            let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            // SAFETY: `sddl_w` is zero-terminated and outlives the call; `descriptor` receives a
            // LocalAlloc'd pointer, freed in Drop; the size is not wanted.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl_w.as_ptr(),
                    SDDL_REVISION_1,
                    &raw mut descriptor,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(descriptor))
        }

        /// Its access list, which lives as long as the descriptor.
        fn dacl(&self) -> io::Result<*mut ACL> {
            let mut present = 0;
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut defaulted = 0;
            // SAFETY: `self.0` is a valid descriptor; the out pointers are valid for the call.
            let ok = unsafe {
                GetSecurityDescriptorDacl(
                    self.0,
                    &raw mut present,
                    &raw mut dacl,
                    &raw mut defaulted,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if present == 0 || dacl.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the SDDL has no access list",
                ));
            }
            Ok(dacl)
        }
    }

    impl Drop for Descriptor {
        fn drop(&mut self) {
            // SAFETY: `self.0` was allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW
            // and is freed once.
            unsafe { LocalFree(self.0) };
        }
    }

    pub fn set_folder_permissions(path: &Path, sddl: &str) -> io::Result<()> {
        let descriptor = Descriptor::parse(sddl)?;
        let dacl = descriptor.dacl()?;
        let path_w: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `path_w` is zero-terminated; `dacl` points into `descriptor`, which outlives the
        // call; owner, group and audit list are left as they are.
        let status = unsafe {
            SetNamedSecurityInfoW(
                path_w.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                dacl,
                std::ptr::null(),
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status as i32))
        }
    }

    pub fn create_folder_with_permissions(path: &Path, sddl: &str) -> io::Result<()> {
        use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
        use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
        let descriptor = Descriptor::parse(sddl)?;
        descriptor.dacl()?;
        let path_w: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        // SAFETY: `path_w` is zero-terminated; `attributes` and the descriptor it points to
        // outlive the call. CreateDirectoryW fails when anything already has the name.
        let ok = unsafe { CreateDirectoryW(path_w.as_ptr(), &raw const attributes) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn is_valid_sddl(sddl: &str) -> bool {
        Descriptor::parse(sddl)
            .and_then(|d| d.dacl().map(|_| ()))
            .is_ok()
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::path::Path;

    pub fn set_folder_permissions(_: &Path, _: &str) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "folder permissions are only set on Windows",
        ))
    }

    pub fn is_valid_sddl(_: &str) -> bool {
        false
    }

    pub fn create_folder_with_permissions(_: &Path, _: &str) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "folder permissions are only set on Windows",
        ))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn sddl_is_checked_by_windows() {
        assert!(is_valid_sddl("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"));
        assert!(!is_valid_sddl("D:P(A;OICI;FA;;;NOT-A-SID)"));
        assert!(!is_valid_sddl("O:BA"), "no access list");
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // test-only cleanup of its own scratch folder
    fn a_folder_is_made_with_its_permissions_and_never_one_already_there() {
        let path = std::env::temp_dir().join(format!("fusionpc-sddl-{}", std::process::id()));
        let _ = std::fs::remove_dir(&path);
        create_folder_with_permissions(&path, "D:P(A;OICI;FA;;;WD)").expect("made");
        assert!(path.is_dir());
        // Already there: refused, whoever made it.
        assert!(create_folder_with_permissions(&path, "D:P(A;OICI;FA;;;WD)").is_err());
        let _ = std::fs::remove_dir(&path);
        assert!(
            create_folder_with_permissions(&path, "O:BA").is_err(),
            "no access list"
        );
        assert!(!path.exists());
    }
}
