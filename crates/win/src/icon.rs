//! A file's own icon, the one Explorer shows, as 32-bit pixels. Read-only.

use std::io;
use std::path::Path;

/// An icon as straight (not premultiplied) RGBA pixels, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The large icon (normally 32 by 32) Windows shows for `path`: the program's own icon for an
/// `.exe`, the target's for a shortcut, the file type's for anything else.
pub fn file_icon(path: &Path) -> io::Result<Icon> {
    imp::file_icon(path)
}

/// The large icon stored in `file` (a program, DLL or Control Panel item) at `index`: counting
/// from 0, or, below zero, the icon whose resource number is `-index`. It is what a shortcut names
/// as `file,index`, for files whose own type icon says nothing (an `.msc` or `.cpl`).
pub fn resource_icon(file: &Path, index: i32) -> io::Result<Icon> {
    imp::resource_icon(file, index)
}

/// The plain application icon Windows shows for a program that has none of its own, the one the
/// Control Panel's program list uses.
pub fn generic_program_icon() -> io::Result<Icon> {
    imp::generic_program_icon()
}

/// The icon Windows shows for files ending in `.extension` (`""`: a file with none), from the
/// file type alone: no file is opened, so it is quick for a list of large files.
pub fn type_icon(extension: &str) -> io::Result<Icon> {
    imp::type_icon(extension)
}

/// Windows' administrator shield, the blue and yellow one it shows on anything that asks for
/// administrator rights, at the large icon size.
pub fn shield_icon() -> io::Result<Icon> {
    imp::shield_icon()
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC,
    };
    use windows_sys::Win32::UI::Shell::{
        ExtractIconExW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
        SHGetFileInfoW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

    use super::Icon;

    /// Releases the Windows objects behind an icon when it goes out of scope, on every path out.
    struct Cleanup {
        icon: HICON,
        color: HBITMAP,
        mask: HBITMAP,
        dc: HDC,
    }

    impl Drop for Cleanup {
        fn drop(&mut self) {
            // SAFETY: each handle is either null (skipped) or was returned by Windows to this
            // function and has not been released yet; nothing uses them after this.
            unsafe {
                if !self.dc.is_null() {
                    DeleteDC(self.dc);
                }
                if !self.color.is_null() {
                    DeleteObject(self.color);
                }
                if !self.mask.is_null() {
                    DeleteObject(self.mask);
                }
                if !self.icon.is_null() {
                    DestroyIcon(self.icon);
                }
            }
        }
    }

    fn failed(what: &str) -> io::Error {
        let os = io::Error::last_os_error();
        io::Error::new(os.kind(), format!("{what}: {os}"))
    }

    /// Reads a bitmap as top-down 32-bit BGRA.
    fn pixels(dc: HDC, bitmap: HBITMAP, width: u32, height: u32) -> io::Result<Vec<u8>> {
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(std::mem::size_of::<BITMAPINFOHEADER>()).unwrap_or(0),
                biWidth: i32::try_from(width).unwrap_or(0),
                // Negative height asks for rows from the top.
                biHeight: -i32::try_from(height).unwrap_or(0),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [Default::default()],
        };
        let mut buffer = vec![0u8; width as usize * height as usize * 4];
        // SAFETY: `buffer` holds width * height 32-bit pixels, as `info` describes, and `bitmap`
        // is a valid bitmap that is not selected into another device context.
        let rows = unsafe {
            GetDIBits(
                dc,
                bitmap,
                0,
                height,
                buffer.as_mut_ptr().cast(),
                &raw mut info,
                DIB_RGB_COLORS,
            )
        };
        if rows == 0 {
            return Err(failed("could not read the icon bitmap"));
        }
        Ok(buffer)
    }

    pub fn file_icon(path: &Path) -> io::Result<Icon> {
        shell_icon(path, 0, SHGFI_ICON | SHGFI_LARGEICON)
    }

    pub fn resource_icon(file: &Path, index: i32) -> io::Result<Icon> {
        // -1 asks how many icons the file has instead of for one.
        if index == -1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no icon has number 1",
            ));
        }
        let wide: Vec<u16> = file.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut large: HICON = std::ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated; one large icon is asked for and written to `large`;
        // no small icon is asked for (null).
        let got = unsafe {
            ExtractIconExW(
                wide.as_ptr(),
                index,
                &raw mut large,
                std::ptr::null_mut(),
                1,
            )
        };
        if got == 0 || got == u32::MAX || large.is_null() {
            return Err(failed("the file has no icon there"));
        }
        icon_pixels(large)
    }

    /// The icon of a made-up `.exe`: with only its file attributes to go by, Windows answers with
    /// the generic application icon.
    pub fn generic_program_icon() -> io::Result<Icon> {
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        shell_icon(
            Path::new("program.exe"),
            FILE_ATTRIBUTE_NORMAL,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        )
    }

    pub fn type_icon(extension: &str) -> io::Result<Icon> {
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        let name = if extension.is_empty() {
            "file".to_string()
        } else {
            format!("file.{extension}")
        };
        shell_icon(
            Path::new(&name),
            FILE_ATTRIBUTE_NORMAL,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        )
    }

    pub fn shield_icon() -> io::Result<Icon> {
        use windows_sys::Win32::UI::Shell::{
            SHGSI_ICON, SHGSI_LARGEICON, SHGetStockIconInfo, SHSTOCKICONINFO, SIID_SHIELD,
        };
        let _one = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: all-zero is a valid SHSTOCKICONINFO (plain numbers and a character array).
        let mut info: SHSTOCKICONINFO = unsafe { std::mem::zeroed() };
        info.cbSize = u32::try_from(std::mem::size_of::<SHSTOCKICONINFO>()).unwrap_or(0);
        // SAFETY: `info` is writable and carries its own size.
        let found =
            unsafe { SHGetStockIconInfo(SIID_SHIELD, SHGSI_ICON | SHGSI_LARGEICON, &raw mut info) };
        if found < 0 || info.hIcon.is_null() {
            return Err(failed("Windows has no shield icon"));
        }
        icon_pixels(info.hIcon)
    }

    /// The shell's icon lookup fails when two threads use it at once (the Startup and Programs
    /// pages both read icons in the background), so one lookup runs at a time.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn shell_icon(path: &Path, attributes: u32, flags: u32) -> io::Result<Icon> {
        let _one = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: all-zero is a valid SHFILEINFOW (plain numbers and character arrays).
        let mut file: SHFILEINFOW = unsafe { std::mem::zeroed() };
        // SAFETY: `wide` is NUL-terminated, and `file` is writable and its size is passed along.
        let found = unsafe {
            SHGetFileInfoW(
                wide.as_ptr(),
                attributes,
                &raw mut file,
                u32::try_from(std::mem::size_of::<SHFILEINFOW>()).unwrap_or(0),
                flags,
            )
        };
        if found == 0 || file.hIcon.is_null() {
            return Err(failed("Windows has no icon for this file"));
        }
        icon_pixels(file.hIcon)
    }

    /// The pixels of `icon`, which this takes over and destroys.
    fn icon_pixels(icon: HICON) -> io::Result<Icon> {
        let mut owned = Cleanup {
            icon,
            color: std::ptr::null_mut(),
            mask: std::ptr::null_mut(),
            dc: std::ptr::null_mut(),
        };

        // SAFETY: all-zero is a valid ICONINFO; `owned.icon` is a live icon handle.
        let mut parts: ICONINFO = unsafe { std::mem::zeroed() };
        // SAFETY: `parts` is writable; the bitmaps it receives are released by `owned`.
        if unsafe { GetIconInfo(owned.icon, &raw mut parts) } == 0 {
            return Err(failed("could not read the icon"));
        }
        owned.color = parts.hbmColor;
        owned.mask = parts.hbmMask;
        if owned.color.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "monochrome icons are not supported",
            ));
        }

        // SAFETY: all-zero is a valid BITMAP; `owned.color` is a live bitmap.
        let mut bitmap: BITMAP = unsafe { std::mem::zeroed() };
        // SAFETY: `bitmap` is a writable BITMAP and its size is passed along.
        let got = unsafe {
            GetObjectW(
                owned.color,
                i32::try_from(std::mem::size_of::<BITMAP>()).unwrap_or(0),
                (&raw mut bitmap).cast(),
            )
        };
        let (width, height) = (
            u32::try_from(bitmap.bmWidth).unwrap_or(0),
            u32::try_from(bitmap.bmHeight).unwrap_or(0),
        );
        if got == 0 || width == 0 || height == 0 {
            return Err(failed("could not measure the icon"));
        }

        // SAFETY: a null argument asks for a device context compatible with the screen.
        owned.dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        if owned.dc.is_null() {
            return Err(failed("could not prepare to read the icon"));
        }
        let mut bgra = pixels(owned.dc, owned.color, width, height)?;
        // Older icons carry no transparency in the colour bitmap; their mask says what is see-through
        // (black is solid, white is clear).
        if bgra.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) && !owned.mask.is_null() {
            let mask = pixels(owned.dc, owned.mask, width, height)?;
            for (pixel, cut) in bgra
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(mask.as_chunks::<4>().0)
            {
                pixel[3] = if cut[0] == 0 { 255 } else { 0 };
            }
        }
        for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(Icon {
            width,
            height,
            rgba: bgra,
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::path::Path;

    use super::Icon;

    pub fn file_icon(_path: &Path) -> io::Result<Icon> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only available on Windows",
        ))
    }

    pub fn generic_program_icon() -> io::Result<Icon> {
        file_icon(Path::new(""))
    }

    pub fn type_icon(_extension: &str) -> io::Result<Icon> {
        file_icon(Path::new(""))
    }

    pub fn shield_icon() -> io::Result<Icon> {
        file_icon(Path::new(""))
    }

    pub fn resource_icon(_file: &Path, _index: i32) -> io::Result<Icon> {
        file_icon(Path::new(""))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_shield_has_visible_coloured_pixels() {
        let icon = shield_icon().expect("shield");
        let (pixels, _) = icon.rgba.as_chunks::<4>();
        assert_eq!(pixels.len(), (icon.width * icon.height) as usize);
        // Coloured, not grey: some visible pixel has its channels apart.
        assert!(pixels.iter().any(|p| p[3] > 0 && p[0].abs_diff(p[2]) > 60));
    }

    #[test]
    fn a_file_type_has_an_icon_without_any_file() {
        for extension in ["txt", "zip", "", "no-such-type-here"] {
            let icon = type_icon(extension).expect("icon");
            assert!(
                icon.width > 0 && icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0),
                "{extension}"
            );
        }
    }

    #[test]
    fn the_generic_program_icon_has_visible_pixels() {
        let icon = generic_program_icon().expect("icon");
        assert!(icon.width > 0 && icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
    }

    #[test]
    fn notepad_has_an_icon_with_visible_pixels() {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let icon = file_icon(&Path::new(&root).join(r"System32\notepad.exe")).expect("icon");
        assert!(icon.width > 0 && icon.height > 0);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
        assert!(
            icon.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] > 0)
        );
    }

    #[test]
    fn a_dll_gives_the_icon_at_an_index_and_an_error_past_its_last() {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let shell32 = Path::new(&root).join(r"System32\shell32.dll");
        let icon = resource_icon(&shell32, 3).expect("icon");
        assert!(icon.width > 0 && icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
        assert!(resource_icon(&shell32, 1_000_000).is_err());
        assert!(resource_icon(Path::new(r"C:\no\such.dll"), 0).is_err());
    }

    #[test]
    fn a_missing_file_gives_the_generic_icon_or_an_error_not_a_crash() {
        let _ = file_icon(Path::new(r"C:\no\such\program.exe"));
    }
}
