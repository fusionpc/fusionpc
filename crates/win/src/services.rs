//! Windows services through the Service Control Manager: list them, read one's state, start,
//! stop, and change how one starts. What `sc.exe` and `Get-CimInstance Win32_Service` do.
//!
//! Errors carry Windows' own code (`raw_os_error`), so callers can tell "already running" (1056),
//! "not started" (1062) and "no such service" (1060) from real failures.

use std::io;

/// One service as the Service Control Manager lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub name: String,
    pub display: String,
    pub state: State,
    pub start: Start,
    /// Starts a little after Windows has (only meaningful for [`Start::Auto`]).
    pub delayed: bool,
    /// The command line it runs, as registered.
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Stopped,
    Running,
    /// Starting, stopping, paused, ...
    Changing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Boot,
    System,
    Auto,
    Manual,
    Disabled,
}

/// How a service should start, for [`set_start`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    Auto,
    DelayedAuto,
    Manual,
    Disabled,
}

pub const ERROR_SERVICE_ALREADY_RUNNING: i32 = 1056;
pub const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;
pub const ERROR_SERVICE_NOT_ACTIVE: i32 = 1062;

/// Every Win32 service (not drivers). Needs no rights.
pub fn list() -> io::Result<Vec<Service>> {
    imp::list()
}

/// The state of service `name`; `Ok(None)` when there is no such service.
pub fn state(name: &str) -> io::Result<Option<State>> {
    match imp::state(name) {
        Err(e) if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST) => Ok(None),
        other => other.map(Some),
    }
}

/// Asks service `name` to start. Does not wait for it to be running.
pub fn start(name: &str) -> io::Result<()> {
    imp::start(name)
}

/// Asks service `name` to stop. Does not wait for it to be stopped.
pub fn stop(name: &str) -> io::Result<()> {
    imp::stop(name)
}

/// Changes how service `name` starts. Needs administrator rights.
pub fn set_start(name: &str, mode: StartMode) -> io::Result<()> {
    imp::set_start(name, mode)
}

/// Waits up to `timeout` for service `name` to reach `wanted` (a missing service counts as
/// stopped).
pub fn wait_for(name: &str, wanted: State, timeout: std::time::Duration) -> io::Result<()> {
    let started = std::time::Instant::now();
    loop {
        match state(name)? {
            None if wanted == State::Stopped => return Ok(()),
            Some(now) if now == wanted => return Ok(()),
            _ => {}
        }
        if started.elapsed() >= timeout {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("the {name} service did not change state in time"),
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

fn state_from(code: u32) -> State {
    match code {
        1 => State::Stopped,
        4 => State::Running,
        _ => State::Changing,
    }
}

fn start_from(code: u32) -> Start {
    match code {
        0 => Start::Boot,
        1 => Start::System,
        2 => Start::Auto,
        4 => Start::Disabled,
        _ => Start::Manual,
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::{Service, StartMode, State, start_from, state_from};
    use std::io;
    use windows_sys::Win32::System::Services::{
        ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
        ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW, OpenSCManagerW, OpenServiceW,
        QUERY_SERVICE_CONFIGW, QueryServiceConfig2W, QueryServiceConfigW, QueryServiceStatusEx,
        SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE,
        SC_STATUS_PROCESS_INFO, SERVICE_CHANGE_CONFIG, SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
        SERVICE_CONTROL_STOP, SERVICE_DELAYED_AUTO_START_INFO, SERVICE_NO_CHANGE,
        SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_START, SERVICE_STATE_ALL,
        SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_WIN32, StartServiceW,
    };

    struct Handle(SC_HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from OpenSCManagerW or OpenServiceW and is closed once.
            unsafe { CloseServiceHandle(self.0) };
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    /// A zero-terminated UTF-16 string at `ptr`, or empty.
    unsafe fn read(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0;
        // SAFETY: the caller passes a zero-terminated string inside a buffer it owns.
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` characters were just read from `ptr`.
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
    }

    fn manager(access: u32) -> io::Result<Handle> {
        // SAFETY: null names mean this PC's active database.
        let handle = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), access) };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Handle(handle))
        }
    }

    fn open(name: &str, access: u32) -> io::Result<Handle> {
        let scm = manager(SC_MANAGER_CONNECT)?;
        let name_w = wide(name);
        // SAFETY: the manager handle is open; the name is zero-terminated.
        let handle = unsafe { OpenServiceW(scm.0, name_w.as_ptr(), access) };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Handle(handle))
        }
    }

    /// Calls `fill(buffer, size, needed)` with a buffer that grows until it fits.
    fn sized(mut fill: impl FnMut(*mut u8, u32, &mut u32) -> bool) -> io::Result<Vec<u64>> {
        let mut buffer: Vec<u64> = vec![0; 512];
        loop {
            let size = u32::try_from(buffer.len() * 8).unwrap_or(u32::MAX);
            let mut needed = 0_u32;
            if fill(buffer.as_mut_ptr().cast(), size, &mut needed) {
                return Ok(buffer);
            }
            let error = io::Error::last_os_error();
            // ERROR_INSUFFICIENT_BUFFER and ERROR_MORE_DATA.
            if !matches!(error.raw_os_error(), Some(122 | 234)) || needed <= size {
                return Err(error);
            }
            buffer.resize(needed as usize / 8 + 1, 0);
        }
    }

    fn config(service: &Handle) -> io::Result<(u32, String)> {
        let buffer = sized(|buf, size, needed| {
            // SAFETY: `buf` holds `size` bytes, 8-byte aligned; `needed` is writable.
            unsafe { QueryServiceConfigW(service.0, buf.cast(), size, needed) != 0 }
        })?;
        // SAFETY: the call above filled the buffer with a QUERY_SERVICE_CONFIGW whose strings
        // point inside the same buffer.
        unsafe {
            let config = &*buffer.as_ptr().cast::<QUERY_SERVICE_CONFIGW>();
            Ok((config.dwStartType, read(config.lpBinaryPathName)))
        }
    }

    fn delayed(service: &Handle) -> bool {
        sized(|buf, size, needed| {
            // SAFETY: as in `config`.
            unsafe {
                QueryServiceConfig2W(
                    service.0,
                    SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                    buf,
                    size,
                    needed,
                ) != 0
            }
        })
        // SAFETY: the buffer holds a SERVICE_DELAYED_AUTO_START_INFO.
        .map(|b| unsafe {
            (*b.as_ptr().cast::<SERVICE_DELAYED_AUTO_START_INFO>()).fDelayedAutostart != 0
        })
        .unwrap_or(false)
    }

    pub fn list() -> io::Result<Vec<Service>> {
        let scm = manager(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE)?;
        let mut count = 0_u32;
        let buffer = sized(|buf, size, needed| {
            let mut resume = 0_u32;
            // SAFETY: `buf` holds `size` bytes; the out values are writable; no group filter.
            unsafe {
                EnumServicesStatusExW(
                    scm.0,
                    SC_ENUM_PROCESS_INFO,
                    SERVICE_WIN32,
                    SERVICE_STATE_ALL,
                    buf,
                    size,
                    needed,
                    &raw mut count,
                    &raw mut resume,
                    std::ptr::null(),
                ) != 0
            }
        })?;
        // SAFETY: the call filled `count` entries at the start of the buffer, whose strings
        // point inside it.
        let entries = unsafe {
            std::slice::from_raw_parts(
                buffer.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(),
                count as usize,
            )
        };
        let mut services = Vec::with_capacity(entries.len());
        for entry in entries {
            // SAFETY: as above.
            let (name, display) = unsafe { (read(entry.lpServiceName), read(entry.lpDisplayName)) };
            let opened = open(&name, SERVICE_QUERY_CONFIG).ok();
            let (start, path) = opened
                .as_ref()
                .and_then(|s| config(s).ok())
                .unwrap_or((3, String::new()));
            services.push(Service {
                delayed: start == 2 && opened.as_ref().is_some_and(delayed),
                name,
                display,
                state: state_from(entry.ServiceStatusProcess.dwCurrentState),
                start: start_from(start),
                path,
            });
        }
        Ok(services)
    }

    pub fn state(name: &str) -> io::Result<State> {
        let service = open(name, SERVICE_QUERY_STATUS)?;
        // SAFETY: a plain C structure for which all zeroes is a valid value.
        let mut status: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
        let mut needed = 0_u32;
        // SAFETY: `status` is exactly the size passed; `needed` is writable.
        let ok = unsafe {
            QueryServiceStatusEx(
                service.0,
                SC_STATUS_PROCESS_INFO,
                (&raw mut status).cast(),
                std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &raw mut needed,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(state_from(status.dwCurrentState))
    }

    pub fn start(name: &str) -> io::Result<()> {
        let service = open(name, SERVICE_START)?;
        // SAFETY: no arguments are passed to the service.
        if unsafe { StartServiceW(service.0, 0, std::ptr::null()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn stop(name: &str) -> io::Result<()> {
        let service = open(name, SERVICE_STOP)?;
        // SAFETY: a plain C structure for which all zeroes is a valid value.
        let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: `status` is writable.
        if unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &raw mut status) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn set_start(name: &str, mode: StartMode) -> io::Result<()> {
        let service = open(name, SERVICE_CHANGE_CONFIG | SERVICE_QUERY_CONFIG)?;
        let start = match mode {
            StartMode::Auto | StartMode::DelayedAuto => 2,
            StartMode::Manual => 3,
            StartMode::Disabled => 4,
        };
        // SAFETY: only the start type changes; every other argument is "no change" or null.
        let ok = unsafe {
            ChangeServiceConfigW(
                service.0,
                SERVICE_NO_CHANGE,
                start,
                SERVICE_NO_CHANGE,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if start == 2 {
            let info = SERVICE_DELAYED_AUTO_START_INFO {
                fDelayedAutostart: i32::from(mode == StartMode::DelayedAuto),
            };
            // SAFETY: `info` is the structure this level expects and outlives the call.
            let ok = unsafe {
                ChangeServiceConfig2W(
                    service.0,
                    SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                    (&raw const info).cast(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{Service, StartMode, State};
    use std::io;

    fn none<T>() -> io::Result<T> {
        Err(io::Error::other("services exist only on Windows"))
    }
    pub fn list() -> io::Result<Vec<Service>> {
        none()
    }
    pub fn state(_: &str) -> io::Result<State> {
        none()
    }
    pub fn start(_: &str) -> io::Result<()> {
        none()
    }
    pub fn stop(_: &str) -> io::Result<()> {
        none()
    }
    pub fn set_start(_: &str, _: StartMode) -> io::Result<()> {
        none()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_event_log_service_is_listed_running_and_a_made_up_one_is_missing() {
        let all = list().expect("lists");
        let event_log = all
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case("EventLog"))
            .expect("EventLog");
        assert_eq!(
            (event_log.state, event_log.start),
            (State::Running, Start::Auto)
        );
        assert!(
            event_log.path.to_lowercase().contains("svchost"),
            "{event_log:?}"
        );
        assert_eq!(state("EventLog").expect("reads"), Some(State::Running));
        assert_eq!(state("NoSuchServiceFusionPC").expect("reads"), None);
        assert_eq!(
            stop("NoSuchServiceFusionPC")
                .expect_err("missing")
                .raw_os_error(),
            Some(ERROR_SERVICE_DOES_NOT_EXIST)
        );
    }
}
