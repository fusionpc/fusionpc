//! iPhone and iPad backups kept on this PC, for the Space page: which device each is from, when it
//! was last backed up and how much space it takes. Read-only. FusionPC never deletes them: a
//! backup can be the only copy of what was on the device, and Apple's way to delete one is
//! Manage Backups in the Apple Devices app or iTunes, so the page opens the folder and says that.
//!
//! Apple's article "Locate backups of your iPhone, iPad, and iPod touch" names the two folders:
//! `%USERPROFILE%\Apple\MobileSync\Backup` and `%AppData%\Apple Computer\MobileSync\Backup`. Each
//! backup is a folder in one of them; its `Info.plist` says the device's name and the date of the
//! last backup, and `Manifest.plist` whether it is encrypted. Both are read as text when they are
//! XML; when they are not (or are damaged) the folder is still listed, with what is known.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::dates::Date;

/// One device's backup folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceBackup {
    pub folder: PathBuf,
    /// The name the device had, like "Anna's iPhone".
    pub device: Option<String>,
    /// The day of the last backup.
    pub last: Option<Date>,
    pub bytes: u64,
    pub encrypted: Option<bool>,
}

/// The two folders Apple names, in the order its article gives them.
pub fn roots(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(profile) = env("USERPROFILE") {
        roots.push(Path::new(&profile).join(r"Apple\MobileSync\Backup"));
    }
    if let Some(app_data) = env("APPDATA") {
        roots.push(Path::new(&app_data).join(r"Apple Computer\MobileSync\Backup"));
    }
    roots
}

/// Every backup in `roots`, largest first. Links are not followed; `size_of` measures a folder.
pub fn find(roots: &[PathBuf], size_of: &dyn Fn(&Path) -> u64) -> Vec<DeviceBackup> {
    let mut found = Vec::new();
    for root in roots {
        let Ok(read) = fs::read_dir(root) else {
            continue;
        };
        for entry in read.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir() || kind.is_symlink() {
                continue;
            }
            let folder = entry.path();
            let info = read_text(&folder.join("Info.plist"));
            let manifest = read_text(&folder.join("Manifest.plist"));
            let device = info.as_deref().and_then(|text| {
                plist_text(text, "Device Name").or_else(|| plist_text(text, "Display Name"))
            });
            let last = info
                .as_deref()
                .and_then(|text| plist_text(text, "Last Backup Date"))
                .and_then(|date| date.get(..10).and_then(Date::parse));
            let encrypted = manifest
                .as_deref()
                .and_then(|text| plist_bool(text, "IsEncrypted"));
            found.push(DeviceBackup {
                bytes: size_of(&folder),
                folder,
                device,
                last,
                encrypted,
            });
        }
    }
    found.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.folder.cmp(&b.folder)));
    found
}

/// The backups on this PC, measured as the Space page measures folders.
pub fn on_this_pc() -> Vec<DeviceBackup> {
    let size = |folder: &Path| crate::space::analyze(folder, &AtomicBool::new(false), None).total;
    find(&roots(&crate::scan::system_env), &size)
}

/// A plist file's text, if it is a small XML file (a binary plist or anything huge is skipped).
fn read_text(path: &Path) -> Option<String> {
    const MOST: u64 = 4 * 1024 * 1024;
    if fs::metadata(path).ok()?.len() > MOST {
        return None;
    }
    let text = String::from_utf8(fs::read(path).ok()?).ok()?;
    text.trim_start().starts_with("<?xml").then_some(text)
}

/// The text after `<key>name</key>` when the next element is a `<string>` or `<date>`, with the
/// XML escapes undone.
fn plist_text(text: &str, name: &str) -> Option<String> {
    let rest = after_key(text, name)?;
    for tag in ["string", "date"] {
        if let Some(body) = rest.strip_prefix(&format!("<{tag}>")) {
            let end = body.find(&format!("</{tag}>"))?;
            let value = unescape(body.get(..end)?.trim());
            return (!value.is_empty()).then_some(value);
        }
    }
    None
}

/// `<true/>` or `<false/>` after `<key>name</key>`.
fn plist_bool(text: &str, name: &str) -> Option<bool> {
    let rest = after_key(text, name)?;
    if rest.starts_with("<true/>") {
        Some(true)
    } else if rest.starts_with("<false/>") {
        Some(false)
    } else {
        None
    }
}

/// What follows `<key>name</key>`, from the next element on.
fn after_key<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("<key>{name}</key>");
    let at = text.find(&key)? + key.len();
    Some(text.get(at..)?.trim_start())
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// The row's title: the device's name, or "A device backup" when the backup does not say.
pub fn title(backup: &DeviceBackup) -> String {
    backup
        .device
        .clone()
        .unwrap_or_else(|| "A device backup".to_string())
}

/// The row's second line: the size, the last backup's day and whether it is encrypted.
pub fn detail(backup: &DeviceBackup) -> String {
    let mut parts = vec![crate::describe::human(backup.bytes)];
    parts.push(match backup.last {
        Some(day) => format!("last backed up {day}"),
        None => "date unknown".to_string(),
    });
    if backup.encrypted == Some(true) {
        parts.push("encrypted".to_string());
    }
    parts.join(" \u{b7} ")
}

/// What the page says under the list: why FusionPC does not delete them, and Apple's way.
pub const HOW_TO_DELETE: &str = "FusionPC never deletes these: a backup may be the only copy of what was on the device. To delete one you no longer need, connect the device, open the Apple Devices app (or iTunes), choose Manage Backups, right-click the backup and choose Delete. A deleted backup cannot be recovered.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn info(name: &str, date: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>Build Version</key><string>22A</string>
  <key>Device Name</key>
  <string>{name}</string>
  <key>Last Backup Date</key>
  <date>{date}</date>
</dict></plist>"#
        )
    }

    fn write(dir: &TempDir, rel: &str, text: &str) {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }

    #[test]
    fn backups_are_listed_with_name_date_size_and_encryption_largest_first() {
        let dir = TempDir::new();
        write(
            &dir,
            r"a\00008110-001\Info.plist",
            &info("Anna &amp; Bo's iPhone", "2026-11-02T10:11:12Z"),
        );
        write(
            &dir,
            r"a\00008110-001\Manifest.plist",
            "<?xml version=\"1.0\"?><plist><dict><key>IsEncrypted</key><true/></dict></plist>",
        );
        dir.write(r"a\00008110-001\ab\file", 5_000);
        write(&dir, r"b\old-ipad\Info.plist", "bplist00 binary");
        dir.write(r"b\old-ipad\ff\file", 9_000);
        dir.write(r"b\loose-file.txt", 1);
        let roots = [
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("missing"),
        ];
        let size =
            |folder: &Path| crate::space::analyze(folder, &AtomicBool::new(false), None).total;
        let found = find(&roots, &size);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].device, None);
        assert!(found[0].folder.ends_with("old-ipad"));
        assert_eq!(title(&found[0]), "A device backup");
        assert_eq!(found[1].device.as_deref(), Some("Anna & Bo's iPhone"));
        assert_eq!(found[1].last, Date::new(2026, 11, 2));
        assert_eq!(found[1].encrypted, Some(true));
        assert!(found[0].bytes > found[1].bytes);
        assert!(
            detail(&found[1]).ends_with("last backed up 2026-11-02 \u{b7} encrypted"),
            "{}",
            detail(&found[1])
        );
        assert!(detail(&found[0]).contains("date unknown"));
    }

    #[test]
    fn the_two_folders_apple_names_are_looked_at() {
        let env = |name: &str| match name {
            "USERPROFILE" => Some(r"C:\Users\a".to_string()),
            "APPDATA" => Some(r"C:\Users\a\AppData\Roaming".to_string()),
            _ => None,
        };
        assert_eq!(
            roots(&env),
            [
                PathBuf::from(r"C:\Users\a\Apple\MobileSync\Backup"),
                PathBuf::from(r"C:\Users\a\AppData\Roaming\Apple Computer\MobileSync\Backup"),
            ]
        );
    }

    #[test]
    fn damaged_plists_give_nothing_rather_than_a_wrong_answer() {
        assert_eq!(
            plist_text("<key>Device Name</key><string>unterminated", "Device Name"),
            None
        );
        assert_eq!(
            plist_text("<key>Device Name</key><integer>3</integer>", "Device Name"),
            None
        );
        assert_eq!(
            plist_text("<key>Device Name</key><string> </string>", "Device Name"),
            None
        );
        assert_eq!(
            plist_bool("<key>IsEncrypted</key><string>yes</string>", "IsEncrypted"),
            None
        );
        assert_eq!(plist_bool("", "IsEncrypted"), None);
    }
}
