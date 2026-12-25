//! FusionPC core: loads the cleanup catalog, scans, and cleans behind a safety layer.
//!
//! `scan` is read-only. `clean` deletes what was selected, behind the safety rules; `delete` is the
//! only module allowed to remove files.

pub mod about;
pub mod actions;
pub mod activity;
pub mod antivirus;
pub mod apps;
pub mod appsettings;
pub mod attention;
pub mod audit;
pub mod background;
pub mod bgpage;
pub mod boot;
pub mod builtin;
pub mod bundles;
pub mod catalog;
pub mod checkup;
pub mod clean;
pub mod commands;
pub mod contextmenu;
pub mod custom;
pub mod dates;
pub mod deadentries;
pub mod defender;
pub mod delete;
pub mod describe;
pub mod devicebackups;
pub mod disk;
pub mod diskpage;
pub mod dns;
pub mod driverbackup;
pub mod drivers;
pub mod duplicates;
pub mod duppage;
pub mod elevation;
pub mod emptyfolders;
pub mod errands;
pub mod exclusions;
pub mod execute;
pub mod extensions;
pub mod extregs;
pub mod features;
pub mod files;
pub mod hardware;
pub mod health;
pub mod help;
pub mod history;
pub mod ignite;
pub mod install;
pub mod installed;
pub mod junk;
pub mod lastignition;
pub mod launch;
pub mod leftover;
pub mod msi_update;
pub mod music;
pub mod optimizations;
pub mod optimize;
pub mod pass;
pub mod paths;
pub mod places;
pub mod power;
pub mod process;
pub mod projects;
pub mod protect;
pub mod readings;
pub mod recommend;
pub mod regclean;
pub mod registry;
pub mod repair;
pub mod report;
pub mod reserves;
pub mod restart;
pub mod restorepoints;
pub mod rulepack;
pub mod runlog;
pub mod saved;
pub mod scan;
pub mod schedule;
pub mod score;
pub mod scorehistory;
pub mod search;
pub mod security;
pub mod selfupdate;
pub mod settings_file;
pub mod similar;
pub mod space;
pub mod spacepage;
pub mod startup;
pub mod storage;
pub mod system;
pub mod traces;
pub mod trend;
pub mod tuning;
pub mod tweaks;
pub mod uninstall;
pub mod unzip;
pub mod updatepage;
pub mod updater;
pub mod winget;
pub mod winget_repair;
pub mod wipe;

#[cfg(test)]
mod testutil;

pub use catalog::{Catalog, CatalogError};
pub use clean::{CleanItem, CleanOptions, CleanReport, clean, selected_items};
pub use scan::{ScanOptions, ScanReport, scan, system_env};

/// The shipped cleanup catalog, embedded so a front end works without finding a file on disk.
pub const DEFAULT_CATALOG_JSON: &str = include_str!("../../../config/cleanup.json");

/// The shipped catalog, parsed and validated.
pub fn default_catalog() -> Result<Catalog, CatalogError> {
    Catalog::from_json(DEFAULT_CATALOG_JSON)
}

/// Version of the cleanup catalog format this build understands.
pub const CATALOG_VERSION: u32 = 1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_catalog_is_valid() {
        let catalog = default_catalog().expect("embedded catalog is valid");
        assert!(catalog.rules.len() >= 30);
    }

    #[test]
    fn catalog_version_is_one() {
        assert_eq!(CATALOG_VERSION, 1);
    }
}
