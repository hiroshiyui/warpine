// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST.EXE (ADR-0152 addendum; in Rust since round nine T2, the ADR-0148
//! addendum): look a name or an address up.
//!
//! ```text
//! HOST name      -> "name has address a.b.c.d", and
//!                   "name has IPv6 address x:y::z" for each IPv6 one
//! HOST a.b.c.d   -> "a.b.c.d is name"
//! HOST x:y::z    -> "x:y::z is name"
//! ```
//!
//! Names are looked up with `getaddrinfo` and addresses with `getnameinfo`
//! at both widths (TCP32DLL's, ADR-0181, and TCPIP64's), the IPv6
//! addresses in RFC 5952's form; the aliases `gethostbyname` gave the C
//! program's 32-bit build are not named. Ends with 0 when it was found, 1
//! when not (the resolver's error is named), 2 for a wrong command line.

#![no_std]
#![no_main]

extern crate warpine_os2_rt;

use core::fmt::Write;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use warpine_os2::file::Stdout;
use warpine_os2::net::{self, Family, NetError};
use warpine_os2::process;
use warpine_os2::sys::sockets as so;

const EXIT_FOUND: u32 = 0;
const EXIT_NOT_FOUND: u32 = 1;
const EXIT_USAGE: u32 = 2;

/// The resolver's error in words, as `gethostbyname`'s `h_errno` would
/// name it.
fn why(e: NetError) -> &'static str {
    match e {
        NetError::Lookup(eai) if eai == so::EAI_AGAIN as i32 => "no answer now, try again",
        NetError::Lookup(eai) if eai == so::EAI_FAIL as i32 => "the name server failed",
        _ => "not found",
    }
}

/// The text of `b`, which the resolver gave as ASCII.
fn text(b: &[u8]) -> &str {
    core::str::from_utf8(b).unwrap_or("?")
}

/// The name's IPv6 addresses, each headed by `official`; how many there were.
fn ipv6_addresses(out: &mut Stdout, name: &str, official: &str) -> usize {
    let Ok(found) = net::lookup(name, Family::V6) else { return 0 };
    let mut n = 0;
    for a in found.addrs {
        let _ = writeln!(out, "{official} has IPv6 address {}", a.ip());
        n += 1;
    }
    n
}

/// HOST address: the address's name.
fn address(out: &mut Stdout, arg: &str, addr: IpAddr) -> u32 {
    let mut buf = [0u8; so::NI_MAXHOST as usize];
    match net::name_of(addr, &mut buf) {
        Ok(name) => {
            let _ = writeln!(out, "{arg} is {}", text(name));
            EXIT_FOUND
        }
        Err(e) => {
            // An IPv6 address's error is always "not found", as the C
            // program had it.
            let e = if addr.is_ipv6() { NetError::Lookup(0) } else { e };
            let _ = writeln!(out, "host: {arg}: {}", why(e));
            EXIT_NOT_FOUND
        }
    }
}

/// HOST name: its IPv4 addresses, then its IPv6 ones.
fn name(out: &mut Stdout, arg: &str) -> u32 {
    let found = match net::lookup(arg, Family::V4) {
        Ok(found) if found.addrs.clone().next().is_some() => found,
        other => {
            // A name with IPv6 addresses only.
            if ipv6_addresses(out, arg, arg) > 0 { return EXIT_FOUND; }
            let e = other.err().unwrap_or(NetError::Lookup(0));
            let _ = writeln!(out, "host: {arg}: {}", why(e));
            return EXIT_NOT_FOUND;
        }
    };
    let official = found.canonical_name().map_or(arg, text);
    for a in found.addrs.clone() {
        let _ = writeln!(out, "{official} has address {}", a.ip());
    }
    ipv6_addresses(out, arg, official);
    EXIT_FOUND
}

fn run(out: &mut Stdout) -> u32 {
    let args = process::args();
    let arg = match args.as_slice() {
        [one] if one.first() != Some(&b'-') => core::str::from_utf8(one).ok(),
        _ => None,
    };
    let Some(arg) = arg else {
        out.write(b"usage: host name | host a.b.c.d\n");
        return EXIT_USAGE;
    };
    if let Ok(v6) = arg.parse::<Ipv6Addr>() {
        address(out, arg, IpAddr::V6(v6))
    } else if let Ok(v4) = arg.parse::<Ipv4Addr>() {
        address(out, arg, IpAddr::V4(v4))
    } else {
        name(out, arg)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let mut out = Stdout::new();
    let code = run(&mut out);
    out.flush();
    code
}
