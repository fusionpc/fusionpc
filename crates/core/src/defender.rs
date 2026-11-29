//! What Microsoft Defender has been doing: how old its definitions are, when it last scanned, what
//! it found lately, and whether ransomware and network protection are on. Read-only, through
//! Defender's WMI classes (`root\Microsoft\Windows\Defender`), the ones Windows Security reads.
//! Scans and updates are FusionPC's own `defender` actions ([`crate::protect`]).

use std::io;

use fusionpc_win::wmi::{self, Row, Value};
use serde::Serialize;

use crate::dates::Date;

const NAMESPACE: &str = r"root\Microsoft\Windows\Defender";

/// Defender's "never" for a scan age.
const NEVER: u64 = 4_294_967_295;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    /// Days since the definitions were updated.
    pub definitions_age_days: Option<u64>,
    /// Days since the last quick and full scan; `None` for never.
    pub quick_scan_age_days: Option<u64>,
    pub full_scan_age_days: Option<u64>,
    /// Controlled folder access (ransomware protection): on, off, or audit only.
    pub ransomware: Option<bool>,
    /// Network protection (blocks known bad sites in any program).
    pub network: Option<bool>,
    /// What Defender found lately, newest first.
    pub detections: Vec<Detection>,
}

/// Something Defender found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Detection {
    /// Defender's name for it, like `Trojan:Win32/Bearfoos.B!ml`.
    pub name: String,
    pub date: Option<Date>,
    /// Defender dealt with it (quarantined or removed).
    pub handled: bool,
    /// The file or process it was found in, without Defender's `file:_` prefix.
    pub resource: String,
}

fn number(row: &Row, name: &str) -> Option<u64> {
    row.get(name).and_then(Value::as_u64)
}

/// A scan age, with Defender's "never" as `None`.
fn age(row: &Row, name: &str) -> Option<u64> {
    number(row, name).filter(|n| *n != NEVER)
}

/// `file:_C:\path` or `process:_pid:...`, as Defender writes a place, made readable.
fn readable(resource: &str) -> String {
    let text = resource.trim();
    match text.split_once(":_") {
        Some((kind, rest)) if kind.eq_ignore_ascii_case("file") => rest.to_string(),
        Some((kind, rest)) => format!("{kind}: {rest}"),
        None => text.to_string(),
    }
}

/// The detections from Defender's detection and threat rows, newest first.
pub fn detections_from(detections: &[Row], threats: &[Row]) -> Vec<Detection> {
    let name_of = |id: Option<u64>| {
        threats
            .iter()
            .find(|t| id.is_some() && number(t, "ThreatID") == id)
            .map(|t| wmi::text(t, "ThreatName"))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Unknown threat".to_string())
    };
    let mut list: Vec<(String, Detection)> = detections
        .iter()
        .map(|row| {
            let when = wmi::text(row, "InitialDetectionTime");
            let resource = row
                .get("Resources")
                .map(|v| match v {
                    Value::List(items) => items
                        .iter()
                        .filter_map(Value::as_str)
                        .next()
                        .unwrap_or("")
                        .to_string(),
                    other => other.as_str().unwrap_or("").to_string(),
                })
                .unwrap_or_default();
            (
                when.clone(),
                Detection {
                    name: name_of(number(row, "ThreatID")),
                    // Defender writes the time in UTC; the day is shown in this PC's time zone.
                    date: crate::restorepoints::parse_wmi_time(
                        &when,
                        fusionpc_win::utc_offset_seconds(),
                    )
                    .0,
                    handled: row
                        .get("ActionSuccess")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    resource: readable(&resource),
                },
            )
        })
        .collect();
    // WMI times sort as text.
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list.into_iter().map(|(_, d)| d).collect()
}

/// Asks Defender. Under a second; read-only. `None` fields when Defender is not running (another
/// antivirus is in charge) or would not say.
pub fn read(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Status> {
    crate::builtin::require_real_windows(env)?;
    let computer = wmi::query(
        NAMESPACE,
        "SELECT AntivirusSignatureAge, QuickScanAge, FullScanAge FROM MSFT_MpComputerStatus",
        &["AntivirusSignatureAge", "QuickScanAge", "FullScanAge"],
    )?;
    let computer = computer.first().cloned().unwrap_or_default();
    let preference = wmi::query(
        NAMESPACE,
        "SELECT EnableControlledFolderAccess, EnableNetworkProtection FROM MSFT_MpPreference",
        &["EnableControlledFolderAccess", "EnableNetworkProtection"],
    )
    .unwrap_or_default();
    let preference = preference.first().cloned().unwrap_or_default();
    let detections = wmi::query(
        NAMESPACE,
        "SELECT ThreatID, InitialDetectionTime, ActionSuccess, Resources FROM MSFT_MpThreatDetection",
        &["ThreatID", "InitialDetectionTime", "ActionSuccess", "Resources"],
    )
    .unwrap_or_default();
    let threats = if detections.is_empty() {
        Vec::new()
    } else {
        wmi::query(
            NAMESPACE,
            "SELECT ThreatID, ThreatName FROM MSFT_MpThreat",
            &["ThreatID", "ThreatName"],
        )
        .unwrap_or_default()
    };
    Ok(Status {
        definitions_age_days: number(&computer, "AntivirusSignatureAge"),
        quick_scan_age_days: age(&computer, "QuickScanAge"),
        full_scan_age_days: age(&computer, "FullScanAge"),
        // 1 is on; 0 off; 2 audit (reports, does not block) counts as off.
        ransomware: number(&preference, "EnableControlledFolderAccess").map(|n| n == 1),
        network: number(&preference, "EnableNetworkProtection").map(|n| n == 1),
        detections: detections_from(&detections, &threats),
    })
}

/// "today", "yesterday", "5 days ago" or "never", for a scan or update age.
pub fn age_words(days: Option<u64>) -> String {
    match days {
        None => "never".into(),
        Some(0) => "today".into(),
        Some(1) => "yesterday".into(),
        Some(n) => format!("{n} days ago"),
    }
}

/// What kind of scan it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanKind {
    Quick,
    Full,
    Custom,
}

/// How a scan ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanEnd {
    Finished,
    Stopped,
    Failed,
}

/// Defender's newest scan as its log tells it. Defender offers no percentage, so this is what
/// there is to show: that it runs, since when, and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRun {
    pub kind: ScanKind,
    /// Seconds since 1970.
    pub started: u64,
    /// How it ended and how long it took; `None` while it runs.
    pub ended: Option<(ScanEnd, u64)>,
    /// Threats Defender logged during it.
    pub threats: usize,
}

const DEFENDER_LOG: &str = "Microsoft-Windows-Windows Defender/Operational";
const SCAN_STARTED: u32 = 1000;
const SCAN_FINISHED: u32 = 1001;
const SCAN_STOPPED: u32 = 1002;
const SCAN_FAILED: u32 = 1005;
const THREAT_FOUND: u32 = 1116;

/// Seconds since 1970 of an event log time in UTC, like `2026-10-30T14:05:09.1234567Z`
/// (the fraction is optional and dropped).
fn seconds_of(time: &str) -> Option<u64> {
    let time = time.trim().trim_end_matches('Z');
    let (day, clock) = time.split_once('T')?;
    if day.len() != 10 {
        return None;
    }
    let date = crate::dates::Date::parse(day)?;
    let whole = clock.split_once('.').map_or(clock, |(whole, fraction)| {
        if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            ""
        } else {
            whole
        }
    });
    let mut parts = whole.split(':');
    let mut part = |most: u64| {
        let text = parts.next()?;
        let value: u64 = (text.len() == 2 && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok())??;
        (value <= most).then_some(value)
    };
    let (hours, minutes, seconds) = (part(23)?, part(59)?, part(60)?);
    if parts.next().is_some() {
        return None;
    }
    let days = u64::try_from(date.days()).ok()?;
    Some(days * 86_400 + hours * 3600 + minutes * 60 + seconds)
}

/// The newest scan in `events` (newest first). One with no end that began before this start of
/// Windows was cut off by the restart.
pub fn scan_from(events: &[fusionpc_win::LoggedEvent], booted: u64, now: u64) -> Option<ScanRun> {
    let begun = events.iter().find(|e| e.id == SCAN_STARTED)?;
    let started = seconds_of(&begun.time)?;
    let id = begun.named("Scan ID");
    let kind = match begun.named("Scan Parameters") {
        Some("Quick Scan") => ScanKind::Quick,
        Some("Full Scan") => ScanKind::Full,
        _ => ScanKind::Custom,
    };
    let end = events.iter().find(|e| {
        matches!(e.id, SCAN_FINISHED | SCAN_STOPPED | SCAN_FAILED) && e.named("Scan ID") == id
    });
    let ended = match end {
        Some(end) => {
            let at = seconds_of(&end.time).unwrap_or(started);
            let number = |name: &str| end.named(name).and_then(|n| n.trim().parse::<u64>().ok());
            let told = match (
                number("Scan Time Hours"),
                number("Scan Time Minutes"),
                number("Scan Time Seconds"),
            ) {
                (Some(h), Some(m), Some(s)) => Some(h * 3600 + m * 60 + s),
                _ => None,
            };
            let how = match end.id {
                SCAN_FINISHED => ScanEnd::Finished,
                SCAN_STOPPED => ScanEnd::Stopped,
                _ => ScanEnd::Failed,
            };
            Some((how, told.unwrap_or_else(|| at.saturating_sub(started))))
        }
        None if started < booted => Some((ScanEnd::Stopped, booted.saturating_sub(started))),
        None => None,
    };
    let until = ended.map_or(now, |(_, took)| started + took);
    let threats = events
        .iter()
        .filter(|e| e.id == THREAT_FOUND)
        .filter_map(|e| seconds_of(&e.time))
        .filter(|at| (started..=until).contains(at))
        .count();
    Some(ScanRun {
        kind,
        started,
        ended,
        threats,
    })
}

/// Defender's newest scan, from its log. A fraction of a second; only reads.
pub fn last_scan(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Option<ScanRun>> {
    crate::builtin::require_real_windows(env)?;
    let events = fusionpc_win::read_events(
        DEFENDER_LOG,
        "*[System[(EventID=1000 or EventID=1001 or EventID=1002 or EventID=1005 or EventID=1116)]]",
        100,
    )?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let booted = now.saturating_sub(fusionpc_win::uptime().as_secs());
    Ok(scan_from(&events, booted, now))
}

/// "11 s", "4 min 12 s", "1 h 3 min".
pub fn took_words(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds} s"),
        60..=3599 if seconds.is_multiple_of(60) => format!("{} min", seconds / 60),
        60..=3599 => format!("{} min {} s", seconds / 60, seconds % 60),
        _ if seconds % 3600 < 60 => format!("{} h", seconds / 3600),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

/// "Quick scan", for a sentence's start.
fn scan_name(kind: ScanKind) -> &'static str {
    match kind {
        ScanKind::Quick => "Quick scan",
        ScanKind::Full => "Full scan",
        ScanKind::Custom => "Scan",
    }
}

/// What the page says about a scan: running, with the time so far, or how it ended.
pub fn scan_words(run: &ScanRun, now: u64) -> String {
    let name = scan_name(run.kind);
    let found = match run.threats {
        0 => "No threats found.".to_string(),
        1 => "Found 1 threat; see Threats found below.".to_string(),
        n => format!("Found {n} threats; see Threats found below."),
    };
    match run.ended {
        None => {
            let so_far = now.saturating_sub(run.started);
            let clock = if so_far >= 3600 {
                format!(
                    "{}:{:02}:{:02}",
                    so_far / 3600,
                    so_far % 3600 / 60,
                    so_far % 60
                )
            } else {
                format!("{}:{:02}", so_far / 60, so_far % 60)
            };
            format!("{name} running \u{b7} {clock}")
        }
        Some((ScanEnd::Finished, took)) => {
            format!("{name} finished in {}. {found}", took_words(took))
        }
        Some((ScanEnd::Stopped, took)) => {
            format!("{name} was stopped after {}.", took_words(took))
        }
        Some((ScanEnd::Failed, _)) => format!("{name} failed. Windows Security can say more."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: u32, time: &str, scan: &str, kind: &str) -> fusionpc_win::LoggedEvent {
        fusionpc_win::LoggedEvent {
            time: time.to_string(),
            id,
            data: vec![scan.to_string(), kind.to_string()],
            names: vec!["Scan ID".to_string(), "Scan Parameters".to_string()],
        }
    }

    const START: &str = "2026-10-30T14:20:00.1254408Z";
    const START_AT: u64 = 1_793_370_000;

    #[test]
    fn an_events_time_is_read_as_seconds() {
        assert_eq!(seconds_of(START), Some(START_AT));
        assert_eq!(seconds_of("1970-01-01T00:00:10.5Z"), Some(10));
        assert_eq!(seconds_of("not a time"), None);
        assert_eq!(seconds_of("2026-10-30T14:20:00Z"), Some(START_AT));
        for bad in [
            "2026-10-30T24:00:00Z",
            "2026-10-30T14:60:00Z",
            "2026-10-30T14:20Z",
            "2026-10-30T14:20:00:00Z",
            "2026-10-30T14:20:00.Z",
            "2026-10-30T14:20:00.1x",
            "2026-02-30T14:20:00Z",
            "20261030T14:20:00Z",
            "1969-12-31T23:59:59Z",
        ] {
            assert_eq!(seconds_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_scan_with_no_end_is_running_and_says_for_how_long() {
        let events = [event(SCAN_STARTED, START, "a", "Quick Scan")];
        let run = scan_from(&events, START_AT - 100, START_AT + 72).expect("a scan");
        assert_eq!(run.kind, ScanKind::Quick);
        assert_eq!(run.ended, None);
        assert_eq!(
            scan_words(&run, START_AT + 72),
            "Quick scan running \u{b7} 1:12"
        );
    }

    #[test]
    fn a_finished_scan_says_how_long_it_took_and_what_it_found() {
        let mut done = event(SCAN_FINISHED, "2026-10-30T14:20:11.0Z", "a", "Quick Scan");
        for (name, value) in [
            ("Scan Time Hours", "0"),
            ("Scan Time Minutes", "00"),
            ("Scan Time Seconds", "10"),
        ] {
            done.names.push(name.to_string());
            done.data.push(value.to_string());
        }
        let events = [
            done,
            event(THREAT_FOUND, "2026-10-30T14:20:05.0Z", "", ""),
            event(SCAN_STARTED, START, "a", "Quick Scan"),
        ];
        let run = scan_from(&events, 0, START_AT + 500).expect("a scan");
        assert_eq!(run.ended, Some((ScanEnd::Finished, 10)));
        assert_eq!(run.threats, 1);
        assert_eq!(
            scan_words(&run, START_AT + 500),
            "Quick scan finished in 10 s. Found 1 threat; see Threats found below."
        );
    }

    #[test]
    fn the_newest_scan_counts_and_an_older_ones_end_is_not_taken_for_it() {
        let events = [
            event(SCAN_STARTED, START, "new", "Full Scan"),
            event(SCAN_FINISHED, "2026-10-30T14:00:00.0Z", "old", "Quick Scan"),
            event(SCAN_STARTED, "2026-10-30T13:59:00.0Z", "old", "Quick Scan"),
        ];
        let run = scan_from(&events, 0, START_AT + 5).expect("a scan");
        assert_eq!(run.kind, ScanKind::Full);
        assert_eq!(run.ended, None);
    }

    #[test]
    fn a_scan_cut_off_by_a_restart_is_not_running_for_ever() {
        let events = [event(SCAN_STARTED, START, "a", "Full Scan")];
        let run = scan_from(&events, START_AT + 60, START_AT + 900).expect("a scan");
        assert_eq!(run.ended, Some((ScanEnd::Stopped, 60)));
        assert_eq!(
            scan_words(&run, START_AT + 900),
            "Full scan was stopped after 1 min."
        );
    }

    #[test]
    fn stopped_and_failed_scans_say_so_and_no_scan_is_nothing() {
        let events = [
            event(SCAN_FAILED, "2026-10-30T14:20:09.0Z", "a", "Quick Scan"),
            event(SCAN_STARTED, START, "a", "Quick Scan"),
        ];
        let run = scan_from(&events, 0, START_AT + 9).expect("a scan");
        assert!(scan_words(&run, START_AT + 9).starts_with("Quick scan failed"));
        assert_eq!(scan_from(&[], 0, 0), None);
    }

    #[test]
    fn times_read_plainly() {
        assert_eq!(took_words(11), "11 s");
        assert_eq!(took_words(120), "2 min");
        assert_eq!(took_words(252), "4 min 12 s");
        assert_eq!(took_words(3600), "1 h");
        assert_eq!(took_words(3780), "1 h 3 min");
    }

    fn row(pairs: &[(&str, Value)]) -> Row {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn detections_get_their_names_and_readable_places_newest_first() {
        let detections = [
            row(&[
                ("ThreatID", Value::Text("2147731849".into())),
                (
                    "InitialDetectionTime",
                    Value::Text("20261022220613.000000+000".into()),
                ),
                ("ActionSuccess", Value::Bool(true)),
                (
                    "Resources",
                    Value::List(vec![Value::Text(r"file:_C:\Temp\x.exe".into())]),
                ),
            ]),
            row(&[
                ("ThreatID", Value::Int(7)),
                (
                    "InitialDetectionTime",
                    Value::Text("20261025080000.000000+000".into()),
                ),
                ("ActionSuccess", Value::Bool(false)),
            ]),
        ];
        let threats = [row(&[
            ("ThreatID", Value::Text("2147731849".into())),
            (
                "ThreatName",
                Value::Text("Trojan:Win32/Bearfoos.B!ml".into()),
            ),
        ])];
        let list = detections_from(&detections, &threats);
        assert_eq!(list[0].name, "Unknown threat");
        assert!(!list[0].handled);
        assert_eq!(list[1].name, "Trojan:Win32/Bearfoos.B!ml");
        assert_eq!(list[1].resource, r"C:\Temp\x.exe");
        // 22:06 UTC on the 22nd: the 22nd or the 23rd, depending on this PC's time zone.
        assert!(matches!(list[1].date.map(|d| d.day), Some(22 | 23)));
    }

    #[test]
    fn ages_read_plainly_and_never_is_never() {
        assert_eq!(age_words(None), "never");
        assert_eq!(age_words(Some(0)), "today");
        assert_eq!(age_words(Some(4)), "4 days ago");
        let computer = row(&[("FullScanAge", Value::Text("4294967295".into()))]);
        assert_eq!(age(&computer, "FullScanAge"), None);
        assert_eq!(readable("process:_pid:3616"), "process: pid:3616");
    }
}
