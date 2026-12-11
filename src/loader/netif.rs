// SPDX-License-Identifier: GPL-3.0-or-later
//
// The interface list a 32-bit program asks SO32DLL's `ioctl` for
// (ADR-0181): `SIOCGIFCONF`, `SIOCGIFADDR`, `SIOCGIFFLAGS`,
// `SIOCGIFNETMASK` and `SIOCGIFBRDADDR` from the host's interfaces
// (`getifaddrs`), IPv4 as OS/2 had it.
//
// Open Watcom's `h/os2/sys/sockio.h` numbers them `_IOWR('i', 33 …)`
// (`SIOCGIFADDR` 33, `SIOCGIFBRDADDR` 35, `SIOCGIFCONF` 36,
// `SIOCGIFNETMASK` 37, `SIOCGIFFLAGS` 17), and the older `OSIOCGIF*`
// 13, 18, 20, 21 the BSD 4.3 sockaddr (`osockaddr`). `net/if.h`: a
// `struct ifreq` is a 16-byte name and a 16-byte union (a sockaddr, or
// `ifr_flags`, a `long`), packed; a `struct ifconf` is `ifc_len` (a
// `long`) and `ifc_buf` (a 32-bit pointer). The flags are `net/if.h`'s
// `IFF_*`. `SIOCGIFMTU` has no number in those headers: Warpine gives it
// its own, `_IOWR('i', 120, struct ifreq)` (ADR-0181 addendum,
// unverified), its value `ifr_mtu`, an `int` at the union's start, from
// the host (`SIOCGIFMTU` on a Unix socket). Not offered: `SIOCGIFMETRIC`,
// `SIOCGIFDSTADDR`.

use super::sockaddr::{guest_sockaddr_in, Layout};

/// `IFNAMSIZ`.
pub const IFNAMSIZ: usize = 16;
/// `sizeof(struct ifreq)`.
pub const IFREQ_LEN: usize = 32;
/// `sizeof(struct ifconf)` in a 32-bit program.
pub const IFCONF_LEN: usize = 8;
/// Most interface addresses listed.
pub const MAX_INTERFACES: usize = 256;

// `net/if.h`'s flags (those Linux has too).
pub const IFF_UP: u32 = 0x1;
pub const IFF_BROADCAST: u32 = 0x2;
pub const IFF_DEBUG: u32 = 0x4;
pub const IFF_LOOPBACK: u32 = 0x8;
pub const IFF_POINTOPOINT: u32 = 0x10;
pub const IFF_RUNNING: u32 = 0x40;
pub const IFF_NOARP: u32 = 0x80;
pub const IFF_PROMISC: u32 = 0x100;
pub const IFF_ALLMULTI: u32 = 0x200;
pub const IFF_MULTICAST: u32 = 0x800;

/// One IPv4 address of a host interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    /// `net/if.h`'s `IFF_*`.
    pub flags: u32,
    pub addr: [u8; 4],
    pub netmask: [u8; 4],
    pub broadcast: Option<[u8; 4]>,
    /// Its MTU, when the host gives it.
    pub mtu: Option<u32>,
}

/// What an interface request asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfRequest { Conf, Addr, Flags, Netmask, Broadcast, Mtu }

/// Warpine's own number for `SIOCGIFMTU` in the `'i'` group (ADR-0181
/// addendum; no public OS/2 header we may use numbers it).
pub const SIOCGIFMTU_NUMBER: u32 = 120;

/// The interface request `cmd` names (by its group and number, as
/// `socket_ioctl` matches), and whether it is an `OSIOCGIF*` one, whose
/// sockaddrs are BSD 4.3's.
pub fn interface_ioctl(cmd: u32) -> Option<(IfRequest, bool)> {
    if (cmd >> 8) & 0xFF != u32::from(b'i') { return None; }
    Some(match cmd & 0xFF {
        33 => (IfRequest::Addr, false),
        35 => (IfRequest::Broadcast, false),
        36 => (IfRequest::Conf, false),
        37 => (IfRequest::Netmask, false),
        17 => (IfRequest::Flags, false),
        13 => (IfRequest::Addr, true),
        18 => (IfRequest::Broadcast, true),
        20 => (IfRequest::Conf, true),
        21 => (IfRequest::Netmask, true),
        SIOCGIFMTU_NUMBER => (IfRequest::Mtu, false),
        _ => return None,
    })
}

/// Linux's interface flags as `net/if.h`'s: the same bits but for
/// `IFF_MULTICAST` (Linux's 0x1000); the rest left out.
pub fn os2_flags(linux: u32) -> u32 {
    const SAME: u32 = IFF_UP | IFF_BROADCAST | IFF_DEBUG | IFF_LOOPBACK | IFF_POINTOPOINT
        | IFF_RUNNING | IFF_NOARP | IFF_PROMISC | IFF_ALLMULTI;
    let mut f = linux & SAME;
    if linux & libc::IFF_MULTICAST as u32 != 0 { f |= IFF_MULTICAST; }
    f
}

/// A `struct ifreq` of interface `name` (cut to 15 bytes and a NUL) and
/// its union's bytes.
pub fn ifreq(name: &str, value: &[u8]) -> [u8; IFREQ_LEN] {
    let mut r = [0u8; IFREQ_LEN];
    let n = name.len().min(IFNAMSIZ - 1);
    r[..n].copy_from_slice(&name.as_bytes()[..n]);
    let v = value.len().min(IFREQ_LEN - IFNAMSIZ);
    r[IFNAMSIZ..IFNAMSIZ + v].copy_from_slice(&value[..v]);
    r
}

/// `SIOCGIFCONF`'s array: an `ifreq` with its address for each interface
/// address, as many whole ones as `room` bytes hold.
pub fn ifconf_entries(ifaces: &[Interface], layout: Layout, room: usize) -> Vec<u8> {
    ifaces.iter().take(room / IFREQ_LEN)
        .flat_map(|i| ifreq(&i.name, &guest_sockaddr_in(i.addr, layout)))
        .collect()
}

/// The union's bytes for request `req` on `iface`; None for a broadcast
/// address the interface has not.
pub fn ifreq_value(iface: &Interface, req: IfRequest, layout: Layout) -> Option<Vec<u8>> {
    Some(match req {
        IfRequest::Addr => guest_sockaddr_in(iface.addr, layout),
        IfRequest::Netmask => guest_sockaddr_in(iface.netmask, layout),
        IfRequest::Broadcast => guest_sockaddr_in(iface.broadcast?, layout),
        IfRequest::Flags => iface.flags.to_le_bytes().to_vec(),
        IfRequest::Mtu => iface.mtu?.to_le_bytes().to_vec(),
        IfRequest::Conf => return None,
    })
}

/// The interface named by an `ifreq`'s name field (up to its NUL).
pub fn find<'a>(ifaces: &'a [Interface], name_field: &[u8]) -> Option<&'a Interface> {
    let end = name_field.iter().take(IFNAMSIZ).position(|&b| b == 0).unwrap_or(name_field.len().min(IFNAMSIZ));
    let name = &name_field[..end];
    // A name is listed cut to IFNAMSIZ - 1 bytes; it is found by that.
    ifaces.iter().find(|i| &i.name.as_bytes()[..i.name.len().min(IFNAMSIZ - 1)] == name)
}

/// The host's interfaces' IPv4 addresses (`getifaddrs`), at most
/// `MAX_INTERFACES`.
pub fn host_interfaces() -> Vec<Interface> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `list` receives a list freed below.
    if unsafe { libc::getifaddrs(&mut list) } != 0 { return Vec::new(); }
    let v4 = |sa: *const libc::sockaddr| -> Option<[u8; 4]> {
        // SAFETY: a non-null sockaddr of the list, read as sockaddr_in only
        // when its family says it is one.
        unsafe {
            if sa.is_null() || i32::from((*sa).sa_family) != libc::AF_INET { return None; }
            Some((*(sa as *const libc::sockaddr_in)).sin_addr.s_addr.to_ne_bytes())
        }
    };
    let mut out = Vec::new();
    let mut p = list;
    while !p.is_null() && out.len() < MAX_INTERFACES {
        // SAFETY: an entry of the list getifaddrs returned, not yet freed.
        let ifa = unsafe { &*p };
        if let Some(addr) = v4(ifa.ifa_addr) && !ifa.ifa_name.is_null() {
            // SAFETY: a NUL-terminated name getifaddrs allocated.
            let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }.to_string_lossy().into_owned();
            let broadcast = if ifa.ifa_flags & libc::IFF_BROADCAST as u32 != 0 { v4(ifa.ifa_ifu) } else { None };
            let mtu = host_mtu(&name);
            out.push(Interface { name, flags: os2_flags(ifa.ifa_flags), addr, netmask: v4(ifa.ifa_netmask).unwrap_or([0; 4]), broadcast, mtu });
        }
        p = ifa.ifa_next;
    }
    // SAFETY: the list getifaddrs returned, freed once.
    unsafe { libc::freeifaddrs(list) };
    out
}

/// Interface `name`'s MTU from the host: `SIOCGIFMTU` on a Unix datagram
/// socket (Linux answers interface requests on any socket, so a package
/// without network gets its own namespace's).
fn host_mtu(name: &str) -> Option<u32> {
    if name.len() >= libc::IFNAMSIZ { return None; }
    // SAFETY: a socket of our own, closed below; `req` is an ifreq whose
    // name is NUL-terminated (zeroed, then at most IFNAMSIZ - 1 bytes).
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 { return None; }
        let mut req: libc::ifreq = std::mem::zeroed();
        for (d, &b) in req.ifr_name.iter_mut().zip(name.as_bytes()) { *d = b as libc::c_char; }
        let rc = libc::ioctl(fd, libc::SIOCGIFMTU, &mut req);
        libc::close(fd);
        (rc == 0).then(|| u32::try_from(req.ifr_ifru.ifru_mtu).ok()).flatten()
    }
}

/// The host's interfaces' names and indexes (`getifaddrs`' link-layer
/// entries), for TCPIP64's `if_nametoindex` / `if_indextoname`; at most
/// `MAX_INTERFACES`.
pub fn host_interface_indexes() -> Vec<(String, u32)> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `list` receives a list freed below.
    if unsafe { libc::getifaddrs(&mut list) } != 0 { return Vec::new(); }
    let mut out: Vec<(String, u32)> = Vec::new();
    let mut p = list;
    while !p.is_null() && out.len() < MAX_INTERFACES {
        // SAFETY: an entry of the list getifaddrs returned, not yet freed.
        let ifa = unsafe { &*p };
        // SAFETY: a non-null sockaddr of the list, read as sockaddr_ll only
        // when its family says it is one; the name is NUL-terminated.
        unsafe {
            if !ifa.ifa_addr.is_null() && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_PACKET && !ifa.ifa_name.is_null() {
                let index = (*(ifa.ifa_addr as *const libc::sockaddr_ll)).sll_ifindex;
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                if let Ok(index) = u32::try_from(index) && !out.iter().any(|(n, _)| *n == name) {
                    out.push((name, index));
                }
            }
        }
        p = ifa.ifa_next;
    }
    // SAFETY: the list getifaddrs returned, freed once.
    unsafe { libc::freeifaddrs(list) };
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lo() -> Interface {
        Interface { name: "lo".into(), flags: IFF_UP | IFF_LOOPBACK | IFF_RUNNING, addr: [127, 0, 0, 1], netmask: [255, 0, 0, 0], broadcast: None, mtu: Some(65536) }
    }
    fn eth() -> Interface {
        Interface { name: "enp3s0-with-a-long-name".into(), flags: IFF_UP | IFF_BROADCAST, addr: [192, 0, 2, 5], netmask: [255, 255, 255, 0], broadcast: Some([192, 0, 2, 255]), mtu: None }
    }

    #[test]
    fn requests_are_open_watcoms_numbers() {
        assert_eq!(interface_ioctl(0xC0206921), Some((IfRequest::Addr, false)), "SIOCGIFADDR");
        assert_eq!(interface_ioctl(0xC0086924), Some((IfRequest::Conf, false)), "SIOCGIFCONF");
        assert_eq!(interface_ioctl(0xC0206911), Some((IfRequest::Flags, false)));
        assert_eq!(interface_ioctl(0xC0206915), Some((IfRequest::Netmask, true)), "OSIOCGIFNETMASK");
        assert_eq!(interface_ioctl(0x8004667E), None, "FIONBIO");
    }

    #[test]
    fn flags_follow_net_if_h() {
        assert_eq!(os2_flags(libc::IFF_UP as u32 | libc::IFF_MULTICAST as u32 | libc::IFF_LOOPBACK as u32), IFF_UP | IFF_MULTICAST | IFF_LOOPBACK);
        assert_eq!(os2_flags(libc::IFF_DYNAMIC as u32), 0);
    }

    /// Whole `ifreq`s that fit, each a name and a `sockaddr_in` in the
    /// layout given; names cut to 15 bytes.
    #[test]
    fn ifconf_lists_whole_entries() {
        let list = [lo(), eth()];
        let all = ifconf_entries(&list, Layout::Bsd43, 100);
        assert_eq!(all.len(), 64);
        assert_eq!(&all[..3], b"lo\0");
        assert_eq!(&all[16..24], &[2, 0, 0, 0, 127, 0, 0, 1]);
        assert_eq!(&all[32..47], b"enp3s0-with-a-l");
        assert_eq!(all[47], 0);
        assert_eq!(ifconf_entries(&list, Layout::Bsd44, 63).len(), 32, "one whole entry");
        assert_eq!(&ifconf_entries(&list, Layout::Bsd44, 32)[16..18], &[16, 2]);
        assert!(find(&list, b"enp3s0-with-a-l\0").is_some(), "found by its cut name");
        assert!(find(&list, b"eth9\0").is_none());
    }

    #[test]
    fn ifreq_values() {
        assert_eq!(ifreq_value(&eth(), IfRequest::Broadcast, Layout::Bsd43).unwrap()[4..8], [192, 0, 2, 255]);
        assert_eq!(ifreq_value(&lo(), IfRequest::Broadcast, Layout::Bsd43), None);
        assert_eq!(ifreq_value(&lo(), IfRequest::Netmask, Layout::Bsd43).unwrap()[4..8], [255, 0, 0, 0]);
        assert_eq!(ifreq_value(&lo(), IfRequest::Flags, Layout::Bsd43).unwrap(), (IFF_UP | IFF_LOOPBACK | IFF_RUNNING).to_le_bytes());
        assert!(host_interfaces().iter().any(|i| i.addr == [127, 0, 0, 1] && i.flags & IFF_LOOPBACK != 0), "the host's loopback");
    }

    /// `SIOCGIFMTU` (Warpine's own number, ADR-0181 addendum): `ifr_mtu`,
    /// an `int`, from the host; none for an interface without one.
    #[test]
    fn the_mtu_request() {
        assert_eq!(interface_ioctl(0xC020_6978), Some((IfRequest::Mtu, false)), "SIOCGIFMTU");
        assert_eq!(ifreq_value(&lo(), IfRequest::Mtu, Layout::Bsd44).unwrap(), 65536u32.to_le_bytes());
        assert_eq!(ifreq_value(&eth(), IfRequest::Mtu, Layout::Bsd44), None);
        assert!(host_interfaces().iter().filter(|i| i.flags & IFF_LOOPBACK != 0).all(|i| i.mtu.is_some_and(|m| m >= 576)),
                "the host's loopback has an MTU");
        assert_eq!(host_mtu("no-such-interface"), None);
    }
}
