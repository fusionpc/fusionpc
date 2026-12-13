//! Space: what uses the disk. Read-only; nothing here changes a file.
//!
//! [`analyze`] measures the direct children of a folder (each folder's size includes everything
//! under it) and lists the largest files found anywhere below. Links are not followed, and
//! cloud-only placeholders count as zero, so looking never downloads anything or loops. Sizes are
//! logical (what Explorer shows as "Size"), not clusters on disk.
//!
//! The same walk keeps a [`Tree`] of the folders below, so the page can show any folder's map
//! without measuring again.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use rayon::prelude::*;
use serde::Serialize;

use crate::paths::{is_cloud_placeholder, is_link};

/// How many of the largest files are kept.
pub const LARGEST_FILES: usize = 100;

/// How many of its biggest files each folder in the [`Tree`] keeps.
pub const FOLDER_FILES: usize = 16;

/// A folder below one part in this many of the whole keeps no list of what is in it.
pub const KEEP_SHARE: u64 = 5000;

/// Files not changed for this long count as old in the report.
pub const STALE_AFTER: Duration = Duration::from_secs(365 * 86_400);

/// What a file is, from its extension. Only a guide to where the space went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum Kind {
    Pictures,
    Video,
    Audio,
    Documents,
    Archives,
    Programs,
    Code,
    Other,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Pictures,
        Kind::Video,
        Kind::Audio,
        Kind::Documents,
        Kind::Archives,
        Kind::Programs,
        Kind::Code,
        Kind::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Pictures => "Pictures",
            Kind::Video => "Video",
            Kind::Audio => "Music and audio",
            Kind::Documents => "Documents",
            Kind::Archives => "Archives and disk images",
            Kind::Programs => "Programs and libraries",
            Kind::Code => "Code and data",
            Kind::Other => "Other",
        }
    }

    pub fn of(path: &Path) -> Kind {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tif" | "tiff" | "webp" | "heic" | "raw"
            | "cr2" | "nef" | "arw" | "dng" | "svg" | "psd" | "ico" => Kind::Pictures,
            "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "mpg" | "mpeg"
            | "ts" | "vob" => Kind::Video,
            "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "wma" | "opus" | "aiff" => Kind::Audio,
            "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pdf" | "txt" | "rtf" | "odt"
            | "ods" | "odp" | "csv" | "md" | "epub" => Kind::Documents,
            "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "iso" | "img" | "vhd" | "vhdx"
            | "vmdk" | "wim" | "cab" | "msi" => Kind::Archives,
            "exe" | "dll" | "sys" | "msix" | "appx" | "so" | "lib" | "pdb" | "ocx" => {
                Kind::Programs
            }
            "rs" | "py" | "js" | "html" | "css" | "json" | "xml" | "c" | "cpp" | "h" | "cs"
            | "java" | "go" | "sql" | "db" | "sqlite" | "log" | "yml" | "yaml" | "toml" => {
                Kind::Code
            }
            _ => Kind::Other,
        }
    }
}

/// How much of one kind of file there is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct KindTotal {
    pub kind: Kind,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// Bytes, including everything below for a folder.
    pub size: u64,
    /// Files in it (1 for a file).
    pub files: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BigFile {
    pub path: PathBuf,
    pub size: u64,
    /// When it was last changed, in seconds since 1970; 0 if Windows did not say.
    pub modified: u64,
}

impl BigFile {
    /// Whether it has not been changed for over a year as of `now` (never, if the time is not
    /// known).
    pub fn is_stale(&self, now: SystemTime) -> bool {
        if self.modified == 0 {
            return false;
        }
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(self.modified);
        now.duration_since(then).is_ok_and(|age| age > STALE_AFTER)
    }
}

/// One folder of a [`Tree`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Folder {
    /// The folder it is in; `None` for the folder measured.
    pub parent: Option<usize>,
    /// Its name as Windows has it, so the path built from it opens the same folder.
    pub name: OsString,
    /// Bytes and files, including everything below.
    pub size: u64,
    pub files: u64,
    /// Whether `folders` and `biggest_files` say what is in it. A folder too small to keep them
    /// has to be measured again to look inside.
    pub listed: bool,
    /// Its subfolders, as places in [`Tree::folders`].
    pub folders: Vec<usize>,
    /// Its own biggest files (up to [`FOLDER_FILES`]): name and bytes.
    pub biggest_files: Vec<(OsString, u64)>,
}

/// Every folder below the one measured, by size, so its map can be shown without measuring again.
/// The first is the folder measured, and a folder always comes after the one it is in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tree {
    pub folders: Vec<Folder>,
}

impl Tree {
    /// Where folder `at` is, below `root` (where the tree was measured).
    pub fn path(&self, root: &Path, at: usize) -> PathBuf {
        let mut names = Vec::new();
        let mut here = Some(at);
        while let Some(i) = here {
            let Some(folder) = self.folders.get(i) else {
                break;
            };
            if folder.parent.is_some() {
                names.push(folder.name.as_os_str());
            }
            here = folder.parent;
        }
        let mut path = root.to_path_buf();
        path.extend(names.iter().rev());
        path
    }

    /// The listed folder at `path`, below `root`, if the tree holds what is in it. A name that
    /// matches exactly wins over one that differs only in case.
    pub fn find(&self, root: &Path, path: &Path) -> Option<usize> {
        let below = path.strip_prefix(root).ok()?;
        let mut at = 0;
        for name in below.components() {
            at = self.child(at, name.as_os_str())?;
        }
        self.folders.get(at).filter(|f| f.listed).map(|_| at)
    }

    /// Folder `at`'s subfolder called `name`: the exact name, else one differing only in case.
    fn child(&self, at: usize, name: &OsStr) -> Option<usize> {
        let children = &self.folders.get(at)?.folders;
        let named = |same: &dyn Fn(&OsStr) -> bool| {
            children
                .iter()
                .copied()
                .find(|i| self.folders.get(*i).is_some_and(|f| same(&f.name)))
        };
        named(&|n| n == name).or_else(|| {
            let wanted = name.to_string_lossy();
            named(&|n| n.to_string_lossy().eq_ignore_ascii_case(&wanted))
        })
    }

    /// What folder `at` holds, biggest first: its subfolders and its biggest files.
    pub fn entries(&self, root: &Path, at: usize) -> Vec<Entry> {
        let Some(folder) = self.folders.get(at) else {
            return Vec::new();
        };
        let here = self.path(root, at);
        let mut entries: Vec<Entry> = folder
            .folders
            .iter()
            .filter_map(|i| self.folders.get(*i))
            .map(|f| Entry {
                name: f.name.to_string_lossy().into_owned(),
                path: here.join(&f.name),
                size: f.size,
                files: f.files,
                is_dir: true,
            })
            .chain(folder.biggest_files.iter().map(|(name, size)| Entry {
                name: name.to_string_lossy().into_owned(),
                path: here.join(name),
                size: *size,
                files: 1,
                is_dir: false,
            }))
            .collect();
        entries.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
        entries
    }

    /// Adds `below`, the folders of a subfolder (its own first), under folder 0.
    fn graft(&mut self, below: Vec<Folder>) {
        let offset = self.folders.len();
        for mut folder in below {
            folder.parent = Some(folder.parent.map_or(0, |p| p + offset));
            for child in &mut folder.folders {
                *child += offset;
            }
            self.folders.push(folder);
        }
        if let Some(root) = self.folders.first_mut() {
            root.folders.push(offset);
        }
    }

    /// Keeps what is in each folder of at least `threshold` bytes (and the first), and lets the
    /// rest go, so a whole drive's tree stays small.
    fn prune(self, threshold: u64) -> Tree {
        let mut old: Vec<Option<Folder>> = self.folders.into_iter().map(Some).collect();
        let mut kept: Vec<Folder> = Vec::new();
        let mut queue = VecDeque::from([(0usize, None::<usize>)]);
        while let Some((was, parent)) = queue.pop_front() {
            let Some(mut folder) = old.get_mut(was).and_then(Option::take) else {
                continue;
            };
            let at = kept.len();
            folder.parent = parent;
            folder.listed = parent.is_none() || folder.size >= threshold;
            let children = std::mem::take(&mut folder.folders);
            if folder.listed {
                queue.extend(children.into_iter().map(|c| (c, Some(at))));
            } else {
                folder.biggest_files = Vec::new();
            }
            if let Some(up) = parent.and_then(|p| kept.get_mut(p)) {
                up.folders.push(at);
            }
            kept.push(folder);
        }
        Tree { folders: kept }
    }
}

/// Keeps `name` among a folder's biggest files if it is one of them.
fn keep_biggest(files: &mut Vec<(OsString, u64)>, name: OsString, size: u64) {
    if files.len() < FOLDER_FILES {
        files.push((name, size));
    } else if let Some(smallest) = files
        .iter_mut()
        .min_by_key(|(_, s)| *s)
        .filter(|(_, s)| size > *s)
    {
        *smallest = (name, size);
    }
}

/// The last part of `path` as Windows has it (the whole of it for a drive).
fn native_name(path: &Path) -> OsString {
    path.file_name().unwrap_or(path.as_os_str()).to_os_string()
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy())
        .into_owned()
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SpaceReport {
    pub root: PathBuf,
    /// Direct children, largest first.
    pub entries: Vec<Entry>,
    pub total: u64,
    pub files: u64,
    /// The largest files anywhere below `root`, largest first.
    pub largest: Vec<BigFile>,
    /// Folders that could not be read (usually access denied).
    pub unreadable: u64,
    pub cancelled: bool,
    /// Space by kind of file, biggest first (kinds with nothing are left out).
    pub kinds: Vec<KindTotal>,
    /// Files not changed for over a year: how many and how big.
    pub stale_files: u64,
    pub stale_bytes: u64,
    /// The folders below, for showing any of them without measuring again.
    #[serde(skip)]
    pub tree: std::sync::Arc<Tree>,
}

/// What one subtree held.
#[derive(Default)]
struct Tally {
    size: u64,
    files: u64,
    unreadable: u64,
    /// A min-heap of the largest files, capped at [`LARGEST_FILES`].
    largest: BinaryHeap<Reverse<(u64, PathBuf, u64)>>,
    /// Files and bytes per [`Kind`], in the order of [`Kind::ALL`].
    kinds: [(u64, u64); 8],
    stale: (u64, u64),
}

impl Tally {
    fn add_file(&mut self, path: PathBuf, size: u64, modified: Option<SystemTime>) {
        self.size = self.size.saturating_add(size);
        self.files += 1;
        let slot = Kind::ALL
            .iter()
            .position(|k| *k == Kind::of(&path))
            .unwrap_or(7);
        self.kinds[slot].0 += 1;
        self.kinds[slot].1 = self.kinds[slot].1.saturating_add(size);
        if modified.is_some_and(|m| m.elapsed().is_ok_and(|age| age > STALE_AFTER)) {
            self.stale.0 += 1;
            self.stale.1 = self.stale.1.saturating_add(size);
        }
        let seconds = modified
            .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        self.keep_large(size, path, seconds);
    }

    fn keep_large(&mut self, size: u64, path: PathBuf, modified: u64) {
        if self.largest.len() < LARGEST_FILES {
            self.largest.push(Reverse((size, path, modified)));
        } else if self
            .largest
            .peek()
            .is_some_and(|Reverse((smallest, _, _))| size > *smallest)
        {
            self.largest.pop();
            self.largest.push(Reverse((size, path, modified)));
        }
    }

    fn merge(&mut self, other: Tally) {
        self.size = self.size.saturating_add(other.size);
        self.files += other.files;
        self.unreadable += other.unreadable;
        for (mine, theirs) in self.kinds.iter_mut().zip(other.kinds) {
            mine.0 += theirs.0;
            mine.1 = mine.1.saturating_add(theirs.1);
        }
        self.stale.0 += other.stale.0;
        self.stale.1 = self.stale.1.saturating_add(other.stale.1);
        for Reverse((size, path, modified)) in other.largest {
            self.keep_large(size, path, modified);
        }
    }
}

/// The smallest folder, in bytes, that keeps what is in it: 1/[`KEEP_SHARE`] of `total`,
/// rounded up so a folder below that share never keeps it.
fn keep_from(total: u64) -> u64 {
    total.div_ceil(KEEP_SHARE)
}

/// A folder's entries with what the listing says of each. An entry that cannot be listed, or
/// whose details cannot be read, is counted in `unreadable` so a total never looks whole when it
/// is not.
/// The entries come one at a time, as the listing gives them, so a huge folder is never held.
fn listed<'a, E: ListedEntry + 'a>(
    read: impl Iterator<Item = io::Result<E>> + 'a,
    unreadable: &'a mut u64,
) -> impl Iterator<Item = (E, fs::Metadata)> + 'a {
    read.filter_map(move |item| {
        match item.and_then(|item| item.details().map(|meta| (item, meta))) {
            Ok(pair) => Some(pair),
            Err(_) => {
                *unreadable += 1;
                None
            }
        }
    })
}

/// What [`listed`] needs of a folder entry; a trait so tests can make entries that fail.
trait ListedEntry {
    fn details(&self) -> io::Result<fs::Metadata>;
}

impl ListedEntry for fs::DirEntry {
    fn details(&self) -> io::Result<fs::Metadata> {
        self.metadata()
    }
}

/// Walks `start` with an explicit stack (no recursion, so depth is not a limit), and returns
/// its folders too, `start` first, each with its size including everything below.
fn walk(start: &Path, cancel: &AtomicBool, bytes_seen: &AtomicU64) -> (Tally, Vec<Folder>) {
    let mut tally = Tally::default();
    let mut folders = vec![Folder {
        name: native_name(start),
        ..Folder::default()
    }];
    let mut stack = vec![(start.to_path_buf(), 0usize)];
    while let Some((dir, at)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(read) = fs::read_dir(&dir) else {
            tally.unreadable += 1;
            continue;
        };
        let mut skipped = 0;
        for (item, meta) in listed(read, &mut skipped) {
            // What the folder's listing already says: no file is opened, which makes the walk
            // several times faster, and a link is seen as a link, never followed.
            if is_link(&meta) {
                continue;
            }
            if meta.is_dir() {
                let child = folders.len();
                folders.push(Folder {
                    parent: Some(at),
                    name: item.file_name(),
                    ..Folder::default()
                });
                if let Some(folder) = folders.get_mut(at) {
                    folder.folders.push(child);
                }
                stack.push((item.path(), child));
            } else if meta.is_file() && !is_cloud_placeholder(&meta) {
                bytes_seen.fetch_add(meta.len(), Ordering::Relaxed);
                if let Some(folder) = folders.get_mut(at) {
                    folder.size = folder.size.saturating_add(meta.len());
                    folder.files += 1;
                    keep_biggest(&mut folder.biggest_files, item.file_name(), meta.len());
                }
                tally.add_file(item.path(), meta.len(), meta.modified().ok());
            }
        }
        tally.unreadable += skipped;
    }
    // A folder comes after the one it is in, so going backwards adds each into its parent once
    // its own total is complete.
    for i in (1..folders.len()).rev() {
        let Some((size, files, parent)) = folders.get(i).map(|f| (f.size, f.files, f.parent))
        else {
            continue;
        };
        if let Some(up) = parent.and_then(|p| folders.get_mut(p)) {
            up.size = up.size.saturating_add(size);
            up.files += files;
        }
    }
    (tally, folders)
}

/// One rectangle of a tree map: where item `index` of the sizes goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tile {
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// One strip of a tree map, in proportions rather than pixels, so a layout that stretches (star
/// columns in a window) can follow it: the strip takes `share` (0 to 1) of what is left, as a
/// column on the left (`column`) or a row along the top, and its items fill it in order, each
/// `(index, share of the strip)`. The last strip takes all that is left.
#[derive(Debug, Clone, PartialEq)]
pub struct Strip {
    pub column: bool,
    pub share: f64,
    pub items: Vec<(usize, f64)>,
}

/// The same squarified layout as [`treemap`], as strips for a `width` by `height` area.
pub fn treemap_strips(sizes: &[u64], width: f32, height: f32) -> Vec<Strip> {
    let mut strips = Vec::new();
    let (mut w, mut h) = (f64::from(width), f64::from(height));
    for (column, thickness, row) in squarify(sizes, width, height) {
        let row_area: f64 = row.iter().map(|(_, a)| a).sum();
        let room = if column { w } else { h };
        strips.push(Strip {
            column,
            share: if room > 0.0 {
                (thickness / room).min(1.0)
            } else {
                1.0
            },
            items: row
                .iter()
                .map(|(i, a)| (*i, if row_area > 0.0 { a / row_area } else { 0.0 }))
                .collect(),
        });
        if column {
            w -= thickness;
        } else {
            h -= thickness;
        }
    }
    strips
}

/// Lays out `sizes` as rectangles filling `width` by `height`, each with an area in proportion to
/// its size and as close to a square as possible (the "squarified" tree map). Items of size 0 get
/// no tile. The tiles come back in order of size, largest first.
pub fn treemap(sizes: &[u64], width: f32, height: f32) -> Vec<Tile> {
    let mut tiles = Vec::new();
    let (mut x, mut y) = (0.0f64, 0.0f64);
    for (column, thickness, row) in squarify(sizes, width, height) {
        let mut offset = 0.0;
        for (index, area) in &row {
            let length = if thickness > 0.0 {
                area / thickness
            } else {
                0.0
            };
            tiles.push(if column {
                // A column on the left, filled top to bottom.
                Tile {
                    index: *index,
                    x: x as f32,
                    y: (y + offset) as f32,
                    w: thickness as f32,
                    h: length as f32,
                }
            } else {
                // A row along the top, filled left to right.
                Tile {
                    index: *index,
                    x: (x + offset) as f32,
                    y: y as f32,
                    w: length as f32,
                    h: thickness as f32,
                }
            });
            offset += length;
        }
        if column {
            x += thickness;
        } else {
            y += thickness;
        }
    }
    tiles
}

/// The squarified rows: for each, whether it is a column on the left, its thickness, and its
/// items with their areas.
type Row = (bool, f64, Vec<(usize, f64)>);

fn squarify(sizes: &[u64], width: f32, height: f32) -> Vec<Row> {
    let mut items: Vec<(usize, f64)> = sizes
        .iter()
        .enumerate()
        .filter(|(_, s)| **s > 0)
        .map(|(i, s)| (i, *s as f64))
        .collect();
    items.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let total: f64 = items.iter().map(|(_, s)| s).sum();
    if items.is_empty() || width <= 0.0 || height <= 0.0 || total <= 0.0 {
        return Vec::new();
    }
    let scale = f64::from(width) * f64::from(height) / total;
    let areas: Vec<(usize, f64)> = items.iter().map(|(i, s)| (*i, s * scale)).collect();

    let mut rows = Vec::new();
    let (mut w, mut h) = (f64::from(width), f64::from(height));
    let mut start = 0;
    while start < areas.len() {
        // Lay a row along the shorter side, adding items while the worst tile gets squarer.
        let side = w.min(h);
        let mut end = start + 1;
        let mut row_area = areas[start].1;
        let mut worst = worst_ratio(&areas[start..end], row_area, side);
        while end < areas.len() {
            let next_area = row_area + areas[end].1;
            let next = worst_ratio(&areas[start..=end], next_area, side);
            if next > worst {
                break;
            }
            row_area = next_area;
            worst = next;
            end += 1;
        }
        // The row takes a strip of thickness row_area / side.
        let thickness = if side > 0.0 { row_area / side } else { 0.0 };
        let column = w >= h;
        rows.push((column, thickness, areas[start..end].to_vec()));
        if column {
            w -= thickness;
        } else {
            h -= thickness;
        }
        start = end;
    }
    rows
}

/// The worst (largest) aspect ratio among the tiles of a row of total `row_area` on a side of
/// length `side`.
fn worst_ratio(row: &[(usize, f64)], row_area: f64, side: f64) -> f64 {
    if row_area <= 0.0 || side <= 0.0 {
        return f64::MAX;
    }
    let (mut smallest, mut largest) = (f64::MAX, 0.0f64);
    for (_, area) in row {
        smallest = smallest.min(*area);
        largest = largest.max(*area);
    }
    let square = side * side;
    ((square * largest) / (row_area * row_area)).max((row_area * row_area) / (square * smallest))
}

/// Measures `root`. `progress` hears the number of bytes counted so far, now and then.
pub fn analyze(
    root: &Path,
    cancel: &AtomicBool,
    progress: Option<&(dyn Fn(u64) + Sync)>,
) -> SpaceReport {
    let mut report = SpaceReport {
        root: root.to_path_buf(),
        ..SpaceReport::default()
    };
    let Ok(read) = fs::read_dir(root) else {
        report.unreadable = 1;
        return report;
    };
    let bytes_seen = AtomicU64::new(0);
    let mut root_unreadable = 0;
    let children: Vec<(PathBuf, fs::Metadata)> = listed(read, &mut root_unreadable)
        .filter(|(_, meta)| !is_link(meta))
        .map(|(item, meta)| (item.path(), meta))
        .collect();

    let measured: Vec<(Entry, Tally, Option<Vec<Folder>>)> = children
        .par_iter()
        .map(|(path, meta)| {
            let name = name_of(path);
            let (tally, below) = if meta.is_dir() {
                let (tally, below) = walk(path, cancel, &bytes_seen);
                (tally, Some(below))
            } else {
                let mut tally = Tally::default();
                if !is_cloud_placeholder(meta) {
                    bytes_seen.fetch_add(meta.len(), Ordering::Relaxed);
                    tally.add_file(path.clone(), meta.len(), meta.modified().ok());
                }
                (tally, None)
            };
            if let Some(progress) = progress {
                progress(bytes_seen.load(Ordering::Relaxed));
            }
            let entry = Entry {
                name,
                path: path.clone(),
                size: tally.size,
                files: tally.files,
                is_dir: meta.is_dir(),
            };
            (entry, tally, below)
        })
        .collect();

    let mut all = Tally::default();
    let mut tree = Tree {
        folders: vec![Folder {
            name: native_name(root),
            ..Folder::default()
        }],
    };
    for (entry, tally, below) in measured {
        match below {
            Some(below) => tree.graft(below),
            None => {
                if let Some(top) = tree.folders.first_mut() {
                    keep_biggest(&mut top.biggest_files, native_name(&entry.path), entry.size);
                }
            }
        }
        report.entries.push(entry);
        all.merge(tally);
    }
    if let Some(top) = tree.folders.first_mut() {
        top.size = all.size;
        top.files = all.files;
    }
    report.tree = std::sync::Arc::new(tree.prune(keep_from(all.size)));
    report.entries.sort_by_key(|e| Reverse(e.size));
    report.total = all.size;
    report.files = all.files;
    report.unreadable = all.unreadable.saturating_add(root_unreadable);
    report.cancelled = cancel.load(Ordering::Relaxed);
    report.stale_files = all.stale.0;
    report.stale_bytes = all.stale.1;
    report.kinds = Kind::ALL
        .iter()
        .zip(all.kinds)
        .filter(|(_, (files, _))| *files > 0)
        .map(|(kind, (files, bytes))| KindTotal {
            kind: *kind,
            files,
            bytes,
        })
        .collect();
    report.kinds.sort_by_key(|k| Reverse(k.bytes));
    let mut largest: Vec<BigFile> = all
        .largest
        .into_iter()
        .map(|Reverse((size, path, modified))| BigFile {
            path,
            size,
            modified,
        })
        .collect();
    largest.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    report.largest = largest;
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn run(dir: &TempDir) -> SpaceReport {
        analyze(dir.path(), &AtomicBool::new(false), None)
    }

    #[test]
    fn folders_include_everything_below_and_are_sorted_largest_first() {
        let dir = TempDir::new();
        dir.write("small/a.bin", 10);
        dir.write("big/x.bin", 500);
        dir.write("big/deep/er/y.bin", 300);
        dir.write("top.bin", 100);
        let report = run(&dir);
        let names: Vec<&str> = report.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["big", "top.bin", "small"]);
        assert_eq!(report.entries[0].size, 800);
        assert_eq!(report.entries[0].files, 2);
        assert!(report.entries[0].is_dir && !report.entries[1].is_dir);
        assert_eq!(report.total, 910);
        assert_eq!(report.files, 4);
    }

    #[test]
    fn the_largest_files_are_listed_from_anywhere_below() {
        let dir = TempDir::new();
        dir.write("a/one.bin", 50);
        dir.write("b/c/two.bin", 400);
        dir.write("three.bin", 200);
        let report = run(&dir);
        let sizes: Vec<u64> = report.largest.iter().map(|f| f.size).collect();
        assert_eq!(sizes, [400, 200, 50]);
        assert!(report.largest[0].path.ends_with("two.bin"));
    }

    #[test]
    fn only_the_largest_files_are_kept() {
        let dir = TempDir::new();
        for i in 0..(LARGEST_FILES + 20) {
            dir.write(&format!("d/f{i}.bin"), i + 1);
        }
        let report = run(&dir);
        assert_eq!(report.largest.len(), LARGEST_FILES);
        assert_eq!(report.largest[0].size as usize, LARGEST_FILES + 20);
        assert_eq!(
            report.files as usize,
            LARGEST_FILES + 20,
            "all files are still counted"
        );
    }

    #[test]
    fn an_empty_or_missing_folder_gives_an_empty_report() {
        let dir = TempDir::new();
        let report = run(&dir);
        assert!(report.entries.is_empty() && report.total == 0);
        let missing = analyze(&dir.path().join("nope"), &AtomicBool::new(false), None);
        assert_eq!(missing.unreadable, 1);
    }

    #[test]
    fn an_entry_that_cannot_be_listed_or_read_is_counted_as_unreadable() {
        struct Fake(bool);
        impl ListedEntry for Fake {
            fn details(&self) -> io::Result<fs::Metadata> {
                if self.0 {
                    fs::metadata(".")
                } else {
                    Err(io::ErrorKind::PermissionDenied.into())
                }
            }
        }
        let items = vec![
            Ok(Fake(true)),
            Err(io::Error::from(io::ErrorKind::Other)),
            Ok(Fake(false)),
            Ok(Fake(true)),
        ];
        let mut unreadable = 0;
        let kept = listed(items.into_iter(), &mut unreadable).count();
        assert_eq!(kept, 2);
        assert_eq!(unreadable, 2);
    }

    #[cfg(windows)]
    #[test]
    fn links_are_not_followed_or_counted() {
        let dir = TempDir::new();
        let target = TempDir::new();
        target.write("huge.bin", 5000);
        dir.write("real/a.bin", 10);
        make_junction(&dir.path().join("link"), target.path());
        // One deeper too, where the walk meets it rather than the first look at the folder.
        make_junction(&dir.path().join("real").join("deeper"), target.path());
        let report = run(&dir);
        assert_eq!(report.total, 10, "the junction's target is not counted");
        assert!(report.entries.iter().all(|e| e.name != "link"));
    }

    #[test]
    fn cancelling_stops_the_walk_and_says_so() {
        let dir = TempDir::new();
        dir.write("a/x.bin", 10);
        let cancel = AtomicBool::new(true);
        let report = analyze(dir.path(), &cancel, None);
        assert!(report.cancelled);
        assert_eq!(report.total, 0);
    }

    #[test]
    fn progress_reports_growing_byte_counts() {
        let dir = TempDir::new();
        dir.write("a/x.bin", 10);
        dir.write("b/y.bin", 20);
        let last = AtomicU64::new(0);
        let progress = |bytes: u64| {
            last.fetch_max(bytes, Ordering::Relaxed);
        };
        analyze(dir.path(), &AtomicBool::new(false), Some(&progress));
        assert_eq!(last.load(Ordering::Relaxed), 30);
    }

    #[test]
    fn space_is_broken_down_by_kind_of_file_and_old_files_are_counted() {
        let dir = TempDir::new();
        dir.write("pics/a.JPG", 300);
        dir.write("pics/b.png", 100);
        dir.write("films/c.mkv", 900);
        dir.write("misc/readme", 5);
        let old = dir.write("old/d.zip", 70);
        let file = std::fs::File::options()
            .write(true)
            .open(&old)
            .expect("open");
        file.set_modified(SystemTime::now() - Duration::from_secs(400 * 86_400))
            .expect("set time");
        drop(file);
        let report = run(&dir);
        let by: Vec<(Kind, u64, u64)> = report
            .kinds
            .iter()
            .map(|k| (k.kind, k.files, k.bytes))
            .collect();
        assert_eq!(
            by,
            [
                (Kind::Video, 1, 900),
                (Kind::Pictures, 2, 400),
                (Kind::Archives, 1, 70),
                (Kind::Other, 1, 5)
            ]
        );
        assert_eq!((report.stale_files, report.stale_bytes), (1, 70));
        assert_eq!(Kind::of(Path::new("x.TAR")), Kind::Archives);
        assert_eq!(Kind::of(Path::new("noext")), Kind::Other);
    }

    #[test]
    fn a_tree_map_fills_the_space_with_areas_in_proportion_and_no_overlap() {
        let sizes = [600u64, 300, 150, 100, 50, 0, 25];
        let (w, h) = (400.0f32, 250.0f32);
        let tiles = treemap(&sizes, w, h);
        assert_eq!(tiles.len(), 6, "the empty item has no tile");
        assert!(tiles.iter().all(|t| t.index != 5));
        // Largest first.
        assert_eq!(tiles[0].index, 0);
        let total: u64 = sizes.iter().sum();
        let mut covered = 0.0f32;
        for t in &tiles {
            assert!(t.x >= -0.01 && t.y >= -0.01, "{t:?}");
            assert!(t.x + t.w <= w + 0.05 && t.y + t.h <= h + 0.05, "{t:?}");
            let expect = sizes[t.index] as f32 / total as f32 * w * h;
            assert!(
                (t.w * t.h - expect).abs() < expect * 0.01 + 0.5,
                "{t:?} wants {expect}"
            );
            covered += t.w * t.h;
        }
        assert!((covered - w * h).abs() < 1.0, "{covered}");
        for (i, a) in tiles.iter().enumerate() {
            for b in &tiles[i + 1..] {
                let overlap_w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                let overlap_h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                assert!(
                    overlap_w <= 0.05 || overlap_h <= 0.05,
                    "{a:?} overlaps {b:?}"
                );
            }
        }
        // The big tile is reasonably square, which is the point of squarifying.
        let worst = tiles
            .iter()
            .map(|t| (t.w / t.h).max(t.h / t.w))
            .fold(0.0f32, f32::max);
        assert!(worst < 6.0, "{worst}");
    }

    #[test]
    fn the_strips_give_each_item_its_share_of_the_whole() {
        let sizes = [600u64, 300, 150, 100, 50, 0, 25];
        let total: u64 = sizes.iter().sum();
        let strips = treemap_strips(&sizes, 400.0, 250.0);
        // Following the shares down the strips gives each item its part of the whole area.
        let mut left = 1.0f64;
        let mut seen = 0;
        for (n, strip) in strips.iter().enumerate() {
            let share = if n + 1 == strips.len() {
                1.0
            } else {
                strip.share
            };
            for (index, part) in &strip.items {
                let want = sizes[*index] as f64 / total as f64;
                assert!((left * share * part - want).abs() < 1e-6, "{index}");
                seen += 1;
            }
            left *= 1.0 - share;
        }
        assert_eq!(seen, 6, "the empty item is left out");
        assert!(strips[0].column, "a wide area starts with a column");
        assert!(strips.last().is_some_and(|s| (s.share - 1.0).abs() < 1e-6));
        assert!(treemap_strips(&[0], 10.0, 10.0).is_empty());
    }

    #[test]
    fn a_tree_map_of_nothing_or_of_no_room_has_no_tiles() {
        assert!(treemap(&[], 100.0, 100.0).is_empty());
        assert!(treemap(&[0, 0], 100.0, 100.0).is_empty());
        assert!(treemap(&[5, 5], 0.0, 100.0).is_empty());
        let one = treemap(&[7], 100.0, 50.0);
        assert_eq!(one.len(), 1);
        assert!((one[0].w - 100.0).abs() < 0.01 && (one[0].h - 50.0).abs() < 0.01);
    }

    #[test]
    fn the_largest_files_carry_their_age() {
        let dir = TempDir::new();
        dir.write("fresh.bin", 40);
        let report = run(&dir);
        let file = &report.largest[0];
        assert!(file.modified > 1_600_000_000, "{}", file.modified);
        assert!(!file.is_stale(SystemTime::now()));
        assert!(file.is_stale(SystemTime::now() + Duration::from_secs(400 * 86_400)));
        let unknown = BigFile {
            path: file.path.clone(),
            size: 1,
            modified: 0,
        };
        assert!(!unknown.is_stale(SystemTime::now() + Duration::from_secs(4000 * 86_400)));
    }

    #[test]
    fn the_tree_holds_each_folder_with_what_is_in_it() {
        let dir = TempDir::new();
        dir.write("small/a.bin", 10);
        dir.write("big/x.bin", 500);
        dir.write("big/deep/er/y.bin", 300);
        dir.write("top.bin", 100);
        let report = run(&dir);
        let root = dir.path();
        let tree = &report.tree;
        assert_eq!(tree.folders[0].size, 910);
        let big = tree.find(root, &root.join("big")).expect("big");
        assert_eq!(tree.path(root, big), root.join("big"));
        let held: Vec<(String, u64, bool)> = tree
            .entries(root, big)
            .into_iter()
            .map(|e| (e.name, e.size, e.is_dir))
            .collect();
        assert_eq!(
            held,
            [("x.bin".into(), 500, false), ("deep".into(), 300, true)]
        );
        let er_path = root.join("big").join("deep").join("er");
        let er = tree.find(root, &er_path).expect("er");
        assert_eq!(tree.folders[er].files, 1);
        assert_eq!(tree.entries(root, er)[0].path, er_path.join("y.bin"));
        assert_eq!(tree.find(root, &root.join("nowhere")), None);
        assert_eq!(tree.find(root, root), Some(0));
        // A folder always comes after the one it is in.
        assert!(
            tree.folders
                .iter()
                .enumerate()
                .all(|(i, f)| f.parent.is_none_or(|p| p < i))
        );
    }

    #[test]
    fn a_folder_too_small_to_matter_keeps_no_list_but_still_has_its_box() {
        let dir = TempDir::new();
        dir.write("big/x.bin", 50_000);
        dir.write("tiny/inner/a.bin", 1);
        let report = run(&dir);
        let root = dir.path();
        assert_eq!(report.tree.find(root, &root.join("tiny")), None);
        let top: Vec<String> = report
            .tree
            .entries(root, 0)
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(top, ["big", "tiny"]);
        assert!(
            report.tree.folders.iter().all(|f| f.name != "inner"),
            "what is below it is let go"
        );
    }

    #[test]
    fn a_folder_below_its_share_keeps_no_list_however_the_share_rounds() {
        assert_eq!(keep_from(9_999), 2, "1 byte is below 1/5000 of 9,999");
        assert_eq!(keep_from(5_000), 1, "1 byte is 1/5000 of 5,000");
        assert_eq!(keep_from(0), 0);
        let folder = |parent, name: &str, size| Folder {
            parent,
            name: name.into(),
            size,
            ..Folder::default()
        };
        let mut tree = Tree {
            folders: vec![folder(None, "root", 9_999), folder(Some(0), "one", 1)],
        };
        tree.folders[0].folders.push(1);
        let pruned = tree.clone().prune(keep_from(9_999));
        assert!(!pruned.folders[1].listed);
        tree.folders[0].size = 5_000;
        let pruned = tree.prune(keep_from(5_000));
        assert!(pruned.folders[1].listed);
    }

    #[test]
    fn a_name_that_matches_exactly_wins_over_one_in_another_case() {
        let named = |parent, name: &str| Folder {
            parent,
            name: name.into(),
            listed: true,
            ..Folder::default()
        };
        let mut tree = Tree {
            folders: vec![
                named(None, "root"),
                named(Some(0), "Build"),
                named(Some(0), "build"),
            ],
        };
        tree.folders[0].folders = vec![1, 2];
        let root = Path::new(r"C:\root");
        assert_eq!(tree.find(root, &root.join("build")), Some(2));
        assert_eq!(tree.find(root, &root.join("Build")), Some(1));
        assert_eq!(
            tree.find(root, &root.join("BUILD")),
            Some(1),
            "else any case"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_name_with_no_unicode_spelling_still_leads_to_its_folder() {
        use std::os::windows::ffi::OsStringExt;
        // An unpaired surrogate: allowed in a Windows name, lost by a lossy conversion.
        let odd = OsString::from_wide(&[0x61, 0xD800, 0x62]);
        let dir = TempDir::new();
        let inside = dir.path().join(&odd);
        fs::create_dir_all(&inside).expect("folder");
        fs::write(inside.join("x.bin"), [0u8; 10]).expect("file");
        let report = run(&dir);
        let at = report.tree.find(dir.path(), &inside).expect("found");
        assert_eq!(report.tree.path(dir.path(), at), inside);
        let entry = &report.tree.entries(dir.path(), 0)[0];
        assert_eq!(entry.path, inside);
    }

    #[test]
    fn each_folder_keeps_only_its_biggest_files() {
        let dir = TempDir::new();
        for size in 1..=20 {
            dir.write(&format!("many/{size}.bin"), size);
        }
        let report = run(&dir);
        let many = report
            .tree
            .find(dir.path(), &dir.path().join("many"))
            .expect("many");
        let mut sizes: Vec<u64> = report.tree.folders[many]
            .biggest_files
            .iter()
            .map(|(_, s)| *s)
            .collect();
        sizes.sort_unstable();
        assert_eq!(sizes, (5..=20).collect::<Vec<u64>>());
        assert_eq!(report.tree.folders[many].files, 20);
    }
}
