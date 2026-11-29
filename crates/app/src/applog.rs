//! The app's log: `%APPDATA%\FusionPC\logs\fusionpc.log`, for a bug report. A start from the
//! Start menu has no console, so this file is where an internal error is written down: what
//! failed, where, and a backtrace when `RUST_BACKTRACE=1`.
//!
//! A panic on the window's thread or a page's worker is written here before the app
//! stops or the worker ends, so the log says what went wrong even without a console.
//!
//! Each start moves the previous log to `fusionpc.1.log` (and that one to `.2`), so the log of
//! a run that went wrong survives the next start. The file stops growing at 16 MiB. Writing is
//! best effort: a log that cannot be written never stops the app. Nothing personal is written:
//! no file contents, no typed text, no passwords.

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

/// The file stops growing here.
const CAP: u64 = 16 * 1024 * 1024;

/// The open log and how much this run has written to it.
static LOG: Mutex<Option<(File, u64)>> = Mutex::new(None);

fn log() -> MutexGuard<'static, Option<(File, u64)>> {
    // A panic while writing cannot leave the file in a state worth refusing.
    LOG.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `%APPDATA%\FusionPC\logs`.
pub fn folder() -> Option<PathBuf> {
    fusionpc_core::appsettings::data_dir().map(|dir| dir.join("logs"))
}

/// Opens this run's log, keeping the two before it, and writes the first line.
pub fn start() {
    if let Some(dir) = folder() {
        start_in(&dir);
    }
}

fn start_in(dir: &std::path::Path) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let name = |n: &str| dir.join(format!("fusionpc{n}.log"));
    // A rename replaces what is there; a missing file is not a problem.
    _ = std::fs::rename(name(".1"), name(".2"));
    _ = std::fs::rename(name(""), name(".1"));
    if let Ok(file) = File::create(name("")) {
        *log() = Some((file, 0));
    }
    info(&format!(
        "FusionPC {} started ({}, {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH,
        if fusionpc_win::is_elevated() == Some(true) {
            "administrator"
        } else {
            "standard user"
        },
    ));
}

fn write(level: &str, text: &str) {
    let mut guard = log();
    let Some((file, written)) = guard.as_mut() else {
        return;
    };
    if *written >= CAP {
        return;
    }
    let line = format!(
        "{} {level} {text}\n",
        fusionpc_core::dates::utc_stamp(SystemTime::now())
    );
    if file
        .write_all(line.as_bytes())
        .and_then(|()| file.flush())
        .is_ok()
    {
        *written = written.saturating_add(u64::try_from(line.len()).unwrap_or(u64::MAX));
    }
}

pub fn info(text: &str) {
    write("info", text);
}

pub fn error(text: &str) {
    write("error", text);
}

/// Writes every panic to the log (where it happened, and a backtrace when `RUST_BACKTRACE=1`)
/// before the default handling.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::capture();
        let trace = match backtrace.status() {
            std::backtrace::BacktraceStatus::Captured => format!("\n{backtrace}"),
            _ => String::new(),
        };
        error(&format!("internal error: {info}{trace}"));
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_before_start_does_nothing_and_does_not_fail() {
        // No log is open in a test run that never started one; this must simply return.
        info("nothing");
    }

    #[test]
    fn a_start_keeps_the_two_logs_before_it_and_a_panic_is_written_down() {
        let dir = std::env::temp_dir().join(format!("fusionpc-applog-{}", std::process::id()));
        start_in(&dir);
        info("first run");
        start_in(&dir);
        install_panic_hook();
        _ = std::thread::spawn(|| panic!("worker broke")).join();
        let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap_or_default();
        assert!(read("fusionpc.1.log").contains("first run"));
        let now = read("fusionpc.log");
        assert!(
            now.contains("FusionPC") && now.contains(" started "),
            "{now}"
        );
        assert!(
            now.contains("error internal error") && now.contains("worker broke"),
            "{now}"
        );
        assert!(!now.contains("first run"));
        // Later tests in this process write nowhere.
        *log() = None;
        // Test-only: removes the folder this test made under the system temp dir.
        #[allow(clippy::disallowed_methods)]
        let _ = std::fs::remove_dir_all(&dir);
    }
}
