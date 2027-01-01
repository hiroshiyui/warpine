// SPDX-License-Identifier: GPL-3.0-or-later
//! The session's shared records read back from other processes, the
//! parsers alone, without the loader (ADR-0112, ADR-0193 rule 8, round
//! three), so the fuzz target `session_records` reaches them:
//!
//! - a named queue's request, as a writer sends it to the owner's socket
//!   (`queue_remote.rs`, ADR-0172);
//! - a thread directory's record (`p-<pid>` / `r-<pid>-<seq>`,
//!   `session_threads.rs`) and the start time in a `/proc/<pid>/stat` line.
//! - the service manager's record of what it runs (`services/record.rs`,
//!   ADR-0223).
//!
//! Everything here comes from another process and is checked as hostile.

/// A named queue's request operations.
pub const OP_WRITE: u8 = 1;
pub const OP_QUERY: u8 = 2;
/// A request's fixed part: the operation, four words, the serial, the name's
/// length.
pub const REQUEST_HEAD: usize = 1 + 4 * 4 + 8 + 2;
/// Named queues' names begin so (`DosCreateQueue`).
pub const QUEUE_NAME_PREFIX: &str = "\\QUEUES\\";
/// The longest queue name.
pub const MAX_QUEUE_NAME: usize = 260;

/// Whether `name` is a named queue's name: the prefix, something after it,
/// within the bound, on one line.
pub fn valid_queue_name(name: &str) -> bool {
    name.starts_with(QUEUE_NAME_PREFIX) && name.len() > QUEUE_NAME_PREFIX.len() && name.len() <= MAX_QUEUE_NAME
        && !name.contains(['\n', '\r'])
}

/// A request: what a writer asks of an owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRequest {
    pub op: u8,
    pub event: u32,
    pub len: u32,
    pub addr: u32,
    pub priority: u32,
    /// Which queue of that name ([`NamedQueue::serial`]).
    pub serial: u64,
    pub name: String,
}

impl QueueRequest {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = vec![self.op];
        for v in [self.event, self.len, self.addr, self.priority] { b.extend_from_slice(&v.to_le_bytes()); }
        b.extend_from_slice(&self.serial.to_le_bytes());
        b.extend_from_slice(&(self.name.len() as u16).to_le_bytes());
        b.extend_from_slice(self.name.as_bytes());
        b
    }

    /// A request read from a writer (checked: it is the other process's).
    pub fn decode(b: &[u8]) -> Option<QueueRequest> {
        if b.len() < REQUEST_HEAD { return None; }
        let word = |i: usize| u32::from_le_bytes([b[1 + 4 * i], b[2 + 4 * i], b[3 + 4 * i], b[4 + 4 * i]]);
        let serial = u64::from(word(4)) | u64::from(word(5)) << 32;
        let n = u16::from_le_bytes([b[25], b[26]]) as usize;
        if b.len() != REQUEST_HEAD + n || n > MAX_QUEUE_NAME { return None; }
        let name = std::str::from_utf8(&b[REQUEST_HEAD..]).ok()?.to_string();
        if ![OP_WRITE, OP_QUERY].contains(&b[0]) || !valid_queue_name(&name) { return None; }
        Some(QueueRequest { op: b[0], event: word(0), len: word(1), addr: word(2), priority: word(3), serial, name })
    }
}

/// The longest thread-directory record.
pub const MAX_RECORD: usize = 64;
/// The highest Linux pid (`pid_max`'s ceiling).
pub const PID_MAX: u32 = 4_194_304;

/// A thread-directory record: whose (host pid and start time), how many
/// threads, and the OS/2 process id it stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadRecord {
    pub pid: u32,
    pub start: u64,
    pub threads: u32,
    pub os2pid: u32,
}

impl ThreadRecord {
    pub fn encode(&self) -> String {
        format!("{} {} {} {}\n", self.pid, self.start, self.threads, self.os2pid)
    }

    /// A record read from the directory, within `max_threads` and
    /// `max_process_id` (the session's bounds).
    pub fn decode(bytes: &[u8], max_threads: u32, max_process_id: u32) -> Option<ThreadRecord> {
        if bytes.len() > MAX_RECORD { return None; }
        let text = std::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
        let mut parts = text.split(' ');
        fn num(s: Option<&str>) -> Option<&str> {
            s.filter(|s| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()))
        }
        let pid: u32 = num(parts.next())?.parse().ok()?;
        let start: u64 = num(parts.next())?.parse().ok()?;
        let threads: u32 = num(parts.next())?.parse().ok()?;
        let os2pid: u32 = num(parts.next())?.parse().ok()?;
        if parts.next().is_some() || pid == 0 || pid > PID_MAX || threads > max_threads || os2pid > max_process_id {
            return None;
        }
        Some(ThreadRecord { pid, start, threads, os2pid })
    }
}

/// The start time in a `/proc/<pid>/stat` line, `None` for a zombie or a
/// malformed line.
pub fn parse_stat(stat: &[u8]) -> Option<u64> {
    let close = stat.iter().rposition(|&b| b == b')')?;
    let mut fields = stat[close + 1..].split(u8::is_ascii_whitespace).filter(|f| !f.is_empty());
    let state = fields.next()?;
    if matches!(state, b"Z" | b"X" | b"x") { return None; }
    // Fields 4 … 22 of the line; the start time is the 22nd.
    let start = fields.nth(18)?;
    std::str::from_utf8(start).ok()?.parse().ok()
}

/// The parent's PID in a `/proc/<pid>/stat` line (its fourth field),
/// `None` for a zombie or a malformed line.
pub fn parse_stat_parent(stat: &[u8]) -> Option<u32> {
    let close = stat.iter().rposition(|&b| b == b')')?;
    let mut fields = stat[close + 1..].split(u8::is_ascii_whitespace).filter(|f| !f.is_empty());
    let state = fields.next()?;
    if matches!(state, b"Z" | b"X" | b"x") { return None; }
    std::str::from_utf8(fields.next()?).ok()?.parse().ok()
}


// ── Shared semaphore slots (`shared_sem.rs`, ADR-0050) ──────────────────
//
// A slot of the session's semaphore segment, which every process of the
// session writes: decoded alone here (round four), so the fuzz target
// reaches it. `shared_sem.rs` keeps the segment and re-exports these.

/// The bit that marks a shared semaphore's handle (`shared_sem.rs`).
pub const SHARED_SEM_BIT: u32 = 0x8000_0000;
/// Semaphores a segment holds (a handle's low 16 bits).
pub const MAX_SHARED_SEMS: usize = 65536;
/// `\SEM32\`: 32-bit named semaphores (constants.rs's; a test holds them equal).
pub const SEM32_PREFIX: &str = "\\SEM32\\";
/// Semaphores in one muxwait list.
pub const MAX_MUXWAIT_SEMS: usize = 64;
/// An event semaphore's most posts.
pub const MAX_EVENT_POSTS: u32 = 65535;
/// A semaphore's most opens by one process.
pub const MAX_SEM_OPENS: u32 = 65535;
/// A mutex's most requests by its owner.
pub const MAX_SEM_REQUESTS: u32 = 65535;
/// `DosCreateMuxWaitSem`'s flags.
pub const DC_SEM_SHARED: u32 = 0x01;
pub const DCMW_WAIT_ANY: u32 = 0x02;
pub const DCMW_WAIT_ALL: u32 = 0x04;

/// A process: pid and start time (`session_threads.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Identity {
    pub pid: u32,
    pub start: u64,
}

/// The kind of a semaphore handle (`ipc.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemKind {
    Event,
    Mutex,
    MuxWait,
}

/// One `SEMRECORD` of a muxwait list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MuxWaitRecord {
    pub hsem: u32,
    pub user: u32,
}

/// Whether `attr` is a muxwait list's: exactly one of `DCMW_WAIT_ANY` /
/// `DCMW_WAIT_ALL`, beside `DC_SEM_SHARED` (as `ipc::check_mux_attr`).
pub fn mux_attr_ok(attr: u32) -> bool {
    attr & !(DC_SEM_SHARED | DCMW_WAIT_ANY | DCMW_WAIT_ALL) == 0
        && matches!(attr & (DCMW_WAIT_ANY | DCMW_WAIT_ALL), DCMW_WAIT_ANY | DCMW_WAIT_ALL)
}

/// Whether `h` could be a shared semaphore's handle.
pub fn is_shared_slot(h: u32) -> bool {
    h & SHARED_SEM_BIT != 0 && ((h & 0xFFFF) as usize) < MAX_SHARED_SEMS
}

pub const SLOT_BYTES: usize = 4096;

/// The longest semaphore name, `\SEM32\` included.
pub const MAX_NAME: usize = 255;
pub const NAME_AT: usize = 56;
pub const OPENERS_AT: usize = NAME_AT + 256;
pub const OPENER_BYTES: usize = 24;
/// The most threads of one process in waits on one semaphore (a process
/// has at most 4096).
pub const MAX_WAITING: u32 = 0xFFFF;
/// A muxwait list's `SEMRECORD`s (handle and user value), at the slot's end.
pub const RECORD_BYTES: usize = 8;
pub const RECORDS_AT: usize = SLOT_BYTES - MAX_MUXWAIT_SEMS * RECORD_BYTES;
/// Processes one semaphore records as having it open (136): what fits
/// between the name and the muxwait list.
pub const MAX_OPENERS: usize = (RECORDS_AT - OPENERS_AT) / OPENER_BYTES;
const _: () = assert!(OPENERS_AT + MAX_OPENERS * OPENER_BYTES <= RECORDS_AT);
const _: () = assert!(MAX_SHARED_SEMS <= 0x1_0000);
pub const KIND_FREE: u32 = 0;
pub const KIND_EVENT: u32 = 1;
pub const KIND_MUTEX: u32 = 2;
pub const KIND_MUXWAIT: u32 = 3;

/// A process of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proc {
    pub os2pid: u32,
    pub host: Identity,
}

/// A mutex owner: the process and its thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owner {
    pub proc: Proc,
    pub tid: u32,
}

/// What a semaphore is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Event {
        post_count: u32,
        /// See `ipc::EventSemaphore`.
        epoch: u32,
        passes: u32,
        /// The openers with threads in a wait on it, by process id, and how
        /// many; counted for `DCE_AUTORESET` and `DCE_POSTONE` alone.
        waiting: Vec<(u32, u32)>,
    },
    Mutex {
        owner: Option<Owner>,
        /// Requests less releases by the owner.
        count: u32,
        /// The owner ended without releasing it: its OS/2 process and
        /// thread; `count` stays its requests.
        died: Option<(u32, u32)>,
    },
    /// A muxwait list of shared semaphores of one kind (`None` while it is
    /// empty); `DCMW_WAIT_ALL` is in the slot's flags.
    MuxWait { records: Vec<MuxWaitRecord>, list: Option<SemKind> },
}

impl State {
    /// A new event semaphore's.
    pub fn event(posted: bool) -> State {
        State::Event { post_count: posted.into(), epoch: 0, passes: 0, waiting: Vec::new() }
    }
}

/// One semaphore of the segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub generation_no: u32,
    pub attr: u32,
    pub name: Option<String>,
    pub state: State,
    /// Who has it open, and how often.
    pub openers: Vec<(Proc, u32)>,
}

pub fn get_u32(b: &[u8], at: usize) -> u32 { u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) }
pub fn get_u64(b: &[u8], at: usize) -> u64 { u64::from_le_bytes(b[at..at + 8].try_into().unwrap()) }
pub fn put_u32(b: &mut [u8], at: usize, v: u32) { b[at..at + 4].copy_from_slice(&v.to_le_bytes()); }
pub fn put_u64(b: &mut [u8], at: usize, v: u64) { b[at..at + 8].copy_from_slice(&v.to_le_bytes()); }

/// Whether `name` is an upper-case `\SEM32\…` name within the bounds.
pub fn valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME && name.len() > SEM32_PREFIX.len() && name.starts_with(SEM32_PREFIX)
        && name.to_ascii_uppercase() == name && !name.chars().any(char::is_control)
}

impl Slot {
    /// The slot in `b` (`None`: free or malformed).
    pub fn decode(b: &[u8; SLOT_BYTES]) -> Option<Slot> {
        let kind = get_u32(b, 0);
        let generation_no = get_u32(b, 4);
        let attr = get_u32(b, 8);
        let mut state = match kind {
            KIND_EVENT => {
                let post_count = get_u32(b, 12);
                if post_count > MAX_EVENT_POSTS { return None; }
                State::Event { post_count, epoch: get_u32(b, 16), passes: get_u32(b, 20), waiting: Vec::new() }
            }
            KIND_MUTEX => {
                let (pid, tid, host_pid, count, start) =
                    (get_u32(b, 16), get_u32(b, 20), get_u32(b, 24), get_u32(b, 28), get_u64(b, 32));
                let owner = (pid != 0).then_some(Owner {
                    proc: Proc { os2pid: pid, host: Identity { pid: host_pid, start } }, tid,
                });
                let died = (get_u32(b, 40) != 0).then(|| (get_u32(b, 40), get_u32(b, 44)));
                if (owner.is_some() || died.is_some()) != (count > 0) || (owner.is_some() && died.is_some())
                    || count > MAX_SEM_REQUESTS { return None; }
                State::Mutex { owner, count, died }
            }
            KIND_MUXWAIT => {
                if !mux_attr_ok(attr) { return None; }
                let n = get_u32(b, 12) as usize;
                let list = match get_u32(b, 16) {
                    0 => None,
                    KIND_EVENT => Some(SemKind::Event),
                    KIND_MUTEX => Some(SemKind::Mutex),
                    _ => return None,
                };
                if n > MAX_MUXWAIT_SEMS || (n == 0) != list.is_none() { return None; }
                let records: Vec<MuxWaitRecord> = (0..n).map(|i| {
                    let at = RECORDS_AT + i * RECORD_BYTES;
                    MuxWaitRecord { hsem: get_u32(b, at), user: get_u32(b, at + 4) }
                }).collect();
                let bad = |(i, r): (usize, &MuxWaitRecord)| !is_shared_slot(r.hsem)
                    || records[..i].iter().any(|o| o.hsem == r.hsem);
                if records.iter().enumerate().any(bad) { return None; }
                State::MuxWait { records, list }
            }
            _ => return None,
        };
        let name_len = get_u32(b, 48) as usize;
        let name = if name_len == 0 { None } else {
            if name_len > MAX_NAME { return None; }
            let n = std::str::from_utf8(&b[NAME_AT..NAME_AT + name_len]).ok()?;
            if !valid_name(n) { return None; }
            Some(n.to_string())
        };
        let n = get_u32(b, 52) as usize;
        if n == 0 || n > MAX_OPENERS { return None; }
        let mut openers = Vec::with_capacity(n);
        for i in 0..n {
            let at = OPENERS_AT + i * OPENER_BYTES;
            let proc = Proc {
                os2pid: get_u32(b, at),
                host: Identity { pid: get_u32(b, at + 4), start: get_u64(b, at + 8) },
            };
            let count = get_u32(b, at + 16);
            if count == 0 || count > MAX_SEM_OPENS || openers.iter().any(|(p, _): &(Proc, u32)| p.os2pid == proc.os2pid) {
                return None;
            }
            let threads = get_u32(b, at + 20);
            if threads > 0 {
                let State::Event { waiting, .. } = &mut state else { return None };
                if threads > MAX_WAITING { return None; }
                waiting.push((proc.os2pid, threads));
            }
            openers.push((proc, count));
        }
        Some(Slot { generation_no, attr, name, state, openers })
    }

    pub fn encode(&self) -> [u8; SLOT_BYTES] {
        let mut b = [0u8; SLOT_BYTES];
        put_u32(&mut b, 4, self.generation_no);
        put_u32(&mut b, 8, self.attr);
        match &self.state {
            State::Event { post_count, epoch, passes, .. } => {
                put_u32(&mut b, 0, KIND_EVENT);
                put_u32(&mut b, 12, *post_count);
                put_u32(&mut b, 16, *epoch);
                put_u32(&mut b, 20, *passes);
            }
            State::Mutex { owner, count, died } => {
                put_u32(&mut b, 0, KIND_MUTEX);
                if let Some(o) = owner {
                    put_u32(&mut b, 16, o.proc.os2pid);
                    put_u32(&mut b, 20, o.tid);
                    put_u32(&mut b, 24, o.proc.host.pid);
                    put_u64(&mut b, 32, o.proc.host.start);
                }
                put_u32(&mut b, 28, *count);
                if let Some((pid, tid)) = died {
                    put_u32(&mut b, 40, *pid);
                    put_u32(&mut b, 44, *tid);
                }
            }
            State::MuxWait { records, list } => {
                put_u32(&mut b, 0, KIND_MUXWAIT);
                put_u32(&mut b, 12, records.len() as u32);
                put_u32(&mut b, 16, match list {
                    Some(SemKind::Event) => KIND_EVENT,
                    Some(SemKind::Mutex) => KIND_MUTEX,
                    _ => 0,
                });
                for (i, r) in records.iter().enumerate() {
                    put_u32(&mut b, RECORDS_AT + i * RECORD_BYTES, r.hsem);
                    put_u32(&mut b, RECORDS_AT + i * RECORD_BYTES + 4, r.user);
                }
            }
        }
        if let Some(n) = &self.name {
            put_u32(&mut b, 48, n.len() as u32);
            b[NAME_AT..NAME_AT + n.len()].copy_from_slice(n.as_bytes());
        }
        put_u32(&mut b, 52, self.openers.len() as u32);
        for (i, (p, count)) in self.openers.iter().enumerate() {
            let at = OPENERS_AT + i * OPENER_BYTES;
            put_u32(&mut b, at, p.os2pid);
            put_u32(&mut b, at + 4, p.host.pid);
            put_u64(&mut b, at + 8, p.host.start);
            put_u32(&mut b, at + 16, *count);
            if let State::Event { waiting, .. } = &self.state {
                put_u32(&mut b, at + 20, waiting.iter().find(|(pid, _)| *pid == p.os2pid).map_or(0, |&(_, n)| n));
            }
        }
        b
    }


}



// ── The session's queue table (`queue_remote.rs`, ADR-0172) and tree
// table (`session_threads.rs`): round seven K2, their codecs here.

/// Most queues the queue table names.
pub const MAX_TABLE_QUEUES: usize = 1024;
/// Most lines of the tree table.
pub const MAX_TREE_LINES: usize = 4096;

/// A named queue in the session table: its owner's host process, OS/2
/// id and package (`NO_PACKAGE` outside packages), and its name
/// (canonical: upper case).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedQueue {
    pub owner: Identity,
    pub os2pid: u32,
    pub package: String,
    /// Which of its owner's queues it is, counted from 1 and never given
    /// again: a handle to a queue that was closed does not reach a later
    /// one of its name.
    pub serial: u64,
    pub name: String,
}

/// The entries of a queue table (malformed lines skipped; at most
/// `MAX_TABLE_QUEUES`, package IDs up to `max_id` bytes): it is a file other
/// processes write.
pub fn parse_queue_table(bytes: &[u8], max_id: usize) -> Vec<NamedQueue> {
    String::from_utf8_lossy(bytes).lines().filter_map(|l| {
        let mut f = l.splitn(6, ' ');
        let pid = f.next()?.parse().ok()?;
        let start = f.next()?.parse().ok()?;
        let os2pid = f.next()?.parse().ok()?;
        let package = f.next().filter(|p| !p.is_empty() && p.len() <= max_id)?.to_string();
        let serial = f.next()?.parse().ok()?;
        let name = f.next()?;
        valid_queue_name(name).then(|| NamedQueue { owner: Identity { pid, start }, os2pid, package, serial, name: name.to_string() })
    }).take(MAX_TABLE_QUEUES).collect()
}

/// The table holding `entries`.
pub fn format_queue_table(entries: &[NamedQueue]) -> Vec<u8> {
    entries.iter().map(|e| format!("{} {} {} {} {} {}\n", e.owner.pid, e.owner.start, e.os2pid, e.package, e.serial, e.name))
        .collect::<String>().into_bytes()
}

/// One line of the tree table: an ended process and one of its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeLine {
    pub parent: Identity,
    pub child: Identity,
}

/// The lines of a tree table (malformed ones skipped, at most
/// `MAX_TREE_LINES`; it is read from a file other processes write).
pub fn parse_tree_table(bytes: &[u8]) -> Vec<TreeLine> {
    let text = String::from_utf8_lossy(bytes);
    text.lines().filter_map(|l| {
        let mut f = l.split(' ').map(str::parse::<u64>);
        let (pp, ps, cp, cs) = (f.next()?.ok()?, f.next()?.ok()?, f.next()?.ok()?, f.next()?.ok()?);
        if f.next().is_some() { return None; }
        Some(TreeLine {
            parent: Identity { pid: u32::try_from(pp).ok()?, start: ps },
            child: Identity { pid: u32::try_from(cp).ok()?, start: cs },
        })
    }).take(MAX_TREE_LINES).collect()
}

/// The table holding `lines`.
pub fn format_tree_table(lines: &[TreeLine]) -> Vec<u8> {
    lines.iter().map(|l| format!("{} {} {} {}\n", l.parent.pid, l.parent.start, l.child.pid, l.child.start))
        .collect::<String>().into_bytes()
}

/// Most lines of the table of related sessions.
pub const MAX_SESSION_LINES: usize = 1024;
/// The longest of them.
pub const MAX_SESSION_LINE: usize = 90;

/// One line of the table of related sessions (`sessions.rs`): a session
/// that `DosStartSession` started as a child of another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionLine {
    /// The process that started it, and that process's session.
    pub parent: Identity,
    pub parent_session: u32,
    /// Its first process, and its own number.
    pub child: Identity,
    pub session: u32,
    /// Whether the user may choose it.
    pub selectable: bool,
    /// Whether the user gets it for choosing its parent.
    pub bond: bool,
}

/// The lines of a table of related sessions (malformed ones skipped, at most
/// `MAX_SESSION_LINES`; other processes write the file).
pub fn parse_session_table(bytes: &[u8]) -> Vec<SessionLine> {
    let text = String::from_utf8_lossy(bytes);
    text.lines().filter_map(|l| {
        let f: Vec<u64> = l.split(' ').map(|n| n.parse().ok()).collect::<Option<_>>()?;
        let [pp, ps, parent_session, cp, cs, session, selectable @ 0..=1, bond @ 0..=1] = f[..] else { return None };
        let small = |n: u64| u32::try_from(n).ok();
        Some(SessionLine {
            parent: Identity { pid: small(pp)?, start: ps }, parent_session: small(parent_session)?,
            child: Identity { pid: small(cp)?, start: cs }, session: small(session)?,
            selectable: selectable == 1, bond: bond == 1,
        })
    }).take(MAX_SESSION_LINES).collect()
}

/// The table holding `lines`.
pub fn format_session_table(lines: &[SessionLine]) -> Vec<u8> {
    lines.iter().map(|l| format!("{} {} {} {} {} {} {} {}\n", l.parent.pid, l.parent.start, l.parent_session, l.child.pid, l.child.start,
                                 l.session, u8::from(l.selectable), u8::from(l.bond)))
        .collect::<String>().into_bytes()
}

// ── The session's shared-memory table (`shared_arena.rs`, ADR-0049) ──────
// Round seven K2: its codec here, so the fuzz target reaches it.

/// Page size of the arena's blocks.
pub const ARENA_PAGE: u32 = 4096;
/// Most blocks the arena holds.
pub const MAX_SHARED_BLOCKS: usize = 1024;
/// Most processes holding one block.
pub const MAX_HOLDERS: usize = 64;
/// Longest block name, in bytes (UTF-8 of the upper-case name).
pub const MAX_NAME_BYTES: usize = 255;
/// First line of a table.
pub const ARENA_HEADER: &str = "warpine-shmem 3";
/// Most runs of committed pages in one block.
pub const MAX_COMMIT_RUNS: usize = 256;
/// The name prefix of named shared memory.
pub const SHAREMEM_PREFIX: &str = "\\SHAREMEM\\";

/// What a table's blocks must keep within: the arena's size, the flags a
/// block may carry, the highest OS/2 process id (the loader's constants).
#[derive(Debug, Clone, Copy)]
pub struct ArenaBounds {
    pub arena_size: u32,
    pub flags: u32,
    pub max_pid: u32,
}

/// A shared block: where it is in the arena, its flags, its name and the
/// processes holding it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArenaBlock {
    /// Bytes from `SHARED_ARENA_BASE`, page aligned.
    pub offset: u32,
    /// Bytes, a whole number of pages.
    pub size: u32,
    /// `DosAllocSharedMem` flags.
    pub flags: u32,
    /// Upper-case `\SHAREMEM\…` name.
    pub name: Option<String>,
    /// OS/2 process ids, sorted, no duplicates, never empty.
    pub holders: Vec<u32>,
    /// The holders that may only read it (they got or were given it
    /// without `PAG_WRITE`): sorted, each one a holder.
    pub read_only: Vec<u32>,
    /// The committed pages (ADR-0247): runs of a first page, counted from
    /// the block's start, and a number of pages, in order and apart.
    pub committed: Vec<(u32, u32)>,
}

/// Which arena a table belongs to: its memfd's device and inode.
pub type ArenaId = (u64, u64);

/// The session's shared blocks, by offset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArenaTable {
    pub arena: Option<ArenaId>,
    pub blocks: Vec<ArenaBlock>,
}
pub fn hex_name(name: &str) -> String {
    name.bytes().fold(String::with_capacity(name.len() * 2), |mut s, b| {
        let _ = std::fmt::Write::write_fmt(&mut s, format_args!("{b:02x}"));
        s
    })
}

pub fn unhex_name(text: &str) -> Option<String> {
    if !text.len().is_multiple_of(2) || text.len() > 2 * MAX_NAME_BYTES || text.is_empty() { return None; }
    let bytes: Option<Vec<u8>> = (0..text.len()).step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect();
    let name = String::from_utf8(bytes?).ok()?;
    valid_shmem_name(&name).then_some(name)
}

/// Whether `name` is an upper-case `\SHAREMEM\…` name within the bounds.
pub fn valid_shmem_name(name: &str) -> bool {
    name.len() <= MAX_NAME_BYTES && name.len() > SHAREMEM_PREFIX.len()
        && name.starts_with(SHAREMEM_PREFIX) && name.to_ascii_uppercase() == name
        && !name.chars().any(char::is_control)
}

pub fn hex_u32(s: &str) -> Option<u32> {
    (!s.is_empty() && s.len() <= 8 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(s, 16).ok()).flatten()
}

pub fn dec_u64(s: &str) -> Option<u64> {
    (!s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok()).flatten()
}

impl ArenaBlock {
    /// One line of the table, within `bounds`.
    pub fn decode(line: &str, bounds: &ArenaBounds) -> Option<ArenaBlock> {
        let mut parts = line.split(' ');
        let offset = hex_u32(parts.next()?)?;
        let size = hex_u32(parts.next()?)?;
        let flags = hex_u32(parts.next()?)?;
        let name = match parts.next()? {
            "-" => None,
            h => Some(unhex_name(h)?),
        };
        let holders_text = parts.next()?;
        let committed_text = parts.next()?;
        if parts.next().is_some() { return None; }
        let mut holders = Vec::new();
        let mut read_only = Vec::new();
        for h in holders_text.split(',') {
            // `12` holds the block with its access; `12r` may only read it.
            let (h, reads) = h.strip_suffix('r').map_or((h, false), |h| (h, true));
            let pid = u32::try_from(dec_u64(h)?).ok()?;
            if pid == 0 || pid > bounds.max_pid || holders.len() >= MAX_HOLDERS { return None; }
            holders.push(pid);
            if reads { read_only.push(pid); }
        }
        holders.sort_unstable();
        holders.dedup();
        read_only.sort_unstable();
        read_only.dedup();
        let end = offset.checked_add(size)?;
        if !offset.is_multiple_of(ARENA_PAGE) || size == 0 || !size.is_multiple_of(ARENA_PAGE)
            || end > bounds.arena_size || flags & !bounds.flags != 0 {
            return None;
        }
        let committed = Self::decode_runs(committed_text, size / ARENA_PAGE)?;
        Some(ArenaBlock { offset, size, flags, name, holders, read_only, committed })
    }

    /// `first:count,…` (hexadecimal; `-`: none) within `pages`.
    fn decode_runs(text: &str, pages: u32) -> Option<Vec<(u32, u32)>> {
        let mut runs = Vec::new();
        if text == "-" { return Some(runs); }
        let mut free_from = 0;
        for run in text.split(',') {
            let (first, count) = run.split_once(':')?;
            let (first, count) = (hex_u32(first)?, hex_u32(count)?);
            let end = first.checked_add(count)?;
            // Apart: runs that touch are one.
            if count == 0 || end > pages || first < free_from || runs.len() >= MAX_COMMIT_RUNS { return None; }
            runs.push((first, count));
            free_from = end + 1;
        }
        Some(runs)
    }

    /// How many of the `count` pages from page `first` on are committed.
    pub fn committed_in(&self, first: u32, count: u32) -> u32 {
        let end = first.saturating_add(count);
        self.committed.iter().map(|&(a, n)| (a + n).min(end).saturating_sub(a.max(first))).sum()
    }

    /// Commit the `count` pages from page `first` on, which are in the
    /// block. False, and nothing changed: more runs than a block may have.
    pub fn commit(&mut self, first: u32, count: u32) -> bool {
        let (mut start, mut end) = (first, first + count);
        let mut runs: Vec<(u32, u32)> = Vec::with_capacity(self.committed.len() + 1);
        for &(a, n) in &self.committed {
            if a + n < start || a > end { runs.push((a, n)); } else { (start, end) = (start.min(a), end.max(a + n)); }
        }
        if runs.len() >= MAX_COMMIT_RUNS { return false; }
        runs.push((start, end - start));
        runs.sort_unstable();
        self.committed = runs;
        true
    }

    /// Its line, appended to `out`.
    pub fn encode(&self, out: &mut String) {
        let name = self.name.as_deref().map_or_else(|| "-".to_string(), hex_name);
        let holders: Vec<String> = self.holders.iter()
            .map(|p| if self.read_only.contains(p) { format!("{p}r") } else { p.to_string() }).collect();
        let runs: Vec<String> = self.committed.iter().map(|(a, n)| format!("{a:x}:{n:x}")).collect();
        let runs = if runs.is_empty() { "-".to_string() } else { runs.join(",") };
        let _ = std::fmt::Write::write_fmt(out, format_args!("{:x} {:x} {:x} {} {} {runs}\n", self.offset, self.size, self.flags, name, holders.join(",")));
    }
}

impl ArenaTable {
    /// The table in `bytes`: malformed lines, blocks outside the arena,
    /// overlapping ones and duplicate names are dropped.
    pub fn decode(bytes: &[u8], bounds: &ArenaBounds) -> ArenaTable {
        let mut table = ArenaTable::default();
        let Ok(text) = std::str::from_utf8(bytes) else { return table };
        let mut lines = text.lines();
        let Some(header) = lines.next() else { return table };
        let mut head = header.split(' ');
        if head.next() != Some("warpine-shmem") || head.next() != Some("3") { return table; }
        table.arena = match (head.next().and_then(dec_u64), head.next().and_then(dec_u64), head.next()) {
            (Some(dev), Some(ino), None) => Some((dev, ino)),
            _ => None,
        };
        let mut blocks: Vec<ArenaBlock> = lines.take(MAX_SHARED_BLOCKS).filter_map(|l| ArenaBlock::decode(l, bounds)).collect();
        blocks.sort_by_key(|b| b.offset);
        let mut names = std::collections::HashSet::new();
        for b in blocks {
            let overlaps = table.blocks.last().is_some_and(|last| last.offset + last.size > b.offset);
            let dup = b.name.as_ref().is_some_and(|n| !names.insert(n.clone()));
            if !overlaps && !dup {
                table.blocks.push(b);
            }
        }
        table
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = String::from(ARENA_HEADER);
        if let Some((dev, ino)) = self.arena {
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!(" {dev} {ino}"));
        }
        out.push('\n');
        for b in &self.blocks {
            b.encode(&mut out);
        }
        out.into_bytes()
    }
}

/// The most services taken from the record.
pub const MAX_SERVICE_ENTRIES: usize = 512;

/// A service in the service manager's record (`services.running`,
/// `services/record.rs`, ADR-0223).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceEntry {
    pub name: String,
    /// Its process; `None`: it waits to start again.
    pub process: Option<Identity>,
    /// It is not started again when it ends: its stop was asked for, or a
    /// program started from outside is it.
    pub last: bool,
}

/// The service manager's record: itself and what it looks after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceRecord {
    pub manager: Identity,
    pub services: Vec<ServiceEntry>,
}

impl ServiceRecord {
    pub fn text(&self) -> String {
        let mut out = format!("manager {} {}\n", self.manager.pid, self.manager.start);
        for e in &self.services {
            out += &match e.process {
                Some(p) => format!("{} {} {} {}\n", if e.last { "last" } else { "run" }, p.pid, p.start, e.name),
                None => format!("again {}\n", e.name),
            };
        }
        out
    }

    pub fn parse(text: &str) -> Option<ServiceRecord> {
        fn process(rest: &str) -> Option<(Identity, &str)> {
            let (pid, rest) = rest.split_once(' ')?;
            let (start, rest) = rest.split_once(' ').unwrap_or((rest, ""));
            Some((Identity { pid: pid.parse().ok()?, start: start.parse().ok()? }, rest))
        }
        let mut lines = text.lines();
        let (manager, _) = process(lines.next()?.strip_prefix("manager ")?)?;
        let services = lines.filter_map(|l| {
            let (name, process, last) = match l.split_once(' ')? {
                (word @ ("run" | "last"), rest) => process(rest).map(|(p, name)| (name, Some(p), word == "last"))?,
                ("again", name) => (name, None, false),
                _ => return None,
            };
            // No service's name has a control character; one ending in CR
            // would not read back as itself.
            (!name.is_empty() && !name.contains(char::is_control)).then(|| ServiceEntry { name: name.to_string(), process, last })
        }).take(MAX_SERVICE_ENTRIES).collect();
        Some(ServiceRecord { manager, services })
    }
}

#[cfg(test)]
mod tests {

    /// The slots' copies of Warpine's constants are the same values, and
    /// their attribute check is `ipc::check_mux_attr`'s (round four).
    #[test]
    fn a_session_table_is_read_back_and_a_wrong_line_left_out() {
        let line = SessionLine { parent: Identity { pid: 4, start: u64::MAX }, parent_session: 4, child: Identity { pid: 9, start: 2 }, session: 300,
                                 selectable: false, bond: true };
        let text = format_session_table(&[line, line]);
        assert_eq!(parse_session_table(&text), [line, line]);
        assert_eq!(parse_session_table(b"1 2 3 4 5 6 1 1\n1 2 3 4 5 6 2 1\n1 2 3 4 5 6 1\n1 2 3 4 5 6 1 1 1\nx\n4294967296 2 3 4 5 6 1 1\n").len(), 1);
        let most = SessionLine { parent: Identity { pid: u32::MAX, start: u64::MAX }, parent_session: u32::MAX, child: Identity { pid: u32::MAX, start: u64::MAX },
                                 session: u32::MAX, ..line };
        assert!(format_session_table(&[most]).len() <= MAX_SESSION_LINE);
    }

    #[test]
    fn the_slot_constants_are_warpines() {
        use super::super::constants as c;
        assert_eq!((SEM32_PREFIX, MAX_MUXWAIT_SEMS, MAX_EVENT_POSTS, MAX_SEM_OPENS, MAX_SEM_REQUESTS),
                   (c::SEM32_PREFIX, c::MAX_MUXWAIT_SEMS, c::MAX_EVENT_POSTS, c::MAX_SEM_OPENS, c::MAX_SEM_REQUESTS));
        assert_eq!((DC_SEM_SHARED, DCMW_WAIT_ANY, DCMW_WAIT_ALL), (c::DC_SEM_SHARED, c::DCMW_WAIT_ANY, c::DCMW_WAIT_ALL));
        assert_eq!((SHARED_SEM_BIT, MAX_SHARED_SEMS), (super::super::shared_sem::SHARED_SEM_BIT, super::super::shared_sem::MAX_SHARED_SEMS));
        for attr in 0..64 {
            assert_eq!(mux_attr_ok(attr), super::super::ipc::check_mux_attr(attr).is_ok(), "{attr:#x}");
        }
    }

    /// A slot that decodes encodes to bytes that decode to it again.
    #[test]
    fn slots_round_trip() {
        let s = Slot { generation_no: 3, attr: 0, name: Some("\\SEM32\\X".into()),
                       state: State::Event { post_count: 2, epoch: 0, passes: 0, waiting: Vec::new() },
                       openers: vec![(Proc { os2pid: 5, host: Identity { pid: 99, start: 7 } }, 1)] };
        assert_eq!(Slot::decode(&s.encode()), Some(s));
        assert_eq!(Slot::decode(&[0u8; SLOT_BYTES]), None, "free");
    }

    use super::*;

    #[test]
    fn queue_requests_round_trip_and_refuse_junk() {
        let r = QueueRequest { op: OP_WRITE, event: 1, len: 2, addr: 3, priority: 4, serial: u64::MAX - 5, name: "\\QUEUES\\A".into() };
        assert_eq!(QueueRequest::decode(&r.encode()), Some(r.clone()));
        let mut bad = r.encode();
        bad[0] = 9;
        assert_eq!(QueueRequest::decode(&bad), None, "an unknown operation");
        assert_eq!(QueueRequest::decode(&r.encode()[..REQUEST_HEAD]), None, "cut short");
        let other = QueueRequest { name: "\\PIPE\\A".into(), ..r };
        assert_eq!(QueueRequest::decode(&other.encode()), None, "not a queue's name");
    }

    #[test]
    fn thread_records_round_trip_within_their_bounds() {
        let r = ThreadRecord { pid: 42, start: 1234, threads: 3, os2pid: 7 };
        assert_eq!(ThreadRecord::decode(r.encode().as_bytes(), 4095, 0xFFFF), Some(r));
        assert_eq!(ThreadRecord::decode(b"42 1234 3 7", 4095, 0xFFFF), None, "no newline");
        assert_eq!(ThreadRecord::decode(b"0 1 1 1\n", 4095, 0xFFFF), None, "pid 0");
        assert_eq!(ThreadRecord::decode(b"42 1 5000 1\n", 4095, 0xFFFF), None, "too many threads");
        assert_eq!(ThreadRecord::decode(b"42 1 1 1 9\n", 4095, 0xFFFF), None, "a field more");
        assert_eq!(parse_stat(b"7 (a) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 99 x"), Some(99));
        assert_eq!(parse_stat(b"7 (a) Z 1"), None, "a zombie");
    }
}
