//! The few Win32 calls FusionPC needs, each behind a safe function. This is the only crate in the
//! workspace that may contain `unsafe`; keep it small and give every block a `SAFETY` note.

use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;

pub mod automation;
pub mod delete;
pub mod diskcleanup;
pub mod dns;
pub mod drivers;
pub mod eventlog;
pub mod features;
pub mod icon;
pub mod monitor;
pub mod msi;
pub mod net;
pub mod packages;
pub mod picker;
pub mod power;
pub mod registry;
pub mod security;
pub mod services;
pub mod system;
pub mod tasks;
pub mod text;
pub mod typeset;
pub mod unelevated;
pub mod volume;
pub mod window;
pub mod winget;
pub mod winupdate;
pub mod wmi;

/// Whether Windows wants interface animations: the "Animation effects" switch in Settings, Accessibility,
/// Visual effects. `true` when the answer cannot be read (the default people expect).
pub fn animations_enabled() -> bool {
    imp::animations_enabled()
}

/// How many lines one notch of the mouse wheel scrolls, as set in Settings, Bluetooth & devices,
/// Mouse; `None` when it is set to a screen at a time or cannot be read.
pub fn wheel_scroll_lines() -> Option<u32> {
    imp::wheel_scroll_lines()
}

/// How long the pointer rests on something before its tooltip shows, as Windows' own tooltips
/// wait: the double-click time (500 ms unless changed in Mouse settings), kept within 100 ms to
/// 5 s so a damaged setting can neither flash tips nor hide them.
pub fn tooltip_delay() -> std::time::Duration {
    std::time::Duration::from_millis(u64::from(imp::double_click_ms().clamp(100, 5000)))
}

/// Held for as long as this is the only running copy of the app. Dropping it lets another start.
pub struct SingleInstance(#[allow(dead_code)] imp::Guard);

/// Claims the right to be the only running copy named `name`. `None` means another copy already
/// holds it.
pub fn single_instance(name: &str) -> Option<SingleInstance> {
    imp::single_instance(name).map(SingleInstance)
}

/// Brings the window titled `title` to the front (used when a second copy is started). Returns
/// whether a window was found.
pub fn focus_window(title: &str) -> bool {
    imp::focus_window(title)
}

/// Shows Windows' own message box with a warning icon and OK, and waits for OK. For the rare
/// message that must be said before (or without) the app's window.
pub fn show_warning(title: &str, text: &str) {
    imp::show_warning(title, text)
}

/// Puts the calling thread ahead of this program's other threads, so a window's thread draws
/// while readings keep every core busy. Only this program's own threads are passed: it is one
/// step above normal, never the levels Windows keeps for its own work. Returns whether Windows
/// agreed.
pub fn put_this_thread_first() -> bool {
    imp::put_this_thread_first()
}

/// Makes Ctrl+C (and Ctrl+Break) set `flag` instead of ending the program, so a clean can stop
/// between items. A second press ends the program the usual way, in case it is stuck. Returns
/// whether the handler was installed.
pub fn cancel_on_ctrl_c(flag: &'static AtomicBool) -> bool {
    imp::cancel_on_ctrl_c(flag)
}

/// The folder Windows is installed in, as Windows itself says (not `%SystemRoot%`, which a
/// process can be started with any value of). `None` if it cannot be read.
pub fn windows_folder() -> Option<std::path::PathBuf> {
    imp::windows_folder()
}

/// Whether this process runs with administrator rights (an elevated token). `None` if Windows
/// cannot say; callers should then not refuse work on that basis.
pub fn is_elevated() -> Option<bool> {
    imp::is_elevated()
}

/// Whether this copy of Windows is activated, asked of Windows' licensing on every call: it
/// changes when the person activates Windows. `None` if Windows cannot say.
pub fn is_activated() -> Option<bool> {
    imp::is_activated()
}

/// Starts this program again with `arguments`, asking Windows for administrator rights (the UAC
/// prompt). The new copy runs in its own window; this one is not closed. An error means it was not
/// started, including when the person says no to the prompt.
pub fn relaunch_elevated(arguments: &str) -> io::Result<()> {
    imp::relaunch_elevated(arguments)
}

/// The kind of processor Windows runs on (not the kind this program was built for).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum Architecture {
    X86,
    X64,
    Arm64,
    Unknown,
}

impl Architecture {
    /// The name used in the cleanup catalog's `architectures` lists.
    pub fn name(self) -> &'static str {
        match self {
            Architecture::X86 => "x86",
            Architecture::X64 => "x64",
            Architecture::Arm64 => "arm64",
            Architecture::Unknown => "unknown",
        }
    }
}

/// What this program is running on, and whether it is running through emulation (an x64 or x86
/// build on an Arm64 PC, or an x86 build on x64 Windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Platform {
    pub native: Architecture,
    pub emulated: bool,
}

/// The processor architecture of this PC and whether this program runs emulated.
pub fn platform() -> Platform {
    imp::platform()
}

/// How long Windows has been running since the last full start (Fast Startup does not count as
/// a restart for this, which is the point: it shows how long since a real restart).
pub fn uptime() -> std::time::Duration {
    imp::uptime()
}

/// How far this PC's clock is ahead of UTC right now, in seconds (negative west of Greenwich),
/// daylight saving included. 0 when Windows cannot say.
pub fn utc_offset_seconds() -> i64 {
    imp::utc_offset_seconds()
}

/// A program that has a file open.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Locker {
    pub pid: u32,
    /// The name Windows shows for it (for example `Notepad`).
    pub name: String,
}

/// Which programs are using `path` right now, according to Windows' Restart Manager. Empty if none
/// (or if Windows cannot tell). Read-only: nothing is closed.
pub fn lockers(path: &Path) -> io::Result<Vec<Locker>> {
    imp::lockers(path)
}

/// Asks Windows to remove `path` (a file or an empty folder) the next time it starts, before
/// anything can open it. Needs administrator rights.
pub fn delete_at_restart(path: &Path) -> io::Result<()> {
    imp::delete_at_restart(path)
}

/// Whether Windows is in a high-contrast theme (Settings, Accessibility, Contrast themes). `false`
/// when the answer cannot be read.
pub fn high_contrast() -> bool {
    imp::high_contrast()
}

/// Empties the clipboard (whatever was copied is gone). Fails if another program has the clipboard
/// open at that moment; try again.
pub fn clear_clipboard() -> io::Result<()> {
    imp::clear_clipboard()
}

/// The roots of the fixed (internal) drives, like `C:\\`, in letter order.
pub fn fixed_drives() -> Vec<String> {
    imp::fixed_drives()
}

/// The roots of the removable drives with something in them (USB sticks, memory cards), like
/// `D:\\`, in letter order. A USB hard disk usually counts as fixed instead.
pub fn removable_drives() -> Vec<String> {
    imp::removable_drives()
}

/// The file system of a drive like `C:\`, as Windows names it ("NTFS", "exFAT", "FAT32",
/// "ReFS"), or `None` when there is no readable volume. Needs no rights.
pub fn file_system(root: &str) -> Option<String> {
    imp::file_system(root)
}

/// A physical disk as its storage driver describes it. Read straight from the driver: quick, and
/// needs no rights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskDevice {
    /// Windows' number for it, as in `\\.\PhysicalDrive0`.
    pub number: u32,
    /// Maker and model, like "Samsung SSD 980 PRO 1TB".
    pub name: String,
    pub size: u64,
    /// `Some(true)` for an SSD, `Some(false)` for a spinning disk, `None` when it does not say.
    pub ssd: Option<bool>,
    /// Plugged in through USB.
    pub usb: bool,
    /// Degrees Celsius, when the disk reports it.
    pub temperature: Option<i16>,
    /// Percent of its rated life used, from an NVMe disk's health log.
    pub wear: Option<u8>,
    /// Whether an NVMe disk's health log raises a critical warning (spare space low, read-only,
    /// too hot, failing); `None` when it has no such log.
    pub critical: Option<bool>,
}

/// The number of the physical disk a drive like `C:\` is on, or `None` when Windows does not say
/// (no volume, or one spread over several disks).
pub fn disk_number(root: &str) -> Option<u32> {
    imp::disk_number(root)
}

/// The physical disk with that number, or `None` when there is none.
pub fn disk_device(number: u32) -> Option<DiskDevice> {
    imp::disk_device(number)
}

/// This process's console screen: a program given it as its output prints as it would to a
/// window, at once (into a pipe, `defrag` holds its progress back in 4 KB pieces), and what it
/// printed is read back from the screen. `None` when this process has no console.
pub struct ConsoleScreen {
    file: std::fs::File,
}

impl ConsoleScreen {
    pub fn open() -> Option<ConsoleScreen> {
        imp::open_console_screen().map(|file| ConsoleScreen { file })
    }

    /// A handle to give a program as its output and error output.
    pub fn for_program(&self) -> io::Result<std::fs::File> {
        self.file.try_clone()
    }

    /// The row the cursor is on: where the next program's output starts.
    pub fn cursor_row(&self) -> Option<i32> {
        imp::console_cursor_row(&self.file)
    }

    /// The rows from `from` to the cursor's, each with its trailing spaces cut.
    pub fn rows_from(&self, from: i32) -> Vec<String> {
        imp::console_rows(&self.file, from)
    }

    /// Makes a console with no window (a background run's) wide and tall, so long lines do not
    /// wrap and the start of a long run is kept. A console with a window, someone's terminal, is
    /// left as it is.
    pub fn widen_when_hidden(&self) {
        imp::widen_hidden_console(&self.file);
    }
}

/// A scheduled task as Task Scheduler reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskState {
    pub enabled: bool,
    /// When it last ran and when it runs next, in seconds since 1970 (UTC); `None` for never.
    pub last_run: Option<i64>,
    pub next_run: Option<i64>,
}

/// The task `name` in Task Scheduler's folder `folder` (like `\Microsoft\Windows\Defrag`), read
/// through Task Scheduler's own interface; `Ok(None)` when there is no such task. Read-only, and
/// needs no rights for Windows' own tasks.
pub fn scheduled_task(folder: &str, name: &str) -> io::Result<Option<TaskState>> {
    imp::scheduled_task(folder, name)
}

/// An OLE automation date (days since 1899-12-30, local time, as Task Scheduler gives them) in
/// seconds since 1970, UTC; `None` for zero, Task Scheduler's "never".
fn ole_date_to_unix(date: f64, utc_offset: i64) -> Option<i64> {
    const DAYS_1899_TO_1970: f64 = 25_569.0;
    (date > 0.0).then(|| ((date - DAYS_1899_TO_1970) * 86_400.0).round() as i64 - utc_offset)
}

/// One event from an event log: when it was written (UTC, like `2026-10-26T19:03:12.5Z`) and
/// its data values in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoggedEvent {
    pub time: String,
    /// The event's number in its log (like 100), 0 if the XML had none.
    pub id: u32,
    pub data: Vec<String>,
    /// The `Name` of each data value, in the same order (empty for unnamed ones).
    pub names: Vec<String>,
}

impl LoggedEvent {
    /// The data value called `name`, if the event has one.
    pub fn named(&self, name: &str) -> Option<&str> {
        self.names
            .iter()
            .position(|n| n == name)
            .and_then(|at| self.data.get(at))
            .map(String::as_str)
    }
}

/// The newest `max` events of `channel` (like "Application") that `xpath` selects, newest first.
/// Read-only.
pub fn read_events(channel: &str, xpath: &str, max: usize) -> io::Result<Vec<LoggedEvent>> {
    imp::read_events(channel, xpath, max)
        .map(|xmls| xmls.iter().filter_map(|x| event_from_xml(x)).collect())
}

/// What a storage driver's device descriptor says: maker and model, and whether it is on USB.
fn parse_device_descriptor(bytes: &[u8]) -> Option<(String, bool)> {
    const BUS_USB: u32 = 7;
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let string_at = |at: usize| -> String {
        match word(at).map(|o| o as usize) {
            Some(offset) if offset > 0 && offset < bytes.len() => {
                let tail = &bytes[offset..];
                let end = tail.iter().position(|b| *b == 0).unwrap_or(tail.len());
                String::from_utf8_lossy(&tail[..end]).trim().to_string()
            }
            _ => String::new(),
        }
    };
    let vendor = string_at(12);
    let product = string_at(16);
    let usb = word(28)? == BUS_USB;
    let name = if vendor.is_empty() || product.to_lowercase().starts_with(&vendor.to_lowercase()) {
        product
    } else if product.is_empty() {
        vendor
    } else {
        format!("{vendor} {product}")
    };
    Some((name, usb))
}

/// The bus a storage driver's device descriptor names: NVMe is 17.
fn is_nvme(bytes: &[u8]) -> bool {
    const BUS_NVME: u32 = 17;
    bytes
        .get(28..32)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        == Some(BUS_NVME)
}

/// The time and data of an event from its XML, as the event log renders it.
fn event_from_xml(xml: &str) -> Option<LoggedEvent> {
    let after = xml
        .split_once("SystemTime='")
        .or_else(|| xml.split_once("SystemTime=\""))?
        .1;
    let time = after.split(['\'', '"']).next()?.to_string();
    let id = xml
        .split_once("<EventID")
        .and_then(|(_, rest)| rest.split_once('>'))
        .and_then(|(_, rest)| rest.split('<').next())
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0);
    let mut data = Vec::new();
    let mut names = Vec::new();
    let mut rest = xml.split_once("<EventData>").map_or("", |(_, r)| r);
    rest = rest.split("</EventData>").next().unwrap_or("");
    for piece in rest.split("<Data").skip(1) {
        let head = piece.split('>').next().unwrap_or("");
        names.push(
            head.split_once("Name=")
                .and_then(|(_, r)| {
                    let quote = r.chars().next()?;
                    r[1..].split(quote).next()
                })
                .map(unescape)
                .unwrap_or_default(),
        );
        let value = match piece.split_once('>') {
            // `<Data/>` or `<Data Name='x'/>`: empty.
            Some((head, _)) if head.ends_with('/') => String::new(),
            Some((_, body)) => body.split("</Data>").next().unwrap_or("").to_string(),
            None => String::new(),
        };
        data.push(unescape(&value));
    }
    Some(LoggedEvent {
        time,
        id,
        data,
        names,
    })
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Why a folder could not be removed now: files in it are loaded by a running program, and Windows
/// removes them at the next restart.
pub const FILES_IN_USE: &str =
    "some files in it are in use, so Windows can only remove them when it restarts";

/// Opens `file` with `parameters` the way double-clicking it would (Windows asks for
/// administrator rights itself if the program needs them). Used to start a program's own
/// uninstaller. An error means it was not started.
pub fn shell_open(file: &str, parameters: &str) -> io::Result<()> {
    imp::shell_open(file, parameters)
}

/// Whether `file` starts a program: a shortcut or an `.exe` that is there, or a Windows app's
/// `shell:AppsFolder\<family>!<app>`.
fn starts_a_program(file: &str) -> bool {
    file.get(..17)
        .is_some_and(|start| start.eq_ignore_ascii_case(r"shell:AppsFolder\"))
        || std::path::Path::new(file).is_file()
}

/// Starts the program `file` (a shortcut, an `.exe` or a Windows app's `shell:AppsFolder\…`) as
/// the person signed in, the way the Start menu does: from an elevated FusionPC it goes through
/// Explorer, so the program does not inherit administrator rights (Slack, among others, quits at
/// once when started elevated). Otherwise as [`shell_open`].
pub fn open_as_user(file: &str) -> io::Result<()> {
    if is_elevated() == Some(true) && starts_a_program(file) {
        imp::open_through_explorer(file)
    } else {
        shell_open(file, "")
    }
}

/// A program started by [`shell_open_process`]: its process id, and how it ended.
#[derive(Debug)]
pub struct Launched {
    pid: u32,
    /// The process handle, kept as a number so this can move between threads; closed on drop.
    handle: usize,
}

impl Launched {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The exit code once the program has ended; `None` while it runs, or when Windows will not
    /// say.
    pub fn exit_code(&self) -> Option<u32> {
        imp::exit_code(self.handle)
    }
}

impl Drop for Launched {
    fn drop(&mut self) {
        imp::close(self.handle);
    }
}

/// Like [`shell_open`], and also gives the process that was started, when Windows tells (it does
/// not for a document opened by another program that is already running). That lets the caller
/// see when the program ends, and how.
pub fn shell_open_process(file: &str, parameters: &str) -> io::Result<Option<Launched>> {
    imp::shell_open_process(file, parameters)
}

/// Like [`shell_open_process`], through Windows' "Run as administrator": Windows asks the person
/// first. For a program that needs administrator rights but does not ask for them itself (some
/// uninstallers of programs installed for everyone end at once, reporting success, without them).
/// A declined prompt is error 1223.
pub fn shell_open_process_as_admin(file: &str, parameters: &str) -> io::Result<Option<Launched>> {
    imp::shell_open_process_verb("runas", file, parameters)
}

/// Every running process as (its id, the id of the process that started it). A process whose
/// starter has ended still names it, which is how the programs an uninstaller started in turn are
/// followed.
pub fn process_parents() -> io::Result<Vec<(u32, u32)>> {
    Ok(imp::processes()?
        .into_iter()
        .map(|(pid, parent, _)| (pid, parent))
        .collect())
}

/// Every running process as (its id, its program's file name, like `Dism.exe`). Readable by any
/// account, for any process.
pub fn process_names() -> io::Result<Vec<(u32, String)>> {
    Ok(imp::processes()?
        .into_iter()
        .map(|(pid, _, name)| (pid, name))
        .collect())
}

/// Every running process whose program file Windows tells this account: (its id, its program's
/// file name, its full path). Processes of other accounts, or protected ones, are left out.
pub fn process_paths() -> io::Result<Vec<(u32, String, std::path::PathBuf)>> {
    Ok(imp::processes()?
        .into_iter()
        .filter_map(|(pid, _, name)| imp::image_path(pid).map(|path| (pid, name, path)))
        .collect())
}

/// Lets the programs this process starts from now on stop on Ctrl+C. Windows passes "ignore
/// Ctrl+C" on from a process to the ones it starts, which would make [`send_ctrl_c`] do nothing to
/// them; call this before starting a program that may need stopping. Returns whether it worked.
pub fn allow_ctrl_c_in_children() -> bool {
    imp::allow_ctrl_c_in_children()
}

/// Presses Ctrl+C in the console of process `pid`, as a person would in its window, so a console
/// program stops cleanly (Windows' optimizer then records the run as cancelled). To do it this
/// process leaves its own console and ignores Ctrl+C from then on, so it is meant for a
/// short-lived helper (`fusionpc-cli disk stop`), never the app.
pub fn send_ctrl_c(pid: u32) -> io::Result<()> {
    imp::send_ctrl_c(pid)
}

/// Ends process `pid` at once. Only the last resort when [`send_ctrl_c`] gets no answer.
pub fn end_process(pid: u32) -> io::Result<()> {
    imp::end_process(pid)
}

/// What the Recycle Bin holds, summed over all drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecycleBinInfo {
    pub bytes: u64,
    pub items: u64,
}

/// Size and item count of the Recycle Bin.
pub fn recycle_bin_info() -> io::Result<RecycleBinInfo> {
    imp::recycle_bin_info()
}

/// Empties the Recycle Bin on every drive, without asking or showing progress. Files in it cannot
/// be restored afterwards. An already empty bin is not an error.
pub fn empty_recycle_bin() -> io::Result<()> {
    imp::empty_recycle_bin()
}

/// Removes one System Restore point by its number (`SRRemoveRestorePoint`), leaving the others.
pub fn remove_restore_point(number: u32) -> io::Result<()> {
    system::remove_restore_point(number)
}

/// Moves `path` (absolute) to the Recycle Bin instead of deleting it. Windows may still ask the
/// person what to do when the item is too large for the bin or its drive has none; that is on
/// purpose, because the alternative is deleting it for good without asking.
pub fn move_to_recycle_bin(path: &Path) -> io::Result<()> {
    imp::move_to_recycle_bin(path)
}

/// Whether a path may still be there after looking it up: only "not found" proves it is gone. A
/// lookup that failed otherwise (a folder above it that cannot be read) says nothing.
fn may_be_there<T>(lookup: &io::Result<T>) -> bool {
    !matches!(lookup, Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// The error for `SHFileOperationW`'s nonzero `code` when moving a path to the Recycle Bin;
/// `still_there` says whether the path exists after the call. 0x2 and 0x3 (file or path not
/// found) and the DE_* values 0x7C and 0x402 (bad path) mean there was nothing there only when
/// nothing is: Windows gives them for paths that exist too, and a path still there was not moved.
fn recycle_error(code: i32, still_there: bool) -> io::Error {
    // 0x78 is access denied: something in it can only be changed as administrator.
    if code == 0x78 {
        return io::Error::new(
            io::ErrorKind::PermissionDenied,
            "needs administrator rights (run FusionPC as administrator and try again)",
        );
    }
    // On a folder still there, 0x7C means files in it are in use (an uninstaller leaves its
    // loaded DLLs as `.to_delete` for a restart).
    if code == 0x7C && still_there {
        return io::Error::other(format!("{FILES_IN_USE} (code 0x{code:X})"));
    }
    let kind = if !still_there && matches!(code, 0x2 | 0x3 | 0x7C | 0x402) {
        io::ErrorKind::NotFound
    } else {
        io::ErrorKind::Other
    };
    io::Error::new(
        kind,
        format!("Windows would not move it to the Recycle Bin (code 0x{code:X})"),
    )
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::path::Path;

    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};

    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetLogicalDrives, MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW,
    };
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
    use windows_sys::Win32::System::RestartManager::{
        RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources, RmStartSession,
    };
    use windows_sys::Win32::System::SystemInformation::{
        GetTickCount64, IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386,
    };
    use windows_sys::Win32::System::Threading::{
        CreateMutexW, GetCurrentProcess, IsWow64Process2, OpenProcessToken,
    };
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOERRORUI, FOF_SILENT, SHERB_NOCONFIRMATION,
        SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW, SHFILEOPSTRUCTW, SHFileOperationW,
        SHQUERYRBINFO, SHQueryRecycleBinW, ShellExecuteW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MessageBoxW,
        SPI_GETCLIENTAREAANIMATION, SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow, ShowWindow,
        SystemParametersInfoW,
    };

    /// UTF-16 with a terminating zero, as Win32 wants it.
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    static CANCEL_FLAG: AtomicPtr<AtomicBool> = AtomicPtr::new(std::ptr::null_mut());

    /// Runs on a thread Windows creates, so it only touches an atomic.
    unsafe extern "system" fn on_ctrl(kind: u32) -> i32 {
        if kind != CTRL_C_EVENT && kind != CTRL_BREAK_EVENT {
            return 0;
        }
        let flag = CANCEL_FLAG.load(Ordering::SeqCst);
        if flag.is_null() {
            return 0;
        }
        // SAFETY: the pointer came from a `&'static AtomicBool` in `cancel_on_ctrl_c`.
        let already = unsafe { (*flag).swap(true, Ordering::SeqCst) };
        // Handled the first time; the second press falls through to the default (end the program).
        i32::from(!already)
    }

    pub fn cancel_on_ctrl_c(flag: &'static AtomicBool) -> bool {
        CANCEL_FLAG.store(std::ptr::from_ref(flag).cast_mut(), Ordering::SeqCst);
        // SAFETY: `on_ctrl` has the signature Windows expects and lives for the whole program.
        unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) != 0 }
    }

    pub fn allow_ctrl_c_in_children() -> bool {
        // SAFETY: a null handler with FALSE only clears this process's "ignore Ctrl+C" attribute.
        unsafe { SetConsoleCtrlHandler(None, 0) != 0 }
    }

    pub fn send_ctrl_c(pid: u32) -> io::Result<()> {
        use windows_sys::Win32::System::Console::{
            AttachConsole, FreeConsole, GenerateConsoleCtrlEvent,
        };
        // SAFETY: plain calls on this process's console: leave it, join `pid`'s, ignore Ctrl+C
        // here so only the others on that console act on it.
        unsafe {
            FreeConsole();
            if AttachConsole(pid) == 0 {
                return Err(io::Error::last_os_error());
            }
            SetConsoleCtrlHandler(None, 1);
        }
        // SAFETY: as above; group 0 is every process on the console just joined.
        let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) } != 0;
        let error = io::Error::last_os_error();
        // Windows delivers the event on threads of its own; stay on the console until it has.
        std::thread::sleep(std::time::Duration::from_millis(500));
        // SAFETY: leaving the console joined above.
        unsafe { FreeConsole() };
        if sent { Ok(()) } else { Err(error) }
    }

    pub fn end_process(pid: u32) -> io::Result<()> {
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_TERMINATE, TerminateProcess,
        };
        // SAFETY: opening a process by id; a null handle is checked before use.
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `handle` is the live handle opened above, closed exactly once here.
        let ended = unsafe { TerminateProcess(handle, 1) } != 0;
        let error = io::Error::last_os_error();
        // SAFETY: same handle, closed once.
        unsafe { CloseHandle(handle) };
        if ended { Ok(()) } else { Err(error) }
    }

    pub fn windows_folder() -> Option<std::path::PathBuf> {
        use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
        let mut buffer = [0_u16; 300];
        // SAFETY: the buffer holds the number of characters passed.
        let len = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) }
            as usize;
        (len > 0 && len < buffer.len())
            .then(|| std::path::PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
    }

    pub fn is_activated() -> Option<bool> {
        use windows_sys::Win32::Security::Authentication::Identity::{
            SL_GEN_STATE_IS_GENUINE, SL_GENUINE_STATE, SLIsGenuineLocal,
        };
        use windows_sys::core::GUID;
        // Windows' own application id in the Software Licensing service.
        const WINDOWS: GUID = GUID::from_u128(0x55c9_2734_d682_4d71_983e_d6ec_3f16_059f);
        let mut state: SL_GENUINE_STATE = 0;
        // SAFETY: the id and the state are valid for the call; the UI options may be null.
        let result = unsafe { SLIsGenuineLocal(&WINDOWS, &raw mut state, std::ptr::null_mut()) };
        (result >= 0).then_some(state == SL_GEN_STATE_IS_GENUINE)
    }

    pub fn is_elevated() -> Option<bool> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing; `token` is a
        // valid, writable HANDLE for the call.
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) };
        if opened == 0 {
            return None;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0u32;
        // SAFETY: `token` is the open token from above; `elevation` is a writable TOKEN_ELEVATION
        // and the length passed is its size, which is what TokenElevation writes.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &raw mut returned,
            )
        };
        // SAFETY: `token` came from a successful OpenProcessToken and is closed exactly once.
        unsafe { CloseHandle(token) };
        (ok != 0).then_some(elevation.TokenIsElevated != 0)
    }

    pub fn platform() -> super::Platform {
        let mut process = 0u16;
        let mut native = 0u16;
        // SAFETY: GetCurrentProcess is a pseudo handle; both out pointers are valid u16s.
        let ok = unsafe { IsWow64Process2(GetCurrentProcess(), &raw mut process, &raw mut native) };
        let architecture = if ok == 0 {
            // Older Windows: fall back to what this program was built for.
            if cfg!(target_arch = "aarch64") {
                super::Architecture::Arm64
            } else if cfg!(target_arch = "x86_64") {
                super::Architecture::X64
            } else {
                super::Architecture::X86
            }
        } else {
            match native {
                IMAGE_FILE_MACHINE_ARM64 => super::Architecture::Arm64,
                IMAGE_FILE_MACHINE_AMD64 => super::Architecture::X64,
                IMAGE_FILE_MACHINE_I386 => super::Architecture::X86,
                _ => super::Architecture::Unknown,
            }
        };
        // `process` is 0 (unknown) when the program runs natively.
        super::Platform {
            native: architecture,
            emulated: ok != 0 && process != 0,
        }
    }

    pub fn uptime() -> std::time::Duration {
        // SAFETY: takes no arguments.
        std::time::Duration::from_millis(unsafe { GetTickCount64() })
    }

    pub fn utc_offset_seconds() -> i64 {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
        use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
        let as_ticks =
            |t: FILETIME| (i64::from(t.dwHighDateTime) << 32) | i64::from(t.dwLowDateTime);
        let mut utc = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut local = utc;
        // SAFETY: `utc` is a valid FILETIME to write to.
        unsafe { GetSystemTimeAsFileTime(&raw mut utc) };
        // SAFETY: both point to valid FILETIMEs for the call.
        if unsafe { FileTimeToLocalFileTime(&raw const utc, &raw mut local) } == 0 {
            return 0;
        }
        // FILETIME counts 100 ns ticks; round to whole minutes, as time zones are.
        (as_ticks(local) - as_ticks(utc)) / 10_000_000 / 60 * 60
    }

    pub fn lockers(path: &Path) -> io::Result<Vec<super::Locker>> {
        const ERROR_MORE_DATA: u32 = 234;
        let mut session = 0u32;
        // The session key buffer is CCH_RM_SESSION_KEY + 1 UTF-16 units.
        let mut key = [0u16; 33];
        // SAFETY: `session` and `key` are valid, writable and the size Windows documents.
        let started = unsafe { RmStartSession(&raw mut session, 0, key.as_mut_ptr()) };
        if started != 0 {
            return Err(io::Error::from_raw_os_error(started as i32));
        }
        let file = wide(&path.to_string_lossy());
        let files = [file.as_ptr()];
        // SAFETY: `files` holds one pointer to a zero-terminated UTF-16 path that outlives the call;
        // no applications or services are registered (null pointers with zero counts).
        let registered = unsafe {
            RmRegisterResources(
                session,
                1,
                files.as_ptr(),
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
            )
        };
        let result = if registered != 0 {
            Err(io::Error::from_raw_os_error(registered as i32))
        } else {
            let (mut needed, mut count, mut reasons) = (0u32, 0u32, 0u32);
            // First ask how many there are, then fetch them.
            // SAFETY: the out pointers are valid; a null array with a zero count is how the size is asked.
            let first = unsafe {
                RmGetList(
                    session,
                    &raw mut needed,
                    &raw mut count,
                    std::ptr::null_mut(),
                    &raw mut reasons,
                )
            };
            if first == 0 {
                Ok(Vec::new())
            } else if first != ERROR_MORE_DATA {
                Err(io::Error::from_raw_os_error(first as i32))
            } else {
                let mut infos: Vec<RM_PROCESS_INFO> =
                    vec![RM_PROCESS_INFO::default(); needed as usize];
                count = needed;
                // SAFETY: `infos` has room for `count` entries, which is what is passed.
                let second = unsafe {
                    RmGetList(
                        session,
                        &raw mut needed,
                        &raw mut count,
                        infos.as_mut_ptr(),
                        &raw mut reasons,
                    )
                };
                if second != 0 {
                    Err(io::Error::from_raw_os_error(second as i32))
                } else {
                    Ok(infos
                        .iter()
                        .take(count as usize)
                        .map(|info| {
                            let end = info
                                .strAppName
                                .iter()
                                .position(|c| *c == 0)
                                .unwrap_or(info.strAppName.len());
                            super::Locker {
                                pid: info.Process.dwProcessId,
                                name: String::from_utf16_lossy(&info.strAppName[..end]),
                            }
                        })
                        .collect())
                }
            }
        };
        // SAFETY: closes the session opened above, exactly once.
        unsafe { RmEndSession(session) };
        result
    }

    pub fn delete_at_restart(path: &Path) -> io::Result<()> {
        let from = wide(&path.to_string_lossy());
        // SAFETY: `from` is a zero-terminated UTF-16 path; a null destination with this flag means
        // "delete at the next restart".
        let ok =
            unsafe { MoveFileExW(from.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn high_contrast() -> bool {
        const SPI_GETHIGHCONTRAST: u32 = 0x0042;
        let mut info = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            dwFlags: 0,
            lpszDefaultScheme: std::ptr::null_mut(),
        };
        // SAFETY: `info` is a writable HIGHCONTRASTW with cbSize set, as SPI_GETHIGHCONTRAST
        // requires; the scheme name pointer is only written by Windows if it is given a buffer.
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETHIGHCONTRAST, info.cbSize, (&raw mut info).cast(), 0)
        };
        ok != 0 && info.dwFlags & HCF_HIGHCONTRASTON != 0
    }

    pub fn clear_clipboard() -> io::Result<()> {
        // SAFETY: a null window handle means the clipboard is opened for the current task.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the clipboard is open and owned by this thread until it is closed below.
        let emptied = unsafe { EmptyClipboard() } != 0;
        let error = io::Error::last_os_error();
        // SAFETY: closes the clipboard opened above.
        unsafe { CloseClipboard() };
        if emptied { Ok(()) } else { Err(error) }
    }

    pub fn fixed_drives() -> Vec<String> {
        const DRIVE_FIXED: u32 = 3;
        drives_of_type(DRIVE_FIXED)
    }

    pub fn removable_drives() -> Vec<String> {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        const DRIVE_REMOVABLE: u32 = 2;
        use windows_sys::Win32::Foundation::ERROR_NOT_READY;
        drives_of_type(DRIVE_REMOVABLE)
            .into_iter()
            // An empty card reader still has a letter, and Windows says it is not ready. A stick
            // that a check holds for itself answers "access denied" instead, and stays listed.
            .filter(|root| {
                let root_w = wide(root);
                let mut total = 0_u64;
                // SAFETY: `root_w` is zero-terminated and outlives the call; `total` is writable
                // and the other outputs may be null.
                let ok = unsafe {
                    GetDiskFreeSpaceExW(
                        root_w.as_ptr(),
                        std::ptr::null_mut(),
                        &raw mut total,
                        std::ptr::null_mut(),
                    ) != 0
                };
                // SAFETY: reads this thread's last error, set by the call above.
                ok || unsafe { GetLastError() } != ERROR_NOT_READY
            })
            .collect()
    }

    pub fn file_system(root: &str) -> Option<String> {
        use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
        let root_w = wide(root);
        let mut name = [0u16; 64];
        // SAFETY: `root_w` is zero-terminated; `name` is a writable buffer of the length given;
        // the outputs not wanted are null.
        let ok = unsafe {
            GetVolumeInformationW(
                root_w.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                name.as_mut_ptr(),
                name.len() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        Some(String::from_utf16_lossy(&name[..len])).filter(|n| !n.is_empty())
    }

    /// A device opened for asking only (no read or write rights), closed on drop.
    struct Device(HANDLE);

    impl Drop for Device {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful CreateFileW and is closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open_device(path: &str) -> Option<Device> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        let path_w = wide(path);
        // SAFETY: `path_w` is zero-terminated and outlives the call; no security attributes or
        // template. Access 0 only allows asking the device about itself, which needs no rights.
        let handle = unsafe {
            CreateFileW(
                path_w.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        (handle != INVALID_HANDLE_VALUE && !handle.is_null()).then_some(Device(handle))
    }

    /// Sends `code` with `input`; the bytes the driver wrote into `output`, or `None`.
    fn ioctl(device: &Device, code: u32, input: &[u8], output: &mut [u8]) -> Option<usize> {
        use windows_sys::Win32::System::IO::DeviceIoControl;
        let mut returned = 0_u32;
        // SAFETY: `device` is open; both buffers are valid for the lengths given and outlive the
        // call, which is synchronous (no OVERLAPPED).
        let ok = unsafe {
            DeviceIoControl(
                device.0,
                code,
                input.as_ptr().cast(),
                u32::try_from(input.len()).ok()?,
                output.as_mut_ptr().cast(),
                u32::try_from(output.len()).ok()?,
                &raw mut returned,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(returned as usize)
    }

    /// A STORAGE_PROPERTY_QUERY for `property`, standard query, followed by `extra`.
    fn property_query(property: i32, extra: &[u8]) -> Vec<u8> {
        let mut query = Vec::with_capacity(12 + extra.len());
        query.extend_from_slice(&property.to_le_bytes());
        query.extend_from_slice(&0_i32.to_le_bytes());
        if extra.is_empty() {
            query.extend_from_slice(&[0; 4]);
        } else {
            query.extend_from_slice(extra);
        }
        query
    }

    pub fn disk_number(root: &str) -> Option<u32> {
        use windows_sys::Win32::Storage::FileSystem::IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS;
        let volume = open_device(&format!(r"\\.\{}", root.trim_end_matches(['\\', '/'])))?;
        // VOLUME_DISK_EXTENTS with room for one extent: the count, then DiskNumber at 8.
        let mut out = [0_u8; 32];
        let got = ioctl(&volume, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], &mut out)?;
        let count = u32::from_le_bytes(out[0..4].try_into().ok()?);
        (got >= 12 && count == 1).then(|| u32::from_le_bytes([out[8], out[9], out[10], out[11]]))
    }

    pub fn disk_device(number: u32) -> Option<super::DiskDevice> {
        use windows_sys::Win32::System::Ioctl::{
            IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_STORAGE_QUERY_PROPERTY, StorageDeviceProperty,
            StorageDeviceProtocolSpecificProperty, StorageDeviceSeekPenaltyProperty,
            StorageDeviceTemperatureProperty,
        };
        let disk = open_device(&format!(r"\\.\PhysicalDrive{number}"))?;

        let mut descriptor = vec![0_u8; 1024];
        let got = ioctl(
            &disk,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &property_query(StorageDeviceProperty, &[]),
            &mut descriptor,
        )?;
        descriptor.truncate(got);
        let (name, usb) = super::parse_device_descriptor(&descriptor)?;

        // DISK_GEOMETRY_EX: the 24-byte DISK_GEOMETRY, then DiskSize.
        let mut geometry = [0_u8; 256];
        let size = ioctl(&disk, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], &mut geometry)
            .filter(|got| *got >= 32)
            .map_or(0, |_| {
                u64::from_le_bytes([
                    geometry[24],
                    geometry[25],
                    geometry[26],
                    geometry[27],
                    geometry[28],
                    geometry[29],
                    geometry[30],
                    geometry[31],
                ])
            });

        // DEVICE_SEEK_PENALTY_DESCRIPTOR: Version, Size, then IncursSeekPenalty.
        let mut penalty = [0_u8; 12];
        let ssd = ioctl(
            &disk,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &property_query(StorageDeviceSeekPenaltyProperty, &[]),
            &mut penalty,
        )
        .filter(|got| *got >= 9)
        .map(|_| penalty[8] == 0);

        // STORAGE_TEMPERATURE_DATA_DESCRIPTOR: the first STORAGE_TEMPERATURE_INFO is at 24, its
        // Temperature (Celsius) at 26.
        let mut heat = [0_u8; 128];
        let mut temperature = ioctl(
            &disk,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &property_query(StorageDeviceTemperatureProperty, &[]),
            &mut heat,
        )
        .filter(|got| *got >= 28 && u16::from_le_bytes([heat[12], heat[13]]) > 0)
        .map(|_| i16::from_le_bytes([heat[26], heat[27]]))
        .filter(|c| *c > 0);

        // NVMe's SMART / health information log (page 2), through STORAGE_PROTOCOL_SPECIFIC_DATA:
        // protocol NVMe (3), data type log page (2), page 2, data right after the 40-byte header.
        let (mut wear, mut critical) = (None, None);
        if super::is_nvme(&descriptor) {
            const HEADER: u32 = 40;
            const LOG: u32 = 512;
            let mut request = Vec::with_capacity(40);
            for value in [3_u32, 2, 2, 0, HEADER, LOG, 0, 0, 0, 0] {
                request.extend_from_slice(&value.to_le_bytes());
            }
            let query = property_query(StorageDeviceProtocolSpecificProperty, &request);
            let mut buffer = query.clone();
            buffer.resize(8 + (HEADER + LOG) as usize, 0);
            let input = buffer.clone();
            if let Some(got) = ioctl(&disk, IOCTL_STORAGE_QUERY_PROPERTY, &input, &mut buffer) {
                // STORAGE_PROTOCOL_DATA_DESCRIPTOR: Version, Size, then the protocol data header,
                // whose ProtocolDataOffset (at 16 in it) counts from the header's start.
                let offset = u32::from_le_bytes([buffer[24], buffer[25], buffer[26], buffer[27]]);
                let start = 8 + offset as usize;
                if got >= start + 6 {
                    let log = &buffer[start..];
                    critical = Some(log[0] != 0);
                    wear = Some(log[5]);
                    let kelvin = i32::from(u16::from_le_bytes([log[1], log[2]]));
                    if temperature.is_none() && kelvin > 273 {
                        temperature = i16::try_from(kelvin - 273).ok();
                    }
                }
            }
        }

        Some(super::DiskDevice {
            number,
            name,
            size,
            ssd,
            usb,
            temperature,
            wear,
            critical,
        })
    }

    pub fn open_console_screen() -> Option<std::fs::File> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        let name = wide("CONOUT$");
        // SAFETY: `name` is zero-terminated and outlives the call; no security attributes or
        // template. CONOUT$ is this process's console screen, if it has a console.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return None;
        }
        // SAFETY: `handle` was just opened, is owned by nobody else, and the File closes it.
        Some(unsafe { std::fs::File::from_raw_handle(handle) })
    }

    fn screen_info(
        file: &std::fs::File,
    ) -> Option<windows_sys::Win32::System::Console::CONSOLE_SCREEN_BUFFER_INFO> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Console::{
            CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo,
        };
        // SAFETY: CONSOLE_SCREEN_BUFFER_INFO is plain data; all zeroes is a valid value.
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the handle is the open console screen `file` owns; `info` is writable.
        let ok = unsafe { GetConsoleScreenBufferInfo(file.as_raw_handle(), &raw mut info) };
        (ok != 0).then_some(info)
    }

    pub fn console_cursor_row(file: &std::fs::File) -> Option<i32> {
        screen_info(file).map(|info| i32::from(info.dwCursorPosition.Y))
    }

    pub fn console_rows(file: &std::fs::File, from: i32) -> Vec<String> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Console::{COORD, ReadConsoleOutputCharacterW};
        let Some(info) = screen_info(file) else {
            return Vec::new();
        };
        let width = info.dwSize.X.max(1);
        let last = i32::from(info.dwCursorPosition.Y);
        let from = from.max(0);
        if last < from {
            return Vec::new();
        }
        let count = usize::try_from(last - from + 1).unwrap_or(0);
        let mut chars = vec![0_u16; count * width as usize];
        let mut read = 0_u32;
        // SAFETY: the handle is the open console screen; `chars` holds the length given; the
        // start is a row inside the screen; `read` is writable.
        let ok = unsafe {
            ReadConsoleOutputCharacterW(
                file.as_raw_handle(),
                chars.as_mut_ptr(),
                u32::try_from(chars.len()).unwrap_or(0),
                COORD {
                    X: 0,
                    Y: i16::try_from(from).unwrap_or(0),
                },
                &raw mut read,
            )
        };
        if ok == 0 {
            return Vec::new();
        }
        chars.truncate(read as usize);
        chars
            .chunks(width as usize)
            .map(|row| String::from_utf16_lossy(row).trim_end().to_string())
            .collect()
    }

    pub fn widen_hidden_console(file: &std::fs::File) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Console::{
            COORD, GetConsoleWindow, SetConsoleScreenBufferSize,
        };
        // SAFETY: no arguments; it only says whether this console has a window.
        if !unsafe { GetConsoleWindow() }.is_null() {
            return;
        }
        // SAFETY: the handle is the open console screen; the size is within the console's limits.
        unsafe {
            SetConsoleScreenBufferSize(file.as_raw_handle(), COORD { X: 300, Y: 9000 });
        }
    }

    pub fn scheduled_task(folder: &str, name: &str) -> io::Result<Option<super::TaskState>> {
        use windows::Win32::{CoCreateInstance, CoInitializeEx, ITaskService, TaskScheduler};
        use windows::core::BSTR;
        // COINIT_MULTITHREADED and CLSCTX_INPROC_SERVER (their headers are not among the
        // features this crate takes).
        const MULTITHREADED: u32 = 0;
        const IN_PROCESS: u32 = 1;
        // SAFETY: initializes COM for this thread; a second call on the same thread, or one in a
        // different mode, only returns a status, which is not needed here.
        let _ = unsafe { CoInitializeEx(None, MULTITHREADED) };
        // SAFETY: TaskScheduler is the CLSID of ITaskService's class; no outer object.
        let service: ITaskService = unsafe { CoCreateInstance(&TaskScheduler, None, IN_PROCESS) }
            .map_err(io::Error::other)?;
        let empty = windows::Win32::VARIANT::default();
        // SAFETY: empty VARIANTs connect to this PC as the current person.
        unsafe { service.Connect(&empty, &empty, &empty, &empty) }
            .ok()
            .map_err(io::Error::other)?;
        // SAFETY: the service is connected; the path is a valid BSTR.
        let Ok(found) = (unsafe { service.GetFolder(&BSTR::from(folder)) }) else {
            return Ok(None);
        };
        // SAFETY: the folder came from the service; the name is a valid BSTR.
        let Ok(task) = (unsafe { found.GetTask(&BSTR::from(name)) }) else {
            return Ok(None);
        };
        let offset = utc_offset_seconds();
        // SAFETY: plain property reads on a registered task.
        let (enabled, last, next) = unsafe {
            (
                task.Enabled().map_err(io::Error::other)?,
                task.LastRunTime().unwrap_or(0.0),
                task.NextRunTime().unwrap_or(0.0),
            )
        };
        Ok(Some(super::TaskState {
            enabled: enabled != 0,
            last_run: super::ole_date_to_unix(last, offset),
            next_run: super::ole_date_to_unix(next, offset),
        }))
    }

    /// An event log handle, closed on drop.
    struct Evt(isize);

    impl Drop for Evt {
        fn drop(&mut self) {
            use windows_sys::Win32::System::EventLog::EvtClose;
            // SAFETY: the handle came from EvtQuery or EvtNext and is closed exactly once.
            unsafe { EvtClose(self.0) };
        }
    }

    pub fn read_events(channel: &str, xpath: &str, max: usize) -> io::Result<Vec<String>> {
        use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS};
        use windows_sys::Win32::System::EventLog::{
            EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection, EvtRender,
            EvtRenderEventXml,
        };
        let channel_w = wide(channel);
        let xpath_w = wide(xpath);
        // SAFETY: both strings are zero-terminated and outlive the call; session 0 is this PC.
        let query = unsafe {
            EvtQuery(
                0,
                channel_w.as_ptr(),
                xpath_w.as_ptr(),
                EvtQueryChannelPath | EvtQueryReverseDirection,
            )
        };
        if query == 0 {
            return Err(io::Error::last_os_error());
        }
        let query = Evt(query);
        let mut xmls = Vec::new();
        let mut buffer: Vec<u16> = vec![0; 4096];
        while xmls.len() < max {
            let mut handles = [0_isize; 16];
            let mut returned = 0_u32;
            // SAFETY: `handles` has room for the 16 asked for; `returned` is writable.
            let ok = unsafe {
                EvtNext(
                    query.0,
                    16,
                    handles.as_mut_ptr(),
                    5000,
                    0,
                    &raw mut returned,
                )
            };
            if ok == 0 {
                // SAFETY: reads this thread's last error, set by the call above.
                let error = unsafe { GetLastError() };
                if error == ERROR_NO_MORE_ITEMS {
                    break;
                }
                return Err(io::Error::from_raw_os_error(error as i32));
            }
            let events: Vec<Evt> = handles[..returned as usize]
                .iter()
                .map(|h| Evt(*h))
                .collect();
            for event in &events {
                loop {
                    let mut used = 0_u32;
                    let mut count = 0_u32;
                    let bytes = u32::try_from(buffer.len() * 2).unwrap_or(u32::MAX);
                    // SAFETY: `event` is a live event handle; `buffer` holds `bytes` bytes;
                    // `used` and `count` are writable.
                    let ok = unsafe {
                        EvtRender(
                            0,
                            event.0,
                            EvtRenderEventXml,
                            bytes,
                            buffer.as_mut_ptr().cast(),
                            &raw mut used,
                            &raw mut count,
                        )
                    };
                    if ok != 0 {
                        let chars = (used as usize / 2).min(buffer.len());
                        let end = buffer[..chars]
                            .iter()
                            .position(|c| *c == 0)
                            .unwrap_or(chars);
                        xmls.push(String::from_utf16_lossy(&buffer[..end]));
                        break;
                    }
                    // SAFETY: reads this thread's last error, set by the call above.
                    if unsafe { GetLastError() } == ERROR_INSUFFICIENT_BUFFER
                        && (used as usize / 2) > buffer.len()
                    {
                        buffer.resize(used as usize / 2 + 1, 0);
                        continue;
                    }
                    break;
                }
            }
        }
        xmls.truncate(max);
        Ok(xmls)
    }

    fn drives_of_type(kind: u32) -> Vec<String> {
        // SAFETY: takes no arguments and only reads the set of drive letters.
        let mask = unsafe { GetLogicalDrives() };
        (0..26u32)
            .filter(|bit| mask & (1 << bit) != 0)
            .map(|bit| format!("{}:\\", char::from(b'A' + bit as u8)))
            .filter(|root| {
                let root_w = wide(root);
                // SAFETY: `root_w` is a zero-terminated UTF-16 string that outlives the call.
                unsafe { GetDriveTypeW(root_w.as_ptr()) == kind }
            })
            .collect()
    }

    pub fn shell_open(file: &str, parameters: &str) -> io::Result<()> {
        let mut first = launch("open", file, parameters);
        // A file type with no "open" action (a Control Panel item, `.cpl`, has "cplopen") answers
        // code 31; its own default action opens it, as the Run box does.
        if first
            .as_ref()
            .err()
            .is_some_and(|e| e.to_string().ends_with("(code 31)"))
        {
            first = launch("", file, parameters);
        }
        // Some programs (Bitdefender's Security Center) refuse to be started by a program Windows
        // does not know and answer "access denied" (code 5); started by Explorer, as from the Start
        // menu, they open. Only for a file that is there, since Explorer reports success for any name.
        if parameters.is_empty()
            && std::path::Path::new(file).exists()
            && first
                .as_ref()
                .err()
                .is_some_and(|e| e.to_string().ends_with("(code 5)"))
        {
            return launch("open", "explorer.exe", &format!("\"{file}\""));
        }
        first
    }

    /// Opens `file` through the desktop's own shell object (`IShellDispatch2::ShellExecute` of the
    /// desktop window), so it starts in Explorer's process, as the person signed in, without
    /// starting a program to do it. On a thread of its own: the desktop's objects want a
    /// single-threaded apartment, whatever the calling thread has. Waits for Explorer's answer, so
    /// callers with a window to keep drawing call it from a background thread (the app's Catalog
    /// does).
    pub fn open_through_explorer(file: &str) -> io::Result<()> {
        let file = file.to_string();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            const APARTMENT_THREADED: u32 = 2;
            // SAFETY: initializes COM on this new thread, which nothing else uses; undone below
            // after every COM object made here has been released.
            let started = unsafe { windows::Win32::CoInitializeEx(None, APARTMENT_THREADED) };
            let result = desktop_shell_execute(&file);
            if started.is_ok() {
                // SAFETY: pairs the successful CoInitializeEx above, on the same thread.
                unsafe { windows::Win32::CoUninitialize() };
            }
            let _ = send.send(result);
        });
        receive
            .recv()
            .unwrap_or_else(|_| Err(io::Error::other("opening through the desktop failed")))
    }

    fn desktop_shell_execute(file: &str) -> io::Result<()> {
        use windows::Win32::{
            CoCreateInstance, IDispatch, IServiceProvider, IShellBrowser, IShellDispatch2,
            IShellFolderViewDual, IShellWindows, SID_STopLevelBrowser, SVGIO_BACKGROUND,
            SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows, VARIANT,
        };
        use windows::core::{BSTR, Interface};
        const LOCAL_SERVER: u32 = 4;

        let fail = io::Error::other;
        // SAFETY: ShellWindows is the CLSID of IShellWindows' class, served by Explorer.
        let windows: IShellWindows =
            unsafe { CoCreateInstance(&ShellWindows, None, LOCAL_SERVER) }.map_err(fail)?;
        let empty = VARIANT::default();
        let mut window = 0_i32;
        // SAFETY: empty VARIANTs ask for the desktop window itself; `window` is writable.
        let desktop: IDispatch = unsafe {
            windows.FindWindowSW(
                &raw const empty,
                &raw const empty,
                SWC_DESKTOP,
                &raw mut window,
                SWFO_NEEDDISPATCH,
            )
        }
        .map_err(fail)?;
        let provider: IServiceProvider = desktop.cast().map_err(fail)?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: asks for IShellBrowser by its own IID into `raw`, which takes the reference.
        unsafe { provider.QueryService(&SID_STopLevelBrowser, &IShellBrowser::IID, &raw mut raw) }
            .ok()
            .map_err(fail)?;
        // SAFETY: a successful QueryService put an IShellBrowser with one reference in `raw`.
        let browser = unsafe { IShellBrowser::from_raw(raw) };
        // SAFETY: the desktop's browser has an active view.
        let view = unsafe { browser.QueryActiveShellView() }.map_err(fail)?;
        // SAFETY: the background of the desktop's view gives its dispatch object.
        let background: IDispatch =
            unsafe { view.GetItemObject(SVGIO_BACKGROUND as u32) }.map_err(fail)?;
        let folder: IShellFolderViewDual = background.cast().map_err(fail)?;
        // SAFETY: the folder view's Shell.Application object.
        let shell: IShellDispatch2 = unsafe { folder.Application() }
            .map_err(fail)?
            .cast()
            .map_err(fail)?;
        // SAFETY: a valid BSTR and empty VARIANTs: no arguments, its own folder, the default verb
        // and window.
        unsafe { shell.ShellExecute(&BSTR::from(file), &empty, &empty, &empty, &empty) }
            .ok()
            .map_err(fail)
    }

    pub fn exit_code(handle: usize) -> Option<u32> {
        use windows_sys::Win32::System::Threading::GetExitCodeProcess;

        const STILL_ACTIVE: u32 = 259;
        let mut code = 0_u32;
        // SAFETY: `handle` is a live process handle owned by a `Launched`; `code` is writable.
        let ok = unsafe { GetExitCodeProcess(handle as HANDLE, &raw mut code) };
        (ok != 0 && code != STILL_ACTIVE).then_some(code)
    }

    pub fn close(handle: usize) {
        // SAFETY: `handle` came from a successful ShellExecuteExW and is closed exactly once, by
        // the `Launched` that owns it.
        unsafe { CloseHandle(handle as HANDLE) };
    }

    /// Starts `file` with `parameters` the way Explorer starts a shortcut: a temporary shortcut
    /// that holds the arguments is written and handed to `explorer.exe`. For programs that refuse
    /// a start from a program Windows does not know (Bitdefender's installer, code 5) but open from
    /// the Control Panel. The shortcut is replaced at the next call; no process handle comes back.
    fn start_by_shortcut(file: &str, parameters: &str) -> io::Result<()> {
        use windows::Win32::{CoCreateInstance, CoInitializeEx, IPersistFile, IShellLinkW};
        use windows::core::{GUID, Interface, PCWSTR};
        // CLSID_ShellLink, COINIT_MULTITHREADED and CLSCTX_INPROC_SERVER (their headers are not
        // among the features this crate takes).
        const SHELL_LINK: GUID = GUID::from_u128(0x0002_1401_0000_0000_c000_0000_0000_0046);
        const MULTITHREADED: u32 = 0;
        const IN_PROCESS: u32 = 1;

        let path = std::env::temp_dir().join("fusionpc-start.lnk");
        let folder = std::path::Path::new(file)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (target, arguments, folder, saved) = (
            wide(file),
            wide(parameters),
            wide(&folder),
            wide(&path.to_string_lossy()),
        );
        // SAFETY: initializes COM for this thread; a second call on the same thread, or one in a
        // different mode, only returns a status, which is not needed here.
        let _ = unsafe { CoInitializeEx(None, MULTITHREADED) };
        // SAFETY: ShellLink is the CLSID of IShellLinkW's class; no outer object.
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&SHELL_LINK, None, IN_PROCESS) }.map_err(io::Error::other)?;
        // SAFETY: the four strings are zero-terminated UTF-16 that outlive these calls, which copy
        // them into the link.
        unsafe {
            link.SetPath(PCWSTR(target.as_ptr()))
                .ok()
                .map_err(io::Error::other)?;
            link.SetArguments(PCWSTR(arguments.as_ptr()))
                .ok()
                .map_err(io::Error::other)?;
            link.SetWorkingDirectory(PCWSTR(folder.as_ptr()))
                .ok()
                .map_err(io::Error::other)?;
        }
        let persist: IPersistFile = link.cast().map_err(io::Error::other)?;
        // SAFETY: `saved` is a zero-terminated UTF-16 path that outlives the call.
        unsafe { persist.Save(Some(saved.as_ptr()), true) }
            .ok()
            .map_err(io::Error::other)?;
        launch("open", "explorer.exe", &format!("\"{}\"", path.display()))
    }

    pub fn shell_open_process(file: &str, parameters: &str) -> io::Result<Option<super::Launched>> {
        let first = shell_open_process_direct(file, parameters);
        // The refusal of `shell_open` (access denied, which can also come back as "cancelled",
        // 1223, once Windows has shown its own error), but Explorer cannot take arguments, so they
        // go in a shortcut it opens. Only that refusal of a file that is there gets this one try:
        // a file Windows cannot run (193) or a missing one stays an error, not a start.
        let refused = first
            .as_ref()
            .err()
            .and_then(io::Error::raw_os_error)
            .is_some_and(|code| code == 5 || code == 1223);
        if refused && std::path::Path::new(file).exists() {
            return start_by_shortcut(file, parameters).map(|()| None);
        }
        first
    }

    fn shell_open_process_direct(
        file: &str,
        parameters: &str,
    ) -> io::Result<Option<super::Launched>> {
        shell_open_process_verb("open", file, parameters)
    }

    pub fn shell_open_process_verb(
        verb: &str,
        file: &str,
        parameters: &str,
    ) -> io::Result<Option<super::Launched>> {
        use windows_sys::Win32::System::Threading::GetProcessId;
        use windows_sys::Win32::UI::Shell::{
            SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
        };

        let verb = wide(verb);
        let file = wide(file);
        let params = wide(parameters);
        // SAFETY: all-zero is a valid SHELLEXECUTEINFOW (numbers and null pointers).
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0);
        // No error box of Windows' own: a refusal is retried, and a failure is reported by FusionPC.
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        // SAFETY: the three strings are zero-terminated UTF-16 that outlive the call, and `info`
        // is fully initialised with its size set.
        if unsafe { ShellExecuteExW(&raw mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.hProcess.is_null() {
            return Ok(None);
        }
        // SAFETY: `hProcess` is a live process handle we own (NOCLOSEPROCESS).
        let pid = unsafe { GetProcessId(info.hProcess) };
        let handle = info.hProcess as usize;
        if pid == 0 {
            close(handle);
            return Ok(None);
        }
        Ok(Some(super::Launched { pid, handle }))
    }

    pub fn image_path(pid: u32) -> Option<std::path::PathBuf> {
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        };
        // SAFETY: a plain request for a handle that may only query; no pointers.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut length = buffer.len() as u32;
        // SAFETY: `process` is a live handle; `buffer` holds `length` characters.
        let ok = unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                buffer.as_mut_ptr(),
                &raw mut length,
            )
        };
        // SAFETY: the handle came from OpenProcess above and is closed once.
        unsafe { CloseHandle(process) };
        if ok == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(buffer.get(..length as usize)?);
        Some(std::path::PathBuf::from(path))
    }

    pub fn processes() -> io::Result<Vec<(u32, u32, String)>> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };

        // SAFETY: a plain snapshot request with no pointers.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: all-zero is a valid PROCESSENTRY32W; dwSize is set before use as required.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).unwrap_or(0);
        let mut found = Vec::new();
        // SAFETY: `snapshot` is a valid snapshot handle and `entry` is a valid, sized entry.
        let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) } != 0;
        while more {
            let name = &entry.szExeFile;
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            found.push((
                entry.th32ProcessID,
                entry.th32ParentProcessID,
                String::from_utf16_lossy(&name[..len]),
            ));
            // SAFETY: same handle and entry as above.
            more = unsafe { Process32NextW(snapshot, &raw mut entry) } != 0;
        }
        // SAFETY: the snapshot handle came from the successful call above and is closed once.
        unsafe { CloseHandle(snapshot) };
        Ok(found)
    }

    pub fn relaunch_elevated(arguments: &str) -> io::Result<()> {
        let exe = std::env::current_exe()?;
        launch("runas", &exe.to_string_lossy(), arguments)
    }

    /// Starts `file` through the shell with `verb`; an empty verb is the file type's default
    /// action.
    fn launch(verb: &str, file: &str, arguments: &str) -> io::Result<()> {
        if verb == "open" || verb.is_empty() {
            use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
            // SAFETY: takes only a flag; it lets the program started next (or the running copy it
            // hands over to) come to the front instead of flashing its taskbar button.
            unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        }
        let verb = (!verb.is_empty()).then(|| wide(verb));
        let file = wide(file);
        let params = wide(arguments);
        // SAFETY: the strings are zero-terminated UTF-16 that outlive the call; the other pointer
        // arguments are null, which ShellExecuteW allows (no owner window, current directory),
        // and a null verb asks for the file type's default action.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ref().map_or(std::ptr::null(), |verb| verb.as_ptr()),
                file.as_ptr(),
                params.as_ptr(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // ShellExecuteW returns a value greater than 32 on success, an error code otherwise.
        let code = result as usize;
        if code > 32 {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "Windows did not start the program (code {code})"
            )))
        }
    }

    fn hresult(code: i32, what: &str) -> io::Result<()> {
        if code >= 0 {
            Ok(())
        } else {
            Err(io::Error::other(format!("{what} failed (0x{code:08X})")))
        }
    }

    pub fn recycle_bin_info() -> io::Result<super::RecycleBinInfo> {
        let mut info = SHQUERYRBINFO {
            cbSize: size_of::<SHQUERYRBINFO>() as u32,
            i64Size: 0,
            i64NumItems: 0,
        };
        // SAFETY: a null root path means all drives; `info` is a writable SHQUERYRBINFO with
        // cbSize set, as the call requires.
        let code = unsafe { SHQueryRecycleBinW(std::ptr::null(), &raw mut info) };
        hresult(code, "Reading the Recycle Bin")?;
        Ok(super::RecycleBinInfo {
            bytes: u64::try_from(info.i64Size).unwrap_or(0),
            items: u64::try_from(info.i64NumItems).unwrap_or(0),
        })
    }

    pub fn empty_recycle_bin() -> io::Result<()> {
        // Nothing to do for an empty bin, and Windows reports an error for that case on some
        // versions.
        if recycle_bin_info().is_ok_and(|info| info.items == 0) {
            return Ok(());
        }
        // SAFETY: no owner window and no root path (all drives) are allowed by the API; the
        // flags only suppress prompts.
        let code = unsafe {
            SHEmptyRecycleBinW(
                std::ptr::null_mut(),
                std::ptr::null(),
                SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
            )
        };
        hresult(code, "Emptying the Recycle Bin")
    }

    pub fn move_to_recycle_bin(path: &Path) -> io::Result<()> {
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "only absolute paths can be sent to the Recycle Bin",
            ));
        }
        // SHFileOperationW wants a list of paths, each ended by a zero, and the list by a second.
        let mut from = wide(&path.to_string_lossy());
        from.push(0);
        let mut operation = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            fFlags: (FOF_ALLOWUNDO | FOF_NOERRORUI | FOF_SILENT) as u16,
            ..Default::default()
        };
        // SAFETY: `operation` is fully initialised and `from` is a double-zero-terminated UTF-16
        // list that outlives the call; no other pointer in the struct is read for FO_DELETE.
        let code = unsafe { SHFileOperationW(&raw mut operation) };
        if code == 0 && operation.fAnyOperationsAborted == 0 {
            Ok(())
        } else if code == 0 {
            Err(io::Error::other(
                "the move to the Recycle Bin was cancelled",
            ))
        } else {
            // Asked after the call: what is still there was not removed, whatever the code says.
            let still_there = super::may_be_there(&std::fs::symlink_metadata(path));
            Err(super::recycle_error(code, still_there))
        }
    }

    pub fn double_click_ms() -> u32 {
        // SAFETY: GetDoubleClickTime takes no arguments, touches no memory of ours and cannot
        // fail.
        unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() }
    }

    pub fn wheel_scroll_lines() -> Option<u32> {
        const SPI_GETWHEELSCROLLLINES: u32 = 0x0068;
        // "One screen at a time" in Settings.
        const WHEEL_PAGESCROLL: u32 = u32::MAX;
        let mut lines: u32 = 0;
        // SAFETY: `lines` is a valid, writable UINT for the whole call, which is what
        // SPI_GETWHEELSCROLLLINES writes through `pvParam`; uiParam is 0 and fWinIni is 0 as
        // documented for a "get" action.
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, (&raw mut lines).cast(), 0)
        };
        (ok != 0 && lines != WHEEL_PAGESCROLL).then_some(lines)
    }

    pub fn animations_enabled() -> bool {
        let mut enabled: i32 = 1;
        // SAFETY: `enabled` is a valid, writable BOOL for the whole call, which is what
        // SPI_GETCLIENTAREAANIMATION writes through `pvParam`; uiParam is 0 and fWinIni is 0 as
        // documented for a "get" action.
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0)
        };
        ok == 0 || enabled != 0
    }

    pub struct Guard(HANDLE);

    // SAFETY: the handle is only closed in `Drop` and never used from two threads at once; a
    // mutex handle may be closed from any thread.
    unsafe impl Send for Guard {}

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful CreateMutexW and is closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn single_instance(name: &str) -> Option<Guard> {
        let name = wide(name);
        // SAFETY: `name` is a zero-terminated UTF-16 string that outlives the call; null security
        // attributes mean the defaults.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
        if handle.is_null() {
            // Could not create it; do not block the app from starting over that.
            return Some(Guard(std::ptr::null_mut()));
        }
        // SAFETY: reads the calling thread's last-error value, set by the call above.
        let already_there = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already_there {
            // SAFETY: `handle` is valid and we are giving up on it.
            unsafe { CloseHandle(handle) };
            return None;
        }
        Some(Guard(handle))
    }

    pub fn focus_window(title: &str) -> bool {
        let title = wide(title);
        // SAFETY: `title` is a zero-terminated UTF-16 string that outlives the call.
        let window = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
        if window.is_null() {
            return false;
        }
        // SAFETY: `window` is a handle FindWindowW just returned; these calls only ask Windows to
        // restore and focus it, and fail harmlessly if it has since gone.
        unsafe {
            if IsIconic(window) != 0 {
                ShowWindow(window, SW_RESTORE);
            }
            SetForegroundWindow(window);
        }
        true
    }

    pub fn put_this_thread_first() -> bool {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
        };
        // SAFETY: GetCurrentThread's pseudo handle needs no closing; only this thread's
        // priority changes.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) != 0 }
    }

    pub fn show_warning(title: &str, text: &str) {
        let title = wide(title);
        let text = wide(text);
        // SAFETY: both strings are zero-terminated UTF-16 that outlive the call; no owner window.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONWARNING | MB_SETFOREGROUND,
            );
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_animation_setting_can_be_read() {
            // Either answer is valid; this checks the call works and does not crash.
            let _ = animations_enabled();
        }

        #[test]
        fn elevation_can_be_read() {
            assert!(is_elevated().is_some(), "the process token is readable");
        }

        #[test]
        #[allow(clippy::disallowed_methods)] // test-only cleanup of its own scratch folder
        fn a_file_nobody_has_open_has_no_lockers_and_one_held_open_names_this_program() {
            let dir =
                std::env::temp_dir().join(format!("fusionpc-win-lock-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("mkdir");
            let file = dir.join("held.txt");
            std::fs::write(&file, "x").expect("write");
            assert!(lockers(&file).expect("query").is_empty());
            let held = std::fs::File::open(&file).expect("open");
            let found = lockers(&file).expect("query while open");
            assert!(
                found.iter().any(|l| l.pid == std::process::id()),
                "{found:?}"
            );
            drop(held);
            // Test-only cleanup of the scratch folder this test created.
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn the_high_contrast_setting_can_be_read() {
            // Either answer is valid; this checks the call works and does not crash.
            let _ = high_contrast();
        }

        #[test]
        fn the_platform_and_uptime_can_be_read() {
            let platform = platform();
            assert_ne!(platform.native, crate::Architecture::Unknown);
            // A program built for this PC's own architecture is not emulated.
            if cfg!(target_arch = "x86_64") && platform.native == crate::Architecture::X64 {
                assert!(!platform.emulated);
            }
            assert!(uptime().as_secs() > 0);
        }

        #[test]
        fn the_fixed_drives_include_the_system_drive() {
            let drives = fixed_drives();
            let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
            assert!(
                drives
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(&format!("{system}\\"))),
                "{drives:?}"
            );
        }

        #[test]
        fn the_recycle_bin_can_be_measured() {
            // Measuring is read-only. Emptying is never run by a test.
            assert!(recycle_bin_info().is_ok());
        }

        #[test]
        fn relative_paths_are_not_sent_to_the_recycle_bin() {
            let err = move_to_recycle_bin(Path::new("relative.txt")).expect_err("refused");
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }

        #[test]
        fn recycling_a_missing_file_reports_not_found() {
            let missing = std::env::temp_dir().join("fusionpc-win-missing-7f3a9c.txt");
            let err = move_to_recycle_bin(&missing).expect_err("missing");
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
        }

        #[test]
        fn only_one_holder_of_a_name_at_a_time() {
            let name = format!("FusionPC.Test.{}", std::process::id());
            let first = single_instance(&name);
            assert!(first.is_some());
            assert!(single_instance(&name).is_none(), "a second claim must fail");
            drop(first);
            assert!(
                single_instance(&name).is_some(),
                "released names can be claimed again"
            );
        }

        #[test]
        fn focusing_a_window_that_does_not_exist_reports_false() {
            assert!(!focus_window("no such window title 7f3a9c"));
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::path::Path;

    pub fn animations_enabled() -> bool {
        true
    }

    pub fn wheel_scroll_lines() -> Option<u32> {
        None
    }

    pub fn double_click_ms() -> u32 {
        500
    }

    pub struct Guard;

    pub fn single_instance(_name: &str) -> Option<Guard> {
        Some(Guard)
    }

    pub fn focus_window(_title: &str) -> bool {
        false
    }

    pub fn show_warning(_title: &str, _text: &str) {}

    pub fn put_this_thread_first() -> bool {
        false
    }

    pub fn windows_folder() -> Option<std::path::PathBuf> {
        None
    }

    pub fn is_activated() -> Option<bool> {
        None
    }

    pub fn is_elevated() -> Option<bool> {
        None
    }

    pub fn fixed_drives() -> Vec<String> {
        Vec::new()
    }

    pub fn removable_drives() -> Vec<String> {
        Vec::new()
    }

    pub fn file_system(_root: &str) -> Option<String> {
        None
    }

    pub fn disk_number(_root: &str) -> Option<u32> {
        None
    }

    pub fn open_console_screen() -> Option<std::fs::File> {
        None
    }

    pub fn console_cursor_row(_file: &std::fs::File) -> Option<i32> {
        None
    }

    pub fn console_rows(_file: &std::fs::File, _from: i32) -> Vec<String> {
        Vec::new()
    }

    pub fn widen_hidden_console(_file: &std::fs::File) {}

    pub fn disk_device(_number: u32) -> Option<super::DiskDevice> {
        None
    }

    pub fn read_events(_channel: &str, _xpath: &str, _max: usize) -> io::Result<Vec<String>> {
        unsupported()
    }

    pub fn scheduled_task(_folder: &str, _name: &str) -> io::Result<Option<super::TaskState>> {
        unsupported()
    }

    pub fn clear_clipboard() -> io::Result<()> {
        unsupported()
    }

    pub fn high_contrast() -> bool {
        false
    }

    pub fn lockers(_path: &Path) -> io::Result<Vec<super::Locker>> {
        unsupported()
    }

    pub fn delete_at_restart(_path: &Path) -> io::Result<()> {
        unsupported()
    }

    pub fn platform() -> super::Platform {
        super::Platform {
            native: super::Architecture::Unknown,
            emulated: false,
        }
    }

    pub fn uptime() -> std::time::Duration {
        std::time::Duration::ZERO
    }

    pub fn utc_offset_seconds() -> i64 {
        0
    }

    pub fn shell_open(_file: &str, _parameters: &str) -> io::Result<()> {
        unsupported()
    }

    pub fn open_through_explorer(_file: &str) -> io::Result<()> {
        unsupported()
    }

    pub fn shell_open_process(
        _file: &str,
        _parameters: &str,
    ) -> io::Result<Option<super::Launched>> {
        unsupported()
    }

    pub fn shell_open_process_verb(
        _verb: &str,
        _file: &str,
        _parameters: &str,
    ) -> io::Result<Option<super::Launched>> {
        unsupported()
    }

    pub fn exit_code(_handle: usize) -> Option<u32> {
        None
    }

    pub fn close(_handle: usize) {}

    pub fn processes() -> io::Result<Vec<(u32, u32, String)>> {
        unsupported()
    }

    pub fn image_path(_pid: u32) -> Option<std::path::PathBuf> {
        None
    }

    pub fn allow_ctrl_c_in_children() -> bool {
        false
    }

    pub fn send_ctrl_c(_pid: u32) -> io::Result<()> {
        unsupported()
    }

    pub fn end_process(_pid: u32) -> io::Result<()> {
        unsupported()
    }

    pub fn cancel_on_ctrl_c(_flag: &'static std::sync::atomic::AtomicBool) -> bool {
        false
    }

    fn unsupported<T>() -> io::Result<T> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only available on Windows",
        ))
    }

    pub fn relaunch_elevated(_arguments: &str) -> io::Result<()> {
        unsupported()
    }

    pub fn recycle_bin_info() -> io::Result<super::RecycleBinInfo> {
        unsupported()
    }

    pub fn empty_recycle_bin() -> io::Result<()> {
        unsupported()
    }

    pub fn move_to_recycle_bin(_path: &Path) -> io::Result<()> {
        unsupported()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn this_test_runs_from_its_own_file() {
        let own = std::process::id();
        let exe = std::env::current_exe().expect("own path");
        let paths = process_paths().expect("listed");
        let (_, name, path) = paths
            .iter()
            .find(|(pid, _, _)| *pid == own)
            .expect("this one");
        assert!(
            path.to_string_lossy()
                .eq_ignore_ascii_case(&exe.to_string_lossy())
                || path.ends_with(exe.file_name().expect("name"))
        );
        assert!(!name.is_empty());
    }

    #[cfg(windows)]
    #[test]
    #[allow(clippy::disallowed_methods)] // test-only cleanup of its own scratch folder
    fn a_file_windows_cannot_run_is_an_error_not_a_start() {
        let dir = std::env::temp_dir().join(format!("fusionpc-badexe-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let fake = dir.join("uninstall.exe");
        let _ = std::fs::write(&fake, b"plain text, not a program");
        let started = shell_open_process(&fake.display().to_string(), "/uninstall");
        assert!(started.is_err(), "{started:?}");
        // Missing: an error too, also through "Run as administrator" (Windows finds no file to
        // ask about, so nothing is shown).
        let missing = dir.join("missing.exe").display().to_string();
        assert!(shell_open_process(&missing, "").is_err());
        assert!(shell_open_process_as_admin(&missing, "").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_windows_app_counts_as_a_program_to_start_as_the_person() {
        assert!(starts_a_program(
            r"shell:AppsFolder\com.tinyspeck.slackdesktop_8yrtsj140pw4g!Slack"
        ));
        assert!(starts_a_program(
            r"SHELL:appsfolder\MSTeams_8wekyb3d8bbwe!MSTeams"
        ));
        assert!(!starts_a_program("https://slack.com"));
        assert!(!starts_a_program(r"C:\nowhere-fusionpc-test\x.lnk"));
        assert!(!starts_a_program("shell:AppsFolde"));
        assert!(!starts_a_program("ééééééééé"));
    }

    /// A STORAGE_DEVICE_DESCRIPTOR with the vendor and product at the end and the bus type set.
    fn descriptor(vendor: &str, product: &str, bus: u32) -> Vec<u8> {
        let mut bytes = vec![0_u8; 40];
        let vendor_at = bytes.len();
        bytes.extend_from_slice(vendor.as_bytes());
        bytes.push(0);
        let product_at = bytes.len();
        bytes.extend_from_slice(product.as_bytes());
        bytes.push(0);
        if !vendor.is_empty() {
            bytes[12..16].copy_from_slice(&(vendor_at as u32).to_le_bytes());
        }
        bytes[16..20].copy_from_slice(&(product_at as u32).to_le_bytes());
        bytes[28..32].copy_from_slice(&bus.to_le_bytes());
        bytes
    }

    #[test]
    fn a_path_still_there_is_never_reported_as_already_gone() {
        for code in [0x2, 0x3, 0x7C, 0x402] {
            assert_eq!(
                recycle_error(code, false).kind(),
                io::ErrorKind::NotFound,
                "0x{code:X}"
            );
        }
        // Windows gave these for files that were still in Downloads afterwards.
        for code in [0x2, 0x3, 0x402] {
            let error = recycle_error(code, true);
            assert_ne!(error.kind(), io::ErrorKind::NotFound, "0x{code:X}");
            assert!(
                error.to_string().contains(&format!("0x{code:X}")),
                "{error}"
            );
        }
        // Still there after 0x7C: files in it are in use, and the code is said too.
        assert_eq!(
            recycle_error(0x7C, true).to_string(),
            format!("{FILES_IN_USE} (code 0x7C)")
        );
        assert_eq!(
            recycle_error(0x78, true).kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(recycle_error(0x10, false).kind(), io::ErrorKind::Other);
        // Only a lookup that says "not found" proves the path is gone.
        assert!(may_be_there(&Ok(())));
        assert!(!may_be_there::<()>(&Err(io::ErrorKind::NotFound.into())));
        assert!(may_be_there::<()>(&Err(
            io::ErrorKind::PermissionDenied.into()
        )));
    }

    #[test]
    fn a_device_descriptor_gives_the_maker_model_and_bus() {
        assert_eq!(
            parse_device_descriptor(&descriptor("Lexar   ", "USB Flash Drive ", 7)),
            Some(("Lexar USB Flash Drive".to_string(), true))
        );
        // NVMe disks often leave the vendor out, or repeat it in the product.
        let nvme = descriptor("", "VMware Virtual NVMe Disk", 17);
        assert_eq!(
            parse_device_descriptor(&nvme),
            Some(("VMware Virtual NVMe Disk".to_string(), false))
        );
        assert!(is_nvme(&nvme));
        assert_eq!(
            parse_device_descriptor(&descriptor("Samsung", "Samsung SSD 870", 11)),
            Some(("Samsung SSD 870".to_string(), false))
        );
        assert_eq!(parse_device_descriptor(&[0; 8]), None);
    }

    #[test]
    fn a_task_schedulers_date_becomes_seconds_since_1970() {
        // 2026-10-23 12:00 local, two hours ahead of UTC: 10:00 UTC.
        let date = 46_318.5;
        assert_eq!(
            ole_date_to_unix(date, 2 * 3600),
            Some(1_792_756_800 - 2 * 3600)
        );
        assert_eq!(ole_date_to_unix(0.0, 0), None);
    }

    #[test]
    fn an_event_gives_its_time_and_data() {
        let xml = "<Event xmlns='x'><System><Provider Name='Microsoft-Windows-Defrag'/><EventID>258</EventID><TimeCreated SystemTime='2026-10-27T21:25:06.9312046Z'/></System><EventData><Data>defragmentation</Data><Data>(C:)</Data><Data/><Data Name='n'>a &amp; b</Data></EventData></Event>";
        assert_eq!(
            event_from_xml(xml),
            Some(LoggedEvent {
                time: "2026-10-27T21:25:06.9312046Z".into(),
                id: 258,
                data: vec![
                    "defragmentation".into(),
                    "(C:)".into(),
                    String::new(),
                    "a & b".into()
                ],
                names: vec![String::new(), String::new(), String::new(), "n".into()],
            })
        );
        assert_eq!(
            event_from_xml(xml)
                .and_then(|e| e.named("n").map(str::to_string))
                .as_deref(),
            Some("a & b")
        );
        assert_eq!(event_from_xml("<Event/>"), None);
    }
}
