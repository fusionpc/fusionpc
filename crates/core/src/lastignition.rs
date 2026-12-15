//! The last ignition: what it changed, the PC just before it and after it, and one way to put it
//! back. Kept on this PC only in `%APPDATA%\FusionPC\last-ignition.json`; the next Ignite replaces it.
//!
//! "Before" is read the moment Ignite starts: the score, free space on the system drive, how many
//! apps start with Windows, and Windows' own record of the last start. "After" is the first full
//! check once Ignite is done; the start time after is the first start Windows records after the
//! one noted before, so it appears after the next restart.
//!
//! Putting it back goes through the same core actions as the pages (undo and audit included):
//! each startup app is switched on again, the power plan it switched from is used again, each
//! service starts as it did before, and the hibernation file is switched on again. Removed junk and program updates cannot be put back, and the
//! question says so.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::describe::{human, plural};
use crate::ignite::{Fix, Ground};
use crate::startup::StartupEntry;

/// What the Overview measures before and after.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measure {
    /// The health score, once a full check had finished.
    pub score: Option<u32>,
    /// Free bytes on the system drive.
    pub free: Option<u64>,
    /// Apps that start with Windows, switched on.
    pub startup_on: Option<usize>,
}

/// A start of Windows, as its log writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    /// When it finished (ISO 8601), which tells one start from the next.
    pub when: String,
    pub seconds: u64,
}

/// One step Ignite carried out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Done {
    Cleaned {
        bytes: u64,
    },
    Startup {
        entry: StartupEntry,
    },
    /// The power plan it switched from (its id and name) and to.
    Power {
        from: String,
        from_name: String,
        to_name: String,
    },
    /// The Windows services it let wait, by service name.
    Services {
        names: Vec<String>,
    },
    Updated {
        names: Vec<String>,
    },
    /// The hibernation file switched off, freeing this much.
    Hibernation {
        bytes: u64,
    },
}

impl Done {
    /// Whether putting the ignition back can undo this step.
    pub fn can_put_back(&self) -> bool {
        matches!(
            self,
            Done::Startup { .. }
                | Done::Power { .. }
                | Done::Services { .. }
                | Done::Hibernation { .. }
        )
    }
}

/// The last ignition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// When it ran, in seconds since 1970.
    pub at: u64,
    pub before: Measure,
    /// The first full check after it; `None` until then.
    #[serde(default)]
    pub after: Option<Measure>,
    /// Windows' last start before it, when the log could be read.
    #[serde(default)]
    pub start_before: Option<Start>,
    /// Seconds the first start after it took; `None` until Windows has started again.
    #[serde(default)]
    pub start_after: Option<u64>,
    pub done: Vec<Done>,
    /// When it was put back, in seconds since 1970: once every step that can be is back.
    #[serde(default)]
    pub put_back: Option<u64>,
    /// The steps already put back, so a later Put back retries only those that failed. A
    /// services step lists only the services that are back.
    #[serde(default)]
    pub restored: Vec<Done>,
}

pub fn default_path() -> Option<PathBuf> {
    crate::appsettings::data_dir().map(|dir| dir.join("last-ignition.json"))
}

/// The record, or `None` when there is none or it is damaged (it is only a convenience; the
/// pages and Activity still put each change back).
pub fn load(path: &Path) -> Option<Record> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

/// Written in one step (a temporary file, then renamed), like the settings.
pub fn save(path: &Path, record: &Record) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let text = serde_json::to_string_pretty(record).map_err(io::Error::other)?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)
}

/// Keeps what a page noted after the ignition (the first full check after it and the first start)
/// in the record at `path` without writing over what another program saved meanwhile, such as a
/// Put back from the command line: the kept record is read again and only those notes go into it.
/// Nothing is written when the kept record is another ignition. Returns the record now kept.
pub fn save_notes(path: &Path, page: &Record) -> io::Result<Record> {
    let Some(mut kept) = load(path) else {
        save(path, page)?;
        return Ok(page.clone());
    };
    if kept.at != page.at {
        return Ok(kept);
    }
    let mut changed = false;
    if kept.after.is_none() && page.after.is_some() {
        kept.after = page.after.clone();
        changed = true;
    }
    if kept.start_after.is_none() && page.start_after.is_some() {
        kept.start_after = page.start_after;
        changed = true;
    }
    if changed {
        save(path, &kept)?;
    }
    Ok(kept)
}

/// What a step that went well did, from what Ignite acted on; `None` for a step that failed or
/// whose ground is gone. Of the program updates, those that went through, if any.
pub fn done_of(fix: &Fix, ground: &Ground, outcome: &Result<String, String>) -> Option<Done> {
    // Some updates may go through when others fail: those that did are what was done.
    if let Fix::Updates(list) = fix {
        let said = match outcome {
            Ok(said) | Err(said) => said,
        };
        let names = crate::ignite::updated_names(list, said);
        return (!names.is_empty()).then_some(Done::Updated { names });
    }
    outcome.as_ref().ok()?;
    Some(match fix {
        Fix::Clean { bytes, .. } => Done::Cleaned { bytes: *bytes },
        Fix::Startup { index, .. } => Done::Startup {
            entry: ground.slow.get(*index)?.entry.clone(),
        },
        Fix::Power { from, to, .. } => Done::Power {
            from: ground.plans.iter().find(|plan| plan.active)?.guid.clone(),
            from_name: from.clone(),
            to_name: to.clone(),
        },
        Fix::Services(list) => Done::Services {
            names: list.iter().map(|(name, _)| (*name).to_string()).collect(),
        },
        Fix::Hibernation { bytes, .. } => Done::Hibernation { bytes: *bytes },
        Fix::Updates(_) => return None,
    })
}

/// Takes in the first start after the ignition: the newest start Windows records, once it is not the
/// one noted before. Returns whether the record changed.
pub fn note_start(record: &mut Record, newest: Option<&Start>) -> bool {
    let (Some(before), Some(newest)) = (&record.start_before, newest) else {
        return false;
    };
    if record.start_after.is_some() || newest.when == before.when {
        return false;
    }
    record.start_after = Some(newest.seconds);
    true
}

/// One line of the comparison: what, before, after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: &'static str,
    pub before: String,
    pub after: String,
}

/// Before and after, for what was measured before; what is not measured yet says when it will be.
pub fn rows(record: &Record) -> Vec<Row> {
    let after = record.after.as_ref();
    let later = || "Measuring\u{2026}".to_string();
    let mut rows = Vec::new();
    if let Some(start) = &record.start_before {
        rows.push(Row {
            label: "Start time",
            before: format!("{} s", start.seconds),
            after: record.start_after.map_or_else(
                || "After the next restart".to_string(),
                |seconds| format!("{seconds} s"),
            ),
        });
    }
    if let Some(free) = record.before.free {
        rows.push(Row {
            label: "Free space",
            before: human(free),
            after: after.and_then(|a| a.free).map_or_else(later, human),
        });
    }
    if let Some(on) = record.before.startup_on {
        rows.push(Row {
            label: "Apps starting with Windows",
            before: on.to_string(),
            after: after
                .and_then(|a| a.startup_on)
                .map_or_else(later, |n| n.to_string()),
        });
    }
    if let Some(score) = record.before.score {
        rows.push(Row {
            label: "Score",
            before: score.to_string(),
            after: after
                .and_then(|a| a.score)
                .map_or_else(later, |n| n.to_string()),
        });
    }
    rows
}

/// What it did, in one line: "Removed 1.2 GB of junk, stopped 2 apps starting with Windows and
/// switched to High performance."
pub fn summary(record: &Record) -> String {
    let mut parts = Vec::new();
    let apps = record
        .done
        .iter()
        .filter(|done| matches!(done, Done::Startup { .. }))
        .count();
    for done in &record.done {
        match done {
            Done::Cleaned { bytes } => parts.push(format!("removed {} of junk", human(*bytes))),
            Done::Power { to_name, .. } => parts.push(format!("switched to {to_name}")),
            Done::Services { names } => parts.push(format!(
                "let {} wait until needed",
                plural(names.len(), "Windows service", "Windows services")
            )),
            Done::Updated { names } => parts.push(format!(
                "updated {}",
                plural(names.len(), "program", "programs")
            )),
            Done::Hibernation { bytes } => parts.push(format!(
                "freed {} by switching off the hibernation file",
                human(*bytes)
            )),
            Done::Startup { .. } => {}
        }
    }
    if apps > 0 {
        parts.insert(
            usize::from(matches!(record.done.first(), Some(Done::Cleaned { .. }))),
            format!(
                "stopped {} starting with Windows",
                plural(apps, "app", "apps")
            ),
        );
    }
    let line = match parts.split_last() {
        None => return "It changed nothing.".to_string(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    };
    let mut chars = line.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// When something happened, in local time: "Today at 14:05", "Yesterday at 09:30" or the date.
/// `offset` is the local time's distance from UTC in seconds.
pub fn when(time: u64, now: u64, offset: i64) -> String {
    let day = crate::activity::local_day(time, offset);
    let today = crate::activity::local_day(now, offset);
    let text = crate::audit::time_text(time, offset);
    let clock = text.rsplit(' ').next().unwrap_or(&text);
    format!("{} at {clock}", crate::activity::day_label(day, today))
}

/// Whether there is anything left to put back.
pub fn can_put_back(record: &Record) -> bool {
    record.put_back.is_none() && !left_to_put_back(record).is_empty()
}

/// The steps that can be put back and are not back yet; of a services step, the services not
/// back yet.
pub fn left_to_put_back(record: &Record) -> Vec<Done> {
    let back_services: Vec<&String> = record
        .restored
        .iter()
        .filter_map(|done| match done {
            Done::Services { names } => Some(names),
            _ => None,
        })
        .flatten()
        .collect();
    record
        .done
        .iter()
        .filter(|done| done.can_put_back())
        .filter_map(|done| match done {
            Done::Services { names } => {
                let names: Vec<String> = names
                    .iter()
                    .filter(|name| !back_services.contains(name))
                    .cloned()
                    .collect();
                (!names.is_empty()).then_some(Done::Services { names })
            }
            other => (!record.restored.contains(other)).then(|| other.clone()),
        })
        .collect()
}

/// What putting it back will do, a line per step, for the question.
pub fn put_back_lines(record: &Record) -> Vec<String> {
    left_to_put_back(record)
        .iter()
        .filter_map(|done| match done {
            Done::Startup { entry } => Some(format!("Let {} start with Windows again", entry.name)),
            Done::Power { from_name, .. } => Some(format!("Use the {from_name} power plan again")),
            Done::Services { names } => Some(format!(
                "Let {} start as before, from the next restart",
                names
                    .iter()
                    .map(|name| crate::tuning::find(name).map_or(name.as_str(), |c| c.display))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            Done::Hibernation { .. } => Some("Switch the hibernation file back on".to_string()),
            Done::Cleaned { .. } | Done::Updated { .. } => None,
        })
        .collect()
}

/// What stays as it is, said under the question.
pub fn stays(record: &Record) -> Vec<&'static str> {
    let mut lines = Vec::new();
    if record
        .done
        .iter()
        .any(|done| matches!(done, Done::Cleaned { .. }))
    {
        lines.push("The junk it removed is gone for good.");
    }
    if record
        .done
        .iter()
        .any(|done| matches!(done, Done::Updated { .. }))
    {
        lines.push("Program updates stay.");
    }
    lines
}

/// The changes putting it back makes, so tests can stand in for Windows.
pub trait PutBack {
    fn startup_on(&self, entry: &StartupEntry) -> Result<(), String>;
    fn power_plan(&self, guid: &str) -> Result<(), String>;
    fn service(&self, name: &str) -> Result<(), String>;
    fn hibernation_on(&self) -> Result<(), String>;
}

/// Puts back what is left to put back, step by step, and says how each went. Each step that went
/// well is noted as restored; the record is marked put back once nothing is left, so a step that
/// failed (each says why) can be tried again later, and each page still offers its own way back.
pub fn put_back(
    record: &mut Record,
    now: u64,
    windows: &dyn PutBack,
) -> Vec<Result<String, String>> {
    let mut said = Vec::new();
    for done in left_to_put_back(record) {
        let before = said.len();
        let mut back_services = Vec::new();
        match &done {
            Done::Startup { entry } => said.push(
                windows
                    .startup_on(entry)
                    .map(|()| format!("{} starts with Windows again.", entry.name))
                    .map_err(|why| format!("{} could not be switched back on: {why}", entry.name)),
            ),
            Done::Power {
                from, from_name, ..
            } => said.push(
                windows
                    .power_plan(from)
                    .map(|()| format!("Using {from_name} again."))
                    .map_err(|why| format!("The power plan could not be put back: {why}")),
            ),
            Done::Services { names } => {
                for name in names {
                    let display = crate::tuning::find(name).map_or(name.as_str(), |c| c.display);
                    let outcome = windows.service(name);
                    if outcome.is_ok() {
                        back_services.push(name.clone());
                    }
                    said.push(
                        outcome
                            .map(|()| format!("{display} starts as it did before."))
                            .map_err(|why| format!("{display} could not be put back: {why}")),
                    );
                }
            }
            Done::Hibernation { .. } => said.push(
                windows
                    .hibernation_on()
                    .map(|()| "The hibernation file is on again.".to_string())
                    .map_err(|why| format!("The hibernation file could not be switched on: {why}")),
            ),
            Done::Cleaned { .. } | Done::Updated { .. } => {}
        }
        match done {
            Done::Services { .. } if !back_services.is_empty() => {
                record.restored.push(Done::Services {
                    names: back_services,
                });
            }
            Done::Services { .. } => {}
            other => {
                if said
                    .get(before..)
                    .is_some_and(|new| new.iter().all(Result::is_ok))
                {
                    record.restored.push(other);
                }
            }
        }
    }
    if left_to_put_back(record).is_empty() {
        record.put_back = Some(now);
    }
    said
}

/// Windows itself, through the pages' own actions.
pub struct SystemPutBack;

impl PutBack for SystemPutBack {
    fn startup_on(&self, entry: &StartupEntry) -> Result<(), String> {
        crate::startup::set_enabled(
            &crate::registry::SystemRegistry,
            entry,
            true,
            std::time::SystemTime::now(),
        )
        .map_err(|e| e.to_string())
    }

    fn power_plan(&self, guid: &str) -> Result<(), String> {
        let dir = crate::appsettings::data_dir().ok_or("there is no folder to keep the undo in")?;
        let runner = crate::process::SystemRunner {
            env: &crate::scan::system_env,
        };
        crate::power::set_active(&runner, &crate::scan::system_env, guid, &dir)
            .map_err(|e| e.to_string())
    }

    fn service(&self, name: &str) -> Result<(), String> {
        let name = crate::tuning::find(name)
            .ok_or("that service is not on the reviewed list")?
            .name;
        crate::bgpage::apply(&crate::bgpage::Change::Suggested(name, false)).map(|_| ())
    }

    fn hibernation_on(&self) -> Result<(), String> {
        crate::spacepage::switch_reserve(crate::spacepage::Reserve::Hibernation, true).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn entry(name: &str) -> StartupEntry {
        StartupEntry {
            name: name.into(),
            command: format!(r"C:\{name}.exe"),
            source: crate::startup::Source::UserRegistry,
            enabled: true,
        }
    }

    fn record() -> Record {
        Record {
            at: 1_000,
            before: Measure {
                score: Some(71),
                free: Some(10 << 30),
                startup_on: Some(9),
            },
            after: None,
            start_before: Some(Start {
                when: "2026-11-19T08:00:00".into(),
                seconds: 48,
            }),
            start_after: None,
            done: vec![
                Done::Cleaned { bytes: 2 << 30 },
                Done::Startup {
                    entry: entry("Teams"),
                },
                Done::Power {
                    from: "381b4222-f694-41f0-9685-ff5bb260df2e".into(),
                    from_name: "Balanced".into(),
                    to_name: "High performance".into(),
                },
                Done::Services {
                    names: vec!["MapsBroker".into()],
                },
            ],
            put_back: None,
            restored: Vec::new(),
        }
    }

    #[test]
    fn the_record_is_kept_and_read_back() {
        let dir = crate::testutil::TempDir::new();
        let path = dir.path().join("FusionPC").join("last-ignition.json");
        save(&path, &record()).unwrap();
        assert_eq!(load(&path), Some(record()));
        std::fs::write(&path, "{ damaged").unwrap();
        assert_eq!(load(&path), None);
    }

    #[test]
    fn only_the_steps_that_went_well_are_noted_with_what_puts_them_back() {
        let ground = Ground {
            slow: vec![crate::readings::SlowApp {
                entry: entry("Teams"),
                seconds: 7,
            }],
            plans: vec![crate::power::Plan {
                guid: "balanced-id".into(),
                name: "Balanced".into(),
                active: true,
            }],
            ..Ground::default()
        };
        let startup = Fix::Startup {
            index: 0,
            name: "Teams".into(),
            seconds: 7,
        };
        assert_eq!(
            done_of(&startup, &ground, &Ok(String::new())),
            Some(Done::Startup {
                entry: entry("Teams")
            })
        );
        assert_eq!(done_of(&startup, &ground, &Err("no".into())), None);
        let power = Fix::Power {
            index: 1,
            from: "Balanced".into(),
            to: "High performance".into(),
            why: "",
        };
        assert_eq!(
            done_of(&power, &ground, &Ok(String::new())),
            Some(Done::Power {
                from: "balanced-id".into(),
                from_name: "Balanced".into(),
                to_name: "High performance".into(),
            })
        );
        // A startup app no longer in the list cannot be noted.
        let gone = Fix::Startup {
            index: 5,
            name: "Gone".into(),
            seconds: 3,
        };
        assert_eq!(done_of(&gone, &ground, &Ok(String::new())), None);
    }

    #[test]
    fn only_the_programs_that_updated_are_noted() {
        let update = |name: &str| crate::updater::Update {
            id: format!("{name}.Id"),
            name: name.into(),
            version: "1".into(),
            available: "2".into(),
            source: "winget".into(),
        };
        let updates = Fix::Updates(vec![update("Rust"), update("Git")]);
        let ground = Ground::default();
        let some =
            Err("Updated 1 program; 1 could not be.\nRust could not be updated: busy".into());
        assert_eq!(
            done_of(&updates, &ground, &some),
            Some(Done::Updated {
                names: vec!["Git".into()]
            })
        );
        let none = Err(
            "No program could be updated.\nRust could not be updated: busy\nGit could not be updated: busy"
                .into(),
        );
        assert_eq!(done_of(&updates, &ground, &none), None);
        assert_eq!(
            done_of(&updates, &ground, &Ok("Updated 2 programs.".into())),
            Some(Done::Updated {
                names: vec!["Rust".into(), "Git".into()]
            })
        );
    }

    #[test]
    fn the_start_after_is_the_first_new_start_windows_records() {
        let mut kept = record();
        let same = Start {
            when: "2026-11-19T08:00:00".into(),
            seconds: 48,
        };
        assert!(!note_start(&mut kept, Some(&same)));
        assert_eq!(rows(&kept)[0].after, "After the next restart");
        let next = Start {
            when: "2026-11-20T08:00:00".into(),
            seconds: 31,
        };
        assert!(note_start(&mut kept, Some(&next)));
        let later = Start {
            when: "2026-11-21T08:00:00".into(),
            seconds: 60,
        };
        assert!(
            !note_start(&mut kept, Some(&later)),
            "the first start stays"
        );
        assert_eq!(rows(&kept)[0].after, "31 s");
    }

    #[test]
    fn before_and_after_are_shown_for_what_was_measured() {
        let mut kept = record();
        kept.before.score = None;
        let shown = rows(&kept);
        let labels: Vec<_> = shown.iter().map(|row| row.label).collect();
        assert_eq!(
            labels,
            ["Start time", "Free space", "Apps starting with Windows"]
        );
        assert_eq!(shown[1].after, "Measuring\u{2026}");
        kept.after = Some(Measure {
            score: Some(80),
            free: Some(12 << 30),
            startup_on: Some(8),
        });
        assert_eq!(rows(&kept)[2].after, "8");
    }

    #[test]
    fn the_time_is_said_from_today() {
        let noon = 20_000 * 86_400 + 12 * 3_600 + 5 * 60;
        assert_eq!(when(noon, noon + 60, 0), "Today at 12:05");
        assert_eq!(when(noon, noon + 86_400, 0), "Yesterday at 12:05");
        assert_eq!(when(noon, noon, 3_600), "Today at 13:05");
    }

    #[test]
    fn the_summary_says_what_it_did() {
        assert_eq!(
            summary(&record()),
            format!(
                "Removed {} of junk, stopped 1 app starting with Windows, switched to High \
                 performance and let 1 Windows service wait until needed.",
                human(2 << 30)
            )
        );
        let mut none = record();
        none.done.clear();
        assert_eq!(summary(&none), "It changed nothing.");
    }

    struct Fake {
        calls: RefCell<Vec<String>>,
        fail_power: bool,
    }

    impl PutBack for Fake {
        fn startup_on(&self, entry: &StartupEntry) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push(format!("startup {}", entry.name));
            Ok(())
        }
        fn power_plan(&self, guid: &str) -> Result<(), String> {
            self.calls.borrow_mut().push(format!("power {guid}"));
            if self.fail_power {
                Err("no such plan".into())
            } else {
                Ok(())
            }
        }
        fn service(&self, name: &str) -> Result<(), String> {
            self.calls.borrow_mut().push(format!("service {name}"));
            Ok(())
        }
        fn hibernation_on(&self) -> Result<(), String> {
            self.calls.borrow_mut().push("hibernation on".into());
            Ok(())
        }
    }

    #[test]
    fn the_hibernation_file_is_noted_said_and_switched_on_again() {
        let fix = Fix::Hibernation {
            bytes: 6 << 30,
            drive: "C:".into(),
        };
        let ground = Ground::default();
        assert_eq!(done_of(&fix, &ground, &Err("no".into())), None);
        let done = done_of(&fix, &ground, &Ok(String::new())).expect("noted");
        assert_eq!(done, Done::Hibernation { bytes: 6 << 30 });
        let mut kept = Record {
            done: vec![done],
            ..record()
        };
        assert_eq!(
            summary(&kept),
            "Freed 6.0 GB by switching off the hibernation file."
        );
        assert!(can_put_back(&kept));
        assert_eq!(
            put_back_lines(&kept),
            ["Switch the hibernation file back on"]
        );
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
            fail_power: false,
        };
        let said = put_back(&mut kept, 2_000, &fake);
        assert_eq!(fake.calls.into_inner(), ["hibernation on"]);
        assert_eq!(said, [Ok("The hibernation file is on again.".to_string())]);
        // The record keeps it across a restart of FusionPC.
        let dir = crate::testutil::TempDir::new();
        let path = dir.path().join("last-ignition.json");
        save(&path, &kept).unwrap();
        assert_eq!(load(&path), Some(kept));
    }

    #[test]
    fn putting_it_back_undoes_each_step_that_can_be_and_says_how_it_went() {
        let mut kept = record();
        assert!(can_put_back(&kept));
        assert_eq!(put_back_lines(&kept).len(), 3);
        assert_eq!(stays(&kept), ["The junk it removed is gone for good."]);
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
            fail_power: true,
        };
        let said = put_back(&mut kept, 2_000, &fake);
        assert_eq!(
            fake.calls.into_inner(),
            [
                "startup Teams",
                "power 381b4222-f694-41f0-9685-ff5bb260df2e",
                "service MapsBroker"
            ]
        );
        assert_eq!(said.len(), 3);
        assert_eq!(
            said[1],
            Err("The power plan could not be put back: no such plan".into())
        );
        // The power plan failed: only it is left, and only it is tried again.
        assert_eq!(kept.put_back, None);
        assert!(can_put_back(&kept), "the failed step can be tried again");
        assert_eq!(put_back_lines(&kept), ["Use the Balanced power plan again"]);
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
            fail_power: false,
        };
        let said = put_back(&mut kept, 3_000, &fake);
        assert_eq!(
            fake.calls.into_inner(),
            ["power 381b4222-f694-41f0-9685-ff5bb260df2e"]
        );
        assert_eq!(said.len(), 1);
        assert_eq!(kept.put_back, Some(3_000));
        assert!(!can_put_back(&kept), "everything is back");
    }

    #[test]
    fn a_page_s_notes_never_write_over_a_put_back_saved_meanwhile() {
        let dir = crate::testutil::TempDir::new();
        let path = dir.path().join("last-ignition.json");
        let page_copy = record();
        save(&path, &page_copy).unwrap();
        // The command line puts it back while the app still holds its older copy.
        let mut cli = load(&path).unwrap();
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
            fail_power: false,
        };
        put_back(&mut cli, 2_000, &fake);
        save(&path, &cli).unwrap();
        // The app then notes its first check after the ignition.
        let measure = Measure {
            score: Some(90),
            free: Some(50),
            startup_on: Some(3),
        };
        let noted = Record {
            after: Some(measure.clone()),
            ..page_copy
        };
        let kept = save_notes(&path, &noted).unwrap();
        let on_disk = load(&path).unwrap();
        assert_eq!(on_disk, kept);
        assert_eq!(on_disk.put_back, Some(2_000), "the put back stays");
        assert_eq!(on_disk.restored, cli.restored);
        assert_eq!(on_disk.after, Some(measure), "the note went in");
        // A different ignition on disk is left as it is.
        let other = Record { at: 99, ..record() };
        save(&path, &other).unwrap();
        assert_eq!(save_notes(&path, &noted).unwrap(), other);
        assert_eq!(load(&path), Some(other));
    }

    #[test]
    fn a_record_without_restored_steps_still_loads() {
        let dir = crate::testutil::TempDir::new();
        let path = dir.path().join("last-ignition.json");
        let mut text = serde_json::to_value(record()).unwrap();
        text.as_object_mut().unwrap().remove("restored");
        std::fs::write(&path, text.to_string()).unwrap();
        assert_eq!(load(&path), Some(record()));
    }

    #[test]
    fn an_ignition_of_only_junk_and_updates_has_nothing_to_put_back() {
        let mut kept = record();
        kept.done = vec![
            Done::Cleaned { bytes: 1 },
            Done::Updated {
                names: vec!["Git".into()],
            },
        ];
        assert!(!can_put_back(&kept));
        assert_eq!(stays(&kept).len(), 2);
    }
}
