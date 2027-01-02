// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Session-wide thread accounting for `THREADS=` (`config_sys.rs`).
//!
//! Every OS/2 process is a Warpine host process of its own (ADR-0020), so
//! the threads of a session are counted in a private directory all its
//! processes share: `WARPINE_THREAD_DIR` (children get it from their parent);
//! else the login's, `$XDG_RUNTIME_DIR/warpine-threads-<uid>`, which every
//! Warpine program of the user joins (ADR-0163 addendum 2026-12-11), or
//! with `WARPINE_SESSION=private` a process's own, `…-<uid>-<pid>`; mode
//! 0700, owned by the user — like the named-pipe directory.
//!
//! - `p-<pid>`: a live process; its record holds its pid, its start time
//!   (field 22 of `/proc/<pid>/stat`, so a reused pid is not mistaken for
//!   it) and its current number of threads.
//! - `r-<pid>-<seq>`: a slot process `<pid>` reserved for a child it is
//!   starting (record: the parent's pid and start time, 1 thread).
//!
//! All reading and writing happens under an exclusive `flock` on the
//! directory itself. A record counts only while its process lives (exists,
//! not a zombie, same start time); a stale or malformed record is removed
//! when it is seen, so a process killed by a signal leaks no slots.
//!
//! Starting a child: the parent reserves a slot (`reserve`) before it
//! spawns — two racing spawns cannot both pass —, passes the reservation's
//! name in `WARPINE_THREAD_SLOT`, then turns it into the child's `p-<pid>`
//! (`commit`) or drops it if the spawn failed (`cancel`). The child at its
//! start (`join`) finds its `p-<pid>` already written, or takes the
//! reservation over itself (whichever comes first, under the lock), or —
//! when neither exists — must find a free slot like a first process.
//!
//! Everything read from the directory is treated as hostile: names are
//! parsed strictly, records are at most `MAX_RECORD` bytes, regular files
//! opened without following links, and at most `MAX_ENTRIES` entries are
//! looked at (more means the session is full).

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::Arc;

use log::warn;

use super::config_sys::MAX_THREADS;
use super::constants::{FIRST_CHILD_PROCESS_ID, MAX_PROCESS_ID};
use super::inherit::next_process_id;
use super::mutex_ext::MutexExt;

/// The session's accounting directory.
pub const THREAD_DIR_ENV: &str = "WARPINE_THREAD_DIR";
/// The reservation a child takes over.
pub const SLOT_ENV: &str = "WARPINE_THREAD_SLOT";
/// Largest record file.
use super::session_records::MAX_RECORD;
/// Most directory entries looked at.
const MAX_ENTRIES: usize = MAX_THREADS as usize + 64;
/// Largest pid Linux hands out (`PID_MAX_LIMIT`).
use super::session_records::PID_MAX;
/// Largest `/proc/<pid>/stat` read.
const MAX_STAT: usize = 4096;
/// Attempts to lock a directory another process removes meanwhile.
const LOCK_ATTEMPTS: usize = 8;
/// The file holding the next OS/2 process id the session gives a child
/// (`inherit.rs`); not a record (`parse_name` passes over it).
const PID_COUNTER: &str = "pid-next";
/// Largest process-id counter file.
const MAX_COUNTER: usize = 16;
/// The shared-memory table (`shared_arena.rs`); not a record either.
pub const SHARED_MEM_TABLE: &str = "shmem";
/// The shared suballocation pools (`suballoc.rs`); not a record either.
pub const SUBALLOC_TABLE: &str = "suballoc";
/// Each ended process's live `DosExecPgm` children, for a parent's
/// `DCWA_PROCESSTREE` wait (ADR-0090 addendum 2026-12-10); not a record.
pub const TREE_TABLE: &str = "trees";
/// Most lines of the tree table (dead children's are pruned at each write).
pub use super::session_records::MAX_TREE_LINES;
/// Largest tree table.
const MAX_TREE_BYTES: usize = MAX_TREE_LINES * 48;
/// The session-wide tables, removed with the last process: one that is not
/// here would keep the session's directory for good.
const TABLES: [&str; 7] =
    [SHARED_MEM_TABLE, SUBALLOC_TABLE, super::pmshapi::USER_PROFILE_TABLE, TREE_TABLE, super::queue_remote::QUEUE_TABLE,
     super::signals::SIGNAL_FOCUS_TABLE, super::sessions::SESSION_TABLE];
/// Tables a package's process may not change, kept in a directory beside
/// the session's (its name and [`GUARDED_SUFFIX`]) that packages are not
/// granted, as they are the session's directory: the user profile
/// `PrfReset` chose, whose objects the Workplace Shell, unconfined, opens
/// and starts (ADR-0169 addendum). Its writers are never packages
/// (`PrfReset` is refused to them, ADR-0165 addendum).
const GUARDED_TABLES: [&str; 1] = [super::pmshapi::USER_PROFILE_TABLE];
/// The end of the name of a session directory's guarded sibling.
pub const GUARDED_SUFFIX: &str = ".guarded";

/// A process: pid and start time (`session_records.rs`, with the shared
/// semaphore slots that record it).
pub use super::session_records::Identity;

/// What the host says of a process's life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Life {
    /// It lives; its start time.
    Since(u64),
    /// No such process, or a zombie.
    Gone,
    /// This process could not look: it has no descriptor or memory left.
    /// Never taken for [`Life::Gone`]: a program that had used up its
    /// descriptors removed the records and the shared memory of the
    /// session's other programs (ADR-0244).
    Unknown,
}

impl Life {
    /// Whether the process that began at `start` may still live: what is
    /// asked before anything of it is removed.
    pub fn may_be(self, start: u64) -> bool {
        match self { Life::Since(s) => s == start, Life::Gone => false, Life::Unknown => true }
    }

    /// Whether any process of the number may live.
    pub fn may_live(self) -> bool { self != Life::Gone }
}

/// The [`Life`] of process `pid`.
pub type LifeFn = Arc<dyn Fn(u32) -> Life + Send + Sync>;

/// Whether `who` may still run ([`Life::may_be`]).
pub fn may_run(who: Identity) -> bool { proc_life(who.pid).may_be(who.start) }

/// This process could not look: see [`Life::Unknown`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CannotTell;

/// Whether `e` says that this process ran out of something, and nothing
/// about what it asked for.
pub fn ran_out(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::EMFILE | libc::ENFILE | libc::ENOMEM | libc::ENOBUFS))
}

/// The start time in a `/proc/<pid>/stat` line, `None` for a zombie or a
/// malformed line.
pub use super::session_records::parse_stat;

/// Process `pid`'s `/proc/<pid>/stat` line; `None` when there is no such
/// process.
fn proc_stat(pid: u32) -> Result<Option<Vec<u8>>, CannotTell> {
    if pid == 0 || pid > PID_MAX { return Ok(None); }
    let mut buf = Vec::with_capacity(512);
    match File::open(format!("/proc/{pid}/stat")).and_then(|f| f.take(MAX_STAT as u64).read_to_end(&mut buf)) {
        Ok(_) => Ok(Some(buf)),
        Err(e) if ran_out(&e) => Err(CannotTell),
        Err(_) => Ok(None),
    }
}

/// [`LifeFn`] from `/proc`.
pub fn proc_life(pid: u32) -> Life {
    match proc_stat(pid) {
        Ok(stat) => stat.and_then(|s| parse_stat(&s)).map_or(Life::Gone, Life::Since),
        Err(CannotTell) => Life::Unknown,
    }
}

/// The start time of process `pid`, when it is known to live. What is to
/// be removed when a process has ended asks [`proc_life`].
pub fn proc_start_time(pid: u32) -> Option<u64> {
    match proc_life(pid) { Life::Since(start) => Some(start), Life::Gone | Life::Unknown => None }
}

/// The parent of live process `pid` (`None`: no such process, or a zombie).
pub fn proc_parent(pid: u32) -> Result<Option<u32>, CannotTell> {
    Ok(proc_stat(pid)?.and_then(|s| super::session_records::parse_stat_parent(&s)))
}

/// One record: whose, how many threads, and the OS/2 process id it stands
/// for (a `p-` record: the process's own; an `r-` record: the child's).
/// Its codec is `session_records.rs`'s (fuzzed as `session_records`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Record {
    who: Identity,
    threads: u32,
    os2pid: u32,
}

impl Record {
    fn encode(&self) -> String {
        super::session_records::ThreadRecord { pid: self.who.pid, start: self.who.start, threads: self.threads,
                                               os2pid: self.os2pid }.encode()
    }

    fn decode(bytes: &[u8]) -> Option<Record> {
        let r = super::session_records::ThreadRecord::decode(bytes, MAX_THREADS, MAX_PROCESS_ID)?;
        Some(Record { who: Identity { pid: r.pid, start: r.start }, threads: r.threads, os2pid: r.os2pid })
    }
}

/// What a directory entry's name says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Process(u32),
    Reservation(u32, u32),
}

fn parse_u32(s: &str) -> Option<u32> {
    (!s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok()).flatten()
}

fn parse_name(name: &OsStr) -> Option<Entry> {
    let name = name.to_str()?;
    if let Some(pid) = name.strip_prefix("p-") {
        return parse_u32(pid).map(Entry::Process);
    }
    let (pid, seq) = name.strip_prefix("r-")?.split_once('-')?;
    Some(Entry::Reservation(parse_u32(pid)?, parse_u32(seq)?))
}

fn process_name(pid: u32) -> String { format!("p-{pid}") }

/// The session directory, locked.
struct Locked {
    dir: File,
}

impl Locked {
    fn path(&self, name: &str) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}/{name}", self.dir.as_raw_fd()))
    }

    /// The record in `name`; `Ok(None)` when there is none.
    fn read(&self, name: &str) -> std::io::Result<Option<Option<Record>>> {
        let f = match OpenOptions::new().read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(self.path(name)) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) if ran_out(&e) => return Err(e),
            // A link or something else odd: malformed.
            Err(_) => return Ok(Some(None)),
        };
        let meta = f.metadata()?;
        if !meta.is_file() || meta.len() > MAX_RECORD as u64 { return Ok(Some(None)); }
        let mut buf = Vec::with_capacity(MAX_RECORD);
        f.take(MAX_RECORD as u64 + 1).read_to_end(&mut buf)?;
        Ok(Some(Record::decode(&buf)))
    }

    fn write(&self, name: &str, rec: &Record) -> std::io::Result<()> {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600)
            .custom_flags(libc::O_NOFOLLOW).open(self.path(name))?;
        f.write_all(rec.encode().as_bytes())
    }

    fn remove(&self, name: &str) {
        let _ = std::fs::remove_file(self.path(name));
    }

    /// The session's next process id not in `busy` (`FIRST_CHILD_PROCESS_ID`
    /// when the counter is missing or malformed); the counter moves on past
    /// it. Ids wrap after `MAX_PROCESS_ID`, so a long session comes back to
    /// ids still in use: a live process's, or a dead one's that a table
    /// still names (security audit 2026-11-25).
    fn take_process_id(&self, busy: &HashSet<u32>) -> std::io::Result<u32> {
        let current = match OpenOptions::new().read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(self.path(PID_COUNTER)) {
            Ok(f) => {
                let meta = f.metadata()?;
                let mut buf = Vec::with_capacity(MAX_COUNTER);
                if meta.is_file() && meta.len() <= MAX_COUNTER as u64 {
                    f.take(MAX_COUNTER as u64).read_to_end(&mut buf)?;
                }
                parse_counter(&buf)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) if ran_out(&e) => return Err(e),
            // A link or something else odd: start again.
            Err(_) => { self.remove(PID_COUNTER); None }
        };
        let mut id = current.unwrap_or(FIRST_CHILD_PROCESS_ID);
        for _ in FIRST_CHILD_PROCESS_ID..=MAX_PROCESS_ID {
            if !busy.contains(&id) { break; }
            id = next_process_id(id);
        }
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600)
            .custom_flags(libc::O_NOFOLLOW).open(self.path(PID_COUNTER))?;
        f.write_all(format!("{}\n", next_process_id(id)).as_bytes())?;
        Ok(id)
    }
}

/// The id in a process-id counter file: `<id>\n` within the numbering.
fn parse_counter(bytes: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
    let id = parse_u32(text)?;
    (FIRST_CHILD_PROCESS_ID..=MAX_PROCESS_ID).contains(&id).then_some(id)
}

/// Where the session directory is.
#[derive(Debug, Clone)]
pub struct SessionDir {
    path: PathBuf,
}

impl SessionDir {
    pub fn at(path: PathBuf) -> Self { SessionDir { path } }

    /// `WARPINE_THREAD_DIR`, else the login's (one for every Warpine
    /// program of this user, ADR-0163 addendum 2026-12-11) or, with
    /// `WARPINE_SESSION=private`, a new one for this process; both under
    /// `$XDG_RUNTIME_DIR` (or the temporary directory). Removes what killed
    /// private sessions left behind there (never the login's directory, whose
    /// name has no process id).
    pub fn from_env() -> Self {
        let (own, base) = Self::named_by_env();
        if let Some(base) = base {
            let life: LifeFn = Arc::new(proc_life);
            sweep_stale(&base, &own.path, &life);
        }
        own
    }

    /// [`from_env`](Self::from_env)'s directory, and the one it lies in
    /// unless `WARPINE_THREAD_DIR` names it. Touches nothing.
    pub fn named_by_env() -> (Self, Option<PathBuf>) {
        // An input method engine's package: as `PipeDir::from_env`.
        let own_session = crate::input::engine::own_session();
        if !own_session && let Some(p) = std::env::var_os(THREAD_DIR_ENV).filter(|p| !p.is_empty()) {
            return (Self::at(PathBuf::from(p)), None);
        }
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let private = own_session || std::env::var_os(super::npipe::SESSION_ENV).is_some_and(|v| v == super::npipe::SESSION_PRIVATE);
        (Self::at(session_dir_in(&base, private, std::process::id())), Some(base))
    }

    /// Whether this is the login's directory (`warpine-threads-<uid>`),
    /// which independent programs join, rather than a private one.
    pub fn is_login_session(&self) -> bool {
        self.path.file_name().and_then(OsStr::to_str) == Some(&format!("{SESSION_PREFIX}{}", euid()))
    }

    pub fn path(&self) -> &PathBuf { &self.path }

    /// The directory beside it holding [`GUARDED_TABLES`].
    pub fn guarded_path(&self) -> PathBuf { guarded_of(&self.path) }

    /// Make (if needed), open and lock the directory: a real directory of
    /// this user, closed to everyone else. A directory removed by another
    /// process while this one waited for the lock is made again.
    fn lock(&self) -> std::io::Result<Locked> {
        for _ in 0..LOCK_ATTEMPTS {
            match std::fs::DirBuilder::new().mode(0o700).create(&self.path) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            let dir = OpenOptions::new().read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(&self.path)?;
            let meta = dir.metadata()?;
            if !meta.is_dir() || meta.uid() != euid() || meta.mode() & 0o077 != 0 {
                return Err(std::io::Error::other("thread directory is not private"));
            }
            dir.lock()?;
            // Still the directory at the path (not removed meanwhile)?
            let now = dir.metadata()?;
            let same = std::fs::symlink_metadata(&self.path)
                .is_ok_and(|p| p.dev() == now.dev() && p.ino() == now.ino());
            if now.nlink() > 0 && same {
                return Ok(Locked { dir });
            }
        }
        Err(std::io::Error::other("thread directory keeps disappearing"))
    }
}

/// The start of a session directory's name: `warpine-threads-<uid>` (the
/// login's) or `warpine-threads-<uid>-<pid>` (a private session's).
pub const SESSION_PREFIX: &str = "warpine-threads-";

/// This user's sessions' directories in `base`: the login's, there or not,
/// and those of private sessions.
pub fn own_sessions(base: &std::path::Path) -> Vec<std::path::PathBuf> {
    let login = format!("{SESSION_PREFIX}{}", euid());
    let private = |n: &str| n.strip_prefix(&login).and_then(|r| r.strip_prefix('-')).is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()));
    let found = std::fs::read_dir(base).into_iter().flatten().flatten().filter(|e| e.file_name().to_str().is_some_and(private)).map(|e| e.path());
    std::iter::once(base.join(&login)).chain(found).collect()
}

/// The session directory under `base`: the login's, or process `pid`'s own.
fn session_dir_in(base: &std::path::Path, private: bool, pid: u32) -> PathBuf {
    let uid = euid();
    base.join(if private { format!("{SESSION_PREFIX}{uid}-{pid}") } else { format!("{SESSION_PREFIX}{uid}") })
}
/// Most entries of the runtime directory a sweep looks at.
const MAX_SWEPT: usize = 4096;

/// Remove this user's session directories in `base` that no live process
/// uses any more, except `own`: a session whose last process was killed
/// leaves its directory behind (`ThreadSession::leave` removes it
/// otherwise). A directory stays while a record names a live process, or
/// while it has no record and the process its name gives lives (it may be
/// starting). Only the files a session writes are removed, so a directory
/// holding anything else stays too. Returns how many were removed.
pub fn sweep_stale(base: &std::path::Path, own: &std::path::Path, life: &LifeFn) -> usize {
    let prefix = format!("{SESSION_PREFIX}{}-", euid());
    let Ok(entries) = std::fs::read_dir(base) else { return 0 };
    let mut removed = 0;
    for entry in entries.take(MAX_SWEPT).flatten() {
        let name = entry.file_name();
        let Some(rest) = name.to_str().and_then(|n| n.strip_prefix(&prefix)) else { continue };
        // A guarded sibling whose session directory is gone.
        if let Some(creator) = rest.strip_suffix(GUARDED_SUFFIX).and_then(parse_u32) {
            let session = base.join(format!("{prefix}{creator}"));
            if session != own && std::fs::symlink_metadata(&session).is_err() {
                remove_guarded(&session);
            }
            continue;
        }
        let Some(creator) = parse_u32(rest) else { continue };
        let path = entry.path();
        if path == own { continue; }
        if remove_if_stale(&path, creator, life) {
            log::debug!("removed the stale session directory {}", path.display());
            removed += 1;
        }
    }
    removed
}

/// [`sweep_stale`] for one directory, under its lock.
fn remove_if_stale(path: &std::path::Path, creator: u32, life: &LifeFn) -> bool {
    // Not made again by `lock` when it is gone meanwhile.
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) { return false; }
    let Ok(l) = SessionDir::at(path.to_path_buf()).lock() else { return false };
    let Ok(entries) = std::fs::read_dir(l.path("")) else { return false };
    let mut records = Vec::new();
    for e in entries.take(MAX_ENTRIES).flatten() {
        let file = e.file_name();
        if parse_name(&file).is_none() { continue; }
        let Some(name) = file.to_str() else { continue };
        match l.read(name) {
            Ok(Some(Some(rec))) if life(rec.who.pid).may_be(rec.who.start) => return false,
            Ok(_) => records.push(name.to_string()),
            Err(_) => return false,
        }
    }
    if records.is_empty() && life(creator).may_live() { return false; }
    for name in &records { l.remove(name); }
    remove_tables(&l);
    remove_guarded(path);
    std::fs::remove_dir(path).is_ok()
}

/// The process-id counter and the tables of a session that has ended, with
/// what a process killed while it wrote one left.
fn remove_tables(l: &Locked) {
    l.remove(PID_COUNTER);
    for t in TABLES {
        l.remove(t);
        l.remove(&format!("{t}.new"));
    }
}

/// The guarded sibling of session directory `path`.
fn guarded_of(path: &std::path::Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(GUARDED_SUFFIX);
    PathBuf::from(p)
}

/// Open `path`, a directory of this user closed to everyone else, without
/// following a link (made first when `create`); `None` when it is missing.
fn open_private_dir(path: &std::path::Path, create: bool) -> std::io::Result<Option<File>> {
    if create {
        match std::fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    let dir = match OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path) {
        Ok(d) => d,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = dir.metadata()?;
    if !meta.is_dir() || meta.uid() != euid() || meta.mode() & 0o077 != 0 {
        return Err(std::io::Error::other("guarded session directory is not private"));
    }
    Ok(Some(dir))
}

/// Remove the guarded sibling of session directory `path`, with the tables
/// in it (called under the session directory's lock, when the session
/// ends). Nothing is touched when there is none, as in a package's process.
fn remove_guarded(path: &std::path::Path) {
    let guarded = guarded_of(path);
    if std::fs::symlink_metadata(&guarded).is_err() { return; }
    if let Ok(Some(dir)) = open_private_dir(&guarded, false) {
        for t in GUARDED_TABLES {
            for name in [t.to_string(), format!("{t}.new")] {
                let _ = std::fs::remove_file(format!("/proc/self/fd/{}/{name}", dir.as_raw_fd()));
            }
        }
        // The package records (ADR-0172 addendum 2026-12-10, part 2).
        if let Ok(entries) = std::fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd())) {
            for e in entries.take(MAX_ENTRIES).flatten() {
                let name = e.file_name();
                if name.to_str().is_some_and(|n| n.starts_with(PACKAGE_RECORD_PREFIX)) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
    let _ = std::fs::remove_dir(&guarded);
}

/// The start of a package record's name in the guarded directory:
/// `pkg-<host pid>`, holding `<start time> <package id>` (ADR-0172
/// addendum 2026-12-10, part 2). Written only by unconfined Warpine code
/// (a package's anchor, or the process itself before it confines itself),
/// read by any process of the session, packages' too (read-only).
pub const PACKAGE_RECORD_PREFIX: &str = "pkg-";
/// Largest package record.
const MAX_PACKAGE_RECORD: usize = 256;

/// What a session's directory records of one of its processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessRecord {
    pub os2pid: u32,
    pub threads: u32,
}

/// The record of process `who` in session directory `session`, for a reader
/// that is no part of the session: without the directory's lock, which a
/// process that hangs may hold. A record being written is read again.
pub fn record_of(session: &std::path::Path, who: Identity) -> Option<ProcessRecord> {
    const TRIES: u32 = 3;
    let dir = open_private_dir(session, false).ok()??;
    let locked = Locked { dir };
    for _ in 0..TRIES {
        match locked.read(&process_name(who.pid)).ok()? {
            None => return None,
            Some(Some(r)) => return (r.who == who).then_some(ProcessRecord { os2pid: r.os2pid, threads: r.threads }),
            Some(None) => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    }
    None
}

/// The guarded directory of session directory `session`, as it is (not
/// made).
pub fn guarded_of_session(session: &std::path::Path) -> PathBuf { guarded_of(session) }

/// The guarded directory of session directory `session` (the thread
/// session's), made when missing.
pub fn guarded_dir(session: &std::path::Path) -> PathBuf {
    let g = guarded_of(session);
    let _ = open_private_dir(&g, true);
    g
}

/// Record that host process `pid` (started at `start`) is package
/// `package`'s.
pub fn write_package_record(guarded: &std::path::Path, pid: u32, start: u64, package: &str) -> std::io::Result<()> {
    let dir = open_private_dir(guarded, true)?.ok_or_else(|| std::io::Error::other("no guarded directory"))?;
    let at = |name: &str| format!("/proc/self/fd/{}/{name}", dir.as_raw_fd());
    let name = format!("{PACKAGE_RECORD_PREFIX}{pid}");
    let aside = format!("{name}.new");
    let _ = std::fs::remove_file(at(&aside));
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW).open(at(&aside))?;
    f.write_all(format!("{start} {package}\n").as_bytes())?;
    drop(f);
    std::fs::rename(at(&aside), at(&name))
}

/// Forget host process `pid`'s package record.
pub fn remove_package_record(guarded: &std::path::Path, pid: u32) {
    if let Ok(Some(dir)) = open_private_dir(guarded, false) {
        let _ = std::fs::remove_file(format!("/proc/self/fd/{}/{PACKAGE_RECORD_PREFIX}{pid}", dir.as_raw_fd()));
    }
}

/// The package of live host process `pid`, by its record (its start time
/// checked against `life`); `None` without one. [`CannotTell`] is no
/// answer to let anything through by.
pub fn package_of(guarded: &std::path::Path, pid: u32, life: &dyn Fn(u32) -> Life) -> Result<Option<String>, CannotTell> {
    let path = guarded.join(format!("{PACKAGE_RECORD_PREFIX}{pid}"));
    let mut buf = Vec::new();
    match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)
        .and_then(|f| f.take(MAX_PACKAGE_RECORD as u64).read_to_end(&mut buf)) {
        Ok(_) => {}
        Err(e) if ran_out(&e) => return Err(CannotTell),
        Err(_) => return Ok(None),
    }
    let Some((start, package)) = parse_package_record(&buf) else { return Ok(None) };
    match life(pid) {
        Life::Unknown => Err(CannotTell),
        life => Ok((life == Life::Since(start)).then_some(package)),
    }
}

/// A package record's start time and package ID.
pub fn parse_package_record(bytes: &[u8]) -> Option<(u64, String)> {
    let text = std::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
    let (start, package) = text.split_once(' ')?;
    let start = start.parse().ok()?;
    (!package.is_empty() && package.len() <= 128 && !package.contains(char::is_whitespace))
        .then(|| (start, package.to_string()))
}

fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// Why a slot cannot be had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Full {
    /// The session runs `limit` threads already.
    Limit,
}

/// A slot reserved for a child being started.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "a reservation is committed or cancelled"]
pub struct Reservation {
    name: Option<String>,
}

impl Reservation {
    /// The name the child gets in `WARPINE_THREAD_SLOT` (`None`: the
    /// session is not shared).
    pub fn name(&self) -> Option<&str> { self.name.as_deref() }
}

/// This process's part of the session.
pub struct ThreadSession {
    dir: SessionDir,
    limit: u32,
    me: Identity,
    /// This process's OS/2 process id (`pib_ulpid`).
    os2pid: u32,
    /// Threads this process runs (as recorded).
    threads: u32,
    next_seq: u32,
    life: LifeFn,
    /// The directory cannot be used: only this process's threads count.
    local_only: bool,
    /// The process left the session (it is ending): nothing more is
    /// written, so a thread ending meanwhile cannot bring the record back.
    left: bool,
}

impl ThreadSession {
    /// The session directory's path (its tables are files in it).
    pub fn dir_path(&self) -> &std::path::Path { self.dir.path() }

    /// A session at `dir` with `limit` threads for process `me`.
    pub fn new(dir: SessionDir, limit: u32, me: Identity, life: LifeFn) -> Self {
        ThreadSession { dir, limit, me, os2pid: 0, threads: 0, next_seq: 0, life, local_only: false, left: false }
    }

    /// The same session for OS/2 process `os2pid`.
    pub fn with_os2pid(mut self, os2pid: u32) -> Self {
        self.os2pid = os2pid;
        self
    }

    /// This process's OS/2 process id.
    pub fn os2pid(&self) -> u32 { self.os2pid }

    /// This host process.
    pub fn identity(&self) -> Identity { self.me }

    /// This host process in the session of the environment.
    pub fn for_this_process(limit: u32) -> Self {
        let pid = std::process::id();
        let start = proc_start_time(pid).unwrap_or(0);
        Self::new(SessionDir::from_env(), limit, Identity { pid, start }, Arc::new(proc_life))
    }

    pub fn limit(&self) -> u32 { self.limit }
    pub fn threads(&self) -> u32 { self.threads }
    pub fn dir(&self) -> &SessionDir { &self.dir }

    /// Whether the session directory is in use (not fallen back to counting
    /// this process's threads only).
    pub fn is_shared(&self) -> bool { !self.local_only && !self.left }

    /// Whether another live process (or a child being started) is in the
    /// directory: one that may hold the session's segments
    /// (`segment_share.rs`). True when the directory cannot be read.
    pub fn has_other_members(&self) -> bool {
        if !self.is_shared() { return false; }
        self.dir.lock().and_then(|l| self.others(&l)).map_or(true, |n| n > 0)
    }

    fn is_alive(&self, who: Identity) -> bool {
        (self.life)(who.pid).may_be(who.start)
    }

    /// Threads counted by every live record except this process's own
    /// `p-` file; stale and malformed records are removed. More than
    /// `MAX_ENTRIES` entries count as a full session.
    fn others(&self, l: &Locked) -> std::io::Result<u64> {
        let own = process_name(self.me.pid);
        let mut total = 0u64;
        let mut seen = HashSet::new();
        for (i, entry) in std::fs::read_dir(l.path(""))?.enumerate() {
            if i >= MAX_ENTRIES { return Ok(u64::from(self.limit)); }
            let entry = entry?;
            let file = entry.file_name();
            let Some(kind) = parse_name(&file) else { continue };
            let Some(name) = file.to_str() else { continue };
            if name == own || !seen.insert(name.to_owned()) { continue; }
            let owner = match kind { Entry::Process(p) | Entry::Reservation(p, _) => p };
            match l.read(name)? {
                None => {}
                Some(Some(rec)) if rec.who.pid == owner && self.is_alive(rec.who) => {
                    total = total.saturating_add(u64::from(rec.threads));
                }
                Some(_) => l.remove(name),
            }
        }
        Ok(total)
    }

    fn own_record(&self) -> Record { Record { who: self.me, threads: self.threads, os2pid: self.os2pid } }

    fn fall_back(&mut self, what: &str, e: &std::io::Error) {
        if !self.local_only {
            warn!("thread accounting: {what}: {e}; counting this process's threads only");
            self.local_only = true;
        }
    }

    /// Enter the session as a process with thread 1: take over the slot
    /// the parent reserved (`slot`, `WARPINE_THREAD_SLOT`) or a free one.
    pub fn join(&mut self, slot: Option<&str>) -> Result<(), Full> {
        match self.try_join(slot) {
            Ok(r) => r,
            Err(e) => {
                self.fall_back("cannot join the session", &e);
                self.threads = 1;
                Ok(())
            }
        }
    }

    fn try_join(&mut self, slot: Option<&str>) -> std::io::Result<Result<(), Full>> {
        let l = self.dir.lock()?;
        let own = process_name(self.me.pid);
        let mine = matches!(l.read(&own)?, Some(Some(rec)) if rec.who == self.me);
        let reserved = !mine && match slot.and_then(|s| parse_name(OsStr::new(s)).map(|k| (s, k))) {
            Some((s, Entry::Reservation(owner, _))) => match l.read(s)? {
                Some(Some(rec)) if rec.who.pid == owner && self.is_alive(rec.who) => {
                    l.remove(s);
                    true
                }
                _ => false,
            },
            _ => false,
        };
        if !mine && !reserved && self.others(&l)?.saturating_add(1) > u64::from(self.limit) {
            return Ok(Err(Full::Limit));
        }
        self.threads = 1;
        l.write(&own, &self.own_record())?;
        Ok(Ok(()))
    }

    /// A slot for one more thread of this process.
    pub fn acquire_thread(&mut self) -> Result<(), Full> {
        if self.left { return Err(Full::Limit); }
        if self.local_only { return self.acquire_local(); }
        let r = (|| {
            let l = self.dir.lock()?;
            let used = self.others(&l)?.saturating_add(u64::from(self.threads));
            if used.saturating_add(1) > u64::from(self.limit) { return Ok(Err(Full::Limit)); }
            self.threads += 1;
            if let Err(e) = l.write(&process_name(self.me.pid), &self.own_record()) {
                self.threads -= 1;
                return Err(e);
            }
            Ok(Ok(()))
        })();
        r.unwrap_or_else(|e| { self.fall_back("cannot count threads", &e); self.acquire_local() })
    }

    fn acquire_local(&mut self) -> Result<(), Full> {
        if self.threads >= self.limit { return Err(Full::Limit); }
        self.threads += 1;
        Ok(())
    }

    /// One thread of this process ended.
    pub fn release_thread(&mut self) {
        self.threads = self.threads.saturating_sub(1);
        if self.local_only || self.left { return; }
        if let Ok(l) = self.dir.lock() {
            let _ = l.write(&process_name(self.me.pid), &self.own_record());
        }
    }

    /// Reserve a slot for thread 1 of a child about to be started.
    /// `child` is the OS/2 process id the child will have.
    pub fn reserve(&mut self, child: u32) -> Result<Reservation, Full> {
        if self.left { return Err(Full::Limit); }
        if self.local_only { return Ok(Reservation { name: None }); }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        let name = format!("r-{}-{seq}", self.me.pid);
        let r = (|| {
            let l = self.dir.lock()?;
            let used = self.others(&l)?.saturating_add(u64::from(self.threads));
            if used.saturating_add(1) > u64::from(self.limit) { return Ok(Err(Full::Limit)); }
            l.write(&name, &Record { who: self.me, threads: 1, os2pid: child })?;
            Ok(Ok(()))
        })();
        match r {
            Ok(Ok(())) => Ok(Reservation { name: Some(name) }),
            Ok(Err(f)) => Err(f),
            Err(e) => {
                self.fall_back("cannot reserve a slot", &e);
                Ok(Reservation { name: None })
            }
        }
    }

    /// The child of `res` started as host process `child` (`None`: the
    /// spawn failed): its slot becomes its `p-` record — unless it already
    /// took the reservation over — or is given back.
    pub fn settle(&mut self, res: Reservation, child: Option<u32>) {
        let Some(name) = res.name else { return };
        if self.left { return; }
        let Ok(l) = self.dir.lock() else { return };
        let os2pid = match l.read(&name) {
            Ok(Some(rec)) => rec.map_or(0, |r| r.os2pid),
            _ => return,
        };
        l.remove(&name);
        let Some(pid) = child.filter(|&p| p != 0 && p <= PID_MAX) else { return };
        if let Life::Since(start) = (self.life)(pid) {
            let own = process_name(pid);
            if !matches!(l.read(&own), Ok(Some(Some(_)))) {
                let _ = l.write(&own, &Record { who: Identity { pid, start }, threads: 1, os2pid });
            }
        }
    }

    /// The OS/2 ids this process tree still uses: its live processes' and
    /// the shared memory's holders (`None`: the directory cannot be used).
    pub fn busy_process_ids(&mut self) -> Option<HashSet<u32>> {
        if self.local_only || self.left { return None; }
        self.dir.lock().and_then(|l| {
            let tables = SessionTables { l, session: self };
            let mut busy = tables.live_processes()?;
            if let Some(bytes) = tables.read(SHARED_MEM_TABLE, super::shared_arena::MAX_TABLE_BYTES)? {
                busy.extend(super::shared_arena::table_holders(&bytes));
            }
            Ok(busy)
        }).ok()
    }

    /// A new OS/2 process id for a child (`None`: the session directory
    /// cannot be used, or the process is leaving).
    pub fn next_process_id(&mut self) -> Option<u32> {
        if self.local_only || self.left { return None; }
        let taken = self.dir.lock().and_then(|l| {
            let tables = SessionTables { l, session: self };
            let mut busy = tables.live_processes()?;
            if let Some(bytes) = tables.read(SHARED_MEM_TABLE, super::shared_arena::MAX_TABLE_BYTES)? {
                busy.extend(super::shared_arena::table_holders(&bytes));
            }
            tables.l.take_process_id(&busy)
        });
        match taken {
            Ok(id) => Some(id),
            Err(e) => { self.fall_back("cannot number a child process", &e); None }
        }
    }

    /// The process ends: its record goes, and the directory too once empty.
    pub fn leave(&mut self) {
        self.threads = 0;
        if self.local_only || std::mem::replace(&mut self.left, true) { return; }
        if let Ok(l) = self.dir.lock() {
            l.remove(&process_name(self.me.pid));
            // Records of processes that were killed go too (a scan removes
            // them), then — with no live process left — the process-id
            // counter, the tables and the directory. A process with a
            // record left (a package's anchor waiting for the process in
            // its namespaces, ADR-0169) tries none of it: inside, a
            // package cannot remove the directory from the runtime
            // directory (its anchor does).
            let _ = self.others(&l);
            if !self.any_record(&l) {
                remove_tables(&l);
                remove_guarded(&self.dir.path);
                super::segment_share::remove_files(&super::npipe::services_dir(&self.dir.path));
                let _ = std::fs::remove_dir(&self.dir.path);
            }
        }
    }

    /// Whether the directory still holds a record (of a live process with
    /// no threads counted, or one being started).
    fn any_record(&self, l: &Locked) -> bool {
        std::fs::read_dir(l.path("")).map_or(true, |entries| {
            entries.take(MAX_ENTRIES).flatten().any(|e| parse_name(&e.file_name()).is_some())
        })
    }
}

/// The directory a table is in ([`SessionTables::place`]).
struct TablePlace {
    fd: std::os::fd::RawFd,
    /// The guarded directory, kept open while its files are reached.
    _dir: Option<File>,
}

impl TablePlace {
    fn at(&self, name: &str) -> PathBuf { PathBuf::from(format!("/proc/self/fd/{}/{name}", self.fd)) }
}

/// The session directory locked for a session-wide table kept beside the
/// records (`shared_arena.rs`). Everything read is treated as hostile.
pub struct SessionTables<'a> {
    l: Locked,
    session: &'a ThreadSession,
}

impl ThreadSession {
    /// Lock the directory for its tables; an error when it is not in use
    /// (this process counts locally, or is leaving).
    pub fn tables(&self) -> std::io::Result<SessionTables<'_>> {
        if self.local_only || self.left {
            return Err(std::io::Error::other("the session directory is not in use"));
        }
        Ok(SessionTables { l: self.dir.lock()?, session: self })
    }
}

impl SessionTables<'_> {
    /// Table `name`, at most `max` bytes (`None`: there is none; a link or
    /// something other than a file is removed and read as none). A larger
    /// file is an error (`InvalidData`) and kept: read as empty, the next
    /// write would drop every live process's lines (code review 2026-12-08,
    /// round 2: a package could wipe the queue table); its writers refuse
    /// new entries instead.
    pub fn read(&self, name: &str, max: usize) -> std::io::Result<Option<Vec<u8>>> {
        let Some(place) = self.place(name, false)? else { return Ok(None) };
        let at = |n: &str| place.at(n);
        let f = match OpenOptions::new().read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(at(name)) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            // Not the table's fault, so it stays (ADR-0244: it was removed,
            // and every other program of the session lost its blocks).
            Err(e) if ran_out(&e) => return Err(e),
            Err(_) => { let _ = std::fs::remove_file(at(name)); return Ok(None); }
        };
        let meta = f.metadata()?;
        if !meta.is_file() {
            let _ = std::fs::remove_file(at(name));
            return Ok(None);
        }
        if meta.len() > max as u64 {
            return Err(std::io::Error::new(ErrorKind::InvalidData, format!("table {name} is larger than {max} bytes")));
        }
        let mut buf = Vec::with_capacity(meta.len() as usize);
        f.take(max as u64).read_to_end(&mut buf)?;
        Ok(Some(buf))
    }

    /// Replace table `name` with `bytes` (written aside, then renamed over
    /// it, so a process killed meanwhile leaves the old table).
    pub fn write(&self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        debug_assert!(TABLES.contains(&name), "{name} is not removed with the session");
        let Some(place) = self.place(name, true)? else {
            return Err(std::io::Error::other("no guarded session directory"));
        };
        let at = |n: &str| place.at(n);
        let aside = format!("{name}.new");
        let _ = std::fs::remove_file(at(&aside));
        let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600)
            .custom_flags(libc::O_NOFOLLOW).open(at(&aside))?;
        f.write_all(bytes)?;
        drop(f);
        std::fs::rename(at(&aside), at(name))
    }

    /// The directory table `name` is in: the session's own (locked
    /// already) or, for a guarded table, its sibling, made when `create`;
    /// `None` when that is missing.
    fn place(&self, name: &str, create: bool) -> std::io::Result<Option<TablePlace>> {
        if !GUARDED_TABLES.contains(&name) {
            return Ok(Some(TablePlace { fd: self.l.dir.as_raw_fd(), _dir: None }));
        }
        let Some(dir) = open_private_dir(&self.session.dir.guarded_path(), create)? else { return Ok(None) };
        Ok(Some(TablePlace { fd: dir.as_raw_fd(), _dir: Some(dir) }))
    }

    /// The host process of live session process `os2pid` (its `p-`
    /// record; a reservation is no process yet), or `None`.
    pub fn host_of(&self, os2pid: u32) -> std::io::Result<Option<Identity>> {
        Ok(self.record_of(os2pid)?.map(|rec| rec.who))
    }

    /// How many threads live session process `os2pid` has, or `None`.
    pub fn threads_of(&self, os2pid: u32) -> std::io::Result<Option<u32>> {
        Ok(self.record_of(os2pid)?.map(|rec| rec.threads))
    }

    /// The record of `os2pid`'s program: a package's anchor has the same
    /// id, and no thread of the program's.
    fn record_of(&self, os2pid: u32) -> std::io::Result<Option<Record>> {
        let mut anchor = None;
        for (i, entry) in std::fs::read_dir(self.l.path(""))?.enumerate() {
            if i >= MAX_ENTRIES { break; }
            let file = entry?.file_name();
            let Some(Entry::Process(owner)) = parse_name(&file) else { continue };
            let Some(name) = file.to_str() else { continue };
            if let Some(Some(rec)) = self.l.read(name)?
                && rec.who.pid == owner && rec.os2pid == os2pid && self.session.is_alive(rec.who) {
                if rec.threads > 0 { return Ok(Some(rec)); }
                anchor = Some(rec);
            }
        }
        Ok(anchor)
    }

    /// The OS/2 id of live session process `host_pid` (its `p-` record),
    /// or `None`.
    pub fn os2_of_host(&self, host_pid: u32) -> std::io::Result<Option<u32>> {
        let name = process_name(host_pid);
        Ok(match self.l.read(&name)? {
            Some(Some(rec)) if rec.who.pid == host_pid && self.session.is_alive(rec.who) => Some(rec.os2pid),
            _ => None,
        })
    }

    /// Whether process `who` still runs (the same start time).
    pub fn is_alive(&self, who: Identity) -> bool {
        self.session.is_alive(who)
    }

    /// This process.
    pub fn me(&self) -> Identity {
        self.session.me
    }

    /// The OS/2 process ids of the session's live processes and of the
    /// children being started (their reservations).
    pub fn live_processes(&self) -> std::io::Result<HashSet<u32>> {
        let mut live = HashSet::new();
        live.insert(self.session.os2pid);
        for (i, entry) in std::fs::read_dir(self.l.path(""))?.enumerate() {
            if i >= MAX_ENTRIES { break; }
            let entry = entry?;
            let file = entry.file_name();
            let Some(kind) = parse_name(&file) else { continue };
            let Some(name) = file.to_str() else { continue };
            let owner = match kind { Entry::Process(p) | Entry::Reservation(p, _) => p };
            if let Some(Some(rec)) = self.l.read(name)?
                && rec.who.pid == owner && self.session.is_alive(rec.who) {
                live.insert(rec.os2pid);
            }
        }
        Ok(live)
    }
}

/// The process's thread accounting: inactive (unit tests' loaders) or a
/// session.
#[derive(Default)]
pub enum ThreadSlots {
    #[default]
    Inactive,
    Session(Box<ThreadSession>),
}

impl ThreadSlots {
    pub fn acquire_thread(&mut self) -> Result<(), Full> {
        match self { ThreadSlots::Inactive => Ok(()), ThreadSlots::Session(s) => s.acquire_thread() }
    }

    pub fn release_thread(&mut self) {
        if let ThreadSlots::Session(s) = self { s.release_thread(); }
    }

    /// Reserve a child's slot and pass the session to `cmd`.
    pub fn reserve_for(&mut self, cmd: &mut std::process::Command, child: u32) -> Result<Reservation, Full> {
        let ThreadSlots::Session(s) = self else {
            cmd.env_remove(SLOT_ENV);
            return Ok(Reservation { name: None });
        };
        let res = s.reserve(child)?;
        cmd.env(THREAD_DIR_ENV, s.dir().path());
        cmd.env(super::config_sys::THREADS_ENV, s.limit().to_string());
        match res.name() {
            Some(n) => { cmd.env(SLOT_ENV, n); }
            None => { cmd.env_remove(SLOT_ENV); }
        }
        Ok(res)
    }

    pub fn settle(&mut self, res: Reservation, child: Option<u32>) {
        if let ThreadSlots::Session(s) = self { s.settle(res, child); }
    }

    pub fn leave(&mut self) {
        if let ThreadSlots::Session(s) = self { s.leave(); }
    }

    /// The session, when this process takes part in one.
    pub fn session(&self) -> Option<&ThreadSession> {
        match self { ThreadSlots::Inactive => None, ThreadSlots::Session(s) => Some(s) }
    }

    /// A new process id from the session (`None`: inactive or unusable).
    pub fn next_process_id(&mut self) -> Option<u32> {
        match self { ThreadSlots::Inactive => None, ThreadSlots::Session(s) => s.next_process_id() }
    }

    /// The OS/2 ids the process tree still uses (`None`: inactive or unusable).
    pub fn busy_process_ids(&mut self) -> Option<HashSet<u32>> {
        match self { ThreadSlots::Inactive => None, ThreadSlots::Session(s) => s.busy_process_ids() }
    }
}

/// Exit code of a Warpine process that finds no thread slot at its start
/// (`ERROR_NO_PROC_SLOTS`).
pub const EXIT_NO_THREAD_SLOT: i32 = 89;

impl super::Loader {
    /// Enter the session's thread accounting with thread 1 (limit from
    /// `WARPINE_THREADS` or drive C's CONFIG.SYS, `config_sys.rs`); `false`
    /// when the session has no slot left — the process must then end with
    /// [`EXIT_NO_THREAD_SLOT`] before running guest code.
    pub fn join_thread_session(&self) -> bool {
        self.shared.claim_process_id();
        let limit = super::config_sys::session_limit(&self.shared.config_sys());
        let mut session = ThreadSession::for_this_process(limit).with_os2pid(self.shared.process_id());
        let slot = std::env::var(SLOT_ENV).ok();
        if session.join(slot.as_deref()).is_err() {
            return false;
        }
        log::debug!("thread accounting: limit {limit} in {}", session.dir().path().display());
        *self.shared.thread_slots.lock_or_recover() = ThreadSlots::Session(Box::new(session));
        // The session's shared memory (`shared_arena.rs`) and its shared
        // semaphores (`shared_sem.rs`), the login's (`segment_share.rs`).
        self.shared.attach_session_segments();
        true
    }
}



pub use super::session_records::{format_tree_table, parse_tree_table, TreeLine};

/// The children `lines` record for ended process `parent` (`start`:
/// `None` matches any start time, for a child seen only after it ended).
/// Lines that cannot be this waiter's tree are left out (round four, the
/// v0.0.34 review's suggestion): a parent started before the waiter
/// (`not_before`, its own start time) is a process of before it, whose pid
/// came back, and a child cannot have started before its parent.
pub fn tree_children_in(lines: &[TreeLine], parent: u32, start: Option<u64>, not_before: u64) -> Vec<Identity> {
    lines.iter()
        .filter(|l| l.parent.pid == parent && start.is_none_or(|s| s == l.parent.start))
        .filter(|l| l.parent.start >= not_before && l.child.start >= l.parent.start)
        .map(|l| l.child).collect()
}

impl SessionTables<'_> {
    /// The children recorded for ended process `parent` of a waiter that
    /// started at `not_before` ([`tree_children_in`]).
    pub fn tree_children(&self, parent: u32, start: Option<u64>, not_before: u64) -> Vec<Identity> {
        let Ok(Some(bytes)) = self.read(TREE_TABLE, MAX_TREE_BYTES) else { return Vec::new() };
        tree_children_in(&parse_tree_table(&bytes), parent, start, not_before)
    }
}

impl super::SharedState {
    /// At this process's end, its `DosExecPgm` children still running go
    /// into the session's tree table, so that its parent's
    /// `DCWA_PROCESSTREE` wait follows them after it (ADR-0090 addendum
    /// 2026-12-10). A process can name only children of its own here: it
    /// can make no other program's wait longer than by not ending.
    fn record_live_children(&self) {
        let me = std::process::id();
        let kids: Vec<Identity> = {
            let procs = self.process_mgr.lock_or_recover();
            procs.children.values().map(std::process::Child::id)
                .filter_map(|pid| proc_start_time(pid).map(|start| Identity { pid, start })).collect()
        };
        if kids.is_empty() { return; }
        let Some(my_start) = proc_start_time(me) else { return };
        let slots = self.thread_slots.lock_or_recover();
        let Some(t) = slots.session().and_then(|s| s.tables().ok()) else { return };
        let old = t.read(TREE_TABLE, MAX_TREE_BYTES).ok().flatten().unwrap_or_default();
        let mut lines: Vec<TreeLine> = parse_tree_table(&old).into_iter()
            .filter(|l| may_run(l.child)).collect();
        let parent = Identity { pid: me, start: my_start };
        lines.extend(kids.into_iter().map(|child| TreeLine { parent, child }));
        let skip = lines.len().saturating_sub(MAX_TREE_LINES);
        if let Err(e) = t.write(TREE_TABLE, &format_tree_table(&lines[skip..])) {
            log::debug!("the children of this process are not recorded for its parent: {e}");
        }
    }

    /// This process leaves the session's thread accounting (it ends).
    pub fn leave_thread_session(&self) {
        if let Some(link) = self.desktop_link.get() { link.finish_answer(); }
        // The package starter first: the last process's helper removes
        // its files before the session's directories go (ADR-0200).
        let children = self.process_mgr.lock_or_recover().children.values_mut()
            .any(|c| matches!(c.try_wait(), Ok(None)));
        crate::package_starter::release(children);
        self.record_live_children();
        self.release_shared_arena();
        if let Some(s) = self.shared_sems.get() { s.leave(); }
        self.thread_slots.lock_or_recover().leave();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Package records (ADR-0172 addendum 2026-12-10, part 2): one
    /// written is read back for the live process it names, not for a pid
    /// used again; removed, it is gone; the guarded directory is swept of
    /// them with the session.
    #[test]
    fn package_records_name_a_live_process_only() {
        let base = tempfile::tempdir().unwrap();
        let session = base.path().join("s");
        std::fs::create_dir(&session).unwrap();
        let g = guarded_dir(&session);
        assert!(g.is_dir());
        write_package_record(&g, 42, 7, "org.example.p").unwrap();
        assert_eq!(package_of(&g, 42, &|_| Life::Since(7)), Ok(Some("org.example.p".into())));
        assert_eq!(package_of(&g, 42, &|_| Life::Unknown), Err(CannotTell), "not: no package's");
        assert_eq!(package_of(&g, 42, &|_| Life::Since(8)), Ok(None), "a pid used again");
        assert_eq!(package_of(&g, 43, &|_| Life::Since(7)), Ok(None), "no record");
        remove_package_record(&g, 42);
        assert_eq!(package_of(&g, 42, &|_| Life::Since(7)), Ok(None));
        write_package_record(&g, 44, 1, "org.example.q").unwrap();
        remove_guarded(&session);
        assert!(!g.exists(), "swept with its records");
        assert_eq!(parse_package_record(b"12 org.example.p\n"), Some((12, "org.example.p".into())));
        assert!(parse_package_record(b"12 two words\n").is_none() && parse_package_record(b"x p\n").is_none());
    }

    /// The tree table (ADR-0090 addendum 2026-12-10): what it writes it
    /// reads back; malformed lines are skipped.
    #[test]
    fn a_tree_line_of_before_the_waiter_or_out_of_order_is_left_out() {
        let id = |pid, start| Identity { pid, start };
        let lines = [TreeLine { parent: id(10, 500), child: id(11, 510) },   // the waiter's tree
                     TreeLine { parent: id(10, 90), child: id(12, 95) },     // pid 10 before the waiter
                     TreeLine { parent: id(10, 500), child: id(13, 400) }];  // a child older than its parent
        assert_eq!(tree_children_in(&lines, 10, None, 300), vec![id(11, 510)]);
        assert_eq!(tree_children_in(&lines, 10, Some(500), 300), vec![id(11, 510)]);
        assert_eq!(tree_children_in(&lines, 10, None, 0), vec![id(11, 510), id(12, 95)], "no waiter bound");
    }

    #[test]
    fn the_tree_table_reads_what_it_writes() {
        let l = TreeLine { parent: Identity { pid: 10, start: 20 }, child: Identity { pid: 30, start: 40 } };
        assert_eq!(parse_tree_table(&format_tree_table(&[l, l])), vec![l, l]);
        assert!(parse_tree_table(b"1 2 3\n1 2 3 4 5\nx 2 3 4\n99999999999 1 2 3\n").is_empty());
    }

    /// Simulated host processes: pid → start time while alive.
    #[derive(Clone, Default)]
    struct Procs(Arc<Mutex<HashMap<u32, u64>>>);

    impl Procs {
        fn spawn(&self, pid: u32) -> Identity {
            let start = 1000 + u64::from(pid);
            self.0.lock().unwrap().insert(pid, start);
            Identity { pid, start }
        }
        fn kill(&self, pid: u32) { self.0.lock().unwrap().remove(&pid); }
        fn reuse(&self, pid: u32) { self.0.lock().unwrap().insert(pid, 99); }
        fn f(&self) -> LifeFn {
            let m = self.0.clone();
            Arc::new(move |pid| m.lock().unwrap().get(&pid).map_or(Life::Gone, |s| Life::Since(*s)))
        }
        fn session(&self, dir: &std::path::Path, limit: u32, pid: u32) -> ThreadSession {
            let me = self.spawn(pid);
            ThreadSession::new(SessionDir::at(dir.join("s")), limit, me, self.f())
        }
    }

    fn files(dir: &std::path::Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir.join("s")).map(|r| r.flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    /// Independent programs join the login's directory; a private session
    /// gets one of its own; the sweep of stale sessions never removes the
    /// login's, and the last member to leave removes its tables, the named
    /// queues' too.
    #[test]
    fn the_logins_directory_is_shared_and_never_swept() {
        let base = tempfile::tempdir().unwrap();
        let login = SessionDir::at(session_dir_in(base.path(), false, 7));
        assert!(login.is_login_session());
        assert_eq!(login.path(), &base.path().join(format!("{SESSION_PREFIX}{}", euid())));
        assert_eq!(SessionDir::at(session_dir_in(base.path(), false, 8)).path(), login.path(), "one per login");
        let own = SessionDir::at(session_dir_in(base.path(), true, 7));
        assert!(!own.is_login_session());
        assert!(own.path().ends_with(format!("{SESSION_PREFIX}{}-7", euid())));
        let procs = Procs::default();
        let join = |pid: u32| {
            let mut s = ThreadSession::new(login.clone(), 64, procs.spawn(pid), procs.f());
            s.join(None).unwrap();
            s
        };
        let mut a = join(10);
        let mut b = join(20);
        assert!(a.has_other_members() && b.has_other_members());
        a.tables().unwrap().write(super::super::queue_remote::QUEUE_TABLE, b"10 1010 42 - 1 \\QUEUES\\X\n").unwrap();
        procs.kill(10);
        assert!(!b.has_other_members(), "a dead member does not count");
        // Nothing to sweep: the login's directory has no process id.
        assert_eq!(sweep_stale(base.path(), &base.path().join("other"), &procs.f()), 0);
        assert!(login.path().is_dir());
        let services = super::super::npipe::services_dir(login.path());
        std::fs::DirBuilder::new().mode(0o700).create(&services).unwrap();
        std::fs::write(services.join(super::super::segment_share::LOCK_NAME), b"").unwrap();
        b.leave();
        a.leave();
        assert!(!login.path().exists(), "the last member removed it, with its tables");
        assert!(!services.exists(), "and the segments' lock with its directory");
    }

    /// A session directory whose processes are all gone is removed when a
    /// new session starts; one with a live process, a creator still
    /// starting, a file of something else, or the caller's own, stays.
    #[test]
    fn stale_session_directories_are_swept() {
        let base = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let dir = |pid: u32| base.path().join(format!("{SESSION_PREFIX}{}-{pid}", euid()));
        let join = |pid: u32| {
            let me = procs.spawn(pid);
            let mut s = ThreadSession::new(SessionDir::at(dir(pid)), 64, me, procs.f());
            s.join(None).unwrap();
            s
        };
        let _dead = join(10);
        // Killed while it wrote a table.
        std::fs::write(dir(10).join(format!("{SHARED_MEM_TABLE}.new")), b"half").unwrap();
        let _live = join(20);
        let _odd = join(30);
        std::fs::write(dir(30).join("note"), b"not the session's").unwrap();
        let _own = join(40);
        std::fs::DirBuilder::new().mode(0o700).create(dir(50)).unwrap();
        procs.spawn(50); // made, not joined yet: starting
        std::fs::DirBuilder::new().mode(0o700).create(base.path().join("warpine-threads-x")).unwrap();
        assert_eq!(sweep_stale(base.path(), &dir(40), &procs.f()), 0, "all alive");
        for pid in [10, 30, 40, 50] { procs.kill(pid); }
        assert_eq!(sweep_stale(base.path(), &dir(40), &procs.f()), 2, "10 and 50");
        assert!(!dir(10).exists() && !dir(50).exists());
        assert!(dir(20).exists(), "a live process");
        assert!(dir(30).exists(), "something else's file");
        assert!(dir(40).exists(), "the caller's own");
        assert!(base.path().join("warpine-threads-x").exists(), "not a session's name");
    }

    #[test]
    fn stat_lines_give_start_time_unless_zombie() {
        let line = b"42 (a) b) c) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 777 20\n";
        assert_eq!(parse_stat(line), Some(777));
        let zombie = b"42 (x) Z 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 777 20\n";
        assert_eq!(parse_stat(zombie), None);
        assert_eq!(parse_stat(b"42 (x) S 1 2"), None);
        assert_eq!(parse_stat(b"garbage"), None);
        let me = std::process::id();
        assert!(proc_start_time(me).is_some());
        assert_eq!(proc_start_time(0), None);
        assert_eq!(proc_start_time(PID_MAX + 1), None);
    }

    #[test]
    fn records_and_names_are_parsed_strictly() {
        let r = Record { who: Identity { pid: 5, start: 7 }, threads: 3, os2pid: 9 };
        assert_eq!(Record::decode(r.encode().as_bytes()), Some(r));
        for bad in [&b"5 7 3 1"[..], b"5 7 3\n", b"5 7 3 1 1\n", b"0 7 3 1\n", b"5 7 99999 1\n",
                    b"-5 7 3 1\n", b"5  7 3 1\n", b"5 7 +3 1\n", &[b'1'; 80][..], b"\xff 7 3 1\n",
                    b"5 7 3 99999999\n"] {
            assert_eq!(Record::decode(bad), None, "{bad:?}");
        }
        assert_eq!(parse_name(OsStr::new("p-12")), Some(Entry::Process(12)));
        assert_eq!(parse_name(OsStr::new("r-12-3")), Some(Entry::Reservation(12, 3)));
        for bad in ["p-", "p-x", "p-1-2", "r-1", "r-1-", "q-1", "p-+1", "p-12345678901", "r-1-2-3"] {
            assert_eq!(parse_name(OsStr::new(bad)), None, "{bad}");
        }
    }

    #[test]
    fn processes_share_the_limit() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut a = procs.session(d.path(), 5, 100);
        let mut b = procs.session(d.path(), 5, 200);
        a.join(None).unwrap();
        b.join(None).unwrap();
        assert_eq!(a.acquire_thread(), Ok(()));
        assert_eq!(b.acquire_thread(), Ok(()));
        assert_eq!(a.acquire_thread(), Ok(()));
        // 3 + 2 = 5 threads: full for both.
        assert_eq!(b.acquire_thread(), Err(Full::Limit));
        assert_eq!(a.acquire_thread(), Err(Full::Limit));
        let mut c = procs.session(d.path(), 5, 300);
        assert_eq!(c.join(None), Err(Full::Limit));
        a.release_thread();
        assert_eq!(b.acquire_thread(), Ok(()));
        assert_eq!(files(d.path()), ["p-100", "p-200"]);
        a.leave();
        // A thread ending while the process ends writes nothing more.
        a.release_thread();
        assert_eq!(a.acquire_thread(), Err(Full::Limit));
        assert_eq!(files(d.path()), ["p-200"]);
        b.leave();
        // The last one out removes the directory.
        assert!(!d.path().join("s").exists());
        b.release_thread();
        assert!(!d.path().join("s").exists());
    }

    #[test]
    fn dead_processes_and_junk_are_cleaned_up() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut a = procs.session(d.path(), 4, 100);
        let mut b = procs.session(d.path(), 4, 200);
        let mut c = procs.session(d.path(), 4, 300);
        a.join(None).unwrap();
        b.join(None).unwrap();
        b.acquire_thread().unwrap();
        b.acquire_thread().unwrap();
        c.join(None).unwrap_err();
        // b killed by a signal: its slots come back.
        procs.kill(200);
        c.join(None).unwrap();
        // A reused pid is not the old process.
        let mut e = procs.session(d.path(), 4, 400);
        e.join(None).unwrap();
        procs.reuse(400);
        let s = d.path().join("s");
        std::fs::write(s.join("p-555"), b"junk").unwrap();
        std::fs::write(s.join("p-556"), b"557 1556 1\n").unwrap(); // pid mismatch
        std::fs::write(s.join("other"), b"ignored").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", s.join("p-558")).unwrap();
        assert_eq!(a.acquire_thread(), Ok(()));
        assert_eq!(a.acquire_thread(), Ok(()));
        assert_eq!(files(d.path()), ["other", "p-100", "p-300"]);
        // The last live process removes a killed one's record on leaving.
        std::fs::remove_file(d.path().join("s/other")).unwrap();
        procs.kill(300);
        a.leave();
        assert!(!d.path().join("s").exists());
    }

    #[test]
    fn reservations_count_and_are_taken_over() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut parent = procs.session(d.path(), 3, 100);
        parent.join(None).unwrap();
        let r1 = parent.reserve(0).unwrap();
        let r2 = parent.reserve(0).unwrap();
        assert_eq!(parent.reserve(0), Err(Full::Limit));
        assert_eq!(parent.acquire_thread(), Err(Full::Limit));
        // Child 1 starts before its parent settles: takes the reservation.
        let mut c1 = procs.session(d.path(), 3, 201);
        assert_eq!(c1.join(r1.name()), Ok(()));
        parent.settle(r1, Some(201));
        // Child 2: the parent settles first, the child confirms.
        procs.spawn(202);
        parent.settle(r2, Some(202));
        let mut c2 = procs.session(d.path(), 3, 202);
        assert_eq!(c2.join(Some("r-100-1")), Ok(()));
        assert_eq!(files(d.path()), ["p-100", "p-201", "p-202"]);
        // A failed spawn gives the slot back.
        c2.leave();
        let r3 = parent.reserve(0).unwrap();
        parent.settle(r3, None);
        assert_eq!(files(d.path()), ["p-100", "p-201"]);
        // A slot name of another (dead) process does not help.
        let mut c3 = procs.session(d.path(), 3, 203);
        std::fs::write(d.path().join("s/r-999-0"), b"999 1999 1\n").unwrap();
        assert_eq!(c3.join(Some("r-999-0")), Ok(()));
        let mut c4 = procs.session(d.path(), 3, 204);
        assert_eq!(c4.join(Some("r-999-0")), Err(Full::Limit));
    }

    #[test]
    fn reservations_of_a_dead_parent_are_stale() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut parent = procs.session(d.path(), 2, 100);
        parent.join(None).unwrap();
        let _r = parent.reserve(0).unwrap();
        procs.kill(100);
        let mut other = procs.session(d.path(), 2, 300);
        other.join(None).unwrap();
        assert_eq!(other.acquire_thread(), Ok(()));
        assert_eq!(files(d.path()), ["p-300"]);
    }

    #[test]
    fn racing_reservations_never_exceed_the_limit() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        const LIMIT: u32 = 10;
        let mut handles = Vec::new();
        for pid in 1..=8u32 {
            let mut s = procs.session(d.path(), LIMIT, pid * 10);
            handles.push(std::thread::spawn(move || {
                let mut got = 0;
                if s.join(None).is_ok() {
                    got += 1;
                    for _ in 0..4 {
                        if let Ok(r) = s.reserve(0) { got += 1; std::mem::forget(r); }
                    }
                }
                got
            }));
        }
        let total: u32 = handles.into_iter().map(|h| h.join().unwrap()).sum();
        assert_eq!(total, LIMIT);
    }

    #[test]
    fn processes_of_a_session_get_distinct_ids() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut a = procs.session(d.path(), 64, 10);
        let mut b = procs.session(d.path(), 64, 20);
        a.join(None).unwrap();
        b.join(None).unwrap();
        let ids = [a.next_process_id(), b.next_process_id(), a.next_process_id()];
        assert_eq!(ids, [Some(FIRST_CHILD_PROCESS_ID), Some(FIRST_CHILD_PROCESS_ID + 1),
                         Some(FIRST_CHILD_PROCESS_ID + 2)]);
        assert!(files(d.path()).contains(&PID_COUNTER.to_string()));
        // The counter outlives a process that leaves while others live …
        a.leave();
        assert!(files(d.path()).contains(&PID_COUNTER.to_string()));
        assert_eq!(a.next_process_id(), None, "a process that left numbers none");
        assert_eq!(b.next_process_id(), Some(FIRST_CHILD_PROCESS_ID + 3));
        // … and goes with the last one, with the directory.
        b.leave();
        assert!(!d.path().join("s").exists());
    }

    /// Numbering skips ids still in use once it comes round to them
    /// (security audit 2026-11-25): a live process's, and those the
    /// shared-memory table names as holders (a dead one's until a sweep).
    #[test]
    fn numbering_skips_ids_in_use() {
        use super::super::constants::{PAG_READ, PAG_WRITE};
        use super::super::shared_arena::ArenaTable;
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut a = procs.session(d.path(), 64, 10);
        a.join(None).unwrap();
        let mut b = procs.session(d.path(), 64, 20).with_os2pid(FIRST_CHILD_PROCESS_ID + 202);
        b.join(None).unwrap();
        let mut t = ArenaTable::parse(b"");
        let off = t.alloc(1, PAG_READ | PAG_WRITE, None, FIRST_CHILD_PROCESS_ID + 200).unwrap();
        t.hold_as(off, FIRST_CHILD_PROCESS_ID + 201, false).unwrap();
        std::fs::write(d.path().join("s").join(SHARED_MEM_TABLE), t.encode()).unwrap();
        std::fs::write(d.path().join("s").join(PID_COUNTER), format!("{}\n", FIRST_CHILD_PROCESS_ID + 200)).unwrap();
        assert_eq!(a.next_process_id(), Some(FIRST_CHILD_PROCESS_ID + 203), "two holders and a live process skipped");
        assert_eq!(a.next_process_id(), Some(FIRST_CHILD_PROCESS_ID + 204), "the counter moved past it");
        a.leave();
        b.leave();
    }

    #[test]
    fn racing_processes_never_share_an_id() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let handles: Vec<_> = (1..=6u32).map(|pid| {
            let mut s = procs.session(d.path(), 64, pid * 10);
            std::thread::spawn(move || {
                s.join(None).unwrap();
                (0..20).filter_map(|_| s.next_process_id()).collect::<Vec<u32>>()
            })
        }).collect();
        let mut all: Vec<u32> = handles.into_iter().flat_map(|h| h.join().unwrap()).collect();
        assert_eq!(all.len(), 120);
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 120, "an id was given out twice");
    }

    #[test]
    fn a_bad_counter_starts_the_numbering_again() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut a = procs.session(d.path(), 64, 10);
        a.join(None).unwrap();
        let counter = d.path().join("s").join(PID_COUNTER);
        for junk in [&b"junk\n"[..], b"99\n", b"65536\n", b"", b"123", b"0000000000000000000000000"] {
            std::fs::write(&counter, junk).unwrap();
            assert_eq!(a.next_process_id(), Some(FIRST_CHILD_PROCESS_ID), "{junk:?}");
        }
        std::fs::write(&counter, format!("{MAX_PROCESS_ID}\n")).unwrap();
        assert_eq!(a.next_process_id(), Some(MAX_PROCESS_ID));
        assert_eq!(a.next_process_id(), Some(FIRST_CHILD_PROCESS_ID), "wraps");
        // A link is not followed: the counter starts again in a file of its own.
        let target = d.path().join("elsewhere");
        std::fs::write(&target, b"5000\n").unwrap();
        std::fs::remove_file(&counter).unwrap();
        std::os::unix::fs::symlink(&target, &counter).unwrap();
        assert_eq!(a.next_process_id(), Some(FIRST_CHILD_PROCESS_ID));
        assert_eq!(std::fs::read(&target).unwrap(), b"5000\n", "the link's target is untouched");
        assert!(!std::fs::symlink_metadata(&counter).unwrap().file_type().is_symlink());
        assert_eq!(parse_counter(b"150\n"), Some(150));
        assert_eq!(parse_counter(b"+150\n"), None);
    }

    #[test]
    fn an_unusable_session_numbers_no_process() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("s"), b"a file").unwrap();
        let procs = Procs::default();
        let mut s = procs.session(d.path(), 64, 10);
        let _ = s.join(None);
        assert_eq!(s.next_process_id(), None);
        assert_eq!(ThreadSlots::Inactive.next_process_id(), None);
    }

    #[test]
    fn unusable_directory_counts_locally() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("s"), b"a file").unwrap();
        let procs = Procs::default();
        let mut a = procs.session(d.path(), 3, 100);
        assert_eq!(a.join(None), Ok(()));
        assert_eq!(a.reserve(0).map(|r| r.name().is_none()), Ok(true));
        assert_eq!(a.acquire_thread(), Ok(()));
        assert_eq!(a.acquire_thread(), Ok(()));
        assert_eq!(a.acquire_thread(), Err(Full::Limit));
    }

    #[test]
    fn a_shared_directory_must_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let s = d.path().join("s");
        std::fs::create_dir(&s).unwrap();
        std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(SessionDir::at(s.clone()).lock().is_err());
        std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(SessionDir::at(s).lock().is_ok());
    }

    #[test]
    fn slots_pass_the_session_to_a_child() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut s = procs.session(d.path(), 70, 100);
        s.join(None).unwrap();
        let mut slots = ThreadSlots::Session(Box::new(s));
        let mut cmd = std::process::Command::new("true");
        let r = slots.reserve_for(&mut cmd, 0).unwrap();
        let envs: HashMap<_, _> = cmd.get_envs().collect();
        assert_eq!(envs[OsStr::new(SLOT_ENV)], Some(OsStr::new("r-100-0")));
        assert_eq!(envs[OsStr::new(super::super::config_sys::THREADS_ENV)], Some(OsStr::new("70")));
        assert_eq!(envs[OsStr::new(THREAD_DIR_ENV)], Some(d.path().join("s").as_os_str()));
        slots.settle(r, None);
        let mut inactive = ThreadSlots::Inactive;
        assert_eq!(inactive.reserve_for(&mut cmd, 0).map(|r| r.name().is_none()), Ok(true));
        assert_eq!(inactive.acquire_thread(), Ok(()));
    }

    /// A loader whose session (in `dir`) allows `limit` threads and runs
    /// thread 1 already.
    pub(crate) fn loader_in_session(dir: &std::path::Path, limit: u32) -> super::super::Loader {
        let procs = Procs::default();
        let mut s = procs.session(dir, limit, 4242);
        s.join(None).unwrap();
        let l = super::super::Loader::new_mock();
        *l.shared.thread_slots.lock().unwrap() = ThreadSlots::Session(Box::new(s));
        l
    }

    #[test]
    fn dos_create_thread_fails_at_the_limit() {
        use super::super::constants::ERROR_MAX_THRDS_REACHED;
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path(), 1);
        let free_before = l.shared.mem_mgr.lock().unwrap().alloc(0x1000).unwrap();
        l.shared.mem_mgr.lock().unwrap().free(free_before);
        assert_eq!(l.dos_create_thread(0, 0x7_0000, 0x1_0000, 0, 0, 0x2000), ERROR_MAX_THRDS_REACHED);
        // Its stack and TIB were given back.
        assert_eq!(l.shared.mem_mgr.lock().unwrap().alloc(0x1000), Some(free_before));
        if let ThreadSlots::Session(s) = &*l.shared.thread_slots.lock().unwrap() {
            assert_eq!(s.threads(), 1);
        }
    }

    /// A paged creator's failed DosCreateThread gives back the new
    /// thread's page tables too (paging.rs): nothing leaks.
    #[test]
    fn dos_create_thread_failing_gives_back_the_page_tables() {
        use super::super::constants::ERROR_MAX_THRDS_REACHED;
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path(), 1);
        let creator = l.alloc_paging_block(crate::loader::constants::TIB_BASE).expect("the creator's block");
        let before = l.shared.mem_mgr.lock().unwrap().next_free;
        super::super::guest_mem::set_thread_tlm_backing(super::super::paging::tlm_page_of(creator as u64).unwrap());
        let rc = l.dos_create_thread(0, 0x7_0000, 0x1_0000, 0, 0, 0x2000);
        super::super::guest_mem::set_thread_tlm_backing(0);
        assert_eq!(rc, ERROR_MAX_THRDS_REACHED);
        assert_eq!(l.shared.mem_mgr.lock().unwrap().next_free, before, "stack, TIB and page tables freed");
    }

    /// With the session's THREADS= far above it, the paging arena is the
    /// process's limit (ADR-0115): once every block is taken,
    /// DosCreateThread fails with ERROR_MAX_THRDS_REACHED, gives back the
    /// stack and TIB, and takes no slot of the session.
    #[test]
    fn dos_create_thread_fails_when_the_paging_arena_is_full() {
        use super::super::constants::ERROR_MAX_THRDS_REACHED;
        use super::super::paging::PAGING_BLOCKS;
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path(), super::super::config_sys::MAX_THREADS);
        let blocks: Vec<u32> = std::iter::from_fn(|| l.alloc_paging_block(0)).collect();
        assert_eq!(blocks.len(), PAGING_BLOCKS as usize);
        assert_eq!(PAGING_BLOCKS, 4096, "4096 threads a process: thread 1 and THREADS='s 4095 (ADR-0115 2026-12-08 addendum)");
        let before = l.shared.mem_mgr.lock().unwrap().next_free;
        assert_eq!(l.dos_create_thread(0, 0x7_0000, 0x1_0000, 0, 0, 0x2000), ERROR_MAX_THRDS_REACHED);
        assert_eq!(l.shared.mem_mgr.lock().unwrap().next_free, before, "stack and TIB freed");
        if let ThreadSlots::Session(s) = &*l.shared.thread_slots.lock().unwrap() {
            assert_eq!(s.threads(), 1, "no slot taken");
        }
        l.free_paging_block(blocks[0]);
        assert_eq!(l.alloc_paging_block(0), Some(blocks[0]), "a freed block comes back");
    }

    #[test]
    fn children_need_a_slot() {
        use super::super::inherit::{admit_child, child_started, ChildLimit};
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path(), 2);
        let mut cmd = std::process::Command::new("true");
        let r = admit_child(&l.shared, &mut cmd);
        // At the depth limit already (a test run inside a Warpine child)?
        if super::super::inherit::own_depth() >= super::super::inherit::MAX_PROCESS_DEPTH { return; }
        let r = r.unwrap();
        let mut cmd2 = std::process::Command::new("true");
        assert_eq!(admit_child(&l.shared, &mut cmd2).err(), Some(ChildLimit::Threads));
        child_started(&l.shared, r, None);
        let r = admit_child(&l.shared, &mut cmd2).unwrap();
        child_started(&l.shared, r, None);
    }

    /// A process of the session is found by its OS/2 id while it lives;
    /// a reservation (a child not started yet) and a dead one are not.
    #[test]
    fn a_session_process_is_found_by_its_os2_id() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut a = procs.session(d.path(), 8, 100).with_os2pid(1);
        let mut b = procs.session(d.path(), 8, 200).with_os2pid(7);
        a.join(None).unwrap();
        b.join(None).unwrap();
        let r = a.reserve(9).unwrap();
        {
            let t = a.tables().unwrap();
            assert_eq!(t.host_of(7).unwrap().map(|w| w.pid), Some(200));
            assert_eq!(t.host_of(1).unwrap().map(|w| w.pid), Some(100), "itself too");
            assert_eq!(t.host_of(9).unwrap(), None, "a reservation is no process yet");
            assert_eq!(t.host_of(42).unwrap(), None);
        }
        procs.kill(200);
        assert_eq!(a.tables().unwrap().host_of(7).unwrap(), None, "a dead process is not found");
        a.settle(r, None);
    }

    /// Runs `check` in a process of its own (this test alone, `name`, in
    /// another run of the test program), as what it needs cannot be done
    /// to the others' process: the function it gets uses up every
    /// descriptor until what it returns is dropped.
    pub(crate) fn without_descriptors(name: &str, check: impl FnOnce(&dyn Fn() -> Vec<File>)) {
        const ALONE: &str = "TEST_WITHOUT_DESCRIPTORS";
        if std::env::var(ALONE).is_ok_and(|v| v == name) {
            let few = libc::rlimit { rlim_cur: 128, rlim_max: 128 };
            // SAFETY: setrlimit reads a struct owned here.
            assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &few) }, 0);
            check(&|| std::iter::from_fn(|| File::open("/dev/null").ok()).collect());
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads=1"]).env(ALONE, name).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    }

    /// ADR-0244: a table or record that cannot be opened for want of a
    /// descriptor stays: the session's was removed, and with it every
    /// other program's shared memory.
    #[test]
    fn a_table_that_cannot_be_opened_stays() {
        without_descriptors("loader::session_threads::tests::a_table_that_cannot_be_opened_stays", |use_up| {
            let d = tempfile::tempdir().unwrap();
            let procs = Procs::default();
            let mut a = procs.session(d.path(), 8, 100).with_os2pid(1);
            a.join(None).unwrap();
            let t = a.tables().unwrap();
            t.write(SHARED_MEM_TABLE, b"blocks").unwrap();
            let all = use_up();
            let (table, record) = (t.read(SHARED_MEM_TABLE, 64), t.l.read(&process_name(100)));
            drop(all);
            assert!(table.is_err_and(|e| ran_out(&e)) && record.is_err_and(|e| ran_out(&e)));
            assert_eq!(t.read(SHARED_MEM_TABLE, 64).unwrap().as_deref(), Some(&b"blocks"[..]));
            assert_eq!(proc_life(std::process::id()), Life::Since(proc_start_time(std::process::id()).unwrap()));
            let _all = use_up();
            assert_eq!(proc_life(std::process::id()), Life::Unknown);
        });
    }

    /// ADR-0244: a process without a descriptor left cannot look at the
    /// others, and took them all for ended: their records went, and with
    /// them their shared memory. Not to know is no proof.
    #[test]
    fn a_process_that_cannot_look_takes_nobody_for_gone() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut b = procs.session(d.path(), 8, 200).with_os2pid(7);
        b.join(None).unwrap();
        let blind: LifeFn = Arc::new(|_| Life::Unknown);
        let mut a = ThreadSession::new(SessionDir::at(d.path().join("s")), 8, procs.spawn(100), blind).with_os2pid(1);
        a.join(None).unwrap();
        assert!(a.has_other_members());
        assert_eq!(a.tables().unwrap().live_processes().unwrap(), HashSet::from([1, 7]));
        assert_eq!(files(d.path()).iter().filter(|f| f.starts_with("p-")).count(), 2, "both records stay");
        // What ends such a doubt is only the host's answer.
        assert!(Life::Since(5).may_be(5) && !Life::Since(5).may_be(6) && !Life::Gone.may_be(5) && Life::Unknown.may_be(5));
        for (errno, short) in [(libc::EMFILE, true), (libc::ENFILE, true), (libc::ENOMEM, true), (libc::ENOENT, false), (libc::EACCES, false)] {
            assert_eq!(ran_out(&std::io::Error::from_raw_os_error(errno)), short, "{errno}");
        }
    }

    #[test]
    fn tables_see_live_processes_and_go_with_the_last_one() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut a = procs.session(d.path(), 8, 100).with_os2pid(1);
        let mut b = procs.session(d.path(), 8, 200).with_os2pid(7);
        a.join(None).unwrap();
        b.join(None).unwrap();
        let r = a.reserve(9).unwrap();
        {
            let t = a.tables().unwrap();
            assert_eq!(t.live_processes().unwrap(), HashSet::from([1, 7, 9]), "a child being started counts");
            assert_eq!(t.read(SHARED_MEM_TABLE, 64).unwrap(), None);
            t.write(SHARED_MEM_TABLE, b"table").unwrap();
            assert_eq!(t.read(SHARED_MEM_TABLE, 64).unwrap().as_deref(), Some(&b"table"[..]));
            assert_eq!(t.read(SHARED_MEM_TABLE, 3).unwrap_err().kind(), ErrorKind::InvalidData, "too large: an error");
            assert_eq!(t.read(SHARED_MEM_TABLE, 64).unwrap().as_deref(), Some(&b"table"[..]), "and kept, not emptied");
        }
        procs.kill(200);
        a.settle(r, None);
        assert_eq!(a.tables().unwrap().live_processes().unwrap(), HashSet::from([1]));
        a.tables().unwrap().write(SHARED_MEM_TABLE, b"t").unwrap();
        // A link is not followed, and is dropped.
        std::os::unix::fs::symlink("/etc/passwd", d.path().join("s").join(SHARED_MEM_TABLE)).ok();
        let t = a.tables().unwrap();
        std::fs::remove_file(d.path().join("s").join(SHARED_MEM_TABLE)).ok();
        std::os::unix::fs::symlink("/etc/passwd", d.path().join("s").join(SHARED_MEM_TABLE)).unwrap();
        assert_eq!(t.read(SHARED_MEM_TABLE, 1 << 20).unwrap(), None);
        t.write(SHARED_MEM_TABLE, b"t").unwrap();
        drop(t);
        a.leave();
        assert!(a.tables().is_err(), "a leaving process writes no table");
        assert!(!d.path().join("s").exists(), "the table goes with the last process");
    }

    /// The user profile's table is guarded (ADR-0169 addendum): kept in a
    /// directory beside the session's, which a package's process is not
    /// granted as it is the session's, so it cannot point the session's
    /// programs (the Workplace Shell among them) at a profile of its own.
    /// It goes with the last process, and a sweep removes one left alone.
    #[test]
    fn the_user_profile_table_is_kept_beside_the_session() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut a = procs.session(d.path(), 8, 100).with_os2pid(1);
        a.join(None).unwrap();
        let profile = super::super::pmshapi::USER_PROFILE_TABLE;
        let guarded = d.path().join(format!("s{GUARDED_SUFFIX}"));
        assert_eq!(a.tables().unwrap().read(profile, 64).unwrap(), None, "none yet, no directory made");
        assert!(!guarded.exists());
        a.tables().unwrap().write(profile, b"C:\\X.INI\n").unwrap();
        assert_eq!(a.tables().unwrap().read(profile, 64).unwrap().as_deref(), Some(&b"C:\\X.INI\n"[..]));
        assert!(guarded.join(profile).is_file(), "beside the session's directory");
        assert!(!d.path().join("s").join(profile).exists(), "not in it");
        assert_eq!(std::fs::metadata(&guarded).unwrap().mode() & 0o777, 0o700);
        a.leave();
        assert!(!guarded.exists() && !d.path().join("s").exists(), "both go with the last process");
        // One left behind, its session gone, is swept; another's whose
        // session lives is not.
        let base = tempfile::tempdir().unwrap();
        let name = |pid: u32| format!("{SESSION_PREFIX}{}-{pid}", euid());
        for pid in [10, 20] {
            std::fs::DirBuilder::new().mode(0o700).create(base.path().join(format!("{}{GUARDED_SUFFIX}", name(pid)))).unwrap();
        }
        std::fs::write(base.path().join(format!("{}{GUARDED_SUFFIX}", name(10))).join(profile), b"x").unwrap();
        std::fs::DirBuilder::new().mode(0o700).create(base.path().join(name(20))).unwrap();
        procs.spawn(20);
        sweep_stale(base.path(), &base.path().join(name(99)), &procs.f());
        assert!(!base.path().join(format!("{}{GUARDED_SUFFIX}", name(10))).exists(), "an orphan is swept");
        assert!(base.path().join(format!("{}{GUARDED_SUFFIX}", name(20))).exists(), "a live session's stays");
    }

    /// A process leaving while another's record remains (a package's
    /// anchor, with no threads, waiting for the process inside its
    /// namespaces) removes only its own record: not the tables, and it
    /// does not try to remove the directory, which inside a package's
    /// namespaces it may not.
    #[test]
    fn a_process_leaving_before_another_removes_only_its_record() {
        let d = tempfile::tempdir().unwrap();
        let procs = Procs::default();
        let mut anchor = procs.session(d.path(), 8, 100).with_os2pid(1);
        anchor.join(None).unwrap();
        anchor.release_thread();
        let mut inside = procs.session(d.path(), 8, 200).with_os2pid(1);
        inside.join(None).unwrap();
        inside.tables().unwrap().write(SHARED_MEM_TABLE, b"t").unwrap();
        inside.leave();
        assert_eq!(files(d.path()), vec!["p-100".to_string(), SHARED_MEM_TABLE.to_string()]);
        anchor.leave();
        assert!(!d.path().join("s").exists(), "the last one removes it all");
    }
}
