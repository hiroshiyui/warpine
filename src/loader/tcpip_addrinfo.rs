// SPDX-License-Identifier: GPL-3.0-or-later
//
// RFC 3493's name and address calls for 32-bit programs, a Warpine
// extension of TCP/IP 4.0 at its own TCP32DLL ordinals (ADR-0181):
// `getaddrinfo` (104), `freeaddrinfo` (105), `getnameinfo` (106),
// `gai_strerror` (107), `inet_pton` (108) and `inet_ntop` (109). TCPIP64
// (WE programs) shares the parts here that do not depend on the
// pointer width.
//
// `getaddrinfo` asks the program's `%ETC%\HOSTS` first (as `gethostbyname`
// does), then the host's resolver, on a thread a signal does not hold up
// (`resolver::interruptible`); its chain is one block of guest memory,
// which `freeaddrinfo` gives back (only a chain it made). Addresses are the
// guest's sockaddrs, in the process's layout (`sockaddr.rs`).
//
// Warpine's own (unverified): the `AI_*`, `NI_*` and `EAI_*` values
// (BSD's), the ordinals, `gai_strerror`'s texts, HOSTS before the host.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use log::debug;

use super::netdb_records::{addrinfo_image, AddrInfo, PtrWidth, MAX_ADDRINFO};
use super::sockaddr::{guest_family, host_family, Layout, GUEST_AF_INET, GUEST_AF_INET6};
use super::mutex_ext::MutexExt;
use super::Loader;

// `getaddrinfo`'s flags (BSD's values).
pub const AI_PASSIVE: u32 = 0x1;
pub const AI_CANONNAME: u32 = 0x2;
pub const AI_NUMERICHOST: u32 = 0x4;
pub const AI_NUMERICSERV: u32 = 0x8;
pub const AI_ALL: u32 = 0x100;
pub const AI_ADDRCONFIG: u32 = 0x400;
pub const AI_V4MAPPED: u32 = 0x800;
const AI_KNOWN: u32 = AI_PASSIVE | AI_CANONNAME | AI_NUMERICHOST | AI_NUMERICSERV | AI_ALL | AI_ADDRCONFIG | AI_V4MAPPED;

// `getnameinfo`'s flags (BSD's values).
pub const NI_NOFQDN: u32 = 0x1;
pub const NI_NUMERICHOST: u32 = 0x2;
pub const NI_NAMEREQD: u32 = 0x4;
pub const NI_NUMERICSERV: u32 = 0x8;
pub const NI_DGRAM: u32 = 0x10;
pub const NI_MAXHOST: u32 = 1025;
pub const NI_MAXSERV: u32 = 32;

// Their errors (BSD's values).
pub const EAI_AGAIN: u32 = 2;
pub const EAI_BADFLAGS: u32 = 3;
pub const EAI_FAIL: u32 = 4;
pub const EAI_FAMILY: u32 = 5;
pub const EAI_MEMORY: u32 = 6;
pub const EAI_NONAME: u32 = 8;
pub const EAI_SERVICE: u32 = 9;
pub const EAI_SOCKTYPE: u32 = 10;
pub const EAI_SYSTEM: u32 = 11;
pub const EAI_OVERFLOW: u32 = 14;

/// `inet_ntop`'s text lengths, the NUL included.
pub const INET_ADDRSTRLEN: u32 = 16;
pub const INET6_ADDRSTRLEN: u32 = 46;

/// The longest node or service name read.
const MAX_NAME: usize = 1025;
/// `gai_strerror`'s buffer.
const GAI_TEXT_BUF: u32 = 64;

/// A host `EAI_*` code as the guest's.
pub fn guest_eai(host: i32) -> u32 {
    match host {
        libc::EAI_AGAIN => EAI_AGAIN,
        libc::EAI_BADFLAGS => EAI_BADFLAGS,
        libc::EAI_FAIL => EAI_FAIL,
        libc::EAI_FAMILY => EAI_FAMILY,
        libc::EAI_MEMORY => EAI_MEMORY,
        libc::EAI_SERVICE => EAI_SERVICE,
        libc::EAI_SOCKTYPE => EAI_SOCKTYPE,
        libc::EAI_OVERFLOW => EAI_OVERFLOW,
        libc::EAI_SYSTEM => EAI_SYSTEM,
        _ => EAI_NONAME, // EAI_NONAME, EAI_NODATA, EAI_ADDRFAMILY
    }
}

/// `gai_strerror`'s text for a guest code.
pub fn gai_text(code: u32) -> &'static str {
    match code {
        0 => "Success",
        EAI_AGAIN => "Temporary failure in name resolution",
        EAI_BADFLAGS => "Invalid value for ai_flags",
        EAI_FAIL => "Non-recoverable failure in name resolution",
        EAI_FAMILY => "ai_family not supported",
        EAI_MEMORY => "Memory allocation failure",
        EAI_NONAME => "Name or service not known",
        EAI_SERVICE => "Service not supported for socket type",
        EAI_SOCKTYPE => "ai_socktype not supported",
        EAI_SYSTEM => "System error",
        EAI_OVERFLOW => "Argument buffer overflow",
        _ => "Unknown error",
    }
}

/// A guest's `getaddrinfo` hints as the host's flags, or the guest error.
pub fn host_ai_flags(flags: u32) -> Result<i32, u32> {
    if flags & !AI_KNOWN != 0 { return Err(EAI_BADFLAGS); }
    let pairs = [(AI_PASSIVE, libc::AI_PASSIVE), (AI_CANONNAME, libc::AI_CANONNAME), (AI_NUMERICHOST, libc::AI_NUMERICHOST),
                 (AI_NUMERICSERV, libc::AI_NUMERICSERV), (AI_ALL, libc::AI_ALL), (AI_ADDRCONFIG, libc::AI_ADDRCONFIG),
                 (AI_V4MAPPED, libc::AI_V4MAPPED)];
    Ok(pairs.iter().filter(|(g, _)| flags & g != 0).fold(0, |acc, (_, h)| acc | h))
}

/// A guest's `getnameinfo` flags as the host's.
pub fn host_ni_flags(flags: u32) -> i32 {
    let pairs = [(NI_NOFQDN, libc::NI_NOFQDN), (NI_NUMERICHOST, libc::NI_NUMERICHOST), (NI_NAMEREQD, libc::NI_NAMEREQD),
                 (NI_NUMERICSERV, libc::NI_NUMERICSERV), (NI_DGRAM, libc::NI_DGRAM)];
    pairs.iter().filter(|(g, _)| flags & g != 0).fold(0, |acc, (_, h)| acc | h)
}

/// `getaddrinfo`'s question, in guest terms.
#[derive(Clone, Debug, Default)]
pub struct Question {
    pub node: Option<String>,
    pub service: Option<String>,
    pub flags: u32,
    pub family: u32,
    pub socktype: u32,
    pub protocol: u32,
}

/// The host's answer to one `getaddrinfo` (owned): the entries (host
/// sockaddrs) and the canonical name.
type HostAnswer = (Vec<(i32, i32, i32, Vec<u8>)>, Option<String>);

/// The host's `getaddrinfo` for `node` / `service` with host `hints`.
fn host_getaddrinfo(node: Option<&str>, service: Option<&str>, flags: i32, family: i32, socktype: i32, protocol: i32) -> Result<HostAnswer, i32> {
    let c = |s: Option<&str>| s.map(std::ffi::CString::new).transpose();
    let (Ok(node), Ok(service)) = (c(node), c(service)) else { return Err(libc::EAI_NONAME) };
    // SAFETY: an all-zero addrinfo is a valid set of hints.
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_flags = flags;
    hints.ai_family = family;
    hints.ai_socktype = socktype;
    hints.ai_protocol = protocol;
    let mut list: *mut libc::addrinfo = std::ptr::null_mut();
    let p = |s: &Option<std::ffi::CString>| s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
    // SAFETY: the strings and hints live through the call; `list` receives a
    // list freed below.
    let rc = unsafe { libc::getaddrinfo(p(&node), p(&service), &hints, &mut list) };
    if rc != 0 { return Err(rc); }
    let (mut out, mut canon) = (Vec::new(), None);
    let mut cur = list;
    while !cur.is_null() && out.len() < MAX_ADDRINFO {
        // SAFETY: an entry of the list getaddrinfo returned, not yet freed.
        let ai = unsafe { &*cur };
        if canon.is_none() && !ai.ai_canonname.is_null() {
            // SAFETY: a NUL-terminated string of the list.
            canon = Some(unsafe { std::ffi::CStr::from_ptr(ai.ai_canonname) }.to_string_lossy().into_owned());
        }
        if !ai.ai_addr.is_null() {
            let len = (ai.ai_addrlen as usize).min(std::mem::size_of::<libc::sockaddr_storage>());
            // SAFETY: `ai_addr` points to `ai_addrlen` bytes of the entry.
            let bytes = unsafe { std::slice::from_raw_parts(ai.ai_addr as *const u8, len) }.to_vec();
            out.push((ai.ai_family, ai.ai_socktype, ai.ai_protocol, bytes));
        }
        cur = ai.ai_next;
    }
    // SAFETY: the list getaddrinfo returned, freed once.
    unsafe { libc::freeaddrinfo(list) };
    Ok((out, canon))
}

/// Answer `q` (`hosts`: the program's `%ETC%\HOSTS`, when it has one) as
/// the guest's entries and canonical name, or a guest `EAI_*` code.
pub fn resolve(q: &Question, hosts: Option<&[u8]>, layout: Layout) -> Result<(Vec<AddrInfo>, Option<String>), u32> {
    if q.node.is_none() && q.service.is_none() { return Err(EAI_NONAME); }
    let family = if q.family == 0 { libc::AF_UNSPEC } else { host_family(q.family).ok_or(EAI_FAMILY)? };
    if q.socktype > 3 { return Err(EAI_SOCKTYPE); }
    let flags = host_ai_flags(q.flags)?;
    // The program's HOSTS names a node: its addresses, asked numerically.
    let own = match (&q.node, hosts) {
        (Some(n), Some(text)) if n.parse::<IpAddr>().is_err() && q.flags & AI_NUMERICHOST == 0 =>
            super::resolver::hosts_addresses(text, n),
        _ => None,
    };
    let (answers, canon) = match own {
        Some((official, addrs)) => {
            let mut all = Vec::new();
            // The first error, when no address resolves: an unknown service
            // is EAI_SERVICE, not EAI_NONAME (code review 2026-12-10).
            let mut first_error = None;
            for a in addrs {
                match host_getaddrinfo(Some(&a.to_string()), q.service.as_deref(),
                        (flags & !libc::AI_CANONNAME) | libc::AI_NUMERICHOST, family, q.socktype as i32, q.protocol as i32) {
                    Ok((mut e, _)) => all.append(&mut e),
                    Err(rc) => { first_error.get_or_insert(rc); }
                }
            }
            if all.is_empty() { return Err(first_error.map_or(EAI_NONAME, guest_eai)); }
            (all, (q.flags & AI_CANONNAME != 0).then_some(official))
        }
        None => host_getaddrinfo(q.node.as_deref(), q.service.as_deref(), flags, family, q.socktype as i32, q.protocol as i32)
            .map_err(guest_eai)?,
    };
    let entries: Vec<AddrInfo> = answers.into_iter().filter_map(|(fam, st, pr, addr)| Some(AddrInfo {
        family: guest_family(fam)?,
        socktype: st as u32,
        protocol: pr as u32,
        addr: super::sockaddr::to_guest(&addr, layout),
    })).take(MAX_ADDRINFO).collect();
    if entries.is_empty() { return Err(EAI_NONAME); }
    Ok((entries, canon))
}

/// `inet_pton`'s parse: the address bytes of `text` in guest family
/// `family`; `Ok(None)` for text that is no such address,
/// `Err(SOCE_AFNOSUPPORT)` for another family.
pub fn pton(family: u32, text: &str) -> Result<Option<Vec<u8>>, i32> {
    match family {
        GUEST_AF_INET => Ok(text.parse::<Ipv4Addr>().ok().map(|a| a.octets().to_vec())),
        GUEST_AF_INET6 => Ok(text.parse::<Ipv6Addr>().ok().map(|a| a.octets().to_vec())),
        _ => Err(super::tcpip::SOCE_AFNOSUPPORT),
    }
}

/// `inet_ntop`'s text (RFC 5952's form for IPv6) of address bytes `bytes`
/// in guest family `family`; None for another family or short bytes.
pub fn ntop(family: u32, bytes: &[u8]) -> Option<String> {
    match family {
        GUEST_AF_INET => Some(Ipv4Addr::from(<[u8; 4]>::try_from(bytes.get(..4)?).ok()?).to_string()),
        GUEST_AF_INET6 => Some(Ipv6Addr::from(<[u8; 16]>::try_from(bytes.get(..16)?).ok()?).to_string()),
        _ => None,
    }
}

/// The host's `getnameinfo` of host sockaddr `sa`: the host and service
/// texts (each asked for only when wanted), or a guest `EAI_*` code.
pub fn host_getnameinfo(sa: &[u8], want_host: bool, want_serv: bool, flags: u32) -> Result<(String, String), u32> {
    let mut host = vec![0 as libc::c_char; NI_MAXHOST as usize];
    let mut serv = vec![0 as libc::c_char; NI_MAXSERV as usize];
    let (hp, hl) = if want_host { (host.as_mut_ptr(), host.len()) } else { (std::ptr::null_mut(), 0) };
    let (sp, sl) = if want_serv { (serv.as_mut_ptr(), serv.len()) } else { (std::ptr::null_mut(), 0) };
    // SAFETY: `sa` is a host sockaddr of its own length; the buffers are
    // live with the lengths passed (or NULL with 0).
    let rc = unsafe {
        libc::getnameinfo(sa.as_ptr() as *const libc::sockaddr, sa.len() as libc::socklen_t,
                          hp, hl as libc::socklen_t, sp, sl as libc::socklen_t, host_ni_flags(flags))
    };
    if rc != 0 { return Err(guest_eai(rc)); }
    let text = |b: &[libc::c_char]| {
        // SAFETY: getnameinfo wrote a NUL-terminated string into the buffer.
        unsafe { std::ffi::CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned()
    };
    Ok((if want_host { text(&host) } else { String::new() }, if want_serv { text(&serv) } else { String::new() }))
}

impl Loader {
    /// A guest string of at most `MAX_NAME` bytes, None for NULL or past it.
    fn ai_string(&self, p: u32) -> Option<String> {
        if p == 0 { return None; }
        let mut out = Vec::new();
        for i in 0..MAX_NAME as u32 {
            match self.guest_read::<u8>(p.checked_add(i)?)? {
                0 => return Some(String::from_utf8_lossy(&out).into_owned()),
                b => out.push(b),
            }
        }
        None
    }

    /// getaddrinfo(node, service, hints, res) (TCP32DLL 104): 0 with the
    /// chain at `*res`, or an `EAI_*` code.
    pub fn net_getaddrinfo(&self, node: u32, service: u32, hints: u32, res: u32) -> u32 {
        self.getaddrinfo_with(node, service, hints, res, PtrWidth::Bits32)
    }

    /// getaddrinfo for a program of pointer width `width`: the hints' first
    /// four `int`s are where they are in both; `*res` is 4 or 8 bytes.
    pub(crate) fn getaddrinfo_with(&self, node: u32, service: u32, hints: u32, res: u32, width: PtrWidth) -> u32 {
        let mut q = Question { node: self.ai_string(node), service: self.ai_string(service), ..Default::default() };
        if (node != 0 && q.node.is_none()) || (service != 0 && q.service.is_none()) { return EAI_NONAME; }
        if hints != 0 {
            let w = |i: u32| self.guest_read::<u32>(hints.wrapping_add(4 * i));
            let (Some(f), Some(fam), Some(st), Some(pr)) = (w(0), w(1), w(2), w(3)) else { return EAI_FAIL };
            (q.flags, q.family, q.socktype, q.protocol) = (f, fam, st, pr);
        }
        debug!("getaddrinfo({:?}, {:?}, flags 0x{:X}, family {})", q.node, q.service, q.flags, q.family);
        self.write_addrinfo_chain(&q, res, width)
    }

    /// Resolve `q` and write its chain, in `width`'s layout, with its guest
    /// address at `res` (a 4- or 8-byte place): 0, or an `EAI_*` code.
    pub(crate) fn write_addrinfo_chain(&self, q: &Question, res: u32, width: PtrWidth) -> u32 {
        let hosts = self.etc_file(super::tcpip_util::ETC_HOSTS);
        let layout = self.sockaddr_layout();
        let q2 = q.clone();
        let stop = || self.interrupted() || self.shutting_down();
        let answer = super::resolver::interruptible(move || resolve(&q2, hosts.as_deref(), layout), &stop);
        let (entries, canon) = match answer {
            Some(Ok(a)) => a,
            Some(Err(code)) => return code,
            None => return EAI_AGAIN,
        };
        // The size comes from a first image at 0: pointers do not change it.
        let size = addrinfo_image(0, &entries, canon.as_deref(), q.flags, width).len();
        let Some(base) = self.shared.mem_mgr.lock_or_recover().alloc(size as u32) else { return EAI_MEMORY };
        let img = addrinfo_image(base, &entries, canon.as_deref(), q.flags, width);
        let placed = match width {
            PtrWidth::Bits32 => self.guest_write::<u32>(res, base),
            PtrWidth::Bits64 => self.guest_write::<u64>(res, u64::from(base)),
        };
        if self.guest_write_bytes(base, &img).is_none() || placed.is_none() {
            self.shared.mem_mgr.lock_or_recover().free(base);
            return EAI_FAIL;
        }
        self.shared.socket_mgr.lock_or_recover().addrinfo_chains.insert(base);
        0
    }

    /// freeaddrinfo(ai) (TCP32DLL 105): give back a chain `getaddrinfo`
    /// made; any other pointer is left alone.
    pub fn net_freeaddrinfo(&self, ai: u32) -> u32 {
        if self.shared.socket_mgr.lock_or_recover().addrinfo_chains.remove(&ai) {
            self.shared.mem_mgr.lock_or_recover().free(ai);
        }
        0
    }

    /// gai_strerror(code) (TCP32DLL 107): the code's text, in a buffer of
    /// the process's.
    pub fn net_gai_strerror(&self, code: u32) -> u32 {
        let Some(buf) = self.ai_buffer() else { return 0 };
        let mut text = gai_text(code).as_bytes().to_vec();
        text.truncate(GAI_TEXT_BUF as usize - 1);
        text.push(0);
        if self.guest_write_bytes(buf, &text).is_none() { return 0; }
        buf
    }

    /// The `gai_strerror` buffer, made at the first call. The socket and
    /// memory locks are never held together (as `ensure_hostent_scratch`);
    /// a buffer two threads made at once keeps the first, the other freed.
    fn ai_buffer(&self) -> Option<u32> {
        if let Some(a) = self.shared.socket_mgr.lock_or_recover().gai_text_addr { return Some(a); }
        // Warpine's own (ADR-0193 rule 3), out of DosFreeMem's reach.
        let a = self.shared.mem_mgr.lock_or_recover().alloc_kept(GAI_TEXT_BUF)?;
        let kept = *self.shared.socket_mgr.lock_or_recover().gai_text_addr.get_or_insert(a);
        if kept != a {
            self.shared.mem_mgr.lock_or_recover().free(a);
        }
        Some(kept)
    }

    /// getnameinfo(sa, salen, host, hostlen, serv, servlen, flags)
    /// (TCP32DLL 106): the names into the program's buffers, 0 or an
    /// `EAI_*` code (`EAI_OVERFLOW` for a buffer too short).
    pub fn net_getnameinfo(&self, a: &[u32; 10]) -> u32 {
        let [sa, salen, host, hostlen, serv, servlen, flags, ..] = *a;
        let want = super::sockaddr::read_len(salen);
        let Some(bytes) = self.guest_read_buffer(sa, want) else { return EAI_FAIL };
        let Ok((host_sa, _)) = super::sockaddr::from_guest(&bytes, salen) else { return EAI_FAMILY };
        let (want_host, want_serv) = (host != 0 && hostlen != 0, serv != 0 && servlen != 0);
        if !want_host && !want_serv { return EAI_NONAME; }
        let stop = || self.interrupted() || self.shutting_down();
        let answer = super::resolver::interruptible(move || host_getnameinfo(&host_sa, want_host, want_serv, flags), &stop);
        let (h, s) = match answer {
            Some(Ok(r)) => r,
            Some(Err(code)) => return code,
            None => return EAI_AGAIN,
        };
        for (want, text, buf, len) in [(want_host, &h, host, hostlen), (want_serv, &s, serv, servlen)] {
            if !want { continue; }
            if text.len() + 1 > len as usize { return EAI_OVERFLOW; }
            let mut b = text.as_bytes().to_vec();
            b.push(0);
            if self.guest_write_bytes(buf, &b).is_none() { return EAI_FAIL; }
        }
        0
    }

    /// inet_pton(af, src, dst) (TCP32DLL 108): 1 with the address at
    /// `dst`, 0 for text that is no address, -1 (`SOCEAFNOSUPPORT`) for
    /// another family.
    pub fn net_inet_pton(&self, af: u32, src: u32, dst: u32) -> u32 {
        use super::tcpip::SOCE_FAULT;
        let Some(text) = self.ai_string(src) else { return 0 };
        match pton(af, &text) {
            Err(e) => self.socket_failure(e),
            Ok(None) => 0,
            Ok(Some(bytes)) => {
                if self.guest_write_bytes(dst, &bytes).is_none() { return self.socket_failure(SOCE_FAULT); }
                1
            }
        }
    }

    /// inet_ntop(af, src, dst, size) (TCP32DLL 109): `dst` with the text,
    /// or NULL (`SOCEAFNOSUPPORT`, or `SOCENOSPC` for a short buffer).
    pub fn net_inet_ntop(&self, af: u32, src: u32, dst: u32, size: u32) -> u32 {
        use super::tcpip::{SOCE_AFNOSUPPORT, SOCE_FAULT, SOCE_NOSPC};
        let len = match af { GUEST_AF_INET => 4, GUEST_AF_INET6 => 16, _ => { self.socket_failure(SOCE_AFNOSUPPORT); return 0 } };
        let Some(bytes) = self.guest_read_buffer(src, len) else { self.socket_failure(SOCE_FAULT); return 0 };
        let Some(text) = ntop(af, &bytes) else { self.socket_failure(SOCE_AFNOSUPPORT); return 0 };
        if text.len() + 1 > size as usize { self.socket_failure(SOCE_NOSPC); return 0; }
        let mut b = text.into_bytes();
        b.push(0);
        if self.guest_write_bytes(dst, &b).is_none() { self.socket_failure(SOCE_FAULT); return 0; }
        dst
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_forms_follow_rfc_5952() {
        assert_eq!(pton(24, "2001:DB8:0:0:0:0:0:1"), Ok(Some(vec![0x20, 1, 0xd, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1])));
        assert_eq!(ntop(24, &pton(24, "2001:DB8:0:0:0:0:0:1").unwrap().unwrap()).as_deref(), Some("2001:db8::1"));
        assert_eq!(ntop(24, &pton(24, "::ffff:192.0.2.1").unwrap().unwrap()).as_deref(), Some("::ffff:192.0.2.1"));
        assert_eq!(pton(2, "10.1.2.3"), Ok(Some(vec![10, 1, 2, 3])));
        assert_eq!(pton(2, "10.1.2"), Ok(None), "inet_pton takes only the dotted quad");
        assert_eq!(pton(1, "x"), Err(crate::loader::tcpip::SOCE_AFNOSUPPORT));
        assert_eq!(ntop(2, &[192, 0, 2, 1]).as_deref(), Some("192.0.2.1"));
    }

    #[test]
    fn flags_and_errors_translate() {
        assert_eq!(host_ai_flags(AI_PASSIVE | AI_CANONNAME), Ok(libc::AI_PASSIVE | libc::AI_CANONNAME));
        assert_eq!(host_ai_flags(0x8000_0000), Err(EAI_BADFLAGS));
        assert_eq!(host_ni_flags(NI_NUMERICHOST | NI_NUMERICSERV), libc::NI_NUMERICHOST | libc::NI_NUMERICSERV);
        assert_eq!(guest_eai(libc::EAI_NONAME), EAI_NONAME);
        assert_eq!(guest_eai(libc::EAI_SERVICE), EAI_SERVICE);
        assert_eq!(gai_text(EAI_NONAME), "Name or service not known");
    }

    /// Numeric answers in both families and layouts; HOSTS before the
    /// host, with its official name as the canonical one; bad questions.
    #[test]
    fn questions_are_answered() {
        let q = |node: &str, family, flags| Question { node: Some(node.into()), service: Some("80".into()), flags, family, socktype: 1, ..Default::default() };
        let (e, _) = resolve(&q("127.0.0.1", 0, AI_NUMERICHOST), None, Layout::Bsd43).unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!((e[0].family, e[0].socktype), (2, 1));
        assert_eq!(e[0].addr[..8], [2, 0, 0, 80, 127, 0, 0, 1]);
        let (e, _) = resolve(&q("::1", 24, 0), None, Layout::Bsd44).unwrap();
        assert_eq!(e[0].addr.len(), 28);
        assert_eq!(&e[0].addr[..4], &[28, 24, 0, 80]);
        let hosts = b"10.9.8.7 box.example box\n2001:db8::7 box\n";
        let (e, canon) = resolve(&q("BOX", 0, AI_CANONNAME), Some(hosts), Layout::Bsd43).unwrap();
        assert_eq!(canon.as_deref(), Some("box.example"));
        assert_eq!(e.iter().map(|a| a.family).collect::<Vec<_>>(), [2, 24]);
        assert_eq!(resolve(&q("box", 2, 0), Some(hosts), Layout::Bsd43).unwrap().0.len(), 1, "AF_INET only");
        // A HOSTS name with a service nobody knows: EAI_SERVICE, not
        // EAI_NONAME (code review 2026-12-10).
        let unknown = Question { service: Some("no-such-service-here".into()), ..q("box", 0, 0) };
        assert_eq!(resolve(&unknown, Some(hosts), Layout::Bsd43), Err(EAI_SERVICE));
        assert_eq!(resolve(&Question::default(), None, Layout::Bsd43), Err(EAI_NONAME));
        assert_eq!(resolve(&q("::1", 7, 0), None, Layout::Bsd43), Err(EAI_FAMILY));
        assert_eq!(resolve(&q("::1", 0, 0x4000_0000), None, Layout::Bsd43), Err(EAI_BADFLAGS));
        assert!(matches!(resolve(&q("not an address", 0, AI_NUMERICHOST), None, Layout::Bsd43), Err(EAI_NONAME)));
    }

    /// Through the calls: a chain written and freed, getnameinfo
    /// numerically, inet_ntop's short buffer.
    #[test]
    fn the_calls_write_into_guest_memory() {
        let l = Loader::new_mock();
        l.guest_write_bytes(0x9000, b"127.0.0.1\0").unwrap();
        l.guest_write_bytes(0x9020, b"7\0").unwrap();
        l.guest_write_bytes(0x9040, &[AI_NUMERICHOST.to_le_bytes(), 2u32.to_le_bytes(), 2u32.to_le_bytes(), 0u32.to_le_bytes()].concat()).unwrap();
        assert_eq!(l.net_getaddrinfo(0x9000, 0x9020, 0x9040, 0x9100), 0);
        let ai = l.guest_read::<u32>(0x9100).unwrap();
        assert_eq!(l.guest_read::<u32>(ai + 4), Some(2), "ai_family");
        assert_eq!(l.guest_read::<u32>(ai + 16), Some(16), "ai_addrlen");
        let sa = l.guest_read::<u32>(ai + 24).unwrap();
        assert_eq!(l.guest_read_buffer(sa, 8).unwrap(), [2, 0, 0, 7, 127, 0, 0, 1]);
        let mut args = [0u32; 10];
        args[..7].copy_from_slice(&[sa, 16, 0x9200, 64, 0x9300, 16, NI_NUMERICHOST | NI_NUMERICSERV]);
        assert_eq!(l.net_getnameinfo(&args), 0);
        assert_eq!(l.read_guest_string(0x9200), "127.0.0.1");
        assert_eq!(l.read_guest_string(0x9300), "7");
        args[3] = 4;
        assert_eq!(l.net_getnameinfo(&args), EAI_OVERFLOW);
        assert_eq!(l.net_freeaddrinfo(ai), 0);
        assert!(!l.shared.socket_mgr.lock_or_recover().addrinfo_chains.contains(&ai));
        assert_eq!(l.net_freeaddrinfo(0x9000), 0, "not a chain: left alone");
        // A chain the program frees with DosFreeMem is no chain any more
        // (code review 2026-12-10).
        assert_eq!(l.net_getaddrinfo(0x9000, 0x9020, 0x9040, 0x9100), 0);
        let ai = l.guest_read::<u32>(0x9100).unwrap();
        assert_eq!(l.dos_free_mem(ai), 0);
        assert!(!l.shared.socket_mgr.lock_or_recover().addrinfo_chains.contains(&ai));
        l.guest_write_bytes(0x9400, &[0x20, 1, 0xd, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]).unwrap();
        assert_eq!(l.net_inet_ntop(24, 0x9400, 0x9500, 46), 0x9500);
        assert_eq!(l.read_guest_string(0x9500), "2001:db8::1");
        assert_eq!(l.net_inet_ntop(24, 0x9400, 0x9500, 5), 0);
        assert_eq!(l.net_inet_pton(24, 0x9500, 0x9600), 1);
        assert_eq!(l.guest_read_buffer(0x9600, 16).unwrap()[15], 1);
        assert_eq!(l.net_inet_pton(99, 0x9500, 0x9600), u32::MAX);
        assert_ne!(l.net_gai_strerror(EAI_NONAME), 0);
    }
}
