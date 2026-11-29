//! System Restore points: list them, make one, and remove the oldest to free space.
//!
//! Listing reads System Restore's WMI class (`root\default`, `SystemRestore`); making one is
//! FusionPC's own `restore-point` action (`SRSetRestorePointW`); removing takes out the oldest
//! point by its number
//! (`SRRemoveRestorePoint`). Not `vssadmin delete shadows /oldest`: several restore points can
//! share one shadow copy, and deleting that copy removes every point in it.

use std::io;
use std::time::Duration;

use serde::Serialize;

use crate::commands::{is_drive, resolve_system_program};
use crate::dates::Date;
use crate::process::CommandRunner;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestorePoint {
    pub number: u64,
    pub description: String,
    /// The day it was made.
    pub date: Option<Date>,
    /// The time of day, `HH:MM`, if known.
    pub time: String,
}

/// WMI writes times as `20261018094352.123456-000`: the time, then its minutes from UTC (`-000` is
/// UTC itself, which is what Windows gives for restore points). Shown `offset` seconds from UTC.
pub(crate) fn parse_wmi_time(text: &str, offset: i64) -> (Option<Date>, String) {
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = text.get(range)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (Some(day), Some(hour), Some(minute)) = (
        text.get(..8).and_then(Date::parse),
        digits(8..10),
        digits(10..12),
    ) else {
        return (None, String::new());
    };
    let own = match (text.get(21..22), digits(22..25)) {
        (Some("+"), Some(minutes)) => minutes * 60,
        (Some("-"), Some(minutes)) => -minutes * 60,
        _ => 0,
    };
    let utc = day.days() * 86_400 + hour * 3_600 + minute * 60 - own;
    let local = utc + offset;
    let minutes = local.rem_euclid(86_400) / 60;
    (
        Some(Date::from_days(local.div_euclid(86_400))),
        format!("{:02}:{:02}", minutes / 60, minutes % 60),
    )
}

/// The day and time (`HH:MM`) of `time`, `offset` seconds from UTC, as restore points give theirs.
pub fn minute_of(time: std::time::SystemTime, offset: i64) -> (Date, String) {
    let seconds = time
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let local = seconds.saturating_add(offset);
    let minutes = local.rem_euclid(86_400) / 60;
    (
        Date::from_days(local.div_euclid(86_400)),
        format!("{:02}:{:02}", minutes / 60, minutes % 60),
    )
}

impl RestorePoint {
    /// Whether it was made at `started` or later (to the minute, which is what Windows gives).
    pub fn made_since(&self, started: &(Date, String)) -> bool {
        self.date
            .is_some_and(|date| (date, self.time.as_str()) >= (started.0, started.1.as_str()))
    }
}

/// What FusionPC says when Windows will not make a restore point because System Protection is off.
pub const PROTECTION_OFF: &str = "System Protection is off for this drive, so Windows cannot make restore points. Turn it on in System Protection settings to use them.";

/// Puts Windows' error for a restore point it would not make in plain words: `SRSetRestorePointW`
/// answers 1058 ("the service cannot be started") when System Protection is off.
pub fn explain_failure(error: io::Error) -> io::Error {
    if error.raw_os_error() == Some(1058) {
        io::Error::other(PROTECTION_OFF)
    } else {
        error
    }
}

/// System Restore's entry in `SPP\Clients`, which lists the drives System Protection is on for.
const RESTORE_CLIENT: &str = "{09F7EDC5-294E-4180-AF6A-FB0E6A0E9513}";

/// Whether the `SPP\Clients` entry (a multi-string, as stored) names `drive` (like `C:`): each
/// protected drive is listed as `\\?\Volume{...}\:(C%3A)`.
fn lists_drive(data: &[u8], drive: &str) -> bool {
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let text = String::from_utf16_lossy(&units).to_ascii_uppercase();
    let letter = drive
        .trim_end_matches(['\\', '/', ':'])
        .to_ascii_uppercase();
    !letter.is_empty() && text.contains(&format!("({letter}%3A)"))
}

/// Whether System Protection is on for the drive Windows runs from; `None` when Windows does not
/// say.
pub fn protected() -> Option<bool> {
    use fusionpc_win::registry::{Hive, View, get};
    let drive = crate::scan::system_env("SystemDrive")?;
    let value = get(
        Hive::LocalMachine,
        View::Native,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\SPP\Clients",
        RESTORE_CLIENT,
    )
    .ok()?;
    Some(value.is_some_and(|v| lists_drive(&v.data, &drive)))
}

/// The newest restore point, if there is one. Needs administrator rights, as [`list`] does.
pub fn newest(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Option<RestorePoint>> {
    list(env).map(|points| points.into_iter().next())
}

/// The points from System Restore's WMI rows, newest first, with times `offset` seconds from UTC.
pub fn from_rows(rows: &[fusionpc_win::wmi::Row], offset: i64) -> Vec<RestorePoint> {
    let mut points: Vec<RestorePoint> = rows
        .iter()
        .filter_map(|row| {
            let (date, time) =
                parse_wmi_time(&fusionpc_win::wmi::text(row, "CreationTime"), offset);
            Some(RestorePoint {
                number: row.get("SequenceNumber")?.as_u64()?,
                description: fusionpc_win::wmi::text(row, "Description"),
                date,
                time,
            })
        })
        .collect();
    points.sort_by_key(|p| std::cmp::Reverse(p.number));
    points
}

/// The restore points on this PC (empty if System Protection is off). Needs administrator rights,
/// as `Get-ComputerRestorePoint` does.
pub fn list(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Vec<RestorePoint>> {
    crate::builtin::require_real_windows(env)?;
    let rows = fusionpc_win::wmi::query(
        r"root\default",
        "SELECT SequenceNumber, Description, CreationTime FROM SystemRestore",
        &["SequenceNumber", "Description", "CreationTime"],
    )
    .map_err(|e| io::Error::other(format!("Windows said: {e}")))?;
    Ok(from_rows(&rows, fusionpc_win::utc_offset_seconds()))
}

/// How much of the system drive restore points may use, and use now. When the room is full,
/// Windows deletes the oldest points by itself, without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Space {
    pub used: u64,
    pub max: u64,
    /// The size of the drive they live on.
    pub drive: u64,
}

impl Space {
    /// The room as a share of the drive, in whole percent.
    pub fn max_percent(&self) -> u64 {
        // Rounded to the nearest percent, so a room set to 5% reads as 5%.
        (self.max * 100 + self.drive / 2)
            .checked_div(self.drive)
            .unwrap_or(0)
    }
}

/// The smallest and largest share of the drive FusionPC offers for restore points.
pub const SPACE_PERCENTS: std::ops::RangeInclusive<u64> = 3..=15;

/// The `Volume{...}` part of a volume's device id, which names it the same way in every class.
fn volume_name(text: &str) -> Option<String> {
    let start = text.to_lowercase().find("volume{")?;
    let rest = &text[start..];
    let end = rest.find('}')?;
    Some(rest[..=end].to_lowercase())
}

/// The system drive's volume name and size, from `Win32_Volume`.
fn system_volume(env: &dyn Fn(&str) -> Option<String>) -> io::Result<(String, u64)> {
    let drive = env("SystemDrive").unwrap_or_else(|| "C:".into());
    let rows = fusionpc_win::wmi::query(
        r"root\cimv2",
        &format!(
            "SELECT DeviceID, Capacity FROM Win32_Volume WHERE DriveLetter = '{}'",
            drive.trim_end_matches('\\')
        ),
        &["DeviceID", "Capacity"],
    )?;
    let row = rows
        .first()
        .ok_or_else(|| io::Error::other("the system drive was not found"))?;
    let name = volume_name(&fusionpc_win::wmi::text(row, "DeviceID"))
        .ok_or_else(|| io::Error::other("the system drive has no volume name"))?;
    Ok((
        name,
        row.get("Capacity")
            .and_then(fusionpc_win::wmi::Value::as_u64)
            .unwrap_or(0),
    ))
}

/// How much room restore points have on the system drive. Needs administrator rights.
pub fn space(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Space> {
    crate::builtin::require_real_windows(env)?;
    let (volume, drive) = system_volume(env)?;
    let rows = fusionpc_win::wmi::query(
        r"root\cimv2",
        "SELECT UsedSpace, MaxSpace, Volume FROM Win32_ShadowStorage",
        &["UsedSpace", "MaxSpace", "Volume"],
    )?;
    let row = rows
        .iter()
        .find(|r| {
            volume_name(&fusionpc_win::wmi::text(r, "Volume")).as_deref() == Some(volume.as_str())
        })
        .ok_or_else(|| io::Error::other("System Protection keeps no room on the system drive"))?;
    let number = |name: &str| {
        row.get(name)
            .and_then(fusionpc_win::wmi::Value::as_u64)
            .unwrap_or(0)
    };
    Ok(Space {
        used: number("UsedSpace"),
        max: number("MaxSpace"),
        drive,
    })
}

/// Whether `args` is a `restore-space <percent>` action within [`SPACE_PERCENTS`].
pub fn space_allowed(args: &[&str]) -> bool {
    matches!(args, ["restore-space", percent] if percent.parse::<u64>().is_ok_and(|p| SPACE_PERCENTS.contains(&p)))
}

/// Gives restore points `percent` of the system drive (what `vssadmin resize shadowstorage`
/// does, through WMI). Only when the drive has exactly one such room, so nothing else is touched.
pub fn set_space(percent: u64) -> io::Result<String> {
    if !SPACE_PERCENTS.contains(&percent) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "outside the offered range",
        ));
    }
    let env = crate::scan::system_env;
    let (volume, drive) = system_volume(&env)?;
    let rows = fusionpc_win::wmi::query(
        r"root\cimv2",
        "SELECT Volume FROM Win32_ShadowStorage",
        &["Volume"],
    )?;
    let ours = rows
        .iter()
        .filter(|r| {
            volume_name(&fusionpc_win::wmi::text(r, "Volume")).as_deref() == Some(volume.as_str())
        })
        .count();
    if rows.len() != 1 || ours != 1 {
        return Err(io::Error::other(
            "this PC keeps restore points on more than one drive; change it in System Protection",
        ));
    }
    let bytes = drive / 100 * percent;
    fusionpc_win::wmi::update(
        r"root\cimv2",
        "SELECT * FROM Win32_ShadowStorage",
        "MaxSpace",
        &fusionpc_win::wmi::Value::Text(bytes.to_string()),
    )?;
    Ok(format!("restore points may use {percent}% of the drive"))
}

/// Makes a restore point called "FusionPC", and checks Windows really made one: it makes at most
/// one a day for programs and may report success for one it skipped, which is then an error saying
/// when the newest is from.
pub fn create(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
) -> io::Result<Made> {
    create_checked(runner, env, newest, Duration::from_secs(90))
}

/// What [`create`] came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Made {
    /// Windows made a new restore point.
    New,
    /// Windows kept this one from today instead: it makes one a day for programs.
    KeptFromToday(RestorePoint),
}

/// [`create`], reading the newest point with `newest` (tests give a fake). The first point on a
/// drive can take Windows a minute to list after it says it made it, so while none is listed it
/// looks again every two seconds for up to `wait`.
fn create_checked(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    newest: crate::execute::NewestPoint,
    wait: Duration,
) -> io::Result<Made> {
    let started = minute_of(
        std::time::SystemTime::now(),
        fusionpc_win::utc_offset_seconds(),
    );
    asked(runner, env)?;
    let asked_at = std::time::Instant::now();
    let mut found = newest(env)?;
    while found.is_none() && asked_at.elapsed() < wait {
        std::thread::sleep(Duration::from_secs(2));
        found = newest(env)?;
    }
    match found {
        Some(point) if point.made_since(&started) => Ok(Made::New),
        Some(point) if point.date == Some(started.0) => Ok(Made::KeptFromToday(point)),
        Some(point) => Err(io::Error::other(format!(
            "Windows did not make a new restore point (it makes at most one a day for programs); the newest is from {} at {}",
            point.date.map(|d| d.to_string()).unwrap_or_default(),
            point.time
        ))),
        None if protected() == Some(true) => Err(io::Error::other(
            "Windows said it made the restore point but does not list it yet. It shows here once Windows has finished it.",
        )),
        None => Err(io::Error::other(
            "Windows did not make a restore point. Is System Protection turned on?",
        )),
    }
}

fn asked(runner: &dyn CommandRunner, env: &dyn Fn(&str) -> Option<String>) -> io::Result<()> {
    let program = resolve_system_program(crate::builtin::PROGRAM, env)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let output = runner.run(
        &program,
        &["restore-point".to_string()],
        Duration::from_secs(300),
    )?;
    if output.success() {
        Ok(())
    } else if output.last_line() == PROTECTION_OFF {
        Err(io::Error::other(PROTECTION_OFF))
    } else {
        Err(io::Error::other(format!(
            "Windows said: {}",
            output.last_line()
        )))
    }
}

/// Removes the oldest restore point on `drive` (the system drive, like `C:`), and only that one,
/// by its number through `remove`. Refuses when it is the only one, so the PC is never left
/// without a restore point. Returns the point removed.
pub fn delete_oldest(
    points: &dyn Fn() -> io::Result<Vec<RestorePoint>>,
    drive: &str,
    remove: &dyn Fn(u32) -> io::Result<()>,
) -> io::Result<RestorePoint> {
    let letter = drive.trim_end_matches(['\\', '/']);
    if !is_drive(letter) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{drive:?} is not a drive like C:"),
        ));
    }
    let points = points()?;
    let Some(oldest) = points.iter().min_by_key(|p| p.number).cloned() else {
        return Err(io::Error::other("there are no restore points"));
    };
    if points.len() < 2 {
        return Err(io::Error::other(
            "it is the only restore point, so it is kept",
        ));
    }
    remove_one(oldest, remove)
}

/// Removes the restore point numbered `number`, and only that one, through `remove`. Refuses the
/// newest, so the PC is never left without a restore point. Returns the point removed.
pub fn delete_point(
    points: &dyn Fn() -> io::Result<Vec<RestorePoint>>,
    number: u64,
    remove: &dyn Fn(u32) -> io::Result<()>,
) -> io::Result<RestorePoint> {
    let points = points()?;
    let newest = points.iter().map(|p| p.number).max();
    let Some(point) = points.into_iter().find(|p| p.number == number) else {
        return Err(io::Error::other("that restore point is no longer there"));
    };
    if Some(number) == newest {
        return Err(io::Error::other("the newest restore point is kept"));
    }
    remove_one(point, remove)
}

/// Removes `point` through `remove` and writes it in the activity log.
fn remove_one(
    point: RestorePoint,
    remove: &dyn Fn(u32) -> io::Result<()>,
) -> io::Result<RestorePoint> {
    let number = u32::try_from(point.number).map_err(|_| {
        io::Error::other(format!("restore point #{} is out of range", point.number))
    })?;
    let result = remove(number);
    crate::audit::record(
        crate::audit::Kind::Program,
        "remove restore point",
        &format!("#{} {}", point.number, point.description),
        None,
        None,
        result.as_ref().map(|_| ()).map_err(ToString::to_string),
    );
    result.map(|()| point)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Create,
    /// Remove the restore point with this number (never the newest).
    Remove(u64),
    /// Let restore points use this percent of the system drive.
    Room(u64),
}

/// The room restore points have. Quick; read-only.
pub fn read_space() -> Result<Space, String> {
    space(&crate::scan::system_env).map_err(|e| e.to_string())
}

/// The percents the room list offers.
pub const ROOM_CHOICES: [u64; 5] = [3, 5, 8, 10, 15];

/// The room list: the current share first when it is not one of the choices, and which is selected.
pub fn room_items(now: u64) -> (Vec<String>, usize) {
    let mut items: Vec<String> = Vec::new();
    if !ROOM_CHOICES.contains(&now) {
        items.push(format!("{now}% (now)"));
    }
    items.extend(ROOM_CHOICES.iter().map(|p| format!("{p}% of the drive")));
    let selected = ROOM_CHOICES.iter().position(|p| *p == now).unwrap_or(0);
    (items, selected)
}

/// The percent a room list entry stands for.
pub fn room_of(now: u64, index: usize) -> Option<u64> {
    let offset = usize::from(!ROOM_CHOICES.contains(&now));
    if index < offset {
        return Some(now);
    }
    ROOM_CHOICES.get(index - offset).copied()
}

/// The restore points. A few seconds; read-only.
pub fn read() -> Result<Vec<RestorePoint>, String> {
    list(&crate::scan::system_env).map_err(|e| e.to_string())
}

/// Makes a restore point, or removes the oldest one on the drive Windows runs from.
pub fn carry_out(work: Work) -> Result<String, String> {
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    match work {
        Work::Create => create(&runner, &crate::scan::system_env).map(|made| match made {
            Made::New => "Restore point made.".to_string(),
            Made::KeptFromToday(point) => format!(
                "You already have a restore point from today at {}. Windows makes one a day, so it kept that one.",
                point.time
            ),
        }),
        Work::Remove(number) => delete_point(
            &|| list(&crate::scan::system_env),
            number,
            &fusionpc_win::remove_restore_point,
        )
        .map(|gone| {
            let name = if gone.description.is_empty() {
                "restore point".to_string()
            } else {
                gone.description
            };
            format!("Removed {name}.")
        }),
        Work::Room(percent) => {
            use crate::process::CommandRunner;
            let program = crate::commands::resolve_system_program(
                crate::builtin::PROGRAM,
                &crate::scan::system_env,
            )
            .map_err(|e| format!("{e:?}"))?;
            let output = runner
                .run(
                    &program,
                    &["restore-space".to_string(), percent.to_string()],
                    std::time::Duration::from_secs(60),
                )
                .map_err(|e| e.to_string())?;
            if output.success() {
                Ok(format!("Restore points may now use {percent}% of the drive."))
            } else {
                Err(std::io::Error::other(output.last_line()))
            }
        }
    }
    .map_err(|e| e.to_string())
}

pub fn when(point: &RestorePoint, today: crate::dates::Date) -> String {
    match point.date {
        Some(day) => format!(
            "{day} {} ({})",
            point.time,
            crate::dates::ago(day.days_until(today))
        )
        .replace("  ", " "),
        None => point.time.clone(),
    }
}

/// The line under the title: still asking, why not, none, or how many and how old the newest.
pub fn summary(
    points: Option<&Result<Vec<RestorePoint>, String>>,
    protected: Option<bool>,
    today: crate::dates::Date,
) -> String {
    match points {
        None => "Asking Windows for the restore points…".into(),
        Some(Err(_)) => "Windows did not list the restore points.".into(),
        Some(Ok(points)) if points.is_empty() => match protected {
            Some(false) => "No restore points: System Protection is off for this drive.".into(),
            Some(true) => "No restore points yet. System Protection is on for this drive.".into(),
            None => "No restore points. System Protection may be off for this drive.".into(),
        },
        Some(Ok(points)) => {
            let count = format!(
                "{} restore {}",
                points.len(),
                if points.len() == 1 { "point" } else { "points" }
            );
            match points.first().and_then(|p| p.date) {
                Some(day) => format!(
                    "{count}; the newest was made {}.",
                    crate::dates::ago(day.days_until(today))
                ),
                None => format!("{count}."),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::arguments_allowed;
    use crate::process::ProgramOutput;
    use fusionpc_win::wmi::{Row, Value};
    use std::cell::RefCell;
    use std::path::Path;

    fn row(number: Option<i64>, description: &str, created: &str) -> Row {
        let mut row = Row::new();
        if let Some(n) = number {
            row.insert("SequenceNumber".into(), Value::Int(n));
        }
        row.insert("Description".into(), Value::Text(description.into()));
        row.insert("CreationTime".into(), Value::Text(created.into()));
        row
    }

    fn point(number: u64, description: &str) -> RestorePoint {
        RestorePoint {
            number,
            description: description.into(),
            date: None,
            time: String::new(),
        }
    }

    #[test]
    fn listing_reads_wmi_times_and_sorts_newest_first() {
        let rows = [
            row(Some(3), "FusionPC", "20261018094352.123456-000"),
            row(Some(9), "Windows Update", "20261101120000.000000-000"),
            row(None, "no number", ""),
        ];
        let points = from_rows(&rows, 0);
        assert_eq!(points.iter().map(|p| p.number).collect::<Vec<_>>(), [9, 3]);
        assert_eq!(points[1].date, Date::new(2026, 10, 18));
        assert_eq!(points[1].time, "09:43");
        assert!(from_rows(&[row(Some(1), "x", "bad")], 0)[0].date.is_none());
    }

    #[test]
    fn volumes_are_matched_by_name_and_percents_stay_in_range() {
        assert_eq!(
            volume_name(r#"Win32_Volume.DeviceID="\\\\?\\Volume{751E7DAD-7427}\\""#).as_deref(),
            Some("volume{751e7dad-7427}")
        );
        assert_eq!(volume_name("nothing"), None);
        assert!(space_allowed(&["restore-space", "5"]));
        assert!(!space_allowed(&["restore-space", "50"]));
        assert!(!space_allowed(&["restore-space", "2"]));
        let space = Space {
            used: 1,
            max: 2_922_638_131,
            drive: 127_000_000_000,
        };
        assert_eq!(space.max_percent(), 2);
    }

    #[test]
    fn times_are_shown_in_this_pcs_time_zone() {
        // 01:30 UTC on the 29th is 21:30 on the 28th in New York (4 hours behind).
        let behind = -4 * 3_600;
        assert_eq!(
            parse_wmi_time("20261029013000.000000-000", behind),
            (Date::new(2026, 10, 28), "21:30".to_string())
        );
        // A time written in its own zone (+060, one hour ahead of UTC) is moved to UTC first.
        assert_eq!(
            parse_wmi_time("20261029013000.000000+060", 0),
            (Date::new(2026, 10, 29), "00:30".to_string())
        );
    }

    struct Fake {
        calls: RefCell<Vec<String>>,
    }

    impl CommandRunner for Fake {
        fn run(&self, program: &Path, args: &[String], _t: Duration) -> io::Result<ProgramOutput> {
            let name = program.to_string_lossy().to_lowercase();
            assert!(arguments_allowed(&name, args), "{name} {args:?}");
            self.calls
                .borrow_mut()
                .push(format!("{name} {}", args.join(" ")));
            Ok(ProgramOutput {
                code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    #[test]
    fn making_one_is_the_built_in_action() {
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
        };
        let now = |_: &dyn Fn(&str) -> Option<String>| {
            let (date, time) = minute_of(
                std::time::SystemTime::now(),
                fusionpc_win::utc_offset_seconds(),
            );
            Ok(Some(RestorePoint {
                number: 2,
                description: "FusionPC".into(),
                date: Some(date),
                time,
            }))
        };
        assert_eq!(
            create_checked(&fake, &|_| None, now, Duration::ZERO).expect("create"),
            Made::New
        );
        // Windows kept one from earlier today: not an error, it says which.
        let earlier = |_: &dyn Fn(&str) -> Option<String>| {
            let (date, _) = minute_of(
                std::time::SystemTime::now(),
                fusionpc_win::utc_offset_seconds(),
            );
            Ok(Some(RestorePoint {
                number: 3,
                description: "FusionPC".into(),
                date: Some(date),
                time: "00:00".into(),
            }))
        };
        let kept = create_checked(&fake, &|_| None, earlier, Duration::ZERO).expect("kept");
        assert!(matches!(kept, Made::KeptFromToday(p) if p.number == 3) || now_is_midnight());
        assert_eq!(*fake.calls.borrow(), ["fusionpc restore-point"; 2]);
        // Windows said yes but the newest point is from yesterday: not made.
        let yesterday = |_: &dyn Fn(&str) -> Option<String>| {
            let (date, _) = minute_of(
                std::time::SystemTime::now(),
                fusionpc_win::utc_offset_seconds(),
            );
            Ok(Some(RestorePoint {
                number: 1,
                description: "Windows Update".into(),
                date: Some(Date::from_days(date.days() - 1)),
                time: "14:02".into(),
            }))
        };
        let error =
            create_checked(&fake, &|_| None, yesterday, Duration::ZERO).expect_err("skipped");
        assert!(error.to_string().contains("14:02"), "{error}");
    }

    /// Whether it is 00:00 now, when a point from 00:00 counts as made since the start.
    fn now_is_midnight() -> bool {
        minute_of(
            std::time::SystemTime::now(),
            fusionpc_win::utc_offset_seconds(),
        )
        .1 == "00:00"
    }

    #[test]
    fn any_point_but_the_newest_can_go() {
        let removed = RefCell::new(Vec::new());
        let remove = |n: u32| {
            removed.borrow_mut().push(n);
            Ok(())
        };
        let three = || {
            Ok(vec![
                point(21, "FusionPC"),
                point(19, "Installed Paint.NET"),
                point(18, "Windows Update"),
            ])
        };
        assert_eq!(
            delete_point(&three, 19, &remove).expect("delete").number,
            19
        );
        assert_eq!(*removed.borrow(), [19]);
        assert!(
            delete_point(&three, 21, &remove).is_err(),
            "the newest is kept"
        );
        assert!(delete_point(&three, 7, &remove).is_err(), "not there");
        assert_eq!(*removed.borrow(), [19]);
    }

    #[test]
    fn only_the_oldest_point_goes_and_never_the_last_one() {
        let removed = RefCell::new(Vec::new());
        let remove = |n: u32| {
            removed.borrow_mut().push(n);
            Ok(())
        };
        let two = || Ok(vec![point(21, "FusionPC"), point(18, "Windows Update")]);
        let gone = delete_oldest(&two, "c:\\", &remove).expect("delete");
        assert_eq!(gone.number, 18);
        assert_eq!(*removed.borrow(), [18]);

        let one = || Ok(vec![point(22, "FusionPC")]);
        assert!(delete_oldest(&one, "C:", &remove).is_err());
        assert_eq!(*removed.borrow(), [18], "the only point is kept");
    }

    #[test]
    fn a_bad_drive_is_refused_before_anything_is_read() {
        let read = RefCell::new(0);
        let points = || {
            *read.borrow_mut() += 1;
            Ok(Vec::new())
        };
        assert!(delete_oldest(&points, "C:\\Windows", &|_| Ok(())).is_err());
        assert_eq!(*read.borrow(), 0);
    }

    fn page_point(number: u64, day: &str) -> RestorePoint {
        RestorePoint {
            number,
            description: "FusionPC".into(),
            date: crate::dates::Date::parse(day),
            time: "09:41".into(),
        }
    }

    #[test]
    fn the_room_list_shows_the_current_share_and_maps_back() {
        let (items, selected) = room_items(2);
        assert_eq!(items[0], "2% (now)");
        assert_eq!(selected, 0);
        assert_eq!(room_of(2, 0), Some(2));
        assert_eq!(room_of(2, 2), Some(5));
        let (items, selected) = room_items(5);
        assert_eq!(items.len(), ROOM_CHOICES.len());
        assert_eq!(selected, 1);
        assert_eq!(room_of(5, 1), Some(5));
    }

    #[test]
    fn protection_is_on_for_the_drives_windows_lists() {
        let listed: Vec<u8> = "\\\\?\\Volume{0f1e}\\:(C%3A)\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(lists_drive(&listed, "C:"));
        assert!(lists_drive(&listed, "c:\\"));
        assert!(!lists_drive(&listed, "D:"));
        assert!(!lists_drive(&[], "C:"));
        assert!(!lists_drive(&listed, ""));
    }

    #[test]
    fn a_disabled_service_means_protection_is_off() {
        let said = explain_failure(io::Error::from_raw_os_error(1058));
        assert_eq!(said.to_string(), PROTECTION_OFF);
        let other = explain_failure(io::Error::from_raw_os_error(5));
        assert_eq!(other.raw_os_error(), Some(5));
    }

    #[test]
    fn the_subtitle_counts_and_dates_the_newest() {
        let today = crate::dates::Date::parse("2026-10-25").expect("date");
        assert!(summary(None, None, today).starts_with("Asking"));
        assert!(summary(Some(&Ok(vec![])), None, today).ends_with("may be off for this drive."));
        assert!(summary(Some(&Ok(vec![])), Some(false), today).ends_with("is off for this drive."));
        let points = Ok(vec![
            page_point(12, "2026-10-22"),
            page_point(11, "2026-09-30"),
        ]);
        assert_eq!(
            summary(Some(&points), Some(true), today),
            "2 restore points; the newest was made 3 days ago."
        );
    }

    #[test]
    fn a_point_shows_its_day_time_and_age() {
        let today = crate::dates::Date::parse("2026-10-25").expect("date");
        assert_eq!(
            when(&page_point(1, "2026-10-25"), today),
            "2026-10-25 09:41 (today)"
        );
    }
}
