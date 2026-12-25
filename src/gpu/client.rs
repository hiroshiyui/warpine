// SPDX-License-Identifier: GPL-3.0-or-later

//! A program's side of the link to the session's graphics process
//! (ADR-0217), which the first to need it starts.

use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::proto::{self, Answer, Handle, Hello, BUFFER_COLUMNS, BUFFER_ROWS, MAX_BATCH};
use crate::desktop::address::Address;
use crate::desktop::pixmap::SharedPixmap;
use crate::desktop::transport::{join_running, Conn};
use crate::loader::mutex_ext::MutexExt;

/// The process's address, kept in the session's services directory.
pub const ADDRESS: Address = Address { file: "gpu.address", prefix: "warpine-gpu-" };
/// The lock held while it is started, and while it ends.
pub const LOCK_NAME: &str = "gpu.lock";
/// How long a new process may take to listen, and to say hello.
const START_TIMEOUT: Duration = Duration::from_secs(10);
const START_POLL: Duration = Duration::from_millis(10);

/// The link to the graphics process. Its calls run one after the other,
/// whichever thread makes them.
pub struct GpuLink {
    /// Its first handle: a smaller one is of a process that is gone.
    pub first: Handle,
    inner: Mutex<Inner>,
}

struct Inner {
    conn: Conn,
    buffer: SharedPixmap,
    /// The calls that wait for one with an answer.
    batch: Vec<u8>,
    lost: bool,
    /// Past every handle the process gave out.
    next: Handle,
}

/// The variable naming a package's descriptor for asking its anchor for
/// links ([`serve_links`]): `<fd>:<the anchor's pid>`, as the bus link's.
pub const ASK_FD_ENV: &str = "WARPINE_GPU_FD";

/// The link to the graphics process of services directory `dir`, started
/// if none runs; its handles begin at `first`.
pub fn open(dir: &Path, first: Handle) -> std::io::Result<GpuLink> { greeted(|| connect(dir), first) }

/// A link over what `connect` gives, tried again while a process that was
/// killed still takes connections.
fn greeted(connect: impl Fn() -> std::io::Result<Conn>, first: Handle) -> std::io::Result<GpuLink> {
    join_running(connect, |conn| hello(conn, first)).unwrap_or_else(|| Err(std::io::Error::other("it could not be started")))
}

/// A connection to the graphics process of `dir`, started if none listens.
fn connect(dir: &Path) -> std::io::Result<Conn> {
    let running = || Conn::connect_abstract(&ADDRESS.read(dir)?);
    if let Ok(conn) = running() { return Ok(conn); }
    let _lock = crate::bus::client::BusLock::take_named(dir, LOCK_NAME)?;
    // Another's, meanwhile.
    if let Ok(conn) = running() { return Ok(conn); }
    let address = ADDRESS.new_one()?;
    ADDRESS.write(dir, &address)?;
    start(dir, &address)?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match running() {
            Err(_) if Instant::now() < deadline => std::thread::sleep(START_POLL),
            done => return done,
        }
    }
}

/// Give a package's process links to the graphics process of `dir` as it
/// asks for them, until it ends: its anchor's thread. Confined, it reaches
/// neither the process nor what starts one (ADR-0217); each packet it
/// sends asks for one connection.
pub fn serve_links(asks: &Conn, dir: &Path) {
    while let Ok(Some(_)) = asks.recv() {
        let sent = match connect(dir) {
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
    greeted(|| {
        asks.send(&[1], None)?;
        let conn = asks.recv()?.and_then(|(_, fd)| fd).ok_or_else(|| std::io::Error::other("the package's anchor has none"))?;
        Ok(Conn::from_fd(conn))
    }, first)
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
    conn.set_recv_timeout(None)?;
    Ok(GpuLink { first, inner: Mutex::new(Inner { conn, buffer, batch: Vec::new(), lost: false, next: first }) })
}

/// Start `warpine --gpu-server <dir> <address>`, reaped by a thread of this process.
fn start(dir: &Path, address: &str) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg(super::SERVER_SWITCH).arg(dir).arg(address).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
    crate::settings::pass_to_child(&mut cmd);
    crate::settings::start::without_run_only(&mut cmd);
    // No layer the host adds to every Vulkan program (an overlay, a
    // recorder) runs in it.
    cmd.env("VK_LOADER_LAYERS_DISABLE", "~all~");
    let mut child = cmd.spawn()?;
    std::thread::Builder::new().name("gpu-reaper".into()).spawn(move || { let _ = child.wait(); })?;
    Ok(())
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
        inner.add(ordinal, arguments);
        inner.run()
    }

    /// Have call `ordinal` run before the next one that has an answer.
    pub fn queue(&self, ordinal: u32, arguments: &[u8]) {
        let mut inner = self.inner.lock_or_recover();
        inner.add(ordinal, arguments);
        if inner.batch.len() >= FULL_BATCH { inner.run(); }
    }

    /// Where the handles of the next process begin.
    pub fn next(&self) -> Handle { self.inner.lock_or_recover().next }

    pub fn lost(&self) -> bool { self.inner.lock_or_recover().lost }
}

impl Inner {
    fn add(&mut self, ordinal: u32, arguments: &[u8]) {
        // With one that does not fit, those that wait go first.
        if self.batch.len() + arguments.len() + 8 > MAX_BATCH { self.run(); }
        if !self.lost { proto::add(&mut self.batch, ordinal, arguments); }
    }

    fn run(&mut self) -> Option<(Answer, Option<OwnedFd>)> {
        let batch = std::mem::take(&mut self.batch);
        if !self.lost && let Some(answer) = self.exchange(&batch) {
            self.next = self.next.max(answer.0.next);
            return Some(answer);
        }
        self.lost = true;
        self.conn.shutdown();
        None
    }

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
