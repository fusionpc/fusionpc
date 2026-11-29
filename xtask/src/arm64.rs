//! `cargo xtask arm64`: checks that the whole workspace builds for Windows on Arm
//! (`aarch64-pc-windows-msvc`). It needs that Rust target; if it is not installed the task says so
//! and how to add it, and exits with an error so it is never mistaken for a pass.
//!
//! `cargo check` is used on purpose: it needs no Arm linker, so any Windows PC with the Rust
//! target can run it. Running the result needs an Arm PC, which CI provides.

use std::path::Path;
use std::process::{Command, ExitCode};

const TARGET: &str = "aarch64-pc-windows-msvc";

pub fn run(root: &Path) -> ExitCode {
    let installed = Command::new("rustc")
        .args(["--print", "target-libdir", "--target", TARGET])
        .output()
        .ok()
        .and_then(|out| {
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        })
        .is_some_and(|dir| {
            Path::new(&dir).join("..").join("lib").exists() || Path::new(&dir).exists()
        });
    if !installed {
        eprintln!("arm64: the Rust target {TARGET} is not installed.");
        eprintln!("  With rustup: rustup target add {TARGET}");
        return ExitCode::FAILURE;
    }
    let status = Command::new("cargo")
        .args(["check", "--workspace", "--all-targets", "--target", TARGET])
        .current_dir(root)
        .status();
    match status {
        Ok(s) if s.success() => {
            println!("arm64: the workspace builds for {TARGET}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("arm64: the workspace does not build for {TARGET}");
            ExitCode::FAILURE
        }
    }
}
