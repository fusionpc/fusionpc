//! The Windows registry, behind safe functions: reading keys and values, writing and deleting
//! values, and deleting a key with everything below it. Only what FusionPC's tools need.
//!
//! Values are kept as the registry stores them (a type number and raw bytes), so a value that is
//! read and written back, or saved to a backup and restored, comes back exactly as it was.

use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Hive {
    CurrentUser,
    LocalMachine,
}

/// Which view of the registry to use. On 64-bit Windows, `Wow32` shows the keys 32-bit programs
/// see (`Wow6432Node`); elsewhere both views are the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum View {
    Native,
    Wow32,
}

/// A value as stored.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Value {
    /// The registry type: 1 string, 2 expandable string, 3 binary, 4 DWORD, 7 multi-string, ...
    pub kind: u32,
    pub data: Vec<u8>,
}

pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_BINARY: u32 = 3;
pub const REG_DWORD: u32 = 4;

impl Value {
    pub fn string(text: &str) -> Value {
        let mut data: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        data.extend([0, 0]);
        Value { kind: REG_SZ, data }
    }

    pub fn dword(number: u32) -> Value {
        Value {
            kind: REG_DWORD,
            data: number.to_le_bytes().to_vec(),
        }
    }

    pub fn binary(bytes: &[u8]) -> Value {
        Value {
            kind: REG_BINARY,
            data: bytes.to_vec(),
        }
    }

    /// The text of a string or expandable string value (up to the first zero).
    pub fn as_string(&self) -> Option<String> {
        if self.kind != REG_SZ && self.kind != REG_EXPAND_SZ {
            return None;
        }
        let units: Vec<u16> = self
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|unit| *unit != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    pub fn as_dword(&self) -> Option<u32> {
        if self.kind != REG_DWORD {
            return None;
        }
        let bytes: [u8; 4] = self.data.get(..4)?.try_into().ok()?;
        Some(u32::from_le_bytes(bytes))
    }
}

/// The names of the sub-keys of `path`. A key that does not exist has none.
pub fn subkeys(hive: Hive, view: View, path: &str) -> io::Result<Vec<String>> {
    imp::subkeys(hive, view, path)
}

/// Every value of the key at `path`, with its name (the default value has an empty name). A key
/// that does not exist has none.
pub fn values(hive: Hive, view: View, path: &str) -> io::Result<Vec<(String, Value)>> {
    imp::values(hive, view, path)
}

/// One value, or `None` if the key or the value does not exist.
pub fn get(hive: Hive, view: View, path: &str, name: &str) -> io::Result<Option<Value>> {
    imp::get(hive, view, path, name)
}

/// Whether the key at `path` exists.
pub fn key_exists(hive: Hive, view: View, path: &str) -> io::Result<bool> {
    imp::key_exists(hive, view, path)
}

/// When the key at `path` was last written, in seconds since 1970; `Ok(None)` if it does not exist.
pub fn written(hive: Hive, view: View, path: &str) -> io::Result<Option<u64>> {
    imp::written(hive, view, path)
}

/// Writes a value, creating the key if needed.
pub fn set(hive: Hive, view: View, path: &str, name: &str, value: &Value) -> io::Result<()> {
    imp::set(hive, view, path, name, value)
}

/// Deletes one value. Deleting a value that is not there is not an error.
pub fn delete_value(hive: Hive, view: View, path: &str, name: &str) -> io::Result<()> {
    imp::delete_value(hive, view, path, name)
}

/// Deletes a key and everything below it. Deleting a key that is not there is not an error.
/// `path` must name a key below a top-level key (a path with at least two parts), so a mistake
/// cannot remove a whole branch of the registry.
pub fn delete_key(hive: Hive, view: View, path: &str) -> io::Result<()> {
    if path.split('\\').filter(|part| !part.is_empty()).count() < 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to delete a top-level registry key",
        ));
    }
    imp::delete_key(hive, view, path)
}

#[cfg(windows)]
mod imp {
    use std::io;

    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE,
        KEY_SET_VALUE, KEY_WOW64_32KEY, REG_OPTION_NON_VOLATILE, RegCloseKey, RegCreateKeyExW,
        RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW,
        RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW,
    };

    use super::{Hive, Value, View};

    const ERROR_SUCCESS: u32 = 0;
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_MORE_DATA: u32 = 234;
    const ERROR_NO_MORE_ITEMS: u32 = 259;
    const DELETE: u32 = 0x0001_0000;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn root(hive: Hive) -> HKEY {
        match hive {
            Hive::CurrentUser => HKEY_CURRENT_USER,
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        }
    }

    fn view_flag(view: View) -> u32 {
        match view {
            View::Native => 0,
            View::Wow32 => KEY_WOW64_32KEY,
        }
    }

    fn error(code: u32, what: &str) -> io::Error {
        // Registry functions return the Win32 error code directly.
        let os = io::Error::from_raw_os_error(code as i32);
        io::Error::new(os.kind(), format!("{what}: {os}"))
    }

    /// An open key, closed on drop.
    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful RegOpenKeyExW or RegCreateKeyExW and is
            // closed exactly once.
            unsafe { RegCloseKey(self.0) };
        }
    }

    /// Opens `path`; `Ok(None)` if it does not exist.
    fn open(hive: Hive, view: View, path: &str, access: u32) -> io::Result<Option<Key>> {
        let path_w = wide(path);
        let mut handle: HKEY = std::ptr::null_mut();
        // SAFETY: `path_w` is zero-terminated UTF-16 that outlives the call and `handle` is a
        // valid out pointer; the root is a predefined key.
        let code = unsafe {
            RegOpenKeyExW(
                root(hive),
                path_w.as_ptr(),
                0,
                access | view_flag(view),
                &raw mut handle,
            )
        };
        match code {
            ERROR_SUCCESS => Ok(Some(Key(handle))),
            ERROR_FILE_NOT_FOUND => Ok(None),
            other => Err(error(other, &format!("opening registry key {path}"))),
        }
    }

    pub fn subkeys(hive: Hive, view: View, path: &str) -> io::Result<Vec<String>> {
        let Some(key) = open(hive, view, path, KEY_ENUMERATE_SUB_KEYS)? else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        for index in 0u32.. {
            // Key names are at most 255 characters.
            let mut buffer = [0u16; 256];
            let mut length = buffer.len() as u32;
            // SAFETY: `buffer` has `length` writable UTF-16 units; the optional pointers are null.
            let code = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index,
                    buffer.as_mut_ptr(),
                    &raw mut length,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            match code {
                ERROR_SUCCESS => {
                    let length = (length as usize).min(buffer.len());
                    names.push(String::from_utf16_lossy(&buffer[..length]));
                }
                ERROR_NO_MORE_ITEMS => break,
                other => return Err(error(other, &format!("listing registry key {path}"))),
            }
        }
        Ok(names)
    }

    pub fn values(hive: Hive, view: View, path: &str) -> io::Result<Vec<(String, Value)>> {
        let Some(key) = open(hive, view, path, KEY_QUERY_VALUE)? else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        for index in 0u32.. {
            // Value names are at most 16,383 characters.
            let mut name = vec![0u16; 16_384];
            let mut data = vec![0u8; 4096];
            loop {
                let mut name_length = name.len() as u32;
                let mut data_length = data.len() as u32;
                let mut kind = 0u32;
                // SAFETY: both buffers are writable for the lengths passed, `kind` is a valid
                // out pointer and the reserved pointer is null.
                let code = unsafe {
                    RegEnumValueW(
                        key.0,
                        index,
                        name.as_mut_ptr(),
                        &raw mut name_length,
                        std::ptr::null(),
                        &raw mut kind,
                        data.as_mut_ptr(),
                        &raw mut data_length,
                    )
                };
                match code {
                    ERROR_SUCCESS => {
                        let name_length = (name_length as usize).min(name.len());
                        let data_length = (data_length as usize).min(data.len());
                        found.push((
                            String::from_utf16_lossy(&name[..name_length]),
                            Value {
                                kind,
                                data: data[..data_length].to_vec(),
                            },
                        ));
                        break;
                    }
                    ERROR_MORE_DATA => {
                        // `data_length` now holds the size needed.
                        let needed = (data_length as usize).max(data.len() * 2);
                        if needed > 64 * 1024 * 1024 {
                            return Err(error(code, "a registry value is too large"));
                        }
                        data.resize(needed, 0);
                    }
                    ERROR_NO_MORE_ITEMS => return Ok(found),
                    other => return Err(error(other, &format!("reading registry key {path}"))),
                }
            }
        }
        Ok(found)
    }

    pub fn get(hive: Hive, view: View, path: &str, name: &str) -> io::Result<Option<Value>> {
        let Some(key) = open(hive, view, path, KEY_QUERY_VALUE)? else {
            return Ok(None);
        };
        let name_w = wide(name);
        let mut data = vec![0u8; 1024];
        loop {
            let mut length = data.len() as u32;
            let mut kind = 0u32;
            // SAFETY: `name_w` is zero-terminated; `data` is writable for `length` bytes and the
            // other out pointers are valid.
            let code = unsafe {
                RegQueryValueExW(
                    key.0,
                    name_w.as_ptr(),
                    std::ptr::null(),
                    &raw mut kind,
                    data.as_mut_ptr(),
                    &raw mut length,
                )
            };
            match code {
                ERROR_SUCCESS => {
                    data.truncate((length as usize).min(data.len()));
                    return Ok(Some(Value { kind, data }));
                }
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_MORE_DATA => {
                    let needed = (length as usize).max(data.len() * 2);
                    if needed > 64 * 1024 * 1024 {
                        return Err(error(code, "a registry value is too large"));
                    }
                    data.resize(needed, 0);
                }
                other => return Err(error(other, &format!("reading {path}\\{name}"))),
            }
        }
    }

    pub fn key_exists(hive: Hive, view: View, path: &str) -> io::Result<bool> {
        Ok(open(hive, view, path, KEY_QUERY_VALUE)?.is_some())
    }

    pub fn written(hive: Hive, view: View, path: &str) -> io::Result<Option<u64>> {
        let Some(key) = open(hive, view, path, KEY_QUERY_VALUE)? else {
            return Ok(None);
        };
        let mut time = windows_sys::Win32::Foundation::FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: the key is open; every optional out pointer is null except the time, which
        // points at a FILETIME that outlives the call.
        let code = unsafe {
            RegQueryInfoKeyW(
                key.0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut time,
            )
        };
        if code != ERROR_SUCCESS {
            return Err(error(code, &format!("reading registry key {path}")));
        }
        // FILETIME counts 100 ns steps since 1601; 1970 is 11 644 473 600 seconds later.
        let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        Ok((ticks / 10_000_000).checked_sub(11_644_473_600))
    }

    pub fn set(hive: Hive, view: View, path: &str, name: &str, value: &Value) -> io::Result<()> {
        let path_w = wide(path);
        let name_w = wide(name);
        let mut handle: HKEY = std::ptr::null_mut();
        // SAFETY: strings are zero-terminated and outlive the call; null class, security
        // attributes and disposition are allowed; `handle` is a valid out pointer.
        let code = unsafe {
            RegCreateKeyExW(
                root(hive),
                path_w.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE | view_flag(view),
                std::ptr::null(),
                &raw mut handle,
                std::ptr::null_mut(),
            )
        };
        if code != ERROR_SUCCESS {
            return Err(error(code, &format!("opening registry key {path}")));
        }
        let key = Key(handle);
        let length = u32::try_from(value.data.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "value too large"))?;
        // SAFETY: `name_w` is zero-terminated; `value.data` is readable for `length` bytes.
        let code = unsafe {
            RegSetValueExW(
                key.0,
                name_w.as_ptr(),
                0,
                value.kind,
                value.data.as_ptr(),
                length,
            )
        };
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(error(code, &format!("writing {path}\\{name}")))
        }
    }

    pub fn delete_value(hive: Hive, view: View, path: &str, name: &str) -> io::Result<()> {
        let Some(key) = open(hive, view, path, KEY_SET_VALUE)? else {
            return Ok(());
        };
        let name_w = wide(name);
        // SAFETY: `name_w` is zero-terminated and outlives the call; `key` is open.
        let code = unsafe { RegDeleteValueW(key.0, name_w.as_ptr()) };
        match code {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            other => Err(error(other, &format!("deleting {path}\\{name}"))),
        }
    }

    pub fn delete_key(hive: Hive, view: View, path: &str) -> io::Result<()> {
        let mut parts: Vec<&str> = path.split('\\').collect();
        let Some(last) = parts.pop() else {
            return Ok(());
        };
        let parent = parts.join("\\");
        let Some(parent_key) = open(
            hive,
            view,
            &parent,
            DELETE | KEY_SET_VALUE | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE,
        )?
        else {
            return Ok(());
        };
        let last_w = wide(last);
        // SAFETY: `last_w` is zero-terminated and outlives the call; `parent_key` is open with
        // the rights deleting a tree needs.
        let code = unsafe { RegDeleteTreeW(parent_key.0, last_w.as_ptr()) };
        match code {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            other => Err(error(other, &format!("deleting registry key {path}"))),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    use super::{Hive, Value, View};

    fn unsupported<T>() -> io::Result<T> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the registry only exists on Windows",
        ))
    }

    pub fn subkeys(_: Hive, _: View, _: &str) -> io::Result<Vec<String>> {
        unsupported()
    }
    pub fn values(_: Hive, _: View, _: &str) -> io::Result<Vec<(String, Value)>> {
        unsupported()
    }
    pub fn get(_: Hive, _: View, _: &str, _: &str) -> io::Result<Option<Value>> {
        unsupported()
    }
    pub fn key_exists(_: Hive, _: View, _: &str) -> io::Result<bool> {
        unsupported()
    }
    pub fn written(_: Hive, _: View, _: &str) -> io::Result<Option<u64>> {
        unsupported()
    }
    pub fn set(_: Hive, _: View, _: &str, _: &str, _: &Value) -> io::Result<()> {
        unsupported()
    }
    pub fn delete_value(_: Hive, _: View, _: &str, _: &str) -> io::Result<()> {
        unsupported()
    }
    pub fn delete_key(_: Hive, _: View, _: &str) -> io::Result<()> {
        unsupported()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A scratch key under HKCU\Software that only one test uses, removed afterwards. The tests
    /// run side by side, so each has its own key: one test removing its key never takes away
    /// another's.
    fn scratch(test: &str) -> String {
        format!("Software\\FusionPCTest\\{test}-{}", std::process::id())
    }

    fn cleanup(test: &str) {
        let _ = delete_key(Hive::CurrentUser, View::Native, &scratch(test));
    }

    #[test]
    fn key_exists_tells_a_missing_key_from_an_empty_one() {
        let key = scratch("exists");
        assert!(!key_exists(Hive::CurrentUser, View::Native, &key).expect("before"));
        set(Hive::CurrentUser, View::Native, &key, "N", &Value::dword(1)).expect("set");
        delete_value(Hive::CurrentUser, View::Native, &key, "N").expect("delete value");
        assert!(key_exists(Hive::CurrentUser, View::Native, &key).expect("empty"));
        delete_key(Hive::CurrentUser, View::Native, &key).expect("delete key");
        assert!(!key_exists(Hive::CurrentUser, View::Native, &key).expect("after"));
    }

    #[test]
    fn a_key_says_when_it_was_written_and_a_missing_one_says_nothing() {
        let key = scratch("written");
        assert_eq!(
            written(Hive::CurrentUser, View::Native, &key).expect("before"),
            None
        );
        set(Hive::CurrentUser, View::Native, &key, "N", &Value::dword(1)).expect("set");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_secs();
        let when = written(Hive::CurrentUser, View::Native, &key).expect("read");
        cleanup("written");
        let when = when.expect("the key exists");
        assert!(now.abs_diff(when) < 120, "written {when}, now {now}");
    }

    #[test]
    fn values_round_trip_exactly() {
        let key = scratch("values");
        let text = Value::string("C:\\Program Files\\App\\app.exe");
        set(Hive::CurrentUser, View::Native, &key, "Name", &text).expect("set string");
        set(
            Hive::CurrentUser,
            View::Native,
            &key,
            "Count",
            &Value::dword(7),
        )
        .expect("set dword");
        set(
            Hive::CurrentUser,
            View::Native,
            &key,
            "Raw",
            &Value::binary(&[2, 0, 0, 0, 9]),
        )
        .expect("set bin");

        let got = get(Hive::CurrentUser, View::Native, &key, "Name").expect("get");
        assert_eq!(got, Some(text));
        assert_eq!(
            get(Hive::CurrentUser, View::Native, &key, "Count")
                .expect("get")
                .and_then(|v| v.as_dword()),
            Some(7)
        );
        let all = values(Hive::CurrentUser, View::Native, &key).expect("values");
        assert_eq!(all.len(), 3);
        assert!(
            all.iter()
                .any(|(n, v)| n == "Raw" && v.data == [2, 0, 0, 0, 9])
        );
        assert_eq!(
            get(Hive::CurrentUser, View::Native, &key, "Missing").expect("get"),
            None
        );

        delete_value(Hive::CurrentUser, View::Native, &key, "Count").expect("delete value");
        assert_eq!(
            values(Hive::CurrentUser, View::Native, &key)
                .expect("values")
                .len(),
            2
        );
        cleanup("values");
    }

    #[test]
    fn subkeys_and_tree_deletion_work_and_missing_keys_are_quiet() {
        let key = scratch("tree");
        set(
            Hive::CurrentUser,
            View::Native,
            &format!("{key}\\a\\deep"),
            "x",
            &Value::dword(1),
        )
        .expect("set");
        set(
            Hive::CurrentUser,
            View::Native,
            &format!("{key}\\b"),
            "x",
            &Value::dword(1),
        )
        .expect("set");
        let mut names = subkeys(Hive::CurrentUser, View::Native, &key).expect("subkeys");
        names.sort();
        assert_eq!(names, ["a", "b"]);
        delete_key(Hive::CurrentUser, View::Native, &key).expect("delete tree");
        assert!(
            subkeys(Hive::CurrentUser, View::Native, &key)
                .expect("subkeys")
                .is_empty()
        );
        delete_key(Hive::CurrentUser, View::Native, &key).expect("deleting nothing is fine");
        cleanup("tree");
    }

    #[test]
    fn top_level_keys_cannot_be_deleted() {
        assert!(delete_key(Hive::CurrentUser, View::Native, "Software").is_err());
        assert!(delete_key(Hive::CurrentUser, View::Native, "").is_err());
    }

    #[test]
    fn the_windows_uninstall_list_can_be_read() {
        let keys = subkeys(
            Hive::LocalMachine,
            View::Native,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        )
        .expect("read-only listing");
        let _ = keys;
    }
}
