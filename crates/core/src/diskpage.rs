//! The Disk page's state and words (`crate::optimize` and `crate::hardware` do the work): each
//! physical disk with its drives, the analyze, check or optimize running in the command line
//! followed through its status file, a wipe of free space run in the app, and what each did.

use std::time::Duration;

use crate::dates::{Date, ago};
use crate::describe::{Span, human, span};
use crate::hardware::{Media, PhysicalDisk};
use crate::optimize::{self, Action, Drive, Ending, OptimizeReport, RunStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Optimize,
    Check,
    Wipe,
}

#[derive(Clone, Debug, Default)]
pub struct DiskState {
    pub drives: Vec<Drive>,
    /// When each drive was last optimized, like `C:`; `None` until Windows' log is read.
    pub history: Option<Vec<(String, Date)>>,
    /// Whether Windows' own weekly optimization is on; `None` when Task Scheduler did not say.
    pub weekly: Option<bool>,
    /// The physical disks; `None` until read, empty when Windows did not say.
    pub disks: Option<Vec<PhysicalDisk>>,
    /// The wipe running in the app (analyze and optimize run in the command line: `run`).
    pub running: Option<(String, Task)>,
    /// What the last task did: a headline, whether it went well, and Windows' own last lines.
    pub last: Option<(String, bool, Vec<String>)>,
    /// The drive it was on, like `C:`, so it shows under that drive; `None` shows it on its own.
    pub last_drive: Option<String>,
    /// Whether the last result's lines are open.
    pub details: bool,
    /// The status file of the analyze or optimize FusionPC started last, as read last.
    pub run: Option<RunStatus>,
    /// Whether that run's command line is still going.
    pub run_alive: bool,
    /// When this window started a run (seconds since 1970), until its status file shows it.
    pub starting: Option<u64>,
    /// The drive it was started on.
    pub start_root: Option<String>,
    /// A run of Windows' optimizer that FusionPC did not start (its weekly run, a terminal).
    pub elsewhere: bool,
    /// Stop was pressed and has not answered yet.
    pub stopping: bool,
    /// What went wrong with the last Stop.
    pub stop_note: Option<String>,
    /// The drive letters when the drives were last read, to notice one plugged in or taken out.
    pub letters: Vec<String>,
    /// Whether the page is checking for that every few seconds.
    pub watching: bool,
    /// The drive whose "Yes, wipe it" is showing, and whether the system drive's extra box is
    /// selected.
    pub wipe_asking: Option<String>,
    pub system_ok: bool,
}

/// Reads the drives, the disks they are on and when Windows last optimized each, all straight
/// from Windows (its drivers and event log): milliseconds, and no rights needed.
pub fn refresh_drives(state: &mut DiskState) {
    state.drives = optimize::drives_with_removable();
    state.letters = state.drives.iter().map(|d| d.root.clone()).collect();
    state.disks = Some(crate::hardware::disks_of(&state.letters));
    state.history = Some(optimize::last_optimized().unwrap_or_default());
    state.weekly = optimize::weekly_optimization_on();
}

/// Whether a drive was plugged in or taken out since the drives were last read. Quick.
pub fn drives_changed(state: &DiskState) -> bool {
    optimize::drive_letters() != state.letters
}

/// Removes what a wipe ended by force left on the drives, as it would keep them full. Only while
/// no wipe runs here.
pub fn remove_wipe_leftovers(state: &DiskState) {
    if state.running.is_none() {
        for drive in &state.drives {
            crate::wipe::remove_leftover(&drive.root);
        }
    }
}

/// Wipes a drive's free space: hours, so it runs in the background.
pub fn run(root: &str, task: Task) -> Result<String, String> {
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    let output = match task {
        Task::Optimize => {
            optimize::run_defrag(&runner, &crate::scan::system_env, root, Action::Optimize)
        }
        Task::Check => return Err("a check runs in the command line".into()),
        Task::Wipe => optimize::wipe_free_space(&runner, &crate::scan::system_env, root),
    }
    .map_err(|e| e.to_string())?;
    if output.success() {
        Ok(output.stdout)
    } else {
        Err(output.last_line().to_string())
    }
}

/// Starts an analyze or optimize in the command line, which goes on when the window closes.
pub fn start(root: &str, task: Task) -> Result<(), String> {
    let id = match task {
        Task::Optimize => "optimize",
        Task::Check => "check",
        Task::Wipe => return Err("a wipe runs in the app".into()),
    };
    crate::process::start_own_command_line(&["disk", id, root])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Stops every run of Windows' optimizer through the command line, which waits up to 20 seconds
/// for a clean stop. `Ok` with what it said, or why it could not.
pub fn stop() -> Result<String, String> {
    let output = crate::process::run_own_command_line(&["disk", "stop"], Duration::from_secs(60))
        .map_err(|e| e.to_string())?;
    let said = |text: &str| text.trim().to_string();
    if output.success() {
        Ok(said(&output.stdout))
    } else {
        Err(match said(&output.stderr) {
            reason if reason.is_empty() => said(&output.stdout),
            reason => reason,
        })
    }
}

/// What the page reads each time: the status file, whether its run is still going, and whether
/// Windows' optimizer is running at all.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub run: Option<RunStatus>,
    pub alive: bool,
    pub optimizer_running: bool,
}

/// Reads it. Quick: one small file and the process list.
pub fn read() -> Reading {
    let run = optimize::read_latest_status(&crate::scan::system_env);
    let alive = run
        .as_ref()
        .is_some_and(|r| r.finished.is_none() && optimize::still_running(r.pid));
    Reading {
        run,
        alive,
        optimizer_running: !optimize::optimizer_runs().is_empty(),
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The run FusionPC started, while it is going.
pub fn running_run(state: &DiskState) -> Option<&RunStatus> {
    state
        .run
        .as_ref()
        .filter(|r| state.run_alive && r.finished.is_none())
}

/// Whether anything is going that Optimize and Analyze must wait for.
pub fn busy(state: &DiskState) -> bool {
    state.running.is_some()
        || state.starting.is_some()
        || running_run(state).is_some()
        || state.elsewhere
        || state.stopping
}

/// What [`arrived`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrived {
    /// Read again in a second.
    pub again: bool,
    /// A run just ended, so the drives and Windows' log are worth reading again.
    pub ended: bool,
}

/// Takes in a reading: a run still going shows as running, one that just ended as the last
/// result, one that stopped halfway (the PC restarted) as cut off.
pub fn arrived(state: &mut DiskState, reading: Reading) -> Arrived {
    let was_running = running_run(state).is_some() || state.starting.is_some();
    let fresh = |r: &RunStatus| state.starting.is_none_or(|t| r.started + 2 >= t);
    match &reading.run {
        Some(run) if fresh(run) => state.starting = None,
        // Started but its status file not written yet: a few seconds' grace.
        _ => {
            if state.starting.is_some_and(|t| now().saturating_sub(t) > 15) {
                state.starting = None;
                state.last = Some((
                    "The run did not start. Try again.".into(),
                    false,
                    Vec::new(),
                ));
                state.last_drive = state.start_root.clone();
            }
        }
    }
    if state.starting.is_none() {
        state.run_alive = reading.alive;
        state.run = reading.run;
    }
    let ours = running_run(state).is_some();
    state.elsewhere = reading.optimizer_running && !ours && state.starting.is_none();
    let mut ended = false;
    if let Some(run) = &state.run
        && !ours
        && state.starting.is_none()
    {
        let cut_off = run.finished.is_none() && now().saturating_sub(run.started) > 10;
        if (was_running || state.last.is_none()) && (run.finished.is_some() || cut_off) {
            state.last = Some(run_outcome(run));
            state.last_drive = Some(run.drive.clone());
            state.details = false;
            ended = was_running;
        }
    }
    Arrived {
        again: busy(state),
        ended,
    }
}

pub fn action_words(run: &RunStatus) -> (&'static str, &'static str) {
    match Action::from_id(&run.action) {
        Some(Action::Analyze) => ("Analyzing", "analyzed"),
        Some(Action::Check) => ("Checking", "checked"),
        _ => ("Optimizing", "optimized"),
    }
}

/// The result card of a run from its status file.
pub fn run_outcome(run: &RunStatus) -> (String, bool, Vec<String>) {
    // It shows under its drive, so the drive is not named again.
    let (doing, done) = action_words(run);
    let when = run
        .finished
        .map(|t| format!(" {}", crate::repair::when(t)))
        .unwrap_or_default();
    let lines = run.lines.clone();
    match run.ending {
        Some(Ending::Done) if Action::from_id(&run.action) == Some(Action::Check) => {
            (format!("No problems found{when}"), true, lines)
        }
        Some(Ending::Done) => match run.report.as_ref().and_then(report_words) {
            Some((did, what)) => (format!("{did}{when} \u{b7} {what}"), true, lines),
            None => (format!("{}{when}", capitalized(done)), true, lines),
        },
        Some(Ending::Stopped) => (format!("{doing} was stopped{when}"), true, lines),
        Some(Ending::Failed) => (format!("{doing} did not finish{when}"), false, lines),
        Some(Ending::Problems) => (format!("Windows found problems{when}"), false, lines),
        None => (
            format!("{doing} stopped halfway: the PC restarted or it was ended"),
            false,
            Vec::new(),
        ),
    }
}

/// What an optimize did, in words: "Trimmed" and how much free space the SSD was told about, or
/// "Defragmented" and how fragmented the drive was before and after.
pub fn report_words(report: &OptimizeReport) -> Option<(&'static str, String)> {
    let operation = report.operation.as_deref()?;
    if operation.contains("trim") {
        let what = match &report.trimmed {
            Some(size) => format!("the SSD was told {size} of free space is free to erase"),
            None => "the SSD was told which space is free".to_string(),
        };
        return Some(("Trimmed", what));
    }
    if operation.contains("defrag") {
        let what = match (report.fragmented_before, report.fragmented_after) {
            (Some(before), Some(after)) => format!("{before}% fragmented before, {after}% after"),
            (None, Some(after)) => format!("{after}% fragmented now"),
            _ => return Some(("Defragmented", "files put back in one piece".to_string())),
        };
        return Some(("Defragmented", what));
    }
    None
}

/// What a running run shows, the same for every action: a title ("Checking D:\ for errors") and
/// a line with the step in plain words, how long so far and when it started. No percentage:
/// the optimizer works in passes that each count from 0% again, and chkdsk's total falls back
/// and ends short of 100%, so neither says how much is left.
pub fn run_phase(run: &RunStatus, now: u64) -> (String, String) {
    let drive = format!("{}\\", run.drive);
    let action = Action::from_id(&run.action);
    let title = match action {
        Some(Action::Analyze) => format!("Analyzing {drive}"),
        Some(Action::Check) => format!("Checking {drive} for errors"),
        _ => format!("Optimizing {drive}"),
    };
    let step = run
        .stage
        .as_deref()
        .and_then(optimize::step_words)
        .unwrap_or(match action {
            Some(Action::Analyze) => "Looking at how the drive is laid out",
            Some(Action::Check) => "Checking the drive",
            _ => "Working on the drive",
        });
    let line = format!(
        "{step} \u{b7} {} so far \u{b7} started at {}",
        elapsed_words(now.saturating_sub(run.started)),
        crate::repair::clock(run.started)
    );
    (title, line)
}

/// How long something has been going, to the second: "45 s", "2 min 05 s", "1 h 12 min".
pub fn elapsed_words(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min {:02} s", seconds / 60, seconds % 60),
        _ => format!("{} h {:02} min", seconds / 3600, seconds % 3600 / 60),
    }
}

pub fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The headline and the last few lines Windows printed, for the result card.
pub fn outcome(
    root: &str,
    task: Task,
    result: &Result<String, String>,
) -> (String, bool, Vec<String>) {
    let what = match task {
        Task::Optimize => "Optimizing",
        Task::Check => "Checking",
        Task::Wipe => "Wiping the free space of",
    };
    match result {
        Ok(output) => {
            let headline = match task {
                Task::Optimize => format!("{root} optimized."),
                Task::Check => format!("{root} checked."),
                Task::Wipe => format!("The free space of {root} was wiped."),
            };
            (headline, true, last_lines(output, 6))
        }
        Err(why) if why.contains(crate::wipe::STOPPED) => (
            format!("Stopped. The free space of {root} was only partly wiped."),
            false,
            vec!["Its temporary file was removed, so the space is free again.".to_string()],
        ),
        Err(why) => (
            format!("{what} {root} did not finish."),
            false,
            if why.trim().is_empty() {
                Vec::new()
            } else {
                vec![why.trim().to_string()]
            },
        ),
    }
}

/// The last `n` lines with something on them.
pub fn last_lines(output: &str, n: usize) -> Vec<String> {
    let lines: Vec<String> = output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

pub fn letter(root: &str) -> String {
    root.trim_end_matches(['\\', '/']).to_uppercase()
}

pub fn is_system(root: &str) -> bool {
    let system = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".to_string())
        .to_uppercase();
    letter(root) == system
}

pub fn media_word(media: Option<Media>) -> Option<&'static str> {
    match media {
        Some(Media::Ssd) => Some("SSD"),
        Some(Media::Hdd) => Some("Hard disk"),
        _ => None,
    }
}

/// A rough length of time in words.
pub fn duration_words(time: Duration) -> String {
    match span(time) {
        Span::UnderAMinute => "under a minute".into(),
        Span::Minutes(m) => format!("about {m} minutes"),
        Span::Hours(1) => "about 1 hour".into(),
        Span::Hours(h) => format!("about {h} hours"),
    }
}

/// The line under a physical disk: kind, size, wear and temperature when it reports them.
pub fn disk_line(disk: &PhysicalDisk) -> String {
    let mut line = format!(
        "{} \u{b7} {}",
        media_word(Some(disk.media)).unwrap_or("Type unknown"),
        human(disk.size)
    );
    if let Some(wear) = disk.wear {
        line.push_str(&format!(" \u{b7} {wear}% of its life used"));
    }
    if let Some(degrees) = disk.temperature {
        line.push_str(&format!(" \u{b7} {degrees}\u{b0}C"));
    }
    line
}

/// A physical disk and the drives on it, as one card shows them. `disk` is `None` for a drive
/// Windows did not place on a disk, or before the disks are read.
pub struct Group<'a> {
    pub disk: Option<&'a PhysicalDisk>,
    pub drives: Vec<&'a Drive>,
}

pub fn on_disk(disk: &PhysicalDisk, root: &str) -> bool {
    let me = letter(root);
    disk.letters
        .iter()
        .any(|l| me.trim_end_matches(':').eq_ignore_ascii_case(l))
}

/// The disks in Windows' order, each with its drives, then any drive on no known disk.
pub fn groups<'a>(drives: &'a [Drive], disks: Option<&'a [PhysicalDisk]>) -> Vec<Group<'a>> {
    let mut groups: Vec<Group> = disks
        .unwrap_or_default()
        .iter()
        .map(|disk| Group {
            disk: Some(disk),
            drives: drives.iter().filter(|d| on_disk(disk, &d.root)).collect(),
        })
        .collect();
    for drive in drives {
        if !groups
            .iter()
            .any(|g| g.drives.iter().any(|d| d.root == drive.root))
        {
            groups.push(Group {
                disk: None,
                drives: vec![drive],
            });
        }
    }
    groups
}

pub fn admin_words(task: Task) -> &'static str {
    match task {
        Task::Optimize => "Optimizing a drive",
        Task::Check => "Checking a drive for errors",
        Task::Wipe => "Wiping free space",
    }
}

/// What a drive holds, beside its letter: "Windows · NTFS".
pub fn drive_kind(drive: &Drive) -> String {
    let mut parts: Vec<String> = Vec::new();
    if is_system(&drive.root) {
        parts.push("Windows".into());
    }
    if let Some(fs) = &drive.file_system {
        parts.push(fs.clone());
    }
    parts.join(" \u{b7} ")
}

/// The result of the last run on this drive, with its details when opened; otherwise when
/// Windows last optimized it.
/// How long an internal drive may go without optimizing before the page calls it due: Windows'
/// weekly run, missed for a few weeks.
pub const DUE_AFTER_DAYS: i64 = 30;

/// A drive's state before anything is run: whether it is fine, and in words. From the days since
/// Windows last optimized it (`None`: no record) and whether Windows' weekly run is on.
pub fn optimize_status(days: Option<i64>, weekly: Option<bool>) -> (bool, String) {
    let fine = days.is_some_and(|d| d <= DUE_AFTER_DAYS);
    let state = match days {
        Some(d) if fine => format!("OK: optimized {}", ago(d)),
        Some(d) => format!("Due: last optimized {}", ago(d)),
        None => "Due: no record of it being optimized".to_string(),
    };
    let schedule = match weekly {
        Some(true) if fine => " \u{b7} Windows does it every week, nothing to do",
        Some(true) => " \u{b7} Windows' weekly run should do it soon",
        Some(false) => " \u{b7} Windows' weekly optimization is off",
        None => "",
    };
    (fine, format!("{state}{schedule}"))
}

/// The question before a drive's free space is wiped: what it does, how long it may take, a
/// warning on an SSD, and on the drive Windows runs from, the words of a box to select first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WipeAsk {
    pub title: String,
    pub lines: Vec<String>,
    pub warning: Option<String>,
    pub check: Option<String>,
}

/// [`WipeAsk`] for the drive asked about (`DiskState::wipe_asking`).
pub fn wipe_ask(state: &DiskState) -> Option<WipeAsk> {
    let root = state.wipe_asking.as_deref()?;
    let all = groups(&state.drives, state.disks.as_deref());
    let (drive, media) = all.iter().find_map(|group| {
        group
            .drives
            .iter()
            .find(|d| d.root == root)
            .map(|d| (*d, group.disk.map(|disk| disk.media)))
    })?;
    let mut lines = vec![
        "Overwrites the empty space so files you deleted cannot be recovered, for example before selling the PC. Your files are not touched.".to_string(),
    ];
    if let Some(usage) = drive.usage {
        lines.push(format!(
            "Takes {} for its {} of free space (a guess).",
            duration_words(optimize::wipe_estimate(usage.free, media)),
            human(usage.free)
        ));
    }
    Some(WipeAsk {
        title: format!("Wipe the free space of {root}?"),
        lines,
        warning: (media == Some(Media::Ssd))
            .then(|| "An SSD: wiping cannot be guaranteed on it and only wears it.".to_string()),
        check: is_system(root).then(|| {
            "This is the drive Windows runs from. I understand the PC will be slow for hours."
                .to_string()
        }),
    })
}

/// What each of a drive's buttons does, for the list under the cards.
pub const LEGEND: [(&str, &str); 3] = [
    (
        "Optimize",
        "What Windows does on its own every week, now: on an SSD it trims (tells the SSD which space is free, seconds), on a hard disk, or an SSD it cannot trim such as a virtual one, it defragments (minutes, or hours on a large one). It looks at the drive first and does only what is needed. Safe any time.",
    ),
    (
        "Check for errors",
        "Looks for file system errors and fixes nothing. The drive stays usable, except a USB stick checked as administrator, which is locked until it ends.",
    ),
    (
        "Wipe free space",
        "Overwrites the empty space so deleted files cannot be recovered. Your files are not touched. Hours, and asks first.",
    ),
];

#[cfg(test)]
mod tests {
    use crate::optimize::DiskUsageInfo;

    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;

    fn disk(media: Media, letters: &[&str]) -> PhysicalDisk {
        PhysicalDisk {
            name: "Disk".into(),
            media,
            health: "Healthy".into(),
            size: 512 * GB,
            wear: Some(3),
            temperature: Some(38),
            letters: letters.iter().map(|l| (*l).to_string()).collect(),
        }
    }

    fn a_drive(root: &str, removable: bool, file_system: &str) -> Drive {
        Drive {
            root: root.into(),
            usage: Some(DiskUsageInfo {
                total: 100 * GB,
                free: 40 * GB,
            }),
            removable,
            file_system: Some(file_system.into()),
        }
    }

    #[test]
    fn drives_are_grouped_under_their_disk() {
        let drives = [
            a_drive(r"C:\", false, "NTFS"),
            a_drive(r"E:\", false, "NTFS"),
            a_drive(r"D:\", true, "exFAT"),
            a_drive(r"F:\", false, "NTFS"),
        ];
        let disks = [disk(Media::Ssd, &["C", "E"]), disk(Media::Hdd, &[])];
        let roots = |g: &Group| g.drives.iter().map(|d| d.root.clone()).collect::<Vec<_>>();
        let found = groups(&drives, Some(&disks));
        assert_eq!(found.len(), 4);
        assert_eq!(roots(&found[0]), [r"C:\", r"E:\"]);
        // A disk with no lettered drive still shows, for its health.
        assert!(found[1].drives.is_empty() && found[1].disk.is_some());
        // Drives on no known disk get a card each.
        assert_eq!(roots(&found[2]), [r"D:\"]);
        assert!(found[2].disk.is_none() && found[3].disk.is_none());
        // Before the disks are read, every drive has its own card.
        assert_eq!(groups(&drives, None).len(), 4);
    }

    #[test]
    fn a_disk_line_shows_what_it_reports() {
        assert_eq!(
            disk_line(&disk(Media::Hdd, &[])),
            "Hard disk \u{b7} 512.0 GB \u{b7} 3% of its life used \u{b7} 38\u{b0}C"
        );
    }

    #[test]
    fn a_stopped_wipe_is_not_called_a_failure_and_says_the_space_is_free() {
        let stopped = Err(crate::wipe::STOPPED.to_string());
        let (headline, fine, lines) = outcome(r"D:\", Task::Wipe, &stopped);
        assert_eq!(
            headline,
            r"Stopped. The free space of D:\ was only partly wiped."
        );
        assert!(!fine);
        assert!(lines[0].contains("the space is free again"));
    }

    #[test]
    fn the_result_keeps_the_last_lines_and_says_what_failed() {
        let ok: Result<String, String> = Ok("a\n\n b \nc\nd\ne\nf\ng\n".into());
        let (headline, fine, lines) = outcome(r"C:\", Task::Optimize, &ok);
        assert_eq!((headline.as_str(), fine), (r"C:\ optimized.", true));
        assert_eq!(lines, ["b", "c", "d", "e", "f", "g"]);
        let failed: Result<String, String> = Err("Access is denied.".into());
        let (headline, fine, lines) = outcome(r"D:\", Task::Wipe, &failed);
        assert_eq!(
            (headline.as_str(), fine),
            (r"Wiping the free space of D:\ did not finish.", false)
        );
        assert_eq!(lines, ["Access is denied."]);
    }

    fn a_run(started: u64, finished: Option<u64>, ending: Option<Ending>) -> RunStatus {
        RunStatus {
            drive: "C:".into(),
            action: "optimize".into(),
            started,
            pid: 7,
            percent: Some(42.0),
            stage: Some("Analysis".into()),
            finished,
            ending,
            lines: vec!["Stopped before the end.".into()],
            report: None,
        }
    }

    fn reading(run: Option<RunStatus>, alive: bool, optimizer_running: bool) -> Reading {
        Reading {
            run,
            alive,
            optimizer_running,
        }
    }

    #[test]
    fn a_run_is_followed_from_start_to_its_result() {
        let t = now();
        let mut state = DiskState {
            starting: Some(t),
            ..DiskState::default()
        };
        // The old run's file is still there: keep waiting for the new one.
        let old = a_run(t - 3600, Some(t - 3000), Some(Ending::Done));
        let seen = arrived(&mut state, reading(Some(old), false, false));
        assert!(seen.again && state.starting.is_some() && state.last.is_none());
        // The new one is going.
        let going = a_run(t, None, None);
        let seen = arrived(&mut state, reading(Some(going), true, true));
        assert!(seen.again && !seen.ended);
        assert!(running_run(&state).is_some() && !state.elsewhere);
        let (title, _) = run_phase(running_run(&state).unwrap(), t);
        assert_eq!(title, r"Optimizing C:\");
        // It was stopped.
        let stopped = a_run(t, Some(t + 5), Some(Ending::Stopped));
        let seen = arrived(&mut state, reading(Some(stopped), false, false));
        assert!(!seen.again && seen.ended);
        let (headline, fine, lines) = state.last.clone().unwrap();
        // "at <time>", or "on <day> at <time>" when the run ended after midnight.
        assert!(
            headline.starts_with("Optimizing was stopped ") && headline.contains(" at "),
            "{headline}"
        );
        assert!(fine);
        assert_eq!(lines, ["Stopped before the end."]);
    }

    #[test]
    fn every_run_shows_its_step_in_plain_words_and_the_time_so_far() {
        let mut run = a_run(1000, None, None);
        run.stage = Some("Free Space Consolidation".into());
        let (title, line) = run_phase(&run, 1125);
        assert_eq!(title, r"Optimizing C:\");
        assert!(
            line.starts_with("Gathering the free space \u{b7} 2 min 05 s so far \u{b7} started at"),
            "{line}"
        );
        // chkdsk on a USB stick names no step.
        run.action = "check".into();
        run.drive = "D:".into();
        run.stage = None;
        let (title, line) = run_phase(&run, 1010);
        assert_eq!(title, r"Checking D:\ for errors");
        assert!(
            line.starts_with("Checking the drive \u{b7} 10 s so far"),
            "{line}"
        );
        assert_eq!(elapsed_words(45), "45 s");
        assert_eq!(elapsed_words(3600 + 12 * 60), "1 h 12 min");
    }

    #[test]
    fn a_drive_says_whether_it_is_due_before_anything_runs() {
        assert_eq!(
            optimize_status(Some(1), Some(true)),
            (
                true,
                "OK: optimized 1 day ago \u{b7} Windows does it every week, nothing to do".into()
            )
        );
        let (fine, words) = optimize_status(Some(45), Some(false));
        assert!(!fine);
        assert!(
            words.starts_with("Due: last optimized")
                && words.ends_with("Windows' weekly optimization is off"),
            "{words}"
        );
        assert_eq!(
            optimize_status(None, None),
            (false, "Due: no record of it being optimized".into())
        );
    }

    #[test]
    fn an_optimize_says_what_it_did() {
        let defragmented = OptimizeReport {
            operation: Some("defragmentation".into()),
            fragmented_before: Some(2),
            fragmented_after: Some(0),
            trimmed: None,
        };
        assert_eq!(
            report_words(&defragmented),
            Some(("Defragmented", "2% fragmented before, 0% after".to_string()))
        );
        let trimmed = OptimizeReport {
            operation: Some("retrim".into()),
            trimmed: Some("51.20 GB".into()),
            ..OptimizeReport::default()
        };
        assert_eq!(report_words(&trimmed).map(|(did, _)| did), Some("Trimmed"));
        let mut run = a_run(0, Some(10), Some(Ending::Done));
        run.report = Some(defragmented);
        let (headline, fine, _) = run_outcome(&run);
        assert!(
            // It finished on another day than today, so the day is named.
            headline.starts_with("Defragmented on ")
                && headline.contains(" at ")
                && headline.ends_with("2% fragmented before, 0% after"),
            "{headline}"
        );
        assert!(fine);
    }

    #[test]
    fn windows_own_run_is_shown_and_waited_for() {
        let mut state = DiskState::default();
        let seen = arrived(&mut state, reading(None, false, true));
        assert!(seen.again && state.elsewhere && busy(&state));
        let seen = arrived(&mut state, reading(None, false, false));
        assert!(!seen.again && !state.elsewhere && !busy(&state));
    }

    #[test]
    fn a_run_cut_off_by_a_restart_says_so() {
        let t = now();
        let mut state = DiskState::default();
        arrived(
            &mut state,
            reading(Some(a_run(t - 600, None, None)), false, false),
        );
        let (headline, fine, _) = state.last.clone().unwrap();
        assert!(headline.contains("stopped halfway"), "{headline}");
        assert!(!fine);
    }

    #[test]
    fn a_failed_run_is_not_called_optimized() {
        let run = a_run(0, Some(10), Some(Ending::Failed));
        let (headline, fine, _) = run_outcome(&run);
        assert!(
            headline.starts_with("Optimizing did not finish"),
            "{headline}"
        );
        assert!(!fine);
    }

    #[test]
    fn durations_are_said_roughly() {
        assert_eq!(duration_words(Duration::from_secs(30)), "under a minute");
        assert_eq!(duration_words(Duration::from_secs(600)), "about 10 minutes");
        assert_eq!(
            duration_words(Duration::from_secs(3 * 3600)),
            "about 3 hours"
        );
    }
}
