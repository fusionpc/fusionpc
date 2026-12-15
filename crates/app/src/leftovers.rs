//! The leftover review after an uninstall: a dialog with a box per folder, registry entry and
//! browser extension entry the program seems to have left (`core::leftover` finds them), the
//! surely-its ones selected. What this window may not change (Program Files, entries for every
//! account, when FusionPC runs as a standard user) is not offered: the dialog gives the command
//! that removes it from a terminal opened as administrator instead.

use std::path::PathBuf;

use fusionpc_core::extregs::Registration;
use fusionpc_core::leftover::{self, Chosen, ExtensionWhy, Found};
use fusionpc_core::regclean::Issue;
use fusionpc_core::registry::Hive;
use fusionpc_core::uninstall::{Program, Why};

use crate::widgets::Question;

/// One thing the review offers.
#[derive(Debug, Clone)]
pub enum Item {
    Folder(PathBuf),
    Key(Issue),
    Extension(Registration),
}

/// The review: the question, and what each of its boxes stands for, in their order.
pub struct Review {
    pub question: Question,
    pub items: Vec<Item>,
}

fn hive_name(hive: Hive) -> &'static str {
    match hive {
        Hive::CurrentUser => "HKEY_CURRENT_USER",
        Hive::LocalMachine => "HKEY_LOCAL_MACHINE",
    }
}

fn folder_line(path: &std::path::Path, why: Why) -> String {
    let shown = path.display();
    match why {
        Why::FullName | Why::Shortcut => format!("{shown}"),
        Why::Location => format!("{shown} (check first: the folder its uninstall entry named)"),
        Why::ShortName => format!("{shown} (check first: named like it without its version)"),
        Why::TopOfDrive => format!("{shown} (check first: it may be your own folder)"),
        Why::Vendor => format!("{shown} (check first: its vendor's other programs may use it)"),
    }
}

fn key_line(issue: &Issue) -> String {
    let place = format!(r"{}\{}", hive_name(issue.hive), issue.key);
    let place = match &issue.name {
        Some(name) => format!("{place} ({name})"),
        None => place,
    };
    if leftover::key_is_sure(issue) {
        format!("Registry: {place}")
    } else {
        format!("Registry: {place} (check first: other programs may use it)")
    }
}

fn extension_line(entry: &Registration, why: ExtensionWhy) -> String {
    let browser = entry.browser.label();
    match why {
        ExtensionWhy::FromItsFolder => format!("{browser} extension entry {}", entry.place()),
        ExtensionWhy::SameDay => format!(
            "{browser} extension entry {} (check first: added the day it was installed)",
            entry.place()
        ),
    }
}

/// The command that finds and removes the same leftovers from a terminal opened as administrator.
/// `cli` is how that terminal starts FusionPC's command line.
pub fn admin_command(program: &Program, cli: &str) -> String {
    let quoted = |text: &str| format!("\"{}\"", text.replace('"', ""));
    let mut words = vec![cli.to_string(), "leftovers".into(), quoted(&program.name)];
    words.push("--remove".into());
    if !program.publisher.trim().is_empty() {
        words.push("--publisher".into());
        words.push(quoted(program.publisher.trim()));
    }
    if !program.installed.trim().is_empty() {
        words.push("--installed".into());
        words.push(quoted(program.installed.trim()));
    }
    if let Some(location) = &program.location {
        words.push("--location".into());
        words.push(quoted(&location.to_string_lossy()));
    }
    words.join(" ")
}

/// How a terminal starts FusionPC's command line: by name when its folder is on the PATH (as
/// the installer sets it), else by its full path beside this program, as PowerShell runs one.
pub fn cli_in_terminal() -> String {
    let Some(folder) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
    else {
        return "fusionpc-cli".into();
    };
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            dir.to_string_lossy()
                .trim_end_matches('\\')
                .eq_ignore_ascii_case(folder.to_string_lossy().trim_end_matches('\\'))
        })
    });
    if on_path {
        "fusionpc-cli".into()
    } else {
        format!("& \"{}\"", folder.join("fusionpc-cli.exe").display())
    }
}

/// The review of what `program` left, `None` when nothing was found. `elevated` says whether this
/// window may change the administrators' places; `env` reads where they are; `cli` is how a
/// terminal starts the command line.
pub fn review(
    program: &Program,
    found: &Found,
    elevated: bool,
    env: &dyn Fn(&str) -> Option<String>,
    cli: &str,
) -> Option<Review> {
    if found.is_empty() {
        return None;
    }
    let mut items = Vec::new();
    let mut choices = Vec::new();
    let mut locked = 0;
    for (path, why) in &found.folders {
        if !elevated && leftover::folder_needs_admin(path, env) {
            locked += 1;
            continue;
        }
        choices.push((folder_line(path, *why), !why.check_first()));
        items.push(Item::Folder(path.clone()));
    }
    for issue in &found.keys {
        if !elevated && issue.needs_admin() {
            locked += 1;
            continue;
        }
        choices.push((key_line(issue), leftover::key_is_sure(issue)));
        items.push(Item::Key(issue.clone()));
    }
    for (entry, why) in &found.extensions {
        if !elevated && entry.needs_admin() {
            locked += 1;
            continue;
        }
        choices.push((extension_line(entry, *why), !why.check_first()));
        items.push(Item::Extension(entry.clone()));
    }
    let name = &program.name;
    let mut lines = vec![format!(
        "{name}'s uninstaller has finished. These look like what it left behind. Selected are the ones surely {name}'s; look at the rest first."
    )];
    let mut warning = None;
    if locked > 0 {
        let things = fusionpc_core::describe::plural(locked, "more item", "more items");
        warning = Some(format!(
            "{things} need administrator rights. {}{}",
            fusionpc_win::winget::RUN_AS_ADMIN,
            admin_command(program, cli)
        ));
    }
    for thing in &found.still {
        lines.push(format!(
            "Still there: {thing}. Switch it off on the Startup page."
        ));
    }
    let mut question = Question::new(format!("What {name} left behind"), lines, "Remove selected");
    question.warning = warning;
    question.notes = vec![
        "Folders go to the Recycle Bin. Registry entries are backed up first (Registry page, Put back); extension entries can be put back on the Browser extensions page.".to_string(),
    ];
    if choices.is_empty() {
        // Nothing this window may remove: the dialog only says what is there.
        question.yes = None;
    }
    question.choices = choices;
    Some(Review { question, items })
}

/// What the selected boxes stand for.
pub fn chosen(items: &[Item], picked: &[bool]) -> Chosen {
    let mut chosen = Chosen::default();
    for (item, on) in items.iter().zip(picked) {
        if !on {
            continue;
        }
        match item {
            Item::Folder(path) => chosen.folders.push(path.clone()),
            Item::Key(issue) => chosen.keys.push(issue.clone()),
            Item::Extension(entry) => chosen.extensions.push(entry.clone()),
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use fusionpc_core::extensions::Browser;
    use fusionpc_core::regclean;
    use fusionpc_core::registry::View;

    fn program() -> Program {
        Program {
            name: "Avira Security".into(),
            publisher: "Avira".into(),
            installed: "20261101".into(),
            location: Some(PathBuf::from(r"C:\Program Files\Avira\Security")),
            ..Program::default()
        }
    }

    fn env(name: &str) -> Option<String> {
        (name == "ProgramFiles").then(|| r"C:\Program Files".to_string())
    }

    fn found() -> Found {
        Found {
            folders: vec![
                (
                    PathBuf::from(r"C:\Program Files\Avira\Security"),
                    Why::Location,
                ),
                (
                    PathBuf::from(r"C:\Users\me\AppData\Local\Avira Security"),
                    Why::FullName,
                ),
                (
                    PathBuf::from(r"C:\Users\me\AppData\Local\Avira"),
                    Why::Vendor,
                ),
            ],
            keys: vec![Issue {
                kind: regclean::Kind::LeftoverKey,
                hive: Hive::CurrentUser,
                view: View::Native,
                key: r"Software\Avira Security".into(),
                name: None,
                missing: "Avira Security".into(),
            }],
            extensions: vec![(
                Registration {
                    browser: Browser::Edge,
                    id: "caiblelclndcckfafdaggpephhgfpoip".into(),
                    hive: Hive::LocalMachine,
                    view: View::Wow32,
                    key: r"Software\Microsoft\Edge\Extensions".into(),
                    value: None,
                    source: "https://edge.microsoft.com/extensionwebstorebase/v1/crx".into(),
                    policy: false,
                },
                ExtensionWhy::SameDay,
            )],
            still: Vec::new(),
        }
    }

    #[test]
    fn a_standard_window_offers_only_what_it_may_change_and_gives_the_command_for_the_rest() {
        let review = review(&program(), &found(), false, &env, "fusionpc-cli").expect("found");
        let boxes: Vec<bool> = review.question.choices.iter().map(|(_, on)| *on).collect();
        // The two AppData folders and the HKCU settings; Program Files and HKLM are locked.
        assert_eq!(boxes, [true, false, true]);
        assert_eq!(review.items.len(), 3);
        let warning = review.question.warning.as_deref().expect("a warning");
        assert!(
            warning.starts_with("2 more items need administrator rights."),
            "{warning}"
        );
        assert_eq!(
            fusionpc_win::winget::admin_command(warning),
            Some(
                r#"fusionpc-cli leftovers "Avira Security" --remove --publisher "Avira" --installed "20261101" --location "C:\Program Files\Avira\Security""#
            )
        );
        let picked = chosen(&review.items, &boxes);
        assert_eq!(picked.folders.len(), 1);
        assert_eq!(picked.keys.len(), 1);
        assert!(picked.extensions.is_empty());
    }

    #[test]
    fn an_administrator_window_offers_everything_with_the_unsure_ones_cleared() {
        let review = review(&program(), &found(), true, &env, "fusionpc-cli").expect("found");
        let boxes: Vec<bool> = review.question.choices.iter().map(|(_, on)| *on).collect();
        assert_eq!(boxes, [false, true, false, true, false]);
        assert!(review.question.warning.is_none());
        assert!(super::review(&program(), &Found::default(), true, &env, "x").is_none());
    }
}
