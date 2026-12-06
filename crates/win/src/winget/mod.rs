//! WinGet's own COM interface (`Microsoft.Management.Deployment`, served by App Installer), used
//! instead of starting `winget.exe`. Windows starts WinGet's server for the call, as it does for
//! any out-of-process COM object; FusionPC starts no program itself.
//!
//! WinGet refuses this interface to elevated callers, so an elevated FusionPC does not call these
//! directly: `fusionpc_core::winget` hands the call to FusionPC's command line started at normal
//! rights. Called elevated anyway, they fail and the error says so.

/// The error when WinGet said an update worked but the newer version is still waiting.
pub const UPDATE_NOT_APPLIED: &str = "Windows did not apply the update, most likely because the \
     program is open. Close it and update again.";

/// Said before the command a person can run in a terminal opened as administrator, when only
/// that can do what was asked; [`admin_command`] finds the command again.
pub const RUN_AS_ADMIN: &str = "In a terminal opened as administrator, run: ";

/// The command after [`RUN_AS_ADMIN`] in an error, to the end of its line, for a Copy button.
pub fn admin_command(error: &str) -> Option<&str> {
    let (_, rest) = error.split_once(RUN_AS_ADMIN)?;
    let command = rest.lines().next()?.trim();
    (!command.is_empty()).then_some(command)
}

/// What `winget` would be run with to do the same, for a person to run it themselves.
/// The `winget upgrade` command to copy for an update, to exactly `to`'s version and catalog when
/// one is given (a catalog `""` is any), so running it never installs a newer one.
fn upgrade_command(id: &str, to: Option<(&str, &str)>) -> String {
    match to {
        None => command_for("upgrade", id, &[]),
        Some((version, catalog)) => {
            let version = format!("\"{version}\"");
            let mut extra = vec!["--version", version.as_str()];
            if !catalog.is_empty() {
                extra.extend(["--source", catalog]);
            }
            command_for("upgrade", id, &extra)
        }
    }
}

fn command_for(verb: &str, id: &str, extra: &[&str]) -> String {
    let mut words = vec!["winget", verb, "--id", id, "--exact"];
    words.extend_from_slice(extra);
    words.join(" ")
}

/// The error when the package removes the version already installed before installing the new
/// one, and Windows refused: almost always because removing it takes administrator rights, which
/// Windows cannot ask for while WinGet works silently (Windows Installer's error 1730, which
/// WinGet passes on as 1603). `command` does the same where Windows can ask.
fn old_version_not_removed(command: &str) -> String {
    format!(
        "Windows could not remove the version already installed, which this package does \
         before installing the new one. That usually takes administrator rights, which Windows \
         cannot ask for while WinGet works silently, and FusionPC gives WinGet normal rights \
         even when it runs as administrator. {RUN_AS_ADMIN}{command}"
    )
}

/// Windows Installer's general error (1603) from an install or update: most often the program is
/// installed for everyone and changing it takes administrator rights, which Windows cannot ask for
/// while WinGet works silently, or the program is open. `command` does the same where Windows can
/// ask.
fn installer_general_error(command: &str) -> String {
    format!(
        "The installer stopped with Windows Installer's general error (1603). If the program is \
         open, close it and try again. Otherwise it is most likely installed for everyone, which \
         takes administrator rights to change, and FusionPC gives WinGet normal rights even when \
         it runs as administrator. {RUN_AS_ADMIN}{command}"
    )
}

/// Windows' "administrator privileges are required" (0x80073D28), which an MSIX package installed
/// for everyone gives when it is changed at normal rights.
const ADMIN_REQUIRED: u32 = 0x8007_3D28;

/// Whether Windows refused the install or update for want of administrator rights, as the
/// installer's exit code (`installer`) or WinGet's own error (`extended`).
fn needs_admin_rights(installer: u32, extended: u32) -> bool {
    installer == ADMIN_REQUIRED || extended == ADMIN_REQUIRED
}

/// The error when Windows refused for want of administrator rights. `command` does the same in a
/// terminal opened as administrator.
fn admin_rights_required(command: &str) -> String {
    format!(
        "Windows needs administrator rights to change this program, because it is installed for \
         everyone. {RUN_AS_ADMIN}{command}"
    )
}

/// An installer's or uninstaller's (`what`) exit code in plain words, where Windows gives the
/// code a meaning a person can act on: 1602 (Windows Installer) and 1223 mean the person
/// cancelled it, 1618 that another installation is running.
fn installer_failed(what: &str, code: u32) -> String {
    match code {
        1602 | 1223 => format!("Its {what} was cancelled."),
        1618 => "Another installation is running. Try again once it has finished.".into(),
        _ => {
            let mut first = what.chars();
            let what: String = first
                .next()
                .map(|c| c.to_uppercase().chain(first).collect())
                .unwrap_or_default();
            format!("{what} failed with exit code {code}.")
        }
    }
}

/// A program WinGet knows on this PC.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Installed {
    /// The WinGet id (`7zip.7zip`) when WinGet matched the program to its catalog, else a local
    /// id (`ARP\Machine\X64\…`, `MSIX\…`).
    pub id: String,
    /// The name Windows lists it under (the installed copy's, else the catalog's).
    pub name: String,
    pub version: String,
    /// The newest version in the catalog, when it is newer than the installed one.
    pub update: Option<String>,
    /// The catalog that newer version comes from (`winget`, `msstore`), when WinGet says.
    #[serde(default)]
    pub source: Option<String>,
}

/// Whether WinGet is on this PC: App Installer, which serves its interface, is installed for this
/// person. Read-only; a fraction of a second.
pub fn available() -> bool {
    crate::packages::installed().is_ok_and(|packages| {
        packages
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case("Microsoft.DesktopAppInstaller"))
    })
}

/// The programs installed on this PC, matched to the WinGet catalog the way `winget list` does.
/// Seconds (the catalog may be refreshed first); read-only.
pub fn installed() -> Result<Vec<Installed>, String> {
    imp::installed()
}

/// Installs the WinGet package with exactly this id from the `winget` catalog, silently, with
/// its agreements accepted (what `winget install --id <id> --exact --source winget --silent
/// --accept-package-agreements --accept-source-agreements` does). Minutes; waits until WinGet has
/// finished. The error is WinGet's reason in plain words. Callers decide which ids are allowed.
pub fn install(id: &str) -> Result<(), String> {
    imp::install(id, "winget", false)
}

/// [`install`] from the `msstore` catalog (Microsoft Store packages, ids like `XPDNZJFNCR1B07`),
/// as `winget install --source msstore` does. The Store's terms are accepted with the source's.
pub fn install_from_store(id: &str) -> Result<(), String> {
    imp::install(id, "msstore", false)
}

/// [`install`] over a program that is already there, as `winget install --force` does: the
/// installer runs again, which puts back files a half removal took. `store` picks the Microsoft
/// Store's catalog.
pub fn reinstall(id: &str, store: bool) -> Result<(), String> {
    imp::install(id, if store { "msstore" } else { "winget" }, true)
}

/// Updates the installed program WinGet knows by exactly this id to the catalog's newest version,
/// silently, with its agreements accepted (what `winget upgrade --id <id> --exact --silent ...`
/// does). Minutes; waits until WinGet has finished.
pub fn upgrade(id: &str) -> Result<(), String> {
    imp::upgrade(id, None)
}

/// [`upgrade`], to exactly this version from this catalog (`""`: whichever catalog WinGet has
/// it from), never a newer one that came out since the person reviewed it (what `winget upgrade
/// --id <id> --exact --version <version> --source <catalog>` does). An error, and nothing
/// changed, when WinGet no longer offers it.
pub fn upgrade_to(id: &str, version: &str, catalog: &str) -> Result<(), String> {
    imp::upgrade(id, Some((version, catalog)))
}

/// Downloads the Windows Installer package (`.msi`) of exactly this version of an installed
/// program, for an install for everyone on the PC, into the folder `into`, without installing it
/// (what `winget download --id <id> --exact --version <version> --scope machine` does). WinGet
/// checks the file against the hash in its catalog. The path of the package; [`NOT_MSI`] when
/// the program's installer for this version is not one.
pub fn download_msi(
    id: &str,
    version: &str,
    catalog: &str,
    into: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    imp::download_msi(id, version, catalog, into)
}

/// The error when a program's installer is not a Windows Installer package.
pub const NOT_MSI: &str = "This program's installer is not a Windows Installer package (.msi).";

/// The `.msi` file among `files`, when there is exactly one.
fn the_msi(files: &[std::path::PathBuf]) -> Result<std::path::PathBuf, String> {
    let mut found = files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("msi")));
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one.clone()),
        _ => Err(NOT_MSI.into()),
    }
}

/// Removes the installed program WinGet knows by exactly this id, silently (what `winget uninstall
/// --id <id> --exact --silent` does). For programs WinGet installed itself, such as portable ones,
/// whose only registered uninstall command is `winget uninstall ...`. Waits until WinGet has
/// finished; the error is WinGet's reason in plain words.
pub fn uninstall(id: &str) -> Result<(), String> {
    imp::uninstall(id)
}

#[cfg(windows)]
#[allow(
    dead_code,
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    unsafe_op_in_unsafe_fn,
    unused_qualifications,
    clippy::all,
    clippy::pedantic,
    clippy::undocumented_unsafe_blocks
)]
mod bindings {
    // The one Windows type the generated code names without defining it.
    use windows::System::ProcessorArchitecture;

    include!("bindings.rs");
}

#[cfg(windows)]
mod imp {
    use windows::Win32::{CoCreateInstance, CoInitializeEx};
    use windows::core::{GUID, HSTRING, Interface};

    use super::bindings::{
        CatalogPackage, CompareResult, CompositeSearchBehavior, ConnectResultStatus,
        CreateCompositePackageCatalogOptions, DownloadOptions, DownloadResultStatus,
        FindPackagesOptions, FindPackagesResultStatus, InstallOptions, InstallResult,
        InstallResultStatus, PackageCatalog, PackageCatalogReference, PackageFieldMatchOption,
        PackageInstallMode, PackageInstallScope, PackageManager, PackageMatchField,
        PackageMatchFilter, PackageUninstallMode, PackageVersionId, UninstallOptions,
        UninstallResult, UninstallResultStatus,
    };
    use super::{Installed, UPDATE_NOT_APPLIED};

    // COINIT_MULTITHREADED and CLSCTX_LOCAL_SERVER (their headers are not among the features this
    // crate takes).
    const MULTITHREADED: u32 = 0;
    const LOCAL_SERVER: u32 = 4;
    /// The class ids App Installer registers for WinGet's server (its `AppxManifest.xml`).
    const PACKAGE_MANAGER: GUID = GUID::from_u128(0xC53A4F16_787E_42A4_B304_29EFFB4BF597);
    const FIND_PACKAGES_OPTIONS: GUID = GUID::from_u128(0x572DED96_9C60_4526_8F92_EE7D91D38C1A);
    const COMPOSITE_OPTIONS: GUID = GUID::from_u128(0x526534B8_7E46_47C8_8416_B1685C327D37);
    const INSTALL_OPTIONS: GUID = GUID::from_u128(0x1095F097_EB96_453B_B4E6_1613637F3B14);
    const UNINSTALL_OPTIONS: GUID = GUID::from_u128(0xE1D9A11E_9F85_4D87_9C17_2B93143ADB8D);
    const PACKAGE_MATCH_FILTER: GUID = GUID::from_u128(0xD02C9DAF_99DC_429C_B503_4E504E4AB000);
    const DOWNLOAD_OPTIONS: GUID = GUID::from_u128(0x4CBABE76_7322_4BE4_9CEA_2589A80682DC);
    /// The access-denied error WinGet's server gives an elevated caller.
    const ACCESS_DENIED: i32 = 0x8007_0005_u32 as i32;

    fn create<T: Interface>(class: &GUID) -> Result<T, String> {
        // SAFETY: initializes COM for this thread; a second call only returns a status.
        let _ = unsafe { CoInitializeEx(None, MULTITHREADED) };
        // SAFETY: `class` is one of WinGet's registered class ids and `T` the interface it
        // serves; no outer object.
        unsafe { CoCreateInstance(class, None, LOCAL_SERVER) }.map_err(|e| {
            if e.code().0 == ACCESS_DENIED {
                "WinGet does not answer programs running as administrator".to_string()
            } else {
                format!("WinGet is not available ({})", e.message())
            }
        })
    }

    /// WinGet's metadata file, which Windows reads to pass calls between this program and WinGet's
    /// server. A program that is not itself a Store package has it found only in its own folder,
    /// so it is copied there from App Installer (again when App Installer's copy changes).
    fn metadata_ready() -> Result<(), String> {
        const FILE: &str = "Microsoft.Management.Deployment.winmd";
        let here = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.join(FILE)))
            .ok_or("cannot tell where FusionPC runs from")?;
        let source = crate::packages::installed()?
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case("Microsoft.DesktopAppInstaller"))
            .and_then(|p| p.location)
            .map(|folder| std::path::Path::new(&folder).join(FILE))
            .filter(|file| file.is_file())
            .ok_or("WinGet (App Installer) is not installed")?;
        let same =
            |a: &std::path::Path, b: &std::path::Path| match (std::fs::read(a), std::fs::read(b)) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            };
        if !same(&source, &here) {
            std::fs::copy(&source, &here)
                .map_err(|e| format!("cannot copy WinGet's {FILE} next to FusionPC: {e}"))?;
        }
        Ok(())
    }

    fn fail(e: windows::core::Error) -> String {
        e.message()
    }

    /// WinGet's package manager, ready to call.
    fn manager() -> Result<PackageManager, String> {
        metadata_ready()?;
        create(&PACKAGE_MANAGER)
    }

    /// The catalog called `name` (`winget` or `msstore`), its agreements accepted
    /// (`--accept-source-agreements`).
    fn source(manager: &PackageManager, name: &str) -> Result<PackageCatalogReference, String> {
        let source = manager
            .GetPackageCatalogByName(&HSTRING::from(name))
            .map_err(fail)?;
        source.SetAcceptSourceAgreements(true).map_err(fail)?;
        Ok(source)
    }

    fn connect(reference: &PackageCatalogReference) -> Result<PackageCatalog, String> {
        let connected = reference.Connect().map_err(fail)?;
        if connected.Status().map_err(fail)? != ConnectResultStatus::Ok {
            return Err("WinGet could not open its catalog".into());
        }
        connected.PackageCatalog().map_err(fail)
    }

    /// The programs installed on this PC, each matched to the `winget` catalog, or the Store's,
    /// where it can be (what `winget list` and `winget upgrade` search).
    fn installed_catalog(manager: &PackageManager) -> Result<PackageCatalog, String> {
        let options: CreateCompositePackageCatalogOptions = create(&COMPOSITE_OPTIONS)?;
        let catalogs = options.Catalogs().map_err(fail)?;
        catalogs.Append(&source(manager, "winget")?).map_err(fail)?;
        // The Store's catalog may be switched off by a policy; the list works without it.
        if let Ok(store) = source(manager, "msstore") {
            _ = catalogs.Append(&store);
        }
        options
            .SetCompositeSearchBehavior(CompositeSearchBehavior::LocalCatalogs)
            .map_err(fail)?;
        connect(
            &manager
                .CreateCompositePackageCatalog(&options)
                .map_err(fail)?,
        )
    }

    /// The packages in `catalog` matching `filter` (all of them when there is none). By index:
    /// WinGet's list does not hand out an iterator across processes.
    fn find(
        catalog: &PackageCatalog,
        filter: Option<&PackageMatchFilter>,
    ) -> Result<Vec<CatalogPackage>, String> {
        let options: FindPackagesOptions = create(&FIND_PACKAGES_OPTIONS)?;
        if let Some(filter) = filter {
            options
                .Selectors()
                .map_err(fail)?
                .Append(filter)
                .map_err(fail)?;
        }
        let found = catalog.FindPackages(&options).map_err(fail)?;
        if found.Status().map_err(fail)? != FindPackagesResultStatus::Ok {
            return Err("WinGet could not search its catalog".into());
        }
        let matches = found.Matches().map_err(fail)?;
        let mut packages = Vec::new();
        for index in 0..matches.Size().map_err(fail)? {
            // A package WinGet cannot describe right now is skipped.
            if let Ok(package) = matches.GetAt(index).and_then(|m| m.CatalogPackage()) {
                packages.push(package);
            }
        }
        Ok(packages)
    }

    /// The one package with exactly this id, as `--exact` finds it.
    fn exactly(catalog: &PackageCatalog, id: &str) -> Result<CatalogPackage, String> {
        let filter: PackageMatchFilter = create(&PACKAGE_MATCH_FILTER)?;
        filter.SetField(PackageMatchField::Id).map_err(fail)?;
        filter
            .SetOption(PackageFieldMatchOption::Equals)
            .map_err(fail)?;
        filter.SetValue(&HSTRING::from(id)).map_err(fail)?;
        let mut found = find(catalog, Some(&filter))?;
        if found.len() != 1 {
            return Err(format!("WinGet has no package with the id {id}"));
        }
        Ok(found.remove(0))
    }

    /// Silent, with the package's agreements accepted (`--silent --accept-package-agreements`).
    fn silent() -> Result<InstallOptions, String> {
        let options: InstallOptions = create(&INSTALL_OPTIONS)?;
        options
            .SetPackageInstallMode(PackageInstallMode::Silent)
            .map_err(fail)?;
        options.SetAcceptPackageAgreements(true).map_err(fail)?;
        Ok(options)
    }

    /// An install's or update's result in plain words.
    fn outcome(result: &InstallResult, doing: &str, command: &str) -> Result<(), String> {
        let status = result.Status().map_err(fail)?;
        if status == InstallResultStatus::Ok {
            return Ok(());
        }
        let installer = result.InstallerErrorCode().unwrap_or(0);
        let extended = result
            .ExtendedErrorCode()
            .map(|code| code.message())
            .unwrap_or_default();
        // 0x8A150011: the file at the publisher's address is not the one the package list vouches
        // for (the publisher replaced it without the list catching up). WinGet refuses it.
        let hash_mismatch = result
            .ExtendedErrorCode()
            .is_ok_and(|code| code.0 as u32 == 0x8A15_0011);
        // 0x8A150030: running the uninstall command failed, here the previous version's.
        let old_not_removed = result
            .ExtendedErrorCode()
            .is_ok_and(|code| code.0 as u32 == 0x8A15_0030);
        let extended_code = result.ExtendedErrorCode().map_or(0, |code| code.0 as u32);
        Err(match status {
            _ if old_not_removed => super::old_version_not_removed(command),
            _ if super::needs_admin_rights(installer, extended_code) => {
                super::admin_rights_required(command)
            }
            // The installer says Windows must restart first (a program removed earlier left files
            // in use): its own exit code means nothing to a person.
            InstallResultStatus::InstallError if result.RebootRequired().unwrap_or(false) => {
                "The installer needs Windows restarted first (a program removed earlier is still \
                 being cleared away). Restart, then install again."
                    .into()
            }
            InstallResultStatus::InstallError if installer == 1603 => {
                super::installer_general_error(command)
            }
            InstallResultStatus::InstallError if installer != 0 => {
                super::installer_failed("installer", installer)
            }
            InstallResultStatus::BlockedByPolicy => "Blocked by a policy on this PC.".into(),
            InstallResultStatus::DownloadError if hash_mismatch => {
                "The file the publisher serves is not the one the package list vouches for (a \
                 newer version, most likely), so it was not installed. Try again later or get \
                 it from the publisher's website."
                    .into()
            }
            InstallResultStatus::DownloadError => format!("The download failed. {extended}")
                .trim()
                .to_string(),
            InstallResultStatus::NoApplicableInstallers => {
                "This package has no installer for this PC.".into()
            }
            InstallResultStatus::NoApplicableUpgrade => {
                "No newer version applies to this PC.".into()
            }
            InstallResultStatus::PackageAgreementsNotAccepted => {
                "The package's agreements were not accepted.".into()
            }
            _ if !extended.trim().is_empty() => extended,
            _ => format!("WinGet could not {doing} it (status {}).", status.0),
        })
    }

    /// An uninstall's result in plain words.
    fn removed(result: &UninstallResult) -> Result<(), String> {
        let status = result.Status().map_err(fail)?;
        if status == UninstallResultStatus::Ok {
            return Ok(());
        }
        let uninstaller = result.UninstallerErrorCode().unwrap_or(0);
        let extended = result
            .ExtendedErrorCode()
            .map(|code| code.message())
            .unwrap_or_default();
        Err(match status {
            UninstallResultStatus::UninstallError if uninstaller != 0 => {
                super::installer_failed("uninstaller", uninstaller)
            }
            UninstallResultStatus::BlockedByPolicy => "Blocked by a policy on this PC.".into(),
            _ if !extended.trim().is_empty() => extended,
            _ => format!("WinGet could not remove it (status {}).", status.0),
        })
    }

    pub fn installed() -> Result<Vec<Installed>, String> {
        let manager = manager()?;
        let mut list = Vec::new();
        for package in find(&installed_catalog(&manager)?, None)? {
            let (Ok(id), Ok(name)) = (package.Id(), package.Name()) else {
                continue;
            };
            let installed = package.InstalledVersion().ok();
            let version = installed
                .as_ref()
                .and_then(|v| v.Version().ok())
                .map(|v| v.to_string_lossy())
                .unwrap_or_default();
            // `Name` is the catalog's name once WinGet has matched the program (Adobe's Reader is
            // "Adobe Acrobat Reader (64-bit)" there but "Adobe Acrobat (64-bit)" in Windows), so
            // the installed copy's own name comes first, as Installed apps shows it.
            let name = installed
                .as_ref()
                .and_then(|v| v.DisplayName().ok())
                .map(|n| n.to_string_lossy())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| name.to_string_lossy());
            let newer = package
                .IsUpdateAvailable()
                .unwrap_or(false)
                .then(|| package.DefaultInstallVersion())
                .and_then(Result::ok);
            let update = newer
                .as_ref()
                .and_then(|v| v.Version().ok())
                .map(|v| v.to_string_lossy());
            let source = newer
                .as_ref()
                .and_then(|v| v.PackageCatalog().ok())
                .and_then(|c| c.Info().ok())
                .and_then(|i| i.Name().ok())
                .map(|n| n.to_string_lossy());
            list.push(Installed {
                id: id.to_string_lossy(),
                name,
                version,
                update,
                source,
            });
        }
        Ok(list)
    }

    pub fn install(id: &str, catalog: &str, force: bool) -> Result<(), String> {
        let manager = manager()?;
        let package = exactly(&connect(&source(&manager, catalog)?)?, id)?;
        let options = silent()?;
        if force {
            options.SetForce(true).map_err(fail)?;
        }
        let result = manager
            .InstallPackageAsync(&package, &options)
            .and_then(|operation| operation.join())
            .map_err(fail)?;
        let mut extra = Vec::new();
        if catalog != "winget" {
            extra.extend(["--source", catalog]);
        }
        if force {
            extra.push("--force");
        }
        outcome(
            &result,
            "install",
            &super::command_for("install", id, &extra),
        )
    }

    pub fn uninstall(id: &str) -> Result<(), String> {
        let manager = manager()?;
        let package = exactly(&installed_catalog(&manager)?, id)?;
        let options: UninstallOptions = create(&UNINSTALL_OPTIONS)?;
        options
            .SetPackageUninstallMode(PackageUninstallMode::Silent)
            .map_err(fail)?;
        let result = manager
            .UninstallPackageAsync(&package, &options)
            .and_then(|operation| operation.join())
            .map_err(fail)?;
        removed(&result)
    }

    pub fn upgrade(id: &str, to: Option<(&str, &str)>) -> Result<(), String> {
        let manager = manager()?;
        let package = exactly(&installed_catalog(&manager)?, id)?;
        if !package.IsUpdateAvailable().map_err(fail)? {
            return Err("No newer version is available.".into());
        }
        let options = silent()?;
        if let Some((version, catalog)) = to {
            options
                .SetPackageVersionId(&version_id(&package, version, catalog)?)
                .map_err(fail)?;
        }
        let result = manager
            .UpgradePackageAsync(&package, &options)
            .and_then(|operation| operation.join())
            .map_err(fail)?;
        outcome(&result, "update", &super::upgrade_command(id, to))?;
        // WinGet can say Ok when Windows refused the new version: an MSIX app (Windows Terminal,
        // say) that is open stops Windows from registering it (0x80073D02), and WinGet still
        // reports success. So the update counts only once the installed version is the one asked
        // for, or, without one, once no newer version is waiting.
        let fresh = self::manager()?;
        let after = exactly(&installed_catalog(&fresh)?, id)?;
        let applied = match to {
            // WinGet's own comparison: `2.0` asked for is `2.0.0` installed.
            Some((version, _)) => after
                .InstalledVersion()
                .and_then(|v| v.CompareToVersion(&HSTRING::from(version)))
                .is_ok_and(|c| c == CompareResult::Equal),
            None => !after.IsUpdateAvailable().map_err(fail)?,
        };
        if !applied {
            return Err(UPDATE_NOT_APPLIED.into());
        }
        Ok(())
    }

    pub fn download_msi(
        id: &str,
        version: &str,
        catalog: &str,
        into: &std::path::Path,
    ) -> Result<std::path::PathBuf, String> {
        let manager = manager()?;
        let package = exactly(&installed_catalog(&manager)?, id)?;
        let options: DownloadOptions = create(&DOWNLOAD_OPTIONS)?;
        options
            .SetPackageVersionId(&version_id(&package, version, catalog)?)
            .map_err(fail)?;
        options
            .SetScope(PackageInstallScope::SystemOrUnknown)
            .map_err(fail)?;
        options.SetSkipDependencies(true).map_err(fail)?;
        options.SetAcceptPackageAgreements(true).map_err(fail)?;
        options
            .SetDownloadDirectory(&HSTRING::from(into.as_os_str()))
            .map_err(fail)?;
        let result = manager
            .DownloadPackageAsync(&package, &options)
            .and_then(|operation| operation.join())
            .map_err(fail)?;
        match result.Status().map_err(fail)? {
            DownloadResultStatus::Ok => {}
            DownloadResultStatus::NoApplicableInstallers => return Err(super::NOT_MSI.into()),
            DownloadResultStatus::BlockedByPolicy => {
                return Err("The PC's policy does not allow WinGet to download it.".into());
            }
            DownloadResultStatus::DownloadError => {
                return Err("WinGet could not download the installer, or it did not match the                             catalog's hash."
                    .into());
            }
            other => return Err(format!("WinGet could not download it ({})", other.0)),
        }
        let files: Vec<std::path::PathBuf> = std::fs::read_dir(into)
            .map_err(|e| format!("could not read {}: {e}", into.display()))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .take(64)
            .collect();
        super::the_msi(&files)
    }

    /// WinGet's key for exactly this version of the package from this catalog (`""`: any).
    fn version_id(
        package: &CatalogPackage,
        version: &str,
        catalog: &str,
    ) -> Result<PackageVersionId, String> {
        let versions = package.AvailableVersions().map_err(fail)?;
        for index in 0..versions.Size().map_err(fail)? {
            let Ok(key) = versions.GetAt(index) else {
                continue;
            };
            if !key.Version().is_ok_and(|v| v.to_string_lossy() == version) {
                continue;
            }
            let from = package
                .GetPackageVersionInfo(&key)
                .and_then(|info| info.PackageCatalog())
                .and_then(|c| c.Info())
                .and_then(|info| info.Name())
                .map(|name| name.to_string_lossy());
            if catalog.is_empty() || from.is_ok_and(|name| name.eq_ignore_ascii_case(catalog)) {
                return Ok(key);
            }
        }
        Err(format!(
            "WinGet no longer offers version {version}; nothing was changed."
        ))
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Installed;

    pub fn installed() -> Result<Vec<Installed>, String> {
        Err("WinGet exists only on Windows".into())
    }

    pub fn install(_id: &str, _catalog: &str, _force: bool) -> Result<(), String> {
        Err("WinGet exists only on Windows".into())
    }

    pub fn download_msi(
        _id: &str,
        _version: &str,
        _catalog: &str,
        _into: &std::path::Path,
    ) -> Result<std::path::PathBuf, String> {
        Err("WinGet is only on Windows".into())
    }

    pub fn upgrade(_id: &str, _to: Option<(&str, &str)>) -> Result<(), String> {
        Err("WinGet exists only on Windows".into())
    }

    pub fn uninstall(_id: &str) -> Result<(), String> {
        Err("WinGet exists only on Windows".into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_download_of_a_program_winget_does_not_have_fetches_nothing() {
        let dir = std::env::temp_dir().join(format!("fusionpc-dl-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        assert!(download_msi("FusionPC.No.Such.Program", "1.0", "", &dir).is_err());
        assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0), 0);
        #[allow(clippy::disallowed_methods)] // test-only removal of its own empty scratch folder
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn only_a_single_windows_installer_package_is_taken_from_a_download() {
        use std::path::PathBuf;
        let msi = PathBuf::from(r"C:\d\PdfCraft 0.23.2.MSI");
        let yaml = PathBuf::from(r"C:\d\ArtCraft.PdfCraft_0.23.2.yaml");
        assert_eq!(the_msi(&[yaml.clone(), msi.clone()]), Ok(msi.clone()));
        assert_eq!(the_msi(std::slice::from_ref(&yaml)), Err(NOT_MSI.into()));
        assert_eq!(
            the_msi(&[PathBuf::from(r"C:\d\setup.exe")]),
            Err(NOT_MSI.into())
        );
        assert_eq!(the_msi(&[msi.clone(), msi]), Err(NOT_MSI.into()));
    }

    #[test]
    fn the_command_to_copy_keeps_the_reviewed_version_and_catalog() {
        assert_eq!(
            upgrade_command("Mozilla.Firefox", None),
            "winget upgrade --id Mozilla.Firefox --exact"
        );
        assert_eq!(
            upgrade_command("Mozilla.Firefox", Some(("133.0", "winget"))),
            "winget upgrade --id Mozilla.Firefox --exact --version \"133.0\" --source winget"
        );
        assert_eq!(
            upgrade_command("Acme.Tool", Some(("2.0 (stable)", ""))),
            "winget upgrade --id Acme.Tool --exact --version \"2.0 (stable)\""
        );
    }

    #[test]
    #[ignore = "asks this PC's WinGet; run with --ignored"]
    fn this_pc_lists_its_programs_with_winget_ids() {
        let list = installed().expect("WinGet answers");
        assert!(!list.is_empty());
        assert!(
            list.iter()
                .any(|p| p.id.contains('.') && !p.id.contains('\\'))
        );
        for p in &list {
            eprintln!("{} | {} | {} | {:?}", p.id, p.name, p.version, p.update);
        }
    }

    #[test]
    #[ignore = "asks this PC's WinGet; run with --ignored"]
    fn an_id_winget_does_not_have_installs_nothing_and_says_so() {
        let why = install("FusionPC.NoSuchPackage").expect_err("nothing to install");
        eprintln!("{why}");
        assert!(
            why.contains("no package with the id FusionPC.NoSuchPackage"),
            "{why}"
        );
        let why = upgrade("FusionPC.NoSuchPackage").expect_err("nothing to update");
        assert!(
            why.contains("no package with the id FusionPC.NoSuchPackage"),
            "{why}"
        );
    }
}

#[cfg(test)]
mod messages {
    use super::*;

    #[test]
    fn the_command_to_run_as_administrator_is_found_again_and_only_there() {
        let said = old_version_not_removed(&command_for("upgrade", "Rustlang.Rust.MSVC", &[]));
        assert_eq!(
            admin_command(&said),
            Some("winget upgrade --id Rustlang.Rust.MSVC --exact")
        );
        assert!(!said.contains("  "), "{said}");
        let store = command_for(
            "install",
            "XPDNZJFNCR1B07",
            &["--source", "msstore", "--force"],
        );
        assert_eq!(
            store,
            "winget install --id XPDNZJFNCR1B07 --exact --source msstore --force"
        );
        let two = format!(
            "Rust could not be updated: {said}
App B could not be updated: busy"
        );
        assert_eq!(
            admin_command(&two),
            Some("winget upgrade --id Rustlang.Rust.MSVC --exact")
        );
        assert_eq!(admin_command("Installer failed with exit code 1603."), None);
        assert_eq!(admin_command(RUN_AS_ADMIN), None);
    }

    #[test]
    fn a_cancelled_installer_says_so_and_other_codes_keep_their_number() {
        assert_eq!(
            installer_failed("installer", 1602),
            "Its installer was cancelled."
        );
        assert_eq!(
            installer_failed("uninstaller", 1223),
            "Its uninstaller was cancelled."
        );
        assert!(installer_failed("installer", 1618).starts_with("Another installation"));
        assert_eq!(
            installer_failed("installer", 1603),
            "Installer failed with exit code 1603."
        );
        assert_eq!(
            installer_failed("uninstaller", 3),
            "Uninstaller failed with exit code 3."
        );
        assert_eq!(installer_failed("", 3), " failed with exit code 3.");
    }

    #[test]
    fn a_refusal_for_want_of_admin_rights_offers_the_admin_command() {
        // As the Updates page showed it: the installer's exit code 2147958056.
        assert!(needs_admin_rights(2_147_958_056, 0));
        assert!(needs_admin_rights(0, 0x8007_3D28));
        assert!(!needs_admin_rights(1603, 0));
        assert!(!needs_admin_rights(0, 0));
        // 0x80073D02, the app is open: not a matter of rights.
        assert!(!needs_admin_rights(0x8007_3D02, 0x8007_3D02));
        let said = admin_rights_required(&command_for("upgrade", "Microsoft.WSL", &[]));
        assert!(said.contains("administrator rights"), "{said}");
        assert!(!said.contains("2147958056"), "{said}");
        assert_eq!(
            admin_command(&said),
            Some("winget upgrade --id Microsoft.WSL --exact")
        );
    }

    #[test]
    fn the_general_installer_error_says_what_to_do_and_offers_the_admin_command() {
        let command = command_for("upgrade", "ArtCraft.PdfCraft", &[]);
        let said = installer_general_error(&command);
        assert!(said.contains("1603"), "{said}");
        assert!(said.contains("close it"), "{said}");
        assert_eq!(
            admin_command(&said),
            Some("winget upgrade --id ArtCraft.PdfCraft --exact")
        );
    }
}
