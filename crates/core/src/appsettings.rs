//! What the desktop app remembers between runs, in a small JSON file in `%APPDATA%\FusionPC`. A missing or
//! damaged file just means defaults; it never stops the app from starting.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// What the person selected on the Cleanup page, by rule id. Rules not listed keep the catalog's
    /// own default.
    pub cleanup_choices: BTreeMap<String, bool>,
    /// Where the window was last, so the next start (including the administrator copy) opens the
    /// same way.
    pub window: Option<SavedWindow>,
    /// The page that was open, by its navigation tag.
    pub page: Option<String>,
    /// The Applications page's tab, by its name.
    pub apps_tab: Option<String>,
    /// Whether Catalog shows cards (or a list).
    pub install_cards: Option<bool>,
    /// Whether Repair shows Windows' own tools as cards (or a list).
    pub tools_cards: Option<bool>,
    /// The folder the Space page looked at last.
    pub space_folder: Option<String>,
    /// Whether FusionPC may ask its release page once a day for a newer version: the switch in
    /// About. `None` (never switched) is off; nothing is asked on its own before it is on.
    pub update_checks: Option<bool>,
}

/// The window's restored bounds in physical screen pixels (negative positions are valid on a
/// desktop with several monitors) and whether it was maximized.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

impl SavedWindow {
    /// Whether the bounds are sane enough to hand to Windows. A damaged file must not stop the
    /// app from opening.
    pub fn is_usable(&self) -> bool {
        const LIMIT: i32 = 100_000;
        (100..=LIMIT).contains(&self.width)
            && (100..=LIMIT).contains(&self.height)
            && self.x.abs() <= LIMIT
            && self.y.abs() <= LIMIT
    }
}

/// `%APPDATA%\FusionPC`, where FusionPC keeps what it must remember, such as what a switch replaced.
/// The command line uses the same folder. `None` when Windows does not say where it is.
pub fn data_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("FusionPC"))
}

/// `%APPDATA%\FusionPC\settings.json`, if `APPDATA` is known.
pub fn default_path() -> Option<PathBuf> {
    Some(data_dir()?.join("settings.json"))
}

/// Reads the settings, or defaults when the file is missing or unreadable.
pub fn load(path: &Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Writes the settings in one step (a temporary file, then renamed over the real one) so a crash
/// never leaves half a file.
pub fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let text = serde_json::to_string_pretty(settings).map_err(io::Error::other)?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "fusionpc-app-settings-{}-{name}",
                std::process::id()
            ))
            .join("settings.json")
    }

    #[test]
    fn the_window_and_page_survive_a_save_and_load_and_odd_bounds_are_not_used() {
        let path = scratch("window");
        let window = SavedWindow {
            x: -1920,
            y: 40,
            width: 1200,
            height: 800,
            maximized: true,
        };
        let settings = Settings {
            window: Some(window),
            page: Some("cleanup".into()),
            ..Settings::default()
        };
        save(&path, &settings).expect("save");
        let loaded = load(&path);
        assert_eq!(loaded, settings);
        assert!(loaded.window.is_some_and(|w| w.is_usable()));

        for odd in [
            SavedWindow { width: 0, ..window },
            SavedWindow {
                height: -5,
                ..window
            },
            SavedWindow {
                x: i32::MAX,
                ..window
            },
            SavedWindow {
                width: i32::MAX,
                ..window
            },
        ] {
            assert!(!odd.is_usable(), "{odd:?}");
        }
    }

    #[test]
    fn choices_survive_a_save_and_load() {
        let path = scratch("roundtrip");
        let mut settings = Settings::default();
        settings
            .cleanup_choices
            .insert("browser-cache".into(), false);
        settings.cleanup_choices.insert("temp".into(), true);
        save(&path, &settings).expect("save");
        assert_eq!(load(&path), settings);
    }

    #[test]
    fn a_missing_or_damaged_file_gives_defaults() {
        assert_eq!(load(&scratch("missing")), Settings::default());
        let path = scratch("damaged");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, "{ not json").expect("write");
        assert_eq!(load(&path), Settings::default());
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let path = scratch("unknown");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, r#"{"cleanup_choices": {"a": true}, "later": 1}"#).expect("write");
        assert_eq!(load(&path).cleanup_choices.get("a"), Some(&true));
    }
}
