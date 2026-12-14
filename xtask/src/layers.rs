//! `cargo xtask layers`, part of `ci`: the crates keep their layers. `fusionpc-win` is at the bottom,
//! `fusionpc-core` sits on it, and the command line and the app sit on the core side by side. No crate
//! may depend, directly or through other crates, on a layer above it or on the UI toolkit; only the
//! app draws. Normal and build dependencies count; dev-dependencies (tests only) do not.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::process::{Command, ExitCode};

use serde_json::Value;

/// Crates of the UI toolkit, by name prefix: egui and everything eframe draws or opens windows with.
const UI_PREFIXES: [&str; 7] = [
    "egui",
    "eframe",
    "winit",
    "wgpu",
    "glow",
    "glutin",
    "accesskit",
];

/// For each workspace crate, the workspace crates it must never reach, and whether the UI toolkit
/// is banned too.
const RULES: [(&str, &[&str], bool); 4] = [
    (
        "fusionpc-win",
        &["fusionpc-core", "fusionpc-cli", "fusionpc-app"],
        true,
    ),
    ("fusionpc-core", &["fusionpc-cli", "fusionpc-app"], true),
    ("fusionpc-cli", &["fusionpc-app"], true),
    ("fusionpc-app", &["fusionpc-cli"], false),
];

pub fn run(root: &Path) -> ExitCode {
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--locked"])
        .current_dir(root)
        .output();
    let metadata: Value = match output {
        Ok(o) if o.status.success() => match serde_json::from_slice(&o.stdout) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("cargo metadata gave JSON that does not parse: {e}");
                return ExitCode::FAILURE;
            }
        },
        Ok(o) => {
            eprintln!(
                "cargo metadata failed: {}",
                String::from_utf8_lossy(&o.stderr)
            );
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("could not start cargo metadata: {e}");
            return ExitCode::FAILURE;
        }
    };
    match violations(&metadata) {
        Ok(found) if found.is_empty() => {
            println!("every crate keeps its layer");
            ExitCode::SUCCESS
        }
        Ok(found) => {
            for line in &found {
                eprintln!("layer broken: {line}");
            }
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Every broken rule, as `from -> ... -> to`, the shortest chain for each banned crate reached.
/// An error when the metadata lacks the dependency graph or a rule's crate, so a renamed crate
/// fails the check instead of passing it unchecked.
fn violations(metadata: &Value) -> Result<Vec<String>, String> {
    let names: HashMap<&str, &str> = metadata["packages"]
        .as_array()
        .ok_or("cargo metadata has no packages")?
        .iter()
        .filter_map(|p| Some((p["id"].as_str()?, p["name"].as_str()?)))
        .collect();
    let nodes = metadata["resolve"]["nodes"]
        .as_array()
        .ok_or("cargo metadata has no dependency graph")?;
    // id -> the ids it depends on outside tests.
    let mut edges: HashMap<&str, Vec<&str>> = HashMap::new();
    for node in nodes {
        let Some(id) = node["id"].as_str() else {
            continue;
        };
        let deps = node["deps"].as_array().map_or_else(Vec::new, |deps| {
            deps.iter()
                .filter(|d| {
                    d["dep_kinds"].as_array().is_some_and(|kinds| {
                        kinds.iter().any(|k| k["kind"].as_str() != Some("dev"))
                    })
                })
                .filter_map(|d| d["pkg"].as_str())
                .collect()
        });
        edges.insert(id, deps);
    }

    let mut found = Vec::new();
    for (crate_name, banned, no_ui) in RULES {
        let start = names
            .iter()
            .find(|(_, n)| **n == crate_name)
            .map(|(id, _)| *id)
            .ok_or_else(|| {
                format!("{crate_name} is not in the workspace; update xtask/src/layers.rs")
            })?;
        // Breadth first, so the chain reported for each banned crate is the shortest.
        let mut parent: HashMap<&str, &str> = HashMap::new();
        let mut seen: HashSet<&str> = HashSet::from([start]);
        let mut queue = VecDeque::from([start]);
        let mut reported: HashSet<&str> = HashSet::new();
        while let Some(id) = queue.pop_front() {
            for &dep in edges.get(id).map_or(&[][..], Vec::as_slice) {
                if !seen.insert(dep) {
                    continue;
                }
                parent.insert(dep, id);
                let name = names.get(dep).copied().unwrap_or(dep);
                let is_banned = banned.contains(&name)
                    || (no_ui && UI_PREFIXES.iter().any(|p| name.starts_with(p)));
                if is_banned {
                    if reported.insert(name) {
                        found.push(chain(dep, &parent, &names));
                    }
                    // A banned crate's own dependencies would only repeat the same break.
                    continue;
                }
                queue.push_back(dep);
            }
        }
    }
    Ok(found)
}

/// `a -> b -> c` from the start of the walk down to `id`.
fn chain(id: &str, parent: &HashMap<&str, &str>, names: &HashMap<&str, &str>) -> String {
    let mut path = vec![names.get(id).copied().unwrap_or(id)];
    let mut at = id;
    while let Some(&up) = parent.get(at) {
        path.push(names.get(up).copied().unwrap_or(up));
        at = up;
    }
    path.reverse();
    path.join(" -> ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Metadata for the four workspace crates plus `extra` packages, with `deps` as
    /// `(from, to, kind)`; kind `None` is a normal dependency.
    fn metadata(extra: &[&str], deps: &[(&str, &str, Option<&str>)]) -> Value {
        let all: Vec<&str> = [
            "fusionpc-win",
            "fusionpc-core",
            "fusionpc-cli",
            "fusionpc-app",
        ]
        .into_iter()
        .chain(extra.iter().copied())
        .collect();
        let packages: Vec<Value> = all
            .iter()
            .map(|n| json!({ "id": format!("id:{n}"), "name": n }))
            .collect();
        let nodes: Vec<Value> = all
            .iter()
            .map(|n| {
                let d: Vec<Value> = deps
                    .iter()
                    .filter(|(from, _, _)| from == n)
                    .map(|(_, to, kind)| {
                        json!({ "pkg": format!("id:{to}"), "dep_kinds": [{ "kind": kind }] })
                    })
                    .collect();
                json!({ "id": format!("id:{n}"), "deps": d })
            })
            .collect();
        json!({ "packages": packages, "resolve": { "nodes": nodes } })
    }

    fn workspace_as_it_is() -> Vec<(&'static str, &'static str, Option<&'static str>)> {
        vec![
            ("fusionpc-core", "fusionpc-win", None),
            ("fusionpc-cli", "fusionpc-core", None),
            ("fusionpc-cli", "fusionpc-win", None),
            ("fusionpc-app", "fusionpc-core", None),
            ("fusionpc-app", "fusionpc-win", None),
            ("fusionpc-app", "eframe", None),
            ("eframe", "egui", None),
        ]
    }

    #[test]
    fn the_layers_as_they_are_pass() {
        let m = metadata(&["eframe", "egui"], &workspace_as_it_is());
        assert_eq!(violations(&m), Ok(vec![]));
    }

    #[test]
    fn the_core_reaching_egui_through_another_crate_fails_with_the_chain() {
        let mut deps = workspace_as_it_is();
        deps.push(("fusionpc-core", "helper", None));
        deps.push(("helper", "egui", None));
        let m = metadata(&["eframe", "egui", "helper"], &deps);
        assert_eq!(
            violations(&m),
            Ok(vec![
                "fusionpc-core -> helper -> egui".to_string(),
                // The command line sits on the core, so it inherits the break.
                "fusionpc-cli -> fusionpc-core -> helper -> egui".to_string(),
            ])
        );
    }

    #[test]
    fn the_win_crate_reaching_up_to_the_core_fails() {
        let mut deps = workspace_as_it_is();
        deps.push(("fusionpc-win", "fusionpc-core", Some("build")));
        let m = metadata(&["eframe", "egui"], &deps);
        let found = violations(&m).unwrap_or_default();
        assert!(
            found.contains(&"fusionpc-win -> fusionpc-core".to_string()),
            "{found:?}"
        );
    }

    #[test]
    fn the_command_line_and_the_app_stay_apart() {
        let mut deps = workspace_as_it_is();
        deps.push(("fusionpc-app", "fusionpc-cli", None));
        let m = metadata(&["eframe", "egui"], &deps);
        assert_eq!(
            violations(&m),
            Ok(vec!["fusionpc-app -> fusionpc-cli".to_string()])
        );
    }

    #[test]
    fn a_test_only_dependency_does_not_count() {
        let mut deps = workspace_as_it_is();
        deps.push(("fusionpc-core", "egui", Some("dev")));
        let m = metadata(&["eframe", "egui"], &deps);
        assert_eq!(violations(&m), Ok(vec![]));
    }

    #[test]
    fn a_renamed_workspace_crate_is_an_error_not_a_pass() {
        let mut m = metadata(&[], &[]);
        m["packages"][1]["name"] = json!("fusionpc-engine");
        assert!(violations(&m).is_err());
    }
}
