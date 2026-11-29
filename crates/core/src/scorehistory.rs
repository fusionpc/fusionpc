//! Score history: one note a day of the health score, its five categories, free space, start time
//! and protections, so the Overview can say what changed since last week. Kept on this PC only in
//! `%APPDATA%\FusionPC\score-history.json`, the last 120 days. The file is a convenience: if it is
//! missing or damaged the history simply starts again.

use std::io;
use std::path::{Path, PathBuf};

use crate::describe::human;
use serde::{Deserialize, Serialize};

const MOST_DAYS: usize = 120;

/// One day's reading; a later reading on the same day replaces it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// Days since 1970 (see `fusionpc_core::dates::Date::days`).
    pub day: i64,
    pub score: u32,
    /// Points each category took off, in ring order; `None` while it was not measured.
    #[serde(default)]
    pub categories: Vec<Option<i32>>,
    /// Free bytes on the system drive.
    pub free: u64,
    /// Seconds the last start took, when Windows' log could be read.
    #[serde(default)]
    pub start: Option<u64>,
    #[serde(default)]
    pub protections_on: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    pub notes: Vec<Note>,
}

pub fn default_path() -> Option<PathBuf> {
    crate::appsettings::data_dir().map(|dir| dir.join("score-history.json"))
}

pub fn load(path: &Path) -> History {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Written in one step (a temporary file, then renamed), like the settings.
pub fn save(path: &Path, history: &History) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let text = serde_json::to_string(history).map_err(io::Error::other)?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)
}

impl History {
    /// Notes today's reading, replacing one from earlier today, and keeps the last 120 days.
    pub fn record(&mut self, note: Note) {
        self.notes.retain(|old| old.day != note.day);
        self.notes.push(note);
        self.notes.sort_by_key(|n| n.day);
        if self.notes.len() > MOST_DAYS {
            let extra = self.notes.len() - MOST_DAYS;
            self.notes.drain(..extra);
        }
    }

    /// The newest note from 7 to 13 days before `today`: "last week". Older notes do not count,
    /// so a PC left off for a month is not compared with a month ago as if it were last week.
    pub fn last_week(&self, today: i64) -> Option<&Note> {
        self.notes
            .iter()
            .rev()
            .find(|n| n.day <= today - 7 && n.day > today - 14)
    }
}

/// Whether a change is good news, bad news or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Better,
    Worse,
    Same,
}

/// One "since last week" line per tile; `None` where either week has no reading.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub health: Option<(String, Tone)>,
    pub free: Option<(String, Tone)>,
    pub start: Option<(String, Tone)>,
    pub protections: Option<(String, Tone)>,
}

fn tone(change: i64) -> Tone {
    match change {
        0 => Tone::Same,
        c if c > 0 => Tone::Better,
        _ => Tone::Worse,
    }
}

/// Free space moves a little all the time; less than this is "about the same".
const FREE_NOISE: u64 = 500 * 1024 * 1024;

pub fn changes(now: &Note, before: &Note) -> Changes {
    let health = {
        let change = i64::from(now.score) - i64::from(before.score);
        let words = match change {
            0 => "Same as last week".to_string(),
            c if c > 0 => format!("Up {c} since last week"),
            c => format!("Down {} since last week", -c),
        };
        Some((words, tone(change)))
    };
    let free = {
        let (more, amount) = if now.free >= before.free {
            (true, now.free - before.free)
        } else {
            (false, before.free - now.free)
        };
        Some(if amount < FREE_NOISE {
            ("About the same as last week".to_string(), Tone::Same)
        } else if more {
            (
                format!("{} more than last week", human(amount)),
                Tone::Better,
            )
        } else {
            (
                format!("{} less than last week", human(amount)),
                Tone::Worse,
            )
        })
    };
    let start = match (now.start, before.start) {
        (Some(now), Some(before)) => {
            let faster = i64::try_from(before).unwrap_or(0) - i64::try_from(now).unwrap_or(0);
            let words = match faster {
                0 => "Same as last week".to_string(),
                f if f > 0 => format!("{f} s faster than last week"),
                f => format!("{} s slower than last week", -f),
            };
            Some((words, tone(faster)))
        }
        _ => None,
    };
    let protections = match (now.protections_on, before.protections_on) {
        (Some(now), Some(before)) => {
            let change = i64::try_from(now).unwrap_or(0) - i64::try_from(before).unwrap_or(0);
            let words = match change {
                0 => "Same as last week".to_string(),
                c if c > 0 => format!("{c} more on than last week"),
                c => format!("{} fewer on than last week", -c),
            };
            Some((words, tone(change)))
        }
        _ => None,
    };
    Changes {
        health,
        free,
        start,
        protections,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn note(day: i64, score: u32) -> Note {
        Note {
            day,
            score,
            free: 50 * GIB,
            ..Note::default()
        }
    }

    #[test]
    fn one_note_a_day_and_only_the_last_120_days() {
        let mut history = History::default();
        history.record(note(10, 70));
        history.record(note(10, 75));
        assert_eq!(history.notes, vec![note(10, 75)]);
        for day in 11..200 {
            history.record(note(day, 80));
        }
        assert_eq!(history.notes.len(), 120);
        assert_eq!(history.notes[0].day, 80);
    }

    #[test]
    fn last_week_is_seven_to_thirteen_days_ago_and_never_older() {
        let mut history = History::default();
        history.record(note(100, 60));
        // Day 100 is 10 days before 110, so it is last week.
        assert_eq!(history.last_week(110).map(|n| n.day), Some(100));
        assert_eq!(history.last_week(105), None, "5 days is not a week yet");
        assert_eq!(history.last_week(120), None, "20 days is not last week");
        history.record(note(102, 65));
        assert_eq!(history.last_week(110).map(|n| n.day), Some(102));
    }

    #[test]
    fn changes_are_plain_words_with_good_and_bad_news_told_apart() {
        let before = Note {
            day: 0,
            score: 82,
            free: 60 * GIB,
            start: Some(52),
            protections_on: Some(6),
            ..Note::default()
        };
        let now = Note {
            day: 7,
            score: 88,
            free: 56 * GIB,
            start: Some(48),
            protections_on: Some(5),
            ..Note::default()
        };
        let c = changes(&now, &before);
        assert_eq!(
            c.health,
            Some(("Up 6 since last week".into(), Tone::Better))
        );
        assert_eq!(
            c.free,
            Some(("4.0 GB less than last week".into(), Tone::Worse))
        );
        assert_eq!(
            c.start,
            Some(("4 s faster than last week".into(), Tone::Better))
        );
        assert_eq!(
            c.protections,
            Some(("1 fewer on than last week".into(), Tone::Worse))
        );
    }

    #[test]
    fn small_moves_in_free_space_and_missing_readings_say_nothing_alarming() {
        let before = note(0, 80);
        let now = Note {
            free: before.free + 100 * 1024 * 1024,
            ..note(7, 80)
        };
        let c = changes(&now, &before);
        assert_eq!(c.health.map(|h| h.1), Some(Tone::Same));
        assert_eq!(c.free.map(|f| f.1), Some(Tone::Same));
        assert_eq!(c.start, None);
        assert_eq!(c.protections, None);
    }

    #[test]
    fn a_damaged_file_starts_the_history_again() {
        let dir = std::env::temp_dir().join(format!("fusionpc-history-{}", std::process::id()));
        let path = dir.join("score-history.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(load(&path), History::default());
        let mut history = History::default();
        history.record(note(3, 90));
        save(&path, &history).unwrap();
        assert_eq!(load(&path), history);
    }
}
