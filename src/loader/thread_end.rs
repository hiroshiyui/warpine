// SPDX-License-Identifier: GPL-3.0-or-later
//
// `WrpAtThreadEnd` (WARPINE.67, ADR-0248 addendum 2027-01-01): routines a
// thread runs when it ends. What a C++ runtime needs for the destructors of
// `thread_local` objects, since programs make their threads themselves.
//
// They run on the ending thread, the newest first, from its initial stack
// (what was on it is gone, as after DosExit), one after the other, a later
// registration by one of them included. Then the thread's queue, memory and
// place in the thread table go (`end_thread`). A killed thread runs none,
// nor does one that ends with the process.
//
// Warpine's own (unverified): the call, and when its routines run.

use std::collections::HashMap;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::threads::{MAIN_TID, ThreadEnd, tid_of_vcpu};
use super::vm_backend::VcpuBackend;
use tracing::warn;

/// The most routines one thread has waiting.
const MAX_ROUTINES: usize = 1024;

/// `pfn(arg)`, the argument as wide as the program's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Routine { pfn: u32, arg: u64 }

#[derive(Debug, Default)]
struct Routines {
    waiting: Vec<Routine>,
    /// The thread is ending and runs them.
    running: bool,
}

/// Each thread's routines, by vCPU.
#[derive(Debug, Default)]
pub struct ThreadEndRoutines(HashMap<u32, Routines>);

impl super::Loader {
    /// `WrpAtThreadEnd(PFNTHREADEND pfn, PVOID pArg)` (WARPINE.67).
    pub(crate) fn wrp_at_thread_end(&self, vcpu_id: u32, pfn: u32, arg: u64) -> u32 {
        if pfn == 0 { return ERROR_INVALID_PARAMETER; }
        let mut all = self.shared.thread_end_routines.lock_or_recover();
        let waiting = &mut all.0.entry(vcpu_id).or_default().waiting;
        if waiting.len() >= MAX_ROUTINES { return ERROR_NOT_ENOUGH_MEMORY; }
        waiting.push(Routine { pfn, arg });
        NO_ERROR
    }

    /// Thread `vcpu_id` has left its code to end alone, with `rc`: its
    /// routines run, then it ends; or the process does, when a routine ends
    /// that.
    pub(crate) fn run_thread_end_routines(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, initial_esp: u32, rc: u32) -> ThreadEnd {
        let tid = tid_of_vcpu(vcpu_id);
        let mut end = ThreadEnd::Thread(rc);
        while let Some(routine) = self.next_thread_end_routine(vcpu_id) {
            // A killed thread's are forgotten: it may hold a lock they
            // would wait for.
            if self.shared.threads.table.lock_or_recover().is_killed(tid) { break; }
            if !self.call_from_initial_stack(vcpu, vcpu_id, routine.pfn, routine.arg, initial_esp) {
                warn!("  [VCPU {vcpu_id}] thread-end routine {:#x} cannot be called (stack {initial_esp:#x})", routine.pfn);
                break;
            }
            // A routine ends by returning, or by DosExit(EXIT_THREAD).
            if let ThreadEnd::Process = self.vcpu_loop(vcpu, vcpu_id, initial_esp, true) {
                end = ThreadEnd::Process;
                break;
            }
        }
        self.shared.thread_end_routines.lock_or_recover().0.remove(&vcpu_id);
        end
    }

    fn next_thread_end_routine(&self, vcpu_id: u32) -> Option<Routine> {
        let mut all = self.shared.thread_end_routines.lock_or_recover();
        let routines = all.0.get_mut(&vcpu_id)?;
        routines.running = true;
        routines.waiting.pop()
    }

    /// Whether thread 1's return is a routine's, not the program's.
    pub(crate) fn returns_from_thread_end_routine(&self, vcpu_id: u32) -> bool {
        tid_of_vcpu(vcpu_id) != MAIN_TID
            || self.shared.thread_end_routines.lock_or_recover().0.get(&vcpu_id).is_some_and(|r| r.running)
    }

    /// A module's object at `base` goes: no routine in it runs any more.
    pub(crate) fn forget_thread_end_routines(&self, base: u32, size: u32) {
        let code = base..base.saturating_add(size);
        for routines in self.shared.thread_end_routines.lock_or_recover().0.values_mut() {
            routines.waiting.retain(|r| !code.contains(&r.pfn));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::Loader;

    fn waiting(l: &Loader, vcpu_id: u32) -> Vec<(u32, u64)> {
        let mut out = Vec::new();
        while let Some(r) = l.next_thread_end_routine(vcpu_id) { out.push((r.pfn, r.arg)); }
        out
    }

    /// The newest first, each thread its own, the argument whole.
    #[test]
    fn a_thread_has_its_own_routines_newest_first() {
        let l = Loader::new_mock();
        for (vcpu, pfn, arg) in [(0, 0x1000, 1), (1, 0x2000, 2), (0, 0x3000, 0xFFFF_0000_0003)] {
            assert_eq!(l.wrp_at_thread_end(vcpu, pfn, arg), NO_ERROR);
        }
        assert!(!l.returns_from_thread_end_routine(0), "thread 1 returning is the program's end");
        assert_eq!(waiting(&l, 0), [(0x3000, 0xFFFF_0000_0003), (0x1000, 1)]);
        assert!(l.returns_from_thread_end_routine(0));
        assert_eq!(waiting(&l, 1), [(0x2000, 2)]);
    }

    /// WrpAtThreadEnd's errors.
    #[test]
    fn the_routines_of_a_thread_are_bounded() {
        let l = Loader::new_mock();
        assert_eq!(l.wrp_at_thread_end(0, 0, 0), ERROR_INVALID_PARAMETER);
        for _ in 0..MAX_ROUTINES { assert_eq!(l.wrp_at_thread_end(0, 0x1000, 0), NO_ERROR); }
        assert_eq!(l.wrp_at_thread_end(0, 0x1000, 0), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(l.wrp_at_thread_end(1, 0x1000, 0), NO_ERROR, "another thread's are not counted");
    }

    /// Routines in a freed module's code are forgotten, in every thread.
    #[test]
    fn a_freed_modules_routines_are_forgotten() {
        let l = Loader::new_mock();
        for (vcpu, pfn) in [(0, 0xFFF), (0, 0x1000), (0, 0x1FFF), (1, 0x1800), (1, 0x2000)] { l.wrp_at_thread_end(vcpu, pfn, 0); }
        l.forget_thread_end_routines(0x1000, 0x1000);
        assert_eq!((waiting(&l, 0), waiting(&l, 1)), (vec![(0xFFF, 0)], vec![(0x2000, 0)]));
    }
}
