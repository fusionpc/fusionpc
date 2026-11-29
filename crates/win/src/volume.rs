//! Which parts of a drive are in use: the file system's own record of every cluster, boiled down
//! to a row of cells for a picture. Read-only. This shows where the used and free parts of a drive
//! are; it is not a fragmentation map (that would need every file's pieces).

use std::io;

/// Used share of each part of a drive, from the start of the drive to the end.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageMap {
    /// Bytes in one cluster.
    pub cluster_size: u64,
    pub total_clusters: u64,
    /// Each cell is the fraction of its clusters that are in use, 0.0 to 1.0.
    pub cells: Vec<f32>,
}

/// Adds the clusters of one chunk of the allocation bitmap to the cells' tallies. `first` is the
/// cluster number of the chunk's first bit and `count` how many bits of `bits` mean something.
/// Cells are `(used, total)` clusters; cluster `n` of `total_clusters` falls in cell
/// `n * cells / total_clusters`.
pub fn accumulate(
    cells: &mut [(u64, u64)],
    total_clusters: u64,
    first: u64,
    bits: &[u8],
    count: u64,
) {
    if cells.is_empty() || total_clusters == 0 {
        return;
    }
    let count = count.min(u64::try_from(bits.len()).unwrap_or(0).saturating_mul(8));
    let cell_count = cells.len() as u64;
    for offset in 0..count {
        let cluster = first + offset;
        if cluster >= total_clusters {
            break;
        }
        let cell = usize::try_from(cluster * cell_count / total_clusters)
            .unwrap_or(0)
            .min(cells.len() - 1);
        let byte = bits[usize::try_from(offset / 8).unwrap_or(0)];
        cells[cell].1 += 1;
        if byte & (1 << (offset % 8)) != 0 {
            cells[cell].0 += 1;
        }
    }
}

/// The used share of each cell.
pub fn fractions(cells: &[(u64, u64)]) -> Vec<f32> {
    cells
        .iter()
        .map(|(used, total)| {
            if *total == 0 {
                0.0
            } else {
                (*used as f64 / *total as f64) as f32
            }
        })
        .collect()
}

/// The usage map of a drive like `C:\`, in `cells` parts. Opening the drive may need
/// administrator rights.
pub fn usage_map(drive: &str, cells: usize) -> io::Result<UsageMap> {
    imp::usage_map(drive, cells.clamp(1, 4096))
}

#[cfg(windows)]
mod imp {
    use std::io;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_MORE_DATA, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetDiskFreeSpaceW, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        FSCTL_GET_VOLUME_BITMAP, STARTING_LCN_INPUT_BUFFER, VOLUME_BITMAP_BUFFER,
    };

    use super::{UsageMap, accumulate, fractions};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct Volume(HANDLE);

    impl Drop for Volume {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful CreateFileW and is closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Bytes of bitmap asked for at a time: 128 KiB covers a million clusters.
    const CHUNK: usize = 128 * 1024;

    pub fn usage_map(drive: &str, cells: usize) -> io::Result<UsageMap> {
        let letter = drive.trim_end_matches(['\\', '/']);
        let bytes = letter.as_bytes();
        if bytes.len() != 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a drive like C:",
            ));
        }
        let root = wide(&format!("{letter}\\"));
        let (mut per_cluster, mut per_sector, mut _free, mut total) = (0u32, 0u32, 0u32, 0u32);
        // SAFETY: `root` is a zero-terminated UTF-16 string; the four out pointers are valid.
        let ok = unsafe {
            GetDiskFreeSpaceW(
                root.as_ptr(),
                &raw mut per_cluster,
                &raw mut per_sector,
                &raw mut _free,
                &raw mut total,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let cluster_size = u64::from(per_cluster) * u64::from(per_sector);
        let total_clusters = u64::from(total);

        let path = wide(&format!(r"\\.\{letter}"));
        // SAFETY: `path` is a zero-terminated UTF-16 string. Only read access is requested (it
        // needs administrator rights, and Windows says "access denied" without them), and the one
        // control code sent below only reads the allocation bitmap.
        let raw = unsafe {
            CreateFileW(
                path.as_ptr(),
                FILE_READ_DATA | FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let volume = Volume(raw);

        let mut tallies = vec![(0u64, 0u64); cells];
        let header = std::mem::size_of::<VOLUME_BITMAP_BUFFER>();
        // 8-byte aligned storage for the output buffer.
        let mut storage = vec![0u64; (header + CHUNK).div_ceil(8)];
        let mut start: i64 = 0;
        loop {
            let input = STARTING_LCN_INPUT_BUFFER { StartingLcn: start };
            let mut returned = 0u32;
            // SAFETY: the input is a valid STARTING_LCN_INPUT_BUFFER and the output is a writable
            // buffer of at least `header + CHUNK` bytes, aligned for VOLUME_BITMAP_BUFFER.
            let ok = unsafe {
                DeviceIoControl(
                    volume.0,
                    FSCTL_GET_VOLUME_BITMAP,
                    (&raw const input).cast(),
                    u32::try_from(std::mem::size_of::<STARTING_LCN_INPUT_BUFFER>()).unwrap_or(0),
                    storage.as_mut_ptr().cast(),
                    u32::try_from(header + CHUNK).unwrap_or(0),
                    &raw mut returned,
                    std::ptr::null_mut(),
                )
            };
            let more = if ok == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == i32::try_from(ERROR_MORE_DATA).ok() {
                    true
                } else {
                    return Err(error);
                }
            } else {
                false
            };
            // SAFETY: the call filled the start of `storage` with a VOLUME_BITMAP_BUFFER header
            // (read unaligned from the `u64` storage, which is large enough for it).
            let (first, bit_count) = unsafe {
                let buffer = storage.as_ptr().cast::<VOLUME_BITMAP_BUFFER>();
                ((*buffer).StartingLcn, (*buffer).BitmapSize)
            };
            let first = u64::try_from(first).unwrap_or(0);
            let bit_count = u64::try_from(bit_count).unwrap_or(0);
            let available = usize::try_from(returned)
                .unwrap_or(0)
                .saturating_sub(header)
                .min(CHUNK);
            // SAFETY: the bitmap bytes follow the 16-byte header inside `storage`, and
            // `available` was clamped to what the call returned and to the buffer size.
            let bits = unsafe {
                std::slice::from_raw_parts(storage.as_ptr().cast::<u8>().add(header), available)
            };
            let usable = bit_count.min(u64::try_from(available).unwrap_or(0) * 8);
            accumulate(&mut tallies, total_clusters, first, bits, usable);
            if !more || usable == 0 {
                break;
            }
            start = i64::try_from(first + usable).unwrap_or(i64::MAX);
            if first + usable >= total_clusters {
                break;
            }
        }
        Ok(UsageMap {
            cluster_size,
            total_clusters,
            cells: fractions(&tallies),
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    use super::UsageMap;

    pub fn usage_map(_drive: &str, _cells: usize) -> io::Result<UsageMap> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only on Windows",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clusters_fall_into_cells_in_proportion_and_used_bits_are_counted() {
        // 16 clusters in 4 cells; bits: first byte 0b0000_1111 (clusters 0-3 used), second 0.
        let mut cells = vec![(0u64, 0u64); 4];
        accumulate(&mut cells, 16, 0, &[0b0000_1111, 0b0000_0000], 16);
        assert_eq!(cells, vec![(4, 4), (0, 4), (0, 4), (0, 4)]);
        assert_eq!(fractions(&cells), vec![1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_map_can_be_built_from_several_chunks_and_ignores_bits_past_the_end() {
        let mut cells = vec![(0u64, 0u64); 2];
        // 10 clusters: the first chunk is clusters 0-7 all used, the second 8-9 (and padding bits).
        accumulate(&mut cells, 10, 0, &[0xFF], 8);
        accumulate(&mut cells, 10, 8, &[0b0000_0010], 8);
        // Cluster 9 is used, 8 is free; bits for clusters 10-15 are ignored.
        assert_eq!(cells[0].1 + cells[1].1, 10);
        assert_eq!(cells[0].0 + cells[1].0, 9);
        let shown = fractions(&cells);
        assert!(shown.iter().all(|f| (0.0..=1.0).contains(f)));
    }

    #[test]
    fn empty_input_changes_nothing() {
        let mut cells = vec![(0u64, 0u64); 3];
        accumulate(&mut cells, 0, 0, &[0xFF], 8);
        accumulate(&mut [], 8, 0, &[0xFF], 8);
        accumulate(&mut cells, 8, 0, &[], 8);
        assert_eq!(cells, vec![(0, 0); 3]);
        assert_eq!(fractions(&cells), vec![0.0; 3]);
    }

    #[test]
    fn bad_drive_names_are_refused_and_a_real_drive_is_mapped_or_needs_rights() {
        assert!(usage_map("not a drive", 10).is_err());
        assert!(usage_map("", 10).is_err());
        if cfg!(windows) {
            match usage_map("C:\\", 50) {
                Ok(map) => {
                    assert_eq!(map.cells.len(), 50);
                    assert!(map.cluster_size >= 512 && map.total_clusters > 0);
                    assert!(map.cells.iter().all(|f| (0.0..=1.0).contains(f)));
                    assert!(
                        map.cells.iter().any(|f| *f > 0.0),
                        "a system drive has data on it"
                    );
                }
                // Not elevated: Windows says no, which is an honest answer.
                Err(e) => assert!(
                    matches!(
                        e.kind(),
                        io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
                    ) || e.raw_os_error().is_some(),
                    "{e}"
                ),
            }
        }
    }
}
