//! The Startup page's lower sections as data and words (`crate::background` and `crate::tuning`
//! do the work): Windows services that can wait until something needs them, and the scheduled
//! tasks and services other programs added. Windows' own tasks and services are never changed,
//! and nothing is deleted: a task is switched off, a service set to start only when needed.

use std::path::PathBuf;

use crate::background::{self, Service, StartMode, Task};
use crate::tuning::{self, Status};

/// What one click asks for.
#[derive(Clone, Debug)]
pub enum Change {
    /// A task, switched on (true) or off.
    Task(Task, bool),
    /// A service, set to start automatically (true) or only when needed.
    Service(Service, bool),
    /// An automatic service, made to start a little after Windows.
    Delay(Service),
    /// A suggested Windows service: let it wait (true), or put it back.
    Suggested(&'static str, bool),
}

/// The tasks, the services and the suggested ones, each read on its own.
pub type Read = (
    Result<Vec<Task>, String>,
    Result<Vec<Service>, String>,
    Result<Vec<Status>, String>,
);

#[derive(Clone, Debug, Default)]
pub struct BgState {
    /// `None` while Windows is asked.
    pub read: Option<Read>,
    pub loaded: bool,
    pub show_windows: bool,
    pub busy: bool,
    pub note: Option<Result<String, String>>,
}

pub fn undo_dir() -> Option<PathBuf> {
    crate::appsettings::data_dir()
}

/// Asks Windows. A few seconds; read-only.
pub fn read() -> Read {
    let tasks = background::tasks(&crate::scan::system_env).map_err(|e| e.to_string());
    let services = background::services(&crate::scan::system_env).map_err(|e| e.to_string());
    let suggested = match (undo_dir(), &services) {
        (Some(dir), Ok(list)) => tuning::status(list, &dir).map_err(|e| e.to_string()),
        (Some(_), Err(e)) => Err(e.clone()),
        (None, _) => Ok(Vec::new()),
    };
    (tasks, services, suggested)
}

/// Makes one change and says what it did. Seconds; runs in the background.
pub fn apply(change: &Change) -> Result<String, String> {
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    match change {
        Change::Task(task, on) => {
            background::set_task(&runner, &crate::scan::system_env, task, *on)
                .map(|()| format!("{} is now {}.", task.name, if *on { "on" } else { "off" }))
        }
        Change::Service(service, auto) => {
            background::set_service(&runner, &crate::scan::system_env, service, *auto).map(|()| {
                format!(
                    "{} will start {} from the next restart.",
                    service.display,
                    if *auto {
                        "automatically"
                    } else {
                        "only when needed"
                    }
                )
            })
        }
        Change::Delay(service) => {
            background::set_service_delayed(&runner, &crate::scan::system_env, service).map(|()| {
                format!(
                    "{} will start a little after Windows has started, from the next restart.",
                    service.display
                )
            })
        }
        Change::Suggested(name, wait) => {
            let dir = undo_dir().ok_or("FusionPC could not find its data folder")?;
            let display = tuning::find(name).map_or(*name, |c| c.display);
            if *wait {
                let installed =
                    background::services(&crate::scan::system_env).map_err(|e| e.to_string())?;
                tuning::set_manual(
                    &crate::registry::SystemRegistry,
                    &runner,
                    &crate::scan::system_env,
                    &installed,
                    name,
                    &dir,
                )
                .map(|()| {
                    format!(
                        "{display} will start only when something needs it, from the next restart."
                    )
                })
            } else {
                tuning::restore(&runner, &crate::scan::system_env, name, &dir)
                    .map(|()| format!("{display} starts as it did before."))
            }
        }
    }
    .map_err(|e| e.to_string())
}

/// The line under a service: how it starts and whether it is running.
pub fn service_line(service: &Service) -> String {
    let start = match service.start {
        StartMode::Auto if service.delayed => "Starts a little after Windows",
        StartMode::Auto => "Starts with Windows",
        StartMode::Manual => "Starts only when needed",
        StartMode::Disabled => "Disabled",
    };
    let state = if service.running {
        "running now"
    } else {
        "not running"
    };
    let mut line = format!("{start} \u{b7} {state}");
    if !service.third_party {
        line.push_str(" \u{b7} part of Windows");
    }
    line
}

pub fn task_line(task: &Task) -> String {
    let when = task
        .triggers
        .iter()
        .map(|t| match t.as_str() {
            "Logon" => "when you sign in",
            "Boot" => "when Windows starts",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" and ");
    let mut line = format!("Runs {when}");
    if !task.author.is_empty() {
        line.push_str(&format!(" \u{b7} added by {}", task.author));
    }
    line
}

pub fn summary(state: &BgState) -> String {
    let Some((tasks, services, _)) = &state.read else {
        return "Looking at what else starts by itself…".into();
    };
    let tasks = tasks
        .as_ref()
        .map_or(0, |l| l.iter().filter(|t| !t.is_windows()).count());
    let services = services
        .as_ref()
        .map_or(0, |l| l.iter().filter(|s| s.third_party).count());
    format!(
        "{} and {} from other programs also start by themselves.",
        count(tasks, "task", "tasks"),
        count(services, "service", "services")
    )
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(start: StartMode, delayed: bool, third_party: bool) -> Service {
        Service {
            name: "Svc".into(),
            display: "A service".into(),
            running: true,
            start,
            delayed,
            path: String::new(),
            third_party,
        }
    }

    #[test]
    fn a_service_says_how_it_starts() {
        assert_eq!(
            service_line(&service(StartMode::Auto, false, true)),
            "Starts with Windows \u{b7} running now"
        );
        assert_eq!(
            service_line(&service(StartMode::Auto, true, false)),
            "Starts a little after Windows \u{b7} running now \u{b7} part of Windows"
        );
    }

    #[test]
    fn a_task_says_when_it_runs_and_who_added_it() {
        let task = Task {
            name: "Updater".into(),
            path: r"\Vendor\".into(),
            enabled: true,
            triggers: vec!["Logon".into(), "Boot".into()],
            author: "Vendor Inc".into(),
        };
        assert_eq!(
            task_line(&task),
            "Runs when you sign in and when Windows starts \u{b7} added by Vendor Inc"
        );
    }

    #[test]
    fn the_subtitle_counts_only_other_programs() {
        let mut state = BgState::default();
        assert!(summary(&state).starts_with("Looking"));
        let task = |path: &str| Task {
            name: "T".into(),
            path: path.into(),
            enabled: true,
            triggers: vec!["Logon".into()],
            author: String::new(),
        };
        state.read = Some((
            Ok(vec![task(r"\Vendor\"), task(r"\Microsoft\Windows\")]),
            Ok(vec![
                service(StartMode::Auto, false, true),
                service(StartMode::Auto, false, false),
            ]),
            Ok(vec![]),
        ));
        assert!(summary(&state).starts_with("1 task and 1 service"));
    }
}
