// SPDX-License-Identifier: GPL-3.0-or-later
//
// Named pipes (`DosCreateNPipe`, `DosOpen("\PIPE\…")` …): the model and its
// host transport. The OS/2 calls on top of it are in `npipe_api.rs`.
//
// Every named-pipe connection is a host `AF_UNIX` stream socket pair
// carrying frames (`[kind u8][len u32 LE][payload]`): one frame per message
// of a message pipe, chunks of a byte pipe, the server's "disconnect", or
// what an end says as it closes with data it never read.
// Each end drains its socket into a local queue of messages (`Rx`), which
// gives message reads, `ERROR_MORE_DATA` remainders and `DosPeekNPipe`.
//
// A pipe name lives in a session directory (`PipeDir`, mode 0700, shared
// with the child processes through `WARPINE_PIPE_DIR`): the server process
// listens on a socket file named after a hash of the pipe name, and an
// accept thread hands each connecting client to a listening instance. So
// clients in the same Warpine process and in its child processes (separate
// Warpine processes) reach the pipe the same way; other host processes and
// other Warpine sessions do not see it.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use log::{debug, warn};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::npipe_unread::{Unread, Writer};
use crate::desktop::transport::Conn as PacketConn;

/// The environment variable that names the session's pipe directory.
pub const PIPE_DIR_ENV: &str = "WARPINE_PIPE_DIR";
/// Frame kinds.
const FRAME_DATA: u8 = 0;
const FRAME_DISCONNECT: u8 = 1;
/// The end closes, and leaves data unread (an older Warpine takes the
/// unknown kind for the connection's end, which follows anyway).
const FRAME_UNREAD: u8 = 2;
const FRAME_HEADER: usize = 5;
/// The largest message (frame payload) Warpine sends or accepts.
pub const MAX_MESSAGE: usize = 1 << 20;
/// A raw message record's header: the length of the bytes that follow, a
/// little-endian USHORT (`DosRawReadNPipe` / `DosRawWriteNPipe`; unverified).
pub const RAW_HEADER: usize = 2;
/// The most bytes one raw record holds.
pub const RAW_RECORD_MAX: usize = u16::MAX as usize;
/// Byte pipes are sent in chunks of this size.
const BYTE_CHUNK: usize = 64 * 1024;
/// An end stops draining its socket once this much is queued.
const RX_CAP: usize = 4 << 20;
/// What a queued message takes beside its bytes.
const MESSAGE_COST: usize = std::mem::size_of::<Vec<u8>>();
/// The most bytes one look takes from a socket: more than fills the queue.
const MOST_AT_ONCE: usize = 2 * RX_CAP;
/// How long a blocked call sleeps before it looks at the process end.
const POLL_MS: i32 = 100;
/// How often a call that waits for the other end's reads looks: soon at
/// first, then less and less.
const READ_LOOK_MS: std::ops::RangeInclusive<i32> = 1..=16;
/// Default `DosWaitNPipe` timeout of a pipe created with 0 (CP Reference).
pub const DEFAULT_WAIT_MS: u32 = 50;
/// Longest pipe name accepted (`\PIPE\` included).
pub const MAX_PIPE_NAME: usize = 260;
/// How long the end of the process waits for frames still being sent.
const LAST_FRAMES_WAIT: Duration = Duration::from_secs(1);
/// The threads that send the rest of a frame ([`Conn::flush_tail_in_background`]).
static TAILS: AtomicU32 = AtomicU32::new(0);

/// The process ends: wait a moment for what its calls counted as written.
fn wait_for_last_frames() {
    let deadline = Instant::now() + LAST_FRAMES_WAIT;
    while TAILS.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The handshake's request kinds.
const REQ_OPEN: u8 = b'O';
/// The longest client program path an open request carries (an OS/2
/// path, `CCHMAXPATH`).
const MAX_CLIENT_PROGRAM: usize = 260;
const REQ_WAIT: u8 = b'W';
/// Handshake statuses.
const REPLY_OK: u8 = 0;
const REPLY_BUSY: u8 = 1;
const REPLY_NOT_FOUND: u8 = 2;
/// What follows `REPLY_BUSY` to an open: every instance has its client, or
/// one waits for its server's `DosConnectNPipe`.
const BUSY_TAKEN: u8 = 0;
const BUSY_NOT_LISTENING: u8 = 1;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// `poll(2)` one descriptor for `events` up to `ms`; true when ready.
fn poll_fd(fd: RawFd, events: i16, ms: i32) -> bool {
    poll_revents(fd, events, ms) != 0
}

/// `poll(2)` one descriptor for `events` up to `ms`; the events that came
/// (0 on a timeout or an error).
pub fn poll_revents(fd: RawFd, events: i16, ms: i32) -> i16 {
    let mut p = libc::pollfd { fd, events, revents: 0 };
    // SAFETY: `p` is one valid pollfd for the duration of the call.
    let n = unsafe { libc::poll(&mut p, 1, ms) };
    if n > 0 { p.revents } else { 0 }
}

/// Let a socket whose buffer is full take a little more: the last frame of
/// a connection that ends (the host doubles what it is given).
fn more_room(sock: &UnixStream) {
    let bytes: libc::c_int = 1 << 20;
    // SAFETY: setsockopt reads one c_int at `bytes`, which outlives the call.
    unsafe {
        libc::setsockopt(sock.as_raw_fd(), libc::SOL_SOCKET, libc::SO_SNDBUF,
                         (&raw const bytes).cast(), std::mem::size_of::<libc::c_int>() as libc::socklen_t);
    }
}

/// Whether `name` is a local pipe name (`\PIPE\` followed by something).
pub fn is_pipe_name(name: &str) -> bool {
    let n = name.replace('/', "\\");
    // `get`, not slicing: byte 6 may lie inside a character decoded from
    // the codepage (code review 2026-12-04: "C:\\äöü.txt" panicked DosOpen).
    n.len() > 6 && n.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("\\PIPE\\")) && n.len() <= MAX_PIPE_NAME
}

/// The registry key of a pipe name: upper case, backslashes.
pub fn pipe_key(name: &str) -> String {
    name.replace('/', "\\").to_ascii_uppercase()
}

/// The socket file's name for the key: the first 64 bits of its SHA-256.
/// A cryptographic hash, so no program can make a name whose socket
/// stands where another pipe's would and keep that pipe from being made
/// (review finding 12: FNV-1a collisions were easy to find); 64 bits keep
/// the session directory's file names (`npipe_dir.rs`).
fn name_hash(key: &str) -> u64 {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(key.as_bytes());
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(first)
}

// ── Session directory ────────────────────────────────────────────────────────

/// Asks for a session of a process's own rather than the login session's
/// (ADR-0163): `WARPINE_SESSION=private`.
pub const SESSION_ENV: &str = "WARPINE_SESSION";
pub const SESSION_PRIVATE: &str = "private";

/// The session directory under `base`: the login session's
/// (`warpine-pipes-<uid>`), or process `pid`'s own
/// (`warpine-pipes-<uid>-<pid>`).
fn session_dir_in(base: &std::path::Path, private: bool, pid: u32) -> PathBuf {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let prefix = super::npipe_dir::SESSION_PREFIX;
    base.join(if private { format!("{prefix}{uid}-{pid}") } else { format!("{prefix}{uid}") })
}

/// The suffix of the services directory's name (ADR-0167 amendment): the
/// session directory's path with it appended.
pub const SERVICES_SUFFIX: &str = "-services";

/// The services directory of session directory `session` (ADR-0167
/// amendment): beside it, where Warpine's own services keep their sockets
/// and locks (the message bus, the desktop server). A package's Landlock
/// rules grant its session directory, never this one, so a package's
/// process can make, replace or remove nothing in it; connecting to a
/// socket there needs no Landlock right.
pub fn services_dir(session: &std::path::Path) -> PathBuf {
    let mut name = session.as_os_str().to_owned();
    name.push(SERVICES_SUFFIX);
    PathBuf::from(name)
}

/// Remove services directory `dir` once it is empty, but never the login's:
/// its programs come and go, and the sandbox of one that runs holds to the
/// directory itself, not to one made later under its name. It goes with the
/// runtime directory, at the logout.
pub fn remove_services_dir(dir: &std::path::Path) {
    let login = session_of_services_dir(dir).is_some_and(|s| s.file_name() == session_dir_in(std::path::Path::new("/"), false, 0).file_name());
    // A failure is harmless: something is in it still.
    if !login { let _ = std::fs::remove_dir(dir); }
}

/// The session directory whose services directory is `services` (its name
/// without [`SERVICES_SUFFIX`]).
pub fn session_of_services_dir(services: &std::path::Path) -> Option<PathBuf> {
    let name = services.file_name()?.to_str()?.strip_suffix(SERVICES_SUFFIX)?;
    (!name.is_empty()).then(|| services.with_file_name(name))
}

/// [`services_dir`], made when missing (mode 0700) and checked to be a
/// real directory of this user closed to everyone else, as the session
/// directory is; `Err` for one that is not, or one this process may not
/// make (a package's, which uses it as it is).
pub fn ensure_services_dir(session: &std::path::Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let path = services_dir(session);
    match std::fs::DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) if std::fs::symlink_metadata(&path).is_err() => return Err(e),
        Err(_) => {}
    }
    let meta = std::fs::symlink_metadata(&path)?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(std::io::Error::other("the services directory is not private"));
    }
    Ok(path)
}

/// The directory that holds the session's pipe sockets. Its path is chosen
/// by the first Warpine process of a session and passed to child processes;
/// it is created (mode 0700) when first needed. Sockets are reached through
/// `/proc/self/fd/<dir>/…`, so a long directory path never exceeds the
/// socket path limit.
#[derive(Default)]
pub struct PipeDir {
    path: Option<PathBuf>,
    dir: Option<File>,
    /// This process's OS/2 id, as its member record gives it (ADR-0163
    /// addendum): set when the process starts, chosen here for a process
    /// without a Warpine parent.
    os2: super::npipe_dir::Os2Id,
    /// This process created the directory (and removes it when empty).
    created: bool,
    /// This process's record is in the directory (`npipe_dir.rs`).
    joined: bool,
}

/// Attempts to open a directory another process removes meanwhile.
const DIR_ATTEMPTS: usize = 8;

impl PipeDir {
    /// A directory at `path` (created when needed).
    pub fn at(path: PathBuf) -> Self {
        PipeDir { path: Some(path), dir: None, created: false, joined: false, os2: Default::default() }
    }

    /// The session's directory: `WARPINE_PIPE_DIR` (a Warpine parent's);
    /// else the login session's, one for every Warpine process of this user
    /// (ADR-0163), so independent programs share the desktop, the named
    /// pipes and the Workplace Shell; or, with `WARPINE_SESSION=private`, a
    /// new one for this process alone. Both under `$XDG_RUNTIME_DIR` (or the
    /// temporary directory).
    ///
    /// An input method engine's package has one of its own always
    /// (ADR-0215 stage 3).
    pub fn from_env() -> Self {
        Self::found(crate::input::engine::own_session())
    }

    /// The session's directory this process was started in: where the
    /// package starter is.
    pub fn started_in() -> Self { Self::found(false) }

    fn found(own_session: bool) -> Self {
        if !own_session && let Some(p) = std::env::var_os(PIPE_DIR_ENV).filter(|p| !p.is_empty()) {
            return Self::at(PathBuf::from(p));
        }
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let private = own_session || std::env::var_os(SESSION_ENV).is_some_and(|v| v == SESSION_PRIVATE);
        let path = session_dir_in(&base, private, std::process::id());
        // Remove what killed private sessions left behind (never the login
        // session's directory, whose name has no process id).
        let life: super::session_threads::LifeFn = std::sync::Arc::new(super::session_threads::proc_life);
        super::npipe_dir::sweep(&base, &path, &life);
        Self::at(path)
    }

    /// The directory's path (what child processes get).
    pub fn path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }

    /// Open (and create) the directory: it must be a real directory owned by
    /// this user and closed to everyone else.
    fn ensure(&mut self) -> std::io::Result<RawFd> {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
        if let Some(d) = &self.dir {
            // Still there (another process of the session may have removed
            // it once empty; then it is made again).
            if d.metadata().is_ok_and(|m| m.nlink() > 0) {
                return Ok(d.as_raw_fd());
            }
            self.dir = None;
        }
        let path = self.path.clone().ok_or_else(|| std::io::Error::other("no pipe directory"))?;
        let me = super::session_threads::Identity {
            pid: std::process::id(),
            start: super::session_threads::proc_start_time(std::process::id()).unwrap_or(0),
        };
        for _ in 0..DIR_ATTEMPTS {
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => self.created = true,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            let meta = std::fs::symlink_metadata(&path)?;
            // SAFETY: geteuid has no preconditions.
            let uid = unsafe { libc::geteuid() };
            if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
                return Err(std::io::Error::other("pipe directory is not private"));
            }
            let dir = std::fs::OpenOptions::new().read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(&path)?;
            // Record this process as a user, so that the directory is not
            // taken for a dead session's (`npipe_dir.rs`); a directory
            // removed while this process waited for its lock is made again.
            let life: super::session_threads::LifeFn = std::sync::Arc::new(super::session_threads::proc_life);
            let Some(id) = super::npipe_dir::join(&dir, &path, me, self.os2, &life)? else { continue };
            if let Some(id) = id { self.os2 = super::npipe_dir::Os2Id::Known(id); }
            self.joined = true;
            let fd = dir.as_raw_fd();
            self.dir = Some(dir);
            return Ok(fd);
        }
        Err(std::io::Error::other("pipe directory keeps disappearing"))
    }

    /// At the end of the process: remove this process's record, and the
    /// directory if this process made it and it is empty.
    fn remove_if_empty(&mut self) {
        if self.joined && let Some(p) = &self.path {
            let life: super::session_threads::LifeFn = std::sync::Arc::new(super::session_threads::proc_life);
            super::npipe_dir::leave(p, std::process::id(), &life);
            self.joined = false;
        }
        if self.created && let Some(p) = &self.path {
            // The id counter alone does not keep the directory.
            super::npipe_dir::drop_counter_if_alone(p);
            // Fails, harmlessly, while sockets of the session are in it.
            if !p.exists() || std::fs::remove_dir(p).is_ok() {
                self.created = false;
                self.dir = None;
                remove_services_dir(&services_dir(p));
            }
        }
    }

    /// This process's OS/2 id, `id`, for its member record.
    pub fn set_process_id(&mut self, id: u32) {
        self.os2 = super::npipe_dir::Os2Id::Known(id);
        // In the session already, recorded without one: recorded again.
        if self.dir.take().is_some() { let _ = self.ensure(); }
    }

    /// For a process without a Warpine parent: join the session, choosing
    /// its OS/2 id there (`PROCESS_ID` unless a live member has it, else the
    /// session's next free one); `None` when the directory cannot be used.
    pub fn claim_first_process_id(&mut self) -> Option<u32> {
        self.os2 = super::npipe_dir::Os2Id::First;
        // A package's process may be in the session already, to ask the
        // user about it: it joins again, now for an id.
        self.dir = None;
        self.ensure().ok()?;
        match self.os2 { super::npipe_dir::Os2Id::Known(id) => Some(id), _ => None }
    }

    /// A new OS/2 id for a child, unique in the session and not in `extra`;
    /// `None` when the directory cannot be used.
    pub fn next_process_id(&mut self, extra: &std::collections::HashSet<u32>) -> Option<u32> {
        let life: super::session_threads::LifeFn = std::sync::Arc::new(super::session_threads::proc_life);
        for _ in 0..DIR_ATTEMPTS {
            self.ensure().ok()?;
            let (dir, path) = (self.dir.as_ref()?, self.path.as_ref()?);
            match super::npipe_dir::take_process_id(dir, path, std::process::id(), extra, &life) {
                Ok(Some(id)) => return Some(id),
                Ok(None) => { self.dir = None; }
                Err(_) => return None,
            }
        }
        None
    }

    /// The socket path of pipe `key`.
    fn socket_path(&mut self, key: &str) -> std::io::Result<PathBuf> {
        let fd = self.ensure()?;
        Ok(PathBuf::from(format!("/proc/self/fd/{fd}/np-{:016x}", name_hash(key))))
    }
}

// ── A connection end ─────────────────────────────────────────────────────────

/// Data received on an end and not yet read.
#[derive(Default)]
struct Rx {
    /// Bytes of a frame not yet complete.
    raw: Vec<u8>,
    /// Complete messages (byte pipes: chunks).
    msgs: VecDeque<Vec<u8>>,
    /// Bytes of the front message already read.
    front_off: usize,
    /// Unread bytes in `msgs`.
    bytes: usize,
    /// The peer closed its end.
    eof: bool,
    /// The server disconnected the pipe (`DosDisConnectNPipe`).
    disconnected: bool,
    /// The peer closed its end with data in it that it had not read.
    unread_there: bool,
    /// This is a server's end: nobody disconnects it.
    is_servers: bool,
    /// Another process has this end too (a child inherits a client's), so
    /// this one's close is not the connection's. What this one took from the
    /// socket nobody else can read: at its close that counts as read.
    shared: bool,
    /// Messages read since the count of them was last told
    /// ([`Conn::tell_read`]).
    taken: usize,
}

impl Rx {
    /// Take complete frames out of `raw`.
    fn parse(&mut self) {
        let mut at = 0;
        while self.raw.len() - at >= FRAME_HEADER {
            let kind = self.raw[at];
            let len = u32::from_le_bytes(self.raw[at + 1..at + 5].try_into().unwrap()) as usize;
            if len > MAX_MESSAGE || kind > FRAME_UNREAD {
                // Not a Warpine peer: treat as the end of the connection.
                self.eof = true;
                self.raw.clear();
                return;
            }
            if self.raw.len() - at < FRAME_HEADER + len {
                break;
            }
            let body = self.raw[at + FRAME_HEADER..at + FRAME_HEADER + len].to_vec();
            at += FRAME_HEADER + len;
            if kind == FRAME_DATA {
                self.bytes += body.len();
                self.msgs.push_back(body);
            } else if kind == FRAME_UNREAD {
                self.unread_there = true;
            } else {
                // Unread data is lost (DosDisConnectNPipe).
                self.msgs.clear();
                self.front_off = 0;
                self.bytes = 0;
                self.disconnected = true;
            }
        }
        self.raw.drain(..at);
    }

    /// The server disconnected this end. It says so with a frame; where
    /// that had no room any more, the connection ends within one, which is
    /// known once the whole ones are read. A client that ends within one has
    /// died in a write: to the server it is closed as any other.
    fn cut_off(&self) -> bool {
        self.disconnected || (!self.is_servers && self.eof && !self.raw.is_empty() && self.msgs.is_empty())
    }

    /// Whether no more is taken from the socket before some is read. An
    /// empty message counts for what it takes here: a peer that sent them
    /// without end filled this process's memory.
    fn is_full(&self) -> bool {
        !self.msgs.is_empty() && self.bytes + self.msgs.len() * MESSAGE_COST >= RX_CAP
    }

    /// The first `n` messages are read.
    fn pop_read(&mut self, n: usize) {
        self.msgs.drain(..n);
        self.taken += n;
    }

    /// Unread bytes of the front message.
    fn front_left(&self) -> usize {
        self.msgs.front().map_or(0, |m| m.len() - self.front_off)
    }

    /// Read up to `max` bytes: one message (`message`), else across messages.
    /// Returns the bytes and whether the message has more.
    fn take(&mut self, max: usize, message: bool, consume: bool) -> (Vec<u8>, bool) {
        let mut out = Vec::new();
        if message {
            let Some(front) = self.msgs.front() else { return (out, false) };
            let left = &front[self.front_off..];
            let n = left.len().min(max);
            out.extend_from_slice(&left[..n]);
            let more = n < left.len();
            if consume {
                self.bytes -= n;
                if more { self.front_off += n } else { self.pop_read(1); self.front_off = 0; }
            }
            return (out, more);
        }
        let mut off = self.front_off;
        let mut idx = 0;
        while out.len() < max && idx < self.msgs.len() {
            let m = &self.msgs[idx];
            let n = (m.len() - off).min(max - out.len());
            out.extend_from_slice(&m[off..off + n]);
            off += n;
            if off == m.len() { idx += 1; off = 0; }
        }
        if consume {
            self.bytes -= out.len();
            self.pop_read(idx);
            self.front_off = off;
        }
        (out, false)
    }

    /// Take messages as raw records (`[len u16 LE][bytes]`) up to `max`
    /// bytes. A record holds at most [`RAW_RECORD_MAX`] bytes, so a longer
    /// message continues in the next record. When even the first record
    /// does not fit, its first part goes in a shorter record and the
    /// result says there is more (nothing when `max` cannot hold a header).
    fn take_raw(&mut self, max: usize) -> (Vec<u8>, bool) {
        let mut out = Vec::new();
        while let Some(front) = self.msgs.front() {
            let room = max - out.len();
            if room <= RAW_HEADER {
                return (out, true);
            }
            let left = &front[self.front_off..];
            let whole = left.len().min(RAW_RECORD_MAX);
            let n = whole.min(room - RAW_HEADER);
            if n < whole && !out.is_empty() {
                // Only the first record may be cut.
                return (out, true);
            }
            out.extend_from_slice(&(n as u16).to_le_bytes());
            out.extend_from_slice(&left[..n]);
            self.bytes -= n;
            if n == left.len() { self.pop_read(1); self.front_off = 0; } else { self.front_off += n; }
            if n < whole {
                return (out, true);
            }
        }
        (out, false)
    }
}

/// What a read returned: the data, whether the message has more
/// (`ERROR_MORE_DATA`), and whether there is no data because the other end
/// is gone (an empty message is none either).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReadOut {
    pub data: Vec<u8>,
    pub more: bool,
    pub end: bool,
}

/// What `DosPeekNPipe` sees on an end.
#[derive(Debug, PartialEq, Eq)]
pub struct PeekOut {
    pub data: Vec<u8>,
    /// Unread bytes in the pipe.
    pub bytes: usize,
    /// Messages in the pipe.
    pub messages: usize,
    /// Unread bytes of the current message.
    pub current: usize,
}

/// One end of a named-pipe connection.
pub struct Conn {
    sock: UnixStream,
    /// What each end wrote and the other has not read.
    unread: Unread,
    rx: Mutex<Rx>,
    /// Held while sending; holds the unsent rest of a frame whose writer
    /// was interrupted in its middle (ADR-0093), sent before anything else.
    tx: Mutex<Vec<u8>>,
    /// A thread sends that rest ([`Conn::flush_tail_in_background`]).
    flushing: std::sync::atomic::AtomicBool,
    /// A write found the socket full: a pipe semaphore is posted once
    /// there is room again (`npipe_sem.rs`).
    pub write_blocked: std::sync::atomic::AtomicBool,
    /// [`Self::disconnect`] waits for `tx`: a blocked writer gives up.
    ending: std::sync::atomic::AtomicBool,
}

impl Conn {
    /// The client's end, with the counter its server made.
    pub fn new(sock: UnixStream, unread: Unread) -> std::io::Result<Self> {
        sock.set_nonblocking(true)?;
        Ok(Conn { sock, unread, rx: Mutex::new(Rx::default()), tx: Mutex::new(Vec::new()),
                  flushing: std::sync::atomic::AtomicBool::new(false),
                  write_blocked: std::sync::atomic::AtomicBool::new(false),
                  ending: std::sync::atomic::AtomicBool::new(false) })
    }

    /// The server's end of a client that came.
    pub fn servers(sock: UnixStream, unread: Unread) -> std::io::Result<Self> {
        let conn = Self::new(sock, unread)?;
        conn.rx.lock_or_recover().is_servers = true;
        Ok(conn)
    }

    /// The end a child inherited, which its parent may hold as well.
    pub fn inherited(sock: UnixStream, unread: Unread) -> std::io::Result<Self> {
        let conn = Self::new(sock, unread)?;
        conn.rx.lock_or_recover().shared = true;
        Ok(conn)
    }

    /// Unread bytes on this end and whether the peer closed or the server
    /// disconnected (what a pipe semaphore reports).
    pub fn watch_state(&self) -> (usize, bool) {
        let mut rx = self.rx.lock_or_recover();
        self.drain_locked(&mut rx);
        (rx.bytes, rx.eof || rx.disconnected)
    }

    /// The peer closed its end, or does in a moment (tests): a process that
    /// another test starts has a copy of every socket until it runs.
    #[cfg(test)]
    pub fn hears_the_close(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.peer_closed() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(1)); }
        self.peer_closed()
    }

    /// A connected pair, the server's end first (tests).
    #[cfg(test)]
    pub fn pair() -> (Arc<Conn>, Arc<Conn>) {
        let (a, b) = Self::pair_over(UnixStream::pair().unwrap());
        (Arc::new(a), Arc::new(b))
    }

    /// The same over `socks` (tests).
    #[cfg(test)]
    fn pair_over(socks: (UnixStream, UnixStream)) -> (Conn, Conn) {
        let unread = Unread::new().unwrap();
        (Conn::servers(socks.0, unread.try_clone().unwrap()).unwrap(), Conn::new(socks.1, unread).unwrap())
    }

    pub fn raw_fd(&self) -> RawFd {
        self.sock.as_raw_fd()
    }

    /// Duplicates of the socket and of the counter (for a child process;
    /// close-on-exec).
    pub fn try_clone_end(&self) -> std::io::Result<(UnixStream, Unread)> {
        let end = (self.sock.try_clone()?, self.unread.try_clone()?);
        self.rx.lock_or_recover().shared = true;
        Ok(end)
    }

    /// Which end this is.
    fn side(rx: &Rx) -> Writer { if rx.is_servers { Writer::Server } else { Writer::Client } }

    /// Count what was just taken out of `rx` as read.
    fn tell_read(&self, rx: &mut Rx) {
        self.unread.done(Self::side(rx).other(), std::mem::take(&mut rx.taken));
    }

    /// Send a data frame with `send`, counted as unread from before it is
    /// out; not when it did not go (`gone` says so of what `send` returned).
    fn counted<T>(&self, send: impl FnOnce() -> T, gone: impl FnOnce(&T) -> bool) -> T {
        let me = Self::side(&self.rx.lock_or_recover());
        self.unread.sent(me);
        let sent = send();
        if !gone(&sent) { self.unread.done(me, 1); }
        sent
    }

    /// Wait until the other end has read all that was written to this one
    /// (`DosResetBuffer`): `ERROR_DISCARDED` when it closed without, and
    /// `ERROR_PIPE_NOT_CONNECTED` when the server disconnected (both
    /// Warpine's choice: the page has no error for it); `ERROR_INTERRUPT`
    /// as `interrupt` says.
    pub fn wait_until_read(&self, interrupt: &dyn Fn() -> bool) -> Result<(), u32> {
        let me = Self::side(&self.rx.lock_or_recover());
        let mut look = *READ_LOOK_MS.start();
        loop {
            // Asked before the count: a last read comes before the close.
            let hung_up = poll_revents(self.raw_fd(), 0, 0) & libc::POLLHUP != 0;
            if self.unread.left(me) == 0 { return Ok(()); }
            if self.ending.load(Ordering::Acquire) { return Err(ERROR_PIPE_NOT_CONNECTED); }
            if hung_up { return Err(if self.ended_by_disconnect() { ERROR_PIPE_NOT_CONNECTED } else { ERROR_DISCARDED }); }
            if interrupt() { return Err(ERROR_INTERRUPT); }
            poll_fd(self.raw_fd(), 0, look);
            look = (look * 2).min(*READ_LOOK_MS.end());
        }
    }

    /// Whether the connection, which is over, was ended by the server's
    /// `DosDisConnectNPipe`. Its frame comes after all data, so that is
    /// taken first, also by a full queue: no more comes. Not from a socket
    /// that another process has too, which may still read it there.
    fn ended_by_disconnect(&self) -> bool {
        let mut rx = self.rx.lock_or_recover();
        if !rx.shared { self.take_while(&mut rx, |_| true); }
        rx.cut_off()
    }

    /// Move what the socket holds into the queue (never blocks).
    fn drain_locked(&self, rx: &mut Rx) { self.take_while(rx, |rx| !rx.is_full()); }

    fn take_while(&self, rx: &mut Rx, room: impl Fn(&Rx) -> bool) {
        let mut buf = [0u8; 16 * 1024];
        let mut taken = 0;
        // Not for ever, whatever a peer that keeps up sends: the next call
        // goes on.
        while !rx.eof && room(rx) && taken < MOST_AT_ONCE {
            match (&self.sock).read(&mut buf) {
                Ok(0) => rx.eof = true,
                Ok(n) => { taken += n; rx.raw.extend_from_slice(&buf[..n]); rx.parse(); }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    // The host says so when the peer's socket still held data.
                    rx.unread_there |= e.kind() == ErrorKind::ConnectionReset;
                    rx.eof = true;
                }
            }
        }
    }

    pub fn drain(&self) {
        let mut rx = self.rx.lock_or_recover();
        self.drain_locked(&mut rx);
    }

    /// The peer closed its end.
    pub fn peer_closed(&self) -> bool {
        let mut rx = self.rx.lock_or_recover();
        self.drain_locked(&mut rx);
        rx.eof && !rx.cut_off()
    }

    /// The server disconnected the pipe.
    pub fn disconnected(&self) -> bool {
        let mut rx = self.rx.lock_or_recover();
        self.drain_locked(&mut rx);
        rx.cut_off()
    }

    /// The peer closed its end without reading all that was sent to it.
    pub fn peer_left_data(&self) -> bool {
        let mut rx = self.rx.lock_or_recover();
        self.drain_locked(&mut rx);
        rx.eof && rx.unread_there
    }

    /// Unread data waits on this end.
    pub fn has_unread(&self) -> bool {
        let mut rx = self.rx.lock_or_recover();
        self.drain_locked(&mut rx);
        rx.bytes > 0 || !rx.msgs.is_empty()
    }

    /// Read up to `max` bytes. A blocking read waits for a message (message
    /// read mode) or any data; at the peer's end it returns no data.
    /// `ERROR_NO_DATA` for a non-blocking read with nothing there;
    /// `ERROR_INTERRUPT` when `stop` says the process is ending.
    pub fn read(&self, max: usize, message: bool, nowait: bool, stop: &dyn Fn() -> bool) -> Result<ReadOut, u32> {
        loop {
            {
                let mut rx = self.rx.lock_or_recover();
                self.drain_locked(&mut rx);
                if !rx.msgs.is_empty() {
                    let (data, more) = rx.take(max, message, true);
                    self.tell_read(&mut rx);
                    return Ok(ReadOut { data, more, end: false });
                }
                if rx.eof || rx.disconnected {
                    return Ok(ReadOut { end: true, ..Default::default() });
                }
            }
            if nowait {
                return Err(ERROR_NO_DATA);
            }
            if stop() {
                return Err(ERROR_INTERRUPT);
            }
            poll_fd(self.raw_fd(), libc::POLLIN, POLL_MS);
        }
    }

    /// Read message records raw ([`Rx::take_raw`]); waits, ends and
    /// errors as [`Self::read`].
    pub fn read_raw(&self, max: usize, nowait: bool, stop: &dyn Fn() -> bool) -> Result<ReadOut, u32> {
        loop {
            {
                let mut rx = self.rx.lock_or_recover();
                self.drain_locked(&mut rx);
                if !rx.msgs.is_empty() {
                    let (data, more) = rx.take_raw(max);
                    self.tell_read(&mut rx);
                    return Ok(ReadOut { data, more, end: false });
                }
                if rx.eof || rx.disconnected {
                    return Ok(ReadOut { end: true, ..Default::default() });
                }
            }
            if nowait {
                return Err(ERROR_NO_DATA);
            }
            if stop() {
                return Err(ERROR_INTERRUPT);
            }
            poll_fd(self.raw_fd(), libc::POLLIN, POLL_MS);
        }
    }

    /// Look at the data without taking it.
    pub fn peek(&self, max: usize, message: bool) -> PeekOut {
        let mut rx = self.rx.lock_or_recover();
        self.drain_locked(&mut rx);
        let (data, _) = rx.take(max, message, false);
        PeekOut { data, bytes: rx.bytes, messages: rx.msgs.len(), current: rx.front_left() }
    }

    /// Send `frame` without waiting: all of it, or nothing when the socket
    /// is full (`Ok(false)`). What the socket has no room for once it took a
    /// part goes later, in order ([`Self::flush_tail_in_background`]): a
    /// non-blocking `DosWrite` transfers a message whole or not at all.
    fn send_all_or_nothing(self: &Arc<Self>, frame: &[u8]) -> Result<bool, u32> {
        let mut tail = self.tx.lock_or_recover();
        if !tail.is_empty() {
            let sent = self.send_now(&tail)?;
            tail.drain(..sent);
            if !tail.is_empty() { return Ok(false); }
        }
        let sent = self.send_now(frame)?;
        if sent == 0 { return Ok(false); }
        if sent < frame.len() {
            tail.extend_from_slice(&frame[sent..]);
            drop(tail);
            self.flush_tail_in_background();
        }
        Ok(true)
    }

    /// Send as much of `bytes` as the socket has room for; how much.
    fn send_now(&self, bytes: &[u8]) -> Result<usize, u32> {
        let mut off = 0;
        while off < bytes.len() {
            match (&self.sock).write(&bytes[off..]) {
                Ok(0) => return Err(ERROR_BROKEN_PIPE),
                Ok(n) => off += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    self.write_blocked.store(true, Ordering::Relaxed);
                    break;
                }
                Err(_) => return Err(ERROR_BROKEN_PIPE),
            }
        }
        Ok(off)
    }

    /// Send one frame, waiting for room, which a signal or `DosKillThread`
    /// interrupts (`interrupt(fresh)` true; ADR-0035, ADR-0093):
    /// - with none of the frame written (`fresh`): `ERROR_INTERRUPT`, the
    ///   caller makes the call again;
    /// - in the middle of the frame: the frame counts as sent and the call
    ///   returns; its rest stays as the connection's tail, which a helper
    ///   thread sends ([`Self::flush_tail_in_background`]) — a frame is
    ///   never cut, which would break the stream.
    ///
    /// The rest of an earlier interrupted frame always goes first.
    /// `stop` (the process ends) gives up at once: the connection closes
    /// with the process.
    fn send_frame_or_interrupt(self: &Arc<Self>, kind: u8, body: &[u8], stop: &dyn Fn() -> bool,
                               interrupt: &dyn Fn(bool) -> bool) -> Result<(), u32> {
        let mut tail = self.tx.lock_or_recover();
        // An earlier frame's rest: none of this frame is written yet.
        while !tail.is_empty() {
            match (&self.sock).write(&tail) {
                Ok(0) => return Err(ERROR_BROKEN_PIPE),
                Ok(n) => { tail.drain(..n); }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    self.write_blocked.store(true, Ordering::Relaxed);
                    if self.ending.load(Ordering::Acquire) { return Err(ERROR_BROKEN_PIPE); }
                    if stop() || interrupt(true) { return Err(ERROR_INTERRUPT); }
                    self.drain();
                    poll_fd(self.raw_fd(), libc::POLLOUT, POLL_MS);
                }
                Err(_) => return Err(ERROR_BROKEN_PIPE),
            }
        }
        let mut frame = Vec::with_capacity(FRAME_HEADER + body.len());
        push_frame(&mut frame, kind, body);
        let mut off = 0;
        while off < frame.len() {
            match (&self.sock).write(&frame[off..]) {
                Ok(0) => return Err(ERROR_BROKEN_PIPE),
                Ok(n) => off += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    self.write_blocked.store(true, Ordering::Relaxed);
                    if self.ending.load(Ordering::Acquire) {
                        // What follows belongs to this frame.
                        if off > 0 { tail.extend_from_slice(&frame[off..]); }
                        return Err(ERROR_BROKEN_PIPE);
                    }
                    if stop() {
                        return Err(ERROR_INTERRUPT);
                    }
                    if interrupt(off == 0) {
                        if off == 0 { return Err(ERROR_INTERRUPT); }
                        // Mid-frame: the rest goes later, in order.
                        tail.extend_from_slice(&frame[off..]);
                        drop(tail);
                        self.flush_tail_in_background();
                        return Ok(());
                    }
                    // Take in what the peer sends meanwhile, so two ends
                    // writing to each other do not both stay blocked.
                    self.drain();
                    poll_fd(self.raw_fd(), libc::POLLOUT, POLL_MS);
                }
                Err(_) => return Err(ERROR_BROKEN_PIPE),
            }
        }
        Ok(())
    }

    /// Send the tail on a helper thread (one per connection at a time),
    /// until it is out or the connection broke. It takes in what the peer
    /// sends meanwhile, like a blocked writer.
    fn flush_tail_in_background(self: &Arc<Self>) {
        if self.flushing.swap(true, Ordering::AcqRel) { return; }
        let conn = Arc::clone(self);
        TAILS.fetch_add(1, Ordering::SeqCst);
        let spawned = std::thread::Builder::new().name("os2-npipe-tail".into()).spawn(move || {
            loop {
                let done = {
                    let mut tail = conn.tx.lock_or_recover();
                    loop {
                        if tail.is_empty() { break true; }
                        match (&conn.sock).write(&tail) {
                            Ok(0) => { tail.clear(); break true; }
                            Ok(n) => { tail.drain(..n); }
                            Err(e) if e.kind() == ErrorKind::Interrupted => {}
                            Err(e) if e.kind() == ErrorKind::WouldBlock => break false,
                            Err(_) => { tail.clear(); break true; }
                        }
                    }
                };
                if done { break; }
                conn.drain();
                poll_fd(conn.raw_fd(), libc::POLLOUT, POLL_MS);
            }
            conn.flushing.store(false, Ordering::Release);
            // A tail added after the last look gets its own thread.
            if !conn.tx.lock_or_recover().is_empty() { conn.flush_tail_in_background(); }
            TAILS.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            TAILS.fetch_sub(1, Ordering::SeqCst);
            // No thread: the next write sends the tail first.
            self.flushing.store(false, Ordering::Release);
        }
    }

    /// Unsent bytes of an interrupted frame (tests).
    #[cfg(test)]
    pub fn tail_len(&self) -> usize {
        self.tx.lock_or_recover().len()
    }

    /// Write `data` as one message (`message`) or as a byte stream; returns
    /// the bytes written (non-blocking: a message whole, or 0 when the pipe
    /// is full; of a byte stream as much as it takes). A blocked write
    /// gives up when `interrupt(fresh)` says so: with nothing written
    /// (`fresh`, `ERROR_INTERRUPT`; the caller makes the call again), else
    /// with what it wrote, a frame cut by the interruption counting as
    /// written ([`Self::send_frame_or_interrupt`]).
    pub fn write(self: &Arc<Self>, data: &[u8], message: bool, nowait: bool, stop: &dyn Fn() -> bool,
                 interrupt: &dyn Fn(bool) -> bool) -> Result<usize, u32> {
        if message && data.len() > MAX_MESSAGE {
            return Err(ERROR_INVALID_PARAMETER);
        }
        if self.peer_closed() || self.disconnected() {
            return Err(ERROR_BROKEN_PIPE);
        }
        if nowait {
            let mut done = 0;
            for part in data.chunks(if message { MAX_MESSAGE } else { BYTE_CHUNK }).chain((message && data.is_empty()).then_some(data)) {
                let mut frame = Vec::with_capacity(part.len() + FRAME_HEADER);
                push_frame(&mut frame, FRAME_DATA, part);
                match self.counted(|| self.send_all_or_nothing(&frame), |sent| *sent == Ok(true)) {
                    Ok(true) => done += part.len(),
                    Err(e) if done == 0 => return Err(e),
                    Ok(false) | Err(_) => break,
                }
            }
            return Ok(done);
        }
        if message {
            return self.counted(|| self.send_frame_or_interrupt(FRAME_DATA, data, stop, interrupt), Result::is_ok).map(|()| data.len());
        }
        let mut done = 0;
        for chunk in data.chunks(BYTE_CHUNK) {
            let fresh = done == 0;
            let cut = std::cell::Cell::new(false);
            let chunk_interrupt = |chunk_fresh: bool| {
                let stop_now = interrupt(fresh && chunk_fresh);
                if stop_now { cut.set(true); }
                stop_now
            };
            match self.counted(|| self.send_frame_or_interrupt(FRAME_DATA, chunk, stop, &chunk_interrupt), Result::is_ok) {
                Ok(()) => {
                    done += chunk.len();
                    // Interrupted in this chunk's middle: stop after it.
                    if cut.get() { break; }
                }
                Err(ERROR_INTERRUPT) if !fresh && !stop() => break,
                Err(e) => return Err(e),
            }
        }
        Ok(done)
    }

    /// End the connection from the server's side: the client loses what it
    /// has not read. A thread that waits for room to write gives up at its
    /// next look, with `ERROR_BROKEN_PIPE`.
    ///
    /// The client hears of it by a frame. When it leaves too much unread for
    /// that, the connection ends in the middle of one ([`Rx::cut_off`]).
    pub fn disconnect(&self) {
        self.ending.store(true, Ordering::Release);
        let mut rest = self.tx.lock_or_recover();
        push_frame(&mut rest, FRAME_DISCONNECT, &[]);
        if let Ok(sent) = self.send_now(&rest) && sent < rest.len() {
            more_room(&self.sock);
            let _ = self.send_now(&rest[sent..]);
        }
        rest.clear();
        let _ = self.sock.shutdown(std::net::Shutdown::Both);
    }
}

/// Put a frame of `body` at the end of `out`.
fn push_frame(out: &mut Vec<u8>, kind: u8, body: &[u8]) {
    out.push(kind);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
}

impl Conn {
    /// What this process took from an end that another has too, and did not
    /// read, nobody will: it is no longer waited for. At this end's close,
    /// and at the process's end, which closes nothing.
    fn give_up_unread(&self, rx: &mut Rx) {
        if !rx.shared { return; }
        self.unread.done(Self::side(rx).other(), rx.msgs.len());
        rx.msgs.clear();
        (rx.front_off, rx.bytes) = (0, 0);
    }

    /// [`Self::give_up_unread`] as the process ends.
    pub fn process_ends(&self) { self.give_up_unread(&mut self.rx.lock_or_recover()); }
}

impl Drop for Conn {
    /// The end closes: the other one is told when data was left unread here
    /// (`ERROR_DISCARDED`). What the socket itself still holds the host tells.
    /// An end that another process has too goes on there, and says nothing;
    /// what it had taken is no longer waited for.
    fn drop(&mut self) {
        let (unread, shared) = {
            let mut rx = self.rx.lock_or_recover();
            let was = (!rx.msgs.is_empty(), rx.shared);
            self.give_up_unread(&mut rx);
            was
        };
        let clean = self.tx.get_mut().unwrap_or_else(|e| e.into_inner()).is_empty();
        if unread && clean && !shared {
            let mut frame = Vec::with_capacity(FRAME_HEADER);
            push_frame(&mut frame, FRAME_UNREAD, &[]);
            let _ = self.send_now(&frame);
        }
    }
}

// ── Pipes, instances and clients ─────────────────────────────────────────────

/// What `DosCreateNPipe` fixed for a pipe name (its first instance).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeSpec {
    /// The name as created (`\PIPE\…`).
    pub name: String,
    /// `NP_ACCESS_*` (bits 0–2) and the other open-mode bits.
    pub open_mode: u32,
    /// Pipe type and instance count (`NP_TYPE_MESSAGE`, `NP_ICOUNT`).
    pub pipe_mode: u32,
    pub cb_out: u32,
    pub cb_in: u32,
    /// Default `DosWaitNPipe` timeout in ms.
    pub timeout: u32,
}

impl PipeSpec {
    pub fn access(&self) -> u32 { self.open_mode & 0x7 }
    pub fn message_type(&self) -> bool { self.pipe_mode & NP_TYPE_MESSAGE != 0 }
    pub fn max_instances(&self) -> u32 { self.pipe_mode & NP_ICOUNT }
}

/// A pipe name served by this process.
pub struct ServerPipe {
    pub spec: PipeSpec,
    path: PathBuf,
    insts: Mutex<PipeInsts>,
}

#[derive(Default)]
struct PipeInsts {
    list: Vec<Weak<ServerInstance>>,
    /// The accept thread ended: a new instance needs a new `ServerPipe`.
    closed: bool,
}

impl PipeInsts {
    fn live(&mut self) -> Vec<Arc<ServerInstance>> {
        self.list.retain(|w| w.strong_count() > 0);
        // One that the accept thread or a call that ends still holds is
        // closed all the same.
        self.list.iter().filter_map(Weak::upgrade).filter(|i| !i.closed.load(Ordering::Acquire)).collect()
    }
}

impl ServerPipe {
    /// Live instances of the pipe.
    pub fn instance_count(&self) -> usize {
        self.insts.lock_or_recover().live().len()
    }
}

/// The handle-specific mode of an end (`DosSetNPHState`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EndMode {
    pub nowait: bool,
    pub read_message: bool,
}

/// Server-side state of an instance.
pub struct InstState {
    /// `NP_STATE_DISCONNECTED`, `_LISTENING` or `_CONNECTED` (closing is
    /// a connected instance whose client has gone).
    pub state: u32,
    pub conn: Option<Arc<Conn>>,
    pub mode: EndMode,
    /// The connected client's OS/2 program path, as its Warpine process
    /// named it in the open request (not the guest: `WrpQueryPipeClient`,
    /// ADR-0162 addendum 2026-12-11).
    pub client_program: Option<String>,
}

/// One instance of a pipe: the server end (`DosCreateNPipe`).
pub struct ServerInstance {
    pub pipe: Arc<ServerPipe>,
    pub st: Mutex<InstState>,
    pub cond: Condvar,
    /// Threads blocked in a call on this end.
    pub blocked: AtomicU32,
    /// The last handle is closed ([`close`](Self::close)).
    closed: AtomicBool,
}

impl ServerInstance {
    /// The state `DosPeekNPipe` reports.
    pub fn state(&self) -> u32 {
        let st = self.st.lock_or_recover();
        match (&st.conn, st.state) {
            (Some(c), NP_STATE_CONNECTED) if c.peer_closed() => NP_STATE_CLOSING,
            (_, s) => s,
        }
    }

    /// The last handle is closed: the client is let go, and no other comes.
    pub(super) fn close(&self) {
        let conn = {
            let mut st = self.st.lock_or_recover();
            self.closed.store(true, Ordering::Release);
            st.state = NP_STATE_DISCONNECTED;
            st.conn.take()
        };
        // Closed without the lock, unless a call that ends still has it.
        drop(conn);
    }

    /// Listen for a client, as `DosConnectNPipe` makes a disconnected
    /// instance do (for other modules' tests).
    #[cfg(test)]
    pub(crate) fn listen(&self) {
        self.st.lock_or_recover().state = NP_STATE_LISTENING;
    }

    /// The connected client's program path (`None` when no client is
    /// connected).
    pub fn client_program(&self) -> Option<String> {
        let st = self.st.lock_or_recover();
        if st.state == NP_STATE_CONNECTED { st.client_program.clone() } else { None }
    }

    pub fn conn(&self) -> Option<Arc<Conn>> {
        self.st.lock_or_recover().conn.clone()
    }

    pub fn mode(&self) -> EndMode {
        self.st.lock_or_recover().mode
    }
}

/// The client end of a pipe (`DosOpen`).
pub struct ClientEnd {
    pub spec: PipeSpec,
    /// Instances when the client connected.
    pub cur_inst: u32,
    pub conn: Arc<Conn>,
    pub mode: Mutex<EndMode>,
    pub blocked: AtomicU32,
}

/// The names of Warpine's own pipes (the Workplace Shell's, ADR-0162),
/// closed to a package's processes (ADR-0165 addendum).
pub const WARPINE_PIPES: &str = "\\PIPE\\WARPINE\\";

/// The named pipes this process serves, and its session directory.
#[derive(Default)]
pub struct NamedPipes {
    pub dir: PipeDir,
    pipes: HashMap<String, Weak<ServerPipe>>,
    /// Warpine's own pipes refused: this process is a package's, or one a
    /// package's process started. Their servers (the Workplace Shell) run
    /// outside the package's confinement and carry out what they are
    /// asked, so a package must not reach them.
    warpine_closed: bool,
}


/// Whether a process listens on the Unix socket at `path`, asked without
/// blocking: the pipe table's lock is held here, and a blocking `connect`
/// waits while the listener's backlog is full (ADR-0193 rule 5). A full
/// backlog (`EAGAIN`) counts as listening; refused or missing, as a socket
/// left behind.
pub(super) fn someone_listens(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: plain socket calls on a descriptor made and closed here; the
    // address is a zeroed sockaddr_un with the path copied in, bounded by
    // its sun_path (one byte left for the NUL).
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0);
        if fd < 0 { return true; }
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        if bytes.len() >= addr.sun_path.len() {
            libc::close(fd);
            return true;
        }
        for (d, s) in addr.sun_path.iter_mut().zip(bytes) { *d = *s as libc::c_char; }
        let rc = libc::connect(fd, std::ptr::addr_of!(addr).cast(), std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t);
        let err = if rc == 0 { 0 } else { std::io::Error::last_os_error().raw_os_error().unwrap_or(0) };
        libc::close(fd);
        rc == 0 || err == libc::EAGAIN || err == libc::EINPROGRESS
    }
}

impl NamedPipes {
    pub fn new(dir: PipeDir) -> Self {
        NamedPipes { dir, pipes: HashMap::new(), warpine_closed: false }
    }

    /// Refuse Warpine's own pipes from now on, to be served or opened
    /// (ADR-0165 addendum).
    pub fn close_warpine_pipes(&mut self) {
        self.warpine_closed = true;
    }

    /// `ERROR_ACCESS_DENIED` for Warpine's own pipe `key` once closed.
    fn check_open(&self, key: &str) -> Result<(), u32> {
        if self.warpine_closed && key.starts_with(WARPINE_PIPES) { Err(ERROR_ACCESS_DENIED) } else { Ok(()) }
    }

    /// Create an instance of pipe `spec.name` (`DosCreateNPipe`): the first
    /// one fixes the pipe's type, instance count and default timeout.
    pub fn create(&mut self, spec: PipeSpec, mode: EndMode) -> Result<Arc<ServerInstance>, u32> {
        let key = pipe_key(&spec.name);
        self.check_open(&key)?;
        if let Some(pipe) = self.pipes.get(&key).and_then(Weak::upgrade) {
            let mut insts = pipe.insts.lock_or_recover();
            // Its last instance is gone, and its thread has not seen it
            // yet: this one is a new pipe, with a type of its own.
            if !insts.closed && insts.live().is_empty() {
                insts.closed = true;
                let _ = std::fs::remove_file(&pipe.path);
            }
            if !insts.closed {
                let max = pipe.spec.max_instances();
                if max != NP_UNLIMITED_INSTANCES && insts.live().len() as u32 >= max {
                    return Err(ERROR_PIPE_BUSY);
                }
                let inst = new_instance(&pipe, mode);
                insts.list.push(Arc::downgrade(&inst));
                return Ok(inst);
            }
        }
        let path = self.dir.socket_path(&key).map_err(|e| {
            warn!("named pipe directory: {e}");
            ERROR_PATH_NOT_FOUND
        })?;
        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(e) if e.kind() == ErrorKind::AddrInUse => {
                if someone_listens(&path) {
                    // Another process of the session serves this name.
                    return Err(ERROR_PIPE_BUSY);
                }
                // A socket left behind by a process that ended.
                let _ = std::fs::remove_file(&path);
                UnixListener::bind(&path).map_err(|_| ERROR_PATH_NOT_FOUND)?
            }
            Err(e) => {
                warn!("named pipe socket {}: {e}", path.display());
                return Err(ERROR_PATH_NOT_FOUND);
            }
        };
        listener.set_nonblocking(true).map_err(|_| ERROR_PATH_NOT_FOUND)?;
        let pipe = Arc::new(ServerPipe { spec, path, insts: Mutex::new(PipeInsts::default()) });
        let inst = new_instance(&pipe, mode);
        pipe.insts.lock_or_recover().list.push(Arc::downgrade(&inst));
        self.pipes.insert(key, Arc::downgrade(&pipe));
        let p = pipe.clone();
        std::thread::Builder::new().name("npipe-accept".into())
            .spawn(move || accept_loop(p, listener))
            .map_err(|_| ERROR_NOT_ENOUGH_MEMORY)?;
        Ok(inst)
    }

    /// At the end of the process: remove the sockets of the pipes still
    /// served and the session directory if this process made it and
    /// nothing else is in it.
    pub fn close_all(&mut self) {
        wait_for_last_frames();
        for pipe in self.pipes.values().filter_map(Weak::upgrade) {
            let mut insts = pipe.insts.lock_or_recover();
            if !insts.closed {
                insts.closed = true;
                let _ = std::fs::remove_file(&pipe.path);
            }
        }
        self.pipes.clear();
        // This process's queue listener's socket (queue_remote.rs).
        if let Some(p) = self.dir.path() {
            let _ = std::fs::remove_file(super::queue_remote::socket_path(p, std::process::id()));
        }
        self.dir.remove_if_empty();
    }

    /// This process's OS/2 id for its record in the session directory.
    pub fn set_process_id(&mut self, id: u32) { self.dir.set_process_id(id) }

    /// A first process's OS/2 id, chosen in the session (ADR-0163 addendum).
    pub fn claim_first_process_id(&mut self) -> Option<u32> { self.dir.claim_first_process_id() }

    /// A new OS/2 id for a child, unique in the session and not in `extra`.
    pub fn next_process_id(&mut self, extra: &std::collections::HashSet<u32>) -> Option<u32> {
        self.dir.next_process_id(extra)
    }

    /// The session's directory, made and joined (this process recorded in
    /// it): where the desktop server's socket also lives (ADR-0163).
    pub fn session_dir(&mut self) -> Option<PathBuf> {
        self.dir.ensure().ok()?;
        self.dir.path().cloned()
    }

    /// The session's services directory ([`services_dir`]), made when
    /// missing: where the bus and the desktop server live.
    pub fn services_dir(&mut self) -> Option<PathBuf> {
        ensure_services_dir(&self.session_dir()?).ok()
    }

    /// The socket path of pipe `name` (for a client).
    pub fn socket_path(&mut self, name: &str) -> Result<PathBuf, u32> {
        let key = pipe_key(name);
        self.check_open(&key)?;
        self.dir.socket_path(&key).map_err(|_| ERROR_FILE_NOT_FOUND)
    }
}

fn new_instance(pipe: &Arc<ServerPipe>, mode: EndMode) -> Arc<ServerInstance> {
    Arc::new(ServerInstance {
        pipe: pipe.clone(),
        st: Mutex::new(InstState { state: NP_STATE_DISCONNECTED, conn: None, mode, client_program: None }),
        cond: Condvar::new(),
        blocked: AtomicU32::new(0),
        closed: AtomicBool::new(false),
    })
}

/// Accept clients for `pipe` until its last instance is gone.
fn accept_loop(pipe: Arc<ServerPipe>, listener: UnixListener) {
    loop {
        if poll_fd(listener.as_raw_fd(), libc::POLLIN, POLL_MS) {
            match listener.accept() {
                Ok((stream, _)) => serve_request(&pipe, stream),
                Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::Interrupted => {}
                // Out of descriptors, say: the client still waits, so the
                // next look finds it at once.
                Err(e) => {
                    debug!("named pipe accept: {e}");
                    std::thread::sleep(Duration::from_millis(POLL_MS as u64));
                }
            }
        }
        let mut insts = pipe.insts.lock_or_recover();
        // Closed already: the socket there may be a newer pipe's.
        if insts.closed { return; }
        if insts.live().is_empty() {
            insts.closed = true;
            let _ = std::fs::remove_file(&pipe.path);
            debug!("named pipe {} closed", pipe.spec.name);
            return;
        }
    }
}

/// Answer one connecting client: open (hand it to a listening instance) or
/// a `DosWaitNPipe` probe.
fn serve_request(pipe: &Arc<ServerPipe>, mut stream: UnixStream) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));
    let mut head = [0u8; 3];
    if stream.read_exact(&mut head).is_err() { return; }
    let len = u16::from_le_bytes([head[1], head[2]]) as usize;
    if len > MAX_PIPE_NAME { return; }
    let mut name = vec![0u8; len];
    if stream.read_exact(&mut name).is_err() { return; }
    // The client's program path, which its Warpine process writes.
    let mut plen = [0u8; 2];
    if stream.read_exact(&mut plen).is_err() { return; }
    let plen = u16::from_le_bytes(plen) as usize;
    if plen > MAX_CLIENT_PROGRAM { return; }
    let mut program = vec![0u8; plen];
    if stream.read_exact(&mut program).is_err() { return; }
    let program = String::from_utf8_lossy(&program).into_owned();
    if pipe_key(&String::from_utf8_lossy(&name)) != pipe_key(&pipe.spec.name) {
        let _ = stream.write_all(&[REPLY_NOT_FOUND]);
        return;
    }
    let live = pipe.insts.lock_or_recover().live();
    let listening = live.iter().find(|i| i.st.lock_or_recover().state == NP_STATE_LISTENING).cloned();
    match head[0] {
        REQ_WAIT => {
            let mut reply = vec![if listening.is_some() { REPLY_OK } else { REPLY_BUSY }];
            reply.extend_from_slice(&pipe.spec.timeout.to_le_bytes());
            let _ = stream.write_all(&reply);
        }
        REQ_OPEN => {
            let Some(inst) = listening else {
                let idle = live.iter().any(|i| i.st.lock_or_recover().state == NP_STATE_DISCONNECTED);
                let _ = stream.write_all(&[REPLY_BUSY, if idle { BUSY_NOT_LISTENING } else { BUSY_TAKEN }]);
                return;
            };
            let s = &pipe.spec;
            // The counter goes with the first byte, then the rest.
            let unread = match Unread::new() {
                Ok(unread) => unread,
                Err(e) => { warn!("pipe {}: a client is turned away: no counter for it: {e}", s.name); return }
            };
            let Ok(link) = stream.try_clone().map(|s| PacketConn::from_fd(s.into())) else { return };
            let mut reply = Vec::new();
            for v in [s.open_mode, s.pipe_mode, s.cb_out, s.cb_in, s.timeout, live.len() as u32] {
                reply.extend_from_slice(&v.to_le_bytes());
            }
            // The client's DosOpen returns with this reply, so the instance
            // is connected first, for whoever asks the server's end next.
            // The reply fits into the new socket and never waits.
            let mut st = inst.st.lock_or_recover();
            if st.state == NP_STATE_LISTENING {
                let sent = link.send(&[REPLY_OK], Some(unread.as_fd()));
                // The connection's own descriptor is the only one left when
                // the client gets its end: a close is one then.
                drop(link);
                if sent.is_err() || stream.write_all(&reply).is_err() { return; }
                let Ok(conn) = Conn::servers(stream, unread) else { return };
                st.conn = Some(Arc::new(conn));
                st.client_program = Some(program);
                st.state = NP_STATE_CONNECTED;
                inst.cond.notify_all();
            }
        }
        _ => {}
    }
}

/// Send a request for `name` to the pipe's socket, from a client running
/// OS/2 program `program`.
fn request(path: &PathBuf, op: u8, name: &str, program: &str) -> Result<UnixStream, u32> {
    let mut stream = UnixStream::connect(path).map_err(|_| ERROR_FILE_NOT_FOUND)?;
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));
    let bytes = name.as_bytes();
    let program = &program.as_bytes()[..program.len().min(MAX_CLIENT_PROGRAM)];
    let mut req = vec![op];
    req.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    req.extend_from_slice(bytes);
    req.extend_from_slice(&(program.len() as u16).to_le_bytes());
    req.extend_from_slice(program);
    stream.write_all(&req).map_err(|_| ERROR_FILE_NOT_FOUND)?;
    Ok(stream)
}

/// Why a client got no end of a pipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoEnd {
    /// Nobody serves the name.
    NotFound,
    /// Every instance has its client.
    Taken,
    /// An instance is there, and its server does not listen.
    NotListening,
}

/// Connect to pipe `name` as a client (`DosOpen`): `ERROR_FILE_NOT_FOUND`
/// when nobody serves it, `ERROR_PIPE_BUSY` when no instance listens.
pub fn open_client(path: &PathBuf, name: &str, program: &str) -> Result<ClientEnd, u32> {
    try_open_client(path, name, program).map_err(|why| match why {
        NoEnd::NotFound => ERROR_FILE_NOT_FOUND,
        NoEnd::Taken | NoEnd::NotListening => ERROR_PIPE_BUSY,
    })
}

/// [`open_client`], which says why there is no end.
pub fn try_open_client(path: &PathBuf, name: &str, program: &str) -> Result<ClientEnd, NoEnd> {
    let mut stream = request(path, REQ_OPEN, name, program).map_err(|_| NoEnd::NotFound)?;
    // A descriptor ends what one receive takes from a stream (unix(7)), so
    // this is the status alone, or a refusal whole.
    let link = stream.try_clone().map(|s| PacketConn::from_fd(s.into())).map_err(|_| NoEnd::Taken)?;
    let (status, count) = link.recv().ok().flatten().ok_or(NoEnd::Taken)?;
    let unread = match (status.as_slice(), count) {
        ([REPLY_OK], Some(fd)) => Unread::of(fd).map_err(|_| NoEnd::Taken)?,
        ([REPLY_BUSY, BUSY_NOT_LISTENING], _) => return Err(NoEnd::NotListening),
        ([REPLY_BUSY | REPLY_OK, ..], _) => return Err(NoEnd::Taken),
        _ => return Err(NoEnd::NotFound),
    };
    let mut info = [0u8; 24];
    stream.read_exact(&mut info).map_err(|_| NoEnd::Taken)?;
    let v = |i: usize| u32::from_le_bytes(info[i * 4..i * 4 + 4].try_into().unwrap());
    let spec = PipeSpec { name: name.to_string(), open_mode: v(0), pipe_mode: v(1),
                          cb_out: v(2), cb_in: v(3), timeout: v(4) };
    let conn = Conn::new(stream, unread).map_err(|_| NoEnd::Taken)?;
    Ok(client_end(spec, v(5), conn))
}

/// A client end over `conn` (also for one inherited from a parent).
pub fn client_end(spec: PipeSpec, cur_inst: u32, conn: Conn) -> ClientEnd {
    ClientEnd { spec, cur_inst, conn: Arc::new(conn), mode: Mutex::new(EndMode::default()),
                blocked: AtomicU32::new(0) }
}

/// Ask pipe `name` whether an instance listens (`DosWaitNPipe`); returns
/// that and the pipe's default timeout.
pub fn probe(path: &PathBuf, name: &str) -> Result<(bool, u32), u32> {
    let mut stream = request(path, REQ_WAIT, name, "")?;
    let mut reply = [0u8; 5];
    match stream.read_exact(&mut reply[..1]) {
        Ok(()) if reply[0] == REPLY_NOT_FOUND => return Err(ERROR_FILE_NOT_FOUND),
        Ok(()) => {}
        Err(_) => return Err(ERROR_FILE_NOT_FOUND),
    }
    stream.read_exact(&mut reply[1..]).map_err(|_| ERROR_FILE_NOT_FOUND)?;
    Ok((reply[0] == REPLY_OK, u32::from_le_bytes(reply[1..5].try_into().unwrap())))
}

/// Wait until an instance of `name` listens, up to `msec` (0: the pipe's
/// default timeout, `NP_INDEFINITE_WAIT`: forever).
pub fn wait_for_instance(path: &PathBuf, name: &str, msec: u32, stop: &dyn Fn() -> bool) -> Result<(), u32> {
    let (ready, default) = probe(path, name)?;
    if ready {
        return Ok(());
    }
    let wait = match msec {
        NP_DEFAULT_WAIT => Some(Duration::from_millis(default as u64)),
        NP_INDEFINITE_WAIT => None,
        ms => Some(Duration::from_millis(ms as u64)),
    };
    let deadline = wait.map(|w| Instant::now() + w);
    loop {
        if stop() {
            return Err(ERROR_INTERRUPT);
        }
        let step = Duration::from_millis(10);
        if let Some(d) = deadline {
            let now = Instant::now();
            if now >= d {
                return Err(ERROR_SEM_TIMEOUT);
            }
            std::thread::sleep(step.min(d - now));
        } else {
            std::thread::sleep(step);
        }
        if probe(path, name)?.0 {
            return Ok(());
        }
    }
}

/// Counts a thread blocked on an end while it lives.
pub struct BlockedGuard<'a>(&'a AtomicU32);

impl<'a> BlockedGuard<'a> {
    pub fn new(counter: &'a AtomicU32) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        BlockedGuard(counter)
    }
}

impl Drop for BlockedGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_stop() -> bool { false }

    fn spec(name: &str, open_mode: u32, pipe_mode: u32) -> PipeSpec {
        PipeSpec { name: name.into(), open_mode, pipe_mode, cb_out: 4096, cb_in: 4096, timeout: 50 }
    }

    /// ADR-0193 rule 5: the probe of a pipe's socket does not block; a
    /// listener counts, a socket left behind or none does not.
    #[test]
    fn the_socket_probe_tells_a_listener_from_a_leftover() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert!(someone_listens(&path));
        drop(listener);
        assert!(path.exists(), "the socket file stays behind");
        // A process that another test starts has a copy until it runs.
        let deadline = Instant::now() + Duration::from_secs(5);
        while someone_listens(&path) { assert!(Instant::now() < deadline); }
        assert!(!someone_listens(&dir.path().join("none")));
    }

    /// Found before 0.4.1: a process that used the session before it
    /// claimed its OS/2 id (a package the user is asked about) got none,
    /// and passed for the session's first program: the Workplace Shell's
    /// Shut down took it for itself.
    #[test]
    fn a_process_in_the_session_already_still_gets_an_id() {
        let base = tempfile::tempdir().unwrap();
        let path = base.path().join("s");
        // Another live program has the first id.
        let mut dir = PipeDir::at(path.clone());
        dir.ensure().unwrap();
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let start = super::super::session_threads::proc_start_time;
        let who = super::super::session_threads::Identity { pid: other.id(), start: start(other.id()).unwrap() };
        let f: super::super::session_threads::LifeFn = std::sync::Arc::new(super::super::session_threads::proc_life);
        let open = std::fs::File::open(&path).unwrap();
        let first = super::super::npipe_dir::join(&open, &path, who, super::super::npipe_dir::Os2Id::First, &f).unwrap().unwrap();
        let mine = dir.claim_first_process_id();
        let _ = (other.kill(), other.wait());
        assert!(mine.is_some() && mine != first, "{mine:?} beside {first:?}");
    }

    #[test]
    fn pipe_names() {
        assert!(is_pipe_name("\\PIPE\\X"));
        assert!(is_pipe_name("\\pipe\\a\\b"));
        assert!(is_pipe_name("/PIPE/X"));
        assert!(!is_pipe_name("\\PIPE\\"));
        assert!(!is_pipe_name("\\SEM32\\X"));
        assert!(!is_pipe_name(&format!("\\PIPE\\{}", "x".repeat(300))));
        assert!(!is_pipe_name("C:\\äöü.txt"), "byte 6 inside a character");
        assert_eq!(pipe_key("\\pipe\\Ab"), "\\PIPE\\AB");
        assert_ne!(name_hash("\\PIPE\\A"), name_hash("\\PIPE\\B"));
        // SHA-256's first 64 bits ("abc": ba7816bf8f01cfea…), not FNV-1a.
        assert_eq!(name_hash("abc"), 0xba78_16bf_8f01_cfea);
    }

    /// Raw reads give each message as a record with its length; a record
    /// that does not fit is cut, the rest comes as the next record.
    #[test]
    fn raw_records() {
        let (a, b) = Conn::pair();
        a.write(b"hello", true, false, &no_stop, &|_| false).unwrap();
        a.write(b"", true, false, &no_stop, &|_| false).unwrap();
        a.write(b"world!", true, false, &no_stop, &|_| false).unwrap();
        // Two whole records fit in 10 bytes; the third does not.
        let r = b.read_raw(10, true, &no_stop).unwrap();
        assert_eq!(r, ReadOut { data: b"\x05\x00hello\x00\x00".to_vec(), more: true, end: false });
        // A short buffer cuts the first record.
        let r = b.read_raw(5, true, &no_stop).unwrap();
        assert_eq!(r, ReadOut { data: b"\x03\x00wor".to_vec(), more: true, end: false });
        // A buffer that cannot hold a header takes nothing.
        assert_eq!(b.read_raw(2, true, &no_stop).unwrap(), ReadOut { data: vec![], more: true, end: false });
        let r = b.read_raw(64, true, &no_stop).unwrap();
        assert_eq!(r, ReadOut { data: b"\x03\x00ld!".to_vec(), more: false, end: false });
        assert_eq!(b.read_raw(64, true, &no_stop), Err(ERROR_NO_DATA));
        // A message longer than a record continues in the next record.
        let big = vec![7u8; RAW_RECORD_MAX + 3];
        a.write(&big, true, false, &no_stop, &|_| false).unwrap();
        let r = b.read_raw(RAW_RECORD_MAX * 2, true, &no_stop).unwrap();
        assert!(!r.more);
        assert_eq!(&r.data[..2], &[0xFF, 0xFF]);
        assert_eq!(&r.data[RAW_HEADER + RAW_RECORD_MAX..RAW_HEADER * 2 + RAW_RECORD_MAX], &[3, 0]);
        assert_eq!(r.data.len(), RAW_HEADER * 2 + big.len());
    }

    /// Round 6c: a message that must not wait goes whole or not at all, of
    /// a byte stream goes what fits, and both return at once; a part went,
    /// and the rest waited.
    #[test]
    fn a_write_that_does_not_wait_returns_at_once() {
        let (a, b) = Conn::pair();
        let nowait = |data: &[u8], message| {
            let start = Instant::now();
            let n = a.write(data, message, true, &no_stop, &|_| false).unwrap();
            assert!(start.elapsed() < Duration::from_secs(1), "it waited");
            n
        };
        // More than a socket holds, as bytes and as a message.
        for message in [false, true] {
            let long: Vec<u8> = (0..MAX_MESSAGE).map(|i| (i % 253) as u8).collect();
            let went = nowait(&long, message);
            assert!(if message { went == long.len() } else { went > 0 && went < long.len() }, "message: {message}, {went}");
            let long = &long[..went];
            assert_eq!(nowait(b"no room", message), 0, "the first is still on its way");
            assert!(a.write_blocked.load(Ordering::Relaxed), "a pipe semaphore hears of the room");
            let mut got = Vec::new();
            while got.len() < long.len() { got.extend(b.read(MAX_MESSAGE, message, false, &no_stop).unwrap().data); }
            assert!(got == long, "message: {message}");
            while a.tail_len() > 0 { std::thread::yield_now(); }
            assert_eq!(nowait(b"room", message), 4);
            assert_eq!(b.read(64, message, false, &no_stop).unwrap().data, b"room");
        }
        assert_eq!(nowait(b"", true), 0);
        assert!(b.has_unread(), "a message without a byte is one");
    }

    /// A client that dies in a write leaves part of a message: to the
    /// server it has closed its end, as any other.
    #[test]
    fn a_client_that_dies_in_a_write_has_closed_the_pipe() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let server = Conn::servers(ours, Unread::new().unwrap()).unwrap();
        let mut sent = Vec::new();
        push_frame(&mut sent, FRAME_DATA, b"whole");
        push_frame(&mut sent, FRAME_DATA, b"cut");
        theirs.write_all(&sent[..sent.len() - 2]).unwrap();
        drop(theirs);
        assert!(server.hears_the_close());
        assert_eq!(server.read(64, true, false, &|| false).unwrap().data, b"whole");
        assert!(server.peer_closed() && !server.disconnected(), "once the whole message is read too");
    }

    /// Empty messages fill the queue too: a peer that sends them without
    /// end takes no more of this process's memory than one that sends bytes.
    #[test]
    fn empty_messages_fill_the_queue() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let server = Conn::servers(ours, Unread::new().unwrap()).unwrap();
        theirs.set_nonblocking(true).unwrap();
        let mut frame = Vec::new();
        push_frame(&mut frame, FRAME_DATA, b"");
        let many = frame.repeat(4096);
        // The socket takes no more: nobody reads from it.
        let mut stuck = 0;
        for _ in 0..1_000_000 {
            match theirs.write(&many) {
                Ok(_) => stuck = 0,
                Err(_) => stuck += 1,
            }
            server.drain();
            if stuck > 8 { break; }
        }
        let held = server.peek(0, true).messages;
        assert!(stuck > 8 && held * MESSAGE_COST <= RX_CAP + MOST_AT_ONCE, "{held} messages");
    }

    /// Review of round 6c: a disconnect does not wait for a thread that
    /// waits to write, which gives up; and the client, whose end is full,
    /// hears of it all the same.
    #[test]
    fn a_disconnect_ends_a_blocked_write() {
        for (message, nowait) in [(true, false), (false, false), (true, true), (false, true)] {
            let (server, client) = Conn::pair();
            let writer = server.clone();
            let (done, ended) = std::sync::mpsc::channel();
            let t = std::thread::spawn(move || {
                let long = vec![7u8; MAX_MESSAGE];
                let first = writer.write(&long, message, nowait, &no_stop, &|_| false);
                done.send(if nowait { Err(ERROR_BROKEN_PIPE) } else { first }).unwrap();
            });
            std::thread::sleep(Duration::from_millis(150));
            let start = Instant::now();
            server.disconnect();
            assert!(start.elapsed() < Duration::from_secs(1), "it waited");
            let written = ended.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(written == Err(ERROR_BROKEN_PIPE) || (!message && written.is_ok()), "{written:?}");
            t.join().unwrap();
            // At once, or after what had come whole.
            while client.has_unread() { client.read(MAX_MESSAGE, false, false, &no_stop).unwrap(); }
            assert!(client.disconnected() && !client.peer_closed(), "message: {message}, nowait: {nowait}");
        }
    }

    /// Review of round 6c: an end that a child has too is not closed when
    /// the parent lets it go with data unread.
    #[test]
    fn an_inherited_end_goes_on_without_its_parent() {
        let (server, parent) = Conn::pair();
        let (sock, unread) = parent.try_clone_end().unwrap();
        let child = Conn::inherited(sock, unread).unwrap();
        server.write(b"looked at", false, false, &no_stop, &|_| false).unwrap();
        assert!(parent.has_unread());
        assert_eq!(server.wait_until_read(&|| true), Err(ERROR_INTERRUPT), "it may read that yet");
        drop(parent);
        assert!(!server.peer_left_data());
        assert_eq!(server.wait_until_read(&|| false), Ok(()), "what it took nobody will read");
        server.write(b"more", false, false, &no_stop, &|_| false).unwrap();
        assert_eq!(server.wait_until_read(&|| true), Err(ERROR_INTERRUPT));
        assert_eq!(child.read(64, false, false, &no_stop).unwrap().data, b"more");
        assert_eq!(server.wait_until_read(&|| false), Ok(()), "the child read it");
        // The server waits for the last message, however many the first read
        // took from the socket (code review 2027-01-02: it did not, and its
        // DosDisConnectNPipe then threw the second away).
        for _ in 0..2 { server.write(b"taken", true, false, &no_stop, &|_| false).unwrap(); }
        child.read(64, true, false, &no_stop).unwrap();
        assert!(child.has_unread());
        assert_eq!(server.wait_until_read(&|| true), Err(ERROR_INTERRUPT), "the second is not read");
        child.read(64, true, false, &no_stop).unwrap();
        assert_eq!(server.wait_until_read(&|| false), Ok(()));
        // The process that took them ends, which closes nothing (code review
        // 2027-01-02: the server waited for ever); its end counts them once.
        for _ in 0..2 { server.write(b"taken", true, false, &no_stop, &|_| false).unwrap(); }
        assert!(child.has_unread());
        child.process_ends();
        assert_eq!(server.wait_until_read(&|| true), Ok(()));
        server.write(b"left", true, false, &no_stop, &|_| false).unwrap();
        assert!(child.has_unread());
        drop(child);
        assert_eq!(server.wait_until_read(&|| true), Ok(()));
        assert!(server.hears_the_close() && !server.peer_left_data());
    }

    /// `DosResetBuffer` waits for the last byte of the last message, in
    /// whichever way it is read, and each direction for its own.
    #[test]
    fn a_reset_waits_until_all_is_read() {
        let (a, b) = Conn::pair();
        for (from, to) in [(&a, &b), (&b, &a)] {
            let waits = || from.wait_until_read(&|| true) == Err(ERROR_INTERRUPT);
            assert!(!waits(), "nothing written");
            for m in [&b"one"[..], b"two", b"", b"four"] { from.write(m, true, false, &no_stop, &|_| false).unwrap(); }
            assert_eq!(to.wait_until_read(&|| false), Ok(()), "the other direction");
            to.peek(64, true);
            assert!(waits(), "looked at, not read");
            assert!(to.read(2, true, false, &no_stop).unwrap().more && waits(), "a part");
            to.read(64, true, false, &no_stop).unwrap();
            to.read_raw(64, false, &no_stop).unwrap();
            while to.has_unread() { assert!(waits()); to.read(3, false, false, &no_stop).unwrap(); }
            assert!(!waits(), "all read");
            // Long, and refused when the pipe is full: not counted then.
            let long = vec![1u8; 3 * BYTE_CHUNK];
            while from.write(&long, false, true, &no_stop, &|_| false) == Ok(long.len()) {}
            assert!(waits());
            // (The rest first: once it is sent, the look at the queue finds it.)
            while from.tail_len() > 0 || to.has_unread() { to.read(MAX_MESSAGE, false, true, &no_stop).ok(); }
            assert_eq!(from.wait_until_read(&|| false), Ok(()));
        }
    }

    /// It waits while another thread reads, and ends with the connection.
    #[test]
    fn a_reset_ends_with_the_reader() {
        let (a, b) = Conn::pair();
        a.write(b"late", true, false, &no_stop, &|_| false).unwrap();
        let reader = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            b.read(64, true, false, &no_stop).unwrap();
            drop(b);
        });
        let start = Instant::now();
        assert_eq!(a.wait_until_read(&|| false), Ok(()), "read, then closed");
        assert!(start.elapsed() >= Duration::from_millis(90));
        reader.join().unwrap();

        // A wait takes nothing from a socket that another process reads.
        let (server, client) = Conn::pair();
        let (sock, unread) = client.try_clone_end().unwrap();
        let child = Conn::inherited(sock, unread).unwrap();
        client.write(b"question", true, false, &no_stop, &|_| false).unwrap();
        server.write(b"answer", true, false, &no_stop, &|_| false).unwrap();
        assert_eq!(client.wait_until_read(&|| true), Err(ERROR_INTERRUPT));
        assert_eq!(child.read(64, true, true, &no_stop).unwrap().data, b"answer");

        // Closed with data unread, also when this end's own queue is full.
        for full in [false, true] {
            let (a, b) = Conn::pair();
            a.write(b"lost", true, false, &no_stop, &|_| false).unwrap();
            if full { while !a.rx.lock_or_recover().is_full() { b.write(&[0; BYTE_CHUNK], true, true, &no_stop, &|_| false).unwrap(); a.drain(); } }
            drop(b);
            assert_eq!(a.wait_until_read(&|| false), Err(ERROR_DISCARDED), "full: {full}");
        }

        for full in [false, true] {
            let (server, client) = Conn::pair();
            client.write(b"lost", true, false, &no_stop, &|_| false).unwrap();
            loop {
                server.write(&[0; BYTE_CHUNK], true, true, &no_stop, &|_| false).unwrap();
                if full { client.drain(); }
                if !full || client.rx.lock_or_recover().is_full() { break; }
            }
            server.disconnect();
            for end in [&server, &client] { assert_eq!(end.wait_until_read(&|| false), Err(ERROR_PIPE_NOT_CONNECTED), "full: {full}"); }
        }
    }

    /// Message pipes keep message boundaries; a short buffer leaves the
    /// rest of the message for the next read.
    #[test]
    fn messages_and_remainders() {
        let (a, b) = Conn::pair();
        a.write(b"hello", true, false, &no_stop, &|_| false).unwrap();
        a.write(b"", true, false, &no_stop, &|_| false).unwrap();
        a.write(b"world!", true, false, &no_stop, &|_| false).unwrap();
        let p = b.peek(64, true);
        assert_eq!((p.data.as_slice(), p.bytes, p.messages, p.current), (&b"hello"[..], 11, 3, 5));
        assert_eq!(b.read(3, true, false, &no_stop).unwrap(), ReadOut { data: b"hel".to_vec(), more: true, end: false });
        assert_eq!(b.peek(64, true).current, 2);
        assert_eq!(b.read(64, true, false, &no_stop).unwrap(), ReadOut { data: b"lo".to_vec(), more: false, end: false });
        assert_eq!(b.read(64, true, false, &no_stop).unwrap(), ReadOut { data: vec![], more: false, end: false }, "empty message");
        // Byte read mode reads across what is left.
        a.write(b"tail", true, false, &no_stop, &|_| false).unwrap();
        assert_eq!(b.read(64, false, false, &no_stop).unwrap().data, b"world!tail");
        assert_eq!(b.read(64, false, true, &no_stop), Err(ERROR_NO_DATA), "non-blocking, empty");
        assert!(!b.has_unread());
    }

    /// The peer's close ends reads with no data and writes with
    /// ERROR_BROKEN_PIPE; a disconnect drops what was not read.
    #[test]
    fn close_and_disconnect() {
        let (a, b) = Conn::pair();
        a.write(b"left", false, false, &no_stop, &|_| false).unwrap();
        drop(a);
        assert!(b.hears_the_close());
        assert_eq!(b.read(64, false, false, &no_stop).unwrap().data, b"left", "data before the close");
        assert_eq!(b.read(64, false, false, &no_stop).unwrap().data, b"");
        assert_eq!(b.write(b"x", false, false, &no_stop, &|_| false), Err(ERROR_BROKEN_PIPE));

        let (server, client) = Conn::pair();
        server.write(b"lost", false, false, &no_stop, &|_| false).unwrap();
        server.disconnect();
        assert!(client.disconnected());
        assert!(!client.has_unread(), "unread data is lost");
        assert_eq!(client.write(b"x", false, false, &no_stop, &|_| false), Err(ERROR_BROKEN_PIPE));
    }

    /// A blocked read wakes when data comes from another thread.
    #[test]
    fn blocking_read_waits() {
        let (a, b) = Conn::pair();
        let t = std::thread::spawn(move || b.read(16, false, false, &no_stop));
        std::thread::sleep(Duration::from_millis(50));
        a.write(b"late", false, false, &no_stop, &|_| false).unwrap();
        assert_eq!(t.join().unwrap().unwrap().data, b"late");
    }

    /// A blocked read gives up when the process ends.
    #[test]
    fn blocking_read_stops() {
        let (_a, b) = Conn::pair();
        assert_eq!(b.read(16, false, false, &|| true), Err(ERROR_INTERRUPT));
    }

    /// Big byte writes go in chunks and arrive whole, while the reader
    /// takes them on another thread.
    #[test]
    fn large_byte_stream() {
        let (a, b) = Conn::pair();
        let data: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        let expect = data.clone();
        let t = std::thread::spawn(move || {
            let mut got = Vec::new();
            while got.len() < expect.len() {
                got.extend(b.read(70_000, false, false, &no_stop).unwrap().data);
            }
            assert_eq!(got, expect);
        });
        assert_eq!(a.write(&data, false, false, &no_stop, &|_| false), Ok(300_000));
        t.join().unwrap();
        assert_eq!(a.write(&vec![0; MAX_MESSAGE + 1], true, false, &no_stop, &|_| false), Err(ERROR_INVALID_PARAMETER));
    }

    /// A write blocked on a full pipe gives up when interrupted with nothing
    /// written: it fails, and the caller makes the call again. (A byte
    /// stream with some chunks out stops with their count; a frame is never
    /// abandoned in the middle.)
    #[test]
    fn blocked_writes_are_interrupted_between_frames() {
        let (a, _b) = Conn::pair();
        // Nobody reads: fill the socket until a write would block.
        let chunk = vec![7u8; 4096];
        while a.write(&chunk, false, true, &no_stop, &|_| false) == Ok(chunk.len()) {}
        let asked = std::cell::Cell::new(Vec::new());
        let interrupt = |fresh: bool| { let mut v = asked.take(); v.push(fresh); asked.set(v); true };
        assert_eq!(a.write(b"msg", true, false, &no_stop, &interrupt), Err(ERROR_INTERRUPT));
        assert_eq!(asked.take(), vec![true], "nothing written yet");
    }

    /// A message write interrupted in the middle of its frame (ADR-0093)
    /// returns at once as written; its rest goes out on a helper thread,
    /// before any later message, so the reader gets every message whole
    /// and in order.
    #[test]
    fn a_write_interrupted_mid_frame_finishes_in_the_background() {
        let (x, mut y) = UnixStream::pair().unwrap();
        let a = Arc::new(Conn::new(x, Unread::new().unwrap()).unwrap());
        let filler = vec![1u8; 4096];
        let mut fillers = 0;
        while a.write(&filler, true, true, &no_stop, &|_| false) == Ok(filler.len()) { fillers += 1; }
        // Make room for two fillers, less than the big message needs (read
        // raw: a Conn would take in all the socket holds).
        let mut two = vec![0u8; 2 * (FRAME_HEADER + filler.len())];
        y.read_exact(&mut two).unwrap();
        fillers -= 2;
        let big: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        // Interrupted only once some of the frame is out.
        let asked = std::cell::Cell::new(Vec::new());
        let mid_frame = |fresh: bool| { let mut v = asked.take(); v.push(fresh); asked.set(v); !fresh };
        assert_eq!(a.write(&big, true, false, &no_stop, &mid_frame), Ok(big.len()), "counts as written");
        assert_eq!(asked.take(), vec![false], "asked once, in the middle");
        assert!(a.tail_len() > 0 && a.tail_len() < big.len() + FRAME_HEADER);
        // A later message waits for the rest; a reader takes everything.
        let b = Arc::new(Conn::new(y, Unread::new().unwrap()).unwrap());
        let reader = {
            let b = Arc::clone(&b);
            std::thread::spawn(move || {
                let mut got = Vec::new();
                for _ in 0..fillers + 2 { got.push(b.read(MAX_MESSAGE, true, false, &no_stop).unwrap().data); }
                got
            })
        };
        assert_eq!(a.write(b"after", true, false, &no_stop, &|_| false), Ok(5));
        let got = reader.join().unwrap();
        assert!(got[..fillers].iter().all(|m| *m == filler));
        assert_eq!(got[fillers], big, "whole");
        assert_eq!(got[fillers + 1], b"after", "in order");
        assert_eq!(a.tail_len(), 0);
    }

    /// The rest of an interrupted frame goes out even when nothing more is
    /// written; a byte-stream write cut in a chunk stops after that chunk.
    #[test]
    fn an_interrupted_frame_reaches_a_reader_without_further_writes() {
        let (x, mut y) = UnixStream::pair().unwrap();
        let a = Arc::new(Conn::new(x, Unread::new().unwrap()).unwrap());
        let filler = vec![2u8; 4096];
        let mut fillers = 0;
        while a.write(&filler, false, true, &no_stop, &|_| false) == Ok(filler.len()) { fillers += 1; }
        let mut two = vec![0u8; 2 * (FRAME_HEADER + filler.len())];
        y.read_exact(&mut two).unwrap();
        let data = vec![3u8; 3 * BYTE_CHUNK];
        let n = a.write(&data, false, false, &no_stop, &|fresh| !fresh).unwrap();
        assert_eq!(n, BYTE_CHUNK, "the cut chunk counts, then the write stops");
        let b = Conn::new(y, Unread::new().unwrap()).unwrap();
        let want = (fillers - 2) * filler.len() + n;
        let mut got = 0;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while got < want && std::time::Instant::now() < deadline {
            got += b.read(MAX_MESSAGE, false, false, &no_stop).unwrap().data.len();
        }
        assert_eq!(got, want);
    }

    /// A foreign byte stream (no valid frames) ends the connection instead
    /// of allocating what its header claims.
    #[test]
    fn bad_frame_ends_the_connection() {
        let (mut raw, other) = UnixStream::pair().unwrap();
        let end = Conn::new(other, Unread::new().unwrap()).unwrap();
        raw.write_all(&[FRAME_DATA, 0xFF, 0xFF, 0xFF, 0x7F]).unwrap();
        assert!(end.peer_closed());
        assert_eq!(end.read(8, false, false, &no_stop).unwrap().data, b"");
    }

    /// Create, connect, open and the instance limit through the session
    /// directory.
    /// ADR-0163: the login session's directory has no process id in its
    /// name; a private session's has this process's.
    /// The services directory (ADR-0167 amendment): beside the session
    /// directory, made private, and refused when someone else could reach it.
    #[test]
    fn the_services_directory_is_beside_the_session_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let runtime = tempfile::tempdir().unwrap();
        let session = runtime.path().join("warpine-pipes-7");
        assert_eq!(services_dir(&session), runtime.path().join("warpine-pipes-7-services"));
        assert_eq!(session_of_services_dir(&services_dir(&session)), Some(session.clone()));
        assert_eq!(session_of_services_dir(&session), None, "not a services directory");
        let made = ensure_services_dir(&session).unwrap();
        assert_eq!(std::fs::metadata(&made).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(ensure_services_dir(&session).unwrap(), made, "kept when there");
        std::fs::set_permissions(&made, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ensure_services_dir(&session).is_err(), "open to others: refused");
        std::fs::remove_dir(&made).unwrap();
        std::fs::write(&made, b"").unwrap();
        assert!(ensure_services_dir(&session).is_err(), "not a directory: refused");
    }

    #[test]
    fn session_directories_are_the_logins_or_a_processs_own() {
        let base = std::path::Path::new("/run/user/1");
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        assert_eq!(session_dir_in(base, false, 42), base.join(format!("warpine-pipes-{uid}")));
        assert_eq!(session_dir_in(base, true, 42), base.join(format!("warpine-pipes-{uid}-42")));
    }

    /// Warpine's own pipes closed to a package's processes (ADR-0165
    /// addendum): neither served nor opened, in any case; other pipes
    /// still are.
    #[test]
    fn warpine_pipes_close_to_packages() {
        let dir = tempfile::tempdir().unwrap();
        let mut np = NamedPipes::new(PipeDir::at(dir.path().join("pipes")));
        assert!(np.socket_path("\\PIPE\\WARPINE\\WPS").is_ok(), "open before");
        np.close_warpine_pipes();
        assert_eq!(np.socket_path("\\PIPE\\WARPINE\\WPS").err(), Some(ERROR_ACCESS_DENIED));
        assert_eq!(np.socket_path("\\pipe\\Warpine\\Other").err(), Some(ERROR_ACCESS_DENIED), "any case, any name below");
        let s = spec("\\PIPE\\WARPINE\\WPS", NP_ACCESS_DUPLEX, NP_TYPE_MESSAGE | 1);
        assert_eq!(np.create(s, EndMode::default()).err(), Some(ERROR_ACCESS_DENIED), "not served either");
        assert!(np.socket_path("\\PIPE\\WARPINEX").is_ok() && np.socket_path("\\PIPE\\APP\\WARPINE\\X").is_ok());
        assert!(np.create(spec("\\PIPE\\MINE", NP_ACCESS_DUPLEX, NP_TYPE_MESSAGE | 1), EndMode::default()).is_ok());
    }

    /// A pipe made again at once, before its old thread saw that it was
    /// gone, is a new one (full review 2027-01-02): of its own type, and
    /// still there when that thread has ended.
    #[test]
    fn a_pipe_made_again_at_once_is_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut np = NamedPipes::new(PipeDir::at(dir.path().join("pipes")));
        drop(np.create(spec("\\PIPE\\AGAIN", NP_ACCESS_DUPLEX, NP_TYPE_MESSAGE | 1), EndMode::default()).unwrap());
        let inst = np.create(spec("\\PIPE\\AGAIN", NP_ACCESS_INBOUND, 2), EndMode::default()).unwrap();
        assert_eq!((inst.pipe.spec.open_mode, inst.pipe.spec.pipe_mode), (NP_ACCESS_INBOUND, 2));
        std::thread::sleep(Duration::from_millis(3 * POLL_MS as u64));
        assert!(someone_listens(&np.socket_path("\\PIPE\\AGAIN").unwrap()));
    }

    #[test]
    fn server_and_client() {
        let dir = tempfile::tempdir().unwrap();
        let mut np = NamedPipes::new(PipeDir::at(dir.path().join("pipes")));
        let s = spec("\\PIPE\\Unit\\One", NP_ACCESS_DUPLEX, NP_TYPE_MESSAGE | 1);
        let inst = np.create(s.clone(), EndMode::default()).unwrap();
        assert_eq!(np.create(s.clone(), EndMode::default()).err(), Some(ERROR_PIPE_BUSY), "one instance");
        let path = np.socket_path("\\pipe\\unit\\one").unwrap();
        assert_eq!(inst.state(), NP_STATE_DISCONNECTED);
        // Not listening: busy.
        assert_eq!(open_client(&path, "\\PIPE\\UNIT\\ONE", "C:\\TEST.EXE").err(), Some(ERROR_PIPE_BUSY));
        assert_eq!(probe(&path, "\\PIPE\\UNIT\\ONE"), Ok((false, 50)));
        assert_eq!(wait_for_instance(&path, "\\PIPE\\UNIT\\ONE", 30, &no_stop), Err(ERROR_SEM_TIMEOUT));
        inst.st.lock().unwrap().state = NP_STATE_LISTENING;
        assert_eq!(wait_for_instance(&path, "\\PIPE\\UNIT\\ONE", 30, &no_stop), Ok(()));
        let client = open_client(&path, "\\pipe\\unit\\one", "C:\\APPS\\CLIENT.EXE").unwrap();
        assert_eq!(client.spec.pipe_mode, NP_TYPE_MESSAGE | 1);
        assert_eq!(client.cur_inst, 1);
        // The accept thread connects the instance.
        let deadline = Instant::now() + Duration::from_secs(5);
        while inst.state() != NP_STATE_CONNECTED {
            assert!(Instant::now() < deadline, "not connected");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(inst.client_program().as_deref(), Some("C:\\APPS\\CLIENT.EXE"), "the client's program, as its Warpine named it");
        client.conn.write(b"ping", true, false, &no_stop, &|_| false).unwrap();
        let sconn = inst.conn().unwrap();
        assert_eq!(sconn.read(16, true, false, &no_stop).unwrap().data, b"ping");
        drop(client);
        assert_eq!(inst.state(), NP_STATE_CLOSING);
        // Unknown names are not found.
        let other = np.socket_path("\\PIPE\\NONE").unwrap();
        assert_eq!(open_client(&other, "\\PIPE\\NONE", "").err(), Some(ERROR_FILE_NOT_FOUND));
        // The last instance gone, the name goes away.
        drop(sconn);
        drop(inst);
        let deadline = Instant::now() + Duration::from_secs(5);
        while open_client(&path, "\\PIPE\\UNIT\\ONE", "C:\\TEST.EXE").err() != Some(ERROR_FILE_NOT_FOUND) {
            assert!(Instant::now() < deadline, "the pipe stayed");
            std::thread::sleep(Duration::from_millis(20));
        }
        // And can be created again.
        assert!(np.create(s, EndMode::default()).is_ok());
    }

    /// A directory that others can read is refused.
    #[test]
    fn pipe_dir_must_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let open = dir.path().join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut d = PipeDir::at(open);
        assert!(d.socket_path("\\PIPE\\X").is_err());
        let mut none = PipeDir::default();
        assert!(none.socket_path("\\PIPE\\X").is_err());
    }
}
