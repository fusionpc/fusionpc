//! Deleting a tree by handle, so a folder swapped for a link during the walk is never followed.
//!
//! Each folder is opened once, without following links, and what is in it is opened relative to
//! that handle (`NtCreateFile` with a root directory), never again by path. A child that turns
//! out to be a link (a junction or symlink) is removed itself, through its own handle, and never
//! entered. A walk by path would check a folder, then open it by name again; in between, anyone
//! who may write there (a standard account in `C:\Windows\Temp`) can swap it for a junction to
//! `C:\Windows\System32`, and an administrator's clean would then delete the junction's target.
//! Rust's own `remove_dir_all` had that bug (CVE-2022-21658) and was fixed the same way.
//!
//! Folders are opened without sharing delete access, so nobody can rename or remove one while
//! FusionPC is inside it. The callers ([`fusionpc_core::delete`]) decide what is allowed; this
//! module only removes, and reports each step through `report`.

use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// What [`remove_tree`] did with one item.
#[derive(Debug)]
pub enum Event<'a> {
    /// A file was removed; `bytes` is its length.
    File { path: &'a Path, bytes: u64 },
    /// A link (junction or symlink) was removed itself; its target was not touched.
    Link { path: &'a Path },
    /// An empty folder was removed.
    Folder { path: &'a Path },
    /// A cloud-only file, left alone: deleting it can delete the cloud copy.
    Cloud { path: &'a Path },
    /// The item could not be opened, listed or removed. A folder that still holds something
    /// reports `ErrorKind::DirectoryNotEmpty`.
    Failed { path: &'a Path, error: io::Error },
}

/// Removes `root` and everything under it. `Err` only when `root` itself cannot be examined (it
/// is missing, say); every other problem goes to `report` and the walk goes on. `cancel` is read
/// between items; once it is set nothing more is removed and `Ok(true)` comes back.
/// `after_listing` is called with each folder's path once it has been listed and before what is
/// in it is removed.
pub fn remove_tree(
    root: &Path,
    cancel: &AtomicBool,
    after_listing: &mut dyn FnMut(&Path),
    report: &mut dyn FnMut(Event<'_>),
) -> io::Result<bool> {
    imp::remove_tree(root, cancel, after_listing, report)
}

/// How a file is stored: how many names it has (hard links share one set of data) and its
/// attributes (compressed, sparse, encrypted). Read without following a link and without opening
/// its contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Storage {
    pub names: u32,
    pub attributes: u32,
}

impl Storage {
    /// Compressed, sparse or encrypted: NTFS may write new data to other places on the disk, so
    /// writing over the file does not reach what was stored.
    pub fn rewritten_elsewhere(self) -> bool {
        const COMPRESSED: u32 = 0x800;
        const SPARSE: u32 = 0x200;
        const ENCRYPTED: u32 = 0x4000;
        self.attributes & (COMPRESSED | SPARSE | ENCRYPTED) != 0
    }
}

/// Reads [`Storage`] for the file at `path`.
pub fn storage(path: &Path) -> io::Result<Storage> {
    imp::storage(path)
}

/// The real name of what `path` opens (not following a link at its end), as Windows gives it:
/// short names (`PROGRA~1`) spelled out, `.` and `..` resolved, a trailing dot dropped, in the
/// ordinary `C:\…` form.
pub fn final_path(path: &Path) -> io::Result<std::path::PathBuf> {
    imp::final_path(path)
}

/// Runs `work` on this thread with the backup and restore privileges switched on, then switches
/// them off again. With them, [`remove_tree`] opens and removes what Windows' permissions would
/// refuse even an administrator (a `Windows.old` that setup left owned by TrustedInstaller),
/// without changing any owner or permission. Only this thread gets them, through a copy of the
/// process's token, so nothing else FusionPC does at the same time can delete past permissions.
/// `Err` without administrator rights, which hold both privileges, and then `work` does not run.
pub fn with_backup_rights<T>(work: impl FnOnce() -> T) -> io::Result<T> {
    imp::with_backup_rights(work)
}

/// Marks a file offline, as a cloud provider marks a file it keeps only online, so code that
/// must never read such a file (reading would download it) can be tested without a provider.
pub fn mark_offline(path: &Path) -> io::Result<()> {
    imp::mark_offline(path)
}

#[cfg(windows)]
mod imp {
    use super::Event;
    use std::ffi::OsString;
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT,
        FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES,
        ERROR_NOT_SUPPORTED, HANDLE, INVALID_HANDLE_VALUE, RtlNtStatusToDosError, UNICODE_STRING,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
        FILE_BASIC_INFO, FILE_DISPOSITION_FLAG_DELETE,
        FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
        FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FULL_DIR_INFO, FILE_INFO_BY_HANDLE_CLASS,
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_STANDARD_INFO, FILE_WRITE_ATTRIBUTES, FileAttributeTagInfo,
        FileBasicInfo, FileDispositionInfo, FileDispositionInfoEx, FileFullDirectoryInfo,
        FileFullDirectoryRestartInfo, FileStandardInfo, GetFileInformationByHandleEx,
        OPEN_EXISTING, ReOpenFile, SYNCHRONIZE, SetFileInformationByHandle,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    pub fn mark_offline(path: &Path) -> io::Result<()> {
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileAttributesW, INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
        };
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `wide` is a zero-terminated UTF-16 path that outlives the call.
        let now = unsafe { GetFileAttributesW(wide.as_ptr()) };
        if now == INVALID_FILE_ATTRIBUTES {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: as above; only attributes a program may set are passed.
        if unsafe { SetFileAttributesW(wide.as_ptr(), now | FILE_ATTRIBUTE_OFFLINE) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// A folder: listed, then removed once empty. Nobody may rename or remove it meanwhile.
    const FOLDER_ACCESS: u32 = DELETE | FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    const FOLDER_SHARING: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
    /// A file or link: only removed, as `std::fs::remove_file` opens it.
    const ITEM_ACCESS: u32 = DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    const ITEM_SHARING: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    /// ERROR_SHARING_VIOLATION: another program has it open in a way that excludes this.
    const SHARING_VIOLATION: i32 = 32;
    /// Reparse tags with this bit stand for another place (junctions, symlinks): links.
    const NAME_SURROGATE: u32 = 0x2000_0000;
    const CLOUD_ONLY: u32 = FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle was opened by this module and is closed once, here.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Ends this thread's impersonation when dropped, even if the work panics.
    struct Revert;

    impl Drop for Revert {
        fn drop(&mut self) {
            // SAFETY: takes no arguments; this thread impersonates since `ImpersonateSelf`.
            unsafe { windows_sys::Win32::Security::RevertToSelf() };
        }
    }

    pub fn with_backup_rights<T>(work: impl FnOnce() -> T) -> io::Result<T> {
        use windows_sys::Win32::Foundation::LUID;
        use windows_sys::Win32::Security::{
            AdjustTokenPrivileges, ImpersonateSelf, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
            SE_PRIVILEGE_ENABLED, SecurityImpersonation, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
            TOKEN_QUERY,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

        // SAFETY: gives this thread a copy of the process's token; undone by `Revert`.
        if unsafe { ImpersonateSelf(SecurityImpersonation) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let _revert = Revert;
        let mut raw: HANDLE = std::ptr::null_mut();
        // SAFETY: this thread's pseudo handle; `raw` receives a handle closed by `Handle`.
        if unsafe {
            OpenThreadToken(
                GetCurrentThread(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                0,
                &raw mut raw,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let token = Handle(raw);
        for privilege in ["SeBackupPrivilege", "SeRestorePrivilege"] {
            let name: Vec<u16> = privilege.encode_utf16().chain(Some(0)).collect();
            let mut luid = LUID {
                LowPart: 0,
                HighPart: 0,
            };
            // SAFETY: the name is zero-terminated; `luid` is writable.
            if unsafe { LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &raw mut luid) } == 0
            {
                return Err(io::Error::last_os_error());
            }
            let wanted = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            // SAFETY: the thread token is open for adjusting; the old state is not wanted.
            let ok = unsafe {
                AdjustTokenPrivileges(
                    token.0,
                    0,
                    &raw const wanted,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            // It "succeeds" without the privilege, setting ERROR_NOT_ALL_ASSIGNED (1300).
            let error = io::Error::last_os_error();
            if ok == 0 || error.raw_os_error() == Some(1300) {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, error));
            }
        }
        Ok(work())
    }

    /// A folder being emptied: its handle and what its listing had left to remove.
    struct Frame {
        handle: Handle,
        /// Opened with delete access (see [`open_folder`]).
        removable: bool,
        path: PathBuf,
        entries: std::vec::IntoIter<(Vec<u16>, u32)>,
    }

    pub fn final_path(path: &Path) -> io::Result<PathBuf> {
        use windows_sys::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, VOLUME_NAME_DOS};
        let handle = open_root(path, FILE_READ_ATTRIBUTES | SYNCHRONIZE, ITEM_SHARING)?;
        let mut buffer = vec![0_u16; 1024];
        loop {
            let size = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
            // SAFETY: the handle is open; `buffer` is writable for `size` characters.
            let written = unsafe {
                GetFinalPathNameByHandleW(handle.0, buffer.as_mut_ptr(), size, VOLUME_NAME_DOS)
            };
            let written = usize::try_from(written).unwrap_or(usize::MAX);
            if written == 0 {
                return Err(io::Error::last_os_error());
            }
            if written < buffer.len() {
                let text = String::from_utf16_lossy(buffer.get(..written).unwrap_or(&[]));
                // `\\?\C:\…`, or `\\?\UNC\server\share\…` for a network path.
                let plain = match text.strip_prefix(r"\\?\UNC\") {
                    Some(rest) => format!(r"\\{rest}"),
                    None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_string(),
                };
                return Ok(PathBuf::from(plain));
            }
            // Too small: `written` is the size needed, with its terminating zero.
            if written > 32_768 {
                return Err(io::Error::other("the path is too long"));
            }
            buffer = vec![0_u16; written + 1];
        }
    }

    pub fn storage(path: &Path) -> io::Result<super::Storage> {
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let handle = open_root(path, FILE_READ_ATTRIBUTES | SYNCHRONIZE, ITEM_SHARING)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open; `info` is writable.
        if unsafe { GetFileInformationByHandle(handle.0, &raw mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(super::Storage {
            names: info.nNumberOfLinks,
            attributes: info.dwFileAttributes,
        })
    }

    pub fn remove_tree(
        root: &Path,
        cancel: &AtomicBool,
        after_listing: &mut dyn FnMut(&Path),
        report: &mut dyn FnMut(Event<'_>),
    ) -> io::Result<bool> {
        let meta = std::fs::symlink_metadata(root)?;
        let folder = meta.is_dir() && !meta.file_type().is_symlink();
        let mut stack = Vec::new();
        match open_folder(folder, |access, sharing| open_root(root, access, sharing)) {
            Ok((handle, removable)) => {
                if let Some(frame) = take(
                    handle,
                    removable,
                    root.to_path_buf(),
                    folder,
                    after_listing,
                    report,
                ) {
                    stack.push(frame);
                }
            }
            Err(error) => report(Event::Failed { path: root, error }),
        }
        while let Some(top) = stack.last_mut() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(true);
            }
            if let Some((name, attributes)) = top.entries.next() {
                let path = top.path.join(OsString::from_wide(&name));
                // The listing may be out of date by now; the handle says what the item really is.
                let folder = attributes & FILE_ATTRIBUTE_DIRECTORY != 0
                    && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0;
                let parent = &top.handle;
                match open_folder(folder, |access, sharing| {
                    open_child(parent, &name, access, sharing)
                }) {
                    Ok((handle, removable)) => {
                        if let Some(frame) =
                            take(handle, removable, path, folder, after_listing, report)
                        {
                            stack.push(frame);
                        }
                    }
                    Err(error) => report(Event::Failed { path: &path, error }),
                }
            } else if let Some(done) = stack.pop() {
                let removed = if done.removable {
                    dispose(&done.handle, 0)
                } else {
                    Err(io::Error::from_raw_os_error(SHARING_VIOLATION))
                };
                match removed {
                    Ok(()) => report(Event::Folder { path: &done.path }),
                    Err(error) => report(Event::Failed {
                        path: &done.path,
                        error,
                    }),
                }
            }
        }
        Ok(false)
    }

    /// Deals with one opened item: a link or a file is removed now; a folder is listed and comes
    /// back to be emptied. `as_folder` says whether it was opened with a folder's access.
    fn take(
        handle: Handle,
        removable: bool,
        path: PathBuf,
        as_folder: bool,
        after_listing: &mut dyn FnMut(&Path),
        report: &mut dyn FnMut(Event<'_>),
    ) -> Option<Frame> {
        let (attributes, tag) = match attribute_tag(&handle) {
            Ok(found) => found,
            Err(error) => {
                report(Event::Failed { path: &path, error });
                return None;
            }
        };
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && tag & NAME_SURROGATE != 0 {
            // Opened with FILE_OPEN_REPARSE_POINT: this removes the link, not its target.
            match dispose(&handle, attributes) {
                Ok(()) => report(Event::Link { path: &path }),
                Err(error) => report(Event::Failed { path: &path, error }),
            }
            return None;
        }
        if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            if !as_folder {
                report(Event::Failed {
                    path: &path,
                    error: io::Error::other("it became a folder while it was being removed"),
                });
                return None;
            }
            return match list(&handle) {
                Ok(entries) => {
                    after_listing(&path);
                    Some(Frame {
                        handle,
                        removable,
                        path,
                        entries: entries.into_iter(),
                    })
                }
                Err(error) => {
                    report(Event::Failed { path: &path, error });
                    None
                }
            };
        }
        if attributes & CLOUD_ONLY != 0 {
            report(Event::Cloud { path: &path });
            return None;
        }
        let bytes = length(&handle).unwrap_or(0);
        match dispose(&handle, attributes) {
            Ok(()) => report(Event::File { path: &path, bytes }),
            Err(error) => report(Event::Failed { path: &path, error }),
        }
        None
    }

    /// Opens an item with `open(access, sharing)`. A folder that some program holds without
    /// sharing delete access (its current folder, say) cannot be opened to be removed; it is
    /// opened without delete access then, so what is in it is still removed, and `false` comes
    /// back with the handle.
    fn open_folder(
        folder: bool,
        open: impl Fn(u32, u32) -> io::Result<Handle>,
    ) -> io::Result<(Handle, bool)> {
        if !folder {
            return open(ITEM_ACCESS, ITEM_SHARING).map(|handle| (handle, true));
        }
        match open(FOLDER_ACCESS, FOLDER_SHARING) {
            Ok(handle) => Ok((handle, true)),
            Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => {
                open(FOLDER_ACCESS & !DELETE, FOLDER_SHARING).map(|handle| (handle, false))
            }
            Err(error) => Err(error),
        }
    }

    fn open_root(path: &Path, access: u32, sharing: u32) -> io::Result<Handle> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        // A long path needs the `\\?\` form; it is absolute here (the cleaner's rules are).
        if wide.len() >= 248
            && path.is_absolute()
            && !path.as_os_str().to_string_lossy().starts_with(r"\\")
        {
            wide.splice(0..0, r"\\?\".encode_utf16());
        }
        wide.push(0);
        // SAFETY: `wide` is a zero-terminated path; no security attributes or template.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                access,
                sharing,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Handle(handle))
    }

    /// Opens `name` inside the folder `parent` is open on, never following a link.
    fn open_child(parent: &Handle, name: &[u16], access: u32, sharing: u32) -> io::Result<Handle> {
        let bytes = u16::try_from(name.len() * 2)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name too long"))?;
        let object_name = UNICODE_STRING {
            Length: bytes,
            MaximumLength: bytes,
            Buffer: name.as_ptr().cast_mut(),
        };
        let attributes = OBJECT_ATTRIBUTES {
            Length: u32::try_from(size_of::<OBJECT_ATTRIBUTES>()).unwrap_or(u32::MAX),
            RootDirectory: parent.0,
            ObjectName: &raw const object_name,
            Attributes: 0,
            SecurityDescriptor: std::ptr::null(),
            SecurityQualityOfService: std::ptr::null(),
        };
        let mut handle: HANDLE = std::ptr::null_mut();
        let mut status_block = IO_STATUS_BLOCK::default();
        // SAFETY: every pointer is to a live local; `object_name` borrows `name`, which outlives
        // the call; the name is relative to `parent`, an open folder handle.
        let status = unsafe {
            NtCreateFile(
                &raw mut handle,
                access,
                &raw const attributes,
                &raw mut status_block,
                std::ptr::null(),
                0,
                sharing,
                FILE_OPEN,
                // Backup intent, as the root's FILE_FLAG_BACKUP_SEMANTICS: it changes nothing
                // unless `with_backup_rights` switched the privileges on for this thread.
                FILE_OPEN_REPARSE_POINT
                    | FILE_OPEN_FOR_BACKUP_INTENT
                    | FILE_SYNCHRONOUS_IO_NONALERT,
                std::ptr::null(),
                0,
            )
        };
        if status < 0 {
            // SAFETY: plain conversion of a status code.
            let code = unsafe { RtlNtStatusToDosError(status) };
            return Err(io::Error::from_raw_os_error(
                i32::try_from(code).unwrap_or(i32::MAX),
            ));
        }
        Ok(Handle(handle))
    }

    fn query<T: Default>(handle: &Handle, class: FILE_INFO_BY_HANDLE_CLASS) -> io::Result<T> {
        let mut info = T::default();
        // SAFETY: `info` is a writable `T`, the structure `class` fills, of the size given.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle.0,
                class,
                (&raw mut info).cast(),
                u32::try_from(size_of::<T>()).unwrap_or(u32::MAX),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info)
    }

    fn set<T>(handle: &Handle, class: FILE_INFO_BY_HANDLE_CLASS, info: &T) -> io::Result<()> {
        // SAFETY: `info` is the structure `class` expects, of the size given.
        let ok = unsafe {
            SetFileInformationByHandle(
                handle.0,
                class,
                std::ptr::from_ref(info).cast(),
                u32::try_from(size_of::<T>()).unwrap_or(u32::MAX),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn attribute_tag(handle: &Handle) -> io::Result<(u32, u32)> {
        let info: FILE_ATTRIBUTE_TAG_INFO = query(handle, FileAttributeTagInfo)?;
        Ok((info.FileAttributes, info.ReparseTag))
    }

    fn length(handle: &Handle) -> io::Result<u64> {
        let info: FILE_STANDARD_INFO = query(handle, FileStandardInfo)?;
        Ok(u64::try_from(info.EndOfFile).unwrap_or(0))
    }

    /// Removes the item `handle` is open on (a folder must be empty). The name goes at once
    /// (POSIX semantics) and a read-only file is removed too; where the file system has neither
    /// (FAT), the classic way, clearing read-only first when it is set.
    fn dispose(handle: &Handle, attributes: u32) -> io::Result<()> {
        let modern = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        };
        let error = match set(handle, FileDispositionInfoEx, &modern) {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        let unsupported = error.raw_os_error().is_some_and(|code| {
            [
                ERROR_INVALID_PARAMETER,
                ERROR_NOT_SUPPORTED,
                ERROR_INVALID_FUNCTION,
            ]
            .iter()
            .any(|&c| i32::try_from(c).is_ok_and(|c| c == code))
        });
        if !unsupported {
            return Err(error);
        }
        if attributes & FILE_ATTRIBUTE_READONLY != 0 {
            clear_read_only(handle, attributes)?;
        }
        set(
            handle,
            FileDispositionInfo,
            &FILE_DISPOSITION_INFO { DeleteFile: 1 },
        )
    }

    /// Clears read-only on the same file, through a second handle to it (never by name).
    fn clear_read_only(handle: &Handle, attributes: u32) -> io::Result<()> {
        // SAFETY: `handle` is open; the new handle is wrapped and closed on drop.
        let again = unsafe {
            ReOpenFile(
                handle.0,
                FILE_WRITE_ATTRIBUTES | SYNCHRONIZE,
                ITEM_SHARING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            )
        };
        if again == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let again = Handle(again);
        let rest = attributes & !FILE_ATTRIBUTE_READONLY;
        // Zero times leave them as they are.
        let basic = FILE_BASIC_INFO {
            FileAttributes: if rest == 0 {
                FILE_ATTRIBUTE_NORMAL
            } else {
                rest
            },
            ..FILE_BASIC_INFO::default()
        };
        set(&again, FileBasicInfo, &basic)
    }

    /// What the folder holds: each name (without `.` and `..`) and its attributes.
    fn list(handle: &Handle) -> io::Result<Vec<(Vec<u16>, u32)>> {
        // 64 KB, 8-byte aligned, as the entries are.
        let mut buffer = vec![0u64; 8192];
        let size = buffer.len() * size_of::<u64>();
        let mut entries = Vec::new();
        let mut class = FileFullDirectoryRestartInfo;
        loop {
            // SAFETY: `buffer` is writable for `size` bytes.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    handle.0,
                    class,
                    buffer.as_mut_ptr().cast(),
                    u32::try_from(size).unwrap_or(u32::MAX),
                )
            };
            if ok == 0 {
                let error = io::Error::last_os_error();
                if error
                    .raw_os_error()
                    .is_some_and(|code| i32::try_from(ERROR_NO_MORE_FILES).is_ok_and(|c| c == code))
                {
                    return Ok(entries);
                }
                return Err(error);
            }
            class = FileFullDirectoryInfo;
            let base = buffer.as_ptr().cast::<u8>();
            let name_at = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
            let mut offset = 0usize;
            loop {
                if offset.saturating_add(name_at) > size {
                    break;
                }
                // SAFETY: `offset + name_at` is inside the buffer, which the call filled with a
                // chain of entries starting at 0; each field is read unaligned.
                let (next, attributes, name_bytes) = unsafe {
                    let entry = base.add(offset).cast::<FILE_FULL_DIR_INFO>();
                    (
                        (&raw const (*entry).NextEntryOffset).read_unaligned(),
                        (&raw const (*entry).FileAttributes).read_unaligned(),
                        (&raw const (*entry).FileNameLength).read_unaligned(),
                    )
                };
                let name_bytes = usize::try_from(name_bytes).unwrap_or(usize::MAX);
                if offset.saturating_add(name_at).saturating_add(name_bytes) > size {
                    break;
                }
                let name: Vec<u16> = (0..name_bytes / 2)
                    .map(|i| {
                        // SAFETY: inside the buffer (checked above); read unaligned.
                        unsafe {
                            base.add(offset + name_at + i * 2)
                                .cast::<u16>()
                                .read_unaligned()
                        }
                    })
                    .collect();
                let dot = name == [u16::from(b'.')] || name == [u16::from(b'.'), u16::from(b'.')];
                if !dot {
                    entries.push((name, attributes));
                }
                if next == 0 {
                    break;
                }
                offset = offset.saturating_add(usize::try_from(next).unwrap_or(usize::MAX));
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Event;

    pub fn mark_offline(_path: &Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only on Windows",
        ))
    }

    pub fn storage(_path: &Path) -> io::Result<super::Storage> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only on Windows",
        ))
    }

    pub fn final_path(_path: &Path) -> io::Result<std::path::PathBuf> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only on Windows",
        ))
    }
    use std::io;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    pub fn remove_tree(
        _root: &Path,
        _cancel: &AtomicBool,
        _after_listing: &mut dyn FnMut(&Path),
        _report: &mut dyn FnMut(Event<'_>),
    ) -> io::Result<bool> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "FusionPC deletes only on Windows",
        ))
    }

    pub fn with_backup_rights<T>(_work: impl FnOnce() -> T) -> io::Result<T> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only on Windows",
        ))
    }
}

#[cfg(all(test, windows))]
#[allow(unsafe_code)]
mod tests {
    use std::io;

    /// Whether this thread runs with a token of its own (impersonating) rather than the process's.
    fn impersonating() -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, ERROR_NO_TOKEN, HANDLE};
        use windows_sys::Win32::Security::TOKEN_QUERY;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: this thread's pseudo handle; `token` receives a handle closed below.
        let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &raw mut token) };
        if opened == 0 {
            let error = io::Error::last_os_error();
            assert_eq!(error.raw_os_error(), Some(ERROR_NO_TOKEN as i32), "{error}");
            return false;
        }
        // SAFETY: the token opened above, closed once.
        unsafe { CloseHandle(token) };
        true
    }

    #[test]
    fn backup_rights_last_only_as_long_as_the_work() {
        assert!(!impersonating());
        let mut inside = None;
        let ran = super::with_backup_rights(|| inside = Some(impersonating()));
        match ran {
            Ok(()) => assert_eq!(
                inside,
                Some(true),
                "the work ran with the thread's own token"
            ),
            // Without administrator rights the privileges cannot be switched on: nothing runs.
            Err(error) => {
                assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
                assert_eq!(inside, None);
            }
        }
        assert!(!impersonating(), "back to the process's token");
    }
}
