//! `fusionpc-cli rules`: cleaning rules you write yourself (a folder, an optional file pattern, a minimum
//! age). They are saved in `%APPDATA%\FusionPC\custom-rules.json`, shared with the app, and appear
//! in `scan` and `clean` like any other rule. They are never preselected: name one with `--rule`.

use std::path::{Path, PathBuf};

use fusionpc_core::Catalog;
use fusionpc_core::custom::{self, CustomRule};

#[derive(clap::Subcommand)]
pub enum RulesCommand {
    /// List your rules.
    List,
    /// Add a rule.
    Add {
        /// What to call it.
        #[arg(long)]
        name: String,
        /// The folder, as a full path (for example C:\Users\you\Downloads\old-builds).
        #[arg(long)]
        folder: String,
        /// Only files matching this name pattern, like *.tmp (default: everything in the folder).
        #[arg(long, default_value = "")]
        pattern: String,
        /// Only items not changed for this many days.
        #[arg(long, default_value_t = 0)]
        min_age_days: u32,
        /// Send items to the Recycle Bin instead of deleting them.
        #[arg(long)]
        recycle: bool,
    },
    /// Remove a rule, by its number in `fusionpc-cli rules list`.
    Remove { number: usize },
    /// Save your rules as a pack file you can share.
    Export {
        /// Where to write the pack.
        file: PathBuf,
        /// What to call the pack.
        #[arg(long, default_value = "My rules")]
        name: String,
        /// A line about what it is for.
        #[arg(long, default_value = "")]
        description: String,
    },
    /// Show what a pack file would add, and add it after you confirm. Nothing is fetched from the
    /// network and a pack can only hold rules like the ones you can write yourself.
    Import {
        /// The pack file.
        file: PathBuf,
        /// The fingerprint the person who shared the pack gave you; the import stops if it differs.
        #[arg(long)]
        sha256: Option<String>,
        /// Add the rules without asking.
        #[arg(long)]
        force: bool,
    },
}

/// Reads a pack file, refusing a huge one before reading it.
fn read_pack(file: &Path, expected: Option<&str>) -> Result<fusionpc_core::rulepack::Pack, String> {
    let size = std::fs::metadata(file)
        .map_err(|e| format!("cannot read {}: {e}", file.display()))?
        .len();
    if size > fusionpc_core::rulepack::MOST_BYTES as u64 {
        return Err("that file is too big to be a rule pack (256 KB at most)".to_string());
    }
    let text = std::fs::read_to_string(file)
        .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    fusionpc_core::rulepack::parse(&text, expected).map_err(|e| e.to_string())
}

fn rulepack_count(count: usize) -> String {
    if count == 1 {
        "1 rule".to_string()
    } else {
        format!("{count} rules")
    }
}

fn file() -> Result<PathBuf, String> {
    custom::default_path()
        .ok_or_else(|| "cannot find your AppData folder to keep the rules in".to_string())
}

fn load_from(path: &Path) -> Result<Vec<CustomRule>, String> {
    custom::load(path).map_err(|e| format!("{e} ({})", path.display()))
}

/// The catalog from `path` (or the one built into FusionPC), filtered for this PC, with your own rules added. A damaged rules file
/// is an error: cleaning with some of your rules silently missing would be a surprise.
pub fn load_catalog(path: Option<&Path>) -> Result<Catalog, String> {
    let catalog = match path {
        Some(path) => Catalog::load(path),
        None => fusionpc_core::default_catalog(),
    }
    .map(fusionpc_core::system::catalog_for_this_pc)
    .map_err(|e| e.to_string())?;
    with_custom(catalog)
}

/// FusionPC's own rules only, for this PC, without the person's.
pub fn load_builtin_catalog() -> Result<Catalog, String> {
    fusionpc_core::default_catalog()
        .map(fusionpc_core::system::catalog_for_this_pc)
        .map_err(|e| e.to_string())
}

fn with_custom(mut catalog: Catalog) -> Result<Catalog, String> {
    if let Some(path) = custom::default_path() {
        let rules = load_from(&path)?;
        custom::apply(&mut catalog, &rules).map_err(|e| e.to_string())?;
    }
    Ok(catalog)
}

pub fn run(command: &RulesCommand) -> Result<(), String> {
    let path = file()?;
    let mut rules = load_from(&path)?;
    match command {
        RulesCommand::List => {
            if rules.is_empty() {
                println!(
                    "No rules of your own. Add one with `fusionpc-cli rules add --name ... --folder ...`."
                );
            }
            for (index, rule) in rules.iter().enumerate() {
                let pattern = if rule.pattern.is_empty() {
                    "everything"
                } else {
                    rule.pattern.as_str()
                };
                let age = if rule.min_age_days == 0 {
                    String::new()
                } else {
                    format!(", older than {} days", rule.min_age_days)
                };
                let how = if rule.recycle {
                    "Recycle Bin"
                } else {
                    "delete"
                };
                println!(
                    "{:>2}  {}  [{}\\ {pattern}{age}, {how}]",
                    index + 1,
                    rule.name,
                    rule.folder
                );
            }
            Ok(())
        }
        RulesCommand::Add {
            name,
            folder,
            pattern,
            min_age_days,
            recycle,
        } => {
            let rule = CustomRule {
                name: name.clone(),
                folder: folder.clone(),
                pattern: pattern.clone(),
                min_age_days: *min_age_days,
                recycle: *recycle,
            };
            custom::validate(&rule).map_err(|e| e.to_string())?;
            rules.push(rule);
            custom::save(&path, &rules).map_err(|e| e.to_string())?;
            println!(
                "Added rule {}. Use `fusionpc-cli scan` to see what it finds, then `fusionpc-cli clean --rule custom-...` (see `fusionpc-cli scan --json` for the id).",
                rules.len()
            );
            Ok(())
        }
        RulesCommand::Remove { number } => {
            if *number == 0 || *number > rules.len() {
                return Err(format!(
                    "there is no rule number {number}; see `fusionpc-cli rules list`"
                ));
            }
            let gone = rules.remove(number - 1);
            custom::save(&path, &rules).map_err(|e| e.to_string())?;
            println!("Removed {}.", gone.name);
            Ok(())
        }
        RulesCommand::Export {
            file,
            name,
            description,
        } => {
            if rules.is_empty() {
                return Err("you have no rules to export".to_string());
            }
            let text = fusionpc_core::rulepack::export(name, description, &rules)
                .map_err(|e| e.to_string())?;
            std::fs::write(file, text)
                .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
            println!(
                "Saved {} to {}. Fingerprint: {}",
                rulepack_count(rules.len()),
                file.display(),
                fusionpc_core::rulepack::fingerprint(&rules)
            );
            Ok(())
        }
        RulesCommand::Import {
            file,
            sha256,
            force,
        } => {
            let pack = read_pack(file, sha256.as_deref())?;
            let merge = fusionpc_core::rulepack::merge(&rules, &pack);
            println!(
                "Pack: {}{}",
                pack.name.trim(),
                if pack.author.trim().is_empty() {
                    String::new()
                } else {
                    format!(" by {}", pack.author.trim())
                }
            );
            if !pack.description.trim().is_empty() {
                println!("  {}", pack.description.trim());
            }
            println!(
                "Fingerprint: {} ({})",
                fusionpc_core::rulepack::fingerprint(&pack.rules),
                if sha256.is_some() {
                    "matches the one you gave"
                } else {
                    "not checked against anything; compare it with what the sharer published"
                }
            );
            for rule in &merge.added {
                println!(
                    "  new  {}  [{}\\ {}, {}]",
                    rule.name,
                    rule.folder,
                    if rule.pattern.is_empty() {
                        "everything"
                    } else {
                        rule.pattern.as_str()
                    },
                    if rule.recycle {
                        "Recycle Bin"
                    } else {
                        "delete"
                    }
                );
            }
            if merge.already > 0 {
                println!("  {} already there.", merge.already);
            }
            if merge.added.is_empty() {
                println!("Nothing new to add.");
                return Ok(());
            }
            crate::tools_cmd::ask(
                *force,
                &format!(
                    "
Add {}? They are never run on their own: you still choose them in a scan.",
                    rulepack_count(merge.added.len())
                ),
            )?;
            let count = merge.added.len();
            rules.extend(merge.added);
            custom::save(&path, &rules).map_err(|e| e.to_string())?;
            println!("Added {}.", rulepack_count(count));
            Ok(())
        }
    }
}
