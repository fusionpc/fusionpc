//! Plain-language text shared by every front end: sizes, and reasons for skips, refusals and
//! failures. Wording is neutral; a front end that wants flag hints (the CLI) wraps these.

use crate::clean::Refusal;
use crate::commands::CommandRefusal;
use crate::delete::FailureKind;
use crate::scan::SkipReason;

pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A length of time rounded for people: what to say, before it is put into words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    UnderAMinute,
    Minutes(u64),
    Hours(u64),
}

pub fn span(time: std::time::Duration) -> Span {
    let minutes = time.as_secs().div_ceil(60);
    match minutes {
        0..=1 => Span::UnderAMinute,
        2..=89 => Span::Minutes(minutes),
        _ => Span::Hours((minutes + 30) / 60),
    }
}

/// A rough length of time in English words: "under a minute", "about 40 minutes", "about 3
/// hours". Front ends that translate use [`span`] and word it themselves.
pub fn duration(time: std::time::Duration) -> String {
    match span(time) {
        Span::UnderAMinute => "under a minute".to_string(),
        Span::Minutes(m) => format!("about {m} minutes"),
        Span::Hours(1) => "about 1 hour".to_string(),
        Span::Hours(h) => format!("about {h} hours"),
    }
}

pub fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// Short label for a scan skip, identical for every skip of the same kind so they can be counted.
pub fn skip_kind(reason: &SkipReason) -> String {
    match reason {
        SkipReason::LinkInPath(_) => "link in path".to_string(),
        SkipReason::Protected => "protected path".to_string(),
        SkipReason::UserExcluded => "excluded by you".to_string(),
        SkipReason::TooRecent => "modified too recently".to_string(),
        SkipReason::CloudPlaceholder => "cloud-only file".to_string(),
        SkipReason::PermissionDenied => "access denied (may need administrator)".to_string(),
        SkipReason::BadPattern(_) => "cannot use pattern".to_string(),
        SkipReason::Io(_) => "I/O error".to_string(),
    }
}

pub fn skip_detail(reason: &SkipReason) -> String {
    match reason {
        SkipReason::LinkInPath(link) => format!("link in path ({})", link.display()),
        SkipReason::BadPattern(why) => format!("cannot use pattern: {why}"),
        SkipReason::Io(why) => format!("I/O error: {why}"),
        other => skip_kind(other),
    }
}

/// Why the cleaner held an item back, in words a person can act on.
pub fn refusal_text(refusal: &Refusal) -> String {
    match refusal {
        Refusal::NotInCatalog => "rule is not in the catalog".to_string(),
        Refusal::NotCoveredByRule => "path is not covered by the rule".to_string(),
        Refusal::ExcludedByRule => "excluded by the rule".to_string(),
        Refusal::Protected => "protected path".to_string(),
        Refusal::UserExcluded => "excluded by you".to_string(),
        Refusal::LinkInPath(_) => "a link (junction or symlink) is in the path".to_string(),
        Refusal::CloudPlaceholder => "cloud-only file".to_string(),
        Refusal::ProcessRunning(name) => format!("{name} is running; close it and run again"),
        Refusal::ProcessCheckFailed(_) => "could not tell which programs are running".to_string(),
        Refusal::NeedsServiceStop(services) => {
            format!(
                "needs services stopped ({}), which this front end cannot do",
                services.join(", ")
            )
        }
        Refusal::ServiceStopFailed { service, .. } => {
            format!("cannot control the {service} service")
        }
        Refusal::HighRiskNotConfirmed => "high risk; needs your explicit confirmation".to_string(),
        Refusal::CannotResolve => "Windows would not say where it really is".to_string(),
        Refusal::OtherAccount => {
            "your own files, but FusionPC runs as another account; start it normally".to_string()
        }
        Refusal::TooRecent => "used too recently".to_string(),
        Refusal::RecycleUnavailable => "cannot send items to the Recycle Bin here".to_string(),
        Refusal::BadPattern(_) => "the rule's pattern could not be used".to_string(),
    }
}

pub fn failure_text(kind: &FailureKind) -> String {
    match kind {
        FailureKind::InUse => "in use by another program".to_string(),
        FailureKind::PermissionDenied => "access denied (may need administrator)".to_string(),
        FailureKind::CloudPlaceholder => "cloud-only file".to_string(),
        FailureKind::Panicked(why) => format!("internal error: {why}"),
        FailureKind::Other(why) => why.clone(),
    }
}

pub fn command_refusal_text(refusal: &CommandRefusal) -> String {
    match refusal {
        CommandRefusal::NotInCatalog => "rule is not in the catalog".to_string(),
        CommandRefusal::NoCommandTarget => "rule has no command".to_string(),
        CommandRefusal::Rule(inner) => refusal_text(inner),
        CommandRefusal::ProgramNotAllowed(name) => {
            format!("program {name:?} is not on the allowlist")
        }
        CommandRefusal::ArgumentsNotAllowed { program, .. } => {
            format!("arguments for {program} are not allowed")
        }
        CommandRefusal::ProgramMissing(path) => format!("{} is missing", path.display()),
        CommandRefusal::NoSystemRoot => "%SystemRoot% is not set".to_string(),
        CommandRefusal::NeedsElevation => "needs administrator rights".to_string(),
    }
}

/// Counts identical `(rule, label)` pairs, keeping first-seen order.
pub fn group_counts<'a>(
    pairs: impl IntoIterator<Item = (&'a str, String)>,
) -> Vec<(String, String, usize)> {
    let mut groups: Vec<(String, String, usize)> = Vec::new();
    for (rule, label) in pairs {
        match groups.iter_mut().find(|(r, l, _)| r == rule && *l == label) {
            Some(group) => group.2 += 1,
            None => groups.push((rule.to_string(), label, 1)),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_human_readable() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1023), "1023 B");
        assert_eq!(human(1024), "1.0 KB");
        assert_eq!(human(1536), "1.5 KB");
        assert_eq!(human(5 * 1024 * 1024 * 1024), "5.0 GB");
        assert_eq!(human(u64::MAX).split(' ').nth(1), Some("TB"));
    }

    #[test]
    fn plural_picks_the_right_form() {
        assert_eq!(plural(1, "item", "items"), "1 item");
        assert_eq!(plural(0, "item", "items"), "0 items");
        assert_eq!(plural(2, "item", "items"), "2 items");
    }

    #[test]
    fn identical_reasons_are_counted_in_first_seen_order() {
        let groups = group_counts([
            ("a", "x".to_string()),
            ("b", "y".to_string()),
            ("a", "x".to_string()),
            ("a", "z".to_string()),
        ]);
        assert_eq!(
            groups,
            [
                ("a".to_string(), "x".to_string(), 2),
                ("b".to_string(), "y".to_string(), 1),
                ("a".to_string(), "z".to_string(), 1),
            ]
        );
    }

    #[test]
    fn refusals_name_what_the_user_can_do() {
        assert!(refusal_text(&Refusal::ProcessRunning("Chrome.exe".into())).contains("close it"));
        assert!(refusal_text(&Refusal::HighRiskNotConfirmed).contains("confirmation"));
        assert!(
            refusal_text(&Refusal::NeedsServiceStop(vec![
                "wuauserv".into(),
                "bits".into()
            ]))
            .contains("wuauserv, bits")
        );
        assert!(refusal_text(&Refusal::UserExcluded).contains("excluded by you"));
    }

    #[test]
    fn durations_are_rounded_into_words() {
        use std::time::Duration;
        assert_eq!(duration(Duration::ZERO), "under a minute");
        assert_eq!(duration(Duration::from_secs(50)), "under a minute");
        assert_eq!(duration(Duration::from_secs(40 * 60)), "about 40 minutes");
        assert_eq!(duration(Duration::from_secs(95 * 60)), "about 2 hours");
        assert_eq!(duration(Duration::from_secs(91 * 60)), "about 2 hours");
        assert_eq!(duration(Duration::from_secs(60 * 60)), "about 60 minutes");
        assert_eq!(duration(Duration::from_secs(5 * 3600)), "about 5 hours");
    }
}
