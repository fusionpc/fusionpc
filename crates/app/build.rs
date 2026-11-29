fn main() {
    // The exe icon, version details and manifest (long paths, UTF-8, Windows 10 and 11).
    println!("cargo:rerun-if-changed=fusionpc.rc");
    println!("cargo:rerun-if-changed=assets/fusionpc.ico");
    println!("cargo:rerun-if-changed=fusionpc.manifest");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    if !windows {
        return;
    }
    if let Some(folder) = std::env::var_os("CARGO_MANIFEST_DIR") {
        let manifest = std::path::Path::new(&folder).join("fusionpc.manifest");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
    if let Err(error) =
        embed_resource::compile("fusionpc.rc", embed_resource::NONE).manifest_optional()
    {
        eprintln!("could not embed the app icon: {error}");
        std::process::exit(1);
    }
}
