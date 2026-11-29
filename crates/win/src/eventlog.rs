//! Writes to the Windows Application log, so Event Viewer and other tools see what FusionPC did.

use std::io;

/// How an event shows in Event Viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Information,
    Warning,
}

/// Writes one event to the Application log under `source`. A source that was never registered
/// still works: Event Viewer then shows the text with a note that the source's description is
/// missing.
pub fn report(source: &str, level: Level, id: u32, text: &str) -> io::Result<()> {
    imp::report(source, level, id, text)
}

#[cfg(windows)]
mod imp {
    use std::io;

    use windows_sys::Win32::System::EventLog::{
        DeregisterEventSource, EVENTLOG_INFORMATION_TYPE, EVENTLOG_WARNING_TYPE,
        RegisterEventSourceW, ReportEventW,
    };

    use super::Level;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn report(source: &str, level: Level, id: u32, text: &str) -> io::Result<()> {
        let source_w = wide(source);
        // An event's text is limited to 31,839 characters; a longer one is cut.
        let text_w = wide(&text.chars().take(30_000).collect::<String>());
        // SAFETY: a null server name means this PC; `source_w` is zero-terminated and outlives the
        // call.
        let handle = unsafe { RegisterEventSourceW(std::ptr::null(), source_w.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let kind = match level {
            Level::Information => EVENTLOG_INFORMATION_TYPE,
            Level::Warning => EVENTLOG_WARNING_TYPE,
        };
        let strings = [text_w.as_ptr()];
        // SAFETY: `handle` is open; one string is passed, and `strings` and the text it points to
        // outlive the call; no user id and no raw data.
        let ok = unsafe {
            ReportEventW(
                handle,
                kind,
                0,
                id,
                std::ptr::null_mut(),
                1,
                0,
                strings.as_ptr(),
                std::ptr::null(),
            )
        };
        let result = if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        // SAFETY: `handle` came from RegisterEventSourceW and is closed once.
        unsafe { DeregisterEventSource(handle) };
        result
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    use super::Level;

    pub fn report(_: &str, _: Level, _: u32, _: &str) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the event log only exists on Windows",
        ))
    }
}
