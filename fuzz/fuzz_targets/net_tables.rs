// SPDX-License-Identifier: GPL-3.0-or-later
//! The readers of the host's network tables (src/loader/netstat.rs, round
//! eight C6): `/proc/net/dev`, `/proc/net/arp` and `/proc/net/route` are
//! the kernel's, but read as untrusted text, and the `os2_ioctl` images
//! built from them must keep to the room the program gave. The first byte
//! picks the file; the next two give the room.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/netstat.rs"]
#[allow(dead_code)]
mod netstat;

use netstat::*;

fuzz_target!(|data: &[u8]| {
    let [kind, lo, hi, rest @ ..] = data else { return };
    let room = usize::from(u16::from_le_bytes([*lo, *hi]));
    match kind % 3 {
        0 => {
            let stats = parse_net_dev(rest);
            assert!(stats.len() <= IFMIB_ENTRIES && stats.iter().all(|s| is_interface_name(&s.name)));
            match ifmib_image(&stats, room) {
                Some(img) => {
                    assert!(img.len() <= room && (img.len() - IFMIB_HEADER_LEN) % IFTABLE_LEN == 0);
                    assert_eq!(usize::from(u16::from_le_bytes([img[0], img[1]])), (img.len() - IFMIB_HEADER_LEN) / IFTABLE_LEN);
                }
                None => assert!(room < IFMIB_HEADER_LEN),
            }
        }
        1 => {
            let arp = parse_net_arp(rest);
            assert!(arp.len() <= MAX_ARP_ENTRIES && arp.iter().all(|a| is_interface_name(&a.device)));
            let indexes = vec![("eth0".to_string(), 2)];
            match arp_image(&arp, &indexes, room) {
                Some(img) => assert_eq!(img.len(), room.min(MAX_ARP_ENTRIES * OARPTAB_LEN)),
                None => assert!(room < OARPTAB_LEN),
            }
        }
        _ => {
            let routes = parse_net_route(rest);
            assert!(routes.len() <= RTENTRY_COUNT && routes.iter().all(|r| is_interface_name(&r.device)));
            match rtentries_image(&routes, room) {
                Some(img) => {
                    assert!(img.len() <= room && (img.len() - RTENTRIES_HEADER_LEN) % ORTENTRY_LEN == 0);
                    let counted = u16::from_le_bytes([img[0], img[1]]) + u16::from_le_bytes([img[2], img[3]]);
                    assert_eq!(usize::from(counted), (img.len() - RTENTRIES_HEADER_LEN) / ORTENTRY_LEN);
                }
                None => assert!(room < RTENTRIES_HEADER_LEN),
            }
        }
    }
});
