//! A problem report the person can send: a prefilled GitHub issue opened in their browser, or the
//! same text saved as a file. FusionPC sends nothing itself: the browser (with the person's own
//! account) does, after the person has read every word. Only the version, how FusionPC was
//! installed, the Windows build, the account's rights, the page the person was on and what they
//! typed go in; the recent audit lines only when the person selects them.

use std::io;
use std::path::{Path, PathBuf};

use crate::audit::Entry;
use crate::selfupdate::InstallKind;

/// The repository the issue is opened in.
pub const REPO: &str = "fusionpc/fusionpc";

/// The longest address handed to the browser; longer ones are cut (GitHub refuses very long ones).
const MOST_URL: usize = 6500;

/// How many of the latest audit lines go in when asked for.
pub const AUDIT_LINES: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub version: String,
    /// Like `Windows 11 Pro 25H2 (build 26200.1234), x64`.
    pub windows: String,
    pub administrator: bool,
    pub installed: InstallKind,
    /// The page the person was on, as the app names it.
    pub page: String,
    /// What the person typed.
    pub what: String,
    /// The recent audit lines, when the person selected them.
    pub audit: Option<String>,
}

fn installed_as(kind: InstallKind) -> &'static str {
    match kind {
        InstallKind::Installed => "the installer (MSI)",
        InstallKind::OneLineStart => "the one-line command",
        InstallKind::Portable => "a portable zip",
    }
}

fn account(report: &Report) -> &'static str {
    if report.administrator {
        "Administrator"
    } else {
        "Standard user"
    }
}

/// What the person typed, with the page and how FusionPC was installed under it.
fn what_text(report: &Report) -> String {
    format!(
        "{}\n\nPage: {}\nInstalled with: {}",
        report.what.trim(),
        report.page,
        installed_as(report.installed)
    )
}

/// The last `most` lines of the audit log that changed something, newest last, one per line:
/// when, what, to what, how it went.
pub fn audit_excerpt(entries: &[Entry], most: usize) -> String {
    let changes: Vec<&Entry> = entries.iter().filter(|e| !e.reads_only).collect();
    let from = changes.len().saturating_sub(most);
    changes[from..]
        .iter()
        .map(|e| {
            format!(
                "{} {} {} - {}",
                crate::dates::Date::local_seconds(e.time),
                e.action,
                e.target,
                if e.ok {
                    "ok".to_string()
                } else {
                    format!(
                        "failed: {}",
                        e.error.as_deref().unwrap_or("no reason given")
                    )
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every word of the report, as the person reads it before it goes anywhere.
pub fn full_text(report: &Report) -> String {
    let mut text = format!(
        "FusionPC version: {}\nWindows: {}\nAccount: {}\n\n{}",
        report.version,
        report.windows,
        account(report),
        what_text(report)
    );
    if let Some(audit) = &report.audit {
        text.push_str("\n\nRecent changes FusionPC made:\n");
        text.push_str(audit);
    }
    text
}

/// Percent-encodes `text` for an address.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The address that opens the "Something went wrong" form with the fields filled in, and whether
/// something had to be cut to keep it short (the audit lines first, then the person's text).
pub fn issue_url(report: &Report) -> (String, bool) {
    let build = |what: &str, audit: &str| {
        let mut url = format!(
            "https://github.com/{REPO}/issues/new?template=bug_report.yml&title={}&version={}&windows={}&account={}&what={}",
            encode("Problem: "),
            encode(&report.version),
            encode(&report.windows),
            encode(account(report)),
            encode(what)
        );
        if !audit.is_empty() {
            url.push_str("&output=");
            url.push_str(&encode(audit));
        }
        url
    };
    let what = what_text(report);
    let audit = report.audit.clone().unwrap_or_default();
    let url = build(&what, &audit);
    if url.len() <= MOST_URL {
        return (url, false);
    }
    // Cut the audit lines to nothing first, then the person's text, keeping whole characters.
    let without_audit = build(&what, "");
    if without_audit.len() <= MOST_URL {
        return (without_audit, true);
    }
    let mut kept = what.clone();
    while build(&kept, "").len() > MOST_URL && !kept.is_empty() {
        let cut = kept
            .char_indices()
            .rev()
            .nth(40)
            .map_or(0, |(index, _)| index);
        kept.truncate(cut);
    }
    (build(&kept, ""), true)
}

/// Saves the report as a text file in `folder\reports` and returns its path.
pub fn save(report: &Report, folder: &Path, now: u64) -> io::Result<PathBuf> {
    let reports = folder.join("reports");
    std::fs::create_dir_all(&reports)?;
    let path = reports.join(format!("report-{now}.txt"));
    std::fs::write(&path, full_text(report))?;
    Ok(path)
}

/// The report as it stands: the facts FusionPC knows, what was typed, the page the person was
/// on (`about` when unknown), and the recent changes when `with_audit`.
pub fn build(what: &str, with_audit: bool, page: &str, system: &str) -> Report {
    let audit = with_audit.then(|| {
        crate::about::audit_folder()
            .map(|dir| audit_excerpt(&crate::audit::read(&dir), AUDIT_LINES))
            .unwrap_or_default()
    });
    Report {
        version: env!("CARGO_PKG_VERSION").to_string(),
        // The summary may already end with the architecture ("…, x64"); it is said once.
        windows: if system.ends_with(crate::selfupdate::arch()) {
            system.to_string()
        } else {
            format!("{system}, {}", crate::selfupdate::arch())
        },
        administrator: fusionpc_win::is_elevated() == Some(true),
        installed: crate::selfupdate::current_install_kind(),
        page: if page.is_empty() {
            "about".into()
        } else {
            page.to_string()
        },
        what: what.to_string(),
        audit,
    }
}

/// Opens the prefilled GitHub issue in the browser. Returns what to tell the person, if anything:
/// that the report was cut to fit the address, or why the browser did not open.
pub fn open_in_browser(report: &Report) -> Option<String> {
    let (url, cut) = issue_url(report);
    match fusionpc_win::shell_open(&url, "") {
        Ok(()) if cut => Some(
            "The report was too long for the address, so the recent changes or the end of your text were left out. Save it as a file to keep all of it."
                .into(),
        ),
        Ok(()) => None,
        Err(why) => Some(format!("The browser could not be opened: {why}")),
    }
}

/// Saves the report in FusionPC's data folder, shows the folder, and says where it went.
pub fn save_in_data(report: &Report) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    match crate::about::data_folder() {
        Some(folder) => match save(report, &folder, now) {
            Ok(path) => {
                let _ = fusionpc_win::shell_open(
                    &path.parent().unwrap_or(&folder).to_string_lossy(),
                    "",
                );
                format!(
                    "Saved as {}. Attach it to an issue or an email.",
                    path.display()
                )
            }
            Err(why) => format!("The report could not be saved: {why}"),
        },
        None => "Windows did not say where to save it.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn report() -> Report {
        Report {
            version: "0.1.0".into(),
            windows: "Windows 11 Pro 25H2 (build 26200.1), x64".into(),
            administrator: false,
            installed: InstallKind::OneLineStart,
            page: "cleanup".into(),
            what: "The scan stopped at 40% & showed \"é\"".into(),
            audit: None,
        }
    }

    #[test]
    fn the_address_fills_the_form_and_encodes_everything_unsafe() {
        let (url, cut) = issue_url(&report());
        assert!(!cut);
        assert!(url.starts_with(
            "https://github.com/fusionpc/fusionpc/issues/new?template=bug_report.yml&"
        ));
        assert!(url.contains("&version=0.1.0&"));
        assert!(url.contains("&account=Standard%20user&"));
        assert!(url.contains("%26%20showed%20%22%C3%A9%22"), "{url}");
        assert!(!url.contains(' ') && !url.contains('"') && !url.contains("\n"));
        assert!(!url.contains("&output="), "no audit lines unless selected");
    }

    #[test]
    fn what_is_sent_is_exactly_what_is_shown() {
        let mut r = report();
        let shown = full_text(&r);
        assert!(shown.contains("Page: cleanup"));
        assert!(shown.contains("Installed with: the one-line command"));
        assert!(!shown.contains("Recent changes"));
        r.audit = Some("2026-11-05 set value HKCU\\x - ok".into());
        assert!(full_text(&r).contains("Recent changes FusionPC made:\n2026-11-05 set value"));
        assert!(issue_url(&r).0.contains("&output=2026-11-05"));
    }

    #[test]
    fn a_long_report_is_cut_to_a_short_address_and_says_so() {
        let mut r = report();
        r.audit = Some("line\n".repeat(2000));
        let (url, cut) = issue_url(&r);
        assert!(cut && url.len() <= MOST_URL && !url.contains("&output="));
        r.what = "é".repeat(5000);
        let (url, cut) = issue_url(&r);
        assert!(cut && url.len() <= MOST_URL, "{}", url.len());
        assert!(url.contains("&version=0.1.0&"), "the facts stay");
    }

    #[test]
    fn a_report_is_saved_as_a_file_in_reports() {
        let dir = TempDir::new();
        let path = save(&report(), dir.path(), 1_790_000_000).expect("saves");
        assert_eq!(
            path,
            dir.path().join("reports").join("report-1790000000.txt")
        );
        assert_eq!(
            std::fs::read_to_string(path).expect("reads"),
            full_text(&report())
        );
    }
}
