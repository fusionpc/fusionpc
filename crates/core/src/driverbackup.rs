//! Driver backup and restore, done the way `pnputil` does it but through Windows' APIs (FusionPC's
//! own `drivers` action; no `pnputil` is started).
//!
//! Backup copies every third-party driver package that is installed (`oem*.inf`, each with its
//! whole driver store folder) into a folder you choose. Restore installs the packages found in
//! such a folder (`DiInstallDriverW`). Both need administrator rights.
//! The folder must be a plain local path; Windows, Program Files and drive roots are refused.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::commands::resolve_system_program;
use crate::paths::components_for_compare;
use crate::process::CommandRunner;

/// Whether `folder` may be used: an absolute local path with a plain name, not a drive root, not
/// inside Windows or Program Files, and with no characters a command line could misread.
pub fn valid_folder(folder: &str, env: &dyn Fn(&str) -> Option<String>) -> bool {
    let bytes = folder.as_bytes();
    if folder.len() < 4
        || folder.len() > 240
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || bytes[2] != b'\\'
    {
        return false;
    }
    if folder
        .chars()
        .any(|c| matches!(c, '"' | '<' | '>' | '|' | '*' | '?' | '/' | '%') || c.is_control())
    {
        return false;
    }
    if folder[3..]
        .split('\\')
        .any(|p| p.is_empty() || p == ".." || p == "." || p.ends_with(' ') || p.ends_with('.'))
    {
        return false;
    }
    // Not a drive root, and not inside Windows or Program Files.
    let wanted = components_for_compare(folder);
    if wanted.len() < 2 {
        return false;
    }
    for variable in ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(protected) = env(variable) {
            let protected = components_for_compare(&protected);
            if !protected.is_empty() && wanted.starts_with(&protected) {
                return false;
            }
        }
    }
    true
}

/// The action arguments that export every third-party driver into `folder`.
pub fn backup_args(folder: &str) -> Vec<String> {
    vec!["drivers".into(), "backup".into(), folder.into()]
}

/// The action arguments that install the driver packages found under `folder`.
pub fn restore_args(folder: &str) -> Vec<String> {
    vec![
        "drivers".into(),
        "restore".into(),
        folder.trim_end_matches('\\').into(),
    ]
}

/// Whether `args` is exactly a backup or restore for a valid folder (used by the allowlist, which
/// has no environment, so the Windows-folder rule is enforced again in [`backup`] and [`restore`]).
pub fn arguments_allowed(args: &[&str]) -> bool {
    let plain = |folder: &str| valid_folder(folder, &|_: &str| None);
    match args {
        ["drivers", "backup" | "restore", folder] => plain(folder),
        _ => false,
    }
}

fn pnputil(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    args: &[String],
) -> io::Result<String> {
    let program = resolve_system_program(crate::builtin::PROGRAM, env)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let output = runner.run(&program, args, Duration::from_secs(900))?;
    if output.success() {
        Ok(output.stdout)
    } else {
        let words = output
            .stdout
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .map_or_else(|| output.last_line(), |l| l.trim().to_string());
        Err(io::Error::other(format!("Windows said: {words}")))
    }
}

/// How many driver packages a pnputil report says it handled: its own total ("Exported driver
/// packages: 10", "Added driver packages: 3") when it gives one, otherwise one per package line.
pub fn count_packages(report: &str) -> usize {
    let total = report.lines().find_map(|l| {
        let l = l.trim().to_lowercase();
        let rest = l
            .strip_prefix("exported driver packages:")
            .or_else(|| l.strip_prefix("added driver packages:"))?;
        rest.trim().parse().ok()
    });
    total.unwrap_or_else(|| {
        report
            .lines()
            .filter(|l| {
                let l = l.trim_start().to_lowercase();
                l.starts_with("published name")
                    || l.starts_with("driver package added")
                    || l.starts_with("driver package exported successfully")
            })
            .count()
    })
}

/// Copies the installed third-party drivers into `folder` (created if missing). Returns how many
/// packages Windows reported.
pub fn backup(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    folder: &Path,
) -> io::Result<usize> {
    let text = folder.to_string_lossy().into_owned();
    if !valid_folder(&text, env) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "choose a plain folder on a drive (not Windows, Program Files or a drive root)",
        ));
    }
    std::fs::create_dir_all(folder)?;
    pnputil(runner, env, &backup_args(&text)).map(|report| count_packages(&report))
}

/// Installs the driver packages found in `folder`.
pub fn restore(
    runner: &dyn CommandRunner,
    env: &dyn Fn(&str) -> Option<String>,
    folder: &Path,
) -> io::Result<usize> {
    let text = folder.to_string_lossy().into_owned();
    if !valid_folder(&text, env) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "choose the plain folder the drivers were backed up to",
        ));
    }
    pnputil(runner, env, &restore_args(&text)).map(|report| count_packages(&report))
}

/// Copies `from` (a driver store folder) into `to`, every file and subfolder.
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// The `.inf` files under `folder`, at any depth.
fn infs_under(folder: &Path, into: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            infs_under(&path, into)?;
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("inf"))
        {
            into.push(path);
        }
    }
    Ok(())
}

/// Does the `drivers backup|restore <folder>` action (already allowed): the report says how many
/// packages were handled, the way [`count_packages`] reads it.
pub fn perform(verb: &str, folder: &str, system_root: &str) -> io::Result<String> {
    let folder = Path::new(folder);
    if verb == "backup" {
        std::fs::create_dir_all(folder)?;
        let mut names: Vec<String> = std::fs::read_dir(Path::new(system_root).join("INF"))?
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| {
                let n = n.to_lowercase();
                n.starts_with("oem") && n.ends_with(".inf")
            })
            .collect();
        names.sort();
        let mut done = 0;
        let mut problems = Vec::new();
        for name in &names {
            let copied = fusionpc_win::drivers::store_folder(name).and_then(|store| {
                let leaf = store
                    .file_name()
                    .map_or_else(|| name.clone(), |n| n.to_string_lossy().into_owned());
                copy_tree(&store, &folder.join(leaf))
            });
            match copied {
                Ok(()) => done += 1,
                Err(e) => problems.push(format!("{name}: {e}")),
            }
        }
        if done == 0 && !problems.is_empty() {
            return Err(io::Error::other(problems.join("; ")));
        }
        Ok(format!("Exported driver packages: {done}\n"))
    } else {
        let mut infs = Vec::new();
        infs_under(folder, &mut infs)?;
        let mut done = 0;
        let mut problems = Vec::new();
        for inf in &infs {
            match fusionpc_win::drivers::install(inf) {
                Ok(_) => done += 1,
                Err(e) => problems.push(format!("{}: {e}", inf.display())),
            }
        }
        if done == 0 && !problems.is_empty() {
            return Err(io::Error::other(problems.join("; ")));
        }
        Ok(format!("Added driver packages: {done}\n"))
    }
}

/// A folder name for a backup made today, like `Drivers-2026-10-18`, inside `parent`.
pub fn suggested_folder(parent: &Path, today: crate::dates::Date) -> PathBuf {
    parent.join(format!("Drivers-{today}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_is_pnputils_own_total() {
        // What pnputil /export-driver prints on Windows 11 25H2.
        let export = "Microsoft PnP Utility

Exporting driver package:   oem3.inf (efifw.inf)
                      Driver package exported successfully.

Exporting driver package:   oem5.inf (pvscsi.inf)
                      Driver package exported successfully.

Total driver packages:      10
                      Exported driver packages:   10
";
        assert_eq!(count_packages(export), 10);
        assert_eq!(
            count_packages(
                "Total driver packages: 3
Added driver packages: 2
"
            ),
            2
        );
        // Without a total, each package line counts.
        assert_eq!(
            count_packages(
                "Driver package exported successfully.
Driver package exported successfully.
"
            ),
            2
        );
        assert_eq!(
            count_packages(
                "Published name: oem1.inf
"
            ),
            1
        );
    }
    use crate::commands::arguments_allowed as program_allows;
    use crate::process::ProgramOutput;
    use crate::testutil::TempDir;
    use std::cell::RefCell;

    fn env() -> impl Fn(&str) -> Option<String> {
        |n: &str| match n {
            "SystemRoot" => Some(r"C:\Windows".to_string()),
            "ProgramFiles" => Some(r"C:\Program Files".to_string()),
            _ => None,
        }
    }

    #[test]
    fn only_plain_local_folders_outside_windows_are_valid() {
        let e = env();
        for ok in [
            r"D:\Backups\Drivers",
            r"C:\Users\me\Drivers-2026-10-18",
            r"E:\d",
        ] {
            assert!(valid_folder(ok, &e), "{ok}");
        }
        for bad in [
            r"C:\",
            r"C:",
            r"C:\Windows\Drivers",
            r"c:\windows",
            r"C:\Program Files\x",
            r"\\server\share\d",
            r"C:\a\..\b",
            r"C:\a\.\b",
            r"C:\a\\b",
            r#"C:\a"b"#,
            r"C:\a|b",
            r"C:\a*",
            r"C:\a%PATH%",
            "C:\\a\nb",
            r"C:\trailing.",
            r"relative\path",
            "",
        ] {
            assert!(!valid_folder(bad, &e), "{bad:?}");
        }
    }

    #[test]
    fn the_allowlist_accepts_exactly_the_two_shapes() {
        let backup = backup_args(r"D:\Drivers");
        let refs: Vec<&str> = backup.iter().map(String::as_str).collect();
        assert!(arguments_allowed(&refs));
        let restore = restore_args(r"D:\Drivers\");
        let refs: Vec<&str> = restore.iter().map(String::as_str).collect();
        assert!(arguments_allowed(&refs), "{refs:?}");
        for bad in [
            vec!["/export-driver", "oem1.inf", r"D:\x"],
            vec!["/export-driver", "*", r"C:\"],
            vec!["/delete-driver", "oem1.inf", "/uninstall", "/force"],
            vec!["/add-driver", r"D:\x\*.inf", "/subdirs"],
            vec!["/add-driver", r"D:\x\evil.exe", "/subdirs", "/install"],
            vec![
                "/add-driver",
                r"D:\x\*.inf",
                "/subdirs",
                "/install",
                "/reboot",
            ],
            vec!["/enum-drivers"],
        ] {
            assert!(!arguments_allowed(&bad), "{bad:?}");
        }
    }

    struct Fake {
        calls: RefCell<Vec<String>>,
    }

    impl CommandRunner for Fake {
        fn run(
            &self,
            p: &std::path::Path,
            args: &[String],
            _t: Duration,
        ) -> io::Result<ProgramOutput> {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            assert!(program_allows(&name, args), "{name} {args:?}");
            self.calls.borrow_mut().push(args.join(" "));
            Ok(ProgramOutput {
                code: Some(0),
                stdout: "Published Name: oem1.inf\nPublished Name: oem2.inf\nTotal attempted: 2\n"
                    .into(),
                stderr: String::new(),
            })
        }
    }

    #[test]
    fn backup_and_restore_run_pnputil_for_valid_folders_only() {
        let dir = TempDir::new();
        dir.write("windows/System32/pnputil.exe", 1);
        let root = dir.path().join("windows").to_string_lossy().into_owned();
        let target = dir.path().join("backup");
        let target_text = target.to_string_lossy().into_owned();
        let drive = format!("{}:", &target_text[..1]);
        let env = move |n: &str| match n {
            "SystemRoot" => Some(root.clone()),
            "ProgramFiles" => Some(format!(r"{drive}\Program Files")),
            _ => None,
        };
        let fake = Fake {
            calls: RefCell::new(Vec::new()),
        };
        assert_eq!(backup(&fake, &env, &target).expect("backs up"), 2);
        assert!(target.is_dir(), "the folder is created");
        assert_eq!(restore(&fake, &env, &target).expect("restores"), 2);
        assert!(backup(&fake, &env, Path::new(r"C:\")).is_err());
        assert_eq!(fake.calls.borrow().len(), 2);
    }
}
