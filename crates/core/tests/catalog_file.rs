//! Checks the shipped `config/cleanup.json` against its JSON Schema and the Rust validator.

// Integration-test helpers are not `#[test]` functions, so clippy.toml's test exemption does not
// cover them. Panicking on a missing config file is the right failure here.
#![allow(clippy::expect_used)]

use std::path::PathBuf;

use fusionpc_core::Catalog;

fn config(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("config")
        .join(name)
}

fn read_json(name: &str) -> serde_json::Value {
    let text = std::fs::read_to_string(config(name)).expect("read config file");
    serde_json::from_str(&text).expect("config file is JSON")
}

#[test]
fn shipped_catalog_matches_the_json_schema() {
    let schema = read_json("cleanup.schema.json");
    let catalog = read_json("cleanup.json");
    let validator = jsonschema::validator_for(&schema).expect("schema compiles");
    let errors: Vec<String> = validator
        .iter_errors(&catalog)
        .map(|e| format!("{} at {}", e, e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "schema errors:\n{}", errors.join("\n"));
}

#[test]
fn shipped_catalog_loads_and_validates() {
    let catalog = Catalog::load(&config("cleanup.json")).expect("catalog loads");
    assert!(
        catalog.rules.len() >= 30,
        "found {} rules",
        catalog.rules.len()
    );
}

#[test]
fn every_shipped_rule_is_unverified_until_tested_by_hand() {
    // Flip a rule to `verified: true` only after running it on a real install. This test
    // exists so that change is a deliberate edit of this file too.
    let catalog = Catalog::load(&config("cleanup.json")).expect("catalog loads");
    let verified: Vec<&str> = catalog
        .rules
        .iter()
        .filter(|r| r.verified)
        .map(|r| r.id.as_str())
        .collect();
    assert!(
        verified.is_empty(),
        "verified rules need review: {verified:?}"
    );
}

#[test]
fn every_shipped_command_passes_the_allowlist_and_argument_policy() {
    // The allowlist lives in code (commands.rs), not in the catalog, so a catalog edit cannot add a
    // program. If this fails, either the catalog drifted or the allowlist needs a reviewed update.
    let catalog = Catalog::load(&config("cleanup.json")).expect("catalog loads");
    let problems = fusionpc_core::commands::validate_catalog_commands(&catalog);
    assert!(
        problems.is_empty(),
        "command problems:\n{}",
        problems.join("\n")
    );
}
