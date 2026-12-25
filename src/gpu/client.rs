// SPDX-License-Identifier: GPL-3.0-or-later

//! A program's side of the link to its graphics process (ADR-0217), which
//! it starts when it first needs one.

use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use super::proto::{self, Answer, Handle, Hello, BUFFER_COLUMNS, BUFFER_ROWS, MAX_BATCH, MAX_CALL};
use crate::desktop::pixmap::SharedPixmap;
use crate::desktop::transport::Conn;
use crate::loader::mutex_ext::MutexExt;

/// How long a new process may take to say hello.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a call may take: longer, and the driver is taken for hung. What
/// a program may wait for longer is asked in parts (`loader/vulkan.rs`).
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
/// The most graphics processes this process has at a time: one, and those
/// that are ending. For a package's anchor, what the package can make it start.
const MAX_PROCESSES: usize = 4;
static PROCESSES: AtomicUsize = AtomicUsize::new(0);

/// The link to the graphics process. Its calls run one after the other,
/// whichever thread makes them.
pub struct GpuLink {
    /// Its first handle: a smaller one is of a process that is gone.
    pub first: Handle,
    /// Past every handle the process gave out.
    next: AtomicU64,
    lost: AtomicBool,
    inner: Mutex<Inner>,
}

struct Inner {
    conn: Conn,
    buffer: SharedPixmap,
    /// The calls that wait for one with an answer.
    batch: Vec<u8>,
}

/// The variable naming a package's descriptor for asking its anchor for
/// links ([`serve_links`]): `<fd>:<the anchor's pid>`, as the bus link's.
pub const ASK_FD_ENV: &str = "WARPINE_GPU_FD";

/// A link to a graphics process of its own, whose handles begin at `first`.
pub fn open(first: Handle) -> std::io::Result<GpuLink> { hello(start()?, first) }

/// Start graphics processes for a package's process as it asks for them,
/// until it ends: its anchor's thread. One started inside its sandbox would
/// reach no GPU (ADR-0217); each packet it sends asks for one.
pub fn serve_links(asks: &Conn) {
    while let Ok(Some(_)) = asks.recv() {
        let sent = match start() {
            Ok(conn) => asks.send(&[1], Some(conn.as_fd())),
            Err(e) => {
                log::warn!("[gpu] no graphics process for the package: {e}");
                asks.send(&[0], None)
            }
        };
        if sent.is_err() { break; }
    }
}

/// [`open`] through the anchor at the other end of `asks`.
pub fn open_by_anchor(asks: &Conn, first: Handle) -> std::io::Result<GpuLink> {
    asks.set_recv_timeout(Some(START_TIMEOUT))?;
    asks.send(&[1], None)?;
    let conn = asks.recv()?.and_then(|(_, fd)| fd).ok_or_else(|| std::io::Error::other("the package's anchor has none"))?;
    hello(Conn::from_fd(conn), first)
}

fn hello(conn: Conn, first: Handle) -> std::io::Result<GpuLink> {
    use std::io::{Error, ErrorKind};
    let buffer = SharedPixmap::create(BUFFER_COLUMNS, BUFFER_ROWS)?;
    let said = Hello { version: proto::VERSION, first };
    conn.send(&said.encode(), buffer.fd())?;
    conn.set_recv_timeout(Some(START_TIMEOUT))?;
    let (packet, _) = conn.recv()?.ok_or_else(|| Error::new(ErrorKind::ConnectionReset, "the graphics process closed the link"))?;
    if Hello::decode(&packet) != Some(said) {
        return Err(Error::new(ErrorKind::InvalidData, "the graphics process is of another version"));
    }
    conn.set_recv_timeout(Some(CALL_TIMEOUT))?;
    Ok(GpuLink { first, next: AtomicU64::new(first), lost: AtomicBool::new(false), inner: Mutex::new(Inner { conn, buffer, batch: Vec::new() }) })
}

/// Start `warpine --gpu-server`, whose standard input is its end of the
/// link, reaped by a thread of this process.
fn start() -> std::io::Result<Conn> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let room = |n: usize| (n < MAX_PROCESSES).then_some(n + 1);
    if PROCESSES.try_update(Ordering::AcqRel, Ordering::Acquire, room).is_err() { return Err(std::io::Error::other("too many graphics processes")); }
    let started = Conn::pair().and_then(|(ours, theirs)| {
        let mut cmd = Command::new(std::env::current_exe()?);
        // (A group of its own: Ctrl+C at a terminal is the program's.)
        cmd.arg(super::SERVER_SWITCH).stdin(theirs.into_fd()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
        for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
        crate::settings::pass_to_child(&mut cmd);
        crate::settings::start::without_run_only(&mut cmd);
        // No layer the host adds to every Vulkan program (an overlay, a
        // recorder) runs in it.
        cmd.env("VK_LOADER_LAYERS_DISABLE", "~all~");
        Ok((ours, cmd.spawn()?))
    });
    let (conn, mut child) = started.inspect_err(|_| { PROCESSES.fetch_sub(1, Ordering::AcqRel); })?;
    std::thread::Builder::new().name("gpu-reaper".into()).spawn(move || {
        let _ = child.wait();
        PROCESSES.fetch_sub(1, Ordering::AcqRel);
    })?;
    Ok(conn)
}

/// The most a batch holds of the calls that wait: then they are sent.
const FULL_BATCH: usize = MAX_BATCH / 4;

impl GpuLink {
    /// Run call `ordinal`, after those that wait, and hear what it came
    /// to; `None` once the process is gone, its driver with it.
    pub fn call(&self, ordinal: u32, arguments: &[u8]) -> Option<Answer> { Some(self.call_for_memory(ordinal, arguments)?.0) }

    /// [`Self::call`], with the memory that came with the answer: a
    /// swapchain's picture.
    pub fn call_for_memory(&self, ordinal: u32, arguments: &[u8]) -> Option<(Answer, Option<OwnedFd>)> {
        let mut inner = self.inner.lock_or_recover();
        self.add(&mut inner, ordinal, arguments);
        self.run(&mut inner)
    }

    /// Have call `ordinal` run before the next one that has an answer.
    pub fn queue(&self, ordinal: u32, arguments: &[u8]) {
        let mut inner = self.inner.lock_or_recover();
        self.add(&mut inner, ordinal, arguments);
        if inner.batch.len() >= FULL_BATCH { self.run(&mut inner); }
    }

    /// Where the handles of the next process begin.
    pub fn next(&self) -> Handle { self.next.load(Ordering::Acquire) }

    pub fn lost(&self) -> bool { self.lost.load(Ordering::Acquire) }

    /// `arguments`: at most [`MAX_CALL`] bytes, as `layout::gather` gives.
    fn add(&self, inner: &mut Inner, ordinal: u32, arguments: &[u8]) {
        debug_assert!(arguments.len() <= MAX_CALL);
        // With one that does not fit, those that wait go first.
        if inner.batch.len() + arguments.len() + (MAX_BATCH - MAX_CALL) > MAX_BATCH { self.run(inner); }
        if !self.lost() { proto::add(&mut inner.batch, ordinal, arguments); }
    }

    fn run(&self, inner: &mut Inner) -> Option<(Answer, Option<OwnedFd>)> {
        let batch = std::mem::take(&mut inner.batch);
        if !self.lost() && let Some(answer) = inner.exchange(&batch) {
            self.next.fetch_max(answer.0.next, Ordering::AcqRel);
            return Some(answer);
        }
        self.lost.store(true, Ordering::Release);
        inner.conn.shutdown();
        None
    }
}

impl Inner {
    fn exchange(&self, batch: &[u8]) -> Option<(Answer, Option<OwnedFd>)> {
        if batch.len() > MAX_BATCH { return None; }
        for (row, bytes) in batch.chunks(BUFFER_COLUMNS as usize * 4).enumerate() {
            let words: Vec<u32> = bytes.chunks(4).map(|c| {
                let mut word = [0; 4];
                word[..c.len()].copy_from_slice(c);
                u32::from_le_bytes(word)
            }).collect();
            if !self.buffer.write_row(0, row as i64, &words) { return None; }
        }
        self.conn.send(&proto::run(batch.len()), None).ok()?;
        let (packet, memory) = self.conn.recv().ok()??;
        Some((Answer::decode(&packet)?, memory))
    }
}
