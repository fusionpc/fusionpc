fn main() {
    // The exe icon, version details and manifest (long paths, UTF-8, Windows 10 and 11).
    println!("cargo:rerun-if-changed=fusionpc.rc");
    println!("cargo:rerun-if-changed=versioned_rc.rs");
    println!("cargo:rerun-if-changed=assets/fusionpc.ico");
    println!("cargo:rerun-if-changed=fusionpc.manifest");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    if !windows {
        return;
    }
    let Some(folder) = std::env::var_os("CARGO_MANIFEST_DIR").map(std::path::PathBuf::from) else {
        eprintln!("Cargo did not say where the crate is");
        std::process::exit(1);
    };
    let manifest = folder.join("fusionpc.manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
    let resources = match versioned(
        &folder.join("fusionpc.rc"),
        &folder.join("assets/fusionpc.ico"),
    ) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("could not write the version details: {error}");
            std::process::exit(1);
        }
    };
    if let Err(error) =
        embed_resource::compile(&resources, embed_resource::NONE).manifest_optional()
    {
        eprintln!("could not embed the app icon: {error}");
        std::process::exit(1);
    }
}

include!("versioned_rc.rs");
