//! How much memory this PC has and how much is free, for the Overview. Read-only.

use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub total: u64,
    pub available: u64,
}

pub fn memory() -> io::Result<Memory> {
    imp::memory()
}

#[cfg(windows)]
mod imp {
    use std::io;

    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    use super::Memory;

    pub fn memory() -> io::Result<Memory> {
        // SAFETY: all-zero is a valid MEMORYSTATUSEX; dwLength is set before the call as required.
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).unwrap_or(0);
        // SAFETY: `status` is a valid, writable MEMORYSTATUSEX with its length filled in.
        let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Memory {
            total: status.ullTotalPhys,
            available: status.ullAvailPhys,
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    use super::Memory;

    pub fn memory() -> io::Result<Memory> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only available on Windows",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn this_pc_reports_its_memory() {
        let memory = memory().expect("memory");
        assert!(memory.total > 0 && memory.available <= memory.total);
    }
}
