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
// `we_exec.rs` passes a call's System V arguments whole to
// `tcpip64_native` (ADR-0213 stage 4, round twenty-one): each pointer is
// taken where the program has it (below 4 GB, in the pool's window or in
// the reservation area) with the length its call gives it, through
// `through_low_all`. A pointer result is the program's own pointer or
// zero-extended, anything else sign-extended (`int`, `ssize_t`). A 32-bit
// program reaches none of them (-1).
//
// Warpine's own (unverified): the ordinals, the import names, the errno
// scheme, the calls left out (no `hostent`-era calls, no `sendmsg`).

use super::constants::NO_ERROR;
use super::guest_ptr::{GuestPtr, Span, NO_MEMORY};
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
/// argument count and result. What each argument is, `tcpip64_native`
/// says (the mask here documents the pointers, for the tests).
#[derive(Debug)]
pub struct Call {
    pub ordinal: u32,
    pub name: &'static str,
    pub args: u8,
    #[cfg_attr(not(test), allow(dead_code))]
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
/// The most arguments a call has room for (`getnameinfo` takes seven).
pub const NATIVE_ARGS: usize = 10;

/// `sizeof(struct in_addr)` and `sizeof(struct in6_addr)`.
const IN_ADDR_LEN: u32 = 4;
const IN6_ADDR_LEN: u32 = 16;
/// `AF_INET` (TCP/IP 4.0's and POSIX's value alike).
const AF_INET: u32 = 2;
/// The most a call writes where a `socklen_t`'s place gives the room (a
/// socket address, an option's value): a place that says more is taken
/// as this much.
const PLACED_MAX: u32 = 4096;
/// The most a name's buffer is taken as (a host's name, a service's, an
/// address's text): no name is longer.
const NAME_MAX: u32 = 0x1_0000;
/// `struct timeval`, `struct ifreq` and `struct ifconf` in 64-bit code,
/// and the `int`s of `struct addrinfo` a hint gives.
const TIMEVAL_LEN: u32 = 16;
const IFREQ_LEN: u32 = 32;
const IFCONF_LEN: u32 = 16;
const HINTS_LEN: u32 = 16;
/// The most of an interface list's buffer that is taken past 4 GB.
const IFCONF_ROOM_MAX: u32 = 0x1_0000;

const fn read(len: u32) -> Span { Span::Bytes { len, written: false } }
const fn written(len: u32) -> Span { Span::Bytes { len, written: true } }
/// An `int` the call writes (and may read first), and one it only reads.
const PLACE: Span = written(4);
const INT: Span = read(4);
/// `sizeof(socklen_t)`.
const SOCKLEN_LEN: u32 = 4;

/// What a call answers when its memory cannot be taken (a span no copy
/// holds, a copy that could not be written back).
#[derive(Clone, Copy)]
enum Fail {
    /// -1 with `EFAULT`.
    Fault,
    /// `EAI_FAIL` (`getaddrinfo`, `getnameinfo`).
    Eai,
    /// NULL with `EFAULT` (a pointer result).
    Null,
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
    /// A call's pointers below 4 GB with the lengths it reads and writes
    /// there (`through_low_all`), for the handlers SO32DLL shares.
    fn t64_low(&self, ptrs: &[(u64, Span)], fail: Fail, f: impl FnOnce(&[u32]) -> u32) -> u32 {
        let ptrs: Vec<(GuestPtr, Span)> = ptrs.iter().map(|&(p, s)| (GuestPtr::wide(p), s)).collect();
        let mut out = None;
        let rc = self.through_low_all(&ptrs, |p| { out = Some(f(p)); NO_ERROR });
        match (out, fail) {
            // The handler's answer, also when a copy could not be written
            // back (its page freed meanwhile): the call has acted, a
            // socket accepted or data taken, and the program must learn it.
            (Some(v), _) => {
                if rc != NO_ERROR { tracing::warn!("TCPIP64: a buffer past 4 GB went during the call"); }
                v
            }
            (_, Fail::Eai) => super::tcpip_addrinfo::EAI_FAIL,
            (_, Fail::Fault) => self.socket_failure(SOCE_FAULT),
            (_, Fail::Null) => { self.socket_failure(SOCE_FAULT); 0 }
        }
    }

    /// A buffer as long as its `socklen_t`'s place says (an address, an
    /// option's value; at most [`PLACED_MAX`]), with the call's other
    /// pointers first: `f` gets the others, then the buffer and the place.
    /// With both below 4 GB (or in the window) they go as they are. With
    /// either in the area the handler is given a place of Warpine's
    /// holding the length the buffer's copy was sized by, so it reads no
    /// other; what it wrote there goes into the program's place when it
    /// changed it.
    fn t64_placed(&self, others: &[(u64, Span)], buffer: u64, place: u64, f: impl FnOnce(&[u32]) -> u32) -> u32 {
        let (at, wide) = (GuestPtr::wide(place), GuestPtr::wide);
        let mut ptrs = others.to_vec();
        if let (Some(low_buffer), Some(low_place)) = (self.low_of(wide(buffer)), self.low_of(at)) {
            return self.t64_low(&ptrs, Fail::Fault, |p| {
                let mut all = p.to_vec();
                all.extend_from_slice(&[low_buffer, low_place]);
                f(&all)
            });
        }
        let given = if place == 0 { None } else { self.read_at::<u32>(at).filter(|_| self.output_ok_at(at, SOCKLEN_LEN as usize)) };
        let len = given.unwrap_or(0).min(PLACED_MAX);
        ptrs.push((buffer, written(len)));
        self.t64_low(&ptrs, Fail::Fault, |p| {
            let mut all = p.to_vec();
            // No place, or one that is no memory: the handler's to answer.
            let Some(given) = given else {
                all.push(if place == 0 { 0 } else { NO_MEMORY });
                return f(&all);
            };
            let Some(scratch) = self.alloc_for_warpine(SOCKLEN_LEN) else { return self.socket_failure(super::tcpip::SOCE_NOBUFS) };
            let rc = match self.guest_write::<u32>(scratch, len) {
                Some(()) => { all.push(scratch); f(&all) }
                None => self.socket_failure(SOCE_FAULT),
            };
            // Written best effort, as a copy's write-back: the call has acted.
            if let Some(now) = self.guest_read::<u32>(scratch).filter(|&now| now != len || len != given) {
                // A place that said more than is taken, and that the
                // handler left, keeps what the program wrote.
                if now != len && self.write_at::<u32>(at, now).is_none() {
                    tracing::warn!("TCPIP64: a length's place past 4 GB went during the call");
                }
            }
            self.shared.mem_mgr.lock_or_recover().free(scratch);
            rc
        })
    }

    /// TCPIP64 call `ordinal` (a module ordinal) for a WE program, its
    /// arguments as it passed them (ADR-0213 stage 4): RAX. Each pointer
    /// is taken where it lies; a `size_t` above 4 GB is no smaller length
    /// (it saturates, code review 2026-12-10), and a send or a receive
    /// moves at most `MAX_SOCKET_BUF` bytes a call, as below 4 GB.
    pub(crate) fn tcpip64_native(&self, ordinal: u32, a: [u64; NATIVE_ARGS]) -> u64 {
        use super::tcpip::{MAX_SOCKET_BUF, OS2_FD_SET_BYTES};
        let int = |rc: u32| rc as i32 as i64 as u64;
        if !self.is_we() { return int(NOT_FOR_32_BIT); }
        let v = |i: usize| a[i] as u32;
        let size = |i: usize| u32::try_from(a[i]).unwrap_or(u32::MAX);
        let data = |i: usize| size(i).min(MAX_SOCKET_BUF as u32);
        // A `socklen_t` is 32 bits: its register's upper half is not its.
        let name = |i: usize| v(i).min(NAME_MAX);
        // What a handler reads of an address: at most the longest one.
        let sockaddr = |i: usize| read(super::sockaddr::read_len(v(i)) as u32);
        let address = |af: u32| if af == AF_INET { IN_ADDR_LEN } else { IN6_ADDR_LEN };
        let set = written(OS2_FD_SET_BYTES as u32);
        let low = |ptrs: &[(u64, Span)], f: &dyn Fn(&[u32]) -> u32| self.t64_low(ptrs, Fail::Fault, f);
        match ordinal {
            // bind / connect(s, addr, addrlen)
            2 => int(low(&[(a[1], sockaddr(2))], &|p| self.so_bind(v(0), p[0], v(2)))),
            3 => int(low(&[(a[1], sockaddr(2))], &|p| self.so_connect(v(0), p[0], v(2)))),
            // accept / getsockname / getpeername(s, addr, addrlen*)
            5 => int(self.t64_placed(&[], a[1], a[2], |p| self.so_accept(v(0), p[0], p[1]))),
            12 => int(self.t64_placed(&[], a[1], a[2], |p| self.so_getsockname(v(0), p[0], p[1]))),
            13 => int(self.t64_placed(&[], a[1], a[2], |p| self.so_getpeername(v(0), p[0], p[1]))),
            // send / recv(s, buf, len, flags)
            6 => int(low(&[(a[1], read(data(2)))], &|p| self.so_send(v(0), p[0], size(2), v(3)))),
            7 => int(low(&[(a[1], written(data(2)))], &|p| self.so_recv(v(0), p[0], size(2), v(3)))),
            // sendto(s, buf, len, flags, to, tolen)
            8 => int(low(&[(a[1], read(data(2))), (a[4], sockaddr(5))],
                         &|p| self.so_sendto(v(0), p[0], size(2), v(3), p[1], v(5)))),
            // recvfrom(s, buf, len, flags, from, fromlen*)
            9 => int(self.t64_placed(&[(a[1], written(data(2)))], a[4], a[5],
                                     |p| self.so_recvfrom(v(0), p[0], size(2), v(3), p[1], p[2]))),
            // getsockopt(s, level, name, value, len*); setsockopt(…, len)
            14 => int(self.t64_placed(&[], a[3], a[4], |p| self.get_socket_option(v(0), v(1), v(2), p[0], p[1], TimevalWidth::Bits64))),
            15 => int(low(&[(a[3], read(v(4).min(PLACED_MAX)))],
                          &|p| self.set_socket_option(v(0), v(1), v(2), p[0], v(4), TimevalWidth::Bits64))),
            // poll(fds, nfds, timeout): more than it takes is the handler's to refuse.
            16 => {
                let records = if v(1) > MAX_POLL { 0 } else { v(1) * POLLFD_LEN };
                int(low(&[(a[0], written(records))], &|p| self.t64_poll(p[0], v(1), v(2) as i32)))
            }
            // select(nfds, read, write, except, timeout)
            17 => int(low(&[(a[1], set), (a[2], set), (a[3], set), (a[4], read(TIMEVAL_LEN))],
                          &|p| self.select_with([p[0], p[1], p[2]], p[3], TimevalWidth::Bits64))),
            18 => int(self.t64_ioctl_native(v(0), v(1), a[2])),
            // getaddrinfo(node, service, hints, res): an 8-byte place.
            19 => int(self.t64_low(&[(a[0], Span::Str), (a[1], Span::Str), (a[2], read(HINTS_LEN)), (a[3], written(8))], Fail::Eai,
                                   |p| self.t64_getaddrinfo(p[0], p[1], p[2], p[3]))),
            // freeaddrinfo(res): the chain getaddrinfo made, below 4 GB.
            20 => int(self.net_freeaddrinfo(self.low_of(GuestPtr::wide(a[0])).unwrap_or(NO_MEMORY))),
            // getnameinfo(sa, salen, host, hostlen, serv, servlen, flags)
            21 => int(self.t64_low(&[(a[0], sockaddr(1)), (a[2], written(name(3))), (a[4], written(name(5)))], Fail::Eai,
                                   |p| self.net_getnameinfo(&[p[0], v(1), p[1], name(3), p[2], name(5), v(6), 0, 0, 0]))),
            // gai_strerror(code): a string of Warpine's below 4 GB.
            22 => self.we_raise(self.net_gai_strerror(v(0))),
            // inet_pton(af, src, dst)
            23 => int(low(&[(a[1], Span::Str), (a[2], written(address(v(0))))], &|p| self.net_inet_pton(v(0), p[0], p[1]))),
            // inet_ntop(af, src, dst, size): the program's `dst` back.
            24 => {
                let rc = self.t64_low(&[(a[1], read(address(v(0)))), (a[2], written(name(3)))], Fail::Null,
                                      |p| self.net_inet_ntop(v(0), p[0], p[1], name(3)));
                if rc == 0 { 0 } else { a[2] }
            }
            // gethostname(name, len): a `size_t`.
            25 => { let len = size(1).min(NAME_MAX); int(low(&[(a[0], written(len))], &|p| self.so_gethostname(p[0], len))) }
            26 => int(low(&[(a[0], Span::Str)], &|p| self.t64_if_nametoindex(p[0]))),
            // if_indextoname(index, buf): the program's `buf` back.
            27 => {
                let rc = self.t64_low(&[(a[1], written(IF_NAMESIZE as u32))], Fail::Null, |p| self.t64_if_indextoname(v(0), p[0]));
                if rc == 0 { 0 } else { a[1] }
            }
            // The calls without pointers.
            _ => int(self.tcpip64_call(ordinal, [v(0), v(1), v(2), 0, 0, 0, 0, 0, 0, 0])),
        }
    }

    /// ioctl(s, request, argp) with `argp` where the program has it: an
    /// `int`, a `struct ifreq`, or a `struct ifconf` whose buffer is taken
    /// where it lies too (at most [`IFCONF_ROOM_MAX`] bytes of one past
    /// 4 GB), the handler given a record of Warpine's that names it.
    fn t64_ioctl_native(&self, s: u32, request: u32, argp: u64) -> u32 {
        use super::netif::IfRequest;
        let record = match super::netif::interface_ioctl(request) {
            // FIONBIO only reads its `int`; a request that is none reads nothing.
            None => {
                let span = match super::tcpip_util::socket_ioctl(request) {
                    Some(super::tcpip_util::SocketIoctl::NonBlocking) => INT,
                    Some(_) => PLACE,
                    None => read(0),
                };
                return self.t64_low(&[(argp, span)], Fail::Fault, |p| self.t64_ioctl(s, request, p[0]));
            }
            Some((IfRequest::Conf, _)) => GuestPtr::wide(argp),
            Some(_) => return self.t64_low(&[(argp, written(IFREQ_LEN))], Fail::Fault, |p| self.t64_ioctl(s, request, p[0])),
        };
        let conf = (self.read_at::<u64>(record), record.checked_add(8).and_then(|at| self.read_at::<u64>(at)));
        // A record that is no memory, or a length that is none: the
        // handler's to refuse.
        let (Some(len), Some(buffer)) = conf else { return self.t64_ioctl(s, request, NO_MEMORY) };
        if (len as i64) < 0 || !self.output_ok_at(record, IFCONF_LEN as usize) {
            return self.t64_low(&[(argp, written(IFCONF_LEN))], Fail::Fault, |p| self.t64_ioctl(s, request, p[0]));
        }
        // A buffer below 4 GB or in the window stays as the program
        // named it; one in the area is its copy, with the room the copy has.
        let in_area = self.low_of(GuestPtr::wide(buffer)).is_none();
        let room = if in_area { len.min(u64::from(IFCONF_ROOM_MAX)) } else { len };
        let span = if in_area { written(room as u32) } else { read(0) };
        self.t64_low(&[(buffer, span)], Fail::Fault, |p| {
            let named = if in_area { u64::from(p[0]) } else { buffer };
            let Some(copy) = self.alloc_for_warpine(IFCONF_LEN) else { return self.socket_failure(super::tcpip::SOCE_NOBUFS) };
            let mut image = room.to_le_bytes().to_vec();
            image.extend_from_slice(&named.to_le_bytes());
            let mut rc = match self.guest_write_bytes(copy, &image) {
                Some(()) => self.t64_ioctl(s, request, copy),
                None => self.socket_failure(SOCE_FAULT),
            };
            // The bytes written, into the program's `ifc_len`.
            if rc == 0 && self.guest_read::<u64>(copy).and_then(|n| self.write_at::<u64>(record, n)).is_none() {
                rc = self.socket_failure(SOCE_FAULT);
            }
            self.shared.mem_mgr.lock_or_recover().free(copy);
            rc
        })
    }

    /// TCPIP64 call `ordinal` (a module ordinal) with its pointers below
    /// 4 GB, as `tcpip64_native` gives them: the result's 32 bits (`Ret`
    /// says how they widen).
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

    /// A WE loader with a block in the reservation area.
    fn loader_with_area() -> (Loader, u64) {
        use super::super::constants::{PAG_COMMIT, PAG_READ, PAG_WRITE, WE_EXT_AREA};
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x1_0000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        assert!(at >= WE_EXT_AREA);
        (l, at)
    }

    fn args(a: &[u64]) -> [u64; NATIVE_ARGS] {
        let mut out = [0u64; NATIVE_ARGS];
        out[..a.len()].copy_from_slice(a);
        out
    }

    /// Round twenty-one (ADR-0213 stage 4): every call with each of its
    /// pointers at an address that is no memory (in the window's range,
    /// past the area, in the last page of all) answers without taking
    /// Warpine down, and a call that must read or write there fails.
    #[test]
    fn pointers_that_are_no_memory_fail_every_call() {
        use super::super::constants::WE_EXT_AREA;
        let (l, at) = loader_with_area();
        let s = u64::from(l.so_socket(2, 2, 0));
        let nowhere = [0x7000_0000_0000, WE_EXT_AREA + l.shared.ext_area.load(std::sync::atomic::Ordering::Acquire) - 0x1000, u64::MAX - 0xFFF, u64::MAX];
        for c in CALLS {
            for k in (0..c.args).filter(|k| c.pointers & (1 << k) != 0) {
                for bad in nowhere {
                    // Lengths of 16 and a socket where one is asked; the
                    // other pointers in the area, their places saying 16.
                    let mut a = [16u64; NATIVE_ARGS];
                    for i in (0..usize::from(c.args)).filter(|i| c.pointers & (1 << i) != 0) {
                        a[i] = at + 0x1000 * (i as u64 + 1);
                        l.write_at::<u64>(GuestPtr::wide(a[i]), 16).unwrap();
                    }
                    if !matches!(c.name, "poll" | "getaddrinfo" | "freeaddrinfo" | "getnameinfo" | "inet_pton" | "inet_ntop" | "gethostname"
                                 | "if_nametoindex" | "if_indextoname" | "select") { a[0] = s; }
                    if matches!(c.name, "inet_pton" | "inet_ntop") { a[0] = 2; }
                    if c.name == "poll" { a[1] = 1; a[2] = 0; }
                    if c.name == "select" { a[0] = 0; l.write_at::<u64>(GuestPtr::wide(a[4]), 0).unwrap(); l.write_at::<u64>(GuestPtr::wide(a[4] + 8), 0).unwrap(); }
                    if c.name == "getsockopt" || c.name == "setsockopt" { a[1] = 0xFFFF; a[2] = 0x1006; }
                    if c.name == "ioctl" { a[1] = 0x4004_667F; }
                    a[usize::from(k)] = bad;
                    let rax = l.tcpip64_native(c.ordinal, a);
                    // inet_pton answers 1 for an address it read (0: text
                    // that is none, as a string that cannot be read is).
                    // if_nametoindex answers 0 for no interface.
                    let failed = match c.ret {
                        Ret::Int if c.name == "inet_pton" => rax != 1,
                        Ret::Int if c.name == "if_nametoindex" => rax == 0,
                        Ret::Int => rax != 0,
                        Ret::Ptr => rax == 0,
                    };
                    // freeaddrinfo of what is no chain frees nothing (0).
                    // This test holds that no call takes Warpine down or
                    // succeeds; the sample checks `EFAULT` itself.
                    assert!(failed || c.name == "freeaddrinfo", "{} argument {k} at {bad:#x}: {rax:#x}", c.name);
                }
            }
        }
        l.so_close(s as u32);
    }

    /// The calls' memory in the reservation area: an address's text both
    /// ways with the program's own pointer back, the host's name, an
    /// interface list whose record and buffer both lie there, and a
    /// `size_t` past 4 GB taken as the most a call moves.
    #[test]
    fn native_calls_take_memory_in_the_area() {
        let (l, at) = loader_with_area();
        let put = |va: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(va), bytes).expect("the area's memory");
        let get = |va: u64, n: usize| l.read_bytes_at(GuestPtr::wide(va), n).expect("the area's memory");
        let (text, addr, out) = (at + 0xFFA, at + 0x2000, at + 0x3000);
        put(text, b"127.0.0.1\0");
        assert_eq!(l.tcpip64_native(23, args(&[2, text, addr])), 1, "inet_pton, its text across two pages");
        assert_eq!(get(addr, 4), [127, 0, 0, 1]);
        assert_eq!(l.tcpip64_native(24, args(&[2, addr, out, 32])), out, "inet_ntop gives the program's pointer back");
        assert_eq!(get(out, 10), b"127.0.0.1\0");
        assert_eq!(l.tcpip64_native(24, args(&[2, addr, out, 4])), 0, "too short a buffer: NULL");
        // The block is as long as the most a name's buffer is taken as.
        assert_eq!(l.tcpip64_native(25, args(&[at, 0x1_0000_0040])), 0, "gethostname, its size past 4 GB");
        assert_ne!(get(at, 1)[0], 0);
        assert_eq!(l.tcpip64_native(25, args(&[out, 0x1_0000_0040])), u64::MAX, "a buffer shorter than it says");
        // if_indextoname(index, buf) and back.
        put(text, b"lo\0");
        let index = l.tcpip64_native(26, args(&[text]));
        assert_ne!(index, 0);
        assert_eq!(l.tcpip64_native(27, args(&[index, out])), out);
        assert_eq!(get(out, 3), b"lo\0");
        // SIOCGIFCONF: `ifc_len` and `ifc_buf` in the area, the list too.
        let s = u64::from(l.so_socket(2, 2, 0));
        let (conf, list) = (at + 0x4000, at + 0x5FF0);
        put(conf, &(32u64 * 32).to_le_bytes());
        put(conf + 8, &list.to_le_bytes());
        assert_eq!(l.tcpip64_native(18, args(&[s, 0xC010_6924, conf])), 0);
        let len = u64::from_le_bytes(get(conf, 8).try_into().unwrap());
        assert!(len > 0 && len % 32 == 0, "{len}");
        assert_eq!(get(conf + 8, 8), list.to_le_bytes(), "the program's pointer kept");
        assert!(get(list, len as usize).chunks(32).any(|e| e[20..24] == [127, 0, 0, 1]), "the loopback listed");
        // A buffer that is no memory fails it, a negative length too.
        put(conf, &(32u64 * 32).to_le_bytes());
        put(conf + 8, &0x7000_0000_0000u64.to_le_bytes());
        assert_eq!(l.tcpip64_native(18, args(&[s, 0xC010_6924, conf])), u64::MAX);
        put(conf, &u64::MAX.to_le_bytes());
        assert_eq!(l.tcpip64_native(18, args(&[s, 0xC010_6924, conf])), u64::MAX);
        // A `socklen_t`'s register may hold anything above its 32 bits.
        assert_eq!(l.tcpip64_native(24, args(&[2, addr, out, 0x1_0000_0004])), 0, "inet_ntop's size is 4, not 64 KB");
        // getsockopt(s, SOL_SOCKET, SO_RCVBUF, value, len*): the value in
        // the area, its length's place below 4 GB saying far more than
        // the value's copy holds; the handler reads the length taken.
        const PLACE_LOW: u32 = 0x9000;
        l.guest_write::<u32>(PLACE_LOW, 0x10_0000).unwrap();
        assert_eq!(l.tcpip64_native(14, args(&[s, 0xFFFF, 0x1002, at + 0x6000, u64::from(PLACE_LOW)])), 0);
        assert_eq!(l.guest_read::<u32>(PLACE_LOW), Some(4), "the option's length, into the program's place");
        assert_ne!(u32::from_le_bytes(get(at + 0x6000, 4).try_into().unwrap()), 0);
        // The place in the area too, and one that says more than is
        // taken and is not asked for keeps the program's word.
        put(at + 0x7800, &0x10_0000u32.to_le_bytes());
        assert_eq!(l.tcpip64_native(14, args(&[s, 0xFFFF, 0x1002, at + 0x6000, at + 0x7800])), 0);
        assert_eq!(get(at + 0x7800, 4), 4u32.to_le_bytes());
        put(at + 0x7800, &0x10_0000u32.to_le_bytes());
        assert_eq!(l.tcpip64_native(14, args(&[u64::from(u32::MAX - 1), 0xFFFF, 0x1002, at + 0x6000, at + 0x7800])), u64::MAX, "no socket");
        assert_eq!(get(at + 0x7800, 4), 0x10_0000u32.to_le_bytes());
        // FIONBIO reads its int from a page the program may not write.
        use super::super::constants::PAG_READ;
        put(at + 0x8000, &1u32.to_le_bytes());
        assert_eq!(l.ext_set_mem(l.ext_offset(at + 0x8000).unwrap(), 0x1000, PAG_READ), NO_ERROR);
        assert_eq!(l.tcpip64_native(18, args(&[s, 0x8004_667E, at + 0x8000])), 0, "FIONBIO");
        // bind(s, addr, len): an address at its block's end, its length a
        // sockaddr_storage's; what a handler reads of it is there.
        let last = at + 0x1_0000 - 16;
        put(last, &[16, 2, 0, 0, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(l.tcpip64_native(2, args(&[s, last, 16])), 0, "bind");
        // A send of 5 bytes from memory that is none.
        assert_eq!(l.tcpip64_native(6, args(&[s, 0x7000_0000_0000, 5, 0])), u64::MAX, "no memory");
        l.so_close(s as u32);
        // A 32-bit program reaches none.
        l.shared.we_program.store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(l.tcpip64_native(1, args(&[2, 1, 0])), u64::MAX);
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
