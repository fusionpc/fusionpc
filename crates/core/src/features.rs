//! Windows features worth switching on or off, in plain words: the list WinUtil's Features tab
//! offers (.NET 3.5, Hyper-V, WSL, Windows Sandbox, legacy media and games, NFS) and a few more
//! from "Turn Windows features on or off". Each entry is one or more of Windows' optional
//! features, switched together through the DISM API (`fusionpc_win::features`) as FusionPC's own
//! `feature` action ([`crate::builtin`]); nothing else can be switched from here.

use std::io;

use fusionpc_win::features::FeatureState;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Windows' feature names, switched together (on in this order, off in reverse).
    pub features: &'static [&'static str],
    /// What to know first, if anything.
    pub note: Option<&'static str>,
}

/// The reviewed list.
pub const ENTRIES: &[Entry] = &[
    Entry {
        id: "dotnet35",
        name: ".NET Framework 3.5",
        description: "Older programs and games built for .NET 2.0 to 3.5 need it.",
        features: &["NetFx3"],
        note: Some("Windows downloads it from Windows Update, which can take a few minutes."),
    },
    Entry {
        id: "wsl",
        name: "Windows Subsystem for Linux",
        description: "Run Linux distributions and their tools next to Windows.",
        features: &[
            "VirtualMachinePlatform",
            "Microsoft-Windows-Subsystem-Linux",
        ],
        note: Some(
            "Needs a restart. Install a distribution afterwards from the Microsoft Store or with `wsl --install`.",
        ),
    },
    Entry {
        id: "sandbox",
        name: "Windows Sandbox",
        description: "A throwaway desktop to try programs safely; everything in it is gone when it closes.",
        features: &["Containers-DisposableClientVM"],
        note: Some(
            "Pro, Enterprise and Education only, with virtualization switched on in the firmware. Needs a restart.",
        ),
    },
    Entry {
        id: "hyperv",
        name: "Hyper-V",
        description: "Microsoft's virtual machines, built into Windows.",
        features: &["Microsoft-Hyper-V-All"],
        note: Some(
            "Pro, Enterprise and Education only. Other virtual machine programs can run slower with it on. Needs a restart.",
        ),
    },
    Entry {
        id: "hypervisor-platform",
        name: "Windows Hypervisor Platform",
        description: "Lets VirtualBox, VMware and Android emulators run beside Hyper-V and WSL.",
        features: &["HypervisorPlatform"],
        note: Some("Needs a restart."),
    },
    Entry {
        id: "legacy-games",
        name: "Legacy game support (DirectPlay)",
        description: "Old games that use DirectPlay for multiplayer need it.",
        features: &["LegacyComponents", "DirectPlay"],
        note: None,
    },
    Entry {
        id: "media",
        name: "Media features and Windows Media Player Legacy",
        description: "The classic player and the media parts some programs rely on.",
        features: &["MediaPlayback", "WindowsMediaPlayer"],
        note: Some("Turning these off can break programs that play video through Windows."),
    },
    Entry {
        id: "nfs",
        name: "Client for NFS",
        description: "Open shared folders on Linux and NAS servers that use NFS.",
        features: &["ServicesForNFS-ClientOnly", "ClientForNFS-Infrastructure"],
        note: Some("Pro, Enterprise and Education only."),
    },
    Entry {
        id: "telnet",
        name: "Telnet Client",
        description: "Connect to old network devices and test whether a port answers.",
        features: &["TelnetClient"],
        note: None,
    },
    Entry {
        id: "smb1",
        name: "SMB 1.0 file sharing",
        description: "Only for very old NAS boxes and printers that cannot use anything newer.",
        features: &["SMB1Protocol"],
        note: Some(
            "Unsafe: WannaCry spread through it. Keep it off unless an old device needs it.",
        ),
    },
];

pub fn find(id: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.id == id)
}

/// An entry and how it stands on this PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    pub entry: Entry,
    /// Every feature of the entry is on.
    pub on: bool,
    /// Some are on and some are off.
    pub partly: bool,
    /// Windows does not offer it here (edition or build).
    pub absent: bool,
}

/// How each entry stands, from Windows' list of features.
pub fn statuses(features: &[fusionpc_win::features::Feature]) -> Vec<Status> {
    ENTRIES
        .iter()
        .map(|entry| {
            let states: Vec<FeatureState> = entry
                .features
                .iter()
                .map(|name| {
                    features
                        .iter()
                        .find(|f| f.name.eq_ignore_ascii_case(name))
                        .map_or(FeatureState::Absent, |f| f.state)
                })
                .collect();
            let on = states.iter().filter(|s| **s == FeatureState::On).count();
            Status {
                entry: *entry,
                on: on == states.len(),
                partly: on > 0 && on < states.len(),
                absent: states.iter().all(|s| *s == FeatureState::Absent),
            }
        })
        .collect()
}

/// Asks Windows. About a second; read-only.
pub fn read(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Vec<Status>> {
    crate::builtin::require_real_windows(env)?;
    fusionpc_win::features::list().map(|all| statuses(&all))
}

/// Whether `args` is a `feature on|off <id>` action for a listed entry.
pub fn allowed(args: &[&str]) -> bool {
    matches!(args, ["feature", "on" | "off", id] if find(id).is_some())
}

/// Switches a listed entry on or off through FusionPC's own step (`fusionpc feature on|off ID`),
/// so the allowlist and the audit log apply, and says what happened. Minutes for some features.
pub fn switch(id: &str, on: bool) -> Result<String, String> {
    use crate::process::CommandRunner;
    let verb = if on { "on" } else { "off" };
    let entry = find(id).ok_or_else(|| {
        format!("`{id}` is not one of the features; `fusionpc-cli features` lists them")
    })?;
    let env = crate::scan::system_env;
    let runner = crate::process::SystemRunner { env: &env };
    let program = crate::commands::resolve_system_program(crate::builtin::PROGRAM, &env)
        .map_err(|e| format!("{e:?}"))?;
    let args = vec![
        "feature".to_string(),
        verb.to_string(),
        entry.id.to_string(),
    ];
    let output = runner
        .run(&program, &args, std::time::Duration::from_secs(60 * 60))
        .map_err(|e| e.to_string())?;
    if !output.success() {
        return Err(format!("{}: {}", entry.name, output.last_line()));
    }
    Ok(if output.stdout.trim() == "restart" {
        format!("{} is {verb}. Restart Windows to finish.", entry.name)
    } else {
        format!("{} is {verb}.", entry.name)
    })
}

/// Switches every feature of the entry on or off. Returns "restart" when Windows needs one.
pub fn perform(verb: &str, id: &str) -> io::Result<String> {
    let entry = find(id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a listed feature"))?;
    let on = verb == "on";
    let mut restart = false;
    let names: Vec<&str> = if on {
        entry.features.to_vec()
    } else {
        entry.features.iter().rev().copied().collect()
    };
    for name in names {
        restart |= fusionpc_win::features::set(name, on)?;
    }
    Ok(if restart {
        "restart".into()
    } else {
        "done".into()
    })
}

/// The line over the list: what is being switched, still asking, why not, or how many are on.
pub fn status_line(list: Option<&Result<Vec<Status>, String>>, running: Option<&str>) -> String {
    match (list, running) {
        (_, Some(id)) => format!(
            "Switching {}… Windows can take a few minutes.",
            find(id).map_or(id, |e| e.name)
        ),
        (None, _) => "Asking Windows which features are on…".into(),
        (Some(Err(why)), _) => format!("Windows would not say: {why}"),
        (Some(Ok(list)), _) => format!(
            "{} of {} are on. These are parts of Windows itself; switching them needs administrator rights and often a restart.",
            list.iter().filter(|s| s.on).count(),
            list.len()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fusionpc_win::features::Feature;

    fn feature(name: &str, state: FeatureState) -> Feature {
        Feature {
            name: name.into(),
            caption: name.into(),
            state,
        }
    }

    #[test]
    fn an_entry_is_on_only_when_all_its_features_are() {
        let list = statuses(&[
            feature("VirtualMachinePlatform", FeatureState::On),
            feature("Microsoft-Windows-Subsystem-Linux", FeatureState::Off),
            feature("NetFx3", FeatureState::On),
            feature("TelnetClient", FeatureState::Off),
        ]);
        let by = |id: &str| list.iter().find(|s| s.entry.id == id).expect("listed");
        assert!(by("wsl").partly && !by("wsl").on);
        assert!(by("dotnet35").on);
        assert!(!by("telnet").on && !by("telnet").absent);
        assert!(
            by("sandbox").absent,
            "not in the list means Windows does not offer it"
        );
    }

    #[test]
    fn only_listed_entries_can_be_switched() {
        assert!(allowed(&["feature", "on", "wsl"]));
        assert!(allowed(&["feature", "off", "smb1"]));
        assert!(!allowed(&[
            "feature",
            "on",
            "Microsoft-Windows-Subsystem-Linux"
        ]));
        assert!(!allowed(&["feature", "remove", "wsl"]));
        let ids: std::collections::HashSet<_> = ENTRIES.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), ENTRIES.len(), "ids are unique");
    }

    #[test]
    fn the_status_line_says_what_is_happening() {
        assert!(status_line(None, None).contains("Asking"));
        assert!(status_line(None, Some("wsl")).contains("Windows Subsystem for Linux"));
        assert!(status_line(Some(&Ok(Vec::new())), None).starts_with("0 of 0 are on."));
    }
}
