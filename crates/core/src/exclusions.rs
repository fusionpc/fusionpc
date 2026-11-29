//! Persistent exclusions: paths the user never wants scanned or cleaned, kept in a small JSON file
//! (`%APPDATA%\FusionPC\exclusions.json`) that the CLI and the app share.
//!
//! Exclusions protect the user's data, so a file that exists but cannot be read or understood is an
//! error, never "no exclusions": the scan and clean refuse to continue until it is fixed.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::components_for_compare;

const FILE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct FileFormat {
    version: u32,
    paths: Vec<String>,
}

#[derive(Debug)]
pub enum ExclusionsError {
    Io(io::Error),
    /// The file is not valid JSON of the expected shape, or is from a newer version.
    Damaged(String),
    /// The path is empty or cannot be made absolute.
    BadPath(String),
}

impl fmt::Display for ExclusionsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExclusionsError::Io(e) => write!(f, "cannot use the exclusions file: {e}"),
            ExclusionsError::Damaged(why) => write!(f, "the exclusions file is damaged: {why}"),
            ExclusionsError::BadPath(why) => write!(f, "cannot exclude that path: {why}"),
        }
    }
}

impl std::error::Error for ExclusionsError {}

/// `%APPDATA%\FusionPC\exclusions.json`, if `APPDATA` is known.
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("FusionPC").join("exclusions.json"))
}

/// Reads the exclusions. A missing file means none; an unreadable or damaged one is an error.
pub fn load(path: &Path) -> Result<Vec<PathBuf>, ExclusionsError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(ExclusionsError::Io(e)),
    };
    let file: FileFormat =
        serde_json::from_str(&text).map_err(|e| ExclusionsError::Damaged(e.to_string()))?;
    if file.version > FILE_VERSION {
        return Err(ExclusionsError::Damaged(format!(
            "version {} is newer than this FusionPC understands",
            file.version
        )));
    }
    Ok(file.paths.into_iter().map(PathBuf::from).collect())
}

/// Writes the exclusions in one step (a temporary file renamed over the real one), so a crash
/// never leaves half a file.
pub fn save(path: &Path, paths: &[PathBuf]) -> Result<(), ExclusionsError> {
    let file = FileFormat {
        version: FILE_VERSION,
        paths: paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
    };
    let text =
        serde_json::to_string_pretty(&file).map_err(|e| ExclusionsError::Damaged(e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(ExclusionsError::Io)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, text).map_err(ExclusionsError::Io)?;
    std::fs::rename(&temporary, path).map_err(ExclusionsError::Io)
}

/// `path` made absolute, for storing and comparing.
pub fn normalize(path: &Path) -> Result<PathBuf, ExclusionsError> {
    if path.as_os_str().is_empty() {
        return Err(ExclusionsError::BadPath("the path is empty".to_string()));
    }
    std::path::absolute(path).map_err(|e| ExclusionsError::BadPath(e.to_string()))
}

fn same_path(a: &Path, b: &Path) -> bool {
    components_for_compare(&a.to_string_lossy()) == components_for_compare(&b.to_string_lossy())
}

/// Adds `path` unless it is already there (compared the way the cleaner compares paths: by
/// component, ignoring case). Returns whether it was added.
pub fn add(list: &mut Vec<PathBuf>, path: &Path) -> Result<bool, ExclusionsError> {
    let path = normalize(path)?;
    if list.iter().any(|existing| same_path(existing, &path)) {
        return Ok(false);
    }
    list.push(path);
    Ok(true)
}

/// Removes `path` if present. Returns whether anything was removed.
pub fn remove(list: &mut Vec<PathBuf>, path: &Path) -> Result<bool, ExclusionsError> {
    let path = normalize(path)?;
    let before = list.len();
    list.retain(|existing| !same_path(existing, &path));
    Ok(list.len() != before)
}

/// The saved exclusions followed by `extra` (for example `--exclude` on the command line), each
/// made absolute, without duplicates.
pub fn combined(saved: &[PathBuf], extra: &[PathBuf]) -> Result<Vec<PathBuf>, ExclusionsError> {
    let mut all = Vec::new();
    for path in saved.iter().chain(extra) {
        add(&mut all, path)?;
    }
    Ok(all)
}

/// The saved exclusions as a page shows them. No `APPDATA` or no file means none; a damaged file
/// is an error, never "no exclusions".
pub fn read_saved() -> Result<Vec<PathBuf>, String> {
    match default_path() {
        Some(path) => load(&path).map_err(|e| e.to_string()),
        None => Ok(Vec::new()),
    }
}

/// Saves `list` where the app and the command line read it.
pub fn save_list(list: &[PathBuf]) -> Result<(), String> {
    let path = default_path().ok_or("FusionPC could not find its data folder")?;
    save(&path, list).map_err(|e| e.to_string())
}

/// Adds what the person typed (or dropped) to `list` and saves it with `store`. The words say
/// why not: not a full path, already excluded, or not saved. Quotes around the path are dropped;
/// an empty entry does nothing.
pub fn add_typed(
    list: &mut Vec<PathBuf>,
    typed: &str,
    store: &dyn Fn(&[PathBuf]) -> Result<(), String>,
) -> Result<(), String> {
    let typed = typed.trim().trim_matches('"').trim();
    if typed.is_empty() {
        return Ok(());
    }
    let path = PathBuf::from(typed);
    if !path.is_absolute() {
        return Err(r"Type the full path, like C:\Users\you\Documents\Taxes.".into());
    }
    let mut changed = list.clone();
    match add(&mut changed, &path) {
        Ok(false) => Err(format!("{typed} is already excluded.")),
        Ok(true) => {
            store(&changed).map_err(|why| format!("The list could not be saved: {why}"))?;
            *list = changed;
            Ok(())
        }
        Err(why) => Err(why.to_string()),
    }
}

/// Takes the path at `index` off `list` and saves it with `store`.
pub fn remove_at(
    list: &mut Vec<PathBuf>,
    index: usize,
    store: &dyn Fn(&[PathBuf]) -> Result<(), String>,
) -> Result<(), String> {
    let Some(path) = list.get(index).cloned() else {
        return Ok(());
    };
    let mut changed = list.clone();
    if remove(&mut changed, &path).is_ok() {
        store(&changed).map_err(|why| format!("The list could not be saved: {why}"))?;
        *list = changed;
    }
    Ok(())
}

/// Starts a new, empty list in place of a damaged file, keeping the damaged one beside it
/// (`exclusions.json.damaged`).
pub fn start_over() -> Result<(), String> {
    let path = default_path().ok_or("FusionPC could not find its data folder")?;
    let kept = path.with_extension("json.damaged");
    std::fs::rename(&path, &kept).map_err(|e| e.to_string())?;
    save(&path, &[]).map_err(|e| e.to_string())
}

/// What an excluded path is, as the list says it.
pub fn kind(path: &Path) -> &'static str {
    if path.is_dir() {
        "Folder: everything in it is left alone"
    } else if path.is_file() {
        "File"
    } else {
        "Not on this PC right now (kept in case it comes back)"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn file(dir: &TempDir) -> PathBuf {
        dir.path().join("sub").join("exclusions.json")
    }

    #[test]
    fn a_missing_file_means_no_exclusions() {
        let dir = TempDir::new();
        assert!(load(&file(&dir)).expect("load").is_empty());
    }

    #[test]
    fn saved_exclusions_come_back_and_parents_are_created() {
        let dir = TempDir::new();
        let list = vec![
            PathBuf::from(r"C:\Keep\this"),
            PathBuf::from(r"D:\and\that"),
        ];
        save(&file(&dir), &list).expect("save");
        assert_eq!(load(&file(&dir)).expect("load"), list);
        assert!(
            !file(&dir).with_extension("json.tmp").exists(),
            "the temporary file is renamed away"
        );
    }

    #[test]
    fn a_damaged_file_is_an_error_not_an_empty_list() {
        let dir = TempDir::new();
        let path = dir.write("exclusions.json", 0);
        std::fs::write(&path, "{ not json").expect("write");
        assert!(matches!(load(&path), Err(ExclusionsError::Damaged(_))));
        std::fs::write(&path, r#"{"version": 99, "paths": []}"#).expect("write");
        assert!(matches!(load(&path), Err(ExclusionsError::Damaged(_))));
        std::fs::write(&path, r#"{"paths": []}"#).expect("write");
        assert!(
            matches!(load(&path), Err(ExclusionsError::Damaged(_))),
            "a file without a version is not trusted"
        );
    }

    #[test]
    fn a_folder_where_the_file_should_be_is_an_error() {
        let dir = TempDir::new();
        std::fs::create_dir_all(dir.path().join("exclusions.json")).expect("mkdir");
        assert!(load(&dir.path().join("exclusions.json")).is_err());
    }

    #[test]
    fn adding_ignores_case_and_duplicates_and_removing_finds_them() {
        let mut list = Vec::new();
        assert!(add(&mut list, Path::new(r"C:\Keep\This")).expect("add"));
        assert!(!add(&mut list, Path::new(r"c:\keep\this")).expect("add"));
        assert!(!add(&mut list, Path::new(r"C:\Keep\This\")).expect("add"));
        assert!(add(&mut list, Path::new(r"C:\Keep\That")).expect("add"));
        assert_eq!(list.len(), 2);
        assert!(remove(&mut list, Path::new(r"C:\KEEP\this")).expect("remove"));
        assert!(!remove(&mut list, Path::new(r"C:\KEEP\this")).expect("remove"));
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn an_empty_path_cannot_be_excluded() {
        let mut list = Vec::new();
        assert!(matches!(
            add(&mut list, Path::new("")),
            Err(ExclusionsError::BadPath(_))
        ));
    }

    #[test]
    fn combining_makes_paths_absolute_and_drops_duplicates() {
        let saved = vec![PathBuf::from(r"C:\Keep")];
        let extra = vec![PathBuf::from(r"c:\keep"), PathBuf::from("relative")];
        let all = combined(&saved, &extra).expect("combined");
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|p| p.is_absolute()));
    }

    #[test]
    fn a_typed_path_must_be_full_new_and_saved() {
        let saved = std::cell::RefCell::new(Vec::new());
        let store = |list: &[PathBuf]| {
            *saved.borrow_mut() = list.to_vec();
            Ok(())
        };
        let mut list = Vec::new();
        let why = add_typed(&mut list, "Documents", &store).expect_err("relative");
        assert!(why.contains("full path"));
        assert_eq!(add_typed(&mut list, "   ", &store), Ok(()));
        assert!(list.is_empty() && saved.borrow().is_empty());
        add_typed(&mut list, r#""C:\Data\Taxes""#, &store).expect("added");
        assert_eq!(list, [PathBuf::from(r"C:\Data\Taxes")]);
        assert_eq!(*saved.borrow(), list);
        let again = add_typed(&mut list, r"C:\Data\Taxes", &store).expect_err("twice");
        assert!(again.contains("already excluded"));
        let refuse = |_: &[PathBuf]| Err("disk full".to_string());
        let why = add_typed(&mut list, r"C:\Other", &refuse).expect_err("not saved");
        assert!(why.contains("disk full"));
        assert_eq!(list.len(), 1, "unchanged when not saved");
        remove_at(&mut list, 5, &store).expect("nothing to remove");
        remove_at(&mut list, 0, &store).expect("removed");
        assert!(list.is_empty() && saved.borrow().is_empty());
    }
}
