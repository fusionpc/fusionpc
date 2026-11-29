//! Drivers: what is installed, how old each is, and which are worth looking at.
//!
//! Read-only. FusionPC lists the signed drivers Windows knows about (WMI's
//! `Win32_PnPSignedDriver`, read through `fusionpc_win::wmi`) and reports their age. It does not download or install
//! drivers: the report points to Windows Update and the maker, which is where drivers should
//! come from.

use std::io;

use serde::Serialize;

use fusionpc_win::wmi::{self, Row, Value};

use crate::dates::Date;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Driver {
    pub device: String,
    pub maker: String,
    pub version: String,
    pub date: Option<Date>,
    /// The device class, like `DISPLAY`, `NET` or `MEDIA`.
    pub class: String,
    /// The driver package file, like `oem42.inf`.
    pub inf: String,
    /// The first hardware ID of the device, like `PCI\VEN_10DE&DEV_2882`: what identifies the
    /// exact part when looking for a driver.
    pub hardware_id: String,
    /// Whether Windows says the driver is signed; `None` if it did not say.
    pub signed: Option<bool>,
    /// Who signed it.
    pub signer: String,
}

/// A device Windows reports a problem with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub device: String,
    /// Device Manager's error code.
    pub code: u32,
}

impl Problem {
    /// What the code means, in plain words.
    pub fn meaning(&self) -> &'static str {
        match self.code {
            1 => "The device is not set up correctly.",
            3 => "The driver may be damaged, or the PC is short of memory.",
            10 => "The device cannot start. Its driver may be missing or wrong.",
            12 => "The device cannot find free resources to use.",
            14 => "The device will work after a restart.",
            18 => "The driver needs to be installed again.",
            19 => "Windows' record of the device is damaged.",
            21 => "Windows is removing the device.",
            22 => "The device is switched off.",
            24 => "The device is missing, not working, or not all its drivers are installed.",
            28 => "No driver is installed for this device.",
            29 => "The device is switched off in the firmware.",
            31 => "The device is not working properly, because Windows cannot load its driver.",
            32 => "The driver is switched off.",
            33 => "Windows cannot tell what the device needs.",
            34 => "The device needs settings that must be made by hand.",
            35 => "The PC's firmware does not give the device what it needs.",
            36 => "The device and another one are asking for the same interrupt.",
            37 => "The driver returned a failure when it started.",
            38 => "The driver could not load, because an earlier copy is still in memory.",
            39 => "The driver may be damaged or missing.",
            40 => "The device's registry record is damaged.",
            41 => "The driver loaded but the device cannot be found.",
            42 => "Another device with the same name is already there.",
            43 => "The device stopped itself because it reported a problem.",
            44 => "An application or service stopped this device.",
            45 => "The device is not connected right now.",
            46 => "The device cannot be used while Windows is shutting down.",
            47 => "The device is ready to be removed.",
            48 => "A program blocked this driver because of problems with it.",
            49 => "Windows' system settings are too large to add the device.",
            50 => "Windows cannot use all the device's properties.",
            51 => "The device is waiting for another device to start.",
            52 => "Windows cannot check this driver's digital signature.",
            _ => "Windows reports a problem with this device.",
        }
    }
}

/// A web search for a newer driver for this device. It opens in the browser only when the person
/// asks; FusionPC never downloads drivers.
pub fn search_url(driver: &Driver) -> String {
    let mut words = vec![driver.maker.clone(), driver.device.clone()];
    if !driver.hardware_id.is_empty() {
        words.push(driver.hardware_id.clone());
    }
    words.push("driver download".to_string());
    let query = words
        .iter()
        .filter(|w| !w.trim().is_empty())
        .map(|w| w.trim())
        .collect::<Vec<_>>()
        .join(" ");
    let mut encoded = String::new();
    for byte in query.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(byte as char);
            }
            b' ' => encoded.push('+'),
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    format!("https://www.bing.com/search?q={encoded}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Freshness {
    /// Built into Windows; Windows Update keeps these current. Never reported as old.
    Windows,
    Unknown,
    Current,
    /// Two to four years old.
    Aging,
    /// More than four years old.
    Old,
}

impl Freshness {
    pub fn label(self) -> &'static str {
        match self {
            Freshness::Windows => "Windows driver",
            Freshness::Unknown => "Date unknown",
            Freshness::Current => "Current",
            Freshness::Aging => "Getting old",
            Freshness::Old => "Old",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Assessed {
    pub driver: Driver,
    pub freshness: Freshness,
    /// Years old, if the date is known.
    pub years: Option<f32>,
    /// Whether this class of driver matters enough that an old one is worth acting on:
    /// graphics, network, audio, Bluetooth, storage and firmware; never a virtual machine's own
    /// devices.
    pub important: bool,
    /// Windows says this driver is not signed.
    pub unsigned: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DriverReport {
    /// Oldest first, so the ones worth looking at lead.
    pub drivers: Vec<Assessed>,
    pub total: usize,
    pub old: usize,
    pub aging: usize,
    /// Old or aging drivers of important classes, the shortlist to act on.
    pub worth_checking: usize,
    /// Drivers Windows says are not signed.
    pub unsigned: usize,
    /// Devices Windows reports a problem with; empty until [`problems`] has been asked.
    pub problems: Vec<Problem>,
}

const IMPORTANT_CLASSES: &[&str] = &[
    "DISPLAY",
    "NET",
    "MEDIA",
    "BLUETOOTH",
    "HDC",
    "SCSIADAPTER",
    "FIRMWARE",
    "CAMERA",
    "IMAGE",
    "BIOMETRIC",
];

/// Whether Windows itself supplies this driver. Those are kept current by Windows Update and
/// their dates are often years in the past on purpose (the stock "2006-06-21"), so they are never
/// called old. They show up as a maker like "(Standard disk drives)" or Microsoft, or as a version
/// that is the Windows version (`10.0.26100.1150`).
fn is_windows_driver(driver: &Driver) -> bool {
    let maker = driver.maker.to_lowercase();
    let basic_display = driver.class.eq_ignore_ascii_case("DISPLAY") && maker.contains("microsoft");
    if basic_display {
        // The generic display driver means no real graphics driver is installed.
        return false;
    }
    maker.contains("microsoft") || maker.starts_with('(') || driver.version.starts_with("10.0.")
}

/// The PCI vendor ids of virtual machine makers: VMware, VirtualBox, QEMU and KVM (virtio),
/// Hyper-V, Parallels and Xen.
const VIRTUAL_VENDORS: &[&str] = &["15AD", "80EE", "1AF4", "1414", "1AB8", "5853"];

/// Whether `hardware_id` is a device a virtual machine makes up: its maker, or the maker in its
/// SUBSYS (where an emulated Intel card says VMware), is a virtual machine maker, or it sits on
/// Hyper-V's bus. Its driver comes with the virtual machine's tools, so its age says nothing.
pub fn is_virtual_device(hardware_id: &str) -> bool {
    let id = hardware_id.to_ascii_uppercase();
    if id.starts_with(r"VMBUS\") || id.contains("VEN_VMW") {
        return true;
    }
    let after = |tag: &str, len: usize| {
        id.find(tag)
            .and_then(|at| id.get(at + tag.len()..at + tag.len() + len))
    };
    let vendor = after("VEN_", 4);
    // SUBSYS_ is the subsystem's device then its vendor: SUBSYS_07D015AD is VMware's 07D0.
    let subsystem_vendor = after("SUBSYS_", 8).and_then(|subsys| subsys.get(4..));
    [vendor, subsystem_vendor]
        .into_iter()
        .flatten()
        .any(|v| VIRTUAL_VENDORS.contains(&v))
}

/// How fresh a driver is.
pub fn assess(driver: &Driver, today: Date) -> Assessed {
    let from_windows = is_windows_driver(driver);
    let years = driver.date.map(|d| d.years_before(today));
    let freshness = match (from_windows, years) {
        (true, _) => Freshness::Windows,
        (false, None) => Freshness::Unknown,
        (false, Some(y)) if y > 4.0 => Freshness::Old,
        (false, Some(y)) if y > 2.0 => Freshness::Aging,
        (false, Some(_)) => Freshness::Current,
    };
    Assessed {
        important: IMPORTANT_CLASSES
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&driver.class))
            && !is_virtual_device(&driver.hardware_id),
        unsigned: driver.signed == Some(false),
        driver: driver.clone(),
        freshness,
        years,
    }
}

pub fn analyze(drivers: Vec<Driver>, today: Date) -> DriverReport {
    let mut assessed: Vec<Assessed> = drivers.iter().map(|d| assess(d, today)).collect();
    // Worst first; within a group, oldest first.
    assessed.sort_by(|a, b| {
        b.freshness
            .cmp(&a.freshness)
            .then_with(|| a.driver.date.cmp(&b.driver.date))
            .then_with(|| a.driver.device.cmp(&b.driver.device))
    });
    DriverReport {
        total: assessed.len(),
        old: assessed
            .iter()
            .filter(|a| a.freshness == Freshness::Old)
            .count(),
        aging: assessed
            .iter()
            .filter(|a| a.freshness == Freshness::Aging)
            .count(),
        worth_checking: assessed
            .iter()
            .filter(|a| a.important && matches!(a.freshness, Freshness::Old | Freshness::Aging))
            .count(),
        unsigned: assessed.iter().filter(|a| a.unsigned).count(),
        problems: Vec::new(),
        drivers: assessed,
    }
}

impl DriverReport {
    /// The report as a Markdown document, to keep or to send to whoever is helping.
    pub fn markdown(&self, today: Date) -> String {
        let mut out = format!(
            "# FusionPC driver report\n\n{today} · {} drivers: {} old, {} getting old, {} unsigned\n\n",
            self.total, self.old, self.aging, self.unsigned
        );
        if !self.problems.is_empty() {
            out.push_str("## Devices with a problem\n\n");
            for p in &self.problems {
                out.push_str(&format!(
                    "- **{}** (code {}): {}\n",
                    p.device,
                    p.code,
                    p.meaning()
                ));
            }
            out.push('\n');
        }
        out.push_str("## Drivers\n\n| Device | Maker | Version | Date | State | Signed by | Hardware ID |\n| --- | --- | --- | --- | --- | --- | --- |\n");
        for a in &self.drivers {
            let d = &a.driver;
            let signer = match d.signed {
                Some(false) => "not signed".to_string(),
                _ if d.signer.is_empty() => String::new(),
                _ => d.signer.clone(),
            };
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} |\n",
                cell(&d.device),
                cell(&d.maker),
                cell(&d.version),
                d.date.map_or_else(String::new, |x| x.to_string()),
                a.freshness.label(),
                cell(&signer),
                cell(&d.hardware_id)
            ));
        }
        out
    }
}

/// Text that is safe inside a Markdown table cell.
fn cell(text: &str) -> String {
    text.replace('|', "/").replace(['\n', '\r'], " ")
}

/// The first non-empty text of a value that is one text or a list (hardware IDs come as a list,
/// most specific first).
fn first_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::Text(text)) => text.trim().to_string(),
        Some(Value::List(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|t| !t.is_empty())
            .unwrap_or_default()
            .to_string(),
        _ => String::new(),
    }
}

/// The drivers from `Win32_PnPSignedDriver` rows. Rows without a device name are dropped.
pub fn from_rows(rows: &[Row]) -> Vec<Driver> {
    let mut drivers: Vec<Driver> = rows
        .iter()
        .filter_map(|row| {
            let device = wmi::text(row, "DeviceName");
            (!device.is_empty()).then(|| Driver {
                device,
                maker: wmi::text(row, "Manufacturer"),
                version: wmi::text(row, "DriverVersion"),
                // A WMI time, `20230901000000.******+000`: the day is its first eight digits.
                date: wmi::text(row, "DriverDate").get(..8).and_then(Date::parse),
                class: wmi::text(row, "DeviceClass"),
                inf: wmi::text(row, "InfName"),
                hardware_id: first_text(row.get("HardWareID")),
                signed: row.get("IsSigned").and_then(Value::as_bool),
                signer: wmi::text(row, "Signer"),
            })
        })
        .collect();
    drivers.sort_by(|a, b| {
        a.device
            .cmp(&b.device)
            .then_with(|| a.version.cmp(&b.version))
    });
    drivers.dedup();
    drivers
}

/// The devices with a problem from `Win32_PnPEntity` rows.
pub fn problems_from(rows: &[Row]) -> Vec<Problem> {
    let mut problems: Vec<Problem> = rows
        .iter()
        .filter_map(|row| {
            let name = wmi::text(row, "Name");
            Some(Problem {
                device: if name.is_empty() {
                    "Unknown device".to_string()
                } else {
                    name
                },
                code: row
                    .get("ConfigManagerErrorCode")?
                    .as_u64()
                    .and_then(|c| u32::try_from(c).ok())
                    .filter(|c| *c != 0)?,
            })
        })
        .collect();
    problems.sort_by(|a, b| a.device.cmp(&b.device).then(a.code.cmp(&b.code)));
    problems.dedup();
    problems
}

/// Asks Windows which devices have a problem (Device Manager's yellow marks). A second or so.
pub fn problems(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Vec<Problem>> {
    crate::builtin::require_real_windows(env)?;
    wmi::query(
        r"root\cimv2",
        "SELECT Name, ConfigManagerErrorCode FROM Win32_PnPEntity WHERE ConfigManagerErrorCode <> 0",
        &["Name", "ConfigManagerErrorCode"],
    )
    .map(|rows| problems_from(&rows))
    .map_err(|e| io::Error::other(format!("the device query failed: {e}")))
}

/// Asks Windows for its signed drivers. Takes a few seconds.
pub fn collect(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Vec<Driver>> {
    crate::builtin::require_real_windows(env)?;
    const FIELDS: [&str; 9] = [
        "DeviceName",
        "Manufacturer",
        "DriverVersion",
        "DriverDate",
        "DeviceClass",
        "InfName",
        "HardWareID",
        "IsSigned",
        "Signer",
    ];
    wmi::query(
        r"root\cimv2",
        &format!("SELECT {} FROM Win32_PnPSignedDriver", FIELDS.join(", ")),
        &FIELDS,
    )
    .map(|rows| from_rows(&rows))
    .map_err(|e| io::Error::other(format!("the driver query failed: {e}")))
}

/// How many drivers the list shows at most.
pub const SHOWN: usize = 150;

/// Asks Windows for the drivers and the devices with a problem. A few seconds; read-only.
pub fn read() -> Result<DriverReport, String> {
    let list = collect(&crate::scan::system_env).map_err(|e| e.to_string())?;
    let mut report = analyze(list, crate::system::today());
    // The problem list is a bonus: if it cannot be read, the drivers still show.
    report.problems = problems(&crate::scan::system_env).unwrap_or_default();
    Ok(report)
}

/// Opens a web search for a newer version of this driver.
pub fn find_newer(driver: &Assessed) {
    _ = fusionpc_win::shell_open(&search_url(&driver.driver), "");
}

/// Backs up or restores the drivers. Minutes, so it runs in the background.
pub fn copy_drivers(folder: &str, restore: bool) -> Result<String, String> {
    let runner = crate::process::SystemRunner {
        env: &crate::scan::system_env,
    };
    let path = std::path::PathBuf::from(folder.trim().trim_matches('"').trim_end_matches('\\'));
    let packages = |n: usize| format!("{n} driver {}", if n == 1 { "package" } else { "packages" });
    if restore {
        crate::driverbackup::restore(&runner, &crate::scan::system_env, &path)
            .map(|n| format!("Installed {} from {}.", packages(n), path.display()))
    } else {
        crate::driverbackup::backup(&runner, &crate::scan::system_env, &path).map(|n| {
            format!(
                "Backed up {} to {}. Copy that folder to a USB drive to keep it safe.",
                packages(n),
                path.display()
            )
        })
    }
    .map_err(|e| e.to_string())
}

/// Whether a driver belongs in the short list: old, getting old, or not signed.
pub fn needs_a_look(a: &Assessed) -> bool {
    a.unsigned || matches!(a.freshness, Freshness::Old | Freshness::Aging)
}

pub fn shown(report: &DriverReport, all: bool) -> Vec<(usize, &Assessed)> {
    report
        .drivers
        .iter()
        .enumerate()
        .filter(|(_, a)| all || needs_a_look(a))
        .take(SHOWN)
        .collect()
}

/// How many drivers of each kind, in a fixed order, for the bar and its legend.
pub fn mix(report: &DriverReport) -> Vec<(Freshness, usize)> {
    [
        Freshness::Windows,
        Freshness::Current,
        Freshness::Aging,
        Freshness::Old,
        Freshness::Unknown,
    ]
    .into_iter()
    .map(|f| {
        (
            f,
            report.drivers.iter().filter(|a| a.freshness == f).count(),
        )
    })
    .filter(|(_, n)| *n > 0)
    .collect()
}

fn plural_of(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The line under a driver: maker, version and date with its age.
pub fn driver_line(a: &Assessed, today: crate::dates::Date) -> String {
    let date = a.driver.date.map_or_else(
        || "date unknown".to_string(),
        |d| format!("{d} ({})", crate::dates::ago(d.days_until(today))),
    );
    let mut line = format!(
        "{} \u{b7} version {} \u{b7} {date}",
        a.driver.maker, a.driver.version
    );
    if a.important {
        line.push_str(" \u{b7} matters most");
    }
    line
}

/// The line under the title: still asking, why not, or how many important drivers are worth
/// checking.
pub fn summary(report: Option<&Result<DriverReport, String>>) -> String {
    match report {
        None => "Asking Windows for the list of drivers…".into(),
        Some(Err(why)) => format!("Windows did not give the list of drivers: {why}"),
        Some(Ok(report)) if report.worth_checking > 0 => format!(
            "{} worth checking, of {} in all. Nothing is downloaded or changed by looking.",
            plural_of(
                report.worth_checking,
                "important driver",
                "important drivers"
            ),
            report.total
        ),
        Some(Ok(report)) => format!(
            "No important driver is old, of {} in all. Nothing is downloaded or changed by looking.",
            report.total
        ),
    }
}

/// `Documents\Drivers-<today>` in the person's own folder, where a backup goes unless they change
/// it. Best copied to a USB drive afterwards.
pub fn suggested_backup_folder() -> String {
    std::env::var_os("USERPROFILE")
        .map(|home| {
            crate::driverbackup::suggested_folder(
                &std::path::PathBuf::from(home).join("Documents"),
                crate::system::today(),
            )
            .to_string_lossy()
            .into_owned()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pairs: &[(&str, Value)]) -> Row {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect()
    }

    fn text(t: &str) -> Value {
        Value::Text(t.into())
    }

    const TODAY: fn() -> Date = || Date::new(2026, 10, 18).expect("date");

    #[test]
    fn a_virtual_machines_own_devices_are_never_worth_checking() {
        let mut nic = driver(
            "Intel(R) 82574L Gigabit Network Connection",
            "Intel Corporation",
            "2015-08-03",
            "NET",
        );
        // The real card: worth checking.
        nic.hardware_id = r"PCI\VEN_8086&DEV_10D3&SUBSYS_00008086&REV_00".into();
        assert!(assess(&nic, TODAY()).important);
        // The same card as VMware emulates it (VMware's id at the end of SUBSYS).
        nic.hardware_id = r"PCI\VEN_8086&DEV_10D3&SUBSYS_07D015AD&REV_00".into();
        assert!(!assess(&nic, TODAY()).important);
        for id in [
            r"PCI\VEN_15AD&DEV_0405&SUBSYS_040515AD&REV_00",
            r"PCI\VEN_80EE&DEV_BEEF&SUBSYS_00000000&REV_00",
            r"PCI\VEN_1AF4&DEV_1000&SUBSYS_00011AF4&REV_00",
            r"VMBUS\{F8615163-DF3E-46C5-913F-F2D2F965ED0E}",
            r"HDAUDIO\FUNC_01&VEN_15AD&DEV_1975&SUBSYS_15AD1975&REV_1001",
        ] {
            assert!(is_virtual_device(id), "{id}");
        }
        assert!(!is_virtual_device(
            r"PCI\VEN_10DE&DEV_2882&SUBSYS_88A01043&REV_A1"
        ));
        assert!(!is_virtual_device(""));
    }

    fn driver(device: &str, maker: &str, date: &str, class: &str) -> Driver {
        Driver {
            device: device.into(),
            maker: maker.into(),
            version: if device == "Bridge" {
                "10.0.26100.1150"
            } else {
                "1.0"
            }
            .into(),
            date: Date::parse(date),
            class: class.into(),
            inf: "oem1.inf".into(),
            hardware_id: String::new(),
            signed: None,
            signer: String::new(),
        }
    }

    #[test]
    fn age_decides_freshness_and_windows_own_drivers_are_never_old() {
        let today = TODAY();
        let cases = [
            ("Gfx", "NVIDIA", "2026-03-01", "DISPLAY", Freshness::Current),
            ("Wifi", "Intel", "2023-09-01", "NET", Freshness::Aging),
            ("Audio", "Realtek", "2019-01-01", "MEDIA", Freshness::Old),
            ("Mystery", "Acme", "", "SYSTEM", Freshness::Unknown),
            (
                "HID",
                "Microsoft",
                "2006-06-21",
                "HIDCLASS",
                Freshness::Windows,
            ),
            (
                "Basic display",
                "Microsoft",
                "2006-06-21",
                "DISPLAY",
                Freshness::Old,
            ),
        ];
        for (device, maker, date, class, expected) in cases {
            let assessed = assess(&driver(device, maker, date, class), today);
            assert_eq!(assessed.freshness, expected, "{device}");
        }
    }

    #[test]
    fn the_report_leads_with_the_oldest_and_counts_what_is_worth_checking() {
        let drivers = vec![
            driver("Gfx", "NVIDIA", "2026-03-01", "DISPLAY"),
            driver("Audio", "Realtek", "2019-01-01", "MEDIA"),
            driver("Dock", "Acme", "2020-01-01", "SYSTEM"),
            driver("Wifi", "Intel", "2023-09-01", "NET"),
            driver("HID", "Microsoft", "2006-06-21", "HIDCLASS"),
        ];
        let report = analyze(drivers, TODAY());
        let order: Vec<&str> = report
            .drivers
            .iter()
            .map(|a| a.driver.device.as_str())
            .collect();
        assert_eq!(order, ["Audio", "Dock", "Wifi", "Gfx", "HID"]);
        assert_eq!((report.total, report.old, report.aging), (5, 2, 1));
        assert_eq!(
            report.worth_checking, 2,
            "Audio (old) and Wifi (aging); the dock is not an important class"
        );
    }

    #[test]
    fn wmi_rows_become_drivers_and_nameless_ones_are_dropped() {
        let rows = [
            row(&[
                ("DeviceName", text("Intel Wi-Fi")),
                ("Manufacturer", text("Intel")),
                ("DriverVersion", text("22.0")),
                ("DriverDate", text("20230901000000.******+000")),
                ("DeviceClass", text("NET")),
                ("InfName", text("oem3.inf")),
            ]),
            row(&[("DeviceName", text("")), ("Manufacturer", text("x"))]),
            row(&[
                ("DeviceName", text("Audio")),
                ("Manufacturer", Value::Null),
                ("DriverVersion", text("6.0")),
                ("DriverDate", Value::Null),
                ("DeviceClass", text("MEDIA")),
            ]),
        ];
        let drivers = from_rows(&rows);
        assert_eq!(drivers.len(), 2, "a nameless entry is dropped");
        assert_eq!(drivers[0].device, "Audio");
        assert_eq!(drivers[0].date, None);
        assert_eq!(drivers[1].date, Date::new(2023, 9, 1));
        assert!(from_rows(&[]).is_empty());
    }

    #[test]
    fn hardware_ids_signers_and_unsigned_drivers_are_read() {
        let rows = [
            row(&[
                ("DeviceName", text("Intel Wi-Fi")),
                ("Manufacturer", text("Intel")),
                ("DriverVersion", text("22.0")),
                ("DriverDate", text("20250901000000.******+000")),
                ("DeviceClass", text("NET")),
                ("InfName", text("oem3.inf")),
                (
                    "HardWareID",
                    Value::List(vec![
                        text(r"PCI\VEN_8086&DEV_2723&SUBSYS_00748086"),
                        text(r"PCI\VEN_8086&DEV_2723"),
                    ]),
                ),
                ("IsSigned", Value::Bool(true)),
                (
                    "Signer",
                    text("Microsoft Windows Hardware Compatibility Publisher"),
                ),
            ]),
            row(&[
                ("DeviceName", text("Old dongle")),
                ("Manufacturer", text("Acme")),
                ("DriverVersion", text("1.0")),
                ("DriverDate", text("20150101000000.******+000")),
                ("DeviceClass", text("USB")),
                ("InfName", text("oem9.inf")),
                ("HardWareID", text(r"USB\VID_1234&PID_5678")),
                ("IsSigned", Value::Bool(false)),
                ("Signer", Value::Null),
            ]),
        ];
        let drivers = from_rows(&rows);
        let wifi = drivers
            .iter()
            .find(|d| d.device == "Intel Wi-Fi")
            .expect("wifi");
        assert_eq!(wifi.hardware_id, r"PCI\VEN_8086&DEV_2723&SUBSYS_00748086");
        assert_eq!(wifi.signed, Some(true));
        assert!(wifi.signer.starts_with("Microsoft"));
        let dongle = drivers
            .iter()
            .find(|d| d.device == "Old dongle")
            .expect("dongle");
        assert_eq!(
            (dongle.signed, dongle.hardware_id.as_str()),
            (Some(false), r"USB\VID_1234&PID_5678")
        );
        let report = analyze(drivers, TODAY());
        assert_eq!(report.unsigned, 1);
        assert!(
            report
                .drivers
                .iter()
                .any(|a| a.unsigned && a.driver.device == "Old dongle")
        );
    }

    #[test]
    fn devices_with_problems_are_read_and_explained() {
        let entry = |name: &str, code: i64| {
            row(&[
                ("Name", text(name)),
                ("ConfigManagerErrorCode", Value::Int(code)),
            ])
        };
        let problems = problems_from(&[
            entry("Unknown device", 28),
            entry("Camera", 10),
            entry("Fine", 0),
        ]);
        assert_eq!(problems.len(), 2);
        assert_eq!(problems[0].device, "Camera");
        assert!(problems[0].meaning().contains("cannot start"));
        assert!(problems[1].meaning().contains("No driver"));
        assert_eq!(problems_from(&[]), Vec::new());
        assert_eq!(
            Problem {
                device: "x".into(),
                code: 999
            }
            .meaning(),
            "Windows reports a problem with this device."
        );
    }

    #[test]
    fn the_search_link_is_encoded_and_uses_the_hardware_id() {
        let mut d = driver("Intel(R) Wi-Fi 6 AX201", "Intel & Co", "2020-01-01", "NET");
        d.hardware_id = r"PCI\VEN_8086&DEV_2723".into();
        let url = search_url(&d);
        assert!(url.starts_with("https://www.bing.com/search?q=Intel+%26+Co+Intel%28R%29+Wi-Fi+6+AX201+PCI%5CVEN_8086%26DEV_2723+driver+download"), "{url}");
        assert!(!url.contains(' '));
    }

    #[test]
    fn the_saved_report_lists_problems_and_every_driver_without_breaking_the_table() {
        let mut dongle = driver("Pipe|Device", "Acme", "2015-01-01", "USB");
        dongle.signed = Some(false);
        let mut report = analyze(vec![dongle], TODAY());
        report.problems = vec![Problem {
            device: "Camera".into(),
            code: 10,
        }];
        let text = report.markdown(TODAY());
        assert!(text.contains("# FusionPC driver report"));
        assert!(text.contains("**Camera** (code 10)"), "{text}");
        assert!(text.contains("| Pipe/Device | Acme |"), "{text}");
        assert!(text.contains("not signed"), "{text}");
        assert!(text.contains("1 unsigned"));
    }

    fn page_driver(device: &str, maker: &str, date: &str, class: &str) -> Driver {
        Driver {
            device: device.into(),
            maker: maker.into(),
            version: "1.0".into(),
            date: crate::dates::Date::parse(date),
            class: class.into(),
            inf: String::new(),
            hardware_id: String::new(),
            signed: Some(true),
            signer: String::new(),
        }
    }

    fn page_report() -> DriverReport {
        let today = crate::dates::Date::parse("2026-10-25").expect("date");
        analyze(
            vec![
                page_driver("Graphics", "Maker", "2019-01-01", "DISPLAY"),
                page_driver("Sound", "Maker", "2023-06-01", "MEDIA"),
                page_driver("Mouse", "Microsoft", "2006-06-21", "MOUSE"),
                page_driver("Camera", "Maker", "2026-01-01", "CAMERA"),
            ],
            today,
        )
    }

    #[test]
    fn the_short_list_holds_old_and_aging_drivers() {
        let report = page_report();
        let names: Vec<&str> = shown(&report, false)
            .iter()
            .map(|(_, a)| a.driver.device.as_str())
            .collect();
        assert_eq!(names, ["Graphics", "Sound"]);
        assert_eq!(shown(&report, true).len(), 4);
    }

    #[test]
    fn the_mix_counts_each_kind_in_a_fixed_order() {
        assert_eq!(
            mix(&page_report()),
            [
                (Freshness::Windows, 1),
                (Freshness::Current, 1),
                (Freshness::Aging, 1),
                (Freshness::Old, 1)
            ]
        );
    }

    #[test]
    fn a_driver_line_gives_maker_version_and_age() {
        let today = crate::dates::Date::parse("2026-10-25").expect("date");
        let a = assess(
            &page_driver("Graphics", "Maker", "2026-10-22", "DISPLAY"),
            today,
        );
        assert_eq!(
            driver_line(&a, today),
            "Maker \u{b7} version 1.0 \u{b7} 2026-10-22 (3 days ago) \u{b7} matters most"
        );
    }

    #[test]
    fn the_summary_names_what_is_worth_checking() {
        assert!(summary(None).starts_with("Asking"));
        let report = Ok(page_report());
        assert!(
            summary(Some(&report)).starts_with("2 important drivers worth checking, of 4 in all.")
        );
    }
}
