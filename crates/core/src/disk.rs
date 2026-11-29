//! How full the system drive is. Read-only; used by the storage card on the home screen.

use std::io;
use std::path::PathBuf;

/// Total and free space of one volume, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskUsage {
    pub total: u64,
    pub free: u64,
}

impl DiskUsage {
    /// Builds a usage, never letting free exceed total (a drive can report odd numbers briefly).
    pub fn new(total: u64, free: u64) -> DiskUsage {
        DiskUsage {
            total,
            free: free.min(total),
        }
    }

    pub fn used(&self) -> u64 {
        self.total - self.free
    }

    /// Share of the drive in use, 0.0 to 1.0 (0.0 for an empty or unknown drive).
    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.used() as f64 / self.total as f64) as f32
        }
    }
}

/// The volume Windows lives on (`%SystemDrive%`, normally `C:`).
pub fn system_drive_root() -> PathBuf {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    PathBuf::from(format!("{}\\", drive.trim_end_matches(['\\', '/'])))
}

/// Usage of the system drive.
pub fn system_drive_usage() -> io::Result<DiskUsage> {
    usage_of(&system_drive_root())
}

pub fn usage_of(path: &std::path::Path) -> io::Result<DiskUsage> {
    Ok(DiskUsage::new(
        fs4::total_space(path)?,
        fs4::available_space(path)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn used_is_total_minus_free() {
        let usage = DiskUsage::new(1000, 250);
        assert_eq!(usage.used(), 750);
        assert!((usage.used_fraction() - 0.75).abs() < 1e-6);
    }

    #[test]
    fn free_space_is_capped_at_total() {
        let usage = DiskUsage::new(100, 500);
        assert_eq!(usage.free, 100);
        assert_eq!(usage.used(), 0);
    }

    #[test]
    fn an_empty_drive_does_not_divide_by_zero() {
        assert_eq!(DiskUsage::new(0, 0).used_fraction(), 0.0);
    }

    #[test]
    fn the_system_drive_root_ends_with_a_separator() {
        assert!(system_drive_root().to_string_lossy().ends_with('\\'));
    }

    #[cfg(windows)]
    #[test]
    fn the_real_system_drive_reports_sane_numbers() {
        let usage = system_drive_usage().expect("system drive");
        assert!(usage.total > 0);
        assert!(usage.free <= usage.total);
    }
}
