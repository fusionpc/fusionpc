//! The last care pass: the extras (startup items switched off, optimizations switched on) that were
//! applied together with a clean, so one button can put them all back. Cleaned files cannot be
//! brought back; the record says only what can be.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pass {
    /// Names of the startup items that were switched off.
    #[serde(default)]
    pub startup_off: Vec<String>,
    /// Ids of the optimizations that were switched on.
    #[serde(default)]
    pub tweaks_on: Vec<String>,
}

impl Pass {
    pub fn is_empty(&self) -> bool {
        self.startup_off.is_empty() && self.tweaks_on.is_empty()
    }
}

fn path(dir: &Path) -> PathBuf {
    dir.join("last-pass.json")
}

/// The saved pass. No file means none; a damaged file is an error and is never overwritten by
/// `load`.
pub fn load(dir: &Path) -> io::Result<Pass> {
    match fs::read_to_string(path(dir)) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the last-pass file is damaged: {e}"),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Pass::default()),
        Err(e) => Err(e),
    }
}

/// Saves the pass, replacing the previous one (only the last pass can be undone at once).
pub fn save(dir: &Path, pass: &Pass) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let temporary = path(dir).with_extension("json.tmp");
    fs::write(
        &temporary,
        serde_json::to_string_pretty(pass).map_err(io::Error::other)?,
    )?;
    fs::rename(&temporary, path(dir))
}

/// Forgets the saved pass (after it was undone).
pub fn clear(dir: &Path) -> io::Result<()> {
    let file = path(dir);
    if !file.exists() {
        return Ok(());
    }
    let outcome = crate::delete::delete_path(&file, &std::sync::atomic::AtomicBool::new(false))?;
    if outcome.root_removed {
        Ok(())
    } else {
        Err(io::Error::other("could not forget the last pass"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn a_pass_is_saved_loaded_replaced_and_cleared() {
        let dir = TempDir::new();
        assert!(load(dir.path()).expect("none").is_empty());
        let first = Pass {
            startup_off: vec!["Spotify".into()],
            tweaks_on: vec!["faster-menus".into()],
        };
        save(dir.path(), &first).expect("saves");
        assert_eq!(load(dir.path()).expect("loads"), first);
        let second = Pass {
            startup_off: Vec::new(),
            tweaks_on: vec!["no-suggestions".into()],
        };
        save(dir.path(), &second).expect("replaces");
        assert_eq!(load(dir.path()).expect("loads"), second);
        clear(dir.path()).expect("clears");
        assert!(load(dir.path()).expect("none").is_empty());
        clear(dir.path()).expect("clearing nothing is fine");
    }

    #[test]
    fn a_damaged_file_is_an_error_and_stays() {
        let dir = TempDir::new();
        fs::write(path(dir.path()), "{ nope").expect("write");
        assert!(load(dir.path()).is_err());
        assert_eq!(
            fs::read_to_string(path(dir.path())).expect("read"),
            "{ nope"
        );
    }
}
