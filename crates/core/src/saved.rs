//! Saving a report or an export into the person's Documents folder (Downloads when Windows keeps
//! FusionPC out of Documents), under a dated name that never replaces an earlier file
//! (`FusionPC <what> <date>.md`, then ` (2)` and so on), and showing the folder that holds it.

use std::io::Write;
use std::path::{Path, PathBuf};

/// The person's Documents folder, as Windows says, else `Documents` in their own folder.
pub fn documents() -> Option<PathBuf> {
    fusionpc_win::system::documents_folder()
        .ok()
        .or_else(|| Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join("Documents")))
}

/// The person's Downloads folder, as Windows says. Windows' Controlled folder access guards
/// Documents but not Downloads.
pub fn downloads() -> Option<PathBuf> {
    fusionpc_win::system::downloads_folder().ok()
}

/// `FusionPC <what> <date>.<extension>`, or with ` (2)`, ` (3)` and so on when that name is taken.
pub fn free_name(folder: &Path, what: &str, date: &str, extension: &str) -> PathBuf {
    let first = folder.join(format!("FusionPC {what} {date}.{extension}"));
    if !first.exists() {
        return first;
    }
    (2..1000)
        .map(|n| folder.join(format!("FusionPC {what} {date} ({n}).{extension}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Writes `text` to a new file in `folder`, named for `what` and today with `extension`. Never
/// replaces a file that is already there.
pub fn save_file_in(
    folder: &Path,
    what: &str,
    extension: &str,
    text: &str,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let path = free_name(folder, what, &crate::system::today().to_string(), extension);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| refused(folder, &e))?;
    file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Why a new file could not be made in `folder`, which exists. Controlled folder access (Windows
/// Security's ransomware protection) answers "file not found" when it blocks a program.
fn refused(folder: &Path, error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => format!(
            "Windows would not let FusionPC write in {}. If Controlled folder access is on in \
             Windows Security, allow FusionPC there.",
            folder.display()
        ),
        _ => error.to_string(),
    }
}

/// Writes `text` into the first of `folders` that takes it; the first folder's error when none
/// does.
pub fn save_in_first(
    folders: &[PathBuf],
    what: &str,
    extension: &str,
    text: &str,
) -> Result<PathBuf, String> {
    let mut first = None;
    for folder in folders {
        match save_file_in(folder, what, extension, text) {
            Ok(path) => return Ok(path),
            Err(why) => {
                first.get_or_insert(why);
            }
        }
    }
    Err(first.unwrap_or_else(|| "Windows did not say where your Documents folder is".into()))
}

/// Writes the report into Documents.
pub fn save(what: &str, text: &str) -> Result<PathBuf, String> {
    save_as(what, "md", text)
}

/// Writes a file of any kind into Documents, under the same dated name; into Downloads when
/// Windows keeps FusionPC out of Documents.
pub fn save_as(what: &str, extension: &str, text: &str) -> Result<PathBuf, String> {
    let folders: Vec<PathBuf> = [documents(), downloads()].into_iter().flatten().collect();
    save_in_first(&folders, what, extension, text)
}

/// Opens the folder that holds a saved report.
pub fn show(path: &Path) {
    if let Some(folder) = path.parent() {
        _ = fusionpc_win::shell_open(&folder.to_string_lossy(), "");
    }
}

/// "Saved as <file> in <folder>.", short enough to leave room for Show in folder; the full path is
/// the tooltip.
pub fn saved_line(path: &Path) -> String {
    let name = |p: Option<&Path>| {
        p.and_then(Path::file_name)
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    };
    format!("Saved as {} in {}.", name(Some(path)), name(path.parent()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_report_never_replaces_an_earlier_one() {
        // Unique per run: a process id can come back, and with it an earlier run's files.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let folder =
            std::env::temp_dir().join(format!("fusionpc-report-{}-{stamp}", std::process::id()));
        let first = save_file_in(&folder, "health check", "md", "one").expect("first");
        let second = save_file_in(&folder, "health check", "md", "two").expect("second");
        assert_ne!(first, second);
        assert!(
            second
                .file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with(" (2).md"))
        );
        assert_eq!(std::fs::read_to_string(&first).expect("read"), "one");
        assert_eq!(std::fs::read_to_string(&second).expect("read"), "two");
        assert_eq!(
            saved_line(Path::new(
                r"C:\Users\me\Documents\FusionPC drivers 2026-10-25.md"
            )),
            "Saved as FusionPC drivers 2026-10-25.md in Documents."
        );
    }

    #[test]
    fn a_folder_that_refuses_the_file_hands_it_to_the_next() {
        let scratch = crate::testutil::TempDir::new();
        let root = scratch.path();
        // A file where the first folder should be: nothing can be made in it.
        let blocked = root.join("Documents");
        std::fs::write(&blocked, "not a folder").expect("blocker");
        let open = root.join("Downloads");
        let saved = save_in_first(&[blocked.clone(), open.clone()], "health check", "md", "x")
            .expect("saved in the second");
        assert_eq!(saved.parent(), Some(open.as_path()));
        let none = save_in_first(std::slice::from_ref(&blocked), "health check", "md", "x");
        assert!(none.is_err());
        assert!(save_in_first(&[], "health check", "md", "x").is_err());
        let said = refused(&open, &std::io::Error::from(std::io::ErrorKind::NotFound));
        assert!(said.contains("Controlled folder access"), "{said}");
    }
}
