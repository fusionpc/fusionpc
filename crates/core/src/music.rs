//! Music duplicates: the same song stored twice, found by what the files say about themselves
//! (artist and title in the tags) and how long they play, not by their bytes.
//!
//! Two files are the same song when their artist and title match (ignoring case, spaces and
//! punctuation) and their lengths are within a few seconds, which keeps a live or radio version
//! apart from the studio one. The one with the higher bitrate, then the bigger file, is listed
//! first as the copy to keep. This only suggests: nothing is removed until a person agrees, and a
//! removal goes to the Recycle Bin after checking the file is as it was when found.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::SystemTime;

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::Accessor;
use rayon::prelude::*;
use serde::Serialize;

use crate::duplicates::RemoveStatus;
use crate::paths::{components_for_compare, is_cloud_placeholder, is_link};

const EXTENSIONS: [&str; 12] = [
    "mp3", "flac", "m4a", "m4b", "ogg", "oga", "opus", "wav", "aif", "aiff", "ape", "wv",
];

/// Most songs compared in one search.
const MOST_SONGS: usize = 100_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Song {
    pub path: PathBuf,
    pub size: u64,
    pub artist: String,
    pub title: String,
    pub album: String,
    pub seconds: u32,
    /// Average bitrate in kilobits per second, 0 if the file did not say.
    pub kbps: u32,
    /// Seconds since 1970 when it was last changed (checked again before removal).
    pub modified: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SongGroup {
    /// Best copy first.
    pub songs: Vec<Song>,
}

impl SongGroup {
    pub fn wasted(&self) -> u64 {
        let total: u64 = self.songs.iter().map(|s| s.size).sum();
        total - self.songs.first().map_or(0, |s| s.size)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MusicReport {
    pub groups: Vec<SongGroup>,
    pub songs_checked: u64,
    /// Music files with no artist and title in their tags, which cannot be compared this way.
    pub untagged: u64,
    pub unreadable: u64,
    pub cancelled: bool,
    pub truncated: bool,
}

impl MusicReport {
    pub fn wasted(&self) -> u64 {
        self.groups.iter().map(SongGroup::wasted).sum()
    }
}

pub struct Options<'a> {
    /// Two versions whose lengths differ by more than this many seconds are different songs.
    pub seconds_apart: u32,
    pub off_limits: &'a [PathBuf],
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn is_inside(path: &Path, off_limits: &[Vec<String>]) -> bool {
    let parts = components_for_compare(&path.to_string_lossy());
    off_limits
        .iter()
        .any(|o| !o.is_empty() && parts.starts_with(o))
}

/// Lower case letters and digits only, so "Don't Stop" and "dont stop" match.
fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// What a music file says about itself, or `None` if it cannot be read as music.
pub fn read_song(path: &Path, size: u64, modified: u64) -> Result<Option<Song>, io::Error> {
    let bad =
        |e: lofty::error::LoftyError| io::Error::new(io::ErrorKind::InvalidData, e.to_string());
    let tagged = Probe::open(path)
        .map_err(bad)?
        .options(ParseOptions::new())
        .read()
        .map_err(bad)?;
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return Ok(None);
    };
    let artist = tag
        .artist()
        .map(|a| a.trim().to_string())
        .unwrap_or_default();
    let title = tag
        .title()
        .map(|a| a.trim().to_string())
        .unwrap_or_default();
    if normalize(&artist).is_empty() || normalize(&title).is_empty() {
        return Ok(None);
    }
    let properties = tagged.properties();
    Ok(Some(Song {
        path: path.to_path_buf(),
        size,
        artist,
        title,
        album: tag
            .album()
            .map(|a| a.trim().to_string())
            .unwrap_or_default(),
        seconds: u32::try_from(properties.duration().as_secs()).unwrap_or(u32::MAX),
        kbps: properties.audio_bitrate().unwrap_or(0),
        modified,
    }))
}

/// Groups songs that are the same: the same artist and title, with lengths that follow on from
/// one another within `apart` seconds. Only groups of two or more are returned, best copy first.
pub fn group(songs: Vec<Song>, apart: u32) -> Vec<SongGroup> {
    let mut by_name: BTreeMap<(String, String), Vec<Song>> = BTreeMap::new();
    for song in songs {
        by_name
            .entry((normalize(&song.artist), normalize(&song.title)))
            .or_default()
            .push(song);
    }
    let mut groups = Vec::new();
    for (_, mut same_name) in by_name {
        same_name.sort_by_key(|s| s.seconds);
        let mut chain: Vec<Song> = Vec::new();
        let flush = |chain: &mut Vec<Song>, groups: &mut Vec<SongGroup>| {
            if chain.len() > 1 {
                let mut songs = std::mem::take(chain);
                songs.sort_by(|a, b| {
                    b.kbps
                        .cmp(&a.kbps)
                        .then(b.size.cmp(&a.size))
                        .then_with(|| a.path.cmp(&b.path))
                });
                groups.push(SongGroup { songs });
            } else {
                chain.clear();
            }
        };
        for song in same_name {
            let continues = chain
                .last()
                .is_some_and(|last| song.seconds.saturating_sub(last.seconds) <= apart);
            if !continues {
                flush(&mut chain, &mut groups);
            }
            chain.push(song);
        }
        flush(&mut chain, &mut groups);
    }
    groups.sort_by(|a, b| {
        b.wasted()
            .cmp(&a.wasted())
            .then_with(|| a.songs[0].path.cmp(&b.songs[0].path))
    });
    groups
}

/// Searches `roots` for songs stored more than once.
pub fn find(
    roots: &[PathBuf],
    opts: &Options<'_>,
    cancel: &AtomicBool,
    progress: Option<&(dyn Fn(usize, usize) + Sync)>,
) -> MusicReport {
    let mut report = MusicReport::default();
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
            } else if meta.is_file()
                && !is_cloud_placeholder(&meta)
                && path.extension().is_some_and(|e| {
                    EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str())
                })
            {
                files.push((path, meta.len(), meta.modified().map(seconds).unwrap_or(0)));
            }
        }
    }
    report.songs_checked = files.len() as u64;
    if files.len() > MOST_SONGS {
        files.truncate(MOST_SONGS);
        report.truncated = true;
    }
    let done = AtomicUsize::new(0);
    let untagged = AtomicU64::new(0);
    let unreadable = AtomicU64::new(0);
    let total = files.len();
    let songs: Vec<Option<Song>> = files
        .par_iter()
        .map(|(path, size, modified)| {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let result = match read_song(path, *size, *modified) {
                Ok(Some(song)) => Some(song),
                Ok(None) => {
                    untagged.fetch_add(1, Ordering::Relaxed);
                    None
                }
                Err(_) => {
                    unreadable.fetch_add(1, Ordering::Relaxed);
                    None
                }
            };
            let now = done.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(progress) = progress {
                progress(now, total);
            }
            result
        })
        .collect();
    report.untagged = untagged.load(Ordering::Relaxed);
    report.unreadable += unreadable.load(Ordering::Relaxed);
    report.cancelled = cancel.load(Ordering::Relaxed);
    report.groups = group(songs.into_iter().flatten().collect(), opts.seconds_apart);
    report
}

/// The groups as a CSV file: one row per song, the first of each group being the one kept.
pub fn csv(groups: &[SongGroup]) -> String {
    use crate::duplicates::csv_line;
    let mut out = csv_line(
        &[
            "group",
            "action",
            "artist",
            "title",
            "seconds",
            "kbps",
            "size_bytes",
            "path",
        ]
        .map(String::from),
    );
    for (index, group) in groups.iter().enumerate() {
        for (n, song) in group.songs.iter().enumerate() {
            out.push_str(&csv_line(&[
                (index + 1).to_string(),
                if n == 0 { "keep" } else { "extra" }.to_string(),
                song.artist.clone(),
                song.title.clone(),
                song.seconds.to_string(),
                song.kbps.to_string(),
                song.size.to_string(),
                song.path.to_string_lossy().into_owned(),
            ]));
        }
    }
    out
}

/// Sends `extras` to the Recycle Bin, keeping `keep`. Each file must still be the plain file that
/// was found (same size and time), and the one to keep must still be there.
pub fn remove(
    keep: &Song,
    extras: &[Song],
    recycle: &dyn Fn(&Path) -> io::Result<()>,
) -> Vec<(PathBuf, RemoveStatus)> {
    let same = |song: &Song| -> Result<(), String> {
        let meta =
            fs::symlink_metadata(&song.path).map_err(|_| "the file is already gone".to_string())?;
        if !meta.is_file() || is_link(&meta) || is_cloud_placeholder(&meta) {
            return Err("not a plain local file".to_string());
        }
        let modified = meta.modified().map(seconds).unwrap_or(0);
        if meta.len() != song.size || modified != song.modified {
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
                    return RemoveStatus::Refused(format!("the song to keep: {why}"));
                }
                if components_for_compare(&extra.path.to_string_lossy()) == keep_key {
                    return RemoveStatus::Refused("that is the song being kept".to_string());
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
    use std::cell::RefCell;

    /// A text frame of an ID3v2.3 tag.
    fn frame(id: &str, text: &str) -> Vec<u8> {
        let mut data = vec![0u8]; // Latin-1
        data.extend_from_slice(text.as_bytes());
        let mut out = id.as_bytes().to_vec();
        out.extend_from_slice(&u32::try_from(data.len()).expect("small").to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend(data);
        out
    }

    /// A tiny MP3: an ID3v2.3 tag with artist, title and album, then constant-bitrate audio
    /// (128 kbps is 16,000 bytes a second) that plays for about `seconds`.
    fn mp3(artist: &str, title: &str, album: &str, play_seconds: usize) -> Vec<u8> {
        let mut frames = Vec::new();
        if !artist.is_empty() {
            frames.extend(frame("TPE1", artist));
        }
        if !title.is_empty() {
            frames.extend(frame("TIT2", title));
        }
        if !album.is_empty() {
            frames.extend(frame("TALB", album));
        }
        let size = frames.len();
        let mut out = b"ID3".to_vec();
        out.extend_from_slice(&[3, 0, 0]);
        out.extend_from_slice(&[
            ((size >> 21) & 0x7F) as u8,
            ((size >> 14) & 0x7F) as u8,
            ((size >> 7) & 0x7F) as u8,
            (size & 0x7F) as u8,
        ]);
        out.extend(frames);
        // 128 kbps, 44.1 kHz, MPEG-1 Layer III, no padding: 417 bytes a frame, 38.28 frames a second.
        let count = (play_seconds * 3828).div_ceil(100);
        for _ in 0..count {
            out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
            out.extend(std::iter::repeat_n(0u8, 413));
        }
        out
    }

    fn put(dir: &TempDir, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, bytes).expect("write");
        path
    }

    fn search(dir: &TempDir, apart: u32) -> MusicReport {
        find(
            &[dir.path().to_path_buf()],
            &Options {
                seconds_apart: apart,
                off_limits: &[],
            },
            &AtomicBool::new(false),
            None,
        )
    }

    #[test]
    fn a_song_stored_twice_is_found_by_its_tags_and_length_and_a_live_version_is_not_confused_with_it()
     {
        let dir = TempDir::new();
        put(
            &dir,
            "album/01 Song.mp3",
            &mp3("The Band", "Don't Stop", "Greatest Hits", 20),
        );
        put(
            &dir,
            "downloads/dont stop.mp3",
            &mp3("the band", "Dont Stop!", "", 20),
        );
        put(
            &dir,
            "live/Don't Stop (live).mp3",
            &mp3("The Band", "Don't Stop", "Live", 45),
        );
        put(
            &dir,
            "other/Another.mp3",
            &mp3("The Band", "Another Song", "", 20),
        );
        put(&dir, "notes.txt", b"not music");
        let report = search(&dir, 3);
        assert_eq!(report.songs_checked, 4);
        assert_eq!(report.groups.len(), 1, "{:?}", report.groups);
        let names: Vec<String> = report.groups[0]
            .songs
            .iter()
            .map(|s| {
                s.path
                    .file_name()
                    .expect("name")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(
            !names
                .iter()
                .any(|n| n.contains("live") || n.contains("Another")),
            "{names:?}"
        );
        assert!(report.wasted() > 0);
        // A looser limit joins the live version in.
        assert_eq!(search(&dir, 60).groups[0].songs.len(), 3);
    }

    #[test]
    fn the_better_copy_is_listed_first_and_untagged_or_broken_files_are_counted_not_fatal() {
        let dir = TempDir::new();
        // The same song with a tag only on one: they cannot be matched, and the untagged is noted.
        put(&dir, "a.mp3", &mp3("Artist", "Title", "", 15));
        put(&dir, "b.mp3", &mp3("", "", "", 15));
        put(&dir, "broken.mp3", b"this is not an mp3 at all");
        let report = search(&dir, 3);
        assert!(report.groups.is_empty());
        assert_eq!(report.untagged + report.unreadable, 2, "{report:?}");

        // Among copies the longer-playing (bigger) file with the same bitrate is first.
        let better = Song {
            path: "a".into(),
            size: 900,
            artist: "A".into(),
            title: "T".into(),
            album: String::new(),
            seconds: 100,
            kbps: 320,
            modified: 0,
        };
        let worse = Song {
            path: "b".into(),
            size: 2_000,
            kbps: 128,
            ..better.clone()
        };
        let groups = group(vec![worse.clone(), better.clone()], 2);
        assert_eq!(groups[0].songs[0].kbps, 320, "bitrate first");
        assert_eq!(groups[0].wasted(), 2_000);
        let same_rate = Song {
            path: "c".into(),
            size: 1_000,
            ..better.clone()
        };
        assert_eq!(
            group(vec![better.clone(), same_rate], 2)[0].songs[0].path,
            PathBuf::from("c"),
            "then size"
        );
        assert!(
            group(vec![better], 2).is_empty(),
            "one song is not a duplicate"
        );
    }

    #[test]
    fn lengths_chain_together_so_a_short_gap_between_neighbours_is_enough() {
        let base = Song {
            path: "x".into(),
            size: 1,
            artist: "A".into(),
            title: "T".into(),
            album: String::new(),
            seconds: 100,
            kbps: 0,
            modified: 0,
        };
        let at = |n: &str, seconds| Song {
            path: n.into(),
            seconds,
            ..base.clone()
        };
        let groups = group(
            vec![at("a", 100), at("b", 102), at("c", 104), at("d", 200)],
            2,
        );
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].songs.len(), 3);
    }

    #[test]
    fn removal_checks_the_file_again_and_never_removes_the_one_kept() {
        let dir = TempDir::new();
        let a = put(&dir, "a.mp3", &mp3("A", "T", "", 10));
        let b = put(&dir, "b.mp3", &mp3("A", "T", "", 10));
        let c = put(&dir, "c.mp3", &mp3("A", "T", "", 10));
        let report = search(&dir, 3);
        let group = &report.groups[0].songs;
        let find_song = |p: &Path| {
            group
                .iter()
                .find(|s| s.path == p)
                .expect("in group")
                .clone()
        };
        let (keep, extra_b, extra_c) = (find_song(&a), find_song(&b), find_song(&c));
        fs::write(&c, b"edited").expect("edit");
        let recycled = RefCell::new(Vec::new());
        let results = remove(&keep, &[extra_b, extra_c, keep.clone()], &|p| {
            recycled.borrow_mut().push(p.to_path_buf());
            Ok(())
        });
        assert_eq!(results[0].1, RemoveStatus::Removed);
        assert!(matches!(&results[1].1, RemoveStatus::Refused(why) if why.contains("changed")));
        assert!(matches!(&results[2].1, RemoveStatus::Refused(why) if why.contains("being kept")));
        assert_eq!(*recycled.borrow(), vec![b]);
    }
}
