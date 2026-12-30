// SPDX-License-Identifier: GPL-3.0-or-later
//! `WM_CONTROL`: what a built-in control tells its owner, sent before the
//! call that brought it about returns (ADR-0249, decision 7).
//!
//! A control works on the host, in the middle of a call (a key or click
//! that `WinDispatchMsg` gave it, `LM_SELECTITEM`, `WinSetWindowText`),
//! where no window procedure can run. So it notes the notification
//! ([`WindowManager::notify_owner`]), and the end of the call sends those
//! its thread noted, in their order, with what the windows are owed for a
//! change of the focus or of their places (`Loader::owed_chain`). None is
//! lost to a full queue, and the owner finds the control as the message
//! left it.
//!
//! Warpine's own (unverified):
//! * the owner hears it once the message has been handled, not in its
//!   middle: a control repaints first, and "about to" is "just now"
//!   (`CBN_SHOWLIST`);
//! * an owner in another thread is waited for, as `WinSendMsg` does; only
//!   the gain and loss of the focus are posted there, as `pm_focus.rs` says
//!   for the messages they come with;
//! * a notification of the GUI thread, which is in no call, and one for a
//!   window without a procedure are posted; a combination box and a spin
//!   button hear their own parts at once.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use super::constants::WM_CONTROL;
use super::mutex_ext::MutexExt;
use super::pm_hook::CallStep;
use super::pm_types::WindowManager;
use super::Loader;

/// Most notifications the calls of all threads may owe at once; one more
/// is posted. (A call brings about a handful.)
const MAX_NOTICES: usize = 4096;

/// How often a combination box may, by what its parts tell it, change them
/// again within one message; the rest goes the way of all notifications.
const MAX_PART_ROUNDS: u32 = 8;

/// What control `control` tells its owner: the notification code and
/// `WM_CONTROL`'s second parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notice {
    control: u32,
    code: u32,
    data: u32,
    /// An owner in another thread is not waited for.
    posts_elsewhere: bool,
}

/// The notifications noted and not yet sent, each with the vCPU of the
/// thread whose call is to send it.
#[derive(Debug, Default)]
pub struct Notices {
    waiting: Vec<(u32, Notice)>,
    /// How many there are, read at the end of every call.
    count: Arc<AtomicU32>,
}

impl Notices {
    pub fn count(&self) -> Arc<AtomicU32> { Arc::clone(&self.count) }

    fn recount(&self) { self.count.store(self.waiting.len() as u32, Ordering::Relaxed); }

    /// Those of `vcpu`'s calls, taken.
    fn take(&mut self, vcpu: u32) -> Vec<Notice> {
        let (mine, others) = std::mem::take(&mut self.waiting).into_iter().partition(|&(by, _)| by == vcpu);
        self.waiting = others;
        self.recount();
        let mine: Vec<(u32, Notice)> = mine;
        mine.into_iter().map(|(_, n)| n).collect()
    }

    /// Controls are gone: they tell nothing more.
    pub(super) fn forget(&mut self, gone: impl Fn(&u32) -> bool) {
        self.waiting.retain(|(_, n)| !gone(&n.control));
        self.recount();
    }
}

impl WindowManager {
    /// Tell the owner of control `hwnd`: `WM_CONTROL`, mp1 the control's id
    /// and notification code `code`, mp2 `data`.
    pub fn notify_owner(&mut self, hwnd: u32, code: u32, data: u32) {
        self.note(Notice { control: hwnd, code, data, posts_elsewhere: false });
    }

    /// As [`Self::notify_owner`], for the gain or loss of the focus.
    pub(super) fn notify_owner_of_focus(&mut self, hwnd: u32, code: u32, data: u32) {
        self.note(Notice { control: hwnd, code, data, posts_elsewhere: true });
    }

    fn note(&mut self, notice: Notice) {
        match super::interrupt::own_vcpu() {
            Some(vcpu) if self.notices.waiting.len() < MAX_NOTICES => {
                self.notices.waiting.push((vcpu, notice));
                self.notices.recount();
            }
            _ => self.post_notice(notice),
        }
    }

    /// The message of `notice`: its window, mp1 and mp2; `None` when the
    /// control is gone or has nobody to tell.
    fn notice_message(&self, notice: Notice) -> Option<(u32, u32, u32)> {
        let owner = self.notify_target(notice.control);
        let id = self.get_window(notice.control)?.id;
        (owner != 0 && owner != notice.control && self.is_window(owner))
            .then_some((owner, (notice.code << 16) | (id & 0xFFFF), notice.data))
    }

    fn post_notice(&mut self, notice: Notice) {
        if let Some((owner, mp1, mp2)) = self.notice_message(notice) { self.post_msg(owner, WM_CONTROL, mp1, mp2); }
    }

    /// What thread `vcpu`'s calls noted, for the end of its call.
    pub(super) fn owed_notices(&mut self, vcpu: u32) -> Vec<Notice> { self.notices.take(vcpu) }

    /// Whether window `hwnd` is a combination box or spin button whose
    /// messages go to Warpine's own procedure.
    fn hears_own_parts(&self, hwnd: u32) -> bool {
        self.get_window(hwnd).is_some_and(|w| w.combo.is_some() || w.spin.is_some()) && self.own_proc(hwnd) == 0
    }

    /// What thread `vcpu`'s calls noted for such windows, taken as messages.
    fn part_notices(&mut self, vcpu: u32) -> Vec<(u32, u32, u32)> {
        let (parts, others) = std::mem::take(&mut self.notices.waiting).into_iter()
            .partition(|&(by, n)| by == vcpu && self.hears_own_parts(self.notify_target(n.control)));
        self.notices.waiting = others;
        self.notices.recount();
        let parts: Vec<(u32, Notice)> = parts;
        parts.into_iter().filter_map(|(_, n)| self.notice_message(n)).collect()
    }

    /// What thread `vcpu`'s calls noted is posted instead: the thread waits
    /// for a message, or is gone. Whether there was anything.
    pub(super) fn defer_notices(&mut self, vcpu: u32) -> bool {
        let mine = self.notices.take(vcpu);
        for &n in &mine { self.post_notice(n); }
        !mine.is_empty()
    }
}

impl Loader {
    /// The combination boxes and spin buttons that the parts in them told
    /// something in this handling of a message hear it now: their field's
    /// text, and what they tell their own owner, belong to it.
    pub(super) fn hear_own_parts(&self) {
        let Some(vcpu) = super::interrupt::own_vcpu() else { return };
        for _ in 0..MAX_PART_ROUNDS {
            let told = self.shared.window_mgr.lock_or_recover().part_notices(vcpu);
            if told.is_empty() { return; }
            for (hwnd, mp1, mp2) in told { self.dispatch_builtin_control(hwnd, WM_CONTROL, mp1, mp2); }
        }
    }

    /// The step that sends `notice` now, if its control is still there and
    /// its owner has a procedure (a standard frame's client, for a control
    /// of the frame's).
    pub(super) fn notice_step(&self, notice: Notice) -> Option<CallStep> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let (owner, mp1, mp2) = wm.notice_message(notice)?;
        let (pfn, hwnd) = wm.message_route(owner, WM_CONTROL, mp1);
        let queue = wm.find_hmq_for_hwnd(hwnd);
        let own = super::interrupt::own_vcpu().and_then(|vcpu| wm.thread_queue(vcpu));
        // A combination box or spin button hears its own parts at once: what
        // it then tells its owner belongs to the same call.
        if pfn == 0 && !wm.hears_own_parts(hwnd) || queue.is_none() || (notice.posts_elsewhere && queue != own) {
            wm.post_msg(owner, WM_CONTROL, mp1, mp2);
            return None;
        }
        Some(CallStep::send(pfn, hwnd, WM_CONTROL, mp1, mp2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::*;
    use crate::loader::interrupt::{begin_call, end_call};
    use crate::loader::pm_hook::ChainEnd;
    use crate::loader::threads::{MAIN_TID, MAIN_VCPU_ID};
    use crate::loader::ApiResult;

    const PROC: u32 = 0x2_5000;

    /// A window of the program's with procedure [`PROC`] on the main
    /// thread's queue, and a list box of three items in it (id 7).
    struct Fx { loader: Loader, hmq: u32, owner: u32, list: u32 }

    fn fixture() -> Fx {
        let loader = Loader::new_mock();
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.register_class("App".into(), PROC, 0);
        let hmq = wm.create_mq(437);
        wm.tid_to_hmq.insert(MAIN_VCPU_ID, hmq);
        let owner = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let list = wm.create_window("WC_LISTBOX".into(), owner, hmq);
        wm.get_window_mut(list).unwrap().id = 7;
        wm.get_window_mut(owner).unwrap().pfn_wp = PROC;
        drop(wm);
        for (i, text) in ["one", "two", "three"].into_iter().enumerate() {
            let at = 0x2_6000 + 16 * i as u32;
            loader.guest_write_bytes(at, format!("{text}\0").as_bytes()).unwrap();
            loader.dispatch_builtin_at_once(list, LM_INSERTITEM, LIT_END, at);
        }
        Fx { loader, hmq, owner, list }
    }

    impl Fx {
        fn wm(&self) -> impl std::ops::DerefMut<Target = WindowManager> + '_ { self.loader.shared.window_mgr.lock_or_recover() }

        fn posted(&self) -> Vec<(u32, u32, u32)> {
            let mq = self.wm().get_mq(self.hmq).unwrap();
            let mut mq = mq.lock_or_recover();
            mq.messages.drain(..).filter(|m| m.msg == WM_CONTROL).map(|m| (m.hwnd, m.mp1, m.mp2)).collect()
        }

        /// What the end of a call returning `v` sends the windows, and the
        /// call's value then.
        fn ends(&self, v: u32) -> (Vec<(u32, u32, u32)>, u32) {
            let chain = match self.loader.send_owed(MAIN_VCPU_ID, ApiResult::Normal(v), u64::from) {
                ApiResult::CallChain(c) => c,
                ApiResult::Normal(v) => return (Vec::new(), v),
                other => panic!("{other:?}"),
            };
            let sent = chain.steps.iter().filter_map(|s| {
                let CallStep::Notice(n) = s else { panic!("{s:?}") };
                let CallStep::Guest { proc_addr, args, .. } = self.loader.notice_step(*n)? else { panic!() };
                assert_eq!((proc_addr, args[1]), (PROC, WM_CONTROL));
                Some((args[0], args[2], args[3]))
            }).collect();
            let ChainEnd::Return(v) = self.loader.finish_chain(&chain) else { panic!("the call returns") };
            (sent, v)
        }
    }

    const fn selected(id: u32) -> u32 { LN_SELECT << 16 | id }

    /// The owner hears it before the call returns, which keeps its value;
    /// nothing is posted. The old way was a posted message.
    #[test]
    fn a_call_sends_what_its_control_tells() {
        let f = fixture();
        begin_call(MAIN_TID, false);
        let ApiResult::Normal(v) = f.loader.dispatch_builtin_control(f.list, LM_SELECTITEM, 1, 1) else { panic!() };
        assert_eq!(f.ends(v), (vec![(f.owner, selected(7), f.list)], 1));
        assert_eq!(f.ends(5), (vec![], 5), "once only");
        end_call();
        assert!(f.posted().is_empty());
    }

    /// A combination box hears the list in it without a detour through the
    /// queue, on the way to the owner.
    #[test]
    fn a_combination_box_hears_its_parts_at_once() {
        let f = fixture();
        let combo = {
            let mut wm = f.wm();
            let combo = wm.create_window("WC_COMBOBOX".into(), f.owner, f.hmq);
            wm.get_window_mut(combo).unwrap().combo = Some(Default::default());
            wm.get_window_mut(f.list).unwrap().owner = combo;
            combo
        };
        begin_call(MAIN_TID, false);
        f.wm().notify_owner(f.list, LN_SELECT, f.list);
        let [notice] = f.wm().owed_notices(MAIN_VCPU_ID)[..] else { panic!("one") };
        assert_eq!(f.loader.notice_step(notice), Some(CallStep::Builtin { hwnd: combo, msg: WM_CONTROL, mp1: selected(7), mp2: f.list }));
        end_call();
        assert!(f.posted().is_empty());
    }

    /// In no call (the GUI thread's), and when the thread waits for a
    /// message before its call ends, it is posted.
    #[test]
    fn what_no_call_can_send_is_posted() {
        let f = fixture();
        f.wm().notify_owner(f.list, LN_ENTER, f.list);
        assert_eq!(f.posted(), [(f.owner, LN_ENTER << 16 | 7, f.list)]);
        begin_call(MAIN_TID, false);
        f.wm().notify_owner(f.list, LN_ENTER, f.list);
        assert!(f.posted().is_empty());
        assert!(f.loader.defer_owed_of(MAIN_VCPU_ID));
        assert!(!f.loader.defer_owed_of(MAIN_VCPU_ID));
        end_call();
        assert_eq!(f.posted().len(), 1);
    }

    /// A control that is gone tells nothing, and an owner that is gone
    /// hears nothing.
    #[test]
    fn the_end_of_a_window_ends_its_notices() {
        for gone in 0..2 {
            let f = fixture();
            begin_call(MAIN_TID, false);
            f.wm().notify_owner(f.list, LN_ENTER, f.list);
            let doomed = [f.list, f.owner][gone];
            assert!(f.wm().destroy_window(doomed));
            assert_eq!(f.ends(1), (vec![], 1), "{gone}");
            end_call();
            assert!(f.posted().is_empty());
        }
    }

    /// One thread's calls do not send what another's noted; an owner in
    /// another thread is not waited for only when the focus changed.
    #[test]
    fn each_thread_sends_its_own() {
        const OTHER_TID: u32 = 5;
        let f = fixture();
        begin_call(OTHER_TID, false);
        f.wm().notify_owner(f.list, LN_ENTER, f.list);
        f.wm().notify_owner_of_focus(f.list, LN_SETFOCUS, f.list);
        end_call();
        begin_call(MAIN_TID, false);
        assert_eq!(f.ends(1), (vec![], 1));
        end_call();
        begin_call(OTHER_TID, false);
        let noted = f.wm().owed_notices(OTHER_TID);
        let [enter, focus] = noted[..] else { panic!("{noted:?}") };
        assert!(f.loader.notice_step(enter).is_some());
        assert!(f.loader.notice_step(focus).is_none());
        end_call();
        assert_eq!(f.posted(), [(f.owner, LN_SETFOCUS << 16 | 7, f.list)]);
    }

    /// However many a call notes, there is an end to what is kept.
    #[test]
    fn the_notices_have_a_bound() {
        let f = fixture();
        begin_call(MAIN_TID, false);
        for _ in 0..MAX_NOTICES + 3 { f.wm().notify_owner(f.list, LN_ENTER, f.list); }
        assert_eq!(f.wm().owed_notices(MAIN_VCPU_ID).len(), MAX_NOTICES);
        end_call();
        assert_eq!(f.posted().len(), 3);
    }
}
