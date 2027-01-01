// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Who uses a named-pipe session directory, and removing the directories
//! of sessions that are gone.
//!
//! A session directory (`npipe.rs`, `WARPINE_PIPE_DIR`,
//! `$XDG_RUNTIME_DIR/warpine-pipes-<uid>-<pid>`) holds the sockets of the
//! pipes its processes serve. A Warpine process ended by `SIGKILL` (or a
//! crash) cannot remove its sockets or the directory, so they stayed for
//! ever. Now:
//!
//! - every process that uses the directory records itself in it as
//!   `p-<pid>` (its pid and start time — field 22 of `/proc/<pid>/stat`, so
//!   a reused pid is not mistaken for it, as `session_threads.rs` does)
//!   under an exclusive `flock` on the directory, and removes the record
//!   when it ends normally. The last one out removes the sockets of those
//!   that were killed, and the directory (ADR-0244: the login's, which no
//!   sweep takes, kept them);
//! - the first process of a new session looks at the other
//!   `warpine-pipes-<uid>-<n>` directories beside its own and removes one
//!   only when, under a non-blocking exclusive lock, none of its recorded
//!   processes lives (a directory without records — an older Warpine's —
//!   only when process `<n>` is gone) and it holds nothing but sockets
//!   (`np-<16 hex digits>`, `queue-<pid>.sock`), records and the desktop
//!   server's files (`desktop.sock`, `desktop.lock`, ADR-0163;
//!   `desktop.state`, ADR-0224). A directory locked by another
//!   process, not owned by this user, open to others, or holding anything
//!   else is left alone;
//! - a dead session's services directory beside it (`…-services`, ADR-0167
//!   amendment) goes too, once the session directory and the process that
//!   made it are gone and nobody holds a lock in it (a server may outlive
//!   the last program by some seconds). One left behind would tell a new
//!   session of the same process id that its services were started;
//! - a process that waited for the lock while its directory was removed
//!   sees the directory gone (link count 0) and makes it again.
//!
//! Everything read from the directories is treated as hostile: names are
//! parsed strictly, records are at most `MAX_RECORD` bytes, files are
//! opened without following links, and at most `MAX_ENTRIES` entries are
//! looked at per directory (`MAX_SESSIONS` directories per sweep).

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use super::constants::{FIRST_CHILD_PROCESS_ID, MAX_PROCESS_ID, PROCESS_ID};
use super::session_threads::{ran_out, Identity, LifeFn};

/// Name prefix of a member record.
const MEMBER_PREFIX: &str = "p-";
/// Name prefix of a pipe socket (`npipe.rs`), followed by 16 hex digits.
const SOCKET_PREFIX: &str = "np-";
const SOCKET_HEX_DIGITS: usize = 16;
/// The name of a process's queue socket, around its pid.
pub const QUEUES_PREFIX: &str = "queue-";
pub const QUEUES_SUFFIX: &str = ".sock";
/// The session's counter of OS/2 process ids (ADR-0163 addendum).
const ID_COUNTER: &str = "os2-pids";
/// The longest counter file read.
const MAX_COUNTER: usize = 16;
/// The desktop server's files in a session directory.
const DESKTOP_SOCKET: &str = crate::desktop::transport::SOCKET_NAME;
const DESKTOP_LOCK: &str = crate::desktop::client::LOCK_NAME;
const DESKTOP_STATE: &str = crate::desktop::state::STATE_NAME;
/// Suffix of a record being written (`.p-<pid>.tmp`).
const PARTIAL_SUFFIX: &str = ".tmp";
/// Name prefix of the session directories (`warpine-pipes-<uid>-<pid>`).
pub const SESSION_PREFIX: &str = "warpine-pipes-";
/// Largest record file.
const MAX_RECORD: usize = 64;
/// Most entries looked at in one session directory.
const MAX_ENTRIES: usize = 4096;
/// Most directories looked at in one sweep.
const MAX_SESSIONS: usize = 1024;
/// Largest pid Linux hands out (`PID_MAX_LIMIT`).
const PID_MAX: u32 = 4_194_304;

/// A number made of 1 … 10 decimal digits, nothing else.
fn parse_pid(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) { return None; }
    s.parse().ok().filter(|&p| p > 0 && p <= PID_MAX)
}

/// What an entry of a session directory is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Member(u32),
    Socket,
    /// The socket of a process's queues (`queue_remote.rs`).
    Queues(u32),
    /// A record being written (`join`) by a process that may have died.
    Partial,
    /// The desktop server's socket or lock (ADR-0052), or its record
    /// (ADR-0224), which share the session directory (ADR-0163).
    Desktop,
    /// The session's counter of OS/2 process ids.
    Counter,
}

fn parse_entry(name: &OsStr) -> Option<Entry> {
    let name = name.to_str()?;
    if let Some(pid) = name.strip_prefix(MEMBER_PREFIX) {
        return parse_pid(pid).map(Entry::Member);
    }
    if let Some(pid) = name.strip_prefix('.').and_then(|n| n.strip_prefix(MEMBER_PREFIX))
        .and_then(|n| n.strip_suffix(PARTIAL_SUFFIX)) {
        return parse_pid(pid).map(|_| Entry::Partial);
    }
    if name == DESKTOP_SOCKET || name == DESKTOP_LOCK || name.strip_suffix(".new").unwrap_or(name) == DESKTOP_STATE {
        return Some(Entry::Desktop);
    }
    if name == ID_COUNTER {
        return Some(Entry::Counter);
    }
    if let Some(pid) = name.strip_prefix(QUEUES_PREFIX).and_then(|n| n.strip_suffix(QUEUES_SUFFIX)) {
        return parse_pid(pid).map(Entry::Queues);
    }
    let hex = name.strip_prefix(SOCKET_PREFIX)?;
    (hex.len() == SOCKET_HEX_DIGITS && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(Entry::Socket)
}

fn member_name(pid: u32) -> String { format!("{MEMBER_PREFIX}{pid}") }

/// A member record: the host process, and its OS/2 process id when it has
/// one (ADR-0163 addendum).
fn encode(who: Identity, os2: Option<u32>) -> String {
    match os2 {
        Some(id) => format!("{} {} {id}\n", who.pid, who.start),
        None => format!("{} {}\n", who.pid, who.start),
    }
}

fn decode(bytes: &[u8]) -> Option<(Identity, Option<u32>)> {
    if bytes.len() > MAX_RECORD { return None; }
    let text = std::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
    let mut fields = text.split(' ');
    let (pid, start, os2) = (fields.next()?, fields.next()?, fields.next());
    if fields.next().is_some() { return None; }
    let start_ok = !start.is_empty() && start.len() <= 20 && start.bytes().all(|b| b.is_ascii_digit());
    let who = Identity { pid: parse_pid(pid)?, start: start_ok.then(|| start.parse().ok()).flatten()? };
    let os2 = match os2 {
        None => None,
        Some(id) => Some(id.parse::<u32>().ok().filter(|i| (1..=MAX_PROCESS_ID).contains(i) && id.len() <= 10)?),
    };
    Some((who, os2))
}

fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// Whether `dir` (open) is a directory of this user closed to others.
fn private(dir: &File) -> bool {
    dir.metadata().is_ok_and(|m| m.is_dir() && m.uid() == euid() && m.mode() & 0o077 == 0)
}

fn open_dir(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path)
}

/// The OS/2 process id a member records (ADR-0163 addendum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Os2Id {
    /// None to record (a process that has not said yet).
    #[default]
    Unknown,
    /// This one, chosen by a Warpine parent.
    Known(u32),
    /// A process without a Warpine parent: `PROCESS_ID` when no live member
    /// has it, else the session's next free id.
    First,
}

/// Record process `me` as a user of session directory `dir` (open, at
/// `path`), with its OS/2 id, and remove the records of users that are gone
/// (the login session's directory, ADR-0163, is never swept whole, so it is
/// kept tidy here). `None` when the directory was removed meanwhile (the
/// caller makes it again); else the OS/2 id recorded, if any.
pub fn join(dir: &File, path: &Path, me: Identity, os2: Os2Id, life: &LifeFn)
            -> std::io::Result<Option<Option<u32>>> {
    dir.lock()?;
    let alive = dir.metadata().is_ok_and(|m| m.nlink() > 0);
    let result = if alive {
        prune(path, me.pid, life);
        let id = match os2 {
            Os2Id::Unknown => Ok(None),
            Os2Id::Known(id) => Ok(Some(id)),
            Os2Id::First => {
                live_ids(path, me.pid, life).and_then(|busy| {
                    if busy.contains(&PROCESS_ID) { take_id(path, &busy).map(Some) } else { Ok(Some(PROCESS_ID)) }
                })
            }
        };
        // Written whole then renamed, so a reader never sees half a record.
        let tmp = path.join(format!(".{}{PARTIAL_SUFFIX}", member_name(me.pid)));
        id.and_then(|id| std::fs::write(&tmp, encode(me, id))
            .and_then(|()| std::fs::rename(&tmp, path.join(member_name(me.pid))))
            .map(|()| Some(id)))
    } else {
        Ok(None)
    };
    let _ = dir.unlock();
    result
}

/// A new OS/2 process id for a child of process `me` from the session
/// directory `dir` (open, at `path`), unique among the session's live
/// members and not in `extra` (the ids the process tree still uses);
/// `None` when the directory was removed meanwhile.
pub fn take_process_id(dir: &File, path: &Path, me: u32, extra: &HashSet<u32>, life: &LifeFn)
                       -> std::io::Result<Option<u32>> {
    dir.lock()?;
    let alive = dir.metadata().is_ok_and(|m| m.nlink() > 0);
    let result = if alive {
        live_ids(path, me, life).and_then(|mut busy| {
            busy.extend(extra);
            // This process's own id too (its record is read by live_ids
            // only for others).
            if let Some((_, Some(own))) = read_record(path, OsStr::new(&member_name(me)))? { busy.insert(own); }
            take_id(path, &busy).map(Some)
        })
    } else {
        Ok(None)
    };
    let _ = dir.unlock();
    result
}

/// The OS/2 ids of the live members other than host process `own`; an
/// error when they cannot all be told, as one left out is given twice.
fn live_ids(path: &Path, own: u32, life: &LifeFn) -> std::io::Result<HashSet<u32>> {
    let mut ids = HashSet::new();
    let entries = std::fs::read_dir(path)?;
    for entry in entries.take(MAX_ENTRIES).flatten() {
        let name = entry.file_name();
        if let Some(Entry::Member(pid)) = parse_entry(&name)
            && pid != own
            && let Some((who, Some(id))) = read_record(path, &name)?
            && who.pid == pid && life(pid).may_be(who.start) {
            ids.insert(id);
        }
    }
    Ok(ids)
}

/// The session's next OS/2 id not in `busy` (`FIRST_CHILD_PROCESS_ID` when
/// the counter is missing or malformed); the counter moves on past it.
/// The caller holds the directory's lock.
fn take_id(path: &Path, busy: &HashSet<u32>) -> std::io::Result<u32> {
    use std::io::Write;
    let current = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.join(ID_COUNTER)).map_or_else(|e| if ran_out(&e) { Err(e) } else { Ok(None) }, |f| Ok(Some(f)))?
        .filter(|f| f.metadata().is_ok_and(|m| m.is_file()))
        .and_then(|f| {
            let mut buf = Vec::with_capacity(MAX_COUNTER);
            f.take(MAX_COUNTER as u64).read_to_end(&mut buf).ok()?;
            let id: u32 = std::str::from_utf8(&buf).ok()?.strip_suffix('\n')?.parse().ok()?;
            (FIRST_CHILD_PROCESS_ID..=MAX_PROCESS_ID).contains(&id).then_some(id)
        });
    let mut id = current.unwrap_or(FIRST_CHILD_PROCESS_ID);
    for _ in FIRST_CHILD_PROCESS_ID..=MAX_PROCESS_ID {
        if !busy.contains(&id) { break; }
        id = super::inherit::next_process_id(id);
    }
    let _ = std::fs::remove_file(path.join(ID_COUNTER));
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW).open(path.join(ID_COUNTER))?;
    f.write_all(format!("{}\n", super::inherit::next_process_id(id)).as_bytes())?;
    Ok(id)
}

/// Remove from session directory `path` (locked by the caller) the records
/// of processes that are gone, junk records, and records half written
/// (records are written under the lock, so their writer died); never
/// `own`'s; and the queue sockets of such processes. A pipe's socket stays:
/// which process served it is not known, and a stale one is replaced when
/// its pipe is made again.
fn prune(path: &Path, own: u32, life: &LifeFn) {
    let Ok(entries) = std::fs::read_dir(path) else { return };
    for entry in entries.take(MAX_ENTRIES).flatten() {
        let name = entry.file_name();
        let stale = match parse_entry(&name) {
            Some(Entry::Member(pid)) if pid != own => {
                match read_record(path, &name) {
                    Ok(Some((who, _))) => who.pid != pid || !life(pid).may_be(who.start),
                    Ok(None) => true,
                    // This process could not look (ADR-0244).
                    Err(_) => false,
                }
            }
            Some(Entry::Queues(pid)) => pid != own && !life(pid).may_live(),
            Some(Entry::Partial) => true,
            _ => false,
        };
        if stale { let _ = std::fs::remove_file(path.join(&name)); }
    }
}

/// Remove the session's id counter from the directory at `path` when it is
/// all the directory holds, so the directory can go.
pub fn drop_counter_if_alone(path: &Path) {
    let Ok(dir) = open_dir(path) else { return };
    if dir.lock().is_err() { return; }
    if holds_the_counter_alone(path) { let _ = std::fs::remove_file(path.join(ID_COUNTER)); }
    let _ = dir.unlock();
}

/// Remove process `pid`'s record from the session directory at `path`, and
/// with the last one the directory: what killed processes left goes with
/// it. The desktop server's files are its own to remove; while it runs on,
/// it keeps the directory.
pub fn leave(path: &Path, pid: u32, life: &LifeFn) {
    let _ = std::fs::remove_file(path.join(member_name(pid)));
    let Ok(dir) = open_dir(path) else { return };
    if !private(&dir) || dir.lock().is_err() { return; }
    prune(path, pid, life);
    let Ok(entries) = std::fs::read_dir(path) else { return };
    let mut left = Vec::new();
    for entry in entries.take(MAX_ENTRIES + 1) {
        let Ok(entry) = entry else { return };
        match parse_entry(&entry.file_name()) {
            // Who is still there keeps everything, one that cannot be told too.
            Some(Entry::Member(_)) => return,
            Some(Entry::Socket | Entry::Queues(_)) => left.push(entry.path()),
            _ => {}
        }
    }
    if left.len() > MAX_ENTRIES { return; }
    for socket in left.iter().filter(|s| !super::npipe::someone_listens(s)) { let _ = std::fs::remove_file(socket); }
    if holds_the_counter_alone(path) { let _ = std::fs::remove_file(path.join(ID_COUNTER)); }
    let _ = std::fs::remove_dir(path);
}

/// Whether the id counter is all the directory at `path` holds.
fn holds_the_counter_alone(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|entries| {
        let names: Vec<_> = entries.take(2).flatten().map(|e| e.file_name()).collect();
        names.len() == 1 && parse_entry(&names[0]) == Some(Entry::Counter)
    })
}

/// The record in regular file `name` of `dir` (`None`: malformed, or not a
/// regular file); an error when this process ran out of descriptors or
/// memory, which says nothing about the record.
fn read_record(dir: &Path, name: &OsStr) -> std::io::Result<Option<(Identity, Option<u32>)>> {
    let mut buf = Vec::with_capacity(MAX_RECORD);
    let read = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(dir.join(name))
        .and_then(|f| {
            if !f.metadata()?.is_file() { return Ok(false); }
            f.take(MAX_RECORD as u64 + 1).read_to_end(&mut buf).map(|_| true)
        });
    match read {
        Ok(true) => Ok(decode(&buf)),
        Err(e) if ran_out(&e) => Err(e),
        Ok(false) | Err(_) => Ok(None),
    }
}

/// Remove session directory `path` if it is stale (see the module
/// documentation); `name_pid` is the pid in its name. True when removed.
fn remove_if_stale(path: &Path, name_pid: u32, life: &LifeFn) -> bool {
    let Ok(dir) = open_dir(path) else { return false };
    if !private(&dir) { return false; }
    // Another process is joining it or looking at it: leave it.
    if dir.try_lock().is_err() { return false; }
    let Ok(entries) = std::fs::read_dir(path) else { return false };
    let mut names = Vec::new();
    let mut members = 0usize;
    for entry in entries.take(MAX_ENTRIES + 1) {
        let Ok(entry) = entry else { return false };
        let name = entry.file_name();
        match parse_entry(&name) {
            Some(Entry::Member(pid)) => {
                members += 1;
                match read_record(path, &name) {
                    Ok(Some((who, _))) if who.pid == pid && life(pid).may_be(who.start) => return false,
                    Err(_) => return false,
                    // Its process is gone, or the record is junk.
                    _ => {}
                }
            }
            // Written under the lock this sweep holds: left by a process
            // that died while it wrote.
            // A server whose clients are all gone ends on its own.
            Some(Entry::Socket | Entry::Queues(_) | Entry::Partial | Entry::Desktop | Entry::Counter) => {}
            None => return false,
        }
        names.push(name);
    }
    if names.len() > MAX_ENTRIES { return false; }
    // A directory of an older Warpine has no records: the process that
    // made it must be gone (its start time is not known; a reused pid
    // keeps the directory, which is safe).
    if members == 0 && life(name_pid).may_live() { return false; }
    for name in &names {
        if let Err(e) = std::fs::remove_file(path.join(name))
            && e.kind() != ErrorKind::NotFound {
            return false;
        }
    }
    std::fs::remove_dir(path).is_ok()
}

/// Remove services directory `path` of a session that is gone, unless a
/// server still holds a lock in it. It holds sockets, locks and small files
/// only; one with anything else is left alone.
fn remove_services(path: &Path) -> bool {
    let Ok(dir) = open_dir(path) else { return false };
    if !private(&dir) { return false; }
    let Ok(entries) = std::fs::read_dir(path) else { return false };
    let mut files = Vec::new();
    // Held until the directory is gone.
    let mut locks = Vec::new();
    for entry in entries.take(MAX_ENTRIES + 1) {
        let Ok(entry) = entry else { return false };
        let Ok(kind) = entry.file_type() else { return false };
        if kind.is_dir() || kind.is_symlink() { return false; }
        let file = entry.path();
        if kind.is_file() && file.extension().is_some_and(|e| e == "lock") {
            let opened = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&file);
            let Ok(lock) = opened else { return false };
            if lock.try_lock().is_err() { return false; }
            locks.push(lock);
        }
        files.push(file);
    }
    if files.len() > MAX_ENTRIES { return false; }
    files.iter().all(|f| std::fs::remove_file(f).is_ok()) && std::fs::remove_dir(path).is_ok()
}

/// Remove the stale session directories of this user in `base`, except
/// `own` (the caller's), and the services directories of those that are
/// gone. Returns how many sessions were removed.
pub fn sweep(base: &Path, own: &Path, life: &LifeFn) -> usize {
    let prefix = format!("{SESSION_PREFIX}{}-", euid());
    let Ok(entries) = std::fs::read_dir(base) else { return 0 };
    let mut removed = 0;
    // Looked at last: their sessions may go in this sweep.
    let mut services = Vec::new();
    for entry in entries.take(MAX_SESSIONS).flatten() {
        let name = entry.file_name();
        let Some(rest) = name.to_str().and_then(|n| n.strip_prefix(&prefix)) else { continue };
        let path = entry.path();
        if let Some(pid) = rest.strip_suffix(super::npipe::SERVICES_SUFFIX).and_then(parse_pid) {
            services.push((pid, path));
            continue;
        }
        let Some(pid) = parse_pid(rest) else { continue };
        if path == own { continue; }
        if remove_if_stale(&path, pid, life) {
            log::debug!("removed the stale pipe directory {}", path.display());
            removed += 1;
        }
    }
    for (pid, path) in services {
        let session = base.join(format!("{prefix}{pid}"));
        // The caller's own process id was another's before.
        let creator_gone = session == own || !life(pid).may_live();
        if creator_gone && std::fs::symlink_metadata(&session).is_err() && remove_services(&path) {
            log::debug!("removed the stale services directory {}", path.display());
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::session_threads::Life;
    use std::collections::HashMap;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::sync::{Arc, Mutex};

    /// Processes that live: pid → start time.
    fn processes(live: &[(u32, u64)]) -> (Arc<Mutex<HashMap<u32, u64>>>, LifeFn) {
        let table = Arc::new(Mutex::new(live.iter().copied().collect::<HashMap<_, _>>()));
        let t = Arc::clone(&table);
        (table, Arc::new(move |pid| t.lock().unwrap().get(&pid).map_or(Life::Gone, |s| Life::Since(*s))))
    }

    /// What a sweep removes, once one removes something: a program another
    /// test is just starting holds this one's folder locks until its `exec`,
    /// and a locked session is left for the next sweep.
    fn swept(base: &Path, own: &Path, life: &LifeFn) -> usize {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let n = sweep(base, own, life);
            if n > 0 || std::time::Instant::now() > until { return n; }
            std::thread::yield_now();
        }
    }

    fn session(base: &Path, pid: u32) -> std::path::PathBuf {
        let p = base.join(format!("{SESSION_PREFIX}{}-{pid}", euid()));
        std::fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        p
    }

    /// Join as process `pid` while the members already there all live (so
    /// joining prunes none of them).
    fn join_as(path: &Path, pid: u32, start: u64) {
        let dir = open_dir(path).unwrap();
        let recorded = path.to_path_buf();
        let alive: LifeFn = Arc::new(move |p| {
            if p == pid { return Life::Since(start); }
            read_record(&recorded, OsStr::new(&member_name(p))).unwrap().map_or(Life::Gone, |(who, _)| Life::Since(who.start))
        });
        assert!(join(&dir, path, Identity { pid, start }, Os2Id::Unknown, &alive).unwrap().is_some());
    }

    #[test]
    fn names_and_records_are_parsed_strictly() {
        assert_eq!(parse_entry(OsStr::new("p-12")), Some(Entry::Member(12)));
        assert_eq!(parse_entry(OsStr::new("np-0123456789abcdef")), Some(Entry::Socket));
        assert_eq!(parse_entry(OsStr::new(".p-1.tmp")), Some(Entry::Partial));
        for bad in ["p-", "p-0", "p-x", "p-99999999999", "np-123", "np-0123456789abcdeg", "x", ".p-x.tmp", ".p-1"] {
            assert_eq!(parse_entry(OsStr::new(bad)), None, "{bad}");
        }
        let who = Identity { pid: 7, start: 99 };
        assert_eq!(decode(encode(who, None).as_bytes()), Some((who, None)));
        assert_eq!(decode(encode(who, Some(42)).as_bytes()), Some((who, Some(42))));
        for bad in ["7 99", "7  99\n", "x 99\n", "7 \n", "0 1\n", "7 99 0\n", "7 99 70000\n", "7 99 1 2\n", ""] {
            assert_eq!(decode(bad.as_bytes()), None, "{bad:?}");
        }
        assert_eq!(decode(&[b'1'; MAX_RECORD + 1]), None);
    }

    #[test]
    fn a_session_whose_processes_are_gone_is_removed() {
        let base = tempfile::tempdir().unwrap();
        let own = session(base.path(), 1);
        let (table, f) = processes(&[(1, 10), (20, 5), (30, 6)]);
        let dead = session(base.path(), 20);
        join_as(&dead, 20, 5);
        std::fs::write(dead.join("np-0123456789abcdef"), b"").unwrap();
        let live = session(base.path(), 30);
        join_as(&live, 30, 6);
        assert_eq!(sweep(base.path(), &own, &f), 0, "all alive");
        table.lock().unwrap().remove(&20);
        assert_eq!(swept(base.path(), &own, &f), 1);
        assert!(!dead.exists());
        assert!(live.exists() && own.exists());
    }

    /// The desktop server's files share the session directory (ADR-0163):
    /// they do not keep a dead session's directory from being swept.
    #[test]
    fn a_dead_sessions_desktop_files_are_swept_with_it() {
        let base = tempfile::tempdir().unwrap();
        let own = base.path().join("own");
        let s = session(base.path(), 60);
        join_as(&s, 60, 1);
        std::fs::write(s.join(DESKTOP_SOCKET), b"").unwrap();
        std::fs::write(s.join(DESKTOP_LOCK), b"").unwrap();
        assert_eq!(parse_entry(OsStr::new("desktop.sock")), Some(Entry::Desktop));
        let (table, f) = processes(&[(60, 1)]);
        assert_eq!(sweep(base.path(), &own, &f), 0, "its process lives");
        table.lock().unwrap().clear();
        assert_eq!(swept(base.path(), &own, &f), 1);
        assert!(!s.exists());
    }

    #[test]
    fn a_reused_pid_does_not_keep_a_session_but_a_live_member_does() {
        let base = tempfile::tempdir().unwrap();
        let own = base.path().join("own");
        let s = session(base.path(), 40);
        join_as(&s, 40, 1);
        // The creator is gone, its pid reused by another process (other
        // start time); a child of the session still lives.
        join_as(&s, 41, 2);
        let (table, f) = processes(&[(40, 999), (41, 2)]);
        assert_eq!(sweep(base.path(), &own, &f), 0, "the child lives");
        table.lock().unwrap().remove(&41);
        assert_eq!(swept(base.path(), &own, &f), 1);
    }

    #[test]
    fn foreign_or_busy_directories_are_left_alone() {
        let base = tempfile::tempdir().unwrap();
        let own = base.path().join("own");
        let (_t, f) = processes(&[]);
        // Something that is not Warpine's in it.
        let odd = session(base.path(), 50);
        std::fs::write(odd.join("notes.txt"), b"x").unwrap();
        // Open to others.
        let open = session(base.path(), 51);
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Locked by a process joining it.
        let busy = session(base.path(), 52);
        let lock = open_dir(&busy).unwrap();
        lock.lock().unwrap();
        // Not a session directory name.
        let other = base.path().join(format!("{SESSION_PREFIX}{}-x", euid()));
        std::fs::create_dir(&other).unwrap();
        // A symbolic link to a directory.
        let target = tempfile::tempdir().unwrap();
        let link = base.path().join(format!("{SESSION_PREFIX}{}-53", euid()));
        std::os::unix::fs::symlink(target.path(), &link).unwrap();
        assert_eq!(sweep(base.path(), &own, &f), 0);
        for p in [&odd, &open, &busy, &other] { assert!(p.exists(), "{}", p.display()); }
        assert!(target.path().exists());
        lock.unlock().unwrap();
        assert_eq!(sweep(base.path(), &own, &f), 1, "unlocked, empty, creator gone");
    }

    /// Review 2026-12-27: the services directory of a private session stayed
    /// for ever, and told a session of the same process id that its services
    /// were started.
    #[test]
    fn a_dead_sessions_services_directory_goes_too() {
        let base = tempfile::tempdir().unwrap();
        let services = |pid: u32| {
            let p = super::super::npipe::services_dir(&base.path().join(format!("{SESSION_PREFIX}{}-{pid}", euid())));
            std::fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
            for f in ["services.lock", "services.started", "desktop.sock"] { std::fs::write(p.join(f), b"").unwrap(); }
            p
        };
        let (alive, member, locked, odd, dead, reused) =
            (services(80), services(81), services(82), services(83), services(84), services(85));
        // 80 lives; 81's session has a live child; a server of 82 still
        // runs; 83 holds what is not Warpine's; 85 is the caller's own id.
        join_as(&session(base.path(), 81), 90, 9);
        let lock = File::open(locked.join("services.lock")).unwrap();
        lock.lock().unwrap();
        std::fs::create_dir(odd.join("notes")).unwrap();
        // The login session's has no process id in its name.
        let login = base.path().join(format!("{SESSION_PREFIX}{}{}", euid(), super::super::npipe::SERVICES_SUFFIX));
        std::fs::create_dir(&login).unwrap();
        let own = base.path().join(format!("{SESSION_PREFIX}{}-85", euid()));
        let (_t, f) = processes(&[(80, 1), (85, 5), (90, 9)]);
        sweep(base.path(), &own, &f);
        for p in [&alive, &member, &locked, &odd, &login] { assert!(p.exists(), "{}", p.display()); }
        assert!(odd.join("services.started").exists(), "nothing of it was touched");
        assert!(!dead.exists() && !reused.exists());
        // One whose session goes in the same sweep, whichever is seen first.
        let together: Vec<_> = (100..110).map(|pid| { session(base.path(), pid); services(pid) }).collect();
        assert_eq!(sweep(base.path(), &own, &f), 10);
        assert!(together.iter().all(|p| !p.exists()));
        // Once its session is there, the caller's own stays.
        session(base.path(), 85);
        let own_services = services(85);
        sweep(base.path(), &own, &f);
        assert!(own_services.exists());
        drop(lock);
        sweep(base.path(), &own, &f);
        assert!(!locked.exists(), "its server has ended");
    }

    #[test]
    fn an_old_session_without_records_goes_with_its_creator() {
        let base = tempfile::tempdir().unwrap();
        let own = base.path().join("own");
        let s = session(base.path(), 60);
        std::fs::write(s.join("np-00000000000000ff"), b"").unwrap();
        let (table, f) = processes(&[(60, 1)]);
        assert_eq!(sweep(base.path(), &own, &f), 0);
        table.lock().unwrap().clear();
        assert_eq!(swept(base.path(), &own, &f), 1);
    }

    #[test]
    fn joining_a_removed_directory_says_so_and_leaving_removes_the_record() {
        let base = tempfile::tempdir().unwrap();
        let s = session(base.path(), 70);
        let dir = open_dir(&s).unwrap();
        let (_t, f) = processes(&[(70, 3)]);
        assert!(join(&dir, &s, Identity { pid: 70, start: 3 }, Os2Id::Unknown, &f).unwrap().is_some());
        assert!(s.join("p-70").exists());
        leave(&s, 70, &f);
        assert!(!s.exists(), "the last one out removes it");
        assert!(join(&dir, &s, Identity { pid: 70, start: 3 }, Os2Id::Unknown, &f).unwrap().is_none(), "gone");
    }

    /// ADR-0244: the last process out of a session removes the sockets of
    /// those that were killed and the directory; while another lives, or
    /// may, or somebody listens, they stay.
    #[test]
    fn the_last_one_out_clears_what_killed_processes_left() {
        let base = tempfile::tempdir().unwrap();
        let s = base.path().join(format!("{SESSION_PREFIX}{}", euid()));
        let make = |names: &[&str]| {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&s).unwrap();
            for n in names { std::fs::write(s.join(n), b"").unwrap(); }
            for (pid, start) in [(70, 3), (71, 4)] {
                std::fs::write(s.join(member_name(pid)), encode(Identity { pid, start }, None)).unwrap();
            }
        };
        let left = |s: &Path| {
            let mut n: Vec<String> = std::fs::read_dir(s).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            n.sort();
            n
        };
        let sockets = ["np-00000000000000aa", "queue-71.sock", "queue-72.sock", ID_COUNTER];
        // 71 lives: only the queue of 72, which is gone, goes.
        make(&sockets);
        leave(&s, 70, &processes(&[(70, 3), (71, 4)]).1);
        assert_eq!(left(&s), ["np-00000000000000aa", ID_COUNTER, "p-71", "queue-71.sock"]);
        let blind: LifeFn = Arc::new(|_| Life::Unknown);
        leave(&s, 70, &blind);
        assert_eq!(left(&s), ["np-00000000000000aa", ID_COUNTER, "p-71", "queue-71.sock"], "71 cannot be told");
        // 71 was killed: all of it goes.
        leave(&s, 70, &processes(&[(70, 3)]).1);
        assert!(!s.exists());
        // The desktop server goes by itself, and a socket somebody listens
        // on is not the dead one's.
        make(&["queue-71.sock", DESKTOP_LOCK, ID_COUNTER]);
        let _pipe = std::os::unix::net::UnixListener::bind(s.join("np-00000000000000bb")).unwrap();
        leave(&s, 70, &processes(&[(70, 3)]).1);
        assert_eq!(left(&s), [DESKTOP_LOCK, "np-00000000000000bb", ID_COUNTER]);
        // A killed private session with a queue is swept too.
        let old = session(base.path(), 90);
        for n in ["queue-90.sock", "desktop.state"] { std::fs::write(old.join(n), b"").unwrap(); }
        assert_eq!(sweep(base.path(), &s, &processes(&[]).1), 1);
        assert!(!old.exists());
    }

    /// ADR-0244: a process that cannot look at the others (no descriptor
    /// left) keeps their records and gives none of their ids out again.
    #[test]
    fn a_process_that_cannot_look_removes_nobody() {
        let base = tempfile::tempdir().unwrap();
        let s = session(base.path(), 80);
        std::fs::write(s.join("p-80"), encode(Identity { pid: 80, start: 1 }, Some(PROCESS_ID))).unwrap();
        let blind: LifeFn = Arc::new(|_| Life::Unknown);
        let dir = open_dir(&s).unwrap();
        let id = join(&dir, &s, Identity { pid: 90, start: 4 }, Os2Id::First, &blind).unwrap().unwrap();
        assert!(s.join("p-80").exists());
        assert_ne!(id, Some(PROCESS_ID), "the first program's");
        assert_eq!(sweep(base.path(), &base.path().join("own"), &blind), 0);
        assert!(s.exists());
    }

    /// The login session's directory (ADR-0163) is never swept whole: a
    /// process joining it removes the records of members that are gone,
    /// junk and half-written records, and keeps live members' and sockets.
    #[test]
    fn joining_prunes_the_records_of_members_that_are_gone() {
        let base = tempfile::tempdir().unwrap();
        let s = base.path().join(format!("{SESSION_PREFIX}{}", euid()));
        std::fs::DirBuilder::new().mode(0o700).create(&s).unwrap();
        std::fs::write(s.join("p-80"), encode(Identity { pid: 80, start: 1 }, None)).unwrap();
        std::fs::write(s.join("p-81"), encode(Identity { pid: 81, start: 2 }, None)).unwrap();
        std::fs::write(s.join("p-82"), b"junk").unwrap();
        std::fs::write(s.join(".p-83.tmp"), b"").unwrap();
        std::fs::write(s.join("np-00000000000000aa"), b"").unwrap();
        // 80 lives; 81's pid now runs another process (another start time).
        let (_t, f) = processes(&[(80, 1), (81, 9), (90, 4)]);
        let dir = open_dir(&s).unwrap();
        assert!(join(&dir, &s, Identity { pid: 90, start: 4 }, Os2Id::Unknown, &f).unwrap().is_some());
        let mut left: Vec<String> = std::fs::read_dir(&s).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["np-00000000000000aa", "p-80", "p-90"]);
        let own = base.path().join("own");
        assert_eq!(sweep(base.path(), &own, &f), 0, "no process id in its name: never swept");
        assert!(s.exists());
    }

    /// ADR-0163 addendum: a first process takes PROCESS_ID unless a live
    /// member has it, else the session's next id; children's ids come from
    /// the same counter, skipping live members' ids and the tree's own.
    #[test]
    fn os2_process_ids_are_unique_in_the_login_session() {
        let base = tempfile::tempdir().unwrap();
        let s = base.path().join(format!("{SESSION_PREFIX}{}", euid()));
        std::fs::DirBuilder::new().mode(0o700).create(&s).unwrap();
        let (table, f) = processes(&[(10, 1), (11, 1), (12, 1)]);
        let dir = open_dir(&s).unwrap();
        let first = |pid| join(&dir, &s, Identity { pid, start: 1 }, Os2Id::First, &f).unwrap().unwrap();
        assert_eq!(first(10), Some(PROCESS_ID), "the login's first program");
        assert_eq!(first(11), Some(FIRST_CHILD_PROCESS_ID), "another while it runs");
        let extra: HashSet<u32> = [FIRST_CHILD_PROCESS_ID + 1].into_iter().collect();
        assert_eq!(take_process_id(&dir, &s, 10, &extra, &f).unwrap(), Some(FIRST_CHILD_PROCESS_ID + 2),
                   "a child: past the tree's busy id");
        assert_eq!(join(&dir, &s, Identity { pid: 12, start: 1 }, Os2Id::Known(500), &f).unwrap(), Some(Some(500)));
        assert_eq!(decode(&std::fs::read(s.join("p-12")).unwrap()), Some((Identity { pid: 12, start: 1 }, Some(500))));
        // The first program ends: the next first process gets PROCESS_ID.
        table.lock().unwrap().remove(&10);
        table.lock().unwrap().insert(13, 1);
        assert_eq!(first(13), Some(PROCESS_ID));
    }
}
