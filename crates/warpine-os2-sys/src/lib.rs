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
//! The headers outside `os2.h` are modules of their own, generated the
//! same way: [`sockets`] (TCP/IP 4.0's calls and layouts for 32-bit
//! programs, TCPIP64's for WE ones, ADR-0181), [`rexx`] and [`som`].

#![no_std]

pub mod api;
pub use api::*;

// The headers outside `os2.h` (round eight T3), each a module of its own
// over `api`'s types.
/// REXX's API (`rexxsaa.h`).
pub mod rexx;
/// TCP/IP's sockets (`types.h`, `sys/socket.h`, `netinet/in.h`, `netdb.h`
/// …, with `poll.h` and `unistd.h`): TCP/IP 4.0's calls and layouts for
/// 32-bit programs, TCPIP64's for WE ones.
pub mod sockets;
/// SOM's kernel (`som.h`, `somapi.h`, `somcdev.h`).
pub mod som;

