// SPDX-License-Identifier: GPL-3.0-or-later
//
// TCPIP64: WE programs' socket module (ADR-0181), the POSIX / RFC 3493
// interface at Warpine's own ordinals (`TCPIP64_BASE`). The SDK binds the
// source names (`socket`, `getaddrinfo` …) to the import names
// `tcpip64_<name>` by asm labels, under `__x86_64__`.
//
// The calls share SO32DLL's socket table, `sockaddr.rs` and the resolver;
// what differs for 64-bit code is here: the `timeval` of the timeouts and
// `select` (two 8-byte fields), `getaddrinfo`'s chain (8-byte pointers),
// `ioctl` without the interface list (its records hold pointers),
// `poll`, `if_nametoindex` / `if_indextoname`, and the errors: -1, with
// `sock_errno()` giving the BSD number `errno.h` names (`EWOULDBLOCK` 35
// …), not TCP/IP 4.0's `SOCBASEERR` + n.
//
// `we_exec.rs` reads a call's System V arguments with `CALLS`' pointer
// masks (each pointer below 4 GB) and returns a pointer zero-extended,
// anything else sign-extended (`int`, `ssize_t`). A 32-bit program reaches
// none of them (-1).
//
// Warpine's own (unverified): the ordinals, the import names, the errno
// scheme, the calls left out (no `hostent`-era calls, no `sendmsg`).

use super::mutex_ext::MutexExt;
use super::netdb_records::PtrWidth;
use super::tcpip::{TimevalWidth, SOCE_FAULT, SOCE_INVAL, SOCE_NXIO};
use super::Loader;

/// How a call's result goes back in RAX.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ret {
    /// `int` / `ssize_t`: sign-extended.
    Int,
    /// A pointer (below 4 GB): zero-extended.
    Ptr,
}

/// One TCPIP64 call: its ordinal, name (the import is `tcpip64_<name>`),
/// argument count, pointer arguments (bit per argument) and result.
#[derive(Debug)]
pub struct Call {
    pub ordinal: u32,
    pub name: &'static str,
    pub args: u8,
    pub pointers: u16,
    pub ret: Ret,
}

const fn c(ordinal: u32, name: &'static str, args: u8, pointers: u16, ret: Ret) -> Call {
    Call { ordinal, name, args, pointers, ret }
}

/// The calls, by ordinal.
pub static CALLS: &[Call] = &[
    c(1, "socket", 3, 0, Ret::Int),
    c(2, "bind", 3, 0b010, Ret::Int),
    c(3, "connect", 3, 0b010, Ret::Int),
    c(4, "listen", 2, 0, Ret::Int),
    c(5, "accept", 3, 0b110, Ret::Int),
    c(6, "send", 4, 0b0010, Ret::Int),
    c(7, "recv", 4, 0b0010, Ret::Int),
    c(8, "sendto", 6, 0b01_0010, Ret::Int),
    c(9, "recvfrom", 6, 0b11_0010, Ret::Int),
    c(10, "shutdown", 2, 0, Ret::Int),
    c(11, "close", 1, 0, Ret::Int),
    c(12, "getsockname", 3, 0b110, Ret::Int),
    c(13, "getpeername", 3, 0b110, Ret::Int),
    c(14, "getsockopt", 5, 0b1_1000, Ret::Int),
    c(15, "setsockopt", 5, 0b0_1000, Ret::Int),
    c(16, "poll", 3, 0b001, Ret::Int),
    c(17, "select", 5, 0b1_1110, Ret::Int),
    c(18, "ioctl", 3, 0b100, Ret::Int),
    c(19, "getaddrinfo", 4, 0b1111, Ret::Int),
    c(20, "freeaddrinfo", 1, 0b1, Ret::Int),
    c(21, "getnameinfo", 7, 0b001_0101, Ret::Int),
    c(22, "gai_strerror", 1, 0, Ret::Ptr),
    c(23, "inet_pton", 3, 0b110, Ret::Int),
    c(24, "inet_ntop", 4, 0b0110, Ret::Ptr),
    c(25, "gethostname", 2, 0b01, Ret::Int),
    c(26, "if_nametoindex", 1, 0b1, Ret::Int),
    c(27, "if_indextoname", 2, 0b10, Ret::Ptr),
    c(28, "sock_errno", 0, 0, Ret::Int),
];

/// Arguments passed in registers (System V: RDI … R9).
pub const REGISTER_ARGS: usize = 6;

/// The `size_t` arguments of a call (bit per argument): a value above
/// 4 GB saturates instead of losing its upper half (`we_exec.rs`). All are
/// in registers.
pub fn size_args(name: &str) -> u16 {
    match name {
        "send" | "recv" | "sendto" | "recvfrom" => 0b0100,
        "gethostname" => 0b10,
        _ => 0,
    }
}

/// How long what a pointer argument names is (ADR-0210 stage 6: a
/// buffer past 4 GB goes through a copy below it, so its length must be
/// known before the call).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BounceLen {
    /// The value of argument n (`bind`'s `addrlen`).
    Arg(usize),
    /// The `socklen_t` argument n points to (`accept`'s `*addrlen`).
    At(usize),
    /// So many bytes.
    Fixed(u32),
    /// A string, to its NUL.
    Text,
    /// An address of the family in argument n: 4 bytes for `AF_INET`,
    /// else `in6_addr`'s 16.
    Family(usize),
    /// Argument n records of so many bytes each (`poll`'s `pollfd`s).
    Records(usize, u32),
}

/// `AF_INET` (TCP/IP 4.0's and POSIX's value alike).
const AF_INET: u64 = 2;
/// `sizeof(struct in_addr)` and `sizeof(struct in6_addr)`.
const IN_ADDR_LEN: u32 = 4;
const IN6_ADDR_LEN: u32 = 16;
/// `sizeof(socklen_t)`.
const SOCKLEN_LEN: u32 = 4;

/// The pointer arguments of call `name` that may lie past 4 GB, each with
/// its length and whether the call writes it. `send` / `recv` / `sendto`
/// / `recvfrom`'s data buffers are apart (they move a part of a longer
/// buffer); `select`'s sets, `ioctl`'s argument and `getaddrinfo`'s hints
/// and result are not here: refused past 4 GB.
pub fn bounces(name: &str) -> &'static [(usize, BounceLen, bool)] {
    use BounceLen::*;
    match name {
        "bind" | "connect" => &[(1, Arg(2), false)],
        "accept" | "getsockname" | "getpeername" => &[(1, At(2), true), (2, Fixed(SOCKLEN_LEN), true)],
        "sendto" => &[(4, Arg(5), false)],
        "recvfrom" => &[(4, At(5), true), (5, Fixed(SOCKLEN_LEN), true)],
        "getsockopt" => &[(3, At(4), true), (4, Fixed(SOCKLEN_LEN), true)],
        "setsockopt" => &[(3, Arg(4), false)],
        "poll" => &[(0, Records(1, POLLFD_LEN), true)],
        "getaddrinfo" => &[(0, Text, false), (1, Text, false)],
        "getnameinfo" => &[(0, Arg(1), false), (2, Arg(3), true), (4, Arg(5), true)],
        "inet_pton" => &[(1, Text, false), (2, Family(0), true)],
        "inet_ntop" => &[(1, Family(0), false), (2, Arg(3), true)],
        "gethostname" => &[(0, Arg(1), true)],
        "if_nametoindex" => &[(0, Text, false)],
        "if_indextoname" => &[(1, Fixed(IF_NAMESIZE as u32), true)],
        _ => &[],
    }
}

/// The bytes a pointer argument names, from the call's register
/// arguments; `at` reads the `socklen_t` at an address. None when it
/// cannot be told (a length's place that cannot be read, a product past
/// 32 bits), or for [`BounceLen::Text`], whose length is its NUL's.
pub fn bounce_len(len: BounceLen, registers: &[u64; REGISTER_ARGS], at: impl Fn(u64) -> Option<u32>) -> Option<u32> {
    match len {
        BounceLen::Arg(n) => u32::try_from(registers[n]).ok(),
        BounceLen::At(n) => at(registers[n]),
        BounceLen::Fixed(n) => Some(n),
        BounceLen::Text => None,
        BounceLen::Family(n) => Some(if registers[n] as u32 as u64 == AF_INET { IN_ADDR_LEN } else { IN6_ADDR_LEN }),
        BounceLen::Records(n, each) => u32::try_from(registers[n]).ok()?.checked_mul(each),
    }
}

/// The call at module ordinal `ordinal`.
pub fn call(ordinal: u32) -> Option<&'static Call> {
    CALLS.iter().find(|c| c.ordinal == ordinal)
}

// `poll`'s events (POSIX; the values Linux and BSD share).
pub const POLLIN: i16 = 0x1;
pub const POLLPRI: i16 = 0x2;
pub const POLLOUT: i16 = 0x4;
pub const POLLERR: i16 = 0x8;
pub const POLLHUP: i16 = 0x10;
pub const POLLNVAL: i16 = 0x20;
/// `sizeof(struct pollfd)`: an `int` and two `short`s.
const POLLFD_LEN: u32 = 8;
/// Most descriptors one `poll` takes.
pub const MAX_POLL: u32 = 2048;
/// `IF_NAMESIZE`.
pub const IF_NAMESIZE: usize = 16;
/// The error a 32-bit caller gets (TCPIP64 is WE programs' module).
const NOT_FOR_32_BIT: u32 = u32::MAX;

impl Loader {
    /// TCPIP64 call `ordinal` (a module ordinal) with its arguments, as
    /// `we_exec.rs` read them (pointers checked below 4 GB): the result's
    /// 32 bits (`Ret` says how they widen).
    pub(crate) fn tcpip64_call(&self, ordinal: u32, a: [u32; 10]) -> u32 {
        if !self.is_we() { return NOT_FOR_32_BIT; }
        match ordinal {
            1 => self.so_socket(a[0], a[1], a[2]),
            2 => self.so_bind(a[0], a[1], a[2]),
            3 => self.so_connect(a[0], a[1], a[2]),
            4 => self.so_listen(a[0], a[1]),
            5 => self.so_accept(a[0], a[1], a[2]),
            6 => self.so_send(a[0], a[1], a[2], a[3]),
            7 => self.so_recv(a[0], a[1], a[2], a[3]),
            8 => self.so_sendto(a[0], a[1], a[2], a[3], a[4], a[5]),
            9 => self.so_recvfrom(a[0], a[1], a[2], a[3], a[4], a[5]),
            10 => self.so_shutdown(a[0], a[1]),
            11 => self.so_close(a[0]),
            12 => self.so_getsockname(a[0], a[1], a[2]),
            13 => self.so_getpeername(a[0], a[1], a[2]),
            14 => self.get_socket_option(a[0], a[1], a[2], a[3], a[4], TimevalWidth::Bits64),
            15 => self.set_socket_option(a[0], a[1], a[2], a[3], a[4], TimevalWidth::Bits64),
            16 => self.t64_poll(a[0], a[1], a[2] as i32),
            17 => self.select_with([a[1], a[2], a[3]], a[4], TimevalWidth::Bits64),
            18 => self.t64_ioctl(a[0], a[1], a[2]),
            19 => self.t64_getaddrinfo(a[0], a[1], a[2], a[3]),
            20 => self.net_freeaddrinfo(a[0]),
            21 => self.net_getnameinfo(&a),
            22 => self.net_gai_strerror(a[0]),
            23 => self.net_inet_pton(a[0], a[1], a[2]),
            24 => self.net_inet_ntop(a[0], a[1], a[2], a[3]),
            25 => self.so_gethostname(a[0], a[1]),
            26 => self.t64_if_nametoindex(a[0]),
            27 => self.t64_if_indextoname(a[0], a[1]),
            28 => self.shared.socket_mgr.lock_or_recover().last_sock_errno.load(std::sync::atomic::Ordering::Relaxed) as u32,
            _ => NOT_FOR_32_BIT,
        }
    }

    /// poll(fds, nfds, timeout): `struct pollfd`s (`fd`, `events`,
    /// `revents`) of socket handles; `POLLNVAL` for one that is none. The
    /// ready count, 0 after `timeout` ms (-1: none), or -1.
    fn t64_poll(&self, fds: u32, nfds: u32, timeout: i32) -> u32 {
        if nfds > MAX_POLL { return self.socket_failure(SOCE_INVAL); }
        let Some(bytes) = self.guest_read_buffer(fds, (nfds * POLLFD_LEN) as usize) else { return self.socket_failure(SOCE_FAULT) };
        let entries: Vec<(u32, i16)> = bytes.chunks(POLLFD_LEN as usize)
            .map(|e| (u32::from_le_bytes([e[0], e[1], e[2], e[3]]), i16::from_le_bytes([e[4], e[5]])))
            .collect();
        // Each entry's host descriptor, held open while it is polled. A
        // negative descriptor is ignored, its `revents` 0 (POSIX; event
        // loops switch entries off with -1, code review 2026-12-10).
        let ignored = |s: u32| (s as i32) < 0;
        let held: Vec<Option<std::sync::Arc<std::os::fd::OwnedFd>>> = entries.iter().map(|&(s, _)| self.socket_fd(s)).collect();
        let mut polls: Vec<libc::pollfd> = Vec::new();
        for (&(_, events), sock) in entries.iter().zip(&held) {
            if let Some(sock) = sock {
                let host = events & (POLLIN | POLLPRI | POLLOUT);
                polls.push(libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(&**sock), events: host, revents: 0 });
            }
        }
        let invalid = entries.iter().zip(&held).any(|(&(s, _), h)| h.is_none() && !ignored(s));
        let wait = if invalid { Some(std::time::Duration::ZERO) }
                   else if timeout < 0 { None }
                   else { Some(std::time::Duration::from_millis(timeout as u64)) };
        if let Err(e) = self.poll_in_slices(&mut polls, wait) { return self.socket_failure(e); }
        let mut ready = 0u32;
        let mut host = polls.iter();
        for (i, (sock, &(s, _))) in held.iter().zip(&entries).enumerate() {
            let revents = match sock {
                None if ignored(s) => 0,
                None => POLLNVAL,
                Some(_) => host.next().map_or(0, |p| p.revents & (POLLIN | POLLPRI | POLLOUT | POLLERR | POLLHUP | POLLNVAL)),
            };
            if revents != 0 { ready += 1; }
            if self.guest_write::<i16>(fds.wrapping_add(i as u32 * POLLFD_LEN + 6), revents).is_none() {
                return self.socket_failure(SOCE_FAULT);
            }
        }
        self.socket_result(0);
        ready
    }

    /// ioctl(s, request, argp): `FIONBIO`, `FIONREAD`, `SIOCATMARK`; the
    /// interface list's requests hold 32-bit records, so not here.
    /// ioctl with 64-bit records: the interface list as a WE program lays
    /// out `struct ifreq` / `struct ifconf` (`net_interface_ioctl`'s
    /// `wide`), the rest as `net_ioctl`.
    fn t64_ioctl(&self, s: u32, request: u32, argp: u32) -> u32 {
        if let Some((req, old)) = super::netif::interface_ioctl(request) {
            if self.socket_fd(s).is_none() { return u32::MAX; }
            return self.net_interface_ioctl(req, old, argp, true);
        }
        self.net_ioctl(s, request, argp)
    }

    /// getaddrinfo with 64-bit records: `hints`' first four `int`s are laid
    /// out as in 32-bit code, `*res` is an 8-byte place.
    fn t64_getaddrinfo(&self, node: u32, service: u32, hints: u32, res: u32) -> u32 {
        self.getaddrinfo_with(node, service, hints, res, PtrWidth::Bits64)
    }

    /// if_nametoindex(name): the host interface's index, 0 for none.
    fn t64_if_nametoindex(&self, name: u32) -> u32 {
        // Byte by byte up to its NUL, so a short name just before memory
        // the program cannot read is found (code review 2026-12-10).
        let mut bytes = Vec::with_capacity(IF_NAMESIZE);
        for i in 0..IF_NAMESIZE as u32 {
            match self.guest_read::<u8>(name.wrapping_add(i)) {
                Some(0) => break,
                Some(b) => bytes.push(b),
                None => return 0,
            }
        }
        super::netif::host_interface_indexes().into_iter()
            .find(|(n, _)| n.as_bytes() == bytes.as_slice()).map_or(0, |(_, i)| i)
    }

    /// if_indextoname(index, buf): the name into `buf` (`IF_NAMESIZE`
    /// bytes) and `buf`, or NULL with `ENXIO`.
    fn t64_if_indextoname(&self, index: u32, buf: u32) -> u32 {
        let Some(name) = super::netif::host_interface_indexes().into_iter().find(|&(_, i)| i == index).map(|(n, _)| n) else {
            self.socket_failure(SOCE_NXIO);
            return 0;
        };
        let mut b: Vec<u8> = name.into_bytes();
        b.truncate(IF_NAMESIZE - 1);
        b.push(0);
        if self.guest_write_bytes(buf, &b).is_none() { self.socket_failure(SOCE_FAULT); return 0; }
        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calls_are_numbered_once_and_fit() {
        for (i, c) in CALLS.iter().enumerate() {
            assert_eq!(c.ordinal, i as u32 + 1, "{} in order", c.name);
            assert!(usize::from(c.args) <= 7 && c.pointers >> c.args == 0, "{}: pointers within its arguments", c.name);
        }
        assert_eq!(call(19).map(|c| c.name), Some("getaddrinfo"));
        assert!(call(0).is_none() && call(29).is_none());
    }

    /// The registry has an entry for each call, by its import name.
    #[test]
    fn the_registry_names_each_call() {
        for c in CALLS {
            let e = crate::loader::api_registry::find(crate::loader::constants::TCPIP64_BASE + c.ordinal).expect(c.name);
            assert_eq!((e.module, e.name, e.argc), ("TCPIP64", format!("tcpip64_{}", c.name).leak() as &str, c.args));
        }
    }

    /// A 32-bit program reaches none of them.
    #[test]
    fn not_for_32_bit_programs() {
        let l = Loader::new_mock();
        assert_eq!(l.tcpip64_call(1, [2, 1, 0, 0, 0, 0, 0, 0, 0, 0]), NOT_FOR_32_BIT);
    }

    /// poll on a socket pair: the readable one, a bad handle's POLLNVAL, and
    /// a timeout of 0 with nothing ready.
    #[test]
    fn poll_reports_ready_sockets() {
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let u = l.so_socket(2, 2, 0);
        l.guest_write_bytes(0x9000, &[2, 0, 0, 0, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(l.so_bind(u, 0x9000, 16), 0);
        l.guest_write::<u32>(0x9100, 16).unwrap();
        assert_eq!(l.so_getsockname(u, 0x9000, 0x9100), 0);
        let mut fds = Vec::new();
        for (s, ev) in [(u, POLLIN), (0xDEAD, POLLIN)] {
            fds.extend_from_slice(&s.to_le_bytes());
            fds.extend_from_slice(&ev.to_le_bytes());
            fds.extend_from_slice(&0i16.to_le_bytes());
        }
        l.guest_write_bytes(0x9200, &fds).unwrap();
        assert_eq!(l.tcpip64_call(16, [0x9200, 1, 0, 0, 0, 0, 0, 0, 0, 0]), 0, "nothing to read yet");
        let w = l.so_socket(2, 2, 0);
        l.guest_write_bytes(0x9300, b"hi").unwrap();
        assert_eq!(l.so_sendto(w, 0x9300, 2, 0, 0x9000, 16), 2);
        assert_eq!(l.tcpip64_call(16, [0x9200, 2, 1000, 0, 0, 0, 0, 0, 0, 0]), 2);
        assert_eq!(l.guest_read::<i16>(0x9206), Some(POLLIN));
        assert_eq!(l.guest_read::<i16>(0x920E), Some(POLLNVAL));
        // An entry with fd -1 is ignored: revents 0, the wait not cut
        // short (POSIX; code review 2026-12-10).
        l.guest_write::<i32>(0x9208, -1).unwrap();
        assert_eq!(l.tcpip64_call(16, [0x9200, 2, 1000, 0, 0, 0, 0, 0, 0, 0]), 1);
        assert_eq!((l.guest_read::<i16>(0x9206), l.guest_read::<i16>(0x920E)), (Some(POLLIN), Some(0)));
        // A 64-bit timeval past what an Instant holds waits, no panic.
        l.guest_write_bytes(0x9400, &crate::loader::tcpip::write_fd_list(&[u])).unwrap();
        l.guest_write::<i64>(0x9500, i64::MAX).unwrap();
        l.guest_write::<i64>(0x9508, 0).unwrap();
        assert_eq!(l.tcpip64_call(17, [0, 0x9400, 0, 0, 0x9500, 0, 0, 0, 0, 0]), 1, "ready at once");
        l.so_close(u);
        l.so_close(w);
    }

    /// The interface list with 64-bit records (ADR-0181 addendum): a
    /// 16-byte `ifconf` (a `long` length written back), the loopback's
    /// `ifr_flags` as a whole `long`, its MTU; a buffer above 4 GB is not
    /// reached.
    #[test]
    fn the_interface_list_with_64_bit_records() {
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let s = l.so_socket(2, 2, 0);
        const CONF: u32 = 0x9000;
        const BUF: u32 = 0xA000;
        l.guest_write::<i64>(CONF, 32 * 32).unwrap();
        l.guest_write::<u64>(CONF + 8, u64::from(BUF)).unwrap();
        assert_eq!(l.tcpip64_call(18, [s, 0xC010_6924, CONF, 0, 0, 0, 0, 0, 0, 0]), 0, "SIOCGIFCONF");
        let len = l.guest_read::<i64>(CONF).unwrap();
        assert!(len > 0 && len % 32 == 0);
        let entries = l.guest_read_bytes(BUF, len as usize).unwrap();
        let lo = entries.chunks(32).find(|e| e[20..24] == [127, 0, 0, 1]).expect("the loopback listed");
        l.guest_write_bytes(0xB000, lo).unwrap();
        l.guest_write::<u64>(0xB000 + 16, u64::MAX).unwrap();
        assert_eq!(l.tcpip64_call(18, [s, 0xC020_6911, 0xB000, 0, 0, 0, 0, 0, 0, 0]), 0, "SIOCGIFFLAGS");
        let flags = l.guest_read::<u64>(0xB000 + 16).unwrap();
        assert!(flags & u64::from(super::super::netif::IFF_LOOPBACK) != 0 && flags >> 32 == 0, "a whole long: {flags:#x}");
        assert_eq!(l.tcpip64_call(18, [s, 0xC020_6978, 0xB000, 0, 0, 0, 0, 0, 0, 0]), 0, "SIOCGIFMTU");
        assert!(l.guest_read::<i32>(0xB000 + 16).is_some_and(|m| m >= 576));
        l.guest_write::<u64>(CONF + 8, 0x1_0000_0000).unwrap();
        assert_eq!(l.tcpip64_call(18, [s, 0xC010_6924, CONF, 0, 0, 0, 0, 0, 0, 0]), u32::MAX, "a buffer above 4 GB");
        l.so_close(s);
    }

    /// `size_t` arguments, which saturate above 4 GB (`we_exec.rs`).
    #[test]
    fn pointers_past_4_gb_have_their_lengths() {
        // Every argument named is a pointer of its call, within the
        // registers, as is the argument its length comes from.
        for c in CALLS {
            for &(k, len, _) in bounces(c.name) {
                assert!(k < REGISTER_ARGS && c.pointers & (1 << k) != 0, "{} argument {k}", c.name);
                match len {
                    BounceLen::Arg(n) | BounceLen::Family(n) | BounceLen::Records(n, _) =>
                        assert!(n < usize::from(c.args).min(REGISTER_ARGS) && c.pointers & (1 << n) == 0, "{} length {n}", c.name),
                    BounceLen::At(n) => assert!(c.pointers & (1 << n) != 0, "{} length's place {n}", c.name),
                    BounceLen::Fixed(_) | BounceLen::Text => {}
                }
            }
        }
        let regs = [2, 0x80_0000_1000, 16, 0x80_0000_2000, 3, 0x1_0000_0000];
        let at = |a: u64| (a == 0x80_0000_2000).then_some(28);
        assert_eq!(bounce_len(BounceLen::Arg(2), &regs, at), Some(16));
        assert_eq!(bounce_len(BounceLen::Arg(5), &regs, at), None, "a length past 32 bits");
        assert_eq!(bounce_len(BounceLen::At(3), &regs, at), Some(28));
        assert_eq!(bounce_len(BounceLen::At(1), &regs, at), None, "its place unreadable");
        assert_eq!(bounce_len(BounceLen::Family(0), &regs, at), Some(4));
        assert_eq!(bounce_len(BounceLen::Family(4), &regs, at), Some(16));
        assert_eq!(bounce_len(BounceLen::Records(4, 8), &regs, at), Some(24));
        assert_eq!(bounce_len(BounceLen::Records(1, 8), &regs, at), None);
        assert_eq!(bounce_len(BounceLen::Text, &regs, at), None);
        assert!(bounces("select").is_empty() && bounces("send").is_empty());
    }

    #[test]
    fn size_arguments_are_named() {
        assert_eq!(size_args("send"), 0b100);
        assert_eq!(size_args("recvfrom"), 0b100);
        assert_eq!(size_args("gethostname"), 0b10);
        assert_eq!(size_args("connect"), 0);
        for c in CALLS {
            assert!(size_args(c.name) & c.pointers == 0, "{}: a size is no pointer", c.name);
            assert!(size_args(c.name) >> REGISTER_ARGS == 0, "{}: in registers", c.name);
        }
    }

    /// sock_errno gives BSD's number, not SOCBASEERR + n; the loopback
    /// interface has an index both ways.
    #[test]
    fn errors_and_interface_names() {
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(l.tcpip64_call(11, [0xBEEF, 0, 0, 0, 0, 0, 0, 0, 0, 0]), u32::MAX);
        assert_eq!(l.tcpip64_call(28, [0; 10]), 9, "EBADF");
        let (name, index) = crate::loader::netif::host_interface_indexes().into_iter().next().expect("an interface");
        l.guest_write_bytes(0x9000, format!("{name}\0").as_bytes()).unwrap();
        assert_eq!(l.tcpip64_call(26, [0x9000, 0, 0, 0, 0, 0, 0, 0, 0, 0]), index);
        assert_eq!(l.tcpip64_call(27, [index, 0x9100, 0, 0, 0, 0, 0, 0, 0, 0]), 0x9100);
        assert_eq!(l.read_guest_string(0x9100), name);
        assert_eq!(l.tcpip64_call(27, [0x7FFF_FFF0, 0x9100, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
    }
}
