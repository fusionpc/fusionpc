//! FusionPC's own updates, done the way PowerToys does them: at most once a day the app asks a
//! release feed whether there is a newer version; if there is, it says so (About, and a quiet note),
//! downloads the installer for this PC's processor when asked, checks it, and starts it only when
//! the person presses Install.
//!
//! The feed is a GitHub-style "latest release" JSON (`tag_name`, `html_url`, `prerelease`,
//! `assets` with `name`, `browser_download_url`, `size` and `digest`), so it can be GitHub's own
//! API, or any HTTPS address that answers the same way. [`FEED`] is GitHub's. While [`PUBLISHER`]
//! is empty (releases are not signed yet) FusionPC only checks and tells: it says a newer version
//! is available and links to its release page, and downloads and starts nothing.
//! `FUSIONPC_UPDATE_FEED` (and `FUSIONPC_UPDATE_PUBLISHER`) point a debug build elsewhere for
//! testing; a release build never reads them, since any program the person runs may set them.
//!
//! What a download must pass before it can be started: it came over HTTPS, its SHA-256 matches the
//! feed's `digest`, and its Authenticode signature is valid and its certificate's full subject is
//! [`PUBLISHER`]. Anything else is deleted and reported. The checks run again just before the installer
//! starts.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The release feed: GitHub's "latest release" of FusionPC's repository. FusionPC downloads and
/// starts an update only once [`PUBLISHER`] is set too, since an installer is only started when its
/// signer is known; until then it only tells.
pub const FEED: &str = "https://api.github.com/repos/fusionpc/fusionpc/releases/latest";

/// Whose signature an installer must carry, once FusionPC's releases are signed: the signing
/// certificate's full subject as Windows writes it (`C=…, S=…, L=…, O=…, CN=…`), not only its
/// name, which any certificate authority may put on anyone's certificate. Empty: FusionPC tells
/// about a newer version but does not download or install it.
pub const PUBLISHER: &str = "";

/// The WinGet package id, once FusionPC is in WinGet's catalog; updates could then also go
/// through WinGet (like every other program on the Updates tab). Empty: not registered yet.
pub const WINGET_ID: &str = "";

/// How often the app asks the feed on its own.
pub const CHECK_EVERY_SECONDS: i64 = 24 * 3600;

/// The largest feed answer read (GitHub's are a few kilobytes).
const FEED_LIMIT: usize = 2 << 20;

/// Reads the feed over HTTPS (what [`check`] is given outside tests).
pub fn fetch_feed(url: &str) -> io::Result<Vec<u8>> {
    fusionpc_win::net::get(url, FEED_LIMIT)
}

/// Where the updater points: the feed and the expected signer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub feed: String,
    pub publisher: String,
}

impl Source {
    /// Whether FusionPC may download and start an update: only when it knows whose signature the
    /// installer must carry. Otherwise it only tells that a newer version exists.
    pub fn can_install(&self) -> bool {
        !self.publisher.trim().is_empty()
    }
}

/// Why an update is not downloaded or started while no publisher is set.
pub const NOT_SIGNED: &str = "FusionPC's releases are not signed yet, so it does not install updates itself; download the new version from its release page";

/// The feed and signer to use: the built-in ones, or in a debug build the environment's for
/// testing. `None` when no feed is set up; the publisher may be empty (see [`Source::can_install`]).
pub fn source(env: &dyn Fn(&str) -> Option<String>) -> Option<Source> {
    source_from(env, FEED, PUBLISHER, cfg!(debug_assertions))
}

fn source_from(
    env: &dyn Fn(&str) -> Option<String>,
    built_in_feed: &str,
    built_in_publisher: &str,
    testing: bool,
) -> Option<Source> {
    let from_env = |name: &str| {
        testing
            .then(|| env(name))
            .flatten()
            .filter(|value| !value.trim().is_empty())
    };
    if let Some(feed) = from_env("FUSIONPC_UPDATE_FEED") {
        return Some(Source {
            feed,
            publisher: from_env("FUSIONPC_UPDATE_PUBLISHER")
                .unwrap_or_else(|| built_in_publisher.to_string()),
        });
    }
    (!built_in_feed.is_empty()).then(|| Source {
        feed: built_in_feed.to_string(),
        publisher: built_in_publisher.to_string(),
    })
}

/// One installer file of a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// Lower-case hex SHA-256, from the feed's `digest` (`sha256:...`).
    pub sha256: String,
}

/// What the feed says about the newest release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// Like `0.2.0` (a leading `v` is dropped).
    pub version: String,
    /// The release's web page, for "What's new".
    pub page: String,
    pub prerelease: bool,
    /// The installer for this PC, if the release has one.
    pub asset: Option<Asset>,
    /// The portable zip for this PC, if the release has one.
    #[serde(default)]
    pub zip: Option<Asset>,
}

impl Release {
    /// What to download to update a copy of this kind: the MSI for the installed one, the zip for
    /// the others.
    pub fn asset_for(&self, kind: InstallKind) -> Option<&Asset> {
        match kind {
            InstallKind::Installed => self.asset.as_ref(),
            InstallKind::OneLineStart | InstallKind::Portable => self.zip.as_ref(),
        }
    }
}

#[derive(Deserialize)]
struct FeedRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<FeedAsset>,
}

#[derive(Deserialize, Clone)]
struct FeedAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// The installer for `arch` (`x64` or `arm64`): its name names the processor and it is an MSI (or
/// an EXE when there is no MSI). Assets without a SHA-256 are never picked.
fn pick(assets: Vec<FeedAsset>, arch: &str) -> Option<Asset> {
    pick_kinds(assets, arch, &[".msi", ".exe"])
}

/// The portable zip for `arch`.
fn pick_zip(assets: Vec<FeedAsset>, arch: &str) -> Option<Asset> {
    pick_kinds(assets, arch, &[".zip"])
}

fn pick_kinds(assets: Vec<FeedAsset>, arch: &str, endings: &[&str]) -> Option<Asset> {
    let mut fitting: Vec<Asset> = assets
        .into_iter()
        .filter_map(|a| {
            let lower = a.name.to_lowercase();
            let sha256 = a
                .digest
                .as_deref()
                .and_then(|d| d.strip_prefix("sha256:"))
                .map(str::to_lowercase)
                .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
            (lower.contains(arch)
                && endings.iter().any(|end| lower.ends_with(end))
                && a.browser_download_url
                    .to_lowercase()
                    .starts_with("https://"))
            .then_some(Asset {
                name: a.name,
                url: a.browser_download_url,
                size: a.size,
                sha256,
            })
        })
        .collect();
    fitting.sort_by_key(|a| !a.name.to_lowercase().ends_with(".msi"));
    fitting.into_iter().next()
}

/// Reads the feed's answer.
pub fn parse_release(json: &str, arch: &str) -> io::Result<Release> {
    let feed: FeedRelease =
        serde_json::from_str(json).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Release {
        version: feed
            .tag_name
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_string(),
        page: feed.html_url,
        prerelease: feed.prerelease,
        zip: pick_zip(feed.assets.clone(), arch),
        asset: pick(feed.assets, arch),
    })
}

/// The numbers of a version like `1.2.10` (anything after a `-` or `+` is ignored).
fn numbers(version: &str) -> Vec<u64> {
    version
        .split(['-', '+'])
        .next()
        .unwrap_or("")
        .split('.')
        .map(|part| part.trim().parse().unwrap_or(0))
        .collect()
}

/// Whether `candidate` is newer than `current`, number by number (`0.10` is newer than `0.9`).
pub fn newer(current: &str, candidate: &str) -> bool {
    let (mut a, mut b) = (numbers(current), numbers(candidate));
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    b > a
}

/// The processor name installers use for this PC.
pub fn arch() -> &'static str {
    match fusionpc_win::platform().native {
        fusionpc_win::Architecture::Arm64 => "arm64",
        _ => "x64",
    }
}

/// Where the updater stands, kept between runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub state: State,
    /// When the feed was last asked, in seconds since 1970; 0 for never.
    #[serde(default)]
    pub last_checked: i64,
    #[serde(default)]
    pub release: Option<Release>,
    /// The checked installer, once downloaded.
    #[serde(default)]
    pub installer: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    /// No feed is set up yet.
    #[default]
    NotSetUp,
    UpToDate,
    /// A newer version exists; nothing downloaded yet.
    ReadyToDownload,
    /// A newer version is downloaded and checked.
    ReadyToInstall,
    /// The feed could not be asked.
    NetworkError(String),
    /// The download failed or did not pass the checks.
    ErrorDownloading(String),
}

impl Status {
    /// Whether the app should ask the feed again on its own.
    pub fn due(&self, now: i64) -> bool {
        now - self.last_checked >= CHECK_EVERY_SECONDS
    }

    /// The saved answer for the version running now (`current`): a release that is not newer
    /// than it means FusionPC is up to date, whatever an older copy saved. When it was checked
    /// stays, so the daily check still waits its day.
    pub fn settled(self, current: &str) -> Status {
        let waiting = matches!(
            self.state,
            State::ReadyToDownload | State::ReadyToInstall | State::ErrorDownloading(_)
        );
        let stale = self
            .release
            .as_ref()
            .is_some_and(|r| !newer(current, &r.version));
        if waiting && stale {
            Status {
                state: State::UpToDate,
                installer: None,
                ..self
            }
        } else {
            self
        }
    }

    /// The newer version, when there is one.
    pub fn available(&self) -> Option<&Release> {
        match self.state {
            State::ReadyToDownload | State::ReadyToInstall | State::ErrorDownloading(_) => {
                self.release.as_ref()
            }
            _ => None,
        }
    }
}

/// How this copy of FusionPC was put on the PC, which decides how it can be updated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// The MSI: `%LOCALAPPDATA%\Programs\FusionPC`. A newer MSI replaces it.
    Installed,
    /// The one-line start: `%LOCALAPPDATA%\FusionPC\Portable\<version>`. Running the line again
    /// fetches the latest.
    OneLineStart,
    /// Any other folder, such as an unpacked zip.
    Portable,
}

/// Which kind of copy `exe` is, by the folder it runs from.
pub fn install_kind(exe: &Path, env: &dyn Fn(&str) -> Option<String>) -> InstallKind {
    let Some(local) = env("LOCALAPPDATA").filter(|l| !l.trim().is_empty()) else {
        return InstallKind::Portable;
    };
    let exe = exe.to_string_lossy().to_lowercase().replace('/', "\\");
    let under = |sub: &str| {
        let root = PathBuf::from(&local).join(sub);
        let root = root.to_string_lossy().to_lowercase().replace('/', "\\");
        exe.starts_with(&format!("{}\\", root.trim_end_matches('\\')))
    };
    if under(r"Programs\FusionPC") {
        InstallKind::Installed
    } else if under(r"FusionPC\Portable") {
        InstallKind::OneLineStart
    } else {
        InstallKind::Portable
    }
}

/// The kind of the running copy.
pub fn current_install_kind() -> InstallKind {
    match std::env::current_exe() {
        Ok(exe) => install_kind(&exe, &|name| std::env::var(name).ok()),
        Err(_) => InstallKind::Portable,
    }
}

/// `%LOCALAPPDATA%\FusionPC`, where downloads and the updater's state go (not roamed).
pub fn folder(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    Some(PathBuf::from(env("LOCALAPPDATA")?).join("FusionPC"))
}

fn state_path(folder: &Path) -> PathBuf {
    folder.join("update-state.json")
}

/// What the updater remembered, as it stands for the version running now: a release saved as
/// newer by an older copy is no longer newer once FusionPC has been updated to it.
pub fn load(folder: &Path) -> Status {
    std::fs::read_to_string(state_path(folder))
        .ok()
        .and_then(|text| serde_json::from_str::<Status>(&text).ok())
        .unwrap_or_default()
        .settled(env!("CARGO_PKG_VERSION"))
}

pub fn save(folder: &Path, status: &Status) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let temporary = state_path(folder).with_extension("json.tmp");
    std::fs::write(
        &temporary,
        serde_json::to_string_pretty(status).map_err(io::Error::other)?,
    )?;
    std::fs::rename(&temporary, state_path(folder))
}

/// What a feed answer means for this version: up to date, or a newer release (keeping a
/// download already made for that same release).
pub fn assess(previous: &Status, release: Release, current: &str, now: i64) -> Status {
    if !newer(current, &release.version) {
        return Status {
            state: State::UpToDate,
            last_checked: now,
            release: Some(release),
            installer: None,
        };
    }
    let same = previous
        .release
        .as_ref()
        .is_some_and(|r| r.version == release.version);
    let installer = previous
        .installer
        .clone()
        .filter(|p| same && previous.state == State::ReadyToInstall && p.is_file());
    Status {
        state: if installer.is_some() {
            State::ReadyToInstall
        } else {
            State::ReadyToDownload
        },
        last_checked: now,
        release: Some(release),
        installer,
    }
}

/// Asks the feed and saves the answer. `fetch` gets the feed's address and returns its body (the
/// real one is `fusionpc_win::net::get`).
pub fn check(
    source: Option<&Source>,
    folder: &Path,
    now: i64,
    fetch: &dyn Fn(&str) -> io::Result<Vec<u8>>,
) -> Status {
    let previous = load(folder);
    let status = match source {
        None => Status {
            state: State::NotSetUp,
            last_checked: now,
            ..Status::default()
        },
        Some(source) => match fetch(&source.feed)
            .and_then(|body| parse_release(&String::from_utf8_lossy(&body), arch()))
        {
            Ok(release) => assess(&previous, release, env!("CARGO_PKG_VERSION"), now),
            Err(e) => Status {
                state: State::NetworkError(e.to_string()),
                last_checked: now,
                ..previous
            },
        },
    };
    let _ = save(folder, &status);
    status
}

/// Whether the installer at `path` is the one the feed described and signed as it should be.
pub fn verify(path: &Path, asset: &Asset, publisher: &str) -> Result<(), String> {
    verify_hash(path, asset)?;
    verify_signature(path, publisher)
}

/// Whether the file at `path` is the one the feed described, by its SHA-256.
pub fn verify_hash(path: &Path, asset: &Asset) -> Result<(), String> {
    let hash = fusionpc_win::net::sha256_file(path).map_err(|e| e.to_string())?;
    if hash.eq_ignore_ascii_case(&asset.sha256) {
        Ok(())
    } else {
        Err("the download does not match the release (its SHA-256 differs)".into())
    }
}

/// Whether the program at `path` carries a valid signature (from `publisher` when one is set).
pub fn verify_signature(path: &Path, publisher: &str) -> Result<(), String> {
    match fusionpc_win::net::signature(path).map_err(|e| e.to_string())? {
        fusionpc_win::net::Signature::Valid { signer, subject } => {
            if signer_matches(&subject, publisher) {
                Ok(())
            } else {
                Err(format!(
                    "the installer is signed by {signer} ({subject}), not by FusionPC's publisher"
                ))
            }
        }
        fusionpc_win::net::Signature::Unsigned => {
            Err("the installer is not signed, so it is not started".into())
        }
        fusionpc_win::net::Signature::Untrusted { code } => Err(format!(
            "Windows does not trust the installer's signature (0x{code:08X})"
        )),
    }
}

/// Whether a certificate's full subject is the publisher's: the same parts in the same order,
/// ignoring case and spaces around the commas. An empty publisher matches nothing.
fn signer_matches(subject: &str, publisher: &str) -> bool {
    let parts = |text: &str| -> Vec<String> {
        text.split(',')
            .map(|part| part.trim().to_lowercase())
            .collect()
    };
    !publisher.trim().is_empty() && parts(subject) == parts(publisher)
}

/// A file name that is safe to create in the download folder.
fn safe_name(name: &str) -> Option<&str> {
    (!name.is_empty()
        && name.len() <= 120
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
    .then_some(name)
}

/// Removes an installer this module downloaded into its own folder (an old copy, or one that
/// did not pass the checks); nothing else is removed here.
#[allow(clippy::disallowed_methods)]
fn remove_own(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Downloads the newer version's installer into `folder\Updates`, checks it and saves the result.
/// `progress` gets the bytes so far and the total.
pub fn download(
    source: &Source,
    folder: &Path,
    kind: InstallKind,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Status {
    let mut status = load(folder);
    let failed = |status: &mut Status, why: String| {
        status.state = State::ErrorDownloading(why);
        status.installer = None;
        let _ = save(folder, status);
        status.clone()
    };
    if !source.can_install() {
        return failed(&mut status, NOT_SIGNED.into());
    }
    let Some(asset) = status
        .release
        .as_ref()
        .and_then(|r| r.asset_for(kind))
        .cloned()
    else {
        return failed(
            &mut status,
            "the release has no download for this PC".into(),
        );
    };
    let Some(name) = safe_name(&asset.name) else {
        return failed(
            &mut status,
            format!("{:?} is not a plain file name", asset.name),
        );
    };
    let target = folder.join("Updates").join(name);
    let result = std::fs::create_dir_all(folder.join("Updates"))
        .and_then(|()| {
            remove_own(&target);
            fusionpc_win::net::download(&asset.url, &target, progress)
        })
        .map_err(|e| e.to_string())
        .and_then(|_| match kind {
            InstallKind::Installed => verify(&target, &asset, &source.publisher),
            // A zip has no signature of its own: the programs in it are checked once unpacked.
            _ => verify_hash(&target, &asset),
        });
    match result {
        Ok(()) => {
            status.state = State::ReadyToInstall;
            status.installer = Some(target);
            let _ = save(folder, &status);
            status
        }
        Err(why) => {
            remove_own(&target);
            failed(&mut status, why)
        }
    }
}

/// Checks the downloaded update once more and starts it. The MSI is started (Windows asks for
/// administrator rights itself if it needs them); a zip is unpacked into its own new folder and the
/// new FusionPC in it is started, beside the running one. The caller closes FusionPC afterwards.
pub fn install(source: &Source, folder: &Path, kind: InstallKind) -> Result<(), String> {
    if !source.can_install() {
        return Err(NOT_SIGNED.into());
    }
    let status = load(folder);
    let (Some(path), Some(release)) = (status.installer.clone(), status.release.as_ref()) else {
        return Err("there is no downloaded update".into());
    };
    let asset = release
        .asset_for(kind)
        .ok_or("there is no downloaded update")?;
    verify_hash(&path, asset)?;
    let program = match kind {
        InstallKind::Installed => {
            verify_signature(&path, &source.publisher)?;
            path.clone()
        }
        _ => {
            let program = unpack_version(&path, &folder.join("Portable"), &release.version)?;
            verify_signature(&program, &source.publisher)?;
            program
        }
    };
    crate::audit::record(
        crate::audit::Kind::Program,
        "install update",
        &program.to_string_lossy(),
        None,
        None,
        Ok(()),
    );
    fusionpc_win::shell_open(&program.to_string_lossy(), "").map_err(|e| e.to_string())
}

/// Unpacks the release zip into `root\<version>` (kept as it is when it is already there, like the
/// one-line start does) and returns the new `fusionpc.exe`.
pub fn unpack_version(zip: &Path, root: &Path, version: &str) -> Result<PathBuf, String> {
    let plain = !version.is_empty()
        && version.len() <= 40
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
        && !version.starts_with('.');
    if !plain {
        return Err(format!("{version:?} is not a plain version"));
    }
    let target = root.join(version);
    if !target.exists() {
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        crate::unzip::unpack(zip, &target)?;
    }
    let program = target.join("fusionpc.exe");
    if program.is_file() {
        Ok(program)
    } else {
        Err(format!("{} has no fusionpc.exe", target.display()))
    }
}

/// An older unpacked copy of FusionPC, left in `Portable` by an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldCopy {
    pub path: PathBuf,
    pub version: String,
}

/// The copies in `folder\Portable` other than the one `running` is in, oldest name first.
pub fn old_copies(folder: &Path, running: &Path) -> Vec<OldCopy> {
    let root = folder.join("Portable");
    let mut found: Vec<OldCopy> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|entry| {
            let version = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            (!version.ends_with(".partial") && !running.starts_with(&path))
                .then_some(OldCopy { path, version })
        })
        .collect();
    found.sort_by_key(|c| numbers(&c.version));
    found
}

/// Moves one of [`old_copies`] to the Recycle Bin. Nothing else is accepted, so the running copy
/// and anything outside `Portable` can never be removed through here.
pub fn remove_old_copy(folder: &Path, running: &Path, path: &Path) -> Result<(), String> {
    if !old_copies(folder, running).iter().any(|c| c.path == path) {
        return Err(format!(
            "{} is not an older copy of FusionPC",
            path.display()
        ));
    }
    crate::audit::recycle(path).map_err(|e| e.to_string())
}

/// Keeps the running copy and the newest older one (to go back to) and moves the rest of the
/// copies in `folder\Portable` to the Recycle Bin. Does nothing unless `running` is itself in
/// `Portable`, so a zip unpacked anywhere else is never touched. Returns the copies that remain.
pub fn trim_old_copies(folder: &Path, running: &Path) -> Vec<OldCopy> {
    let others = old_copies(folder, running);
    if !running.starts_with(folder.join("Portable")) || others.len() <= 1 {
        return others;
    }
    let keep = others.len() - 1;
    for copy in &others[..keep] {
        let _ = remove_old_copy(folder, running, &copy.path);
    }
    old_copies(folder, running)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feed_without_a_publisher_only_tells_and_release_builds_ignore_the_environment() {
        let real = "https://example.org/feed";
        let planted = |n: &str| {
            (n == "FUSIONPC_UPDATE_FEED").then(|| "https://evil.example/feed".to_string())
        };
        // No publisher: the feed is asked, but nothing may be downloaded or started.
        let tells = source_from(&|_| None, real, "", false).expect("checks");
        assert_eq!(tells.feed, real);
        assert!(!tells.can_install());
        // No feed: nothing at all.
        assert_eq!(source_from(&|_| None, "", "", false), None);
        // A release build ignores what another program put in the environment.
        assert_eq!(source_from(&planted, "", "", false), None);
        let set = source_from(&planted, real, "CN=FusionPC", false).expect("set up");
        assert!(set.can_install());
        assert_eq!(
            (set.feed.as_str(), set.publisher.as_str()),
            (real, "CN=FusionPC")
        );
        // A debug build may be pointed at a test feed.
        let testing = source_from(&planted, "", "", true).expect("test feed");
        assert_eq!(testing.feed, "https://evil.example/feed");
    }

    #[test]
    fn only_the_publishers_full_certificate_subject_passes() {
        let ours = "C=FR, L=Paris, O=FusionPC, CN=FusionPC";
        assert!(signer_matches(ours, ours));
        assert!(signer_matches(
            "c=FR,  l=paris, O=FusionPC, cn=fusionpc",
            ours
        ));
        // The same display name on someone else's certificate.
        assert!(!signer_matches("C=US, O=Someone, CN=FusionPC", ours));
        assert!(!signer_matches("CN=FusionPC", "FusionPC"));
        // No publisher set: nothing passes.
        assert!(!signer_matches(ours, ""));
    }
    use crate::testutil::TempDir;

    /// A release far ahead of any real version, so it is always the newer one.
    const FEED_JSON: &str = r#"{
      "tag_name": "v99.0.0", "html_url": "https://example.org/releases/v99.0.0", "prerelease": false,
      "assets": [
        {"name": "FusionPC-99.0.0-arm64.msi", "browser_download_url": "https://example.org/a.msi", "size": 5,
         "digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
        {"name": "FusionPC-99.0.0-x64.exe", "browser_download_url": "https://example.org/b.exe", "size": 6,
         "digest": "sha256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"},
        {"name": "FusionPC-99.0.0-x64.msi", "browser_download_url": "https://example.org/c.msi", "size": 7,
         "digest": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"},
        {"name": "FusionPC-99.0.0-x64-nodigest.msi", "browser_download_url": "https://example.org/d.msi", "size": 8},
        {"name": "FusionPC-99.0.0-x64-plain.msi", "browser_download_url": "http://example.org/e.msi", "size": 9,
         "digest": "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"}
      ]
    }"#;

    #[test]
    fn a_release_zip_unpacks_into_a_folder_named_by_its_version_and_is_reused() {
        let dir = TempDir::new();
        let zip = dir.path().join("r.zip");
        std::fs::write(
            &zip,
            crate::unzip::tests::make(&[("fusionpc.exe", b"MZ"), ("a/b.dll", b"x")], true, 0),
        )
        .expect("zip");
        let root = dir.path().join("Portable");
        let program = unpack_version(&zip, &root, "99.0.0").expect("unpacks");
        assert_eq!(program, root.join("99.0.0").join("fusionpc.exe"));
        assert!(root.join("99.0.0").join("a").join("b.dll").is_file());
        assert_eq!(unpack_version(&zip, &root, "99.0.0"), Ok(program), "reused");
        for bad in ["", "..", "../x", "1.0\\x", ".hidden"] {
            assert!(unpack_version(&zip, &root, bad).is_err(), "{bad}");
        }
        let empty = dir.path().join("e.zip");
        std::fs::write(
            &empty,
            crate::unzip::tests::make(&[("other.txt", b"x")], false, 0),
        )
        .expect("zip");
        assert!(
            unpack_version(&empty, &root, "0.4.0").is_err(),
            "no program in it"
        );
    }

    #[test]
    fn the_zip_for_this_processor_is_picked_beside_the_installer() {
        let feed = r#"{"tag_name":"v1.0.0","assets":[
          {"name":"fusionpc-1.0.0-windows-x64.zip","browser_download_url":"https://e.org/x.zip","size":1,
           "digest":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"},
          {"name":"fusionpc-1.0.0-windows-arm64.zip","browser_download_url":"https://e.org/a.zip","size":1,
           "digest":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
          {"name":"FusionPC-1.0.0-x64.msi","browser_download_url":"https://e.org/x.msi","size":1,
           "digest":"sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"}]}"#;
        let release = parse_release(feed, "x64").expect("parses");
        let name = |kind| release.asset_for(kind).map(|a| a.name.as_str());
        assert_eq!(name(InstallKind::Installed), Some("FusionPC-1.0.0-x64.msi"));
        assert_eq!(
            name(InstallKind::Portable),
            Some("fusionpc-1.0.0-windows-x64.zip")
        );
        assert_eq!(name(InstallKind::OneLineStart), name(InstallKind::Portable));
    }

    #[test]
    fn older_copies_are_the_other_version_folders_and_only_those_can_be_removed() {
        let dir = TempDir::new();
        let root = dir.path().join("Portable");
        for version in ["0.10.0", "0.9.0", "0.11.0", "0.12.0.partial"] {
            std::fs::create_dir_all(root.join(version)).expect("folder");
        }
        std::fs::write(root.join("stray.txt"), "x").expect("file");
        let running = root.join("0.11.0").join("fusionpc.exe");
        let found = old_copies(dir.path(), &running);
        let versions: Vec<&str> = found.iter().map(|c| c.version.as_str()).collect();
        assert_eq!(
            versions,
            ["0.9.0", "0.10.0"],
            "numbered order, not the running one"
        );
        for refused in [
            root.join("0.11.0"),
            root.join("stray.txt"),
            dir.path().to_path_buf(),
            root.join("0.9.0").join(".."),
        ] {
            assert!(remove_old_copy(dir.path(), &running, &refused).is_err());
        }
        assert!(root.join("0.11.0").is_dir() && root.join("0.9.0").is_dir());
        assert!(old_copies(&dir.path().join("none"), &running).is_empty());
    }

    #[test]
    fn only_the_running_copy_and_the_previous_one_are_kept() {
        let dir = TempDir::new();
        let root = dir.path().join("Portable");
        for version in ["0.8.0", "0.9.0", "0.10.0", "0.11.0"] {
            std::fs::create_dir_all(root.join(version)).expect("folder");
        }
        let running = root.join("0.11.0").join("fusionpc.exe");
        let left = trim_old_copies(dir.path(), &running);
        assert_eq!(
            left.iter().map(|c| c.version.as_str()).collect::<Vec<_>>(),
            ["0.10.0"]
        );
        assert!(root.join("0.11.0").is_dir() && root.join("0.10.0").is_dir());
        assert!(!root.join("0.8.0").exists() && !root.join("0.9.0").exists());
        // A copy run from somewhere else trims nothing.
        for version in ["0.1.0", "0.2.0"] {
            std::fs::create_dir_all(root.join(version)).expect("folder");
        }
        let elsewhere = dir.path().join("Tools").join("fusionpc.exe");
        assert_eq!(trim_old_copies(dir.path(), &elsewhere).len(), 4);
    }

    #[test]
    fn the_folder_a_copy_runs_from_says_how_it_was_installed() {
        let env =
            |name: &str| (name == "LOCALAPPDATA").then(|| r"C:\Users\a\AppData\Local".to_string());
        let kind = |exe: &str| install_kind(Path::new(exe), &env);
        assert_eq!(
            kind(r"C:\Users\a\AppData\Local\Programs\FusionPC\fusionpc.exe"),
            InstallKind::Installed
        );
        assert_eq!(
            kind(r"c:\users\a\appdata\local\fusionpc\portable\99.0.0\fusionpc.exe"),
            InstallKind::OneLineStart
        );
        assert_eq!(
            kind(r"D:\Tools\FusionPC\fusionpc.exe"),
            InstallKind::Portable
        );
        assert_eq!(
            kind(r"C:\Users\a\AppData\Local\Programs\FusionPCX\x.exe"),
            InstallKind::Portable,
            "a folder that only starts with the name"
        );
        assert_eq!(
            install_kind(Path::new(r"C:\x.exe"), &|_| None),
            InstallKind::Portable
        );
    }

    #[test]
    fn the_feed_gives_the_version_and_this_pcs_checked_installer() {
        let release = parse_release(FEED_JSON, "x64").expect("parses");
        assert_eq!(release.version, "99.0.0");
        let asset = release.asset.expect("an installer");
        assert_eq!(
            asset.name, "FusionPC-99.0.0-x64.msi",
            "MSI first, with a digest, over HTTPS"
        );
        assert_eq!(asset.sha256, "c".repeat(64));
        let arm = parse_release(FEED_JSON, "arm64")
            .expect("parses")
            .asset
            .expect("arm");
        assert_eq!(arm.name, "FusionPC-99.0.0-arm64.msi");
        assert!(parse_release("{}", "x64").is_err());
        assert!(
            parse_release(r#"{"tag_name":"1.0","assets":[]}"#, "x64")
                .expect("ok")
                .asset
                .is_none()
        );
    }

    #[test]
    fn versions_compare_number_by_number() {
        assert!(newer("0.9.0", "0.10.0"));
        assert!(newer("0.1.0", "0.1.1"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("1.0.0", "0.99"));
        assert!(newer("1.0", "1.0.1"));
        assert!(!newer("1.0.0", "1.0.0-beta"));
    }

    #[test]
    fn the_feed_is_fusionpcs_own_repository_over_https() {
        assert_eq!(
            FEED,
            "https://api.github.com/repos/fusionpc/fusionpc/releases/latest"
        );
        assert!(
            !FEED.contains('<') && !FEED.contains("owner"),
            "no placeholder"
        );
        // The report link and the launcher name the same repository.
        assert!(
            crate::report::REPO.contains("fusionpc/fusionpc"),
            "{}",
            crate::report::REPO
        );
    }

    #[test]
    fn without_a_feed_the_updater_says_it_is_not_set_up() {
        let dir = TempDir::new();
        // The built-in feed is always asked; installing waits for the publisher.
        let built_in = source(&|_| None).expect("the built-in feed");
        assert_eq!(built_in.can_install(), !PUBLISHER.is_empty());
        let status = check(None, dir.path(), 100, &|_| panic!("never asked"));
        assert_eq!(status.state, State::NotSetUp);
        assert_eq!(load(dir.path()).last_checked, 100);
        let env =
            |n: &str| (n == "FUSIONPC_UPDATE_FEED").then(|| "https://example.org/feed".to_string());
        assert_eq!(source(&env).expect("set").feed, "https://example.org/feed");
    }

    #[test]
    fn a_release_saved_as_newer_is_not_offered_once_fusionpc_runs_that_version() {
        let release = Release {
            version: "0.1.1".into(),
            page: "https://example.org/release".into(),
            prerelease: false,
            asset: None,
            zip: None,
        };
        for state in [
            State::ReadyToDownload,
            State::ReadyToInstall,
            State::ErrorDownloading("failed".into()),
        ] {
            let saved = Status {
                state,
                last_checked: 50,
                release: Some(release.clone()),
                installer: Some(PathBuf::from("old.msi")),
            };
            let older = saved.clone().settled("0.1.0");
            assert_eq!(older, saved, "still newer than 0.1.0");
            for current in ["0.1.1", "0.2.0"] {
                let now = saved.clone().settled(current);
                assert_eq!(now.state, State::UpToDate, "{current}");
                assert!(now.available().is_none() && now.installer.is_none());
                assert_eq!(now.last_checked, 50, "the daily check still waits its day");
            }
        }
        // Read back from the file by the version running now.
        let dir = TempDir::new();
        let here = Status {
            state: State::ReadyToDownload,
            last_checked: 50,
            release: Some(Release {
                version: env!("CARGO_PKG_VERSION").into(),
                ..release
            }),
            installer: None,
        };
        save(dir.path(), &here).expect("saved");
        assert!(load(dir.path()).available().is_none());
    }

    #[test]
    fn a_newer_release_is_offered_and_a_failed_ask_keeps_what_was_known() {
        let dir = TempDir::new();
        let feed = Source {
            feed: "https://example.org/feed".into(),
            publisher: String::new(),
        };
        let status = check(Some(&feed), dir.path(), 10, &|_| {
            Ok(FEED_JSON.as_bytes().to_vec())
        });
        assert_eq!(status.state, State::ReadyToDownload);
        assert_eq!(
            status.available().map(|r| r.version.as_str()),
            Some("99.0.0")
        );
        assert!(!status.due(10 + 3600) && status.due(10 + CHECK_EVERY_SECONDS));

        let offline = check(Some(&feed), dir.path(), 20, &|_| {
            Err(io::Error::other("no network"))
        });
        assert!(matches!(offline.state, State::NetworkError(_)));
        assert_eq!(offline.release.map(|r| r.version), Some("99.0.0".into()));

        let same = check(Some(&feed), dir.path(), 30, &|_| {
            Ok(br#"{"tag_name":"0.0.1","assets":[]}"#.to_vec())
        });
        assert_eq!(same.state, State::UpToDate);
    }

    #[test]
    fn a_download_must_match_and_be_signed_and_names_are_plain() {
        let dir = TempDir::new();
        let file = dir.path().join("x.msi");
        std::fs::write(&file, b"abc").expect("write");
        let asset = Asset {
            name: "x.msi".into(),
            url: "https://example.org/x.msi".into(),
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        let unsigned = verify(&file, &asset, "").expect_err("unsigned");
        assert!(unsigned.contains("not signed"), "{unsigned}");
        let wrong = Asset {
            sha256: "0".repeat(64),
            ..asset
        };
        assert!(
            verify(&file, &wrong, "")
                .expect_err("differs")
                .contains("SHA-256")
        );
        assert_eq!(
            safe_name("FusionPC-0.3.0-x64.msi"),
            Some("FusionPC-0.3.0-x64.msi")
        );
        for bad in ["..\\x.msi", "a/b.msi", "", ".hidden", "a b.msi"] {
            assert_eq!(safe_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn without_a_publisher_nothing_is_downloaded_or_started() {
        let dir = TempDir::new();
        let tells = Source {
            feed: "https://example.org/feed".into(),
            publisher: String::new(),
        };
        let status = download(&tells, dir.path(), InstallKind::Installed, &mut |_, _| {});
        assert_eq!(status.state, State::ErrorDownloading(NOT_SIGNED.into()));
        assert!(!dir.path().join("Updates").exists(), "nothing downloaded");
        assert_eq!(
            install(&tells, dir.path(), InstallKind::Installed),
            Err(NOT_SIGNED.to_string())
        );
    }
}
