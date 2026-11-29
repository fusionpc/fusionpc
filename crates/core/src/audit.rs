//! The audit log: one line for everything FusionPC changes on the PC or runs, from any page, the
//! command line or Automatic care, so what happened to a PC FusionPC managed can be known entirely.
//!
//! Lines are written where changes happen, not by each page: every registry write and delete (in
//! [`crate::registry::SystemRegistry`]), every outside program (in
//! [`crate::process::SystemRunner`]), every removal ([`crate::delete::delete_path`]) and every move
//! to the Recycle Bin or removal at restart (here). So a new feature is audited without asking.
//!
//! Each change also goes to the Windows Application log under the source "FusionPC" (event 100 a
//! registry change, 200 a program run, 300 a file change; a warning when it failed), so Event Viewer
//! and other tools see it. Programs that only read (lists, queries) stay out of it; they are in
//! the file, marked as reads.
//!
//! The log is `%ProgramData%\FusionPC\audit\audit.jsonl`, one JSON object per line, shared by
//! every user of the PC. It is only ever added to: a file over 10 MB is renamed with its first
//! entry's time and a new one started, and nothing is edited or deleted. Writing it never stops
//! the change itself; a change that cannot be logged still happens.
//!
//! The folder's permissions make that hold for people too ([`FOLDER_SDDL`]): every account may add
//! lines, only administrators and Windows may change, rename or delete anything. So an account
//! that is not an administrator keeps adding to a full file, and the next administrator run starts
//! the new one.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A file is closed and a new one started past this size.
const ROTATE_AT: u64 = 10 * 1024 * 1024;
const FILE: &str = "audit.jsonl";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Registry,
    Program,
    File,
}

impl Kind {
    /// The word for it, as the log and its exports spell it.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Registry => "registry",
            Kind::Program => "program",
            Kind::File => "file",
        }
    }
}

/// One thing FusionPC did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Seconds since 1970.
    pub time: u64,
    /// The Windows account FusionPC ran as.
    pub user: String,
    /// Whether it had administrator rights.
    pub elevated: bool,
    /// FusionPC's version.
    pub version: String,
    pub kind: Kind,
    /// What was done, in a few words ("set value", "run", "move to Recycle Bin").
    pub action: String,
    /// What it was done to: a registry value, a command line, a path.
    pub target: String,
    /// What was there before, where it is known (a registry value's old data).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// More about the result (how many files were removed, a program's exit code).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// A program that only read (a list or a query), which changed nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_only: bool,
}

/// The audit folder's permissions, in SDDL. Not inherited from `ProgramData`, whose permissions
/// give a file's creator full control of it:
/// - Windows and administrators: everything, on the folder and what is in it;
/// - every account (Users), on the folder: see what is in it and create files (`0x1200ab`);
/// - every account, on the files: read them and add to their end, nothing else (`0x12008d`);
/// - whoever owns a file or the folder (Owner Rights): read only (`0x120089`), so owning the log
///   gives no right to change its permissions.
pub const FOLDER_SDDL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x1200ab;;;BU)(A;OIIO;0x12008d;;;BU)(A;OICI;0x120089;;;OW)";

/// Creates the audit folder in `dir` if needed and sets its permissions ([`FOLDER_SDDL`]). Setting
/// them needs an administrator, or the folder's owner before they were first set; otherwise it
/// fails and the folder keeps what it has.
pub fn secure_folder(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fusionpc_win::security::set_folder_permissions(dir, FOLDER_SDDL)
}

/// Where this PC's events come from in Event Viewer.
pub const EVENT_SOURCE: &str = "FusionPC";
const EVENT_SOURCE_KEY: &str = r"SYSTEM\CurrentControlSet\Services\EventLog\Application\FusionPC";
/// The message file Windows' own .NET sources use: it shows each event's text as it is.
const EVENT_MESSAGE_FILE: &str =
    r"%SystemRoot%\Microsoft.NET\Framework64\v4.0.30319\EventLogMessages.dll";

/// The event id and level an entry is written with.
fn event_of(entry: &Entry) -> (u32, fusionpc_win::eventlog::Level) {
    let id = match entry.kind {
        Kind::Registry => 100,
        Kind::Program => 200,
        Kind::File => 300,
    };
    let level = if entry.ok {
        fusionpc_win::eventlog::Level::Information
    } else {
        fusionpc_win::eventlog::Level::Warning
    };
    (id, level)
}

/// An entry as an event's text: what, to what, before, how it went, and who.
pub fn event_text(entry: &Entry) -> String {
    let mut lines = vec![format!("FusionPC: {} {}", entry.action, entry.target)];
    if let Some(before) = &entry.before {
        lines.push(format!("Before: {before}"));
    }
    if let Some(detail) = &entry.detail {
        lines.push(format!("Result: {detail}"));
    }
    match &entry.error {
        Some(error) => lines.push(format!("Failed: {error}")),
        None if entry.ok => lines.push("Done.".to_string()),
        None => lines.push("Failed.".to_string()),
    }
    lines.push(format!(
        "User: {}{} \u{b7} FusionPC {}",
        entry.user,
        if entry.elevated {
            " (administrator)"
        } else {
            ""
        },
        entry.version
    ));
    lines.join("\r\n")
}

/// Registers "FusionPC" as an event source of the Application log, so Event Viewer shows each
/// event's text without a note that its description is missing. Needs administrator rights; the
/// installer does it, and an administrator run does it once if it is not there.
pub fn register_event_source(reg: &dyn crate::registry::Registry) -> io::Result<()> {
    use crate::registry::{Hive, REG_EXPAND_SZ, Value, View};
    let present = reg
        .get(
            Hive::LocalMachine,
            View::Native,
            EVENT_SOURCE_KEY,
            "EventMessageFile",
        )?
        .is_some();
    if present {
        return Ok(());
    }
    let mut file = Value::string(EVENT_MESSAGE_FILE);
    file.kind = REG_EXPAND_SZ;
    reg.set(
        Hive::LocalMachine,
        View::Native,
        EVENT_SOURCE_KEY,
        "EventMessageFile",
        &file,
    )?;
    reg.set(
        Hive::LocalMachine,
        View::Native,
        EVENT_SOURCE_KEY,
        "TypesSupported",
        &Value::dword(7),
    )
}

/// `%ProgramData%\FusionPC\audit`, if Windows says where `ProgramData` is.
pub fn dir(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    Some(
        PathBuf::from(env("ProgramData")?)
            .join("FusionPC")
            .join("audit"),
    )
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn real_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static EVENTS: AtomicBool = AtomicBool::new(false);

/// Turns the log on for this process, and the Application log events with it unless `events` is
/// false. The app and the command line do at start; tests never do, so no test writes to the real
/// log or to Event Viewer.
pub fn enable(events: bool) {
    ENABLED.store(true, Ordering::Relaxed);
    EVENTS.store(events, Ordering::Relaxed);
}

/// Records one thing FusionPC did, in the real log and the Application log, once [`enable`]d.
/// Never fails the change: a line or event that cannot be written is dropped.
pub fn record(
    kind: Kind,
    action: &str,
    target: &str,
    before: Option<String>,
    detail: Option<String>,
    result: Result<(), String>,
) {
    log(kind, action, target, before, detail, result, false);
}

/// Records an outside program FusionPC ran. One that only read goes to the file only.
pub fn record_run(
    command: &str,
    detail: Option<String>,
    result: Result<(), String>,
    reads_only: bool,
) {
    log(
        Kind::Program,
        "run",
        command,
        None,
        detail,
        result,
        reads_only,
    );
}

fn log(
    kind: Kind,
    action: &str,
    target: &str,
    before: Option<String>,
    detail: Option<String>,
    result: Result<(), String>,
    reads_only: bool,
) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let Some(dir) = dir(&real_env) else {
        return;
    };
    static ELEVATED: OnceLock<bool> = OnceLock::new();
    let entry = Entry {
        time: now(),
        user: real_env("USERNAME").unwrap_or_default(),
        elevated: *ELEVATED.get_or_init(|| fusionpc_win::is_elevated() == Some(true)),
        version: env!("CARGO_PKG_VERSION").to_string(),
        kind,
        action: action.to_string(),
        target: target.to_string(),
        before,
        detail,
        ok: result.is_ok(),
        error: result.err(),
        reads_only,
    };
    // The first line of each run sets the folder's permissions, where this account may. Only on
    // the real Windows: under a pretend `%ProgramData%` (the command line's tests) they would
    // leave a folder that nothing short of an administrator can remove.
    static SECURED: OnceLock<()> = OnceLock::new();
    SECURED.get_or_init(|| {
        if crate::builtin::real_windows(&real_env) {
            let _ = secure_folder(&dir);
        }
    });
    let _ = write_to(&dir, &entry);
    if !entry.reads_only && EVENTS.load(Ordering::Relaxed) {
        let (id, level) = event_of(&entry);
        let _ = fusionpc_win::eventlog::report(EVENT_SOURCE, level, id, &event_text(&entry));
    }
}

/// Appends `entry` to the log in `dir`, starting a new file when the current one is full and this
/// account may rename it (else it keeps adding to the full one). One writer at a time within this
/// process; each line is written in one call, so lines from two processes do not mix. The file is
/// opened to add to its end and nothing else, which is all the folder's permissions allow most
/// accounts.
pub fn write_to(dir: &Path, entry: &Entry) -> io::Result<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    fs::create_dir_all(dir)?;
    let path = dir.join(FILE);
    if fs::metadata(&path).is_ok_and(|m| m.len() >= ROTATE_AT) {
        let first = read_file(&path).first().map_or(entry.time, |e| e.time);
        let mut closed = dir.join(format!("audit-{first}.jsonl"));
        let mut n = 1;
        while closed.exists() {
            n += 1;
            closed = dir.join(format!("audit-{first}-{n}.jsonl"));
        }
        // Only an administrator may rename it; anyone else adds to the full file.
        let _ = fs::rename(&path, closed);
    }
    let mut line = serde_json::to_string(entry).map_err(io::Error::other)?;
    line.push('\n');
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // FILE_APPEND_DATA | SYNCHRONIZE: what "add to the end" needs. The default for append
        // also asks to change the file's attributes, which the folder's permissions do not give.
        options.access_mode(0x0004 | 0x0010_0000);
    }
    options.open(&path)?.write_all(line.as_bytes())
}

fn read_file(path: &Path) -> Vec<Entry> {
    fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Every entry in the log in `dir`, the closed files and the current one, oldest first. A line
/// that cannot be read (cut off by a crash) is skipped.
pub fn read(dir: &Path) -> Vec<Entry> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("audit") && n.ends_with(".jsonl"))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let mut entries: Vec<Entry> = files.iter().flat_map(|p| read_file(p)).collect();
    entries.sort_by_key(|e| e.time);
    entries
}

/// The entries from `since` (seconds since 1970) on, of `kind` when one is given, newest first.
/// Programs that only read are left out unless `reads`.
pub fn select(entries: &[Entry], since: u64, kind: Option<Kind>, reads: bool) -> Vec<&Entry> {
    let mut chosen: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.time >= since)
        .filter(|e| kind.is_none_or(|k| e.kind == k))
        .filter(|e| reads || !e.reads_only)
        .collect();
    chosen.sort_by_key(|e| std::cmp::Reverse(e.time));
    chosen
}

/// The date and time of `time` (seconds since 1970) moved by `offset` seconds, as
/// `2026-10-26 20:45`: the local time when `offset` is the PC's distance from UTC.
pub fn time_text(time: u64, offset: i64) -> String {
    let local = i64::try_from(time)
        .unwrap_or(i64::MAX)
        .saturating_add(offset);
    let day = crate::dates::Date::from_days(local.div_euclid(86_400));
    let minutes = local.rem_euclid(86_400) / 60;
    format!("{day} {:02}:{:02}", minutes / 60, minutes % 60)
}

/// `time` in UTC as ISO 8601 (`2026-10-26T20:45:12Z`), which spreadsheets and other tools read.
fn utc_text(time: u64) -> String {
    let time = i64::try_from(time).unwrap_or(i64::MAX);
    let day = crate::dates::Date::from_days(time.div_euclid(86_400));
    let seconds = time.rem_euclid(86_400);
    format!(
        "{day}T{:02}:{:02}:{:02}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// One CSV field: quoted when it holds a comma, quote or line break, with quotes doubled.
fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// The entries as CSV with a header line, times in UTC; lines end in CRLF, as Excel expects.
pub fn csv(entries: &[&Entry]) -> String {
    let mut out = String::from(
        "time_utc,user,administrator,version,kind,action,target,before,detail,ok,error,reads_only\r\n",
    );
    for e in entries {
        let fields = [
            utc_text(e.time),
            e.user.clone(),
            e.elevated.to_string(),
            e.version.clone(),
            e.kind.label().to_string(),
            e.action.clone(),
            e.target.clone(),
            e.before.clone().unwrap_or_default(),
            e.detail.clone().unwrap_or_default(),
            e.ok.to_string(),
            e.error.clone().unwrap_or_default(),
            e.reads_only.to_string(),
        ];
        let line: Vec<String> = fields.iter().map(|f| csv_field(f)).collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

/// Moves `path` to the Recycle Bin, and records it.
pub fn recycle(path: &Path) -> io::Result<()> {
    let result = fusionpc_win::move_to_recycle_bin(path);
    record(
        Kind::File,
        "move to Recycle Bin",
        &path.display().to_string(),
        None,
        None,
        result.as_ref().map(|_| ()).map_err(ToString::to_string),
    );
    result
}

/// Asks Windows to remove `path` at the next restart, and records it.
pub fn delete_at_restart(path: &Path) -> io::Result<()> {
    let result = fusionpc_win::delete_at_restart(path);
    record(
        Kind::File,
        "remove at restart",
        &path.display().to_string(),
        None,
        None,
        result.as_ref().map(|_| ()).map_err(ToString::to_string),
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn entry(time: u64, target: &str) -> Entry {
        Entry {
            time,
            user: "a".into(),
            elevated: false,
            version: "1".into(),
            kind: Kind::Registry,
            action: "set value".into(),
            target: target.into(),
            before: Some("1".into()),
            detail: None,
            ok: true,
            error: None,
            reads_only: false,
        }
    }

    #[test]
    fn an_event_says_what_to_what_before_and_who() {
        let mut e = entry(1, r"HKCU\\Software\\X \u{b7} Y = 0");
        e.elevated = true;
        let text = event_text(&e);
        assert!(text.starts_with("FusionPC: set value HKCU"), "{text}");
        assert!(
            text.contains("Before: 1") && text.contains("Done."),
            "{text}"
        );
        assert!(text.contains("(administrator)"), "{text}");
        assert_eq!(
            event_of(&e),
            (100, fusionpc_win::eventlog::Level::Information)
        );
        e.ok = false;
        e.error = Some("access denied".into());
        assert!(event_text(&e).contains("Failed: access denied"));
        assert_eq!(event_of(&e).1, fusionpc_win::eventlog::Level::Warning);
    }

    #[test]
    fn the_event_source_is_registered_once() {
        use crate::registry::{Hive, Registry, View, fake::FakeRegistry};
        let reg = FakeRegistry::default();
        register_event_source(&reg).expect("registered");
        let file = reg
            .get(
                Hive::LocalMachine,
                View::Native,
                EVENT_SOURCE_KEY,
                "EventMessageFile",
            )
            .expect("read")
            .expect("set");
        assert_eq!(file.kind, crate::registry::REG_EXPAND_SZ);
        let writes = reg.writes.borrow().len();
        register_event_source(&reg).expect("again");
        assert_eq!(
            reg.writes.borrow().len(),
            writes,
            "nothing written the second time"
        );
    }

    #[test]
    fn entries_are_added_and_read_back_in_order() {
        let dir = TempDir::new();
        write_to(dir.path(), &entry(20, "b")).expect("write");
        write_to(dir.path(), &entry(10, "a")).expect("write");
        let read = read(dir.path());
        assert_eq!(
            read.iter().map(|e| e.target.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(read[0], entry(10, "a"));
    }

    #[test]
    fn a_full_file_is_closed_and_kept_and_a_damaged_line_is_skipped() {
        let dir = TempDir::new();
        write_to(dir.path(), &entry(5, "first")).expect("write");
        // Fill the current file past the limit, then add one more line.
        let path = dir.path().join(FILE);
        let mut text = fs::read_to_string(&path).expect("read");
        text.push_str("{ not json\n");
        text.push_str(&" ".repeat(usize::try_from(ROTATE_AT).unwrap_or(0)));
        text.push('\n');
        fs::write(&path, text).expect("fill");
        write_to(dir.path(), &entry(9, "second")).expect("write");
        assert!(
            dir.path().join("audit-5.jsonl").exists(),
            "the full file is kept"
        );
        let all = read(dir.path());
        assert_eq!(
            all.iter().map(|e| e.target.as_str()).collect::<Vec<_>>(),
            ["first", "second"]
        );
    }

    #[test]
    fn the_log_lives_under_program_data() {
        let env = |name: &str| (name == "ProgramData").then(|| r"C:\ProgramData".to_string());
        assert_eq!(
            dir(&env),
            Some(PathBuf::from(r"C:\ProgramData\FusionPC\audit"))
        );
        assert_eq!(dir(&|_| None), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_folder_permissions_are_ones_windows_reads() {
        assert!(fusionpc_win::security::is_valid_sddl(FOLDER_SDDL));
    }

    fn entry_of(time: u64, kind: Kind, reads_only: bool) -> Entry {
        Entry {
            time,
            user: "you".into(),
            elevated: false,
            version: "0.1.0".into(),
            kind,
            action: "run".into(),
            target: "x".into(),
            before: None,
            detail: None,
            ok: true,
            error: None,
            reads_only,
        }
    }

    #[test]
    fn select_keeps_the_period_and_kind_newest_first_and_reads_only_on_request() {
        let all = [
            entry_of(10, Kind::File, false),
            entry_of(30, Kind::Program, true),
            entry_of(20, Kind::Registry, false),
            entry_of(5, Kind::Registry, false),
        ];
        let times = |v: Vec<&Entry>| v.iter().map(|e| e.time).collect::<Vec<_>>();
        assert_eq!(times(select(&all, 10, None, false)), [20, 10]);
        assert_eq!(times(select(&all, 10, None, true)), [30, 20, 10]);
        assert_eq!(times(select(&all, 0, Some(Kind::Registry), true)), [20, 5]);
    }

    #[test]
    fn times_read_as_dates_locally_and_in_utc() {
        // 2026-10-26 20:45:12 UTC.
        let t = 1_793_047_512;
        assert_eq!(time_text(t, 0), "2026-10-26 20:45");
        assert_eq!(time_text(t, -4 * 3600), "2026-10-26 16:45");
        assert_eq!(time_text(t, 5 * 3600), "2026-10-27 01:45");
        assert_eq!(utc_text(t), "2026-10-26T20:45:12Z");
    }

    #[test]
    fn csv_quotes_what_needs_it() {
        let mut e = entry_of(0, Kind::Registry, false);
        e.action = "set value".into();
        e.target = r#"HKCU\A,"B""#.into();
        e.before = Some("line one\nline two".into());
        e.ok = false;
        e.error = Some("Access is denied.".into());
        let text = csv(&[&e]);
        let mut lines = text.split("\r\n");
        assert!(
            lines
                .next()
                .is_some_and(|h| h.starts_with("time_utc,user,"))
        );
        assert_eq!(
            lines.next(),
            Some(
                "1970-01-01T00:00:00Z,you,false,0.1.0,registry,set value,\"HKCU\\A,\"\"B\"\"\",\"line one\nline two\",,false,Access is denied.,false"
            )
        );
    }
}
