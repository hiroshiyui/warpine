// SPDX-License-Identifier: GPL-3.0-or-later

//! `WinLockVisRegions`: one thread keeps the windows as they are while it
//! copies what is on the screen (PM Reference).
//!
//! A thread that would show, hide, move, make or destroy a window meanwhile
//! waits at that call. It still answers what is sent to it, and while it
//! answers the thread that holds the lock nobody waits, so that neither hangs
//! on the other. The lock counts, and goes when
//! its thread ends.
//!
//! Warpine's choices (`doc/unverified.md`): it holds within the program;
//! what the user does with the pointer goes on; a thread that unlocks what
//! it does not hold gets FALSE, without an error.

use std::sync::Arc;
use std::time::Duration;

use super::mutex_ext::MutexExt;
use super::pm_remote::AfterSent;
use super::{ApiResult, Loader};

const ORD_LOCK_VIS_REGIONS: u32 = 782;
/// The calls, beside those that make windows, that change what of a window
/// is to be seen: WinDestroyWindow, WinDismissDlg, WinEnableWindowUpdate,
/// WinFocusChange, WinSetActiveWindow, WinSetMultWindowPos, WinSetParent,
/// WinSetWindowPos, WinShowWindow.
const CHANGING_CALLS: [u32; 9] = [728, 729, 736, 746, 851, 863, 865, 875, 883];
/// How long a waiting thread waits before it looks again.
const LOCK_WAIT: Duration = Duration::from_millis(5);

impl Loader {
    /// `WinLockVisRegions(hwndDesktop, fLock)`: while another thread has
    /// them locked, a lock waits.
    pub(super) fn win_lock_vis_regions(&self, tid: u32, desktop: u32, lock: bool) -> ApiResult {
        if !self.check_desktop_arg(tid, desktop) { return ApiResult::Normal(0); }
        let (mut wm, held) = loop {
            let wm = self.shared.window_mgr.lock_or_recover();
            match wm.vis_lock {
                Some((t, n)) if t == tid => break (wm, n),
                None => break (wm, 0),
                Some(_) if !lock => return ApiResult::Normal(0),
                Some(_) => {}
            }
            drop(wm);
            if let Some(r) = self.wait_a_little(tid, ORD_LOCK_VIS_REGIONS, LOCK_WAIT) { return r; }
        };
        wm.vis_lock = match (lock, held) {
            (true, n) => Some((tid, n.saturating_add(1))),
            (false, 0) => return ApiResult::Normal(0),
            (false, 1) => None,
            (false, n) => Some((tid, n - 1)),
        };
        ApiResult::Normal(1)
    }

    /// Before PMWIN call `ordinal` of thread `tid`: when it would change
    /// the visible regions another thread holds, wait until they are free.
    /// `Some` is what the call returns now instead (a message sent to this
    /// thread to be run first, after which the call is made again).
    pub(super) fn wait_for_vis_regions(&self, tid: u32, ordinal: u32) -> Option<ApiResult> {
        let held = || {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.vis_lock.is_some_and(|(t, _)| t != tid && !wm.awaits_an_answer(t))
        };
        if !held() || !(CHANGING_CALLS.contains(&ordinal) || super::pm_win::WINDOW_MAKING_CALLS.contains(&ordinal))
            || self.remote_resuming(tid) {
            return None;
        }
        while held() {
            if let Some(r) = self.wait_a_little(tid, ordinal, LOCK_WAIT) { return Some(r); }
        }
        None
    }

    /// Wait `slice`, or until something comes into the thread's queue.
    /// `Some`: a message sent to it to be run first, after which PMWIN call
    /// `ordinal` is made again, or 0 when the program is to stop.
    pub(super) fn wait_a_little(&self, tid: u32, ordinal: u32, slice: Duration) -> Option<ApiResult> {
        let (sent, wait) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(tid);
            let wait = hmq.and_then(|h| wm.get_mq(h)).map(|mq| {
                let q = mq.lock_or_recover();
                (Arc::clone(&q.cond), Arc::clone(&q.lock))
            });
            (hmq.and_then(|h| wm.take_sent(h)), wait)
        };
        if let Some(s) = sent { return Some(self.run_sent(tid, s, AfterSent::Rerun(ordinal))); }
        if self.stop_or_restart() { return Some(ApiResult::Normal(0)); }
        match wait {
            Some((cond, lock)) => { let _ = cond.wait_timeout(lock.lock_or_recover(), slice); }
            None => std::thread::sleep(slice),
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::constants::HWND_DESKTOP;

    fn lock(l: &Loader, tid: u32, on: bool) -> u32 {
        match l.win_lock_vis_regions(tid, HWND_DESKTOP, on) { ApiResult::Normal(v) => v, _ => panic!("no value") }
    }

    /// The lock counts, belongs to its thread, holds back only calls that
    /// change windows, and goes with its thread.
    #[test]
    fn the_lock_belongs_to_its_thread() {
        const SHOW: u32 = 883;
        const QUERY_RECT: u32 = 840;
        let l = Loader::new_mock();
        assert_eq!(lock(&l, 1, false), 0, "nothing to unlock");
        assert_eq!((lock(&l, 1, true), lock(&l, 1, true)), (1, 1));
        assert_eq!(lock(&l, 2, false), 0, "another's");
        assert!(l.wait_for_vis_regions(1, SHOW).is_none(), "its own calls go on");
        assert!(l.wait_for_vis_regions(2, QUERY_RECT).is_none(), "a question goes on");
        std::thread::scope(|s| {
            let waits = s.spawn(|| l.wait_for_vis_regions(2, SHOW).is_none());
            std::thread::sleep(Duration::from_millis(30));
            assert_eq!(lock(&l, 1, false), 1);
            std::thread::sleep(Duration::from_millis(30));
            assert!(!waits.is_finished(), "one lock is left");
            l.shared.window_mgr.lock_or_recover().forget_thread(1);
            assert!(waits.join().unwrap());
        });
        assert_eq!(lock(&l, 2, true), 1);
        // While another thread answers its thread's message nobody waits
        // for it: that answer may need the call. Before it has begun, the
        // one that waits is to take the message first.
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let begun = wm.a_send_of(2);
            assert!(wm.awaits_an_answer(2));
            wm.not_begun(begun);
            assert!(!wm.awaits_an_answer(2));
            drop(wm);
            l.forget_own_send(begun);
        }
        let awaits = l.shared.window_mgr.lock_or_recover().a_send_of(2);
        assert!(l.wait_for_vis_regions(1, SHOW).is_none());
        l.forget_own_send(awaits);
        std::thread::scope(|s| {
            let waits = s.spawn(|| l.wait_for_vis_regions(1, SHOW).is_none());
            std::thread::sleep(Duration::from_millis(30));
            assert!(!waits.is_finished());
            assert_eq!(lock(&l, 2, false), 1);
            assert!(waits.join().unwrap());
        });
    }
}
