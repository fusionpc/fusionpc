mod audit_cmd;
mod clean_cmd;
mod doctor_cmd;
mod exclude_cmd;
mod format;
mod rules_cmd;
mod scan_cmd;
mod tools_cmd;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use clean_cmd::{CleanArgs, Exit, Failure};
use exclude_cmd::ExcludeCommand;
use rules_cmd::RulesCommand;
use tools_cmd::{
    AppsCommand, BackgroundCommand, DiskCommand, InstallCommand, KeepArg, PowerCommand,
    PrivacyCommand, RegistryCommand, RepairCommand, RestorePointCommand, ScheduleCommand,
    StartupCommand, TweakCommand, UpdatesCommand,
};

#[derive(Parser)]
#[command(
    name = "fusionpc-cli",
    version,
    about = "Your PC's fusion reactor: it keeps Windows clean, light and quick, and you can undo anything. Scan first, review, then apply."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Look for reclaimable files. Read-only: nothing is deleted.
    Scan {
        /// Path to a cleanup catalog file (default: the one built into FusionPC).
        #[arg(long)]
        catalog: Option<PathBuf>,
        /// Print the full report as JSON.
        #[arg(long)]
        json: bool,
        /// List the files in each rule, not just totals.
        #[arg(long, short)]
        verbose: bool,
    },
    /// Review, confirm, then delete. Use --dry-run to preview without deleting.
    Clean(CleanArgs),
    /// What uses the disk: the biggest folders and files under a folder.
    Space {
        /// The folder to look at (default: your user folder).
        path: Option<PathBuf>,
        /// How many rows to show.
        #[arg(long, default_value_t = 15)]
        top: usize,
        /// In the list of largest files, only those at least this many KB.
        #[arg(long, value_name = "KB", default_value_t = 0)]
        min_file_kb: u64,
        /// In the list of largest files, only those not changed for over a year.
        #[arg(long)]
        not_changed_for_a_year: bool,
        #[arg(long)]
        json: bool,
    },
    /// Find files with identical contents.
    Duplicates {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Ignore files smaller than this many KB.
        #[arg(long, default_value_t = 1024)]
        min_size_kb: u64,
        /// Send the copies you are not keeping to the Recycle Bin.
        #[arg(long)]
        remove: bool,
        /// Which copy of each group to keep.
        #[arg(long, value_enum, default_value_t = KeepArg::First)]
        keep: KeepArg,
        /// Prefer the copy inside this folder (repeat for several).
        #[arg(long = "protect", value_name = "FOLDER")]
        protect: Vec<PathBuf>,
        /// Look for pictures that look alike (resized or re-saved copies) instead of identical files.
        #[arg(long, conflicts_with_all = ["music", "empty_folders"])]
        similar: bool,
        /// With --similar: how different two pictures may be, 0 to 20 (default 5).
        #[arg(long, default_value_t = 5, requires = "similar")]
        distance: u32,
        /// Look for the same song stored twice (matched by artist, title and length in the tags).
        #[arg(long, conflicts_with_all = ["similar", "empty_folders"])]
        music: bool,
        /// With --music: songs whose lengths differ by more than this many seconds are different
        /// versions.
        #[arg(long, default_value_t = 3, requires = "music")]
        seconds: u32,
        /// Look for empty folders instead of duplicate files.
        #[arg(long, conflicts_with_all = ["similar", "music"])]
        empty_folders: bool,
        /// Save the results as a CSV file you can open in a spreadsheet.
        #[arg(long, value_name = "FILE")]
        export: Option<PathBuf>,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Programs that start with Windows.
    #[command(subcommand)]
    Startup(StartupCommand),
    /// Installed programs.
    Programs {
        #[arg(long)]
        json: bool,
        /// List the uninstallers FusionPC started, newest first, instead of the programs.
        #[arg(long)]
        log: bool,
    },
    /// Start a program's own uninstaller.
    Uninstall {
        name: String,
        /// Use the program's quiet uninstall if it has one.
        #[arg(long)]
        quiet: bool,
        #[arg(long)]
        force: bool,
    },
    /// What an uninstalled program left behind: folders, registry settings and browser
    /// extension entries.
    Leftovers {
        name: String,
        /// Remove what is surely the program's: folders to the Recycle Bin, registry entries
        /// after a backup, extension entries after keeping a copy.
        #[arg(long)]
        remove: bool,
        #[arg(long)]
        force: bool,
        /// Its publisher, as its uninstall entry said (finds its vendor's folders and settings).
        #[arg(long)]
        publisher: Option<String>,
        /// The day it was installed, YYYYMMDD (finds the browser extensions added that day).
        #[arg(long)]
        installed: Option<String>,
        /// The folder it was installed to.
        #[arg(long)]
        location: Option<PathBuf>,
    },
    /// Dead registry entries, with a backup before any change.
    #[command(subcommand)]
    Registry(RegistryCommand),
    /// What each part of FusionPC does, what it never does, and how to undo it.
    Guide {
        /// A topic (like `registry`); leave out to list them.
        topic: Option<String>,
    },
    /// Cleaning rules you write yourself.
    #[command(subcommand)]
    Rules(RulesCommand),
    /// Clear the history lists Windows and Office keep (Run box, searches, recent files) and the clipboard.
    #[command(subcommand)]
    Privacy(PrivacyCommand),
    /// Drive tools: optimize (defrag or trim) and wipe free space.
    #[command(subcommand)]
    Disk(DiskCommand),
    /// Installed drivers and how old they are.
    Drivers {
        /// Show every driver, not just the old ones.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
        /// Save the full report (every driver, hardware IDs, signers, devices with problems) as a
        /// Markdown file.
        #[arg(long, value_name = "FILE")]
        export: Option<PathBuf>,
    },
    /// Copy the installed third-party drivers into a folder (needs administrator rights).
    DriverBackup { folder: PathBuf },
    /// Install the drivers from a folder made by `driver-backup` (needs administrator rights).
    DriverRestore {
        folder: PathBuf,
        #[arg(long)]
        force: bool,
    },
    /// What on this PC is old, full or overdue.
    Health {
        #[arg(long)]
        json: bool,
        /// Also check driver ages (takes a few seconds).
        #[arg(long)]
        drivers: bool,
        /// Also check Windows Security, the firewall and the disks' own health reports. This also
        /// reads how long Windows takes to start.
        #[arg(long)]
        security: bool,
        /// Save the report as a Markdown file you can keep or send to someone who is helping.
        #[arg(long, value_name = "FILE")]
        export: Option<PathBuf>,
    },
    /// The health score the app's Overview shows: 100 minus points for what needs attention, by
    /// area (Speed, Space, Security, Privacy, Up to date). Reads only; the full run takes a few
    /// seconds and more on a PC full of junk.
    Score {
        #[arg(long)]
        json: bool,
        /// Skip the slow readings (the junk scan, the Health check, the start-up log); their
        /// parts show as not measured.
        #[arg(long)]
        quick: bool,
    },
    /// What the app's Ignite would do (remove the selected junk, stop the slow startup apps, use a
    /// faster power plan), each with how to put it back. Shows the list; `--yes` does it.
    Ignite {
        #[arg(long)]
        yes: bool,
        /// What the last ignition did, and the PC before and after it.
        #[arg(long, conflicts_with = "put_back")]
        last: bool,
        /// Put the last ignition back (startup apps, power plan, services); shows what it would
        /// do, `--yes` does it.
        #[arg(long)]
        put_back: bool,
    },
    /// Windows version and processor.
    System {
        #[arg(long)]
        json: bool,
    },
    /// Small reversible optimizations.
    #[command(subcommand)]
    Tweaks(TweakCommand),
    /// Paths FusionPC never scans or cleans, saved between runs and shared with the app.
    #[command(subcommand)]
    Exclude(ExcludeCommand),
    /// Overwrite a file (or every file in a folder) so it cannot be recovered, then delete it.
    Shred {
        path: PathBuf,
        /// How many times to overwrite (1 to 7).
        #[arg(long, default_value_t = 3)]
        passes: u8,
        #[arg(long)]
        force: bool,
    },
    /// Delete a file or folder that Windows says is in use; shows which programs hold it.
    ForceDelete {
        path: PathBuf,
        /// If it is in use, have Windows remove it the next time it starts (needs administrator rights).
        #[arg(long)]
        at_restart: bool,
        #[arg(long)]
        force: bool,
    },
    /// System Restore points: list, create, remove the oldest.
    #[command(subcommand)]
    RestorePoints(RestorePointCommand),
    /// Repairs for when something is not working: Windows files, Windows Update, network, clock,
    /// WinGet.
    #[command(subcommand)]
    Repair(RepairCommand),
    /// Windows (Store) apps that came with Windows: list them and remove the safe ones.
    #[command(subcommand)]
    Apps(AppsCommand),
    /// Scheduled tasks and services that start with Windows.
    #[command(subcommand)]
    Background(BackgroundCommand),
    /// Check this program's own surroundings: Windows tools, saved files, rights. Changes nothing.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// The version, and the version of the `--json` output format.
    Version {
        #[arg(long)]
        json: bool,
    },
    /// Print a PowerShell completion script for fusionpc.
    Completions {
        /// The shell (only `powershell`).
        shell: String,
    },
    /// Clean now the way scheduled care does: the saved rules, or the default ones, with no
    /// questions asked. This is what the scheduled task runs.
    Care,
    /// Run `fusionpc-cli care` on a schedule through Windows Task Scheduler.
    #[command(subcommand)]
    Schedule(ScheduleCommand),
    /// How long Windows takes to start, and what slows it down (from Windows' own log).
    Boot {
        #[arg(long)]
        json: bool,
    },
    /// What FusionPC changed or ran on this PC, from its audit log: list it or export it.
    #[command(subcommand)]
    Audit(audit_cmd::AuditCommand),
    /// What past cleaning runs freed (kept on this PC only).
    History {
        #[arg(long)]
        json: bool,
        /// Delete the history.
        #[arg(long)]
        clear: bool,
        #[arg(long)]
        force: bool,
    },
    /// Power plans: list them, switch, and put the original back.
    #[command(subcommand)]
    Power(PowerCommand),
    /// Programs with a newer version, updated through Windows Package Manager (winget).
    #[command(subcommand)]
    Updates(UpdatesCommand),
    /// Safer DNS: show what this PC uses, switch to an encrypted public resolver
    /// (`use cloudflare|quad9|google`), or put it back (`automatic`); switching needs administrator
    /// rights. `speed` times each from this PC (a few lookups each, nothing changed).
    Dns { words: Vec<String> },
    /// Windows features from FusionPC's reviewed list (.NET 3.5, Windows Sandbox, Hyper-V and others):
    /// list them (no words), or `on ID` / `off ID`. Both need administrator rights.
    Features {
        words: Vec<String>,
        /// The list as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Windows Security's protections: with no words, the switches it takes; otherwise one of them,
    /// like `defender pua on` or `firewall on 7`. Needs administrator rights; what leaves the PC open
    /// also needs --yes.
    Security {
        words: Vec<String>,
        /// Go ahead with a switch that leaves the PC open.
        #[arg(long)]
        yes: bool,
    },
    /// Space Windows keeps for itself: show the hibernation file and reserved storage, or switch one
    /// (`hibernation on|off`, `reserved-storage on|off`). Switching needs administrator rights.
    Reserves { words: Vec<String> },
    /// iPhone and iPad backups kept on this PC: the device, the last backup's day, the size and
    /// the folder. Read-only; FusionPC never deletes them.
    DeviceBackups,
    /// The entries programs add to the right-click menu: list them (no words), or
    /// `hide NAME` / `show NAME` (the name or id the list shows). Machine-wide entries need
    /// administrator rights.
    ContextMenu { words: Vec<String> },
    /// A Defender scan the app starts and leaves running (not for people).
    #[command(hide = true)]
    DefenderScan { kind: String },
    /// The WinGet helper an elevated FusionPC starts at normal rights (not for people).
    #[command(hide = true)]
    WingetCall {
        op: String,
        id: Option<String>,
        /// For `upgrade`: exactly this version, never a newer one.
        #[arg(long)]
        version: Option<String>,
        /// With `--version`: from this catalog.
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        out: PathBuf,
    },
    /// FusionPC's own updates: check the release feed, download and check the installer, start it.
    #[command(subcommand)]
    SelfUpdate(tools_cmd::SelfUpdateCommand),
    /// Install programs from FusionPC's reviewed list, through winget only.
    #[command(subcommand)]
    Install(InstallCommand),
    /// Extensions installed in Chrome, Edge, Brave and Firefox (read-only).
    Extensions {
        #[arg(long)]
        json: bool,
    },
    /// Extensions other programs registered for a browser in the registry; remove one a removed
    /// program left behind (a copy is kept) and put it back.
    #[command(subcommand)]
    ExtensionEntries(tools_cmd::ExtensionEntriesCommand),
}

/// Exit codes: 0 success, 1 an error or items that could not be cleaned, 2 a refused request.
fn main() -> ExitCode {
    // Everything this run changes goes to the audit log.
    // Tests set FUSIONPC_NO_EVENTS so they never write to the real Application log.
    fusionpc_core::audit::enable(std::env::var_os("FUSIONPC_NO_EVENTS").is_none());
    // And FUSIONPC_SANDBOX so they never see or put back the PC's machine-wide backups, which are
    // found through Windows, not the folders a test swaps (it can only hide them).
    if std::env::var_os("FUSIONPC_SANDBOX").is_some() {
        fusionpc_core::regclean::hide_machine_data();
    }
    if fusionpc_win::is_elevated() == Some(true) {
        let _ =
            fusionpc_core::audit::register_event_source(&fusionpc_core::registry::SystemRegistry);
    }
    match Cli::parse().command {
        Command::Scan {
            catalog,
            json,
            verbose,
        } => match scan_cmd::run(catalog.as_deref(), json, verbose) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("fusionpc: {message}");
                ExitCode::FAILURE
            }
        },
        Command::Space {
            path,
            top,
            min_file_kb,
            not_changed_for_a_year,
            json,
        } => report(tools_cmd::space(
            path.as_deref(),
            top,
            min_file_kb,
            not_changed_for_a_year,
            json,
        )),
        Command::Duplicates {
            paths,
            min_size_kb,
            remove,
            keep,
            protect,
            similar,
            distance,
            music,
            seconds,
            empty_folders,
            export,
            force,
            json,
        } => report(if similar {
            tools_cmd::similar(
                &paths,
                min_size_kb,
                distance,
                remove,
                force,
                json,
                export.as_deref(),
            )
        } else if music {
            tools_cmd::music(&paths, seconds, remove, force, json, export.as_deref())
        } else if empty_folders {
            tools_cmd::empty_folders(&paths, remove, force, json, export.as_deref())
        } else {
            tools_cmd::duplicates(
                &paths,
                min_size_kb,
                remove,
                keep,
                &protect,
                force,
                json,
                export.as_deref(),
            )
        }),
        Command::Startup(command) => report(tools_cmd::startup(&command)),
        Command::DriverBackup { folder } => report(tools_cmd::driver_backup(&folder)),
        Command::DriverRestore { folder, force } => {
            report(tools_cmd::driver_restore(&folder, force))
        }
        Command::Drivers { all, json, export } => {
            report(tools_cmd::drivers(all, json, export.as_deref()))
        }
        Command::Health {
            json,
            drivers,
            security,
            export,
        } => report(tools_cmd::health(
            json,
            drivers,
            security,
            export.as_deref(),
        )),
        Command::Score { json, quick } => report(tools_cmd::score(json, quick)),
        Command::Ignite {
            yes,
            last,
            put_back,
        } => report(if last {
            tools_cmd::last_ignition()
        } else if put_back {
            tools_cmd::put_back_ignition(yes)
        } else {
            tools_cmd::ignite(yes)
        }),
        Command::System { json } => report(tools_cmd::about_system(json)),
        Command::Tweaks(command) => report(tools_cmd::tweaks(&command)),
        Command::Programs { json, log } => report(tools_cmd::programs(json, log)),
        Command::Uninstall { name, quiet, force } => {
            report(tools_cmd::uninstall_program(&name, quiet, force))
        }
        Command::Leftovers {
            name,
            remove,
            force,
            publisher,
            installed,
            location,
        } => {
            let program = fusionpc_core::uninstall::Program {
                name,
                publisher: publisher.unwrap_or_default(),
                installed: installed.unwrap_or_default(),
                location,
                ..Default::default()
            };
            report(tools_cmd::leftovers(&program, remove, force))
        }
        Command::Guide { topic } => report(tools_cmd::guide(topic.as_deref())),
        Command::Rules(command) => report(rules_cmd::run(&command)),
        Command::Privacy(command) => report(tools_cmd::privacy(&command)),
        Command::Registry(command) => report(tools_cmd::registry(&command)),
        Command::Disk(command) => report(tools_cmd::disk(&command)),
        Command::Shred {
            path,
            passes,
            force,
        } => report(tools_cmd::shred(&path, passes, force)),
        Command::ForceDelete {
            path,
            at_restart,
            force,
        } => report(tools_cmd::force_delete(&path, at_restart, force)),
        Command::RestorePoints(command) => report(tools_cmd::restore_points(&command)),
        Command::Repair(command) => report(tools_cmd::repair(&command)),
        Command::Apps(command) => report(tools_cmd::apps(&command)),
        Command::Background(command) => report(tools_cmd::background(&command)),
        Command::Doctor { json } => report(doctor_cmd::doctor(json)),
        Command::Version { json } => report(doctor_cmd::version(json)),
        Command::Completions { shell } => report(doctor_cmd::completions(&shell)),
        Command::Boot { json } => report(tools_cmd::boot(json)),
        Command::Care => match tools_cmd::care() {
            Ok(Exit::Success) => ExitCode::SUCCESS,
            Ok(Exit::SomeFailed) => ExitCode::FAILURE,
            Err(Failure::Usage(message)) => {
                eprintln!("fusionpc: {message}");
                ExitCode::from(2)
            }
            Err(Failure::Error(message)) => {
                eprintln!("fusionpc: {message}");
                ExitCode::FAILURE
            }
        },
        Command::Schedule(command) => report(tools_cmd::schedule(&command)),
        Command::Audit(command) => report(audit_cmd::run(&command)),
        Command::History { json, clear, force } => report(tools_cmd::history(json, clear, force)),
        Command::Power(command) => report(tools_cmd::power(&command)),
        Command::Updates(command) => report(tools_cmd::updates(&command)),
        Command::Install(command) => report(tools_cmd::install(&command)),
        Command::SelfUpdate(command) => report(tools_cmd::self_update(&command)),
        Command::Dns { words } => report(tools_cmd::dns(&words)),
        Command::Features { words, json } => report(tools_cmd::features(&words, json)),
        Command::Security { words, yes } => report(tools_cmd::security(&words, yes)),
        Command::Reserves { words } => report(tools_cmd::reserves(&words)),
        Command::DeviceBackups => report(tools_cmd::device_backups()),
        Command::ContextMenu { words } => report(tools_cmd::context_menu(&words)),
        Command::DefenderScan { kind } => report(tools_cmd::defender_scan(&kind)),
        Command::WingetCall {
            op,
            id,
            version,
            source,
            out,
        } => {
            let to = version
                .as_deref()
                .map(|version| (version, source.as_deref().unwrap_or("")));
            report(
                fusionpc_core::winget::answer_call(&op, id.as_deref(), to, &out)
                    .map_err(|e| e.to_string()),
            )
        }
        Command::Extensions { json } => report(tools_cmd::extensions(json)),
        Command::ExtensionEntries(command) => report(tools_cmd::extension_entries(&command)),
        Command::Exclude(command) => match exclude_cmd::run(&command) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("fusionpc: {message}");
                ExitCode::FAILURE
            }
        },
        Command::Clean(args) => match clean_cmd::run(&args) {
            Ok(Exit::Success) => ExitCode::SUCCESS,
            Ok(Exit::SomeFailed) => ExitCode::FAILURE,
            Err(Failure::Usage(message)) => {
                eprintln!("fusionpc: {message}");
                ExitCode::from(2)
            }
            Err(Failure::Error(message)) => {
                eprintln!("fusionpc: {message}");
                ExitCode::FAILURE
            }
        },
    }
}

/// Prints a tool's error and turns the result into an exit code.
fn report(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("fusionpc: {message}");
            ExitCode::FAILURE
        }
    }
}
