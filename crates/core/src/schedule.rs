//! Scheduled care: run `fusionpc-cli care` on a schedule through Windows Task Scheduler.
//!
//! FusionPC makes one task, `FusionPC\Care`, through Task Scheduler's own interface (the
//! built-in `care-task` action, [`perform`]; no `schtasks` is started). The task starts the command-line
//! program as `fusionpc-cli.exe care`, which cleans the same rules a click on Clean would (the
//! preselected ones, or the list saved for it) and adds the run to the history. The task runs as
//! the person who made it, with their rights, unless they ask for the highest rights (which needs
//! FusionPC to be started as administrator to set up). It can be removed again at any time.

use std::io;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::commands::resolve_system_program;
use crate::process::CommandRunner;

/// The rules scheduled care cleans. Empty means the same default rules a click on Clean would.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CareSettings {
    #[serde(default)]
    pub rules: Vec<String>,
    /// Clean only when the system drive has less than this percent free. Empty means every run
    /// cleans, so a daily task with this set is "run when space is low".
    #[serde(default)]
    pub only_when_free_below: Option<u8>,
    /// Also optimize the fixed drives after cleaning (trim an SSD, defragment a hard disk). This
    /// needs administrator rights, so it only works in a task set to run with the highest rights.
    #[serde(default)]
    pub optimize_drives: bool,
    /// Also run the quick health check and keep what it finds.
    #[serde(default)]
    pub health_check: bool,
}

impl CareSettings {
    /// Whether a run should go ahead given how much of the system drive is free (0.0 to 1.0).
    pub fn should_run(&self, free_fraction: f32) -> bool {
        self.only_when_free_below
            .is_none_or(|percent| free_fraction * 100.0 < f32::from(percent))
    }
}

/// `%APPDATA%\FusionPC\care.json`, if `APPDATA` is known.
pub fn care_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(
        std::path::PathBuf::from(base)
            .join("FusionPC")
            .join("care.json"),
    )
}

/// The saved settings. No file means the defaults; a damaged file is an error, because a
/// scheduled clean must not guess which rules were meant.
pub fn load_care(path: &Path) -> io::Result<CareSettings> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {e}", path.display()),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(CareSettings::default()),
        Err(e) => Err(e),
    }
}

pub fn save_care(path: &Path, settings: &CareSettings) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(
        &temporary,
        serde_json::to_string_pretty(settings).map_err(io::Error::other)?,
    )?;
    std::fs::rename(&temporary, path)
}

/// What the extras of a scheduled run did, kept in `care-last.json` for the app to show.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CareSummary {
    /// Seconds since 1970.
    pub when: u64,
    /// For each drive: `C:\ optimized`, or `C:\ not optimized (why)`.
    #[serde(default)]
    pub optimized: Vec<String>,
    /// The titles of the findings the health check raised that deserve a look.
    #[serde(default)]
    pub findings: Vec<String>,
    /// Whether the health check ran (an empty list then means "nothing found").
    #[serde(default)]
    pub health_checked: bool,
}

pub fn summary_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(
        std::path::PathBuf::from(base)
            .join("FusionPC")
            .join("care-last.json"),
    )
}

/// The summary of the last scheduled run's extras, if there is one and it can be read.
pub fn load_summary(path: &Path) -> Option<CareSummary> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

pub fn save_summary(path: &Path, summary: &CareSummary) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(
        &temporary,
        serde_json::to_string_pretty(summary).map_err(io::Error::other)?,
    )?;
    std::fs::rename(&temporary, path)
}

/// Does the extras a person switched on, after the clean: optimizes each drive with `optimize`,
/// and runs `health` for the findings worth a look. A drive that cannot be optimized is noted and
/// the rest carry on; nothing here stops the run.
pub fn run_extras(
    settings: &CareSettings,
    now: u64,
    drives: &[String],
    optimize: &dyn Fn(&str) -> Result<(), String>,
    health: &dyn Fn() -> Vec<String>,
) -> CareSummary {
    let mut summary = CareSummary {
        when: now,
        ..CareSummary::default()
    };
    if settings.optimize_drives {
        for drive in drives {
            summary.optimized.push(match optimize(drive) {
                Ok(()) => format!("{drive} optimized"),
                Err(why) => format!("{drive} not optimized ({why})"),
            });
        }
    }
    if settings.health_check {
        summary.findings = health();
        summary.health_checked = true;
    }
    summary
}

/// The task's name in Task Scheduler.
pub const TASK_NAME: &str = r"FusionPC\Care";

const DAYS: [&str; 7] = ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Frequency {
    Daily,
    /// On this day of the week (0 is Monday).
    Weekly(u8),
    /// On this day of the month (1 to 28, so every month has it).
    Monthly(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub frequency: Frequency,
    pub hour: u8,
    pub minute: u8,
    /// Run with the highest rights the person has (needs FusionPC started as administrator).
    pub highest_rights: bool,
}

impl Schedule {
    pub fn valid(&self) -> bool {
        self.hour < 24
            && self.minute < 60
            && match self.frequency {
                Frequency::Daily => true,
                Frequency::Weekly(d) => d < 7,
                Frequency::Monthly(d) => (1..=28).contains(&d),
            }
    }

    pub fn describe(&self) -> String {
        let when = format!("{:02}:{:02}", self.hour, self.minute);
        match self.frequency {
            Frequency::Daily => format!("every day at {when}"),
            Frequency::Weekly(d) => format!(
                "every {} at {when}",
                [
                    "Monday",
                    "Tuesday",
                    "Wednesday",
                    "Thursday",
                    "Friday",
                    "Saturday",
                    "Sunday"
                ][usize::from(d.min(6))]
            ),
            Frequency::Monthly(d) => format!("on day {d} of every month at {when}"),
        }
    }
}

/// A path that may appear in the task's command: a drive letter, plain folder names, ending in
/// `fusionpc-cli.exe`.
pub fn valid_program(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.len() >= 12
        && path.len() <= 240
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\'
        && path.to_lowercase().ends_with(r"\fusionpc-cli.exe")
        && !path.contains(r"\..\")
        && !path.contains(r"\\")
        && path
            .chars()
            .skip(2)
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-' | '\\' | '(' | ')'))
}

fn command_line(program: &str) -> String {
    format!("\"{program}\" care")
}

/// The `schtasks` arguments that create or replace the task, or `None` if something is invalid.
pub fn create_args(program: &Path, schedule: &Schedule) -> Option<Vec<String>> {
    let program = program.to_string_lossy();
    if !valid_program(&program) || !schedule.valid() {
        return None;
    }
    let mut args: Vec<String> = ["/Create", "/TN", TASK_NAME, "/SC"]
        .map(String::from)
        .to_vec();
    match schedule.frequency {
        Frequency::Daily => args.push("DAILY".into()),
        Frequency::Weekly(d) => {
            args.extend(["WEEKLY".into(), "/D".into(), DAYS[usize::from(d)].into()]);
        }
        Frequency::Monthly(d) => {
            args.extend(["MONTHLY".into(), "/D".into(), d.to_string()]);
        }
    }
    args.extend([
        "/ST".into(),
        format!("{:02}:{:02}", schedule.hour, schedule.minute),
        "/TR".into(),
        command_line(&program),
        "/F".into(),
    ]);
    if schedule.highest_rights {
        args.extend(["/RL".into(), "HIGHEST".into()]);
    }
    Some(args)
}

fn simple(verb: &str, extra: &[&str]) -> Vec<String> {
    let mut args = vec![verb.to_string(), "/TN".into(), TASK_NAME.into()];
    args.extend(extra.iter().map(|s| (*s).to_string()));
    args
}

pub fn delete_args() -> Vec<String> {
    simple("/Delete", &["/F"])
}

pub fn run_args() -> Vec<String> {
    simple("/Run", &[])
}

pub fn query_args() -> Vec<String> {
    simple("/Query", &["/FO", "CSV", "/V", "/NH"])
}

/// Whether `args` is exactly one of the shapes above (used by the command allowlist).
pub fn arguments_allowed(args: &[&str]) -> bool {
    let time = |t: &str| {
        t.len() == 5
            && t.as_bytes()[2] == b':'
            && t[..2].parse::<u8>().is_ok_and(|h| h < 24)
            && t[3..].parse::<u8>().is_ok_and(|m| m < 60)
            && t[..2].bytes().all(|b| b.is_ascii_digit())
            && t[3..].bytes().all(|b| b.is_ascii_digit())
    };
    let program_of = |tr: &str| -> bool {
        tr.strip_prefix('"')
            .and_then(|r| r.strip_suffix("\" care"))
            .is_some_and(valid_program)
    };
    match args {
        ["/Delete", "/TN", name, "/F"] => *name == TASK_NAME,
        ["/Run", "/TN", name] => *name == TASK_NAME,
        ["/Query", "/TN", name, "/FO", "CSV", "/V", "/NH"] => *name == TASK_NAME,
        ["/Create", "/TN", name, "/SC", rest @ ..] if *name == TASK_NAME => {
            let tail = match rest {
                [head @ .., "/RL", "HIGHEST"] => head,
                other => other,
            };
            match tail {
                ["DAILY", "/ST", t, "/TR", tr, "/F"] => time(t) && program_of(tr),
                ["WEEKLY", "/D", d, "/ST", t, "/TR", tr, "/F"] => {
                    DAYS.contains(d) && time(t) && program_of(tr)
                }
                ["MONTHLY", "/D", d, "/ST", t, "/TR", tr, "/F"] => {
                    d.parse::<u8>().is_ok_and(|n| (1..=28).contains(&n))
                        && !d.starts_with('0')
                        && time(t)
                        && program_of(tr)
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// What Task Scheduler says about the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskStatus {
    pub next_run: String,
    pub last_run: String,
    pub last_result: String,
    pub state: String,
}

/// Reads `schtasks /Query ... /FO CSV /V /NH`: one line of quoted fields in a fixed order.
pub fn parse_status(csv: &str) -> Option<TaskStatus> {
    let line = csv.lines().find(|l| l.trim_start().starts_with('"'))?;
    let mut fields: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(std::mem::take(&mut current)),
            other => current.push(other),
        }
    }
    fields.push(current);
    // HostName, TaskName, Next Run Time, Status, Logon Mode, Last Run Time, Last Result.
    (fields.len() > 6).then(|| TaskStatus {
        next_run: fields[2].clone(),
        state: fields[3].clone(),
        last_run: fields[5].clone(),
        last_result: fields[6].clone(),
    })
}

/// Task Scheduler's XML for the care task described by `schtasks /Create`-shaped arguments
/// (already checked by [`arguments_allowed`]).
pub fn task_xml(args: &[&str]) -> Option<String> {
    let at = |flag: &str| {
        args.iter()
            .position(|a| *a == flag)
            .and_then(|i| args.get(i + 1))
            .copied()
    };
    let (hour, minute) = at("/ST")?.split_once(':')?;
    let command = at("/TR")?;
    let program = command.strip_prefix('"')?.strip_suffix("\" care")?;
    let schedule = match at("/SC")? {
        "DAILY" => "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>".to_string(),
        "WEEKLY" => {
            const NAMES: [&str; 7] = [
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
                "Sunday",
            ];
            let day = DAYS.iter().position(|d| Some(*d) == at("/D"))?;
            format!(
                "<ScheduleByWeek><WeeksInterval>1</WeeksInterval><DaysOfWeek><{0}/></DaysOfWeek></ScheduleByWeek>",
                NAMES[day]
            )
        }
        "MONTHLY" => format!(
            "<ScheduleByMonth><DaysOfMonth><Day>{}</Day></DaysOfMonth><Months><January/><February/><March/><April/><May/><June/><July/><August/><September/><October/><November/><December/></Months></ScheduleByMonth>",
            at("/D")?.parse::<u8>().ok()?
        ),
        _ => return None,
    };
    let level = if args.ends_with(&["/RL", "HIGHEST"]) {
        "HighestAvailable"
    } else {
        "LeastPrivilege"
    };
    Some(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Author>FusionPC</Author><Description>FusionPC scheduled care</Description></RegistrationInfo>
  <Triggers><CalendarTrigger><StartBoundary>2026-01-01T{hour}:{minute}:00</StartBoundary><Enabled>true</Enabled>{schedule}</CalendarTrigger></Triggers>
  <Principals><Principal id="Author"><LogonType>InteractiveToken</LogonType><RunLevel>{level}</RunLevel></Principal></Principals>
  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>true</StartWhenAvailable><Enabled>true</Enabled><ExecutionTimeLimit>PT2H</ExecutionTimeLimit></Settings>
  <Actions Context="Author"><Exec><Command>{}</Command><Arguments>care</Arguments></Exec></Actions>
</Task>"#,
        fusionpc_win::tasks::xml_escape(program)
    ))
}

/// A time in seconds since 1970 (UTC) as this PC's local `YYYY-MM-DD HH:MM`, or "never".
fn local_time(seconds: Option<i64>) -> String {
    let Some(seconds) = seconds else {
        return "never".to_string();
    };
    let local = seconds + fusionpc_win::utc_offset_seconds();
    let day = crate::dates::Date::from_days(local.div_euclid(86_400));
    let minutes = local.rem_euclid(86_400) / 60;
    format!("{day} {:02}:{:02}", minutes / 60, minutes % 60)
}

/// Does what `schtasks` would for these (already allowed) arguments, through Task Scheduler's
/// interface. `/Query` answers with one quoted line in `schtasks /FO CSV /V /NH`'s order, which
/// [`parse_status`] reads.
pub fn perform(args: &[&str]) -> io::Result<String> {
    let (folder, name) = TASK_NAME.split_once('\\').unwrap_or(("", TASK_NAME));
    let folder = format!("\\{folder}\\");
    match args.first() {
        Some(&"/Create") => {
            let xml = task_xml(args).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "not a care schedule")
            })?;
            fusionpc_win::tasks::register(&folder, name, &xml).map(|()| String::new())
        }
        Some(&"/Delete") => fusionpc_win::tasks::delete(&folder, name).map(|()| String::new()),
        Some(&"/Run") => fusionpc_win::tasks::run(&folder, name).map(|()| String::new()),
        Some(&"/Query") => match fusionpc_win::tasks::find(&folder, name)? {
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "there is no care task",
            )),
            Some(task) => {
                let state = match task.state {
                    1 => "Disabled",
                    2 => "Queued",
                    4 => "Running",
                    _ => "Ready",
                };
                Ok(format!(
                    "\"\",\"\\{TASK_NAME}\",\"{}\",\"{state}\",\"Interactive\",\"{}\",\"{}\"\n",
                    local_time(task.next_run),
                    // SCHED_S_TASK_HAS_NOT_RUN: the "last run" Windows gives then is a placeholder.
                    local_time(task.last_run.filter(|_| task.last_result != 0x41303)),
                    task.last_result
                ))
            }
        },
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a care-task action",
        )),
    }
}

fn schtasks(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    args: &[String],
) -> io::Result<crate::process::ProgramOutput> {
    let program = resolve_system_program(crate::builtin::PROGRAM, env)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let args: Vec<String> = std::iter::once("care-task".to_string())
        .chain(args.iter().cloned())
        .collect();
    runner.run(&program, &args, Duration::from_secs(60))
}

/// The task, or `None` if there is none.
pub fn status(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
) -> io::Result<Option<TaskStatus>> {
    let output = schtasks(runner, env, &query_args())?;
    if !output.success() {
        return Ok(None);
    }
    Ok(parse_status(&output.stdout))
}

/// Creates (or replaces) the task.
pub fn set(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    program: &Path,
    schedule: &Schedule,
) -> io::Result<()> {
    let args = create_args(program, schedule).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the schedule or the program location is not valid",
        )
    })?;
    let output = schtasks(runner, env, &args)?;
    if output.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Task Scheduler said: {}",
            output.last_line()
        )))
    }
}

pub fn remove(runner: &dyn CommandRunner, env: &dyn Fn(&str) -> Option<String>) -> io::Result<()> {
    let output = schtasks(runner, env, &delete_args())?;
    if output.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Task Scheduler said: {}",
            output.last_line()
        )))
    }
}

pub fn run_now(runner: &dyn CommandRunner, env: &dyn Fn(&str) -> Option<String>) -> io::Result<()> {
    let output = schtasks(runner, env, &run_args())?;
    if output.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Task Scheduler said: {}",
            output.last_line()
        )))
    }
}

/// The folder, under `ProgramData`, that holds the copy of `fusionpc-cli.exe` a task with the
/// highest rights runs.
pub const PROTECTED_FOLDER: [&str; 2] = ["FusionPC", "bin"];

/// The protected folder's permissions, in SDDL, not inherited: Windows and administrators may do
/// anything; every account (Users) may only read and run what is there (`0x1200a9`), and so may
/// whoever owns the folder or a file in it (Owner Rights), so owning one gives no right to change
/// its permissions.
pub const BIN_SDDL: &str =
    "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)(A;OICI;0x1200a9;;;OW)";

/// The program the care task starts. With the highest rights it is the copy in the protected
/// folder under `program_data` (Task Scheduler starts it as administrator without asking, so it
/// must sit where only an administrator can change it, not in the person's own folders, where
/// FusionPC is installed and where any program they run could replace it or put a DLL beside it).
/// Without, the program that is running. `None` when the highest rights are asked for and
/// `ProgramData` is not known.
pub fn task_program(
    highest_rights: bool,
    running: &Path,
    program_data: Option<&Path>,
) -> Option<std::path::PathBuf> {
    if !highest_rights {
        return Some(running.to_path_buf());
    }
    let mut path = program_data?.to_path_buf();
    path.extend(PROTECTED_FOLDER);
    Some(path.join("fusionpc-cli.exe"))
}

/// Whether `path` is a link or junction (Windows follows those when setting permissions or
/// writing, so a planted one would lead FusionPC's copy somewhere else).
pub(crate) fn is_link(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        std::fs::symlink_metadata(path)
            .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
    }
}

fn sha256_of(path: &Path) -> io::Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(buffer.get(..read).unwrap_or_default());
    }
    Ok(hasher.finalize().into())
}

/// Puts a copy of `source` at `target` (from [`task_program`]) for a task with the highest
/// rights. Needs an administrator. The folders on the way are checked not to be links, the
/// `FusionPC` folder gets the audit folder's permissions (no account may rename or remove what is
/// in it) and the `bin` folder [`BIN_SDDL`]; anything already in `bin` is removed first (a DLL put
/// there before would load into the program), and the copy must match `source` byte for byte.
// Removes only what is inside FusionPC's own protected folder, and a copy it made itself; the
// cleaner's checks are for people's files.
#[allow(clippy::disallowed_methods)]
pub fn install_protected_copy(source: &Path, target: &Path) -> io::Result<()> {
    let refuse = |what: String| io::Error::new(io::ErrorKind::PermissionDenied, what);
    let bin = target
        .parent()
        .ok_or_else(|| refuse("no folder for the copy".into()))?;
    let base = bin
        .parent()
        .ok_or_else(|| refuse("no folder for the copy".into()))?;
    for folder in [base, bin] {
        if is_link(folder) {
            return Err(refuse(format!(
                "{} is a link to another place, so FusionPC will not put a program there",
                folder.display()
            )));
        }
        if !folder.is_dir() {
            std::fs::create_dir(folder)?;
        }
    }
    fusionpc_win::security::set_folder_permissions(base, crate::audit::FOLDER_SDDL)?;
    fusionpc_win::security::set_folder_permissions(bin, BIN_SDDL)?;
    for entry in std::fs::read_dir(bin)? {
        let path = entry?.path();
        if path.is_dir() && !is_link(&path) {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    let expected = sha256_of(source)?;
    let fresh = target.with_extension("exe.new");
    std::fs::copy(source, &fresh)?;
    if sha256_of(&fresh)? != expected {
        let _ = std::fs::remove_file(&fresh);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the copy of fusionpc-cli.exe does not match the original",
        ));
    }
    std::fs::rename(&fresh, target)
}

/// Removes the protected copy and its folder, when there is one (best effort: it needs an
/// administrator; a copy left behind runs only if a task points at it).
// Removes FusionPC's own protected folder, nothing of the person's.
#[allow(clippy::disallowed_methods)]
pub fn remove_protected_copy(program_data: &Path) {
    let Some(target) = task_program(true, Path::new(""), Some(program_data)) else {
        return;
    };
    if let Some(bin) = target.parent()
        && !is_link(bin)
        && bin.is_dir()
    {
        let _ = std::fs::remove_dir_all(bin);
    }
}

/// The program a new task should start, with the protected copy made first when the highest
/// rights are asked for (and the old copy removed when they are not).
pub fn prepare_program(running: &Path, highest_rights: bool) -> io::Result<std::path::PathBuf> {
    let program_data = fusionpc_win::system::program_data_folder().ok();
    let program = task_program(highest_rights, running, program_data.as_deref())
        .ok_or_else(|| io::Error::other("Windows would not say where ProgramData is"))?;
    if highest_rights {
        install_protected_copy(running, &program).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "could not put a protected copy of fusionpc-cli.exe in {}: {e}",
                    program.display()
                ),
            )
        })?;
    } else if let Some(program_data) = &program_data {
        remove_protected_copy(program_data);
    }
    Ok(program)
}

/// An administrator's care run cleans only FusionPC's own rules: the rules a person wrote, and
/// any id not among `builtin`, are refused, since `care.json` sits in a folder any of their
/// programs can write.
pub fn check_elevated_rules(rules: &[String], builtin: &[&str]) -> Result<(), String> {
    match rules.iter().find(|id| !builtin.contains(&id.as_str())) {
        Some(id) => Err(format!(
            "scheduled care with administrator rights cleans only FusionPC's own rules, and \"{id}\" is not one of them"
        )),
        None => Ok(()),
    }
}

/// The choices the page offers for how often.
pub const KINDS: [&str; 3] = ["Every day", "Every week", "Every month"];
/// The days of the week, Monday first.
pub const DAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
/// The minutes the page offers.
pub const MINUTES: [u8; 4] = [0, 15, 30, 45];

/// What Task Scheduler said about the task.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Task {
    #[default]
    Asking,
    None,
    Scheduled(TaskStatus),
    Failed(String),
}

/// The schedule a page's choices describe: `kind` 0 every day, 1 every week (on `weekday`, 0 is
/// Monday), 2 every month (on `month_day`). `None` when it is not a valid one.
pub fn schedule_from(
    kind: usize,
    weekday: u8,
    month_day: u8,
    hour: u8,
    minute: u8,
    highest_rights: bool,
) -> Option<Schedule> {
    let frequency = match kind {
        0 => Frequency::Daily,
        1 => Frequency::Weekly(weekday),
        _ => Frequency::Monthly(month_day),
    };
    let schedule = Schedule {
        frequency,
        hour,
        minute,
        highest_rights,
    };
    schedule.valid().then_some(schedule)
}

/// Asks Task Scheduler about the task (changes nothing).
pub fn read_task() -> Task {
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    match status(&runner, &crate::scan::system_env) {
        Ok(Some(status)) => Task::Scheduled(status),
        Ok(None) => Task::None,
        Err(error) => Task::Failed(error.to_string()),
    }
}

/// Creates or replaces the task. It starts `fusionpc-cli.exe`, which sits next to `beside` (the
/// running app), or, with the highest rights, a copy of it where only an administrator can change
/// it ([`prepare_program`]).
pub fn save_task(schedule: Schedule, beside: &Path) -> Result<String, String> {
    let program = beside.with_file_name("fusionpc-cli.exe");
    if !program.is_file() {
        return Err(format!(
            "fusionpc-cli.exe, the command-line program, must be next to the app ({} was not found).",
            program.display()
        ));
    }
    let program = prepare_program(&program, schedule.highest_rights).map_err(|e| e.to_string())?;
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    set(&runner, &crate::scan::system_env, &program, &schedule).map_err(|e| e.to_string())?;
    Ok(format!("Automatic care runs {}.", schedule.describe()))
}

/// Removes the task and the protected copy of the command-line program.
pub fn turn_off() -> Result<String, String> {
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    remove(&runner, &crate::scan::system_env).map_err(|e| e.to_string())?;
    if let Ok(program_data) = fusionpc_win::system::program_data_folder() {
        remove_protected_copy(&program_data);
    }
    Ok("Automatic care is off.".to_string())
}

/// Starts the task now.
pub fn start_now() -> Result<String, String> {
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    run_now(&runner, &crate::scan::system_env).map_err(|e| e.to_string())?;
    Ok("Started. The result appears in the cleaning history.".to_string())
}

/// Saves the two extras a page sets, keeping the rules and low-space limit set on the command
/// line.
pub fn save_extras(care: &CareSettings) -> Result<(), String> {
    let path = care_path().ok_or("Windows did not say where your AppData folder is")?;
    let mut saved = load_care(&path).map_err(|e| e.to_string())?;
    saved.optimize_drives = care.optimize_drives;
    saved.health_check = care.health_check;
    save_care(&path, &saved).map_err(|e| e.to_string())
}

/// One line for the Overview and the page: on with the next run, off, or still asking.
pub fn status_line(task: &Task) -> String {
    match task {
        Task::Asking => "Asking Task Scheduler\u{2026}".to_string(),
        Task::None => "Off. FusionPC cleans only when you ask.".to_string(),
        Task::Scheduled(status) => format!("On. Next run: {}", status.next_run),
        Task::Failed(_) => "Task Scheduler did not answer.".to_string(),
    }
}

/// What the last scheduled run's extras did, line by line.
pub fn summary_lines(summary: &CareSummary) -> Vec<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = i64::try_from(now.saturating_sub(summary.when) / 86_400).unwrap_or(0);
    let mut lines = vec![format!(
        "The last automatic run, {}:",
        crate::dates::ago(days)
    )];
    lines.extend(summary.optimized.iter().cloned());
    if summary.health_checked && summary.findings.is_empty() {
        lines.push("The health check found nothing to look at.".to_string());
    }
    lines.extend(summary.findings.iter().cloned());
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::arguments_allowed as program_allows;
    use crate::process::ProgramOutput;
    use crate::testutil::TempDir;
    use std::cell::RefCell;
    use std::path::PathBuf;

    const EXE: &str = r"C:\Program Files\FusionPC\fusionpc-cli.exe";

    #[test]
    fn a_task_with_the_highest_rights_runs_the_copy_in_program_data() {
        let running = Path::new(r"C:\Users\x\AppData\Local\Programs\FusionPC\fusionpc-cli.exe");
        let data = Path::new(r"C:\ProgramData");
        assert_eq!(
            task_program(true, running, Some(data)),
            Some(std::path::PathBuf::from(
                r"C:\ProgramData\FusionPC\bin\fusionpc-cli.exe"
            ))
        );
        assert_eq!(
            task_program(false, running, Some(data)),
            Some(running.to_path_buf())
        );
        assert_eq!(task_program(true, running, None), None);
        assert!(valid_program(
            r"C:\ProgramData\FusionPC\bin\fusionpc-cli.exe"
        ));
        assert!(fusionpc_win::security::is_valid_sddl(BIN_SDDL));
    }

    #[test]
    fn an_administrator_run_refuses_rules_that_are_not_fusionpcs_own() {
        let builtin = ["user-temp", "edge-cache"];
        assert!(check_elevated_rules(&[], &builtin).is_ok());
        assert!(check_elevated_rules(&["user-temp".into()], &builtin).is_ok());
        let refused = check_elevated_rules(&["user-temp".into(), "custom-1".into()], &builtin)
            .expect_err("a rule of one's own");
        assert!(refused.contains("custom-1"), "{refused}");
    }

    #[test]
    fn the_protected_copy_refuses_a_folder_that_is_a_link() {
        let temp = crate::testutil::TempDir::new();
        let source = temp.path().join("fusionpc-cli.exe");
        std::fs::write(&source, b"program").expect("source");
        let elsewhere = temp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("elsewhere");
        let base = temp.path().join("FusionPC");
        crate::testutil::make_junction(&base, &elsewhere);
        let target = base.join("bin").join("fusionpc-cli.exe");
        let error = install_protected_copy(&source, &target).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
        assert!(!elsewhere.join("bin").exists());
    }

    fn weekly() -> Schedule {
        Schedule {
            frequency: Frequency::Weekly(6),
            hour: 12,
            minute: 30,
            highest_rights: false,
        }
    }

    #[test]
    fn create_arguments_are_exact_for_each_frequency() {
        let args = create_args(Path::new(EXE), &weekly()).expect("valid");
        assert_eq!(
            args,
            [
                "/Create",
                "/TN",
                r"FusionPC\Care",
                "/SC",
                "WEEKLY",
                "/D",
                "SUN",
                "/ST",
                "12:30",
                "/TR",
                r#""C:\Program Files\FusionPC\fusionpc-cli.exe" care"#,
                "/F"
            ]
        );
        let daily = Schedule {
            frequency: Frequency::Daily,
            hour: 3,
            minute: 5,
            highest_rights: true,
        };
        let args = create_args(Path::new(EXE), &daily).expect("valid");
        assert_eq!(&args[3..5], ["/SC", "DAILY"]);
        assert_eq!(&args[args.len() - 2..], ["/RL", "HIGHEST"]);
        let monthly = Schedule {
            frequency: Frequency::Monthly(15),
            hour: 0,
            minute: 0,
            highest_rights: false,
        };
        let args = create_args(Path::new(EXE), &monthly).expect("valid");
        assert!(args.contains(&"MONTHLY".to_string()) && args.contains(&"15".to_string()));
        for a in [&weekly(), &daily, &monthly] {
            let args = create_args(Path::new(EXE), a).expect("valid");
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            assert!(arguments_allowed(&refs), "{refs:?}");
        }
    }

    #[test]
    fn invalid_schedules_and_program_paths_make_no_arguments() {
        for bad in [
            Schedule {
                hour: 24,
                ..weekly()
            },
            Schedule {
                minute: 60,
                ..weekly()
            },
            Schedule {
                frequency: Frequency::Weekly(7),
                ..weekly()
            },
            Schedule {
                frequency: Frequency::Monthly(0),
                ..weekly()
            },
            Schedule {
                frequency: Frequency::Monthly(29),
                ..weekly()
            },
        ] {
            assert!(create_args(Path::new(EXE), &bad).is_none(), "{bad:?}");
        }
        for path in [
            r"fusionpc-cli.exe",
            r"C:\x\notfusionpc-cli.exe\evil.exe",
            r"C:\x\..\fusionpc-cli.exe",
            r#"C:\x"y\fusionpc-cli.exe"#,
            r"C:\x&calc\fusionpc-cli.exe",
            r"\\server\share\fusionpc-cli.exe",
            r"C:\x\fusionpc-cli.exe /c calc",
            r"C:\tools\evil.exe",
        ] {
            assert!(create_args(Path::new(path), &weekly()).is_none(), "{path}");
        }
    }

    #[test]
    fn the_allowlist_rejects_everything_but_the_known_shapes() {
        let good_tr = r#""C:\FusionPC\fusionpc-cli.exe" care"#;
        assert!(arguments_allowed(&[
            "/Delete",
            "/TN",
            r"FusionPC\Care",
            "/F"
        ]));
        assert!(arguments_allowed(&["/Run", "/TN", r"FusionPC\Care"]));
        assert!(arguments_allowed(&[
            "/Query",
            "/TN",
            r"FusionPC\Care",
            "/FO",
            "CSV",
            "/V",
            "/NH"
        ]));
        for bad in [
            vec![
                "/Delete",
                "/TN",
                r"Microsoft\Windows\Defrag\ScheduledDefrag",
                "/F",
            ],
            vec!["/Delete", "/TN", "*", "/F"],
            vec!["/Run", "/TN", "Other"],
            vec!["/Change", "/TN", r"FusionPC\Care", "/DISABLE"],
            vec![
                "/Create",
                "/TN",
                r"FusionPC\Care",
                "/SC",
                "DAILY",
                "/ST",
                "25:00",
                "/TR",
                good_tr,
                "/F",
            ],
            vec![
                "/Create",
                "/TN",
                r"FusionPC\Care",
                "/SC",
                "DAILY",
                "/ST",
                "12:00",
                "/TR",
                r#""C:\x\evil.exe" care"#,
                "/F",
            ],
            vec![
                "/Create",
                "/TN",
                r"FusionPC\Care",
                "/SC",
                "DAILY",
                "/ST",
                "12:00",
                "/TR",
                good_tr,
                "/F",
                "/RU",
                "SYSTEM",
            ],
            vec![
                "/Create", "/TN", "Evil", "/SC", "DAILY", "/ST", "12:00", "/TR", good_tr, "/F",
            ],
            vec![
                "/Create",
                "/TN",
                r"FusionPC\Care",
                "/SC",
                "ONLOGON",
                "/TR",
                good_tr,
                "/F",
            ],
            vec![
                "/Create",
                "/TN",
                r"FusionPC\Care",
                "/SC",
                "MONTHLY",
                "/D",
                "31",
                "/ST",
                "12:00",
                "/TR",
                good_tr,
                "/F",
            ],
            vec![
                "/Create",
                "/TN",
                r"FusionPC\Care",
                "/SC",
                "WEEKLY",
                "/D",
                "SUNDAY",
                "/ST",
                "12:00",
                "/TR",
                good_tr,
                "/F",
            ],
        ] {
            assert!(!arguments_allowed(&bad), "{bad:?}");
        }
    }

    #[test]
    fn the_status_line_is_read_by_position_in_any_language() {
        let csv = "\"PC\",\"\\FusionPC\\Care\",\"18/10/2026 12:30:00\",\"Ready\",\"Interactive/Background\",\"11/10/2026 12:30:00\",\"0\",\"Me\",\"x, y\",\"N/A\"\n";
        let status = parse_status(csv).expect("parses");
        assert_eq!(status.next_run, "18/10/2026 12:30:00");
        assert_eq!(status.state, "Ready");
        assert_eq!(status.last_result, "0");
        assert!(parse_status("ERROR: The system cannot find the file").is_none());
    }

    struct Fake {
        calls: RefCell<Vec<String>>,
        code: i32,
        stdout: String,
    }

    impl CommandRunner for Fake {
        fn run(&self, p: &Path, args: &[String], _t: Duration) -> io::Result<ProgramOutput> {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            assert!(program_allows(&name, args), "{name} {args:?}");
            self.calls.borrow_mut().push(args.join(" "));
            Ok(ProgramOutput {
                code: Some(self.code),
                stdout: self.stdout.clone(),
                stderr: "denied".into(),
            })
        }
    }

    #[test]
    fn set_remove_run_and_status_go_through_the_allowlist() {
        let dir = TempDir::new();
        dir.write("windows/System32/schtasks.exe", 1);
        let root = dir.path().join("windows").to_string_lossy().into_owned();
        let env = move |n: &str| n.eq_ignore_ascii_case("SystemRoot").then(|| root.clone());
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
            code: 0,
            stdout: "\"PC\",\"\\FusionPC\\Care\",\"n\",\"Ready\",\"m\",\"l\",\"0\"".into(),
        };
        set(&fake, &env, &PathBuf::from(EXE), &weekly()).expect("creates");
        run_now(&fake, &env).expect("runs");
        assert!(status(&fake, &env).expect("status").is_some());
        remove(&fake, &env).expect("removes");
        assert_eq!(fake.calls.borrow().len(), 4);
        let bad = Fake {
            calls: RefCell::new(Vec::new()),
            code: 1,
            stdout: String::new(),
        };
        assert!(
            set(&bad, &env, &PathBuf::from(EXE), &weekly())
                .expect_err("denied")
                .to_string()
                .contains("denied")
        );
        assert!(
            status(&bad, &env).expect("none").is_none(),
            "no task is not an error"
        );
        assert!(set(&bad, &env, Path::new("bad"), &weekly()).is_err());
        assert_eq!(
            bad.calls.borrow().len(),
            2,
            "the invalid one never reached schtasks"
        );
    }

    mod hostile_care_settings {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(64))]

            #[test]
            fn any_content_is_read_or_refused(content in ".{0,200}") {
                let dir = TempDir::new();
                let file = dir.path().join("care.json");
                std::fs::write(&file, content).expect("write");
                let _ = load_care(&file);
            }
        }
    }

    #[test]
    fn the_free_space_condition_decides_whether_scheduled_care_runs() {
        let always = CareSettings::default();
        assert!(always.should_run(0.9) && always.should_run(0.0));
        let when_low = CareSettings {
            rules: Vec::new(),
            only_when_free_below: Some(15),
            ..CareSettings::default()
        };
        assert!(when_low.should_run(0.10));
        assert!(
            !when_low.should_run(0.15),
            "exactly at the limit is not below it"
        );
        assert!(!when_low.should_run(0.60));
        // An older care.json without the field still loads.
        let dir = TempDir::new();
        let file = dir.path().join("care.json");
        std::fs::write(&file, r#"{"rules":["a"]}"#).expect("write");
        assert_eq!(load_care(&file).expect("loads").only_when_free_below, None);
    }

    #[test]
    fn the_extras_are_done_only_when_switched_on_and_a_failing_drive_does_not_stop_the_rest() {
        let drives = vec!["C:\\".to_string(), "D:\\".to_string()];
        let optimize = |d: &str| {
            if d.starts_with('D') {
                Err("access denied".to_string())
            } else {
                Ok(())
            }
        };
        let health = || vec!["Drive C:\\ is almost full".to_string()];

        let off = run_extras(&CareSettings::default(), 5, &drives, &optimize, &health);
        assert_eq!(
            off,
            CareSummary {
                when: 5,
                ..CareSummary::default()
            }
        );

        let on = CareSettings {
            optimize_drives: true,
            health_check: true,
            ..CareSettings::default()
        };
        let done = run_extras(&on, 9, &drives, &optimize, &health);
        assert_eq!(
            done.optimized,
            ["C:\\ optimized", "D:\\ not optimized (access denied)"]
        );
        assert_eq!(done.findings, ["Drive C:\\ is almost full"]);
        assert!(done.health_checked);

        let only_health = CareSettings {
            health_check: true,
            ..CareSettings::default()
        };
        let quiet = run_extras(&only_health, 1, &drives, &optimize, &|| Vec::new());
        assert!(quiet.optimized.is_empty() && quiet.findings.is_empty() && quiet.health_checked);
    }

    #[test]
    fn the_summary_survives_a_save_and_older_care_files_without_the_new_switches_still_load() {
        let dir = crate::testutil::TempDir::new();
        let path = dir.path().join("FusionPC").join("care-last.json");
        assert_eq!(load_summary(&path), None);
        let summary = CareSummary {
            when: 42,
            optimized: vec!["C:\\ optimized".into()],
            findings: vec!["x".into()],
            health_checked: true,
        };
        save_summary(&path, &summary).expect("save");
        assert_eq!(load_summary(&path), Some(summary));
        std::fs::write(&path, "{ not json").expect("write");
        assert_eq!(
            load_summary(&path),
            None,
            "a damaged summary is simply not shown"
        );

        let care = dir.path().join("care.json");
        std::fs::write(&care, r#"{"rules":["a"],"only_when_free_below":10}"#).expect("write");
        let loaded = load_care(&care).expect("loads");
        assert_eq!(loaded.rules, ["a"]);
        assert!(!loaded.optimize_drives && !loaded.health_check);
    }

    #[test]
    fn the_last_run_is_told_line_by_line() {
        let summary = CareSummary {
            when: 0,
            optimized: vec![r"C:\ optimized".into()],
            findings: vec![],
            health_checked: true,
        };
        let lines = summary_lines(&summary);
        assert!(lines[0].starts_with("The last automatic run, "));
        assert_eq!(lines[1], r"C:\ optimized");
        assert_eq!(lines[2], "The health check found nothing to look at.");
    }

    #[test]
    fn the_choices_make_a_schedule_and_the_line_says_whether_it_is_on() {
        assert_eq!(
            schedule_from(1, 6, 1, 12, 0, false).map(|s| s.frequency),
            Some(Frequency::Weekly(6))
        );
        assert_eq!(
            schedule_from(2, 0, 29, 12, 0, false),
            None,
            "day 29 is not in every month"
        );
        assert_eq!(
            status_line(&Task::None),
            "Off. FusionPC cleans only when you ask."
        );
        assert!(status_line(&Task::Asking).starts_with("Asking"));
    }
}
