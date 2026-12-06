//! Windows (Store) apps: list the apps that came with Windows or the Store, and remove the ones
//! that are safe to remove for the current user.
//!
//! Both ask Windows' package manager directly. Removing takes exactly one package, for the current
//! person only, whose full name must look like a package name (letters, digits, `.`, `_`, `-`),
//! and never anything signed as part of Windows, anything that other apps depend on, or the parts
//! of Windows themselves (shell, Store, security, settings, the runtimes).

use std::io;

use serde::Serialize;

/// Packages that are never offered for removal, by the start of their name (case-insensitive).
/// These are the shell, the Store, security and settings, the runtimes other apps need, and the
/// pieces of Windows that are packaged as apps.
const KEEP_PREFIXES: &[&str] = &[
    "Microsoft.Windows.",
    "MicrosoftWindows.",
    "Windows.",
    "windows.",
    "Microsoft.WindowsStore",
    "Microsoft.StorePurchaseApp",
    "Microsoft.DesktopAppInstaller",
    "Microsoft.SecHealthUI",
    "Microsoft.UI.",
    "Microsoft.VCLibs",
    "Microsoft.NET.",
    "Microsoft.WindowsAppRuntime",
    "Microsoft.AAD.",
    "Microsoft.AccountsControl",
    "Microsoft.LockApp",
    "Microsoft.CredDialogHost",
    "Microsoft.ECApp",
    "Microsoft.AsyncTextService",
    "Microsoft.BioEnrollment",
    "Microsoft.XboxIdentityProvider",
    "NcsiUwpApp",
    "c5e2524a-ea46-4f67-841f-6a9465d9d515",
];

/// Apps people often remove, with a plain description: package name start, what it is, and
/// whether it is commonly removed (preinstalled extras, trials and promotions).
const KNOWN: &[(&str, &str, bool)] = &[
    ("Microsoft.BingWeather", "Weather", true),
    ("Microsoft.BingNews", "News", true),
    ("Microsoft.BingSearch", "Bing search shortcut", true),
    (
        "Microsoft.GetHelp",
        "Get Help (contacts Microsoft support)",
        true,
    ),
    ("Microsoft.Getstarted", "Tips", true),
    (
        "Microsoft.MicrosoftSolitaireCollection",
        "Solitaire and casual games (with ads)",
        true,
    ),
    (
        "Microsoft.MicrosoftOfficeHub",
        "Office promotion and launcher",
        true,
    ),
    (
        "Microsoft.WindowsFeedbackHub",
        "Feedback Hub (sends feedback to Microsoft)",
        true,
    ),
    ("Microsoft.ZuneMusic", "Media Player / Groove Music", false),
    ("Microsoft.ZuneVideo", "Movies and TV", true),
    ("Microsoft.People", "People (contacts)", true),
    ("Microsoft.SkypeApp", "Skype", true),
    ("Microsoft.YourPhone", "Phone Link", false),
    (
        "Microsoft.MixedReality.Portal",
        "Mixed Reality Portal",
        true,
    ),
    ("Microsoft.Microsoft3DViewer", "3D Viewer", true),
    ("Microsoft.Print3D", "Print 3D", true),
    ("Microsoft.WindowsMaps", "Maps", true),
    ("Microsoft.MicrosoftStickyNotes", "Sticky Notes", false),
    ("Microsoft.Todos", "Microsoft To Do", false),
    ("Microsoft.PowerAutomateDesktop", "Power Automate", true),
    ("Microsoft.549981C3F5F10", "Cortana", true),
    ("MicrosoftTeams", "Microsoft Teams (personal)", true),
    ("MSTeams", "Microsoft Teams", false),
    ("Clipchamp.Clipchamp", "Clipchamp video editor", true),
    ("Microsoft.Windows.DevHome", "Dev Home", false),
    ("Microsoft.OutlookForWindows", "New Outlook", false),
    ("Microsoft.Paint", "Paint", false),
    ("Microsoft.WindowsCalculator", "Calculator", false),
    ("Microsoft.WindowsAlarms", "Clock and alarms", false),
    ("Microsoft.WindowsSoundRecorder", "Voice Recorder", false),
    ("Microsoft.ScreenSketch", "Snipping Tool", false),
    ("Microsoft.Windows.Photos", "Photos", false),
    ("Microsoft.WindowsCamera", "Camera", false),
    ("Microsoft.XboxGamingOverlay", "Xbox Game Bar", false),
    ("Microsoft.GamingApp", "Xbox app", false),
    ("Spotify", "Spotify", false),
    ("Microsoft.RawImageExtension", "Raw photo support", false),
    (
        "Microsoft.HEIFImageExtension",
        "HEIF picture support",
        false,
    ),
    (
        "Microsoft.WebpImageExtension",
        "WebP picture support",
        false,
    ),
    ("Microsoft.HEVCVideoExtension", "HEVC video support", false),
    ("Microsoft.VP9VideoExtensions", "VP9 video support", false),
    ("Microsoft.AV1VideoExtension", "AV1 video support", false),
    (
        "Microsoft.WebMediaExtensions",
        "Web media support (Ogg and Vorbis)",
        false,
    ),
    (
        "Microsoft.MPEG2VideoExtension",
        "MPEG-2 video support",
        false,
    ),
    ("king.com", "Candy Crush and other promoted games", true),
    ("Disney", "Disney+ promotion", true),
    ("Facebook", "Facebook promotion", true),
    ("Instagram", "Instagram promotion", true),
    ("TikTok", "TikTok promotion", true),
    ("AmazonVideo", "Prime Video promotion", true),
    ("Netflix", "Netflix promotion", true),
    // Manufacturer apps and the Windows App, from Win11Debloat's list (MIT).
    (
        "Microsoft.SurfaceHub",
        "Surface settings and support",
        false,
    ),
    (
        "MicrosoftCorporationII.Windows365",
        "Windows App (remote desktop and Cloud PC)",
        false,
    ),
    ("AD2F1837.OMENCommandCenter", "HP OMEN Gaming Hub", false),
    (
        "AcerIncorporated.AcerCareCenterS",
        "Acer Care Center",
        false,
    ),
    (
        "AcerIncorporated.AcerRegistration",
        "Acer product registration",
        true,
    ),
    (
        "B9ECED6F.ASUSPCAssistant",
        "MyASUS (battery and fan settings on some models)",
        false,
    ),
    ("B9ECED6F.Glidex", "ASUS GlideX screen sharing", true),
    ("B9ECED6F.ScreenPadMaster", "ASUS ScreenXpert", false),
    ("9426MICRO-STARINTERNATION.MSICenter", "MSI Center", false),
    (
        "9426MICRO-STARINTERNATION.BusinessCenter",
        "MSI Center Pro",
        false,
    ),
    (
        "E0469640.SmartAppearance",
        "Lenovo Smart Appearance (camera effects)",
        false,
    ),
    (
        "SAMSUNGELECTRONICSCoLtd.SamsungQuickShare",
        "Samsung Quick Share",
        false,
    ),
    (
        "SAMSUNGELECTRONICSCO.LTD.PCGallery",
        "Samsung Gallery",
        true,
    ),
    ("SAMSUNGELECTRONICSCoLtd.SamsungFlux", "Samsung Flow", false),
    (
        "SAMSUNGELECTRONICSCoLtd.SamsungNotes",
        "Samsung Notes",
        false,
    ),
    (
        "SAMSUNGELECTRONICSCO.LTD.SamsungStudio",
        "Samsung Studio video editor",
        true,
    ),
    (
        "SAMSUNGELECTRONICSCO.LTD.SamsungScreenRecording",
        "Samsung Screen Recorder",
        true,
    ),
    (
        "SAMSUNGELECTRONICSCO.LTD.Bixby",
        "Samsung Bixby voice assistant",
        true,
    ),
    (
        "SAMSUNGELECTRONICSCO.LTD.SamsungWelcome",
        "Samsung Galaxy Book Experience",
        true,
    ),
    (
        "SAMSUNGELECTRONICSCO.LTD.SmartThingsWindows",
        "Samsung SmartThings",
        false,
    ),
    (
        "SAMSUNGELECTRONICSCoLtd.MultiControl",
        "Samsung Multi Control",
        false,
    ),
    (
        "SAMSUNGELECTRONICSCoLtd.SecondScreen",
        "Samsung Second Screen",
        false,
    ),
    (
        "SAMSUNGELECTRONICSCO.LTD.PENUP",
        "Samsung PENUP drawing app",
        true,
    ),
];

fn known(name: &str) -> Option<&'static (&'static str, &'static str, bool)> {
    let lower = name.to_lowercase();
    KNOWN
        .iter()
        .find(|(prefix, _, _)| lower.starts_with(&prefix.to_lowercase()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct App {
    /// Short name, like `Microsoft.BingWeather`.
    pub name: String,
    /// What Windows calls this exact installed version; what removal uses.
    pub full_name: String,
    /// Who made it, shortened (like `Microsoft Corporation`).
    pub publisher: String,
    pub version: String,
    /// Whether Windows itself allows removing it.
    pub removable: bool,
    /// Whether FusionPC refuses to remove it, and why.
    pub kept: Option<&'static str>,
    /// A plain description, if this is an app people commonly ask about.
    pub about: Option<&'static str>,
    /// The name the app's manifest gives it (`Oh My Posh` for `ohmyposh.cli`), when written there
    /// as plain text; `list` reads it, `describe` leaves it empty.
    pub title: Option<String>,
    /// Whether people commonly remove it (a preinstalled extra, trial or promotion).
    pub often_removed: bool,
    /// The folder the package lives in, where its manifest and logo are.
    pub install_location: Option<String>,
    /// When this version was installed, and when the app was last started, in seconds since
    /// 1970, where the caller found out (`list` leaves them empty).
    pub installed: Option<u64>,
    pub last_used: Option<u64>,
}

impl App {
    /// Whether FusionPC will offer to remove it.
    pub fn can_remove(&self) -> bool {
        self.removable && self.kept.is_none() && valid_full_name(&self.full_name)
    }
}

pub use fusionpc_win::packages::Package;

/// Package full names are letters, digits, `.`, `_`, `-` and `~`, and nothing else.
pub fn valid_full_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'~'))
}

fn shorten_publisher(text: &str) -> String {
    for part in text.split(',') {
        if let Some(cn) = part.trim().strip_prefix("CN=") {
            return cn.trim_matches('"').to_string();
        }
    }
    text.to_string()
}

fn keep_reason(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    KEEP_PREFIXES
        .iter()
        .any(|p| lower.starts_with(&p.to_lowercase()))
        .then_some("part of Windows")
}

/// The apps among the packages Windows lists, by name. Frameworks (libraries other apps use) are
/// left out.
pub fn describe(packages: Vec<Package>) -> Vec<App> {
    let mut apps: Vec<App> = packages
        .into_iter()
        .filter(|p| !p.framework && !p.name.is_empty() && !p.full_name.is_empty())
        .map(|p| {
            let info = known(&p.name);
            App {
                about: info.map(|(_, what, _)| *what),
                title: None,
                often_removed: info.is_some_and(|(_, _, often)| *often),
                kept: keep_reason(&p.name),
                removable: !p.system,
                publisher: shorten_publisher(&p.publisher),
                version: p.version,
                install_location: p.location.filter(|l| !l.trim().is_empty()),
                name: p.name,
                full_name: p.full_name,
                installed: None,
                last_used: None,
            }
        })
        .collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps.dedup_by(|a, b| a.full_name == b.full_name);
    apps
}

/// The logo an app's manifest names: the small square one the Start menu uses
/// (`Square44x44Logo`), or else the Store logo (`<Logo>`). A relative path inside the package.
pub fn logo_in_manifest(manifest: &str) -> Option<String> {
    let attribute = "Square44x44Logo=\"";
    if let Some(start) = manifest.find(attribute) {
        let rest = &manifest[start + attribute.len()..];
        if let Some(end) = rest.find('"') {
            return Some(rest[..end].to_string());
        }
    }
    let start = manifest.find("<Logo>")? + "<Logo>".len();
    let end = manifest[start..].find("</Logo>")?;
    Some(manifest[start..start + end].trim().to_string())
}

/// Of the files Windows keeps for one logo (`Logo.png` is stored as `Logo.scale-100.png`,
/// `Logo.targetsize-32.png`, `Logo.targetsize-32_altform-unplated.png` and so on), the best for a
/// small icon on a light or dark page: a transparent ("unplated") one about 32 pixels big.
pub fn best_logo_file(logo: &str, files: &[String]) -> Option<String> {
    let logo = logo.replace('/', "\\");
    let (folder, name) = match logo.rsplit_once('\\') {
        Some((folder, name)) => (Some(folder), name),
        None => (None, logo.as_str()),
    };
    let (stem, extension) = name.rsplit_once('.')?;
    let stem_dot = format!("{}.", stem.to_lowercase());
    let extension = format!(".{}", extension.to_lowercase());
    let score = |file: &str| -> Option<i32> {
        let lower = file.to_lowercase();
        if lower == name.to_lowercase() {
            return Some(10);
        }
        if !lower.starts_with(&stem_dot) || !lower.ends_with(&extension) {
            return None;
        }
        let mut score = 0;
        if lower.contains("altform-unplated") {
            score += 40;
        }
        if lower.contains("contrast-") {
            score -= 100;
        }
        for (size, points) in [
            ("targetsize-32", 30),
            ("targetsize-48", 28),
            ("targetsize-24", 24),
            ("targetsize-64", 20),
        ] {
            if lower.contains(&format!("{size}.")) || lower.contains(&format!("{size}_")) {
                score += points;
            }
        }
        if lower.contains("scale-200") {
            score += 15;
        } else if lower.contains("scale-100") {
            score += 12;
        }
        Some(score)
    };
    let best = files
        .iter()
        .filter_map(|f| score(f).map(|s| (s, f)))
        .max_by_key(|(s, f)| (*s, std::cmp::Reverse((*f).clone())))?
        .1;
    Some(match folder {
        Some(folder) => format!("{folder}\\{best}"),
        None => best.clone(),
    })
}

/// The id of the app a package shows in the Start menu: the first `<Application>` not hidden from
/// the app list (`AppListEntry="none"`), so Teams opens itself rather than its "Remote Module".
pub fn app_id_in_manifest(manifest: &str) -> Option<String> {
    let id_of = |block: &str| {
        let tag = format!(" {}", &block[..block.find('>')?]);
        let attribute = " Id=\"";
        let value = &tag[tag.find(attribute)? + attribute.len()..];
        Some(value.split('"').next()?.to_string()).filter(|id| !id.is_empty())
    };
    let blocks: Vec<&str> = manifest
        .split("<Application ")
        .skip(1)
        .map(|rest| rest.split("</Application>").next().unwrap_or(rest))
        .collect();
    blocks
        .iter()
        .filter(|block| !block.contains("AppListEntry=\"none\""))
        .find_map(|block| id_of(block))
        .or_else(|| id_of(blocks.first()?))
}

/// What Windows starts an app by: `shell:AppsFolder\<family name>!<app id>`, the family name
/// being the package name and the publisher id at the end of its full name
/// (`Microsoft.WindowsTerminal_1.21.3231.0_x64__8wekyb3d8bbwe`).
pub fn start_target(full_name: &str, manifest: &str) -> Option<String> {
    let mut parts = full_name.split('_');
    let name = parts.next().filter(|n| !n.is_empty())?;
    let publisher = parts.next_back().filter(|p| !p.is_empty())?;
    let id = app_id_in_manifest(manifest)?;
    Some(format!(r"shell:AppsFolder\{name}_{publisher}!{id}"))
}

/// How to start an installed app, read from the manifest in its folder.
pub fn start(app: &App) -> Option<String> {
    let folder = std::path::Path::new(app.install_location.as_ref()?);
    let manifest = std::fs::read_to_string(folder.join("AppxManifest.xml")).ok()?;
    start_target(&app.full_name, &manifest)
}

pub fn plate_in_manifest(manifest: &str) -> Option<[u8; 3]> {
    let attribute = "BackgroundColor=\"";
    let start = manifest.find(attribute)? + attribute.len();
    let value = manifest[start..].split('"').next()?.trim();
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// An app's small logo: the PNG bytes, and the tile colour to draw it on when it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logo {
    pub png: Vec<u8>,
    pub plate: Option<[u8; 3]>,
}

/// Windows' own blue, for a white logo whose manifest names no tile colour.
const WINDOWS_BLUE: [u8; 3] = [0x00, 0x78, 0xD4];

/// An app's small logo, read from its package folder. A logo with a transparent ("unplated")
/// version stands on its own; one without, or one that is nearly all white (made to sit on a
/// coloured tile), is drawn on the tile colour its manifest names, as the Start menu does.
/// Read-only; `None` when the package hides its files or names no logo.
pub fn logo(install_location: &std::path::Path) -> Option<Logo> {
    let (file, manifest) = logo_file(install_location)?;
    let unplated = file.file_name().is_some_and(|n| {
        n.to_string_lossy()
            .to_lowercase()
            .contains("altform-unplated")
    });
    let png = read_png(&file)?;
    let white = mostly_white(&png);
    let plate = match (unplated && !white, plate_in_manifest(&manifest)) {
        (true, _) => None,
        (false, Some(colour)) => Some(colour),
        (false, None) => white.then_some(WINDOWS_BLUE),
    };
    Some(Logo { png, plate })
}

/// Whether nearly everything drawn in a picture is white or close to it, so it would vanish on a
/// light page. Pictures that cannot be read count as not white.
pub fn mostly_white(png: &[u8]) -> bool {
    let Ok(picture) = image::load_from_memory(png) else {
        return false;
    };
    let rgba = picture.to_rgba8();
    let (mut drawn, mut white) = (0u32, 0u32);
    for pixel in rgba.pixels() {
        let [r, g, b, a] = pixel.0;
        if a < 64 {
            continue;
        }
        drawn += 1;
        if r > 225 && g > 225 && b > 225 {
            white += 1;
        }
    }
    drawn > 0 && white * 10 >= drawn * 8
}

/// The bytes of an app's small logo (a PNG), read from its package folder. Read-only; `None` when
/// the package hides its files or names no logo.
pub fn logo_png(install_location: &std::path::Path) -> Option<Vec<u8>> {
    read_png(&logo_file(install_location)?.0)
}

/// The logo file to show, and the manifest text it was named in.
fn logo_file(install_location: &std::path::Path) -> Option<(std::path::PathBuf, String)> {
    let manifest = std::fs::read_to_string(install_location.join("AppxManifest.xml")).ok()?;
    let logo = logo_in_manifest(&manifest)?;
    let logo_path = install_location.join(logo.replace('/', "\\"));
    let folder = logo_path.parent()?;
    let files: Vec<String> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let name = logo_path.file_name()?.to_string_lossy().into_owned();
    let chosen = best_logo_file(&name, &files)?;
    Some((folder.join(chosen), manifest))
}

/// A small PNG file's bytes; anything large or not a PNG is left alone.
fn read_png(file: &std::path::Path) -> Option<Vec<u8>> {
    const MOST: u64 = 512 * 1024;
    if std::fs::metadata(file).ok()?.len() > MOST {
        return None;
    }
    let bytes = std::fs::read(file).ok()?;
    bytes.starts_with(b"\x89PNG").then_some(bytes)
}

/// The name a manifest gives its package (`<Properties><DisplayName>`), when it is plain text.
/// A name kept in the package's resources (`ms-resource:...`) or an empty one gives `None`.
pub fn name_in_manifest(manifest: &str) -> Option<String> {
    display_name(manifest).filter(|name| !name.to_lowercase().starts_with("ms-resource:"))
}

/// What `<Properties><DisplayName>` holds, plain text or an `ms-resource:` reference.
fn display_name(manifest: &str) -> Option<String> {
    let properties = manifest.split_once("<Properties>")?.1;
    let properties = properties.split("</Properties>").next()?;
    let start = properties.find("<DisplayName>")? + "<DisplayName>".len();
    let end = properties.get(start..)?.find("</DisplayName>")? + start;
    let name = properties.get(start..end)?.trim();
    if name.is_empty() {
        return None;
    }
    let name = name
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    Some(name)
}

/// The indirect string Windows reads a package's `ms-resource:` name from
/// (`@{<full name>?ms-resource://<name>/Resources/AppName}`), the way the Start menu does. `None`
/// for a name that is not a resource reference.
fn resource_source(display: &str, name: &str, full_name: &str) -> Option<String> {
    let prefix = display.get(..12)?;
    if !prefix.eq_ignore_ascii_case("ms-resource:") {
        return None;
    }
    let rest = display.get(12..)?;
    let uri = if let Some(path) = rest.strip_prefix("///") {
        // No package named: the package's own.
        format!("ms-resource://{name}/{path}")
    } else if rest.starts_with("//") {
        format!("ms-resource:{rest}")
    } else if rest.starts_with('/') {
        format!("ms-resource://{name}{rest}")
    } else if rest.contains('/') {
        format!("ms-resource://{name}/{rest}")
    } else {
        format!("ms-resource://{name}/Resources/{rest}")
    };
    Some(format!("@{{{full_name}?{uri}}}"))
}

/// The name in the manifest in an app's package folder, if it has a plain one.
pub fn title(install_location: &std::path::Path) -> Option<String> {
    name_in_manifest(&std::fs::read_to_string(install_location.join("AppxManifest.xml")).ok()?)
}

/// The name people see for a package, from its `manifest`: plain text as it is, a name kept in the
/// package's resources looked up with `resolve` (Windows' indirect strings).
fn title_from(
    manifest: &str,
    name: &str,
    full_name: &str,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let display = display_name(manifest)?;
    match resource_source(&display, name, full_name) {
        Some(source) => resolve(&source).filter(|text| !text.trim().is_empty()),
        None => Some(display),
    }
}

/// The Windows apps installed for the current person, from Windows' package manager, with the
/// names their manifests give them.
pub fn list() -> io::Result<Vec<App>> {
    let mut apps = fusionpc_win::packages::installed()
        .map(describe)
        .map_err(|why| io::Error::other(format!("Windows said: {why}")))?;
    for app in &mut apps {
        let manifest = app.install_location.as_deref().and_then(|folder| {
            std::fs::read_to_string(std::path::Path::new(folder).join("AppxManifest.xml")).ok()
        });
        app.title = manifest.and_then(|manifest| {
            title_from(
                &manifest,
                &app.name,
                &app.full_name,
                &fusionpc_win::text::indirect,
            )
        });
    }
    Ok(apps)
}

/// Removes one app for the current person, through Windows' package manager. Refuses anything
/// `can_remove` says no to.
pub fn remove(app: &App) -> io::Result<()> {
    remove_with(app, &fusionpc_win::packages::remove)
}

/// `remove`, with the call that does the removing passed in (so tests remove nothing).
fn remove_with(app: &App, removal: &dyn Fn(&str) -> Result<(), String>) -> io::Result<()> {
    if !app.can_remove() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} cannot be removed from here", app.name),
        ));
    }
    let result = removal(&app.full_name);
    crate::audit::record(
        crate::audit::Kind::Program,
        "remove app",
        &app.name,
        None,
        Some(app.full_name.clone()),
        result.clone(),
    );
    result.map_err(|why| io::Error::other(format!("Windows said: {why}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::cell::RefCell;

    /// Packages as Windows' package manager lists them.
    fn sample() -> Vec<Package> {
        let package = |name: &str, full_name: &str, publisher: &str, system, framework| Package {
            name: name.into(),
            full_name: full_name.into(),
            publisher: publisher.into(),
            version: full_name.split('_').nth(1).unwrap_or_default().into(),
            location: None,
            system,
            framework,
        };
        vec![
            package(
                "Microsoft.BingWeather",
                "Microsoft.BingWeather_4.53.51.0_x64__8wekyb3d8bbwe",
                "CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US",
                false,
                false,
            ),
            package(
                "Microsoft.WindowsStore",
                "Microsoft.WindowsStore_22.0_x64__8wekyb3d8bbwe",
                "CN=Microsoft Corporation",
                false,
                false,
            ),
            package(
                "Microsoft.VCLibs.140.00",
                "Microsoft.VCLibs.140.00_14.0_x64__8wekyb3d8bbwe",
                "CN=Microsoft",
                false,
                true,
            ),
            package(
                "Contoso.Locked",
                "Contoso.Locked_1.0_x64__abc",
                "CN=Contoso",
                true,
                false,
            ),
            package(
                "Spotify.Music",
                "Spotify.Music_1.2_x64__zpdnekdrzrea0",
                "CN=Spotify AB",
                false,
                false,
            ),
        ]
    }

    #[test]
    fn the_listing_leaves_out_libraries_and_marks_what_is_kept_or_locked() {
        let apps = describe(sample());
        let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Contoso.Locked",
                "Microsoft.BingWeather",
                "Microsoft.WindowsStore",
                "Spotify.Music"
            ]
        );
        let by = |n: &str| apps.iter().find(|a| a.name == n).expect("present");
        assert!(by("Microsoft.BingWeather").can_remove());
        assert_eq!(
            by("Microsoft.BingWeather").publisher,
            "Microsoft Corporation"
        );
        assert!(
            !by("Microsoft.WindowsStore").can_remove(),
            "the Store stays"
        );
        assert!(
            !by("Contoso.Locked").can_remove(),
            "signed as part of Windows"
        );
        assert!(by("Spotify.Music").can_remove());
        assert!(describe(Vec::new()).is_empty());
    }

    #[test]
    fn the_start_menu_logo_is_found_in_the_manifest() {
        let manifest = r#"<Package><Properties><Logo>Assets\StoreLogo.png</Logo></Properties>
            <Applications><Application><uap:VisualElements Square150x150Logo="Assets\Med.png"
            Square44x44Logo="Assets\AppList.png" /></Application></Applications></Package>"#;
        assert_eq!(
            logo_in_manifest(manifest).as_deref(),
            Some(r"Assets\AppList.png")
        );
        let store_only =
            "<Package><Properties><Logo> Images\\Logo.png </Logo></Properties></Package>";
        assert_eq!(
            logo_in_manifest(store_only).as_deref(),
            Some(r"Images\Logo.png")
        );
        assert_eq!(logo_in_manifest("<Package/>"), None);
    }

    fn tiny_png(rgba: [u8; 4]) -> Vec<u8> {
        let picture = image::RgbaImage::from_pixel(4, 4, image::Rgba(rgba));
        let mut bytes = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("encode");
        bytes.into_inner()
    }

    #[test]
    fn a_white_logo_is_told_apart_from_a_coloured_one() {
        assert!(mostly_white(&tiny_png([255, 255, 255, 255])));
        assert!(!mostly_white(&tiny_png([0, 120, 212, 255])));
        assert!(
            !mostly_white(&tiny_png([255, 255, 255, 0])),
            "nothing drawn"
        );
        assert!(!mostly_white(b"not a picture"));
    }

    #[test]
    fn an_app_starts_by_its_family_name_and_app_id() {
        let manifest = r#"<Package><Applications><Application Id="App" Executable="wt.exe">
            <uap:VisualElements Square44x44Logo="a.png" /></Application></Applications></Package>"#;
        assert_eq!(
            start_target(
                "Microsoft.WindowsTerminal_1.21.3231.0_x64__8wekyb3d8bbwe",
                manifest
            )
            .as_deref(),
            Some(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
        );
        assert_eq!(start_target("NoParts", manifest), None);
        assert_eq!(start_target("A_1_x64__p", "<Package/>"), None);
    }

    #[test]
    fn an_app_hidden_from_the_start_menu_is_not_the_one_opened() {
        let teams = r#"<Applications>
            <Application Id="MSTeamsRemoteModuleContainer" Executable="ms-teams.exe">
              <uap:VisualElements DisplayName="Microsoft Teams Remote Module" AppListEntry="none" />
            </Application>
            <Application Id="MSTeams" Executable="ms-teams.exe">
              <uap:VisualElements DisplayName="Microsoft Teams" />
            </Application></Applications>"#;
        assert_eq!(app_id_in_manifest(teams).as_deref(), Some("MSTeams"));
        let all_hidden = r#"<Application Id="Only"><x AppListEntry="none" /></Application>"#;
        assert_eq!(app_id_in_manifest(all_hidden).as_deref(), Some("Only"));
    }

    #[test]
    fn the_tile_colour_comes_from_the_manifest_unless_it_is_transparent() {
        assert_eq!(
            plate_in_manifest(r##"<uap:VisualElements BackgroundColor="#0078D4" />"##),
            Some([0x00, 0x78, 0xD4])
        );
        assert_eq!(
            plate_in_manifest(r#"<uap:VisualElements BackgroundColor="transparent" />"#),
            None
        );
        assert_eq!(plate_in_manifest("<Package/>"), None);
        assert_eq!(plate_in_manifest(r##"BackgroundColor="#12""##), None);
    }

    #[test]
    fn the_best_small_transparent_logo_file_is_chosen() {
        let files: Vec<String> = [
            "AppList.scale-100.png",
            "AppList.targetsize-32.png",
            "AppList.targetsize-32_altform-unplated.png",
            "AppList.targetsize-256_altform-unplated.png",
            "AppList.targetsize-32_contrast-black.png",
            "Other.png",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            best_logo_file(r"Assets\AppList.png", &files).as_deref(),
            Some(r"Assets\AppList.targetsize-32_altform-unplated.png")
        );
        assert_eq!(
            best_logo_file("Logo.png", &["Logo.png".to_string()]).as_deref(),
            Some("Logo.png")
        );
        assert_eq!(best_logo_file("Missing.png", &files), None);
    }

    #[test]
    fn a_name_kept_in_the_package_resources_is_looked_up_like_the_start_menu_does() {
        let full = "MSTeams_25.1.0.0_x64__8wekyb3d8bbwe";
        let resolve = |source: &str| {
            (source
                == "@{MSTeams_25.1.0.0_x64__8wekyb3d8bbwe?ms-resource://MSTeams/Resources/AppName}")
                .then(|| "Microsoft Teams".to_string())
        };
        let manifest = "<Properties><DisplayName>ms-resource:AppName</DisplayName></Properties>";
        assert_eq!(
            title_from(manifest, "MSTeams", full, &resolve).as_deref(),
            Some("Microsoft Teams")
        );
        // A plain name is used as it is, without asking Windows.
        let plain = "<Properties><DisplayName>Slack</DisplayName></Properties>";
        assert_eq!(
            title_from(plain, "Slack", full, &|_| None).as_deref(),
            Some("Slack")
        );
        // A name Windows cannot find gives none, not the reference itself.
        assert_eq!(title_from(manifest, "MSTeams", full, &|_| None), None);
        // The other shapes a reference takes.
        assert_eq!(
            resource_source("ms-resource:///Resources/Title", "P", "P_1"),
            Some("@{P_1?ms-resource://P/Resources/Title}".into())
        );
        assert_eq!(
            resource_source("ms-resource://Other/Strings/Name", "P", "P_1"),
            Some("@{P_1?ms-resource://Other/Strings/Name}".into())
        );
        assert_eq!(
            resource_source("MS-RESOURCE:Strings/Name", "P", "P_1"),
            Some("@{P_1?ms-resource://P/Strings/Name}".into())
        );
        assert_eq!(resource_source("Slack", "P", "P_1"), None);
    }

    #[test]
    fn the_manifest_name_is_used_only_when_it_is_plain_text() {
        let oh_my_posh = r#"<Package><Identity Name="ohmyposh.cli"/><Properties>
            <DisplayName>Oh My Posh</DisplayName><PublisherDisplayName>Jan</PublisherDisplayName>
            </Properties><Applications><Application Id="OhMyPosh">
            <uap:VisualElements DisplayName="Oh My Posh" Description="Oh My Posh CLI"/>
            </Application></Applications></Package>"#;
        assert_eq!(name_in_manifest(oh_my_posh).as_deref(), Some("Oh My Posh"));
        let resource = "<Properties><DisplayName>ms-resource:AppName</DisplayName></Properties>";
        assert_eq!(name_in_manifest(resource), None);
        assert_eq!(
            name_in_manifest("<Properties><DisplayName>  </DisplayName></Properties>"),
            None
        );
        assert_eq!(
            name_in_manifest("<Properties><DisplayName>Tom &amp; Jerry</DisplayName></Properties>")
                .as_deref(),
            Some("Tom & Jerry")
        );
        assert_eq!(name_in_manifest("<Package/>"), None);
        assert_eq!(
            name_in_manifest("<Properties><DisplayName>No end</Properties>"),
            None,
            "a damaged manifest gives nothing"
        );
        let dir = TempDir::new();
        std::fs::write(dir.path().join("AppxManifest.xml"), oh_my_posh).expect("manifest");
        assert_eq!(title(dir.path()).as_deref(), Some("Oh My Posh"));
        assert_eq!(title(&dir.path().join("missing")), None);
    }

    #[test]
    fn a_logo_is_read_from_the_package_folder() {
        let dir = TempDir::new();
        std::fs::write(
            dir.path().join("AppxManifest.xml"),
            r#"<Package><uap:VisualElements Square44x44Logo="Assets\Small.png"/></Package>"#,
        )
        .expect("manifest");
        std::fs::create_dir_all(dir.path().join("Assets")).expect("assets");
        std::fs::write(
            dir.path().join(r"Assets\Small.targetsize-32.png"),
            tiny_png([0, 120, 212, 255]),
        )
        .expect("logo");
        assert!(logo_png(dir.path()).is_some_and(|b| b.starts_with(b"\x89PNG")));
        std::fs::write(
            dir.path().join("AppxManifest.xml"),
            r##"<Package><uap:VisualElements BackgroundColor="#0078D4" Square44x44Logo="Assets\Small.png"/></Package>"##,
        )
        .expect("manifest");
        assert_eq!(
            logo(dir.path()).and_then(|l| l.plate),
            Some([0x00, 0x78, 0xD4]),
            "no unplated file, so it sits on its tile colour"
        );
        std::fs::write(
            dir.path()
                .join(r"Assets\Small.targetsize-32_altform-unplated.png"),
            tiny_png([0, 120, 212, 255]),
        )
        .expect("unplated");
        assert_eq!(
            logo(dir.path()).map(|l| l.plate),
            Some(None),
            "a transparent version stands on its own"
        );
        std::fs::write(
            dir.path()
                .join(r"Assets\Small.targetsize-32_altform-unplated.png"),
            tiny_png([255, 255, 255, 255]),
        )
        .expect("white");
        assert_eq!(
            logo(dir.path()).and_then(|l| l.plate),
            Some([0x00, 0x78, 0xD4]),
            "a white one goes back on its tile colour"
        );
        // The chosen file is now the unplated one; a broken one is not used.
        std::fs::write(
            dir.path()
                .join(r"Assets\Small.targetsize-32_altform-unplated.png"),
            b"not a png",
        )
        .expect("write");
        assert_eq!(logo_png(dir.path()), None, "only real PNG files are used");
    }

    #[test]
    fn well_known_apps_get_a_plain_description_and_an_often_removed_flag() {
        let apps = describe(sample());
        let weather = apps
            .iter()
            .find(|a| a.name == "Microsoft.BingWeather")
            .expect("present");
        assert_eq!(weather.about, Some("Weather"));
        assert!(weather.often_removed);
        let spotify = apps
            .iter()
            .find(|a| a.name == "Spotify.Music")
            .expect("present");
        assert_eq!(spotify.about, Some("Spotify"));
        assert!(!spotify.often_removed);
        let locked = apps
            .iter()
            .find(|a| a.name == "Contoso.Locked")
            .expect("present");
        assert_eq!(locked.about, None);
        // A protected app is never "often removed", whatever the list says.
        assert!(
            KNOWN
                .iter()
                .all(|(prefix, _, often)| !*often || keep_reason(prefix).is_none()),
            "no protected app is suggested for removal"
        );
    }

    #[test]
    fn only_a_well_formed_package_name_counts() {
        assert!(valid_full_name(
            "Microsoft.BingWeather_4.53.51.0_x64__8wekyb3d8bbwe"
        ));
        for bad in [
            "",
            "a b",
            "x'; Remove-Item C:\\ -Recurse; '",
            "x$(calc)",
            "x`n",
            "..\\x",
            "a;b",
        ] {
            assert!(!valid_full_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn removing_passes_exactly_one_full_name_and_refuses_kept_apps() {
        let removed = RefCell::new(Vec::new());
        let removal = |full_name: &str| {
            removed.borrow_mut().push(full_name.to_string());
            Ok(())
        };
        let apps = describe(sample());
        let by = |n: &str| apps.iter().find(|a| a.name == n).expect("present");
        remove_with(by("Microsoft.BingWeather"), &removal).expect("removes");
        for kept in ["Microsoft.WindowsStore", "Contoso.Locked"] {
            let refused = remove_with(by(kept), &removal).expect_err("kept");
            assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        }
        let mut odd = by("Spotify.Music").clone();
        odd.full_name = "x'; calc; '".into();
        assert!(remove_with(&odd, &removal).is_err(), "not a package name");
        assert_eq!(
            *removed.borrow(),
            ["Microsoft.BingWeather_4.53.51.0_x64__8wekyb3d8bbwe"],
            "the refused ones never reached Windows"
        );
        let failed = remove_with(by("Spotify.Music"), &|_| Err("in use".into()))
            .expect_err("Windows said no");
        assert_eq!(failed.to_string(), "Windows said: in use");
    }
}
