//! What the Activity page shows: the audit log ([`crate::audit`]) and the cleaning history
//! ([`crate::runlog`]) as one timeline, newest first, in words.
//!
//! A clean is one item, with the file removals it made folded into it; other runs of one action
//! close together (a bundle setting twelve values) are one item too, so the timeline reads as what
//! was done rather than as every file and value. Programs that only read are left out.

use std::path::Path;

use crate::audit::{Entry, Kind};
use crate::runlog::Run;

/// How long before a clean's end its removals can have started, so they fold into it.
const CLEAN_SPAN: u64 = 3600;
/// Entries of one action this close to each other are one item.
const GROUP_GAP: u64 = 120;
/// From this many entries on, close ones are one item.
const GROUP_FROM: usize = 3;

/// Which items to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    #[default]
    All,
    Cleans,
    Settings,
    Programs,
    Files,
}

impl Show {
    pub const ALL: [Show; 5] = [
        Show::All,
        Show::Cleans,
        Show::Settings,
        Show::Programs,
        Show::Files,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Show::All => "Everything",
            Show::Cleans => "Cleans",
            Show::Settings => "Settings changed",
            Show::Programs => "Programs run",
            Show::Files => "Files removed",
        }
    }

    fn keeps(self, item: &Item) -> bool {
        match (self, item) {
            (Show::All, _) | (Show::Cleans, Item::Clean { .. }) => true,
            (Show::Cleans, _) | (_, Item::Clean { .. }) => false,
            (show, Item::Done { entries }) => {
                let kind = entries.first().map(|e| e.kind);
                kind == Some(match show {
                    Show::Settings => Kind::Registry,
                    Show::Programs => Kind::Program,
                    _ => Kind::File,
                })
            }
        }
    }
}

/// One line of the timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// A clean, from the cleaning history, with the audit lines of the removals it made.
    Clean { run: Run, removals: Vec<Entry> },
    /// One thing done, or several runs of one action close together, oldest first.
    Done { entries: Vec<Entry> },
}

impl Item {
    /// When it happened (the latest moment of it), seconds since 1970.
    pub fn time(&self) -> u64 {
        match self {
            Item::Clean { run, .. } => run.time,
            Item::Done { entries } => entries.last().map_or(0, |e| e.time),
        }
    }

    /// How many of its parts failed.
    pub fn failed(&self) -> usize {
        match self {
            Item::Clean { run, removals } => {
                removals.iter().filter(|e| !e.ok).count() + run.commands_failed as usize
            }
            Item::Done { entries } => entries.iter().filter(|e| !e.ok).count(),
        }
    }

    /// Whether any part ran with administrator rights.
    pub fn elevated(&self) -> bool {
        match self {
            Item::Clean { removals, .. } => removals.iter().any(|e| e.elevated),
            Item::Done { entries } => entries.iter().any(|e| e.elevated),
        }
    }

    /// The line that says what was done, in words.
    pub fn title(&self) -> String {
        match self {
            Item::Clean { run, .. } if run.freed == 0 => "Cleaned: nothing needed removing".into(),
            Item::Clean { run, .. } => {
                format!("Cleaned {}", crate::describe::human(run.freed))
            }
            Item::Done { entries } => match entries.as_slice() {
                [] => String::new(),
                [one] => one_title(one),
                [first, ..] => many_title(first, entries.len()),
            },
        }
    }
}

/// The last part of a path or registry key, which names it.
fn last_part(target: &str) -> &str {
    target
        .rsplit(['\\', '/'])
        .find(|p| !p.is_empty())
        .unwrap_or(target)
}

/// A program's command line without the folder it runs from: `winget upgrade --id Git.Git`.
pub fn short_command(command: &str) -> String {
    // The program's own path ends at ".exe"; what follows are its arguments.
    let lower = command.to_lowercase();
    match lower.find(".exe") {
        Some(end) => {
            let program = Path::new(&command[..end + 4])
                .file_stem()
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
            format!("{program}{}", &command[end + 4..])
        }
        None => command.to_string(),
    }
}

/// What a program run did, when FusionPC knows the program: winget's install, update and
/// uninstall, with the package. `None` for any other program.
fn program_deed(entry: &Entry) -> Option<(&'static str, String)> {
    // What FusionPC records itself: WinGet installs and updates, uninstallers, Windows apps.
    match entry.action.as_str() {
        "install" => return Some(("Installed", entry.target.clone())),
        "update" => return Some(("Updated", entry.target.clone())),
        "uninstall" => return Some(("Started the uninstaller of", entry.target.clone())),
        "remove app" => return Some(("Removed the app", entry.target.clone())),
        _ => {}
    }
    let command = short_command(&entry.target);
    let mut words = command.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("winget") {
        return None;
    }
    let verb = match words.next()? {
        "install" => "Installed",
        "upgrade" => "Updated",
        "uninstall" => "Uninstalled",
        _ => return None,
    };
    let package = command
        .split_whitespace()
        .skip_while(|w| *w != "--id")
        .nth(1)?
        .to_string();
    Some((verb, package))
}

/// What a part of an item names in its detail line: a program by its package or command line
/// without its folder, anything else by its full path or key.
pub fn part_name(entry: &Entry) -> String {
    if let Some(done) = own_action(entry) {
        return done;
    }
    match (entry.kind, program_deed(entry)) {
        (Kind::Program, Some((_, package))) => package,
        (Kind::Program, None) => short_command(&entry.target),
        _ => entry.target.clone(),
    }
}

/// Two entries are the same action for grouping: same kind and action and, for programs, the
/// same deed (a run of updates is not grouped with an install).
fn same_action(a: &Entry, b: &Entry) -> bool {
    a.kind == b.kind
        && a.action == b.action
        && program_deed(a).map(|d| d.0) == program_deed(b).map(|d| d.0)
}

/// Whether the entry is one of FusionPC's own actions (run in-process, so it has no exit code).
pub fn is_own_action(entry: &Entry) -> bool {
    entry.kind == Kind::Program && own_rest(&entry.target).is_some()
}

/// What follows the app's name in one of its own actions.
fn own_rest(target: &str) -> Option<&str> {
    target.strip_prefix("fusionpc ")
}

/// A FusionPC action (`fusionpc service stop wuauserv`) in plain words.
fn own_action(entry: &Entry) -> Option<String> {
    let rest = own_rest(&entry.target)?;
    let args: Vec<&str> = rest.split_whitespace().collect();
    // Names with spaces (Disk Cleanup handlers, tasks) were joined by spaces in the log.
    crate::builtin::describe(&args).or_else(|| match args.as_slice() {
        ["disk-cleanup", ..] => Some(format!("Cleaned {}", args[1..].join(" "))),
        [first, ..] => Some(
            format!("FusionPC: {first} {}", args[1..].join(" "))
                .trim()
                .to_string(),
        ),
        [] => None,
    })
}

/// "Could not stop the wuauserv service" from "Stopped the wuauserv service": the action's
/// first word back to its plain form. One it does not know keeps the old "Could not: ..." form.
fn could_not(done: &str) -> String {
    const PLAIN: [(&str, &str); 21] = [
        ("Added", "add"),
        ("Backed", "back"),
        ("Cleaned", "clean"),
        ("Cleared", "clear"),
        ("Emptied", "empty"),
        ("Installed", "install"),
        ("Let", "let"),
        ("Made", "make"),
        ("Put", "put"),
        ("Ran", "run"),
        ("Removed", "remove"),
        ("Scheduled", "schedule"),
        ("Set", "set"),
        ("Started", "start"),
        ("Stopped", "stop"),
        ("Switched", "switch"),
        ("Turned", "turn"),
        ("Uninstalled", "uninstall"),
        ("Updated", "update"),
        ("Wiped", "wipe"),
        ("Changed", "change"),
    ];
    let (first, rest) = done.split_once(' ').unwrap_or((done, ""));
    match PLAIN.iter().find(|(past, _)| *past == first) {
        Some((_, plain)) => format!("Could not {plain} {rest}").trim_end().to_string(),
        None => format!("Could not: {}", done.to_lowercase()),
    }
}

fn one_title(entry: &Entry) -> String {
    // Stopped by the person: neither done nor something that could not be done.
    if let Some(drive) = own_rest(&entry.target).and_then(|r| r.strip_prefix("wipe-free-space "))
        && entry
            .error
            .as_deref()
            .is_some_and(|why| why.contains(crate::wipe::STOPPED))
    {
        return format!("Stopped wiping the free space of {drive}");
    }
    if let Some(done) = own_action(entry) {
        return if entry.ok { done } else { could_not(&done) };
    }
    match (entry.kind, entry.action.as_str()) {
        (Kind::Registry, "set value") => {
            format!("Changed the setting {}", last_part(&entry.target))
        }
        (Kind::Registry, "delete value") => {
            format!("Removed the setting {}", last_part(&entry.target))
        }
        (Kind::Registry, "delete key") => {
            format!("Removed the settings key {}", last_part(&entry.target))
        }
        (Kind::Program, "start repair") => format!("Started: {}", entry.target),
        (Kind::Program, "finish repair") if entry.ok => format!("Finished: {}", entry.target),
        (Kind::Program, "finish repair") => format!("Did not finish: {}", entry.target),
        (Kind::Program, "pause repair") => {
            format!("Waiting for a restart to finish: {}", entry.target)
        }
        (Kind::Program, _) => match program_deed(entry) {
            Some((verb, package)) => format!("{verb} {package}"),
            None => format!("Ran {}", short_command(&entry.target)),
        },
        (Kind::File, "move to Recycle Bin") => {
            format!("Moved {} to the Recycle Bin", last_part(&entry.target))
        }
        (Kind::File, "remove at restart") => {
            format!("Set {} to be removed at restart", last_part(&entry.target))
        }
        (Kind::File, _) => format!("Removed {}", last_part(&entry.target)),
        (Kind::Registry, action) => format!("{action} {}", entry.target),
    }
}

fn many_title(first: &Entry, count: usize) -> String {
    match (first.kind, first.action.as_str()) {
        (Kind::Registry, "set value") => format!("Changed {count} settings"),
        (Kind::Registry, _) => format!("Removed {count} settings"),
        (Kind::Program, _) if own_action(first).is_some() => format!("{count} FusionPC actions"),
        (Kind::Program, _) => match program_deed(first) {
            Some(("Removed the app", _)) => format!("Removed {count} apps"),
            Some(("Started the uninstaller of", _)) => format!("Started {count} uninstallers"),
            Some((verb, _)) => format!("{verb} {count} programs"),
            None => format!("Ran {count} programs"),
        },
        (Kind::File, "move to Recycle Bin") => format!("Moved {count} items to the Recycle Bin"),
        (Kind::File, "remove at restart") => format!("Set {count} items to be removed at restart"),
        (Kind::File, _) => format!("Removed {count} files and folders"),
    }
}

/// The timeline from `since` (seconds since 1970) on, newest first, keeping what `show` asks for.
/// Dry runs and programs that only read are left out.
pub fn timeline(entries: &[Entry], runs: &[Run], since: u64, show: Show) -> Vec<Item> {
    let mut changes: Vec<&Entry> = entries
        .iter()
        .filter(|e| !e.reads_only && e.time >= since)
        .collect();
    changes.sort_by_key(|e| e.time);
    let mut cleans: Vec<&Run> = runs
        .iter()
        .filter(|r| !r.dry_run && r.time >= since)
        .collect();
    cleans.sort_by_key(|r| r.time);

    // Each removal goes to the first clean that ended after it, within the span.
    let mut items: Vec<Item> = Vec::new();
    let mut folded = vec![false; changes.len()];
    for run in &cleans {
        let mut removals = Vec::new();
        for (index, entry) in changes.iter().enumerate() {
            if !folded[index]
                && entry.kind == Kind::File
                && entry.time <= run.time
                && entry.time + CLEAN_SPAN >= run.time
            {
                folded[index] = true;
                removals.push((*entry).clone());
            }
        }
        items.push(Item::Clean {
            run: (*run).clone(),
            removals,
        });
    }

    // What is left: one action repeated close together is one item.
    let rest: Vec<&Entry> = changes
        .iter()
        .zip(&folded)
        .filter(|(_, folded)| !**folded)
        .map(|(e, _)| *e)
        .collect();
    let mut index = 0;
    while index < rest.len() {
        let mut end = index + 1;
        while end < rest.len()
            && same_action(rest[end], rest[index])
            && rest[end].time <= rest[end - 1].time + GROUP_GAP
        {
            end += 1;
        }
        if end - index >= GROUP_FROM {
            items.push(Item::Done {
                entries: rest[index..end].iter().map(|e| (*e).clone()).collect(),
            });
        } else {
            items.extend(rest[index..end].iter().map(|e| Item::Done {
                entries: vec![(*e).clone()],
            }));
        }
        index = end;
    }

    items.retain(|item| show.keeps(item));
    items.sort_by_key(|item| std::cmp::Reverse(item.time()));
    items
}

/// The periods the page can show, by label and days (`None` for everything).
pub const PERIODS: [(&str, Option<u64>); 4] = [
    ("Last 7 days", Some(7)),
    ("Last 30 days", Some(30)),
    ("Last 90 days", Some(90)),
    ("Everything", None),
];

/// The day an item happened on, in local time, as days since 1970.
pub fn local_day(time: u64, offset: i64) -> i64 {
    (i64::try_from(time).unwrap_or(0) + offset).div_euclid(86_400)
}

/// "Today", "Yesterday" or the date.
pub fn day_label(day: i64, today: i64) -> String {
    match today - day {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        _ => crate::dates::Date::from_days(day).to_string(),
    }
}

/// The line under the title: what exactly, in one line.
pub fn detail(item: &Item, names: &std::collections::BTreeMap<String, String>) -> String {
    match item {
        Item::Clean { run, .. } => format!(
            "{} \u{b7} {}",
            crate::runlog::parts_line(run, names),
            crate::runlog::source(run)
        ),
        Item::Done { entries } => match entries.as_slice() {
            [] => String::new(),
            // The title already says what it did; the line says who and how it went.
            [one] if is_own_action(one) => match &one.error {
                Some(error) => error.clone(),
                None if one.elevated => "Done by FusionPC, as administrator".into(),
                None => "Done by FusionPC".into(),
            },
            [one] => {
                let mut line = part_name(one);
                if let Some(before) = &one.before {
                    line.push_str(&format!(" \u{b7} was {before}"));
                }
                if let Some(result) = &one.detail {
                    line.push_str(&format!(" \u{b7} {result}"));
                }
                line
            }
            many => {
                let names: Vec<String> = many.iter().take(3).map(part_name).collect();
                match many.len() - names.len() {
                    0 => names.join(", "),
                    more => format!("{} and {more} more", names.join(", ")),
                }
            }
        },
    }
}

/// Everything about an item, for its tooltip: each part (up to twelve), its old value and what
/// went wrong.
pub fn full_text(item: &Item, names: &std::collections::BTreeMap<String, String>) -> String {
    let parts: &[Entry] = match item {
        Item::Clean { removals, .. } => removals,
        Item::Done { entries } => entries,
    };
    let mut lines = vec![item.title(), detail(item, names)];
    for entry in parts.iter().take(12) {
        let mut line = match entry.kind {
            Kind::Program => format!("\u{2022} {}", part_name(entry)),
            _ => format!("\u{2022} {} {}", entry.action, entry.target),
        };
        if let Some(before) = &entry.before {
            line.push_str(&format!(" (was {before})"));
        }
        if let Some(error) = &entry.error {
            line.push_str(&format!(": {error}"));
        }
        lines.push(line);
    }
    if parts.len() > 12 {
        lines.push(format!("and {} more", parts.len() - 12));
    }
    if let Some(entry) = parts.first() {
        lines.push(format!(
            "Windows account: {}{}",
            entry.user,
            if item.elevated() {
                " (administrator)"
            } else {
                ""
            }
        ));
    }
    lines.join("\n")
}

/// The first second period `period` of [`PERIODS`] shows, `now` being seconds since 1970.
pub fn since(period: usize, now: u64) -> u64 {
    match PERIODS.get(period).and_then(|(_, days)| *days) {
        Some(days) => now.saturating_sub(days * 86_400),
        None => 0,
    }
}

/// The line under the title: still reading, nothing in the period, or how many things.
pub fn summary(read: bool, count: usize) -> String {
    match (read, count) {
        (false, _) => "Reading what FusionPC did\u{2026}".to_string(),
        (true, 0) => {
            "Nothing in this period. What FusionPC changes, runs or cleans on this PC shows here."
                .to_string()
        }
        (true, n) => format!(
            "{n} {} in this period, from any Windows account on this PC.",
            if n == 1 { "thing" } else { "things" }
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(time: u64, kind: Kind, action: &str, target: &str) -> Entry {
        Entry {
            time,
            user: "you".into(),
            elevated: false,
            version: "0.1.0".into(),
            kind,
            action: action.into(),
            target: target.into(),
            before: None,
            detail: None,
            ok: true,
            error: None,
            reads_only: false,
        }
    }

    fn run(time: u64, freed: u64) -> Run {
        Run {
            time,
            source: "app".into(),
            dry_run: false,
            cancelled: false,
            freed,
            rules: Vec::new(),
            commands_run: 0,
            commands_failed: 0,
        }
    }

    #[test]
    fn a_stopped_wipe_reads_as_stopped_and_a_failed_one_does_not() {
        let mut wipe = entry(10, Kind::Program, "run", "fusionpc wipe-free-space C:");
        wipe.ok = false;
        wipe.error = Some(crate::wipe::STOPPED.to_string());
        assert_eq!(one_title(&wipe), "Stopped wiping the free space of C:");
        wipe.error = Some("The disk could not be written".to_string());
        assert!(one_title(&wipe).starts_with("Could not"));
    }

    #[test]
    fn fusionpc_actions_installs_and_uninstalls_read_in_words() {
        let mut stop = entry(10, Kind::Program, "run", "fusionpc service stop wuauserv");
        assert_eq!(one_title(&stop), "Stopped the wuauserv service");
        stop.ok = false;
        assert_eq!(one_title(&stop), "Could not stop the wuauserv service");
        let cleanup = entry(
            10,
            Kind::Program,
            "run",
            "fusionpc disk-cleanup Delivery Optimization Files",
        );
        assert_eq!(one_title(&cleanup), "Cleaned Delivery Optimization Files");
        assert_eq!(
            one_title(&entry(10, Kind::Program, "install", "7zip.7zip")),
            "Installed 7zip.7zip"
        );
        assert_eq!(
            one_title(&entry(
                10,
                Kind::Program,
                "uninstall",
                "TreeSize Free 4.8.1"
            )),
            "Started the uninstaller of TreeSize Free 4.8.1"
        );
        assert_eq!(
            one_title(&entry(10, Kind::Program, "remove app", "Clipchamp")),
            "Removed the app Clipchamp"
        );
    }

    #[test]
    fn a_clean_takes_the_removals_it_made() {
        let entries = [
            entry(1000, Kind::File, "delete", r"C:\Temp\a"),
            entry(1010, Kind::File, "delete", r"C:\Temp\b"),
            entry(1020, Kind::Registry, "set value", r"HKCU\X\Y"),
            // Long after the clean: its own item.
            entry(9000, Kind::File, "delete", r"C:\Other"),
        ];
        let items = timeline(&entries, &[run(1100, 5 << 20)], 0, Show::All);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].title(), "Removed Other");
        assert!(matches!(&items[2], Item::Done { entries } if entries[0].kind == Kind::Registry));
        assert!(matches!(&items[1], Item::Clean { removals, .. } if removals.len() == 2));
        assert_eq!(items[1].title(), "Cleaned 5.0 MB");
    }

    #[test]
    fn one_action_repeated_close_together_is_one_item() {
        let entries: Vec<Entry> = (0..12)
            .map(|i| {
                entry(
                    100 + i * 5,
                    Kind::Registry,
                    "set value",
                    &format!(r"HKCU\K\V{i}"),
                )
            })
            .chain([entry(5000, Kind::Registry, "set value", r"HKCU\K\Late")])
            .collect();
        let items = timeline(&entries, &[], 0, Show::All);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title(), "Changed the setting Late");
        assert_eq!(items[1].title(), "Changed 12 settings");
        assert_eq!(items[1].time(), 155);
    }

    #[test]
    fn reads_dry_runs_and_older_items_are_left_out_and_show_filters() {
        let mut read = entry(500, Kind::Program, "run", r"C:\W\winget.exe list");
        read.reads_only = true;
        let mut dry = run(600, 1);
        dry.dry_run = true;
        let entries = [
            read,
            entry(50, Kind::Registry, "set value", r"HKCU\Old"),
            entry(
                700,
                Kind::Program,
                "run",
                r"C:\W\winget.exe upgrade --id Git.Git",
            ),
        ];
        let runs = [dry, run(800, 0)];
        let all = timeline(&entries, &runs, 100, Show::All);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].title(), "Cleaned: nothing needed removing");
        assert_eq!(all[1].title(), "Updated Git.Git");
        assert_eq!(timeline(&entries, &runs, 100, Show::Cleans).len(), 1);
        assert_eq!(timeline(&entries, &runs, 100, Show::Programs).len(), 1);
        assert!(timeline(&entries, &runs, 100, Show::Settings).is_empty());
    }

    #[test]
    fn failures_and_administrator_runs_are_counted() {
        let mut failed = entry(10, Kind::Registry, "delete key", r"HKLM\S\Key");
        failed.ok = false;
        failed.elevated = true;
        let items = timeline(&[failed], &[], 0, Show::All);
        assert_eq!(items[0].failed(), 1);
        assert!(items[0].elevated());
        assert_eq!(items[0].title(), "Removed the settings key Key");
    }

    #[test]
    fn winget_runs_say_what_they_did_and_group_by_deed() {
        let winget = r"C:\W\winget.exe";
        let entries = [
            entry(
                10,
                Kind::Program,
                "run",
                &format!("{winget} upgrade --id A.A --exact"),
            ),
            entry(
                20,
                Kind::Program,
                "run",
                &format!("{winget} upgrade --id B.B --exact"),
            ),
            entry(
                30,
                Kind::Program,
                "run",
                &format!("{winget} upgrade --id C.C --exact"),
            ),
            entry(
                40,
                Kind::Program,
                "run",
                &format!("{winget} install --id D.D --exact"),
            ),
        ];
        let items = timeline(&entries, &[], 0, Show::All);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title(), "Installed D.D");
        assert_eq!(items[1].title(), "Updated 3 programs");
        assert_eq!(part_name(&entries[0]), "A.A");
        assert_eq!(
            part_name(&entry(
                0,
                Kind::Program,
                "run",
                r"C:\X\powercfg.exe /setactive 1"
            )),
            "powercfg /setactive 1"
        );
    }

    #[test]
    fn a_repair_waiting_for_a_restart_reads_as_neither_finished_nor_failed() {
        let paused = entry(0, Kind::Program, "pause repair", "Repair Windows files");
        assert_eq!(
            one_title(&paused),
            "Waiting for a restart to finish: Repair Windows files"
        );
        let done = entry(0, Kind::Program, "finish repair", "Repair Windows files");
        assert_eq!(one_title(&done), "Finished: Repair Windows files");
    }

    #[test]
    fn a_command_line_loses_its_folder() {
        assert_eq!(
            short_command(
                r"C:\Users\u\AppData\Local\Microsoft\WindowsApps\winget.exe install --id X"
            ),
            "winget install --id X"
        );
        assert_eq!(short_command("plain"), "plain");
    }

    #[test]
    fn days_read_as_today_yesterday_or_a_date() {
        assert_eq!(day_label(20_000, 20_000), "Today");
        assert_eq!(day_label(19_999, 20_000), "Yesterday");
        assert_eq!(day_label(0, 20_000), "1970-01-01");
        // 23:30 UTC is the next day four hours east, the same day four hours west.
        let late = 86_400 + 23 * 3600 + 1800;
        assert_eq!(local_day(late, 4 * 3600), 2);
        assert_eq!(local_day(late, -4 * 3600), 1);
    }

    #[test]
    fn the_period_starts_where_it_says_and_the_summary_counts() {
        assert_eq!(PERIODS[1].0, "Last 30 days");
        assert_eq!(since(1, 40 * 86_400), 10 * 86_400);
        assert_eq!(since(3, 40 * 86_400), 0);
        assert!(summary(false, 0).starts_with("Reading"));
        assert!(summary(true, 0).starts_with("Nothing"));
        assert!(summary(true, 1).starts_with("1 thing "));
    }
}
