fn main() {
    // fusionpc-cli.exe's icon and version details, so Windows (Properties, Details) and signing
    // services see what the program is.
    println!("cargo:rerun-if-changed=fusionpc-cli.rc");
    println!("cargo:rerun-if-changed=../app/versioned_rc.rs");
    println!("cargo:rerun-if-changed=../app/assets/fusionpc.ico");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    if !windows {
        return;
    }
    // An 8 MB main-thread stack instead of Windows' 1 MB: clap 4.6.10's derive code for the
    // command tree overflows 1 MB in debug builds (`fusionpc-cli clean --help` died with
    // 0xc00000fd), and the command tree only grows.
    println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    let Some(folder) = std::env::var_os("CARGO_MANIFEST_DIR").map(std::path::PathBuf::from) else {
        eprintln!("Cargo did not say where the crate is");
        std::process::exit(1);
    };
    let icon = folder.join("../app/assets/fusionpc.ico");
    let resources = match versioned(&folder.join("fusionpc-cli.rc"), &icon) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("could not write the version details: {error}");
            std::process::exit(1);
        }
    };
    if let Err(error) =
        embed_resource::compile(&resources, embed_resource::NONE).manifest_optional()
    {
        eprintln!("could not embed the version details: {error}");
        std::process::exit(1);
    }
}

include!("../app/versioned_rc.rs");
