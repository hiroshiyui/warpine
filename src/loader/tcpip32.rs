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
// TCPIP32's structures are BSD 4.4's (Open Watcom's headers), so a call
// through it sets the process's sockaddr layout to BSD 4.4 (`sockaddr.rs`,
// ADR-0181) before it runs.

use super::constants::{SO32DLL_BASE, TCP32DLL_BASE, TCPIP32_BASE, STUB_AREA_SIZE};
use super::mutex_ext::MutexExt;
use super::tcpip::{read_fd_list, OS2_FD_SET_BYTES, SOCBASEERR};
use super::Loader;
use log::debug;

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
/// `mktime` 33, `winsockcleanupsockets` 38, `gettimeofday` 102, `dn_find`
/// 134, the data exports `h_errno` 142 and `_res` 143, `rexec` 145, SOCKS's
/// 156–161, `os2_ioctl` 200, `conv_sockaddr_parms` 202, `sysctl` 207, and
/// BIND 4.9's internals 208–257 but those below.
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
    c(135, "_getshort", "tcpip32_getshort", Tcp(35)),
    c(136, "_getlong", "tcpip32_getlong", Tcp(36)),
    c(137, "__putshort", "tcpip32_putshort", Tcp(37)),
    c(138, "__putlong", "tcpip32_putlong", Tcp(38)),
    c(139, "__res_init", "tcpip32_res_init", Tcp(39)),
    c(140, "__res_mkquery", "tcpip32_res_mkquery", Tcp(40)),
    c(141, "__res_send", "tcpip32_res_send", Tcp(41)),
    c(144, "gethostname", "tcpip32_gethostname", Tcp(44)),
    c(151, "tcp_h_errno1", "tcpip32_tcp_h_errno1", Tcp(51)),
    c(152, "__res_search", "tcpip32_res_search", Tcp(52)),
    c(153, "__res_query", "tcpip32_res_query", Tcp(53)),
    c(154, "__res_querydomain", "tcpip32_res_querydomain", Tcp(54)),
    c(201, "__TCPFDIsSet", "tcpip32_TCPFDIsSet", Own),
    c(203, "htonl", "tcpip32_htonl", Tcp(100)),
    c(204, "ntohl", "tcpip32_ntohl", Tcp(102)),
    c(205, "htons", "tcpip32_htons", Tcp(101)),
    c(206, "ntohs", "tcpip32_ntohs", Tcp(103)),
    c(246, "inet_aton", "tcpip32_inet_aton", Own),
    c(250, "inet_pton", "tcpip32_inet_pton", Tcp(108)),
    c(251, "inet_ntop", "tcpip32_inet_ntop", Tcp(109)),
];

/// The export of a TCPIP32 ordinal (relative to its base).
pub fn call(ordinal: u32) -> Option<&'static Call> {
    CALLS.binary_search_by_key(&ordinal, |c| c.ordinal).ok().map(|i| &CALLS[i])
}

/// Whether a flat ordinal is TCPIP32's.
pub fn is_tcpip32(flat: u32) -> bool {
    (TCPIP32_BASE..STUB_AREA_SIZE).contains(&flat)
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

impl Loader {
    /// Before a TCPIP32 call: its addresses are BSD 4.4's.
    pub(crate) fn tcpip32_enter(&self) {
        self.shared.socket_mgr.lock_or_recover().layout = Some(super::sockaddr::Layout::Bsd44);
    }

    /// set_errno (TCPIP32 35): sets the error `sock_errno` gives. It takes
    /// the number as `sock_errno` gives it (`SOCBASEERR` plus BSD's) or
    /// BSD's own; 0 clears it (Warpine's reading, unverified: no public
    /// description).
    pub fn tcpip32_set_errno(&self, code: u32) -> u32 {
        let bsd = if code >= SOCBASEERR { code - SOCBASEERR } else { code };
        debug!("set_errno({code})");
        let sockets = self.shared.socket_mgr.lock_or_recover();
        match i32::try_from(bsd) {
            Ok(0) | Err(_) => sockets.clear_errno(),
            Ok(n) => sockets.set_errno(n),
        }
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
