//! Rule packs: a file of custom cleaning rules that can be shared and imported.
//!
//! A pack holds the same kind of rule a person can write by hand (a folder, an optional file
//! pattern, a minimum age), so an imported rule is never more powerful than one typed in: every
//! rule passes the same checks (no drive roots or top-level folders, no `..`, no wildcards in the
//! folder), is medium risk, is never preselected, and goes through the same scan, review and
//! confirmation as any other rule. A pack cannot run programs, change the registry or touch the
//! built-in rules.
//!
//! This is not a signed update channel. A pack carries a SHA-256 fingerprint of its rules, which
//! catches a damaged or edited file; whoever shares a pack can publish that fingerprint, and the
//! person importing can pass it in to confirm they have the same file. Nothing is fetched from the
//! network and nothing is imported without being shown first.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::custom::{self, CustomError, CustomRule};

const PACK_VERSION: u32 = 1;
/// Larger files are refused before they are read into a rule list.
pub const MOST_BYTES: usize = 256 * 1024;
const MOST_RULES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pack {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    pub rules: Vec<CustomRule>,
    /// SHA-256 of the rules (see [`fingerprint`]); when present it must match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// The fingerprint of a list of rules: SHA-256 of their compact JSON, in lowercase hex.
pub fn fingerprint(rules: &[CustomRule]) -> String {
    let text = serde_json::to_string(rules).unwrap_or_default();
    let digest = Sha256::digest(text.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Reads and checks a pack. Every rule is validated; a pack with one bad rule is refused whole, so
/// a half-imported pack never happens. `expected` is a fingerprint the person was given.
pub fn parse(text: &str, expected: Option<&str>) -> Result<Pack, CustomError> {
    if text.len() > MOST_BYTES {
        return Err(CustomError::Invalid(
            "That file is too big to be a rule pack (256 KB at most).".to_string(),
        ));
    }
    let pack: Pack = serde_json::from_str(text)
        .map_err(|e| CustomError::Damaged(format!("not a rule pack: {e}")))?;
    if pack.version > PACK_VERSION {
        return Err(CustomError::Damaged(format!(
            "version {} is newer than this FusionPC understands",
            pack.version
        )));
    }
    if pack.name.trim().is_empty() || pack.name.chars().count() > 80 {
        return Err(CustomError::Invalid(
            "The pack needs a name (80 characters at most).".to_string(),
        ));
    }
    if pack.rules.is_empty() {
        return Err(CustomError::Invalid("The pack has no rules.".to_string()));
    }
    if pack.rules.len() > MOST_RULES {
        return Err(CustomError::Invalid(format!(
            "The pack has too many rules ({MOST_RULES} at most)."
        )));
    }
    for (index, rule) in pack.rules.iter().enumerate() {
        custom::validate(rule).map_err(|e| {
            CustomError::Invalid(format!("Rule {} ({}): {e}", index + 1, rule.name.trim()))
        })?;
    }
    let actual = fingerprint(&pack.rules);
    if let Some(stated) = &pack.sha256
        && !stated.trim().eq_ignore_ascii_case(&actual)
    {
        return Err(CustomError::Damaged(
            "the rules do not match the fingerprint in the file, so it was changed or damaged"
                .to_string(),
        ));
    }
    if let Some(expected) = expected
        && !expected.trim().eq_ignore_ascii_case(&actual)
    {
        return Err(CustomError::Invalid(format!(
            "this file's fingerprint is {actual}, not the {} you gave, so it is not the file you were told about",
            expected.trim()
        )));
    }
    Ok(pack)
}

/// A pack for `rules`, as text to save.
pub fn export(name: &str, description: &str, rules: &[CustomRule]) -> Result<String, CustomError> {
    let pack = Pack {
        version: PACK_VERSION,
        name: name.trim().to_string(),
        description: description.trim().to_string(),
        author: String::new(),
        rules: rules.to_vec(),
        sha256: Some(fingerprint(rules)),
    };
    let text =
        serde_json::to_string_pretty(&pack).map_err(|e| CustomError::Damaged(e.to_string()))?;
    // Make sure what is written can be read back by the same checks.
    parse(&text, None)?;
    Ok(text)
}

/// What importing a pack would add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    pub added: Vec<CustomRule>,
    /// Rules already present, which are not added twice.
    pub already: usize,
}

pub fn merge(existing: &[CustomRule], pack: &Pack) -> Merge {
    let mut added: Vec<CustomRule> = Vec::new();
    let mut already = 0;
    for rule in &pack.rules {
        if existing.contains(rule) || added.contains(rule) {
            already += 1;
        } else {
            added.push(rule.clone());
        }
    }
    Merge { added, already }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(name: &str, folder: &str) -> CustomRule {
        CustomRule {
            name: name.to_string(),
            folder: folder.to_string(),
            pattern: "*.tmp".to_string(),
            min_age_days: 7,
            recycle: true,
        }
    }

    fn sample() -> Vec<CustomRule> {
        vec![
            rule("Old builds", r"C:\Users\me\Builds\old"),
            rule("Cache", r"%LOCALAPPDATA%\SomeApp\cache"),
        ]
    }

    #[test]
    fn an_exported_pack_reads_back_the_same_and_carries_its_fingerprint() {
        let text = export("My pack", "two rules", &sample()).expect("export");
        let pack = parse(&text, None).expect("parse");
        assert_eq!(pack.rules, sample());
        assert_eq!(
            pack.sha256.as_deref(),
            Some(fingerprint(&sample()).as_str())
        );
        assert_eq!(fingerprint(&sample()).len(), 64);
        assert!(parse(&text, Some(&fingerprint(&sample()).to_uppercase())).is_ok());
    }

    #[test]
    fn an_edited_file_or_the_wrong_expected_fingerprint_is_refused() {
        let text = export("My pack", "", &sample()).expect("export");
        let edited = text.replace("Old builds", "Old builds!");
        let error = parse(&edited, None).expect_err("edited").to_string();
        assert!(error.contains("changed or damaged"), "{error}");
        let error = parse(&text, Some("00ff")).expect_err("wrong").to_string();
        assert!(
            error.contains("not the file you were told about"),
            "{error}"
        );
    }

    #[test]
    fn one_dangerous_rule_refuses_the_whole_pack() {
        let mut rules = sample();
        rules.push(rule("Everything", r"C:\Windows"));
        let pack = Pack {
            version: 1,
            name: "Bad".to_string(),
            description: String::new(),
            author: String::new(),
            rules,
            sha256: None,
        };
        let text = serde_json::to_string(&pack).expect("json");
        let error = parse(&text, None).expect_err("refused").to_string();
        assert!(
            error.contains("Rule 3") && error.contains("too broad"),
            "{error}"
        );
    }

    #[test]
    fn empty_oversized_unnamed_and_future_packs_are_refused() {
        let base = |name: &str, version: u32, rules: &[CustomRule]| {
            serde_json::to_string(&Pack {
                version,
                name: name.to_string(),
                description: String::new(),
                author: String::new(),
                rules: rules.to_vec(),
                sha256: None,
            })
            .expect("json")
        };
        assert!(parse(&base("x", 1, &[]), None).is_err());
        assert!(parse(&base("", 1, &sample()), None).is_err());
        assert!(parse(&base("x", 2, &sample()), None).is_err());
        let many: Vec<CustomRule> = (0..201)
            .map(|i| rule(&format!("r{i}"), r"C:\Users\me\Builds\old"))
            .collect();
        assert!(parse(&base("x", 1, &many), None).is_err());
        assert!(parse(&"x".repeat(MOST_BYTES + 1), None).is_err());
        assert!(parse("{not json", None).is_err());
        // Unknown fields are not a way to smuggle in extra behaviour: they are simply ignored,
        // and the rule type has nowhere to put a program or a registry change.
        let sneaky = r#"{"version":1,"name":"x","rules":[{"name":"a","folder":"C:\\Users\\me\\Builds\\old","run":"calc.exe"}]}"#;
        let pack = parse(sneaky, None).expect("unknown fields are ignored");
        assert_eq!(pack.rules[0].pattern, "");
    }

    #[test]
    fn merging_skips_rules_that_are_already_there_even_inside_the_pack() {
        let mut pack_rules = sample();
        pack_rules.push(sample()[0].clone());
        let pack = Pack {
            version: 1,
            name: "p".to_string(),
            description: String::new(),
            author: String::new(),
            rules: pack_rules,
            sha256: None,
        };
        let existing = vec![sample()[1].clone()];
        let merged = merge(&existing, &pack);
        assert_eq!(merged.added, vec![sample()[0].clone()]);
        assert_eq!(merged.already, 2);
    }
}
