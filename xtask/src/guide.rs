//! `cargo xtask guide`: writes `docs/guide.md` from the built-in guide in `fusionpc-core`
//! (`crates/core/src/help.rs`) and `docs/tweaks.md` from the optimization catalog
//! (`config/tweaks.json`). Core tests fail when a checked-in file is out of date.

use std::path::Path;
use std::process::ExitCode;

pub fn run(root: &Path) -> ExitCode {
    let mut code = ExitCode::SUCCESS;
    for (name, text) in [
        ("guide.md", fusionpc_core::help::markdown()),
        ("tweaks.md", fusionpc_core::tweaks::markdown()),
    ] {
        let path = root.join("docs").join(name);
        match std::fs::write(&path, text) {
            Ok(()) => println!("wrote {}", path.display()),
            Err(e) => {
                eprintln!("guide: cannot write {}: {e}", path.display());
                code = ExitCode::FAILURE;
            }
        }
    }
    code
}
