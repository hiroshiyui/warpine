// SPDX-License-Identifier: GPL-3.0-or-later
//
// The keyboard's bond to one logical keyboard: `KbdGetFocus`,
// `KbdFreeFocus`, and who may read, open and close meanwhile (ADR-0251).
//
// Behaviour follows the pages of IBM's Control Program Programming
// Reference (16-bit calls): without a bond the default keyboard, handle 0,
// reads, and a handle of `KbdOpen` needs the bond; `KbdOpen` and
// `KbdClose` block "while another thread has the keyboard focus".
//
// Warpine's own choices (unverified, `doc/unverified.md`): the bond is the
// process's, as each process has a keyboard stream of its own, and ends
// with its thread; a thread that has it and asks again gets
// `ERROR_KBD_FOCUS_ALREADY_ACTIVE` even if it is to wait, as nothing else
// would end its wait; a read of handle 0 while another handle has the bond
// waits if it is to wait for a key, else, and in the thread that has the
// bond, fails with `ERROR_KBD_FOCUS_REQUIRED`; any thread may free the bond
// by its handle.

#![forbid(unsafe_code)]

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use log::debug;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::SharedState;

/// The handle the keyboard is bound to, and the thread that bound it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bond {
    hkbd: u16,
    tid: u32,
}

/// What a read of a handle may do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Reads,
    /// The default keyboard while another handle has the bond.
    Waits,
    /// A handle of `KbdOpen` without the bond.
    Refused,
}

/// A process's bond. Nothing else is locked while `bond` is.
#[derive(Debug, Default)]
pub struct KbdFocus {
    bond: Mutex<Option<Bond>>,
    freed: Condvar,
}

impl KbdFocus {
    pub fn access(&self, hkbd: u16) -> Access {
        match *self.bond.lock_or_recover() {
            Some(b) if b.hkbd == hkbd => Access::Reads,
            None if hkbd == 0 => Access::Reads,
            Some(_) if hkbd == 0 => Access::Waits,
            _ => Access::Refused,
        }
    }

    /// Whether thread `tid`'s own bond keeps it from the default keyboard:
    /// it would wait for itself.
    pub fn is_own_way(&self, hkbd: u16, tid: u32) -> bool {
        hkbd == 0 && self.bond.lock_or_recover().is_some_and(|b| b.tid == tid && b.hkbd != 0)
    }

    /// End the bond when `of` says it is the one meant.
    fn end(&self, shared: &SharedState, of: impl Fn(&Bond) -> bool) -> bool {
        if self.bond.lock_or_recover().take_if(|b| of(b)).is_none() { return false; }
        self.freed.notify_all();
        // Reads of the default keyboard go on. Under the queue's lock, so
        // that none misses it between its look and its wait.
        drop(shared.kbd_queue.lock_or_recover());
        shared.kbd_cond.notify_all();
        true
    }

    /// Thread `tid` has ended: so has its bond.
    pub fn thread_ended(&self, shared: &SharedState, tid: u32) { self.end(shared, |b| b.tid == tid); }
}

impl super::Loader {
    /// KbdGetFocus (ordinal 12): bind the keyboard to `hkbd`, waiting while
    /// it is bound (`wait` 0) or not (1).
    pub(super) fn kbd_get_focus(&self, wait: u32, hkbd: u32, tid: u32) -> u32 {
        let (wait, hkbd) = (wait & 0xFFFF, hkbd as u16);
        debug!("  KbdGetFocus(wait={wait}, {hkbd})");
        if wait > IO_NOWAIT { return ERROR_KBD_INVALID_IOWAIT; }
        let mut bond = self.shared.kbd_focus.bond.lock_or_recover();
        while let Some(b) = *bond {
            if wait == IO_NOWAIT || b.tid == tid || self.stop_or_restart() { return ERROR_KBD_FOCUS_ALREADY_ACTIVE; }
            bond = self.focus_wait(bond);
        }
        *bond = Some(Bond { hkbd, tid });
        drop(bond);
        // Closed while this waited, or just now: looked at once it is bound,
        // so that `KbdClose` ends the bond or this does.
        if !self.shared.console_mgr.lock_or_recover().kbd.valid(u32::from(hkbd)) {
            self.shared.kbd_focus.end(&self.shared, |b| b.hkbd == hkbd && b.tid == tid);
            return ERROR_KBD_INVALID_HANDLE;
        }
        NO_ERROR
    }

    /// KbdFreeFocus (ordinal 18): end `hkbd`'s bond.
    pub(super) fn kbd_free_focus(&self, hkbd: u32) -> u32 {
        debug!("  KbdFreeFocus({hkbd})");
        let of = |b: &Bond| b.hkbd == hkbd as u16;
        if self.shared.kbd_focus.end(&self.shared, of) { NO_ERROR } else { ERROR_KBD_FOCUS_REQUIRED }
    }

    /// KbdOpen (ordinal 23): a new logical keyboard handle, once no other
    /// thread has the keyboard.
    pub(super) fn kbd_open(&self, p_hkbd: u32, tid: u32) -> u32 {
        if !self.guest_output_ok(p_hkbd, 2) { return ERROR_KBD_PARAMETER; }
        if !self.wait_for_others_focus(tid) { return ERROR_INTERRUPT; }
        let Some(h) = self.shared.console_mgr.lock_or_recover().kbd.open() else { return ERROR_KBD_NO_MORE_HANDLE };
        debug!("  KbdOpen -> {h}");
        self.write_out::<u16>(p_hkbd, h);
        NO_ERROR
    }

    /// KbdClose (ordinal 17): close a handle `KbdOpen` gave out, once no
    /// other thread has the keyboard; its bond ends with it.
    pub(super) fn kbd_close(&self, hkbd: u32, tid: u32) -> u32 {
        debug!("  KbdClose({hkbd})");
        let h = hkbd as u16;
        if h == 0 || !self.shared.console_mgr.lock_or_recover().kbd.valid(hkbd) { return ERROR_KBD_INVALID_HANDLE; }
        if !self.wait_for_others_focus(tid) { return ERROR_INTERRUPT; }
        if !self.shared.console_mgr.lock_or_recover().kbd.close(hkbd) { return ERROR_KBD_INVALID_HANDLE; }
        self.shared.kbd_focus.end(&self.shared, |b| b.hkbd == h);
        NO_ERROR
    }

    /// Before a call that reads `hkbd`'s keys or drops them: the error when
    /// it may not now. With `wait` it waits for the keyboard first.
    pub(super) fn kbd_focus_refusal(&self, hkbd: u32, wait: bool) -> Option<u32> {
        loop {
            match self.shared.kbd_focus.access(hkbd as u16) {
                Access::Reads => return None,
                Access::Waits if wait && !self.stop_or_restart() => {
                    let bond = self.shared.kbd_focus.bond.lock_or_recover();
                    if bond.is_some() { drop(self.focus_wait(bond)); }
                }
                _ => return Some(ERROR_KBD_FOCUS_REQUIRED),
            }
        }
    }

    /// Wait until no thread but `tid` has the keyboard. False when the wait
    /// is to end: the call, which has done nothing yet, is then made again or
    /// never returns.
    fn wait_for_others_focus(&self, tid: u32) -> bool {
        let mut bond = self.shared.kbd_focus.bond.lock_or_recover();
        while bond.is_some_and(|b| b.tid != tid) {
            if self.stop_or_restart() { return false; }
            bond = self.focus_wait(bond);
        }
        true
    }

    /// One wait for the bond's end; the exit and kill flags are looked at
    /// every 50 ms.
    fn focus_wait<'a>(&'a self, bond: MutexGuard<'a, Option<Bond>>) -> MutexGuard<'a, Option<Bond>> {
        self.shared.kbd_focus.freed.wait_timeout(bond, Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{KbdKeyInfo, Loader};
    use std::sync::atomic::Ordering;

    const AT: u32 = 0x0020_0000;
    const WAIT: u32 = IO_WAIT;

    /// Keyboard call `ordinal` of thread `tid`, its arguments last first.
    fn call(l: &Loader, tid: u32, ordinal: u32, args: &[u32]) -> u32 {
        // The main thread's vCPU is 0, another's has its thread's number.
        l.kbdcalls_with(if tid == 1 { 0 } else { tid }, ordinal, &|at| args.get(at as usize / 4 - 1).copied().unwrap_or(0))
    }

    fn opened(l: &Loader) -> u32 {
        assert_eq!(call(l, 1, 23, &[AT]), NO_ERROR);
        u32::from(l.guest_read::<u16>(AT).unwrap())
    }

    /// Without a bond the default keyboard reads and another handle does
    /// not; with one it is the other way round; freeing needs the bond.
    #[test]
    fn a_handle_reads_with_the_bond_alone() {
        let l = Loader::new_mock();
        l.shared.use_sdl_text.store(true, Ordering::Relaxed);
        let h = opened(&l);
        let reads = |h: u32| {
            l.shared.kbd_queue.lock_or_recover().push_back(KbdKeyInfo { ch: b'k', scan: 0, state: 0, time: 0 });
            l.guest_write::<u32>(AT, 4).unwrap();
            let all = [call(&l, 1, 22, &[h, AT + 8]), call(&l, 1, 4, &[h, IO_NOWAIT, AT + 8]),
                       call(&l, 1, 9, &[h, IO_NOWAIT, AT, AT + 16]), call(&l, 1, 13, &[h])];
            l.shared.kbd_queue.lock_or_recover().clear();
            all
        };
        assert_eq!(call(&l, 1, 18, &[0]), ERROR_KBD_FOCUS_REQUIRED, "nothing to free");
        assert_eq!(reads(0), [NO_ERROR; 4]);
        assert_eq!(reads(h), [ERROR_KBD_FOCUS_REQUIRED; 4]);
        assert_eq!(call(&l, 1, 12, &[h, WAIT]), NO_ERROR);
        assert_eq!(reads(h), [NO_ERROR; 4]);
        assert_eq!(reads(0), [ERROR_KBD_FOCUS_REQUIRED; 4]);
        assert_eq!(call(&l, 1, 4, &[0, WAIT, AT]), ERROR_KBD_FOCUS_REQUIRED, "it would wait for itself");
        assert_eq!(call(&l, 1, 9, &[0, WAIT, AT, AT + 16]), ERROR_KBD_FOCUS_REQUIRED, "it would wait for itself");
        assert_eq!(call(&l, 2, 12, &[0, IO_NOWAIT]), ERROR_KBD_FOCUS_ALREADY_ACTIVE);
        assert_eq!(call(&l, 1, 12, &[h, WAIT]), ERROR_KBD_FOCUS_ALREADY_ACTIVE, "its own");
        assert_eq!(call(&l, 1, 12, &[h, 2]), ERROR_KBD_INVALID_IOWAIT);
        assert_eq!(call(&l, 1, 18, &[0]), ERROR_KBD_FOCUS_REQUIRED, "another handle's");
        assert_eq!(call(&l, 1, 18, &[h]), NO_ERROR);
        assert_eq!(reads(0), [NO_ERROR; 4]);
    }

    /// Another thread's KbdGetFocus, KbdOpen, KbdClose, KbdFlushBuffer and
    /// waiting KbdCharIn of the default keyboard wait for the bond's end.
    #[test]
    fn others_wait_for_the_bonds_end() {
        let args = |ordinal: u32, h: u32| match ordinal {
            23 => vec![AT + 64],
            17 => vec![h],
            4 => vec![0, WAIT, AT + 64],
            _ => vec![0, WAIT],
        };
        for ordinal in [12, 23, 17, 13, 4] {
            let l = Loader::new_mock();
            l.shared.use_sdl_text.store(true, Ordering::Relaxed);
            let (h, other) = (opened(&l), opened(&l));
            assert_eq!(call(&l, 1, 12, &[h, WAIT]), NO_ERROR);
            let second = Loader { shared: std::sync::Arc::clone(&l.shared), ..Loader::new_mock() };
            let waiting = std::thread::spawn(move || call(&second, 2, ordinal, &args(ordinal, other)));
            if ordinal == 4 {
                l.shared.kbd_queue.lock_or_recover().push_back(KbdKeyInfo { ch: b'k', scan: 0, state: 0, time: 0 });
                l.shared.kbd_cond.notify_all();
            }
            std::thread::sleep(Duration::from_millis(20));
            assert!(!waiting.is_finished(), "ordinal {ordinal}");
            // Its thread's end frees it as KbdFreeFocus does.
            if ordinal == 17 { l.shared.kbd_focus.thread_ended(&l.shared, 1); } else { assert_eq!(call(&l, 1, 18, &[h]), NO_ERROR); }
            assert_eq!(waiting.join().unwrap(), NO_ERROR, "ordinal {ordinal}");
            if ordinal == 4 { assert_eq!(l.guest_read::<u8>(AT + 64), Some(b'k')); }
        }
    }

    /// KbdOpen and KbdClose whose wait is to end, as for a signal, have done
    /// nothing.
    #[test]
    fn a_wait_that_is_to_end_does_nothing() {
        let l = Loader::new_mock();
        let (h, other) = (opened(&l), opened(&l));
        assert_eq!(call(&l, 1, 12, &[h, WAIT]), NO_ERROR);
        // As for a signal handler: the call is made again after it.
        l.shared.exit_requested.store(true, Ordering::Relaxed);
        l.guest_write::<u16>(AT + 64, 0xFFFF).unwrap();
        assert_eq!((call(&l, 2, 23, &[AT + 64]), call(&l, 2, 17, &[other])), (ERROR_INTERRUPT, ERROR_INTERRUPT));
        assert_eq!(l.guest_read::<u16>(AT + 64), Some(0xFFFF), "none opened");
        assert!(l.shared.console_mgr.lock_or_recover().kbd.valid(other), "nor closed");
    }

    /// The thread with the bond opens and closes without waiting; closing
    /// the bound handle ends the bond.
    /// A wait ends with an error when its own handle goes: `KbdGetFocus`'s
    /// with the handle closed, `KbdStringIn`'s with the handle's bond ended.
    #[test]
    fn a_wait_ends_with_its_handle() {
        let l = Loader::new_mock();
        l.shared.use_sdl_text.store(true, Ordering::Relaxed);
        let (h, other) = (opened(&l), opened(&l));
        let soon = || std::thread::sleep(Duration::from_millis(80));
        assert_eq!(call(&l, 1, 12, &[h, WAIT]), NO_ERROR);
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| call(&l, 2, 12, &[other, WAIT]));
            soon();
            assert_eq!(call(&l, 1, 17, &[other]), NO_ERROR);
            assert_eq!(call(&l, 1, 18, &[h]), NO_ERROR);
            assert_eq!(waits.join().unwrap(), ERROR_KBD_INVALID_HANDLE);
        });
        assert_eq!(l.shared.kbd_focus.access(0), Access::Reads, "nobody has the keyboard");

        assert_eq!(call(&l, 1, 12, &[h, WAIT]), NO_ERROR);
        l.guest_write::<u32>(AT, 4).unwrap();
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| call(&l, 1, 9, &[h, WAIT, AT, AT + 16]));
            soon();
            assert_eq!(call(&l, 2, 18, &[h]), NO_ERROR);
            assert_eq!(waits.join().unwrap(), ERROR_KBD_FOCUS_REQUIRED);
        });
    }

    #[test]
    fn closing_the_bound_handle_ends_its_bond() {
        let l = Loader::new_mock();
        let h = opened(&l);
        assert_eq!(call(&l, 1, 12, &[h, WAIT]), NO_ERROR);
        let other = opened(&l);
        assert_eq!(call(&l, 1, 17, &[other]), NO_ERROR);
        assert_eq!(l.shared.kbd_focus.access(0), Access::Waits);
        assert_eq!(call(&l, 1, 17, &[h]), NO_ERROR);
        assert_eq!(l.shared.kbd_focus.access(0), Access::Reads);
    }
}
