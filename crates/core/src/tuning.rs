//! Services tuning: a short, reviewed list of Windows services that can safely start only when
//! needed instead of every time Windows starts.
//!
//! Only the services named in [`CANDIDATES`] can be changed, and only between "automatic" and
//! "manual" (FusionPC's own `service config <name> demand` action). Manual does not stop a service or take it away:
//! Windows still starts it when something asks for it. Before the first change the original start
//! type is saved in `services-undo.json`, and "put back" restores exactly that. Security services
//! are never on the list.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::background::{Service, StartMode};
use crate::commands::resolve_system_program;
use crate::process::CommandRunner;
use crate::registry::{Hive, Registry, View};

#[derive(Debug, Clone, Copy)]
pub struct Candidate {
    pub name: &'static str,
    pub display: &'static str,
    /// In plain words: what it does and why it can wait.
    pub why: &'static str,
    /// What the person gives up.
    pub cost: &'static str,
}

/// The reviewed list. Adding to it is a deliberate change to this file.
pub const CANDIDATES: &[Candidate] = &[
    Candidate {
        name: "MapsBroker",
        display: "Downloaded Maps Manager",
        why: "Keeps offline maps up to date in the background. Only the Maps app uses it.",
        cost: "Offline maps update only when you open the Maps app.",
    },
    Candidate {
        name: "DiagTrack",
        display: "Connected User Experiences and Telemetry",
        why: "Collects and sends diagnostic data to Microsoft.",
        cost: "Windows may still start it for its own reasons; it just no longer starts every time.",
    },
    Candidate {
        name: "SysMain",
        display: "SysMain (Superfetch)",
        why: "Pre-loads apps into memory. It helps hard disks, but does little on an SSD.",
        cost: "Apps may open a moment slower on a hard disk.",
    },
    Candidate {
        name: "TrkWks",
        display: "Distributed Link Tracking Client",
        why: "Keeps shortcuts working when files move between PCs on a company network.",
        cost: "None on a home PC.",
    },
    Candidate {
        name: "WSearch",
        display: "Windows Search",
        why: "Indexes files so searching is fast. It uses the disk while it indexes.",
        cost: "Searching files and Outlook mail gets slower until Windows starts the index.",
    },
    Candidate {
        name: "lfsvc",
        display: "Geolocation Service",
        why: "Lets apps ask where this PC is.",
        cost: "Apps that use your location start it themselves when they need it.",
    },
];

pub fn find(name: &str) -> Option<&'static Candidate> {
    CANDIDATES
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(name))
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub name: &'static str,
    pub display: &'static str,
    pub why: &'static str,
    pub cost: &'static str,
    /// Whether this PC has the service at all.
    pub present: bool,
    pub manual: bool,
    /// Whether FusionPC changed it (and can put it back).
    pub changed: bool,
}

// ----- undo -----

fn undo_path(dir: &Path) -> PathBuf {
    dir.join("services-undo.json")
}

/// Service name to the start type it had: `auto` or `delayed-auto`.
fn load_undo(dir: &Path) -> io::Result<BTreeMap<String, String>> {
    match fs::read_to_string(undo_path(dir)) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the services undo file is damaged: {e}"),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

fn save_undo(dir: &Path, map: &BTreeMap<String, String>) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = undo_path(dir);
    let temporary = path.with_extension("json.tmp");
    fs::write(
        &temporary,
        serde_json::to_string_pretty(map).map_err(io::Error::other)?,
    )?;
    fs::rename(&temporary, path)
}

/// Names of services FusionPC changed and can put back.
pub fn changed(dir: &Path) -> io::Result<Vec<&'static Candidate>> {
    Ok(load_undo(dir)?.keys().filter_map(|n| find(n)).collect())
}

fn delayed(reg: &dyn Registry, name: &str) -> bool {
    reg.get(
        Hive::LocalMachine,
        View::Native,
        &format!(r"SYSTEM\CurrentControlSet\Services\{name}"),
        "DelayedAutostart",
    )
    .ok()
    .flatten()
    .and_then(|v| v.as_dword())
        == Some(1)
}

fn sc(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    name: &str,
    mode: &str,
) -> io::Result<()> {
    let program = resolve_system_program(crate::builtin::PROGRAM, env)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let args = vec![
        "service".to_string(),
        "config".to_string(),
        name.to_string(),
        mode.to_string(),
    ];
    let output = runner.run(&program, &args, Duration::from_secs(30))?;
    if output.success() {
        Ok(())
    } else {
        Err(io::Error::other(output.last_line()))
    }
}

/// The list with this PC's state for each service, from `installed` (see
/// [`crate::background::services`]).
pub fn status(installed: &[Service], undo_dir: &Path) -> io::Result<Vec<Status>> {
    let undo = load_undo(undo_dir)?;
    Ok(CANDIDATES
        .iter()
        .map(|c| {
            let found = installed
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(c.name));
            Status {
                name: c.name,
                display: c.display,
                why: c.why,
                cost: c.cost,
                present: found.is_some(),
                manual: found.is_some_and(|s| s.start != StartMode::Auto),
                changed: undo.contains_key(c.name),
            }
        })
        .collect())
}

/// Sets a listed service to start only when needed. Its original start type is saved first.
pub fn set_manual(
    reg: &dyn Registry,
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    installed: &[Service],
    name: &str,
    undo_dir: &Path,
) -> io::Result<()> {
    let candidate = find(name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "that service is not on the reviewed list",
        )
    })?;
    let service = installed
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(candidate.name))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "this PC does not have that service",
            )
        })?;
    if service.start != StartMode::Auto {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "it already does not start automatically",
        ));
    }
    let mut undo = load_undo(undo_dir)?;
    undo.entry(candidate.name.to_string()).or_insert_with(|| {
        if delayed(reg, candidate.name) {
            "delayed-auto".to_string()
        } else {
            "auto".to_string()
        }
    });
    save_undo(undo_dir, &undo)?;
    sc(runner, env, candidate.name, "demand")
}

/// Puts a service back to the start type it had before FusionPC changed it.
pub fn restore(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    name: &str,
    undo_dir: &Path,
) -> io::Result<()> {
    let candidate = find(name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "that service is not on the reviewed list",
        )
    })?;
    let mut undo = load_undo(undo_dir)?;
    let mode = undo.get(candidate.name).cloned().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "FusionPC has not changed that service",
        )
    })?;
    sc(runner, env, candidate.name, &mode)?;
    undo.remove(candidate.name);
    save_undo(undo_dir, &undo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::arguments_allowed;
    use crate::process::ProgramOutput;
    use crate::registry::Value;
    use crate::registry::fake::FakeRegistry;
    use crate::testutil::TempDir;
    use std::cell::RefCell;

    struct Fake {
        calls: RefCell<Vec<String>>,
        stdout: String,
    }

    impl CommandRunner for Fake {
        fn run(&self, p: &Path, args: &[String], _t: Duration) -> io::Result<ProgramOutput> {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            assert!(arguments_allowed(&name, args), "{name} {args:?}");
            self.calls
                .borrow_mut()
                .push(format!("{name} {}", args.join(" ")));
            Ok(ProgramOutput {
                code: Some(0),
                stdout: self.stdout.clone(),
                stderr: String::new(),
            })
        }
    }

    fn listing() -> Vec<Service> {
        use fusionpc_win::services::{Service as Listed, Start, State};
        let one = |name: &str, start| Listed {
            name: name.into(),
            display: name.into(),
            state: State::Running,
            start,
            delayed: false,
            path: r"C:\Windows\system32\svchost.exe -k x".into(),
        };
        crate::background::from_services(
            vec![
                one("SysMain", Start::Auto),
                one("WSearch", Start::Manual),
                one("WinDefend", Start::Auto),
            ],
            r"C:\Windows",
        )
    }

    fn env() -> (TempDir, impl Fn(&str) -> Option<String>) {
        let dir = TempDir::new();
        let r = dir.path().join("windows").to_string_lossy().into_owned();
        (dir, move |n: &str| {
            n.eq_ignore_ascii_case("SystemRoot").then(|| r.clone())
        })
    }

    #[test]
    fn the_list_is_short_and_has_no_security_services() {
        assert!(CANDIDATES.len() <= 10);
        for c in CANDIDATES {
            assert!(c.why.len() > 20 && c.cost.len() > 5, "{}", c.name);
            for banned in [
                "defend", "mpssvc", "wscsvc", "eventlog", "wuauserv", "bits", "rpcss", "winmgmt",
                "security", "firewall",
            ] {
                assert!(!c.name.to_lowercase().contains(banned), "{}", c.name);
            }
        }
        assert!(find("sysmain").is_some() && find("WinDefend").is_none());
    }

    #[test]
    fn status_reports_present_and_manual_services_from_the_listing() {
        let dir = TempDir::new();
        let states = status(&listing(), &dir.path().join("data")).expect("status");
        let by = |n: &str| states.iter().find(|s| s.name == n).expect("present");
        assert!(by("SysMain").present && !by("SysMain").manual);
        assert!(by("WSearch").manual);
        assert!(!by("MapsBroker").present);
    }

    #[test]
    fn setting_manual_saves_the_original_start_type_and_restoring_puts_it_back() {
        let (dir, e) = env();
        let undo_dir = dir.path().join("data");
        let reg = FakeRegistry::default();
        reg.put(
            Hive::LocalMachine,
            View::Native,
            r"SYSTEM\CurrentControlSet\Services\SysMain",
            "DelayedAutostart",
            Value::dword(1),
        );
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
            stdout: String::new(),
        };
        set_manual(&reg, &fake, &e, &listing(), "SysMain", &undo_dir).expect("changes");
        assert!(
            fake.calls
                .borrow()
                .last()
                .expect("call")
                .ends_with("service config SysMain demand")
        );
        assert_eq!(changed(&undo_dir).expect("read").len(), 1);
        restore(&fake, &e, "SysMain", &undo_dir).expect("restores");
        assert!(
            fake.calls
                .borrow()
                .last()
                .expect("call")
                .ends_with("service config SysMain delayed-auto")
        );
        assert!(changed(&undo_dir).expect("read").is_empty());
    }

    #[test]
    fn anything_off_the_list_or_already_manual_or_missing_is_refused() {
        let (dir, e) = env();
        let undo_dir = dir.path().join("data");
        let reg = FakeRegistry::default();
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
            stdout: String::new(),
        };
        assert_eq!(
            set_manual(&reg, &fake, &e, &listing(), "WinDefend", &undo_dir)
                .expect_err("off the list")
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(
            set_manual(&reg, &fake, &e, &listing(), "WSearch", &undo_dir).is_err(),
            "already manual"
        );
        assert!(
            set_manual(&reg, &fake, &e, &listing(), "MapsBroker", &undo_dir).is_err(),
            "not on this PC"
        );
        assert!(
            restore(&fake, &e, "SysMain", &undo_dir).is_err(),
            "never changed"
        );
        assert!(!fake.calls.borrow().iter().any(|c| c.contains("config")));
        fs::create_dir_all(&undo_dir).expect("mkdir");
        fs::write(undo_path(&undo_dir), "{ nope").expect("damage");
        assert!(set_manual(&reg, &fake, &e, &listing(), "SysMain", &undo_dir).is_err());
        assert!(!fake.calls.borrow().iter().any(|c| c.contains("config")));
    }
}
