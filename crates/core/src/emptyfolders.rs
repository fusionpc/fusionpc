//! Empty folders: folders with no files in them or below them.
//!
//! A folder counts as empty only if everything below it is more empty folders. Anything else, a
//! file of any kind, a link, a folder that cannot be read or one that is off limits, makes it
//! "not empty", so a folder is never reported on a guess. Only the topmost empty folder of a chain
//! is listed, and the folders given to search are never listed themselves. Removal goes to the
//! Recycle Bin, after checking again that the folder is still empty.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

use crate::duplicates::RemoveStatus;
use crate::paths::{components_for_compare, is_link};

#[derive(Debug, Clone, Default, Serialize)]
pub struct EmptyReport {
    /// The topmost empty folders, in path order.
    pub folders: Vec<PathBuf>,
    pub folders_checked: u64,
    /// Folders that could not be read (they are treated as not empty).
    pub unreadable: u64,
    pub cancelled: bool,
}

/// The person's `AppData` folders (Roaming, Local, and the whole `AppData` for LocalLow), which an
/// empty-folder search leaves alone: programs keep folders there that are empty until they need
/// them, and expect them to stay. Every front end adds these to its off-limits list.
pub fn app_data_folders(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = ["APPDATA", "LOCALAPPDATA"]
        .iter()
        .filter_map(|name| env(name).map(PathBuf::from))
        .collect();
    if let Some(home) = env("USERPROFILE") {
        folders.push(PathBuf::from(home).join("AppData"));
    }
    folders
}

pub struct Options<'a> {
    pub off_limits: &'a [PathBuf],
}

fn is_inside(path: &Path, off_limits: &[Vec<String>]) -> bool {
    let parts = components_for_compare(&path.to_string_lossy());
    off_limits
        .iter()
        .any(|o| !o.is_empty() && parts.starts_with(o))
}

/// One folder met while walking, with the folder it was found in.
struct Node {
    path: PathBuf,
    parent: Option<usize>,
    /// A file, link, unreadable or off-limits thing was found in or under it.
    has_content: bool,
}

/// Searches `roots` for empty folders.
pub fn find(roots: &[PathBuf], opts: &Options<'_>, cancel: &AtomicBool) -> EmptyReport {
    let off_limits: Vec<Vec<String>> = opts
        .off_limits
        .iter()
        .map(|p| components_for_compare(&p.to_string_lossy()))
        .collect();
    let mut report = EmptyReport::default();
    let mut nodes: Vec<Node> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut root_indexes: Vec<usize> = Vec::new();
    for root in roots {
        // Made absolute, as the off-limits folders are; a tool's folder, or one inside it, is
        // never searched.
        let (root, tool) = match crate::paths::search_root(root) {
            Some(root) => (root, false),
            None => (root.clone(), true),
        };
        let content = tool || is_inside(&root, &off_limits);
        nodes.push(Node {
            path: root,
            parent: None,
            has_content: content,
        });
        root_indexes.push(nodes.len() - 1);
        if !content {
            stack.push(nodes.len() - 1);
        }
    }
    while let Some(index) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            return report;
        }
        let dir = nodes[index].path.clone();
        report.folders_checked += 1;
        let Ok(read) = fs::read_dir(&dir) else {
            report.unreadable += 1;
            nodes[index].has_content = true;
            continue;
        };
        for item in read.flatten() {
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                nodes[index].has_content = true;
                continue;
            };
            // A file, a link, anything off limits and a tool's folder (`.git`, `node_modules`, a
            // build cache: its tool may expect even an empty one) all count as content.
            if is_link(&meta)
                || !meta.is_dir()
                || is_inside(&path, &off_limits)
                || crate::paths::is_tool_folder(&path)
            {
                nodes[index].has_content = true;
            } else {
                nodes.push(Node {
                    path,
                    parent: Some(index),
                    has_content: false,
                });
                stack.push(nodes.len() - 1);
            }
        }
    }
    // Children come after their parents in `nodes`, so one pass from the end passes content up.
    for index in (0..nodes.len()).rev() {
        if nodes[index].has_content
            && let Some(parent) = nodes[index].parent
        {
            nodes[parent].has_content = true;
        }
    }
    let mut folders: Vec<PathBuf> = nodes
        .iter()
        .enumerate()
        .filter(|(index, node)| {
            let is_root = root_indexes.contains(index);
            // A chain is listed once, from its top. The folder searched is never listed, so its
            // children are the tops of their own chains even when the whole folder is empty.
            let parent_empty = node
                .parent
                .is_some_and(|p| !nodes[p].has_content && !root_indexes.contains(&p));
            !node.has_content && !is_root && !parent_empty
        })
        .map(|(_, node)| node.path.clone())
        .collect();
    folders.sort();
    report.folders = folders;
    report
}

/// Whether a folder has nothing but empty folders in it, right now.
fn is_empty_tree(dir: &Path) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(read) = fs::read_dir(&current) else {
            return false;
        };
        for item in read.flatten() {
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                return false;
            };
            if is_link(&meta) || !meta.is_dir() {
                return false;
            }
            stack.push(path);
        }
    }
    true
}

/// Sends each folder to the Recycle Bin if it is still an empty folder (not a link, nothing in
/// it or below it).
pub fn remove(
    folders: &[PathBuf],
    recycle: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<(PathBuf, RemoveStatus)> {
    folders
        .iter()
        .map(|folder| {
            let status = match fs::symlink_metadata(folder) {
                Err(_) => RemoveStatus::Refused("the folder is already gone".to_string()),
                Ok(meta) if is_link(&meta) || !meta.is_dir() => {
                    RemoveStatus::Refused("not a plain folder".to_string())
                }
                Ok(_) if !is_empty_tree(folder) => {
                    RemoveStatus::Refused("something was put in it since the search".to_string())
                }
                Ok(_) => match recycle(folder) {
                    Ok(()) => RemoveStatus::Removed,
                    Err(e) => RemoveStatus::Failed(e.to_string()),
                },
            };
            (folder.clone(), status)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_data_is_listed_for_the_off_limits() {
        let env = |name: &str| match name {
            "APPDATA" => Some(r"C:\Users\you\AppData\Roaming".to_string()),
            "USERPROFILE" => Some(r"C:\Users\you".to_string()),
            _ => None,
        };
        assert_eq!(
            app_data_folders(&env),
            [
                PathBuf::from(r"C:\Users\you\AppData\Roaming"),
                PathBuf::from(r"C:\Users\you\AppData")
            ]
        );
    }
    use crate::testutil::TempDir;
    use std::cell::RefCell;

    fn mkdir(dir: &TempDir, rel: &str) -> PathBuf {
        let path = dir.path().join(rel);
        fs::create_dir_all(&path).expect("mkdir");
        path
    }

    fn search(dir: &TempDir) -> EmptyReport {
        find(
            &[dir.path().to_path_buf()],
            &Options { off_limits: &[] },
            &AtomicBool::new(false),
        )
    }

    fn names(report: &EmptyReport, dir: &TempDir) -> Vec<String> {
        report
            .folders
            .iter()
            .map(|f| {
                f.strip_prefix(dir.path())
                    .expect("inside")
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn only_the_topmost_of_a_chain_of_empty_folders_is_listed_and_folders_with_files_are_not() {
        let dir = TempDir::new();
        mkdir(&dir, "empty/inner/deeper");
        mkdir(&dir, "keep/sub");
        dir.write("keep/file.txt", 3);
        mkdir(&dir, "mixed/empty-part");
        dir.write("mixed/other/data.bin", 3);
        let report = search(&dir);
        assert_eq!(
            names(&report, &dir),
            ["empty", "keep/sub", "mixed/empty-part"]
        );
        assert!(report.folders_checked >= 8);
        // The folder searched is never listed, even when it is empty itself.
        let nothing = TempDir::new();
        assert!(search(&nothing).folders.is_empty());
    }

    #[test]
    fn a_folder_that_cannot_be_judged_or_is_off_limits_is_never_called_empty() {
        let dir = TempDir::new();
        mkdir(&dir, "private/secret-empty");
        mkdir(&dir, "plain/empty");
        let private = dir.path().join("private");
        let report = find(
            &[dir.path().to_path_buf()],
            &Options {
                off_limits: &[private],
            },
            &AtomicBool::new(false),
        );
        // "private" is off limits, so it is not touched; "plain" holds only an empty folder.
        assert_eq!(names(&report, &dir), ["plain"]);
        let missing = find(
            &[dir.path().join("not-there")],
            &Options { off_limits: &[] },
            &AtomicBool::new(false),
        );
        assert!(missing.folders.is_empty());
        assert_eq!(missing.unreadable, 1);
    }

    #[test]
    fn a_tools_empty_folder_is_never_listed() {
        let dir = TempDir::new();
        for folder in [
            "site/node_modules/pkg",
            "repo/.git/refs",
            "app/target/debug",
            "plain/empty",
        ] {
            std::fs::create_dir_all(dir.path().join(folder)).expect("made");
        }
        std::fs::write(
            dir.path().join("app/target/CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55",
        )
        .expect("written");
        let find_in = |root: &str| {
            find(
                &[dir.path().join(root)],
                &Options { off_limits: &[] },
                &AtomicBool::new(false),
            )
            .folders
        };
        let listed = find_in("");
        assert_eq!(listed, vec![dir.path().join("plain")], "{listed:?}");
        assert!(
            find_in("site/node_modules").is_empty(),
            "a tool's folder searched directly"
        );
    }

    #[test]
    fn removal_checks_again_and_goes_through_the_recycle_function() {
        let dir = TempDir::new();
        let a = mkdir(&dir, "a/inner");
        let b = mkdir(&dir, "b");
        let c = mkdir(&dir, "c");
        let report = search(&dir);
        assert_eq!(report.folders.len(), 3);
        // b gets a file after the search; c disappears.
        fs::write(b.join("new.txt"), b"x").expect("write");
        #[allow(clippy::disallowed_methods)] // a test removes its own scratch folder
        fs::remove_dir(&c).expect("remove");
        let recycled = RefCell::new(Vec::new());
        let results = remove(&report.folders, &|p| {
            recycled.borrow_mut().push(p.to_path_buf());
            Ok(())
        });
        let by_name = |p: &Path| results.iter().find(|(x, _)| x == p).map(|(_, s)| s.clone());
        assert_eq!(by_name(&dir.path().join("a")), Some(RemoveStatus::Removed));
        assert!(
            matches!(by_name(&b), Some(RemoveStatus::Refused(why)) if why.contains("since the search"))
        );
        assert!(matches!(by_name(&c), Some(RemoveStatus::Refused(why)) if why.contains("gone")));
        assert_eq!(*recycled.borrow(), vec![dir.path().join("a")]);
        let _ = a;
        let failing = remove(&[dir.path().join("a")], &|_| Err(io::Error::other("no")));
        assert!(matches!(&failing[0].1, RemoveStatus::Failed(_)));
    }

    #[test]
    fn a_stop_request_ends_the_search() {
        let dir = TempDir::new();
        mkdir(&dir, "x/y");
        let stop = AtomicBool::new(true);
        let report = find(
            &[dir.path().to_path_buf()],
            &Options { off_limits: &[] },
            &stop,
        );
        assert!(report.cancelled && report.folders.is_empty());
    }
}
