//! `fusionpc-cli exclude`: the paths FusionPC never scans or cleans, saved between runs. The app reads
//! the same file, so an exclusion made here protects the path there too.

use std::path::{Path, PathBuf};

use fusionpc_core::exclusions::{self, ExclusionsError};

#[derive(clap::Subcommand)]
pub enum ExcludeCommand {
    /// Show the saved exclusions.
    List,
    /// Never scan or clean this path, anything inside it, or any folder that contains it.
    Add {
        #[arg(required = true, value_name = "PATH")]
        paths: Vec<PathBuf>,
    },
    /// Stop excluding this path.
    Remove {
        #[arg(required = true, value_name = "PATH")]
        paths: Vec<PathBuf>,
    },
}

/// Where the exclusions are saved, or why that is not known.
fn file() -> Result<PathBuf, String> {
    exclusions::default_path()
        .ok_or_else(|| "cannot find your AppData folder to keep the exclusions in".to_string())
}

/// The saved exclusions. No file means none; a damaged file is an error, because scanning and
/// cleaning without the exclusions the person asked for would be worse than not running.
pub fn saved() -> Result<Vec<PathBuf>, String> {
    match exclusions::default_path() {
        Some(path) => load(&path),
        None => Ok(Vec::new()),
    }
}

fn load(path: &Path) -> Result<Vec<PathBuf>, String> {
    exclusions::load(path).map_err(|e| format!("{e} ({})", path.display()))
}

pub fn run(command: &ExcludeCommand) -> Result<(), String> {
    let path = file()?;
    let mut list = load(&path)?;
    match command {
        ExcludeCommand::List => {
            if list.is_empty() {
                println!("No exclusions. Add one with `fusionpc-cli exclude add <PATH>`.");
            }
            for excluded in &list {
                println!("{}", excluded.display());
            }
            return Ok(());
        }
        ExcludeCommand::Add { paths } => {
            for new in paths {
                let added = exclusions::add(&mut list, new).map_err(describe)?;
                let shown = new.display();
                if added {
                    println!("Excluded {shown}");
                } else {
                    println!("Already excluded: {shown}");
                }
            }
        }
        ExcludeCommand::Remove { paths } => {
            for old in paths {
                let removed = exclusions::remove(&mut list, old).map_err(describe)?;
                let shown = old.display();
                if removed {
                    println!("No longer excluded: {shown}");
                } else {
                    println!("Was not excluded: {shown}");
                }
            }
        }
    }
    exclusions::save(&path, &list).map_err(describe)
}

fn describe(e: ExclusionsError) -> String {
    e.to_string()
}
