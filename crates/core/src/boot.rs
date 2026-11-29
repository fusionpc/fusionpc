//! How long Windows takes to start, and which startup programs slow it down, from the
//! performance log Windows keeps itself (`Microsoft-Windows-Diagnostics-Performance/Operational`).
//! Read-only: one PowerShell query, no setting is changed.

use std::collections::BTreeMap;
use std::io;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Boot {
    /// When the start finished, as the log writes it (ISO 8601).
    pub when: String,
    /// Seconds from power on to a usable desktop.
    pub seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SlowItem {
    pub name: String,
    /// Seconds it took to start, on average over the starts where Windows noticed it.
    pub seconds: u64,
    /// How many starts it slowed.
    pub times: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BootReport {
    /// The most recent starts, newest first.
    pub boots: Vec<Boot>,
    /// Startup programs and drivers Windows flagged as slow, slowest first.
    pub slow: Vec<SlowItem>,
}

impl BootReport {
    pub fn latest(&self) -> Option<&Boot> {
        self.boots.first()
    }

    /// The average of the recorded starts, in seconds.
    pub fn average(&self) -> Option<u64> {
        let n = u64::try_from(self.boots.len()).ok().filter(|n| *n > 0)?;
        Some(self.boots.iter().map(|b| b.seconds).sum::<u64>() / n)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Row {
    id: Option<u32>,
    time: Option<String>,
    boot_time: Option<serde_json::Value>,
    name: Option<String>,
    friendly_name: Option<String>,
    total_time: Option<serde_json::Value>,
}

fn millis(value: &Option<serde_json::Value>) -> Option<u64> {
    match value.as_ref()? {
        serde_json::Value::Number(n) => n.as_u64(),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Lower case, without a trailing `.exe`, and with spaces, dots and dashes taken out, so
/// "Spotify.exe", "spotify" and "Spot-ify" compare equal.
fn squash(text: &str) -> String {
    let lower = text.trim().to_lowercase();
    let lower = lower.strip_suffix(".exe").unwrap_or(&lower);
    lower.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The program file name in a startup command, like `spotify` for
/// `"C:\Users\me\AppData\Roaming\Spotify\Spotify.exe" --autostart`.
fn program_stem(command: &str) -> Option<String> {
    let (program, _) = crate::uninstall::split_command_line(command)?;
    let file = program.rsplit(['\\', '/']).next()?;
    let stem = squash(file);
    (!stem.is_empty()).then_some(stem)
}

/// The slow-start record Windows holds for a startup item, if it has one: the item's name, or the
/// name of its program, equal to the name Windows logged. Windows names these by the program's
/// description or file name, so a match is a good sign and no match means only "nothing recorded".
pub fn impact_of<'a>(report: &'a BootReport, name: &str, command: &str) -> Option<&'a SlowItem> {
    let wanted_name = squash(name);
    let wanted_program = program_stem(command);
    report.slow.iter().find(|item| {
        let logged = squash(&item.name);
        !logged.is_empty()
            && (logged == wanted_name || wanted_program.as_deref() == Some(logged.as_str()))
    })
}

/// Reads the query's JSON (one object or a list).
pub fn parse(json: &str) -> io::Result<BootReport> {
    let trimmed = json.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return Ok(BootReport::default());
    }
    let value: serde_json::Value =
        serde_json::from_str(trimmed).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let rows: Vec<Row> = match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect(),
        object @ serde_json::Value::Object(_) => serde_json::from_value(object)
            .map(|r| vec![r])
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut report = BootReport::default();
    let mut slow: BTreeMap<String, (u64, u32)> = BTreeMap::new();
    for row in rows {
        match row.id {
            Some(100) => {
                if let (Some(when), Some(ms)) = (row.time, millis(&row.boot_time)) {
                    report.boots.push(Boot {
                        when,
                        seconds: ms / 1000,
                    });
                }
            }
            Some(101) => {
                let name = row
                    .friendly_name
                    .filter(|n| !n.trim().is_empty())
                    .or(row.name)
                    .unwrap_or_default();
                if let (false, Some(ms)) = (name.is_empty(), millis(&row.total_time)) {
                    let entry = slow.entry(name).or_insert((0, 0));
                    entry.0 += ms;
                    entry.1 += 1;
                }
            }
            _ => {}
        }
    }
    report.boots.sort_by(|a, b| b.when.cmp(&a.when));
    report.boots.truncate(10);
    let mut items: Vec<SlowItem> = slow
        .into_iter()
        .map(|(name, (total, times))| SlowItem {
            name,
            seconds: total / u64::from(times.max(1)) / 1000,
            times,
        })
        .collect();
    items.sort_by(|a, b| b.seconds.cmp(&a.seconds).then_with(|| a.name.cmp(&b.name)));
    items.truncate(10);
    report.slow = items;
    Ok(report)
}

/// Asks Windows for the log (events 100 and 101 of the Diagnostics-Performance log). Well under
/// a second.
pub fn read(env: &dyn Fn(&str) -> Option<String>) -> io::Result<BootReport> {
    crate::builtin::require_real_windows(env)?;
    let events = match fusionpc_win::read_events(
        "Microsoft-Windows-Diagnostics-Performance/Operational",
        "*[System[(EventID=100 or EventID=101)]]",
        300,
    ) {
        Ok(events) => events,
        // ERROR_EVT_CHANNEL_NOT_FOUND: a Windows without this log has no start-up times.
        Err(e) if e.raw_os_error() == Some(15007) => Vec::new(),
        // The kind stays, so a caller can tell a refusal (no administrator rights) apart.
        Err(e) => {
            return Err(io::Error::new(
                e.kind(),
                format!("Windows would not show the start-up log: {e}"),
            ));
        }
    };
    let rows: Vec<serde_json::Value> = events
        .iter()
        .map(|event| {
            serde_json::json!({
                "Id": event.id,
                "Time": event.time,
                "BootTime": event.named("BootTime"),
                "Name": event.named("Name"),
                "FriendlyName": event.named("FriendlyName"),
                "TotalTime": event.named("TotalTime"),
            })
        })
        .collect();
    parse(&serde_json::Value::Array(rows).to_string())
}

/// What Windows' own start-up log has said so far. Reading it takes a few seconds, so the page
/// opens first and fills the timings in when they arrive.
#[derive(Clone, Debug, Default)]
pub enum BootState {
    #[default]
    Reading,
    Ready(BootReport),
    /// Windows would not show the log; the page works without timings.
    Unavailable,
    /// Windows shows this log to administrators only, and FusionPC is not running as one.
    NeedsAdmin,
}

/// Asks Windows for the start-up log (a read-only query; nothing is changed).
pub fn read_state(elevated: bool) -> BootState {
    match read(&crate::scan::system_env) {
        // Without administrator rights Windows hands back an empty log instead of an error.
        Ok(report) if report.boots.is_empty() && report.slow.is_empty() && !elevated => {
            BootState::NeedsAdmin
        }
        Ok(report) => BootState::Ready(report),
        // Others get "Access is denied" instead (Windows 11 26200).
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && !elevated => {
            BootState::NeedsAdmin
        }
        Err(_) => BootState::Unavailable,
    }
}

/// Seconds Windows says this item added to the last starts, when it recorded any.
pub fn slowed_by(boot: &BootState, entry: &crate::startup::StartupEntry) -> Option<u64> {
    let BootState::Ready(report) = boot else {
        return None;
    };
    impact_of(report, &entry.name, &entry.command).map(|slow| slow.seconds)
}

/// The sentence under the title about how long Windows takes to start.
pub fn boot_line(boot: &BootState) -> String {
    match boot {
        BootState::Reading => "Reading Windows' start-up log…".to_string(),
        BootState::Unavailable => "Windows would not show how long it takes to start.".to_string(),
        BootState::NeedsAdmin => {
            "Windows shows start-up times to administrators only. Run FusionPC as administrator to see them."
                .to_string()
        }
        BootState::Ready(report) => match (report.latest(), report.average()) {
            (Some(last), Some(average)) => {
                format!(
                    "The last start took {} s; the average is {average} s.",
                    last.seconds
                )
            }
            _ => "Windows has not recorded a start yet.".to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"[
      {"Id":100,"Time":"2026-10-10T08:00:00.0000000+00:00","BootTime":"45210"},
      {"Id":100,"Time":"2026-10-17T08:05:00.0000000+00:00","BootTime":62000},
      {"Id":100,"Time":"2026-10-12T08:00:00.0000000+00:00","BootTime":"30500"},
      {"Id":101,"Time":"2026-10-17T08:05:00.0000000+00:00","Name":"Spotify.exe","FriendlyName":"Spotify","TotalTime":"12000"},
      {"Id":101,"Time":"2026-10-12T08:00:00.0000000+00:00","Name":"Spotify.exe","FriendlyName":"Spotify","TotalTime":"8000"},
      {"Id":101,"Time":"2026-10-12T08:00:00.0000000+00:00","Name":"OneDrive.exe","FriendlyName":"","TotalTime":"20000"},
      {"Id":101,"Name":"","TotalTime":"5"},
      {"Id":999}
    ]"#;

    #[test]
    fn starts_are_listed_newest_first_with_seconds_and_an_average() {
        let report = parse(JSON).expect("parses");
        let seconds: Vec<u64> = report.boots.iter().map(|b| b.seconds).collect();
        assert_eq!(seconds, [62, 30, 45]);
        assert_eq!(report.latest().map(|b| b.seconds), Some(62));
        assert_eq!(report.average(), Some(45));
    }

    #[test]
    fn slow_items_are_averaged_per_name_and_sorted_slowest_first() {
        let report = parse(JSON).expect("parses");
        let names: Vec<(&str, u64, u32)> = report
            .slow
            .iter()
            .map(|s| (s.name.as_str(), s.seconds, s.times))
            .collect();
        assert_eq!(names, [("OneDrive.exe", 20, 1), ("Spotify", 10, 2)]);
    }

    #[test]
    fn nothing_recorded_is_an_empty_report_and_garbage_is_an_error() {
        assert_eq!(parse("").expect("empty"), BootReport::default());
        assert!(BootReport::default().average().is_none());
        assert_eq!(
            parse(r#"{"Id":100,"Time":"2026-01-01T00:00:00Z","BootTime":1000}"#)
                .expect("single object")
                .boots
                .len(),
            1
        );
        assert!(parse("not json").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn this_pcs_start_up_log_is_read_without_powershell() {
        // Windows lets only some accounts read this log: either it reads, or it says so.
        if let Err(e) = read(&crate::scan::system_env) {
            assert!(e.to_string().contains("start-up log"), "{e}");
        }
        assert!(read(&|_| None).is_err(), "never without the real Windows");
    }

    #[test]
    fn a_startup_item_is_matched_to_windows_slow_start_record_by_name_or_program() {
        let report = BootReport {
            boots: Vec::new(),
            slow: vec![
                SlowItem {
                    name: "Spotify.exe".into(),
                    seconds: 12,
                    times: 3,
                },
                SlowItem {
                    name: "Microsoft OneDrive".into(),
                    seconds: 7,
                    times: 2,
                },
                SlowItem {
                    name: "".into(),
                    seconds: 99,
                    times: 1,
                },
            ],
        };
        let spotify = impact_of(
            &report,
            "Spotify",
            r#""C:\Users\me\AppData\Roaming\Spotify\Spotify.exe" --autostart"#,
        );
        assert_eq!(spotify.map(|s| s.seconds), Some(12));
        // By program even when the entry is named differently.
        let by_program = impact_of(&report, "Music", r"C:\Apps\spotify.exe");
        assert_eq!(by_program.map(|s| s.seconds), Some(12));
        let by_name = impact_of(
            &report,
            "microsoft onedrive",
            r#""C:\Program Files\OneDrive\OneDrive.exe" /background"#,
        );
        assert_eq!(by_name.map(|s| s.seconds), Some(7));
        assert!(impact_of(&report, "Zoom", r"C:\Zoom\zoom.exe").is_none());
        assert!(
            impact_of(&report, "", "").is_none(),
            "an unnamed item matches nothing"
        );
        assert_eq!(squash("Spot-ify.EXE"), "spotify");
    }
}
