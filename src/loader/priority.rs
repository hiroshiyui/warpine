// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `DosSetPriority` (DOSCALLS 236): the class and level of each thread,
//! kept and shown (ADR-0247 decision 5).
//!
//! Behaviour from the *Control Program Programming Reference* and the
//! *Guide* ("Priority Levels", "Changing the Priority of a Thread"):
//! - four classes with 32 levels each; a program's first thread is of the
//!   regular class, a new thread has the priority of the one that made it,
//!   and a child that of the thread that started it;
//! - the delta is added to the level, or to 0 when a class is given, and
//!   the level stays within 0 to 31;
//! - a change of a whole process, or of it and its descendants, passes over
//!   threads whose priority was set by itself.
//!
//! The thread's information block shows it (`tib2_ulpri`: the class in the
//! second byte, the level in the first). How the host runs the threads does
//! not change with it: it would let an ordinary user lower one, but never
//! raise it again.
//!
//! Another process is asked with a queued signal (`host_signal.rs`) and
//! changes its own threads; it asks its children in turn.

use std::collections::HashMap;
use std::sync::Arc;

use log::debug;

use super::constants::*;
use super::host_signal::ProcessHandle;
use super::mutex_ext::MutexExt;
use super::threads::{tid_of_vcpu, MAIN_TID};

/// The priority a child starts with ([`Priority::word`], decimal).
pub const PRIORITY_ENV: &str = "WARPINE_PRIORITY";

/// `scope`: every thread of a process, of it and its descendants, or one.
const PRTYS_PROCESS: u32 = 0;
const PRTYS_PROCESSTREE: u32 = 1;
const PRTYS_THREAD: u32 = 2;
/// The classes: none given, idle-time, regular, time-critical, fixed high.
const PRTYC_NOCHANGE: u8 = 0;
const PRTYC_REGULAR: u8 = 2;
const PRTYC_FOREGROUNDSERVER: u8 = 4;
/// The highest level of a class, and the largest delta either way.
const PRTYD_MAXIMUM: i32 = 31;

/// A thread's class and level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priority { class: u8, level: u8 }

impl Default for Priority {
    fn default() -> Self { Priority { class: PRTYC_REGULAR, level: 0 } }
}

impl Priority {
    /// As `tib2_ulpri` has it.
    pub fn word(self) -> u32 { u32::from(self.class) << 8 | u32::from(self.level) }

    /// The priority of a `tib2_ulpri`, if it is one.
    pub fn of_word(word: u32) -> Option<Self> {
        let (class, level) = (u8::try_from(word >> 8).ok()?, (word & 0xFF) as u8);
        ((1..=PRTYC_FOREGROUNDSERVER).contains(&class) && i32::from(level) <= PRTYD_MAXIMUM).then_some(Priority { class, level })
    }

    fn changed(self, by: Change) -> Self {
        let (class, from) = if by.class == PRTYC_NOCHANGE { (self.class, self.level) } else { (by.class, 0) };
        Priority { class, level: (i32::from(from) + i32::from(by.delta)).clamp(0, PRTYD_MAXIMUM) as u8 }
    }
}

/// What a call asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change { class: u8, delta: i8, pub tree: bool }

impl Change {
    const GIVEN: u16 = 1 << 15;
    const TREE: u16 = 1 << 14;
    const CLASS_SHIFT: u32 = 8;
    const DELTA_MASK: u16 = 0x3F;

    fn new(class: u32, delta: i32, tree: bool) -> Result<Self, u32> {
        let class = u8::try_from(class).ok().filter(|&c| c <= PRTYC_FOREGROUNDSERVER).ok_or(ERROR_INVALID_PCLASS)?;
        if !(-PRTYD_MAXIMUM..=PRTYD_MAXIMUM).contains(&delta) { return Err(ERROR_INVALID_PDELTA); }
        Ok(Change { class, delta: delta as i8, tree })
    }

    /// As it is sent to another process: never 0.
    pub fn to_word(self) -> u16 {
        Self::GIVEN | if self.tree { Self::TREE } else { 0 } | u16::from(self.class) << Self::CLASS_SHIFT | (i32::from(self.delta) + PRTYD_MAXIMUM) as u16
    }

    /// The change of a word that came; `None` for one that is none.
    pub fn of_word(word: u16) -> Option<Self> {
        let class = u32::from(word & !(Self::GIVEN | Self::TREE)) >> Self::CLASS_SHIFT;
        let delta = i32::from(word & Self::DELTA_MASK) - PRTYD_MAXIMUM;
        (word & Self::GIVEN != 0).then(|| Change::new(class, delta, word & Self::TREE != 0).ok()).flatten()
    }
}

/// The priorities of a process's threads.
#[derive(Debug, Default)]
pub struct Priorities {
    /// Of each thread that is not in `own`.
    default: Priority,
    /// Of those set by themselves, and of those that they made.
    own: HashMap<u32, Priority>,
    /// The children being started, with the changes of the tree since: they
    /// have the priority from before, and are not yet among the children.
    starting: HashMap<u32, Vec<Change>>,
}

impl Priorities {
    pub fn of(&self, tid: u32) -> Priority { self.own.get(&tid).copied().unwrap_or(self.default) }

    /// Thread `made` has the priority of `maker`.
    pub fn thread_made(&mut self, maker: u32, made: u32) -> Priority {
        match self.own.get(&maker).copied() {
            Some(p) => { self.own.insert(made, p); }
            None => { self.own.remove(&made); }
        }
        self.of(made)
    }

    pub fn thread_ended(&mut self, tid: u32) { self.own.remove(&tid); }

    /// A change that is none leaves the thread among those the process's
    /// default is for: a program asks so whether a thread is there.
    fn change_thread(&mut self, tid: u32, by: Change) {
        if (by.class, by.delta) != (PRTYC_NOCHANGE, 0) { self.own.insert(tid, self.of(tid).changed(by)); }
    }

    /// The children being started that will hear of it.
    fn change_all(&mut self, by: Change) -> Vec<u32> {
        self.default = self.default.changed(by);
        if !by.tree { return Vec::new(); }
        self.starting.iter_mut().map(|(&pid, missed)| { missed.push(by); pid }).collect()
    }

    /// Child `pid` is among the children now, or is none: what it missed.
    pub fn child_started(&mut self, pid: u32) -> Vec<Change> { self.starting.remove(&pid).unwrap_or_default() }
}

impl super::Loader {
    /// DosSetPriority (ordinal 236). The checks in the order of the
    /// arguments (Warpine's choice, unverified).
    pub fn dos_set_priority(&self, vcpu_id: u32, scope: u32, class: u32, delta: u32, target: u32) -> u32 {
        debug!("  DosSetPriority(scope={}, class={}, delta={}, target={})", scope, class, delta as i32, target);
        if scope > PRTYS_THREAD { return ERROR_INVALID_SCOPE; }
        let by = match Change::new(class, delta as i32, scope == PRTYS_PROCESSTREE) { Ok(by) => by, Err(e) => return e };
        if scope == PRTYS_THREAD {
            let own = tid_of_vcpu(vcpu_id);
            let tid = if target == 0 { own } else { target };
            // The others will not run on once the exit list runs, though one
            // may still be on its way out of a call.
            let is_gone = tid != own && self.runs_exit_list(vcpu_id);
            if is_gone || !self.shared.threads.table.lock_or_recover().is_running(tid) { return ERROR_INVALID_THREADID; }
            self.shared.threads.priorities.lock_or_recover().change_thread(tid, by);
            self.show_priorities();
            return NO_ERROR;
        }
        if target == 0 || target == self.shared.process_id() {
            self.change_priorities(by).iter().for_each(|child| { child.ask_priority(by); });
            return NO_ERROR;
        }
        debug_assert!(matches!(scope, PRTYS_PROCESS | PRTYS_PROCESSTREE));
        let child = self.shared.process_mgr.lock_or_recover().children.contains_key(&target);
        match self.handle_of_process(target) {
            Some(_) if by.tree && !child => ERROR_NOT_DESCENDANT,
            Some(process) if process.ask_priority(by) => NO_ERROR,
            // A child that has ended: nobody is left to ask.
            _ if by.tree && child => NO_ERROR,
            _ => ERROR_INVALID_PROCID,
        }
    }

    /// Change this process's default priority: its own call, or another
    /// process's. With `tree` the children to ask for the same, each of
    /// which may take a while to answer.
    pub(crate) fn change_priorities(&self, by: Change) -> Vec<Arc<ProcessHandle>> {
        let starting = self.shared.threads.priorities.lock_or_recover().change_all(by);
        self.show_priorities();
        if !by.tree { return Vec::new(); }
        let (children, waited_for) = {
            let processes = self.shared.process_mgr.lock_or_recover();
            (processes.children.keys().copied().filter(|pid| !starting.contains(pid)).collect::<Vec<u32>>(),
             processes.foreground().iter().filter(|(pid, _)| !starting.contains(pid)).map(|(_, p)| Arc::clone(p)).collect::<Vec<_>>())
        };
        children.into_iter().filter_map(|pid| self.handle_of_process(pid).map(Arc::new)).chain(waited_for).collect()
    }

    /// Write each running thread's priority into its information block.
    fn show_priorities(&self) {
        // The table's lock is held: a thread that ends gives its block back
        // after it has left the table.
        let table = self.shared.threads.table.lock_or_recover();
        let priorities = self.shared.threads.priorities.lock_or_recover();
        for (tid, tib) in table.information_blocks() {
            // A program that took the page away from itself does without.
            self.write_out::<u32>(tib + TIB2_FROM_TIB + TIB2_PRI_OFFSET, priorities.of(tid).word());
        }
    }

    /// The priority thread 1 starts with: the one its parent gave.
    pub(crate) fn start_priority(&self) -> Priority {
        let given = std::env::var(PRIORITY_ENV).ok().and_then(|v| v.parse().ok()).and_then(Priority::of_word).unwrap_or_default();
        let mut priorities = self.shared.threads.priorities.lock_or_recover();
        priorities.default = given;
        priorities.of(MAIN_TID)
    }
}

impl super::SharedState {
    /// The priority that child `pid`, started by the calling thread, gets.
    pub(crate) fn child_starts(&self, pid: u32) -> Priority {
        let tid = self.threads.table.lock_or_recover().tid_of_tib(super::guest_mem::thread_tib()).unwrap_or(MAIN_TID);
        let mut priorities = self.threads.priorities.lock_or_recover();
        priorities.starting.insert(pid, Vec::new());
        priorities.of(tid)
    }
}

#[cfg(test)]
mod tests {
    use super::super::threads::{ThreadMemory, MAIN_VCPU_ID};
    use super::super::Loader;
    use super::*;

    const TIB: u32 = 0x9000;

    fn with_a_second_thread() -> Loader {
        let l = Loader::new_mock();
        l.shared.threads.table.lock_or_recover().start(2, ThreadMemory { stack: 0x8000, tib: TIB, paging: 0 });
        l
    }

    fn shown(l: &Loader, tib: u32) -> u32 { l.guest_read(tib + TIB2_FROM_TIB + TIB2_PRI_OFFSET).unwrap() }

    /// A change of the tree while a child is started: it has the priority
    /// from before, and hears of the change once, whoever tells it.
    #[test]
    fn a_child_being_started_misses_no_change() {
        let l = Loader::new_mock();
        assert_eq!(l.shared.child_starts(7), Priority::default());
        let by = |tree| Change::new(0, 5, tree).unwrap();
        assert_eq!(l.shared.threads.priorities.lock_or_recover().change_all(by(true)), [7]);
        assert!(l.change_priorities(by(false)).is_empty());
        assert_eq!(l.shared.threads.priorities.lock_or_recover().child_started(7), [by(true)]);
        assert!(l.shared.threads.priorities.lock_or_recover().change_all(by(true)).is_empty(), "it is among the children now");
        assert!(l.shared.threads.priorities.lock_or_recover().child_started(7).is_empty());
    }

    /// Each argument that is wrong has its error, and changes nothing.
    #[test]
    fn every_argument_is_checked() {
        let l = with_a_second_thread();
        let set = |scope, class, delta: i32, target| l.dos_set_priority(MAIN_VCPU_ID, scope, class, delta as u32, target);
        assert_eq!(set(3, 0, 0, 0), ERROR_INVALID_SCOPE);
        assert_eq!(set(PRTYS_THREAD, 5, 0, 0), ERROR_INVALID_PCLASS);
        assert_eq!([set(PRTYS_THREAD, 0, 32, 0), set(PRTYS_THREAD, 0, -32, 0), set(PRTYS_THREAD, 0, i32::MIN, 0)], [ERROR_INVALID_PDELTA; 3]);
        assert_eq!(set(PRTYS_THREAD, 3, 0, 9), ERROR_INVALID_THREADID);
        assert_eq!([set(PRTYS_PROCESS, 3, 0, 9999), set(PRTYS_PROCESSTREE, 3, 0, 9999)], [ERROR_INVALID_PROCID; 2]);
        assert_eq!(l.shared.threads.priorities.lock_or_recover().of(MAIN_TID), Priority::default());
    }

    /// The Guide: relative to the level, or to 0 with a class; a thread
    /// that set its own is passed over when the process changes.
    #[test]
    fn class_and_level_are_kept_and_shown() {
        let l = with_a_second_thread();
        let set = |scope, class, delta: i32, target| assert_eq!(l.dos_set_priority(MAIN_VCPU_ID, scope, class, delta as u32, target), NO_ERROR);
        set(PRTYS_THREAD, 0, 0, 2);
        assert!(l.shared.threads.priorities.lock_or_recover().own.is_empty(), "no change is none");
        set(PRTYS_THREAD, 3, 15, 0);
        assert_eq!([shown(&l, TIB_BASE), shown(&l, TIB)], [0x030F, 0x0200], "the reference's example");
        set(PRTYS_THREAD, 0, 31, 0);
        assert_eq!(shown(&l, TIB_BASE), 0x031F, "no level over 31");
        set(PRTYS_PROCESS, 0, 5, 0);
        assert_eq!([shown(&l, TIB_BASE), shown(&l, TIB)], [0x031F, 0x0205]);
        set(PRTYS_PROCESSTREE, 1, -3, l.shared.process_id());
        assert_eq!([shown(&l, TIB_BASE), shown(&l, TIB)], [0x031F, 0x0100]);
        let mut p = l.shared.threads.priorities.lock_or_recover();
        assert_eq!([p.thread_made(MAIN_TID, 3).word(), p.thread_made(2, 4).word()], [0x031F, 0x0100]);
        p.thread_ended(3);
        assert_eq!(p.of(3).word(), 0x0100, "a later thread of the number");
    }

    #[test]
    fn a_change_travels_as_a_word() {
        for class in 0..=4 {
            for delta in -31..=31 {
                for tree in [false, true] {
                    let c = Change::new(class, delta, tree).unwrap();
                    assert_eq!(Change::of_word(c.to_word()), Some(c));
                }
            }
        }
        assert_eq!([Change::of_word(0), Change::of_word(0x001F), Change::of_word(0x851F)], [None; 3]);
        for word in [0, 0x0020, 0x0500, 0x0220, 0x1_0000, u32::MAX] { assert_eq!(Priority::of_word(word), None, "{word:#x}"); }
        assert_eq!(Priority::of_word(0x041F), Some(Priority { class: 4, level: 31 }));
    }
}
