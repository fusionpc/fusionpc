//! Security and Up to date in place: what the Overview offers in a dialog over the page, so the
//! common jobs need no trip to the Security or Updates pages. Security: make a restore point, turn
//! on each protection that is off and that FusionPC can switch on itself, update Defender's
//! definitions and start a quick scan. Up to date: update the programs WinGet has newer versions
//! of. Each step goes through the same core action as its page (allowlisted, audited).

use crate::protect::Protection;
use crate::security::{Findings, State};
use crate::updater::Update;

/// One job the dialog offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Errand {
    RestorePoint,
    /// Switch a protection to its safe side, by its name on the Security page.
    Protect {
        fix: Protection,
        name: &'static str,
    },
    DefenderDefinitions,
    QuickScan,
    Update(Update),
}

/// What the Security dialog offers, each with whether its box starts selected: a restore point
/// first, then each protection that is off and FusionPC can switch on (not memory integrity, which
/// goes through Windows Security), then Defender's definitions and a quick scan when Defender is
/// the antivirus in charge, each selected when it is due ([`DUE_DAYS`]). Empty without administrator rights, which all of it needs; the
/// Security page then offers to start FusionPC as administrator.
pub fn security(findings: &Findings, elevated: bool) -> Vec<(Errand, bool)> {
    if !elevated {
        return Vec::new();
    }
    let protect: Vec<(Errand, bool)> = findings
        .counted()
        .filter(|check| check.state == State::Off)
        .filter_map(|check| match check.fix {
            Some(Protection::MemoryIntegrity) | None => None,
            Some(fix) => Some((
                Errand::Protect {
                    fix,
                    name: check.name,
                },
                true,
            )),
        })
        .collect();
    let mut list = vec![(Errand::RestorePoint, !protect.is_empty())];
    list.extend(protect);
    if findings.in_charge().is_none() && !findings.defender.is_empty() {
        let status = findings.defender_status.as_ref();
        // A definitions age Windows does not give is unknown, not old; only scans can be never.
        let definitions = status
            .and_then(|s| s.definitions_age_days)
            .is_some_and(|days| days > DUE_DAYS);
        let scan = status.is_some_and(|s| due(s.quick_scan_age_days));
        list.push((Errand::DefenderDefinitions, definitions));
        list.push((Errand::QuickScan, scan));
    }
    list
}

/// Days after which Defender's definitions or quick scan are due: Defender calls its definitions
/// out of date after seven.
pub const DUE_DAYS: u64 = 7;

/// Whether a scan last done `age` days ago (`None`: never) is due again.
fn due(age: Option<u64>) -> bool {
    age.is_none_or(|days| days > DUE_DAYS)
}

/// What the Updates dialog offers: each program WinGet has a newer version of, selected.
pub fn updates(list: &[Update]) -> Vec<(Errand, bool)> {
    list.iter()
        .map(|update| (Errand::Update(update.clone()), true))
        .collect()
}

/// The line beside the errand's box.
pub fn line(errand: &Errand) -> String {
    match errand {
        Errand::RestorePoint => {
            "Make a restore point first, to go back to if something misbehaves".to_string()
        }
        Errand::Protect { fix, name } => match fix {
            Protection::RemoteDesktop => format!("Turn off {name}, so no other PC can connect"),
            Protection::UacDefault => format!("Put {name} back to Windows' default"),
            _ => format!("Turn on {name}"),
        },
        Errand::DefenderDefinitions => "Update Defender's virus definitions".to_string(),
        Errand::QuickScan => {
            "Start a quick Defender scan (it goes on in the background)".to_string()
        }
        Errand::Update(update) => format!(
            "Update {} from {} to {}",
            update.name, update.version, update.available
        ),
    }
}

/// What is said while it runs.
pub fn doing(errand: &Errand) -> String {
    match errand {
        Errand::RestorePoint => "Making a restore point\u{2026}".to_string(),
        Errand::Protect { fix, name } => match fix {
            Protection::RemoteDesktop => format!("Turning off {name}\u{2026}"),
            Protection::UacDefault => format!("Putting {name} back\u{2026}"),
            _ => format!("Turning on {name}\u{2026}"),
        },
        Errand::DefenderDefinitions => "Updating Defender's definitions\u{2026}".to_string(),
        Errand::QuickScan => "Starting a quick scan\u{2026}".to_string(),
        Errand::Update(update) => format!("Updating {}\u{2026}", update.name),
    }
}

/// Which way a protection's fix is switched to make it safe: Remote Desktop is safe off.
fn safe_side(fix: Protection) -> bool {
    fix != Protection::RemoteDesktop
}

/// Does one errand and says how it went, naming what it was about.
pub fn run(errand: &Errand) -> Result<String, String> {
    match errand {
        Errand::RestorePoint => crate::restorepoints::carry_out(crate::restorepoints::Work::Create),
        Errand::Protect { fix, name } => crate::security::switch(*fix, safe_side(*fix))
            .map(|said| format!("{name}: {said}"))
            .map_err(|why| format!("{name}: {why}")),
        Errand::DefenderDefinitions => crate::security::update_defender(),
        Errand::QuickScan => crate::security::start_scan(false)
            .map(|()| "A quick scan started; Windows Security says what it finds.".to_string())
            .map_err(|why| format!("The scan did not start: {why}")),
        Errand::Update(update) => crate::updater::upgrade(&update.id)
            .map(|()| format!("{} is up to date.", update.name))
            .map_err(|why| format!("{} could not be updated: {why}", update.name)),
    }
}

/// Said under the Security dialog's list.
pub const SECURITY_NOTE: &str = "Each protection can be switched back on the Security page.";

/// Said under the Updates dialog's list.
pub const UPDATES_NOTE: &str =
    "Updates cannot be put back. Each takes a minute or so; close the program first if it is open.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::Check;

    fn check(name: &'static str, state: State, fix: Option<Protection>) -> Check {
        Check {
            name,
            detail: String::new(),
            state,
            fix,
        }
    }

    fn findings() -> Findings {
        Findings {
            firewall: vec![check(
                "Firewall (public)",
                State::Off,
                Some(Protection::Firewall(4)),
            )],
            defender: vec![
                check(
                    "Real-time protection",
                    State::On,
                    Some(Protection::RealTime),
                ),
                check(
                    "Potentially unwanted apps",
                    State::Off,
                    Some(Protection::UnwantedApps),
                ),
            ],
            device: vec![
                check(
                    "Memory integrity",
                    State::Off,
                    Some(Protection::MemoryIntegrity),
                ),
                check("Secure Boot", State::Off, None),
            ],
            network_more: vec![check(
                "Remote Desktop",
                State::Off,
                Some(Protection::RemoteDesktop),
            )],
            ..Findings::default()
        }
    }

    #[test]
    fn security_offers_a_restore_point_then_each_protection_fusionpc_can_switch() {
        let offered = security(&findings(), true);
        let lines: Vec<(String, bool)> = offered.iter().map(|(e, on)| (line(e), *on)).collect();
        assert_eq!(
            lines,
            [
                (line(&Errand::RestorePoint), true),
                ("Turn on Firewall (public)".to_string(), true),
                ("Turn on Potentially unwanted apps".to_string(), true),
                (
                    "Turn off Remote Desktop, so no other PC can connect".to_string(),
                    true
                ),
                ("Update Defender's virus definitions".to_string(), false),
                (line(&Errand::QuickScan), false),
            ]
        );
        assert!(
            !lines
                .iter()
                .any(|(l, _)| l.contains("Memory integrity") || l.contains("Secure Boot")),
            "what goes through Windows is not offered"
        );
    }

    #[test]
    fn remote_desktop_is_made_safe_by_switching_it_off() {
        assert!(!safe_side(Protection::RemoteDesktop));
        assert!(safe_side(Protection::Firewall(4)));
        assert!(safe_side(Protection::RealTime));
    }

    #[test]
    fn without_administrator_rights_nothing_is_offered() {
        assert!(security(&findings(), false).is_empty());
    }

    #[test]
    fn with_everything_on_only_defender_jobs_are_offered_and_none_selected() {
        let mut all_on = findings();
        for check in all_on
            .firewall
            .iter_mut()
            .chain(&mut all_on.defender)
            .chain(&mut all_on.network_more)
        {
            check.state = State::On;
        }
        all_on.device.clear();
        let offered = security(&all_on, true);
        assert_eq!(
            offered,
            [
                (Errand::RestorePoint, false),
                (Errand::DefenderDefinitions, false),
                (Errand::QuickScan, false),
            ]
        );
    }

    #[test]
    fn an_old_or_missing_scan_and_old_definitions_start_selected() {
        let mut stale = findings();
        stale.defender_status = Some(crate::defender::Status {
            definitions_age_days: Some(9),
            quick_scan_age_days: None,
            ..crate::defender::Status::default()
        });
        let offered = security(&stale, true);
        assert!(offered.contains(&(Errand::DefenderDefinitions, true)));
        assert!(offered.contains(&(Errand::QuickScan, true)));

        let mut fresh = findings();
        fresh.defender_status = Some(crate::defender::Status {
            definitions_age_days: Some(0),
            quick_scan_age_days: Some(DUE_DAYS),
            ..crate::defender::Status::default()
        });
        let offered = security(&fresh, true);
        assert!(offered.contains(&(Errand::DefenderDefinitions, false)));
        assert!(offered.contains(&(Errand::QuickScan, false)));

        let mut unknown = findings();
        unknown.defender_status = Some(crate::defender::Status {
            definitions_age_days: None,
            quick_scan_age_days: Some(0),
            ..crate::defender::Status::default()
        });
        let offered = security(&unknown, true);
        assert!(
            offered.contains(&(Errand::DefenderDefinitions, false)),
            "an age Windows does not give is not out of date"
        );
    }

    #[test]
    fn another_antivirus_in_charge_leaves_defender_out() {
        let mut other = findings();
        other.defender[0].state = State::Off;
        other.antivirus = vec![crate::antivirus::Antivirus {
            name: "Other".into(),
            on: true,
            up_to_date: true,
            open: String::new(),
        }];
        let offered = security(&other, true);
        assert!(
            !offered.iter().any(|(e, _)| matches!(
                e,
                Errand::DefenderDefinitions | Errand::QuickScan
            ) || matches!(e, Errand::Protect { name, .. } if name.contains("unwanted"))),
            "{offered:?}"
        );
    }

    #[test]
    fn updates_are_offered_selected_with_their_versions() {
        let update = Update {
            name: "Git".into(),
            id: "Git.Git".into(),
            version: "2.40".into(),
            available: "2.41".into(),
            source: "winget".into(),
        };
        let offered = updates(std::slice::from_ref(&update));
        assert_eq!(offered, [(Errand::Update(update.clone()), true)]);
        assert_eq!(line(&offered[0].0), "Update Git from 2.40 to 2.41");
        assert_eq!(doing(&offered[0].0), "Updating Git\u{2026}");
    }
}
