//! The Overview's Ignite: the safe changes gathered into one list. Only things that are
//! easy to see are offered, and all but program updates can be put back: removing the junk
//! selected on the Junk files page, switching off the startup apps Windows says slow the start,
//! a faster power plan, a few reviewed Windows services left to start when needed, the hibernation
//! file on a desktop short of space, and program updates. Nothing is changed until the person has
//! seen the list, with a check box for each step, and pressed Ignite.
//!
//! Steps that depend on the PC are offered only where they fit, and say why: the power plan by
//! whether there is a battery, the hibernation file by the battery, the system drive's kind of
//! disk and its free space.

use crate::describe::human;
use crate::disk::DiskUsage;
use crate::hardware::Media;
use crate::junk::Found;
use crate::power::Plan;
use crate::readings::SlowApp;
use crate::tuning::Status;
use crate::updater::Update;

/// One thing the button would do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fix {
    /// Remove what is selected on the Junk files page.
    Clean { bytes: u64, rules: Vec<String> },
    /// Switch off a startup app, by its place in the Startup apps list.
    Startup {
        index: usize,
        name: String,
        seconds: u64,
    },
    /// Use a faster power plan, by its place in the Power plan list.
    Power {
        index: usize,
        from: String,
        to: String,
        /// Why it fits this PC.
        why: &'static str,
    },
    /// Switch off the hibernation file, freeing `bytes` on `drive` (like `C:`).
    Hibernation { bytes: u64, drive: String },
    /// Let reviewed Windows services start only when something needs them: (name, display name).
    Services(Vec<(&'static str, &'static str)>),
    /// Update programs through winget.
    Updates(Vec<Update>),
}

const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
const HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
const POWER_SAVER: &str = "a1841308-3541-4fab-bc81-f71556f20b4a";

/// What Ignite acts on, as last read: the junk found (with its selections), the slow startup
/// apps, the power plans and whether the PC has a battery, and the reviewed Windows services with
/// whether FusionPC runs as administrator (which changing a service needs).
#[derive(Clone, Debug, Default)]
pub struct Ground {
    pub found: Vec<Found>,
    pub slow: Vec<SlowApp>,
    pub plans: Vec<Plan>,
    pub battery: Option<bool>,
    pub suggested: Vec<Status>,
    pub elevated: bool,
    /// The system drive, once read.
    pub drive: Option<SystemDrive>,
}

/// The system drive, for [`hibernation_step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemDrive {
    /// Like `C:`.
    pub letter: String,
    /// The kind of disk it is on, when the disk says.
    pub media: Option<Media>,
    pub usage: DiskUsage,
    /// The hibernation file's size when it is on; `None` when it is off or cannot be read.
    pub hiberfil: Option<u64>,
}

/// The system drive: its kind of disk, free space and hibernation file. Milliseconds; `None`
/// when its space cannot be read.
pub fn read_system_drive() -> Option<SystemDrive> {
    let root = crate::disk::system_drive_root();
    let usage = crate::disk::usage_of(&root).ok()?;
    let root = root.to_string_lossy().into_owned();
    let media = crate::hardware::media_of(
        &crate::hardware::disks_of(std::slice::from_ref(&root)),
        &root,
    );
    let hiberfil = crate::reserves::hibernation(&crate::scan::system_env)
        .ok()
        .filter(|h| h.on)
        .and_then(|h| h.size);
    Some(SystemDrive {
        letter: root.trim_end_matches('\\').to_string(),
        media,
        usage,
        hiberfil,
    })
}

/// The power plans and whether there is a battery, for [`power_step`]. A second or so.
pub fn read_power() -> (Vec<Plan>, Option<bool>) {
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    let plans = crate::power::list(&runner, &crate::scan::system_env).unwrap_or_default();
    (plans, fusionpc_win::power::has_battery())
}

/// The junk Ignite may clean: everything but what a Windows Disk Cleanup handler cleans
/// (Windows.old among them), which only Junk files does, after its own question.
fn ignite_junk(found: &[Found]) -> Vec<Found> {
    found
        .iter()
        .filter(|row| row.handler.is_none())
        .cloned()
        .collect()
}

/// Ignite's steps from what was read: the selected junk, the slow startup apps slowest first, and
/// a faster power plan when one fits.
pub fn steps(ground: &Ground) -> Vec<Fix> {
    let junk = ignite_junk(&ground.found);
    let names: Vec<String> = junk
        .iter()
        .filter(|row| row.selected && row.size > 0)
        .map(|row| row.name.clone())
        .collect();
    let slow = ground
        .slow
        .iter()
        .enumerate()
        .map(|(index, app)| (index, app.entry.name.clone(), app.seconds))
        .collect();
    let mut list = plan(Some((crate::junk::selected_size(&junk), names)), slow);
    list.extend(power_step(&ground.plans, ground.battery));
    list.extend(services_step(&ground.suggested, ground.elevated));
    list.extend(hibernation_step(
        ground.drive.as_ref(),
        ground.battery,
        ground.elevated,
    ));
    list
}

/// Does one step, through the same core actions as the pages (undo and audit included), and
/// says what happened.
pub fn run(fix: &Fix, ground: &Ground) -> Result<String, String> {
    match fix {
        Fix::Clean { .. } => {
            let note = crate::junk::clean_selected(
                &ignite_junk(&ground.found),
                &std::sync::atomic::AtomicBool::new(false),
            );
            match note.stuck.first() {
                None => Ok(note.headline),
                Some(first) => Ok(format!("{} {first}", note.headline)),
            }
        }
        Fix::Startup { index, name, .. } => {
            let app = ground.slow.get(*index).ok_or("that startup app is gone")?;
            crate::startup::set_enabled(
                &crate::registry::SystemRegistry,
                &app.entry,
                false,
                std::time::SystemTime::now(),
            )
            .map(|()| format!("{name} no longer starts with Windows."))
            .map_err(|e| format!("{name} could not be changed: {e}"))
        }
        Fix::Power { index, to, .. } => {
            let plan = ground.plans.get(*index).ok_or("that power plan is gone")?;
            let dir =
                crate::appsettings::data_dir().ok_or("there is no folder to keep the undo in")?;
            let runner = crate::process::SystemRunner {
                env: &crate::scan::system_env,
            };
            crate::power::set_active(&runner, &crate::scan::system_env, &plan.guid, &dir)
                .map(|()| format!("Now using {to}."))
                .map_err(|e| format!("The power plan could not be changed: {e}"))
        }
        Fix::Hibernation { bytes, drive } => {
            // The cleanup before it may have freed enough, so the drive is read again.
            still_short_of_space(read_system_drive().as_ref())?;
            crate::spacepage::switch_reserve(crate::spacepage::Reserve::Hibernation, false).map(
                |_| {
                    format!(
                        "The hibernation file is off: {} more free on {drive}.",
                        human(*bytes)
                    )
                },
            )
        }
        Fix::Updates(list) => update_programs(list, &|update| {
            crate::updater::upgrade_reviewed(update).map_err(|e| e.to_string())
        }),
        Fix::Services(list) => let_services_wait(list, &|name| {
            crate::bgpage::apply(&crate::bgpage::Change::Suggested(name, true)).map(|_| ())
        }),
    }
}

/// Lets each reviewed service start only when needed, through `wait` (the Startup page's own
/// change, undo included; a fake in tests), and says how it went: an error only when none changed.
fn let_services_wait(
    list: &[(&'static str, &'static str)],
    wait: &dyn Fn(&'static str) -> Result<(), String>,
) -> Result<String, String> {
    let mut failed = Vec::new();
    for (name, display) in list {
        if let Err(why) = wait(name) {
            failed.push(format!("{display} ({why})"));
        }
    }
    let done = list.len() - failed.len();
    let waiting = crate::describe::plural(done, "Windows service", "Windows services");
    match (done, failed.as_slice()) {
        (_, []) => Ok(format!(
            "{waiting} will start only when needed, from the next restart."
        )),
        (0, [first, ..]) => Err(format!("No service could be changed: {first}.")),
        (_, rest) => Ok(format!(
            "{waiting} will start only when needed; {} could not be changed: {}.",
            rest.len(),
            rest.join(", ")
        )),
    }
}

/// How a line of the update step's message starts when `name` could not be updated.
fn not_updated(name: &str) -> String {
    format!("{name} could not be updated: ")
}

/// The names in `list` that the update step's message `said` does not name as failed.
pub(crate) fn updated_names(list: &[Update], said: &str) -> Vec<String> {
    list.iter()
        .filter(|update| {
            let failed = not_updated(&update.name);
            !said.lines().any(|line| line.starts_with(&failed))
        })
        .map(|update| update.name.clone())
        .collect()
}

/// Updates each program in turn through `upgrade` (winget, only as reviewed, or a fake in tests)
/// and says how it went: an error when any could not be, each failure on a line of its own.
fn update_programs(
    list: &[Update],
    upgrade: &dyn Fn(&Update) -> Result<(), String>,
) -> Result<String, String> {
    let mut failed = Vec::new();
    for update in list {
        if let Err(why) = upgrade(update) {
            failed.push(format!("{}{why}", not_updated(&update.name)));
        }
    }
    let done = list.len() - failed.len();
    let updated = crate::describe::plural(done, "program", "programs");
    match (done, failed.as_slice()) {
        (_, []) => Ok(format!("Updated {updated}.")),
        (0, _) => Err(format!(
            "No program could be updated.
{}",
            failed.join(
                "
"
            )
        )),
        (_, rest) => Err(format!(
            "Updated {updated}; {} could not be.
{}",
            rest.len(),
            rest.join(
                "
"
            )
        )),
    }
}

/// The faster plan Ignite would switch to: off Power saver to Balanced always, and off Balanced to
/// High performance only on a PC without a battery (on a laptop it costs battery and heat).
pub fn power_step(plans: &[Plan], battery: Option<bool>) -> Option<Fix> {
    let active = plans.iter().find(|plan| plan.active)?;
    let (target, why) = match active.guid.as_str() {
        POWER_SAVER => (
            BALANCED,
            "Power saver holds the processor back all the time; Balanced still saves power when the PC is idle",
        ),
        BALANCED if battery == Some(false) => (
            HIGH_PERFORMANCE,
            "this PC has no battery, so a faster plan costs only a little electricity",
        ),
        _ => return None,
    };
    let index = plans.iter().position(|plan| plan.guid == target)?;
    Some(Fix::Power {
        index,
        from: active.name.clone(),
        to: plans[index].name.clone(),
        why,
    })
}

/// A system drive with less than this share free is short of space.
const SHORT_OF_SPACE: f64 = 0.15;

/// The hibernation file off, only where it fits: a desktop (no battery, so Hibernate is not
/// needed to save it), an SSD (which starts quickly without Fast startup, the other thing the file
/// is for), a system drive short of space, and administrator rights, which the switch needs.
pub fn hibernation_step(
    drive: Option<&SystemDrive>,
    battery: Option<bool>,
    elevated: bool,
) -> Option<Fix> {
    let drive = drive?;
    let bytes = drive.hiberfil.filter(|&b| b > 0)?;
    let short = short_of_space(&drive.usage);
    (elevated && battery == Some(false) && drive.media == Some(Media::Ssd) && short).then(|| {
        Fix::Hibernation {
            bytes,
            drive: drive.letter.clone(),
        }
    })
}

/// Less than [`SHORT_OF_SPACE`] of the drive free.
fn short_of_space(usage: &DiskUsage) -> bool {
    (usage.free as f64) < (usage.total as f64) * SHORT_OF_SPACE
}

/// Whether the system drive is still short of space and the hibernation file still on, read just
/// before the step acts; the reason it is left on when not.
pub fn still_short_of_space(drive: Option<&SystemDrive>) -> Result<(), String> {
    let Some(drive) = drive else {
        return Err(
            "The hibernation file was left on: the system drive's space could not be read again."
                .into(),
        );
    };
    if !drive.hiberfil.is_some_and(|b| b > 0) {
        return Err("The hibernation file is already off.".into());
    }
    if short_of_space(&drive.usage) {
        Ok(())
    } else {
        Err(format!(
            "The hibernation file was left on: {} now has {} free, enough without switching it off.",
            drive.letter,
            human(drive.usage.free)
        ))
    }
}

/// The reviewed services Ignite lets wait: only those that cost a home PC nothing (not Windows
/// Search or SysMain, whose cost the Startup page explains), that this PC has, that still start
/// by themselves, and only with administrator rights, which changing a service needs.
pub fn services_step(suggested: &[Status], elevated: bool) -> Option<Fix> {
    const QUIET: [&str; 4] = ["MapsBroker", "DiagTrack", "TrkWks", "lfsvc"];
    if !elevated {
        return None;
    }
    let list: Vec<_> = suggested
        .iter()
        .filter(|s| s.present && !s.manual && !s.changed && QUIET.contains(&s.name))
        .map(|s| (s.name, s.display))
        .collect();
    (!list.is_empty()).then_some(Fix::Services(list))
}

/// The program updates winget offers, as Update all takes them: the Store updates its own apps.
pub fn updates_step(list: &[Update]) -> Option<Fix> {
    let list = crate::updater::update_all(list);
    (!list.is_empty()).then_some(Fix::Updates(list))
}

/// What says which step a check box in the review stands for.
pub fn key(fix: &Fix) -> String {
    match fix {
        Fix::Clean { .. } => "clean".into(),
        Fix::Startup { name, .. } => format!("startup:{name}"),
        Fix::Power { .. } => "power".into(),
        Fix::Hibernation { .. } => "hibernation".into(),
        Fix::Services(_) => "services".into(),
        Fix::Updates(_) => "updates".into(),
    }
}

/// Whether a step's box starts selected: program updates cannot be put back and take minutes,
/// so they wait to be chosen.
pub fn on_by_default(fix: &Fix) -> bool {
    !matches!(fix, Fix::Updates(_))
}

/// The list, junk first, then the startup apps slowest first. `clean` is the selected size and rule
/// names (none when the Cleanup analysis has not finished); `slow` is each startup app still on that
/// Windows says slows the start.
pub fn plan(clean: Option<(u64, Vec<String>)>, slow: Vec<(usize, String, u64)>) -> Vec<Fix> {
    let mut list = Vec::new();
    if let Some((bytes, rules)) = clean
        && bytes > 0
    {
        list.push(Fix::Clean { bytes, rules });
    }
    let mut slow = slow;
    slow.sort_by_key(|app| std::cmp::Reverse(app.2));
    list.extend(slow.into_iter().map(|(index, name, seconds)| Fix::Startup {
        index,
        name,
        seconds,
    }));
    list
}

/// What the list would gain, as measured: seconds off the start (Windows' own figure for each
/// slow app) and bytes of junk.
pub fn gains(list: &[Fix]) -> (u64, u64) {
    list.iter().fold((0, 0), |(seconds, bytes), fix| match fix {
        Fix::Startup { seconds: s, .. } => (seconds.saturating_add(*s), bytes),
        Fix::Clean { bytes: b, .. } => (seconds, bytes.saturating_add(*b)),
        _ => (seconds, bytes),
    })
}

/// One short line of what Ignite will do, or `None` when there is nothing to do.
pub fn summary(list: &[Fix]) -> Option<String> {
    let apps = list
        .iter()
        .filter(|fix| matches!(fix, Fix::Startup { .. }))
        .count();
    let (_, bytes) = gains(list);
    let mut parts = Vec::new();
    if bytes > 0 {
        parts.push(format!("remove {} of junk", human(bytes)));
    }
    match apps {
        0 => {}
        1 => parts.push("stop 1 slow app starting with Windows".to_string()),
        n => parts.push(format!("stop {n} slow apps starting with Windows")),
    }
    for fix in list {
        match fix {
            Fix::Power { to, .. } => parts.push(format!("switch to {to}")),
            Fix::Hibernation { bytes, .. } => parts.push(format!(
                "free {} by switching off the hibernation file",
                human(*bytes)
            )),
            Fix::Services(list) if list.len() == 1 => {
                parts.push("let 1 Windows service wait until needed".to_string());
            }
            Fix::Services(list) => parts.push(format!(
                "let {} Windows services wait until needed",
                list.len()
            )),
            Fix::Updates(list) if list.len() == 1 => parts.push("update 1 program".to_string()),
            Fix::Updates(list) => parts.push(format!("update {} programs", list.len())),
            _ => {}
        }
    }
    let line = match parts.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    };
    let mut chars = line.chars();
    chars
        .next()
        .map(|first| format!("Ignite will {}{}.", first.to_lowercase(), chars.as_str()))
}

/// The line the review shows for one fix.
pub fn line(fix: &Fix) -> String {
    match fix {
        Fix::Clean { bytes, rules } => {
            let names = match rules.len() {
                0..=3 => rules.join(", "),
                n => format!("{} and {} more", rules[..3].join(", "), n - 3),
            };
            format!(
                "Remove {} of junk selected on the Junk files page ({names})",
                human(*bytes)
            )
        }
        Fix::Startup { name, seconds, .. } => {
            format!("Stop {name} starting with Windows (it adds about {seconds} s)")
        }
        Fix::Power { from, to, why, .. } => {
            format!("Switch the power plan from {from} to {to}: {why}")
        }
        Fix::Hibernation { bytes, drive } => format!(
            "Switch off the hibernation file to free {} on {drive} (this PC has no battery, so it \
             does not need Hibernate; its SSD starts quickly without Fast startup; and {drive} is \
             short of space)",
            human(*bytes)
        ),
        Fix::Services(list) => format!(
            "Let {} start only when something needs it, from the next restart",
            names(list.iter().map(|(_, display)| *display))
        ),
        Fix::Updates(list) => {
            // With versions, as the review of the Updates tab and the Overview show them.
            let each: Vec<String> = list
                .iter()
                .map(|u| format!("{} {} \u{2192} {}", u.name, u.version, u.available))
                .collect();
            format!(
                "Update {} with winget (a few minutes)",
                names(each.iter().map(String::as_str))
            )
        }
    }
}

/// Up to three names, then how many more.
fn names<'a>(all: impl Iterator<Item = &'a str>) -> String {
    let all: Vec<&str> = all.collect();
    match all.len() {
        0..=3 => all.join(", "),
        n => format!("{} and {} more", all[..3].join(", "), n - 3),
    }
}

/// How to put each kind of change back, said under the list.
pub fn how_to_undo(list: &[Fix]) -> Vec<&'static str> {
    let mut lines = Vec::new();
    let has = |test: fn(&Fix) -> bool| list.iter().any(test);
    if has(|fix| matches!(fix, Fix::Startup { .. })) {
        lines.push("Startup apps can be switched back on from the Startup apps page.");
    }
    if has(|fix| matches!(fix, Fix::Power { .. })) {
        lines.push("The Power plan page puts the plan you had back.");
    }
    if has(|fix| matches!(fix, Fix::Hibernation { .. })) {
        lines.push("The Space page switches the hibernation file back on.");
    }
    if has(|fix| matches!(fix, Fix::Services(_))) {
        lines.push("Each service can be put back from the Startup apps page.");
    }
    if has(|fix| matches!(fix, Fix::Updates(_))) {
        lines.push("Program updates cannot be put back.");
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(name: &str, size: u64, selected: bool) -> Found {
        Found {
            id: name.to_lowercase(),
            name: name.into(),
            description: String::new(),
            size,
            files: 1,
            selected,
            risk: crate::catalog::Risk::Low,
            category: crate::catalog::Category::SystemTemp,
            recommended: true,
            paths: Vec::new(),
            handler: None,
            needs_admin: false,
        }
    }

    #[test]
    fn ignite_never_takes_a_windows_cleanup_handler() {
        let mut old = found("Previous Windows installation", 20_000, true);
        old.handler = Some("Previous Installations".to_string());
        let rows = vec![found("Temp", 300, true), old];
        let kept = ignite_junk(&rows);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].name, "Temp");
    }

    fn slow(name: &str, seconds: u64) -> SlowApp {
        SlowApp {
            entry: crate::startup::StartupEntry {
                name: name.into(),
                command: format!("{name}.exe"),
                source: crate::startup::Source::UserRegistry,
                enabled: true,
            },
            seconds,
        }
    }

    #[test]
    fn steps_take_the_selected_junk_the_slow_apps_slowest_first_and_a_faster_plan() {
        let plan = |guid: &str, name: &str, active: bool| Plan {
            guid: guid.into(),
            name: name.into(),
            active,
        };
        let ground = Ground {
            found: vec![found("Temp", 300, true), found("Logs", 900, false)],
            slow: vec![slow("Chat", 2), slow("Sync", 6)],
            plans: vec![
                plan(BALANCED, "Balanced", false),
                plan(POWER_SAVER, "Power saver", true),
            ],
            battery: Some(true),
            ..Ground::default()
        };
        let list = steps(&ground);
        assert_eq!(
            list.first(),
            Some(&Fix::Clean {
                bytes: 300,
                rules: vec!["Temp".into()]
            }),
            "only what is selected"
        );
        let names: Vec<&str> = list
            .iter()
            .filter_map(|f| match f {
                Fix::Startup { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["Sync", "Chat"]);
        assert!(matches!(list.last(), Some(Fix::Power { index: 0, .. })));
        assert!(
            steps(&Ground::default()).is_empty(),
            "nothing read, nothing to do"
        );
    }

    #[test]
    fn junk_comes_first_and_slow_apps_follow_slowest_first() {
        let list = plan(
            Some((1_600_000_000, vec!["Temporary files".into()])),
            vec![(4, "Spotify".into(), 3), (1, "Teams".into(), 5)],
        );
        assert_eq!(list.len(), 3);
        assert!(matches!(list[0], Fix::Clean { .. }));
        assert_eq!(
            list[1],
            Fix::Startup {
                index: 1,
                name: "Teams".into(),
                seconds: 5
            }
        );
    }

    #[test]
    fn gains_add_up() {
        let list = plan(
            Some((1_600_000_000, vec!["Temporary files".into()])),
            vec![(4, "Spotify".into(), 3), (1, "Teams".into(), 5)],
        );
        assert_eq!(gains(&list), (8, 1_600_000_000));
    }

    #[test]
    fn the_summary_says_what_ignite_will_do() {
        let list = plan(
            Some((2 * 1024 * 1024 * 1024, vec!["Temporary files".into()])),
            vec![(4, "Spotify".into(), 3)],
        );
        assert_eq!(
            summary(&list).as_deref(),
            Some("Ignite will remove 2.0 GB of junk and stop 1 slow app starting with Windows.")
        );
        assert_eq!(summary(&[]), None);
    }

    #[test]
    fn nothing_to_clean_and_no_slow_apps_means_nothing_to_ignite() {
        assert!(plan(Some((0, vec![])), vec![]).is_empty());
        assert!(plan(None, vec![]).is_empty());
        let one = plan(None, vec![(0, "Steam".into(), 2)]);
        assert_eq!(
            summary(&one).as_deref(),
            Some("Ignite will stop 1 slow app starting with Windows.")
        );
    }

    #[test]
    fn each_line_says_what_will_happen_in_plain_words() {
        let clean = Fix::Clean {
            bytes: 2 * 1024 * 1024 * 1024,
            rules: vec!["Temporary files".into(), "Thumbnail cache".into()],
        };
        assert_eq!(
            line(&clean),
            "Remove 2.0 GB of junk selected on the Junk files page (Temporary files, Thumbnail cache)"
        );
        let many = Fix::Clean {
            bytes: 1024,
            rules: ["A", "B", "C", "D", "E"].map(String::from).to_vec(),
        };
        assert!(line(&many).ends_with("(A, B, C and 2 more)"));
        let app = Fix::Startup {
            index: 0,
            name: "Teams".into(),
            seconds: 4,
        };
        assert_eq!(
            line(&app),
            "Stop Teams starting with Windows (it adds about 4 s)"
        );
        assert!(how_to_undo(&[clean]).is_empty());
        assert_eq!(how_to_undo(&[app]).len(), 1);
    }

    fn plans(active: &str) -> Vec<Plan> {
        [
            (BALANCED, "Balanced"),
            (HIGH_PERFORMANCE, "High performance"),
            (POWER_SAVER, "Power saver"),
        ]
        .map(|(guid, name)| Plan {
            guid: guid.into(),
            name: name.into(),
            active: guid == active,
        })
        .to_vec()
    }

    #[test]
    fn the_plan_goes_faster_only_where_it_costs_nothing_that_matters() {
        let to = |fix: Option<Fix>| match fix {
            Some(Fix::Power { to, .. }) => Some(to),
            _ => None,
        };
        // Power saver always goes to Balanced; Balanced goes up only without a battery.
        assert_eq!(
            to(power_step(&plans(POWER_SAVER), Some(true))).as_deref(),
            Some("Balanced")
        );
        assert_eq!(
            to(power_step(&plans(BALANCED), Some(false))).as_deref(),
            Some("High performance")
        );
        assert_eq!(to(power_step(&plans(BALANCED), Some(true))), None);
        assert_eq!(to(power_step(&plans(BALANCED), None)), None);
        assert_eq!(to(power_step(&plans(HIGH_PERFORMANCE), Some(false))), None);
        // Each says why it fits this PC.
        let up = power_step(&plans(BALANCED), Some(false)).expect("a step");
        assert!(
            line(&up).ends_with(
                "this PC has no battery, so a faster plan costs only a little electricity"
            ),
            "{}",
            line(&up)
        );
        let saver = power_step(&plans(POWER_SAVER), Some(true)).expect("a step");
        assert!(
            line(&saver).contains(": Power saver holds the processor back"),
            "{}",
            line(&saver)
        );
    }

    const GB: u64 = 1024 * 1024 * 1024;

    /// A desktop's SSD system drive with 10 GB free of 256 GB and a 6 GB hibernation file.
    fn short_ssd() -> SystemDrive {
        SystemDrive {
            letter: "C:".into(),
            media: Some(Media::Ssd),
            usage: DiskUsage::new(256 * GB, 10 * GB),
            hiberfil: Some(6 * GB),
        }
    }

    #[test]
    fn the_hibernation_step_checks_the_space_again_when_it_acts() {
        let drive = short_ssd();
        assert_eq!(still_short_of_space(Some(&drive)), Ok(()));
        // The cleanup before it freed enough.
        let roomy = SystemDrive {
            usage: DiskUsage::new(drive.usage.total, drive.usage.total / 2),
            ..drive.clone()
        };
        let why = still_short_of_space(Some(&roomy)).unwrap_err();
        assert!(why.contains("left on") && why.contains("C:"), "{why}");
        let off = SystemDrive {
            hiberfil: None,
            ..drive.clone()
        };
        assert!(still_short_of_space(Some(&off)).is_err(), "already off");
        assert!(still_short_of_space(None).is_err(), "not read again");
    }

    #[test]
    fn the_hibernation_file_goes_only_on_a_desktop_ssd_short_of_space_as_administrator() {
        let drive = short_ssd();
        let fix = hibernation_step(Some(&drive), Some(false), true).expect("fits");
        assert_eq!(
            fix,
            Fix::Hibernation {
                bytes: 6 * GB,
                drive: "C:".into()
            }
        );
        // Each condition alone keeps it out.
        assert_eq!(
            hibernation_step(Some(&drive), Some(true), true),
            None,
            "a laptop"
        );
        assert_eq!(
            hibernation_step(Some(&drive), None, true),
            None,
            "battery unknown"
        );
        assert_eq!(
            hibernation_step(Some(&drive), Some(false), false),
            None,
            "not administrator"
        );
        assert_eq!(
            hibernation_step(None, Some(false), true),
            None,
            "drive not read"
        );
        for media in [Some(Media::Hdd), Some(Media::Unknown), None] {
            let other = SystemDrive {
                media,
                ..short_ssd()
            };
            assert_eq!(
                hibernation_step(Some(&other), Some(false), true),
                None,
                "{media:?}"
            );
        }
        let roomy = SystemDrive {
            usage: DiskUsage::new(256 * GB, 100 * GB),
            ..short_ssd()
        };
        assert_eq!(
            hibernation_step(Some(&roomy), Some(false), true),
            None,
            "room to spare"
        );
        let off = SystemDrive {
            hiberfil: None,
            ..short_ssd()
        };
        assert_eq!(
            hibernation_step(Some(&off), Some(false), true),
            None,
            "already off"
        );
        let empty = SystemDrive {
            hiberfil: Some(0),
            ..short_ssd()
        };
        assert_eq!(
            hibernation_step(Some(&empty), Some(false), true),
            None,
            "nothing to free"
        );
        // It says why, starts selected, and says how to put it back.
        assert_eq!(key(&fix), "hibernation");
        assert!(on_by_default(&fix));
        assert!(
            line(&fix).starts_with(
                "Switch off the hibernation file to free 6.0 GB on C: (this PC has no battery"
            ),
            "{}",
            line(&fix)
        );
        assert_eq!(
            how_to_undo(std::slice::from_ref(&fix)),
            ["The Space page switches the hibernation file back on."]
        );
        assert_eq!(
            summary(&[fix]).as_deref(),
            Some("Ignite will free 6.0 GB by switching off the hibernation file.")
        );
    }

    #[test]
    fn steps_offer_the_hibernation_file_from_what_was_read() {
        let mut ground = Ground {
            battery: Some(false),
            elevated: true,
            drive: Some(short_ssd()),
            ..Ground::default()
        };
        assert!(
            steps(&ground)
                .iter()
                .any(|f| matches!(f, Fix::Hibernation { .. }))
        );
        ground.battery = Some(true);
        assert!(
            !steps(&ground)
                .iter()
                .any(|f| matches!(f, Fix::Hibernation { .. }))
        );
    }

    fn status(name: &'static str, manual: bool) -> Status {
        Status {
            name,
            display: name,
            why: "",
            cost: "",
            present: true,
            manual,
            changed: false,
        }
    }

    #[test]
    fn only_quiet_services_still_starting_are_offered_and_only_as_administrator() {
        let found = [
            status("DiagTrack", false),
            status("WSearch", false),
            status("lfsvc", true),
        ];
        assert_eq!(services_step(&found, false), None);
        assert_eq!(
            services_step(&found, true),
            Some(Fix::Services(vec![("DiagTrack", "DiagTrack")]))
        );
    }

    #[test]
    fn updates_wait_to_be_chosen_and_say_they_cannot_be_put_back() {
        let update = Update {
            name: "7-Zip".into(),
            id: "7zip.7zip".into(),
            version: "23".into(),
            available: "24".into(),
            source: "winget".into(),
        };
        let Some(fix) = updates_step(&[update]) else {
            panic!("an update makes a step");
        };
        assert!(!on_by_default(&fix));
        assert_eq!(
            line(&fix),
            "Update 7-Zip 23 \u{2192} 24 with winget (a few minutes)"
        );
        assert_eq!(
            how_to_undo(std::slice::from_ref(&fix)),
            vec!["Program updates cannot be put back."]
        );
        let list = vec![
            Fix::Clean {
                bytes: 1024 * 1024 * 1024,
                rules: vec![],
            },
            Fix::Power {
                index: 1,
                from: "Balanced".into(),
                to: "High performance".into(),
                why: "",
            },
            fix,
        ];
        assert_eq!(
            summary(&list).as_deref(),
            Some(
                "Ignite will remove 1.0 GB of junk, switch to High performance and update 1 program."
            )
        );
        assert_eq!(gains(&list), (0, 1024 * 1024 * 1024));
    }

    #[test]
    fn the_update_step_leaves_the_stores_apps_to_the_store() {
        let update = |id: &str, source: &str| Update {
            name: id.into(),
            id: id.into(),
            version: "1".into(),
            available: "2".into(),
            source: source.into(),
        };
        assert_eq!(updates_step(&[update("9NBLGGH5R558", "msstore")]), None);
        assert_eq!(
            updates_step(&[
                update("9NBLGGH5R558", "msstore"),
                update("7zip.7zip", "winget")
            ]),
            Some(Fix::Updates(vec![update("7zip.7zip", "winget")]))
        );
    }

    #[test]
    fn program_updates_say_what_was_updated_and_what_was_not() {
        let update = |id: &str, name: &str| Update {
            id: id.into(),
            name: name.into(),
            version: "1".into(),
            available: "2".into(),
            source: "winget".into(),
        };
        let list = [update("A.App", "App A"), update("B.App", "App B")];
        assert_eq!(
            update_programs(&list, &|_| Ok(())),
            Ok("Updated 2 programs.".to_string())
        );
        let some = update_programs(&list, &|update| {
            if update.id == "B.App" {
                Err("busy".into())
            } else {
                Ok(())
            }
        });
        // A failure is never said as a success, and each one has a line of its own, so its
        // whole message (and the command to run as administrator) can be shown.
        assert_eq!(
            some,
            Err("Updated 1 program; 1 could not be.
App B could not be updated: busy"
                .to_string())
        );
        assert_eq!(
            update_programs(&list, &|_| Err("offline".into())),
            Err("No program could be updated.
App A could not be updated: offline
App B could not be updated: offline"
                .to_string())
        );
    }

    #[test]
    fn services_say_how_many_now_wait_and_which_could_not() {
        let list = [
            ("MapsBroker", "Downloaded Maps Manager"),
            ("lfsvc", "Geolocation Service"),
        ];
        assert_eq!(
            let_services_wait(&list, &|_| Ok(())),
            Ok(
                "2 Windows services will start only when needed, from the next restart."
                    .to_string()
            )
        );
        let some = let_services_wait(&list, &|name| {
            if name == "lfsvc" {
                Err("denied".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(
            some,
            Ok("1 Windows service will start only when needed; 1 could not be changed: Geolocation Service (denied).".to_string())
        );
        assert!(let_services_wait(&list, &|_| Err("denied".into())).is_err());
    }
}
