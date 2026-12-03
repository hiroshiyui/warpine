// SPDX-License-Identifier: GPL-3.0-or-later
//
// rxSock (ADR-0153): REXX socket functions under the names and calling
// conventions IBM's rxSock function package documents (RXSOCK.DOC,
// version 1.0, by Patrick Mueller): SockLoadFuncs / SockDropFuncs,
// SockSocket, SockBind, SockConnect, SockListen, SockAccept, SockSend,
// SockRecv, SockShutDown, SockSoClose, SockGetHostByName,
// SockGetHostByAddr, SockGetHostId, SockGetPeerName, SockGetSockName and
// SockInit. Our own code; IBM's RXSOCK.DLL is not used.
//
// Addresses and hosts are stems the caller names ("addr.!"): their
// !family, !port and !addr tails; a host's !name, !alias.0 … !alias.n,
// !addrtype and !addr. After every call the variables ERRNO (the error's
// name, "EWOULDBLOCK" …, or its number; 0 for none) and H_ERRNO
// ("HOST_NOT_FOUND" …) are set.
//
// The functions are registered as on OS/2: RxFuncAdd of SockLoadFuncs in
// module RXSOCK, then SockLoadFuncs(); the sockets themselves are the
// host's (`Host::sock`). Unverified (Warpine's own): the result of a
// function given a stem it cannot read (-1 with EINVAL); SockLoadFuncs
// printing nothing.

use std::collections::HashMap;

use super::builtins::{bad, count, opt, req, set_named, whole_arg, whole_out, Args};
use super::expr::symbol_expr;
use super::interp::{HostEntry, Interp, SockAddr, SockCall, SockReply, R};

/// The module name RxFuncAdd takes.
pub const MODULE: &[u8] = b"RXSOCK";

/// The rxSock functions there are.
const FUNCTIONS: [&str; 17] = [
    "SOCKACCEPT", "SOCKBIND", "SOCKCONNECT", "SOCKDROPFUNCS", "SOCKGETHOSTBYADDR", "SOCKGETHOSTBYNAME",
    "SOCKGETHOSTID", "SOCKGETPEERNAME", "SOCKGETSOCKNAME", "SOCKINIT", "SOCKLISTEN", "SOCKLOADFUNCS", "SOCKRECV",
    "SOCKSEND", "SOCKSHUTDOWN", "SOCKSOCKET", "SOCKSOCLOSE",
];

/// The socket types and protocols SockSocket takes.
const SOCK_STREAM: i32 = 1;
const SOCK_DGRAM: i32 = 2;
const SOCK_RAW: i32 = 3;
const IPPROTO_TCP: i32 = 6;
const IPPROTO_UDP: i32 = 17;
/// The flags SockSend / SockRecv take.
const MSG_OOB: i32 = 1;
const MSG_PEEK: i32 = 2;
const MSG_DONTROUTE: i32 = 4;
/// BSD's EINVAL, for a stem that names no address.
const EINVAL: u32 = 22;
/// The longest SockRecv.
const MAX_RECV: usize = 1 << 20;

/// The socket errors by their BSD number, as ERRNO names them.
const ERRNO_NAMES: [(u32, &str); 32] = [
    (35, "EWOULDBLOCK"), (36, "EINPROGRESS"), (37, "EALREADY"), (38, "ENOTSOCK"), (39, "EDESTADDRREQ"),
    (40, "EMSGSIZE"), (41, "EPROTOTYPE"), (42, "ENOPROTOOPT"), (43, "EPROTONOSUPPORT"), (44, "ESOCKTNOSUPPORT"),
    (45, "EOPNOTSUPP"), (46, "EPFNOSUPPORT"), (47, "EAFNOSUPPORT"), (48, "EADDRINUSE"), (49, "EADDRNOTAVAIL"),
    (50, "ENETDOWN"), (51, "ENETUNREACH"), (52, "ENETRESET"), (53, "ECONNABORTED"), (54, "ECONNRESET"),
    (55, "ENOBUFS"), (56, "EISCONN"), (57, "ENOTCONN"), (58, "ESHUTDOWN"), (59, "ETOOMANYREFS"),
    (60, "ETIMEDOUT"), (61, "ECONNREFUSED"), (62, "ELOOP"), (63, "ENAMETOOLONG"), (64, "EHOSTDOWN"),
    (65, "EHOSTUNREACH"), (66, "ENOTEMPTY"),
];
/// The resolver's errors, as H_ERRNO names them.
const H_ERRNO_NAMES: [(u32, &str); 4] = [(1, "HOST_NOT_FOUND"), (2, "TRY_AGAIN"), (3, "NO_RECOVERY"), (4, "NO_ADDRESS")];

/// Whether `entry` is an rxSock function.
pub fn is_function(entry: &[u8]) -> bool {
    FUNCTIONS.iter().any(|f| f.as_bytes() == entry)
}

/// Every rxSock function, registered under its own name.
fn all_registered() -> HashMap<Vec<u8>, Vec<u8>> {
    FUNCTIONS.iter().map(|f| (f.as_bytes().to_vec(), f.as_bytes().to_vec())).collect()
}

/// An error number as ERRNO / H_ERRNO show it: its name, or the number.
pub fn error_name(n: u32, names: &[(u32, &str)]) -> Vec<u8> {
    names.iter().find(|(k, _)| *k == n).map_or_else(|| n.to_string().into_bytes(), |(_, s)| s.as_bytes().to_vec())
}

/// A dotted address (`9.23.19.63`); `INADDR_ANY` is 0.0.0.0.
pub fn parse_dotted(text: &[u8]) -> Option<[u8; 4]> {
    let t = text.trim_ascii();
    if t.eq_ignore_ascii_case(b"INADDR_ANY") { return Some([0; 4]); }
    let parts: Vec<&[u8]> = t.split(|&b| b == b'.').collect();
    if parts.len() != 4 { return None; }
    let mut out = [0u8; 4];
    for (o, p) in out.iter_mut().zip(parts) {
        if p.is_empty() || p.len() > 3 || !p.iter().all(u8::is_ascii_digit) { return None; }
        *o = std::str::from_utf8(p).ok()?.parse().ok()?;
    }
    Some(out)
}

fn dotted(a: [u8; 4]) -> Vec<u8> {
    format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3]).into_bytes()
}

/// Call rxSock function `entry`, or `None` if there is none.
pub fn call(i: &mut Interp, entry: &[u8], a: Args) -> Option<R<Vec<u8>>> {
    if !is_function(entry) { return None; }
    let n = entry;
    let result = (|| -> R<Vec<u8>> {
        match entry {
            b"SOCKLOADFUNCS" => { i.functions.extend(all_registered()); Ok(b"0".to_vec()) }
            b"SOCKDROPFUNCS" => {
                count(n, a, 0, 0)?;
                i.functions.retain(|_, e| !is_function(e));
                Ok(b"0".to_vec())
            }
            b"SOCKINIT" => { count(n, a, 0, 0)?; done(i, SockReply::default()) }
            b"SOCKSOCKET" => {
                count(n, a, 3, 3)?;
                if !req(a, 0).trim_ascii().eq_ignore_ascii_case(b"AF_INET") { return Err(bad(n, "the domain must be AF_INET")); }
                let ty = match req(a, 1).trim_ascii().to_ascii_uppercase().as_slice() {
                    b"SOCK_STREAM" => SOCK_STREAM,
                    b"SOCK_DGRAM" => SOCK_DGRAM,
                    b"SOCK_RAW" => SOCK_RAW,
                    _ => return Err(bad(n, "an unknown socket type")),
                };
                let protocol = match req(a, 2).trim_ascii().to_ascii_uppercase().as_slice() {
                    b"0" => 0,
                    b"IPPROTO_TCP" => IPPROTO_TCP,
                    b"IPPROTO_UDP" => IPPROTO_UDP,
                    _ => return Err(bad(n, "an unknown protocol")),
                };
                let r = i.host.sock(SockCall::Socket { ty, protocol });
                done(i, r)
            }
            b"SOCKBIND" | b"SOCKCONNECT" => {
                count(n, a, 2, 2)?;
                let s = whole_arg(i, n, a, 0, 0, 0)?;
                let Some(addr) = read_address(i, req(a, 1))? else { return done(i, SockReply { rc: -1, errno: EINVAL, ..Default::default() }) };
                let call = if entry == b"SOCKBIND" { SockCall::Bind { s, addr } } else { SockCall::Connect { s, addr } };
                let r = i.host.sock(call);
                done(i, r)
            }
            b"SOCKLISTEN" => {
                count(n, a, 2, 2)?;
                let (s, backlog) = (whole_arg(i, n, a, 0, 0, 0)?, whole_arg(i, n, a, 1, 0, 0)?.min(i32::MAX as i64) as i32);
                let r = i.host.sock(SockCall::Listen { s, backlog });
                done(i, r)
            }
            b"SOCKACCEPT" => {
                count(n, a, 1, 2)?;
                let s = whole_arg(i, n, a, 0, 0, 0)?;
                let r = i.host.sock(SockCall::Accept { s });
                if let (Some(stem), Some(addr)) = (opt(a, 1), r.addr) { write_address(i, n, stem, addr)?; }
                done(i, r)
            }
            b"SOCKGETPEERNAME" | b"SOCKGETSOCKNAME" => {
                count(n, a, 2, 2)?;
                let s = whole_arg(i, n, a, 0, 0, 0)?;
                let call = if entry == b"SOCKGETPEERNAME" { SockCall::PeerName { s } } else { SockCall::SockName { s } };
                let r = i.host.sock(call);
                if let Some(addr) = r.addr { write_address(i, n, req(a, 1), addr)?; }
                done(i, r)
            }
            b"SOCKSEND" => {
                count(n, a, 2, 3)?;
                let s = whole_arg(i, n, a, 0, 0, 0)?;
                let flags = flag_arg(n, opt(a, 2), &[(b"MSG_OOB", MSG_OOB), (b"MSG_DONTROUTE", MSG_DONTROUTE)])?;
                let r = i.host.sock(SockCall::Send { s, data: req(a, 1).to_vec(), flags });
                done(i, r)
            }
            b"SOCKRECV" => {
                count(n, a, 3, 4)?;
                let s = whole_arg(i, n, a, 0, 0, 0)?;
                let len = whole_arg(i, n, a, 2, 0, 0)?.min(MAX_RECV as i64) as usize;
                let flags = flag_arg(n, opt(a, 3), &[(b"MSG_OOB", MSG_OOB), (b"MSG_PEEK", MSG_PEEK)])?;
                let r = i.host.sock(SockCall::Recv { s, len, flags });
                set_named(i, n, req(a, 1).trim_ascii(), if r.rc > 0 { r.data.clone() } else { Vec::new() })?;
                done(i, r)
            }
            b"SOCKSHUTDOWN" => {
                count(n, a, 2, 2)?;
                let (s, how) = (whole_arg(i, n, a, 0, 0, 0)?, whole_arg(i, n, a, 1, 0, 0)?.min(2) as i32);
                let r = i.host.sock(SockCall::Shutdown { s, how });
                done(i, r)
            }
            b"SOCKSOCLOSE" => {
                count(n, a, 1, 1)?;
                let s = whole_arg(i, n, a, 0, 0, 0)?;
                let r = i.host.sock(SockCall::Close { s });
                done(i, r)
            }
            b"SOCKGETHOSTBYNAME" | b"SOCKGETHOSTBYADDR" => {
                count(n, a, 2, 2)?;
                let call = if entry == b"SOCKGETHOSTBYNAME" {
                    SockCall::HostByName { name: req(a, 0).trim_ascii().to_vec(), etc: i.host.get_env(b"ETC") }
                } else {
                    match parse_dotted(req(a, 0)) {
                        Some(addr) => SockCall::HostByAddr { addr, etc: i.host.get_env(b"ETC") },
                        None => return done(i, SockReply { rc: 1, h_errno: 1, ..Default::default() }).map(|_| b"1".to_vec()),
                    }
                };
                let r = i.host.sock(call);
                let found = r.host.clone();
                done(i, r)?;
                Ok(match found {
                    Some(h) => { write_host(i, n, req(a, 1), &h)?; b"0".to_vec() }
                    None => b"1".to_vec(),
                })
            }
            b"SOCKGETHOSTID" => {
                count(n, a, 0, 0)?;
                let r = i.host.sock(SockCall::HostId);
                let addr = r.addr.map(|a| a.addr).unwrap_or([0; 4]);
                done(i, r)?;
                Ok(dotted(addr))
            }
            _ => unreachable!("every function is listed"),
        }
    })();
    Some(result)
}

/// Set ERRNO and H_ERRNO from `r`; its C return value as the result.
fn done(i: &mut Interp, r: SockReply) -> R<Vec<u8>> {
    let errno = if r.errno == 0 { b"0".to_vec() } else { error_name(r.errno, &ERRNO_NAMES) };
    let h_errno = if r.h_errno == 0 { b"0".to_vec() } else { error_name(r.h_errno, &H_ERRNO_NAMES) };
    i.set_var(b"ERRNO", errno)?;
    i.set_var(b"H_ERRNO", h_errno)?;
    Ok(whole_out(r.rc))
}

/// A flags argument: one of `names`, or none (0).
fn flag_arg(n: &[u8], arg: Option<&[u8]>, names: &[(&[u8], i32)]) -> R<i32> {
    let Some(a) = arg.map(|a| a.trim_ascii()).filter(|a| !a.is_empty()) else { return Ok(0) };
    names.iter().find(|(k, _)| a.eq_ignore_ascii_case(k)).map(|(_, v)| *v).ok_or_else(|| bad(n, "an unknown flag"))
}

/// The value of variable `stem` + `tail` (upper case); `None` when unset.
fn stem_value(i: &mut Interp, stem: &[u8], tail: &[u8]) -> R<Option<Vec<u8>>> {
    let name = [stem.trim_ascii().to_ascii_uppercase().as_slice(), tail].concat();
    let e = symbol_expr(&name);
    let v = i.symbol_value(&e)?;
    Ok((v != name).then_some(v))
}

/// The address an `address` stem holds; `None` when it holds none.
fn read_address(i: &mut Interp, stem: &[u8]) -> R<Option<SockAddr>> {
    let family = stem_value(i, stem, b"FAMILY")?;
    if family.as_ref().is_some_and(|f| !f.trim_ascii().eq_ignore_ascii_case(b"AF_INET")) { return Ok(None); }
    let port = stem_value(i, stem, b"PORT")?.and_then(|p| std::str::from_utf8(&p).ok()?.trim().parse::<u16>().ok());
    let addr = stem_value(i, stem, b"ADDR")?.and_then(|a| parse_dotted(&a));
    Ok(port.zip(addr).map(|(port, addr)| SockAddr { addr, port }))
}

/// Set an `address` stem.
fn write_address(i: &mut Interp, n: &[u8], stem: &[u8], a: SockAddr) -> R<()> {
    let stem = stem.trim_ascii().to_ascii_uppercase();
    set_named(i, n, &[stem.as_slice(), b"FAMILY"].concat(), b"AF_INET".to_vec())?;
    set_named(i, n, &[stem.as_slice(), b"PORT"].concat(), whole_out(i64::from(a.port)))?;
    set_named(i, n, &[stem.as_slice(), b"ADDR"].concat(), dotted(a.addr))
}

/// Set a `host` stem.
fn write_host(i: &mut Interp, n: &[u8], stem: &[u8], h: &HostEntry) -> R<()> {
    let stem = stem.trim_ascii().to_ascii_uppercase();
    set_named(i, n, &[stem.as_slice(), b"NAME"].concat(), h.name.clone())?;
    set_named(i, n, &[stem.as_slice(), b"ALIAS.0"].concat(), whole_out(h.aliases.len() as i64))?;
    for (k, alias) in h.aliases.iter().enumerate() {
        set_named(i, n, &[stem.as_slice(), b"ALIAS.", (k + 1).to_string().as_bytes()].concat(), alias.clone())?;
    }
    set_named(i, n, &[stem.as_slice(), b"ADDRTYPE"].concat(), b"AF_INET".to_vec())?;
    set_named(i, n, &[stem.as_slice(), b"ADDR"].concat(), dotted(h.addr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotted_addresses_and_error_names() {
        assert_eq!(parse_dotted(b"9.23.19.63"), Some([9, 23, 19, 63]));
        assert_eq!(parse_dotted(b"inaddr_any"), Some([0; 4]));
        assert_eq!(parse_dotted(b"1.2.3"), None);
        assert_eq!(parse_dotted(b"1.2.3.256"), None);
        assert_eq!(parse_dotted(b"a.b.c.d"), None);
        assert_eq!(dotted([127, 0, 0, 1]), b"127.0.0.1");
        assert_eq!(error_name(61, &ERRNO_NAMES), b"ECONNREFUSED");
        assert_eq!(error_name(4, &ERRNO_NAMES), b"4", "a number when it has no name");
        assert_eq!(error_name(1, &H_ERRNO_NAMES), b"HOST_NOT_FOUND");
    }
}
