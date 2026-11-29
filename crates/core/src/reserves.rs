//! Space Windows keeps for itself, which the person can take back: the hibernation file
//! (`hiberfil.sys`, needed by Hibernate and Fast startup) and reserved storage (about 7 GB kept
//! aside so updates have room). Both switch off to free the space and on again to put it back,
//! through FusionPC's own `hibernate` and `reserved-storage` actions ([`crate::builtin`]). Reading
//! changes nothing.

use std::io;
use std::path::PathBuf;

/// Microsoft's own figure for reserved storage; Windows offers no documented way to measure it.
pub const RESERVED_STORAGE_SIZE: &str = "About 7 GB";

/// Whether Windows keeps a hibernation file, and its size when it can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hibernation {
    pub on: bool,
    pub size: Option<u64>,
}

fn hiberfil(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let drive = env("SystemDrive")?;
    Some(PathBuf::from(format!(
        "{}\\hiberfil.sys",
        drive.trim_end_matches('\\')
    )))
}

/// Reads the hibernation state. Quick; no rights needed.
pub fn hibernation(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Hibernation> {
    crate::builtin::require_real_windows(env)?;
    let on = fusionpc_win::system::hibernation_on()?;
    let size = hiberfil(env)
        .filter(|_| on)
        .and_then(|path| std::fs::metadata(path).ok())
        .map(|m| m.len());
    Ok(Hibernation { on, size })
}

/// Whether reserved storage is on. A second or two; needs administrator rights.
pub fn reserved_storage(env: &dyn Fn(&str) -> Option<String>) -> io::Result<bool> {
    crate::builtin::require_real_windows(env)?;
    fusionpc_win::features::reserved_storage()
}

/// The `reserved-storage` action's arguments (after the program).
pub fn allowed(args: &[&str]) -> bool {
    matches!(args, ["reserved-storage", "on" | "off"])
}

/// What the hibernation switch row says under its name (short enough for one line).
pub fn hibernation_detail(state: &Hibernation) -> String {
    match (state.on, state.size) {
        (true, Some(size)) => format!(
            "hiberfil.sys takes {}. Off deletes it; Hibernate and Fast startup then stop.",
            crate::describe::human(size)
        ),
        (true, None) => {
            "Windows keeps hiberfil.sys. Off deletes it; Hibernate and Fast startup then stop."
                .into()
        }
        (false, _) => {
            "Off: there is no hiberfil.sys. On makes it again for Hibernate and Fast startup."
                .into()
        }
    }
}

/// What the reserved storage switch row says under its name (short enough for one line).
pub fn reserved_detail(on: bool) -> String {
    if on {
        format!(
            "{RESERVED_STORAGE_SIZE} kept aside for updates. Off frees it; on a full drive updates may then fail."
        )
    } else {
        format!(
            "Off: the space kept for updates ({}) is free. On sets it aside again.",
            RESERVED_STORAGE_SIZE.to_lowercase().replace("gb", "GB")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_on_and_off_are_allowed() {
        assert!(allowed(&["reserved-storage", "off"]));
        assert!(allowed(&["reserved-storage", "on"]));
        assert!(!allowed(&["reserved-storage", "maybe"]));
        assert!(!allowed(&["reserved-storage"]));
        assert!(!allowed(&["reserved-storage", "off", "/x"]));
    }

    #[test]
    fn the_hibernation_file_is_on_the_system_drive() {
        let env = |name: &str| (name == "SystemDrive").then(|| "D:".to_string());
        assert_eq!(hiberfil(&env), Some(PathBuf::from(r"D:\hiberfil.sys")));
    }

    #[test]
    fn the_details_say_what_off_costs() {
        let on = hibernation_detail(&Hibernation {
            on: true,
            size: Some(3 * 1024 * 1024 * 1024),
        });
        assert!(on.contains("hiberfil.sys takes 3"), "{on}");
        assert!(on.contains("Fast startup"));
        let off = hibernation_detail(&Hibernation {
            on: false,
            size: None,
        });
        assert!(off.starts_with("Off"));
        assert!(reserved_detail(true).contains("updates may then fail"));
        assert!(reserved_detail(true).starts_with("About 7 GB"));
        assert_eq!(
            reserved_detail(false),
            "Off: the space kept for updates (about 7 GB) is free. On sets it aside again."
        );
    }

    #[test]
    fn nothing_is_read_outside_the_real_windows() {
        let env = |name: &str| (name == "SystemRoot").then(|| r"C:\not-windows".to_string());
        assert!(hibernation(&env).is_err());
        assert!(reserved_storage(&env).is_err());
    }
}
