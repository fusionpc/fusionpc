//! The DNS servers of each network adapter, through the IP Helper API (`GetAdaptersAddresses`,
//! `GetInterfaceDnsSettings`, `SetInterfaceDnsSettings`): what the network settings page and
//! `netsh interface ip set dns` change. Encryption (DNS over HTTPS) is switched on per server with
//! Windows' own templates, which Windows ships for the well-known public resolvers.

use std::io;

/// A network adapter that carries traffic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    /// The interface's id, like `{4D36E972-...}`.
    pub id: String,
    /// The name Windows shows, like `Ethernet` or `Wi-Fi`.
    pub name: String,
    pub up: bool,
    /// Ethernet or Wi-Fi (not loopback, tunnels or the like).
    pub physical: bool,
}

/// The servers set by hand on an adapter, comma-separated; empty means "from the network" (DHCP).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Servers {
    pub ipv4: String,
    pub ipv6: String,
}

pub fn adapters() -> io::Result<Vec<Adapter>> {
    imp::adapters()
}

pub fn servers(adapter: &str) -> io::Result<Servers> {
    imp::servers(adapter)
}

/// Sets the adapter's servers (empty: back to the network's), with DNS over HTTPS when `encrypt`
/// (falling back to plain DNS if a server does not answer encrypted, so names never stop working).
pub fn set_servers(adapter: &str, servers: &Servers, encrypt: bool) -> io::Result<()> {
    imp::set(adapter, servers, encrypt)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::{Adapter, Servers};
    use std::io;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        DNS_DOH_SERVER_SETTINGS, DNS_DOH_SERVER_SETTINGS_ENABLE_AUTO,
        DNS_DOH_SERVER_SETTINGS_FALLBACK_TO_UDP, DNS_INTERFACE_SETTINGS,
        DNS_INTERFACE_SETTINGS_VERSION1, DNS_INTERFACE_SETTINGS_VERSION3, DNS_INTERFACE_SETTINGS3,
        DNS_SERVER_PROPERTY, DNS_SERVER_PROPERTY_TYPES, DNS_SERVER_PROPERTY_VERSION1,
        DNS_SETTING_DOH, DNS_SETTING_IPV6, DNS_SETTING_NAMESERVER, DnsServerDohProperty,
        FreeInterfaceDnsSettings, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, GetInterfaceDnsSettings,
        IP_ADAPTER_ADDRESSES_LH, SetInterfaceDnsSettings,
    };
    use windows_sys::core::GUID;

    const AF_UNSPEC: u32 = 0;
    const IF_TYPE_ETHERNET: u32 = 6;
    const IF_TYPE_WIFI: u32 = 71;
    const OPER_UP: i32 = 1;

    fn guid(text: &str) -> io::Result<GUID> {
        windows_core::GUID::try_from(text.trim().trim_matches(['{', '}']))
            .map(|g| GUID {
                data1: g.data1,
                data2: g.data2,
                data3: g.data3,
                data4: g.data4,
            })
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{text} is not an adapter id"),
                )
            })
    }

    fn check(code: u32) -> io::Result<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code as i32))
        }
    }

    /// A zero-terminated UTF-16 string, or empty.
    unsafe fn wide_text(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0;
        // SAFETY: the caller passes a zero-terminated string from Windows.
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` characters were just read.
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
    }

    pub fn adapters() -> io::Result<Vec<Adapter>> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size = 16 * 1024_u32;
        let mut buffer: Vec<u64> = Vec::new();
        for _ in 0..4 {
            buffer = vec![0; size as usize / 8 + 1];
            // SAFETY: the buffer holds `size` bytes, 8-byte aligned; `size` is writable.
            let code = unsafe {
                GetAdaptersAddresses(
                    AF_UNSPEC,
                    flags,
                    std::ptr::null(),
                    buffer.as_mut_ptr().cast(),
                    &raw mut size,
                )
            };
            match code {
                0 => break,
                111 => continue, // ERROR_BUFFER_OVERFLOW: `size` now says how much is needed.
                other => return Err(io::Error::from_raw_os_error(other as i32)),
            }
        }
        let mut list = Vec::new();
        let mut node = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !node.is_null() {
            // SAFETY: a node of the list Windows wrote into `buffer`, which is still alive.
            let adapter = unsafe { &*node };
            // SAFETY: AdapterName is a zero-terminated ANSI string inside the buffer.
            let id = unsafe { std::ffi::CStr::from_ptr(adapter.AdapterName.cast()) }
                .to_string_lossy()
                .into_owned();
            list.push(Adapter {
                id,
                // SAFETY: FriendlyName is a zero-terminated string inside the buffer.
                name: unsafe { wide_text(adapter.FriendlyName) },
                up: adapter.OperStatus == OPER_UP,
                physical: matches!(adapter.IfType, IF_TYPE_ETHERNET | IF_TYPE_WIFI),
            });
            node = adapter.Next;
        }
        Ok(list)
    }

    fn read(adapter: GUID, ipv6: bool) -> io::Result<String> {
        let mut settings = DNS_INTERFACE_SETTINGS {
            Version: DNS_INTERFACE_SETTINGS_VERSION1,
            Flags: if ipv6 { u64::from(DNS_SETTING_IPV6) } else { 0 },
            ..DNS_INTERFACE_SETTINGS::default()
        };
        // SAFETY: a valid interface id; Windows fills the structure, freed below.
        check(unsafe { GetInterfaceDnsSettings(adapter, &raw mut settings) })?;
        // SAFETY: NameServer is Windows' zero-terminated string, read before it is freed.
        let servers = unsafe { wide_text(settings.NameServer) };
        // SAFETY: frees what GetInterfaceDnsSettings allocated, once.
        unsafe { FreeInterfaceDnsSettings(&raw mut settings) };
        Ok(servers.replace(' ', ",").trim_matches(',').to_string())
    }

    pub fn servers(adapter: &str) -> io::Result<Servers> {
        let id = guid(adapter)?;
        Ok(Servers {
            ipv4: read(id, false)?,
            ipv6: read(id, true)?,
        })
    }

    fn write(adapter: GUID, servers: &str, ipv6: bool, encrypt: bool) -> io::Result<()> {
        let list: Vec<&str> = servers
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let mut text: Vec<u16> = list.join(",").encode_utf16().chain(Some(0)).collect();
        let encrypt = encrypt && !list.is_empty();
        let mut doh: Vec<DNS_DOH_SERVER_SETTINGS> = list
            .iter()
            .map(|_| DNS_DOH_SERVER_SETTINGS {
                Template: std::ptr::null_mut(),
                Flags: u64::from(
                    DNS_DOH_SERVER_SETTINGS_ENABLE_AUTO | DNS_DOH_SERVER_SETTINGS_FALLBACK_TO_UDP,
                ),
            })
            .collect();
        let mut properties: Vec<DNS_SERVER_PROPERTY> = doh
            .iter_mut()
            .enumerate()
            .map(|(index, setting)| DNS_SERVER_PROPERTY {
                Version: DNS_SERVER_PROPERTY_VERSION1,
                ServerIndex: index as u32,
                Type: DnsServerDohProperty,
                Property: DNS_SERVER_PROPERTY_TYPES {
                    DohSettings: setting,
                },
            })
            .collect();
        let mut flags = u64::from(DNS_SETTING_NAMESERVER);
        if ipv6 {
            flags |= u64::from(DNS_SETTING_IPV6);
        }
        if encrypt {
            flags |= u64::from(DNS_SETTING_DOH);
        }
        let settings = DNS_INTERFACE_SETTINGS3 {
            Version: DNS_INTERFACE_SETTINGS_VERSION3,
            Flags: flags,
            NameServer: text.as_mut_ptr(),
            cServerProperties: if encrypt { properties.len() as u32 } else { 0 },
            ServerProperties: if encrypt {
                properties.as_mut_ptr()
            } else {
                std::ptr::null_mut()
            },
            ..DNS_INTERFACE_SETTINGS3::default()
        };
        // SAFETY: a version-3 structure passed where the version field says which it is; every
        // pointer in it points into the vectors above, which outlive the call.
        check(unsafe { SetInterfaceDnsSettings(adapter, (&raw const settings).cast()) })
    }

    pub fn set(adapter: &str, servers: &Servers, encrypt: bool) -> io::Result<()> {
        let id = guid(adapter)?;
        write(id, &servers.ipv4, false, encrypt)?;
        write(id, &servers.ipv6, true, encrypt)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{Adapter, Servers};
    use std::io;

    fn none<T>() -> io::Result<T> {
        Err(io::Error::other("only on Windows"))
    }
    pub fn adapters() -> io::Result<Vec<Adapter>> {
        none()
    }
    pub fn servers(_: &str) -> io::Result<Servers> {
        none()
    }
    pub fn set(_: &str, _: &Servers, _: bool) -> io::Result<()> {
        none()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn this_pcs_adapters_and_their_servers_are_read() {
        let list = adapters().expect("lists");
        let up: Vec<&Adapter> = list.iter().filter(|a| a.up && a.physical).collect();
        assert!(!up.is_empty(), "{list:?}");
        assert!(servers(&up[0].id).is_ok());
    }
}
