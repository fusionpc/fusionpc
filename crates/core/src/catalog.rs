//! The cleanup catalog: an allowlist of rules loaded from `config/cleanup.json`.
//!
//! The types mirror `config/cleanup.schema.json`. [`Catalog::from_json`] parses and then
//! validates the rules the schema cannot express on its own (unique ids, `**` placement).

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::CATALOG_VERSION;
use crate::paths::{components_for_compare, expand_env};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    #[serde(default, rename = "$schema")]
    pub schema: Option<String>,
    pub version: u32,
    /// Hard denylist. Environment variables are expanded when the scan starts.
    pub protected_paths: Vec<String>,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub description: String,
    pub risk: Risk,
    pub default_selected: bool,
    pub scope: Scope,
    #[serde(default)]
    pub requires_elevation: bool,
    #[serde(default)]
    pub requires_closed: Vec<String>,
    #[serde(default)]
    pub requires_stopped_services: Vec<String>,
    pub regenerates: bool,
    /// Whether a System Restore point can undo the rule's commands, so one is made first for a
    /// medium or high risk rule. False for what System Restore does not bring back (Windows.old,
    /// event logs): a point would protect nothing and Windows makes only one a day.
    #[serde(default = "yes")]
    pub restore_point: bool,
    #[serde(default)]
    pub side_effects: Option<String>,
    #[serde(default)]
    pub delete_mode: DeleteMode,
    #[serde(default)]
    pub min_windows_build: Option<u32>,
    /// Processor architectures the rule applies to (`x86`, `x64`, `arm64`). Empty means all.
    #[serde(default)]
    pub architectures: Vec<String>,
    pub source: Source,
    #[serde(default)]
    pub reference: Option<String>,
    pub verified: bool,
    pub targets: Vec<Target>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    Safe,
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    SystemTemp,
    SystemLogs,
    WindowsUpdate,
    Diagnostics,
    ShellCache,
    GpuCache,
    Browser,
    Apps,
    Developer,
    RecycleBin,
    WindowsFeatures,
    /// Files you downloaded long ago and may no longer want. Always go to the Recycle Bin.
    OldFiles,
    /// Rules the person wrote themselves (see `custom.rs`).
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    User,
    Machine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DeleteMode {
    Recycle,
    #[default]
    Permanent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    MicrosoftDocs,
    WindowsConvention,
    VendorDocs,
    Observed,
    /// Written by the person using FusionPC.
    Custom,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Target {
    Glob {
        path: String,
        #[serde(default = "default_true")]
        contents_only: bool,
        #[serde(default)]
        exclude: Vec<String>,
        #[serde(default)]
        min_age_hours: u64,
    },
    Command {
        command: Vec<String>,
        #[serde(default)]
        analyze_command: Option<Vec<String>>,
    },
    RecycleBin,
    /// Build output folders in the person's projects, found by a bounded walk of `under`
    /// (`projects.rs`): each folder named `folder` with one of the `beside` files next to it and,
    /// when `inside` names any, one of those files in it. The folder itself is removed.
    ProjectOutput {
        under: String,
        folder: String,
        beside: Vec<String>,
        #[serde(default)]
        inside: Vec<String>,
        #[serde(default)]
        min_age_hours: u64,
    },
}

fn default_true() -> bool {
    true
}

#[derive(Debug)]
pub enum CatalogError {
    Io(std::io::Error),
    Json(serde_json::Error),
    /// One message per violated rule.
    Invalid(Vec<String>),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CatalogError::Io(e) => write!(f, "cannot read catalog: {e}"),
            CatalogError::Json(e) => write!(f, "catalog is not valid JSON for this format: {e}"),
            CatalogError::Invalid(problems) => {
                write!(f, "catalog failed validation:")?;
                for p in problems {
                    write!(f, "\n  - {p}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for CatalogError {}

impl Catalog {
    pub fn load(path: &Path) -> Result<Catalog, CatalogError> {
        let text = std::fs::read_to_string(path).map_err(CatalogError::Io)?;
        Catalog::from_json(&text)
    }

    pub fn from_json(text: &str) -> Result<Catalog, CatalogError> {
        let catalog: Catalog = serde_json::from_str(text).map_err(CatalogError::Json)?;
        let problems = catalog.problems();
        if problems.is_empty() {
            Ok(catalog)
        } else {
            Err(CatalogError::Invalid(problems))
        }
    }

    /// Adds rules given as JSON (the same shape as the catalog file). The result is validated like a
    /// loaded catalog; if anything is wrong nothing is added.
    pub fn extend_with_json(&mut self, rules: &[serde_json::Value]) -> Result<(), CatalogError> {
        let mut added = Vec::new();
        for value in rules {
            added.push(serde_json::from_value::<Rule>(value.clone()).map_err(CatalogError::Json)?);
        }
        let before = self.rules.len();
        self.rules.extend(added);
        let problems = self.problems();
        if problems.is_empty() {
            Ok(())
        } else {
            self.rules.truncate(before);
            Err(CatalogError::Invalid(problems))
        }
    }

    /// Drops the rules that do not apply to this PC: ones for another processor architecture, and
    /// ones that need a newer Windows build than `build`.
    pub fn retain_applicable(&mut self, architecture: &str, build: Option<u32>) {
        self.rules.retain(|rule| {
            let arch_ok = rule.architectures.is_empty()
                || rule
                    .architectures
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(architecture));
            let build_ok = match (rule.min_windows_build, build) {
                (Some(needed), Some(have)) => have >= needed,
                _ => true,
            };
            arch_ok && build_ok
        });
    }

    /// The protected paths, environment-expanded and split into comparable components.
    /// An entry that needs an unset variable is dropped: that location does not exist here.
    pub fn protected_components(&self, env: &dyn Fn(&str) -> Option<String>) -> Vec<Vec<String>> {
        // Expanded twice: as the environment says, and with Windows' own folders as Windows
        // says (`crate::places`), since the environment may be pointed elsewhere. Both are kept,
        // so a changed variable can only add protection.
        let windows: &dyn Fn(&str) -> Option<String> = &crate::places::windows_says;
        let mut out: Vec<Vec<String>> = Vec::new();
        for lookup in [env, windows] {
            for components in self
                .protected_paths
                .iter()
                .filter_map(|raw| expand_env(raw, lookup).ok())
                .map(|expanded| components_for_compare(&expanded))
            {
                if !out.contains(&components) {
                    out.push(components);
                }
            }
        }
        out
    }

    /// Checks beyond what deserializing guarantees. Empty means the catalog is usable.
    fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.version != CATALOG_VERSION {
            out.push(format!(
                "catalog version {} is not supported (expected {CATALOG_VERSION})",
                self.version
            ));
        }
        if self.protected_paths.is_empty() {
            out.push("protected_paths must not be empty".to_string());
        }
        let mut seen = HashSet::new();
        for rule in &self.rules {
            if !is_valid_id(&rule.id) {
                out.push(format!(
                    "rule id {:?} must be lowercase-kebab-case",
                    rule.id
                ));
            }
            if !seen.insert(rule.id.as_str()) {
                out.push(format!("duplicate rule id {:?}", rule.id));
            }
            if rule.targets.is_empty() {
                out.push(format!("{}: needs at least one target", rule.id));
            }
            if matches!(rule.risk, Risk::Medium | Risk::High) && rule.default_selected {
                out.push(format!(
                    "{}: medium and high risk rules must not be preselected",
                    rule.id
                ));
            }
            for target in &rule.targets {
                match target {
                    Target::Glob { path, .. } => {
                        if let Some(problem) = glob_problem(path) {
                            out.push(format!("{}: {problem}", rule.id));
                        }
                    }
                    Target::Command { command, .. } if command.is_empty() => {
                        out.push(format!("{}: command target has an empty command", rule.id));
                    }
                    Target::ProjectOutput {
                        under,
                        folder,
                        beside,
                        inside,
                        ..
                    } => {
                        if let Some(problem) = project_output_problem(under, folder, beside, inside)
                        {
                            out.push(format!("{}: {problem}", rule.id));
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.split('-').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// A project output target walks a fixed folder for plain names: no wildcards anywhere, and the
/// names are single path segments, so a rule cannot point the walk or the proof elsewhere.
fn project_output_problem(
    under: &str,
    folder: &str,
    beside: &[String],
    inside: &[String],
) -> Option<String> {
    if under.trim().is_empty() || under.contains('*') || under.contains('?') {
        return Some(format!(
            "project output {under:?}: `under` must be a folder without wildcards"
        ));
    }
    // Clean refuses a path with `.` or `..` in it, so a walk from such a folder would offer
    // folders that can never be cleaned.
    if under
        .split(['\\', '/'])
        .any(|part| part == "." || part == "..")
    {
        return Some(format!(
            "project output {under:?}: `under` must not contain . or .. segments"
        ));
    }
    if beside.is_empty() {
        return Some(format!(
            "project output {folder:?}: `beside` must name at least one file"
        ));
    }
    let names = std::iter::once(folder)
        .chain(beside.iter().map(String::as_str))
        .chain(inside.iter().map(String::as_str));
    for name in names {
        let plain = !name.trim().is_empty()
            && name != "."
            && name != ".."
            && !name.contains(['\\', '/', ':', '*', '?']);
        if !plain {
            return Some(format!(
                "project output: {name:?} must be a plain file or folder name"
            ));
        }
    }
    None
}

/// `**` is only supported as the final path segment.
fn glob_problem(path: &str) -> Option<String> {
    if path.trim().is_empty() {
        return Some("glob target has an empty path".to_string());
    }
    let segments: Vec<&str> = path.split(['\\', '/']).collect();
    let last = segments.len() - 1;
    for (i, seg) in segments.iter().enumerate() {
        if seg.contains("**") && (*seg != "**" || i != last) {
            return Some(format!(
                "{path:?}: `**` is only supported as the final path segment"
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal(extra_rule_fields: &str) -> String {
        format!(
            r#"{{"version":1,"protected_paths":["C:\\Windows\\System32"],"rules":[{{
                "id":"r1","name":"R","category":"system-temp","description":"d","risk":"safe",
                "default_selected":true,"scope":"user","regenerates":true,
                "source":"windows-convention","verified":false,
                "targets":[{{"type":"glob","path":"C:\\x\\**"}}]{extra_rule_fields}}}]}}"#
        )
    }

    #[cfg(windows)]
    #[test]
    fn windows_own_folders_stay_protected_whatever_the_environment_says() {
        // Any program the person runs may set SystemRoot in their own environment, which an
        // elevated FusionPC inherits; the real folders must stay protected all the same.
        let json = minimal("").replace(r"C:\\Windows\\System32", r"%SystemRoot%\\System32");
        let c = Catalog::from_json(&json).expect("valid");
        let poisoned = |name: &str| {
            name.eq_ignore_ascii_case("SystemRoot")
                .then(|| r"C:\Users\someone\fake".to_string())
        };
        let real = fusionpc_win::windows_folder().expect("windows folder");
        let system32 =
            crate::paths::components_for_compare(&real.join("System32").to_string_lossy());
        let protected = c.protected_components(&poisoned);
        assert!(protected.contains(&system32), "{protected:?}");
        // What the environment says stays protected too.
        assert!(protected.contains(&crate::paths::components_for_compare(
            r"C:\Users\someone\fake\System32"
        )));
    }

    #[test]
    fn minimal_catalog_parses_with_defaults() {
        let c = Catalog::from_json(&minimal("")).expect("valid");
        assert_eq!(c.rules[0].delete_mode, DeleteMode::Permanent);
        match &c.rules[0].targets[0] {
            Target::Glob {
                contents_only,
                min_age_hours,
                ..
            } => {
                assert!(*contents_only);
                assert_eq!(*min_age_hours, 0);
            }
            other => panic!("unexpected target {other:?}"),
        }
    }

    #[test]
    fn unknown_rule_field_is_rejected() {
        let err = Catalog::from_json(&minimal(r#","surprise":1"#)).expect_err("must fail");
        assert!(matches!(err, CatalogError::Json(_)));
    }

    #[test]
    fn medium_risk_cannot_be_preselected() {
        let text = minimal("").replace(r#""risk":"safe""#, r#""risk":"medium""#);
        let err = Catalog::from_json(&text).expect_err("must fail");
        assert!(err.to_string().contains("must not be preselected"), "{err}");
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let mut value: serde_json::Value = serde_json::from_str(&minimal("")).expect("json");
        let rules = value["rules"].as_array_mut().expect("rules array");
        let copy = rules[0].clone();
        rules.push(copy);
        let err = Catalog::from_json(&value.to_string()).expect_err("must fail");
        assert!(err.to_string().contains("duplicate rule id"), "{err}");
    }

    #[test]
    fn double_star_must_be_last_segment() {
        assert!(glob_problem(r"C:\a\**").is_none());
        assert!(glob_problem(r"C:\a\**\b").is_some());
        assert!(glob_problem(r"C:\a\x**").is_some());
        assert!(glob_problem("").is_some());
    }

    #[test]
    fn ids_must_be_kebab_case() {
        assert!(is_valid_id("user-temp"));
        assert!(is_valid_id("d3d-shader-cache"));
        assert!(!is_valid_id("User-Temp"));
        assert!(!is_valid_id("a--b"));
        assert!(!is_valid_id("-a"));
        assert!(!is_valid_id(""));
    }

    fn with_project_target(target: &str) -> String {
        minimal("").replace(r#"{"type":"glob","path":"C:\\x\\**"}"#, target)
    }

    #[test]
    fn a_project_output_target_parses_with_its_defaults() {
        let c = Catalog::from_json(&with_project_target(
            r#"{"type":"project_output","under":"%USERPROFILE%","folder":"target","beside":["Cargo.toml"]}"#,
        ))
        .expect("valid");
        match &c.rules[0].targets[0] {
            Target::ProjectOutput {
                inside,
                min_age_hours,
                ..
            } => {
                assert!(inside.is_empty());
                assert_eq!(*min_age_hours, 0);
            }
            other => panic!("unexpected target {other:?}"),
        }
    }

    #[test]
    fn a_project_output_target_names_only_plain_names_and_a_plain_folder() {
        let cases = [
            (
                r#""under":"%USERPROFILE%\\*","folder":"target","beside":["Cargo.toml"]"#,
                "wildcards",
            ),
            (
                r#""under":"%USERPROFILE%\\repos\\..\\repos","folder":"target","beside":["Cargo.toml"]"#,
                ". or ..",
            ),
            (
                r#""under":"%USERPROFILE%/./repos","folder":"target","beside":["Cargo.toml"]"#,
                ". or ..",
            ),
            (
                r#""under":" ","folder":"target","beside":["Cargo.toml"]"#,
                "wildcards",
            ),
            (
                r#""under":"C:\\u","folder":"target","beside":[]"#,
                "at least one file",
            ),
            (
                r#""under":"C:\\u","folder":"..","beside":["Cargo.toml"]"#,
                "plain",
            ),
            (
                r#""under":"C:\\u","folder":"target","beside":["..\\Cargo.toml"]"#,
                "plain",
            ),
            (
                r#""under":"C:\\u","folder":"target","beside":["a/b"]"#,
                "plain",
            ),
            (
                r#""under":"C:\\u","folder":"t*","beside":["Cargo.toml"]"#,
                "plain",
            ),
            (
                r#""under":"C:\\u","folder":"target","beside":["Cargo.toml"],"inside":["CACHEDIR.TAG","C:x"]"#,
                "plain",
            ),
            (
                r#""under":"C:\\u","folder":"target","beside":["Cargo.toml"],"inside":[""]"#,
                "plain",
            ),
        ];
        for (fields, said) in cases {
            let json = with_project_target(&format!(r#"{{"type":"project_output",{fields}}}"#));
            match Catalog::from_json(&json) {
                Err(CatalogError::Invalid(problems)) => assert!(
                    problems.iter().any(|p| p.contains(said)),
                    "{fields}: {problems:?}"
                ),
                other => panic!("{fields}: expected invalid, got {other:?}"),
            }
        }
    }
}
