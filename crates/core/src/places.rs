//! Windows' own folders as Windows itself reports them, never from the environment.
//!
//! A person's environment is built partly from `HKCU\Environment`, which any program they run may
//! write, and an elevated FusionPC inherits it. So `%SystemRoot%` or `%ProgramFiles%` there may
//! point anywhere; where it matters for safety (which folders are protected), FusionPC asks
//! Windows too.

/// The variables [`windows_says`] answers.
pub const MACHINE_VARIABLES: &[&str] = &[
    "SystemRoot",
    "windir",
    "SystemDrive",
    "ProgramFiles",
    "ProgramW6432",
    "ProgramFiles(x86)",
    "ProgramData",
    "ALLUSERSPROFILE",
];

/// The value Windows itself gives for one of [`MACHINE_VARIABLES`] (any case); `None` for any
/// other name, or when Windows will not say. Shaped like an environment lookup, so it can stand
/// in for one.
pub fn windows_says(name: &str) -> Option<String> {
    let is = |wanted: &str| name.eq_ignore_ascii_case(wanted);
    let path = if is("SystemRoot") || is("windir") {
        fusionpc_win::windows_folder()?
    } else if is("SystemDrive") {
        let windows = fusionpc_win::windows_folder()?
            .to_string_lossy()
            .into_owned();
        return windows
            .get(..2)
            .filter(|d| d.ends_with(':'))
            .map(str::to_string);
    } else if is("ProgramFiles") || is("ProgramW6432") {
        fusionpc_win::system::program_files_folder().ok()?
    } else if is("ProgramFiles(x86)") {
        fusionpc_win::system::program_files_x86_folder().ok()?
    } else if is("ProgramData") || is("ALLUSERSPROFILE") {
        fusionpc_win::system::program_data_folder().ok()?
    } else {
        return None;
    };
    Some(path.to_string_lossy().into_owned()).filter(|p| !p.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_names_its_own_folders_and_nothing_else() {
        for name in MACHINE_VARIABLES {
            let value = windows_says(name).unwrap_or_default();
            assert!(!value.is_empty(), "{name}");
        }
        assert_eq!(windows_says("systemroot"), windows_says("SystemRoot"));
        assert_eq!(windows_says("SystemDrive").map(|d| d.len()), Some(2));
        assert_eq!(windows_says("USERPROFILE"), None);
        assert_eq!(windows_says("TEMP"), None);
    }
}
