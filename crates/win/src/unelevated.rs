//! Starting a program without administrator rights from an elevated FusionPC, for what Windows
//! refuses to elevated callers (WinGet's COM interface). The program gets the token of the
//! desktop's own process (Explorer), the way Windows' own shell does it, so it runs as the
//! person signed in, at normal rights. Callers decide what may be started; this only starts it
//! and waits.

use std::io;
use std::path::Path;
use std::time::Duration;

/// Starts `program` with the command line `arguments` (already quoted) at normal rights, with no
/// window, waits up to `timeout`, and returns its exit code.
pub fn run(program: &Path, arguments: &str, timeout: Duration) -> io::Result<u32> {
    imp::run(program, arguments, timeout)
}

/// Who this process runs as and who the desktop belongs to, as SID strings (`S-1-5-21-…`), and
/// this process's account as `DOMAIN\name`. They differ when a standard account ran FusionPC as
/// administrator with another account's password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounts {
    pub process_sid: String,
    pub desktop_sid: String,
    pub process_account: String,
}

/// Reads [`Accounts`]. An error when there is no desktop (a service, a scheduled task without
/// one) or a token cannot be read.
pub fn accounts() -> io::Result<Accounts> {
    imp::accounts()
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use std::io;
    use std::path::Path;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::Security::{
        DuplicateTokenEx, SecurityImpersonation, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID,
        TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, CreateProcessWithTokenW, GetExitCodeProcess, OpenProcess,
        OpenProcessToken, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
        TerminateProcess, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

    struct Owned(HANDLE);

    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: a handle this module opened, closed once.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn checked(handle: HANDLE) -> io::Result<Owned> {
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Owned(handle))
        }
    }

    /// The SID (as a string) and `DOMAIN\name` of the user a token belongs to.
    fn token_user(token: HANDLE) -> io::Result<(String, String)> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
        use windows_sys::Win32::Security::{
            GetTokenInformation, LookupAccountSidW, SID_NAME_USE, TOKEN_USER, TokenUser,
        };
        let mut needed = 0_u32;
        // SAFETY: asks for the size only; `needed` is writable.
        unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &raw mut needed) };
        let words = (needed as usize).div_ceil(size_of::<u64>()).max(1);
        let mut buffer = vec![0_u64; words];
        // SAFETY: `buffer` is writable for `needed` bytes and 8-byte aligned, as TOKEN_USER needs.
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &raw mut needed,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call filled a TOKEN_USER at the start of the buffer, which outlives `sid`.
        let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `sid` is valid; `text` receives a LocalAlloc'd string freed below.
        if unsafe { ConvertSidToStringSidW(sid, &raw mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a zero-terminated string from the call above, freed once after reading.
        let sid_text = unsafe {
            let mut length = 0;
            while *text.add(length) != 0 {
                length += 1;
            }
            let read = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            read
        };
        let mut name = [0_u16; 256];
        let mut domain = [0_u16; 256];
        let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
        let mut kind: SID_NAME_USE = 0;
        // SAFETY: the buffers are writable for the lengths given.
        let named = unsafe {
            LookupAccountSidW(
                std::ptr::null(),
                sid,
                name.as_mut_ptr(),
                &raw mut name_len,
                domain.as_mut_ptr(),
                &raw mut domain_len,
                &raw mut kind,
            )
        } != 0;
        let account = if named {
            let name = String::from_utf16_lossy(name.get(..name_len as usize).unwrap_or(&[]));
            let domain = String::from_utf16_lossy(domain.get(..domain_len as usize).unwrap_or(&[]));
            if domain.is_empty() {
                name
            } else {
                format!(r"{domain}\{name}")
            }
        } else {
            sid_text.clone()
        };
        Ok((sid_text, account))
    }

    pub fn accounts() -> io::Result<super::Accounts> {
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut own: HANDLE = std::ptr::null_mut();
        // SAFETY: the pseudo handle of this process; `own` receives a handle owned below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut own) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let own = Owned(own);
        let (process_sid, process_account) = token_user(own.0)?;
        let desktop = desktop_token()?;
        let (desktop_sid, _) = token_user(desktop.0)?;
        Ok(super::Accounts {
            process_sid,
            desktop_sid,
            process_account,
        })
    }

    /// A primary token copied from the desktop's process.
    fn desktop_token() -> io::Result<Owned> {
        // SAFETY: takes no arguments; null when there is no desktop (a service, a remote session
        // before sign-in).
        let shell = unsafe { GetShellWindow() };
        if shell.is_null() {
            return Err(io::Error::other(
                "there is no desktop to borrow normal rights from",
            ));
        }
        let mut pid = 0_u32;
        // SAFETY: a window handle and a writable process id.
        unsafe { GetWindowThreadProcessId(shell, &raw mut pid) };
        // SAFETY: asks for the least access that allows opening its token.
        let process = checked(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: the process handle is open; `token` receives a handle owned below.
        if unsafe { OpenProcessToken(process.0, TOKEN_DUPLICATE, &raw mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = Owned(token);
        let mut primary: HANDLE = std::ptr::null_mut();
        let access = TOKEN_QUERY
            | TOKEN_ASSIGN_PRIMARY
            | TOKEN_DUPLICATE
            | TOKEN_ADJUST_DEFAULT
            | TOKEN_ADJUST_SESSIONID;
        // SAFETY: the token is open for duplication; default security; `primary` is writable.
        if unsafe {
            DuplicateTokenEx(
                token.0,
                access,
                std::ptr::null(),
                SecurityImpersonation,
                TokenPrimary,
                &raw mut primary,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Owned(primary))
    }

    pub fn run(program: &Path, arguments: &str, timeout: Duration) -> io::Result<u32> {
        let token = desktop_token()?;
        let program_w: Vec<u16> = program
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // CreateProcessWithTokenW may write into the command line, so it gets its own buffer.
        let mut command: Vec<u16> = format!("\"{}\" {arguments}", program.display())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let folder: Vec<u16> = program
            .parent()
            .map(|p| p.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_default()
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            ..STARTUPINFOW::default()
        };
        let mut started = PROCESS_INFORMATION::default();
        // SAFETY: the token is a primary token; every string is zero-terminated and outlives the
        // call; no environment block (the token's own is used).
        let ok = unsafe {
            CreateProcessWithTokenW(
                token.0,
                0,
                program_w.as_ptr(),
                command.as_mut_ptr(),
                CREATE_NO_WINDOW,
                std::ptr::null(),
                folder.as_ptr(),
                &raw const startup,
                &raw mut started,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let process = Owned(started.hProcess);
        drop(Owned(started.hThread));
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: the process handle is open.
        match unsafe { WaitForSingleObject(process.0, millis) } {
            WAIT_OBJECT_0 => {}
            WAIT_TIMEOUT => {
                // SAFETY: the process handle is open; it is our own helper that ran too long.
                unsafe { TerminateProcess(process.0, 1) };
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the helper did not finish in time",
                ));
            }
            _ => return Err(io::Error::last_os_error()),
        }
        let mut code = 0_u32;
        // SAFETY: the process has ended; `code` is writable.
        if unsafe { GetExitCodeProcess(process.0, &raw mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(code)
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::path::Path;
    use std::time::Duration;

    pub fn run(_: &Path, _: &str, _: Duration) -> io::Result<u32> {
        Err(io::Error::other("only on Windows"))
    }

    pub fn accounts() -> io::Result<super::Accounts> {
        Err(io::Error::other("only on Windows"))
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn this_test_runs_as_the_person_at_the_desktop() {
        let found = super::accounts().expect("accounts");
        assert!(found.process_sid.starts_with("S-1-5-"), "{found:?}");
        assert_eq!(found.process_sid, found.desktop_sid, "{found:?}");
        assert!(!found.process_account.is_empty());
    }
}
