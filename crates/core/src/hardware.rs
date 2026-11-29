//! What Windows reports about security and the physical disks: Windows Security's state, the
//! firewall, each disk's type (SSD or hard disk) and health, the battery, BitLocker and failed
//! updates. Read-only: WMI classes (`fusionpc_win::wmi`), the storage drivers and the event log.

use std::io;

use serde::Serialize;

use fusionpc_win::wmi::{self, Row};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Defender {
    pub antivirus_on: bool,
    pub real_time_on: bool,
    /// Days since the virus definitions were updated.
    pub signature_age_days: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Media {
    Ssd,
    Hdd,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PhysicalDisk {
    pub name: String,
    pub media: Media,
    /// What Windows says: `Healthy`, `Warning`, `Unhealthy`.
    pub health: String,
    pub size: u64,
    /// How much of the drive's rated life has been used, in percent, if it reports that.
    pub wear: Option<u8>,
    /// Degrees Celsius, if it reports that.
    pub temperature: Option<u8>,
    /// The letters of the drives on this disk, like `C`.
    pub letters: Vec<String>,
}

impl PhysicalDisk {
    pub fn healthy(&self) -> bool {
        self.health.eq_ignore_ascii_case("healthy")
    }
}

/// A laptop battery's capacity now against what it was built with, in milliwatt-hours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Battery {
    pub full: u64,
    pub design: u64,
}

impl Battery {
    /// Percent of the original capacity that is left.
    pub fn health_percent(&self) -> u32 {
        if self.design == 0 {
            return 100;
        }
        u32::try_from((self.full * 100 / self.design).min(200)).unwrap_or(100)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Hardware {
    /// `None` if Windows Security could not be asked (another antivirus may be in charge).
    pub defender: Option<Defender>,
    /// Firewall profiles that are switched off, like `Public`.
    pub firewall_off: Vec<String>,
    /// Whether the firewall state could be read at all.
    pub firewall_known: bool,
    pub disks: Vec<PhysicalDisk>,
    /// The day of the newest System Restore point, if Windows would say (it needs administrator
    /// rights, so `None` does not mean there is none).
    pub last_restore_point: Option<crate::dates::Date>,
    /// `None` on a desktop, or when Windows would not say.
    pub battery: Option<Battery>,
    /// Whether the system drive is encrypted with BitLocker; `None` when it could not be read
    /// (that needs administrator rights, so `None` does not mean off).
    pub bitlocker: Option<bool>,
    /// Failed Windows updates in the last 30 days, if the log could be read.
    pub update_failures: Option<u32>,
    /// The updates Windows Update has found and not installed, if its agent answered.
    pub pending_updates: Option<Vec<PendingUpdate>>,
}

pub use fusionpc_win::winupdate::PendingUpdate;

impl Hardware {
    pub fn has_ssd(&self) -> bool {
        self.disks.iter().any(|d| d.media == Media::Ssd)
    }

    /// The kind of disk a drive like `C:\` or `C` is on, if it is known.
    pub fn media_of(&self, drive: &str) -> Option<Media> {
        media_of(&self.disks, drive)
    }
}

/// Windows numbers physical disks from 0; this many are looked for, gaps allowed.
const DISKS_LOOKED_FOR: u32 = 32;

/// The physical disks, each with the letters of `roots` (like `C:\`) on it, read straight from
/// Windows' storage drivers: milliseconds, and no rights needed. Health is "Healthy" or "Warning"
/// from an NVMe disk's health log, empty when the disk keeps none.
pub fn disks_of(roots: &[String]) -> Vec<PhysicalDisk> {
    let numbers: Vec<(String, Option<u32>)> = roots
        .iter()
        .map(|root| (root.clone(), fusionpc_win::disk_number(root)))
        .collect();
    (0..DISKS_LOOKED_FOR)
        .filter_map(fusionpc_win::disk_device)
        .map(|device| disk_from(device, &numbers))
        .collect()
}

fn disk_from(device: fusionpc_win::DiskDevice, numbers: &[(String, Option<u32>)]) -> PhysicalDisk {
    PhysicalDisk {
        name: device.name,
        media: match device.ssd {
            Some(true) => Media::Ssd,
            Some(false) => Media::Hdd,
            None => Media::Unknown,
        },
        health: match device.critical {
            Some(true) => "Warning".into(),
            Some(false) => "Healthy".into(),
            None => String::new(),
        },
        size: device.size,
        wear: device.wear,
        temperature: device.temperature.and_then(|c| u8::try_from(c).ok()),
        letters: numbers
            .iter()
            .filter(|(_, n)| *n == Some(device.number))
            .filter_map(|(root, _)| root.chars().next())
            .map(|c| c.to_ascii_uppercase().to_string())
            .collect(),
    }
}

/// The kind of disk a drive like `C:\` or `C` is on, if the disks say which letters they hold.
pub fn media_of(disks: &[PhysicalDisk], drive: &str) -> Option<Media> {
    let letter = drive
        .trim()
        .chars()
        .next()?
        .to_ascii_uppercase()
        .to_string();
    disks
        .iter()
        .find(|d| d.letters.iter().any(|l| l.eq_ignore_ascii_case(&letter)))
        .map(|d| d.media)
}

/// Windows Security's answer, from `MSFT_MpComputerStatus`; `None` if it gave none (another
/// antivirus may be in charge).
pub fn defender_from(rows: &[Row]) -> Option<Defender> {
    let row = rows.first()?;
    Some(Defender {
        antivirus_on: row.get("AntivirusEnabled")?.as_bool()?,
        real_time_on: row
            .get("RealTimeProtectionEnabled")
            .and_then(wmi::Value::as_bool)
            .unwrap_or(false),
        signature_age_days: row
            .get("AntivirusSignatureAge")
            .and_then(wmi::Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
    })
}

/// The firewall profiles that are off, from `MSFT_NetFirewallProfile` (`Enabled` is 0 for off,
/// 1 for on, 2 for "not configured", which leaves Windows' default, on).
pub fn firewall_off_from(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .filter(|row| row.get("Enabled").and_then(wmi::Value::as_i64) == Some(0))
        .map(|row| wmi::text(row, "Name"))
        .filter(|name| !name.is_empty())
        .collect()
}

/// A battery from its full and designed capacity, if both are known.
pub fn battery_from(full: Option<u64>, design: Option<u64>) -> Option<Battery> {
    let (full, design) = (full?, design?);
    (design > 0 && full > 0).then_some(Battery { full, design })
}

/// BitLocker's protection status of a volume: 1 on, 0 off, anything else unknown.
pub fn bitlocker_from(rows: &[Row], drive: &str) -> Option<bool> {
    let row = rows
        .iter()
        .find(|row| wmi::text(row, "DriveLetter").eq_ignore_ascii_case(drive))?;
    match row.get("ProtectionStatus")?.as_i64()? {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    }
}

/// The BitLocker and TPM providers answer administrators only, and take about 5 s each to refuse
/// anyone else, so they are not asked without the rights.
fn elevated() -> bool {
    fusionpc_win::is_elevated().unwrap_or(false)
}

/// Whether BitLocker protects `drive` (like `C:`); `None` without administrator rights or when
/// Windows does not say.
pub fn bitlocker_on(drive: &str) -> Option<bool> {
    if !elevated() {
        return None;
    }
    wmi::query(
        r"root\cimv2\Security\MicrosoftVolumeEncryption",
        "SELECT DriveLetter, ProtectionStatus FROM Win32_EncryptableVolume",
        &["DriveLetter", "ProtectionStatus"],
    )
    .ok()
    .and_then(|rows| bitlocker_from(&rows, drive))
}

/// Whether the TPM is switched on; `None` without administrator rights or when Windows does not
/// say. A PC that answers with no TPM counts as off.
pub fn tpm_enabled() -> Option<bool> {
    if !elevated() {
        return None;
    }
    let rows = wmi::query(
        r"root\cimv2\Security\MicrosoftTpm",
        "SELECT IsEnabled_InitialValue FROM Win32_Tpm",
        &["IsEnabled_InitialValue"],
    )
    .ok()?;
    Some(
        rows.first()
            .and_then(|r| r.get("IsEnabled_InitialValue"))
            .and_then(wmi::Value::as_bool)
            .unwrap_or(false),
    )
}

/// Whether memory integrity (hypervisor-protected code integrity, security service 2) is running
/// now. It follows the setting only after a restart, so the two can disagree for a while.
pub fn memory_integrity_running() -> Option<bool> {
    let rows = wmi::query(
        r"root\Microsoft\Windows\DeviceGuard",
        "SELECT SecurityServicesRunning FROM Win32_DeviceGuard",
        &["SecurityServicesRunning"],
    )
    .ok()?;
    Some(match rows.first()?.get("SecurityServicesRunning")? {
        wmi::Value::List(list) => list.iter().any(|v| v.as_i64() == Some(2)),
        other => other.as_i64() == Some(2),
    })
}

fn first_number(namespace: &str, class: &str, property: &str) -> Option<u64> {
    wmi::query(
        namespace,
        &format!("SELECT {property} FROM {class}"),
        &[property],
    )
    .ok()?
    .first()?
    .get(property)?
    .as_u64()
}

/// Asks Windows. A second or two (Defender's status is the slow part), so callers run it only
/// when asked.
pub fn read(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Hardware> {
    crate::builtin::require_real_windows(env)?;
    let defender = wmi::query(
        r"root\Microsoft\Windows\Defender",
        "SELECT AntivirusEnabled, RealTimeProtectionEnabled, AntivirusSignatureAge FROM MSFT_MpComputerStatus",
        &["AntivirusEnabled", "RealTimeProtectionEnabled", "AntivirusSignatureAge"],
    )
    .ok()
    .and_then(|rows| defender_from(&rows));
    let firewall = wmi::query(
        r"root\StandardCimv2",
        "SELECT Name, Enabled FROM MSFT_NetFirewallProfile",
        &["Name", "Enabled"],
    )
    .unwrap_or_default();
    let system_drive = env("SystemDrive").unwrap_or_else(|| "C:".to_string());
    let bitlocker = wmi::query(
        r"root\cimv2\Security\MicrosoftVolumeEncryption",
        "SELECT DriveLetter, ProtectionStatus FROM Win32_EncryptableVolume",
        &["DriveLetter", "ProtectionStatus"],
    )
    .ok()
    .and_then(|rows| bitlocker_from(&rows, system_drive.trim_end_matches('\\')));
    // Event 20 of the update client: an update failed to install. 2592000000 ms is 30 days.
    let update_failures = fusionpc_win::read_events(
        "Microsoft-Windows-WindowsUpdateClient/Operational",
        "*[System[(EventID=20) and TimeCreated[timediff(@SystemTime) <= 2592000000]]]",
        1_000,
    )
    .ok()
    .and_then(|events| u32::try_from(events.len()).ok());
    Ok(Hardware {
        defender,
        firewall_off: firewall_off_from(&firewall),
        firewall_known: !firewall.is_empty(),
        disks: disks_of(&fusionpc_win::fixed_drives()),
        last_restore_point: crate::restorepoints::list(env)
            .ok()
            .and_then(|points| points.first().and_then(|p| p.date)),
        battery: battery_from(
            first_number(
                r"root\wmi",
                "BatteryFullChargedCapacity",
                "FullChargedCapacity",
            ),
            first_number(r"root\wmi", "BatteryStaticData", "DesignedCapacity"),
        ),
        bitlocker,
        update_failures,
        // Offline: what Windows' own last scan found; nothing is looked up or downloaded.
        pending_updates: fusionpc_win::winupdate::pending().ok(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_read_from_its_driver_gets_its_letters_and_health() {
        let device = |number, critical| fusionpc_win::DiskDevice {
            number,
            name: "Disk".into(),
            size: 128,
            ssd: Some(true),
            usb: false,
            temperature: Some(30),
            wear: Some(2),
            critical,
        };
        let numbers = [
            ("C:\\".to_string(), Some(0)),
            ("E:\\".to_string(), Some(0)),
            ("D:\\".to_string(), Some(1)),
            ("F:\\".to_string(), None),
        ];
        let disk = disk_from(device(0, Some(false)), &numbers);
        assert_eq!(disk.letters, ["C", "E"]);
        assert_eq!((disk.health.as_str(), disk.media), ("Healthy", Media::Ssd));
        assert_eq!((disk.wear, disk.temperature), (Some(2), Some(30)));
        assert_eq!(disk_from(device(1, Some(true)), &numbers).health, "Warning");
        assert_eq!(disk_from(device(1, None), &numbers).health, "");
    }

    fn row(pairs: &[(&str, wmi::Value)]) -> Row {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn defender_and_the_firewall_are_read_from_their_wmi_rows() {
        use wmi::Value::{Bool, Int, Text};
        let defender = defender_from(&[row(&[
            ("AntivirusEnabled", Bool(true)),
            ("RealTimeProtectionEnabled", Bool(false)),
            ("AntivirusSignatureAge", Int(12)),
        ])])
        .expect("defender");
        assert!(defender.antivirus_on && !defender.real_time_on);
        assert_eq!(defender.signature_age_days, Some(12));
        assert_eq!(defender_from(&[]), None);
        let profiles = [
            row(&[("Name", Text("Domain".into())), ("Enabled", Int(1))]),
            row(&[("Name", Text("Private".into())), ("Enabled", Int(2))]),
            row(&[("Name", Text("Public".into())), ("Enabled", Int(0))]),
        ];
        assert_eq!(firewall_off_from(&profiles), ["Public"]);
    }

    #[test]
    fn battery_and_encryption_are_unknown_when_unclear() {
        use wmi::Value::{Int, Text};
        assert_eq!(
            battery_from(Some(38_000), Some(50_000))
                .expect("battery")
                .health_percent(),
            76
        );
        assert_eq!(battery_from(Some(0), Some(0)), None);
        assert_eq!(battery_from(None, Some(1)), None);
        let volumes = [
            row(&[
                ("DriveLetter", Text("C:".into())),
                ("ProtectionStatus", Int(1)),
            ]),
            row(&[
                ("DriveLetter", Text("D:".into())),
                ("ProtectionStatus", Int(2)),
            ]),
        ];
        assert_eq!(bitlocker_from(&volumes, "c:"), Some(true));
        assert_eq!(bitlocker_from(&volumes, "D:"), None);
        assert_eq!(bitlocker_from(&volumes, "E:"), None);
    }

    #[test]
    fn drive_letters_say_which_disk_a_drive_is_on() {
        let disk = |media, letters: &[&str]| PhysicalDisk {
            name: "Disk".into(),
            media,
            health: "Healthy".into(),
            size: 1,
            wear: None,
            temperature: None,
            letters: letters.iter().map(|l| (*l).to_string()).collect(),
        };
        let hw = Hardware {
            disks: vec![
                disk(Media::Ssd, &["C", "E"]),
                disk(Media::Hdd, &["D"]),
                disk(Media::Hdd, &[]),
            ],
            ..Hardware::default()
        };
        assert_eq!(hw.media_of("C:\\"), Some(Media::Ssd));
        assert_eq!(hw.media_of("e"), Some(Media::Ssd));
        assert_eq!(hw.media_of("D:\\"), Some(Media::Hdd));
        assert_eq!(hw.media_of("F:\\"), None);
        assert_eq!(hw.media_of(""), None);
    }

    #[cfg(windows)]
    #[test]
    fn this_pc_answers_without_powershell() {
        let hw = read(&crate::scan::system_env).expect("reads");
        assert!(hw.firewall_known, "{hw:?}");
        assert!(!hw.disks.is_empty(), "{hw:?}");
    }
}
