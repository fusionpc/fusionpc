//! The app window's frame, as Windows' Desktop Window Manager draws it: dark or light title bar,
//! and where the window sits.

use std::io;

/// Sets the title bar dark or light to match the app. `hwnd` is the window's handle, as
/// raw-window-handle gives it. Windows before 10 20H1 ignore it.
pub fn set_dark_title_bar(hwnd: isize, dark: bool) -> io::Result<()> {
    imp::set_attribute(hwnd, imp::USE_IMMERSIVE_DARK_MODE, u32::from(dark))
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
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, SW_SHOWMAXIMIZED, SW_SHOWNORMAL, SetWindowPlacement, WINDOWPLACEMENT,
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
}
