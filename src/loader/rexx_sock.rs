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

/// `SockSend`: `data` in pieces that do not wait, waiting for room
/// between them, so that HALT stops a send to a peer that reads nothing
/// (code review 2026-12-03). A socket set non-blocking sends what fits
/// once. A failure after some bytes went gives their count.
fn send_all(fd: i32, data: &[u8], flags: i32, stop: &dyn Fn() -> bool) -> SockReply {
    // SAFETY: F_GETFL only reads the descriptor's flags.
    let nonblocking = unsafe { libc::fcntl(fd, libc::F_GETFL) } & libc::O_NONBLOCK != 0;
    let mut done = 0usize;
    loop {
        if let Err(e) = wait(fd, libc::POLLOUT, stop) {
            return if done > 0 { ok(done as i64) } else { fail(e) };
        }
        let rest = &data[done..];
        // SAFETY: `rest` is a live buffer of its own length.
        let n = unsafe {
            libc::send(fd, rest.as_ptr() as *const libc::c_void, rest.len(), flags | libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT)
        };
        if n < 0 {
            let again = std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock;
            if again && !nonblocking { continue; }
            return if done > 0 { ok(done as i64) } else { fail(errno()) };
        }
        done += n as usize;
        if done >= data.len() || nonblocking { return ok(done as i64); }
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
            match shared.socket_mgr.lock_or_recover().alloc(fd) {
                Some(h) => ok(i64::from(h)),
                None => fail(libc::EMFILE as u32),
            }
        }
        SockCall::Bind { s, addr } | SockCall::Connect { s, addr } => {
            let Some(sock) = fd_of(s) else { return fail(EBADF) };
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
            let Some(sock) = fd_of(s) else { return fail(EBADF) };
            let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
            // SAFETY: listen on our own descriptor.
            if unsafe { libc::listen(fd, backlog) } == 0 { ok(0) } else { fail(errno()) }
        }
        SockCall::Accept { s } => {
            let Some(sock) = fd_of(s) else { return fail(EBADF) };
            let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
            if let Err(e) = wait(fd, libc::POLLIN, stop) { return fail(e); }
            // SAFETY: an all-zero sockaddr_in is valid; its size is passed.
            let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let new = unsafe { libc::accept4(fd, &mut sa as *mut _ as *mut libc::sockaddr, &mut len, libc::SOCK_CLOEXEC) };
            if new < 0 { return fail(errno()); }
            let Some(h) = shared.socket_mgr.lock_or_recover().alloc(new) else { return fail(libc::EMFILE as u32) };
            SockReply { rc: i64::from(h), addr: Some(from_sockaddr(&sa)), ..Default::default() }
        }
        SockCall::Send { s, data, flags } => {
            let Some(sock) = fd_of(s) else { return fail(EBADF) };
            let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
            send_all(fd, &data, flags, stop)
        }
        SockCall::Recv { s, len, flags } => {
            let Some(sock) = fd_of(s) else { return fail(EBADF) };
            let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
            if let Err(e) = wait(fd, libc::POLLIN, stop) { return fail(e); }
            let mut buf = vec![0u8; len.min(MAX_RECV)];
            // SAFETY: `buf` is a live buffer of its own length.
            let n = unsafe { libc::recv(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), flags) };
            if n < 0 { return fail(errno()); }
            buf.truncate(n as usize);
            SockReply { rc: n as i64, data: buf, ..Default::default() }
        }
        SockCall::Shutdown { s, how } => {
            let Some(sock) = fd_of(s) else { return fail(EBADF) };
            let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
            // SAFETY: shutdown on our own descriptor.
            if unsafe { libc::shutdown(fd, how) } == 0 { ok(0) } else { fail(errno()) }
        }
        SockCall::Close { s } => {
            let fd = u32::try_from(s).ok().and_then(|h| shared.socket_mgr.lock_or_recover().remove(h));
            let Some(fd) = fd else { return fail(EBADF) };
            match super::tcpip::close_socket(fd) { Ok(()) => ok(0), Err(e) => fail(errno_to_soce(e).max(0) as u32) }
        }
        SockCall::PeerName { s } | SockCall::SockName { s } => {
            let Some(sock) = fd_of(s) else { return fail(EBADF) };
            let fd = std::os::fd::AsRawFd::as_raw_fd(&*sock);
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
            match own.or_else(|| super::resolver::interruptible(move || super::tcpip::reverse_name(addr), stop).flatten()) {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Code review 2026-12-03: a SockSend to a peer that reads nothing
    /// stops at HALT with the bytes sent so far.
    #[test]
    fn a_send_to_a_peer_that_reads_nothing_stops_at_halt() {
        let mut fds = [0; 2];
        // SAFETY: socketpair writes two new descriptors into `fds`.
        assert_eq!(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) }, 0);
        let start = std::time::Instant::now();
        let stop = || start.elapsed() > std::time::Duration::from_millis(200);
        let r = send_all(fds[0], &vec![0u8; 64 << 20], 0, &stop);
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "stopped");
        assert!(r.rc > 0 && (r.rc as usize) < 64 << 20, "the bytes sent before HALT: {}", r.rc);
        // SAFETY: closing our own descriptors.
        unsafe { libc::close(fds[0]); libc::close(fds[1]); }
    }

    #[test]
    fn a_send_the_peer_takes_goes_whole() {
        let mut fds = [0; 2];
        // SAFETY: as above.
        assert_eq!(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) }, 0);
        let r = send_all(fds[0], b"hello", 0, &|| false);
        assert_eq!(r.rc, 5);
        // SAFETY: as above.
        unsafe { libc::close(fds[0]); libc::close(fds[1]); }
    }
}
