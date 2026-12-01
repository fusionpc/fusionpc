//! Cleaning: deletes the items a user selected, behind the safety rules.
//!
//! Every item passes these checks before [`crate::delete`] is called, and refusals are reported
//! with a reason rather than ignored:
//!
//! 1. The rule exists in the catalog, and the path matches one of that rule's glob targets
//!    (a forged or stale request cannot reach outside the allowlist).
//! 2. The rule's own `exclude` patterns, the catalog's protected paths and the user's exclusions
//!    do not apply. Protected and excluded paths are refused in both directions: the path itself,
//!    anything under it, and any parent of it.
//! 3. High-risk rules were explicitly confirmed; programs named in `requires_closed` are not
//!    running (and if that cannot be determined, the rule is held back); rules that need a
//!    service stopped are held back unless a [`ServiceControl`] was provided. Services are
//!    stopped just before the first item of such a rule is deleted, and the ones that were
//!    running are started again when the clean ends, whatever happens in between.
//! 4. Immediately before deleting, the filesystem is checked again: the path still exists, is not
//!    a link, has no link in its parent chain, its canonical path is not protected or excluded,
//!    it is not a cloud placeholder, and (for rules with `min_age_hours`) nothing in it changed
//!    since the scan.
//!
//! A panic while handling one item is caught and reported for that item only; the rest continue.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::catalog::{Catalog, DeleteMode, Risk, Rule, Target};
use crate::delete::{self, FailureKind, FileFailure};
use crate::paths::{
    components_for_compare, expand_env, first_link_component, is_cloud_placeholder, is_link,
    is_protected, wildcard_match,
};
use crate::projects::Output;
use crate::scan::{ScanReport, measure};

/// One thing to clean: a path found by the scan, under the rule that found it.
#[derive(Debug, Clone)]
pub struct CleanItem {
    pub rule_id: String,
    pub path: PathBuf,
    /// Size from the scan. Used for dry runs and recycled items.
    pub size: u64,
}

/// The items of a scan report that are currently marked selected.
pub fn selected_items(report: &ScanReport) -> Vec<CleanItem> {
    report
        .rules
        .iter()
        .flat_map(|rule| {
            rule.items
                .iter()
                .filter(|item| item.selected)
                .map(|item| CleanItem {
                    rule_id: rule.rule_id.clone(),
                    path: item.path.clone(),
                    size: item.size,
                })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Refusal {
    /// The rule id is not in the catalog.
    NotInCatalog,
    /// The path does not match any glob target of the rule.
    NotCoveredByRule,
    /// Matched one of the rule's `exclude` patterns.
    ExcludedByRule,
    Protected,
    /// Matched the user's exclusion list.
    UserExcluded,
    LinkInPath(PathBuf),
    CloudPlaceholder,
    /// A program the rule needs closed is running.
    ProcessRunning(String),
    /// The running programs could not be listed, so the rule is held back.
    ProcessCheckFailed(String),
    /// The rule needs these services stopped and no service control was provided.
    NeedsServiceStop(Vec<String>),
    /// A service the rule needs stopped could not be stopped, so nothing was deleted.
    ServiceStopFailed {
        service: String,
        why: String,
    },
    HighRiskNotConfirmed,
    /// Run as administrator, Windows would not say where the item really is, so the protected
    /// places could not be checked against it.
    CannotResolve,
    /// FusionPC runs as another account than the person at the desktop, and the rule is for a
    /// person's own files, which would be that account's.
    OtherAccount,
    /// Something inside was modified more recently than the rule's `min_age_hours`.
    TooRecent,
    /// The rule asks for the Recycle Bin and no recycler was provided.
    RecycleUnavailable,
    BadPattern(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Status {
    /// Removed completely.
    Cleaned,
    /// Dry run: nothing was changed. `freed` is the scan's size estimate.
    DryRun,
    /// Already gone by the time it was cleaned.
    AlreadyGone,
    /// Some files were removed and some could not be (see `failures`).
    Partial,
    Failed(FailureKind),
    Refused(Refusal),
    /// Cancelled before it was started, or part-way through.
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemOutcome {
    pub rule_id: String,
    pub path: PathBuf,
    pub status: Status,
    /// Bytes removed (the scan estimate in a dry run).
    pub freed: u64,
    pub files_removed: u64,
    /// Up to [`delete::MAX_RECORDED_FAILURES`] individual failures inside the item.
    pub failures: Vec<FileFailure>,
    pub failures_total: u64,
}

impl ItemOutcome {
    fn new(item: &CleanItem, status: Status) -> ItemOutcome {
        ItemOutcome {
            rule_id: item.rule_id.clone(),
            path: item.path.clone(),
            status,
            freed: 0,
            files_removed: 0,
            failures: Vec::new(),
            failures_total: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CleanReport {
    pub outcomes: Vec<ItemOutcome>,
    pub dry_run: bool,
    pub cancelled: bool,
    /// Services that were stopped for a rule and could not be started again. Each is a problem the
    /// person must be told about.
    pub services_not_restarted: Vec<String>,
}

impl CleanReport {
    /// Bytes freed (or, in a dry run, that would be freed according to the scan).
    pub fn freed(&self) -> u64 {
        self.outcomes.iter().map(|o| o.freed).sum()
    }

    pub fn count(&self, pred: impl Fn(&Status) -> bool) -> usize {
        self.outcomes.iter().filter(|o| pred(&o.status)).count()
    }

    /// Items that failed or partly failed because access was denied. These may succeed when
    /// FusionPC runs as administrator.
    pub fn needs_elevation(&self) -> Vec<&ItemOutcome> {
        self.outcomes
            .iter()
            .filter(|o| {
                matches!(o.status, Status::Failed(FailureKind::PermissionDenied))
                    || o.failures
                        .iter()
                        .any(|f| f.kind == FailureKind::PermissionDenied)
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub items_done: usize,
    pub items_total: usize,
    pub bytes_freed: u64,
}

pub struct CleanOptions<'a> {
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// Lowercased image names of running programs. Only called if a selected rule needs it.
    pub running: &'a dyn Fn() -> io::Result<HashSet<String>>,
    pub cancel: &'a AtomicBool,
    pub now: SystemTime,
    /// Check everything and report, but change nothing.
    pub dry_run: bool,
    /// Allow rules with `risk: high`.
    pub confirm_high_risk: bool,
    /// Paths the user never wants touched.
    pub exclusions: &'a [PathBuf],
    /// Sends a path to the Recycle Bin, for rules with `delete_mode: recycle`.
    pub recycle: Option<Recycler<'a>>,
    /// Stops and starts services for rules with `requires_stopped_services`. Without it those
    /// rules are held back.
    pub services: Option<&'a dyn ServiceControl>,
    pub progress: Option<&'a dyn Fn(&Progress)>,
    /// FusionPC runs as another account than the person at the desktop
    /// ([`crate::elevation`]): rules for a person's own files (`scope: user`) are refused, since
    /// they would clean that account's profile instead.
    pub machine_only: bool,
}

impl<'a> CleanOptions<'a> {
    /// Safe defaults: a real run, no high-risk rules, no exclusions, no recycler.
    pub fn new(
        env: &'a dyn Fn(&str) -> Option<String>,
        running: &'a dyn Fn() -> io::Result<HashSet<String>>,
        cancel: &'a AtomicBool,
    ) -> CleanOptions<'a> {
        CleanOptions {
            env,
            running,
            cancel,
            now: SystemTime::now(),
            dry_run: false,
            confirm_high_risk: false,
            exclusions: &[],
            recycle: None,
            services: None,
            progress: None,
            machine_only: crate::elevation::current().machine_only(),
        }
    }
}

/// Stops and starts Windows services. The real implementation lives behind the process door
/// ([`crate::process::SystemServices`]); tests use a fake.
pub trait ServiceControl {
    fn is_running(&self, name: &str) -> io::Result<bool>;
    /// Stops the service and returns once it has stopped.
    fn stop(&self, name: &str) -> io::Result<()>;
    /// Starts the service and returns once it is running.
    fn start(&self, name: &str) -> io::Result<()>;
}

/// The services stopped during one clean, so they can be started again.
struct ServiceSession<'a> {
    control: Option<&'a dyn ServiceControl>,
    /// In the order they were stopped.
    stopped: RefCell<Vec<String>>,
    /// Services already looked at (stopped, or not running to begin with).
    checked: RefCell<HashSet<String>>,
}

impl<'a> ServiceSession<'a> {
    fn new(control: Option<&'a dyn ServiceControl>) -> ServiceSession<'a> {
        ServiceSession {
            control,
            stopped: RefCell::new(Vec::new()),
            checked: RefCell::new(HashSet::new()),
        }
    }

    /// Makes sure `names` are not running. Services that were not running are left alone, and are
    /// not started afterwards.
    fn ensure_stopped(&self, names: &[String]) -> Result<(), (String, io::Error)> {
        let Some(control) = self.control else {
            return Ok(());
        };
        for name in names {
            if !self.checked.borrow_mut().insert(name.to_lowercase()) {
                continue;
            }
            let running = control.is_running(name).map_err(|e| (name.clone(), e))?;
            if running {
                // Recorded before stopping: a service that fails half-way through stopping is
                // still started again afterwards.
                self.stopped.borrow_mut().push(name.clone());
                control.stop(name).map_err(|e| (name.clone(), e))?;
            }
        }
        Ok(())
    }

    /// For a dry run: checks that the state of each service can be read, which is what the real
    /// run needs first, without changing anything. A review that promises a clean the service
    /// manager cannot deliver would be a false promise.
    fn probe(&self, names: &[String]) -> Result<(), (String, io::Error)> {
        let Some(control) = self.control else {
            return Ok(());
        };
        for name in names {
            control.is_running(name).map_err(|e| (name.clone(), e))?;
        }
        Ok(())
    }

    /// Starts the stopped services again, last stopped first. Returns the ones that would not
    /// start. Safe to call more than once.
    fn restart_all(&self) -> Vec<String> {
        let Some(control) = self.control else {
            return Vec::new();
        };
        let stopped: Vec<String> = self.stopped.borrow_mut().drain(..).collect();
        stopped
            .into_iter()
            .rev()
            .filter(|name| {
                control.start(name).is_err() && !control.is_running(name).unwrap_or(false)
            })
            .collect()
    }
}

impl Drop for ServiceSession<'_> {
    /// Last resort if the clean unwinds before it could restart the services itself.
    fn drop(&mut self) {
        let _ = self.restart_all();
    }
}

/// The running programs, or why they could not be listed.
pub(crate) type RunningProcesses = Result<HashSet<String>, String>;

/// Sends a path to the Recycle Bin.
pub type Recycler<'a> = &'a dyn Fn(&Path) -> io::Result<()>;

struct Ctx<'a> {
    rules: HashMap<&'a str, &'a Rule>,
    protected: Vec<Vec<String>>,
    excluded: Vec<Vec<String>>,
    running: Option<RunningProcesses>,
    services: ServiceSession<'a>,
    opts: &'a CleanOptions<'a>,
}

/// Cleans `items`. Never panics: a panic while handling an item is reported for that item.
pub fn clean(catalog: &Catalog, items: &[CleanItem], opts: &CleanOptions<'_>) -> CleanReport {
    let rules: HashMap<&str, &Rule> = catalog.rules.iter().map(|r| (r.id.as_str(), r)).collect();
    let needs_processes = items.iter().any(|i| {
        rules
            .get(i.rule_id.as_str())
            .is_some_and(|r| !r.requires_closed.is_empty())
    });
    let running = needs_processes.then(|| (opts.running)().map_err(|e| e.to_string()));
    let mut ctx = Ctx {
        rules,
        protected: catalog.protected_components(opts.env),
        excluded: opts
            .exclusions
            .iter()
            .map(|p| components_for_compare(&p.to_string_lossy()))
            .collect(),
        running,
        services: ServiceSession::new(opts.services),
        opts,
    };

    let mut report = CleanReport {
        dry_run: opts.dry_run,
        ..CleanReport::default()
    };
    let mut bytes_freed = 0u64;
    // The programs a rule needs closed are looked at again before its first item, so one opened
    // during a long clean holds back the rules after it. The first rule uses the look above.
    let mut looked: HashSet<&str> = HashSet::new();
    let mut first_look = true;
    for (index, item) in items.iter().enumerate() {
        let closes_programs = ctx
            .rules
            .get(item.rule_id.as_str())
            .is_some_and(|r| !r.requires_closed.is_empty());
        if closes_programs && looked.insert(item.rule_id.as_str()) {
            if !first_look {
                ctx.running = Some((opts.running)().map_err(|e| e.to_string()));
            }
            first_look = false;
        }
        if opts.cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            report.outcomes.extend(
                items[index..]
                    .iter()
                    .map(|rest| ItemOutcome::new(rest, Status::Cancelled)),
            );
            break;
        }
        let outcome =
            catch_unwind(AssertUnwindSafe(|| process_item(item, &ctx))).unwrap_or_else(|payload| {
                ItemOutcome::new(
                    item,
                    Status::Failed(FailureKind::Panicked(panic_message(payload.as_ref()))),
                )
            });
        if outcome.status == Status::Cancelled {
            report.cancelled = true;
        }
        bytes_freed = bytes_freed.saturating_add(outcome.freed);
        report.outcomes.push(outcome);
        if let Some(progress) = opts.progress {
            progress(&Progress {
                items_done: index + 1,
                items_total: items.len(),
                bytes_freed,
            });
        }
    }
    report.services_not_restarted = ctx.services.restart_all();
    report
}

/// The checks that decide whether a rule may run at all, for file rules and command rules alike:
/// high risk needs confirmation, services that must be stopped hold the rule back (unless the
/// caller can stop them: `services_supported`), and programs the rule needs closed must not be running (if the running
/// programs could not be listed, the rule is held back).
pub(crate) fn rule_gate(
    rule: &Rule,
    confirm_high_risk: bool,
    running: Option<&RunningProcesses>,
    services_supported: bool,
) -> Option<Refusal> {
    if rule.risk == Risk::High && !confirm_high_risk {
        return Some(Refusal::HighRiskNotConfirmed);
    }
    if !rule.requires_stopped_services.is_empty() && !services_supported {
        return Some(Refusal::NeedsServiceStop(
            rule.requires_stopped_services.clone(),
        ));
    }
    if !rule.requires_closed.is_empty() {
        return match running {
            Some(Ok(running)) => rule
                .requires_closed
                .iter()
                .find(|name| running.contains(&name.to_lowercase()))
                .map(|name| Refusal::ProcessRunning(name.clone())),
            Some(Err(why)) => Some(Refusal::ProcessCheckFailed(why.clone())),
            None => Some(Refusal::ProcessCheckFailed(
                "running programs were not checked".to_string(),
            )),
        };
    }
    None
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

fn process_item(item: &CleanItem, ctx: &Ctx<'_>) -> ItemOutcome {
    let refuse = |why: Refusal| ItemOutcome::new(item, Status::Refused(why));

    let Some(rule) = ctx.rules.get(item.rule_id.as_str()) else {
        return refuse(Refusal::NotInCatalog);
    };
    if ctx.opts.machine_only && rule.scope == crate::catalog::Scope::User {
        return refuse(Refusal::OtherAccount);
    }
    if let Some(why) = rule_gate(
        rule,
        ctx.opts.confirm_high_risk,
        ctx.running.as_ref(),
        ctx.opts.services.is_some(),
    ) {
        return refuse(why);
    }

    let (exclude, min_age_hours) = match cover(rule, ctx.opts.env, &item.path) {
        Ok(found) => found,
        Err(why) => return refuse(why),
    };
    if let Some(name) = item.path.file_name().map(|n| n.to_string_lossy())
        && exclude.iter().any(|pattern| wildcard_match(pattern, &name))
    {
        return refuse(Refusal::ExcludedByRule);
    }
    let lexical = item.path.to_string_lossy();
    if is_protected(&lexical, &ctx.protected) {
        return refuse(Refusal::Protected);
    }
    if is_protected(&lexical, &ctx.excluded) {
        return refuse(Refusal::UserExcluded);
    }

    // From here on, look at the filesystem as it is now, not as the scan saw it.
    let meta = match std::fs::symlink_metadata(&item.path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return ItemOutcome::new(item, Status::AlreadyGone);
        }
        Err(e) => return ItemOutcome::new(item, Status::Failed(delete::classify(&e))),
    };
    if is_link(&meta) {
        return refuse(Refusal::LinkInPath(item.path.clone()));
    }
    if let Some(parent) = item.path.parent()
        && let Some(link) = first_link_component(parent)
    {
        return refuse(Refusal::LinkInPath(link));
    }
    match std::fs::canonicalize(&item.path) {
        Ok(canonical) => {
            let canonical = canonical.to_string_lossy();
            if is_protected(&canonical, &ctx.protected) {
                return refuse(Refusal::Protected);
            }
            if is_protected(&canonical, &ctx.excluded) {
                return refuse(Refusal::UserExcluded);
            }
        }
        // Run as administrator, an item whose real place cannot be checked is not cleaned.
        Err(_) if fusionpc_win::is_elevated() == Some(true) => {
            return refuse(Refusal::CannotResolve);
        }
        Err(_) => {}
    }
    if is_cloud_placeholder(&meta) {
        return refuse(Refusal::CloudPlaceholder);
    }
    if min_age_hours > 0 {
        let measured = measure(&item.path, &meta);
        let newest = measured.newest.or_else(|| meta.modified().ok());
        let cutoff = ctx
            .opts
            .now
            .checked_sub(Duration::from_secs(min_age_hours.saturating_mul(3600)));
        if let (Some(newest), Some(cutoff)) = (newest, cutoff)
            && newest > cutoff
        {
            return refuse(Refusal::TooRecent);
        }
    }

    if ctx.opts.dry_run {
        if let Err((service, e)) = ctx.services.probe(&rule.requires_stopped_services) {
            return refuse(Refusal::ServiceStopFailed {
                service,
                why: e.to_string(),
            });
        }
        let mut outcome = ItemOutcome::new(item, Status::DryRun);
        outcome.freed = item.size;
        return outcome;
    }
    if let Err((service, e)) = ctx.services.ensure_stopped(&rule.requires_stopped_services) {
        return match delete::classify(&e) {
            // Without administrator rights the service cannot be stopped; say so the same way as
            // a file that cannot be deleted, so the app offers to run as administrator.
            kind @ FailureKind::PermissionDenied => ItemOutcome::new(item, Status::Failed(kind)),
            _ => refuse(Refusal::ServiceStopFailed {
                service,
                why: e.to_string(),
            }),
        };
    }
    match rule.delete_mode {
        DeleteMode::Recycle => recycle_item(item, ctx),
        DeleteMode::Permanent => delete_item(item, ctx),
    }
}

fn recycle_item(item: &CleanItem, ctx: &Ctx<'_>) -> ItemOutcome {
    let Some(recycle) = ctx.opts.recycle else {
        return ItemOutcome::new(item, Status::Refused(Refusal::RecycleUnavailable));
    };
    match recycle(&item.path) {
        Ok(()) => {
            let mut outcome = ItemOutcome::new(item, Status::Cleaned);
            outcome.freed = item.size;
            outcome
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            ItemOutcome::new(item, Status::AlreadyGone)
        }
        Err(e) => ItemOutcome::new(item, Status::Failed(delete::classify(&e))),
    }
}

fn delete_item(item: &CleanItem, ctx: &Ctx<'_>) -> ItemOutcome {
    let tree = match delete::delete_path(&item.path, ctx.opts.cancel) {
        Ok(tree) => tree,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return ItemOutcome::new(item, Status::AlreadyGone);
        }
        Err(e) => return ItemOutcome::new(item, Status::Failed(delete::classify(&e))),
    };
    let status = if tree.cancelled {
        Status::Cancelled
    } else if tree.failed_count == 0 && tree.root_removed {
        Status::Cleaned
    } else if tree.files_removed > 0 {
        Status::Partial
    } else {
        Status::Failed(tree.failures.first().map_or(
            FailureKind::Other("nothing could be removed".to_string()),
            |f| f.kind.clone(),
        ))
    };
    ItemOutcome {
        status,
        freed: tree.freed,
        files_removed: tree.files_removed,
        failures: tree.failures,
        failures_total: tree.failed_count,
        ..ItemOutcome::new(item, Status::Cleaned)
    }
}

/// Finds the rule's target that covers `path` and returns its `exclude` patterns and
/// `min_age_hours`. A trailing `**` with `contents_only` covers the direct children of the
/// matched directory; otherwise a glob covers the paths it matches. A project output target
/// covers a build folder its walk would find, with its proof still on disk (`projects.rs`).
fn cover<'r>(
    rule: &'r Rule,
    env: &dyn Fn(&str) -> Option<String>,
    path: &Path,
) -> Result<(&'r [String], u64), Refusal> {
    let components = components_for_compare(&path.to_string_lossy());
    // `*` matches `.` and `..` by their letters, but they name another place: never covered.
    if components.iter().any(|part| part == "." || part == "..") {
        return Err(Refusal::NotCoveredByRule);
    }
    let mut bad_pattern = None;
    // Scan offers a path when any one target passes it, so every covering target is gathered and
    // the one that lets it through most easily decides (see `pick_cover`), whatever their order.
    let mut covering: Vec<(&'r [String], u64)> = Vec::new();
    for target in &rule.targets {
        if let Target::ProjectOutput {
            under,
            folder,
            beside,
            inside,
            min_age_hours,
        } = target
        {
            match expand_env(under, env) {
                Ok(root) => {
                    let output = Output {
                        folder,
                        beside,
                        inside,
                    };
                    if output.covers(Path::new(&root), path) {
                        covering.push((&[], *min_age_hours));
                    }
                }
                Err(e) => bad_pattern = Some(e.to_string()),
            }
            continue;
        }
        let Target::Glob {
            path: pattern,
            contents_only,
            exclude,
            min_age_hours,
        } = target
        else {
            continue;
        };
        let expanded = match expand_env(pattern, env) {
            Ok(expanded) => expanded,
            Err(e) => {
                bad_pattern = Some(e.to_string());
                continue;
            }
        };
        let unified = expanded.replace('/', "\\");
        let mut segments: Vec<&str> = unified.split('\\').filter(|s| !s.is_empty()).collect();
        let trailing_double_star = segments.last() == Some(&"**");
        if trailing_double_star {
            segments.pop();
        }
        let wanted = if trailing_double_star && *contents_only {
            segments.len() + 1
        } else {
            segments.len()
        };
        if components.len() != wanted {
            continue;
        }
        if segments
            .iter()
            .zip(&components)
            .all(|(seg, comp)| wildcard_match(seg, comp))
        {
            covering.push((exclude, *min_age_hours));
        }
    }
    if let Some(found) = pick_cover(&covering, path) {
        return Ok(found);
    }
    Err(match bad_pattern {
        Some(why) => Refusal::BadPattern(why),
        None => Refusal::NotCoveredByRule,
    })
}

/// Of the targets that cover `path`, the one Scan would have offered it through: among those whose
/// own `exclude` patterns leave its name alone, the youngest age; when every one excludes it, the
/// first, so Clean refuses it as excluded.
fn pick_cover<'r>(covering: &[(&'r [String], u64)], path: &Path) -> Option<(&'r [String], u64)> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let excluded = |exclude: &[String]| exclude.iter().any(|p| wildcard_match(p, &name));
    covering
        .iter()
        .filter(|(exclude, _)| !excluded(exclude))
        .min_by_key(|(_, age)| *age)
        .or_else(|| covering.first())
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{ScanOptions, scan};
    use crate::testutil::*;
    use serde_json::json;
    use std::cell::{Cell, RefCell};

    fn none_running() -> io::Result<HashSet<String>> {
        Ok(HashSet::new())
    }

    fn scan_all(dir: &TempDir, cat: &Catalog) -> ScanReport {
        let env = dir.env();
        scan(
            cat,
            &ScanOptions {
                env: &env,
                now: SystemTime::now(),
                exclusions: &[],
            },
        )
    }

    /// Options a test may change. Plain data, so borrows stay simple.
    #[derive(Default)]
    struct Knobs<'k> {
        dry_run: bool,
        confirm_high_risk: bool,
        exclusions: &'k [PathBuf],
        recycle: Option<Recycler<'k>>,
        services: Option<&'k dyn ServiceControl>,
        progress: Option<&'k dyn Fn(&Progress)>,
        machine_only: bool,
    }

    /// Scans, then cleans the selected items.
    fn scan_and_clean(dir: &TempDir, cat: &Catalog, knobs: Knobs<'_>) -> CleanReport {
        let items = selected_items(&scan_all(dir, cat));
        clean_items(dir, cat, &items, knobs)
    }

    fn clean_items(
        dir: &TempDir,
        cat: &Catalog,
        items: &[CleanItem],
        knobs: Knobs<'_>,
    ) -> CleanReport {
        let env = dir.env();
        let cancel = AtomicBool::new(false);
        let opts = CleanOptions {
            dry_run: knobs.dry_run,
            confirm_high_risk: knobs.confirm_high_risk,
            exclusions: knobs.exclusions,
            recycle: knobs.recycle,
            services: knobs.services,
            progress: knobs.progress,
            machine_only: knobs.machine_only,
            ..CleanOptions::new(&env, &none_running, &cancel)
        };
        clean(cat, items, &opts)
    }

    fn manual(rule_id: &str, path: PathBuf) -> CleanItem {
        CleanItem {
            rule_id: rule_id.to_string(),
            path,
            size: 1,
        }
    }

    fn glob(pattern: &str) -> serde_json::Value {
        json!({"type": "glob", "path": pattern})
    }

    fn cache_catalog(dir: &TempDir) -> Catalog {
        catalog(
            dir.path(),
            &[],
            json!([rule("r", glob(r"%ROOT%\cache\**"))]),
        )
    }

    fn only_status(report: &CleanReport) -> &Status {
        assert_eq!(report.outcomes.len(), 1, "{:#?}", report.outcomes);
        &report.outcomes[0].status
    }

    #[test]
    fn cleans_selected_items_and_reports_bytes() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 100);
        dir.write("cache/sub/b.bin", 50);
        let report = scan_and_clean(&dir, &cache_catalog(&dir), Knobs::default());
        assert_eq!(report.freed(), 150);
        assert_eq!(report.count(|s| *s == Status::Cleaned), 2);
        assert!(!dir.path().join("cache/a.bin").exists());
        assert!(!dir.path().join("cache/sub").exists());
        assert!(
            dir.path().join("cache").exists(),
            "contents_only keeps the directory itself"
        );
    }

    #[test]
    fn unselected_rules_are_left_alone() {
        let dir = TempDir::new();
        dir.write("a/x.bin", 10);
        dir.write("b/y.bin", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([
                rule("a", glob(r"%ROOT%\a\**")),
                rule_with(
                    "b",
                    glob(r"%ROOT%\b\**"),
                    json!({"default_selected": false})
                ),
            ]),
        );
        let report = scan_and_clean(&dir, &cat, Knobs::default());
        assert_eq!(report.outcomes.len(), 1);
        assert!(!dir.path().join("a/x.bin").exists());
        assert!(dir.path().join("b/y.bin").exists());
    }

    #[test]
    fn dry_run_changes_nothing_and_reports_the_estimate() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 100);
        let report = scan_and_clean(
            &dir,
            &cache_catalog(&dir),
            Knobs {
                dry_run: true,
                ..Knobs::default()
            },
        );
        assert!(report.dry_run);
        assert_eq!(*only_status(&report), Status::DryRun);
        assert_eq!(report.freed(), 100);
        assert!(dir.path().join("cache/a.bin").exists());
    }

    #[test]
    fn an_item_already_gone_is_not_an_error() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let items = vec![manual("r", dir.path().join("cache/never-existed.bin"))];
        let report = clean_items(&dir, &cache_catalog(&dir), &items, Knobs::default());
        assert_eq!(*only_status(&report), Status::AlreadyGone);
    }

    #[test]
    fn a_path_outside_every_rule_target_is_refused() {
        let dir = TempDir::new();
        let outside = dir.write("elsewhere/secret.bin", 10);
        dir.write("cache/a.bin", 10);
        let items = vec![
            manual("r", outside.clone()),
            // Two levels deep: contents_only covers only direct children.
            manual("r", dir.path().join("cache/sub/deeper.bin")),
            // The cache directory itself is not covered by `cache\**`.
            manual("r", dir.path().join("cache")),
            manual("no-such-rule", dir.path().join("cache/a.bin")),
            // `*` matches `..` by its letters: the cache's parent is not inside it.
            manual("r", dir.path().join("cache").join("..")),
            manual("r", dir.path().join("cache").join(".")),
        ];
        let report = clean_items(&dir, &cache_catalog(&dir), &items, Knobs::default());
        let statuses: Vec<_> = report.outcomes.iter().map(|o| o.status.clone()).collect();
        assert_eq!(
            statuses,
            [
                Status::Refused(Refusal::NotCoveredByRule),
                Status::Refused(Refusal::NotCoveredByRule),
                Status::Refused(Refusal::NotCoveredByRule),
                Status::Refused(Refusal::NotInCatalog),
                Status::Refused(Refusal::NotCoveredByRule),
                Status::Refused(Refusal::NotCoveredByRule),
            ]
        );
        assert!(outside.exists() && dir.path().join("cache/a.bin").exists());
    }

    #[test]
    fn protected_paths_are_refused_even_if_a_rule_covers_them() {
        let dir = TempDir::new();
        dir.write("cache/locked/secret.bin", 10);
        let root = dir.path().to_string_lossy().into_owned();
        let protected = format!(r"{root}\cache\locked");
        let cat = catalog(
            dir.path(),
            &[&protected],
            json!([rule("r", glob(r"%ROOT%\cache\**"))]),
        );
        let items = vec![manual("r", dir.path().join("cache/locked"))];
        let report = clean_items(&dir, &cat, &items, Knobs::default());
        assert_eq!(*only_status(&report), Status::Refused(Refusal::Protected));
        assert!(dir.path().join("cache/locked/secret.bin").exists());
    }

    #[test]
    fn user_exclusions_protect_the_item_its_children_and_its_parents() {
        let dir = TempDir::new();
        dir.write("cache/keep/a.bin", 10);
        dir.write("cache/sub/inner.bin", 10);
        dir.write("cache/other.bin", 10);
        let exclusions = vec![
            dir.path().join("cache/keep"),
            dir.path().join("cache/sub/inner.bin"),
        ];
        let items = vec![
            manual("r", dir.path().join("cache/keep")),
            // `sub` is a parent of an excluded file: deleting it would delete that file.
            manual("r", dir.path().join("cache/sub")),
            manual("r", dir.path().join("cache/other.bin")),
        ];
        let report = clean_items(
            &dir,
            &cache_catalog(&dir),
            &items,
            Knobs {
                exclusions: &exclusions,
                ..Knobs::default()
            },
        );
        let statuses: Vec<_> = report.outcomes.iter().map(|o| o.status.clone()).collect();
        assert_eq!(
            statuses,
            [
                Status::Refused(Refusal::UserExcluded),
                Status::Refused(Refusal::UserExcluded),
                Status::Cleaned
            ]
        );
        assert!(dir.path().join("cache/keep/a.bin").exists());
        assert!(dir.path().join("cache/sub/inner.bin").exists());
        assert!(!dir.path().join("cache/other.bin").exists());
    }

    #[test]
    fn protected_and_excluded_are_decided_before_the_filesystem_is_consulted() {
        // These paths do not exist, so the canonical-path check later on cannot be what refuses
        // them: only the first, lexical layer can.
        let dir = TempDir::new();
        dir.write("cache/other.bin", 1);
        let root = dir.path().to_string_lossy().into_owned();
        let cat = catalog(
            dir.path(),
            &[&format!(r"{root}\cache\ghost-protected.bin")],
            json!([rule("r", glob(r"%ROOT%\cache\**"))]),
        );
        let exclusions = vec![dir.path().join("cache/ghost-excluded.bin")];
        let items = vec![
            manual("r", dir.path().join("cache/ghost-protected.bin")),
            manual("r", dir.path().join("cache/ghost-excluded.bin")),
        ];
        let knobs = Knobs {
            exclusions: &exclusions,
            ..Knobs::default()
        };
        let report = clean_items(&dir, &cat, &items, knobs);
        assert_eq!(
            report.outcomes[0].status,
            Status::Refused(Refusal::Protected)
        );
        assert_eq!(
            report.outcomes[1].status,
            Status::Refused(Refusal::UserExcluded)
        );
    }

    #[test]
    fn a_rules_own_exclude_patterns_are_enforced_at_clean_time() {
        let dir = TempDir::new();
        dir.write("logs/CBS.log", 10);
        dir.write("logs/old.log", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule(
                "r",
                json!({"type":"glob","path":r"%ROOT%\logs\*.log","exclude":["cbs.log"]})
            )]),
        );
        let items = vec![
            manual("r", dir.path().join("logs/CBS.log")),
            manual("r", dir.path().join("logs/old.log")),
        ];
        let report = clean_items(&dir, &cat, &items, Knobs::default());
        assert_eq!(
            report.outcomes[0].status,
            Status::Refused(Refusal::ExcludedByRule)
        );
        assert_eq!(report.outcomes[1].status, Status::Cleaned);
        assert!(dir.path().join("logs/CBS.log").exists());
    }

    #[test]
    fn run_as_another_account_a_persons_own_files_are_refused() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        dir.write("logs/b.log", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([
                rule_with("mine", glob(r"%ROOT%\cache\**"), json!({"scope": "user"})),
                rule_with("pc", glob(r"%ROOT%\logs\**"), json!({"scope": "machine"})),
            ]),
        );
        let items = vec![
            manual("mine", dir.path().join("cache/a.bin")),
            manual("pc", dir.path().join("logs/b.log")),
        ];
        let report = clean_items(
            &dir,
            &cat,
            &items,
            Knobs {
                machine_only: true,
                ..Knobs::default()
            },
        );
        assert_eq!(
            report.outcomes[0].status,
            Status::Refused(Refusal::OtherAccount)
        );
        assert!(dir.path().join("cache/a.bin").exists());
        assert_eq!(report.outcomes[1].status, Status::Cleaned);
    }

    #[test]
    fn high_risk_rules_need_explicit_confirmation() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule_with(
                "r",
                glob(r"%ROOT%\cache\**"),
                json!({"risk": "high", "default_selected": false})
            )]),
        );
        let items = vec![manual("r", dir.path().join("cache/a.bin"))];
        let report = clean_items(&dir, &cat, &items, Knobs::default());
        assert_eq!(
            *only_status(&report),
            Status::Refused(Refusal::HighRiskNotConfirmed)
        );
        assert!(dir.path().join("cache/a.bin").exists());
        let report = clean_items(
            &dir,
            &cat,
            &items,
            Knobs {
                confirm_high_risk: true,
                ..Knobs::default()
            },
        );
        assert_eq!(*only_status(&report), Status::Cleaned);
    }

    #[test]
    fn a_program_opened_during_a_clean_holds_back_the_rules_after_it() {
        let dir = TempDir::new();
        dir.write("one/a.bin", 10);
        dir.write("two/b.bin", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([
                rule_with(
                    "first",
                    glob(r"%ROOT%\one\**"),
                    json!({"requires_closed": ["msedge.exe"]})
                ),
                rule_with(
                    "second",
                    glob(r"%ROOT%\two\**"),
                    json!({"requires_closed": ["msedge.exe"]})
                ),
            ]),
        );
        let env = dir.env();
        let cancel = AtomicBool::new(false);
        let items = selected_items(&scan_all(&dir, &cat));
        // Edge is opened after the first look.
        let looks = std::cell::Cell::new(0);
        let edge_later = || {
            looks.set(looks.get() + 1);
            Ok(if looks.get() > 1 {
                HashSet::from(["msedge.exe".to_string()])
            } else {
                HashSet::new()
            })
        };
        let report = clean(&cat, &items, &CleanOptions::new(&env, &edge_later, &cancel));
        let status_of = |rule: &str| {
            report
                .outcomes
                .iter()
                .find(|o| o.rule_id == rule)
                .map(|o| o.status.clone())
        };
        assert_eq!(status_of("first"), Some(Status::Cleaned));
        assert_eq!(
            status_of("second"),
            Some(Status::Refused(Refusal::ProcessRunning(
                "msedge.exe".to_string()
            )))
        );
        assert!(dir.path().join("two/b.bin").exists());
    }

    #[test]
    fn rules_with_a_running_program_are_held_back() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule_with(
                "r",
                glob(r"%ROOT%\cache\**"),
                json!({"requires_closed": ["Chrome.exe"]})
            )]),
        );
        let env = dir.env();
        let cancel = AtomicBool::new(false);
        let items = selected_items(&scan_all(&dir, &cat));

        let chrome_running = || Ok(HashSet::from(["chrome.exe".to_string()]));
        let report = clean(
            &cat,
            &items,
            &CleanOptions::new(&env, &chrome_running, &cancel),
        );
        assert_eq!(
            *only_status(&report),
            Status::Refused(Refusal::ProcessRunning("Chrome.exe".to_string()))
        );

        let cannot_tell = || Err(io::Error::other("tasklist failed"));
        let report = clean(
            &cat,
            &items,
            &CleanOptions::new(&env, &cannot_tell, &cancel),
        );
        assert!(matches!(
            only_status(&report),
            Status::Refused(Refusal::ProcessCheckFailed(_))
        ));
        assert!(dir.path().join("cache/a.bin").exists());

        let report = clean(
            &cat,
            &items,
            &CleanOptions::new(&env, &none_running, &cancel),
        );
        assert_eq!(*only_status(&report), Status::Cleaned);
    }

    #[test]
    fn the_process_list_is_only_fetched_when_a_rule_needs_it() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let calls = Cell::new(0);
        let counting = || {
            calls.set(calls.get() + 1);
            Ok(HashSet::new())
        };
        let env = dir.env();
        let cancel = AtomicBool::new(false);
        let cat = cache_catalog(&dir);
        let items = selected_items(&scan_all(&dir, &cat));
        let report = clean(&cat, &items, &CleanOptions::new(&env, &counting, &cancel));
        assert_eq!(*only_status(&report), Status::Cleaned);
        assert_eq!(calls.get(), 0);
    }

    /// Pretends to be the service manager and writes down what it was asked to do.
    struct FakeServices {
        running: RefCell<HashSet<String>>,
        log: RefCell<Vec<String>>,
        /// Stopping this service fails with this error kind.
        stop_fails: Option<(&'static str, io::ErrorKind)>,
        /// Starting this service fails and leaves it stopped.
        start_fails: Option<&'static str>,
    }

    impl FakeServices {
        fn with_running(names: &[&str]) -> FakeServices {
            FakeServices {
                running: RefCell::new(names.iter().map(|n| n.to_string()).collect()),
                log: RefCell::new(Vec::new()),
                stop_fails: None,
                start_fails: None,
            }
        }
        fn log(&self) -> Vec<String> {
            self.log.borrow().clone()
        }
    }

    impl ServiceControl for FakeServices {
        fn is_running(&self, name: &str) -> io::Result<bool> {
            Ok(self.running.borrow().contains(name))
        }
        fn stop(&self, name: &str) -> io::Result<()> {
            self.log.borrow_mut().push(format!("stop {name}"));
            if let Some((failing, kind)) = self.stop_fails
                && failing == name
            {
                return Err(io::Error::new(kind, "no"));
            }
            self.running.borrow_mut().remove(name);
            Ok(())
        }
        fn start(&self, name: &str) -> io::Result<()> {
            self.log.borrow_mut().push(format!("start {name}"));
            if self.start_fails == Some(name) {
                return Err(io::Error::other("will not start"));
            }
            self.running.borrow_mut().insert(name.to_string());
            Ok(())
        }
    }

    fn update_cache_catalog(dir: &TempDir) -> Catalog {
        catalog(
            dir.path(),
            &[],
            json!([rule_with(
                "r",
                glob(r"%ROOT%\cache\**"),
                json!({"requires_stopped_services": ["wuauserv", "bits"]})
            )]),
        )
    }

    #[test]
    fn services_are_stopped_for_the_clean_and_started_again_in_reverse() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        dir.write("cache/b.bin", 10);
        let services = FakeServices::with_running(&["wuauserv", "bits"]);
        let report = scan_and_clean(
            &dir,
            &update_cache_catalog(&dir),
            Knobs {
                services: Some(&services),
                ..Knobs::default()
            },
        );
        assert_eq!(report.count(|s| *s == Status::Cleaned), 2);
        assert!(!dir.path().join("cache/a.bin").exists());
        assert_eq!(
            services.log(),
            ["stop wuauserv", "stop bits", "start bits", "start wuauserv"],
            "stopped once for two items, restored last-stopped first"
        );
        assert!(report.services_not_restarted.is_empty());
    }

    #[test]
    fn services_that_were_not_running_are_left_alone() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let services = FakeServices::with_running(&["bits"]);
        scan_and_clean(
            &dir,
            &update_cache_catalog(&dir),
            Knobs {
                services: Some(&services),
                ..Knobs::default()
            },
        );
        assert_eq!(services.log(), ["stop bits", "start bits"]);
    }

    #[test]
    fn a_dry_run_and_an_empty_scan_touch_no_services() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let services = FakeServices::with_running(&["wuauserv", "bits"]);
        let report = scan_and_clean(
            &dir,
            &update_cache_catalog(&dir),
            Knobs {
                dry_run: true,
                services: Some(&services),
                ..Knobs::default()
            },
        );
        assert_eq!(*only_status(&report), Status::DryRun);
        assert!(services.log().is_empty());
        assert!(dir.path().join("cache/a.bin").exists());

        let other = TempDir::new();
        let report = scan_and_clean(
            &other,
            &update_cache_catalog(&other),
            Knobs {
                services: Some(&services),
                ..Knobs::default()
            },
        );
        assert!(report.outcomes.is_empty());
        assert!(
            services.log().is_empty(),
            "nothing to clean, nothing stopped"
        );
    }

    #[test]
    fn a_service_that_will_not_stop_holds_the_rule_back_and_the_others_restart() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let mut services = FakeServices::with_running(&["wuauserv", "bits"]);
        services.stop_fails = Some(("bits", io::ErrorKind::Other));
        let report = scan_and_clean(
            &dir,
            &update_cache_catalog(&dir),
            Knobs {
                services: Some(&services),
                ..Knobs::default()
            },
        );
        assert!(matches!(
            only_status(&report),
            Status::Refused(Refusal::ServiceStopFailed { service, .. }) if service == "bits"
        ));
        assert!(
            dir.path().join("cache/a.bin").exists(),
            "nothing was deleted"
        );
        assert_eq!(
            services.log(),
            ["stop wuauserv", "stop bits", "start bits", "start wuauserv"]
        );
    }

    #[test]
    fn without_administrator_rights_a_stop_failure_asks_for_elevation() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let mut services = FakeServices::with_running(&["wuauserv"]);
        services.stop_fails = Some(("wuauserv", io::ErrorKind::PermissionDenied));
        let report = scan_and_clean(
            &dir,
            &update_cache_catalog(&dir),
            Knobs {
                services: Some(&services),
                ..Knobs::default()
            },
        );
        assert_eq!(
            *only_status(&report),
            Status::Failed(FailureKind::PermissionDenied)
        );
        assert_eq!(report.needs_elevation().len(), 1);
    }

    #[test]
    fn a_service_that_will_not_restart_is_reported() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let mut services = FakeServices::with_running(&["wuauserv", "bits"]);
        services.start_fails = Some("bits");
        let report = scan_and_clean(
            &dir,
            &update_cache_catalog(&dir),
            Knobs {
                services: Some(&services),
                ..Knobs::default()
            },
        );
        assert_eq!(report.services_not_restarted, ["bits"]);
    }

    #[test]
    fn services_restart_even_if_the_clean_itself_unwinds() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let cat = update_cache_catalog(&dir);
        let services = FakeServices::with_running(&["wuauserv", "bits"]);
        let exploding = |_: &Progress| panic!("the progress callback blew up");
        let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
            scan_and_clean(
                &dir,
                &cat,
                Knobs {
                    services: Some(&services),
                    progress: Some(&exploding),
                    ..Knobs::default()
                },
            )
        }));
        assert!(outcome.is_err(), "the panic escapes the clean");
        assert_eq!(
            services.log(),
            ["stop wuauserv", "stop bits", "start bits", "start wuauserv"]
        );
    }

    #[test]
    fn rules_that_need_a_service_stopped_are_held_back() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule_with(
                "r",
                glob(r"%ROOT%\cache\**"),
                json!({"requires_stopped_services": ["wuauserv"]})
            )]),
        );
        let report = scan_and_clean(&dir, &cat, Knobs::default());
        assert_eq!(
            *only_status(&report),
            Status::Refused(Refusal::NeedsServiceStop(vec!["wuauserv".to_string()]))
        );
        assert!(dir.path().join("cache/a.bin").exists());
    }

    #[test]
    fn something_modified_since_the_scan_is_kept_for_rules_with_a_minimum_age() {
        let dir = TempDir::new();
        let old = dir.write("cache/old.bin", 10);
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
                json!({"type":"glob","path":r"%ROOT%\cache\**","min_age_hours":24})
            )]),
        );
        let items = selected_items(&scan_all(&dir, &cat));
        assert_eq!(items.len(), 1, "old enough at scan time");
        // The file is used again between the scan and the clean.
        std::fs::write(&old, b"fresh").expect("touch");
        let report = clean_items(&dir, &cat, &items, Knobs::default());
        assert_eq!(*only_status(&report), Status::Refused(Refusal::TooRecent));
        assert!(old.exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_link_in_the_path_is_refused_and_its_target_is_untouched() {
        let dir = TempDir::new();
        let precious = dir.write("outside/precious.bin", 1000);
        dir.write("real/cache/a.bin", 10);
        std::fs::create_dir_all(dir.path().join("cache")).expect("mkdir");
        make_junction(
            &dir.path().join("cache").join("j"),
            &dir.path().join("outside"),
        );
        make_junction(&dir.path().join("via"), &dir.path().join("real"));
        let cat = catalog(
            dir.path(),
            &[],
            json!([
                rule("r", glob(r"%ROOT%\cache\**")),
                rule("v", glob(r"%ROOT%\via\cache\**")),
            ]),
        );
        let items = vec![
            // The item itself is a junction.
            manual("r", dir.path().join("cache/j")),
            // A junction earlier in the path.
            manual("v", dir.path().join("via/cache/a.bin")),
        ];
        let report = clean_items(&dir, &cat, &items, Knobs::default());
        assert!(matches!(
            report.outcomes[0].status,
            Status::Refused(Refusal::LinkInPath(_))
        ));
        assert!(matches!(
            report.outcomes[1].status,
            Status::Refused(Refusal::LinkInPath(_))
        ));
        assert!(precious.exists());
        assert!(dir.path().join("real/cache/a.bin").exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_file_gives_a_partial_result_not_a_failure_of_the_run() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new();
        let locked = dir.write("cache/tree/locked.bin", 10);
        dir.write("cache/tree/free.bin", 20);
        dir.write("cache/other.bin", 5);
        let _handle = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .expect("open exclusively");
        let report = scan_and_clean(&dir, &cache_catalog(&dir), Knobs::default());
        let tree = report
            .outcomes
            .iter()
            .find(|o| o.path.ends_with("tree"))
            .expect("tree outcome");
        assert_eq!(tree.status, Status::Partial);
        assert_eq!(tree.failures[0].kind, FailureKind::InUse);
        assert_eq!(tree.freed, 20);
        assert_eq!(
            report.count(|s| *s == Status::Cleaned),
            1,
            "other.bin still cleaned"
        );
        assert!(locked.exists());
    }

    #[test]
    fn cancelling_before_the_run_leaves_everything_in_place() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        dir.write("cache/b.bin", 10);
        let cat = cache_catalog(&dir);
        let items = selected_items(&scan_all(&dir, &cat));
        let env = dir.env();
        let cancel = AtomicBool::new(true);
        let report = clean(
            &cat,
            &items,
            &CleanOptions::new(&env, &none_running, &cancel),
        );
        assert!(report.cancelled);
        assert_eq!(report.count(|s| *s == Status::Cancelled), 2);
        assert!(dir.path().join("cache/a.bin").exists() && dir.path().join("cache/b.bin").exists());
    }

    #[test]
    fn progress_is_reported_after_each_item() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        dir.write("cache/b.bin", 20);
        let seen = RefCell::new(Vec::new());
        let record = |p: &Progress| {
            seen.borrow_mut()
                .push((p.items_done, p.items_total, p.bytes_freed))
        };
        scan_and_clean(
            &dir,
            &cache_catalog(&dir),
            Knobs {
                progress: Some(&record),
                ..Knobs::default()
            },
        );
        let seen = seen.into_inner();
        assert_eq!(seen.len(), 2);
        assert_eq!((seen[1].0, seen[1].1, seen[1].2), (2, 2, 30));
    }

    #[test]
    fn rules_that_want_the_recycle_bin_need_a_recycler() {
        let dir = TempDir::new();
        dir.write("cache/a.bin", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule_with(
                "r",
                glob(r"%ROOT%\cache\**"),
                json!({"delete_mode": "recycle"})
            )]),
        );
        let report = scan_and_clean(&dir, &cat, Knobs::default());
        assert_eq!(
            *only_status(&report),
            Status::Refused(Refusal::RecycleUnavailable)
        );
        assert!(dir.path().join("cache/a.bin").exists());

        let recycled = RefCell::new(Vec::new());
        let recycler = |p: &Path| {
            recycled.borrow_mut().push(p.to_path_buf());
            Ok(())
        };
        let report = scan_and_clean(
            &dir,
            &cat,
            Knobs {
                recycle: Some(&recycler),
                ..Knobs::default()
            },
        );
        assert_eq!(*only_status(&report), Status::Cleaned);
        assert_eq!(recycled.borrow().len(), 1);
    }

    #[test]
    fn a_panic_while_handling_one_item_does_not_stop_the_others() {
        let dir = TempDir::new();
        dir.write("cache/boom.bin", 10);
        dir.write("cache/fine.bin", 10);
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule_with(
                "r",
                glob(r"%ROOT%\cache\**"),
                json!({"delete_mode": "recycle"})
            )]),
        );
        let recycler = |p: &Path| {
            if p.ends_with("boom.bin") {
                panic!("simulated bug in the recycler");
            }
            Ok(())
        };
        let report = scan_and_clean(
            &dir,
            &cat,
            Knobs {
                recycle: Some(&recycler),
                ..Knobs::default()
            },
        );
        let boom = report
            .outcomes
            .iter()
            .find(|o| o.path.ends_with("boom.bin"))
            .expect("boom");
        let fine = report
            .outcomes
            .iter()
            .find(|o| o.path.ends_with("fine.bin"))
            .expect("fine");
        assert!(
            matches!(&boom.status, Status::Failed(FailureKind::Panicked(m)) if m.contains("simulated"))
        );
        assert_eq!(fine.status, Status::Cleaned);
    }

    #[test]
    fn an_unusable_pattern_is_refused_with_the_reason() {
        let dir = TempDir::new();
        let cat = catalog(
            dir.path(),
            &[],
            json!([rule("r", glob(r"%UNSET_VARIABLE%\x\**"))]),
        );
        let items = vec![manual("r", dir.path().join("x/a.bin"))];
        let report = clean_items(&dir, &cat, &items, Knobs::default());
        assert!(matches!(
            only_status(&report),
            Status::Refused(Refusal::BadPattern(_))
        ));
    }

    #[test]
    fn needs_elevation_lists_access_denied_outcomes() {
        let mut report = CleanReport::default();
        let mut denied = ItemOutcome::new(
            &manual("r", PathBuf::from("a")),
            Status::Failed(FailureKind::PermissionDenied),
        );
        denied.freed = 0;
        let fine = ItemOutcome::new(&manual("r", PathBuf::from("b")), Status::Cleaned);
        report.outcomes = vec![denied, fine];
        assert_eq!(report.needs_elevation().len(), 1);
    }

    fn rust_rule() -> serde_json::Value {
        rule(
            "rust",
            json!({
                "type": "project_output", "under": "%ROOT%", "folder": "target",
                "beside": ["Cargo.toml"], "inside": ["CACHEDIR.TAG"],
            }),
        )
    }

    fn rust_project(dir: &TempDir, at: &str) -> PathBuf {
        dir.write(&format!("{at}/Cargo.toml"), 1);
        dir.write(&format!("{at}/target/CACHEDIR.TAG"), 10);
        dir.write(&format!("{at}/target/debug/app.exe"), 1000);
        dir.path().join(at).join("target")
    }

    #[test]
    fn a_project_build_folder_is_removed_whole_and_the_project_kept() {
        let dir = TempDir::new();
        let target = rust_project(&dir, "repos/app");
        let source = dir.write("repos/app/src/main.rs", 5);
        let cat = catalog(dir.path(), &[], json!([rust_rule()]));
        let report = scan_and_clean(&dir, &cat, Knobs::default());
        assert_eq!(*only_status(&report), Status::Cleaned);
        assert_eq!(report.freed(), 1010);
        assert!(!target.exists());
        assert!(source.exists());
        assert!(dir.path().join(r"repos\app\Cargo.toml").exists());
    }

    #[test]
    fn a_project_build_folder_that_lost_its_proof_since_the_scan_is_refused() {
        let dir = TempDir::new();
        let target = rust_project(&dir, "repos/app");
        let cat = catalog(dir.path(), &[], json!([rust_rule()]));
        let items = selected_items(&scan_all(&dir, &cat));
        assert_eq!(items.len(), 1);
        std::fs::rename(
            dir.path().join(r"repos\app\Cargo.toml"),
            dir.path().join(r"repos\app\moved.toml"),
        )
        .expect("rename");
        let report = clean_items(&dir, &cat, &items, Knobs::default());
        assert_eq!(
            *only_status(&report),
            Status::Refused(Refusal::NotCoveredByRule)
        );
        assert!(target.exists());
    }

    #[test]
    fn a_folder_the_project_walk_would_never_reach_is_refused() {
        let dir = TempDir::new();
        let hidden = rust_project(&dir, ".cache/app");
        let outside = TempDir::new();
        let elsewhere = rust_project(&outside, "app");
        let cat = catalog(dir.path(), &[], json!([rust_rule()]));
        let report = clean_items(
            &dir,
            &cat,
            &[
                manual("rust", hidden.clone()),
                manual("rust", elsewhere.clone()),
            ],
            Knobs::default(),
        );
        let statuses: Vec<&Status> = report.outcomes.iter().map(|o| &o.status).collect();
        assert_eq!(
            statuses,
            [
                &Status::Refused(Refusal::NotCoveredByRule),
                &Status::Refused(Refusal::NotCoveredByRule)
            ]
        );
        assert!(hidden.exists() && elsewhere.exists());
    }

    #[test]
    fn a_glob_that_holds_a_folder_back_does_not_outvote_a_project_target() {
        let project = json!({
            "type": "project_output", "under": "%ROOT%", "folder": "target",
            "beside": ["Cargo.toml"], "inside": ["CACHEDIR.TAG"],
        });
        let glob = json!({
            "type": "glob", "path": r"%ROOT%\repos\app\target",
            "contents_only": false, "min_age_hours": 720,
        });
        for targets in [json!([glob, project]), json!([project, glob])] {
            let dir = TempDir::new();
            let target = rust_project(&dir, "repos/app");
            let mut both = rust_rule();
            both["targets"] = targets.clone();
            let cat = catalog(dir.path(), &[], json!([both]));
            let report = scan_and_clean(&dir, &cat, Knobs::default());
            assert_eq!(*only_status(&report), Status::Cleaned, "{targets}");
            assert!(!target.exists(), "{targets}");
        }
    }

    #[test]
    fn a_name_every_covering_target_excludes_is_refused() {
        let covering: Vec<(&[String], u64)> = vec![];
        assert_eq!(pick_cover(&covering, Path::new(r"C:\a\b")), None);
        let skip_b = ["b".to_string()];
        let keep_all: [String; 0] = [];
        let only_excluding = [(&skip_b[..], 0)];
        assert_eq!(
            pick_cover(&only_excluding, Path::new(r"C:\a\b")),
            Some((&skip_b[..], 0)),
            "the excluding target is kept so Clean says why"
        );
        let mixed = [(&skip_b[..], 0), (&keep_all[..], 5), (&keep_all[..], 3)];
        assert_eq!(
            pick_cover(&mixed, Path::new(r"C:\a\b")),
            Some((&keep_all[..], 3))
        );
    }

    #[test]
    fn what_any_of_a_rules_project_targets_offers_can_be_cleaned() {
        let dir = TempDir::new();
        let target = rust_project(&dir, "repos/app");
        let project = |min_age_hours: u64| {
            json!({
                "type": "project_output", "under": "%ROOT%", "folder": "target",
                "beside": ["Cargo.toml"], "inside": ["CACHEDIR.TAG"],
                "min_age_hours": min_age_hours,
            })
        };
        // The first target holds the fresh folder back; the second offers it.
        let mut two = rust_rule();
        two["targets"] = json!([project(720), project(0)]);
        let cat = catalog(dir.path(), &[], json!([two]));
        let report = scan_and_clean(&dir, &cat, Knobs::default());
        assert_eq!(*only_status(&report), Status::Cleaned);
        assert!(!target.exists());
    }

    #[test]
    fn a_project_rule_with_an_unset_variable_says_so() {
        let dir = TempDir::new();
        let target = rust_project(&dir, "repos/app");
        let bad = rule(
            "rust",
            json!({
                "type": "project_output", "under": "%NOPE%", "folder": "target",
                "beside": ["Cargo.toml"],
            }),
        );
        let cat = catalog(dir.path(), &[], json!([bad]));
        let report = clean_items(
            &dir,
            &cat,
            &[manual("rust", target.clone())],
            Knobs::default(),
        );
        assert!(matches!(
            only_status(&report),
            Status::Refused(Refusal::BadPattern(_))
        ));
        assert!(target.exists());
    }
}
