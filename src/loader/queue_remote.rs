// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Queues between processes (ADR-0172): `DosOpenQueue` of a queue another
//! process of the session created, and `DosWriteQueue` / `DosQueryQueue`
//! through it.
//!
//! - **Names.** A process that creates a named queue records it in the
//!   session table `queues` (lines `<host pid> <start time> <OS/2 pid>
//!   <name>`, beside the session records, ADR-0090); a name a live process
//!   holds is `ERROR_QUE_DUPLICATE` for the others. `DosOpenQueue` finds a
//!   name there when the process has no queue of that name itself.
//! - **The owner's socket.** The first named queue starts a listener on
//!   `queue-<host pid>.sock` in the session's pipe directory. A writer
//!   connects, checks that the socket's peer is the recorded owner
//!   (`SO_PEERCRED`), and sends records; the owner learns the writer's host
//!   process the same way and gives `REQUESTDATA.pid` its OS/2 id from the
//!   session records, so a writer cannot pass for another process.
//! - **What travels.** Only an element's record (event code, address,
//!   length, priority): its data is the writer's memory, given to the owner
//!   as OS/2 programs do (`DosGiveSharedMem`, the session's shared arena,
//!   ADR-0049, at the same address in every process).
//! - **Owner only.** `DosReadQueue`, `DosPeekQueue` and `DosPurgeQueue` on
//!   an opened queue are `ERROR_QUE_PROC_NOT_OWNED`, as the Control Program
//!   Reference has them.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::constants::*;
use super::ipc::{QueueEntry, MAX_QUEUE_ITEMS};
use super::mutex_ext::MutexExt;
use super::session_threads::Identity;
use super::SharedState;

/// The session table of named queues.
pub const QUEUE_TABLE: &str = "queues";
/// Most queues the table names.
pub const MAX_TABLE_QUEUES: usize = 1024;
/// The table's largest size (a name is at most `MAX_QUEUE_NAME` bytes).
const MAX_TABLE_BYTES: usize = MAX_TABLE_QUEUES * (MAX_QUEUE_NAME + 48);
/// The longest queue name (Warpine's bound; OS/2 names are paths).
pub const MAX_QUEUE_NAME: usize = 260;
/// Most writers one owner serves at once.
const MAX_WRITERS: usize = 64;
/// How long a writer waits for the owner's answer.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// A request's kind.
const OP_WRITE: u8 = 1;
const OP_QUERY: u8 = 2;
/// A request's fixed part: op, event, length, address, priority, name length.
const REQUEST_HEAD: usize = 1 + 4 * 4 + 2;

/// A named queue in the session table: its owner's host process and OS/2
/// id, and its name (canonical: upper case).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub owner: Identity,
    pub os2pid: u32,
    pub name: String,
}

/// The entries of a queue table (malformed lines skipped; at most
/// `MAX_TABLE_QUEUES`): it is a file other processes write.
pub fn parse_table(bytes: &[u8]) -> Vec<Named> {
    String::from_utf8_lossy(bytes).lines().filter_map(|l| {
        let mut f = l.splitn(4, ' ');
        let pid = f.next()?.parse().ok()?;
        let start = f.next()?.parse().ok()?;
        let os2pid = f.next()?.parse().ok()?;
        let name = f.next()?;
        valid_name(name).then(|| Named { owner: Identity { pid, start }, os2pid, name: name.to_string() })
    }).take(MAX_TABLE_QUEUES).collect()
}

/// The table holding `entries`.
pub fn format_table(entries: &[Named]) -> Vec<u8> {
    entries.iter().map(|e| format!("{} {} {} {}\n", e.owner.pid, e.owner.start, e.os2pid, e.name))
        .collect::<String>().into_bytes()
}

/// Whether `name` can be recorded: a queue name, one line, not too long.
fn valid_name(name: &str) -> bool {
    name.starts_with(QUEUE_NAME_PREFIX) && name.len() > QUEUE_NAME_PREFIX.len() && name.len() <= MAX_QUEUE_NAME
        && !name.contains(['\n', '\r'])
}

/// The owner's socket in the session's pipe directory `dir`.
pub fn socket_path(dir: &Path, host_pid: u32) -> PathBuf {
    dir.join(format!("queue-{host_pid}.sock"))
}

/// The host process at the other end of `sock`.
fn peer_pid(sock: &UnixStream) -> Option<u32> {
    let mut cred: libc::ucred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most `len` bytes into `cred`, owned here.
    let r = unsafe {
        libc::getsockopt(sock.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED,
                         &mut cred as *mut libc::ucred as *mut libc::c_void, &mut len)
    };
    (r == 0 && cred.pid > 0).then_some(cred.pid as u32)
}

/// A request: what a writer asks of an owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub op: u8,
    pub event: u32,
    pub len: u32,
    pub addr: u32,
    pub priority: u32,
    pub name: String,
}

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = vec![self.op];
        for v in [self.event, self.len, self.addr, self.priority] { b.extend_from_slice(&v.to_le_bytes()); }
        b.extend_from_slice(&(self.name.len() as u16).to_le_bytes());
        b.extend_from_slice(self.name.as_bytes());
        b
    }

    /// A request read from a writer (checked: it is the other process's).
    pub fn decode(b: &[u8]) -> Option<Request> {
        if b.len() < REQUEST_HEAD { return None; }
        let word = |i: usize| u32::from_le_bytes(b[1 + 4 * i..5 + 4 * i].try_into().unwrap());
        let n = u16::from_le_bytes([b[17], b[18]]) as usize;
        if b.len() != REQUEST_HEAD + n || n > MAX_QUEUE_NAME { return None; }
        let name = std::str::from_utf8(&b[REQUEST_HEAD..]).ok()?.to_string();
        if ![OP_WRITE, OP_QUERY].contains(&b[0]) || !valid_name(&name) { return None; }
        Some(Request { op: b[0], event: word(0), len: word(1), addr: word(2), priority: word(3), name })
    }
}

/// Send one frame (its length first) on `s`.
fn send_frame(s: &mut UnixStream, data: &[u8]) -> std::io::Result<()> {
    s.write_all(&(data.len() as u16).to_le_bytes())?;
    s.write_all(data)
}

/// Read one frame of at most `max` bytes from `s`.
fn recv_frame(s: &mut UnixStream, max: usize) -> std::io::Result<Vec<u8>> {
    let mut len = [0u8; 2];
    s.read_exact(&mut len)?;
    let n = u16::from_le_bytes(len) as usize;
    if n > max { return Err(std::io::Error::other("frame too long")); }
    let mut b = vec![0u8; n];
    s.read_exact(&mut b)?;
    Ok(b)
}

/// A queue of another process, opened here: where its owner listens.
#[derive(Debug)]
pub struct RemoteQueue {
    pub named: Named,
    socket: PathBuf,
    conn: Mutex<Option<UnixStream>>,
}

impl RemoteQueue {
    pub fn new(named: Named, socket: PathBuf) -> RemoteQueue {
        RemoteQueue { named, socket, conn: Mutex::new(None) }
    }

    /// A connection to the owner, checked to be the recorded process.
    fn connect(&self) -> Result<UnixStream, u32> {
        let s = UnixStream::connect(&self.socket).map_err(|_| ERROR_QUE_INVALID_HANDLE)?;
        if peer_pid(&s) != Some(self.named.owner.pid) {
            log::warn!("SECURITY: the socket of queue {} is not its owner's", self.named.name);
            return Err(ERROR_QUE_INVALID_HANDLE);
        }
        let _ = s.set_read_timeout(Some(REPLY_TIMEOUT));
        Ok(s)
    }

    /// Ask the owner `req`: its return code and value. A connection that
    /// broke is made again once.
    pub fn ask(&self, req: &Request) -> Result<(u32, u32), u32> {
        let mut conn = self.conn.lock_or_recover();
        for _ in 0..2 {
            let mut s = match conn.take() { Some(s) => s, None => self.connect()? };
            let reply = send_frame(&mut s, &req.encode()).and_then(|()| recv_frame(&mut s, 8));
            if let Ok(r) = reply && r.len() == 8 {
                *conn = Some(s);
                return Ok((u32::from_le_bytes(r[..4].try_into().unwrap()),
                           u32::from_le_bytes(r[4..].try_into().unwrap())));
            }
        }
        Err(ERROR_QUE_INVALID_HANDLE)
    }
}

/// Put `entry` into the local queue `name`'s elements, under the limits a
/// local write has: `ERROR_QUE_NO_MEMORY` when it is full,
/// `ERROR_QUE_INVALID_PRIORITY` above 15 in a priority queue.
pub fn insert_into(shared: &SharedState, name: &str, mut entry: QueueEntry) -> u32 {
    let Some(q) = ({
        let qm = shared.queue_mgr.lock_or_recover();
        qm.find_by_name(name).and_then(|h| qm.get(h))
    }) else { return ERROR_QUE_NAME_NOT_EXIST };
    let mut q = q.lock_or_recover();
    if q.items.len() >= MAX_QUEUE_ITEMS { return ERROR_QUE_NO_MEMORY; }
    if q.attr & 0x3 == QUE_PRIORITY && entry.priority > 15 { return ERROR_QUE_INVALID_PRIORITY; }
    entry.id = q.next_id;
    q.next_id = q.next_id.wrapping_add(1).max(1);
    q.insert(entry);
    q.cond.notify_one();
    NO_ERROR
}

/// Answer one writer on `s` until it goes: its records go into this
/// process's queues with its OS/2 id as `REQUESTDATA.pid`.
fn serve_writer(shared: Arc<SharedState>, mut s: UnixStream) {
    let writer = peer_pid(&s).and_then(|pid| {
        let slots = shared.thread_slots.lock_or_recover();
        slots.session()?.tables().ok()?.os2_of_host(pid).ok().flatten()
    });
    while let Ok(frame) = recv_frame(&mut s, REQUEST_HEAD + MAX_QUEUE_NAME) {
        let (rc, value) = match (Request::decode(&frame), writer) {
            (None, _) => break,
            // A process outside the session's records: no element.
            (Some(_), None) => (ERROR_ACCESS_DENIED, 0),
            (Some(r), Some(pid)) if r.op == OP_WRITE => {
                let entry = QueueEntry { addr: r.addr, len: r.len, event: r.event, priority: r.priority, id: 0, pid };
                (insert_into(&shared, &r.name, entry), 0)
            }
            (Some(r), Some(_)) => {
                let qm = shared.queue_mgr.lock_or_recover();
                match qm.find_by_name(&r.name).and_then(|h| qm.get(h)) {
                    Some(q) => (NO_ERROR, q.lock_or_recover().items.len() as u32),
                    None => (ERROR_QUE_NAME_NOT_EXIST, 0),
                }
            }
        };
        let mut reply = rc.to_le_bytes().to_vec();
        reply.extend_from_slice(&value.to_le_bytes());
        if send_frame(&mut s, &reply).is_err() { break; }
    }
}

/// Start this process's queue listener at `path` (once): a thread taking
/// writers, each served on a thread of its own (at most `MAX_WRITERS`).
pub fn start_listener(shared: &Arc<SharedState>, path: PathBuf) -> std::io::Result<()> {
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    let shared = Arc::clone(shared);
    let serving = Arc::new(AtomicUsize::new(0));
    std::thread::Builder::new().name("os2-queues".into()).spawn(move || {
        for s in listener.incoming().flatten() {
            if serving.load(Ordering::Acquire) >= MAX_WRITERS { continue; }
            serving.fetch_add(1, Ordering::AcqRel);
            let (shared, count) = (Arc::clone(&shared), Arc::clone(&serving));
            let started = std::thread::Builder::new().name("os2-queue-writer".into()).spawn(move || {
                serve_writer(shared, s);
                count.fetch_sub(1, Ordering::AcqRel);
            });
            if started.is_err() { serving.fetch_sub(1, Ordering::AcqRel); }
        }
    })?;
    Ok(())
}

impl super::Loader {
    /// Record queue `name` (canonical) as this process's in the session's
    /// table and start the listener; `ERROR_QUE_DUPLICATE` when a live
    /// other process holds the name. Nothing without a shared session
    /// directory (the queue is then the process's alone, as before).
    pub(crate) fn register_queue(&self, name: &str) -> Result<(), u32> {
        if !valid_name(name) { return Ok(()); }
        let Some(dir) = self.shared.npipes.lock_or_recover().session_dir() else { return Ok(()) };
        {
            let slots = self.shared.thread_slots.lock_or_recover();
            let Some(session) = slots.session() else { return Ok(()) };
            let Ok(t) = session.tables() else { return Ok(()) };
            let me = t.me();
            let mut entries: Vec<Named> = t.read(QUEUE_TABLE, MAX_TABLE_BYTES).ok().flatten()
                .map(|b| parse_table(&b)).unwrap_or_default().into_iter()
                .filter(|e| t.is_alive(e.owner)).collect();
            if entries.iter().any(|e| e.name.eq_ignore_ascii_case(name) && e.owner != me) {
                return Err(ERROR_QUE_DUPLICATE);
            }
            if entries.len() >= MAX_TABLE_QUEUES { entries.remove(0); }
            entries.push(Named { owner: me, os2pid: session.os2pid(), name: name.to_string() });
            if let Err(e) = t.write(QUEUE_TABLE, &format_table(&entries)) {
                log::debug!("queue {name} not recorded for other processes: {e}");
                return Ok(());
            }
        }
        let mut qm = self.shared.queue_mgr.lock_or_recover();
        if !qm.listening {
            match start_listener(&self.shared, socket_path(&dir, std::process::id())) {
                Ok(()) => qm.listening = true,
                Err(e) => log::debug!("no queue listener: {e}"),
            }
        }
        Ok(())
    }

    /// Take queue `name` (this process's, closed) out of the session's
    /// table.
    pub(crate) fn unregister_queue(&self, name: &str) {
        let slots = self.shared.thread_slots.lock_or_recover();
        let Some(t) = slots.session().and_then(|s| s.tables().ok()) else { return };
        let me = t.me();
        let entries: Vec<Named> = t.read(QUEUE_TABLE, MAX_TABLE_BYTES).ok().flatten()
            .map(|b| parse_table(&b)).unwrap_or_default().into_iter()
            .filter(|e| t.is_alive(e.owner) && !(e.owner == me && e.name.eq_ignore_ascii_case(name))).collect();
        let _ = t.write(QUEUE_TABLE, &format_table(&entries));
    }

    /// Queue `name` of another live process of the session, opened through
    /// its owner's socket; `None` when there is none.
    pub(crate) fn find_remote_queue(&self, name: &str) -> Option<RemoteQueue> {
        let dir = self.shared.npipes.lock_or_recover().session_dir()?;
        let slots = self.shared.thread_slots.lock_or_recover();
        let t = slots.session()?.tables().ok()?;
        let me = t.me();
        let named = parse_table(&t.read(QUEUE_TABLE, MAX_TABLE_BYTES).ok()??).into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(name) && e.owner != me && t.is_alive(e.owner))?;
        let socket = socket_path(&dir, named.owner.pid);
        Some(RemoteQueue::new(named, socket))
    }
}

/// Ask another process's queue `q` to take an element: the owner's code.
pub fn write_remote(q: &RemoteQueue, event: u32, len: u32, addr: u32, priority: u32) -> u32 {
    let req = Request { op: OP_WRITE, event, len, addr, priority, name: q.named.name.clone() };
    q.ask(&req).map_or_else(|e| e, |(rc, _)| rc)
}

/// How many elements another process's queue `q` holds.
pub fn query_remote(q: &RemoteQueue) -> Result<u32, u32> {
    let req = Request { op: OP_QUERY, event: 0, len: 0, addr: 0, priority: 0, name: q.named.name.clone() };
    match q.ask(&req)? {
        (NO_ERROR, n) => Ok(n),
        (rc, _) => Err(rc),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_reads_what_it_writes_and_skips_the_rest() {
        let e = vec![Named { owner: Identity { pid: 1, start: 2 }, os2pid: 3, name: "\\QUEUES\\A B".into() }];
        assert_eq!(parse_table(&format_table(&e)), e);
        assert!(parse_table(b"1 2 3 NOPREFIX\n1 2 x \\QUEUES\\A\n1 2 3\n").is_empty());
    }

    #[test]
    fn requests_travel_whole_and_bad_ones_are_refused() {
        let r = Request { op: OP_WRITE, event: 7, len: 12, addr: 0x0E00_1000, priority: 3, name: "\\QUEUES\\Q".into() };
        assert_eq!(Request::decode(&r.encode()), Some(r.clone()));
        let mut long = r.encode();
        long.push(0);
        assert_eq!(Request::decode(&long), None, "a length that does not match");
        let mut bad = r.encode();
        bad[0] = 9;
        assert_eq!(Request::decode(&bad), None, "an unknown op");
        assert_eq!(Request::decode(&Request { name: "X".into(), ..r }.encode()), None, "not a queue name");
    }

    /// An owner's listener takes a writer's record into its queue with the
    /// writer's OS/2 id, answers a count, and the writer refuses a socket
    /// whose peer is not the recorded owner.
    #[test]
    fn a_writer_reaches_the_owners_queue_through_its_socket() {
        use super::super::session_threads::{proc_start_time, SessionDir, ThreadSession, ThreadSlots};
        let dir = tempfile::tempdir().unwrap();
        let l = super::super::Loader::new_mock();
        let me = Identity { pid: std::process::id(), start: proc_start_time(std::process::id()).unwrap() };
        let mut s = ThreadSession::new(SessionDir::at(dir.path().join("s")), 64, me, Arc::new(proc_start_time))
            .with_os2pid(42);
        s.join(None).unwrap();
        *l.shared.thread_slots.lock_or_recover() = ThreadSlots::Session(Box::new(s));
        l.shared.queue_mgr.lock_or_recover().create_named("\\QUEUES\\T", QUE_FIFO).unwrap();
        let path = socket_path(dir.path(), me.pid);
        start_listener(&l.shared, path.clone()).unwrap();
        let named = Named { owner: me, os2pid: 42, name: "\\QUEUES\\T".into() };
        let remote = RemoteQueue::new(named.clone(), path.clone());
        let write = Request { op: OP_WRITE, event: 5, len: 9, addr: 0x1234, priority: 0, name: named.name.clone() };
        assert_eq!(remote.ask(&write), Ok((NO_ERROR, 0)));
        assert_eq!(remote.ask(&Request { op: OP_QUERY, ..write.clone() }), Ok((NO_ERROR, 1)));
        let qm = l.shared.queue_mgr.lock_or_recover();
        let q = qm.get(qm.find_by_name("\\QUEUES\\T").unwrap()).unwrap();
        let e = q.lock_or_recover().items[0].clone();
        assert_eq!((e.event, e.len, e.addr, e.pid), (5, 9, 0x1234, 42), "REQUESTDATA.pid: the writer's OS/2 id");
        drop(qm);
        assert_eq!(remote.ask(&Request { name: "\\QUEUES\\NONE".into(), ..write.clone() }), Ok((ERROR_QUE_NAME_NOT_EXIST, 0)));
        // A socket whose peer is another process: refused by the writer.
        let impostor = RemoteQueue::new(Named { owner: Identity { pid: 1, start: 0 }, ..named }, path);
        assert_eq!(impostor.ask(&write), Err(ERROR_QUE_INVALID_HANDLE));
    }
}
