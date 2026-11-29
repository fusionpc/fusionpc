//! Browser extensions installed for Chrome, Edge, Brave and Firefox, read from the browsers' own
//! files. Read-only: nothing is switched off or removed here (the browser does that, from its
//! extensions page, and FusionPC says which ones deserve a look).

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub enum Browser {
    Chrome,
    Edge,
    Brave,
    Firefox,
}

impl Browser {
    pub fn label(self) -> &'static str {
        match self {
            Browser::Chrome => "Chrome",
            Browser::Edge => "Edge",
            Browser::Brave => "Brave",
            Browser::Firefox => "Firefox",
        }
    }

    /// Where the browser keeps its extensions page, so the person knows where to go.
    pub fn page(self) -> &'static str {
        match self {
            Browser::Chrome => "chrome://extensions",
            Browser::Edge => "edge://extensions",
            Browser::Brave => "brave://extensions",
            Browser::Firefox => "about:addons",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Extension {
    pub browser: Browser,
    /// The browser profile (`Default`, `Profile 1`, or the Firefox profile folder).
    pub profile: String,
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    /// Whether it can read and change every site you visit.
    pub all_sites: bool,
    /// Its page in the store it came from, which has a Remove button when it is installed;
    /// `None` for one installed by hand or by a program.
    pub store: Option<String>,
}

impl Extension {
    /// What names it in the trusted list: its browser, profile and id.
    pub fn key(&self) -> String {
        format!("{}|{}|{}", self.browser.label(), self.profile, self.id)
    }

    /// The program and arguments that open its store page in its own browser and, for Chrome,
    /// Edge and Brave, its own profile. Browsers refuse to be opened on their extensions page
    /// (edge://extensions) from outside, so the store page is the way in. `None` without one.
    pub fn open(&self) -> Option<(&'static str, String)> {
        let url = self.store.as_deref()?;
        Some(match self.browser {
            Browser::Firefox => ("firefox.exe", url.to_string()),
            chromium => (
                match chromium {
                    Browser::Chrome => "chrome.exe",
                    Browser::Edge => "msedge.exe",
                    _ => "brave.exe",
                },
                format!("--profile-directory=\"{}\" {url}", self.profile),
            ),
        })
    }
}

/// The store page of a Chromium extension, by the address its updates come from.
fn chromium_store(manifest: &Value, id: &str) -> Option<String> {
    let update = manifest.get("update_url").and_then(Value::as_str)?;
    if update.starts_with("https://edge.microsoft.com/") {
        Some(format!(
            "https://microsoftedge.microsoft.com/addons/detail/{id}"
        ))
    } else if update.starts_with("https://clients2.google.com/") {
        Some(format!("https://chromewebstore.google.com/detail/{id}"))
    } else {
        None
    }
}

/// `%APPDATA%\FusionPC\trusted-extensions.json`: the extensions the person keeps on purpose,
/// which the health score stops counting.
pub fn trusted_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(base)
            .join("FusionPC")
            .join("trusted-extensions.json"),
    )
}

/// The trusted extensions' keys ([`Extension::key`]). A missing or damaged file trusts none, so
/// the score only ever counts more, never less, when the file is lost.
pub fn load_trusted(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Writes the trusted list in one step (a temporary file renamed over the real one).
pub fn save_trusted(path: &Path, keys: &[String]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(keys).map_err(std::io::Error::other)?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path)
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Resolves `__MSG_key__` names through the extension's own `_locales`.
fn localized(dir: &Path, manifest: &Value, text: &str) -> String {
    let Some(key) = text
        .strip_prefix("__MSG_")
        .and_then(|k| k.strip_suffix("__"))
    else {
        return text.to_string();
    };
    let default = manifest
        .get("default_locale")
        .and_then(Value::as_str)
        .unwrap_or("en");
    let mut tried = vec![default.to_string(), "en".to_string(), "en_US".to_string()];
    tried.dedup();
    for locale in tried {
        let messages = read_json(&dir.join("_locales").join(&locale).join("messages.json"));
        if let Some(found) = messages.as_ref().and_then(|m| {
            m.as_object()?
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .and_then(|(_, v)| v.get("message"))
                .and_then(Value::as_str)
                .map(str::to_string)
        }) {
            return found;
        }
    }
    String::new()
}

fn broad(manifest: &Value) -> bool {
    let is_broad = |v: &Value| {
        v.as_array().is_some_and(|items| {
            items.iter().filter_map(Value::as_str).any(|p| {
                matches!(
                    p,
                    "<all_urls>" | "*://*/*" | "http://*/*" | "https://*/*" | "*://*/"
                )
            })
        })
    };
    ["permissions", "host_permissions"]
        .iter()
        .any(|k| manifest.get(k).is_some_and(is_broad))
}

/// The `state` the browser saved for an extension: 1 is on, anything else is off.
fn saved_state(prefs: &[Option<Value>], id: &str) -> Option<bool> {
    prefs.iter().flatten().find_map(|p| {
        p.get("extensions")?
            .get("settings")?
            .get(id)?
            .get("state")?
            .as_i64()
            .map(|s| s == 1)
    })
}

fn chromium_profile(browser: Browser, profile_dir: &Path, out: &mut Vec<Extension>) {
    let profile = profile_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let prefs = [
        read_json(&profile_dir.join("Secure Preferences")),
        read_json(&profile_dir.join("Preferences")),
    ];
    let Ok(entries) = fs::read_dir(profile_dir.join("Extensions")) else {
        return;
    };
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().into_owned();
        if id == "Temp" || !entry.path().is_dir() {
            continue;
        }
        // The newest version folder wins.
        let Some(version_dir) = fs::read_dir(entry.path())
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter(|v| v.path().join("manifest.json").is_file())
            .max_by_key(|v| v.file_name())
        else {
            continue;
        };
        let dir = version_dir.path();
        let Some(manifest) = read_json(&dir.join("manifest.json")) else {
            continue;
        };
        let raw_name = manifest.get("name").and_then(Value::as_str).unwrap_or("");
        let mut name = localized(&dir, &manifest, raw_name);
        if name.is_empty() {
            name = id.clone();
        }
        out.push(Extension {
            browser,
            profile: profile.clone(),
            enabled: saved_state(&prefs, &id).unwrap_or(true),
            all_sites: broad(&manifest),
            store: chromium_store(&manifest, &id),
            version: manifest
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            id,
            name,
        });
    }
}

fn chromium(browser: Browser, user_data: &Path, out: &mut Vec<Extension>) {
    let Ok(entries) = fs::read_dir(user_data) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if (name == "Default" || name.starts_with("Profile ")) && entry.path().is_dir() {
            chromium_profile(browser, &entry.path(), out);
        }
    }
}

fn firefox(profiles: &Path, out: &mut Vec<Extension>) {
    let Ok(entries) = fs::read_dir(profiles) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(json) = read_json(&entry.path().join("extensions.json")) else {
            continue;
        };
        let profile = entry.file_name().to_string_lossy().into_owned();
        let Some(addons) = json.get("addons").and_then(Value::as_array) else {
            continue;
        };
        for addon in addons {
            let kind = addon.get("type").and_then(Value::as_str).unwrap_or("");
            let location = addon.get("location").and_then(Value::as_str).unwrap_or("");
            // Only what the person installed: not the browser's built-in parts or themes.
            if kind != "extension" || location != "app-profile" {
                continue;
            }
            let Some(id) = addon.get("id").and_then(Value::as_str) else {
                continue;
            };
            let name = addon
                .get("defaultLocale")
                .and_then(|l| l.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(id);
            let perms: Vec<&str> = addon
                .get("userPermissions")
                .and_then(|p| p.get("origins"))
                .and_then(Value::as_array)
                .map(|o| o.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            out.push(Extension {
                browser: Browser::Firefox,
                profile: profile.clone(),
                id: id.to_string(),
                name: name.to_string(),
                version: addon
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                enabled: addon
                    .get("active")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    && !addon
                        .get("userDisabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                all_sites: perms
                    .iter()
                    .any(|p| matches!(*p, "<all_urls>" | "*://*/*" | "http://*/*" | "https://*/*")),
                // Mozilla's add-ons site finds an add-on by its id.
                store: addon
                    .get("sourceURI")
                    .and_then(Value::as_str)
                    .filter(|uri| uri.contains("addons.mozilla.org"))
                    .map(|_| format!("https://addons.mozilla.org/firefox/addon/{id}/")),
            });
        }
    }
}

/// Every extension found for the current person. `env` supplies `LOCALAPPDATA` and `APPDATA`.
pub fn list(env: &dyn Fn(&str) -> Option<String>) -> Vec<Extension> {
    let mut out = Vec::new();
    if let Some(local) = env("LOCALAPPDATA").map(PathBuf::from) {
        chromium(
            Browser::Chrome,
            &local.join(r"Google\Chrome\User Data"),
            &mut out,
        );
        chromium(
            Browser::Edge,
            &local.join(r"Microsoft\Edge\User Data"),
            &mut out,
        );
        chromium(
            Browser::Brave,
            &local.join(r"BraveSoftware\Brave-Browser\User Data"),
            &mut out,
        );
    }
    if let Some(roaming) = env("APPDATA").map(PathBuf::from) {
        firefox(&roaming.join(r"Mozilla\Firefox\Profiles"), &mut out);
    }
    out.sort_by(|a, b| {
        (a.browser as u8, &a.profile, a.name.to_lowercase()).cmp(&(
            b.browser as u8,
            &b.profile,
            b.name.to_lowercase(),
        ))
    });
    out
}

/// How many switched on can read every site and are not trusted: what the health score counts.
pub fn broad_count(list: &[Extension], trusted: &[String]) -> usize {
    list.iter()
        .filter(|e| e.enabled && e.all_sites && !trusted.contains(&e.key()))
        .count()
}

/// Marks `key` trusted or not in `trusted`, and saves the list.
pub fn set_trusted(trusted: &mut Vec<String>, key: String, on: bool) -> Result<(), String> {
    trusted.retain(|k| *k != key);
    if on {
        trusted.push(key);
    }
    let path =
        trusted_path().ok_or_else(|| "FusionPC could not find its data folder".to_string())?;
    save_trusted(&path, trusted).map_err(|e| e.to_string())
}

/// The line over the list: how many in how many browsers, and how many switched on can read
/// every site. `None` while the browsers' files are read.
pub fn summary(list: Option<&[Extension]>, trusted: &[String]) -> String {
    let Some(list) = list else {
        return "Reading the browsers\u{2019} extensions\u{2026}".into();
    };
    if list.is_empty() {
        return "Chrome, Edge, Brave and Firefox have no extensions for your account.".into();
    }
    let mut browsers: Vec<Browser> = list.iter().map(|e| e.browser).collect();
    browsers.dedup();
    let mut line = format!(
        "{} in {}.",
        crate::describe::plural(list.len(), "extension", "extensions"),
        crate::describe::plural(browsers.len(), "browser", "browsers")
    );
    match broad_count(list, trusted) {
        0 => line.push_str(" None of those switched on can read every site you visit."),
        1 => {
            line.push_str(" One of them can read every site you visit; keep only the ones you use.")
        }
        n => line.push_str(&format!(
            " {n} of them can read every site you visit; keep only the ones you use."
        )),
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn put(dir: &TempDir, rel: &str, text: &str) {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }

    fn env(dir: &TempDir) -> impl Fn(&str) -> Option<String> + use<> {
        let local = dir.path().join("local").to_string_lossy().into_owned();
        let roaming = dir.path().join("roaming").to_string_lossy().into_owned();
        move |n: &str| match n {
            "LOCALAPPDATA" => Some(local.clone()),
            "APPDATA" => Some(roaming.clone()),
            _ => None,
        }
    }

    #[test]
    fn a_store_extension_opens_its_store_page_in_its_own_browser_and_profile() {
        let dir = TempDir::new();
        let edge = r"local\Microsoft\Edge\User Data\Default\Extensions";
        put(
            &dir,
            &format!(r"{edge}\eeee\1.0_0\manifest.json"),
            r#"{"name":"Safe Shopping","version":"1.0","update_url":"https://edge.microsoft.com/extensionwebstorebase/v1/crx"}"#,
        );
        put(
            &dir,
            &format!(r"{edge}\gggg\1.0_0\manifest.json"),
            r#"{"name":"From Chrome's store","version":"1.0","update_url":"https://clients2.google.com/service/update2/crx"}"#,
        );
        put(
            &dir,
            &format!(r"{edge}\uuuu\1.0_0\manifest.json"),
            r#"{"name":"Unpacked","version":"1.0"}"#,
        );
        let list = list(&env(&dir));
        let named = |name: &str| list.iter().find(|e| e.name == name).expect(name);
        assert_eq!(
            named("Safe Shopping").store.as_deref(),
            Some("https://microsoftedge.microsoft.com/addons/detail/eeee")
        );
        assert_eq!(
            named("From Chrome's store").store.as_deref(),
            Some("https://chromewebstore.google.com/detail/gggg")
        );
        assert_eq!(named("Unpacked").store, None);
        assert_eq!(named("Unpacked").open(), None);
        assert_eq!(
            named("Safe Shopping").open(),
            Some((
                "msedge.exe",
                r#"--profile-directory="Default" https://microsoftedge.microsoft.com/addons/detail/eeee"#
                    .to_string()
            ))
        );
        assert_eq!(named("Safe Shopping").key(), "Edge|Default|eeee");
    }

    #[test]
    fn trusted_extensions_are_saved_and_come_back() {
        let dir = TempDir::new();
        let path = dir.path().join(r"FusionPC\trusted-extensions.json");
        assert!(load_trusted(&path).is_empty(), "no file: none trusted");
        save_trusted(&path, &["Edge|Default|eeee".to_string()]).expect("save");
        assert_eq!(load_trusted(&path), ["Edge|Default|eeee"]);
        fs::write(&path, "not json").expect("write");
        assert!(
            load_trusted(&path).is_empty(),
            "a damaged file trusts nothing"
        );
    }

    #[test]
    fn chromium_extensions_get_names_versions_state_and_a_broad_access_flag() {
        let dir = TempDir::new();
        let base = r"local\Google\Chrome\User Data\Default";
        put(
            &dir,
            &format!(r"{base}\Extensions\aaaa\1.0_0\manifest.json"),
            r#"{"name":"__MSG_appName__","version":"1.0","default_locale":"en","permissions":["tabs"],"host_permissions":["<all_urls>"]}"#,
        );
        put(
            &dir,
            &format!(r"{base}\Extensions\aaaa\1.0_0\_locales\en\messages.json"),
            r#"{"appName":{"message":"Ad Blocker"}}"#,
        );
        put(
            &dir,
            &format!(r"{base}\Extensions\bbbb\2.1_0\manifest.json"),
            r#"{"name":"Notes","version":"2.1","permissions":["storage"]}"#,
        );
        put(
            &dir,
            &format!(r"{base}\Extensions\bbbb\2.0_0\manifest.json"),
            r#"{"name":"Old Notes","version":"2.0"}"#,
        );
        put(
            &dir,
            &format!(r"{base}\Preferences"),
            r#"{"extensions":{"settings":{"bbbb":{"state":0}}}}"#,
        );
        let list = list(&env(&dir));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Ad Blocker");
        assert!(list[0].enabled && list[0].all_sites);
        assert_eq!(list[1].name, "Notes", "the newest version folder wins");
        assert_eq!(list[1].version, "2.1");
        assert!(!list[1].enabled && !list[1].all_sites);
        assert_eq!(list[1].profile, "Default");
    }

    #[test]
    fn an_unresolvable_name_falls_back_to_the_id_and_broken_files_are_skipped() {
        let dir = TempDir::new();
        let base = r"local\Microsoft\Edge\User Data\Profile 1\Extensions";
        put(
            &dir,
            &format!(r"{base}\cccc\1\manifest.json"),
            r#"{"name":"__MSG_missing__","version":"1"}"#,
        );
        put(&dir, &format!(r"{base}\dddd\1\manifest.json"), "{ not json");
        put(&dir, &format!(r"{base}\Temp\x\manifest.json"), "{}");
        let list = list(&env(&dir));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "cccc");
        assert_eq!(list[0].browser, Browser::Edge);
        assert_eq!(list[0].profile, "Profile 1");
    }

    #[test]
    fn firefox_lists_only_extensions_the_person_installed() {
        let dir = TempDir::new();
        put(
            &dir,
            r"roaming\Mozilla\Firefox\Profiles\abc.default\extensions.json",
            r#"{"addons":[
                {"id":"uBlock0@raymondhill.net","type":"extension","location":"app-profile","active":true,"version":"1.5","defaultLocale":{"name":"uBlock Origin"},"userPermissions":{"origins":["<all_urls>"]}},
                {"id":"theme@x","type":"theme","location":"app-profile","active":true},
                {"id":"builtin@mozilla","type":"extension","location":"app-builtin","active":true},
                {"id":"off@x","type":"extension","location":"app-profile","active":false,"version":"2","defaultLocale":{"name":"Off One"}}
            ]}"#,
        );
        let list = list(&env(&dir));
        let names: Vec<&str> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Off One", "uBlock Origin"]);
        assert!(list[1].enabled && list[1].all_sites);
        assert!(!list[0].enabled);
    }

    #[test]
    fn no_browsers_means_an_empty_list() {
        let dir = TempDir::new();
        assert!(list(&env(&dir)).is_empty());
        assert!(list(&|_: &str| None).is_empty());
    }

    fn ui_ext(browser: Browser, enabled: bool, all_sites: bool) -> Extension {
        Extension {
            browser,
            profile: "Default".into(),
            id: "id".into(),
            name: "Helper".into(),
            version: "1.0".into(),
            enabled,
            all_sites,
            store: None,
        }
    }

    #[test]
    fn a_trusted_extension_no_longer_counts() {
        let mut keep = ui_ext(Browser::Edge, true, true);
        keep.id = "keep".into();
        let other = ui_ext(Browser::Edge, true, true);
        let list = vec![keep.clone(), other];
        assert_eq!(broad_count(&list, &[]), 2);
        assert_eq!(broad_count(&list, &[keep.key()]), 1);
    }

    #[test]
    fn the_summary_counts_browsers_and_the_broad_ones_switched_on() {
        assert!(summary(None, &[]).starts_with("Reading"));
        assert!(summary(Some(&[]), &[]).contains("no extensions"));
        let list = vec![
            ui_ext(Browser::Chrome, true, true),
            ui_ext(Browser::Chrome, false, true),
            ui_ext(Browser::Firefox, true, false),
        ];
        assert_eq!(
            summary(Some(&list), &[]),
            "3 extensions in 2 browsers. One of them can read every site you visit; keep only the ones you use."
        );
    }
}
