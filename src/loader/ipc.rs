// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Semaphores (event, mutex, muxwait) and queues of the OS/2 process.
//!
//! Semaphore behaviour from IBM's *Control Program Programming Reference*
//! and `<bsedos.h>` / `<bseerr.h>`:
//! - an event semaphore counts its posts: `DosPostEventSem` adds one
//!   (`ERROR_ALREADY_POSTED` when it was already posted, the count still
//!   goes up; `ERROR_TOO_MANY_POSTS` past 65535), `DosResetEventSem`
//!   returns the count and clears it (`ERROR_ALREADY_RESET` at 0),
//!   `DosQueryEventSem` returns it;
//! - a mutex semaphore has an owner thread and a request count (requests
//!   less releases), 0 when unowned (`DosQueryMutexSem`);
//! - a muxwait list holds at most 64 semaphores, all events or all mutexes
//!   (`ERROR_WRONG_TYPE`; a muxwait semaphore cannot be in a list), each
//!   once (`ERROR_DUPLICATE_HANDLE`); `DosWaitMuxWaitSem` waits for any or
//!   all of them (`DCMW_WAIT_ANY` / `DCMW_WAIT_ALL`) and takes the mutexes
//!   it waited for;
//! - named semaphores start with `\SEM32\` (`ERROR_INVALID_NAME`), are
//!   unique (`ERROR_DUPLICATE_NAME`) and shared; opening one by name or
//!   handle adds to its usage count, closing takes from it and the last
//!   close deletes the semaphore;
//! - closing a semaphore another thread is blocked on fails with
//!   `ERROR_SEM_BUSY` (EDM2: "Another thread in this process is blocked on
//!   the semaphore"); an owned mutex nobody waits for closes (the
//!   reference does not call it busy);
//! - a mutex whose owner thread ended without releasing it is left in the
//!   "owner died" state: `DosQueryMutexSem` reports the dead owner with
//!   `ERROR_SEM_OWNER_DIED`, and the next `DosRequestMutexSem` — or
//!   `DosWaitMuxWaitSem` that takes it — gets the mutex and
//!   `ERROR_SEM_OWNER_DIED`. The reference describes this for a process
//!   end; for a thread that ends while the process goes on, that the next
//!   requester becomes the owner and the state clears is Warpine's reading
//!   (unverified);
//! - a post of a `DCE_AUTORESET` event releases every thread that waits, of
//!   a `DCE_POSTONE` one a single thread, and it is reset at once. A post
//!   nobody waits for stays until the next wait (unverified, ADR-0247).
//!   Other flag bits are `ERROR_INVALID_PARAMETER`.
//!
//! Waking waiters: event and mutex waits block on their semaphore's own
//! condition variable. A muxwait wait cannot block on several, so every
//! change a muxwait list may wait for — a post, a release, an owner that
//! ended, a semaphore deleted, a record added or deleted — also bumps the
//! manager's `SemSignal` generation, and muxwait waiters block on that. A
//! waiter reads the generation before it looks at its list, so a change
//! between the look and the wait is never lost. `SemaphoreManager::wake_all`
//! wakes every waiter (event, mutex, muxwait) so that it looks at its stop
//! conditions again: whatever ends a thread or the process sets its flag
//! and then calls it.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, Condvar};
use std::time::Duration;
use super::constants::*;
use super::mutex_ext::MutexExt;
use super::shared_sem::{self, SharedSems};

/// The longest semaphore name, `\SEM32\` included.
const MAX_SEM_NAME: usize = 255;
/// The `DosCreateEventSem` flags.
const EVENT_FLAGS: u32 = DC_SEM_SHARED | DCE_POSTONE | DCE_AUTORESET;

/// A semaphore that counts the threads blocked on it (`ERROR_SEM_BUSY`).
pub trait Waiters {
    fn waiters_mut(&mut self) -> &mut u32;
    /// A thread left, and is no longer counted.
    fn left(&mut self) {}
}

pub struct EventSemaphore {
    /// Posts since the last reset.
    pub post_count: u32,
    /// Its `DCE_POSTONE` / `DCE_AUTORESET` flags.
    pub flags: u32,
    /// Threads in `DosWaitEventSem` on it.
    pub waiters: u32,
    /// `DCE_AUTORESET`: moves on with each post, which releases every
    /// thread that began to wait before it.
    pub epoch: u32,
    /// `DCE_POSTONE`: waiting threads that posts released and that have
    /// not run since; never more than `waiters`.
    pub passes: u32,
}

/// How a post of an event semaphore releases the threads that wait.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Release { AllAndStay, AllAndReset, One }

/// The epoch at which a muxwait wait first saw each event of its list.
pub type MuxSeen = HashMap<u32, u32>;

impl Waiters for EventSemaphore {
    fn waiters_mut(&mut self) -> &mut u32 { &mut self.waiters }

    /// A post that released a thread which left for another reason (its
    /// time was over, a signal) is not lost: the next wait gets it.
    fn left(&mut self) {
        if self.passes > self.waiters {
            self.passes = self.waiters;
            self.post_count = self.post_count.max(1);
        }
    }
}

impl EventSemaphore {
    pub fn new(posted: bool, flags: u32) -> Self {
        EventSemaphore { post_count: posted as u32, flags: flags & (DCE_POSTONE | DCE_AUTORESET), waiters: 0, epoch: 0, passes: 0 }
    }

    pub fn posted(&self) -> bool { self.post_count > 0 }

    fn release(&self) -> Release {
        if self.flags & DCE_POSTONE != 0 { Release::One }
        else if self.flags & DCE_AUTORESET != 0 { Release::AllAndReset }
        else { Release::AllAndStay }
    }

    /// `DosPostEventSem`: with `DCE_AUTORESET` it releases every thread
    /// that waits, with `DCE_POSTONE` one, and is reset at once. A post
    /// nobody waits for stays until the next wait (unverified, ADR-0247).
    pub fn post(&mut self) -> u32 {
        match self.release() {
            Release::AllAndReset => {
                self.epoch = self.epoch.wrapping_add(1);
                if self.waiters > 0 { return NO_ERROR; }
            }
            Release::One if self.passes < self.waiters => {
                self.passes += 1;
                return NO_ERROR;
            }
            Release::One | Release::AllAndStay => {}
        }
        if self.post_count >= MAX_EVENT_POSTS {
            return ERROR_TOO_MANY_POSTS;
        }
        self.post_count += 1;
        if self.post_count > 1 { ERROR_ALREADY_POSTED } else { NO_ERROR }
    }

    /// `DosResetEventSem`: the post count before the reset.
    pub fn reset(&mut self) -> Result<u32, u32> {
        if self.post_count == 0 {
            return Err(ERROR_ALREADY_RESET);
        }
        Ok(std::mem::take(&mut self.post_count))
    }

    /// A look of a thread that begins to wait: true when it is posted,
    /// which the wait takes.
    pub fn take(&mut self) -> bool {
        let posted = self.posted();
        if posted && self.release() != Release::AllAndStay { self.post_count = 0; }
        posted
    }

    /// A look of a thread that has waited since `epoch`, counted among the
    /// waiters: true when a post released it.
    pub fn released(&mut self, epoch: u32) -> bool {
        match self.release() {
            Release::One if self.passes > 0 => { self.passes -= 1; true }
            Release::AllAndReset if self.epoch != epoch => true,
            _ => self.take(),
        }
    }

    /// Whether event `h` ends a muxwait wait that keeps `seen`: posted, or
    /// posted and reset since the wait began.
    pub fn ends_mux(&self, h: u32, seen: &mut MuxSeen) -> bool {
        let since = *seen.entry(h).or_insert(self.epoch);
        self.posted() || (self.release() == Release::AllAndReset && self.epoch != since)
    }

    /// It ended a muxwait wait. Those waits are not counted, so of the
    /// posts of a `DCE_POSTONE` semaphore, each of which releases one,
    /// this takes no more than its own.
    pub fn take_for_mux(&mut self) {
        match self.release() {
            Release::One => self.post_count = self.post_count.saturating_sub(1),
            Release::AllAndReset => self.post_count = 0,
            Release::AllAndStay => {}
        }
    }
}

pub struct MutexSemaphore {
    /// Warpine vCPU id of the owning thread (`threads::tid_of_vcpu` gives its tid).
    pub owner_vcpu: Option<u32>,
    /// Requests less releases by the owner, also by one that ended.
    pub request_count: u32,
    /// The owner ended without releasing the mutex: its thread id, kept
    /// for `DosQueryMutexSem` (its vCPU may run another thread by now).
    pub died_tid: Option<u32>,
    /// Threads in `DosRequestMutexSem` on it.
    pub waiters: u32,
}

impl Waiters for MutexSemaphore {
    fn waiters_mut(&mut self) -> &mut u32 { &mut self.waiters }
}

impl MutexSemaphore {
    pub fn new(owner: Option<u32>) -> Self {
        MutexSemaphore { owner_vcpu: owner, request_count: owner.is_some() as u32, died_tid: None, waiters: 0 }
    }

    /// Whether thread `vcpu` can take the mutex without waiting.
    pub fn available_to(&self, vcpu: u32) -> bool {
        self.died_tid.is_some() || self.owner_vcpu.is_none_or(|o| o == vcpu)
    }

    /// Whether thread `vcpu` owns the mutex (a new thread on a dead owner's
    /// reused vCPU does not).
    pub fn owned_by(&self, vcpu: u32) -> bool {
        self.died_tid.is_none() && self.owner_vcpu == Some(vcpu)
    }

    /// Whether `vcpu` owns the mutex and has requested it
    /// `MAX_SEM_REQUESTS` times: one more request is refused.
    pub fn requests_full(&self, vcpu: u32) -> bool {
        self.owned_by(vcpu) && self.request_count >= MAX_SEM_REQUESTS
    }

    /// Take (or take again) the mutex for `vcpu`; it must be available.
    /// True when its last owner had died (`ERROR_SEM_OWNER_DIED`);
    /// `ERROR_TOO_MANY_SEM_REQUESTS` when its owner holds the most
    /// requests (code review 2026-12-04: the count grew until it
    /// overflowed).
    pub fn acquire(&mut self, vcpu: u32) -> Result<bool, u32> {
        if self.died_tid.take().is_some() {
            self.owner_vcpu = Some(vcpu);
            self.request_count = 1;
            return Ok(true);
        }
        if self.requests_full(vcpu) {
            return Err(ERROR_TOO_MANY_SEM_REQUESTS);
        }
        if self.owner_vcpu == Some(vcpu) {
            self.request_count += 1;
        } else {
            self.owner_vcpu = Some(vcpu);
            self.request_count = 1;
        }
        Ok(false)
    }

    /// `DosReleaseMutexSem` by `vcpu`; true when the mutex is free now.
    pub fn release(&mut self, vcpu: u32) -> Result<bool, u32> {
        if !self.owned_by(vcpu) {
            return Err(ERROR_NOT_OWNER);
        }
        self.request_count -= 1;
        if self.request_count == 0 {
            self.owner_vcpu = None;
        }
        Ok(self.request_count == 0)
    }

    /// Thread `vcpu` (thread id `tid`) ended: a mutex it owned goes to the
    /// owner-died state. True when it owned this one.
    pub fn owner_ended(&mut self, vcpu: u32, tid: u32) -> bool {
        if !self.owned_by(vcpu) {
            return false;
        }
        self.died_tid = Some(tid);
        true
    }
}

/// The generation counter muxwait waiters block on (see the module notes).
/// Its lock is a leaf: nothing else is locked while it is held.
#[derive(Default)]
pub struct SemSignal {
    generation: Mutex<u64>,
    cond: Condvar,
}

impl SemSignal {
    /// The current generation; read it before looking at the semaphores.
    pub fn generation(&self) -> u64 {
        *self.generation.lock_or_recover()
    }

    /// Something a muxwait list may wait for changed: wake its waiters.
    pub fn bump(&self) {
        let mut g = self.generation.lock_or_recover();
        *g = g.wrapping_add(1);
        self.cond.notify_all();
    }

    /// Block until the generation is no longer `seen` or `timeout` passes.
    pub fn wait_change(&self, seen: u64, timeout: Duration) {
        let g = self.generation.lock_or_recover();
        drop(self.cond.wait_timeout_while(g, timeout, |g| *g == seen)
            .unwrap_or_else(|e| e.into_inner()));
    }
}

/// The kind of a semaphore handle and a muxwait list's record, decoded
/// with the shared slots (`session_records.rs`).
pub use super::session_records::{MuxWaitRecord, SemKind};

pub struct MuxWaitSemaphore {
    pub records: Vec<MuxWaitRecord>,
    /// The kind of the semaphores in the list (`None` while it is empty).
    pub kind: Option<SemKind>,
    pub wait_all: bool,
    /// Threads in `DosWaitMuxWaitSem` on it.
    pub waiters: u32,
}

pub type EventArc = Arc<(Mutex<EventSemaphore>, Condvar)>;
pub type MutexArc = Arc<(Mutex<MutexSemaphore>, Condvar)>;
pub type MuxArc = Arc<Mutex<MuxWaitSemaphore>>;

/// Counts a thread among a muxwait semaphore's waiters while it lives.
pub struct MuxWaiting(MuxArc);

impl MuxWaiting {
    pub fn new(mux: MuxArc) -> Self {
        mux.lock_or_recover().waiters += 1;
        MuxWaiting(mux)
    }
}

impl Drop for MuxWaiting {
    fn drop(&mut self) {
        let mut m = self.0.lock_or_recover();
        m.waiters = m.waiters.saturating_sub(1);
    }
}

enum SemObject {
    Event(EventArc),
    Mutex(MutexArc),
    MuxWait(MuxArc),
}

impl SemObject {
    fn kind(&self) -> SemKind {
        match self {
            SemObject::Event(_) => SemKind::Event,
            SemObject::Mutex(_) => SemKind::Mutex,
            SemObject::MuxWait(_) => SemKind::MuxWait,
        }
    }

    /// Threads blocked on the semaphore.
    fn waiters(&self) -> u32 {
        match self {
            SemObject::Event(a) => a.0.lock_or_recover().waiters,
            SemObject::Mutex(a) => a.0.lock_or_recover().waiters,
            SemObject::MuxWait(a) => a.lock_or_recover().waiters,
        }
    }
}

struct SemEntry {
    object: SemObject,
    /// Upper-cased name (names are not case-sensitive, like file names).
    name: Option<String>,
    attr: u32,
    /// Usage count: the create plus every open, less the closes.
    opens: u32,
}

/// Post shared event `h` only while its slot still has generation `gen_no`
/// (an asynchronous I/O queue's event, ADR-0185 addendum 2026-12-13).
pub fn post_shared_if_generation(shared: &super::SharedState, h: u32, gen_no: u32) -> u32 {
    let Some(sems) = shared.shared_sems.get() else { return ERROR_INVALID_HANDLE };
    let signal = Arc::clone(&shared.sem_mgr.lock_or_recover().signal);
    let rc = sems.post_if_generation(h, gen_no);
    if rc != ERROR_INVALID_HANDLE { signal.bump(); }
    rc
}

/// Post event semaphore `h` of this process or of the session: a shared
/// one without `sem_mgr` held, as its post waits for the session's
/// semaphore segment lock, which other processes hold (ADR-0193 rule 5,
/// round three); the muxwait waiters of this process are woken as
/// `SemaphoreManager::post_event` wakes them.
pub fn post_any(shared: &super::SharedState, h: u32) -> u32 {
    if !shared_sem::is_shared(h) {
        return shared.sem_mgr.lock_or_recover().post_event(h);
    }
    let Some(sems) = shared.shared_sems.get() else { return ERROR_INVALID_HANDLE };
    let signal = Arc::clone(&shared.sem_mgr.lock_or_recover().signal);
    let rc = sems.post(h);
    if rc != ERROR_INVALID_HANDLE { signal.bump(); }
    rc
}

pub struct SemaphoreManager {
    sems: HashMap<u32, SemEntry>,
    next_handle: u32,
    /// Wakes muxwait waiters; cloned out and waited on without this
    /// manager's lock.
    pub signal: Arc<SemSignal>,
    /// The session's shared semaphores (`shared_sem.rs`): named and
    /// `DC_SEM_SHARED` events and mutexes, handles with `SHARED_SEM_BIT`.
    pub shared: Option<Arc<SharedSems>>,
}

/// The canonical form of a semaphore name: upper case, `\SEM32\…`, not
/// too long (`ERROR_INVALID_NAME`).
pub fn canonical_sem_name(name: &str) -> Result<String, u32> {
    let upper = name.to_ascii_uppercase();
    if !upper.starts_with(SEM32_PREFIX) || upper.len() == SEM32_PREFIX.len() || upper.len() > MAX_SEM_NAME {
        return Err(ERROR_INVALID_NAME);
    }
    Ok(upper)
}

impl Default for SemaphoreManager {
    fn default() -> Self { Self::new() }
}

impl SemaphoreManager {
    pub fn new() -> Self {
        SemaphoreManager { sems: HashMap::new(), next_handle: 1, signal: Arc::default(), shared: None }
    }

    /// Something a waiter may wait for changed: wake muxwait waiters here
    /// and, for lists that hold shared semaphores, on the session's word.
    fn bump(&self) {
        self.signal.bump();
        if let Some(s) = &self.shared { s.notify(); }
    }

    /// Whether a semaphore of this process has the (canonical) name.
    pub fn local_name_exists(&self, name: &str) -> bool {
        self.sems.values().any(|e| e.name.as_deref() == Some(name))
    }

    /// Check a new semaphore's name: `\SEM32\…`, not too long, not in use
    /// here or by a shared semaphore of the session.
    fn check_new_name(&self, name: Option<&str>) -> Result<Option<String>, u32> {
        let Some(name) = name else { return Ok(None) };
        let upper = canonical_sem_name(name)?;
        if self.local_name_exists(&upper) { return Err(ERROR_DUPLICATE_NAME); }
        // A session segment too busy to look gives ERROR_SEM_BUSY.
        if let Some(s) = self.shared.as_ref() && s.name_exists(&upper)? { return Err(ERROR_DUPLICATE_NAME); }
        Ok(Some(upper))
    }

    fn insert(&mut self, name: Option<&str>, attr: u32, object: SemObject) -> Result<u32, u32> {
        if self.sems.len() >= MAX_PRIVATE_SEMS {
            return Err(ERROR_TOO_MANY_HANDLES);
        }
        let name = self.check_new_name(name)?;
        let h = self.next_handle;
        self.next_handle = self.next_handle.checked_add(1).ok_or(ERROR_TOO_MANY_HANDLES)?;
        self.sems.insert(h, SemEntry { object, name, attr, opens: 1 });
        Ok(h)
    }

    /// `DosCreateEventSem`: `DC_SEM_SHARED`, `DCE_POSTONE`, `DCE_AUTORESET`.
    pub fn create_event(&mut self, name: Option<&str>, attr: u32, posted: bool) -> Result<u32, u32> {
        if attr & !EVENT_FLAGS != 0 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let sem = EventSemaphore::new(posted, attr);
        self.insert(name, attr, SemObject::Event(Arc::new((Mutex::new(sem), Condvar::new()))))
    }

    /// `DosCreateMutexSem`; `owner` is the creating thread's vCPU when it
    /// is created owned.
    pub fn create_mutex(&mut self, name: Option<&str>, attr: u32, owner: Option<u32>) -> Result<u32, u32> {
        if attr & !DC_SEM_SHARED != 0 { return Err(ERROR_INVALID_PARAMETER); }
        let sem = MutexSemaphore::new(owner);
        self.insert(name, attr, SemObject::Mutex(Arc::new((Mutex::new(sem), Condvar::new()))))
    }

    /// `DosCreateMuxWaitSem`.
    pub fn create_mux(&mut self, name: Option<&str>, attr: u32, records: &[MuxWaitRecord]) -> Result<u32, u32> {
        let wait_all = check_mux_attr(attr)?;
        let kind = self.check_records(None, &[], records)?;
        let mux = MuxWaitSemaphore { records: records.to_vec(), kind, wait_all, waiters: 0 };
        self.insert(name, attr, SemObject::MuxWait(Arc::new(Mutex::new(mux))))
    }

    /// The kind of the semaphores of `records` once they join a list of
    /// `existing` records of `kind`, or why they cannot.
    fn check_records(&self, kind: Option<SemKind>, existing: &[MuxWaitRecord], records: &[MuxWaitRecord])
        -> Result<Option<SemKind>, u32> {
        check_mux_records(kind, existing, records, |h| self.kind_of(h))
    }

    pub fn kind_of(&self, h: u32) -> Option<SemKind> {
        if shared_sem::is_shared(h) {
            return self.shared.as_ref()?.kind_of(h);
        }
        self.sems.get(&h).map(|e| e.object.kind())
    }

    /// Whether `h` is an event semaphore (of this process or shared).
    pub fn is_event(&self, h: u32) -> bool {
        self.kind_of(h) == Some(SemKind::Event)
    }

    pub fn get_event(&self, h: u32) -> Option<EventArc> {
        match self.sems.get(&h).map(|e| &e.object) {
            Some(SemObject::Event(a)) => Some(Arc::clone(a)),
            _ => None,
        }
    }

    /// Whether `h` is a shared event semaphore: created with
    /// `DC_SEM_SHARED` or with a name (named semaphores are shared).
    pub fn is_shared_event(&self, h: u32) -> bool {
        if shared_sem::is_shared(h) {
            return self.is_event(h);
        }
        self.sems.get(&h).is_some_and(|e| matches!(e.object, SemObject::Event(_))
            && (e.attr & DC_SEM_SHARED != 0 || e.name.is_some()))
    }

    pub fn get_mutex(&self, h: u32) -> Option<MutexArc> {
        match self.sems.get(&h).map(|e| &e.object) {
            Some(SemObject::Mutex(a)) => Some(Arc::clone(a)),
            _ => None,
        }
    }

    pub fn get_mux(&self, h: u32) -> Option<MuxArc> {
        match self.sems.get(&h).map(|e| &e.object) {
            Some(SemObject::MuxWait(a)) => Some(Arc::clone(a)),
            _ => None,
        }
    }

    /// `DosOpen*Sem`: by `name`, else by handle `h`; the handle opened.
    pub fn open(&mut self, kind: SemKind, name: Option<&str>, h: u32) -> Result<u32, u32> {
        let h = match name {
            Some(name) => {
                let upper = name.to_ascii_uppercase();
                self.sems.iter()
                    .find(|(_, e)| e.name.as_deref() == Some(upper.as_str()) && e.object.kind() == kind)
                    .map(|(&h, _)| h)
                    .ok_or(ERROR_SEM_NOT_FOUND)?
            }
            None => h,
        };
        let entry = self.sems.get_mut(&h)
            .filter(|e| e.object.kind() == kind)
            .ok_or(ERROR_INVALID_HANDLE)?;
        if entry.opens >= MAX_SEM_OPENS {
            return Err(ERROR_TOO_MANY_OPENS);
        }
        entry.opens += 1;
        Ok(h)
    }

    /// How many entries `check_invariants` walks.
    pub fn table_size(&self) -> usize { self.sems.len() }

    /// The semaphore table's invariants (ADR-0193 rule 8): an owned mutex
    /// has requests and an unowned one none (a dead owner's keeps its vCPU
    /// and requests, until the next request), every entry has a use. A muxwait
    /// list may name a semaphore closed since (`close` allows it; a wait on
    /// the list then fails), so its records are not held to the table
    /// (code review 2026-12-12: the check panicked on that legal state).
    pub fn check_invariants(&self) -> Result<(), String> {
        for (&h, e) in &self.sems {
            if e.opens == 0 { return Err(format!("semaphore {h:#x} has no use left")); }
            match &e.object {
                SemObject::Mutex(m) => {
                    let m = m.0.lock_or_recover();
                    if m.died_tid.is_some() && m.owner_vcpu.is_none() {
                        return Err(format!("mutex {h:#x}: owner died, yet it had none"));
                    }
                    if m.owner_vcpu.is_some() != (m.request_count > 0) {
                        return Err(format!("mutex {h:#x}: owner {:?} with {} requests", m.owner_vcpu, m.request_count));
                    }
                }
                SemObject::MuxWait(_) | SemObject::Event(_) => {}
            }
        }
        Ok(())
    }

    /// The process's own mutexes held now (requests above 0), with the
    /// vCPU of each owner: what the cross-table check holds to the live
    /// threads (round eight K2).
    pub fn held_mutexes(&self) -> Vec<(u32, u32)> {
        self.sems.iter().filter_map(|(&h, e)| match &e.object {
            SemObject::Mutex(m) => {
                let m = m.0.lock_or_recover();
                m.owner_vcpu.filter(|_| m.died_tid.is_none()).map(|v| (h, v))
            }
            _ => None,
        }).collect()
    }

    /// `DosClose*Sem`: one use less; the last one deletes the semaphore.
    /// `ERROR_SEM_BUSY` while another thread is blocked on it.
    pub fn close(&mut self, kind: SemKind, h: u32) -> u32 {
        let Some(entry) = self.sems.get_mut(&h).filter(|e| e.object.kind() == kind) else {
            return ERROR_INVALID_HANDLE;
        };
        if entry.object.waiters() > 0 {
            return ERROR_SEM_BUSY;
        }
        self.one_use_less(kind, h)
    }

    /// [`Self::close`] whoever waits: an open that is taken back.
    pub fn one_use_less(&mut self, kind: SemKind, h: u32) -> u32 {
        let Some(entry) = self.sems.get_mut(&h).filter(|e| e.object.kind() == kind) else {
            return ERROR_INVALID_HANDLE;
        };
        entry.opens -= 1;
        if entry.opens == 0 {
            self.sems.remove(&h);
            // A muxwait wait on a list that holds it fails now.
            self.bump();
        }
        NO_ERROR
    }

    /// `DosPostEventSem` (and the posts of timers and pipes): one post,
    /// waiters woken.
    pub fn post_event(&self, h: u32) -> u32 {
        if shared_sem::is_shared(h) {
            let rc = self.shared.as_ref().map_or(ERROR_INVALID_HANDLE, |s| s.post(h));
            if rc != ERROR_INVALID_HANDLE { self.signal.bump(); }
            return rc;
        }
        let Some(sem) = self.get_event(h) else { return ERROR_INVALID_HANDLE };
        let rc = {
            let (lock, cvar) = &*sem;
            let rc = lock.lock_or_recover().post();
            cvar.notify_all();
            rc
        };
        self.bump();
        rc
    }

    /// `DosReleaseMutexSem` by thread `vcpu`.
    pub fn release_mutex(&self, h: u32, vcpu: u32) -> u32 {
        let Some(sem) = self.get_mutex(h) else { return ERROR_INVALID_HANDLE };
        let freed = match sem.0.lock_or_recover().release(vcpu) {
            Ok(freed) => freed,
            Err(e) => return e,
        };
        if freed {
            sem.1.notify_all();
            self.bump();
        }
        NO_ERROR
    }

    /// Thread `vcpu` (thread id `tid`) ended: every mutex it owned goes to
    /// the owner-died state and its waiters are woken. How many it owned.
    pub fn owner_ended(&self, vcpu: u32, tid: u32) -> usize {
        if let Some(s) = &self.shared { s.owner_ended(tid); }
        let mut n = 0;
        for e in self.sems.values() {
            if let SemObject::Mutex(a) = &e.object && a.0.lock_or_recover().owner_ended(vcpu, tid) {
                n += 1;
                a.1.notify_all();
            }
        }
        if n > 0 {
            self.bump();
        }
        n
    }

    /// Every mutex a thread of this process owns is thread `vcpu`'s
    /// (`tid`), which runs the exit list.
    pub fn pass_mutexes_to(&self, vcpu: u32, tid: u32) {
        if let Some(s) = &self.shared { s.pass_mutexes_to(tid); }
        for e in self.sems.values() {
            if let SemObject::Mutex(a) = &e.object {
                let mut m = a.0.lock_or_recover();
                if m.died_tid.is_none() && m.owner_vcpu.is_some() { m.owner_vcpu = Some(vcpu); }
            }
        }
    }

    /// Wake every thread blocked on a semaphore of this process, so that it
    /// looks at its stop conditions again (a thread or the process ending:
    /// set the flag first, then call this). Each semaphore's lock is held
    /// while it is notified, so a waiter between its check and its wait is
    /// not missed.
    pub fn wake_all(&self) {
        for e in self.sems.values() {
            match &e.object {
                SemObject::Event(a) => { let _g = a.0.lock_or_recover(); a.1.notify_all(); }
                SemObject::Mutex(a) => { let _g = a.0.lock_or_recover(); a.1.notify_all(); }
                SemObject::MuxWait(_) => {}
            }
        }
        self.bump();
    }

    /// `DosAddMuxWaitSem`.
    pub fn add_mux_record(&self, hmux: u32, rec: MuxWaitRecord) -> u32 {
        let Some(mux) = self.get_mux(hmux) else { return ERROR_INVALID_HANDLE };
        let mut mux = mux.lock_or_recover();
        match self.check_records(mux.kind, &mux.records, &[rec]) {
            Ok(kind) => {
                mux.kind = kind;
                mux.records.push(rec);
                drop(mux);
                self.bump();
                NO_ERROR
            }
            Err(e) => e,
        }
    }

    /// `DosDeleteMuxWaitSem`.
    pub fn delete_mux_record(&self, hmux: u32, hsem: u32) -> u32 {
        let Some(mux) = self.get_mux(hmux) else { return ERROR_INVALID_HANDLE };
        let mut mux = mux.lock_or_recover();
        if mux.records.is_empty() {
            return ERROR_EMPTY_MUXWAIT;
        }
        let Some(pos) = mux.records.iter().position(|r| r.hsem == hsem) else {
            return ERROR_INVALID_HANDLE;
        };
        mux.records.remove(pos);
        if mux.records.is_empty() {
            mux.kind = None;
        }
        drop(mux);
        // A wait for all of them may be complete now.
        self.bump();
        NO_ERROR
    }

    /// `DosQueryMuxWaitSem`: the records and the attribute flags (a named
    /// semaphore is shared).
    pub fn query_mux(&self, hmux: u32) -> Result<(Vec<MuxWaitRecord>, u32), u32> {
        let entry = self.sems.get(&hmux).ok_or(ERROR_INVALID_HANDLE)?;
        let SemObject::MuxWait(mux) = &entry.object else { return Err(ERROR_INVALID_HANDLE) };
        let shared = if entry.name.is_some() { DC_SEM_SHARED } else { 0 };
        Ok((mux.lock_or_recover().records.clone(), entry.attr | shared))
    }

    /// One look at muxwait semaphore `hmux` for thread `vcpu`: the user
    /// value of the record that ends the wait and whether a mutex it took
    /// had lost its owner (`ERROR_SEM_OWNER_DIED`), or `None` to wait on.
    /// The mutexes waited for are taken, and `DCE_POSTONE` /
    /// `DCE_AUTORESET` events that end the wait are reset. `seen` lives as
    /// long as the wait.
    /// Waiting for any semaphore takes the first ready one in list order;
    /// waiting for all returns the last record's user value.
    pub fn try_mux(&self, hmux: u32, vcpu: u32, seen: &mut MuxSeen) -> Result<Option<(u32, bool)>, u32> {
        let mux = self.get_mux(hmux).ok_or(ERROR_INVALID_HANDLE)?;
        let mux = mux.lock_or_recover();
        let Some(last) = mux.records.last() else { return Err(ERROR_EMPTY_MUXWAIT) };
        if mux.records.iter().any(|r| shared_sem::is_shared(r.hsem)) {
            drop(mux);
            return self.mixed_mux(hmux)?.ok_or(ERROR_INVALID_HANDLE)?.try_take(vcpu, seen);
        }
        if mux.kind == Some(SemKind::Mutex) {
            let arcs = mux.records.iter()
                .map(|r| self.get_mutex(r.hsem).ok_or(ERROR_INVALID_HANDLE))
                .collect::<Result<Vec<_>, _>>()?;
            let mut guards: Vec<_> = arcs.iter().map(|a| a.0.lock_or_recover()).collect();
            if mux.wait_all {
                if !guards.iter().all(|g| g.available_to(vcpu)) { return Ok(None) }
                // All or none: a full one refuses before any is taken.
                if guards.iter().any(|g| g.requests_full(vcpu)) { return Err(ERROR_TOO_MANY_SEM_REQUESTS) }
                let died = guards.iter_mut().try_fold(false, |died, g| Ok::<_, u32>(g.acquire(vcpu)? | died))?;
                return Ok(Some((last.user, died)));
            }
            let Some(i) = guards.iter().position(|g| g.available_to(vcpu)) else { return Ok(None) };
            let died = guards[i].acquire(vcpu)?;
            return Ok(Some((mux.records[i].user, died)));
        }
        let arcs = mux.records.iter()
            .map(|r| self.get_event(r.hsem).ok_or(ERROR_INVALID_HANDLE))
            .collect::<Result<Vec<_>, _>>()?;
        let mut guards: Vec<_> = arcs.iter().map(|a| a.0.lock_or_recover()).collect();
        // Every one is looked at: each notes when this wait first saw it.
        let ready: Vec<bool> = mux.records.iter().zip(&guards).map(|(r, g)| g.ends_mux(r.hsem, seen)).collect();
        if mux.wait_all {
            if !ready.iter().all(|&r| r) { return Ok(None) }
            guards.iter_mut().for_each(|g| g.take_for_mux());
            return Ok(Some((last.user, false)));
        }
        let Some(i) = ready.iter().position(|&r| r) else { return Ok(None) };
        guards[i].take_for_mux();
        Ok(Some((mux.records[i].user, false)))
    }
}

impl SemaphoreManager {
    /// A list holding shared semaphores, taken out of the manager with its
    /// local members (`None`: a list of this process's semaphores only), so
    /// that the session's lock is waited for without the manager's
    /// (ADR-0193 rule 5).
    pub fn mixed_mux(&self, hmux: u32) -> Result<Option<MixedMux>, u32> {
        let arc = self.get_mux(hmux).ok_or(ERROR_INVALID_HANDLE)?;
        let mux = arc.lock_or_recover();
        if !mux.records.iter().any(|r| shared_sem::is_shared(r.hsem)) { return Ok(None); }
        let shared = self.shared.clone().ok_or(ERROR_INVALID_HANDLE)?;
        let handles = mux.records.iter().map(|r| r.hsem).collect();
        let events = mux.records.iter().map(|r| self.get_event(r.hsem)).collect();
        let mutexes = mux.records.iter().map(|r| self.get_mutex(r.hsem)).collect();
        drop(mux);
        Ok(Some(MixedMux { mux: arc, handles, events, mutexes, shared }))
    }
}

/// A muxwait list with shared semaphores, its members as they were when it
/// was taken out of the manager (`SemaphoreManager::mixed_mux`).
pub struct MixedMux {
    mux: MuxArc,
    handles: Vec<u32>,
    events: Vec<Option<EventArc>>,
    mutexes: Vec<Option<MutexArc>>,
    shared: Arc<SharedSems>,
}

impl MixedMux {
    /// `try_mux` for the list: all its members looked at (and taken) under
    /// the session's lock, waited for at most `SEGMENT_LOCK_BOUND`
    /// (`ERROR_SEM_BUSY`); `Ok(None)`, as not ready, when the list changed
    /// since it was taken (the wait loop takes it again).
    pub fn try_take(&self, vcpu: u32, seen: &mut MuxSeen) -> Result<Option<(u32, bool)>, u32> {
        let mux = self.mux.lock_or_recover();
        if !mux.records.iter().map(|r| r.hsem).eq(self.handles.iter().copied()) { return Ok(None); }
        self.shared.with_many_bounded(|m| try_mixed_mux(&mux, &self.events, &self.mutexes, m, vcpu, seen))?
    }
}

/// A mixed list's look: its local members `events` / `mutexes` (by
/// record), the shared ones through `m`, under the session's lock.
fn try_mixed_mux(mux: &MuxWaitSemaphore, events: &[Option<EventArc>], mutexes: &[Option<MutexArc>],
                 m: &mut shared_sem::Many, vcpu: u32, seen: &mut MuxSeen) -> Result<Option<(u32, bool)>, u32>
{
    let tid = super::threads::tid_of_vcpu(vcpu);
    let last = mux.records.last().ok_or(ERROR_EMPTY_MUXWAIT)?;
    // Local members are locked for the whole look, like `try_mux`.
    enum Member<'g> {
        LocalEvent(std::sync::MutexGuard<'g, EventSemaphore>),
        LocalMutex(std::sync::MutexGuard<'g, MutexSemaphore>),
        Shared(u32),
    }
    let want = mux.kind.ok_or(ERROR_EMPTY_MUXWAIT)?;
    let mut members = Vec::with_capacity(mux.records.len());
    for (i, r) in mux.records.iter().enumerate() {
        members.push(if shared_sem::is_shared(r.hsem) {
            if m.kind_of(r.hsem) != Some(want) { return Err(ERROR_INVALID_HANDLE); }
            Member::Shared(r.hsem)
        } else if want == SemKind::Event {
            Member::LocalEvent(events[i].as_ref().ok_or(ERROR_INVALID_HANDLE)?.0.lock_or_recover())
        } else {
            Member::LocalMutex(mutexes[i].as_ref().ok_or(ERROR_INVALID_HANDLE)?.0.lock_or_recover())
        });
    }
    // Every one is looked at: an event notes when this wait first saw it.
    let ready: Vec<bool> = mux.records.iter().zip(&members).map(|(r, mem)| match mem {
        Member::LocalEvent(g) => g.ends_mux(r.hsem, seen),
        Member::LocalMutex(g) => g.available_to(vcpu),
        Member::Shared(h) => if want == SemKind::Event { m.event_ends_mux(*h, seen) }
                             else { m.mutex_available(*h, tid) == Some(true) },
    }).collect();
    let full = |mem: &Member, m: &shared_sem::Many| match mem {
        Member::LocalEvent(_) => false,
        Member::LocalMutex(g) => g.requests_full(vcpu),
        Member::Shared(h) => want == SemKind::Mutex && m.mutex_requests_full(*h, tid),
    };
    let take = |mem: &mut Member, m: &mut shared_sem::Many| -> Result<bool, u32> {
        match mem {
            Member::LocalEvent(g) => { g.take_for_mux(); Ok(false) }
            Member::LocalMutex(g) => g.acquire(vcpu),
            Member::Shared(h) => if want == SemKind::Event { m.event_take_for_mux(*h); Ok(false) }
                                 else { m.mutex_acquire(*h, tid) },
        }
    };
    if mux.wait_all {
        if !ready.iter().all(|&r| r) { return Ok(None); }
        // All or none: a full mutex refuses before any member is taken.
        if members.iter().any(|mem| full(mem, m)) { return Err(ERROR_TOO_MANY_SEM_REQUESTS); }
        let died = members.iter_mut().try_fold(false, |d, mem| Ok::<_, u32>(take(mem, m)? | d))?;
        return Ok(Some((last.user, died)));
    }
    let Some(i) = ready.iter().position(|&r| r) else { return Ok(None) };
    let died = take(&mut members[i], m)?;
    Ok(Some((mux.records[i].user, died)))
}

/// The kind of the semaphores of `records` once they join a list of
/// `existing` records of `kind`, or why they cannot: at most
/// `MAX_MUXWAIT_SEMS`, each a known event or mutex (`kind_of`), all of one
/// kind, each once.
pub fn check_mux_records(kind: Option<SemKind>, existing: &[MuxWaitRecord], records: &[MuxWaitRecord],
                         kind_of: impl Fn(u32) -> Option<SemKind>) -> Result<Option<SemKind>, u32> {
    if existing.len() + records.len() > MAX_MUXWAIT_SEMS {
        return Err(ERROR_TOO_MANY_SEMAPHORES);
    }
    let mut kind = kind;
    for (i, rec) in records.iter().enumerate() {
        let k = kind_of(rec.hsem).ok_or(ERROR_INVALID_HANDLE)?;
        if k == SemKind::MuxWait || kind.is_some_and(|kind| kind != k) {
            return Err(ERROR_WRONG_TYPE);
        }
        kind = Some(k);
        if existing.iter().chain(&records[..i]).any(|r| r.hsem == rec.hsem) {
            return Err(ERROR_DUPLICATE_HANDLE);
        }
    }
    Ok(kind)
}

/// `DosCreateMuxWaitSem` flags: whether the list waits for all its
/// semaphores. Exactly one of `DCMW_WAIT_ANY` / `DCMW_WAIT_ALL`, beside
/// `DC_SEM_SHARED`.
pub fn check_mux_attr(attr: u32) -> Result<bool, u32> {
    if attr & !(DC_SEM_SHARED | DCMW_WAIT_ANY | DCMW_WAIT_ALL) != 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    match attr & (DCMW_WAIT_ANY | DCMW_WAIT_ALL) {
        DCMW_WAIT_ANY => Ok(false),
        DCMW_WAIT_ALL => Ok(true),
        _ => Err(ERROR_INVALID_PARAMETER),
    }
}

#[derive(Debug, Clone)]
pub struct QueueEntry {
    /// The writer's `pbData` and `cbData`, given to the reader as they are
    /// (code review 2026-12-04: each read copied the data into a block
    /// nobody freed, and a pointer passed with a count of 0 came back as
    /// another address). A queue belongs to its process, so the address
    /// is the reader's too. 64 bits: a WE program's data may lie past
    /// 4 GB (ADR-0213 stage 3b); a 32-bit program's is below it.
    pub addr: u64,
    pub len: u32,
    pub event: u32,
    pub priority: u32,
    /// Its element code (DosPeekQueue, DosReadQueue), unique in its queue.
    pub id: u32,
    /// The writer's process id (`REQUESTDATA.pid`).
    pub pid: u32,
}

impl OS2Queue {
    /// Put `entry` in its place by the queue's order: last (FIFO), first
    /// (LIFO), or after every element of its priority or higher
    /// (`QUE_PRIORITY`: 15 first, equal priorities first in first out).
    pub fn insert(&mut self, entry: QueueEntry) {
        match self.attr & QUE_ORDER {
            QUE_LIFO => self.items.push_front(entry),
            QUE_PRIORITY => {
                let at = self.items.iter().position(|e| e.priority < entry.priority).unwrap_or(self.items.len());
                self.items.insert(at, entry);
            }
            _ => self.items.push_back(entry),
        }
    }

    /// DosWriteQueue's work, for a writer of this process or another: put
    /// `entry` in (its code is given here, a priority above
    /// `MAX_QUEUE_PRIORITY` lowered to that) and wake who waits. The
    /// semaphore to post, once the queue's lock is let go; an error when
    /// the queue holds as much as it may.
    pub fn add(&mut self, mut entry: QueueEntry) -> Result<Option<u32>, u32> {
        // What one queue holds is bounded (security audit 2026-11-25: a
        // writer looping on a queue nobody reads filled the session); the
        // data stays the writer's, so only its record counts.
        if self.items.len() >= MAX_QUEUE_ITEMS { return Err(ERROR_QUE_NO_MEMORY); }
        entry.priority = entry.priority.min(MAX_QUEUE_PRIORITY);
        entry.id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.insert(entry);
        // All: a DosPeekQueue that waits leaves the element to the others.
        self.cond.notify_all();
        Ok(self.hev)
    }

    /// Whether a request that does not wait may give semaphore `hev`: the
    /// first one given is the queue's from then on.
    pub fn takes_semaphore(&self, hev: u32) -> bool { self.hev.is_none_or(|h| h == hev) }
}

/// DosWriteQueue's work on a queue of this process, whoever writes: the
/// element goes in and the semaphore the queue's reader gave is posted,
/// after the queue's lock (its post takes the semaphores').
pub fn add_to_queue(shared: &super::SharedState, queue: &Mutex<OS2Queue>, entry: QueueEntry) -> u32 {
    let added = queue.lock_or_recover().add(entry);
    match added {
        Ok(hev) => {
            // Posted before and not yet reset, or closed: nothing to say.
            if let Some(hev) = hev { post_any(shared, hev); }
            NO_ERROR
        }
        Err(rc) => rc,
    }
}

/// The most elements one queue holds (Warpine's limit; OS/2 bounds a queue
/// by the memory of its elements' records).
pub const MAX_QUEUE_ITEMS: usize = 1 << 16;

pub struct OS2Queue {
    /// Which of this process's queues it is ([`super::session_records::NamedQueue::serial`]).
    pub serial: u64,
    pub name: String,
    pub items: VecDeque<QueueEntry>,
    pub attr: u32,
    /// The next element code.
    pub next_id: u32,
    /// The event semaphore each new element posts: the one the first
    /// DosReadQueue or DosPeekQueue that did not wait gave.
    pub hev: Option<u32>,
    pub cond: Arc<Condvar>,
    pub cond_lock: Arc<Mutex<bool>>,
}

/// What a closed queue handle stood for.
#[derive(Debug, PartialEq, Eq)]
pub enum ClosedQueue {
    /// This process's own, which leaves the session's table.
    Own { name: String, serial: u64 },
    /// Another process's.
    Remote,
}

pub struct QueueManager {
    queues: HashMap<u32, Arc<Mutex<OS2Queue>>>,
    /// Queues of other processes opened here (`queue_remote.rs`): their
    /// handles come from the same numbers.
    remote: HashMap<u32, Arc<super::queue_remote::RemoteQueue>>,
    next_handle: u32,
    /// The queues made so far.
    made: u64,
    /// This process's queue listener runs (`queue_remote::start_listener`).
    pub listening: bool,
}

impl Default for QueueManager {
    fn default() -> Self { Self::new() }
}

impl QueueManager {
    pub fn new() -> Self {
        QueueManager { queues: HashMap::new(), remote: HashMap::new(), next_handle: 1, made: 0, listening: false }
    }
    /// A new queue named `name` (canonical: upper case), its handle;
    /// `ERROR_QUE_INVALID_NAME` for a name without the `\QUEUES\`
    /// prefix, `ERROR_QUE_DUPLICATE` for one in use (Control Program
    /// Reference; code review 2026-12-03), `ERROR_INVALID_PARAMETER` for
    /// flags or an order there are not.
    pub fn create_named(&mut self, name: &str, attr: u32) -> Result<u32, u32> {
        if attr & !(QUE_ORDER | QUE_CONVERT_ADDRESS) != 0 || attr & QUE_ORDER == QUE_ORDER {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let name = name.to_ascii_uppercase();
        if !name.starts_with(QUEUE_NAME_PREFIX) || name.len() == QUEUE_NAME_PREFIX.len() {
            return Err(ERROR_QUE_INVALID_NAME);
        }
        if self.find_by_name(&name).is_some() {
            return Err(ERROR_QUE_DUPLICATE);
        }
        Ok(self.create(name, attr))
    }

    /// How many entries `check_invariants` walks.
    pub fn table_size(&self) -> usize { self.queues.len() + self.remote.len() }

    /// The queue table's invariants (ADR-0193 rule 8): no handle names both
    /// a queue of this process and another's, and no queue holds more than
    /// `MAX_QUEUE_ITEMS` elements.
    pub fn check_invariants(&self) -> Result<(), String> {
        if let Some(h) = self.queues.keys().find(|h| self.remote.contains_key(h)) {
            return Err(format!("queue handle {h:#x} names a queue of this process and another's"));
        }
        if let Some((h, _)) = self.queues.iter().find(|(_, q)| q.lock_or_recover().items.len() > MAX_QUEUE_ITEMS) {
            return Err(format!("queue {h:#x} holds more than {MAX_QUEUE_ITEMS} elements"));
        }
        Ok(())
    }

    /// A queue handle not in use, counted up and wrapping (ADR-0193 rule
    /// 2: an unchecked count ended the process at its end).
    fn next_queue_handle(&mut self) -> u32 {
        let (queues, remote) = (&self.queues, &self.remote);
        super::pm_types::next_free_handle(&mut self.next_handle, 1, |h| queues.contains_key(&h) || remote.contains_key(&h))
    }

    pub fn create(&mut self, name: String, attr: u32) -> u32 {
        let h = self.next_queue_handle();
        self.made += 1;
        self.queues.insert(h, Arc::new(Mutex::new(OS2Queue {
            serial: self.made, name, items: VecDeque::new(), attr, next_id: 1, hev: None,
            cond: Arc::new(Condvar::new()), cond_lock: Arc::new(Mutex::new(false)),
        })));
        h
    }
    pub fn get(&self, h: u32) -> Option<Arc<Mutex<OS2Queue>>> {
        self.queues.get(&h).cloned()
    }
    /// This process's queue `name`, if it is still the one numbered `serial`.
    pub fn named_as(&self, name: &str, serial: u64) -> Option<Arc<Mutex<OS2Queue>>> {
        self.get(self.find_by_name(name)?).filter(|q| q.lock_or_recover().serial == serial)
    }
    /// A handle for another process's queue.
    pub fn open_remote(&mut self, q: super::queue_remote::RemoteQueue) -> u32 {
        let h = self.next_queue_handle();
        self.remote.insert(h, Arc::new(q));
        h
    }
    /// The other process's queue handle `h` stands for.
    pub fn get_remote(&self, h: u32) -> Option<Arc<super::queue_remote::RemoteQueue>> {
        self.remote.get(&h).cloned()
    }
    /// Close handle `h`; None when there is none.
    pub fn close(&mut self, h: u32) -> Option<ClosedQueue> {
        if let Some(q) = self.queues.remove(&h) {
            let q = q.lock_or_recover();
            return Some(ClosedQueue::Own { name: q.name.clone(), serial: q.serial });
        }
        self.remote.remove(&h).map(|_| ClosedQueue::Remote)
    }
    pub fn find_by_name(&self, name: &str) -> Option<u32> {
        for (&h, q_arc) in &self.queues {
            if q_arc.lock_or_recover().name.eq_ignore_ascii_case(name) {
                return Some(h);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// ADR-0193 rule 2: the queue handle count wraps past its end, skipping
    /// handles in use, instead of overflowing (which ended the process).
    #[test]
    fn queue_handles_wrap_and_skip_live_ones() {
        let mut m = QueueManager::new();
        let first = m.create("\\QUEUES\\A".into(), 0);
        m.next_handle = u32::MAX;
        let last = m.create("\\QUEUES\\B".into(), 0);
        assert_eq!(last, u32::MAX);
        let wrapped = m.create("\\QUEUES\\C".into(), 0);
        assert_ne!(wrapped, first, "a live handle is skipped");
        assert!(m.get(first).is_some() && m.get(wrapped).is_some());
    }

    /// Code review 2026-12-03: names need the \QUEUES\ prefix and are
    /// unique (any case), and elements leave in the queue's order.
    #[test]
    fn queues_check_names_and_keep_their_order() {
        let mut qm = QueueManager::new();
        assert_eq!(qm.create_named("NOPREFIX", QUE_FIFO), Err(ERROR_QUE_INVALID_NAME));
        assert_eq!(qm.create_named("\\QUEUES\\", QUE_FIFO), Err(ERROR_QUE_INVALID_NAME));
        for attr in [3, 8, 0x8000_0000] { assert_eq!(qm.create_named("\\QUEUES\\F", attr), Err(ERROR_INVALID_PARAMETER)); }
        let fifo = qm.create_named("\\queues\\a", QUE_FIFO).unwrap();
        assert_eq!(qm.create_named("\\QUEUES\\A", QUE_LIFO), Err(ERROR_QUE_DUPLICATE));
        assert_eq!(qm.find_by_name("\\Queues\\a"), Some(fifo));
        let lifo = qm.create_named("\\QUEUES\\L", QUE_LIFO).unwrap();
        let prio = qm.create_named("\\QUEUES\\P", QUE_PRIORITY).unwrap();
        let order = |h: u32, prios: &[u32]| {
            let q = qm.get(h).unwrap();
            let mut q = q.lock().unwrap();
            for (i, &p) in prios.iter().enumerate() {
                q.insert(QueueEntry { addr: 0, len: 0, event: i as u32, priority: p, id: i as u32 + 1, pid: 1 });
            }
            q.items.iter().map(|e| e.event).collect::<Vec<_>>()
        };
        assert_eq!(order(fifo, &[0, 0, 0]), [0, 1, 2]);
        assert_eq!(order(lifo, &[0, 0, 0]), [2, 1, 0]);
        assert_eq!(order(prio, &[1, 5, 1, 15]), [3, 1, 0, 2], "highest first, equal ones in order");
    }

    /// A process has up to 64K private semaphores (Control Program Guide);
    /// one more is ERROR_TOO_MANY_HANDLES, and closing one makes room.
    #[test]
    fn private_semaphores_are_limited_to_64k() {
        let mut sm = SemaphoreManager::new();
        let mut last = 0;
        for _ in 0..MAX_PRIVATE_SEMS {
            last = sm.create_event(None, 0, false).unwrap();
        }
        assert_eq!(sm.create_event(None, 0, false), Err(ERROR_TOO_MANY_HANDLES));
        assert_eq!(sm.create_mutex(None, 0, None), Err(ERROR_TOO_MANY_HANDLES));
        assert_eq!(sm.close(SemKind::Event, last), NO_ERROR);
        assert!(sm.create_mutex(None, 0, None).is_ok());
    }

    #[test]
    fn signal_wait_ends_on_a_bump() {
        let signal = Arc::new(SemSignal::default());
        let seen = signal.generation();
        let s2 = signal.clone();
        let t = std::thread::spawn(move || {
            let start = Instant::now();
            s2.wait_change(seen, Duration::from_secs(30));
            start.elapsed()
        });
        std::thread::sleep(Duration::from_millis(20));
        signal.bump();
        assert!(t.join().unwrap() < Duration::from_secs(10));
        // A bump between the look and the wait is not lost.
        let seen = signal.generation();
        signal.bump();
        let start = Instant::now();
        signal.wait_change(seen, Duration::from_secs(30));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn changes_bump_the_signal() {
        let mut sm = SemaphoreManager::new();
        let ev = sm.create_event(None, 0, false).unwrap();
        let m = sm.create_mutex(None, 0, Some(1)).unwrap();
        let mux = sm.create_mux(None, DCMW_WAIT_ANY, &[MuxWaitRecord { hsem: ev, user: 1 }]).unwrap();
        let mut g = sm.signal.generation();
        let mut bumped = |sm: &SemaphoreManager| {
            let now = sm.signal.generation();
            let b = now != g;
            g = now;
            b
        };
        sm.post_event(ev);
        assert!(bumped(&sm), "post");
        assert_eq!(sm.release_mutex(m, 2), ERROR_NOT_OWNER);
        assert!(!bumped(&sm), "a failed release");
        assert_eq!(sm.release_mutex(m, 1), NO_ERROR);
        assert!(bumped(&sm), "release");
        sm.delete_mux_record(mux, ev);
        assert!(bumped(&sm), "record deleted");
        sm.add_mux_record(mux, MuxWaitRecord { hsem: ev, user: 1 });
        assert!(bumped(&sm), "record added");
        sm.wake_all();
        assert!(bumped(&sm), "wake_all");
        assert_eq!(sm.owner_ended(1, 1), 0);
        assert!(!bumped(&sm), "no mutex owned");
        assert_eq!(sm.close(SemKind::MuxWait, mux), NO_ERROR);
        assert!(bumped(&sm), "deleted");
    }

    /// Code review 2026-12-12: closing a list's member before the list is a
    /// common cleanup order, and the table check took it as broken.
    #[test]
    fn invariants_take_a_muxwait_list_with_a_closed_member() {
        let mut sm = SemaphoreManager::new();
        let ev = sm.create_event(None, 0, false).unwrap();
        let mux = sm.create_mux(None, DCMW_WAIT_ANY, &[MuxWaitRecord { hsem: ev, user: 1 }]).unwrap();
        assert_eq!(sm.close(SemKind::Event, ev), NO_ERROR);
        assert_eq!(sm.check_invariants(), Ok(()));
        assert_eq!(sm.close(SemKind::MuxWait, mux), NO_ERROR);
    }

    /// K6: the table check takes a dead owner's mutex (its vCPU and requests
    /// kept) as sound, and a broken one as not.
    #[test]
    fn invariants_take_a_dead_owners_mutex() {
        let mut sm = SemaphoreManager::new();
        let h = sm.create_mutex(None, 0, Some(2)).unwrap();
        assert_eq!(sm.check_invariants(), Ok(()));
        assert!(sm.get_mutex(h).unwrap().0.lock_or_recover().owner_ended(2, 2));
        assert_eq!(sm.check_invariants(), Ok(()), "owner died");
        sm.get_mutex(h).unwrap().0.lock_or_recover().request_count = 0;
        assert!(sm.check_invariants().is_err(), "a dead owner's requests are kept");
    }

    #[test]
    fn mutex_owner_died_state() {
        let mut m = MutexSemaphore::new(Some(7));
        assert_eq!(m.acquire(7), Ok(false));
        assert_eq!(m.request_count, 2);
        assert!(m.owner_ended(7, 7));
        assert!(!m.owner_ended(7, 7), "only once");
        assert!(m.available_to(9) && !m.owned_by(7));
        assert_eq!(m.release(7), Err(ERROR_NOT_OWNER));
        assert_eq!(m.acquire(9), Ok(true), "the next owner hears of it");
        assert_eq!(m.acquire(9), Ok(false));
        assert_eq!(m.release(9), Ok(false));
        assert_eq!(m.release(9), Ok(true));
        assert_eq!(m.owner_vcpu, None);
    }

    /// Code review 2026-12-04: nested requests of a mutex were unbounded,
    /// so the count overflowed. The owner's 65536th request is refused with
    /// ERROR_TOO_MANY_SEM_REQUESTS, alone or through a muxwait list, and a
    /// muxwait list waiting for all takes none of its mutexes then.
    #[test]
    fn mutex_requests_stop_at_the_limit() {
        let mut m = MutexSemaphore::new(Some(7));
        m.request_count = MAX_SEM_REQUESTS - 1;
        assert_eq!(m.acquire(7), Ok(false));
        assert!(m.requests_full(7) && !m.requests_full(8));
        assert_eq!(m.acquire(7), Err(ERROR_TOO_MANY_SEM_REQUESTS));
        assert_eq!(m.request_count, MAX_SEM_REQUESTS, "unchanged");
        assert_eq!(m.release(7), Ok(false));
        assert_eq!(m.acquire(7), Ok(false), "room again");

        let mut sm = SemaphoreManager::new();
        let full = sm.create_mutex(None, 0, Some(1)).unwrap();
        let other = sm.create_mutex(None, 0, None).unwrap();
        sm.get_mutex(full).unwrap().0.lock_or_recover().request_count = MAX_SEM_REQUESTS;
        let recs = [MuxWaitRecord { hsem: other, user: 1 }, MuxWaitRecord { hsem: full, user: 2 }];
        let all = sm.create_mux(None, DCMW_WAIT_ALL, &recs).unwrap();
        assert_eq!(sm.try_mux(all, 1, &mut MuxSeen::new()), Err(ERROR_TOO_MANY_SEM_REQUESTS));
        assert_eq!(sm.get_mutex(other).unwrap().0.lock_or_recover().owner_vcpu, None, "none taken");
        let any = sm.create_mux(None, DCMW_WAIT_ANY, &recs[1..]).unwrap();
        assert_eq!(sm.try_mux(any, 1, &mut MuxSeen::new()), Err(ERROR_TOO_MANY_SEM_REQUESTS));
    }
}
