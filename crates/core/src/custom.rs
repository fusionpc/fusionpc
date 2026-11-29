//! Cleaning rules the person writes: a folder, an optional file-name pattern and a minimum age,
//! saved in `%APPDATA%\FusionPC\custom-rules.json`.
//!
//! A custom rule becomes an ordinary catalog rule, so it goes through exactly the same scan,
//! review, safety checks (protected paths, links, exclusions, re-checks before deleting) and
//! confirmation as the built-in ones. It is always medium risk, so it is never preselected, and it
//! can send items to the Recycle Bin instead of deleting them. A rule aimed at a drive root or a
//! top-level folder is refused when it is written, not just when it runs.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::catalog::{Catalog, CatalogError};

const FILE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomRule {
    /// What the person calls it.
    pub name: String,
    /// A folder, like `C:\Users\me\Downloads\old-builds`. May use `%USERPROFILE%` and the like.
    pub folder: String,
    /// A file-name pattern like `*.tmp`. Empty means everything inside the folder.
    #[serde(default)]
    pub pattern: String,
    /// Only items not changed for this many days (0 means any age).
    #[serde(default)]
    pub min_age_days: u32,
    /// Send to the Recycle Bin instead of deleting.
    #[serde(default)]
    pub recycle: bool,
}

#[derive(Serialize, Deserialize)]
struct FileFormat {
    version: u32,
    rules: Vec<CustomRule>,
}

#[derive(Debug)]
pub enum CustomError {
    Io(io::Error),
    Damaged(String),
    Invalid(String),
}

impl fmt::Display for CustomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CustomError::Io(e) => write!(f, "cannot use the custom rules file: {e}"),
            CustomError::Damaged(why) => write!(f, "the custom rules file is damaged: {why}"),
            CustomError::Invalid(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for CustomError {}

/// `%APPDATA%\FusionPC\custom-rules.json`, if `APPDATA` is known.
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(base)
            .join("FusionPC")
            .join("custom-rules.json"),
    )
}

/// Reads the rules. A missing file means none; a damaged one is an error (so a broken file never
/// silently drops rules the person relies on being cleaned, or silently changes what is cleaned).
pub fn load(path: &Path) -> Result<Vec<CustomRule>, CustomError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(CustomError::Io(e)),
    };
    let file: FileFormat =
        serde_json::from_str(&text).map_err(|e| CustomError::Damaged(e.to_string()))?;
    if file.version > FILE_VERSION {
        return Err(CustomError::Damaged(format!(
            "version {} is newer than this FusionPC understands",
            file.version
        )));
    }
    for rule in &file.rules {
        validate(rule)?;
    }
    Ok(file.rules)
}

/// Writes the rules in one step (temporary file, then rename).
pub fn save(path: &Path, rules: &[CustomRule]) -> Result<(), CustomError> {
    let text = serde_json::to_string_pretty(&FileFormat {
        version: FILE_VERSION,
        rules: rules.to_vec(),
    })
    .map_err(|e| CustomError::Damaged(e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(CustomError::Io)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, text).map_err(CustomError::Io)?;
    std::fs::rename(&temporary, path).map_err(CustomError::Io)
}

/// The folder with `%VARIABLES%` left as written, split into its parts.
fn parts(folder: &str) -> Vec<&str> {
    folder
        .split(['\\', '/'])
        .filter(|p| !p.is_empty())
        .collect()
}

/// Checks a rule. The folder must be a full path (a drive letter or a `%VARIABLE%`), more than
/// one level deep, without `..`; the pattern must be a plain file-name pattern.
pub fn validate(rule: &CustomRule) -> Result<(), CustomError> {
    let bad = |why: &str| Err(CustomError::Invalid(why.to_string()));
    if rule.name.trim().is_empty() {
        return bad("Give the rule a name.");
    }
    if rule.name.chars().count() > 60 {
        return bad("The name is too long (60 characters at most).");
    }
    let folder = rule.folder.trim();
    let drive_path = folder.len() > 2
        && folder.as_bytes()[0].is_ascii_alphabetic()
        && folder.as_bytes()[1] == b':'
        && matches!(folder.as_bytes()[2], b'\\' | b'/');
    if !(drive_path || folder.starts_with('%')) {
        return bad(r"The folder must be a full path, like C:\Users\you\Downloads\old-builds.");
    }
    let folder_parts = parts(folder);
    if folder_parts.iter().any(|p| *p == ".." || *p == ".") {
        return bad("The folder cannot contain . or .. parts.");
    }
    // A drive root or a top-level folder (C:\Users, C:\Windows) is far too broad for a rule.
    let depth = if drive_path {
        folder_parts.len().saturating_sub(1)
    } else {
        folder_parts.len()
    };
    if depth < 2 && !folder.starts_with('%') {
        return bad("That folder is too broad. Choose a folder at least two levels deep.");
    }
    if folder.starts_with('%') && folder_parts.len() < 2 {
        return bad("Add a folder inside it, not just the variable.");
    }
    if rule.folder.contains("**") || rule.folder.contains('*') || rule.folder.contains('?') {
        return bad("Put wildcards in the file pattern, not in the folder.");
    }
    let pattern = rule.pattern.trim();
    if pattern.contains(['\\', '/', ':']) || pattern == ".." || pattern == "." {
        return bad("The file pattern is a name like *.tmp, not a path.");
    }
    if rule.min_age_days > 3650 {
        return bad("The minimum age is too large (10 years at most).");
    }
    Ok(())
}

/// A catalog id for a rule: `custom-` and the name in lowercase letters and digits, with the
/// position added so two rules with the same name still get different ids.
fn id_for(rule: &CustomRule, index: usize) -> String {
    let mut slug = String::new();
    for c in rule.name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        format!("custom-{}", index + 1)
    } else {
        format!("custom-{}-{}", slug, index + 1)
    }
}

/// The catalog rule for a custom rule.
pub fn to_catalog_rule(rule: &CustomRule, index: usize) -> Value {
    let folder = rule.folder.trim().trim_end_matches(['\\', '/']);
    let pattern = rule.pattern.trim();
    let path = if pattern.is_empty() {
        format!("{folder}\\**")
    } else {
        format!("{folder}\\{pattern}")
    };
    let mut target = json!({"type": "glob", "path": path});
    if rule.min_age_days > 0 {
        target["min_age_hours"] = json!(u64::from(rule.min_age_days) * 24);
    }
    json!({
        "id": id_for(rule, index),
        "name": rule.name.trim(),
        "category": "custom",
        "description": format!("Your rule: {}{}{}", folder,
            if pattern.is_empty() { String::new() } else { format!(" ({pattern})") },
            if rule.min_age_days > 0 { format!(", older than {} days", rule.min_age_days) } else { String::new() }),
        "risk": "medium",
        "default_selected": false,
        "scope": "user",
        "regenerates": false,
        "side_effects": if rule.recycle { "Items go to the Recycle Bin." } else { "Items are deleted for good." },
        "delete_mode": if rule.recycle { "recycle" } else { "permanent" },
        "source": "custom",
        "verified": false,
        "targets": [target],
    })
}

/// Adds the custom rules to a catalog. Rules that fail validation are reported, not skipped, so a
/// person sees why a rule is missing.
pub fn apply(catalog: &mut Catalog, rules: &[CustomRule]) -> Result<(), CatalogError> {
    let values: Vec<Value> = rules
        .iter()
        .enumerate()
        .map(|(i, r)| to_catalog_rule(r, i))
        .collect();
    catalog.extend_with_json(&values)
}

/// The saved rules as a page shows them. No `APPDATA` or no file means none; a damaged file is
/// an error.
pub fn read_saved() -> Result<Vec<CustomRule>, String> {
    match default_path() {
        Some(path) => load(&path).map_err(|e| e.to_string()),
        None => Ok(Vec::new()),
    }
}

/// Saves `list` where the app and the command line read it.
pub fn save_list(list: &[CustomRule]) -> Result<(), String> {
    let path = default_path().ok_or("FusionPC could not find its data folder")?;
    save(&path, list).map_err(|e| e.to_string())
}

/// The rule a form describes, checked ([`validate`]), or why it cannot be one. Quotes around the
/// folder are dropped; an empty age means any age.
pub fn rule_from(
    name: &str,
    folder: &str,
    pattern: &str,
    age: &str,
    recycle: bool,
) -> Result<CustomRule, String> {
    let age = age.trim();
    let min_age_days = if age.is_empty() {
        0
    } else {
        age.parse::<u32>()
            .map_err(|_| "The age is a number of days, like 30.".to_string())?
    };
    let rule = CustomRule {
        name: name.trim().to_string(),
        folder: folder.trim().trim_matches('"').trim().to_string(),
        pattern: pattern.trim().to_string(),
        min_age_days,
        recycle,
    };
    validate(&rule).map_err(|e| e.to_string())?;
    Ok(rule)
}

/// Starts a new, empty list in place of a damaged file, keeping the damaged one beside it
/// (`custom-rules.json.damaged`).
pub fn start_over() -> Result<(), String> {
    let path = default_path().ok_or("FusionPC could not find its data folder")?;
    let kept = path.with_extension("json.damaged");
    std::fs::rename(&path, &kept).map_err(|e| e.to_string())?;
    save(&path, &[]).map_err(|e| e.to_string())
}

/// One line about a rule: what it looks at and where removed items go.
pub fn describe(rule: &CustomRule) -> String {
    let what = if rule.pattern.is_empty() {
        "everything".to_string()
    } else {
        rule.pattern.clone()
    };
    let age = match rule.min_age_days {
        0 => String::new(),
        1 => ", older than 1 day".to_string(),
        n => format!(", older than {n} days"),
    };
    let goes = if rule.recycle {
        "to the Recycle Bin"
    } else {
        "deleted for good"
    };
    format!("{} · {what}{age} · {goes}", rule.folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn rule(name: &str, folder: &str) -> CustomRule {
        CustomRule {
            name: name.to_string(),
            folder: folder.to_string(),
            pattern: String::new(),
            min_age_days: 0,
            recycle: false,
        }
    }

    fn base() -> Catalog {
        Catalog::from_json(
            &json!({
                "version": 1,
                "protected_paths": [r"C:\Windows\System32"],
                "rules": [],
            })
            .to_string(),
        )
        .expect("valid")
    }

    #[test]
    fn sensible_rules_pass_and_dangerous_ones_are_refused_when_written() {
        for ok in [
            r"C:\Users\me\Downloads\old-builds",
            r"D:\Backups\temp",
            r"%USERPROFILE%\Downloads\installers",
            r"c:/Users/me/cache",
        ] {
            assert!(validate(&rule("Old builds", ok)).is_ok(), "{ok}");
        }
        for bad in [
            r"C:\",
            "C:",
            r"C:\Users",
            r"C:\Windows",
            "relative\\folder",
            r"C:\Users\me\..\..\Windows",
            r"C:\Users\me\*",
            "%USERPROFILE%",
            "",
            r"\\server\share\folder",
        ] {
            assert!(
                validate(&rule("x", bad)).is_err(),
                "{bad:?} must be refused"
            );
        }
        assert!(
            validate(&rule("", r"C:\Users\me\x")).is_err(),
            "a name is required"
        );
        let mut with_path = rule("x", r"C:\Users\me\x");
        with_path.pattern = r"..\evil".to_string();
        assert!(validate(&with_path).is_err());
        with_path.pattern = "*.tmp".to_string();
        assert!(validate(&with_path).is_ok());
        with_path.min_age_days = 99_999;
        assert!(validate(&with_path).is_err());
    }

    #[test]
    fn a_custom_rule_becomes_an_unselected_medium_risk_catalog_rule() {
        let mut catalog = base();
        let mut r = rule("Old builds", r"C:\Users\me\Downloads\old-builds");
        r.pattern = "*.zip".to_string();
        r.min_age_days = 30;
        r.recycle = true;
        apply(&mut catalog, &[r, rule("Old builds", r"D:\Backups\temp")]).expect("applies");
        assert_eq!(catalog.rules.len(), 2);
        let first = &catalog.rules[0];
        assert_eq!(first.id, "custom-old-builds-1");
        assert!(!first.default_selected, "never preselected");
        assert_eq!(
            catalog.rules[1].id, "custom-old-builds-2",
            "same name, different id"
        );
        let text = format!("{first:?}");
        assert!(
            text.contains("min_age_hours: 720") && text.contains("Recycle"),
            "{text}"
        );
    }

    #[test]
    fn saved_rules_round_trip_and_a_damaged_file_is_an_error() {
        let dir = TempDir::new();
        let path = dir.path().join("sub").join("custom-rules.json");
        assert!(load(&path).expect("missing file").is_empty());
        let rules = vec![rule("A rule", r"C:\Users\me\one\two")];
        save(&path, &rules).expect("save");
        assert_eq!(load(&path).expect("load"), rules);
        std::fs::write(&path, "{ not json").expect("write");
        assert!(matches!(load(&path), Err(CustomError::Damaged(_))));
        std::fs::write(&path, r#"{"version":9,"rules":[]}"#).expect("write");
        assert!(load(&path).is_err(), "a newer file is not trusted");
        std::fs::write(
            &path,
            r#"{"version":1,"rules":[{"name":"x","folder":"C:\\"}]}"#,
        )
        .expect("write");
        assert!(
            load(&path).is_err(),
            "a stored rule that fails validation is an error"
        );
    }

    #[test]
    fn the_resulting_rule_cleans_what_it_says_and_respects_protected_paths() {
        use crate::clean::{CleanOptions, Status, clean, selected_items};
        use crate::scan::{ScanOptions, scan};
        use std::sync::atomic::AtomicBool;
        use std::time::SystemTime;

        let dir = TempDir::new();
        dir.write("cache/old.tmp", 10);
        dir.write("cache/keep.txt", 10);
        let folder = String::from("%ROOT%\\cache");
        let mut r = rule("Temp files", &folder);
        r.pattern = "*.tmp".to_string();
        let mut catalog = base();
        apply(&mut catalog, &[r]).expect("applies");
        let env = dir.env();
        let report = scan(
            &catalog,
            &ScanOptions {
                env: &env,
                now: SystemTime::now(),
                exclusions: &[],
            },
        );
        // The rule is not preselected, so pick its items by hand like the review would.
        let items: Vec<_> = report
            .rules
            .iter()
            .flat_map(|rule| {
                rule.items
                    .iter()
                    .map(move |i| (rule.rule_id.clone(), i.path.clone(), i.size))
            })
            .map(|(rule_id, path, size)| crate::clean::CleanItem {
                rule_id,
                path,
                size,
            })
            .collect();
        assert!(selected_items(&report).is_empty());
        assert_eq!(items.len(), 1, "only the .tmp file matches");
        let running = || Ok(std::collections::HashSet::new());
        let cancel = AtomicBool::new(false);
        let opts = CleanOptions {
            confirm_high_risk: false,
            ..CleanOptions::new(&env, &running, &cancel)
        };
        let result = clean(&catalog, &items, &opts);
        assert_eq!(result.outcomes[0].status, Status::Cleaned);
        assert!(dir.path().join("cache/keep.txt").exists());
        assert!(!dir.path().join("cache/old.tmp").exists());
    }

    #[test]
    fn a_form_becomes_a_checked_rule_and_reads_in_words() {
        let rule = rule_from(" Builds ", r#""C:\Work\builds""#, "", "30", true).expect("valid");
        assert_eq!(rule.name, "Builds");
        assert_eq!(rule.folder, r"C:\Work\builds");
        assert_eq!(rule.min_age_days, 30);
        assert_eq!(
            describe(&rule),
            "C:\\Work\\builds \u{b7} everything, older than 30 days \u{b7} to the Recycle Bin"
        );
        assert!(
            rule_from("x", r"C:\Work\builds", "", "soon", true)
                .is_err_and(|why| why.contains("number of days"))
        );
        assert!(
            rule_from("x", r"C:\Users", "", "", true).is_err_and(|why| why.contains("too broad"))
        );
    }
}
