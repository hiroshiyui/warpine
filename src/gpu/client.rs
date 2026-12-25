// SPDX-License-Identifier: GPL-3.0-or-later

//! A program's side of the link to the session's graphics process
//! (ADR-0217), which the first to need it starts.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::proto::{self, Call, Hello, Reply, Run, BUFFER_COLUMNS, BUFFER_ROWS, MAX_BATCH};
use crate::desktop::address::Address;
use crate::desktop::pixmap::SharedPixmap;
use crate::desktop::transport::{join_running, Conn};
use crate::loader::mutex_ext::MutexExt;

/// The process's address, kept in the session's services directory.
pub const ADDRESS: Address = Address { file: "gpu.address", prefix: "warpine-gpu-" };
/// The lock held while it is started, and while it ends.
pub const LOCK_NAME: &str = "gpu.lock";
/// `VK_ERROR_DEVICE_LOST`: what every call answers once the link is gone.
pub const DEVICE_LOST: i32 = -4;
/// How long a new process may take to listen, and to say hello.
const START_TIMEOUT: Duration = Duration::from_secs(10);
const START_POLL: Duration = Duration::from_millis(10);

/// The link to the graphics process. Its calls run one after the other,
/// whichever thread makes them.
pub struct GpuLink {
    inner: Mutex<Inner>,
}

struct Inner {
    conn: Conn,
    buffer: SharedPixmap,
    /// The calls that wait for one with an answer.
    batch: Vec<u8>,
    lost: bool,
}

/// The link to the graphics process of services directory `dir`, started
/// if none runs.
pub fn open(dir: &Path) -> std::io::Result<GpuLink> {
    let connect = || Conn::connect_abstract(&ADDRESS.read(dir)?);
    if let Ok(link) = connect().and_then(hello) { return Ok(link); }
    let _lock = crate::bus::client::BusLock::take_named(dir, LOCK_NAME)?;
    if let Some(joined) = join_running(connect, hello) { return joined; }
    let address = ADDRESS.new_one()?;
    ADDRESS.write(dir, &address)?;
    start(dir, &address)?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match connect() {
            Ok(conn) => return hello(conn),
            Err(e) if Instant::now() >= deadline => return Err(e),
            Err(_) => std::thread::sleep(START_POLL),
        }
    }
}

fn hello(conn: Conn) -> std::io::Result<GpuLink> {
    use std::io::{Error, ErrorKind};
    let buffer = SharedPixmap::create(BUFFER_COLUMNS, BUFFER_ROWS)?;
    conn.send(&proto::encode(&Hello { version: proto::VERSION }), buffer.fd())?;
    conn.set_recv_timeout(Some(START_TIMEOUT))?;
    let (packet, _) = conn.recv()?.ok_or_else(|| Error::new(ErrorKind::ConnectionReset, "the graphics process closed the link"))?;
    if proto::decode::<Hello>(&packet).ok() != Some(Hello { version: proto::VERSION }) {
        return Err(Error::new(ErrorKind::InvalidData, "the graphics process is of another version"));
    }
    conn.set_recv_timeout(None)?;
    Ok(GpuLink { inner: Mutex::new(Inner { conn, buffer, batch: Vec::new(), lost: false }) })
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

impl GpuLink {
    /// Run `call`, after those that wait, and hear what it came to.
    pub fn call(&self, call: Call) -> Reply {
        let mut inner = self.inner.lock_or_recover();
        call.add_to(&mut inner.batch);
        inner.run()
    }

    /// Whether the process is gone, and its driver with it.
    pub fn lost(&self) -> bool { self.inner.lock_or_recover().lost }
}

impl Inner {
    fn run(&mut self) -> Reply {
        let batch = std::mem::take(&mut self.batch);
        if !self.lost && batch.len() <= MAX_BATCH && let Some(reply) = self.exchange(&batch) { return reply; }
        // One too long for the buffer has lost calls: the link is no use.
        self.lost = true;
        self.conn.shutdown();
        Reply::Result(DEVICE_LOST)
    }

    fn exchange(&self, batch: &[u8]) -> Option<Reply> {
        for (row, bytes) in batch.chunks(BUFFER_COLUMNS as usize * 4).enumerate() {
            let words: Vec<u32> = bytes.chunks(4).map(|c| {
                let mut word = [0; 4];
                word[..c.len()].copy_from_slice(c);
                u32::from_le_bytes(word)
            }).collect();
            if !self.buffer.write_row(0, row as i64, &words) { return None; }
        }
        self.conn.send(&proto::encode(&Run { bytes: u32::try_from(batch.len()).ok()? }), None).ok()?;
        let (packet, _) = self.conn.recv().ok()??;
        proto::decode(&packet).ok()
    }
}
