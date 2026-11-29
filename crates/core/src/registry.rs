//! The registry as the tools see it: a trait, so the Startup, uninstall and Registry cleaner
//! logic can be tested against an in-memory fake and never touches the real registry in a test.
//! [`SystemRegistry`] is the real thing, a thin layer over `fusionpc-win`.

use std::io;

pub use fusionpc_win::registry::{Hive, REG_DWORD, REG_EXPAND_SZ, REG_SZ, Value, View};

pub trait Registry {
    fn subkeys(&self, hive: Hive, view: View, path: &str) -> io::Result<Vec<String>>;
    fn values(&self, hive: Hive, view: View, path: &str) -> io::Result<Vec<(String, Value)>>;
    fn get(&self, hive: Hive, view: View, path: &str, name: &str) -> io::Result<Option<Value>>;
    fn set(&self, hive: Hive, view: View, path: &str, name: &str, value: &Value) -> io::Result<()>;
    fn delete_value(&self, hive: Hive, view: View, path: &str, name: &str) -> io::Result<()>;
    fn delete_key(&self, hive: Hive, view: View, path: &str) -> io::Result<()>;
    /// Whether the key exists. A registry that cannot tell says yes, so nothing relying on the
    /// answer ever removes a key it did not create.
    fn key_exists(&self, _hive: Hive, _view: View, _path: &str) -> io::Result<bool> {
        Ok(true)
    }
    /// The user's roaming AppData folder, for the few settings that live in files next to the
    /// registry ones (PowerShell's command history). `None` means there are no such files here,
    /// which is what every test registry says.
    fn app_data(&self) -> Option<std::path::PathBuf> {
        None
    }
}

/// The real registry.
pub struct SystemRegistry;

impl Registry for SystemRegistry {
    fn app_data(&self) -> Option<std::path::PathBuf> {
        std::env::var_os("APPDATA").map(std::path::PathBuf::from)
    }
    fn subkeys(&self, hive: Hive, view: View, path: &str) -> io::Result<Vec<String>> {
        fusionpc_win::registry::subkeys(hive, view, path)
    }
    fn values(&self, hive: Hive, view: View, path: &str) -> io::Result<Vec<(String, Value)>> {
        fusionpc_win::registry::values(hive, view, path)
    }
    fn get(&self, hive: Hive, view: View, path: &str, name: &str) -> io::Result<Option<Value>> {
        fusionpc_win::registry::get(hive, view, path, name)
    }
    fn set(&self, hive: Hive, view: View, path: &str, name: &str, value: &Value) -> io::Result<()> {
        let before = fusionpc_win::registry::get(hive, view, path, name)
            .ok()
            .flatten();
        let result = fusionpc_win::registry::set(hive, view, path, name, value);
        audit_change(
            "set value",
            &format!(
                "{} = {}",
                value_path(hive, view, path, name),
                describe(value)
            ),
            Some(
                before
                    .as_ref()
                    .map_or_else(|| "(none)".to_string(), describe),
            ),
            &result,
        );
        result
    }
    fn delete_value(&self, hive: Hive, view: View, path: &str, name: &str) -> io::Result<()> {
        let before = fusionpc_win::registry::get(hive, view, path, name)
            .ok()
            .flatten();
        let result = fusionpc_win::registry::delete_value(hive, view, path, name);
        // Deleting a value that is not there changes nothing, so it is not worth a line.
        if before.is_some() || result.is_err() {
            audit_change(
                "delete value",
                &value_path(hive, view, path, name),
                before.as_ref().map(describe),
                &result,
            );
        }
        result
    }
    fn delete_key(&self, hive: Hive, view: View, path: &str) -> io::Result<()> {
        let values = fusionpc_win::registry::values(hive, view, path).unwrap_or_default();
        let result = fusionpc_win::registry::delete_key(hive, view, path);
        audit_change(
            "delete key",
            &key_path(hive, view, path),
            Some(format!("{} values", values.len())),
            &result,
        );
        result
    }
    fn key_exists(&self, hive: Hive, view: View, path: &str) -> io::Result<bool> {
        fusionpc_win::registry::key_exists(hive, view, path)
    }
}

/// `HKCU\Software\…`, with the 32-bit view said when it is that one.
fn key_path(hive: Hive, view: View, path: &str) -> String {
    let hive = match hive {
        Hive::CurrentUser => "HKCU",
        Hive::LocalMachine => "HKLM",
    };
    match view {
        View::Native => format!("{hive}\\{path}"),
        View::Wow32 => format!("{hive}\\{path} (32-bit view)"),
    }
}

fn value_path(hive: Hive, view: View, path: &str, name: &str) -> String {
    let name = if name.is_empty() { "(default)" } else { name };
    format!("{} \u{b7} {name}", key_path(hive, view, path))
}

/// A value as a person reads it: a number, a text (cut at 200 characters), or its kind and size.
pub fn describe(value: &Value) -> String {
    if let Some(number) = value.as_dword() {
        return number.to_string();
    }
    if let Some(text) = value.as_string() {
        let cut: String = text.chars().take(200).collect();
        return format!("{cut:?}");
    }
    format!("type {} data, {} bytes", value.kind, value.data.len())
}

fn audit_change(action: &str, target: &str, before: Option<String>, result: &io::Result<()>) {
    crate::audit::record(
        crate::audit::Kind::Registry,
        action,
        target,
        before,
        None,
        result.as_ref().map(|_| ()).map_err(ToString::to_string),
    );
}

/// The text of a string value, with `%VARIABLES%` expanded when the value is expandable.
pub fn expanded_string(value: &Value, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let text = value.as_string()?;
    if value.kind == REG_EXPAND_SZ {
        Some(crate::paths::expand_env(&text, env).unwrap_or(text))
    } else {
        Some(text)
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use super::*;

    type Table = BTreeMap<(u8, u8, String), BTreeMap<String, (String, Value)>>;

    /// An in-memory registry. Key paths and value names compare ignoring case, as in Windows.
    #[derive(Default)]
    pub struct FakeRegistry {
        /// (hive, view, lowercase key path) -> (lowercase value name -> (name, value)).
        keys: RefCell<Table>,
        /// Every call that changed something, for tests.
        pub writes: RefCell<Vec<String>>,
        /// The folder `app_data` answers with; none by default.
        pub app_data: RefCell<Option<std::path::PathBuf>>,
    }

    fn id(hive: Hive, view: View) -> (u8, u8) {
        (
            match hive {
                Hive::CurrentUser => 0,
                Hive::LocalMachine => 1,
            },
            match view {
                View::Native => 0,
                View::Wow32 => 1,
            },
        )
    }

    fn norm(path: &str) -> String {
        path.trim_matches('\\').to_lowercase()
    }

    impl FakeRegistry {
        pub fn put(&self, hive: Hive, view: View, path: &str, name: &str, value: Value) {
            let (h, v) = id(hive, view);
            // Make every ancestor key exist, so listing sub-keys works.
            let mut prefix = String::new();
            for part in norm(path).split('\\') {
                if !prefix.is_empty() {
                    prefix.push('\\');
                }
                prefix.push_str(part);
                self.keys
                    .borrow_mut()
                    .entry((h, v, prefix.clone()))
                    .or_default();
            }
            self.keys
                .borrow_mut()
                .entry((h, v, norm(path)))
                .or_default()
                .insert(name.to_lowercase(), (name.to_string(), value));
        }

        pub fn put_string(&self, hive: Hive, view: View, path: &str, name: &str, text: &str) {
            self.put(hive, view, path, name, Value::string(text));
        }

        pub fn has_key(&self, hive: Hive, view: View, path: &str) -> bool {
            let (h, v) = id(hive, view);
            self.keys.borrow().contains_key(&(h, v, norm(path)))
        }
    }

    impl Registry for FakeRegistry {
        fn app_data(&self) -> Option<std::path::PathBuf> {
            self.app_data.borrow().clone()
        }
        fn subkeys(&self, hive: Hive, view: View, path: &str) -> io::Result<Vec<String>> {
            let (h, v) = id(hive, view);
            let base = norm(path);
            let prefix = format!("{base}\\");
            let mut names: Vec<String> = self
                .keys
                .borrow()
                .keys()
                .filter(|(kh, kv, p)| *kh == h && *kv == v && p.starts_with(&prefix))
                .filter_map(|(_, _, p)| p[prefix.len()..].split('\\').next().map(str::to_string))
                .collect();
            names.dedup();
            Ok(names)
        }

        fn values(&self, hive: Hive, view: View, path: &str) -> io::Result<Vec<(String, Value)>> {
            let (h, v) = id(hive, view);
            Ok(self
                .keys
                .borrow()
                .get(&(h, v, norm(path)))
                .map(|values| values.values().cloned().collect())
                .unwrap_or_default())
        }

        fn get(&self, hive: Hive, view: View, path: &str, name: &str) -> io::Result<Option<Value>> {
            let (h, v) = id(hive, view);
            Ok(self
                .keys
                .borrow()
                .get(&(h, v, norm(path)))
                .and_then(|values| values.get(&name.to_lowercase()))
                .map(|(_, value)| value.clone()))
        }

        fn set(
            &self,
            hive: Hive,
            view: View,
            path: &str,
            name: &str,
            value: &Value,
        ) -> io::Result<()> {
            self.writes.borrow_mut().push(format!("set {path} {name}"));
            self.put(hive, view, path, name, value.clone());
            Ok(())
        }

        fn delete_value(&self, hive: Hive, view: View, path: &str, name: &str) -> io::Result<()> {
            self.writes
                .borrow_mut()
                .push(format!("delete value {path} {name}"));
            let (h, v) = id(hive, view);
            if let Some(values) = self.keys.borrow_mut().get_mut(&(h, v, norm(path))) {
                values.remove(&name.to_lowercase());
            }
            Ok(())
        }

        fn delete_key(&self, hive: Hive, view: View, path: &str) -> io::Result<()> {
            self.writes.borrow_mut().push(format!("delete key {path}"));
            let (h, v) = id(hive, view);
            let base = norm(path);
            let prefix = format!("{base}\\");
            self.keys.borrow_mut().retain(|(kh, kv, p), _| {
                !(*kh == h && *kv == v && (*p == base || p.starts_with(&prefix)))
            });
            Ok(())
        }

        fn key_exists(&self, hive: Hive, view: View, path: &str) -> io::Result<bool> {
            Ok(self.has_key(hive, view, path))
        }
    }
}
