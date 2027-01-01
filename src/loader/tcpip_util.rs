// SPDX-License-Identifier: GPL-3.0-or-later
//
// The TCP/IP network utility routines that need no network: address
// conversion (`inet_addr`, `inet_network`, `inet_ntoa`, `inet_makeaddr`,
// `inet_lnaof`, `inet_netof`), byte order (`bswap`, `lswap`, `htonl` …),
// the resolver's name packing (`dn_comp`, `dn_expand`, `dn_skipname`,
// `_getshort`, `_getlong`, `putshort`, `putlong`) and the protocol database
// (`getprotobyname`, `getprotobynumber`, `setprotoent` / `getprotoent` /
// `endprotoent`); and the SO32DLL calls `ioctl`, `readv` and `writev`.
//
// Semantics after IBM's TCP/IP Programming Reference and the BSD routines
// it documents. The pure address and name parsers are in `inet_names.rs`.
// No public source gives SO32DLL's or TCP32DLL's ordinals:
// these calls sit at Warpine's own (targets/os2api.def), which programs
// built with Warpine's tools link by name (doc/unverified.md).

use log::debug;

use super::inet_names::{dotted, expand_name, pack_name, parse_inet_addr, parse_inet_network, skip_name, INADDR_NONE, MAX_DNAME};
use super::mutex_ext::MutexExt;
use super::sock_errors::{set_host_error, set_sock_error};

// ── Protocols ────────────────────────────────────────────────────────────────

/// Warpine's protocol database (OS/2 reads `%ETC%\PROTOCOL`; Warpine has
/// none, so these are the Internet protocols the stack offers):
/// (name, alias, number).
pub const PROTOCOLS: &[(&str, &str, u32)] = &[
    ("ip", "IP", 0),
    ("icmp", "ICMP", 1),
    ("tcp", "TCP", 6),
    ("udp", "UDP", 17),
];

// ── Services and the resolver's error ────────────────────────────────────────

/// `h_errno` values (<netdb.h>).
pub const HOST_NOT_FOUND: u32 = 1;
/// `h_errno`: no answer, try again; an error it cannot recover from; the
/// name is valid but has no data of the type asked (`<netdb.h>`).
pub const TRY_AGAIN: u32 = 2;
pub const NO_RECOVERY: u32 = 3;
pub const NO_DATA: u32 = 4;

/// The `h_errno` of a look-up by the host's resolver that gave nothing:
/// its `EAI_*` code, or none when it found a name without an address; None
/// for one that was given up (a signal, too many at once).
pub fn lookup_error(answer: Option<Option<i32>>) -> u32 {
    match answer {
        None | Some(Some(libc::EAI_AGAIN)) => TRY_AGAIN,
        Some(Some(libc::EAI_FAIL)) => NO_RECOVERY,
        Some(None | Some(libc::EAI_NODATA)) => NO_DATA,
        Some(Some(_)) => HOST_NOT_FOUND,
    }
}

/// The program's own database files in `%ETC%`, as OS/2 TCP/IP names them.
pub const ETC_HOSTS: &str = "HOSTS";
pub const ETC_NETWORKS: &str = "NETWORKS";
pub const ETC_SERVICES: &str = "SERVICES";
pub const ETC_PROTOCOL: &str = "PROTOCOL";
/// The resolver's file (name servers, domain), as OS/2 TCP/IP 4.x reads it.
pub const ETC_RESOLV2: &str = "RESOLV2";
/// File `name` in the directory `etc` (an `ETC` variable's value, an OS/2
/// path) on the session's drives, read through its drive's backend
/// beneath the drive's root (ADR-0009 addendum 2026-12-10); None when it is
/// not there or larger than `MAX_DB_FILE`.
pub fn read_etc_file(shared: &super::SharedState, etc: &str, name: &str) -> Option<Vec<u8>> {
    let etc = etc.trim().trim_end_matches(['\\', '/']);
    if etc.is_empty() { return None; }
    super::vfs::read_whole_file_unlocked(&shared.drive_mgr, &format!("{etc}\\{name}"), super::resolver::MAX_DB_FILE).ok()
}

/// The most services `getservent` lists.
const MAX_SERVICES: usize = 4096;
/// libc's services cursor is process-wide state: one reader at a time.
static HOST_SERVICES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// One lookup in the host's services database (`getservbyname` /
/// `getservbyport`, given as `lookup`): its name, port (network order)
/// and protocol, copied out under `HOST_SERVICES`' lock. libc keeps the
/// result in static storage that the next lookup by any thread overwrites
/// (security audit 2026-11-25), and the walk below shares that state.
pub fn host_service(lookup: impl FnOnce() -> *mut libc::servent) -> Option<(String, i32, String)> {
    let _one_reader = HOST_SERVICES.lock().unwrap_or_else(|e| e.into_inner());
    let se = lookup();
    if se.is_null() { return None; }
    // SAFETY: a non-null result of getservbyname / getservbyport, read
    // before the lock lets another lookup overwrite it.
    unsafe {
        let text = |p: *const libc::c_char| std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
        Some((text((*se).s_name), (*se).s_port, text((*se).s_proto)))
    }
}

/// The host's services database (name, port in network order, protocol),
/// at most `MAX_SERVICES` entries.
fn host_services() -> Vec<(String, i32, String)> {
    let _one_reader = HOST_SERVICES.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    // SAFETY: setservent / getservent / endservent are called under the
    // lock above; each entry's strings are copied before the next call.
    unsafe {
        libc::setservent(0);
        while out.len() < MAX_SERVICES {
            let se = libc::getservent();
            if se.is_null() { break; }
            let text = |p: *const libc::c_char| std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
            out.push((text((*se).s_name), (*se).s_port, text((*se).s_proto)));
        }
        libc::endservent();
    }
    out
}

// ── ioctl ────────────────────────────────────────────────────────────────────

/// The socket `ioctl` requests Warpine answers, by their group and number
/// (the low 16 bits: the direction and size bits differ between the BSD
/// 4.3 and 4.4 headers, so they are not compared).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketIoctl {
    /// `FIONBIO` ('f', 126): non-blocking on or off.
    NonBlocking,
    /// `FIONREAD` ('f', 127): the bytes waiting to be read.
    BytesWaiting,
    /// `SIOCATMARK` ('s', 7): at the out-of-band mark.
    AtMark,
}

pub fn socket_ioctl(cmd: u32) -> Option<SocketIoctl> {
    match (((cmd >> 8) & 0xFF) as u8, cmd & 0xFF) {
        (b'f', 126) => Some(SocketIoctl::NonBlocking),
        (b'f', 127) => Some(SocketIoctl::BytesWaiting),
        (b's', 7) => Some(SocketIoctl::AtMark),
        _ => None,
    }
}

/// Linux's `SIOCATMARK` (<asm-generic/sockios.h>; not in the libc crate).
const LINUX_SIOCATMARK: libc::Ioctl = 0x8905;

/// The most `iovec`s `readv` / `writev` take (BSD's `UIO_MAXIOV`).
pub const MAX_IOVEC: u32 = 1024;
/// The most bytes in them, for the host's memory. Warpine's own
/// (unverified): more is `SOCEINVAL`.
const MAX_IOVEC_BYTES: u64 = 16 * 1024 * 1024;
/// TCP/IP 4.0's `struct msghdr` (BSD 4.3; bitwiseworks libc's
/// `<sys/socket.h>` with `TCPV40HDRS`): `msg_name`, `msg_namelen`,
/// `msg_iov`, `msg_iovlen`, `msg_accrights`, `msg_accrightslen`, a 32-bit
/// word each.
const MSGHDR_NAME: u32 = 0;
const MSGHDR_NAMELEN: u32 = 4;
const MSGHDR_IOV: u32 = 8;
const MSGHDR_IOVLEN: u32 = 12;
const MSGHDR_ACCRIGHTSLEN: u32 = 20;
const MSGHDR_SIZE: usize = 24;
/// `struct iovec`: `iov_base`, `iov_len`.
const IOVEC_SIZE: u32 = 8;
/// The guest buffer for `inet_ntoa`'s text ("255.255.255.255" and NUL).
const NTOA_BUF: u32 = 16;
/// The guest buffer for a `protoent` (12 bytes), its alias list (8) and
/// its strings.
const PROTOENT_BUF: u32 = 64;

/// The most `dnptrs` entries `dn_comp` looks at (BIND's resolvers keep a
/// few dozen).
const MAX_DNPTRS: u32 = 1024;

/// The `h_errno` an answer's status (rcode, answer count) gives; `None`
/// for answers. SERVFAIL may pass; FORMERR, NOTIMP and REFUSED will not
/// (code review 2026-12-03: they said `TRY_AGAIN`).
fn answer_error(status: Option<(u8, u16)>) -> Option<u32> {
    match status {
        None | Some((super::resolver::RCODE_SERVFAIL, _)) => Some(TRY_AGAIN),
        Some((super::resolver::RCODE_NXDOMAIN, _)) => Some(HOST_NOT_FOUND),
        Some((0, 0)) => Some(NO_DATA),
        Some((0, _)) => None,
        Some(_) => Some(NO_RECOVERY),
    }
}

impl super::Loader {
    /// A NUL-terminated guest string's bytes (at most `MAX_DNAME * 4`).
    fn net_string(&self, p: u32) -> Option<Vec<u8>> {
        const LIMIT: u32 = (MAX_DNAME * 4) as u32;
        let mut out = Vec::new();
        for i in 0..LIMIT {
            match self.guest_read::<u8>(p.checked_add(i)?)? {
                0 => return Some(out),
                b => out.push(b),
            }
        }
        None
    }

    /// A per-process guest buffer of `size` bytes kept in `slot`, made at
    /// the first call. The socket and memory locks are never held together
    /// (one thread took them in one order and one in the other: a review);
    /// of a buffer two threads made at once the first is kept.
    pub(crate) fn net_buffer(&self, slot: fn(&mut super::tcpip::SocketManager) -> &mut Option<u32>, size: u32) -> Option<u32> {
        if let Some(addr) = *slot(&mut self.shared.socket_mgr.lock_or_recover()) { return Some(addr); }
        // Warpine's own (ADR-0193 rule 3): a program freeing the address
        // `inet_ntoa` gave would have Warpine write its next answer into
        // whatever the block became.
        let addr = self.shared.mem_mgr.lock_or_recover().alloc_kept(size)?;
        let kept = *slot(&mut self.shared.socket_mgr.lock_or_recover()).get_or_insert(addr);
        if kept != addr { self.shared.mem_mgr.lock_or_recover().free(addr); }
        Some(kept)
    }

    /// inet_addr: the network-order address of a dotted string, or
    /// `INADDR_NONE`.
    pub fn net_inet_addr(&self, p: u32) -> u32 {
        let addr = self.net_string(p).and_then(|s| parse_inet_addr(&s));
        debug!("inet_addr -> {addr:?}");
        addr.map_or(INADDR_NONE, u32::to_be)
    }

    /// inet_aton (TCPIP32 246, ADR-0182): the address of a dotted string
    /// (`inet_addr`'s forms) into `*addr` in network order; 1, or 0 for a
    /// string that is not one (`255.255.255.255` too, which `inet_addr`
    /// cannot tell from `INADDR_NONE`). A NULL `addr` only checks it, as
    /// BSD's does.
    pub fn net_inet_aton(&self, p: u32, addr: u32) -> u32 {
        let Some(a) = self.net_string(p).and_then(|s| parse_inet_addr(&s)) else { return 0 };
        if addr != 0 && self.guest_write::<u32>(addr, a.to_be()).is_none() {
            return 0;
        }
        1
    }

    /// inet_network: the host-order network number of a dotted string, or
    /// `INADDR_NONE`.
    pub fn net_inet_network(&self, p: u32) -> u32 {
        self.net_string(p).and_then(|s| parse_inet_network(&s)).unwrap_or(INADDR_NONE)
    }

    /// inet_ntoa: the dotted text of a network-order address, in a buffer
    /// of the process's that the next call overwrites.
    pub fn net_inet_ntoa(&self, addr: u32) -> u32 {
        let Some(buf) = self.net_buffer(|s| &mut s.ntoa_addr, NTOA_BUF) else { return 0 };
        let mut text = dotted(u32::from_be(addr)).into_bytes();
        text.push(0);
        if self.guest_write_bytes(buf, &text).is_none() { return 0; }
        buf
    }

    /// The protocol database: `%ETC%\PROTOCOL` when the program has one,
    /// else Warpine's own (`PROTOCOLS`); each entry's name, first alias
    /// ("" for none) and number.
    fn protocols(&self) -> Vec<(String, String, u32)> {
        match self.etc_file(ETC_PROTOCOL) {
            Some(text) => super::resolver::parse_protocols(&text),
            None => PROTOCOLS.iter().map(|&(n, a, p)| (n.to_string(), a.to_string(), p)).collect(),
        }
    }

    /// The `protoent` of `entry` in the process's buffer (its names at most
    /// `MAX_PROTO_NAME` bytes each, so they fit), or 0.
    fn net_protoent(&self, entry: Option<(String, String, u32)>) -> u32 {
        let Some((name, alias, number)) = entry else { return 0 };
        let Some(buf) = self.net_buffer(|s| &mut s.protoent_addr, PROTOENT_BUF) else { return 0 };
        let aliases = buf + 12;
        let name_at = aliases + 8;
        let alias_at = name_at + name.len() as u32 + 1;
        // No alias: the list holds only its NULL.
        let first = if alias.is_empty() { 0 } else { alias_at };
        let ok = [(buf, name_at), (buf + 4, aliases), (buf + 8, number), (aliases, first), (aliases + 4, 0)]
            .iter().all(|&(at, v)| self.guest_write::<u32>(at, v).is_some())
            && self.guest_write_bytes(name_at, &[name.as_bytes(), b"\0"].concat()).is_some()
            && self.guest_write_bytes(alias_at, &[alias.as_bytes(), b"\0"].concat()).is_some();
        if ok { buf } else { 0 }
    }

    /// getprotobyname: the protocol of a name or alias, or 0.
    pub fn net_getprotobyname(&self, p: u32) -> u32 {
        let Some(name) = self.net_string(p) else { return 0 };
        let entry = self.protocols().into_iter()
            .find(|(n, a, _)| n.as_bytes() == name.as_slice() || (!a.is_empty() && a.as_bytes() == name.as_slice()));
        self.net_protoent(entry)
    }

    /// getprotobynumber: the protocol of a number, or 0.
    pub fn net_getprotobynumber(&self, number: u32) -> u32 {
        self.net_protoent(self.protocols().into_iter().find(|&(_, _, p)| p == number))
    }

    /// setprotoent: start the database over (`stayopen` has nothing to
    /// keep open).
    pub fn net_setprotoent(&self) -> u32 {
        self.shared.socket_mgr.lock_or_recover().proto_cursor = 0;
        0
    }

    /// getprotoent: the next protocol of the database, or 0 at its end.
    pub fn net_getprotoent(&self) -> u32 {
        let db = self.protocols();
        let i = {
            let mut sockets = self.shared.socket_mgr.lock_or_recover();
            let i = sockets.proto_cursor;
            sockets.proto_cursor = (i + 1).min(db.len());
            i
        };
        self.net_protoent(db.into_iter().nth(i))
    }

    /// tcp_h_errno: the resolver's last error (`HOST_NOT_FOUND` after a
    /// lookup that found nothing), as the `h_errno` macro reads it.
    pub fn net_tcp_h_errno(&self, vcpu_id: u32) -> u32 {
        self.h_errno(vcpu_id)
    }

    /// The program's own TCP/IP database file `%ETC%\<name>` (OS/2 TCP/IP
    /// keeps `HOSTS`, `NETWORKS` and `SERVICES` in the directory `ETC`
    /// names), its first `MAX_DB_FILE` bytes; None when `ETC` is unset or
    /// the file is not on a drive.
    pub(crate) fn etc_file(&self, name: &str) -> Option<Vec<u8>> {
        read_etc_file(&self.shared, &self.environment_value("ETC")?, name)
    }

    /// The services database: `%ETC%\SERVICES` when the program has one,
    /// else the host's (name, port in network order, protocol).
    fn services_database(&self) -> Vec<(String, i32, String)> {
        match self.etc_file(ETC_SERVICES) {
            Some(text) => super::resolver::parse_services(&text).into_iter()
                .map(|(name, _, port, proto)| (name, port, proto)).collect(),
            None => host_services(),
        }
    }

    /// A service from `%ETC%\SERVICES` by name or alias (and protocol,
    /// when one is given); `Err(())` when the program has no such file, so
    /// the host's database answers.
    pub(crate) fn etc_service_by_name(&self, name: &str, proto: &str) -> Result<Option<(String, i32, String)>, ()> {
        let text = self.etc_file(ETC_SERVICES).ok_or(())?;
        Ok(super::resolver::parse_services(&text).into_iter()
            .find(|(n, aliases, _, p)| (n == name || aliases.iter().any(|a| a == name)) && (proto.is_empty() || p == proto))
            .map(|(n, _, port, p)| (n, port, p)))
    }

    /// A service from `%ETC%\SERVICES` by port (network order) and
    /// protocol; `Err(())` when the program has no such file.
    pub(crate) fn etc_service_by_port(&self, port: i32, proto: &str) -> Result<Option<(String, i32, String)>, ()> {
        let text = self.etc_file(ETC_SERVICES).ok_or(())?;
        Ok(super::resolver::parse_services(&text).into_iter()
            .find(|(_, _, p, pr)| *p == port && (proto.is_empty() || pr == proto))
            .map(|(n, _, port, p)| (n, port, p)))
    }

    /// setservent: start the services database over, reading it the first
    /// time.
    pub fn net_setservent(&self) -> u32 {
        let fresh = self.shared.socket_mgr.lock_or_recover().services.is_none().then(|| self.services_database());
        let mut sockets = self.shared.socket_mgr.lock_or_recover();
        if let Some(db) = fresh { sockets.services = Some(db); }
        sockets.serv_cursor = 0;
        0
    }

    /// getservent: the next service, or 0 at the end of the database.
    pub fn net_getservent(&self) -> u32 {
        let fresh = self.shared.socket_mgr.lock_or_recover().services.is_none().then(|| self.services_database());
        let next = {
            let mut sockets = self.shared.socket_mgr.lock_or_recover();
            if let Some(db) = fresh { sockets.services = Some(db); }
            let i = sockets.serv_cursor;
            let entry = sockets.services.as_ref().and_then(|v| v.get(i).cloned());
            if entry.is_some() { sockets.serv_cursor += 1; }
            entry
        };
        next.map_or(0, |(name, port, proto)| self.write_servent_to_scratch(&name, port, &proto))
    }

    /// endservent: forget the database and its place.
    pub fn net_endservent(&self) -> u32 {
        let mut sockets = self.shared.socket_mgr.lock_or_recover();
        sockets.services = None;
        sockets.serv_cursor = 0;
        0
    }

    // ── The host and network databases, the resolver (resolver.rs) ─────

    /// sethostent(stayopen): read `%ETC%\HOSTS`, else the host's
    /// `/etc/hosts`, and start at its first entry.
    pub fn net_sethostent(&self) -> u32 {
        let text = self.etc_file(ETC_HOSTS).unwrap_or_else(|| super::resolver::read_bounded("/etc/hosts"));
        let hosts = super::resolver::parse_hosts_names(&text);
        let mut sockets = self.shared.socket_mgr.lock_or_recover();
        sockets.hosts = Some(hosts);
        sockets.host_cursor = 0;
        0
    }

    /// gethostent: the next host with its aliases, or 0 at the end.
    pub fn net_gethostent(&self) -> u32 {
        if self.shared.socket_mgr.lock_or_recover().hosts.is_none() { self.net_sethostent(); }
        let next = {
            let mut sockets = self.shared.socket_mgr.lock_or_recover();
            let i = sockets.host_cursor;
            let entry = sockets.hosts.as_ref().and_then(|v| v.get(i).cloned());
            if entry.is_some() { sockets.host_cursor += 1; }
            entry
        };
        next.map_or(0, |(names, ip)| self.write_hostent(&names[0], &names[1..], &[ip]))
    }

    /// endhostent: forget the database and its place.
    pub fn net_endhostent(&self) -> u32 {
        let mut sockets = self.shared.socket_mgr.lock_or_recover();
        sockets.hosts = None;
        sockets.host_cursor = 0;
        0
    }

    /// `%ETC%\NETWORKS`, else the host's `/etc/networks`.
    fn host_networks(&self) -> Vec<(String, u32)> {
        let text = self.etc_file(ETC_NETWORKS).unwrap_or_else(|| super::resolver::read_bounded("/etc/networks"));
        super::resolver::parse_networks(&text)
    }

    /// setnetent(stayopen): read the networks database.
    pub fn net_setnetent(&self) -> u32 {
        let nets = self.host_networks();
        let mut sockets = self.shared.socket_mgr.lock_or_recover();
        sockets.networks = Some(nets);
        sockets.net_cursor = 0;
        0
    }

    /// getnetent: the next network, or 0 at the end.
    pub fn net_getnetent(&self) -> u32 {
        if self.shared.socket_mgr.lock_or_recover().networks.is_none() { self.net_setnetent(); }
        let next = {
            let mut sockets = self.shared.socket_mgr.lock_or_recover();
            let i = sockets.net_cursor;
            let entry = sockets.networks.as_ref().and_then(|v| v.get(i).cloned());
            if entry.is_some() { sockets.net_cursor += 1; }
            entry
        };
        next.map_or(0, |(name, net)| self.write_netent_to_scratch(&name, net))
    }

    /// endnetent: forget the database and its place.
    pub fn net_endnetent(&self) -> u32 {
        let mut sockets = self.shared.socket_mgr.lock_or_recover();
        sockets.networks = None;
        sockets.net_cursor = 0;
        0
    }

    /// getnetbyname(name): the network of that name, or 0.
    pub fn net_getnetbyname(&self, p: u32) -> u32 {
        let name = self.read_guest_string(p);
        self.host_networks().into_iter().find(|(n, _)| *n == name)
            .map_or(0, |(n, net)| self.write_netent_to_scratch(&n, net))
    }

    /// getnetbyaddr(net, type): the network of that number (AF_INET), or 0.
    pub fn net_getnetbyaddr(&self, net: u32, kind: u32) -> u32 {
        if kind != libc::AF_INET as u32 { return 0; }
        self.host_networks().into_iter().find(|&(_, n)| n == net)
            .map_or(0, |(n, net)| self.write_netent_to_scratch(&n, net))
    }

    /// The resolver's name servers and search list: `%ETC%\RESOLV2` when the
    /// program has one (as OS/2 TCP/IP 4.x reads it, the format of
    /// `resolv.conf`) and it names a server, else the host's
    /// `/etc/resolv.conf`.
    fn resolver_config(&self) -> (Vec<std::net::SocketAddr>, Vec<String>) {
        if let Some(text) = self.etc_file(ETC_RESOLV2) {
            let own = super::resolver::resolver_of(&text);
            if !own.0.is_empty() { return own; }
        }
        super::resolver::host_resolver()
    }

    /// `%ETC%\RESOLV2`'s name servers and search list, when it names a
    /// server (None otherwise: the host's resolver answers).
    pub(crate) fn own_resolver(&self) -> Option<(Vec<std::net::SocketAddr>, Vec<String>)> {
        let own = super::resolver::resolver_of(&self.etc_file(ETC_RESOLV2)?);
        (!own.0.is_empty()).then_some(own)
    }

    /// Whether `SET USE_HOSTS_FIRST=1` asks for `%ETC%\HOSTS` before the
    /// name servers (IBM's TCP/IP reference, `gethostbyname`).
    pub(crate) fn hosts_first(&self) -> bool {
        self.environment_value("USE_HOSTS_FIRST").is_some_and(|v| v.trim() == "1")
    }

    /// One query of `qtype` for each name of the search list in turn to
    /// `servers`: the name asked and the records of the first answer with
    /// records of that type, or the `h_errno` of the last answer.
    pub(crate) fn dns_ask(&self, servers: &[std::net::SocketAddr], search: &[String], name: &str, qtype: u16)
        -> Result<(String, super::resolver::Answers), u32> {
        let stop = || self.interrupted() || self.shutting_down();
        let mut error = HOST_NOT_FOUND;
        for candidate in super::resolver::search_names(name, search) {
            let id = super::resolver::random_query_id();
            let Some(q) = super::resolver::make_query(id, candidate.as_bytes(), super::resolver::CLASS_IN, qtype) else {
                error = NO_RECOVERY;
                continue;
            };
            let Some(a) = super::resolver::exchange(&q, servers, super::resolver::server_wait(), &stop) else {
                error = TRY_AGAIN;
                continue;
            };
            let Some(records) = super::resolver::parse_answers(&a, id) else { error = TRY_AGAIN; continue };
            let count = (records.addrs.len() + records.ptrs.len()) as u16;
            match answer_error(Some((records.rcode, count))) {
                None => return Ok((candidate, records)),
                Some(e) => error = e,
            }
        }
        Err(error)
    }

    /// res_init: nothing to read ahead (every resolver call reads
    /// `/etc/resolv.conf`, or `%ETC%\RESOLV2`); 0.
    pub fn net_res_init(&self) -> u32 { 0 }

    /// res_mkquery(op, dname, class, type, data, datalen, newrr, buf,
    /// buflen): a standard query for `dname` (QUERY), or an inverse query
    /// for the record data at `data` (IQUERY, RFC 1035 §6.4), in `buf`; its
    /// length, or -1 (another op, a bad name, a buffer too small).
    pub fn net_res_mkquery(&self, a: &[u32; 10]) -> u32 {
        const FAIL: u32 = u32::MAX;
        let (op, dname, class, qtype, data, datalen, buf, buflen) = (a[0], a[1], a[2], a[3], a[4], a[5], a[7], a[8]);
        let id = super::resolver::random_query_id();
        let q = match op {
            super::resolver::QUERY => {
                // A single label gets the default domain (RES_DEFNAMES, on
                // by default: the reference's res_mkquery).
                let mut name = self.read_guest_string(dname);
                if !name.contains('.') && !name.is_empty()
                    && let Some(domain) = self.resolver_config().1.first() {
                    name = format!("{name}.{domain}");
                }
                super::resolver::make_query(id, name.as_bytes(), class as u16, qtype as u16)
            }
            super::resolver::IQUERY => {
                if datalen as usize > super::resolver::MAX_UDP_MESSAGE { return FAIL; }
                let Some(bytes) = self.guest_read_buffer(data, datalen as usize) else { return FAIL };
                super::resolver::make_inverse_query(id, class as u16, qtype as u16, &bytes)
            }
            _ => None,
        };
        let Some(q) = q else { return FAIL };
        if q.len() > buflen as usize || self.guest_write_bytes(buf, &q).is_none() { return FAIL; }
        q.len() as u32
    }

    /// The message at `msg` (`len` bytes) sent to the host's name servers;
    /// the answer, or None (with `SOCETIMEDOUT`).
    fn res_exchange(&self, msg: &[u8]) -> Option<Vec<u8>> {
        let (servers, _) = self.resolver_config();
        let stop = || self.interrupted() || self.shutting_down();
        let answer = super::resolver::exchange(msg, &servers, super::resolver::server_wait(), &stop);
        if answer.is_none() { set_sock_error(super::tcpip::SOCE_TIMEDOUT); }
        answer
    }

    /// res_send(msg, msglen, answer, anslen): the message sent, the answer
    /// (cut to `anslen`) at `answer`; its whole length, or -1.
    pub fn net_res_send(&self, msg: u32, msglen: u32, answer: u32, anslen: u32) -> u32 {
        if msglen as usize > super::resolver::MAX_UDP_MESSAGE { return u32::MAX; }
        let Some(m) = self.guest_read_buffer(msg, msglen as usize) else { return u32::MAX };
        let Some(a) = self.res_exchange(&m) else { return u32::MAX };
        let n = a.len().min(anslen as usize);
        if self.guest_write_bytes(answer, &a[..n]).is_none() { return u32::MAX; }
        a.len() as u32
    }

    /// One query for `name`: the answer's length at `answer`, or -1 with
    /// `h_errno` (`HOST_NOT_FOUND` for NXDOMAIN, `NO_DATA` for none of the
    /// type, `TRY_AGAIN` without an answer, `NO_RECOVERY` for other errors).
    fn res_query_name(&self, name: &str, class: u32, qtype: u32, answer: u32, anslen: u32) -> u32 {
        let id = super::resolver::random_query_id();
        let set = |e: u32| { set_host_error(e); u32::MAX };
        let Some(q) = super::resolver::make_query(id, name.as_bytes(), class as u16, qtype as u16) else { return set(NO_RECOVERY) };
        let Some(a) = self.res_exchange(&q) else { return set(TRY_AGAIN) };
        let n = a.len().min(anslen as usize);
        if self.guest_write_bytes(answer, &a[..n]).is_none() { return set(NO_RECOVERY); }
        match answer_error(super::resolver::answer_status(&a, id)) {
            None => a.len() as u32,
            Some(e) => set(e),
        }
    }

    /// res_query(dname, class, type, answer, anslen).
    pub fn net_res_query(&self, dname: u32, class: u32, qtype: u32, answer: u32, anslen: u32) -> u32 {
        let name = self.read_guest_string(dname);
        self.res_query_name(&name, class, qtype, answer, anslen)
    }

    /// res_search(dname, class, type, answer, anslen): res_query on each
    /// name of the search list (`resolver::search_names`); the first answer.
    pub fn net_res_search(&self, dname: u32, class: u32, qtype: u32, answer: u32, anslen: u32) -> u32 {
        let name = self.read_guest_string(dname);
        let (_, search) = self.resolver_config();
        let before = super::sock_errors::errors();
        for candidate in super::resolver::search_names(&name, &search) {
            let r = self.res_query_name(&candidate, class, qtype, answer, anslen);
            if r != u32::MAX {
                // The names before it failed, the call did not.
                super::sock_errors::put_back(before);
                return r;
            }
        }
        u32::MAX
    }

    /// res_querydomain(name, domain, class, type, answer, anslen): res_query
    /// of `name.domain` (`name` when `domain` is NULL).
    pub fn net_res_querydomain(&self, a: &[u32; 10]) -> u32 {
        let name = self.read_guest_string(a[0]);
        let full = if a[1] == 0 { name } else { format!("{}.{}", name.trim_end_matches('.'), self.read_guest_string(a[1])) };
        self.res_query_name(&full, a[2], a[3], a[4], a[5])
    }

    /// dn_expand: unpack the name at `comp` of the message `[msg, eom)`
    /// into `exp` (at most `length` bytes with the NUL); the bytes the
    /// name takes at `comp`, or -1.
    pub fn net_dn_expand(&self, msg: u32, eom: u32, comp: u32, exp: u32, length: u32) -> u32 {
        const FAIL: u32 = u32::MAX;
        if comp < msg || comp >= eom || eom - msg > super::tcpip::MAX_MESSAGE { return FAIL; }
        let Some(bytes) = self.guest_read_buffer(msg, (eom - msg) as usize) else { return FAIL };
        let Some((mut name, used)) = expand_name(&bytes, (comp - msg) as usize) else { return FAIL };
        name.push(0);
        if name.len() > length as usize || self.guest_write_bytes(exp, &name).is_none() { return FAIL; }
        used as u32
    }

    /// dn_skipname: the bytes of the packed name at `comp` before `eom`, or -1.
    pub fn net_dn_skipname(&self, comp: u32, eom: u32) -> u32 {
        if comp >= eom || eom - comp > super::tcpip::MAX_MESSAGE { return u32::MAX; }
        let Some(bytes) = self.guest_read_buffer(comp, (eom - comp) as usize) else { return u32::MAX };
        skip_name(&bytes, 0).map_or(u32::MAX, |n| n as u32)
    }

    /// The names a `dnptrs` list points to, from `first` (a slot's
    /// address) up to its NULL or `lastdnptr` (at most `MAX_DNPTRS`, with
    /// checked arithmetic, security audit 2026-11-25): the entries, and the
    /// address of the NULL slot when one is there before `lastdnptr`.
    fn dnptrs_entries(&self, first: u32, lastdnptr: u32) -> (Vec<u32>, Option<u32>) {
        let mut entries = Vec::new();
        let mut slot = Some(first);
        for _ in 0..MAX_DNPTRS {
            let Some(at) = slot.filter(|&s| s < lastdnptr) else { break };
            match self.guest_read::<u32>(at) {
                Some(0) => return (entries, Some(at)),
                Some(p) => { entries.push(p); slot = at.checked_add(4); }
                None => break,
            }
        }
        (entries, None)
    }

    /// The bytes of a message from `msg` up to `end` (at most
    /// `MAX_MESSAGE`), or None.
    fn dns_message(&self, msg: u32, end: u32) -> Option<Vec<u8>> {
        let len = end.checked_sub(msg)?;
        if len > super::tcpip::MAX_MESSAGE { return None; }
        self.guest_read_buffer(msg, len as usize)
    }

    /// dn_comp: pack the dotted name at `exp` into `comp` (at most `length`
    /// bytes); the packed length, or -1. With a `dnptrs` list (its first
    /// entry the message's start, then earlier names, NULL-ended before
    /// `lastdnptr`), the longest suffix of the name that is one of those
    /// names becomes a pointer to it, and the labels written are added to
    /// the list as room allows (searched but not added to with `lastdnptr`
    /// NULL), as IBM's
    /// TCP/IP reference describes it (round eight C4).
    pub fn net_dn_comp(&self, exp: u32, comp: u32, length: u32, dnptrs: u32, lastdnptr: u32) -> u32 {
        const FAIL: u32 = u32::MAX;
        let Some(name) = self.net_string(exp) else { return FAIL };
        // The message (its start the list's first entry) and its earlier
        // names; none without a list.
        let start = if dnptrs == 0 { None } else { self.guest_read::<u32>(dnptrs).filter(|&m| m != 0 && m <= comp) };
        let (msg, entries, null_slot) = match start {
            Some(m) => {
                // With `lastdnptr` NULL the list is still searched, up to
                // its NULL, and only not added to, as BIND's dn_comp does
                // (code review of round eight group C).
                let (entries, null_slot) = match dnptrs.checked_add(4) {
                    Some(first) if lastdnptr != 0 => self.dnptrs_entries(first, lastdnptr),
                    Some(first) => (self.dnptrs_entries(first, u32::MAX).0, None),
                    None => (Vec::new(), None),
                };
                (self.dns_message(m, comp).map(|b| (m, b)), entries, null_slot)
            }
            None => (None, Vec::new(), None),
        };
        let packed = match &msg {
            Some((m, bytes)) => {
                let ptrs: Vec<usize> = entries.iter().filter_map(|&p| p.checked_sub(*m).map(|o| o as usize)).collect();
                super::resolver::compress_name(&name, bytes, bytes.len(), &ptrs)
            }
            None => pack_name(&name).map(|p| (p, Vec::new())),
        };
        let Some((packed, labels)) = packed else { return FAIL };
        if packed.len() > length as usize || self.guest_write_bytes(comp, &packed).is_none() { return FAIL; }
        // The labels written join the list, before its end marker.
        if let (Some((m, _)), Some(mut slot)) = (msg, null_slot) {
            for off in labels {
                let Some(next) = slot.checked_add(4).filter(|&n| n < lastdnptr) else { break };
                let Some(addr) = m.checked_add(off as u32) else { break };
                if !self.guest_output_ok(slot, 8) { break; }
                self.write_out::<u32>(slot, addr);
                self.write_out::<u32>(next, 0);
                slot = next;
            }
        }
        packed.len() as u32
    }

    /// dn_find(exp_dn, msg, dnptrs, lastdnptr): the offset from `msg` of
    /// the name among those `dnptrs` lists (from its first name, NULL-ended
    /// before `lastdnptr`) that is `exp_dn`, letters' case ignored; -1 for
    /// none (round eight C4).
    pub fn net_dn_find(&self, exp: u32, msg: u32, dnptrs: u32, lastdnptr: u32) -> u32 {
        const FAIL: u32 = u32::MAX;
        let Some(name) = self.net_string(exp) else { return FAIL };
        if dnptrs == 0 { return FAIL; }
        let (entries, _) = self.dnptrs_entries(dnptrs, lastdnptr);
        // The message up to the last name, then as much of that name as
        // can be read (a name takes at most MAX_DNAME + 1 bytes; its
        // pointers lead only to earlier bytes).
        let Some(last) = entries.iter().copied().filter(|&p| p >= msg).max() else { return FAIL };
        let Some(mut bytes) = self.dns_message(msg, last) else { return FAIL };
        for i in 0..=MAX_DNAME as u32 {
            match last.checked_add(i).and_then(|at| self.guest_read::<u8>(at)) {
                Some(b) => bytes.push(b),
                None => break,
            }
        }
        let ptrs: Vec<usize> = entries.iter().filter_map(|&p| p.checked_sub(msg).map(|o| o as usize)).collect();
        super::resolver::find_name(&name, &bytes, &ptrs).map_or(FAIL, |o| o as u32)
    }

    /// _getshort / _getlong: a big-endian 16- / 32-bit value at `p`.
    pub fn net_get_be(&self, p: u32, size: u32) -> u32 {
        match size {
            2 => self.guest_read::<u16>(p).map_or(0, |v| u32::from(u16::from_be(v))),
            _ => self.guest_read::<u32>(p).map_or(0, u32::from_be),
        }
    }

    /// putshort / putlong: store `v` big-endian at `p`.
    pub fn net_put_be(&self, v: u32, p: u32, size: u32) -> u32 {
        match size {
            // best effort: putshort / putlong return nothing (void in
            // <arpa/nameser.h>), so a failed store has no way to be told.
            2 => { let _ = self.guest_write::<u16>(p, (v as u16).to_be()); }
            _ => { let _ = self.guest_write::<u32>(p, v.to_be()); } // best effort: as above
        }
        0
    }

    /// ioctl (SO32DLL): `FIONBIO`, `FIONREAD` and `SIOCATMARK` on a socket,
    /// and the interface list (`netif.rs`, ADR-0181); other requests fail
    /// with `SOCEINVAL`.
    pub fn net_ioctl(&self, s: u32, cmd: u32, data: u32) -> u32 {
        use super::tcpip::{SOCE_FAULT, SOCE_INVAL};
        debug!("ioctl(s=0x{s:X}, cmd=0x{cmd:08X})");
        let Some(sock) = self.socket_fd(s) else { return u32::MAX };
        if let Some((req, old)) = super::netif::interface_ioctl(cmd) {
            return self.net_interface_ioctl(req, old, data, false);
        }
        let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
        let Some(req) = socket_ioctl(cmd) else { return self.socket_failure(SOCE_INVAL) };
        let result = match req {
            SocketIoctl::NonBlocking => {
                let Some(on) = self.guest_read::<u32>(data) else { return self.socket_failure(SOCE_FAULT) };
                sock.set_nonblocking(on != 0);
                0
            }
            SocketIoctl::BytesWaiting | SocketIoctl::AtMark => {
                let mut value: libc::c_int = 0;
                let request = if req == SocketIoctl::BytesWaiting { libc::FIONREAD } else { LINUX_SIOCATMARK };
                // SAFETY: both requests write one int to a live local.
                let rc = unsafe { libc::ioctl(fd, request, &mut value) };
                if rc == 0 && self.guest_write::<i32>(data, value).is_none() { return self.socket_failure(SOCE_FAULT); }
                rc
            }
        };
        self.socket_result(result)
    }

    /// An interface request (`netif.rs`): `SIOCGIFCONF` fills the
    /// `ifconf`'s buffer with whole `ifreq`s and sets `ifc_len` to the bytes
    /// written; the others answer for the `ifreq`'s named interface
    /// (`SOCENXIO` for none, `SOCEADDRNOTAVAIL` for a broadcast address it
    /// has not). Sockaddrs in the process's layout, BSD 4.3's for an
    /// `OSIOCGIF*` request.
    /// An interface request on `data`, a `struct ifreq` or `struct ifconf`
    /// as a 32-bit program lays it out, or with `wide` as a WE program does
    /// (TCPIP64, ADR-0181 addendum): there `ifconf` is a `long` length and
    /// an 8-byte pointer (16 bytes), and `ifr_flags` a `long`, 8 bytes.
    pub(crate) fn net_interface_ioctl(&self, req: super::netif::IfRequest, old: bool, data: u32, wide: bool) -> u32 {
        use super::netif::{self as netif, IfRequest, IFNAMSIZ};
        use super::tcpip::{SOCE_ADDRNOTAVAIL, SOCE_FAULT, SOCE_INVAL, SOCE_NXIO};
        let layout = if old { super::sockaddr::Layout::Bsd43 } else { self.sockaddr_layout() };
        let ifaces = netif::host_interfaces();
        if req == IfRequest::Conf {
            let (len, buf) = if wide {
                match (self.guest_read::<i64>(data), self.guest_read::<u64>(data.wrapping_add(8))) {
                    (Some(len), Some(buf)) => (len, buf),
                    _ => return self.socket_failure(SOCE_FAULT),
                }
            } else {
                match (self.guest_read::<i32>(data), self.guest_read::<u32>(data.wrapping_add(4))) {
                    (Some(len), Some(buf)) => (i64::from(len), u64::from(buf)),
                    _ => return self.socket_failure(SOCE_FAULT),
                }
            };
            let Ok(room) = usize::try_from(len) else { return self.socket_failure(SOCE_INVAL) };
            // A WE program's buffer: below 4 GB or in its high-memory
            // window (ADR-0187).
            let buf = if wide { self.we_lower(buf) } else { u32::try_from(buf).ok() };
            let Some(buf) = buf else { return self.socket_failure(SOCE_FAULT) };
            let entries = netif::ifconf_entries(&ifaces, layout, room);
            let written = entries.len() as i64;
            let len_ok = if wide { self.guest_write::<i64>(data, written) } else { self.guest_write::<i32>(data, written as i32) };
            if (!entries.is_empty() && self.guest_write_bytes(buf, &entries).is_none()) || len_ok.is_none() {
                return self.socket_failure(SOCE_FAULT);
            }
            return self.socket_result(0);
        }
        let name = self.guest_read_buffer(data, IFNAMSIZ).unwrap_or_default();
        if name.len() < IFNAMSIZ { return self.socket_failure(SOCE_FAULT); }
        let Some(iface) = netif::find(&ifaces, &name) else { return self.socket_failure(SOCE_NXIO) };
        let Some(mut value) = netif::ifreq_value(iface, req, layout) else { return self.socket_failure(SOCE_ADDRNOTAVAIL) };
        // A WE program's `ifr_flags` is a `long`: its upper half cleared.
        if wide && req == IfRequest::Flags { value.resize(8, 0); }
        if self.guest_write_bytes(data.wrapping_add(IFNAMSIZ as u32), &value).is_none() { return self.socket_failure(SOCE_FAULT); }
        self.socket_result(0)
    }

    /// The guest `iovec`s at `iov`: (base, len) each, at most `MAX_IOVEC`
    /// and `MAX_IOVEC_BYTES` in all.
    /// `Err` holds the socket error: `SOCEINVAL` for a bad count or sum,
    /// `SOCEFAULT` for an array that cannot be read.
    fn net_iovecs(&self, iov: u32, count: u32) -> Result<Vec<(u32, u32)>, i32> {
        use super::tcpip::{SOCE_FAULT, SOCE_INVAL};
        if count == 0 || count > MAX_IOVEC { return Err(SOCE_INVAL); }
        let mut out = Vec::new();
        let mut total = 0u64;
        for i in 0..count {
            let at = iov.checked_add(i * IOVEC_SIZE).ok_or(SOCE_FAULT)?;
            let (Some(base), Some(len)) = (self.guest_read::<u32>(at), self.guest_read::<u32>(at.wrapping_add(4))) else { return Err(SOCE_FAULT) };
            total += u64::from(len);
            if total > MAX_IOVEC_BYTES { return Err(SOCE_INVAL); }
            out.push((base, len));
        }
        Ok(out)
    }

    /// Whether the program may write every buffer of `vecs`.
    fn net_iovecs_writable(&self, vecs: &[(u32, u32)]) -> bool {
        vecs.iter().all(|&(base, len)| len == 0 || self.guest_output_ok(base, len as usize))
    }

    /// The bytes of `vecs`, one after another; `None` when some cannot be
    /// read.
    fn net_gather(&self, vecs: &[(u32, u32)]) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        for &(base, len) in vecs { data.extend_from_slice(&self.guest_read_buffer(base, len as usize)?); }
        Some(data)
    }

    /// `data` spread over `vecs`; `None` when some cannot be written.
    fn net_scatter(&self, vecs: &[(u32, u32)], data: &[u8]) -> Option<()> {
        let mut rest = data;
        for &(base, len) in vecs {
            let (part, tail) = rest.split_at(rest.len().min(len as usize));
            if !part.is_empty() { self.guest_write_bytes(base, part)?; }
            rest = tail;
        }
        Some(())
    }

    /// writev: send the `iovec`s' bytes as one `send`, and move them past
    /// what was sent, as `sendmsg` does.
    pub fn net_writev(&self, s: u32, iov: u32, count: u32) -> u32 {
        let vecs = match self.net_iovecs(iov, count) { Ok(v) => v, Err(e) => return self.socket_failure(e) };
        let data = self.net_gather(&vecs).filter(|_| self.guest_output_ok(iov, count as usize * IOVEC_SIZE as usize));
        let Some(data) = data else { return self.socket_failure(super::tcpip::SOCE_FAULT) };
        let sent = self.socket_send_bytes(s, &data);
        if sent != super::tcpip::SOCK_ERROR && !self.net_advance_iovecs(iov, &vecs, sent) {
            return self.socket_failure(super::tcpip::SOCE_FAULT);
        }
        sent
    }

    /// The `msghdr` at `msg` (TCP/IP 4.0's layout): its words, or `None`
    /// when it cannot be read.
    fn net_msghdr(&self, msg: u32) -> Option<[u32; MSGHDR_SIZE / 4]> {
        let b = self.guest_read_bytes(msg, MSGHDR_SIZE)?;
        let mut w = [0u32; MSGHDR_SIZE / 4];
        for (i, c) in b.as_chunks::<4>().0.iter().enumerate() { w[i] = u32::from_le_bytes(*c); }
        Some(w)
    }

    /// The `iovec`s at `iov` moved past `done` bytes, as the TCP/IP
    /// Programming Reference says `sendmsg`, `recvmsg`, `writev` and `readv`
    /// leave them: each
    /// `iov_base` at the next byte not yet sent or received, each `iov_len`
    /// less what was. FALSE when they cannot be written.
    fn net_advance_iovecs(&self, iov: u32, vecs: &[(u32, u32)], mut done: u32) -> bool {
        for (i, &(base, len)) in vecs.iter().enumerate() {
            if done == 0 { break; }
            let taken = done.min(len);
            let at = iov.wrapping_add(i as u32 * IOVEC_SIZE);
            if self.guest_write::<u32>(at, base.wrapping_add(taken)).is_none()
                || self.guest_write::<u32>(at.wrapping_add(4), len - taken).is_none() { return false; }
            done -= taken;
        }
        true
    }

    /// sendmsg (TCP/IP Programming Reference; TCP/IP 4.0's `msghdr`): the
    /// `msg_iov` bytes as one send, to `msg_name` (a `sockaddr_in`) when it
    /// is given, else to the connected peer; the `iovec`s are moved past
    /// what was sent. Warpine's own (unverified): access rights
    /// (`msg_accrightslen` not 0) are `SOCEOPNOTSUPP`.
    pub fn net_sendmsg(&self, s: u32, msg: u32, flags: u32) -> u32 {
        use super::tcpip::{SOCE_FAULT, SOCE_OPNOTSUPP};
        let Some(m) = self.net_msghdr(msg) else { return self.socket_failure(SOCE_FAULT) };
        let w = |off: u32| m[(off / 4) as usize];
        if w(MSGHDR_ACCRIGHTSLEN) != 0 { return self.socket_failure(SOCE_OPNOTSUPP); }
        let (iov, count) = (w(MSGHDR_IOV), w(MSGHDR_IOVLEN));
        let vecs = match self.net_iovecs(iov, count) { Ok(v) => v, Err(e) => return self.socket_failure(e) };
        let data = self.net_gather(&vecs).filter(|_| self.guest_output_ok(iov, count as usize * IOVEC_SIZE as usize));
        let Some(data) = data else { return self.socket_failure(SOCE_FAULT) };
        let addr = if w(MSGHDR_NAME) != 0 && w(MSGHDR_NAMELEN) > 0 {
            match self.sockaddr_for(w(MSGHDR_NAME), w(MSGHDR_NAMELEN)) {
                Ok(a) => Some(a),
                Err(e) => return self.socket_failure(e),
            }
        } else { None };
        let sent = self.socket_send_to(s, &data, flags, addr.as_deref());
        if sent != super::tcpip::SOCK_ERROR && !self.net_advance_iovecs(iov, &vecs, sent) {
            return self.socket_failure(SOCE_FAULT);
        }
        sent
    }

    /// recvmsg (TCP/IP Programming Reference; TCP/IP 4.0's `msghdr`): one
    /// receive of up to the `iovec`s' total, spread over them and moving
    /// them past it; the sender written to `msg_name` (cut to
    /// `msg_namelen`, which then holds the whole length) when it is given.
    /// Warpine's own (unverified): no access rights are received
    /// (`msg_accrightslen` set to 0).
    pub fn net_recvmsg(&self, s: u32, msg: u32, flags: u32) -> u32 {
        use super::tcpip::SOCE_FAULT;
        let Some(m) = self.net_msghdr(msg) else { return self.socket_failure(SOCE_FAULT) };
        let w = |off: u32| m[(off / 4) as usize];
        let (iov, count) = (w(MSGHDR_IOV), w(MSGHDR_IOVLEN));
        let vecs = match self.net_iovecs(iov, count) { Ok(v) => v, Err(e) => return self.socket_failure(e) };
        // Every output before the datagram is taken (ADR-0193 rule 6).
        let (name, namelen) = (w(MSGHDR_NAME), w(MSGHDR_NAMELEN));
        let name_room = (namelen as usize).min(super::tcpip::MAX_GUEST_SOCKADDR);
        if !self.net_iovecs_writable(&vecs) || !self.guest_output_ok(iov, count as usize * IOVEC_SIZE as usize)
            || !self.guest_output_ok(msg, MSGHDR_SIZE) || (name != 0 && name_room > 0 && !self.guest_output_ok(name, name_room)) {
            return self.socket_failure(SOCE_FAULT);
        }
        let total: u32 = vecs.iter().map(|v| v.1).sum();
        let (data, from) = match self.socket_recv_from(s, total as usize, flags) {
            Ok(r) => r,
            Err(rc) => return rc,
        };
        if self.net_scatter(&vecs, &data).is_none() || !self.net_advance_iovecs(iov, &vecs, data.len() as u32) { return self.socket_failure(SOCE_FAULT); }
        if name != 0 {
            let cut = from.len().min(namelen as usize);
            if self.guest_write_bytes(name, &from[..cut]).is_none()
                || self.guest_write::<u32>(msg.wrapping_add(MSGHDR_NAMELEN), from.len() as u32).is_none() {
                return self.socket_failure(SOCE_FAULT);
            }
        }
        if self.guest_write::<u32>(msg.wrapping_add(MSGHDR_ACCRIGHTSLEN), 0).is_none() {
            return self.socket_failure(SOCE_FAULT);
        }
        data.len() as u32
    }

    /// readv: one `recv` of up to the `iovec`s' total, spread over them;
    /// they are moved past it, as `recvmsg` moves them.
    pub fn net_readv(&self, s: u32, iov: u32, count: u32) -> u32 {
        let vecs = match self.net_iovecs(iov, count) { Ok(v) => v, Err(e) => return self.socket_failure(e) };
        if !self.net_iovecs_writable(&vecs) || !self.guest_output_ok(iov, count as usize * IOVEC_SIZE as usize) {
            return self.socket_failure(super::tcpip::SOCE_FAULT);
        }
        let total: u32 = vecs.iter().map(|v| v.1).sum();
        let data = match self.socket_recv_bytes(s, total as usize) {
            Ok(d) => d,
            Err(rc) => return rc,
        };
        if self.net_scatter(&vecs, &data).is_none() || !self.net_advance_iovecs(iov, &vecs, data.len() as u32) {
            return self.socket_failure(super::tcpip::SOCE_FAULT);
        }
        data.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name server on 127.0.0.1 answering `count` queries: `www.example.org`
    /// with a CNAME to `web.example.org` and its address 10.0.0.1, the
    /// reverse name of 10.0.0.1 with that name, every other name NXDOMAIN.
    fn test_name_server(count: usize) -> (std::net::SocketAddr, std::thread::JoinHandle<Vec<String>>) {
        use super::super::resolver::{CLASS_IN, TYPE_A, TYPE_PTR};
        let sock = std::net::UdpSocket::bind("127.0.0.1:0").expect("a local port");
        let addr = sock.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut asked = Vec::new();
            let mut buf = [0u8; 512];
            for _ in 0..count {
                let Ok((n, from)) = sock.recv_from(&mut buf) else { break };
                let q = &buf[..n];
                let (name, used) = expand_name(q, 12).expect("a question");
                let name = String::from_utf8(name).unwrap().to_ascii_lowercase();
                asked.push(name.clone());
                let question = &q[12..12 + used + 4];
                let mut a = vec![q[0], q[1], 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0];
                a.extend(question);
                let mut answers = 0u16;
                let mut rr = |a: &mut Vec<u8>, kind: u16, data: &[u8]| {
                    a.extend([0xC0, 12]);
                    a.extend(kind.to_be_bytes());
                    a.extend(CLASS_IN.to_be_bytes());
                    a.extend([0, 0, 0, 60]);
                    a.extend((data.len() as u16).to_be_bytes());
                    a.extend(data);
                    answers += 1;
                };
                match name.as_str() {
                    "www.example.org" => {
                        rr(&mut a, 5, &pack_name(b"web.example.org").unwrap());
                        let web = pack_name(b"web.example.org").unwrap();
                        a.extend(&web);
                        a.extend(TYPE_A.to_be_bytes());
                        a.extend(CLASS_IN.to_be_bytes());
                        a.extend([0, 0, 0, 60, 0, 4, 10, 0, 0, 1]);
                        answers += 1;
                    }
                    "1.0.0.10.in-addr.arpa" => rr(&mut a, TYPE_PTR, &pack_name(b"web.example.org").unwrap()),
                    _ => a[3] = 0x83,
                }
                a[6..8].copy_from_slice(&answers.to_be_bytes());
                let _ = sock.send_to(&a, from);
            }
            asked
        });
        (addr, server)
    }

    /// gethostbyname's and gethostbyaddr's queries to `%ETC%\RESOLV2`'s
    /// servers (round eight C4): the search list tried in order, the CNAME
    /// chain followed, a PTR answer read, NXDOMAIN as HOST_NOT_FOUND.
    #[test]
    fn name_server_queries_follow_the_search_list() {
        use super::super::resolver::{host_from_answers, TYPE_A, TYPE_PTR};
        let l = super::super::Loader::new_mock();
        let (server, asked) = test_name_server(4);
        let search = vec!["none.test".to_string(), "example.org".to_string()];
        let (name, records) = l.dns_ask(&[server], &search, "www", TYPE_A).expect("found through the search list");
        assert_eq!(name, "www.example.org");
        let (official, aliases, addrs) = host_from_answers(&name, &records).unwrap();
        assert_eq!((official.as_str(), aliases, addrs), ("web.example.org", vec!["www.example.org".to_string()], vec![[10, 0, 0, 1]]));
        let (_, records) = l.dns_ask(&[server], &[], "1.0.0.10.in-addr.arpa.", TYPE_PTR).expect("a PTR answer");
        assert_eq!(records.ptrs[0].1, b"web.example.org".to_vec());
        assert_eq!(l.dns_ask(&[server], &[], "nothing.test.", TYPE_A).err(), Some(HOST_NOT_FOUND));
        assert_eq!(asked.join().unwrap(), ["www.none.test", "www.example.org", "1.0.0.10.in-addr.arpa", "nothing.test"]);
    }

    /// dn_comp compresses against the names its dnptrs list holds and adds
    /// the labels it wrote; dn_find finds a name among them (round eight
    /// C4, IBM's TCP/IP reference).
    #[test]
    fn dn_comp_compresses_and_dn_find_finds() {
        let l = super::super::Loader::new_mock();
        let (msg, exp, ptrs) = (0x9000u32, 0x9800u32, 0x9A00u32);
        let last = ptrs + 4 * 8;
        l.guest_write_bytes(msg, &[0; 12]).unwrap();
        l.guest_write::<u32>(ptrs, msg).unwrap();
        l.guest_write::<u32>(ptrs + 4, 0).unwrap();
        l.guest_write_bytes(exp, b"www.example.com\0").unwrap();
        assert_eq!(l.net_dn_comp(exp, msg + 12, 64, ptrs, last), 17, "in full the first time");
        let listed: Vec<u32> = (1..5).map(|i| l.guest_read::<u32>(ptrs + 4 * i).unwrap()).collect();
        assert_eq!(listed, vec![msg + 12, msg + 16, msg + 24, 0], "its three labels listed");
        l.guest_write_bytes(exp, b"mail.example.com\0").unwrap();
        assert_eq!(l.net_dn_comp(exp, msg + 29, 64, ptrs, last), 7);
        assert_eq!(l.guest_read_buffer(msg + 29, 7).unwrap(), vec![4, b'm', b'a', b'i', b'l', 0xC0, 16]);
        l.guest_write_bytes(exp, b"EXAMPLE.com\0").unwrap();
        assert_eq!(l.net_dn_find(exp, msg, ptrs + 4, last), 16);
        l.guest_write_bytes(exp, b"mail.example.com.\0").unwrap();
        assert_eq!(l.net_dn_find(exp, msg, ptrs + 4, last), 29, "the name just written");
        l.guest_write_bytes(exp, b"example.net\0").unwrap();
        assert_eq!(l.net_dn_find(exp, msg, ptrs + 4, last), u32::MAX);
        // No list: in full; a NULL lastdnptr: compressed against the list
        // up to its NULL, the list kept as it is.
        l.guest_write_bytes(exp, b"www.example.com\0").unwrap();
        assert_eq!(l.net_dn_comp(exp, msg + 64, 64, 0, 0), 17);
        let before: Vec<u32> = (1..7).map(|i| l.guest_read::<u32>(ptrs + 4 * i).unwrap()).collect();
        assert_eq!(l.net_dn_comp(exp, msg + 64, 64, ptrs, 0), 2, "a pointer to the listed name");
        assert_eq!(l.guest_read_buffer(msg + 64, 2).unwrap(), vec![0xC0, 12]);
        let after: Vec<u32> = (1..7).map(|i| l.guest_read::<u32>(ptrs + 4 * i).unwrap()).collect();
        assert_eq!(before, after, "nothing added");
    }

    /// res_mkquery's IQUERY: one answer record holding the data.
    #[test]
    fn res_mkquery_builds_an_inverse_query() {
        let l = super::super::Loader::new_mock();
        let (data, buf) = (0x9000u32, 0x9100u32);
        l.guest_write_bytes(data, &[192, 0, 2, 1]).unwrap();
        let a = [1, 0, 1, 1, data, 4, 0, buf, 64, 0];
        assert_eq!(l.net_res_mkquery(&a), 27);
        let q = l.guest_read_buffer(buf, 27).unwrap();
        assert_eq!((q[2], &q[4..8], &q[23..]), (0x08, &[0u8, 0, 0, 1][..], &[192u8, 0, 2, 1][..]));
        assert_eq!(l.net_res_mkquery(&[1, 0, 1, 1, data, 4, 0, buf, 20, 0]), u32::MAX, "a buffer too small");
        assert_eq!(l.net_res_mkquery(&[4, 0, 1, 1, data, 4, 0, buf, 64, 0]), u32::MAX, "another op");
    }

    /// The interface list through ioctl (ADR-0181): SIOCGIFCONF lists the
    /// loopback's ifreq, SIOCGIFFLAGS and SIOCGIFNETMASK answer for it by
    /// name, an unknown name is SOCENXIO.
    #[test]
    fn ioctl_gives_the_interface_list() {
        let l = super::super::Loader::new_mock();
        let s = l.so_socket(2, 2, 0);
        let (conf, buf, req) = (0x9000u32, 0x9100u32, 0x9800u32);
        l.guest_write::<i32>(conf, 32 * 64).unwrap();
        l.guest_write::<u32>(conf + 4, buf).unwrap();
        assert_eq!(l.net_ioctl(s, 0xC008_6924, conf), 0, "SIOCGIFCONF");
        let len = l.guest_read::<i32>(conf).unwrap() as u32;
        assert!(len > 0 && len.is_multiple_of(32), "{len}");
        let entries = l.guest_read_buffer(buf, len as usize).unwrap();
        let lo = entries.chunks(32).find(|e| e[20..24] == [127, 0, 0, 1]).expect("the loopback");
        assert_eq!(&lo[16..18], &[2, 0], "AF_INET, BSD 4.3");
        l.guest_write_bytes(req, &lo[..16]).unwrap();
        assert_eq!(l.net_ioctl(s, 0xC020_6911, req), 0, "SIOCGIFFLAGS");
        assert_ne!(l.guest_read::<u32>(req + 16).unwrap() & super::super::netif::IFF_LOOPBACK, 0);
        assert_eq!(l.net_ioctl(s, 0xC020_6925, req), 0, "SIOCGIFNETMASK");
        assert_eq!(l.guest_read_buffer(req + 20, 1).unwrap(), [255]);
        l.guest_write_bytes(req, b"nosuchif0\0").unwrap();
        assert_eq!(l.net_ioctl(s, 0xC020_6921, req), u32::MAX);
        assert_eq!(l.so_sock_errno(), super::super::tcpip::SOCBASEERR + 6);
        l.guest_write::<i32>(conf, 31).unwrap();
        assert_eq!(l.net_ioctl(s, 0xC008_6924, conf), 0);
        assert_eq!(l.guest_read::<i32>(conf), Some(0), "no whole entry fits");
        l.so_close(s);
    }

    /// sendmsg / recvmsg on TCP/IP 4.0's msghdr (TCP/IP Programming
    /// Reference): gathered and scattered over the iovecs, which move past
    /// what was sent or received; over UDP the address comes with it, cut
    /// to msg_namelen; access rights are refused.
    #[test]
    fn sendmsg_and_recvmsg_move_their_iovecs() {
        use std::net::{TcpListener, TcpStream, UdpSocket};
        use std::os::unix::io::IntoRawFd;
        let l = super::super::Loader::new_mock();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let b = listener.accept().unwrap().0;
        let (sa, sb) = {
            let mut m = l.shared.socket_mgr.lock_or_recover();
            (m.alloc(a.into_raw_fd()).unwrap(), m.alloc(b.into_raw_fd()).unwrap())
        };
        let mem = l.shared.mem_mgr.lock_or_recover().alloc(0x400).unwrap();
        let (msg, iov, data) = (mem, mem + 0x40, mem + 0x100);
        let w = |at: u32, v: u32| l.guest_write::<u32>(at, v).unwrap();
        let r = |at: u32| l.guest_read::<u32>(at).unwrap();
        l.guest_write_bytes(data, b"hello world").unwrap();
        // Two pieces: "hello " and "world"; no address (connected).
        for (i, v) in [data, 6, data + 6, 5].into_iter().enumerate() { w(iov + 4 * i as u32, v); }
        for (i, v) in [0, 0, iov, 2, 0, 0].into_iter().enumerate() { w(msg + 4 * i as u32, v); }
        assert_eq!(l.net_sendmsg(sa, msg, 0), 11);
        assert_eq!((r(iov), r(iov + 4), r(iov + 8), r(iov + 12)), (data + 6, 0, data + 11, 0), "moved past");
        // Received into 4 + 16 bytes: "hell" and "o world".
        let into = mem + 0x200;
        for (i, v) in [into, 4, into + 0x10, 16].into_iter().enumerate() { w(iov + 4 * i as u32, v); }
        for (i, v) in [0, 0, iov, 2, 0, 9].into_iter().enumerate() { w(msg + 4 * i as u32, v); }
        assert_eq!(l.net_recvmsg(sb, msg, 0), 11);
        assert_eq!(l.guest_read_bytes(into, 4).unwrap(), b"hell");
        assert_eq!(l.guest_read_bytes(into + 0x10, 7).unwrap(), b"o world");
        assert_eq!((r(iov), r(iov + 4), r(iov + 8), r(iov + 12)), (into + 4, 0, into + 0x17, 9));
        assert_eq!(r(msg + 20), 0, "no access rights received");
        // Access rights are refused.
        for (i, v) in [0, 0, iov, 1, 0, 4].into_iter().enumerate() { w(msg + 4 * i as u32, v); }
        assert_eq!(l.net_sendmsg(sa, msg, 0), u32::MAX);
        assert_eq!(l.so_sock_errno(), super::super::tcpip::SOCBASEERR + super::super::tcpip::SOCE_OPNOTSUPP as u32);
        // UDP: sent to msg_name, received with the sender cut to 8 bytes.
        let (u1, u2) = (UdpSocket::bind("127.0.0.1:0").unwrap(), UdpSocket::bind("127.0.0.1:0").unwrap());
        let port = u2.local_addr().unwrap().port();
        let (s1, s2) = {
            let mut m = l.shared.socket_mgr.lock_or_recover();
            (m.alloc(u1.into_raw_fd()).unwrap(), m.alloc(u2.into_raw_fd()).unwrap())
        };
        let name = mem + 0x300;
        let mut sin = [0u8; 16];
        sin[..2].copy_from_slice(&2u16.to_le_bytes());
        sin[2..4].copy_from_slice(&port.to_be_bytes());
        sin[4..8].copy_from_slice(&[127, 0, 0, 1]);
        l.guest_write_bytes(name, &sin).unwrap();
        for (i, v) in [data, 5].into_iter().enumerate() { w(iov + 4 * i as u32, v); }
        for (i, v) in [name, 16, iov, 1, 0, 0].into_iter().enumerate() { w(msg + 4 * i as u32, v); }
        assert_eq!(l.net_sendmsg(s1, msg, 0), 5);
        for (i, v) in [into, 32].into_iter().enumerate() { w(iov + 4 * i as u32, v); }
        let from = mem + 0x380;
        for (i, v) in [from, 8, iov, 1, 0, 0].into_iter().enumerate() { w(msg + 4 * i as u32, v); }
        assert_eq!(l.net_recvmsg(s2, msg, 0), 5);
        assert_eq!(l.guest_read_bytes(into, 5).unwrap(), b"hello");
        assert_eq!(r(msg + 4), 16, "the whole address length");
        assert_eq!(l.guest_read::<u16>(from).unwrap(), 2, "AF_INET");
        assert_eq!(l.guest_read_bytes(from + 4, 4).unwrap(), [127, 0, 0, 1]);
    }

    /// Service lookups from many threads at once each get a whole, own
    /// answer (security audit 2026-11-25: libc's result is shared static
    /// storage, copied under one lock).
    #[test]
    fn service_lookups_from_many_threads_get_their_own_answers() {
        let tcp = std::ffi::CString::new("tcp").unwrap();
        // SAFETY: live CStrings.
        let by_port = |p: u16| host_service(|| unsafe { libc::getservbyport(i32::from(p.to_be()), tcp.as_ptr()) });
        let want: Vec<_> = [22u16, 25, 80, 443].iter().map(|&p| by_port(p)).collect();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| for _ in 0..200 {
                    for (i, &p) in [22u16, 25, 80, 443].iter().enumerate() {
                        assert_eq!(by_port(p), want[i]);
                    }
                });
            }
        });
    }

    /// Calls that copy a buffer the program names do not read Warpine's
    /// protected memory, and dn_comp's dnptrs walk stays in bounds
    /// (security audit 2026-11-25).
    #[test]
    fn protected_memory_is_not_copied_and_dnptrs_stay_in_bounds() {
        use super::super::tcpip::{SOCBASEERR, SOCE_FAULT};
        let l = super::super::Loader::new_mock();
        let gdt = crate::loader::constants::SYSTEM_AREA_BASE;
        let (iov, exp) = (0x0020_0000u32, 0x0020_0100u32);
        l.guest_write::<u32>(iov, gdt).unwrap();
        l.guest_write::<u32>(iov.wrapping_add(4), 8).unwrap();
        assert_eq!(l.net_writev(0xA000, iov, 1), u32::MAX);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_FAULT as u32);
        assert_eq!(l.net_dn_expand(gdt, gdt + 16, gdt, exp, 64), u32::MAX, "a message in protected memory");
        assert_eq!(l.net_dn_skipname(gdt, gdt + 16), u32::MAX);
        l.guest_write_bytes(exp, b"a.b\0").unwrap();
        let comp = 0x0020_0200u32;
        assert_eq!(l.net_dn_comp(exp, comp, 64, 0xFFFF_FFF8, u32::MAX), 5, "a dnptrs list at the top: no overflow");
    }

    /// More than one host buffer goes and comes whole, and each call moves
    /// its list past what it did, as its page says.
    #[test]
    fn writev_and_readv_move_their_iovecs() {
        const HALF: u32 = 60_000;
        let l = super::super::Loader::new_mock();
        let (pair, iov, out, back) = (0x0020_0000u32, 0x0020_0100u32, 0x0021_0000u32, 0x0024_0000u32);
        assert_eq!(l.tcpip32_socketpair(1, 1, 0, pair), 0);
        let (a, b) = (l.guest_read::<u32>(pair).unwrap(), l.guest_read::<u32>(pair + 4).unwrap());
        let list = |base: u32| [base, HALF, base + HALF, HALF].iter().enumerate()
            .for_each(|(i, &w)| l.guest_write::<u32>(iov + 4 * i as u32, w).unwrap());
        let now = || [0, 4, 8, 12].map(|i| l.guest_read::<u32>(iov + i).unwrap());
        let bytes: Vec<u8> = (0..2 * HALF).map(|i| (i % 251) as u8).collect();
        l.guest_write_bytes(out, &bytes).unwrap();
        list(out);
        assert_eq!(l.net_writev(a, iov, 2), 2 * HALF);
        assert_eq!(now(), [out + HALF, 0, out + 2 * HALF, 0]);
        list(back);
        let mut got = 0;
        while got < 2 * HALF {
            let n = l.net_readv(b, iov, 2);
            assert!(n != u32::MAX && n > 0);
            got += n;
            let first = got.min(HALF);
            assert_eq!(now(), [back + first, HALF - first, back + HALF + (got - first), 2 * HALF - got]);
        }
        assert!(l.guest_read_bytes(back, 2 * HALF as usize).unwrap() == bytes);
    }

    #[test]
    fn protocols_and_ioctl_requests() {
        // Without %ETC%\PROTOCOL, Warpine's own table answers.
        let l = super::super::Loader::new_mock();
        let names = |p: u32| l.guest_read::<u32>(p).map(|n| l.guest_cstr(n, 32).unwrap());
        let name_at = 0x0020_0000u32;
        l.guest_write_bytes(name_at, b"UDP\0").unwrap();
        let p = l.net_getprotobyname(name_at);
        assert_eq!((l.guest_read::<u32>(p.wrapping_add(8)), names(p)), (Some(17), Some(b"udp".to_vec())), "by alias");
        l.guest_write_bytes(name_at, b"xns\0").unwrap();
        assert_eq!(l.net_getprotobyname(name_at), 0);
        let p = l.net_getprotobynumber(1);
        assert_eq!(names(p), Some(b"icmp".to_vec()));
        assert_eq!(PROTOCOLS.len(), 4);
        // The BSD 4.4 header's values, and a BSD 4.3-style form.
        assert_eq!(socket_ioctl(0x8004_667E), Some(SocketIoctl::NonBlocking));
        assert_eq!(socket_ioctl(0x4004_667F), Some(SocketIoctl::BytesWaiting));
        assert_eq!(socket_ioctl(0x4004_7307), Some(SocketIoctl::AtMark));
        assert_eq!(socket_ioctl(0x667E), Some(SocketIoctl::NonBlocking));
        assert_eq!(socket_ioctl(0x4004_6601), None);
    }

    /// tcp_h_errno reports a failed lookup; setservent starts the services
    /// walk over (the host's database may be empty).
    #[test]
    fn answer_codes_give_their_h_errno() {
        assert_eq!(answer_error(Some((0, 2))), None);
        assert_eq!(answer_error(Some((0, 0))), Some(NO_DATA));
        assert_eq!(answer_error(None), Some(TRY_AGAIN));
        assert_eq!(answer_error(Some((2, 0))), Some(TRY_AGAIN), "SERVFAIL");
        assert_eq!(answer_error(Some((3, 0))), Some(HOST_NOT_FOUND), "NXDOMAIN");
        for rcode in [1, 4, 5] {
            assert_eq!(answer_error(Some((rcode, 0))), Some(NO_RECOVERY), "FORMERR, NOTIMP, REFUSED");
        }
        // The host's resolver: a server that does not answer is no "not found".
        for (answer, number) in [(None, TRY_AGAIN), (Some(Some(libc::EAI_AGAIN)), TRY_AGAIN), (Some(Some(libc::EAI_FAIL)), NO_RECOVERY),
                                 (Some(None), NO_DATA), (Some(Some(libc::EAI_NONAME)), HOST_NOT_FOUND)] {
            assert_eq!(lookup_error(answer), number, "{answer:?}");
        }
    }

    #[test]
    fn resolver_error_and_service_walk() {
        let loader = super::super::Loader::new_mock();
        assert_eq!(loader.net_tcp_h_errno(0), 0);
        assert_eq!(loader.so_gethostbyaddr(0, 4, 99), 0);
        assert_eq!(loader.net_tcp_h_errno(0), HOST_NOT_FOUND);
        loader.net_setservent();
        let first = loader.net_getservent();
        let name = |se: u32| (se != 0).then(|| loader.guest_read::<u32>(se).unwrap()).map(|p| loader.net_string(p).unwrap());
        let first_name = name(first);
        loader.net_setservent();
        assert_eq!(name(loader.net_getservent()), first_name);
        loader.net_endservent();
        assert!(loader.shared.socket_mgr.lock_or_recover().services.is_none());
    }
}
