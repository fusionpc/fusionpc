//! `cargo xtask fuzz [--cases N]`: the hostile-input property tests of the parsers (catalog,
//! exclusions, undo files, settings, registry backups, driver output, dates, uninstall command
//! lines; `crates/core/tests/parsers.rs` and `properties.rs`) with many more cases than the gate
//! runs, in release mode. Proptest keeps every failure it finds in a `.proptest-regressions` file
//! beside the test; commit it with the fix, so the case is tried on every run from then on.

use std::path::Path;
use std::process::{Command, ExitCode};

/// The gate runs proptest's default of 256 cases; this runs this many by default.
const CASES: u32 = 100_000;

pub fn run(root: &Path, args: &[String]) -> ExitCode {
    let cases = args
        .iter()
        .position(|a| a == "--cases")
        .and_then(|i| args.get(i + 1))
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap_or(CASES);
    println!("fuzz: {cases} cases for each property of the parsers and the path rules");
    let status = Command::new("cargo")
        .args([
            "test",
            "--release",
            "-p",
            "fusionpc-core",
            "--test",
            "parsers",
            "--test",
            "properties",
        ])
        .env("PROPTEST_CASES", cases.to_string())
        .current_dir(root)
        .status();
    match status {
        Ok(status) if status.success() => {
            println!("fuzz: nothing found");
            ExitCode::SUCCESS
        }
        Ok(_) => {
            eprintln!(
                "fuzz: a property failed. Proptest saved the case in crates/core/tests/*.proptest-regressions; turn it into a fix and keep the file."
            );
            ExitCode::FAILURE
        }
        Err(why) => {
            eprintln!("fuzz: cargo could not start: {why}");
            ExitCode::FAILURE
        }
    }
}
