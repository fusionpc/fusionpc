//! Background work that starts with Windows besides the Startup page's list: scheduled tasks that
//! run at sign-in or boot, and services that start automatically.
//!
//! Only things that are not part of Windows can be changed: tasks outside `\Microsoft\`, and
//! services whose program is not in the Windows folder or under a Microsoft folder. Changing
//! means switching a task off (it stays, and can be switched back on) or setting a service to
//! start manually instead of automatically; nothing is ever deleted or stopped.

//!
//! Lists come from Task Scheduler's and the Service Control Manager's own interfaces
//! (`fusionpc_win::tasks`, `fusionpc_win::services`); changes are FusionPC's own `task` and
//! `service` actions ([`crate::builtin`]), so they pass the allowlist and reach the audit log.

use std::io;
use std::time::Duration;

use serde::Serialize;

use crate::commands::resolve_system_program;
use crate::process::CommandRunner;

// ----- scheduled tasks -----

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Task {
    pub name: String,
    /// The folder, like `\Vendor\` (always starts and ends with a backslash).
    pub path: String,
    pub enabled: bool,
    /// When it starts: `Logon`, `Boot`.
    pub triggers: Vec<String>,
    pub author: String,
}

impl Task {
    /// `\Vendor\Name`.
    pub fn full_name(&self) -> String {
        format!("{}{}", self.path, self.name)
    }

    /// The name to show: the task's own name, with its folder after it in brackets when it is not
    /// Task Scheduler's top folder (`Update Task (Adobe)`), so two tasks of one name stay apart.
    pub fn shown_name(&self) -> String {
        let folder = self.path.trim_matches('\\');
        if folder.is_empty() {
            self.name.clone()
        } else {
            format!("{} ({folder})", self.name)
        }
    }

    /// Whether this task is part of Windows (anything under `\Microsoft\`).
    pub fn is_windows(&self) -> bool {
        self.path.to_lowercase().starts_with(r"\microsoft\")
    }

    /// Whether FusionPC will switch it.
    pub fn can_change(&self) -> bool {
        !self.is_windows() && valid_task_path(&self.path) && valid_task_name(&self.name)
    }
}

fn name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'_' | b'-' | b'{' | b'}' | b'(' | b')')
}

pub fn valid_task_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 200 && name.bytes().all(name_char)
}

/// `\` or `\Folder\Sub\`.
pub fn valid_task_path(path: &str) -> bool {
    path.starts_with('\\')
        && path.ends_with('\\')
        && path.len() <= 400
        && path
            .trim_matches('\\')
            .split('\\')
            .all(|part| path == "\\" || valid_task_name(part))
}

/// Only the tasks that start at sign-in or boot, from Task Scheduler's list, Windows' own last.
pub fn from_listing(listing: Vec<fusionpc_win::tasks::Task>) -> Vec<Task> {
    use fusionpc_win::tasks::Trigger;
    let mut tasks: Vec<Task> = listing
        .into_iter()
        .filter_map(|t| {
            let mut triggers: Vec<String> = Vec::new();
            for trigger in &t.triggers {
                if matches!(trigger, Trigger::Logon | Trigger::Boot)
                    && !triggers.iter().any(|w| w == trigger.word())
                {
                    triggers.push(trigger.word().to_string());
                }
            }
            (!triggers.is_empty()).then_some(Task {
                name: t.name,
                path: t.folder,
                enabled: t.enabled,
                triggers,
                author: t.author,
            })
        })
        .collect();
    tasks.sort_by_key(|t| (t.is_windows(), t.full_name().to_lowercase()));
    tasks
}

// ----- services -----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum StartMode {
    Auto,
    Manual,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Service {
    pub name: String,
    pub display: String,
    pub running: bool,
    pub start: StartMode,
    /// Starts automatically, but a little after Windows has finished starting ("delayed start").
    pub delayed: bool,
    pub path: String,
    /// Not part of Windows, as far as the program's location says.
    pub third_party: bool,
}

impl Service {
    /// Whether FusionPC will change when it starts.
    pub fn can_change(&self) -> bool {
        self.third_party && valid_service_name(&self.name) && self.start != StartMode::Disabled
    }
}

pub fn valid_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Marks which automatic services are set to a delayed start, from the service's own setting in
/// the registry.
pub fn mark_delayed(services: &mut [Service], reg: &dyn crate::registry::Registry) {
    for service in services.iter_mut().filter(|s| s.start == StartMode::Auto) {
        if !valid_service_name(&service.name) {
            continue;
        }
        service.delayed = reg
            .get(
                crate::registry::Hive::LocalMachine,
                crate::registry::View::Native,
                &format!(r"SYSTEM\CurrentControlSet\Services\{}", service.name),
                "DelayedAutostart",
            )
            .ok()
            .flatten()
            .and_then(|v| v.as_dword())
            == Some(1);
    }
}

fn program_of(path_name: &str) -> String {
    let text = path_name.trim();
    if let Some(rest) = text.strip_prefix('"') {
        return rest.split('"').next().unwrap_or("").to_string();
    }
    match text.to_lowercase().find(".exe") {
        Some(i) => text[..i + 4].to_string(),
        None => text.to_string(),
    }
}

fn is_windows_program(program: &str, system_root: &str) -> bool {
    let lower = program.to_lowercase().replace('/', "\\");
    let root = system_root.trim_end_matches('\\').to_lowercase();
    (!root.is_empty() && lower.starts_with(&format!("{root}\\")))
        || lower.contains(r"\microsoft")
        || lower.contains(r"\windows defender")
        // Windows' own folders in Program Files: Windows Media Player, Windows Mail, Windows NT...
        || lower.contains(r"\program files\windows ")
        || lower.contains(r"\program files (x86)\windows ")
        || lower.contains(r"\windowsapps\microsoft.")
        || lower.is_empty()
}

/// The services from the Service Control Manager's list. `system_root` is the Windows folder,
/// which decides what is Windows. Third-party ones come first.
pub fn from_services(
    listing: Vec<fusionpc_win::services::Service>,
    system_root: &str,
) -> Vec<Service> {
    use fusionpc_win::services::{Start, State};
    let mut services: Vec<Service> = listing
        .into_iter()
        .filter_map(|s| {
            let start = match s.start {
                Start::Auto => StartMode::Auto,
                Start::Manual => StartMode::Manual,
                Start::Disabled => StartMode::Disabled,
                // Drivers' start types; the list holds only services.
                Start::Boot | Start::System => return None,
            };
            Some(Service {
                third_party: !is_windows_program(&program_of(&s.path), system_root),
                running: s.state == State::Running,
                delayed: start == StartMode::Auto && s.delayed,
                name: s.name,
                display: s.display,
                path: s.path,
                start,
            })
        })
        .collect();
    services.sort_by_key(|s| (!s.third_party, s.display.to_lowercase()));
    services
}

// ----- running them -----

/// Runs FusionPC's own action `args` through `runner` (so it is checked and recorded).
fn act(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    args: &[&str],
) -> io::Result<()> {
    let program = resolve_system_program(crate::builtin::PROGRAM, env)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    let output = runner.run(&program, &args, Duration::from_secs(90))?;
    if output.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Windows said: {}",
            output.last_line()
        )))
    }
}

/// The scheduled tasks that start at sign-in or boot.
pub fn tasks(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Vec<Task>> {
    crate::builtin::require_real_windows(env)?;
    fusionpc_win::tasks::list().map(from_listing)
}

/// Switches a task on or off. Refuses Windows' own tasks.
pub fn set_task(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    task: &Task,
    enable: bool,
) -> io::Result<()> {
    if !task.can_change() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is part of Windows or has an unusual name", task.name),
        ));
    }
    let verb = if enable { "enable" } else { "disable" };
    act(runner, env, &["task", verb, &task.path, &task.name])
}

/// The services, Windows' own and others.
pub fn services(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Vec<Service>> {
    crate::builtin::require_real_windows(env)?;
    let root = env("SystemRoot").unwrap_or_default();
    let mut list = fusionpc_win::services::list()?;
    // Some paths are registered as `%ProgramFiles%\...`; expanded, they say where they really are.
    for service in &mut list {
        if let Ok(expanded) = crate::paths::expand_env(&service.path, env) {
            service.path = expanded;
        }
    }
    Ok(from_services(list, &root))
}

/// Sets a third-party service to start automatically or manually. It is not stopped or removed.
pub fn set_service(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    service: &Service,
    auto: bool,
) -> io::Result<()> {
    change_service(runner, env, service, if auto { "auto" } else { "demand" })
}

/// Makes a third-party service that starts automatically start a little after Windows has
/// finished starting instead, so it no longer competes with the sign-in. Setting it to start
/// automatically again with [`set_service`] puts it back.
pub fn set_service_delayed(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    service: &Service,
) -> io::Result<()> {
    if service.start != StartMode::Auto {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} does not start automatically", service.name),
        ));
    }
    change_service(runner, env, service, "delayed-auto")
}

fn change_service(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    service: &Service,
    mode: &str,
) -> io::Result<()> {
    if !service.can_change() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} is part of Windows or cannot be changed here",
                service.name
            ),
        ));
    }
    act(runner, env, &["service", "config", &service.name, mode])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::arguments_allowed;
    use crate::process::ProgramOutput;
    use fusionpc_win::services::{Service as Listed, Start, State};
    use fusionpc_win::tasks::{Task as Scheduled, Trigger};
    use std::cell::RefCell;
    use std::path::Path;

    fn scheduled(name: &str, folder: &str, enabled: bool, triggers: &[Trigger]) -> Scheduled {
        Scheduled {
            name: name.into(),
            folder: folder.into(),
            enabled,
            state: 3,
            author: "A".into(),
            triggers: triggers.to_vec(),
            last_result: 0,
            last_run: None,
            next_run: None,
        }
    }

    fn tasks_sample() -> Vec<Scheduled> {
        vec![
            scheduled(
                "GoogleUpdateTaskMachineCore",
                r"\",
                true,
                &[Trigger::Logon, Trigger::Daily],
            ),
            scheduled(
                "OneDrive Standalone Update Task",
                r"\",
                false,
                &[Trigger::Logon],
            ),
            scheduled(
                "Cleanup",
                r"\Microsoft\Windows\Foo\",
                true,
                &[Trigger::Boot],
            ),
            scheduled("Weekly", r"\Vendor\", true, &[Trigger::Weekly]),
        ]
    }

    fn listed(name: &str, start: Start, state: State, path: &str) -> Listed {
        Listed {
            name: name.into(),
            display: name.into(),
            state,
            start,
            delayed: false,
            path: path.into(),
        }
    }

    fn services_sample() -> Vec<Listed> {
        vec![
            listed(
                "Spooler",
                Start::Auto,
                State::Running,
                r"C:\Windows\System32\spoolsv.exe",
            ),
            listed(
                "WinDefend",
                Start::Auto,
                State::Running,
                r#""C:\ProgramData\Microsoft\Windows Defender\Platform\4.18\MsMpEng.exe""#,
            ),
            listed(
                "AdobeUpdate",
                Start::Auto,
                State::Running,
                r#""C:\Program Files (x86)\Common Files\Adobe\armsvc.exe""#,
            ),
            listed(
                "WMPNetworkSvc",
                Start::Manual,
                State::Stopped,
                r#""C:\Program Files\Windows Media Player\wmpnetwk.exe""#,
            ),
            listed(
                "OldThing",
                Start::Disabled,
                State::Stopped,
                r"C:\Tools\old.exe -k run",
            ),
        ]
    }

    struct Fake {
        calls: RefCell<Vec<String>>,
    }

    impl CommandRunner for Fake {
        fn run(&self, program: &Path, args: &[String], _t: Duration) -> io::Result<ProgramOutput> {
            let name = program
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            assert!(
                arguments_allowed(&name, args),
                "{name} {args:?} must pass the allowlist"
            );
            self.calls
                .borrow_mut()
                .push(format!("{name} {}", args.join(" ")));
            Ok(ProgramOutput {
                code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    fn env(name: &str) -> Option<String> {
        name.eq_ignore_ascii_case("SystemRoot")
            .then(|| r"C:\Windows".to_string())
    }

    #[test]
    fn only_tasks_that_start_at_sign_in_or_boot_are_listed_with_windows_own_last() {
        let tasks = from_listing(tasks_sample());
        let names: Vec<String> = tasks.iter().map(Task::full_name).collect();
        assert_eq!(
            names,
            [
                r"\GoogleUpdateTaskMachineCore",
                r"\OneDrive Standalone Update Task",
                r"\Microsoft\Windows\Foo\Cleanup"
            ]
        );
        assert!(tasks[0].can_change() && tasks[0].enabled);
        assert!(!tasks[1].enabled);
        assert!(!tasks[2].can_change(), "Windows' own task");
        assert_eq!(tasks[0].triggers, ["Logon"]);
        // Shown without the top folder's backslash; a folder goes after the name.
        let shown: Vec<String> = tasks.iter().map(Task::shown_name).collect();
        assert_eq!(
            shown,
            [
                "GoogleUpdateTaskMachineCore",
                "OneDrive Standalone Update Task",
                r"Cleanup (Microsoft\Windows\Foo)"
            ]
        );
    }

    #[test]
    fn task_names_must_be_plain() {
        for (path, name) in [
            (r"\", "a'; calc; '"),
            (r"\", "a$b"),
            (r"\", ""),
            ("Vendor\\", "a"),
            (r"\Vendor", "a"),
            (r"\a'b\", "a"),
            (r"\..\", "a;"),
        ] {
            assert!(
                !(valid_task_path(path) && valid_task_name(name)),
                "{path} {name}"
            );
        }
        assert!(valid_task_path(r"\Vendor\Sub\") && valid_task_name("My Task (1)"));
    }

    #[test]
    fn services_outside_windows_and_microsoft_are_third_party() {
        let services = from_services(services_sample(), r"C:\Windows");
        let by = |n: &str| services.iter().find(|s| s.name == n).expect("present");
        assert!(!by("Spooler").third_party);
        assert!(
            !by("WinDefend").third_party,
            "a Microsoft folder outside Windows"
        );
        assert!(by("AdobeUpdate").third_party);
        assert!(by("AdobeUpdate").can_change());
        assert!(
            !by("WMPNetworkSvc").third_party,
            "Windows' own folder in Program Files"
        );
        assert!(
            by("OldThing").third_party && !by("OldThing").can_change(),
            "already disabled"
        );
        assert_eq!(services[0].name, "AdobeUpdate", "third-party first");
    }

    #[test]
    fn changes_go_through_the_allowlist_and_windows_own_things_never_reach_it() {
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
        };
        let tasks = from_listing(tasks_sample());
        set_task(&fake, &env, &tasks[0], false).expect("disables");
        assert!(set_task(&fake, &env, &tasks[2], false).is_err());
        let services = from_services(services_sample(), r"C:\Windows");
        let by = |n: &str| services.iter().find(|s| s.name == n).expect("present");
        set_service(&fake, &env, by("AdobeUpdate"), false).expect("manual");
        set_service_delayed(&fake, &env, by("AdobeUpdate")).expect("delayed");
        assert!(set_service(&fake, &env, by("Spooler"), false).is_err());
        assert_eq!(
            *fake.calls.borrow(),
            [
                r"fusionpc task disable \ GoogleUpdateTaskMachineCore",
                "fusionpc service config AdobeUpdate demand",
                "fusionpc service config AdobeUpdate delayed-auto",
            ]
        );
    }

    #[test]
    fn a_delayed_start_is_read_from_the_list_and_from_the_registry() {
        use crate::registry::fake::FakeRegistry;
        let mut sample = services_sample();
        sample[2].delayed = true;
        let mut list = from_services(sample, r"C:\Windows");
        assert!(
            list.iter()
                .find(|s| s.name == "AdobeUpdate")
                .is_some_and(|s| s.delayed)
        );
        for service in &mut list {
            service.delayed = false;
        }
        let reg = FakeRegistry::default();
        reg.put(
            crate::registry::Hive::LocalMachine,
            crate::registry::View::Native,
            r"SYSTEM\CurrentControlSet\Services\AdobeUpdate",
            "DelayedAutostart",
            crate::registry::Value::dword(1),
        );
        mark_delayed(&mut list, &reg);
        assert!(
            list.iter()
                .find(|s| s.name == "AdobeUpdate")
                .is_some_and(|s| s.delayed)
        );
        assert!(
            list.iter()
                .filter(|s| s.name != "AdobeUpdate")
                .all(|s| !s.delayed)
        );
    }
}
