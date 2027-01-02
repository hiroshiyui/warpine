// SPDX-License-Identifier: GPL-3.0-or-later
//
// SO32DLL / TCP32DLL — OS/2 TCP/IP Socket API emulation.
//
// Implements the core BSD socket APIs exported by OS/2 Warp's SO32DLL.DLL and
// TCP32DLL.DLL (a re-export layer with identical ordinals).  All calls are
// forwarded to the Linux host via libc syscalls; OS/2 socket handles are mapped
// to Linux file descriptors in `SocketManager`.
//
// # Handle semantics
// `socket()` allocates a new OS/2 socket number (the lowest free one from 1,
// below `MAXSOCKETS`, ADR-0183) and stores the mapping number → Linux fd in
// `SocketManager`.  `soclose()` removes the
// mapping and calls `close(2)`.  Handles are private to this manager and do not
// collide with `HandleManager` (which starts at PIPE_HANDLE_BASE = 0x1000).
//
// # sockaddr layout
// Guest addresses (`sockaddr_in`, and `sockaddr_in6` with `AF_INET6` = 24)
// come in BSD 4.3's layout (a 16-bit family) or BSD 4.4's (`sa_len`, an
// 8-bit family, Open Watcom's headers); `sockaddr.rs` converts them to the
// host's and back in the process's layout (ADR-0181).
//
// # select() fd_set translation
// The OS/2 TCP/IP `fd_set` is a count and an array of socket numbers (Open
// Watcom `h/os2/types.h`), not a bit mask, so any socket number fits. Each
// listed socket is looked up, watched with poll(2) (no host FD_SETSIZE
// limit) and written back if ready; see `so_select`.
//
// # gethostbyname / getservbyname
// The resolved result is written into a scratch buffer owned by `SocketManager`
// and registered in `SharedState::mem_mgr` so it remains accessible after the
// call returns.
//
// # sock_errno()
// OS/2's `sock_errno()` returns the thread's error from its last failed
// socket call (`sock_errors.rs`); a success leaves it.
//
// # SOCE* error codes (from OS/2 Warp TCP/IP toolkit <nerrno.h>)
//   These mirror BSD errno values but diverge at EWOULDBLOCK and above.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::sync::Arc;

use tracing::{debug, warn};

use super::sock_errors::{set_host_error, set_sock_error, sock_error};
use super::sock_io::{Modes, Sock, Waiting, Way, OS2_MSG_PEEK, OS2_MSG_WAITALL};
use super::MutexExt;

// ── SOCE* error code constants ────────────────────────────────────────────────

/// What `sock_errno` adds to the BSD numbers below (<nerrno.h>; 0 only
/// for the stack's own kernel code).
pub const SOCBASEERR: u32 = 10000;
/// The first socket number (ADR-0183; 0 is left unused, unverified).
pub const FIRST_SOCKET: u32 = 1;
/// `MAXSOCKETS` (Open Watcom's `types.h`): socket numbers stay below it.
pub const MAXSOCKETS: u32 = 32768;
/// The largest guest sockaddr written back (`sockaddr_storage`, 128 bytes).
pub(crate) const MAX_GUEST_SOCKADDR: usize = 128;
/// `BSDMAXSOCKETS` (Open Watcom's `types.h`): the most bits a BSD
/// `select` mask (`bsdselect`) holds.
pub const BSDMAXSOCKETS: u32 = 2048;
pub const SOCE_INTR:           i32 = 4;
pub const SOCE_NOSPC:          i32 = 28;
pub const SOCE_PIPE:           i32 = 32;
pub const SOCE_NXIO:           i32 = 6;
pub const SOCE_BADF:           i32 = 9;
pub const SOCE_ACCES:          i32 = 13;
pub const SOCE_FAULT:          i32 = 14;
pub const SOCE_INVAL:          i32 = 22;
pub const SOCE_MFILE:          i32 = 24;
pub const SOCE_WOULDBLOCK:     i32 = 35;
pub const SOCE_INPROGRESS:     i32 = 36;
pub const SOCE_ALREADY:        i32 = 37;
pub const SOCE_NOTSOCK:        i32 = 38;
pub const SOCE_DESTADDRREQ:    i32 = 39;
pub const SOCE_MSGSIZE:        i32 = 40;
pub const SOCE_PROTOTYPE:      i32 = 41;
pub const SOCE_NOPROTOOPT:     i32 = 42;
pub const SOCE_PROTONOSUPPORT: i32 = 43;
pub const SOCE_SOCKTNOSUPPORT: i32 = 44;
pub const SOCE_OPNOTSUPP:      i32 = 45;
pub const SOCE_PFNOSUPPORT:    i32 = 46;
pub const SOCE_AFNOSUPPORT:    i32 = 47;
pub const SOCE_ADDRINUSE:      i32 = 48;
pub const SOCE_ADDRNOTAVAIL:   i32 = 49;
pub const SOCE_NETDOWN:        i32 = 50;
pub const SOCE_NETUNREACH:     i32 = 51;
pub const SOCE_NETRESET:       i32 = 52;
pub const SOCE_CONNABORTED:    i32 = 53;
pub const SOCE_CONNRESET:      i32 = 54;
pub const SOCE_NOBUFS:         i32 = 55;
pub const SOCE_ISCONN:         i32 = 56;
pub const SOCE_NOTCONN:        i32 = 57;
pub const SOCE_SHUTDOWN:       i32 = 58;
pub const SOCE_TIMEDOUT:       i32 = 60;
pub const SOCE_CONNREFUSED:    i32 = 61;
pub const SOCE_HOSTDOWN:       i32 = 64;
pub const SOCE_HOSTUNREACH:    i32 = 65;

/// Maximum byte count accepted from guest for any single socket buffer operation.
pub(crate) const MAX_SOCKET_BUF: usize = 64 * 1024;
/// The longest DNS message the resolver helpers read (RFC 1035 TCP limit).
pub(crate) const MAX_MESSAGE: u32 = 65535;

// OS/2 socket success value
const SOCK_SUCCESS: u32 = 0;
// OS/2 socket error sentinel (returned from socket API on error)
pub(crate) const SOCK_ERROR: u32 = u32::MAX; // -1 as u32

// ── Socket option numbers (OS/2 toolkit <sys/socket.h>, <netinet/in.h>,
//    <netinet/tcp.h>; BSD numbering, unlike Linux's) ──────────────────────────
pub const OS2_SOL_SOCKET:     u32 = 0xFFFF;
pub const OS2_IPPROTO_TCP:    u32 = 6;
pub const OS2_TCP_NODELAY:    u32 = 0x0001;
pub const OS2_SO_DEBUG:       u32 = 0x0001;
pub const OS2_SO_ACCEPTCONN:  u32 = 0x0002;
pub const OS2_SO_REUSEADDR:   u32 = 0x0004;
pub const OS2_SO_KEEPALIVE:   u32 = 0x0008;
pub const OS2_SO_DONTROUTE:   u32 = 0x0010;
pub const OS2_SO_BROADCAST:   u32 = 0x0020;
pub const OS2_SO_LINGER:      u32 = 0x0080;
pub const OS2_SO_OOBINLINE:   u32 = 0x0100;
pub const OS2_SO_REUSEPORT:   u32 = 0x1000;
pub const OS2_SO_SNDBUF:      u32 = 0x1001;
pub const OS2_SO_RCVBUF:      u32 = 0x1002;
pub const OS2_SO_SNDLOWAT:    u32 = 0x1003;
pub const OS2_SO_RCVLOWAT:    u32 = 0x1004;
pub const OS2_SO_ERROR:       u32 = 0x1007;
pub const OS2_SO_TYPE:        u32 = 0x1008;
pub const OS2_SO_SNDTIMEO:     u32 = 0x1005;
pub const OS2_SO_RCVTIMEO:     u32 = 0x1006;

// `IPPROTO_IP`'s options, as Open Watcom's `h/os2/netinet/in.h` numbers
// them (ADR-0181): an `int`, a `u_char` (the multicast TTL and loop), an
// `in_addr` (the multicast interface) or an `ip_mreq` (two `in_addr`s),
// each laid out as Linux's.
pub const IPPROTO_IP:          u32 = 0;
pub const IP_MULTICAST_IF:     u32 = 2;
pub const IP_MULTICAST_TTL:    u32 = 3;
pub const IP_MULTICAST_LOOP:   u32 = 4;
pub const IP_ADD_MEMBERSHIP:   u32 = 5;
pub const IP_DROP_MEMBERSHIP:  u32 = 6;
pub const IP_TOS:              u32 = 8;
pub const IP_TTL:              u32 = 9;

// `IPPROTO_IPV6`'s options (RFC 3493 §5.2, RFC 3542): Warpine's own
// numbers, BSD's (ADR-0181, unverified), as no OS/2 header has them. An
// `int` or `u_int`, or an `ipv6_mreq` (an `in6_addr` and a `u_int`).
pub const IPPROTO_IPV6:        u32 = 41;
pub const IPV6_UNICAST_HOPS:   u32 = 4;
pub const IPV6_MULTICAST_IF:   u32 = 9;
pub const IPV6_MULTICAST_HOPS: u32 = 10;
pub const IPV6_MULTICAST_LOOP: u32 = 11;
pub const IPV6_JOIN_GROUP:     u32 = 12;
pub const IPV6_LEAVE_GROUP:    u32 = 13;
pub const IPV6_V6ONLY:         u32 = 27;

/// Longest option value passed through `setsockopt` (the largest supported
/// option, `ipv6_mreq`, is 20 bytes).
const MAX_SOCKOPT_LEN: u32 = 64;

/// How an option's value is laid out: as the host's, or a `timeval`
/// (`SO_SNDTIMEO` / `SO_RCVTIMEO`) converted between the guest's and the
/// host's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SockoptValue { Same, Timeval }

/// A guest's `struct timeval`: two `long`s, 4 bytes each in a 32-bit
/// program, 8 in a WE one (ADR-0181).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimevalWidth { Bits32 = 8, Bits64 = 16 }

/// A guest `timeval` (`bytes`, at least `width` of them) as the host's;
/// None when it is short or negative.
pub fn timeval_from_guest(bytes: &[u8], width: TimevalWidth) -> Option<libc::timeval> {
    let (sec, usec) = match width {
        TimevalWidth::Bits32 => {
            let b = bytes.get(..8)?;
            (i64::from(i32::from_le_bytes(b[..4].try_into().ok()?)), i64::from(i32::from_le_bytes(b[4..].try_into().ok()?)))
        }
        TimevalWidth::Bits64 => {
            let b = bytes.get(..16)?;
            (i64::from_le_bytes(b[..8].try_into().ok()?), i64::from_le_bytes(b[8..].try_into().ok()?))
        }
    };
    if sec < 0 || !(0..1_000_000).contains(&usec) { return None; }
    Some(libc::timeval { tv_sec: sec as libc::time_t, tv_usec: usec as libc::suseconds_t })
}

/// A host `timeval` as the guest's (a 32-bit one's seconds saturated).
pub fn timeval_to_guest(tv: &libc::timeval, width: TimevalWidth) -> Vec<u8> {
    match width {
        TimevalWidth::Bits32 => {
            let sec = i32::try_from(tv.tv_sec).unwrap_or(i32::MAX);
            [sec.to_le_bytes(), (tv.tv_usec as i32).to_le_bytes()].concat()
        }
        TimevalWidth::Bits64 => [tv.tv_sec.to_le_bytes(), tv.tv_usec.to_le_bytes()].concat(),
    }
}

/// [`linux_sockopt`] with how its value is laid out.
pub fn linux_sockopt_value(level: u32, optname: u32) -> Option<(i32, i32, SockoptValue)> {
    if level == OS2_SOL_SOCKET {
        let name = match optname {
            OS2_SO_SNDTIMEO => libc::SO_SNDTIMEO,
            OS2_SO_RCVTIMEO => libc::SO_RCVTIMEO,
            _ => return linux_sockopt(level, optname).map(|(l, n)| (l, n, SockoptValue::Same)),
        };
        return Some((libc::SOL_SOCKET, name, SockoptValue::Timeval));
    }
    linux_sockopt(level, optname).map(|(l, n)| (l, n, SockoptValue::Same))
}

/// The Linux `(level, optname)` of an OS/2 socket option whose value is
/// laid out as Linux's (an `int`, `struct linger`, `in_addr`, `ip_mreq`,
/// `ipv6_mreq`), or `None` when Warpine does not support it; the
/// timeouts are [`linux_sockopt_value`]'s.
pub fn linux_sockopt(level: u32, optname: u32) -> Option<(i32, i32)> {
    match level {
        IPPROTO_IP => {
            let name = match optname {
                IP_MULTICAST_IF => libc::IP_MULTICAST_IF,
                IP_MULTICAST_TTL => libc::IP_MULTICAST_TTL,
                IP_MULTICAST_LOOP => libc::IP_MULTICAST_LOOP,
                IP_ADD_MEMBERSHIP => libc::IP_ADD_MEMBERSHIP,
                IP_DROP_MEMBERSHIP => libc::IP_DROP_MEMBERSHIP,
                IP_TOS => libc::IP_TOS,
                IP_TTL => libc::IP_TTL,
                _ => return None,
            };
            Some((libc::IPPROTO_IP, name))
        }
        IPPROTO_IPV6 => {
            let name = match optname {
                IPV6_UNICAST_HOPS => libc::IPV6_UNICAST_HOPS,
                IPV6_MULTICAST_IF => libc::IPV6_MULTICAST_IF,
                IPV6_MULTICAST_HOPS => libc::IPV6_MULTICAST_HOPS,
                IPV6_MULTICAST_LOOP => libc::IPV6_MULTICAST_LOOP,
                IPV6_JOIN_GROUP => libc::IPV6_ADD_MEMBERSHIP,
                IPV6_LEAVE_GROUP => libc::IPV6_DROP_MEMBERSHIP,
                IPV6_V6ONLY => libc::IPV6_V6ONLY,
                _ => return None,
            };
            Some((libc::IPPROTO_IPV6, name))
        }
        OS2_SOL_SOCKET => {
            let name = match optname {
                OS2_SO_DEBUG => libc::SO_DEBUG,
                OS2_SO_ACCEPTCONN => libc::SO_ACCEPTCONN,
                OS2_SO_REUSEADDR => libc::SO_REUSEADDR,
                OS2_SO_KEEPALIVE => libc::SO_KEEPALIVE,
                OS2_SO_DONTROUTE => libc::SO_DONTROUTE,
                OS2_SO_BROADCAST => libc::SO_BROADCAST,
                OS2_SO_LINGER => libc::SO_LINGER,
                OS2_SO_OOBINLINE => libc::SO_OOBINLINE,
                OS2_SO_REUSEPORT => libc::SO_REUSEPORT,
                OS2_SO_SNDBUF => libc::SO_SNDBUF,
                OS2_SO_RCVBUF => libc::SO_RCVBUF,
                OS2_SO_SNDLOWAT => libc::SO_SNDLOWAT,
                OS2_SO_RCVLOWAT => libc::SO_RCVLOWAT,
                OS2_SO_ERROR => libc::SO_ERROR,
                OS2_SO_TYPE => libc::SO_TYPE,
                _ => return None,
            };
            Some((libc::SOL_SOCKET, name))
        }
        OS2_IPPROTO_TCP if optname == OS2_TCP_NODELAY => Some((libc::IPPROTO_TCP, libc::TCP_NODELAY)),
        _ => None,
    }
}

// ── select() fd_set ───────────────────────────────────────────────────────────
//
// The OS/2 TCP/IP `fd_set` of Open Watcom's `h/os2/types.h` (the TCP/IP 5.0
// layout): `u_short fd_count` (2 bytes of padding follow, `#pragma pack(4)`)
// and `int fd_array[FD_SETSIZE]` with FD_SETSIZE 64 — a count and the socket
// numbers themselves, so any socket number fits (Warpine's start at 1, ADR-0183).

/// `FD_SETSIZE`: socket numbers one `fd_set` holds.
pub const OS2_FD_SETSIZE: usize = 64;
/// Offset of `fd_array` (after `fd_count` and its padding).
const OS2_FD_ARRAY_OFFSET: usize = 4;
/// Size of an OS/2 `fd_set`.
pub const OS2_FD_SET_BYTES: usize = OS2_FD_ARRAY_OFFSET + 4 * OS2_FD_SETSIZE;
/// How long one poll(2) waits before `select` checks for an interrupt.
const SELECT_POLL_SLICE: std::time::Duration = std::time::Duration::from_millis(100);

/// `os2_select`'s timeout that waits until a socket is ready (TCP/IP
/// Programming Reference).
const OS2_SELECT_WAIT_FOREVER: i32 = -1;

/// What `os2_select` writes over a socket number that was not ready.
const OS2_SELECT_NOT_READY: i32 = -1;

/// The most sockets one `os2_select` takes, read, write and exception lists
/// together: the 2048 of TCP/IP 4.0's BSD `FD_SETSIZE` (`stack16/sys/select.h`);
/// Warpine's bound, unverified (ADR-0173).
pub const OS2_SELECT_MAX: usize = 2048;

/// The number of sockets `os2_select`'s three counts add up to, or `None`
/// for a negative count or more than [`OS2_SELECT_MAX`].
fn os2_select_total(counts: [i32; 3]) -> Option<usize> {
    let total = counts.iter().try_fold(0usize, |sum, &c| sum.checked_add(usize::try_from(c).ok()?))?;
    (total <= OS2_SELECT_MAX).then_some(total)
}

/// The socket numbers of an `fd_set` (`OS2_FD_SET_BYTES` bytes); `None`
/// when `fd_count` is above `FD_SETSIZE`.
pub fn read_fd_list(bytes: &[u8]) -> Option<Vec<u32>> {
    let count = usize::from(u16::from_le_bytes([*bytes.first()?, *bytes.get(1)?]));
    if count > OS2_FD_SETSIZE {
        return None;
    }
    (0..count).map(|i| {
        let at = OS2_FD_ARRAY_OFFSET + 4 * i;
        bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }).collect()
}

/// Bytes of a BSD `select` mask of `nfds` bits: whole 32-bit words.
pub fn bsd_mask_bytes(nfds: u32) -> usize {
    nfds.div_ceil(32) as usize * 4
}

/// The socket numbers whose bits are set in a BSD mask, below `nfds`.
pub fn read_bsd_mask(mask: &[u8], nfds: u32) -> Vec<u32> {
    (0..nfds).filter(|&n| mask.get((n / 8) as usize).is_some_and(|b| b & (1 << (n % 8)) != 0)).collect()
}

/// A BSD mask of `nfds` bits with `sockets`' bits set (little-endian words:
/// bit `n % 32` of word `n / 32` is bit `n % 8` of byte `n / 8`).
pub fn write_bsd_mask(sockets: &[u32], nfds: u32) -> Vec<u8> {
    let mut out = vec![0u8; bsd_mask_bytes(nfds)];
    for &n in sockets.iter().filter(|&&n| n < nfds) {
        out[(n / 8) as usize] |= 1 << (n % 8);
    }
    out
}

/// An `fd_set` holding `sockets` (at most `FD_SETSIZE`; more are dropped).
pub fn write_fd_list(sockets: &[u32]) -> [u8; OS2_FD_SET_BYTES] {
    let mut out = [0u8; OS2_FD_SET_BYTES];
    let n = sockets.len().min(OS2_FD_SETSIZE);
    out[..2].copy_from_slice(&(n as u16).to_le_bytes());
    for (i, s) in sockets[..n].iter().enumerate() {
        let at = OS2_FD_ARRAY_OFFSET + 4 * i;
        out[at..at + 4].copy_from_slice(&s.to_le_bytes());
    }
    out
}

/// Whether a polled socket counts as ready for its set, as select(2) does:
/// readable or writable also on an error or hang-up.
fn select_ready(p: &libc::pollfd) -> bool {
    let hit = match p.events {
        libc::POLLIN => libc::POLLIN | libc::POLLHUP | libc::POLLERR,
        libc::POLLOUT => libc::POLLOUT | libc::POLLHUP | libc::POLLERR,
        _ => libc::POLLPRI,
    };
    p.revents & hit != 0
}

// ── SocketManager ─────────────────────────────────────────────────────────────

/// The database records' scratch buffer: a region each for the hostent,
/// servent and netent last returned (as OS/2's static records are), so one
/// call does not overwrite another's record, and every name is cut to its
/// region. The hostent's is larger: it holds every address and the
/// aliases (ADR-0181).
const SCRATCH_REGION: u32 = 0x100;
const SCRATCH_HOSTENT_SIZE: u32 = 0x400;
const SCRATCH_HOSTENT: u32 = 0;
const SCRATCH_SERVENT: u32 = SCRATCH_HOSTENT_SIZE;
const SCRATCH_NETENT: u32 = SCRATCH_SERVENT + SCRATCH_REGION;
const SCRATCH_SIZE: u32 = SCRATCH_NETENT + SCRATCH_REGION;

/// Tracks live OS/2 socket handles → Linux fd mappings and per-process state.
pub struct SocketManager {
    /// OS/2 socket handle → Linux file descriptor, shared with the calls
    /// using it: `soclose` only forgets the handle, and the descriptor
    /// closes when the last call using it is done (code review 2026-12-03:
    /// a number used after the lock was dropped could meanwhile name a
    /// descriptor opened elsewhere).
    sockets: HashMap<u32, Arc<Sock>>,
    /// Error code from the last failed socket call (returned by sock_errno).
    /// Scratch guest memory address for gethostbyname/getservbyname results.
    /// Allocated once from mem_mgr on first use; 256 bytes.
    pub scratch_addr: Option<u32>,
    /// `inet_ntoa`'s guest buffer (`tcpip_util.rs`), allocated on first use.
    pub ntoa_addr: Option<u32>,
    /// The guest buffer of the `protoent` the protocol calls return.
    pub protoent_addr: Option<u32>,
    /// `getprotoent`'s place in the protocol database.
    pub proto_cursor: usize,
    /// The services database `setservent` / `getservent` walk (name, port
    /// in network order, protocol), read once from the host's.
    pub services: Option<Vec<(String, i32, String)>>,
    /// `getservent`'s place in it.
    pub serv_cursor: usize,
    /// The host and network databases `sethostent` / `setnetent` read,
    /// and the places of `gethostent` / `getnetent` in them.
    pub hosts: Option<Vec<(Vec<String>, [u8; 4])>>,
    pub host_cursor: usize,
    pub networks: Option<Vec<(String, u32)>>,
    pub net_cursor: usize,
    /// Handles whose raw ICMP socket is a Linux ping socket
    /// (`tcpip_icmp.rs`, ADR-0152).
    pub ping: HashMap<u32, super::tcpip_icmp::PingSocket>,
    /// The layout of the process's socket addresses, from its first
    /// sockaddr (`sockaddr.rs`, ADR-0181); BSD 4.3 until one comes.
    pub layout: Option<super::sockaddr::Layout>,
    /// The `addrinfo` chains `getaddrinfo` made and `freeaddrinfo` has not
    /// given back, by their guest address (`tcpip_addrinfo.rs`).
    pub addrinfo_chains: std::collections::HashSet<u32>,
    /// `gai_strerror`'s guest buffer, allocated on first use.
    pub gai_text_addr: Option<u32>,
    /// The guest buffers of `sock_strerror`'s, `hstrerror`'s and
    /// `inet_nsap_ntoa`'s texts (TCPIP32, ADR-0182 step 3), allocated on
    /// first use; the next call overwrites each.
    pub strerror_addr: Option<u32>,
    pub hstrerror_addr: Option<u32>,
    pub nsap_text_addr: Option<u32>,
    /// The threads' places for `h_errno` (TCPIP32's `tcp_h_errno1`).
    pub h_errno: super::tcpip32::HErrnoPlaces,
    /// Descriptors `so_cancel` was called for: the next wait on one (a
    /// blocked call, or `select` / `os2_select` holding it) ends with
    /// `SOCEINTR` and clears it.
    cancelled: std::collections::HashSet<i32>,
    /// Descriptors of sockets closed while a call still used them: a call
    /// that waits on one ends ([`SocketManager::wait_ends`]), since nothing
    /// can name the socket any more. Off again when the number is a new
    /// socket's.
    closed: std::collections::HashSet<i32>,
    /// Handles `removesocketfromlist` took off the process's socket list
    /// (`addsockettolist` puts them back).
    unlisted: std::collections::HashSet<u32>,
}

impl Default for SocketManager {
    fn default() -> Self { Self::new() }
}

impl SocketManager {
    pub fn new() -> Self {
        Self {
            sockets: HashMap::new(),
            scratch_addr: None,
            ntoa_addr: None,
            protoent_addr: None,
            proto_cursor: 0,
            services: None,
            serv_cursor: 0,
            hosts: None,
            host_cursor: 0,
            networks: None,
            net_cursor: 0,
            ping: HashMap::new(),
            layout: None,
            addrinfo_chains: std::collections::HashSet::new(),
            gai_text_addr: None,
            strerror_addr: None,
            hstrerror_addr: None,
            h_errno: Default::default(),
            nsap_text_addr: None,
            cancelled: std::collections::HashSet::new(),
            closed: std::collections::HashSet::new(),
            unlisted: std::collections::HashSet::new(),
        }
    }

    /// Allocate a socket number owning `fd`, a descriptor nothing else
    /// owns: the lowest free one from `FIRST_SOCKET`, as POSIX numbers
    /// descriptors, so BSD bit masks hold them (ADR-0183). `None`, with
    /// `fd` closed, when all `MAXSOCKETS` are in use.
    pub fn alloc(&mut self, fd: i32) -> Option<u32> {
        self.alloc_with(fd, Modes::default())
    }

    /// [`Self::alloc`] of a socket with `modes` as the program's.
    fn alloc_with(&mut self, fd: i32, modes: Modes) -> Option<u32> {
        // SAFETY: the caller hands over a new descriptor nothing else owns.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        self.closed.remove(&fd);
        let h = self.free_number()?;
        self.sockets.insert(h, Arc::new(Sock::new(owned, modes)));
        Some(h)
    }

    /// The socket number the next `alloc` gives.
    fn free_number(&self) -> Option<u32> {
        (FIRST_SOCKET..MAXSOCKETS).find(|h| !self.sockets.contains_key(h))
    }

    /// Take a connection waiting on listening socket `sock` into the table
    /// with that socket's modes: its number and the peer's host sockaddr,
    /// or the host's `errno` (`EMFILE`, the connection left waiting, when
    /// no number is free).
    pub(crate) fn accept(&mut self, sock: &Sock) -> Result<(u32, Vec<u8>), i32> {
        if self.free_number().is_none() {
            let mut p = libc::pollfd { fd: sock.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one live pollfd; a timeout of 0 does not wait.
            return Err(if unsafe { libc::poll(&mut p, 1, 0) } > 0 { libc::EMFILE } else { libc::EAGAIN });
        }
        // SAFETY: an all-zero sockaddr_storage is valid.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: `storage` and `len` are live locals of the sizes passed.
        let fd = unsafe { libc::accept4(sock.as_raw_fd(), (&raw mut storage).cast(), &mut len, libc::SOCK_CLOEXEC) };
        if fd < 0 { return Err(last_errno()); }
        let h = self.alloc_with(fd, sock.modes()).ok_or(libc::EMFILE)?;
        Ok((h, storage_bytes(&storage, len).to_vec()))
    }

    /// The descriptor of an OS/2 socket handle; it stays open while the
    /// returned reference lives.
    pub fn lookup(&self, h: u32) -> Option<Arc<Sock>> {
        self.sockets.get(&h).cloned()
    }

    /// Forget handle `h`; its descriptor closes with the last reference
    /// (see [`close_socket`]).
    pub fn remove(&mut self, h: u32) -> Option<Arc<Sock>> {
        self.ping.remove(&h);
        self.unlisted.remove(&h);
        let fd = self.sockets.remove(&h);
        // A later socket may get the same descriptor number.
        if let Some(fd) = &fd {
            self.cancelled.remove(&fd.as_raw_fd());
            if Arc::strong_count(fd) > 1 { self.closed.insert(fd.as_raw_fd()); }
        }
        fd
    }

    /// `so_cancel`: mark socket `h`'s descriptor; FALSE when `h` is no
    /// socket.
    pub fn cancel(&mut self, h: u32) -> bool {
        let Some(fd) = self.sockets.get(&h).map(|f| f.as_raw_fd()) else { return false };
        self.cancelled.insert(fd);
        true
    }

    /// Whether descriptor `fd` was cancelled (`so_cancel`); the mark is
    /// taken, so one waiting call ends.
    pub fn take_cancel(&mut self, fd: i32) -> bool {
        self.cancelled.remove(&fd)
    }

    /// Why a call waiting on `fd` ends now: `so_cancel` (`SOCEINTR`), or
    /// its socket was closed, which answers as the next call on it would
    /// (`no_socket`; ADR-0244, unverified).
    pub(crate) fn wait_ends(&mut self, fd: i32, no_socket: i32) -> Option<i32> {
        if self.take_cancel(fd) { return Some(SOCE_INTR); }
        self.closed.contains(&fd).then_some(no_socket)
    }

    /// `removesocketfromlist` (TRUE) / `addsockettolist` (FALSE) for socket
    /// `h`: whether it was done (`h` a socket of this process, and on the
    /// list before a removal).
    pub fn set_listed(&mut self, h: u32, remove: bool) -> bool {
        if !self.sockets.contains_key(&h) { return false; }
        if remove { self.unlisted.insert(h) } else { self.unlisted.remove(&h); true }
    }

    /// Whether handle `h` is a raw ICMP socket kept as a ping socket.
    pub fn is_ping(&self, h: u32) -> bool {
        self.ping.contains_key(&h)
    }
}

// ── Free-standing helpers ─────────────────────────────────────────────────────

/// The name the host's resolver gives address `ip` (`getnameinfo` with
/// `NI_NAMEREQD`: /etc/hosts, then DNS); `Err` holds the `EAI_*` code.
pub fn reverse_name(ip: [u8; 4]) -> Result<String, i32> {
    // SAFETY: an all-zero sockaddr_in is valid.
    let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    sa.sin_family = libc::AF_INET as libc::sa_family_t;
    sa.sin_addr.s_addr = u32::from_ne_bytes(ip);
    let mut host = [0 as libc::c_char; 256];
    // SAFETY: `sa` and `host` are live buffers whose sizes are passed.
    let rc = unsafe {
        libc::getnameinfo(&sa as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                          host.as_mut_ptr(), host.len() as libc::socklen_t, std::ptr::null_mut(), 0, libc::NI_NAMEREQD)
    };
    if rc != 0 { return Err(rc); }
    // SAFETY: getnameinfo wrote a NUL-terminated name into `host`.
    let name = unsafe { std::ffi::CStr::from_ptr(host.as_ptr()) };
    Ok(name.to_string_lossy().into_owned())
}

/// What the host's resolver gives `name` (`getaddrinfo`: /etc/hosts, then
/// DNS) in host family `family` (`AF_INET`, `AF_INET6` or `AF_UNSPEC`):
/// its canonical name when asked for (`AI_CANONNAME`) and every address,
/// each once, in the resolver's order (at most `MAX_DB_ENTRIES`); `Err`
/// holds the resolver's `EAI_*` code.
pub fn host_lookup(name: &str, family: i32, canonical: bool) -> Result<(Option<String>, Vec<std::net::IpAddr>), i32> {
    let Ok(cname) = std::ffi::CString::new(name) else { return Err(libc::EAI_NONAME) };
    // SAFETY: an all-zero addrinfo is a valid set of hints.
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = family;
    hints.ai_socktype = libc::SOCK_STREAM; // one entry per address
    if canonical { hints.ai_flags = libc::AI_CANONNAME; }
    let mut list: *mut libc::addrinfo = std::ptr::null_mut();
    // SAFETY: `cname` and `hints` are live for the call; `list` receives a
    // list freed below.
    let rc = unsafe { libc::getaddrinfo(cname.as_ptr(), std::ptr::null(), &hints, &mut list) };
    if rc != 0 { return Err(rc); }
    let mut canon = None;
    let mut addrs: Vec<std::net::IpAddr> = Vec::new();
    let mut p = list;
    let mut seen = 0;
    while !p.is_null() && seen < super::resolver::MAX_DB_ENTRIES {
        // SAFETY: `p` is an entry of the list getaddrinfo returned, not yet freed.
        let ai = unsafe { &*p };
        if canon.is_none() && !ai.ai_canonname.is_null() {
            // SAFETY: a NUL-terminated string getaddrinfo allocated.
            canon = Some(unsafe { std::ffi::CStr::from_ptr(ai.ai_canonname) }.to_string_lossy().into_owned());
        }
        if !ai.ai_addr.is_null() {
            let len = (ai.ai_addrlen as usize).min(std::mem::size_of::<libc::sockaddr_storage>());
            // SAFETY: `ai_addr` points to `ai_addrlen` bytes of the entry.
            let bytes = unsafe { std::slice::from_raw_parts(ai.ai_addr as *const u8, len) };
            if let Some(a) = super::sockaddr::to_socket_addr(bytes) && !addrs.contains(&a.ip()) {
                addrs.push(a.ip());
            }
        }
        p = ai.ai_next;
        seen += 1;
    }
    // SAFETY: the list getaddrinfo returned, freed once.
    unsafe { libc::freeaddrinfo(list) };
    Ok((canon, addrs))
}

/// The IPv4 addresses among `addrs`.
pub fn ipv4_only(addrs: &[std::net::IpAddr]) -> Vec<[u8; 4]> {
    addrs.iter().filter_map(|a| match a { std::net::IpAddr::V4(v4) => Some(v4.octets()), _ => None }).collect()
}

pub use super::sockaddr::{GUEST_AF_INET as AF_INET, SOCKADDR_IN_LEN};

/// Whether a guest may open a socket of `domain` and `sock_type`, and the
/// host's domain: only Internet sockets (`AF_INET`, `AF_INET6` = 24, ADR-0181)
/// of type stream, datagram or raw, without Linux's flag bits. Unix-domain
/// sockets would reach the host's own (D-Bus, X11, Warpine's desktop and
/// pipe sockets) and create files outside the drives; netlink and the rest
/// are the host's business.
pub fn check_socket_kind(domain: u32, sock_type: u32) -> Result<i32, i32> {
    let host = super::sockaddr::host_family(domain).ok_or(SOCE_AFNOSUPPORT)?;
    match sock_type {
        1..=3 => Ok(host), // SOCK_STREAM, SOCK_DGRAM, SOCK_RAW
        _ => Err(SOCE_SOCKTNOSUPPORT),
    }
}

/// The time `tv` (`timeval_from_guest`: not negative) stands for.
fn timeval_duration(tv: &libc::timeval) -> std::time::Duration {
    std::time::Duration::from_secs(tv.tv_sec as u64) + std::time::Duration::from_micros(tv.tv_usec as u64)
}

/// The socket error of an option call the host failed with `errno`. A
/// pair's socket, a Unix one on the host, has no TCP options at all.
fn option_error(errno: i32) -> i32 {
    match errno_to_soce(errno) { SOCE_OPNOTSUPP => SOCE_NOPROTOOPT, e => e }
}

/// The waits host option `SO_SNDTIMEO` / `SO_RCVTIMEO` limits.
fn timeout_way(optname: i32) -> Way {
    if optname == libc::SO_SNDTIMEO { Way::Send } else { Way::Receive }
}

/// Convert a Linux `errno` value to the corresponding OS/2 SOCE* code.
///
/// Many low values (≤ 34) are identical between Linux and OS/2.  The BSD
/// extension codes (EWOULDBLOCK and above) diverge and must be remapped.
pub fn errno_to_soce(errno: i32) -> i32 {
    match errno {
        libc::EINTR          => SOCE_INTR,
        libc::EBADF          => SOCE_BADF,
        libc::EACCES         => SOCE_ACCES,
        libc::EFAULT         => SOCE_FAULT,
        libc::EINVAL         => SOCE_INVAL,
        libc::EMFILE         => SOCE_MFILE,
        libc::EAGAIN         => SOCE_WOULDBLOCK, // EWOULDBLOCK == EAGAIN on Linux
        libc::EINPROGRESS    => SOCE_INPROGRESS,
        libc::EALREADY       => SOCE_ALREADY,
        libc::ENOTSOCK       => SOCE_NOTSOCK,
        libc::EDESTADDRREQ   => SOCE_DESTADDRREQ,
        libc::EMSGSIZE       => SOCE_MSGSIZE,
        libc::EPROTOTYPE     => SOCE_PROTOTYPE,
        libc::ENOPROTOOPT    => SOCE_NOPROTOOPT,
        libc::EPROTONOSUPPORT => SOCE_PROTONOSUPPORT,
        libc::ESOCKTNOSUPPORT => SOCE_SOCKTNOSUPPORT,
        libc::EOPNOTSUPP     => SOCE_OPNOTSUPP,
        libc::EPFNOSUPPORT   => SOCE_PFNOSUPPORT,
        libc::EAFNOSUPPORT   => SOCE_AFNOSUPPORT,
        libc::EADDRINUSE     => SOCE_ADDRINUSE,
        libc::EADDRNOTAVAIL  => SOCE_ADDRNOTAVAIL,
        libc::ENETDOWN       => SOCE_NETDOWN,
        libc::ENETUNREACH    => SOCE_NETUNREACH,
        libc::ENETRESET      => SOCE_NETRESET,
        libc::ECONNABORTED   => SOCE_CONNABORTED,
        libc::ECONNRESET     => SOCE_CONNRESET,
        libc::ENOBUFS        => SOCE_NOBUFS,
        libc::EISCONN        => SOCE_ISCONN,
        libc::ENOTCONN       => SOCE_NOTCONN,
        libc::ESHUTDOWN      => SOCE_SHUTDOWN,
        libc::ETIMEDOUT      => SOCE_TIMEDOUT,
        libc::ECONNREFUSED   => SOCE_CONNREFUSED,
        libc::EHOSTDOWN      => SOCE_HOSTDOWN,
        libc::EHOSTUNREACH   => SOCE_HOSTUNREACH,
        // No way there (ICMP's "host unknown"), and a protocol or an option
        // the other machine does not take (ICMPv6's "parameter problem").
        libc::ENONET         => SOCE_HOSTUNREACH,
        libc::EPROTO         => SOCE_NOPROTOOPT,
        // `<nerrno.h>` has no number for these three: no such interface (to
        // join a multicast group, or of a link-local address), a request
        // the kind of socket does not have, the host's table of files full.
        libc::ENODEV         => SOCE_ADDRNOTAVAIL,
        libc::ENOTTY         => SOCE_INVAL,
        libc::ENFILE         => SOCE_MFILE,
        // Low values that are identical between Linux and OS/2.
        n if n > 0 && n < 35 => n,
        _ => SOCE_INVAL,
    }
}

/// Close a socket `remove` took out of the table: at once, reporting
/// `close`'s error, when no call uses it any more; else when the last one
/// is done.
pub(crate) fn close_socket(sock: Arc<Sock>) -> Result<(), i32> {
    let Ok(sock) = Arc::try_unwrap(sock) else { return Ok(()) };
    // SAFETY: closing a descriptor we own and give up here.
    if unsafe { libc::close(sock.into_fd().into_raw_fd()) } == 0 { Ok(()) } else { Err(last_errno()) }
}

/// The first `len` bytes of a host `sockaddr_storage` the kernel filled.
pub(crate) fn storage_bytes(storage: &libc::sockaddr_storage, len: libc::socklen_t) -> &[u8] {
    let len = (len as usize).min(std::mem::size_of::<libc::sockaddr_storage>());
    // SAFETY: `storage` is a live, initialised sockaddr_storage of at least
    // `len` bytes (bounded above).
    unsafe { std::slice::from_raw_parts(storage as *const _ as *const u8, len) }
}

/// Read the last Linux errno (after a failed syscall).
fn last_errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(SOCE_INVAL)
}

// ── API implementations ───────────────────────────────────────────────────────

impl super::Loader {
    // ── Internal socket helpers ───────────────────────────────────────────────

    /// Look up the Linux fd for OS/2 handle `s`.
    ///
    /// Returns `Some(fd)` on success. On failure, sets the error of
    /// [`Self::no_socket`] and returns `None`.
    ///
    /// # Deadlock avoidance
    /// The MutexGuard from `lock_or_recover()` used for the lookup is **dropped
    /// before this function returns**, so callers are free to call
    /// `lock_or_recover()` again with no risk of self-deadlock.
    pub(super) fn so_fd(&self, s: u32) -> Option<Arc<Sock>> {
        let fd_opt = self.shared.socket_mgr.lock_or_recover().lookup(s);
        // ^^^ MutexGuard dropped at the semicolon (Option<i32> is an owned value).
        if fd_opt.is_none() { set_sock_error(self.no_socket()); }
        fd_opt
    }

    /// The error for a number that is no socket: `SOCENOTSOCK` ("The s
    /// parameter is not a valid socket descriptor", the pages of every
    /// call); a WE program's, POSIX's `EBADF` (ADR-0251, decision 7).
    pub(crate) fn no_socket(&self) -> i32 {
        if self.is_we() { SOCE_BADF } else { SOCE_NOTSOCK }
    }


    // ── sock_init (ordinal 22) ────────────────────────────────────────────────
    //
    //   int sock_init(void)
    //
    //   No-op initialisation — Warpine does not need special socket setup.
    //   Returns 0 on success.

    pub fn so_sock_init(&self) -> u32 {
        debug!("sock_init()");
        SOCK_SUCCESS
    }

    // ── sock_errno (ordinal 18) ───────────────────────────────────────────────
    //
    //   int sock_errno(void)
    //
    //   Return the error code from the last failed socket call.

    /// The last socket error as programs see it: `SOCBASEERR` plus the BSD
    /// number (`SOCEWOULDBLOCK` is 10035, <nerrno.h>), 0 for none.
    pub fn so_sock_errno(&self) -> u32 {
        let code = sock_error();
        debug!("sock_errno() → {}", code);
        if code == 0 { 0 } else { SOCBASEERR + code as u32 }
    }

    // ── psock_errno (ordinal 21) ──────────────────────────────────────────────
    //
    //   void psock_errno(const char *msg)
    //
    //   "writes a short error message to the standard error device
    //   describing the last error" (TCP/IP Programming Reference).

    /// psock_errno: `msg: ` (when `msg` is not NULL or empty) and the last
    /// socket error's text (`sock_strerror`'s) on standard error, as
    /// `perror` does (its form Warpine's, unverified; it only logged).
    pub fn so_psock_errno(&self, msg_ptr: u32) -> u32 {
        let msg = if msg_ptr == 0 { String::new() } else { self.read_guest_string(msg_ptr) };
        let code = sock_error();
        debug!("psock_errno(\"{}\") errno={}", msg, code);
        self.write_error_line(&msg, &super::tcpip32::socket_error_text(code as u32));
        SOCK_SUCCESS
    }

    /// `prefix: text` (or `text` alone) and a line end on the process's
    /// standard error, encoded in its codepage: `psock_errno`'s and
    /// `herror`'s output. A write that fails is dropped, as theirs.
    pub(crate) fn write_error_line(&self, prefix: &str, text: &str) {
        let line = if prefix.is_empty() { format!("{text}\r\n") } else { format!("{prefix}: {text}\r\n") };
        let cp = self.shared.active_codepage.load(Ordering::Relaxed);
        let _ = self.write_handle(super::constants::STDERR_HANDLE, &super::codepage::cp_encode(&line, cp));
    }

    // ── socket (ordinal 19) ───────────────────────────────────────────────────
    //
    //   int socket(int domain, int type, int protocol)
    //
    //   args[0] = domain    (AF_INET=2, AF_UNIX=1, …)
    //   args[1] = type      (SOCK_STREAM=1, SOCK_DGRAM=2, SOCK_RAW=3)
    //   args[2] = protocol  (0 = auto, IPPROTO_TCP=6, IPPROTO_UDP=17, …)
    //
    //   Returns the OS/2 socket number (≥ 1, ADR-0183) on success, SOCK_ERROR on failure.

    pub fn so_socket(&self, domain: u32, sock_type: u32, protocol: u32) -> u32 {
        debug!("socket(domain={}, type={}, protocol={})", domain, sock_type, protocol);
        // Internet sockets only: a guest must not reach the host's Unix
        // sockets (D-Bus, X11, Warpine's own desktop and pipe sockets) or
        // netlink, nor pass Linux socket flags.
        let host_domain = match check_socket_kind(domain, sock_type) {
            Ok(d) => d,
            // `socket`'s page has it as the protocol family.
            Err(SOCE_AFNOSUPPORT) if !self.is_we() => return self.so_fail(SOCE_PFNOSUPPORT),
            Err(e) => return self.so_fail(e),
        };
        // SAFETY: domain/type/protocol are valid i32 values passed from guest args.
        // Close-on-exec: a child process (DosExecPgm) must not keep the
        // socket open.
        let fd = unsafe { libc::socket(host_domain, sock_type as i32 | libc::SOCK_CLOEXEC, protocol as i32) };
        // A raw ICMP socket the kernel refuses (no CAP_NET_RAW): a ping
        // socket stands for it (tcpip_icmp.rs, ADR-0152).
        let refused = fd < 0 && matches!(last_errno(), libc::EPERM | libc::EACCES);
        let v6 = host_domain == libc::AF_INET6;
        let ping_kind = (host_domain == libc::AF_INET && protocol == super::tcpip_icmp::IPPROTO_ICMP)
            || (v6 && protocol == super::tcpip_icmp::IPPROTO_ICMPV6);
        if refused && sock_type == libc::SOCK_RAW as u32 && ping_kind
            && let Ok(fd) = if v6 { super::tcpip_icmp::open_ping_socket6() } else { super::tcpip_icmp::open_ping_socket() } {
            let mut mgr = self.shared.socket_mgr.lock_or_recover();
            let Some(h) = mgr.alloc(fd) else {
                set_sock_error(SOCE_MFILE);
                return SOCK_ERROR;
            };
            mgr.ping.insert(h, super::tcpip_icmp::PingSocket { ident: None, v6 });
            debug!("  → handle 0x{:X} (fd {}, a ping socket for raw ICMP)", h, fd);
            return h;
        }
        if fd < 0 {
            let e = match errno_to_soce(last_errno()) {
                // A host without IPv6.
                SOCE_AFNOSUPPORT if !self.is_we() => SOCE_PFNOSUPPORT,
                e => e,
            };
            set_sock_error(e);
            debug!("  → error {}", e);
            return SOCK_ERROR;
        }
        let mut mgr = self.shared.socket_mgr.lock_or_recover();
        let Some(h) = mgr.alloc(fd) else {
            set_sock_error(SOCE_MFILE);
            debug!("  → no free socket number");
            return SOCK_ERROR;
        };
        debug!("  → socket {} (fd {})", h, fd);
        h
    }

    // ── soclose / closesocket (ordinal 20) ────────────────────────────────────
    //
    //   int soclose(int s)
    //
    //   args[0] = s — OS/2 socket handle

    pub fn so_close(&self, s: u32) -> u32 {
        debug!("soclose(s=0x{:X})", s);
        let fd_opt = self.shared.socket_mgr.lock_or_recover().remove(s);
        let fd = match fd_opt {
            Some(fd) => fd,
            None => return self.so_fail(self.no_socket()),
        };
        // Another call that still has the socket closes it when it is done.
        if let Some(limit) = fd.take_linger() && Arc::strong_count(&fd) == 1 {
            fd.wait_sent(limit, &|| self.interrupted() || self.shutting_down());
        }
        if let Err(e) = close_socket(fd) {
            set_sock_error(errno_to_soce(e));
            return SOCK_ERROR;
        }
        SOCK_SUCCESS
    }

    // ── so_cancel (ordinal 18) ────────────────────────────────────────────────
    //
    // so_cancel(int s): a thread blocked in a call on `s` returns -1 with
    // SOCEINTR (one thread, when several wait); with none, the next call on
    // it that waits, or a select / os2_select holding it, does (TCP/IP
    // Programming Reference). 0, or -1 with SOCENOTSOCK.
    //
    //   Warpine's own (unverified, ADR-0173 addendum): a call that does not
    //   wait (data already there, getsockopt …) does not take the mark.
    pub fn so_cancel(&self, s: u32) -> u32 {
        debug!("so_cancel(s=0x{:X})", s);
        let mut mgr = self.shared.socket_mgr.lock_or_recover();
        if mgr.cancel(s) {
            SOCK_SUCCESS
        } else {
            set_sock_error(SOCE_NOTSOCK);
            SOCK_ERROR
        }
    }

    // ── addsockettolist / removesocketfromlist (ordinals 27, 28) ─────────────
    //
    // The process's list of owned sockets, which its end closes (TCP/IP
    // Programming Reference): 1 when done, 0 for a socket that is not this
    // process's (and, for a removal, one already off the list).
    //
    //   Warpine's own (unverified, ADR-0173 addendum): a socket belongs to
    //   one process (its host descriptor), so the list only records the
    //   calls; the process's end closes every socket either way.
    pub fn so_set_listed(&self, s: u32, remove: bool) -> u32 {
        debug!("{}(s=0x{:X})", if remove { "removesocketfromlist" } else { "addsockettolist" }, s);
        self.shared.socket_mgr.lock_or_recover().set_listed(s, remove) as u32
    }

    /// [`Self::read_sockaddr`] for `tcpip_util.rs` (`sendmsg`).
    pub(crate) fn sockaddr_for(&self, ptr: u32, len: u32) -> Result<Vec<u8>, i32> {
        self.read_sockaddr(ptr, len)
    }

    /// Read a guest sockaddr of `len` bytes at `ptr` for `bind`, `connect`
    /// or `sendto` as the host's (`sockaddr.rs`: `AF_INET` or `AF_INET6`,
    /// in either layout); the process's first one sets the layout its
    /// addresses are written back in (ADR-0181).
    fn read_sockaddr(&self, ptr: u32, len: u32) -> Result<Vec<u8>, i32> {
        let want = super::sockaddr::read_len(len);
        let bytes = self.read_guest_bytes(ptr, want);
        if bytes.len() < want { return Err(SOCE_FAULT); }
        let (host, layout) = super::sockaddr::from_guest(&bytes, len)?;
        self.shared.socket_mgr.lock_or_recover().layout.get_or_insert(layout);
        Ok(host)
    }

    /// The layout this process's socket addresses are written in: its first
    /// sockaddr's, else BSD 4.3 (Warpine's SDK).
    pub(crate) fn sockaddr_layout(&self) -> super::sockaddr::Layout {
        self.shared.socket_mgr.lock_or_recover().layout.unwrap_or_default()
    }

    /// A host sockaddr as the guest's, in the process's layout.
    pub(crate) fn guest_sockaddr(&self, host: &[u8]) -> Vec<u8> {
        super::sockaddr::to_guest(host, self.sockaddr_layout())
    }

    /// Write host sockaddr `host` to the guest's `name_ptr` as the guest's,
    /// cut to the length at `namelen_ptr`, which then holds the whole
    /// length (`accept`, `recvfrom`, `getsockname`, `getpeername`).
    /// Both checked by [`Self::sockaddr_out_ok`] before the call acted.
    fn write_sockaddr(&self, host: &[u8], name_ptr: u32, namelen_ptr: u32) {
        self.write_guest_sockaddr(&self.guest_sockaddr(host), name_ptr, namelen_ptr);
    }

    /// [`Self::write_sockaddr`] of a sockaddr that is the guest's already.
    fn write_guest_sockaddr(&self, guest: &[u8], name_ptr: u32, namelen_ptr: u32) {
        let room = self.guest_read::<u32>(namelen_ptr).unwrap_or(0) as usize;
        let part = &guest[..guest.len().min(room)];
        if !part.is_empty() { self.write_out_bytes(name_ptr, part); }
        self.write_out::<u32>(namelen_ptr, guest.len() as u32);
    }

    /// Whether a sockaddr and its length can be written back to `name_ptr`
    /// / `namelen_ptr` (as much of the room `*namelen_ptr` gives as a
    /// sockaddr takes): checked before the call acts (ADR-0193 rule 6), so
    /// that an accepted connection or a received datagram is not lost.
    fn sockaddr_out_ok(&self, name_ptr: u32, namelen_ptr: u32) -> bool {
        if !self.guest_output_ok(namelen_ptr, 4) { return false; }
        let room = (self.guest_read::<u32>(namelen_ptr).unwrap_or(0) as usize).min(MAX_GUEST_SOCKADDR);
        room == 0 || self.guest_output_ok(name_ptr, room)
    }

    // ── bind (ordinal 2) ─────────────────────────────────────────────────────
    //
    //   int bind(int s, struct sockaddr *name, int namelen)
    //
    //   args[0] = s        — OS/2 socket handle
    //   args[1] = name     — ptr to sockaddr in guest memory
    //   args[2] = namelen  — sizeof(*name)

    pub fn so_bind(&self, s: u32, name_ptr: u32, namelen: u32) -> u32 {
        debug!("bind(s=0x{:X}, name=0x{:X}, namelen={})", s, name_ptr, namelen);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        let fd = sock.as_raw_fd();
        let addr_bytes = match self.read_sockaddr(name_ptr, namelen) {
            Ok(a) => a,
            Err(e) => {
                set_sock_error(e);
                return SOCK_ERROR;
            }
        };
        // A package granted only a client's network (and what it started)
        // binds no port of its choosing: it would take what others send
        // there, as a server (code review 2026-12-06).
        if super::inherit::client_network_only() && super::sockaddr::port(&addr_bytes) != 0 {
            set_sock_error(SOCE_ACCES);
            return SOCK_ERROR;
        }
        // SAFETY: addr_bytes is a host buffer, its own length passed.
        let rc = unsafe {
            libc::bind(fd,
                addr_bytes.as_ptr() as *const libc::sockaddr,
                addr_bytes.len() as libc::socklen_t)
        };
        self.translate_rc(rc, SOCK_SUCCESS)
    }

    // ── connect (ordinal 3) ───────────────────────────────────────────────────
    //
    //   int connect(int s, struct sockaddr *name, int namelen)

    /// Warpine's own (unverified): see `sock_io.rs`. A signal stops a wait
    /// with SOCEINTR, as BSD's EINTR: the connection goes on.
    pub fn so_connect(&self, s: u32, name_ptr: u32, namelen: u32) -> u32 {
        debug!("connect(s=0x{:X}, name=0x{:X}, namelen={})", s, name_ptr, namelen);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        let addr = match self.read_sockaddr(name_ptr, namelen) {
            Ok(a) => a,
            Err(e) => return self.so_fail(e),
        };
        let connected = sock.connect(&addr, Waiting { ends: &|| self.so_ends(&sock), background: false });
        self.so_done(connected.map(|()| SOCK_SUCCESS))
    }

    // ── listen (ordinal 10) ───────────────────────────────────────────────────
    //
    //   int listen(int s, int backlog)

    pub fn so_listen(&self, s: u32, backlog: u32) -> u32 {
        debug!("listen(s=0x{:X}, backlog={})", s, backlog);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        let fd = sock.as_raw_fd();
        // SAFETY: takes no pointer; `sock` keeps the descriptor open.
        let rc = unsafe { libc::listen(fd, backlog as i32) };
        self.translate_rc(rc, SOCK_SUCCESS)
    }

    // ── accept (ordinal 1) ────────────────────────────────────────────────────
    //
    //   int accept(int s, struct sockaddr *addr, int *addrlen)
    //
    //   args[0] = s        — listening socket handle
    //   args[1] = addr     — ptr to sockaddr buffer in guest, or 0
    //   args[2] = addrlen  — ptr to u32 length in guest, or 0
    //
    //   Returns new OS/2 socket handle on success, SOCK_ERROR on failure.

    /// What ends a wait on `sock` now, as a socket error: `so_cancel`
    /// (`SOCEINTR`), a close by another thread (`no_socket`), a signal, a
    /// kill or the process's end (`SOCEINTR`, ADR-0035).
    fn so_ends(&self, sock: &Sock) -> Option<i32> {
        let told = self.shared.socket_mgr.lock_or_recover().wait_ends(sock.as_raw_fd(), self.no_socket());
        told.or_else(|| (self.interrupted() || self.shutting_down()).then_some(SOCE_INTR))
    }

    /// A socket call's result: its value, or -1 with its error recorded.
    fn so_done(&self, result: Result<u32, i32>) -> u32 {
        match result {
            Ok(value) => {
                value
            }
            Err(e) => self.so_fail(e),
        }
    }

    /// Record socket error `e` and fail.
    fn so_fail(&self, e: i32) -> u32 {
        set_sock_error(e);
        SOCK_ERROR
    }

    /// The Linux fd of socket `s` for `tcpip_util.rs` (`SOCEBADF` when none).
    pub(crate) fn socket_fd(&self, s: u32) -> Option<Arc<Sock>> { self.so_fd(s) }

    /// Record socket error `e` and return -1 (`tcpip_util.rs`).
    pub(crate) fn socket_failure(&self, e: i32) -> u32 { self.so_fail(e) }

    /// A Linux call's 0 / -1 as a socket call's result (`tcpip_util.rs`).
    pub(crate) fn socket_result(&self, rc: i32) -> u32 { self.translate_rc(rc, SOCK_SUCCESS) }

    /// `send` of host bytes on socket `s`, as `send` does it (`writev`).
    pub(crate) fn socket_send_bytes(&self, s: u32, data: &[u8]) -> u32 {
        self.socket_send_to(s, data, 0, None)
    }

    /// `recv` of up to `len` bytes on socket `s` into a host buffer, as
    /// `recv` does it (`readv`; a ping socket's datagram with its IP
    /// header); `Err` holds the call's result.
    pub(crate) fn socket_recv_bytes(&self, s: u32, len: usize) -> Result<Vec<u8>, u32> {
        self.socket_recv_from(s, len, 0).map(|(data, _)| data)
    }

    /// `sendmsg`'s send (`tcpip_util.rs`): host bytes `data` on socket `s`
    /// with `flags`, to `addr` (a host sockaddr, `read_sockaddr`) or the
    /// connected peer; the bytes sent, or -1.
    pub(crate) fn socket_send_to(&self, s: u32, data: &[u8], flags: u32, addr: Option<&[u8]>) -> u32 {
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        self.note_ping_ident(s, data);
        let sent = sock.send(data, flags, addr, Waiting { ends: &|| self.so_ends(&sock), background: false });
        self.so_done(sent.map(|n| n as u32))
    }

    /// `recv` / `recvmsg` of up to `len` bytes on socket `s` with `flags`
    /// into a host buffer: the bytes and the sender's address as the guest's
    /// `sockaddr` (empty when the host gives none); a ping socket's datagram
    /// with its IP header. `Err` holds the call's result.
    pub(crate) fn socket_recv_from(&self, s: u32, len: usize, flags: u32) -> Result<(Vec<u8>, Vec<u8>), u32> {
        let Some(sock) = self.so_fd(s) else { return Err(SOCK_ERROR); };
        // All of it is waited for, or what one buffer takes will do.
        let most = if flags & OS2_MSG_WAITALL != 0 { len } else { len.min(MAX_SOCKET_BUF) };
        let received = self.so_receive(s, &sock, most, flags).map_err(|e| self.so_fail(e))?;
        Ok(received)
    }

    /// One receive on socket `s`: the bytes, and the sender's address as
    /// the guest's.
    fn so_receive(&self, s: u32, sock: &Sock, len: usize, flags: u32) -> Result<(Vec<u8>, Vec<u8>), i32> {
        let ends = || self.so_ends(sock);
        let waiting = Waiting { ends: &ends, background: false };
        // Bound first: the guard must not live through the call.
        let ping = self.shared.socket_mgr.lock_or_recover().ping.get(&s).map(|p| (p.v6, p.ident));
        if let Some((v6, ident)) = ping {
            return self.ping_datagram(sock, v6, ident, len, flags, waiting);
        }
        let (data, from) = sock.receive(len, flags, waiting)?;
        Ok((data, if from.is_empty() { from } else { self.guest_sockaddr(&from) }))
    }

    pub fn so_accept(&self, s: u32, addr_ptr: u32, addrlen_ptr: u32) -> u32 {
        debug!("accept(s=0x{:X}, addr=0x{:X}, addrlen_ptr=0x{:X})", s, addr_ptr, addrlen_ptr);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        if addr_ptr != 0 && addrlen_ptr != 0 && !self.sockaddr_out_ok(addr_ptr, addrlen_ptr) {
            return self.so_fail(SOCE_FAULT);
        }
        let ends = || self.so_ends(&sock);
        let accepted = sock.retry(Way::Receive, 0, Waiting { ends: &ends, background: false },
                                  || self.shared.socket_mgr.lock_or_recover().accept(&sock));
        let (new, peer) = match accepted {
            Ok(a) => a,
            Err(e) => return self.so_fail(e),
        };
        if addr_ptr != 0 && addrlen_ptr != 0 {
            self.write_sockaddr(&peer, addr_ptr, addrlen_ptr);
        }
        debug!("  → new socket {new}");
        self.so_done(Ok(new))
    }

    // ── send (ordinal 14) ─────────────────────────────────────────────────────
    //
    //   int send(int s, const void *msg, int len, int flags)

    pub fn so_send(&self, s: u32, buf_ptr: u32, len: u32, flags: u32) -> u32 {
        debug!("send(s=0x{:X}, len={}, flags={})", s, len, flags);
        self.so_sendto(s, buf_ptr, len, flags, 0, 0)
    }

    // ── sendto (ordinal 15) ───────────────────────────────────────────────────
    //
    //   int sendto(int s, const void *msg, int len, int flags,
    //              const struct sockaddr *to, int tolen)

    pub fn so_sendto(&self, s: u32, buf_ptr: u32, len: u32, flags: u32,
                     to_ptr: u32, tolen: u32) -> u32 {
        debug!("sendto(s=0x{:X}, len={}, flags={}, tolen={})", s, len, flags, tolen);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        let to = if to_ptr != 0 && tolen > 0 {
            // "This call was preceded by a connect() call ... but the dst
            // parameter is not NULL." POSIX lets a WE program's through.
            if !self.is_we() && sock.has_peer() { return self.so_fail(SOCE_ISCONN); }
            match self.read_sockaddr(to_ptr, tolen) {
                Ok(a) => Some(a),
                Err(e) => return self.so_fail(e),
            }
        } else { None };
        let sent = self.so_send_guest(s, &sock, buf_ptr, len, flags, to.as_deref());
        self.so_done(sent)
    }

    /// Send the `len` bytes at the guest's `buf_ptr`: at most
    /// `MAX_SOCKET_BUF` in one host buffer, so a stream's call that waits
    /// goes through a longer one in pieces.
    fn so_send_guest(&self, s: u32, sock: &Sock, buf_ptr: u32, len: u32, flags: u32, to: Option<&[u8]>) -> Result<u32, i32> {
        let ends = || self.so_ends(sock);
        let waiting = Waiting { ends: &ends, background: false };
        let in_pieces = sock.is_stream() && sock.waits(flags, waiting);
        let mut done = 0u32;
        loop {
            let want = ((len - done) as usize).min(MAX_SOCKET_BUF);
            // A buffer the guest cannot read is SOCEFAULT, not a short send.
            let sent = buf_ptr.checked_add(done).map(|at| self.read_guest_bytes(at, want))
                .filter(|data| data.len() == want).ok_or(SOCE_FAULT)
                .and_then(|data| {
                    self.note_ping_ident(s, &data);
                    sock.send(&data, flags, to, waiting)
                });
            match sent {
                Ok(n) => {
                    done += n as u32;
                    if n < want || done >= len || !in_pieces { return Ok(done); }
                }
                Err(_) if done > 0 => return Ok(done),
                Err(e) => return Err(e),
            }
        }
    }

    // ── recv (ordinal 11) ─────────────────────────────────────────────────────
    //
    //   int recv(int s, void *buf, int len, int flags)

    pub fn so_recv(&self, s: u32, buf_ptr: u32, len: u32, flags: u32) -> u32 {
        self.so_recvfrom(s, buf_ptr, len, flags, 0, 0)
    }

    // ── recvfrom (ordinal 12) ─────────────────────────────────────────────────
    //
    //   int recvfrom(int s, void *buf, int len, int flags,
    //                struct sockaddr *from, int *fromlen)

    pub fn so_recvfrom(&self, s: u32, buf_ptr: u32, len: u32, flags: u32,
                       from_ptr: u32, fromlen_ptr: u32) -> u32 {
        debug!("recvfrom(s=0x{:X}, len={}, flags={})", s, len, flags);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        let with_sender = from_ptr != 0 && fromlen_ptr != 0;
        if with_sender && !self.sockaddr_out_ok(from_ptr, fromlen_ptr) {
            return self.so_fail(SOCE_FAULT);
        }
        let (received, from) = match self.so_recv_guest(s, &sock, buf_ptr, len, flags) {
            Ok(r) => r,
            Err(e) => return self.so_fail(e),
        };
        if with_sender { self.write_guest_sockaddr(&from, from_ptr, fromlen_ptr); }
        self.so_done(Ok(received))
    }

    /// Receive up to `len` bytes into the guest's `buf_ptr`: at most
    /// `MAX_SOCKET_BUF` in one host buffer, so `MSG_WAITALL` fills a longer
    /// one in pieces. The bytes received, and the sender as the guest's
    /// sockaddr.
    ///
    /// The kernel never writes guest memory itself: a receive may wait for
    /// as long as the peer likes, and the guest buffer, checked first, may
    /// by then be a shared block another process holds (security audit
    /// 2026-11-25, H2).
    fn so_recv_guest(&self, s: u32, sock: &Sock, buf_ptr: u32, len: u32, flags: u32) -> Result<(u32, Vec<u8>), i32> {
        let whole = flags & OS2_MSG_WAITALL != 0 && flags & OS2_MSG_PEEK == 0 && sock.is_stream();
        let mut done = 0u32;
        loop {
            let want = ((len - done) as usize).min(MAX_SOCKET_BUF);
            let received = buf_ptr.checked_add(done).filter(|&at| want == 0 || self.guest_output_ok(at, want)).ok_or(SOCE_FAULT)
                .and_then(|at| {
                    let (data, from) = self.so_receive(s, sock, want, flags)?;
                    if !data.is_empty() && self.guest_write_bytes(at, &data).is_none() { return Err(SOCE_FAULT); }
                    Ok((data.len(), from))
                });
            match received {
                Ok((n, from)) => {
                    done += n as u32;
                    if n < want || done >= len || !whole { return Ok((done, from)); }
                }
                Err(_) if done > 0 => return Ok((done, Vec::new())),
                Err(e) => return Err(e),
            }
        }
    }

    /// A raw ICMP socket kept as a ping socket: note the identifier of an
    /// echo request the program sends, to give it back in the replies.
    fn note_ping_ident(&self, s: u32, data: &[u8]) {
        let mut mgr = self.shared.socket_mgr.lock_or_recover();
        if let (Some(p), Some(id)) = (mgr.ping.get_mut(&s), super::tcpip_icmp::echo_ident(data)) {
            p.ident = Some(id);
        }
    }

    /// A ping socket's next datagram as a raw socket gives it (its IPv4
    /// header first; an ICMPv6 message alone), at most `len` bytes, and the
    /// sender as the guest's sockaddr.
    fn ping_datagram(&self, sock: &Sock, v6: bool, ident: Option<[u8; 2]>, len: usize, flags: u32, waiting: Waiting) -> Result<(Vec<u8>, Vec<u8>), i32> {
        use super::tcpip_icmp as icmp;
        let fd = sock.as_raw_fd();
        let host = (flags & OS2_MSG_PEEK) as i32;
        if v6 {
            let (msg, from) = sock.retry(Way::Receive, flags, waiting, || icmp::receive6(fd, MAX_SOCKET_BUF, host))?;
            let mut message = icmp::icmp6_message(&msg, ident);
            message.truncate(len);
            return Ok((message, self.guest_sockaddr(&from)));
        }
        let (msg, from, ttl) = sock.retry(Way::Receive, flags, waiting, || icmp::receive(fd, MAX_SOCKET_BUF, host))?;
        let mut datagram = icmp::raw_datagram(&msg, from, icmp::local_address(fd), ttl, ident);
        datagram.truncate(len);
        Ok((datagram, super::sockaddr::guest_sockaddr_in(from, self.sockaddr_layout())))
    }

    // ── shutdown (ordinal 17) ─────────────────────────────────────────────────
    //
    //   int shutdown(int s, int how)
    //
    //   how: 0=recv, 1=send, 2=both (same values on OS/2 and Linux).

    pub fn so_shutdown(&self, s: u32, how: u32) -> u32 {
        debug!("shutdown(s=0x{:X}, how={})", s, how);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        let fd = sock.as_raw_fd();
        // SAFETY: takes no pointer; `sock` keeps the descriptor open.
        let rc = unsafe { libc::shutdown(fd, how as i32) };
        self.translate_rc(rc, SOCK_SUCCESS)
    }

    // ── getsockname (ordinal 7) ───────────────────────────────────────────────
    //
    //   int getsockname(int s, struct sockaddr *name, int *namelen)

    pub fn so_getsockname(&self, s: u32, name_ptr: u32, namelen_ptr: u32) -> u32 {
        debug!("getsockname(s=0x{:X})", s);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        if !self.sockaddr_out_ok(name_ptr, namelen_ptr) { return self.so_fail(SOCE_FAULT); }
        let fd = sock.as_raw_fd();
        // SAFETY: an all-zero sockaddr_storage is valid.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: `storage` is as long as `len` says, and both live for the call.
        let rc = unsafe {
            libc::getsockname(fd, &mut storage as *mut _ as *mut libc::sockaddr, &mut len)
        };
        if rc != 0 {
            let e = errno_to_soce(last_errno());
            set_sock_error(e);
            return SOCK_ERROR;
        }
        self.write_sockaddr(storage_bytes(&storage, len), name_ptr, namelen_ptr);
        SOCK_SUCCESS
    }

    // ── getpeername (ordinal 6) ───────────────────────────────────────────────
    //
    //   int getpeername(int s, struct sockaddr *name, int *namelen)

    pub fn so_getpeername(&self, s: u32, name_ptr: u32, namelen_ptr: u32) -> u32 {
        debug!("getpeername(s=0x{:X})", s);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        if !self.sockaddr_out_ok(name_ptr, namelen_ptr) { return self.so_fail(SOCE_FAULT); }
        let fd = sock.as_raw_fd();
        // SAFETY: an all-zero sockaddr_storage is valid.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: `storage` is as long as `len` says, and both live for the call.
        let rc = unsafe {
            libc::getpeername(fd, &mut storage as *mut _ as *mut libc::sockaddr, &mut len)
        };
        if rc != 0 {
            let e = errno_to_soce(last_errno());
            set_sock_error(e);
            return SOCK_ERROR;
        }
        self.write_sockaddr(storage_bytes(&storage, len), name_ptr, namelen_ptr);
        SOCK_SUCCESS
    }

    // ── setsockopt (ordinal 16) ───────────────────────────────────────────────
    //
    //   int setsockopt(int s, int level, int optname, const void *optval, int optlen)

    pub fn so_setsockopt(&self, s: u32, level: u32, optname: u32,
                         optval_ptr: u32, optlen: u32) -> u32 {
        self.set_socket_option(s, level, optname, optval_ptr, optlen, TimevalWidth::Bits32)
    }

    /// `setsockopt` with the caller's `timeval` width (TCPIP64 passes 16).
    pub(crate) fn set_socket_option(&self, s: u32, level: u32, optname: u32,
                                    optval_ptr: u32, optlen: u32, width: TimevalWidth) -> u32 {
        debug!("setsockopt(s=0x{:X}, level={}, optname={}, optlen={})", s, level, optname, optlen);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        let fd = sock.as_raw_fd();
        let Some((level, optname, kind)) = linux_sockopt_value(level, optname) else {
            set_sock_error(SOCE_NOPROTOOPT);
            return SOCK_ERROR;
        };
        if optlen > MAX_SOCKOPT_LEN {
            set_sock_error(SOCE_INVAL);
            return SOCK_ERROR;
        }
        let optval = self.read_guest_bytes(optval_ptr, optlen as usize);
        if optval.len() < optlen as usize { return self.so_fail(SOCE_FAULT); }
        if kind == SockoptValue::Timeval {
            let Some(tv) = timeval_from_guest(&optval, width) else { return self.so_fail(SOCE_INVAL) };
            // The program's time limit is kept here (`sock_io.rs`): the
            // host's socket never waits.
            sock.set_limit(timeout_way(optname), timeval_duration(&tv));
            return self.so_done(Ok(SOCK_SUCCESS));
        }
        // SAFETY: `optval` is a host buffer of exactly `optval.len()` bytes,
        // and that length (≤ MAX_SOCKOPT_LEN) is what is passed.
        let rc = unsafe {
            libc::setsockopt(fd, level, optname,
                optval.as_ptr() as *const libc::c_void,
                optval.len() as libc::socklen_t)
        };
        if rc != 0 { return self.so_fail(option_error(last_errno())); }
        if (level, optname) == (libc::SOL_SOCKET, libc::SO_RCVLOWAT) { sock.note_receive_low(); }
        SOCK_SUCCESS
    }

    // ── getsockopt (ordinal 8) ────────────────────────────────────────────────
    //
    //   int getsockopt(int s, int level, int optname, void *optval, int *optlen)

    pub fn so_getsockopt(&self, s: u32, level: u32, optname: u32,
                         optval_ptr: u32, optlen_ptr: u32) -> u32 {
        self.get_socket_option(s, level, optname, optval_ptr, optlen_ptr, TimevalWidth::Bits32)
    }

    /// `getsockopt` with the caller's `timeval` width (TCPIP64 passes 16).
    pub(crate) fn get_socket_option(&self, s: u32, level: u32, optname: u32,
                                    optval_ptr: u32, optlen_ptr: u32, width: TimevalWidth) -> u32 {
        debug!("getsockopt(s=0x{:X}, level={}, optname={})", s, level, optname);
        let Some(sock) = self.so_fd(s) else { return SOCK_ERROR; };
        let fd = sock.as_raw_fd();
        let Some((level, optname, kind)) = linux_sockopt_value(level, optname) else {
            set_sock_error(SOCE_NOPROTOOPT);
            return SOCK_ERROR;
        };
        if kind == SockoptValue::Timeval {
            let modes = sock.modes();
            let limit = if timeout_way(optname) == Way::Send { modes.send_limit } else { modes.receive_limit };
            let tv = libc::timeval {
                tv_sec: limit.as_secs() as libc::time_t,
                tv_usec: libc::suseconds_t::from(limit.subsec_micros()),
            };
            let value = timeval_to_guest(&tv, width);
            let Some(room) = self.option_room(value.len(), optval_ptr, optlen_ptr) else { return self.so_fail(SOCE_FAULT) };
            return self.write_option(&value[..room], optval_ptr, optlen_ptr);
        }
        if (level, optname) == (libc::SOL_SOCKET, libc::SO_ERROR) {
            // Reading it clears it: the outputs first.
            let Some(room) = self.option_room(4, optval_ptr, optlen_ptr) else { return self.so_fail(SOCE_FAULT) };
            // The program's number, as `sock_errno` gives it, not the host's.
            let error = match sock.take_error() {
                0 => 0,
                e if self.is_we() => errno_to_soce(e) as u32,
                e => SOCBASEERR + errno_to_soce(e) as u32,
            };
            return self.write_option(&error.to_le_bytes()[..room], optval_ptr, optlen_ptr);
        }
        let buf_len = self.guest_read::<u32>(optlen_ptr).unwrap_or(0);
        // The length is written back: checked as an output first.
        if !self.guest_output_ok(optlen_ptr, 4) { return self.so_fail(SOCE_FAULT); }
        let Some(mut buf) = self.guest_slice_mut(optval_ptr, buf_len as usize) else {
            set_sock_error(SOCE_FAULT);
            return SOCK_ERROR;
        };
        let mut actual_len = buf_len as libc::socklen_t;
        // SAFETY: `buf` is the guest's memory, checked and pinned for
        // `actual_len` bytes.
        let rc = unsafe {
            libc::getsockopt(fd, level, optname,
                buf.as_mut_ptr() as *mut libc::c_void,
                &mut actual_len)
        };
        // Unpinned before any other guest access (`GuestSlice`).
        let error = last_errno();
        drop(buf);
        if rc != 0 { return self.so_fail(option_error(error)); }
        self.write_out::<u32>(optlen_ptr, actual_len as u32);
        SOCK_SUCCESS
    }

    /// The bytes of an option of `size` bytes that fit at `optval_ptr`, or
    /// `None` when it or the length at `optlen_ptr` cannot be written.
    fn option_room(&self, size: usize, optval_ptr: u32, optlen_ptr: u32) -> Option<usize> {
        let room = (self.guest_read::<u32>(optlen_ptr)? as usize).min(size);
        (self.guest_output_ok(optlen_ptr, 4) && (room == 0 || self.guest_output_ok(optval_ptr, room))).then_some(room)
    }

    /// Give an option's `value`, and its length.
    fn write_option(&self, value: &[u8], optval_ptr: u32, optlen_ptr: u32) -> u32 {
        if !value.is_empty() { self.write_out_bytes(optval_ptr, value); }
        self.write_out::<u32>(optlen_ptr, value.len() as u32);
        SOCK_SUCCESS
    }

    // ── select (Warpine's own ordinal 100) ────────────────────────────────────
    //
    // select(int nfds, struct fd_set *readfds, struct fd_set *writefds,
    //        struct fd_set *exceptfds, struct timeval *timeout)
    //
    //   The OS/2 TCP/IP `fd_set` is a count and an array of socket numbers
    //   (Open Watcom `h/os2/types.h`: `u_short fd_count; int
    //   fd_array[FD_SETSIZE]` packed to 4, FD_SETSIZE 64), not a BSD bit
    //   mask — see `read_fd_list`. `nfds` is not needed and ignored. The
    //   sockets are watched with poll(2), in slices so that a signal can
    //   interrupt the wait (`SOCEINTR`, ADR-0035); on return each given set
    //   holds the ready sockets in their original order, and the result is
    //   their total count (0 = timed out).
    //
    //   TCP/IP 4.0's SO32DLL has no such entry (its ordinal 32 is
    //   `bsdselect`, a BSD bit mask): this `select` sits at Warpine's own
    //   ordinal for programs built with Warpine's SDK (ADR-0173).
    pub fn so_select(&self, nfds: u32, rfds_ptr: u32, wfds_ptr: u32,
                     efds_ptr: u32, timeout_ptr: u32) -> u32 {
        debug!("select(nfds={}, rfds=0x{:X}, wfds=0x{:X}, efds=0x{:X}, timeout=0x{:X})",
               nfds, rfds_ptr, wfds_ptr, efds_ptr, timeout_ptr);
        let result = self.select_sockets([rfds_ptr, wfds_ptr, efds_ptr], timeout_ptr, TimevalWidth::Bits32);
        self.so_select_result(result)
    }

    /// `select` with the caller's `timeval` width (TCPIP64 passes 16; the
    /// `fd_set` is the same in both).
    pub(crate) fn select_with(&self, set_ptrs: [u32; 3], timeout_ptr: u32, width: TimevalWidth) -> u32 {
        let result = self.select_sockets(set_ptrs, timeout_ptr, width);
        self.so_select_result(result)
    }

    /// Sets the thread's socket error from a select call's outcome and gives
    /// its return value.
    fn so_select_result(&self, result: Result<u32, i32>) -> u32 {
        match result {
            Ok(n) => {
                n
            }
            Err(e) => {
                set_sock_error(e);
                SOCK_ERROR
            }
        }
    }

    /// The body of `select`: the ready count, or a `SOCE*` error.
    fn select_sockets(&self, set_ptrs: [u32; 3], timeout_ptr: u32, width: TimevalWidth) -> Result<u32, i32> {
        // The three lists (read, write, exception); `None` for a null set.
        let mut lists: [Option<Vec<u32>>; 3] = [None, None, None];
        for (list, &ptr) in lists.iter_mut().zip(&set_ptrs) {
            if ptr != 0 {
                let bytes = self.guest_read_bytes(ptr, OS2_FD_SET_BYTES).ok_or(SOCE_FAULT)?;
                *list = Some(read_fd_list(&bytes).ok_or(SOCE_INVAL)?);
            }
        }
        let timeout = if timeout_ptr == 0 {
            None
        } else {
            let bytes = self.guest_read_bytes(timeout_ptr, width as usize).ok_or(SOCE_FAULT)?;
            let tv = timeval_from_guest(&bytes, width).ok_or(SOCE_INVAL)?;
            Some(timeval_duration(&tv))
        };

        let kinds: [&[u32]; 3] = [
            lists[0].as_deref().unwrap_or(&[]),
            lists[1].as_deref().unwrap_or(&[]),
            lists[2].as_deref().unwrap_or(&[]),
        ];
        let ready = self.wait_for_sockets(kinds, timeout)?;

        // Write back each set with only its ready sockets.
        let mut ready_total = 0u32;
        let mut flags = ready.iter();
        for (list, &ptr) in lists.iter().zip(&set_ptrs) {
            let Some(list) = list else { continue };
            let ready: Vec<u32> = list.iter().copied().filter(|_| flags.next() == Some(&true)).collect();
            ready_total += ready.len() as u32;
            self.guest_write_bytes(ptr, &write_fd_list(&ready)).ok_or(SOCE_FAULT)?;
        }
        Ok(ready_total)
    }

    // ── bsdselect (ordinal 32) ────────────────────────────────────────────────
    //
    // bsdselect(int nfds, fd_set *r, fd_set *w, fd_set *e, struct timeval *t)
    //
    //   TCP/IP 4.0's BSD `select` (bitwiseworks libc's): each set a bit mask
    //   of `nfds` bits in 32-bit words, bit `n % 32` of word `n / 32` for
    //   socket `n`. Sockets are numbered from 1 (ADR-0183), so a mask holds
    //   them. On return each set keeps only its ready sockets' bits; the
    //   result is their total. Warpine's own (unverified, ADR-0183): `nfds`
    //   above `BSDMAXSOCKETS` (2048) or negative is `SOCEINVAL`; a set bit
    //   naming no open socket is `SOCENOTSOCK`.
    pub fn so_bsdselect(&self, nfds: u32, rfds_ptr: u32, wfds_ptr: u32,
                        efds_ptr: u32, timeout_ptr: u32) -> u32 {
        debug!("bsdselect(nfds={}, rfds=0x{:X}, wfds=0x{:X}, efds=0x{:X}, timeout=0x{:X})",
               nfds as i32, rfds_ptr, wfds_ptr, efds_ptr, timeout_ptr);
        let result = self.bsd_select_sockets(nfds, [rfds_ptr, wfds_ptr, efds_ptr], timeout_ptr);
        self.so_select_result(result)
    }

    /// The body of `bsdselect`: the ready count, or a `SOCE*` error.
    fn bsd_select_sockets(&self, nfds: u32, set_ptrs: [u32; 3], timeout_ptr: u32) -> Result<u32, i32> {
        if nfds > BSDMAXSOCKETS {
            return Err(SOCE_INVAL);
        }
        let bytes = bsd_mask_bytes(nfds);
        let mut lists: [Option<Vec<u32>>; 3] = [None, None, None];
        for (list, &ptr) in lists.iter_mut().zip(&set_ptrs) {
            if ptr != 0 && bytes > 0 {
                let mask = self.guest_read_bytes(ptr, bytes).ok_or(SOCE_FAULT)?;
                *list = Some(read_bsd_mask(&mask, nfds));
            }
        }
        let timeout = if timeout_ptr == 0 {
            None
        } else {
            let raw = self.guest_read_bytes(timeout_ptr, TimevalWidth::Bits32 as usize).ok_or(SOCE_FAULT)?;
            let tv = timeval_from_guest(&raw, TimevalWidth::Bits32).ok_or(SOCE_INVAL)?;
            Some(timeval_duration(&tv))
        };
        let kinds: [&[u32]; 3] = [
            lists[0].as_deref().unwrap_or(&[]),
            lists[1].as_deref().unwrap_or(&[]),
            lists[2].as_deref().unwrap_or(&[]),
        ];
        let ready = self.wait_for_sockets(kinds, timeout)?;
        let mut ready_total = 0u32;
        let mut flags = ready.iter();
        for (list, &ptr) in lists.iter().zip(&set_ptrs) {
            let Some(list) = list else { continue };
            let ready: Vec<u32> = list.iter().copied().filter(|_| flags.next() == Some(&true)).collect();
            ready_total += ready.len() as u32;
            self.guest_write_bytes(ptr, &write_bsd_mask(&ready, nfds)).ok_or(SOCE_FAULT)?;
        }
        Ok(ready_total)
    }

    // ── os2_select (ordinal 12) ───────────────────────────────────────────────
    //
    // os2_select(int *s, int noreads, int nowrites, int noexcepts, long timeout)
    //
    //   The TCP/IP Programming Reference's `os2_select`: `s` holds `noreads`
    //   socket numbers to check for reading, then `nowrites` for writing, then
    //   `noexcepts` for out-of-band data; `timeout` is in milliseconds, 0 does
    //   not wait and -1 waits until a socket is ready. The result is the
    //   number of ready sockets (0 after the timeout); when it is above 0,
    //   every number in `s` that was not ready is set to -1. A signal
    //   interrupts the wait with `SOCEINTR`.
    //
    //   Warpine's own (unverified, ADR-0173): a negative count, a timeout below
    //   -1, or more than `OS2_SELECT_MAX` sockets in all is `SOCEINVAL`; a
    //   number that is no open socket (-1 left from an earlier call too) is
    //   `SOCENOTSOCK`; `s` may be NULL when all three counts are 0, which then
    //   waits for the timeout alone.
    pub fn so_os2_select(&self, s_ptr: u32, noreads: u32, nowrites: u32,
                         noexcepts: u32, timeout: u32) -> u32 {
        debug!("os2_select(s=0x{:X}, reads={}, writes={}, excepts={}, timeout={})",
               s_ptr, noreads as i32, nowrites as i32, noexcepts as i32, timeout as i32);
        let result = self.os2_select_sockets(s_ptr, [noreads as i32, nowrites as i32, noexcepts as i32], timeout as i32);
        self.so_select_result(result)
    }

    /// The body of `os2_select`: the ready count, or a `SOCE*` error.
    fn os2_select_sockets(&self, s_ptr: u32, counts: [i32; 3], timeout_ms: i32) -> Result<u32, i32> {
        let total = os2_select_total(counts).ok_or(SOCE_INVAL)?;
        let timeout = match timeout_ms {
            OS2_SELECT_WAIT_FOREVER => None,
            ms if ms < 0 => return Err(SOCE_INVAL),
            ms => Some(std::time::Duration::from_millis(ms as u64)),
        };
        let numbers: Vec<i32> = if total == 0 {
            Vec::new()
        } else if s_ptr == 0 {
            return Err(SOCE_FAULT);
        } else {
            let bytes = self.guest_read_bytes(s_ptr, total * 4).ok_or(SOCE_FAULT)?;
            bytes.as_chunks::<4>().0.iter().map(|c| i32::from_le_bytes(*c)).collect()
        };
        // A negative number is no socket: map it to one no socket has.
        let sockets: Vec<u32> = numbers.iter().map(|&n| u32::try_from(n).unwrap_or(0)).collect();
        let (reads, rest) = sockets.split_at(counts[0] as usize);
        let (writes, excepts) = rest.split_at(counts[1] as usize);
        let ready = self.wait_for_sockets([reads, writes, excepts], timeout)?;

        let ready_total = ready.iter().filter(|&&r| r).count() as u32;
        if ready_total > 0 {
            let marked: Vec<u8> = numbers.iter().zip(&ready)
                .flat_map(|(&n, &r)| if r { n } else { OS2_SELECT_NOT_READY }.to_le_bytes())
                .collect();
            self.guest_write_bytes(s_ptr, &marked).ok_or(SOCE_FAULT)?;
        }
        Ok(ready_total)
    }

    /// Waits until one of the sockets is ready or the timeout passes (`None`:
    /// no timeout), and tells for each socket, in the order given (read,
    /// write, exception), whether it is ready. Every number must be an open
    /// socket (`SOCENOTSOCK`). The wait is polled in slices so that a signal
    /// interrupts it (`SOCEINTR`, ADR-0035); when the timeout passes, or the
    /// process ends, nothing is ready.
    fn wait_for_sockets(&self, kinds: [&[u32]; 3], timeout: Option<std::time::Duration>) -> Result<Vec<bool>, i32> {
        // One pollfd per socket and kind; every number must be an open socket.
        const EVENTS: [libc::c_short; 3] = [libc::POLLIN, libc::POLLOUT, libc::POLLPRI];
        let mut polls: Vec<libc::pollfd> = Vec::new();
        // The descriptors stay open while they are polled.
        let mut held: Vec<Arc<Sock>> = Vec::new();
        {
            let mgr = self.shared.socket_mgr.lock_or_recover();
            for (list, events) in kinds.iter().zip(EVENTS) {
                for s in list.iter() {
                    let sock = mgr.sockets.get(s).ok_or_else(|| self.no_socket())?.clone();
                    polls.push(libc::pollfd { fd: sock.as_raw_fd(), events, revents: 0 });
                    held.push(sock);
                }
            }
        }

        self.poll_in_slices(&mut polls, timeout)?;
        Ok(polls.iter().map(select_ready).collect())
    }

    /// Poll host descriptors `polls` until one is ready, `timeout` passes
    /// (every `revents` then 0) or the process ends; in slices, so a
    /// signal (`SOCEINTR`) or `so_cancel` on one of them ends the wait.
    pub(crate) fn poll_in_slices(&self, polls: &mut [libc::pollfd], timeout: Option<std::time::Duration>) -> Result<(), i32> {
        // A timeout past what an `Instant` holds (a WE program's 64-bit
        // `tv_sec`) waits as for ever: no panic (code review 2026-12-10).
        let deadline = timeout.and_then(|t| std::time::Instant::now().checked_add(t));
        loop {
            // A socket so_cancel was called for ends the wait (TCP/IP
            // Programming Reference: also select on a non-blocking one), and
            // so does one another thread closed.
            {
                let mut mgr = self.shared.socket_mgr.lock_or_recover();
                if let Some(e) = polls.iter().find_map(|p| mgr.wait_ends(p.fd, self.no_socket())) {
                    return Err(e);
                }
            }
            let slice = match deadline {
                Some(d) => d.saturating_duration_since(std::time::Instant::now()).min(SELECT_POLL_SLICE),
                None => SELECT_POLL_SLICE,
            };
            // SAFETY: `polls` is a live, initialised array of `polls.len()`
            // pollfds for the duration of the call (none when it is empty:
            // poll then only sleeps).
            let n = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, slice.as_millis() as i32) };
            if n < 0 {
                let e = last_errno();
                if e != libc::EINTR {
                    return Err(errno_to_soce(e));
                }
            } else if n > 0 {
                break;
            }
            if self.interrupted() {
                return Err(SOCE_INTR);
            }
            if self.shutting_down() || deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                // Timed out (or the process ends): nothing is ready.
                for p in polls.iter_mut() { p.revents = 0; }
                break;
            }
        }
        Ok(())
    }

    // ── gethostid (ordinal 4) ─────────────────────────────────────────────────
    //
    //   u_long gethostid(void)
    //
    //   Returns the 32-bit host identifier (loopback 127.0.0.1 = 0x0100007F as fallback).

    pub fn so_gethostid(&self) -> u32 {
        debug!("gethostid()");
        // SAFETY: takes no pointer.
        let id = unsafe { libc::gethostid() };
        id as u32
    }

    // ── gethostname (ordinal 5) ───────────────────────────────────────────────
    //
    //   int gethostname(char *name, int namelen)

    pub fn so_gethostname(&self, name_ptr: u32, namelen: u32) -> u32 {
        debug!("gethostname(namelen={})", namelen);
        let Some(mut buf) = self.guest_slice_mut(name_ptr, namelen as usize) else {
            set_sock_error(SOCE_FAULT);
            return SOCK_ERROR;
        };
        // SAFETY: `buf` is the guest's memory, checked for `namelen` bytes.
        let rc = unsafe {
            libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, namelen as libc::size_t)
        };
        self.translate_rc(rc, SOCK_SUCCESS)
    }

    // ── gethostbyname (ordinal 40) ────────────────────────────────────────────
    //
    //   struct hostent *gethostbyname(const char *name)
    //
    //   args[0] = name — ptr to null-terminated hostname in guest memory
    //
    //   Returns a guest pointer to a `hostent`-like structure, or 0 on failure.
    //
    //   Guest layout (simplified, addresses are 32-bit flat):
    //     +0x00  h_name      u32  ptr to host name string
    //     +0x04  h_aliases   u32  ptr to null-terminated alias list
    //     +0x08  h_addrtype  i32  AF_INET = 2
    //     +0x0C  h_length    i32  4 (IPv4)
    //     +0x10  h_addr_list u32  ptr to null-terminated addr list
    //     -- followed by the lists, the addresses and the strings
    //     (`netdb_records::hostent_image`): every IPv4 address and the
    //     aliases (ADR-0181).

    pub fn so_gethostbyname(&self, name_ptr: u32) -> u32 {
        let hostname = self.read_guest_string(name_ptr);
        debug!("gethostbyname(\"{}\")", hostname);

        let etc_hosts = || self.etc_file(super::tcpip_util::ETC_HOSTS)
            .and_then(|text| super::resolver::hosts_entry_v4(&text, &hostname));

        // With %ETC%\RESOLV2's name servers: they answer first, then
        // %ETC%\HOSTS, or the other way round with USE_HOSTS_FIRST=1, as
        // IBM's TCP/IP reference describes gethostbyname.
        if let Some((servers, search)) = self.own_resolver() {
            // A dotted-decimal address is its own host, asked of no server,
            // as BIND's gethostbyname gives it (code review of round eight
            // group C: it went to the servers and was not found).
            if let Some(ip) = super::resolver::dotted_quad(&hostname) {
                return self.write_hostent(&hostname, &[], &[ip]);
            }
            let mut error = super::tcpip_util::HOST_NOT_FOUND;
            let mut dns = || match self.dns_ask(&servers, &search, &hostname, super::resolver::TYPE_A) {
                Ok((asked, records)) => super::resolver::host_from_answers(&asked, &records),
                Err(e) => { error = e; None }
            };
            let found = if self.hosts_first() { etc_hosts().or_else(dns) } else { dns().or_else(etc_hosts) };
            return match found {
                Some((name, aliases, addrs)) => self.write_hostent(&name, &aliases, &addrs),
                None => {
                    set_sock_error(SOCE_HOSTUNREACH);
                    set_host_error(error);
                    0
                }
            };
        }

        // The program's own %ETC%\HOSTS first, as OS/2 TCP/IP reads it.
        if let Some((name, aliases, addrs)) = etc_hosts() {
            return self.write_hostent(&name, &aliases, &addrs);
        }

        // The host's resolver (getaddrinfo), which a signal interrupts:
        // every IPv4 address, the canonical name, and the name asked for
        // as an alias when it differs (ADR-0181).
        let name = hostname.clone();
        let stop = || self.interrupted() || self.shutting_down();
        let found = super::resolver::interruptible(move || host_lookup(&name, libc::AF_INET, true), &stop);
        let (canon, addrs) = match found {
            Some(Ok((canon, addrs))) if !addrs.is_empty() => (canon, addrs),
            other => {
                set_sock_error(SOCE_HOSTUNREACH);
                set_host_error(super::tcpip_util::lookup_error(other.map(|r| r.err())));
                return 0;
            }
        };
        let official = canon.filter(|c| !c.is_empty()).unwrap_or_else(|| hostname.clone());
        let aliases: Vec<String> = if official.eq_ignore_ascii_case(&hostname) { Vec::new() } else { vec![hostname] };
        self.write_hostent(&official, &aliases, &ipv4_only(&addrs))
    }

    // ── gethostbyaddr (ordinal 41) ────────────────────────────────────────────
    //
    //   struct hostent *gethostbyaddr(const char *addr, int len, int type)

    pub fn so_gethostbyaddr(&self, addr_ptr: u32, len: u32, addr_type: u32) -> u32 {
        debug!("gethostbyaddr(addr=0x{:X}, len={}, type={})", addr_ptr, len, addr_type);
        // Only support AF_INET (type=2), 4-byte addresses.
        if addr_type != libc::AF_INET as u32 || len < 4 {
            set_sock_error(SOCE_AFNOSUPPORT);
            set_host_error(super::tcpip_util::HOST_NOT_FOUND);
            return 0;
        }
        let ip_bytes = self.read_guest_bytes(addr_ptr, 4);
        if ip_bytes.len() < 4 {
            set_sock_error(SOCE_FAULT);
            return 0;
        }
        let ip: [u8; 4] = [ip_bytes[0], ip_bytes[1], ip_bytes[2], ip_bytes[3]];
        // %ETC%\HOSTS first, then the host's resolver (/etc/hosts, then
        // DNS); an address nothing names is not found, as BSD's
        // gethostbyaddr says.
        let etc_hosts = || self.etc_file(super::tcpip_util::ETC_HOSTS)
            .and_then(|text| super::resolver::hosts_names_by_addr(&text, ip));
        // %ETC%\RESOLV2's name servers (a PTR query, RFC 1035 §3.5), in
        // gethostbyname's order.
        if let Some((servers, _)) = self.own_resolver() {
            let asked = super::resolver::reverse_query_name(ip);
            // The servers' error kept, as gethostbyname keeps it (code
            // review: a timeout read as no such host).
            let mut error = super::tcpip_util::HOST_NOT_FOUND;
            let mut dns = || match self.dns_ask(&servers, &[], &format!("{asked}."), super::resolver::TYPE_PTR) {
                Ok((_, records)) => super::resolver::pointer_from_answers(&asked, &records).map(|name| (name, Vec::new())),
                Err(e) => { error = e; None }
            };
            let found = if self.hosts_first() { etc_hosts().or_else(dns) } else { dns().or_else(etc_hosts) };
            return match found {
                Some((hostname, aliases)) => self.write_hostent(&hostname, &aliases, &[ip]),
                None => {
                    set_host_error(error);
                    0
                }
            };
        }
        let own = etc_hosts();
        let stop = || self.interrupted() || self.shutting_down();
        if let Some((hostname, aliases)) = own { return self.write_hostent(&hostname, &aliases, &[ip]); }
        match super::resolver::interruptible(move || reverse_name(ip), &stop) {
            Some(Ok(hostname)) => self.write_hostent(&hostname, &[], &[ip]),
            other => {
                set_host_error(super::tcpip_util::lookup_error(other.map(|r| r.err())));
                0
            }
        }
    }

    // ── getservbyname (ordinal 42) ────────────────────────────────────────────
    //
    //   struct servent *getservbyname(const char *name, const char *proto)
    //
    //   args[0] = name  — service name (e.g. "http")
    //   args[1] = proto — protocol name (e.g. "tcp") or 0
    //
    //   Returns guest ptr to servent, or 0 on failure.
    //
    //   Guest servent layout (at scratch + 0x40):
    //     +0x00  s_name    u32  ptr to service name
    //     +0x04  s_aliases u32  ptr to null alias list
    //     +0x08  s_port    i32  port in network byte order
    //     +0x0C  s_proto   u32  ptr to protocol name
    //     -- followed by:
    //     alias_list [null u32]
    //     name  string (null-terminated)
    //     proto string (null-terminated)

    pub fn so_getservbyname(&self, name_ptr: u32, proto_ptr: u32) -> u32 {
        let svc_name  = self.read_guest_string(name_ptr);
        let proto_str = if proto_ptr != 0 { self.read_guest_string(proto_ptr) } else { String::new() };
        debug!("getservbyname(\"{}\", \"{}\")", svc_name, proto_str);

        // Use libc's getservbyname (thread-unsafe but acceptable for single-threaded guest callers).
        if let Ok(own) = self.etc_service_by_name(&svc_name, &proto_str) {
            return match own {
                Some((name, port, proto)) => self.write_servent_to_scratch(&name, port, &proto),
                None => { set_sock_error(SOCE_INVAL); 0 }
            };
        }
        let c_name  = std::ffi::CString::new(svc_name.as_str()).unwrap_or_default();
        let c_proto_owned = if proto_str.is_empty() {
            None
        } else {
            Some(std::ffi::CString::new(proto_str.as_str()).unwrap_or_default())
        };
        let c_proto = c_proto_owned.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        // SAFETY: both strings are live CStrings (or NULL for the protocol).
        let found = super::tcpip_util::host_service(|| unsafe { libc::getservbyname(c_name.as_ptr(), c_proto) });
        let Some((host_name, port, host_proto)) = found else {
            warn!("getservbyname(\"{}\") not found", svc_name);
            set_sock_error(SOCE_INVAL);
            return 0;
        };
        self.write_servent_to_scratch(&host_name, port, &host_proto)
    }

    // ── getservbyport (ordinal 43) ────────────────────────────────────────────
    //
    //   struct servent *getservbyport(int port, const char *proto)

    pub fn so_getservbyport(&self, port: u32, proto_ptr: u32) -> u32 {
        let proto_str = if proto_ptr != 0 { self.read_guest_string(proto_ptr) } else { String::new() };
        debug!("getservbyport(port={}, proto=\"{}\")", port, proto_str);
        if let Ok(own) = self.etc_service_by_port(port as i32, &proto_str) {
            return match own {
                Some((name, port, proto)) => self.write_servent_to_scratch(&name, port, &proto),
                None => { set_sock_error(SOCE_INVAL); 0 }
            };
        }

        let c_proto_owned = if proto_str.is_empty() {
            None
        } else {
            Some(std::ffi::CString::new(proto_str.as_str()).unwrap_or_default())
        };
        let c_proto = c_proto_owned.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        // SAFETY: the protocol is a live CString or NULL.
        let found = super::tcpip_util::host_service(|| unsafe { libc::getservbyport(port as i32, c_proto) });
        let Some((host_name, resolved_port, host_proto)) = found else {
            set_sock_error(SOCE_INVAL);
            return 0;
        };
        self.write_servent_to_scratch(&host_name, resolved_port, &host_proto)
    }

    // ── getprotobyname (ordinal 44) ───────────────────────────────────────────
    //
    //   struct protoent *getprotobyname(const char *name)
    //
    //   From Warpine's protocol database (`tcpip_util.rs`).

    pub fn so_getprotobyname(&self, name_ptr: u32) -> u32 {
        self.net_getprotobyname(name_ptr)
    }

    // ── getprotobynumber (ordinal 45) ─────────────────────────────────────────
    //
    //   struct protoent *getprotobynumber(int proto)
    //
    //   From Warpine's protocol database (`tcpip_util.rs`).

    pub fn so_getprotobynumber(&self, proto: u32) -> u32 {
        self.net_getprotobynumber(proto)
    }

    // ── Private helpers ───────────────────────────────────────────────────────

    /// Write a hostent for `name`, its `aliases` and IPv4 `addrs` into the
    /// scratch buffer's hostent region (`netdb_records::hostent_image`:
    /// every address up to 16, the name cut and aliases left out to fit)
    /// and return its guest address; 0 with `SOCENOBUFS` without memory.
    pub(crate) fn write_hostent(&self, name: &str, aliases: &[String], addrs: &[[u8; 4]]) -> u32 {
        self.write_hostent_with(|base, size| super::netdb_records::hostent_image(base, name, aliases, addrs, size))
    }

    /// `write_hostent` of IPv6 addresses (`gethostbyname2(AF_INET6)`,
    /// TCPIP32 245).
    pub(crate) fn write_hostent6(&self, name: &str, aliases: &[String], addrs: &[[u8; 16]]) -> u32 {
        self.write_hostent_with(|base, size| super::netdb_records::hostent_image6(base, name, aliases, addrs, size))
    }

    /// The hostent `image` lays out at the region's address in its size.
    fn write_hostent_with(&self, image: impl FnOnce(u32, usize) -> Option<Vec<u8>>) -> u32 {
        let scratch = self.ensure_hostent_scratch();
        let base = scratch.wrapping_add(SCRATCH_HOSTENT);
        match image(base, SCRATCH_HOSTENT_SIZE as usize) {
            Some(img) if scratch != 0 && self.guest_write_bytes(base, &img).is_some() => {
                debug!("  → hostent at 0x{:X}", base);
                base
            }
            _ => {
                set_sock_error(SOCE_NOBUFS);
                0
            }
        }
    }

    /// Write a resolved servent into the scratch buffer and return its guest address.
    ///
    /// Layout at scratch + `SCRATCH_SERVENT` (its own region):
    ///   +0x00  s_name    u32  ptr to service name
    ///   +0x04  s_aliases u32  ptr to null alias list
    ///   +0x08  s_port    i32  port in network byte order
    ///   +0x0C  s_proto   u32  ptr to protocol name
    pub(crate) fn write_servent_to_scratch(&self, svc_name: &str, port: i32, proto_name: &str) -> u32 {
        let scratch = self.ensure_hostent_scratch();
        if scratch == 0 {
            set_sock_error(SOCE_NOBUFS);
            return 0;
        }

        // Cap name length to fit within the region (name at +0x18, proto after).
        let max_name_len = (SCRATCH_REGION as usize).saturating_sub(0x18 + 2); // leave 2 bytes for proto + NUL
        let host_name = if svc_name.len() > max_name_len {
            warn!("getservbyname: service name too long for scratch buffer; truncating");
            &svc_name[..svc_name.floor_char_boundary(max_name_len)]
        } else {
            svc_name
        };

        let servent_base  = scratch + SCRATCH_SERVENT;
        let alias_base    = servent_base + 0x14;
        let sname_base    = servent_base + 0x18;
        let sproto_base   = sname_base + host_name.len() as u32 + 1;

        // Check that proto fits within the region.
        let scratch_end = servent_base + SCRATCH_REGION;
        let max_proto_len = scratch_end.saturating_sub(sproto_base + 1) as usize;
        let host_proto = if proto_name.len() > max_proto_len {
            warn!("getservbyname: protocol name too long for scratch buffer; truncating");
            &proto_name[..proto_name.floor_char_boundary(max_proto_len)]
        } else {
            proto_name
        };

        // One image of the region: the servent (s_name, s_aliases, s_port,
        // s_proto), its empty alias list at +0x14, then the two strings.
        let mut image = vec![0u8; 0x18];
        for (at, v) in [(0x00, sname_base), (0x04, alias_base), (0x08, port as u32), (0x0C, sproto_base)] {
            image[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        image.extend(host_name.bytes().chain(std::iter::once(0)));
        image.extend(host_proto.bytes().chain(std::iter::once(0)));
        // Warpine's own scratch block; a failure is reported as no buffer.
        if self.guest_write_bytes(servent_base, &image).is_none() {
            set_sock_error(SOCE_NOBUFS);
            return 0;
        }

        debug!("  → servent at 0x{:X}, port={}", servent_base, i16::from_be(port as i16));
        servent_base
    }

    /// Read `len` bytes from guest memory at `addr`. Returns fewer bytes if OOB.
    ///
    /// The read is capped at `MAX_SOCKET_BUF` to prevent runaway allocations from
    /// untrusted guest length fields.
    fn read_guest_bytes(&self, addr: u32, len: usize) -> Vec<u8> {
        let capped = len.min(MAX_SOCKET_BUF);
        // Never Warpine's protected memory, which the guest cannot read
        // itself (security audit 2026-11-25): byte by byte up to it.
        self.guest_read_buffer(addr, capped).unwrap_or_else(|| {
            (0..capped)
                .map_while(|i| self.guest_read_buffer(addr.checked_add(i as u32)?, 1).map(|b| b[0]))
                .collect()
        })
    }

    /// Translate a Linux syscall return value (0 = ok, -1 = error) into an OS/2 result.
    fn translate_rc(&self, rc: i32, ok_val: u32) -> u32 {
        if rc != 0 {
            let e = errno_to_soce(last_errno());
            set_sock_error(e);
            SOCK_ERROR
        } else {
            ok_val
        }
    }

    /// Write a netent (`getnetent`, `getnetbyname`, `getnetbyaddr`) into
    /// its scratch region: n_name, n_aliases (an empty list), n_addrtype
    /// (AF_INET), n_net (host order); its guest address, 0 on OOM.
    pub(crate) fn write_netent_to_scratch(&self, name: &str, net: u32) -> u32 {
        let scratch = self.ensure_hostent_scratch();
        if scratch == 0 {
            set_sock_error(SOCE_NOBUFS);
            return 0;
        }
        let base = scratch + SCRATCH_NETENT;
        let (alias_base, name_base) = (base + 0x10, base + 0x14);
        let room = (SCRATCH_REGION - 0x14 - 1) as usize;
        // One image: the netent, its empty alias list at +0x10, the name.
        let mut image = vec![0u8; 0x14];
        for (at, v) in [(0x00, name_base), (0x04, alias_base), (0x08, libc::AF_INET as u32), (0x0C, net)] {
            image[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        image.extend(name.bytes().take(room).chain(std::iter::once(0)));
        if self.guest_write_bytes(base, &image).is_none() {
            set_sock_error(SOCE_NOBUFS);
            return 0;
        }
        base
    }

    /// Ensure the database records' scratch buffer is allocated in guest
    /// memory: one region each for the hostent, servent and netent the
    /// last call returned (`SCRATCH_*`). Its guest address, or 0 on OOM.
    fn ensure_hostent_scratch(&self) -> u32 {
        self.net_buffer(|s| &mut s.scratch_addr, SCRATCH_SIZE).unwrap_or_else(|| {
            warn!("ensure_hostent_scratch: out of guest memory");
            0
        })
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {

    /// gethostbyaddr's name comes from the host's resolver: the loopback
    /// address is named (every host's /etc/hosts names it).
    #[test]
    fn the_loopback_address_has_a_name() {
        let name = reverse_name([127, 0, 0, 1]).expect("/etc/hosts names 127.0.0.1");
        assert!(!name.is_empty() && name != "127.0.0.1", "{name}");
    }

    use super::*;

    /// Each database record has its own region of the scratch buffer, and a
    /// name is cut to its region: a long host name (a guest's
    /// gethostbyname argument) leaves the servent and netent alone.
    #[test]
    fn database_records_keep_to_their_regions() {
        let l = Loader::new_mock();
        let se = l.write_servent_to_scratch("ssh", 22, "tcp");
        let ne = l.write_netent_to_scratch("loopback", 127);
        let he = l.write_hostent(&"h".repeat(5000), &["alias".to_string()], &[[127, 0, 0, 1]]);
        assert_eq!((se - he, ne - he), (SCRATCH_SERVENT, SCRATCH_NETENT));
        let name = l.guest_read::<u32>(he).unwrap();
        let stored = l.read_guest_string(name);
        assert_eq!(stored.len(), SCRATCH_HOSTENT_SIZE as usize - (0x14 + 8 + 4 + 4 + 1), "cut to the region");
        assert_eq!(l.read_guest_string(l.guest_read::<u32>(se).unwrap()), "ssh", "the servent is intact");
        assert_eq!(l.read_guest_string(l.guest_read::<u32>(ne).unwrap()), "loopback");
        assert_eq!(l.guest_read::<u32>(ne.wrapping_add(0x0C)), Some(127), "n_net");
    }
    use super::super::Loader;

    // ── errno_to_soce ─────────────────────────────────────────────────────────

    #[test]
    fn test_errno_to_soce_identical_low_values() {
        // Low errno values (≤ 34) that are the same on Linux and OS/2.
        assert_eq!(errno_to_soce(libc::EINTR),  SOCE_INTR);
        assert_eq!(errno_to_soce(libc::EBADF),  SOCE_BADF);
        assert_eq!(errno_to_soce(libc::EACCES), SOCE_ACCES);
        assert_eq!(errno_to_soce(libc::EFAULT), SOCE_FAULT);
        assert_eq!(errno_to_soce(libc::EINVAL), SOCE_INVAL);
        assert_eq!(errno_to_soce(libc::EMFILE), SOCE_MFILE);
        // `<nerrno.h>`'s SOCEPERM, SOCEIO and SOCENOMEM.
        for (errno, number) in [(libc::EPERM, 1), (libc::EIO, 5), (libc::ENOMEM, 12)] { assert_eq!(errno_to_soce(errno), number); }
        // What `<nerrno.h>` has no number for.
        for (errno, number) in [(libc::ENODEV, SOCE_ADDRNOTAVAIL), (libc::ENOTTY, SOCE_INVAL), (libc::ENFILE, SOCE_MFILE)] {
            assert_eq!(errno_to_soce(errno), number);
        }
    }

    /// Requests a kind of socket does not have give the call's listed
    /// errors: a debug build stops at any other.
    #[test]
    fn what_a_kind_of_socket_lacks_is_refused_by_a_listed_error() {
        const TCP: u32 = 6;
        const NODELAY: u32 = 1;
        const SIOCATMARK: u32 = 0x4004_7307;
        let l = Loader::new_mock();
        let (value, length, pair) = (0x2000, 0x2010, 0x2020);
        assert_eq!(l.tcpip32_socketpair(1, 1, 0, pair), 0);
        let s = l.guest_read::<u32>(pair).unwrap();
        l.guest_write::<u32>(length, 4).unwrap();
        for failed in [l.so_setsockopt(s, TCP, NODELAY, value, 4), l.so_getsockopt(s, TCP, NODELAY, value, length)] {
            assert_eq!((failed, sock_error()), (SOCK_ERROR, SOCE_NOPROTOOPT));
        }
        let d = l.so_socket(AF_INET, 2, 0);
        assert_eq!((l.net_ioctl(d, SIOCATMARK, value), sock_error()), (SOCK_ERROR, SOCE_INVAL));
    }

    #[test]
    fn test_errno_to_soce_bsd_extensions() {
        // BSD extension codes that diverge from Linux.
        assert_eq!(errno_to_soce(libc::EAGAIN),          SOCE_WOULDBLOCK);
        assert_eq!(errno_to_soce(libc::EINPROGRESS),     SOCE_INPROGRESS);
        assert_eq!(errno_to_soce(libc::EALREADY),        SOCE_ALREADY);
        assert_eq!(errno_to_soce(libc::ENOTSOCK),        SOCE_NOTSOCK);
        assert_eq!(errno_to_soce(libc::EDESTADDRREQ),    SOCE_DESTADDRREQ);
        assert_eq!(errno_to_soce(libc::EMSGSIZE),        SOCE_MSGSIZE);
        assert_eq!(errno_to_soce(libc::EPROTOTYPE),      SOCE_PROTOTYPE);
        assert_eq!(errno_to_soce(libc::ENOPROTOOPT),     SOCE_NOPROTOOPT);
        assert_eq!(errno_to_soce(libc::EPROTONOSUPPORT), SOCE_PROTONOSUPPORT);
        assert_eq!(errno_to_soce(libc::ESOCKTNOSUPPORT), SOCE_SOCKTNOSUPPORT);
        assert_eq!(errno_to_soce(libc::EOPNOTSUPP),      SOCE_OPNOTSUPP);
        assert_eq!(errno_to_soce(libc::EAFNOSUPPORT),    SOCE_AFNOSUPPORT);
        assert_eq!(errno_to_soce(libc::EADDRINUSE),      SOCE_ADDRINUSE);
        assert_eq!(errno_to_soce(libc::EADDRNOTAVAIL),   SOCE_ADDRNOTAVAIL);
        assert_eq!(errno_to_soce(libc::ENETDOWN),        SOCE_NETDOWN);
        assert_eq!(errno_to_soce(libc::ENETUNREACH),     SOCE_NETUNREACH);
        assert_eq!(errno_to_soce(libc::ENETRESET),       SOCE_NETRESET);
        assert_eq!(errno_to_soce(libc::ECONNABORTED),    SOCE_CONNABORTED);
        assert_eq!(errno_to_soce(libc::ECONNRESET),      SOCE_CONNRESET);
        assert_eq!(errno_to_soce(libc::ENOBUFS),         SOCE_NOBUFS);
        assert_eq!(errno_to_soce(libc::EISCONN),         SOCE_ISCONN);
        assert_eq!(errno_to_soce(libc::ENOTCONN),        SOCE_NOTCONN);
        assert_eq!(errno_to_soce(libc::ETIMEDOUT),       SOCE_TIMEDOUT);
        assert_eq!(errno_to_soce(libc::ECONNREFUSED),    SOCE_CONNREFUSED);
        assert_eq!(errno_to_soce(libc::EHOSTDOWN),       SOCE_HOSTDOWN);
        assert_eq!(errno_to_soce(libc::EHOSTUNREACH),    SOCE_HOSTUNREACH);
    }

    // ── SocketManager ─────────────────────────────────────────────────────────

    /// A new descriptor of this test process, for the table to own.
    fn test_fd() -> i32 {
        // SAFETY: plain socket(2); the table takes ownership.
        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
        assert!(fd >= 0);
        fd
    }

    #[test]
    fn test_socket_manager_alloc_lookup_remove() {
        let mut mgr = SocketManager::new();
        let (f1, f2) = (test_fd(), test_fd());
        let h1 = mgr.alloc(f1).unwrap();
        let h2 = mgr.alloc(f2).unwrap();
        assert_eq!(mgr.lookup(h1).map(|f| f.as_raw_fd()), Some(f1));
        assert_eq!(mgr.lookup(h2).map(|f| f.as_raw_fd()), Some(f2));
        assert_eq!(mgr.remove(h1).map(|f| f.as_raw_fd()), Some(f1));
        assert!(mgr.lookup(h1).is_none());
        assert_eq!(mgr.lookup(h2).map(|f| f.as_raw_fd()), Some(f2));
    }

    /// Code review 2026-12-03: a socket closed while another call uses it
    /// stays open until that call is done, so its number cannot meanwhile
    /// name a descriptor opened elsewhere.
    #[test]
    fn a_socket_in_use_closes_when_its_last_user_is_done() {
        let mut mgr = SocketManager::new();
        let fd = test_fd();
        let h = mgr.alloc(fd).unwrap();
        let in_use = mgr.lookup(h).unwrap();
        let removed = mgr.remove(h).unwrap();
        assert_eq!(close_socket(removed), Ok(()));
        // SAFETY: fcntl(F_GETFD) only asks whether `fd` is open.
        assert!(unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0, "still open while in use");
        assert_eq!(Arc::strong_count(&in_use), 1, "the last user");
        assert_eq!(close_socket(in_use), Ok(()), "closed by its last user");
    }

    /// ADR-0244: a thread waiting in accept, recvfrom or select on a socket
    /// that another thread closes waited for ever, with no handle left to
    /// cancel it by.
    #[test]
    fn closing_a_socket_ends_the_calls_that_wait_on_it() {
        const BUF: u32 = 0x3000;
        let loader = Loader::new_mock();
        type Call = fn(&Loader, u32) -> u32;
        let calls: [(u32, Call); 3] = [
            (1, |l, s| { l.so_listen(s, 1); l.so_accept(s, 0, 0) }),
            (2, |l, s| l.so_recvfrom(s, BUF, 8, 0, 0, 0)),
            (2, |l, s| { l.guest_write_bytes(BUF, &write_fd_list(&[s])).unwrap(); l.so_select(0, BUF, 0, 0, 0) }),
        ];
        for (kind, wait) in calls {
            let s = loader.so_socket(2, kind, 0);
            let (done, ended) = std::sync::mpsc::channel();
            let waits = Loader { vm: loader.vm.clone(), shared: loader.shared.clone() };
            let t = std::thread::spawn(move || {
                let rc = wait(&waits, s);
                done.send((rc, sock_error())).unwrap();
            });
            // Until it waits, twice a slice.
            let started = std::time::Instant::now();
            let taken = || loader.shared.socket_mgr.lock_or_recover().lookup(s).is_none_or(|sock| std::sync::Arc::strong_count(&sock) > 2);
            while !taken() && started.elapsed() < std::time::Duration::from_secs(10) { std::thread::yield_now(); }
            std::thread::sleep(SELECT_POLL_SLICE * 2);
            assert!(ended.try_recv().is_err(), "it waits");
            assert_eq!(loader.so_close(s), SOCK_SUCCESS);
            assert_eq!(ended.recv_timeout(std::time::Duration::from_secs(5)), Ok((SOCK_ERROR, SOCE_NOTSOCK)));
            t.join().unwrap();
            // The number is free for a socket that is not closed.
            let again = loader.so_socket(2, 2, 0);
            assert_eq!(again, s);
            assert_eq!(loader.so_close(again), SOCK_SUCCESS);
        }
    }

    /// bsdselect (ADR-0183): a bit mask names a listening socket with a
    /// connection waiting and an idle one; only the ready bit stays; a bit
    /// of no socket and an `nfds` past 2048 are refused.
    #[test]
    fn bsdselect_reads_and_writes_bit_masks() {
        use std::net::{TcpListener, TcpStream};
        use std::os::unix::io::IntoRawFd;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let idle = TcpListener::bind("127.0.0.1:0").unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let loader = Loader::new_mock();
        let srv = loader.shared.socket_mgr.lock_or_recover().alloc(listener.into_raw_fd()).unwrap();
        let quiet = loader.shared.socket_mgr.lock_or_recover().alloc(idle.into_raw_fd()).unwrap();
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        let (rfds, tv) = (buf, buf + 32);
        loader.guest_write::<i32>(tv, 2).unwrap();
        loader.guest_write::<i32>(tv + 4, 0).unwrap();
        loader.guest_write_bytes(rfds, &write_bsd_mask(&[srv, quiet], 64)).unwrap();
        assert_eq!(loader.so_bsdselect(64, rfds, 0, 0, tv), 1);
        let mask = loader.guest_read_bytes(rfds, 8).unwrap();
        assert_eq!(read_bsd_mask(&mask, 64), vec![srv], "only the ready socket's bit");
        loader.guest_write_bytes(rfds, &write_bsd_mask(&[40], 64)).unwrap();
        assert_eq!(loader.so_bsdselect(64, rfds, 0, 0, tv), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_NOTSOCK as u32);
        assert_eq!(loader.so_bsdselect(BSDMAXSOCKETS + 1, rfds, 0, 0, tv), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_INVAL as u32);
        assert_eq!((bsd_mask_bytes(0), bsd_mask_bytes(1), bsd_mask_bytes(33)), (0, 4, 8));
    }

    /// ADR-0183: numbers from 1, the lowest free first, a closed one
    /// reused; none past `MAXSOCKETS`.
    #[test]
    fn sockets_are_numbered_from_1_the_lowest_free_first() {
        let mut mgr = SocketManager::new();
        assert_eq!(mgr.alloc(test_fd()), Some(1));
        assert_eq!(mgr.alloc(test_fd()), Some(2));
        assert_eq!(mgr.alloc(test_fd()), Some(3));
        drop(mgr.remove(2));
        assert_eq!(mgr.alloc(test_fd()), Some(2), "the closed number again");
        assert_eq!(mgr.alloc(test_fd()), Some(4));
        // The rest of the numbers in use, all on one descriptor (thousands
        // of real ones would starve the tests running beside this one).
        let filler = Arc::new(Sock::new(std::fs::File::open("/dev/null").unwrap().into(), Modes::default()));
        for h in 5..MAXSOCKETS {
            mgr.sockets.insert(h, filler.clone());
        }
        // A pipe's write end: when alloc closes it, the read end sees the
        // end of the stream (no race with descriptor numbers reused by
        // other test threads).
        let mut ends = [0; 2];
        // SAFETY: pipe2 fills `ends` with two new descriptors.
        assert_eq!(unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
        // SAFETY: the read end is a new descriptor nothing else owns.
        let read_end = unsafe { OwnedFd::from_raw_fd(ends[0]) };
        assert_eq!(mgr.alloc(ends[1]), None, "all MAXSOCKETS in use");
        let mut byte = [0u8; 1];
        // SAFETY: reads at most one byte into `byte`.
        let n = unsafe { libc::read(read_end.as_raw_fd(), byte.as_mut_ptr().cast(), 1) };
        assert_eq!(n, 0, "the write end was closed");
    }

    /// With every number taken, each call that makes a socket says so.
    #[test]
    fn no_free_number_fails_every_maker() {
        let l = Loader::new_mock();
        let s = l.so_socket(2, 1, 0);
        let listening = l.shared.socket_mgr.lock_or_recover().lookup(s).unwrap();
        let (client, addr) = (l.so_socket(2, 1, 0), 0x9000);
        l.guest_write_bytes(addr, &[2, 0, 0, 0, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        l.guest_write::<u32>(addr + 16, 16).unwrap();
        assert_eq!((l.so_bind(s, addr, 16), l.so_listen(s, 1), l.so_getsockname(s, addr, addr + 16)), (0, 0, 0));
        assert_eq!(l.so_connect(client, addr, 16), 0);
        {
            let mut mgr = l.shared.socket_mgr.lock_or_recover();
            for h in FIRST_SOCKET..MAXSOCKETS { mgr.sockets.entry(h).or_insert_with(|| Arc::clone(&listening)); }
        }
        l.guest_write::<u32>(addr + 32, SOCK_ERROR).unwrap();
        let calls: [(&str, &dyn Fn() -> u32); 4] = [
            ("socket", &|| l.so_socket(2, 1, 0)),
            ("accept", &|| l.so_accept(s, 0, 0)),
            ("accept_and_recv", &|| l.tcpip32_accept_and_recv(s, addr + 32, 0, 0, 0, 0, addr + 48, 4)),
            ("socketpair", &|| l.tcpip32_socketpair(1, 1, 0, addr + 48)),
        ];
        for (name, call) in calls {
            set_sock_error(0);
            assert_eq!((call(), sock_error()), (SOCK_ERROR, SOCE_MFILE), "{name}");
        }
    }

    #[test]
    fn test_socket_manager_remove_unknown_returns_none() {
        let mut mgr = SocketManager::new();
        assert!(mgr.remove(0xDEAD).is_none());
    }

    // ── sock_init / sock_errno via Loader::new_mock ───────────────────────────

    #[test]
    fn test_so_sock_init_returns_0() {
        let loader = Loader::new_mock();
        assert_eq!(loader.so_sock_init(), 0);
    }

    #[test]
    fn test_so_sock_errno_initially_0() {
        let loader = Loader::new_mock();
        assert_eq!(loader.so_sock_errno(), 0);
    }

    #[test]
    fn test_so_sock_errno_after_bad_close() {
        let loader = Loader::new_mock();
        // soclose on an invalid handle → sets sock_errno to SOCE_BADF.
        loader.so_close(0xDEAD);
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_NOTSOCK as u32);
    }

    /// Sockets are close-on-exec: a child process started by DosExecPgm
    /// does not inherit them.
    #[test]
    fn test_so_socket_is_close_on_exec() {
        let loader = Loader::new_mock();
        let h = loader.so_socket(libc::AF_INET as u32, libc::SOCK_STREAM as u32, 0);
        assert_ne!(h, SOCK_ERROR);
        let fd = loader.shared.socket_mgr.lock_or_recover().lookup(h).unwrap();
        // SAFETY: fcntl F_GETFD on an open descriptor.
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
        assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        loader.so_close(h);
    }

    /// ADR-0193 rule 6: getsockname / getpeername / getsockopt whose
    /// length cannot be written back fail with SOCEFAULT before they act,
    /// as does accept, so no connection is taken and lost.
    #[test]
    fn socket_calls_with_an_unwritable_length_fail_with_efault() {
        const BAD: u32 = 0xFFFF_FFF0;
        let loader = Loader::new_mock();
        let h = loader.so_socket(libc::AF_INET as u32, libc::SOCK_STREAM as u32, 0);
        assert_ne!(h, SOCK_ERROR);
        let fault = SOCBASEERR + SOCE_FAULT as u32;
        assert_eq!(loader.so_getsockname(h, 0x2000, BAD), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), fault);
        assert_eq!(loader.so_getpeername(h, 0x2000, BAD), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), fault);
        assert_eq!(loader.so_accept(h, 0x2000, BAD), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), fault, "refused before waiting for a connection");
        // A writable length: the address and its length come back.
        loader.guest_write::<u32>(0x2100, 16).unwrap();
        assert_eq!(loader.so_getsockname(h, 0x2000, 0x2100), SOCK_SUCCESS);
        assert!(loader.guest_read::<u32>(0x2100).is_some_and(|n| n > 0));
        loader.so_close(h);
    }

    #[test]
    fn test_so_socket_invalid_domain_sets_errno() {
        let loader = Loader::new_mock();
        // AF_UNSPEC with SOCK_STREAM should fail with EINVAL on Linux.
        let result = loader.so_socket(0, 1, 0);
        // If it returns SOCK_ERROR the errno is set; if it somehow succeeds, close it.
        if result == SOCK_ERROR {
            let e = loader.so_sock_errno();
            assert!(e != 0, "sock_errno must be set on failure");
        } else {
            loader.so_close(result);
        }
    }

    #[test]
    fn test_select_empty_fdsets_with_timeout() {
        let loader = Loader::new_mock();
        // Allocate a timeval with 0,0 (immediate timeout).
        let tv_addr = loader.shared.mem_mgr.lock_or_recover().alloc(8).unwrap();
        loader.guest_write::<u32>(tv_addr,     0).unwrap(); // tv_sec
        loader.guest_write::<u32>(tv_addr.wrapping_add(4), 0).unwrap(); // tv_usec

        // select with no fd_sets and zero timeout must return 0 (no events, timed out).
        let rc = loader.so_select(0, 0, 0, 0, tv_addr);
        assert_eq!(rc, 0, "select with empty sets + zero timeout must return 0");
    }

    #[test]
    fn test_gethostbyname_localhost() {
        let loader = Loader::new_mock();
        let name_addr = loader.shared.mem_mgr.lock_or_recover().alloc(16).unwrap();
        loader.guest_write_bytes(name_addr, b"localhost\0").unwrap();

        let ptr = loader.so_gethostbyname(name_addr);
        assert_ne!(ptr, 0, "gethostbyname(localhost) must return non-null");

        // Read h_addrtype (offset 0x08) — must be AF_INET = 2.
        let addr_type = loader.guest_read::<i32>(ptr.wrapping_add(0x08)).unwrap();
        assert_eq!(addr_type, libc::AF_INET, "h_addrtype must be AF_INET");

        // Read h_length (offset 0x0C) — must be 4 for IPv4.
        let h_len = loader.guest_read::<i32>(ptr.wrapping_add(0x0C)).unwrap();
        assert_eq!(h_len, 4, "h_length must be 4 for IPv4");

        // Read h_addr_list pointer (offset 0x10) and then the IP address.
        let addrlist_ptr = loader.guest_read::<u32>(ptr.wrapping_add(0x10)).unwrap();
        let ip_ptr = loader.guest_read::<u32>(addrlist_ptr).unwrap();
        assert_ne!(ip_ptr, 0, "h_addr_list[0] must not be null");

        // The IP is stored as raw bytes in network byte order.
        // Read as individual bytes to avoid host-endian confusion.
        let b0 = loader.guest_read::<u8>(ip_ptr).unwrap();
        let b1 = loader.guest_read::<u8>(ip_ptr.wrapping_add(1)).unwrap();
        let b2 = loader.guest_read::<u8>(ip_ptr.wrapping_add(2)).unwrap();
        let b3 = loader.guest_read::<u8>(ip_ptr.wrapping_add(3)).unwrap();
        assert_eq!([b0, b1, b2, b3], [127, 0, 0, 1], "localhost must resolve to 127.0.0.1");
    }

    #[test]
    fn test_gethostbyname_unknown_host_returns_null() {
        let loader = Loader::new_mock();
        let name_addr = loader.shared.mem_mgr.lock_or_recover().alloc(32).unwrap();
        loader.guest_write_bytes(name_addr, b"this.host.does.not.exist.invalid\0").unwrap();

        let ptr = loader.so_gethostbyname(name_addr);
        assert_eq!(ptr, 0, "unknown host must return null");
    }

    #[test]
    fn test_getservbyname_http() {
        let loader = Loader::new_mock();
        let name_addr = loader.shared.mem_mgr.lock_or_recover().alloc(8).unwrap();
        loader.guest_write_bytes(name_addr, b"http\0").unwrap();

        let ptr = loader.so_getservbyname(name_addr, 0);
        assert_ne!(ptr, 0, "getservbyname(http) must return non-null");

        // s_port is at offset 0x08, in network byte order.
        let port_net = loader.guest_read::<i32>(ptr.wrapping_add(0x08)).unwrap();
        let port = i16::from_be(port_net as i16);
        assert_eq!(port, 80, "http service must have port 80");
    }

    #[test]
    fn test_getservbyname_unknown_returns_null() {
        let loader = Loader::new_mock();
        let name_addr = loader.shared.mem_mgr.lock_or_recover().alloc(32).unwrap();
        loader.guest_write_bytes(name_addr, b"definitely_not_a_real_service_xyz\0").unwrap();

        let ptr = loader.so_getservbyname(name_addr, 0);
        assert_eq!(ptr, 0, "unknown service must return null");
    }

    #[test]
    fn test_so_bind_and_getsockname() {
        let loader = Loader::new_mock();
        // Create a real TCP socket via libc and insert into SocketManager.
        // SAFETY: takes no pointer.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
        assert!(fd >= 0, "libc::socket failed");
        let h = loader.shared.socket_mgr.lock_or_recover().alloc(fd).unwrap();

        // Prepare a sockaddr_in for 127.0.0.1:0.
        let sa_addr = loader.shared.mem_mgr.lock_or_recover().alloc(16).unwrap();
        loader.guest_write_bytes(sa_addr, &[2, 0, 0, 0, 127, 0, 0, 1, 0,0,0,0,0,0,0,0]).unwrap();
        loader.guest_write::<u16>(sa_addr, 2u16).unwrap(); // AF_INET
        loader.guest_write::<u16>(sa_addr.wrapping_add(2), 0u16).unwrap(); // port 0

        let rc = loader.so_bind(h, sa_addr, 16);
        assert_eq!(rc, 0, "bind to 127.0.0.1:0 should succeed");

        // getsockname should return the assigned port.
        let name_addr = loader.shared.mem_mgr.lock_or_recover().alloc(16).unwrap();
        let len_addr  = loader.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        loader.guest_write::<u32>(len_addr, 16).unwrap();
        let rc2 = loader.so_getsockname(h, name_addr, len_addr);
        assert_eq!(rc2, 0, "getsockname should succeed");

        // Clean up.
        loader.so_close(h);
    }

    /// A program built with Open Watcom's BSD 4.4 headers passes `{16, 2}`
    /// (`sa_len`, an 8-bit family): it binds, and its addresses come back in
    /// that layout (ADR-0181).
    #[test]
    fn bsd44_sockaddrs_bind_and_come_back_in_their_layout() {
        let loader = Loader::new_mock();
        let s = loader.so_socket(2, 2, 0);
        assert_ne!(s, SOCK_ERROR);
        loader.guest_write_bytes(0x9000, &[16, 2, 0, 0, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(loader.so_bind(s, 0x9000, 16), 0);
        loader.guest_write::<u32>(0x9100, 16).unwrap();
        assert_eq!(loader.so_getsockname(s, 0x9020, 0x9100), 0);
        let mut name = [0u8; 16];
        name.copy_from_slice(&loader.read_guest_bytes(0x9020, 16));
        assert_eq!(&name[..2], &[16, 2], "BSD 4.4");
        assert_ne!(u16::from_be_bytes([name[2], name[3]]), 0, "a port chosen");
        assert_eq!(&name[4..8], &[127, 0, 0, 1]);
        loader.so_close(s);
    }

    /// `timeval`s of both widths convert to the host's and back; short or
    /// negative ones fail (ADR-0181).
    #[test]
    fn timevals_convert_in_both_widths() {
        let tv = timeval_from_guest(&[5, 0, 0, 0, 0x20, 0xA1, 0x07, 0], TimevalWidth::Bits32).unwrap();
        assert_eq!((tv.tv_sec, tv.tv_usec), (5, 500_000));
        assert_eq!(timeval_to_guest(&tv, TimevalWidth::Bits32), [5, 0, 0, 0, 0x20, 0xA1, 0x07, 0]);
        let wide = timeval_to_guest(&tv, TimevalWidth::Bits64);
        assert_eq!(wide.len(), 16);
        assert_eq!(timeval_from_guest(&wide, TimevalWidth::Bits64).map(|t| (t.tv_sec, t.tv_usec)), Some((5, 500_000)));
        assert_eq!(timeval_from_guest(&[1, 0, 0, 0], TimevalWidth::Bits32).map(|t| t.tv_sec), None, "short");
        assert_eq!(timeval_from_guest(&[0xFF; 8], TimevalWidth::Bits32).map(|t| t.tv_sec), None, "negative");
    }

    /// Open Watcom's `IPPROTO_IP` numbers, Warpine's `IPPROTO_IPV6` ones and
    /// the timeouts map to the host's.
    #[test]
    fn ip_level_options_and_timeouts_map() {
        assert_eq!(linux_sockopt(0, 9), Some((libc::IPPROTO_IP, libc::IP_TTL)));
        assert_eq!(linux_sockopt(0, 5), Some((libc::IPPROTO_IP, libc::IP_ADD_MEMBERSHIP)));
        assert_eq!(linux_sockopt(0, 1), None, "IP_OPTIONS is not offered");
        assert_eq!(linux_sockopt(41, 27), Some((libc::IPPROTO_IPV6, libc::IPV6_V6ONLY)));
        assert_eq!(linux_sockopt(41, 12), Some((libc::IPPROTO_IPV6, libc::IPV6_ADD_MEMBERSHIP)));
        assert_eq!(linux_sockopt_value(0xFFFF, 0x1006), Some((libc::SOL_SOCKET, libc::SO_RCVTIMEO, SockoptValue::Timeval)));
        assert_eq!(linux_sockopt_value(0xFFFF, 0x1008), Some((libc::SOL_SOCKET, libc::SO_TYPE, SockoptValue::Same)));
    }

    /// Through the calls: a receive timeout set as a 32-bit `timeval` reads
    /// back the same, `IP_TTL` holds, and an IPv6 socket takes `IPV6_V6ONLY`.
    #[test]
    fn socket_options_through_the_calls() {
        let loader = Loader::new_mock();
        let s = loader.so_socket(2, 2, 0);
        loader.guest_write_bytes(0x9000, &[2, 0, 0, 0, 0, 0, 0, 0]).unwrap(); // 2 s (the kernel rounds µs to its ticks)
        assert_eq!(loader.so_setsockopt(s, 0xFFFF, 0x1006, 0x9000, 8), 0);
        loader.guest_write::<u32>(0x9100, 8).unwrap();
        assert_eq!(loader.so_getsockopt(s, 0xFFFF, 0x1006, 0x9020, 0x9100), 0);
        assert_eq!(loader.read_guest_bytes(0x9020, 8), [2, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(loader.guest_read::<u32>(0x9100), Some(8));
        assert_eq!(loader.so_setsockopt(s, 0xFFFF, 0x1006, 0x9000, 4), SOCK_ERROR, "a short timeval");
        loader.guest_write::<i32>(0x9040, 33).unwrap();
        assert_eq!(loader.so_setsockopt(s, 0, 9, 0x9040, 4), 0);
        loader.guest_write::<u32>(0x9100, 4).unwrap();
        assert_eq!(loader.so_getsockopt(s, 0, 9, 0x9044, 0x9100), 0);
        assert_eq!(loader.guest_read::<i32>(0x9044), Some(33), "IP_TTL");
        loader.so_close(s);
        let s6 = loader.so_socket(24, 2, 0);
        if s6 != SOCK_ERROR {
            loader.guest_write::<i32>(0x9048, 1).unwrap();
            assert_eq!(loader.so_setsockopt(s6, 41, 27, 0x9048, 4), 0, "IPV6_V6ONLY");
            loader.so_close(s6);
        }
    }

    /// A raw ICMPv6 socket (AF_INET6 24, IPPROTO_ICMPV6 58) falls back to
    /// an ICMPv6 ping socket: an echo to ::1 comes back as the message
    /// alone, with the program's identifier, from ::1 (ADR-0181).
    #[test]
    fn a_raw_icmpv6_socket_pings_the_ipv6_loopback() {
        if !have_ipv6_loopback() { eprintln!("skipped: no IPv6 loopback"); return; }
        let loader = Loader::new_mock();
        let s = loader.so_socket(24, 3, 58);
        if s == SOCK_ERROR { eprintln!("skipped: no ICMPv6 sockets here"); return; }
        let req = [128u8, 0, 0, 0, 0xBE, 0xEF, 0, 7, b'v', b'6'];
        loader.guest_write_bytes(0x9000, &req).unwrap();
        let mut to = vec![0u8; 28];
        to[0] = 24;
        to[23] = 1;
        loader.guest_write_bytes(0x9100, &to).unwrap();
        assert_eq!(loader.so_sendto(s, 0x9000, req.len() as u32, 0, 0x9100, 28), req.len() as u32);
        loader.guest_write::<u32>(0x9300, 28).unwrap();
        let n = loader.so_recvfrom(s, 0x9200, 64, 0, 0x9180, 0x9300);
        assert_eq!(n, req.len() as u32, "the echo reply without an IP header");
        let reply = loader.read_guest_bytes(0x9200, n as usize);
        assert_eq!((reply[0], &reply[4..6], &reply[8..]), (129, &[0xBE, 0xEF][..], &b"v6"[..]));
        let from = loader.read_guest_bytes(0x9180, 28);
        assert_eq!((from[0], from[23]), (24, 1), "from ::1");
        loader.so_close(s);
    }

    /// Whether this host has an IPv6 loopback (some CI containers do not);
    /// with `WARPINE_REQUIRE_IPV6` set (CI), its absence fails the test.
    pub(crate) fn have_ipv6_loopback() -> bool {
        let have = std::net::UdpSocket::bind("[::1]:0").is_ok();
        assert!(have || std::env::var_os("WARPINE_REQUIRE_IPV6").is_none(), "no IPv6 loopback here, and it is required");
        have
    }

    /// `AF_INET6` (24) datagrams over `::1`: `sockaddr_in6` in, the
    /// sender's back in BSD 4.3's layout (Warpine's SDK), 28 bytes.
    #[test]
    fn ipv6_datagrams_over_loopback() {
        if !have_ipv6_loopback() { eprintln!("skipped: no IPv6 loopback"); return; }
        let loader = Loader::new_mock();
        let a = loader.so_socket(24, 2, 0);
        let b = loader.so_socket(24, 2, 0);
        assert!(a != SOCK_ERROR && b != SOCK_ERROR);
        let mut sin6 = vec![0u8; 28];
        sin6[0] = 24;
        sin6[23] = 1; // ::1
        loader.guest_write_bytes(0x9000, &sin6).unwrap();
        assert_eq!(loader.so_bind(a, 0x9000, 28), 0);
        loader.guest_write::<u32>(0x9100, 28).unwrap();
        assert_eq!(loader.so_getsockname(a, 0x9040, 0x9100), 0);
        assert_eq!(loader.guest_read::<u32>(0x9100), Some(28));
        let to = loader.read_guest_bytes(0x9040, 28);
        assert_eq!(&to[..2], &[24, 0]);
        loader.guest_write_bytes(0x9200, b"six").unwrap();
        assert_eq!(loader.so_sendto(b, 0x9200, 3, 0, 0x9040, 28), 3);
        loader.guest_write::<u32>(0x9104, 28).unwrap();
        assert_eq!(loader.so_recvfrom(a, 0x9300, 16, 0, 0x9080, 0x9104), 3);
        assert_eq!(loader.read_guest_bytes(0x9300, 3), b"six");
        let from = loader.read_guest_bytes(0x9080, 28);
        assert_eq!(&from[..2], &[24, 0], "AF_INET6, BSD 4.3");
        assert_eq!(from[23], 1, "from ::1");
        loader.so_close(a);
        loader.so_close(b);
    }

    #[test]
    fn test_so_send_recv_loopback() {
        use std::net::{TcpListener, TcpStream};
        use std::os::unix::io::IntoRawFd;
        // Use Rust std to set up a loopback connection, then exercise send/recv via the handlers.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind failed");
        let port = listener.local_addr().unwrap().port();

        // Connect a client stream.
        let client = TcpStream::connect(format!("127.0.0.1:{}", port)).expect("connect failed");
        let (server, _) = listener.accept().expect("accept failed");

        let client_fd = client.into_raw_fd();
        let server_fd = server.into_raw_fd();

        let loader = Loader::new_mock();
        let cli_h  = loader.shared.socket_mgr.lock_or_recover().alloc(client_fd).unwrap();
        let srv_h  = loader.shared.socket_mgr.lock_or_recover().alloc(server_fd).unwrap();

        // Write "hello" via so_send.
        let send_addr = loader.shared.mem_mgr.lock_or_recover().alloc(8).unwrap();
        loader.guest_write_bytes(send_addr, b"hello").unwrap();
        let sent = loader.so_send(cli_h, send_addr, 5, 0);
        assert_eq!(sent, 5, "so_send should return 5");

        // Read via so_recv.
        let recv_addr = loader.shared.mem_mgr.lock_or_recover().alloc(16).unwrap();
        // Give data time to arrive (loopback is instant but flush just in case).
        std::thread::sleep(std::time::Duration::from_millis(10));
        let got = loader.so_recv(srv_h, recv_addr, 16, 0);
        assert_eq!(got, 5, "so_recv should return 5");
        let b0 = loader.guest_read::<u8>(recv_addr).unwrap();
        assert_eq!(b0, b'h', "first byte should be 'h'");

        loader.so_close(cli_h);
        loader.so_close(srv_h);
    }

    /// recv receives into a host buffer and copies it out through the
    /// checked path (security audit 2026-11-25, H2): a buffer that may not
    /// be written fails with SOCEFAULT before anything is read, and a
    /// receive takes at most MAX_SOCKET_BUF bytes.
    #[test]
    fn recv_writes_guest_memory_only_through_the_checked_path() {
        use std::io::Write;
        use std::os::unix::io::IntoRawFd;
        let (mut peer, mine) = std::os::unix::net::UnixStream::pair().unwrap();
        let loader = Loader::new_mock();
        let h = loader.shared.socket_mgr.lock_or_recover().alloc(mine.into_raw_fd()).unwrap();
        peer.write_all(&vec![7u8; MAX_SOCKET_BUF + 100]).unwrap();
        let gdt = crate::loader::constants::SYSTEM_AREA_BASE;
        assert_eq!(loader.so_recv(h, gdt, 16, 0), SOCK_ERROR, "protected memory");
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_FAULT as u32);
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc((2 * MAX_SOCKET_BUF) as u32).unwrap();
        let got = loader.so_recv(h, buf, (2 * MAX_SOCKET_BUF) as u32, 0);
        assert_eq!(got as usize, MAX_SOCKET_BUF, "one receive is capped");
        assert_eq!(loader.guest_read::<u8>(buf + got - 1), Some(7));
        assert_eq!(loader.guest_read::<u8>(buf + got), Some(0), "nothing past what was received");
        let mut from = [0u8; 16];
        assert_eq!(loader.so_recvfrom(h, buf, 1000, 0, 0, 0), 100, "the rest, by recvfrom");
        from[0] = loader.guest_read::<u8>(buf.wrapping_add(99)).unwrap();
        assert_eq!(from[0], 7);
        loader.so_close(h);
    }

    #[test]
    fn fd_lists_follow_the_os2_tcpip_layout() {
        use super::{read_fd_list, write_fd_list, OS2_FD_SET_BYTES, OS2_FD_SETSIZE};
        let set = write_fd_list(&[0xA000, 0xA003, 7]);
        assert_eq!(set.len(), OS2_FD_SET_BYTES);
        assert_eq!(&set[..8], &[3, 0, 0, 0, 0x00, 0xA0, 0, 0], "count, padding, first socket");
        assert_eq!(read_fd_list(&set), Some(vec![0xA000, 0xA003, 7]));
        assert_eq!(read_fd_list(&write_fd_list(&[])), Some(vec![]));
        let mut too_many = write_fd_list(&[]);
        too_many[0] = OS2_FD_SETSIZE as u8 + 1;
        assert_eq!(read_fd_list(&too_many), None);
        let full: Vec<u32> = (0..80).collect();
        assert_eq!(read_fd_list(&write_fd_list(&full)).map(|v| v.len()), Some(OS2_FD_SETSIZE));
        assert_eq!(read_fd_list(&[1]), None, "short buffer");
    }

    /// so_cancel (TCP/IP Programming Reference): a socket's next wait
    /// (a blocking recv, a select holding it) ends with SOCEINTR once, then
    /// waits again; an unknown socket is SOCENOTSOCK. The process's socket
    /// list: removed once, added back; another number is not on it.
    #[test]
    fn so_cancel_ends_the_next_wait_once_and_sockets_are_listed() {
        use std::net::{TcpListener, TcpStream};
        use std::os::unix::io::IntoRawFd;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let loader = Loader::new_mock();
        let s = loader.shared.socket_mgr.lock_or_recover().alloc(client.into_raw_fd()).unwrap();
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(16).unwrap();
        assert_eq!(loader.so_cancel(s), 0);
        assert_eq!(loader.so_recv(s, buf, 4, 0), SOCK_ERROR, "the blocked recv ends");
        assert_eq!(loader.so_sock_errno(), super::SOCBASEERR + super::SOCE_INTR as u32);
        // The mark is gone: os2_select waits its timeout and finds nothing.
        loader.guest_write::<u32>(buf, s).unwrap();
        assert_eq!(loader.so_os2_select(buf, 1, 0, 0, 0), 0);
        assert_eq!(loader.so_cancel(s), 0);
        assert_eq!(loader.so_os2_select(buf, 1, 0, 0, 1000), SOCK_ERROR, "select holding it ends");
        assert_eq!(loader.so_sock_errno(), super::SOCBASEERR + super::SOCE_INTR as u32);
        assert_eq!(loader.so_cancel(0x1234), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), super::SOCBASEERR + super::SOCE_NOTSOCK as u32);
        assert_eq!((loader.so_set_listed(s, true), loader.so_set_listed(s, true)), (1, 0), "removed once");
        assert_eq!((loader.so_set_listed(s, false), loader.so_set_listed(0x1234, false)), (1, 0));
        // A closed socket takes its mark with it.
        assert_eq!(loader.so_cancel(s), 0);
        assert_eq!(loader.so_close(s), 0);
        assert!(loader.shared.socket_mgr.lock_or_recover().cancelled.is_empty());
    }

    /// os2_select() takes one array of read, write and exception socket
    /// numbers, sets those not ready to -1 when one is, leaves the array as
    /// it was on a timeout, and refuses bad counts, timeouts and numbers
    /// (TCP/IP Programming Reference, ADR-0173).
    #[test]
    fn os2_select_marks_sockets_not_ready() {
        use std::net::{TcpListener, TcpStream};
        use std::os::unix::io::IntoRawFd;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let idle = TcpListener::bind("127.0.0.1:0").unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let loader = Loader::new_mock();
        let srv = loader.shared.socket_mgr.lock_or_recover().alloc(listener.into_raw_fd()).unwrap();
        let quiet = loader.shared.socket_mgr.lock_or_recover().alloc(idle.into_raw_fd()).unwrap();
        let s = loader.shared.mem_mgr.lock_or_recover().alloc(16).unwrap();
        let put = |v: &[u32]| for (i, &n) in v.iter().enumerate() { loader.guest_write::<u32>(s + 4 * i as u32, n).unwrap(); };
        let get = |n: u32| (0..n).map(|i| loader.guest_read::<i32>(s + 4 * i).unwrap()).collect::<Vec<_>>();

        // Two to read: only the one with a connection stays.
        put(&[quiet, srv]);
        assert_eq!(loader.so_os2_select(s, 2, 0, 0, 2000), 1);
        assert_eq!(get(2), vec![-1, srv as i32]);

        // A timeout leaves the array as it was.
        put(&[quiet]);
        assert_eq!(loader.so_os2_select(s, 1, 0, 0, 0), 0);
        assert_eq!(get(1), vec![quiet as i32]);

        // The write list follows the read list: a listening socket is never
        // writable, so the read one alone is ready.
        put(&[srv, quiet]);
        assert_eq!(loader.so_os2_select(s, 1, 1, 0, 1000), 1);
        assert_eq!(get(2), vec![srv as i32, -1]);

        // No sockets: a wait for the timeout alone, even with a NULL array.
        assert_eq!(loader.so_os2_select(0, 0, 0, 0, 0), 0);

        // A -1 from an earlier call is no socket; bad counts and timeouts.
        put(&[u32::MAX]);
        assert_eq!(loader.so_os2_select(s, 1, 0, 0, 0), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), super::SOCBASEERR + super::SOCE_NOTSOCK as u32);
        assert_eq!(loader.so_os2_select(s, u32::MAX, 0, 0, 0), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), super::SOCBASEERR + super::SOCE_INVAL as u32);
        put(&[srv]);
        assert_eq!(loader.so_os2_select(s, 1, 0, 0, -2i32 as u32), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), super::SOCBASEERR + super::SOCE_INVAL as u32);
        assert_eq!(loader.so_os2_select(0, 1, 0, 0, 0), SOCK_ERROR, "a NULL array with a count");
        assert_eq!(loader.so_sock_errno(), super::SOCBASEERR + super::SOCE_FAULT as u32);
    }

    #[test]
    fn os2_select_total_bounds_the_counts() {
        use super::{os2_select_total, OS2_SELECT_MAX};
        assert_eq!(os2_select_total([1, 2, 3]), Some(6));
        assert_eq!(os2_select_total([OS2_SELECT_MAX as i32, 0, 0]), Some(OS2_SELECT_MAX));
        assert_eq!(os2_select_total([OS2_SELECT_MAX as i32, 1, 0]), None);
        assert_eq!(os2_select_total([0, -1, 0]), None);
        assert_eq!(os2_select_total([i32::MAX, i32::MAX, i32::MAX]), None);
    }

    /// select() reports a listening socket with a waiting connection (it used
    /// to read a bit mask, which no socket numbered from 0xA000 fitted),
    /// keeps only ready sockets, and rejects a number that is no socket.
    #[test]
    fn select_reports_ready_sockets_by_number() {
        use super::{read_fd_list, write_fd_list, OS2_FD_SET_BYTES};
        use std::net::{TcpListener, TcpStream};
        use std::os::unix::io::IntoRawFd;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let idle = TcpListener::bind("127.0.0.1:0").unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let loader = Loader::new_mock();
        let srv = loader.shared.socket_mgr.lock_or_recover().alloc(listener.into_raw_fd()).unwrap();
        let quiet = loader.shared.socket_mgr.lock_or_recover().alloc(idle.into_raw_fd()).unwrap();
        assert_eq!((srv, quiet), (1, 2), "numbered from 1 (ADR-0183)");
        let buf = loader.shared.mem_mgr.lock_or_recover().alloc(2 * OS2_FD_SET_BYTES as u32 + 8).unwrap();
        let (rfds, tv) = (buf, buf + 2 * OS2_FD_SET_BYTES as u32);
        loader.guest_write::<i32>(tv, 2).unwrap();
        loader.guest_write::<i32>(tv.wrapping_add(4), 0).unwrap();
        loader.guest_write_bytes(rfds, &write_fd_list(&[quiet, srv])).unwrap();
        assert_eq!(loader.so_select(0, rfds, 0, 0, tv), 1);
        let ready = read_fd_list(&loader.guest_read_bytes(rfds, OS2_FD_SET_BYTES).unwrap());
        assert_eq!(ready, Some(vec![srv]), "only the socket with a connection");

        // Timeout: nothing ready, the set comes back empty.
        loader.guest_write::<i32>(tv, 0).unwrap();
        loader.guest_write_bytes(rfds, &write_fd_list(&[quiet])).unwrap();
        assert_eq!(loader.so_select(0, rfds, 0, 0, tv), 0);
        assert_eq!(read_fd_list(&loader.guest_read_bytes(rfds, OS2_FD_SET_BYTES).unwrap()), Some(vec![]));

        // A number that is no socket, a bad count, a bad timeout.
        loader.guest_write_bytes(rfds, &write_fd_list(&[0x1234])).unwrap();
        assert_eq!(loader.so_select(0, rfds, 0, 0, tv), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), super::SOCBASEERR + super::SOCE_NOTSOCK as u32);
        loader.guest_write::<u16>(rfds, 65).unwrap();
        assert_eq!(loader.so_select(0, rfds, 0, 0, tv), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), super::SOCBASEERR + super::SOCE_INVAL as u32);
        loader.guest_write_bytes(rfds, &write_fd_list(&[srv])).unwrap();
        loader.guest_write::<i32>(tv.wrapping_add(4), 1_000_000).unwrap();
        assert_eq!(loader.so_select(0, rfds, 0, 0, tv), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), super::SOCBASEERR + super::SOCE_INVAL as u32);
        loader.so_close(srv);
        loader.so_close(quiet);
    }

    #[test]
    fn os2_socket_options_map_to_linux() {
        use super::{linux_sockopt, OS2_SOL_SOCKET, OS2_SO_REUSEADDR, OS2_SO_TYPE,
                    OS2_IPPROTO_TCP, OS2_TCP_NODELAY};
        assert_eq!(linux_sockopt(OS2_SOL_SOCKET, OS2_SO_REUSEADDR),
                   Some((libc::SOL_SOCKET, libc::SO_REUSEADDR)));
        assert_eq!(linux_sockopt(OS2_SOL_SOCKET, OS2_SO_TYPE),
                   Some((libc::SOL_SOCKET, libc::SO_TYPE)));
        assert_eq!(linux_sockopt(OS2_IPPROTO_TCP, OS2_TCP_NODELAY),
                   Some((libc::IPPROTO_TCP, libc::TCP_NODELAY)));
        // Linux's own numbers are not OS/2's: SOL_SOCKET 1 is no OS/2 level.
        assert_eq!(linux_sockopt(libc::SOL_SOCKET as u32, libc::SO_REUSEADDR as u32), None);
        // SO_SNDTIMEO (0x1005) takes a timeval of a different size: refused.
        assert_eq!(linux_sockopt(OS2_SOL_SOCKET, 0x1005), None);
    }

    #[test]
    fn setsockopt_and_getsockopt_use_os2_numbers() {
        let loader = Loader::new_mock();
        let s = loader.so_socket(libc::AF_INET as u32, libc::SOCK_STREAM as u32, 0);
        assert_ne!(s, SOCK_ERROR);
        let (val, len) = (0x3000u32, 0x3100u32);
        loader.guest_write::<u32>(val, 1).unwrap();
        assert_eq!(loader.so_setsockopt(s, super::OS2_SOL_SOCKET, super::OS2_SO_REUSEADDR, val, 4), SOCK_SUCCESS);
        loader.guest_write::<u32>(len, 4).unwrap();
        assert_eq!(loader.so_getsockopt(s, super::OS2_SOL_SOCKET, super::OS2_SO_TYPE, val, len), SOCK_SUCCESS);
        assert_eq!(loader.guest_read::<u32>(val), Some(libc::SOCK_STREAM as u32));
        // An unsupported option and an oversized value fail without reaching the host.
        assert_eq!(loader.so_setsockopt(s, super::OS2_SOL_SOCKET, 0x2000, val, 8), SOCK_ERROR);
        assert_eq!(loader.so_setsockopt(s, super::OS2_SOL_SOCKET, super::OS2_SO_REUSEADDR, val, 4096), SOCK_ERROR);
        loader.so_close(s);
    }


    /// A blocking accept, recv and send give up with SOCEINTR when the
    /// thread is interrupted (a signal for thread 1, ADR-0035), instead of
    /// waiting in the host call; a non-blocking socket is left to the call.
    #[test]
    fn blocking_socket_calls_are_interrupted() {
        use crate::loader::interrupt::{begin_call, end_call};
        use crate::loader::threads::MAIN_TID;
        use crate::loader::constants::{SIG_SETFOCUS, XCPT_SIGNAL_INTR};
        let loader = Loader::new_mock();
        // A listening TCP socket on the loopback, nobody connecting.
        // SAFETY: plain socket calls on a descriptor created here.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
        assert!(fd >= 0);
        let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
        let len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        // SAFETY: `addr` is a sockaddr_in and lives for the call.
        assert_eq!(unsafe { libc::bind(fd, &addr as *const _ as *const libc::sockaddr, len) }, 0);
        // SAFETY: takes no pointer.
        assert_eq!(unsafe { libc::listen(fd, 1) }, 0);
        let h = loader.shared.socket_mgr.lock_or_recover().alloc(fd).unwrap();
        // A signal waits for thread 1, which is in a call.
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        loader.post_signal(XCPT_SIGNAL_INTR);
        begin_call(MAIN_TID, true);
        let start = std::time::Instant::now();
        assert_eq!(loader.so_accept(h, 0, 0), SOCK_ERROR);
        assert_eq!(sock_error(), SOCE_INTR);
        assert!(start.elapsed() < std::time::Duration::from_secs(2), "it did not hang in accept");
        end_call();
        // Non-blocking: accept fails at once with the call's own error.
        loader.socket_fd(h).unwrap().set_nonblocking(true);
        begin_call(MAIN_TID, true);
        assert_eq!(loader.so_accept(h, 0, 0), SOCK_ERROR);
        assert_ne!(sock_error(), SOCE_INTR, "not waited for");
        end_call();
    }

    /// A blocking send larger than the socket's free room sends what fits
    /// and returns that count when a signal stops it; with no room at all
    /// it fails with SOCEINTR.
    #[test]
    fn a_blocking_send_stops_at_a_signal() {
        use crate::loader::interrupt::{begin_call, end_call};
        use crate::loader::threads::MAIN_TID;
        use crate::loader::constants::{SIG_SETFOCUS, XCPT_SIGNAL_INTR};
        let loader = Loader::new_mock();
        let mut fds = [0i32; 2];
        // SAFETY: socketpair fills the two-element array.
        assert_eq!(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) }, 0);
        let h = loader.shared.socket_mgr.lock_or_recover().alloc(fds[0]).unwrap();
        loader.dos_set_signal_exception_focus(SIG_SETFOCUS, 0);
        loader.post_signal(XCPT_SIGNAL_INTR);
        begin_call(MAIN_TID, true);
        const BIG: u32 = 8 << 20;
        let start = std::time::Instant::now();
        let sent = loader.so_send(h, 0x0200_0000, BIG, 0);
        assert!(sent > 0 && sent < BIG, "what fitted: {sent}");
        assert_eq!(loader.so_send(h, 0x0200_0000, BIG, 0), SOCK_ERROR, "no room left");
        assert_eq!(sock_error(), SOCE_INTR);
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        end_call();
        // SAFETY: closing the peer created above.
        unsafe { libc::close(fds[1]) };
    }

    /// Code review 2026-12-04: `writev`'s send on a non-blocking socket
    /// with no room fails with SOCEWOULDBLOCK at once, as `send` does.
    #[test]
    fn a_non_blocking_writev_send_does_not_wait() {
        let loader = Loader::new_mock();
        let mut fds = [0i32; 2];
        // SAFETY: socketpair fills the two-element array.
        assert_eq!(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) }, 0);
        let h = loader.shared.socket_mgr.lock_or_recover().alloc(fds[0]).unwrap();
        loader.socket_fd(h).unwrap().set_nonblocking(true);
        let chunk = vec![0u8; 64 * 1024];
        let start = std::time::Instant::now();
        let mut rc = 0;
        for _ in 0..1024 {
            rc = loader.socket_send_bytes(h, &chunk);
            if rc == SOCK_ERROR { break; }
        }
        assert_eq!(rc, SOCK_ERROR, "the buffer filled");
        assert_eq!(sock_error(), SOCE_WOULDBLOCK);
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "never waited");
        // SAFETY: closing the peer created above.
        unsafe { libc::close(fds[1]) };
    }

    /// ADR-0251, decision 6: a call longer than one host buffer goes whole
    /// when it waits, `MSG_DONTWAIT` does not wait, and a time limit is the
    /// program's own.
    #[test]
    fn long_calls_go_whole_and_dontwait_does_not_wait() {
        let loader = Loader::new_mock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let near = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let far = listener.accept().unwrap().0;
        let (a, b) = {
            let mut m = loader.shared.socket_mgr.lock_or_recover();
            (m.alloc(near.into_raw_fd()).unwrap(), m.alloc(far.into_raw_fd()).unwrap())
        };
        let errno = || loader.so_sock_errno() - SOCBASEERR;
        const LONG: u32 = 200_000;
        let mem = loader.shared.mem_mgr.lock_or_recover().alloc(2 * LONG).unwrap();
        let sent: Vec<u8> = (0..LONG).map(|i| (i / 7) as u8).collect();
        loader.guest_write_bytes(mem, &sent).unwrap();
        assert_eq!(loader.so_recv(b, mem + LONG, 4, super::super::sock_io::OS2_MSG_DONTWAIT), SOCK_ERROR);
        assert_eq!(errno(), SOCE_WOULDBLOCK as u32);
        let other = Loader { shared: Arc::clone(&loader.shared), ..Loader::new_mock() };
        let sender = std::thread::spawn(move || other.so_send(a, mem, LONG, 0));
        assert_eq!(loader.so_recv(b, mem + LONG, LONG, OS2_MSG_WAITALL), LONG);
        assert_eq!(sender.join().unwrap(), LONG);
        assert_eq!(loader.guest_read_bytes(mem + LONG, LONG as usize).unwrap(), sent);
        // SO_RCVTIMEO of 20 ms: read back as it was set, and it ends the wait.
        loader.guest_write_bytes(mem, &[0, 0, 0, 0, 0x20, 0x4E, 0, 0]).unwrap();
        assert_eq!(loader.so_setsockopt(b, OS2_SOL_SOCKET, OS2_SO_RCVTIMEO, mem, 8), 0);
        loader.guest_write::<u32>(mem + 0x20, 8).unwrap();
        assert_eq!(loader.so_getsockopt(b, OS2_SOL_SOCKET, OS2_SO_RCVTIMEO, mem + 0x10, mem + 0x20), 0);
        assert_eq!(loader.guest_read::<u32>(mem + 0x14), Some(20_000));
        assert_eq!(loader.so_recv(b, mem + LONG, 4, 0), SOCK_ERROR);
        assert_eq!(errno(), SOCE_WOULDBLOCK as u32);
        // A receive buffer past the end of memory.
        let end = loader.shared.guest_mem.region_end(mem).unwrap();
        assert_eq!(loader.so_recv(b, end - 2, 4, 0), SOCK_ERROR);
        assert_eq!(errno(), SOCE_FAULT as u32);
    }

    /// `accept`: an accepted socket has the listening one's modes; a socket
    /// that is no listener says so at once; no connection is lost when no
    /// number is free.
    #[test]
    fn accept_never_waits_in_vain() {
        let loader = Loader::new_mock();
        let datagram = loader.so_socket(2, 2, 0);
        assert_eq!(loader.so_accept(datagram, 0, 0), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_OPNOTSUPP as u32);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let s = loader.shared.socket_mgr.lock_or_recover().alloc(listener.into_raw_fd()).unwrap();
        loader.socket_fd(s).unwrap().set_nonblocking(true);
        assert_eq!(loader.so_accept(s, 0, 0), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_WOULDBLOCK as u32);
        let _peer = std::net::TcpStream::connect(addr).unwrap();
        // The table full: the connection waits on.
        let filler = Arc::new(Sock::new(std::fs::File::open("/dev/null").unwrap().into(), Modes::default()));
        let taken: Vec<u32> = {
            let mut m = loader.shared.socket_mgr.lock_or_recover();
            let free: Vec<u32> = (FIRST_SOCKET..MAXSOCKETS).filter(|h| m.lookup(*h).is_none()).collect();
            for &h in &free { m.sockets.insert(h, filler.clone()); }
            free
        };
        assert_eq!(loader.so_accept(s, 0, 0), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_MFILE as u32);
        loader.shared.socket_mgr.lock_or_recover().sockets.remove(&taken[0]);
        let new = loader.so_accept(s, 0, 0);
        assert_eq!(new, taken[0]);
        assert!(loader.socket_fd(new).unwrap().modes().nonblocking, "the same properties as s");
    }

    /// ADR-0251, decision 7: the errors the pages name, in the program's
    /// numbers.
    #[test]
    fn socket_errors_are_the_pages_and_the_programs_numbers() {
        let loader = Loader::new_mock();
        let fails = |rc: u32, soce: i32, what: &str| {
            assert_eq!(rc, SOCK_ERROR, "{what}");
            assert_eq!(loader.so_sock_errno(), SOCBASEERR + soce as u32, "{what}");
        };
        let (buf, name, len) = (0x3000u32, 0x3100u32, 0x3200u32);
        fails(loader.so_listen(77, 1), SOCE_NOTSOCK, "no such socket");
        fails(loader.so_close(77), SOCE_NOTSOCK, "close of none");
        fails(loader.so_socket(77, 1, 0), SOCE_PFNOSUPPORT, "an unknown protocol family");
        let s = loader.so_socket(2, 1, 0);
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_PFNOSUPPORT as u32, "a success leaves the error");
        fails(loader.so_send(s, buf, 4, 0), SOCE_NOTCONN, "send, never connected");
        fails(loader.so_recv(s, buf, 4, 0), SOCE_NOTCONN, "recv, never connected");
        // A refused connection, by SO_ERROR: 10061, and then nothing.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let sin = |port: u16| [&[2u8, 0][..], &port.to_be_bytes(), &[127, 0, 0, 1], &[0; 8]].concat();
        loader.guest_write_bytes(name, &sin(port)).unwrap();
        loader.socket_fd(s).unwrap().set_nonblocking(true);
        fails(loader.so_connect(s, name, 16), SOCE_INPROGRESS, "a connect that does not wait");
        for _ in 0..200 {
            let mut p = libc::pollfd { fd: loader.socket_fd(s).unwrap().as_raw_fd(), events: libc::POLLOUT, revents: 0 };
            // SAFETY: one live pollfd.
            if unsafe { libc::poll(&mut p, 1, 50) } > 0 { break; }
        }
        loader.guest_write::<u32>(len, 4).unwrap();
        assert_eq!(loader.so_getsockopt(s, OS2_SOL_SOCKET, OS2_SO_ERROR, 0xFFFF_0000, len), SOCK_ERROR);
        assert_eq!(loader.so_getsockopt(s, OS2_SOL_SOCKET, OS2_SO_ERROR, buf, len), 0, "a bad address took nothing");
        assert_eq!(loader.guest_read::<u32>(buf), Some(SOCBASEERR + SOCE_CONNREFUSED as u32));
        assert_eq!(loader.so_getsockopt(s, OS2_SOL_SOCKET, OS2_SO_ERROR, buf, len), 0);
        assert_eq!(loader.guest_read::<u32>(buf), Some(0), "once");
        // A listening socket connects nowhere.
        let l = loader.so_socket(2, 1, 0);
        assert_eq!(loader.so_listen(l, 1), 0);
        fails(loader.so_connect(l, name, 16), SOCE_OPNOTSUPP, "connect of a listener");
        // A datagram socket with a peer takes no other address.
        let d = loader.so_socket(2, 2, 0);
        fails(loader.so_send(d, buf, 4, 0), SOCE_DESTADDRREQ, "no address");
        assert_eq!(loader.so_sendto(d, buf, 4, 0, name, 16), 4);
        assert_eq!(loader.so_connect(d, name, 16), 0);
        fails(loader.so_sendto(d, buf, 4, 0, name, 16), SOCE_ISCONN, "an address and a peer");
        // A WE program has errno.h's numbers.
        loader.shared.we_program.store(true, Ordering::Relaxed);
        assert_eq!(loader.so_listen(77, 1), SOCK_ERROR);
        assert_eq!(sock_error(), SOCE_BADF);
        assert_eq!(loader.so_socket(77, 1, 0), SOCK_ERROR);
        assert_eq!(sock_error(), SOCE_AFNOSUPPORT);
    }

    // ── Only Internet sockets reach the host ─────────────────────────────

    #[test]
    fn only_internet_sockets_and_addresses_are_allowed() {
        assert_eq!(check_socket_kind(2, 1), Ok(libc::AF_INET));
        assert_eq!(check_socket_kind(2, 2), Ok(libc::AF_INET));
        assert_eq!(check_socket_kind(24, 1), Ok(libc::AF_INET6), "AF_INET6 (ADR-0181)");
        assert_eq!(check_socket_kind(1, 1), Err(SOCE_AFNOSUPPORT), "AF_UNIX");
        assert_eq!(check_socket_kind(16, 3), Err(SOCE_AFNOSUPPORT), "AF_NETLINK");
        assert_eq!(check_socket_kind(10, 1), Err(SOCE_AFNOSUPPORT), "Linux's AF_INET6 number is not the guest's");
        assert_eq!(check_socket_kind(2, 1 | 0x800), Err(SOCE_SOCKTNOSUPPORT), "Linux flag bits");
    }

    #[test]
    fn a_guest_cannot_open_or_reach_a_unix_socket() {
        let loader = Loader::new_mock();
        assert_eq!(loader.so_socket(1, 1, 0), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_PFNOSUPPORT as u32);
        // An Internet socket connecting to a sockaddr_un is refused before
        // the host sees it.
        let s = loader.so_socket(2, 1, 0);
        assert_ne!(s, SOCK_ERROR);
        let mut sun = vec![1u8, 0];
        sun.extend_from_slice(b"/run/user/1000/bus\0");
        sun.resize(110, 0);
        loader.guest_write_bytes(0x9000, &sun).unwrap();
        assert_eq!(loader.so_connect(s, 0x9000, sun.len() as u32), SOCK_ERROR);
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_AFNOSUPPORT as u32);
        assert_eq!(loader.so_bind(s, 0x9000, sun.len() as u32), SOCK_ERROR);
        loader.guest_write_bytes(0x9400, &[2, 0, 0, 80, 127, 0, 0, 1]).unwrap();
        assert_eq!(loader.so_connect(s, 0x9400, 8), SOCK_ERROR, "shorter than a sockaddr_in");
        assert_eq!(loader.so_sock_errno(), SOCBASEERR + SOCE_INVAL as u32);
        loader.so_close(s);
    }
}
