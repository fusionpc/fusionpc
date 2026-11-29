//! Every file under an `assets` folder must be named in `THIRD-PARTY-NOTICES.md`, so nothing is
//! bundled without its author and licence being written down.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub fn run(root: &Path, args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "--write") {
        return match write_hashes(root) {
            Ok(count) => {
                println!("assets: wrote the hashes of {count} files to {HASHES}");
                ExitCode::SUCCESS
            }
            Err(why) => {
                eprintln!("assets: {why}");
                ExitCode::FAILURE
            }
        };
    }
    let listed = match check(root) {
        Ok(missing) if missing.is_empty() => true,
        Ok(missing) => {
            eprintln!("assets: these files are not named in THIRD-PARTY-NOTICES.md:");
            for path in missing {
                eprintln!("  {path}");
            }
            eprintln!(
                "Add a line saying where each came from and its licence (or, for our own work, that it is original)."
            );
            false
        }
        Err(why) => {
            eprintln!("assets: {why}");
            false
        }
    };
    let hashed = match hash_problems(root) {
        Ok(problems) if problems.is_empty() => true,
        Ok(problems) => {
            eprintln!("assets: {HASHES} does not match the bundled files:");
            for problem in problems {
                eprintln!("  {problem}");
            }
            eprintln!(
                "If the change is meant (and THIRD-PARTY-NOTICES.md still says where each file is from), run `cargo xtask assets --write`."
            );
            false
        }
        Err(why) => {
            eprintln!("assets: {why}");
            false
        }
    };
    if listed && hashed {
        println!(
            "assets: every bundled file is listed in THIRD-PARTY-NOTICES.md, with its hash in {HASHES}"
        );
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// The SHA-256 of every bundled file, one `<hash>  <path>` line each, so a file cannot change
/// without a deliberate `cargo xtask assets --write` that a reviewer sees.
pub const HASHES: &str = "assets.sha256";

/// Every bundled file, as repository-relative paths with `/` separators, sorted.
fn bundled(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(root.join("crates")) {
        for entry in entries.flatten() {
            collect(&entry.path().join("assets"), &mut files);
        }
    }
    let mut relative: Vec<String> = files
        .iter()
        .filter_map(|f| f.strip_prefix(root).ok())
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    relative.sort();
    relative
}

fn sha256_of(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn write_hashes(root: &Path) -> Result<usize, String> {
    let files = bundled(root);
    let mut text = String::new();
    for file in &files {
        text.push_str(&format!("{}  {file}\n", sha256_of(&root.join(file))?));
    }
    fs::write(root.join(HASHES), text).map_err(|e| format!("cannot write {HASHES}: {e}"))?;
    Ok(files.len())
}

fn hash_problems(root: &Path) -> Result<Vec<String>, String> {
    let text =
        fs::read_to_string(root.join(HASHES)).map_err(|e| format!("cannot read {HASHES}: {e}"))?;
    let actual: Vec<(String, String)> = bundled(root)
        .into_iter()
        .map(|file| sha256_of(&root.join(&file)).map(|hash| (file, hash)))
        .collect::<Result<_, _>>()?;
    Ok(compare_hashes(&actual, &text))
}

/// What differs between the files' real hashes and the list: a file not listed, a changed file,
/// and a listed file that is gone.
pub fn compare_hashes(actual: &[(String, String)], listed: &str) -> Vec<String> {
    let listed: std::collections::BTreeMap<&str, &str> = listed
        .lines()
        .filter_map(|line| {
            line.split_once("  ")
                .map(|(hash, path)| (path.trim(), hash.trim()))
        })
        .collect();
    let mut problems = Vec::new();
    for (file, hash) in actual {
        match listed.get(file.as_str()) {
            None => problems.push(format!("{file}: not listed")),
            Some(want) if *want != hash => problems.push(format!("{file}: changed")),
            Some(_) => {}
        }
    }
    for file in listed.keys() {
        if !actual.iter().any(|(f, _)| f == file) {
            problems.push(format!("{file}: listed but no longer bundled"));
        }
    }
    problems
}

/// Files that are bundled but not listed, as repository-relative paths with `/` separators.
pub fn check(root: &Path) -> Result<Vec<String>, String> {
    let notes = fs::read_to_string(root.join("THIRD-PARTY-NOTICES.md"))
        .map_err(|e| format!("cannot read THIRD-PARTY-NOTICES.md: {e}"))?;
    let mut files = Vec::new();
    for group in ["crates"] {
        let Ok(entries) = fs::read_dir(root.join(group)) else {
            continue;
        };
        for entry in entries.flatten() {
            collect(&entry.path().join("assets"), &mut files);
        }
    }
    let relative: Vec<String> = files
        .iter()
        .filter_map(|f| f.strip_prefix(root).ok())
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    Ok(unlisted(&relative, &notes))
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// A file counts as listed when the notes name its path, its folder with a `/*` wildcard, or its
/// file name in backticks.
pub fn unlisted(files: &[String], notes: &str) -> Vec<String> {
    files
        .iter()
        .filter(|path| {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            let by_path = notes.contains(path.as_str());
            let by_folder = notes.contains(&format!("{folder}/*"));
            let by_name = notes.contains(&format!("`{name}`"));
            !(by_path || by_folder || by_name)
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<String> {
        vec![
            "crates/ui/assets/a.ttf".to_string(),
            "crates/ui/assets/LICENSE-X".to_string(),
            "apps/app/assets/icon.ico".to_string(),
        ]
    }

    #[test]
    fn a_file_with_no_mention_is_reported() {
        let notes = "mentions `a.ttf` only";
        let missing = unlisted(&files(), notes);
        assert_eq!(
            missing,
            ["crates/ui/assets/LICENSE-X", "apps/app/assets/icon.ico"]
        );
    }

    #[test]
    fn a_path_a_wildcard_or_a_backticked_name_each_count() {
        let notes = "`crates/ui/assets/LICENSE-X`, `a.ttf`, and `apps/app/assets/*`";
        assert!(unlisted(&files(), notes).is_empty());
    }

    #[test]
    fn a_name_without_backticks_does_not_count() {
        let notes = "a.ttf is mentioned without backticks";
        assert_eq!(unlisted(&files()[..1], notes).len(), 1);
    }

    #[test]
    fn a_changed_an_unlisted_and_a_vanished_file_are_each_reported() {
        let actual = vec![
            ("a.png".to_string(), "11".to_string()),
            ("b.png".to_string(), "22".to_string()),
        ];
        assert!(compare_hashes(&actual, "11  a.png\n22  b.png\n").is_empty());
        assert_eq!(
            compare_hashes(&actual, "11  a.png\n99  b.png\n"),
            ["b.png: changed"]
        );
        assert_eq!(
            compare_hashes(&actual, "11  a.png\n"),
            ["b.png: not listed"]
        );
        assert_eq!(
            compare_hashes(&actual[..1], "11  a.png\n22  b.png\n"),
            ["b.png: listed but no longer bundled"]
        );
    }

    #[test]
    fn this_repository_passes_its_own_check() {
        let root = super::super::workspace_root();
        let missing = check(&root).expect("readable");
        assert!(missing.is_empty(), "unlisted assets: {missing:?}");
    }
}
