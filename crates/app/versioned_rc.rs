// Shared by the build scripts of fusionpc (crates/app) and fusionpc-cli (crates/cli), which
// include it: both fill their .rc template the same way.

/// The `.rc` template with the icon's full path and Cargo.toml's version filled in, written to
/// `OUT_DIR`, so the version shown in Windows (Properties, Details) is always the crate's.
fn versioned(
    template: &std::path::Path,
    icon: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    let number = |part: &str| {
        std::env::var(format!("CARGO_PKG_VERSION_{part}")).unwrap_or_else(|_| "0".into())
    };
    let numbers = format!(
        "{},{},{},0",
        number("MAJOR"),
        number("MINOR"),
        number("PATCH")
    );
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    // An .rc string doubles each backslash.
    let icon = icon.display().to_string().replace('\\', "\\\\");
    let text = std::fs::read_to_string(template)?
        .replace("@ICON@", &icon)
        .replace("@VERSION_NUMBERS@", &numbers)
        .replace("@VERSION@", &version);
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    let path = out.join(template.file_name().unwrap_or_default());
    std::fs::write(&path, text)?;
    Ok(path)
}
