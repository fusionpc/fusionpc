//! Every kind of change FusionPC makes to the PC, in one table: what it is, whether it needs
//! administrator rights, how it is undone, how it reaches the audit log, the command line command
//! that does it, and the test that covers it.
//!
//! The table says what is true of the code, and `tests/actions.rs` holds it to that: every command
//! it names must exist in `fusionpc`, every test must exist, and every FusionPC step and audit word
//! must be one the code really uses. Where something is missing (a change the command line cannot
//! make yet, one covered only by unit tests) the entry says so plainly, so the gaps can be counted
//! instead of hidden.

/// Whether a change needs administrator rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rights {
    Never,
    Always,
    /// For some targets only; the words say which.
    Depends(&'static str),
}

/// How a change is put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undo {
    /// An undo record in `%APPDATA%\FusionPC` (this file) remembers what was there.
    Record(&'static str),
    /// A backup in `%APPDATA%\FusionPC` (this folder) is put back.
    Backup(&'static str),
    /// The same switch, moved back, puts back what was there.
    Switch,
    /// What goes, goes to the Recycle Bin.
    RecycleBin,
    /// It cannot be undone; the words say why, or what to do instead.
    None(&'static str),
}

/// How a change reaches the audit log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audit {
    /// Every registry value written or removed (`registry::SystemRegistry`).
    Registry,
    /// This FusionPC step (`builtin.rs`), run through the allowlisted runner, which logs it.
    Step(&'static str),
    /// The Windows program the runner starts, which logs it.
    Program,
    /// Every file removed (`delete.rs`).
    Files,
    /// A line of its own with this action word.
    Named(&'static str),
}

/// The command line command that makes the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cli {
    Command(&'static [&'static str]),
    /// The command line cannot make it yet; the words say what is missing.
    Missing(&'static str),
}

/// The test that covers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Covered {
    /// An end-to-end test of the command line (`crates/cli/tests`).
    EndToEnd(&'static str),
    /// Only a unit test of the engine, by this name.
    Unit(&'static str),
}

/// One kind of change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Action {
    /// A stable name, `area.what`.
    pub id: &'static str,
    /// What it does, in plain words.
    pub what: &'static str,
    pub rights: Rights,
    pub undo: Undo,
    pub audit: Audit,
    pub cli: Cli,
    pub covered: Covered,
}

const HKLM: &str = "those that change settings for every user (HKEY_LOCAL_MACHINE)";

/// Every kind of change, by area.
pub const ALL: &[Action] = &[
    // Cleaning
    Action {
        id: "clean.rules",
        what: "Remove the files the selected cleanup rules found",
        rights: Rights::Depends("rules for Windows' own folders and other accounts' files"),
        undo: Undo::RecycleBin,
        audit: Audit::Files,
        cli: Cli::Command(&["clean"]),
        covered: Covered::EndToEnd("every_removal_is_in_the_audit_log_and_a_dry_run_adds_nothing"),
    },
    Action {
        id: "clean.duplicates",
        what: "Remove duplicate files, similar pictures, repeated songs or empty folders",
        rights: Rights::Never,
        undo: Undo::RecycleBin,
        audit: Audit::Files,
        cli: Cli::Command(&["duplicates"]),
        covered: Covered::EndToEnd(
            "duplicates_are_listed_with_one_copy_kept_and_nothing_is_removed_without_the_flag",
        ),
    },
    Action {
        id: "files.shred",
        what: "Overwrite a file or folder so it cannot be recovered, then delete it",
        rights: Rights::Depends("files only an administrator may change"),
        undo: Undo::None("that is the point of shredding; the question says so first"),
        audit: Audit::Files,
        cli: Cli::Command(&["shred"]),
        covered: Covered::EndToEnd(
            "shred_overwrites_and_removes_a_file_and_refuses_important_places",
        ),
    },
    Action {
        id: "files.force-delete",
        what: "Delete a file or folder that Windows says is in use",
        rights: Rights::Depends("files only an administrator may change"),
        undo: Undo::None("the file is deleted, not moved to the Recycle Bin"),
        audit: Audit::Files,
        cli: Cli::Command(&["force-delete"]),
        covered: Covered::EndToEnd("force_delete_removes_a_folder_and_honours_exclusions"),
    },
    Action {
        id: "privacy.clear",
        what: "Clear the history lists Windows and Office keep",
        rights: Rights::Never,
        undo: Undo::Backup("privacy-backups"),
        audit: Audit::Registry,
        cli: Cli::Command(&["privacy", "clear"]),
        covered: Covered::EndToEnd(
            "privacy_lists_the_history_items_and_clearing_needs_a_confirmation_and_a_known_name",
        ),
    },
    Action {
        id: "registry.fix",
        what: "Remove dead registry entries",
        rights: Rights::Depends(HKLM),
        undo: Undo::Backup("registry-backups"),
        audit: Audit::Registry,
        cli: Cli::Command(&["registry", "fix"]),
        covered: Covered::EndToEnd("a_registry_scan_reports_and_fixing_needs_a_confirmation"),
    },
    // Programs and apps
    Action {
        id: "programs.uninstall",
        what: "Start a program's own uninstaller, then review what it left",
        rights: Rights::Depends("programs installed for every user"),
        undo: Undo::None("install the program again"),
        audit: Audit::Named("uninstall"),
        cli: Cli::Command(&["uninstall"]),
        covered: Covered::EndToEnd(
            "uninstalling_or_cleaning_up_after_a_program_that_is_not_there_is_an_error_or_nothing",
        ),
    },
    Action {
        id: "programs.leftovers",
        what: "Remove the folders and registry entries an uninstalled program left",
        rights: Rights::Depends("leftovers in Program Files or HKEY_LOCAL_MACHINE"),
        undo: Undo::RecycleBin,
        audit: Audit::Files,
        cli: Cli::Command(&["leftovers"]),
        covered: Covered::EndToEnd(
            "uninstalling_or_cleaning_up_after_a_program_that_is_not_there_is_an_error_or_nothing",
        ),
    },
    Action {
        id: "apps.remove",
        what: "Remove a Windows (Store) app for this account",
        rights: Rights::Never,
        undo: Undo::None("install it again from the Microsoft Store"),
        audit: Audit::Named("remove app"),
        cli: Cli::Command(&["apps", "remove"]),
        covered: Covered::EndToEnd(
            "windows_apps_are_listed_without_powershell_and_never_removed_in_the_sandbox",
        ),
    },
    Action {
        id: "programs.install",
        what: "Install programs from the reviewed catalog through WinGet",
        rights: Rights::Never,
        undo: Undo::None("uninstall it; the install record makes the uninstall complete"),
        audit: Audit::Named("install"),
        cli: Cli::Command(&["install", "run"]),
        covered: Covered::EndToEnd(
            "install_lists_searches_and_dry_runs_only_catalog_programs_and_never_reaches_winget_in_the_sandbox",
        ),
    },
    Action {
        id: "programs.update",
        what: "Update programs to the version WinGet has",
        rights: Rights::Never,
        undo: Undo::None("an older version can be installed again from its maker"),
        audit: Audit::Named("update"),
        cli: Cli::Command(&["updates", "apply"]),
        covered: Covered::EndToEnd("updates_need_a_plain_package_id"),
    },
    // What starts with Windows
    Action {
        id: "startup.switch",
        what: "Switch a program that starts with Windows off or on",
        rights: Rights::Depends("entries for every user"),
        undo: Undo::Switch,
        audit: Audit::Registry,
        cli: Cli::Command(&["startup", "disable"]),
        covered: Covered::EndToEnd("startup_list_runs_and_unknown_items_are_errors"),
    },
    Action {
        id: "startup.remove",
        what: "Remove an entry that starts a program with Windows",
        rights: Rights::Depends("entries for every user"),
        undo: Undo::None("the entry is gone; switch it off instead to keep it"),
        audit: Audit::Registry,
        cli: Cli::Command(&["startup", "remove"]),
        covered: Covered::EndToEnd("startup_list_runs_and_unknown_items_are_errors"),
    },
    Action {
        id: "background.task",
        what: "Switch a scheduled task off or on",
        rights: Rights::Depends("tasks that run for every user"),
        undo: Undo::Switch,
        audit: Audit::Program,
        cli: Cli::Command(&["background", "task"]),
        covered: Covered::EndToEnd("background_commands_never_reach_windows_in_the_sandbox"),
    },
    Action {
        id: "background.service",
        what: "Change how a service starts, or let a suggested one wait",
        rights: Rights::Always,
        undo: Undo::Record("services-undo.json"),
        audit: Audit::Step("service"),
        cli: Cli::Command(&["background", "service"]),
        covered: Covered::EndToEnd("suggested_services_are_listed_and_only_those_can_be_deferred"),
    },
    // Settings
    Action {
        id: "tweaks.switch",
        what: "Switch one optimization on or off",
        rights: Rights::Depends(HKLM),
        undo: Undo::Record("tweaks-undo.json"),
        audit: Audit::Registry,
        cli: Cli::Command(&["tweaks", "on"]),
        covered: Covered::EndToEnd(
            "tweaks_list_groups_the_optimizations_and_unknown_ones_are_refused",
        ),
    },
    Action {
        id: "tweaks.preset",
        what: "Switch on a ready-made set of optimizations (a bundle)",
        rights: Rights::Depends(HKLM),
        undo: Undo::Record("tweaks-undo.json"),
        audit: Audit::Registry,
        cli: Cli::Command(&["tweaks", "preset"]),
        covered: Covered::EndToEnd(
            "tweak_presets_are_listed_and_unknown_ones_are_refused_before_anything_changes",
        ),
    },
    Action {
        id: "power.plan",
        what: "Switch the power plan, add Ultimate Performance, or put the original back",
        rights: Rights::Never,
        undo: Undo::Record("power-undo.json"),
        audit: Audit::Program,
        cli: Cli::Command(&["power", "set"]),
        covered: Covered::EndToEnd(
            "power_commands_never_reach_windows_in_the_sandbox_and_undo_needs_a_record",
        ),
    },
    Action {
        id: "dns.provider",
        what: "Use an encrypted public DNS resolver, or go back to automatic",
        rights: Rights::Always,
        undo: Undo::Record("dns-undo.json"),
        audit: Audit::Step("dns"),
        cli: Cli::Command(&["dns"]),
        covered: Covered::Unit("only_listed_providers_and_automatic_are_allowed"),
    },
    Action {
        id: "reserves.switch",
        what: "Switch the hibernation file or reserved storage off or on",
        rights: Rights::Always,
        undo: Undo::Switch,
        audit: Audit::Step("hibernate"),
        cli: Cli::Command(&["reserves"]),
        covered: Covered::Unit("only_on_and_off_are_allowed"),
    },
    Action {
        id: "contextmenu.switch",
        what: "Hide or show an entry programs add to the right-click menu",
        rights: Rights::Depends("entries for every user"),
        undo: Undo::Switch,
        audit: Audit::Registry,
        cli: Cli::Command(&["context-menu"]),
        covered: Covered::Unit("hiding_and_showing_puts_back_exactly_what_was_there"),
    },
    Action {
        id: "security.protection",
        what: "Switch a protection on Security (firewall, real-time protection, SmartScreen, UAC level and others)",
        rights: Rights::Always,
        undo: Undo::Switch,
        audit: Audit::Step("firewall"),
        cli: Cli::Command(&["security"]),
        covered: Covered::EndToEnd(
            "security_lists_its_switches_refuses_others_asks_for_yes_and_never_reaches_windows_in_the_sandbox",
        ),
    },
    Action {
        id: "security.defender",
        what: "Update Defender's definitions or start a scan",
        rights: Rights::Always,
        undo: Undo::None("nothing to undo: it updates or scans"),
        audit: Audit::Step("defender"),
        cli: Cli::Command(&["security", "defender"]),
        covered: Covered::EndToEnd(
            "security_lists_its_switches_refuses_others_asks_for_yes_and_never_reaches_windows_in_the_sandbox",
        ),
    },
    Action {
        id: "features.switch",
        what: "Switch a Windows feature on or off",
        rights: Rights::Always,
        undo: Undo::Switch,
        audit: Audit::Step("feature"),
        cli: Cli::Command(&["features"]),
        covered: Covered::EndToEnd(
            "features_refuse_what_is_not_listed_and_never_reach_windows_in_the_sandbox",
        ),
    },
    // Drives, devices and repairs
    Action {
        id: "disk.optimize",
        what: "Optimize (trim or defragment) or check a drive",
        rights: Rights::Always,
        undo: Undo::None("nothing to undo: Windows' own optimizer and check"),
        audit: Audit::Program,
        cli: Cli::Command(&["disk", "optimize"]),
        covered: Covered::EndToEnd(
            "disk_list_shows_drives_and_bad_drive_names_never_reach_a_program",
        ),
    },
    Action {
        id: "disk.wipe",
        what: "Overwrite a drive's free space so deleted files cannot be recovered",
        rights: Rights::Always,
        undo: Undo::None("only free space is written; nothing of the person's goes"),
        audit: Audit::Step("wipe-free-space"),
        cli: Cli::Command(&["disk", "wipe"]),
        covered: Covered::EndToEnd(
            "wiping_free_space_needs_a_confirmation_and_never_starts_in_the_sandbox",
        ),
    },
    Action {
        id: "drivers.restore",
        what: "Back up the third-party drivers to a folder, or install them from one",
        rights: Rights::Always,
        undo: Undo::None("a driver installed from a backup stays; Device Manager can roll it back"),
        audit: Audit::Step("drivers"),
        cli: Cli::Command(&["driver-restore"]),
        covered: Covered::EndToEnd(
            "driver_backup_and_restore_refuse_bad_folders_and_never_reach_windows_in_the_sandbox",
        ),
    },
    Action {
        id: "restorepoints.change",
        what: "Make a restore point, remove the oldest, or change their room",
        rights: Rights::Always,
        undo: Undo::None("a removed restore point is gone"),
        audit: Audit::Named("remove restore point"),
        cli: Cli::Command(&["restore-points", "create"]),
        covered: Covered::EndToEnd("restore_points_never_reach_windows_in_the_sandbox"),
    },
    Action {
        id: "repair.run",
        what: "Run a repair: Windows files, Windows Update, the network, the clock",
        rights: Rights::Always,
        undo: Undo::None("repairs put Windows' own files and settings back"),
        audit: Audit::Named("start repair"),
        cli: Cli::Command(&["repair", "run"]),
        covered: Covered::EndToEnd(
            "repairs_are_listed_a_dry_run_only_prints_and_a_real_run_never_reaches_windows_in_the_sandbox",
        ),
    },
    Action {
        id: "schedule.care",
        what: "Set up, run or remove automatic care in Task Scheduler",
        rights: Rights::Depends("care that runs with the highest rights"),
        undo: Undo::None("remove the task to stop it"),
        audit: Audit::Step("care-task"),
        cli: Cli::Command(&["schedule", "set"]),
        covered: Covered::EndToEnd(
            "schedule_commands_check_their_input_and_never_reach_task_scheduler_in_the_sandbox",
        ),
    },
    Action {
        id: "windows.restart",
        what: "Restart Windows when it is waiting for a restart",
        rights: Rights::Never,
        undo: Undo::None("Windows asks programs to close first, and one can refuse"),
        audit: Audit::Named("restart"),
        cli: Cli::Missing("no `fusionpc restart` command; Windows' own `shutdown /r` does it"),
        covered: Covered::Unit("a_pc_with_no_marks_is_not_waiting"),
    },
    Action {
        id: "selfupdate.install",
        what: "Download, check and start FusionPC's own update",
        rights: Rights::Never,
        undo: Undo::None("the previous copy is kept and can be started again"),
        audit: Audit::Named("install update"),
        cli: Cli::Command(&["self-update", "install"]),
        covered: Covered::Unit("a_download_must_match_and_be_signed_and_names_are_plain"),
    },
];

/// The entry with this id.
pub fn find(id: &str) -> Option<&'static Action> {
    ALL.iter().find(|action| action.id == id)
}

impl Rights {
    /// In words, as the guide says it.
    pub fn words(self) -> String {
        match self {
            Rights::Never => "No".to_string(),
            Rights::Always => "Yes".to_string(),
            Rights::Depends(which) => format!("For {which}"),
        }
    }
}

impl Undo {
    /// In words, as the guide says it.
    pub fn words(self) -> String {
        match self {
            Undo::Record(file) => {
                format!("FusionPC remembers what was there ({file}) and puts it back")
            }
            Undo::Backup(folder) => format!("From the backup FusionPC makes first ({folder})"),
            Undo::Switch => "Move the same switch back".to_string(),
            Undo::RecycleBin => "From the Recycle Bin".to_string(),
            Undo::None(why) => format!("Cannot be undone: {why}"),
        }
    }
}

impl Cli {
    /// In words, as the guide says it.
    pub fn words(self) -> String {
        match self {
            Cli::Command(words) => format!("`fusionpc {}`", words.join(" ")),
            Cli::Missing(why) => format!("Not yet ({why})"),
        }
    }
}

/// The table as Markdown, for the guide.
pub fn markdown() -> String {
    let mut out = String::from(
        "## Every change FusionPC can make\n\nEach kind of change, whether it needs administrator rights, and how to undo it. Every one is written to the audit log (Activity).\n\n| Change | Administrator rights | Undo | Command line |\n| --- | --- | --- | --- |\n",
    );
    for action in ALL {
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            action.what,
            action.rights.words(),
            action.undo.words(),
            action.cli.words()
        ));
    }
    out.push('\n');
    out
}
