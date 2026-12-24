//! Small system actions through Windows' APIs, each the work of a Windows command: a restore
//! point (`Checkpoint-Computer`), the DNS cache (`ipconfig /flushdns`), an event log
//! (`wevtutil cl`) and the hibernation file (`powercfg /hibernate`, `powercfg /a`).

use std::io;

/// Makes a System Restore point called `description` (what `Checkpoint-Computer` does). Windows
/// allows one every 24 hours by default and quietly skips the others, which is not an error.
/// Needs administrator rights and System Protection on.
pub fn create_restore_point(description: &str) -> io::Result<()> {
    imp::create_restore_point(description)
}

/// Empties the DNS client's cache of looked-up names.
/// Removes one System Restore point by its number (`SRRemoveRestorePoint`), leaving the others.
pub fn remove_restore_point(number: u32) -> io::Result<()> {
    imp::remove_restore_point(number)
}

pub fn flush_dns_cache() -> io::Result<()> {
    imp::flush_dns_cache()
}

/// Clears the event log `channel` (like `Application`). Needs administrator rights.
pub fn clear_event_log(channel: &str) -> io::Result<()> {
    imp::clear_event_log(channel)
}

/// Restarts Windows, as Start > Restart does: programs are asked to close first, and one that
/// holds back (an unsaved document) can stop it. Returns once the restart is under way or refused.
pub fn restart_windows() -> io::Result<()> {
    imp::restart_windows()
}

/// Kinds of network the firewall has a switch for, as Windows numbers them.
pub const FIREWALL_DOMAIN: i32 = 1;
pub const FIREWALL_PRIVATE: i32 = 2;
pub const FIREWALL_PUBLIC: i32 = 4;

/// Turns the Windows Firewall on (or off) for the kinds of network in `profiles` (the
/// `FIREWALL_*` numbers added together), through the firewall's own COM interface. Needs
/// administrator rights.
pub fn set_firewall(profiles: i32, on: bool) -> io::Result<()> {
    imp::set_firewall(profiles, on)
}

/// Turns a group of Windows' own firewall rules on or off for every kind of network, by the
/// group's name (`@FirewallAPI.dll,-28752` is Remote Desktop's). Needs administrator rights.
pub fn set_firewall_rule_group(group: &str, on: bool) -> io::Result<()> {
    imp::set_firewall_rule_group(group, on)
}

/// Turns hibernation (and Fast Startup, which needs it) on or off; off deletes `hiberfil.sys`.
/// Needs administrator rights.
pub fn set_hibernation(enabled: bool) -> io::Result<()> {
    imp::set_hibernation(enabled)
}

/// Stops the Defender scan running now, whoever started it (`MpScanControl` with the manager's
/// handle, as Microsoft documents for a scan the caller did not start). Needs administrator
/// rights. Defender's library is not in System32, so it is loaded from its own folder.
/// Where `ProgramData` really is, as Windows' known-folder list says (never from the
/// environment, which the person or another program can point anywhere).
pub fn program_data_folder() -> io::Result<std::path::PathBuf> {
    imp::program_data_folder()
}

/// The person's own folders, as Windows says: their profile, Desktop, Documents, Downloads,
/// Pictures, Music, Videos and AppData folders (Roaming, Local, LocalLow). Those Windows will not
/// name are left out.
pub fn personal_folders() -> Vec<std::path::PathBuf> {
    imp::personal_folders()
}

/// The folders Controlled folder access guards out of the box, as Windows says (wherever they
/// were moved): Documents, Pictures, Videos, Music, Favorites and the Desktop, the person's own
/// and the Public ones. Those Windows will not name are left out.
pub fn controlled_folders() -> Vec<std::path::PathBuf> {
    imp::controlled_folders()
}

/// The person's Documents and Downloads folders, as Windows says (wherever they were moved).
pub fn documents_folder() -> io::Result<std::path::PathBuf> {
    imp::documents_folder()
}

/// See [`documents_folder`].
pub fn downloads_folder() -> io::Result<std::path::PathBuf> {
    imp::downloads_folder()
}

/// Where `Program Files` really is (the 64-bit one on a 64-bit Windows), as Windows says.
pub fn program_files_folder() -> io::Result<std::path::PathBuf> {
    imp::program_files_folder()
}

/// Where `Program Files (x86)` really is, as Windows says.
pub fn program_files_x86_folder() -> io::Result<std::path::PathBuf> {
    imp::program_files_x86_folder()
}

pub fn stop_defender_scan() -> io::Result<()> {
    imp::stop_defender_scan()
}

/// Tells running programs, File Explorer first, that the environment changed (what Settings does
/// after an edit of the PATH), so programs started from now on see it without signing out. A
/// window that does not answer within a second is skipped.
pub fn announce_environment_change() -> io::Result<()> {
    imp::announce_environment_change()
}

/// Whether hibernation is on: Windows keeps `hiberfil.sys` (what `powercfg /a` reports). No rights
/// needed.
pub fn hibernation_on() -> io::Result<bool> {
    imp::hibernation_on()
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use std::io;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LUID};
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    pub fn announce_environment_change() -> io::Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
        };
        let area = wide("Environment");
        let mut answer = 0usize;
        // SAFETY: `area` is a zero-terminated UTF-16 string that outlives the call, which waits
        // for every window (at most a second each) before returning; `answer` is a valid out
        // pointer.
        let sent = unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                area.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1000,
                &raw mut answer,
            )
        };
        if sent == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// A function of `srclient.dll`, System Restore's library, looked up when it is needed. It is
    /// not linked: Windows Server has no System Restore and no such file, and a program that
    /// imports it does not start there at all.
    fn srclient(name: &std::ffi::CStr) -> io::Result<unsafe extern "system" fn() -> isize> {
        use windows_sys::Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        };
        let library = wide("srclient.dll");
        // SAFETY: a zero-terminated name, looked for only in System32; it stays loaded for the
        // process.
        let module = unsafe {
            LoadLibraryExW(
                library.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "this Windows has no System Restore",
            ));
        }
        // SAFETY: the module is loaded; the name is zero-terminated ASCII.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                format!("this Windows has no {}", name.to_string_lossy()),
            )
        })
    }

    pub fn remove_restore_point(number: u32) -> io::Result<()> {
        let found = srclient(c"SRRemoveRestorePoint")?;
        // SAFETY: `SRRemoveRestorePoint(DWORD) -> DWORD`, as srrestoreptapi.h declares it.
        let remove: unsafe extern "system" fn(u32) -> u32 = unsafe { std::mem::transmute(found) };
        // SAFETY: takes a plain number and touches no memory of ours.
        match unsafe { remove(number) } {
            0 => Ok(()),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }

    pub fn create_restore_point(description: &str) -> io::Result<()> {
        use windows_sys::Win32::System::Restore::{
            BEGIN_SYSTEM_CHANGE, END_SYSTEM_CHANGE, MODIFY_SETTINGS, RESTOREPOINTINFOW,
            STATEMGRSTATUS,
        };
        let found = srclient(c"SRSetRestorePointW")?;
        // SAFETY: `SRSetRestorePointW(const RESTOREPOINTINFOW*, STATEMGRSTATUS*) -> BOOL`, as
        // srrestoreptapi.h declares it; the structures are windows-sys's own definitions of those.
        let set_restore_point: unsafe extern "system" fn(
            *const RESTOREPOINTINFOW,
            *mut STATEMGRSTATUS,
        ) -> i32 = unsafe { std::mem::transmute(found) };
        let mut text = [0_u16; 256];
        for (slot, unit) in text.iter_mut().zip(description.encode_utf16().take(255)) {
            *slot = unit;
        }
        // The structure is packed, so its text is filled in whole.
        let mut info = RESTOREPOINTINFOW {
            dwEventType: BEGIN_SYSTEM_CHANGE,
            dwRestorePtType: MODIFY_SETTINGS,
            llSequenceNumber: 0,
            szDescription: text,
        };
        let mut status = STATEMGRSTATUS {
            nStatus: 0,
            llSequenceNumber: 0,
        };
        // SAFETY: both structures are initialised and writable for the call.
        if unsafe { set_restore_point(&raw const info, &raw mut status) } == 0 {
            return Err(io::Error::from_raw_os_error(status.nStatus as i32));
        }
        info.dwEventType = END_SYSTEM_CHANGE;
        info.llSequenceNumber = status.llSequenceNumber;
        // SAFETY: as above; this closes the change the first call opened.
        if unsafe { set_restore_point(&raw const info, &raw mut status) } == 0 {
            return Err(io::Error::from_raw_os_error(status.nStatus as i32));
        }
        Ok(())
    }

    pub fn flush_dns_cache() -> io::Result<()> {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        // `DnsFlushResolverCache` is exported by dnsapi.dll (it is what `ipconfig /flushdns`
        // calls) but is not in the import library, so it is looked up by name.
        let library = wide("dnsapi.dll");
        // SAFETY: a zero-terminated name of a Windows library; it stays loaded for the process.
        let module = unsafe { LoadLibraryW(library.as_ptr()) };
        if module.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the module is loaded; the name is zero-terminated ASCII.
        let Some(found) =
            (unsafe { GetProcAddress(module, c"DnsFlushResolverCache".as_ptr().cast()) })
        else {
            return Err(io::Error::other(
                "this Windows has no DnsFlushResolverCache",
            ));
        };
        // SAFETY: the export takes no arguments and returns a BOOL.
        let flush: unsafe extern "system" fn() -> i32 = unsafe { std::mem::transmute(found) };
        // SAFETY: as above.
        if unsafe { flush() } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn clear_event_log(channel: &str) -> io::Result<()> {
        use windows_sys::Win32::System::EventLog::EvtClearLog;
        let channel_w = wide(channel);
        // SAFETY: session 0 is this PC; the channel is zero-terminated; no backup file.
        if unsafe { EvtClearLog(0, channel_w.as_ptr(), std::ptr::null(), 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Switches `privilege` on in this process's token (administrators hold many that are off).
    fn enable_privilege(privilege: &str) -> io::Result<()> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: the current process's pseudo handle; `token` receives a handle closed below.
        if unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &raw mut token,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let name = wide(privilege);
        let mut luid = LUID {
            LowPart: 0,
            HighPart: 0,
        };
        // SAFETY: the name is zero-terminated; `luid` is writable.
        let found =
            unsafe { LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &raw mut luid) };
        let result = if found == 0 {
            Err(io::Error::last_os_error())
        } else {
            let wanted = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            // SAFETY: the token is open for adjusting; the old state is not wanted.
            let ok = unsafe {
                AdjustTokenPrivileges(
                    token,
                    0,
                    &raw const wanted,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            // It "succeeds" without the privilege, setting ERROR_NOT_ALL_ASSIGNED (1300).
            let error = io::Error::last_os_error();
            if ok == 0 || error.raw_os_error() == Some(1300) {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, error))
            } else {
                Ok(())
            }
        };
        // SAFETY: closes the token opened above, once.
        unsafe { CloseHandle(token) };
        result
    }

    pub fn set_firewall(profiles: i32, on: bool) -> io::Result<()> {
        use windows::Win32::{CoCreateInstance, CoInitializeEx, INetFwPolicy2, NetFwPolicy2};
        // SAFETY: see `crate::wmi`; any apartment works for this in-process object.
        let _ = unsafe { CoInitializeEx(None, 0) };
        // SAFETY: the firewall policy's class id; no outer object; in-process server.
        let policy: INetFwPolicy2 =
            unsafe { CoCreateInstance(&NetFwPolicy2, None, 1) }.map_err(io::Error::other)?;
        for bit in [1, 2, 4] {
            if profiles & bit != 0 {
                // SAFETY: a valid profile number and VARIANT_BOOL.
                unsafe { policy.SetFirewallEnabled(bit, if on { -1 } else { 0 }) }
                    .ok()
                    .map_err(io::Error::other)?;
            }
        }
        Ok(())
    }

    pub fn set_firewall_rule_group(group: &str, on: bool) -> io::Result<()> {
        use windows::Win32::{CoCreateInstance, CoInitializeEx, INetFwPolicy2, NetFwPolicy2};
        // SAFETY: see `crate::wmi`; any apartment works for this in-process object.
        let _ = unsafe { CoInitializeEx(None, 0) };
        // SAFETY: the firewall policy's class id; no outer object; in-process server.
        let policy: INetFwPolicy2 =
            unsafe { CoCreateInstance(&NetFwPolicy2, None, 1) }.map_err(io::Error::other)?;
        let group = windows::core::BSTR::from(group);
        // SAFETY: 7 is every kind of network; the BSTR lives for the call; a valid VARIANT_BOOL.
        unsafe { policy.EnableRuleGroup(7, &group, if on { -1 } else { 0 }) }
            .ok()
            .map_err(io::Error::other)
    }

    pub fn restart_windows() -> io::Result<()> {
        use windows_sys::Win32::System::Shutdown::{
            EWX_REBOOT, ExitWindowsEx, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_APPLICATION,
            SHTDN_REASON_MINOR_INSTALLATION,
        };
        enable_privilege("SeShutdownPrivilege")?;
        // SAFETY: plain flags; no window or buffer is passed.
        let ok = unsafe {
            ExitWindowsEx(
                EWX_REBOOT,
                SHTDN_REASON_MAJOR_APPLICATION
                    | SHTDN_REASON_MINOR_INSTALLATION
                    | SHTDN_REASON_FLAG_PLANNED,
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn set_hibernation(enabled: bool) -> io::Result<()> {
        use windows_sys::Win32::System::Power::{CallNtPowerInformation, SystemReserveHiberFile};
        enable_privilege("SeCreatePagefilePrivilege")?;
        let wanted = u8::from(enabled);
        // SAFETY: the input is the one BOOLEAN this level takes; there is no output.
        let status = unsafe {
            CallNtPowerInformation(
                SystemReserveHiberFile,
                (&raw const wanted).cast(),
                1,
                std::ptr::null_mut(),
                0,
            )
        };
        if status != 0 {
            return Err(io::Error::other(format!(
                "Windows refused (status 0x{status:08X})"
            )));
        }
        Ok(())
    }

    /// The path of a known folder (`FOLDERID_*`), as Windows says; `what` names it in the error.
    fn known_folder(id: &windows_sys::core::GUID, what: &str) -> io::Result<String> {
        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;

        let mut folder: *mut u16 = std::ptr::null_mut();
        // SAFETY: a known folder id, no token; `folder` is writable and is freed below.
        let found = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &raw mut folder) };
        if found < 0 || folder.is_null() {
            if !folder.is_null() {
                // SAFETY: allocated by SHGetKnownFolderPath (it may hand one back on failure); freed once.
                unsafe { CoTaskMemFree(folder.cast()) };
            }
            return Err(io::Error::other(format!(
                "Windows would not say where {what} is"
            )));
        }
        // SAFETY: on success `folder` is a zero-terminated string from the call above.
        let path = unsafe {
            let mut length = 0;
            while *folder.add(length) != 0 {
                length += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(folder, length))
        };
        // SAFETY: allocated by SHGetKnownFolderPath; freed once.
        unsafe { CoTaskMemFree(folder.cast()) };
        Ok(path)
    }

    pub fn program_data_folder() -> io::Result<std::path::PathBuf> {
        use windows_sys::Win32::UI::Shell::FOLDERID_ProgramData;
        known_folder(&FOLDERID_ProgramData, "ProgramData").map(std::path::PathBuf::from)
    }

    pub fn documents_folder() -> io::Result<std::path::PathBuf> {
        use windows_sys::Win32::UI::Shell::FOLDERID_Documents;
        known_folder(&FOLDERID_Documents, "Documents").map(std::path::PathBuf::from)
    }

    pub fn downloads_folder() -> io::Result<std::path::PathBuf> {
        use windows_sys::Win32::UI::Shell::FOLDERID_Downloads;
        known_folder(&FOLDERID_Downloads, "Downloads").map(std::path::PathBuf::from)
    }

    pub fn personal_folders() -> Vec<std::path::PathBuf> {
        use windows_sys::Win32::UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData,
            FOLDERID_LocalAppDataLow, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile,
            FOLDERID_RoamingAppData, FOLDERID_Videos,
        };
        [
            FOLDERID_Profile,
            FOLDERID_Desktop,
            FOLDERID_Documents,
            FOLDERID_Downloads,
            FOLDERID_Pictures,
            FOLDERID_Music,
            FOLDERID_Videos,
            FOLDERID_RoamingAppData,
            FOLDERID_LocalAppData,
            FOLDERID_LocalAppDataLow,
        ]
        .iter()
        .filter_map(|id| known_folder(id, "a personal folder").ok())
        .map(std::path::PathBuf::from)
        .collect()
    }

    pub fn controlled_folders() -> Vec<std::path::PathBuf> {
        use windows_sys::Win32::UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Favorites, FOLDERID_Music,
            FOLDERID_Pictures, FOLDERID_PublicDesktop, FOLDERID_PublicDocuments,
            FOLDERID_PublicMusic, FOLDERID_PublicPictures, FOLDERID_PublicVideos, FOLDERID_Videos,
        };
        [
            FOLDERID_Documents,
            FOLDERID_Pictures,
            FOLDERID_Videos,
            FOLDERID_Music,
            FOLDERID_Favorites,
            FOLDERID_Desktop,
            FOLDERID_PublicDocuments,
            FOLDERID_PublicPictures,
            FOLDERID_PublicVideos,
            FOLDERID_PublicMusic,
            FOLDERID_PublicDesktop,
        ]
        .iter()
        .filter_map(|id| known_folder(id, "a guarded folder").ok())
        .map(std::path::PathBuf::from)
        .collect()
    }

    pub fn program_files_folder() -> io::Result<std::path::PathBuf> {
        use windows_sys::Win32::UI::Shell::FOLDERID_ProgramFiles;
        known_folder(&FOLDERID_ProgramFiles, "Program Files").map(std::path::PathBuf::from)
    }

    pub fn program_files_x86_folder() -> io::Result<std::path::PathBuf> {
        use windows_sys::Win32::UI::Shell::FOLDERID_ProgramFilesX86;
        known_folder(&FOLDERID_ProgramFilesX86, "Program Files (x86)").map(std::path::PathBuf::from)
    }

    pub fn stop_defender_scan() -> io::Result<()> {
        use windows_sys::Win32::Foundation::HMODULE;
        use windows_sys::Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
        };
        use windows_sys::Win32::UI::Shell::FOLDERID_ProgramFiles;
        type Handle = *mut core::ffi::c_void;
        type Open = unsafe extern "system" fn(u32, *mut Handle) -> i32;
        type Control = unsafe extern "system" fn(Handle, i32) -> i32;
        type Close = unsafe extern "system" fn(Handle) -> i32;
        /// `MPCONTROL_ABORT` in MpClient.h.
        const ABORT: i32 = 0;

        let program_files = known_folder(&FOLDERID_ProgramFiles, "Program Files")?;
        let path = wide(&format!(r"{program_files}\Windows Defender\MpClient.dll"));
        // SAFETY: a zero-terminated absolute path; it stays loaded for the process.
        let module: HMODULE = unsafe {
            LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_WITH_ALTERED_SEARCH_PATH,
            )
        };
        if module.is_null() {
            return Err(io::Error::last_os_error());
        }
        let export = |name: &core::ffi::CStr| {
            // SAFETY: the module is loaded; the name is zero-terminated ASCII.
            unsafe { GetProcAddress(module, name.as_ptr().cast()) }
                .ok_or_else(|| io::Error::other("this Defender cannot stop a scan from outside"))
        };
        let open = export(c"MpManagerOpen")?;
        let control = export(c"MpScanControl")?;
        let close = export(c"MpHandleClose")?;
        // SAFETY: these exports have the signatures Microsoft documents for them.
        let open: Open = unsafe { std::mem::transmute(open) };
        // SAFETY: as above.
        let control: Control = unsafe { std::mem::transmute(control) };
        // SAFETY: as above.
        let close: Close = unsafe { std::mem::transmute(close) };
        let mut manager: Handle = std::ptr::null_mut();
        // SAFETY: the first argument is reserved and must be 0; `manager` is writable.
        let opened = unsafe { open(0, &raw mut manager) };
        if opened < 0 {
            return Err(io::Error::other(format!(
                "Defender could not be reached (0x{opened:08X})"
            )));
        }
        // SAFETY: `manager` is the open handle from above.
        let answer = unsafe { control(manager, ABORT) };
        // SAFETY: closes the handle opened above, once.
        unsafe { close(manager) };
        if answer < 0 {
            return Err(io::Error::other(format!(
                "Defender did not stop the scan (0x{answer:08X})"
            )));
        }
        Ok(())
    }

    pub fn hibernation_on() -> io::Result<bool> {
        use windows_sys::Win32::System::Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES};
        // SAFETY: all-zero is a valid value of this plain struct.
        let mut caps: SYSTEM_POWER_CAPABILITIES = unsafe { std::mem::zeroed() };
        // SAFETY: `caps` is writable and the size the call expects.
        if unsafe { GetPwrCapabilities(&raw mut caps) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(caps.HiberFilePresent != 0)
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    fn none() -> io::Result<()> {
        Err(io::Error::other("only on Windows"))
    }
    pub fn announce_environment_change() -> io::Result<()> {
        none()
    }
    pub fn create_restore_point(_: &str) -> io::Result<()> {
        none()
    }
    pub fn remove_restore_point(_: u32) -> io::Result<()> {
        none()
    }
    pub fn flush_dns_cache() -> io::Result<()> {
        none()
    }
    pub fn restart_windows() -> io::Result<()> {
        none()
    }
    pub fn clear_event_log(_: &str) -> io::Result<()> {
        none()
    }
    pub fn set_hibernation(_: bool) -> io::Result<()> {
        none()
    }
    pub fn hibernation_on() -> io::Result<bool> {
        Err(io::Error::other("only on Windows"))
    }
    pub fn stop_defender_scan() -> io::Result<()> {
        none()
    }
    pub fn program_data_folder() -> io::Result<std::path::PathBuf> {
        none().map(|()| std::path::PathBuf::new())
    }
    pub fn program_files_folder() -> io::Result<std::path::PathBuf> {
        none().map(|()| std::path::PathBuf::new())
    }
    pub fn personal_folders() -> Vec<std::path::PathBuf> {
        Vec::new()
    }
    pub fn controlled_folders() -> Vec<std::path::PathBuf> {
        Vec::new()
    }
    pub fn documents_folder() -> io::Result<std::path::PathBuf> {
        none().map(|()| std::path::PathBuf::new())
    }
    pub fn downloads_folder() -> io::Result<std::path::PathBuf> {
        none().map(|()| std::path::PathBuf::new())
    }
    pub fn program_files_x86_folder() -> io::Result<std::path::PathBuf> {
        none().map(|()| std::path::PathBuf::new())
    }
    pub fn set_firewall(_: i32, _: bool) -> io::Result<()> {
        none()
    }

    pub fn set_firewall_rule_group(_: &str, _: bool) -> io::Result<()> {
        none()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_guarded_folders_hold_documents_but_not_downloads() {
        let guarded = controlled_folders();
        assert!(
            guarded.contains(&documents_folder().unwrap()),
            "{guarded:?}"
        );
        assert!(
            !guarded.contains(&downloads_folder().unwrap()),
            "{guarded:?}"
        );
    }

    /// Flushing the DNS cache only makes the next lookups ask the network again.
    #[test]
    fn the_dns_cache_can_be_flushed() {
        flush_dns_cache().expect("flushes");
    }

    #[test]
    fn a_log_that_does_not_exist_is_an_error() {
        assert!(clear_event_log("NoSuchLogFusionPC").is_err());
    }
}
