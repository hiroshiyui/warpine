// SPDX-License-Identifier: GPL-3.0-or-later

//! A program's graphics process (ADR-0217): `warpine --gpu-server`, started
//! when the program makes a Vulkan instance, its standard input the link
//! to it.
//!
//! It is that program's alone. A driver is no judge of what it is asked: a
//! call that breaks Vulkan's rules may end this process, corrupt its memory
//! or never return, and then does so to nobody else. When the program is
//! gone so is this process, whatever its driver is doing; the kernel takes
//! back what it held.
//!
//! It reads the program's batches, copies them out of the buffer they share
//! and runs them on the host's driver ([`super::vulkan`],
//! [`super::gl::server`]). The program is
//! not trusted: what is no message, or names no object of its own, ends
//! the link.

use std::os::fd::{AsFd, AsRawFd};
use std::time::Duration;

use super::proto::{self, Answer, Hello};
use super::shared::Shared;
use super::vulkan::{Client, Done};
use crate::desktop::transport::Conn;

/// How long a program may take to say hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Wait without end, for `poll`.
const FOR_EVER: i32 = -1;

/// Serve the program at the other end of standard input until it is gone.
pub fn run() -> ! {
    if let Ok(fd) = std::io::stdin().as_fd().try_clone_to_owned() {
        let conn = Conn::from_fd(fd);
        std::thread::scope(|s| {
            // A call may be under way when the program goes.
            let watched = std::thread::Builder::new().name("gpu-watch".into()).spawn_scoped(s, || {
                while crate::loader::npipe::poll_revents(conn.as_fd().as_raw_fd(), libc::POLLRDHUP, FOR_EVER) == 0 {}
                end()
            });
            if watched.is_ok() { serve(&conn); }
            end()
        })
    }
    end()
}

/// End at once: no driver's clean-up runs, which could wait for the GPU or
/// meet a call under way.
fn end() -> ! {
    // SAFETY: _exit has no preconditions.
    unsafe { libc::_exit(0) }
}

/// The program, from its hello to its end.
fn serve(conn: &Conn) -> Option<()> {
    conn.set_recv_timeout(Some(HELLO_TIMEOUT)).ok()?;
    let (packet, fd) = conn.recv().ok()??;
    // Its version is told to one of another, which goes then.
    let hello = Hello::decode(&packet)?;
    conn.send(&Hello { version: proto::VERSION, ..hello }.encode(), None).ok()?;
    if hello.version != proto::VERSION { return None; }
    let buffer = Shared::open(fd?).ok()?;
    conn.set_recv_timeout(None).ok()?;
    let mut client = Client::new(hello.first);
    let mut opengl = super::gl::server::Server::default();
    loop {
        let (packet, _) = conn.recv().ok()??;
        let batch = buffer.take(proto::run_length(&packet)?)?;
        let mut done = Done::default();
        for (ordinal, arguments) in proto::calls(&batch)? {
            done = match ordinal.checked_sub(super::gl::BASE) {
                Some(ordinal) => opengl.run(ordinal, arguments)?,
                None => client.run(ordinal, arguments)?,
            };
        }
        if !buffer.put(&done.outputs) { return None; }
        let answer = Answer { value: done.value, next: client.next(), outputs: done.outputs.len() };
        let memory = client.passing.take().or_else(|| opengl.passing.take());
        conn.send(&answer.encode(), memory.as_ref().map(|m| m.as_fd())).ok()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::proto::MAX_BATCH;

    fn client() -> (Conn, Shared, std::thread::JoinHandle<()>) {
        let (ours, theirs) = Conn::pair().unwrap();
        let served = std::thread::spawn(move || { let _ = serve(&theirs); });
        (ours, Shared::create().unwrap(), served)
    }

    /// A client whose hello has no buffer, whose batch is longer than the
    /// buffer or is no message, or who names a handle it was not given, is
    /// let go; none of it needs a driver.
    #[test]
    fn a_client_that_breaks_the_rules_goes() {
        let hello = Hello { version: proto::VERSION, first: 1 }.encode();
        // vkDestroyInstance(1), which this client never made.
        let mut stranger = Vec::new();
        proto::add(&mut stranger, 2, &1u64.to_le_bytes());
        let (conn, _, served) = client();
        conn.send(&hello, None).unwrap();
        assert_eq!(conn.recv().unwrap().map(|p| p.0), Some(hello.clone()));
        served.join().unwrap();
        for (bytes, batch) in [(MAX_BATCH + 1, vec![]), (4, vec![1, 0, 0, 0]), (8, [&[0xFF; 4][..], &[0; 4]].concat()), (stranger.len(), stranger)] {
            let (conn, buffer, served) = client();
            conn.send(&hello, buffer.fd()).unwrap();
            conn.recv().unwrap();
            assert!(buffer.put(&batch));
            conn.send(&proto::run(bytes), None).unwrap();
            served.join().unwrap();
            assert!(!matches!(conn.recv(), Ok(Some(_))), "{bytes} bytes were answered");
        }
    }
}
