//! Extensions other programs registered for a browser in the registry: Edge and Chrome install
//! what is listed under their `Extensions` keys, Firefox what is under `Mozilla\Firefox\Extensions`,
//! and both Chromium browsers what an `ExtensionInstallForcelist` policy names. An uninstaller
//! that forgets its entry leaves the browser offering the extension again (Avira's Safe Shopping
//! and Password Manager in Edge, 2026-11-01), and Remove in the browser does not last.
//!
//! Removing an entry keeps a copy first, as Startup's Remove does: this account's entries in
//! `%APPDATA%\FusionPC`, entries for every account only in the folder administrators alone may
//! change (`regclean::machine_backup_dir`). Put back writes only to the places listed here, so an
//! edited copy cannot write anywhere else.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::extensions::Browser;
use crate::registry::{Hive, Registry, Value, View};

/// How a place lists its extensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// A sub-key per extension id, with `update_url` or `path` in it (Edge, Chrome).
    KeyPerId,
    /// A value per extension: its name is the id, its data the file (Firefox).
    ValuePerId,
    /// Numbered values of `id` or `id;update address` (a policy).
    Forcelist,
}

struct Place {
    browser: Browser,
    key: &'static str,
    shape: Shape,
}

const PLACES: &[Place] = &[
    Place {
        browser: Browser::Edge,
        key: r"Software\Microsoft\Edge\Extensions",
        shape: Shape::KeyPerId,
    },
    Place {
        browser: Browser::Chrome,
        key: r"Software\Google\Chrome\Extensions",
        shape: Shape::KeyPerId,
    },
    Place {
        browser: Browser::Firefox,
        key: r"Software\Mozilla\Firefox\Extensions",
        shape: Shape::ValuePerId,
    },
    Place {
        browser: Browser::Edge,
        key: r"Software\Policies\Microsoft\Edge\ExtensionInstallForcelist",
        shape: Shape::Forcelist,
    },
    Place {
        browser: Browser::Chrome,
        key: r"Software\Policies\Google\Chrome\ExtensionInstallForcelist",
        shape: Shape::Forcelist,
    },
];

/// The hives and views read: this account, and every account as 64-bit and 32-bit programs see
/// it (installers often write to the 32-bit view).
const WHERE: &[(Hive, View)] = &[
    (Hive::CurrentUser, View::Native),
    (Hive::LocalMachine, View::Native),
    (Hive::LocalMachine, View::Wow32),
];

/// One extension a program registered for a browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub browser: Browser,
    pub id: String,
    pub hive: Hive,
    pub view: View,
    /// The key the entry is in.
    pub key: String,
    /// The value that holds it (Firefox, a policy); `None` for a sub-key named by the id.
    pub value: Option<String>,
    /// Where the browser gets it: a store address, or a file.
    pub source: String,
    /// Set by a policy: the browser installs it and does not let it be removed.
    pub policy: bool,
}

impl Registration {
    /// Changing it needs administrator rights.
    pub fn needs_admin(&self) -> bool {
        self.hive == Hive::LocalMachine
    }

    /// Whether it installs from a file that is no longer there: the program that put it there
    /// is most likely gone.
    pub fn file_gone(&self, exists: &dyn Fn(&Path) -> bool) -> bool {
        let source = self.source.trim();
        !source.is_empty() && !source.contains("://") && !exists(Path::new(source))
    }

    /// Where it is, as Registry Editor shows it.
    pub fn place(&self) -> String {
        let hive = match self.hive {
            Hive::CurrentUser => "HKEY_CURRENT_USER",
            Hive::LocalMachine => "HKEY_LOCAL_MACHINE",
        };
        let key = match self.view {
            View::Wow32 => self.key.replacen("Software", r"Software\WOW6432Node", 1),
            View::Native => self.key.clone(),
        };
        match &self.value {
            Some(value) => format!(r"{hive}\{key} ({value})"),
            None => format!(r"{hive}\{key}\{}", self.id),
        }
    }

    fn same(&self, other: &Registration) -> bool {
        self.browser == other.browser
            && self.hive == other.hive
            && self.view == other.view
            && self.key.eq_ignore_ascii_case(&other.key)
            && self.id.eq_ignore_ascii_case(&other.id)
            && match (&self.value, &other.value) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (None, None) => true,
                _ => false,
            }
    }

    /// The place this entry claims to be in, when it is one of [`PLACES`] and its shape fits.
    fn known_place(&self) -> Option<&'static Place> {
        PLACES.iter().find(|p| {
            p.browser == self.browser
                && p.key.eq_ignore_ascii_case(&self.key)
                && (p.shape == Shape::KeyPerId) == self.value.is_none()
        })
    }
}

/// An extension id as browsers write them: letters, digits and a few signs, never a path.
fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.@{}".contains(c))
}

/// Every extension other programs registered, in the order of [`PLACES`] and [`WHERE`].
pub fn list(reg: &dyn Registry) -> Vec<Registration> {
    let mut found = Vec::new();
    for place in PLACES {
        for &(hive, view) in WHERE {
            let base = |id: String, value: Option<String>, source: String| Registration {
                browser: place.browser,
                id,
                hive,
                view,
                key: place.key.to_string(),
                value,
                source,
                policy: place.shape == Shape::Forcelist,
            };
            match place.shape {
                Shape::KeyPerId => {
                    for id in reg.subkeys(hive, view, place.key).unwrap_or_default() {
                        let key = format!(r"{}\{id}", place.key);
                        let read = |name: &str| {
                            reg.get(hive, view, &key, name)
                                .ok()
                                .flatten()
                                .and_then(|v| v.as_string())
                        };
                        if let Some(source) = read("update_url").or_else(|| read("path"))
                            && plain_id(&id)
                        {
                            found.push(base(id, None, source));
                        }
                    }
                }
                Shape::ValuePerId => {
                    for (id, value) in reg.values(hive, view, place.key).unwrap_or_default() {
                        if let Some(source) = value.as_string()
                            && plain_id(&id)
                        {
                            found.push(base(id.clone(), Some(id), source));
                        }
                    }
                }
                Shape::Forcelist => {
                    for (name, value) in reg.values(hive, view, place.key).unwrap_or_default() {
                        let Some(text) = value.as_string() else {
                            continue;
                        };
                        let (id, source) = match text.split_once(';') {
                            Some((id, url)) => (id.trim().to_string(), url.trim().to_string()),
                            None => (text.trim().to_string(), String::new()),
                        };
                        if plain_id(&id) {
                            found.push(base(id, Some(name), source));
                        }
                    }
                }
            }
        }
    }
    found
}

// ----- removing, with a copy kept to put it back -----

/// The file the copies of removed entries are kept in.
pub const KEPT_FILE: &str = "extension-entries-removed.json";

/// A removed entry and the values it held.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub entry: Registration,
    pub values: Vec<(String, Value)>,
    /// When it was removed, in seconds since 1970.
    pub when: u64,
}

/// `%APPDATA%\FusionPC\extension-entries-removed.json`: copies of this account's entries.
pub fn user_kept_file() -> Option<PathBuf> {
    crate::appsettings::data_dir().map(|dir| dir.join(KEPT_FILE))
}

/// Copies of entries for every account, in the folder only administrators may change.
pub fn machine_kept_file() -> Option<PathBuf> {
    crate::regclean::machine_backup_dir().map(|dir| dir.join(KEPT_FILE))
}

/// The file to keep a copy of `entry` in, its folder made ready (the protected one needs an
/// administrator, as changing such an entry does).
pub fn file_for(entry: &Registration) -> io::Result<PathBuf> {
    if entry.needs_admin() {
        Ok(crate::regclean::protected_backup_dir()?.join(KEPT_FILE))
    } else {
        user_kept_file()
            .ok_or_else(|| io::Error::other("Windows would not say where your AppData folder is"))
    }
}

/// The copies kept in `path`; none when there is no file yet.
pub fn load_kept(path: &Path) -> io::Result<Vec<Kept>> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the file of removed extension entries is damaged: {e}"),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn save_kept(path: &Path, list: &[Kept]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("json.tmp");
    fs::write(
        &temporary,
        serde_json::to_string_pretty(list).map_err(io::Error::other)?,
    )?;
    fs::rename(&temporary, path)
}

fn not_a_place() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "not a place browsers read extensions from, so it is left alone",
    )
}

/// Removes `entry` from the registry after keeping a copy of what it held in `file`. Nothing is
/// removed when the copy cannot be kept; when the removal fails, the copy is taken out again.
pub fn remove(
    reg: &dyn Registry,
    entry: &Registration,
    file: &Path,
    now: SystemTime,
) -> io::Result<()> {
    if entry.known_place().is_none() || !plain_id(&entry.id) {
        return Err(not_a_place());
    }
    let (h, v) = (entry.hive, entry.view);
    let gone = || io::Error::new(io::ErrorKind::NotFound, "the entry is already gone");
    let values = match &entry.value {
        None => {
            let key = format!(r"{}\{}", entry.key, entry.id);
            if !reg.key_exists(h, v, &key)? {
                return Err(gone());
            }
            if !reg.subkeys(h, v, &key)?.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the entry holds more keys than a browser writes, so it is left alone",
                ));
            }
            reg.values(h, v, &key)?
        }
        Some(name) => {
            let value = reg.get(h, v, &entry.key, name)?.ok_or_else(gone)?;
            vec![(name.clone(), value)]
        }
    };
    let before = load_kept(file)?;
    let mut list = before.clone();
    list.retain(|k| !k.entry.same(entry));
    list.push(Kept {
        entry: entry.clone(),
        values,
        when: now
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    });
    save_kept(file, &list)?;
    let removed = match &entry.value {
        None => reg.delete_key(h, v, &format!(r"{}\{}", entry.key, entry.id)),
        Some(name) => reg.delete_value(h, v, &entry.key, name),
    };
    if let Err(e) = removed {
        let _ = save_kept(file, &before);
        return Err(e);
    }
    Ok(())
}

/// Puts `entry` back exactly as it was from its copy in `file`, and forgets the copy. `protected`
/// says whether `file` is in the folder only administrators may change; an entry for every
/// account is put back only from there. Refuses to overwrite an entry that is there again.
pub fn put_back(
    reg: &dyn Registry,
    file: &Path,
    entry: &Registration,
    protected: bool,
) -> io::Result<()> {
    let mut list = load_kept(file)?;
    let at = list
        .iter()
        .position(|k| k.entry.same(entry))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no copy of it is kept"))?;
    let kept = list.remove(at);
    let e = &kept.entry;
    if e.known_place().is_none() || !plain_id(&e.id) {
        return Err(not_a_place());
    }
    if e.needs_admin() && !protected {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "an entry for every account, and its copy is in a folder any program can change, so it is not put back",
        ));
    }
    let (h, v) = (e.hive, e.view);
    let there_again = match &e.value {
        None => reg.key_exists(h, v, &format!(r"{}\{}", e.key, e.id))?,
        Some(name) => reg.get(h, v, &e.key, name)?.is_some(),
    };
    if there_again {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the entry is there again; it is left as it is",
        ));
    }
    match &e.value {
        None => {
            let key = format!(r"{}\{}", e.key, e.id);
            for (name, value) in &kept.values {
                reg.set(h, v, &key, name, value)?;
            }
        }
        Some(name) => {
            // A value entry holds that one value and nothing else.
            let value = kept
                .values
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, value)| value)
                .ok_or_else(not_a_place)?;
            reg.set(h, v, &e.key, name, value)?;
        }
    }
    save_kept(file, &list)
}

/// Every copy kept, with the file it is in: this account's entries, then those for every account
/// from the protected folder. An entry for every account in the account's own file is left out:
/// FusionPC never keeps one there.
pub fn all_kept() -> Vec<(Kept, PathBuf)> {
    let mut found = Vec::new();
    if let Some(file) = user_kept_file() {
        for k in load_kept(&file).unwrap_or_default() {
            if !k.entry.needs_admin() {
                found.push((k, file.clone()));
            }
        }
    }
    if let Some(file) = machine_kept_file() {
        for k in load_kept(&file).unwrap_or_default() {
            if k.entry.needs_admin() {
                found.push((k, file.clone()));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::fake::FakeRegistry;
    use crate::testutil::TempDir;

    const EDGE: &str = r"Software\Microsoft\Edge\Extensions";
    const SAFE_SHOPPING: &str = "caiblelclndcckfafdaggpephhgfpoip";

    fn seeded() -> FakeRegistry {
        let reg = FakeRegistry::default();
        reg.put_string(
            Hive::LocalMachine,
            View::Wow32,
            &format!(r"{EDGE}\{SAFE_SHOPPING}"),
            "update_url",
            "https://edge.microsoft.com/extensionwebstorebase/v1/crx",
        );
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Software\Google\Chrome\Extensions\abcdefghijklmnopabcdefghijklmnop",
            "path",
            r"C:\Gone\helper.crx",
        );
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Software\Google\Chrome\Extensions\abcdefghijklmnopabcdefghijklmnop",
            "version",
            "1.0",
        );
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Software\Mozilla\Firefox\Extensions",
            "helper@example.com",
            r"C:\Gone\helper.xpi",
        );
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            r"Software\Policies\Google\Chrome\ExtensionInstallForcelist",
            "1",
            "ponmlkjihgfedcbaponmlkjihgfedcba;https://clients2.google.com/service/update2/crx",
        );
        reg
    }

    #[test]
    fn entries_from_every_place_are_listed_with_where_they_install_from() {
        let found = list(&seeded());
        let ids: Vec<(Browser, &str, bool)> = found
            .iter()
            .map(|r| (r.browser, r.id.as_str(), r.policy))
            .collect();
        assert_eq!(
            ids,
            vec![
                (Browser::Edge, SAFE_SHOPPING, false),
                (Browser::Chrome, "abcdefghijklmnopabcdefghijklmnop", false),
                (Browser::Firefox, "helper@example.com", false),
                (Browser::Chrome, "ponmlkjihgfedcbaponmlkjihgfedcba", true),
            ]
        );
        let edge = &found[0];
        assert!(edge.needs_admin());
        assert_eq!(
            edge.place(),
            format!(
                r"HKEY_LOCAL_MACHINE\Software\WOW6432Node\Microsoft\Edge\Extensions\{SAFE_SHOPPING}"
            )
        );
        let none = |_: &Path| false;
        assert!(!edge.file_gone(&none), "a store address is not a file");
        assert!(found[1].file_gone(&none));
        assert!(found[3].source.starts_with("https://"));
    }

    #[test]
    fn a_removed_entry_is_kept_and_put_back_with_every_value() {
        let reg = seeded();
        let dir = TempDir::new();
        let file = dir.path().join(KEPT_FILE);
        let chrome = list(&reg)
            .into_iter()
            .find(|r| r.browser == Browser::Chrome && !r.policy)
            .expect("chrome entry");
        remove(&reg, &chrome, &file, UNIX_EPOCH).expect("removed");
        assert!(!list(&reg).iter().any(|r| r.same(&chrome)));
        assert_eq!(load_kept(&file).expect("kept")[0].values.len(), 2);

        put_back(&reg, &file, &chrome, false).expect("back");
        let key = r"Software\Google\Chrome\Extensions\abcdefghijklmnopabcdefghijklmnop";
        let read = |name| {
            reg.get(Hive::CurrentUser, View::Native, key, name)
                .expect("get")
                .and_then(|v| v.as_string())
        };
        assert_eq!(read("path"), Some(r"C:\Gone\helper.crx".to_string()));
        assert_eq!(read("version"), Some("1.0".to_string()));
        assert!(load_kept(&file).expect("read").is_empty());
    }

    #[test]
    fn a_value_entry_and_a_policy_line_are_removed_alone() {
        let reg = seeded();
        let dir = TempDir::new();
        let file = dir.path().join(KEPT_FILE);
        let found = list(&reg);
        let firefox = found
            .iter()
            .find(|r| r.browser == Browser::Firefox)
            .expect("firefox");
        remove(&reg, firefox, &file, UNIX_EPOCH).expect("removed");
        assert_eq!(list(&reg).len(), found.len() - 1);
        put_back(&reg, &file, firefox, false).expect("back");
        assert_eq!(list(&reg).len(), found.len());
        let policy = found.iter().find(|r| r.policy).expect("policy");
        remove(&reg, policy, &file, UNIX_EPOCH).expect("removed");
        assert!(!list(&reg).iter().any(|r| r.policy));
    }

    #[test]
    fn an_entry_for_every_account_comes_back_only_from_the_protected_folder() {
        let reg = seeded();
        let dir = TempDir::new();
        let file = dir.path().join(KEPT_FILE);
        let edge = list(&reg).remove(0);
        remove(&reg, &edge, &file, UNIX_EPOCH).expect("removed");
        let refused = put_back(&reg, &file, &edge, false).expect_err("refused");
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        put_back(&reg, &file, &edge, true).expect("back");
        assert!(list(&reg).iter().any(|r| r.same(&edge)));
    }

    #[test]
    fn put_back_never_overwrites_and_never_writes_outside_the_browser_places() {
        let reg = seeded();
        let dir = TempDir::new();
        let file = dir.path().join(KEPT_FILE);
        let firefox = list(&reg)
            .into_iter()
            .find(|r| r.browser == Browser::Firefox)
            .expect("firefox");
        remove(&reg, &firefox, &file, UNIX_EPOCH).expect("removed");
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            &firefox.key,
            &firefox.id,
            r"C:\new.xpi",
        );
        let again = put_back(&reg, &file, &firefox, false).expect_err("there again");
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);

        // A copy edited to point at the Run key is refused.
        let mut planted = firefox.clone();
        planted.key = r"Software\Microsoft\Windows\CurrentVersion\Run".to_string();
        let kept = vec![Kept {
            entry: planted.clone(),
            values: vec![(planted.id.clone(), Value::string(r"C:\evil.exe"))],
            when: 0,
        }];
        save_kept(&file, &kept).expect("save");
        let refused = put_back(&reg, &file, &planted, true).expect_err("refused");
        assert_eq!(refused.kind(), io::ErrorKind::InvalidData);
        assert!(
            reg.get(Hive::CurrentUser, View::Native, &planted.key, &planted.id)
                .expect("get")
                .is_none()
        );
        // And removing from there too.
        assert!(remove(&reg, &planted, &file, UNIX_EPOCH).is_err());
    }

    #[test]
    fn an_id_that_looks_like_a_path_is_not_listed() {
        let reg = FakeRegistry::default();
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Software\Mozilla\Firefox\Extensions",
            r"..\..\Run",
            r"C:\x.xpi",
        );
        assert!(list(&reg).is_empty());
    }
}
