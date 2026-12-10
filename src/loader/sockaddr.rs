// SPDX-License-Identifier: GPL-3.0-or-later
//
// Guest socket addresses and the host's (ADR-0181): one place converting
// between them, for every socket call of SO32DLL / TCP32DLL and TCPIP64.
//
// A guest's sockaddr comes in one of two layouts:
// - BSD 4.3, TCP/IP 4.0's and Warpine's SDK's: a 16-bit `sa_family`;
// - BSD 4.4, the later 32-bit stack's, as Open Watcom's OS/2 headers
//   declare it (`h/os2/sys/socket.h`): a `sa_len` byte, then an 8-bit
//   `sa_family`.
// A non-zero second byte is a BSD 4.4 family (no family a guest reaches
// is above 255, so a BSD 4.3 one always has a zero second byte).
//
// Families: `AF_INET` (2) and `AF_INET6` (24, Open Watcom's
// `sys/socket.h`, BSD's value), translated to the host's (`libc::AF_INET6`,
// 10 on Linux). `sockaddr_in` is 16 bytes (family, port, address, zeros);
// `sockaddr_in6` is RFC 3493 §3.3's 28 bytes (family, port,
// `sin6_flowinfo`, `in6_addr`, `sin6_scope_id`), RFC 2133's 24 without the
// scope accepted too, as Linux does.
//
// Warpine's own (unverified, ADR-0181): the layout detection, and writing
// addresses back in the layout the process's first sockaddr had.

// Self-contained (libc only), so the fuzz target `resolver` includes it by
// #[path]. TCP/IP's error codes it returns, as `tcpip.rs` names them.
const SOCE_INVAL: i32 = 22;
const SOCE_AFNOSUPPORT: i32 = 47;

/// The guest's `AF_INET`.
pub const GUEST_AF_INET: u32 = 2;
/// The guest's `AF_INET6` (Open Watcom's `sys/socket.h`; BSD's value).
pub const GUEST_AF_INET6: u32 = 24;
/// `sizeof(struct sockaddr_in)`.
pub const SOCKADDR_IN_LEN: usize = 16;
/// `sizeof(struct sockaddr_in6)` (RFC 3493 §3.3).
pub const SOCKADDR_IN6_LEN: usize = 28;
/// RFC 2133's `sockaddr_in6`, without `sin6_scope_id`.
const SOCKADDR_IN6_OLD_LEN: usize = 24;

/// How a process lays out its socket addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Layout {
    /// A 16-bit `sa_family` (TCP/IP 4.0, Warpine's SDK).
    #[default]
    Bsd43,
    /// A `sa_len` byte, then an 8-bit `sa_family` (Open Watcom's headers).
    Bsd44,
}

/// The host's address family for a guest's, or `None` for one guests do
/// not reach (`AF_UNIX` would reach the host's own sockets, ADR-0066).
pub fn host_family(guest: u32) -> Option<i32> {
    match guest {
        GUEST_AF_INET => Some(libc::AF_INET),
        GUEST_AF_INET6 => Some(libc::AF_INET6),
        _ => None,
    }
}

/// The guest's address family for a host's.
pub fn guest_family(host: i32) -> Option<u32> {
    match host {
        libc::AF_INET => Some(GUEST_AF_INET),
        libc::AF_INET6 => Some(GUEST_AF_INET6),
        _ => None,
    }
}

/// How many bytes of a guest's sockaddr of `len` to read: enough for the
/// largest family, never more than it gave.
pub fn read_len(len: u32) -> usize { (len as usize).min(SOCKADDR_IN6_LEN) }

/// A guest's sockaddr (`bytes`, the first [`read_len`] of the `len` it
/// gave) as the host's, with the layout it was in. `SOCE_AFNOSUPPORT` for
/// another family, `SOCE_INVAL` when it is too short for its own.
pub fn from_guest(bytes: &[u8], len: u32) -> Result<(Vec<u8>, Layout), i32> {
    if bytes.len() < 2 || (len as usize) < 2 { return Err(SOCE_INVAL); }
    let (family, layout) = if bytes[1] != 0 {
        // BSD 4.4: `sa_len` may not claim more than was given.
        if usize::from(bytes[0]) > len as usize { return Err(SOCE_INVAL); }
        (u32::from(bytes[1]), Layout::Bsd44)
    } else {
        (u32::from(bytes[0]), Layout::Bsd43)
    };
    let need = match family {
        GUEST_AF_INET => SOCKADDR_IN_LEN,
        GUEST_AF_INET6 => SOCKADDR_IN6_OLD_LEN,
        _ => return Err(SOCE_AFNOSUPPORT),
    };
    if (len as usize) < need || bytes.len() < need { return Err(SOCE_INVAL); }
    let host = match family {
        GUEST_AF_INET => {
            let mut h = vec![0u8; SOCKADDR_IN_LEN];
            h[..2].copy_from_slice(&(libc::AF_INET as u16).to_ne_bytes());
            h[2..8].copy_from_slice(&bytes[2..8]);
            h
        }
        _ => {
            let mut h = vec![0u8; SOCKADDR_IN6_LEN];
            h[..2].copy_from_slice(&(libc::AF_INET6 as u16).to_ne_bytes());
            // Port, flowinfo, address and (when given) the scope as they are.
            let end = bytes.len().min(SOCKADDR_IN6_LEN);
            h[2..end].copy_from_slice(&bytes[2..end]);
            h
        }
    };
    Ok((host, layout))
}

/// A host's sockaddr as the guest's, in `layout`; another family's
/// (none should come) as it is.
pub fn to_guest(host: &[u8], layout: Layout) -> Vec<u8> {
    let Some(family) = host.get(..2).map(|f| i32::from(u16::from_ne_bytes([f[0], f[1]]))) else { return host.to_vec() };
    let (guest, size) = match family {
        libc::AF_INET => (GUEST_AF_INET, SOCKADDR_IN_LEN),
        libc::AF_INET6 => (GUEST_AF_INET6, SOCKADDR_IN6_LEN),
        _ => return host.to_vec(),
    };
    let mut g = vec![0u8; size];
    let end = host.len().min(size);
    g[2..end].copy_from_slice(&host[2..end]);
    g[..2].copy_from_slice(&family_bytes(guest, size, layout));
    g
}

/// The first two bytes of a guest sockaddr of `family` and `size`.
fn family_bytes(family: u32, size: usize, layout: Layout) -> [u8; 2] {
    match layout {
        Layout::Bsd43 => (family as u16).to_le_bytes(),
        Layout::Bsd44 => [size as u8, family as u8],
    }
}

/// A guest `sockaddr_in` of an IPv4 address (port 0), in `layout`: what a
/// ping socket's reply came from.
pub fn guest_sockaddr_in(addr: [u8; 4], layout: Layout) -> Vec<u8> {
    let mut g = vec![0u8; SOCKADDR_IN_LEN];
    g[..2].copy_from_slice(&family_bytes(GUEST_AF_INET, SOCKADDR_IN_LEN, layout));
    g[4..8].copy_from_slice(&addr);
    g
}

/// The port a host sockaddr names (network order at offset 2 in both
/// families), 0 for any.
pub fn port(host: &[u8]) -> u16 {
    host.get(2..4).map_or(0, |p| u16::from_be_bytes([p[0], p[1]]))
}

/// A host sockaddr as a Rust address, for the resolver and tests.
pub fn to_socket_addr(host: &[u8]) -> Option<std::net::SocketAddr> {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
    let family = i32::from(u16::from_ne_bytes(host.get(..2)?.try_into().ok()?));
    let port = port(host);
    match family {
        libc::AF_INET if host.len() >= SOCKADDR_IN_LEN => {
            let ip: [u8; 4] = host[4..8].try_into().ok()?;
            Some(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(ip), port)))
        }
        libc::AF_INET6 if host.len() >= SOCKADDR_IN6_LEN => {
            let flow = u32::from_be_bytes(host[4..8].try_into().ok()?);
            let ip: [u8; 16] = host[8..24].try_into().ok()?;
            let scope = u32::from_ne_bytes(host[24..28].try_into().ok()?);
            Some(SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::from(ip), port, flow, scope)))
        }
        _ => None,
    }
}

/// A Rust address as a host sockaddr.
pub fn from_socket_addr(addr: &std::net::SocketAddr) -> Vec<u8> {
    match addr {
        std::net::SocketAddr::V4(a) => {
            let mut h = vec![0u8; SOCKADDR_IN_LEN];
            h[..2].copy_from_slice(&(libc::AF_INET as u16).to_ne_bytes());
            h[2..4].copy_from_slice(&a.port().to_be_bytes());
            h[4..8].copy_from_slice(&a.ip().octets());
            h
        }
        std::net::SocketAddr::V6(a) => {
            let mut h = vec![0u8; SOCKADDR_IN6_LEN];
            h[..2].copy_from_slice(&(libc::AF_INET6 as u16).to_ne_bytes());
            h[2..4].copy_from_slice(&a.port().to_be_bytes());
            h[4..8].copy_from_slice(&a.flowinfo().to_be_bytes());
            h[8..24].copy_from_slice(&a.ip().octets());
            h[24..28].copy_from_slice(&a.scope_id().to_ne_bytes());
            h
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    fn sin43(port: u16, ip: [u8; 4]) -> Vec<u8> {
        let mut b = vec![2, 0];
        b.extend_from_slice(&port.to_be_bytes());
        b.extend_from_slice(&ip);
        b.extend_from_slice(&[0; 8]);
        b
    }

    /// Both layouts of an IPv4 address reach the host as the same
    /// `sockaddr_in`, and go back in the layout they came in.
    #[test]
    fn ipv4_in_both_layouts() {
        let b43 = sin43(80, [127, 0, 0, 1]);
        let mut b44 = b43.clone();
        b44[0] = 16;
        b44[1] = 2;
        let (h43, l43) = from_guest(&b43, 16).unwrap();
        let (h44, l44) = from_guest(&b44, 16).unwrap();
        assert_eq!((l43, l44), (Layout::Bsd43, Layout::Bsd44));
        assert_eq!(h43, h44);
        assert_eq!(to_socket_addr(&h43), Some("127.0.0.1:80".parse::<SocketAddr>().unwrap()));
        assert_eq!(to_guest(&h43, Layout::Bsd43), b43);
        assert_eq!(to_guest(&h43, Layout::Bsd44), b44);
        assert_eq!(port(&h43), 80);
    }

    /// `AF_INET6` (24) in both layouts: the host's family, port, flow
    /// information, address and scope; RFC 2133's 24 bytes without the scope.
    #[test]
    fn ipv6_in_both_layouts() {
        let a: SocketAddr = "[fe80::1%3]:5353".parse().unwrap();
        let host = from_socket_addr(&a);
        let g43 = to_guest(&host, Layout::Bsd43);
        let g44 = to_guest(&host, Layout::Bsd44);
        assert_eq!(g43.len(), SOCKADDR_IN6_LEN);
        assert_eq!(&g43[..2], &[24, 0]);
        assert_eq!(&g44[..2], &[28, 24]);
        assert_eq!(from_guest(&g43, 28).unwrap(), (host.clone(), Layout::Bsd43));
        assert_eq!(from_guest(&g44, 28).unwrap(), (host.clone(), Layout::Bsd44));
        let (old, _) = from_guest(&g43[..24], 24).unwrap();
        assert_eq!(to_socket_addr(&old), Some("[fe80::1]:5353".parse().unwrap()), "no scope");
    }

    /// Other families (`AF_UNIX` = 1 would reach the host's own sockets),
    /// short addresses and a `sa_len` claiming more than was given fail.
    #[test]
    fn other_families_and_short_addresses_fail() {
        let mut un = sin43(0, [0; 4]);
        un[0] = 1;
        assert_eq!(from_guest(&un, 16), Err(SOCE_AFNOSUPPORT), "AF_UNIX");
        assert_eq!(from_guest(&[16, 1, 0, 0], 16), Err(SOCE_AFNOSUPPORT), "BSD 4.4 AF_UNIX");
        assert_eq!(from_guest(&[0x10, 0x02, 0, 0], 4), Err(SOCE_INVAL), "too short");
        assert_eq!(from_guest(&sin43(1, [1; 4])[..15], 15), Err(SOCE_INVAL));
        let mut b44 = sin43(1, [1; 4]);
        b44[0] = 28;
        b44[1] = 2;
        assert_eq!(from_guest(&b44, 16), Err(SOCE_INVAL), "sa_len past the length");
        assert_eq!(from_guest(&[24, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 16), Err(SOCE_INVAL), "a short sockaddr_in6");
        assert_eq!(from_guest(&[2], 1), Err(SOCE_INVAL));
    }

    #[test]
    fn its_error_codes_are_tcpips() {
        assert_eq!((SOCE_INVAL, SOCE_AFNOSUPPORT), (crate::loader::tcpip::SOCE_INVAL, crate::loader::tcpip::SOCE_AFNOSUPPORT));
    }

    #[test]
    fn families_translate() {
        assert_eq!(host_family(GUEST_AF_INET6), Some(libc::AF_INET6));
        assert_eq!(host_family(1), None);
        assert_eq!(guest_family(libc::AF_INET6), Some(24));
        assert_eq!(guest_family(libc::AF_UNIX), None);
        assert_eq!(read_len(100), SOCKADDR_IN6_LEN);
        assert_eq!(guest_sockaddr_in([10, 0, 0, 1], Layout::Bsd44)[..8], [16, 2, 0, 0, 10, 0, 0, 1]);
    }
}
