// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Address strings and domain names, the pure parsers behind TCP/IP's
//! `inet_addr`, `inet_network`, `inet_makeaddr`, `inet_lnaof` /
//! `inet_netof`, `inet_ntoa` and the resolver's name packing (`dn_comp`,
//! `dn_expand`, `dn_skipname`; RFC 1035 §4.1.4). Kept apart from
//! `tcpip_util.rs`'s guest-memory calls so the fuzz target
//! (`fuzz/fuzz_targets/resolver.rs`) can include them by `#[path]`: a DNS
//! answer comes from the network and a name from the program, so neither
//! is trusted.

// ── Addresses ────────────────────────────────────────────────────────────────

/// `INADDR_NONE`: what `inet_addr` / `inet_network` return for a bad string.
pub const INADDR_NONE: u32 = 0xFFFF_FFFF;

/// The parts of a dotted address string: up to four numbers, each decimal,
/// octal (leading 0) or hexadecimal (0x), separated by dots.
fn address_parts(s: &[u8]) -> Option<Vec<u32>> {
    let mut parts = Vec::new();
    for field in s.split(|&b| b == b'.') {
        let (digits, radix) = match field {
            [b'0', b'x' | b'X', rest @ ..] => (rest, 16),
            [b'0', rest @ ..] if !rest.is_empty() => (rest, 8),
            _ => (field, 10),
        };
        if digits.is_empty() && radix != 16 { return None; }
        let mut v: u32 = 0;
        for &d in digits {
            let digit = (d as char).to_digit(radix)?;
            v = v.checked_mul(radix)?.checked_add(digit)?;
        }
        parts.push(v);
    }
    (1..=4).contains(&parts.len()).then_some(parts)
}

/// `inet_addr`: the address `a`, `a.b` (b 24 bits), `a.b.c` (c 16 bits)
/// or `a.b.c.d` in host order, or `None`.
pub fn parse_inet_addr(s: &[u8]) -> Option<u32> {
    let p = address_parts(s)?;
    let fits = |v: u32, bits: u32| bits >= 32 || v < (1 << bits);
    let byte = |v: u32| fits(v, 8);
    match p.as_slice() {
        [a] => Some(*a),
        [a, b] if byte(*a) && fits(*b, 24) => Some(a << 24 | b),
        [a, b, c] if byte(*a) && byte(*b) && fits(*c, 16) => Some(a << 24 | b << 16 | c),
        [a, b, c, d] if [a, b, c, d].iter().all(|v| byte(**v)) => Some(a << 24 | b << 16 | c << 8 | d),
        _ => None,
    }
}

/// `inet_network`: the parts packed from the right, each a byte
/// (`"10.1"` is 0x0A01), in host order, or `None`.
pub fn parse_inet_network(s: &[u8]) -> Option<u32> {
    let p = address_parts(s)?;
    if p.iter().any(|&v| v > 0xFF) { return None; }
    Some(p.iter().fold(0, |acc, &v| acc << 8 | v))
}

/// `inet_makeaddr`: a network number and a local address, in host order.
pub fn make_addr(net: u32, host: u32) -> u32 {
    if net < 128 {
        net << 24 | (host & 0x00FF_FFFF)
    } else if net < 65536 {
        net << 16 | (host & 0xFFFF)
    } else if net < 16_777_216 {
        net << 8 | (host & 0xFF)
    } else {
        net | host
    }
}

/// `inet_lnaof` / `inet_netof`: the local and network parts of a host-order
/// address by its class (A, B, or C and above).
pub fn split_addr(addr: u32) -> (u32, u32) {
    if addr & 0x8000_0000 == 0 {
        (addr & 0x00FF_FFFF, addr >> 24)
    } else if addr & 0xC000_0000 == 0x8000_0000 {
        (addr & 0xFFFF, addr >> 16)
    } else {
        (addr & 0xFF, addr >> 8)
    }
}

/// `inet_ntoa`'s dotted form of a host-order address.
pub fn dotted(addr: u32) -> String {
    let [a, b, c, d] = addr.to_be_bytes();
    format!("{a}.{b}.{c}.{d}")
}

// ── BIND 4.9's network numbers and NSAP addresses ───────────────────────────
//
// TCPIP32's `inet_neta`, `inet_net_pton` / `inet_net_ntop` and
// `inet_nsap_addr` / `inet_nsap_ntoa` (ADR-0182 step 3), as BIND's libbind
// has them (ISC licence; FreeBSD's lib/libc/inet copies, doc/sources.md).
// IPv4 only: BIND 4.9, TCP/IP 4.21's, knew no other family.

/// Why a BIND conversion failed: what `errno` it sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetError {
    /// `ENOENT`: the text is no network number.
    NotANumber,
    /// `EMSGSIZE`: the result does not fit the buffer.
    TooLong,
    /// `EINVAL`: a width above 32.
    BadWidth,
}

/// `inet_neta`: a host-order network number as text, every octet but the
/// zero ones (BIND's choice: `0x0A000001` gives "10.1"), "0.0.0.0" for 0;
/// `TooLong` when it and its NUL need more than `size` bytes.
pub fn net_neta(src: u32, size: usize) -> Result<String, NetError> {
    let octets: Vec<String> = src.to_be_bytes().iter().filter(|&&b| b != 0).map(u8::to_string).collect();
    let text = if octets.is_empty() { "0.0.0.0".to_string() } else { octets.join(".") };
    if text.len() + 1 > size { return Err(NetError::TooLong); }
    Ok(text)
}

/// `inet_net_pton` for IPv4: the octets of a network number written
/// dotted (`192.168`, `10.1.2/23`) or in hexadecimal (`0xC0A8`), and its
/// width in bits: the `/` one, else the class's (A 8, B 16, C 24, D 4,
/// E 32) widened to the octets given; the octets padded with zeros to
/// cover the width. `size` is the room for octets.
pub fn net_pton(src: &[u8], size: usize) -> Result<(Vec<u8>, u32), NetError> {
    let mut out: Vec<u8> = Vec::new();
    let push = |out: &mut Vec<u8>, b: u8| {
        if out.len() >= size { return Err(NetError::TooLong); }
        out.push(b);
        Ok(())
    };
    let mut rest: &[u8];
    if let [b'0', b'x' | b'X', d, ..] = src && d.is_ascii_hexdigit() {
        rest = &src[2..];
        let digits = rest.iter().take_while(|b| b.is_ascii_hexdigit()).count();
        for pair in rest[..digits].chunks(2) {
            let hi = (pair[0] as char).to_digit(16).unwrap_or(0) as u8;
            let lo = pair.get(1).map_or(0, |&d| (d as char).to_digit(16).unwrap_or(0) as u8);
            push(&mut out, (hi << 4) | lo)?;
        }
        rest = &rest[digits..];
    } else if src.first().is_some_and(u8::is_ascii_digit) {
        rest = src;
        loop {
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits == 0 { return Err(NetError::NotANumber); }
            let mut v: u32 = 0;
            for &d in &rest[..digits] {
                v = v * 10 + u32::from(d - b'0');
                if v > 255 { return Err(NetError::NotANumber); }
            }
            push(&mut out, v as u8)?;
            rest = &rest[digits..];
            match rest.first() {
                Some(b'.') => rest = &rest[1..],
                _ => break,
            }
        }
    } else {
        return Err(NetError::NotANumber);
    }
    let mut bits = None;
    if let [b'/', d, ..] = rest && d.is_ascii_digit() && !out.is_empty() {
        let digits = rest[1..].iter().take_while(|b| b.is_ascii_digit()).count();
        let mut v: u32 = 0;
        for &d in &rest[1..=digits] {
            v = v * 10 + u32::from(d - b'0');
            if v > 32 { return Err(NetError::TooLong); }
        }
        bits = Some(v);
        rest = &rest[1 + digits..];
    }
    if !rest.is_empty() || out.is_empty() { return Err(NetError::NotANumber); }
    let given = out.len() as u32 * 8;
    let bits = bits.unwrap_or_else(|| {
        let class = match out[0] {
            240.. => 32,
            224.. => 4,
            192.. => 24,
            128.. => 16,
            _ => 8,
        };
        class.max(given)
    });
    while bits > out.len() as u32 * 8 { push(&mut out, 0)?; }
    Ok((out, bits))
}

/// `inet_net_ntop` for IPv4: the network of `bits` bits in `src` as
/// text, the whole octets dotted, then the partial one masked, then
/// `/bits` ("0/0" for none); `TooLong` past `size` bytes with its NUL.
/// BIND's IPv6 form of `inet_net_pton` (OpenBSD's libc, ISC licence:
/// `inet_net_pton_ipv6`): an IPv6 address, then `/bits` (0–128, 128
/// without it); the octets the width covers, at most `size` of them, and
/// the width.
pub fn net_pton6(src: &[u8], size: usize) -> Result<(Vec<u8>, u32), NetError> {
    let text = std::str::from_utf8(src).map_err(|_| NetError::NotANumber)?;
    let (addr, bits) = match text.split_once('/') {
        Some((a, b)) => {
            if b.is_empty() || b.len() > 3 || !b.bytes().all(|c| c.is_ascii_digit()) { return Err(NetError::BadWidth); }
            (a, b.parse::<u32>().map_err(|_| NetError::BadWidth)?)
        }
        None => (text, 128),
    };
    if bits > 128 { return Err(NetError::BadWidth); }
    let addr: std::net::Ipv6Addr = addr.parse().map_err(|_| NetError::NotANumber)?;
    let bytes = bits.div_ceil(8) as usize;
    if bytes > size { return Err(NetError::TooLong); }
    Ok((addr.octets()[..bytes].to_vec(), bits))
}

/// BIND's IPv6 form of `inet_net_ntop` (OpenBSD's libc,
/// `inet_net_ntop_ipv6`): the address as `inet_ntop` writes it, then
/// `/bits`; `TooLong` when it and its NUL pass `size`.
pub fn net_ntop6(src: &[u8; 16], bits: u32, size: usize) -> Result<String, NetError> {
    if bits > 128 { return Err(NetError::BadWidth); }
    // The host part zeroed, as the IPv4 form and ISC's inet_net_ntop do
    // (code review of round eight group C).
    let mut net = *src;
    for (i, byte) in net.iter_mut().enumerate() {
        let kept = bits.saturating_sub(8 * i as u32).min(8);
        *byte &= !(0xFFu16 >> kept) as u8;
    }
    let text = format!("{}/{bits}", std::net::Ipv6Addr::from(net));
    if text.len() + 1 > size { return Err(NetError::TooLong); }
    Ok(text)
}

pub fn net_ntop(src: &[u8; 4], bits: u32, size: usize) -> Result<String, NetError> {
    if bits > 32 { return Err(NetError::BadWidth); }
    let whole = (bits / 8) as usize;
    let mut parts: Vec<String> = src[..whole].iter().map(u8::to_string).collect();
    let partial = bits % 8;
    if partial > 0 {
        let mask = (((1u32 << partial) - 1) << (8 - partial)) as u8;
        parts.push((src[whole] & mask).to_string());
    }
    let net = if parts.is_empty() { "0".to_string() } else { parts.join(".") };
    let text = format!("{net}/{bits}");
    if text.len() + 1 > size { return Err(NetError::TooLong); }
    Ok(text)
}

/// The most bytes `inet_nsap_ntoa` writes (BIND's limit).
pub const MAX_NSAP: usize = 255;

/// `inet_nsap_addr`: the bytes of an NSAP address written `0x` and hex
/// pairs, `.`, `+` and `/` between them ignored, at most `maxlen`; empty
/// (BIND's 0) for anything else, an odd digit too.
pub fn nsap_addr(ascii: &[u8], maxlen: usize) -> Vec<u8> {
    let Some(mut rest) = ascii.strip_prefix(b"0x").or_else(|| ascii.strip_prefix(b"0X")) else { return Vec::new() };
    let mut out = Vec::new();
    while let Some((&c, after)) = rest.split_first() && out.len() < maxlen {
        rest = after;
        if matches!(c, b'.' | b'+' | b'/') { continue; }
        let (Some(hi), Some((&d, after))) = ((c as char).to_digit(16), rest.split_first()) else { return Vec::new() };
        let Some(lo) = (d as char).to_digit(16) else { return Vec::new() };
        rest = after;
        out.push(((hi << 4) | lo) as u8);
    }
    out
}

/// `inet_nsap_ntoa`: `0x` and each byte's two capital hex digits, a `.`
/// after the first byte and every second one after it but the last; at
/// most `MAX_NSAP` bytes.
pub fn nsap_ntoa(binary: &[u8]) -> String {
    let mut text = String::from("0x");
    let binary = &binary[..binary.len().min(MAX_NSAP)];
    for (i, b) in binary.iter().enumerate() {
        text.push_str(&format!("{b:02X}"));
        if i % 2 == 0 && i + 1 < binary.len() { text.push('.'); }
    }
    text
}

// ── Domain names (RFC 1035 packing) ──────────────────────────────────────────

/// The longest domain name `dn_expand` / `dn_comp` handle (RFC 1035).
pub const MAX_DNAME: usize = 255;
/// A label's length byte has its two top bits clear; a pointer has both set.
const POINTER_BITS: u8 = 0xC0;
const MAX_LABEL: usize = 63;

/// Most compression pointers one name follows: a name has at most 127
/// labels, and a chain of pointers longer than that is a crafted one (code
/// review of round eight group C: a chain of 2-byte pointers through a
/// 64 KB message made each expansion 32 K hops).
const MAX_POINTER_HOPS: usize = 128;

/// `dn_expand`: the name packed at `pos` of `msg` as dotted text, and how
/// many bytes it takes at `pos` (a pointer ends it there).
pub fn expand_name(msg: &[u8], pos: usize) -> Option<(Vec<u8>, usize)> {
    let (labels, used) = expand_labels(msg, pos)?;
    Some((labels.join(&b'.'), used))
}

/// The labels of the name packed at `pos` of `msg`, and how many bytes it
/// takes at `pos`: names compared label by label, so a label holding a
/// dot is not two.
pub fn expand_labels(msg: &[u8], pos: usize) -> Option<(Vec<Vec<u8>>, usize)> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut text_len = 0usize;
    let mut at = pos;
    let mut consumed = None;
    let mut hops = 0;
    // Each pointer must go backwards, so a loop cannot run forever; the
    // hop counts bound it anyway.
    for _ in 0..msg.len().max(1) {
        let len = *msg.get(at)?;
        match len & POINTER_BITS {
            0 if len == 0 => {
                return Some((out, consumed.unwrap_or_else(|| at + 1 - pos)));
            }
            0 => {
                let label = msg.get(at + 1..at + 1 + len as usize)?;
                text_len += label.len() + usize::from(!out.is_empty());
                if text_len > MAX_DNAME { return None; }
                out.push(label.to_vec());
                at += 1 + len as usize;
            }
            POINTER_BITS => {
                hops += 1;
                if hops > MAX_POINTER_HOPS { return None; }
                let target = usize::from(u16::from_be_bytes([len & !POINTER_BITS, *msg.get(at + 1)?]));
                if target >= at { return None; }
                consumed.get_or_insert_with(|| at + 2 - pos);
                at = target;
            }
            _ => return None,
        }
    }
    None
}

/// `dn_skipname`: how many bytes the packed name at `pos` takes.
pub fn skip_name(msg: &[u8], pos: usize) -> Option<usize> {
    let mut at = pos;
    loop {
        let len = *msg.get(at)?;
        match len & POINTER_BITS {
            0 if len == 0 => return Some(at + 1 - pos),
            0 => at += 1 + len as usize,
            POINTER_BITS => { msg.get(at + 1)?; return Some(at + 2 - pos); }
            _ => return None,
        }
    }
}

/// `dn_comp` without compression: the dotted `name` as length-prefixed
/// labels and a zero byte (a trailing dot is allowed), or `None` for an
/// empty or oversized label.
pub fn pack_name(name: &[u8]) -> Option<Vec<u8>> {
    let name = name.strip_suffix(b".").unwrap_or(name);
    let mut out = Vec::new();
    if !name.is_empty() {
        for label in name.split(|&b| b == b'.') {
            if label.is_empty() || label.len() > MAX_LABEL { return None; }
            out.push(label.len() as u8);
            out.extend_from_slice(label);
        }
    }
    out.push(0);
    (out.len() <= MAX_DNAME + 1).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Code review of round eight group C: the bits past the width are
    /// not printed.
    #[test]
    fn net_ntop6_zeroes_the_host_part() {
        let mut src = [0u8; 16];
        src[..4].copy_from_slice(&[0x20, 0x01, 0x0D, 0xB9]);
        src[15] = 1;
        assert_eq!(net_ntop6(&src, 31, 64).unwrap(), "2001:db8::/31");
        assert_eq!(net_ntop6(&src, 128, 64).unwrap(), "2001:db9::1/128");
        assert_eq!(net_ntop6(&src, 0, 64).unwrap(), "::/0");
    }

    #[test]
    fn bind_network_numbers() {
        assert_eq!(net_neta(0x0A01, 32).as_deref(), Ok("10.1"));
        assert_eq!(net_neta(0x0A00_0001, 32).as_deref(), Ok("10.1"), "zero octets are left out");
        assert_eq!(net_neta(0, 32).as_deref(), Ok("0.0.0.0"));
        assert_eq!(net_neta(0xC0A8_0101, 11), Err(NetError::TooLong));
        assert_eq!(net_pton(b"192.168", 4), Ok((vec![192, 168, 0], 24)), "class C's width, padded");
        assert_eq!(net_pton(b"10.1.2/23", 4), Ok((vec![10, 1, 2], 23)));
        assert_eq!(net_pton(b"10", 4), Ok((vec![10], 8)));
        assert_eq!(net_pton(b"10.1.2.3", 4), Ok((vec![10, 1, 2, 3], 32)), "widened to the octets");
        assert_eq!(net_pton(b"224.1", 4), Ok((vec![224, 1], 16)), "class D's 4, widened");
        assert_eq!(net_pton(b"0xC0A8", 4), Ok((vec![192, 168, 0], 24)));
        assert_eq!(net_pton(b"0xC0A", 4), Ok((vec![192, 160, 0], 24)), "an odd nybble");
        assert_eq!(net_pton(b"10/0", 4), Ok((vec![10], 0)));
        assert_eq!(net_pton(b"256", 4), Err(NetError::NotANumber));
        assert_eq!(net_pton(b"10./8", 4), Err(NetError::NotANumber));
        assert_eq!(net_pton(b"10/33", 4), Err(NetError::TooLong));
        assert_eq!(net_pton(b"10.1 ", 4), Err(NetError::NotANumber));
        assert_eq!(net_pton(b"192.168", 2), Err(NetError::TooLong), "no room for the padding");
        assert_eq!(net_ntop(&[192, 168, 5, 0], 24, 32).as_deref(), Ok("192.168.5/24"));
        assert_eq!(net_ntop(&[10, 1, 255, 0], 20, 32).as_deref(), Ok("10.1.240/20"), "the partial octet masked");
        assert_eq!(net_ntop(&[1, 2, 3, 4], 0, 32).as_deref(), Ok("0/0"));
        assert_eq!(net_ntop(&[1, 2, 3, 4], 33, 32), Err(NetError::BadWidth));
        assert_eq!(net_ntop(&[1, 2, 3, 4], 32, 10), Err(NetError::TooLong));
    }

    #[test]
    fn nsap_addresses() {
        assert_eq!(nsap_addr(b"0x47.0005.80ff", 20), vec![0x47, 0x00, 0x05, 0x80, 0xFF]);
        assert_eq!(nsap_addr(b"0X4a+0b/0c", 20), vec![0x4A, 0x0B, 0x0C]);
        assert_eq!(nsap_addr(b"0x123", 20), Vec::<u8>::new(), "an odd digit");
        assert_eq!(nsap_addr(b"4700", 20), Vec::<u8>::new(), "no 0x");
        assert_eq!(nsap_addr(b"0x47zz", 20), Vec::<u8>::new());
        assert_eq!(nsap_addr(b"0x010203", 2), vec![1, 2], "at most maxlen");
        assert_eq!(nsap_ntoa(&[0x47, 0x00, 0x05, 0x80, 0xFF]), "0x47.0005.80FF");
        assert_eq!(nsap_ntoa(&[]), "0x");
        assert_eq!(nsap_ntoa(&[0xAB]), "0xAB");
        assert_eq!(nsap_ntoa(&[0; 300]).len(), 2 + MAX_NSAP * 2 + MAX_NSAP / 2);
    }

    #[test]
    fn inet_addr_forms() {
        assert_eq!(parse_inet_addr(b"192.168.1.2"), Some(0xC0A8_0102));
        assert_eq!(parse_inet_addr(b"10.1"), Some(0x0A00_0001), "b fills 24 bits");
        assert_eq!(parse_inet_addr(b"10.1.2"), Some(0x0A01_0002), "c fills 16 bits");
        assert_eq!(parse_inet_addr(b"0x7f.0.0.01"), Some(0x7F00_0001), "hex and octal");
        assert_eq!(parse_inet_addr(b"3232235777"), Some(0xC0A8_0101), "one number");
        assert_eq!(parse_inet_addr(b"256.1.1.1"), None);
        assert_eq!(parse_inet_addr(b"1.2.3.4.5"), None);
        assert_eq!(parse_inet_addr(b"1..2"), None);
        assert_eq!(parse_inet_addr(b"08"), None, "8 is no octal digit");
        assert_eq!(parse_inet_addr(b""), None);
    }

    #[test]
    fn inet_network_and_classes() {
        assert_eq!(parse_inet_network(b"10.1"), Some(0x0A01));
        assert_eq!(parse_inet_network(b"128.2.0"), Some(0x0080_0200));
        assert_eq!(parse_inet_network(b"300"), None);
        assert_eq!(make_addr(10, 5), 0x0A00_0005);
        assert_eq!(make_addr(0x8002, 0x0304), 0x8002_0304);
        assert_eq!(make_addr(0xC0A801, 7), 0xC0A8_0107);
        assert_eq!(split_addr(0x0A00_0005), (5, 10));
        assert_eq!(split_addr(0x8002_0304), (0x0304, 0x8002));
        assert_eq!(split_addr(0xC0A8_0107), (7, 0xC0A801));
        assert_eq!(dotted(0x7F00_0001), "127.0.0.1");
    }

    #[test]
    fn names_pack_and_unpack() {
        let packed = pack_name(b"www.example.com.").unwrap();
        assert_eq!(packed, b"\x03www\x07example\x03com\x00");
        assert_eq!(pack_name(b"").unwrap(), b"\x00", "the root");
        assert_eq!(pack_name(b"a..b"), None);
        assert_eq!(pack_name(&[b'x'; 64]), None, "a label over 63 bytes");
        // A message with the name at 0 and a pointer to its "example.com" at 13.
        let mut msg = packed.clone();
        msg.extend_from_slice(b"\x04mail\xC0\x04");
        assert_eq!(expand_name(&msg, 0), Some((b"www.example.com".to_vec(), 17)));
        assert_eq!(expand_name(&msg, 17), Some((b"mail.example.com".to_vec(), 7)));
        assert_eq!(skip_name(&msg, 17), Some(7));
        assert_eq!(skip_name(&msg, 0), Some(17));
        // A pointer to itself or forwards is refused, as is a cut message.
        assert_eq!(expand_name(b"\xC0\x00", 0), None);
        assert_eq!(expand_name(b"\x03ab", 0), None);
        assert_eq!(skip_name(b"\x03abc", 0), None);
        // A pointer back to the root two bytes before it: the pointer's
        // two bytes are what the name takes (found by the resolver fuzz
        // target: the length was worked out from the root's offset too,
        // which underflowed).
        assert_eq!(expand_name(b"\x00\x00\xC0\x00", 2), Some((Vec::new(), 2)));
        // A pointer to a pointer further back: still the first pointer's two.
        assert_eq!(expand_name(b"\x00\xC0\x00\x00\xC0\x01", 4), Some((Vec::new(), 2)));
    }
}
