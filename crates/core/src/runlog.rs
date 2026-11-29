//! The cleaning history: one line per cleaning run, kept on this PC only.
//!
//! The file is `runs.jsonl` in FusionPC's folder. Each line says when a run happened, how much it
//! freed and what each rule did. Nothing leaves the PC. The history feeds "last cleaned" in the
//! Health Check and "typically frees" in the review, and it can be cleared.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::clean::{CleanReport, Status};
use crate::execute::{RunOutcome, RunStatus};

/// How many runs are kept; older ones are dropped when the file is trimmed.
pub const KEEP_RUNS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleTotal {
    pub id: String,
    pub freed: u64,
    pub files: u64,
    /// Items that failed or partly failed.
    pub failed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    /// Seconds since 1970.
    pub time: u64,
    /// Where it was started: `app`, `cli` or `care`.
    pub source: String,
    pub dry_run: bool,
    pub cancelled: bool,
    pub freed: u64,
    pub rules: Vec<RuleTotal>,
    /// Command rules (like cleaning the component store) that ran, and how many failed.
    pub commands_run: u32,
    pub commands_failed: u32,
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Summarises a finished run.
pub fn from_report(
    report: &CleanReport,
    runs: &[RunOutcome],
    source: &str,
    now: SystemTime,
) -> Run {
    let mut rules: BTreeMap<&str, RuleTotal> = BTreeMap::new();
    for outcome in &report.outcomes {
        let entry = rules
            .entry(outcome.rule_id.as_str())
            .or_insert_with(|| RuleTotal {
                id: outcome.rule_id.clone(),
                freed: 0,
                files: 0,
                failed: 0,
            });
        entry.freed += outcome.freed;
        entry.files += outcome.files_removed;
        if matches!(outcome.status, Status::Failed(_) | Status::Partial) {
            entry.failed += 1;
        }
    }
    let ran = |r: &&RunOutcome| {
        matches!(
            r.status,
            RunStatus::Succeeded | RunStatus::Failed(_) | RunStatus::RestorePointFailed(_)
        )
    };
    Run {
        time: seconds(now),
        source: source.to_string(),
        dry_run: report.dry_run,
        cancelled: report.cancelled,
        freed: report.freed(),
        rules: rules
            .into_values()
            .filter(|r| r.freed > 0 || r.failed > 0 || r.files > 0)
            .collect(),
        commands_run: u32::try_from(runs.iter().filter(ran).count()).unwrap_or(u32::MAX),
        commands_failed: u32::try_from(
            runs.iter()
                .filter(|r| {
                    matches!(
                        r.status,
                        RunStatus::Failed(_) | RunStatus::RestorePointFailed(_)
                    )
                })
                .count(),
        )
        .unwrap_or(u32::MAX),
    }
}

/// `%APPDATA%\FusionPC\runs.jsonl`, if `APPDATA` is known.
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("FusionPC").join("runs.jsonl"))
}

/// Adds a run to the end of the file (created if missing), and trims it when it grows long.
pub fn append(path: &Path, run: &Run) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let line = serde_json::to_string(run).map_err(io::Error::other)?;
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")?;
    file.flush()?;
    drop(file);
    // Only a file that has grown (about 250 runs) is worth reading back to see whether to trim.
    if fs::metadata(path)?.len() < 40_000 {
        return Ok(());
    }
    let (runs, _) = load(path)?;
    if runs.len() > KEEP_RUNS + 50 {
        let keep = &runs[runs.len() - KEEP_RUNS..];
        let text: String = keep
            .iter()
            .filter_map(|r| serde_json::to_string(r).ok())
            .map(|l| l + "\n")
            .collect();
        let temporary = path.with_extension("jsonl.tmp");
        fs::write(&temporary, text)?;
        fs::rename(&temporary, path)?;
    }
    Ok(())
}

/// Every run, oldest first, and how many damaged lines were skipped. No file means no runs.
pub fn load(path: &Path) -> io::Result<(Vec<Run>, usize)> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(e) => return Err(e),
    };
    let mut runs = Vec::new();
    let mut skipped = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str::<Run>(line) {
            Ok(run) => runs.push(run),
            Err(_) => skipped += 1,
        }
    }
    Ok((runs, skipped))
}

/// Deletes the history file.
pub fn clear(path: &Path) -> io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let outcome = crate::delete::delete_path(path, &std::sync::atomic::AtomicBool::new(false))?;
    if outcome.root_removed {
        Ok(())
    } else {
        Err(io::Error::other("the history file could not be deleted"))
    }
}

/// When something was last really cleaned (a dry run does not count), in seconds since 1970.
pub fn last_cleaned(runs: &[Run]) -> Option<u64> {
    runs.iter()
        .filter(|r| !r.dry_run && !r.cancelled && (r.freed > 0 || r.commands_run > 0))
        .map(|r| r.time)
        .max()
}

/// Days from `then` (seconds since 1970) to `now`.
pub fn days_since(then: u64, now: SystemTime) -> i64 {
    i64::try_from(seconds(now).saturating_sub(then) / 86_400).unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RuleHistory {
    /// When it last freed something.
    pub last: u64,
    /// What it freed that time.
    pub last_freed: u64,
    /// The middle of what it freed in its last five runs that freed anything.
    pub typical: u64,
}

/// Per rule: when it last freed space and what it usually frees.
pub fn per_rule(runs: &[Run]) -> BTreeMap<String, RuleHistory> {
    let mut grouped: BTreeMap<&str, Vec<(u64, u64)>> = BTreeMap::new();
    for run in runs.iter().filter(|r| !r.dry_run) {
        for rule in run.rules.iter().filter(|r| r.freed > 0) {
            grouped
                .entry(&rule.id)
                .or_default()
                .push((run.time, rule.freed));
        }
    }
    grouped
        .into_iter()
        .filter_map(|(id, mut list)| {
            list.sort_unstable();
            let (last, last_freed) = *list.last()?;
            let mut recent: Vec<u64> = list.iter().rev().take(5).map(|(_, f)| *f).collect();
            recent.sort_unstable();
            Some((
                id.to_string(),
                RuleHistory {
                    last,
                    last_freed,
                    typical: recent[recent.len() / 2],
                },
            ))
        })
        .collect()
}

/// Who started a run, in words.
pub fn source(run: &Run) -> &'static str {
    match run.source.as_str() {
        "care" => "Automatic",
        "cli" => "Command line",
        _ => "By you",
    }
}

/// The rules' own names from the catalog, so a run reads "Temporary files" and not an id.
pub fn rule_names() -> std::collections::BTreeMap<String, String> {
    crate::default_catalog()
        .map(|catalog| {
            catalog
                .rules
                .into_iter()
                .map(|rule| (rule.id, rule.name))
                .collect()
        })
        .unwrap_or_default()
}

/// The line under a run: its three biggest parts.
pub fn parts_line(run: &Run, names: &std::collections::BTreeMap<String, String>) -> String {
    let mut parts: Vec<_> = run.rules.iter().filter(|r| r.freed > 0).collect();
    parts.sort_by_key(|r| std::cmp::Reverse(r.freed));
    let mut words: Vec<String> = parts
        .iter()
        .take(3)
        .map(|r| {
            let name = names.get(&r.id).map_or(r.id.as_str(), String::as_str);
            format!("{name} {}", crate::describe::human(r.freed))
        })
        .collect();
    if parts.len() > 3 {
        words.push(format!("and {} more", parts.len() - 3));
    }
    if words.is_empty() {
        "Nothing needed removing".to_string()
    } else {
        words.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clean::ItemOutcome;
    use crate::testutil::TempDir;
    use std::time::Duration;

    fn run(time: u64, dry: bool, rules: &[(&str, u64)]) -> Run {
        Run {
            time,
            source: "app".into(),
            dry_run: dry,
            cancelled: false,
            freed: rules.iter().map(|(_, f)| f).sum(),
            rules: rules
                .iter()
                .map(|(id, freed)| RuleTotal {
                    id: (*id).into(),
                    freed: *freed,
                    files: 1,
                    failed: 0,
                })
                .collect(),
            commands_run: 0,
            commands_failed: 0,
        }
    }

    #[test]
    fn runs_are_appended_one_per_line_and_read_back_oldest_first() {
        let dir = TempDir::new();
        let file = dir.path().join("runs.jsonl");
        assert_eq!(load(&file).expect("none yet"), (Vec::new(), 0));
        append(&file, &run(100, false, &[("temp", 50)])).expect("first");
        append(&file, &run(200, false, &[("temp", 70)])).expect("second");
        let (runs, skipped) = load(&file).expect("load");
        assert_eq!((runs.len(), skipped), (2, 0));
        assert_eq!(runs[0].time, 100);
        assert_eq!(fs::read_to_string(&file).expect("read").lines().count(), 2);
    }

    #[test]
    fn a_damaged_line_is_skipped_and_counted_not_fatal() {
        let dir = TempDir::new();
        let file = dir.path().join("runs.jsonl");
        append(&file, &run(100, false, &[("temp", 50)])).expect("append");
        let mut text = fs::read_to_string(&file).expect("read");
        text.push_str("{ torn\n");
        fs::write(&file, text).expect("write");
        append(&file, &run(300, false, &[("temp", 1)])).expect("append after damage");
        let (runs, skipped) = load(&file).expect("load");
        assert_eq!((runs.len(), skipped), (2, 1));
    }

    #[test]
    fn last_cleaned_ignores_dry_runs_and_cancelled_or_empty_ones() {
        let mut empty = run(500, false, &[]);
        empty.freed = 0;
        let mut cancelled = run(600, false, &[("a", 5)]);
        cancelled.cancelled = true;
        let runs = vec![
            run(100, false, &[("a", 5)]),
            run(400, true, &[("a", 9)]),
            empty,
            cancelled,
        ];
        assert_eq!(last_cleaned(&runs), Some(100));
        assert_eq!(last_cleaned(&[]), None);
        let day = SystemTime::UNIX_EPOCH + Duration::from_secs(100 + 3 * 86_400 + 5);
        assert_eq!(days_since(100, day), 3);
    }

    #[test]
    fn per_rule_history_gives_the_last_time_and_a_typical_amount() {
        let runs = vec![
            run(10, false, &[("temp", 100)]),
            run(20, false, &[("temp", 300), ("cache", 40)]),
            run(30, true, &[("temp", 9_999)]),
            run(40, false, &[("temp", 200)]),
        ];
        let map = per_rule(&runs);
        assert_eq!(
            map["temp"],
            RuleHistory {
                last: 40,
                last_freed: 200,
                typical: 200
            }
        );
        assert_eq!(map["cache"].typical, 40);
        assert!(!map.contains_key("nothing"));
    }

    #[test]
    fn a_long_history_is_trimmed_to_the_newest_runs() {
        let dir = TempDir::new();
        let file = dir.path().join("runs.jsonl");
        let many: String = (0..KEEP_RUNS as u64 + 60)
            .filter_map(|t| serde_json::to_string(&run(t, false, &[("a", 1)])).ok())
            .map(|l| {
                l + "
"
            })
            .collect();
        fs::write(&file, many).expect("write");
        append(&file, &run(9_999, false, &[("a", 1)])).expect("append");
        let (runs, _) = load(&file).expect("load");
        assert_eq!(runs.len(), KEEP_RUNS);
        assert_eq!(
            runs.last().expect("last").time,
            9_999,
            "the newest are kept"
        );
        assert_eq!(runs[0].time, 61, "the oldest are dropped");
    }

    #[test]
    fn clearing_deletes_the_file_and_is_fine_when_there_is_none() {
        let dir = TempDir::new();
        let file = dir.path().join("runs.jsonl");
        clear(&file).expect("nothing to clear");
        append(&file, &run(1, false, &[("a", 1)])).expect("append");
        clear(&file).expect("cleared");
        assert!(!file.exists());
    }

    #[test]
    fn a_report_is_summarised_per_rule_and_dry_runs_are_marked() {
        let outcome = |rule: &str, freed, files, status| ItemOutcome {
            rule_id: rule.into(),
            path: PathBuf::from("x"),
            status,
            freed,
            files_removed: files,
            failures: Vec::new(),
            failures_total: 0,
        };
        let report = CleanReport {
            outcomes: vec![
                outcome("temp", 10, 2, Status::Cleaned),
                outcome("temp", 5, 1, Status::Cleaned),
                outcome("cache", 0, 0, Status::AlreadyGone),
            ],
            dry_run: false,
            cancelled: false,
            services_not_restarted: Vec::new(),
        };
        let made = from_report(&report, &[], "cli", UNIX_EPOCH + Duration::from_secs(7));
        assert_eq!(made.freed, 15);
        assert_eq!(
            made.rules,
            vec![RuleTotal {
                id: "temp".into(),
                freed: 15,
                files: 3,
                failed: 0
            }]
        );
        assert_eq!(
            (made.time, made.source.as_str(), made.dry_run),
            (7, "cli", false)
        );
    }

    mod hostile_history {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(64))]

            /// A history file with any content is read as far as it makes sense, never panics,
            /// and appending to it keeps what was readable.
            #[test]
            fn any_content_loads_without_panicking_and_appending_keeps_the_good_lines(
                junk in ".{0,200}"
            ) {
                let dir = TempDir::new();
                let file = dir.path().join("runs.jsonl");
                let good = serde_json::to_string(&run(7, false, &[("a", 1)])).expect("json");
                fs::write(&file, format!("{good}\n{junk}\n")).expect("write");
                let (before, _) = load(&file).expect("loads");
                prop_assert!(!before.is_empty());
                append(&file, &run(8, false, &[("a", 2)])).expect("appends");
                let (after, _) = load(&file).expect("loads again");
                prop_assert!(after.len() > before.len());
            }
        }
    }

    const GB: u64 = 1024 * 1024 * 1024;

    fn ui_run(time: u64, source: &str, rules: &[(&str, u64)]) -> Run {
        Run {
            time,
            source: source.into(),
            dry_run: false,
            cancelled: false,
            freed: rules.iter().map(|r| r.1).sum(),
            rules: rules
                .iter()
                .map(|(id, freed)| crate::runlog::RuleTotal {
                    id: (*id).into(),
                    freed: *freed,
                    files: 1,
                    failed: 0,
                })
                .collect(),
            commands_run: 0,
            commands_failed: 0,
        }
    }

    #[test]
    fn a_run_names_its_three_biggest_parts() {
        let names: std::collections::BTreeMap<String, String> =
            [("temp".to_string(), "Temporary files".to_string())].into();
        let r = ui_run(
            0,
            "app",
            &[
                ("a", GB),
                ("temp", 3 * GB),
                ("b", 2 * GB),
                ("c", 1),
                ("zero", 0),
            ],
        );
        assert_eq!(
            parts_line(&r, &names),
            "Temporary files 3.0 GB · b 2.0 GB · a 1.0 GB · and 1 more"
        );
        assert_eq!(
            parts_line(&ui_run(0, "app", &[]), &names),
            "Nothing needed removing"
        );
    }

    #[test]
    fn who_started_it_is_said_in_words() {
        assert_eq!(source(&ui_run(0, "care", &[])), "Automatic");
        assert_eq!(source(&ui_run(0, "cli", &[])), "Command line");
        assert_eq!(source(&ui_run(0, "app", &[])), "By you");
    }
}
