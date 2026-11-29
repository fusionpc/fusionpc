//! Power plans through the power management API (`powrprof.dll`): what `powercfg /list`,
//! `/setactive` and `/duplicatescheme` do.

use std::io;

/// One power plan: its id (lower-case), its name, and whether it is the active one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub guid: String,
    pub name: String,
    pub active: bool,
}

/// Every power plan on this PC.
pub fn plans() -> io::Result<Vec<Plan>> {
    imp::plans()
}

/// Makes the plan `guid` the active one.
pub fn set_active(guid: &str) -> io::Result<()> {
    imp::set_active(guid)
}

/// Copies the plan `guid` (a template like Ultimate Performance) into a new plan; returns its id.
pub fn duplicate(guid: &str) -> io::Result<String> {
    imp::duplicate(guid)
}

/// Whether this PC has a battery (a laptop or tablet); `None` when Windows does not say.
pub fn has_battery() -> Option<bool> {
    imp::has_battery()
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::Plan;
    use std::io;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::System::Power::{
        ACCESS_SCHEME, PowerDuplicateScheme, PowerEnumerate, PowerGetActiveScheme,
        PowerReadFriendlyName, PowerSetActiveScheme,
    };
    use windows_sys::core::GUID;

    fn parse(text: &str) -> io::Result<GUID> {
        windows_core::GUID::try_from(text.trim().trim_matches(['{', '}']))
            .map(|g| GUID {
                data1: g.data1,
                data2: g.data2,
                data3: g.data3,
                data4: g.data4,
            })
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{text} is not a plan id"),
                )
            })
    }

    fn show(g: &GUID) -> String {
        format!(
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            g.data1,
            g.data2,
            g.data3,
            g.data4[0],
            g.data4[1],
            g.data4[2],
            g.data4[3],
            g.data4[4],
            g.data4[5],
            g.data4[6],
            g.data4[7]
        )
    }

    fn check(code: u32) -> io::Result<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code as i32))
        }
    }

    /// Takes a GUID the API allocated with LocalAlloc and frees it.
    fn take(ptr: *mut GUID) -> Option<GUID> {
        if ptr.is_null() {
            return None;
        }
        // SAFETY: the API returned a valid GUID it allocated for us.
        let value = unsafe { *ptr };
        // SAFETY: freed once, with the allocator the documentation names.
        unsafe { LocalFree(ptr.cast()) };
        Some(value)
    }

    fn name(guid: &GUID) -> String {
        let mut size = 0_u32;
        // SAFETY: a null buffer asks for the size.
        unsafe {
            PowerReadFriendlyName(
                std::ptr::null_mut(),
                guid,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                &raw mut size,
            )
        };
        if size == 0 {
            return String::new();
        }
        let mut buffer = vec![0_u16; size as usize / 2 + 1];
        // SAFETY: the buffer holds `size` bytes.
        let code = unsafe {
            PowerReadFriendlyName(
                std::ptr::null_mut(),
                guid,
                std::ptr::null(),
                std::ptr::null(),
                buffer.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        if code != 0 {
            return String::new();
        }
        let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    }

    pub fn plans() -> io::Result<Vec<Plan>> {
        let mut active: *mut GUID = std::ptr::null_mut();
        // SAFETY: `active` receives a GUID freed by `take`.
        check(unsafe { PowerGetActiveScheme(std::ptr::null_mut(), &raw mut active) })?;
        let active = take(active).map(|g| show(&g));
        let mut plans = Vec::new();
        for index in 0.. {
            let mut guid = GUID {
                data1: 0,
                data2: 0,
                data3: 0,
                data4: [0; 8],
            };
            let mut size = std::mem::size_of::<GUID>() as u32;
            // SAFETY: `guid` is the size passed.
            let code = unsafe {
                PowerEnumerate(
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    ACCESS_SCHEME,
                    index,
                    (&raw mut guid).cast(),
                    &raw mut size,
                )
            };
            if code == 259 {
                // ERROR_NO_MORE_ITEMS
                break;
            }
            check(code)?;
            let id = show(&guid);
            plans.push(Plan {
                name: name(&guid),
                active: active.as_deref() == Some(id.as_str()),
                guid: id,
            });
        }
        Ok(plans)
    }

    pub fn set_active(guid: &str) -> io::Result<()> {
        let guid = parse(guid)?;
        // SAFETY: a valid GUID; null means the current person's settings.
        check(unsafe { PowerSetActiveScheme(std::ptr::null_mut(), &guid) })
    }

    pub fn has_battery() -> Option<bool> {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        // SAFETY: an all-zero SYSTEM_POWER_STATUS is a valid value of plain integers.
        let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: `status` is a valid, writable SYSTEM_POWER_STATUS.
        if unsafe { GetSystemPowerStatus(&raw mut status) } == 0 {
            return None;
        }
        // 128 is "no system battery", 255 "unknown".
        match status.BatteryFlag {
            255 => None,
            flag => Some(flag & 128 == 0),
        }
    }

    pub fn duplicate(guid: &str) -> io::Result<String> {
        let source = parse(guid)?;
        let mut copy: *mut GUID = std::ptr::null_mut();
        // SAFETY: a valid source; `copy` receives a GUID freed by `take`.
        check(unsafe { PowerDuplicateScheme(std::ptr::null_mut(), &source, &raw mut copy) })?;
        take(copy)
            .map(|g| show(&g))
            .ok_or_else(|| io::Error::other("Windows gave no new plan id"))
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Plan;
    use std::io;

    fn none<T>() -> io::Result<T> {
        Err(io::Error::other("power plans exist only on Windows"))
    }
    pub fn plans() -> io::Result<Vec<Plan>> {
        none()
    }
    pub fn set_active(_: &str) -> io::Result<()> {
        none()
    }
    pub fn duplicate(_: &str) -> io::Result<String> {
        none()
    }
    pub fn has_battery() -> Option<bool> {
        None
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn this_pc_has_plans_and_exactly_one_is_active() {
        let plans = plans().expect("lists");
        assert!(!plans.is_empty());
        assert_eq!(plans.iter().filter(|p| p.active).count(), 1, "{plans:?}");
        assert!(
            plans
                .iter()
                .all(|p| p.guid.len() == 36 && p.guid == p.guid.to_lowercase())
        );
        assert!(set_active("not-a-guid").is_err());
    }
}
