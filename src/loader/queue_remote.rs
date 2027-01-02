// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Queues between processes (ADR-0172): `DosOpenQueue` of a queue another
//! process of the session created, and `DosWriteQueue` / `DosQueryQueue`
//! through it.
//!
//! - **Names.** A process that creates a named queue records it in the
//!   session table `queues` (lines `<host pid> <start time> <OS/2 pid>
//!   <package> <serial> <name>`, beside the session records, ADR-0090); a name a
//!   live process holds is `ERROR_QUE_DUPLICATE` for the others. A full
//!   table (`MAX_TABLE_QUEUES` lines, `MAX_TABLE_BYTES`), a process holding
//!   `MAX_QUEUES_PER_OWNER` names already, or a package's processes
//!   `MAX_QUEUES_PER_PACKAGE`, is `ERROR_QUE_NO_MEMORY`: a live process's
//!   name is never pushed out (code review 2026-12-08: a package could
//!   evict a server's name and take it), and a table that cannot be read
//!   takes no new name rather than being written over as empty.
//!   `DosOpenQueue` finds a name there when the process has no queue of
//!   that name itself.
//! - **Packages.** A package's process (and what it starts) opens only
//!   queues of its own package's processes, as its messages reach no other
//!   program's windows (`DesktopLink::confine`): `<package>` is its ID, `-`
//!   outside packages. The writer checks it (`may_reach`), and an owner
//!   outside packages also refuses a writer in another mount namespace,
//!   which is a package's (`owner_serves`).
//! - **The owner's socket.** The first named queue starts a listener on
//!   `queue-<host pid>.sock` in the session's pipe directory. A writer
//!   connects, checks that the socket's peer is the recorded owner
//!   (`SO_PEERCRED`), and sends records; the owner learns the writer's host
//!   process the same way and gives `REQUESTDATA.pid` its OS/2 id from the
//!   session records, so a writer cannot pass for another process.
//!   An owner serves at most `MAX_WRITERS` connections,
//!   `MAX_CONNECTIONS_PER_WRITER` of them from one process, and closes one
//!   idle for `WRITER_IDLE` (code review 2026-12-08: idle writers held
//!   every serving thread); the writer connects again when it next asks.
//! - **That very queue.** A handle names its queue by the owner's number for
//!   it as well: once the owner closed it, the handle is invalid, also when
//!   the owner made another queue of the name.
//! - **Once.** A request whose answer did not come in time is not sent
//!   again (the owner may have taken it): only a connection the owner had
//!   closed before it read the request is made again. A writer waits for
//!   the answer in steps that look for its thread's end (`DosKillThread`,
//!   the process ending).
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
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::constants::*;
use super::ipc::QueueEntry;
use super::mutex_ext::MutexExt;
use super::session_threads::{CannotTell, Identity, Life};
use super::SharedState;
pub use super::session_records::NamedQueue as Named;

/// The session table of named queues.
pub const QUEUE_TABLE: &str = "queues";
/// Most queues the table names.
pub use super::session_records::MAX_TABLE_QUEUES;
/// The longest line of the table: a host pid and an OS/2 id (10 digits
/// each), a start time and a serial (20 each), a package ID (`MAX_ID`), a
/// name, five spaces and the newline (code review 2026-12-08, round 2: the bound left out the
/// package, and a table past it was read as empty and written over).
const MAX_LINE_BYTES: usize = 10 + 20 + 10 + 20 + MAX_ID + MAX_QUEUE_NAME + 6;
/// The table's largest size: `add_named` keeps it within.
const MAX_TABLE_BYTES: usize = MAX_TABLE_QUEUES * MAX_LINE_BYTES;
/// The longest package ID (`<package>`).
const MAX_ID: usize = crate::wap::manifest::MAX_ID;
/// Most named queues the processes of one package record together
/// (Warpine's bound, well below `MAX_TABLE_QUEUES`: code review
/// 2026-12-08, round 2, a package filled the table with 16 processes).
pub const MAX_QUEUES_PER_PACKAGE: usize = 128;
/// The longest queue name (Warpine's bound; OS/2 names are paths).
pub const MAX_QUEUE_NAME: usize = super::session_records::MAX_QUEUE_NAME;
/// Most named queues one process records (Warpine's bound).
pub const MAX_QUEUES_PER_OWNER: usize = 64;
/// How often a writer waiting for its connection to the owner, which
/// another thread of its process uses, looks for its thread's end.
const CONN_POLL: Duration = Duration::from_millis(10);
/// Most writers one owner serves at once.
const MAX_WRITERS: usize = 64;
/// Most of them from one writer process.
const MAX_CONNECTIONS_PER_WRITER: usize = 8;
/// Connections an owner serves at once from the processes of one other
/// mount namespace (one package's, ADR-0169): a package with many
/// processes cannot take all `MAX_WRITERS` (ADR-0172 addendum 2026-12-10).
const MAX_CONNECTIONS_PER_NAMESPACE: usize = 16;
/// An owner closes a writer's connection idle this long.
const WRITER_IDLE: Duration = Duration::from_secs(30);
/// How long a writer waits for the owner's answer.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// A writer waiting for the answer looks for its thread's end this often.
const REPLY_POLL: Duration = Duration::from_millis(100);
/// A reply: its length (2 bytes), the return code and the value.
const REPLY_FRAME: usize = 2 + 8;
/// The `<package>` of a process outside packages.
const NO_PACKAGE: &str = "-";
/// The `<package>` of a confined process whose package cannot be told:
/// it reaches no other process's queue.
const UNKNOWN_PACKAGE: &str = "?";

/// A request's kind.
use super::session_records::{OP_QUERY, OP_WRITE};
/// A request's fixed part: op, event, length, address, priority, serial, name length.
use super::session_records::REQUEST_HEAD;



/// The entries of a queue table ([`super::session_records::parse_queue_table`],
/// package IDs up to a manifest's `MAX_ID`).
pub fn parse_table(bytes: &[u8]) -> Vec<Named> {
    super::session_records::parse_queue_table(bytes, MAX_ID)
}

/// The table holding `entries`.
pub use super::session_records::format_queue_table as format_table;

/// This process's `<package>` in the table: its package's ID, or
/// `NO_PACKAGE` outside packages.
fn own_package() -> String {
    package_tag(super::inherit::confining_package().as_deref())
}

/// The `<package>` of a process confined to `package` (`None`: not
/// confined; `Some("")`, or an ID that is no table field: a package that
/// cannot be told).
fn package_tag(package: Option<&str>) -> String {
    match package {
        None => NO_PACKAGE.into(),
        Some(id) if id.is_empty() || id.len() > MAX_ID || id.contains(char::is_whitespace) || id == NO_PACKAGE =>
            UNKNOWN_PACKAGE.into(),
        Some(id) => id.into(),
    }
}

/// Whether a process of `writer` (its `<package>`) may open a queue of an
/// owner of `owner`: a process outside packages any; a package's process
/// only its own package's (code review 2026-12-08, the rule its window
/// messages follow, `DesktopLink::confine`).
pub fn may_reach(writer: &str, owner: &str) -> bool {
    writer == NO_PACKAGE || (writer != UNKNOWN_PACKAGE && writer == owner)
}

/// Add `new` to the live `entries` of the table: `ERROR_QUE_DUPLICATE`
/// when another process holds the name, `ERROR_QUE_NO_MEMORY` when the
/// table is full (`MAX_TABLE_QUEUES` lines or `MAX_TABLE_BYTES`), its owner
/// holds `MAX_QUEUES_PER_OWNER` names already, or its package's processes
/// `MAX_QUEUES_PER_PACKAGE`. No live process's line is ever pushed out
/// (the dead ones are gone from `entries` already).
pub fn add_named(entries: &mut Vec<Named>, new: Named) -> Result<(), u32> {
    // A name only packages hold does not keep a process outside packages
    // from it: a package recording a server's name first must not catch
    // the clients outside packages (`find_remote_queue` takes theirs
    // first; ADR-0172 addendum 2026-12-10).
    let blocks = |e: &Named| new.package != NO_PACKAGE || e.package == NO_PACKAGE;
    if entries.iter().any(|e| e.name.eq_ignore_ascii_case(&new.name) && e.owner != new.owner && blocks(e)) {
        return Err(ERROR_QUE_DUPLICATE);
    }
    // The owner's own stale line of that name (a close that was not
    // recorded) gives way.
    entries.retain(|e| !(e.owner == new.owner && e.name.eq_ignore_ascii_case(&new.name)));
    if entries.len() >= MAX_TABLE_QUEUES
        || entries.iter().filter(|e| e.owner == new.owner).count() >= MAX_QUEUES_PER_OWNER
        || (new.package != NO_PACKAGE
            && entries.iter().filter(|e| e.package == new.package).count() >= MAX_QUEUES_PER_PACKAGE) {
        return Err(ERROR_QUE_NO_MEMORY);
    }
    entries.push(new);
    // A table past its bound would not be read back (`SessionTables::read`).
    if format_table(entries).len() > MAX_TABLE_BYTES {
        entries.pop();
        return Err(ERROR_QUE_NO_MEMORY);
    }
    Ok(())
}

/// Of the live holders of a name, the one a process of `writer` (its
/// `<package>`) opens: its own package's first, then one outside packages
/// (which a package's earlier record of the name never hides), then a
/// package's, among those `may_reach` allows.
pub fn choose_holder(writer: &str, holders: Vec<Named>) -> Option<Named> {
    let rank = |e: &Named| if e.package == writer { 0 } else if e.package == NO_PACKAGE { 1 } else { 2 };
    holders.into_iter().filter(|e| may_reach(writer, &e.package)).min_by_key(rank)
}

/// Set each line's `<package>` from what a package's process cannot write
/// (code review 2026-12-11: the table is in the session directory, which
/// packages may write, so a package's line could claim `-` and take a
/// server's name first or be chosen before it):
/// - a package record in the guarded directory (`package_of`, written by
///   unconfined Warpine code for each package's first process) names the
///   owner's package, whatever its line says;
/// - for a reader outside packages (`reader_outside`), a `-` line whose
///   owner is in another mount namespace (`namespace_of`) is a package's
///   that cannot be told: packages run in namespaces of their own
///   (ADR-0169).
///
/// Where neither can be told (packages run without namespaces, a package's
/// descendant with no record), the line stands.
pub fn trust_packages(entries: &mut [Named], package_of: &dyn Fn(&Identity) -> Result<Option<String>, CannotTell>,
                      reader_outside: bool, namespace_of: &dyn Fn(u32) -> Option<crate::bus::broker::Namespace>) {
    let mine = if reader_outside { namespace_of(std::process::id()) } else { None };
    for e in entries.iter_mut() {
        let recorded = package_of(&e.owner);
        if recorded.is_err() {
            e.package = UNKNOWN_PACKAGE.into();
        } else if let Ok(Some(p)) = recorded {
            e.package = package_tag(Some(&p));
        } else if e.package == NO_PACKAGE && let Some(mine) = &mine
            && namespace_of(e.owner.pid).is_some_and(|theirs| &theirs != mine) {
            e.package = UNKNOWN_PACKAGE.into();
        }
    }
}

/// Whether `name` can be recorded: a queue name, one line, not too long.
fn valid_name(name: &str) -> bool {
    super::session_records::valid_queue_name(name)
}

/// The owner's socket in the session's pipe directory `dir`.
pub fn socket_path(dir: &Path, host_pid: u32) -> PathBuf {
    dir.join(format!("{}{host_pid}{}", super::npipe_dir::QUEUES_PREFIX, super::npipe_dir::QUEUES_SUFFIX))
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

/// A request: what a writer asks of an owner (its codec in
/// `session_records.rs`, fuzzed as `session_records`).
pub use super::session_records::QueueRequest as Request;

/// Send one frame (its length first) on `s`, in one write.
fn send_frame(s: &mut UnixStream, data: &[u8]) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(2 + data.len());
    frame.extend_from_slice(&(data.len() as u16).to_le_bytes());
    frame.extend_from_slice(data);
    s.write_all(&frame)
}

/// Whether connection `s`, idle between requests, was closed by the owner
/// (or holds bytes nobody asked for): it is not used again.
fn stale(s: &UnixStream) -> bool {
    let mut p = libc::pollfd { fd: s.as_raw_fd(), events: libc::POLLIN | libc::POLLRDHUP, revents: 0 };
    // SAFETY: `p` is one valid pollfd for the duration of the call; no wait.
    let n = unsafe { libc::poll(&mut p, 1, 0) };
    n != 0
}

/// How one request on a connection failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failed {
    /// The owner had closed the connection before it took the request:
    /// it may be sent again on a new one.
    Closed,
    /// No answer in time, or a broken answer: the owner may have taken it.
    NoAnswer,
    /// The calling thread was killed or the process ends.
    Stopped,
}

/// Send `frame` on `s` and read the owner's answer (code, value), waiting
/// at most `timeout` in steps of `REPLY_POLL` that look at `stop`.
fn exchange(s: &mut UnixStream, frame: &[u8], timeout: Duration, stop: &dyn Fn() -> bool)
    -> Result<(u32, u32), Failed> {
    use std::io::ErrorKind;
    let closed = |e: &std::io::Error| matches!(e.kind(), ErrorKind::BrokenPipe | ErrorKind::ConnectionReset
                                                     | ErrorKind::ConnectionAborted | ErrorKind::NotConnected);
    let _ = s.set_write_timeout(Some(timeout));
    if let Err(e) = send_frame(s, frame) {
        return Err(if closed(&e) { Failed::Closed } else { Failed::NoAnswer });
    }
    let _ = s.set_read_timeout(Some(REPLY_POLL));
    let deadline = std::time::Instant::now() + timeout;
    let mut reply = [0u8; REPLY_FRAME];
    let mut got = 0;
    while got < REPLY_FRAME {
        match s.read(&mut reply[got..]) {
            // Closed with nothing answered: the owner had let the
            // connection go (idle) and dropped the request unread.
            Ok(0) => return Err(if got == 0 { Failed::Closed } else { Failed::NoAnswer }),
            Ok(n) => got += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {
                if stop() { return Err(Failed::Stopped); }
                if std::time::Instant::now() >= deadline { return Err(Failed::NoAnswer); }
            }
            Err(e) => return Err(if got == 0 && closed(&e) { Failed::Closed } else { Failed::NoAnswer }),
        }
    }
    if u16::from_le_bytes([reply[0], reply[1]]) != 8 { return Err(Failed::NoAnswer); }
    let word = |i: usize| u32::from_le_bytes([reply[i], reply[i + 1], reply[i + 2], reply[i + 3]]);
    Ok((word(2), word(6)))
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
    /// How long a request waits for the owner's answer.
    reply_timeout: Duration,
}

impl RemoteQueue {
    pub fn new(named: Named, socket: PathBuf) -> RemoteQueue {
        RemoteQueue { named, socket, conn: Mutex::new(None), reply_timeout: REPLY_TIMEOUT }
    }

    /// A connection to the owner, checked to be the recorded process.
    fn connect(&self) -> Result<UnixStream, u32> {
        let s = UnixStream::connect(&self.socket).map_err(|_| ERROR_QUE_INVALID_HANDLE)?;
        if peer_pid(&s) != Some(self.named.owner.pid) {
            log::warn!("SECURITY: the socket of queue {} is not its owner's", self.named.name);
            return Err(ERROR_QUE_INVALID_HANDLE);
        }
        Ok(s)
    }

    /// The connection, once no other thread of this process uses it,
    /// waited for in steps of `CONN_POLL` that look at `stop`
    /// (`ERROR_INTERRUPT`; code review 2026-12-08, round 2: a killed thread
    /// waited behind another's exchange, up to `REPLY_TIMEOUT`).
    fn lock_conn(&self, stop: &dyn Fn() -> bool) -> Result<std::sync::MutexGuard<'_, Option<UnixStream>>, u32> {
        loop {
            match self.conn.try_lock() {
                Ok(g) => return Ok(g),
                Err(std::sync::TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => {
                    if stop() { return Err(ERROR_INTERRUPT); }
                    std::thread::sleep(CONN_POLL);
                }
            }
        }
    }

    /// Ask the owner `req`: its return code and value. Sent once: only a
    /// connection the owner had closed before reading it (an idle one it
    /// let go) is made again, never one whose answer is late, as the owner
    /// may have taken the request (code review 2026-12-08: an element put
    /// in twice). `stop` ends the wait (`ERROR_INTERRUPT`): the thread was
    /// killed or the process ends.
    pub fn ask(&self, req: &Request, stop: &dyn Fn() -> bool) -> Result<(u32, u32), u32> {
        let mut conn = self.lock_conn(stop)?;
        let frame = req.encode();
        for _ in 0..2 {
            let mut s = match conn.take() {
                Some(s) if !stale(&s) => s,
                _ => self.connect()?,
            };
            match exchange(&mut s, &frame, self.reply_timeout, stop) {
                Ok(answer) => {
                    *conn = Some(s);
                    return Ok(answer);
                }
                Err(Failed::Closed) => continue,
                Err(Failed::Stopped) => return Err(ERROR_INTERRUPT),
                Err(Failed::NoAnswer) => return Err(ERROR_QUE_INVALID_HANDLE),
            }
        }
        Err(ERROR_QUE_INVALID_HANDLE)
    }
}

/// Put `entry` into this process's queue `name` numbered `serial`, as a
/// write of its own does. One it no longer has is a queue it closed: the
/// writer's handle is invalid.
pub fn insert_into(shared: &SharedState, name: &str, serial: u64, entry: QueueEntry) -> u32 {
    let queue = shared.queue_mgr.lock_or_recover().named_as(name, serial);
    queue.map_or(ERROR_QUE_INVALID_HANDLE, |q| super::ipc::add_to_queue(shared, &q, entry))
}

/// The mount namespace of host process `pid` (`None`: it cannot be told).
fn mount_namespace(pid: u32) -> Option<crate::bus::broker::Namespace> {
    crate::bus::server::namespace_of(pid)
}

/// Whether an owner of package `owner` (its `<package>`) in mount
/// namespace `own_ns` serves a writer in namespace `writer_ns`: the owner's
/// side of `may_reach` (code review 2026-12-08, round 2: only the writer's
/// side checked it). A package's processes run in namespaces of their own
/// (ADR-0169), so a writer in another namespace than an owner outside
/// packages is a package's, which `may_reach` refuses. Where either
/// namespace cannot be told, or packages run without namespaces, the
/// writer's own check stands alone; an owner in a package cannot tell a
/// program outside packages, which may reach it, from another package's
/// (both in another namespace), and serves both.
///
/// A writer with a package record (`writer_package`, written by unconfined
/// Warpine code into the guarded directory, ADR-0172 addendum 2026-12-10,
/// part 2) is that package's whatever its namespace: served only by its
/// own package's owner. So an owner inside a package refuses another
/// package's writer, which it could not tell from one outside packages.
pub fn owner_serves(owner: &str, own_ns: Option<crate::bus::broker::Namespace>,
                    writer_ns: Option<crate::bus::broker::Namespace>, writer_package: Option<&str>) -> bool {
    if let Some(p) = writer_package { return p == owner; }
    match (own_ns, writer_ns) {
        (Some(o), Some(w)) if o != w => owner != NO_PACKAGE,
        _ => true,
    }
}

/// Whether this process may signal, end or change host process `peer`:
/// any from outside packages; from a package, one that is known to be the
/// package's too, by its record (in `guarded`) or by its mount namespace.
/// The host's kernel holds a package to it as well (ADR-0169).
pub fn may_touch(guarded: &std::path::Path, peer: u32) -> bool {
    let mine = own_package();
    if mine == NO_PACKAGE { return true; }
    match super::session_threads::package_of(guarded, peer, &super::session_threads::proc_life) {
        Ok(Some(theirs)) => may_reach(&mine, &theirs),
        Ok(None) => mine != UNKNOWN_PACKAGE && mount_namespace(peer).is_some_and(|n| mount_namespace(std::process::id()) == Some(n)),
        Err(super::session_threads::CannotTell) => false,
    }
}

/// Answer one writer, host process `peer`, on `s` until it goes or stays
/// idle for `idle`: its records go into this process's queues with its
/// OS/2 id as `REQUESTDATA.pid`. A writer `owner_serves` refuses gets
/// `ERROR_ACCESS_DENIED` for each request.
fn serve_writer(shared: Arc<SharedState>, mut s: UnixStream, peer: u32, idle: Duration,
                own_ns: Option<crate::bus::broker::Namespace>) {
    // An idle writer gives its serving thread back; an answer it does not
    // read holds this one no longer than a writer waits for it.
    let _ = s.set_read_timeout(Some(idle));
    let _ = s.set_write_timeout(Some(REPLY_TIMEOUT));
    let recorded = {
        let slots = shared.thread_slots.lock_or_recover();
        slots.session().map(|s| super::session_threads::guarded_of_session(s.dir_path()))
    }.map_or(Ok(None), |g| super::session_threads::package_of(&g, peer, &super::session_threads::proc_life));
    // A writer whose package cannot be told is refused (ADR-0244).
    let writer = if recorded.is_ok_and(|r| owner_serves(&own_package(), own_ns, mount_namespace(peer), r.as_deref())) {
        let slots = shared.thread_slots.lock_or_recover();
        slots.session().and_then(|t| t.tables().ok()).and_then(|t| t.os2_of_host(peer).ok().flatten())
    } else {
        log::warn!("SECURITY: a queue writer in another package's namespace (host pid {peer}) refused");
        None
    };
    while let Ok(frame) = recv_frame(&mut s, REQUEST_HEAD + MAX_QUEUE_NAME) {
        let (rc, value) = match (Request::decode(&frame), writer) {
            (None, _) => break,
            // A process outside the session's records, or one this owner
            // does not serve: no element.
            (Some(_), None) => (ERROR_ACCESS_DENIED, 0),
            (Some(r), Some(pid)) if r.op == OP_WRITE => {
                let entry = QueueEntry { addr: u64::from(r.addr), len: r.len, event: r.event, priority: r.priority, id: 0, pid };
                (insert_into(&shared, &r.name, r.serial, entry), 0)
            }
            (Some(r), Some(_)) => {
                let queue = shared.queue_mgr.lock_or_recover().named_as(&r.name, r.serial);
                match queue {
                    Some(q) => (NO_ERROR, q.lock_or_recover().items.len() as u32),
                    None => (ERROR_QUE_INVALID_HANDLE, 0),
                }
            }
        };
        let mut reply = rc.to_le_bytes().to_vec();
        reply.extend_from_slice(&value.to_le_bytes());
        if send_frame(&mut s, &reply).is_err() { break; }
    }
}

/// How many connections an owner serves.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// At once, from all writers.
    total: usize,
    /// At once, from one writer process.
    per_writer: usize,
    /// At once, from the processes of one other mount namespace.
    per_namespace: usize,
    /// How long a connection may stay idle.
    idle: Duration,
}

const LIMITS: Limits = Limits {
    total: MAX_WRITERS, per_writer: MAX_CONNECTIONS_PER_WRITER,
    per_namespace: MAX_CONNECTIONS_PER_NAMESPACE, idle: WRITER_IDLE,
};

/// The connections an owner serves, by writer process and by the mount
/// namespace of writers in another one than the owner's.
#[derive(Debug, Default)]
struct Serving {
    by_writer: HashMap<u32, usize>,
    by_namespace: HashMap<crate::bus::broker::Namespace, usize>,
}

impl Serving {
    /// Take a place for a connection of writer `peer` (in mount namespace
    /// `ns`, when another than the owner's and known), within `limits`.
    fn take(&mut self, peer: u32, ns: Option<crate::bus::broker::Namespace>, limits: Limits) -> bool {
        let total: usize = self.by_writer.values().sum();
        let mine = self.by_writer.get(&peer).copied().unwrap_or(0);
        let theirs = ns.and_then(|n| self.by_namespace.get(&n)).copied().unwrap_or(0);
        if total >= limits.total || mine >= limits.per_writer || theirs >= limits.per_namespace { return false; }
        self.by_writer.insert(peer, mine + 1);
        if let Some(n) = ns { self.by_namespace.insert(n, theirs + 1); }
        true
    }

    /// Give back a place of writer `peer` (in `ns`, as taken).
    fn give(&mut self, peer: u32, ns: Option<crate::bus::broker::Namespace>) {
        fn less<K: std::hash::Hash + Eq>(map: &mut HashMap<K, usize>, key: K) {
            if let Some(n) = map.get_mut(&key) {
                *n = n.saturating_sub(1);
                if *n == 0 { map.remove(&key); }
            }
        }
        less(&mut self.by_writer, peer);
        if let Some(n) = ns { less(&mut self.by_namespace, n); }
    }
}

/// Start this process's queue listener at `path` (once): a thread taking
/// writers, each served on a thread of its own (at most `MAX_WRITERS`,
/// `MAX_CONNECTIONS_PER_WRITER` of one process, each until idle for
/// `WRITER_IDLE`).
pub fn start_listener(shared: &Arc<SharedState>, path: PathBuf) -> std::io::Result<()> {
    start_listener_with(shared, path, LIMITS)
}

/// How long the listener rests after a writer it could not take.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

fn start_listener_with(shared: &Arc<SharedState>, path: PathBuf, limits: Limits) -> std::io::Result<()> {
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    let shared = Arc::clone(shared);
    let serving = Arc::new(Mutex::new(Serving::default()));
    let own_ns = mount_namespace(std::process::id());
    std::thread::Builder::new().name("os2-queues".into()).spawn(move || {
        for s in listener.incoming() {
            // Out of descriptors, say: the writer still waits, so the next
            // try fails at once as well.
            let Ok(s) = s else { std::thread::sleep(ACCEPT_RETRY); continue };
            // Refused connections are closed at once: their writer finds
            // the queue's handle invalid.
            let Some(peer) = peer_pid(&s) else { continue };
            // A writer in another namespace (a package's) counts against
            // that namespace's places too; the kernel's, not its claim.
            let ns = mount_namespace(peer).filter(|n| Some(*n) != own_ns);
            if !serving.lock_or_recover().take(peer, ns, limits) { continue; }
            let (shared, places) = (Arc::clone(&shared), Arc::clone(&serving));
            let started = std::thread::Builder::new().name("os2-queue-writer".into()).spawn(move || {
                serve_writer(shared, s, peer, limits.idle, own_ns);
                places.lock_or_recover().give(peer, ns);
            });
            if started.is_err() { serving.lock_or_recover().give(peer, ns); }
        }
    })?;
    Ok(())
}

impl super::Loader {
    /// Record queue `name` (canonical), this process's numbered `serial`, in
    /// the session's table and start the listener; `ERROR_QUE_DUPLICATE` when a live
    /// other process holds the name. Nothing without a shared session
    /// directory (the queue is then the process's alone, as before).
    pub(crate) fn register_queue(&self, name: &str, serial: u64) -> Result<(), u32> {
        if !valid_name(name) { return Ok(()); }
        let Some(dir) = self.shared.npipes.lock_or_recover().session_dir() else { return Ok(()) };
        {
            let slots = self.shared.thread_slots.lock_or_recover();
            let Some(session) = slots.session() else { return Ok(()) };
            let Ok(t) = session.tables() else { return Ok(()) };
            let me = t.me();
            // A table that cannot be read refuses new names: written over
            // as empty, it would drop every live owner's (code review
            // 2026-12-08, round 2).
            let table = t.read(QUEUE_TABLE, MAX_TABLE_BYTES).map_err(|e| {
                log::warn!("queue {name}: the session's queue table cannot be read: {e}");
                ERROR_QUE_NO_MEMORY
            })?;
            let mut entries: Vec<Named> = table.map(|b| parse_table(&b)).unwrap_or_default().into_iter()
                .filter(|e| t.is_alive(e.owner)).collect();
            // What `add_named` weighs is checked; what is written back is
            // the lines as they were, with this one added.
            let mut checked = entries.clone();
            trust_tables(session.dir_path(), &mut checked);
            let new = Named { owner: me, os2pid: session.os2pid(), package: own_package(), serial, name: name.to_string() };
            add_named(&mut checked, new.clone())?;
            entries.retain(|e| !(e.owner == new.owner && e.name.eq_ignore_ascii_case(&new.name)));
            entries.push(new);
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

    /// Take queue `name` (this process's numbered `serial`, closed) out of
    /// the session's table. Another thread may have made a new one of the
    /// name meanwhile, which stays.
    pub(crate) fn unregister_queue(&self, name: &str, serial: u64) {
        let slots = self.shared.thread_slots.lock_or_recover();
        let Some(t) = slots.session().and_then(|s| s.tables().ok()) else { return };
        let me = t.me();
        // A table that cannot be read is left alone (see `register_queue`).
        let Ok(table) = t.read(QUEUE_TABLE, MAX_TABLE_BYTES) else { return };
        let entries: Vec<Named> = table.map(|b| parse_table(&b)).unwrap_or_default().into_iter()
            .filter(|e| t.is_alive(e.owner) && !(e.owner == me && e.serial == serial && e.name.eq_ignore_ascii_case(name))).collect();
        let _ = t.write(QUEUE_TABLE, &format_table(&entries));
    }

    /// Queue `name` of another live process of the session, opened through
    /// its owner's socket; `None` when there is none, or when this process
    /// may not reach it (`may_reach`: a package's process, a queue outside
    /// its package).
    pub(crate) fn find_remote_queue(&self, name: &str) -> Option<RemoteQueue> {
        let dir = self.shared.npipes.lock_or_recover().session_dir()?;
        let slots = self.shared.thread_slots.lock_or_recover();
        let t = slots.session()?.tables().ok()?;
        let me = t.me();
        let mut holders: Vec<Named> = parse_table(&t.read(QUEUE_TABLE, MAX_TABLE_BYTES).ok()??).into_iter()
            .filter(|e| e.name.eq_ignore_ascii_case(name) && e.owner != me && t.is_alive(e.owner)).collect();
        trust_tables(slots.session()?.dir_path(), &mut holders);
        let Some(named) = choose_holder(&own_package(), holders) else {
            log::debug!("queue {name}: none this process may reach");
            return None;
        };
        let socket = socket_path(&dir, named.owner.pid);
        Some(RemoteQueue::new(named, socket))
    }
}

/// [`trust_packages`] for this process, a reader of session directory
/// `session`'s table.
fn trust_tables(session: &Path, entries: &mut [Named]) {
    let guarded = super::session_threads::guarded_of_session(session);
    let package_of = |o: &Identity| super::session_threads::package_of(&guarded, o.pid, &|pid| {
        // The record's start time must be the owner's, as the table says.
        match super::session_threads::proc_life(pid) {
            Life::Since(s) if s != o.start => Life::Gone,
            life => life,
        }
    });
    trust_packages(entries, &package_of, own_package() == NO_PACKAGE, &mount_namespace);
}

/// Ask another process's queue `q` to take an element: the owner's code.
/// `stop`: the calling thread was killed or the process ends.
pub fn write_remote(q: &RemoteQueue, event: u32, len: u32, addr: u32, priority: u32, stop: &dyn Fn() -> bool) -> u32 {
    let req = Request { op: OP_WRITE, event, len, addr, priority, serial: q.named.serial, name: q.named.name.clone() };
    q.ask(&req, stop).map_or_else(|e| e, |(rc, _)| rc)
}

/// How many elements another process's queue `q` holds.
pub fn query_remote(q: &RemoteQueue, stop: &dyn Fn() -> bool) -> Result<u32, u32> {
    let req = Request { op: OP_QUERY, event: 0, len: 0, addr: 0, priority: 0, serial: q.named.serial, name: q.named.name.clone() };
    match q.ask(&req, stop)? {
        (NO_ERROR, n) => Ok(n),
        (rc, _) => Err(rc),
    }
}

#[cfg(test)]
impl RemoteQueue {
    /// The same queue, its answers awaited `timeout` at most.
    fn with_reply_timeout(mut self, timeout: Duration) -> RemoteQueue {
        self.reply_timeout = timeout;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::session_threads::{proc_start_time, SessionDir, ThreadSession, ThreadSlots};

    const NEVER: &dyn Fn() -> bool = &|| false;

    fn named(pid: u32, name: &str) -> Named {
        Named { owner: Identity { pid, start: 1 }, os2pid: pid, package: NO_PACKAGE.into(), serial: 1, name: name.into() }
    }

    /// A package's line claiming `-` (code review 2026-12-11) is taken for
    /// what the guarded record or its namespace says: it no longer keeps
    /// the real server from the name, nor is it chosen before it; a reader
    /// inside a package weighs the records only.
    #[test]
    fn a_line_cannot_claim_to_be_outside_packages() {
        const ME: u32 = 1;
        let outside_ns = (1, 1);
        let ns = |pid: u32| Some(if pid == 7 || pid == 8 { (2, 2) } else { outside_ns });
        let record = |o: &Identity| Ok((o.pid == 8).then(|| "org.b".to_string()));
        // 7: a package's process with no record, in another namespace; 8: one
        // with a record; both wrote `-`.
        let mut lines = vec![named(7, "\\QUEUES\\S"), named(8, "\\QUEUES\\T")];
        trust_packages(&mut lines, &record, true, &|pid| if pid == std::process::id() { ns(ME) } else { ns(pid) });
        assert_eq!((lines[0].package.as_str(), lines[1].package.as_str()), (UNKNOWN_PACKAGE, "org.b"));
        // The server outside packages takes its name, and its clients get it.
        let server = named(3, "\\QUEUES\\S");
        assert_eq!(add_named(&mut lines.clone(), server.clone()), Ok(()));
        assert_eq!(choose_holder(NO_PACKAGE, vec![lines[0].clone(), server.clone()]).map(|n| n.owner.pid), Some(3));
        // Inside a package: no namespace check, the record still counts.
        let mut lines = vec![named(7, "\\QUEUES\\S"), named(8, "\\QUEUES\\T")];
        trust_packages(&mut lines, &record, false, &ns);
        assert_eq!((lines[0].package.as_str(), lines[1].package.as_str()), (NO_PACKAGE, "org.b"));
    }

    /// A mock loader that is this process (OS/2 id 42) of a session in
    /// `dir`, owning queue `\QUEUES\T`, and this process's identity.
    fn owner_in(dir: &Path) -> (super::super::Loader, Identity) {
        let l = super::super::Loader::new_mock();
        let me = Identity { pid: std::process::id(), start: proc_start_time(std::process::id()).unwrap() };
        let mut s = ThreadSession::new(SessionDir::at(dir.join("s")), 64, me, Arc::new(super::super::session_threads::proc_life))
            .with_os2pid(42);
        s.join(None).unwrap();
        *l.shared.thread_slots.lock_or_recover() = ThreadSlots::Session(Box::new(s));
        l.shared.queue_mgr.lock_or_recover().create_named("\\QUEUES\\T", QUE_FIFO).unwrap();
        (l, me)
    }

    fn count(l: &super::super::Loader) -> usize {
        let qm = l.shared.queue_mgr.lock_or_recover();
        let q = qm.get(qm.find_by_name("\\QUEUES\\T").unwrap()).unwrap();
        q.lock_or_recover().items.len()
    }

    #[test]
    fn the_table_reads_what_it_writes_and_skips_the_rest() {
        let e = vec![Named { owner: Identity { pid: 1, start: 2 }, os2pid: 3, package: "org.example.a".into(), serial: 1, name: "\\QUEUES\\A B".into() },
                     named(4, "\\QUEUES\\C")];
        assert_eq!(parse_table(&format_table(&e)), e);
        assert!(parse_table(b"1 2 3 - 1 NOPREFIX\n1 2 x - 1 \\QUEUES\\A\n1 2 3\n1 2 3 - \\QUEUES\\A\n1 2 3 - x \\QUEUES\\A\n").is_empty());
    }

    /// Code review 2026-12-08: a full table refuses a new name instead of
    /// pushing out a live process's (a package could take a server's name
    /// that way), one process records at most `MAX_QUEUES_PER_OWNER`, and
    /// a name another process holds stays its own.
    #[test]
    fn a_full_table_refuses_new_names_and_keeps_the_old() {
        let mut full: Vec<Named> = (0..MAX_TABLE_QUEUES as u32).map(|i| named(1000 + i / 16, &format!("\\QUEUES\\Q{i}"))).collect();
        let before = full.clone();
        assert_eq!(add_named(&mut full, named(7, "\\QUEUES\\NEW")), Err(ERROR_QUE_NO_MEMORY));
        assert_eq!(full, before, "nobody's name pushed out");
        assert_eq!(add_named(&mut full, named(1000, "\\QUEUES\\Q0")), Ok(()), "its own stale line, replaced");
        assert_eq!(full.len(), MAX_TABLE_QUEUES);
        // A dead owner's lines are gone before (`is_alive`): room again.
        full.retain(|e| e.owner.pid != 1000);
        assert_eq!(add_named(&mut full, named(7, "\\QUEUES\\NEW")), Ok(()));
        assert_eq!(add_named(&mut full, named(8, "\\QUEUES\\new")), Err(ERROR_QUE_DUPLICATE), "another's name");

        let mut one: Vec<Named> = Vec::new();
        for i in 0..MAX_QUEUES_PER_OWNER {
            assert_eq!(add_named(&mut one, named(9, &format!("\\QUEUES\\P{i}"))), Ok(()));
        }
        assert_eq!(add_named(&mut one, named(9, "\\QUEUES\\MORE")), Err(ERROR_QUE_NO_MEMORY), "the owner's limit");
        assert_eq!(add_named(&mut one, named(10, "\\QUEUES\\MORE")), Ok(()), "another owner's first");
        // Its own stale line of the same name gives way, not doubled.
        assert_eq!(add_named(&mut one, named(10, "\\QUEUES\\MORE")), Ok(()));
        assert_eq!(one.iter().filter(|e| e.name == "\\QUEUES\\MORE").count(), 1);
    }

    /// Code review 2026-12-08: a package's process opens only queues of
    /// its own package's processes, as its messages reach no other
    /// program's windows; programs outside packages open any.
    #[test]
    fn a_package_reaches_only_its_own_packages_queues() {
        assert_eq!(package_tag(None), NO_PACKAGE);
        assert_eq!(package_tag(Some("")), UNKNOWN_PACKAGE);
        assert_eq!(package_tag(Some("org.example.a")), "org.example.a");
        assert!(may_reach(NO_PACKAGE, NO_PACKAGE));
        assert!(may_reach(NO_PACKAGE, "org.example.a"), "a program outside packages reaches a package's");
        assert!(may_reach("org.example.a", "org.example.a"));
        assert!(!may_reach("org.example.a", NO_PACKAGE), "not a program outside packages");
        assert!(!may_reach("org.example.a", "org.example.b"), "not another package's");
        assert!(!may_reach(UNKNOWN_PACKAGE, UNKNOWN_PACKAGE), "an unknown package reaches none");
        assert_eq!(own_package(), NO_PACKAGE, "the test process is no package's");
    }

    #[test]
    fn requests_travel_whole_and_bad_ones_are_refused() {
        let r = Request { op: OP_WRITE, event: 7, len: 12, addr: 0x0E00_1000, priority: 3, serial: 1, name: "\\QUEUES\\Q".into() };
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
        let dir = tempfile::tempdir().unwrap();
        let (l, me) = owner_in(dir.path());
        let path = socket_path(dir.path(), me.pid);
        start_listener(&l.shared, path.clone()).unwrap();
        let named = Named { owner: me, os2pid: 42, package: NO_PACKAGE.into(), serial: 1, name: "\\QUEUES\\T".into() };
        let remote = RemoteQueue::new(named.clone(), path.clone());
        let write = Request { op: OP_WRITE, event: 5, len: 9, addr: 0x1234, priority: 0, serial: 1, name: named.name.clone() };
        assert_eq!(remote.ask(&write, NEVER), Ok((NO_ERROR, 0)));
        assert_eq!(remote.ask(&Request { op: OP_QUERY, ..write.clone() }, NEVER), Ok((NO_ERROR, 1)));
        let qm = l.shared.queue_mgr.lock_or_recover();
        let q = qm.get(qm.find_by_name("\\QUEUES\\T").unwrap()).unwrap();
        let e = q.lock_or_recover().items[0].clone();
        assert_eq!((e.event, e.len, e.addr, e.pid), (5, 9, 0x1234, 42), "REQUESTDATA.pid: the writer's OS/2 id");
        drop(qm);
        assert_eq!(remote.ask(&Request { name: "\\QUEUES\\NONE".into(), ..write.clone() }, NEVER), Ok((ERROR_QUE_INVALID_HANDLE, 0)));
        // A socket whose peer is another process: refused by the writer.
        let impostor = RemoteQueue::new(Named { owner: Identity { pid: 1, start: 0 }, ..named.clone() }, path.clone());
        assert_eq!(impostor.ask(&write, NEVER), Err(ERROR_QUE_INVALID_HANDLE));
        // The owner gone (its socket with it): the handle is invalid.
        std::fs::remove_file(&path).unwrap();
        let orphan = RemoteQueue::new(named, path);
        assert_eq!(orphan.ask(&write, NEVER), Err(ERROR_QUE_INVALID_HANDLE));
    }

    /// A writer the session's records do not have, or of another package,
    /// gets no element in and is told no count.
    #[test]
    fn an_owner_refuses_a_writer_it_does_not_serve() {
        let dir = tempfile::tempdir().unwrap();
        let l = super::super::Loader::new_mock();
        l.shared.queue_mgr.lock_or_recover().create_named("\\QUEUES\\T", QUE_FIFO).unwrap();
        let me = Identity { pid: std::process::id(), start: 1 };
        let path = socket_path(dir.path(), me.pid);
        start_listener(&l.shared, path.clone()).unwrap();
        let remote = RemoteQueue::new(Named { owner: me, ..named(1, "\\QUEUES\\T") }, path);
        assert_eq!(write_remote(&remote, 1, 0, 0, 0, NEVER), ERROR_ACCESS_DENIED);
        assert_eq!(query_remote(&remote, NEVER), Err(ERROR_ACCESS_DENIED));
        assert_eq!(count(&l), 0);
    }

    /// Its handle in another program only writes, asks and closes; the
    /// other calls say so before they look at anything else.
    #[test]
    fn only_its_program_reads_a_queue() {
        let l = super::super::Loader::new_mock();
        let theirs = RemoteQueue::new(named(1, "\\QUEUES\\T"), PathBuf::from("/nowhere"));
        let hq = l.shared.queue_mgr.lock_or_recover().open_remote(theirs);
        assert_eq!(l.dos_read_queue(hq, 0, 0x3000, 0x3004, 0, 2, 0, 0), ERROR_QUE_PROC_NOT_OWNED);
        assert_eq!(l.dos_peek_queue(hq, 0, 0x3000, 0x3004, 0x3008, 2, 0, 0), ERROR_QUE_PROC_NOT_OWNED);
        assert_eq!(l.dos_purge_queue(hq), ERROR_QUE_PROC_NOT_OWNED);
        assert_eq!(l.dos_close_queue(hq), NO_ERROR);
        assert_eq!(l.dos_purge_queue(hq), ERROR_QUE_INVALID_HANDLE);
    }

    /// Code review 2026-12-08: idle writers no longer hold an owner's
    /// serving threads. One writer process gets at most `per_writer`
    /// connections; an idle one is closed after `idle`, its place free
    /// again; and a writer whose connection the owner closed sends its next
    /// request on a new one, put in once.
    #[test]
    fn idle_and_excess_writers_are_let_go() {
        let dir = tempfile::tempdir().unwrap();
        let (l, me) = owner_in(dir.path());
        let path = socket_path(dir.path(), me.pid);
        let idle = Duration::from_millis(300);
        start_listener_with(&l.shared, path.clone(), Limits { total: 4, per_writer: 2, per_namespace: 4, idle }).unwrap();
        let named = Named { owner: me, os2pid: 42, package: NO_PACKAGE.into(), serial: 1, name: "\\QUEUES\\T".into() };
        let write = Request { op: OP_WRITE, event: 1, len: 0, addr: 0, priority: 0, serial: 1, name: named.name.clone() };
        // Two idle connections of this process take its places.
        let held: Vec<UnixStream> = (0..2).map(|_| UnixStream::connect(&path).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(100));
        let third = RemoteQueue::new(named.clone(), path.clone());
        assert_eq!(third.ask(&write, NEVER), Err(ERROR_QUE_INVALID_HANDLE), "no third place for one process");
        assert_eq!(count(&l), 0);
        // The owner closes them once idle.
        for mut s in held {
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let mut b = [0u8; 1];
            assert_eq!(s.read(&mut b).unwrap(), 0, "closed by the owner");
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(third.ask(&write, NEVER), Ok((NO_ERROR, 0)), "its places free again");
        // Its connection goes idle and is closed; the next request goes on a
        // new one, once.
        std::thread::sleep(idle * 3);
        assert_eq!(third.ask(&write, NEVER), Ok((NO_ERROR, 0)));
        assert_eq!(count(&l), 2, "each element once");
    }

    /// Code review 2026-12-08: a request whose answer is late is not sent
    /// again (the owner may have taken it: an element put in twice), and a
    /// writer waiting for an answer stops when its thread ends.
    #[test]
    fn a_late_answer_is_not_asked_twice_and_a_wait_can_stop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slow.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let me = Identity { pid: std::process::id(), start: 0 };
        // An owner that reads requests and never answers.
        let seen = Arc::new(Mutex::new(Vec::<usize>::new()));
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            for (i, s) in listener.incoming().enumerate() {
                let Ok(mut s) = s else { break };
                let log = Arc::clone(&log);
                std::thread::spawn(move || {
                    while recv_frame(&mut s, 1024).is_ok() { log.lock_or_recover().push(i); }
                });
            }
        });
        let named = Named { owner: me, os2pid: 1, package: NO_PACKAGE.into(), serial: 1, name: "\\QUEUES\\T".into() };
        let write = Request { op: OP_WRITE, event: 1, len: 0, addr: 0, priority: 0, serial: 1, name: named.name.clone() };
        let slow = RemoteQueue::new(named.clone(), path.clone()).with_reply_timeout(Duration::from_millis(300));
        assert_eq!(slow.ask(&write, NEVER), Err(ERROR_QUE_INVALID_HANDLE));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(*seen.lock_or_recover(), [0], "sent once, on one connection");

        let waiting = RemoteQueue::new(named, path).with_reply_timeout(Duration::from_secs(30));
        let started = std::time::Instant::now();
        assert_eq!(waiting.ask(&write, &|| started.elapsed() > Duration::from_millis(200)), Err(ERROR_INTERRUPT));
        assert!(started.elapsed() < Duration::from_secs(5), "stopped, not timed out");
    }

    /// A handle reaches the queue it was opened for, not a later one of its
    /// name (CP Reference: `ERROR_QUE_INVALID_HANDLE` once the server
    /// closed it; it put its elements into the new one).
    #[test]
    fn an_old_handle_does_not_reach_a_new_queue_of_the_name() {
        const NAME: &str = "\\QUEUES\\T";
        let dir = tempfile::tempdir().unwrap();
        let (l, me) = owner_in(dir.path());
        let path = dir.path().join("q.sock");
        start_listener(&l.shared, path.clone()).unwrap();
        let open = |serial| RemoteQueue::new(Named { owner: me, serial, ..named(42, NAME) }, path.clone());
        let old = open(1);
        assert_eq!(write_remote(&old, 1, 0, 0, 0, NEVER), NO_ERROR);
        {
            let mut queues = l.shared.queue_mgr.lock_or_recover();
            let h = queues.find_by_name(NAME).unwrap();
            queues.close(h);
            queues.create_named(NAME, QUE_FIFO).unwrap();
        }
        assert_eq!(write_remote(&old, 2, 0, 0, 0, NEVER), ERROR_QUE_INVALID_HANDLE);
        assert_eq!(query_remote(&old, NEVER), Err(ERROR_QUE_INVALID_HANDLE));
        assert_eq!(count(&l), 0, "nothing in the new one");
        let new = open(2);
        assert_eq!((write_remote(&new, 3, 0, 0, 0, NEVER), query_remote(&new, NEVER)), (NO_ERROR, Ok(1)));
    }

    fn in_package(pid: u32, package: &str, name: &str) -> Named {
        Named { package: package.into(), ..named(pid, name) }
    }

    /// Code review 2026-12-08, round 2: the bound fits the longest line
    /// (with a package ID), a name that would take the table past it is
    /// refused, and an ID that is no table field is an unknown package.
    #[test]
    fn the_table_stays_within_its_bound() {
        let longest = Named {
            owner: Identity { pid: u32::MAX, start: u64::MAX }, os2pid: u32::MAX,
            package: "p".repeat(MAX_ID), serial: u64::MAX, name: format!("{QUEUE_NAME_PREFIX}{}", "N".repeat(MAX_QUEUE_NAME - QUEUE_NAME_PREFIX.len())),
        };
        assert_eq!(format_table(std::slice::from_ref(&longest)).len(), MAX_LINE_BYTES, "the longest line fits exactly");
        assert_eq!(parse_table(&format_table(std::slice::from_ref(&longest))), std::slice::from_ref(&longest));
        // Every owner and package at its limit, every line the longest: the
        // table still fits (`add_named` also refuses a name that would not).
        let mut full = Vec::new();
        for i in 0..MAX_TABLE_QUEUES as u32 {
            let mut e = longest.clone();
            e.owner.pid = i / MAX_QUEUES_PER_OWNER as u32;
            e.package = format!("{:0>width$}", i / MAX_QUEUES_PER_PACKAGE as u32, width = MAX_ID);
            e.name = format!("{QUEUE_NAME_PREFIX}{i:N>width$}", width = MAX_QUEUE_NAME - QUEUE_NAME_PREFIX.len());
            assert_eq!(add_named(&mut full, e), Ok(()));
        }
        assert!(format_table(&full).len() <= MAX_TABLE_BYTES);
        assert_eq!(add_named(&mut full, named(7, "\\QUEUES\\NEW")), Err(ERROR_QUE_NO_MEMORY));
        assert_eq!(full.len(), MAX_TABLE_QUEUES, "nothing added, nothing pushed out");
        // A package ID that is no table field.
        assert_eq!(package_tag(Some(&"a".repeat(MAX_ID + 1))), UNKNOWN_PACKAGE);
        assert_eq!(package_tag(Some("org.ex ample")), UNKNOWN_PACKAGE);
        assert_eq!(package_tag(Some(NO_PACKAGE)), UNKNOWN_PACKAGE, "not outside packages");
        assert!(parse_table(format!("1 2 3 {} \\QUEUES\\A\n", "p".repeat(MAX_ID + 1)).as_bytes()).is_empty());
    }

    /// Code review 2026-12-08, round 2: an oversize table is not read as
    /// empty and written over (that dropped every live owner's name): a
    /// new name is refused and the table kept.
    #[test]
    fn an_oversize_table_refuses_new_names_and_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (l, me) = owner_in(dir.path());
        *l.shared.npipes.lock_or_recover() = super::super::npipe::NamedPipes::new(super::super::npipe::PipeDir::at(dir.path().join("p")));
        let path = dir.path().join("s").join(QUEUE_TABLE);
        let mine = format_table(&[Named { owner: me, os2pid: 42, package: NO_PACKAGE.into(), serial: 1, name: "\\QUEUES\\KEEP".into() }]);
        let mut big = mine.clone();
        big.resize(MAX_TABLE_BYTES + 1, b'#');
        std::fs::write(&path, &big).unwrap();
        assert_eq!(l.register_queue("\\QUEUES\\NEW", 1), Err(ERROR_QUE_NO_MEMORY));
        l.unregister_queue("\\QUEUES\\KEEP", 1);
        assert_eq!(std::fs::read(&path).unwrap(), big, "neither written over nor removed");
        // Within its bound again: names are taken.
        std::fs::write(&path, &mine).unwrap();
        assert_eq!(l.register_queue("\\QUEUES\\NEW", 1), Ok(()));
        let names: Vec<String> = parse_table(&std::fs::read(&path).unwrap()).into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["\\QUEUES\\KEEP", "\\QUEUES\\NEW"]);
        // Closed: by its number, so a new one of the name is left.
        let left = |serial| {
            l.unregister_queue("\\QUEUES\\NEW", serial);
            parse_table(&std::fs::read(&path).unwrap()).len()
        };
        assert_eq!((left(2), left(1)), (2, 1));
    }

    /// Code review 2026-12-08, round 2: one package's processes together
    /// record at most `MAX_QUEUES_PER_PACKAGE` names, so it cannot fill the
    /// session's table; other packages and programs outside packages still
    /// record theirs.
    #[test]
    fn a_package_records_at_most_its_quota() {
        let mut t = Vec::new();
        for i in 0..MAX_QUEUES_PER_PACKAGE as u32 {
            let owner = 100 + i / MAX_QUEUES_PER_OWNER as u32;
            assert_eq!(add_named(&mut t, in_package(owner, "org.example.p", &format!("\\QUEUES\\P{i}"))), Ok(()));
        }
        assert_eq!(add_named(&mut t, in_package(999, "org.example.p", "\\QUEUES\\MORE")), Err(ERROR_QUE_NO_MEMORY),
                   "a new process of the package: still its package's quota");
        assert_eq!(add_named(&mut t, in_package(999, "org.example.q", "\\QUEUES\\MORE")), Ok(()), "another package's");
        for i in 0..MAX_QUEUES_PER_OWNER as u32 * 3 {
            assert_eq!(add_named(&mut t, named(2000 + i / MAX_QUEUES_PER_OWNER as u32, &format!("\\QUEUES\\O{i}"))), Ok(()),
                       "programs outside packages: no package quota");
        }
        const { assert!(MAX_QUEUES_PER_PACKAGE * 4 <= MAX_TABLE_QUEUES) };
    }

    /// Code review 2026-12-08, round 2: the owner's side of `may_reach`.
    /// An owner outside packages refuses a writer in another mount
    /// namespace (a package's); the same namespace, or one that cannot be
    /// told, leaves the writer's own check. The listener refuses such a
    /// writer's records.
    #[test]
    fn an_owner_outside_packages_refuses_a_writer_in_another_namespace() {
        let (a, b) = (Some((1, 10)), Some((1, 11)));
        assert!(owner_serves(NO_PACKAGE, a, a, None));
        assert!(!owner_serves(NO_PACKAGE, a, b, None), "a package's process");
        assert!(owner_serves(NO_PACKAGE, a, None, None) && owner_serves(NO_PACKAGE, None, b, None), "cannot be told");
        assert!(owner_serves("org.example.p", a, b, None), "a package's owner: a program outside packages may reach it");
        assert!(owner_serves("org.example.p", a, a, None));
        // A writer's package record decides (ADR-0172 addendum 2026-12-10,
        // part 2): an owner inside a package refuses another package's
        // writer even in another namespace, and serves its own package's.
        assert!(!owner_serves("org.example.p", a, b, Some("org.example.q")), "another package's writer");
        assert!(owner_serves("org.example.p", a, b, Some("org.example.p")), "its own package's");
        assert!(!owner_serves(NO_PACKAGE, a, a, Some("org.example.q")), "a recorded package's writer, unconfined owner");
        let own = mount_namespace(std::process::id());
        assert!(own.is_some(), "this process's own namespace");
        assert_eq!(mount_namespace(std::process::id()), own, "the same each time");
    }

    /// Code review 2026-12-08, round 2: a thread waiting for the connection
    /// that another of its process's threads uses stops when it is killed,
    /// rather than waiting behind that exchange.
    #[test]
    fn a_wait_for_the_connection_can_stop() {
        let dir = tempfile::tempdir().unwrap();
        let named = Named { owner: Identity { pid: std::process::id(), start: 0 }, os2pid: 1, package: NO_PACKAGE.into(), serial: 1, name: "\\QUEUES\\T".into() };
        let q = RemoteQueue::new(named.clone(), dir.path().join("none.sock")).with_reply_timeout(Duration::from_secs(30));
        let write = Request { op: OP_WRITE, event: 1, len: 0, addr: 0, priority: 0, serial: 1, name: named.name };
        let held = q.conn.lock_or_recover();
        let started = std::time::Instant::now();
        std::thread::scope(|sc| {
            let waiter = sc.spawn(|| q.ask(&write, &|| started.elapsed() > Duration::from_millis(200)));
            assert_eq!(waiter.join().unwrap(), Err(ERROR_INTERRUPT));
        });
        assert!(started.elapsed() < Duration::from_secs(5), "stopped while the lock was held");
        drop(held);
        assert_eq!(q.ask(&write, NEVER), Err(ERROR_QUE_INVALID_HANDLE), "free again: it tries, no owner");
    }

    #[test]
    fn writer_places_are_counted_per_process() {
        let limits = Limits { total: 3, per_writer: 2, per_namespace: 3, idle: WRITER_IDLE };
        let mut s = Serving::default();
        assert!(s.take(1, None, limits) && s.take(1, None, limits));
        assert!(!s.take(1, None, limits), "its own limit");
        assert!(s.take(2, None, limits));
        assert!(!s.take(3, None, limits), "the owner's limit");
        s.give(1, None);
        assert!(s.take(3, None, limits));
        s.give(9, None);
        assert_eq!(s.by_writer.values().sum::<usize>(), 3);
    }

    /// ADR-0172 addendum 2026-12-10: the processes of one other mount
    /// namespace (a package's) share `per_namespace` places, however many
    /// they are; another namespace's and the owner's own are not held up.
    #[test]
    fn a_namespaces_processes_share_their_places() {
        let limits = Limits { total: 64, per_writer: 8, per_namespace: 3, idle: WRITER_IDLE };
        let (pkg, other) = (Some((1, 10)), Some((1, 11)));
        let mut s = Serving::default();
        for peer in 100..103 { assert!(s.take(peer, pkg, limits), "{peer}"); }
        assert!(!s.take(103, pkg, limits), "a fourth process of that namespace");
        assert!(s.take(200, other, limits), "another namespace");
        assert!(s.take(300, None, limits), "the owner's own namespace");
        s.give(100, pkg);
        assert!(s.take(103, pkg, limits), "a place given back");
        assert_eq!(s.by_namespace.get(&(1, 10)), Some(&3));
    }

    /// ADR-0172 addendum 2026-12-10: a package recording a name first does
    /// not keep a process outside packages from it, nor catch the clients
    /// outside packages; a package's own processes still find their own.
    #[test]
    fn a_package_cannot_take_a_servers_name_first() {
        let mut t = vec![in_package(5, "org.example.squat", "\\QUEUES\\SERVER")];
        assert_eq!(add_named(&mut t, named(6, "\\QUEUES\\server")), Ok(()), "the server outside packages records it");
        assert_eq!(add_named(&mut t, in_package(7, "org.example.other", "\\QUEUES\\SERVER")), Err(ERROR_QUE_DUPLICATE),
                   "another package does not");
        assert_eq!(add_named(&mut t, named(8, "\\QUEUES\\SERVER")), Err(ERROR_QUE_DUPLICATE),
                   "nor a second process outside packages");
        let mut later = vec![named(6, "\\QUEUES\\SERVER")];
        assert_eq!(add_named(&mut later, in_package(5, "org.example.squat", "\\QUEUES\\SERVER")), Err(ERROR_QUE_DUPLICATE),
                   "a package cannot take a name a process outside packages holds");
        assert_eq!(choose_holder(NO_PACKAGE, t.clone()).map(|e| e.owner.pid), Some(6), "clients outside packages reach the server");
        assert_eq!(choose_holder("org.example.squat", t.clone()).map(|e| e.owner.pid), Some(5), "the package its own");
        assert_eq!(choose_holder("org.example.other", t.clone()), None, "another package neither");
        assert_eq!(choose_holder(NO_PACKAGE, vec![in_package(5, "org.example.squat", "\\QUEUES\\SERVER")]).map(|e| e.owner.pid),
                   Some(5), "a package's queue alone is still reached from outside");
    }
}
