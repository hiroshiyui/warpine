// SPDX-License-Identifier: GPL-3.0-or-later
//
//! OS/2 1.x semaphores and timers for 16-bit programs (ADR-0050 addendum):
//! `DosSemSet` (143), `DosSemClear` (141), `DosSemWait` (142),
//! `DosSemSetWait` (20), `DosSemRequest` (140), `DosMuxSemWait` (22),
//! `DosCreateSem` (24), `DosOpenSem` (25), `DosCloseSem` (23),
//! `DosFSRamSemRequest` (161) / `DosFSRamSemClear` (162), `DosPMSemWait`
//! (574) / `DosPMMuxSemWait` (575), `DosTimerAsync` (29), `DosTimerStart`
//! (30), `DosTimerStop` (31).
//!
//! After Open Watcom's 16-bit `bsedos.h` (prototypes, `MUXSEMLIST`,
//! `DOSFSRSEM`) and `bseerr.h`. A semaphore is set or clear; a wait ends
//! when it is clear, a request takes it (sets it) once it is.
//!
//! - **RAM semaphores**: the `HSEM` is a far pointer to a ULONG of the
//!   program's, nonzero while set. Requests in one process are made atomic
//!   by `Sem16State::lock`; waiters sleep on its condition variable and look
//!   again every `POLL` (so a RAM semaphore in shared memory works across
//!   processes too).
//! - **System semaphores** (`\SEM\` names): slots of the session's shared
//!   semaphore segment (`shared_sem.rs`, kind `Sys16`), whose handles have
//!   bit 31 set — no 16:16 pointer Warpine gives out has it. One made with
//!   `NoExclusive` 0 (`CSEM_PRIVATE`) is exclusive: only its owner (the
//!   thread that set or requested it) clears it, and may request it again;
//!   when the owning process ends it is clear and the next request returns
//!   `ERROR_SEM_OWNER_DIED`.
//! - **Timers** clear their semaphore from a host thread after the interval
//!   (`DosTimerStart`: every interval until `DosTimerStop`).
//!
//! Warpine's own (unverified): a timeout of -1 waits for ever, 0 does not
//! wait; `DosSemWait` and `DosSemSetWait` on an exclusive semaphore do not
//! take it; `DosCreateSem` of an existing name is `ERROR_ALREADY_EXISTS`,
//! a name without `\SEM\` `ERROR_INVALID_NAME`; `DosCloseSem` of a RAM
//! semaphore is `ERROR_INVALID_HANDLE`; a `MUXSEMLIST` of 0 or more than 16
//! semaphores is `ERROR_INVALID_LIST_FORMAT`; timer handles count from 1.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use log::debug;

use super::constants::*;
use super::ipc::SemKind;
use super::mutex_ext::MutexExt;
use super::ne_file16::NeArgs;
use super::shared_sem::{State, SEM16_PREFIX};

/// How often a waiter looks again without a wake-up.
const POLL: Duration = Duration::from_millis(20);
/// Semaphores a `MUXSEMLIST` holds at most.
const MAX_MUX16: usize = 16;
/// `NoExclusive` 0: an exclusive system semaphore.
const CSEM_PRIVATE: u32 = 0;
/// Bit 31: a system semaphore's handle.
const SYSTEM_BIT: u32 = 0x8000_0000;
/// `DOSFSRSEM` offsets: pid, tid, cUsage, sem.
const FS_PID: u32 = 2;
const FS_TID: u32 = 4;
const FS_USAGE: u32 = 6;
const FS_SEM: u32 = 10;

/// The process's 1.x semaphore state.
#[derive(Default)]
pub struct Sem16State {
    lock: Mutex<()>,
    cond: Condvar,
    timers: Mutex<HashMap<u16, Arc<AtomicBool>>>,
    next_timer: AtomicU16,
}

/// What an `HSEM` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sem {
    /// A RAM semaphore: the flat address of its ULONG.
    Ram(u32),
    /// A system semaphore's shared handle.
    System(u32),
}

impl Sem16State {
    /// Wake the waiters to look again (a RAM semaphore changed elsewhere).
    pub(crate) fn notify(&self) { self.cond.notify_all(); }
}

impl super::Loader {
    fn sem16(&self, hsem: u32) -> Result<Sem, u32> {
        if hsem & SYSTEM_BIT != 0 { return Ok(Sem::System(hsem)); }
        let (sel, off) = ((hsem >> 16) as u16, hsem & 0xFFFF);
        if sel & !3 == 0 { return Err(ERROR_INVALID_HANDLE); }
        Ok(Sem::Ram(self.gdt_entry_base(sel).wrapping_add(off)))
    }

    fn system_sems(&self) -> Result<&super::shared_sem::SharedSems, u32> {
        self.shared.shared_sems.get().map(|s| &**s).ok_or(ERROR_TOO_MANY_SEMAPHORES)
    }

    fn ram_value(&self, addr: u32) -> Result<u32, u32> {
        self.guest_read::<u32>(addr).ok_or(ERROR_INVALID_HANDLE)
    }

    fn ram_store(&self, addr: u32, v: u32) -> u32 {
        if self.guest_write::<u32>(addr, v).is_none() { return ERROR_INVALID_HANDLE; }
        self.shared.sem16.cond.notify_all();
        NO_ERROR
    }

    /// `DosSemSet`.
    fn sem16_set(&self, s: Sem, tid: u32) -> u32 {
        match s {
            Sem::Ram(a) => { let _g = self.shared.sem16.lock.lock_or_recover(); self.ram_store(a, 1) }
            Sem::System(h) => self.system_sems().map_or_else(|e| e, |ss| ss.sys16_set(h, tid)),
        }
    }

    /// `DosSemClear`.
    fn sem16_clear(&self, s: Sem, tid: u32) -> u32 {
        match s {
            Sem::Ram(a) => { let _g = self.shared.sem16.lock.lock_or_recover(); self.ram_store(a, 0) }
            Sem::System(h) => self.system_sems().map_or_else(|e| e, |ss| ss.sys16_clear(h, tid)),
        }
    }

    /// One look for a request: `Some(rc)` when taken.
    fn sem16_try_request(&self, s: Sem, tid: u32) -> Result<Option<u32>, u32> {
        match s {
            Sem::Ram(a) => {
                let _g = self.shared.sem16.lock.lock_or_recover();
                if self.ram_value(a)? != 0 { return Ok(None); }
                Ok(Some(self.ram_store(a, 1)))
            }
            Sem::System(h) => self.system_sems()?.sys16_try_request(h, tid),
        }
    }

    fn sem16_is_clear(&self, s: Sem) -> Result<bool, u32> {
        match s {
            Sem::Ram(a) => Ok(self.ram_value(a)? == 0),
            Sem::System(h) => self.system_sems()?.sys16_clear_now(h),
        }
    }

    /// Look with `check` until it answers, the timeout passes
    /// (`ERROR_SEM_TIMEOUT`) or the thread must stop (`ERROR_INTERRUPT`).
    fn sem16_wait(&self, timeout: i32, mut check: impl FnMut() -> Result<Option<u32>, u32>) -> u32 {
        let deadline = (timeout >= 0).then(|| Instant::now() + Duration::from_millis(timeout as u64));
        loop {
            match check() {
                Ok(Some(rc)) => return rc,
                Err(e) => return e,
                Ok(None) => {}
            }
            if deadline.is_some_and(|d| Instant::now() >= d) { return ERROR_SEM_TIMEOUT; }
            if self.stop_or_restart() { return ERROR_INTERRUPT; }
            let g = self.shared.sem16.lock.lock_or_recover();
            let _ = self.shared.sem16.cond.wait_timeout(g, POLL);
        }
    }

    fn sem16_wait_clear(&self, s: Sem, timeout: i32) -> u32 {
        self.sem16_wait(timeout, || Ok(self.sem16_is_clear(s)?.then_some(NO_ERROR)))
    }

    /// `DosMuxSemWait(pIndex, pList, timeout)`: the first clear semaphore's
    /// index.
    fn mux_sem_wait16(&self, p_index: u32, p_list: u32, timeout: i32) -> u32 {
        let Some(n) = self.guest_read::<u16>(p_list) else { return ERROR_INVALID_PARAMETER };
        if n == 0 || n as usize > MAX_MUX16 { return ERROR_INVALID_LIST_FORMAT; }
        let mut sems = Vec::new();
        for i in 0..u32::from(n) {
            let Some(h) = self.guest_read::<u32>(p_list.wrapping_add(2).wrapping_add(i.wrapping_mul(6)).wrapping_add(2)) else { return ERROR_INVALID_PARAMETER };
            match self.sem16(h) { Ok(s) => sems.push(s), Err(e) => return e }
        }
        self.sem16_wait(timeout, || {
            for (i, &s) in sems.iter().enumerate() {
                if self.sem16_is_clear(s)? {
                    if p_index != 0 { let _ = self.guest_write::<u16>(p_index, i as u16); }
                    return Ok(Some(NO_ERROR));
                }
            }
            Ok(None)
        })
    }

    /// `DosFSRamSemRequest(pSem, timeout)`: a RAM semaphore with an owner
    /// (pid, tid) and a use count; its owner requests it again.
    fn fs_ram_sem_request(&self, p: u32, timeout: i32, tid: u32) -> u32 {
        let pid = self.shared.process_id() as u16;
        self.sem16_wait(timeout, || {
            let _g = self.shared.sem16.lock.lock_or_recover();
            let r = |o| self.guest_read::<u16>(p.wrapping_add(o)).ok_or(ERROR_INVALID_PARAMETER);
            let (owner_pid, owner_tid, usage) = (r(FS_PID)?, r(FS_TID)?, r(FS_USAGE)?);
            let sem = self.guest_read::<u32>(p.wrapping_add(FS_SEM)).ok_or(ERROR_INVALID_PARAMETER)?;
            let w = |o, v: u16| self.guest_write::<u16>(p.wrapping_add(o), v).ok_or(ERROR_INVALID_PARAMETER);
            if sem != 0 && owner_pid == pid && u32::from(owner_tid) == tid {
                // Code review 2026-12-04: the 16-bit use count wrapped to
                // 0, and the owner could no longer clear it.
                let Some(usage) = usage.checked_add(1) else { return Ok(Some(ERROR_TOO_MANY_SEM_REQUESTS)) };
                w(FS_USAGE, usage)?;
                return Ok(Some(NO_ERROR));
            }
            if sem != 0 { return Ok(None); }
            w(FS_PID, pid)?;
            w(FS_TID, tid as u16)?;
            w(FS_USAGE, 1)?;
            Ok(Some(self.ram_store(p + FS_SEM, 1)))
        })
    }

    /// `DosFSRamSemClear(pSem)`: one use less; the last clears it.
    fn fs_ram_sem_clear(&self, p: u32, tid: u32) -> u32 {
        let _g = self.shared.sem16.lock.lock_or_recover();
        let pid = self.shared.process_id() as u16;
        let (Some(owner_pid), Some(owner_tid), Some(usage)) =
            (self.guest_read::<u16>(p.wrapping_add(FS_PID)), self.guest_read::<u16>(p.wrapping_add(FS_TID)), self.guest_read::<u16>(p.wrapping_add(FS_USAGE))) else {
            return ERROR_INVALID_PARAMETER;
        };
        if owner_pid != pid || u32::from(owner_tid) != tid || usage == 0 { return ERROR_EXCL_SEM_ALREADY_OWNED; }
        if usage > 1 {
            let _ = self.guest_write::<u16>(p.wrapping_add(FS_USAGE), usage - 1);
            return NO_ERROR;
        }
        let _ = self.guest_write_bytes(p.wrapping_add(FS_PID), &[0; 6]);
        self.ram_store(p + FS_SEM, 0)
    }

    /// `DosCreateSem(NoExclusive, phSem, pszName)` / `DosOpenSem(phSem,
    /// pszName)`.
    fn create_or_open_sem16(&self, create: Option<u32>, ph: u32, p_name: u32) -> u32 {
        let name = self.read_guest_string(p_name).to_ascii_uppercase();
        if !name.starts_with(SEM16_PREFIX) || name.len() == SEM16_PREFIX.len()
            || !super::shared_sem::valid_name(&name) {
            return ERROR_INVALID_NAME;
        }
        let sems = match self.system_sems() { Ok(s) => s, Err(e) => return e };
        let h = match create {
            Some(no_exclusive) => sems.create_sem(Some(name), u32::from(no_exclusive != CSEM_PRIVATE),
                State::Sys16 { set: false, owner: None, count: 0, died: None })
                .map_err(|e| if e == ERROR_DUPLICATE_NAME { ERROR_ALREADY_EXISTS } else { e }),
            None => sems.open(SemKind::Sys16, Some(&name), 0),
        };
        match h {
            Ok(h) => if ph == 0 || self.guest_write::<u32>(ph, h).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR },
            Err(e) => e,
        }
    }

    /// `DosTimerAsync` / `DosTimerStart`: clear `s` after `ms` (`repeat`:
    /// every `ms`); the timer's handle at `ph`.
    /// As the 32-bit timers (`dostimer.rs`, code review 2026-12-03): at
    /// most `MAX_DOS_TIMERS` at once (`ERROR_TS_NOTIMER`), an interval of
    /// at least one clock tick, a handle not in use, and a thread that
    /// cannot be started an error rather than a panic.
    fn timer16(&self, ms: u32, s: Sem, ph: u32, repeat: bool) -> u32 {
        let stop = Arc::new(AtomicBool::new(false));
        let id = {
            let mut timers = self.shared.sem16.timers.lock_or_recover();
            if timers.len() >= super::dostimer::MAX_DOS_TIMERS { return ERROR_TS_NOTIMER; }
            let id = loop {
                let id = self.shared.sem16.next_timer.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                if id != 0 && !timers.contains_key(&id) { break id; }
            };
            timers.insert(id, stop.clone());
            id
        };
        if ph != 0 && self.guest_write::<u16>(ph, id).is_none() {
            self.shared.sem16.timers.lock_or_recover().remove(&id);
            return ERROR_INVALID_PARAMETER;
        }
        let (vm, shared) = (Arc::clone(&self.vm), Arc::clone(&self.shared));
        let thread_stop = stop.clone();
        let spawned = std::thread::Builder::new().name("dostimer16".into()).spawn(move || {
            let stop = thread_stop;
            let loader = super::Loader { vm, shared };
            let interval = super::dostimer::rounded_interval(ms);
            loop {
                let due = Instant::now() + interval;
                while Instant::now() < due {
                    if stop.load(Ordering::Relaxed) || loader.shutting_down() { return; }
                    std::thread::sleep(POLL.min(due.saturating_duration_since(Instant::now())));
                }
                if stop.load(Ordering::Relaxed) { return; }
                loader.sem16_clear(s, 0);
                if !repeat { break; }
            }
            loader.shared.sem16.timers.lock_or_recover().remove(&id);
        });
        if spawned.is_err() {
            self.shared.sem16.timers.lock_or_recover().remove(&id);
            return ERROR_TS_NOTIMER;
        }
        NO_ERROR
    }

    /// Run 16-bit semaphore or timer call `ord`; `None` when it is not one.
    pub(crate) fn ne_sem_call(&self, vcpu_id: u32, ord: u16, a: &NeArgs) -> Option<u32> {
        let tid = super::threads::tid_of_vcpu(vcpu_id);
        let timeout = |off| a.d(off) as i32;
        let with = |h: u32, f: &dyn Fn(Sem) -> u32| self.sem16(h).map_or_else(|e| e, f);
        let rc = match ord {
            143 => with(a.d(0), &|s| self.sem16_set(s, tid)),
            141 => with(a.d(0), &|s| self.sem16_clear(s, tid)),
            142 | 574 => with(a.d(4), &|s| self.sem16_wait_clear(s, timeout(0))),
            20 => with(a.d(4), &|s| match self.sem16_set(s, tid) {
                NO_ERROR => self.sem16_wait_clear(s, timeout(0)),
                e => e,
            }),
            140 => with(a.d(4), &|s| self.sem16_wait(timeout(0), || self.sem16_try_request(s, tid))),
            22 | 575 => self.mux_sem_wait16(a.far(8), a.far(4), timeout(0)),
            24 => self.create_or_open_sem16(Some(u32::from(a.w(8))), a.far(4), a.far(0)),
            25 => self.create_or_open_sem16(None, a.far(4), a.far(0)),
            23 => match self.sem16(a.d(0)) {
                Ok(Sem::System(h)) => self.system_sems().map_or_else(|e| e, |ss| ss.close(SemKind::Sys16, h)),
                Ok(Sem::Ram(_)) | Err(_) => ERROR_INVALID_HANDLE,
            },
            161 => self.fs_ram_sem_request(a.far(4), timeout(0), tid),
            162 => self.fs_ram_sem_clear(a.far(0), tid),
            29 | 30 => with(a.d(4), &|s| self.timer16(a.d(8), s, a.far(0), ord == 30)),
            31 => match self.shared.sem16.timers.lock_or_recover().remove(&a.w(0)) {
                Some(stop) => { stop.store(true, Ordering::Relaxed); NO_ERROR }
                None => ERROR_TS_HANDLE,
            },
            _ => return None,
        };
        debug!("  16-bit semaphore call {ord} -> {rc}");
        Some(rc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;

    const ARGS: u32 = 0x5000;
    const DATA: u32 = 0x0003_0000;

    /// A loader with a data tile at `DATA`; `far(addr)` its 16:16 pointer.
    fn setup() -> (Loader, impl Fn(u32) -> u32) {
        let l = Loader::new_mock();
        l.set_ldt_tile(DATA, 0xFFFF, false);
        (l, |addr: u32| (u32::from(ldt_selector(addr)) << 16) | (addr & 0xFFFF))
    }

    /// A 16-bit call: `args` as dwords, the last argument first.
    fn call(l: &Loader, ord: u16, args: &[u32]) -> u32 {
        let bytes: Vec<u8> = args.iter().flat_map(|d| d.to_le_bytes()).collect();
        l.guest_write_bytes(ARGS, &bytes).unwrap();
        l.ne_sem_call(0, ord, &NeArgs { loader: l, base: ARGS }).expect("a semaphore call")
    }

    #[test]
    fn ram_semaphores_set_clear_request_and_wait() {
        let (l, far) = setup();
        let h = far(DATA);
        assert_eq!(call(&l, 143, &[h]), NO_ERROR, "DosSemSet");
        assert_eq!(l.guest_read::<u32>(DATA), Some(1));
        assert_eq!(call(&l, 142, &[0, h]), ERROR_SEM_TIMEOUT, "DosSemWait, no wait, set");
        assert_eq!(call(&l, 140, &[0, h]), ERROR_SEM_TIMEOUT, "DosSemRequest, set");
        assert_eq!(call(&l, 141, &[h]), NO_ERROR, "DosSemClear");
        assert_eq!(call(&l, 142, &[0, h]), NO_ERROR);
        assert_eq!(call(&l, 140, &[u32::MAX, h]), NO_ERROR, "DosSemRequest takes it");
        assert_eq!(l.guest_read::<u32>(DATA), Some(1));
        assert_eq!(call(&l, 20, &[30, h]), ERROR_SEM_TIMEOUT, "DosSemSetWait: nobody clears it");
        assert_eq!(call(&l, 143, &[0]), ERROR_INVALID_HANDLE, "a null HSEM");
    }

    #[test]
    fn a_mux_wait_names_the_first_clear_semaphore() {
        let (l, far) = setup();
        let (s1, s2, list, index) = (DATA, DATA + 4, DATA + 0x100, DATA + 0x200);
        l.guest_write::<u32>(s1, 1).unwrap();
        l.guest_write::<u32>(s2, 0).unwrap();
        // MUXSEMLIST: cmxs, then { zero, hsem } each.
        let mut lst = 2u16.to_le_bytes().to_vec();
        for h in [far(s1), far(s2)] { lst.extend_from_slice(&0u16.to_le_bytes()); lst.extend_from_slice(&h.to_le_bytes()); }
        l.guest_write_bytes(list, &lst).unwrap();
        assert_eq!(call(&l, 22, &[0, far(list), far(index)]), NO_ERROR);
        assert_eq!(l.guest_read::<u16>(index), Some(1));
        l.guest_write::<u32>(s2, 1).unwrap();
        assert_eq!(call(&l, 22, &[0, far(list), far(index)]), ERROR_SEM_TIMEOUT);
        l.guest_write::<u16>(list, 17).unwrap();
        assert_eq!(call(&l, 22, &[0, far(list), far(index)]), ERROR_INVALID_LIST_FORMAT);
    }

    #[test]
    fn fs_ram_semaphores_count_their_owners_uses() {
        let (l, far) = setup();
        let s = DATA + 0x300;
        l.guest_write_bytes(s, &[14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(call(&l, 161, &[0, far(s)]), NO_ERROR);
        assert_eq!(call(&l, 161, &[0, far(s)]), NO_ERROR, "its owner again");
        assert_eq!(l.guest_read::<u16>(s.wrapping_add(FS_USAGE)), Some(2));
        assert_eq!(call(&l, 162, &[far(s)]), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(s.wrapping_add(FS_SEM)), Some(1), "one use left");
        assert_eq!(call(&l, 162, &[far(s)]), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(s.wrapping_add(FS_SEM)), Some(0));
        assert_eq!(call(&l, 162, &[far(s)]), ERROR_EXCL_SEM_ALREADY_OWNED, "not owned");
        // Code review 2026-12-04: the use count wrapped from 65535 to 0.
        assert_eq!(call(&l, 161, &[0, far(s)]), NO_ERROR);
        l.guest_write::<u16>(s.wrapping_add(FS_USAGE), u16::MAX).unwrap();
        assert_eq!(call(&l, 161, &[0, far(s)]), ERROR_TOO_MANY_SEM_REQUESTS);
        assert_eq!(l.guest_read::<u16>(s.wrapping_add(FS_USAGE)), Some(u16::MAX), "unchanged");
    }

    #[test]
    fn system_semaphores_need_a_session_and_ram_ones_cannot_be_closed() {
        let (l, far) = setup();
        l.guest_write_bytes(DATA + 0x400, b"\\SEM\\X\0").unwrap();
        assert_eq!(call(&l, 24, &[far(DATA + 0x400), far(DATA + 0x500), 0]), ERROR_TOO_MANY_SEMAPHORES, "no shared segment here");
        l.guest_write_bytes(DATA + 0x400, b"X\0").unwrap();
        assert_eq!(call(&l, 24, &[far(DATA + 0x400), far(DATA + 0x500), 0]), ERROR_INVALID_NAME);
        assert_eq!(call(&l, 23, &[far(DATA)]), ERROR_INVALID_HANDLE, "DosCloseSem of a RAM semaphore");
        assert_eq!(call(&l, 31, &[99]), ERROR_TS_HANDLE, "DosTimerStop of no timer");
    }

    #[test]
    fn a_timer_clears_its_semaphore() {
        let (l, far) = setup();
        l.guest_write::<u32>(DATA, 1).unwrap();
        assert_eq!(call(&l, 29, &[far(DATA + 8), far(DATA), 20]), NO_ERROR, "DosTimerAsync, 20 ms");
        assert_eq!(call(&l, 142, &[2000, far(DATA)]), NO_ERROR, "cleared within the wait");
        assert_eq!(l.guest_read::<u16>(DATA + 8), Some(1), "the first timer handle");
    }

    #[test]
    fn every_call_has_its_argument_bytes() {
        let l = Loader::new_mock();
        for (ord, bytes) in [(143, 4), (141, 4), (23, 4), (142, 8), (574, 8), (20, 8), (140, 8), (22, 12), (575, 12),
                             (24, 10), (25, 8), (161, 8), (162, 4), (29, 12), (30, 12), (31, 2)] {
            assert_eq!(l.ne_api_arg_bytes(ord), bytes, "ordinal {ord}");
        }
    }
}
