// SPDX-License-Identifier: GPL-3.0-or-later

//! The system message bus (ADR-0166): one broker per session, its
//! protocol, and the link each Warpine process keeps to it.
//!
//! - [`types`]: the IDL types that travel and their CDR encoding, checked;
//! - [`proto`]: the messages between a client and the broker, strictly
//!   decoded, and the rules for names and paths;
//! - [`broker`]: the broker's rules, without sockets (names, calls,
//!   signals, a package's policy);
//! - [`server`]: the broker's process, `warpine --bus-server`;
//! - [`launcher`]: the session's launcher, `warpine --bus-launcher`, which
//!   starts the providers the broker asks for (ADR-0167 step 2);
//! - [`client`]: a process's link (start the broker if needed, handshake,
//!   requests, calls, the inbox).
//!
//! The guest's calls (`WrpBus*`) are `loader::bus_api`.

pub mod types;
pub mod proto;
pub mod broker;
pub mod server;
pub mod client;
pub mod launcher;
