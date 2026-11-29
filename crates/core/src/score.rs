//! The health score on the Overview: 100 minus points for each thing that needs attention. Every
//! part is listed with its points, so the number can be explained line by line, and every part
//! belongs to one of five fixed categories, the five pieces of the score ring.

use crate::describe::human;
use crate::health::Severity;

/// What each part is measured from. `None` means that part is not known yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Inputs {
    /// Memory in use, 0 to 1.
    pub memory_used: f32,
    /// System drive in use, 0 to 1.
    pub disk_used: f32,
    /// Startup apps that are on and that Windows says slow the start. Known once its log is read.
    pub slow_startup: Option<usize>,
    /// Bytes the last Cleanup analysis found. Known once the person has pressed Analyze.
    pub cleanable: Option<u64>,
    /// Security protections that are off, from the Security page. Known once they could be read.
    pub protections_off: Option<usize>,
    /// "Privacy first" settings still sharing data, from the Optimizations page.
    pub privacy_left_on: usize,
    /// Browser extensions switched on that can read every site. Known once the browsers' files
    /// were read.
    pub broad_extensions: Option<usize>,
    /// The Health check's findings in the Up to date category (Windows support and updates,
    /// drivers, disk health, restore points), as their place in its report, title and urgency.
    /// Known once it has run.
    pub up_to_date: Option<Vec<(usize, String, Severity)>>,
    /// Whether "Stop automatic updates" is on, from the Optimizations page.
    pub updates_stopped: Option<bool>,
}

/// The five pieces of the score ring. They never change, so a new check only needs a category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Speed,
    Space,
    Security,
    Privacy,
    UpToDate,
}

impl Category {
    /// In the order the ring draws them, clockwise from the top.
    pub const ALL: [Category; 5] = [
        Category::Speed,
        Category::Space,
        Category::Security,
        Category::Privacy,
        Category::UpToDate,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Speed => "Speed",
            Category::Space => "Space",
            Category::Security => "Security",
            Category::Privacy => "Privacy",
            Category::UpToDate => "Up to date",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Good,
    Attention,
    /// Not measured yet, so it neither helps nor hurts the score.
    Unknown,
}

/// What a part is measured from, so the Overview can say why it matters and where it is fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Memory,
    Disk,
    Startup,
    Junk,
    Protections,
    Sharing,
    Extensions,
    UpdatesStopped,
    /// The Health check finding at this place in its report.
    Finding(usize),
}

/// One check inside a category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub category: Category,
    pub source: Source,
    pub label: String,
    /// 0 or negative: what this part takes off 100.
    pub points: i32,
    pub status: Status,
}

fn part(category: Category, source: Source, label: String, points: i32) -> Part {
    let status = if points < 0 {
        Status::Attention
    } else {
        Status::Good
    };
    Part {
        category,
        source,
        label,
        points,
        status,
    }
}

fn unknown(category: Category, source: Source, label: &str) -> Part {
    Part {
        category,
        source,
        label: label.to_string(),
        points: 0,
        status: Status::Unknown,
    }
}

const GIB: u64 = 1024 * 1024 * 1024;

/// Every part of the score, in the order they are shown.
pub fn parts(inputs: &Inputs) -> Vec<Part> {
    let memory = (inputs.memory_used * 100.0).round() as u32;
    let memory_points = match inputs.memory_used {
        m if m >= 0.90 => -15,
        m if m >= 0.80 => -8,
        _ => 0,
    };
    let disk = (inputs.disk_used * 100.0).round() as u32;
    let (disk_label, disk_points) = match inputs.disk_used {
        d if d >= 0.90 => (format!("Disk {disk}% full"), -20),
        d if d >= 0.80 => (format!("Disk {disk}% full"), -10),
        _ => (format!("Disk {disk}% used"), 0),
    };
    let startup = match inputs.slow_startup {
        None => unknown(
            Category::Speed,
            Source::Startup,
            "Startup times need administrator",
        ),
        Some(0) => part(
            Category::Speed,
            Source::Startup,
            "No slow startup apps".to_string(),
            0,
        ),
        Some(1) => part(
            Category::Speed,
            Source::Startup,
            "1 startup app slows the start".to_string(),
            -3,
        ),
        Some(n) => part(
            Category::Speed,
            Source::Startup,
            format!("{n} startup apps slow the start"),
            -(3 * i32::try_from(n).unwrap_or(5)).min(15),
        ),
    };
    let cleanup = match inputs.cleanable {
        None => unknown(Category::Space, Source::Junk, "Cleanup not analyzed yet"),
        Some(bytes) if bytes >= 10 * GIB => part(
            Category::Space,
            Source::Junk,
            format!("{} could be cleaned up", human(bytes)),
            -10,
        ),
        Some(bytes) if bytes >= 2 * GIB => part(
            Category::Space,
            Source::Junk,
            format!("{} could be cleaned up", human(bytes)),
            -5,
        ),
        Some(bytes) => part(
            Category::Space,
            Source::Junk,
            format!("{} could be cleaned up", human(bytes)),
            0,
        ),
    };
    let security = match inputs.protections_off {
        None => unknown(
            Category::Security,
            Source::Protections,
            "Security could not be read",
        ),
        Some(0) => part(
            Category::Security,
            Source::Protections,
            "Every protection checked is on".to_string(),
            0,
        ),
        Some(1) => part(
            Category::Security,
            Source::Protections,
            "1 protection is off".to_string(),
            -3,
        ),
        Some(n) => part(
            Category::Security,
            Source::Protections,
            format!("{n} protections are off"),
            -(3 * i32::try_from(n).unwrap_or(5)).min(15),
        ),
    };
    let mut list = vec![
        part(
            Category::Speed,
            Source::Memory,
            format!("Memory {memory}% in use"),
            memory_points,
        ),
        part(Category::Space, Source::Disk, disk_label, disk_points),
        startup,
        cleanup,
        security,
    ];
    list.extend(privacy(inputs.privacy_left_on, inputs.broad_extensions));
    list.extend(up_to_date(inputs.up_to_date.as_deref()));
    // Security fixes stop coming on their own: worth more than one finding to do soon.
    if inputs.updates_stopped == Some(true) {
        list.push(part(
            Category::UpToDate,
            Source::UpdatesStopped,
            "Automatic updates are stopped".to_string(),
            -10,
        ));
    }
    list
}

/// Privacy: a point for each "Privacy first" setting still sharing data (up to 8). Extensions
/// that read every site only count from the third, a point each (up to 4): a password manager or
/// an ad blocker needs that access, so one or two are normal.
fn privacy(left_on: usize, broad: Option<usize>) -> Vec<Part> {
    let points = |n: usize, cap: i32| -(i32::try_from(n).unwrap_or(cap).min(cap));
    let settings = match left_on {
        0 => part(
            Category::Privacy,
            Source::Sharing,
            "Windows shares only what it needs".to_string(),
            0,
        ),
        1 => part(
            Category::Privacy,
            Source::Sharing,
            "1 sharing setting is on".to_string(),
            -1,
        ),
        n => part(
            Category::Privacy,
            Source::Sharing,
            format!("{n} sharing settings are on"),
            points(n, 8),
        ),
    };
    let extensions = match broad {
        None => unknown(
            Category::Privacy,
            Source::Extensions,
            "Extensions not read yet",
        ),
        Some(0) => part(
            Category::Privacy,
            Source::Extensions,
            "No extension reads every site".to_string(),
            0,
        ),
        Some(1) => part(
            Category::Privacy,
            Source::Extensions,
            "1 extension reads every site".to_string(),
            0,
        ),
        Some(n) => part(
            Category::Privacy,
            Source::Extensions,
            format!("{n} extensions read every site"),
            points(n.saturating_sub(2), 4),
        ),
    };
    vec![settings, extensions]
}

/// Up to date: 5 points for each finding to do soon, 2 for each worth doing when convenient.
/// Findings that are only good to know cost nothing.
fn up_to_date(findings: Option<&[(usize, String, Severity)]>) -> Vec<Part> {
    let Some(findings) = findings else {
        return vec![unknown(
            Category::UpToDate,
            Source::Finding(0),
            "Health check not run yet",
        )];
    };
    let counted: Vec<Part> = findings
        .iter()
        .filter_map(|(index, title, severity)| {
            let points = match severity {
                Severity::Warning => -5,
                Severity::Notice => -2,
                Severity::Info => return None,
            };
            Some(part(
                Category::UpToDate,
                Source::Finding(*index),
                title.clone(),
                points,
            ))
        })
        .collect();
    if counted.is_empty() {
        vec![part(
            Category::UpToDate,
            Source::Finding(0),
            "Windows, drivers and disks are up to date".to_string(),
            0,
        )]
    } else {
        counted
    }
}

/// 0 to 100.
pub fn score(parts: &[Part]) -> u32 {
    let total: i32 = 100 + parts.iter().map(|part| part.points).sum::<i32>();
    total.clamp(0, 100) as u32
}

/// One piece of the ring: what its checks take off together, and its checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryScore {
    pub category: Category,
    pub points: i32,
    /// Unknown when none of its checks has been measured, or it has no checks yet.
    pub status: Status,
    pub parts: Vec<Part>,
}

/// An area losing this many points or more needs action now: a disk 80% full, memory 90% used,
/// updates stopped, a protection off, or several smaller findings together.
pub const NEEDS_ACTION: i32 = 10;

impl CategoryScore {
    /// A headline and a line saying what takes this area's points off, each finding with its
    /// points, for the text beside the ring while the pointer is on its piece.
    pub fn explained(&self) -> (String, String) {
        let name = self.category.label();
        match self.status {
            Status::Unknown => (
                format!("{name} is still being checked"),
                "Its piece stays grey until FusionPC has read it.".to_string(),
            ),
            Status::Good => (
                format!("{name}: nothing takes points off"),
                self.parts
                    .iter()
                    .filter(|part| part.status == Status::Good)
                    .map(|part| part.label.clone())
                    .collect::<Vec<_>>()
                    .join(". ")
                    + ".",
            ),
            Status::Attention => {
                let lost = -self.points;
                let found: Vec<String> = self
                    .parts
                    .iter()
                    .filter(|part| part.points < 0)
                    .map(|part| format!("{} (\u{2212}{})", part.label, -part.points))
                    .collect();
                (
                    match lost {
                        1 => format!("{name} loses 1 point"),
                        n => format!("{name} loses {n} points"),
                    },
                    format!("{}. Click the piece to see it.", found.join(", ")),
                )
            }
        }
    }

    /// The page where this area's points can be won back, which its piece of the ring opens.
    /// Privacy is the "Privacy first" settings (Optimizations), or Browser extensions when only
    /// extensions cost points; the score never counts Traces.
    pub fn page(&self) -> &'static str {
        match self.category {
            Category::Speed => "startup",
            Category::Space => "cleanup",
            Category::Security => "security",
            Category::UpToDate => "updates",
            Category::Privacy => {
                let costs = |extension: bool| {
                    self.parts.iter().any(|part| {
                        part.points < 0 && (part.source == Source::Extensions) == extension
                    })
                };
                if costs(true) && !costs(false) {
                    "extensions"
                } else {
                    "optimizations"
                }
            }
        }
    }

    /// Shown in red on the ring rather than orange.
    pub fn needs_action(&self) -> bool {
        self.status == Status::Attention && -self.points >= NEEDS_ACTION
    }
}

/// The five categories in ring order, each with its checks.
pub fn categories(parts: &[Part]) -> Vec<CategoryScore> {
    Category::ALL
        .iter()
        .map(|&category| {
            let inside: Vec<Part> = parts
                .iter()
                .filter(|part| part.category == category)
                .cloned()
                .collect();
            let points = inside.iter().map(|part| part.points).sum();
            let status = if inside.iter().all(|part| part.status == Status::Unknown) {
                Status::Unknown
            } else if points < 0 {
                Status::Attention
            } else {
                Status::Good
            };
            CategoryScore {
                category,
                points,
                status,
                parts: inside,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calm() -> Inputs {
        Inputs {
            memory_used: 0.50,
            disk_used: 0.40,
            slow_startup: Some(0),
            cleanable: Some(GIB),
            protections_off: Some(0),
            privacy_left_on: 0,
            broad_extensions: Some(0),
            up_to_date: Some(Vec::new()),
            updates_stopped: None,
        }
    }

    #[test]
    fn a_piece_opens_the_page_that_can_win_its_points_back() {
        let mut inputs = calm();
        let page = |inputs: &Inputs, index: usize| categories(&parts(inputs))[index].page();
        assert_eq!(page(&inputs, 0), "startup");
        assert_eq!(page(&inputs, 1), "cleanup");
        assert_eq!(page(&inputs, 2), "security");
        assert_eq!(page(&inputs, 4), "updates");
        // Privacy is the sharing settings, or the extensions when only they cost points; never
        // Traces, which the score does not count.
        assert_eq!(page(&inputs, 3), "optimizations");
        inputs.broad_extensions = Some(5);
        assert_eq!(page(&inputs, 3), "extensions");
        inputs.privacy_left_on = 2;
        assert_eq!(page(&inputs, 3), "optimizations");
    }

    #[test]
    fn an_area_says_what_takes_its_points_off() {
        let mut inputs = calm();
        inputs.slow_startup = Some(1);
        inputs.up_to_date = None;
        let five = categories(&parts(&inputs));
        assert_eq!(
            five[0].explained(),
            (
                "Speed loses 3 points".to_string(),
                "1 startup app slows the start (\u{2212}3). Click the piece to see it.".to_string()
            )
        );
        assert_eq!(
            five[1].explained().0,
            "Space: nothing takes points off".to_string()
        );
        assert_eq!(
            five[4].explained().0,
            "Up to date is still being checked".to_string()
        );
    }

    fn points(inputs: &Inputs) -> Vec<i32> {
        parts(inputs).iter().map(|p| p.points).collect()
    }

    #[test]
    fn a_calm_pc_scores_100_and_every_part_is_good() {
        let list = parts(&calm());
        assert_eq!(score(&list), 100);
        assert!(list.iter().all(|p| p.status == Status::Good));
        assert_eq!(list[0].label, "Memory 50% in use");
        assert_eq!(list[1].label, "Disk 40% used");
    }

    #[test]
    fn memory_and_disk_take_off_more_the_fuller_they_are() {
        let at = |memory_used, disk_used| {
            points(&Inputs {
                memory_used,
                disk_used,
                ..calm()
            })
        };
        assert_eq!(at(0.79, 0.79)[..2], [0, 0]);
        assert_eq!(at(0.80, 0.80)[..2], [-8, -10]);
        assert_eq!(at(0.90, 0.90)[..2], [-15, -20]);
    }

    #[test]
    fn slow_startup_apps_cost_three_points_each_up_to_fifteen() {
        let slow = |n| {
            points(&Inputs {
                slow_startup: Some(n),
                ..calm()
            })[2]
        };
        assert_eq!(
            [slow(0), slow(1), slow(2), slow(5), slow(9)],
            [0, -3, -6, -15, -15]
        );
    }

    #[test]
    fn a_lot_to_clean_costs_points_only_once_it_is_known() {
        let cleanable = |bytes| {
            points(&Inputs {
                cleanable: bytes,
                ..calm()
            })[3]
        };
        assert_eq!(cleanable(None), 0);
        assert_eq!(cleanable(Some(GIB)), 0);
        assert_eq!(cleanable(Some(2 * GIB)), -5);
        assert_eq!(cleanable(Some(10 * GIB)), -10);
    }

    #[test]
    fn what_is_not_known_yet_neither_helps_nor_hurts() {
        let list = parts(&Inputs {
            slow_startup: None,
            cleanable: None,
            protections_off: None,
            ..calm()
        });
        assert_eq!(score(&list), 100);
        assert_eq!(list[2].status, Status::Unknown);
        assert_eq!(list[3].status, Status::Unknown);
        assert_eq!(list[4].status, Status::Unknown);
    }

    #[test]
    fn each_protection_that_is_off_costs_three_points_up_to_fifteen() {
        let off = |n| {
            parts(&Inputs {
                protections_off: Some(n),
                ..calm()
            })[4]
                .points
        };
        assert_eq!(
            [off(0), off(1), off(3), off(5), off(9)],
            [0, -3, -9, -15, -15]
        );
        let three = parts(&Inputs {
            protections_off: Some(3),
            ..calm()
        });
        assert_eq!(three[4].label, "3 protections are off");
        assert_eq!(three[4].status, Status::Attention);
        assert_eq!(score(&three), 91);
    }

    #[test]
    fn stopped_updates_cost_ten_points_in_up_to_date() {
        let list = parts(&Inputs {
            updates_stopped: Some(true),
            ..calm()
        });
        let stopped = list.last().expect("a part");
        assert_eq!(stopped.category, Category::UpToDate);
        assert_eq!(stopped.label, "Automatic updates are stopped");
        assert_eq!(score(&list), 90);
        assert_eq!(score(&parts(&calm())), 100);
    }

    #[test]
    fn the_score_adds_up_and_never_leaves_0_to_100() {
        let bad = Inputs {
            memory_used: 0.95,
            disk_used: 0.95,
            slow_startup: Some(9),
            cleanable: Some(50 * GIB),
            protections_off: Some(9),
            privacy_left_on: 15,
            broad_extensions: Some(20),
            up_to_date: Some(vec![(0, "Old driver".into(), Severity::Warning)]),
            updates_stopped: None,
        };
        // 100 - 15 - 20 - 15 - 10 - 15 - 8 - 4 - 5
        assert_eq!(score(&parts(&bad)), 8);
        let worse = vec![Part {
            category: Category::Speed,
            source: Source::Memory,
            label: String::new(),
            points: -500,
            status: Status::Attention,
        }];
        assert_eq!(score(&worse), 0);
        assert_eq!(score(&[]), 100);
    }

    #[test]
    fn every_check_lands_in_its_category_and_the_points_add_up() {
        let list = parts(&Inputs {
            memory_used: 0.85,
            disk_used: 0.85,
            slow_startup: Some(2),
            cleanable: Some(3 * GIB),
            protections_off: Some(1),
            privacy_left_on: 0,
            broad_extensions: None,
            up_to_date: None,
            updates_stopped: None,
        });
        let five = categories(&list);
        let labels: Vec<&str> = five.iter().map(|c| c.category.label()).collect();
        assert_eq!(
            labels,
            ["Speed", "Space", "Security", "Privacy", "Up to date"]
        );
        let points: Vec<i32> = five.iter().map(|c| c.points).collect();
        assert_eq!(points, [-8 - 6, -10 - 5, -3, 0, 0]);
        assert_eq!(five[0].parts.len(), 2);
        assert_eq!(five[1].parts.len(), 2);
        assert_eq!(five[2].status, Status::Attention);
        // The privacy settings are always read, so Privacy is known; the Health check has not run.
        assert_eq!(five[3].status, Status::Good);
        assert_eq!(five[4].status, Status::Unknown);
        // Space loses 15 (disk 85% full and 3 GB to clean): it needs action; Security's 3 does not.
        assert!(five[1].needs_action());
        assert!(!five[2].needs_action());
        assert!(!five[3].needs_action());
        assert_eq!(
            five.iter().map(|c| c.points).sum::<i32>() + 100,
            score(&list) as i32
        );
    }

    #[test]
    fn a_category_is_unknown_only_while_none_of_its_checks_is_measured() {
        let list = parts(&Inputs {
            slow_startup: None,
            protections_off: None,
            ..calm()
        });
        let five = categories(&list);
        // Memory is always measured, so Speed is known even before the startup log is read.
        assert_eq!(five[0].status, Status::Good);
        assert_eq!(five[2].status, Status::Unknown);
    }

    #[test]
    fn up_to_date_counts_what_the_health_check_found() {
        let with = |found: Vec<(&str, Severity)>| {
            parts(&Inputs {
                up_to_date: Some(
                    found
                        .into_iter()
                        .enumerate()
                        .map(|(i, (t, s))| (i, t.to_string(), s))
                        .collect(),
                ),
                ..calm()
            })
        };
        let fine = with(Vec::new());
        assert_eq!(fine.last().map(|p| p.status), Some(Status::Good));
        let found = with(vec![
            ("1 device with a problem", Severity::Warning),
            ("No restore point for 40 days", Severity::Notice),
            ("Good to know", Severity::Info),
        ]);
        let up: Vec<&Part> = found
            .iter()
            .filter(|p| p.category == Category::UpToDate)
            .collect();
        assert_eq!(up.len(), 2);
        assert_eq!(score(&found), 93);
        assert_eq!(categories(&found)[4].status, Status::Attention);
        let only_info = with(vec![("Good to know", Severity::Info)]);
        assert_eq!(score(&only_info), 100);
    }

    #[test]
    fn privacy_counts_sharing_settings_and_extensions_beyond_two() {
        let with = |left_on, broad| {
            let list = parts(&Inputs {
                privacy_left_on: left_on,
                broad_extensions: broad,
                ..calm()
            });
            categories(&list)[3].points
        };
        assert_eq!(with(0, Some(0)), 0);
        assert_eq!(with(3, Some(0)), -3);
        assert_eq!(with(20, Some(0)), -8);
        assert_eq!(with(0, Some(2)), 0);
        assert_eq!(with(0, Some(3)), -1);
        assert_eq!(with(0, Some(9)), -4);
        assert_eq!(with(0, None), 0);
        let list = parts(&Inputs {
            privacy_left_on: 2,
            ..calm()
        });
        let labels: Vec<&str> = list
            .iter()
            .filter(|p| p.category == Category::Privacy)
            .map(|p| p.label.as_str())
            .collect();
        assert_eq!(
            labels,
            ["2 sharing settings are on", "No extension reads every site"]
        );
    }
}
