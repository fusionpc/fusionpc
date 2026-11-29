//! Disk tools that use Windows' own programs: optimizing a drive (`defrag`: it trims an SSD and
//! defragments a hard disk, whichever the drive needs) and wiping a drive's free space
//! (FusionPC's own `wipe-free-space` action, [`crate::wipe`]) so deleted files cannot be recovered.
//!
//! Both run through [`crate::process::CommandRunner`] and only for whole drives that are fixed
//! (internal); the allowlist in [`crate::commands`] accepts nothing narrower or different.

use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::commands::{is_drive, resolve_system_program};
use crate::dates::Date;
use crate::disk::{DiskUsage, usage_of};
use crate::hardware::Media;
use crate::process::{CommandRunner, ProgramOutput};

#[derive(Debug, Clone, Serialize)]
pub struct Drive {
    /// Like `C:\`.
    pub root: String,
    pub usage: Option<DiskUsageInfo>,
    /// A USB stick or memory card. Only listed by [`drives_with_removable`]; the tools here are
    /// for fixed drives.
    #[serde(default)]
    pub removable: bool,
    /// "NTFS", "exFAT", ... as Windows names it.
    #[serde(default)]
    pub file_system: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DiskUsageInfo {
    pub total: u64,
    pub free: u64,
}

impl From<DiskUsage> for DiskUsageInfo {
    fn from(usage: DiskUsage) -> DiskUsageInfo {
        DiskUsageInfo {
            total: usage.total,
            free: usage.free,
        }
    }
}

/// The fixed drives and how full each is.
pub fn drives() -> Vec<Drive> {
    fusionpc_win::fixed_drives()
        .into_iter()
        .map(|root| drive(root, false))
        .collect()
}

/// The fixed drives, then the removable ones (USB sticks, memory cards), for showing them all.
pub fn drives_with_removable() -> Vec<Drive> {
    let removable = fusionpc_win::removable_drives()
        .into_iter()
        .map(|root| drive(root, true));
    drives().into_iter().chain(removable).collect()
}

fn drive(root: String, removable: bool) -> Drive {
    Drive {
        usage: usage_of(std::path::Path::new(&root))
            .ok()
            .map(DiskUsageInfo::from),
        file_system: fusionpc_win::file_system(&root),
        root,
        removable,
    }
}

/// The drive letters there are now, fixed and removable, like `C:\`: quick, for noticing a drive
/// plugged in or taken out.
pub fn drive_letters() -> Vec<String> {
    let mut all = fusionpc_win::fixed_drives();
    all.extend(fusionpc_win::removable_drives());
    all
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Only look: report how fragmented the drive is.
    Analyze,
    /// Defragment a hard disk, or trim an SSD.
    Optimize,
    /// Check the file system for errors (`chkdsk`), changing nothing.
    Check,
}

fn drive_letter(root: &str) -> io::Result<String> {
    let letter = root.trim_end_matches(['\\', '/']);
    if is_drive(letter) {
        Ok(letter.to_uppercase())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{root:?} is not a drive like C:"),
        ))
    }
}

/// Analyzes or optimizes one drive. Needs administrator rights, and an optimize of a large hard
/// disk can take hours, so the timeout is long.
pub fn run_defrag(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    root: &str,
    action: Action,
) -> io::Result<ProgramOutput> {
    let drive = drive_letter(root)?;
    let program = resolve_system_program("defrag.exe", env)
        .map_err(|e| io::Error::other(format!("cannot locate defrag: {e:?}")))?;
    let flag = match action {
        Action::Analyze => "/A",
        Action::Optimize => "/O",
        Action::Check => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a check is not a defrag",
            ));
        }
    };
    runner.run(
        &program,
        &[drive, flag.to_string()],
        Duration::from_secs(6 * 3600),
    )
}

/// Whether an operation named in the optimizer's log changed the drive (a defragmentation, trim,
/// consolidation or boot optimization), as opposed to only looking (analysis) or measuring room to
/// shrink. The names are the ones Windows writes in English; an unfamiliar one is counted, so a
/// Windows in another language still gets a date.
fn changed_the_drive(operation: &str) -> bool {
    let lower = operation.to_lowercase();
    !lower.is_empty() && !lower.contains("analy") && !lower.contains("shrink")
}

/// The local day of a UTC time like `2026-10-26T19:03:12.5Z`, `offset` seconds ahead of UTC.
fn local_day(utc: &str, offset: i64) -> Option<Date> {
    let day = Date::parse(utc.get(..10)?)?;
    let clock = utc.get(11..19)?;
    let mut parts = clock.split(':').map(|p| p.parse::<i64>().ok());
    let (h, m, s) = (parts.next()??, parts.next()??, parts.next()??);
    let seconds = day.days() * 86_400 + h * 3600 + m * 60 + s + offset;
    Some(Date::from_days(seconds.div_euclid(86_400)))
}

/// The day each drive was last optimized, like `C:`, from the optimizer's log entries: each a
/// UTC time, the operation and the drive, as event 258 holds them.
pub fn history_from(entries: &[(String, String, String)], offset: i64) -> Vec<(String, Date)> {
    let mut newest: Vec<(String, Date)> = Vec::new();
    for (time, operation, drive) in entries {
        if !changed_the_drive(operation) {
            continue;
        }
        let drive = drive.trim().trim_matches(['(', ')']).to_uppercase();
        if !is_drive(&drive) {
            continue;
        }
        let Some(day) = local_day(time, offset) else {
            continue;
        };
        match newest.iter_mut().find(|(d, _)| *d == drive) {
            Some((_, seen)) if *seen >= day => {}
            Some((_, seen)) => *seen = day,
            None => newest.push((drive, day)),
        }
    }
    newest.sort();
    newest
}

/// Whether Windows' own weekly optimization (the scheduled task
/// `\Microsoft\Windows\Defrag\ScheduledDefrag`) is on, through Task Scheduler's interface;
/// `None` when it cannot be read. Read-only.
pub fn weekly_optimization_on() -> Option<bool> {
    fusionpc_win::scheduled_task(r"\Microsoft\Windows\Defrag", "ScheduledDefrag")
        .ok()
        .flatten()
        .map(|task| task.enabled)
}

/// The day each drive was last optimized, from Windows' own log (Application, the optimizer's
/// event 258). Read through the event log API: a few milliseconds; read-only.
pub fn last_optimized() -> io::Result<Vec<(String, Date)>> {
    let events = fusionpc_win::read_events(
        "Application",
        "*[System[Provider[@Name='Microsoft-Windows-Defrag'] and (EventID=258)]]",
        300,
    )?;
    let entries: Vec<(String, String, String)> = events
        .into_iter()
        .filter_map(|e| {
            let mut data = e.data.into_iter();
            Some((e.time, data.next()?, data.next()?))
        })
        .collect();
    Ok(history_from(&entries, fusionpc_win::utc_offset_seconds()))
}

/// A rough guess at how long wiping `free` bytes of free space takes: the wipe writes three
/// times over, at a typical speed for the kind of disk. It is only a guide for planning.
pub fn wipe_estimate(free: u64, media: Option<Media>) -> Duration {
    let megabytes_per_second: u64 = match media {
        Some(Media::Ssd) => 250,
        Some(Media::Hdd) => 80,
        _ => 100,
    };
    let seconds = free.saturating_mul(3) / (megabytes_per_second * 1024 * 1024);
    Duration::from_secs(seconds)
}

/// Overwrites the free space of one drive so deleted files cannot be recovered. Files in use are
/// not touched. This takes a long time on a large drive, and is pointless (and wears the drive)
/// on an SSD, which the caller should say.
pub fn wipe_free_space(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    root: &str,
) -> io::Result<ProgramOutput> {
    let drive = drive_letter(root)?;
    let program = resolve_system_program(crate::builtin::PROGRAM, env)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    runner.run(
        &program,
        &["wipe-free-space".to_string(), drive.to_string()],
        Duration::from_secs(24 * 3600),
    )
}

// ---- Runs that outlive the window ------------------------------------------------------------
//
// An optimize can take hours, so the app does not run it itself: it starts the command line
// (`fusionpc-cli disk optimize C:`), which keeps going when the window is closed and writes how far it
// is to a status file ([`RunStatus`]) that the app, opened again, reads. `fusionpc-cli disk stop`
// stops it (and any other run of Windows' optimizer) with Ctrl+C, which Windows records as
// cancelled; ending the program is only the fallback (both stop Windows' optimizer service; only
// Ctrl+C leaves a record in its log).

impl Action {
    pub fn id(self) -> &'static str {
        match self {
            Action::Analyze => "analyze",
            Action::Optimize => "optimize",
            Action::Check => "check",
        }
    }

    pub fn from_id(id: &str) -> Option<Action> {
        match id {
            "analyze" => Some(Action::Analyze),
            "optimize" => Some(Action::Optimize),
            "check" => Some(Action::Check),
            _ => None,
        }
    }
}

/// The code Windows' optimizer puts at the end of a message it fails with, like `0x89000006` in
/// "The user cancelled the operation. (0x89000006)". The last one in `text`.
pub fn optimizer_code(text: &str) -> Option<u32> {
    text.match_indices("(0x")
        .filter_map(|(at, _)| {
            let digits = &text[at + 3..];
            let end = digits.find(')')?;
            u32::from_str_radix(&digits[..end], 16).ok()
        })
        .last()
}

/// Another run of the optimizer has the drive (Windows' weekly one, or one started elsewhere).
pub const CODE_BUSY: u32 = 0x8900_0000;
/// Stopped with Ctrl+C.
pub const CODE_CANCELLED: u32 = 0x8900_0006;
/// `defrag /T` found nothing running.
pub const CODE_NOTHING_RUNNING: u32 = 0x8900_000A;

/// What a code means, in plain words, for the ones a person meets.
pub fn code_words(code: u32) -> Option<&'static str> {
    match code {
        CODE_BUSY => Some(
            "Windows was already optimizing this drive (its own weekly run, or one started elsewhere). Try again when that one ends.",
        ),
        CODE_CANCELLED => {
            Some("Stopped before the end. That is safe: Windows only ever moves whole pieces.")
        }
        CODE_NOTHING_RUNNING => Some("Nothing was running on this drive."),
        _ => None,
    }
}

/// How a run of the optimizer ended. `defrag` says "finished" even when it did nothing, so this
/// is read from its message, not its exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ending {
    Done,
    Stopped,
    Failed,
    /// A check found problems on the drive.
    Problems,
}

/// How a check ended, and what that means in plain words, from `chkdsk`'s exit code (Microsoft
/// documents them): 0 nothing found, 2 only small tidying it would do with `/F`, 3 problems found
/// or the check could not run. `lacks_rights` (the check needed administrator rights and this
/// process has none) decides 3 as "could not run" in any language; chkdsk's English "Access Denied"
/// is read only as a fallback, for when Windows cannot say whether the process is elevated.
pub fn check_ending(output: &ProgramOutput, lacks_rights: bool) -> (Ending, &'static str) {
    let said = format!("{}\n{}", output.stdout, output.stderr);
    match output.code {
        Some(0 | 2) => (Ending::Done, "Windows found no problems on this drive."),
        Some(3)
            if lacks_rights || said.contains("Access Denied") || said.contains("elevated mode") =>
        {
            (
                Ending::Failed,
                "Checking this drive needs administrator rights.",
            )
        }
        Some(3) => (
            Ending::Problems,
            "Windows found problems on this drive. Back up what matters on it; what Windows said is below.",
        ),
        _ => (Ending::Failed, "The check did not finish."),
    }
}

/// The program and arguments for checking a drive: an online scan on NTFS (the drive stays in use),
/// a read-only check on the others (exFAT, FAT32), which have no online scan.
fn check_args(drive: &str, file_system: Option<&str>) -> Vec<String> {
    if file_system.is_some_and(|fs| fs.eq_ignore_ascii_case("NTFS")) {
        vec![drive.to_string(), "/scan".to_string()]
    } else {
        vec![drive.to_string()]
    }
}

/// Whether checking a drive with this file system needs administrator rights: the NTFS online
/// scan does; the read-only check of exFAT and FAT does not.
pub fn check_needs_admin(file_system: Option<&str>) -> bool {
    check_args("C:", file_system).len() > 1
}

pub fn ending(output: &ProgramOutput) -> Ending {
    let code = optimizer_code(&output.stdout).or_else(|| optimizer_code(&output.stderr));
    match code {
        Some(CODE_CANCELLED) => Ending::Stopped,
        Some(_) => Ending::Failed,
        None if output.success() => Ending::Done,
        None => Ending::Failed,
    }
}

/// What a run started by FusionPC is doing, or did, kept in a file so the app can show it after
/// being closed and opened again. Only the latest run is kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunStatus {
    /// Like `C:`.
    pub drive: String,
    /// [`Action::id`].
    pub action: String,
    /// Seconds since 1970.
    pub started: u64,
    /// The command line running it, to tell a run still going from one cut off by a restart.
    pub pid: u32,
    /// How far the optimizer says it is, when it says.
    #[serde(default)]
    pub percent: Option<f32>,
    /// The stage that percentage is of, in the optimizer's words ("Analysis", "Defragmentation"):
    /// each stage counts from 0 to 100 again.
    #[serde(default)]
    pub stage: Option<String>,
    /// When it ended; `None` while it runs.
    #[serde(default)]
    pub finished: Option<u64>,
    #[serde(default)]
    pub ending: Option<Ending>,
    /// The optimizer's last lines, the plain words first when there are some.
    #[serde(default)]
    pub lines: Vec<String>,
    /// What an optimize did, from the optimizer's reports; `None` for the other actions.
    #[serde(default)]
    pub report: Option<OptimizeReport>,
}

/// What the optimizer did to a drive, from what it printed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OptimizeReport {
    /// Its own name for the work, as in "Invoking retrim on (C:)": "retrim" on an SSD,
    /// "defragmentation" on a hard disk (or an SSD it cannot trim), "slab consolidation".
    pub operation: Option<String>,
    /// "Total fragmented space" before and after, in percent.
    pub fragmented_before: Option<u8>,
    pub fragmented_after: Option<u8>,
    /// "Total space trimmed", as it says it ("51.20 GB").
    pub trimmed: Option<String>,
}

/// Reads the optimizer's output into an [`OptimizeReport`]: the pre-optimization report comes
/// first and the post one last, each with its "Total fragmented space".
pub fn optimize_report(text: &str) -> OptimizeReport {
    let value = |line: &str| line.split_once('=').map(|(_, v)| v.trim().to_string());
    let fragmented: Vec<u8> = text
        .lines()
        .filter(|l| l.trim_start().starts_with("Total fragmented space"))
        .filter_map(|l| value(l)?.trim_end_matches('%').trim().parse().ok())
        .collect();
    OptimizeReport {
        operation: text.lines().find_map(|l| {
            let (_, rest) = l.trim().split_once("Invoking ")?;
            Some(rest.split_once(" on ")?.0.trim().to_lowercase())
        }),
        fragmented_before: fragmented.first().copied().filter(|_| fragmented.len() > 1),
        fragmented_after: fragmented.last().copied(),
        trimmed: text
            .lines()
            .find(|l| l.trim_start().starts_with("Total space trimmed"))
            .and_then(value),
    }
}

/// Where a run's status file may be: `%ProgramData%\FusionPC\disk\status.json`, readable by
/// every account, then the person's own `%LOCALAPPDATA%\FusionPC\disk\status.json`. A file an
/// administrator run made in ProgramData cannot be overwritten by a run without the rights (a
/// check of a USB stick), which then writes the second one; the app reads both.
pub fn status_paths(env: &dyn Fn(&str) -> Option<String>) -> Vec<std::path::PathBuf> {
    ["ProgramData", "LOCALAPPDATA"]
        .iter()
        .filter_map(|name| env(name))
        .map(|folder| {
            std::path::PathBuf::from(folder)
                .join("FusionPC")
                .join("disk")
                .join("status.json")
        })
        .collect()
}

/// The first of [`status_paths`] this process can write, for a run to keep its status in.
pub fn writable_status_path(env: &dyn Fn(&str) -> Option<String>) -> Option<std::path::PathBuf> {
    status_paths(env).into_iter().find(|path| {
        path.parent()
            .is_some_and(|folder| std::fs::create_dir_all(folder).is_ok())
            && std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .is_ok()
    })
}

/// The newest status among [`status_paths`]: the run started last.
pub fn read_latest_status(env: &dyn Fn(&str) -> Option<String>) -> Option<RunStatus> {
    status_paths(env)
        .iter()
        .filter_map(|path| read_status(path))
        .max_by_key(|status| status.started)
}

/// Left beside the status file by `fusionpc-cli disk stop`, holding when Stop was pressed (seconds
/// since 1970), so the run it stops says "stopped" even when the optimizer had to be ended and
/// could not say so itself. It is overwritten, never deleted.
fn stop_mark(status: &std::path::Path) -> std::path::PathBuf {
    status.with_file_name("stop")
}

fn mark_stop(status: &std::path::Path) {
    if let Some(folder) = status.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let _ = std::fs::write(stop_mark(status), now_seconds().to_string());
}

/// Whether Stop was pressed since `started`.
fn stop_asked_since(status: &std::path::Path, started: u64) -> bool {
    std::fs::read_to_string(stop_mark(status))
        .ok()
        .and_then(|t| t.trim().parse::<u64>().ok())
        .is_some_and(|pressed| pressed >= started)
}

pub fn read_status(path: &std::path::Path) -> Option<RunStatus> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Writes the status whole (to a new file, then renamed over the old), so a reader never sees half.
pub fn write_status(path: &std::path::Path, status: &RunStatus) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let text = serde_json::to_string_pretty(status).map_err(io::Error::other)?;
    let fresh = path.with_extension("json.new");
    std::fs::write(&fresh, text)?;
    std::fs::rename(fresh, path)
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The last lines with something on them, at most `n`, leaving out the progress lines
/// ("Analysis:  43% complete...", "12 percent completed.") and `chkdsk`'s tally of the drive
/// ("121735424 KB total disk space."). Both programs redraw their progress line with carriage
/// returns, so each of those pieces counts as a line too.
fn last_lines(output: &str, n: usize) -> Vec<String> {
    let lines: Vec<String> = output
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && progress_of(l).is_none()
                && !l.starts_with(|c: char| c.is_ascii_digit())
        })
        .map(str::to_string)
        .collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

/// The latest progress in what `defrag /U` or `chkdsk` printed: the stage, when it names one, and
/// the percentage. `defrag` writes "Analysis:  43% complete..."; `chkdsk` on exFAT and FAT writes
/// "12 percent completed.", and its NTFS scan "Stage: 40%; Total: 12%" under a "Stage 2:
/// Examining file name linkage ..." line.
pub fn progress_of(text: &str) -> Option<(Option<String>, f32)> {
    let lines: Vec<&str> = text.split(['\n', '\r']).collect();
    lines.iter().enumerate().rev().find_map(|(at, line)| {
        if line.contains("% complete") {
            let percent = crate::repair::last_percent(line)?;
            let stage = line
                .split_once(':')
                .map(|(stage, _)| stage.trim().to_string())
                .filter(|s| !s.is_empty());
            return Some((stage, percent));
        }
        if let Some((number, _)) = line.trim().split_once(" percent completed") {
            return Some((None, number.trim().parse::<f32>().ok()?));
        }
        if let Some((_, total)) = line.split_once("Total:") {
            let percent = crate::repair::last_percent(total.split(';').next()?)?;
            let stage = lines[..at].iter().rev().find_map(|l| {
                let named = l.trim().strip_prefix("Stage ")?.split_once(':')?.1;
                Some(named.trim().trim_end_matches('.').trim().to_string())
            });
            return Some((stage, percent));
        }
        None
    })
}

/// The step the optimizer or chkdsk is on, as it names it, from the end of what it printed:
/// "Free Space Consolidation" (from "Free Space Consolidation:  59% complete..."), or
/// "Examining file name linkage" (from chkdsk's "Stage 2: Examining file name linkage ...").
pub fn step_of(text: &str) -> Option<String> {
    text.split(['\n', '\r']).rev().find_map(|line| {
        let line = line.trim();
        if line.contains("% complete") {
            let (name, _) = line.split_once(':')?;
            return Some(name.trim().to_string()).filter(|n| !n.is_empty());
        }
        let (_, named) = line.strip_prefix("Stage ")?.split_once(':')?;
        Some(named.trim().trim_end_matches('.').trim().to_string()).filter(|n| !n.is_empty())
    })
}

/// A step in plain words, for the ones Windows' tools name (in English); `None` for any other.
pub fn step_words(step: &str) -> Option<&'static str> {
    let step = step.to_lowercase();
    let known: &[(&str, &str)] = &[
        ("analysis", "Looking at how the drive is laid out"),
        ("free space consolidation", "Gathering the free space"),
        ("defragmentation", "Moving the pieces of files together"),
        ("retrim", "Telling the SSD which space is free"),
        ("eviction", "Making room to move files"),
        ("boot optimization", "Placing start-up files together"),
        ("slab", "Tidying the storage"),
        ("tier optimization", "Moving data to the faster storage"),
        ("basic file system structure", "Checking the file records"),
        ("file name linkage", "Checking the folders"),
        ("security descriptors", "Checking the permissions"),
    ];
    known
        .iter()
        .find(|(name, _)| step.contains(name))
        .map(|(_, words)| *words)
}

fn run_how(
    runner: &dyn CommandRunner,
    on_console: bool,
    program: &std::path::Path,
    args: &[String],
    timeout: Duration,
    watch: &mut dyn FnMut(&str),
) -> io::Result<crate::process::ProgramOutput> {
    if on_console {
        runner.run_on_console(program, args, timeout, watch)
    } else {
        runner.run_watching(program, args, timeout, watch)
    }
}

/// Analyzes or optimizes one drive as [`run_defrag`] does, with the optimizer's progress shown
/// (`/U`), or checks it for errors (`chkdsk`, changing nothing), keeping the status file at
/// `status` up to date (at most about once a second while the percentage moves).
pub fn run_tracked(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    root: &str,
    action: Action,
    status: Option<&std::path::Path>,
) -> io::Result<RunStatus> {
    let drive = drive_letter(root)?;
    let (name, args) = match action {
        Action::Analyze => ("defrag.exe", vec![drive.clone(), "/A".into(), "/U".into()]),
        Action::Optimize => ("defrag.exe", vec![drive.clone(), "/O".into(), "/U".into()]),
        Action::Check => (
            "chkdsk.exe",
            check_args(
                &drive,
                fusionpc_win::file_system(&format!("{drive}\\")).as_deref(),
            ),
        ),
    };
    let program = resolve_system_program(name, env)
        .map_err(|e| io::Error::other(format!("cannot locate {name}: {e:?}")))?;
    let mut current = RunStatus {
        drive: drive.clone(),
        action: action.id().to_string(),
        started: now_seconds(),
        pid: std::process::id(),
        percent: None,
        stage: None,
        finished: None,
        ending: None,
        lines: Vec::new(),
        report: None,
    };
    let save = |s: &RunStatus| {
        if let Some(path) = status {
            let _ = write_status(path, s);
        }
    };
    save(&current);
    // What the program printed and when, beside the status file (`output.log`), to see how its
    // progress arrives. Rewritten each run, at most about 1 MB.
    let mut log = status
        .map(|p| p.with_file_name("output.log"))
        .and_then(|p| std::fs::File::create(p).ok());
    let mut logged = 0_usize;
    let began = std::time::Instant::now();
    // So `fusionpc-cli disk stop` can stop the program started here.
    fusionpc_win::allow_ctrl_c_in_children();
    let mut seen = String::new();
    let mut step_now: Option<String> = None;
    let mut last_saved = std::time::Instant::now();
    // defrag prints its progress at once only to a console; into a pipe it holds it back in
    // 4 KB pieces (nothing for half a minute, then all of it). chkdsk does not.
    let result = run_how(
        runner,
        action != Action::Check,
        &program,
        &args,
        Duration::from_secs(6 * 3600),
        &mut |text| {
            if let Some(file) = log.as_mut().filter(|_| logged < 1 << 20) {
                use std::io::Write;
                let line = format!(
                    "[{:8.1}s {:5} bytes] {}\n",
                    began.elapsed().as_secs_f32(),
                    text.len(),
                    text.replace('\r', "\\r").replace('\n', "\\n")
                );
                logged += line.len();
                let _ = file.write_all(line.as_bytes());
            }
            // Keep the tail only: the percentage is always near the end.
            seen.push_str(text);
            if seen.len() > 4096 {
                let from = (seen.len() - 1024..seen.len())
                    .find(|i| seen.is_char_boundary(*i))
                    .unwrap_or(0);
                seen = seen[from..].to_string();
            }
            // The step is kept once seen: the text it was in may be cut from `seen` later.
            if let Some(step) = step_of(&seen) {
                step_now = Some(step);
            }
            let percent = progress_of(&seen).map(|(_, p)| p);
            let moved = step_now != current.stage
                || percent.map(f32::floor) != current.percent.map(f32::floor);
            if moved
                && (step_now != current.stage || last_saved.elapsed() >= Duration::from_secs(1))
            {
                current.stage = step_now.clone();
                current.percent = percent;
                save(&current);
                last_saved = std::time::Instant::now();
            }
        },
    );
    let asked_to_stop = status.is_some_and(|p| stop_asked_since(p, current.started));
    current.finished = Some(now_seconds());
    current.percent = None;
    current.stage = None;
    match &result {
        Ok(output) => {
            let text = format!("{}\n{}", output.stdout, output.stderr);
            let (mut ended, words) = if action == Action::Check {
                let lacks_rights = args.len() > 1 && fusionpc_win::is_elevated() == Some(false);
                let (ended, words) = check_ending(output, lacks_rights);
                (ended, Some(words))
            } else {
                (ending(output), optimizer_code(&text).and_then(code_words))
            };
            if matches!(ended, Ending::Failed | Ending::Problems) && asked_to_stop {
                ended = Ending::Stopped;
            }
            let words = if ended == Ending::Stopped && action == Action::Check {
                Some("Stopped before the end. The check changes nothing, so that is safe.")
            } else {
                words
            };
            current.lines = words
                .map(str::to_string)
                .into_iter()
                // `chkdsk` on exFAT or FAT without administrator rights says this, then checks
                // all the same; beside a clean result it only confuses.
                .chain(
                    last_lines(&text, 7)
                        .into_iter()
                        .filter(|l| ended != Ending::Done || l != "Access is denied."),
                )
                .collect();
            current.ending = Some(ended);
            if action == Action::Optimize {
                current.report = Some(optimize_report(&text));
            }
        }
        Err(error) => {
            current.lines = vec![error.to_string()];
            current.ending = Some(if asked_to_stop {
                Ending::Stopped
            } else {
                Ending::Failed
            });
        }
    }
    save(&current);
    result.map(|_| current)
}

/// The ids of the runs of Windows' optimizer (`defrag`) and disk check (`chkdsk`) going now,
/// whoever started them (FusionPC, a terminal, Windows' weekly run).
pub fn optimizer_runs() -> Vec<u32> {
    fusionpc_win::process_names()
        .map(|list| {
            list.into_iter()
                .filter(|(_, name)| {
                    name.eq_ignore_ascii_case("defrag.exe")
                        || name.eq_ignore_ascii_case("chkdsk.exe")
                })
                .map(|(pid, _)| pid)
                .collect()
        })
        .unwrap_or_default()
}

/// Whether the command line running a FusionPC run is still there.
pub fn still_running(pid: u32) -> bool {
    fusionpc_win::process_names()
        .map(|list| {
            list.iter()
                .any(|(id, name)| *id == pid && name.eq_ignore_ascii_case("fusionpc-cli.exe"))
        })
        .unwrap_or(false)
}

/// What [`stop_all`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stopped {
    /// Stopped by Ctrl+C, the clean way.
    pub asked: usize,
    /// Did not answer Ctrl+C within the patience, so ended.
    pub ended: usize,
    /// Could not be stopped, with Windows' reason.
    pub failed: Vec<String>,
}

/// Stops every run of Windows' optimizer: Ctrl+C first, then, for any still running after
/// `patience`, ends it. Needs administrator rights. Meant for the short-lived `fusionpc-cli disk stop`
/// (see [`fusionpc_win::send_ctrl_c`]).
pub fn stop_all(status: &[std::path::PathBuf], patience: Duration) -> Stopped {
    let mut done = Stopped::default();
    let runs = optimizer_runs();
    if runs.is_empty() {
        return done;
    }
    // Beside every status file there may be, since the run may have kept either.
    for path in status {
        mark_stop(path);
    }
    let mut pressed = Vec::new();
    for pid in &runs {
        match fusionpc_win::send_ctrl_c(*pid) {
            Ok(()) => pressed.push(*pid),
            Err(error) => done
                .failed
                .push(format!("Ctrl+C did not reach it: {error}")),
        }
    }
    let waited = std::time::Instant::now();
    let alive = |pid: &u32| optimizer_runs().contains(pid);
    while pressed.iter().any(alive) && waited.elapsed() < patience {
        std::thread::sleep(Duration::from_millis(250));
    }
    for pid in pressed {
        if !alive(&pid) {
            done.asked += 1;
            continue;
        }
        match fusionpc_win::end_process(pid) {
            Ok(()) => done.ended += 1,
            Err(error) => done.failed.push(format!("It could not be ended: {error}")),
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::arguments_allowed;
    use crate::testutil::TempDir;
    use std::cell::RefCell;
    use std::path::Path;

    struct Recorder(RefCell<Vec<String>>);

    impl CommandRunner for Recorder {
        fn run(&self, program: &Path, args: &[String], _t: Duration) -> io::Result<ProgramOutput> {
            let name = program
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            assert!(
                arguments_allowed(&name, args),
                "{name} {args:?} must pass the allowlist"
            );
            self.0
                .borrow_mut()
                .push(format!("{name} {}", args.join(" ")));
            Ok(ProgramOutput {
                code: Some(0),
                ..ProgramOutput::default()
            })
        }
    }

    fn system_root() -> (TempDir, impl Fn(&str) -> Option<String>) {
        let dir = TempDir::new();
        dir.write("windows/System32/defrag.exe", 1);
        let root = dir.path().join("windows").to_string_lossy().into_owned();
        (dir, move |n: &str| {
            n.eq_ignore_ascii_case("SystemRoot").then(|| root.clone())
        })
    }

    #[test]
    fn analyze_and_optimize_use_exactly_the_allowlisted_arguments() {
        let (_dir, env) = system_root();
        let recorder = Recorder(RefCell::new(Vec::new()));
        run_defrag(&recorder, &env, r"c:\", Action::Analyze).expect("analyze");
        run_defrag(&recorder, &env, "D:", Action::Optimize).expect("optimize");
        assert_eq!(
            *recorder.0.borrow(),
            ["defrag.exe C: /A", "defrag.exe D: /O"]
        );
    }

    #[test]
    fn wiping_free_space_is_for_a_whole_drive_only() {
        let (_dir, env) = system_root();
        let recorder = Recorder(RefCell::new(Vec::new()));
        wipe_free_space(&recorder, &env, "E:\\").expect("wipe");
        assert_eq!(*recorder.0.borrow(), ["fusionpc wipe-free-space E:"]);
    }

    #[test]
    fn anything_that_is_not_a_drive_is_refused_before_a_program_starts() {
        let (_dir, env) = system_root();
        let recorder = Recorder(RefCell::new(Vec::new()));
        for bad in [r"C:\Users", "C", "..", "", r"\\server\share", "C:/x"] {
            assert!(
                run_defrag(&recorder, &env, bad, Action::Optimize).is_err(),
                "{bad}"
            );
            assert!(wipe_free_space(&recorder, &env, bad).is_err(), "{bad}");
        }
        assert!(recorder.0.borrow().is_empty());
    }

    #[test]
    fn the_allowlist_accepts_nothing_wider() {
        for args in [
            vec!["C:", "/X"],
            vec!["/C"],
            vec!["C:", "/O", "/V"],
            vec!["C:", "/O", "/U", "/V"],
            vec!["C:", "/U"],
            vec!["C:\\Users", "/O"],
        ] {
            let args: Vec<String> = args.into_iter().map(String::from).collect();
            assert!(!arguments_allowed("defrag.exe", &args), "{args:?}");
        }
        let wipe = |drive: &str| vec!["wipe-free-space".to_string(), drive.to_string()];
        for drive in ["C:\\Users", "C:\\", "CC", ""] {
            assert!(!arguments_allowed("fusionpc", &wipe(drive)), "{drive}");
        }
        assert!(arguments_allowed("fusionpc", &wipe("C:")));
        assert!(!arguments_allowed("cipher.exe", &["/w:C:\\".to_string()]));
    }

    #[test]
    fn a_missing_program_is_an_error_not_a_crash() {
        let dir = TempDir::new();
        let root = dir.path().to_string_lossy().into_owned();
        let env = move |n: &str| n.eq_ignore_ascii_case("SystemRoot").then(|| root.clone());
        let recorder = Recorder(RefCell::new(Vec::new()));
        assert!(run_defrag(&recorder, &env, "C:", Action::Analyze).is_err());
    }

    #[test]
    fn the_fixed_drives_can_be_listed() {
        if cfg!(windows) {
            assert!(!drives().is_empty());
        }
    }

    #[test]
    fn the_newest_change_to_each_drive_is_read_and_looking_is_not_counted() {
        let entry = |t: &str, op: &str, d: &str| (t.to_string(), op.to_string(), d.to_string());
        let entries = [
            entry("2026-10-18T16:55:14.50Z", "analysis", "(C:)"),
            entry("2026-10-18T01:07:57.85Z", "defragmentation", "(C:)"),
            entry("2026-10-18T00:52:10.72Z", "shrink", "(C:)"),
            entry("2026-09-01T07:00:00.00Z", "retrim", "(D:)"),
            entry("2026-09-10T07:00:00.00Z", "retrim", "(D:)"),
            entry("2025-12-12T20:42:25.34Z", "boot optimisation", "(C:)"),
            entry("nonsense", "retrim", "(E:)"),
            entry("2026-01-01T00:00:00.00Z", "retrim", "\\\\?\\Volume{x}"),
        ];
        // Four hours behind UTC: the defragmentation just after midnight UTC was on the 17th.
        assert_eq!(
            history_from(&entries, -4 * 3600),
            vec![
                ("C:".to_string(), Date::new(2026, 10, 17).expect("date")),
                ("D:".to_string(), Date::new(2026, 9, 10).expect("date")),
            ]
        );
        assert_eq!(
            history_from(&entries, 0)[0],
            ("C:".to_string(), Date::new(2026, 10, 18).expect("date"))
        );
        assert!(history_from(&[], 0).is_empty());
    }

    #[test]
    fn wiping_takes_longer_on_a_hard_disk_than_on_an_ssd_and_grows_with_the_space() {
        let gb = 1u64 << 30;
        let hdd = wipe_estimate(100 * gb, Some(Media::Hdd));
        let ssd = wipe_estimate(100 * gb, Some(Media::Ssd));
        assert!(hdd > ssd);
        assert!(wipe_estimate(200 * gb, Some(Media::Hdd)) > hdd);
        assert_eq!(wipe_estimate(0, None), Duration::ZERO);
        // 100 GB at 80 MB/s, three passes: a bit over an hour.
        assert!(hdd.as_secs() > 3600 && hdd.as_secs() < 7 * 3600, "{hdd:?}");
    }

    #[test]
    fn the_optimizers_reports_say_what_it_did() {
        // The start and end of what it prints on C:.
        let text = "Invoking defragmentation on (C:)...\nPre-Optimization Report:\n        Volume Information:\n                Total fragmented space      = 2%\nPerforming pass 1:\nThe operation completed successfully.\nPost Defragmentation Report:\n        Volume Information:\n                Total fragmented space      = 0%\n";
        let report = optimize_report(text);
        assert_eq!(report.operation.as_deref(), Some("defragmentation"));
        assert_eq!(
            (report.fragmented_before, report.fragmented_after),
            (Some(2), Some(0))
        );
        let trim = optimize_report(
            "Invoking retrim on (D:)...\n        Retrim:  100% complete.\n                Total space trimmed         = 51.20 GB\n",
        );
        assert_eq!(trim.operation.as_deref(), Some("retrim"));
        assert_eq!(trim.trimmed.as_deref(), Some("51.20 GB"));
        assert_eq!(trim.fragmented_before, None);
    }

    #[test]
    fn the_step_is_read_and_said_in_plain_words() {
        // As the optimizer and chkdsk print them.
        let defrag = "Performing pass 4:\n        Defragmentation:  100% complete.\n        Free Space Consolidation:  59% complete...\n";
        assert_eq!(step_of(defrag).as_deref(), Some("Free Space Consolidation"));
        let chkdsk = "Stage 2: Examining file name linkage ...\r\nProgress: 504368 of 1155840 done; Stage: 43%; Total: 17%; ETA:   0:00:23 .. \r";
        assert_eq!(
            step_of(chkdsk).as_deref(),
            Some("Examining file name linkage")
        );
        assert_eq!(step_of("12 percent completed.\r"), None);
        assert_eq!(
            step_words("Free Space Consolidation"),
            Some("Gathering the free space")
        );
        assert_eq!(
            step_words("Examining basic file system structure"),
            Some("Checking the file records")
        );
        assert_eq!(step_words("Unknown Operation"), None);
    }

    fn printed(stdout: &str) -> ProgramOutput {
        ProgramOutput {
            code: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    /// What a stopped Optimize prints.
    fn cancelled_with_progress() -> String {
        "Invoking defragmentation on (C:)...\r\nAnalysis:  43% complete...\rAnalysis:  44% complete...\rAnalysis:  55% complete...\r\nCancelling operation...\r\nThe user cancelled the operation. (0x89000006)\r\n".into()
    }

    #[test]
    fn a_check_is_judged_by_chkdsk_exit_code_and_says_it_plainly() {
        // What `chkdsk D:` prints for an exFAT stick (shortened).
        let clean = ProgramOutput {
            code: Some(0),
            stdout: "The type of the file system is exFAT.\r\nAccess is denied.\r\nVolume Serial Number is 31A6-CFD0\r\nWindows is verifying files and folders...\r\n0 percent completed.\r12 percent completed..\r\nFile and folder verification is complete.\r\n\r\nWindows has scanned the file system and found no problems.\r\nNo further action is required.\r\n   121735424 KB total disk space.\r\n      131072 bytes in each allocation unit.\r\n".into(),
            stderr: String::new(),
        };
        assert_eq!(check_ending(&clean, false).0, Ending::Done);
        assert_eq!(
            last_lines(&clean.stdout, 3),
            [
                "File and folder verification is complete.",
                "Windows has scanned the file system and found no problems.",
                "No further action is required."
            ]
        );
        assert_eq!(
            progress_of("0 percent completed.\r12 percent completed.."),
            Some((None, 12.0))
        );
        // `chkdsk C: /scan` without administrator rights, as seen the same day.
        let denied = ProgramOutput {
            code: Some(3),
            stdout: "Access Denied as you do not have sufficient privileges or\nthe disk may be locked by another process.\nYou have to invoke this utility running in elevated mode\n".into(),
            stderr: String::new(),
        };
        assert_eq!(check_ending(&denied, false).0, Ending::Failed);
        // The same refusal on a French Windows: no English words to read, so only knowing that
        // the process is not elevated tells it from problems on the drive.
        let refused_fr = ProgramOutput {
            code: Some(3),
            stdout: "Accès refusé car vous ne disposez pas de privilèges suffisants ou\nle disque est peut-être verrouillé par un autre processus.\nVous devez appeler cet utilitaire en mode élevé\n".into(),
            stderr: String::new(),
        };
        assert_eq!(check_ending(&refused_fr, true).0, Ending::Failed);
        let found = ProgramOutput {
            code: Some(3),
            stdout: "Windows found problems with the file system.\n".into(),
            stderr: String::new(),
        };
        assert_eq!(check_ending(&found, false).0, Ending::Problems);
        let scan = "Stage 1: Examining basic file system structure ...\r\n  Progress: 9 of 20 done; Stage: 45%; Total: 12%; ETA:   0:00:20 ..";
        assert_eq!(
            progress_of(scan),
            Some((
                Some("Examining basic file system structure".to_string()),
                12.0
            ))
        );
    }

    #[test]
    fn a_check_scans_ntfs_online_and_only_reads_the_others() {
        assert_eq!(check_args("C:", Some("NTFS")), ["C:", "/scan"]);
        assert_eq!(check_args("D:", Some("exFAT")), ["D:"]);
        assert!(check_needs_admin(Some("NTFS")) && !check_needs_admin(Some("FAT32")));
        for allowed in [vec!["C:", "/scan"], vec!["D:"]] {
            let args: Vec<String> = allowed.into_iter().map(String::from).collect();
            assert!(arguments_allowed("chkdsk.exe", &args), "{args:?}");
            assert!(crate::commands::only_reads("chkdsk.exe", &args), "{args:?}");
        }
        for refused in [
            vec!["C:", "/F"],
            vec!["C:", "/R"],
            vec!["C:", "/X"],
            vec!["C:", "/spotfix"],
            vec!["C:", "/scan", "/forceofflinefix"],
            vec!["C:\\Users"],
        ] {
            let args: Vec<String> = refused.into_iter().map(String::from).collect();
            assert!(!arguments_allowed("chkdsk.exe", &args), "{args:?}");
        }
    }

    #[test]
    fn the_optimizer_is_judged_by_its_message_not_its_exit_code() {
        // The optimizer exits with code 0 even when it printed this.
        let busy = printed(
            "Invoking defragmentation on (C:)...\r\n\tAn operation is currently in progress on this volume. (0x89000000)\r\n",
        );
        assert_eq!(optimizer_code(&busy.stdout), Some(CODE_BUSY));
        assert_eq!(ending(&busy), Ending::Failed);
        let cancelled = printed(
            "Invoking analysis on (C:)...\nCancelling operation...\nThe user cancelled the operation. (0x89000006)\n",
        );
        assert_eq!(ending(&cancelled), Ending::Stopped);
        let fine = printed("Invoking retrim on (C:)...\nThe operation completed successfully.\n");
        assert_eq!(ending(&fine), Ending::Done);
        assert_eq!(
            progress_of("Analysis:  43% complete...\rAnalysis:  55% complete..."),
            Some((Some("Analysis".to_string()), 55.0))
        );
        assert_eq!(
            last_lines(&cancelled_with_progress(), 6),
            [
                "Invoking defragmentation on (C:)...",
                "Cancelling operation...",
                "The user cancelled the operation. (0x89000006)"
            ]
        );
        let crashed = ProgramOutput {
            code: Some(1),
            ..printed("")
        };
        assert_eq!(ending(&crashed), Ending::Failed);
        assert_eq!(optimizer_code("no code (0xZZ) here"), None);
        assert!(code_words(CODE_BUSY).is_some_and(|w| w.contains("already")));
    }

    struct Says(&'static str);

    impl CommandRunner for Says {
        fn run(&self, program: &Path, args: &[String], _t: Duration) -> io::Result<ProgramOutput> {
            let name = program
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            assert!(arguments_allowed(&name, args), "{name} {args:?}");
            assert_eq!(args.last().map(String::as_str), Some("/U"));
            Ok(printed(self.0))
        }
    }

    #[test]
    fn a_tracked_run_leaves_a_finished_status_in_plain_words() {
        let (dir, env) = system_root();
        let path = dir.path().join("disk").join("status.json");
        let said = "Invoking defragmentation on (C:)...\n\tAn operation is currently in progress on this volume. (0x89000000)\n";
        let status =
            run_tracked(&Says(said), &env, r"C:\", Action::Optimize, Some(&path)).expect("run");
        assert_eq!(read_status(&path).as_ref(), Some(&status));
        assert_eq!(
            (status.drive.as_str(), status.action.as_str()),
            ("C:", "optimize")
        );
        assert_eq!(status.ending, Some(Ending::Failed));
        assert!(status.finished.is_some());
        assert_eq!(status.lines[0], code_words(CODE_BUSY).unwrap_or_default());
        assert!(
            status
                .lines
                .last()
                .is_some_and(|l| l.ends_with("(0x89000000)"))
        );
    }

    #[test]
    fn a_run_asked_to_stop_says_stopped_even_when_it_was_ended() {
        let (dir, env) = system_root();
        let path = dir.path().join("status.json");
        // What `stop_all` leaves; the optimizer was ended, so it printed no code.
        struct Ended<'a>(&'a Path);
        impl CommandRunner for Ended<'_> {
            fn run(&self, _p: &Path, _a: &[String], _t: Duration) -> io::Result<ProgramOutput> {
                mark_stop(self.0);
                Ok(ProgramOutput {
                    code: Some(1),
                    ..ProgramOutput::default()
                })
            }
        }
        let status =
            run_tracked(&Ended(&path), &env, "C:", Action::Analyze, Some(&path)).expect("run");
        assert_eq!(status.ending, Some(Ending::Stopped));
        // An old mark does not make the next run "stopped".
        let fine = run_tracked(
            &Says(
                "The operation completed successfully.
",
            ),
            &env,
            "C:",
            Action::Analyze,
            Some(&path),
        )
        .expect("run");
        assert!(stop_mark(&path).exists());
        assert_eq!(fine.ending, Some(Ending::Done));
    }
}
