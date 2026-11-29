//! `cargo xtask version`: the release version, kept in one place (`[workspace.package] version` in
//! the root `Cargo.toml`).
//!
//! - `version` prints it;
//! - `version set 0.2.0` (or `0.2.0-rc.1`) writes it and refreshes `Cargo.lock`, which records the
//!   workspace crates' versions too. The release workflow uses it for a test run's version override.

use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode};

pub fn run(root: &Path, args: &[String]) -> ExitCode {
    let manifest = root.join("Cargo.toml");
    let text = match fs::read_to_string(&manifest) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("version: cannot read {}: {e}", manifest.display());
            return ExitCode::FAILURE;
        }
    };
    match args {
        [] => match current(&text) {
            Some(version) => {
                println!("{version}");
                ExitCode::SUCCESS
            }
            None => {
                eprintln!("version: no `version` in [workspace.package] of Cargo.toml");
                ExitCode::FAILURE
            }
        },
        [set, version] if set == "set" => {
            if !valid(version) {
                eprintln!(
                    "version: {version:?} is not a version like 1.2.3 or 1.2.3-rc.1 (no leading v)"
                );
                return ExitCode::from(2);
            }
            let Some(updated) = with_version(&text, version) else {
                eprintln!("version: no `version` in [workspace.package] of Cargo.toml");
                return ExitCode::FAILURE;
            };
            if let Err(e) = fs::write(&manifest, updated) {
                eprintln!("version: cannot write {}: {e}", manifest.display());
                return ExitCode::FAILURE;
            }
            // Only the workspace's own entries change in Cargo.lock; nothing is fetched.
            let refreshed = Command::new("cargo")
                .args(["update", "--workspace", "--offline"])
                .current_dir(root)
                .status();
            match refreshed {
                Ok(status) if status.success() => {
                    println!("version: {version}");
                    ExitCode::SUCCESS
                }
                _ => {
                    eprintln!(
                        "version: Cargo.toml says {version}, but `cargo update --workspace --offline` failed"
                    );
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("usage: cargo xtask version [set <version>]");
            ExitCode::from(2)
        }
    }
}

/// Where the `version = "..."` line of `[workspace.package]` is: the byte range of the quoted value.
fn version_value(text: &str) -> Option<(usize, usize)> {
    let mut in_section = false;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_section = trimmed == "[workspace.package]";
        } else if in_section
            && let Some(rest) = trimmed.strip_prefix("version")
            && let Some(value) = rest.trim_start().strip_prefix('=')
        {
            let value = value.trim();
            if value.len() >= 2 && value.starts_with('"') && value[1..].contains('"') {
                let open = offset + line.find('"')?;
                let close = open + 1 + line[open - offset + 1..].find('"')?;
                return Some((open + 1, close));
            }
            return None;
        }
        offset += line.len();
    }
    None
}

fn current(text: &str) -> Option<&str> {
    let (start, end) = version_value(text)?;
    text.get(start..end)
}

fn with_version(text: &str, version: &str) -> Option<String> {
    let (start, end) = version_value(text)?;
    Some(format!(
        "{}{version}{}",
        text.get(..start)?,
        text.get(end..)?
    ))
}

/// `MAJOR.MINOR.PATCH`, optionally followed by `-` and dot-separated letters, digits and hyphens.
fn valid(version: &str) -> bool {
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let numbers: Vec<&str> = core.split('.').collect();
    let numbers_ok = numbers.len() == 3
        && numbers.iter().all(|n| {
            !n.is_empty()
                && n.len() <= 9
                && n.bytes().all(|b| b.is_ascii_digit())
                && (n.len() == 1 || !n.starts_with('0'))
        });
    let pre_ok = pre.is_none_or(|pre| {
        !pre.is_empty()
            && pre.len() <= 40
            && pre.split('.').all(|part| {
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
    });
    numbers_ok && pre_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "[workspace]\nmembers = [\"a\"]\n\n[workspace.package]\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[package]\nversion = \"9.9.9\"\n";

    #[test]
    fn reads_the_workspace_version_not_another_section_s() {
        assert_eq!(current(MANIFEST), Some("0.1.0"));
    }

    #[test]
    fn sets_only_the_workspace_version() {
        let updated = with_version(MANIFEST, "0.2.0-rc.1").expect("found");
        assert_eq!(current(&updated), Some("0.2.0-rc.1"));
        assert!(
            updated.contains("[package]\nversion = \"9.9.9\""),
            "{updated}"
        );
        assert_eq!(
            updated.len(),
            MANIFEST.len() + "0.2.0-rc.1".len() - "0.1.0".len()
        );
    }

    #[test]
    fn no_workspace_version_is_none() {
        assert_eq!(current("[package]\nversion = \"1.0.0\"\n"), None);
        assert_eq!(
            with_version("[workspace.package]\nedition = \"2024\"\n", "1.0.0"),
            None
        );
    }

    #[test]
    fn accepts_plain_and_pre_release_versions_only() {
        for good in ["0.1.0", "1.20.3", "0.2.0-rc.1", "1.0.0-beta-2"] {
            assert!(valid(good), "{good}");
        }
        for bad in [
            "",
            "v0.1.0",
            "0.1",
            "0.1.0.0",
            "01.2.3",
            "1.2.3-",
            "1.2.3-rc..1",
            "1.2.3+build",
            "1.2.3-rc 1",
            "1.2.x",
        ] {
            assert!(!valid(bad), "{bad}");
        }
    }

    #[test]
    fn the_real_manifest_has_a_valid_version() {
        let text = fs::read_to_string(crate::workspace_root().join("Cargo.toml")).expect("read");
        assert!(current(&text).is_some_and(valid));
    }
}
