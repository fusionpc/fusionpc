//! The updates Windows Update has found and not installed yet, from the Windows Update Agent
//! (`IUpdateSession`, the API the Settings page uses). The search is offline: it reads what
//! Windows' own last scan found, so nothing is downloaded, installed or even looked up online.

use std::io;

use serde::Serialize;

/// One update waiting to be installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PendingUpdate {
    pub title: String,
    /// It fixes security problems: Microsoft rated its severity, or it is in the Security
    /// Updates category.
    pub security: bool,
    /// Defender's virus definitions, which install themselves several times a day.
    pub definitions: bool,
}

/// The software updates Windows has found and not installed: not hidden, not optional (those
/// only show under Optional updates) and not drivers. Defender's definitions are marked, since
/// they install themselves several times a day. Offline, so it takes a moment and changes nothing; empty until Windows has
/// scanned at least once.
pub fn pending() -> io::Result<Vec<PendingUpdate>> {
    // The agent's objects want a thread of their own in a multithreaded apartment.
    std::thread::spawn(imp::pending)
        .join()
        .map_err(|_| io::Error::other("Windows Update's agent crashed"))?
}

#[cfg(windows)]
mod imp {
    use super::PendingUpdate;
    use std::io;
    use windows::Win32::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IUpdate, IUpdateSession, UpdateSession,
    };
    use windows::core::BSTR;

    // COINIT_MULTITHREADED and CLSCTX_INPROC_SERVER (their headers are not among the features
    // this crate takes).
    const MULTITHREADED: u32 = 0;
    const IN_PROCESS: u32 = 1;
    /// VARIANT_FALSE.
    const NO: i16 = 0;
    /// The Security Updates category, the same in every language.
    const SECURITY_CATEGORY: &str = "0fa1201d-4330-4fa8-8ae9-b877473b6441";
    /// The Definition Updates category (Defender's security intelligence).
    const DEFINITIONS_CATEGORY: &str = "e0789628-ce08-4437-be74-2495b842f43b";

    pub fn pending() -> io::Result<Vec<PendingUpdate>> {
        // SAFETY: this thread is new and enters the apartment here; it leaves it below.
        let entered = unsafe { CoInitializeEx(None, MULTITHREADED) }.is_ok();
        let result = search();
        if entered {
            // SAFETY: matches the successful CoInitializeEx above; every COM object of this
            // thread has been released by now (`search` has returned).
            unsafe { CoUninitialize() };
        }
        result
    }

    fn search() -> io::Result<Vec<PendingUpdate>> {
        // SAFETY: UpdateSession is the CLSID of IUpdateSession's class; no outer object.
        let session: IUpdateSession = unsafe { CoCreateInstance(&UpdateSession, None, IN_PROCESS) }
            .map_err(io::Error::other)?;
        // SAFETY: a valid BSTR; the name only shows in Windows Update's own log.
        let _ = unsafe { session.SetClientApplicationID(&BSTR::from("FusionPC")) };
        // SAFETY: the session is alive.
        let searcher = unsafe { session.CreateUpdateSearcher() }.map_err(io::Error::other)?;
        // SAFETY: offline: the search reads Windows' last scan and never goes online.
        unsafe { searcher.SetOnline(NO) }
            .ok()
            .map_err(io::Error::other)?;
        // Software only: the offline list keeps driver updates as not installed after Windows has
        // installed or dropped them (a scan can find no updates while the list still has a
        // driver), and Windows installs drivers by itself anyway.
        // SAFETY: a valid criteria string, as Windows Update's documentation writes it.
        let found = unsafe {
            searcher.Search(&BSTR::from(
                "IsInstalled=0 and IsHidden=0 and BrowseOnly=0 and Type='Software'",
            ))
        }
        .map_err(io::Error::other)?;
        // SAFETY: the result is alive.
        let updates = unsafe { found.Updates() }.map_err(io::Error::other)?;
        // SAFETY: the collection is alive.
        let count = unsafe { updates.Count() }.map_err(io::Error::other)?;
        let mut list = Vec::new();
        for index in 0..count {
            // SAFETY: `index` is below the collection's count.
            let Ok(update) = (unsafe { updates.Item(index) }) else {
                continue;
            };
            let categories = categories(&update);
            // SAFETY: the update is alive.
            let rated = unsafe { update.MsrcSeverity() }.is_ok_and(|s| !s.is_empty());
            list.push(PendingUpdate {
                // SAFETY: the update is alive.
                title: unsafe { update.Title() }
                    .map(|t| t.display().to_string())
                    .unwrap_or_default(),
                security: rated || categories.iter().any(|id| id == SECURITY_CATEGORY),
                definitions: categories.iter().any(|id| id == DEFINITIONS_CATEGORY),
            });
        }
        Ok(list)
    }

    /// The ids of the update's categories, in lower case.
    fn categories(update: &IUpdate) -> Vec<String> {
        // SAFETY: the update is alive.
        let Ok(categories) = (unsafe { update.Categories() }) else {
            return Vec::new();
        };
        // SAFETY: the collection is alive.
        let count = unsafe { categories.Count() }.unwrap_or(0);
        (0..count)
            .filter_map(|index| {
                // SAFETY: `index` is below the collection's count; the category is alive.
                unsafe { categories.Item(index) }
                    .and_then(|category| unsafe { category.CategoryID() })
                    .ok()
                    .map(|id| id.display().to_string().to_ascii_lowercase())
            })
            .collect()
    }
}

#[cfg(not(windows))]
mod imp {
    use super::PendingUpdate;
    use std::io;

    pub fn pending() -> io::Result<Vec<PendingUpdate>> {
        Err(io::Error::other("Windows Update exists only on Windows"))
    }
}

#[cfg(test)]
mod tests {
    /// Asks this PC's Windows Update agent (offline, read-only); run with `--ignored --nocapture`.
    #[test]
    #[ignore = "asks the real Windows Update agent"]
    fn the_real_agent_answers() {
        let started = std::time::Instant::now();
        let found = super::pending();
        println!("{found:?} in {:?}", started.elapsed());
        assert!(found.is_ok());
    }
}
