//! Driver packages through SetupAPI and the device installation API: where an installed package
//! lives in the driver store (what `pnputil /export-driver` copies) and installing a package
//! (what `pnputil /add-driver /install` does).

use std::io;
use std::path::{Path, PathBuf};

/// The driver store folder of the installed package `inf` (like `oem12.inf`), which holds every
/// file of the package.
pub fn store_folder(inf: &str) -> io::Result<PathBuf> {
    imp::store_folder(inf)
}

/// Adds the driver package `inf` to the driver store and installs it on the devices it fits.
/// Returns whether Windows needs a restart to finish. Needs administrator rights.
pub fn install(inf: &Path) -> io::Result<bool> {
    imp::install(inf)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use std::io;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DiInstallDriverW, SetupGetInfDriverStoreLocationW,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    pub fn store_folder(inf: &str) -> io::Result<PathBuf> {
        let name = wide(inf);
        let mut buffer = vec![0_u16; 1024];
        let mut needed = 0_u32;
        // SAFETY: the name is zero-terminated; the buffer holds the number of characters passed.
        let ok = unsafe {
            SetupGetInfDriverStoreLocationW(
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &raw mut needed,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        let file = PathBuf::from(String::from_utf16_lossy(&buffer[..end]));
        file.parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| io::Error::other("the driver store gave no folder"))
    }

    pub fn install(inf: &Path) -> io::Result<bool> {
        let path = wide(&inf.to_string_lossy());
        let mut reboot = 0_i32;
        // SAFETY: no window; the path is zero-terminated; `reboot` is writable.
        if unsafe { DiInstallDriverW(std::ptr::null_mut(), path.as_ptr(), 0, &raw mut reboot) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(reboot != 0)
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::path::{Path, PathBuf};

    pub fn store_folder(_: &str) -> io::Result<PathBuf> {
        Err(io::Error::other("drivers exist only on Windows"))
    }
    pub fn install(_: &Path) -> io::Result<bool> {
        Err(io::Error::other("drivers exist only on Windows"))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn an_inbox_package_is_found_in_the_driver_store() {
        let folder = store_folder("machine.inf").expect("machine.inf is in every Windows");
        assert!(
            folder
                .to_string_lossy()
                .to_lowercase()
                .contains("driverstore"),
            "{folder:?}"
        );
        assert!(store_folder("nosuch-fusionpc.inf").is_err());
    }
}
