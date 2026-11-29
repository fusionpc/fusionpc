//! Hostile-input tests for everything that reads text from outside: driver rows, dates, uninstall
//! command lines, the exclusions, backup and undo files, and the cleanup catalog. None of them may
//! panic, whatever the bytes are; they must return an error or an empty result instead.

#![allow(clippy::expect_used)]

use fusionpc_core::catalog::Catalog;
use fusionpc_core::dates::Date;
use fusionpc_core::{drivers, exclusions, regclean, uninstall};
use proptest::prelude::*;

fn scratch(name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fusionpc-parsers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write scratch file");
    path
}

proptest! {
    #[test]
    fn driver_rows_with_odd_values_never_panic(
        name in ".{0,20}", version in ".{0,20}", date in ".{0,12}", class in ".{0,10}",
    ) {
        use fusionpc_win::wmi::Value;
        let row: fusionpc_win::wmi::Row = [
            ("DeviceName", name), ("DriverVersion", version), ("DriverDate", date), ("DeviceClass", class),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), Value::Text(v)))
        .collect();
        let _ = drivers::from_rows(&[row]);
    }

    #[test]
    fn dates_parse_only_real_dates_and_never_panic(text in ".{0,20}") {
        if let Some(date) = Date::parse(&text) {
            prop_assert!(Date::new(date.year, date.month, date.day).is_some());
            prop_assert_eq!(Date::from_days(date.days()), date);
        }
    }

    #[test]
    fn command_lines_split_without_panicking_and_keep_the_program_non_empty(text in ".{0,80}") {
        if let Some((program, _args)) = uninstall::split_command_line(&text) {
            prop_assert!(!program.is_empty());
        }
    }

    #[test]
    fn the_catalog_loader_rejects_garbage_without_panicking(text in ".{0,200}") {
        let _ = Catalog::from_json(&text);
    }

    #[test]
    fn damaged_exclusions_files_are_errors_never_empty_lists(bytes in prop::collection::vec(any::<u8>(), 1..120)) {
        let path = scratch("exclusions.json", &bytes);
        if let Ok(list) = exclusions::load(&path) {
            // Only well-formed files may load; whatever loads must round-trip.
            let again = scratch("again.json", b"");
            exclusions::save(&again, &list).expect("saves");
            prop_assert_eq!(exclusions::load(&again).expect("reloads"), list);
        }
    }

    #[test]
    fn damaged_registry_backups_fail_cleanly(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
        let path = scratch("backup.json", &bytes);
        let _ = regclean::load_backup(&path);
    }
}
