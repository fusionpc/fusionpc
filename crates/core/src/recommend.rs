//! The Overview's "Recommended" list. First every Health check reading that costs points, the
//! most points first, each with why it matters and one button: Ignite when Ignite can do it,
//! Open for the page (or Windows' own settings) where it is done. Then, costing nothing, the rest
//! of Ignite and what is worth a look.

use crate::attention::Look;
use crate::describe::human;
use crate::health::{Finding, Tool};
use crate::ignite::Fix;
use crate::score::{Part, Source};

/// What a row's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// Asks about these Ignite steps, by their keys, and does them on yes.
    Fix(Vec<String>),
    /// Opens a page of the app by its menu tag.
    Page(&'static str),
    /// The Health check finding at this place in its report, through its own button.
    Finding(usize),
}

/// One row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recommendation {
    pub glyph: &'static str,
    pub title: String,
    pub why: String,
    /// What the score or the Health check calls it, so the Overview does not list it twice.
    pub reading: String,
    /// Points it takes off the score; 0 for what is only worth a look.
    pub lost: i32,
    /// Doing it may bring back only some of those points: how full the drive or the memory still is
    /// decides.
    pub partly: bool,
    pub act: Act,
}

impl Recommendation {
    /// Whether Ignite does it.
    pub fn in_ignite(&self) -> bool {
        matches!(self.act, Act::Fix(_))
    }

    /// The points doing it brings back: "+3 points", "up to +20 points"; `None` when it costs none.
    pub fn gain(&self) -> Option<String> {
        (self.lost > 0).then(|| {
            let points =
                crate::describe::plural(self.lost.unsigned_abs() as usize, "point", "points");
            let up_to = if self.partly { "up to " } else { "" };
            format!("{up_to}+{points}")
        })
    }
}

/// The score's parts with each Health check finding pointing at its place in `findings`, a full
/// report read separately (the score's reading keeps only its own report's places). A finding is
/// matched by its title; one the report no longer has points nowhere, so its row opens the
/// Overview's Health check card.
pub fn align(parts: &[Part], findings: &[Finding]) -> Vec<Part> {
    parts
        .iter()
        .map(|part| match part.source {
            Source::Finding(_) => Part {
                source: Source::Finding(
                    findings
                        .iter()
                        .position(|f| f.title == part.label)
                        .unwrap_or(usize::MAX),
                ),
                ..part.clone()
            },
            _ => part.clone(),
        })
        .collect()
}

/// The rows, in the order shown. `found_junk` is everything the Junk files analysis found, to
/// say how much of it is selected.
pub fn list(
    parts: &[Part],
    fixes: &[Fix],
    findings: &[Finding],
    found_junk: Option<u64>,
    looks: Vec<Look>,
) -> Vec<Recommendation> {
    let mut used = vec![false; fixes.len()];
    let mut take = |wanted: fn(&Fix) -> bool| -> Vec<&Fix> {
        fixes
            .iter()
            .zip(used.iter_mut())
            .filter(|(fix, _)| wanted(fix))
            .map(|(fix, used)| {
                *used = true;
                fix
            })
            .collect()
    };
    let mut scored: Vec<&Part> = parts.iter().filter(|part| part.points < 0).collect();
    // Most points first; equal ones keep the Health check's order.
    scored.sort_by_key(|part| part.points);
    let mut rows: Vec<Recommendation> = Vec::new();
    for part in scored {
        let lost = -part.points;
        let reading = part.label.as_str();
        let partly = matches!(part.source, Source::Memory | Source::Disk | Source::Junk);
        let row = |glyph, title: &str, why: &str, act| Recommendation {
            glyph,
            title: title.to_string(),
            why: why.to_string(),
            reading: reading.to_string(),
            lost,
            partly,
            act,
        };
        rows.push(match part.source {
            Source::Memory => row(
                "\u{E9D9}",
                "Free up memory",
                &format!(
                    "{reading}, so Windows gets slower. Fewer apps at startup leave more free."
                ),
                Act::Page("startup"),
            ),
            Source::Disk => row(
                "\u{EDA2}",
                "Free up the system drive",
                &format!(
                    "{reading}. Windows slows down, and updates can fail, when it is nearly full."
                ),
                Act::Page("space"),
            ),
            Source::Startup => {
                let apps = take(|fix| matches!(fix, Fix::Startup { .. }));
                if apps.is_empty() {
                    row(
                        "\u{E7E8}",
                        "Speed up the start",
                        &format!("{reading}, Windows says."),
                        Act::Page("startup"),
                    )
                } else {
                    let seconds: u64 = apps
                        .iter()
                        .map(|fix| match fix {
                            Fix::Startup { seconds, .. } => *seconds,
                            _ => 0,
                        })
                        .sum();
                    let names = and_list(apps.iter().filter_map(|fix| match fix {
                        Fix::Startup { name, .. } => Some(name.as_str()),
                        _ => None,
                    }));
                    let verb = if apps.len() == 1 { "adds" } else { "add" };
                    row(
                        "\u{E7E8}",
                        "Speed up the start",
                        &format!("{names} {verb} about {seconds} s to every start."),
                        Act::Fix(apps.iter().map(|fix| crate::ignite::key(fix)).collect()),
                    )
                }
            }
            Source::Junk => match take(|fix| matches!(fix, Fix::Clean { .. })).first() {
                Some(fix @ Fix::Clean { bytes, .. }) => row(
                    "\u{E74D}",
                    "Remove junk files",
                    &format!(
                        "{reading}; {} of it is selected on Junk files.",
                        human(*bytes)
                    ),
                    Act::Fix(vec![crate::ignite::key(fix)]),
                ),
                _ => row(
                    "\u{E74D}",
                    "Remove junk files",
                    &format!(
                        "{reading}: temporary files and caches Windows and apps leave behind."
                    ),
                    Act::Page("cleanup"),
                ),
            },
            Source::Protections => row(
                "\u{EA18}",
                &turned(reading, "off", "Turn on"),
                "Windows Security is not protecting everything it can.",
                Act::Page("security"),
            ),
            Source::Sharing => row(
                "\u{E9E9}",
                &turned(reading, "on", "Turn off"),
                "Windows shares more about how you use it than it needs to.",
                Act::Page("optimizations"),
            ),
            Source::Extensions => row(
                "\u{EA86}",
                "Review browser extensions",
                &format!("{reading}: they can see and change every website you open."),
                Act::Page("extensions"),
            ),
            Source::UpdatesStopped => row(
                "\u{E895}",
                "Let Windows update itself again",
                &format!("{reading}, so security fixes no longer arrive on their own."),
                Act::Page("optimizations"),
            ),
            Source::Finding(index) => {
                let finding = findings.get(index);
                let act = match finding
                    .and_then(|f| f.tool)
                    .and_then(crate::checkup::go_for)
                {
                    Some(_) => Act::Finding(index),
                    // Nothing deals with it but the Overview's Health check card, which explains it.
                    None => Act::Page("home"),
                };
                row(
                    finding.and_then(|f| f.tool).map_or("\u{E9D9}", tool_glyph),
                    reading,
                    finding.map_or("", |f| f.detail.as_str()),
                    act,
                )
            }
        });
    }
    // Ignite's other steps, which cost no points.
    for (fix, _) in fixes.iter().zip(&used).filter(|(_, used)| !**used) {
        let (glyph, title, why) = step(fix, found_junk);
        rows.push(Recommendation {
            glyph,
            reading: title.clone(),
            title,
            why,
            lost: 0,
            partly: false,
            act: Act::Fix(vec![crate::ignite::key(fix)]),
        });
    }
    rows.extend(looks.into_iter().map(|look| Recommendation {
        glyph: look.glyph,
        title: look.title.to_string(),
        why: look.detail,
        reading: look.title.to_string(),
        lost: 0,
        partly: false,
        act: Act::Page(look.page),
    }));
    rows
}

/// What to do about a count of things that are in the wrong `state`: "3 protections are off" is
/// "Turn on 3 protections". Words that do not end that way stay as they are.
fn turned(reading: &str, state: &str, verb: &str) -> String {
    [" is ", " are "]
        .iter()
        .find_map(|between| reading.strip_suffix(state)?.strip_suffix(between))
        .map_or_else(|| reading.to_string(), |things| format!("{verb} {things}"))
}

/// The newer versions WinGet names, in one line: "Git 2.40 → 2.41 · and 3 more".
pub fn newer_versions(list: &[crate::updater::Update]) -> String {
    let mut names: Vec<String> = list
        .iter()
        .take(3)
        .map(|u| {
            // Some programs carry their version in their name; it is said once.
            let name = u.name.strip_suffix(u.version.as_str()).unwrap_or(&u.name);
            format!("{} {} \u{2192} {}", name.trim_end(), u.version, u.available)
        })
        .collect();
    if list.len() > 3 {
        names.push(format!("and {} more", list.len() - 3));
    }
    names.join(" \u{b7} ")
}

/// "A", "A and B", "A, B and C", "A, B, C and 2 more".
fn and_list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => (*one).to_string(),
        [first @ .., last] if names.len() <= 3 => format!("{} and {last}", first.join(", ")),
        _ => format!(
            "{} and {} more",
            names.get(..3).unwrap_or_default().join(", "),
            names.len() - 3
        ),
    }
}

/// A finding's icon, by the page that deals with it.
fn tool_glyph(tool: Tool) -> &'static str {
    match tool {
        Tool::Drivers => "\u{E964}",
        Tool::WindowsUpdate => "\u{E895}",
        Tool::Disk => "\u{E950}",
        Tool::RestorePoints => "\u{E777}",
        Tool::WindowsSecurity => "\u{E72E}",
        Tool::Programs => "\u{E71D}",
        Tool::Cleaner => "\u{E74D}",
        Tool::Startup => "\u{E7E8}",
        Tool::Space | Tool::Duplicates => "\u{EDA2}",
        Tool::Restart => "\u{E777}",
    }
}

/// Ignite step that costs no points: its icon, what it does and what it gains.
fn step(fix: &Fix, found_junk: Option<u64>) -> (&'static str, String, String) {
    match fix {
        Fix::Clean { bytes, .. } => (
            "\u{E74D}",
            "Remove junk files".to_string(),
            match found_junk {
                Some(all) if all > *bytes => {
                    format!("{} selected of {} found.", human(*bytes), human(all))
                }
                _ => format!("{} selected.", human(*bytes)),
            },
        ),
        Fix::Startup { name, seconds, .. } => (
            "\u{E7E8}",
            format!("Stop {name} starting with Windows"),
            format!("It adds about {seconds} s to every start."),
        ),
        Fix::Power { from, to, .. } => (
            "\u{E945}",
            format!("Switch to {to}"),
            format!("Faster than {from}."),
        ),
        Fix::Hibernation { bytes, drive } => (
            "\u{E708}",
            "Switch off the hibernation file".to_string(),
            format!(
                "Frees {} on {drive}, which is short of space; a desktop with an SSD does not need it.",
                human(*bytes)
            ),
        ),
        Fix::Services(list) => (
            "\u{E912}",
            format!(
                "Let {} wait until needed",
                crate::describe::plural(list.len(), "Windows service", "Windows services")
            ),
            format!(
                "{}: nothing on a home PC needs them at every start.",
                and_list(list.iter().map(|(_, display)| *display))
            ),
        ),
        Fix::Updates(list) => (
            "\u{E896}",
            format!(
                "{} a newer version",
                crate::describe::plural(list.len(), "app has", "apps have")
            ),
            newer_versions(list),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::Severity;
    use crate::score::Category;

    fn part(source: Source, label: &str, points: i32) -> Part {
        Part {
            category: Category::Speed,
            source,
            label: label.to_string(),
            points,
            status: if points < 0 {
                crate::score::Status::Attention
            } else {
                crate::score::Status::Good
            },
        }
    }

    fn startup(name: &str, seconds: u64) -> Fix {
        Fix::Startup {
            index: 0,
            name: name.to_string(),
            seconds,
        }
    }

    #[test]
    fn the_most_points_come_first_and_good_readings_are_left_out() {
        let parts = [
            part(Source::Memory, "Memory 50% in use", 0),
            part(Source::Sharing, "2 sharing settings are on", -2),
            part(Source::UpdatesStopped, "Automatic updates are stopped", -10),
            part(Source::Protections, "1 protection is off", -3),
        ];
        let rows = list(&parts, &[], &[], None, Vec::new());
        let titles: Vec<(&str, i32)> = rows.iter().map(|r| (r.title.as_str(), r.lost)).collect();
        assert_eq!(
            titles,
            vec![
                ("Let Windows update itself again", 10),
                ("Turn on 1 protection", 3),
                ("Turn off 2 sharing settings", 2),
            ]
        );
        // The reading stays, so the Health check does not list the same thing again.
        assert_eq!(rows[1].reading, "1 protection is off");
        assert_eq!(rows[1].gain().as_deref(), Some("+3 points"));
        assert_eq!(rows[0].act, Act::Page("optimizations"));
        assert!(rows.iter().all(|r| !r.in_ignite()));
    }

    #[test]
    fn what_to_do_follows_the_score_s_own_words() {
        // Every reading at its worst, worded by the score itself: each row says what to do.
        let parts = crate::score::parts(&crate::score::Inputs {
            memory_used: 0.95,
            disk_used: 0.94,
            slow_startup: Some(2),
            cleanable: Some(12 << 30),
            protections_off: Some(2),
            privacy_left_on: 1,
            broad_extensions: Some(5),
            up_to_date: None,
            updates_stopped: Some(true),
        });
        let rows = list(&parts, &[], &[], None, Vec::new());
        let said = |title: &str| rows.iter().find(|r| r.title == title);
        for title in [
            "Free up memory",
            "Free up the system drive",
            "Speed up the start",
            "Remove junk files",
            "Turn on 2 protections",
            "Turn off 1 sharing setting",
            "Review browser extensions",
            "Let Windows update itself again",
        ] {
            assert!(said(title).is_some(), "{title}: {rows:?}");
        }
        assert_eq!(rows.len(), 8);
        let disk = said("Free up the system drive").unwrap();
        assert!(disk.why.starts_with("Disk 94% full. "), "{}", disk.why);
        assert_eq!(disk.gain().as_deref(), Some("up to +20 points"));
        let sharing = said("Turn off 1 sharing setting").unwrap();
        assert_eq!(sharing.gain().as_deref(), Some("+1 point"));
        assert_eq!(
            turned("Security could not be read", "off", "Turn on"),
            "Security could not be read"
        );
    }

    #[test]
    fn a_reading_ignite_can_fix_gets_fix_and_its_steps_are_not_listed_twice() {
        let parts = [
            part(Source::Startup, "2 startup apps slow the start", -6),
            part(Source::Junk, "4.2 GB could be cleaned up", -5),
        ];
        let fixes = [
            Fix::Clean {
                bytes: 3 << 30,
                rules: Vec::new(),
            },
            startup("Spotify", 6),
            startup("Teams", 8),
            Fix::Updates(Vec::new()),
        ];
        let rows = list(&parts, &fixes, &[], None, Vec::new());
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0].why,
            "Spotify and Teams add about 14 s to every start."
        );
        assert_eq!(
            rows[0].act,
            Act::Fix(vec!["startup:Spotify".into(), "startup:Teams".into()])
        );
        assert_eq!(rows[1].act, Act::Fix(vec!["clean".into()]));
        assert!(rows[1].why.contains("3.0 GB of it is selected"));
        // The updates step costs nothing, so it comes after, with no points.
        assert_eq!((rows[2].lost, rows[2].in_ignite()), (0, true));
        assert_eq!(rows[2].gain(), None);
    }

    #[test]
    fn a_reading_nothing_selected_can_fix_opens_its_page() {
        let parts = [part(Source::Junk, "4.2 GB could be cleaned up", -5)];
        let rows = list(&parts, &[], &[], None, Vec::new());
        assert_eq!(rows[0].act, Act::Page("cleanup"));
    }

    #[test]
    fn a_finding_says_its_own_detail_and_opens_through_its_button() {
        let findings = vec![
            Finding {
                id: "restore",
                severity: Severity::Notice,
                title: "No restore point for 40 days".into(),
                detail: "A restore point lets you undo a bad change.".into(),
                tool: Some(Tool::RestorePoints),
            },
            Finding {
                id: "restart",
                severity: Severity::Warning,
                title: "Restart to finish updates".into(),
                detail: "Windows is waiting for a restart.".into(),
                tool: Some(Tool::Restart),
            },
        ];
        let parts = [
            part(Source::Finding(0), "No restore point for 40 days", -2),
            part(Source::Finding(1), "Restart to finish updates", -5),
        ];
        let rows = list(&parts, &[], &findings, None, Vec::new());
        assert_eq!(rows[0].why, "Windows is waiting for a restart.");
        // No page restarts the PC: the Overview's Health check card explains it.
        assert_eq!(rows[0].act, Act::Page("home"));
        assert_eq!(rows[1].act, Act::Finding(0));
    }

    #[test]
    fn findings_are_matched_to_the_full_report_by_title() {
        let report = vec![
            Finding {
                id: "uptime",
                severity: Severity::Notice,
                title: "Up for 30 days".into(),
                detail: String::new(),
                tool: None,
            },
            Finding {
                id: "restart",
                severity: Severity::Warning,
                title: "Restart to finish updates".into(),
                detail: "Windows is waiting for a restart.".into(),
                tool: Some(Tool::Restart),
            },
        ];
        let parts = [
            part(Source::Finding(0), "Restart to finish updates", -5),
            part(Source::Finding(1), "Gone since", -1),
            part(Source::Junk, "4.2 GB could be cleaned up", -5),
        ];
        let aligned = align(&parts, &report);
        assert_eq!(aligned[0].source, Source::Finding(1));
        assert_eq!(aligned[1].source, Source::Finding(usize::MAX));
        assert_eq!(aligned[2], parts[2]);
        let rows = list(&aligned, &[], &report, None, Vec::new());
        assert_eq!(rows[0].why, "Windows is waiting for a restart.");
        assert!(
            rows.iter().any(|r| r.act == Act::Page("home")),
            "the lost one opens the card"
        );
    }

    #[test]
    fn what_is_worth_a_look_comes_last_and_costs_nothing() {
        let look = Look {
            glyph: "\u{E787}",
            title: "Automatic care",
            detail: "Off, and FusionPC has not cleaned yet".into(),
            page: "schedule",
        };
        let parts = [part(Source::Sharing, "1 sharing setting is on", -1)];
        let rows = list(&parts, &[], &[], None, vec![look]);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[1].lost, &rows[1].act), (0, &Act::Page("schedule")));
    }

    #[test]
    fn a_version_in_the_name_is_said_once() {
        let update = |name: &str| crate::updater::Update {
            name: name.into(),
            id: "x".into(),
            version: "9.9.5".into(),
            available: "9.9.6".into(),
            source: "winget".into(),
        };
        let said = "Disk Tool 9.9.5 \u{2192} 9.9.6";
        assert_eq!(newer_versions(&[update("Disk Tool 9.9.5")]), said);
        assert_eq!(newer_versions(&[update("Disk Tool")]), said);
    }

    #[test]
    fn names_read_as_a_sentence() {
        assert_eq!(and_list(["A"].into_iter()), "A");
        assert_eq!(and_list(["A", "B", "C"].into_iter()), "A, B and C");
        assert_eq!(
            and_list(["A", "B", "C", "D", "E"].into_iter()),
            "A, B, C and 2 more"
        );
        assert_eq!(and_list(std::iter::empty()), "");
    }
}
