//! FusionPC's own updates as the About page shows them (`crate::selfupdate` does the work): the
//! state in a sentence, checking the release feed at most once a day, downloading and checking
//! the installer when asked, installing it, and the older unpacked copies an update left behind.

use crate::selfupdate::{self, State, Status};

#[derive(Clone, Debug, Default)]
pub struct UpdateState {
    pub status: Status,
    /// What is running now: "Checking for updates…", "Downloading…".
    pub busy: Option<&'static str>,
    pub note: Option<String>,
    /// Older unpacked copies of FusionPC that an update left behind.
    pub old: Vec<selfupdate::OldCopy>,
    /// The question about removing them is open.
    pub asking_old: bool,
}

pub fn read_old() -> Vec<selfupdate::OldCopy> {
    match (
        selfupdate::folder(&crate::scan::system_env),
        std::env::current_exe(),
    ) {
        (Some(folder), Ok(running)) => selfupdate::old_copies(&folder, &running),
        _ => Vec::new(),
    }
}

/// Keeps this copy and the previous one and moves older ones to the Recycle Bin, then reads what
/// is left. Runs in the background: moving a copy takes a moment.
pub fn trim_old() -> Vec<selfupdate::OldCopy> {
    match (
        selfupdate::folder(&crate::scan::system_env),
        std::env::current_exe(),
    ) {
        (Some(folder), Ok(running)) => selfupdate::trim_old_copies(&folder, &running),
        _ => Vec::new(),
    }
}

/// Moves the older copies to the Recycle Bin. Returns what could not be moved.
pub fn remove_old(copies: &[selfupdate::OldCopy]) -> Option<String> {
    let (Some(folder), Ok(running)) = (
        selfupdate::folder(&crate::scan::system_env),
        std::env::current_exe(),
    ) else {
        return Some("local app data is unknown".into());
    };
    let failed: Vec<String> = copies
        .iter()
        .filter_map(|c| {
            selfupdate::remove_old_copy(&folder, &running, &c.path)
                .err()
                .map(|why| format!("{}: {why}", c.version))
        })
        .collect();
    (!failed.is_empty()).then(|| format!("Not moved: {}", failed.join("; ")))
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// What the updater remembered from earlier runs.
pub fn load() -> UpdateState {
    UpdateState {
        status: selfupdate::folder(&crate::scan::system_env)
            .map(|f| selfupdate::load(&f))
            .unwrap_or_default(),
        old: read_old(),
        ..UpdateState::default()
    }
}

/// Whether the app should ask the feed on its own now: the person allowed daily checks
/// ([`checks_allowed`]), a feed is set up and the last ask was more than a day ago.
pub fn due(state: &UpdateState) -> bool {
    due_with(state, checks_allowed(), now())
}

fn due_with(state: &UpdateState, allowed: Option<bool>, now: i64) -> bool {
    allowed == Some(true)
        && selfupdate::source(&crate::scan::system_env).is_some()
        && state.status.due(now)
}

/// Whether the person switched the daily check on in About: `None` (never switched) counts as off.
/// Check for updates, and opening the Updates tab, ask once whatever this says.
pub fn checks_allowed() -> Option<bool> {
    checks_allowed_in(crate::appsettings::default_path().as_deref())
}

fn checks_allowed_in(settings: Option<&std::path::Path>) -> Option<bool> {
    crate::appsettings::load(settings?).update_checks
}

/// Remembers the person's answer about the daily check, in the settings both apps share.
pub fn set_checks_allowed(on: bool) -> std::io::Result<()> {
    set_checks_allowed_in(crate::appsettings::default_path().as_deref(), on)
}

/// Saves the answer in `settings`, keeping the file's other settings.
fn set_checks_allowed_in(settings: Option<&std::path::Path>, on: bool) -> std::io::Result<()> {
    let path =
        settings.ok_or_else(|| std::io::Error::other("Windows did not say where app data goes"))?;
    let mut saved = crate::appsettings::load(path);
    saved.update_checks = Some(on);
    crate::appsettings::save(path, &saved)
}

/// Asks the feed. A second or so; reads only.
pub fn check() -> Status {
    let source = selfupdate::source(&crate::scan::system_env);
    match selfupdate::folder(&crate::scan::system_env) {
        Some(folder) => selfupdate::check(source.as_ref(), &folder, now(), &selfupdate::fetch_feed),
        None => Status {
            state: State::NetworkError("Windows did not say where local app data goes".into()),
            ..Status::default()
        },
    }
}

/// Downloads and checks the installer. As long as the download takes.
pub fn download() -> Status {
    match (
        selfupdate::source(&crate::scan::system_env),
        selfupdate::folder(&crate::scan::system_env),
    ) {
        (Some(source), Some(folder)) => selfupdate::download(
            &source,
            &folder,
            selfupdate::current_install_kind(),
            &mut |_, _| {},
        ),
        _ => Status {
            state: State::NotSetUp,
            ..Status::default()
        },
    }
}

/// Checks the installer again and starts it.
pub fn install() -> Result<(), String> {
    let source =
        selfupdate::source(&crate::scan::system_env).ok_or("updates are not set up yet")?;
    let folder = selfupdate::folder(&crate::scan::system_env).ok_or("local app data is unknown")?;
    selfupdate::install(&source, &folder, selfupdate::current_install_kind())
}

/// Whether FusionPC may download and install an update itself: only once it knows whose signature
/// the installer must carry. Otherwise it only tells and links to the release page.
pub fn installs() -> bool {
    selfupdate::source(&crate::scan::system_env).is_some_and(|s| s.can_install())
}

/// The state in a sentence; `installs` as [`installs`] says.
pub fn line(status: &Status, installs: bool) -> String {
    let version = status
        .release
        .as_ref()
        .map_or(String::new(), |r| r.version.clone());
    match &status.state {
        State::NotSetUp => "Updates are not set up: FusionPC has no release page to ask.".into(),
        State::UpToDate => format!("FusionPC {} is up to date.", env!("CARGO_PKG_VERSION")),
        State::ReadyToDownload if !installs => {
            format!("FusionPC {version} is available on its release page.")
        }
        State::ReadyToDownload => format!("FusionPC {version} is available."),
        State::ReadyToInstall => {
            format!("FusionPC {version} is downloaded and checked, ready to install.")
        }
        State::NetworkError(why) => format!("FusionPC could not check for updates: {why}"),
        State::ErrorDownloading(why) => format!("The download did not pass its checks: {why}"),
    }
}

/// The quiet note for the rest of the app when a newer version is waiting.
pub fn notice(state: &UpdateState) -> Option<String> {
    state
        .status
        .available()
        .map(|r| format!("FusionPC {} is available (About).", r.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_asked_on_its_own_until_the_person_allowed_it() {
        let state = UpdateState::default(); // never checked: due as far as time goes
        let later = 10 * 24 * 60 * 60;
        // The built-in feed is set up in every build, so only the answer decides.
        assert!(selfupdate::source(&crate::scan::system_env).is_some());
        assert!(!due_with(&state, None, later), "not answered yet");
        assert!(!due_with(&state, Some(false), later), "said no");
        assert!(due_with(&state, Some(true), later));
    }

    #[test]
    fn each_state_reads_plainly_and_only_a_waiting_version_raises_a_notice() {
        let mut state = UpdateState::default();
        assert!(line(&state.status, true).contains("not set up"));
        assert_eq!(notice(&state), None);
        state.status.state = State::ReadyToDownload;
        state.status.release = Some(selfupdate::Release {
            version: "9.9.9".into(),
            page: "https://example.org".into(),
            prerelease: false,
            asset: None,
            zip: None,
        });
        assert_eq!(line(&state.status, true), "FusionPC 9.9.9 is available.");
        assert_eq!(
            line(&state.status, false),
            "FusionPC 9.9.9 is available on its release page."
        );
        assert_eq!(
            notice(&state).as_deref(),
            Some("FusionPC 9.9.9 is available (About).")
        );
        state.status.state = State::UpToDate;
        assert_eq!(notice(&state), None);
    }

    #[test]
    fn the_daily_check_answer_is_kept_with_the_other_settings() {
        let dir = crate::testutil::TempDir::new();
        let file = dir.path().join("settings.json");
        assert_eq!(checks_allowed_in(Some(&file)), None, "not answered yet");
        let before = crate::appsettings::Settings {
            page: Some("cleanup".to_string()),
            ..Default::default()
        };
        crate::appsettings::save(&file, &before).expect("save");
        set_checks_allowed_in(Some(&file), true).expect("saved");
        assert_eq!(checks_allowed_in(Some(&file)), Some(true));
        assert_eq!(
            crate::appsettings::load(&file).page.as_deref(),
            Some("cleanup"),
            "the other settings stay"
        );
        set_checks_allowed_in(Some(&file), false).expect("saved");
        assert_eq!(checks_allowed_in(Some(&file)), Some(false));
        // Without a place for settings, there is no answer and nothing can be saved.
        assert_eq!(checks_allowed_in(None), None);
        assert!(set_checks_allowed_in(None, true).is_err());
        // A folder where the file should be: saving fails with an error, not a crash.
        let blocked = dir.path().join("blocked");
        std::fs::create_dir_all(blocked.join("settings.json")).expect("mkdir");
        assert!(set_checks_allowed_in(Some(&blocked.join("settings.json")), true).is_err());
    }
}
