//! What this PC is: the Windows version, how old the install is, and the processor
//! architecture. Read from the registry, so it can be tested with a fake.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fusionpc_win::{Architecture, Platform};
use serde::Serialize;

use crate::catalog::Catalog;
use crate::dates::Date;
use crate::registry::{Hive, Registry, View};

const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

#[derive(Debug, Clone, Serialize)]
pub struct SystemInfo {
    /// For example `Windows 11 Pro`.
    pub name: String,
    /// For example `25H2`.
    pub display_version: String,
    pub build: Option<u32>,
    /// The revision number after the build (`26200.1234`).
    pub revision: Option<u32>,
    /// When this copy of Windows was installed or last upgraded by a feature update.
    pub installed: Option<Date>,
    pub platform: Platform,
}

impl SystemInfo {
    /// Like `Windows 11 Pro 25H2 (build 26200.1234), Arm64`.
    pub fn summary(&self) -> String {
        let mut text = self.name.clone();
        if !self.display_version.is_empty() {
            text.push(' ');
            text.push_str(&self.display_version);
        }
        if let Some(build) = self.build {
            text.push_str(&format!(" (build {build}"));
            if let Some(revision) = self.revision {
                text.push_str(&format!(".{revision}"));
            }
            text.push(')');
        }
        text.push_str(&format!(", {}", architecture_label(self.platform.native)));
        if self.platform.emulated {
            text.push_str(" (this app runs emulated)");
        }
        text
    }
}

pub fn architecture_label(architecture: Architecture) -> &'static str {
    match architecture {
        Architecture::X86 => "32-bit x86",
        Architecture::X64 => "x64",
        Architecture::Arm64 => "Arm64",
        Architecture::Unknown => "unknown processor",
    }
}

/// Reads the Windows version from the registry.
pub fn read(reg: &dyn Registry, platform: Platform) -> SystemInfo {
    let get = |name: &str| {
        reg.get(Hive::LocalMachine, View::Native, CURRENT_VERSION, name)
            .ok()
            .flatten()
    };
    let text = |name: &str| get(name).and_then(|v| v.as_string()).unwrap_or_default();
    let number = |name: &str| get(name).and_then(|v| v.as_dword());
    let build: Option<u32> = text("CurrentBuildNumber").trim().parse().ok();
    // The registry still says "Windows 10" for Windows 11, so go by the build number.
    let mut name = text("ProductName");
    if build.is_some_and(|b| b >= 22_000) {
        name = name.replace("Windows 10", "Windows 11");
    }
    let display_version = {
        let v = text("DisplayVersion");
        if v.is_empty() { text("ReleaseId") } else { v }
    };
    SystemInfo {
        name,
        display_version,
        build,
        revision: number("UBR"),
        installed: number("InstallDate")
            .map(|secs| Date::local(UNIX_EPOCH + Duration::from_secs(u64::from(secs)))),
        platform,
    }
}

/// The real PC.
pub fn read_here() -> SystemInfo {
    read(&crate::registry::SystemRegistry, fusionpc_win::platform())
}

/// When Microsoft stops sending security updates for a Windows build (Home and Pro editions), as
/// far as FusionPC knows. Builds not listed are unknown, not unsupported. Dates come from
/// Microsoft's lifecycle pages and can be out of date; the report says so.
pub fn end_of_servicing(build: u32) -> Option<Date> {
    let (year, month, day) = match build {
        19_044 => (2023, 6, 13),  // Windows 10 21H2
        19_045 => (2025, 10, 14), // Windows 10 22H2
        22_000 => (2023, 10, 10), // Windows 11 21H2
        22_621 => (2024, 10, 8),  // Windows 11 22H2
        22_631 => (2025, 11, 11), // Windows 11 23H2
        26_100 => (2026, 10, 13), // Windows 11 24H2
        26_200 => (2027, 10, 12), // Windows 11 25H2
        _ => return None,
    };
    Date::new(year, month, day)
}

/// Removes the catalog rules that do not apply to this PC (another processor, a newer Windows).
pub fn apply_to_catalog(catalog: &mut Catalog, info: &SystemInfo) {
    catalog.retain_applicable(info.platform.native.name(), info.build);
}

/// A convenience for the front ends: the catalog, filtered for this PC. Run as another account
/// than the person at the desktop ([`crate::elevation`]), the rules for a person's own files are
/// left out, since they would clean that account's profile.
pub fn catalog_for_this_pc(mut catalog: Catalog) -> Catalog {
    apply_to_catalog(&mut catalog, &read_here());
    if crate::elevation::current().machine_only() {
        catalog
            .rules
            .retain(|rule| rule.scope != crate::catalog::Scope::User);
    }
    catalog
}

/// Today, in this PC's time zone.
pub fn today() -> Date {
    Date::local(SystemTime::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Value;
    use crate::registry::fake::FakeRegistry;

    fn platform(native: Architecture, emulated: bool) -> Platform {
        Platform { native, emulated }
    }

    fn windows_11() -> FakeRegistry {
        let reg = FakeRegistry::default();
        let (h, v) = (Hive::LocalMachine, View::Native);
        reg.put_string(h, v, CURRENT_VERSION, "ProductName", "Windows 10 Pro");
        reg.put_string(h, v, CURRENT_VERSION, "DisplayVersion", "25H2");
        reg.put_string(h, v, CURRENT_VERSION, "CurrentBuildNumber", "26200");
        reg.put(h, v, CURRENT_VERSION, "UBR", Value::dword(7171));
        reg.put(
            h,
            v,
            CURRENT_VERSION,
            "InstallDate",
            Value::dword(1_700_000_000),
        );
        reg
    }

    #[test]
    fn windows_11_is_recognised_by_its_build_even_though_the_registry_says_10() {
        let info = read(&windows_11(), platform(Architecture::Arm64, false));
        assert_eq!(info.name, "Windows 11 Pro");
        assert_eq!(info.build, Some(26_200));
        assert_eq!(info.revision, Some(7171));
        assert_eq!(info.installed, Date::new(2023, 11, 14));
        assert_eq!(
            info.summary(),
            "Windows 11 Pro 25H2 (build 26200.7171), Arm64"
        );
    }

    #[test]
    fn an_emulated_app_is_called_out() {
        let info = read(&windows_11(), platform(Architecture::Arm64, true));
        assert!(info.summary().ends_with("Arm64 (this app runs emulated)"));
    }

    #[test]
    fn a_missing_registry_gives_a_blank_but_usable_description() {
        let info = read(&FakeRegistry::default(), platform(Architecture::X64, false));
        assert_eq!(info.build, None);
        assert_eq!(info.summary(), ", x64");
    }

    #[test]
    fn end_of_servicing_is_known_for_listed_builds_only() {
        assert_eq!(end_of_servicing(19_045), Date::new(2025, 10, 14));
        assert!(end_of_servicing(12_345).is_none());
    }

    #[test]
    fn rules_for_other_processors_and_newer_windows_are_dropped() {
        let text = serde_json::json!({
            "version": 1,
            "protected_paths": [r"C:\Windows\System32"],
            "rules": [
                rule("everywhere", serde_json::json!([])),
                rule("arm-only", serde_json::json!(["arm64"])),
                rule("x64-only", serde_json::json!(["x64"])),
            ],
        })
        .to_string();
        let catalog = Catalog::from_json(&text).expect("valid");
        let mut arm = catalog.clone();
        arm.retain_applicable("arm64", Some(26_200));
        let ids: Vec<&str> = arm.rules.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["everywhere", "arm-only"]);
        let mut x64 = catalog;
        x64.retain_applicable("x64", None);
        assert_eq!(x64.rules.len(), 2);
    }

    fn rule(id: &str, architectures: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "id": id, "name": id, "category": "system-temp", "description": "d",
            "risk": "safe", "default_selected": true, "scope": "user",
            "regenerates": true, "source": "windows-convention", "verified": false,
            "architectures": architectures,
            "targets": [{"type": "glob", "path": r"C:\x\**"}],
        })
    }
}
