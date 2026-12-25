//! A settings file: which optimizations are on, saved so the same set can be switched on again,
//! on this PC after a reinstall or on another one.
//!
//! The file names optimizations by their catalog id and holds nothing else of the PC: no values,
//! no paths, no names. Loading looks every id up in today's catalog, so a file can only ask for
//! what FusionPC already knows how to switch, and undo. Loading only switches on: what the file
//! does not name is left as it is (Windows defaults, in [`crate::bundles`], switches everything
//! off). Nothing changes until the review has been shown and confirmed.

use std::io::{self, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::bundles::{self, Plan};
use crate::dates::Date;
use crate::registry::Registry;
use crate::tweaks::{self, State};

/// What the file says it is, so another program's JSON is not mistaken for one.
pub const KIND: &str = "fusionpc-optimizations";
/// The format this FusionPC writes and reads. A file from a newer one is refused.
pub const FORMAT: u32 = 1;
/// A settings file is a list of short ids: anything larger is not one.
pub const MAX_BYTES: u64 = 64 * 1024;
/// More ids than the catalog could ever hold are not read.
const MAX_IDS: usize = 2000;
/// The file extension the pickers offer.
pub const EXTENSION: &str = "fusionpc.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsFile {
    pub kind: String,
    pub format: u32,
    /// The FusionPC version that saved it.
    #[serde(default)]
    pub saved_by: String,
    /// The Windows build it was saved on, when known.
    #[serde(default)]
    pub windows_build: Option<u32>,
    /// The day it was saved, `YYYY-MM-DD`.
    #[serde(default)]
    pub saved_on: String,
    /// The ids of the optimizations that were on.
    #[serde(default)]
    pub optimizations: Vec<String>,
}

/// The file for the optimizations that are fully on, and how many were only partly on (left out:
/// switching one on from a file would change more than was set here).
pub fn current(
    states: impl Iterator<Item = (&'static str, State)>,
    build: Option<u32>,
    today: Date,
) -> (SettingsFile, usize) {
    let mut partly = 0;
    let mut optimizations = Vec::new();
    for (id, state) in states {
        match state {
            State::On => optimizations.push(id.to_string()),
            State::Partly => partly += 1,
            State::Off => {}
        }
    }
    let file = SettingsFile {
        kind: KIND.to_string(),
        format: FORMAT,
        saved_by: env!("CARGO_PKG_VERSION").to_string(),
        windows_build: build,
        saved_on: today.to_string(),
        optimizations,
    };
    (file, partly)
}

/// Reads a settings file's text. Says plainly why one is refused.
pub fn parse(bytes: &[u8]) -> Result<SettingsFile, String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(too_big());
    }
    let not_one = || "This is not a FusionPC settings file.".to_string();
    let text = std::str::from_utf8(bytes).map_err(|_| not_one())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // The kind and format first, so a newer file is told apart from a damaged one.
    #[derive(Deserialize)]
    struct Head {
        kind: String,
        format: u32,
    }
    let head: Head = serde_json::from_str(text).map_err(|_| not_one())?;
    if head.kind != KIND {
        return Err(not_one());
    }
    if head.format > FORMAT {
        return Err(
            "This settings file comes from a newer FusionPC. Update FusionPC to load it."
                .to_string(),
        );
    }
    let file: SettingsFile = serde_json::from_str(text).map_err(|_| {
        "This settings file is damaged: its list of optimizations cannot be read.".to_string()
    })?;
    if file.optimizations.len() > MAX_IDS {
        return Err(too_big());
    }
    Ok(file)
}

fn too_big() -> String {
    "This file is too big to be a FusionPC settings file.".to_string()
}

/// Reads a settings file from disk, refusing a large one before reading it.
pub fn read(path: &Path) -> Result<SettingsFile, String> {
    let cannot = |e: io::Error| format!("The file cannot be read: {e}.");
    let file = std::fs::File::open(path).map_err(cannot)?;
    let mut bytes = Vec::new();
    // One byte past the limit tells a file that is too big from one that is just big enough.
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(cannot)?;
    parse(&bytes)
}

/// Writes the file. `replace` (the person agreed to replace what is there): written in one step,
/// a new temporary file renamed over it, so a crash never leaves half a file. Otherwise the file
/// is made new, and one that appeared meanwhile is never replaced.
pub fn write(path: &Path, file: &SettingsFile, replace: bool) -> io::Result<()> {
    let text = serde_json::to_string_pretty(file).map_err(io::Error::other)? + "\n";
    let create = |at: &Path| {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(at)?
            .write_all(text.as_bytes())
    };
    if !replace {
        return create(path);
    }
    // A name no other file has: an existing one is never written over by mistake.
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(".{}.tmp", std::process::id()));
    let temp = std::path::PathBuf::from(temp);
    create(&temp)?;
    std::fs::rename(&temp, path)
}

/// What loading a file would do on this PC, each id in one place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Review {
    /// What would switch on, and what fits this PC but is left alone and why.
    pub plan: Plan,
    /// Names already on: nothing to do.
    pub already_on: Vec<&'static str>,
    /// Names not made for this version of Windows.
    pub other_windows: Vec<&'static str>,
    /// Ids this FusionPC does not know (removed, renamed, or from a newer one), as shown.
    pub unknown: Vec<String>,
}

impl Review {
    /// Whether confirming would change anything.
    pub fn changes_anything(&self) -> bool {
        !self.plan.change.is_empty()
    }

    /// The review as lines to read, grouped by what will happen.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let mut group = |title: &str, items: Vec<String>| {
            if !items.is_empty() {
                lines.push(format!("{title} ({}):", items.len()));
                lines.extend(items.into_iter().map(|item| format!("  {item}")));
            }
        };
        group(
            "Will switch on",
            self.plan.names.iter().map(|n| n.to_string()).collect(),
        );
        group(
            "Already on",
            self.already_on.iter().map(|n| n.to_string()).collect(),
        );
        group(
            "Left alone",
            self.plan
                .skip
                .iter()
                .map(|(name, why)| format!("{name}: {why}"))
                .collect(),
        );
        group(
            "Not for this version of Windows",
            self.other_windows.iter().map(|n| n.to_string()).collect(),
        );
        group("Not in this version of FusionPC", self.unknown.clone());
        lines
    }
}

/// Sorts every id of the file into the review. A repeated id counts once.
pub fn review(
    file: &SettingsFile,
    reg: &dyn Registry,
    build: Option<u32>,
    elevated: bool,
) -> Review {
    let mut review = Review::default();
    let mut seen = std::collections::HashSet::new();
    let mut to_switch = Vec::new();
    let machine_only = crate::elevation::current().machine_only();
    for id in &file.optimizations {
        if !seen.insert(id.as_str()) {
            continue;
        }
        let Some(tweak) = tweaks::find(id) else {
            review.unknown.push(shown(id));
            continue;
        };
        // Run as another account, a setting of the person's own is that account's: whether it is
        // on there says nothing, and the plan leaves it alone with the reason.
        let elsewhere = machine_only
            && tweak
                .changes
                .iter()
                .any(|c| c.hive == crate::registry::Hive::CurrentUser);
        if !tweak.fits(build) {
            review.other_windows.push(tweak.name);
        } else if elsewhere {
            to_switch.push(tweak);
        } else if tweaks::state(reg, tweak) == State::On {
            review.already_on.push(tweak.name);
        } else {
            to_switch.push(tweak);
        }
    }
    review.plan = bundles::plan_switch_on(to_switch, reg, elevated);
    review
}

/// An id from the file as it can be shown: ids are short and plain, so anything else is not
/// printed as it is.
fn shown(id: &str) -> String {
    let plain = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if plain {
        id.to_string()
    } else {
        "(a name FusionPC cannot read)".to_string()
    }
}

/// Switches on what the review planned, each one saving what it replaces first.
pub fn load(review: &Review, reg: &dyn Registry, undo_dir: &Path) -> bundles::Outcome {
    bundles::run(&review.plan, bundles::Action::Apply, reg, undo_dir)
}

/// The sentence shown after a file was loaded.
pub fn summary(outcome: &bundles::Outcome) -> String {
    bundles::summary_named("Settings file", outcome)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use proptest::prelude::*;

    use crate::registry::fake::FakeRegistry;

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fusionpc-settings-file-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("scratch folder");
        dir
    }

    fn today() -> Date {
        Date::new(2026, 12, 21).expect("a real day")
    }

    fn file_of(ids: &[&str]) -> SettingsFile {
        SettingsFile {
            kind: KIND.to_string(),
            format: FORMAT,
            saved_by: "0.4.0".to_string(),
            windows_build: Some(26200),
            saved_on: "2026-12-21".to_string(),
            optimizations: ids.iter().map(|id| id.to_string()).collect(),
        }
    }

    #[test]
    fn only_what_is_fully_on_is_saved_and_partly_on_is_counted() {
        let states = [
            ("taskbar-no-badges", State::On),
            ("no-sign-in-blur", State::Partly),
            ("classic-context-menu", State::Off),
        ];
        let (file, partly) = current(states.into_iter(), Some(26200), today());
        assert_eq!(file.optimizations, ["taskbar-no-badges"]);
        assert_eq!(partly, 1);
        assert_eq!(file.kind, KIND);
        assert_eq!(file.format, FORMAT);
        assert_eq!(file.saved_on, "2026-12-21");
        assert_eq!(file.windows_build, Some(26200));
    }

    #[test]
    fn a_saved_file_reads_back_the_same() {
        let dir = scratch("round-trip");
        let path = dir.join("mine.fusionpc.json");
        let file = file_of(&["taskbar-no-badges", "no-sign-in-blur"]);
        write(&path, &file, false).expect("written");
        assert_eq!(read(&path), Ok(file.clone()));
        // Not asked to replace it: what is there stays.
        let other = file_of(&["hide-task-view"]);
        let refused = write(&path, &other, false).expect_err("already there");
        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(read(&path), Ok(file));
        // Asked to: replaced in one step, and a file with the old temporary name is untouched.
        let bystander = dir.join("mine.fusionpc.json.tmp");
        std::fs::write(&bystander, "someone else's").expect("written");
        write(&path, &other, true).expect("replaced");
        assert_eq!(read(&path), Ok(other));
        assert_eq!(
            std::fs::read_to_string(&bystander).expect("kept"),
            "someone else's"
        );
        let names: Vec<String> = std::fs::read_dir(&dir)
            .expect("listed")
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names.len(), 2, "no temporary file left behind: {names:?}");
    }

    #[test]
    fn files_that_are_not_settings_files_are_refused_plainly() {
        let not_one = Err("This is not a FusionPC settings file.".to_string());
        assert_eq!(parse(b""), not_one);
        assert_eq!(parse(b"\xff\xfe"), not_one);
        assert_eq!(parse(b"{\"settings\": []}"), not_one);
        assert_eq!(
            parse(br#"{"kind": "something-else", "format": 1, "optimizations": []}"#),
            not_one
        );
        assert!(
            parse(br#"{"kind": "fusionpc-optimizations", "format": 2, "optimizations": []}"#)
                .expect_err("a newer format")
                .contains("newer FusionPC")
        );
        assert!(
            parse(br#"{"kind": "fusionpc-optimizations", "format": 1, "optimizations": "all"}"#)
                .expect_err("a damaged list")
                .contains("damaged")
        );
        let big = vec![b' '; usize::try_from(MAX_BYTES).expect("small") + 1];
        assert!(parse(&big).expect_err("too big").contains("too big"));
    }

    #[test]
    fn an_older_or_partial_file_still_reads() {
        // Only the kind and format are needed; a missing list is an empty one, and fields this
        // FusionPC does not know are passed over.
        let file = parse(
            "\u{feff}{\"kind\": \"fusionpc-optimizations\", \"format\": 1, \"extra\": true}"
                .as_bytes(),
        )
        .expect("read");
        assert!(file.optimizations.is_empty());
        assert_eq!(file.windows_build, None);
    }

    #[test]
    fn a_file_too_big_on_disk_is_refused_before_it_is_read_whole() {
        let dir = scratch("too-big");
        let path = dir.join("big.fusionpc.json");
        std::fs::write(&path, vec![b' '; 200 * 1024]).expect("written");
        assert!(read(&path).expect_err("too big").contains("too big"));
    }

    #[test]
    fn the_review_puts_each_id_in_one_place() {
        let reg = FakeRegistry::default();
        let undo = scratch("review");
        let on = tweaks::find("taskbar-no-badges").expect("in the catalog");
        tweaks::apply(&reg, on, &undo).expect("switched on");
        let file = file_of(&[
            "taskbar-no-badges",              // already on
            "hide-task-view",                 // will switch on
            "hide-task-view",                 // repeated: once
            "no-sign-in-blur",                // needs administrator rights
            "hide-explorer-home-and-gallery", // build 22621 and up
            "gone-since-0-3",                 // not in the catalog
            "Bad\u{7}Name",                   // not shown as it is
        ]);
        let review = review(&file, &reg, Some(19045), false);
        assert_eq!(review.already_on, ["No badges on taskbar buttons"]);
        assert_eq!(review.plan.change, ["hide-task-view"]);
        assert_eq!(
            review.plan.skip,
            [(
                "No blur on the sign-in screen",
                "needs administrator rights".into()
            )]
        );
        assert_eq!(
            review.other_windows,
            ["Hide Home and Gallery in File Explorer"]
        );
        assert_eq!(
            review.unknown,
            ["gone-since-0-3", "(a name FusionPC cannot read)"]
        );
        assert!(review.changes_anything());
        let lines = review.lines();
        assert_eq!(
            lines.first().map(String::as_str),
            Some("Will switch on (1):")
        );
        assert!(lines.contains(&"Not in this version of FusionPC (2):".to_string()));
    }

    #[test]
    fn loading_switches_on_only_what_the_review_planned_and_nothing_off() {
        let reg = FakeRegistry::default();
        let undo = scratch("load");
        let kept = tweaks::find("classic-context-menu").expect("in the catalog");
        tweaks::apply(&reg, kept, &undo).expect("switched on");
        let file = file_of(&["taskbar-no-flashing", "no-sign-in-blur"]);
        let review = review(&file, &reg, Some(26200), false);
        let outcome = load(&review, &reg, &undo);
        assert_eq!(outcome.changed, 1);
        let state = |id| tweaks::state(&reg, tweaks::find(id).expect("in the catalog"));
        assert_eq!(state("taskbar-no-flashing"), State::On);
        assert_eq!(state("no-sign-in-blur"), State::Off, "needs administrator");
        assert_eq!(
            state("classic-context-menu"),
            State::On,
            "not in the file, kept"
        );
        assert_eq!(summary(&outcome), "Settings file: 1 changed.");
    }

    proptest! {
        #[test]
        fn reading_any_bytes_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
            let _ = parse(&bytes);
        }

        #[test]
        fn reading_any_list_of_ids_never_panics(ids in proptest::collection::vec(".{0,80}", 0..20)) {
            let file = SettingsFile { optimizations: ids, ..file_of(&[]) };
            let text = serde_json::to_string(&file).expect("serialised");
            let back = parse(text.as_bytes()).expect("a settings file");
            let reg = FakeRegistry::default();
            let review = review(&back, &reg, Some(26200), false);
            for id in review.unknown {
                prop_assert!(!id.chars().any(char::is_control));
            }
        }
    }
}
