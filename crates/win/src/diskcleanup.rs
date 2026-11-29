//! Disk Cleanup's handlers, called directly. Each entry Disk Cleanup lists ("Delivery Optimization
//! Files", "Previous Installations" and so on) is a COM object registered under the
//! `VolumeCaches` key that implements `IEmptyVolumeCache`; `cleanmgr.exe` only loads them and calls
//! them. FusionPC does the same, so neither `cleanmgr` nor a PowerShell cmdlet has to run.

use std::io;

/// Where Disk Cleanup's handlers are registered, below `HKEY_LOCAL_MACHINE`.
pub const HANDLERS_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches";

/// How much handler `name` (a subkey of [`HANDLERS_KEY`], like `Delivery Optimization Files`)
/// could free on `volume` (like `C:\`), in bytes. `Ok(0)` when it has nothing to clean. Changes
/// nothing.
pub fn space_used(name: &str, volume: &str) -> io::Result<u64> {
    imp::run(name, volume, false)
}

/// Lets handler `name` clean `volume`. Returns how much it said it would free before it started.
pub fn purge(name: &str, volume: &str) -> io::Result<u64> {
    imp::run(name, volume, true)
}

#[cfg(windows)]
// IEmptyVolumeCache2::InitializeEx takes the eight arguments emptyvc.h gives it.
#[allow(unsafe_code, non_snake_case, clippy::too_many_arguments)]
mod imp {
    use super::HANDLERS_KEY;
    use std::ffi::c_void;
    use std::io;
    use windows::Win32::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows_core::{GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR, implement, interface};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW,
    };

    // Their headers are not among the features this crate takes.
    const APARTMENT_THREADED: u32 = 2;
    const IN_PROCESS: u32 = 1;
    /// S_FALSE from Initialize: the handler has nothing to clean on this volume.
    const NOTHING_TO_DO: HRESULT = HRESULT(1);

    // emptyvc.h, which windows-rs does not carry.
    #[interface("6E793361-73C6-11D0-8469-00AA00442901")]
    unsafe trait IEmptyVolumeCacheCallBack: IUnknown {
        fn ScanProgress(&self, used: u64, flags: u32, status: PCWSTR) -> HRESULT;
        fn PurgeProgress(&self, freed: u64, to_free: u64, flags: u32, status: PCWSTR) -> HRESULT;
    }

    #[interface("8FCE5227-04DA-11d1-A004-00805F8ABE06")]
    unsafe trait IEmptyVolumeCache: IUnknown {
        fn Initialize(
            &self,
            key: HKEY,
            volume: PCWSTR,
            display: *mut PWSTR,
            description: *mut PWSTR,
            flags: *mut u32,
        ) -> HRESULT;
        fn GetSpaceUsed(&self, used: *mut u64, callback: *mut c_void) -> HRESULT;
        fn Purge(&self, to_free: u64, callback: *mut c_void) -> HRESULT;
        fn ShowProperties(&self, window: *mut c_void) -> HRESULT;
        fn Deactivate(&self, flags: *mut u32) -> HRESULT;
    }

    #[interface("02b7e3ba-4db3-11d2-b2d9-00c04f8eec8c")]
    unsafe trait IEmptyVolumeCache2: IEmptyVolumeCache {
        fn InitializeEx(
            &self,
            key: HKEY,
            volume: PCWSTR,
            key_name: PCWSTR,
            display: *mut PWSTR,
            description: *mut PWSTR,
            button: *mut PWSTR,
            flags: *mut u32,
        ) -> HRESULT;
    }

    /// The progress callback handlers require; FusionPC does not show their progress, and never
    /// asks them to stop.
    #[implement(IEmptyVolumeCacheCallBack)]
    struct Progress;

    impl IEmptyVolumeCacheCallBack_Impl for Progress_Impl {
        unsafe fn ScanProgress(&self, _: u64, _: u32, _: PCWSTR) -> HRESULT {
            HRESULT(0)
        }
        unsafe fn PurgeProgress(&self, _: u64, _: u64, _: u32, _: PCWSTR) -> HRESULT {
            HRESULT(0)
        }
    }

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the key was opened by RegOpenKeyExW and is closed once.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn free(text: PWSTR) {
        if !text.is_null() {
            // SAFETY: the handler allocated the string with CoTaskMemAlloc for us to free.
            unsafe { CoTaskMemFree(text.0.cast()) };
        }
    }

    fn check(code: HRESULT, what: &str) -> io::Result<()> {
        if code.is_ok() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "{what}: {}",
                windows_core::Error::from_hresult(code)
            )))
        }
    }

    pub fn run(name: &str, volume: &str, purge: bool) -> io::Result<u64> {
        if name.contains(['\\', '/']) || name.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a handler name",
            ));
        }
        let (name, volume) = (name.to_string(), volume.to_string());
        // Handlers are apartment-threaded objects without proxies, so they are called from a
        // thread of their own in a single-threaded apartment.
        std::thread::spawn(move || {
            // SAFETY: this new thread enters an apartment here and leaves it below.
            let entered = unsafe { CoInitializeEx(None, APARTMENT_THREADED) }.is_ok();
            let result = run_here(&name, &volume, purge);
            if entered {
                // SAFETY: matches the successful CoInitializeEx above; every COM object of this
                // thread has been released by now.
                unsafe { CoUninitialize() };
            }
            result
        })
        .join()
        .map_err(|_| io::Error::other("the Disk Cleanup handler crashed"))?
    }

    fn run_here(name: &str, volume: &str, purge: bool) -> io::Result<u64> {
        let path = wide(&format!("{HANDLERS_KEY}\\{name}"));
        let mut raw: HKEY = std::ptr::null_mut();
        // SAFETY: `path` is zero-terminated; `raw` receives the key.
        let status =
            unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &raw mut raw) };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let key = Key(raw);
        let class = crate::registry::get(
            crate::registry::Hive::LocalMachine,
            crate::registry::View::Native,
            &format!("{HANDLERS_KEY}\\{name}"),
            "",
        )?
        .and_then(|v| v.as_string())
        .ok_or_else(|| io::Error::other(format!("{name} names no handler")))?;
        let class = GUID::try_from(class.trim().trim_matches(['{', '}']))
            .map_err(|_| io::Error::other(format!("{name}: {class} is not a class id")))?;
        // SAFETY: a registered class id; no outer object.
        let object: IUnknown =
            unsafe { CoCreateInstance(&class, None, IN_PROCESS) }.map_err(io::Error::other)?;
        let cache: IEmptyVolumeCache = object.cast().map_err(io::Error::other)?;
        let volume_w = wide(volume);
        let name_w = wide(name);
        let (mut display, mut description, mut button) =
            (PWSTR::null(), PWSTR::null(), PWSTR::null());
        let mut flags = 0_u32;
        let started = match object.cast::<IEmptyVolumeCache2>() {
            // SAFETY: the key, strings and out pointers are valid for the call.
            Ok(newer) => unsafe {
                newer.InitializeEx(
                    key.0,
                    PCWSTR(volume_w.as_ptr()),
                    PCWSTR(name_w.as_ptr()),
                    &raw mut display,
                    &raw mut description,
                    &raw mut button,
                    &raw mut flags,
                )
            },
            // SAFETY: as above.
            Err(_) => unsafe {
                cache.Initialize(
                    key.0,
                    PCWSTR(volume_w.as_ptr()),
                    &raw mut display,
                    &raw mut description,
                    &raw mut flags,
                )
            },
        };
        for text in [display, description, button] {
            free(text);
        }
        check(started, name)?;
        if started == NOTHING_TO_DO {
            return Ok(0);
        }
        let progress: IEmptyVolumeCacheCallBack = Progress.into();
        let mut used = 0_u64;
        // SAFETY: `used` is writable; the callback lives until the end of this function.
        let scanned = check(
            unsafe { cache.GetSpaceUsed(&raw mut used, progress.as_raw()) },
            name,
        );
        let purged = match (&scanned, purge) {
            // SAFETY: as above.
            (Ok(()), true) => check(unsafe { cache.Purge(used, progress.as_raw()) }, name),
            _ => Ok(()),
        };
        let mut after = 0_u32;
        // SAFETY: `after` is writable; every handler is deactivated once it was initialized.
        let _ = unsafe { cache.Deactivate(&raw mut after) };
        scanned.and(purged).map(|()| used)
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    pub fn run(_: &str, _: &str, _: bool) -> io::Result<u64> {
        Err(io::Error::other("Disk Cleanup exists only on Windows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_a_path_in_it_is_refused() {
        assert!(space_used(r"..\Run", "C:\\").is_err());
        assert!(purge("", "C:\\").is_err());
    }

    /// Asks the Delivery Optimization handler how much it would free. Reads only. Windows cannot always
    /// create the handler (0x80040111 on some machines and CI runners); then the error names it.
    #[cfg(windows)]
    #[test]
    fn delivery_optimization_reports_its_size_or_a_named_error() {
        if let Err(error) = space_used("Delivery Optimization Files", "C:\\") {
            assert!(
                error
                    .to_string()
                    .starts_with("Delivery Optimization Files: "),
                "{error}"
            );
        }
    }
}
