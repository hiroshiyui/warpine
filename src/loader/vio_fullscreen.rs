// SPDX-License-Identifier: GPL-3.0-or-later
//
// The full-screen protocol: `VioSavRedrawWait` / `VioSavRedrawUndo` and
// `VioModeWait` / `VioModeUndo` (ADR-0135 addendum).
//
// After Open Watcom's `bsesub.h` (prototypes, `VSRWI_*`, `VSRWN_*`,
// `UNDOI_*`, `UNDOK_*`, `VMWR_POPUP`, `VMWN_POPUP`) and `bseerr.h`: a
// full-screen program gives one thread to each wait; the call returns when
// the screen must be saved or redrawn (a session switch) or the video mode
// restored (after a pop-up), and the program loops on it. Another thread's
// `…Undo` cancels the wait, taking the function over (`UNDOI_GETOWNER`) or
// releasing it (`UNDOI_RELEASEOWNER`), and makes the waiting call return an
// error (`UNDOK_ERRORCODE`) or ends its thread (`UNDOK_TERMINATE`).
//
// Warpine's screens are windows or terminals that are never switched away
// and keep their mode across Warpine's pop-ups, so a wait is never notified:
// it blocks until it is undone or the process ends. Unverified (Warpine's
// own, `doc/unverified.md`): a second thread's wait while another owns the
// function is `ERROR_VIO_FUNCTION_OWNED`; an undone wait returns
// `ERROR_VIO_RETURN`; an undo with no owner is `ERROR_VIO_NO_SAVE_RESTORE_THD`
// / `ERROR_VIO_NO_MODE_THREAD`.

#![forbid(unsafe_code)]

use std::time::Duration;

use log::debug;

use super::constants::*;
use super::mutex_ext::MutexExt;

/// The two waits of the protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsWaitKind {
    /// `VioSavRedrawWait`: save or redraw the screen.
    SavRedraw,
    /// `VioModeWait`: restore the video mode.
    Mode,
}

impl FsWaitKind {
    fn index(self) -> usize { self as usize }

    /// What an undo answers when no thread owns the function.
    fn no_thread(self) -> u32 {
        match self {
            FsWaitKind::SavRedraw => ERROR_VIO_NO_SAVE_RESTORE_THD,
            FsWaitKind::Mode => ERROR_VIO_NO_MODE_THREAD,
        }
    }
}

/// One wait's owner, and whether it is waiting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Slot {
    owner: Option<u32>,
    waiting: bool,
    /// The threads whose waiting call an undo ended and has not returned.
    undone: Vec<u32>,
}

/// Both waits of a process (kept in the console, `VioManager::fs_waits`).
#[derive(Debug, Clone, Default)]
pub struct FsWaits {
    slots: [Slot; 2],
}

impl FsWaits {
    /// Thread `tid` starts waiting: refused while another thread owns the
    /// function. A call made again after a signal handler goes on with its
    /// wait, which may have been undone meanwhile.
    pub fn begin(&mut self, kind: FsWaitKind, tid: u32) -> Result<(), u32> {
        let s = &mut self.slots[kind.index()];
        if s.undone.contains(&tid) { return Ok(()); }
        if s.owner.is_some_and(|o| o != tid) { return Err(ERROR_VIO_FUNCTION_OWNED); }
        (s.owner, s.waiting) = (Some(tid), true);
        Ok(())
    }

    /// The answer of thread `tid`'s waiting call once it was undone.
    pub fn take_undone(&mut self, kind: FsWaitKind, tid: u32) -> Option<u32> {
        let s = &mut self.slots[kind.index()];
        let at = s.undone.iter().position(|&t| t == tid)?;
        s.undone.swap_remove(at);
        Some(ERROR_VIO_RETURN)
    }

    /// Whether a thread waits in the call of `kind`.
    pub fn is_waiting(&self, kind: FsWaitKind) -> bool { self.slots[kind.index()].waiting }

    /// Thread `tid`'s wait ended without an undo (it is ending).
    pub fn end(&mut self, kind: FsWaitKind, tid: u32) {
        let s = &mut self.slots[kind.index()];
        s.undone.retain(|&t| t != tid);
        if s.owner == Some(tid) { s.waiting = false; }
    }

    /// Thread `caller` undoes the function: the waiting thread, if any,
    /// returns `ERROR_VIO_RETURN`; the caller takes the function over or
    /// releases it. The waiting thread's id is returned (to be ended for
    /// `UNDOK_TERMINATE`).
    pub fn undo(&mut self, kind: FsWaitKind, caller: u32, release: bool) -> Result<Option<u32>, u32> {
        let s = &mut self.slots[kind.index()];
        let Some(owner) = s.owner else { return Err(kind.no_thread()) };
        let waiter = s.waiting.then_some(owner);
        if std::mem::take(&mut s.waiting) { s.undone.push(owner); }
        s.owner = if release { None } else { Some(caller) };
        Ok(waiter)
    }
}

impl super::Loader {
    /// `VioSavRedrawWait` (25) / `VioModeWait` (37): check the arguments,
    /// then wait until undone (Warpine never notifies).
    pub(crate) fn vio_fs_wait(&self, kind: FsWaitKind, request: u32, p_notify: u32, handle: u32, tid: u32) -> u32 {
        let max_request = match kind { FsWaitKind::SavRedraw => VSRWI_REDRAW, FsWaitKind::Mode => VMWR_POPUP };
        if request & 0xFFFF > max_request { return ERROR_VIO_INVALID_PARMS; }
        if handle & 0xFFFF != 0 {
            return if kind == FsWaitKind::SavRedraw { ERROR_VIO_INVALID_HANDLE } else { ERROR_VIO_INVALID_PARMS };
        }
        if self.guest_read::<u16>(p_notify).is_none() { return ERROR_VIO_INVALID_PARMS; }
        let mut console = self.shared.console_mgr.lock_or_recover();
        if let Err(e) = console.fs_waits.begin(kind, tid) { return e; }
        debug!("  {kind:?} wait by thread {tid}");
        loop {
            if let Some(rc) = console.fs_waits.take_undone(kind, tid) { return rc; }
            if self.shutting_down() || self.shared.threads.table.lock_or_recover().is_killed(tid) {
                console.fs_waits.end(kind, tid);
                return ERROR_VIO_RETURN;
            }
            // A signal handler first: the call is made again, its wait still
            // there for an undo.
            if self.interrupt_restart() { return ERROR_VIO_RETURN; }
            // Look at the exit and kill flags every 50 ms.
            console = self.shared.vio_cond
                .wait_timeout(console, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// `VioSavRedrawUndo` (28) / `VioModeUndo` (35).
    pub(crate) fn vio_fs_undo(&self, kind: FsWaitKind, own_cmd: u32, kill: u32, handle: u32, tid: u32) -> u32 {
        let (own_cmd, kill) = (own_cmd & 0xFFFF, kill & 0xFFFF);
        if own_cmd > UNDOI_RELEASEOWNER || kill > UNDOK_TERMINATE { return ERROR_VIO_INVALID_PARMS; }
        // VioModeUndo's page has an error for its reserved word.
        if handle & 0xFFFF != 0 {
            return if kind == FsWaitKind::SavRedraw { ERROR_VIO_INVALID_HANDLE } else { ERROR_VIO_BAD_RESERVE };
        }
        let waiter = {
            let mut console = self.shared.console_mgr.lock_or_recover();
            match console.fs_waits.undo(kind, tid, own_cmd == UNDOI_RELEASEOWNER) {
                Ok(w) => w,
                Err(e) => return e,
            }
        };
        if kill == UNDOK_TERMINATE && let Some(w) = waiter {
            // Ends at its return from the waiting call (`DosKillThread`'s way).
            self.shared.threads.table.lock_or_recover().kill(tid, w);
        }
        self.shared.vio_cond.notify_all();
        NO_ERROR
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FsWaitKind::*;

    /// Each call's reserved word has the error of its page; before any
    /// thread waits.
    #[test]
    fn a_reserved_word_is_looked_at_first() {
        let l = super::super::Loader::new_mock();
        assert_eq!(l.vio_fs_undo(Mode, 0, 0, 1, 1), ERROR_VIO_BAD_RESERVE);
        assert_eq!(l.vio_fs_undo(SavRedraw, 0, 0, 1, 1), ERROR_VIO_INVALID_HANDLE);
        assert_eq!(l.vio_fs_wait(Mode, 0, 0x2000, 1, 1), ERROR_VIO_INVALID_PARMS);
        assert_eq!(l.vio_fs_wait(SavRedraw, 0, 0x2000, 1, 1), ERROR_VIO_INVALID_HANDLE);
    }

    #[test]
    fn one_thread_owns_each_wait() {
        let mut w = FsWaits::default();
        assert_eq!(w.begin(SavRedraw, 2), Ok(()));
        assert_eq!(w.begin(SavRedraw, 3), Err(ERROR_VIO_FUNCTION_OWNED));
        assert_eq!(w.begin(Mode, 3), Ok(()), "the other wait is separate");
    }

    #[test]
    fn an_undo_ends_the_wait_with_an_error_and_moves_ownership() {
        let mut w = FsWaits::default();
        w.begin(SavRedraw, 2).unwrap();
        assert_eq!(w.take_undone(SavRedraw, 2), None);
        assert_eq!(w.undo(SavRedraw, 1, false), Ok(Some(2)));
        assert_eq!(w.take_undone(SavRedraw, 2), Some(ERROR_VIO_RETURN));
        assert_eq!(w.begin(SavRedraw, 2), Err(ERROR_VIO_FUNCTION_OWNED), "thread 1 owns it now");
        assert_eq!(w.begin(SavRedraw, 1), Ok(()));
    }

    #[test]
    fn a_release_lets_any_thread_wait() {
        let mut w = FsWaits::default();
        w.begin(Mode, 2).unwrap();
        assert_eq!(w.undo(Mode, 1, true), Ok(Some(2)));
        w.take_undone(Mode, 2);
        assert_eq!(w.undo(Mode, 1, true), Err(ERROR_VIO_NO_MODE_THREAD));
        assert_eq!(w.begin(Mode, 3), Ok(()));
    }

    /// A wait left for a signal handler is undone all the same, and a wait
    /// that began since is another's.
    #[test]
    fn a_wait_made_again_hears_of_its_undo() {
        let mut w = FsWaits::default();
        w.begin(Mode, 2).unwrap();
        assert!(w.is_waiting(Mode), "its thread runs a handler");
        assert_eq!(w.undo(Mode, 1, true), Ok(Some(2)));
        w.begin(Mode, 3).unwrap();
        assert_eq!(w.take_undone(Mode, 3), None);
        assert_eq!((w.begin(Mode, 2), w.take_undone(Mode, 2)), (Ok(()), Some(ERROR_VIO_RETURN)));
        assert_eq!(w.begin(Mode, 2), Err(ERROR_VIO_FUNCTION_OWNED));
        assert!(w.is_waiting(Mode));
    }

    #[test]
    fn an_undo_without_an_owner_is_refused() {
        let mut w = FsWaits::default();
        assert_eq!(w.undo(SavRedraw, 1, false), Err(ERROR_VIO_NO_SAVE_RESTORE_THD));
        assert_eq!(w.undo(Mode, 1, false), Err(ERROR_VIO_NO_MODE_THREAD));
    }

    #[test]
    fn an_owner_not_waiting_is_undone_without_a_waiter() {
        let mut w = FsWaits::default();
        w.begin(SavRedraw, 2).unwrap();
        w.end(SavRedraw, 2);
        assert_eq!(w.undo(SavRedraw, 1, true), Ok(None));
    }
}
