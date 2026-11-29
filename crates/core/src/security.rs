//! What Windows protects and whether each protection is on: the firewall, Defender, device and
//! account protections, SmartScreen, Remote Desktop, the hosts file, Secure Boot, TPM, LSA and User
//! Account Control. Read-only; switching a protection on is `crate::protect`. Shared by the apps'
//! Security pages and the Overview's score (`crate::score`).

use crate::protect::Protection;
use crate::registry::{Hive, Registry, View as RegistryView};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    On,
    Off,
    /// The setting could not be read, so nothing is claimed about it.
    Unknown,
}

/// One protection and whether it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    /// A line that says what the state means, so it never contradicts the check box above it.
    pub detail: String,
    pub state: State,
    /// What FusionPC can do to switch it on, when it is off; `None` sends the person to Windows.
    pub fix: Option<Protection>,
}

/// Everything the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Findings {
    /// What Defender has been doing (scans, definitions, detections); `None` when it would not say.
    pub defender_status: Option<crate::defender::Status>,
    /// What DNS the connected adapters use; `None` when it could not be read.
    pub dns: Option<crate::dns::Current>,
    /// The antivirus programs Windows Security Center lists; empty when it would not say.
    pub antivirus: Vec<crate::antivirus::Antivirus>,
    pub firewall: Vec<Check>,
    pub defender: Vec<Check>,
    pub device: Vec<Check>,
    pub account: Vec<Check>,
    /// SmartScreen.
    pub app_control: Vec<Check>,
    /// Remote Desktop and the hosts file.
    pub network_more: Vec<Check>,
    /// Secure Boot, TPM and LSA protection.
    pub device_more: Vec<Check>,
    /// User Account Control.
    pub uac: Vec<Check>,
    /// Shown but not counted as protections: AutoPlay blocked, Smart App Control's state (0 off,
    /// 1 on, 2 evaluating) and whether the system drive is encrypted.
    pub autoplay_blocked: Option<bool>,
    pub smart_app_control: Option<u32>,
    /// User Account Control's level on Windows' slider (0 always notify to 3 never), or `None`
    /// when it is off or set by hand to something the slider does not have.
    pub uac_level: Option<usize>,
    pub bitlocker: Option<bool>,
}

impl Findings {
    pub fn all(&self) -> impl Iterator<Item = &Check> {
        self.firewall
            .iter()
            .chain(&self.defender)
            .chain(&self.device)
            .chain(&self.account)
            .chain(&self.app_control)
            .chain(&self.network_more)
            .chain(&self.device_more)
            .chain(&self.uac)
    }

    /// The antivirus other than Defender that is on while Defender is not scanning: it is in
    /// charge, and Defender's own settings are its business, not a warning.
    pub fn in_charge(&self) -> Option<&crate::antivirus::Antivirus> {
        let defender_off = self
            .defender
            .first()
            .is_none_or(|check| check.state != State::On);
        self.antivirus
            .iter()
            .find(|product| !product.is_defender() && product.on)
            .filter(|_| defender_off)
    }

    /// The protections the page counts: everything but the account, whose kind is a choice, and
    /// Defender's own settings while another antivirus is in charge.
    pub fn counted(&self) -> impl Iterator<Item = &Check> {
        let defender: &[Check] = if self.in_charge().is_some() {
            &[]
        } else {
            &self.defender
        };
        self.firewall
            .iter()
            .chain(defender)
            .chain(&self.device)
            .chain(&self.account)
            .chain(&self.app_control)
            .chain(&self.network_more)
            .chain(&self.device_more)
            .chain(&self.uac)
            .filter(|check| check.name != "Microsoft account")
    }
}

/// Whether a protection's switch shows on. Remote Desktop's check is "on" when it is safe, which
/// is when connections are off, so its switch is the other way round.
pub fn switch_on(check: &Check) -> bool {
    if check.fix == Some(Protection::RemoteDesktop) {
        check.state == State::Off
    } else {
        check.state == State::On
    }
}

/// The slider level the three UAC values make, if they make one.
fn uac_level(reg: &dyn Registry) -> Option<usize> {
    let lua = dword(reg, SYSTEM_POLICIES, "EnableLUA");
    let prompt = dword(reg, SYSTEM_POLICIES, "ConsentPromptBehaviorAdmin").unwrap_or(5);
    let secure = dword(reg, SYSTEM_POLICIES, "PromptOnSecureDesktop").unwrap_or(1);
    if lua == Some(0) {
        return None;
    }
    crate::protect::UAC_LEVELS
        .iter()
        .position(|(_, p, s)| *p == prompt && (*s == secure || *p == 0))
}

pub const PROFILE_LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
pub const IDENTITY_STORE: &str = r"SOFTWARE\Microsoft\IdentityStore\Cache";

/// Where Windows records whether memory integrity (core isolation) is on.
pub const MEMORY_INTEGRITY: &str =
    r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity";

/// Windows keeps one firewall switch per kind of network, under this key.
pub const FIREWALL: &str =
    r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy";
pub const DEFENDER: &str = r"SOFTWARE\Microsoft\Windows Defender";
const DEFENDER_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows Defender";

const NETWORKS: [(&str, &str, &str); 3] = [
    ("Private networks", "At home or at work", "StandardProfile"),
    (
        "Public networks",
        "Cafés, airports and other shared Wi-Fi",
        "PublicProfile",
    ),
    ("Domain networks", "A company network", "DomainProfile"),
];

const SYSTEM_POLICIES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";

fn user_dword(reg: &dyn Registry, path: &str, name: &str) -> Option<u32> {
    reg.get(Hive::CurrentUser, RegistryView::Native, path, name)
        .ok()
        .flatten()
        .and_then(|value| value.as_dword())
}

fn text_value(reg: &dyn Registry, path: &str, name: &str) -> Option<String> {
    reg.get(Hive::LocalMachine, RegistryView::Native, path, name)
        .ok()
        .flatten()
        .and_then(|value| value.as_string())
}

/// SmartScreen's check of downloaded apps and files. Unset means Windows' default, which warns.
fn smartscreen(reg: &dyn Registry) -> Check {
    let policy_off = dword(
        reg,
        r"SOFTWARE\Policies\Microsoft\Windows\System",
        "EnableSmartScreen",
    ) == Some(0);
    let setting = text_value(
        reg,
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer",
        "SmartScreenEnabled",
    );
    let off = policy_off
        || setting
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("off"));
    Check {
        name: "SmartScreen for apps and files",
        detail: if off {
            "Windows does not warn before running unknown apps and files from the internet".into()
        } else {
            "Windows warns before running unknown apps and files from the internet".into()
        },
        state: if off { State::Off } else { State::On },
        fix: Some(Protection::SmartScreen),
    }
}

/// User Account Control: on, asking on the secure desktop at the default level or stricter.
fn uac(reg: &dyn Registry) -> Check {
    let lua = dword(reg, SYSTEM_POLICIES, "EnableLUA");
    let prompt = dword(reg, SYSTEM_POLICIES, "ConsentPromptBehaviorAdmin");
    let secure = dword(reg, SYSTEM_POLICIES, "PromptOnSecureDesktop");
    let (state, detail) = match (lua, prompt, secure) {
        (Some(0), _, _) => (
            State::Off,
            "Off: programs get administrator rights without asking",
        ),
        (_, Some(0), _) => (
            State::Off,
            "Never notifies: programs get administrator rights without asking",
        ),
        (_, _, Some(0)) => (
            State::Off,
            "Asks, but not on the secure desktop, where other programs cannot click for you",
        ),
        (_, Some(1 | 2), _) => (
            State::On,
            "Always asks before a change that needs administrator rights",
        ),
        (Some(_), Some(_), Some(_)) | (None, None, None) => (
            State::On,
            "Asks before programs change the PC (Windows' default)",
        ),
        _ => (State::On, "Asks before programs change the PC"),
    };
    Check {
        name: "User Account Control",
        detail: detail.into(),
        state,
        fix: Some(Protection::UacDefault),
    }
}

/// Remote Desktop: whether other PCs may connect to this one. Off is the safe state.
fn remote_desktop(reg: &dyn Registry) -> Check {
    let denied = dword(
        reg,
        r"SYSTEM\CurrentControlSet\Control\Terminal Server",
        "fDenyTSConnections",
    );
    let (state, detail) = match denied {
        Some(0) => (
            State::Off,
            "Other PCs can connect to this one. Leave it on only if you use it.",
        ),
        Some(_) => (State::On, "No one can connect to this PC from another one"),
        None => (State::Unknown, "Could not read this setting"),
    };
    Check {
        name: "Remote Desktop",
        detail: detail.into(),
        state,
        fix: Some(Protection::RemoteDesktop),
    }
}

/// Secure Boot: the firmware starts only signed boot code. Changed in the firmware, not Windows.
fn secure_boot(reg: &dyn Registry) -> Check {
    let state = match dword(
        reg,
        r"SYSTEM\CurrentControlSet\Control\SecureBoot\State",
        "UEFISecureBootEnabled",
    ) {
        Some(1) => State::On,
        Some(_) => State::Off,
        None => State::Unknown,
    };
    Check {
        name: "Secure Boot",
        detail: match state {
            State::On => "The firmware starts only boot code that is signed",
            State::Off => "Off in the PC's firmware (UEFI) settings, where it is switched on; Windows cannot change it",
            State::Unknown => "This PC does not say (older firmware without UEFI)",
        }
        .into(),
        state,
        fix: None,
    }
}

/// SmartScreen for Microsoft Store apps: checks the web content those apps load. Unset is on.
fn store_smartscreen(reg: &dyn Registry) -> Check {
    let off = user_dword(
        reg,
        r"Software\Microsoft\Windows\CurrentVersion\AppHost",
        "EnableWebContentEvaluation",
    ) == Some(0);
    Check {
        name: "SmartScreen for Microsoft Store apps",
        detail: if off {
            "Store apps can load web pages without SmartScreen checking them".into()
        } else {
            "SmartScreen checks the web pages Store apps load".into()
        },
        state: if off { State::Off } else { State::On },
        fix: Some(Protection::StoreSmartScreen),
    }
}

/// Edge's blocking of downloads of potentially unwanted apps, which Windows Security lists under
/// App & browser control. Windows keeps it as the default value of a key of this user; with no
/// value there is nothing to read, so it is not called off.
fn edge_unwanted_downloads(reg: &dyn Registry) -> Check {
    let state = match user_dword(reg, r"Software\Microsoft\Edge\SmartScreenPuaEnabled", "") {
        Some(0) => State::Off,
        Some(_) => State::On,
        None => State::Unknown,
    };
    Check {
        name: "Block unwanted app downloads in Edge",
        detail: match state {
            State::On => {
                "Microsoft Edge blocks downloads of apps that are unwanted but not harmful"
            }
            State::Off => "Microsoft Edge lets you download apps that are unwanted but not harmful",
            State::Unknown => "Could not read this setting",
        }
        .to_string(),
        state,
        fix: Some(Protection::EdgeUnwantedDownloads),
    }
}

/// The Microsoft vulnerable driver blocklist. Windows 11 turns it on by itself, so unset is on.
fn driver_blocklist(reg: &dyn Registry) -> Check {
    let off = dword(
        reg,
        r"SYSTEM\CurrentControlSet\Control\CI\Config",
        "VulnerableDriverBlocklistEnable",
    ) == Some(0);
    Check {
        name: "Vulnerable driver blocklist",
        detail: if off {
            "Drivers known to be abused by attackers can load. A restart finishes a change.".into()
        } else {
            "Windows does not load drivers known to be abused by attackers".into()
        },
        state: if off { State::Off } else { State::On },
        fix: Some(Protection::DriverBlocklist),
    }
}

/// LSA protection: Windows guards the process that holds sign-in secrets. 1 is locked in the
/// firmware, which only the firmware can undo, so it has no switch.
fn lsa_protection(reg: &dyn Registry) -> Check {
    let value = dword(reg, r"SYSTEM\CurrentControlSet\Control\Lsa", "RunAsPPL");
    let state = match value {
        Some(1 | 2) => State::On,
        _ => State::Off,
    };
    Check {
        name: "Local Security Authority protection",
        detail: match state {
            State::On => "Windows guards the part that keeps your sign-in secrets",
            _ => "The part that keeps your sign-in secrets is not guarded against other programs. A restart finishes a change.",
        }
        .into(),
        state,
        fix: (value != Some(1)).then_some(Protection::LsaProtection),
    }
}

/// The trusted platform module, from Windows' TPM class (administrators only).
fn tpm_check(present: Option<bool>) -> Vec<Check> {
    present
        .map(|on| Check {
            name: "TPM (security chip)",
            detail: if on {
                "Keeps encryption keys and Windows Hello safe".into()
            } else {
                "Missing or switched off in the firmware settings".into()
            },
            state: if on { State::On } else { State::Off },
            fix: None,
        })
        .into_iter()
        .collect()
}

/// Domains malware likes to redirect or block in the hosts file: Windows Update, Defender and
/// the antivirus makers.
const GUARDED_DOMAINS: &[&str] = &[
    "windowsupdate.com",
    "update.microsoft.com",
    "download.microsoft.com",
    "wdcp.microsoft.com",
    "smartscreen.microsoft.com",
    "definitionupdates.microsoft.com",
    "malwarebytes.com",
    "eset.com",
    "bitdefender.com",
    "kaspersky.com",
    "avast.com",
    "norton.com",
];

/// The hosts file check: lines that point Windows Update, Defender or antivirus sites elsewhere.
pub fn hosts_check(text: Option<&str>) -> Check {
    let Some(text) = text else {
        return Check {
            name: "Hosts file",
            detail: "Could not read the hosts file".into(),
            state: State::Unknown,
            fix: None,
        };
    };
    let mut entries = 0;
    let mut bad: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        let (Some(_address), names) = (parts.next(), parts) else {
            continue;
        };
        entries += 1;
        for name in names {
            let name = name.to_lowercase();
            if GUARDED_DOMAINS
                .iter()
                .any(|d| name == *d || name.ends_with(&format!(".{d}")))
                && !bad.contains(&name)
            {
                bad.push(name);
            }
        }
    }
    let (state, detail) = if !bad.is_empty() {
        (
            State::Off,
            format!(
                "Points away security sites ({}). Malware does this to stop updates; remove those lines.",
                bad.join(", ")
            ),
        )
    } else if entries == 0 {
        (
            State::On,
            "Clean: no site is pointed anywhere else".to_string(),
        )
    } else {
        (
            State::On,
            format!("{entries} entries, none for Windows Update, Defender or antivirus sites"),
        )
    };
    Check {
        name: "Hosts file",
        detail,
        state,
        fix: None,
    }
}

fn dword(reg: &dyn Registry, path: &str, name: &str) -> Option<u32> {
    reg.get(Hive::LocalMachine, RegistryView::Native, path, name)
        .ok()
        .flatten()
        .and_then(|value| value.as_dword())
}

/// Whether the firewall is on for each kind of network. Only reads.
fn firewall(reg: &dyn Registry) -> Vec<Check> {
    NETWORKS
        .iter()
        .map(|(name, detail, key)| Check {
            name,
            fix: Some(Protection::Firewall(match *key {
                "StandardProfile" => 2,
                "PublicProfile" => 4,
                _ => 1,
            })),
            detail: (*detail).to_string(),
            state: dword(reg, &format!(r"{FIREWALL}\{key}"), "EnableFirewall").map_or(
                State::Unknown,
                |on| if on == 0 { State::Off } else { State::On },
            ),
        })
        .collect()
}

/// Defender's real-time protection and tamper protection. Only reads.
fn defender(reg: &dyn Registry) -> Vec<Check> {
    // Any of these switches Defender off, by setting or by policy.
    let realtime = format!(r"{DEFENDER}\Real-Time Protection");
    let policy_realtime = format!(r"{DEFENDER_POLICY}\Real-Time Protection");
    let switched_off = [
        (DEFENDER, "DisableAntiSpyware"),
        (DEFENDER, "DisableAntiVirus"),
        (DEFENDER_POLICY, "DisableAntiSpyware"),
        (DEFENDER_POLICY, "DisableAntiVirus"),
        (realtime.as_str(), "DisableRealtimeMonitoring"),
        (policy_realtime.as_str(), "DisableRealtimeMonitoring"),
    ]
    .iter()
    .any(|(path, name)| dword(reg, path, name) == Some(1));
    // When another antivirus is in charge, Defender's service steps aside.
    let protection = if switched_off {
        State::Off
    } else {
        match dword(reg, DEFENDER, "IsServiceRunning") {
            Some(0) => State::Off,
            Some(_) => State::On,
            None => State::Unknown,
        }
    };
    // 1 and 5 are the values Windows writes for "on", 0 and 4 for "off".
    let tamper = match dword(reg, &format!(r"{DEFENDER}\Features"), "TamperProtection") {
        Some(1 | 5) => State::On,
        Some(0 | 4) => State::Off,
        _ => State::Unknown,
    };
    // 1 sends safe samples and 3 sends all of them, which is what Windows shows as "on"; 0 asks
    // every time and 2 never sends. A policy, when there is one, wins over the setting.
    let samples = dword(
        reg,
        &format!(r"{DEFENDER_POLICY}\Spynet"),
        "SubmitSamplesConsent",
    )
    .or_else(|| dword(reg, &format!(r"{DEFENDER}\Spynet"), "SubmitSamplesConsent"));
    // 1 basic and 2 advanced are both "on"; a policy wins.
    let cloud = match dword(
        reg,
        &format!(r"{DEFENDER_POLICY}\Spynet"),
        "SpynetReporting",
    )
    .or_else(|| dword(reg, &format!(r"{DEFENDER}\Spynet"), "SpynetReporting"))
    {
        Some(1 | 2) => State::On,
        Some(0) => State::Off,
        // Windows writes it once Defender has run; until then its default, on, applies.
        _ => State::On,
    };
    let samples = match samples {
        Some(1 | 3) => State::On,
        Some(0 | 2) => State::Off,
        _ => State::Unknown,
    };
    // Blocking is 1. 0 is off and 2 only audits, reporting unwanted apps without stopping them,
    // which Windows also shows as off. A policy wins over the setting.
    let unwanted = match dword(reg, DEFENDER_POLICY, "PUAProtection")
        .or_else(|| dword(reg, DEFENDER, "PUAProtection"))
    {
        Some(1) => State::On,
        Some(0 | 2) => State::Off,
        _ => State::Unknown,
    };
    vec![
        Check {
            name: "Real-time protection",
            // Off because another antivirus is in charge is that antivirus's business, so then
            // there is no switch.
            fix: (switched_off || protection == State::On).then_some(Protection::RealTime),
            detail: match protection {
                State::On => "Defender scans files as they are opened",
                State::Off => "Defender is not scanning. Another antivirus may be in charge.",
                State::Unknown => "Could not read Defender's state",
            }
            .to_string(),
            state: protection,
        },
        Check {
            name: "Tamper protection",
            fix: None,
            detail: match tamper {
                State::On => "Other programs cannot turn Defender off",
                State::Off => "Other programs could turn Defender off",
                State::Unknown => "Could not read this setting",
            }
            .to_string(),
            state: tamper,
        },
        Check {
            name: "Automatic sample submission",
            fix: Some(Protection::SampleSubmission),
            detail: match samples {
                State::On => "Defender sends suspicious files to Microsoft for analysis",
                State::Off => "Defender does not send suspicious files to Microsoft",
                State::Unknown => "Could not read this setting",
            }
            .to_string(),
            state: samples,
        },
        Check {
            name: "Unwanted app blocking",
            fix: Some(Protection::UnwantedApps),
            detail: match unwanted {
                State::On => "Defender blocks apps that are unwanted but not harmful",
                State::Off => "Defender does not block apps that are unwanted but not harmful",
                State::Unknown => "Could not read this setting",
            }
            .to_string(),
            state: unwanted,
        },
        Check {
            name: "Cloud-delivered protection",
            fix: Some(Protection::CloudProtection),
            detail: match cloud {
                State::On => "Defender asks Microsoft about new files it does not know yet",
                State::Off => "Defender only knows what its downloaded definitions say",
                State::Unknown => "Could not read this setting",
            }
            .to_string(),
            state: cloud,
        },
    ]
}

/// Device security: memory integrity. Windows writes `Enabled` only once it has been switched on or
/// off, and a PC where it was never switched on is one Windows warns about, so a missing value
/// reads as off.
fn device(reg: &dyn Registry) -> Vec<Check> {
    let state = match dword(reg, MEMORY_INTEGRITY, "Enabled") {
        Some(0) | None => State::Off,
        Some(_) => State::On,
    };
    let locked = dword(reg, MEMORY_INTEGRITY, "Locked") == Some(1);
    vec![Check {
        name: "Memory integrity",
        fix: (!locked).then_some(Protection::MemoryIntegrity),
        detail: match state {
            State::On => "Windows keeps unsafe code out of its core",
            _ => "Windows does not keep unsafe code out of its core. The device may be vulnerable.",
        }
        .to_string(),
        state,
    }]
}

/// Account protection: whether this user is signed in with a Microsoft account, which is what
/// Windows Security asks for. Windows keeps an identity cache per user, found by the user's
/// profile folder, and it holds an entry only for a user linked to an online account.
fn account(reg: &dyn Registry, profile: Option<&str>) -> Vec<Check> {
    let linked = || -> Option<bool> {
        let profile = profile?;
        let sid = reg
            .subkeys(Hive::LocalMachine, RegistryView::Native, PROFILE_LIST)
            .ok()?
            .into_iter()
            .find(|sid| {
                reg.get(
                    Hive::LocalMachine,
                    RegistryView::Native,
                    &format!(r"{PROFILE_LIST}\{sid}"),
                    "ProfileImagePath",
                )
                .ok()
                .flatten()
                .and_then(|value| value.as_string())
                .is_some_and(|path| path.eq_ignore_ascii_case(profile))
            })?;
        let cache = reg.subkeys(
            Hive::LocalMachine,
            RegistryView::Native,
            &format!(r"{IDENTITY_STORE}\{sid}\IdentityCache"),
        );
        Some(cache.is_ok_and(|entries| !entries.is_empty()))
    };
    let state = match linked() {
        Some(true) => State::On,
        Some(false) => State::Off,
        None => State::Unknown,
    };
    vec![account_check(state)]
}

/// The account tile for a state, its line included, so the two always agree.
fn account_check(state: State) -> Check {
    Check {
        name: "Microsoft account",
        fix: None,
        detail: match state {
            State::On => "Signed in with a Microsoft account",
            State::Off => {
                "A local account. Windows suggests a Microsoft account for more protection."
            }
            State::Unknown => "Could not tell which kind of account this is",
        }
        .to_string(),
        state,
    }
}

/// Shows the account as `state` whatever the registry says. For trying the page out only.
pub fn pretend_account(findings: &mut Findings, state: State) {
    findings.account = vec![account_check(state)];
}

/// Reads this PC's protections for the user whose profile folder is `profile`. Only reads.
pub fn read_for(reg: &dyn Registry, profile: Option<&str>) -> Findings {
    Findings {
        app_control: vec![
            smartscreen(reg),
            store_smartscreen(reg),
            edge_unwanted_downloads(reg),
        ],
        network_more: vec![remote_desktop(reg)],
        device_more: vec![secure_boot(reg), lsa_protection(reg), driver_blocklist(reg)],
        uac: vec![uac(reg)],
        uac_level: uac_level(reg),
        autoplay_blocked: Some(
            user_dword(
                reg,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers",
                "DisableAutoplay",
            ) == Some(1),
        ),
        smart_app_control: dword(
            reg,
            r"SYSTEM\CurrentControlSet\Control\CI\Policy",
            "VerifiedAndReputablePolicyState",
        ),
        bitlocker: None,
        defender_status: None,
        dns: None,
        antivirus: Vec::new(),
        firewall: firewall(reg),
        defender: defender(reg),
        device: device(reg),
        account: account(reg, profile),
    }
}

pub fn read(reg: &dyn Registry) -> Findings {
    Findings {
        // Security Center answers in a few milliseconds.
        antivirus: crate::antivirus::list().unwrap_or_default(),
        dns: crate::dns::current(&crate::scan::system_env).ok(),
        defender_status: crate::defender::read(&crate::scan::system_env).ok(),
        bitlocker: bitlocker_now(),
        ..with_wmi_checks(read_for(reg, std::env::var("USERPROFILE").ok().as_deref()))
    }
}

/// The system drive's BitLocker state (administrators only).
fn bitlocker_now() -> Option<bool> {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    crate::hardware::bitlocker_on(&drive)
}

/// Memory integrity starts or stops working only at the next start of Windows, so the setting and
/// what is running can disagree for a while; say so instead of leaving the switch looking wrong.
fn restart_note(check: &mut Check, running: Option<bool>) {
    match (check.state, running) {
        (State::On, Some(false)) => {
            check.detail = "Switched on. It starts working after you restart Windows.".into();
        }
        (State::Off, Some(true)) => {
            check.detail = "Switched off. It keeps working until you restart Windows.".into();
        }
        _ => {}
    }
}

/// Adds what only WMI or files can say: the TPM and the hosts file.
fn with_wmi_checks(mut findings: Findings) -> Findings {
    findings
        .device_more
        .extend(tpm_check(crate::hardware::tpm_enabled()));
    if let Some(check) = findings.device.first_mut() {
        restart_note(check, crate::hardware::memory_integrity_running());
    }
    let hosts = std::env::var("SystemRoot").ok().and_then(|root| {
        std::fs::read_to_string(format!(r"{root}\System32\drivers\etc\hosts")).ok()
    });
    findings.network_more.push(hosts_check(hosts.as_deref()));
    findings
}

/// How many protections are off, for the health score; `None` when none could be read.
pub fn off_count(findings: &Findings) -> Option<usize> {
    let readable = findings
        .counted()
        .any(|check| check.state != State::Unknown);
    readable.then(|| {
        findings
            .counted()
            .filter(|check| check.state == State::Off)
            .count()
    })
}

/// The protections that could be read: how many, how many are on, and the names of those off.
pub struct Tally {
    pub known: usize,
    pub on: usize,
    pub off: Vec<&'static str>,
    /// Of those off, the ones FusionPC can switch on itself.
    pub switchable: usize,
}

/// `None` when nothing could be read, like `off_count`.
pub fn tally(findings: &Findings) -> Option<Tally> {
    let known: Vec<&Check> = findings
        .counted()
        .filter(|check| check.state != State::Unknown)
        .collect();
    (!known.is_empty()).then(|| Tally {
        known: known.len(),
        on: known
            .iter()
            .filter(|check| check.state == State::On)
            .count(),
        off: known
            .iter()
            .filter(|check| check.state == State::Off)
            .map(|check| check.name)
            .collect(),
        switchable: known
            .iter()
            .filter(|check| check.state == State::Off && check.fix.is_some())
            .count(),
    })
}

/// Switches the person has moved and Windows has not finished with. They run one at a time; each
/// shows where the person put it until the page has read Windows again, so no switch jumps back,
/// and the other switches stay as they are and can be moved meanwhile.
#[derive(Clone, Debug, Default)]
pub struct Switching {
    wanted: Vec<(Protection, bool)>,
    queue: std::collections::VecDeque<(Protection, bool)>,
    running: bool,
    /// Counts the moves, so a read of Windows started before the last move can be told apart.
    moves: u32,
}

impl Switching {
    /// Where the person last put this switch, while that is still being done.
    pub fn shown(&self, fix: Protection) -> Option<bool> {
        self.wanted
            .iter()
            .find(|(f, _)| *f == fix)
            .map(|(_, on)| *on)
    }

    pub fn moved(&mut self, fix: Protection, on: bool) {
        self.wanted.retain(|(f, _)| *f != fix);
        self.wanted.push((fix, on));
        self.queue.push_back((fix, on));
        self.moves = self.moves.wrapping_add(1);
    }

    /// Call when a read of Windows starts; [`Self::read_arrived`] takes what this returns.
    pub fn read_started(&self) -> u32 {
        self.moves
    }

    /// The next switch to run, unless one is running.
    pub fn next_move(&mut self) -> Option<(Protection, bool)> {
        if self.running {
            return None;
        }
        let next = self.queue.pop_front();
        self.running = next.is_some();
        next
    }

    pub fn finished(&mut self) {
        self.running = false;
    }

    /// A new User Account Control level is on its way.
    pub fn uac_pending(&self) -> bool {
        self.wanted
            .iter()
            .any(|(f, _)| matches!(f, Protection::UacLevel(_)))
    }

    /// Nothing is running or waiting.
    pub fn idle(&self) -> bool {
        !self.running && self.queue.is_empty()
    }

    /// Windows was read again. Whether to use the answer: not if a switch moved after the read
    /// began, as it may predate that change and would put the switch back. A newer read follows.
    pub fn read_arrived(&mut self, started: u32) -> bool {
        if started != self.moves {
            return false;
        }
        if self.idle() {
            self.wanted.clear();
        }
        true
    }
}

/// Runs one of FusionPC's own steps (`fusionpc <args>`) through the allowlisted runner.
pub fn run_step(
    args: &[String],
    timeout: std::time::Duration,
) -> Result<crate::process::ProgramOutput, String> {
    use crate::process::CommandRunner;
    let env = crate::scan::system_env;
    let runner = crate::process::SystemRunner { env: &env };
    let program = crate::commands::resolve_system_program(crate::builtin::PROGRAM, &env)
        .map_err(|e| format!("{e:?}"))?;
    runner
        .run(&program, args, timeout)
        .map_err(|e| e.to_string())
}

/// Where a protection FusionPC cannot switch on is changed instead.
pub fn changed_where(name: &str) -> &'static str {
    match name {
        "Secure Boot" | "TPM (security chip)" => "in the PC's firmware (BIOS) settings",
        _ => "in Windows Security",
    }
}

/// One sentence for the page's subtitle.
pub fn overview_line(findings: &Findings) -> String {
    let (mut off, mut unknown, mut total) = (0, 0, 0);
    for check in findings.counted() {
        total += 1;
        match check.state {
            State::Off => off += 1,
            State::Unknown => unknown += 1,
            State::On => {}
        }
    }
    match (off, unknown) {
        _ if total == 0 || unknown == total => "Could not read the security settings.".into(),
        (0, 0) => "Everything checked is on.".into(),
        (0, _) => "Nothing is off, but some settings could not be read.".into(),
        (1, _) => "1 protection is off.".into(),
        (n, _) => format!("{n} protections are off."),
    }
}

/// Each kind of network with its own state, like "Private: On · Public: Off · Domain: On".
pub fn network_line(networks: &[Check]) -> String {
    networks
        .iter()
        .map(|check| {
            let kind = check.name.trim_end_matches(" networks");
            format!("{kind}: {}", state_name(check.state))
        })
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// Whether to offer the way back to a local account: only when Windows says this user has a
/// Microsoft account.
pub fn offers_local_account(findings: &Findings) -> bool {
    findings
        .account
        .iter()
        .any(|check| check.state == State::On)
}

/// The Windows page where each kind of protection is switched on.
pub const FIREWALL_PAGE: &str = "windowsdefender://network";

pub const DEFENDER_PAGE: &str = "windowsdefender://threatsettings";

pub const DEVICE_PAGE: &str = "windowsdefender://devicesecurity";

pub const ACCOUNT_PAGE: &str = "ms-settings:yourinfo";

pub const APP_BROWSER_PAGE: &str = "windowsdefender://appbrowser";

/// Control Panel's BitLocker Drive Encryption.
pub const BITLOCKER_PAGE: &str = "shell:::{D9EF8727-CAC2-4e60-809E-86F80A666C91}";

/// The folder of the hosts file, to open it from there.
pub const HOSTS_FOLDER: &str = r"C:\Windows\System32\drivers\etc";

/// The question before turning off the firewall or real-time protection.
pub fn confirm_text(fix: Protection, on: bool, findings: &Findings) -> String {
    match (fix, on) {
        (Protection::RemoteDesktop, _) => {
            return "Turn Remote Desktop on? Anyone who knows this PC's address and an account's password can then sign in to it from another PC. Windows' firewall rules for it are turned on too.".into();
        }
        (Protection::MemoryIntegrity, _) => {
            return "Turn memory integrity off? Windows' core then accepts drivers it would refuse as unsafe. It takes effect after a restart.".into();
        }
        (Protection::UacLevel(_), _) => {
            return "Never notify? Programs then get administrator rights without asking you, including harmful ones.".into();
        }
        _ => {}
    }
    match fix {
        Protection::Firewall(mask) => {
            let networks: Vec<&str> = findings
                .firewall
                .iter()
                .filter(|c| matches!(c.fix, Some(Protection::Firewall(bit)) if bit & mask != 0))
                .map(|c| c.name)
                .collect();
            format!(
                "Turn the firewall off for {}? Other devices on those networks could then reach programs on this PC.",
                networks.join(", ").to_lowercase()
            )
        }
        _ => "Turn real-time protection off? Defender stops checking files as they are opened. Windows turns it back on by itself after a while.".into(),
    }
}

/// The word beside a protection's mark. For the two whose safe state is not "on", it says that
/// state: Remote Desktop is safe when off, the hosts file when clean.
pub fn state_word(check: &Check) -> &'static str {
    match (check.name, check.state) {
        ("Remote Desktop", State::On) => "Off",
        ("Remote Desktop", State::Off) => "On",
        ("Hosts file", State::On) => "Clean",
        ("Hosts file", State::Off) => "Changed",
        ("TPM (security chip)", State::On) => "Ready",
        ("TPM (security chip)", State::Off) => "Not ready",
        ("Secure Boot", State::On) => "Enabled",
        ("Secure Boot", State::Off) => "Disabled",
        _ => state_name(check.state),
    }
}

/// The list's entries: automatic first, then each provider, then (when the servers were set by
/// hand) what they are.
pub fn dns_choices(current: &crate::dns::Current) -> (Vec<String>, usize) {
    use crate::dns::{Current, PROVIDERS};
    let mut items = vec!["Automatic (your network's)".to_string()];
    items.extend(PROVIDERS.iter().map(|p| format!("{}, encrypted", p.name)));
    let selected = match current {
        Current::Automatic => 0,
        Current::Provider(p) => PROVIDERS
            .iter()
            .position(|q| q.id == p.id)
            .map_or(0, |i| i + 1),
        Current::Other(servers) => {
            items.push(format!("Set by hand: {servers}"));
            items.len() - 1
        }
    };
    (items, selected)
}

/// The names of User Account Control's levels, as Windows' slider shows them.
pub const UAC_NAMES: [&str; 4] = [
    "Always notify",
    "Notify when apps make changes (default)",
    "Notify without dimming the desktop",
    "Never notify",
];

/// Seconds since 1970.
pub fn seconds_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Starts a Defender scan in the command line, which goes on when the window closes.
pub fn start_scan(full: bool) -> Result<(), String> {
    let kind = if full { "full" } else { "quick" };
    crate::process::start_own_command_line(&["defender-scan", kind])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Asks Defender to stop the running scan, through FusionPC's own action. A moment.
pub fn stop_scan() -> Result<(), String> {
    use crate::process::CommandRunner;
    let env = crate::scan::system_env;
    let runner = crate::process::SystemRunner { env: &env };
    let program = crate::commands::resolve_system_program(crate::builtin::PROGRAM, &env)
        .map_err(|e| format!("{e:?}"))?;
    let args = ["defender".to_string(), "stop-scan".to_string()];
    let output = runner
        .run(&program, &args, std::time::Duration::from_secs(30))
        .map_err(|e| e.to_string())?;
    if output.success() {
        Ok(())
    } else {
        Err(output.last_line())
    }
}

/// Defender's newest scan. A fraction of a second; only reads.
pub fn read_scan() -> Option<crate::defender::ScanRun> {
    crate::defender::last_scan(&crate::scan::system_env)
        .ok()
        .flatten()
}

/// Windows Security's protection history, where each detection can be restored or removed.
pub const PROTECTION_HISTORY_PAGE: &str = "windowsdefender://history";

/// The word for a state: On, Off or Unknown.
pub fn state_name(state: State) -> &'static str {
    match state {
        State::On => "On",
        State::Off => "Off",
        State::Unknown => "Unknown",
    }
}

/// Switches a protection on or off through FusionPC's own allowlisted action and says what
/// happened. Up to a minute; runs in the background.
pub fn switch(fix: Protection, on: bool) -> Result<String, String> {
    let word = if on { "on" } else { "off" };
    run_step(&fix.args_for(on), std::time::Duration::from_secs(60)).and_then(|output| {
        if output.success() {
            Ok(format!("Switched {word}."))
        } else {
            Err(format!(
                "It could not be switched {word}: {}",
                output.last_line()
            ))
        }
    })
}

/// Puts the DNS list's choice in place: 0 is automatic, then the providers in order. Up to a
/// minute; runs in the background.
pub fn set_dns(index: usize) -> Result<String, String> {
    let args: Vec<String> = match index {
        0 => vec!["dns".into(), "automatic".into()],
        i => {
            let provider = crate::dns::PROVIDERS
                .get(i - 1)
                .ok_or("that resolver is not in the list")?;
            vec!["dns".into(), "use".into(), provider.id.into()]
        }
    };
    run_step(&args, std::time::Duration::from_secs(60)).and_then(|output| {
        if output.success() {
            Ok(format!("DNS: {}.", output.stdout.trim()))
        } else {
            Err(format!("DNS could not be changed: {}", output.last_line()))
        }
    })
}

/// The DNS list's entry for what is in place now, or `None` for servers set by hand.
pub fn dns_index(current: Option<&crate::dns::Current>) -> Option<usize> {
    use crate::dns::{Current, PROVIDERS};
    match current {
        Some(Current::Automatic) => Some(0),
        Some(Current::Provider(p)) => PROVIDERS.iter().position(|q| q.id == p.id).map(|i| i + 1),
        _ => None,
    }
}

/// Updates Defender's definitions. Can take long; runs in the background.
pub fn update_defender() -> Result<String, String> {
    let args = ["defender".to_string(), "update".to_string()];
    run_step(&args, std::time::Duration::from_secs(6 * 3600)).and_then(|output| {
        if output.success() {
            Ok(format!("Defender: {}.", output.stdout.trim()))
        } else {
            Err(format!("Defender did not do it: {}", output.last_line()))
        }
    })
}

/// Every protection the page shows, as a name and a line about it, for the search to find: the
/// firewall as one, then each of the others.
pub fn searchable(findings: &Findings) -> Vec<(String, String)> {
    let mut items = vec![(
        "Firewall".to_string(),
        format!(
            "network private public domain {}",
            network_line(&findings.firewall)
        ),
    )];
    // Every protection the page lists, wherever it sits on it.
    items.extend(
        findings
            .all()
            .filter(|check| !findings.firewall.iter().any(|f| std::ptr::eq(f, *check)))
            .map(|check| (check.name.to_string(), check.detail.clone())),
    );
    // The rows that are not protections to count, each only when the page shows it (Windows 10
    // has no Smart App Control; BitLocker cannot be read on every edition).
    if findings.smart_app_control.is_some() {
        items.push((
            "Smart App Control".into(),
            "apps windows knows to be safe, reputation".into(),
        ));
    }
    items.push((
        "Block AutoPlay".into(),
        "usb stick disc phone starts nothing by itself".into(),
    ));
    if findings.bitlocker.is_some() {
        items.push((
            "BitLocker drive encryption".into(),
            "encrypt system drive lost stolen pc".into(),
        ));
    }
    items.push((
        "Reputation-based protection".into(),
        "smartscreen apps files download unwanted potentially edge store".into(),
    ));
    items.extend(findings.antivirus.iter().map(|product| {
        (
            product.name.clone(),
            "antivirus virus threat protection".to_string(),
        )
    }));
    items
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io;

    use crate::registry::Value;

    use super::*;

    /// Holds a few values by key path and name, so no test reads the real registry.
    #[derive(Default)]
    struct Fake {
        dwords: HashMap<(String, String), u32>,
        strings: HashMap<(String, String), String>,
        keys: HashMap<String, Vec<String>>,
    }

    /// The profile folder and identity of the user the account tests pretend to be.
    const PROFILE: &str = r"C:\Users\test";
    const SID: &str = "S-1-5-21-1-2-3-1001";

    impl Fake {
        fn put(&mut self, path: &str, name: &str, value: u32) {
            self.dwords
                .insert((path.to_string(), name.to_string()), value);
        }

        /// Makes `PROFILE` a user, linked to an online account or not.
        fn user(&mut self, linked: bool) {
            self.keys
                .insert(PROFILE_LIST.to_string(), vec![SID.to_string()]);
            self.strings.insert(
                (format!(r"{PROFILE_LIST}\{SID}"), "ProfileImagePath".into()),
                PROFILE.to_string(),
            );
            if linked {
                self.keys.insert(
                    format!(r"{IDENTITY_STORE}\{SID}\IdentityCache"),
                    vec![SID.to_string()],
                );
            }
        }

        fn firewall(&mut self, profile: &str, on: u32) {
            self.put(&format!(r"{FIREWALL}\{profile}"), "EnableFirewall", on);
        }
    }

    impl Registry for Fake {
        fn subkeys(&self, _: Hive, _: RegistryView, path: &str) -> io::Result<Vec<String>> {
            self.keys
                .get(path)
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
        fn values(&self, _: Hive, _: RegistryView, _: &str) -> io::Result<Vec<(String, Value)>> {
            Ok(Vec::new())
        }
        fn get(
            &self,
            _: Hive,
            _: RegistryView,
            path: &str,
            name: &str,
        ) -> io::Result<Option<Value>> {
            let key = (path.to_string(), name.to_string());
            Ok(self
                .dwords
                .get(&key)
                .map(|value| Value::dword(*value))
                .or_else(|| self.strings.get(&key).map(|text| Value::string(text))))
        }
        fn set(&self, _: Hive, _: RegistryView, _: &str, _: &str, _: &Value) -> io::Result<()> {
            Err(io::Error::other("read-only fake"))
        }
        fn delete_value(&self, _: Hive, _: RegistryView, _: &str, _: &str) -> io::Result<()> {
            Err(io::Error::other("read-only fake"))
        }
        fn delete_key(&self, _: Hive, _: RegistryView, _: &str) -> io::Result<()> {
            Err(io::Error::other("read-only fake"))
        }
    }

    fn states(checks: &[Check]) -> Vec<State> {
        checks.iter().map(|check| check.state).collect()
    }

    #[test]
    fn defenders_settings_are_not_warnings_while_another_antivirus_is_in_charge() {
        let off = |name| Check {
            name,
            detail: String::new(),
            state: State::Off,
            fix: None,
        };
        let product = |name: &str, open: &str| crate::antivirus::Antivirus {
            name: name.into(),
            on: !open.starts_with("windowsdefender"),
            up_to_date: true,
            open: open.into(),
        };
        let mut findings = Findings {
            defender: vec![off("Real-time protection"), off("Network protection")],
            antivirus: vec![product("Windows Defender", "windowsdefender://")],
            ..Findings::default()
        };
        // Alone, Defender being off is a warning.
        assert!(findings.in_charge().is_none());
        assert_eq!(off_count(&findings), Some(2));
        // With Norton on, Defender's settings are left out of the count.
        findings
            .antivirus
            .insert(0, product("Norton 360", r"C:\Norton\wsc_proxy.exe"));
        assert_eq!(
            findings.in_charge().map(|p| p.name.as_str()),
            Some("Norton 360")
        );
        assert_eq!(off_count(&findings), None);
    }

    #[test]
    fn search_offers_smart_app_control_and_bitlocker_only_when_the_page_shows_them() {
        let names = |findings: &Findings| -> Vec<String> {
            searchable(findings)
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        let none = Findings::default();
        assert!(!names(&none).iter().any(|n| n == "Smart App Control"));
        assert!(
            !names(&none)
                .iter()
                .any(|n| n == "BitLocker drive encryption")
        );
        let read = Findings {
            smart_app_control: Some(0),
            bitlocker: Some(false),
            ..Findings::default()
        };
        assert!(names(&read).iter().any(|n| n == "Smart App Control"));
        assert!(
            names(&read)
                .iter()
                .any(|n| n == "BitLocker drive encryption")
        );
    }

    #[test]
    fn memory_integrity_says_when_a_restart_is_still_needed() {
        let check = |state| Check {
            name: "Memory integrity",
            detail: "plain".into(),
            state,
            fix: None,
        };
        let mut on = check(State::On);
        restart_note(&mut on, Some(true));
        assert_eq!(on.detail, "plain");
        restart_note(&mut on, Some(false));
        assert!(on.detail.contains("after you restart"), "{}", on.detail);
        let mut off = check(State::Off);
        restart_note(&mut off, None);
        assert_eq!(off.detail, "plain");
        restart_note(&mut off, Some(true));
        assert!(off.detail.contains("until you restart"), "{}", off.detail);
    }

    #[test]
    fn each_kind_of_network_is_read_on_its_own() {
        let mut fake = Fake::default();
        fake.firewall("StandardProfile", 1);
        fake.firewall("PublicProfile", 0);
        let found = read(&fake);
        assert_eq!(
            states(&found.firewall),
            [State::On, State::Off, State::Unknown]
        );
        assert_eq!(found.firewall[1].name, "Public networks");
    }

    #[test]
    fn defender_is_on_when_its_service_runs_and_nothing_switched_it_off() {
        let mut fake = Fake::default();
        fake.put(DEFENDER, "IsServiceRunning", 1);
        fake.put(DEFENDER, "DisableAntiSpyware", 0);
        fake.put(&format!(r"{DEFENDER}\Features"), "TamperProtection", 5);
        fake.put(&format!(r"{DEFENDER}\Spynet"), "SubmitSamplesConsent", 1);
        fake.put(DEFENDER, "PUAProtection", 1);
        assert_eq!(states(&read(&fake).defender), [State::On; 5]);
        // Cloud-delivered protection: 0 is off, and a policy wins over the setting.
        fake.put(&format!(r"{DEFENDER}\Spynet"), "SpynetReporting", 0);
        assert_eq!(read(&fake).defender[4].state, State::Off);
        fake.put(&format!(r"{DEFENDER_POLICY}\Spynet"), "SpynetReporting", 2);
        assert_eq!(read(&fake).defender[4].state, State::On);
    }

    #[test]
    fn a_switch_or_a_policy_turns_defender_off_and_a_stopped_service_does_too() {
        for (path, name) in [
            (DEFENDER, "DisableAntiSpyware"),
            (DEFENDER_POLICY, "DisableAntiVirus"),
            (
                r"SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection",
                "DisableRealtimeMonitoring",
            ),
        ] {
            let mut fake = Fake::default();
            fake.put(DEFENDER, "IsServiceRunning", 1);
            fake.put(path, name, 1);
            assert_eq!(read(&fake).defender[0].state, State::Off, "{name}");
        }
        let mut stopped = Fake::default();
        stopped.put(DEFENDER, "IsServiceRunning", 0);
        assert_eq!(read(&stopped).defender[0].state, State::Off);
    }

    #[test]
    fn what_cannot_be_read_is_unknown_and_tamper_values_are_mapped() {
        let nothing = read(&Fake::default());
        // Cloud-delivered protection is unset until Defender has run, and on by default.
        assert_eq!(states(&nothing.defender)[..4], [State::Unknown; 4]);
        assert_eq!(nothing.defender[4].state, State::On);
        let tamper = |value| {
            let mut fake = Fake::default();
            fake.put(&format!(r"{DEFENDER}\Features"), "TamperProtection", value);
            read(&fake).defender[1].state
        };
        assert_eq!(
            [tamper(0), tamper(1), tamper(4), tamper(5), tamper(9)],
            [State::Off, State::On, State::Off, State::On, State::Unknown]
        );
    }

    #[test]
    fn sample_submission_follows_windows_and_a_policy_wins_over_the_setting() {
        let state = |setting: Option<u32>, policy: Option<u32>| {
            let mut fake = Fake::default();
            if let Some(value) = setting {
                fake.put(
                    &format!(r"{DEFENDER}\Spynet"),
                    "SubmitSamplesConsent",
                    value,
                );
            }
            if let Some(value) = policy {
                fake.put(
                    &format!(r"{DEFENDER_POLICY}\Spynet"),
                    "SubmitSamplesConsent",
                    value,
                );
            }
            read(&fake).defender[2].state
        };
        assert_eq!(
            [
                state(Some(0), None),
                state(Some(1), None),
                state(Some(2), None),
                state(Some(3), None),
                state(Some(9), None),
                state(None, None),
                // A policy that says "never" beats a setting that says "send".
                state(Some(1), Some(2)),
            ],
            [
                State::Off,
                State::On,
                State::Off,
                State::On,
                State::Unknown,
                State::Unknown,
                State::Off
            ]
        );
    }

    #[test]
    fn the_new_readings_follow_windows_settings() {
        let mut fake = Fake::default();
        fake.put(SYSTEM_POLICIES, "EnableLUA", 0);
        fake.put(
            r"SYSTEM\CurrentControlSet\Control\Terminal Server",
            "fDenyTSConnections",
            0,
        );
        fake.put(
            r"SYSTEM\CurrentControlSet\Control\SecureBoot\State",
            "UEFISecureBootEnabled",
            1,
        );
        let found = read_for(&fake, None);
        assert_eq!(found.uac[0].state, State::Off);
        assert_eq!(
            found.uac[0].fix.map(Protection::fix_label),
            Some("Restore the default")
        );
        assert_eq!(found.network_more[0].state, State::Off, "Remote Desktop on");
        assert_eq!(found.device_more[0].state, State::On, "Secure Boot on");
        assert_eq!(
            found.app_control[0].state,
            State::On,
            "SmartScreen unset is Windows' default"
        );
        assert_eq!(found.autoplay_blocked, Some(false));
    }

    #[test]
    fn the_hosts_file_is_flagged_only_for_security_sites() {
        assert_eq!(
            hosts_check(Some(
                "# nothing
"
            ))
            .state,
            State::On
        );
        assert_eq!(
            hosts_check(Some(
                "0.0.0.0 ads.example.com
"
            ))
            .state,
            State::On
        );
        let bad = hosts_check(Some(
            "127.0.0.1 download.windowsupdate.com # blocked
",
        ));
        assert_eq!(bad.state, State::Off);
        assert!(bad.detail.contains("download.windowsupdate.com"));
        assert_eq!(hosts_check(None).state, State::Unknown);
    }

    #[test]
    fn the_off_count_is_known_only_when_something_could_be_read() {
        assert_eq!(off_count(&Findings::default()), None);
        let mut fake = Fake::default();
        fake.user(false);
        // Memory integrity and LSA protection read as off; the rest is unreadable here
        // (SmartScreen and User Account Control read as Windows' defaults, on). A local account
        // is a choice, not a protection, so it is not counted.
        assert_eq!(off_count(&read_for(&fake, Some(PROFILE))), Some(2));
        assert_eq!(off_count(&read_for(&Fake::default(), None)), Some(2));
    }

    #[test]
    fn the_account_is_a_microsoft_one_only_when_windows_links_the_user_to_one() {
        let state = |fake: &Fake, profile: Option<&str>| read_for(fake, profile).account[0].state;
        let mut local = Fake::default();
        local.user(false);
        let mut linked = Fake::default();
        linked.user(true);
        assert_eq!(state(&local, Some(PROFILE)), State::Off);
        assert_eq!(state(&linked, Some(PROFILE)), State::On);
        // The folder name is compared without regard to case, as Windows does.
        assert_eq!(state(&linked, Some(r"c:\users\TEST")), State::On);
        // Another user's folder, a PC that lists no users, or no folder at all: nothing is claimed.
        assert_eq!(state(&linked, Some(r"C:\Users\other")), State::Unknown);
        assert_eq!(state(&Fake::default(), Some(PROFILE)), State::Unknown);
        assert_eq!(state(&linked, None), State::Unknown);
    }

    #[test]
    fn unwanted_app_blocking_is_on_only_when_it_blocks_and_a_policy_wins() {
        let state = |setting: Option<u32>, policy: Option<u32>| {
            let mut fake = Fake::default();
            if let Some(value) = setting {
                fake.put(DEFENDER, "PUAProtection", value);
            }
            if let Some(value) = policy {
                fake.put(DEFENDER_POLICY, "PUAProtection", value);
            }
            read(&fake).defender[3].state
        };
        assert_eq!(
            [
                state(Some(0), None),
                state(Some(1), None),
                // Audit mode reports but does not block.
                state(Some(2), None),
                state(Some(7), None),
                state(None, None),
                state(Some(0), Some(1)),
            ],
            [
                State::Off,
                State::On,
                State::Off,
                State::Unknown,
                State::Unknown,
                State::On
            ]
        );
    }

    #[test]
    fn memory_integrity_is_on_only_when_windows_says_so() {
        let state = |value: Option<u32>| {
            let mut fake = Fake::default();
            if let Some(value) = value {
                fake.put(MEMORY_INTEGRITY, "Enabled", value);
            }
            read(&fake).device[0].state
        };
        assert_eq!(
            [state(Some(1)), state(Some(0)), state(None)],
            [State::On, State::Off, State::Off]
        );
    }

    #[test]
    #[ignore = "reads the real registry"]
    fn the_real_protections_can_be_read() {
        let found = read(&crate::registry::SystemRegistry);
        for check in found.all() {
            println!("{}: {:?}", check.name, check.state);
        }
        assert!(found.all().any(|check| check.state != State::Unknown));
    }

    #[test]
    fn a_new_uac_level_is_seen_as_pending_until_windows_is_read() {
        let mut switching = Switching::default();
        assert!(!switching.uac_pending());
        switching.moved(Protection::NetworkProtection, true);
        assert!(!switching.uac_pending());
        switching.moved(Protection::UacLevel(1), true);
        assert!(switching.uac_pending());
    }
    #[test]
    fn switches_run_one_at_a_time_and_show_where_they_were_put_until_windows_is_read() {
        let (a, b) = (Protection::NetworkProtection, Protection::AutoPlayBlocked);
        let mut switching = Switching::default();
        assert!(switching.idle());
        assert_eq!(switching.shown(a), None);
        switching.moved(a, true);
        assert_eq!(switching.next_move(), Some((a, true)));
        // The other switch can be moved meanwhile, and waits its turn.
        switching.moved(b, false);
        assert_eq!(switching.next_move(), None);
        assert_eq!(switching.shown(b), Some(false));
        // A read that arrives now does not make either jump back.
        assert!(switching.read_arrived(switching.read_started()));
        assert_eq!(switching.shown(a), Some(true));
        switching.finished();
        assert_eq!(switching.next_move(), Some((b, false)));
        switching.finished();
        assert!(switching.idle());
        assert_eq!(
            switching.shown(a),
            Some(true),
            "until Windows is read again"
        );
        assert!(switching.read_arrived(switching.read_started()));
        assert_eq!(switching.shown(a), None);
        assert_eq!(switching.shown(b), None);
    }
    #[test]
    fn a_read_begun_before_the_last_move_is_not_used() {
        let a = Protection::NetworkProtection;
        let mut switching = Switching::default();
        let early = switching.read_started();
        switching.moved(a, true);
        assert_eq!(switching.next_move(), Some((a, true)));
        switching.finished();
        // The slow read arrives after the change is done, and must not put the switch back.
        assert!(!switching.read_arrived(early));
        assert_eq!(switching.shown(a), Some(true));
        assert!(switching.read_arrived(switching.read_started()));
        assert_eq!(switching.shown(a), None);
    }
    #[test]
    fn moving_a_switch_back_runs_both_and_shows_the_last() {
        let a = Protection::NetworkProtection;
        let mut switching = Switching::default();
        switching.moved(a, true);
        assert_eq!(switching.next_move(), Some((a, true)));
        switching.moved(a, false);
        assert_eq!(switching.shown(a), Some(false));
        switching.finished();
        assert_eq!(switching.next_move(), Some((a, false)));
    }
}
