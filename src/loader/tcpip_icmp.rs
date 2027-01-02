// SPDX-License-Identifier: GPL-3.0-or-later

//! ICMP raw sockets without privileges (ADR-0152).
//!
//! An OS/2 program pings through `socket(AF_INET, SOCK_RAW, IPPROTO_ICMP)`:
//! it sends ICMP messages (`sendto`, without an IP header) and receives
//! whole IP datagrams (`recvfrom`: the IP header, then the ICMP message),
//! as BSD raw sockets do and the OS/2 TCP/IP Programmer's Reference
//! describes. A Linux raw socket needs `CAP_NET_RAW`, which Warpine does
//! not have and must not ask for. Linux's ping sockets (`SOCK_DGRAM` with
//! `IPPROTO_ICMP`, allowed by `net.ipv4.ping_group_range`) send echo
//! requests without privileges, but differ in two ways this module hides:
//!
//! * they receive the ICMP message alone: Warpine puts an IPv4 header in
//!   front (version 4, 20 bytes, the TTL the kernel reports through
//!   `IP_RECVTTL`, protocol ICMP, the sender as source, the socket's own
//!   address as destination, its checksum);
//! * the kernel replaces the echo identifier with the socket's own and
//!   checks it in replies: Warpine notes the identifier the program sent
//!   and puts it back in each echo reply, with the ICMP checksum mended.
//!
//! Only echo requests can be sent and only echo replies (and the errors
//! about them) arrive, which is what a ping needs.
//!
//! ICMPv6 (ADR-0181): `socket(AF_INET6, SOCK_RAW, IPPROTO_ICMPV6)` falls
//! back the same way, to an ICMPv6 ping socket. A raw ICMPv6 socket
//! receives the message without an IPv6 header (RFC 3542 §3), so only the
//! echo identifier is put back, the checksum mended incrementally (RFC
//! 1624: it covers a pseudo-header Warpine does not see).
//!
//! Unverified (Warpine's own): the IP header's id, TOS and flags (0), the
//! destination when the socket is not bound (0.0.0.0), and that a raw ICMP
//! socket falls back only when the kernel refuses the raw one.

/// `IPPROTO_ICMP` and the ICMP message types this module touches.
pub const IPPROTO_ICMP: u32 = 1;
pub const ICMP_ECHOREPLY: u8 = 0;
pub const ICMP_ECHO: u8 = 8;
/// `IPPROTO_ICMPV6` and ICMPv6's echo types (RFC 4443 §4).
pub const IPPROTO_ICMPV6: u32 = 58;
pub const ICMP6_ECHO_REQUEST: u8 = 128;
pub const ICMP6_ECHO_REPLY: u8 = 129;
/// The length of the IPv4 header Warpine writes (no options).
pub const IP_HEADER_LEN: usize = 20;
/// The TTL reported when the kernel gives none.
pub const DEFAULT_TTL: u8 = 64;

/// The Internet checksum (RFC 1071) of `data`: the ones' complement of the
/// ones' complement sum of its 16-bit words, big-endian, an odd last byte
/// padded with zero.
pub fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = data.chunks(2)
        .map(|w| u32::from(u16::from_be_bytes([w[0], *w.get(1).unwrap_or(&0)])))
        .sum();
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// The echo identifier of an ICMP echo request the program sends (the
/// two bytes after type, code and checksum, as written), if it is one.
pub fn echo_ident(icmp: &[u8]) -> Option<[u8; 2]> {
    (icmp.len() >= 8 && (icmp[0] == ICMP_ECHO || icmp[0] == ICMP6_ECHO_REQUEST)).then(|| [icmp[4], icmp[5]])
}

/// An ICMPv6 echo reply with its identifier set back to `ident`, its
/// checksum updated for the change (RFC 1624 eqn. 3); other messages as
/// they are.
pub fn icmp6_message(icmp: &[u8], ident: Option<[u8; 2]>) -> Vec<u8> {
    let mut msg = icmp.to_vec();
    if let Some(id) = ident && msg.len() >= 8 && msg[0] == ICMP6_ECHO_REPLY && msg[4..6] != id {
        let old_id = u32::from(u16::from_be_bytes([msg[4], msg[5]]));
        let old_sum = u32::from(u16::from_be_bytes([msg[2], msg[3]]));
        // HC' = ~(~HC + ~m + m')
        let mut sum = u32::from(!(old_sum as u16)) + u32::from(!(old_id as u16)) + u32::from(u16::from_be_bytes(id));
        while sum > 0xFFFF { sum = (sum & 0xFFFF) + (sum >> 16); }
        msg[4..6].copy_from_slice(&id);
        msg[2..4].copy_from_slice(&(!(sum as u16)).to_be_bytes());
    }
    msg
}

/// What a raw socket would have received: an IPv4 header (`src` to `dst`,
/// `ttl`) before `icmp`, the echo reply's identifier set back to `ident`
/// (the one the program sent) with its checksum mended.
pub fn raw_datagram(icmp: &[u8], src: [u8; 4], dst: [u8; 4], ttl: u8, ident: Option<[u8; 2]>) -> Vec<u8> {
    let mut msg = icmp.to_vec();
    if let Some(id) = ident && msg.len() >= 8 && msg[0] == ICMP_ECHOREPLY && msg[4..6] != id {
        msg[4..6].copy_from_slice(&id);
        msg[2..4].copy_from_slice(&[0, 0]);
        let sum = checksum(&msg);
        msg[2..4].copy_from_slice(&sum.to_be_bytes());
    }
    let total = (IP_HEADER_LEN + msg.len()).min(u16::MAX as usize) as u16;
    let mut ip = [0u8; IP_HEADER_LEN];
    ip[0] = 0x45; // version 4, 5 words
    ip[2..4].copy_from_slice(&total.to_be_bytes());
    ip[8] = ttl;
    ip[9] = IPPROTO_ICMP as u8;
    ip[12..16].copy_from_slice(&src);
    ip[16..20].copy_from_slice(&dst);
    let sum = checksum(&ip);
    ip[10..12].copy_from_slice(&sum.to_be_bytes());
    let mut out = ip.to_vec();
    out.extend_from_slice(&msg);
    out
}

/// A socket that stands for a raw ICMP socket.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PingSocket {
    /// The identifier of the last echo request the program sent.
    pub ident: Option<[u8; 2]>,
    /// An ICMPv6 one (its messages have no IP header put before them).
    pub v6: bool,
}

/// Open a Linux ping socket (close-on-exec) with `IP_RECVTTL` on; the
/// descriptor, or the `errno` it failed with.
pub fn open_ping_socket() -> Result<i32, i32> {
    // SAFETY: plain socket(2) with constant arguments.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::IPPROTO_ICMP) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EACCES));
    }
    let on: libc::c_int = 1;
    // SAFETY: `on` is a live c_int whose size is passed.
    unsafe {
        libc::setsockopt(fd, libc::IPPROTO_IP, libc::IP_RECVTTL, &on as *const _ as *const libc::c_void,
                         std::mem::size_of::<libc::c_int>() as libc::socklen_t);
    }
    Ok(fd)
}

/// Open a Linux ICMPv6 ping socket (close-on-exec); the descriptor, or the
/// `errno` it failed with.
pub fn open_ping_socket6() -> Result<i32, i32> {
    // SAFETY: plain socket(2) with constant arguments.
    let fd = unsafe { libc::socket(libc::AF_INET6, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::IPPROTO_ICMPV6) };
    if fd < 0 { return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EACCES)); }
    Ok(fd)
}

/// One message from ICMPv6 ping socket `fd`: the message and its sender
/// as a host sockaddr; the `errno` on failure.
pub fn receive6(fd: i32, max: usize, flags: i32) -> Result<(Vec<u8>, Vec<u8>), i32> {
    let mut buf = vec![0u8; max.max(1)];
    // SAFETY: zeroed plain-old-data storage.
    let mut from: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    // SAFETY: `buf` and `from` are live buffers whose sizes are passed.
    let n = unsafe { libc::recvfrom(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), flags,
                                    &mut from as *mut _ as *mut libc::sockaddr, &mut len) };
    if n < 0 { return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)); }
    buf.truncate(n as usize);
    let len = (len as usize).min(std::mem::size_of::<libc::sockaddr_storage>());
    // SAFETY: `from` is a live local of at least `len` bytes.
    let addr = unsafe { std::slice::from_raw_parts(&from as *const _ as *const u8, len) }.to_vec();
    Ok((buf, addr))
}

/// One message from ping socket `fd` (`flags` as `recv`'s): the ICMP
/// message, its sender and the TTL it arrived with; the `errno` on failure.
pub fn receive(fd: i32, max: usize, flags: i32) -> Result<(Vec<u8>, [u8; 4], u8), i32> {
    let mut buf = vec![0u8; max.max(1)];
    // SAFETY: an all-zero sockaddr_in is valid.
    let mut from: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    let mut control = [0u8; 64];
    let mut iov = libc::iovec { iov_base: buf.as_mut_ptr() as *mut libc::c_void, iov_len: buf.len() };
    // SAFETY: every pointer names a live local buffer with its length.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_name = &mut from as *mut _ as *mut libc::c_void;
    msg.msg_namelen = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
    msg.msg_controllen = control.len() as _;
    // SAFETY: `msg` describes the buffers above.
    let n = unsafe { libc::recvmsg(fd, &mut msg, flags) };
    if n < 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO));
    }
    buf.truncate(n as usize);
    let mut ttl = DEFAULT_TTL;
    // SAFETY: the CMSG macros walk the control buffer recvmsg filled in.
    unsafe {
        let mut c = libc::CMSG_FIRSTHDR(&msg);
        while !c.is_null() {
            if (*c).cmsg_level == libc::IPPROTO_IP && (*c).cmsg_type == libc::IP_TTL {
                let v = std::ptr::read_unaligned(libc::CMSG_DATA(c) as *const libc::c_int);
                ttl = v.clamp(0, 255) as u8;
            }
            c = libc::CMSG_NXTHDR(&msg, c);
        }
    }
    Ok((buf, from.sin_addr.s_addr.to_ne_bytes(), ttl))
}

/// The local address of socket `fd` (0.0.0.0 when unbound).
pub fn local_address(fd: i32) -> [u8; 4] {
    // SAFETY: an all-zero sockaddr_in is valid.
    let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
    // SAFETY: `addr` is a live sockaddr_in whose size is passed.
    let rc = unsafe { libc::getsockname(fd, &mut addr as *mut _ as *mut libc::sockaddr, &mut len) };
    if rc == 0 { addr.sin_addr.s_addr.to_ne_bytes() } else { [0; 4] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_rfc_1071s() {
        // RFC 1071's example words 0001 f203 f4f5 f6f7 sum to ddf2.
        assert_eq!(checksum(&[0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7]), !0xddf2);
        // A message with its checksum in place sums to zero.
        let mut m = vec![8, 0, 0, 0, 0x12, 0x34, 0, 1, b'a', b'b', b'c'];
        let s = checksum(&m);
        m[2..4].copy_from_slice(&s.to_be_bytes());
        assert_eq!(checksum(&m), 0);
    }

    /// An ICMPv6 echo reply gets the program's identifier back, its
    /// checksum updated so it still sums as before the change.
    #[test]
    fn an_icmpv6_reply_gets_the_programs_identifier() {
        let reply = [ICMP6_ECHO_REPLY, 0, 0x12, 0x34, 0x00, 0x07, 0x00, 0x01, b'v', b'6'];
        let out = icmp6_message(&reply, Some([0xAB, 0xCD]));
        assert_eq!(&out[4..6], &[0xAB, 0xCD]);
        // The ones' complement sum over the message (with the checksum) is
        // unchanged by the update: pseudo-header + message still checks.
        assert_eq!(checksum(&out), checksum(&reply));
        assert_eq!(&out[6..], &reply[6..]);
        let other = [1u8, 4, 0, 0, 0, 0, 0, 0];
        assert_eq!(icmp6_message(&other, Some([1, 2])), other);
        assert_eq!(echo_ident(&[ICMP6_ECHO_REQUEST, 0, 0, 0, 0x55, 0x66, 0, 1]), Some([0x55, 0x66]));
    }

    #[test]
    fn echo_requests_give_their_identifier() {
        assert_eq!(echo_ident(&[8, 0, 0, 0, 0xAB, 0xCD, 0, 1]), Some([0xAB, 0xCD]));
        assert_eq!(echo_ident(&[0, 0, 0, 0, 0xAB, 0xCD, 0, 1]), None, "not a request");
        assert_eq!(echo_ident(&[8, 0, 0]), None, "too short");
    }

    #[test]
    fn a_reply_becomes_an_ip_datagram_with_the_programs_identifier() {
        // An echo reply as the kernel delivers it, with its own identifier.
        let mut reply = vec![ICMP_ECHOREPLY, 0, 0, 0, 0x00, 0x07, 0x00, 0x03, b'p', b'i', b'n', b'g'];
        let s = checksum(&reply);
        reply[2..4].copy_from_slice(&s.to_be_bytes());
        let d = raw_datagram(&reply, [127, 0, 0, 1], [10, 0, 0, 2], 63, Some([0xAB, 0xCD]));
        assert_eq!(d.len(), IP_HEADER_LEN + reply.len());
        assert_eq!(d[0], 0x45);
        assert_eq!(u16::from_be_bytes([d[2], d[3]]) as usize, d.len());
        assert_eq!((d[8], d[9]), (63, 1), "TTL and protocol");
        assert_eq!(&d[12..16], &[127, 0, 0, 1]);
        assert_eq!(&d[16..20], &[10, 0, 0, 2]);
        assert_eq!(checksum(&d[..IP_HEADER_LEN]), 0, "the header's checksum");
        let icmp = &d[IP_HEADER_LEN..];
        assert_eq!(&icmp[4..6], &[0xAB, 0xCD], "the program's identifier back");
        assert_eq!(&icmp[6..], &reply[6..], "sequence and data kept");
        assert_eq!(checksum(icmp), 0, "the ICMP checksum mended");
        // Other messages pass unchanged.
        let other = [3u8, 1, 0, 0, 0, 0, 0, 0];
        assert_eq!(&raw_datagram(&other, [1, 2, 3, 4], [0; 4], 64, Some([1, 2]))[IP_HEADER_LEN..], &other);
    }

    /// A ping socket round trip to the loopback address, when the host
    /// allows ping sockets (`net.ipv4.ping_group_range`).
    #[test]
    fn a_ping_socket_reaches_the_loopback_address() {
        let Ok(fd) = open_ping_socket() else { return };
        let mut req = vec![ICMP_ECHO, 0, 0, 0, 0x12, 0x34, 0x00, 0x01, b'w', b'a', b'r', b'p'];
        let s = checksum(&req);
        req[2..4].copy_from_slice(&s.to_be_bytes());
        // SAFETY: an all-zero sockaddr_in is valid.
        let mut to: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        to.sin_family = libc::AF_INET as libc::sa_family_t;
        to.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
        // SAFETY: live buffers with their lengths.
        let sent = unsafe { libc::sendto(fd, req.as_ptr() as *const libc::c_void, req.len(), 0,
                                         &to as *const _ as *const libc::sockaddr,
                                         std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t) };
        assert_eq!(sent as usize, req.len());
        let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: one live pollfd.
        assert_eq!(unsafe { libc::poll(&mut pfd, 1, 2000) }, 1, "a reply within 2 s");
        let (icmp, from, ttl) = receive(fd, 1500, 0).unwrap();
        assert_eq!(icmp[0], ICMP_ECHOREPLY);
        assert_eq!(&icmp[8..], b"warp");
        assert_eq!(from, [127, 0, 0, 1]);
        assert!(ttl > 0);
        let d = raw_datagram(&icmp, from, local_address(fd), ttl, echo_ident(&req));
        assert_eq!(&d[IP_HEADER_LEN + 4..IP_HEADER_LEN + 6], &[0x12, 0x34]);
        // SAFETY: closing our own descriptor.
        unsafe { libc::close(fd) };
    }
}
