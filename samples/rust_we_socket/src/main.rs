// SPDX-License-Identifier: GPL-3.0-or-later
//! Sockets from a WE program in Rust: `warpine_os2::net` over TCPIP64
//! (ADR-0181 and its addendum).
//!
//! Build with:
//!   cargo build \
//!     -Z build-std=core,alloc \
//!     -Z build-std-features=compiler-builtins-mem \
//!     -Z json-target-spec \
//!     --target ../../targets/x86_64-warpine-we.json
//!
//! A TCP exchange over 127.0.0.1 and, where the host has it, ::1; a UDP
//! exchange; `lookup_host`; a read timeout; a refused connection. It prints
//! an ok or FAIL line for each and ends with 0 when all pass
//! (`rust_we_sockets_over_tcpip64`).

#![no_std]
#![no_main]

extern crate warpine_os2_rt;

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use core::time::Duration;
use warpine_os2 as os2;
use warpine_os2::net::{lookup_host, ErrorKind, TcpListener, TcpStream, UdpSocket};

static mut FAILED: u32 = 0;

fn check(what: &[u8], ok: bool) {
    let _ = os2::file::write_stdout(if ok { b"ok   " } else { b"FAIL " });
    let _ = os2::file::write_stdout(what);
    let _ = os2::file::write_stdout(b"\r\n");
    if !ok {
        // SAFETY: one thread.
        unsafe { FAILED += 1 };
    }
}

/// Connect, accept, a message each way and the addresses, over `ip`.
fn tcp_over(ip: IpAddr) -> bool {
    let Ok(listener) = TcpListener::bind(SocketAddr::new(ip, 0)) else { return false };
    let Ok(at) = listener.local_addr() else { return false };
    if at.ip() != ip || at.port() == 0 {
        return false;
    }
    // The connection completes in the listen queue before accept.
    let Ok(client) = TcpStream::connect(at) else { return false };
    let Ok((server, peer)) = listener.accept() else { return false };
    let mut buf = [0u8; 16];
    client.write_all(b"ping").is_ok()
        && server.read(&mut buf) == Ok(4) && &buf[..4] == b"ping"
        && server.write_all(b"pong").is_ok()
        && client.read(&mut buf) == Ok(4) && &buf[..4] == b"pong"
        && client.peer_addr() == Ok(at)
        && client.local_addr() == Ok(peer)
        && client.set_nodelay(true).is_ok()
        && client.shutdown(1).is_ok()
        && server.read(&mut buf) == Ok(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let localhost = IpAddr::V4(Ipv4Addr::LOCALHOST);
    check(b"TCP over 127.0.0.1: connect, accept, both ways, addresses, shutdown", tcp_over(localhost));
    if os2::net::can_bind(IpAddr::V6(Ipv6Addr::LOCALHOST)) {
        check(b"TCP over ::1", tcp_over(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    } else {
        let _ = os2::file::write_stdout(b"skipped TCP over ::1: no IPv6 loopback\r\n");
    }

    let udp = (|| {
        let a = UdpSocket::bind(SocketAddr::new(localhost, 0)).ok()?;
        let b = UdpSocket::bind(SocketAddr::new(localhost, 0)).ok()?;
        let b_at = b.local_addr().ok()?;
        a.send_to(b"datagram", b_at).ok()?;
        let mut buf = [0u8; 32];
        let (n, from) = b.recv_from(&mut buf).ok()?;
        Some(n == 8 && &buf[..8] == b"datagram" && Some(from) == a.local_addr().ok())
    })();
    check(b"UDP send_to and recv_from, the sender's address", udp == Some(true));

    let timeout = (|| {
        let s = UdpSocket::bind(SocketAddr::new(localhost, 0)).ok()?;
        s.set_read_timeout(Some(Duration::from_millis(200))).ok()?;
        let mut buf = [0u8; 4];
        Some(s.recv_from(&mut buf).err()?.kind() == ErrorKind::WouldBlock)
    })();
    check(b"a read timeout ends the wait with WouldBlock", timeout == Some(true));

    let found = lookup_host("localhost", 7).map(|mut a| a.any(|s| s.ip().is_loopback() && s.port() == 7));
    check(b"lookup_host(localhost) gives a loopback address", found == Ok(true));
    let numeric = lookup_host("127.0.0.1", 9).map(|mut a| a.next());
    check(b"lookup_host of a numeric address", numeric == Ok(Some(SocketAddr::new(localhost, 9))));
    check(b"lookup_host of an unknown name fails", lookup_host("no-such-host.invalid", 1).is_err());

    // A port nobody listens on: bind one, close it, connect to it.
    let refused = (|| {
        let at = TcpListener::bind(SocketAddr::new(localhost, 0)).ok()?.local_addr().ok()?;
        Some(TcpStream::connect(at).err()?.kind() == ErrorKind::ConnectionRefused)
    })();
    check(b"a refused connection is ConnectionRefused", refused == Some(true));

    let mut name = [0u8; 256];
    check(b"hostname", os2::net::hostname(&mut name).is_ok_and(|n| !n.is_empty()));

    // SAFETY: one thread.
    let failed = unsafe { FAILED };
    let _ = os2::file::write_stdout(if failed == 0 { b"rust_we_socket: all passed\r\n" } else { b"rust_we_socket: failures\r\n" });
    failed
}
