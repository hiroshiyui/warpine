// SPDX-License-Identifier: GPL-3.0-or-later

//! The session's graphics process (ADR-0217): `warpine --gpu-server
//! <services dir> <address>`, started by the first program that makes a Vulkan
//! instance and ending [`IDLE_GRACE`] after the last one left.
//!
//! A thread for each client reads its batches, copies them out of the
//! buffer they share and runs them on the host's driver
//! ([`super::vulkan`]), so one client's calls run in order and another's do
//! not wait for them. A client is not trusted: what is no message, or names
//! no object of its own, ends its link, and what it made goes with it.

use std::os::fd::AsFd;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::client::{ADDRESS, LOCK_NAME};
use super::proto::{self, Answer, Hello, BUFFER_COLUMNS, BUFFER_ROWS, MAX_BATCH};
use super::vulkan::Client;
use crate::desktop::pixmap::SharedPixmap;
use crate::desktop::transport::{own_uid, Conn, Listener};

/// How long the process waits after its last client before it ends.
pub const IDLE_GRACE: Duration = Duration::from_secs(10);
/// The most clients at once.
pub const MAX_CLIENTS: usize = 256;
/// How long a client may take to say hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// The pause after a failed accept.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// Counts one client for as long as it lives.
struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::AcqRel); }
}

/// Serve the session until it is idle; the process's exit code.
pub fn run(dir: &Path, address: &str) -> i32 {
    let listener = match Listener::bind_abstract(address) {
        Ok(l) => Arc::new(l),
        Err(e) => {
            log::warn!("[gpu] cannot listen: {e}");
            return 1;
        }
    };
    let clients = Arc::new(AtomicUsize::new(0));
    // Clients that ever came: a client that came and went is no idle time.
    let came = Arc::new(AtomicUsize::new(0));
    let accepting = (listener.clone(), clients.clone(), came.clone());
    if std::thread::Builder::new().name("gpu-accept".into()).spawn(move || accept(&accepting.0, &accepting.1, &accepting.2)).is_err() { return 1; }
    let state = || (clients.load(Ordering::Acquire), came.load(Ordering::Acquire));
    let mut before = state();
    loop {
        std::thread::sleep(IDLE_GRACE);
        let now = state();
        if now.0 == 0 && now == before && end(dir, || state() == now) { break; }
        before = now;
    }
    listener.shutdown();
    0
}

/// End, if still idle: under the lock a program holds while it starts this
/// process, so that the next one starts another. One connecting without it
/// meanwhile is not answered, and takes the lock then.
fn end(dir: &Path, idle: impl Fn() -> bool) -> bool {
    // A session directory that is gone brings no program again.
    if !dir.is_dir() { return true; }
    let Ok(_lock) = crate::bus::client::BusLock::take_named(dir, LOCK_NAME) else { return true };
    if !idle() { return false; }
    let _ = std::fs::remove_file(dir.join(ADDRESS.file));
    let _ = std::fs::remove_file(dir.join(LOCK_NAME));
    true
}

fn accept(listener: &Listener, clients: &Arc<AtomicUsize>, came: &AtomicUsize) {
    let uid = own_uid();
    loop {
        let conn = match listener.accept() {
            Ok(c) => c,
            Err(e) if [libc::EMFILE, libc::ENFILE, libc::ENOBUFS, libc::ENOMEM, libc::ECONNABORTED].contains(&e.raw_os_error().unwrap_or(0)) => {
                std::thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
            Err(_) => return,
        };
        if conn.peer_uid().ok() != Some(uid) || clients.load(Ordering::Acquire) >= MAX_CLIENTS { continue; }
        came.fetch_add(1, Ordering::AcqRel);
        clients.fetch_add(1, Ordering::AcqRel);
        let counted = Counted(clients.clone());
        let _ = std::thread::Builder::new().name("gpu-client".into()).spawn(move || {
            let _counted = counted;
            serve(&conn);
            conn.shutdown();
        });
    }
}

/// One client, from its hello to its end.
fn serve(conn: &Conn) -> Option<()> {
    conn.set_recv_timeout(Some(HELLO_TIMEOUT)).ok()?;
    let (packet, fd) = conn.recv().ok()??;
    // Its version is told to one of another, which goes then.
    let hello = Hello::decode(&packet)?;
    conn.send(&Hello { version: proto::VERSION, ..hello }.encode(), None).ok()?;
    if hello.version != proto::VERSION { return None; }
    let buffer = SharedPixmap::open(fd?, BUFFER_COLUMNS, BUFFER_ROWS).ok()?;
    conn.set_recv_timeout(None).ok()?;
    let mut client = Client::new(hello.first);
    loop {
        let (packet, _) = conn.recv().ok()??;
        let batch = copy_out(&buffer, proto::run_length(&packet)?)?;
        let mut answer = Answer::default();
        for (ordinal, arguments) in proto::calls(&batch)? { answer = client.run(ordinal, arguments)?; }
        let memory = client.passing.take();
        conn.send(&answer.encode(), memory.as_ref().map(|m| m.as_fd())).ok()?;
    }
}

/// The first `n` bytes of the buffer, whose other side may write in it
/// meanwhile: only the copy is read.
fn copy_out(buffer: &SharedPixmap, n: usize) -> Option<Vec<u8>> {
    if n > MAX_BATCH { return None; }
    let mut words = vec![0u32; n.div_ceil(4)];
    for (row, part) in words.chunks_mut(BUFFER_COLUMNS as usize).enumerate() {
        if !buffer.read_row(0, row as i64, part) { return None; }
    }
    let mut bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    bytes.truncate(n);
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> (Conn, SharedPixmap, std::thread::JoinHandle<()>) {
        let (ours, theirs) = Conn::pair().unwrap();
        let served = std::thread::spawn(move || { let _ = serve(&theirs); });
        (ours, SharedPixmap::create(BUFFER_COLUMNS, BUFFER_ROWS).unwrap(), served)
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
        let words = |b: &[u8]| b.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<u32>>();
        let (conn, _, served) = client();
        conn.send(&hello, None).unwrap();
        assert_eq!(conn.recv().unwrap().map(|p| p.0), Some(hello.clone()));
        served.join().unwrap();
        for (bytes, batch) in [(MAX_BATCH + 1, vec![]), (4, vec![1u32]), (8, vec![u32::MAX, 0]), (stranger.len(), words(&stranger))] {
            let (conn, buffer, served) = client();
            conn.send(&hello, buffer.fd()).unwrap();
            conn.recv().unwrap();
            assert!(buffer.write_row(0, 0, &batch));
            conn.send(&proto::run(bytes), None).unwrap();
            served.join().unwrap();
            assert!(!matches!(conn.recv(), Ok(Some(_))), "{bytes} bytes were answered");
        }
    }

    #[test]
    fn a_batch_is_copied_across_rows() {
        let b = SharedPixmap::create(BUFFER_COLUMNS, BUFFER_ROWS).unwrap();
        assert!(b.write_row(i64::from(BUFFER_COLUMNS) - 1, 0, &[0x0403_0201]) && b.write_row(0, 1, &[0x0807_0605]));
        let row = BUFFER_COLUMNS as usize * 4;
        assert_eq!(copy_out(&b, row + 3).unwrap()[row - 4..], [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(copy_out(&b, MAX_BATCH).map(|v| v.len()), Some(MAX_BATCH));
    }
}
