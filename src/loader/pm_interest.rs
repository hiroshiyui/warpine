// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Message interest (round seven P3): `WinSetMsgInterest` and
//! `WinSetClassMsgInterest`.
//!
//! The *PM Reference*: either call "has no effect unless the MsgControlHook
//! hook, which is invoked by this function, has been set". The hook
//! (`HK_MSGCONTROL`, `BOOL MsgControlHook(HAB, LONG idContext, HWND,
//! PSZ pszClassname, ULONG usMsgclass, LONG idControl, PBOOL fSuccess)`)
//! gets `MCHK_MSGINTEREST` / `MCHK_CLASSMSGINTEREST`; a hook returning
//! TRUE ends the chain, and `*fSuccess` FALSE says the state could not be
//! changed. The interest of a message class is `SMI_INTEREST`,
//! `SMI_NOINTEREST` or `SMI_AUTODISPATCH` ("interested, but the messages are
//! automatically dispatched to the window procedure"), `SMI_RESET` going
//! back to the class's; `SMIM_ALL` is every message "except for WM_QUIT if
//! lControl is SMI_AUTODISPATCH or SMI_NOINTEREST". Values from the
//! Toolkit's `<pmwin.h>` (Open Watcom's).
//!
//! Warpine's own (unverified, `doc/unverified.md`): without a hook the call
//! changes nothing and returns FALSE; the hook is passed the class name in
//! a block of Warpine's (for `WinSetMsgInterest` the window's class); a
//! message of no interest is dropped where `WinGetMsg` / `WinPeekMsg`
//! would return it, one to be auto-dispatched is sent to its window
//! procedure there and the call goes on; `WinSetClassMsgInterest` refuses
//! `SMI_RESET`, which the reference does not list for it; a window's
//! setting for the message comes before its `SMIM_ALL`, then its class's;
//! at most [`MAX_INTEREST_ENTRIES`] settings a window or class.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use super::constants::WM_QUIT;
use super::mutex_ext::MutexExt;

/// `SMIM_ALL`: every message class.
pub const SMIM_ALL: u32 = 0x0EFF;
pub const SMI_NOINTEREST: u32 = 0x0001;
pub const SMI_INTEREST: u32 = 0x0002;
pub const SMI_RESET: u32 = 0x0004;
pub const SMI_AUTODISPATCH: u32 = 0x0008;
/// The message-control hook's call contexts.
pub const MCHK_MSGINTEREST: u32 = 1;
pub const MCHK_CLASSMSGINTEREST: u32 = 2;
pub const MCHK_SYNCHRONISATION: u32 = 3;
pub const MCHK_MSGMODE: u32 = 4;

/// `WinSetMsgMode`'s modes.
const SMD_DELAYED: u32 = 1;
const SMD_IMMEDIATE: u32 = 2;
/// `WinSetSynchroMode`'s.
const SSM_SYNCHRONOUS: u32 = 1;
const SSM_ASYNCHRONOUS: u32 = 2;
const SSM_MIXED: u32 = 3;

/// Settings kept for one window or class at most (a bound on what a guest
/// can make Warpine keep; far more message classes than a program sets).
pub const MAX_INTEREST_ENTRIES: usize = 256;

/// The longest class name passed to the hook, in bytes.
const MAX_CLASS_NAME_BYTES: usize = 255;

/// The settings of one window or class: `(message class, interest)`.
type Settings = Vec<(u32, u32)>;

/// What a window or class is told: its message-class settings.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct InterestTable {
    windows: HashMap<u32, Settings>,
    classes: HashMap<String, Settings>,
}

/// What the message-control hooks were asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// The interest in a message class, and what it is to become.
    Interest(InterestTarget, u32, u32),
    /// The mode of a window class or of the queue, which changes nothing
    /// here: no message is delayed, and no queue is distributed.
    Mode,
}

/// Which settings a call changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterestTarget {
    Window(u32),
    Class(String),
}

/// Whether `msg_class` names a message class: a message number or `SMIM_ALL`.
pub fn valid_msg_class(msg_class: u32) -> bool {
    msg_class == SMIM_ALL || (msg_class != 0 && msg_class <= 0xFFFF)
}

impl InterestTable {
    /// Whether nothing is set: every message is of interest.
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty() && self.classes.is_empty()
    }

    /// Set `target`'s interest in `msg_class` to `control`; false when the
    /// control is not valid for it or the table for it is full.
    pub fn set(&mut self, target: &InterestTarget, msg_class: u32, control: u32) -> bool {
        if !valid_msg_class(msg_class) { return false; }
        let settings = match target {
            InterestTarget::Window(h) => {
                if !matches!(control, SMI_NOINTEREST | SMI_INTEREST | SMI_AUTODISPATCH | SMI_RESET) { return false; }
                self.windows.entry(*h).or_default()
            }
            InterestTarget::Class(name) => {
                if !matches!(control, SMI_NOINTEREST | SMI_INTEREST | SMI_AUTODISPATCH) { return false; }
                if !self.classes.contains_key(name) && self.classes.len() >= MAX_INTEREST_ENTRIES { return false; }
                self.classes.entry(name.clone()).or_default()
            }
        };
        // (A call that fails changes nothing.)
        if control != SMI_RESET && msg_class != SMIM_ALL && settings.len() >= MAX_INTEREST_ENTRIES
            && !settings.iter().any(|&(m, _)| m == msg_class) { return false; }
        if msg_class == SMIM_ALL {
            // All of them: what was set message by message goes.
            settings.clear();
        } else {
            settings.retain(|&(m, _)| m != msg_class);
        }
        if control != SMI_RESET {
            settings.push((msg_class, control));
        }
        if let InterestTarget::Window(h) = target && self.windows.get(h).is_some_and(Vec::is_empty) {
            self.windows.remove(h);
        }
        true
    }

    /// The interest of window `hwnd` of class `class` in message `msg`.
    pub fn interest(&self, hwnd: u32, class: &str, msg: u32) -> u32 {
        let of = |settings: Option<&Settings>| -> Option<u32> {
            let settings = settings?;
            settings.iter().find(|&&(m, _)| m == msg).map(|&(_, c)| c).or_else(|| {
                settings.iter().find(|&&(m, _)| m == SMIM_ALL).map(|&(_, c)| c)
                    // SMIM_ALL leaves WM_QUIT of interest.
                    .filter(|&c| msg != WM_QUIT || c == SMI_INTEREST)
            })
        };
        of(self.windows.get(&hwnd)).or_else(|| of(self.classes.get(class))).unwrap_or(SMI_INTEREST)
    }

    /// A destroyed window's settings go.
    pub fn forget_window(&mut self, hwnd: u32) {
        self.windows.remove(&hwnd);
    }

    /// Whether `hwnd` has settings of its own (for the destruction checks).
    pub fn has_window(&self, hwnd: u32) -> bool {
        self.windows.contains_key(&hwnd)
    }
}

impl super::Loader {
    /// `WinSetMsgInterest(hwnd, ulMsgClass, lControl)` (861) and
    /// `WinSetClassMsgInterest(hab, pszClassName, ulMsgClass, lControl)`
    /// (853): the message-control hooks of the caller's queue are asked,
    /// then the interest changes when they left `fSuccess` TRUE.
    pub(crate) fn win_set_msg_interest(&self, tid: u32, target: InterestTarget, msg_class: u32, control: u32)
        -> super::ApiResult
    {
        let (class, hwnd, context) = match &target {
            InterestTarget::Window(h) => {
                let class = self.shared.window_mgr.lock_or_recover().get_window(*h).map(|w| w.class_name.clone());
                (class.unwrap_or_default(), *h, MCHK_MSGINTEREST)
            }
            InterestTarget::Class(name) => (name.clone(), 0, MCHK_CLASSMSGINTEREST),
        };
        let valid = InterestTable::default().set(&target, msg_class, control);
        self.ask_msg_control(tid, valid, (context, hwnd, &class, msg_class, control), Asked::Interest(target, msg_class, control))
    }

    /// `WinSetMsgMode(hab, pszClassName, lControl)` (862): the hooks are
    /// asked, and their answer is the result.
    pub(crate) fn win_set_msg_mode(&self, tid: u32, class: &str, mode: u32) -> super::ApiResult {
        self.ask_msg_control(tid, matches!(mode, SMD_DELAYED | SMD_IMMEDIATE), (MCHK_MSGMODE, 0, class, 0, mode), Asked::Mode)
    }

    /// `WinSetSynchroMode(hab, lMode)` (870): the same.
    pub(crate) fn win_set_synchro_mode(&self, tid: u32, mode: u32) -> super::ApiResult {
        self.ask_msg_control(tid, matches!(mode, SSM_SYNCHRONOUS | SSM_ASYNCHRONOUS | SSM_MIXED), (MCHK_SYNCHRONISATION, 0, "", 0, mode), Asked::Mode)
    }

    /// Call the message-control hooks of the caller's queue with `(context,
    /// window, class, message class, control)`; [`Self::msg_interest_done`]
    /// does what is `asked`. FALSE without a hook.
    fn ask_msg_control(&self, tid: u32, valid: bool, (context, hwnd, class, msg_class, control): (u32, u32, &str, u32, u32), asked: Asked)
        -> super::ApiResult
    {
        use super::pm_hook::{CallChain, CallStep, ChainThen, HK_MSGCONTROL};
        use super::ApiResult;
        use super::constants::{MOCK_HAB, PMERR_INVALID_PARAMETERS, PMERR_NO_MSG_QUEUE};
        let Some(hmq) = self.shared.window_mgr.lock_or_recover().thread_queue(tid) else { return self.pm_fail(tid, PMERR_NO_MSG_QUEUE) };
        if !valid { return self.pm_fail(tid, PMERR_INVALID_PARAMETERS); }
        let procs = self.hooks_to_call(tid, hmq, HK_MSGCONTROL);
        // No hook: no effect (the PM Reference).
        if procs.is_empty() { return ApiResult::Normal(0); }
        // fSuccess (TRUE until a hook says otherwise), then the class name.
        let mut block = 1u32.to_le_bytes().to_vec();
        block.extend(class.bytes().filter(|&b| b != 0).take(MAX_CLASS_NAME_BYTES));
        block.push(0);
        let Some(buf) = self.shared.mem_mgr.lock_or_recover().alloc_kept(block.len() as u32) else {
            return ApiResult::Normal(0);
        };
        if self.guest_write_bytes(buf, &block).is_none() {
            self.shared.mem_mgr.lock_or_recover().free(buf);
            return ApiResult::Normal(0);
        }
        let steps = procs.into_iter().map(|p| {
            CallStep::hook(p, vec![MOCK_HAB, context, hwnd, buf + 4, msg_class, control, buf], true)
        }).collect();
        self.shared.window_mgr.lock_or_recover().interest_asked.insert(tid, asked);
        self.start_chain(CallChain::new(tid, steps, true, ChainThen::MsgInterest { buf }))
    }

    /// The message-control hooks returned: the interest changes when
    /// `fSuccess` (at `buf`) is still TRUE; the result is that BOOL.
    pub(crate) fn msg_interest_done(&self, tid: u32, buf: u32) -> u32 {
        let ok = self.guest_read::<u32>(buf).unwrap_or(0) != 0;
        self.shared.mem_mgr.lock_or_recover().free(buf);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let (target, msg_class, control) = match wm.interest_asked.remove(&tid) {
            Some(Asked::Interest(target, msg_class, control)) => (target, msg_class, control),
            Some(Asked::Mode) => return u32::from(ok),
            None => return 0,
        };
        if let InterestTarget::Window(h) = target && !wm.is_window(h) { return 0; }
        (ok && wm.msg_interest.set(&target, msg_class, control)) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_setting_comes_before_its_classes() {
        let mut t = InterestTable::default();
        assert!(t.is_empty());
        assert_eq!(t.interest(5, "App", 0x100), SMI_INTEREST, "everything by default");
        let class = InterestTarget::Class("App".into());
        assert!(t.set(&class, SMIM_ALL, SMI_NOINTEREST));
        assert_eq!(t.interest(5, "App", 0x100), SMI_NOINTEREST);
        assert_eq!(t.interest(5, "App", WM_QUIT), SMI_INTEREST, "SMIM_ALL leaves WM_QUIT");
        assert_eq!(t.interest(5, "Other", 0x100), SMI_INTEREST);
        let win = InterestTarget::Window(5);
        assert!(t.set(&win, 0x100, SMI_AUTODISPATCH));
        assert_eq!(t.interest(5, "App", 0x100), SMI_AUTODISPATCH);
        assert_eq!(t.interest(5, "App", 0x101), SMI_NOINTEREST, "the class's for other messages");
        assert_eq!(t.interest(6, "App", 0x100), SMI_NOINTEREST, "another window of the class");
        assert!(t.set(&win, 0x100, SMI_RESET));
        assert_eq!(t.interest(5, "App", 0x100), SMI_NOINTEREST, "back to the class's");
        assert!(!t.has_window(5), "nothing kept for the window");
        // WM_QUIT set on its own.
        assert!(t.set(&win, WM_QUIT, SMI_NOINTEREST));
        assert_eq!(t.interest(5, "App", WM_QUIT), SMI_NOINTEREST);
        // SMIM_ALL replaces the settings message by message.
        assert!(t.set(&win, SMIM_ALL, SMI_INTEREST));
        assert_eq!(t.interest(5, "App", WM_QUIT), SMI_INTEREST);
        assert_eq!(t.interest(5, "App", 0x100), SMI_INTEREST);
        t.forget_window(5);
        assert!(!t.has_window(5));
    }

    /// The calls ask the message-control hooks, and the interest changes
    /// only when they leave `fSuccess` TRUE; then `WinGetMsg` drops a
    /// message of no interest and hands back one to auto-dispatch.
    #[test]
    fn the_hooks_are_asked_and_the_queue_follows_the_interest() {
        use crate::loader::{ApiResult, Loader};
        use crate::loader::pm_hook::{CallStep, ChainEnd, HK_MSGCONTROL};
        use crate::loader::pm_msgqueue::Got;
        use crate::loader::constants::{MOCK_HAB, PM_REMOVE, WM_QUIT};
        let l = Loader::new_mock();
        let (hmq, win) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            (hmq, wm.create_window("App".into(), 1, hmq))
        };
        let target = InterestTarget::Window(win);
        assert!(matches!(l.win_set_msg_interest(0, target.clone(), 0x1001, SMI_NOINTEREST), ApiResult::Normal(0)),
                "no hook: no effect");
        assert!(l.shared.window_mgr.lock_or_recover().msg_interest.is_empty());
        assert!(l.shared.window_mgr.lock_or_recover().hooks.set(hmq, HK_MSGCONTROL, 0x7300));
        let ask = |control| {
            let ApiResult::CallChain(c) = l.win_set_msg_interest(0, target.clone(), 0x1001, control) else { panic!("a chain") };
            c
        };
        let mut c = ask(SMI_NOINTEREST);
        let CallStep::Guest { proc_addr: 0x7300, args, stop_on_true: true, .. } = c.steps.front().unwrap().clone() else { panic!() };
        let buf = args[6];
        assert_eq!(args[..6], [MOCK_HAB, MCHK_MSGINTEREST, win, buf + 4, 0x1001, SMI_NOINTEREST]);
        assert_eq!(l.guest_read::<u32>(buf), Some(1), "fSuccess starts TRUE");
        assert_eq!(l.read_guest_string(buf + 4), "App", "the window's class");
        // The hook says it could not: nothing changes.
        l.guest_write::<u32>(buf, 0).unwrap();
        c.steps.clear();
        assert!(matches!(l.finish_chain(&c), ChainEnd::Return(0)));
        assert_eq!(l.shared.window_mgr.lock_or_recover().msg_interest.interest(win, "App", 0x1001), SMI_INTEREST);
        // It agrees: no interest in 0x1001, auto-dispatch for 0x1002.
        for (msg, control) in [(0x1001, SMI_NOINTEREST), (0x1002, SMI_AUTODISPATCH)] {
            let ApiResult::CallChain(mut c) = l.win_set_msg_interest(0, target.clone(), msg, control) else { panic!() };
            c.steps.clear();
            assert!(matches!(l.finish_chain(&c), ChainEnd::Return(1)));
        }
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            for m in [0x1001, 0x1002, 0x1003] { assert!(wm.post_msg(win, m, 7, 8)); }
        }
        let got = l.next_message(0, 0, 0, 0, 0, PM_REMOVE, false, true);
        assert_eq!(got, Some(Got::AutoDispatch([win, 0x1002, 7, 8], None)), "0x1001 dropped, 0x1002 to dispatch");
        assert_eq!(l.next_message(0, 0, 0, 0, 0, PM_REMOVE, false, true), Some(Got::Message(0x1003)));
        // A peek takes out the very message it drops or hands back, and
        // leaves the rest (code review: a second take removed whatever
        // came first then, WM_QUIT too); a message for no window has no
        // interest setting.
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            for m in [0x1001, 0x1002, 0x1003] { assert!(wm.post_msg(win, m, 7, 8)); }
            wm.post_queue_msg(hmq, WM_QUIT, 0, 0);
        }
        let peek = || l.next_message(0, 0, 0, 0, 0, 0, false, true);
        assert_eq!(peek(), Some(Got::AutoDispatch([win, 0x1002, 7, 8], None)));
        assert_eq!(peek(), Some(Got::Message(0x1003)), "a peek leaves it");
        assert_eq!(peek(), Some(Got::Message(0x1003)));
        assert_eq!(l.next_message(0, 0, 0, 0, 0, PM_REMOVE, false, true), Some(Got::Message(0x1003)));
        assert_eq!(l.next_message(0, 0, 0, 0, 0, PM_REMOVE, false, true), Some(Got::Message(WM_QUIT)), "WM_QUIT kept");
        // WinWaitMsg sends an auto-dispatched message, then waits again.
        assert!(l.shared.window_mgr.lock_or_recover().post_msg(win, 0x1002, 1, 2));
        assert!(matches!(l.win_wait_msg(0, 0, 0), ApiResult::CallChain(_)), "sent, not lost");
        // What a WE program posted whole is dispatched whole (code review
        // 2026-12-17: the upper halves were lost).
        assert!(l.shared.window_mgr.lock_or_recover().post_msg(win, 0x1002, 1, 2));
        let whole = [0x1_0000_0001u64, 0xFEDC_BA98_0000_0002];
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(hmq).unwrap();
            mq.lock_or_recover().messages.back_mut().unwrap().wide = Some(whole);
        }
        assert_eq!(l.next_message(0, 0, 0, 0, 0, PM_REMOVE, false, true), Some(Got::AutoDispatch([win, 0x1002, 1, 2], Some(whole))));
        l.shared.window_mgr.lock_or_recover().get_window_mut(win).unwrap().pfn_wp = 0x7400;
        let ApiResult::CallChain(c) = l.auto_dispatch(0, [win, 0x1002, 1, 2], Some(whole), 1) else { panic!("a chain") };
        let mut want = CallStep::send_whole(0x7400, win, 0x1002, whole[0], whole[1]);
        if let CallStep::Guest { window, .. } = &mut want { *window = win; }
        assert_eq!(c.steps.front(), Some(&want));
        // A destroyed window's settings go.
        assert!(l.shared.window_mgr.lock_or_recover().destroy_window(win));
        assert!(!l.shared.window_mgr.lock_or_recover().msg_interest.has_window(win));
    }

    #[test]
    fn bad_settings_are_refused() {
        let mut t = InterestTable::default();
        assert!(!t.set(&InterestTarget::Class("App".into()), 0x100, SMI_RESET), "no SMI_RESET for a class");
        assert!(!t.set(&InterestTarget::Window(1), 0x100, 0x10), "unknown control");
        assert!(!t.set(&InterestTarget::Window(1), 0, SMI_INTEREST), "no message class");
        assert!(!t.set(&InterestTarget::Window(1), 0x1_0000, SMI_INTEREST));
        for m in 1..=MAX_INTEREST_ENTRIES as u32 {
            assert!(t.set(&InterestTarget::Window(1), m, SMI_NOINTEREST));
        }
        assert!(!t.set(&InterestTarget::Window(1), 0x9000, SMI_NOINTEREST), "full");
        assert!(t.set(&InterestTarget::Window(1), 1, SMI_INTEREST), "a setting kept may change");
    }
}
