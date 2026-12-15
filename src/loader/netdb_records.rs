// SPDX-License-Identifier: GPL-3.0-or-later
//
// The resolver's records as a guest reads them, built whole in host memory
// and written to the guest at once (ADR-0181): pure, bounded, and laid
// out at a guest address given.
//
// `hostent` (TCP/IP 4.0's `netdb.h`, 32-bit pointers):
//   +0x00 h_name, +0x04 h_aliases, +0x08 h_addrtype (AF_INET, or
//   AF_INET6 = 24 for `gethostbyname2`'s), +0x0C h_length (4 or 16),
//   +0x10 h_addr_list,
// then the alias pointers (NULL-ended), the address pointers (NULL-ended),
// the addresses, and the strings.
//
// `addrinfo` (RFC 3493 §6.1's member order: ai_flags, ai_family,
// ai_socktype, ai_protocol, ai_addrlen, ai_canonname, ai_addr, ai_next):
// 32 bytes with 4-byte pointers for a 32-bit program, 48 with 8-byte ones
// (ai_addrlen padded to 8) for a WE program. A chain is one block: the
// records, then their sockaddrs, then the canonical name.

/// `sizeof(struct hostent)` for a 32-bit program.
pub const HOSTENT_LEN: usize = 0x14;
/// Most addresses a `hostent` holds.
pub const MAX_HOSTENT_ADDRS: usize = 16;
/// Most aliases a `hostent` holds.
pub const MAX_HOSTENT_ALIASES: usize = 8;
/// The guest's `AF_INET`.
const AF_INET: u32 = 2;
/// The guest's `AF_INET6` (Open Watcom's headers, ADR-0181).
pub const AF_INET6: u32 = 24;

/// A `hostent` for `name`, its `aliases` and IPv4 `addrs`, laid out at
/// guest address `base` in at most `size` bytes: the addresses first
/// (at most `MAX_HOSTENT_ADDRS`), the name cut to what is left, then the
/// aliases that still fit (at most `MAX_HOSTENT_ALIASES`). None when
/// `size` holds not even one address and an empty name.
pub fn hostent_image(base: u32, name: &str, aliases: &[String], addrs: &[[u8; 4]], size: usize) -> Option<Vec<u8>> {
    let addrs: Vec<&[u8]> = addrs.iter().map(|a| a.as_slice()).collect();
    hostent_image_of(base, name, aliases, AF_INET, &addrs, size)
}

/// `hostent_image` for IPv6 addresses (`gethostbyname2(AF_INET6)`):
/// `h_addrtype` `AF_INET6`, `h_length` 16.
pub fn hostent_image6(base: u32, name: &str, aliases: &[String], addrs: &[[u8; 16]], size: usize) -> Option<Vec<u8>> {
    let addrs: Vec<&[u8]> = addrs.iter().map(|a| a.as_slice()).collect();
    hostent_image_of(base, name, aliases, AF_INET6, &addrs, size)
}

/// A hostent of `family`'s addresses, each as long as the first.
fn hostent_image_of(base: u32, name: &str, aliases: &[String], family: u32, addrs: &[&[u8]], size: usize) -> Option<Vec<u8>> {
    let addr_len = if family == AF_INET6 { 16 } else { 4 };
    let addrs: Vec<&[u8]> = addrs.iter().copied().filter(|a| a.len() == addr_len).take(MAX_HOSTENT_ADDRS).collect();
    // The fixed part: the record, the address pointers and addresses, the
    // alias list's NULL.
    let fixed = HOSTENT_LEN + (addrs.len() + 1) * 4 + addrs.len() * addr_len + 4;
    let room = size.checked_sub(fixed + 1)?;
    let name = &name.as_bytes()[..name.len().min(room)];
    let mut left = room - name.len();
    let mut kept: Vec<&[u8]> = Vec::new();
    for a in aliases.iter().take(MAX_HOSTENT_ALIASES) {
        let need = 4 + a.len() + 1;
        if need > left || a.is_empty() { continue; }
        left -= need;
        kept.push(a.as_bytes());
    }
    let at = |off: usize| base.wrapping_add(off as u32);
    let alias_list = HOSTENT_LEN;
    let addr_list = alias_list + (kept.len() + 1) * 4;
    let addr_bytes = addr_list + (addrs.len() + 1) * 4;
    let mut strings = addr_bytes + addrs.len() * addr_len;
    let mut img = Vec::with_capacity(size);
    let word = |img: &mut Vec<u8>, v: u32| img.extend_from_slice(&v.to_le_bytes());
    word(&mut img, at(strings)); // h_name: the first string
    word(&mut img, at(alias_list));
    word(&mut img, family);
    word(&mut img, addr_len as u32);
    word(&mut img, at(addr_list));
    let mut alias_at = strings + name.len() + 1;
    for a in &kept {
        word(&mut img, at(alias_at));
        alias_at += a.len() + 1;
    }
    word(&mut img, 0);
    for i in 0..addrs.len() { word(&mut img, at(addr_bytes + i * addr_len)); }
    word(&mut img, 0);
    for a in &addrs { img.extend_from_slice(a); }
    for s in std::iter::once(name).chain(kept.iter().copied()) {
        img.extend_from_slice(s);
        img.push(0);
        strings += s.len() + 1;
    }
    debug_assert_eq!(img.len(), strings);
    debug_assert!(img.len() <= size);
    Some(img)
}

/// Pointer width of the program a record is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PtrWidth { Bits32, Bits64 }

impl PtrWidth {
    /// `sizeof(struct addrinfo)`.
    pub fn addrinfo_len(self) -> usize { match self { PtrWidth::Bits32 => 32, PtrWidth::Bits64 => 48 } }
    fn ptr(self, v: u32, out: &mut Vec<u8>) {
        match self {
            PtrWidth::Bits32 => out.extend_from_slice(&v.to_le_bytes()),
            PtrWidth::Bits64 => out.extend_from_slice(&u64::from(v).to_le_bytes()),
        }
    }
}

/// One answer of `getaddrinfo`: the guest's family, socket type and
/// protocol, and the address as the guest's sockaddr.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddrInfo {
    pub family: u32,
    pub socktype: u32,
    pub protocol: u32,
    pub addr: Vec<u8>,
}

/// Most answers a chain holds.
pub const MAX_ADDRINFO: usize = 64;

/// The block of an `addrinfo` chain at guest address `base`: the records
/// (at most `MAX_ADDRINFO`, each `ai_flags` = `flags`), their sockaddrs,
/// and `canon` on the first record when given (cut to 255 bytes).
pub fn addrinfo_image(base: u32, entries: &[AddrInfo], canon: Option<&str>, flags: u32, width: PtrWidth) -> Vec<u8> {
    let entries = &entries[..entries.len().min(MAX_ADDRINFO)];
    let rec = width.addrinfo_len();
    let addrs_at = entries.len() * rec;
    let canon_at = addrs_at + entries.iter().map(|e| e.addr.len()).sum::<usize>();
    let at = |off: usize| base.wrapping_add(off as u32);
    let mut img = Vec::new();
    let mut addr_off = addrs_at;
    for (i, e) in entries.iter().enumerate() {
        for v in [flags, e.family, e.socktype, e.protocol, e.addr.len() as u32] { img.extend_from_slice(&v.to_le_bytes()); }
        if width == PtrWidth::Bits64 { img.extend_from_slice(&[0; 4]); }
        width.ptr(if i == 0 && canon.is_some() { at(canon_at) } else { 0 }, &mut img);
        width.ptr(at(addr_off), &mut img);
        width.ptr(if i + 1 < entries.len() { at((i + 1) * rec) } else { 0 }, &mut img);
        addr_off += e.addr.len();
    }
    for e in entries { img.extend_from_slice(&e.addr); }
    if let Some(c) = canon {
        img.extend_from_slice(&c.as_bytes()[..c.len().min(255)]);
        img.push(0);
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(img: &[u8], off: usize) -> u32 { u32::from_le_bytes(img[off..off + 4].try_into().unwrap()) }

    fn string(img: &[u8], base: u32, ptr: u32) -> String {
        let off = (ptr - base) as usize;
        let end = img[off..].iter().position(|&b| b == 0).unwrap();
        String::from_utf8(img[off..off + end].to_vec()).unwrap()
    }

    /// A chain of two answers in both widths: RFC 3493's member order, the
    /// next pointers, the sockaddrs after the records, the canonical name
    /// on the first.
    #[test]
    fn addrinfo_chains_in_both_widths() {
        let v4 = AddrInfo { family: 2, socktype: 1, protocol: 6, addr: vec![2, 0, 0, 80, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0] };
        let mut v6 = v4.clone();
        v6.family = 24;
        v6.addr = vec![0; 28];
        v6.addr[0] = 24;
        let base = 0x0300_0000;
        let img = addrinfo_image(base, &[v4.clone(), v6.clone()], Some("box.example"), 2, PtrWidth::Bits32);
        assert_eq!(img.len(), 64 + 16 + 28 + 12);
        assert_eq!((word(&img, 0), word(&img, 4), word(&img, 8), word(&img, 12), word(&img, 16)), (2, 2, 1, 6, 16));
        assert_eq!(string(&img, base, word(&img, 20)), "box.example");
        assert_eq!(word(&img, 24), base + 64, "ai_addr");
        assert_eq!(word(&img, 28), base + 32, "ai_next");
        assert_eq!((word(&img, 32 + 4), word(&img, 32 + 16), word(&img, 32 + 20)), (24, 28, 0), "no name on the second");
        assert_eq!(word(&img, 32 + 24), base + 80);
        assert_eq!(word(&img, 32 + 28), 0, "the end");
        let wide = addrinfo_image(base, &[v4, v6], None, 0, PtrWidth::Bits64);
        assert_eq!(wide.len(), 96 + 16 + 28);
        let q = |off: usize| u64::from_le_bytes(wide[off..off + 8].try_into().unwrap());
        assert_eq!((word(&wide, 16), q(24), q(32), q(40)), (16, 0, u64::from(base) + 96, u64::from(base) + 48));
        assert_eq!(q(48 + 40), 0);
    }

    /// Every address and alias, each list NULL-ended, pointers into the
    /// image at its guest address.
    #[test]
    fn a_hostent_holds_every_address_and_alias() {
        let base = 0x0200_0000;
        let aliases = vec!["www".to_string(), "web".to_string()];
        let img = hostent_image(base, "server.example", &aliases, &[[10, 0, 0, 1], [10, 0, 0, 2]], 0x400).unwrap();
        assert_eq!(string(&img, base, word(&img, 0)), "server.example");
        assert_eq!((word(&img, 8), word(&img, 12)), (2, 4));
        let al = (word(&img, 4) - base) as usize;
        assert_eq!(string(&img, base, word(&img, al)), "www");
        assert_eq!(string(&img, base, word(&img, al + 4)), "web");
        assert_eq!(word(&img, al + 8), 0);
        let ad = (word(&img, 0x10) - base) as usize;
        let a0 = (word(&img, ad) - base) as usize;
        let a1 = (word(&img, ad + 4) - base) as usize;
        assert_eq!((&img[a0..a0 + 4], &img[a1..a1 + 4]), (&[10, 0, 0, 1][..], &[10, 0, 0, 2][..]));
        assert_eq!(word(&img, ad + 8), 0);
    }

    /// The addresses come first; the name is cut and aliases left out to
    /// fit; at most MAX_HOSTENT_ADDRS addresses.
    /// gethostbyname2(AF_INET6)'s hostent: family 24, 16-byte addresses.
    #[test]
    fn an_ipv6_hostent_has_16_byte_addresses() {
        let base = 0x4000;
        let one = [0u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        let img = hostent_image6(base, "localhost", &[], &[one], 0x400).unwrap();
        assert_eq!((word(&img, 8), word(&img, 12)), (AF_INET6, 16));
        let list = (word(&img, 16) - base) as usize;
        let first = (word(&img, list) - base) as usize;
        assert_eq!(&img[first..first + 16], &one);
        assert_eq!(word(&img, list + 4), 0, "one address");
        assert_eq!(string(&img, base, word(&img, 0)), "localhost");
    }

    #[test]
    fn a_hostent_keeps_to_its_size() {
        let addrs = vec![[1, 2, 3, 4]; 40];
        let img = hostent_image(0x1000, &"n".repeat(500), &["alias".to_string()], &addrs, 0x100).unwrap();
        assert!(img.len() <= 0x100);
        let ad = (word(&img, 0x10) - 0x1000) as usize;
        assert_eq!(word(&img, ad + MAX_HOSTENT_ADDRS * 4), 0, "16 addresses");
        assert_eq!(word(&img, (word(&img, 4) - 0x1000) as usize), 0, "no room for the alias");
        assert_eq!(img.len(), 0x100, "the name takes the rest");
        assert_eq!(hostent_image(0, "x", &[], &[[1, 1, 1, 1]], 20), None);
        let none = hostent_image(0, "empty", &[], &[], 0x40).unwrap();
        assert_eq!(word(&none, (word(&none, 0x10)) as usize), 0, "no addresses");
    }
}
