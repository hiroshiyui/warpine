// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Journal playback (round seven P3): `HK_JOURNALPLAYBACK` within the
//! process.
//!
//! The *PM Reference*: `ULONG JournalPlaybackHook(HAB hab, BOOL fSkip,
//! PQMSG pQmsg)` "inserts messages into the system-message queue" and can
//! be set only for it (`WinSetHook` with `hmq` NULLHANDLE); "mouse and
//! keyboard input are disabled" while it is set. With `fSkip` FALSE it fills
//! in the current recorded message, the same one each call, and returns how
//! many milliseconds to wait before it is processed; with `fSkip` TRUE (and
//! `pQmsg` NULL) it moves on to the next. The `QMSG`'s time is the current
//! time before the call, for the hook to schedule from. Playback ends when
//! the program releases the hook ("Recording and Playing Back Messages").
//!
//! Here (Warpine's own, unverified, `doc/unverified.md`): the system queue
//! is the process's input queue; a thread's `WinGetMsg` that finds no
//! message plays the next one: it advances the hook past the message it
//! played last, then asks it for the current one in a `QMSG` of Warpine's;
//! a delay of 0 posts it as input (`WM_CHAR` as a key, the pointer messages
//! at the `QMSG`'s point, `WM_JOURNALNOTIFY` and `WM_MOUSEMAP` as
//! `pm_journalnotify.rs` has it, others not played) and the call reads again; a
//! longer delay waits up to [`PLAYBACK_POLL_MS`] and asks again. One thread
//! plays at a time. `WinPeekMsg` (round eight P2), which never waits, plays
//! once a call: a due message is posted and the queue read again without
//! playing; a delay returns FALSE at once. A modal dialog's loop plays as
//! `WinGetMsg` does (round nine P1, `modal_playback_chain`).

#![forbid(unsafe_code)]

use super::constants::{MOCK_HAB, WM_BUTTON1DOWN, WM_BUTTON3DBLCLK, WM_CHAR, WM_MOUSEMOVE};
use super::mutex_ext::MutexExt;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen, QMSG_BYTES, QMSG_MP1, QMSG_MP2, QMSG_MSG,
                     QMSG_PTL_X, QMSG_PTL_Y, QMSG_TIME};
use super::pm_input::InputEvent;
use super::ApiResult;

/// The longest wait before the hook is asked again.
pub const PLAYBACK_POLL_MS: u32 = 50;

/// The process's playback: whether the message last played is to be
/// skipped past, the thread playing now, and the thread whose
/// `WinPeekMsg` played already (it reads again without playing).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Playback {
    pub advance: bool,
    pub playing: Option<u32>,
    pub peek_played: Option<u32>,
}

/// `WinPeekMsg`'s ordinal (PMWIN).
pub const ORD_WIN_PEEK_MSG: u32 = 918;

/// The input event a played-back message stands for: `WM_CHAR` a key,
/// `WM_MOUSEMOVE` / `WM_BUTTONn*` a pointer message at `(x, y)`; others
/// are not played.
pub fn played_event(msg: u32, mp1: u32, mp2: u32, x: i32, y: i32) -> Option<InputEvent> {
    match msg {
        WM_CHAR => Some(InputEvent::Key { mp1, mp2 }),
        WM_MOUSEMOVE | WM_BUTTON1DOWN..=WM_BUTTON3DBLCLK => Some(InputEvent::Pointer { msg, x, y, mp2 }),
        _ => None,
    }
}

impl super::Loader {
    /// `WinGetMsg` (`ordinal`) of thread `tid` found no message: with a
    /// playback hook set, the chain that plays the next one (`None`
    /// without a hook, or while another thread plays).
    pub(crate) fn playback_chain(&self, tid: u32, ordinal: u32) -> Option<ApiResult> {
        self.playback_chain_then(tid, ordinal, None)
    }

    /// The modal loop of dialog `hwnd_dlg` (procedure `dlg_proc`, queue
    /// `hmq`) found no message: the chain that plays the next one, after
    /// which the loop goes on, as `WinGetMsg`'s does (round nine P1: a
    /// dialog's loop played nothing, so playback stalled while it ran).
    pub(crate) fn modal_playback_chain(&self, tid: u32, dlg_proc: u32, hwnd_dlg: u32, hmq: u32) -> Option<ApiResult> {
        self.playback_chain_then(tid, 0, Some([dlg_proc, hwnd_dlg, hmq]))
    }

    fn playback_chain_then(&self, tid: u32, ordinal: u32, modal: Option<[u32; 3]>) -> Option<ApiResult> {
        let (hook, advance) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.hooks.in_hook(tid) { return None; }
            let Some(hook) = wm.hooks.playback() else {
                wm.playback = Playback::default();
                wm.journalled.playback_ended();
                return None;
            };
            if wm.playback.playing.is_some_and(|t| t != tid) { return None; }
            wm.playback.playing = Some(tid);
            (hook, std::mem::take(&mut wm.playback.advance))
        };
        let buf = self.shared.mem_mgr.lock_or_recover().alloc_kept(QMSG_BYTES as u32);
        let Some(buf) = buf.filter(|&b| self.guest_write_bytes(b, &[0; QMSG_BYTES]).is_some()) else {
            if let Some(b) = buf { self.shared.mem_mgr.lock_or_recover().free(b); }
            self.shared.window_mgr.lock_or_recover().playback.playing = None;
            return None;
        };
        // best effort: the block was just written whole.
        let _ = self.guest_write::<u32>(buf + QMSG_TIME, super::stubs::ms_count());
        let mut steps = Vec::new();
        if advance { steps.push(CallStep::hook(hook, vec![MOCK_HAB, 1, 0], false)); }
        // Warpine's 32-bit QMSG: a WE program's hook fills a 64-bit copy
        // (round nine W3).
        steps.push(CallStep::hook_qmsg(hook, vec![MOCK_HAB, 0, buf], 2, false));
        Some(self.start_chain(CallChain::new(tid, steps, true, ChainThen::Playback { ordinal, buf, modal })))
    }

    /// The hook answered the peek (`delay`, the chain's last result) with
    /// the message at `buf`: posted as input when it is due, else a wait;
    /// then `WinGetMsg` reads again.
    pub(crate) fn playback_done(&self, chain: &CallChain, ordinal: u32, buf: u32, modal: Option<[u32; 3]>) -> ChainEnd {
        let field = |off: u32| self.guest_read::<u32>(buf + off).unwrap_or(0);
        let (msg, mp1, mp2) = (field(QMSG_MSG), field(QMSG_MP1), field(QMSG_MP2));
        let (x, y) = (field(QMSG_PTL_X) as i32, field(QMSG_PTL_Y) as i32);
        self.shared.mem_mgr.lock_or_recover().free(buf);
        let delay = chain.last;
        let peek = modal.is_none() && ordinal == ORD_WIN_PEEK_MSG;
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.playback.playing = None;
            if delay == 0 && wm.hooks.playback().is_some() {
                wm.playback.advance = true;
                if let Some(ev) = wm.played(msg, (mp1, mp2), x, y) { wm.post_played_input(ev); }
            }
            if peek { wm.playback.peek_played = Some(chain.tid); }
        }
        // A peek never waits: nothing due is nothing there.
        if peek && delay != 0 {
            self.shared.window_mgr.lock_or_recover().playback.peek_played = None;
            return ChainEnd::Return(0);
        }
        if delay != 0 {
            std::thread::sleep(std::time::Duration::from_millis(u64::from(delay.min(PLAYBACK_POLL_MS))));
        }
        match modal {
            Some([dlg_proc, hwnd_dlg, hmq]) => ChainEnd::ModalLoop { dlg_proc, hwnd_dlg, hmq, msg: None },
            None => ChainEnd::Rerun(ordinal),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::{WM_BUTTON1UP, WM_PAINT};

    #[test]
    fn keys_and_pointer_messages_are_played() {
        assert_eq!(played_event(WM_CHAR, 1, 2, 0, 0), Some(InputEvent::Key { mp1: 1, mp2: 2 }));
        assert_eq!(played_event(WM_BUTTON1UP, 0, 7, 10, 20), Some(InputEvent::Pointer { msg: WM_BUTTON1UP, x: 10, y: 20, mp2: 7 }));
        assert_eq!(played_event(WM_PAINT, 0, 0, 0, 0), None);
    }

    /// The chain advances past the message played last, then peeks; a due
    /// message is posted as input, and hardware input is dropped meanwhile.
    #[test]
    fn a_due_message_is_posted_and_the_next_call_advances() {
        use crate::loader::Loader;
        use crate::loader::pm_hook::HK_JOURNALPLAYBACK;
        let l = Loader::new_mock();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
        }
        assert!(l.playback_chain(0, 915).is_none(), "no hook");
        assert!(l.shared.window_mgr.lock_or_recover().hooks.set(0, HK_JOURNALPLAYBACK, 0x7400));
        // Hardware input is disabled.
        l.shared.window_mgr.lock_or_recover().post_input(InputEvent::Key { mp1: 9, mp2: 9 });
        assert_eq!(l.shared.window_mgr.lock_or_recover().pending_input(), 0);
        let Some(ApiResult::CallChain(mut c)) = l.playback_chain(0, 915) else { panic!("a chain") };
        // Round nine W3: the QMSG it fills, given to a WE hook at 64 bits.
        assert!(matches!(c.steps.back(), Some(CallStep::Guest { qmsg: Some(2), .. })), "{:?}", c.steps.back());
        let calls: Vec<Vec<u32>> = c.steps.iter().map(|s| match s {
            CallStep::Guest { proc_addr: 0x7400, args, .. } => args.clone(),
            other => panic!("{other:?}"),
        }).collect();
        let buf = calls[0][2];
        assert_eq!(calls, [vec![MOCK_HAB, 0, buf]], "a peek only, the first time");
        assert!(l.playback_chain(1, 915).is_none(), "one thread plays at a time");
        // The hook fills in a key, due now.
        for (off, v) in [(QMSG_MSG, WM_CHAR), (QMSG_MP1, 0x11), (QMSG_MP2, 0x22)] { l.guest_write::<u32>(buf + off, v).unwrap(); }
        c.steps.clear();
        c.last = 0;
        assert!(matches!(l.finish_chain(&c), ChainEnd::Rerun(915)));
        assert_eq!(l.shared.window_mgr.lock_or_recover().pending_input(), 1, "played as input");
        let Some(ApiResult::CallChain(c)) = l.playback_chain(0, 915) else { panic!() };
        let skips: Vec<u32> = c.steps.iter().map(|s| match s { CallStep::Guest { args, .. } => args[1], _ => 9 }).collect();
        assert_eq!(skips, [1, 0], "advance past it, then peek");
        // Released: no more playback, and the state is reset.
        assert!(l.shared.window_mgr.lock_or_recover().hooks.release(0, HK_JOURNALPLAYBACK, 0x7400));
        l.shared.window_mgr.lock_or_recover().playback.playing = None;
        assert!(l.playback_chain(0, 915).is_none());
        assert_eq!(l.shared.window_mgr.lock_or_recover().playback, Playback::default());
    }

    /// `WinPeekMsg` plays once a call: a due message is noted for the
    /// call made again, and a delay answers FALSE at once (round eight P2).
    #[test]
    fn a_peek_plays_once_and_never_waits() {
        use crate::loader::Loader;
        use crate::loader::pm_hook::HK_JOURNALPLAYBACK;
        let l = Loader::new_mock();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            assert!(wm.hooks.set(0, HK_JOURNALPLAYBACK, 0x7400));
        }
        let ask = |delay: u32| {
            let Some(ApiResult::CallChain(mut c)) = l.playback_chain(0, ORD_WIN_PEEK_MSG) else { panic!("a chain") };
            let buf = match c.steps.back() { Some(CallStep::Guest { args, .. }) => args[2], _ => panic!() };
            for (off, v) in [(QMSG_MSG, WM_CHAR), (QMSG_MP1, 1), (QMSG_MP2, 2)] { l.guest_write::<u32>(buf + off, v).unwrap(); }
            c.steps.clear();
            c.last = delay;
            l.finish_chain(&c)
        };
        let started = std::time::Instant::now();
        assert!(matches!(ask(5000), ChainEnd::Return(0)), "not due: FALSE");
        assert!(started.elapsed() < std::time::Duration::from_millis(PLAYBACK_POLL_MS.into()), "no wait");
        assert_eq!(l.shared.window_mgr.lock_or_recover().playback.peek_played, None);
        assert!(matches!(ask(0), ChainEnd::Rerun(ORD_WIN_PEEK_MSG)), "due: read again");
        let wm = l.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.pending_input(), 1, "played as input");
        assert_eq!(wm.playback.peek_played, Some(0), "the call made again does not play");
    }
}
