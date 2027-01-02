// SPDX-License-Identifier: GPL-3.0-or-later
//
// The sockets of rxSock (ADR-0153), for both hosts of the REXX interpreter
// (the built-in CMD.EXE and a program's RexxStart). They are the process's
// sockets: numbers from `SocketManager`, the same table SO32DLL's calls use,
// on Linux file descriptors. As for guest sockets (`tcpip.rs`), only
// Internet sockets of type stream, datagram or raw are made.
//
// A call that waits (accept, connect, recv, send) does so as SO32DLL's do
// (`sock_io.rs`), and gives up with EINTR when the program is asked to stop
// (Ctrl+C, HALT).

use super::mutex_ext::MutexExt;
use super::rexx::interp::{HostEntry, SockAddr, SockCall, SockReply};
use super::sock_io::{Sock, Waiting, Way};
use super::tcpip::{check_socket_kind, errno_to_soce, AF_INET, SOCE_INTR, SOCE_NOTSOCK};
use super::SharedState;

/// A number that is no socket, as SO32DLL's calls answer it.
const ENOTSOCK: u32 = SOCE_NOTSOCK as u32;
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

/// A socket error as a reply's.
fn refused(soce: i32) -> SockReply {
    fail(soce.max(0) as u32)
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

/// The bytes of [`sockaddr`].
fn sockaddr_bytes(a: SockAddr) -> Vec<u8> {
    let mut bytes = (AF_INET as libc::sa_family_t).to_ne_bytes().to_vec();
    bytes.extend(a.port.to_be_bytes());
    bytes.extend(a.addr);
    bytes.resize(std::mem::size_of::<libc::sockaddr_in>(), 0);
    bytes
}

/// The address in host sockaddr `bytes`, if it is an `AF_INET` one.
fn from_bytes(bytes: &[u8]) -> Option<SockAddr> {
    match super::sockaddr::to_socket_addr(bytes)? {
        std::net::SocketAddr::V4(a) => Some(SockAddr { addr: a.ip().octets(), port: a.port() }),
        std::net::SocketAddr::V6(_) => None,
    }
}

fn from_sockaddr(s: &libc::sockaddr_in) -> SockAddr {
    SockAddr { addr: s.sin_addr.s_addr.to_ne_bytes(), port: u16::from_be(s.sin_port) }
}

/// Run `call` on the process's sockets.
pub fn perform(shared: &SharedState, stop: &dyn Fn() -> bool, call: SockCall) -> SockReply {
    let fd_of = |s: i64| u32::try_from(s).ok().and_then(|h| shared.socket_mgr.lock_or_recover().lookup(h));
    // What ends a wait on a socket: HALT, `so_cancel` or another thread's
    // close (the sockets are the process's, and its C code may use them).
    let ends = |sock: &Sock| {
        let told = shared.socket_mgr.lock_or_recover().wait_ends(std::os::fd::AsRawFd::as_raw_fd(sock), SOCE_NOTSOCK);
        told.or_else(|| stop().then_some(SOCE_INTR))
    };
    match call {
        SockCall::Socket { ty, protocol } => {
            if let Err(e) = check_socket_kind(AF_INET, ty as u32) { return fail(e as u32); }
            // SAFETY: plain socket(2); close-on-exec, as guest sockets.
            let fd = unsafe { libc::socket(libc::AF_INET, ty | libc::SOCK_CLOEXEC, protocol) };
            if fd < 0 { return fail(errno()); }
            match shared.socket_mgr.lock_or_recover().alloc(fd) {
                Some(h) => ok(i64::from(h)),
                None => fail(libc::EMFILE as u32),
            }
        }
        SockCall::Bind { s, addr } | SockCall::Connect { s, addr } => {
            let Some(sock) = fd_of(s) else { return fail(ENOTSOCK) };
            let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
            let sa = sockaddr(addr);
            let len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let ptr = &sa as *const _ as *const libc::sockaddr;
            if matches!(call, SockCall::Bind { .. }) {
                // A client's network binds no chosen port (see `so_bind`).
                if super::inherit::client_network_only() && addr.port != 0 {
                    return fail(super::tcpip::SOCE_ACCES as u32);
                }
                // SAFETY: `sa` is a live sockaddr_in of `len` bytes.
                return if unsafe { libc::bind(fd, ptr, len) } == 0 { ok(0) } else { fail(errno()) };
            }
            match sock.connect(&sockaddr_bytes(addr), Waiting { ends: &|| ends(&sock), background: false }) {
                Ok(()) => ok(0),
                Err(e) => refused(e),
            }
        }
        SockCall::Listen { s, backlog } => {
            let Some(sock) = fd_of(s) else { return fail(ENOTSOCK) };
            let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
            // SAFETY: listen on our own descriptor.
            if unsafe { libc::listen(fd, backlog) } == 0 { ok(0) } else { fail(errno()) }
        }
        SockCall::Accept { s } => {
            let Some(sock) = fd_of(s) else { return fail(ENOTSOCK) };
            let ends = || ends(&sock);
            match sock.retry(Way::Receive, 0, Waiting { ends: &ends, background: false }, || shared.socket_mgr.lock_or_recover().accept(&sock)) {
                Ok((h, peer)) => SockReply { rc: i64::from(h), addr: from_bytes(&peer), ..Default::default() },
                Err(e) => refused(e),
            }
        }
        SockCall::Send { s, data, flags } => {
            let Some(sock) = fd_of(s) else { return fail(ENOTSOCK) };
            match sock.send(&data, flags as u32, None, Waiting { ends: &|| ends(&sock), background: false }) {
                Ok(n) => ok(n as i64),
                Err(e) => refused(e),
            }
        }
        SockCall::Recv { s, len, flags } => {
            let Some(sock) = fd_of(s) else { return fail(ENOTSOCK) };
            match sock.receive(len.min(MAX_RECV), flags as u32, Waiting { ends: &|| ends(&sock), background: false }) {
                Ok((data, _)) => SockReply { rc: data.len() as i64, data, ..Default::default() },
                Err(e) => refused(e),
            }
        }
        SockCall::Shutdown { s, how } => {
            let Some(sock) = fd_of(s) else { return fail(ENOTSOCK) };
            let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
            // SAFETY: shutdown on our own descriptor.
            if unsafe { libc::shutdown(fd, how) } == 0 { ok(0) } else { fail(errno()) }
        }
        SockCall::Close { s } => {
            let fd = u32::try_from(s).ok().and_then(|h| shared.socket_mgr.lock_or_recover().remove(h));
            let Some(fd) = fd else { return fail(ENOTSOCK) };
            match super::tcpip::close_socket(fd) { Ok(()) => ok(0), Err(e) => fail(errno_to_soce(e).max(0) as u32) }
        }
        SockCall::PeerName { s } | SockCall::SockName { s } => {
            let Some(sock) = fd_of(s) else { return fail(ENOTSOCK) };
            let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
            // SAFETY: an all-zero sockaddr_in is valid; its size is passed.
            let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let p = &mut sa as *mut _ as *mut libc::sockaddr;
            let rc = if matches!(call, SockCall::PeerName { .. }) {
                unsafe { libc::getpeername(fd, p, &mut len) }
            } else {
                // SAFETY: as above.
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
                super::resolver::interruptible(move || super::resolver::host_address(&text), stop).flatten()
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
            match own.or_else(|| super::resolver::interruptible(move || super::tcpip::reverse_name(addr), stop).and_then(Result::ok)) {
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
