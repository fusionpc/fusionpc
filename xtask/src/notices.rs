//! `cargo xtask notices [--check]`: writes `docs/dependencies.md`, the list of every crate that is
//! linked into the shipped programs (`fusionpc` and `fusionpc-cli`) with its version and licence,
//! and `THIRD-PARTY-LICENSES.txt`, the licence files each of those crates publishes, which go into
//! every package. `--check` fails if either checked-in file is out of date, and either mode fails if
//! a shipped crate has a licence outside the allowed permissive set (the same policy as
//! `deny.toml`) or publishes no licence file.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::Value;

const SHIPPED: [&str; 2] = ["fusionpc-app", "fusionpc-cli"];

/// Licence names (as SPDX terms) FusionPC accepts, matching `deny.toml`.
const ALLOWED: [&str; 11] = [
    "MIT",
    "MIT-0",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "Unicode-3.0",
    "BSL-1.0",
    "CC0-1.0",
];

pub fn run(root: &Path, args: &[String]) -> ExitCode {
    let check = args.iter().any(|a| a == "--check");
    let (list, licences) = match render(root) {
        Ok(texts) => texts,
        Err(why) => {
            eprintln!("notices: {why}");
            return ExitCode::FAILURE;
        }
    };
    let mut failed = false;
    for (relative, text) in [
        ("docs/dependencies.md", list),
        ("THIRD-PARTY-LICENSES.txt", licences),
    ] {
        let path = root.join(relative);
        if check {
            let on_disk = std::fs::read_to_string(&path)
                .unwrap_or_default()
                .replace("\r\n", "\n");
            if on_disk == text {
                println!("notices: {relative} is up to date");
            } else {
                eprintln!("notices: {relative} is out of date; run `cargo xtask notices`");
                failed = true;
            }
        } else if let Err(e) = std::fs::write(&path, text) {
            eprintln!("notices: cannot write {}: {e}", path.display());
            failed = true;
        } else {
            println!("wrote {}", path.display());
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Whether a file name is one a crate uses for its licence or notices (`LICENSE-MIT`,
/// `license-apache-2.0`, `COPYING`, `NOTICE`, `UNLICENSE`...).
fn is_licence_file(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "LICENSE",
        "LICENCE",
        "COPYING",
        "COPYRIGHT",
        "NOTICE",
        "UNLICENSE",
    ]
    .iter()
    .any(|start| upper.starts_with(start))
        && !upper.ends_with(".RS")
}

/// The licence files of the crate whose `Cargo.toml` is at `manifest`: those beside it, or, for a
/// crate inside a repository that keeps them at its top (the `windows-rs` crates from git), the
/// nearest folder above that has them, up to the repository's top. Sorted by file name.
fn licence_files(manifest: &Path) -> Vec<PathBuf> {
    let mut folder = manifest.parent();
    for _ in 0..4 {
        let Some(dir) = folder else { break };
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_file() && is_licence_file(&e.file_name().to_string_lossy()))
            .map(|e| e.path())
            .collect();
        if !found.is_empty() {
            found.sort();
            return found;
        }
        if dir.join(".git").exists() {
            break;
        }
        folder = dir.parent();
    }
    Vec::new()
}

/// A licence expression is fine if every alternative of every `OR` has at least one allowed term:
/// `MIT OR Apache-2.0` passes, `GPL-3.0` does not.
fn acceptable(expression: &str) -> bool {
    // Older crates write `MIT/Apache-2.0`, which means the same as `MIT OR Apache-2.0`.
    expression
        .replace('/', " OR ")
        .replace(['(', ')'], " ")
        .split(" OR ")
        .any(|alternative| {
            alternative
                .split(" AND ")
                .all(|term| ALLOWED.contains(&term.trim()))
        })
}

/// The licence files kept in `licences/<repository name>/` for crates whose package has none
/// (`licences/README.md` says where each came from). Sorted by file name.
fn kept_licences(root: &Path, repository: &str) -> Vec<PathBuf> {
    let Some(name) = repository_name(repository) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = std::fs::read_dir(root.join("licences").join(name))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found
}

/// The repository's own name from its URL, also when the URL points into a folder of it
/// (`https://github.com/emilk/egui/tree/main/crates/eframe` is `egui`).
fn repository_name(repository: &str) -> Option<&str> {
    let path = repository
        .split_once("://")
        .map_or(repository, |(_, rest)| rest);
    let mut parts = path.trim_end_matches('/').split('/');
    let _host = parts.next();
    let _owner = parts.next();
    parts
        .next()
        .map(|n| n.trim_end_matches(".git"))
        .filter(|n| !n.is_empty() && !n.contains(".."))
}

fn render(root: &Path) -> Result<(String, String), String> {
    let out = Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            "x86_64-pc-windows-msvc",
        ])
        .current_dir(root)
        .output()
        .map_err(|e| format!("cannot run cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let meta: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;

    let packages = meta["packages"].as_array().ok_or("no packages")?;
    let by_id: HashMap<&str, &Value> = packages
        .iter()
        .filter_map(|p| Some((p["id"].as_str()?, p)))
        .collect();
    let nodes: HashMap<&str, &Value> = meta["resolve"]["nodes"]
        .as_array()
        .ok_or("no resolve graph")?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();

    let mut stack: Vec<&str> = packages
        .iter()
        .filter(|p| SHIPPED.contains(&p["name"].as_str().unwrap_or("")))
        .filter_map(|p| p["id"].as_str())
        .collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(id) else { continue };
        for dep in node["deps"].as_array().into_iter().flatten() {
            let normal = dep["dep_kinds"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k["kind"].is_null()));
            if normal && let Some(dep_id) = dep["pkg"].as_str() {
                stack.push(dep_id);
            }
        }
    }

    let mut rows: BTreeMap<(String, String), (String, bool)> = BTreeMap::new();
    // Each distinct licence text once, with the crates that publish it.
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut unlicensed = Vec::new();
    let mut bad = Vec::new();
    for id in seen {
        let Some(p) = by_id.get(id) else { continue };
        let name = p["name"].as_str().unwrap_or("?").to_string();
        if name.starts_with("fusionpc") {
            continue;
        }
        let version = p["version"].as_str().unwrap_or("?").to_string();
        let license = p["license"].as_str().unwrap_or("(none)").to_string();
        let ok = acceptable(&license);
        if !ok {
            bad.push(format!("{name} {version}: {license}"));
        }
        let mut files = licence_files(Path::new(p["manifest_path"].as_str().unwrap_or("")));
        if files.is_empty() {
            files = kept_licences(root, p["repository"].as_str().unwrap_or(""));
        }
        if files.is_empty() {
            unlicensed.push(format!("{name} {version}"));
        }
        for file in files {
            let body = std::fs::read_to_string(&file)
                .map_err(|e| format!("cannot read {}: {e}", file.display()))?
                .replace("\r\n", "\n");
            texts
                .entry(body.trim_end().to_string())
                .or_default()
                .insert(format!("{name} {version}"));
        }
        rows.insert((name, version), (license, ok));
    }
    if !bad.is_empty() {
        return Err(format!(
            "licences outside the allowed set:\n  {}",
            bad.join("\n  ")
        ));
    }
    if !unlicensed.is_empty() {
        return Err(format!(
            "these crates publish no licence file to ship with the programs:\n  {}",
            unlicensed.join("\n  ")
        ));
    }

    let mut text = String::from(
        "# Dependencies\n\n<!-- Generated by `cargo xtask notices` from Cargo.lock. Do not edit by hand. -->\n\nEvery crate linked into the shipped programs (the app and the command line) for Windows, with its licence. All are permissive (see `deny.toml`). Fonts, icons and artwork are listed in `THIRD-PARTY-NOTICES.md`.\n\n",
    );
    text.push_str(&format!(
        "{} crates.\n\n| Crate | Version | Licence |\n| --- | --- | --- |\n",
        rows.len()
    ));
    for ((name, version), (license, _)) in &rows {
        text.push_str(&format!("| {name} | {version} | {license} |\n"));
    }

    let mut licences = String::from(
        "Third-party licences\n\nFusionPC (the app and the command line) is built from the crates below. Their licences\nrequire their copyright notices and licence texts to go with the programs. Each text is\nfollowed by the crates it applies to. Generated by `cargo xtask notices` from Cargo.lock.\n",
    );
    for (body, crates) in &texts {
        licences.push_str(&format!(
            "\n{}\nFor: {}\n{}\n\n{body}\n",
            "=".repeat(78),
            crates.iter().cloned().collect::<Vec<_>>().join(", "),
            "-".repeat(78)
        ));
    }
    Ok((text, licences))
}

#[cfg(test)]
mod tests {
    use super::{acceptable, is_licence_file, repository_name};

    #[test]
    fn a_repository_is_named_also_from_a_folder_url() {
        assert_eq!(
            repository_name("https://github.com/emilk/egui"),
            Some("egui")
        );
        assert_eq!(
            repository_name("https://github.com/emilk/egui/tree/main/crates/eframe"),
            Some("egui")
        );
        assert_eq!(
            repository_name("https://github.com/gfx-rs/rspirv.git/"),
            Some("rspirv")
        );
        assert_eq!(repository_name("https://github.com/owner"), None);
        assert_eq!(repository_name(""), None);
    }

    #[test]
    fn licence_files_are_found_by_name() {
        for name in [
            "LICENSE",
            "LICENSE-MIT",
            "license-apache-2.0",
            "LICENCE.txt",
            "COPYING",
            "NOTICE",
            "UNLICENSE",
        ] {
            assert!(is_licence_file(name), "{name}");
        }
        for name in ["Cargo.toml", "README.md", "license.rs", "src"] {
            assert!(!is_licence_file(name), "{name}");
        }
    }

    #[test]
    fn permissive_expressions_pass_and_copyleft_ones_do_not() {
        assert!(acceptable("MIT"));
        assert!(acceptable("MIT OR Apache-2.0"));
        assert!(acceptable("(MIT OR Apache-2.0) AND Unicode-3.0"));
        assert!(acceptable("Apache-2.0 WITH LLVM-exception"));
        assert!(!acceptable("GPL-3.0-or-later"));
        assert!(!acceptable("MIT AND GPL-2.0"));
        assert!(acceptable("GPL-2.0 OR MIT"));
        assert!(acceptable("MIT/Apache-2.0"));
        assert!(!acceptable("(none)"));
    }
}
