// SPDX-License-Identifier: GPL-3.0-or-later
//
// TCPIP32 — TCP/IP 4.21's socket module (ADR-0182).
//
// Open Watcom's `tcpip32.lib` (its only OS/2 socket import library) and
// LIBCx import TCPIP32.DLL. Its ordinals are TCP/IP 4.0's (ADR-0173):
// the socket calls at SO32DLL's numbers, the utility routines at
// TCP32DLL's plus 100, and 4.21's additions from 200. `CALLS` names, for
// each ordinal Warpine serves, the SO32DLL / TCP32DLL entry that serves
// the same call (`api_registry::find` follows it), or `Own` for the few
// with no 4.0 counterpart, whose entries are in the registry under
// TCPIP32. One socket table, one `sock_errno`, one resolver: a socket made
// through one module works through the other.
//
// TCPIP32's structures are BSD 4.4's (Open Watcom's headers), so a call it
// shares sets the process's sockaddr layout to BSD 4.4 (`sockaddr.rs`,
// ADR-0181) before it runs ([`Loader::tcpip32_enter`]).

use super::constants::{SO32DLL_BASE, TCP32DLL_BASE, TCPIP32_BASE, OS2IM_BASE};
use super::inet_names::{self, NetError};
use super::mutex_ext::MutexExt;
use super::sock_errors::{host_error, set_host_error, set_sock_error};
use super::config_sys_parse::MAX_THREADS;
use super::tcpip::{read_fd_list, OS2_FD_SET_BYTES, SOCBASEERR, SOCK_ERROR, SOCE_AFNOSUPPORT, SOCE_BADF,
                   SOCE_FAULT, SOCE_INVAL, SOCE_MFILE, SOCE_MSGSIZE, SOCE_NOTSOCK, SOCE_OPNOTSUPP,
                   SOCE_PROTONOSUPPORT, SOCE_SOCKTNOSUPPORT};
use super::Loader;
use log::debug;
use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::{FromRawFd, OwnedFd};

/// Which entry serves a TCPIP32 ordinal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Serve {
    /// SO32DLL's entry of this ordinal.
    So(u32),
    /// TCP32DLL's entry of this ordinal.
    Tcp(u32),
    /// TCPIP32's own registry entry.
    Own,
}

/// A TCPIP32 export: its ordinal, its name in `tcpip32.lib`, the name of
/// its `targets/os2api.def` row (`tcpip32_<name>`: the def maps each name
/// to one module, and SO32DLL's own names stay the SDK's), and what serves it.
pub struct Call {
    pub ordinal: u32,
    pub name: &'static str,
    pub def_name: &'static str,
    pub serve: Serve,
}

const fn c(ordinal: u32, name: &'static str, def_name: &'static str, serve: Serve) -> Call {
    Call { ordinal, name, def_name, serve }
}

use Serve::{Own, So, Tcp};

/// TCPIP32's exports that Warpine serves, by ordinal (Open Watcom's
/// `tcpip32.lib`, agreeing with bitwiseworks libc's `socket.imp`). Left
/// out (ADR-0182): `soabort` 19, `cleanupsockets` 29, `getinetversion` 31,
/// `mktime` 33, `winsockcleanupsockets` 38, `gettimeofday` 102, the data
/// exports `h_errno` 142 and `_res` 143, `rexec` 145, SOCKS's
/// 156–161, `conv_sockaddr_parms` 202, `sysctl` 207, BIND 4.9's internals
/// 211–244, and the kernel's 300–302.
pub const CALLS: &[Call] = &[
    c(1, "accept", "tcpip32_accept", So(1)),
    c(2, "bind", "tcpip32_bind", So(2)),
    c(3, "connect", "tcpip32_connect", So(3)),
    c(4, "gethostid", "tcpip32_gethostid", So(4)),
    c(5, "getpeername", "tcpip32_getpeername", So(5)),
    c(6, "getsockname", "tcpip32_getsockname", So(6)),
    c(7, "getsockopt", "tcpip32_getsockopt", So(7)),
    c(8, "ioctl", "tcpip32_ioctl", So(8)),
    c(9, "listen", "tcpip32_listen", So(9)),
    c(10, "recv", "tcpip32_recv", So(10)),
    c(11, "recvfrom", "tcpip32_recvfrom", So(11)),
    c(12, "os2_select", "tcpip32_os2_select", So(12)),
    c(13, "send", "tcpip32_send", So(13)),
    c(14, "sendto", "tcpip32_sendto", So(14)),
    c(15, "setsockopt", "tcpip32_setsockopt", So(15)),
    c(16, "socket", "tcpip32_socket", So(16)),
    c(17, "soclose", "tcpip32_soclose", So(17)),
    c(18, "so_cancel", "tcpip32_so_cancel", So(18)),
    c(20, "sock_errno", "tcpip32_sock_errno", So(20)),
    c(21, "recvmsg", "tcpip32_recvmsg", So(21)),
    c(22, "sendmsg", "tcpip32_sendmsg", So(22)),
    c(23, "readv", "tcpip32_readv", So(23)),
    c(24, "writev", "tcpip32_writev", So(24)),
    c(25, "shutdown", "tcpip32_shutdown", So(25)),
    c(26, "sock_init", "tcpip32_sock_init", So(26)),
    c(27, "addsockettolist", "tcpip32_addsockettolist", So(27)),
    c(28, "removesocketfromlist", "tcpip32_removesocketfromlist", So(28)),
    c(30, "psock_errno", "tcpip32_psock_errno", So(30)),
    // `select` on the count-and-array `fd_set`, as Open Watcom's headers
    // and IBM's TCP/IP 4.21 reference have it (libc names 32 `bsdselect`;
    // ADR-0182 point 4 and addendum).
    c(32, "select", "tcpip32_select", So(100)),
    c(35, "set_errno", "tcpip32_set_errno", Own),
    c(103, "lswap", "tcpip32_lswap", Tcp(3)),
    c(104, "bswap", "tcpip32_bswap", Tcp(4)),
    c(105, "inet_addr", "tcpip32_inet_addr", Tcp(5)),
    c(106, "inet_lnaof", "tcpip32_inet_lnaof", Tcp(6)),
    c(107, "inet_netof", "tcpip32_inet_netof", Tcp(7)),
    c(108, "inet_makeaddr", "tcpip32_inet_makeaddr", Tcp(8)),
    c(109, "inet_network", "tcpip32_inet_network", Tcp(9)),
    c(110, "inet_ntoa", "tcpip32_inet_ntoa", Tcp(10)),
    c(111, "gethostbyname", "tcpip32_gethostbyname", Tcp(11)),
    c(112, "gethostbyaddr", "tcpip32_gethostbyaddr", Tcp(12)),
    c(113, "getnetbyname", "tcpip32_getnetbyname", Tcp(13)),
    c(114, "getnetbyaddr", "tcpip32_getnetbyaddr", Tcp(14)),
    c(115, "setnetent", "tcpip32_setnetent", Tcp(15)),
    c(116, "endnetent", "tcpip32_endnetent", Tcp(16)),
    c(117, "getnetent", "tcpip32_getnetent", Tcp(17)),
    c(118, "setprotoent", "tcpip32_setprotoent", Tcp(18)),
    c(119, "endprotoent", "tcpip32_endprotoent", Tcp(19)),
    c(120, "getprotoent", "tcpip32_getprotoent", Tcp(20)),
    c(121, "getprotobyname", "tcpip32_getprotobyname", Tcp(21)),
    c(122, "getprotobynumber", "tcpip32_getprotobynumber", Tcp(22)),
    c(123, "getservbyport", "tcpip32_getservbyport", Tcp(23)),
    c(124, "getservbyname", "tcpip32_getservbyname", Tcp(24)),
    c(125, "setservent", "tcpip32_setservent", Tcp(25)),
    c(126, "endservent", "tcpip32_endservent", Tcp(26)),
    c(127, "getservent", "tcpip32_getservent", Tcp(27)),
    c(128, "sethostent", "tcpip32_sethostent", Tcp(28)),
    c(129, "endhostent", "tcpip32_endhostent", Tcp(29)),
    c(130, "gethostent", "tcpip32_gethostent", Tcp(30)),
    c(131, "__dn_expand", "tcpip32_dn_expand", Tcp(31)),
    c(132, "__dn_comp", "tcpip32_dn_comp", Tcp(32)),
    c(133, "__dn_skipname", "tcpip32_dn_skipname", Tcp(33)),
    c(134, "dn_find", "tcpip32_dn_find", Tcp(34)),
    c(135, "_getshort", "tcpip32_getshort", Tcp(35)),
    c(136, "_getlong", "tcpip32_getlong", Tcp(36)),
    c(137, "__putshort", "tcpip32_putshort", Tcp(37)),
    c(138, "__putlong", "tcpip32_putlong", Tcp(38)),
    c(139, "__res_init", "tcpip32_res_init", Tcp(39)),
    c(140, "__res_mkquery", "tcpip32_res_mkquery", Tcp(40)),
    c(141, "__res_send", "tcpip32_res_send", Tcp(41)),
    c(144, "gethostname", "tcpip32_gethostname", Tcp(44)),
    // Not TCP32DLL's 51, which gives the number: this gives its place
    // (Open Watcom's <netdb.h>: `h_errno` is `(*tcp_h_errno1())`).
    c(151, "tcp_h_errno1", "tcpip32_tcp_h_errno1", Own),
    c(152, "__res_search", "tcpip32_res_search", Tcp(52)),
    c(153, "__res_query", "tcpip32_res_query", Tcp(53)),
    c(154, "__res_querydomain", "tcpip32_res_querydomain", Tcp(54)),
    c(200, "os2_ioctl", "tcpip32_os2_ioctl", Own),
    c(201, "__TCPFDIsSet", "tcpip32_TCPFDIsSet", Own),
    c(203, "htonl", "tcpip32_htonl", Tcp(100)),
    c(204, "ntohl", "tcpip32_ntohl", Tcp(102)),
    c(205, "htons", "tcpip32_htons", Tcp(101)),
    c(206, "ntohs", "tcpip32_ntohs", Tcp(103)),
    c(208, "herror", "tcpip32_herror", Own),
    c(209, "hstrerror", "tcpip32_hstrerror", Own),
    c(245, "gethostbyname2", "tcpip32_gethostbyname2", Own),
    c(246, "inet_aton", "tcpip32_inet_aton", Own),
    c(247, "inet_neta", "tcpip32_inet_neta", Own),
    c(248, "inet_net_ntop", "tcpip32_inet_net_ntop", Own),
    c(249, "inet_net_pton", "tcpip32_inet_net_pton", Own),
    c(250, "inet_pton", "tcpip32_inet_pton", Tcp(108)),
    c(251, "inet_ntop", "tcpip32_inet_ntop", Tcp(109)),
    c(252, "inet_nsap_addr", "tcpip32_inet_nsap_addr", Own),
    c(253, "inet_nsap_ntoa", "tcpip32_inet_nsap_ntoa", Own),
    c(254, "socketpair", "tcpip32_socketpair", Own),
    c(255, "sock_strerror", "tcpip32_sock_strerror", Own),
    c(256, "accept_and_recv", "tcpip32_accept_and_recv", Own),
    c(257, "send_file", "tcpip32_send_file", Own),
];

// ── Step 3's calls (ADR-0182): their texts and records ───────────────────────

/// The guest's `AF_UNIX` (`AF_LOCAL`), `AF_INET` and `AF_INET6`.
const AF_UNIX: u32 = 1;
const AF_INET: u32 = 2;
const AF_INET6: u32 = super::netdb_records::AF_INET6;

/// `NETDB_INTERNAL` (<netdb.h>: -1), the `h_errno` of a family
/// `gethostbyname2` does not know.
const NETDB_INTERNAL: u32 = u32::MAX;

/// BIND's `errno`s the conversions set, as the socket error they become:
/// `ENOENT` keeps its number (2), as the low ones do (`errno_to_soce`).
const SOCE_NOENT: i32 = 2;

/// `send_file`'s `flags`: Open Watcom's `MSG_CLOSE` (sys/socket.h), the
/// value IBM's example passes (`SF_CLOSE`, closing the socket after the
/// data went).
const MSG_CLOSE: u32 = 0x800;

/// `struct sf_parms` (sys/socket.h): `header_data`, `header_length`,
/// `file_handle`, `file_size`, `file_offset`, `file_bytes`,
/// `trailer_data`, `trailer_length`, `bytes_sent`, each 4 bytes.
const SF_PARMS_LEN: usize = 36;
const SF_HEADER_DATA: usize = 0;
const SF_HEADER_LENGTH: usize = 4;
const SF_FILE_HANDLE: usize = 8;
const SF_FILE_SIZE: usize = 12;
const SF_FILE_OFFSET: usize = 16;
const SF_FILE_BYTES: usize = 20;
const SF_TRAILER_DATA: usize = 24;
const SF_TRAILER_LENGTH: usize = 28;
const SF_BYTES_SENT: usize = 32;
/// `file_bytes` of -1: the file from `file_offset` to its end (AIX's
/// `send_file`, whose interface IBM's is; unverified for OS/2).
const SF_TO_END: u32 = u32::MAX;
/// How much of a header, a file or a trailer `send_file` reads at once.
const SEND_FILE_CHUNK: usize = 64 * 1024;
/// `send_file`'s results: done, and stopped by a signal part way.
const SEND_FILE_DONE: u32 = 0;
const SEND_FILE_INTERRUPTED: u32 = 1;

/// `os2_ioctl`'s `SIOSTATAT` (sys/ioctlos2.h: `_IOR('n', 49, …)`), matched
/// by its group and number, as `ioctl`'s commands are.
const SIOSTAT_GROUP: u32 = b'n' as u32;
const SIOSTATAT_NUMBER: u32 = 49;
/// The other tables it gives (round eight C6): `SIOSTATRT` 45,
/// `SIOSTATIF` 48, `SIOSTATARP` 50, `SIOSTATIF42` 51. `SIOSTATSO` (44,
/// `sostats`: 13 shorts a socket) is not served: no public source says
/// what the 13 hold.
const SIOSTATRT_NUMBER: u32 = 45;
const SIOSTATIF_NUMBER: u32 = 48;
const SIOSTATARP_NUMBER: u32 = 50;
const SIOSTATIF42_NUMBER: u32 = 51;
/// `struct statatreq` (net/if.h, packed): `addr`, `interface` (a short),
/// `mask`, `broadcast`; the buffer starts with a 2-byte count.
const STATATREQ_LEN: usize = 14;
const STATAT_COUNT_LEN: usize = 2;

/// The longest text `sock_strerror` and `hstrerror` give, with its NUL.
const ERROR_TEXT_BUF: u32 = 64;
/// `inet_nsap_ntoa`'s text at its longest: `0x`, two digits a byte, a dot
/// every second byte, the NUL.
const NSAP_TEXT_BUF: u32 = (2 + inet_names::MAX_NSAP * 2 + inet_names::MAX_NSAP / 2 + 1) as u32;

/// A place for the `h_errno` of each thread that runs, an `int`.
const H_ERRNO_LEN: u32 = 4;
const H_ERRNO_PLACES: u32 = MAX_THREADS + 1;

/// Which threads have a place for their `h_errno`, and where. A thread's
/// number is never used again, so the places are not by it: an ended
/// thread's place is the next one's.
#[derive(Default)]
pub struct HErrnoPlaces {
    block: Option<u32>,
    /// A thread's place in the block.
    of: BTreeMap<u32, u32>,
}

impl HErrnoPlaces {
    /// Thread `tid`'s place, when it has one.
    fn get(&self, tid: u32) -> Option<u32> {
        let place = self.of.get(&tid)?;
        Some(self.block? + place * H_ERRNO_LEN)
    }

    /// Give thread `tid` the first place that is free; `None` without one.
    fn give(&mut self, tid: u32) -> Option<u32> {
        let taken: BTreeSet<u32> = self.of.values().copied().collect();
        let free = (0..H_ERRNO_PLACES).find(|n| !taken.contains(n))?;
        self.of.insert(tid, free);
        self.get(tid)
    }

    /// Thread `tid` ended.
    pub fn thread_ended(&mut self, tid: u32) { self.of.remove(&tid); }
}

/// The calls SO32DLL's entries serve that give or take a socket address:
/// `accept`, `bind`, `connect`, `getpeername`, `getsockname`, `ioctl`,
/// `recvfrom`, `sendto`, `recvmsg`, `sendmsg`.
const ADDRESS_CALLS: [u32; 10] = [1, 2, 3, 5, 6, 8, 11, 14, 21, 22];

/// The text of socket error `code` (`SOCBASEERR` plus BSD's number, or
/// BSD's own): 4.4BSD's `sys_errlist` wording for the numbers OS/2's
/// <nerrno.h> defines (FreeBSD's lib/libc/gen/errlst.c, BSD licence),
/// "Unknown error: N" for the others.
pub fn socket_error_text(code: u32) -> String {
    let bsd = if code >= SOCBASEERR { code - SOCBASEERR } else { code };
    let text = match bsd {
        0 => "No error",
        1 => "Operation not permitted",
        2 => "No such file or directory",
        3 => "No such process",
        4 => "Interrupted system call",
        5 => "Input/output error",
        6 => "Device not configured",
        7 => "Argument list too long",
        8 => "Exec format error",
        9 => "Bad file descriptor",
        10 => "No child processes",
        12 => "Cannot allocate memory",
        13 => "Permission denied",
        14 => "Bad address",
        16 => "Device busy",
        17 => "File exists",
        19 => "Operation not supported by device",
        20 => "Not a directory",
        21 => "Is a directory",
        22 => "Invalid argument",
        23 => "Too many open files in system",
        24 => "Too many open files",
        25 => "Inappropriate ioctl for device",
        27 => "File too large",
        28 => "No space left on device",
        29 => "Illegal seek",
        30 => "Read-only file system",
        32 => "Broken pipe",
        34 => "Result too large",
        35 => "Resource temporarily unavailable",
        36 => "Operation now in progress",
        37 => "Operation already in progress",
        38 => "Socket operation on non-socket",
        39 => "Destination address required",
        40 => "Message too long",
        41 => "Protocol wrong type for socket",
        42 => "Protocol not available",
        43 => "Protocol not supported",
        44 => "Socket type not supported",
        45 => "Operation not supported",
        46 => "Protocol family not supported",
        47 => "Address family not supported by protocol family",
        48 => "Address already in use",
        49 => "Can't assign requested address",
        50 => "Network is down",
        51 => "Network is unreachable",
        52 => "Network dropped connection on reset",
        53 => "Software caused connection abort",
        54 => "Connection reset by peer",
        55 => "No buffer space available",
        56 => "Socket is already connected",
        57 => "Socket is not connected",
        58 => "Can't send after socket shutdown",
        59 => "Too many references: can't splice",
        60 => "Operation timed out",
        61 => "Connection refused",
        62 => "Too many levels of symbolic links",
        63 => "File name too long",
        64 => "Host is down",
        65 => "No route to host",
        66 => "Directory not empty",
        n => return format!("Unknown error: {n}"),
    };
    text.to_string()
}

/// `hstrerror`'s text of resolver error `code` (BIND 4.9's `h_errlist`).
pub fn resolver_error_text(code: u32) -> &'static str {
    match code as i32 {
        n if n < 0 => "Resolver internal error",
        0 => "Resolver Error 0 (no error)",
        1 => "Unknown host",
        2 => "Host name lookup failure",
        3 => "Unknown server error",
        4 => "No address associated with name",
        _ => "Unknown resolver error",
    }
}

/// The socket error a BIND conversion's failure sets.
fn net_error_code(e: NetError) -> i32 {
    match e {
        NetError::NotANumber => SOCE_NOENT,
        NetError::TooLong => SOCE_MSGSIZE,
        NetError::BadWidth => SOCE_INVAL,
    }
}

/// `statatreq` records of `ifaces` (address, interface index, netmask,
/// broadcast) after their count, as many as `room` bytes hold.
pub fn statat_image(ifaces: &[(super::netif::Interface, u16)], room: usize) -> Option<Vec<u8>> {
    let fit = room.checked_sub(STATAT_COUNT_LEN)? / STATATREQ_LEN;
    let kept = &ifaces[..ifaces.len().min(fit).min(usize::from(u16::MAX))];
    let mut img = Vec::with_capacity(STATAT_COUNT_LEN + kept.len() * STATATREQ_LEN);
    img.extend_from_slice(&(kept.len() as u16).to_le_bytes());
    for (iface, index) in kept {
        img.extend_from_slice(&iface.addr);
        img.extend_from_slice(&index.to_le_bytes());
        img.extend_from_slice(&iface.netmask);
        img.extend_from_slice(&iface.broadcast.unwrap_or([0; 4]));
    }
    Some(img)
}

/// The export of a TCPIP32 ordinal (relative to its base).
pub fn call(ordinal: u32) -> Option<&'static Call> {
    CALLS.binary_search_by_key(&ordinal, |c| c.ordinal).ok().map(|i| &CALLS[i])
}

/// Whether a flat ordinal is TCPIP32's.
pub fn is_tcpip32(flat: u32) -> bool {
    (TCPIP32_BASE..OS2IM_BASE).contains(&flat)
}

/// The flat ordinal of the SO32DLL / TCP32DLL entry serving a TCPIP32
/// flat ordinal, or `None` for one TCPIP32 serves itself or not at all.
pub fn forwarded(flat: u32) -> Option<u32> {
    if !is_tcpip32(flat) {
        return None;
    }
    match call(flat - TCPIP32_BASE)?.serve {
        So(n) => Some(SO32DLL_BASE + n),
        Tcp(n) => Some(TCP32DLL_BASE + n),
        Own => None,
    }
}

/// The ordinal of a TCPIP32 export by name: `tcpip32.lib`'s name (in any
/// case, as SO32DLL's capitals are found) or its def name.
pub fn ordinal_by_name(name: &str) -> Option<u32> {
    CALLS.iter().find(|c| c.name.eq_ignore_ascii_case(name) || c.def_name == name).map(|c| c.ordinal)
}

/// A `send_file` under way: its structure's address, the bytes sent.
struct SendFile {
    parms: u32,
    sent: u32,
}

impl Loader {
    /// Before TCPIP32's call of flat ordinal `flat`: whose socket addresses
    /// the program has (ADR-0182). One that gives an address to a call TCPIP32 shares has
    /// BSD 4.4's; one that makes another of these calls has them unless it
    /// showed otherwise. What only TCPIP32 has, such as `inet_aton`, says
    /// nothing: a program with SO32DLL's calls and its addresses uses it too.
    pub(crate) fn tcpip32_enter(&self, flat: u32) {
        let ordinal = flat.wrapping_sub(TCPIP32_BASE);
        if call(ordinal).is_none_or(|c| c.serve == Serve::Own) { return; }
        let mut sockets = self.shared.socket_mgr.lock_or_recover();
        if ADDRESS_CALLS.contains(&ordinal) {
            sockets.layout = Some(super::sockaddr::Layout::Bsd44);
        } else {
            sockets.layout.get_or_insert(super::sockaddr::Layout::Bsd44);
        }
    }

    /// Where the calling thread's `h_errno` is, once it asked.
    fn h_errno_place(&self, vcpu_id: u32) -> Option<u32> {
        self.shared.socket_mgr.lock_or_recover().h_errno.get(super::threads::tid_of_vcpu(vcpu_id))
    }

    /// The calling thread's resolver error: what its place holds, which the
    /// program may have set, or the last look-up's.
    pub(crate) fn h_errno(&self, vcpu_id: u32) -> u32 {
        self.h_errno_place(vcpu_id).and_then(|at| self.guest_read(at)).unwrap_or_else(host_error)
    }

    /// After a socket or resolver call: a look-up that failed shows in the
    /// thread's place too, which the program may have kept the address of.
    pub(crate) fn tell_h_errno(&self, vcpu_id: u32) {
        let Some(code) = super::sock_errors::take_host_news() else { return };
        if let Some(at) = self.h_errno_place(vcpu_id) {
            // A best effort: the block is Warpine's own and stays.
            let _ = self.guest_write::<u32>(at, code);
        }
    }

    /// tcp_h_errno1 (TCPIP32 151): where the calling thread's `h_errno`
    /// is, the resolver's last error in it; 0 without memory.
    pub fn tcpip32_tcp_h_errno1(&self, vcpu_id: u32) -> u32 {
        if let Some(at) = self.h_errno_place(vcpu_id) { return at; }
        if self.net_buffer(|s| &mut s.h_errno.block, H_ERRNO_PLACES * H_ERRNO_LEN).is_none() { return 0; }
        let Some(at) = self.shared.socket_mgr.lock_or_recover().h_errno.give(super::threads::tid_of_vcpu(vcpu_id)) else { return 0 };
        if self.guest_write::<u32>(at, host_error()).is_none() { return 0; }
        at
    }

    /// set_errno (TCPIP32 35): sets the error `sock_errno` gives. It takes
    /// the number as `sock_errno` gives it (`SOCBASEERR` plus BSD's) or
    /// BSD's own; 0 clears it (Warpine's reading, unverified: no public
    /// description).
    pub fn tcpip32_set_errno(&self, code: u32) -> u32 {
        let bsd = if code >= SOCBASEERR { code - SOCBASEERR } else { code };
        debug!("set_errno({code})");
        super::sock_errors::store_sock_error(i32::try_from(bsd).unwrap_or(0));
        0
    }

    /// A text in the process's buffer `slot` (at most `size` bytes with
    /// its NUL, cut to fit), returned as its address; 0 without memory.
    fn tcpip32_text(&self, slot: fn(&mut super::tcpip::SocketManager) -> &mut Option<u32>, size: u32, text: &str) -> u32 {
        let Some(buf) = self.net_buffer(slot, size) else { return 0 };
        let mut bytes = text.as_bytes()[..text.len().min(size as usize - 1)].to_vec();
        bytes.push(0);
        if self.guest_write_bytes(buf, &bytes).is_none() { return 0; }
        buf
    }

    /// Record socket error `e` and return -1.
    fn tcpip32_fail(&self, e: i32) -> u32 {
        set_sock_error(e);
        SOCK_ERROR
    }

    /// sock_strerror (TCPIP32 255): the text of socket error `code`, in
    /// a buffer of the process's the next call overwrites.
    pub fn tcpip32_sock_strerror(&self, code: u32) -> u32 {
        self.tcpip32_text(|s| &mut s.strerror_addr, ERROR_TEXT_BUF, &socket_error_text(code))
    }

    /// hstrerror (TCPIP32 209): the text of resolver error `code`.
    pub fn tcpip32_hstrerror(&self, code: u32) -> u32 {
        self.tcpip32_text(|s| &mut s.hstrerror_addr, ERROR_TEXT_BUF, resolver_error_text(code))
    }

    /// herror (TCPIP32 208): `s: ` (when `s` is not NULL or empty) and the
    /// last resolver error's text on standard error.
    pub fn tcpip32_herror(&self, vcpu_id: u32, s: u32) -> u32 {
        let prefix = if s == 0 { String::new() } else { self.read_guest_string(s) };
        self.write_error_line(&prefix, resolver_error_text(self.h_errno(vcpu_id)));
        0
    }

    /// gethostbyname2 (TCPIP32 245): `gethostbyname` for `AF_INET`; for
    /// `AF_INET6` (24) a hostent of the name's IPv6 addresses from the
    /// host's resolver (`%ETC%\HOSTS` holds IPv4 ones only); any other
    /// family NULL, with `SOCEAFNOSUPPORT` and `NETDB_INTERNAL`.
    pub fn tcpip32_gethostbyname2(&self, name_ptr: u32, af: u32) -> u32 {
        match af {
            AF_INET => self.so_gethostbyname(name_ptr),
            AF_INET6 => self.gethostbyname6(name_ptr),
            _ => {
                set_sock_error(SOCE_AFNOSUPPORT);
                set_host_error(NETDB_INTERNAL);
                0
            }
        }
    }

    fn gethostbyname6(&self, name_ptr: u32) -> u32 {
        let hostname = self.read_guest_string(name_ptr);
        debug!("gethostbyname2(\"{hostname}\", AF_INET6)");
        let name = hostname.clone();
        let stop = || self.interrupted() || self.shutting_down();
        let found = super::resolver::interruptible(move || super::tcpip::host_lookup(&name, libc::AF_INET6, true), &stop);
        let failed = found.as_ref().map(|r| r.as_ref().err().copied());
        let found = found.and_then(Result::ok);
        let addrs: Vec<[u8; 16]> = found.as_ref().map(|(_, a)| a.iter().filter_map(|ip| match ip {
            std::net::IpAddr::V6(v6) => Some(v6.octets()),
            std::net::IpAddr::V4(_) => None,
        }).collect()).unwrap_or_default();
        if addrs.is_empty() {
            set_sock_error(super::tcpip::SOCE_HOSTUNREACH);
            set_host_error(super::tcpip_util::lookup_error(failed));
            return 0;
        }
        let official = found.and_then(|(c, _)| c).filter(|c| !c.is_empty()).unwrap_or_else(|| hostname.clone());
        let aliases: Vec<String> = if official.eq_ignore_ascii_case(&hostname) { Vec::new() } else { vec![hostname] };
        self.write_hostent6(&official, &aliases, &addrs)
    }

    /// inet_neta (TCPIP32 247): host-order network number `src` as text
    /// into `dst` (`size` bytes); `dst`, or NULL with `SOCEMSGSIZE`.
    pub fn tcpip32_inet_neta(&self, src: u32, dst: u32, size: u32) -> u32 {
        match inet_names::net_neta(src, size as usize) {
            Ok(text) => self.tcpip32_put_text(dst, &text),
            Err(e) => { self.tcpip32_fail(net_error_code(e)); 0 }
        }
    }

    /// `text` and its NUL at `dst`; `dst`, or NULL with `SOCEFAULT`.
    fn tcpip32_put_text(&self, dst: u32, text: &str) -> u32 {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        if dst == 0 || self.guest_write_bytes(dst, &bytes).is_none() {
            self.tcpip32_fail(SOCE_FAULT);
            return 0;
        }
        dst
    }

    /// inet_net_ntop (TCPIP32 248): the `bits`-bit network at `src` as
    /// text into `dst`; `AF_INET` (BIND 4.9's) or `AF_INET6` (BIND's later
    /// form: the address and `/bits`), else NULL with `SOCEAFNOSUPPORT`.
    pub fn tcpip32_inet_net_ntop(&self, af: u32, src: u32, bits: u32, dst: u32, size: u32) -> u32 {
        if af == AF_INET6 {
            // The octets the width covers, the rest zeros (round eight C6).
            let wanted = bits.min(128).div_ceil(8) as usize;
            let Some(bytes) = self.guest_read_buffer(src, wanted) else { self.tcpip32_fail(SOCE_FAULT); return 0 };
            let mut sixteen = [0u8; 16];
            sixteen[..wanted].copy_from_slice(&bytes[..wanted]);
            return match inet_names::net_ntop6(&sixteen, bits, size as usize) {
                Ok(text) => self.tcpip32_put_text(dst, &text),
                Err(e) => { self.tcpip32_fail(net_error_code(e)); 0 }
            };
        }
        if af != AF_INET { self.tcpip32_fail(SOCE_AFNOSUPPORT); return 0; }
        // Only the octets `bits` covers are read, as BIND does (code
        // review 2026-12-16: a 1-octet network at the end of memory).
        let wanted = bits.min(32).div_ceil(8) as usize;
        let Some(bytes) = self.guest_read_buffer(src, wanted) else { self.tcpip32_fail(SOCE_FAULT); return 0 };
        let mut four = [0u8; 4];
        four[..wanted].copy_from_slice(&bytes[..wanted]);
        match inet_names::net_ntop(&four, bits, size as usize) {
            Ok(text) => self.tcpip32_put_text(dst, &text),
            Err(e) => { self.tcpip32_fail(net_error_code(e)); 0 }
        }
    }

    /// inet_net_pton (TCPIP32 249): the network number text at `src` into
    /// `dst` (at most `size` octets); its width in bits, or -1 (`ENOENT`
    /// as 2, `SOCEMSGSIZE`, `SOCEAFNOSUPPORT`). `AF_INET6` takes an IPv6
    /// address and `/bits` (round eight C6).
    pub fn tcpip32_inet_net_pton(&self, af: u32, src: u32, dst: u32, size: u32) -> u32 {
        let parse = match af {
            AF_INET => |t: &[u8], n: u32| inet_names::net_pton(t, n.min(4) as usize),
            AF_INET6 => |t: &[u8], n: u32| inet_names::net_pton6(t, n.min(16) as usize),
            _ => return self.tcpip32_fail(SOCE_AFNOSUPPORT),
        };
        let text = self.read_guest_string(src);
        match parse(text.as_bytes(), size) {
            Ok((octets, bits)) => {
                if self.guest_write_bytes(dst, &octets).is_none() { return self.tcpip32_fail(SOCE_FAULT); }
                bits
            }
            Err(e) => self.tcpip32_fail(net_error_code(e)),
        }
    }

    /// inet_nsap_addr (TCPIP32 252): the NSAP address text at `ascii`
    /// into `binary` (at most `maxlen` bytes); how many, 0 for bad text.
    pub fn tcpip32_inet_nsap_addr(&self, ascii: u32, binary: u32, maxlen: u32) -> u32 {
        let text = self.read_guest_string(ascii);
        let max = usize::try_from(maxlen as i32).unwrap_or(0).min(inet_names::MAX_NSAP);
        let bytes = inet_names::nsap_addr(text.as_bytes(), max);
        if bytes.is_empty() || self.guest_write_bytes(binary, &bytes).is_none() { return 0; }
        bytes.len() as u32
    }

    /// inet_nsap_ntoa (TCPIP32 253): `binlen` bytes at `binary` as NSAP
    /// text into `ascii`, or a buffer of the process's when it is NULL.
    pub fn tcpip32_inet_nsap_ntoa(&self, binlen: u32, binary: u32, ascii: u32) -> u32 {
        let len = usize::try_from(binlen as i32).unwrap_or(0).min(inet_names::MAX_NSAP);
        let Some(bytes) = self.guest_read_buffer(binary, len) else { return 0 };
        let text = inet_names::nsap_ntoa(&bytes);
        if ascii == 0 {
            return self.tcpip32_text(|s| &mut s.nsap_text_addr, NSAP_TEXT_BUF, &text);
        }
        self.tcpip32_put_text(ascii, &text)
    }

    /// socketpair (TCPIP32 254): two connected local sockets in `sv[0]`,
    /// `sv[1]`; `AF_UNIX` only, of stream or datagram type, an unnamed
    /// host pair that reaches no host path (ADR-0182 point 6). Internet
    /// families are `SOCEOPNOTSUPP` (no pairs, as on BSD), others
    /// `SOCEAFNOSUPPORT`.
    pub fn tcpip32_socketpair(&self, domain: u32, sock_type: u32, protocol: u32, sv: u32) -> u32 {
        debug!("socketpair({domain}, {sock_type}, {protocol}, 0x{sv:X})");
        if !self.guest_output_ok(sv, 8) { return self.tcpip32_fail(SOCE_FAULT); }
        match domain {
            AF_UNIX => {}
            AF_INET | AF_INET6 => return self.tcpip32_fail(SOCE_OPNOTSUPP),
            _ => return self.tcpip32_fail(SOCE_AFNOSUPPORT),
        }
        if !matches!(sock_type, 1 | 2) { return self.tcpip32_fail(SOCE_SOCKTNOSUPPORT); }
        if protocol != 0 { return self.tcpip32_fail(SOCE_PROTONOSUPPORT); }
        let mut fds = [0i32; 2];
        // SAFETY: `fds` is a live array of two descriptors the kernel fills.
        if unsafe { libc::socketpair(libc::AF_UNIX, sock_type as i32 | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) } != 0 {
            let e = super::tcpip::errno_to_soce(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EINVAL));
            return self.tcpip32_fail(e);
        }
        let mut sockets = self.shared.socket_mgr.lock_or_recover();
        let Some(first) = sockets.alloc(fds[0]) else {
            // SAFETY: the pair's second end, ours alone; `alloc` closed the first.
            drop(unsafe { OwnedFd::from_raw_fd(fds[1]) });
            set_sock_error(SOCE_MFILE);
            return SOCK_ERROR;
        };
        let Some(second) = sockets.alloc(fds[1]) else {
            if let Some(fd) = sockets.remove(first) { let _ = super::tcpip::close_socket(fd); }
            set_sock_error(SOCE_MFILE);
            return SOCK_ERROR;
        };
        drop(sockets);
        let mut out = first.to_le_bytes().to_vec();
        out.extend_from_slice(&second.to_le_bytes());
        if self.guest_write_bytes(sv, &out).is_none() {
            for h in [first, second] { self.so_close(h); }
            return self.tcpip32_fail(SOCE_FAULT);
        }
        0
    }

    /// accept_and_recv (TCPIP32 256): `accept` on listening socket `s`,
    /// the new socket into `*sock_accex` (which must hold -1: no socket
    /// reuse, `SOCEOPNOTSUPP` otherwise), the peer into `cli_addr`, the
    /// local address into `local`, then the first block of data into
    /// `outbuff` (`alloc` bytes); the bytes received, or -1.
    #[allow(clippy::too_many_arguments)]
    pub fn tcpip32_accept_and_recv(&self, s: u32, sock_accex: u32, cli_addr: u32, cli_len: u32,
                                   local: u32, local_len: u32, outbuff: u32, alloc: u32) -> u32 {
        debug!("accept_and_recv(s={s}, alloc={alloc})");
        // Its outputs, checked before it takes a connection (ADR-0193 rule 6).
        let Some(wanted) = self.guest_read::<u32>(sock_accex) else { return self.tcpip32_fail(SOCE_FAULT) };
        if !self.guest_output_ok(sock_accex, 4) || (alloc > 0 && !self.guest_output_ok(outbuff, alloc as usize)) {
            return self.tcpip32_fail(SOCE_FAULT);
        }
        if wanted != SOCK_ERROR { return self.tcpip32_fail(SOCE_OPNOTSUPP); }
        // No other module has this call: its addresses are in the layout
        // the process's others are, BSD 4.4's when it had none yet.
        self.shared.socket_mgr.lock_or_recover().layout.get_or_insert(super::sockaddr::Layout::Bsd44);
        let new = self.so_accept(s, cli_addr, cli_len);
        if new == SOCK_ERROR { return SOCK_ERROR; }
        if self.guest_write::<u32>(sock_accex, new).is_none() {
            self.so_close(new);
            return self.tcpip32_fail(SOCE_FAULT);
        }
        if local != 0 && local_len != 0 && self.so_getsockname(new, local, local_len) == SOCK_ERROR {
            return SOCK_ERROR;
        }
        self.so_recv(new, outbuff, alloc, 0)
    }

    /// send_file (TCPIP32 257): `sf_parms`' header, then `file_bytes` of
    /// its file from `file_offset` (-1: to its end), then its trailer, on
    /// the connected socket `*socket_ptr`, the structure brought up to date
    /// as each part goes (`bytes_sent`, the lengths and offsets left), so
    /// a call a signal stopped (1) may be made again; with `MSG_CLOSE` the
    /// socket is closed after and `*socket_ptr` set to -1. 0 when all
    /// went, -1 for an error (`SOCEINVAL` past the file's end); the file's
    /// position is kept.
    pub fn tcpip32_send_file(&self, socket_ptr: u32, parms: u32, flags: u32) -> u32 {
        let Some(s) = self.guest_read::<u32>(socket_ptr) else { return self.tcpip32_fail(SOCE_FAULT) };
        let Some(raw) = self.guest_read_buffer(parms, SF_PARMS_LEN) else { return self.tcpip32_fail(SOCE_FAULT) };
        if !self.guest_output_ok(parms, SF_PARMS_LEN) || !self.guest_output_ok(socket_ptr, 4) {
            return self.tcpip32_fail(SOCE_FAULT);
        }
        let field = |at: usize| u32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
        debug!("send_file(s={s}, file={}, flags=0x{flags:X})", field(SF_FILE_HANDLE));
        let Some(sock) = self.socket_fd(s) else { return SOCK_ERROR };
        if !sock.is_stream() { return self.tcpip32_fail(SOCE_OPNOTSUPP); }
        let target = match self.shared.drive_mgr.lock_or_recover().io_target(field(SF_FILE_HANDLE)) {
            Ok(t) => t,
            Err(_) => return self.tcpip32_fail(SOCE_BADF),
        };
        use super::vfs::SeekMode;
        let (Ok(kept), Ok(size)) = (target.seek(0, SeekMode::Current), target.seek(0, SeekMode::End)) else {
            return self.tcpip32_fail(SOCE_BADF);
        };
        // The structure's sizes and offsets are 32-bit: a larger file
        // could not be told back in it (code review 2026-12-16).
        if size > u64::from(u32::MAX) {
            let _ = target.seek(kept as i64, SeekMode::Begin);
            return self.tcpip32_fail(SOCE_INVAL);
        }
        let offset = u64::from(field(SF_FILE_OFFSET));
        let bytes = match field(SF_FILE_BYTES) {
            SF_TO_END => size.checked_sub(offset),
            n if offset.checked_add(u64::from(n)).is_some_and(|end| end <= size) => Some(u64::from(n)),
            _ => None,
        };
        let Some(bytes) = bytes else {
            let _ = target.seek(kept as i64, SeekMode::Begin);
            return self.tcpip32_fail(SOCE_INVAL);
        };
        let mut state = SendFile { parms, sent: 0 };
        self.sf_put(parms + SF_FILE_SIZE as u32, size as u32);
        self.sf_put(parms + SF_FILE_BYTES as u32, bytes as u32);
        let outcome = self.sf_send_memory(&mut state, s, field(SF_HEADER_DATA), field(SF_HEADER_LENGTH), SF_HEADER_DATA)
            .and_then(|()| self.sf_send_file(&mut state, s, &target, offset, bytes))
            .and_then(|()| self.sf_send_memory(&mut state, s, field(SF_TRAILER_DATA), field(SF_TRAILER_LENGTH), SF_TRAILER_DATA));
        let _ = target.seek(kept as i64, SeekMode::Begin);
        match outcome {
            Ok(()) => {
                if flags & MSG_CLOSE != 0 {
                    self.so_close(s);
                    self.sf_put(socket_ptr, SOCK_ERROR);
                }
                SEND_FILE_DONE
            }
            Err(rc) => rc,
        }
    }

    /// A 4-byte field of `send_file`'s structure, or the socket's place.
    fn sf_put(&self, at: u32, value: u32) {
        // `send_file` checked both writable before it began
        // (`guest_output_ok`): a write fails only if the program freed
        // them meanwhile, with nothing left to tell. A best effort.
        let _ = self.guest_write::<u32>(at, value);
    }

    /// Send `len` bytes at guest `data` (a header or trailer whose data
    /// and length fields are at `field`), the fields and `bytes_sent`
    /// brought up to date; `Err` holds the call's result.
    fn sf_send_memory(&self, state: &mut SendFile, s: u32, data: u32, len: u32, field: usize) -> Result<(), u32> {
        let mut done = 0u32;
        while done < len {
            let n = ((len - done) as usize).min(SEND_FILE_CHUNK);
            let at = data.checked_add(done).ok_or_else(|| self.tcpip32_fail(SOCE_FAULT))?;
            let Some(chunk) = self.guest_read_buffer(at, n) else { return Err(self.tcpip32_fail(SOCE_FAULT)) };
            let sent = self.sf_send(state, s, &chunk)?;
            done += sent;
            self.sf_put(state.parms + field as u32, data.wrapping_add(done));
            self.sf_put(state.parms + field as u32 + 4, len - done);
            if (sent as usize) < chunk.len() { return Err(SEND_FILE_INTERRUPTED); }
        }
        Ok(())
    }

    /// Send `bytes` of `target` from `offset`, `file_offset` and
    /// `file_bytes` brought up to date.
    fn sf_send_file(&self, state: &mut SendFile, s: u32, target: &super::vfs::IoTarget, offset: u64, bytes: u64) -> Result<(), u32> {
        use super::vfs::SeekMode;
        let mut done = 0u64;
        let mut chunk = vec![0u8; SEND_FILE_CHUNK];
        while done < bytes {
            let want = ((bytes - done) as usize).min(SEND_FILE_CHUNK);
            let at = offset + done;
            if target.seek(at as i64, SeekMode::Begin).is_err() { return Err(self.tcpip32_fail(SOCE_BADF)); }
            let got = match target.read(&mut chunk[..want]) {
                Ok(0) => return Err(self.tcpip32_fail(SOCE_INVAL)),
                Ok(n) => n,
                Err(_) => return Err(self.tcpip32_fail(SOCE_BADF)),
            };
            let sent = self.sf_send(state, s, &chunk[..got])?;
            done += u64::from(sent);
            self.sf_put(state.parms + SF_FILE_OFFSET as u32, (offset + done) as u32);
            self.sf_put(state.parms + SF_FILE_BYTES as u32, (bytes - done) as u32);
            if (sent as usize) < got { return Err(SEND_FILE_INTERRUPTED); }
        }
        Ok(())
    }

    /// One send of `data` as `send` makes it, counted in `bytes_sent`.
    fn sf_send(&self, state: &mut SendFile, s: u32, data: &[u8]) -> Result<u32, u32> {
        let sent = self.socket_send_bytes(s, data);
        if sent == SOCK_ERROR {
            return Err(if state.sent > 0 && self.so_sock_errno() == SOCBASEERR + super::tcpip::SOCE_INTR as u32 {
                SEND_FILE_INTERRUPTED
            } else {
                SOCK_ERROR
            });
        }
        state.sent = state.sent.wrapping_add(sent);
        self.sf_put(state.parms + SF_BYTES_SENT as u32, state.sent);
        Ok(sent)
    }

    /// os2_ioctl (TCPIP32 200): the kernel's tables, as many entries as
    /// `lendata` bytes hold. `SIOSTATAT`: every IPv4 address of the host's
    /// interfaces (`statatreq`: address, interface index, netmask,
    /// broadcast) after their count; `SIOSTATIF` / `SIOSTATIF42`: an
    /// `ifmib` of the interfaces' statistics; `SIOSTATARP`: `oarptab`s,
    /// zeros after the last; `SIOSTATRT`: a `rtentries` (`netstat.rs`,
    /// round eight C6). Another command or a length with no room for the
    /// count (or an ARP entry) is `SOCEINVAL`, a socket that is none
    /// `SOCENOTSOCK`, a buffer the program cannot write `SOCEFAULT`.
    pub fn tcpip32_os2_ioctl(&self, s: u32, cmd: u32, data: u32, lendata: u32) -> u32 {
        use super::netstat;
        debug!("os2_ioctl(s={s}, cmd=0x{cmd:X}, len={lendata})");
        if self.shared.socket_mgr.lock_or_recover().lookup(s).is_none() { return self.tcpip32_fail(SOCE_NOTSOCK); }
        if (cmd >> 8) & 0xFF != SIOSTAT_GROUP { return self.tcpip32_fail(SOCE_INVAL); }
        // Each command's largest image bounds what is checked and built.
        let largest = match cmd & 0xFF {
            SIOSTATAT_NUMBER => super::netif::MAX_INTERFACES * STATATREQ_LEN + STATAT_COUNT_LEN,
            SIOSTATIF_NUMBER | SIOSTATIF42_NUMBER => netstat::IFMIB_HEADER_LEN + netstat::IFMIB_ENTRIES * netstat::IFTABLE_LEN,
            SIOSTATARP_NUMBER => netstat::MAX_ARP_ENTRIES * netstat::OARPTAB_LEN,
            SIOSTATRT_NUMBER => netstat::RTENTRIES_HEADER_LEN + netstat::RTENTRY_COUNT * netstat::ORTENTRY_LEN,
            _ => return self.tcpip32_fail(SOCE_INVAL),
        };
        let room = (lendata as usize).min(largest);
        if !self.guest_output_ok(data, room) { return self.tcpip32_fail(SOCE_FAULT); }
        let indexes = super::netif::host_interface_indexes();
        let img = match cmd & 0xFF {
            SIOSTATAT_NUMBER => {
                let ifaces: Vec<_> = super::netif::host_interfaces().into_iter().map(|i| {
                    let index = indexes.iter().find(|(n, _)| *n == i.name).map_or(0, |&(_, x)| u16::try_from(x).unwrap_or(0));
                    (i, index)
                }).collect();
                statat_image(&ifaces, room)
            }
            // A package without a network grant sees no hardware address
            // (round nine K3, ADR-0165 addendum 2026-12-17).
            SIOSTATIF_NUMBER | SIOSTATIF42_NUMBER if super::inherit::no_network() =>
                netstat::ifmib_image(&netstat::without_hardware_addresses(netstat::host_if_stats()), room),
            SIOSTATIF_NUMBER | SIOSTATIF42_NUMBER => netstat::ifmib_image(&netstat::host_if_stats(), room),
            SIOSTATARP_NUMBER if super::inherit::no_network() =>
                netstat::arp_image(&netstat::arp_without_hardware_addresses(netstat::host_arp()), &indexes, room),
            SIOSTATARP_NUMBER => netstat::arp_image(&netstat::host_arp(), &indexes, room),
            _ => netstat::rtentries_image(&netstat::host_routes(), room),
        };
        // Room for no count is a bad length, not a bad address (code review
        // 2026-12-16).
        let Some(img) = img else { return self.tcpip32_fail(SOCE_INVAL) };
        if self.guest_write_bytes(data, &img).is_none() { return self.tcpip32_fail(SOCE_FAULT); }
        0
    }

    /// __TCPFDIsSet (TCPIP32 201): `FD_ISSET` of Open Watcom's headers,
    /// whether `socket` is in a count-and-array `fd_set`; 0 for a set the
    /// guest cannot read or with a count above `FD_SETSIZE`.
    pub fn tcpip32_fd_isset(&self, socket: u32, set: u32) -> u32 {
        let Some(bytes) = self.guest_read_buffer(set, OS2_FD_SET_BYTES) else { return 0 };
        u32::from(read_fd_list(&bytes).is_some_and(|l| l.contains(&socket)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::tcpip::write_fd_list;

    /// The table is sorted (binary search) and names each def row once.
    #[test]
    fn calls_are_sorted_and_named_once() {
        assert!(CALLS.windows(2).all(|w| w[0].ordinal < w[1].ordinal));
        for c in CALLS {
            assert!(c.def_name.starts_with("tcpip32_"), "{}", c.def_name);
            assert_eq!(CALLS.iter().filter(|d| d.def_name == c.def_name).count(), 1, "{}", c.def_name);
        }
    }

    /// Every forwarded ordinal reaches a registry entry, and each own one
    /// is in the registry under TCPIP32.
    #[test]
    fn every_call_is_served() {
        for c in CALLS {
            let flat = TCPIP32_BASE + c.ordinal;
            let entry = crate::loader::api_registry::find(flat).unwrap_or_else(|| panic!("{} not served", c.name));
            match c.serve {
                Own => assert_eq!((entry.module, entry.name), ("TCPIP32", c.def_name)),
                So(_) => assert_eq!(entry.module, "SO32DLL", "{}", c.name),
                Tcp(_) => assert_eq!(entry.module, "TCP32DLL", "{}", c.name),
            }
        }
        assert!(crate::loader::api_registry::find(TCPIP32_BASE + 19).is_none(), "soabort");
    }

    /// The ordinals agree with Open Watcom's `tcpip32.lib` (its OMF import
    /// records: COMENT class A0, subtype 01, by ordinal), where the
    /// pinned snapshot is present.
    #[test]
    fn ordinals_match_open_watcoms_import_library() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/vendor/watcom/lib386/os2/tcpip32.lib");
        let Ok(lib) = std::fs::read(path) else { eprintln!("skipped: no Open Watcom snapshot"); return };
        let mut imports = std::collections::HashMap::new();
        let mut i = 0;
        while i + 4 < lib.len() {
            if lib[i] == 0xA0 && lib[i + 1] == 0x01 && lib[i + 2] == 0x01 {
                let n = usize::from(lib[i + 3]);
                let (name_at, module_at) = (i + 4, i + 4 + n);
                if let (Some(name), Some(&ml)) = (lib.get(name_at..module_at), lib.get(module_at)) {
                    let ml = usize::from(ml);
                    let ord_at = module_at + 1 + ml;
                    if lib.get(module_at + 1..ord_at) == Some(b"TCPIP32".as_slice())
                        && let Some(o) = lib.get(ord_at..ord_at + 2) {
                        imports.insert(String::from_utf8_lossy(name).into_owned(), u32::from(u16::from_le_bytes([o[0], o[1]])));
                    }
                }
            }
            i += 1;
        }
        assert!(imports.len() > 100, "the import records were read");
        for c in CALLS {
            assert_eq!(imports.get(c.name), Some(&c.ordinal), "{}", c.name);
        }
    }

    #[test]
    fn forwarding_and_names() {
        assert_eq!(forwarded(TCPIP32_BASE + 16), Some(SO32DLL_BASE + 16));
        assert_eq!(forwarded(TCPIP32_BASE + 32), Some(SO32DLL_BASE + 100), "select");
        assert_eq!(forwarded(TCPIP32_BASE + 204), Some(TCP32DLL_BASE + 102), "ntohl");
        assert_eq!(forwarded(TCPIP32_BASE + 35), None, "set_errno is TCPIP32's own");
        assert_eq!(forwarded(SO32DLL_BASE + 16), None);
        assert_eq!(ordinal_by_name("SOCKET"), Some(16));
        assert_eq!(ordinal_by_name("tcpip32_inet_aton"), Some(246));
        for c in CALLS {
            assert_eq!(crate::loader::api_trace::ordinal_to_name(TCPIP32_BASE + c.ordinal), c.def_name, "the trace names it");
        }
    }

    #[test]
    fn set_errno_and_sock_errno() {
        let l = Loader::new_mock();
        l.tcpip32_set_errno(SOCBASEERR + 35);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + 35);
        l.tcpip32_set_errno(61);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + 61, "a BSD number too");
        l.tcpip32_set_errno(0);
        assert_eq!(l.so_sock_errno(), 0);
    }

    /// `h_errno` is `(*tcp_h_errno1())`: a place of the calling thread's,
    /// with the last look-up's error, which the program may set too.
    #[test]
    fn tcp_h_errno1_gives_the_threads_place() {
        let l = Loader::new_mock();
        assert_eq!(forwarded(TCPIP32_BASE + 151), None, "TCP32DLL's gives the number");
        set_host_error(1);
        l.tell_h_errno(0);
        let place = l.tcpip32_tcp_h_errno1(0);
        assert_eq!(l.guest_read::<u32>(place), Some(1));
        let other = std::thread::scope(|s| s.spawn(|| {
            let p = l.tcpip32_tcp_h_errno1(2);
            assert_eq!(l.guest_read::<u32>(p), Some(0), "no look-up of this thread failed");
            p
        }).join().unwrap());
        assert_ne!(other, place);
        // `h_errno = 0`: every call that gives it gives that.
        l.guest_write::<u32>(place, 0).unwrap();
        l.tell_h_errno(0);
        assert_eq!((l.tcpip32_tcp_h_errno1(0), l.guest_read::<u32>(place), l.net_tcp_h_errno(0)), (place, Some(0), 0));
        // The next failure is there too, for a program that kept the address.
        set_host_error(4);
        l.tell_h_errno(0);
        assert_eq!((l.guest_read::<u32>(place), l.net_tcp_h_errno(0)), (Some(4), 4));
    }

    /// A program may start any number of threads, one after the other: each
    /// has its place, and no more of them are used than threads run.
    #[test]
    fn a_threads_h_errno_is_free_for_the_next_when_it_ends() {
        let l = Loader::new_mock();
        let main = l.tcpip32_tcp_h_errno1(0);
        let ended = |vcpu: u32| l.shared.socket_mgr.lock_or_recover().h_errno.thread_ended(super::super::threads::tid_of_vcpu(vcpu));
        for vcpu in 2..2 * MAX_THREADS {
            let place = l.tcpip32_tcp_h_errno1(vcpu);
            assert_eq!(place, main + H_ERRNO_LEN, "thread {vcpu}");
            ended(vcpu);
        }
        // As many as may run at once, and one that is just ending.
        for vcpu in 2..=MAX_THREADS + 1 { assert_ne!(l.tcpip32_tcp_h_errno1(vcpu), 0, "thread {vcpu}"); }
        assert_eq!(l.tcpip32_tcp_h_errno1(MAX_THREADS + 2), 0);
    }

    /// A program with SO32DLL's calls and BSD 4.3's addresses keeps them
    /// when it uses what only TCPIP32 has.
    #[test]
    fn only_a_call_with_an_address_says_its_layout() {
        use super::super::sockaddr::Layout;
        let l = Loader::new_mock();
        l.tcpip32_enter(TCPIP32_BASE + 246);
        assert_eq!(l.sockaddr_layout(), Layout::Bsd43, "inet_aton");
        // socket, then getaddrinfo, which TCPIP32 does not have.
        l.tcpip32_enter(TCPIP32_BASE + 16);
        assert_eq!(l.sockaddr_layout(), Layout::Bsd44, "socket");
        l.shared.socket_mgr.lock_or_recover().layout = Some(Layout::Bsd43);
        l.tcpip32_enter(TCPIP32_BASE + 16);
        assert_eq!(l.sockaddr_layout(), Layout::Bsd43, "a program that has shown its own");
        for n in ADDRESS_CALLS {
            l.shared.socket_mgr.lock_or_recover().layout = Some(Layout::Bsd43);
            l.tcpip32_enter(TCPIP32_BASE + n);
            assert_eq!(l.sockaddr_layout(), Layout::Bsd44, "{}", call(n).unwrap().name);
        }
    }

    /// inet_net_ntop reads only the octets its width covers: a one-octet
    /// network in guest memory's last byte (code review 2026-12-16).
    #[test]
    fn inet_net_ntop_reads_only_the_octets_of_its_width() {
        use super::super::constants::{DYNAMIC_ALLOC_BASE, GUEST_MEM_SIZE};
        let l = Loader::new_mock();
        let (src, dst) = (GUEST_MEM_SIZE - 1, DYNAMIC_ALLOC_BASE);
        l.guest_write_bytes(src, &[10]).unwrap();
        assert_eq!(l.tcpip32_inet_net_ntop(AF_INET, src, 8, dst, 32), dst);
        assert_eq!(l.read_guest_string(dst), "10/8");
        assert_eq!(l.tcpip32_inet_net_ntop(AF_INET, src, 16, dst, 32), 0, "two octets do not fit");
    }

    #[test]
    fn fd_isset_reads_the_count_and_array() {
        let l = Loader::new_mock();
        l.guest_write_bytes(0x9000, &write_fd_list(&[5, 0xA001])).unwrap();
        assert_eq!(l.tcpip32_fd_isset(0xA001, 0x9000), 1);
        assert_eq!(l.tcpip32_fd_isset(6, 0x9000), 0);
        l.guest_write::<u16>(0x9000, 65).unwrap();
        assert_eq!(l.tcpip32_fd_isset(5, 0x9000), 0, "a count above FD_SETSIZE");
    }

    #[test]
    fn error_texts_are_bsds_and_binds() {
        assert_eq!(socket_error_text(SOCBASEERR + 35), "Resource temporarily unavailable");
        assert_eq!(socket_error_text(61), "Connection refused", "a BSD number too");
        assert_eq!(socket_error_text(999), "Unknown error: 999");
        assert_eq!(resolver_error_text(1), "Unknown host");
        assert_eq!(resolver_error_text(u32::MAX), "Resolver internal error");
        assert_eq!(resolver_error_text(9), "Unknown resolver error");
        let l = Loader::new_mock();
        let p = l.tcpip32_sock_strerror(SOCBASEERR + 61);
        assert_eq!(l.read_guest_string(p), "Connection refused");
        let h = l.tcpip32_hstrerror(2);
        assert_eq!(l.read_guest_string(h), "Host name lookup failure");
        assert_ne!(p, h, "each has its own buffer");
        assert_eq!(l.read_guest_string(l.tcpip32_sock_strerror(0)), "No error");
        assert_eq!(l.read_guest_string(p), "No error", "the next call overwrites it");
    }

    #[test]
    fn bind_conversions_through_guest_memory() {
        let l = Loader::new_mock();
        assert_eq!(l.tcpip32_inet_neta(0x0A01, 0x9000, 32), 0x9000);
        assert_eq!(l.read_guest_string(0x9000), "10.1");
        assert_eq!(l.tcpip32_inet_neta(0xC0A8_0101, 0x9000, 4), 0);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_MSGSIZE as u32);
        l.guest_write_bytes(0x9100, b"10.1.2/23\0").unwrap();
        assert_eq!(l.tcpip32_inet_net_pton(AF_INET, 0x9100, 0x9200, 4), 23);
        assert_eq!(l.guest_read_bytes(0x9200, 3), Some(vec![10, 1, 2]));
        assert_eq!(l.tcpip32_inet_net_ntop(AF_INET, 0x9200, 23, 0x9300, 32), 0x9300);
        assert_eq!(l.read_guest_string(0x9300), "10.1.2/23");
        // AF_INET6 is BIND's later form (round eight C6): an IPv4 network
        // is no IPv6 one; another family is refused.
        assert_eq!(l.tcpip32_inet_net_pton(AF_INET6, 0x9100, 0x9200, 16), SOCK_ERROR);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + 2, "not an IPv6 network: ENOENT");
        assert_eq!(l.tcpip32_inet_net_pton(AF_INET6 + 1, 0x9100, 0x9200, 16), SOCK_ERROR);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_AFNOSUPPORT as u32, "another family");
        l.guest_write_bytes(0x9100, b"10.x\0").unwrap();
        assert_eq!(l.tcpip32_inet_net_pton(AF_INET, 0x9100, 0x9200, 4), SOCK_ERROR);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + 2, "ENOENT");
        l.guest_write_bytes(0x9100, b"0x47.0005\0").unwrap();
        assert_eq!(l.tcpip32_inet_nsap_addr(0x9100, 0x9200, 16), 3);
        assert_eq!(l.guest_read_bytes(0x9200, 3), Some(vec![0x47, 0x00, 0x05]));
        let text = l.tcpip32_inet_nsap_ntoa(3, 0x9200, 0);
        assert_ne!(text, 0, "a buffer of the process's");
        assert_eq!(l.read_guest_string(text), "0x47.0005");
        assert_eq!(l.tcpip32_inet_nsap_ntoa(3, 0x9200, 0x9400), 0x9400);
        assert_eq!(l.read_guest_string(0x9400), "0x47.0005");
    }

    #[test]
    fn socketpair_makes_two_connected_local_sockets() {
        let l = Loader::new_mock();
        assert_eq!(l.tcpip32_socketpair(AF_UNIX, 1, 0, 0x9000), 0);
        let (a, b) = (l.guest_read::<u32>(0x9000).unwrap(), l.guest_read::<u32>(0x9004).unwrap());
        assert_ne!(a, b);
        l.guest_write_bytes(0x9100, b"pair").unwrap();
        assert_eq!(l.so_send(a, 0x9100, 4, 0), 4);
        assert_eq!(l.so_recv(b, 0x9200, 16, 0), 4);
        assert_eq!(l.guest_read_bytes(0x9200, 4), Some(b"pair".to_vec()));
        for h in [a, b] { assert_eq!(l.so_close(h), 0); }
        assert_eq!(l.tcpip32_socketpair(AF_INET, 1, 0, 0x9000), SOCK_ERROR);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_OPNOTSUPP as u32, "no Internet pairs, as on BSD");
        assert_eq!(l.tcpip32_socketpair(16, 1, 0, 0x9000), SOCK_ERROR);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_AFNOSUPPORT as u32);
        assert_eq!(l.tcpip32_socketpair(AF_UNIX, 3, 0, 0x9000), SOCK_ERROR, "no raw pairs");
        assert_eq!(l.tcpip32_socketpair(AF_UNIX, 1, 0, 0), SOCK_ERROR);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_FAULT as u32);
    }

    #[test]
    fn gethostbyname2_by_family() {
        let l = Loader::new_mock();
        l.guest_write_bytes(0x9000, b"::1\0").unwrap();
        let h = l.tcpip32_gethostbyname2(0x9000, AF_INET6);
        if h != 0 {
            assert_eq!((l.guest_read::<u32>(h + 8), l.guest_read::<u32>(h + 12)), (Some(AF_INET6), Some(16)));
            let first = l.guest_read::<u32>(l.guest_read::<u32>(h + 16).unwrap()).unwrap();
            assert_eq!(l.guest_read_bytes(first, 16), Some(std::net::Ipv6Addr::LOCALHOST.octets().to_vec()));
        } else {
            eprintln!("skipped: the host resolves no IPv6 address");
        }
        assert_eq!(l.tcpip32_gethostbyname2(0x9000, 7), 0);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_AFNOSUPPORT as u32);
        assert_eq!(host_error(), NETDB_INTERNAL);
    }

    #[test]
    fn statat_records_are_packed_after_their_count() {
        let lo = super::super::netif::Interface { name: "lo".into(), flags: 0, addr: [127, 0, 0, 1],
                                                  netmask: [255, 0, 0, 0], broadcast: None, mtu: None };
        let img = statat_image(&[(lo.clone(), 1), (lo, 1)], 2 + STATATREQ_LEN).unwrap();
        assert_eq!(img.len(), 2 + STATATREQ_LEN, "as many as fit");
        assert_eq!(&img[..2], &1u16.to_le_bytes());
        assert_eq!(&img[2..6], &[127, 0, 0, 1]);
        assert_eq!(&img[6..8], &1u16.to_le_bytes());
        assert_eq!(&img[8..12], &[255, 0, 0, 0]);
        assert_eq!(&img[12..16], &[0; 4]);
        assert_eq!(statat_image(&[], 1), None);
        let l = Loader::new_mock();
        assert_eq!(l.tcpip32_os2_ioctl(99, 0x4000_6E31, 0x9000, 64), SOCK_ERROR);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_NOTSOCK as u32);
    }

    /// os2_ioctl's tables (round eight C6): the routing table's counts
    /// agree with its entries and the host's file, a short buffer gets
    /// fewer entries, room for no count is SOCEINVAL, SIOSTATSO is not
    /// served, and nothing is written past `lendata`.
    #[test]
    fn os2_ioctl_gives_the_kernels_tables() {
        use super::super::netstat::*;
        let l = Loader::new_mock();
        let s = l.so_socket(2, 2, 0);
        let cmd = |n: u32| 0x4000_6E00 | n;
        let buf = 0x10000u32;
        let routes = host_routes();
        l.guest_write_bytes(buf, &vec![0xEE; 40000]).unwrap();
        assert_eq!(l.tcpip32_os2_ioctl(s, cmd(45), buf, 40000), 0, "SIOSTATRT");
        let (hosts, nets) = (l.guest_read::<u16>(buf).unwrap(), l.guest_read::<u16>(buf + 2).unwrap());
        assert_eq!(usize::from(hosts + nets), routes.len().min(RTENTRY_COUNT));
        let end = buf + (RTENTRIES_HEADER_LEN + routes.len() * ORTENTRY_LEN) as u32;
        assert_eq!(l.guest_read::<u8>(end), Some(0xEE), "nothing past the entries");
        assert_eq!(l.tcpip32_os2_ioctl(s, cmd(45), buf, 4), 0, "room for the counts alone");
        assert_eq!(l.guest_read::<u32>(buf), Some(0));
        assert_eq!(l.tcpip32_os2_ioctl(s, cmd(45), buf, 3), SOCK_ERROR);
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_INVAL as u32);

        l.guest_write_bytes(buf, &vec![0xEE; 8000]).unwrap();
        assert_eq!(l.tcpip32_os2_ioctl(s, cmd(48), buf, (IFMIB_HEADER_LEN + IFTABLE_LEN) as u32), 0, "SIOSTATIF, one entry's room");
        assert!(l.guest_read::<u16>(buf).unwrap() <= 1);
        assert_eq!(l.guest_read::<u8>(buf + (IFMIB_HEADER_LEN + IFTABLE_LEN) as u32), Some(0xEE));
        assert_eq!(l.tcpip32_os2_ioctl(s, cmd(51), buf, 8000), 0, "SIOSTATIF42");
        let count = usize::from(l.guest_read::<u16>(buf).unwrap());
        assert_eq!(count, host_if_stats().len().min(IFMIB_ENTRIES));
        let names: Vec<String> = (0..count).map(|i| {
            let at = buf + (IFMIB_HEADER_LEN + i * IFTABLE_LEN + 2) as u32;
            l.read_guest_string(at)
        }).collect();
        assert!(names.iter().any(|n| n == "lo"), "the loopback is listed: {names:?}");

        assert_eq!(l.tcpip32_os2_ioctl(s, cmd(50), buf, OARPTAB_LEN as u32), 0, "SIOSTATARP, one entry");
        assert_eq!(l.tcpip32_os2_ioctl(s, cmd(50), buf, OARPTAB_LEN as u32 - 1), SOCK_ERROR, "room for no entry");
        assert_eq!(l.tcpip32_os2_ioctl(s, cmd(44), buf, 4096), SOCK_ERROR, "SIOSTATSO");
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_INVAL as u32);
        assert_eq!(l.tcpip32_os2_ioctl(s, cmd(45), 0xFFFF_FF00, 4096), SOCK_ERROR, "a buffer past memory");
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_FAULT as u32);
    }

    /// BIND's IPv6 inet_net_pton / inet_net_ntop (round eight C6, after
    /// OpenBSD's libc): the octets the width covers, `/128` without one.
    #[test]
    fn inet_net_takes_ipv6_networks() {
        let l = Loader::new_mock();
        let (src, dst) = (0x9000u32, 0x9100u32);
        l.guest_write_bytes(dst, &[0xEE; 32]).unwrap();
        l.guest_write_bytes(src, b"2001:db8::/32\0").unwrap();
        assert_eq!(l.tcpip32_inet_net_pton(AF_INET6, src, dst, 16), 32);
        assert_eq!(l.guest_read_bytes(dst, 5), Some(vec![0x20, 0x01, 0x0d, 0xb8, 0xEE]), "four octets written");
        assert_eq!(l.tcpip32_inet_net_pton(AF_INET6, src, dst, 3), SOCK_ERROR, "no room");
        assert_eq!(l.so_sock_errno(), SOCBASEERR + SOCE_MSGSIZE as u32);
        l.guest_write_bytes(src, b"::1\0").unwrap();
        assert_eq!(l.tcpip32_inet_net_pton(AF_INET6, src, dst, 16), 128);
        for bad in [&b"::1/129\0"[..], b"::1/\0", b"::1/+5\0"] {
            l.guest_write_bytes(src, bad).unwrap();
            assert_eq!(l.tcpip32_inet_net_pton(AF_INET6, src, dst, 16), SOCK_ERROR, "{bad:?}");
        }
        l.guest_write_bytes(src, b"10.0.0.0/8\0").unwrap();
        assert_eq!(l.tcpip32_inet_net_pton(AF_INET6, src, dst, 16), SOCK_ERROR, "not an IPv6 address");
        l.guest_write_bytes(src, &[0x20, 0x01, 0x0d, 0xb8, 0xFF, 0xFF]).unwrap();
        let text = 0x9200u32;
        assert_eq!(l.tcpip32_inet_net_ntop(AF_INET6, src, 32, text, 64), text);
        assert_eq!(l.read_guest_string(text), "2001:db8::/32", "only the width's octets read");
        assert_eq!(l.tcpip32_inet_net_ntop(AF_INET6, src, 32, text, 13), 0, "no room for the NUL");
        assert_eq!(l.tcpip32_inet_net_ntop(AF_INET6, src, 129, text, 64), 0);
    }

    #[test]
    fn inet_aton_writes_network_order() {
        let l = Loader::new_mock();
        l.guest_write_bytes(0x9000, b"10.1.2.3\0").unwrap();
        assert_eq!(l.net_inet_aton(0x9000, 0x9100), 1);
        assert_eq!(l.guest_read::<u32>(0x9100), Some(u32::from_be_bytes([10, 1, 2, 3]).to_be()));
        l.guest_write_bytes(0x9000, b"255.255.255.255\0").unwrap();
        assert_eq!(l.net_inet_aton(0x9000, 0x9100), 1, "the broadcast address is one");
        l.guest_write_bytes(0x9000, b"not.an.address\0").unwrap();
        assert_eq!(l.net_inet_aton(0x9000, 0x9100), 0);
        assert_eq!(l.net_inet_aton(0x9000, 0), 0);
    }
}
