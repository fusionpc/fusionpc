//! How a program on this PC starts and where it lives, for the Catalog's Open and Details: the
//! shortcut named like it (FusionPC's own install record first, then the Start menu), else the
//! `.exe` at the top of its folder, else the Windows app (MSIX) named exactly like it. Names are compared as letters and digits only, and short
//! names only match exactly, so "Git" never finds "GitHub Desktop" by accident.

use std::path::{Path, PathBuf};

use crate::dates::Date;
use crate::describe::{human, plural};
use crate::installed::Record;
use crate::uninstall::Program;
use fusionpc_win::Architecture;

/// Words in a shortcut's name that mark it as something beside the program: its uninstaller, a
/// readme, a website.
const NOT_THE_PROGRAM: [&str; 12] = [
    "unins",
    "setup",
    "updater",
    "eula",
    "readme",
    "help",
    "manual",
    "website",
    "license",
    "changelog",
    "releasenotes",
    "support",
];

/// The endings that mark a build for one kind of processor ("procexp64a" is Process Explorer for
/// Arm64), longest first so "64a" is not read as "64".
const BUILD_ENDINGS: [&str; 6] = ["arm64", "64a", "x64", "x86", "64", "32"];

/// Letters and digits only, in lower case, so "Windows Terminal" and "WindowsTerminal" compare equal.
pub fn plain(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_lowercase()
}

fn plain_names(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|n| plain(n))
        .filter(|n| !n.is_empty())
        .collect()
}

/// The installed program a name stands for, as winget or the catalog writes it: the same name
/// first, then one whose name starts with it ("7-Zip 26.05 (x64)" for "7-Zip"), then one whose
/// name holds it ("Microsoft Visual Studio Code" for "Visual Studio Code").
pub fn program_named<'a>(programs: &'a [Program], name: &str) -> Option<&'a Program> {
    let wanted = plain(name);
    if wanted.is_empty() {
        return None;
    }
    let exact = programs.iter().find(|p| plain(&p.name) == wanted);
    if exact.is_some() || wanted.len() < 4 {
        return exact;
    }
    programs
        .iter()
        .find(|p| plain(&p.name).starts_with(&wanted))
        .or_else(|| programs.iter().find(|p| plain(&p.name).contains(&wanted)))
}

/// The shortcut (`.lnk`) among `shortcuts` that starts a program known by any of `names`: one
/// named exactly like it first, then one whose name starts with it ("7-Zip File Manager" for
/// "7-Zip") or that it starts with ("7-Zip" for "7-Zip 26.05 (x64)").
pub fn shortcut_for<'a>(shortcuts: &'a [PathBuf], names: &[&str]) -> Option<&'a PathBuf> {
    named(shortcuts, names, "lnk")
}

/// The file of kind `extension` among `files` named like a program known by any of `names`.
fn named<'a>(files: &'a [PathBuf], names: &[&str], extension: &str) -> Option<&'a PathBuf> {
    let wanted = plain_names(names);
    let candidates = launchers(files, &wanted, extension);
    let close = |stem: &str| {
        wanted.iter().any(|w| {
            (w.len() >= 4 && stem.starts_with(w.as_str()))
                || (stem.len() >= 4 && w.starts_with(stem))
        })
    };
    // A short name ("Git") still finds "Git Bash" when it sits in the program's own folder.
    let in_own_folder = |path: &PathBuf, stem: &str| {
        let folder = path
            .parent()
            .and_then(|p| p.file_name())
            .map(|f| plain(&f.to_string_lossy()))
            .unwrap_or_default();
        wanted
            .iter()
            .any(|w| folder == *w && stem.starts_with(w.as_str()))
    };
    candidates
        .iter()
        .find(|(_, stem)| wanted.contains(stem))
        .or_else(|| candidates.iter().find(|(_, stem)| close(stem)))
        .or_else(|| {
            candidates
                .iter()
                .find(|(path, stem)| in_own_folder(path, stem))
        })
        .map(|(path, _)| *path)
}

/// The files of kind `extension` that could start a program, by their plain names: not one that
/// starts with "Uninstall" or "Help", nor one that holds such a word the program's own name does
/// not ("BCUninstaller" is Bulk Crap Uninstaller itself; "VLC Release Notes" is not VLC).
fn launchers<'a>(
    files: &'a [PathBuf],
    wanted: &[String],
    extension: &str,
) -> Vec<(&'a PathBuf, String)> {
    files
        .iter()
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(extension))
        })
        .filter_map(|p| {
            let stem = plain(&p.file_stem()?.to_string_lossy());
            let other = NOT_THE_PROGRAM.iter().any(|word| {
                stem.starts_with(word)
                    || (stem.contains(word) && !wanted.iter().any(|w| w.contains(word)))
            });
            (!stem.is_empty() && !other).then_some((p, stem))
        })
        .collect()
}

/// The program among the `.exe` files of a folder with no shortcut (what winget unpacks for a
/// "portable" program): the one named like it; else, when the files are builds of one program
/// for several processors, the build for this PC's; else the only one.
pub fn exe_for<'a>(
    files: &'a [PathBuf],
    names: &[&str],
    arch: Architecture,
) -> Option<&'a PathBuf> {
    if let Some(found) = named(files, names, "exe") {
        return Some(found);
    }
    let candidates = launchers(files, &plain_names(names), "exe");
    let base = |stem: &str| -> String {
        BUILD_ENDINGS
            .iter()
            .find_map(|end| stem.strip_suffix(end).filter(|b| !b.is_empty()))
            .unwrap_or(stem)
            .to_string()
    };
    let first = candidates.first()?;
    let common = base(&first.1);
    if candidates.len() > 1 && candidates.iter().all(|(_, stem)| base(stem) == common) {
        let order: &[&str] = match arch {
            Architecture::Arm64 => &["arm64", "64a", "x64", "64", ""],
            Architecture::X64 => &["x64", "64", ""],
            _ => &["", "x86", "32"],
        };
        return order.iter().find_map(|end| {
            let wanted = format!("{common}{end}");
            candidates
                .iter()
                .find(|(_, stem)| *stem == wanted)
                .map(|(path, _)| *path)
        });
    }
    (candidates.len() == 1).then_some(first.0)
}

/// The `.exe` that starts a program installed to `folder` without a shortcut, looking only at
/// the top of the folder.
fn exe_in(folder: &Path, names: &[&str]) -> Option<PathBuf> {
    let files: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|item| item.file_type().is_ok_and(|t| t.is_file()))
        .map(|item| item.path())
        .collect();
    exe_for(&files, names, fusionpc_win::platform().native).cloned()
}

/// The shortcut FusionPC's record of a program's install says starts it: the one named like the
/// program, or else the only Start menu shortcut it added that is not an uninstaller or a readme.
fn recorded_launcher(recorded: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    if let Some(found) = shortcut_for(recorded, names) {
        return Some(found.clone());
    }
    match launchers(recorded, &plain_names(names), "lnk")
        .into_iter()
        .filter(|(p, _)| p.to_string_lossy().contains(r"\Start Menu\"))
        .collect::<Vec<_>>()
        .as_slice()
    {
        [(only, _)] => Some((*only).clone()),
        _ => None,
    }
}

/// A Windows app (MSIX, such as Slack or Microsoft Teams from the Store) by the name it shows,
/// and what Windows starts it by (`shell:AppsFolder\<family>!<app>`): such an app has no Start
/// menu shortcut file and no folder of its own to look in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowsApp {
    pub name: String,
    pub start: String,
}

/// The Windows apps installed for this person that can be started, read from Windows' package
/// manager. `None` when Windows will not say.
pub fn windows_apps() -> Option<Vec<WindowsApp>> {
    let apps = crate::apps::list().ok()?;
    Some(
        apps.iter()
            .filter_map(|app| {
                Some(WindowsApp {
                    name: app.title.clone().unwrap_or_else(|| app.name.clone()),
                    start: crate::apps::start(app)?,
                })
            })
            .collect(),
    )
}

/// How the Windows app named exactly like a program known by any of `names` starts. Only an exact
/// name: an app whose name merely holds the program's ("Slack Huddles") is another app.
pub fn app_start<'a>(apps: &'a [WindowsApp], names: &[&str]) -> Option<&'a str> {
    let wanted = plain_names(names);
    apps.iter()
        .find(|app| wanted.contains(&plain(&app.name)))
        .map(|app| app.start.as_str())
}

/// What is known about a Catalog program on this PC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The shortcut or program file that starts it.
    pub start: Option<PathBuf>,
    /// The folder it is installed in.
    pub folder: Option<PathBuf>,
    /// Labelled facts, in the order shown: when it was installed, version, publisher, size.
    pub facts: Vec<(&'static str, String)>,
    /// What FusionPC's own install of it added, when FusionPC installed it.
    pub record: Option<String>,
    /// When `start` is a command-line program (uv, gh, nvim): the command to type in a terminal.
    /// Started from the Catalog it would only flash a console window and close.
    pub command: Option<String>,
}

/// Whether the program file at `path` is a command-line program: its header asks Windows for a
/// console (subsystem 3, `IMAGE_SUBSYSTEM_WINDOWS_CUI`). Read from the file, never run; `false` for
/// anything that is not a readable program file.
pub fn console_program(path: &Path) -> bool {
    use std::io::Read;
    let mut head = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| f.take(4096).read_to_end(&mut head));
    read.is_ok() && subsystem(&head) == Some(3)
}

/// The subsystem a program file's header names, from its first bytes: the `MZ` header points to
/// the `PE` header, whose optional header holds it 68 bytes in (the same for 32- and 64-bit).
fn subsystem(head: &[u8]) -> Option<u16> {
    if head.get(..2)? != b"MZ" {
        return None;
    }
    let at = u32::from_le_bytes(head.get(0x3C..0x40)?.try_into().ok()?) as usize;
    if head.get(at..at.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let field = at.checked_add(24 + 68)?;
    Some(u16::from_le_bytes(
        head.get(field..field + 2)?.try_into().ok()?,
    ))
}

/// What to type in a terminal to start the command-line program file at `path`, given the
/// folders a new terminal looks in (`search`): its name without `.exe` ("uv") when a program of
/// that name is in one of them, else its full path the way PowerShell, Windows Terminal's own
/// shell, starts it ([`powershell_call`]). `None` for anything but a command-line `.exe`.
fn command_for(path: &Path, search: &[PathBuf]) -> Option<String> {
    let is_exe = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if !is_exe || !console_program(path) {
        return None;
    }
    let file = path.file_name()?;
    if search.iter().any(|folder| folder.join(file).is_file()) {
        return path.file_stem().map(|s| s.to_string_lossy().into_owned());
    }
    Some(powershell_call(path))
}

/// The PowerShell command that starts the program at `path`: `& 'C:\Tools\uv\uv.exe'`. Single
/// quotes keep every character as it is (`$` in a folder name is not read as a variable). Every
/// character PowerShell takes for a single quote is doubled: the apostrophe, and the typographic
/// ones (U+2018 to U+201B, as in "O’Brien").
fn powershell_call(path: &Path) -> String {
    let mut quoted = String::new();
    for c in path.display().to_string().chars() {
        quoted.push(c);
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            quoted.push(c);
        }
    }
    format!("& '{quoted}'")
}

/// The folders a new terminal looks in for a program: the Path Windows keeps for the person and
/// for the PC (what a terminal opened now gets), and this process's own `PATH`.
fn command_search() -> Vec<PathBuf> {
    use fusionpc_win::registry::{Hive, View, get};
    let kept = [
        (Hive::CurrentUser, "Environment"),
        (
            Hive::LocalMachine,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
    ];
    let mut lists: Vec<String> = kept
        .iter()
        .filter_map(|(hive, key)| get(*hive, View::Native, key, "Path").ok().flatten())
        .filter_map(|value| value.as_string())
        .collect();
    lists.extend(std::env::var("PATH").ok());
    lists
        .iter()
        .flat_map(|list| list.split(';'))
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
        .filter_map(|folder| crate::paths::expand_env(folder, &crate::scan::system_env).ok())
        .map(PathBuf::from)
        .collect()
}

/// What the installed list, FusionPC's install `record`, the Start menu's `shortcuts` and the
/// Windows `apps` say about a program known by `names` (the catalog's name, then the name winget
/// lists it under).
pub fn about(
    programs: &[Program],
    record: Option<&Record>,
    shortcuts: &[PathBuf],
    apps: &[WindowsApp],
    names: &[&str],
) -> Found {
    let program = names
        .iter()
        .rev()
        .find_map(|name| program_named(programs, name));
    let mut found = Found {
        record: record.map(record_line),
        ..Found::default()
    };
    let recorded: Vec<PathBuf> = record
        .map(|r| r.added.shortcuts.iter().map(PathBuf::from).collect())
        .unwrap_or_default();
    let given = names;
    let mut names = names.to_vec();
    if let Some(program) = program {
        if let Some(date) = Date::parse(&program.installed) {
            found.facts.push(("Installed", date.to_string()));
        }
        if !program.version.is_empty() {
            found.facts.push(("Version", program.version.clone()));
        }
        if !program.publisher.is_empty() {
            found.facts.push(("Publisher", program.publisher.clone()));
        }
        if let Some(size) = program.size {
            found.facts.push(("Size", human(size)));
        }
        found.folder = program
            .location
            .clone()
            .or_else(|| record.and_then(|r| r.added.folders.iter().next().map(PathBuf::from)));
        names.push(&program.name);
    }
    // What its own install created comes first: that is exact.
    found.start = recorded_launcher(&recorded, &names)
        .or_else(|| shortcut_for(shortcuts, &names).cloned())
        .filter(|p| p.is_file())
        .or_else(|| exe_in(found.folder.as_deref()?, &names))
        // Only the names given, not the installed program found by a looser match ("Slack
        // Huddles" for "Slack"): a Windows app is started by its exact name or not at all.
        .or_else(|| app_start(apps, given).map(PathBuf::from));
    found.command = found
        .start
        .as_deref()
        .filter(|start| {
            start
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        })
        .and_then(|start| command_for(start, &command_search()));
    found
}

/// What a FusionPC install added, in a few words per kind.
pub fn record_line(record: &Record) -> String {
    let added = &record.added;
    let mut parts: Vec<String> = added.folders.iter().cloned().collect();
    for (count, one, many) in [
        (added.shortcuts.len(), "shortcut", "shortcuts"),
        (
            added.uninstall_keys.len(),
            "uninstall entry",
            "uninstall entries",
        ),
        (added.app_paths.len(), "app path", "app paths"),
        (added.run_entries.len(), "startup entry", "startup entries"),
        (added.services.len(), "service", "services"),
        (added.tasks.len(), "scheduled task", "scheduled tasks"),
    ] {
        if count > 0 {
            parts.push(plural(count, one, many));
        }
    }
    let when = Date::local_seconds(record.time);
    if parts.is_empty() {
        format!("Installed by FusionPC on {when}. Its install added nothing FusionPC looks for.")
    } else {
        format!(
            "Installed by FusionPC on {when}. Its install added: {}.",
            parts.join("; ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first bytes of a program file asking Windows for `subsystem`.
    fn header(subsystem: u16) -> Vec<u8> {
        let mut head = vec![0u8; 512];
        head[..2].copy_from_slice(b"MZ");
        head[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        head[0x80..0x84].copy_from_slice(b"PE\0\0");
        head[0x80 + 24 + 68..0x80 + 24 + 70].copy_from_slice(&subsystem.to_le_bytes());
        head
    }

    #[test]
    fn a_command_line_program_is_told_from_a_windowed_one_by_its_header() {
        assert_eq!(subsystem(&header(3)), Some(3), "console");
        assert_eq!(subsystem(&header(2)), Some(2), "windowed");
        // Not a program, a header pointing past the bytes read, or too short: none.
        assert_eq!(subsystem(b"plain text"), None);
        let mut far = header(3);
        far[0x3C..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(subsystem(&far), None);
        assert_eq!(subsystem(b"MZ"), None);
        let mut not_pe = header(3);
        not_pe[0x80..0x84].copy_from_slice(b"NE\0\0");
        assert_eq!(subsystem(&not_pe), None);

        let dir = crate::testutil::TempDir::new();
        let tool = dir.path().join("uv.exe");
        std::fs::write(&tool, header(3)).expect("written");
        let app = dir.path().join("Slack.exe");
        std::fs::write(&app, header(2)).expect("written");
        assert!(console_program(&tool) && !console_program(&app));
        // Its folder searched by a terminal: the name is enough.
        let search = vec![dir.path().to_path_buf()];
        assert_eq!(command_for(&tool, &search).as_deref(), Some("uv"));
        // Not searched: the full path, as PowerShell starts it.
        let elsewhere = vec![PathBuf::from(r"C:\FusionPC-no-such-folder")];
        assert_eq!(
            command_for(&tool, &elsewhere),
            Some(powershell_call(&tool)),
            "the full path, quoted"
        );
        // `$` stays as it is, and an apostrophe is doubled.
        assert_eq!(
            powershell_call(Path::new(r"C:\Users\Dev$Lab\O'Brien's Tools\uv.exe")),
            r"& 'C:\Users\Dev$Lab\O''Brien''s Tools\uv.exe'"
        );
        // A typographic apostrophe is a quote to PowerShell too.
        assert_eq!(
            powershell_call(Path::new("C:\\Tools\\O\u{2019}Brien\\uv.exe")),
            "& 'C:\\Tools\\O\u{2019}\u{2019}Brien\\uv.exe'"
        );
        assert_eq!(
            powershell_call(Path::new("C:\\\u{2018}a\u{201A}b\u{201B}\\uv.exe")),
            "& 'C:\\\u{2018}\u{2018}a\u{201A}\u{201A}b\u{201B}\u{201B}\\uv.exe'"
        );
        assert_eq!(command_for(&app, &search), None);
        // A shortcut, or a file that is not there, is never a command.
        assert_eq!(command_for(&dir.path().join("uv.lnk"), &search), None);
        assert!(!console_program(&dir.path().join("missing.exe")));
    }

    #[cfg(windows)]
    #[test]
    fn windows_own_programs_read_as_they_are() {
        let system32 =
            PathBuf::from(std::env::var("SystemRoot").expect("SystemRoot")).join("System32");
        assert!(console_program(&system32.join("cmd.exe")));
        assert!(!console_program(&system32.join("notepad.exe")));
        // System32 is on every PC's Path: cmd is typed as cmd.
        assert!(command_search().iter().any(|f| f.join("cmd.exe").is_file()));
        assert_eq!(
            command_for(&system32.join("cmd.exe"), &command_search()).as_deref(),
            Some("cmd")
        );
    }

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn a_portable_program_starts_from_its_build_for_this_processor() {
        let files = paths(&["Eula.txt", "procexp.exe", "procexp64.exe", "procexp64a.exe"]);
        let names = ["Process Explorer"];
        let pick = |arch| exe_for(&files, &names, arch).map(|p| p.display().to_string());
        assert_eq!(pick(Architecture::X64).as_deref(), Some("procexp64.exe"));
        assert_eq!(pick(Architecture::Arm64).as_deref(), Some("procexp64a.exe"));
        assert_eq!(pick(Architecture::X86).as_deref(), Some("procexp.exe"));
        // Named like the program wins; an uninstaller never starts; two unrelated files, neither.
        let files = paths(&["unins000.exe", "helper.exe", "Rufus.exe"]);
        assert_eq!(
            exe_for(&files, &["Rufus"], Architecture::X64),
            Some(&files[2])
        );
        let files = paths(&["a.exe", "b.exe"]);
        assert_eq!(exe_for(&files, &["Thing"], Architecture::X64), None);
    }

    #[test]
    fn a_program_starts_from_the_shortcut_named_like_it_not_its_uninstaller() {
        let shortcuts = paths(&[
            r"C:\Start\7-Zip\Uninstall 7-Zip.lnk",
            r"C:\Start\7-Zip\7-Zip Help.lnk",
            r"C:\Start\7-Zip\7-Zip File Manager.lnk",
            r"C:\Start\VLC\VideoLAN website.url",
            r"C:\Start\VLC\VLC media player.lnk",
            r"C:\Start\Git\Git Bash.lnk",
        ]);
        let start =
            |names: &[&str]| shortcut_for(&shortcuts, names).map(|p| p.display().to_string());
        // The catalog's name, or the longer name winget lists it under.
        assert_eq!(
            start(&["7-Zip"]).as_deref(),
            Some(r"C:\Start\7-Zip\7-Zip File Manager.lnk")
        );
        assert_eq!(
            start(&["Nope", "VLC media player 3.0.21"]).as_deref(),
            Some(r"C:\Start\VLC\VLC media player.lnk")
        );
        // A short name finds a shortcut in its own folder, and nothing else.
        assert_eq!(
            start(&["Git"]).as_deref(),
            Some(r"C:\Start\Git\Git Bash.lnk")
        );
        assert_eq!(start(&["Gi"]), None);
        assert_eq!(start(&["Firefox"]), None);
        // A program whose own name holds "uninstall" still starts; its uninstaller does not.
        let bcu = paths(&[
            r"C:\Start\BCUninstaller\Uninstall BCUninstaller.lnk",
            r"C:\Start\BCUninstaller\BCUninstaller.lnk",
        ]);
        let names = ["Bulk Crap Uninstaller", "BCUninstaller 6.3.0.0"];
        assert_eq!(
            shortcut_for(&bcu, &names),
            Some(&PathBuf::from(r"C:\Start\BCUninstaller\BCUninstaller.lnk"))
        );
        // A record whose one Start menu shortcut is not named like the program still finds it.
        let recorded = paths(&[
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\X\Run Y.lnk",
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\X\Y Help.lnk",
        ]);
        assert_eq!(
            recorded_launcher(&recorded, &["Something Else"]),
            Some(recorded[0].clone())
        );
    }

    #[test]
    fn a_name_finds_the_program_it_stands_for_and_short_names_only_exactly() {
        let program = |name: &str| Program {
            key: name.to_string(),
            name: name.to_string(),
            ..Program::default()
        };
        let programs = vec![
            program("7-Zip 26.05 (x64)"),
            program("Microsoft Visual Studio Code"),
            program("GitHub Desktop"),
        ];
        let name = |n: &str| program_named(&programs, n).map(|p| p.name.as_str());
        assert_eq!(name("7-Zip"), Some("7-Zip 26.05 (x64)"));
        assert_eq!(
            name("Visual Studio Code"),
            Some("Microsoft Visual Studio Code")
        );
        assert_eq!(name("Git"), None);
        assert_eq!(name(""), None);
    }

    #[test]
    fn what_is_known_comes_from_the_installed_list() {
        let programs = vec![Program {
            key: "k".to_string(),
            name: "Thing 2.0".to_string(),
            version: "2.0".to_string(),
            publisher: "Maker".to_string(),
            installed: "20261101".to_string(),
            size: Some(2048),
            location: Some(PathBuf::from(r"C:\nowhere-fusionpc-test\Thing")),
            ..Program::default()
        }];
        let found = about(&programs, None, &[], &[], &["Thing", "Thing 2.0"]);
        let labels: Vec<&str> = found.facts.iter().map(|(l, _)| *l).collect();
        assert_eq!(labels, ["Installed", "Version", "Publisher", "Size"]);
        assert_eq!(
            found.folder.as_deref(),
            Some(Path::new(r"C:\nowhere-fusionpc-test\Thing"))
        );
        // A shortcut that is not there, and a folder that cannot be read, start nothing.
        assert_eq!(found.start, None);
        assert_eq!(found.record, None);
        // Not on this PC: nothing known.
        assert_eq!(about(&[], None, &[], &[], &["Other"]), Found::default());
    }

    #[test]
    fn a_windows_app_with_no_shortcut_or_folder_starts_by_its_app_id() {
        let app = |name: &str, start: &str| WindowsApp {
            name: name.to_string(),
            start: start.to_string(),
        };
        let apps = vec![
            app("Slack Huddles", r"shell:AppsFolder\Other_p!App"),
            app(
                "Slack",
                r"shell:AppsFolder\com.tinyspeck.slackdesktop_8yrtsj140pw4g!Slack",
            ),
            app(
                "Microsoft Teams",
                r"shell:AppsFolder\MSTeams_8wekyb3d8bbwe!MSTeams",
            ),
        ];
        // Installed as a Windows app only: not in the installed list, no shortcut file.
        let found = about(&[], None, &[], &apps, &["Slack", "Slack"]);
        assert_eq!(
            found.start,
            Some(PathBuf::from(
                r"shell:AppsFolder\com.tinyspeck.slackdesktop_8yrtsj140pw4g!Slack"
            ))
        );
        assert_eq!(
            app_start(&apps, &["Microsoft Teams"]),
            Some(r"shell:AppsFolder\MSTeams_8wekyb3d8bbwe!MSTeams")
        );
        // Only an exact name: "Teams" is not "Microsoft Teams", "Slac" not "Slack".
        assert_eq!(app_start(&apps, &["Teams"]), None);
        assert_eq!(app_start(&apps, &["Slac"]), None);
        assert_eq!(app_start(&[], &["Slack"]), None);
        // The installed list holds "Slack Huddles", found by a looser match for "Slack": the
        // Windows app opened is still the one named exactly "Slack", never "Slack Huddles".
        let huddles = vec![Program {
            key: "k".to_string(),
            name: "Slack Huddles".to_string(),
            ..Program::default()
        }];
        let only_huddles = vec![app("Slack Huddles", r"shell:AppsFolder\Other_p!App")];
        assert_eq!(
            about(&huddles, None, &[], &only_huddles, &["Slack", "Slack"]).start,
            None
        );
        // A shortcut file, when there is one, still comes first.
        let dir = crate::testutil::TempDir::new();
        let lnk = dir.path().join("Slack.lnk");
        std::fs::write(&lnk, b"").expect("shortcut");
        let found = about(&[], None, std::slice::from_ref(&lnk), &apps, &["Slack"]);
        assert_eq!(found.start, Some(lnk));
    }
}
