//! Switching Windows' own protections back on from FusionPC (and, for the two that are personal
//! choices, unwanted-app blocking and sample submission, off again): the firewall for each kind of
//! network (the firewall's COM interface) and Defender's real-time protection, unwanted-app
//! blocking and automatic sample submission (`MSFT_MpPreference.Set`, the call behind Windows
//! Security's own switches). A policy value that forces one of them off is removed first, because
//! a policy wins over the setting. These run as FusionPC's own `firewall` and `defender` actions
//! ([`crate::builtin`]), so they are allowlisted and recorded in the audit log.
//!
//! Tamper protection and memory integrity are not here on purpose: Windows lets only Windows
//! Security change tamper protection, and memory integrity can stop a PC with old drivers from
//! starting, so Windows Security (which checks the drivers first) is where it is switched on.

use std::io;

use fusionpc_win::registry::{Hive, View};
use fusionpc_win::wmi::Value;

const DEFENDER_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows Defender";
const DEFENDER_NAMESPACE: &str = r"root\Microsoft\Windows\Defender";

/// What can be switched on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    /// The firewall for the kinds of network in the mask (1 domain, 2 private, 4 public).
    Firewall(i32),
    RealTime,
    UnwantedApps,
    SampleSubmission,
    /// Controlled folder access: only allowed programs may change files in Documents and the like.
    RansomwareProtection,
    /// Blocks connections to sites Microsoft knows to be harmful, in any program.
    NetworkProtection,
    /// SmartScreen's check of downloaded apps and files (back to Windows' "warn").
    SmartScreen,
    /// AutoPlay off: a USB stick or disc starts nothing by itself (a choice).
    AutoPlayBlocked,
    /// User Account Control back to Windows' default level, on the secure desktop.
    UacDefault,
    /// User Account Control at one of the four levels of Windows' slider: 0 always notify,
    /// 1 notify (the default), 2 notify without dimming the desktop, 3 never notify.
    UacLevel(u8),
    /// Remote Desktop: whether other PCs may connect (on) or not (off), with Windows' own
    /// firewall rules for it.
    RemoteDesktop,
    /// Memory integrity (core isolation). FusionPC only switches it off; on goes through Windows
    /// Security, which checks every driver first.
    MemoryIntegrity,
    /// Cloud-delivered protection: Defender asks Microsoft about files it does not know yet.
    CloudProtection,
    /// The Microsoft vulnerable driver blocklist: drivers known to be abused are not loaded.
    DriverBlocklist,
    /// SmartScreen for Microsoft Store apps: checks the web content those apps load.
    StoreSmartScreen,
    /// Microsoft Edge blocks downloads of potentially unwanted apps (Windows Security's
    /// "Reputation-based protection"). A setting of this user.
    EdgeUnwantedDownloads,
    /// Local Security Authority protection: Windows guards the process that keeps sign-in secrets.
    LsaProtection,
}

impl Protection {
    fn defender_word(self) -> Option<&'static str> {
        match self {
            Protection::RealTime => Some("realtime"),
            Protection::UnwantedApps => Some("pua"),
            Protection::SampleSubmission => Some("samples"),
            Protection::RansomwareProtection => Some("ransomware"),
            Protection::NetworkProtection => Some("network"),
            Protection::CloudProtection => Some("cloud"),
            _ => None,
        }
    }

    /// The button's word for a fix that is not a switch.
    pub fn fix_label(self) -> &'static str {
        match self {
            Protection::UacDefault => "Restore the default",
            _ => "Turn on",
        }
    }

    /// Whether switching it to `on` asks first: what leaves the PC open. Turning off the
    /// firewall, real-time protection or memory integrity, turning Remote Desktop on, and never
    /// notifying with User Account Control.
    pub fn asks_before(self, on: bool) -> bool {
        match self {
            Protection::Firewall(_) | Protection::RealTime | Protection::MemoryIntegrity => !on,
            Protection::RemoteDesktop => on,
            Protection::UacLevel(level) => level == 3,
            _ => false,
        }
    }

    /// Whether it may be switched off as well as on, which every protection with a switch can.
    /// Turning UAC back to its default and Remote Desktop off are one-way buttons.
    pub fn is_choice(self) -> bool {
        matches!(
            self,
            Protection::Firewall(_)
                | Protection::RealTime
                | Protection::RemoteDesktop
                | Protection::MemoryIntegrity
                | Protection::UnwantedApps
                | Protection::SampleSubmission
                | Protection::RansomwareProtection
                | Protection::NetworkProtection
                | Protection::AutoPlayBlocked
                | Protection::SmartScreen
                | Protection::CloudProtection
                | Protection::DriverBlocklist
                | Protection::StoreSmartScreen
                | Protection::EdgeUnwantedDownloads
                | Protection::LsaProtection
        )
    }

    /// The action's arguments after the program name, to switch it on.
    pub fn args(self) -> Vec<String> {
        self.args_for(true)
    }

    /// The same, to switch it on or (for a choice) off.
    pub fn args_for(self, on: bool) -> Vec<String> {
        let state = if on || !self.is_choice() { "on" } else { "off" };
        match self {
            Protection::Firewall(mask) => vec!["firewall".into(), state.into(), mask.to_string()],
            Protection::SmartScreen => vec!["smartscreen".into(), state.into()],
            Protection::StoreSmartScreen => vec!["smartscreen-store".into(), state.into()],
            Protection::EdgeUnwantedDownloads => vec!["smartscreen-edge-pua".into(), state.into()],
            Protection::DriverBlocklist => vec!["driver-blocklist".into(), state.into()],
            Protection::LsaProtection => vec!["lsa".into(), state.into()],
            Protection::AutoPlayBlocked => {
                vec!["autoplay".into(), if on { "block" } else { "allow" }.into()]
            }
            Protection::UacDefault => vec!["uac".into(), "default".into()],
            Protection::RemoteDesktop => vec!["rdp".into(), state.into()],
            Protection::MemoryIntegrity => vec!["memory-integrity".into(), "off".into()],
            Protection::UacLevel(level) => vec![
                "uac".into(),
                "level".into(),
                UAC_LEVELS
                    .get(usize::from(level))
                    .map_or("default", |(word, ..)| *word)
                    .into(),
            ],
            other => vec![
                "defender".into(),
                other.defender_word().unwrap_or_default().into(),
                state.into(),
            ],
        }
    }
}

/// Whether the step `args` leaves the PC open, so it is asked about first: the same cases as
/// [`Protection::asks_before`], read from a step's words (the command line has only those).
pub fn leaves_open(args: &[&str]) -> bool {
    matches!(
        args,
        ["firewall", "off", _]
            | ["defender", "realtime", "off"]
            | ["memory-integrity", "off"]
            | ["rdp", "on"]
            | ["uac", "level", "never"]
    )
}

/// Whether `args` is one of the actions above.
pub fn allowed(args: &[&str]) -> bool {
    match args {
        ["firewall", "on" | "off", mask] => mask.parse::<i32>().is_ok_and(|m| (1..=7).contains(&m)),
        [
            "defender",
            "realtime" | "pua" | "samples" | "ransomware" | "network" | "cloud",
            "on" | "off",
        ] => true,
        [
            "smartscreen"
            | "smartscreen-store"
            | "smartscreen-edge-pua"
            | "driver-blocklist"
            | "lsa",
            "on" | "off",
        ] => true,
        ["defender", "scan", "quick" | "full"]
        | ["defender", "stop-scan"]
        | ["defender", "update"] => true,
        ["autoplay", "block" | "allow"]
        | ["uac", "default"]
        | ["rdp", "on" | "off"]
        | ["memory-integrity", "off"] => true,
        ["uac", "level", word] => UAC_LEVELS.iter().any(|(w, ..)| w == word),
        _ => false,
    }
}

/// User Account Control's four levels, as Windows' slider sets them: the word, then
/// `ConsentPromptBehaviorAdmin` and `PromptOnSecureDesktop`.
pub const UAC_LEVELS: [(&str, u32, u32); 4] = [
    ("always", 2, 1),
    ("default", 5, 1),
    ("nodim", 5, 0),
    ("never", 0, 0),
];

const RDP_RULES: &str = "@FirewallAPI.dll,-28752";
const MEMORY_INTEGRITY: &str =
    r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity";

/// The policy values that force a Defender protection off, as key and value name.
fn forcing_policies(word: &str) -> Vec<(String, &'static str)> {
    match word {
        "realtime" => vec![
            (DEFENDER_POLICY.to_string(), "DisableAntiSpyware"),
            (DEFENDER_POLICY.to_string(), "DisableAntiVirus"),
            (
                format!(r"{DEFENDER_POLICY}\Real-Time Protection"),
                "DisableRealtimeMonitoring",
            ),
        ],
        "pua" => vec![(DEFENDER_POLICY.to_string(), "PUAProtection")],
        "samples" => vec![(format!(r"{DEFENDER_POLICY}\Spynet"), "SubmitSamplesConsent")],
        "cloud" => vec![(format!(r"{DEFENDER_POLICY}\Spynet"), "SpynetReporting")],
        _ => Vec::new(),
    }
}

/// The `MSFT_MpPreference.Set` argument that switches a protection on, or a choice off.
fn preference(word: &str, on: bool) -> Option<(&'static str, Value)> {
    match (word, on) {
        // Off: unwanted apps are not blocked (0); samples are never sent (2).
        ("pua", false) => return Some(("PUAProtection", Value::Int(0))),
        ("ransomware", false) => return Some(("EnableControlledFolderAccess", Value::Int(0))),
        ("network", false) => return Some(("EnableNetworkProtection", Value::Int(0))),
        ("samples", false) => return Some(("SubmitSamplesConsent", Value::Int(2))),
        ("cloud", false) => return Some(("MAPSReporting", Value::Int(0))),
        // Windows switches it back on by itself after a while, as with Windows Security's switch.
        ("realtime", false) => return Some(("DisableRealtimeMonitoring", Value::Bool(true))),
        (_, false) => return None,
        _ => {}
    }
    match word {
        "realtime" => Some(("DisableRealtimeMonitoring", Value::Bool(false))),
        // 1 blocks (2 only audits).
        "pua" => Some(("PUAProtection", Value::Int(1))),
        // 1 sends safe samples without asking, what Windows Security's switch does.
        "samples" => Some(("SubmitSamplesConsent", Value::Int(1))),
        "ransomware" => Some(("EnableControlledFolderAccess", Value::Int(1))),
        "network" => Some(("EnableNetworkProtection", Value::Int(1))),
        // 2 is "advanced" membership, what Windows Security's switch sets.
        "cloud" => Some(("MAPSReporting", Value::Int(2))),
        _ => None,
    }
}

/// Whether Defender now holds what was set. `None` when it would not say, which is not a refusal.
fn holds(wanted: &Value, read: Option<&Value>) -> Option<bool> {
    let read = read.filter(|v| !matches!(v, Value::Null))?;
    Some(match wanted {
        Value::Bool(b) => read.as_bool()? == *b,
        other => read.as_i64()? == other.as_i64()?,
    })
}

/// Why Defender kept its setting, in words. Tamper protection answers "done" and changes nothing.
fn kept_because(tamper: Option<u32>) -> &'static str {
    match tamper {
        // 1 and 5 are the values Windows writes for "on".
        Some(1 | 5) => {
            "Windows kept it as it was. Tamper protection is on, and only Windows Security can change this while it is"
        }
        _ => "Windows kept it as it was. A policy or another antivirus may be in control of it",
    }
}

/// Reads the setting back, for up to two seconds, as Defender may take a moment to apply it.
fn check_it_held(name: &str, wanted: &Value) -> io::Result<()> {
    let mut held = None;
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let row = fusionpc_win::wmi::query(
            DEFENDER_NAMESPACE,
            &format!("SELECT {name} FROM MSFT_MpPreference"),
            &[name],
        )
        .ok()
        .and_then(|rows| rows.into_iter().next());
        held = row.as_ref().and_then(|row| holds(wanted, row.get(name)));
        if held != Some(false) {
            break;
        }
    }
    if held != Some(false) {
        return Ok(());
    }
    let tamper = fusionpc_win::registry::get(
        Hive::LocalMachine,
        View::Native,
        r"SOFTWARE\Microsoft\Windows Defender\Features",
        "TamperProtection",
    )
    .ok()
    .flatten()
    .and_then(|value| value.as_dword());
    Err(io::Error::other(kept_because(tamper)))
}

/// Deletes a registry value when it is there.
fn remove_if_set(hive: Hive, key: &str, name: &str) -> io::Result<()> {
    if fusionpc_win::registry::get(hive, View::Native, key, name)?.is_some() {
        fusionpc_win::registry::delete_value(hive, View::Native, key, name)?;
    }
    Ok(())
}

/// Defender's answer is a code; anything but 0 is a refusal.
fn check_return(answer: &fusionpc_win::wmi::Row) -> io::Result<()> {
    match answer.get("ReturnValue").and_then(Value::as_i64) {
        Some(code) if code != 0 => Err(io::Error::other(format!("Defender refused (code {code})"))),
        _ => Ok(()),
    }
}

/// Does an allowed action. Returns what it did, in words, for the audit log.
pub fn perform(args: &[&str]) -> io::Result<String> {
    match args {
        ["firewall", state @ ("on" | "off"), mask] => {
            let mask: i32 = mask
                .parse()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "not a network mask"))?;
            let on = *state == "on";
            fusionpc_win::system::set_firewall(mask, on)?;
            Ok(format!("the firewall is {state}"))
        }
        ["smartscreen", "off"] => {
            fusionpc_win::registry::set(
                Hive::LocalMachine,
                View::Native,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer",
                "SmartScreenEnabled",
                &fusionpc_win::registry::Value::string("Off"),
            )?;
            Ok("SmartScreen no longer checks downloaded apps and files".into())
        }
        ["smartscreen-store", state] => {
            let on = *state == "on";
            fusionpc_win::registry::set(
                Hive::CurrentUser,
                View::Native,
                r"Software\Microsoft\Windows\CurrentVersion\AppHost",
                "EnableWebContentEvaluation",
                &fusionpc_win::registry::Value::dword(u32::from(on)),
            )?;
            Ok(format!(
                "SmartScreen for Microsoft Store apps is {}",
                if on { "on" } else { "off" }
            ))
        }
        ["smartscreen-edge-pua", state] => {
            let on = *state == "on";
            // Edge keeps it as the default value of a key named after the setting.
            fusionpc_win::registry::set(
                Hive::CurrentUser,
                View::Native,
                r"Software\Microsoft\Edge\SmartScreenPuaEnabled",
                "",
                &fusionpc_win::registry::Value::dword(u32::from(on)),
            )?;
            Ok(format!(
                "Edge {} downloads of potentially unwanted apps",
                if on { "blocks" } else { "no longer blocks" }
            ))
        }
        ["driver-blocklist", state] => {
            let on = *state == "on";
            fusionpc_win::registry::set(
                Hive::LocalMachine,
                View::Native,
                r"SYSTEM\CurrentControlSet\Control\CI\Config",
                "VulnerableDriverBlocklistEnable",
                &fusionpc_win::registry::Value::dword(u32::from(on)),
            )?;
            Ok(format!(
                "The vulnerable driver blocklist is {} (a restart finishes it)",
                if on { "on" } else { "off" }
            ))
        }
        ["lsa", state] => {
            // 2 is protection without the firmware lock, which is what Windows Security's switch
            // sets, and the only kind a setting can switch off again.
            let value = if *state == "on" { 2 } else { 0 };
            for name in ["RunAsPPL", "RunAsPPLBoot"] {
                fusionpc_win::registry::set(
                    Hive::LocalMachine,
                    View::Native,
                    r"SYSTEM\CurrentControlSet\Control\Lsa",
                    name,
                    &fusionpc_win::registry::Value::dword(value),
                )?;
            }
            Ok(format!(
                "Local Security Authority protection is {} after a restart",
                if value == 2 { "on" } else { "off" }
            ))
        }
        ["smartscreen", "on"] => {
            use fusionpc_win::registry::Value as RegValue;
            // A policy turning it off wins over the setting, so it goes first.
            remove_if_set(
                Hive::LocalMachine,
                r"SOFTWARE\Policies\Microsoft\Windows\System",
                "EnableSmartScreen",
            )?;
            fusionpc_win::registry::set(
                Hive::LocalMachine,
                View::Native,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer",
                "SmartScreenEnabled",
                &RegValue::string("Warn"),
            )?;
            Ok("SmartScreen checks downloaded apps and files again".into())
        }
        ["autoplay", state] => {
            let block = *state == "block";
            fusionpc_win::registry::set(
                Hive::CurrentUser,
                View::Native,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers",
                "DisableAutoplay",
                &fusionpc_win::registry::Value::dword(u32::from(block)),
            )?;
            Ok(if block {
                "AutoPlay is off".into()
            } else {
                "AutoPlay is on".into()
            })
        }
        ["uac", "default"] => {
            let key = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
            for (name, value) in [
                ("EnableLUA", 1),
                ("ConsentPromptBehaviorAdmin", 5),
                ("PromptOnSecureDesktop", 1),
            ] {
                fusionpc_win::registry::set(
                    Hive::LocalMachine,
                    View::Native,
                    key,
                    name,
                    &fusionpc_win::registry::Value::dword(value),
                )?;
            }
            Ok("User Account Control is back to Windows' default (a restart finishes it if it was off)".into())
        }
        ["rdp", state] => {
            let on = *state == "on";
            fusionpc_win::registry::set(
                Hive::LocalMachine,
                View::Native,
                r"SYSTEM\CurrentControlSet\Control\Terminal Server",
                "fDenyTSConnections",
                &fusionpc_win::registry::Value::dword(u32::from(!on)),
            )?;
            // As Settings' switch does: the firewall lets Remote Desktop in only while it is on.
            fusionpc_win::system::set_firewall_rule_group(RDP_RULES, on)?;
            Ok(if on {
                "Remote Desktop connections to this PC are on".into()
            } else {
                "Remote Desktop connections to this PC are off".into()
            })
        }
        ["memory-integrity", "off"] => {
            let locked = fusionpc_win::registry::get(
                Hive::LocalMachine,
                View::Native,
                MEMORY_INTEGRITY,
                "Locked",
            )?
            .and_then(|v| v.as_dword())
                == Some(1);
            if locked {
                return Err(io::Error::other(
                    "memory integrity is locked on this PC; only Windows Security can turn it off",
                ));
            }
            fusionpc_win::registry::set(
                Hive::LocalMachine,
                View::Native,
                MEMORY_INTEGRITY,
                "Enabled",
                &fusionpc_win::registry::Value::dword(0),
            )?;
            Ok("Memory integrity is off after a restart".into())
        }
        ["uac", "level", word] => {
            let (_, prompt, secure) = UAC_LEVELS
                .iter()
                .find(|(w, ..)| w == word)
                .copied()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a UAC level"))?;
            let key = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
            for (name, value) in [
                ("EnableLUA", 1),
                ("ConsentPromptBehaviorAdmin", prompt),
                ("PromptOnSecureDesktop", secure),
            ] {
                fusionpc_win::registry::set(
                    Hive::LocalMachine,
                    View::Native,
                    key,
                    name,
                    &fusionpc_win::registry::Value::dword(value),
                )?;
            }
            Ok(format!("User Account Control is set to {word}"))
        }
        ["defender", "scan", kind] => {
            let scan_type = if *kind == "full" { 2 } else { 1 };
            // Waits until the scan has finished, as Start-MpScan does.
            let answer = fusionpc_win::wmi::call(
                DEFENDER_NAMESPACE,
                "MSFT_MpScan",
                "Start",
                &[("ScanType", Value::Int(scan_type))],
            )
            .and_then(|answer| check_return(&answer));
            match answer {
                Ok(()) => Ok(format!("{kind} scan finished")),
                // The call also fails when someone stops the scan, which is not a failure.
                Err(error) => {
                    // Defender logs it a moment after the call returns.
                    let stopped = (0..8).any(|attempt| {
                        if attempt > 0 {
                            std::thread::sleep(std::time::Duration::from_millis(500));
                        }
                        crate::defender::last_scan(&crate::scan::system_env)
                            .ok()
                            .flatten()
                            .is_some_and(|run| {
                                matches!(run.ended, Some((crate::defender::ScanEnd::Stopped, _)))
                            })
                    });
                    if stopped {
                        Ok(format!("{kind} scan stopped"))
                    } else {
                        Err(error)
                    }
                }
            }
        }
        ["defender", "stop-scan"] => {
            fusionpc_win::system::stop_defender_scan()?;
            Ok("scan stopped".into())
        }
        ["defender", "update"] => {
            let answer =
                fusionpc_win::wmi::call(DEFENDER_NAMESPACE, "MSFT_MpSignature", "Update", &[])?;
            check_return(&answer)?;
            Ok("definitions updated".into())
        }
        ["defender", word, state @ ("on" | "off")] => {
            let on = *state == "on";
            let mut removed = Vec::new();
            // A policy forcing it off only matters when switching on.
            for (key, name) in forcing_policies(word).into_iter().filter(|_| on) {
                let present =
                    fusionpc_win::registry::get(Hive::LocalMachine, View::Native, &key, name)
                        .ok()
                        .flatten()
                        .is_some();
                if present {
                    fusionpc_win::registry::delete_value(
                        Hive::LocalMachine,
                        View::Native,
                        &key,
                        name,
                    )?;
                    removed.push(format!(r"HKLM\{key}\{name}"));
                }
            }
            let (name, value) = preference(word, on).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "not a Defender setting")
            })?;
            let answer = fusionpc_win::wmi::call(
                DEFENDER_NAMESPACE,
                "MSFT_MpPreference",
                "Set",
                &[(name, value.clone())],
            )?;
            if let Some(code) = answer
                .get("ReturnValue")
                .and_then(Value::as_i64)
                .filter(|c| *c != 0)
            {
                return Err(io::Error::other(format!("Defender refused (code {code})")));
            }
            // Defender can answer "done" and change nothing, so what counts is what it holds now.
            check_it_held(name, &value)?;
            Ok(if removed.is_empty() {
                format!("{name} set")
            } else {
                format!("{name} set; removed the policy {}", removed.join(", "))
            })
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a protection action",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_leaves_the_pc_open_exactly_when_the_app_asks_first() {
        let every = [
            Protection::Firewall(7),
            Protection::RealTime,
            Protection::UnwantedApps,
            Protection::SampleSubmission,
            Protection::RansomwareProtection,
            Protection::NetworkProtection,
            Protection::SmartScreen,
            Protection::AutoPlayBlocked,
            Protection::UacDefault,
            Protection::UacLevel(0),
            Protection::UacLevel(1),
            Protection::UacLevel(2),
            Protection::UacLevel(3),
            Protection::RemoteDesktop,
            Protection::MemoryIntegrity,
            Protection::CloudProtection,
            Protection::DriverBlocklist,
            Protection::StoreSmartScreen,
            Protection::EdgeUnwantedDownloads,
            Protection::LsaProtection,
        ];
        for p in every {
            for on in [true, false] {
                // Memory integrity only goes off through FusionPC; on is Windows Security's.
                if p == Protection::MemoryIntegrity && on {
                    continue;
                }
                let args = p.args_for(on);
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                assert!(allowed(&args), "{p:?} {on}: {args:?}");
                assert_eq!(
                    leaves_open(&args),
                    p.asks_before(on),
                    "{p:?} {on}: {args:?}"
                );
            }
        }
    }

    #[test]
    fn only_these_actions_are_allowed_and_they_round_trip() {
        for p in [
            Protection::Firewall(6),
            Protection::RealTime,
            Protection::UnwantedApps,
            Protection::SampleSubmission,
        ] {
            let args = p.args();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            assert!(allowed(&args), "{args:?}");
        }
        assert!(allowed(&["firewall", "off", "7"]));
        assert!(!allowed(&["firewall", "off", "0"]));
        assert!(!allowed(&["firewall", "on", "8"]));
        assert!(!allowed(&["defender", "tamper", "on"]));
        assert!(allowed(&["defender", "realtime", "off"]));
        assert!(
            Protection::RealTime.asks_before(false) && Protection::Firewall(4).asks_before(false)
        );
        assert!(!Protection::RealTime.asks_before(true));
        assert!(
            Protection::RemoteDesktop.asks_before(true)
                && !Protection::RemoteDesktop.asks_before(false)
        );
        assert!(
            Protection::UacLevel(3).asks_before(true) && !Protection::UacLevel(1).asks_before(true)
        );
        assert!(!Protection::UnwantedApps.asks_before(false));
        for level in 0..4 {
            let args = Protection::UacLevel(level).args();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            assert!(allowed(&args), "{args:?}");
        }
        assert!(!allowed(&["uac", "level", "off"]));
        assert!(allowed(&["rdp", "on"]) && allowed(&["memory-integrity", "off"]));
        assert!(!allowed(&["memory-integrity", "on"]));
        assert!(allowed(&["defender", "pua", "off"]));
        for p in [
            Protection::SmartScreen,
            Protection::CloudProtection,
            Protection::DriverBlocklist,
            Protection::StoreSmartScreen,
            Protection::EdgeUnwantedDownloads,
            Protection::LsaProtection,
        ] {
            assert!(p.is_choice());
            for on in [true, false] {
                let args = p.args_for(on);
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                assert!(allowed(&args), "{args:?}");
            }
        }
        assert_eq!(
            Protection::CloudProtection.args_for(false),
            ["defender", "cloud", "off"]
        );
        assert_eq!(
            Protection::RealTime.args_for(false),
            ["defender", "realtime", "off"]
        );
        assert_eq!(
            Protection::Firewall(4).args_for(false),
            ["firewall", "off", "4"]
        );
        assert_eq!(Protection::SampleSubmission.args_for(false)[2], "off");
    }

    #[test]
    fn a_setting_counts_as_changed_only_if_defender_holds_it() {
        assert_eq!(
            holds(&Value::Bool(true), Some(&Value::Bool(false))),
            Some(false),
            "real-time protection stayed on"
        );
        assert_eq!(
            holds(&Value::Bool(true), Some(&Value::Bool(true))),
            Some(true)
        );
        assert_eq!(holds(&Value::Int(1), Some(&Value::Int(1))), Some(true));
        assert_eq!(holds(&Value::Int(2), Some(&Value::Int(0))), Some(false));
        // Not being told is not a refusal.
        assert_eq!(holds(&Value::Int(1), None), None);
        assert_eq!(holds(&Value::Int(1), Some(&Value::Null)), None);
    }

    #[test]
    fn the_reason_names_tamper_protection_only_when_it_is_on() {
        assert!(kept_because(Some(5)).contains("Tamper protection"));
        assert!(kept_because(Some(1)).contains("Tamper protection"));
        assert!(!kept_because(Some(4)).contains("Tamper protection"));
        assert!(!kept_because(None).contains("Tamper protection"));
    }

    #[test]
    fn each_setting_names_its_preference_and_its_policies() {
        assert_eq!(
            preference("pua", true),
            Some(("PUAProtection", Value::Int(1)))
        );
        assert_eq!(
            preference("pua", false),
            Some(("PUAProtection", Value::Int(0)))
        );
        assert_eq!(
            preference("samples", false),
            Some(("SubmitSamplesConsent", Value::Int(2)))
        );
        assert_eq!(
            preference("realtime", false),
            Some(("DisableRealtimeMonitoring", Value::Bool(true)))
        );
        assert_eq!(
            preference("realtime", true),
            Some(("DisableRealtimeMonitoring", Value::Bool(false)))
        );
        assert_eq!(forcing_policies("realtime").len(), 3);
        assert!(forcing_policies("tamper").is_empty());
    }
}
