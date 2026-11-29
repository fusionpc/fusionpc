//! Windows' optional features ("Turn Windows features on or off"): their state through WMI's
//! `Win32_OptionalFeature`, and switching one on or off through the DISM API (`dismapi.dll`,
//! the documented library `dism.exe` itself is built on), so no program is started. Reserved
//! storage (`dism /Get-ReservedStorageState`, `/Set-ReservedStorageState`) goes through the same
//! library.

use std::io;

/// One optional feature: its name (like `NetFx3`), the name Windows shows, and whether it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feature {
    pub name: String,
    pub caption: String,
    pub state: FeatureState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureState {
    On,
    Off,
    /// Not available on this edition or build (its files are not on the PC).
    Absent,
    Unknown,
}

/// Every optional feature Windows knows on this PC.
pub fn list() -> io::Result<Vec<Feature>> {
    let rows = crate::wmi::query(
        r"root\cimv2",
        "SELECT Name, Caption, InstallState FROM Win32_OptionalFeature",
        &["Name", "Caption", "InstallState"],
    )?;
    Ok(rows
        .iter()
        .map(|row| Feature {
            name: crate::wmi::text(row, "Name"),
            caption: crate::wmi::text(row, "Caption"),
            state: match row.get("InstallState").and_then(crate::wmi::Value::as_i64) {
                Some(1) => FeatureState::On,
                Some(2) => FeatureState::Off,
                Some(3) => FeatureState::Absent,
                _ => FeatureState::Unknown,
            },
        })
        .filter(|f| !f.name.is_empty())
        .collect())
}

/// Switches the feature `name` on (with the features it depends on) or off. Takes as long as
/// Windows needs (enabling .NET 3.5 downloads it from Windows Update). Returns whether Windows
/// needs a restart to finish. Needs administrator rights.
pub fn set(name: &str, on: bool) -> io::Result<bool> {
    imp::set(name, on)
}

/// Whether reserved storage is on: the space (about 7 GB) Windows keeps aside so updates have
/// room. Needs administrator rights, like every DISM call.
pub fn reserved_storage() -> io::Result<bool> {
    imp::reserved_storage()
}

/// Switches reserved storage on or off. Windows refuses while an update is being installed.
/// Needs administrator rights.
pub fn set_reserved_storage(on: bool) -> io::Result<()> {
    imp::set_reserved_storage(on)
}

#[cfg(windows)]
#[allow(unsafe_code, non_snake_case)]
mod imp {
    use std::io;
    use std::sync::Mutex;

    type Session = u32;
    type Hresult = i32;
    type Progress = Option<unsafe extern "system" fn(u32, u32, *mut core::ffi::c_void)>;

    // dismapi.h. Windows ships dismapi.dll in System32 on every edition.
    windows_link::link!("dismapi.dll" "system" fn DismInitialize(log_level: i32, log_file: *const u16, scratch: *const u16) -> Hresult);
    windows_link::link!("dismapi.dll" "system" fn DismShutdown() -> Hresult);
    windows_link::link!("dismapi.dll" "system" fn DismOpenSession(image: *const u16, windows: *const u16, drive: *const u16, session: *mut Session) -> Hresult);
    windows_link::link!("dismapi.dll" "system" fn DismCloseSession(session: Session) -> Hresult);
    windows_link::link!("dismapi.dll" "system" fn DismEnableFeature(session: Session, name: *const u16, identifier: *const u16, package_identifier: i32, limit_access: i32, sources: *const *const u16, source_count: u32, enable_all: i32, cancel: *mut core::ffi::c_void, progress: Progress, user: *mut core::ffi::c_void) -> Hresult);
    windows_link::link!("dismapi.dll" "system" fn DismDisableFeature(session: Session, name: *const u16, package: *const u16, remove_payload: i32, cancel: *mut core::ffi::c_void, progress: Progress, user: *mut core::ffi::c_void) -> Hresult);
    windows_link::link!("dismapi.dll" "system" fn DismGetReservedStorageState(session: Session, state: *mut u32) -> Hresult);
    windows_link::link!("dismapi.dll" "system" fn DismSetReservedStorageState(session: Session, state: u32) -> Hresult);

    /// The DISM API allows one user of it at a time in a process.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    /// `DISM_ONLINE_IMAGE`: the running Windows.
    const ONLINE_IMAGE: &str = "DISM_{53BFAE52-B167-4E2F-A258-0A37B57FF845}";
    /// DismLogErrors.
    const LOG_ERRORS: i32 = 0;
    /// HRESULT_FROM_WIN32(ERROR_SUCCESS_REBOOT_REQUIRED) and the plain code.
    const REBOOT: [Hresult; 2] = [0x8007_0BC2_u32 as i32, 0x0000_0BC2];

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn failed(code: Hresult, what: &str) -> io::Error {
        // Access denied, a privilege not held, or the elevation DISM asks for.
        let kind = if [0x8007_0005_u32, 0x8007_0522, 0x8007_02E4].contains(&(code as u32)) {
            io::ErrorKind::PermissionDenied
        } else {
            io::ErrorKind::Other
        };
        io::Error::new(kind, format!("{what} (0x{code:08X})"))
    }

    /// Runs `work` with a session on the running Windows, starting and stopping the DISM API
    /// around it.
    fn with_session<T>(work: impl FnOnce(Session) -> io::Result<T>) -> io::Result<T> {
        let _only = ONE_AT_A_TIME
            .lock()
            .map_err(|_| io::Error::other("DISM is busy"))?;
        // SAFETY: no log file or scratch folder; paired with DismShutdown below.
        let code = unsafe { DismInitialize(LOG_ERRORS, std::ptr::null(), std::ptr::null()) };
        if code < 0 {
            return Err(failed(code, "the DISM API would not start"));
        }
        let image = wide(ONLINE_IMAGE);
        let mut session: Session = 0;
        // SAFETY: the online image needs no Windows folder or drive; `session` is writable.
        let opened = unsafe {
            DismOpenSession(
                image.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                &raw mut session,
            )
        };
        let result = if opened < 0 {
            Err(failed(opened, "the running Windows could not be opened"))
        } else {
            let result = work(session);
            // SAFETY: closes the session opened above, once.
            unsafe { DismCloseSession(session) };
            result
        };
        // SAFETY: pairs with the successful DismInitialize above.
        unsafe { DismShutdown() };
        result
    }

    pub fn set(name: &str, on: bool) -> io::Result<bool> {
        with_session(|session| {
            let feature = wide(name);
            // SAFETY: the session is open; the name is zero-terminated; no sources, no cancel
            // event, no progress callback.
            let code = unsafe {
                if on {
                    DismEnableFeature(
                        session,
                        feature.as_ptr(),
                        std::ptr::null(),
                        0,
                        0,
                        std::ptr::null(),
                        0,
                        1,
                        std::ptr::null_mut(),
                        None,
                        std::ptr::null_mut(),
                    )
                } else {
                    DismDisableFeature(
                        session,
                        feature.as_ptr(),
                        std::ptr::null(),
                        0,
                        std::ptr::null_mut(),
                        None,
                        std::ptr::null_mut(),
                    )
                }
            };
            if REBOOT.contains(&code) {
                Ok(true)
            } else if code < 0 {
                Err(failed(
                    code,
                    if on {
                        "Windows could not turn it on"
                    } else {
                        "Windows could not turn it off"
                    },
                ))
            } else {
                Ok(false)
            }
        })
    }

    pub fn reserved_storage() -> io::Result<bool> {
        with_session(|session| {
            let mut state = 0u32;
            // SAFETY: the session is open; `state` is writable.
            let code = unsafe { DismGetReservedStorageState(session, &raw mut state) };
            if code < 0 {
                return Err(failed(code, "Windows would not say"));
            }
            Ok(state != 0)
        })
    }

    pub fn set_reserved_storage(on: bool) -> io::Result<()> {
        with_session(|session| {
            // SAFETY: the session is open; 1 is on, 0 off.
            let code = unsafe { DismSetReservedStorageState(session, u32::from(on)) };
            if code < 0 {
                return Err(failed(
                    code,
                    "Windows refused; it does while an update is being installed",
                ));
            }
            Ok(())
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    pub fn set(_: &str, _: bool) -> io::Result<bool> {
        Err(io::Error::other("Windows features exist only on Windows"))
    }
    pub fn reserved_storage() -> io::Result<bool> {
        Err(io::Error::other("only on Windows"))
    }
    pub fn set_reserved_storage(_: bool) -> io::Result<()> {
        Err(io::Error::other("only on Windows"))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_optional_features_are_listed_with_their_state() {
        let all = list().expect("WMI answers");
        assert!(all.len() > 20, "{}", all.len());
        assert!(all.iter().any(|f| f.state == FeatureState::On));
        assert!(all.iter().any(|f| f.name.eq_ignore_ascii_case("NetFx3")));
    }
}
