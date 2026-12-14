//! Developer tasks, run with `cargo xtask <task>`.
//!
//! - `ci`: every check a commit must pass (format, clippy, tests, layers, dependency policy, assets).
//! - `layers`: no crate depends on a layer above it or, below the app, on the UI toolkit.
//! - `assets`: every bundled asset file must be named in `THIRD-PARTY-NOTICES.md`.
//! - `guide`: write `docs/guide.md` from the built-in guide.
//! - `notices`: the list of shipped crates and licences; `package`: a portable zip with checksums.
//! - `arm64`: check that the workspace builds for Windows on Arm.
//! - `coverage`: the tests with coverage instrumentation, as an LCOV report for SonarQube.
//! - `version`: print or set the release version (`[workspace.package]` in `Cargo.toml`).
//!
//! This is developer tooling, not the product, so it may start programs directly; the "one door"
//! rule in `clippy.toml` is for the cleaner.
#![allow(clippy::disallowed_methods)]

mod arm64;
mod assets;
mod ci;
mod cli_reference;
mod coverage;
mod fuzz;
mod guide;
mod layers;
mod notices;
mod package;
mod version;

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let task = args.next().unwrap_or_default();
    let rest: Vec<String> = args.collect();
    let root = workspace_root();
    match task.as_str() {
        "ci" => ci::run(&root, &rest),
        "assets" => assets::run(&root, &rest),
        "guide" => guide::run(&root),
        "layers" => layers::run(&root),
        "cli-reference" => cli_reference::run(&root),
        "notices" => notices::run(&root, &rest),
        "package" => package::run(&root, &rest),
        "arm64" => arm64::run(&root),
        "fuzz" => fuzz::run(&root, &rest),
        "coverage" => coverage::run(&root, &rest),
        "version" => version::run(&root, &rest),
        _ => {
            eprintln!(
                "usage: cargo xtask <ci | assets | layers | guide | cli-reference | notices | package | arm64 | fuzz | coverage | version>"
            );
            eprintln!(
                "  ci [--keep-going]   format, clippy, tests, layers, dependency policy, assets"
            );
            eprintln!(
                "  layers              check that no crate depends on a layer above it or on the UI toolkit"
            );
            eprintln!(
                "  assets [--write]    check that every asset file is listed in THIRD-PARTY-NOTICES.md and hashed in assets.sha256 (--write updates the hashes)"
            );
            eprintln!("  guide               write docs/guide.md from the built-in guide");
            eprintln!(
                "  notices [--check]   write or check docs/dependencies.md (shipped crates and licences)"
            );
            eprintln!(
                "  package [--target T] build release programs and a portable zip with checksums in dist/"
            );
            eprintln!("  arm64               check that the workspace builds for Windows on Arm");
            eprintln!();
            eprintln!(
                "  fuzz [--cases N]    the parsers' hostile-input properties with many more cases (default 100,000)"
            );
            eprintln!(
                "  coverage [--html]   the tests with coverage instrumentation; LCOV report in target/coverage/lcov.info"
            );
            eprintln!(
                "  version [set V]     print the release version, or set it (1.2.3 or 1.2.3-rc.1) in Cargo.toml and Cargo.lock"
            );
            ExitCode::from(2)
        }
    }
}

/// The repository root (the parent of this crate's folder).
fn workspace_root() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest.parent().map_or(manifest.clone(), PathBuf::from)
}
