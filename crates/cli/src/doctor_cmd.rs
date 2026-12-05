//! `fusionpc-cli doctor`, `fusionpc-cli version` and `fusionpc-cli completions`: the small commands that help
//! with the program itself rather than the PC.

use std::path::PathBuf;

use clap::CommandFactory;
use fusionpc_core::commands::{allowed_programs, resolve_system_program};
use fusionpc_core::system_env;
use serde::Serialize;

/// The shape of the `--json` output. Fields are only ever added, never renamed or removed, while
/// this number stays the same.
pub const JSON_FORMAT: u32 = 1;

#[derive(Serialize)]
struct Check {
    ok: bool,
    /// A problem that stops something from working (as opposed to a note).
    problem: bool,
    what: String,
    detail: String,
}

fn check(ok: bool, problem_if_not_ok: bool, what: &str, detail: impl Into<String>) -> Check {
    Check {
        ok,
        problem: !ok && problem_if_not_ok,
        what: what.to_string(),
        detail: detail.into(),
    }
}

fn data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("FusionPC"))
}

/// Whether the file is missing (fine) or holds valid JSON.
fn json_file(path: &std::path::Path) -> Result<bool, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<serde_json::Value>(&text)
            .map(|_| true)
            .map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

fn checks() -> Vec<Check> {
    let mut out = Vec::new();
    let info = fusionpc_core::system::read_here();
    out.push(check(true, false, "Windows", info.summary()));
    out.push(check(
        true,
        false,
        "Rights",
        match fusionpc_win::is_elevated() {
            Some(true) => "running as administrator",
            Some(false) => "not running as administrator (some tools need it)",
            None => "could not tell",
        },
    ));

    // The Windows programs FusionPC may start. WinGet's `winget.exe` has its own line below.
    let missing: Vec<String> = allowed_programs()
        .into_iter()
        .filter(|name| name != "winget.exe")
        .filter(|name| resolve_system_program(name, &system_env).is_err())
        .collect();
    out.push(check(
        missing.is_empty(),
        true,
        "Windows programs",
        if missing.is_empty() {
            "every Windows tool FusionPC uses was found".to_string()
        } else {
            format!("not found: {}", missing.join(", "))
        },
    ));
    let winget = fusionpc_win::winget::available();
    out.push(check(
        winget,
        false,
        "Windows Package Manager",
        if winget {
            "WinGet found (the Catalog and Updates can work)".to_string()
        } else {
            "WinGet (App Installer) is not installed, so the Catalog and Updates are unavailable"
                .to_string()
        },
    ));

    // Settings files: missing is fine, damaged is a problem.
    let Some(dir) = data_dir() else {
        out.push(check(false, true, "Settings folder", "APPDATA is not set"));
        return out;
    };
    out.push(check(
        true,
        false,
        "Settings folder",
        dir.display().to_string(),
    ));
    for (label, file) in [
        ("Settings", dir.join("settings.json")),
        ("Exclusions", dir.join("exclusions.json")),
        ("Custom rules", dir.join("custom-rules.json")),
        ("Scheduled care rules", dir.join("care.json")),
        ("Optimization undo records", dir.join("tweaks-undo.json")),
        ("Service undo records", dir.join("services-undo.json")),
        ("Power plan undo record", dir.join("power-undo.json")),
        (
            "Ignored registry entries",
            dir.join("registry-backups").join("registry-ignored.json"),
        ),
    ] {
        match json_file(&file) {
            Ok(true) => out.push(check(true, false, label, "readable")),
            Ok(false) => out.push(check(true, false, label, "none saved")),
            Err(why) => out.push(check(
                false,
                true,
                label,
                format!(
                    "{} is damaged ({why}); tools that need it stop instead of guessing",
                    file.display()
                ),
            )),
        }
    }
    if let Some(path) = fusionpc_core::runlog::default_path() {
        match fusionpc_core::runlog::load(&path) {
            Ok((_, 0)) => out.push(check(true, false, "Cleaning history", "readable")),
            Ok((_, skipped)) => out.push(check(
                false,
                false,
                "Cleaning history",
                format!("{skipped} damaged lines are skipped"),
            )),
            Err(e) => out.push(check(false, false, "Cleaning history", e.to_string())),
        }
    }

    // Can FusionPC save what it needs to?
    let probe = dir.join("doctor-probe.tmp");
    let writable = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&probe, b"ok"))
        .is_ok();
    if writable {
        let _ =
            fusionpc_core::delete::delete_path(&probe, &std::sync::atomic::AtomicBool::new(false));
    }
    out.push(check(
        writable,
        true,
        "Saving settings",
        if writable {
            "the settings folder is writable"
        } else {
            "the settings folder cannot be written to"
        },
    ));
    out
}

pub fn doctor(json: bool) -> Result<(), String> {
    let checks = checks();
    let problems = checks.iter().filter(|c| c.problem).count();
    if json {
        #[derive(Serialize)]
        struct Report<'a> {
            json_format: u32,
            problems: usize,
            checks: &'a [Check],
        }
        let text = serde_json::to_string_pretty(&Report {
            json_format: JSON_FORMAT,
            problems,
            checks: &checks,
        })
        .map_err(|e| e.to_string())?;
        println!("{text}");
    } else {
        for c in &checks {
            let mark = if c.ok {
                "ok "
            } else if c.problem {
                "!! "
            } else {
                "i  "
            };
            println!("{mark} {:<28} {}", c.what, c.detail);
        }
        println!(
            "\n{}",
            if problems == 0 {
                "No problems found.".to_string()
            } else {
                format!("{problems} problem(s) found.")
            }
        );
    }
    if problems == 0 {
        Ok(())
    } else {
        Err(format!("{problems} problem(s) found"))
    }
}

pub fn version(json: bool) -> Result<(), String> {
    #[derive(Serialize)]
    struct Version {
        version: &'static str,
        json_format: u32,
        architecture: String,
    }
    let info = Version {
        version: env!("CARGO_PKG_VERSION"),
        json_format: JSON_FORMAT,
        architecture: format!("{:?}", fusionpc_win::platform().native),
    };
    if json {
        let text = serde_json::to_string_pretty(&info).map_err(|e| e.to_string())?;
        println!("{text}");
    } else {
        println!(
            "fusionpc {} ({}, JSON format {})",
            info.version, info.architecture, info.json_format
        );
    }
    Ok(())
}

/// A PowerShell argument completer built from the real command tree, so it cannot go stale.
pub fn completions(shell: &str) -> Result<(), String> {
    if !shell.eq_ignore_ascii_case("powershell") {
        return Err("only `powershell` completions are available".to_string());
    }
    let root = crate::Cli::command();
    let mut table = String::new();
    let flags = |cmd: &clap::Command| -> String {
        let mut names: Vec<String> = cmd
            .get_arguments()
            .filter_map(|a| a.get_long().map(|l| format!("--{l}")))
            .collect();
        names.push("--help".to_string());
        names.sort();
        names.dedup();
        names.join(" ")
    };
    table.push_str(&format!(
        "    '' = @{{ sub = '{}'; flags = '{}' }}\n",
        root.get_subcommands()
            .map(|s| s.get_name().to_string())
            .collect::<Vec<_>>()
            .join(" "),
        flags(&root)
    ));
    for sub in root.get_subcommands() {
        let nested: Vec<String> = sub
            .get_subcommands()
            .map(|s| s.get_name().to_string())
            .collect();
        table.push_str(&format!(
            "    '{}' = @{{ sub = '{}'; flags = '{}' }}\n",
            sub.get_name(),
            nested.join(" "),
            flags(sub)
        ));
    }
    println!(
        "# fusionpc-cli completions for PowerShell. Add to your profile:\n#   fusionpc-cli completions powershell | Out-String | Invoke-Expression\n$script:FusionPCTable = @{{\n{table}}}\nRegister-ArgumentCompleter -Native -CommandName fusionpc -ScriptBlock {{\n    param($wordToComplete, $commandAst, $cursorPosition)\n    $words = @($commandAst.CommandElements | Select-Object -Skip 1 | ForEach-Object {{ $_.ToString() }})\n    $first = if ($words.Count -gt 0 -and $words[0] -notlike '-*') {{ $words[0] }} else {{ '' }}\n    $entry = $script:FusionPCTable[$first]\n    $pool = if ($first -eq '' -or ($words.Count -eq 1 -and $wordToComplete -eq $first)) {{ $script:FusionPCTable[''].sub -split ' ' }} else {{ (($entry.sub + ' ' + $entry.flags) -split ' ') }}\n    $pool | Where-Object {{ $_ -and $_ -like \"$wordToComplete*\" }} | ForEach-Object {{ [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_) }}\n}}"
    );
    Ok(())
}
