// SPDX-License-Identifier: GPL-3.0-or-later
//! The resolver's parsers (src/loader/resolver.rs, src/loader/inet_names.rs):
//! a DNS answer comes from the network, the host's `/etc/hosts`,
//! `/etc/networks` and `/etc/resolv.conf` are outside Warpine's control, the
//! program's `%ETC%\HOSTS`, `NETWORKS` and `SERVICES` are its own, and
//! the names and address strings come from the program. The first byte picks
//! the input's kind: 0 a DNS message (every name in it expanded and skipped,
//! the header checked, its answer records read, names compressed against
//! it and found in it), 1 a hosts file (with all its names, looked up), 2 a
//! networks file, 3 `resolv.conf`, 4 a name or address string (packed and
//! expanded back, parsed and printed back), 5 a services file, 6 a protocols
//! file (`%ETC%\PROTOCOL`), 7 a resolver file (`%ETC%\RESOLV2`), 8 a
//! guest's socket address (src/loader/sockaddr.rs, ADR-0181: the length
//! the program gave in the next byte), 9 a BIND 4.9 network number or NSAP
//! address string (ADR-0182 step 3: `inet_net_pton`, printed back by
//! `inet_net_ntop`; `inet_nsap_addr`, printed back by `inet_nsap_ntoa`).
#![no_main]

use libfuzzer_sys::fuzz_target;

/// The tree resolver.rs expects: its `super::inet_names`, both read from
/// src/loader/.
#[path = "../../src/loader"]
mod loader {
    #[allow(dead_code)]
    pub mod inet_names;
    #[allow(dead_code)]
    pub mod resolver;
    #[allow(dead_code)]
    pub mod sockaddr;
}

use loader::inet_names::*;
use loader::resolver::*;

fn message(msg: &[u8]) {
    if let Some((rcode, _count)) = answer_status(msg, u16::from_be_bytes([msg[0], msg[1]])) {
        assert!(rcode <= 0x0F);
    }
    // The answer records (gethostbyname through RESOLV2's servers): every
    // name and record within the message, a host entry's addresses its own.
    let id = u16::from_be_bytes([msg[0], msg[1]]);
    if let Some(answers) = parse_answers(msg, id) {
        assert!(answers.addrs.len() + answers.cnames.len() + answers.ptrs.len() <= 64);
        assert!(answers.rcode <= 0x0F);
        if let Some((name, aliases, addrs)) = host_from_answers("www.example.org", &answers) {
            assert!(!addrs.is_empty() && aliases.len() <= 16 && name.len() <= MAX_DNAME);
            assert!(addrs.iter().all(|a| answers.addrs.iter().any(|(_, b)| b == a)));
        }
    }
    // A reply checked against itself repeats its own questions.
    if msg.len() >= 12 { let _ = answers_question(msg, msg); }
    // dn_comp / dn_find against the message's names at every offset.
    let ptrs: Vec<usize> = (12..msg.len()).step_by(7).collect();
    for name in [&b"www.example.org"[..], b"a", b"", b"x.y.z."] {
        if let Some((packed, labels)) = compress_name(name, msg, msg.len(), &ptrs) {
            let mut whole = msg.to_vec();
            whole.extend(&packed);
            let base = name.strip_suffix(b".").unwrap_or(name);
            let (back, used) = expand_name(&whole, msg.len()).expect("a compressed name expands");
            assert!(back.eq_ignore_ascii_case(base), "compression keeps the name");
            assert_eq!(used, packed.len());
            assert!(labels.iter().all(|&l| l >= msg.len() && l < whole.len()));
        }
        if let Some(at) = find_name(name, msg, &ptrs) {
            assert!(ptrs.contains(&at));
        }
    }
    for pos in 0..msg.len() {
        let skipped = skip_name(msg, pos);
        if let Some((name, used)) = expand_name(msg, pos) {
            assert!(name.len() <= MAX_DNAME, "expanded name too long");
            assert_eq!(skipped, Some(used), "dn_skipname agrees with dn_expand");
            assert!(pos + used <= msg.len());
        }
    }
}

fn name(text: &[u8]) {
    if let Some(packed) = pack_name(text) {
        assert!(packed.len() <= MAX_DNAME + 1);
        let base = text.strip_suffix(b".").unwrap_or(text);
        assert_eq!(expand_name(&packed, 0), Some((base.to_vec(), packed.len())), "round trip");
        if let Some(q) = make_query(0x1234, text, 1, 1) {
            assert!(q.len() <= MAX_UDP_MESSAGE);
            assert_eq!(answer_status(&q, 0x1234), None, "a query is no answer");
            assert_eq!(skip_name(&q, 12), Some(packed.len()));
        }
    }
    if let Some(addr) = parse_inet_addr(text) {
        assert_eq!(parse_inet_addr(dotted(addr).as_bytes()), Some(addr));
    }
    if let Ok(s) = std::str::from_utf8(text) {
        let search = ["a.example".to_string(), "b".to_string()];
        assert!(search_names(s, &search).len() <= search.len() + 1);
    }
    let _ = parse_inet_network(text);
}

fuzz_target!(|data: &[u8]| {
    let Some((&kind, rest)) = data.split_first() else { return };
    match kind {
        0 if rest.len() >= 2 => message(&rest[..rest.len().min(MAX_UDP_MESSAGE)]),
        1 => {
            let hosts = parse_hosts(rest);
            assert!(hosts.len() <= MAX_DB_ENTRIES);
            assert!(hosts.iter().all(|(n, _)| !n.is_empty() && n.len() <= MAX_DB_NAME));
            let all = parse_hosts_names(rest);
            assert!(all.len() <= MAX_DB_ENTRIES);
            assert!(all.iter().all(|(names, _)| !names.is_empty() && names.iter().all(|n| n.len() <= MAX_DB_NAME)));
            if let Some((names, ip)) = all.first() {
                let (found, at) = hosts_by_name(rest, &names[names.len() - 1]).expect("a listed name is found");
                assert!(!found.is_empty());
                assert!(hosts_by_addr(rest, *ip).is_some() && hosts_by_addr(rest, at).is_some());
            }
        }
        2 => {
            let nets = parse_networks(rest);
            assert!(nets.len() <= MAX_DB_ENTRIES);
            assert!(nets.iter().all(|(n, _)| !n.is_empty() && n.len() <= MAX_DB_NAME));
        }
        3 => {
            let (servers, search) = parse_resolv_conf(rest);
            assert!(servers.len() <= 3 && search.len() <= 6);
        }
        4 => name(rest),
        5 => {
            let services = parse_services(rest);
            assert!(services.len() <= MAX_DB_ENTRIES);
            assert!(services.iter().all(|(n, aliases, _, p)| !n.is_empty() && n.len() <= MAX_DB_NAME
                && !p.is_empty() && aliases.iter().all(|a| a.len() <= MAX_DB_NAME)));
        }
        6 => {
            let protocols = parse_protocols(rest);
            assert!(protocols.len() <= MAX_DB_ENTRIES);
            assert!(protocols.iter().all(|(n, a, p)| !n.is_empty() && n.len() <= MAX_PROTO_NAME
                && a.len() <= MAX_PROTO_NAME && *p <= 255));
        }
        7 => {
            let (servers, search) = resolver_of(rest);
            assert!(servers.len() <= 3 && search.len() <= 6 && servers.iter().all(|s| s.port() == 53));
        }
        8 if !rest.is_empty() => {
            use loader::sockaddr::*;
            let len = u32::from(rest[0]);
            let bytes = &rest[1..rest.len().min(1 + read_len(len))];
            if let Ok((host, layout)) = from_guest(bytes, len) {
                assert!(host.len() == SOCKADDR_IN_LEN || host.len() == SOCKADDR_IN6_LEN);
                let back = to_guest(&host, layout);
                assert_eq!(from_guest(&back, back.len() as u32), Ok((host.clone(), layout)), "round trip");
                assert_eq!(to_socket_addr(&host).map(|a| from_socket_addr(&a)), Some(host));
            }
        }
        9 => {
            if let Ok((octets, bits)) = net_pton(rest, 4) {
                assert!(!octets.is_empty() && octets.len() <= 4 && bits <= 32);
                assert!(octets.len() as u32 * 8 >= bits, "the octets cover the width");
                let mut four = [0u8; 4];
                four[..octets.len()].copy_from_slice(&octets);
                let text = net_ntop(&four, bits, 64).expect("a width of at most 32 prints");
                let (again, again_bits) = net_pton(text.as_bytes(), 4).expect("its own text parses");
                assert_eq!(again_bits, bits, "{text}");
                assert!(again.len() <= 4);
            }
            let bytes = nsap_addr(rest, MAX_NSAP);
            assert!(bytes.len() <= MAX_NSAP);
            if !bytes.is_empty() {
                assert_eq!(nsap_addr(nsap_ntoa(&bytes).as_bytes(), MAX_NSAP), bytes, "round trip");
            }
            let n = rest.iter().take(4).fold(0u32, |v, &b| (v << 8) | u32::from(b));
            let neta = net_neta(n, 64).expect("16 bytes hold any");
            assert!(neta.len() <= 15);
        }
        _ => {}
    }
});
