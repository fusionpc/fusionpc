//! What fills the system drive, by kind, for the Overview's Disk card: Windows, apps, junk (from the
//! last Cleanup analysis), your files (the rest) and free space. Windows and the apps are measured
//! once in the background at start. The split is an estimate: some folders cannot be read without
//! administrator rights, and Windows stores many files once under two names, so the parts are
//! clamped to what the drive says is used.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

/// The two folder groups that are measured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measured {
    pub windows: u64,
    pub apps: u64,
}

/// The drive split into parts that add up to its size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slices {
    pub windows: u64,
    pub apps: u64,
    pub files: u64,
    pub junk: u64,
    pub free: u64,
}

fn folder(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

/// Measures the Windows folder and the folders programs install to. Slow (seconds to a minute),
/// so it runs in the background; nothing is changed.
pub fn measure() -> Measured {
    let cancel = AtomicBool::new(false);
    let size = |path: PathBuf| crate::space::analyze(&path, &cancel, None).total;
    let windows = folder("SystemRoot").map_or(0, size);
    let mut app_folders: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(|var| folder(var))
        .collect();
    app_folders.dedup();
    if let Some(local) = folder("LOCALAPPDATA") {
        app_folders.push(local.join("Programs"));
    }
    let apps = app_folders
        .into_iter()
        .filter(|p| p.is_dir())
        .map(size)
        .sum();
    Measured { windows, apps }
}

/// Splits `total` into its parts. `measured` and `junk` are `None` until known, and then count as
/// your files. Junk comes first, then Windows, then apps, each clamped to what is left of the used
/// space, so the parts never add up to more than the drive.
pub fn slices(total: u64, free: u64, measured: Option<Measured>, junk: Option<u64>) -> Slices {
    let free = free.min(total);
    let mut left = total - free;
    let mut take = |want: u64| {
        let got = want.min(left);
        left -= got;
        got
    };
    let junk = take(junk.unwrap_or(0));
    let measured = measured.unwrap_or_default();
    let windows = take(measured.windows);
    let apps = take(measured.apps);
    Slices {
        windows,
        apps,
        files: left,
        junk,
        free,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;

    #[test]
    fn the_parts_add_up_to_the_drive() {
        let s = slices(
            476 * GB,
            81 * GB,
            Some(Measured {
                windows: 38 * GB,
                apps: 142 * GB,
            }),
            Some(6 * GB),
        );
        assert_eq!(
            s,
            Slices {
                windows: 38 * GB,
                apps: 142 * GB,
                files: 209 * GB,
                junk: 6 * GB,
                free: 81 * GB,
            }
        );
    }

    #[test]
    fn before_anything_is_measured_all_used_space_counts_as_files() {
        let s = slices(100 * GB, 40 * GB, None, None);
        assert_eq!((s.files, s.windows, s.apps, s.junk), (60 * GB, 0, 0, 0));
    }

    #[test]
    fn an_overcount_is_clamped_to_the_used_space() {
        // Hard links can make Windows look bigger than the whole used space.
        let s = slices(
            100 * GB,
            70 * GB,
            Some(Measured {
                windows: 50 * GB,
                apps: 20 * GB,
            }),
            Some(5 * GB),
        );
        assert_eq!(
            (s.junk, s.windows, s.apps, s.files),
            (5 * GB, 25 * GB, 0, 0)
        );
        assert_eq!(s.windows + s.apps + s.files + s.junk + s.free, 100 * GB);
    }

    #[test]
    fn free_space_never_exceeds_the_drive() {
        let s = slices(10 * GB, 20 * GB, None, Some(GB));
        assert_eq!(s.free, 10 * GB);
        assert_eq!(s.windows + s.apps + s.files + s.junk, 0);
    }
}
