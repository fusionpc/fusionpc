//! FusionPC's own actions: steps a Windows program could do (`ipconfig`, `wevtutil`,
//! `powercfg /hibernate`, `cleanmgr`, `sc`), done in this process through Windows' APIs
//! (`fusionpc_win`).
//!
//! They keep the shape of a program step, `fusionpc <action> <arguments>`, so plans, the
//! allowlist, the audit log and the test fakes treat them like any other step; the runner
//! ([`crate::process::SystemRunner`]) calls [`run`] instead of starting a process. Nothing is
//! started for them, ever.

use std::time::Duration;

use crate::commands::ALLOWED_EVENT_LOGS;
use crate::process::ProgramOutput;

/// The name a built-in step uses in place of a program.
pub const PROGRAM: &str = "fusionpc";

/// Disk Cleanup handlers FusionPC may run (see `fusionpc_win::diskcleanup`).
pub const DISK_CLEANUP_HANDLERS: &[&str] =
    &["Delivery Optimization Files", "Previous Installations"];

/// Services a built-in step may stop and start: the cleaner's and the repairs'.
fn controllable(service: &str) -> bool {
    crate::commands::ALLOWED_SERVICES.contains(&service)
        || crate::repair::REPAIR_SERVICES.contains(&service)
}

/// How long a stop or start may take before the step fails.
const SERVICE_WAIT: Duration = Duration::from_secs(60);

/// Whether `env` points at the Windows this PC really runs. The command line's tests start it with
/// `%SystemRoot%` in a temporary folder so no program of the real Windows can be found; FusionPC's
/// own actions keep that promise by refusing to run there.
pub fn real_windows(env: &dyn Fn(&str) -> Option<String>) -> bool {
    let (Some(claimed), Some(real)) = (env("SystemRoot"), fusionpc_win::windows_folder()) else {
        return false;
    };
    claimed
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(&real.to_string_lossy())
}

/// [`real_windows`] as an error to return early with.
pub fn require_real_windows(env: &dyn Fn(&str) -> Option<String>) -> std::io::Result<()> {
    if real_windows(env) {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "%SystemRoot% is not the real Windows folder (another program may have changed it), so FusionPC starts nothing",
        ))
    }
}

/// True if `args` (after the program name) is one of the built-in actions with acceptable
/// arguments.
pub fn allowed(args: &[&str]) -> bool {
    match args {
        ["flush-dns"] | ["restore-point"] => true,
        ["hibernate", "off" | "on"] => true,
        ["reserved-storage", ..] => crate::reserves::allowed(args),
        ["clear-event-log", log] => ALLOWED_EVENT_LOGS.contains(log),
        ["disk-cleanup", handler] => DISK_CLEANUP_HANDLERS.contains(handler),
        ["service", "stop" | "start", name] => controllable(name),
        [
            "service",
            "config",
            name,
            "auto" | "demand" | "delayed-auto",
        ] => crate::background::valid_service_name(name),
        ["care-task", rest @ ..] => crate::schedule::arguments_allowed(rest),
        ["drivers", ..] => crate::driverbackup::arguments_allowed(args),
        ["wipe-free-space", drive] => crate::commands::is_drive(drive),
        [
            "firewall"
            | "defender"
            | "smartscreen"
            | "smartscreen-store"
            | "smartscreen-edge-pua"
            | "driver-blocklist"
            | "lsa"
            | "memory-integrity"
            | "autoplay"
            | "uac"
            | "rdp",
            ..,
        ] => crate::protect::allowed(args),
        ["feature", ..] => crate::features::allowed(args),
        ["dns", ..] => crate::dns::allowed(args),
        ["restore-space", ..] => crate::restorepoints::space_allowed(args),
        ["power", "list"] => true,
        ["power", "set", guid] => crate::power::is_guid(guid),
        ["power", "duplicate", guid] => *guid == crate::power::ULTIMATE_TEMPLATE,
        ["task", "enable" | "disable", folder, name] => {
            crate::background::valid_task_path(folder) && crate::background::valid_task_name(name)
        }
        _ => false,
    }
}

/// Whether a built-in action only reads (most reading is done by calling functions directly,
/// not through steps).
pub fn only_reads(args: &[&str]) -> bool {
    args == ["power", "list"] || args.get(..2) == Some(&["care-task", "/Query"])
}

/// What a built-in action did, in plain words, for the Activity page (`args` after the program).
pub fn describe(args: &[&str]) -> Option<String> {
    let switched = |on: &str| if on == "on" { "on" } else { "off" };
    Some(match args {
        ["flush-dns"] => "Emptied the DNS cache".into(),
        ["restore-point"] => "Made a restore point".into(),
        ["hibernate", state] => format!("Turned hibernation {}", switched(state)),
        ["reserved-storage", state] => format!("Turned reserved storage {}", switched(state)),
        ["clear-event-log", log] => format!("Cleared the {log} event log"),
        ["disk-cleanup", handler] => format!("Cleaned {handler}"),
        ["service", "stop", name] => format!("Stopped the {name} service"),
        ["service", "start", name] => format!("Started the {name} service"),
        ["service", "config", name, mode] => format!(
            "Set the {name} service to start {}",
            match *mode {
                "auto" => "automatically",
                "delayed-auto" => "a little after Windows",
                _ => "only when needed",
            }
        ),
        ["task", verb, _, name] => format!(
            "Switched the task {name} {}",
            if *verb == "enable" { "on" } else { "off" }
        ),
        ["power", "set", _] => "Switched the power plan".into(),
        ["power", "duplicate", _] => "Added the Ultimate Performance power plan".into(),
        ["care-task", "/Create", ..] => "Scheduled automatic care".into(),
        ["care-task", "/Delete", ..] => "Removed automatic care".into(),
        ["care-task", "/Run", ..] => "Started automatic care now".into(),
        ["drivers", "backup", folder] => format!("Backed up the drivers to {folder}"),
        ["drivers", "restore", folder] => format!("Installed the drivers from {folder}"),
        ["wipe-free-space", drive] => format!("Wiped the free space of {drive}"),
        ["firewall", "on", _] => "Turned the firewall on".into(),
        ["firewall", "off", _] => "Turned the firewall off".into(),
        ["smartscreen", "on"] => "Turned SmartScreen on".into(),
        ["smartscreen", "off"] => "Turned SmartScreen off".into(),
        ["smartscreen-store", "on"] => "Turned SmartScreen for Store apps on".into(),
        ["smartscreen-store", "off"] => "Turned SmartScreen for Store apps off".into(),
        ["smartscreen-edge-pua", "on"] => "Turned Edge's unwanted app download blocking on".into(),
        ["smartscreen-edge-pua", "off"] => {
            "Turned Edge's unwanted app download blocking off".into()
        }
        ["driver-blocklist", "on"] => "Turned the vulnerable driver blocklist on".into(),
        ["driver-blocklist", "off"] => "Turned the vulnerable driver blocklist off".into(),
        ["lsa", "on"] => "Turned Local Security Authority protection on".into(),
        ["lsa", "off"] => "Turned Local Security Authority protection off".into(),
        ["autoplay", "block"] => "Turned AutoPlay off".into(),
        ["autoplay", "allow"] => "Turned AutoPlay on".into(),
        ["uac", "default"] => "Put User Account Control back to its default".into(),
        ["rdp", "off"] => "Turned Remote Desktop off".into(),
        ["rdp", "on"] => "Turned Remote Desktop on".into(),
        ["memory-integrity", "off"] => "Turned memory integrity off".into(),
        ["uac", "level", word] => format!("Set User Account Control to {word}"),
        ["dns", "use", id] => format!(
            "Switched DNS to {}, encrypted",
            crate::dns::find(id).map_or(*id, |p| p.name)
        ),
        ["dns", "automatic"] => "Put DNS back to automatic".into(),
        ["restore-space", percent] => format!("Let restore points use {percent}% of the drive"),
        ["defender", "scan", kind] => format!("Ran a {kind} scan with Defender"),
        ["defender", "update"] => "Updated Defender's definitions".into(),
        ["defender", "stop-scan"] => "Stopped Defender's scan".into(),
        ["defender", what, state] => format!(
            "Turned {} {}",
            match *what {
                "realtime" => "real-time protection",
                "pua" => "unwanted app blocking",
                "ransomware" => "ransomware protection",
                "network" => "network protection",
                _ => "automatic sample submission",
            },
            switched(state)
        ),
        ["feature", state, id] => format!(
            "Turned {} {}",
            crate::features::find(id).map_or(*id, |e| e.name),
            switched(state)
        ),
        _ => return None,
    })
}

/// Runs a built-in action that passed [`allowed`]. The result looks like a program's: exit code
/// 0 on success, otherwise Windows' error code (so "already running", 1056, can be told apart)
/// and the message in `stderr`.
pub fn run(args: &[String]) -> ProgramOutput {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if !allowed(&args) {
        return failure(87, format!("{args:?} is not a FusionPC action"));
    }
    if let ["restore-space", percent] = args.as_slice() {
        return match percent
            .parse::<u64>()
            .map_err(|_| std::io::Error::other("not a number"))
            .and_then(crate::restorepoints::set_space)
        {
            Ok(done) => ProgramOutput {
                code: Some(0),
                stdout: done,
                stderr: String::new(),
            },
            Err(error) => failure(error.raw_os_error().unwrap_or(1), plain(&error)),
        };
    }
    if let ["dns", ..] = args.as_slice() {
        let undo = crate::dns::undo_path(&crate::scan::system_env);
        return match undo
            .ok_or_else(|| std::io::Error::other("APPDATA is not set"))
            .and_then(|undo| crate::dns::perform(&args, &undo))
        {
            Ok(done) => ProgramOutput {
                code: Some(0),
                stdout: done,
                stderr: String::new(),
            },
            Err(error) => failure(error.raw_os_error().unwrap_or(1), plain(&error)),
        };
    }
    if let ["feature", verb, id] = args.as_slice() {
        return match crate::features::perform(verb, id) {
            Ok(done) => ProgramOutput {
                code: Some(0),
                stdout: done,
                stderr: String::new(),
            },
            Err(error) => failure(error.raw_os_error().unwrap_or(1), plain(&error)),
        };
    }
    if let [
        "firewall"
        | "defender"
        | "smartscreen"
        | "smartscreen-store"
        | "smartscreen-edge-pua"
        | "driver-blocklist"
        | "lsa"
        | "memory-integrity"
        | "autoplay"
        | "uac"
        | "rdp",
        ..,
    ] = args.as_slice()
    {
        return match crate::protect::perform(&args) {
            Ok(done) => ProgramOutput {
                code: Some(0),
                stdout: done,
                stderr: String::new(),
            },
            Err(error) => failure(error.raw_os_error().unwrap_or(1), plain(&error)),
        };
    }
    if let ["drivers", verb, folder] = args.as_slice() {
        let root = crate::scan::system_env("SystemRoot").unwrap_or_default();
        return match crate::driverbackup::perform(verb, folder, &root) {
            Ok(stdout) => ProgramOutput {
                code: Some(0),
                stdout,
                stderr: String::new(),
            },
            Err(error) => failure(error.raw_os_error().unwrap_or(1), plain(&error)),
        };
    }
    if let ["care-task", rest @ ..] = args.as_slice() {
        return match crate::schedule::perform(rest) {
            Ok(stdout) => ProgramOutput {
                code: Some(0),
                stdout,
                stderr: String::new(),
            },
            Err(error) => failure(error.raw_os_error().unwrap_or(1), plain(&error)),
        };
    }
    if args == ["power", "list"] {
        // Printed the way `powercfg /list` prints, which `crate::power::parse_list` reads.
        return match fusionpc_win::power::plans() {
            Ok(plans) => ProgramOutput {
                code: Some(0),
                stdout: plans
                    .iter()
                    .map(|p| {
                        format!(
                            "Power Scheme GUID: {}  ({}){}\n",
                            p.guid,
                            p.name,
                            if p.active { " *" } else { "" }
                        )
                    })
                    .collect(),
                stderr: String::new(),
            },
            Err(error) => failure(error.raw_os_error().unwrap_or(1), plain(&error)),
        };
    }
    let result = match args.as_slice() {
        ["flush-dns"] => fusionpc_win::system::flush_dns_cache(),
        ["restore-point"] => fusionpc_win::system::create_restore_point("FusionPC")
            .map_err(crate::restorepoints::explain_failure),
        ["hibernate", state] => fusionpc_win::system::set_hibernation(*state == "on"),
        ["reserved-storage", state] => fusionpc_win::features::set_reserved_storage(*state == "on"),
        ["clear-event-log", log] => fusionpc_win::system::clear_event_log(log),
        ["disk-cleanup", handler] => {
            let drive = crate::scan::system_env("SystemDrive").unwrap_or_else(|| "C:".to_string());
            let volume = format!("{}\\", drive.trim_end_matches('\\'));
            fusionpc_win::diskcleanup::purge(handler, &volume).map(|_| ())
        }
        ["service", "stop", name] => fusionpc_win::services::stop(name).and_then(|()| {
            fusionpc_win::services::wait_for(
                name,
                fusionpc_win::services::State::Stopped,
                SERVICE_WAIT,
            )
        }),
        ["service", "start", name] => fusionpc_win::services::start(name).and_then(|()| {
            fusionpc_win::services::wait_for(
                name,
                fusionpc_win::services::State::Running,
                SERVICE_WAIT,
            )
        }),
        ["service", "config", name, mode] => fusionpc_win::services::set_start(
            name,
            match *mode {
                "auto" => fusionpc_win::services::StartMode::Auto,
                "delayed-auto" => fusionpc_win::services::StartMode::DelayedAuto,
                _ => fusionpc_win::services::StartMode::Manual,
            },
        ),
        ["wipe-free-space", drive] => crate::wipe::wipe(&format!("{drive}\\"), None).map(|_| ()),
        ["power", "set", guid] => fusionpc_win::power::set_active(guid),
        ["power", "duplicate", guid] => fusionpc_win::power::duplicate(guid).map(|_| ()),
        ["task", verb, folder, name] => {
            fusionpc_win::tasks::set_enabled(folder, name, *verb == "enable")
        }
        _ => Err(std::io::Error::other("unknown action")),
    };
    match result {
        Ok(()) => ProgramOutput {
            code: Some(0),
            stdout: "done".to_string(),
            stderr: String::new(),
        },
        Err(error) => failure(error.raw_os_error().unwrap_or(1), plain(&error)),
    }
}

fn failure(code: i32, message: String) -> ProgramOutput {
    ProgramOutput {
        code: Some(code),
        stdout: String::new(),
        stderr: message,
    }
}

/// An error in the words Windows uses, with a hint when it is a rights problem.
fn plain(error: &std::io::Error) -> String {
    let text = error.to_string();
    if error.raw_os_error() == Some(5) || error.kind() == std::io::ErrorKind::PermissionDenied {
        format!("{text} (this needs administrator rights)")
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_known_actions_and_arguments_pass() {
        assert!(allowed(&["flush-dns"]));
        assert!(allowed(&["clear-event-log", "Application"]));
        assert!(
            !allowed(&["clear-event-log", "Security"]),
            "the audit trail is never cleared"
        );
        assert!(allowed(&["disk-cleanup", "Delivery Optimization Files"]));
        assert!(!allowed(&["disk-cleanup", "Downloaded Program Files"]));
        assert!(allowed(&["service", "stop", "wuauserv"]));
        assert!(!allowed(&["service", "stop", "WinDefend"]));
        assert!(allowed(&["service", "config", "VendorUpdate", "demand"]));
        assert!(!allowed(&["service", "config", "a b;c", "demand"]));
        assert!(allowed(&["task", "disable", r"\Vendor\", "Updater"]));
        assert!(!allowed(&["task", "disable", "Vendor", "Updater"]));
        assert!(!allowed(&["hibernate", "maybe"]));
        assert!(!allowed(&[]));
    }

    #[test]
    fn a_refused_action_fails_without_doing_anything() {
        let output = run(&["service".into(), "stop".into(), "WinDefend".into()]);
        assert_eq!(output.code, Some(87));
        assert!(!output.success());
    }
}
