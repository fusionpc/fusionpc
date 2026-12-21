//! Windows' own file and folder pickers (`IFileOpenDialog`, `IFileSaveDialog`), for the pages that
//! take a path or write a file.
//!
//! The open picker shows hidden and system items (they are what Remove for good is usually for).
//! Both take only real file-system paths. A path the picker cannot open can still be typed into
//! the page's box. The save picker asks before replacing a file, as Windows always does.

use std::io;
use std::path::PathBuf;

/// What the picker chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    /// A file of one type to read: the type's name and its pattern (`*.fusionpc.json`). It lists
    /// those first, and every file on request.
    Typed {
        label: &'static str,
        pattern: &'static str,
    },
    /// A file to write: the name it suggests, the type's name and its pattern.
    Save {
        name: &'static str,
        label: &'static str,
        pattern: &'static str,
    },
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
        COMDLG_FILTERSPEC, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_FORCESHOWHIDDEN, FOS_OVERWRITEPROMPT,
        FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog,
        IFileOpenDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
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
        // Both kinds of dialog are an IFileDialog; the clone holds its own reference.
        let dialog: IFileDialog = if let Kind::Save { .. } = kind {
            // SAFETY: FileSaveDialog is the CLSID of IFileSaveDialog's class; no outer object.
            let save: IFileSaveDialog =
                unsafe { CoCreateInstance(&FileSaveDialog, None, IN_PROCESS) }
                    .map_err(io::Error::other)?;
            (*save).clone()
        } else {
            // SAFETY: FileOpenDialog is the CLSID of IFileOpenDialog's class; no outer object.
            let open: IFileOpenDialog =
                unsafe { CoCreateInstance(&FileOpenDialog, None, IN_PROCESS) }
                    .map_err(io::Error::other)?;
            (*open).clone()
        };
        let (label, pattern, name) = match kind {
            Kind::Typed { label, pattern } => (label, pattern, ""),
            Kind::Save {
                name,
                label,
                pattern,
            } => (label, pattern, name),
            Kind::File | Kind::Folder => ("", "", ""),
        };
        let types = [
            (wide(label), wide(pattern)),
            (wide("All files"), wide("*.*")),
        ];
        let specs: Vec<COMDLG_FILTERSPEC> = types
            .iter()
            .map(|(label, pattern)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(label.as_ptr()),
                pszSpec: PCWSTR(pattern.as_ptr()),
            })
            .collect();
        let name = wide(name);
        // The part of the pattern after its first dot (`fusionpc.json`), added to a name typed
        // without it.
        let extension = wide(pattern.split_once('.').map_or("", |(_, ext)| ext));
        let title = wide(title);
        let owner_title = wide(owner_title);
        // SAFETY: `owner_title` is zero-terminated UTF-16 that outlives the call; a null class
        // name matches any window.
        let owner = unsafe { FindWindowW(std::ptr::null(), owner_title.as_ptr()) };
        // SAFETY: the dialog is a live COM object made above; `title`, `name`, `extension` and the
        // strings `specs` points to are zero-terminated UTF-16 that outlive these calls, which
        // copy them; the options are documented flags.
        let shown = unsafe {
            let mut options = 0;
            dialog
                .GetOptions(&mut options)
                .ok()
                .map_err(io::Error::other)?;
            // The flags are declared as an enum's (signed) values; all of them are positive.
            let wanted = FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | match kind {
                    Kind::File | Kind::Typed { .. } => FOS_FORCESHOWHIDDEN | FOS_FILEMUSTEXIST,
                    Kind::Folder => FOS_FORCESHOWHIDDEN | FOS_PICKFOLDERS,
                    Kind::Save { .. } => FOS_OVERWRITEPROMPT,
                };
            options |= wanted as u32;
            dialog.SetOptions(options).ok().map_err(io::Error::other)?;
            if !pattern.is_empty() {
                // `specs` points into `types`, both alive until the dialog has closed.
                dialog
                    .SetFileTypes(specs.len() as u32, specs.as_ptr())
                    .ok()
                    .map_err(io::Error::other)?;
                dialog
                    .SetDefaultExtension(PCWSTR(extension.as_ptr()))
                    .ok()
                    .map_err(io::Error::other)?;
            }
            if name.len() > 1 {
                dialog
                    .SetFileName(PCWSTR(name.as_ptr()))
                    .ok()
                    .map_err(io::Error::other)?;
            }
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
