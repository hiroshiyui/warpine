// SPDX-License-Identifier: GPL-3.0-or-later
//
//! TCP/IP's host and network databases and the resolver (TCP32DLL;
//! Warpine's own ordinals, ADR-0123), after OS/2 TCP/IP 4.0's `netdb.h` /
//! `resolv.h` and BIND 4's resolver they follow:
//!
//! - `sethostent` / `gethostent` / `endhostent` walk the host's
//!   `/etc/hosts`, `setnetent` / `getnetent` / `endnetent`,
//!   `getnetbyname` / `getnetbyaddr` its `/etc/networks` — the host's
//!   databases, unless the program's `%ETC%` directory has its own
//!   `HOSTS` / `NETWORKS` file, as OS/2 TCP/IP keeps them there; then that
//!   file is read instead (`%ETC%\SERVICES` likewise for the services).
//!   `gethostbyname` / `gethostbyaddr` look in `%ETC%\HOSTS` first, then
//!   ask the host's resolver. Hosts files keep their IPv6 entries, and the
//!   host's resolver gives every address (ADR-0181); `hostent`'s callers
//!   take the IPv4 ones.
//! - `res_mkquery` builds a standard query (RFC 1035 §4.1); `res_send`
//!   sends a message over UDP to the host's name servers (`/etc/resolv.conf`,
//!   IPv4 or IPv6, each in its own family, port 53, two rounds, five
//!   seconds each) and returns the answer; an
//!   answer cut short (TC, RFC 1035 §4.1.1) is asked again over TCP
//!   (§4.2.2), up to 65535 bytes;
//!   `res_query`, `res_search` (the search list for a name without a dot)
//!   and `res_querydomain` build, send and check the answer, setting
//!   `h_errno`. `res_init` reads nothing ahead of time: every call reads
//!   `/etc/resolv.conf` again.
//!
//! The parsers here are pure and bounded; everything read is treated as
//! untrusted.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

use super::inet_names::{pack_name, parse_inet_network};

/// Most bytes of a host database file read.
pub const MAX_DB_FILE: usize = 256 * 1024;
/// Most entries kept from one file.
pub const MAX_DB_ENTRIES: usize = 4096;
/// Longest name kept.
pub const MAX_DB_NAME: usize = 255;
/// Largest DNS message over UDP (RFC 1035 §2.3.4).
pub const MAX_UDP_MESSAGE: usize = 512;
/// Largest DNS message over TCP: its two-byte length prefix (§4.2.2).
pub const MAX_TCP_MESSAGE: usize = u16::MAX as usize;
/// The most name servers and search domains used.
const MAX_SERVERS: usize = 3;
const MAX_SEARCH: usize = 6;
/// The DNS port, the wait per server and the rounds over the servers.
const DNS_PORT: u16 = 53;
const SERVER_WAIT: Duration = Duration::from_secs(5);
const ROUNDS: usize = 2;
/// Header fields (RFC 1035 §4.1.1).
const HEADER_LEN: usize = 12;
const FLAG_RD: u16 = 0x0100;
/// TC, "truncated": in the header's third byte.
const FLAG_TC_BYTE2: u8 = 0x02;
const RCODE_MASK: u8 = 0x0F;
pub const RCODE_SERVFAIL: u8 = 2;
pub const RCODE_NXDOMAIN: u8 = 3;
/// `res_mkquery`'s only op Warpine builds.
pub const QUERY: u32 = 0;

/// The lines of `text` without comments, split into fields.
fn fields(text: &[u8]) -> impl Iterator<Item = Vec<&[u8]>> {
    let text = &text[..text.len().min(MAX_DB_FILE)];
    text.split(|&b| b == b'\n').filter_map(|line| {
        let line = line.split(|&b| b == b'#').next().unwrap_or(&[]);
        let f: Vec<&[u8]> = line.split(|b| b.is_ascii_whitespace()).filter(|f| !f.is_empty()).collect();
        (!f.is_empty()).then_some(f)
    })
}

fn name_of(field: &[u8]) -> Option<String> {
    (field.len() <= MAX_DB_NAME && field.iter().all(|b| b.is_ascii_graphic()))
        .then(|| String::from_utf8_lossy(field).into_owned())
}

/// A hosts file's entries, IPv4 and IPv6 (ADR-0181), with all their
/// names: the official name first, then the aliases.
pub fn parse_hosts_entries(text: &[u8]) -> Vec<(Vec<String>, IpAddr)> {
    fields(text).filter_map(|f| {
        let ip: IpAddr = std::str::from_utf8(f[0]).ok()?.parse().ok()?;
        let names: Vec<String> = f[1..].iter().filter_map(|n| name_of(n)).collect();
        (!names.is_empty()).then_some((names, ip))
    }).take(MAX_DB_ENTRIES).collect()
}

/// `/etc/hosts`'s IPv4 entries (`gethostent`), each its address and first name.
pub fn parse_hosts(text: &[u8]) -> Vec<(String, [u8; 4])> {
    parse_hosts_names(text).into_iter().map(|(mut names, ip)| (names.swap_remove(0), ip)).collect()
}

/// A hosts file's IPv4 entries with all their names.
pub fn parse_hosts_names(text: &[u8]) -> Vec<(Vec<String>, [u8; 4])> {
    parse_hosts_entries(text).into_iter().filter_map(|(names, ip)| match ip {
        IpAddr::V4(v4) => Some((names, v4.octets())),
        IpAddr::V6(_) => None,
    }).collect()
}

/// Every address a hosts file gives `name` (by its name or an alias, any
/// case), IPv4 and IPv6, in file order, with the first matching entry's
/// official name; None when no entry names it.
pub fn hosts_addresses(text: &[u8], name: &str) -> Option<(String, Vec<IpAddr>)> {
    let name = name.trim_end_matches('.');
    let mut official = None;
    let mut addrs = Vec::new();
    for (names, ip) in parse_hosts_entries(text) {
        if names.iter().any(|n| n.trim_end_matches('.').eq_ignore_ascii_case(name)) {
            official.get_or_insert_with(|| names[0].clone());
            if !addrs.contains(&ip) { addrs.push(ip); }
        }
    }
    official.map(|o| (o, addrs))
}

/// The hosts file entry naming `name` (by its name or an alias, any case):
/// its official name and address.
pub fn hosts_by_name(text: &[u8], name: &str) -> Option<(String, [u8; 4])> {
    let name = name.trim_end_matches('.');
    parse_hosts_names(text).into_iter()
        .find(|(names, _)| names.iter().any(|n| n.trim_end_matches('.').eq_ignore_ascii_case(name)))
        .map(|(mut names, ip)| (names.swap_remove(0), ip))
}

/// A `hostent` from a hosts file for `name` (by a name or an alias, any
/// case): the first IPv4 entry's official name, the other names of every
/// IPv4 entry naming it as aliases, and their addresses, each once;
/// None when no IPv4 entry names it.
pub fn hosts_entry_v4(text: &[u8], name: &str) -> Option<(String, Vec<String>, Vec<[u8; 4]>)> {
    let name = name.trim_end_matches('.');
    let mut official: Option<String> = None;
    let (mut aliases, mut addrs) = (Vec::<String>::new(), Vec::new());
    for (names, ip) in parse_hosts_names(text) {
        if !names.iter().any(|n| n.trim_end_matches('.').eq_ignore_ascii_case(name)) { continue; }
        let first = official.get_or_insert_with(|| names[0].clone()).clone();
        for n in names {
            if !n.eq_ignore_ascii_case(&first) && !aliases.iter().any(|a| a.eq_ignore_ascii_case(&n)) { aliases.push(n); }
        }
        if !addrs.contains(&ip) { addrs.push(ip); }
    }
    official.map(|o| (o, aliases, addrs))
}

/// The hosts file's first entry for address `ip`: its official name and aliases.
pub fn hosts_names_by_addr(text: &[u8], ip: [u8; 4]) -> Option<(String, Vec<String>)> {
    parse_hosts_names(text).into_iter().find(|(_, a)| *a == ip).map(|(mut names, _)| {
        let official = names.remove(0);
        (official, names)
    })
}

/// The official name of the hosts file's first entry for address `ip`.
pub fn hosts_by_addr(text: &[u8], ip: [u8; 4]) -> Option<String> {
    parse_hosts_names(text).into_iter().find(|(_, a)| *a == ip).map(|(mut names, _)| names.swap_remove(0))
}

/// A services file (`name port/protocol aliases`): each service's name,
/// aliases, port (network order, as `s_port` holds it) and protocol.
pub type Service = (String, Vec<String>, i32, String);

pub fn parse_services(text: &[u8]) -> Vec<Service> {
    fields(text).filter_map(|f| {
        let name = name_of(f[0])?;
        let (port, proto) = std::str::from_utf8(f.get(1)?).ok()?.split_once('/')?;
        let port: u16 = port.parse().ok()?;
        let proto = name_of(proto.as_bytes()).filter(|p| !p.is_empty())?;
        let aliases = f[2..].iter().filter_map(|a| name_of(a)).collect();
        Some((name, aliases, i32::from(port.to_be()), proto))
    }).take(MAX_DB_ENTRIES).collect()
}

/// The longest protocol name or alias kept: a `protoent` and its strings
/// share one small per-process buffer.
pub const MAX_PROTO_NAME: usize = 20;

/// A protocols file (`%ETC%\PROTOCOL`: `name number aliases`, as BSD's
/// `/etc/protocols`): each protocol's name, first alias ("" for none) and
/// number. Names longer than [`MAX_PROTO_NAME`] are left out.
pub fn parse_protocols(text: &[u8]) -> Vec<(String, String, u32)> {
    let short = |f: &[u8]| name_of(f).filter(|n| !n.is_empty() && n.len() <= MAX_PROTO_NAME);
    fields(text).filter_map(|f| {
        let name = short(f[0])?;
        let number: u8 = std::str::from_utf8(f.get(1)?).ok()?.parse().ok()?;
        let alias = f.get(2).and_then(|a| short(a)).unwrap_or_default();
        Some((name, alias, u32::from(number)))
    }).take(MAX_DB_ENTRIES).collect()
}

/// `/etc/networks`: each network's name and number (host order, as
/// `inet_network` gives it).
pub fn parse_networks(text: &[u8]) -> Vec<(String, u32)> {
    fields(text).filter_map(|f| {
        Some((name_of(f[0])?, parse_inet_network(f.get(1)?)?))
    }).take(MAX_DB_ENTRIES).collect()
}

/// `/etc/resolv.conf`: the name servers, IPv4 and IPv6 (ADR-0181; an IPv6
/// one with a `%zone` is left out), and the search list (`search`, else
/// `domain`).
pub fn parse_resolv_conf(text: &[u8]) -> (Vec<IpAddr>, Vec<String>) {
    let (mut servers, mut search, mut domain) = (Vec::new(), None, None);
    for f in fields(text) {
        match f[0] {
            b"nameserver" => if let Some(ip) = f.get(1).and_then(|a| std::str::from_utf8(a).ok()?.parse().ok())
                && servers.len() < MAX_SERVERS {
                servers.push(ip);
            },
            b"search" => search = Some(f[1..].iter().filter_map(|d| name_of(d)).take(MAX_SEARCH).collect::<Vec<_>>()),
            b"domain" => domain = f.get(1).and_then(|d| name_of(d)),
            _ => {}
        }
    }
    (servers, search.unwrap_or_else(|| domain.into_iter().collect()))
}

/// A standard query for `name` (RFC 1035 §4.1): header `id`, recursion
/// desired, one question of `qtype` / `qclass`. None for a name that
/// cannot be packed.
pub fn make_query(id: u16, name: &[u8], qclass: u16, qtype: u16) -> Option<Vec<u8>> {
    let mut m = Vec::with_capacity(HEADER_LEN + name.len() + 6);
    m.extend_from_slice(&id.to_be_bytes());
    m.extend_from_slice(&FLAG_RD.to_be_bytes());
    m.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    m.extend_from_slice(&[0; 6]); // ANCOUNT, NSCOUNT, ARCOUNT
    m.extend_from_slice(&pack_name(name)?);
    m.extend_from_slice(&qtype.to_be_bytes());
    m.extend_from_slice(&qclass.to_be_bytes());
    (m.len() <= MAX_UDP_MESSAGE).then_some(m)
}

/// An answer's response code and answer count; None when it is shorter
/// than a header or not a response to message `id`.
pub fn answer_status(answer: &[u8], id: u16) -> Option<(u8, u16)> {
    if answer.len() < HEADER_LEN || answer[0..2] != id.to_be_bytes() || answer[2] & 0x80 == 0 { return None; }
    Some((answer[3] & RCODE_MASK, u16::from_be_bytes([answer[6], answer[7]])))
}

/// The names `res_search` tries for `name`: as it is when it has a dot,
/// then with each search domain (also as it is last, when it has none).
pub fn search_names(name: &str, search: &[String]) -> Vec<String> {
    let base = name.trim_end_matches('.');
    if name.ends_with('.') { return vec![base.to_string()]; }
    let mut out = Vec::new();
    if name.contains('.') { out.push(base.to_string()); }
    out.extend(search.iter().map(|d| format!("{base}.{d}")));
    if !name.contains('.') { out.push(base.to_string()); }
    out
}

/// Whether answer `a` was cut to fit a UDP message (TC).
pub fn is_truncated(a: &[u8]) -> bool {
    a.len() >= HEADER_LEN && a[2] & FLAG_TC_BYTE2 != 0
}

/// The longest one blocking wait lasts before the caller's `stop` is
/// asked again, so a resolver call can be interrupted (code review
/// 2026-12-03).
const WAIT_SLICE: Duration = Duration::from_millis(100);

/// What is left of `deadline`, at most one `WAIT_SLICE`; None once it has
/// passed or `stop` says so.
fn next_slice(deadline: std::time::Instant, stop: &dyn Fn() -> bool) -> Option<Duration> {
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    (!left.is_zero() && !stop()).then(|| left.min(WAIT_SLICE))
}

/// Whether an I/O error is only a slice's timeout (wait again).
fn timed_out(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted)
}

/// `msg` sent to `server` over TCP (RFC 1035 §4.2.2: each message after
/// its length in two bytes); the reply that answers it (same id), or None.
/// The whole exchange takes at most `wait`, waiting in slices so that
/// `stop` can end it; a server that stalls or sends a byte at a time
/// gives up at the deadline (code review 2026-12-03: an expired deadline
/// once meant no timeout at all).
pub fn tcp_exchange(msg: &[u8], server: SocketAddr, wait: Duration, stop: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    if msg.len() < HEADER_LEN || msg.len() > MAX_TCP_MESSAGE { return None; }
    let deadline = std::time::Instant::now() + wait;
    // The connection takes what is left of the wait (bounded, not sliced).
    next_slice(deadline, stop)?;
    let mut sock = TcpStream::connect_timeout(&server, deadline.saturating_duration_since(std::time::Instant::now())).ok()?;
    let mut out = (msg.len() as u16).to_be_bytes().to_vec();
    out.extend_from_slice(msg);
    let mut sent = 0;
    while sent < out.len() {
        sock.set_write_timeout(Some(next_slice(deadline, stop)?)).ok()?;
        match sock.write(&out[sent..]) {
            Ok(0) => return None,
            Ok(n) => sent += n,
            Err(e) if timed_out(&e) => {}
            Err(_) => return None,
        }
    }
    let mut read = |buf: &mut [u8]| -> Option<()> {
        let mut got = 0;
        while got < buf.len() {
            sock.set_read_timeout(Some(next_slice(deadline, stop)?)).ok()?;
            match sock.read(&mut buf[got..]) {
                Ok(0) => return None,
                Ok(n) => got += n,
                Err(e) if timed_out(&e) => {}
                Err(_) => return None,
            }
        }
        Some(())
    };
    let mut len = [0u8; 2];
    read(&mut len)?;
    let mut reply = vec![0u8; usize::from(u16::from_be_bytes(len))];
    read(&mut reply)?;
    (reply.len() >= HEADER_LEN && reply[0..2] == msg[0..2]).then_some(reply)
}

/// Most host resolver calls left running after their caller gave up
/// (code review 2026-12-03); more fail at once.
const MAX_ABANDONED_LOOKUPS: usize = 8;
/// How often a waiting resolver call checks `stop`.
const LOOKUP_SLICE: Duration = Duration::from_millis(50);

static RUNNING_LOOKUPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Run `lookup`, a call into the host's resolver (`getaddrinfo`,
/// `getnameinfo`), which can take minutes and no signal stops, on a thread
/// of its own; `None` when `stop` says so first (the thread finishes by
/// itself) or too many such threads run already (code review 2026-12-03:
/// gethostbyname could not be interrupted).
pub fn interruptible<T: Send + 'static>(lookup: impl FnOnce() -> T + Send + 'static, stop: &dyn Fn() -> bool) -> Option<T> {
    use std::sync::atomic::Ordering;
    if RUNNING_LOOKUPS.fetch_add(1, Ordering::AcqRel) >= MAX_ABANDONED_LOOKUPS {
        RUNNING_LOOKUPS.fetch_sub(1, Ordering::AcqRel);
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("resolver".into()).spawn(move || {
        let _ = tx.send(lookup());
        RUNNING_LOOKUPS.fetch_sub(1, Ordering::AcqRel);
    });
    if spawned.is_err() {
        RUNNING_LOOKUPS.fetch_sub(1, Ordering::AcqRel);
        return None;
    }
    loop {
        match rx.recv_timeout(LOOKUP_SLICE) {
            Ok(v) => return Some(v),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if stop() => return None,
            Err(_) => {}
        }
    }
}

/// Every address the host's resolver gives `name` (/etc/hosts, then DNS,
/// as `getaddrinfo` reads them), IPv4 and IPv6, each once, in its order.
pub fn host_addresses(name: &str) -> Vec<IpAddr> {
    use std::net::ToSocketAddrs;
    let mut out: Vec<IpAddr> = Vec::new();
    // An IPv6 literal needs its brackets to take a port.
    let query = if name.contains(':') { format!("[{name}]:0") } else { format!("{name}:0") };
    for a in query.to_socket_addrs().into_iter().flatten().take(MAX_DB_ENTRIES) {
        if !out.contains(&a.ip()) { out.push(a.ip()); }
    }
    out
}

/// The first IPv4 address the host's resolver gives `name`.
pub fn host_address(name: &str) -> Option<[u8; 4]> {
    host_addresses(name).into_iter().find_map(|a| match a { IpAddr::V4(v4) => Some(v4.octets()), IpAddr::V6(_) => None })
}

/// Send `msg` to each of `servers` in turn, `ROUNDS` times over, and
/// return the first reply that answers it (same id); one cut short (TC)
/// is asked for again over TCP from the same server, and kept as it is
/// when that fails. Each server gets `wait` in all: stray packets do not
/// extend it (security audit 2026-11-25: a timeout per receive let a
/// flood keep a call waiting). `stop` ends the exchange early (None).
pub fn exchange(msg: &[u8], servers: &[SocketAddr], wait: Duration, stop: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    if msg.len() < HEADER_LEN || msg.len() > MAX_UDP_MESSAGE { return None; }
    let id = u16::from_be_bytes([msg[0], msg[1]]);
    for _ in 0..ROUNDS {
        for server in servers {
            if stop() { return None; }
            // Each exchange in its server's family (ADR-0181).
            let any: IpAddr = if server.is_ipv6() { Ipv6Addr::UNSPECIFIED.into() } else { Ipv4Addr::UNSPECIFIED.into() };
            let Ok(sock) = UdpSocket::bind((any, 0)) else { continue };
            if sock.send_to(msg, server).is_err() { continue; }
            let deadline = std::time::Instant::now() + wait;
            let mut buf = [0u8; MAX_UDP_MESSAGE];
            while let Some(slice) = next_slice(deadline, stop) {
                if sock.set_read_timeout(Some(slice)).is_err() { break; }
                let (n, from) = match sock.recv_from(&mut buf) {
                    Ok(r) => r,
                    Err(e) if timed_out(&e) => continue,
                    Err(_) => break,
                };
                if from == *server && n >= HEADER_LEN && buf[0..2] == id.to_be_bytes() {
                    let reply = buf[..n].to_vec();
                    if is_truncated(&reply) && let Some(full) = tcp_exchange(msg, *server, wait, stop) {
                        return Some(full);
                    }
                    return Some(reply);
                }
            }
        }
    }
    None
}

/// A query id nobody off the path can guess (std's randomly keyed hasher):
/// with the source port, what keeps a forged answer from being taken.
pub fn random_query_id() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u8(0);
    h.finish() as u16
}

/// The host's name servers (port 53) and search list.
pub fn host_resolver() -> (Vec<SocketAddr>, Vec<String>) {
    resolver_of(&read_bounded("/etc/resolv.conf"))
}

/// The name servers (port 53) and search list a resolver file gives: the
/// host's `/etc/resolv.conf`, or a program's `%ETC%\RESOLV2` in its format.
pub fn resolver_of(text: &[u8]) -> (Vec<SocketAddr>, Vec<String>) {
    let (servers, search) = parse_resolv_conf(text);
    (servers.into_iter().map(|ip| SocketAddr::from((ip, DNS_PORT))).collect(), search)
}

/// The first `MAX_DB_FILE` bytes of host file `path` (empty when unreadable).
pub fn read_bounded(path: impl AsRef<std::path::Path>) -> Vec<u8> {
    let mut out = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(MAX_DB_FILE as u64).read_to_end(&mut out);
    }
    out
}

/// How long one server is waited for.
pub fn server_wait() -> Duration { SERVER_WAIT }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_networks_are_parsed_and_bounded() {
        let text = b"# c\n127.0.0.1 localhost lh\n::1 ip6-localhost\n10.0.0.2\tbox # x\nbad line\n";
        let hosts = parse_hosts(text);
        assert_eq!(hosts, [("localhost".to_string(), [127, 0, 0, 1]), ("box".to_string(), [10, 0, 0, 2])]);
        let all = parse_hosts_entries(text);
        assert_eq!(all.len(), 3, "the IPv6 entry kept");
        assert_eq!(all[1], (vec!["ip6-localhost".to_string()], "::1".parse().unwrap()));
        let nets = parse_networks(b"loopback 127\nlink-local 169.254.0.0\nbad\n");
        assert_eq!(nets, [("loopback".to_string(), 127), ("link-local".to_string(), 0xA9FE_0000)]);
        let many = "1.2.3.4 h\n".repeat(MAX_DB_ENTRIES + 10);
        assert_eq!(parse_hosts(many.as_bytes()).len(), MAX_DB_ENTRIES);
        assert!(parse_hosts(format!("1.2.3.4 {}\n", "x".repeat(MAX_DB_NAME + 1)).as_bytes()).is_empty());
    }

    #[test]
    fn hosts_files_answer_by_name_alias_and_address() {
        let text = b"127.0.0.1 localhost\r\n10.1.2.3 Server.Example srv files # main\r\n::1 six\r\n10.1.2.3 other\r\n";
        assert_eq!(hosts_by_name(text, "srv"), Some(("Server.Example".to_string(), [10, 1, 2, 3])));
        assert_eq!(hosts_by_name(text, "server.example."), Some(("Server.Example".to_string(), [10, 1, 2, 3])));
        assert_eq!(hosts_by_name(text, "six"), None, "IPv6 entries are left out");
        assert_eq!(hosts_by_name(b"10.0.0.1 abs.example.\n", "abs.example"), Some(("abs.example.".to_string(), [10, 0, 0, 1])),
                   "a name written with its final dot");
        assert_eq!(hosts_by_addr(text, [10, 1, 2, 3]), Some("Server.Example".to_string()), "the first entry");
        assert_eq!(hosts_by_addr(text, [10, 9, 9, 9]), None);
    }

    #[test]
    fn protocol_files_give_names_aliases_and_numbers() {
        let p = parse_protocols(b"# x\r\nip 0 IP\r\nicmp 1 ICMP\r\nxns-idp 22\r\nbig 300 X\r\n\
                                  averyveryverylongprotocolname 9\r\nnonum\r\n");
        assert_eq!(p, [("ip".to_string(), "IP".to_string(), 0), ("icmp".to_string(), "ICMP".to_string(), 1),
                       ("xns-idp".to_string(), String::new(), 22)]);
    }

    #[test]
    fn a_resolver_file_gives_servers_on_port_53() {
        let (s, d) = resolver_of(b"domain warpine.example\r\nnameserver 192.0.2.53\r\n");
        assert_eq!(s, [SocketAddr::from((Ipv4Addr::new(192, 0, 2, 53), 53))]);
        assert_eq!(d, ["warpine.example"]);
    }

    #[test]
    fn services_files_give_ports_in_network_order() {
        let s = parse_services(b"# x\r\nftp 21/tcp\r\nwww 80/tcp http web\r\nbad 99999/tcp\r\nnoproto 7\r\nempty 7/\r\n");
        assert_eq!(s, [("ftp".to_string(), vec![], i32::from(21u16.to_be()), "tcp".to_string()),
                       ("www".to_string(), vec!["http".to_string(), "web".to_string()], i32::from(80u16.to_be()),
                        "tcp".to_string())]);
    }

    /// A full hostent from a hosts file: every IPv4 address of the name's
    /// entries, the other names as aliases (ADR-0181).
    #[test]
    fn hosts_files_give_full_hostents() {
        let text = b"10.0.0.1 box.example box mail\n2001:db8::1 box six\n10.0.0.2 box www\n10.0.0.1 box\n";
        let (official, aliases, addrs) = hosts_entry_v4(text, "BOX").unwrap();
        assert_eq!(official, "box.example");
        assert_eq!(aliases, ["box", "mail", "www"]);
        assert_eq!(addrs, [[10, 0, 0, 1], [10, 0, 0, 2]]);
        assert_eq!(hosts_entry_v4(text, "six"), None, "only an IPv6 entry");
        assert_eq!(hosts_names_by_addr(text, [10, 0, 0, 2]), Some(("box".to_string(), vec!["www".to_string()])));
    }

    /// IPv6 name servers are kept (ADR-0181) and asked over IPv6; a zoned
    /// one is left out.
    #[test]
    fn ipv6_name_servers_are_kept_and_used() {
        let (s, _) = resolver_of(b"nameserver 2001:db8::53\nnameserver fe80::1%eth0\nnameserver 192.0.2.1\n");
        assert_eq!(s, ["[2001:db8::53]:53".parse::<SocketAddr>().unwrap(), "192.0.2.1:53".parse().unwrap()]);
        if UdpSocket::bind("[::1]:0").is_err() {
            assert!(std::env::var_os("WARPINE_REQUIRE_IPV6").is_none(), "no IPv6 loopback here, and it is required");
            eprintln!("skipped: no IPv6 loopback");
            return;
        }
        let server = UdpSocket::bind("[::1]:0").unwrap();
        let addr = server.local_addr().unwrap();
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            let (n, from) = server.recv_from(&mut buf).unwrap();
            let mut reply = buf[..n].to_vec();
            reply[2] |= 0x80;
            server.send_to(&reply, from).unwrap();
        });
        let q = make_query(0x6666, b"six.test", 1, 28).unwrap();
        let a = exchange(&q, &[addr], Duration::from_secs(2), &|| false).expect("an answer over IPv6");
        t.join().unwrap();
        assert_eq!(answer_status(&a, 0x6666), Some((0, 0)));
    }

    /// A hosts file gives every address of a name, IPv4 and IPv6, from
    /// every entry naming it, with the first one's official name.
    #[test]
    fn hosts_files_give_every_address() {
        let text = b"10.0.0.1 box.example box\n2001:db8::1 box\n10.0.0.2 Box\n10.0.0.1 box\n";
        let (official, addrs) = hosts_addresses(text, "BOX").unwrap();
        assert_eq!(official, "box.example");
        let want: Vec<IpAddr> = ["10.0.0.1", "2001:db8::1", "10.0.0.2"].iter().map(|a| a.parse().unwrap()).collect();
        assert_eq!(addrs, want);
        assert_eq!(hosts_addresses(text, "nobody"), None);
        assert!(host_addresses("::1").contains(&"::1".parse().unwrap()), "an IPv6 literal");
        assert_eq!(host_address("127.0.0.1"), Some([127, 0, 0, 1]));
    }

    /// A UDP answer with TC set is asked for again over TCP from the same
    /// server (RFC 1035 §4.2.2), whose longer answer is returned.
    #[test]
    fn a_truncated_answer_is_asked_again_over_tcp() {
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = udp.local_addr().unwrap();
        let tcp = std::net::TcpListener::bind(addr).unwrap();
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            let (n, from) = udp.recv_from(&mut buf).unwrap();
            let mut cut = buf[..n].to_vec();
            cut[2] |= 0x80 | FLAG_TC_BYTE2;
            udp.send_to(&cut, from).unwrap();
            let (mut conn, _) = tcp.accept().unwrap();
            let mut len = [0u8; 2];
            conn.read_exact(&mut len).unwrap();
            let mut q = vec![0u8; usize::from(u16::from_be_bytes(len))];
            conn.read_exact(&mut q).unwrap();
            let mut full = q.clone();
            full[2] |= 0x80;
            full.resize(1000, 0xAA);
            let mut out = (full.len() as u16).to_be_bytes().to_vec();
            out.extend_from_slice(&full);
            conn.write_all(&out).unwrap();
        });
        let q = make_query(0x5151, b"big.test", 1, 1).unwrap();
        let a = exchange(&q, &[addr], Duration::from_secs(2), &|| false).unwrap();
        t.join().unwrap();
        assert_eq!(a.len(), 1000, "the answer over TCP, longer than a UDP message");
        assert!(!is_truncated(&a));
        assert_eq!(answer_status(&a, 0x5151), Some((0, 0)));
    }

    /// A TCP server that sends the length and then stalls, or sends a byte
    /// at a time without end, is given up at the deadline (code review
    /// 2026-12-03); `stop` ends the wait at once.
    #[test]
    fn a_stalling_tcp_server_is_given_up() {
        for drip in [false, true] {
            let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = tcp.local_addr().unwrap();
            let t = std::thread::spawn(move || {
                let (mut conn, _) = tcp.accept().unwrap();
                let mut q = [0u8; 64];
                let _ = conn.read(&mut q);
                let _ = conn.write_all(&[0x01, 0x00]);
                for _ in 0..40 {
                    std::thread::sleep(Duration::from_millis(50));
                    if drip && conn.write_all(&[0xAA]).is_err() { break; }
                }
            });
            let q = make_query(0x7171, b"slow.test", 1, 1).unwrap();
            let started = std::time::Instant::now();
            assert_eq!(tcp_exchange(&q, addr, Duration::from_millis(400), &|| false), None);
            assert!(started.elapsed() < Duration::from_millis(1500), "drip {drip}: {:?}", started.elapsed());
            t.join().unwrap();
        }
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let q = make_query(0x7272, b"slow.test", 1, 1).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(tcp_exchange(&q, tcp.local_addr().unwrap(), Duration::from_secs(10), &|| true), None);
        assert!(started.elapsed() < Duration::from_millis(500), "stopped at once");
    }

    /// When the server takes no TCP, the cut answer is kept.
    #[test]
    fn a_truncated_answer_stays_when_tcp_fails() {
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = udp.local_addr().unwrap();
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            let (n, from) = udp.recv_from(&mut buf).unwrap();
            buf[2] |= 0x80 | FLAG_TC_BYTE2;
            udp.send_to(&buf[..n], from).unwrap();
        });
        let q = make_query(0x6161, b"big.test", 1, 1).unwrap();
        let a = exchange(&q, &[addr], Duration::from_secs(2), &|| false).unwrap();
        t.join().unwrap();
        assert!(is_truncated(&a));
    }

    #[test]
    fn resolv_conf_gives_servers_and_the_search_list() {
        let (s, d) = parse_resolv_conf(b"nameserver 10.0.0.1\nnameserver ::1\nnameserver 10.0.0.2\nsearch a.example b.example\n");
        let want: Vec<IpAddr> = ["10.0.0.1", "::1", "10.0.0.2"].iter().map(|a| a.parse().unwrap()).collect();
        assert_eq!(s, want, "the IPv6 one kept (ADR-0181)");
        assert_eq!(d, ["a.example", "b.example"]);
        let (_, d) = parse_resolv_conf(b"domain c.example\n");
        assert_eq!(d, ["c.example"]);
    }

    #[test]
    fn queries_follow_rfc_1035() {
        let q = make_query(0x1234, b"a.bc", 1, 1).unwrap();
        assert_eq!(q, [0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0, 1, b'a', 2, b'b', b'c', 0, 0, 1, 0, 1]);
        assert_eq!(make_query(1, &[b'x'; 64], 1, 1), None, "a label over 63 bytes");
        let mut a = q.clone();
        a[2] |= 0x80;
        a[3] = 0x83;
        a[7] = 2;
        assert_eq!(answer_status(&a, 0x1234), Some((RCODE_NXDOMAIN, 2)));
        assert_eq!(answer_status(&q, 0x1234), None, "not a response");
        assert_eq!(answer_status(&a, 0x9999), None, "another id");
    }

    #[test]
    fn search_tries_the_domains() {
        let s = ["a.example".to_string(), "b.example".to_string()];
        assert_eq!(search_names("host", &s), ["host.a.example", "host.b.example", "host"]);
        assert_eq!(search_names("w.org", &s), ["w.org", "w.org.a.example", "w.org.b.example"]);
        assert_eq!(search_names("abs.", &s), ["abs"]);
    }

    #[test]
    fn an_interrupted_lookup_gives_up_at_once() {
        let t = std::time::Instant::now();
        let r = interruptible(|| { std::thread::sleep(Duration::from_secs(2)); 1 }, &|| true);
        assert_eq!(r, None);
        assert!(t.elapsed() < Duration::from_secs(1));
        assert_eq!(interruptible(|| 7, &|| false), Some(7));
        assert_eq!(host_address("127.0.0.1"), Some([127, 0, 0, 1]));
    }

    /// A reply from a local server answers; one with another id does not.
    #[test]
    fn exchange_takes_the_matching_reply() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            let (n, from) = server.recv_from(&mut buf).unwrap();
            let mut wrong = buf[..n].to_vec();
            wrong[0] ^= 0xFF;
            server.send_to(&wrong, from).unwrap();
            buf[2] |= 0x80;
            server.send_to(&buf[..n], from).unwrap();
        });
        let q = make_query(0x4242, b"x.test", 1, 1).unwrap();
        let a = exchange(&q, &[addr], Duration::from_secs(2), &|| false).unwrap();
        assert_eq!(answer_status(&a, 0x4242), Some((0, 0)));
        t.join().unwrap();
        assert_eq!(exchange(&q[..4], &[addr], Duration::from_millis(10), &|| false), None, "not a message");
    }

    /// Stray replies do not extend the wait (security audit 2026-11-25):
    /// a server sending wrong ids without end gives up after the wait.
    #[test]
    fn stray_replies_do_not_extend_the_wait() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s = stop.clone();
        let t = std::thread::spawn(move || {
            server.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
            let mut buf = [0u8; 512];
            let mut client = None;
            while !s.load(std::sync::atomic::Ordering::Relaxed) {
                if let Ok((n, from)) = server.recv_from(&mut buf) { client = Some((from, n)); }
                if let Some((from, n)) = client {
                    let mut wrong = buf[..n].to_vec();
                    wrong[0] ^= 0xFF;
                    let _ = server.send_to(&wrong, from);
                }
            }
        });
        let q = make_query(random_query_id(), b"x.test", 1, 1).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(exchange(&q, &[addr], Duration::from_millis(300), &|| false), None);
        assert!(started.elapsed() < Duration::from_secs(3), "gave up after the wait ({:?})", started.elapsed());
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        t.join().unwrap();
        let ids: std::collections::HashSet<u16> = (0..16).map(|_| random_query_id()).collect();
        assert!(ids.len() > 1, "query ids vary");
    }
}
