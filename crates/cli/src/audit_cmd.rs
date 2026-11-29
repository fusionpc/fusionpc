//! `fusionpc-cli audit`: what FusionPC changed or ran on this PC, from the audit log every page, the
//! command line and Automatic care write to (`fusionpc_core::audit`). Read-only.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use fusionpc_core::audit::{self, Entry, Kind};

#[derive(clap::Subcommand)]
pub enum AuditCommand {
    /// What FusionPC changed or ran, newest first.
    List {
        /// How many days back to look.
        #[arg(long, default_value_t = 30)]
        days: u64,
        /// Only registry changes, programs run, or file changes.
        #[arg(long, value_enum)]
        kind: Option<KindArg>,
        /// Also list programs that only read (lists and queries), which changed nothing.
        #[arg(long)]
        reads: bool,
        /// How many lines to show.
        #[arg(long, default_value_t = 50)]
        top: usize,
        #[arg(long)]
        json: bool,
    },
    /// Write the whole log to a file: CSV (times in UTC), or JSON when the name ends in .json.
    Export {
        file: PathBuf,
        /// Only the last this many days.
        #[arg(long)]
        days: Option<u64>,
        /// Replace the file if it is there.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum KindArg {
    Registry,
    Program,
    File,
}

impl From<KindArg> for Kind {
    fn from(kind: KindArg) -> Kind {
        match kind {
            KindArg::Registry => Kind::Registry,
            KindArg::Program => Kind::Program,
            KindArg::File => Kind::File,
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The first second of the last `days` days.
fn since(days: u64) -> u64 {
    now().saturating_sub(days.saturating_mul(86_400))
}

fn read() -> Result<Vec<Entry>, String> {
    let dir =
        audit::dir(&|name| std::env::var(name).ok()).ok_or("cannot find the ProgramData folder")?;
    Ok(audit::read(&dir))
}

/// One entry in a line: when, what kind, what was done to what, and how it went.
fn line(entry: &Entry, offset: i64) -> String {
    let mut text = format!(
        "{}  {:<8} {} {}",
        audit::time_text(entry.time, offset),
        entry.kind.label(),
        entry.action,
        entry.target
    );
    if let Some(detail) = &entry.detail {
        text.push_str(&format!(" ({detail})"));
    }
    if !entry.ok {
        text.push_str(&format!(
            "  FAILED: {}",
            entry.error.as_deref().unwrap_or("no reason given")
        ));
    }
    if entry.elevated {
        text.push_str("  [administrator]");
    }
    text
}

pub fn run(command: &AuditCommand) -> Result<(), String> {
    match command {
        AuditCommand::List {
            days,
            kind,
            reads,
            top,
            json,
        } => {
            let entries = read()?;
            let chosen = audit::select(&entries, since(*days), kind.map(Kind::from), *reads);
            if *json {
                let text = serde_json::to_string_pretty(&chosen).map_err(|e| e.to_string())?;
                println!("{text}");
                return Ok(());
            }
            if chosen.is_empty() {
                println!("Nothing in the last {days} days.");
                return Ok(());
            }
            let offset = fusionpc_win::utc_offset_seconds();
            for entry in chosen.iter().take(*top) {
                println!("{}", line(entry, offset));
            }
            if chosen.len() > *top {
                println!(
                    "\n{} more; --top shows more, `fusionpc-cli audit export` writes them all.",
                    chosen.len() - top
                );
            }
            Ok(())
        }
        AuditCommand::Export { file, days, force } => {
            if file.exists() && !force {
                return Err(format!(
                    "{} is already there; pass --force to replace it",
                    file.display()
                ));
            }
            let entries = read()?;
            let chosen = audit::select(&entries, days.map_or(0, since), None, true);
            let json = file
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"));
            let text = if json {
                serde_json::to_string_pretty(&chosen).map_err(|e| e.to_string())?
            } else {
                audit::csv(&chosen)
            };
            std::fs::write(file, text).map_err(|e| format!("{}: {e}", file.display()))?;
            println!(
                "Wrote {} {} to {}.",
                chosen.len(),
                if chosen.len() == 1 {
                    "entry"
                } else {
                    "entries"
                },
                file.display()
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_what_failed_and_who_was_administrator() {
        let entry = Entry {
            time: 0,
            user: "you".into(),
            elevated: true,
            version: "0.1.0".into(),
            kind: Kind::Registry,
            action: "set value".into(),
            target: r"HKLM\X\Y".into(),
            before: Some("1".into()),
            detail: None,
            ok: false,
            error: Some("Access is denied.".into()),
            reads_only: false,
        };
        assert_eq!(
            line(&entry, 0),
            r"1970-01-01 00:00  registry set value HKLM\X\Y  FAILED: Access is denied.  [administrator]"
        );
    }
}
