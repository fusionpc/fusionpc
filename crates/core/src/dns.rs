//! Safer DNS: point the PC's network adapters at a public resolver that answers encrypted (DNS
//! over HTTPS), or back at the network's own. What each adapter had before the first change is
//! saved in `dns-undo.json`, so "Automatic" puts back exactly that (usually: from the network).
//! Changes run as FusionPC's own `dns` action ([`crate::builtin`]), through the IP Helper API.

use std::io;
use std::path::{Path, PathBuf};

use fusionpc_win::dns::Servers;
use serde::{Deserialize, Serialize};

/// A public resolver Windows knows the encrypted address of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub ipv4: &'static str,
    pub ipv6: &'static str,
}

pub const PROVIDERS: &[Provider] = &[
    Provider {
        id: "cloudflare",
        name: "Cloudflare (1.1.1.1)",
        description: "Fast, and keeps no logs of who asked what beyond a day.",
        ipv4: "1.1.1.1,1.0.0.1",
        ipv6: "2606:4700:4700::1111,2606:4700:4700::1001",
    },
    Provider {
        id: "quad9",
        name: "Quad9 (9.9.9.9)",
        description: "Blocks sites known to spread malware or phishing; run by a Swiss non-profit.",
        ipv4: "9.9.9.9,149.112.112.112",
        ipv6: "2620:fe::fe,2620:fe::9",
    },
    Provider {
        id: "google",
        name: "Google (8.8.8.8)",
        description: "Google's public resolver.",
        ipv4: "8.8.8.8,8.8.4.4",
        ipv6: "2001:4860:4860::8888,2001:4860:4860::8844",
    },
];

pub fn find(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// What the adapters use now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Current {
    /// The network's own servers (set by the router), on every adapter.
    Automatic,
    Provider(&'static Provider),
    /// Servers set by hand that are not one of the providers, or different per adapter.
    Other(String),
}

/// Which provider a set of servers is, if any (the IPv4 servers decide).
pub fn provider_of(servers: &Servers) -> Option<&'static Provider> {
    let first = servers.ipv4.split(',').next().unwrap_or("").trim();
    PROVIDERS
        .iter()
        .find(|p| !first.is_empty() && p.ipv4.split(',').any(|ip| ip == first))
}

/// What the adapters' servers amount to.
pub fn current_of(all: &[Servers]) -> Current {
    if all.iter().all(|s| s.ipv4.is_empty() && s.ipv6.is_empty()) {
        return Current::Automatic;
    }
    let providers: Vec<Option<&Provider>> = all.iter().map(provider_of).collect();
    match providers.first() {
        Some(Some(p)) if providers.iter().all(|q| q.map(|q| q.id) == Some(p.id)) => {
            Current::Provider(p)
        }
        _ => Current::Other(
            all.iter()
                .map(|s| s.ipv4.clone())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("; "),
        ),
    }
}

/// The adapters DNS is set on: Ethernet and Wi-Fi that are connected.
fn targets() -> io::Result<Vec<fusionpc_win::dns::Adapter>> {
    Ok(fusionpc_win::dns::adapters()?
        .into_iter()
        .filter(|a| a.up && a.physical)
        .collect())
}

/// Reads what the connected adapters use. Read-only.
pub fn current(env: &dyn Fn(&str) -> Option<String>) -> io::Result<Current> {
    crate::builtin::require_real_windows(env)?;
    let servers: io::Result<Vec<Servers>> = targets()?
        .iter()
        .map(|a| fusionpc_win::dns::servers(&a.id))
        .collect();
    Ok(current_of(&servers?))
}

// ----- undo -----

#[derive(Debug, Default, Serialize, Deserialize)]
struct Undo {
    /// Each adapter's id and what it had before FusionPC first changed it.
    adapters: Vec<(String, Servers)>,
}

/// `%APPDATA%\FusionPC\dns-undo.json`.
pub fn undo_path(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    Some(
        PathBuf::from(env("APPDATA")?)
            .join("FusionPC")
            .join("dns-undo.json"),
    )
}

fn load(path: &Path) -> Undo {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(path: &Path, undo: &Undo) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(
        path,
        serde_json::to_string_pretty(undo).map_err(io::Error::other)?,
    )
}

/// Removes the encryption settings Windows kept for the providers' addresses on an adapter, as
/// Windows Settings does when the servers are set back to automatic. Other addresses are left.
fn forget_encryption(adapter: &str) {
    use fusionpc_win::registry::{Hive, View};
    let base = format!(
        r"SYSTEM\CurrentControlSet\Services\Dnscache\InterfaceSpecificParameters\{}\DohInterfaceSettings",
        adapter.to_lowercase()
    );
    for family in ["Doh", "Doh6"] {
        let key = format!(r"{base}\{family}");
        let Ok(addresses) = fusionpc_win::registry::subkeys(Hive::LocalMachine, View::Native, &key)
        else {
            continue;
        };
        for address in addresses {
            let ours = PROVIDERS.iter().any(|p| {
                p.ipv4
                    .split(',')
                    .chain(p.ipv6.split(','))
                    .any(|ip| ip.eq_ignore_ascii_case(&address))
            });
            if ours {
                let _ = fusionpc_win::registry::delete_key(
                    Hive::LocalMachine,
                    View::Native,
                    &format!(r"{key}\{address}"),
                );
            }
        }
    }
}

/// Whether `args` is a `dns use <provider>` or `dns automatic` action.
pub fn allowed(args: &[&str]) -> bool {
    match args {
        ["dns", "use", id] => find(id).is_some(),
        ["dns", "automatic"] => true,
        _ => false,
    }
}

/// Does an allowed action. `undo` is where the earlier servers are kept.
pub fn perform(args: &[&str], undo: &Path) -> io::Result<String> {
    let adapters = targets()?;
    if adapters.is_empty() {
        return Err(io::Error::other("no connected network adapter"));
    }
    match args {
        ["dns", "use", id] => {
            let provider = find(id)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unknown provider"))?;
            let mut saved = load(undo);
            for adapter in &adapters {
                if !saved.adapters.iter().any(|(a, _)| *a == adapter.id) {
                    saved
                        .adapters
                        .push((adapter.id.clone(), fusionpc_win::dns::servers(&adapter.id)?));
                }
            }
            save(undo, &saved)?;
            let servers = Servers {
                ipv4: provider.ipv4.into(),
                ipv6: provider.ipv6.into(),
            };
            for adapter in &adapters {
                fusionpc_win::dns::set_servers(&adapter.id, &servers, true)?;
            }
            Ok(format!(
                "{} on {} adapter(s), encrypted",
                provider.name,
                adapters.len()
            ))
        }
        ["dns", "automatic"] => {
            let saved = load(undo);
            for adapter in &adapters {
                let before = saved
                    .adapters
                    .iter()
                    .find(|(a, _)| *a == adapter.id)
                    .map(|(_, s)| s.clone())
                    .unwrap_or_default();
                // Servers the person had set before FusionPC go back as they were, unencrypted.
                fusionpc_win::dns::set_servers(&adapter.id, &before, false)?;
            }
            for adapter in &adapters {
                forget_encryption(&adapter.id);
            }
            let _ = save(undo, &Undo::default());
            Ok("back to what it was".into())
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a dns action",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn servers(ipv4: &str) -> Servers {
        Servers {
            ipv4: ipv4.into(),
            ipv6: String::new(),
        }
    }

    #[test]
    fn the_adapters_servers_say_which_provider_is_in_use() {
        assert_eq!(current_of(&[servers(""), servers("")]), Current::Automatic);
        assert_eq!(
            current_of(&[servers("9.9.9.9,149.112.112.112")]),
            Current::Provider(find("quad9").expect("listed"))
        );
        assert!(matches!(
            current_of(&[servers("1.1.1.1"), servers("8.8.8.8")]),
            Current::Other(_)
        ));
        assert!(matches!(
            current_of(&[servers("192.168.1.1")]),
            Current::Other(_)
        ));
    }

    #[test]
    fn only_listed_providers_and_automatic_are_allowed() {
        assert!(allowed(&["dns", "use", "cloudflare"]));
        assert!(allowed(&["dns", "automatic"]));
        assert!(!allowed(&["dns", "use", "8.8.8.8"]));
        assert!(!allowed(&["dns", "use"]));
    }
}
