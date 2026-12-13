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

// ----- speed test -----

/// The name every resolver is asked for: one every resolver has ready, so the time measured is
/// the trip to the resolver and back, not its own lookups.
pub const TEST_NAME: &str = "www.microsoft.com";
/// How many times each resolver is asked; the middle time counts.
pub const TRIES: usize = 3;
/// How long one question waits for its answer.
pub const WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Sends one question to a resolver and returns its reply.
pub type Ask = dyn Fn(std::net::SocketAddr, &[u8]) -> io::Result<Vec<u8>>;

/// One resolver's time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timing {
    /// "Now (192.168.1.1)" for what the PC asks today, or the provider's name.
    pub name: String,
    pub server: std::net::IpAddr,
    /// The middle of the answered tries, in milliseconds; `None` when none was answered.
    pub ms: Option<u32>,
}

/// A standard DNS question (RFC 1035) for `name`'s IPv4 address, asking the resolver to look it
/// up if it has to.
pub fn question(id: u16, name: &str) -> Vec<u8> {
    let mut packet = Vec::with_capacity(18 + name.len());
    packet.extend(id.to_be_bytes());
    packet.extend([0x01, 0x00]); // a question, recursion wanted
    packet.extend([0, 1, 0, 0, 0, 0, 0, 0]); // one question, nothing else
    for label in name.split('.').filter(|l| !l.is_empty()) {
        let bytes = label.as_bytes();
        let len = u8::try_from(bytes.len().min(63)).unwrap_or(63);
        packet.push(len);
        packet.extend(bytes.iter().take(usize::from(len)));
    }
    packet.push(0);
    packet.extend([0, 1, 0, 1]); // type A, class IN
    packet
}

/// Whether `reply` answers the question with this `id` (an answer, not a failure).
pub fn answers(reply: &[u8], id: u16) -> bool {
    reply.len() >= 12
        && reply.get(..2) == Some(&id.to_be_bytes()[..])
        && reply.get(2).is_some_and(|b| b & 0x80 != 0)
        && reply.get(3).is_some_and(|b| b & 0x0F == 0)
}

/// Times `server` with `ask` (send a question, return the reply). Read-only.
pub fn time_server(server: std::net::SocketAddr, ask: &Ask, first_id: u16) -> Option<u32> {
    let mut times: Vec<u32> = Vec::new();
    for try_number in 0..TRIES {
        let id = first_id.wrapping_add(u16::try_from(try_number).unwrap_or(0));
        let packet = question(id, TEST_NAME);
        let started = std::time::Instant::now();
        if let Ok(reply) = ask(server, &packet)
            && answers(&reply, id)
        {
            times.push(u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX));
        }
    }
    times.sort_unstable();
    times.get(times.len() / 2).copied()
}

/// Times what the PC asks now (its first server) and each provider's first IPv4 server, the
/// first left out when it is one of those. Sends a few lookups to each; changes nothing.
pub fn speed_test(now: &[std::net::SocketAddr], ask: &Ask, first_id: u16) -> Vec<Timing> {
    let mut providers: Vec<(String, std::net::SocketAddr)> = Vec::new();
    for provider in PROVIDERS {
        if let Some(Ok(ip)) = provider
            .ipv4
            .split(',')
            .next()
            .map(str::parse::<std::net::IpAddr>)
        {
            providers.push((provider.name.to_string(), std::net::SocketAddr::new(ip, 53)));
        }
    }
    let mut list: Vec<(String, std::net::SocketAddr)> = Vec::new();
    if let Some(server) = now.first()
        && !providers.iter().any(|(_, asked)| asked == server)
    {
        let shown = match server {
            std::net::SocketAddr::V6(v6) if v6.scope_id() != 0 => {
                format!("{}%{}", v6.ip(), v6.scope_id())
            }
            other => other.ip().to_string(),
        };
        list.push((format!("Now ({shown})"), *server));
    }
    list.extend(providers);
    list.into_iter()
        .enumerate()
        .map(|(n, (name, server))| Timing {
            ms: time_server(
                server,
                ask,
                first_id.wrapping_add(u16::try_from(n * TRIES).unwrap_or(0)),
            ),
            name,
            server: server.ip(),
        })
        .collect()
}

/// Asks over the network: one UDP question to port 53, waiting [`WAIT`] for the reply with the
/// same id (anything else that arrives is passed over).
pub fn ask_udp(server: std::net::SocketAddr, packet: &[u8]) -> io::Result<Vec<u8>> {
    let local = if server.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = std::net::UdpSocket::bind(local)?;
    socket.send_to(packet, server)?;
    let deadline = std::time::Instant::now() + WAIT;
    let mut buffer = [0_u8; 512];
    wait_for_reply(
        server,
        packet,
        deadline,
        &std::time::Instant::now,
        &mut |left| {
            socket.set_read_timeout(Some(left))?;
            let (size, from) = socket.recv_from(&mut buffer)?;
            Ok((buffer.get(..size).unwrap_or_default().to_vec(), from))
        },
    )
}

/// Receives until the reply from `server` to `packet` comes, each wait no longer than what is
/// left before `deadline`; a reply after it does not count.
fn wait_for_reply(
    server: std::net::SocketAddr,
    packet: &[u8],
    deadline: std::time::Instant,
    now: &dyn Fn() -> std::time::Instant,
    receive: &mut dyn FnMut(std::time::Duration) -> io::Result<(Vec<u8>, std::net::SocketAddr)>,
) -> io::Result<Vec<u8>> {
    loop {
        let left = deadline.saturating_duration_since(now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let (reply, from) = receive(left)?;
        if now() > deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if from == server && reply.get(..2) == packet.get(..2) {
            return Ok(reply);
        }
    }
}

/// The test on this PC: its servers now, then each provider, over the network.
pub fn speed_test_here() -> io::Result<Vec<Timing>> {
    let now = fusionpc_win::dns::in_use()?;
    let first_id = u16::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos() & 0xFFFF),
    )
    .unwrap_or(0);
    Ok(speed_test(&now, &ask_udp, first_id))
}

/// One line for the results: "Cloudflare (1.1.1.1) 9 ms · Quad9 (9.9.9.9) 21 ms", fastest first,
/// those that did not answer last.
pub fn speed_line(timings: &[Timing]) -> String {
    let mut sorted: Vec<&Timing> = timings.iter().collect();
    sorted.sort_by_key(|t| t.ms.unwrap_or(u32::MAX));
    sorted
        .iter()
        .map(|t| match t.ms {
            Some(ms) => format!("{} {ms} ms", t.name),
            None => format!("{} no answer", t.name),
        })
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// What the results mean, under the line.
pub const SPEED_NOTE: &str = "Plain lookups timed from this PC, the middle of three. Encrypted lookups add a little at the start. No answer can mean this network only lets its own DNS through.";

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

    /// A resolver that answers every question (the reply is the question with "answer" set).
    fn answering(_: std::net::SocketAddr, packet: &[u8]) -> io::Result<Vec<u8>> {
        let mut reply = packet.to_vec();
        reply[2] |= 0x80;
        Ok(reply)
    }

    #[test]
    fn the_question_is_a_standard_dns_query() {
        let q = question(0x1234, "www.microsoft.com");
        let mut want = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 3];
        want.extend(b"www");
        want.push(9);
        want.extend(b"microsoft");
        want.push(3);
        want.extend(b"com");
        want.extend([0, 0, 1, 0, 1]);
        assert_eq!(q, want);
    }

    #[test]
    fn only_a_real_answer_to_this_question_counts() {
        let q = question(7, TEST_NAME);
        let reply = answering(std::net::SocketAddr::from(([1, 1, 1, 1], 53)), &q).expect("reply");
        assert!(answers(&reply, 7));
        assert!(!answers(&reply, 8), "another question's id");
        assert!(!answers(&q, 7), "a question is not an answer");
        let mut failed = reply.clone();
        failed[3] |= 2; // "server failure"
        assert!(!answers(&failed, 7));
        assert!(!answers(&reply[..5], 7), "cut short");
    }

    #[test]
    fn each_resolver_is_timed_and_what_the_pc_uses_now_comes_first_unless_it_is_a_provider() {
        let router: std::net::SocketAddr = "192.168.1.1:53".parse().expect("ip");
        let silent = |_: std::net::SocketAddr, _: &[u8]| -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::TimedOut.into())
        };
        let timed = speed_test(&[router], &answering, 100);
        let names: Vec<&str> = timed.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Now (192.168.1.1)",
                "Cloudflare (1.1.1.1)",
                "Quad9 (9.9.9.9)",
                "Google (8.8.8.8)"
            ]
        );
        assert!(timed.iter().all(|t| t.ms.is_some()));
        let on_quad9 = speed_test(&["9.9.9.9:53".parse().expect("ip")], &answering, 1);
        assert_eq!(on_quad9.len(), PROVIDERS.len());
        // Another address of a provider is not the one timed, so it is timed on its own.
        for other in ["1.0.0.1:53", "[2606:4700:4700::1111]:53"] {
            let timed = speed_test(&[other.parse().expect("ip")], &answering, 1);
            assert_eq!(timed.len(), PROVIDERS.len() + 1, "{other}");
        }
        // A link-local server is asked with its scope, and shown with it.
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = std::rc::Rc::clone(&asked);
        let recording = move |to: std::net::SocketAddr, packet: &[u8]| {
            log.borrow_mut().push(to);
            answering(to, packet)
        };
        let scoped: std::net::SocketAddr = "[fe80::1%12]:53".parse().expect("ip");
        let timed = speed_test(&[scoped], &recording, 1);
        assert_eq!(timed[0].name, "Now (fe80::1%12)");
        assert_eq!(asked.borrow()[0], scoped);
        assert!(
            speed_test(&[router], &silent, 1)
                .iter()
                .all(|t| t.ms.is_none())
        );
        // Ids wrap round instead of overflowing.
        assert!(
            speed_test(&[], &answering, u16::MAX)
                .iter()
                .all(|t| t.ms.is_some())
        );
    }

    #[test]
    fn each_wait_ends_at_the_deadline_and_a_late_reply_does_not_count() {
        use std::cell::Cell;
        use std::time::{Duration, Instant};
        let server: std::net::SocketAddr = "9.9.9.9:53".parse().expect("ip");
        let packet = question(42, TEST_NAME);
        let mut right = packet.clone();
        right[2] |= 0x80;
        let mut wrong = right.clone();
        wrong[1] ^= 1;
        let start = Instant::now();
        let deadline = start + WAIT;
        // Replies arrive at these times after the question; each wait asked for is noted.
        let run = |arrivals: &[(u64, Vec<u8>)]| {
            let clock = Cell::new(start);
            let waits = std::cell::RefCell::new(Vec::new());
            let mut next = arrivals.iter();
            let result = wait_for_reply(server, &packet, deadline, &|| clock.get(), &mut |left| {
                waits.borrow_mut().push(left);
                let (at, reply) = next.next().ok_or(io::ErrorKind::TimedOut)?;
                clock.set(start + Duration::from_millis(*at));
                Ok((reply.clone(), server))
            });
            (result, waits.into_inner())
        };
        let (late, waits) = run(&[(1500, wrong.clone()), (2500, right.clone())]);
        assert!(late.is_err(), "a reply after two seconds is too late");
        assert_eq!(waits, [WAIT, Duration::from_millis(500)]);
        let (timely, _) = run(&[(1500, wrong), (1900, right.clone())]);
        assert_eq!(timely.expect("answered"), right);
    }

    #[test]
    fn the_line_puts_the_fastest_first_and_the_silent_last() {
        let ip: std::net::IpAddr = "1.1.1.1".parse().expect("ip");
        let t = |name: &str, ms: Option<u32>| Timing {
            name: name.into(),
            server: ip,
            ms,
        };
        assert_eq!(
            speed_line(&[t("A", None), t("B", Some(30)), t("C", Some(9))]),
            "C 9 ms \u{b7} B 30 ms \u{b7} A no answer"
        );
    }
}
