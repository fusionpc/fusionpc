//! Whose things FusionPC may change: everything, or only the machine's when it runs as another
//! account than the person at the desktop.
//!
//! On a standard account, "Run as administrator" asks for an administrator's password and starts
//! FusionPC as that administrator. Its Temp folder, browsers, `HKEY_CURRENT_USER` and AppData are
//! then the administrator's, not the person's: per-user cleaning, traces and tweaks would change
//! the wrong profile and report success. So in that case only machine-wide work is done.

use std::sync::OnceLock;

/// What FusionPC may change in this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// It runs as the person at the desktop: everything.
    Everything,
    /// It runs as `account`, another account than the person at the desktop: only what belongs
    /// to the whole machine.
    MachineOnly { account: String },
}

impl Scope {
    pub fn machine_only(&self) -> bool {
        matches!(self, Scope::MachineOnly { .. })
    }

    /// Why per-user work is turned off, for the person; `None` when it is not.
    pub fn note(&self) -> Option<String> {
        match self {
            Scope::Everything => None,
            Scope::MachineOnly { account } => Some(format!(
                "FusionPC runs as {account}, not as you: changes to your own things (your Temp folder, browsers, settings) would go to {account}'s profile instead, so they are turned off. Start FusionPC normally to change yours."
            )),
        }
    }
}

/// The scope from the SIDs of this process's user and the desktop's user, and this process's
/// account name.
pub fn scope(process_sid: &str, desktop_sid: &str, account: &str) -> Scope {
    if process_sid.eq_ignore_ascii_case(desktop_sid) {
        Scope::Everything
    } else {
        Scope::MachineOnly {
            account: account.to_string(),
        }
    }
}

/// This run's scope, read once. Everything when Windows cannot say (no desktop: the scheduled
/// care task, a service), since the process then works for its own account.
pub fn current() -> &'static Scope {
    static CURRENT: OnceLock<Scope> = OnceLock::new();
    CURRENT.get_or_init(|| {
        // Debug builds only: shows this mode without a second account, to look at the pages.
        if cfg!(debug_assertions)
            && let Ok(account) = std::env::var("FUSIONPC_PREVIEW_OTHER_ACCOUNT")
        {
            return Scope::MachineOnly { account };
        }
        from_windows()
    })
}

fn from_windows() -> Scope {
    match fusionpc_win::unelevated::accounts() {
        Ok(found) => scope(
            &found.process_sid,
            &found.desktop_sid,
            &found.process_account,
        ),
        Err(_) => Scope::Everything,
    }
}

/// The argument that marks the copy "Run as administrator" started; it waits for the old copy to
/// close before claiming the one window.
pub const AFTER_ELEVATION: &str = "--after-elevation";

/// The arguments for the copy "Run as administrator" starts, so it opens on `page`.
pub fn arguments_for(page: &str) -> String {
    format!("{AFTER_ELEVATION} --page={page}")
}

/// The page "Run as administrator" was pressed on, from the elevated copy's arguments
/// (`--page=NAME`). Only the copy started that way takes it, and only a plain lower case name;
/// anything else opens the Overview.
pub fn page_after_elevation(arguments: &[String]) -> Option<String> {
    if !arguments.iter().any(|a| a == AFTER_ELEVATION) {
        return None;
    }
    arguments
        .iter()
        .find_map(|a| a.strip_prefix("--page="))
        .filter(|name| {
            !name.is_empty() && name.len() <= 24 && name.bytes().all(|b| b.is_ascii_lowercase())
        })
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_account_than_the_desktops_may_change_only_the_machine() {
        let me = "S-1-5-21-1-2-3-1001";
        let admin = "S-1-5-21-1-2-3-1002";
        assert_eq!(scope(me, me, r"PC\me"), Scope::Everything);
        assert_eq!(scope(me, &me.to_lowercase(), r"PC\me"), Scope::Everything);
        let other = scope(admin, me, r"PC\admin");
        assert!(other.machine_only());
        assert!(other.note().expect("a note").contains(r"PC\admin"));
        assert_eq!(Scope::Everything.note(), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_test_run_works_for_the_person_at_the_desktop() {
        assert!(!current().machine_only(), "{:?}", current());
    }
}

#[cfg(test)]
mod start_page_tests {
    use super::arguments_for;
    use super::page_after_elevation as page_from_arguments;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn only_the_elevated_copy_takes_a_plain_page_name() {
        let with_page = args(&["app.exe", "--after-elevation", "--page=security"]);
        assert_eq!(page_from_arguments(&with_page).as_deref(), Some("security"));
        // A start by hand, or a name that is not a plain tag, opens the Overview.
        assert_eq!(
            page_from_arguments(&args(&["app.exe", "--page=security"])),
            None
        );
        for bad in ["--page=", "--page=../x", "--page=Security", "--page=a b"] {
            assert_eq!(
                page_from_arguments(&args(&["app.exe", "--after-elevation", bad])),
                None
            );
        }
        assert_eq!(
            page_from_arguments(&args(&["app.exe", "--after-elevation"])),
            None
        );
        let made: Vec<String> = std::iter::once("app.exe".to_string())
            .chain(arguments_for("startup").split(' ').map(String::from))
            .collect();
        assert_eq!(page_from_arguments(&made).as_deref(), Some("startup"));
    }
}
