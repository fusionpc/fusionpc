//! Unpacks FusionPC's own release zip, for the portable edition's update. It reads only what that zip
//! holds (stored and deflated files, no encryption, no zip64, no spanning) and refuses anything else, and
//! it never writes outside the folder it was given: every name is checked before a byte is written.
//!
//! The zip is built by PowerShell's `Compress-Archive`, which on Windows PowerShell 5.1 writes `\` between
//! folder names, so both separators are accepted and written as the folder separator.

use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// The most entries a release zip may hold (it holds a few hundred).
const MOST_ENTRIES: usize = 5000;
/// The most bytes one file may have once unpacked, and all files together.
const MOST_FILE: u64 = 256 << 20;
const MOST_TOTAL: u64 = 768 << 20;
/// The most bytes of a zip that are read into memory.
const MOST_ZIP: u64 = 512 << 20;

const DAMAGED_LIST: &str = "the zip's file list is damaged";
const UNREAD: &str = "this zip uses a format FusionPC does not read";

struct Entry {
    name: PathBuf,
    folder: bool,
    method: u16,
    crc: u32,
    packed: usize,
    size: u64,
    header: usize,
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// A name from the zip as a relative path that stays inside the target folder, or why not.
fn safe_path(raw: &[u8]) -> Result<(PathBuf, bool), String> {
    let text = std::str::from_utf8(raw).map_err(|_| "a file name is not valid text".to_string())?;
    let text = text.replace('\\', "/");
    let folder = text.ends_with('/');
    let outside = || format!("{text:?} is not a name inside the folder");
    if text.is_empty() || text.len() > 240 || text.starts_with('/') {
        return Err(outside());
    }
    let mut path = PathBuf::new();
    for part in text.trim_end_matches('/').split('/') {
        let plain = !part.is_empty()
            && part != "."
            && part != ".."
            && !part.ends_with(['.', ' '])
            && !part
                .chars()
                .any(|c| c.is_control() || "<>:\"|?*".contains(c));
        if !plain {
            return Err(outside());
        }
        path.push(part);
    }
    Ok((path, folder))
}

/// Finds the end-of-central-directory record, which sits in the last 64 KB.
fn end_record(data: &[u8]) -> Option<usize> {
    let from = data.len().checked_sub(22)?;
    let stop = from.saturating_sub(65_535);
    (stop..=from)
        .rev()
        .find(|&at| u32_at(data, at) == Some(0x0605_4b50))
}

fn entries(data: &[u8]) -> Result<Vec<Entry>, String> {
    let end = end_record(data).ok_or("this is not a zip file")?;
    let (disk, count, total) = (
        u16_at(data, end + 4),
        u16_at(data, end + 10),
        u16_at(data, end + 8),
    );
    let (size, start) = (u32_at(data, end + 12), u32_at(data, end + 16));
    let (Some(0), Some(count), Some(total), Some(size), Some(start)) =
        (disk, count, total, size, start)
    else {
        return Err("this zip is split over several files".into());
    };
    if count != total || count == 0xFFFF || size == 0xFFFF_FFFF || start == 0xFFFF_FFFF {
        return Err(UNREAD.into());
    }
    if usize::from(count) > MOST_ENTRIES {
        return Err("this zip holds too many files".into());
    }
    let mut at = start as usize;
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    let mut all = 0_u64;
    for _ in 0..count {
        if u32_at(data, at) != Some(0x0201_4b50) {
            return Err(DAMAGED_LIST.into());
        }
        let field = |offset: usize| u16_at(data, at + offset);
        let (Some(flags), Some(method), Some(nlen), Some(elen), Some(clen)) =
            (field(8), field(10), field(28), field(30), field(32))
        else {
            return Err(DAMAGED_LIST.into());
        };
        let (Some(crc), Some(packed), Some(size), Some(header)) = (
            u32_at(data, at + 16),
            u32_at(data, at + 20),
            u32_at(data, at + 24),
            u32_at(data, at + 42),
        ) else {
            return Err(DAMAGED_LIST.into());
        };
        let name_at = at + 46;
        let raw = data
            .get(name_at..name_at + usize::from(nlen))
            .ok_or(DAMAGED_LIST)?;
        at = name_at + usize::from(nlen) + usize::from(elen) + usize::from(clen);
        if flags & 1 != 0 {
            return Err("this zip is encrypted".into());
        }
        if method != 0 && method != 8 {
            return Err("this zip is packed in a way FusionPC does not read".into());
        }
        if packed == 0xFFFF_FFFF || size == 0xFFFF_FFFF {
            return Err(UNREAD.into());
        }
        let (name, folder) = safe_path(raw)?;
        if !seen.insert(name.to_string_lossy().to_lowercase()) {
            return Err(format!("{} is in the zip twice", name.display()));
        }
        let size = u64::from(size);
        if size > MOST_FILE {
            return Err("a file in the zip is too large".into());
        }
        all += size;
        if all > MOST_TOTAL {
            return Err("the zip holds too much".into());
        }
        found.push(Entry {
            name,
            folder,
            method,
            crc,
            packed: packed as usize,
            size,
            header: header as usize,
        });
    }
    Ok(found)
}

/// The bytes of one file, inflated and checked against the size and CRC the zip declares.
fn contents(data: &[u8], entry: &Entry) -> Result<Vec<u8>, String> {
    let damaged = || format!("{} is damaged in the zip", entry.name.display());
    if u32_at(data, entry.header) != Some(0x0403_4b50) {
        return Err(damaged());
    }
    let (Some(nlen), Some(elen)) = (
        u16_at(data, entry.header + 26),
        u16_at(data, entry.header + 28),
    ) else {
        return Err(damaged());
    };
    let from = entry.header + 30 + usize::from(nlen) + usize::from(elen);
    let packed = data
        .get(from..from.checked_add(entry.packed).ok_or_else(damaged)?)
        .ok_or_else(damaged)?;
    let mut out = Vec::with_capacity(usize::try_from(entry.size.min(64 << 20)).unwrap_or(0));
    match entry.method {
        0 => out.extend_from_slice(packed),
        _ => {
            // One byte more than declared, so a file that inflates to more is noticed, not stored.
            flate2::read::DeflateDecoder::new(packed)
                .take(entry.size + 1)
                .read_to_end(&mut out)
                .map_err(|_| damaged())?;
        }
    }
    let mut crc = flate2::Crc::new();
    crc.update(&out);
    if out.len() as u64 != entry.size || crc.sum() != entry.crc {
        return Err(damaged());
    }
    Ok(out)
}

/// Removes a folder this module made for an unpack that did not finish; nothing else.
#[allow(clippy::disallowed_methods)]
fn remove_partial(folder: &Path) {
    let _ = std::fs::remove_dir_all(folder);
}

fn write_all(entries: &[Entry], data: &[u8], into: &Path) -> Result<(), String> {
    let io = |e: io::Error| e.to_string();
    std::fs::create_dir_all(into).map_err(io)?;
    for entry in entries {
        let target = into.join(&entry.name);
        if entry.folder {
            std::fs::create_dir_all(&target).map_err(io)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        let bytes = contents(data, entry)?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(io)?;
        file.write_all(&bytes).map_err(io)?;
    }
    Ok(())
}

/// Unpacks `zip` into the new folder `into`, which must not exist yet. The files are written to a
/// folder beside it first and renamed to `into` only when every one passed its checks, so a failed
/// unpack leaves nothing behind.
pub fn unpack(zip: &Path, into: &Path) -> Result<(), String> {
    if into.exists() {
        return Err(format!("{} already exists", into.display()));
    }
    let size = std::fs::metadata(zip).map_err(|e| e.to_string())?.len();
    if size > MOST_ZIP {
        return Err("the zip is too large".into());
    }
    let data = std::fs::read(zip).map_err(|e| e.to_string())?;
    let list = entries(&data)?;
    let name = into
        .file_name()
        .ok_or("the target has no folder name")?
        .to_string_lossy()
        .into_owned();
    let partial = into.with_file_name(format!("{name}.partial"));
    if partial.exists() {
        remove_partial(&partial);
    }
    let done = write_all(&list, &data, &partial)
        .and_then(|()| std::fs::rename(&partial, into).map_err(|e| e.to_string()));
    if done.is_err() {
        remove_partial(&partial);
    }
    done
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// A zip with these files; `deflate` packs them, otherwise they are stored. `flags` is set on
    /// every entry.
    pub(crate) fn make(files: &[(&str, &[u8])], deflate: bool, flags: u16) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, body) in files {
            let mut crc = flate2::Crc::new();
            crc.update(body);
            let packed: Vec<u8> = if deflate {
                let mut enc =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                enc.write_all(body).expect("deflate");
                enc.finish().expect("finish")
            } else {
                body.to_vec()
            };
            let method: u16 = if deflate { 8 } else { 0 };
            let offset = out.len() as u32;
            out.extend(0x0403_4b50_u32.to_le_bytes());
            out.extend([20, 0]);
            out.extend(flags.to_le_bytes());
            out.extend(method.to_le_bytes());
            out.extend([0; 4]);
            out.extend(crc.sum().to_le_bytes());
            out.extend((packed.len() as u32).to_le_bytes());
            out.extend((body.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend([0, 0]);
            out.extend(name.as_bytes());
            out.extend(&packed);
            central.extend(0x0201_4b50_u32.to_le_bytes());
            central.extend([20, 0, 20, 0]);
            central.extend(flags.to_le_bytes());
            central.extend(method.to_le_bytes());
            central.extend([0; 4]);
            central.extend(crc.sum().to_le_bytes());
            central.extend((packed.len() as u32).to_le_bytes());
            central.extend((body.len() as u32).to_le_bytes());
            central.extend((name.len() as u16).to_le_bytes());
            central.extend([0; 12]);
            central.extend(offset.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let start = out.len() as u32;
        out.extend(&central);
        out.extend(0x0605_4b50_u32.to_le_bytes());
        out.extend([0; 4]);
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    fn unpack_bytes(zip: &[u8]) -> (TempDir, Result<(), String>) {
        let dir = TempDir::new();
        let file = dir.path().join("a.zip");
        std::fs::write(&file, zip).expect("write zip");
        let result = unpack(&file, &dir.path().join("out"));
        (dir, result)
    }

    #[test]
    fn stored_and_deflated_files_unpack_with_either_separator() {
        for deflate in [false, true] {
            let body = vec![b'a'; 5000];
            let zip = make(
                &[
                    ("app.exe", b"MZ"),
                    ("lang\\de\\x.dll", &body),
                    ("lang/fr/", b""),
                    ("notes.txt", b""),
                ],
                deflate,
                0,
            );
            let (dir, result) = unpack_bytes(&zip);
            assert_eq!(result, Ok(()), "deflate {deflate}");
            let out = dir.path().join("out");
            assert_eq!(std::fs::read(out.join("app.exe")).expect("app"), b"MZ");
            assert_eq!(
                std::fs::read(out.join("lang").join("de").join("x.dll")).expect("dll"),
                body
            );
            assert!(out.join("lang").join("fr").is_dir());
            assert!(!dir.path().join("out.partial").exists());
        }
    }

    #[test]
    fn names_that_leave_the_folder_are_refused_and_nothing_is_left() {
        for name in [
            "../evil.exe",
            "a/../../evil.exe",
            "..\\evil.exe",
            "/abs.exe",
            "C:\\evil.exe",
            "c:evil.exe",
            "a/./b.exe",
            "trailing.",
            "a//b.exe",
        ] {
            let zip = make(&[("ok.txt", b"1"), (name, b"x")], false, 0);
            let (dir, result) = unpack_bytes(&zip);
            assert!(result.is_err(), "{name}");
            assert!(!dir.path().join("out").exists(), "{name}");
            assert!(!dir.path().join("out.partial").exists(), "{name}");
            assert!(!dir.path().join("evil.exe").exists(), "{name}");
        }
    }

    #[test]
    fn a_damaged_encrypted_repeated_or_existing_target_is_refused() {
        let good = make(&[("a.txt", b"hello")], false, 0);
        // A changed byte in the file fails its checksum.
        let mut flipped = good.clone();
        flipped[30 + 5] ^= 1;
        let (dir, result) = unpack_bytes(&flipped);
        assert!(result.is_err());
        assert!(!dir.path().join("out").exists());
        // Cut short: no end record.
        let (_, result) = unpack_bytes(&good[..good.len() - 30]);
        assert!(result.is_err());
        assert!(unpack_bytes(b"not a zip at all, just text").1.is_err());
        // Encrypted entries.
        assert!(unpack_bytes(&make(&[("a.txt", b"x")], false, 1)).1.is_err());
        // The same name twice, in either case.
        assert!(
            unpack_bytes(&make(&[("a.txt", b"x"), ("A.TXT", b"y")], false, 0))
                .1
                .is_err()
        );
        // A target that already exists is never written into.
        let dir = TempDir::new();
        let file = dir.path().join("a.zip");
        std::fs::write(&file, &good).expect("zip");
        std::fs::create_dir_all(dir.path().join("out")).expect("out");
        assert!(unpack(&file, &dir.path().join("out")).is_err());
        assert!(!dir.path().join("out").join("a.txt").exists());
    }

    /// Unpacks a real release zip named by FUSIONPC_TEST_ZIP (`cargo test -- --ignored`).
    #[test]
    #[ignore = "needs a real zip from `cargo xtask package`"]
    fn a_real_release_zip_unpacks() {
        let zip = std::env::var("FUSIONPC_TEST_ZIP").expect("FUSIONPC_TEST_ZIP");
        let dir = TempDir::new();
        let out = dir.path().join("out");
        assert_eq!(unpack(Path::new(&zip), &out), Ok(()));
        assert!(out.join("fusionpc.exe").is_file());
    }
}
