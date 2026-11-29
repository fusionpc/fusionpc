//! What the menu holds and in what order: the Overview on top (its Health check card included), then three
//! groups that open like folders (Clean up, Speed, Protect), Install programs on its own, and the
//! pages about FusionPC itself at the bottom. Kept as data so every page has exactly one place.

/// One page: its tag (what the app calls it), its name in the menu, and its glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub tag: &'static str,
    pub label: &'static str,
    pub glyph: &'static str,
}

const fn page(tag: &'static str, label: &'static str, glyph: &'static str) -> Page {
    Page { tag, label, glyph }
}

/// A group in the menu: its own tag (never a page), name, glyph and pages.
pub struct Group {
    pub tag: &'static str,
    pub label: &'static str,
    pub glyph: &'static str,
    pub pages: &'static [Page],
}

pub const TOP: [Page; 1] = [page("home", "Overview", "\u{E80F}")];

pub const GROUPS: [Group; 3] = [
    Group {
        tag: "group-clean",
        label: "Clean up",
        glyph: "\u{E74D}",
        pages: &[
            page("cleanup", "Junk files", "\u{E74D}"),
            page("space", "Space", "\u{EDA2}"),
            page("duplicates", "Duplicates", "\u{E8C8}"),
            page("privacy", "Traces", "\u{E7B3}"),
            page("registry", "Registry", "\u{E8F1}"),
            page("files", "Remove for good", "\u{E8E5}"),
        ],
    },
    Group {
        tag: "group-speed",
        label: "Speed",
        glyph: "\u{EC4A}",
        pages: &[
            page("startup", "Startup", "\u{E7E8}"),
            page("optimizations", "Optimizations", "\u{E9E9}"),
            page("taskbar", "Taskbar and Start", "\u{E7C4}"),
            page("contextmenu", "Right-click menu", "\u{E712}"),
            page("power", "Power plan", "\u{E945}"),
            page("disk", "Disk", "\u{E950}"),
        ],
    },
    Group {
        tag: "group-protect",
        label: "Protect and repair",
        glyph: "\u{E72E}",
        pages: &[
            page("security", "Security", "\u{E72E}"),
            page("extensions", "Browser extensions", "\u{EA86}"),
            page("drivers", "Drivers", "\u{E964}"),
            page("restore", "Restore points", "\u{E777}"),
            page("repair", "Repair", "\u{E90F}"),
        ],
    },
];

/// Pages of their own after the groups: Applications holds installing, updating and uninstalling, which is
/// none of cleaning, speed or protection alone.
pub const AFTER_GROUPS: [Page; 1] = [page("apps", "Applications", "\u{E71D}")];

pub const FOOTER: [Page; 6] = [
    page("schedule", "Automatic care", "\u{E787}"),
    page("history", "Activity", "\u{E81C}"),
    page("exclusions", "Exclusions", "\u{E8F8}"),
    page("rules", "Custom rules", "\u{E71C}"),
    page("help", "Help", "\u{E897}"),
    page("about", "About", "\u{E946}"),
];

/// Every page, in menu order.
pub fn pages() -> Vec<Page> {
    TOP.iter()
        .chain(GROUPS.iter().flat_map(|g| g.pages.iter()))
        .chain(AFTER_GROUPS.iter())
        .chain(FOOTER.iter())
        .copied()
        .collect()
}

/// Whether `tag` is a page in the menu (anything else shows the Overview).
pub fn is_page(tag: &str) -> bool {
    pages().iter().any(|p| p.tag == tag)
}

/// A page's name in the menu.
pub fn label_of(tag: &str) -> Option<&'static str> {
    pages().into_iter().find(|p| p.tag == tag).map(|p| p.label)
}

/// The menu item that shows as chosen for the page that is open: the page itself, or the
/// Overview for anything unknown.
pub fn chosen(open: &str) -> &str {
    match open {
        // The app pages became the tabs of Apps; a page remembered from before opens there.
        "winapps" | "programs" | "updates" | "install" | "features" => "apps",
        page if is_page(page) => page,
        _ => "home",
    }
}

/// The Applications tab an old page name stands for (Installed, Updates, Catalog, Windows
/// features), so a link to it opens that tab.
pub fn apps_tab(open: &str) -> Option<usize> {
    match open {
        "winapps" | "programs" => Some(crate::apps::INSTALLED),
        "updates" => Some(crate::apps::UPDATES),
        "install" => Some(crate::apps::CATALOG),
        "features" => Some(crate::apps::FEATURES),
        _ => None,
    }
}

/// The line at the top of the footer while FusionPC is not an administrator. Not a page: pressing
/// it starts FusionPC again as administrator.
pub const ADMIN: Page = page("run-as-admin", "Run as administrator", "\u{EA18}");

/// [`chosen`] as the menu's own tag, which lives for the whole program.
pub fn chosen_static(open: &str) -> &'static str {
    let chosen = chosen(open);
    pages()
        .into_iter()
        .find(|p| p.tag == chosen)
        .map_or("home", |p| p.tag)
}

/// The pages for checking the controls, after the footer, with `FUSIONPC_GALLERY=1`.
pub const DEV: [Page; 2] = [
    page("foundations", "Foundations", "\u{E8D2}"),
    page("gallery", "Gallery", "\u{E8A9}"),
];

/// Whether a group holds the page that is open, so it starts opened.
pub fn holds(group: &Group, open: &str) -> bool {
    group.pages.iter().any(|p| p.tag == open)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_has_exactly_one_place() {
        let all = pages();
        for page in &all {
            assert_eq!(
                all.iter().filter(|p| p.tag == page.tag).count(),
                1,
                "{}",
                page.tag
            );
            assert!(!page.tag.starts_with("group-"));
        }
        assert_eq!(all.len(), 25);
        assert_eq!(label_of("files"), Some("Remove for good"));
    }

    #[test]
    fn unknown_pages_show_the_overview_and_groups_open_for_their_page() {
        assert_eq!(chosen("disk"), "disk");
        assert_eq!(chosen("nowhere"), "home");
        assert_eq!(chosen("group-speed"), "home");
        assert!(holds(&GROUPS[1], "disk"));
        assert!(!holds(&GROUPS[0], "disk"));
        // The app pages are tabs of Apps, which has its own place after the groups.
        assert!(GROUPS.iter().all(|g| !holds(g, "apps")));
        for old in ["programs", "winapps", "updates", "install"] {
            assert_eq!(chosen(old), "apps");
        }
    }

    #[test]
    fn an_old_app_page_opens_its_tab_of_applications() {
        for (old, tab) in [
            ("programs", 3),
            ("updates", 2),
            ("install", 0),
            ("features", 1),
        ] {
            assert_eq!(chosen(old), "apps", "{old}");
            assert_eq!(apps_tab(old), Some(tab), "{old}");
        }
        assert_eq!(apps_tab("space"), None);
    }
}
