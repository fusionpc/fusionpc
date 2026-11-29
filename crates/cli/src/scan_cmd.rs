//! `fusionpc-cli scan`: a read-only report of what could be cleaned.

use std::path::Path;
use std::time::SystemTime;

use fusionpc_core::{ScanOptions, ScanReport, scan, system_env};

use crate::exclude_cmd;
use crate::format::{group_counts, human, skip_detail, skip_kind};

pub fn run(catalog_path: Option<&Path>, json: bool, verbose: bool) -> Result<(), String> {
    let catalog = crate::rules_cmd::load_catalog(catalog_path)?;
    let exclusions = exclude_cmd::saved()?;
    let report = scan(
        &catalog,
        &ScanOptions {
            env: &system_env,
            now: SystemTime::now(),
            exclusions: &exclusions,
        },
    );
    if json {
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        println!("{text}");
    } else {
        print_report(&report, verbose);
    }
    Ok(())
}

fn print_report(report: &ScanReport, verbose: bool) {
    let mut rows: Vec<_> = report
        .rules
        .iter()
        .filter(|r| !r.items.is_empty())
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.total_size));
    for rule in &rows {
        println!(
            "{:>10}  {:>6} items  {}",
            human(rule.total_size),
            rule.items.len(),
            rule.rule_id
        );
        if verbose {
            for item in rule.items.iter().take(10) {
                println!("{:>14}  {}", human(item.size), item.path.display());
            }
        }
    }
    println!(
        "\n{:>10}  total reclaimable (nothing was deleted)",
        human(report.total_size())
    );

    if !report.pending_actions.is_empty() {
        println!("\nNot sized by the scan (commands; see `fusionpc-cli clean --dry-run`):");
        for action in &report.pending_actions {
            println!("  {}: {}", action.rule_id, action.description);
        }
    }
    if !report.skipped.is_empty() {
        println!("\nSkipped (use --verbose to list paths):");
        if verbose {
            for skip in &report.skipped {
                let path = skip
                    .path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                println!("    {}: {} {path}", skip.rule_id, skip_detail(&skip.reason));
            }
        }
        let groups = group_counts(
            report
                .skipped
                .iter()
                .map(|s| (s.rule_id.as_str(), skip_kind(&s.reason))),
        );
        for (rule, why, count) in groups {
            println!("  {count:>4}  {rule}: {why}");
        }
    }
}
