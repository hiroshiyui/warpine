// SPDX-License-Identifier: GPL-3.0-or-later
//
// Asynchronous I/O for programs: completion queues in WARPINE.DLL
// (ADR-0185). Warpine's own API (unverified): no OS/2 has it.
//
// A program opens a queue (`WrpIoOpenQueue`), submits requests to it
// (`WrpIoSubmit`: read or write a file or pipe handle, receive or send on a
// socket), and collects their completions (`WrpIoWait`); the queue's event
// semaphore is posted at each completion, so `DosWaitMuxWaitSem` can wait for
// it with other things. A pool of host worker threads (at most
// `MAX_WORKERS` a process, made as needed) carries the requests out on the
// program's memory: a read's buffer is checked when the request is
// submitted and written when it completes, a write's data is taken when it
// is submitted. Closing a queue (`WrpIoCloseQueue`) or the process's end
// cancels what is in flight; a cancelled request's completion is dropped.
//
// The records hold no pointer (a buffer is a ULONG address), so they are
// laid out alike in 32-bit and WE programs, which get the calls the same way.

use std::collections::{HashMap, VecDeque};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use log::debug;

use super::constants::*;
use super::mutex_ext::MutexExt;

/// `WRPIOREQ.ulOp`: read a file or pipe handle into the buffer.
pub const WRPIO_READ: u32 = 1;
/// Write the buffer to a file or pipe handle.
pub const WRPIO_WRITE: u32 = 2;
/// Receive on a socket into the buffer.
pub const WRPIO_RECV: u32 = 3;
/// Send the buffer on a socket.
pub const WRPIO_SEND: u32 = 4;
/// `WRPIOREQ.lOffset`: at the handle's position (as `DosRead` / `DosWrite`).
pub const WRPIO_POSITION: i32 = -1;
/// A request's size: ulOp, hHandle, ulBuffer, cbBuffer, lOffset, ulTag.
pub const WRPIOREQ_SIZE: u32 = 24;
/// A wide request's size (`WRPIOREQ2`, `WrpIoSubmit2`): a request, then
/// ulBufferHigh and ulReserved.
pub const WRPIOREQ2_SIZE: u32 = 32;
/// A completion's size: ulTag, ulResult, cbDone.
pub const WRPIOCOMPLETION_SIZE: u32 = 12;
/// Requests in flight a queue, at most (`WRPIO_MAX_DEPTH`).
pub const WRPIO_MAX_DEPTH: u32 = 1024;
pub const MAX_QUEUE_DEPTH: u32 = WRPIO_MAX_DEPTH;
/// Queues a process, at most.
pub const MAX_QUEUES: usize = 16;
/// Worker threads a process, at most.
pub const MAX_WORKERS: usize = 16;
/// Bytes a request moves, at most (as `DosRead`'s cap).
const MAX_IO_BYTES: usize = 64 * 1024 * 1024;
/// Bytes of writes and sends a process may have waiting, at most: their
/// data is copied when submitted (code review 2026-12-11: 16 queues of
/// 1024 requests of 64 MB to a pipe nobody reads could hold the session's
/// memory). A submission past it stops with `ERROR_NOT_ENOUGH_MEMORY`.
pub const MAX_HELD_BYTES: usize = 128 * 1024 * 1024;
/// How long a worker's wait for a pipe or socket lasts before it looks at
/// its cancellation again.
const POLL_SLICE_MS: i32 = 50;
/// How long an idle worker waits for a request before looking at the
/// process's end again.
const IDLE_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// A request as submitted.
struct Request {
    op: u32,
    buffer: Buffer,
    len: usize,
    offset: i32,
    tag: u32,
    /// A write's or send's data, taken when submitted.
    data: Vec<u8>,
    /// A file handle's target, resolved when submitted (with the host file
    /// for an offset's I/O): a close and an open of the number between
    /// submit and run cannot give it another file (ADR-0193 rule 1, round
    /// three; the target keeps the number reserved, ADR-0168).
    file: Option<(super::vfs::IoTarget, Option<std::fs::File>)>,
    /// What a request on a pipe or a socket works on, resolved when
    /// submitted as a file's is (round four, ADR-0193 rule 1): a close and
    /// a reuse of the number in between cannot give it another pipe or
    /// socket. `None`: the handle named none, and the request fails.
    stream: Option<Stream>,
    /// What the handle named when submitted.
    kind: Option<super::doscalls::HandleTarget>,
}

/// Where a request's buffer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Buffer {
    /// Below 4 GB (a WE program's pool memory lowered to it).
    Low(u32),
    /// A WE program's address in its reservation area past 4 GB
    /// (ADR-0210), reached page by page when the request completes.
    Area(u64),
}

/// A pipe's or a socket's object, held by a request from its submit to
/// its end (the object stays open meanwhile, as a file's target does).
enum Stream {
    /// A named pipe's end and the handle's state then.
    Named(super::npipe_api::NpEnd, u32),
    /// An anonymous pipe or a device: its host file.
    Host(Arc<std::fs::File>),
    /// A socket's descriptor.
    Socket(Arc<std::os::fd::OwnedFd>),
}

/// A completion: the request's tag, its result (an `APIRET`, or a socket
/// error for a receive or send) and the bytes moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completion {
    pub tag: u32,
    pub result: u32,
    pub count: u32,
}

/// A queue's requests in flight and completions waiting.
#[derive(Default)]
pub struct QueueState {
    in_flight: u32,
    done: VecDeque<Completion>,
    waiters: u32,
}

impl super::ipc::Waiters for QueueState {
    fn waiters_mut(&mut self) -> &mut u32 { &mut self.waiters }
}

/// A completion queue.
pub struct IoQueue {
    depth: u32,
    /// The event semaphore posted at each completion (0: none).
    hev: u32,
    /// A private `hev`'s semaphore itself: posted only while the number
    /// still names it (round four: a closed semaphore whose number was
    /// reused was posted). A shared one is posted while it is an event.
    own_event: Option<std::sync::Weak<(Mutex<super::ipc::EventSemaphore>, Condvar)>>,
    /// A shared event's whole generation when the queue was opened: it is
    /// posted only while its slot still has it (a handle carries 15 bits;
    /// ADR-0185 addendum 2026-12-13).
    shared_gen: Option<u32>,
    state: Mutex<QueueState>,
    cond: Condvar,
    /// Closed: what is in flight stops, its completions are dropped.
    closed: AtomicBool,
}

/// A request for a worker.
struct Job {
    queue: Arc<IoQueue>,
    req: Request,
}

/// The process's queues and worker pool.
#[derive(Default)]
pub struct IoPool {
    state: Mutex<PoolState>,
    cond: Condvar,
}

#[derive(Default)]
struct PoolState {
    queues: HashMap<u32, Arc<IoQueue>>,
    last_handle: u32,
    jobs: VecDeque<Job>,
    workers: usize,
    idle: usize,
    /// Bytes of write and send data held by requests not yet completed.
    held: usize,
}

impl super::Loader {
    /// WrpIoOpenQueue (WARPINE.32): a queue for up to `depth` requests in
    /// flight (1 to `MAX_QUEUE_DEPTH`), posting event semaphore `hev` (0:
    /// none) at each completion; its handle at `phioq`.
    pub fn wrp_io_open_queue(&self, phioq: u32, depth: u32, hev: u32) -> u32 {
        debug!("  WrpIoOpenQueue(depth={depth}, hev={hev:#x})");
        if phioq == 0 || depth == 0 || depth > MAX_QUEUE_DEPTH { return ERROR_INVALID_PARAMETER; }
        if hev != 0 && !self.is_event_sem(hev) { return ERROR_INVALID_HANDLE; }
        let shared_gen = if hev != 0 && super::shared_sem::is_shared(hev) {
            // A shared handle that names no event of this process is refused.
            let Some(g) = self.shared.shared_sems.get().and_then(|s| s.event_generation(hev)) else {
                return ERROR_INVALID_HANDLE;
            };
            Some(g)
        } else { None };
        let own_event = (hev != 0 && !super::shared_sem::is_shared(hev))
            .then(|| self.shared.sem_mgr.lock_or_recover().get_event(hev).map(|e| Arc::downgrade(&e)))
            .flatten();
        let mut st = self.shared.io_pool.state.lock_or_recover();
        if st.queues.len() >= MAX_QUEUES { return ERROR_TOO_MANY_HANDLES; }
        let handle = (1..=u32::MAX).map(|i| st.last_handle.wrapping_add(i)).find(|h| *h != 0 && !st.queues.contains_key(h))
            .unwrap_or(1);
        if self.guest_write::<u32>(phioq, handle).is_none() { return ERROR_INVALID_PARAMETER; }
        st.last_handle = handle;
        st.queues.insert(handle, Arc::new(IoQueue {
            depth, hev, own_event, shared_gen, state: Mutex::new(QueueState::default()), cond: Condvar::new(), closed: AtomicBool::new(false),
        }));
        NO_ERROR
    }

    /// Whether `h` is an event semaphore of this process (or a shared one).
    fn is_event_sem(&self, h: u32) -> bool {
        super::shared_sem::is_shared(h) || self.shared.sem_mgr.lock_or_recover().get_event(h).is_some()
    }

    /// WrpIoSubmit (WARPINE.33): submit the `count` requests at `preq`, as
    /// many as the queue takes; how many at `pcSubmitted`. A request that
    /// is not well formed (an unknown operation, a buffer the program may
    /// not use) stops the submission there with `ERROR_INVALID_PARAMETER`,
    /// and one whose data the process may not hold now (`MAX_HELD_BYTES`)
    /// with `ERROR_NOT_ENOUGH_MEMORY`.
    pub fn wrp_io_submit(&self, hioq: u32, preq: u32, count: u32, pc_submitted: u32) -> u32 {
        self.wrp_io_submit_sized(hioq, preq, count, pc_submitted, WRPIOREQ_SIZE)
    }

    /// WrpIoSubmit2 (WARPINE.45): [`Self::wrp_io_submit`] for `WRPIOREQ2`
    /// records, whose buffer address has an upper half (ADR-0185 addendum):
    /// a WE program's memory above 4 GB, the pool's or the reservation
    /// area's. A 32-bit program's upper half must be 0.
    pub fn wrp_io_submit2(&self, hioq: u32, preq: u32, count: u32, pc_submitted: u32) -> u32 {
        self.wrp_io_submit_sized(hioq, preq, count, pc_submitted, WRPIOREQ2_SIZE)
    }

    fn wrp_io_submit_sized(&self, hioq: u32, preq: u32, count: u32, pc_submitted: u32, size: u32) -> u32 {
        debug!("  WrpIoSubmit(hioq={hioq}, count={count}, records of {size})");
        let Some(queue) = self.io_queue(hioq) else { return ERROR_INVALID_HANDLE };
        let mut submitted = 0u32;
        let mut rc = NO_ERROR;
        for i in 0..count {
            let Some(at) = preq.checked_add(i.saturating_mul(size)) else { rc = ERROR_INVALID_PARAMETER; break };
            let Some(req) = self.read_request(at, size == WRPIOREQ2_SIZE) else { rc = ERROR_INVALID_PARAMETER; break };
            {
                let mut st = queue.state.lock_or_recover();
                if st.in_flight + st.done.len() as u32 >= queue.depth { break; }
                if !req.data.is_empty() {
                    let mut pool = self.shared.io_pool.state.lock_or_recover();
                    if pool.held + req.data.len() > MAX_HELD_BYTES { rc = ERROR_NOT_ENOUGH_MEMORY; break; }
                    pool.held += req.data.len();
                }
                st.in_flight += 1;
            }
            self.start_job(Job { queue: Arc::clone(&queue), req });
            submitted += 1;
        }
        if pc_submitted != 0 && self.guest_write::<u32>(pc_submitted, submitted).is_none() && rc == NO_ERROR {
            rc = ERROR_INVALID_PARAMETER;
        }
        rc
    }

    /// The request at `at`, checked: a known operation, a buffer the program
    /// may write (a read) or read (a write, its data taken now).
    /// `wide`: a `WRPIOREQ2`, with the buffer address's upper half.
    fn read_request(&self, at: u32, wide: bool) -> Option<Request> {
        let word = |off: u32| self.guest_read::<u32>(at.checked_add(off)?);
        let (op, handle, low, len, offset, tag) = (word(0)?, word(4)?, word(8)?, word(12)?, word(16)? as i32, word(20)?);
        let (high, reserved) = if wide { (word(24)?, word(28)?) } else { (0, 0) };
        let len = len as usize;
        if len > MAX_IO_BYTES || offset < WRPIO_POSITION || reserved != 0 { return None; }
        let buffer = self.request_buffer(low, high)?;
        let data = match buffer {
            Buffer::Low(buffer) => {
                // A worker has no thread-local page: no buffer there.
                let end = u64::from(buffer) + len as u64;
                if u64::from(buffer) < u64::from(TLM_PAGE) + u64::from(PAGE_SIZE) && end > u64::from(TLM_PAGE) { return None; }
                match op {
                    WRPIO_READ | WRPIO_RECV => {
                        if len > 0 { self.guest_slice_mut(buffer, len)?; }
                        Vec::new()
                    }
                    WRPIO_WRITE | WRPIO_SEND => if len > 0 { self.guest_read_buffer(buffer, len)? } else { Vec::new() },
                    _ => return None,
                }
            }
            Buffer::Area(va) => match op {
                WRPIO_READ | WRPIO_RECV => {
                    if len > 0 && !self.area_writable(va, len) { return None; }
                    Vec::new()
                }
                WRPIO_WRITE | WRPIO_SEND => if len > 0 { self.we_read_bytes(va, len)? } else { Vec::new() },
                _ => return None,
            },
        };
        if matches!(op, WRPIO_RECV | WRPIO_SEND) && offset != WRPIO_POSITION { return None; }
        let file = (matches!(op, WRPIO_READ | WRPIO_WRITE)
            && matches!(self.handle_target(handle), Some(super::doscalls::HandleTarget::File)))
            .then(|| {
                let dm = self.shared.drive_mgr.lock_or_recover();
                let target = dm.io_target(handle).ok()?;
                let host = (offset != WRPIO_POSITION).then(|| dm.clone_host_file(handle)).flatten();
                Some((target, host))
            }).flatten();
        let kind = if file.is_some() { Some(super::doscalls::HandleTarget::File) } else { self.handle_target(handle) };
        let stream = match op {
            WRPIO_RECV | WRPIO_SEND => self.so_fd(handle).map(Stream::Socket),
            _ if file.is_none() && matches!(self.handle_target(handle), Some(super::doscalls::HandleTarget::Pipe)) => {
                match self.np_end(handle) {
                    Some((end, fh_state)) => Some(Stream::Named(end, fh_state)),
                    None => self.shared.handle_mgr.lock_or_recover().host_file(handle).map(Stream::Host),
                }
            }
            _ => None,
        };
        Some(Request { op, buffer, len, offset, tag, data, file, stream, kind })
    }

    /// Where the buffer at address `low` with upper half `high` is: below
    /// 4 GB; for a WE program also in its pool's window (lowered) or its
    /// reservation area. None for an address no program of this width
    /// has.
    fn request_buffer(&self, low: u32, high: u32) -> Option<Buffer> {
        if high == 0 { return Some(Buffer::Low(low)); }
        if !self.is_we() { return None; }
        let va = u64::from(high) << 32 | u64::from(low);
        match self.ext_offset(va) {
            Some(_) => Some(Buffer::Area(va)),
            None => self.we_lower(va).map(Buffer::Low),
        }
    }

    /// Whether the `len` bytes at the area's address `va` are committed
    /// memory the program may write (no guard page): what a read's
    /// completion will be written to.
    fn area_writable(&self, va: u64, len: usize) -> bool {
        let (Some(first), Some(end)) = (self.ext_offset(va), va.checked_add(len as u64).and_then(|e| self.ext_offset(e - 1))) else { return false };
        let mut at = first & !u64::from(PAGE_SIZE - 1);
        while at <= end {
            let (size, flags) = self.ext_query_mem_32(at, PAGE_SIZE);
            if flags & (PAG_COMMIT | PAG_WRITE) != (PAG_COMMIT | PAG_WRITE) || flags & PAG_GUARD != 0 || size == 0 { return false; }
            at += u64::from(size);
        }
        true
    }

    /// Write a read's or receive's `data` to the request's buffer.
    fn store(&self, req: &Request, data: &[u8]) -> Option<()> {
        match req.buffer {
            Buffer::Low(at) => self.guest_write_bytes(at, data),
            Buffer::Area(va) => self.we_write_bytes(va, data),
        }
    }

    /// Queue `job` for a worker, making one when none waits and the pool
    /// has room.
    fn start_job(&self, job: Job) {
        let pool = &self.shared.io_pool;
        let mut st = pool.state.lock_or_recover();
        st.jobs.push_back(job);
        if st.idle == 0 && st.workers < MAX_WORKERS {
            let worker = super::Loader { vm: Arc::clone(&self.vm), shared: Arc::clone(&self.shared) };
            match std::thread::Builder::new().name("wrp-io".into()).spawn(move || worker.io_worker()) {
                Ok(_) => st.workers += 1,
                // A thread the host refuses: the request waits for a worker
                // already there; with none, it fails at once.
                Err(e) if st.workers == 0 => {
                    log::warn!("WrpIoSubmit: no worker thread: {e}");
                    if let Some(job) = st.jobs.pop_back() {
                        drop(st);
                        complete(&self.shared, &job, ERROR_NOT_ENOUGH_MEMORY, 0);
                    }
                    return;
                }
                Err(_) => {}
            }
        }
        drop(st);
        pool.cond.notify_one();
    }

    /// A worker: carry out requests until the process ends.
    fn io_worker(&self) {
        let pool = &self.shared.io_pool;
        loop {
            let job = {
                let mut st = pool.state.lock_or_recover();
                loop {
                    if self.shared.exit_requested.load(Ordering::Relaxed) {
                        st.workers -= 1;
                        return;
                    }
                    if let Some(job) = st.jobs.pop_front() { break job; }
                    st.idle += 1;
                    st = pool.cond.wait_timeout(st, IDLE_WAIT).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
                    st.idle -= 1;
                }
            };
            let (result, count) = if job.queue.closed.load(Ordering::Relaxed) { (ERROR_INTERRUPT, 0) }
                                  else { self.carry_out(&job) };
            complete(&self.shared, &job, result, count);
        }
    }

    /// Carry out `job`'s request: its result and the bytes moved.
    fn carry_out(&self, job: &Job) -> (u32, u32) {
        let req = &job.req;
        let cancelled = || job.queue.closed.load(Ordering::Relaxed) || self.shared.exit_requested.load(Ordering::Relaxed);
        match req.op {
            WRPIO_READ => match self.io_read(req, &cancelled) {
                Ok(data) => {
                    if !data.is_empty() && self.store(req, &data).is_none() {
                        return (ERROR_INVALID_PARAMETER, 0);
                    }
                    (NO_ERROR, data.len() as u32)
                }
                Err(e) => (e, 0),
            },
            WRPIO_WRITE => match self.io_write(req, &cancelled) {
                Ok(n) => (NO_ERROR, n),
                Err(e) => (e, 0),
            },
            WRPIO_RECV => match self.io_recv(req, &cancelled) {
                Ok(data) => {
                    if !data.is_empty() && self.store(req, &data).is_none() {
                        return (super::tcpip::SOCE_FAULT as u32, 0);
                    }
                    (NO_ERROR, data.len() as u32)
                }
                Err(e) => (e, 0),
            },
            WRPIO_SEND => match self.io_send(req, &cancelled) {
                Ok(n) => (NO_ERROR, n),
                Err(e) => (e, 0),
            },
            _ => (ERROR_INVALID_FUNCTION, 0),
        }
    }

    /// A read of a file or pipe handle.
    fn io_read(&self, req: &Request, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, u32> {
        let mut data = vec![0u8; req.len];
        // A file resolved at submit stays that file, whatever the number
        // names now (ADR-0193 rule 1).
        // A pipe too, resolved the same way (round four).
        let kind = req.kind;
        match (kind, &req.stream) {
            (Some(super::doscalls::HandleTarget::Console(_)), None) => Err(ERROR_NOT_SUPPORTED),
            (_, Some(Stream::Named(end, fh_state))) => {
                if req.offset != WRPIO_POSITION { return Err(ERROR_SEEK_ON_DEVICE); }
                if !end.may_read(fh_state & 0x7) { return Err(ERROR_ACCESS_DENIED); }
                let conn = end.conn()?;
                let message = end.mode().read_message && end.spec().message_type();
                conn.read(req.len.min(super::npipe_api::NP_MAX_READ as usize), message, false, cancelled)
                    .map(|out| out.data)
            }
            (_, Some(Stream::Host(file))) => {
                if req.offset != WRPIO_POSITION { return Err(ERROR_SEEK_ON_DEVICE); }
                let n = read_steps(file.as_raw_fd(), &mut data, cancelled)?;
                data.truncate(n);
                Ok(data)
            }
            (_, Some(Stream::Socket(_))) | (None, None) | (Some(super::doscalls::HandleTarget::Pipe), None) => {
                Err(ERROR_INVALID_HANDLE)
            }
            (Some(super::doscalls::HandleTarget::File), None) => {
                let Some((target, host)) = &req.file else { return Err(ERROR_INVALID_HANDLE) };
                if let Some(file) = target.stream_file() {
                    // A FIFO or a device: no offset, and no blocking read.
                    if req.offset != WRPIO_POSITION { return Err(ERROR_SEEK_ON_DEVICE); }
                    let n = read_steps(file.as_raw_fd(), &mut data, cancelled)?;
                    data.truncate(n);
                    return Ok(data);
                }
                if req.offset != WRPIO_POSITION {
                    // Its host file is a copy of the descriptor, which a
                    // close leaves working: the backend's handle is asked
                    // first (round three's review).
                    if target.seek(0, super::vfs::SeekMode::Current).is_err() { return Err(ERROR_INVALID_HANDLE); }
                    let file = host.as_ref().ok_or(ERROR_NOT_SUPPORTED)?;
                    // As DosRead: another handle's lock there refuses it.
                    if !super::vfs_hostdir::range_free_of_others_locks_at(file, req.offset as u64, req.len, false) {
                        return Err(super::vfs::Os2Error::LOCK_VIOLATION.0);
                    }
                    let n = file.read_at(&mut data, req.offset as u64).map_err(|_| ERROR_ACCESS_DENIED)?;
                    data.truncate(n);
                    return Ok(data);
                }
                let n = target.read(&mut data).map_err(|e| e.0)?;
                data.truncate(n);
                Ok(data)
            }
        }
    }

    /// A write to a file or pipe handle.
    fn io_write(&self, req: &Request, cancelled: &dyn Fn() -> bool) -> Result<u32, u32> {
        // As io_read: a file resolved at submit stays that file.
        let kind = req.kind;
        match (kind, &req.stream) {
            (Some(super::doscalls::HandleTarget::Console(_)), None) => Err(ERROR_NOT_SUPPORTED),
            (_, Some(Stream::Named(end, fh_state))) => {
                if req.offset != WRPIO_POSITION { return Err(ERROR_SEEK_ON_DEVICE); }
                if !end.may_write(fh_state & 0x7) { return Err(ERROR_ACCESS_DENIED); }
                let conn = end.conn()?;
                conn.write(&req.data, end.spec().message_type(), false, cancelled, &|_| cancelled())
                    .map(|n| n as u32)
            }
            (_, Some(Stream::Host(file))) => {
                if req.offset != WRPIO_POSITION { return Err(ERROR_SEEK_ON_DEVICE); }
                write_steps(file.as_raw_fd(), &req.data, cancelled)
            }
            (_, Some(Stream::Socket(_))) | (None, None) | (Some(super::doscalls::HandleTarget::Pipe), None) => {
                Err(ERROR_INVALID_HANDLE)
            }
            (Some(super::doscalls::HandleTarget::File), None) => {
                let Some((target, host)) = &req.file else { return Err(ERROR_INVALID_HANDLE) };
                if let Some(file) = target.stream_file() {
                    if req.offset != WRPIO_POSITION { return Err(ERROR_SEEK_ON_DEVICE); }
                    return write_steps(file.as_raw_fd(), &req.data, cancelled);
                }
                if req.offset != WRPIO_POSITION {
                    if target.seek(0, super::vfs::SeekMode::Current).is_err() { return Err(ERROR_INVALID_HANDLE); }
                    let file = host.as_ref().ok_or(ERROR_NOT_SUPPORTED)?;
                    if !super::vfs_hostdir::range_free_of_others_locks_at(file, req.offset as u64, req.data.len(), true) {
                        return Err(super::vfs::Os2Error::LOCK_VIOLATION.0);
                    }
                    file.write_all_at(&req.data, req.offset as u64).map_err(|_| ERROR_ACCESS_DENIED)?;
                    return Ok(req.data.len() as u32);
                }
                target.write(&req.data).map(|n| n as u32).map_err(|e| e.0)
            }
        }
    }

    /// A receive on a socket; its error is a socket error (`SOCE*`).
    fn io_recv(&self, req: &Request, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, u32> {
        let Some(Stream::Socket(fd)) = &req.stream else { return Err(super::tcpip::SOCE_NOTSOCK as u32) };
        let len = req.len.min(super::tcpip::MAX_SOCKET_BUF);
        let mut data = vec![0u8; len];
        loop {
            if !wait_fd(fd.as_raw_fd(), libc::POLLIN, cancelled) { return Err(super::tcpip::SOCE_INTR as u32); }
            // SAFETY: `data` is a live buffer of `len` bytes.
            let n = unsafe { libc::recv(fd.as_raw_fd(), data.as_mut_ptr().cast(), len, libc::MSG_DONTWAIT) };
            if n >= 0 {
                data.truncate(n as usize);
                return Ok(data);
            }
            let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if errno != libc::EAGAIN && errno != libc::EINTR {
                return Err(super::tcpip::errno_to_soce(errno) as u32);
            }
        }
    }

    /// A send on a socket, whole unless the connection fails partway.
    fn io_send(&self, req: &Request, cancelled: &dyn Fn() -> bool) -> Result<u32, u32> {
        let Some(Stream::Socket(fd)) = &req.stream else { return Err(super::tcpip::SOCE_NOTSOCK as u32) };
        let mut done = 0;
        while done < req.data.len() {
            if !wait_fd(fd.as_raw_fd(), libc::POLLOUT, cancelled) {
                return if done == 0 { Err(super::tcpip::SOCE_INTR as u32) } else { Ok(done as u32) };
            }
            let rest = &req.data[done..];
            // SAFETY: `rest` is a live buffer of `rest.len()` bytes.
            let n = unsafe { libc::send(fd.as_raw_fd(), rest.as_ptr().cast(), rest.len(), libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) };
            if n >= 0 { done += n as usize; continue; }
            let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if errno == libc::EAGAIN || errno == libc::EINTR { continue; }
            return if done == 0 { Err(super::tcpip::errno_to_soce(errno) as u32) } else { Ok(done as u32) };
        }
        Ok(done as u32)
    }

    /// The queue of handle `hioq`.
    fn io_queue(&self, hioq: u32) -> Option<Arc<IoQueue>> {
        self.shared.io_pool.state.lock_or_recover().queues.get(&hioq).cloned()
    }

    /// WrpIoWait (WARPINE.34): up to `max` completions into `pcomp` (their
    /// number at `pcGot`), waiting up to `ms` for the first
    /// (`SEM_INDEFINITE_WAIT`, `SEM_IMMEDIATE_RETURN`): `ERROR_TIMEOUT`
    /// when none came, `ERROR_INTERRUPT` for a signal.
    pub fn wrp_io_wait(&self, hioq: u32, pcomp: u32, max: u32, pc_got: u32, ms: u32) -> u32 {
        debug!("  WrpIoWait(hioq={hioq}, max={max}, ms={ms})");
        let Some(queue) = self.io_queue(hioq) else { return ERROR_INVALID_HANDLE };
        if max == 0 || pcomp == 0 { return ERROR_INVALID_PARAMETER; }
        let room = u64::from(max) * u64::from(WRPIOCOMPLETION_SIZE);
        // Both outputs are checked before completions are taken off the
        // queue, which a failed write would lose (ADR-0193 rule 6).
        if room > u64::from(u32::MAX) || !self.guest_output_ok(pcomp, room as usize) { return ERROR_INVALID_PARAMETER; }
        if pc_got != 0 && !self.guest_output_ok(pc_got, 4) { return ERROR_INVALID_PARAMETER; }
        let guard = queue.state.lock_or_recover();
        // A close from another thread ends the wait too (code review
        // 2026-12-11: it waited on for good).
        let closed = || queue.closed.load(Ordering::Relaxed);
        let mut st = match self.wait_sem(&queue.cond, guard, ms, |s| !s.done.is_empty() || closed()) {
            Ok(st) if st.done.is_empty() => {
                drop(st);
                if pc_got != 0 { self.write_out::<u32>(pc_got, 0); }
                return ERROR_INVALID_HANDLE;
            }
            Ok(st) => st,
            Err(e) => {
                if pc_got != 0 { self.write_out::<u32>(pc_got, 0); }
                return e;
            }
        };
        let got: Vec<Completion> = (0..max).map_while(|_| st.done.pop_front()).collect();
        drop(st);
        // WRPIOCOMPLETION records: tag, result, count.
        let records: Vec<u8> = got.iter().flat_map(|c| [c.tag, c.result, c.count]).flat_map(u32::to_le_bytes).collect();
        self.write_out_bytes(pcomp, &records);
        if pc_got != 0 { self.write_out::<u32>(pc_got, got.len() as u32); }
        NO_ERROR
    }

    /// WrpIoCloseQueue (WARPINE.35): close the queue; what is in flight is
    /// cancelled and its completions dropped.
    pub fn wrp_io_close_queue(&self, hioq: u32) -> u32 {
        debug!("  WrpIoCloseQueue(hioq={hioq})");
        let Some(queue) = self.shared.io_pool.state.lock_or_recover().queues.remove(&hioq) else {
            return ERROR_INVALID_HANDLE;
        };
        queue.closed.store(true, Ordering::Relaxed);
        // Wake its waits, the lock taken first so that none misses it.
        drop(queue.state.lock_or_recover());
        queue.cond.notify_all();
        NO_ERROR
    }
}

/// Record `job`'s completion in its queue (dropped once the queue is
/// closed) and post the queue's event semaphore.
///
/// A private semaphore's post happens before the queue's lock is
/// released: a program that takes the completion (`WrpIoWait`) has its
/// post counted by then (CI 2026-12-12: `wrp_aio_test` took a second
/// completion before its post and counted one). Nothing takes a queue's
/// lock under `sem_mgr`. A shared semaphore's post waits for the session's
/// semaphore segment lock, held by other processes, so it comes after the
/// queue's lock is let go (code review 2026-12-12): its count may trail a
/// completion just taken (unverified).
fn complete(shared: &super::SharedState, job: &Job, result: u32, count: u32) {
    let q = &job.queue;
    if !job.req.data.is_empty() {
        let mut pool = shared.io_pool.state.lock_or_recover();
        pool.held = pool.held.saturating_sub(job.req.data.len());
    }
    {
        let mut st = q.state.lock_or_recover();
        st.in_flight = st.in_flight.saturating_sub(1);
        if q.closed.load(Ordering::Relaxed) { return; }
        st.done.push_back(Completion { tag: job.req.tag, result, count });
        if let Some(own) = &q.own_event {
            // ERROR_ALREADY_POSTED is fine; a closed semaphore is the
            // program's, and a number given to another semaphore since
            // is not posted (round four).
            let sems = shared.sem_mgr.lock_or_recover();
            let same = sems.get_event(q.hev).is_some_and(|now| own.upgrade().is_some_and(|was| Arc::ptr_eq(&was, &now)));
            if same { let _ = sems.post_event(q.hev); }
        }
    }
    if let Some(g) = q.shared_gen {
        // ERROR_ALREADY_POSTED is fine; a closed or remade one is not posted.
        let _ = super::ipc::post_shared_if_generation(shared, q.hev, g);
    }
    q.cond.notify_all();
}

/// Read host descriptor `fd` (a pipe, a FIFO, a device) into `data`
/// without ever blocking (code review 2026-12-11): wait for data in
/// slices, then read without waiting (`RWF_NOWAIT`, or the descriptor's
/// own `O_NONBLOCK`), waiting again when another reader took it first.
fn read_steps(fd: i32, data: &mut [u8], cancelled: &dyn Fn() -> bool) -> Result<usize, u32> {
    if data.is_empty() { return Ok(0); }
    let mut nowait = true;
    loop {
        if !wait_fd(fd, libc::POLLIN, cancelled) { return Err(ERROR_INTERRUPT); }
        let iov = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: data.len() };
        let r = if nowait {
            // SAFETY: one iovec naming `data`, a live buffer of that size
            // owned by the caller; offset -1 is the descriptor's position.
            unsafe { libc::preadv2(fd, &iov, 1, -1, libc::RWF_NOWAIT) }
        } else {
            // SAFETY: reads at most `data.len()` bytes into `data`.
            unsafe { libc::read(fd, data.as_mut_ptr().cast(), data.len()) }
        };
        if r >= 0 { return Ok(r as usize); }
        let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        match err {
            libc::EAGAIN | libc::EINTR => continue,
            // No such read here: only a descriptor that does not block
            // anyway is read plainly.
            libc::EOPNOTSUPP if nonblocking(fd) => nowait = false,
            libc::EOPNOTSUPP => return Err(ERROR_NOT_SUPPORTED),
            _ => return Err(ERROR_ACCESS_DENIED),
        }
    }
}

/// Write `data` to host descriptor `fd` (a pipe, a FIFO, a device) in
/// chunks of at most `PIPE_BUF` bytes that never block (as
/// `write_fd_steps`): a full pipe waits in slices a close or the
/// process's end stops (code review 2026-12-11: a blocking write held a
/// worker for good). The bytes written, or the error before any.
fn write_steps(fd: i32, data: &[u8], cancelled: &dyn Fn() -> bool) -> Result<u32, u32> {
    let mut done = 0;
    let nowait = super::doscalls::nowait_suits(fd) || nonblocking(fd);
    while done < data.len() {
        if !wait_fd(fd, libc::POLLOUT, cancelled) {
            return if done == 0 { Err(ERROR_INTERRUPT) } else { Ok(done as u32) };
        }
        let chunk = &data[done..(done + libc::PIPE_BUF).min(data.len())];
        let r = if nowait {
            super::doscalls::write_nowait(fd, chunk)
        } else {
            // A device that is neither a pipe nor non-blocking (a
            // terminal): the plain write, as `write_fd_steps` makes.
            // SAFETY: writes at most `chunk.len()` bytes from `chunk`.
            unsafe { libc::write(fd, chunk.as_ptr().cast(), chunk.len()) }
        };
        if r > 0 { done += r as usize; continue; }
        let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        if r == 0 || err == libc::EAGAIN || err == libc::EINTR { continue; }
        if err == libc::EOPNOTSUPP && nowait && nonblocking(fd) {
            // No RWF_NOWAIT here, but the descriptor does not block.
            // SAFETY: as above.
            let r = unsafe { libc::write(fd, chunk.as_ptr().cast(), chunk.len()) };
            if r > 0 { done += r as usize; }
            continue;
        }
        return if done > 0 { Ok(done as u32) } else { Err(ERROR_BROKEN_PIPE) };
    }
    Ok(done as u32)
}

/// Whether host descriptor `fd` is in non-blocking mode.
fn nonblocking(fd: i32) -> bool {
    // SAFETY: F_GETFL only reports the descriptor's flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    flags >= 0 && flags & libc::O_NONBLOCK != 0
}

/// Wait in slices until `fd` is ready for `events`; false when cancelled.
fn wait_fd(fd: i32, events: i16, cancelled: &dyn Fn() -> bool) -> bool {
    loop {
        if cancelled() { return false; }
        let mut p = libc::pollfd { fd, events, revents: 0 };
        // SAFETY: one valid pollfd for the duration of the call.
        let r = unsafe { libc::poll(&mut p, 1, POLL_SLICE_MS) };
        if r > 0 { return true; }
        if r < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted { return true; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;

    const REQS: u32 = 0x0020_0000;
    const COMPS: u32 = 0x0020_1000;
    const BUF: u32 = 0x0020_2000;
    const OUT: u32 = 0x0020_3000;

    fn put_request(l: &Loader, i: u32, words: [u32; 6]) {
        for (k, w) in words.iter().enumerate() {
            l.guest_write::<u32>(REQS + i * WRPIOREQ_SIZE + k as u32 * 4, *w).unwrap();
        }
    }

    fn completions(l: &Loader, n: u32) -> Vec<(u32, u32, u32)> {
        (0..n).map(|i| {
            let at = COMPS + i * WRPIOCOMPLETION_SIZE;
            (l.guest_read::<u32>(at).unwrap(), l.guest_read::<u32>(at + 4).unwrap(), l.guest_read::<u32>(at + 8).unwrap())
        }).collect()
    }

    /// ADR-0193 rule 1 (round three): a request on a file handle is
    /// resolved when submitted, so its handle number is given to no other
    /// file until the request is done, and a request whose file was closed
    /// fails rather than reading another.
    #[test]
    fn a_request_never_reads_another_file_than_its_own() {
        let l = Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("A.TXT"), b"first").unwrap();
        std::fs::write(dir.path().join("B.TXT"), b"second").unwrap();
        l.shared.drive_mgr.lock_or_recover().mount(2,
            Box::new(crate::loader::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let open = |name: &str| {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.open_file(name, crate::loader::vfs::OpenMode::ReadOnly, crate::loader::vfs::SharingMode::DenyNone,
                         crate::loader::vfs::OpenFlags::from_raw(0x01), crate::loader::vfs::FileAttribute::NORMAL).unwrap().0
        };
        let h = open("C:\\A.TXT");
        put_request(&l, 0, [WRPIO_READ, h, BUF, 16, WRPIO_POSITION as u32, 1]);
        let req = l.read_request(REQS, false).expect("a request");
        assert_eq!(l.dos_close(h), NO_ERROR);
        // The target held since submit keeps the number reserved (ADR-0168):
        // the other file gets another, and the request reads its own file.
        let again = open("C:\\B.TXT");
        assert_ne!(again, h, "the number stays reserved while the request holds it");
        // Its file closed, the request fails: it never reads the other one
        // (the backend's own handle ids are never given again).
        assert_eq!(l.io_read(&req, &|| false), Err(ERROR_INVALID_HANDLE), "not the other file");
        // A positioned read keeps a copy of the descriptor: it fails too.
        let h2 = open("C:\\A.TXT");
        put_request(&l, 0, [WRPIO_READ, h2, BUF, 4, 0, 2]);
        let at = l.read_request(REQS, false).expect("a positioned request");
        assert_eq!(l.dos_close(h2), NO_ERROR);
        assert_eq!(l.io_read(&at, &|| false), Err(ERROR_INVALID_HANDLE), "not after its close");
        drop(at);
        drop(req);
        assert_eq!(open("C:\\A.TXT"), h, "free again once the request let it go");
    }

    /// An anonymous pipe written and read through one queue: the read
    /// completes once the write gave it data, the event semaphore is
    /// posted, the buffer holds the bytes.
    /// ADR-0193 rule 1 for pipes (round four): a read submitted on a pipe
    /// keeps that pipe when its handle is closed and the number given to
    /// another pipe before a worker runs it; the other pipe's data never
    /// reaches it, its own does.
    #[test]
    fn a_pipe_request_keeps_its_pipe_when_the_number_is_reused() {
        let l = Loader::new_mock();
        assert_eq!(l.dos_create_pipe(OUT, OUT + 4, 4096), NO_ERROR);
        let (r1, w1) = (l.guest_read::<u32>(OUT).unwrap(), l.guest_read::<u32>(OUT + 4).unwrap());
        assert_eq!(l.wrp_io_open_queue(OUT + 12, 8, 0), NO_ERROR);
        let q = l.guest_read::<u32>(OUT + 12).unwrap();
        put_request(&l, 0, [WRPIO_READ, r1, BUF, 16, WRPIO_POSITION as u32, 1]);
        assert_eq!(l.wrp_io_submit(q, REQS, 1, OUT + 16), NO_ERROR);
        assert_eq!(l.dos_close(r1), NO_ERROR);
        // Another pipe, its read end most likely given the closed number.
        assert_eq!(l.dos_create_pipe(OUT + 32, OUT + 36, 4096), NO_ERROR);
        let w2 = l.guest_read::<u32>(OUT + 36).unwrap();
        l.guest_write_bytes(BUF + 0x100, b"other").unwrap();
        assert_eq!(l.dos_write(w2, BUF + 0x100, 5, OUT + 40), NO_ERROR);
        assert_eq!(l.wrp_io_wait(q, COMPS, 4, OUT + 20, 200), ERROR_TIMEOUT, "the other pipe's data reached it");
        l.guest_write_bytes(BUF + 0x100, b"own").unwrap();
        assert_eq!(l.dos_write(w1, BUF + 0x100, 3, OUT + 40), NO_ERROR);
        assert_eq!(l.wrp_io_wait(q, COMPS, 4, OUT + 20, 5000), NO_ERROR);
        assert_eq!(completions(&l, l.guest_read::<u32>(OUT + 20).unwrap()), [(1, NO_ERROR, 3)]);
        assert_eq!(l.guest_read_bytes(BUF, 3).unwrap(), b"own");
        assert_eq!(l.wrp_io_close_queue(q), NO_ERROR);
    }

    /// The queue's event semaphore closed by the program: completions
    /// still come, and nothing is posted to a semaphore the number no
    /// longer names (round four).
    #[test]
    fn a_closed_event_semaphore_is_not_posted() {
        let l = Loader::new_mock();
        assert_eq!(l.dos_create_pipe(OUT, OUT + 4, 4096), NO_ERROR);
        let w = l.guest_read::<u32>(OUT + 4).unwrap();
        assert_eq!(l.dos_create_event_sem(0, OUT + 8, 0, 0), NO_ERROR);
        let hev = l.guest_read::<u32>(OUT + 8).unwrap();
        assert_eq!(l.wrp_io_open_queue(OUT + 12, 8, hev), NO_ERROR);
        let q = l.guest_read::<u32>(OUT + 12).unwrap();
        assert_eq!(l.dos_close_event_sem(hev), NO_ERROR);
        l.guest_write_bytes(BUF, b"x").unwrap();
        put_request(&l, 0, [WRPIO_WRITE, w, BUF, 1, WRPIO_POSITION as u32, 2]);
        assert_eq!(l.wrp_io_submit(q, REQS, 1, OUT + 16), NO_ERROR);
        assert_eq!(l.wrp_io_wait(q, COMPS, 4, OUT + 20, 5000), NO_ERROR);
        assert_eq!(completions(&l, l.guest_read::<u32>(OUT + 20).unwrap()), [(2, NO_ERROR, 1)]);
        assert_eq!(l.dos_query_event_sem(hev, OUT + 24), ERROR_INVALID_HANDLE);
        assert_eq!(l.wrp_io_close_queue(q), NO_ERROR);
    }

    #[test]
    fn a_pipe_read_completes_after_its_write() {
        let l = Loader::new_mock();
        let (hr, hw) = (OUT, OUT + 4);
        assert_eq!(l.dos_create_pipe(hr, hw, 4096), NO_ERROR);
        let (r, w) = (l.guest_read::<u32>(hr).unwrap(), l.guest_read::<u32>(hw).unwrap());
        assert_eq!(l.dos_create_event_sem(0, OUT + 8, 0, 0), NO_ERROR);
        let hev = l.guest_read::<u32>(OUT + 8).unwrap();
        assert_eq!(l.wrp_io_open_queue(OUT + 12, 8, hev), NO_ERROR);
        let q = l.guest_read::<u32>(OUT + 12).unwrap();
        l.guest_write_bytes(BUF + 0x100, b"hello").unwrap();
        put_request(&l, 0, [WRPIO_READ, r, BUF, 16, WRPIO_POSITION as u32, 7]);
        assert_eq!(l.wrp_io_submit(q, REQS, 1, OUT + 16), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(OUT + 16), Some(1));
        // Nothing yet: the pipe is empty.
        assert_eq!(l.wrp_io_wait(q, COMPS, 4, OUT + 20, 0), ERROR_TIMEOUT);
        put_request(&l, 0, [WRPIO_WRITE, w, BUF + 0x100, 5, WRPIO_POSITION as u32, 8]);
        assert_eq!(l.wrp_io_submit(q, REQS, 1, OUT + 16), NO_ERROR);
        let mut got = Vec::new();
        while got.len() < 2 {
            assert_eq!(l.wrp_io_wait(q, COMPS, 4, OUT + 20, 5000), NO_ERROR);
            let n = l.guest_read::<u32>(OUT + 20).unwrap();
            got.extend(completions(&l, n));
        }
        got.sort();
        assert_eq!(got, [(7, NO_ERROR, 5), (8, NO_ERROR, 5)]);
        assert_eq!(l.guest_read_bytes(BUF, 5).unwrap(), b"hello");
        assert_eq!(l.dos_query_event_sem(hev, OUT + 24), NO_ERROR);
        assert!(l.guest_read::<u32>(OUT + 24).unwrap() >= 1, "posted");
        assert_eq!(l.wrp_io_close_queue(q), NO_ERROR);
        assert_eq!(l.wrp_io_close_queue(q), ERROR_INVALID_HANDLE);
    }

    fn put_request2(l: &Loader, i: u32, words: [u32; 8]) {
        for (k, w) in words.iter().enumerate() {
            l.guest_write::<u32>(REQS + i * WRPIOREQ2_SIZE + k as u32 * 4, *w).unwrap();
        }
    }

    /// WrpIoSubmit2 (ADR-0185 addendum): a wide record with no upper half
    /// is a request as before; a 32-bit program has no upper half, and
    /// the reserved word is 0. A WE program's buffer in its reservation
    /// area: a write's data taken from there, a read's written there
    /// across a page boundary; a read into memory not committed, or at an
    /// address that is no memory of the program's, is refused.
    #[test]
    fn wide_requests_reach_buffers_past_4_gb() {
        const RW: u32 = PAG_READ | PAG_WRITE;
        let pipe_and_queue = |l: &Loader| {
            assert_eq!(l.dos_create_pipe(OUT, OUT + 4, 4096), NO_ERROR);
            assert_eq!(l.wrp_io_open_queue(OUT + 12, 8, 0), NO_ERROR);
            (l.guest_read::<u32>(OUT).unwrap(), l.guest_read::<u32>(OUT + 4).unwrap(), l.guest_read::<u32>(OUT + 12).unwrap())
        };
        let collect = |l: &Loader, q: u32, want: usize| {
            let mut got = Vec::new();
            while got.len() < want {
                assert_eq!(l.wrp_io_wait(q, COMPS, 4, OUT + 20, 5000), NO_ERROR);
                got.extend(completions(l, l.guest_read::<u32>(OUT + 20).unwrap()));
            }
            got.sort();
            got
        };
        let pos = WRPIO_POSITION as u32;
        // A 32-bit program.
        let l = Loader::new_mock();
        let (r, w, q) = pipe_and_queue(&l);
        l.guest_write_bytes(BUF + 0x100, b"wide").unwrap();
        put_request2(&l, 0, [WRPIO_WRITE, w, BUF + 0x100, 4, pos, 1, 0, 0]);
        put_request2(&l, 1, [WRPIO_READ, r, BUF, 16, pos, 2, 0, 0]);
        assert_eq!(l.wrp_io_submit2(q, REQS, 2, OUT + 16), NO_ERROR);
        assert_eq!(collect(&l, q, 2), [(1, NO_ERROR, 4), (2, NO_ERROR, 4)]);
        assert_eq!(l.guest_read_bytes(BUF, 4).unwrap(), b"wide");
        put_request2(&l, 0, [WRPIO_READ, r, BUF, 16, pos, 3, 1, 0]);
        assert_eq!(l.wrp_io_submit2(q, REQS, 1, OUT + 16), ERROR_INVALID_PARAMETER, "no upper half in a 32-bit program");
        put_request2(&l, 0, [WRPIO_READ, r, BUF, 16, pos, 3, 0, 1]);
        assert_eq!(l.wrp_io_submit2(q, REQS, 1, OUT + 16), ERROR_INVALID_PARAMETER, "the reserved word");
        assert_eq!(l.wrp_io_close_queue(q), NO_ERROR);
        // A WE program with memory in its reservation area.
        let l = Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | RW, |v| { va = v; true }), NO_ERROR);
        let mut reserved = 0u64;
        assert_eq!(l.ext_alloc_mem(0x4000, RW, |v| { reserved = v; true }), NO_ERROR);
        let (r, w, q) = pipe_and_queue(&l);
        let halves = |v: u64| (v as u32, (v >> 32) as u32);
        l.we_write_bytes(va + 0x100, b"from the area").unwrap();
        let (from, to) = (halves(va + 0x100), halves(va + 0x1FFA));
        put_request2(&l, 0, [WRPIO_WRITE, w, from.0, 13, pos, 1, from.1, 0]);
        put_request2(&l, 1, [WRPIO_READ, r, to.0, 32, pos, 2, to.1, 0]);
        assert_eq!(l.wrp_io_submit2(q, REQS, 2, OUT + 16), NO_ERROR);
        assert_eq!(collect(&l, q, 2), [(1, NO_ERROR, 13), (2, NO_ERROR, 13)]);
        assert_eq!(l.we_read_bytes(va + 0x1FFA, 13).unwrap(), b"from the area", "across two pages");
        let no = halves(reserved);
        put_request2(&l, 0, [WRPIO_READ, r, no.0, 16, pos, 3, no.1, 0]);
        assert_eq!(l.wrp_io_submit2(q, REQS, 1, OUT + 16), ERROR_INVALID_PARAMETER, "not committed");
        put_request2(&l, 0, [WRPIO_WRITE, w, no.0, 16, pos, 3, no.1, 0]);
        assert_eq!(l.wrp_io_submit2(q, REQS, 1, OUT + 16), ERROR_INVALID_PARAMETER);
        let end = halves(va + 0x3FF8);
        put_request2(&l, 0, [WRPIO_READ, r, end.0, 16, pos, 3, end.1, 0]);
        assert_eq!(l.wrp_io_submit2(q, REQS, 1, OUT + 16), ERROR_INVALID_PARAMETER, "past its block's end");
        put_request2(&l, 0, [WRPIO_READ, r, 0, 16, pos, 3, 0x7000, 0]);
        assert_eq!(l.wrp_io_submit2(q, REQS, 1, OUT + 16), ERROR_INVALID_PARAMETER, "no memory of the program's");
        // Round twenty-one (ADR-0213 stage 4): a request's check of its
        // buffer agrees with the native calls' (`output_ok_at`), which
        // every other call's output goes through, on committed, reserved,
        // guard and read-only pages, across their bounds and past the area.
        let off = l.ext_offset(va).expect("in the area");
        assert_eq!(l.ext_set_mem(off + 0x2000, 0x1000, PAG_READ), NO_ERROR, "a read-only page");
        assert_eq!(l.ext_set_mem(off + 0x3000, 0x1000, RW | crate::loader::constants::PAG_GUARD), NO_ERROR, "a guard page");
        let wide = crate::loader::guest_ptr::GuestPtr::wide;
        for (at, len) in [(va, 1), (va, 0x2000), (va + 0x1FFF, 2), (va + 0x2000, 1), (va + 0x2FF0, 0x20), (va + 0x3000, 8),
                          (va + 0x3FF8, 16), (reserved, 4), (0x7000_0000_0000, 4), (u64::MAX - 3, 4)] {
            assert_eq!(l.area_writable(at, len), l.output_ok_at(wide(at), len), "{:#x}, {len} bytes", at - va.min(at));
        }
        assert!(l.area_writable(va, 0x2000) && !l.area_writable(va + 0x1FFF, 2));
        assert_eq!(l.wrp_io_close_queue(q), NO_ERROR);
    }

    /// Requests are checked when submitted: an unknown operation, a buffer
    /// the program may not write, an offset on a socket; the queue's depth
    /// and the number of queues are bounded.
    #[test]
    fn requests_and_queues_are_checked() {
        let l = Loader::new_mock();
        assert_eq!(l.wrp_io_open_queue(OUT, 0, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_io_open_queue(OUT, MAX_QUEUE_DEPTH + 1, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_io_open_queue(OUT, 1, 0xDEAD), ERROR_INVALID_HANDLE);
        assert_eq!(l.wrp_io_open_queue(OUT, 1, 0), NO_ERROR);
        let q = l.guest_read::<u32>(OUT).unwrap();
        put_request(&l, 0, [9, 1, BUF, 4, WRPIO_POSITION as u32, 0]);
        assert_eq!(l.wrp_io_submit(q, REQS, 1, OUT + 4), ERROR_INVALID_PARAMETER);
        assert_eq!(l.guest_read::<u32>(OUT + 4), Some(0));
        put_request(&l, 0, [WRPIO_READ, 1, TLM_PAGE, 4, WRPIO_POSITION as u32, 0]);
        assert_eq!(l.wrp_io_submit(q, REQS, 1, OUT + 4), ERROR_INVALID_PARAMETER, "the thread-local page");
        put_request(&l, 0, [WRPIO_READ, 1, MAGIC_API_BASE as u32, 4, WRPIO_POSITION as u32, 0]);
        assert_eq!(l.wrp_io_submit(q, REQS, 1, OUT + 4), ERROR_INVALID_PARAMETER, "read-only thunks");
        put_request(&l, 0, [WRPIO_RECV, 1, BUF, 4, 0, 0]);
        assert_eq!(l.wrp_io_submit(q, REQS, 1, OUT + 4), ERROR_INVALID_PARAMETER, "an offset on a socket");
        // A depth of 1: the second request waits outside.
        put_request(&l, 0, [WRPIO_READ, 0xBAD, BUF, 4, WRPIO_POSITION as u32, 1]);
        put_request(&l, 1, [WRPIO_READ, 0xBAD, BUF, 4, WRPIO_POSITION as u32, 2]);
        assert_eq!(l.wrp_io_submit(q, REQS, 2, OUT + 4), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(OUT + 4), Some(1));
        assert_eq!(l.wrp_io_wait(q, COMPS, 1, OUT + 8, 5000), NO_ERROR);
        assert_eq!(completions(&l, 1), [(1, ERROR_INVALID_HANDLE, 0)], "a handle that is not open");
        for _ in 1..MAX_QUEUES { assert_eq!(l.wrp_io_open_queue(OUT, 1, 0), NO_ERROR); }
        assert_eq!(l.wrp_io_open_queue(OUT, 1, 0), ERROR_TOO_MANY_HANDLES);
        assert_eq!(l.wrp_io_wait(0xBAD, COMPS, 1, OUT + 8, 0), ERROR_INVALID_HANDLE);
    }

    /// Closing a queue ends a read waiting on an empty pipe.
    #[test]
    fn closing_a_queue_cancels_what_is_in_flight() {
        let l = Loader::new_mock();
        assert_eq!(l.dos_create_pipe(OUT, OUT + 4, 4096), NO_ERROR);
        let r = l.guest_read::<u32>(OUT).unwrap();
        assert_eq!(l.wrp_io_open_queue(OUT + 8, 4, 0), NO_ERROR);
        let q = l.guest_read::<u32>(OUT + 8).unwrap();
        put_request(&l, 0, [WRPIO_READ, r, BUF, 16, WRPIO_POSITION as u32, 1]);
        assert_eq!(l.wrp_io_submit(q, REQS, 1, OUT + 12), NO_ERROR);
        let queue = l.io_queue(q).unwrap();
        assert_eq!(l.wrp_io_close_queue(q), NO_ERROR);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while queue.state.lock_or_recover().in_flight > 0 {
            assert!(std::time::Instant::now() < deadline, "the read did not stop");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(queue.state.lock_or_recover().done.is_empty(), "its completion dropped");
    }

    /// A wait on a queue another thread closes ends (`ERROR_INVALID_HANDLE`)
    /// rather than waiting on for good (code review 2026-12-11).
    #[test]
    fn closing_a_queue_ends_a_wait_on_it() {
        let l = std::sync::Arc::new(Loader::new_mock());
        assert_eq!(l.wrp_io_open_queue(OUT, 4, 0), NO_ERROR);
        let q = l.guest_read::<u32>(OUT).unwrap();
        let waiter = {
            let l = std::sync::Arc::clone(&l);
            std::thread::spawn(move || l.wrp_io_wait(q, COMPS, 1, OUT + 4, u32::MAX))
        };
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(l.wrp_io_close_queue(q), NO_ERROR);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !waiter.is_finished() {
            assert!(std::time::Instant::now() < deadline, "the wait did not end");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(waiter.join().unwrap(), ERROR_INVALID_HANDLE);
    }

    /// A write to a full pipe nobody reads waits without blocking a worker:
    /// closing the queue ends it, its data given back to the process's
    /// budget; a submission past the budget is refused
    /// (`ERROR_NOT_ENOUGH_MEMORY`), the requests before it taken.
    #[test]
    fn writes_are_bounded_and_a_full_pipe_does_not_hold_a_worker() {
        let l = Loader::new_mock();
        assert_eq!(l.dos_create_pipe(OUT, OUT + 4, 4096), NO_ERROR);
        let w = l.guest_read::<u32>(OUT + 4).unwrap();
        assert_eq!(l.wrp_io_open_queue(OUT + 8, 8, 0), NO_ERROR);
        let q = l.guest_read::<u32>(OUT + 8).unwrap();
        // 1 MB to a pipe of 64 KB that nobody reads.
        const BIG: u32 = 1024 * 1024;
        put_request(&l, 0, [WRPIO_WRITE, w, BUF, BIG, WRPIO_POSITION as u32, 1]);
        assert_eq!(l.wrp_io_submit(q, REQS, 1, OUT + 12), NO_ERROR);
        let queue = l.io_queue(q).unwrap();
        assert_eq!(l.shared.io_pool.state.lock_or_recover().held, BIG as usize);
        assert_eq!(l.wrp_io_close_queue(q), NO_ERROR);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while queue.state.lock_or_recover().in_flight > 0 {
            assert!(std::time::Instant::now() < deadline, "the write held its worker");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(l.shared.io_pool.state.lock_or_recover().held, 0, "its bytes given back");
        // The budget: what is held now counts against the next submission.
        l.shared.io_pool.state.lock_or_recover().held = MAX_HELD_BYTES - 16;
        assert_eq!(l.wrp_io_open_queue(OUT + 8, 8, 0), NO_ERROR);
        let q = l.guest_read::<u32>(OUT + 8).unwrap();
        // The second is past the budget whether or not the first has
        // completed meanwhile (a pipe the cancelled write left empty takes
        // it at once, under load).
        put_request(&l, 0, [WRPIO_WRITE, w, BUF, 16, WRPIO_POSITION as u32, 2]);
        put_request(&l, 1, [WRPIO_WRITE, w, BUF, 32, WRPIO_POSITION as u32, 3]);
        assert_eq!(l.wrp_io_submit(q, REQS, 2, OUT + 12), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(l.guest_read::<u32>(OUT + 12), Some(1), "the first one taken");
    }
}
