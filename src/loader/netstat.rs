// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The kernel's network tables TCPIP32's `os2_ioctl` gives (IBM's *TCP/IP
//! Programming Reference*, `os2_ioctl()`; round eight C6): `SIOSTATIF` /
//! `SIOSTATIF42` the interfaces' statistics (`struct ifmib`), `SIOSTATARP`
//! the ARP table (`struct oarptab`s), `SIOSTATRT` the routing table
//! (`struct rtentries`), read from the host's `/proc/net/dev`,
//! `/proc/net/arp`, `/proc/net/route` and `/sys/class/net`.
//!
//! The layouts are Open Watcom's OS/2 headers', all packed:
//! `h/os2/net/if.h` (`iftable`: index, a 45-byte description, type, MTU,
//! a 6-byte physical address, operational status, then thirteen 32-bit
//! counters; `ifmib`: a count and 42 of them), `h/os2/netinet/if_ether.h`
//! (`oarptab`: address, Ethernet address, timer, flags, a pointer, `rcf`,
//! eight `rseg` words, milliseconds, interface) and `h/os2/net/route.h`
//! (`ortentry`: hash, destination, gateway, flags, reference count, use,
//! a pointer, four metrics; `rtentries`: host and network counts and 512
//! of them).
//!
//! The parsers are pure and bounded: the host's files are read whole up to
//! `MAX_TABLE_FILE` and every field is checked (fuzzed as `net_tables`).

/// Most bytes of one `/proc/net` file read.
pub const MAX_TABLE_FILE: usize = 256 * 1024;
/// `IFMIB_ENTRIES`, the interfaces an `ifmib` holds.
pub const IFMIB_ENTRIES: usize = 42;
/// `RTENTRY_COUNT`, the routes a `rtentries` holds.
pub const RTENTRY_COUNT: usize = 512;
/// Most ARP entries given.
pub const MAX_ARP_ENTRIES: usize = 512;
/// `sizeof(struct iftable)`, `struct oarptab`, `struct ortentry` (packed).
pub const IFTABLE_LEN: usize = 111;
pub const OARPTAB_LEN: usize = 40;
pub const ORTENTRY_LEN: usize = 64;
/// The counts ahead of the tables: `ifNumber`; `hostcount`, `netcount`.
pub const IFMIB_HEADER_LEN: usize = 2;
pub const RTENTRIES_HEADER_LEN: usize = 4;
/// `iftDescr`'s size.
const DESCR_LEN: usize = 45;
/// `iftOperStatus`: `OPERSTATUS_UP`, `OPERSTATUS_DOWN`.
const OPERSTATUS_UP: u16 = 1;
const OPERSTATUS_DOWN: u16 = 2;
/// `iftType`: RFC 1213's `ethernet-csmacd` and `softwareLoopback`.
const IFTYPE_ETHERNET: u16 = 6;
const IFTYPE_LOOPBACK: u16 = 24;
/// `net/if.h`'s `IFF_UP`, `IFF_LOOPBACK`, `IFF_RUNNING` (Linux's alike).
const IFF_UP: u32 = 0x1;
const IFF_LOOPBACK: u32 = 0x8;
const IFF_RUNNING: u32 = 0x40;
/// BSD 4.4's `sockaddr_in` in an `ortentry`: its length and `AF_INET`.
const SOCKADDR_LEN: usize = 16;
const AF_INET: u8 = 2;
/// `/proc/net/dev`'s columns: received bytes, packets, errors, drops,
/// FIFO, frame, compressed, multicast, then sent bytes, packets, errors,
/// drops.
const DEV_COLUMNS: usize = 16;

/// One interface's statistics, as the host gives them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IfStats {
    pub name: String,
    pub index: u32,
    pub flags: u32,
    pub mtu: u32,
    pub mac: [u8; 6],
    /// Its speed in Mbit/s, when the host knows it.
    pub speed_mbps: u32,
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub rx_errors: u64,
    pub rx_dropped: u64,
    pub rx_multicast: u64,
    pub tx_bytes: u64,
    pub tx_packets: u64,
    pub tx_errors: u64,
    pub tx_dropped: u64,
}

/// One ARP entry: address, Ethernet address, flags (`ATF_*`, Linux's and
/// BSD's alike), interface name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArpEntry {
    pub addr: [u8; 4],
    pub mac: [u8; 6],
    pub flags: u8,
    pub device: String,
}

/// One IPv4 route: destination, gateway, flags (`RTF_*`, Linux's and
/// BSD's alike), reference count, use, metric, interface name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub dest: [u8; 4],
    pub gateway: [u8; 4],
    pub flags: u16,
    pub refcnt: u16,
    pub uses: u32,
    pub metric: u32,
    pub device: String,
}

/// An interface name the kernel could give: 1–15 bytes, none of them a
/// slash, a space or a control; not `.` or `..` (it names a `/sys` path).
pub fn is_interface_name(name: &str) -> bool {
    (1..16).contains(&name.len()) && name != "." && name != ".."
        && name.bytes().all(|b| b.is_ascii_graphic() && b != b'/')
}

fn lines(text: &[u8]) -> impl Iterator<Item = &str> {
    let text = &text[..text.len().min(MAX_TABLE_FILE)];
    text.split(|&b| b == b'\n').filter_map(|l| std::str::from_utf8(l).ok())
}

/// `/proc/net/dev`'s interfaces: their names and counters, at most
/// `IFMIB_ENTRIES`.
pub fn parse_net_dev(text: &[u8]) -> Vec<IfStats> {
    let mut out = Vec::new();
    for line in lines(text) {
        if out.len() >= IFMIB_ENTRIES { break; }
        let Some((name, rest)) = line.split_once(':') else { continue };
        let name = name.trim();
        let n: Vec<u64> = rest.split_ascii_whitespace().map_while(|f| f.parse().ok()).collect();
        if !is_interface_name(name) || n.len() < DEV_COLUMNS { continue; }
        out.push(IfStats {
            name: name.to_string(),
            rx_bytes: n[0], rx_packets: n[1], rx_errors: n[2], rx_dropped: n[3], rx_multicast: n[7],
            tx_bytes: n[8], tx_packets: n[9], tx_errors: n[10], tx_dropped: n[11],
            ..IfStats::default()
        });
    }
    out
}

/// An Ethernet address `aa:bb:cc:dd:ee:ff`.
pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() != 6 { return None; }
    let mut mac = [0u8; 6];
    for (b, p) in mac.iter_mut().zip(parts) {
        if p.is_empty() || p.len() > 2 { return None; }
        *b = u8::from_str_radix(p, 16).ok()?;
    }
    Some(mac)
}

fn parse_hex(text: &str) -> Option<u32> {
    u32::from_str_radix(text.trim_start_matches("0x").trim_start_matches("0X"), 16).ok()
}

/// `/proc/net/arp`'s entries (after its heading), at most
/// `MAX_ARP_ENTRIES`.
pub fn parse_net_arp(text: &[u8]) -> Vec<ArpEntry> {
    let mut out = Vec::new();
    for line in lines(text).skip(1) {
        if out.len() >= MAX_ARP_ENTRIES { break; }
        let f: Vec<&str> = line.split_ascii_whitespace().collect();
        let [ip, _, flags, mac, _, device] = f[..] else { continue };
        let (Ok(addr), Some(flags), Some(mac)) = (ip.parse::<std::net::Ipv4Addr>(), parse_hex(flags), parse_mac(mac)) else { continue };
        if !is_interface_name(device) { continue; }
        out.push(ArpEntry { addr: addr.octets(), mac, flags: flags as u8, device: device.to_string() });
    }
    out
}

/// `/proc/net/route`'s IPv4 routes (after its heading), at most
/// `RTENTRY_COUNT`: its addresses are the network-order bytes written as
/// a host-order (little-endian) hex number.
pub fn parse_net_route(text: &[u8]) -> Vec<Route> {
    let mut out = Vec::new();
    for line in lines(text).skip(1) {
        if out.len() >= RTENTRY_COUNT { break; }
        let f: Vec<&str> = line.split_ascii_whitespace().collect();
        if f.len() < 8 || !is_interface_name(f[0]) { continue; }
        let (Some(dest), Some(gateway), Some(flags)) = (parse_hex(f[1]), parse_hex(f[2]), parse_hex(f[3])) else { continue };
        let (Ok(refcnt), Ok(uses), Ok(metric)) = (f[4].parse::<u32>(), f[5].parse::<u32>(), f[6].parse::<u32>()) else { continue };
        out.push(Route {
            dest: dest.to_le_bytes(), gateway: gateway.to_le_bytes(),
            flags: flags as u16, refcnt: refcnt.min(u32::from(u16::MAX)) as u16, uses, metric,
            device: f[0].to_string(),
        });
    }
    out
}

/// The index of interface `name` among `indexes`, as a `short`; 0 when it
/// has none.
fn index_of(indexes: &[(String, u32)], name: &str) -> u16 {
    indexes.iter().find(|(n, _)| n == name).map_or(0, |&(_, i)| u16::try_from(i).unwrap_or(0))
}

/// An `iftable` entry of `s`: counters as 32-bit SNMP counters (wrapping),
/// the MTU and the speed held to their fields.
fn iftable(s: &IfStats) -> [u8; IFTABLE_LEN] {
    let mut e = [0u8; IFTABLE_LEN];
    let mut at = 0;
    let mut put = |bytes: &[u8]| { e[at..at + bytes.len()].copy_from_slice(bytes); at += bytes.len(); };
    put(&u16::try_from(s.index).unwrap_or(0).to_le_bytes());
    let mut descr = [0u8; DESCR_LEN];
    let name = s.name.as_bytes();
    descr[..name.len().min(DESCR_LEN - 1)].copy_from_slice(&name[..name.len().min(DESCR_LEN - 1)]);
    put(&descr);
    put(&(if s.flags & IFF_LOOPBACK != 0 { IFTYPE_LOOPBACK } else { IFTYPE_ETHERNET }).to_le_bytes());
    put(&(s.mtu.min(i16::MAX as u32) as u16).to_le_bytes());
    put(&s.mac);
    let up = s.flags & (IFF_UP | IFF_RUNNING) == IFF_UP | IFF_RUNNING;
    put(&(if up { OPERSTATUS_UP } else { OPERSTATUS_DOWN }).to_le_bytes());
    let speed = u64::from(s.speed_mbps).saturating_mul(1_000_000).min(u64::from(u32::MAX));
    let unicast_in = s.rx_packets.saturating_sub(s.rx_multicast);
    for v in [speed, 0, s.rx_bytes, s.tx_bytes, s.tx_dropped, s.rx_dropped, s.rx_errors, s.tx_errors, 0,
              unicast_in, s.tx_packets, s.rx_multicast, 0] {
        put(&(v as u32).to_le_bytes());
    }
    e
}

/// An `ifmib` of `stats` (at most `IFMIB_ENTRIES`), as many entries as
/// `room` bytes hold after the count, the count the entries given; None
/// without room for the count.
pub fn ifmib_image(stats: &[IfStats], room: usize) -> Option<Vec<u8>> {
    let fit = room.checked_sub(IFMIB_HEADER_LEN)? / IFTABLE_LEN;
    let kept = &stats[..stats.len().min(fit).min(IFMIB_ENTRIES)];
    let mut img = Vec::with_capacity(IFMIB_HEADER_LEN + kept.len() * IFTABLE_LEN);
    img.extend((kept.len() as u16).to_le_bytes());
    for s in kept { img.extend(iftable(s)); }
    Some(img)
}

/// `oarptab` entries of `entries`, as many as `room` bytes hold, then
/// zeros to the end of `room` (an entry of zeros ends the table); None
/// for room that holds no entry.
pub fn arp_image(entries: &[ArpEntry], indexes: &[(String, u32)], room: usize) -> Option<Vec<u8>> {
    let room = room.min(MAX_ARP_ENTRIES * OARPTAB_LEN);
    let fit = room / OARPTAB_LEN;
    if fit == 0 { return None; }
    let mut img = Vec::with_capacity(room);
    for a in entries.iter().take(fit) {
        img.extend(a.addr);
        img.extend(a.mac);
        img.push(0); // at_timer
        img.push(a.flags);
        img.extend([0u8; 4 + 2 + 16 + 4]); // at_hold, at_rcf, at_rseg, at_millisec
        img.extend(index_of(indexes, &a.device).to_le_bytes());
    }
    img.resize(room, 0);
    Some(img)
}

/// BSD 4.4's `sockaddr_in` of `addr`.
fn sockaddr(addr: [u8; 4]) -> [u8; SOCKADDR_LEN] {
    let mut sa = [0u8; SOCKADDR_LEN];
    sa[0] = SOCKADDR_LEN as u8;
    sa[1] = AF_INET;
    sa[4..8].copy_from_slice(&addr);
    sa
}

/// A `rtentries` of `routes`: host routes (`RTF_HOST`) first, then the
/// networks', as many as `room` bytes hold after the counts (at most
/// `RTENTRY_COUNT`), each count those given; None without room for the
/// counts.
pub fn rtentries_image(routes: &[Route], room: usize) -> Option<Vec<u8>> {
    const RTF_HOST: u16 = 0x4;
    let fit = (room.checked_sub(RTENTRIES_HEADER_LEN)? / ORTENTRY_LEN).min(RTENTRY_COUNT);
    let hosts = routes.iter().filter(|r| r.flags & RTF_HOST != 0);
    let nets = routes.iter().filter(|r| r.flags & RTF_HOST == 0);
    let kept: Vec<&Route> = hosts.chain(nets).take(fit).collect();
    let host_count = kept.iter().filter(|r| r.flags & RTF_HOST != 0).count() as u16;
    let mut img = Vec::with_capacity(RTENTRIES_HEADER_LEN + kept.len() * ORTENTRY_LEN);
    img.extend(host_count.to_le_bytes());
    img.extend((kept.len() as u16 - host_count).to_le_bytes());
    for r in kept {
        img.extend([0u8; 4]); // rt_hash
        img.extend(sockaddr(r.dest));
        img.extend(sockaddr(r.gateway));
        img.extend(r.flags.to_le_bytes());
        img.extend(r.refcnt.to_le_bytes());
        img.extend(r.uses.to_le_bytes());
        img.extend([0u8; 4]); // rt_ifp
        img.extend((r.metric.min(i32::MAX as u32)).to_le_bytes());
        img.extend([0u8; 12]); // metric2..metric4
    }
    Some(img)
}

/// The first `MAX_TABLE_FILE` bytes of a host file (empty when it cannot
/// be read). The module needs nothing else of Warpine's, so the fuzz
/// target `net_tables` builds it alone.
fn read_table(path: &str) -> Vec<u8> {
    use std::io::Read;
    let mut out = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(MAX_TABLE_FILE as u64).read_to_end(&mut out);
    }
    out
}

/// A small `/sys/class/net/<name>/<what>` file's text.
fn sys_net(name: &str, what: &str) -> Option<String> {
    if !is_interface_name(name) { return None; }
    let text = read_table(&format!("/sys/class/net/{name}/{what}"));
    (!text.is_empty()).then(|| String::from_utf8_lossy(&text).trim().to_string())
}

/// The host's interfaces with their statistics: `/proc/net/dev`'s, with
/// each one's index, flags, MTU, Ethernet address and speed from
/// `/sys/class/net`.
pub fn host_if_stats() -> Vec<IfStats> {
    let mut stats = parse_net_dev(&read_table("/proc/net/dev"));
    for s in &mut stats {
        s.index = sys_net(&s.name, "ifindex").and_then(|t| t.parse().ok()).unwrap_or(0);
        s.flags = sys_net(&s.name, "flags").and_then(|t| parse_hex(&t)).unwrap_or(0);
        s.mtu = sys_net(&s.name, "mtu").and_then(|t| t.parse().ok()).unwrap_or(0);
        s.mac = sys_net(&s.name, "address").and_then(|t| parse_mac(&t)).unwrap_or([0; 6]);
        // An unknown speed reads as -1, or fails.
        s.speed_mbps = sys_net(&s.name, "speed").and_then(|t| t.parse().ok()).unwrap_or(0);
    }
    stats
}

/// The statistics `stats` with their hardware addresses zeroed: what a
/// package without a network grant sees (round nine K3).
pub fn without_hardware_addresses(mut stats: Vec<IfStats>) -> Vec<IfStats> {
    for s in &mut stats { s.mac = [0; 6]; }
    stats
}

/// The ARP table `entries` with their hardware addresses zeroed (as
/// [`without_hardware_addresses`]).
pub fn arp_without_hardware_addresses(mut entries: Vec<ArpEntry>) -> Vec<ArpEntry> {
    for e in &mut entries { e.mac = [0; 6]; }
    entries
}

/// The host's ARP table.
pub fn host_arp() -> Vec<ArpEntry> { parse_net_arp(&read_table("/proc/net/arp")) }

/// The host's IPv4 routes.
pub fn host_routes() -> Vec<Route> { parse_net_route(&read_table("/proc/net/route")) }

#[cfg(test)]
mod tests {
    use super::*;

    const DEV: &[u8] = b"Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 5130 32 0 0 0 0 0 0 5130 32 0 0 0 0 0 0
  eno1: 4294967396 4117 1 1658 0 0 0 31 709 2606 2 3 0 0 0 0
 bad/: 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16
 short: 1 2 3
";
    const ARP: &[u8] = b"IP address       HW type     Flags       HW address            Mask     Device
192.168.50.1     0x1         0x2         c8:7f:54:b6:e7:84     *        eno1
192.168.50.9     0x1         0x6         c8:7f:54:b6:e7:8     *        eno1
not-an-address   0x1         0x2         c8:7f:54:b6:e7:84     *        eno1
";
    const ROUTE: &[u8] = b"Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
eno1\t00000000\t0132A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0
eno1\t0032A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0
eno1\t0932A8C0\t0132A8C0\t0007\t1\t5\t0\tFFFFFFFF\t0\t0\t0
";

    #[test]
    fn the_hosts_tables_are_read() {
        let dev = parse_net_dev(DEV);
        assert_eq!(dev.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["lo", "eno1"], "bad names and short lines left out");
        assert_eq!((dev[1].rx_bytes, dev[1].rx_dropped, dev[1].rx_multicast, dev[1].tx_dropped), (4294967396, 1658, 31, 3));
        let arp = parse_net_arp(ARP);
        assert_eq!(arp.len(), 2);
        assert_eq!((arp[0].addr, arp[0].mac, arp[0].flags), ([192, 168, 50, 1], [0xc8, 0x7f, 0x54, 0xb6, 0xe7, 0x84], 2));
        assert_eq!(arp[1].mac[5], 8, "a one-digit part");
        let routes = parse_net_route(ROUTE);
        assert_eq!(routes.len(), 3);
        assert_eq!((routes[0].dest, routes[0].gateway, routes[0].flags, routes[0].metric), ([0; 4], [192, 168, 50, 1], 3, 100));
        assert_eq!(routes[1].dest, [192, 168, 50, 0]);
        assert!(!is_interface_name("..") && !is_interface_name("a/b") && !is_interface_name("") && is_interface_name("eno1"));
    }

    /// The images have Open Watcom's packed sizes, fill only the room
    /// given, and refuse room for no count (round seven's short-buffer
    /// finding).
    #[test]
    fn a_package_without_a_network_sees_no_hardware_address() {
        let stats = without_hardware_addresses(parse_net_dev(DEV).into_iter().map(|mut s| { s.mac = [1, 2, 3, 4, 5, 6]; s }).collect());
        assert!(!stats.is_empty() && stats.iter().all(|s| s.mac == [0; 6]));
        assert_eq!(stats, parse_net_dev(DEV).into_iter().map(|mut s| { s.mac = [0; 6]; s }).collect::<Vec<_>>(), "the counters kept");
        let arp = arp_without_hardware_addresses(parse_net_arp(ARP));
        assert!(!arp.is_empty() && arp.iter().all(|a| a.mac == [0; 6]));
        assert_eq!(arp[0].addr, [192, 168, 50, 1], "the addresses kept");
    }

    #[test]
    fn images_fit_their_room() {
        let mut dev = parse_net_dev(DEV);
        dev[0].flags = IFF_UP | IFF_RUNNING | IFF_LOOPBACK;
        dev[0].mtu = 65536;
        dev[0].index = 1;
        dev[1].speed_mbps = 10_000;
        let img = ifmib_image(&dev, 4096).unwrap();
        assert_eq!(img.len(), IFMIB_HEADER_LEN + 2 * IFTABLE_LEN);
        assert_eq!(&img[..2], &[2, 0]);
        let lo = &img[2..2 + IFTABLE_LEN];
        assert_eq!(&lo[0..2], &[1, 0]);
        assert_eq!(&lo[2..4], b"lo");
        assert_eq!(u16::from_le_bytes([lo[47], lo[48]]), IFTYPE_LOOPBACK);
        assert_eq!(u16::from_le_bytes([lo[49], lo[50]]), i16::MAX as u16, "an MTU past a short held to it");
        assert_eq!(u16::from_le_bytes([lo[57], lo[58]]), OPERSTATUS_UP);
        let eno = &img[2 + IFTABLE_LEN..];
        assert_eq!(u32::from_le_bytes(eno[59..63].try_into().unwrap()), u32::MAX, "10 Gbit/s held to 32 bits");
        assert_eq!(u32::from_le_bytes(eno[67..71].try_into().unwrap()), 100, "octets in: a 32-bit counter, wrapped");
        assert_eq!(u16::from_le_bytes([eno[57], eno[58]]), OPERSTATUS_DOWN);
        assert_eq!(ifmib_image(&dev, IFMIB_HEADER_LEN + IFTABLE_LEN).unwrap().len(), IFMIB_HEADER_LEN + IFTABLE_LEN);
        assert_eq!(ifmib_image(&dev, 2).unwrap(), vec![0, 0], "room for the count alone");
        assert!(ifmib_image(&dev, 1).is_none());

        let indexes = vec![("eno1".to_string(), 2)];
        let arp = parse_net_arp(ARP);
        let img = arp_image(&arp, &indexes, 100).unwrap();
        assert_eq!(img.len(), 100, "the room, zeros after the entries");
        assert_eq!(&img[..4], &[192, 168, 50, 1]);
        assert_eq!((img[11], &img[38..40]), (2, &[2u8, 0][..]));
        assert!(img[80..].iter().all(|&b| b == 0));
        assert!(arp_image(&arp, &indexes, OARPTAB_LEN - 1).is_none());

        let routes = parse_net_route(ROUTE);
        let img = rtentries_image(&routes, 8192).unwrap();
        assert_eq!(img.len(), RTENTRIES_HEADER_LEN + 3 * ORTENTRY_LEN);
        assert_eq!(&img[..4], &[1, 0, 2, 0], "one host route, two networks");
        let host = &img[4..4 + ORTENTRY_LEN];
        assert_eq!((&host[4..6], &host[8..12]), (&[16u8, 2][..], &[192u8, 168, 50, 9][..]), "the host route first");
        assert_eq!(&host[36..38], &[7, 0]);
        assert_eq!(rtentries_image(&routes, RTENTRIES_HEADER_LEN + ORTENTRY_LEN).unwrap()[..4], [1, 0, 0, 0]);
        assert!(rtentries_image(&routes, 3).is_none());
    }
}
