//! The Store-style apps (packages) installed for the current person, read straight from Windows'
//! package manager, the same list `Get-AppxPackage` shows.

/// One installed package, as Windows describes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Package {
    /// Short name, like `Microsoft.BingWeather`.
    pub name: String,
    /// The exact installed version's name, like `Microsoft.BingWeather_4.53.51.0_x64__8wekyb3d8bbwe`.
    pub full_name: String,
    /// Who signed it, as a certificate subject (`CN=Microsoft Corporation, O=...`).
    pub publisher: String,
    pub version: String,
    /// The folder it is installed in.
    pub location: Option<String>,
    /// Signed as part of Windows: Windows does not let these be removed.
    pub system: bool,
    /// A library other apps use, not an app people start.
    pub framework: bool,
}

/// The main packages installed for the current person (no resource packs or bundles). Read-only;
/// needs no administrator rights.
pub fn installed() -> Result<Vec<Package>, String> {
    imp::installed()
}

/// Removes one package, by its full name, for the current person only (what
/// `Remove-AppxPackage -Package <full name>` does). Waits until Windows has finished; the error is
/// Windows' own explanation. Callers decide whether the package may be removed at all.
pub fn remove(full_name: &str) -> Result<(), String> {
    imp::remove(full_name)
}

#[cfg(windows)]
mod imp {
    use windows::ApplicationModel::PackageSignatureKind;
    use windows::Management::Deployment::{PackageManager, PackageTypes};
    use windows::core::HSTRING;

    use super::Package;

    pub fn installed() -> Result<Vec<Package>, String> {
        let manager = PackageManager::new().map_err(|e| e.message())?;
        // An empty user id means the person running this.
        let found = manager
            .FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main)
            .map_err(|e| e.message())?;
        let mut packages = Vec::new();
        for package in found {
            // A package Windows cannot describe (being installed or removed right now) is skipped.
            let Ok(id) = package.Id() else { continue };
            let (Ok(name), Ok(full_name)) = (id.Name(), id.FullName()) else {
                continue;
            };
            let version = id
                .Version()
                .map(|v| format!("{}.{}.{}.{}", v.Major, v.Minor, v.Build, v.Revision))
                .unwrap_or_default();
            packages.push(Package {
                name: name.to_string_lossy(),
                full_name: full_name.to_string_lossy(),
                publisher: id
                    .Publisher()
                    .map(|p| p.to_string_lossy())
                    .unwrap_or_default(),
                version,
                location: package
                    .InstalledPath()
                    .ok()
                    .map(|p| p.to_string_lossy())
                    .filter(|p| !p.is_empty()),
                system: package
                    .SignatureKind()
                    .is_ok_and(|kind| kind == PackageSignatureKind::System),
                framework: package.IsFramework().unwrap_or(false),
            });
        }
        Ok(packages)
    }

    pub fn remove(full_name: &str) -> Result<(), String> {
        let manager = PackageManager::new().map_err(|e| e.message())?;
        let result = manager
            .RemovePackageAsync(&HSTRING::from(full_name))
            .and_then(|operation| operation.join())
            .map_err(|e| e.message())?;
        // A finished removal can still report a failure in its result.
        match result.ExtendedErrorCode() {
            Ok(code) if code.is_err() => Err(result
                .ErrorText()
                .map(|t| t.to_string_lossy())
                .ok()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| code.message())),
            _ => Ok(()),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Package;

    pub fn installed() -> Result<Vec<Package>, String> {
        Err("Store apps exist only on Windows".into())
    }

    pub fn remove(_full_name: &str) -> Result<(), String> {
        Err("Store apps exist only on Windows".into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn this_pc_lists_its_apps_with_names_and_folders() {
        let packages = installed().expect("Windows lists its packages");
        assert!(!packages.is_empty(), "every Windows has some apps");
        assert!(packages.iter().all(|p| !p.name.is_empty()
            && p.full_name.starts_with(&p.name)
            && p.version.split('.').count() == 4));
        assert!(
            packages.iter().any(|p| p.system),
            "Windows' own apps are signed as such"
        );
    }

    #[test]
    fn removing_a_package_that_is_not_there_says_why_and_changes_nothing() {
        let why = remove("FusionPC.NotInstalled_1.0.0.0_x64__0000000000000")
            .expect_err("nothing to remove");
        assert!(!why.trim().is_empty());
    }
}
