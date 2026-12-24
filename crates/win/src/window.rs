//! The app window's frame, as Windows' Desktop Window Manager draws it: dark or light title bar,
//! and where the window sits.

use std::io;

/// Sets the title bar dark or light to match the app. `hwnd` is the window's handle, as
/// raw-window-handle gives it. Windows before 10 20H1 ignore it.
pub fn set_dark_title_bar(hwnd: isize, dark: bool) -> io::Result<()> {
    imp::set_attribute(hwnd, imp::USE_IMMERSIVE_DARK_MODE, u32::from(dark))
}

/// Gives the window the icon inside the running exe (resource 1), large and small. The taskbar
/// shows the large one; eframe sets only the small one, and Windows finds the exe's icon by itself
/// only while the program runs without administrator rights.
pub fn set_exe_icon(hwnd: isize) -> io::Result<()> {
    imp::set_exe_icon(hwnd)
}

/// Where a window sits when not maximized, in physical pixels of the workspace (the screen
/// less the taskbar), and whether it is maximized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

/// The window's placement now.
pub fn placement(hwnd: isize) -> io::Result<Placement> {
    imp::placement(hwnd)
}

/// Moves and sizes the window, maximized or not, and shows it. Windows keeps it on a screen.
pub fn place(hwnd: isize, placement: &Placement) -> io::Result<()> {
    imp::place(hwnd, placement)
}

#[cfg(windows)]
mod imp {
    use std::io;

    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::HICON;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ChangeWindowMessageFilterEx, GCLP_HICON, GCLP_HICONSM, MSGFLT_ALLOW, SetClassLongPtrW,
        WM_GETICON,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, GetWindowPlacement, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsWindow,
        LR_SHARED, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SW_SHOWMAXIMIZED,
        SW_SHOWNORMAL, SendMessageW, SetWindowPlacement, WINDOWPLACEMENT, WM_SETICON,
    };

    use super::Placement;

    fn empty() -> WINDOWPLACEMENT {
        WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            flags: 0,
            showCmd: 0,
            ptMinPosition: Default::default(),
            ptMaxPosition: Default::default(),
            rcNormalPosition: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
        }
    }

    pub fn placement(hwnd: isize) -> io::Result<Placement> {
        if hwnd == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no window"));
        }
        let mut wp = empty();
        // SAFETY: `wp` is a writable WINDOWPLACEMENT with its length set, as the call requires.
        if unsafe { GetWindowPlacement(hwnd as _, &mut wp) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let r = wp.rcNormalPosition;
        Ok(Placement {
            x: r.left,
            y: r.top,
            width: r.right.saturating_sub(r.left),
            height: r.bottom.saturating_sub(r.top),
            maximized: wp.showCmd == SW_SHOWMAXIMIZED as u32,
        })
    }

    pub fn place(hwnd: isize, p: &Placement) -> io::Result<()> {
        if hwnd == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no window"));
        }
        let mut wp = empty();
        wp.showCmd = if p.maximized {
            SW_SHOWMAXIMIZED
        } else {
            SW_SHOWNORMAL
        } as u32;
        wp.rcNormalPosition = RECT {
            left: p.x,
            top: p.y,
            right: p.x.saturating_add(p.width),
            bottom: p.y.saturating_add(p.height),
        };
        // SAFETY: `wp` is a complete WINDOWPLACEMENT with its length set; a handle that is not a
        // window only makes the call fail.
        if unsafe { SetWindowPlacement(hwnd as _, &wp) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn set_exe_icon(hwnd: isize) -> io::Result<()> {
        // SAFETY: IsWindow only checks the handle; any value is accepted.
        if hwnd == 0 || unsafe { IsWindow(hwnd as _) } == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no window"));
        }
        // SAFETY: a null name asks for the running exe's own module, which needs no freeing.
        let exe = unsafe { GetModuleHandleW(std::ptr::null()) };
        let load = |width, height| {
            // SAFETY: resource 1 is named by number (MAKEINTRESOURCE); LR_SHARED makes Windows
            // own the icon, so it is never freed while the window shows it.
            let icon = unsafe {
                LoadImageW(
                    exe,
                    1 as _,
                    IMAGE_ICON,
                    GetSystemMetrics(width),
                    GetSystemMetrics(height),
                    LR_SHARED,
                )
            };
            if icon.is_null() {
                Err(io::Error::last_os_error())
            } else {
                Ok(icon as HICON)
            }
        };
        // Both are loaded before either is set, so a failure leaves the window as it was.
        let big = load(SM_CXICON, SM_CYICON)?;
        let small = load(SM_CXSMICON, SM_CYSMICON)?;
        set_icons(hwnd, big, small);
        Ok(())
    }

    /// Gives a window (checked by the caller) its large and small icons, three ways, because the
    /// taskbar asks from Explorer, which runs without administrator rights: Windows keeps it from
    /// sending messages to a window that runs with them, so `WM_GETICON` never reaches an
    /// administrator FusionPC and Explorer falls back to the window class's icon. So the icons
    /// also go on the class, and `WM_GETICON` is let through.
    pub fn set_icons(hwnd: isize, big: HICON, small: HICON) {
        for (kind, icon) in [(ICON_BIG, big), (ICON_SMALL, small)] {
            // SAFETY: `hwnd` is a window and `icon` a loaded icon that outlives it; WM_SETICON
            // only stores it.
            unsafe { SendMessageW(hwnd as _, WM_SETICON, kind as usize, icon as isize) };
        }
        for (index, icon) in [(GCLP_HICON, big), (GCLP_HICONSM, small)] {
            // SAFETY: `hwnd` is a window of this process; the class only stores the icon, which
            // outlives the window (shared, or owned by the caller).
            unsafe { SetClassLongPtrW(hwnd as _, index, icon as isize) };
        }
        // SAFETY: `hwnd` is a window of this process; no filter details are asked for (null).
        // WM_GETICON only reads, so letting it through from other programs exposes nothing.
        unsafe {
            ChangeWindowMessageFilterEx(hwnd as _, WM_GETICON, MSGFLT_ALLOW, std::ptr::null_mut())
        };
    }

    pub const USE_IMMERSIVE_DARK_MODE: u32 = 20;
    pub fn set_attribute(hwnd: isize, attribute: u32, value: u32) -> io::Result<()> {
        if hwnd == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no window"));
        }
        // SAFETY: the attribute takes a 4-byte value, passed by pointer with its size; a handle
        // that is not a window only makes the call fail.
        let result = unsafe {
            DwmSetWindowAttribute(
                hwnd as _,
                attribute,
                (&raw const value).cast(),
                size_of::<u32>() as u32,
            )
        };
        if result < 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    pub const USE_IMMERSIVE_DARK_MODE: u32 = 20;
    pub fn set_attribute(_: isize, _: u32, _: u32) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }

    pub fn set_exe_icon(_: isize) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }

    pub fn placement(_: isize) -> io::Result<super::Placement> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }

    pub fn place(_: isize, _: &super::Placement) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn no_window_is_an_error_not_a_crash() {
        assert!(set_dark_title_bar(0, true).is_err());
        // A handle that is not a window.
        assert!(set_dark_title_bar(0x1234, true).is_err());
        assert!(placement(0).is_err());
        assert!(set_exe_icon(0).is_err());
        assert!(set_exe_icon(0x1234).is_err());
        assert!(placement(0x1234).is_err());
        let p = Placement {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
            maximized: false,
        };
        assert!(place(0x1234, &p).is_err());
    }

    #[test]
    fn a_window_gets_its_large_and_small_icons() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, ICON_BIG, ICON_SMALL, IDI_APPLICATION, IDI_WARNING,
            LoadIconW, SendMessageW, WM_GETICON,
        };
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: a hidden window of a built-in class, with no parent, menu or extra data; it is
        // destroyed below.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                10,
                10,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!window.is_null());
        let hwnd = window as isize;
        // SAFETY: Windows' own shared icons, which need no freeing.
        let (big, small) = unsafe {
            (
                LoadIconW(std::ptr::null_mut(), IDI_APPLICATION),
                LoadIconW(std::ptr::null_mut(), IDI_WARNING),
            )
        };
        assert!(!big.is_null() && !small.is_null());
        let shown = |kind: u32| {
            // SAFETY: `window` is alive; WM_GETICON only reads.
            unsafe { SendMessageW(window, WM_GETICON, kind as usize, 0) }
        };
        assert_eq!(shown(ICON_BIG), 0);
        imp::set_icons(hwnd, big, small);
        assert_eq!(shown(ICON_BIG), big as isize);
        assert_eq!(shown(ICON_SMALL), small as isize);
        // The class has them too, for the taskbar of an administrator window.
        let class_icon = |index| {
            // SAFETY: `window` is alive; GetClassLongPtrW only reads.
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClassLongPtrW(window, index) }
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{GCLP_HICON, GCLP_HICONSM};
        assert_eq!(class_icon(GCLP_HICON), big as usize);
        assert_eq!(class_icon(GCLP_HICONSM), small as usize);
        // The test program has no icon of its own: an error, and the icons stay.
        assert!(set_exe_icon(hwnd).is_err());
        assert_eq!(shown(ICON_BIG), big as isize);
        // SAFETY: the window created above, on this thread.
        unsafe { DestroyWindow(window) };
    }
}
