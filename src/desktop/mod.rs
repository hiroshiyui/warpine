// SPDX-License-Identifier: GPL-3.0-or-later

//! One desktop per session (ADR-0052): the desktop server process and the
//! link every Warpine process of the session keeps to it.
//!
//! - [`pixmap`]: frame pictures in sealed memfds, shared with the server;
//! - [`proto`]: the messages, strictly decoded;
//! - [`transport`]: the `SOCK_SEQPACKET` socket in the session directory;
//! - [`model`]: the server's stacking, activation and input routing;
//! - [`clipboard`]: the session's clipboard, its rules (ADR-0249);
//! - [`client`]: a Warpine process's connection (start the server if
//!   needed, handshake, reader thread);
//! - [`shutdown`]: the server ending on SIGTERM / SIGINT / SIGHUP;
//! - [`state`]: what a server leaves for the next one if it dies (ADR-0224);
//! - the server itself (SDL window, compositing) is `gui::desktop_server`.

pub mod address;
pub mod pixmap;
pub mod proto;
pub mod transport;
pub mod model;
pub mod calls;
pub mod clipboard;
pub mod services;
pub mod client;
pub mod shutdown;
pub mod state;
