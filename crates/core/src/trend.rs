//! How fast each drive is filling up, from a small history of its free space.
//!
//! Each time the health check runs it notes the free space of every drive (one note per drive per
//! day, the last 120 days) in `%APPDATA%\FusionPC\space-history.json`. A drive that has lost a
//! meaningful amount over a few weeks gets a "days of room left" estimate. The estimate is a
//! straight line through the first and last note in the last 30 days, so it is a rough guide, and
//! it says nothing until there is at least a week of notes. The file is a convenience: if it is
//! missing or damaged the history simply starts again.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dates::Date;
use crate::disk::DiskUsage;

const MOST_DAYS: usize = 120;
const WINDOW_DAYS: i64 = 30;
const LEAST_SPAN_DAYS: i64 = 7;
/// Losing less than this over the window is noise, not a trend.
const LEAST_LOSS: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sample {
    /// Days since 1970 (see `Date::days`).
    pub day: i64,
    pub free: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    pub drives: BTreeMap<String, Vec<Sample>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Trend {
    pub root: String,
    /// Bytes of free space lost per day over the window.
    pub lost_per_day: u64,
    /// Days until the drive is full at that rate.
    pub days_left: i64,
    pub free: u64,
}

pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(base)
            .join("FusionPC")
            .join("space-history.json"),
    )
}

/// The saved history, or an empty one if there is none or it cannot be read.
pub fn load(path: &Path) -> History {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save(path: &Path, history: &History) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string(history).map_err(io::Error::other)?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path)
}

impl History {
    /// Notes today's free space (replacing an earlier note from today).
    pub fn record(&mut self, today: Date, drives: &[(String, DiskUsage)]) {
        let day = today.days();
        for (root, usage) in drives {
            if usage.total == 0 {
                continue;
            }
            let samples = self.drives.entry(root.clone()).or_default();
            samples.retain(|s| s.day != day);
            samples.push(Sample {
                day,
                free: usage.free,
                total: usage.total,
            });
            samples.sort_by_key(|s| s.day);
            if samples.len() > MOST_DAYS {
                let extra = samples.len() - MOST_DAYS;
                samples.drain(..extra);
            }
        }
    }

    /// Drives that are filling up, fastest first.
    pub fn trends(&self, today: Date) -> Vec<Trend> {
        let now = today.days();
        let mut found: Vec<Trend> = Vec::new();
        for (root, samples) in &self.drives {
            let recent: Vec<&Sample> = samples
                .iter()
                .filter(|s| s.day > now - WINDOW_DAYS && s.day <= now)
                .collect();
            let (Some(first), Some(last)) = (recent.first(), recent.last()) else {
                continue;
            };
            let span = last.day - first.day;
            if span < LEAST_SPAN_DAYS || first.free <= last.free {
                continue;
            }
            let lost = first.free - last.free;
            if lost < LEAST_LOSS {
                continue;
            }
            let per_day = lost / u64::try_from(span).unwrap_or(1);
            if per_day == 0 {
                continue;
            }
            found.push(Trend {
                root: root.clone(),
                lost_per_day: per_day,
                days_left: i64::try_from(last.free / per_day).unwrap_or(i64::MAX),
                free: last.free,
            });
        }
        found.sort_by_key(|t| t.days_left);
        found
    }
}

/// Notes today's free space in the history file and returns the drives that are filling up. A
/// history that cannot be saved still gives an answer from what was loaded.
pub fn update(path: &Path, today: Date, drives: &[(String, DiskUsage)]) -> Vec<Trend> {
    let mut history = load(path);
    history.record(today, drives);
    let _ = save(path, &history);
    history.trends(today)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    const GB: u64 = 1 << 30;

    fn day(n: i64) -> Date {
        Date::from_days(Date::new(2026, 10, 1).expect("date").days() + n)
    }

    fn drive(free_gb: u64) -> Vec<(String, DiskUsage)> {
        vec![("C:\\".to_string(), DiskUsage::new(500 * GB, free_gb * GB))]
    }

    #[test]
    fn a_drive_losing_space_gets_an_estimate_only_after_a_week_of_notes() {
        let mut history = History::default();
        history.record(day(0), &drive(100));
        history.record(day(3), &drive(94));
        assert!(history.trends(day(3)).is_empty(), "too soon to say");
        history.record(day(10), &drive(80));
        let trends = history.trends(day(10));
        assert_eq!(trends.len(), 1);
        // Lost 20 GB over 10 days: 2 GB a day, 40 days of room.
        assert_eq!(trends[0].lost_per_day, 2 * GB);
        assert_eq!(trends[0].days_left, 40);
        assert_eq!(trends[0].root, "C:\\");
    }

    #[test]
    fn a_stable_or_growing_drive_and_tiny_changes_say_nothing() {
        let mut history = History::default();
        history.record(day(0), &drive(100));
        history.record(day(10), &drive(100));
        assert!(history.trends(day(10)).is_empty());
        let mut grew = History::default();
        grew.record(day(0), &drive(100));
        grew.record(day(10), &drive(150));
        assert!(grew.trends(day(10)).is_empty());
        let mut tiny = History::default();
        tiny.record(
            day(0),
            &[("C:\\".into(), DiskUsage::new(500 * GB, 100 * GB))],
        );
        tiny.record(
            day(10),
            &[("C:\\".into(), DiskUsage::new(500 * GB, 100 * GB - 1000))],
        );
        assert!(tiny.trends(day(10)).is_empty(), "under 1 GB is noise");
    }

    #[test]
    fn old_notes_are_ignored_one_note_a_day_is_kept_and_the_history_is_trimmed() {
        let mut history = History::default();
        history.record(day(0), &drive(300));
        history.record(day(60), &drive(200));
        history.record(day(70), &drive(190));
        // The note from day 0 is outside the 30-day window, so only 60 to 70 counts.
        let trends = history.trends(day(70));
        assert_eq!(trends[0].lost_per_day, GB);
        history.record(day(70), &drive(150));
        assert_eq!(
            history.drives["C:\\"].len(),
            3,
            "the second note for a day replaces the first"
        );
        for n in 0..200 {
            history.record(day(100 + n), &drive(100));
        }
        assert_eq!(history.drives["C:\\"].len(), MOST_DAYS);
        assert!(history.record_is_sorted());
    }

    impl History {
        fn record_is_sorted(&self) -> bool {
            self.drives
                .values()
                .all(|s| s.windows(2).all(|w| w[0].day < w[1].day))
        }
    }

    #[test]
    fn the_history_survives_a_save_and_a_damaged_file_starts_again() {
        let dir = TempDir::new();
        let path = dir.path().join("FusionPC").join("space-history.json");
        let first = update(&path, day(0), &drive(100));
        assert!(first.is_empty());
        let loaded = load(&path);
        assert_eq!(loaded.drives["C:\\"].len(), 1);
        std::fs::write(&path, "{ broken").expect("write");
        assert_eq!(load(&path), History::default());
        let again = update(&path, day(1), &drive(99));
        assert!(again.is_empty());
        assert_eq!(load(&path).drives["C:\\"].len(), 1);
    }

    #[test]
    fn drives_with_no_size_are_skipped() {
        let mut history = History::default();
        history.record(day(0), &[("A:\\".into(), DiskUsage::new(0, 0))]);
        assert!(history.drives.is_empty());
    }
}
