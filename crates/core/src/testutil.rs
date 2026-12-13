//! Helpers shared by the unit tests: scratch directories, junctions, and small catalogs.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use crate::Catalog;

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A scratch directory under the system temp dir, removed on drop. Dropping removes
/// junctions without following them.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("fusionpc-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        TempDir(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Writes `bytes` bytes of `x` to `rel` under the directory, creating parents.
    pub fn write(&self, rel: &str, bytes: usize) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, vec![b'x'; bytes]).expect("write");
        path
    }

    /// Environment lookup that resolves `%ROOT%` to this directory.
    pub fn env(&self) -> impl Fn(&str) -> Option<String> + use<> {
        let root = self.0.to_string_lossy().into_owned();
        move |name: &str| (name == "ROOT").then(|| root.clone())
    }
}

impl Drop for TempDir {
    // Test-only: removes the scratch directory this test created under the system temp dir.
    // `remove_dir_all` does not follow junctions, so a link inside it is removed, not its target.
    #[allow(clippy::disallowed_methods)]
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// Test-only: marks a file offline, as a cloud file kept only online is marked (`attrib +O`), so
// code that must not read such a file can be tested without a cloud provider.
#[cfg(windows)]
#[allow(clippy::disallowed_methods)]
pub fn mark_offline(file: &Path) {
    let status = std::process::Command::new("attrib")
        .arg("+O")
        .arg(file)
        .output()
        .expect("run attrib");
    assert!(status.status.success(), "attrib failed: {status:?}");
    let meta = std::fs::metadata(file).expect("metadata");
    assert!(
        crate::paths::is_cloud_placeholder(&meta),
        "not marked offline"
    );
}

// Test-only: `mklink /J` is the simplest way to create a junction without extra dependencies.
#[cfg(windows)]
#[allow(clippy::disallowed_methods)]
pub fn make_junction(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .expect("run mklink");
    assert!(status.status.success(), "mklink failed: {status:?}");
}

/// A valid catalog with the given extra protected paths and rules.
pub fn catalog(root: &Path, protected: &[&str], rules: Value) -> Catalog {
    let _ = root;
    // The catalog must always name at least one protected path.
    let mut all_protected = vec![r"C:\Windows\System32"];
    all_protected.extend_from_slice(protected);
    let text = json!({
        "version": 1,
        "protected_paths": all_protected,
        "rules": rules,
    })
    .to_string();
    Catalog::from_json(&text).expect("test catalog is valid")
}

/// A safe, preselected, user-scope rule with one target.
pub fn rule(id: &str, target: Value) -> Value {
    json!({
        "id": id, "name": id, "category": "system-temp", "description": "d",
        "risk": "safe", "default_selected": true, "scope": "user",
        "regenerates": true, "source": "windows-convention", "verified": false,
        "targets": [target],
    })
}

/// Like [`rule`], with the fields in `overrides` (a JSON object) replacing or adding to it.
pub fn rule_with(id: &str, target: Value, overrides: Value) -> Value {
    let mut r = rule(id, target);
    if let (Some(base), Some(extra)) = (r.as_object_mut(), overrides.as_object()) {
        for (k, v) in extra {
            base.insert(k.clone(), v.clone());
        }
    }
    r
}
