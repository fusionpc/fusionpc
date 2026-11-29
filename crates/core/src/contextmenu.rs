//! The right-click menu: the entries other programs add to it (for files, folders, the folder
//! background, drives and the desktop), and hiding or showing each one again.
//!
//! Two kinds come from the registry under `Software\Classes`. A command (`shell\<verb>`) is hidden
//! with an empty `LegacyDisable` value in its own key, which Windows honours and which leaves the
//! command itself untouched. A shell extension (`shellex\ContextMenuHandlers`) is hidden by putting
//! its class id on the per-user `Shell Extensions\Blocked` list, which is also how Windows' own
//! administrators block one. Showing deletes exactly that value again. Windows' own entries (the
//! program is in the Windows folder) are not listed. The entries packaged apps add to the new
//! Windows 11 menu are not read yet.

use std::io;

use crate::registry::{Hive, Registry, Value, View, expanded_string};

/// Where in Windows an entry shows, by the class key under `Software\Classes`.
const PLACES: [(&str, &str); 7] = [
    ("*", "Files"),
    ("AllFilesystemObjects", "Files and folders"),
    ("Directory", "Folders"),
    ("Folder", "Folders"),
    (r"Directory\Background", "Folder background"),
    ("Drive", "Drives"),
    ("DesktopBackground", "Desktop"),
];

const BLOCKED: &str = r"Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked";
const HIDE_VALUE: &str = "LegacyDisable";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A command under `shell`: the hive and path of each key that adds it (one per place).
    Command { keys: Vec<(Hive, String)> },
    /// A shell extension: its class id, in braces.
    Extension { clsid: String },
}

/// One entry a program adds to the right-click menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// What the command line calls it: `<place>/<verb>` for a command, the class id for an extension.
    pub id: String,
    pub label: String,
    pub kind: Kind,
    /// Where it shows: "Files", "Folders" and so on.
    pub places: Vec<&'static str>,
    /// The program behind it.
    pub program: String,
    pub hidden: bool,
    /// Hiding or showing it changes a machine-wide value.
    pub needs_admin: bool,
}

impl Entry {
    /// "Files, Folders", for the line under its name.
    pub fn places_text(&self) -> String {
        self.places.join(", ")
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn text(reg: &dyn Registry, hive: Hive, key: &str, name: &str) -> Option<String> {
    let value = reg.get(hive, View::Native, key, name).ok().flatten()?;
    expanded_string(&value, &env).filter(|t| !t.trim().is_empty())
}

/// A value as written, without expanding it: a command line's `%1` would stop the expansion.
fn raw_text(reg: &dyn Registry, hive: Hive, key: &str, name: &str) -> Option<String> {
    let value = reg.get(hive, View::Native, key, name).ok().flatten()?;
    value.as_string().filter(|t| !t.trim().is_empty())
}

fn has_value(reg: &dyn Registry, hive: Hive, key: &str, name: &str) -> bool {
    reg.get(hive, View::Native, key, name)
        .ok()
        .flatten()
        .is_some()
}

/// The program a registered command or server path names, without quotes and arguments, with
/// `%SystemRoot%` and the like expanded.
fn program_of(command: &str) -> Option<String> {
    let command = command.trim();
    let program = if let Some((program, _)) = crate::uninstall::split_command_line(command) {
        program
    } else {
        // A DLL server path has no arguments; anything else is taken up to the first space.
        let path = command.trim_matches('"');
        if path.to_lowercase().ends_with(".dll") {
            path.to_string()
        } else {
            command.split_whitespace().next()?.to_string()
        }
    };
    Some(crate::paths::expand_env(&program, &env).unwrap_or(program))
}

/// Whether `program` is part of Windows: in the Windows folder, a bare name Windows finds there,
/// or Microsoft Defender (which lives in Program Files).
fn is_windows(program: &str, windows: &str) -> bool {
    let lower = program.to_lowercase();
    let windows = windows.trim_end_matches('\\').to_lowercase();
    !lower.contains('\\')
        || lower.starts_with(&format!("{windows}\\"))
        || lower.contains(r"\windows defender\")
}

/// A class id in braces, or `None`.
fn clsid(text: &str) -> Option<String> {
    let t = text.trim();
    (t.len() == 38 && t.starts_with('{') && t.ends_with('}')).then(|| t.to_string())
}

/// A label as Windows shows it: a resource reference is read, and the `&` that marks the access
/// key is dropped.
fn shown_label(raw: &str) -> String {
    let text = fusionpc_win::text::indirect(raw).unwrap_or_else(|| raw.to_string());
    text.replace("&&", "\u{1}")
        .replace('&', "")
        .replace('\u{1}', "&")
        .trim()
        .to_string()
}

/// An extension's name: its class's own name without " Shell Extension", else its key's name.
fn extension_label(friendly: Option<String>, key_name: &str, id: &str) -> String {
    let friendly = friendly.map(|f| {
        let f = f.trim();
        f.strip_suffix(" Shell Extension")
            .or_else(|| f.strip_suffix(" shell extension"))
            .unwrap_or(f)
            .to_string()
    });
    match (friendly, clsid(key_name)) {
        (Some(f), _) if !f.is_empty() => f,
        (_, None) => key_name.trim().to_string(),
        _ => id.to_string(),
    }
}

/// Every entry other programs add, commands first, then extensions, each sorted by name. A command
/// several places add (folders and the folder background, say) is one entry. Only reads.
pub fn scan(reg: &dyn Registry, windows: &str) -> Vec<Entry> {
    let mut commands: Vec<Entry> = Vec::new();
    let mut extensions: Vec<Entry> = Vec::new();
    let mut seen_verbs: Vec<String> = Vec::new();
    // The person's own classes win over the machine's, as in Windows' merged view.
    for hive in [Hive::CurrentUser, Hive::LocalMachine] {
        for (class, place) in PLACES {
            let shell = format!(r"Software\Classes\{class}\shell");
            for verb in reg.subkeys(hive, View::Native, &shell).unwrap_or_default() {
                let key = format!(r"{shell}\{verb}");
                let id = format!("{class}/{verb}").to_lowercase();
                if seen_verbs.contains(&id) || has_value(reg, hive, &key, "ProgrammaticAccessOnly")
                {
                    continue;
                }
                seen_verbs.push(id.clone());
                let Some(program) = raw_text(reg, hive, &format!(r"{key}\command"), "")
                    .as_deref()
                    .and_then(program_of)
                else {
                    continue;
                };
                if is_windows(&program, windows) {
                    continue;
                }
                let raw = text(reg, hive, &key, "MUIVerb")
                    .or_else(|| text(reg, hive, &key, ""))
                    .unwrap_or_else(|| verb.clone());
                let label = shown_label(&raw);
                let hidden = has_value(reg, hive, &key, HIDE_VALUE);
                if let Some(same) = commands
                    .iter_mut()
                    .find(|e| e.label == label && e.program.eq_ignore_ascii_case(&program))
                {
                    if let Kind::Command { keys } = &mut same.kind {
                        keys.push((hive, key));
                    }
                    if !same.places.contains(&place) {
                        same.places.push(place);
                    }
                    same.hidden &= hidden;
                    same.needs_admin |= hive == Hive::LocalMachine;
                    continue;
                }
                commands.push(Entry {
                    id,
                    label,
                    kind: Kind::Command {
                        keys: vec![(hive, key)],
                    },
                    places: vec![place],
                    program,
                    hidden,
                    needs_admin: hive == Hive::LocalMachine,
                });
            }
            let handlers = format!(r"Software\Classes\{class}\shellex\ContextMenuHandlers");
            for name in reg
                .subkeys(hive, View::Native, &handlers)
                .unwrap_or_default()
            {
                let key = format!(r"{handlers}\{name}");
                let Some(id) = text(reg, hive, &key, "")
                    .as_deref()
                    .and_then(clsid)
                    .or_else(|| clsid(&name))
                else {
                    continue;
                };
                if let Some(seen) = extensions
                    .iter_mut()
                    .find(|e| e.id.eq_ignore_ascii_case(&id))
                {
                    if !seen.places.contains(&place) {
                        seen.places.push(place);
                    }
                    continue;
                }
                let class_key = format!(r"Software\Classes\CLSID\{id}");
                let server = [Hive::CurrentUser, Hive::LocalMachine]
                    .into_iter()
                    .find_map(|h| raw_text(reg, h, &format!(r"{class_key}\InprocServer32"), ""));
                let Some(program) = server.as_deref().and_then(program_of) else {
                    continue;
                };
                if is_windows(&program, windows) {
                    continue;
                }
                let friendly = [Hive::CurrentUser, Hive::LocalMachine]
                    .into_iter()
                    .find_map(|h| text(reg, h, &class_key, ""));
                let blocked_machine = has_value(reg, Hive::LocalMachine, BLOCKED, &id);
                extensions.push(Entry {
                    id: id.to_lowercase(),
                    label: extension_label(friendly, &name, &id),
                    kind: Kind::Extension { clsid: id.clone() },
                    places: vec![place],
                    program,
                    hidden: blocked_machine || has_value(reg, Hive::CurrentUser, BLOCKED, &id),
                    needs_admin: blocked_machine,
                });
            }
        }
    }
    commands.sort_by_key(|e| e.label.to_lowercase());
    extensions.sort_by_key(|e| e.label.to_lowercase());
    commands.extend(extensions);
    commands
}

/// This PC's Windows folder, which tells Windows' own entries from the others.
pub fn windows_dir() -> String {
    fusionpc_win::windows_folder()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| r"C:\Windows".into())
}

/// Hides an entry or shows it again, and records it in the audit log. Returns a sentence for the
/// person.
pub fn set_shown(reg: &dyn Registry, entry: &Entry, shown: bool) -> io::Result<String> {
    let result = change(reg, entry, shown);
    let (action, word) = if shown {
        ("context-menu show", "shows again")
    } else {
        ("context-menu hide", "is hidden")
    };
    let detail = match &entry.kind {
        Kind::Command { keys } => keys
            .iter()
            .map(|(_, key)| format!(r"{key}\{HIDE_VALUE}"))
            .collect::<Vec<_>>()
            .join("; "),
        Kind::Extension { clsid } => format!(r"{BLOCKED}\{clsid}"),
    };
    crate::audit::record(
        crate::audit::Kind::Registry,
        action,
        &entry.label,
        None,
        Some(detail),
        result.as_ref().map(|_| ()).map_err(ToString::to_string),
    );
    result.map(|()| format!("\"{}\" {word} in the right-click menu", entry.label))
}

fn change(reg: &dyn Registry, entry: &Entry, shown: bool) -> io::Result<()> {
    match (&entry.kind, shown) {
        (Kind::Command { keys }, false) => keys.iter().try_for_each(|(hive, key)| {
            reg.set(*hive, View::Native, key, HIDE_VALUE, &Value::string(""))
        }),
        (Kind::Command { keys }, true) => keys
            .iter()
            .try_for_each(|(hive, key)| remove(reg, *hive, key, HIDE_VALUE)),
        (Kind::Extension { clsid }, false) => reg.set(
            Hive::CurrentUser,
            View::Native,
            BLOCKED,
            clsid,
            &Value::string(&entry.label),
        ),
        (Kind::Extension { clsid }, true) => {
            remove(reg, Hive::CurrentUser, BLOCKED, clsid)?;
            remove(reg, Hive::LocalMachine, BLOCKED, clsid)
        }
    }
}

/// Deletes a value only when it is there, so showing what was never hidden changes nothing.
fn remove(reg: &dyn Registry, hive: Hive, key: &str, name: &str) -> io::Result<()> {
    if has_value(reg, hive, key, name) {
        reg.delete_value(hive, View::Native, key, name)?;
    }
    Ok(())
}

/// The entry the command line names: its id, or its name ignoring case.
pub fn find<'a>(entries: &'a [Entry], name: &str) -> Option<&'a Entry> {
    entries
        .iter()
        .find(|e| e.id.eq_ignore_ascii_case(name))
        .or_else(|| entries.iter().find(|e| e.label.eq_ignore_ascii_case(name)))
}

/// The line over the list: how many programs added and how many are hidden.
pub fn subtitle(entries: &[Entry]) -> String {
    match entries.len() {
        0 => "No program adds anything to the right-click menu.".into(),
        n => {
            let hidden = entries.iter().filter(|e| e.hidden).count();
            format!("{n} added by programs, {hidden} hidden.")
        }
    }
}

/// The line under a name: where it shows, the program behind it, and whether it needs rights.
pub fn detail(entry: &Entry) -> String {
    let mut line = format!("{} \u{b7} {}", entry.places_text(), entry.program);
    if entry.needs_admin {
        line.push_str(" \u{b7} Needs administrator rights");
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::fake::FakeRegistry;

    const WINRAR: &str = "{B41DB860-64E4-11D2-9906-E49FADC173CA}";
    const SENDTO: &str = "{7BA4C740-9E81-11CF-99D3-00AA004AE837}";

    fn pc() -> FakeRegistry {
        let reg = FakeRegistry::default();
        let n = View::Native;
        let lm = Hive::LocalMachine;
        // A program's command, a Windows command and a hidden-from-menus one.
        reg.put_string(
            lm,
            n,
            r"Software\Classes\*\shell\scan",
            "",
            "Scan with &Tool",
        );
        reg.put_string(
            lm,
            n,
            r"Software\Classes\*\shell\scan\command",
            "",
            r#""C:\Program Files\Tool\tool.exe" --scan "%1""#,
        );
        reg.put_string(
            lm,
            n,
            r"Software\Classes\Directory\shell\cmd\command",
            "",
            r"C:\Windows\System32\cmd.exe /s /k pushd %V",
        );
        reg.put_string(
            lm,
            n,
            r"Software\Classes\*\shell\quiet",
            "ProgrammaticAccessOnly",
            "",
        );
        reg.put_string(
            lm,
            n,
            r"Software\Classes\*\shell\quiet\command",
            "",
            r"C:\Apps\quiet.exe",
        );
        // An extension for files and folders, and Windows' Send to.
        for class in ["*", "Directory"] {
            reg.put_string(
                lm,
                n,
                &format!(r"Software\Classes\{class}\shellex\ContextMenuHandlers\WinRAR"),
                "",
                WINRAR,
            );
        }
        reg.put_string(
            lm,
            n,
            &format!(r"Software\Classes\CLSID\{WINRAR}\InprocServer32"),
            "",
            r"C:\Program Files\WinRAR\rarext.dll",
        );
        reg.put_string(
            lm,
            n,
            &format!(r"Software\Classes\AllFilesystemObjects\shellex\ContextMenuHandlers\{SENDTO}"),
            "",
            "",
        );
        reg.put_string(
            lm,
            n,
            &format!(r"Software\Classes\CLSID\{SENDTO}\InprocServer32"),
            "",
            r"C:\Windows\System32\shell32.dll",
        );
        reg
    }

    #[test]
    fn lists_what_programs_add_and_leaves_windows_out() {
        let found = scan(&pc(), r"C:\Windows");
        // The fake registry keeps key names in lower case; Windows keeps them as written.
        let labels: Vec<String> = found.iter().map(|e| e.label.to_lowercase()).collect();
        assert_eq!(labels, ["scan with tool", "winrar"]);
        assert_eq!(found[0].id, "*/scan");
        assert_eq!(found[0].program, r"C:\Program Files\Tool\tool.exe");
        assert!(found[0].needs_admin);
        assert_eq!(found[1].places_text(), "Files, Folders");
        assert_eq!(found[1].program, r"C:\Program Files\WinRAR\rarext.dll");
        assert!(!found[1].needs_admin);
        assert!(found.iter().all(|e| !e.hidden));
    }

    #[test]
    fn hiding_and_showing_puts_back_exactly_what_was_there() {
        let reg = pc();
        let found = scan(&reg, r"C:\Windows");
        for entry in &found {
            set_shown(&reg, entry, false).unwrap();
        }
        assert!(
            reg.get(Hive::CurrentUser, View::Native, BLOCKED, WINRAR)
                .unwrap()
                .is_some()
        );
        let hidden = scan(&reg, r"C:\Windows");
        assert!(hidden.iter().all(|e| e.hidden));
        for entry in &hidden {
            set_shown(&reg, entry, true).unwrap();
        }
        assert_eq!(scan(&reg, r"C:\Windows"), found);
        assert!(
            reg.get(
                Hive::LocalMachine,
                View::Native,
                r"Software\Classes\*\shell\scan",
                HIDE_VALUE
            )
            .unwrap()
            .is_none()
        );
        assert!(find(&found, "WINRAR").is_some());
        assert_eq!(
            find(&found, "*/SCAN").map(|e| e.label.as_str()),
            Some("Scan with Tool")
        );
    }

    #[test]
    fn programs_are_read_from_their_command_lines() {
        assert_eq!(
            program_of(r#""C:\A b\x.exe" "%1""#).as_deref(),
            Some(r"C:\A b\x.exe")
        );
        assert_eq!(
            program_of(r"C:\Program Files\X\x.exe %1").as_deref(),
            Some(r"C:\Program Files\X\x.exe")
        );
        assert_eq!(
            program_of(r"C:\X\ext.dll").as_deref(),
            Some(r"C:\X\ext.dll")
        );
        assert!(is_windows("notepad.exe", r"C:\Windows"));
        assert!(is_windows(r"c:\windows\system32\x.dll", r"C:\Windows\"));
        assert!(!is_windows(r"C:\WindowsApps2\x.exe", r"C:\Windows"));
        assert_eq!(shown_label("Save && &Share"), "Save & Share");
    }

    fn menu_entry(hidden: bool, needs_admin: bool) -> Entry {
        Entry {
            id: "*/scan".into(),
            label: "Scan".into(),
            kind: Kind::Command { keys: Vec::new() },
            places: vec!["Files", "Folders"],
            program: r"C:\Tool\tool.exe".into(),
            hidden,
            needs_admin,
        }
    }

    #[test]
    fn says_how_many_and_where() {
        assert_eq!(
            subtitle(&[]),
            "No program adds anything to the right-click menu."
        );
        assert_eq!(
            subtitle(&[menu_entry(true, false), menu_entry(false, false)]),
            "2 added by programs, 1 hidden."
        );
        assert_eq!(
            detail(&menu_entry(false, true)),
            "Files, Folders \u{b7} C:\\Tool\\tool.exe \u{b7} Needs administrator rights"
        );
    }
}
