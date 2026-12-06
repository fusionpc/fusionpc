//! Repairing WinGet when it stops answering: Windows registers App Installer, the app that brings
//! WinGet, again for the person, from the copy already on the PC (what
//! `Add-AppxPackage -RegisterByFamilyName -MainPackage Microsoft.DesktopAppInstaller_8wekyb3d8bbwe`
//! does), through Windows' package manager. No PowerShell and no program is started. When App
//! Installer is not on the PC at all, the person gets its Microsoft Store page.

/// App Installer's package family.
pub const FAMILY: &str = "Microsoft.DesktopAppInstaller_8wekyb3d8bbwe";

/// App Installer's page in the Microsoft Store app.
pub const STORE_PAGE: &str = "ms-windows-store://pdp/?ProductId=9NBLGGH4NNS1";

/// Said when App Installer is not on the PC.
pub const NOT_ON_THIS_PC: &str =
    "App Installer, which brings WinGet, is not on this PC. Get it from the Microsoft Store.";

/// Said when FusionPC runs as administrator: the repair is for the account FusionPC runs as,
/// which may not be the one signed in, and WinGet answers only at normal rights.
pub const NOT_AS_ADMINISTRATOR: &str = "Repair WinGet works for the account it runs as. Open \
     FusionPC without administrator rights, as the person whose WinGet does not work, and repair \
     it there.";

/// Registers App Installer again and checks that WinGet answers. What happened in plain words.
/// Refused when FusionPC runs as administrator ([`NOT_AS_ADMINISTRATOR`]). Not undone: removing
/// the registration again would take WinGet away from the account; the audit log records it.
pub fn repair() -> Result<String, String> {
    let result = repair_as(
        fusionpc_win::is_elevated(),
        &fusionpc_win::packages::register_again,
        &|| fusionpc_win::winget::installed().map(|_| ()),
    );
    crate::audit::record(
        crate::audit::Kind::Program,
        "repair",
        "WinGet (App Installer)",
        None,
        Some("asked Windows to register App Installer again for this account".into()),
        result.as_ref().map(|_| ()).map_err(Clone::clone),
    );
    result
}

/// [`repair_with`], refused when `elevated` says FusionPC runs as administrator.
fn repair_as(
    elevated: Option<bool>,
    register: &dyn Fn(&str) -> Result<(), String>,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<String, String> {
    if elevated == Some(true) {
        return Err(NOT_AS_ADMINISTRATOR.into());
    }
    repair_with(register, check)
}

/// [`repair`], with the registration and the check passed in (so tests change nothing).
pub fn repair_with(
    register: &dyn Fn(&str) -> Result<(), String>,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<String, String> {
    match register(FAMILY) {
        Ok(()) => {}
        Err(e) if e == fusionpc_win::packages::NOT_ON_THIS_PC => return Err(NOT_ON_THIS_PC.into()),
        Err(e) => {
            return Err(format!(
                "Windows could not register App Installer again: {e}"
            ));
        }
    }
    match check() {
        Ok(()) => Ok("App Installer is registered again, and WinGet answers.".into()),
        Err(e) => Err(format!(
            "App Installer is registered again, but WinGet still does not answer ({e}). \
             Updating App Installer from the Microsoft Store usually fixes this."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repair_registers_app_installer_and_says_whether_winget_answers_now() {
        let registered = std::cell::RefCell::new(Vec::new());
        let register = |family: &str| {
            registered.borrow_mut().push(family.to_string());
            Ok(())
        };
        assert_eq!(
            repair_with(&register, &|| Ok(())),
            Ok("App Installer is registered again, and WinGet answers.".into())
        );
        assert_eq!(*registered.borrow(), vec![FAMILY.to_string()]);
        let still = repair_with(&register, &|| Err("no answer".into())).unwrap_err();
        assert!(
            still.contains("still does not answer (no answer)"),
            "{still}"
        );
        assert!(still.contains("Microsoft Store"), "{still}");
    }

    #[test]
    fn as_administrator_nothing_is_registered_or_asked() {
        let touched = std::cell::Cell::new(false);
        let register = |_: &str| {
            touched.set(true);
            Ok(())
        };
        let check = || {
            touched.set(true);
            Ok(())
        };
        assert_eq!(
            repair_as(Some(true), &register, &check),
            Err(NOT_AS_ADMINISTRATOR.into())
        );
        assert!(!touched.get());
        // At normal rights, or when Windows cannot say, it goes ahead.
        assert!(repair_as(Some(false), &register, &check).is_ok());
        assert!(repair_as(None, &register, &check).is_ok());
        assert!(touched.get());
    }

    #[test]
    fn without_app_installer_the_store_is_named_and_winget_is_not_asked() {
        let asked = std::cell::Cell::new(false);
        let check = || {
            asked.set(true);
            Ok(())
        };
        let missing = |_: &str| Err(fusionpc_win::packages::NOT_ON_THIS_PC.to_string());
        assert_eq!(repair_with(&missing, &check), Err(NOT_ON_THIS_PC.into()));
        let refused = |_: &str| Err("access denied".to_string());
        assert_eq!(
            repair_with(&refused, &check),
            Err("Windows could not register App Installer again: access denied".into())
        );
        assert!(!asked.get());
    }
}
