//! Windows' own file and folder picker (`IFileOpenDialog`), for the pages that take a path.
//!
//! The picker shows hidden and system items (they are what Remove for good is usually for) and
//! takes only real file-system paths. A path the picker cannot open can still be typed into the
//! page's box.

use std::io;
use std::path::PathBuf;

/// What the picker chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
}

/// Shows the picker over the window titled `owner_title` (or on its own when there is none) and
/// waits for the person. `None` when they cancel. It blocks until then: call it from a thread of
/// its own, which COM is started on in the single-threaded mode the picker needs.
pub fn pick(kind: Kind, title: &str, owner_title: &str) -> io::Result<Option<PathBuf>> {
    imp::pick(kind, title, owner_title)
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::path::PathBuf;

    use windows::Win32::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, FOS_FILEMUSTEXIST,
        FOS_FORCEFILESYSTEM, FOS_FORCESHOWHIDDEN, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
        FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows_core::{HRESULT, PCWSTR, PWSTR};
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;

    use super::Kind;

    // Their headers are not among the features this crate takes.
    const APARTMENT_THREADED: u32 = 2;
    const NO_OLE1_DDE: u32 = 4;
    const IN_PROCESS: u32 = 1;
    /// HRESULT_FROM_WIN32(ERROR_CANCELLED): the person closed the picker.
    const CANCELLED: HRESULT = HRESULT(0x8007_04C7_u32 as i32);

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn pick(kind: Kind, title: &str, owner_title: &str) -> io::Result<Option<PathBuf>> {
        // SAFETY: starts COM on this thread in the mode the picker needs; when the thread already
        // has another mode the call fails and is not undone below.
        let started = unsafe { CoInitializeEx(None, APARTMENT_THREADED | NO_OLE1_DDE) }.is_ok();
        let chosen = show(kind, title, owner_title);
        if started {
            // SAFETY: matches the successful CoInitializeEx above, on the same thread, after
            // every COM object made here was released (`show` has returned).
            unsafe { CoUninitialize() };
        }
        chosen
    }

    fn show(kind: Kind, title: &str, owner_title: &str) -> io::Result<Option<PathBuf>> {
        // SAFETY: FileOpenDialog is the CLSID of IFileOpenDialog's class; no outer object.
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, IN_PROCESS) }
                .map_err(io::Error::other)?;
        let title = wide(title);
        let owner_title = wide(owner_title);
        // SAFETY: `owner_title` is zero-terminated UTF-16 that outlives the call; a null class
        // name matches any window.
        let owner = unsafe { FindWindowW(std::ptr::null(), owner_title.as_ptr()) };
        // SAFETY: the dialog is a live COM object made above; `title` is zero-terminated UTF-16
        // that outlives these calls, which copy it; the options are documented flags.
        let shown = unsafe {
            let mut options = 0;
            dialog
                .GetOptions(&mut options)
                .ok()
                .map_err(io::Error::other)?;
            // The flags are declared as an enum's (signed) values; all of them are positive.
            let wanted = FOS_FORCESHOWHIDDEN
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | match kind {
                    Kind::File => FOS_FILEMUSTEXIST,
                    Kind::Folder => FOS_PICKFOLDERS,
                };
            options |= wanted as u32;
            dialog.SetOptions(options).ok().map_err(io::Error::other)?;
            dialog
                .SetTitle(PCWSTR(title.as_ptr()))
                .ok()
                .map_err(io::Error::other)?;
            // The window handle from FindWindowW, or none; the picker only reads it.
            let owner = (!owner.is_null()).then_some(owner.cast());
            dialog.Show(owner)
        };
        if shown == CANCELLED {
            return Ok(None);
        }
        shown.ok().map_err(io::Error::other)?;
        // SAFETY: Show succeeded, so the dialog holds the chosen item.
        let item = unsafe { dialog.GetResult() }.map_err(io::Error::other)?;
        let mut name = PWSTR::null();
        // SAFETY: `item` is the live shell item just returned; `name` receives a string the
        // shell allocates, freed below with CoTaskMemFree as documented.
        unsafe {
            item.GetDisplayName(SIGDN_FILESYSPATH, &mut name)
                .ok()
                .map_err(io::Error::other)?;
        }
        // SAFETY: on success `name` is a zero-terminated UTF-16 string from the shell.
        let path = unsafe { name.to_string() }.map_err(io::Error::other);
        // SAFETY: frees the string GetDisplayName allocated, exactly once.
        unsafe { CoTaskMemFree(name.0.cast()) };
        Ok(Some(PathBuf::from(path?)))
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::path::PathBuf;

    use super::Kind;

    pub fn pick(_kind: Kind, _title: &str, _owner_title: &str) -> io::Result<Option<PathBuf>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the picker needs Windows",
        ))
    }
}
