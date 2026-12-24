// SPDX-License-Identifier: GPL-3.0-or-later

//! Input methods (ADR-0215): Warpine's own, so that text input does not
//! depend on the host.
//!
//! - [`proto`]: the messages between the desktop, the service and an
//!   engine, strictly decoded;
//! - [`rules`]: the service's rules, without processes or sockets;
//! - [`service`]: the service's process, `warpine --input-service`, which
//!   holds the state of what is being typed and trusts no engine;
//! - [`launcher`]: `warpine --input-launcher`, which starts the service and
//!   the engine and starts them again when they end, and nothing else;
//! - [`choice`]: which engines the user chose, in which order;
//! - [`client`]: the desktop's side;
//! - [`engine`]: what an engine is, and how one is started;
//! - [`learned`]: where an engine's package keeps what it learned;
//! - [`try_engine`]: `warpine --try-engine`, an engine tried from a script.
//!
//! An engine is an OS/2-style program of its own. It reads its requests on
//! handle 0 and writes its answers on handle 1.

pub mod proto;
pub mod rules;
pub mod service;
pub mod launcher;
pub mod engine;
pub mod choice;
pub mod client;
pub mod learned;
pub mod try_engine;
#[cfg(test)]
mod sdk_tests;

use crate::desktop::transport::Conn;

/// The connection this process was given as its standard input.
pub(crate) fn stdin_link() -> std::io::Result<Conn> {
    use std::os::fd::AsFd;
    use std::os::unix::fs::FileTypeExt;
    let file = std::fs::File::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    if !file.metadata()?.file_type().is_socket() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "standard input is not a socket"));
    }
    Ok(Conn::from_fd(file.into()))
}
