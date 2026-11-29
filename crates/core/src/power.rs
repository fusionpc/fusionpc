//! Power plans: see which plan is active, switch to another, and put the original back.
//!
//! This uses the power management API through FusionPC's own `power` action
//! ([`crate::builtin`]); no `powercfg` is started. Switching saves the plan that was active first (once, so
//! several switches still lead back to the original) in `power-undo.json`. Nothing here edits
//! a plan's settings.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::commands::resolve_system_program;
use crate::process::CommandRunner;

/// The built-in Ultimate Performance plan's template id (it has to be copied before use).
pub const ULTIMATE_TEMPLATE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub guid: String,
    pub name: String,
    pub active: bool,
}

/// Whether `text` is a plan id: eight, four, four, four and twelve hex digits.
pub fn is_guid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(len, g)| g.len() == *len && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The old `powercfg` arguments (list, show the active plan, switch to a plan, copy
/// the Ultimate Performance template.
pub fn arguments_allowed(args: &[&str]) -> bool {
    match args {
        ["/list"] | ["/getactivescheme"] => true,
        ["/setactive", guid] => is_guid(guid),
        ["/duplicatescheme", guid] => *guid == ULTIMATE_TEMPLATE,
        _ => false,
    }
}

fn find_guid(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    (0..bytes.len().saturating_sub(35)).find_map(|i| {
        let candidate = line.get(i..i + 36)?;
        is_guid(candidate).then_some(candidate)
    })
}

/// Reads `powercfg /list` (any language): each line with a plan id, its name in parentheses, and
/// a `*` when it is the active one.
pub fn parse_list(text: &str) -> Vec<Plan> {
    text.lines()
        .filter_map(|line| {
            let guid = find_guid(line)?;
            let after = &line[line.find(guid)? + 36..];
            let open = after.find('(')?;
            let close = after.rfind(')')?;
            (close > open).then(|| Plan {
                guid: guid.to_lowercase(),
                name: after[open + 1..close].trim().to_string(),
                active: after[close..].contains('*'),
            })
        })
        .collect()
}

fn run(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    args: &[&str],
) -> io::Result<String> {
    let program = resolve_system_program(crate::builtin::PROGRAM, env)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let args: Vec<String> = std::iter::once("power")
        .chain(args.iter().copied())
        .map(str::to_string)
        .collect();
    let output = runner.run(&program, &args, Duration::from_secs(30))?;
    if output.success() {
        Ok(output.stdout)
    } else {
        Err(io::Error::other(output.last_line()))
    }
}

pub fn list(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
) -> io::Result<Vec<Plan>> {
    run(runner, env, &["list"]).map(|text| parse_list(&text))
}

// ----- undo -----

#[derive(Debug, Serialize, Deserialize)]
struct Undo {
    /// The plan that was active before the first switch.
    original: String,
}

fn undo_path(dir: &Path) -> PathBuf {
    dir.join("power-undo.json")
}

fn load_undo(dir: &Path) -> io::Result<Option<Undo>> {
    match fs::read_to_string(undo_path(dir)) {
        Ok(text) => serde_json::from_str(&text).map(Some).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the power plan undo file is damaged: {e}"),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The plan that will be put back by [`undo`], if a switch was made through FusionPC.
pub fn original(dir: &Path) -> io::Result<Option<String>> {
    load_undo(dir).map(|u| u.map(|u| u.original))
}

/// Switches to `guid`, which must be one of the listed plans. The plan that was active is saved
/// first, once.
pub fn set_active(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    guid: &str,
    undo_dir: &Path,
) -> io::Result<()> {
    let plans = list(runner, env)?;
    if !plans.iter().any(|p| p.guid.eq_ignore_ascii_case(guid)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "that is not one of this PC's power plans",
        ));
    }
    let current = plans.iter().find(|p| p.active).map(|p| p.guid.clone());
    if load_undo(undo_dir)?.is_none()
        && let Some(original) = current
    {
        fs::create_dir_all(undo_dir)?;
        let temporary = undo_path(undo_dir).with_extension("json.tmp");
        fs::write(
            &temporary,
            serde_json::to_string_pretty(&Undo { original }).map_err(io::Error::other)?,
        )?;
        fs::rename(&temporary, undo_path(undo_dir))?;
    }
    run(runner, env, &["set", &guid.to_lowercase()]).map(|_| ())
}

/// Puts back the plan that was active before FusionPC first switched. Returns its id, or `None`
/// if there is nothing to put back.
pub fn undo(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    undo_dir: &Path,
) -> io::Result<Option<String>> {
    let Some(saved) = load_undo(undo_dir)? else {
        return Ok(None);
    };
    let plans = list(runner, env)?;
    if plans
        .iter()
        .any(|p| p.guid.eq_ignore_ascii_case(&saved.original))
    {
        run(runner, env, &["set", &saved.original])?;
    }
    // The record is gone either way; a plan that was deleted cannot be put back.
    let _ = crate::delete::delete_path(
        &undo_path(undo_dir),
        &std::sync::atomic::AtomicBool::new(false),
    )?;
    Ok(Some(saved.original))
}

/// Adds the built-in Ultimate Performance plan to the list (a copy of the template).
pub fn add_ultimate(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
) -> io::Result<()> {
    run(runner, env, &["duplicate", ULTIMATE_TEMPLATE]).map(|_| ())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Use(usize),
    PutBack,
    AddUltimate,
}

/// The plans and the plan FusionPC would put back, as read.
pub type Read = Result<(Vec<Plan>, Option<String>), String>;

/// The plans and what Put back would restore. Quick; read-only.
pub fn read() -> Read {
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    let plans = list(&runner, &crate::scan::system_env).map_err(|e| e.to_string())?;
    let original = crate::appsettings::data_dir().and_then(|dir| original(&dir).ok().flatten());
    Ok((plans, original))
}

/// Switches, puts back or adds a plan, and says what happened.
pub fn carry_out(work: Work, plans: &[Plan]) -> Result<String, String> {
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    let dir = crate::appsettings::data_dir().ok_or("FusionPC could not find its data folder")?;
    match work {
        Work::Use(index) => {
            let plan = plans.get(index).ok_or("that plan is gone")?;
            set_active(&runner, &crate::scan::system_env, &plan.guid, &dir)
                .map(|()| format!("Now using {}.", plan.name))
        }
        Work::PutBack => undo(&runner, &crate::scan::system_env, &dir).map(|back| match back {
            Some(_) => "The plan you had before is back.".to_string(),
            None => "There was nothing to put back.".to_string(),
        }),
        Work::AddUltimate => add_ultimate(&runner, &crate::scan::system_env)
            .map(|()| "Ultimate Performance was added to the list.".to_string()),
    }
    .map_err(|e| e.to_string())
}

/// What a plan is for, in plain words, for Windows' own plans; others are the maker's.
pub fn about(plan: &Plan) -> &'static str {
    match plan.guid.as_str() {
        "381b4222-f694-41f0-9685-ff5bb260df2e" => {
            "Fast when you need it, saves power when you do not. Right for almost everyone."
        }
        "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c" => {
            "Keeps the processor ready at all times. Uses more power and makes a laptop warmer."
        }
        "a1841308-3541-4fab-bc81-f71556f20b4a" => {
            "Slows the PC down to make the battery last longer."
        }
        _ if is_ultimate(plan) => {
            "Never lets anything sleep to save power. For desktop PCs doing heavy work; it uses the most power."
        }
        _ => "A plan made by your PC's maker or another program.",
    }
}

pub fn is_ultimate(plan: &Plan) -> bool {
    plan.name.to_lowercase().contains("ultimate")
}

/// The line under the title: still reading, why Windows did not list the plans, or the plan in
/// use.
pub fn status_line(read: Option<&Read>) -> String {
    match read {
        None => "Looking at the power plans…".into(),
        Some(Err(why)) => format!("Windows did not list the power plans: {why}"),
        Some(Ok((plans, _))) => match plans.iter().find(|p| p.active) {
            Some(plan) => format!(
                "Using {}. A plan decides how Windows balances speed against power use.",
                plan.name
            ),
            None => "A plan decides how Windows balances speed against power use.".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::arguments_allowed as program_allows;
    use crate::process::ProgramOutput;
    use crate::testutil::TempDir;
    use std::cell::RefCell;

    const LIST: &str = "Existing Power Schemes (* Active)\n-----------------------------------\nPower Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced) *\nPower Scheme GUID: 8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c  (High performance)\nGUID du modèle d'alimentation : a1841308-3541-4fab-bc81-f71556f20b4a  (Économies d'énergie)\n";

    struct Fake {
        calls: RefCell<Vec<String>>,
        active: RefCell<String>,
    }

    impl CommandRunner for Fake {
        fn run(&self, p: &Path, args: &[String], _t: Duration) -> io::Result<ProgramOutput> {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            assert!(program_allows(&name, args), "{name} {args:?}");
            self.calls.borrow_mut().push(args[1..].join(" "));
            if args == ["power", "list"] {
                let active = self.active.borrow().clone();
                let text = LIST
                    .replace(" *\n", "\n")
                    .lines()
                    .map(|l| {
                        if l.contains(active.as_str()) {
                            format!("{l} *")
                        } else {
                            l.to_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                return Ok(ProgramOutput {
                    code: Some(0),
                    stdout: text,
                    stderr: String::new(),
                });
            }
            if let ["power", "set", guid] = args
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice()
            {
                *self.active.borrow_mut() = (*guid).to_string();
            }
            Ok(ProgramOutput {
                code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    fn env() -> (TempDir, impl Fn(&str) -> Option<String>) {
        let dir = TempDir::new();
        dir.write("windows/System32/powercfg.exe", 1);
        let r = dir.path().join("windows").to_string_lossy().into_owned();
        (dir, move |n: &str| {
            n.eq_ignore_ascii_case("SystemRoot").then(|| r.clone())
        })
    }

    #[test]
    fn the_list_is_read_in_any_language_and_the_star_marks_the_active_plan() {
        let plans = parse_list(LIST);
        assert_eq!(plans.len(), 3);
        assert_eq!(plans[0].name, "Balanced");
        assert!(plans[0].active && !plans[1].active && !plans[2].active);
        assert_eq!(plans[2].name, "Économies d'énergie");
        assert_eq!(plans[1].guid, "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c");
        assert!(parse_list("nothing here").is_empty());
    }

    #[test]
    fn only_plan_ids_and_the_two_read_commands_pass_the_allowlist() {
        assert!(arguments_allowed(&["/list"]) && arguments_allowed(&["/getactivescheme"]));
        assert!(arguments_allowed(&[
            "/setactive",
            "381b4222-f694-41f0-9685-ff5bb260df2e"
        ]));
        assert!(arguments_allowed(&["/duplicatescheme", ULTIMATE_TEMPLATE]));
        for bad in [
            vec!["/setactive", "SCHEME_BALANCED"],
            vec!["/setactive", "381b4222-f694-41f0-9685-ff5bb260df2"],
            vec!["/setactive", "381b4222-f694-41f0-9685-ff5bb260df2eX"],
            vec!["/delete", "381b4222-f694-41f0-9685-ff5bb260df2e"],
            vec!["/duplicatescheme", "381b4222-f694-41f0-9685-ff5bb260df2e"],
            vec!["/restoredefaultschemes"],
            vec!["/import", r"C:\x.pow"],
            vec!["/setactive"],
        ] {
            assert!(!arguments_allowed(&bad), "{bad:?}");
        }
    }

    #[test]
    fn switching_saves_the_original_once_and_undo_puts_it_back() {
        let (dir, e) = env();
        let undo_dir = dir.path().join("data");
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
            active: RefCell::new("381b4222-f694-41f0-9685-ff5bb260df2e".into()),
        };
        set_active(&fake, &e, "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c", &undo_dir).expect("switches");
        assert_eq!(
            original(&undo_dir).expect("read").as_deref(),
            Some("381b4222-f694-41f0-9685-ff5bb260df2e")
        );
        set_active(&fake, &e, "a1841308-3541-4fab-bc81-f71556f20b4a", &undo_dir)
            .expect("switches again");
        assert_eq!(
            original(&undo_dir).expect("read").as_deref(),
            Some("381b4222-f694-41f0-9685-ff5bb260df2e"),
            "still the very first plan"
        );
        let back = undo(&fake, &e, &undo_dir).expect("undo");
        assert_eq!(
            back.as_deref(),
            Some("381b4222-f694-41f0-9685-ff5bb260df2e")
        );
        assert_eq!(
            *fake.active.borrow(),
            "381b4222-f694-41f0-9685-ff5bb260df2e"
        );
        assert!(original(&undo_dir).expect("read").is_none());
        assert!(undo(&fake, &e, &undo_dir).expect("nothing left").is_none());
    }

    #[test]
    fn an_unknown_plan_is_refused_and_a_damaged_undo_file_stops_changes() {
        let (dir, e) = env();
        let undo_dir = dir.path().join("data");
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
            active: RefCell::new("381b4222-f694-41f0-9685-ff5bb260df2e".into()),
        };
        assert!(set_active(&fake, &e, "00000000-0000-0000-0000-000000000000", &undo_dir).is_err());
        assert!(
            !fake
                .calls
                .borrow()
                .iter()
                .any(|c| c.starts_with("/setactive"))
        );
        fs::create_dir_all(&undo_dir).expect("mkdir");
        fs::write(undo_path(&undo_dir), "{ nope").expect("damage");
        assert!(set_active(&fake, &e, "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c", &undo_dir).is_err());
        assert!(
            !fake
                .calls
                .borrow()
                .iter()
                .any(|c| c.starts_with("/setactive"))
        );
    }

    fn ui_plan(guid: &str, name: &str, active: bool) -> Plan {
        Plan {
            guid: guid.into(),
            name: name.into(),
            active,
        }
    }

    #[test]
    fn windows_plans_are_explained_and_others_are_the_makers() {
        assert!(
            about(&ui_plan(
                "381b4222-f694-41f0-9685-ff5bb260df2e",
                "Balanced",
                true
            ))
            .contains("almost everyone")
        );
        assert!(
            about(&ui_plan(
                "11111111-1111-1111-1111-111111111111",
                "Ultimate Performance",
                false
            ))
            .contains("desktop")
        );
        assert!(
            about(&ui_plan(
                "22222222-2222-2222-2222-222222222222",
                "Lenovo Quiet",
                false
            ))
            .contains("maker")
        );
    }

    #[test]
    fn the_status_line_names_the_plan_in_use() {
        assert!(status_line(None).starts_with("Looking"));
        let read: Read = Ok((
            vec![ui_plan(
                "381b4222-f694-41f0-9685-ff5bb260df2e",
                "Balanced",
                true,
            )],
            None,
        ));
        assert!(status_line(Some(&read)).starts_with("Using Balanced."));
        let failed: Read = Err("no answer".into());
        assert!(status_line(Some(&failed)).ends_with("no answer"));
    }
}
