//! Build output folders in a person's own projects: a Rust project's `target` folder or a Node
//! project's `node_modules`. They are often the largest folders on a developer's PC, and the
//! project's tools make them again (`cargo build`, `npm install`).
//!
//! A folder counts only with proof that a project tool made it: one of the files the rule names
//! beside it (`Cargo.toml`, a lock file) and, when the rule names one, a marker inside it (Cargo's
//! `CACHEDIR.TAG`). A folder inside a program's folder never counts, so a portable app that ships
//! its own `node_modules` keeps it. The walk is bounded in depth and size, never follows links,
//! and never enters hidden folders (`.git`, `.vscode`, `.cargo`), `AppData`, or another output
//! folder, where installed tools keep the `node_modules` they need to run.

use std::path::{Path, PathBuf};

use crate::paths::{components_for_compare, in_program_folder, is_link};

/// How many folders deep below the starting folder the walk looks.
pub const MAX_DEPTH: usize = 12;

/// How many folders one walk reads at most, so a huge profile cannot hold up a scan.
pub const MAX_FOLDERS: usize = 300_000;

/// Output folder names the walk never enters, whatever the rule looks for.
const OUTPUT_NAMES: &[&str] = &["node_modules", "target"];

/// What a rule looks for: the folder's name, the files of which at least one sits beside it, and
/// the files of which at least one must be inside it (none named: nothing is required inside).
#[derive(Debug, Clone, Copy)]
pub struct Output<'a> {
    pub folder: &'a str,
    pub beside: &'a [String],
    pub inside: &'a [String],
}

impl Output<'_> {
    /// Whether `path`, as the disk is now, is such a folder: the right name, a real folder (not a
    /// link), a project file beside it, a marker inside it, and not part of a program's folder.
    pub fn is_one(&self, path: &Path) -> bool {
        let named = path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(self.folder));
        let Some(project) = path.parent() else {
            return false;
        };
        named
            && is_real_dir(path)
            && self.beside.iter().any(|file| is_file(&project.join(file)))
            && (self.inside.is_empty()
                || self.inside.iter().any(|marker| is_file(&path.join(marker))))
            && !in_program_folder(project)
    }

    /// Whether the walk from `root` reaches `path` and it is such a folder now: below `root`
    /// within [`MAX_DEPTH`], through no folder the walk skips. The check just before a removal.
    pub fn covers(&self, root: &Path, path: &Path) -> bool {
        let root = components_for_compare(&root.to_string_lossy());
        let full = components_for_compare(&path.to_string_lossy());
        let Some(below) = full.strip_prefix(root.as_slice()) else {
            return false;
        };
        let Some((_, between)) = below.split_last() else {
            return false;
        };
        between.len() < MAX_DEPTH
            && !between.iter().any(|name| self.never_entered(name))
            && self.is_one(path)
    }

    /// Folders the walk never goes into: hidden ones, `AppData`, and every output folder.
    fn never_entered(&self, name: &str) -> bool {
        name.starts_with('.')
            || name.eq_ignore_ascii_case("AppData")
            || name.eq_ignore_ascii_case(self.folder)
            || OUTPUT_NAMES.iter().any(|o| o.eq_ignore_ascii_case(name))
    }
}

/// What a walk found.
#[derive(Debug, Default)]
pub struct Found {
    pub folders: Vec<PathBuf>,
    /// The walk stopped at [`MAX_FOLDERS`], so there may be more.
    pub stopped_early: bool,
    /// Folders the walk could not read, with why: what is below them was not looked at.
    pub unread: Vec<(PathBuf, std::io::Error)>,
}

/// The real folders directly in `dir`, by path and name; an error when `dir` or one of its
/// entries cannot be read.
type ReadFolders<'a> = &'a dyn Fn(&Path) -> std::io::Result<Vec<(PathBuf, String)>>;

/// Walks `root` for the folders `output` names. `keep_out` is asked about each folder before it
/// is entered (protected paths, the person's exclusions); a folder it names is not read at all.
pub fn find(root: &Path, output: &Output<'_>, keep_out: &dyn Fn(&Path) -> bool) -> Found {
    walk(root, output, keep_out, &real_folders)
}

fn real_folders(dir: &Path) -> std::io::Result<Vec<(PathBuf, String)>> {
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() && !kind.is_symlink() {
            folders.push((
                entry.path(),
                entry.file_name().to_string_lossy().into_owned(),
            ));
        }
    }
    Ok(folders)
}

fn walk(
    root: &Path,
    output: &Output<'_>,
    keep_out: &dyn Fn(&Path) -> bool,
    read_folders: ReadFolders<'_>,
) -> Found {
    let mut found = Found::default();
    if !is_real_dir(root) || keep_out(root) {
        return found;
    }
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut read = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if read >= MAX_FOLDERS {
            found.stopped_early = true;
            break;
        }
        read = read.saturating_add(1);
        let folders = match read_folders(&dir) {
            Ok(folders) => folders,
            // Gone since its parent was read: nothing was missed.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                found.unread.push((dir, e));
                continue;
            }
        };
        for (path, name) in folders {
            if name.eq_ignore_ascii_case(output.folder) {
                if !keep_out(&path) && output.is_one(&path) {
                    found.folders.push(path);
                }
                continue;
            }
            if output.never_entered(&name) || depth.saturating_add(1) >= MAX_DEPTH {
                continue;
            }
            if !keep_out(&path) {
                stack.push((path, depth.saturating_add(1)));
            }
        }
    }
    found.folders.sort();
    found
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_link(&m))
}

fn is_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    fn rust<'a>(beside: &'a [String], inside: &'a [String]) -> Output<'a> {
        Output {
            folder: "target",
            beside,
            inside,
        }
    }

    fn cargo_markers() -> Vec<String> {
        names(&["CACHEDIR.TAG", ".rustc_info.json"])
    }

    fn rust_project(dir: &TempDir, at: &str) -> PathBuf {
        dir.write(&format!("{at}/Cargo.toml"), 10);
        dir.write(&format!("{at}/target/CACHEDIR.TAG"), 10);
        dir.write(&format!("{at}/target/debug/app.exe"), 100);
        dir.path().join(at).join("target")
    }

    fn nothing_kept(_: &Path) -> bool {
        false
    }

    #[test]
    fn finds_a_rust_target_folder_with_its_manifest_and_marker() {
        let dir = TempDir::new();
        let target = rust_project(&dir, "repos/app");
        let beside = names(&["Cargo.toml"]);
        let markers = cargo_markers();
        let found = find(dir.path(), &rust(&beside, &markers), &nothing_kept);
        assert_eq!(found.folders, vec![target]);
        assert!(!found.stopped_early);
    }

    #[test]
    fn a_target_folder_without_proof_is_not_offered() {
        let dir = TempDir::new();
        // No Cargo.toml beside it: someone's own folder named "target".
        dir.write("docs/target/CACHEDIR.TAG", 10);
        // A manifest but no marker: not made by Cargo.
        dir.write("repos/odd/Cargo.toml", 10);
        dir.write("repos/odd/target/notes.txt", 10);
        // A file named like the folder.
        dir.write("repos/file/Cargo.toml", 10);
        dir.write("repos/file/target", 10);
        let beside = names(&["Cargo.toml"]);
        let markers = cargo_markers();
        assert!(
            find(dir.path(), &rust(&beside, &markers), &nothing_kept)
                .folders
                .is_empty()
        );
    }

    #[test]
    fn node_modules_needs_a_lock_file_beside_it() {
        let dir = TempDir::new();
        dir.write("web/site/package-lock.json", 10);
        dir.write("web/site/node_modules/left-pad/index.js", 10);
        dir.write("web/bare/package.json", 10);
        dir.write("web/bare/node_modules/x/index.js", 10);
        let beside = names(&["package-lock.json", "yarn.lock", "pnpm-lock.yaml"]);
        let node = Output {
            folder: "node_modules",
            beside: &beside,
            inside: &[],
        };
        let found = find(dir.path(), &node, &nothing_kept);
        assert_eq!(
            found.folders,
            vec![dir.path().join(r"web\site\node_modules")]
        );
    }

    #[test]
    fn hidden_folders_appdata_and_other_outputs_are_never_entered() {
        let dir = TempDir::new();
        rust_project(&dir, ".vscode/extensions/ext");
        rust_project(&dir, "AppData/Local/tool");
        rust_project(&dir, "web/node_modules/pkg");
        rust_project(&dir, "repos/app/target/package/inner");
        let kept = rust_project(&dir, "repos/app");
        let beside = names(&["Cargo.toml"]);
        let markers = cargo_markers();
        assert_eq!(
            find(dir.path(), &rust(&beside, &markers), &nothing_kept).folders,
            vec![kept]
        );
    }

    #[test]
    fn a_folder_inside_a_program_folder_is_left_alone() {
        let dir = TempDir::new();
        dir.write("tools/editor/editor.exe", 10);
        dir.write("tools/editor/ffmpeg.dll", 10);
        dir.write("tools/editor/resources/app/package-lock.json", 10);
        dir.write("tools/editor/resources/app/node_modules/x/i.js", 10);
        let beside = names(&["package-lock.json"]);
        let node = Output {
            folder: "node_modules",
            beside: &beside,
            inside: &[],
        };
        assert!(find(dir.path(), &node, &nothing_kept).folders.is_empty());
    }

    #[test]
    fn keep_out_stops_the_walk_before_it_reads_a_folder() {
        let dir = TempDir::new();
        rust_project(&dir, "Documents/app");
        let other = rust_project(&dir, "repos/app");
        let documents = dir.path().join("Documents");
        let keep_out = |p: &Path| p.starts_with(&documents);
        let beside = names(&["Cargo.toml"]);
        let markers = cargo_markers();
        assert_eq!(
            find(dir.path(), &rust(&beside, &markers), &keep_out).folders,
            vec![other.clone()]
        );
        // A keep-out that names the output itself also holds it back.
        let keep_target = |p: &Path| p == other;
        assert_eq!(
            find(dir.path(), &rust(&beside, &markers), &keep_target).folders,
            vec![documents.join(r"app\target")]
        );
        // And one that names the starting folder reads nothing.
        let keep_all = |_: &Path| true;
        assert!(
            find(dir.path(), &rust(&beside, &markers), &keep_all)
                .folders
                .is_empty()
        );
    }

    #[test]
    fn the_walk_stops_at_its_depth() {
        let dir = TempDir::new();
        let deep = (0..MAX_DEPTH)
            .map(|i| format!("d{i}"))
            .collect::<Vec<_>>()
            .join("/");
        rust_project(&dir, &deep);
        let shallow = (0..MAX_DEPTH - 1)
            .map(|i| format!("s{i}"))
            .collect::<Vec<_>>()
            .join("/");
        let kept = rust_project(&dir, &shallow);
        let beside = names(&["Cargo.toml"]);
        let markers = cargo_markers();
        let output = rust(&beside, &markers);
        assert_eq!(
            find(dir.path(), &output, &nothing_kept).folders,
            vec![kept.clone()]
        );
        assert!(output.covers(dir.path(), &kept));
        let too_deep = dir.path().join(&deep).join("target");
        assert!(output.is_one(&too_deep));
        assert!(!output.covers(dir.path(), &too_deep));
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_reported_and_its_neighbours_still_walked() {
        let dir = TempDir::new();
        rust_project(&dir, "locked/app");
        let kept = rust_project(&dir, "repos/app");
        let locked = dir.path().join("locked");
        let gone = dir.path().join("gone");
        std::fs::create_dir_all(&gone).expect("mkdir");
        let reader = |d: &Path| {
            if d == locked {
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            } else if d == gone {
                Err(std::io::Error::from(std::io::ErrorKind::NotFound))
            } else {
                real_folders(d)
            }
        };
        let beside = names(&["Cargo.toml"]);
        let markers = cargo_markers();
        let found = walk(dir.path(), &rust(&beside, &markers), &nothing_kept, &reader);
        assert_eq!(found.folders, vec![kept]);
        let unread: Vec<&Path> = found.unread.iter().map(|(p, _)| p.as_path()).collect();
        assert_eq!(
            unread,
            vec![locked.as_path()],
            "a folder gone since is not a miss"
        );
        assert_eq!(
            found.unread[0].1.kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn a_missing_root_finds_nothing() {
        let dir = TempDir::new();
        let beside = names(&["Cargo.toml"]);
        let markers = cargo_markers();
        let found = find(
            &dir.path().join("nope"),
            &rust(&beside, &markers),
            &nothing_kept,
        );
        assert!(found.folders.is_empty());
    }

    #[test]
    fn covers_checks_the_place_and_the_proof_again() {
        let dir = TempDir::new();
        let target = rust_project(&dir, "repos/app");
        let beside = names(&["Cargo.toml"]);
        let markers = cargo_markers();
        let output = rust(&beside, &markers);
        assert!(output.covers(dir.path(), &target));
        // Outside the starting folder.
        let elsewhere = TempDir::new();
        assert!(!output.covers(elsewhere.path(), &target));
        // The starting folder itself is not an output.
        assert!(!output.covers(dir.path(), dir.path()));
        // Through a folder the walk skips.
        let hidden = rust_project(&dir, ".hidden/app");
        assert!(output.is_one(&hidden));
        assert!(!output.covers(dir.path(), &hidden));
        // The proof is gone since the scan.
        std::fs::rename(
            dir.path().join(r"repos\app\Cargo.toml"),
            dir.path().join(r"repos\app\moved.toml"),
        )
        .expect("rename");
        assert!(!output.covers(dir.path(), &target));
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_never_followed_or_offered() {
        let dir = TempDir::new();
        let real = TempDir::new();
        rust_project(&real, "app");
        crate::testutil::make_junction(&dir.path().join("linked"), real.path());
        // A junction named like the output, beside a manifest.
        dir.write("repos/app/Cargo.toml", 10);
        crate::testutil::make_junction(
            &dir.path().join(r"repos\app\target"),
            &real.path().join(r"app\target"),
        );
        let beside = names(&["Cargo.toml"]);
        let markers = cargo_markers();
        let output = rust(&beside, &markers);
        assert!(find(dir.path(), &output, &nothing_kept).folders.is_empty());
        assert!(!output.is_one(&dir.path().join(r"repos\app\target")));
    }
}
