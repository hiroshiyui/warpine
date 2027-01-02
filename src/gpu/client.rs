// SPDX-License-Identifier: GPL-3.0-or-later

//! A program's side of the link to its graphics process (ADR-0217), which
//! it starts when it first needs one.

use crate::loader::host_signal::ProcessHandle;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use super::proto::{self, Answer, Handle, Hello, MAX_BATCH, MAX_CALL};
use super::shared::Shared;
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
    /// The calls that wait for one with an answer.
    batch: Mutex<Vec<u8>>,
    /// The threads that wait for `inner`.
    waiting: AtomicUsize,
}

struct Inner {
    conn: Conn,
    buffer: Shared,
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
    let buffer = Shared::create()?;
    let said = Hello { version: proto::VERSION, first };
    conn.send(&said.encode(), buffer.fd())?;
    conn.set_recv_timeout(Some(START_TIMEOUT))?;
    let (packet, _) = conn.recv()?.ok_or_else(|| Error::new(ErrorKind::ConnectionReset, "the graphics process closed the link"))?;
    if Hello::decode(&packet) != Some(said) {
        return Err(Error::new(ErrorKind::InvalidData, "the graphics process is of another version"));
    }
    conn.set_recv_timeout(Some(CALL_TIMEOUT))?;
    Ok(GpuLink { first, next: AtomicU64::new(first), lost: AtomicBool::new(false), inner: Mutex::new(Inner { conn, buffer }), batch: Mutex::default(), waiting: AtomicUsize::new(0) })
}

/// What a graphics process is started with, whoever starts it.
pub fn prepare(cmd: &mut std::process::Command) {
    // (A group of its own: Ctrl+C at a terminal is the program's.)
    std::os::unix::process::CommandExt::process_group(cmd, 0).stderr(std::process::Stdio::null());
    // No layer the host adds to every Vulkan program (an overlay, a
    // recorder) runs in it.
    cmd.env("VK_LOADER_LAYERS_DISABLE", "~all~");
}

/// How long one wait for a graphics process's end takes; then it is waited
/// for again.
const WATCH_STEP: Duration = Duration::from_secs(60);

/// A graphics process, by who started it.
enum Started { Here(std::process::Child), ByTheStarter(u32) }

/// Start `warpine --gpu-server`, whose standard input is its end of the
/// link: by the session's starter, in no program's sandbox, or else here. A
/// thread of this process waits for its end.
fn start() -> std::io::Result<Conn> {
    use std::process::{Command, Stdio};
    let room = |n: usize| (n < MAX_PROCESSES).then_some(n + 1);
    if PROCESSES.try_update(Ordering::AcqRel, Ordering::Acquire, room).is_err() { return Err(std::io::Error::other("too many graphics processes")); }
    // Its reaper first: a process nobody waits for would keep its place.
    let (give, take) = std::sync::mpsc::channel::<Started>();
    std::thread::Builder::new().name("gpu-reaper".into()).spawn(move || {
        match take.recv() {
            Ok(Started::Here(mut child)) => { let _ = child.wait(); }
            Ok(Started::ByTheStarter(pid)) => if let Some(process) = ProcessHandle::open(pid) { while !process.wait_exit(WATCH_STEP) {} },
            Err(_) => {}
        }
        PROCESSES.fetch_sub(1, Ordering::AcqRel);
    }).inspect_err(|_| { PROCESSES.fetch_sub(1, Ordering::AcqRel); })?;
    Conn::pair().and_then(|(ours, theirs)| {
        if crate::package_starter::serves() {
            let pid = crate::package_starter::start_graphics(std::os::fd::AsFd::as_fd(&theirs.into_fd()))
                .ok_or_else(|| std::io::Error::other("the session's starter started none"))?;
            let _ = give.send(Started::ByTheStarter(pid));
            return Ok(ours);
        }
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.arg(super::SERVER_SWITCH).stdin(theirs.into_fd()).stdout(Stdio::null());
        for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
        crate::settings::pass_to_child(&mut cmd);
        crate::settings::start::without_run_only(&mut cmd);
        prepare(&mut cmd);
        let _ = give.send(Started::Here(cmd.spawn()?));
        Ok(ours)
    })
}

/// An answer, its outputs and the memory that came with it: a swapchain's
/// picture.
pub struct Reply {
    pub answer: Answer,
    pub outputs: Vec<u8>,
    pub memory: Option<OwnedFd>,
}

/// The most a batch holds of the calls that wait: then they are sent.
const FULL_BATCH: usize = MAX_BATCH / 4;
/// How long [`GpuLink::give_way`] sleeps between two looks, and in all.
const YIELD: Duration = Duration::from_micros(20);
const LONGEST_YIELD: Duration = Duration::from_millis(1);

impl GpuLink {
    /// One whose process is gone.
    #[cfg(test)]
    pub fn closed() -> GpuLink {
        let inner = Inner { conn: Conn::pair().unwrap().0, buffer: Shared::create().unwrap() };
        GpuLink { first: 1, next: AtomicU64::new(1), lost: AtomicBool::new(true), inner: Mutex::new(inner), batch: Mutex::default(), waiting: AtomicUsize::new(0) }
    }

    /// Run call `ordinal`, after those that wait, and hear what it came
    /// to; `None` once the process is gone, its driver with it.
    pub fn call(&self, ordinal: u32, arguments: &[u8]) -> Option<Answer> { Some(self.call_for_reply(ordinal, arguments)?.answer) }

    /// [`Self::call`], with what came with the answer.
    pub fn call_for_reply(&self, ordinal: u32, arguments: &[u8]) -> Option<Reply> {
        if self.is_too_long(ordinal, arguments) { return None; }
        let inner = self.take();
        loop {
            let mut batch = self.batch.lock_or_recover();
            let fits = self.add(&mut batch, ordinal, arguments);
            let calls = std::mem::take(&mut *batch);
            drop(batch);
            let reply = self.run(&inner, &calls);
            if fits { return reply; }
        }
    }

    /// Have call `ordinal` run before the next one that has an answer. It
    /// waits for no other thread's call.
    pub fn queue(&self, ordinal: u32, arguments: &[u8]) {
        if self.is_too_long(ordinal, arguments) { return; }
        loop {
            let mut batch = self.batch.lock_or_recover();
            let fits = self.add(&mut batch, ordinal, arguments);
            let is_full = batch.len() >= FULL_BATCH;
            drop(batch);
            if fits && !is_full { return; }
            let inner = self.take();
            let calls = std::mem::take(&mut *self.batch.lock_or_recover());
            if !calls.is_empty() { self.run(&inner, &calls); }
            if fits { return; }
        }
    }

    /// Let threads that wait for the link have it, if there are any: for one
    /// that asks again and again. What it waits for may be theirs to do, and
    /// a mutex goes to whoever is there first.
    pub fn give_way(&self) {
        for _ in 0..LONGEST_YIELD.as_micros() / YIELD.as_micros() {
            if self.waiting.load(Ordering::Acquire) == 0 { return; }
            std::thread::sleep(YIELD);
        }
    }

    /// Where the handles of the next process begin.
    pub fn next(&self) -> Handle { self.next.load(Ordering::Acquire) }

    pub fn lost(&self) -> bool { self.lost.load(Ordering::Acquire) }

    /// (Taken before `batch`, never after.)
    fn take(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let inner = self.inner.lock_or_recover();
        self.waiting.fetch_sub(1, Ordering::AcqRel);
        inner
    }

    /// Whether no batch can take a call, which is a fault of ours: the link
    /// ends, since what follows would build on a call that was not made.
    fn is_too_long(&self, ordinal: u32, arguments: &[u8]) -> bool {
        if arguments.len() <= MAX_CALL { return false; }
        log::error!("[gpu] call {ordinal} has {} bytes, more than the link takes", arguments.len());
        self.lost.store(true, Ordering::Release);
        self.take().conn.shutdown();
        true
    }

    /// False when those that wait must go first. `arguments`: at most
    /// [`MAX_CALL`] bytes, as `layout::gather` gives.
    fn add(&self, batch: &mut Vec<u8>, ordinal: u32, arguments: &[u8]) -> bool {
        debug_assert!(arguments.len() <= MAX_CALL);
        if self.lost() { return true; }
        let fits = batch.len() + arguments.len() + (MAX_BATCH - MAX_CALL) <= MAX_BATCH;
        if fits { proto::add(batch, ordinal, arguments); }
        fits
    }

    fn run(&self, inner: &Inner, batch: &[u8]) -> Option<Reply> {
        if !self.lost() && let Some(reply) = inner.exchange(batch) {
            self.next.fetch_max(reply.answer.next, Ordering::AcqRel);
            return Some(reply);
        }
        self.lost.store(true, Ordering::Release);
        inner.conn.shutdown();
        None
    }
}

impl Inner {
    fn exchange(&self, batch: &[u8]) -> Option<Reply> {
        if !self.buffer.put(batch) { return None; }
        self.conn.send(&proto::run(batch.len()), None).ok()?;
        let (packet, memory) = self.conn.recv().ok()??;
        let answer = Answer::decode(&packet)?;
        Some(Reply { outputs: self.buffer.take(answer.outputs)?, answer, memory })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// A link to a thread of the test's, which answers each batch with how
    /// many calls it had, `slow` later.
    fn link(slow: Duration) -> GpuLink {
        let (ours, theirs) = Conn::pair().unwrap();
        std::thread::spawn(move || {
            let (packet, fd) = theirs.recv().unwrap().unwrap();
            let buffer = Shared::open(fd.unwrap()).unwrap();
            theirs.send(&packet, None).unwrap();
            while let Ok(Some((packet, _))) = theirs.recv() {
                let batch = buffer.take(proto::run_length(&packet).unwrap()).unwrap();
                let calls = proto::calls(&batch).unwrap().len();
                std::thread::sleep(slow);
                if theirs.send(&Answer { value: calls as u64, next: 1, outputs: 0 }.encode(), None).is_err() { break; }
            }
        });
        hello(ours, 1).unwrap()
    }

    /// A thread that waits for the device keeps no other from recording.
    #[test]
    fn a_call_that_is_queued_waits_for_nobody() {
        let link = link(Duration::from_millis(400));
        std::thread::scope(|s| {
            s.spawn(|| link.call(1, &[]));
            std::thread::sleep(Duration::from_millis(100));
            let began = Instant::now();
            for _ in 0..100 { link.queue(2, &[0; 100]); }
            assert!(began.elapsed() < Duration::from_millis(200), "{:?}", began.elapsed());
        });
        assert_eq!(link.call(3, &[]).unwrap().value, 101);
    }

    /// One that asks again and again gives way to one that wants something.
    #[test]
    fn a_thread_that_polls_lets_the_others_have_the_link() {
        let link = link(Duration::from_millis(5));
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| while !done.load(Ordering::Acquire) {
                link.call(1, &[]);
                link.give_way();
            });
            std::thread::sleep(Duration::from_millis(50));
            let began = Instant::now();
            for _ in 0..20 { link.call(2, &[]); }
            done.store(true, Ordering::Release);
            // (Twice 5 ms each when both take turns.)
            assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
        });
    }

    #[test]
    fn what_does_not_fit_goes_in_a_batch_of_its_own() {
        let link = link(Duration::ZERO);
        link.queue(1, &[1; 100]);
        assert_eq!(link.call(2, &vec![2; MAX_CALL]).unwrap().value, 1);
        link.queue(1, &vec![1; MAX_CALL]);
        assert_eq!(link.call(2, &[]).unwrap().value, 1, "a full batch went at once");
    }
}
