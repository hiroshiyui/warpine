// SPDX-License-Identifier: GPL-3.0-or-later
//! PING.EXE, Warpine's ping (ADR-0152; in Rust since round nine T2, the
//! ADR-0148 addendum): ICMP echo requests to a host through a raw ICMP
//! socket, and the replies' round-trip times.
//!
//! ```text
//! PING [-6] [-c count] [-s size] [-w seconds] host
//! ```
//!
//! `-6` pings over IPv6 (ADR-0181): ICMPv6 echo requests (RFC 4443)
//! through a raw ICMPv6 socket, the host's IPv6 address from
//! `getaddrinfo`; its replies come without an IP header, so their lines
//! have no TTL. `-c` the number of requests (default 4; 0 = until
//! Ctrl+C), `-s` the bytes of data in each (default 56), `-w` how long to
//! wait for each reply (default 2 s). Prints a line per reply and the
//! statistics at the end, in the 4.3BSD ping's form. Ends with 0 when a
//! reply came, 1 when none did, 2 on an error.

#![no_std]
#![no_main]

extern crate alloc;
extern crate warpine_os2_rt;

use alloc::vec;
use core::fmt::Write;
use core::net::{IpAddr, Ipv4Addr};
use core::time::Duration;
use warpine_os2::file::Stdout;
use warpine_os2::net::{self, Family, IcmpSocket, NetError};
use warpine_os2::{process, sys, thread};

const DEFAULT_COUNT: u32 = 4;
const DEFAULT_SIZE: usize = 56;
const DEFAULT_WAIT: u32 = 2;
const MAX_SIZE: usize = 8192;
/// An ICMP header's and an ICMPv6 header's length (`ICMP_MINLEN`).
const ICMP_HEADER: usize = 8;
/// The largest packet read: an IP header with options, the header, data.
const PACKET_MAX: usize = 60 + ICMP_HEADER + MAX_SIZE + 64;
const ICMP_ECHO_REPLY: u8 = 0;
const ICMP_ECHO: u8 = 8;
const ICMP6_ECHO_REQUEST: u8 = 128;
const ICMP6_ECHO_REPLY: u8 = 129;
/// Where an IPv4 header keeps its TTL.
const IP_TTL_OFFSET: usize = 8;
/// The time between requests.
const INTERVAL_MS: f64 = 1000.0;

const EXIT_REPLIED: u32 = 0;
const EXIT_NO_REPLY: u32 = 1;
const EXIT_ERROR: u32 = 2;

/// The high-resolution timer, in microseconds.
struct Clock {
    hz: f64,
}

impl Clock {
    fn new() -> Self {
        let mut hz: sys::ULONG = 0;
        // SAFETY: `hz` is a valid place for the frequency.
        unsafe { sys::DosTmrQueryFreq(&mut hz) };
        Clock { hz: f64::from(hz.max(1)) }
    }

    fn now_us(&self) -> f64 {
        let mut t = sys::QWORD { ulLo: 0, ulHi: 0 };
        // SAFETY: `t` is a valid place for the time.
        unsafe { sys::DosTmrQueryTime(&mut t) };
        (f64::from(t.ulHi) * 4_294_967_296.0 + f64::from(t.ulLo)) * 1e6 / self.hz
    }
}

/// The Internet checksum (RFC 1071), in the order it is stored.
fn checksum(data: &[u8]) -> [u8; 2] {
    let mut sum: u32 = data.chunks(2).map(|c| u32::from(c[0]) << 8 | u32::from(*c.get(1).unwrap_or(&0))).sum();
    while sum >> 16 != 0 { sum = (sum & 0xFFFF) + (sum >> 16); }
    (!(sum as u16)).to_be_bytes()
}

/// A number as C's `atoi` reads it: leading digits, 0 without any.
fn atoi(s: &[u8]) -> i64 {
    let (neg, digits) = match s.first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let n = digits.iter().take_while(|b| b.is_ascii_digit())
        .fold(0i64, |n, &d| n.saturating_mul(10).saturating_add(i64::from(d - b'0')));
    if neg { -n } else { n }
}

struct Options {
    count: u32,
    size: usize,
    wait_s: u32,
    v6: bool,
    host: alloc::string::String,
}

fn options() -> Option<Options> {
    let args = process::args();
    let (mut count, mut size, mut wait_s, mut v6, mut host) =
        (i64::from(DEFAULT_COUNT), DEFAULT_SIZE as i64, i64::from(DEFAULT_WAIT), false, None);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_slice();
        if a == b"-6" {
            v6 = true;
        } else if a.len() == 2 && a[0] == b'-' && i + 1 < args.len() {
            let v = atoi(&args[i + 1]);
            match a[1] {
                b'c' => count = v,
                b's' => size = v,
                b'w' => wait_s = v,
                _ => return None,
            }
            i += 1;
        } else if a.first() == Some(&b'-') || host.is_some() {
            return None;
        } else {
            host = Some(alloc::string::String::from_utf8(a.to_vec()).ok()?);
        }
        i += 1;
    }
    let ok = count >= 0 && count <= i64::from(u32::MAX) && (0..=MAX_SIZE as i64).contains(&size)
        && (1..=i64::from(u32::MAX / 1000)).contains(&wait_s);
    ok.then_some(Options { count: count as u32, size: size as usize, wait_s: wait_s as u32, v6, host: host? })
}

/// The host's address: one as it is, else the name's first of the family.
fn address_of(host: &str, v6: bool) -> Option<IpAddr> {
    if !v6 && let Ok(a) = host.parse::<Ipv4Addr>() { return Some(IpAddr::V4(a)); }
    let family = if v6 { Family::V6 } else { Family::V4 };
    net::lookup(host, family).ok()?.addrs.next().map(|a| a.ip())
}

/// The echo request `seq` of `size` bytes of data, its checksum filled in
/// for ICMP (the kernel fills in ICMPv6's, RFC 3542 §3.1).
fn request(out: &mut [u8], v6: bool, ident: u16, seq: u16, size: usize) -> usize {
    let len = ICMP_HEADER + size;
    out[..len].fill(0);
    out[0] = if v6 { ICMP6_ECHO_REQUEST } else { ICMP_ECHO };
    out[4..6].copy_from_slice(&ident.to_be_bytes());
    out[6..8].copy_from_slice(&seq.to_be_bytes());
    for (k, b) in out[ICMP_HEADER..len].iter_mut().enumerate() { *b = k as u8; }
    if !v6 {
        let sum = checksum(&out[..len]);
        out[2..4].copy_from_slice(&sum);
    }
    len
}

/// A reply to request `seq`: its ICMP bytes and, for IPv4, its TTL.
fn reply(packet: &[u8], v6: bool, ident: u16, seq: u16) -> Option<(usize, Option<u8>)> {
    let (icmp, ttl) = if v6 {
        (packet, None)
    } else {
        let hl = usize::from(*packet.first()? & 0x0F) * 4;
        (packet.get(hl..)?, Some(*packet.get(IP_TTL_OFFSET)?))
    };
    let want = if v6 { ICMP6_ECHO_REPLY } else { ICMP_ECHO_REPLY };
    let matches = icmp.len() >= ICMP_HEADER && icmp[0] == want
        && icmp[4..6] == ident.to_be_bytes() && icmp[6..8] == seq.to_be_bytes();
    matches.then_some((icmp.len(), ttl))
}

fn ping(out: &mut Stdout, o: &Options) -> u32 {
    let clock = Clock::new();
    let mut tib: sys::PTIB = core::ptr::null_mut();
    let mut pib: sys::PPIB = core::ptr::null_mut();
    // SAFETY: both are valid places for the blocks' addresses.
    let ident = if unsafe { sys::DosGetInfoBlocks(&mut tib, &mut pib) } == 0 && !pib.is_null() {
        // SAFETY: the PIB is the process's own.
        (unsafe { (*pib).pib_ulpid } & 0xFFFF) as u16
    } else { 0 };
    let host = o.host.as_str();
    let Some(to) = address_of(host, o.v6) else {
        let _ = writeln!(out, "ping: unknown host {host}");
        return EXIT_ERROR;
    };
    let sock = match IcmpSocket::new(o.v6) {
        Ok(s) => s,
        Err(e) => {
            let code = match e { NetError::Os(n) | NetError::Lookup(n) => n, NetError::InvalidInput => 0 };
            let _ = writeln!(out, "ping: cannot open an {} socket (error {code})", if o.v6 { "ICMPv6" } else { "ICMP" });
            return EXIT_ERROR;
        }
    };
    let _ = writeln!(out, "PING {host} ({to}): {} data bytes", o.size);
    out.flush();
    let mut packet = vec![0u8; PACKET_MAX];
    let mut incoming = vec![0u8; PACKET_MAX];
    let (mut sent, mut received) = (0u32, 0u32);
    let (mut tmin, mut tmax, mut tsum) = (0f64, 0f64, 0f64);
    let mut i: u32 = 0;
    while o.count == 0 || i < o.count {
        let seq = i as u16;
        let len = request(&mut packet, o.v6, ident, seq, o.size);
        let start = clock.now_us();
        if let Err(e) = sock.send_to(&packet[..len], to) {
            let code = match e { NetError::Os(n) | NetError::Lookup(n) => n, NetError::InvalidInput => 0 };
            let _ = writeln!(out, "ping: sendto failed (error {code})");
            return EXIT_ERROR;
        }
        sent += 1;
        let deadline = start + f64::from(o.wait_s) * 1e6;
        let mut got = false;
        while !got {
            let left = deadline - clock.now_us();
            if left <= 0.0 { break; }
            let wait = Duration::from_micros(left as u64);
            let Ok(Some((n, from))) = sock.recv_from(&mut incoming, wait) else { break };
            let Some((bytes, ttl)) = reply(&incoming[..n], o.v6, ident, seq) else { continue };
            let ms = (clock.now_us() - start) / 1000.0;
            let _ = match ttl {
                Some(ttl) => writeln!(out, "{bytes} bytes from {from}: icmp_seq={i} ttl={ttl} time={ms:.3} ms"),
                None => writeln!(out, "{bytes} bytes from {from}: icmp_seq={i} time={ms:.3} ms"),
            };
            out.flush();
            if received == 0 || ms < tmin { tmin = ms; }
            if ms > tmax { tmax = ms; }
            tsum += ms;
            received += 1;
            got = true;
        }
        if !got {
            let _ = writeln!(out, "Request timed out: icmp_seq={i}");
            out.flush();
        }
        if o.count == 0 || i + 1 < o.count {
            let rest = INTERVAL_MS - (clock.now_us() - start) / 1000.0;
            if rest > 0.0 { thread::sleep(rest as u32); }
        }
        i = i.wrapping_add(1);
    }
    let _ = writeln!(out, "\n--- {host} ping statistics ---");
    let loss = if sent > 0 { (u64::from(sent - received) * 100 / u64::from(sent)) as u32 } else { 0 };
    let _ = writeln!(out, "{sent} packets transmitted, {received} packets received, {loss}% packet loss");
    if received > 0 {
        let _ = writeln!(out, "round-trip min/avg/max = {tmin:.3}/{:.3}/{tmax:.3} ms", tsum / f64::from(received));
    }
    if received > 0 { EXIT_REPLIED } else { EXIT_NO_REPLY }
}

#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let mut out = Stdout::new();
    let code = match options() {
        Some(o) => ping(&mut out, &o),
        None => {
            out.write(b"usage: ping [-6] [-c count] [-s size] [-w seconds] host\n");
            EXIT_ERROR
        }
    };
    out.flush();
    code
}
