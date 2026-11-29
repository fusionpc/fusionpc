//! The antivirus programs Windows Security Center knows about (Defender and any other one that
//! registered itself), with whether each is on and its definitions are up to date: WMI's
//! `root\SecurityCenter2`, `AntiVirusProduct`, the list Windows Security shows under "Security
//! providers". Read-only.

use std::io;

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Antivirus {
    pub name: String,
    /// Real-time protection is on.
    pub on: bool,
    /// The virus definitions are current.
    pub up_to_date: bool,
    /// What opens the program: an `.exe` path, or `windowsdefender://` for Defender.
    pub open: String,
}

impl Antivirus {
    /// Whether this is Windows' own antivirus.
    pub fn is_defender(&self) -> bool {
        // Not any name with "defender" in it: Bitdefender has one too.
        let name = self.name.to_lowercase();
        self.open.to_lowercase().starts_with("windowsdefender:")
            || name.starts_with("windows defender")
            || name.starts_with("microsoft defender")
    }
}

/// Security Center's `productState`: its middle byte says whether the product is on (`0x10`, or
/// `0x11` for on and snoozed off by nothing), its low byte whether the definitions are out of date
/// (`0x10`).
pub fn decode(state: i64) -> (bool, bool) {
    let on = (state >> 8) & 0x10 != 0;
    let up_to_date = state & 0x10 == 0;
    (on, up_to_date)
}

/// The products from Security Center's rows, those that are on first.
pub fn from_rows(rows: &[fusionpc_win::wmi::Row]) -> Vec<Antivirus> {
    let mut list: Vec<Antivirus> = rows
        .iter()
        .filter_map(|row| {
            let name = fusionpc_win::wmi::text(row, "displayName");
            if name.is_empty() {
                return None;
            }
            let (on, up_to_date) = decode(row.get("productState")?.as_i64()?);
            Some(Antivirus {
                name,
                on,
                up_to_date,
                open: fusionpc_win::wmi::text(row, "pathToSignedProductExe"),
            })
        })
        .collect();
    list.sort_by_key(|a| (!a.on, a.name.to_lowercase()));
    list.dedup_by(|a, b| a.name == b.name);
    list
}

/// Asks Security Center. Quick; read-only. Windows Server has no Security Center, so an error
/// there means "unknown", not "none".
pub fn list() -> io::Result<Vec<Antivirus>> {
    fusionpc_win::wmi::query(
        r"root\SecurityCenter2",
        "SELECT displayName, productState, pathToSignedProductExe FROM AntiVirusProduct",
        &["displayName", "productState", "pathToSignedProductExe"],
    )
    .map(|rows| from_rows(&rows))
}

/// Catalog entries whose package is only the vendor's setup helper (lower-case winget id, and the
/// name the antivirus registers under once its real setup has run). Bitdefender's Store package is
/// its Agent: it downloads the product afterwards, and a cancelled setup leaves the Agent behind.
const HELPER_ONLY: [(&str, &str); 1] = [("xp9k931fwbp5v5", "bitdefender")];

/// Whether `id` is on this PC only as a setup helper: it is a helper-only entry and none of the
/// antivirus products Security Center lists (`products`) belongs to its vendor.
pub fn is_helper_only(id: &str, products: &[Antivirus]) -> bool {
    HELPER_ONLY.iter().any(|(helper, vendor)| {
        id.eq_ignore_ascii_case(helper)
            && !products
                .iter()
                .any(|p| p.name.to_lowercase().starts_with(vendor))
    })
}

/// Whether `open` may be started to show the program: Defender's page, or an existing `.exe`.
pub fn can_open(open: &str) -> bool {
    let lower = open.to_lowercase();
    lower == "windowsdefender://"
        || (lower.ends_with(".exe") && std::path::Path::new(open).is_file())
}

/// What `launcher`'s program needs on its command line to show its window: Bitdefender's
/// `seccenter.exe` started bare hands over to the running copy and shows nothing (its Start menu
/// shortcut passes `source:startmenu`).
pub fn launch_arguments(program: &str) -> &'static str {
    let is_security_center = std::path::Path::new(program)
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("seccenter.exe"));
    if is_security_center {
        "source:startmenu"
    } else {
        ""
    }
}

/// What to start to show the program. Some products register `wsc_proxy.exe`, a helper that tells
/// Security Center their state and shows nothing when started (Norton, Avast, AVG do); their window
/// is the `...UI.exe` beside it. Bitdefender registers `wscfix.exe` and its window is `seccenter.exe`
/// in the `Bitdefender Security App` folder next to its own. Anything else starts as registered.
pub fn launcher(open: &str) -> String {
    let programs = std::env::var_os("ProgramData")
        .map(|dir| std::path::PathBuf::from(dir).join(r"Microsoft\Windows\Start Menu\Programs"));
    launcher_in(open, programs.as_deref())
}

/// `launcher`, with the folder of the all-users Start menu programs given.
fn launcher_in(open: &str, start_menu: Option<&std::path::Path>) -> String {
    let path = std::path::Path::new(open);
    if path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("wscfix.exe"))
    {
        // What the Start menu runs: it hands over to the copy already running, which the bare
        // program does not do reliably.
        if let Some(shortcut) =
            start_menu.map(|dir| dir.join(r"Bitdefender Security\Bitdefender.lnk"))
            && shortcut.is_file()
        {
            return shortcut.to_string_lossy().into_owned();
        }
        if let Some(root) = path.parent().and_then(std::path::Path::parent) {
            let window = root.join("Bitdefender Security App").join("seccenter.exe");
            if window.is_file() {
                return window.to_string_lossy().into_owned();
            }
        }
    }
    let is_proxy = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("wsc_proxy.exe"));
    if is_proxy && let Some(folder) = path.parent() {
        let mut windows: Vec<_> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.to_lowercase().ends_with("ui.exe"))
            })
            .collect();
        windows.sort();
        if let [only] = windows.as_slice() {
            return only.to_string_lossy().into_owned();
        }
    }
    open.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fusionpc_win::wmi::{Row, Value};

    #[test]
    fn a_helper_registered_for_security_center_opens_the_window_beside_it() {
        let temp = crate::testutil::TempDir::new();
        let dir = temp.path().to_path_buf();
        let proxy = dir.join("wsc_proxy.exe");
        for name in ["wsc_proxy.exe", "AcmeSvc.exe", "AcmeUI.exe"] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        let shown = launcher(&proxy.to_string_lossy());
        assert!(shown.ends_with("AcmeUI.exe"), "{shown}");
        // Two candidates, or an ordinary program: started as registered.
        std::fs::write(dir.join("OtherUI.exe"), b"").unwrap();
        assert_eq!(launcher(&proxy.to_string_lossy()), proxy.to_string_lossy());
        let plain = dir.join("acme.exe");
        assert_eq!(launcher(&plain.to_string_lossy()), plain.to_string_lossy());
    }

    #[test]
    fn bitdefenders_helper_opens_its_security_center() {
        let temp = crate::testutil::TempDir::new();
        let dir = temp.path().to_path_buf();
        let helper = dir.join("Bitdefender Security").join("wscfix.exe");
        let window = dir.join("Bitdefender Security App").join("seccenter.exe");
        std::fs::create_dir_all(helper.parent().unwrap()).unwrap();
        std::fs::create_dir_all(window.parent().unwrap()).unwrap();
        std::fs::write(&helper, b"").unwrap();
        let menu = dir.join("menu");
        let shortcut = menu.join("Bitdefender Security").join("Bitdefender.lnk");
        // Without the window beside it, the helper is started as registered.
        assert_eq!(
            launcher_in(&helper.to_string_lossy(), Some(&menu)),
            helper.to_string_lossy()
        );
        std::fs::write(&window, b"").unwrap();
        assert_eq!(
            launcher_in(&helper.to_string_lossy(), Some(&menu)),
            window.to_string_lossy()
        );
        // The Start menu shortcut comes first.
        std::fs::create_dir_all(shortcut.parent().unwrap()).unwrap();
        std::fs::write(&shortcut, b"").unwrap();
        assert_eq!(
            launcher_in(&helper.to_string_lossy(), Some(&menu)),
            shortcut.to_string_lossy()
        );
        assert_eq!(
            launch_arguments(&window.to_string_lossy()),
            "source:startmenu"
        );
        assert_eq!(launch_arguments(&helper.to_string_lossy()), "");
    }

    fn row(name: &str, state: i64, open: &str) -> Row {
        [
            ("displayName", Value::Text(name.into())),
            ("productState", Value::Int(state)),
            ("pathToSignedProductExe", Value::Text(open.into())),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    #[test]
    fn product_states_read_as_windows_security_shows_them() {
        // Defender on and current (seen on the test PC), off, and on with old definitions.
        assert_eq!(decode(397_568), (true, true));
        assert_eq!(decode(393_472), (false, true));
        assert_eq!(decode(397_584), (true, false));
    }

    #[test]
    fn products_that_are_on_come_first_and_defender_is_recognised() {
        let list = from_rows(&[
            row("Windows Defender", 393_472, "windowsdefender://"),
            row("Acme Antivirus", 266_240, r"C:\Program Files\Acme\acme.exe"),
            row("", 1, ""),
        ]);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Acme Antivirus");
        assert!(list[0].on && !list[1].on);
        assert!(list[1].is_defender() && !list[0].is_defender());
        let helper = "XP9K931FWBP5V5";
        assert!(is_helper_only(helper, &list));
        let installed = from_rows(&[row("Bitdefender Antivirus", 266_240, "")]);
        assert!(!is_helper_only(helper, &installed));
        assert!(!is_helper_only("Mozilla.Firefox", &list));
        let bitdefender = row("Bitdefender Antivirus", 266_240, r"C:\bd\seccenter.exe");
        assert!(!from_rows(&[bitdefender])[0].is_defender());
        assert!(can_open("windowsdefender://"));
        assert!(!can_open(r"C:\nowhere\x.exe"));
        assert!(!can_open("https://example.org"));
    }

    /// On a real PC: Windows Server (GitHub's runners among them) has no Security Center list, so
    /// this only runs when asked for, with `--ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore = "reads this PC"]
    fn this_pc_lists_its_antivirus() {
        let list = list().expect("Security Center answers");
        assert!(!list.is_empty());
    }
}
