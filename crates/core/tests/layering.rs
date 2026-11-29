//! Layering: the engine and the CLI must never depend on a UI toolkit.
//!
//! `fusionpc-core` is the one engine shared by every front end. If it (or the CLI) could reach
//! a UI toolkit or a windowing/dialog crate, the engine would no longer be testable and reusable
//! without a window. This reads the real dependency graph from `cargo metadata`.
//!
//! Test code may run `cargo`; the product lint that keeps process starting behind one door does
//! not apply here.
#![allow(clippy::disallowed_methods, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

/// Crates that belong to the UI layer only.
const UI_ONLY: &[&str] = &[
    "windows-reactor",
    "windows-canvas",
    "egui",
    "eframe",
    "winit",
    "rfd",
];

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn metadata() -> Value {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--locked"])
        .current_dir(workspace_root())
        .output()
        .expect("run cargo metadata");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("metadata is JSON")
}

/// Names of every package reachable from `root` through normal and build dependencies
/// (dev-dependencies are not part of what ships).
fn reachable(meta: &Value, root: &str) -> BTreeSet<String> {
    let names: HashMap<&str, &str> = meta["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .filter_map(|p| Some((p["id"].as_str()?, p["name"].as_str()?)))
        .collect();
    let nodes: HashMap<&str, &Value> = meta["resolve"]["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let start = names
        .iter()
        .find(|(_, name)| **name == root)
        .map(|(id, _)| *id)
        .unwrap_or_else(|| panic!("package {root} is not in the workspace"));

    let mut seen = BTreeSet::new();
    let mut stack = vec![start];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(id) else { continue };
        for dep in node["deps"].as_array().expect("deps") {
            let ships = dep["dep_kinds"].as_array().is_some_and(|kinds| {
                kinds
                    .iter()
                    .any(|k| k["kind"].is_null() || k["kind"] == "build")
            });
            if ships && let Some(pkg) = dep["pkg"].as_str() {
                stack.push(pkg);
            }
        }
    }
    seen.into_iter()
        .filter_map(|id| names.get(id).map(|n| n.to_string()))
        .collect()
}

#[test]
fn the_engine_and_the_cli_do_not_depend_on_a_ui_toolkit() {
    let meta = metadata();
    for root in ["fusionpc-core", "fusionpc-cli"] {
        let deps = reachable(&meta, root);
        let leaked: Vec<&str> = UI_ONLY
            .iter()
            .copied()
            .filter(|name| deps.contains(*name))
            .collect();
        assert!(
            leaked.is_empty(),
            "{root} depends on UI-layer crates: {leaked:?}"
        );
    }
}

#[test]
fn the_check_can_see_the_ui_layer() {
    // A positive control: if the graph walk were broken, the test above would pass vacuously.
    let meta = metadata();
    let ui = reachable(&meta, "fusionpc-app");
    assert!(
        ui.contains("eframe") && ui.contains("egui"),
        "the app crate should depend on eframe"
    );
    assert!(
        ui.contains("fusionpc-core"),
        "the UI is built on the engine"
    );
}

#[test]
fn the_engine_does_not_depend_on_the_ui_crate() {
    let meta = metadata();
    for root in ["fusionpc-core", "fusionpc-cli"] {
        assert!(
            !reachable(&meta, root).contains("fusionpc-app"),
            "{root} must not depend on fusionpc-app"
        );
    }
}
