// SPDX-License-Identifier: GPL-3.0-or-later
//
// The sockets of rxSock (ADR-0153), for both hosts of the REXX interpreter
// (the built-in CMD.EXE and a program's RexxStart). They are the process's
// sockets: numbers from `SocketManager`, the same table SO32DLL's calls use,
// on Linux file descriptors. As for guest sockets (`tcpip.rs`), only
// Internet sockets of type stream, datagram or raw are made.
//
// A call that waits (accept, connect, recv, send) polls in slices and gives
// up with EINTR when the program is asked to stop (Ctrl+C, HALT).

use std::net::ToSocketAddrs;
use std::time::Duration;

use super::mutex_ext::MutexExt;
use super::rexx::interp::{HostEntry, SockAddr, SockCall, SockReply};
use super::tcpip::{check_socket_kind, errno_to_soce, AF_INET};
use super::SharedState;

/// How long one wait slice is before the stop request is looked at.
const SLICE: Duration = Duration::from_millis(100);
/// BSD's EINTR and EBADF, as `errno_to_soce` gives them.
const EINTR: u32 = 4;
const EBADF: u32 = 9;
/// The resolver's HOST_NOT_FOUND.
const HOST_NOT_FOUND: u32 = 1;
/// The longest datagram or read taken at once.
const MAX_RECV: usize = 64 * 1024;

fn errno() -> u32 {
    errno_to_soce(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)).max(0) as u32
}

fn fail(errno: u32) -> SockReply {
    SockReply { rc: -1, errno, ..Default::default() }
}

fn ok(rc: i64) -> SockReply {
    SockReply { rc, ..Default::default() }
}

/// A `sockaddr_in` for `a`.
fn sockaddr(a: SockAddr) -> libc::sockaddr_in {
    // SAFETY: an all-zero sockaddr_in is valid.
    let mut s: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    s.sin_family = AF_INET as libc::sa_family_t;
    s.sin_port = a.port.to_be();
    s.sin_addr.s_addr = u32::from_ne_bytes(a.addr);
    s
}

fn from_sockaddr(s: &libc::sockaddr_in) -> SockAddr {
    SockAddr { addr: s.sin_addr.s_addr.to_ne_bytes(), port: u16::from_be(s.sin_port) }
}

/// Wait until `fd` is ready for `events`, in slices; `Err(EINTR)` when
/// `stop` says the program should stop.
fn wait(fd: i32, events: i16, stop: &dyn Fn() -> bool) -> Result<(), u32> {
    loop {
        if stop() { return Err(EINTR); }
        let mut p = libc::pollfd { fd, events, revents: 0 };
        // SAFETY: one live pollfd.
        let n = unsafe { libc::poll(&mut p, 1, SLICE.as_millis() as i32) };
        if n > 0 { return Ok(()); }
        if n < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) { return Err(errno()); }
    }
}

/// Run `call` on the process's sockets.
pub fn perform(shared: &SharedState, stop: &dyn Fn() -> bool, call: SockCall) -> SockReply {
    let fd_of = |s: i64| u32::try_from(s).ok().and_then(|h| shared.socket_mgr.lock_or_recover().lookup(h));
    match call {
        SockCall::Socket { ty, protocol } => {
            if let Err(e) = check_socket_kind(AF_INET, ty as u32) { return fail(e as u32); }
            // SAFETY: plain socket(2); close-on-exec, as guest sockets.
            let fd = unsafe { libc::socket(libc::AF_INET, ty | libc::SOCK_CLOEXEC, protocol) };
            if fd < 0 { return fail(errno()); }
            ok(i64::from(shared.socket_mgr.lock_or_recover().alloc(fd)))
        }
        SockCall::Bind { s, addr } | SockCall::Connect { s, addr } => {
            let Some(fd) = fd_of(s) else { return fail(EBADF) };
            let sa = sockaddr(addr);
            let len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let ptr = &sa as *const _ as *const libc::sockaddr;
            if matches!(call, SockCall::Bind { .. }) {
                // SAFETY: `sa` is a live sockaddr_in of `len` bytes.
                return if unsafe { libc::bind(fd, ptr, len) } == 0 { ok(0) } else { fail(errno()) };
            }
            // Connect without blocking, then wait for it in slices.
            // SAFETY: fcntl on our own descriptor.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
            // SAFETY: as for bind.
            let rc = unsafe { libc::connect(fd, ptr, len) };
            let result = if rc == 0 {
                Ok(())
            } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINPROGRESS) && flags & libc::O_NONBLOCK == 0 {
                wait(fd, libc::POLLOUT, stop).and_then(|()| {
                    let mut err: libc::c_int = 0;
                    let mut l = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
                    // SAFETY: `err` is a live c_int whose size is passed.
                    unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_ERROR, &mut err as *mut _ as *mut libc::c_void, &mut l) };
                    if err == 0 { Ok(()) } else { Err(errno_to_soce(err).max(0) as u32) }
                })
            } else {
                Err(errno())
            };
            unsafe { libc::fcntl(fd, libc::F_SETFL, flags) };
            result.map_or_else(fail, |()| ok(0))
        }
        SockCall::Listen { s, backlog } => {
            let Some(fd) = fd_of(s) else { return fail(EBADF) };
            // SAFETY: listen on our own descriptor.
            if unsafe { libc::listen(fd, backlog) } == 0 { ok(0) } else { fail(errno()) }
        }
        SockCall::Accept { s } => {
            let Some(fd) = fd_of(s) else { return fail(EBADF) };
            if let Err(e) = wait(fd, libc::POLLIN, stop) { return fail(e); }
            // SAFETY: an all-zero sockaddr_in is valid; its size is passed.
            let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let new = unsafe { libc::accept4(fd, &mut sa as *mut _ as *mut libc::sockaddr, &mut len, libc::SOCK_CLOEXEC) };
            if new < 0 { return fail(errno()); }
            let h = shared.socket_mgr.lock_or_recover().alloc(new);
            SockReply { rc: i64::from(h), addr: Some(from_sockaddr(&sa)), ..Default::default() }
        }
        SockCall::Send { s, data, flags } => {
            let Some(fd) = fd_of(s) else { return fail(EBADF) };
            if let Err(e) = wait(fd, libc::POLLOUT, stop) { return fail(e); }
            // SAFETY: `data` is a live buffer of its own length.
            let n = unsafe { libc::send(fd, data.as_ptr() as *const libc::c_void, data.len(), flags | libc::MSG_NOSIGNAL) };
            if n < 0 { fail(errno()) } else { ok(n as i64) }
        }
        SockCall::Recv { s, len, flags } => {
            let Some(fd) = fd_of(s) else { return fail(EBADF) };
            if let Err(e) = wait(fd, libc::POLLIN, stop) { return fail(e); }
            let mut buf = vec![0u8; len.min(MAX_RECV)];
            // SAFETY: `buf` is a live buffer of its own length.
            let n = unsafe { libc::recv(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), flags) };
            if n < 0 { return fail(errno()); }
            buf.truncate(n as usize);
            SockReply { rc: n as i64, data: buf, ..Default::default() }
        }
        SockCall::Shutdown { s, how } => {
            let Some(fd) = fd_of(s) else { return fail(EBADF) };
            // SAFETY: shutdown on our own descriptor.
            if unsafe { libc::shutdown(fd, how) } == 0 { ok(0) } else { fail(errno()) }
        }
        SockCall::Close { s } => {
            let fd = u32::try_from(s).ok().and_then(|h| shared.socket_mgr.lock_or_recover().remove(h));
            let Some(fd) = fd else { return fail(EBADF) };
            // SAFETY: the descriptor was ours and is forgotten now.
            if unsafe { libc::close(fd) } == 0 { ok(0) } else { fail(errno()) }
        }
        SockCall::PeerName { s } | SockCall::SockName { s } => {
            let Some(fd) = fd_of(s) else { return fail(EBADF) };
            // SAFETY: an all-zero sockaddr_in is valid; its size is passed.
            let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let p = &mut sa as *mut _ as *mut libc::sockaddr;
            let rc = if matches!(call, SockCall::PeerName { .. }) {
                unsafe { libc::getpeername(fd, p, &mut len) }
            } else {
                unsafe { libc::getsockname(fd, p, &mut len) }
            };
            if rc != 0 { return fail(errno()); }
            SockReply { rc: 0, addr: Some(from_sockaddr(&sa)), ..Default::default() }
        }
        SockCall::HostByName { name, etc } => {
            let text = String::from_utf8_lossy(&name).into_owned();
            // %ETC%\HOSTS first, then the host's resolver, as gethostbyname.
            let own = etc_hosts(shared, etc.as_deref()).and_then(|h| super::resolver::hosts_by_name(&h, &text));
            let found = own.map(|(n, a)| (n.into_bytes(), a)).or_else(|| {
                format!("{text}:0").to_socket_addrs().ok()
                    .and_then(|mut a| a.find_map(|a| match a { std::net::SocketAddr::V4(v4) => Some(v4.ip().octets()), _ => None }))
                    .map(|a| (name.clone(), a))
            });
            match found {
                Some((name, addr)) => SockReply { rc: 0, host: Some(HostEntry { name, aliases: Vec::new(), addr }), ..Default::default() },
                None => SockReply { rc: 1, h_errno: HOST_NOT_FOUND, ..Default::default() },
            }
        }
        SockCall::HostByAddr { addr, etc } => {
            // %ETC%\HOSTS, then the host's own resolver, as gethostbyaddr.
            let own = etc_hosts(shared, etc.as_deref()).and_then(|h| super::resolver::hosts_by_addr(&h, addr));
            match own.or_else(|| super::tcpip::reverse_name(addr)) {
                Some(name) => SockReply { rc: 0, host: Some(HostEntry { name: name.into_bytes(), aliases: Vec::new(), addr }), ..Default::default() },
                None => SockReply { rc: 1, h_errno: HOST_NOT_FOUND, ..Default::default() },
            }
        }
        SockCall::HostId => {
            // gethostid's value, in network order as OS/2's is.
            // SAFETY: plain gethostid(3).
            let id = unsafe { libc::gethostid() } as u32;
            SockReply { rc: 0, addr: Some(SockAddr { addr: id.to_ne_bytes(), port: 0 }), ..Default::default() }
        }
    }
}

/// The `HOSTS` file in the directory an `ETC` value names, if any.
fn etc_hosts(shared: &SharedState, etc: Option<&[u8]>) -> Option<Vec<u8>> {
    let etc = String::from_utf8_lossy(etc?).into_owned();
    super::tcpip_util::read_etc_file(shared, &etc, super::tcpip_util::ETC_HOSTS)
}
