//! Wiping a drive's free space, the way `cipher /w` does it but in this process: a scratch file
//! fills the free space three times (zeros, ones, random bytes), each written through to the disk,
//! and is then deleted. What deleted files left behind in free space is overwritten, so it cannot
//! be recovered. Files that still exist are not touched.

// The only things removed here are the scratch file and folder this module creates for the
// wipe, never a file of the person's.
#![allow(clippy::disallowed_methods)]

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const CHUNK: usize = 1024 * 1024;
const SMALL: usize = 4096;

/// What a stopped wipe's error says, for the page to tell it from a failure.
pub const STOPPED: &str = "Stopped before the end";

/// Set by [`request_stop`]. A wipe runs as a step in this process, so a flag is all it takes.
static STOP: AtomicBool = AtomicBool::new(false);

/// Stops the wipe running in this process, at its next piece of writing. Its scratch file is
/// removed, which gives the space back.
pub fn request_stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// What one pass writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pattern {
    Zeros,
    Ones,
    Random,
}

/// A small, fast generator for the random pass (the bytes only have to be unpredictable enough
/// that nothing of the old data shows through, not secret).
struct XorShift(u64);

impl XorShift {
    fn fill(&mut self, buffer: &mut [u8]) {
        for chunk in buffer.chunks_mut(8) {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            let bytes = self.0.to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
    }
}

fn is_full(error: &io::Error) -> bool {
    // ERROR_DISK_FULL (112) and ERROR_HANDLE_DISK_FULL (39).
    error.kind() == io::ErrorKind::StorageFull || matches!(error.raw_os_error(), Some(112 | 39))
}

#[cfg(windows)]
fn open_write_through(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_WRITE_THROUGH)
        .open(path)
}

#[cfg(not(windows))]
fn open_write_through(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// Writes `pattern` into a new file at `path` until the drive is full (or `limit` bytes, for
/// tests), first in large pieces, then in small ones for the last room. Returns the bytes written.
fn fill(
    path: &Path,
    pattern: Pattern,
    limit: Option<u64>,
    seed: u64,
    stop: &AtomicBool,
) -> io::Result<u64> {
    let mut file = open_write_through(path)?;
    let mut random = XorShift(seed | 1);
    let mut buffer = vec![0_u8; CHUNK];
    let mut written = 0_u64;
    for size in [CHUNK, SMALL] {
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, STOPPED));
            }
            if limit.is_some_and(|l| written >= l) {
                break;
            }
            let piece = &mut buffer[..size];
            match pattern {
                Pattern::Zeros => piece.fill(0),
                Pattern::Ones => piece.fill(0xFF),
                Pattern::Random => random.fill(piece),
            }
            match file.write_all(piece) {
                Ok(()) => written += size as u64,
                Err(e) if is_full(&e) => break,
                Err(e) => return Err(e),
            }
        }
    }
    match file.sync_all() {
        Err(e) if !is_full(&e) => return Err(e),
        _ => {}
    }
    Ok(written)
}

/// The start of the scratch folder's name; each wipe adds a random part.
const SCRATCH: &str = "FusionPC.wipe-";

/// The scratch folder's permissions, not inherited: Windows, administrators and its owner only. At
/// the top of a drive every account may otherwise change what is in a new folder.
const SCRATCH_SDDL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)";

/// Makes a new scratch folder on `root` (like `C:\`) under a name no one could have made
/// beforehand: `create_dir` fails on anything already there (a folder, a file, a junction), and a
/// fresh random name is tried then. Its permissions are set before anything is written in it.
fn new_scratch(root: &str) -> io::Result<PathBuf> {
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(7, |d| d.as_nanos() as u64)
        ^ u64::from(std::process::id()) << 32;
    for _ in 0..16 {
        let mut word = [0_u8; 8];
        XorShift(seed | 1).fill(&mut word);
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let folder = Path::new(root).join(format!("{SCRATCH}{:016x}", u64::from_le_bytes(word)));
        match fs::create_dir(&folder) {
            Ok(()) => {
                fusionpc_win::security::set_folder_permissions(&folder, SCRATCH_SDDL)?;
                return Ok(folder);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("no scratch folder could be made"))
}

/// Whether `path` is a real folder, not a link or junction to another place.
fn plain_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !crate::paths::is_link(&m))
}

/// Wipes the free space of `root` (like `C:\`). Takes as long as writing the drive's free space
/// three times. `limit` caps each pass (tests only; `None` for a real wipe). Returns the bytes the
/// largest pass wrote.
pub fn wipe(root: &str, limit: Option<u64>) -> io::Result<u64> {
    STOP.store(false, Ordering::Relaxed);
    wipe_until(root, limit, &STOP)
}

/// Removes the scratch files a wipe that was ended by force left on `root`, which would
/// otherwise keep the drive full: the `fill.bin` in each real `FusionPC.wipe-…` folder (and the
/// older `FusionPC.wipe`), then the folder. A link or junction by that name is never followed.
pub fn remove_leftover(root: &str) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with(SCRATCH) || name == "FusionPC.wipe") {
            continue;
        }
        let folder = entry.path();
        if plain_folder(&folder) {
            let _ = fs::remove_file(folder.join("fill.bin"));
            let _ = fs::remove_dir(&folder);
        }
    }
}

fn wipe_until(root: &str, limit: Option<u64>, stop: &AtomicBool) -> io::Result<u64> {
    let folder = new_scratch(root)?;
    let file = folder.join("fill.bin");
    let mut most = 0_u64;
    let mut result = Ok(());
    for (pass, pattern) in [Pattern::Zeros, Pattern::Ones, Pattern::Random]
        .into_iter()
        .enumerate()
    {
        let _ = fs::remove_file(&file);
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(7, |d| d.as_nanos() as u64)
            .wrapping_add(pass as u64);
        match fill(&file, pattern, limit, seed, stop) {
            Ok(written) => most = most.max(written),
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    // The space is given back whatever happened.
    let _ = fs::remove_file(&file);
    let _ = fs::remove_dir(&folder);
    result.map(|()| most)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// The scratch folders on `root`, of this module's naming.
    fn scratches(root: &str) -> Vec<PathBuf> {
        fs::read_dir(root)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.file_name()
                            .is_some_and(|n| n.to_string_lossy().starts_with("FusionPC.wipe"))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[cfg(windows)]
    #[test]
    fn a_scratch_name_made_beforehand_as_a_junction_is_never_followed() {
        // Every account may create folders at the top of a drive: one made in advance as a
        // junction would send an administrator's scratch file elsewhere.
        let dir = TempDir::new();
        let precious = dir.write("elsewhere/fill.bin", 1000);
        let drive = dir.path().join("drive");
        fs::create_dir(&drive).expect("drive");
        crate::testutil::make_junction(&drive.join("FusionPC.wipe"), &dir.path().join("elsewhere"));
        let root = drive.to_string_lossy().into_owned();
        wipe(&root, Some(1024 * 1024)).expect("wipes");
        assert_eq!(fs::metadata(&precious).expect("still there").len(), 1000);
        remove_leftover(&root);
        assert_eq!(fs::metadata(&precious).expect("still there").len(), 1000);
    }

    #[test]
    fn three_passes_write_and_leave_nothing_behind() {
        let dir = TempDir::new();
        let root = dir.path().to_string_lossy().into_owned();
        let written = wipe(&root, Some(3 * 1024 * 1024)).expect("wipes");
        assert_eq!(written, 3 * 1024 * 1024);
        assert!(scratches(&root).is_empty(), "the scratch folder is removed");
    }

    #[test]
    fn a_stopped_wipe_says_so_and_gives_the_space_back() {
        let dir = TempDir::new();
        let root = dir.path().to_string_lossy().into_owned();
        let error =
            wipe_until(&root, Some(3 * 1024 * 1024), &AtomicBool::new(true)).expect_err("stopped");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(error.to_string(), STOPPED);
        assert!(scratches(&root).is_empty(), "nothing is left on the drive");
    }

    #[test]
    fn stop_ends_a_wipe_that_is_writing() {
        let dir = TempDir::new();
        let root = dir.path().to_string_lossy().into_owned();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let watched = root.clone();
        let presser = std::thread::spawn(move || {
            for _ in 0..500 {
                if scratches(&watched)
                    .iter()
                    .any(|f| f.join("fill.bin").exists())
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            flag.store(true, Ordering::Relaxed);
        });
        // Far more than the test should ever write: only Stop can end it in time.
        let result = wipe_until(&root, Some(u64::MAX), &stop);
        presser.join().expect("the thread ends");
        assert_eq!(
            result.expect_err("stopped").kind(),
            io::ErrorKind::Interrupted
        );
        assert!(scratches(&root).is_empty(), "nothing is left on the drive");
    }

    #[test]
    fn a_leftover_from_a_wipe_ended_by_force_is_removed_and_nothing_else() {
        let dir = TempDir::new();
        let root = dir.path().to_string_lossy().into_owned();
        let keep = dir.path().join("keep.txt");
        fs::write(&keep, "mine").expect("writes");
        remove_leftover(&root);
        assert!(keep.exists());
        // The older fixed name, and the current random ones.
        for name in ["FusionPC.wipe", "FusionPC.wipe-0123456789abcdef"] {
            fs::create_dir(dir.path().join(name)).expect("creates");
            fs::write(dir.path().join(name).join("fill.bin"), "old").expect("writes");
        }
        remove_leftover(&root);
        assert!(scratches(&root).is_empty());
        assert!(keep.exists());
    }

    #[test]
    fn each_pattern_writes_what_it_says() {
        let dir = TempDir::new();
        for (pattern, check) in [
            (Pattern::Zeros, Some(0_u8)),
            (Pattern::Ones, Some(0xFF)),
            (Pattern::Random, None),
        ] {
            let path = dir.path().join(format!("{pattern:?}"));
            fill(
                &path,
                pattern,
                Some(CHUNK as u64),
                42,
                &AtomicBool::new(false),
            )
            .expect("fills");
            let bytes = fs::read(&path).expect("reads");
            assert_eq!(bytes.len(), CHUNK);
            match check {
                Some(b) => assert!(bytes.iter().all(|x| *x == b)),
                None => assert!(bytes.iter().filter(|x| **x == 0).count() < CHUNK / 100),
            }
        }
    }
}
