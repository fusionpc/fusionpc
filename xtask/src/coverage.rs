//! `cargo xtask coverage [--html]`: runs the workspace tests with coverage instrumentation
//! (cargo-llvm-cov) and writes an LCOV report to `target/coverage/lcov.info`, the file SonarQube and
//! other coverage tools read. `--html` also writes a browsable report to `target/coverage/html`.
//!
//! It is not part of the gate: an instrumented build recompiles the whole workspace, so it runs on
//! its own here and as a separate CI job. The xtask crate itself is left out, since it is
//! developer tooling and not the product.

use std::path::Path;
use std::process::{Command, ExitCode};

/// Where the LCOV report is written, relative to the workspace root.
pub const LCOV: &str = "target/coverage/lcov.info";

pub fn run(root: &Path, args: &[String]) -> ExitCode {
    let html = args.iter().any(|a| a == "--html");
    if !installed(root, &["llvm-cov", "--version"]) {
        eprintln!("coverage: cargo-llvm-cov is not installed. Install it with:");
        eprintln!("  cargo install cargo-llvm-cov --locked");
        eprintln!(
            "It also needs llvm-cov and llvm-profdata matching rustc: the llvm-tools-preview component \
             (rustup component add llvm-tools-preview), or the LLVM_COV and LLVM_PROFDATA variables \
             naming those two programs."
        );
        return ExitCode::FAILURE;
    }
    if let Err(why) = std::fs::create_dir_all(root.join("target/coverage")) {
        eprintln!("coverage: cannot create target/coverage: {why}");
        return ExitCode::FAILURE;
    }

    // Start from clean profiles, so the report covers only this run.
    if !cargo(root, &["llvm-cov", "clean", "--workspace"]) {
        eprintln!("coverage: cargo llvm-cov clean failed");
        return ExitCode::FAILURE;
    }

    // Every test binary runs even after one fails, as in the gate.
    let nextest = installed(root, &["nextest", "--version"]);
    let mut test = vec!["llvm-cov"];
    if nextest {
        test.extend(["nextest", "--no-fail-fast"]);
    } else {
        test.push("--no-fail-fast");
    }
    test.extend([
        "--workspace",
        "--exclude",
        "xtask",
        "--lcov",
        "--output-path",
        LCOV,
    ]);
    println!("\n==> instrumented tests");
    let tests_passed = cargo(root, &test);

    // The summary (and the HTML report) are read from the profiles the run above left behind.
    println!("\n==> coverage summary");
    let summary = cargo(root, &["llvm-cov", "report", "--summary-only"]);
    let html_ok = !html
        || cargo(
            root,
            &[
                "llvm-cov",
                "report",
                "--html",
                "--output-dir",
                "target/coverage",
            ],
        );

    if !tests_passed {
        eprintln!("coverage: some tests failed, so the report is incomplete");
        return ExitCode::FAILURE;
    }
    if !summary || !html_ok {
        eprintln!("coverage: the report could not be written");
        return ExitCode::FAILURE;
    }
    println!("\ncoverage: LCOV report in {LCOV}");
    if html {
        println!("coverage: HTML report in target/coverage/html/index.html");
    }
    ExitCode::SUCCESS
}

fn installed(root: &Path, args: &[&str]) -> bool {
    Command::new("cargo")
        .args(args)
        .current_dir(root)
        .output()
        .is_ok_and(|o| o.status.success())
}

fn cargo(root: &Path, args: &[&str]) -> bool {
    Command::new("cargo")
        .args(args)
        .current_dir(root)
        .status()
        .is_ok_and(|s| s.success())
}
