//! Read-only scan: turns catalog rules into a report of what could be cleaned.
//!
//! Nothing here deletes or modifies anything. Every candidate path passes the safety checks
//! (protected paths, links, cloud placeholders) before it is measured, and anything refused
//! is reported in [`ScanReport::skipped`] with a reason.

use std::collections::HashMap;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rayon::prelude::*;
use serde::Serialize;

use crate::catalog::{Catalog, Rule, Target};
use crate::paths::{
    components_for_compare, expand_env, first_link_component, has_wildcard, is_cloud_placeholder,
    is_link, is_protected, wildcard_match,
};
use crate::projects::{self, Output};

pub struct ScanOptions<'a> {
    /// Looks up an environment variable (case-insensitive on Windows).
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub now: SystemTime,
    /// Paths the user never wants touched. Anything that is, lies under or contains one is skipped.
    pub exclusions: &'a [PathBuf],
}

/// Environment lookup backed by the real process environment.
pub fn system_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub path: PathBuf,
    pub name: String,
    /// Logical size in bytes, summed over regular files (links and placeholders excluded).
    pub size: u64,
    pub files: u64,
    /// Newest modification time inside the item, as Unix seconds.
    pub modified: Option<u64>,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RuleResult {
    pub rule_id: String,
    pub items: Vec<Item>,
    pub total_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum SkipReason {
    /// A symlink or junction is the item or one of its parent directories.
    LinkInPath(PathBuf),
    /// The path is, is under, or contains a protected path.
    Protected,
    /// The path is, is under, or contains one of the user's exclusions.
    UserExcluded,
    /// Modified more recently than the rule's `min_age_hours`.
    TooRecent,
    /// A cloud-only file that reading would download.
    CloudPlaceholder,
    PermissionDenied,
    /// The rule's pattern could not be used (unset variable, bad pattern).
    BadPattern(String),
    Io(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct Skip {
    pub rule_id: String,
    pub path: Option<PathBuf>,
    pub reason: SkipReason,
}

/// A target the scanner does not run itself (commands, Recycle Bin).
#[derive(Debug, Clone, Serialize)]
pub struct PendingAction {
    pub rule_id: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScanReport {
    pub rules: Vec<RuleResult>,
    pub skipped: Vec<Skip>,
    pub pending_actions: Vec<PendingAction>,
    /// The scan was stopped before it looked at every rule; `rules` holds what it had found.
    pub cancelled: bool,
}

impl ScanReport {
    pub fn total_size(&self) -> u64 {
        self.rules.iter().map(|r| r.total_size).sum()
    }
}

/// What a running scan reports, so a screen can show progress. Every rule produces one `Started`
/// then one `Finished`, in catalog order.
#[derive(Debug)]
pub enum ScanEvent<'a> {
    Started {
        rule: &'a Rule,
        index: usize,
        total: usize,
    },
    Finished {
        rule: &'a Rule,
        result: &'a RuleResult,
        index: usize,
        total: usize,
    },
}

pub fn scan(catalog: &Catalog, opts: &ScanOptions<'_>) -> ScanReport {
    scan_with_progress(catalog, opts, &AtomicBool::new(false), &|_| {})
}

/// Like [`scan`], telling `progress` about each rule as it starts and finishes. Setting `cancel`
/// stops the scan before the next rule; the report then has `cancelled` set.
pub fn scan_with_progress(
    catalog: &Catalog,
    opts: &ScanOptions<'_>,
    cancel: &AtomicBool,
    progress: &dyn Fn(&ScanEvent<'_>),
) -> ScanReport {
    let mut report = ScanReport::default();
    let total = catalog.rules.len();

    let protected = catalog.protected_components(opts.env);
    let excluded: Vec<Vec<String>> = opts
        .exclusions
        .iter()
        .map(|p| components_for_compare(&p.to_string_lossy()))
        .collect();

    for (index, rule) in catalog.rules.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        progress(&ScanEvent::Started { rule, index, total });
        let mut result = RuleResult {
            rule_id: rule.id.clone(),
            items: Vec::new(),
            total_size: 0,
        };
        for target in &rule.targets {
            match target {
                Target::Glob {
                    path,
                    contents_only,
                    exclude,
                    min_age_hours,
                } => {
                    let look = Look {
                        rule,
                        exclude,
                        min_age_hours: *min_age_hours,
                        protected: &protected,
                        excluded: &excluded,
                        opts,
                    };
                    scan_glob(
                        &look,
                        path,
                        *contents_only,
                        &mut result,
                        &mut report.skipped,
                    );
                }
                Target::Command { command, .. } => report.pending_actions.push(PendingAction {
                    rule_id: rule.id.clone(),
                    description: format!("run {}", command.join(" ")),
                }),
                Target::RecycleBin => report.pending_actions.push(PendingAction {
                    rule_id: rule.id.clone(),
                    description: "empty the Recycle Bin".to_string(),
                }),
                Target::ProjectOutput {
                    under,
                    folder,
                    beside,
                    inside,
                    min_age_hours,
                } => {
                    let output = Output {
                        folder,
                        beside,
                        inside,
                    };
                    let look = Look {
                        rule,
                        exclude: &[],
                        min_age_hours: *min_age_hours,
                        protected: &protected,
                        excluded: &excluded,
                        opts,
                    };
                    scan_project_output(&look, under, &output, &mut result, &mut report.skipped);
                }
            }
        }
        result.items.sort_by_key(|i| std::cmp::Reverse(i.size));
        result.total_size = result.items.iter().map(|i| i.size).sum();
        progress(&ScanEvent::Finished {
            rule,
            result: &result,
            index,
            total,
        });
        report.rules.push(result);
    }
    report
}

struct Candidate {
    path: PathBuf,
    meta: Metadata,
}

/// What one target's paths are checked against, shared by every kind of target that lists paths.
struct Look<'a> {
    rule: &'a Rule,
    exclude: &'a [String],
    min_age_hours: u64,
    protected: &'a [Vec<String>],
    excluded: &'a [Vec<String>],
    opts: &'a ScanOptions<'a>,
}

fn skip_for(rule: &Rule, skipped: &mut Vec<Skip>, path: Option<PathBuf>, reason: SkipReason) {
    skipped.push(Skip {
        rule_id: rule.id.clone(),
        path,
        reason,
    });
}

fn scan_glob(
    look: &Look<'_>,
    pattern: &str,
    contents_only: bool,
    result: &mut RuleResult,
    skipped: &mut Vec<Skip>,
) {
    let expanded = match expand_env(pattern, look.opts.env) {
        Ok(p) => p,
        Err(e) => {
            skip_for(
                look.rule,
                skipped,
                None,
                SkipReason::BadPattern(e.to_string()),
            );
            return;
        }
    };
    let paths = match expand_pattern(&expanded, contents_only) {
        Ok(p) => p,
        Err(e) => {
            skip_for(look.rule, skipped, None, SkipReason::BadPattern(e));
            return;
        }
    };
    consider(look, paths, result, skipped);
}

/// Walks the target's folder for project build outputs (`projects.rs`). Protected folders and
/// the person's exclusions are not entered at all; what is found then passes the same checks as
/// a glob's paths.
fn scan_project_output(
    look: &Look<'_>,
    under: &str,
    output: &Output<'_>,
    result: &mut RuleResult,
    skipped: &mut Vec<Skip>,
) {
    let root = match expand_env(under, look.opts.env) {
        Ok(root) => PathBuf::from(root),
        Err(e) => {
            skip_for(
                look.rule,
                skipped,
                None,
                SkipReason::BadPattern(e.to_string()),
            );
            return;
        }
    };
    // Only "is or lies under": the profile holds Documents, so the ancestor half of
    // `is_protected` would stop the walk before it starts. The found folders get the full check.
    let keep_out = |path: &Path| {
        let parts = components_for_compare(&path.to_string_lossy());
        look.protected
            .iter()
            .chain(look.excluded)
            .any(|q| !q.is_empty() && parts.starts_with(q))
    };
    let found = projects::find(&root, output, &keep_out);
    if found.stopped_early {
        skip_for(
            look.rule,
            skipped,
            Some(root),
            SkipReason::Io(format!(
                "stopped after {} folders; some projects were not looked at",
                projects::MAX_FOLDERS
            )),
        );
    }
    for (dir, e) in found.unread {
        let reason = if e.kind() == std::io::ErrorKind::PermissionDenied {
            SkipReason::PermissionDenied
        } else {
            SkipReason::Io(e.to_string())
        };
        skip_for(look.rule, skipped, Some(dir), reason);
    }
    consider(look, found.folders, result, skipped);
}

/// Checks each path (protected, excluded, links, cloud placeholders, age) and adds what passes
/// to `result`, measured.
fn consider(
    look: &Look<'_>,
    paths: Vec<PathBuf>,
    result: &mut RuleResult,
    skipped: &mut Vec<Skip>,
) {
    let Look {
        rule,
        exclude,
        min_age_hours,
        protected,
        excluded,
        opts,
    } = *look;
    let skip = |skipped: &mut Vec<Skip>, path: Option<PathBuf>, reason: SkipReason| {
        skip_for(rule, skipped, path, reason);
    };

    // Whether each parent directory has a link anywhere in its own path, computed once.
    let mut parent_links: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    let mut candidates: Vec<Candidate> = Vec::new();

    for path in paths {
        let path_str = path.to_string_lossy();
        if is_protected(&path_str, protected) {
            skip(skipped, Some(path), SkipReason::Protected);
            continue;
        }
        if is_protected(&path_str, excluded) {
            skip(skipped, Some(path), SkipReason::UserExcluded);
            continue;
        }
        if let Some(name) = path.file_name().map(|n| n.to_string_lossy())
            && exclude.iter().any(|pat| wildcard_match(pat, &name))
        {
            continue;
        }
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                skip(skipped, Some(path), SkipReason::PermissionDenied);
                continue;
            }
            Err(e) => {
                skip(skipped, Some(path), SkipReason::Io(e.to_string()));
                continue;
            }
        };
        if is_link(&meta) {
            skip(skipped, Some(path.clone()), SkipReason::LinkInPath(path));
            continue;
        }
        if let Some(parent) = path.parent() {
            let link = parent_links
                .entry(parent.to_path_buf())
                .or_insert_with(|| first_link_component(parent));
            if let Some(link) = link {
                skip(skipped, Some(path), SkipReason::LinkInPath(link.clone()));
                continue;
            }
        }
        if is_cloud_placeholder(&meta) {
            skip(skipped, Some(path), SkipReason::CloudPlaceholder);
            continue;
        }
        candidates.push(Candidate { path, meta });
    }

    let measured: Vec<(Candidate, Measure)> = candidates
        .into_par_iter()
        .map(|c| {
            let m = measure(&c.path, &c.meta);
            (c, m)
        })
        .collect();

    let cutoff = opts
        .now
        .checked_sub(Duration::from_secs(min_age_hours.saturating_mul(3600)));
    for (candidate, m) in measured {
        let newest = m.newest.or_else(|| candidate.meta.modified().ok());
        if min_age_hours > 0
            && let (Some(newest), Some(cutoff)) = (newest, cutoff)
            && newest > cutoff
        {
            skip(skipped, Some(candidate.path), SkipReason::TooRecent);
            continue;
        }
        if m.size == 0 {
            continue;
        }
        let name = candidate
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        result.items.push(Item {
            path: candidate.path,
            name,
            size: m.size,
            files: m.files,
            modified: newest
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
            selected: rule.default_selected,
        });
    }
}

/// Expands a pattern such as `C:\a\*\Cache\**` into existing paths. Wildcards are matched
/// one segment at a time. A trailing `**` yields the children of the matched directories
/// (`contents_only`); otherwise the matched paths themselves.
fn expand_pattern(pattern: &str, contents_only: bool) -> Result<Vec<PathBuf>, String> {
    let unified = pattern.replace('/', "\\");
    let mut segments: Vec<&str> = unified.split('\\').filter(|s| !s.is_empty()).collect();
    let trailing_double_star = segments.last() == Some(&"**");
    if trailing_double_star {
        segments.pop();
    }
    let Some((&drive, rest)) = segments.split_first() else {
        return Err(format!("pattern {pattern:?} is empty"));
    };
    if drive.len() != 2 || !drive.ends_with(':') {
        return Err(format!(
            "pattern {pattern:?} must start with a drive letter"
        ));
    }

    let mut current = vec![PathBuf::from(format!("{drive}\\"))];
    for segment in rest {
        let mut next = Vec::new();
        for dir in &current {
            if has_wildcard(segment) {
                let Ok(entries) = std::fs::read_dir(dir) else {
                    continue;
                };
                for entry in entries.flatten() {
                    if wildcard_match(segment, &entry.file_name().to_string_lossy()) {
                        next.push(entry.path());
                    }
                }
            } else {
                let candidate = dir.join(segment);
                if std::fs::symlink_metadata(&candidate).is_ok() {
                    next.push(candidate);
                }
            }
        }
        current = next;
    }

    if trailing_double_star && contents_only {
        let mut children = Vec::new();
        for dir in &current {
            let is_real_dir = std::fs::symlink_metadata(dir)
                .map(|m| m.is_dir() && !is_link(&m))
                .unwrap_or(false);
            if !is_real_dir {
                continue;
            }
            if let Ok(entries) = std::fs::read_dir(dir) {
                children.extend(entries.flatten().map(|e| e.path()));
            }
        }
        Ok(children)
    } else {
        Ok(current)
    }
}

#[derive(Default)]
pub(crate) struct Measure {
    pub(crate) size: u64,
    pub(crate) files: u64,
    pub(crate) newest: Option<SystemTime>,
}

/// Sums regular files under `path` without following links or reading cloud placeholders.
pub(crate) fn measure(path: &Path, meta: &Metadata) -> Measure {
    let mut m = Measure::default();
    if !meta.is_dir() {
        m.size = meta.len();
        m.files = 1;
        m.newest = meta.modified().ok();
        return m;
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(entry.path());
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if is_cloud_placeholder(&meta) {
                continue;
            }
            m.size += meta.len();
            m.files += 1;
            if let Ok(modified) = meta.modified() {
                m.newest = Some(m.newest.map_or(modified, |n| n.max(modified)));
            }
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use serde_json::json;
    fn run(dir: &TempDir, cat: &Catalog) -> ScanReport {
        let root = dir.path().to_string_lossy().into_owned();
        let env = move |name: &str| (name == "ROOT").then(|| root.clone());
        scan(
            cat,
            &ScanOptions {
                env: &env,
                now: SystemTime::now(),
                exclusions: &[],
            },
        )
    }

    #[test]
    fn progress_reports_every_rule_in_order() {
        use std::cell::RefCell;
        let dir = TempDir::new();
        dir.write("a/x.bin", 40);
        dir.write("b/y.bin", 60);
        let cat = catalog(
            dir.path(),
            &[],
            json!([
                rule("one", json!({"type":"glob","path":r"%ROOT%\a\**"})),
                rule("two", json!({"type":"glob","path":r"%ROOT%\b\**"}))
            ]),
        );
        let root = dir.path().to_string_lossy().into_owned();
        let env = move |name: &str| (name == "ROOT").then(|| root.clone());
        let log = RefCell::new(Vec::new());
        let report = scan_with_progress(
            &cat,
            &ScanOptions {
                env: &env,
                now: SystemTime::now(),
                exclusions: &[],
            },
            &AtomicBool::new(false),
            &|event| {
                log.borrow_mut().push(match event {
                    ScanEvent::Started { rule, index, total } => {
                        format!("start {} {index}/{total}", rule.id)
                    }
                    ScanEvent::Finished { rule, result, .. } => {
                        format!("done {} {}", rule.id, result.total_size)
                    }
                })
            },
        );
        assert_eq!(
            *log.borrow(),
            [
                "start one 0/2",
                "done one 40",
                "start two 1/2",
                "done two 60"
            ]
        );
        assert_eq!(report.rules.len(), 2);
    }

    #[test]
    fn a_cancelled_scan_stops_before_the_next_rule_and_says_so() {
        use std::cell::Cell;
        let dir = TempDir::new();
        dir.write("a/x.bin", 40);
        dir.write("b/y.bin", 60);
        let cat = catalog(
            dir.path(),
            &[],
            json!([
                rule("one", json!({"type":"glob","path":r"%ROOT%\a\**"})),
                rule("two", json!({"type":"glob","path":r"%ROOT%\b\**"}))
            ]),
        );
        let root = dir.path().to_string_lossy().into_owned();
        let env = move |name: &str| (name == "ROOT").then(|| root.clone());
        let cancel = AtomicBool::new(false);
        let finished = Cell::new(0);
        let report = scan_with_progress(
            &cat,
            &ScanOptions {
                env: &env,
                now: SystemTime::now(),
                exclusions: &[],
            },
            &cancel,
            &|event| {
                if matches!(event, ScanEvent::Finished { .. }) {
                    finished.set(finished.get() + 1);
                    // Stop as soon as the first rule is done.
                    cancel.store(true, Ordering::Relaxed);
                }
            },
        );
        assert_eq!(finished.get(), 1);
        assert!(report.cancelled);
        assert_eq!(
            report.rules.len(),
            1,
            "what was found before stopping is kept"
        );
    }

    #[test]
    fn lists_children_with_sizes_largest_first() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 100);
        dir.write("cache/sub/b.bin", 50);
        dir.write("cache/sub/c.bin", 25);
        dir.write("cache/c.txt", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule("r", json!({"type":"glob","path":r"%ROOT%\cache\**"}))]),
        );
        let report = run(&dir, &cat);
        let r = &report.rules[0];
        let names: Vec<&str> = r.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["a.bin", "sub", "c.txt"]);
        assert_eq!(r.items[1].size, 75);
        assert_eq!(r.items[1].files, 2);
        assert_eq!(r.total_size, 185);
        assert!(r.items.iter().all(|i| i.selected));
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    }

    #[test]
    fn missing_directory_is_not_an_error() {
        let dir = TempDir::new();
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule("r", json!({"type":"glob","path":r"%ROOT%\nope\**"}))]),
        );
        let report = run(&dir, &cat);
        assert!(report.rules[0].items.is_empty());
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn min_age_keeps_recent_items() {
        let dir = TempDir::new();
        let old = dir.write("cache/old.bin", 10);
        dir.write("cache/new.bin", 10);
        let two_days_ago = SystemTime::now() - Duration::from_secs(48 * 3600);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .expect("open")
            .set_modified(two_days_ago)
            .expect("set mtime");
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule(
                "r",
                json!({
                    "type":"glob","path":r"%ROOT%\cache\**","min_age_hours":24
                })
            )]),
        );
        let report = run(&dir, &cat);
        let names: Vec<&str> = report.rules[0]
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(names, ["old.bin"]);
        assert!(
            report
                .skipped
                .iter()
                .any(|s| s.reason == SkipReason::TooRecent)
        );
    }

    #[test]
    fn exclude_patterns_keep_files_out() {
        let dir = TempDir::new();
        dir.write("logs/CBS.log", 10);
        dir.write("logs/old.log", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule(
                "r",
                json!({
                    "type":"glob","path":r"%ROOT%\logs\*.log","exclude":["cbs.log"]
                })
            )]),
        );
        let report = run(&dir, &cat);
        let names: Vec<&str> = report.rules[0]
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(names, ["old.log"]);
    }

    #[test]
    fn wildcard_in_the_middle_expands_each_profile() {
        let dir = TempDir::new();
        dir.write("User Data/Default/Cache/a", 10);
        dir.write("User Data/Profile 1/Cache/b", 20);
        dir.write("User Data/Profile 1/Cookies/keep", 99);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule(
                "r",
                json!({
                    "type":"glob","path":r"%ROOT%\User Data\*\Cache\**"
                })
            )]),
        );
        let report = run(&dir, &cat);
        let mut names: Vec<&str> = report.rules[0]
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["a", "b"]);
    }

    #[test]
    fn file_pattern_matches_only_matching_files() {
        let dir = TempDir::new();
        dir.write("Explorer/thumbcache_256.db", 10);
        dir.write("Explorer/thumbcache_idx.db", 5);
        dir.write("Explorer/other.db", 99);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule(
                "r",
                json!({
                    "type":"glob","path":r"%ROOT%\Explorer\thumbcache_*.db"
                })
            )]),
        );
        let report = run(&dir, &cat);
        assert_eq!(report.rules[0].items.len(), 2);
        assert_eq!(report.rules[0].total_size, 15);
    }

    #[test]
    fn protected_path_and_its_ancestors_are_refused() {
        let dir = TempDir::new();
        dir.write("cache/ok.bin", 10);
        dir.write("cache/locked/secret.bin", 10);
        let root = dir.path().to_string_lossy().into_owned();
        let protected = format!(r"{root}\cache\locked");
        let cat = catalog(
            dir.path(),
            &[&protected],
            json!([
                rule("children", json!({"type":"glob","path":r"%ROOT%\cache\**"})),
                // Matches `cache` itself, which is an ancestor of the protected path.
                rule("parent", json!({"type":"glob","path":r"%ROOT%\cache"})),
            ]),
        );
        let report = run(&dir, &cat);
        let children: Vec<&str> = report.rules[0]
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(children, ["ok.bin"]);
        assert!(report.rules[1].items.is_empty());
        let protected_skips = report
            .skipped
            .iter()
            .filter(|s| s.reason == SkipReason::Protected)
            .count();
        assert_eq!(protected_skips, 2);
    }

    #[test]
    fn protected_matching_is_by_component_not_prefix() {
        let dir = TempDir::new();
        dir.write("cache/lockedness/x.bin", 10);
        let root = dir.path().to_string_lossy().into_owned();
        let protected = format!(r"{root}\cache\locked");
        let cat = catalog(
            dir.path(),
            &[&protected],
            json!([rule("r", json!({"type":"glob","path":r"%ROOT%\cache\**"}))]),
        );
        let report = run(&dir, &cat);
        assert_eq!(report.rules[0].items.len(), 1, "{:?}", report.skipped);
    }

    #[test]
    fn unset_variable_skips_the_rule_with_a_reason() {
        let dir = TempDir::new();
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule("r", json!({"type":"glob","path":r"%NOT_SET%\x\**"}))]),
        );
        let report = run(&dir, &cat);
        assert!(matches!(
            report.skipped[0].reason,
            SkipReason::BadPattern(_)
        ));
    }

    #[test]
    fn commands_and_recycle_bin_are_reported_not_run() {
        let dir = TempDir::new();
        let cat = catalog(
            dir.path(),
            &[],
            json!([
                rule(
                    "cmd",
                    json!({"type":"command","command":["dism.exe","/Online"]})
                ),
                rule("bin", json!({"type":"recycle_bin"})),
            ]),
        );
        let report = run(&dir, &cat);
        assert_eq!(report.pending_actions.len(), 2);
        assert!(report.pending_actions[0].description.contains("dism.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn junction_as_item_is_refused_and_not_followed() {
        let dir = TempDir::new();
        let outside = dir.write("outside/precious.bin", 1000);
        std::fs::create_dir_all(dir.path().join("cache")).expect("mkdir");
        make_junction(
            &dir.path().join("cache").join("j"),
            &dir.path().join("outside"),
        );
        dir.write("cache/plain.bin", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule("r", json!({"type":"glob","path":r"%ROOT%\cache\**"}))]),
        );
        let report = run(&dir, &cat);
        let names: Vec<&str> = report.rules[0]
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(names, ["plain.bin"]);
        assert_eq!(report.rules[0].total_size, 10);
        assert!(
            report
                .skipped
                .iter()
                .any(|s| matches!(s.reason, SkipReason::LinkInPath(_)))
        );
        assert!(outside.exists());
    }

    #[cfg(windows)]
    #[test]
    fn junction_in_the_middle_of_the_path_is_refused() {
        let dir = TempDir::new();
        dir.write("real/cache/a.bin", 10);
        make_junction(&dir.path().join("via"), &dir.path().join("real"));
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule(
                "r",
                json!({"type":"glob","path":r"%ROOT%\via\cache\**"})
            )]),
        );
        let report = run(&dir, &cat);
        assert!(
            report.rules[0].items.is_empty(),
            "{:?}",
            report.rules[0].items
        );
        assert!(
            report
                .skipped
                .iter()
                .any(|s| matches!(s.reason, SkipReason::LinkInPath(_)))
        );
    }

    fn rust_build_folders(min_age_hours: u64) -> serde_json::Value {
        json!({
            "type": "project_output", "under": "%ROOT%", "folder": "target",
            "beside": ["Cargo.toml"], "inside": ["CACHEDIR.TAG"], "min_age_hours": min_age_hours,
        })
    }

    fn rust_project(dir: &TempDir, at: &str) -> PathBuf {
        dir.write(&format!("{at}/Cargo.toml"), 1);
        dir.write(&format!("{at}/target/CACHEDIR.TAG"), 10);
        dir.write(&format!("{at}/target/debug/app.exe"), 1000);
        dir.path().join(at).join("target")
    }

    #[test]
    fn project_build_folders_are_found_and_measured_whole() {
        let dir = TempDir::new();
        let target = rust_project(&dir, "repos/app");
        dir.write("repos/app/src/main.rs", 50);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule("rust", rust_build_folders(0))]),
        );
        let report = run(&dir, &cat);
        let items = &report.rules[0].items;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].path, target);
        assert_eq!(items[0].name, "target");
        assert_eq!(items[0].size, 1010);
        assert_eq!(items[0].files, 2);
        assert_eq!(report.rules[0].total_size, 1010);
    }

    #[test]
    fn project_build_folders_built_lately_are_kept() {
        let dir = TempDir::new();
        let target = rust_project(&dir, "repos/app");
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule("rust", rust_build_folders(720))]),
        );
        let report = run(&dir, &cat);
        assert!(report.rules[0].items.is_empty());
        assert!(report.skipped.iter().any(|s| {
            s.reason == SkipReason::TooRecent && s.path.as_deref() == Some(target.as_path())
        }));
    }

    #[test]
    fn the_project_walk_never_enters_protected_or_excluded_folders() {
        let dir = TempDir::new();
        rust_project(&dir, "Documents/app");
        rust_project(&dir, "private/app");
        let kept = rust_project(&dir, "repos/app");
        let documents = dir.path().join("Documents").to_string_lossy().into_owned();
        let cat = catalog(
            dir.path(),
            &[documents.as_str()],
            json!([rule("rust", rust_build_folders(0))]),
        );
        let root = dir.path().to_string_lossy().into_owned();
        let env = move |name: &str| (name == "ROOT").then(|| root.clone());
        let exclusions = [dir.path().join("private")];
        let report = scan(
            &cat,
            &ScanOptions {
                env: &env,
                now: SystemTime::now(),
                exclusions: &exclusions,
            },
        );
        let found: Vec<&Path> = report.rules[0]
            .items
            .iter()
            .map(|i| i.path.as_path())
            .collect();
        assert_eq!(found, vec![kept.as_path()]);
    }

    #[test]
    fn a_project_walk_from_an_unset_variable_is_reported_not_guessed() {
        let dir = TempDir::new();
        let target = json!({
            "type": "project_output", "under": "%NOPE%\\code", "folder": "target",
            "beside": ["Cargo.toml"],
        });
        let cat = catalog(dir.path(), &[], json!([rule("rust", target)]));
        let report = run(&dir, &cat);
        assert!(report.rules[0].items.is_empty());
        assert!(matches!(
            report.skipped.first().map(|s| &s.reason),
            Some(SkipReason::BadPattern(_))
        ));
    }
}
