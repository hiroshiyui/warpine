// SPDX-License-Identifier: GPL-3.0-or-later
//
// Whose screen a VIO call works on: the process's own, its pop-up's, or
// none (ADR-0251). `VioPopUp`, `VioEndPopUp`, `VioScrLock` and
// `VioScrUnLock`, and what a detached process or an open pop-up refuses.
//
// Behaviour follows the pages of IBM's Control Program Programming
// Reference (16-bit calls) of these calls. During a pop-up only the calls
// `VioPopUp`'s page lists work, with handle 0. Warpine's pop-up is the
// process's own screen, saved and put back.
//
// Warpine's own choices (unverified, `doc/unverified.md`): `VioPopUp` in a
// detached process fails with `ERROR_VIO_DETACHED`, which its page does not
// name (a pop-up of its own is not built); a presentation space's handle is
// taken there, as the space is no screen of the session; `VioPopUp`'s
// reserved bits are `ERROR_VIO_INVALID_PARMS`; a lock outlives its thread,
// as any thread of the process may end it.

#![forbid(unsafe_code)]

use std::time::Duration;

use log::debug;

use super::avio::{ANY_SCREEN_CALLS, SCREEN_ONLY_CALLS, WRITE_CALLS};
use super::constants::*;
use super::mutex_ext::MutexExt;
use super::vio_fullscreen::FsWaitKind;

/// The VIO calls on the session's screen that take no handle but a
/// reserved 0, and that a detached process is refused: VioGetPhysBuf,
/// VioDeRegister, VioPrtSc, VioPopUp, VioScrUnLock, VioScrLock,
/// VioSavRedrawWait, VioSavRedrawUndo, VioModeUndo, VioModeWait,
/// VioRegister, VioPrtScToggle.
const SESSION_CALLS: &[u32] = &[2, 6, 8, 11, 18, 23, 25, 28, 35, 37, 45, 50];
/// Of the calls with a screen's handle those `VioPopUp`'s page does not
/// list as allowed during a pop-up: VioSetAnsi, VioSetMode, VioGetBuf,
/// VioShowBuf, VioCheckCharType.
const NOT_IN_POPUP: &[u32] = &[5, 22, 31, 43, 75];
const VIO_POP_UP: u32 = 11;

/// `VioPopUp`'s options; the other bits are 0.
const POPUP_WAIT: u16 = 0x0001;
const POPUP_TRANSPARENT: u16 = 0x0002;

impl super::Loader {
    /// Before VIO call `ordinal` on `hvio` (its last argument): its answer
    /// when this process may not make it now. The handle is looked at
    /// first, then whether there is a screen, then the pop-up.
    pub(super) fn vio_refusal(&self, ordinal: u32, hvio: u32) -> Option<u32> {
        let of_session = SESSION_CALLS.contains(&ordinal);
        let with_handle = [WRITE_CALLS, ANY_SCREEN_CALLS, SCREEN_ONLY_CALLS].iter().any(|l| l.contains(&ordinal));
        if !of_session && !with_handle { return None; }
        let screen = of_session || hvio as u16 == 0;
        if !screen && let Some(rc) = self.vio_handle_refusal(ordinal, hvio) { return Some(rc); }
        if screen && self.shared.is_detached() { return Some(ERROR_VIO_DETACHED); }
        if ordinal == VIO_POP_UP || self.shared.console_mgr.lock_or_recover().popup.is_none() { return None; }
        if of_session || NOT_IN_POPUP.contains(&ordinal) { return Some(ERROR_VIO_ILLEGAL_DURING_POPUP); }
        // "An error is returned if issued with a non-zero handle."
        (!screen).then_some(ERROR_VIO_INVALID_HANDLE)
    }

    /// VioPopUp (ordinal 11): open the pop-up screen. `*p_options` bit 0 is
    /// "wait", bit 1 "transparent". While another is open, it waits for that
    /// one's end or is `ERROR_VIO_EXISTING_POPUP`; a transparent one is
    /// refused while a thread waits in `VioSavRedrawWait`.
    pub(super) fn vio_pop_up(&self, p_options: u32, hvio: u32, tid: u32) -> u32 {
        if hvio & 0xFFFF != 0 { return ERROR_VIO_INVALID_HANDLE; }
        let Some(options) = self.guest_read::<u16>(p_options) else { return ERROR_VIO_INVALID_PARMS };
        debug!("  VioPopUp(options=0x{options:04X})");
        if options & !(POPUP_WAIT | POPUP_TRANSPARENT) != 0 { return ERROR_VIO_INVALID_PARMS; }
        let transparent = options & POPUP_TRANSPARENT != 0;
        let mut console = self.shared.console_mgr.lock_or_recover();
        if transparent && console.fs_waits.is_waiting(FsWaitKind::SavRedraw) { return ERROR_VIO_TRANSPARENT_POPUP; }
        while console.popup.is_some() {
            let ends = self.stop_or_restart() || self.shared.threads.table.lock_or_recover().is_killed(tid);
            if ends || options & POPUP_WAIT == 0 { return ERROR_VIO_EXISTING_POPUP; }
            // Look at the exit and kill flags every 50 ms.
            console = self.shared.vio_cond
                .wait_timeout(console, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner()).0;
        }
        let saved = console.begin_popup(transparent);
        console.popup = Some(saved);
        NO_ERROR
    }

    /// VioEndPopUp (ordinal 1): close the pop-up and put the screen back.
    pub(super) fn vio_end_pop_up(&self, hvio: u32) -> u32 {
        debug!("  VioEndPopUp");
        if hvio & 0xFFFF != 0 { return ERROR_VIO_INVALID_HANDLE; }
        let mut console = self.shared.console_mgr.lock_or_recover();
        let Some(saved) = console.popup.take() else { return ERROR_VIO_NO_POPUP };
        console.end_popup(saved);
        drop(console);
        self.shared.vio_cond.notify_all();
        NO_ERROR
    }

    /// VioScrLock (ordinal 23): lock the screen for the calling thread.
    /// With Warpine's single screen nothing switches it away, so the lock
    /// only keeps other threads out: `*pf_not_locked` is 1 for a thread
    /// that does not wait, `ERROR_VIO_LOCK` for one that would wait for
    /// another thread of the session.
    pub(super) fn vio_scr_lock(&self, f_wait: u32, pf_not_locked: u32, hvio: u32, tid: u32) -> u32 {
        debug!("  VioScrLock(wait={f_wait})");
        let f_wait = f_wait & 0xFFFF;
        if f_wait > 1 { return ERROR_VIO_WAIT_FLAG; }
        if hvio & 0xFFFF != 0 { return ERROR_VIO_INVALID_HANDLE; }
        if !self.guest_output_ok(pf_not_locked, 1) { return ERROR_VIO_INVALID_PARMS; }
        let mut console = self.shared.console_mgr.lock_or_recover();
        let status = match console.scr_lock {
            Some(owner) if owner != tid && f_wait == 1 => return ERROR_VIO_LOCK,
            Some(owner) if owner != tid => 1u8,
            _ => { console.scr_lock = Some(tid); 0 }
        };
        drop(console);
        self.write_out::<u8>(pf_not_locked, status);
        NO_ERROR
    }

    /// VioScrUnLock (ordinal 18): release the process's lock. "The
    /// VioScrUnLock call must be issued by a thread in the same process as
    /// the thread that issued VioScrLock."
    pub(super) fn vio_scr_unlock(&self, hvio: u32) -> u32 {
        debug!("  VioScrUnLock");
        if hvio & 0xFFFF != 0 { return ERROR_VIO_INVALID_HANDLE; }
        if self.shared.console_mgr.lock_or_recover().scr_lock.take().is_none() { return ERROR_VIO_UNLOCK; }
        NO_ERROR
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;
    use std::sync::atomic::Ordering;

    const AT: u32 = 0x0020_0000;

    /// VIO call `ordinal` of thread 1, its last argument `last`, the others
    /// the ones given (the one before the last first).
    fn call(l: &Loader, ordinal: u32, args: &[u32]) -> u32 {
        l.viocalls_with(0, ordinal, &|at| args.get(at as usize / 4 - 1).copied().unwrap_or(0))
    }

    /// A detached process has no screen: every call on it says so, and so
    /// does VioPopUp; a presentation space stays usable, a wrong handle
    /// wrong.
    #[test]
    fn a_detached_process_has_no_screen() {
        let l = Loader::new_mock();
        assert_eq!(l.vio_create_ps(AT, 10, 20, 0, 1, 0), NO_ERROR);
        let space = u32::from(l.guest_read::<u16>(AT).unwrap());
        l.shared.detached.store(true, Ordering::Relaxed);
        for &ordinal in [WRITE_CALLS, ANY_SCREEN_CALLS, SCREEN_ONLY_CALLS, SESSION_CALLS].into_iter().flatten() {
            assert_eq!(call(&l, ordinal, &[0]), ERROR_VIO_DETACHED, "ordinal {ordinal}");
        }
        assert_eq!(call(&l, 15, &[space, 3, 2]), NO_ERROR, "VioSetCurPos of a space");
        assert_eq!(call(&l, 15, &[0x77, 3, 2]), ERROR_VIO_INVALID_HANDLE);
        assert_eq!(call(&l, 1, &[0]), ERROR_VIO_NO_POPUP);
    }

    /// During a pop-up the calls of VioPopUp's page work with handle 0
    /// alone; afterwards every call does again.
    #[test]
    fn a_pop_up_allows_the_calls_its_page_lists() {
        let l = Loader::new_mock();
        assert_eq!(l.vio_create_ps(AT, 10, 20, 0, 1, 0), NO_ERROR);
        let space = u32::from(l.guest_read::<u16>(AT).unwrap());
        l.guest_write::<u16>(AT, 0).unwrap();
        assert_eq!(call(&l, 11, &[0, AT]), NO_ERROR);
        for &ordinal in [WRITE_CALLS, ANY_SCREEN_CALLS, SCREEN_ONLY_CALLS, SESSION_CALLS].into_iter().flatten() {
            let allowed = ordinal == 11 || !SESSION_CALLS.contains(&ordinal) && !NOT_IN_POPUP.contains(&ordinal);
            assert_eq!(call(&l, ordinal, &[0]) != ERROR_VIO_ILLEGAL_DURING_POPUP, allowed, "ordinal {ordinal}");
        }
        assert_eq!(call(&l, 15, &[0, 3, 2]), NO_ERROR);
        assert_eq!(call(&l, 15, &[space, 3, 2]), ERROR_VIO_INVALID_HANDLE, "a space");
        assert_eq!(call(&l, 11, &[0, AT]), ERROR_VIO_EXISTING_POPUP, "no wait");
        assert_eq!(call(&l, 1, &[0]), NO_ERROR);
        assert_eq!(call(&l, 15, &[space, 3, 2]), NO_ERROR);
    }

    /// A second pop-up that waits opens once the first has ended.
    #[test]
    fn a_waiting_pop_up_follows_the_first() {
        let l = Loader::new_mock();
        l.guest_write::<u16>(AT, POPUP_WAIT).unwrap();
        assert_eq!(l.vio_pop_up(AT, 0, 1), NO_ERROR);
        let second = Loader { shared: std::sync::Arc::clone(&l.shared), ..Loader::new_mock() };
        let waiting = std::thread::spawn(move || second.vio_pop_up(AT, 0, 2));
        std::thread::sleep(Duration::from_millis(20));
        assert!(!waiting.is_finished());
        assert_eq!(l.vio_end_pop_up(0), NO_ERROR);
        assert_eq!(waiting.join().unwrap(), NO_ERROR);
        assert_eq!(l.vio_end_pop_up(0), NO_ERROR, "the second one's");
    }

    /// A transparent pop-up is refused beside a thread in VioSavRedrawWait.
    #[test]
    fn a_transparent_pop_up_needs_a_screen_nobody_redraws() {
        let l = Loader::new_mock();
        l.guest_write::<u16>(AT, POPUP_TRANSPARENT).unwrap();
        l.shared.console_mgr.lock_or_recover().fs_waits.begin(FsWaitKind::SavRedraw, 2).unwrap();
        assert_eq!(l.vio_pop_up(AT, 0, 1), ERROR_VIO_TRANSPARENT_POPUP);
        l.shared.console_mgr.lock_or_recover().fs_waits.end(FsWaitKind::SavRedraw);
        assert_eq!(l.vio_pop_up(AT, 0, 1), NO_ERROR);
    }

    /// The lock keeps other threads out; any thread of the process ends it,
    /// and a place that cannot be written leaves the screen unlocked.
    #[test]
    fn the_screen_lock_is_the_processs() {
        let l = Loader::new_mock();
        assert_eq!(l.vio_scr_lock(0, 0, 0, 1), ERROR_VIO_INVALID_PARMS);
        assert_eq!(l.vio_scr_unlock(0), ERROR_VIO_UNLOCK);
        assert_eq!(l.vio_scr_lock(0, AT, 0, 1), NO_ERROR);
        assert_eq!(l.guest_read::<u8>(AT), Some(0));
        assert_eq!(l.vio_scr_lock(0, AT, 0, 2), NO_ERROR);
        assert_eq!(l.guest_read::<u8>(AT), Some(1));
        assert_eq!(l.vio_scr_lock(1, AT, 0, 2), ERROR_VIO_LOCK);
        assert_eq!(l.vio_scr_lock(2, AT, 0, 2), ERROR_VIO_WAIT_FLAG);
        // Thread 2's.
        assert_eq!(l.viocalls_with(1, 18, &|_| 0), NO_ERROR);
        assert_eq!(l.vio_scr_lock(1, AT, 0, 2), NO_ERROR);
    }
}
