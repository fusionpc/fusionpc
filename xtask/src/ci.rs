//! `cargo xtask ci`: the checks a commit must pass, in the order that fails fastest.

use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::Instant;

enum Outcome {
    Passed,
    Failed,
    Skipped(&'static str),
}

type Result3<'a> = (&'a str, Outcome, f32);

pub fn run(root: &Path, args: &[String]) -> ExitCode {
    let keep_going = args.iter().any(|a| a == "--keep-going");
    let mut results: Vec<Result3<'_>> = Vec::new();

    // cargo-nextest runs the tests in parallel processes when it is installed (it does not run
    // doctests, so those follow on their own); otherwise `cargo test` runs both.
    let nextest = Command::new("cargo")
        .args(["nextest", "--version"])
        .current_dir(root)
        .output()
        .is_ok_and(|o| o.status.success());
    let tests: Vec<&str> = if nextest {
        vec!["nextest", "run", "--workspace", "--no-fail-fast"]
    } else {
        // Every test binary runs even after one fails, so one CI run shows every failure.
        vec!["test", "--workspace", "--no-fail-fast"]
    };
    let steps: [(&str, Vec<&str>); 3] = [
        ("format", vec!["fmt", "--all", "--", "--check"]),
        (
            "clippy",
            vec![
                "clippy",
                "--workspace",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        ),
        ("tests", tests),
    ];
    for (name, cargo_args) in steps {
        if stop(&results, keep_going) {
            break;
        }
        results.push(timed(name, || cargo(root, &cargo_args)));
    }
    if nextest && !stop(&results, keep_going) {
        results.push(timed("doctests", || {
            cargo(root, &["test", "--workspace", "--doc"])
        }));
    }
    if !stop(&results, keep_going) {
        results.push(timed("layers", || {
            if super::layers::run(root) == ExitCode::SUCCESS {
                Outcome::Passed
            } else {
                Outcome::Failed
            }
        }));
    }
    if !stop(&results, keep_going) {
        results.push(timed("dependency policy", || deny(root)));
    }
    if !stop(&results, keep_going) {
        results.push(timed("dependency list", || {
            if super::notices::run(root, &["--check".to_string()]) == ExitCode::SUCCESS {
                Outcome::Passed
            } else {
                Outcome::Failed
            }
        }));
    }
    if !stop(&results, keep_going) {
        results.push(timed("assets", || {
            if super::assets::run(root, &[]) == ExitCode::SUCCESS {
                Outcome::Passed
            } else {
                Outcome::Failed
            }
        }));
    }

    println!("\nci summary");
    let mut failed = false;
    for (name, outcome, seconds) in &results {
        let mark = match outcome {
            Outcome::Passed => "ok     ".to_string(),
            Outcome::Failed => {
                failed = true;
                "FAILED ".to_string()
            }
            Outcome::Skipped(why) => format!("skipped ({why}) "),
        };
        println!("  {mark} {name} ({seconds:.0}s)");
    }
    if failed {
        ExitCode::FAILURE
    } else {
        println!("all checks passed");
        ExitCode::SUCCESS
    }
}

/// Stop after the first failure unless `--keep-going`.
fn stop(results: &[Result3<'_>], keep_going: bool) -> bool {
    !keep_going && results.iter().any(|(_, o, _)| matches!(o, Outcome::Failed))
}

fn timed(name: &str, step: impl FnOnce() -> Outcome) -> Result3<'_> {
    println!("\n==> {name}");
    let start = Instant::now();
    let outcome = step();
    (name, outcome, start.elapsed().as_secs_f32())
}

fn cargo(root: &Path, args: &[&str]) -> Outcome {
    match Command::new("cargo").args(args).current_dir(root).status() {
        Ok(status) if status.success() => Outcome::Passed,
        _ => Outcome::Failed,
    }
}

/// `cargo deny` is a separate install; without it the step is skipped, loudly, not silently passed.
fn deny(root: &Path) -> Outcome {
    let installed = Command::new("cargo")
        .args(["deny", "--version"])
        .current_dir(root)
        .output()
        .is_ok_and(|o| o.status.success());
    if !installed {
        println!("cargo-deny is not installed (cargo install cargo-deny); skipping");
        return Outcome::Skipped("cargo-deny not installed");
    }
    cargo(root, &["deny", "check"])
}
