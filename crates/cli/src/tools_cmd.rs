//! The utility tools on the command line: space, duplicates, startup, programs, registry, disk.
//!
//! Every command that changes something shows what it will do and asks `[y/N]` first, unless
//! `--force` is given; without a terminal and without `--force` it refuses.

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use clap::Subcommand;
use fusionpc_core::duplicates::{self, Options as DuplicateOptions};
use fusionpc_core::optimize::{self, Action};
use fusionpc_core::process::SystemRunner;
use fusionpc_core::registry::SystemRegistry;
use fusionpc_core::similar;
use fusionpc_core::{
    apps as store_apps, background as bg, files, regclean, restorepoints, space, startup,
    system_env, uninstall,
};

use crate::clean_cmd::confirm;
use crate::exclude_cmd;
use crate::format::{human, plural};

// ----- space -----

pub fn space(
    path: Option<&Path>,
    top: usize,
    min_file_kb: u64,
    stale_only: bool,
    json: bool,
) -> Result<(), String> {
    let root = match path {
        Some(p) => p.to_path_buf(),
        None => std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .ok_or("give a folder to look at, for example `fusionpc-cli space C:\\Users`")?,
    };
    let report = space::analyze(&root, &AtomicBool::new(false), None);
    if json {
        return print_json(&report);
    }
    println!(
        "{}  ({} in {})",
        root.display(),
        human(report.total),
        plural(report.files as usize, "file", "files")
    );
    for entry in report.entries.iter().take(top) {
        let kind = if entry.is_dir { "folder" } else { "file  " };
        println!("{:>10}  {kind}  {}", human(entry.size), entry.name);
    }
    if report.entries.len() > top {
        println!("            ... and {} more", report.entries.len() - top);
    }
    if !report.kinds.is_empty() {
        println!("\nBy kind of file:");
        for k in &report.kinds {
            println!(
                "{:>10}  {} ({})",
                human(k.bytes),
                k.kind.label(),
                plural(k.files as usize, "file", "files")
            );
        }
    }
    if report.stale_files > 0 {
        println!(
            "\n{} in {} not changed for over a year.",
            human(report.stale_bytes),
            plural(report.stale_files as usize, "file", "files")
        );
    }
    println!("\nLargest files:");
    let now = SystemTime::now();
    let files: Vec<_> = report
        .largest
        .iter()
        .filter(|f| f.size >= min_file_kb.saturating_mul(1024) && (!stale_only || f.is_stale(now)))
        .take(top)
        .collect();
    if files.is_empty() {
        println!("  No files match.");
    }
    for file in files {
        println!("{:>10}  {}", human(file.size), file.path.display());
    }
    if report.unreadable > 0 {
        println!(
            "\n{} could not be read (try an administrator terminal).",
            plural(report.unreadable as usize, "folder", "folders")
        );
    }
    Ok(())
}

// ----- duplicates -----

/// Which copy of each group of duplicates to keep.
#[derive(Clone, Copy, clap::ValueEnum)]
pub enum KeepArg {
    /// The first one listed.
    First,
    /// The most recently changed.
    Newest,
    /// The least recently changed.
    Oldest,
    /// The one with the shortest path.
    Shortest,
}

impl From<KeepArg> for duplicates::KeepRule {
    fn from(arg: KeepArg) -> Self {
        match arg {
            KeepArg::First => duplicates::KeepRule::First,
            KeepArg::Newest => duplicates::KeepRule::Newest,
            KeepArg::Oldest => duplicates::KeepRule::Oldest,
            KeepArg::Shortest => duplicates::KeepRule::ShortestPath,
        }
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

// One parameter per command-line flag, passed straight through from `main`.
#[allow(clippy::too_many_arguments)]
pub fn duplicates(
    paths: &[PathBuf],
    min_size_kb: u64,
    remove: bool,
    keep: KeepArg,
    protect: &[PathBuf],
    force: bool,
    json: bool,
    export: Option<&Path>,
) -> Result<(), String> {
    if paths.is_empty() {
        return Err("give at least one folder to search".to_string());
    }
    let off_limits = search_off_limits()?;
    let report = duplicates::find(
        paths,
        &DuplicateOptions {
            min_size: min_size_kb.saturating_mul(1024),
            off_limits: &off_limits,
        },
        &AtomicBool::new(false),
        None,
    );
    if json {
        return print_json(&report);
    }
    if report.groups.is_empty() {
        println!(
            "No duplicates found among {}.",
            plural(report.files_checked as usize, "file", "files")
        );
        return Ok(());
    }
    let rule = duplicates::KeepRule::from(keep);
    let kept: Vec<usize> = report
        .groups
        .iter()
        .map(|g| duplicates::choose(&g.files, rule, protect, &modified))
        .collect();
    if let Some(file) = export {
        save_csv(file, &duplicates::csv(&report.groups, &kept))?;
        if !remove {
            return Ok(());
        }
    }
    for (group, kept) in report.groups.iter().zip(&kept) {
        println!(
            "\n{} each, {} copies:",
            human(group.size),
            group.files.len()
        );
        for (index, file) in group.files.iter().enumerate() {
            let mark = if index == *kept { "keep  " } else { "extra " };
            println!("  {mark} {}", file.display());
        }
    }
    println!(
        "\n{} could be freed by removing the extra copies ({} in {} groups).",
        human(report.wasted()),
        plural(
            report.groups.iter().map(|g| g.files.len() - 1).sum(),
            "copy",
            "copies"
        ),
        report.groups.len()
    );
    if !remove {
        println!("Run again with --remove to send the extra copies to the Recycle Bin.");
        return Ok(());
    }
    ask(
        force,
        &format!(
            "\nSend the extra copies ({}) to the Recycle Bin?",
            human(report.wasted())
        ),
    )?;
    let recycle = |p: &Path| fusionpc_core::audit::recycle(p);
    let (mut removed, mut failed) = (0usize, 0usize);
    for (group, kept) in report.groups.iter().zip(&kept) {
        let Some(keep) = group.files.get(*kept) else {
            continue;
        };
        let extras: Vec<PathBuf> = group
            .files
            .iter()
            .enumerate()
            .filter(|(i, _)| i != kept)
            .map(|(_, f)| f.clone())
            .collect();
        for (path, status) in duplicates::remove(keep, &extras, &recycle) {
            match status {
                duplicates::RemoveStatus::Removed => removed += 1,
                other => {
                    failed += 1;
                    eprintln!("  not removed: {} ({other:?})", path.display());
                }
            }
        }
    }
    println!(
        "Moved {} to the Recycle Bin; {failed} not removed.",
        plural(removed, "file", "files")
    );
    Ok(())
}

/// Folders that are never searched: the user's exclusions plus Windows, program folders,
/// `AppData` and tool folders ([`fusionpc_core::paths::never_searched`]).
fn search_off_limits() -> Result<Vec<PathBuf>, String> {
    let mut off_limits = exclude_cmd::saved()?;
    off_limits.extend(fusionpc_core::paths::never_searched(&system_env));
    Ok(off_limits)
}

/// Writes a CSV results file and says so.
fn save_csv(file: &Path, text: &str) -> Result<(), String> {
    std::fs::write(file, text).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    println!("Saved the results to {}.", file.display());
    Ok(())
}

/// The same song stored twice. The better copy (higher bitrate, then bigger) is the one kept.
pub fn music(
    paths: &[PathBuf],
    seconds_apart: u32,
    remove: bool,
    force: bool,
    json: bool,
    export: Option<&Path>,
) -> Result<(), String> {
    if paths.is_empty() {
        return Err("give at least one folder to search".to_string());
    }
    let off_limits = search_off_limits()?;
    let report = fusionpc_core::music::find(
        paths,
        &fusionpc_core::music::Options {
            seconds_apart,
            off_limits: &off_limits,
        },
        &AtomicBool::new(false),
        None,
    );
    if json {
        return print_json(&report);
    }
    if let Some(file) = export {
        save_csv(file, &fusionpc_core::music::csv(&report.groups))?;
        if !remove {
            return Ok(());
        }
    }
    if report.groups.is_empty() {
        println!(
            "No song stored twice among {} ({} had no artist and title to compare).",
            plural(report.songs_checked as usize, "music file", "music files"),
            report.untagged
        );
        return Ok(());
    }
    for group in &report.groups {
        let first = &group.songs[0];
        println!("\n{} - {}:", first.artist, first.title);
        for (index, song) in group.songs.iter().enumerate() {
            let mark = if index == 0 { "keep  " } else { "extra " };
            println!(
                "  {mark} {}  ({} s, {} kbps, {})",
                song.path.display(),
                song.seconds,
                song.kbps,
                human(song.size)
            );
        }
    }
    println!(
        "\n{} could be freed by removing the extra copies ({} groups). Songs are matched by their tags and length; listen before you remove.",
        human(report.wasted()),
        report.groups.len()
    );
    if !remove {
        println!("Run again with --remove to send the extra copies to the Recycle Bin.");
        return Ok(());
    }
    ask(
        force,
        &format!(
            "\nSend the extra copies ({}) to the Recycle Bin?",
            human(report.wasted())
        ),
    )?;
    let recycle = |p: &Path| fusionpc_core::audit::recycle(p);
    let (mut removed, mut failed) = (0usize, 0usize);
    for group in &report.groups {
        let Some((keep, extras)) = group.songs.split_first() else {
            continue;
        };
        for (path, status) in fusionpc_core::music::remove(keep, extras, &recycle) {
            match status {
                duplicates::RemoveStatus::Removed => removed += 1,
                other => {
                    failed += 1;
                    eprintln!("  not removed: {} ({other:?})", path.display());
                }
            }
        }
    }
    println!(
        "Moved {} to the Recycle Bin; {failed} not removed.",
        plural(removed, "song", "songs")
    );
    Ok(())
}

/// Empty folders.
pub fn empty_folders(
    paths: &[PathBuf],
    remove: bool,
    force: bool,
    json: bool,
    export: Option<&Path>,
) -> Result<(), String> {
    if paths.is_empty() {
        return Err("give at least one folder to search".to_string());
    }
    let mut off_limits = search_off_limits()?;
    off_limits.extend(fusionpc_core::emptyfolders::app_data_folders(&system_env));
    let report = fusionpc_core::emptyfolders::find(
        paths,
        &fusionpc_core::emptyfolders::Options {
            off_limits: &off_limits,
        },
        &AtomicBool::new(false),
    );
    if json {
        return print_json(&report);
    }
    if let Some(file) = export {
        let mut text = duplicates::csv_line(&["path".to_string()]);
        for folder in &report.folders {
            text.push_str(&duplicates::csv_line(&[folder
                .to_string_lossy()
                .into_owned()]));
        }
        save_csv(file, &text)?;
        if !remove {
            return Ok(());
        }
    }
    if report.folders.is_empty() {
        println!(
            "No empty folders among {}.",
            plural(report.folders_checked as usize, "folder", "folders")
        );
        return Ok(());
    }
    for folder in &report.folders {
        println!("{}", folder.display());
    }
    println!(
        "\n{} nothing.",
        plural(
            report.folders.len(),
            "empty folder that holds",
            "empty folders that hold"
        )
    );
    if !remove {
        println!("Run again with --remove to send them to the Recycle Bin.");
        return Ok(());
    }
    ask(
        force,
        &format!(
            "\nSend {} to the Recycle Bin?",
            plural(report.folders.len(), "empty folder", "empty folders")
        ),
    )?;
    let recycle = |p: &Path| fusionpc_core::audit::recycle(p);
    let (mut removed, mut failed) = (0usize, 0usize);
    for (path, status) in fusionpc_core::emptyfolders::remove(&report.folders, &recycle) {
        match status {
            duplicates::RemoveStatus::Removed => removed += 1,
            other => {
                failed += 1;
                eprintln!("  not removed: {} ({other:?})", path.display());
            }
        }
    }
    println!(
        "Moved {} to the Recycle Bin; {failed} not removed.",
        plural(removed, "folder", "folders")
    );
    Ok(())
}

/// Pictures that look alike. The biggest picture in each group is the one kept.
pub fn similar(
    paths: &[PathBuf],
    min_size_kb: u64,
    distance: u32,
    remove: bool,
    force: bool,
    json: bool,
    export: Option<&Path>,
) -> Result<(), String> {
    if paths.is_empty() {
        return Err("give at least one folder to search".to_string());
    }
    if distance > 20 {
        return Err("--distance must be between 0 and 20".to_string());
    }
    let off_limits = search_off_limits()?;
    let report = similar::find(
        paths,
        &similar::Options {
            min_size: min_size_kb.saturating_mul(1024),
            max_distance: distance,
            off_limits: &off_limits,
        },
        &AtomicBool::new(false),
        None,
    );
    if json {
        return print_json(&report);
    }
    if report.groups.is_empty() {
        println!(
            "No similar pictures found among {}.",
            plural(report.pictures_checked as usize, "picture", "pictures")
        );
        return Ok(());
    }
    if let Some(file) = export {
        save_csv(file, &similar::csv(&report.groups))?;
        if !remove {
            return Ok(());
        }
    }
    for group in &report.groups {
        println!("\n{} similar pictures:", group.pictures.len());
        for (index, picture) in group.pictures.iter().enumerate() {
            let mark = if index == 0 { "keep  " } else { "extra " };
            println!(
                "  {mark} {}  ({}x{}, {})",
                picture.path.display(),
                picture.width,
                picture.height,
                human(picture.size)
            );
        }
    }
    if report.truncated {
        println!("\nOnly the first part of a very large collection was compared.");
    }
    println!(
        "\n{} could be freed by removing the extra pictures ({} groups). Look at them first: \"similar\" is not \"the same\".",
        human(report.wasted()),
        report.groups.len()
    );
    if !remove {
        println!("Run again with --remove to send the extra pictures to the Recycle Bin.");
        return Ok(());
    }
    ask(
        force,
        &format!(
            "\nSend the extra pictures ({}) to the Recycle Bin?",
            human(report.wasted())
        ),
    )?;
    let recycle = |p: &Path| fusionpc_core::audit::recycle(p);
    let (mut removed, mut failed) = (0usize, 0usize);
    for group in &report.groups {
        let Some((keep, extras)) = group.pictures.split_first() else {
            continue;
        };
        for (path, status) in similar::remove(keep, extras, &recycle) {
            match status {
                duplicates::RemoveStatus::Removed => removed += 1,
                other => {
                    failed += 1;
                    eprintln!("  not removed: {} ({other:?})", path.display());
                }
            }
        }
    }
    println!(
        "Moved {} to the Recycle Bin; {failed} not removed.",
        plural(removed, "picture", "pictures")
    );
    Ok(())
}

// ----- startup -----

#[derive(Subcommand)]
pub enum StartupCommand {
    /// List what starts with Windows.
    List,
    /// Stop an item from starting (it is kept, and can be switched back on).
    Disable { name: String },
    /// Let a switched-off item start again.
    Enable { name: String },
    /// Delete a registry startup item; a copy is kept so `put-back` can restore it.
    Remove {
        name: String,
        #[arg(long)]
        force: bool,
    },
    /// List the startup items removed here whose copy is kept.
    Removed,
    /// Put a removed startup item back exactly as it was.
    PutBack {
        name: String,
        #[arg(long)]
        force: bool,
    },
}

pub fn startup(command: &StartupCommand) -> Result<(), String> {
    let reg = SystemRegistry;
    let entries = startup::list(&reg, &system_env);
    let find = |name: &str| -> Result<startup::StartupEntry, String> {
        let matches: Vec<_> = entries
            .iter()
            .filter(|e| e.name.eq_ignore_ascii_case(name))
            .collect();
        match matches.as_slice() {
            [one] => Ok((*one).clone()),
            [] => Err(format!(
                "no startup item named {name:?}; see `fusionpc-cli startup list`"
            )),
            _ => Err(format!(
                "{name:?} exists in several places; switch it off in Settings"
            )),
        }
    };
    match command {
        StartupCommand::List => {
            if entries.is_empty() {
                println!("Nothing starts with Windows.");
            }
            for entry in &entries {
                let state = if entry.enabled { "on " } else { "off" };
                println!(
                    "{state}  {:<28} {}  [{}]",
                    entry.name,
                    entry.command,
                    entry.source.label()
                );
            }
            Ok(())
        }
        StartupCommand::Disable { name } | StartupCommand::Enable { name } => {
            let enable = matches!(command, StartupCommand::Enable { .. });
            let entry = find(name)?;
            startup::set_enabled(&reg, &entry, enable, SystemTime::now()).map_err(|e| {
                if entry.source.needs_admin() {
                    format!("{e} (items for all users need an administrator terminal)")
                } else {
                    e.to_string()
                }
            })?;
            println!(
                "{} {}",
                entry.name,
                if enable {
                    "will start with Windows"
                } else {
                    "will no longer start"
                }
            );
            Ok(())
        }
        StartupCommand::Remove { name, force } => {
            let entry = find(name)?;
            ask(
                *force,
                &format!(
                    "Delete the startup item {} ({})?",
                    entry.name, entry.command
                ),
            )?;
            let file = startup::file_for(entry.source).map_err(|e| e.to_string())?;
            let held = startup::remove_kept(&reg, &entry, &file, std::time::SystemTime::now())
                .map_err(|e| e.to_string())?;
            println!("Removed. It ran: {}", held.as_string().unwrap_or_default());
            println!(
                "A copy is kept: `fusionpc-cli startup put-back {:?}` puts it back.",
                entry.name
            );
            Ok(())
        }
        StartupCommand::Removed => {
            let kept = startup::all_removed();
            if kept.is_empty() {
                println!("No removed startup item is kept.");
            }
            for (removed, _) in &kept {
                println!(
                    "{:<28} {}  [{}]",
                    removed.entry.name,
                    removed.entry.command,
                    removed.entry.source.label()
                );
            }
            Ok(())
        }
        StartupCommand::PutBack { name, force } => {
            let kept = startup::all_removed();
            let matches: Vec<_> = kept
                .iter()
                .filter(|(r, _)| r.entry.name.eq_ignore_ascii_case(name))
                .collect();
            let (removed, file) = match matches.as_slice() {
                [one] => *one,
                [] => {
                    return Err(format!(
                        "no removed startup item named {name:?} is kept; see `fusionpc-cli startup removed`"
                    ));
                }
                _ => {
                    return Err(format!(
                        "{name:?} was removed from several places; put it back from the app"
                    ));
                }
            };
            ask(
                *force,
                &format!(
                    "Let {} start with Windows again ({})?",
                    removed.entry.name, removed.entry.command
                ),
            )?;
            let protected = fusionpc_core::regclean::is_protected_backup(file);
            let entry = startup::put_back(
                &reg,
                file,
                removed.entry.source,
                &removed.entry.name,
                protected,
            )
            .map_err(|e| e.to_string())?;
            println!("{} will start with Windows again", entry.name);
            Ok(())
        }
    }
}

// ----- programs -----

/// The installed programs with the time Windows last saw each started, where it has a record.
fn programs_with_usage() -> Vec<uninstall::Program> {
    let mut list = uninstall::list(&SystemRegistry, &system_env);
    let usage = uninstall::usage(&SystemRegistry, &system_env);
    uninstall::annotate_last_used(&mut list, &usage);
    list
}

pub fn programs(json: bool, log: bool) -> Result<(), String> {
    if log {
        let path = uninstall::log_path().ok_or("cannot find your AppData folder")?;
        let entries = uninstall::log_load(&path);
        if json {
            return print_json(&entries);
        }
        if entries.is_empty() {
            println!("FusionPC has not started any uninstaller yet.");
        }
        for entry in &entries {
            let days = days_ago(entry.when);
            println!(
                "{:<14} {}{}  {}",
                fusionpc_core::dates::ago(days),
                entry.name,
                if entry.quiet { " (quiet)" } else { "" },
                entry.version
            );
        }
        return Ok(());
    }
    let list = programs_with_usage();
    if json {
        return print_json(&list);
    }
    for program in &list {
        let size = program
            .size
            .map_or_else(|| "        ".to_string(), |s| format!("{:>8}", human(s)));
        let used = program.last_used.map_or_else(
            || "no record".to_string(),
            |at| fusionpc_core::dates::ago(days_ago(at)),
        );
        println!(
            "{size}  {:<40} {}  {}  [{used}]",
            program.name, program.version, program.publisher
        );
    }
    println!("\n{}", plural(list.len(), "program", "programs"));
    Ok(())
}

fn days_ago(seconds: u64) -> i64 {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    i64::try_from(now.saturating_sub(seconds) / 86_400).unwrap_or(0)
}

pub fn uninstall_program(name: &str, quiet: bool, force: bool) -> Result<(), String> {
    let list = uninstall::list(&SystemRegistry, &system_env);
    let matches: Vec<_> = list
        .iter()
        .filter(|p| p.name.eq_ignore_ascii_case(name))
        .collect();
    let program = match matches.as_slice() {
        [one] => *one,
        [] => {
            return Err(format!(
                "no installed program named {name:?}; see `fusionpc-cli programs`"
            ));
        }
        _ => return Err(format!("several programs are named {name:?}")),
    };
    let (file, arguments) = uninstall::command_for(program, quiet)
        .ok_or("this program did not register a usable uninstall command")?;
    ask(
        force,
        &format!(
            "Start the uninstaller of {} ({file} {arguments})?",
            program.name
        ),
    )?;
    let started = uninstall::open_uninstaller(program, &file, &arguments)
        .map(|_| ())
        .map_err(|e| uninstall::refused_in_words(&e));
    uninstall::record_start(program, &file, &arguments, &started);
    started?;
    if let Some(path) = uninstall::log_path() {
        let when = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let _ = uninstall::log_append(
            &path,
            &uninstall::LogEntry {
                when,
                name: program.name.clone(),
                version: program.version.clone(),
                publisher: program.publisher.clone(),
                quiet,
            },
        );
    }
    println!(
        "Started. When it finishes, run `fusionpc-cli leftovers \"{}\"` to look for what it left behind.",
        program.name
    );
    Ok(())
}

/// Why a folder needs checking, in a few words.
fn why_words(why: uninstall::Why) -> &'static str {
    match why {
        uninstall::Why::Location => "the folder its uninstall entry recorded",
        uninstall::Why::ShortName => "named like it without its version",
        uninstall::Why::TopOfDrive => "a folder of that name at the top of the drive",
        uninstall::Why::Vendor => "its vendor's folder",
        uninstall::Why::FullName | uninstall::Why::Shortcut => "named like it",
    }
}

pub fn leftovers(program: &uninstall::Program, remove: bool, force: bool) -> Result<(), String> {
    let name = &program.name;
    let list = uninstall::list(&SystemRegistry, &system_env);
    if list.iter().any(|p| p.name.eq_ignore_ascii_case(name)) {
        return Err(format!("{name} is still installed; uninstall it first"));
    }
    let found = fusionpc_core::leftover::find(program);
    if found.is_empty() {
        println!("Nothing named {name:?} was left behind in the usual places.");
        return Ok(());
    }
    for (path, why) in &found.folders {
        if why.check_first() {
            println!("{} (check first: {})", path.display(), why_words(*why));
        } else {
            println!("{}", path.display());
        }
    }
    for issue in &found.keys {
        let hive = if issue.hive == fusionpc_core::registry::Hive::LocalMachine {
            "HKLM"
        } else {
            "HKCU"
        };
        let check = if fusionpc_core::leftover::key_is_sure(issue) {
            ""
        } else {
            " (check first: other programs may use it)"
        };
        println!("registry: {hive}\\{}{check}", issue.key);
    }
    for (entry, why) in &found.extensions {
        let check = if why.check_first() {
            " (check first: added the day it was installed)"
        } else {
            ""
        };
        println!(
            "{} extension entry: {}{check}",
            entry.browser.label(),
            entry.place()
        );
    }
    for thing in &found.still {
        println!("still there: {thing} (switch it off on the Startup page)");
    }
    let sure = found.sure();
    let count = sure.folders.len() + sure.keys.len() + sure.extensions.len();
    if !remove {
        println!(
            "
Run again with --remove to remove what is surely the program's: folders go to the Recycle Bin, registry entries are backed up first and extension entries keep a copy."
        );
        println!(
            "What is marked \"check first\" is left alone by --remove: look at it, and remove it yourself if it is the program's (extension entries from the Browser extensions page)."
        );
        return Ok(());
    }
    if count == 0 {
        println!(
            "
Nothing is surely the program's, so --remove leaves everything alone."
        );
        return Ok(());
    }
    ask(
        force,
        &format!(
            "
Remove {}?",
            plural(count, "item", "items")
        ),
    )?;
    let mut failed = 0;
    for said in fusionpc_core::leftover::remove(&sure) {
        match said {
            Ok(line) => println!("{line}"),
            Err(line) => {
                failed += 1;
                eprintln!("{line}");
            }
        }
    }
    if failed > 0 {
        return Err(format!(
            "{} could not be removed",
            plural(failed, "item", "items")
        ));
    }
    Ok(())
}

// ----- registry -----

#[derive(Subcommand)]
pub enum RegistryCommand {
    /// Look for dead entries. Changes nothing.
    Scan,
    /// Remove the dead entries (after saving a backup). Entries marked [check first] (components,
    /// file types, right-click extensions) are left alone unless --check-first is given.
    Fix {
        #[arg(long)]
        force: bool,
        /// Also remove the entries marked [check first].
        #[arg(long)]
        check_first: bool,
    },
    /// List saved backups.
    Backups,
    /// Delete one saved backup file.
    DeleteBackup {
        file: PathBuf,
        #[arg(long)]
        force: bool,
    },
    /// Entries you chose to ignore: list them, or stop ignoring them all.
    Ignored {
        #[arg(long)]
        clear: bool,
    },
    /// Put a backup back (the newest one if no file is given).
    Restore { file: Option<PathBuf> },
}

fn backup_dir() -> Result<PathBuf, String> {
    std::env::var_os("APPDATA")
        .map(|a| PathBuf::from(a).join("FusionPC").join("registry-backups"))
        .ok_or_else(|| "cannot find your AppData folder".to_string())
}

pub fn registry(command: &RegistryCommand) -> Result<(), String> {
    let reg = SystemRegistry;
    match command {
        RegistryCommand::Scan | RegistryCommand::Fix { .. } => {
            let ignored = regclean::load_ignored(&regclean::ignore_path(&backup_dir()?))
                .map_err(|e| e.to_string())?;
            let issues = regclean::without_ignored(
                regclean::scan(&reg, &system_env, &regclean::disk_exists),
                &ignored,
            );
            if issues.is_empty() {
                println!("No dead entries found.");
                return Ok(());
            }
            for issue in &issues {
                let admin = if issue.needs_admin() {
                    " (needs administrator)"
                } else {
                    ""
                };
                let care = if issue.risk() == regclean::Risk::Medium {
                    " [check first]"
                } else {
                    ""
                };
                println!("{}: {}{admin}{care}", issue.kind.label(), issue.missing);
            }
            println!("\n{}", plural(issues.len(), "dead entry", "dead entries"));
            let RegistryCommand::Fix { force, check_first } = command else {
                println!(
                    "Run `fusionpc-cli registry fix` to remove the low-risk ones; a backup is saved first. Add --check-first to include the ones marked [check first]."
                );
                return Ok(());
            };
            // The ones marked "check first" are only removed when asked for by name.
            let issues: Vec<regclean::Issue> = issues
                .into_iter()
                .filter(|i| *check_first || i.risk() == regclean::Risk::Low)
                .collect();
            if issues.is_empty() {
                println!("Nothing low-risk to remove. Add --check-first to include the rest.");
                return Ok(());
            }
            ask(
                *force,
                &format!(
                    "\nRemove {}? A backup is saved first.",
                    plural(issues.len(), "entry", "entries")
                ),
            )?;
            let report = regclean::fix_kept_safe(
                &reg,
                &issues,
                &regclean::disk_exists,
                &backup_dir()?,
                SystemTime::now(),
            );
            let failed = report.results.iter().filter(|r| r.is_err()).count();
            for (issue, result) in issues.iter().zip(&report.results) {
                if let Err(why) = result {
                    eprintln!("  not removed: {} ({why})", issue.missing);
                }
            }
            if let Some(path) = &report.backup {
                println!("Backup saved to {}", path.display());
            }
            println!("Removed {}; {failed} not removed.", issues.len() - failed);
            if failed > 0 {
                Err(format!("{failed} entries could not be removed"))
            } else {
                Ok(())
            }
        }
        RegistryCommand::DeleteBackup { file, force } => {
            ask(*force, &format!("Delete the backup {}?", file.display()))?;
            let folder = regclean::folder_of_backup(&backup_dir()?, file);
            regclean::delete_backup(&folder, file).map_err(|e| e.to_string())?;
            println!("Deleted.");
            Ok(())
        }
        RegistryCommand::Ignored { clear } => {
            let path = regclean::ignore_path(&backup_dir()?);
            let ids = regclean::load_ignored(&path).map_err(|e| e.to_string())?;
            if *clear {
                regclean::save_ignored(&path, &[]).map_err(|e| e.to_string())?;
                println!(
                    "Cleared {}.",
                    plural(ids.len(), "ignored entry", "ignored entries")
                );
            } else {
                for id in &ids {
                    println!("{id}");
                }
                println!("{}", plural(ids.len(), "ignored entry", "ignored entries"));
            }
            Ok(())
        }
        RegistryCommand::Backups => {
            let found = regclean::list_all_backups(&backup_dir()?);
            if found.is_empty() {
                println!("No backups yet.");
            }
            for (path, created) in found {
                println!("{created}  {}", path.display());
            }
            Ok(())
        }
        RegistryCommand::Restore { file } => {
            let path = match file {
                Some(f) => f.clone(),
                None => regclean::list_all_backups(&backup_dir()?)
                    .into_iter()
                    .next()
                    .map(|(p, _)| p)
                    .ok_or("there is no backup to restore")?,
            };
            let backup = regclean::load_backup(&path).map_err(|e| e.to_string())?;
            // Machine-wide entries come back only from the protected folder.
            let protected = regclean::is_protected_backup(&path);
            for line in regclean::restore_preview(&backup, protected) {
                println!("  {line}");
            }
            let results = regclean::restore(&reg, &backup, protected);
            let failed = results.iter().filter(|(_, r)| r.is_err()).count();
            for (what, result) in &results {
                if let Err(e) = result {
                    eprintln!("  not restored: {what} ({e})");
                }
            }
            println!(
                "Restored {} from {}; {failed} failed.",
                plural(results.len() - failed, "entry", "entries"),
                path.display()
            );
            if failed > 0 {
                Err("some entries could not be restored".to_string())
            } else {
                Ok(())
            }
        }
    }
}

// ----- disk -----

#[derive(Subcommand)]
pub enum DiskCommand {
    /// List the fixed drives.
    List,
    /// Report how fragmented a drive is.
    Analyze { drive: String },
    /// Defragment a hard disk or trim an SSD.
    Optimize { drive: String },
    /// Check a drive for file-system errors with Windows' chkdsk. It changes nothing.
    Check { drive: String },
    /// Stop every analyze, optimize or check that is running, whoever started it.
    Stop,
    /// Overwrite a drive's free space so deleted files cannot be recovered. Slow.
    Wipe {
        drive: String,
        #[arg(long)]
        force: bool,
    },
}

pub fn disk(command: &DiskCommand) -> Result<(), String> {
    let runner = SystemRunner { env: &system_env };
    let show = |result: io::Result<fusionpc_core::process::ProgramOutput>| -> Result<(), String> {
        let output = result.map_err(|e| e.to_string())?;
        print!("{}", output.stdout);
        if output.success() {
            Ok(())
        } else {
            Err(format!(
                "the program exited with {:?}: {}",
                output.code,
                output.last_line()
            ))
        }
    };
    match command {
        DiskCommand::List => {
            for drive in optimize::drives() {
                match drive.usage {
                    Some(u) => println!(
                        "{}  {} free of {}",
                        drive.root,
                        human(u.free),
                        human(u.total)
                    ),
                    None => println!("{}", drive.root),
                }
            }
            Ok(())
        }
        DiskCommand::Analyze { drive }
        | DiskCommand::Optimize { drive }
        | DiskCommand::Check { drive } => {
            let action = match command {
                DiskCommand::Analyze { .. } => Action::Analyze,
                DiskCommand::Check { .. } => Action::Check,
                _ => Action::Optimize,
            };
            // The status file lets the app show this run, also when the app started it and was
            // closed since.
            let status = optimize::writable_status_path(&system_env);
            let done =
                optimize::run_tracked(&runner, &system_env, drive, action, status.as_deref())
                    .map_err(|e| e.to_string())?;
            for line in &done.lines {
                println!("{line}");
            }
            match done.ending {
                Some(optimize::Ending::Done) => Ok(()),
                Some(optimize::Ending::Stopped) => Err("stopped before the end".to_string()),
                Some(optimize::Ending::Problems) => {
                    Err("Windows found problems on the drive".to_string())
                }
                _ => Err("it did not finish".to_string()),
            }
        }
        DiskCommand::Stop => {
            let status = optimize::status_paths(&system_env);
            let done = optimize::stop_all(&status, std::time::Duration::from_secs(20));
            match (done.asked + done.ended, done.failed.is_empty()) {
                (0, true) => println!("Nothing was running."),
                (n, _) if n > 0 => println!(
                    "Stopped {n} run(s){}.",
                    if done.ended > 0 {
                        format!(", {} of them ended by force", done.ended)
                    } else {
                        String::new()
                    }
                ),
                _ => {}
            }
            if done.failed.is_empty() {
                Ok(())
            } else {
                Err(done.failed.join("; "))
            }
        }
        DiskCommand::Wipe { drive, force } => {
            ask(
                *force,
                &format!(
                    "Overwrite all free space on {drive}? This can take hours and is pointless on an SSD."
                ),
            )?;
            show(optimize::wipe_free_space(&runner, &system_env, drive))
        }
    }
}

// ----- drivers -----

pub fn drivers(all: bool, json: bool, export: Option<&Path>) -> Result<(), String> {
    let list = fusionpc_core::drivers::collect(&system_env).map_err(|e| e.to_string())?;
    let mut report = fusionpc_core::drivers::analyze(list, fusionpc_core::system::today());
    report.problems = fusionpc_core::drivers::problems(&system_env).unwrap_or_default();
    if let Some(file) = export {
        std::fs::write(file, report.markdown(fusionpc_core::system::today()))
            .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
        println!("Saved the driver report to {}.", file.display());
        return Ok(());
    }
    if json {
        return print_json(&report);
    }
    println!(
        "{} drivers: {} old, {} getting old, {} worth checking\n",
        report.total, report.old, report.aging, report.worth_checking
    );
    for item in &report.drivers {
        if !all
            && !matches!(
                item.freshness,
                fusionpc_core::drivers::Freshness::Old | fusionpc_core::drivers::Freshness::Aging
            )
        {
            continue;
        }
        let date = item
            .driver
            .date
            .map_or_else(|| "unknown   ".to_string(), |d| d.to_string());
        let star = if item.important { "*" } else { " " };
        println!(
            "{star} {date}  {:<12} {:<44} {}  {}",
            item.freshness.label(),
            item.driver.device,
            item.driver.version,
            item.driver.maker
        );
    }
    if report.unsigned > 0 {
        println!(
            "\n{} not signed by anyone Windows knows:",
            plural(report.unsigned, "driver is", "drivers are")
        );
        for item in report.drivers.iter().filter(|a| a.unsigned) {
            println!("  {}  ({})", item.driver.device, item.driver.maker);
        }
    }
    if !report.problems.is_empty() {
        println!("\nDevices Windows reports a problem with:");
        for problem in &report.problems {
            println!(
                "  {} (code {}): {}",
                problem.device,
                problem.code,
                problem.meaning()
            );
        }
    }
    println!(
        "\n* matters most (graphics, network, audio, Bluetooth, storage). Get newer drivers from Windows Update or the maker; FusionPC does not install drivers."
    );
    Ok(())
}

// ----- driver backup -----

pub fn driver_backup(folder: &Path) -> Result<(), String> {
    let runner = SystemRunner { env: &system_env };
    let count = fusionpc_core::driverbackup::backup(&runner, &system_env, folder)
        .map_err(|e| e.to_string())?;
    println!(
        "Backed up {} to {}.",
        plural(count, "driver package", "driver packages"),
        folder.display()
    );
    Ok(())
}

pub fn driver_restore(folder: &Path, force: bool) -> Result<(), String> {
    ask(
        force,
        &format!(
            "Install the driver packages found in {}? Windows decides which ones fit your hardware.",
            folder.display()
        ),
    )?;
    let runner = SystemRunner { env: &system_env };
    let count = fusionpc_core::driverbackup::restore(&runner, &system_env, folder)
        .map_err(|e| e.to_string())?;
    println!(
        "Installed {}.",
        plural(count, "driver package", "driver packages")
    );
    Ok(())
}

// ----- health -----

pub fn health(
    json: bool,
    with_drivers: bool,
    with_security: bool,
    export: Option<&Path>,
) -> Result<(), String> {
    use fusionpc_core::health::{Severity, SystemProbe, analyze};
    let reg = SystemRegistry;
    let drivers = if with_drivers {
        fusionpc_core::drivers::collect(&system_env).ok()
    } else {
        None
    };
    let hardware = if with_security {
        fusionpc_core::hardware::read(&system_env).ok()
    } else {
        None
    };
    let days_since_clean = fusionpc_core::runlog::default_path()
        .and_then(|p| fusionpc_core::runlog::load(&p).ok())
        .and_then(|(runs, _)| fusionpc_core::runlog::last_cleaned(&runs))
        .map(|then| fusionpc_core::runlog::days_since(then, SystemTime::now()));
    let driver_problems = if with_drivers {
        fusionpc_core::drivers::problems(&system_env).unwrap_or_default()
    } else {
        Vec::new()
    };
    let boot_seconds = with_security
        .then(|| {
            fusionpc_core::boot::read(&system_env)
                .ok()
                .and_then(|r| r.average())
        })
        .flatten();
    let today = fusionpc_core::system::today();
    let space_trends = fusionpc_core::trend::default_path()
        .map(|path| {
            let drives: Vec<_> = fusionpc_core::optimize::drives()
                .into_iter()
                .filter_map(|d| {
                    d.usage
                        .map(|u| (d.root, fusionpc_core::disk::DiskUsage::new(u.total, u.free)))
                })
                .collect();
            fusionpc_core::trend::update(&path, today, &drives)
        })
        .unwrap_or_default();
    let probe = SystemProbe {
        reg: &reg,
        env: &system_env,
        drivers,
        days_since_clean,
        hardware,
        space_trends,
        boot_seconds,
        driver_problems,
    };
    let report = analyze(&probe, fusionpc_core::system::today());
    if let Some(file) = export {
        let text = report.markdown(
            &fusionpc_core::system::read_here().summary(),
            fusionpc_core::system::today(),
            None,
        );
        std::fs::write(file, text).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
        println!("Saved the report to {}.", file.display());
        if json {
            return print_json(&report);
        }
        return Ok(());
    }
    if json {
        return print_json(&report);
    }
    println!("{}\n", fusionpc_core::system::read_here().summary());
    if report.findings.is_empty() {
        println!("Nothing needs attention.");
    }
    for finding in &report.findings {
        let mark = match finding.severity {
            Severity::Warning => "!!",
            Severity::Notice => " !",
            Severity::Info => " i",
        };
        println!("{mark} {}\n     {}", finding.title, finding.detail);
    }
    println!("\nFine:");
    for line in &report.fine {
        println!("  {line}");
    }
    if !with_drivers || !with_security {
        println!(
            "\n(Add --drivers to check driver ages and --security for Windows Security, the firewall and disk health; each takes a few seconds.)"
        );
    }
    Ok(())
}

// ----- system -----

/// How many of `readings::all` are quick.
const QUICK: usize = 5;

/// The health score, every reading run side by side.
pub fn score(json: bool, quick: bool) -> Result<(), String> {
    use fusionpc_core::readings;
    use fusionpc_core::score::{self, Inputs, Status};
    let elevated = fusionpc_win::is_elevated() == Some(true);
    let mut inputs = Inputs {
        memory_used: 0.0,
        disk_used: 0.0,
        slow_startup: None,
        cleanable: None,
        protections_off: None,
        privacy_left_on: 0,
        broad_extensions: None,
        up_to_date: None,
        updates_stopped: None,
    };
    let arrived: Vec<readings::Reading> = std::thread::scope(|scope| {
        let running: Vec<_> = readings::all(elevated)
            .into_iter()
            .enumerate()
            // `all` lists the quick ones first: memory, disk, sharing, extensions, protections.
            .filter(|(i, _)| !quick || *i < QUICK)
            .map(|(_, read)| scope.spawn(read))
            .collect();
        running.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    for reading in arrived {
        reading.apply(&mut inputs);
    }
    let parts = score::parts(&inputs);
    let areas = score::categories(&parts);
    let total = score::score(&parts);
    let status = |s: Status| match s {
        Status::Good => "fine",
        Status::Attention => "attention",
        Status::Unknown => "not measured",
    };
    if json {
        let areas: Vec<serde_json::Value> = areas
            .iter()
            .map(|a| {
                serde_json::json!({
                    "area": a.category.label(),
                    "points": a.points,
                    "status": status(a.status),
                    "parts": a.parts.iter().map(|p| serde_json::json!({
                        "label": p.label,
                        "points": p.points,
                        "status": status(p.status),
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        return print_json(&serde_json::json!({ "score": total, "areas": areas }));
    }
    println!("Health {total} of 100");
    for area in &areas {
        let lost = match (area.status, -area.points) {
            (Status::Unknown, _) => "not measured".to_string(),
            (_, 0) => "fine".to_string(),
            (_, 1) => "\u{2212}1 point".to_string(),
            (_, n) => format!("\u{2212}{n} points"),
        };
        println!("\n{}: {lost}", area.category.label());
        for part in &area.parts {
            let points = if part.points < 0 {
                format!(" (\u{2212}{})", -part.points)
            } else {
                String::new()
            };
            println!("  {}{points}", part.label);
        }
    }
    Ok(())
}

/// Ignite's steps from a fresh read of the PC, and with `yes` each step done in turn.
pub fn ignite(yes: bool) -> Result<(), String> {
    use fusionpc_core::ignite::{self, Ground};
    use fusionpc_core::readings;
    let elevated = fusionpc_win::is_elevated() == Some(true);
    let (found, slow, (plans, battery)) = std::thread::scope(|scope| {
        let found = scope.spawn(readings::junk);
        let slow = scope.spawn(move || readings::slow_startup(elevated));
        let power = scope.spawn(ignite::read_power);
        (
            found.join().ok().flatten(),
            slow.join().ok().flatten(),
            power.join().unwrap_or_default(),
        )
    });
    let ground = Ground {
        found: found.unwrap_or_default(),
        slow: slow.unwrap_or_default(),
        plans,
        battery,
        // The hibernation step needs administrator rights and the system drive.
        elevated,
        drive: ignite::read_system_drive(),
        ..Ground::default()
    };
    let steps = ignite::steps(&ground);
    if steps.is_empty() {
        println!(
            "Nothing to ignite: no junk selected, no slow startup apps, and the power plan fits."
        );
        return Ok(());
    }
    for step in &steps {
        println!("- {}", ignite::line(step));
    }
    for note in ignite::how_to_undo(&steps) {
        println!("{note}");
    }
    if !yes {
        println!("Run again with --yes to do it.");
        return Ok(());
    }
    let mut record = ignition_record(elevated);
    let mut failed = 0;
    for step in &steps {
        let outcome = ignite::run(step, &ground);
        record.done.extend(fusionpc_core::lastignition::done_of(
            step, &ground, &outcome,
        ));
        match outcome {
            Ok(said) => println!("{said}"),
            Err(why) => {
                failed += 1;
                eprintln!("{why}");
            }
        }
    }
    // Kept for `ignite --last` and the app's "Last ignition" card; a failed save only loses that.
    if let Some(path) = fusionpc_core::lastignition::default_path()
        && let Err(e) = fusionpc_core::lastignition::save(&path, &record)
    {
        eprintln!("The record of this ignition could not be kept: {e}");
    }
    match failed {
        0 => Ok(()),
        1 => Err("1 step could not be done".into()),
        n => Err(format!("{n} steps could not be done")),
    }
}

/// The PC just before an ignition: free space, apps starting with Windows and the last start (the
/// score is the app's; the command line does not read it).
fn ignition_record(elevated: bool) -> fusionpc_core::lastignition::Record {
    use fusionpc_core::lastignition::{Measure, Record, Start};
    let start_before = match fusionpc_core::boot::read_state(elevated) {
        fusionpc_core::boot::BootState::Ready(report) => report.latest().map(|boot| Start {
            when: boot.when.clone(),
            seconds: boot.seconds,
        }),
        _ => None,
    };
    let startup_on = fusionpc_core::startup::list(
        &fusionpc_core::registry::SystemRegistry,
        &fusionpc_core::scan::system_env,
    )
    .iter()
    .filter(|entry| entry.enabled)
    .count();
    Record {
        at: seconds_now(),
        before: Measure {
            score: None,
            free: fusionpc_core::disk::system_drive_usage()
                .ok()
                .map(|usage| usage.free),
            startup_on: Some(startup_on),
        },
        after: None,
        start_before,
        start_after: None,
        done: Vec::new(),
        put_back: None,
        restored: Vec::new(),
    }
}

fn seconds_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn load_last_ignition() -> Option<fusionpc_core::lastignition::Record> {
    fusionpc_core::lastignition::default_path()
        .and_then(|path| fusionpc_core::lastignition::load(&path))
}

/// `ignite --last`: when it ran, what it did, before and after.
pub fn last_ignition() -> Result<(), String> {
    use fusionpc_core::lastignition;
    let Some(record) = load_last_ignition() else {
        println!("Ignite has not run yet.");
        return Ok(());
    };
    let offset = fusionpc_win::utc_offset_seconds();
    let now = seconds_now();
    println!(
        "Last ignition: {}",
        lastignition::when(record.at, now, offset)
    );
    println!("{}", lastignition::summary(&record));
    for row in lastignition::rows(&record) {
        println!("{}: {} before, {} after", row.label, row.before, row.after);
    }
    match record.put_back {
        Some(back) => println!("Put back {}.", lastignition::when(back, now, offset)),
        None if lastignition::can_put_back(&record) => {
            println!("Run `ignite --put-back` to put it back.");
        }
        None => {}
    }
    Ok(())
}

/// `ignite --put-back`: what putting the last ignition back does; `--yes` does it.
pub fn put_back_ignition(yes: bool) -> Result<(), String> {
    use fusionpc_core::lastignition;
    let Some(mut record) = load_last_ignition() else {
        println!("Ignite has not run yet.");
        return Ok(());
    };
    if !lastignition::can_put_back(&record) {
        println!(
            "{}",
            if record.put_back.is_some() {
                "The last ignition is already put back."
            } else {
                "Nothing to put back: the last ignition only removed junk or updated programs."
            }
        );
        return Ok(());
    }
    for line in lastignition::put_back_lines(&record) {
        println!("- {line}");
    }
    for line in lastignition::stays(&record) {
        println!("{line}");
    }
    if !yes {
        println!("Run again with --yes to do it.");
        return Ok(());
    }
    let said = lastignition::put_back(&mut record, seconds_now(), &lastignition::SystemPutBack);
    if let Some(path) = lastignition::default_path() {
        lastignition::save(&path, &record).map_err(|e| e.to_string())?;
    }
    let mut failed = 0;
    for line in said {
        match line {
            Ok(line) => println!("{line}"),
            Err(why) => {
                failed += 1;
                eprintln!("{why}");
            }
        }
    }
    match failed {
        0 => Ok(()),
        1 => Err("1 step could not be put back".into()),
        n => Err(format!("{n} steps could not be put back")),
    }
}

pub fn about_system(json: bool) -> Result<(), String> {
    let info = fusionpc_core::system::read_here();
    if json {
        return print_json(&info);
    }
    println!("{}", info.summary());
    if let Some(installed) = info.installed {
        println!("Installed {installed}");
    }
    Ok(())
}

// ----- tweaks -----

#[derive(Subcommand)]
pub enum TweakCommand {
    /// List the optimizations, whether each is on, and its risk.
    List {
        /// List only those up to this risk (cosmetic, safe, moderate, caution).
        #[arg(long, value_enum)]
        risk: Option<RiskArg>,
    },
    /// What one changes: each registry value, what is there now, and what switching it off
    /// puts back.
    Show { id: String },
    /// Switch one on (what it replaces is saved first).
    On { id: String },
    /// Switch one off, restoring what was there before.
    Off { id: String },
    /// The named groups of optimizations.
    Presets,
    /// Switch a whole preset on or off (what it will do is shown first).
    Preset {
        id: String,
        #[arg(value_enum)]
        state: OnOff,
        #[arg(long)]
        force: bool,
    },
    /// Save which optimizations are on to a settings file.
    Save {
        file: PathBuf,
        /// Replace the file if it is already there.
        #[arg(long)]
        force: bool,
    },
    /// Switch on the optimizations a settings file names (what it will do is shown first).
    /// Nothing is switched off.
    Load {
        file: PathBuf,
        #[arg(long)]
        force: bool,
    },
}

/// A risk level on the command line, least first.
#[derive(Clone, Copy, clap::ValueEnum)]
pub enum RiskArg {
    Cosmetic,
    Safe,
    Moderate,
    Caution,
}

impl RiskArg {
    fn level(self) -> fusionpc_core::tweaks::Risk {
        use fusionpc_core::tweaks::Risk;
        match self {
            RiskArg::Cosmetic => Risk::Cosmetic,
            RiskArg::Safe => Risk::Safe,
            RiskArg::Moderate => Risk::Moderate,
            RiskArg::Caution => Risk::Caution,
        }
    }
}

fn tweak_dir() -> Result<PathBuf, String> {
    std::env::var_os("APPDATA")
        .map(|a| PathBuf::from(a).join("FusionPC"))
        .ok_or_else(|| "cannot find your AppData folder".to_string())
}

pub fn tweaks(command: &TweakCommand) -> Result<(), String> {
    use fusionpc_core::tweaks::{self, State};
    let reg = SystemRegistry;
    let build = fusionpc_core::system::read_here().build;
    match command {
        TweakCommand::List { risk } => {
            let highest = risk.map_or(tweaks::Risk::Caution, RiskArg::level);
            let mut group = "";
            // Asked once for the list; switching one on asks Windows again.
            let activated = tweaks::activated();
            for tweak in tweaks::available(build)
                .into_iter()
                .filter(|t| t.risk <= highest)
            {
                if tweak.group != group {
                    group = tweak.group;
                    println!("\n{group}");
                }
                let state = match tweaks::state(&reg, tweak) {
                    State::On => "on    ",
                    State::Off => "off   ",
                    State::Partly => "partly",
                };
                let admin = if tweak.needs_admin {
                    " (administrator)"
                } else {
                    ""
                };
                let warned = if tweak.warning.is_some() {
                    " (not recommended)"
                } else {
                    ""
                };
                let locked = if tweak.needs_activation && !activated {
                    " (needs an activated Windows)"
                } else {
                    ""
                };
                println!(
                    "  {state} {:<8} {:<28} {}{admin}{warned}{locked}",
                    tweak.risk.label(),
                    tweak.id,
                    tweak.name
                );
            }
            Ok(())
        }
        TweakCommand::Presets => {
            for preset in tweaks::presets() {
                println!("{:<18} {}", preset.id, preset.name);
                println!("                   {}", preset.description);
            }
            Ok(())
        }
        TweakCommand::Preset { id, state, force } => {
            let preset = tweaks::find_preset(id).ok_or_else(|| {
                format!("no preset named {id:?}; see `fusionpc-cli tweaks presets`")
            })?;
            let elevated = fusionpc_win::is_elevated().unwrap_or(false);
            let plan = tweaks::plan_preset(preset, build, elevated);
            let on = matches!(state, OnOff::On);
            println!(
                "{} will {}:",
                preset.name,
                if on { "switch on" } else { "switch off" }
            );
            for tweak in &plan.apply {
                println!("  {}", tweak.name);
            }
            for (tweak, why) in &plan.skip {
                println!("  (skipped) {}: {why}", tweak.name);
            }
            ask(*force, "\nContinue? What each one replaces is saved first.")?;
            let dir = tweak_dir()?;
            let outcome = if on {
                tweaks::apply_preset(&reg, preset, &dir, build, elevated)
            } else {
                tweaks::revert_preset(&reg, preset, &dir, build, elevated)
            };
            for (id, why) in &outcome.failed {
                eprintln!("  failed: {id}: {why}");
            }
            println!(
                "Done: {}.",
                plural(outcome.done.len(), "optimization", "optimizations")
            );
            if outcome.failed.is_empty() {
                Ok(())
            } else {
                Err(format!("{} could not be changed", outcome.failed.len()))
            }
        }
        TweakCommand::Save { file, force } => {
            use fusionpc_core::settings_file;
            if file.exists() {
                ask(
                    *force,
                    &format!("{} is already there. Replace it?", file.display()),
                )?;
            }
            // As the page reads them: run as another account, the person's own settings are not
            // that account's, so they are not saved as if they were.
            let entries = fusionpc_core::optimizations::read();
            let states = fusionpc_core::optimizations::states(&entries);
            let today = fusionpc_core::dates::Date::local(std::time::SystemTime::now());
            let (saved, partly) = settings_file::current(states.into_iter(), build, today);
            // Replaced only when asked; a file that appears meanwhile is left alone.
            let replace = file.exists();
            settings_file::write(file, &saved, replace)
                .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
            println!(
                "Saved {} that are on to {}.",
                plural(saved.optimizations.len(), "optimization", "optimizations"),
                file.display()
            );
            if partly > 0 {
                println!(
                    "Left out {} only partly on.",
                    plural(partly, "optimization", "optimizations")
                );
            }
            Ok(())
        }
        TweakCommand::Load { file, force } => {
            use fusionpc_core::settings_file;
            let loaded = settings_file::read(file)?;
            let elevated = fusionpc_win::is_elevated().unwrap_or(false);
            let review = settings_file::review(&loaded, &reg, build, elevated);
            for line in review.lines() {
                println!("{line}");
            }
            if !review.changes_anything() {
                println!("Nothing to switch on.");
                return Ok(());
            }
            ask(
                *force,
                "\nSwitch these on? What each one replaces is saved first; nothing is switched off.",
            )?;
            let outcome = settings_file::load(&review, &reg, &tweak_dir()?);
            for (name, why) in &outcome.failed {
                eprintln!("  failed: {name}: {why}");
            }
            println!("{}", settings_file::summary(&outcome));
            if outcome.failed.is_empty() {
                Ok(())
            } else {
                Err(format!("{} could not be changed", outcome.failed.len()))
            }
        }
        TweakCommand::Show { id } => {
            let tweak = tweaks::find(id).ok_or_else(|| {
                format!("no optimization named {id:?}; see `fusionpc-cli tweaks list`")
            })?;
            let dir = tweak_dir().ok();
            println!(
                "{}
{}
",
                tweak.name, tweak.description
            );
            for line in tweaks::what_changes(&reg, tweak, dir.as_deref()).lines() {
                println!("  {line}");
            }
            Ok(())
        }
        TweakCommand::On { id } | TweakCommand::Off { id } => {
            let tweak = tweaks::find(id).ok_or_else(|| {
                format!("no optimization named {id:?}; see `fusionpc-cli tweaks list`")
            })?;
            if !tweaks::available(build).iter().any(|t| t.id == tweak.id) {
                return Err("that optimization is not for this version of Windows".to_string());
            }
            if matches!(command, TweakCommand::On { .. }) {
                tweaks::apply(&reg, tweak, &tweak_dir()?).map_err(|e| e.to_string())?;
                match tweak.note {
                    Some(note) => println!("{} is on. {note}", tweak.name),
                    None => println!("{} is on.", tweak.name),
                }
                if let Some(warning) = tweak.warning {
                    println!("Not recommended: {warning}");
                }
            } else {
                tweaks::revert(&reg, tweak, &tweak_dir()?).map_err(|e| e.to_string())?;
                println!("{} is off.", tweak.name);
            }
            Ok(())
        }
    }
}

// ----- privacy -----

#[derive(Subcommand)]
pub enum PrivacyCommand {
    /// List the history lists and how many entries each holds.
    List,
    /// Clear history lists (and optionally the clipboard). A backup is saved first.
    Clear {
        /// The list ids to clear (see `fusionpc-cli privacy list`).
        ids: Vec<String>,
        /// Clear every list that has entries.
        #[arg(long)]
        all: bool,
        /// Also empty the clipboard (this cannot be restored).
        #[arg(long)]
        clipboard: bool,
        #[arg(long)]
        force: bool,
    },
    /// List saved backups.
    Backups,
    /// Put a backup back (the newest one if no file is given).
    Restore { file: Option<PathBuf> },
}

fn privacy_dir() -> Result<PathBuf, String> {
    std::env::var_os("APPDATA")
        .map(|a| PathBuf::from(a).join("FusionPC").join("privacy-backups"))
        .ok_or_else(|| "cannot find your AppData folder".to_string())
}

pub fn privacy(command: &PrivacyCommand) -> Result<(), String> {
    use fusionpc_core::history;
    let reg = SystemRegistry;
    match command {
        PrivacyCommand::List => {
            let mut group = "";
            for (item, count) in history::scan(&reg) {
                if item.group != group {
                    group = item.group;
                    println!("\n{group}");
                }
                println!("  {count:>5}  {:<26} {}", item.id, item.name);
            }
            Ok(())
        }
        PrivacyCommand::Clear {
            ids,
            all,
            clipboard,
            force,
        } => {
            let chosen: Vec<String> = if *all {
                history::scan(&reg)
                    .into_iter()
                    .filter(|(_, n)| *n > 0)
                    .map(|(i, _)| i.id.to_string())
                    .collect()
            } else {
                ids.clone()
            };
            if chosen.is_empty() && !clipboard {
                return Err(
                    "name the lists to clear, or use --all (see `fusionpc-cli privacy list`)"
                        .to_string(),
                );
            }
            ask(
                *force,
                &format!(
                    "Clear {} and save a backup first?{}",
                    plural(chosen.len(), "list", "lists"),
                    if *clipboard {
                        " The clipboard is emptied too."
                    } else {
                        ""
                    }
                ),
            )?;
            let refs: Vec<&str> = chosen.iter().map(String::as_str).collect();
            let report = history::clear(&reg, &refs, &privacy_dir()?, SystemTime::now())
                .map_err(|e| e.to_string())?;
            for (id, why) in &report.failed {
                eprintln!("  not cleared: {id} ({why})");
            }
            let entries: usize = report.cleared.iter().map(|(_, n)| n).sum();
            println!("Cleared {}.", plural(entries, "entry", "entries"));
            if let Some(path) = &report.backup {
                println!("Backup saved to {}", path.display());
            }
            if *clipboard {
                match fusionpc_win::clear_clipboard() {
                    Ok(()) => println!("The clipboard is empty."),
                    Err(e) => eprintln!("The clipboard could not be emptied: {e}"),
                }
            }
            if report.failed.is_empty() {
                Ok(())
            } else {
                Err("some lists could not be cleared".to_string())
            }
        }
        PrivacyCommand::Backups => {
            let found = regclean::list_backups(&privacy_dir()?);
            if found.is_empty() {
                println!("No backups yet.");
            }
            for (path, created) in found {
                println!("{created}  {}", path.display());
            }
            Ok(())
        }
        PrivacyCommand::Restore { file } => {
            let path = match file {
                Some(f) => f.clone(),
                None => regclean::list_backups(&privacy_dir()?)
                    .into_iter()
                    .next()
                    .map(|(p, _)| p)
                    .ok_or("there is no backup to restore")?,
            };
            let count = history::restore_file(&reg, &path).map_err(|e| e.to_string())?;
            println!(
                "Restored {} from {}.",
                plural(count, "entry", "entries"),
                path.display()
            );
            Ok(())
        }
    }
}

// ----- guide -----

pub fn guide(topic: Option<&str>) -> Result<(), String> {
    use fusionpc_core::help;
    match topic {
        None => {
            for t in help::TOPICS {
                println!("{:<14} {}", t.id, t.title);
            }
            println!("\nShow one with `fusionpc-cli guide <topic>`.");
            Ok(())
        }
        Some(id) => {
            let t = help::find(id).ok_or_else(|| {
                format!("no topic named {id:?}; run `fusionpc-cli guide` to list them")
            })?;
            println!(
                "{}\n\n{}\n\nIt never: {}\nUndo: {}\nCommand line: {}\nAdministrator rights: {}",
                t.title, t.what, t.never, t.undo, t.command, t.admin
            );
            Ok(())
        }
    }
}

// ----- files -----

pub fn shred(path: &Path, passes: u8, force: bool) -> Result<(), String> {
    if !(1..=7).contains(&passes) {
        return Err("--passes must be 1 to 7".to_string());
    }
    let exclusions = exclude_cmd::saved()?;
    // Check first so a refused path never reaches the question.
    files::check(path, &exclusions, &system_env)
        .map_err(|r| format!("{}: {}", path.display(), r.text()))?;
    ask(
        force,
        &format!(
            "Overwrite {} {passes} time(s) and delete it? It cannot be recovered. (On SSDs this cannot be guaranteed; see `fusionpc-cli guide files`.)",
            path.display()
        ),
    )?;
    let cancel = AtomicBool::new(false);
    let report = files::shred(path, passes, &exclusions, &system_env, &cancel)
        .map_err(|r| r.text().to_string())?;
    println!(
        "Shredded {} ({}).",
        plural(report.files as usize, "file", "files"),
        human(report.bytes)
    );
    for (file, why) in &report.not_overwritten {
        println!("  removed without overwriting {}: {why}", file.display());
    }
    if report.failed.is_empty() {
        Ok(())
    } else {
        for (file, why) in &report.failed {
            eprintln!("  could not shred {}: {why}", file.display());
        }
        Err(format!("{} could not be shredded", report.failed.len()))
    }
}

pub fn force_delete(path: &Path, at_restart: bool, force: bool) -> Result<(), String> {
    let exclusions = exclude_cmd::saved()?;
    files::check(path, &exclusions, &system_env)
        .map_err(|r| format!("{}: {}", path.display(), r.text()))?;
    ask(force, &format!("Delete {} permanently?", path.display()))?;
    let cancel = AtomicBool::new(false);
    let outcome = files::force_delete(
        path,
        &exclusions,
        &system_env,
        &|p| fusionpc_win::lockers(p),
        &|p| fusionpc_core::audit::delete_at_restart(p),
        &fusionpc_core::registry::SystemRegistry,
        at_restart,
        &cancel,
    )
    .map_err(|r| r.text().to_string())?;
    match outcome {
        files::ForceOutcome::Deleted => {
            println!("Deleted.");
            Ok(())
        }
        files::ForceOutcome::ScheduledForRestart => {
            println!("Windows will remove it the next time it starts.");
            Ok(())
        }
        files::ForceOutcome::Locked(holders) => {
            for h in &holders {
                eprintln!("  in use by {} (process {})", h.name, h.pid);
            }
            Err("it is in use; close those programs and try again, or add --at-restart".to_string())
        }
        files::ForceOutcome::Failed(why) => Err(clause(&why)),
    }
}

/// A sentence as the clause after `fusionpc: `: lower-case first letter, no final period.
fn clause(sentence: &str) -> String {
    let trimmed = sentence.trim_end_matches('.');
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

// ----- restore points -----

#[derive(clap::Subcommand)]
pub enum RestorePointCommand {
    List {
        #[arg(long)]
        json: bool,
    },
    /// Make a restore point now.
    Create,
    /// Show how much of the system drive restore points may use, or set it (3 to 15 percent).
    Room { percent: Option<u64> },
    /// Remove the oldest restore point on a drive (like C:) to free space.
    DeleteOldest {
        drive: String,
        #[arg(long)]
        force: bool,
    },
}

pub fn restore_points(command: &RestorePointCommand) -> Result<(), String> {
    let runner = SystemRunner { env: &system_env };
    match command {
        RestorePointCommand::List { json } => {
            let points = restorepoints::list(&system_env).map_err(|e| e.to_string())?;
            if *json {
                return print_json(&points);
            }
            if points.is_empty() {
                println!("No restore points (System Protection may be off).");
            }
            for p in &points {
                let date = p.date.map(|d| d.to_string()).unwrap_or_default();
                println!("{:>5}  {date} {}  {}", p.number, p.time, p.description);
            }
            Ok(())
        }
        RestorePointCommand::Create => {
            match restorepoints::create(&runner, &system_env).map_err(|e| e.to_string())? {
                restorepoints::Made::New => println!("Restore point made."),
                restorepoints::Made::KeptFromToday(point) => println!(
                    "You already have a restore point from today at {}; Windows makes one a day.",
                    point.time
                ),
            }
            Ok(())
        }
        RestorePointCommand::Room { percent } => {
            if let Some(percent) = percent {
                use fusionpc_core::process::CommandRunner;
                let runner = SystemRunner { env: &system_env };
                let program = fusionpc_core::commands::resolve_system_program(
                    fusionpc_core::builtin::PROGRAM,
                    &system_env,
                )
                .map_err(|e| format!("{e:?}"))?;
                let output = runner
                    .run(
                        &program,
                        &["restore-space".to_string(), percent.to_string()],
                        std::time::Duration::from_secs(60),
                    )
                    .map_err(|e| e.to_string())?;
                if !output.success() {
                    return Err(output.last_line());
                }
            }
            let space = restorepoints::space(&system_env).map_err(|e| e.to_string())?;
            println!(
                "Restore points may use {:.1} GB ({}% of the drive); {:.1} GB is used.",
                space.max as f64 / 1e9,
                space.max_percent(),
                space.used as f64 / 1e9
            );
            Ok(())
        }
        RestorePointCommand::DeleteOldest { drive, force } => {
            ask(
                *force,
                &format!("Remove the oldest restore point on {drive}?"),
            )?;
            let gone = restorepoints::delete_oldest(
                &|| restorepoints::list(&system_env),
                drive,
                &fusionpc_win::remove_restore_point,
            )
            .map_err(|e| e.to_string())?;
            println!("Removed #{} {}.", gone.number, gone.description);
            Ok(())
        }
    }
}

// ----- repair -----

#[derive(clap::Subcommand)]
pub enum RepairCommand {
    /// The repairs, with when to use each one.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Run one repair (its name as shown by `list`). Needs administrator rights.
    Run {
        name: String,
        /// Print the steps without running them.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        force: bool,
    },
    /// When WinGet stops working (Catalog and Updates cannot reach it): registers App Installer,
    /// which brings WinGet, again for this account. No administrator rights needed.
    Winget {
        /// Say what it would do without doing it.
        #[arg(long)]
        dry_run: bool,
        /// Do it without asking first.
        #[arg(long)]
        force: bool,
    },
}

pub fn repair(command: &RepairCommand) -> Result<(), String> {
    use fusionpc_core::repair::{self, Repair};
    match command {
        RepairCommand::Winget { dry_run, force } => {
            use fusionpc_core::winget_repair;
            if *dry_run {
                println!(
                    "Would register App Installer ({}) again for this account, then check that WinGet answers.",
                    winget_repair::FAMILY
                );
                return Ok(());
            }
            ask(
                *force,
                "Register App Installer, which brings WinGet, again for this account?",
            )?;
            let said = winget_repair::repair()?;
            println!("{said}");
            Ok(())
        }
        RepairCommand::List { json } => {
            if *json {
                let list: Vec<serde_json::Value> = Repair::ALL
                    .iter()
                    .map(|r| {
                        serde_json::json!({
                            "name": r.id(),
                            "title": r.title(),
                            "when": r.when(),
                            "what": r.what(),
                            "restart": r.needs_restart(),
                        })
                    })
                    .collect();
                return print_json(&list);
            }
            for r in Repair::ALL {
                println!("{:<16} {}", r.id(), r.title());
                println!("{:<16} When: {}", "", r.when());
                println!("{:<16} {}", "", r.what());
            }
            Ok(())
        }
        RepairCommand::Run {
            name,
            dry_run,
            force,
        } => {
            let chosen = Repair::from_id(name).ok_or_else(|| {
                format!("no repair called {name}; `fusionpc-cli repair list` shows them")
            })?;
            if *dry_run {
                println!("{} would:", chosen.title());
                for step in repair::steps(chosen) {
                    println!("  {}", repair::describe(&step));
                }
                return Ok(());
            }
            let elevated = fusionpc_win::is_elevated() == Some(true);
            if !elevated {
                return Err(
                    "repairs need administrator rights; run this from an administrator terminal"
                        .into(),
                );
            }
            ask(*force, &format!("{}? {}", chosen.title(), chosen.what()))?;
            let runner = SystemRunner { env: &system_env };
            // The status file lets the app show this repair, also when the app started it and was
            // closed since.
            let status = repair::status_path(&system_env);
            let outcome =
                repair::run_tracked(chosen, &runner, &system_env, elevated, status.as_deref())
                    .map_err(|e| e.to_string())?;
            for line in &outcome.lines {
                println!("  {line}");
            }
            if outcome.waiting {
                // Not finished: a caller going by the exit code must not take it for done.
                return Err(format!(
                    "{} is halfway: restart the PC, then run it again to finish",
                    chosen.title()
                ));
            }
            if outcome.restart_needed && outcome.ok {
                println!("Done. Restart the PC to finish.");
            }
            if outcome.ok {
                if !outcome.restart_needed {
                    println!("Done.");
                }
                Ok(())
            } else {
                Err(format!(
                    "{} did not finish; see the lines above",
                    chosen.title()
                ))
            }
        }
    }
}

// ----- windows apps -----

#[derive(clap::Subcommand)]
pub enum AppsCommand {
    /// List the apps; the ones FusionPC will not remove say why.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Remove one app for your account (its name as shown by `list`).
    Remove {
        name: String,
        #[arg(long)]
        force: bool,
    },
}

pub fn apps(command: &AppsCommand) -> Result<(), String> {
    let list = store_apps::list().map_err(|e| e.to_string())?;
    match command {
        AppsCommand::List { json } => {
            if *json {
                return print_json(&list);
            }
            for app in &list {
                let note = if app.can_remove() {
                    ""
                } else {
                    app.kept.unwrap_or("Windows does not allow removing it")
                };
                let about = app.about.unwrap_or("");
                let often = if app.often_removed {
                    "  [often removed]"
                } else {
                    ""
                };
                println!(
                    "{:<46} {:<24} {about}{often}{note}",
                    app.name, app.publisher
                );
            }
            println!("\n{}", plural(list.len(), "app", "apps"));
            Ok(())
        }
        AppsCommand::Remove { name, force } => {
            let app = list
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| format!("no app named {name:?}; see `fusionpc-cli apps list`"))?;
            if !app.can_remove() {
                return Err(format!("{} cannot be removed from here", app.name));
            }
            ask(
                *force,
                &format!(
                    "Remove {} for your account? You can get it back from the Microsoft Store.",
                    app.name
                ),
            )?;
            store_apps::remove(app).map_err(|e| e.to_string())?;
            println!("Removed.");
            Ok(())
        }
    }
}

// ----- start-up time -----

pub fn boot(json: bool) -> Result<(), String> {
    let report = fusionpc_core::boot::read(&system_env).map_err(|e| e.to_string())?;
    if json {
        return print_json(&report);
    }
    if report.boots.is_empty() {
        println!("Windows has not recorded any start-up times.");
        return Ok(());
    }
    for boot in &report.boots {
        println!(
            "{}  {} s",
            boot.when.get(..10).unwrap_or(&boot.when),
            boot.seconds
        );
    }
    if let Some(average) = report.average() {
        println!("\nAverage of these starts: {average} s.");
    }
    if !report.slow.is_empty() {
        println!("\nSlowed the start (average seconds):");
        for item in &report.slow {
            println!("  {:>4} s  {} ({}x)", item.seconds, item.name, item.times);
        }
    }
    Ok(())
}

// ----- scheduled care -----

#[derive(clap::Subcommand)]
pub enum ScheduleCommand {
    /// Show the scheduled task, if there is one.
    Status,
    /// Create or replace the task.
    Set {
        /// How often.
        #[arg(value_enum)]
        every: Every,
        /// The day: `mon` to `sun` for weekly, 1 to 28 for monthly.
        #[arg(long)]
        on: Option<String>,
        /// The time, like 12:30.
        #[arg(long, default_value = "12:00")]
        at: String,
        /// Run with the highest rights you have (start this from an administrator terminal).
        #[arg(long)]
        highest: bool,
        #[arg(long)]
        force: bool,
    },
    /// Remove the task.
    Remove {
        #[arg(long)]
        force: bool,
    },
    /// Run the task now.
    Run,
    /// Choose which rules scheduled care cleans (none given: show them; --clear: use the defaults).
    Rules {
        ids: Vec<String>,
        #[arg(long)]
        clear: bool,
        /// Clean only when the system drive has less than this percent free (1 to 99); use 0 to
        /// clean on every run again.
        #[arg(long, value_name = "PERCENT")]
        only_below: Option<u8>,
        /// Also optimize the drives after cleaning: true or false (needs a task set to run with
        /// the highest rights).
        #[arg(long, value_name = "true|false")]
        optimize: Option<bool>,
        /// Also run the health check and keep what it finds: true or false.
        #[arg(long, value_name = "true|false")]
        health_check: Option<bool>,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Every {
    Daily,
    Weekly,
    Monthly,
}

fn parse_time(text: &str) -> Result<(u8, u8), String> {
    let (h, m) = text.split_once(':').ok_or("give the time like 12:30")?;
    let hour: u8 = h.parse().map_err(|_| "the hour must be 0 to 23")?;
    let minute: u8 = m.parse().map_err(|_| "the minutes must be 0 to 59")?;
    if hour > 23 || minute > 59 {
        return Err("give the time like 12:30".to_string());
    }
    Ok((hour, minute))
}

pub fn schedule(command: &ScheduleCommand) -> Result<(), String> {
    use fusionpc_core::schedule::{self as sched, Frequency, Schedule};
    let runner = SystemRunner { env: &system_env };
    match command {
        ScheduleCommand::Status => {
            match sched::status(&runner, &system_env).map_err(|e| e.to_string())? {
                Some(s) => println!(
                    "Scheduled. Next run: {}. Last run: {} (result {}). State: {}.",
                    s.next_run, s.last_run, s.last_result, s.state
                ),
                None => println!("Nothing is scheduled."),
            }
            Ok(())
        }
        ScheduleCommand::Set {
            every,
            on,
            at,
            highest,
            force,
        } => {
            let (hour, minute) = parse_time(at)?;
            let frequency = match every {
                Every::Daily => Frequency::Daily,
                Every::Weekly => {
                    let day = on.as_deref().unwrap_or("sun").to_lowercase();
                    let index = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
                        .iter()
                        .position(|d| *d == day)
                        .ok_or("--on must be mon, tue, wed, thu, fri, sat or sun")?;
                    Frequency::Weekly(u8::try_from(index).map_err(|e| e.to_string())?)
                }
                Every::Monthly => {
                    let day: u8 = on
                        .as_deref()
                        .unwrap_or("1")
                        .parse()
                        .map_err(|_| "--on must be a day from 1 to 28")?;
                    Frequency::Monthly(day)
                }
            };
            let schedule = Schedule {
                frequency,
                hour,
                minute,
                highest_rights: *highest,
            };
            if !schedule.valid() {
                return Err("that schedule is not valid (monthly days are 1 to 28)".to_string());
            }
            let program = std::env::current_exe().map_err(|e| e.to_string())?;
            ask(
                *force,
                &format!(
                    "Run `fusionpc-cli care` {} through Task Scheduler?",
                    schedule.describe()
                ),
            )?;
            let program = sched::prepare_program(&program, schedule.highest_rights)
                .map_err(|e| e.to_string())?;
            sched::set(&runner, &system_env, &program, &schedule).map_err(|e| e.to_string())?;
            println!("Scheduled {}.", schedule.describe());
            Ok(())
        }
        ScheduleCommand::Remove { force } => {
            ask(*force, "Remove the scheduled task?")?;
            sched::remove(&runner, &system_env).map_err(|e| e.to_string())?;
            if let Ok(program_data) = fusionpc_win::system::program_data_folder() {
                sched::remove_protected_copy(&program_data);
            }
            println!("Removed.");
            Ok(())
        }
        ScheduleCommand::Run => {
            sched::run_now(&runner, &system_env).map_err(|e| e.to_string())?;
            println!("Started. See `fusionpc-cli history` for the result.");
            Ok(())
        }
        ScheduleCommand::Rules {
            ids,
            clear,
            only_below,
            optimize,
            health_check,
        } => {
            let path = sched::care_path().ok_or("cannot find your AppData folder")?;
            if *clear
                || !ids.is_empty()
                || only_below.is_some()
                || optimize.is_some()
                || health_check.is_some()
            {
                let mut settings = sched::load_care(&path).map_err(|e| e.to_string())?;
                if *clear {
                    settings = sched::CareSettings::default();
                } else if !ids.is_empty() {
                    settings.rules = ids.clone();
                }
                if let Some(percent) = only_below {
                    if *percent > 99 {
                        return Err("--only-below must be 0 to 99".to_string());
                    }
                    settings.only_when_free_below = (*percent > 0).then_some(*percent);
                }
                if let Some(on) = optimize {
                    settings.optimize_drives = *on;
                }
                if let Some(on) = health_check {
                    settings.health_check = *on;
                }
                sched::save_care(&path, &settings).map_err(|e| e.to_string())?;
            }
            let settings = sched::load_care(&path).map_err(|e| e.to_string())?;
            if settings.optimize_drives {
                println!(
                    "Scheduled care also optimizes the drives (this needs the highest rights)."
                );
            }
            if settings.health_check {
                println!("Scheduled care also runs the health check.");
            }
            if let Some(percent) = settings.only_when_free_below {
                println!(
                    "Scheduled care runs only when the system drive has less than {percent}% free."
                );
            }
            if settings.rules.is_empty() {
                println!("Scheduled care cleans the default rules.");
            } else {
                println!("Scheduled care cleans: {}", settings.rules.join(", "));
            }
            Ok(())
        }
    }
}

/// `fusionpc-cli care`: the clean that scheduled care runs.
pub fn care() -> Result<crate::clean_cmd::Exit, crate::clean_cmd::Failure> {
    use crate::clean_cmd::{CleanArgs, Failure};
    let settings = match fusionpc_core::schedule::care_path() {
        Some(path) => {
            fusionpc_core::schedule::load_care(&path).map_err(|e| Failure::Error(e.to_string()))?
        }
        None => fusionpc_core::schedule::CareSettings::default(),
    };
    // Run as administrator (a task with the highest rights), care cleans only FusionPC's own
    // rules: `care.json` and the person's own rules sit where any of their programs can write.
    let elevated = fusionpc_win::is_elevated() == Some(true);
    if elevated {
        let builtin =
            fusionpc_core::default_catalog().map_err(|e| Failure::Error(e.to_string()))?;
        let ids: Vec<&str> = builtin.rules.iter().map(|r| r.id.as_str()).collect();
        fusionpc_core::schedule::check_elevated_rules(&settings.rules, &ids)
            .map_err(Failure::Error)?;
    }
    if let Ok(usage) = fusionpc_core::disk::system_drive_usage()
        && usage.total > 0
    {
        let free = usage.free as f64 / usage.total as f64;
        if !settings.should_run(free as f32) {
            println!(
                "The system drive has {:.0}% free, so scheduled care is skipping this run.",
                free * 100.0
            );
            return Ok(crate::clean_cmd::Exit::Success);
        }
    }
    let args = CleanArgs {
        catalog: None,
        dry_run: false,
        force: true,
        json: false,
        rules: settings.rules.clone(),
        exclude: Vec::new(),
        confirm_high_risk: false,
        no_restore_point: false,
        verbose: false,
        source: "care",
        builtin_only: elevated,
    };
    let result = crate::clean_cmd::run(&args);
    run_care_extras(&settings);
    result
}

/// The extras of a scheduled run (drive optimizing, the health check), and the note the app shows.
fn run_care_extras(settings: &fusionpc_core::schedule::CareSettings) {
    use fusionpc_core::schedule as sched;
    if !settings.optimize_drives && !settings.health_check {
        return;
    }
    let runner = SystemRunner { env: &system_env };
    let drives: Vec<String> = fusionpc_core::optimize::drives()
        .into_iter()
        .map(|d| d.root)
        .collect();
    let summary = sched::run_extras(
        settings,
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        &drives,
        &|drive| {
            let output = fusionpc_core::optimize::run_defrag(
                &runner,
                &system_env,
                drive,
                fusionpc_core::optimize::Action::Optimize,
            )
            .map_err(|e| e.to_string())?;
            if output.success() {
                Ok(())
            } else {
                Err(output
                    .stdout
                    .trim()
                    .lines()
                    .last()
                    .unwrap_or("it failed")
                    .to_string())
            }
        },
        &|| {
            use fusionpc_core::health::{Severity, SystemProbe, analyze};
            let reg = SystemRegistry;
            let probe = SystemProbe {
                reg: &reg,
                env: &system_env,
                drivers: None,
                days_since_clean: None,
                hardware: None,
                space_trends: Vec::new(),
                boot_seconds: None,
                driver_problems: Vec::new(),
            };
            analyze(&probe, fusionpc_core::system::today())
                .findings
                .into_iter()
                .filter(|f| f.severity >= Severity::Notice)
                .map(|f| f.title)
                .collect()
        },
    );
    for line in &summary.optimized {
        println!("{line}");
    }
    for finding in &summary.findings {
        println!("health: {finding}");
    }
    if let Some(path) = sched::summary_path() {
        let _ = sched::save_summary(&path, &summary);
    }
}

// ----- cleaning history -----

pub fn history(json: bool, clear: bool, force: bool) -> Result<(), String> {
    use fusionpc_core::runlog;
    let path = runlog::default_path().ok_or("cannot find your AppData folder")?;
    if clear {
        ask(force, "Delete the cleaning history?")?;
        runlog::clear(&path).map_err(|e| e.to_string())?;
        println!("History deleted.");
        return Ok(());
    }
    let (runs, skipped) = runlog::load(&path).map_err(|e| e.to_string())?;
    if json {
        return print_json(&runs);
    }
    if runs.is_empty() {
        println!("No cleaning runs yet.");
    }
    for run in runs.iter().rev().take(30) {
        // The day on this PC's calendar: in UTC an evening run is already tomorrow.
        let when = fusionpc_core::dates::Date::local(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(run.time),
        );
        let kind = if run.dry_run { "preview" } else { "cleaned" };
        println!(
            "{when}  {kind:<8} {:>10}  {} ({})",
            human(run.freed),
            plural(run.rules.len(), "rule", "rules"),
            run.source
        );
    }
    if skipped > 0 {
        println!(
            "\n{} could not be read and were skipped.",
            plural(skipped, "line", "lines")
        );
    }
    Ok(())
}

// ----- power plans -----

#[derive(clap::Subcommand)]
pub enum PowerCommand {
    /// The power plans, with the active one marked.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Switch to a plan by its name or id. The one that was active is remembered once.
    Set {
        plan: String,
        #[arg(long)]
        force: bool,
    },
    /// Switch back to the plan that was active before FusionPC first changed it.
    Undo,
    /// Add the Ultimate Performance plan to the list (it uses more power).
    AddUltimate,
}

pub fn power(command: &PowerCommand) -> Result<(), String> {
    use fusionpc_core::power;
    let runner = SystemRunner { env: &system_env };
    let dir = tweak_dir()?;
    match command {
        PowerCommand::List { json } => {
            let plans = power::list(&runner, &system_env).map_err(|e| e.to_string())?;
            if *json {
                return print_json(&plans);
            }
            for p in &plans {
                println!(
                    "{} {}  {}",
                    if p.active { "*" } else { " " },
                    p.guid,
                    p.name
                );
            }
            Ok(())
        }
        PowerCommand::Set { plan, force } => {
            let plans = power::list(&runner, &system_env).map_err(|e| e.to_string())?;
            let wanted = plans
                .iter()
                .find(|p| p.guid.eq_ignore_ascii_case(plan) || p.name.eq_ignore_ascii_case(plan))
                .ok_or_else(|| format!("no power plan {plan:?}; see `fusionpc-cli power list`"))?;
            ask(
                *force,
                &format!("Switch to the {} power plan?", wanted.name),
            )?;
            power::set_active(&runner, &system_env, &wanted.guid, &dir)
                .map_err(|e| e.to_string())?;
            println!(
                "Now using {}. `fusionpc-cli power undo` goes back.",
                wanted.name
            );
            Ok(())
        }
        PowerCommand::Undo => {
            match power::undo(&runner, &system_env, &dir).map_err(|e| e.to_string())? {
                Some(guid) => {
                    println!("Switched back to {guid}.");
                    Ok(())
                }
                None => Err(
                    "FusionPC has not changed the power plan, so there is nothing to put back"
                        .to_string(),
                ),
            }
        }
        PowerCommand::AddUltimate => {
            power::add_ultimate(&runner, &system_env).map_err(|e| e.to_string())?;
            println!("Added. It shows up in `fusionpc-cli power list`.");
            Ok(())
        }
    }
}

// ----- install programs -----

#[derive(clap::Subcommand)]
pub enum InstallCommand {
    /// The programs FusionPC can install, by category.
    List {
        /// Only this category (its id, like `browsers`).
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Programs whose name or description holds every word.
    Search {
        query: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// One program: what it is and the exact winget command that installs it.
    Show { id: String },
    /// The ready-made sets, like `fresh-pc`.
    Sets {
        #[arg(long)]
        json: bool,
    },
    /// What FusionPC's own installs added to the PC, program by program.
    Recorded {
        #[arg(long)]
        json: bool,
    },
    /// Install programs by id, or a whole set, one after another through winget. What each one
    /// adds is recorded, for a complete uninstall later.
    Run {
        ids: Vec<String>,
        /// Install every program of this set (its id or name).
        #[arg(long)]
        set: Option<String>,
        /// Print the winget commands without running them.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        force: bool,
    },
}

pub fn install(command: &InstallCommand) -> Result<(), String> {
    use fusionpc_core::install;
    let catalog = install::catalog();
    let line = |p: &install::Program| {
        println!("{:<36} {:<26} {}", p.id, p.name, p.description);
    };
    match command {
        InstallCommand::List { category, json } => {
            let shown: Vec<&install::Program> = catalog
                .programs
                .iter()
                .filter(|p| category.as_deref().is_none_or(|c| p.category == c))
                .collect();
            if *json {
                return print_json(&shown);
            }
            if shown.is_empty() {
                return Err(format!(
                    "no category called {}; the categories are {}",
                    category.as_deref().unwrap_or(""),
                    catalog
                        .categories
                        .iter()
                        .map(|c| c.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            for group in &catalog.categories {
                let inside: Vec<&&install::Program> =
                    shown.iter().filter(|p| p.category == group.id).collect();
                if inside.is_empty() {
                    continue;
                }
                println!("{} ({})", group.name, group.id);
                for p in inside {
                    line(p);
                }
                println!();
            }
            Ok(())
        }
        InstallCommand::Search { query, json } => {
            let found = catalog.search(&query.join(" "));
            if *json {
                return print_json(&found);
            }
            if found.is_empty() {
                println!(
                    "Nothing in the list matches. `fusionpc-cli install list` shows everything."
                );
            }
            for p in found {
                line(p);
            }
            Ok(())
        }
        InstallCommand::Show { id } => {
            let p = catalog.find(id).ok_or_else(|| {
                format!("{id} is not in the list; try `fusionpc-cli install search`")
            })?;
            println!("{} ({})", p.name, p.id);
            println!("{}", p.description);
            println!("Category: {}", catalog.category_name(&p.category));
            println!("Website: {}", p.homepage);
            println!("Installs: {}", install::describe(&p.id).unwrap_or_default());
            Ok(())
        }
        InstallCommand::Sets { json } => {
            if *json {
                return print_json(&catalog.sets);
            }
            for set in &catalog.sets {
                println!("{:<16} {} - {}", set.id, set.name, set.description);
                println!("{:<16} {}", "", set.programs.join(", "));
            }
            Ok(())
        }
        InstallCommand::Recorded { json } => {
            let records = fusionpc_core::installed::default_path(&system_env)
                .map(|p| fusionpc_core::installed::load(&p))
                .transpose()
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            if *json {
                return print_json(&records);
            }
            if records.is_empty() {
                println!("FusionPC has not installed anything yet.");
            }
            for r in &records {
                println!(
                    "{} ({}): {}",
                    r.name,
                    r.id,
                    plural(r.added.len(), "thing added", "things added")
                );
                let a = &r.added;
                for (label, items) in [
                    ("folder", &a.folders),
                    ("shortcut", &a.shortcuts),
                    ("uninstall entry", &a.uninstall_keys),
                    ("app path", &a.app_paths),
                    ("starts with Windows", &a.run_entries),
                    ("service", &a.services),
                    ("scheduled task", &a.tasks),
                ] {
                    for item in items {
                        println!("  {label}: {item}");
                    }
                }
            }
            Ok(())
        }
        InstallCommand::Run {
            ids,
            set,
            dry_run,
            force,
        } => {
            let mut chosen: Vec<String> = Vec::new();
            if let Some(name) = set {
                let found = catalog.set(name).ok_or_else(|| {
                    format!("no set called {name}; see `fusionpc-cli install sets`")
                })?;
                chosen.extend(found.programs.iter().cloned());
            }
            for id in ids {
                let p = catalog.find(id).ok_or_else(|| {
                    format!("{id} is not in the list; try `fusionpc-cli install search`")
                })?;
                chosen.push(p.id.clone());
            }
            chosen.dedup();
            if chosen.is_empty() {
                return Err("name programs to install, or a set with --set".into());
            }
            if *dry_run {
                for id in &chosen {
                    println!("{}", install::describe(id).unwrap_or_default());
                }
                return Ok(());
            }
            ask(
                *force,
                &format!(
                    "Install {} through WinGet? Some may ask for administrator rights.",
                    plural(chosen.len(), "program", "programs")
                ),
            )?;
            let mut failed = 0;
            for id in &chosen {
                let (result, problem) = install::install_on_this_pc(id);
                match result {
                    Ok(()) => println!("Installed {id}."),
                    Err(e) => {
                        failed += 1;
                        println!("{id} was not installed: {e}");
                    }
                }
                if let Some(problem) = problem {
                    println!("  {problem}");
                }
            }
            if failed == 0 {
                Ok(())
            } else {
                Err(format!(
                    "{} not installed",
                    plural(failed, "program was", "programs were")
                ))
            }
        }
    }
}

// ----- software updates -----

#[derive(clap::Subcommand)]
pub enum SelfUpdateCommand {
    /// Ask the release feed whether a newer FusionPC exists.
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Download the newer version's installer and check its SHA-256 and signature.
    Download,
    /// Check the downloaded installer again and start it.
    Install {
        #[arg(long)]
        force: bool,
    },
}

fn describe_update(status: &fusionpc_core::selfupdate::Status, installs: bool) -> String {
    use fusionpc_core::selfupdate::State;
    let (version, page) = status
        .release
        .as_ref()
        .map_or((String::new(), String::new()), |r| {
            (r.version.clone(), r.page.clone())
        });
    match &status.state {
        State::NotSetUp => "Updates are not set up: FusionPC has no release page to ask.".into(),
        State::UpToDate => format!("FusionPC {} is up to date.", env!("CARGO_PKG_VERSION")),
        State::ReadyToDownload if !installs => {
            format!("FusionPC {version} is available. Download it from its release page: {page}")
        }
        State::ReadyToDownload => {
            format!("FusionPC {version} is available. `fusionpc-cli self-update download` gets it.")
        }
        State::ReadyToInstall => format!(
            "FusionPC {version} is downloaded and checked. `fusionpc-cli self-update install` starts it."
        ),
        State::NetworkError(why) => format!("The release feed could not be asked: {why}"),
        State::ErrorDownloading(why) => format!("The download did not pass: {why}"),
    }
}

pub fn context_menu(words: &[String]) -> Result<(), String> {
    use fusionpc_core::contextmenu;
    let reg = SystemRegistry;
    let entries = contextmenu::scan(&reg, &contextmenu::windows_dir());
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] => {
            if entries.is_empty() {
                println!("No program adds anything to the right-click menu.");
            }
            for e in &entries {
                println!(
                    "  {:<7}{}  ({}; {}){}",
                    if e.hidden { "hidden" } else { "shown" },
                    e.label,
                    e.places_text(),
                    e.id,
                    if e.needs_admin {
                        " (administrator)"
                    } else {
                        ""
                    }
                );
            }
            Ok(())
        }
        [verb @ ("hide" | "show"), name @ ..] if !name.is_empty() => {
            let name = name.join(" ");
            let entry = contextmenu::find(&entries, &name).ok_or_else(|| {
                format!("no right-click entry called {name:?}; see `fusionpc-cli context-menu`")
            })?;
            let message =
                contextmenu::set_shown(&reg, entry, *verb == "show").map_err(|e| e.to_string())?;
            println!(
                "{message}. New File Explorer windows show the change; sign out if an extension still shows."
            );
            Ok(())
        }
        _ => Err(
            "use `fusionpc-cli context-menu`, `fusionpc-cli context-menu hide NAME` or `show NAME`"
                .into(),
        ),
    }
}

pub fn dns(words: &[String]) -> Result<(), String> {
    use fusionpc_core::dns::{self, Current};
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    if words.is_empty() {
        match dns::current(&system_env).map_err(|e| e.to_string())? {
            Current::Automatic => println!("Automatic: the network's own DNS."),
            Current::Provider(p) => println!("{}, encrypted when Windows can.", p.name),
            Current::Other(servers) => println!("Set by hand: {servers}"),
        }
        println!(
            "Choices: automatic, {}",
            dns::PROVIDERS
                .iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
                .join(", ")
        );
        return Ok(());
    }
    if words == ["speed"] {
        let timings = dns::speed_test_here().map_err(|e| e.to_string())?;
        println!("{}", dns::speed_line(&timings));
        println!("{}", dns::SPEED_NOTE);
        return Ok(());
    }
    let mut args = vec!["dns".to_string()];
    args.extend(words.iter().map(|w| (*w).to_string()));
    let as_str: Vec<&str> = args.iter().map(String::as_str).collect();
    if !dns::allowed(&as_str) {
        return Err(
            "use `fusionpc-cli dns use cloudflare|quad9|google`, `fusionpc-cli dns automatic` or `fusionpc-cli dns speed`"
                .into(),
        );
    }
    use fusionpc_core::process::CommandRunner;
    let runner = SystemRunner { env: &system_env };
    let program = fusionpc_core::commands::resolve_system_program(
        fusionpc_core::builtin::PROGRAM,
        &system_env,
    )
    .map_err(|e| format!("{e:?}"))?;
    let output = runner
        .run(&program, &args, std::time::Duration::from_secs(60))
        .map_err(|e| e.to_string())?;
    if output.success() {
        println!("DNS: {}.", output.stdout.trim());
        Ok(())
    } else {
        Err(output.last_line())
    }
}

/// Lists the reviewed Windows features and how each stands, or switches one on or off.
pub fn features(words: &[String], json: bool) -> Result<(), String> {
    use fusionpc_core::features;
    match words
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => {
            let list = features::read(&system_env).map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    "Windows lists its features to administrators only: run this from a terminal started as administrator".to_string()
                } else {
                    e.to_string()
                }
            })?;
            if json {
                return print_json(&list);
            }
            for status in &list {
                let state = if status.absent {
                    "not offered here"
                } else if status.on {
                    "on"
                } else if status.partly {
                    "partly on"
                } else {
                    "off"
                };
                println!(
                    "{:<20} {:<11} {}",
                    status.entry.id, state, status.entry.name
                );
            }
            println!("Switch one with `fusionpc-cli features on ID` or `fusionpc-cli features off ID`.");
            Ok(())
        }
        [verb @ ("on" | "off"), id] => {
            if !features::allowed(&["feature", verb, id]) {
                return Err(format!(
                    "`{id}` is not one of the features; `fusionpc-cli features` lists them"
                ));
            }
            println!("{}", features::switch(id, *verb == "on")?);
            Ok(())
        }
        _ => Err(
            "use `fusionpc-cli features`, `fusionpc-cli features on ID` or `fusionpc-cli features off ID`"
                .into(),
        ),
    }
}

/// What `fusionpc-cli security` with no words prints: the switches it takes.
const SECURITY_HELP: &str = "\
Switches Windows Security's protections, as the app's Security page does. Each needs administrator
rights. What leaves the PC open (the firewall or real-time protection off, memory integrity off,
Remote Desktop on, User Account Control set to never notify) also needs --yes.

  firewall on|off MASK            1 domain, 2 private, 4 public networks; 7 is all three
  defender realtime|pua|samples|ransomware|network|cloud on|off
  defender update                 Defender's newest definitions
  defender scan quick|full        start a scan (it goes on by itself)
  smartscreen|smartscreen-store|smartscreen-edge-pua|driver-blocklist|lsa on|off
  autoplay block|allow
  uac default                     User Account Control back to Windows' default
  uac level always|default|nodim|never
  rdp on|off                      whether other PCs may connect with Remote Desktop
  memory-integrity off            switching it on is done in Windows Security, which checks the drivers

Example: fusionpc-cli security defender pua on";

/// Switches one of Windows Security's protections, through the same FusionPC step the app runs,
/// so the allowlist and the audit log apply. With no words, says what it takes.
pub fn security(words: &[String], yes: bool) -> Result<(), String> {
    if words.is_empty() {
        println!("{SECURITY_HELP}");
        return Ok(());
    }
    let args: Vec<&str> = words.iter().map(String::as_str).collect();
    if !fusionpc_core::protect::allowed(&args) {
        return Err(format!(
            "`{}` is not one of the switches; `fusionpc-cli security` lists them",
            args.join(" ")
        ));
    }
    if fusionpc_core::protect::leaves_open(&args) && !yes {
        return Err(format!(
            "`{}` leaves this PC open; add --yes if that is what you want",
            args.join(" ")
        ));
    }
    use fusionpc_core::process::CommandRunner;
    let runner = SystemRunner { env: &system_env };
    let program = fusionpc_core::commands::resolve_system_program(
        fusionpc_core::builtin::PROGRAM,
        &system_env,
    )
    .map_err(|e| format!("{e:?}"))?;
    let output = runner
        .run(&program, words, std::time::Duration::from_secs(6 * 3600))
        .map_err(|e| e.to_string())?;
    if output.success() {
        let said = output.stdout.trim();
        println!("{}", if said.is_empty() { "Done." } else { said });
        Ok(())
    } else {
        Err(output.last_line())
    }
}

/// Runs a Defender scan to its end, or with `stop` stops the running one, through FusionPC's own
/// action, so it is in the audit log.
pub fn defender_scan(kind: &str) -> Result<(), String> {
    use fusionpc_core::process::CommandRunner;
    let runner = SystemRunner { env: &system_env };
    let program = fusionpc_core::commands::resolve_system_program(
        fusionpc_core::builtin::PROGRAM,
        &system_env,
    )
    .map_err(|e| format!("{e:?}"))?;
    let args: Vec<String> = if kind == "stop" {
        vec!["defender".to_string(), "stop-scan".to_string()]
    } else {
        vec!["defender".to_string(), "scan".to_string(), kind.to_string()]
    };
    let output = runner
        .run(&program, &args, std::time::Duration::from_secs(12 * 3600))
        .map_err(|e| e.to_string())?;
    if output.success() {
        Ok(())
    } else {
        Err(output.last_line())
    }
}

pub fn device_backups() -> Result<(), String> {
    use fusionpc_core::devicebackups;
    let devicebackups::Found { backups, problems } = devicebackups::on_this_pc();
    if backups.is_empty() && problems.is_empty() {
        println!("No iPhone or iPad backups on this PC.");
        return Ok(());
    }
    for backup in &backups {
        println!(
            "{}: {}\n  {}",
            devicebackups::title(backup),
            devicebackups::detail(backup),
            backup.folder.display()
        );
    }
    if !backups.is_empty() {
        println!();
        println!("{}", devicebackups::HOW_TO_DELETE);
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

pub fn reserves(words: &[String]) -> Result<(), String> {
    use fusionpc_core::reserves;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let args: Vec<String> = match words.as_slice() {
        [] => {
            match reserves::hibernation(&system_env) {
                Ok(state) => println!(
                    "Hibernation: {}. {}",
                    if state.on { "on" } else { "off" },
                    reserves::hibernation_detail(&state)
                ),
                Err(e) => println!("Hibernation: Windows would not say ({e})."),
            }
            match reserves::reserved_storage(&system_env) {
                Ok(on) => println!(
                    "Reserved storage: {}. {}",
                    if on { "on" } else { "off" },
                    reserves::reserved_detail(on)
                ),
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    println!("Reserved storage: needs administrator rights to read.");
                }
                Err(e) => println!("Reserved storage: Windows would not say ({e})."),
            }
            return Ok(());
        }
        ["hibernation", state @ ("on" | "off")] => vec!["hibernate".into(), (*state).into()],
        ["reserved-storage", state @ ("on" | "off")] => {
            vec!["reserved-storage".into(), (*state).into()]
        }
        _ => {
            return Err(
                "use `fusionpc-cli reserves`, `fusionpc-cli reserves hibernation on|off` or `fusionpc-cli reserves reserved-storage on|off`".into(),
            );
        }
    };
    use fusionpc_core::process::CommandRunner;
    let runner = SystemRunner { env: &system_env };
    let program = fusionpc_core::commands::resolve_system_program(
        fusionpc_core::builtin::PROGRAM,
        &system_env,
    )
    .map_err(|e| format!("{e:?}"))?;
    let output = runner
        .run(&program, &args, std::time::Duration::from_secs(120))
        .map_err(|e| e.to_string())?;
    if output.success() {
        println!(
            "{}.",
            fusionpc_core::builtin::describe(&args.iter().map(String::as_str).collect::<Vec<_>>())
                .unwrap_or_else(|| "Done".into())
        );
        Ok(())
    } else {
        Err(output.last_line())
    }
}

pub fn self_update(command: &SelfUpdateCommand) -> Result<(), String> {
    use fusionpc_core::selfupdate;
    let folder = selfupdate::folder(&system_env).ok_or("LOCALAPPDATA is not set")?;
    let source = selfupdate::source(&system_env);
    let installs = source.as_ref().is_some_and(selfupdate::Source::can_install);
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    match command {
        SelfUpdateCommand::Check { json } => {
            let status = selfupdate::check(source.as_ref(), &folder, now, &selfupdate::fetch_feed);
            if *json {
                return print_json(&status);
            }
            println!("{}", describe_update(&status, installs));
            Ok(())
        }
        SelfUpdateCommand::Download => {
            let source = source.ok_or("updates are not set up yet")?;
            if !installs {
                return Err(selfupdate::NOT_SIGNED.into());
            }
            if selfupdate::load(&folder).available().is_none() {
                return Err(
                    "there is no newer version; run `fusionpc-cli self-update check` first".into(),
                );
            }
            let status = selfupdate::download(
                &source,
                &folder,
                selfupdate::current_install_kind(),
                &mut |got, total| {
                    if let Some(total) = total.filter(|t| *t > 0) {
                        eprint!("\r{}%", got * 100 / total);
                    }
                },
            );
            eprintln!();
            println!("{}", describe_update(&status, installs));
            match status.state {
                selfupdate::State::ReadyToInstall => Ok(()),
                _ => Err("not downloaded".into()),
            }
        }
        SelfUpdateCommand::Install { force } => {
            let source = source.ok_or("updates are not set up yet")?;
            if !installs {
                return Err(selfupdate::NOT_SIGNED.into());
            }
            ask(*force, "Start the FusionPC installer now?")?;
            selfupdate::install(&source, &folder, selfupdate::current_install_kind())?;
            println!("The installer is starting.");
            Ok(())
        }
    }
}

#[derive(clap::Subcommand)]
pub enum UpdatesCommand {
    /// Programs that have a newer version available.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Update one program by its id (as shown by `list`), or every one with --all (but the
    /// Microsoft Store's apps, which the Store updates). winget does the download.
    Apply {
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        id: Option<String>,
        /// Every program with a newer version, one after another, with a result for each.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        force: bool,
    },
}

pub fn updates(command: &UpdatesCommand) -> Result<(), String> {
    match command {
        UpdatesCommand::List { json } => {
            let list = fusionpc_core::updater::list().map_err(|e| e.to_string())?;
            if *json {
                return print_json(&list);
            }
            if list.is_empty() {
                println!("Everything winget knows about is up to date.");
                return Ok(());
            }
            for u in &list {
                println!(
                    "{:<40} {:<32} {} -> {}",
                    u.name, u.id, u.version, u.available
                );
            }
            println!("\n{}", plural(list.len(), "update", "updates"));
            Ok(())
        }
        UpdatesCommand::Apply {
            id: None, force, ..
        } => update_all(*force),
        UpdatesCommand::Apply {
            id: Some(id),
            force,
            ..
        } => {
            if !fusionpc_core::updater::valid_id(id) {
                return Err(format!(
                    "{id:?} is not a package id; see `fusionpc-cli updates list`"
                ));
            }
            ask(
                *force,
                &format!("Update {id} through WinGet? It may ask to close the program."),
            )?;
            fusionpc_core::updater::upgrade(id).map_err(|e| e.to_string())?;
            println!("Updated.");
            Ok(())
        }
    }
}

/// `updates apply --all`: the review, a question, then each program in turn with its result.
fn update_all(force: bool) -> Result<(), String> {
    let list = fusionpc_core::updater::list().map_err(|e| e.to_string())?;
    update_all_with(
        &list,
        &mut io::stdout().lock(),
        &|prompt| ask(force, prompt),
        &|update| fusionpc_core::updater::upgrade_reviewed(update).map_err(|e| e.to_string()),
    )
}

/// [`update_all`] with the listing given and the question and the updating passed in, so tests
/// ask nothing and update nothing.
fn update_all_with(
    list: &[fusionpc_core::updater::Update],
    out: &mut dyn io::Write,
    ask: &dyn Fn(&str) -> Result<(), String>,
    upgrade: &dyn Fn(&fusionpc_core::updater::Update) -> Result<(), String>,
) -> Result<(), String> {
    use fusionpc_core::updater;
    let every = updater::update_all(list);
    let mut said = Vec::new();
    if every.is_empty() {
        said.push("Nothing to update.".to_string());
    } else {
        said.push("Will update, one after another:".to_string());
        said.extend(
            updater::review_lines(&every)
                .iter()
                .map(|l| format!("  {l}")),
        );
    }
    said.extend(updater::left_out_lines(list));
    for line in said {
        writeln!(out, "{line}").map_err(|e| e.to_string())?;
    }
    if every.is_empty() {
        return Ok(());
    }
    ask("\nUpdate them through WinGet? Updates cannot be put back.")?;
    let mut done = Vec::new();
    for (at, update) in every.iter().enumerate() {
        writeln!(
            out,
            "Updating {} ({} of {})...",
            update.name,
            at + 1,
            every.len()
        )
        .map_err(|e| e.to_string())?;
        done.push((update.name.clone(), upgrade(update)));
    }
    let (headline, lines) = updater::done_lines(&done, every.len());
    for (line, _) in &lines {
        writeln!(out, "  {line}").map_err(|e| e.to_string())?;
    }
    if let Some(headline) = headline {
        writeln!(out, "{headline}").map_err(|e| e.to_string())?;
    }
    let failed = lines.iter().filter(|(_, failed)| *failed).count();
    if failed == 0 {
        Ok(())
    } else {
        Err(format!(
            "{} could not be updated",
            plural(failed, "program", "programs")
        ))
    }
}

// ----- browser extensions -----

#[derive(clap::Subcommand, Debug)]
pub enum ExtensionEntriesCommand {
    /// List the extensions programs registered in the registry.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Remove an entry by extension id; a copy is kept so `put-back` can restore it.
    Remove {
        id: String,
        #[arg(long)]
        force: bool,
    },
    /// List the removed entries whose copy is kept.
    Removed,
    /// Put a removed entry back exactly as it was.
    PutBack {
        id: String,
        #[arg(long)]
        force: bool,
    },
}

fn entry_line(e: &fusionpc_core::extregs::Registration) -> String {
    let policy = if e.policy { "  [policy]" } else { "" };
    let gone = if e.file_gone(&|p: &Path| p.exists()) {
        "  [its file is gone]"
    } else {
        ""
    };
    format!(
        "{:<8} {:<34} {}{policy}{gone}\n         {}",
        e.browser.label(),
        e.id,
        e.source,
        e.place()
    )
}

pub fn extension_entries(command: &ExtensionEntriesCommand) -> Result<(), String> {
    use fusionpc_core::extregs;
    let reg = SystemRegistry;
    let one = |count: usize, id: &str, list: &str| match count {
        1 => Ok(()),
        0 => Err(format!(
            "no entry for {id:?}; see `fusionpc-cli extension-entries {list}`"
        )),
        _ => Err(format!(
            "{id:?} is registered in several places; remove it from the app"
        )),
    };
    match command {
        ExtensionEntriesCommand::List { json } => {
            let list = extregs::list(&reg);
            if *json {
                return print_json(&list);
            }
            if list.is_empty() {
                println!("No program has registered a browser extension.");
            }
            for e in &list {
                println!("{}", entry_line(e));
            }
            Ok(())
        }
        ExtensionEntriesCommand::Remove { id, force } => {
            let list = extregs::list(&reg);
            let matches: Vec<_> = list
                .iter()
                .filter(|e| e.id.eq_ignore_ascii_case(id))
                .collect();
            one(matches.len(), id, "list")?;
            let entry = *matches.first().ok_or("no entry")?;
            ask(
                *force,
                &format!(
                    "Remove the entry that makes {} install {}?",
                    entry.browser.label(),
                    entry.id
                ),
            )?;
            let file = extregs::file_for(entry).map_err(|e| e.to_string())?;
            extregs::remove(&reg, entry, &file, std::time::SystemTime::now())
                .map_err(|e| e.to_string())?;
            println!(
                "Removed {}. Now remove the extension itself in {} ({}). \
                 `fusionpc-cli extension-entries put-back {}` puts the entry back.",
                entry.place(),
                entry.browser.label(),
                entry.browser.page(),
                entry.id
            );
            Ok(())
        }
        ExtensionEntriesCommand::Removed => {
            let kept = extregs::all_kept();
            if kept.is_empty() {
                println!("No removed extension entry is kept.");
            }
            for (k, _) in &kept {
                println!("{}", entry_line(&k.entry));
            }
            Ok(())
        }
        ExtensionEntriesCommand::PutBack { id, force } => {
            let kept = extregs::all_kept();
            let matches: Vec<_> = kept
                .iter()
                .filter(|(k, _)| k.entry.id.eq_ignore_ascii_case(id))
                .collect();
            one(matches.len(), id, "removed")?;
            let (k, file) = *matches.first().ok_or("no entry")?;
            ask(
                *force,
                &format!(
                    "Put back the entry that makes {} install {}?",
                    k.entry.browser.label(),
                    k.entry.id
                ),
            )?;
            let protected = fusionpc_core::regclean::is_protected_backup(file);
            extregs::put_back(&reg, file, &k.entry, protected).map_err(|e| e.to_string())?;
            println!("Put back {}", k.entry.place());
            Ok(())
        }
    }
}

pub fn extensions(json: bool) -> Result<(), String> {
    let list = fusionpc_core::extensions::list(&system_env);
    if json {
        return print_json(&list);
    }
    if list.is_empty() {
        println!("No browser extensions found.");
        return Ok(());
    }
    for e in &list {
        let state = if e.enabled { "on " } else { "off" };
        let broad = if e.all_sites {
            "  [reads every site]"
        } else {
            ""
        };
        println!(
            "{state}  {:<8} {:<12} {:<36} {}{broad}",
            e.browser.label(),
            e.profile,
            e.name,
            e.version
        );
    }
    println!(
        "\n{}. Remove or switch them off in the browser's own extensions page.",
        plural(list.len(), "extension", "extensions")
    );
    Ok(())
}

// ----- background tasks and services -----

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum OnOff {
    On,
    Off,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum ServiceStart {
    /// Starts with Windows.
    Auto,
    /// Starts a little after Windows has finished starting.
    Delayed,
    /// Starts only when something needs it.
    Manual,
}

#[derive(clap::Subcommand)]
pub enum BackgroundCommand {
    /// Scheduled tasks that run at sign-in or boot.
    Tasks {
        #[arg(long)]
        json: bool,
    },
    /// Switch one of those tasks on or off (Windows' own tasks are refused).
    Task {
        /// The task's name, or `\Folder\Name` if the name is not unique.
        name: String,
        #[arg(value_enum)]
        state: OnOff,
        #[arg(long)]
        force: bool,
    },
    /// Services that are not part of Windows (or all of them with --all).
    Services {
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// The short reviewed list of Windows services that can wait until they are needed.
    Suggested {
        #[arg(long)]
        json: bool,
    },
    /// Set one of the suggested services to start only when needed (the original is remembered).
    Defer {
        name: String,
        #[arg(long)]
        force: bool,
    },
    /// Put a service you deferred back to how it started before.
    Undefer { name: String },
    /// Make a service start automatically, or only when needed. It is not stopped or removed.
    Service {
        name: String,
        #[arg(value_enum)]
        start: ServiceStart,
        #[arg(long)]
        force: bool,
    },
}

pub fn background(command: &BackgroundCommand) -> Result<(), String> {
    let runner = SystemRunner { env: &system_env };
    match command {
        BackgroundCommand::Tasks { json } => {
            let list = bg::tasks(&system_env).map_err(|e| e.to_string())?;
            if *json {
                return print_json(&list);
            }
            for task in &list {
                let state = if task.enabled { "on " } else { "off" };
                let note = if task.is_windows() { "  (Windows)" } else { "" };
                println!(
                    "{state}  {:<60} {}{note}",
                    task.full_name(),
                    task.triggers.join(",")
                );
            }
            println!("\n{}", plural(list.len(), "task", "tasks"));
            Ok(())
        }
        BackgroundCommand::Task { name, state, force } => {
            let list = bg::tasks(&system_env).map_err(|e| e.to_string())?;
            let matches: Vec<&bg::Task> = list
                .iter()
                .filter(|t| {
                    t.full_name().eq_ignore_ascii_case(name) || t.name.eq_ignore_ascii_case(name)
                })
                .collect();
            let task = match matches.as_slice() {
                [one] => *one,
                [] => {
                    return Err(format!(
                        "no task named {name:?}; see `fusionpc-cli background tasks`"
                    ));
                }
                _ => {
                    return Err(format!(
                        "several tasks are named {name:?}; give \\Folder\\Name"
                    ));
                }
            };
            let enable = matches!(state, OnOff::On);
            ask(
                *force,
                &format!(
                    "Switch {} {}?",
                    task.full_name(),
                    if enable { "on" } else { "off" }
                ),
            )?;
            bg::set_task(&runner, &system_env, task, enable).map_err(|e| e.to_string())?;
            println!("Done.");
            Ok(())
        }
        BackgroundCommand::Services { all, json } => {
            let list = bg::services(&system_env).map_err(|e| e.to_string())?;
            let shown: Vec<&bg::Service> = list.iter().filter(|s| *all || s.third_party).collect();
            if *json {
                return print_json(&shown);
            }
            for s in &shown {
                let start = match s.start {
                    bg::StartMode::Auto if s.delayed => "delayed ",
                    bg::StartMode::Auto => "auto    ",
                    bg::StartMode::Manual => "manual  ",
                    bg::StartMode::Disabled => "disabled",
                };
                let run = if s.running { "running" } else { "stopped" };
                println!("{start} {run}  {:<36} {}", s.name, s.display);
            }
            println!("\n{}", plural(shown.len(), "service", "services"));
            Ok(())
        }
        BackgroundCommand::Suggested { json } => {
            let installed = bg::services(&system_env).map_err(|e| e.to_string())?;
            let list = fusionpc_core::tuning::status(&installed, &tweak_dir()?)
                .map_err(|e| e.to_string())?;
            if *json {
                return print_json(&list);
            }
            for s in &list {
                let state = if !s.present {
                    "not on this PC"
                } else if s.changed {
                    "deferred by FusionPC"
                } else if s.manual {
                    "already manual"
                } else {
                    "automatic"
                };
                println!("{:<12} {:<44} {state}", s.name, s.display);
                println!("             {}", s.why);
                println!("             Cost: {}", s.cost);
            }
            Ok(())
        }
        BackgroundCommand::Defer { name, force } => {
            let candidate = fusionpc_core::tuning::find(name).ok_or(
                "that service is not on the suggested list; see `fusionpc-cli background suggested`",
            )?;
            ask(
                *force,
                &format!(
                    "Let {} start only when needed? Cost: {}",
                    candidate.display, candidate.cost
                ),
            )?;
            let installed = bg::services(&system_env).map_err(|e| e.to_string())?;
            fusionpc_core::tuning::set_manual(
                &SystemRegistry,
                &runner,
                &system_env,
                &installed,
                name,
                &tweak_dir()?,
            )
            .map_err(|e| e.to_string())?;
            println!("Done. It takes effect at the next start of Windows; `undefer` puts it back.");
            Ok(())
        }
        BackgroundCommand::Undefer { name } => {
            fusionpc_core::tuning::restore(&runner, &system_env, name, &tweak_dir()?)
                .map_err(|e| e.to_string())?;
            println!("Put back.");
            Ok(())
        }
        BackgroundCommand::Service { name, start, force } => {
            let list = bg::services(&system_env).map_err(|e| e.to_string())?;
            let service = list
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| format!("no service named {name:?}"))?;
            let auto = matches!(start, ServiceStart::Auto);
            ask(
                *force,
                &format!(
                    "Make {} start {}?",
                    service.display,
                    match start {
                        ServiceStart::Auto => "automatically",
                        ServiceStart::Delayed => "a little after Windows has started",
                        ServiceStart::Manual => "only when needed",
                    }
                ),
            )?;
            if matches!(start, ServiceStart::Delayed) {
                bg::set_service_delayed(&runner, &system_env, service)
                    .map_err(|e| e.to_string())?;
            } else {
                bg::set_service(&runner, &system_env, service, auto).map_err(|e| e.to_string())?;
            }
            println!("Done. It takes effect at the next start of Windows.");
            Ok(())
        }
    }
}

// ----- shared -----

fn print_json<T: serde::Serialize>(value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    println!("{text}");
    Ok(())
}

/// Asks to proceed. `--force` skips the question; without a terminal and without `--force` this
/// refuses.
pub(crate) fn ask(force: bool, prompt: &str) -> Result<(), String> {
    if force {
        return Ok(());
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(
            "refusing to change anything without a confirmation; run in a terminal or pass --force"
                .to_string(),
        );
    }
    let yes = confirm(&mut io::stdin().lock(), &mut io::stdout().lock(), prompt)
        .map_err(|e| e.to_string())?;
    if yes {
        Ok(())
    } else {
        Err("cancelled; nothing was changed".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_all_reviews_asks_then_updates_each_and_says_how_each_went() {
        use fusionpc_core::updater::Update;
        let update = |name: &str, id: &str, source: &str| Update {
            name: name.into(),
            id: id.into(),
            version: "1.0".into(),
            available: "2.0".into(),
            source: source.into(),
        };
        let list = [
            update("Firefox", "Mozilla.Firefox", "winget"),
            update("7-Zip", "7zip.7zip", "winget"),
            update("Teams", "9WZDNCRFJ3QQ", "msstore"),
        ];
        let tried = std::cell::RefCell::new(Vec::new());
        let upgrade = |u: &Update| {
            tried.borrow_mut().push(u.id.clone());
            if u.id == "7zip.7zip" {
                Err("WinGet says no".to_string())
            } else {
                Ok(())
            }
        };
        let mut out = Vec::new();
        let result = update_all_with(&list, &mut out, &|_| Ok(()), &upgrade);
        let said = String::from_utf8(out).expect("text");
        assert_eq!(
            result,
            Err("1 program could not be updated".into()),
            "{said}"
        );
        assert!(
            said.contains("Firefox: 1.0 \u{2192} 2.0 (from winget)"),
            "{said}"
        );
        assert!(said.contains("Microsoft Store"), "{said}");
        assert!(said.contains("Updating 7-Zip (2 of 2)..."), "{said}");
        // The Store's app is never tried.
        assert_eq!(tried.into_inner(), ["Mozilla.Firefox", "7zip.7zip"]);

        // A No to the question updates nothing.
        let mut out = Vec::new();
        let no = update_all_with(&list, &mut out, &|_| Err("cancelled".into()), &|_| {
            panic!("nothing is updated after a No")
        });
        assert_eq!(no, Err("cancelled".into()));

        // Nothing to update: no question at all.
        let mut out = Vec::new();
        let none = update_all_with(&list[2..], &mut out, &|_| panic!("no question"), &|_| {
            panic!("nothing to update")
        });
        assert_eq!(none, Ok(()));
        assert!(
            String::from_utf8(out)
                .expect("text")
                .contains("Nothing to update.")
        );
    }

    #[test]
    fn a_failed_force_delete_reads_like_every_other_error_line() {
        assert_eq!(
            clause("It could not be removed (it may need administrator rights)."),
            "it could not be removed (it may need administrator rights)"
        );
        assert_eq!(clause("already a clause"), "already a clause");
        assert_eq!(clause(""), "");
    }
}
