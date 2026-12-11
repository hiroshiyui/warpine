// SPDX-License-Identifier: GPL-3.0-or-later
//! Raw OS/2 API bindings for Warpine guest programs, 32-bit (LX) and
//! 64-bit (WE).
//!
//! [`api`] is generated from the C SDK's `os2.h` (`cargo run --bin gen_api
//! -- gen-rust-sys`, ADR-0015 addendum 2026-12-11): every call, type,
//! structure and constant it declares, the structures' layouts asserted
//! against C's for both widths. Its items are re-exported here.
//!
//! Calling conventions, as the headers give them: every call is cdecl for
//! a 32-bit program and System V for a WE one. VIO, KBD and MOU are Pascal
//! calls: their imports (`_os2p_<Name>`) are declared with the arguments
//! reversed (stdcall pushing them so they land as Pascal's order does),
//! and `<Name>` takes them in the documented order, as `os2/sub.h` does.
//!
//! The sockets of WE programs (TCPIP64) are declared by hand below: the
//! C SDK's socket headers are not part of `os2.h`.

#![no_std]

pub mod api;
pub use api::*;

// ── TCPIP64 — WE programs' sockets (ADR-0181 and its addendum) ───────────────
//
// Warpine's own module for 64-bit programs: the POSIX / RFC 3493 interface,
// imported as `tcpip64_<name>` (`targets/os2api.def`). The records are
// LP64's, laid out as the C SDK's headers compile under `__x86_64__`;
// addresses in TCP/IP 4.0's BSD 4.3 layout (a 16-bit family), `AF_INET6`
// 24. A call fails with -1 (`gai` calls with an `EAI_*` code), and
// `tcpip64_sock_errno` gives the error as `errno.h` numbers it.

/// `socklen_t`.
#[cfg(target_arch = "x86_64")]
#[allow(non_camel_case_types)]
pub type socklen_t = u32;

/// `AF_INET`.
pub const AF_INET: i32 = 2;
/// `AF_INET6`, BSD's value (ADR-0181).
pub const AF_INET6: i32 = 24;
/// `SOCK_STREAM`.
pub const SOCK_STREAM: i32 = 1;
/// `SOCK_DGRAM`.
pub const SOCK_DGRAM: i32 = 2;
/// `SOL_SOCKET`.
pub const SOL_SOCKET: i32 = 0xffff;
/// `SO_REUSEADDR`.
pub const SO_REUSEADDR: i32 = 0x0004;
/// `SO_SNDTIMEO`.
pub const SO_SNDTIMEO: i32 = 0x1005;
/// `SO_RCVTIMEO`.
pub const SO_RCVTIMEO: i32 = 0x1006;
/// `IPPROTO_TCP`.
pub const IPPROTO_TCP: i32 = 6;
/// `TCP_NODELAY`.
pub const TCP_NODELAY: i32 = 0x0001;
/// `AI_PASSIVE` (BSD's value).
pub const AI_PASSIVE: i32 = 0x1;
/// `AI_NUMERICHOST` (BSD's value).
pub const AI_NUMERICHOST: i32 = 0x4;
/// `POLLIN`.
pub const POLLIN: i16 = 0x1;
/// `POLLOUT`.
pub const POLLOUT: i16 = 0x4;

/// `struct sockaddr_in`: a 16-bit family, the port and address in network
/// order.
#[cfg(target_arch = "x86_64")]
#[allow(non_camel_case_types)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct sockaddr_in {
    pub sin_family: u16,
    pub sin_port: u16,
    pub sin_addr: u32,
    pub sin_zero: [u8; 8],
}

/// `struct sockaddr_in6` (RFC 3493 §3.3), with a 16-bit family.
#[cfg(target_arch = "x86_64")]
#[allow(non_camel_case_types)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct sockaddr_in6 {
    pub sin6_family: u16,
    pub sin6_port: u16,
    pub sin6_flowinfo: u32,
    pub sin6_addr: [u8; 16],
    pub sin6_scope_id: u32,
}

/// `struct addrinfo` (RFC 3493 §6.1), 8-byte pointers.
#[cfg(target_arch = "x86_64")]
#[allow(non_camel_case_types)]
#[repr(C)]
pub struct addrinfo {
    pub ai_flags: i32,
    pub ai_family: i32,
    pub ai_socktype: i32,
    pub ai_protocol: i32,
    pub ai_addrlen: socklen_t,
    pub ai_canonname: *mut u8,
    pub ai_addr: *mut u8,
    pub ai_next: *mut addrinfo,
}

/// `struct pollfd`.
#[cfg(target_arch = "x86_64")]
#[allow(non_camel_case_types)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct pollfd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

/// `struct timeval`: two 64-bit values in LP64.
#[cfg(target_arch = "x86_64")]
#[allow(non_camel_case_types)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct timeval {
    pub tv_sec: i64,
    pub tv_usec: i64,
}

#[cfg(target_arch = "x86_64")]
unsafe extern "C" {
    pub fn tcpip64_socket(domain: i32, kind: i32, protocol: i32) -> i32;
    pub fn tcpip64_bind(s: i32, addr: *const u8, len: socklen_t) -> i32;
    pub fn tcpip64_connect(s: i32, addr: *const u8, len: socklen_t) -> i32;
    pub fn tcpip64_listen(s: i32, backlog: i32) -> i32;
    pub fn tcpip64_accept(s: i32, addr: *mut u8, len: *mut socklen_t) -> i32;
    pub fn tcpip64_send(s: i32, buf: *const u8, len: usize, flags: i32) -> isize;
    pub fn tcpip64_recv(s: i32, buf: *mut u8, len: usize, flags: i32) -> isize;
    pub fn tcpip64_sendto(s: i32, buf: *const u8, len: usize, flags: i32, to: *const u8, tolen: socklen_t) -> isize;
    pub fn tcpip64_recvfrom(s: i32, buf: *mut u8, len: usize, flags: i32, from: *mut u8, fromlen: *mut socklen_t) -> isize;
    pub fn tcpip64_shutdown(s: i32, how: i32) -> i32;
    pub fn tcpip64_close(s: i32) -> i32;
    pub fn tcpip64_getsockname(s: i32, addr: *mut u8, len: *mut socklen_t) -> i32;
    pub fn tcpip64_getpeername(s: i32, addr: *mut u8, len: *mut socklen_t) -> i32;
    pub fn tcpip64_getsockopt(s: i32, level: i32, name: i32, val: *mut u8, len: *mut socklen_t) -> i32;
    pub fn tcpip64_setsockopt(s: i32, level: i32, name: i32, val: *const u8, len: socklen_t) -> i32;
    pub fn tcpip64_poll(fds: *mut pollfd, nfds: u32, timeout: i32) -> i32;
    pub fn tcpip64_getaddrinfo(node: *const u8, service: *const u8, hints: *const addrinfo, res: *mut *mut addrinfo) -> i32;
    pub fn tcpip64_freeaddrinfo(ai: *mut addrinfo);
    pub fn tcpip64_gethostname(name: *mut u8, len: usize) -> i32;
    pub fn tcpip64_sock_errno() -> i32;
}
