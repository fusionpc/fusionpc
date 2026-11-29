//! Reads Windows Management Instrumentation classes through WMI's own COM interface, the way
//! PowerShell's `Get-CimInstance` does underneath, without starting PowerShell.

use std::collections::BTreeMap;
use std::io;

/// One property value, in the few shapes WMI uses. WMI hands 64-bit numbers over as text;
/// [`Value::as_u64`] and [`Value::as_i64`] read them either way.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    List(Vec<Value>),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            Value::Text(text) => text.trim().parse().ok(),
            Value::Bool(b) => Some(i64::from(*b)),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Text(text) => text.trim().parse().ok(),
            other => other.as_i64().and_then(|n| u64::try_from(n).ok()),
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            Value::Int(n) => Some(*n != 0),
            _ => None,
        }
    }

    pub fn as_list(&self) -> &[Value] {
        match self {
            Value::List(items) => items,
            _ => &[],
        }
    }
}

/// One instance: the asked-for properties by name. A property the class does not have is
/// missing; one it has but leaves empty is [`Value::Null`].
pub type Row = BTreeMap<String, Value>;

/// Runs the WQL query `wql` in `namespace` (like `root\cimv2`) and returns `properties` of each
/// instance. Read-only. Slow classes take as long as they do under PowerShell; call this off the
/// UI thread.
pub fn query(namespace: &str, wql: &str, properties: &[&str]) -> io::Result<Vec<Row>> {
    imp::query(namespace, wql, properties)
}

/// Calls the static method `method` of `class` in `namespace` with `inputs` (numbers and
/// switches), and returns its out-parameters (`ReturnValue` among them). Used for Defender's
/// `MSFT_MpPreference.Set`, which is how Windows Security's own switches are changed.
pub fn call(
    namespace: &str,
    class: &str,
    method: &str,
    inputs: &[(&str, Value)],
) -> io::Result<Row> {
    imp::call(namespace, class, method, inputs)
}

/// Changes `property` of every instance `wql` selects in `namespace` to `value` and saves them
/// (WMI's PutInstance, update only). Returns how many were changed.
pub fn update(namespace: &str, wql: &str, property: &str, value: &Value) -> io::Result<usize> {
    imp::update(namespace, wql, property, value)
}

/// A property of `row` as text, or empty.
pub fn text(row: &Row, name: &str) -> String {
    row.get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::{Row, Value};
    use std::io;
    use windows::Win32::{
        CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, IWbemClassObject, IWbemLocator,
        IWbemServices, SAFEARRAY, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
        VARIANT, VariantClear, WbemLocator,
    };
    use windows::core::BSTR;

    // Their headers are not among the features this crate takes.
    const MULTITHREADED: u32 = 0;
    const IN_PROCESS: u32 = 1;
    const AUTHN_WINNT: u32 = 10;
    const AUTHZ_NONE: u32 = 0;
    const AUTHN_LEVEL_CALL: u32 = 3;
    const IMP_LEVEL_IMPERSONATE: u32 = 3;
    const FORWARD_ONLY: i32 = 0x20;
    const RETURN_IMMEDIATELY: i32 = 0x10;
    const INFINITE: i32 = -1;
    const VT_NULL: u16 = 1;
    const VT_I2: u16 = 2;
    const VT_I4: u16 = 3;
    const VT_R4: u16 = 4;
    const VT_R8: u16 = 5;
    const VT_DATE: u16 = 7;
    const VT_BSTR: u16 = 8;
    const VT_BOOL: u16 = 11;
    const VT_I1: u16 = 16;
    const VT_UI1: u16 = 17;
    const VT_UI2: u16 = 18;
    const VT_UI4: u16 = 19;
    const VT_I8: u16 = 20;
    const VT_UI8: u16 = 21;
    const VT_ARRAY: u16 = 0x2000;

    pub(crate) fn connect(namespace: &str) -> io::Result<IWbemServices> {
        // SAFETY: initializes COM for this thread; a second call, or one on a thread already in
        // another mode, only returns a status, and COM works either way.
        let _ = unsafe { CoInitializeEx(None, MULTITHREADED) };
        // SAFETY: WbemLocator is the CLSID of IWbemLocator's class; no outer object.
        let locator: IWbemLocator = unsafe { CoCreateInstance(&WbemLocator, None, IN_PROCESS) }
            .map_err(io::Error::other)?;
        let empty = BSTR::new();
        let mut services: Option<IWbemServices> = None;
        // SAFETY: every string is a valid BSTR; empty ones mean this PC, as the current person.
        // The namespace is written to `services`.
        unsafe {
            locator.ConnectServer(
                &BSTR::from(namespace),
                &empty,
                &empty,
                &empty,
                0,
                &empty,
                None,
                &raw mut services,
            )
        }
        .ok()
        .map_err(io::Error::other)?;
        let services = services.ok_or_else(|| io::Error::other("WMI gave no namespace"))?;
        // SAFETY: `services` is a live proxy. WMI providers need impersonation, which a process
        // that never called CoInitializeSecurity does not give by default.
        unsafe {
            CoSetProxyBlanket(
                &services,
                AUTHN_WINNT,
                AUTHZ_NONE,
                None,
                AUTHN_LEVEL_CALL,
                IMP_LEVEL_IMPERSONATE,
                None,
                0,
            )
        }
        .ok()
        .map_err(io::Error::other)?;
        Ok(services)
    }

    pub fn query(namespace: &str, wql: &str, properties: &[&str]) -> io::Result<Vec<Row>> {
        let services = connect(namespace)?;
        // SAFETY: both strings are valid BSTRs; no context object.
        let found = unsafe {
            services.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(wql),
                FORWARD_ONLY | RETURN_IMMEDIATELY,
                None,
            )
        }
        .map_err(io::Error::other)?;
        let mut rows = Vec::new();
        loop {
            let mut objects: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0_u32;
            // SAFETY: room for the one object asked for; `returned` is writable.
            let code = unsafe { found.Next(INFINITE, 1, objects.as_mut_ptr(), &raw mut returned) };
            if code.is_err() {
                return Err(io::Error::other(windows::core::Error::from_hresult(code)));
            }
            let Some(object) = objects[0].take().filter(|_| returned == 1) else {
                break;
            };
            rows.push(read_row(&object, properties));
        }
        Ok(rows)
    }

    fn variant(value: &Value) -> VARIANT {
        let mut out = VARIANT::default();
        // SAFETY: writes the type tag and the matching member of a fresh VARIANT.
        unsafe {
            let inner = &mut *out.Anonymous.Anonymous;
            match value {
                Value::Bool(b) => {
                    inner.vt = VT_BOOL;
                    inner.Anonymous.boolVal = if *b { -1 } else { 0 };
                }
                Value::Int(n) => {
                    inner.vt = VT_I4;
                    inner.Anonymous.lVal = i32::try_from(*n).unwrap_or(0);
                }
                Value::Text(t) => {
                    inner.vt = VT_BSTR;
                    inner.Anonymous.bstrVal = std::mem::ManuallyDrop::new(BSTR::from(t.as_str()));
                }
                _ => inner.vt = VT_NULL,
            }
        }
        out
    }

    pub fn call(
        namespace: &str,
        class: &str,
        method: &str,
        inputs: &[(&str, Value)],
    ) -> io::Result<Row> {
        let services = connect(namespace)?;
        let class_path = BSTR::from(class);
        let mut definition: Option<IWbemClassObject> = None;
        // SAFETY: the path is a valid BSTR; the class object is written to `definition`.
        unsafe { services.GetObject(&class_path, 0, None, Some(&raw mut definition), None) }
            .ok()
            .map_err(io::Error::other)?;
        let definition = definition.ok_or_else(|| io::Error::other("no such class"))?;
        let name: Vec<u16> = method.encode_utf16().chain(Some(0)).collect();
        let mut signature: Option<IWbemClassObject> = None;
        // SAFETY: the name is zero-terminated; only the in-signature is asked for.
        unsafe {
            definition.GetMethod(
                windows::core::PCWSTR(name.as_ptr()),
                0,
                &raw mut signature,
                std::ptr::null_mut(),
            )
        }
        .ok()
        .map_err(io::Error::other)?;
        let parameters = match signature {
            Some(signature) => {
                let mut instance: Option<IWbemClassObject> = None;
                // SAFETY: the in-signature is a class object; an instance of it holds the
                // arguments, written to `instance`.
                unsafe { signature.SpawnInstance(0, &raw mut instance) }
                    .ok()
                    .map_err(io::Error::other)?;
                Some(instance.ok_or_else(|| io::Error::other("WMI gave no arguments object"))?)
            }
            None => None,
        };
        if let Some(parameters) = &parameters {
            for (key, value) in inputs {
                let wide: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
                let mut v = variant(value);
                // SAFETY: the name is zero-terminated; the VARIANT is valid and cleared after.
                let put = unsafe {
                    parameters.Put(windows::core::PCWSTR(wide.as_ptr()), 0, &raw const v, 0)
                };
                // SAFETY: clears the VARIANT made above, once.
                let _ = unsafe { VariantClear(&raw mut v) };
                put.ok()
                    .map_err(|e| io::Error::other(format!("{key}: {e}")))?;
            }
        }
        let mut out: Option<IWbemClassObject> = None;
        // SAFETY: the class path and method name are valid BSTRs; the arguments object may be absent.
        unsafe {
            services.ExecMethod(
                &class_path,
                &BSTR::from(method),
                0,
                None,
                parameters.as_ref(),
                Some(&raw mut out),
                None,
            )
        }
        .ok()
        .map_err(io::Error::other)?;
        Ok(out
            .map(|o| read_row(&o, &["ReturnValue"]))
            .unwrap_or_default())
    }

    pub fn update(namespace: &str, wql: &str, property: &str, value: &Value) -> io::Result<usize> {
        /// WBEM_FLAG_UPDATE_ONLY: change what exists, never create.
        const UPDATE_ONLY: i32 = 1;
        let services = connect(namespace)?;
        // SAFETY: both strings are valid BSTRs; no context object.
        let found = unsafe {
            services.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(wql),
                FORWARD_ONLY | RETURN_IMMEDIATELY,
                None,
            )
        }
        .map_err(io::Error::other)?;
        let name: Vec<u16> = property.encode_utf16().chain(Some(0)).collect();
        let mut changed = 0;
        loop {
            let mut objects: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0_u32;
            // SAFETY: room for the one object asked for; `returned` is writable.
            let code = unsafe { found.Next(INFINITE, 1, objects.as_mut_ptr(), &raw mut returned) };
            if code.is_err() {
                return Err(io::Error::other(windows::core::Error::from_hresult(code)));
            }
            let Some(object) = objects[0].take().filter(|_| returned == 1) else {
                break;
            };
            let mut v = variant(value);
            // SAFETY: the name is zero-terminated; the VARIANT is valid and cleared after.
            let put =
                unsafe { object.Put(windows::core::PCWSTR(name.as_ptr()), 0, &raw const v, 0) };
            // SAFETY: clears the VARIANT made above, once.
            let _ = unsafe { VariantClear(&raw mut v) };
            put.ok().map_err(io::Error::other)?;
            // SAFETY: the instance came from this namespace; no context or call result wanted.
            unsafe { services.PutInstance(&object, UPDATE_ONLY, None, None) }
                .ok()
                .map_err(io::Error::other)?;
            changed += 1;
        }
        Ok(changed)
    }

    pub(crate) fn read_row(object: &IWbemClassObject, properties: &[&str]) -> Row {
        let mut row = Row::new();
        for name in properties {
            let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            let mut value = VARIANT::default();
            // SAFETY: `wide` is zero-terminated and outlives the call; `value` is writable; the
            // type and flavor are not wanted.
            let code = unsafe {
                object.Get(
                    windows::core::PCWSTR(wide.as_ptr()),
                    0,
                    &raw mut value,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if code.is_ok() {
                row.insert((*name).to_string(), convert(&value));
            }
            // SAFETY: `value` was filled by Get (or is still empty) and is cleared once.
            let _ = unsafe { VariantClear(&raw mut value) };
        }
        row
    }

    fn convert(value: &VARIANT) -> Value {
        // SAFETY: `vt` says which member of the union is set, and only that member is read.
        unsafe {
            let inner = &value.Anonymous.Anonymous;
            let data = &inner.Anonymous;
            match inner.vt {
                VT_NULL | 0 => Value::Null,
                VT_BOOL => Value::Bool(data.boolVal != 0),
                VT_I1 => Value::Int(i64::from(data.cVal)),
                VT_UI1 => Value::Int(i64::from(data.bVal)),
                VT_I2 => Value::Int(i64::from(data.iVal)),
                VT_UI2 => Value::Int(i64::from(data.uiVal)),
                VT_I4 => Value::Int(i64::from(data.lVal)),
                VT_UI4 => Value::Int(i64::from(data.ulVal)),
                VT_I8 => Value::Int(data.llVal),
                VT_UI8 => Value::Text(data.ullVal.to_string()),
                VT_R4 => Value::Float(f64::from(data.fltVal)),
                VT_R8 | VT_DATE => Value::Float(data.dblVal),
                VT_BSTR => Value::Text(String::from_utf16_lossy(&data.bstrVal)),
                kind if kind & VT_ARRAY != 0 => list(data.parray, kind & !VT_ARRAY),
                _ => Value::Null,
            }
        }
    }

    /// The items of a one-dimensional SAFEARRAY of `kind`.
    unsafe fn list(array: *mut SAFEARRAY, kind: u16) -> Value {
        if array.is_null() {
            return Value::List(Vec::new());
        }
        let (mut low, mut high) = (0i32, 0i32);
        // SAFETY: the caller passes the array of a VARIANT that is still alive; the bounds are
        // written to two local integers.
        let bounds = unsafe {
            (
                SafeArrayGetLBound(array, 1, &raw mut low),
                SafeArrayGetUBound(array, 1, &raw mut high),
            )
        };
        if bounds.0.is_err() || bounds.1.is_err() {
            return Value::List(Vec::new());
        }
        let mut items = Vec::new();
        for index in low..=high {
            // SAFETY: `index` is within the bounds just read; each element is copied into a
            // value of the type `kind` names (a BSTR copy is freed when it drops).
            let item = unsafe {
                match kind {
                    VT_BSTR => {
                        let mut text = BSTR::new();
                        SafeArrayGetElement(array, &index, (&raw mut text).cast())
                            .ok()
                            .map(|()| Value::Text(String::from_utf16_lossy(&text)))
                    }
                    VT_I4 | VT_UI4 => {
                        let mut n = 0_i32;
                        SafeArrayGetElement(array, &index, (&raw mut n).cast())
                            .ok()
                            .map(|()| {
                                Value::Int(if kind == VT_UI4 {
                                    i64::from(n as u32)
                                } else {
                                    i64::from(n)
                                })
                            })
                    }
                    VT_I2 | VT_UI2 => {
                        let mut n = 0_i16;
                        SafeArrayGetElement(array, &index, (&raw mut n).cast())
                            .ok()
                            .map(|()| {
                                Value::Int(if kind == VT_UI2 {
                                    i64::from(n as u16)
                                } else {
                                    i64::from(n)
                                })
                            })
                    }
                    VT_UI1 => {
                        let mut n = 0_u8;
                        SafeArrayGetElement(array, &index, (&raw mut n).cast())
                            .ok()
                            .map(|()| Value::Int(i64::from(n)))
                    }
                    VT_BOOL => {
                        let mut b = 0_i16;
                        SafeArrayGetElement(array, &index, (&raw mut b).cast())
                            .ok()
                            .map(|()| Value::Bool(b != 0))
                    }
                    _ => Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                        -1,
                    ))),
                }
            };
            items.push(item.unwrap_or(Value::Null));
        }
        Value::List(items)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Row;
    use std::io;

    pub fn query(_: &str, _: &str, _: &[&str]) -> io::Result<Vec<Row>> {
        Err(io::Error::other("WMI exists only on Windows"))
    }

    pub fn call(_: &str, _: &str, _: &str, _: &[(&str, super::Value)]) -> io::Result<Row> {
        Err(io::Error::other("WMI exists only on Windows"))
    }

    pub fn update(_: &str, _: &str, _: &str, _: &super::Value) -> io::Result<usize> {
        Err(io::Error::other("WMI exists only on Windows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_come_as_numbers_or_text() {
        assert_eq!(
            Value::Text(" 18446744073709551615".into()).as_u64(),
            Some(u64::MAX)
        );
        assert_eq!(Value::Int(-3).as_u64(), None);
        assert_eq!(Value::Int(7).as_i64(), Some(7));
        assert_eq!(Value::Bool(true).as_i64(), Some(1));
        assert_eq!(Value::Null.as_bool(), None);
        assert!(Value::Null.as_list().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn the_operating_system_answers() {
        let rows = query(
            "root\\cimv2",
            "SELECT Caption, BuildNumber FROM Win32_OperatingSystem",
            &["Caption", "BuildNumber"],
        )
        .expect("WMI answers");
        assert_eq!(rows.len(), 1);
        assert!(text(&rows[0], "Caption").contains("Windows"), "{rows:?}");
        assert!(rows[0]["BuildNumber"].as_u64().is_some_and(|b| b > 10_000));
    }
}
