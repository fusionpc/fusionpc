//! The command line must start on every Windows it supports. A DLL in the program's import table
//! that an edition lacks stops it before `main` (0xC0000135, "a DLL was not found"): `srclient.dll`
//! (System Restore) is not on Windows Server, where GitHub's runners and some PCs run. Such a
//! library is loaded by name when it is needed instead (`fusionpc_win::system`).
#![allow(clippy::expect_used)]

/// Libraries that some Windows editions do not have.
const NOT_EVERYWHERE: &[&str] = &["srclient.dll"];

/// The DLL names in the normal import table of a PE file (delay-loaded ones are not in it).
fn imported_dlls(bytes: &[u8]) -> Vec<String> {
    let u16_at = |at: usize| {
        bytes
            .get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let u32_at = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let pe = u32_at(0x3C).expect("PE offset") as usize;
    assert_eq!(bytes.get(pe..pe + 4), Some(&b"PE\0\0"[..]), "a PE file");
    let coff = pe + 4;
    let sections = u16_at(coff + 2).expect("section count") as usize;
    let optional_size = u16_at(coff + 16).expect("optional header size") as usize;
    let optional = coff + 20;
    let pe32_plus = u16_at(optional).expect("magic") == 0x20B;
    let directories = optional + if pe32_plus { 112 } else { 96 };
    let import_rva = u32_at(directories + 8).expect("import directory") as usize;
    let table = optional + optional_size;
    let to_offset = |rva: usize| {
        (0..sections).find_map(|i| {
            let s = table + i * 40;
            let virtual_size = u32_at(s + 8)? as usize;
            let address = u32_at(s + 12)? as usize;
            let raw_size = u32_at(s + 16)? as usize;
            let raw = u32_at(s + 20)? as usize;
            (address..address + virtual_size.max(raw_size))
                .contains(&rva)
                .then(|| rva - address + raw)
        })
    };
    let mut names = Vec::new();
    let mut entry = to_offset(import_rva).expect("import table in a section");
    loop {
        let name_rva = u32_at(entry + 12).expect("import entry") as usize;
        if name_rva == 0 {
            break;
        }
        let start = to_offset(name_rva).expect("name in a section");
        let end = start
            + bytes[start..]
                .iter()
                .position(|&b| b == 0)
                .expect("ends with a zero");
        names.push(String::from_utf8_lossy(&bytes[start..end]).to_lowercase());
        entry += 20;
    }
    names
}

#[test]
fn the_command_line_needs_no_library_some_windows_lacks() {
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_fusionpc-cli")).expect("read the program");
    let imported = imported_dlls(&bytes);
    assert!(
        imported.iter().any(|n| n == "kernel32.dll"),
        "the reader works: {imported:?}"
    );
    for dll in NOT_EVERYWHERE {
        assert!(
            !imported.iter().any(|n| n == dll),
            "fusionpc-cli.exe imports {dll}, so it cannot start where Windows lacks it: {imported:?}"
        );
    }
}

/// The scheduled task with the highest rights runs a copy of `fusionpc-cli.exe` alone in a
/// protected folder (`schedule::install_protected_copy`), so it must need no library of its own:
/// every DLL it imports is Windows' own, in System32 (or an API set Windows resolves itself).
#[test]
fn the_command_line_needs_only_windows_own_libraries() {
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_fusionpc-cli")).expect("read the program");
    let system32 =
        std::path::Path::new(&std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()))
            .join("System32");
    for dll in imported_dlls(&bytes) {
        let api_set = dll.starts_with("api-ms-win-") || dll.starts_with("ext-ms-win-");
        assert!(
            api_set || system32.join(&dll).is_file(),
            "fusionpc-cli.exe imports {dll}, which is not one of Windows' own libraries"
        );
    }
}
