//! The end of the Overview's Recommended list, after what costs points: what needs the person but costs
//! the health score nothing, each leading to the page that deals with it. Neutral words, no
//! alarms.

/// What the Overview knows, from the readings the other pages already made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Readings {
    /// Whether automatic care is set up; `None` while Task Scheduler has not answered.
    pub automatic_care: Option<bool>,
    /// Days since the last real clean; `None` when there has never been one.
    pub days_since_clean: Option<i64>,
    /// The earlier Windows is kept on this PC (`Windows.old`) after an upgrade.
    pub previous_windows: bool,
}

/// One line: the menu glyph, the page's name, what to look at, and the page's tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub glyph: &'static str,
    pub title: &'static str,
    pub detail: String,
    pub page: &'static str,
}

/// The lines, most useful first.
pub fn looks(r: &Readings) -> Vec<Look> {
    let mut list = Vec::new();
    if r.automatic_care == Some(false) {
        let detail = match r.days_since_clean {
            Some(days) if days > 30 => format!("Off, and the last clean was {days} days ago"),
            None => "Off, and FusionPC has not cleaned yet".to_string(),
            Some(_) => "Off. FusionPC cleans only when you ask".to_string(),
        };
        list.push(Look {
            glyph: "\u{E787}",
            title: "Automatic care",
            detail,
            page: "schedule",
        });
    }
    if r.previous_windows {
        list.push(Look {
            glyph: "\u{E74D}",
            title: "Previous Windows installation",
            detail: "Kept so you can go back to the earlier Windows. Once this one works well, Junk files can remove it and free its space".to_string(),
            page: "cleanup",
        });
    }
    list
}

/// The line for the newer versions of apps WinGet names; `None` when there are none.
pub fn app_updates(list: &[crate::updater::Update]) -> Option<Look> {
    (!list.is_empty()).then(|| Look {
        glyph: "\u{E896}",
        title: "Update apps",
        detail: crate::recommend::newer_versions(list),
        page: "updates",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_care_set_up_or_not_known_needs_no_line() {
        let on = Readings {
            automatic_care: Some(true),
            days_since_clean: Some(3),
            previous_windows: false,
        };
        assert!(looks(&on).is_empty());
        assert!(looks(&Readings::default()).is_empty());
    }

    #[test]
    fn newer_apps_are_named_and_the_rest_counted() {
        let update = |name: &str| crate::updater::Update {
            name: name.into(),
            id: name.into(),
            version: "1".into(),
            available: "2".into(),
            source: "winget".into(),
        };
        assert_eq!(app_updates(&[]), None);
        let look = app_updates(&["A", "B", "C", "D", "E"].map(update)).unwrap();
        assert_eq!(look.page, "updates");
        assert_eq!(
            look.detail,
            "A 1 \u{2192} 2 \u{b7} B 1 \u{2192} 2 \u{b7} C 1 \u{2192} 2 \u{b7} and 2 more"
        );
    }

    #[test]
    fn automatic_care_being_off_is_said_calmly() {
        let off = |days_since_clean| {
            looks(&Readings {
                automatic_care: Some(false),
                days_since_clean,
                previous_windows: false,
            })[0]
                .detail
                .clone()
        };
        assert_eq!(off(None), "Off, and FusionPC has not cleaned yet");
        assert_eq!(off(Some(45)), "Off, and the last clean was 45 days ago");
        assert_eq!(off(Some(3)), "Off. FusionPC cleans only when you ask");
    }

    #[test]
    fn a_kept_earlier_windows_leads_to_junk_files() {
        let kept = looks(&Readings {
            previous_windows: true,
            ..Readings::default()
        });
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].title, "Previous Windows installation");
        assert_eq!(kept[0].page, "cleanup");
        assert!(kept[0].detail.contains("go back"));
    }
}
