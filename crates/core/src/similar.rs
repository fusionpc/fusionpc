//! Similar pictures: photos that look the same although their bytes differ (a resized copy, a
//! re-saved JPEG, a screenshot of the same picture).
//!
//! Each picture is reduced to a 64-bit "difference hash": shrunk to 9 by 8 grey pixels, each bit
//! says whether a pixel is brighter than its right-hand neighbour. Pictures whose hashes differ in
//! only a few bits look alike. This finds candidates for a person to look at; it never decides.
//! Like the exact-duplicate finder it is read-only, skips links, cloud-only files and anything
//! off limits, and removal goes to the Recycle Bin only after the file is checked again.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::SystemTime;

use image::imageops::FilterType;
use rayon::prelude::*;
use serde::Serialize;

use crate::duplicates::RemoveStatus;
use crate::paths::{components_for_compare, is_cloud_placeholder, is_link};

/// File extensions that are looked at (what the `image` crate is built to read).
const EXTENSIONS: [&str; 6] = ["jpg", "jpeg", "png", "bmp", "gif", "jpe"];

/// Most pictures compared against each other in one search (the comparison is pairwise).
const MOST_PICTURES: usize = 40_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Picture {
    pub path: PathBuf,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    /// Seconds since 1970, when it was last changed (checked again before removal).
    pub modified: u64,
}

impl Picture {
    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SimilarGroup {
    pub pictures: Vec<Picture>,
}

impl SimilarGroup {
    /// Bytes that would be freed by keeping only the biggest file.
    pub fn wasted(&self) -> u64 {
        let total: u64 = self.pictures.iter().map(|p| p.size).sum();
        total - self.pictures.iter().map(|p| p.size).max().unwrap_or(0)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SimilarReport {
    pub groups: Vec<SimilarGroup>,
    pub pictures_checked: u64,
    pub unreadable: u64,
    pub cancelled: bool,
    /// More pictures than one search compares; the rest were left out.
    pub truncated: bool,
}

impl SimilarReport {
    pub fn wasted(&self) -> u64 {
        self.groups.iter().map(SimilarGroup::wasted).sum()
    }
}

pub struct Options<'a> {
    /// Ignore pictures smaller than this many bytes (icons, thumbnails).
    pub min_size: u64,
    /// How many of the 64 bits may differ (0 is identical-looking; 5 is a good default).
    pub max_distance: u32,
    pub off_limits: &'a [PathBuf],
}

fn is_inside(path: &Path, off_limits: &[Vec<String>]) -> bool {
    let parts = components_for_compare(&path.to_string_lossy());
    off_limits
        .iter()
        .any(|o| !o.is_empty() && parts.starts_with(o))
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The difference hash and size of a picture, or `None` if it cannot be read as one.
pub fn hash_picture(path: &Path) -> Option<(u64, u32, u32)> {
    let picture = image::open(path).ok()?;
    let (width, height) = (picture.width(), picture.height());
    let small = picture.resize_exact(9, 8, FilterType::Triangle).to_luma8();
    let mut hash = 0u64;
    for y in 0..8u32 {
        for x in 0..8u32 {
            hash <<= 1;
            if small.get_pixel(x, y)[0] > small.get_pixel(x + 1, y)[0] {
                hash |= 1;
            }
        }
    }
    Some((hash, width, height))
}

/// A small copy of a picture as PNG, no wider or taller than `side` pixels, for showing similar
/// pictures side by side. `None` if it cannot be read as a picture.
pub fn thumbnail_png(path: &Path, side: u32) -> Option<Vec<u8>> {
    let picture = image::open(path).ok()?.thumbnail(side, side);
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
    Some(bytes.into_inner())
}

/// How many bits differ.
pub fn distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Groups hashes whose distance to a neighbour is within `max`: if A is near B and B is near C,
/// all three are one group. Returns groups of indexes, only those with two or more.
pub fn cluster(hashes: &[u64], max: u32) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..hashes.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..hashes.len() {
        for j in (i + 1)..hashes.len() {
            if distance(hashes[i], hashes[j]) <= max {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                if a != b {
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> =
        std::collections::BTreeMap::new();
    for i in 0..hashes.len() {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    groups.into_values().filter(|g| g.len() > 1).collect()
}

/// Searches `roots` for similar pictures.
pub fn find(
    roots: &[PathBuf],
    opts: &Options<'_>,
    cancel: &AtomicBool,
    progress: Option<&(dyn Fn(usize, usize) + Sync)>,
) -> SimilarReport {
    let mut report = SimilarReport::default();
    let off_limits: Vec<Vec<String>> = opts
        .off_limits
        .iter()
        .map(|p| components_for_compare(&p.to_string_lossy()))
        .collect();
    let mut files: Vec<(PathBuf, u64, u64)> = Vec::new();
    let mut stack: Vec<PathBuf> = roots
        .iter()
        .filter_map(|r| crate::paths::search_root(r))
        .filter(|r| !is_inside(r, &off_limits))
        .collect();
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            return report;
        }
        let Ok(read) = fs::read_dir(&dir) else {
            report.unreadable += 1;
            continue;
        };
        for item in read.flatten() {
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_link(&meta) || is_inside(&path, &off_limits) {
                continue;
            }
            if meta.is_dir() {
                // A tool's folder (a repository store, downloaded packages, a build cache).
                if !crate::paths::is_tool_folder(&path) {
                    stack.push(path);
                }
                continue;
            }
            let is_picture = path
                .extension()
                .is_some_and(|e| EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()));
            if meta.is_file()
                && is_picture
                && meta.len() >= opts.min_size.max(1)
                && !is_cloud_placeholder(&meta)
            {
                files.push((path, meta.len(), meta.modified().map(seconds).unwrap_or(0)));
            }
        }
    }
    report.pictures_checked = files.len() as u64;
    if files.len() > MOST_PICTURES {
        files.truncate(MOST_PICTURES);
        report.truncated = true;
    }

    let done = AtomicUsize::new(0);
    let unreadable = AtomicU64::new(0);
    let total = files.len();
    let hashed: Vec<Option<(u64, Picture)>> = files
        .par_iter()
        .map(|(path, size, modified)| {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let result = hash_picture(path).map(|(hash, width, height)| {
                (
                    hash,
                    Picture {
                        path: path.clone(),
                        size: *size,
                        width,
                        height,
                        modified: *modified,
                    },
                )
            });
            if result.is_none() {
                unreadable.fetch_add(1, Ordering::Relaxed);
            }
            let now = done.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(progress) = progress {
                progress(now, total);
            }
            result
        })
        .collect();
    report.unreadable += unreadable.load(Ordering::Relaxed);
    report.cancelled = cancel.load(Ordering::Relaxed);
    let pictures: Vec<(u64, Picture)> = hashed.into_iter().flatten().collect();
    let hashes: Vec<u64> = pictures.iter().map(|(h, _)| *h).collect();
    let mut groups: Vec<SimilarGroup> = cluster(&hashes, opts.max_distance)
        .into_iter()
        .map(|indexes| {
            let mut group: Vec<Picture> = indexes.iter().map(|i| pictures[*i].1.clone()).collect();
            // The biggest picture first, then the largest file, then by name.
            group.sort_by(|a, b| {
                b.pixels()
                    .cmp(&a.pixels())
                    .then(b.size.cmp(&a.size))
                    .then_with(|| a.path.cmp(&b.path))
            });
            SimilarGroup { pictures: group }
        })
        .collect();
    groups.sort_by(|a, b| {
        b.wasted()
            .cmp(&a.wasted())
            .then_with(|| a.pictures[0].path.cmp(&b.pictures[0].path))
    });
    report.groups = groups;
    report
}

/// The groups as a CSV file: one row per picture, the first of each group being the one kept.
pub fn csv(groups: &[SimilarGroup]) -> String {
    use crate::duplicates::csv_line;
    let mut out =
        csv_line(&["group", "action", "size_bytes", "width", "height", "path"].map(String::from));
    for (index, group) in groups.iter().enumerate() {
        for (n, picture) in group.pictures.iter().enumerate() {
            out.push_str(&csv_line(&[
                (index + 1).to_string(),
                if n == 0 { "keep" } else { "extra" }.to_string(),
                picture.size.to_string(),
                picture.width.to_string(),
                picture.height.to_string(),
                picture.path.to_string_lossy().into_owned(),
            ]));
        }
    }
    out
}

/// Sends `extras` to the Recycle Bin, keeping `keep`. Each extra must still be the same plain file
/// found by the search (same size and time); anything that changed since is left alone. The one
/// to keep must still exist.
pub fn remove(
    keep: &Picture,
    extras: &[Picture],
    recycle: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<(PathBuf, RemoveStatus)> {
    let same = |p: &Picture| -> Result<(), String> {
        let meta =
            fs::symlink_metadata(&p.path).map_err(|_| "the file is already gone".to_string())?;
        if !meta.is_file() || is_link(&meta) || is_cloud_placeholder(&meta) {
            return Err("not a plain local file".to_string());
        }
        let modified = meta.modified().map(seconds).unwrap_or(0);
        if meta.len() != p.size || modified != p.modified {
            return Err("it changed since the search".to_string());
        }
        Ok(())
    };
    let keep_key = components_for_compare(&keep.path.to_string_lossy());
    let keep_ok = same(keep);
    extras
        .iter()
        .map(|extra| {
            let status = (|| {
                if let Err(why) = &keep_ok {
                    return RemoveStatus::Refused(format!("the picture to keep: {why}"));
                }
                if components_for_compare(&extra.path.to_string_lossy()) == keep_key {
                    return RemoveStatus::Refused("that is the picture being kept".to_string());
                }
                if let Err(why) = same(extra) {
                    return RemoveStatus::Refused(why);
                }
                match recycle(&extra.path) {
                    Ok(()) => RemoveStatus::Removed,
                    Err(e) => RemoveStatus::Failed(e.to_string()),
                }
            })();
            (extra.path.clone(), status)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use image::{ImageBuffer, Rgb};
    use std::cell::RefCell;

    /// A picture with a diagonal gradient and a bright block somewhere, at any size.
    fn scene(width: u32, height: u32, block: (u32, u32)) -> ImageBuffer<Rgb<u8>, Vec<u8>> {
        ImageBuffer::from_fn(width, height, |x, y| {
            let (fx, fy) = (x * 100 / width, y * 100 / height);
            let in_block = (fx / 20, fy / 20) == block;
            let value = if in_block {
                250
            } else {
                u8::try_from((fx + fy) / 2 + 30).unwrap_or(255)
            };
            Rgb([value, value / 2, 200 - value / 2])
        })
    }

    fn save(dir: &TempDir, name: &str, picture: &ImageBuffer<Rgb<u8>, Vec<u8>>) -> PathBuf {
        let path = dir.path().join(name);
        picture.save(&path).expect("save picture");
        path
    }

    fn search(dir: &TempDir, distance: u32) -> SimilarReport {
        find(
            &[dir.path().to_path_buf()],
            &Options {
                min_size: 1,
                max_distance: distance,
                off_limits: &[],
            },
            &AtomicBool::new(false),
            None,
        )
    }

    #[test]
    fn a_resized_and_a_recompressed_copy_are_found_and_a_different_picture_is_not() {
        let dir = TempDir::new();
        save(&dir, "original.png", &scene(400, 300, (1, 1)));
        save(&dir, "small.png", &scene(100, 75, (1, 1)));
        save(&dir, "resaved.jpg", &scene(400, 300, (1, 1)));
        save(&dir, "other.png", &scene(400, 300, (3, 3)));
        std::fs::write(dir.path().join("notes.txt"), "not a picture").expect("write");
        let report = search(&dir, 5);
        assert_eq!(report.pictures_checked, 4);
        assert_eq!(report.groups.len(), 1, "{:?}", report.groups);
        let names: Vec<String> = report.groups[0]
            .pictures
            .iter()
            .map(|p| {
                p.path
                    .file_name()
                    .expect("name")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert!(!names.contains(&"other.png".to_string()), "{names:?}");
        assert_eq!(names.len(), 3);
        // The biggest picture is listed first, to be the default copy to keep.
        assert_eq!(report.groups[0].pictures[0].width, 400);
        assert!(report.wasted() > 0);
    }

    #[test]
    fn a_thumbnail_is_a_small_png_and_a_non_picture_has_none() {
        let dir = TempDir::new();
        let path = save(&dir, "big.png", &scene(800, 400, (1, 1)));
        let png = thumbnail_png(&path, 160).expect("thumbnail");
        let small = image::load_from_memory(&png).expect("a picture");
        assert_eq!(
            (small.width(), small.height()),
            (160, 80),
            "the shape is kept"
        );
        std::fs::write(dir.path().join("notes.txt"), "text").expect("write");
        assert_eq!(thumbnail_png(&dir.path().join("notes.txt"), 160), None);
    }

    #[test]
    fn a_stricter_distance_finds_fewer_and_files_that_are_not_pictures_are_counted_unreadable() {
        let dir = TempDir::new();
        save(&dir, "a.png", &scene(200, 200, (2, 2)));
        save(&dir, "b.png", &scene(200, 200, (2, 2)));
        std::fs::write(dir.path().join("broken.jpg"), "this is not a jpeg").expect("write");
        let report = search(&dir, 0);
        assert_eq!(report.groups.len(), 1);
        assert_eq!(
            report.unreadable, 1,
            "the broken file is skipped, not fatal"
        );
        let empty = TempDir::new();
        assert!(search(&empty, 5).groups.is_empty());
    }

    #[test]
    fn hashing_is_stable_and_distance_counts_differing_bits() {
        let dir = TempDir::new();
        let a = save(&dir, "a.png", &scene(120, 90, (0, 0)));
        let first = hash_picture(&a).expect("hash");
        assert_eq!(first, hash_picture(&a).expect("hash again"));
        assert_eq!((first.1, first.2), (120, 90));
        assert_eq!(distance(0b1011, 0b0010), 2);
        assert_eq!(distance(u64::MAX, 0), 64);
    }

    #[test]
    fn clusters_chain_through_neighbours_and_ignore_loners() {
        // 0 is near 1, 1 is near 2, so all three are one group; 3 is alone.
        let hashes = [0b0000u64, 0b0011, 0b1111, u64::MAX];
        assert_eq!(cluster(&hashes, 2), vec![vec![0, 1, 2]]);
        assert!(cluster(&hashes, 0).is_empty());
    }

    #[test]
    fn off_limits_folders_and_links_are_not_searched() {
        let dir = TempDir::new();
        std::fs::create_dir_all(dir.path().join("keep")).expect("mkdir");
        std::fs::create_dir_all(dir.path().join("private")).expect("mkdir");
        save(&dir, "keep/a.png", &scene(100, 100, (1, 1)));
        save(&dir, "private/b.png", &scene(100, 100, (1, 1)));
        let report = find(
            &[dir.path().to_path_buf()],
            &Options {
                min_size: 1,
                max_distance: 5,
                off_limits: &[dir.path().join("private")],
            },
            &AtomicBool::new(false),
            None,
        );
        assert_eq!(report.pictures_checked, 1);
        assert!(report.groups.is_empty());
    }

    #[test]
    fn removal_recycles_unchanged_extras_and_refuses_what_changed_or_the_kept_picture() {
        let dir = TempDir::new();
        let a = save(&dir, "a.png", &scene(100, 100, (1, 1)));
        let b = save(&dir, "b.png", &scene(100, 100, (1, 1)));
        let c = save(&dir, "c.png", &scene(100, 100, (1, 1)));
        let report = search(&dir, 5);
        let group = &report.groups[0].pictures;
        let find_pic = |p: &Path| {
            group
                .iter()
                .find(|x| x.path == p)
                .expect("in group")
                .clone()
        };
        let (keep, extra_b, extra_c) = (find_pic(&a), find_pic(&b), find_pic(&c));
        // c changes after the search.
        std::fs::write(&c, b"edited since").expect("edit");
        let recycled = RefCell::new(Vec::new());
        let results = remove(&keep, &[extra_b.clone(), extra_c, keep.clone()], &|p| {
            recycled.borrow_mut().push(p.to_path_buf());
            Ok(())
        });
        assert_eq!(results[0].1, RemoveStatus::Removed);
        assert!(
            matches!(&results[1].1, RemoveStatus::Refused(why) if why.contains("changed")),
            "{:?}",
            results[1]
        );
        assert!(matches!(&results[2].1, RemoveStatus::Refused(why) if why.contains("being kept")));
        assert_eq!(*recycled.borrow(), vec![b.clone()]);
        // A kept picture that is gone stops every removal.
        #[allow(clippy::disallowed_methods)] // a test removes its own scratch file
        std::fs::remove_file(&a).expect("remove");
        let stopped = remove(&keep, &[extra_b], &|_| Ok(()));
        assert!(
            matches!(&stopped[0].1, RemoveStatus::Refused(why) if why.contains("to keep")),
            "{stopped:?}"
        );
    }
}
