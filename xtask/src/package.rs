//! `cargo xtask package [--target <triple>]`: builds the release programs and gathers a portable
//! zip in `dist/` with the licences, notices and guide next to them, plus `SHA256SUMS.txt`. Both
//! programs stand alone: nothing else needs installing, and the C runtime is linked in
//! (`.cargo/config.toml`), which the package checks.
//!
//! The default target is this PC's; `--target aarch64-pc-windows-msvc` builds the Arm64 edition
//! (it needs that Rust target and the MSVC Arm64 build tools, and the result must be tested on Arm
//! hardware before it is released). The MSI is built in CI from `installer/fusionpc.wxs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use sha2::{Digest, Sha256};

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn run(root: &Path, args: &[String]) -> ExitCode {
    let target = args
        .iter()
        .position(|a| a == "--target")
        .and_then(|i| args.get(i + 1))
        .cloned();
    match build_zip(root, target.as_deref()) {
        Ok(zip) => {
            println!("packaged {}", zip.display());
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("package: {why}");
            ExitCode::FAILURE
        }
    }
}

fn edition(target: Option<&str>) -> &'static str {
    match target {
        Some(t) if t.starts_with("aarch64") => "arm64",
        Some(t) if t.starts_with("i686") => "x86",
        _ => "x64",
    }
}

fn build_zip(root: &Path, target: Option<&str>) -> Result<PathBuf, String> {
    let mut build = Command::new("cargo");
    build
        .args([
            "build",
            "--release",
            "--locked",
            "-p",
            "fusionpc-app",
            "-p",
            "fusionpc-cli",
        ])
        .current_dir(root);
    if let Some(t) = target {
        build.args(["--target", t]);
    }
    let status = build
        .status()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() {
        return Err("the release build failed".to_string());
    }

    let target_dir =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let release = match target {
        Some(t) => target_dir.join(t).join("release"),
        None => target_dir.join("release"),
    };
    let name = format!("fusionpc-{VERSION}-windows-{}", edition(target));
    let dist = root.join("dist");
    let stage = dist.join(&name);
    if stage.exists() {
        fs::remove_dir_all(&stage).map_err(|e| format!("cannot clear {}: {e}", stage.display()))?;
    }
    fs::create_dir_all(&stage).map_err(|e| e.to_string())?;

    for (from, to) in [
        (release.join("fusionpc.exe"), "fusionpc.exe"),
        (release.join("fusionpc-cli.exe"), "fusionpc-cli.exe"),
        (root.join("LICENSE"), "LICENSE"),
        (
            root.join("THIRD-PARTY-NOTICES.md"),
            "THIRD-PARTY-NOTICES.md",
        ),
        (
            root.join("THIRD-PARTY-LICENSES.txt"),
            "THIRD-PARTY-LICENSES.txt",
        ),
        (root.join("README.md"), "README.md"),
        (root.join("docs/guide.md"), "guide.md"),
        (root.join("docs/dependencies.md"), "dependencies.md"),
        (root.join("docs/privacy.md"), "privacy.md"),
    ] {
        fs::copy(&from, stage.join(to))
            .map_err(|e| format!("cannot copy {}: {e}", from.display()))?;
    }
    for exe in ["fusionpc.exe", "fusionpc-cli.exe"] {
        let bytes = fs::read(stage.join(exe)).map_err(|e| format!("cannot read {exe}: {e}"))?;
        if let Some(dll) = needs_c_runtime(&bytes) {
            return Err(format!(
                "{exe} needs {dll}: the C runtime is not linked in (see .cargo/config.toml)"
            ));
        }
    }

    let zip = dist.join(format!("{name}.zip"));
    if zip.exists() {
        fs::remove_file(&zip).map_err(|e| e.to_string())?;
    }
    let status = Command::new("powershell")
        .args(["-NoProfile", "-Command"])
        .arg(format!(
            "Compress-Archive -Path '{}\\*' -DestinationPath '{}' -CompressionLevel Optimal",
            stage.display(),
            zip.display()
        ))
        .status()
        .map_err(|e| format!("cannot run PowerShell: {e}"))?;
    if !status.success() {
        return Err("making the zip failed".to_string());
    }

    build_msi(root, &dist, &stage, target)?;

    // One line per file in `dist`, in the format `sha256sum --check` reads.
    let mut sums = String::new();
    copy_launcher(root, &dist)?;
    let mut files: Vec<PathBuf> = fs::read_dir(&dist)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e == "zip" || e == "msi" || e == "ps1")
        })
        .collect();
    files.sort();
    for file in files {
        let bytes = fs::read(&file).map_err(|e| e.to_string())?;
        let digest = Sha256::digest(&bytes);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        sums.push_str(&format!(
            "{hex} *{}\n",
            file.file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        ));
    }
    fs::write(dist.join("SHA256SUMS.txt"), sums).map_err(|e| e.to_string())?;
    Ok(zip)
}

/// WiX's command line: `WIX` if set, else `wix` on the PATH, else WiX 7's own folder.
fn wix() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("WIX")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return Some(path);
    }
    if Command::new("wix")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        return Some(PathBuf::from("wix"));
    }
    let installed = PathBuf::from(r"C:\Program Files\WiX Toolset v7.0\bin\wix.exe");
    installed.is_file().then_some(installed)
}

/// Builds the per-user MSI from the package folder when WiX is available (it needs its licence
/// accepted once: `wix eula accept wix7`); without WiX only the zip is made.
fn build_msi(root: &Path, dist: &Path, stage: &Path, target: Option<&str>) -> Result<(), String> {
    let Some(wix) = wix() else {
        println!("WiX not found: no MSI (install WiXToolset.WiXCLI to build one)");
        return Ok(());
    };
    let arch = edition(target);
    let msi = dist.join(format!("fusionpc-{VERSION}-{arch}.msi"));
    let status = Command::new(wix)
        .arg("build")
        .arg(root.join("installer").join("fusionpc.wxs"))
        .args(["-arch", arch, "-d"])
        .arg(format!("Version={VERSION}"))
        .arg("-d")
        // WiX resolves a relative folder from the source file's, so the path is absolute.
        .arg(format!("Source={}", stage.display()))
        .arg("-o")
        .arg(&msi)
        .status()
        .map_err(|e| format!("cannot run WiX: {e}"))?;
    if !status.success() {
        return Err("building the MSI failed".to_string());
    }
    println!("built {}", msi.display());
    Ok(())
}

/// Puts the one-line launcher (`irm .../fusionpc.ps1 | iex`) next to the zip, to be published with
/// the release.
fn copy_launcher(root: &Path, dist: &Path) -> Result<(), String> {
    fs::copy(
        root.join("installer").join("launch.ps1"),
        dist.join("fusionpc.ps1"),
    )
    .map(|_| ())
    .map_err(|e| format!("the launcher could not be copied: {e}"))
}

/// The Visual C++ runtime library a program imports, if any. A program built with the C runtime
/// linked in names none of them.
fn needs_c_runtime(exe: &[u8]) -> Option<&'static str> {
    const LIBRARIES: [&str; 3] = ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll"];
    let lower = exe.to_ascii_lowercase();
    LIBRARIES
        .into_iter()
        .find(|dll| lower.windows(dll.len()).any(|w| w == dll.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_the_installer_takes_from_the_source_tree_exists() {
        let installer = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("installer");
        let wxs = std::fs::read_to_string(installer.join("fusionpc.wxs")).expect("wxs");
        let mut seen = 0;
        for part in wxs.split("$(sys.SOURCEFILEDIR)").skip(1) {
            let relative = part.split('"').next().unwrap_or_default();
            let path = installer.join(relative.replace('\\', "/"));
            assert!(
                path.is_file(),
                "the installer names {relative}, which is missing"
            );
            seen += 1;
        }
        assert!(
            seen > 0,
            "the installer takes its icon from the source tree"
        );
    }

    #[test]
    fn a_program_that_imports_the_c_runtime_is_found() {
        assert_eq!(
            needs_c_runtime(b"MZ...KERNEL32.dll\0VCRUNTIME140.dll\0"),
            Some("vcruntime140.dll")
        );
        assert_eq!(needs_c_runtime(b"MZ...KERNEL32.dll\0USER32.dll\0"), None);
        assert_eq!(needs_c_runtime(b""), None);
    }
}
