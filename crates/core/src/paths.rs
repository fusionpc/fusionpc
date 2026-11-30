//! Path helpers behind the safety rules: environment expansion, wildcard matching,
//! protected-path comparison and link detection.

use std::fmt;
use std::fs::Metadata;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum EnvError {
    /// `%NAME%` where NAME is not set.
    Unset(String),
    /// A `%` without a closing `%`, or an empty `%%`.
    Malformed(String),
}

impl fmt::Display for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnvError::Unset(name) => write!(f, "environment variable %{name}% is not set"),
            EnvError::Malformed(s) => write!(f, "malformed environment reference in {s:?}"),
        }
    }
}

impl std::error::Error for EnvError {}

/// Expands `%NAME%` references using `lookup`.
pub fn expand_env(
    input: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<String, EnvError> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            return Err(EnvError::Malformed(input.to_string()));
        };
        let name = &after[..end];
        if name.is_empty() {
            return Err(EnvError::Malformed(input.to_string()));
        }
        match lookup(name) {
            Some(value) => out.push_str(&value),
            None => return Err(EnvError::Unset(name.to_string())),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// True if the segment contains a wildcard.
pub fn has_wildcard(segment: &str) -> bool {
    segment.contains('*') || segment.contains('?')
}

/// Case-insensitive match of `text` against `pattern` where `*` matches any run of
/// characters and `?` matches exactly one. Windows file names are case-insensitive.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        // A `*` in the pattern is always a wildcard, even when the text happens to hold a `*`.
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Lowercased path components, with `/` treated as `\` and any `\\?\` prefix removed.
/// Comparing components (not strings) is what stops `C:\tmpfoo` matching `C:\tmp`.
pub fn components_for_compare(path: &str) -> Vec<String> {
    let unified = path.replace('/', "\\");
    let trimmed = unified.strip_prefix(r"\\?\").unwrap_or(&unified);
    trimmed
        .split('\\')
        .filter(|c| !c.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// A path is refused if it equals, lies under, or is an ancestor of a protected path.
/// The ancestor case matters: deleting a parent would delete the protected child.
pub fn is_protected(path: &str, protected: &[Vec<String>]) -> bool {
    let p = components_for_compare(path);
    protected
        .iter()
        .any(|q| !q.is_empty() && (p.starts_with(q) || q.starts_with(&p)))
}

/// True for symlinks and junctions. Other reparse points (cloud placeholders, compressed
/// system files) are not links and are handled separately.
pub fn is_link(meta: &Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Files that exist only in the cloud and would be downloaded if read.
#[cfg(windows)]
pub fn is_cloud_placeholder(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x4_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    meta.file_attributes()
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
}

#[cfg(not(windows))]
pub fn is_cloud_placeholder(_meta: &Metadata) -> bool {
    false
}

/// The first existing component of `path` (drive root excluded) that is a link, if any.
/// A link anywhere in the path means the target may not be where it appears to be.
pub fn first_link_component(path: &Path) -> Option<PathBuf> {
    let mut ancestors: Vec<&Path> = path.ancestors().collect();
    ancestors.reverse();
    for ancestor in ancestors {
        if ancestor.parent().is_none() {
            continue;
        }
        if let Ok(meta) = std::fs::symlink_metadata(ancestor)
            && is_link(&meta)
        {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

/// Folders a search for files to remove (duplicates, similar pictures, songs) never looks in,
/// whatever the person picked: Windows, the program folders, and the person's own `AppData`
/// (Roaming, Local, LocalLow) and tool folders, where programs installed per person (Slack, VS
/// Code, PowerToys) keep their own files. Two programs ship the same library, which is no
/// duplicate of the person's, and removing one breaks that program.
pub fn never_searched(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "ProgramData",
        "APPDATA",
        "LOCALAPPDATA",
    ]
    .iter()
    .filter_map(|name| env(name).map(PathBuf::from))
    .collect();
    if let Some(home) = env("USERPROFILE").map(PathBuf::from) {
        folders.push(home.join("AppData"));
        for tool in PROFILE_TOOL_FOLDERS {
            folders.push(home.join(tool));
        }
    }
    folders
}

/// Folders in the person's profile that hold tools and their downloads, not the person's files.
const PROFILE_TOOL_FOLDERS: &[&str] = &[
    ".cargo", ".rustup", ".nuget", ".gradle", ".m2", ".npm", ".local", ".vscode", ".dotnet",
    "scoop", "go",
];

/// Folders a removal search skips wherever they are, by name: a repository's own store and the
/// packages a project downloads.
const TOOL_FOLDER_NAMES: &[&str] = &[
    ".git",
    ".svn",
    ".hg",
    "node_modules",
    "__pycache__",
    ".venv",
];

/// Whether the folder `dir` is a tool's, which a search for files to remove skips: named like one
/// ([`TOOL_FOLDER_NAMES`]), or marked as a cache with `CACHEDIR.TAG` (Cargo's `target` folders,
/// among others).
pub fn is_tool_folder(dir: &Path) -> bool {
    let named = dir
        .file_name()
        .map(|n| n.to_string_lossy())
        .is_some_and(|n| TOOL_FOLDER_NAMES.iter().any(|t| t.eq_ignore_ascii_case(&n)));
    named || dir.join("CACHEDIR.TAG").is_file()
}

/// Kinds of file a program loads from its own folder: code, and the data files programs built on
/// Chromium or Electron ship (`icudtl.dat`, `.pak`, `.asar`).
const PROGRAM_PARTS: &[&str] = &[
    "exe", "dll", "sys", "ocx", "cpl", "drv", "mui", "winmd", "pri", "tlb", "node", "pak", "asar",
    "dat", "bin", "pyd",
];

fn extension_is(path: &Path, kinds: &[&str]) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy())
        .is_some_and(|e| kinds.iter().any(|k| k.eq_ignore_ascii_case(&e)))
}

/// Whether the files of a folder (`items`) are a program's: a program (`.exe`) with libraries
/// beside it (`.dll`, `.pak`, `.asar`, Python's `.pyd`). A lone installer among downloads is not one.
pub fn holds_program(items: &[PathBuf]) -> bool {
    items.iter().any(|p| extension_is(p, &["exe"]))
        && items
            .iter()
            .any(|p| extension_is(p, &["dll", "pak", "asar", "pyd"]))
}

/// Whether `file`, in a program's folder ([`holds_program`]) or below it, is one of the files the
/// program loads ([`PROGRAM_PARTS`]): never offered for removal, since two programs may ship the
/// same one and each needs its own.
pub fn is_program_part(file: &Path) -> bool {
    extension_is(file, PROGRAM_PARTS)
}

/// Whether `file` is a file a program loads ([`is_program_part`]) in a program's folder or below
/// one: each folder above it is read again, for the check just before a removal.
pub fn inside_program(file: &Path) -> bool {
    is_program_part(file) && file.parent().is_some_and(in_program_folder)
}

/// Whether `dir` is a program's folder ([`holds_program`]) or inside one. A folder that cannot be
/// read in full counts as possibly a program's: the check guards removals, so it refuses when it
/// cannot tell.
pub fn in_program_folder(dir: &Path) -> bool {
    dir.ancestors()
        .any(|d| fs_items(d).is_none_or(|items| holds_program(&items)))
}

/// A folder the person chose to search for files to remove, ready for the walk: made absolute, so
/// `.` compares with [`never_searched`]'s folders, or `None` when it is a tool's folder or inside
/// one ([`is_tool_folder`]).
pub fn search_root(root: &Path) -> Option<PathBuf> {
    let root = std::path::absolute(root).ok()?;
    (!root.ancestors().any(is_tool_folder)).then_some(root)
}

/// The paths in `dir`, or `None` when it, or any entry of it, cannot be read.
fn fs_items(dir: &Path) -> Option<Vec<PathBuf>> {
    let read = std::fs::read_dir(dir).ok()?;
    read.map(|item| item.map(|i| i.path()).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_with_a_program_and_its_libraries_is_a_programs() {
        let files = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert!(holds_program(&files(&[
            "slack.exe",
            "ffmpeg.dll",
            "icudtl.dat"
        ])));
        assert!(holds_program(&files(&["Obsidian.EXE", "resources.pak"])));
        assert!(
            holds_program(&files(&["tool.exe", "_ssl.pyd"])),
            "a portable Python app"
        );
        // Downloads: installers and documents, no libraries.
        assert!(!holds_program(&files(&[
            "setup.exe",
            "setup (1).exe",
            "report.pdf"
        ])));
        assert!(!holds_program(&files(&["library.dll", "notes.txt"])));
        assert!(is_program_part(Path::new("icudtl.dat")));
        assert!(is_program_part(Path::new("app.ASAR")));
        assert!(!is_program_part(Path::new("photo.jpg")));
        assert!(
            is_program_part(Path::new("_ssl.pyd")),
            "a portable Python app's module"
        );
    }

    #[test]
    fn a_program_part_is_protected_when_an_ancestor_cannot_be_listed() {
        let dir = crate::testutil::TempDir::new();
        let blocked = dir.path().join("not-a-folder");
        std::fs::write(&blocked, b"x").expect("written");
        assert!(inside_program(&blocked.join("icudtl.dat")));
        // A folder that reads fine and holds no program still allows it.
        assert!(!inside_program(&dir.path().join("icudtl.dat")));
    }

    #[test]
    fn program_and_tool_folders_are_never_searched() {
        let env = |name: &str| match name {
            "USERPROFILE" => Some(r"C:\Users\u".to_string()),
            "LOCALAPPDATA" => Some(r"C:\Users\u\AppData\Local".to_string()),
            "ProgramFiles" => Some(r"C:\Program Files".to_string()),
            _ => None,
        };
        let off = never_searched(&env);
        for folder in [r"C:\Users\u\AppData\Local", r"C:\Program Files"] {
            assert!(off.contains(&PathBuf::from(folder)), "{folder}");
        }
        // Joined as the function joins them, so the test holds on any platform.
        let home = PathBuf::from(r"C:\Users\u");
        assert!(off.contains(&home.join("AppData")));
        assert!(off.contains(&home.join(".cargo")));
        assert!(!off.contains(&home));
    }

    #[test]
    fn tool_folders_are_known_by_name_or_cache_mark() {
        let dir = crate::testutil::TempDir::new();
        let target = dir.path().join("target");
        std::fs::create_dir_all(&target).expect("made");
        assert!(
            !is_tool_folder(&target),
            "a folder named target may be the person's"
        );
        std::fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55",
        )
        .expect("written");
        assert!(is_tool_folder(&target));
        assert!(is_tool_folder(&dir.path().join("node_modules")));
        assert!(is_tool_folder(&dir.path().join(".GIT")));
        assert!(!is_tool_folder(&dir.path().join("Photos")));
    }

    fn env(name: &str) -> Option<String> {
        match name.to_lowercase().as_str() {
            "temp" => Some(r"C:\Users\u\AppData\Local\Temp".to_string()),
            "systemroot" => Some(r"C:\Windows".to_string()),
            _ => None,
        }
    }

    #[test]
    fn expands_known_variables() {
        assert_eq!(
            expand_env(r"%TEMP%\x", &env).as_deref(),
            Ok(r"C:\Users\u\AppData\Local\Temp\x")
        );
        assert_eq!(
            expand_env(r"%SystemRoot%\Temp\**", &env).as_deref(),
            Ok(r"C:\Windows\Temp\**")
        );
        assert_eq!(expand_env("plain", &env).as_deref(), Ok("plain"));
    }

    #[test]
    fn rejects_unset_and_malformed() {
        assert_eq!(
            expand_env("%NOPE%", &env),
            Err(EnvError::Unset("NOPE".to_string()))
        );
        assert!(matches!(
            expand_env("%TEMP", &env),
            Err(EnvError::Malformed(_))
        ));
        assert!(matches!(
            expand_env("a%%b", &env),
            Err(EnvError::Malformed(_))
        ));
    }

    #[test]
    fn wildcard_basics() {
        assert!(wildcard_match("thumbcache_*.db", "thumbcache_256.db"));
        assert!(wildcard_match("THUMBCACHE_*.DB", "thumbcache_idx.db"));
        assert!(!wildcard_match("thumbcache_*.db", "thumbcache_256.dat"));
        assert!(wildcard_match("*", ""));
        assert!(wildcard_match("a?c", "abc"));
        assert!(!wildcard_match("a?c", "ac"));
        assert!(wildcard_match("*.log", "CBS.log"));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(!wildcard_match("a*b*c", "aXXbYY"));
    }

    #[test]
    fn components_ignore_case_separators_and_verbatim_prefix() {
        assert_eq!(
            components_for_compare(r"\\?\C:\Windows/System32\"),
            vec!["c:", "windows", "system32"]
        );
    }

    #[test]
    fn protected_matches_whole_components_only() {
        let protected = vec![components_for_compare(r"C:\Windows\System32")];
        assert!(is_protected(r"C:\Windows\System32", &protected));
        assert!(is_protected(r"c:\windows\system32\drivers\etc", &protected));
        // Prefix of the string but not of the components.
        assert!(!is_protected(r"C:\Windows\System32Backup\x", &protected));
        assert!(!is_protected(r"C:\Windows\Temp\x", &protected));
    }

    #[test]
    fn protected_also_refuses_ancestors() {
        let protected = vec![components_for_compare(r"C:\Windows\System32")];
        assert!(is_protected(r"C:\Windows", &protected));
        assert!(is_protected(r"C:\", &protected));
    }
}
