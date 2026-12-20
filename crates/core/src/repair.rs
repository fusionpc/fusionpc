//! Repairs for when "something is not working" (the idea comes from WinUtil's Fixes, MIT; the
//! commands are Microsoft's own documented ones, nothing is copied): repair Windows' files, reset
//! Windows Update, reset the network, set the clock right.
//!
//! Each repair is a fixed list of steps. Every program and argument list is on the allowlist in
//! [`crate::commands`], and the steps run only through [`crate::process`], so nothing else can be
//! run in a repair's name. Nothing is deleted: Windows Update's download and catalog folders are
//! renamed (kept beside the new ones), never removed. Every repair needs administrator rights.
//!
//! A repair can take most of an hour, so the app does not run it itself: it starts the command
//! line (`fusionpc-cli repair run`), which keeps going when the window is closed and writes how far it
//! is to a status file ([`Status`]) that the app, opened again, reads. The start and the end also
//! go to the audit log.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::commands::resolve_system_program;
use crate::process::CommandRunner;

/// Services a repair may stop and start, besides the cleaner's own list.
pub const REPAIR_SERVICES: &[&str] = &["wuauserv", "bits", "cryptsvc", "w32time"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Repair {
    /// DISM restores Windows' component store from Windows Update, then SFC checks every system
    /// file against it and puts back any that are damaged.
    SystemFiles,
    /// Stops the update services, renames their download and catalog folders so Windows builds
    /// new ones, and starts the services again.
    WindowsUpdate,
    /// Resets Winsock and the TCP/IP settings to how Windows ships them.
    Network,
    /// Starts the time service and asks it to set the clock from its time server now.
    Clock,
}

impl Repair {
    pub const ALL: [Repair; 4] = [
        Repair::SystemFiles,
        Repair::WindowsUpdate,
        Repair::Network,
        Repair::Clock,
    ];

    /// The name the command line uses.
    pub fn id(self) -> &'static str {
        match self {
            Repair::SystemFiles => "system-files",
            Repair::WindowsUpdate => "windows-update",
            Repair::Network => "network",
            Repair::Clock => "clock",
        }
    }

    pub fn from_id(id: &str) -> Option<Repair> {
        Repair::ALL.into_iter().find(|r| r.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Repair::SystemFiles => "Repair Windows files",
            Repair::WindowsUpdate => "Reset Windows Update",
            Repair::Network => "Reset the network",
            Repair::Clock => "Set the clock right",
        }
    }

    /// When to use it, in plain words.
    pub fn when(self) -> &'static str {
        match self {
            Repair::SystemFiles => {
                "Windows feels broken: settings or built-in apps do not open, odd errors, crashes."
            }
            Repair::WindowsUpdate => "Updates fail again and again, or get stuck downloading.",
            Repair::Network => {
                "The internet does not work on this PC, while other devices on the same network are fine."
            }
            Repair::Clock => {
                "The clock is wrong, or websites say the date or certificate is not valid."
            }
        }
    }

    /// What it does and what to expect.
    pub fn what(self) -> &'static str {
        match self {
            Repair::SystemFiles => {
                "Checks every Windows file and puts back damaged ones from Windows Update. Takes 10 to 40 minutes; keep the PC on."
            }
            Repair::WindowsUpdate => {
                "Stops the update services, sets the downloaded updates aside (renamed, not deleted) and starts again. A few minutes; updates download again."
            }
            Repair::Network => {
                "Puts the network settings back to how Windows ships them. Needs a restart; a VPN may need setting up again."
            }
            Repair::Clock => "Asks Windows' time server for the right time. A few seconds.",
        }
    }

    pub fn needs_restart(self) -> bool {
        matches!(self, Repair::Network)
    }
}

/// One step: a program on the allowlist, or a folder set aside.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Step {
    Run {
        program: &'static str,
        args: Vec<String>,
        /// A step that failing does not stop the repair (stopping a service that is not running).
        may_fail: bool,
        /// The exit code that means "done, but Windows needs a restart first" (DISM's 3010).
        /// The repair then stops there: what follows needs the restart, so it is left for the
        /// next run.
        #[serde(skip)]
        restart_code: Option<i32>,
        #[serde(skip)]
        timeout: Duration,
    },
    /// Rename `%SystemRoot%\<relative>` to `<name>.fusionpc-<seconds>`.
    SetAside { relative: &'static str },
}

fn run(program: &'static str, args: &[&str], may_fail: bool, minutes: u64) -> Step {
    Step::Run {
        program,
        args: args.iter().map(|a| (*a).to_string()).collect(),
        may_fail,
        restart_code: crate::commands::restart_code(program),
        timeout: Duration::from_secs(minutes * 60),
    }
}

/// The steps, in order.
pub fn steps(repair: Repair) -> Vec<Step> {
    match repair {
        // DISM first: SFC repairs files from the component store DISM has just repaired.
        Repair::SystemFiles => vec![
            run(
                "dism.exe",
                &["/Online", "/Cleanup-Image", "/RestoreHealth"],
                false,
                90,
            ),
            run("sfc.exe", &["/scannow"], false, 90),
        ],
        Repair::WindowsUpdate => {
            let mut list = Vec::new();
            for service in ["wuauserv", "bits", "cryptsvc"] {
                list.push(run("fusionpc", &["service", "stop", service], true, 2));
            }
            list.push(Step::SetAside {
                relative: "SoftwareDistribution",
            });
            list.push(Step::SetAside {
                relative: r"System32\catroot2",
            });
            for service in ["cryptsvc", "bits", "wuauserv"] {
                list.push(run("fusionpc", &["service", "start", service], true, 2));
            }
            list
        }
        Repair::Network => vec![
            run("netsh.exe", &["winsock", "reset"], false, 2),
            run("netsh.exe", &["int", "ip", "reset"], false, 2),
        ],
        Repair::Clock => vec![
            run("fusionpc", &["service", "start", "w32time"], true, 2),
            run("w32tm.exe", &["/resync"], false, 2),
        ],
    }
}

/// How far a running repair is.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    /// The step running now, from 1.
    pub step: usize,
    pub steps: usize,
    /// The step, as [`describe`] puts it.
    pub doing: String,
    /// What the step's program last said it had done, when it says (DISM and SFC do).
    pub percent: Option<f32>,
}

/// The last percentage in what a program printed: DISM draws `[====  62.3%  ]`, SFC writes
/// `Verification 45% complete.`
pub fn last_percent(text: &str) -> Option<f32> {
    let bytes = text.as_bytes();
    let mut found = None;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'%' {
            continue;
        }
        let start = text[..index]
            .rfind(|c: char| !(c.is_ascii_digit() || c == '.'))
            .map_or(0, |i| i + 1);
        if let Ok(value) = text[start..index].parse::<f32>()
            && (0.0..=100.0).contains(&value)
        {
            found = Some(value);
        }
    }
    found
}

/// How a step reads in a dry run or a log.
pub fn describe(step: &Step) -> String {
    match step {
        Step::Run { program, args, .. } => match args
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
        {
            ["service", verb, name] if *program == crate::builtin::PROGRAM => {
                format!("{verb} the {name} service")
            }
            _ => format!("{program} {}", args.join(" ")),
        },
        Step::SetAside { relative } => {
            format!(r"set aside %SystemRoot%\{relative} (renamed, not deleted)")
        }
    }
}

/// What a repair did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Outcome {
    /// Every step that ran finished as it should.
    pub ok: bool,
    /// It stopped at a step that needs a restart first, with steps left: it is not finished
    /// until it is run again after the restart.
    pub waiting: bool,
    /// One line per step that ran.
    pub lines: Vec<String>,
    pub restart_needed: bool,
}

/// The name a set-aside folder gets: its own name plus `.fusionpc-` and the time.
pub fn aside_name(path: &Path, now: SystemTime) -> PathBuf {
    let seconds = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    path.with_file_name(format!("{name}.fusionpc-{seconds}"))
}

/// Runs a repair. Refused without administrator rights (`elevated` false), since every step
/// needs them and a half-done Windows Update reset is worse than none. Stops at the first step
/// that fails, unless that step may fail.
pub fn run_repair(
    repair: Repair,
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    elevated: bool,
    now: SystemTime,
) -> io::Result<Outcome> {
    run_repair_with(repair, runner, env, elevated, now, &mut |_| {})
}

/// The same, telling `progress` which step is running and how far it says it is.
pub fn run_repair_with(
    repair: Repair,
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    elevated: bool,
    now: SystemTime,
    progress: &mut dyn FnMut(Progress),
) -> io::Result<Outcome> {
    if !elevated {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "repairs need administrator rights",
        ));
    }
    let root = env("SystemRoot").ok_or_else(|| io::Error::other("SystemRoot is not set"))?;
    let mut outcome = Outcome {
        ok: true,
        lines: Vec::new(),
        restart_needed: repair.needs_restart(),
        waiting: false,
    };
    let all = steps(repair);
    let count = all.len();
    for (index, step) in all.iter().enumerate() {
        let doing = describe(step);
        progress(Progress {
            step: index + 1,
            steps: count,
            doing: doing.clone(),
            percent: None,
        });
        match step {
            Step::Run {
                program,
                args,
                may_fail,
                restart_code,
                timeout,
            } => {
                let path = resolve_system_program(program, env)
                    .map_err(|e| io::Error::other(format!("cannot locate {program}: {e:?}")))?;
                let mut seen = String::new();
                let result = runner.run_watching(&path, args, *timeout, &mut |text| {
                    // Keep the tail only: a percentage is always near the end.
                    seen.push_str(text);
                    if seen.len() > 4096 {
                        let from = (seen.len() - 1024..seen.len())
                            .find(|i| seen.is_char_boundary(*i))
                            .unwrap_or(0);
                        seen = seen[from..].to_string();
                    }
                    if let Some(percent) = last_percent(&seen) {
                        progress(Progress {
                            step: index + 1,
                            steps: count,
                            doing: doing.clone(),
                            percent: Some(percent),
                        });
                    }
                });
                let fine = matches!(&result, Ok(output) if output.success());
                // "Already running" (1056) means the service is where the step wanted it.
                let already = matches!(&result, Ok(output) if output.code == Some(1056));
                let restart = restart_code.is_some()
                    && matches!(&result, Ok(output) if output.code == *restart_code);
                let detail = match &result {
                    Ok(_) if already => "done: it was already running".to_string(),
                    Ok(_) if restart => "done: Windows needs a restart to finish it".to_string(),
                    Ok(output) if fine => match output.last_line() {
                        // A bare label like "FLAGS :" says nothing to the person.
                        line if line.is_empty() || line.ends_with(':') => "done".to_string(),
                        line => format!("done: {line}"),
                    },
                    Ok(output) => format!("did not finish: {}", output.last_line()),
                    Err(error) => format!("did not run: {error}"),
                };
                outcome.lines.push(format!("{}: {detail}", describe(step)));
                if restart {
                    // What follows works on what this step repaired, which takes the restart.
                    outcome.restart_needed = true;
                    outcome.waiting = index + 1 < count;
                    for left in all.iter().skip(index + 1) {
                        outcome.lines.push(format!(
                            "{}: not run yet: restart the PC, then run this repair again",
                            describe(left)
                        ));
                    }
                    break;
                }
                if !fine && !already && !may_fail {
                    outcome.ok = false;
                    break;
                }
            }
            Step::SetAside { relative } => {
                let path = PathBuf::from(&root).join(relative);
                if !path.exists() {
                    outcome.lines.push(format!(
                        r"%SystemRoot%\{relative}: not there, nothing to set aside"
                    ));
                    continue;
                }
                let target = aside_name(&path, now);
                match std::fs::rename(&path, &target) {
                    Ok(()) => outcome.lines.push(format!(
                        r"%SystemRoot%\{relative}: set aside as {}",
                        target
                            .file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                    )),
                    Err(error) => {
                        outcome.lines.push(format!(
                            r"%SystemRoot%\{relative}: could not be set aside: {error}"
                        ));
                        outcome.ok = false;
                        // The services were stopped: start them again before giving up.
                        for service in ["cryptsvc", "bits", "wuauserv"] {
                            if let Ok(sc) = resolve_system_program(crate::builtin::PROGRAM, env) {
                                let args = vec![
                                    "service".to_string(),
                                    "start".to_string(),
                                    service.to_string(),
                                ];
                                _ = runner.run(&sc, &args, Duration::from_secs(120));
                            }
                        }
                        break;
                    }
                }
            }
        }
    }
    Ok(outcome)
}

/// What a repair started by FusionPC is doing, or did, kept in a file so the app can show it after
/// being closed and opened again. Only the latest repair is kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// The repair's id ([`Repair::id`]).
    pub repair: String,
    /// Seconds since 1970.
    pub started: u64,
    /// The process running it, to tell a repair still going from one stopped by a restart.
    pub pid: u32,
    pub step: usize,
    pub steps: usize,
    pub doing: String,
    #[serde(default)]
    pub percent: Option<f32>,
    /// When it ended; `None` while it runs.
    #[serde(default)]
    pub finished: Option<u64>,
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub restart_needed: bool,
    /// See [`Outcome::waiting`].
    #[serde(default)]
    pub waiting: bool,
    #[serde(default)]
    pub lines: Vec<String>,
}

/// `%ProgramData%\FusionPC\repair\status.json`, readable by every account.
pub fn status_path(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    Some(
        PathBuf::from(env("ProgramData")?)
            .join("FusionPC")
            .join("repair")
            .join("status.json"),
    )
}

/// The status in `path`, if there is a readable one.
pub fn read_status(path: &Path) -> Option<Status> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Writes the status whole (to a new file, then renamed over the old), so a reader never sees half.
pub fn write_status(path: &Path, status: &Status) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let text = serde_json::to_string_pretty(status).map_err(io::Error::other)?;
    let fresh = path.with_extension("json.new");
    std::fs::write(&fresh, text)?;
    std::fs::rename(fresh, path)
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Runs a repair as [`run_repair_with`] does, keeping the status file at `status` up to date (at
/// most about once a second while a percentage moves) and noting the start and the end in the
/// audit log.
pub fn run_tracked(
    repair: Repair,
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    elevated: bool,
    status: Option<&Path>,
) -> io::Result<Outcome> {
    let started = SystemTime::now();
    let mut current = Status {
        repair: repair.id().to_string(),
        started: seconds(started),
        pid: std::process::id(),
        step: 0,
        steps: steps(repair).len(),
        doing: String::new(),
        percent: None,
        finished: None,
        ok: None,
        restart_needed: repair.needs_restart(),
        waiting: false,
        lines: Vec::new(),
    };
    let save = |s: &Status| {
        if let Some(path) = status {
            let _ = write_status(path, s);
        }
    };
    save(&current);
    crate::audit::record(
        crate::audit::Kind::Program,
        "start repair",
        repair.title(),
        None,
        None,
        Ok(()),
    );
    let mut last_saved = std::time::Instant::now();
    let result = run_repair_with(repair, runner, env, elevated, started, &mut |p| {
        let moved =
            p.step != current.step || p.percent.map(f32::floor) != current.percent.map(f32::floor);
        current.step = p.step;
        current.doing = p.doing;
        current.percent = p.percent;
        if moved && (p.percent.is_none() || last_saved.elapsed() >= Duration::from_secs(1)) {
            save(&current);
            last_saved = std::time::Instant::now();
        }
    });
    current.finished = Some(seconds(SystemTime::now()));
    current.percent = None;
    let (ok, detail) = match &result {
        Ok(outcome) => {
            current.lines.clone_from(&outcome.lines);
            current.restart_needed = outcome.restart_needed;
            current.waiting = outcome.waiting;
            (outcome.ok, outcome.lines.join("; "))
        }
        Err(error) => {
            current.lines = vec![error.to_string()];
            (false, error.to_string())
        }
    };
    current.ok = Some(ok);
    save(&current);
    // Stopped for a restart is neither finished nor failed.
    let deed = if current.waiting {
        "pause repair"
    } else {
        "finish repair"
    };
    crate::audit::record(
        crate::audit::Kind::Program,
        deed,
        repair.title(),
        None,
        Some(detail.clone()),
        if ok { Ok(()) } else { Err(detail) },
    );
    result
}

/// Windows' own file repair, if one is running now from anywhere (FusionPC, a terminal, Windows
/// itself): "DISM" or "System File Checker".
pub fn windows_repairing() -> Option<&'static str> {
    let running = fusionpc_win::process_names().ok()?;
    let has = |name: &str| running.iter().any(|(_, n)| n.eq_ignore_ascii_case(name));
    if has("dism.exe") {
        Some("DISM")
    } else if has("sfc.exe") {
        Some("System File Checker")
    } else {
        None
    }
}

/// Whether the process that runs a repair is still there.
pub fn still_running(pid: u32) -> bool {
    fusionpc_win::process_names()
        .map(|list| {
            list.iter()
                .any(|(id, name)| *id == pid && name.eq_ignore_ascii_case("fusionpc-cli.exe"))
        })
        .unwrap_or(false)
}

/// Where each tool's own icon is kept, as its file in System32 and the icon's place in it. A
/// console (`.msc`) names its icon inside itself, and Windows shows a plain page for the file type,
/// so the icon is read from the file the console's icon comes from, picked by looking at them:
/// some consoles name an icon that is not theirs (Device Manager's is resource 201 in
/// `devmgr.dll`, Task Scheduler's the second in `miguiresource.dll`, and Event Viewer's points at
/// a folder that does not exist, so its program is used). A Control Panel item (`.cpl`) carries
/// its own icons.
/// The places in [`CLASSIC_TOOLS`] of the tools this Windows has: those whose file is in
/// `system32` (Windows Server, for one, has no Security and Maintenance).
pub fn tools_here(system32: &Path) -> Vec<usize> {
    CLASSIC_TOOLS
        .iter()
        .enumerate()
        .filter(|(_, (_, _, _, target))| system32.join(target).is_file())
        .map(|(index, _)| index)
        .collect()
}

pub fn tool_icon_source(target: &str) -> (&'static str, i32) {
    match target {
        "devmgmt.msc" => ("devmgr.dll", -201),
        "diskmgmt.msc" => ("dmdskres.dll", 0),
        "eventvwr.msc" => ("eventvwr.exe", 0),
        "services.msc" => ("filemgmt.dll", 0),
        "taskschd.msc" => ("miguiresource.dll", 1),
        "appwiz.cpl" => ("appwiz.cpl", 0),
        "sysdm.cpl" => ("sysdm.cpl", 0),
        "ncpa.cpl" => ("ncpa.cpl", 0),
        "control.exe" => ("control.exe", 0),
        "msinfo32.exe" => ("msinfo32.exe", 0),
        "compmgmt.msc" => ("mycomput.dll", 0),
        "mmsys.cpl" => ("mmsys.cpl", 0),
        "powercfg.cpl" => ("powercfg.cpl", 0),
        "firewall.cpl" => ("FirewallControlPanel.dll", 0),
        "timedate.cpl" => ("timedate.cpl", 0),
        "intl.cpl" => ("intl.cpl", 0),
        "main.cpl" => ("main.cpl", 0),
        "wscui.cpl" => ("wscui.cpl", 0),
        _ => ("", 0),
    }
}

/// What the page reads each time: the status file, whether its repair is still running, and
/// whether Windows is repairing files on its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub status: Option<Status>,
    pub alive: bool,
    pub windows_busy: Option<&'static str>,
}

/// Reads it. Quick: one small file and the process list.
pub fn read_reading() -> Reading {
    let status = status_path(&crate::scan::system_env).and_then(|p| read_status(&p));
    let alive = status
        .as_ref()
        .is_some_and(|s| s.finished.is_none() && still_running(s.pid));
    Reading {
        status,
        alive,
        windows_busy: windows_repairing(),
    }
}

/// Starts a repair in the command line, which goes on when the window closes.
pub fn start_repair(chosen: Repair) -> Result<(), String> {
    crate::process::start_own_command_line(&["repair", "run", chosen.id(), "--force"])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Takes in a reading: a repair still going shows as running, a finished one as the last result,
/// one that stopped halfway as cut off. Returns whether to read again in a second.
pub fn arrived(state: &mut Tracker, reading: Reading) -> bool {
    state.windows_busy = reading.windows_busy;
    state.cut_off = None;
    if let Some(asked) = state.started_at {
        if reading.status.as_ref().is_some_and(|s| s.started >= asked) {
            state.started_at = None;
        } else if now_secs().saturating_sub(asked) <= 15 {
            // Not written yet: keep showing it as running and read again.
            return true;
        } else {
            state.started_at = None;
            if let Some(chosen) = state.running.take() {
                state.last = Some((chosen, Err("the repair did not start".into())));
            }
            return false;
        }
    }
    let Some(status) = reading.status else {
        state.status = None;
        return state.running.is_some();
    };
    let chosen = Repair::from_id(&status.repair);
    match (status.finished, reading.alive) {
        (None, true) => {
            state.running = chosen;
        }
        (Some(_), _) => {
            state.running = None;
            if let Some(chosen) = chosen {
                state.last = Some((
                    chosen,
                    Ok(Outcome {
                        ok: status.ok == Some(true),
                        lines: status.lines.clone(),
                        restart_needed: status.restart_needed,
                        waiting: status.waiting,
                    }),
                ));
            }
        }
        (None, false) => {
            // Just started and not running yet, or gone without finishing: a few seconds' grace.
            let age = now_secs().saturating_sub(status.started);
            if age > 10 {
                state.running = None;
                state.cut_off = Some(status.clone());
            }
        }
    }
    let again = state.running.is_some();
    state.status = Some(status);
    again
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// "8:54" for a time in seconds since 1970, in this PC's time.
pub fn clock(time: u64) -> String {
    let text = crate::audit::time_text(time, fusionpc_win::utc_offset_seconds());
    text.rsplit(' ').next().unwrap_or(&text).to_string()
}

/// "at 8:54" for a time today, "on 2026-10-27 at 23:02" for an earlier day, in this PC's time.
pub fn when(time: u64) -> String {
    let text = crate::audit::time_text(time, fusionpc_win::utc_offset_seconds());
    match text.split_once(' ') {
        Some((day, clock)) if day != crate::system::today().to_string() => {
            format!("on {day} at {clock}")
        }
        Some((_, clock)) => format!("at {clock}"),
        None => format!("at {text}"),
    }
}

/// The line under a running repair: which step, how far, since when.
pub fn running_line(status: &Status) -> String {
    let mut line = format!("Step {} of {}", status.step.max(1), status.steps);
    if let Some(percent) = status.percent {
        line.push_str(&format!(", {percent:.0}%"));
    }
    line.push_str(&format!(", started at {}", clock(status.started)));
    line
}

/// The headline under a finished repair.
pub fn result_line(chosen: Repair, result: &Result<Outcome, String>) -> (String, bool) {
    match result {
        Ok(outcome) if outcome.ok && outcome.waiting => (
            format!(
                "{}: halfway. Restart the PC, then run it again to finish.",
                chosen.title()
            ),
            true,
        ),
        Ok(outcome) if outcome.ok && outcome.restart_needed => (
            format!("{}: done. Restart the PC to finish.", chosen.title()),
            true,
        ),
        Ok(outcome) if outcome.ok => (format!("{}: done.", chosen.title()), true),
        Ok(_) => (
            format!("{} did not finish. What happened:", chosen.title()),
            false,
        ),
        Err(why) => (format!("{} could not start: {why}", chosen.title()), false),
    }
}

/// The button's word for each repair.
pub fn verb(chosen: Repair) -> &'static str {
    match chosen {
        Repair::SystemFiles => "Repair",
        Repair::WindowsUpdate | Repair::Network => "Reset",
        Repair::Clock => "Set the clock",
    }
}

/// Windows' classic tools: icon, name, what it is for, and what the Run box would be given.
#[rustfmt::skip]
pub const CLASSIC_TOOLS: [(&str, &str, &str, &str); 18] = [
    ("\u{E80F}", "Control Panel", "The classic settings Windows Settings does not have yet.", "control.exe"),
    ("\u{E7F8}", "Device Manager", "Hardware and its drivers: update, roll back or switch off a device.", "devmgmt.msc"),
    ("\u{EDA2}", "Disk Management", "Drives and partitions: letters, sizes, new and removed volumes.", "diskmgmt.msc"),
    ("\u{E71D}", "Programs and Features", "The classic list of installed programs, and Windows features.", "appwiz.cpl"),
    ("\u{E7F4}", "System Properties", "Computer name, remote access, performance and System Protection.", "sysdm.cpl"),
    ("\u{E839}", "Network Connections", "Network adapters: switch one off and on, or change its settings.", "ncpa.cpl"),
    ("\u{E8A5}", "Event Viewer", "Windows' own logs: what went wrong, and when.", "eventvwr.msc"),
    ("\u{E912}", "Services", "Every Windows service and how it starts.", "services.msc"),
    ("\u{E787}", "Task Scheduler", "Everything Windows and programs run on a schedule.", "taskschd.msc"),
    ("\u{E946}", "System Information", "A full report of the hardware and Windows on this PC.", "msinfo32.exe"),
    ("\u{E7EF}", "Computer Management", "Disks, services, event logs, local users and shared folders in one window.", "compmgmt.msc"),
    ("\u{E767}", "Sound", "Playback and recording devices, their levels and the sounds Windows plays.", "mmsys.cpl"),
    ("\u{E7E8}", "Power Options", "Power plans and what the power button and closing the lid do.", "powercfg.cpl"),
    ("\u{EA18}", "Windows Defender Firewall", "Which programs may use the network, and the firewall's own settings.", "firewall.cpl"),
    ("\u{E823}", "Date and Time", "The clock, the time zone, extra clocks and the time server.", "timedate.cpl"),
    ("\u{E909}", "Region", "Date, time and number formats, and the language for older programs.", "intl.cpl"),
    ("\u{E962}", "Mouse", "Buttons, double-click speed, pointer speed and pointers.", "main.cpl"),
    ("\u{E8A1}", "Security and Maintenance", "Windows' messages about security and upkeep, and its recovery tools.", "wscui.cpl"),
];

/// The sentence with its first letter lowered, so it reads on after "When" ("the internet does
/// not work…"). One that starts with "Windows" keeps its capital.
pub fn lower_first(sentence: &str) -> String {
    let mut chars = sentence.chars();
    match chars.next() {
        Some(first) if !sentence.starts_with("Windows") => {
            first.to_lowercase().chain(chars).collect()
        }
        _ => sentence.to_string(),
    }
}

/// What the Repair page knows about the repairs: the one running, the last one's result, one
/// that stopped halfway, and Windows repairing files on its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracker {
    pub running: Option<Repair>,
    /// The last repair that ran and what it did.
    pub last: Option<(Repair, Result<Outcome, String>)>,
    /// The status file of the repair FusionPC started last, as read last.
    pub status: Option<Status>,
    /// A repair that stopped before it finished: the PC restarted, or it was ended.
    pub cut_off: Option<Status>,
    /// Windows' own file repair running from somewhere else ("DISM").
    pub windows_busy: Option<&'static str>,
    /// When FusionPC last started a repair: until that repair writes its status file, the file
    /// still holds the one before, which must not show as its result.
    pub started_at: Option<u64>,
}

impl Tracker {
    /// Starts `chosen` in the command line (see [`start_repair`]). Returns whether it started; if
    /// not, the reason is its result.
    pub fn begin(&mut self, chosen: Repair) -> bool {
        if self.running.is_some() {
            return false;
        }
        match start_repair(chosen) {
            Ok(()) => {
                self.running = Some(chosen);
                self.started_at = Some(now_secs());
                self.last = None;
                self.cut_off = None;
                true
            }
            Err(why) => {
                self.last = Some((chosen, Err(why)));
                false
            }
        }
    }

    /// Takes in a reading (see [`arrived`]). Returns whether to read again in a second.
    pub fn arrived(&mut self, reading: Reading) -> bool {
        arrived(self, reading)
    }
}

/// The question's words before `chosen` starts: its title and when to use it.
pub fn question_words(chosen: Repair) -> (String, String) {
    (
        format!("{}?", chosen.title()),
        format!("When {} {}", lower_first(chosen.when()), chosen.what()),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[cfg(windows)]
    #[test]
    fn every_windows_tool_here_opens_with_its_icon_and_each_is_named_once() {
        let system32 = std::path::PathBuf::from(std::env::var("SystemRoot").expect("SystemRoot"))
            .join("System32");
        let here = tools_here(&system32);
        // The ten every Windows has; the others depend on the edition.
        assert!(here.len() >= 10, "{here:?}");
        let mut names = std::collections::HashSet::new();
        for (index, (_, name, detail, target)) in CLASSIC_TOOLS.iter().enumerate() {
            assert!(names.insert(name), "{name} twice");
            assert!(!detail.is_empty() && detail.ends_with('.'), "{name}");
            if !here.contains(&index) {
                continue;
            }
            let (icon, at) = tool_icon_source(target);
            assert!(!icon.is_empty(), "{target} has no icon");
            let icon = system32.join(icon);
            assert!(
                fusionpc_win::icon::resource_icon(&icon, at).is_ok(),
                "{} has no icon at {at}",
                icon.display()
            );
        }
        // A folder without them lists none.
        let empty = crate::testutil::TempDir::new();
        assert!(tools_here(empty.path()).is_empty());
    }
    use crate::commands::arguments_allowed;
    use crate::process::ProgramOutput;
    use crate::testutil::TempDir;

    /// Records each call, checks it against the allowlist, and fails the programs it is told to.
    struct Fake {
        calls: RefCell<Vec<String>>,
        failing: Vec<&'static str>,
        /// Calls that end with a given exit code instead (DISM's 3010).
        exits: Vec<(&'static str, i32)>,
    }

    impl Fake {
        fn new(failing: &[&'static str]) -> Fake {
            Fake {
                calls: RefCell::new(Vec::new()),
                failing: failing.to_vec(),
                exits: Vec::new(),
            }
        }

        fn exiting(call: &'static str, code: i32) -> Fake {
            Fake {
                exits: vec![(call, code)],
                ..Fake::new(&[])
            }
        }
    }

    impl CommandRunner for Fake {
        fn run(&self, program: &Path, args: &[String], _t: Duration) -> io::Result<ProgramOutput> {
            let name = program
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            assert!(
                arguments_allowed(&name, args),
                "{name} {args:?} must pass the allowlist"
            );
            let call = format!("{name} {}", args.join(" "));
            let fails = self.failing.iter().any(|f| call.starts_with(f));
            let exit = self
                .exits
                .iter()
                .find(|(c, _)| call.starts_with(c))
                .map(|(_, code)| *code);
            self.calls.borrow_mut().push(call);
            Ok(ProgramOutput {
                code: Some(exit.unwrap_or(if fails { 1 } else { 0 })),
                stdout: String::new(),
                stderr: if fails {
                    "Access is denied.".into()
                } else {
                    String::new()
                },
            })
        }
    }

    fn windows() -> (TempDir, impl Fn(&str) -> Option<String>) {
        let dir = TempDir::new();
        for program in ["dism.exe", "sfc.exe", "netsh.exe", "w32tm.exe"] {
            dir.write(&format!("windows/System32/{program}"), 1);
        }
        dir.write("windows/SoftwareDistribution/Download/update.cab", 10);
        dir.write("windows/System32/catroot2/edb.log", 10);
        let root = dir.path().join("windows").to_string_lossy().into_owned();
        (dir, move |n: &str| {
            n.eq_ignore_ascii_case("SystemRoot").then(|| root.clone())
        })
    }

    #[test]
    fn every_step_of_every_repair_is_on_the_allowlist() {
        for repair in Repair::ALL {
            for step in steps(repair) {
                if let Step::Run { program, args, .. } = step {
                    assert!(arguments_allowed(program, &args), "{program} {args:?}");
                }
            }
            assert_eq!(Repair::from_id(repair.id()), Some(repair));
        }
    }

    #[test]
    fn nothing_runs_without_administrator_rights() {
        let (_dir, env) = windows();
        let fake = Fake::new(&[]);
        let error = run_repair(Repair::Clock, &fake, &env, false, UNIX_EPOCH).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(fake.calls.borrow().is_empty());
    }

    #[test]
    fn windows_update_folders_are_renamed_never_deleted_and_the_services_restarted() {
        let (dir, env) = windows();
        let fake = Fake::new(&[]);
        let now = UNIX_EPOCH + Duration::from_secs(1000);
        let outcome = run_repair(Repair::WindowsUpdate, &fake, &env, true, now).unwrap();
        assert!(outcome.ok, "{:?}", outcome.lines);
        let root = dir.path().join("windows");
        assert!(!root.join("SoftwareDistribution").exists());
        assert!(
            root.join("SoftwareDistribution.fusionpc-1000/Download/update.cab")
                .is_file()
        );
        assert!(
            root.join("System32/catroot2.fusionpc-1000/edb.log")
                .is_file()
        );
        assert_eq!(
            *fake.calls.borrow(),
            [
                "fusionpc service stop wuauserv",
                "fusionpc service stop bits",
                "fusionpc service stop cryptsvc",
                "fusionpc service start cryptsvc",
                "fusionpc service start bits",
                "fusionpc service start wuauserv",
            ]
        );
    }

    #[test]
    fn a_failing_step_stops_the_repair_but_a_service_that_was_not_running_does_not() {
        let (_dir, env) = windows();
        let fake = Fake::new(&["dism.exe"]);
        let outcome = run_repair(Repair::SystemFiles, &fake, &env, true, UNIX_EPOCH).unwrap();
        assert!(!outcome.ok);
        assert_eq!(
            fake.calls.borrow().len(),
            1,
            "SFC does not run after DISM failed"
        );
        assert!(outcome.lines[0].contains("did not finish: Access is denied."));

        let fake = Fake::new(&["fusionpc service start w32time"]);
        let outcome = run_repair(Repair::Clock, &fake, &env, true, UNIX_EPOCH).unwrap();
        assert!(outcome.ok, "the time service may already be running");
        assert_eq!(fake.calls.borrow().last().unwrap(), "w32tm.exe /resync");
    }

    #[test]
    fn only_the_network_reset_asks_for_a_restart() {
        let (_dir, env) = windows();
        let outcome = run_repair(Repair::Network, &Fake::new(&[]), &env, true, UNIX_EPOCH).unwrap();
        assert!(outcome.restart_needed);
        assert!(!Repair::Clock.needs_restart());
    }

    #[test]
    fn dism_asking_for_a_restart_is_done_and_leaves_sfc_for_the_next_run() {
        let (_dir, env) = windows();
        let fake = Fake::exiting("dism.exe", 3010);
        let outcome = run_repair(Repair::SystemFiles, &fake, &env, true, UNIX_EPOCH).unwrap();
        assert!(outcome.ok, "{:?}", outcome.lines);
        assert!(outcome.restart_needed);
        assert!(outcome.waiting, "not finished until it runs again");
        assert_eq!(
            result_line(Repair::SystemFiles, &Ok(outcome.clone())).0,
            "Repair Windows files: halfway. Restart the PC, then run it again to finish."
        );
        assert_eq!(fake.calls.borrow().len(), 1, "SFC waits for the restart");
        assert_eq!(
            outcome.lines,
            [
                "dism.exe /Online /Cleanup-Image /RestoreHealth: done: Windows needs a restart to finish it",
                "sfc.exe /scannow: not run yet: restart the PC, then run this repair again",
            ]
        );
    }

    #[test]
    fn the_restart_code_counts_only_for_the_step_that_has_one() {
        let (_dir, env) = windows();
        let outcome = run_repair(
            Repair::SystemFiles,
            &Fake::exiting("sfc.exe", 3010),
            &env,
            true,
            UNIX_EPOCH,
        )
        .unwrap();
        assert!(!outcome.ok);
        assert!(!outcome.restart_needed);
        let outcome = run_repair(
            Repair::Network,
            &Fake::exiting("netsh.exe winsock", 3010),
            &env,
            true,
            UNIX_EPOCH,
        )
        .unwrap();
        assert!(!outcome.ok, "{:?}", outcome.lines);
    }

    #[test]
    fn a_clean_system_files_repair_runs_dism_then_sfc_and_needs_no_restart() {
        let (_dir, env) = windows();
        let fake = Fake::new(&[]);
        let outcome = run_repair(Repair::SystemFiles, &fake, &env, true, UNIX_EPOCH).unwrap();
        assert!(outcome.ok);
        assert!(!outcome.restart_needed);
        assert!(!outcome.waiting);
        assert_eq!(
            *fake.calls.borrow(),
            [
                "dism.exe /Online /Cleanup-Image /RestoreHealth",
                "sfc.exe /scannow"
            ]
        );
    }

    #[test]
    fn a_tracked_repair_keeps_the_restart_dism_asked_for() {
        let (dir, env) = windows();
        let path = dir.path().join("status.json");
        run_tracked(
            Repair::SystemFiles,
            &Fake::exiting("dism.exe", 3010),
            &env,
            true,
            Some(&path),
        )
        .unwrap();
        let status = read_status(&path).unwrap();
        assert_eq!(status.ok, Some(true));
        assert!(status.restart_needed);
        assert!(status.waiting);
    }

    #[test]
    fn other_services_and_arguments_are_refused() {
        assert!(!arguments_allowed(
            "fusionpc",
            &["service".into(), "stop".into(), "WinDefend".into()]
        ));
        assert!(!arguments_allowed(
            "netsh.exe",
            &["advfirewall".into(), "reset".into()]
        ));
        assert!(!arguments_allowed("sfc.exe", &["/scanfile=x".into()]));
        assert!(!arguments_allowed("w32tm.exe", &["/config".into()]));
    }

    #[test]
    fn percentages_are_read_from_dism_and_sfc() {
        assert_eq!(
            last_percent("[==========  18.5%                ]"),
            Some(18.5)
        );
        assert_eq!(
            last_percent("[===== 10.0% ]\r[============ 62.3% ]"),
            Some(62.3)
        );
        assert_eq!(last_percent("Verification 45% complete."), Some(45.0));
        assert_eq!(last_percent("Beginning system scan."), None);
        assert_eq!(last_percent("odd 250% value"), None);
    }

    #[test]
    fn the_status_survives_a_write_and_a_read() {
        let dir = TempDir::new();
        let path = dir.path().join("repair").join("status.json");
        let status = Status {
            repair: "system-files".into(),
            started: 10,
            pid: 4,
            step: 1,
            steps: 2,
            doing: "dism".into(),
            percent: Some(62.3),
            finished: None,
            ok: None,
            restart_needed: false,
            waiting: false,
            lines: Vec::new(),
        };
        write_status(&path, &status).unwrap();
        assert_eq!(read_status(&path), Some(status));
        assert!(read_status(&dir.path().join("missing.json")).is_none());
    }

    #[test]
    fn a_tracked_repair_leaves_a_finished_status() {
        let dir = TempDir::new();
        let path = dir.path().join("status.json");
        let env = |name: &str| (name == "SystemRoot").then(|| r"C:\Windows".to_string());
        let outcome = run_tracked(Repair::Clock, &Fake::new(&[]), &env, true, Some(&path)).unwrap();
        assert!(outcome.ok);
        let status = read_status(&path).unwrap();
        assert_eq!(status.repair, "clock");
        assert_eq!((status.step, status.steps), (2, 2));
        assert_eq!(status.ok, Some(true));
        assert!(status.finished.is_some());
        assert_eq!(status.lines.len(), 2);
    }

    #[test]
    fn the_result_says_whether_to_restart_and_what_went_wrong() {
        let done = Ok(Outcome {
            ok: true,
            lines: vec![],
            restart_needed: true,
            waiting: false,
        });
        assert_eq!(
            result_line(Repair::Network, &done),
            (
                "Reset the network: done. Restart the PC to finish.".to_string(),
                true
            )
        );
        let failed = Ok(Outcome {
            ok: false,
            lines: vec!["sfc.exe /scannow: did not finish".into()],
            restart_needed: false,
            waiting: false,
        });
        assert_eq!(
            result_line(Repair::SystemFiles, &failed),
            (
                "Repair Windows files did not finish. What happened:".to_string(),
                false
            )
        );
        let refused: Result<Outcome, String> = Err("repairs need administrator rights".into());
        assert!(!result_line(Repair::Clock, &refused).1);
    }

    #[test]
    fn the_line_under_a_repair_reads_on_from_when() {
        assert_eq!(lower_first("The clock is wrong."), "the clock is wrong.");
        assert_eq!(
            lower_first("Windows feels broken."),
            "Windows feels broken."
        );
        assert_eq!(lower_first(""), "");
    }

    fn page_status(finished: Option<u64>, started: u64) -> Status {
        Status {
            repair: "system-files".into(),
            started,
            pid: 1,
            step: 1,
            steps: 2,
            doing: "dism".into(),
            percent: Some(62.0),
            finished,
            ok: finished.map(|_| true),
            restart_needed: false,
            waiting: false,
            lines: vec!["done".into()],
        }
    }

    #[test]
    fn a_new_repair_never_shows_the_one_before_as_its_result() {
        let mut state = Tracker {
            running: Some(Repair::Clock),
            started_at: Some(now_secs()),
            ..Tracker::default()
        };
        // The status file still holds yesterday's file repair.
        let before = Reading {
            status: Some(page_status(Some(now_secs() - 86_400), now_secs() - 86_500)),
            alive: false,
            windows_busy: None,
        };
        assert!(arrived(&mut state, before));
        assert_eq!(state.running, Some(Repair::Clock));
        assert_eq!(state.last, None);
        // Then the clock's own status arrives.
        let mut clock = page_status(Some(now_secs()), now_secs());
        clock.repair = "clock".into();
        let done = Reading {
            status: Some(clock),
            alive: false,
            windows_busy: None,
        };
        assert!(!arrived(&mut state, done));
        assert!(matches!(&state.last, Some((Repair::Clock, Ok(o))) if o.ok));
    }

    #[test]
    fn a_reading_shows_running_finished_or_cut_off() {
        let mut state = Tracker::default();
        let running = Reading {
            status: Some(page_status(None, now_secs())),
            alive: true,
            windows_busy: None,
        };
        assert!(arrived(&mut state, running));
        assert_eq!(state.running, Some(Repair::SystemFiles));

        let done = Reading {
            status: Some(page_status(Some(now_secs()), now_secs())),
            alive: false,
            windows_busy: None,
        };
        assert!(!arrived(&mut state, done));
        assert_eq!(state.running, None);
        assert!(matches!(&state.last, Some((Repair::SystemFiles, Ok(o))) if o.ok));

        let mut state = Tracker::default();
        let gone = Reading {
            status: Some(page_status(None, 100)),
            alive: false,
            windows_busy: Some("DISM"),
        };
        assert!(!arrived(&mut state, gone));
        assert!(state.cut_off.is_some());
        assert_eq!(state.windows_busy, Some("DISM"));
    }
}
