// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Shared semaphores across the Warpine processes of a session (ADR-0050).
//!
//! Event, mutex and muxwait semaphores that are named (`\SEM32\…`) or
//! created with `DC_SEM_SHARED` live in a segment all processes of a session map: a
//! sealed `memfd` of `SEGMENT_BYTES` (the first process makes it, children
//! inherit it through `WARPINE_SEM_FD`, as the shared arena,
//! `shared_arena.rs`). Unlike the arena it is **not** in guest memory: only
//! Warpine's host code reads and writes it.
//!
//! - The segment is a header (magic, version, the generation word) and
//!   `MAX_SHARED_SEMS` fixed slots. A slot holds one semaphore: kind,
//!   generation, flags, name, event post count, mutex owner or muxwait
//!   list, and the processes that opened it with their counts.
//! - A shared semaphore's handle is `SHARED_SEM_BIT | generation_no << 16 | slot`, the
//!   same value in every process (a handle passed to another process opens
//!   it there). Freeing a slot moves its generation on, so an old handle
//!   does not reach a new semaphore.
//! - Every look and change happens under one lock: an in-process mutex and
//!   an open-file-description lock (`F_OFD_SETLKW`) on this process's own
//!   description of the memfd (opened through `/proc/self/fd`). The kernel
//!   drops the lock of a process that dies, so a killed process cannot
//!   leave the segment locked.
//! - Waiters sleep on the header's generation word with a non-private futex;
//!   every change moves it on and wakes them all, in every process, and
//!   they look again (and every `SEM_POLL` anyway, for their stop
//!   conditions).
//! - A process is identified by its OS/2 id and its host identity (pid and
//!   start time). A mutex whose owning process is gone is in the
//!   owner-died state; openers that are gone are dropped; a semaphore no
//!   live process has open is deleted. The ending process does that for
//!   itself; a killed one is noticed by the next process that looks.
//!
//! Everything read from a slot is checked: kinds, lengths and counts are
//! bounded, names must be `\SEM32\` names; a slot that does not parse is
//! free. A process of the same user could still write nonsense into the
//! segment; that can make semaphores misbehave but never makes Warpine
//! read or write outside it.
//!
//! A shared muxwait list holds shared events or mutexes only, by handle; a
//! member is looked up whoever has it open, so a process that opened the
//! list waits on members it never opened itself (Warpine's reading,
//! unverified). A private muxwait list can hold shared semaphores too
//! (`ipc.rs`).

use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use log::warn;

use super::constants::*;
use super::ipc::{check_mux_attr, check_mux_records, EventSemaphore, MuxSeen, Waiters, MuxWaitRecord, SemKind};
// The slots' codec, decoded alone (round four, fuzzed as `session_records`).
pub use super::session_records::{valid_name, Owner, Proc, Slot, State, MAX_OPENERS};
use super::session_records::{get_u32, put_u32, KIND_FREE, SLOT_BYTES};
#[cfg(test)]
use super::session_records::{KIND_MUXWAIT, NAME_AT, RECORDS_AT, RECORD_BYTES};
use super::mutex_ext::MutexExt;
use super::session_threads::Identity;

/// The descriptor of the session's semaphore segment a child inherits.
pub const SEM_FD_ENV: &str = "WARPINE_SEM_FD";
/// The bit that marks a shared semaphore's handle.
pub const SHARED_SEM_BIT: u32 = 0x8000_0000;
/// Semaphores the segment holds: the system-wide limit of the Control
/// Program Guide (64K shared semaphores); a handle's low 16 bits.
pub const MAX_SHARED_SEMS: usize = 65536;
/// The most shared semaphores one process may hold open (ADR-0193 rule 7:
/// one process, a package's too, filled every slot of the session).
/// Warpine's own limit, unverified.
pub const MAX_SHARED_SEMS_PER_PROCESS: usize = 8192;
/// The used-slot bitmap (a bit per slot, set while it holds a semaphore)
/// after the header's first page: scans visit only slots in use, so the
/// sparse memfd's other pages are never touched.
const BITMAP_AT: usize = 4096;
const HEADER_BYTES: usize = BITMAP_AT + MAX_SHARED_SEMS / 8;
pub const SEGMENT_BYTES: usize = HEADER_BYTES + MAX_SHARED_SEMS * SLOT_BYTES;
const _: () = assert!(HEADER_BYTES.is_multiple_of(4096));
const MAGIC: u32 = 0x4D45_5357; // "WSEM"
/// 3: 64K slots of 4 KB and the used-slot bitmap; 4: OS/2 1.x system
/// semaphores; 5: the session clock's offset; 6: without 4's semaphores
/// (ADR-0220); 7: who waits for an event, a dead owner's requests.
const VERSION: u32 = 7;
/// Offset of the generation word in the header.
const GENERATION_AT: usize = 8;
/// Offset of the session clock's offset from the host's, in milliseconds
/// (an `i64`, `clock.rs`, ADR-0039 addendum): `DosSetDateTime` in one
/// process moves the clock of every process of the session.
const CLOCK_AT: usize = 16;
/// Offset of the slot cursor in the header: where the next slot search
/// starts, so slots are taken round-robin and a freed slot's handle comes
/// back only after every other slot's (ADR-0193 rule 2). Programs of an
/// older Warpine ignore it.
const CURSOR_AT: usize = 24;
const _: () = assert!(CURSOR_AT >= CLOCK_AT + 8 && CURSOR_AT + 4 <= BITMAP_AT);
const _: () = assert!(CLOCK_AT.is_multiple_of(8) && CLOCK_AT >= GENERATION_AT + 4);

impl Slot {
    pub fn kind(&self) -> SemKind {
        match self.state {
            State::Event { .. } => SemKind::Event,
            State::Mutex { .. } => SemKind::Mutex,
            State::MuxWait { .. } => SemKind::MuxWait,
        }
    }

    fn opens_of(&self, os2pid: u32) -> u32 {
        self.openers.iter().find(|(p, _)| p.os2pid == os2pid).map_or(0, |&(_, c)| c)
    }

    /// Drop openers that are not alive and mark a mutex whose owner is not
    /// alive as owner-died. False when no opener is left.
    pub fn sweep(&mut self, alive: &dyn Fn(Identity) -> bool) -> bool {
        self.openers.retain(|(p, _)| alive(p.host));
        if let State::Mutex { owner, died, .. } = &mut self.state
            && let Some(o) = *owner && !alive(o.proc.host) {
            *died = Some((o.proc.os2pid, o.tid));
            *owner = None;
        }
        self.forget_waiting_that_left();
        !self.openers.is_empty()
    }

    /// The threads of a process that is no opener any more do not wait.
    fn forget_waiting_that_left(&mut self) {
        let openers = &self.openers;
        if let State::Event { waiting, .. } = &mut self.state
            && !waiting.iter().all(|(pid, _)| openers.iter().any(|(p, _)| p.os2pid == *pid)) {
            waiting.retain(|(pid, _)| openers.iter().any(|(p, _)| p.os2pid == *pid));
            self.with_event(|e| e.left());
        }
    }

    /// One more thread of process `os2pid` waits, or (`left`) one less.
    fn thread_waits(&mut self, os2pid: u32, left: bool) {
        let State::Event { waiting, .. } = &mut self.state else { return };
        match waiting.iter_mut().find(|(pid, _)| *pid == os2pid) {
            Some((_, n)) => *n = if left { n.saturating_sub(1) } else { *n + 1 },
            None if left => {}
            None => waiting.push((os2pid, 1)),
        }
        waiting.retain(|&(_, n)| n > 0);
        self.with_event(|e| e.left());
    }

    /// The event's post / reset / consume logic (`ipc::EventSemaphore`).
    fn with_event<R>(&mut self, f: impl FnOnce(&mut EventSemaphore) -> R) -> Option<R> {
        let State::Event { post_count, epoch, passes, waiting } = &mut self.state else { return None };
        let mut e = EventSemaphore::new(false, self.attr);
        (e.post_count, e.epoch, e.passes) = (*post_count, *epoch, *passes);
        e.waiters = waiting.iter().map(|&(_, n)| n).fold(0, u32::saturating_add);
        let r = f(&mut e);
        (*post_count, *epoch, *passes) = (e.post_count, e.epoch, e.passes);
        Some(r)
    }

    /// Whether thread `who` can take the mutex without waiting.
    pub fn mutex_available(&self, who: Owner) -> bool {
        match &self.state {
            State::Mutex { owner, died, .. } => died.is_some() || owner.is_none_or(|o| o == who),
            State::Event { .. } | State::MuxWait { .. } => false,
        }
    }

    /// Whether `who` owns the mutex with `MAX_SEM_REQUESTS` requests: one
    /// more is refused.
    pub fn mutex_requests_full(&self, who: Owner) -> bool {
        matches!(&self.state, State::Mutex { owner: Some(o), count, died: None }
                 if *o == who && *count >= MAX_SEM_REQUESTS)
    }

    /// Take (or take again) the mutex for `who`, which must be available.
    /// True when its last owner had died; `ERROR_TOO_MANY_SEM_REQUESTS`
    /// when `who` holds the most requests (code review 2026-12-04: the
    /// count grew without bound).
    pub fn mutex_acquire(&mut self, who: Owner) -> Result<bool, u32> {
        if self.mutex_requests_full(who) { return Err(ERROR_TOO_MANY_SEM_REQUESTS); }
        let State::Mutex { owner, count, died } = &mut self.state else { return Ok(false) };
        if died.take().is_some() {
            *owner = Some(who);
            *count = 1;
            return Ok(true);
        }
        if *owner != Some(who) {
            *owner = Some(who);
            *count = 1;
            return Ok(false);
        }
        *count += 1;
        Ok(false)
    }
}

/// The kinds a slot can hold.
const ALL_KINDS: [SemKind; 3] = [SemKind::Event, SemKind::Mutex, SemKind::MuxWait];

/// The handle of slot `i` with generation `generation_no`.
pub fn handle(i: usize, generation_no: u32) -> u32 {
    SHARED_SEM_BIT | ((generation_no & 0x7FFF) << 16) | i as u32
}

/// Whether `h` is a shared semaphore's handle.
pub fn is_shared(h: u32) -> bool { h & SHARED_SEM_BIT != 0 }

/// The slot index of `h`, when it could be one.
fn slot_of(h: u32) -> Option<usize> {
    let i = (h & 0xFFFF) as usize;
    (is_shared(h) && i < MAX_SHARED_SEMS).then_some(i)
}

// ── The segment ──────────────────────────────────────────────────────────

/// The seals the segment's memfd carries.
const SEALS: libc::c_int = libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;

/// The longest a program's semaphore call waits for the session's segment
/// lock, which other processes hold (ADR-0193 addendum, round three;
/// unverified, Warpine's own), and the steps it looks in.
const SEGMENT_LOCK_BOUND: std::time::Duration =
    std::time::Duration::from_millis(if cfg!(test) { 200 } else { 10_000 });
const SEGMENT_LOCK_STEP: std::time::Duration = std::time::Duration::from_millis(5);

/// This process's view of the session's semaphore segment.
pub struct SharedSems {
    base: *mut u8,
    fd: OwnedFd,
    /// This process's own open file description, for the OFD lock.
    lock_fd: OwnedFd,
    /// Threads of this process: one at a time under the OFD lock.
    exclusive: Mutex<()>,
    /// Threads of this process blocked on each shared semaphore
    /// (`ERROR_SEM_BUSY` is about this process's threads).
    waiters: Mutex<HashMap<u32, u32>>,
    me: Proc,
    alive: Box<dyn Fn(Identity) -> bool + Send + Sync>,
    /// The semaphores this process holds open (it is among their openers),
    /// for [`MAX_SHARED_SEMS_PER_PROCESS`]; changed under the segment's
    /// lock.
    held: std::sync::atomic::AtomicUsize,
}

// SAFETY: `base` points at a shared mapping of `SEGMENT_BYTES` that lives as
// long as the value (unmapped in Drop). It is only read and written through
// bounds-checked copies under the lock, and the generation word through an
// `AtomicU32`; nothing hands out references into it.
unsafe impl Send for SharedSems {}
unsafe impl Sync for SharedSems {}

impl Drop for SharedSems {
    fn drop(&mut self) {
        // SAFETY: unmapping exactly the mapping made in `map`.
        unsafe { libc::munmap(self.base as *mut libc::c_void, SEGMENT_BYTES); }
    }
}

/// The view of the segment while it is locked.
pub struct Locked<'a> {
    sems: &'a SharedSems,
    changed: bool,
}

impl Locked<'_> {
    fn raw(&self, i: usize) -> [u8; SLOT_BYTES] {
        let mut b = [0u8; SLOT_BYTES];
        assert!(i < MAX_SHARED_SEMS);
        // SAFETY: slot `i` lies inside the mapping (i < MAX_SHARED_SEMS);
        // the bytes are copied out, no reference is kept.
        unsafe { std::ptr::copy_nonoverlapping(self.sems.base.add(HEADER_BYTES + i * SLOT_BYTES), b.as_mut_ptr(), SLOT_BYTES); }
        b
    }

    fn put_raw(&mut self, i: usize, b: &[u8; SLOT_BYTES]) {
        assert!(i < MAX_SHARED_SEMS);
        // SAFETY: as in `raw`, copying in.
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), self.sems.base.add(HEADER_BYTES + i * SLOT_BYTES), SLOT_BYTES); }
        self.changed = true;
    }

    /// Word `w` of the used-slot bitmap.
    fn used_word(&self, w: usize) -> u64 {
        assert!(w < MAX_SHARED_SEMS / 64);
        // SAFETY: the word lies inside the header (w < MAX_SHARED_SEMS / 64);
        // it is copied out.
        unsafe { std::ptr::read_unaligned(self.sems.base.add(BITMAP_AT + w * 8) as *const u64) }
    }

    fn set_used(&mut self, i: usize, used: bool) {
        let (w, bit) = (i / 64, 1u64 << (i % 64));
        let v = if used { self.used_word(w) | bit } else { self.used_word(w) & !bit };
        // SAFETY: as in `used_word`, writing.
        unsafe { std::ptr::write_unaligned(self.sems.base.add(BITMAP_AT + w * 8) as *mut u64, v); }
        self.changed = true;
    }

    fn is_used(&self, i: usize) -> bool { self.used_word(i / 64) & (1u64 << (i % 64)) != 0 }

    /// The slots marked used, in order.
    fn used(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for w in 0..MAX_SHARED_SEMS / 64 {
            let mut v = self.used_word(w);
            while v != 0 {
                out.push(w * 64 + v.trailing_zeros() as usize);
                v &= v - 1;
            }
        }
        out
    }

    /// The next slot not marked used, from the header's cursor on,
    /// wrapping (round-robin, ADR-0193 rule 2); the cursor moves past it.
    /// Under the segment's lock.
    fn next_free(&self) -> Option<usize> {
        let cursor = self.sems.cursor_word();
        let start = cursor.load(std::sync::atomic::Ordering::Relaxed) as usize % MAX_SHARED_SEMS;
        let i = (0..MAX_SHARED_SEMS).map(|k| (start + k) % MAX_SHARED_SEMS).find(|&i| !self.is_used(i))?;
        cursor.store(((i + 1) % MAX_SHARED_SEMS) as u32, std::sync::atomic::Ordering::Relaxed);
        Some(i)
    }

    /// Slot `i` (`None`: free, unmarked or malformed).
    pub fn slot(&self, i: usize) -> Option<Slot> {
        if !self.is_used(i) { return None; }
        Slot::decode(&self.raw(i))
    }

    /// The used slot named `name`.
    fn by_name(&self, name: &str) -> Option<(usize, Slot)> {
        self.used().into_iter().find_map(|i| self.slot(i).filter(|s| s.name.as_deref() == Some(name)).map(|s| (i, s)))
    }

    /// Sweep slot `i` alone (`Slot::sweep`): `None` when it is (now) free.
    fn sweep_one(&mut self, i: usize) -> Option<Slot> {
        let Some(mut s) = self.slot(i) else {
            if self.is_used(i) { self.free(i); }
            return None;
        };
        let before = s.clone();
        if !s.sweep(&*self.sems.alive) {
            self.free(i);
            return None;
        }
        if s != before { self.put(i, &s); }
        Some(s)
    }

    /// The generation of slot `i`, free or not.
    fn slot_gen(&self, i: usize) -> u32 { get_u32(&self.raw(i), 4) }

    pub fn put(&mut self, i: usize, slot: &Slot) {
        self.put_raw(i, &slot.encode());
        self.set_used(i, true);
    }

    /// [`Self::put`] of what no waiter looks at: none is woken.
    fn put_quietly(&mut self, i: usize, slot: &Slot) {
        let changed = self.changed;
        self.put(i, slot);
        self.changed = changed;
    }

    /// Free slot `i`: a new generation, so its handles are dead.
    pub fn free(&mut self, i: usize) {
        let mut b = [0u8; SLOT_BYTES];
        put_u32(&mut b, 0, KIND_FREE);
        put_u32(&mut b, 4, self.slot_gen(i).wrapping_add(1) & 0x7FFF);
        self.put_raw(i, &b);
        self.set_used(i, false);
    }

    /// The semaphore behind handle `h` of kind `kind`.
    pub fn by_handle(&self, h: u32, kind: SemKind) -> Option<(usize, Slot)> {
        let i = slot_of(h)?;
        let s = self.slot(i)?;
        (handle(i, s.generation_no) == h && s.kind() == kind).then_some((i, s))
    }

    /// Sweep every semaphore (see `Slot::sweep`); those left without
    /// openers are deleted.
    pub fn sweep(&mut self) {
        for i in self.used() {
            self.sweep_one(i);
        }
    }

    /// Mark a change the waiters must look at (without one).
    pub fn touch(&mut self) { self.changed = true; }
}

impl SharedSems {
    /// A new segment for the first process of a session.
    pub fn create(me: Proc) -> std::io::Result<SharedSems> {
        // SAFETY: a NUL-terminated literal; no other preconditions.
        let raw = unsafe { libc::memfd_create(c"warpine-semaphores".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
        if raw < 0 { return Err(std::io::Error::last_os_error()); }
        // SAFETY: a new descriptor nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let file = std::fs::File::from(fd);
        file.set_len(SEGMENT_BYTES as u64)?;
        let fd = OwnedFd::from(file);
        // SAFETY: fcntl on a descriptor this function owns.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_ADD_SEALS, SEALS) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let sems = Self::map(fd, me)?;
        // SAFETY: the header lies inside the mapping; nobody else has it yet.
        unsafe {
            std::ptr::write_unaligned(sems.base as *mut u32, MAGIC);
            std::ptr::write_unaligned(sems.base.add(4) as *mut u32, VERSION);
        }
        Ok(sems)
    }

    /// The slot cursor (`CURSOR_AT`).
    fn cursor_word(&self) -> &std::sync::atomic::AtomicU32 {
        // SAFETY: CURSOR_AT + 4 lies inside the header of the mapping
        // (asserted), which lives as long as `self`; the mapping is
        // page-aligned, so the word is 4-aligned; `AtomicU32` has the layout
        // of a `u32`, and every access to the word is atomic.
        unsafe { &*(self.base.add(CURSOR_AT) as *const std::sync::atomic::AtomicU32) }
    }

    /// The session clock's offset word (`CLOCK_AT`).
    pub fn clock_word(&self) -> &AtomicI64 {
        // SAFETY: CLOCK_AT + 8 lies inside the header of the mapping, which
        // lives as long as `self`; the mapping is page-aligned, so the word
        // is 8-aligned; `AtomicI64` has the layout of an `i64`, and every
        // access to the word is atomic, also from other processes.
        unsafe { &*(self.base.add(CLOCK_AT) as *const AtomicI64) }
    }

    /// The segment a parent passed in `WARPINE_SEM_FD` (`Ok(None)`: none).
    pub fn from_env(me: Proc) -> std::io::Result<Option<SharedSems>> {
        let Some(text) = std::env::var_os(SEM_FD_ENV) else { return Ok(None) };
        let fd = text.to_str().and_then(|s| s.parse::<RawFd>().ok()).filter(|&n| n > 2)
            .ok_or_else(|| std::io::Error::other("malformed WARPINE_SEM_FD"))?;
        // SAFETY: fcntl on any number is safe; it fails for a closed one.
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 { return Err(std::io::Error::last_os_error()); }
        // SAFETY: the descriptor is open and was handed to this process for
        // the segment alone; it is closed on exec again from here on.
        let fd = unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            OwnedFd::from_raw_fd(fd)
        };
        Self::from_fd(fd, me).map(Some)
    }

    /// `fd` as the session's segment, inherited or handed over by another
    /// process of the login (`segment_share.rs`): a sealed memfd of the
    /// segment's size whose header has the segment's magic and version.
    pub fn from_fd(fd: OwnedFd, me: Proc) -> std::io::Result<SharedSems> {
        let sems = Self::map(fd, me)?;
        // SAFETY: the header lies inside the mapping.
        let (magic, version) = unsafe {
            (std::ptr::read_unaligned(sems.base as *const u32), std::ptr::read_unaligned(sems.base.add(4) as *const u32))
        };
        if magic != MAGIC || version != VERSION {
            return Err(std::io::Error::other("not a semaphore segment"));
        }
        Ok(sems)
    }

    /// Check `fd` (a sealed memfd of the segment's size) and map it.
    fn map(fd: OwnedFd, me: Proc) -> std::io::Result<SharedSems> {
        // SAFETY: fcntl on a descriptor `fd` owns.
        let seals = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GET_SEALS) };
        let len = std::fs::File::from(fd.try_clone()?).metadata()?.len();
        if seals < 0 || seals & SEALS != SEALS || len != SEGMENT_BYTES as u64 {
            return Err(std::io::Error::other("the semaphore segment is not a sealed memfd of its size"));
        }
        let lock_fd = std::fs::OpenOptions::new().read(true).write(true)
            .open(format!("/proc/self/fd/{}", fd.as_raw_fd()))?;
        // SAFETY: a new shared mapping of the whole (sealed, so fixed-size)
        // file; the result is checked.
        let base = unsafe {
            libc::mmap(std::ptr::null_mut(), SEGMENT_BYTES, libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED, fd.as_raw_fd(), 0)
        };
        if base == libc::MAP_FAILED { return Err(std::io::Error::last_os_error()); }
        Ok(SharedSems {
            base: base as *mut u8, fd, lock_fd: OwnedFd::from(lock_fd),
            exclusive: Mutex::new(()), waiters: Mutex::new(HashMap::new()), me,
            alive: Box::new(super::session_threads::may_run),
            held: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// The same segment with another liveness test (unit tests).
    #[cfg(test)]
    fn with_alive(mut self, alive: impl Fn(Identity) -> bool + Send + Sync + 'static) -> Self {
        self.alive = Box::new(alive);
        self
    }

    pub fn me(&self) -> Proc { self.me }

    pub fn fd(&self) -> BorrowedFd<'_> { self.fd.as_fd() }

    fn generation_word(&self) -> &AtomicU32 {
        // SAFETY: the word is 4-byte aligned (the mapping is page aligned,
        // GENERATION_AT is a multiple of 4) and inside the mapping, which
        // lives as long as `self`; other processes use it atomically too.
        unsafe { &*(self.base.add(GENERATION_AT) as *const AtomicU32) }
    }

    /// The generation; read it before looking at the semaphores.
    pub fn generation(&self) -> u32 { self.generation_word().load(Ordering::SeqCst) }

    fn ofd_lock(&self, kind: libc::c_short) -> bool {
        self.ofd_lock_within(kind, None)
    }

    /// The segment's lock (or its release, `F_UNLCK`): waited for without
    /// end, or (`bound`) for at most that long, in steps, false when it
    /// did not come (ADR-0193 rule 5 and its addendum, round three).
    fn ofd_lock_within(&self, kind: libc::c_short, bound: Option<std::time::Duration>) -> bool {
        // SAFETY: flock is plain data; fcntl on a descriptor `self` owns.
        let mut fl: libc::flock = unsafe { std::mem::zeroed() };
        fl.l_type = kind;
        fl.l_whence = libc::SEEK_SET as libc::c_short;
        fl.l_start = 0;
        fl.l_len = 1;
        let started = std::time::Instant::now();
        let cmd = if bound.is_some() { libc::F_OFD_SETLK } else { libc::F_OFD_SETLKW };
        loop {
            // SAFETY: as above.
            let r = unsafe { libc::fcntl(self.lock_fd.as_raw_fd(), cmd, &fl) };
            if r == 0 { return true; }
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted { continue; }
            let busy = matches!(e.raw_os_error(), Some(libc::EAGAIN) | Some(libc::EACCES));
            match bound {
                Some(b) if busy && started.elapsed() < b => std::thread::sleep(SEGMENT_LOCK_STEP),
                _ => return false,
            }
        }
    }

    /// [`Self::with_lock`] for a program's call: the segment lock waited
    /// for at most `SEGMENT_LOCK_BOUND`, `ERROR_SEM_BUSY` when another
    /// process held it all that time (ADR-0193 addendum, round three).
    pub fn with_lock_bounded<R>(&self, f: impl FnOnce(&mut Locked) -> R) -> Result<R, u32> {
        // The in-process lock within the same bound: a thread ending holds
        // it across an unbounded wait (`with_lock`), and each bounded caller
        // across its own (round three's review).
        let started = std::time::Instant::now();
        // A short wait first, growing to SEGMENT_LOCK_STEP: two threads of
        // one process on one semaphore usually wait microseconds.
        let mut step = std::time::Duration::from_micros(50);
        let _g = loop {
            match self.exclusive.try_lock() {
                Ok(g) => break g,
                Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) if started.elapsed() < SEGMENT_LOCK_BOUND => {
                    std::thread::sleep(step);
                    step = (step * 2).min(SEGMENT_LOCK_STEP);
                }
                Err(std::sync::TryLockError::WouldBlock) => return Err(ERROR_SEM_BUSY),
            }
        };
        let left = SEGMENT_LOCK_BOUND.saturating_sub(started.elapsed());
        if !self.ofd_lock_within(libc::F_WRLCK as libc::c_short, Some(left)) {
            warn!("shared semaphores: the segment stayed locked by another process; the call gives up");
            return Err(ERROR_SEM_BUSY);
        }
        Ok(self.locked_run(f))
    }

    /// Run `f` with the segment locked; a change wakes every waiter. It
    /// waits without end: for what must happen (a thread's or a process's
    /// end); a program's calls use [`Self::with_lock_bounded`].
    pub fn with_lock<R>(&self, f: impl FnOnce(&mut Locked) -> R) -> R {
        let _g = self.exclusive.lock_or_recover();
        if !self.ofd_lock(libc::F_WRLCK as libc::c_short) {
            warn!("shared semaphores: cannot lock the segment: {}", std::io::Error::last_os_error());
        }
        self.locked_run(f)
    }

    /// `f` with the segment locked (by the caller, who holds `exclusive`),
    /// then unlocked; a change wakes every waiter.
    fn locked_run<R>(&self, f: impl FnOnce(&mut Locked) -> R) -> R {
        let mut l = Locked { sems: self, changed: false };
        let r = f(&mut l);
        let changed = l.changed;
        self.ofd_lock(libc::F_UNLCK as libc::c_short);
        if changed {
            self.generation_word().fetch_add(1, Ordering::SeqCst);
            self.notify();
        }
        r
    }

    /// Every waiter looks again, one about to sleep too.
    pub fn wake_waiters(&self) {
        self.generation_word().fetch_add(1, Ordering::SeqCst);
        self.notify();
    }

    /// Wake every waiter, in every process, to look again.
    pub fn notify(&self) {
        // SAFETY: a futex wake on the generation word of the shared mapping
        // (non-private: other processes wait on it).
        unsafe {
            libc::syscall(libc::SYS_futex, self.generation_word().as_ptr(), libc::FUTEX_WAKE, i32::MAX, 0, 0, 0);
        }
    }

    /// Sleep until the generation is no longer `seen`, a wake, or `timeout`.
    pub fn wait_change(&self, seen: u32, timeout: Duration) {
        let ts = libc::timespec {
            tv_sec: timeout.as_secs().min(i32::MAX as u64) as libc::time_t,
            tv_nsec: timeout.subsec_nanos() as libc::c_long,
        };
        // SAFETY: futex wait on the generation word with a valid timeout;
        // it returns at once when the word is not `seen` any more.
        unsafe {
            libc::syscall(libc::SYS_futex, self.generation_word().as_ptr(), libc::FUTEX_WAIT, seen,
                &ts as *const libc::timespec, 0, 0);
        }
    }

    /// Count a thread of this process among `h`'s waiters while the guard lives.
    pub fn waiting(&self, h: u32) -> Waiting<'_> {
        *self.waiters.lock_or_recover().entry(h).or_default() += 1;
        Waiting { sems: self, h }
    }

    fn local_waiters(&self, h: u32) -> u32 {
        self.waiters.lock_or_recover().get(&h).copied().unwrap_or(0)
    }

    // ── Calls ──

    /// A new semaphore held open by this process; its handle.
    pub fn create_sem(&self, name: Option<String>, attr: u32, state: State) -> Result<u32, u32> {
        self.with_lock_bounded(|l| {
            // Only the slots looked at are swept; the whole segment when
            // it is full.
            if let Some(n) = &name && let Some((i, _)) = l.by_name(n) && l.sweep_one(i).is_some() {
                return Err(ERROR_DUPLICATE_NAME);
            }
            if self.held.load(std::sync::atomic::Ordering::Relaxed) >= MAX_SHARED_SEMS_PER_PROCESS {
                return Err(ERROR_TOO_MANY_HANDLES);
            }
            let i = match l.next_free() {
                Some(i) => i,
                None => { l.sweep(); l.next_free().ok_or(ERROR_TOO_MANY_HANDLES)? }
            };
            let slot = Slot { generation_no: l.slot_gen(i), attr, name, state, openers: vec![(self.me, 1)] };
            l.put(i, &slot);
            self.held.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(handle(i, slot.generation_no))
        }).and_then(|r| r)
    }

    /// Whether a semaphore of any kind has the name.
    pub fn name_exists(&self, name: &str) -> Result<bool, u32> {
        // A segment too busy to look: ERROR_SEM_BUSY for the caller, not a
        // name taken or free (pre-release review of v0.0.37).
        self.with_lock_bounded(|l| l.by_name(name).is_some_and(|(i, _)| l.sweep_one(i).is_some()))
    }

    /// `DosOpen*Sem`: by `name` (canonical), else by handle `h`.
    pub fn open(&self, kind: SemKind, name: Option<&str>, h: u32) -> Result<u32, u32> {
        self.with_lock_bounded(|l| {
            let (i, mut s) = match name {
                Some(n) => l.by_name(n).filter(|(_, s)| s.kind() == kind)
                    .and_then(|(i, _)| Some((i, l.sweep_one(i)?)))
                    .ok_or(ERROR_SEM_NOT_FOUND)?,
                None => l.by_handle(h, kind)
                    .and_then(|(i, _)| Some((i, l.sweep_one(i)?)))
                    .ok_or(ERROR_INVALID_HANDLE)?,
            };
            let full = s.openers.len() >= MAX_OPENERS;
            match s.openers.iter_mut().find(|(p, _)| p.os2pid == self.me.os2pid) {
                Some((_, c)) if *c >= MAX_SEM_OPENS => return Err(ERROR_TOO_MANY_OPENS),
                Some((_, c)) => *c += 1,
                None if full => return Err(ERROR_TOO_MANY_OPENS),
                None if self.held.load(std::sync::atomic::Ordering::Relaxed) >= MAX_SHARED_SEMS_PER_PROCESS => {
                    return Err(ERROR_TOO_MANY_OPENS);
                }
                None => {
                    s.openers.push((self.me, 1));
                    self.held.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
            l.put(i, &s);
            Ok(handle(i, s.generation_no))
        }).and_then(|r| r)
    }

    /// `DosClose*Sem`: one use less for this process; the last use of the
    /// session deletes the semaphore.
    pub fn close(&self, kind: SemKind, h: u32) -> u32 {
        if self.local_waiters(h) > 0 { return ERROR_SEM_BUSY; }
        self.one_use_less(kind, h)
    }

    /// [`Self::close`] whoever waits: an open that is taken back.
    pub fn one_use_less(&self, kind: SemKind, h: u32) -> u32 {
        self.with_lock_bounded(|l| {
            let Some((i, mut s)) = l.by_handle(h, kind) else { return ERROR_INVALID_HANDLE };
            let Some(at) = s.openers.iter().position(|(p, _)| p.os2pid == self.me.os2pid) else {
                return ERROR_INVALID_HANDLE;
            };
            s.openers[at].1 -= 1;
            if s.openers[at].1 == 0 {
                s.openers.remove(at);
                self.held.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            }
            if s.sweep(&*self.alive) { l.put(i, &s) } else { l.free(i) }
            NO_ERROR
        }).unwrap_or_else(|e| e)
    }

    /// The semaphore `h` of `kind`, opened by this process (`f` gets it and
    /// may change it; the change is written back).
    fn with_mine<R>(&self, h: u32, kind: SemKind, f: impl FnOnce(&mut Slot) -> R) -> Result<R, u32> {
        self.with_lock_bounded(|l| {
            let (i, mut s) = l.by_handle(h, kind).ok_or(ERROR_INVALID_HANDLE)?;
            if s.opens_of(self.me.os2pid) == 0 { return Err(ERROR_INVALID_HANDLE); }
            let before = s.clone();
            s.sweep(&*self.alive);
            let r = f(&mut s);
            if s != before { l.put(i, &s); }
            Ok(r)
        }).and_then(|r| r)
    }

    pub fn kind_of(&self, h: u32) -> Option<SemKind> {
        self.mine_any(h).map(|s| s.kind())
    }

    /// The semaphore `h` of any kind this process holds open, every kind
    /// looked at under one bounded lock (one wait for a busy segment, not
    /// one per kind; round three's review).
    fn mine_any(&self, h: u32) -> Option<Slot> {
        self.with_lock_bounded(|l| ALL_KINDS.into_iter().find_map(|k| {
            let (_, mut s) = l.by_handle(h, k)?;
            if s.opens_of(self.me.os2pid) == 0 { return None; }
            s.sweep(&*self.alive);
            Some(s)
        })).ok().flatten()
    }

    pub fn post(&self, h: u32) -> u32 {
        self.with_mine(h, SemKind::Event, |s| s.with_event(|e| e.post()).unwrap_or(ERROR_INVALID_HANDLE))
            .unwrap_or_else(|e| e)
    }

    /// The whole generation of event `h` this process holds open (a
    /// handle carries 15 bits of it): a post kept across calls (an
    /// asynchronous I/O queue's event, ADR-0185 addendum 2026-12-13)
    /// compares it, so a slot reused 32768 times cannot pass for the old
    /// semaphore. `None` for no such event.
    pub fn event_generation(&self, h: u32) -> Option<u32> {
        self.with_mine(h, SemKind::Event, |s| s.generation_no).ok()
    }

    /// [`Self::post`], only while event `h` still has generation `gen`.
    pub fn post_if_generation(&self, h: u32, gen_no: u32) -> u32 {
        self.with_mine(h, SemKind::Event, |s| {
            if s.generation_no != gen_no { return ERROR_INVALID_HANDLE; }
            s.with_event(|e| e.post()).unwrap_or(ERROR_INVALID_HANDLE)
        }).unwrap_or_else(|e| e)
    }

    /// `DosResetEventSem`: the post count, or the error with count 0.
    pub fn reset(&self, h: u32) -> Result<Result<u32, u32>, u32> {
        self.with_mine(h, SemKind::Event, |s| s.with_event(|e| e.reset()).unwrap_or(Err(ERROR_INVALID_HANDLE)))
    }

    pub fn post_count(&self, h: u32) -> Result<u32, u32> {
        self.with_mine(h, SemKind::Event, |s| match s.state { State::Event { post_count, .. } => post_count, _ => 0 })
    }

    /// One look for a waiter on event `h`: true (and the post consumed as
    /// the flags say) when it is posted.
    pub fn try_event(&self, h: u32) -> Result<bool, u32> {
        self.with_mine(h, SemKind::Event, |s| {
            s.with_event(|e| e.take()).unwrap_or(false)
        })
    }

    /// The first look of a thread that will wait on event `h`: the epoch to
    /// look with ([`Self::event_released`]) until [`Self::event_left`], or
    /// `None` when it is posted, which the wait took.
    pub fn event_begin(&self, h: u32) -> Result<Option<u32>, u32> {
        self.with_lock_bounded(|l| {
            let (i, mut s) = self.mine_in(l, h, SemKind::Event)?;
            if s.with_event(|e| e.take()) == Some(true) {
                l.put(i, &s);
                return Ok(None);
            }
            // Only those two count who waits. Nobody waits for the count
            // itself, so it wakes nobody.
            if s.attr & (DCE_AUTORESET | DCE_POSTONE) != 0 {
                s.thread_waits(self.me.os2pid, false);
                l.put_quietly(i, &s);
            }
            Ok(s.with_event(|e| e.epoch))
        }).and_then(|r| r)
    }

    /// A further look: true when a post released the thread that began at
    /// `epoch`.
    pub fn event_released(&self, h: u32, epoch: u32) -> Result<bool, u32> {
        self.with_mine(h, SemKind::Event, |s| s.with_event(|e| e.released(epoch)).unwrap_or(false))
    }

    /// The thread waits no longer, released or not. However long the
    /// segment is locked: a count that stays would swallow posts. `since`,
    /// its epoch, for one that gives up: true when a post released it after
    /// its last look, and would be lost.
    pub fn event_left(&self, h: u32, since: Option<u32>) -> bool {
        self.with_lock(|l| {
            let Some((i, mut s)) = l.by_handle(h, SemKind::Event) else { return false };
            if s.attr & (DCE_AUTORESET | DCE_POSTONE) == 0 { return false; }
            let State::Event { post_count: before, .. } = s.state else { return false };
            let released = since.is_some_and(|epoch| s.with_event(|e| e.released(epoch)) == Some(true));
            s.thread_waits(self.me.os2pid, true);
            let State::Event { post_count: after, .. } = s.state else { return released };
            if after == before { l.put_quietly(i, &s); } else { l.put(i, &s); }
            released
        })
    }

    /// Semaphore `h` of `kind`, opened by this process, with what is gone
    /// swept out of it (and written back).
    fn mine_in(&self, l: &mut Locked, h: u32, kind: SemKind) -> Result<(usize, Slot), u32> {
        let (i, mut s) = l.by_handle(h, kind).ok_or(ERROR_INVALID_HANDLE)?;
        if s.opens_of(self.me.os2pid) == 0 { return Err(ERROR_INVALID_HANDLE); }
        let before = s.clone();
        s.sweep(&*self.alive);
        if s != before { l.put(i, &s); }
        Ok((i, s))
    }

    /// Whether `h` is a mutex whose owner ended without releasing it,
    /// whoever has it open (a member of a muxwait list).
    pub fn mutex_lost_its_owner(&self, h: u32) -> Result<bool, u32> {
        self.with_lock_bounded(|l| l.by_handle(h, SemKind::Mutex).is_some_and(|(_, mut s)| {
            s.sweep(&*self.alive);
            matches!(s.state, State::Mutex { died: Some(_), .. })
        }))
    }

    /// One look for thread `tid` requesting mutex `h`: `Some(died)` when it
    /// took it.
    pub fn try_mutex(&self, h: u32, tid: u32) -> Result<Option<bool>, u32> {
        let who = Owner { proc: self.me, tid };
        self.with_mine(h, SemKind::Mutex, |s| s.mutex_available(who).then(|| s.mutex_acquire(who)).transpose())
            .and_then(|r| r)
    }

    pub fn release(&self, h: u32, tid: u32) -> u32 {
        let who = Owner { proc: self.me, tid };
        self.with_mine(h, SemKind::Mutex, |s| match &mut s.state {
            State::Mutex { owner, count, died } if died.is_none() && *owner == Some(who) => {
                *count -= 1;
                if *count == 0 { *owner = None; }
                NO_ERROR
            }
            _ => ERROR_NOT_OWNER,
        }).unwrap_or_else(|e| e)
    }

    /// `DosQueryMutexSem`: owner process, thread, count and the result.
    pub fn query_mutex(&self, h: u32) -> Result<(u32, u32, u32, u32), u32> {
        self.with_mine(h, SemKind::Mutex, |s| match &s.state {
            State::Mutex { died: Some((pid, tid)), count, .. } => (*pid, *tid, *count, ERROR_SEM_OWNER_DIED),
            State::Mutex { owner: Some(o), count, .. } => (o.proc.os2pid, o.tid, *count, NO_ERROR),
            _ => (0, 0, 0, NO_ERROR),
        })
    }

    /// The flags and name of `h` (any kind this process has open).
    pub fn attr(&self, h: u32) -> Option<u32> {
        self.mine_any(h).map(|s| s.attr)
    }

    /// Thread `tid` of this process ended: its mutexes are owner-died.
    pub fn owner_ended(&self, tid: u32) {
        let me = self.me;
        self.with_lock(|l| {
            for i in l.used() {
                let Some(mut s) = l.slot(i) else { continue };
                let mine = |o: &Option<_>| o.is_some_and(|o: Owner| o.proc.os2pid == me.os2pid && o.tid == tid);
                match &mut s.state {
                    State::Mutex { owner, died, .. } if mine(owner) => {
                        *died = Some((me.os2pid, tid));
                        *owner = None;
                    }
                    _ => continue,
                }
                l.put(i, &s);
            }
        });
    }

    /// The mutexes this process's threads own are thread `tid`'s.
    pub fn pass_mutexes_to(&self, tid: u32) {
        let me = self.me;
        self.with_lock(|l| {
            for i in l.used() {
                let Some(mut s) = l.slot(i) else { continue };
                let State::Mutex { owner: Some(o), .. } = &mut s.state else { continue };
                if o.proc.os2pid != me.os2pid || o.tid == tid { continue; }
                o.tid = tid;
                l.put(i, &s);
            }
        });
    }

    /// This process ends: it closes every shared semaphore it has open,
    /// and the mutexes it owns are owner-died.
    pub fn leave(&self) {
        let me = self.me;
        self.with_lock(|l| {
            for i in l.used() {
                let Some(mut s) = l.slot(i) else { continue };
                let before = s.clone();
                s.openers.retain(|(p, _)| p.os2pid != me.os2pid);
                if let State::Mutex { owner, died, .. } = &mut s.state
                    && let Some(o) = *owner && o.proc.os2pid == me.os2pid {
                    *died = Some((me.os2pid, o.tid));
                    *owner = None;
                }
                s.forget_waiting_that_left();
                if s.openers.is_empty() { l.free(i) } else if s != before { l.put(i, &s) }
            }
        });
    }

    // ── Shared muxwait lists ──

    /// The kind `records` join a list of `existing` ones as: each a shared
    /// event or mutex this process has open (the caller turns away private
    /// handles first).
    fn check_records(&self, l: &Locked, list: Option<SemKind>, existing: &[MuxWaitRecord],
                     records: &[MuxWaitRecord]) -> Result<Option<SemKind>, u32> {
        let mine = |h: u32| ALL_KINDS.into_iter().find(|&k| {
            l.by_handle(h, k).is_some_and(|(_, s)| s.opens_of(self.me.os2pid) > 0)
        });
        check_mux_records(list, existing, records, mine)
    }

    /// `DosCreateMuxWaitSem` of a shared list: its handle.
    pub fn create_mux(&self, name: Option<String>, attr: u32, records: &[MuxWaitRecord]) -> Result<u32, u32> {
        check_mux_attr(attr)?;
        let list = self.with_lock_bounded(|l| self.check_records(l, None, &[], records)).and_then(|r| r)?;
        self.create_sem(name, attr, State::MuxWait { records: records.to_vec(), list })
    }

    /// `DosAddMuxWaitSem` to a shared list.
    pub fn add_mux_record(&self, h: u32, rec: MuxWaitRecord) -> u32 {
        self.with_lock_bounded(|l| {
            let Some((i, mut s)) = l.by_handle(h, SemKind::MuxWait) else { return ERROR_INVALID_HANDLE };
            if s.opens_of(self.me.os2pid) == 0 { return ERROR_INVALID_HANDLE; }
            let State::MuxWait { records, list } = &mut s.state else { return ERROR_INVALID_HANDLE };
            match self.check_records(l, *list, records, &[rec]) {
                Ok(k) => {
                    *list = k;
                    records.push(rec);
                    l.put(i, &s);
                    NO_ERROR
                }
                Err(e) => e,
            }
        }).unwrap_or_else(|e| e)
    }

    /// `DosDeleteMuxWaitSem` from a shared list.
    pub fn delete_mux_record(&self, h: u32, hsem: u32) -> u32 {
        self.with_mine(h, SemKind::MuxWait, |s| {
            let State::MuxWait { records, list } = &mut s.state else { return ERROR_INVALID_HANDLE };
            if records.is_empty() { return ERROR_EMPTY_MUXWAIT; }
            let Some(at) = records.iter().position(|r| r.hsem == hsem) else { return ERROR_INVALID_HANDLE };
            records.remove(at);
            if records.is_empty() { *list = None; }
            NO_ERROR
        }).unwrap_or_else(|e| e)
    }

    /// `DosQueryMuxWaitSem` of a shared list: the records and the flags.
    pub fn query_mux(&self, h: u32) -> Result<(Vec<MuxWaitRecord>, u32), u32> {
        self.with_mine(h, SemKind::MuxWait, |s| match &s.state {
            State::MuxWait { records, .. } => (records.clone(), s.attr | DC_SEM_SHARED),
            _ => (Vec::new(), s.attr),
        })
    }

    /// One look for thread `tid` waiting on shared list `h`, as
    /// `SemaphoreManager::try_mux`: the user value of the record that ends
    /// the wait and whether a mutex it took had lost its owner, or `None`.
    /// A member nobody has open any more is `ERROR_INVALID_HANDLE`.
    pub fn try_mux(&self, h: u32, tid: u32, seen: &mut MuxSeen) -> Result<Option<(u32, bool)>, u32> {
        let who = Owner { proc: self.me, tid };
        self.with_lock_bounded(|l| {
            let (_, mux) = l.by_handle(h, SemKind::MuxWait).ok_or(ERROR_INVALID_HANDLE)?;
            if mux.opens_of(self.me.os2pid) == 0 { return Err(ERROR_INVALID_HANDLE); }
            let State::MuxWait { records, list } = &mux.state else { return Err(ERROR_INVALID_HANDLE) };
            let (Some(last), Some(want)) = (records.last(), *list) else { return Err(ERROR_EMPTY_MUXWAIT) };
            let wait_all = mux.attr & DCMW_WAIT_ALL != 0;
            let mut members = Vec::with_capacity(records.len());
            for r in records {
                let (i, s) = l.by_handle(r.hsem, want).ok_or(ERROR_INVALID_HANDLE)?;
                let mut swept = s.clone();
                swept.sweep(&*self.alive);
                members.push((i, s, swept));
            }
            // Every one is looked at: an event notes when this wait first saw it.
            let ready: Vec<bool> = records.iter().zip(&mut members).map(|(r, (_, _, s))| match s.state {
                State::Event { .. } => s.with_event(|e| e.ends_mux(r.hsem, seen)).unwrap_or(false),
                _ => s.mutex_available(who),
            }).collect();
            let take = |s: &mut Slot| match s.state {
                State::Event { .. } => { s.with_event(|e| e.take_for_mux()); Ok(false) }
                _ => s.mutex_acquire(who),
            };
            let chosen: Vec<usize> = if wait_all {
                if !ready.iter().all(|&r| r) { return Ok(None); }
                (0..members.len()).collect()
            } else {
                match ready.iter().position(|&r| r) {
                    Some(i) => vec![i],
                    None => return Ok(None),
                }
            };
            // All or none: a full mutex refuses before any member is taken.
            if chosen.iter().any(|&k| members[k].2.mutex_requests_full(who)) {
                return Err(ERROR_TOO_MANY_SEM_REQUESTS);
            }
            let died = chosen.iter().try_fold(false, |d, &k| Ok::<_, u32>(take(&mut members[k].2)? | d))?;
            for (i, before, after) in &members {
                if after != before { l.put(*i, after); }
            }
            let user = if wait_all { last.user } else { records[chosen[0]].user };
            Ok(Some((user, died)))
        }).and_then(|r| r)
    }

    /// Run `f` on several semaphores at once, all under the lock (muxwait
    /// lists): `f` gets a reader/changer for this process's semaphores; the
    /// lock waited for at most `SEGMENT_LOCK_BOUND` (`ERROR_SEM_BUSY`).
    pub fn with_many_bounded<R>(&self, f: impl FnOnce(&mut Many) -> R) -> Result<R, u32> {
        self.with_lock_bounded(|l| {
            let mut m = Many { l, me: self.me, alive: &*self.alive };
            f(&mut m)
        })
    }

    /// `with_many`, the lock waited for as long as it takes.
    pub fn with_many<R>(&self, f: impl FnOnce(&mut Many) -> R) -> R {
        self.with_lock(|l| {
            let mut m = Many { l, me: self.me, alive: &*self.alive };
            f(&mut m)
        })
    }
}

/// Several semaphores looked at under one lock (`SharedSems::with_many`).
pub struct Many<'l, 'a> {
    l: &'l mut Locked<'a>,
    me: Proc,
    alive: &'l dyn Fn(Identity) -> bool,
}

impl Many<'_, '_> {
    fn get(&self, h: u32, kind: SemKind) -> Option<(usize, Slot)> {
        let (i, mut s) = self.l.by_handle(h, kind)?;
        if s.opens_of(self.me.os2pid) == 0 { return None; }
        s.sweep(self.alive);
        Some((i, s))
    }

    pub fn kind_of(&self, h: u32) -> Option<SemKind> {
        ALL_KINDS.into_iter().find(|&k| self.get(h, k).is_some())
    }

    /// `EventSemaphore::ends_mux` of event `h`.
    pub fn event_ends_mux(&self, h: u32, seen: &mut MuxSeen) -> bool {
        self.get(h, SemKind::Event).is_some_and(|(_, mut s)| s.with_event(|e| e.ends_mux(h, seen)) == Some(true))
    }

    pub fn event_take_for_mux(&mut self, h: u32) {
        if let Some((i, mut s)) = self.get(h, SemKind::Event) {
            s.with_event(|e| e.take_for_mux());
            self.l.put(i, &s);
        }
    }

    pub fn mutex_available(&self, h: u32, tid: u32) -> Option<bool> {
        let (_, s) = self.get(h, SemKind::Mutex)?;
        Some(s.mutex_available(Owner { proc: self.me, tid }))
    }

    /// Whether `tid` holds the most requests of mutex `h`.
    pub fn mutex_requests_full(&self, h: u32, tid: u32) -> bool {
        self.get(h, SemKind::Mutex).is_some_and(|(_, s)| s.mutex_requests_full(Owner { proc: self.me, tid }))
    }

    /// Take mutex `h` for `tid`; true when its owner had died,
    /// `ERROR_TOO_MANY_SEM_REQUESTS` when `tid` holds the most requests.
    pub fn mutex_acquire(&mut self, h: u32, tid: u32) -> Result<bool, u32> {
        let Some((i, mut s)) = self.get(h, SemKind::Mutex) else { return Ok(false) };
        let died = s.mutex_acquire(Owner { proc: self.me, tid })?;
        self.l.put(i, &s);
        Ok(died)
    }
}

/// A thread of this process counted among a shared semaphore's waiters.
pub struct Waiting<'a> {
    sems: &'a SharedSems,
    h: u32,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut w = self.sems.waiters.lock_or_recover();
        if let Some(n) = w.get_mut(&self.h) {
            *n = n.saturating_sub(1);
            if *n == 0 { w.remove(&self.h); }
        }
    }
}

impl super::SharedState {
    /// Attach the session's semaphore segment: the one a parent passed, the
    /// one another process of the login handed over (`given`), or a new one
    /// for the first process. Without a session (or when anything fails)
    /// shared semaphores stay within this process.
    pub fn attach_shared_sems(&self, given: Option<OwnedFd>) {
        let me = {
            let slots = self.thread_slots.lock_or_recover();
            let Some(s) = slots.session() else { return };
            Proc { os2pid: s.os2pid(), host: s.identity() }
        };
        // Another process of the login handed it over (`segment_share.rs`).
        let given = given.and_then(|fd| SharedSems::from_fd(fd, me)
            .inspect_err(|e| warn!("shared semaphores: the segment handed over is unusable ({e}); making one"))
            .ok());
        let (sems, created) = match given.map(|s| Ok(Some(s))).unwrap_or_else(|| SharedSems::from_env(me)) {
            Ok(Some(s)) => (s, false),
            Ok(None) => match SharedSems::create(me) {
                Ok(s) => (s, true),
                Err(e) => { warn!("shared semaphores: cannot make the segment: {e}"); return; }
            },
            Err(e) => {
                warn!("shared semaphores: the segment passed on is unusable ({e}); semaphores stay in this process");
                return;
            }
        };
        let sems = std::sync::Arc::new(sems);
        if self.shared_sems.set(sems.clone()).is_ok() {
            // The session's clock: the first process puts its own offset there.
            self.clock.share(sems.clone(), created);
            self.sem_mgr.lock_or_recover().shared = Some(sems);
        }
    }
}

/// Pass the segment to the child `cmd` starts (close-on-exec cleared in
/// the forked child only).
pub fn pass_to(sems: &SharedSems, cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    let fd = sems.fd.as_raw_fd();
    cmd.env(SEM_FD_ENV, fd.to_string());
    // SAFETY: the hook runs in the forked child before `exec` and only calls
    // fcntl (async-signal-safe) on a descriptor the segment keeps open.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::session_records::{MAX_WAITING, OPENERS_AT};

    fn proc(os2pid: u32, pid: u32) -> Proc { Proc { os2pid, host: Identity { pid, start: 7 } } }

    /// ADR-0193 rule 5 (round three): a program's call gives up with
    /// ERROR_SEM_BUSY when another process keeps the segment locked past
    /// the bound, and goes through once it lets go.
    #[test]
    fn a_call_waits_for_the_segment_lock_a_bounded_time() {
        let (a, b) = pair();
        assert!(b.ofd_lock(libc::F_WRLCK as libc::c_short), "the other process holds the segment");
        let started = std::time::Instant::now();
        assert_eq!(a.create_sem(None, DC_SEM_SHARED, State::event(false)), Err(ERROR_SEM_BUSY));
        assert!(started.elapsed() >= SEGMENT_LOCK_BOUND, "it waited its bound");
        assert!(b.ofd_lock(libc::F_UNLCK as libc::c_short));
        assert!(a.create_sem(None, DC_SEM_SHARED, State::event(false)).is_ok(), "free again");
    }

    /// Two processes (1, host 100; 2, host 200) on one segment; host 300 is
    /// dead.
    fn pair() -> (SharedSems, SharedSems) {
        let alive = |who: Identity| who.pid != 300;
        let a = SharedSems::create(proc(1, 100)).unwrap().with_alive(alive);
        let fd = a.fd.try_clone().unwrap();
        let b = SharedSems::map(fd, proc(2, 200)).unwrap().with_alive(alive);
        (a, b)
    }

    /// ADR-0193 rule 7: one process holds at most
    /// MAX_SHARED_SEMS_PER_PROCESS shared semaphores open; closing one
    /// makes room again.
    #[test]
    fn a_process_holds_a_bounded_number_of_shared_semaphores() {
        let (a, _b) = pair();
        let ev = || State::event(false);
        a.held.store(MAX_SHARED_SEMS_PER_PROCESS - 1, std::sync::atomic::Ordering::Relaxed);
        let h = a.create_sem(None, DC_SEM_SHARED, ev()).unwrap();
        assert_eq!(a.create_sem(None, DC_SEM_SHARED, ev()), Err(ERROR_TOO_MANY_HANDLES), "at its limit");
        assert_eq!(a.close(SemKind::Event, h), NO_ERROR);
        assert!(a.create_sem(None, DC_SEM_SHARED, ev()).is_ok(), "room again");
    }

    /// ADR-0193 rule 2: slots are taken round-robin across the session's
    /// processes, so a freed slot's handle does not come straight back
    /// (lowest-free reuse aliased an old handle after 32,768 rounds).
    #[test]
    fn slots_are_taken_round_robin() {
        let (a, b) = pair();
        let ev = || State::event(false);
        let h1 = a.create_sem(None, DC_SEM_SHARED, ev()).unwrap();
        assert_eq!(a.close(SemKind::Event, h1), NO_ERROR);
        let h2 = b.create_sem(None, DC_SEM_SHARED, ev()).unwrap();
        assert_ne!(h2 & 0xFFFF, h1 & 0xFFFF, "the next slot, not the one just freed, also from another process");
        let h3 = a.create_sem(None, DC_SEM_SHARED, ev()).unwrap();
        assert_eq!(h3 & 0xFFFF, (h2 & 0xFFFF) + 1);
    }

    #[test]
    fn slots_round_trip_and_reject_junk() {
        let s = Slot {
            generation_no: 3, attr: DC_SEM_SHARED, name: Some("\\SEM32\\X".into()),
            state: State::Mutex { owner: Some(Owner { proc: proc(1, 100), tid: 2 }), count: 2, died: None },
            openers: vec![(proc(1, 100), 1), (proc(2, 200), 4)],
        };
        assert_eq!(Slot::decode(&s.encode()), Some(s.clone()));
        let e = Slot { generation_no: 0, attr: 0, name: None, state: State::Event { post_count: 5, epoch: 7, passes: 1, waiting: vec![(1, 2)] }, openers: vec![(proc(1, 1), 1)] };
        assert_eq!(Slot::decode(&e.encode()), Some(e.clone()));
        assert_eq!(Slot::decode(&[0u8; SLOT_BYTES]), None, "free");
        let mut b = e.encode();
        put_u32(&mut b, 0, 9);
        assert_eq!(Slot::decode(&b), None, "unknown kind");
        let mut b = e.encode();
        put_u32(&mut b, 52, 0);
        assert_eq!(Slot::decode(&b), None, "no openers");
        let mut b = e.encode();
        put_u32(&mut b, 52, MAX_OPENERS as u32 + 1);
        assert_eq!(Slot::decode(&b), None);
        let mut b = e.encode();
        put_u32(&mut b, 48, 3);
        b[NAME_AT..NAME_AT + 3].copy_from_slice(b"abc");
        assert_eq!(Slot::decode(&b), None, "not a \\SEM32\\ name");
        let mut b = e.encode();
        put_u32(&mut b, 12, MAX_EVENT_POSTS + 1);
        assert_eq!(Slot::decode(&b), None);
        let mut b = s.encode();
        put_u32(&mut b, 28, 0);
        assert_eq!(Slot::decode(&b), None, "an owner with no count");
        let mut b = s.encode();
        put_u32(&mut b, 40, 1);
        assert_eq!(Slot::decode(&b), None, "owned and died");
        let mut b = s.encode();
        put_u32(&mut b, OPENERS_AT + 20, 1);
        assert_eq!(Slot::decode(&b), None, "a mutex counts no waiters");
        let mut b = e.encode();
        put_u32(&mut b, OPENERS_AT + 20, MAX_WAITING + 1);
        assert_eq!(Slot::decode(&b), None, "more threads than a process has");
    }

    /// MAX_OPENERS processes can hold one semaphore open; one more gets
    /// ERROR_TOO_MANY_OPENS (a Warpine limit, unverified).
    #[test]
    fn a_semaphore_takes_max_openers_processes() {
        let (a, _) = pair();
        let h = a.create_sem(Some("\\SEM32\\MANY".into()), 0, State::event(false)).unwrap();
        let views: Vec<SharedSems> = (2..=MAX_OPENERS as u32 + 1).map(|n| {
            SharedSems::map(a.fd.try_clone().unwrap(), proc(n, 1000 + n)).unwrap().with_alive(|_| true)
        }).collect();
        let (last, others) = views.split_last().unwrap();
        for v in others {
            assert_eq!(v.open(SemKind::Event, Some("\\SEM32\\MANY"), 0), Ok(h));
        }
        assert_eq!(MAX_OPENERS, 136);
        assert_eq!(last.open(SemKind::Event, None, h), Err(ERROR_TOO_MANY_OPENS));
        assert_eq!(others[0].close(SemKind::Event, h), NO_ERROR);
        assert_eq!(last.open(SemKind::Event, None, h), Ok(h), "room again");
    }

    /// Create and open sweep only the slot they look at: a name whose
    /// holders are all gone is free again, and a slot the bitmap does not
    /// mark is not a semaphore.
    #[test]
    fn create_and_open_sweep_the_slot_they_find() {
        let (a, b) = pair();
        let dead = Slot { generation_no: 4, attr: 0, name: Some("\\SEM32\\GONE".into()),
            state: State::event(false), openers: vec![(proc(3, 300), 1)] };
        a.with_lock(|l| l.put(7, &dead));
        assert!(!b.name_exists("\\SEM32\\GONE").unwrap(), "its only opener is dead");
        a.with_lock(|l| l.put(7, &dead));
        assert_eq!(b.open(SemKind::Event, Some("\\SEM32\\GONE"), 0), Err(ERROR_SEM_NOT_FOUND));
        a.with_lock(|l| l.put(7, &dead));
        assert!(b.create_sem(Some("\\SEM32\\GONE".into()), 0, State::event(false)).is_ok());
        // Written without its bit: not there.
        let live = Slot { name: Some("\\SEM32\\HIDDEN".into()), openers: vec![(proc(1, 100), 1)], ..dead };
        a.with_lock(|l| l.put_raw(9000, &live.encode()));
        assert!(!a.name_exists("\\SEM32\\HIDDEN").unwrap());
        assert_eq!(a.open(SemKind::Event, None, handle(9000, 4)), Err(ERROR_INVALID_HANDLE));
    }

    #[test]
    fn handles_name_the_slot_and_its_generation() {
        let h = handle(5, 9);
        assert!(is_shared(h));
        assert_eq!(slot_of(h), Some(5));
        assert_eq!(slot_of(handle(MAX_SHARED_SEMS - 1, 3)), Some(MAX_SHARED_SEMS - 1), "every 16-bit index is a slot");
        assert!(!is_shared(7));
    }

    #[test]
    fn processes_share_named_events() {
        let (a, b) = pair();
        let h = a.create_sem(Some("\\SEM32\\EV".into()), 0, State::event(false)).unwrap();
        assert_eq!(b.create_sem(Some("\\SEM32\\EV".into()), 0, State::event(false)), Err(ERROR_DUPLICATE_NAME));
        assert_eq!(b.post(h), ERROR_INVALID_HANDLE, "not opened by b yet");
        assert_eq!(b.open(SemKind::Event, Some("\\SEM32\\EV"), 0), Ok(h));
        assert_eq!(b.open(SemKind::Mutex, Some("\\SEM32\\EV"), 0), Err(ERROR_SEM_NOT_FOUND));
        let seen = a.generation();
        assert_eq!(b.post(h), NO_ERROR);
        assert_ne!(a.generation(), seen, "a post wakes waiters");
        assert_eq!(b.post(h), ERROR_ALREADY_POSTED);
        assert_eq!(a.try_event(h), Ok(true));
        assert_eq!(a.post_count(h), Ok(2), "a plain event stays posted");
        assert_eq!(a.reset(h), Ok(Ok(2)));
        assert_eq!(a.reset(h), Ok(Err(ERROR_ALREADY_RESET)));
        assert_eq!(a.close(SemKind::Event, h), NO_ERROR);
        assert_eq!(a.post(h), ERROR_INVALID_HANDLE);
        assert_eq!(b.close(SemKind::Event, h), NO_ERROR);
        assert_eq!(b.open(SemKind::Event, None, h), Err(ERROR_INVALID_HANDLE), "deleted with the last close");
        let h2 = a.create_sem(None, DC_SEM_SHARED, State::event(true)).unwrap();
        assert_ne!(h2, h, "a reused slot has a new generation");
        assert_eq!(b.open(SemKind::Event, None, h2), Ok(h2), "opened by handle");
        // A post kept across calls names the whole generation.
        let g = a.event_generation(h2).expect("its generation");
        assert_eq!(a.event_generation(h), None, "the old handle names nothing");
        assert_eq!(a.post_if_generation(h2, g.wrapping_add(0x8000)), ERROR_INVALID_HANDLE,
                   "another generation with the same 15 bits is refused");
        assert_eq!(a.reset(h2), Ok(Ok(1)));
        assert_eq!(a.post_if_generation(h2, g), NO_ERROR);
    }

    /// Threads of two processes wait: a post of either releases all of them
    /// (`DCE_AUTORESET`) or one (`DCE_POSTONE`), and nothing stays.
    #[test]
    fn a_post_knows_the_waiters_of_every_process() {
        let (a, b) = pair();
        let auto = a.create_sem(None, DC_SEM_SHARED | DCE_AUTORESET, State::event(false)).unwrap();
        let one = a.create_sem(None, DC_SEM_SHARED | DCE_POSTONE, State::event(false)).unwrap();
        for h in [auto, one] { b.open(SemKind::Event, None, h).unwrap(); }
        let quiet = a.generation();
        let (ea, eb) = (a.event_begin(auto).unwrap().unwrap(), b.event_begin(auto).unwrap().unwrap());
        assert_eq!(a.generation(), quiet, "who waits wakes nobody");
        assert_eq!(a.event_released(auto, ea), Ok(false));
        assert_eq!(a.post(auto), NO_ERROR);
        assert_eq!((a.event_released(auto, ea), b.event_released(auto, eb)), (Ok(true), Ok(true)));
        a.event_left(auto, None);
        b.event_left(auto, None);
        assert_eq!(a.try_event(auto), Ok(false), "reset at once");
        // One of two; the other goes on waiting, until a second post.
        let (ea, eb) = (a.event_begin(one).unwrap().unwrap(), b.event_begin(one).unwrap().unwrap());
        assert_eq!(b.post(one), NO_ERROR);
        assert_eq!(b.event_released(one, eb), Ok(true));
        assert_eq!(a.event_released(one, ea), Ok(false));
        b.event_left(one, None);
        assert_eq!(b.post(one), NO_ERROR);
        assert_eq!(a.event_released(one, ea), Ok(true));
        a.event_left(one, None);
        assert_eq!(a.post_count(one), Ok(0));
        // A post after the last look of a wait that gives up is its own.
        for h in [auto, one] {
            let ea = a.event_begin(h).unwrap().unwrap();
            assert_eq!(a.event_released(h, ea), Ok(false));
            assert_eq!(b.post(h), NO_ERROR);
            assert!(a.event_left(h, Some(ea)), "the post is not lost");
            assert_eq!(a.try_event(h), Ok(false), "nor told twice");
            let ea = a.event_begin(h).unwrap().unwrap();
            assert!(!a.event_left(h, Some(ea)));
        }
        // Nobody waits: the post stays for the next wait, which takes it.
        assert_eq!(a.post(one), NO_ERROR);
        assert_eq!(b.event_begin(one), Ok(None));
        assert_eq!(a.post_count(one), Ok(0));
    }

    /// The post that released a thread of a process which ended before it
    /// ran is there for the next wait.
    #[test]
    fn a_process_that_ends_in_a_wait_takes_no_post_along() {
        let (a, b) = pair();
        let h = a.create_sem(None, DC_SEM_SHARED | DCE_POSTONE, State::event(false)).unwrap();
        b.open(SemKind::Event, None, h).unwrap();
        assert!(b.event_begin(h).unwrap().is_some());
        assert_eq!(a.post(h), NO_ERROR);
        assert_eq!(a.post_count(h), Ok(0), "b's thread has it");
        b.leave();
        assert_eq!(a.try_event(h), Ok(true));
        assert_eq!(a.post(h), NO_ERROR, "and b's thread no longer waits");
        assert_eq!(a.post_count(h), Ok(1));
    }

    #[test]
    fn mutexes_pass_between_processes_and_die_with_their_owner() {
        let (a, b) = pair();
        let h = a.create_sem(Some("\\SEM32\\MX".into()), 0, State::Mutex {
            owner: Some(Owner { proc: a.me(), tid: 1 }), count: 1, died: None }).unwrap();
        b.open(SemKind::Mutex, None, h).unwrap();
        assert_eq!(b.try_mutex(h, 1), Ok(None), "owned by a");
        assert_eq!(b.release(h, 1), ERROR_NOT_OWNER);
        assert_eq!(a.try_mutex(h, 1), Ok(Some(false)), "recursive");
        assert_eq!(b.query_mutex(h), Ok((1, 1, 2, NO_ERROR)));
        assert_eq!(a.release(h, 1), NO_ERROR);
        assert_eq!(a.release(h, 1), NO_ERROR);
        assert_eq!(b.try_mutex(h, 3), Ok(Some(false)));
        // b's thread 3 ends owning it.
        b.owner_ended(3);
        assert_eq!(a.query_mutex(h), Ok((2, 3, 1, ERROR_SEM_OWNER_DIED)));
        assert_eq!(a.try_mutex(h, 1), Ok(Some(true)), "the next requester gets it, owner died");
        // a process ending while it owns one.
        a.leave();
        assert_eq!(b.query_mutex(h), Ok((1, 1, 1, ERROR_SEM_OWNER_DIED)));
        assert_eq!(a.query_mutex(h), Err(ERROR_INVALID_HANDLE), "a closed it by ending");
    }

    #[test]
    fn dead_processes_are_swept() {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        let ghost_alive = Arc::new(AtomicBool::new(true));
        let alive = { let g = ghost_alive.clone(); move |who: Identity| who.pid != 300 || g.load(Ordering::SeqCst) } ;
        let a = SharedSems::create(proc(1, 100)).unwrap().with_alive(alive.clone());
        let b = SharedSems::map(a.fd.try_clone().unwrap(), proc(2, 200)).unwrap().with_alive(alive.clone());
        let ghost = SharedSems::map(a.fd.try_clone().unwrap(), proc(3, 300)).unwrap().with_alive(alive);
        // Process 3 owns a mutex b has open too, and has an event alone.
        let h = ghost.create_sem(None, DC_SEM_SHARED, State::Mutex {
            owner: Some(Owner { proc: ghost.me(), tid: 4 }), count: 1, died: None }).unwrap();
        b.open(SemKind::Mutex, None, h).unwrap();
        ghost.create_sem(Some("\\SEM32\\LONE".into()), 0, State::event(false)).unwrap();
        assert_eq!(b.query_mutex(h), Ok((3, 4, 1, NO_ERROR)));
        // It is killed: nothing of its own runs any more.
        ghost_alive.store(false, Ordering::SeqCst);
        assert_eq!(b.query_mutex(h), Ok((3, 4, 1, ERROR_SEM_OWNER_DIED)), "its owner is gone");
        assert_eq!(b.try_mutex(h, 1), Ok(Some(true)));
        assert_eq!(a.open(SemKind::Event, Some("\\SEM32\\LONE"), 0), Err(ERROR_SEM_NOT_FOUND),
                   "a semaphore only it had open is gone");
    }

    #[test]
    fn closing_while_a_thread_waits_is_busy_and_opens_are_bounded() {
        let (a, b) = pair();
        let h = a.create_sem(None, DC_SEM_SHARED, State::event(false)).unwrap();
        {
            let _w = a.waiting(h);
            assert_eq!(a.close(SemKind::Event, h), ERROR_SEM_BUSY);
        }
        assert_eq!(b.close(SemKind::Event, h), ERROR_INVALID_HANDLE, "b never opened it");
        assert_eq!(a.close(SemKind::Event, h), NO_ERROR);
        // One process fills its share of the segment (ADR-0193 rule 7).
        let mut n = 0;
        while a.create_sem(None, DC_SEM_SHARED, State::event(false)).is_ok() { n += 1; }
        assert_eq!(n, MAX_SHARED_SEMS_PER_PROCESS);
        assert_eq!(a.create_sem(None, DC_SEM_SHARED, State::event(false)), Err(ERROR_TOO_MANY_HANDLES));
    }

    #[test]
    fn waiters_in_another_process_are_woken() {
        let (a, b) = pair();
        let h = a.create_sem(None, DC_SEM_SHARED, State::event(false)).unwrap();
        b.open(SemKind::Event, None, h).unwrap();
        let b = std::sync::Arc::new(b);
        let waiter = {
            let b = b.clone();
            std::thread::spawn(move || {
                let start = std::time::Instant::now();
                loop {
                    let seen = b.generation();
                    if b.try_event(h).unwrap() { return start.elapsed(); }
                    b.wait_change(seen, Duration::from_secs(5));
                }
            })
        };
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(a.post(h), NO_ERROR);
        assert!(waiter.join().unwrap() < Duration::from_secs(4), "woken by the post, not the timeout");
    }

    /// A mock loader whose shared semaphores are a segment of its own.
    fn loader_with_sems() -> super::super::Loader {
        let l = super::super::Loader::new_mock();
        let pid = std::process::id();
        let me = Proc {
            os2pid: l.shared.process_id(),
            host: Identity { pid, start: super::super::session_threads::proc_start_time(pid).unwrap() },
        };
        let sems = std::sync::Arc::new(SharedSems::create(me).unwrap());
        let _ = l.shared.shared_sems.set(sems.clone());
        l.shared.sem_mgr.lock_or_recover().shared = Some(sems);
        l
    }

    /// ADR-0193 rule 5: a muxwait list of shared and private semaphores
    /// waits for the session's lock with no `sem_mgr` held (the process's
    /// other semaphore calls go on), at most its bound (ERROR_SEM_BUSY).
    #[test]
    fn a_mixed_muxwait_list_waits_for_the_session_without_the_manager() {
        let l = loader_with_sems();
        let ph = DYNAMIC_ALLOC_BASE;
        assert_eq!(l.dos_create_event_sem(0, ph, DC_SEM_SHARED, 0), NO_ERROR);
        assert_eq!(l.dos_create_event_sem(0, ph + 4, 0, 0), NO_ERROR);
        for i in 0..2u32 {
            let h = l.guest_read::<u32>(ph + 4 * i).unwrap();
            l.guest_write::<u32>(ph + 16 + 8 * i, h).unwrap();
            l.guest_write::<u32>(ph + 20 + 8 * i, 10 + i).unwrap();
        }
        assert_eq!(l.dos_create_mux_wait_sem(0, ph + 8, 2, ph + 16, DCMW_WAIT_ANY), NO_ERROR);
        let any = l.guest_read::<u32>(ph.wrapping_add(8)).unwrap();
        // Another process holds the segment.
        let other = SharedSems::map(l.shared.shared_sems.get().unwrap().fd.try_clone().unwrap(), proc(9, 900)).unwrap();
        assert!(other.ofd_lock(libc::F_WRLCK as libc::c_short));
        std::thread::scope(|s| {
            let waiter = s.spawn(|| l.dos_wait_mux_wait_sem(1, any, 0, ph + 40));
            std::thread::sleep(SEGMENT_LOCK_BOUND / 2);
            assert!(l.shared.sem_mgr.try_lock().is_some(), "the manager is free while the list waits");
            assert_eq!(waiter.join().unwrap(), ERROR_SEM_BUSY, "given up after its bound");
        });
        assert!(other.ofd_lock(libc::F_UNLCK as libc::c_short));
        assert_eq!(l.dos_wait_mux_wait_sem(1, any, 0, ph + 40), ERROR_TIMEOUT, "free again, nothing posted");
    }

    #[test]
    fn an_io_queue_takes_only_a_live_shared_event() {
        // ADR-0185 addendum 2026-12-13: the queue records the event's whole
        // generation, and a shared handle naming no event is refused.
        let l = loader_with_sems();
        let ph = DYNAMIC_ALLOC_BASE;
        assert_eq!(l.dos_create_event_sem(0, ph, DC_SEM_SHARED, 0), NO_ERROR);
        let hev = l.guest_read::<u32>(ph).unwrap();
        assert_eq!(l.wrp_io_open_queue(ph + 4, 4, hev | 0x0FFF), ERROR_INVALID_HANDLE, "no such slot of this process");
        assert_eq!(l.wrp_io_open_queue(ph + 4, 4, hev ^ 0x0001_0000), ERROR_INVALID_HANDLE, "another generation");
        assert_eq!(l.wrp_io_open_queue(ph + 4, 4, hev), NO_ERROR);
        let q = l.guest_read::<u32>(ph + 4).unwrap();
        assert_eq!(l.wrp_io_close_queue(q), NO_ERROR);
    }

    #[test]
    fn the_api_calls_route_shared_semaphores() {
        let l = loader_with_sems();
        let ph = DYNAMIC_ALLOC_BASE;
        assert_eq!(l.dos_create_event_sem(0, ph, DC_SEM_SHARED, 0), NO_ERROR);
        let shared = l.guest_read::<u32>(ph).unwrap();
        assert!(is_shared(shared), "a DC_SEM_SHARED event is the session's");
        assert_eq!(l.dos_create_event_sem(0, ph + 4, 0, 0), NO_ERROR);
        let private = l.guest_read::<u32>(ph.wrapping_add(4)).unwrap();
        assert!(!is_shared(private), "a private event stays in the process");
        assert!(l.shared.sem_mgr.lock_or_recover().is_shared_event(shared), "timers can post it");
        // A muxwait list of both: any, then all.
        for (i, h) in [shared, private].into_iter().enumerate() {
            l.guest_write::<u32>(ph + 16 + 8 * i as u32, h).unwrap();
            l.guest_write::<u32>(ph + 20 + 8 * i as u32, 10 + i as u32).unwrap();
        }
        assert_eq!(l.dos_create_mux_wait_sem(0, ph + 8, 2, ph + 16, DCMW_WAIT_ANY), NO_ERROR);
        let any = l.guest_read::<u32>(ph.wrapping_add(8)).unwrap();
        assert_eq!(l.dos_create_mux_wait_sem(0, ph + 12, 2, ph + 16, DCMW_WAIT_ALL), NO_ERROR);
        let all = l.guest_read::<u32>(ph.wrapping_add(12)).unwrap();
        assert_eq!(l.dos_wait_mux_wait_sem(1, any, 0, ph + 40), ERROR_TIMEOUT);
        assert_eq!(l.dos_post_event_sem(shared), NO_ERROR);
        assert_eq!(l.dos_wait_mux_wait_sem(1, any, 0, ph + 40), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(ph.wrapping_add(40)), Some(10), "the shared member");
        assert_eq!(l.dos_wait_mux_wait_sem(1, all, 0, ph + 40), ERROR_TIMEOUT);
        assert_eq!(l.dos_post_event_sem(private), NO_ERROR);
        assert_eq!(l.dos_wait_mux_wait_sem(1, all, 0, ph + 40), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(ph.wrapping_add(40)), Some(11), "the last record");
        // Named mutexes are shared; a name is unique across both tables.
        let name = ph + 64;
        l.guest_write_bytes(name, b"\\SEM32\\M\0").unwrap();
        assert_eq!(l.dos_create_mutex_sem(1, name, ph + 48, 0, 1), NO_ERROR);
        let m = l.guest_read::<u32>(ph.wrapping_add(48)).unwrap();
        assert!(is_shared(m));
        assert_eq!(l.dos_create_mux_wait_sem(name, ph + 52, 0, ph + 16, DCMW_WAIT_ANY), ERROR_DUPLICATE_NAME);
        assert_eq!(l.dos_request_mutex_sem(1, m, 0), NO_ERROR, "recursive");
        assert_eq!(l.dos_release_mutex_sem(1, m), NO_ERROR);
        assert_eq!(l.dos_release_mutex_sem(1, m), NO_ERROR);
        assert_eq!(l.dos_release_mutex_sem(1, m), ERROR_NOT_OWNER);
        assert_eq!(l.dos_close_mutex_sem(m), NO_ERROR);
        assert_eq!(l.dos_close_mutex_sem(m), ERROR_INVALID_HANDLE);
    }

    #[test]
    fn muxwait_slots_round_trip_and_reject_junk() {
        let rec = |hsem, user| MuxWaitRecord { hsem, user };
        let m = Slot {
            generation_no: 1, attr: DC_SEM_SHARED | DCMW_WAIT_ALL, name: Some("\\SEM32\\MUX".into()),
            state: State::MuxWait { records: vec![rec(handle(3, 0), 7), rec(handle(4, 2), 8)], list: Some(SemKind::Mutex) },
            openers: vec![(proc(1, 100), 1)],
        };
        assert_eq!(Slot::decode(&m.encode()), Some(m.clone()));
        let empty = Slot { state: State::MuxWait { records: vec![], list: None }, attr: DCMW_WAIT_ANY, ..m.clone() };
        assert_eq!(Slot::decode(&empty.encode()), Some(empty.clone()));
        let mut b = m.encode();
        put_u32(&mut b, 12, MAX_MUXWAIT_SEMS as u32 + 1);
        assert_eq!(Slot::decode(&b), None, "too many records");
        let mut b = m.encode();
        put_u32(&mut b, 16, 0);
        assert_eq!(Slot::decode(&b), None, "records without a kind");
        let mut b = m.encode();
        put_u32(&mut b, 16, KIND_MUXWAIT);
        assert_eq!(Slot::decode(&b), None, "a muxwait list in a list");
        let mut b = m.encode();
        put_u32(&mut b, RECORDS_AT, 5);
        assert_eq!(Slot::decode(&b), None, "a private handle");
        let mut b = m.encode();
        put_u32(&mut b, RECORDS_AT + RECORD_BYTES, handle(3, 0));
        assert_eq!(Slot::decode(&b), None, "a handle twice");
        let mut b = m.encode();
        put_u32(&mut b, 8, DCMW_WAIT_ALL | DCMW_WAIT_ANY);
        assert_eq!(Slot::decode(&b), None, "both waits");
    }

    #[test]
    fn processes_share_muxwait_lists() {
        let (a, b) = pair();
        let rec = |hsem, user| MuxWaitRecord { hsem, user };
        let e1 = a.create_sem(None, DC_SEM_SHARED, State::event(false)).unwrap();
        let e2 = a.create_sem(None, DC_SEM_SHARED, State::event(false)).unwrap();
        let mux = a.create_mux(Some("\\SEM32\\ANY".into()), DCMW_WAIT_ANY, &[rec(e1, 1), rec(e2, 2)]).unwrap();
        assert_eq!(a.kind_of(mux), Some(SemKind::MuxWait));
        assert_eq!(a.create_mux(None, DCMW_WAIT_ANY, &[rec(mux, 1)]), Err(ERROR_WRONG_TYPE), "no muxwait in a list");
        assert_eq!(a.create_mux(None, DCMW_WAIT_ANY, &[rec(e1, 1), rec(e1, 2)]), Err(ERROR_DUPLICATE_HANDLE));
        assert_eq!(b.create_mux(None, DCMW_WAIT_ANY, &[rec(e1, 1)]), Err(ERROR_INVALID_HANDLE), "b has not opened e1");
        assert_eq!(a.create_mux(None, 0, &[rec(e1, 1)]), Err(ERROR_INVALID_PARAMETER));
        assert_eq!(b.try_mux(mux, 1, &mut MuxSeen::new()), Err(ERROR_INVALID_HANDLE), "not opened by b yet");
        assert_eq!(b.open(SemKind::MuxWait, Some("\\SEM32\\ANY"), 0), Ok(mux));
        assert_eq!(b.open(SemKind::Event, Some("\\SEM32\\ANY"), 0), Err(ERROR_SEM_NOT_FOUND));
        // b waits on members only a has open.
        assert_eq!(b.try_mux(mux, 1, &mut MuxSeen::new()), Ok(None));
        let seen = b.generation();
        assert_eq!(a.post(e2), NO_ERROR);
        assert_ne!(b.generation(), seen);
        assert_eq!(b.try_mux(mux, 1, &mut MuxSeen::new()), Ok(Some((2, false))));
        assert_eq!(b.query_mux(mux), Ok((vec![rec(e1, 1), rec(e2, 2)], DCMW_WAIT_ANY | DC_SEM_SHARED)));
        // The list changes for every process.
        assert_eq!(a.delete_mux_record(mux, e2), NO_ERROR);
        assert_eq!(a.delete_mux_record(mux, e2), ERROR_INVALID_HANDLE);
        assert_eq!(b.try_mux(mux, 1, &mut MuxSeen::new()), Ok(None), "e2 left the list");
        assert_eq!(a.delete_mux_record(mux, e1), NO_ERROR);
        assert_eq!(b.try_mux(mux, 1, &mut MuxSeen::new()), Err(ERROR_EMPTY_MUXWAIT));
        assert_eq!(a.delete_mux_record(mux, e1), ERROR_EMPTY_MUXWAIT);
        assert_eq!(a.add_mux_record(mux, rec(e1, 5)), NO_ERROR);
        assert_eq!(a.add_mux_record(mux, rec(e1, 5)), ERROR_DUPLICATE_HANDLE);
        assert_eq!(b.add_mux_record(mux, rec(e2, 6)), ERROR_INVALID_HANDLE, "b has not opened e2");
        // A member closed by its last opener ends the wait.
        assert_eq!(a.close(SemKind::Event, e1), NO_ERROR);
        assert_eq!(b.try_mux(mux, 1, &mut MuxSeen::new()), Err(ERROR_INVALID_HANDLE));
        assert_eq!(a.close(SemKind::MuxWait, mux), NO_ERROR);
        assert_eq!(b.close(SemKind::MuxWait, mux), NO_ERROR);
        assert_eq!(b.open(SemKind::MuxWait, None, mux), Err(ERROR_INVALID_HANDLE), "deleted with the last close");
    }

    #[test]
    fn a_shared_muxwait_takes_every_mutex_and_sees_dead_owners() {
        let (a, b) = pair();
        let rec = |hsem, user| MuxWaitRecord { hsem, user };
        let held = State::Mutex { owner: Some(Owner { proc: proc(1, 100), tid: 1 }), count: 1, died: None };
        let m1 = a.create_sem(None, DC_SEM_SHARED, held).unwrap();
        let m2 = a.create_sem(None, DC_SEM_SHARED, State::Mutex { owner: None, count: 0, died: None }).unwrap();
        let mux = a.create_mux(None, DC_SEM_SHARED | DCMW_WAIT_ALL, &[rec(m1, 1), rec(m2, 2)]).unwrap();
        assert_eq!(b.open(SemKind::MuxWait, None, mux), Ok(mux));
        assert_eq!(b.try_mux(mux, 4, &mut MuxSeen::new()), Ok(None), "a owns m1");
        assert_eq!(a.try_mux(mux, 1, &mut MuxSeen::new()), Ok(Some((2, false))), "the owner takes both");
        assert_eq!(a.query_mutex(m1), Ok((1, 1, 2, NO_ERROR)));
        assert_eq!(a.query_mutex(m2), Ok((1, 1, 1, NO_ERROR)));
        assert_eq!(b.try_mux(mux, 4, &mut MuxSeen::new()), Ok(None));
        assert_eq!(a.release(m2, 1), NO_ERROR);
        assert_eq!(b.try_mux(mux, 4, &mut MuxSeen::new()), Ok(None), "all of them, not just m2");
        a.owner_ended(1);
        assert_eq!(b.try_mux(mux, 4, &mut MuxSeen::new()), Ok(Some((2, true))), "m1's owner died");
        assert_eq!(a.query_mutex(m1), Ok((2, 4, 1, NO_ERROR)));
        assert_eq!(a.query_mutex(m2), Ok((2, 4, 1, NO_ERROR)));
    }

    #[test]
    fn the_api_calls_route_shared_muxwait_lists() {
        let l = loader_with_sems();
        let ph = DYNAMIC_ALLOC_BASE;
        assert_eq!(l.dos_create_event_sem(0, ph, DC_SEM_SHARED, 0), NO_ERROR);
        let shared = l.guest_read::<u32>(ph).unwrap();
        assert_eq!(l.dos_create_event_sem(0, ph + 4, 0, 0), NO_ERROR);
        let private = l.guest_read::<u32>(ph.wrapping_add(4)).unwrap();
        l.guest_write::<u32>(ph.wrapping_add(16), shared).unwrap();
        l.guest_write::<u32>(ph.wrapping_add(20), 10).unwrap();
        l.guest_write::<u32>(ph.wrapping_add(24), private).unwrap();
        l.guest_write::<u32>(ph.wrapping_add(28), 11).unwrap();
        let name = ph + 64;
        l.guest_write_bytes(name, b"\\SEM32\\LIST\0").unwrap();
        assert_eq!(l.dos_create_mux_wait_sem(name, ph + 8, 2, ph + 16, DCMW_WAIT_ANY), ERROR_WRONG_TYPE,
                   "a shared list holds shared semaphores only");
        l.guest_write::<u32>(ph.wrapping_add(24), 0x1234).unwrap();
        assert_eq!(l.dos_create_mux_wait_sem(name, ph + 8, 2, ph + 16, DCMW_WAIT_ANY), ERROR_INVALID_HANDLE);
        assert_eq!(l.dos_create_mux_wait_sem(name, ph + 8, 1, ph + 16, DCMW_WAIT_ANY), NO_ERROR);
        let mux = l.guest_read::<u32>(ph.wrapping_add(8)).unwrap();
        assert!(is_shared(mux), "a named muxwait list is the session's");
        assert_eq!(l.dos_create_mux_wait_sem(name, ph + 12, 1, ph + 16, DCMW_WAIT_ANY), ERROR_DUPLICATE_NAME);
        assert_eq!(l.dos_wait_mux_wait_sem(1, mux, 0, ph + 40), ERROR_TIMEOUT);
        assert_eq!(l.dos_post_event_sem(shared), NO_ERROR);
        assert_eq!(l.dos_wait_mux_wait_sem(1, mux, 0, ph + 40), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(ph.wrapping_add(40)), Some(10));
        l.guest_write::<u32>(ph.wrapping_add(24), private).unwrap();
        assert_eq!(l.dos_add_mux_wait_sem(mux, ph + 24), ERROR_WRONG_TYPE);
        l.guest_write::<u32>(ph.wrapping_add(48), 4).unwrap();
        assert_eq!(l.dos_query_mux_wait_sem(mux, ph + 48, ph + 80, ph + 52), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(ph.wrapping_add(48)), Some(1));
        assert_eq!(l.guest_read::<u32>(ph.wrapping_add(80)), Some(shared));
        assert_eq!(l.guest_read::<u32>(ph.wrapping_add(52)), Some(DCMW_WAIT_ANY | DC_SEM_SHARED));
        l.guest_write::<u32>(ph.wrapping_add(12), 0).unwrap();
        assert_eq!(l.dos_open_mux_wait_sem(name, ph + 12), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(ph.wrapping_add(12)), Some(mux));
        assert_eq!(l.dos_delete_mux_wait_sem(mux, shared), NO_ERROR);
        assert_eq!(l.dos_wait_mux_wait_sem(1, mux, 0, ph + 40), ERROR_EMPTY_MUXWAIT);
        assert_eq!(l.dos_close_mux_wait_sem(mux), NO_ERROR);
        assert_eq!(l.dos_close_mux_wait_sem(mux), NO_ERROR);
        assert_eq!(l.dos_close_mux_wait_sem(mux), ERROR_INVALID_HANDLE);
        assert_eq!(l.dos_add_mux_wait_sem(mux, ph + 24), ERROR_INVALID_HANDLE, "a list that is gone, not a wrong type");
    }

    #[test]
    fn a_segment_is_checked_before_use() {
        let plain = OwnedFd::from(tempfile::tempfile().unwrap());
        assert!(SharedSems::map(plain, proc(1, 1)).is_err(), "not a sealed memfd");
    }

    /// The clock word is one for every process of the session: a
    /// DosSetDateTime in one moves the other's clock (ADR-0039 addendum).
    #[test]
    fn the_clock_offset_is_the_sessions() {
        use super::super::clock::SessionClock;
        let (a, b) = pair();
        let first = SessionClock::with_offset(5_000);
        first.share(std::sync::Arc::new(a), true);
        let second = SessionClock::with_offset(0);
        second.share(std::sync::Arc::new(b), false);
        assert_eq!(second.offset_ms(), 5_000, "the creator's start offset");
        first.set_now_ms(4_102_444_800_000); // 2100-01-01 UTC
        assert!((second.now_ms() - 4_102_444_800_000).abs() < 1_000, "seen by the other process");
        assert_eq!(first.offset_ms(), second.offset_ms());
    }

    /// Code review 2026-12-04: a shared mutex's nested requests were
    /// unbounded; they stop with ERROR_TOO_MANY_SEM_REQUESTS.
    #[test]
    fn nested_requests_stop_at_the_limit() {
        let (a, _b) = pair();
        let who = Owner { proc: a.me(), tid: 1 };
        let mtx = a.create_sem(None, DC_SEM_SHARED,
            State::Mutex { owner: Some(who), count: MAX_SEM_REQUESTS - 1, died: None }).unwrap();
        assert_eq!(a.try_mutex(mtx, 1), Ok(Some(false)));
        assert_eq!(a.try_mutex(mtx, 1), Err(ERROR_TOO_MANY_SEM_REQUESTS));
        assert_eq!(a.query_mutex(mtx), Ok((1, 1, MAX_SEM_REQUESTS, NO_ERROR)), "unchanged");
        assert!(a.with_many(|m| m.mutex_requests_full(mtx, 1)));
        assert_eq!(a.with_many(|m| m.mutex_acquire(mtx, 1)), Err(ERROR_TOO_MANY_SEM_REQUESTS));
        assert_eq!(a.release(mtx, 1), NO_ERROR);
        assert_eq!(a.try_mutex(mtx, 1), Ok(Some(false)), "room again");
    }
}
