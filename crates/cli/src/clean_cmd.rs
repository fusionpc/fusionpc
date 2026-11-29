//! `fusionpc-cli clean`: scan, review, confirm, then clean.
//!
//! The flow is built so that what you are asked to confirm is what will happen:
//!
//! 1. Scan, and pick the items (the preselected rules, or the rules named with `--rule`).
//! 2. Run the cleaner in **dry-run mode**. It applies every safety check and deletes nothing, so
//!    the review shows exactly which items would be cleaned and which are held back, and why. The
//!    command rules (DISM, Disk Cleanup, `powercfg`, the Recycle Bin, ...) are planned the same way.
//! 3. Show the review. With `--dry-run` (or `--json` without `--force`) stop here.
//! 4. Otherwise ask `[y/N]` (default No), or skip the prompt with `--force`. Without a terminal
//!    and without `--force`, refuse: a script must opt in explicitly.
//! 5. Clean the approved items for real. The cleaner checks the filesystem again just before each
//!    delete, so an item can still be refused if something changed since the review. Then the
//!    command rules run, planned again so the checks are fresh; rules that change system state get
//!    a restore point first unless `--no-restore-point` was given.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use fusionpc_core::catalog::Target;
use fusionpc_core::clean::{
    CleanItem, CleanOptions, CleanReport, Progress, Status, clean, selected_items,
};
use fusionpc_core::commands::{CommandOptions, CommandOutcome, CommandStatus, plan_commands};
use fusionpc_core::execute::{ExecuteOptions, RestorePoint, RunOutcome, RunStatus, execute_plans};
use fusionpc_core::process::{SystemRunner, SystemServices, running_processes};
use fusionpc_core::{Catalog, ScanOptions, ScanReport, scan, system_env};

use crate::exclude_cmd;
use crate::format::{
    command_refusal_text, failure_text, group_counts, human, plural, refusal_text,
};

#[derive(clap::Args)]
pub struct CleanArgs {
    /// Path to a cleanup catalog file (default: the one built into FusionPC).
    #[arg(long)]
    pub catalog: Option<PathBuf>,
    /// Check everything and show what would happen, but delete nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Skip the confirmation prompt. Required when not running in a terminal.
    #[arg(long)]
    pub force: bool,
    /// Print the result as JSON. Without --force this is a dry run.
    #[arg(long)]
    pub json: bool,
    /// Clean only this rule (repeatable), including rules that are not preselected.
    #[arg(long = "rule", value_name = "ID")]
    pub rules: Vec<String>,
    /// Never touch this path, anything inside it, or any folder that contains it (repeatable).
    /// Added to the exclusions saved with `fusionpc-cli exclude add`.
    #[arg(long = "exclude", value_name = "PATH")]
    pub exclude: Vec<PathBuf>,
    /// Allow rules marked high risk.
    #[arg(long)]
    pub confirm_high_risk: bool,
    /// Do not create a system restore point before rules that change system state. By default
    /// such a rule is not run if the restore point cannot be created.
    #[arg(long)]
    pub no_restore_point: bool,
    /// List the files in each rule, not just totals.
    #[arg(long, short)]
    pub verbose: bool,
    /// Where this run was started, for the history (`cli`, or `care` for scheduled care).
    #[arg(skip = "cli")]
    pub source: &'static str,
    /// Only FusionPC's own rules, without the person's (scheduled care run as administrator).
    #[arg(skip)]
    pub builtin_only: bool,
}

pub enum Failure {
    /// The command line asked for something we refuse to do or do not understand.
    Usage(String),
    Error(String),
}

pub enum Exit {
    Success,
    /// Some items could not be cleaned completely.
    SomeFailed,
}

pub fn run(args: &CleanArgs) -> Result<Exit, Failure> {
    let catalog = if args.builtin_only {
        crate::rules_cmd::load_builtin_catalog()
    } else {
        crate::rules_cmd::load_catalog(args.catalog.as_deref())
    }
    .map_err(Failure::Error)?;
    let exclusions = all_exclusions(&args.exclude)?;
    let elevated = fusionpc_win::is_elevated();

    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    // `--json` alone never deletes: it is for looking, like --dry-run.
    let dry = args.dry_run || (args.json && !args.force);
    if !dry && !args.force && !interactive {
        return Err(Failure::Usage(
            "refusing to delete without a confirmation. Run in a terminal, or pass --force to skip \
             the prompt (--dry-run previews without deleting)."
                .to_string(),
        ));
    }

    let scanned = scan(
        &catalog,
        &ScanOptions {
            env: &system_env,
            now: SystemTime::now(),
            exclusions: &exclusions,
        },
    );
    let items = select_items(&catalog, &scanned, &args.rules)?;
    // Ctrl+C stops the clean between items instead of killing the program part-way through one.
    static CANCEL: AtomicBool = AtomicBool::new(false);
    fusionpc_win::cancel_on_ctrl_c(&CANCEL);
    let cancel = &CANCEL;
    let preview = run_cleaner(&catalog, &items, args, &exclusions, true, cancel, None);
    let plans = plan_selected_commands(&catalog, args, elevated);

    if dry {
        if args.json {
            print_json(&scanned, true, &preview, &plans, &[])?;
        } else {
            print_review(&catalog, &preview, &plans, elevated, args.verbose, true);
        }
        return Ok(Exit::Success);
    }

    if !args.json {
        print_review(&catalog, &preview, &plans, elevated, args.verbose, false);
    }
    // Only what the dry run approved goes forward. The cleaner still re-checks each item.
    let approved: Vec<CleanItem> = items
        .iter()
        .zip(&preview.outcomes)
        .filter(|(_, outcome)| outcome.status == Status::DryRun)
        .map(|(item, _)| item.clone())
        .collect();
    let approved_bytes: u64 = approved.iter().map(|i| i.size).sum();
    let runnable = plans
        .iter()
        .filter(|p| matches!(p.status, CommandStatus::WouldRun(_)))
        .count();

    if approved.is_empty() && runnable == 0 && !args.json {
        println!("\nNothing to clean.");
        // A scheduled run is still kept, so Activity shows that care ran and found nothing.
        if args.source == "care" {
            record_run(
                &fusionpc_core::clean::CleanReport::default(),
                &[],
                args.source,
            );
        }
        return Ok(Exit::Success);
    }
    if !args.force {
        let prompt = confirmation_prompt(approved_bytes, approved.len(), runnable);
        let yes = confirm(&mut io::stdin().lock(), &mut io::stdout().lock(), &prompt)
            .map_err(|e| Failure::Error(e.to_string()))?;
        if !yes {
            println!("Nothing was changed.");
            return Ok(Exit::Success);
        }
    }

    let show_progress = io::stderr().is_terminal() && !args.json;
    let progress = |p: &Progress| {
        eprint!(
            "\r  {}/{} items, {} freed   ",
            p.items_done,
            p.items_total,
            human(p.bytes_freed)
        );
    };
    let progress_ref: Option<&dyn Fn(&Progress)> =
        if show_progress { Some(&progress) } else { None };
    let report = run_cleaner(
        &catalog,
        &approved,
        args,
        &exclusions,
        false,
        cancel,
        progress_ref,
    );
    if show_progress && !approved.is_empty() {
        eprintln!();
    }

    // Planned again, so the checks (programs running, rights) are as fresh as the clean itself.
    let plans = plan_selected_commands(&catalog, args, fusionpc_win::is_elevated());
    let runs = run_commands(&plans, args, cancel, show_progress);
    record_run(&report, &runs, args.source);

    if args.json {
        print_json(&scanned, false, &report, &plans, &runs)?;
    } else {
        print_summary(&report, &runs);
    }
    let failed = report.count(|s| matches!(s, Status::Failed(_) | Status::Partial)) > 0
        || !report.services_not_restarted.is_empty()
        || runs.iter().any(|r| {
            matches!(
                r.status,
                RunStatus::Failed(_) | RunStatus::RestorePointFailed(_)
            )
        });
    Ok(if failed {
        Exit::SomeFailed
    } else {
        Exit::Success
    })
}

/// Adds this run to the cleaning history. A history that cannot be written never fails the clean.
fn record_run(report: &fusionpc_core::clean::CleanReport, runs: &[RunOutcome], source: &str) {
    let Some(path) = fusionpc_core::runlog::default_path() else {
        return;
    };
    let run = fusionpc_core::runlog::from_report(report, runs, source, SystemTime::now());
    if let Err(e) = fusionpc_core::runlog::append(&path, &run) {
        eprintln!("fusionpc: could not save the cleaning history: {e}");
    }
}

fn confirmation_prompt(bytes: u64, items: usize, commands: usize) -> String {
    let mut parts = Vec::new();
    if items > 0 {
        parts.push(format!(
            "permanently delete {} in {}",
            human(bytes),
            plural(items, "item", "items")
        ));
    }
    if commands > 0 {
        parts.push(format!(
            "run {}",
            plural(commands, "command rule", "command rules")
        ));
    }
    let text = parts.join(" and ");
    let mut chars = text.chars();
    let sentence = chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect::<String>())
        .unwrap_or_default();
    format!("\n{sentence}?")
}

/// The saved exclusions followed by `--exclude`, each made absolute. A saved file that cannot be
/// read stops the run: running without the exclusions the person asked for would be worse.
fn all_exclusions(extra: &[PathBuf]) -> Result<Vec<PathBuf>, Failure> {
    let saved = exclude_cmd::saved().map_err(Failure::Error)?;
    fusionpc_core::exclusions::combined(&saved, extra)
        .map_err(|e| Failure::Usage(format!("cannot use --exclude: {e}")))
}

/// The items to clean: the preselected rules, or every item of the rules named with `--rule`.
fn select_items(
    catalog: &Catalog,
    report: &ScanReport,
    only_rules: &[String],
) -> Result<Vec<CleanItem>, Failure> {
    if only_rules.is_empty() {
        return Ok(selected_items(report));
    }
    for id in only_rules {
        if !catalog.rules.iter().any(|r| r.id == *id) {
            return Err(Failure::Usage(format!(
                "unknown rule id {id:?}; run `fusionpc-cli scan` to see the rule ids"
            )));
        }
    }
    Ok(report
        .rules
        .iter()
        .filter(|rule| only_rules.contains(&rule.rule_id))
        .flat_map(|rule| {
            rule.items.iter().map(|item| CleanItem {
                rule_id: rule.rule_id.clone(),
                path: item.path.clone(),
                size: item.size,
            })
        })
        .collect())
}

/// Rules with a command or Recycle Bin target that were asked for: named with `--rule`, or
/// preselected.
fn command_rule_ids(catalog: &Catalog, only_rules: &[String]) -> Vec<String> {
    catalog
        .rules
        .iter()
        .filter(|rule| {
            rule.targets
                .iter()
                .any(|t| matches!(t, Target::Command { .. } | Target::RecycleBin))
        })
        .filter(|rule| {
            if only_rules.is_empty() {
                rule.default_selected
            } else {
                only_rules.contains(&rule.id)
            }
        })
        .map(|rule| rule.id.clone())
        .collect()
}

fn plan_selected_commands(
    catalog: &Catalog,
    args: &CleanArgs,
    elevated: Option<bool>,
) -> Vec<CommandOutcome> {
    let ids = command_rule_ids(catalog, &args.rules);
    plan_commands(
        catalog,
        &ids,
        &CommandOptions {
            env: &system_env,
            running: &running_processes,
            confirm_high_risk: args.confirm_high_risk,
            elevated,
        },
    )
}

fn run_commands(
    plans: &[CommandOutcome],
    args: &CleanArgs,
    cancel: &AtomicBool,
    show_progress: bool,
) -> Vec<RunOutcome> {
    let runner = SystemRunner { env: &system_env };
    let on_start = |rule: &str| eprintln!("  running {rule}...");
    let empty_bin = fusionpc_win::empty_recycle_bin;
    let opts = ExecuteOptions {
        empty_recycle_bin: Some(&empty_bin),
        restore_point: if args.no_restore_point {
            RestorePoint::Skip
        } else {
            RestorePoint::Create
        },
        on_start: show_progress.then_some(&on_start as &dyn Fn(&str)),
        ..ExecuteOptions::new(&runner, &system_env, cancel)
    };
    execute_plans(plans, &opts)
}

fn run_cleaner(
    catalog: &Catalog,
    items: &[CleanItem],
    args: &CleanArgs,
    exclusions: &[PathBuf],
    dry_run: bool,
    cancel: &AtomicBool,
    progress: Option<&dyn Fn(&Progress)>,
) -> CleanReport {
    // The runner only starts allowlisted programs under %SystemRoot%; see `fusionpc_core::process`.
    let runner = SystemRunner { env: &system_env };
    let services = SystemServices::new(&runner, &system_env);
    let recycle = |path: &Path| fusionpc_core::audit::recycle(path);
    let opts = CleanOptions {
        dry_run,
        confirm_high_risk: args.confirm_high_risk,
        exclusions,
        progress,
        services: Some(&services),
        recycle: Some(&recycle),
        ..CleanOptions::new(&system_env, &running_processes, cancel)
    };
    clean(catalog, items, &opts)
}

/// Asks `prompt [y/N]`. Only `y` or `yes` means yes; anything else, an empty line or the end of
/// input means no.
pub fn confirm(
    input: &mut impl BufRead,
    output: &mut impl Write,
    prompt: &str,
) -> io::Result<bool> {
    write!(output, "{prompt} [y/N] ")?;
    output.flush()?;
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        return Ok(false);
    }
    Ok(matches!(line.trim().to_lowercase().as_str(), "y" | "yes"))
}

fn print_json(
    scanned: &ScanReport,
    dry_run: bool,
    report: &CleanReport,
    plans: &[CommandOutcome],
    runs: &[RunOutcome],
) -> Result<(), Failure> {
    let value = serde_json::json!({
        "dry_run": dry_run,
        "scan_total_bytes": scanned.total_size(),
        "clean": report,
        "commands": plans,
        "commands_run": runs,
        "not_sized": scanned.pending_actions,
    });
    let text = serde_json::to_string_pretty(&value).map_err(|e| Failure::Error(e.to_string()))?;
    println!("{text}");
    Ok(())
}

/// What the dry run found: what would be cleaned, what is held back and why, and the commands.
fn print_review(
    catalog: &Catalog,
    preview: &CleanReport,
    plans: &[CommandOutcome],
    elevated: Option<bool>,
    verbose: bool,
    dry: bool,
) {
    let mut rows: Vec<(&str, u64, usize)> = Vec::new();
    for outcome in preview
        .outcomes
        .iter()
        .filter(|o| o.status == Status::DryRun)
    {
        match rows
            .iter_mut()
            .find(|(rule, _, _)| *rule == outcome.rule_id)
        {
            Some(row) => {
                row.1 += outcome.freed;
                row.2 += 1;
            }
            None => rows.push((outcome.rule_id.as_str(), outcome.freed, 1)),
        }
    }
    rows.sort_by_key(|row| std::cmp::Reverse(row.1));

    if rows.is_empty() {
        println!("Nothing would be cleaned.");
    } else if dry {
        println!("Would clean (a dry run: nothing is deleted):");
    } else {
        println!("Ready to clean:");
    }
    for (rule, bytes, count) in &rows {
        println!("{:>10}  {:>6} items  {rule}", human(*bytes), count);
        if verbose {
            for outcome in preview
                .outcomes
                .iter()
                .filter(|o| o.status == Status::DryRun && o.rule_id == *rule)
                .take(10)
            {
                println!("{:>14}  {}", human(outcome.freed), outcome.path.display());
            }
        }
    }
    let total: u64 = rows.iter().map(|row| row.1).sum();
    if !rows.is_empty() {
        println!("{:>10}  total", human(total));
    }

    let held = group_counts(preview.outcomes.iter().filter_map(|o| match &o.status {
        Status::Refused(why) => Some((o.rule_id.as_str(), refusal_text(why))),
        Status::Failed(kind) => Some((o.rule_id.as_str(), failure_text(kind))),
        _ => None,
    }));
    if !held.is_empty() {
        println!("\nHeld back:");
        for (rule, why, count) in held {
            println!("  {count:>4}  {rule}: {why}");
        }
    }

    if !plans.is_empty() {
        if dry {
            println!("\nCommands (a dry run: none are run):");
        } else {
            println!("\nCommands to run after the files:");
        }
        for outcome in plans {
            match &outcome.status {
                CommandStatus::WouldRun(plan) => {
                    let mut notes = Vec::new();
                    if plan.requires_elevation {
                        notes.push("needs administrator");
                    }
                    if plan.needs_restore_point {
                        notes.push("create a restore point first");
                    }
                    let notes = if notes.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", notes.join(", "))
                    };
                    for command in &plan.commands {
                        println!("  {}: {}{notes}", outcome.rule_id, command.display());
                    }
                    if plan.empty_recycle_bin {
                        println!(
                            "  {}: empty the Recycle Bin{}{notes}",
                            outcome.rule_id,
                            recycle_bin_size()
                        );
                    }
                }
                CommandStatus::Refused(why) => println!(
                    "  {}: held back: {}",
                    outcome.rule_id,
                    command_refusal_text(why)
                ),
            }
        }
    }

    if elevated == Some(false) {
        let needing = rules_needing_administrator(catalog, preview, plans);
        if needing > 0 {
            println!(
                "\nFusionPC is not running as administrator, so {} will fail or be held back. \
                 Run it from an administrator terminal to include them.",
                plural(needing, "rule", "rules")
            );
        }
    }
}

/// How many of the rules in this run need administrator rights.
fn rules_needing_administrator(
    catalog: &Catalog,
    preview: &CleanReport,
    plans: &[CommandOutcome],
) -> usize {
    let mut ids: Vec<&str> = preview
        .outcomes
        .iter()
        .map(|o| o.rule_id.as_str())
        .chain(plans.iter().map(|p| p.rule_id.as_str()))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .filter(|id| {
            catalog
                .rules
                .iter()
                .any(|rule| rule.id == *id && rule.requires_elevation)
        })
        .count()
}

/// " (1.2 GB in 40 items)", or nothing if Windows will not say.
fn recycle_bin_size() -> String {
    match fusionpc_win::recycle_bin_info() {
        Ok(info) => format!(
            " ({} in {})",
            human(info.bytes),
            plural(
                usize::try_from(info.items).unwrap_or(usize::MAX),
                "item",
                "items"
            )
        ),
        Err(_) => String::new(),
    }
}

/// The result of a real run.
fn print_summary(report: &CleanReport, runs: &[RunOutcome]) {
    let cleaned = report.count(|s| *s == Status::Cleaned);
    println!(
        "\nFreed {} from {}.",
        human(report.freed()),
        plural(cleaned, "item", "items")
    );

    let partial = report.count(|s| *s == Status::Partial);
    let failed = report.count(|s| matches!(s, Status::Failed(_)));
    if partial + failed > 0 {
        println!(
            "\nNot everything could be removed ({} partly, {} not at all):",
            partial, failed
        );
        let reasons = group_counts(report.outcomes.iter().flat_map(|o| {
            let statuses = match &o.status {
                Status::Failed(kind) => vec![(o.rule_id.as_str(), failure_text(kind))],
                _ => Vec::new(),
            };
            statuses.into_iter().chain(
                o.failures
                    .iter()
                    .map(|f| (o.rule_id.as_str(), failure_text(&f.kind))),
            )
        }));
        for (rule, why, count) in reasons {
            println!("  {count:>4}  {rule}: {why}");
        }
    }
    let elevated = report.needs_elevation().len();
    if elevated > 0 {
        println!(
            "\n{} need administrator rights. Run FusionPC as administrator and try again.",
            plural(elevated, "item", "items")
        );
    }
    let held = group_counts(report.outcomes.iter().filter_map(|o| match &o.status {
        Status::Refused(why) => Some((o.rule_id.as_str(), refusal_text(why))),
        _ => None,
    }));
    if !held.is_empty() {
        println!("\nHeld back at the last check:");
        for (rule, why, count) in held {
            println!("  {count:>4}  {rule}: {why}");
        }
    }
    if !report.services_not_restarted.is_empty() {
        println!(
            "\nThese services were stopped for the clean and could not be started again: {}. \
             Restart your PC, or start them from an administrator terminal (`net start <name>`).",
            report.services_not_restarted.join(", ")
        );
    }
    if report.cancelled {
        println!("\nCancelled before finishing.");
    }
    print_command_results(runs);
}

fn print_command_results(runs: &[RunOutcome]) {
    if runs.is_empty() {
        return;
    }
    println!("\nCommands:");
    for run in runs {
        let rule = &run.rule_id;
        match &run.status {
            RunStatus::Succeeded => println!("  {rule}: done"),
            RunStatus::Failed(why) => println!("  {rule}: failed: {why}"),
            RunStatus::RestorePointFailed(why) => {
                println!("  {rule}: not run: {why} Use --no-restore-point to run it without one.")
            }
            RunStatus::Cancelled => println!("  {rule}: not run (cancelled)"),
            RunStatus::NotPlanned(why) => {
                println!("  {rule}: held back: {}", command_refusal_text(why))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn ask(input: &str) -> (bool, String) {
        let mut out = Vec::new();
        let yes =
            confirm(&mut Cursor::new(input.as_bytes()), &mut out, "Delete?").expect("confirm");
        (yes, String::from_utf8(out).expect("utf8"))
    }

    #[test]
    fn the_prompt_defaults_to_no() {
        assert!(!ask("\n").0, "empty line");
        assert!(!ask("").0, "end of input");
        assert!(!ask("n\n").0);
        assert!(!ask("no\n").0);
        assert!(!ask("yep\n").0);
        assert!(!ask("y y\n").0);
        assert!(!ask("sure\n").0);
    }

    #[test]
    fn only_y_or_yes_confirms() {
        assert!(ask("y\n").0);
        assert!(ask("Y\n").0);
        assert!(ask("yes\n").0);
        assert!(ask("  YES  \n").0);
    }

    #[test]
    fn the_prompt_shows_the_default() {
        assert_eq!(ask("n\n").1, "Delete? [y/N] ");
    }

    fn catalog() -> Catalog {
        let text = serde_json::json!({
            "version": 1,
            "protected_paths": [r"C:\Windows\System32"],
            "rules": [
                rule("files", serde_json::json!({"type": "glob", "path": r"C:\x\**"}), true),
                rule("cmd-on", serde_json::json!({"type": "command", "command": ["powercfg.exe", "/hibernate", "off"]}), true),
                rule("cmd-off", serde_json::json!({"type": "command", "command": ["powercfg.exe", "/hibernate", "on"]}), false),
            ],
        })
        .to_string();
        Catalog::from_json(&text).expect("valid catalog")
    }

    fn rule(id: &str, target: serde_json::Value, selected: bool) -> serde_json::Value {
        serde_json::json!({
            "id": id, "name": id, "category": "system-temp", "description": "d",
            "risk": "safe", "default_selected": selected, "scope": "user",
            "regenerates": true, "source": "windows-convention", "verified": false,
            "targets": [target],
        })
    }

    #[test]
    fn command_rules_are_the_preselected_ones_unless_named() {
        let cat = catalog();
        assert_eq!(command_rule_ids(&cat, &[]), ["cmd-on"]);
        assert_eq!(
            command_rule_ids(&cat, &["cmd-off".to_string()]),
            ["cmd-off"]
        );
        assert!(command_rule_ids(&cat, &["files".to_string()]).is_empty());
    }

    #[test]
    fn an_unknown_rule_id_is_a_usage_error() {
        let cat = catalog();
        let report = ScanReport::default();
        match select_items(&cat, &report, &["nope".to_string()]) {
            Err(Failure::Usage(message)) => assert!(message.contains("nope"), "{message}"),
            other => panic!("expected a usage error, got {}", other.is_ok()),
        }
    }

    #[test]
    fn relative_exclusions_become_absolute() {
        let made = fusionpc_core::exclusions::combined(&[], &[PathBuf::from("some/dir")])
            .expect("absolute");
        assert!(made[0].is_absolute());
    }

    #[test]
    fn the_recycle_bin_rule_counts_as_a_command_rule() {
        let text = serde_json::json!({
            "version": 1,
            "protected_paths": [r"C:\Windows\System32"],
            "rules": [
                rule("bin", serde_json::json!({"type": "recycle_bin"}), true),
                rule("files", serde_json::json!({"type": "glob", "path": r"C:\x\**"}), true),
            ],
        })
        .to_string();
        let cat = Catalog::from_json(&text).expect("valid catalog");
        assert_eq!(command_rule_ids(&cat, &[]), ["bin"]);
    }

    #[test]
    fn the_prompt_names_what_will_happen() {
        assert_eq!(
            confirmation_prompt(2048, 3, 0),
            "\nPermanently delete 2.0 KB in 3 items?"
        );
        assert_eq!(confirmation_prompt(0, 0, 1), "\nRun 1 command rule?");
        assert_eq!(
            confirmation_prompt(1024, 1, 2),
            "\nPermanently delete 1.0 KB in 1 item and run 2 command rules?"
        );
    }
}
