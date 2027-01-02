// SPDX-License-Identifier: GPL-3.0-or-later
//! What a journal holds besides the input (PM Programming Reference;
//! ADR-0249):
//!
//! * `WM_JOURNALNOTIFY`: `WinQueryQueueStatus` or `WinGetPhysKeyState` told
//!   the program something new: the journal-record hooks are called with
//!   it, and when a playback plays it, these calls answer the same again;
//! * `WM_MOUSEMAP`, played or given by a message-input hook: from then on a
//!   button of the mouse counts as another one.
//!
//! Warpine's own choices, where the pages are silent (unverified):
//! * the status is recorded with both its words in mp2 (the page names one);
//! * what was played holds until the playback plays another or ends; the
//!   part that says what is new since the last call is given once;
//! * a button's new number holds in this process, until a `WM_MOUSEMAP`
//!   gives the button its own number again;
//! * a number that is no button's is not taken.

use std::collections::HashMap;

use super::constants::{KEY_STATE_TOGGLED, MOCK_HAB, WM_BUTTON1DOWN, WM_BUTTON3DBLCLK};
use super::mutex_ext::MutexExt;
use super::pm_hook::{CallChain, CallStep, ChainThen, HK_JOURNALRECORD};
use super::pm_input::InputEvent;
use super::pm_journal::played_event;
use super::pm_types::WindowManager;
use super::{ApiResult, Loader};

pub const WM_JOURNALNOTIFY: u32 = 0x007C;
pub const WM_MOUSEMAP: u32 = 0x007D;
/// `WM_JOURNALNOTIFY`'s mp1: which call it is about.
pub const JRN_QUEUESTATUS: u32 = 1;
pub const JRN_PHYSKEYSTATE: u32 = 2;

/// The messages of a button, from its `DOWN` to its `DBLCLK`.
const MESSAGES_A_BUTTON: u32 = 3;
const BUTTONS: usize = 3;

/// What the two calls told last and what a playback restored, and the
/// numbers of the mouse's buttons.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Journalled {
    /// By [`told`](Journalled::told)'s key: the queue, or the scan code.
    recorded: HashMap<(u32, u32), u32>,
    restored: HashMap<(u32, u32), u32>,
    /// The number of each button counted from 0; 0 stands for its own.
    buttons: [u8; BUTTONS],
}

impl Journalled {
    /// Whether `value` is news about `what` of `command`.
    fn told(&mut self, command: u32, what: u32, value: u32) -> bool {
        self.recorded.insert((command, what), value) != Some(value)
    }

    /// A playback played `WM_JOURNALNOTIFY`.
    fn restore(&mut self, command: u32, mp2: u32) {
        match command {
            JRN_QUEUESTATUS => { self.restored.insert((command, 0), mp2); }
            JRN_PHYSKEYSTATE => { self.restored.insert((command, mp2 & 0xFFFF), mp2 >> 16); }
            _ => {}
        }
    }

    /// What a playback restored about `what`, if it did: `news` are the
    /// bits given once.
    fn restored(&mut self, command: u32, what: u32, news: u32) -> Option<u32> {
        let value = self.restored.get_mut(&(command, what))?;
        let now = *value;
        *value &= !news;
        Some(now)
    }

    /// A record hook was set or taken away: it has heard nothing yet.
    pub fn recorder_changed(&mut self) { self.recorded.clear(); }

    /// Message queue `hmq` is gone.
    pub fn forget_queue(&mut self, hmq: u32) { self.recorded.remove(&(JRN_QUEUESTATUS, hmq)); }

    /// The playback ended: the calls tell what is.
    pub fn playback_ended(&mut self) { self.restored.clear(); }

    /// `WM_MOUSEMAP`: button `physical` is button `mapped` from now on.
    fn map_button(&mut self, physical: u32, mapped: u32) {
        let number = |b: u32| usize::try_from(b).ok().filter(|b| (1..=BUTTONS).contains(b));
        if let (Some(physical), Some(mapped)) = (number(physical), number(mapped)) { self.buttons[physical - 1] = mapped as u8; }
    }

    /// Pointer event `ev` with the button's number as it was mapped.
    pub fn mapped(&self, ev: InputEvent) -> InputEvent {
        match ev {
            InputEvent::Pointer { msg: msg @ WM_BUTTON1DOWN..=WM_BUTTON3DBLCLK, x, y, mp2 } => {
                let (button, kind) = ((msg - WM_BUTTON1DOWN) / MESSAGES_A_BUTTON, (msg - WM_BUTTON1DOWN) % MESSAGES_A_BUTTON);
                let to = match self.buttons[button as usize] { 0 => button, n => u32::from(n) - 1 };
                InputEvent::Pointer { msg: WM_BUTTON1DOWN + to * MESSAGES_A_BUTTON + kind, x, y, mp2 }
            }
            other => other,
        }
    }
}

impl WindowManager {
    /// A hook played message `msg` at `(x, y)`: the input it stands for.
    /// What is no input is acted on here.
    pub(super) fn played(&mut self, msg: u32, (mp1, mp2): (u32, u32), x: i32, y: i32) -> Option<InputEvent> {
        match msg {
            // (Given by another hook it says nothing: no playback ends it.)
            WM_JOURNALNOTIFY => if self.hooks.playback().is_some() { self.journalled.restore(mp1, mp2) },
            WM_MOUSEMAP => self.journalled.map_button(mp1, mp2),
            _ => return played_event(msg, mp1, mp2, x, y),
        }
        None
    }

    /// The status of queue `hmq` for its thread: what a playback restored,
    /// else what is.
    fn told_status(&mut self, hmq: u32) -> u32 {
        let now = self.queue_status(hmq);
        self.journalled.restored(JRN_QUEUESTATUS, 0, 0xFFFF).unwrap_or(now)
    }
}

impl Loader {
    /// `WinQueryQueueStatus`.
    pub(super) fn win_query_queue_status(&self, tid: u32) -> ApiResult {
        let (hmq, status) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(tid).unwrap_or(0);
            (hmq, wm.told_status(hmq))
        };
        self.journal_notify(tid, (JRN_QUEUESTATUS, hmq, status), status)
    }

    /// `WinGetPhysKeyState` of the key with scan code `sc`.
    pub(super) fn journalled_key_state(&self, tid: u32, sc: u32) -> ApiResult {
        let state = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let now = wm.key_state.phys_key_state(sc);
            wm.journalled.restored(JRN_PHYSKEYSTATE, sc, KEY_STATE_TOGGLED).unwrap_or(now)
        };
        self.journal_notify(tid, (JRN_PHYSKEYSTATE, sc, state), sc | state << 16)
    }

    /// The call answers `value` about `what`: when that is news, the
    /// journal-record hooks hear it first, as `mp2`.
    fn journal_notify(&self, tid: u32, (command, what, value): (u32, u32, u32), mp2: u32) -> ApiResult {
        let hmq = self.shared.window_mgr.lock_or_recover().thread_queue(tid);
        let hooks = hmq.map(|q| self.hooks_to_call(tid, q, HK_JOURNALRECORD)).unwrap_or_default();
        if hooks.is_empty() || !self.shared.window_mgr.lock_or_recover().journalled.told(command, what, value) {
            return ApiResult::Normal(value);
        }
        let (x, y) = self.shared.window_mgr.lock_or_recover().key_state.pointer.get();
        let qmsg = vec![0, WM_JOURNALNOTIFY, command, mp2, super::stubs::ms_count(), x as u32, y as u32, 0];
        let steps = hooks.into_iter().map(|p| {
            let mut step = CallStep::hook_with_block(p, vec![MOCK_HAB, 0], qmsg.clone(), 1, false);
            // A WE program's hook gets a 64-bit copy.
            if let CallStep::Guest { qmsg, .. } = &mut step { *qmsg = Some(1); }
            step
        }).collect();
        self.start_chain(CallChain::new(tid, steps, true, ChainThen::Return(value)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::constants::{KEY_STATE_DOWN, WM_BUTTON1UP, WM_BUTTON2DOWN, WM_BUTTON3UP, WM_MOUSEMOVE, WM_USER};
    use super::super::pm_hook::HK_JOURNALPLAYBACK;
    use super::*;

    const TID: u32 = 1;
    const RECORDER: u32 = 0x7200;
    const SC_A: u32 = 0x1E;

    fn with_queue() -> Loader {
        let l = Loader::new_mock();
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let hmq = wm.create_mq(437);
        wm.tid_to_hmq.insert(TID, hmq);
        drop(wm);
        l
    }

    /// The call's answer, and mp1 and mp2 of what the recorder heard first.
    /// (The chain ends here: until then no hook is called again.)
    fn answer(l: &Loader, r: ApiResult) -> (u32, Option<(u32, u32)>) {
        match r {
            ApiResult::Normal(v) => (v, None),
            ApiResult::CallChain(c) => {
                let Some(CallStep::Guest { proc_addr: RECORDER, block, qmsg: Some(1), .. }) = c.steps.front() else { panic!("{:?}", c.steps) };
                assert_eq!((c.steps.len(), block[1]), (1, WM_JOURNALNOTIFY));
                let ChainThen::Return(v) = c.then else { panic!("{:?}", c.then) };
                let heard = (block[2], block[3]);
                l.finish_chain(&c);
                (v, Some(heard))
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_recorder_hears_what_the_calls_tell_anew() {
        let l = with_queue();
        let key = |down| l.shared.window_mgr.lock_or_recover().key_state.physical_key(SC_A as u8, down);
        assert_eq!(answer(&l, l.journalled_key_state(TID, SC_A)), (0, None), "no hook");
        assert!(l.shared.window_mgr.lock_or_recover().hooks.set(0, HK_JOURNALRECORD, RECORDER));
        assert_eq!(answer(&l, l.journalled_key_state(TID, SC_A)), (0, Some((JRN_PHYSKEYSTATE, SC_A))));
        assert_eq!(answer(&l, l.journalled_key_state(TID, SC_A)), (0, None), "nothing new");
        key(true);
        let pressed = KEY_STATE_DOWN | KEY_STATE_TOGGLED;
        assert_eq!(answer(&l, l.journalled_key_state(TID, SC_A)), (pressed, Some((JRN_PHYSKEYSTATE, SC_A | pressed << 16))));
        assert_eq!(answer(&l, l.win_query_queue_status(TID)), (0, Some((JRN_QUEUESTATUS, 0))));
        let wm = l.shared.window_mgr.lock_or_recover();
        assert!(wm.post_to_queue(wm.tid_to_hmq[&TID], 0, WM_USER, 0, 0));
        drop(wm);
        let (status, told) = answer(&l, l.win_query_queue_status(TID));
        assert!(status != 0 && told == Some((JRN_QUEUESTATUS, status)), "{status:x} {told:x?}");
    }

    #[test]
    fn a_playback_gives_the_calls_their_answers_again() {
        let l = with_queue();
        assert!(l.shared.window_mgr.lock_or_recover().hooks.set(0, HK_JOURNALPLAYBACK, 0x7400));
        let play = |mp1, mp2| assert_eq!(l.shared.window_mgr.lock_or_recover().played(WM_JOURNALNOTIFY, (mp1, mp2), 0, 0), None);
        let pressed = KEY_STATE_DOWN | KEY_STATE_TOGGLED;
        play(JRN_PHYSKEYSTATE, SC_A | pressed << 16);
        play(JRN_QUEUESTATUS, 0x0003_0001);
        play(77, 5);
        let asked = || (answer(&l, l.journalled_key_state(TID, SC_A)).0, answer(&l, l.win_query_queue_status(TID)).0);
        assert_eq!(asked(), (pressed, 0x0003_0001));
        assert_eq!(asked(), (KEY_STATE_DOWN, 0x0003_0000), "no more new");
        assert_eq!(answer(&l, l.journalled_key_state(TID, SC_A + 1)).0, 0, "of that key only");
        // The playback ends with its hook, whoever asks next.
        assert!(matches!(l.win_release_hook(TID, 0, HK_JOURNALPLAYBACK, 0x7400), ApiResult::Normal(1)));
        assert_eq!(asked(), (0, 0));
        play(JRN_PHYSKEYSTATE, SC_A | pressed << 16);
        assert_eq!(asked(), (0, 0), "a message-input hook's is no playback");
    }

    #[test]
    fn a_new_recorder_hears_everything_once_more() {
        let l = with_queue();
        let set = || assert!(matches!(l.win_set_hook(TID, 0, HK_JOURNALRECORD, RECORDER), ApiResult::Normal(1)));
        let asked = || answer(&l, l.win_query_queue_status(TID)).1;
        set();
        let heard = Some((JRN_QUEUESTATUS, 0));
        assert_eq!([asked(), asked()], [heard, None]);
        assert!(matches!(l.win_release_hook(TID, 0, HK_JOURNALRECORD, RECORDER), ApiResult::Normal(1)));
        set();
        assert_eq!([asked(), asked()], [heard, None], "another recording");
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let hmq = wm.tid_to_hmq[&TID];
        assert!(!wm.journalled.recorded.is_empty() && wm.destroy_mq(TID, hmq));
        assert!(wm.journalled.recorded.is_empty(), "a queue's goes with it");
    }

    #[test]
    fn a_button_counts_as_another_until_it_is_its_own_again() {
        let l = with_queue();
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let at = |msg| InputEvent::Pointer { msg, x: 1, y: 2, mp2: 3 };
        let mut map = |p, m| { assert_eq!(wm.played(WM_MOUSEMAP, (p, m), 0, 0), None); wm.journalled.clone() };
        let j = map(1, 3);
        assert_eq!([WM_BUTTON1DOWN, WM_BUTTON1UP, WM_BUTTON2DOWN, WM_BUTTON3UP, WM_MOUSEMOVE].map(|m| j.mapped(at(m))),
                   [WM_BUTTON1DOWN + 6, WM_BUTTON3UP, WM_BUTTON2DOWN, WM_BUTTON3UP, WM_MOUSEMOVE].map(at));
        assert_eq!(map(1, 4), j, "no such button");
        assert_eq!(map(0, 2), j);
        assert_eq!(map(1, 1).mapped(at(WM_BUTTON1UP)), at(WM_BUTTON1UP), "cancelled");
        map(2, 1);
        wm.post_input(at(WM_BUTTON2DOWN));
        assert!(matches!(wm.input.back().unwrap().ev, InputEvent::Pointer { msg: WM_BUTTON1DOWN, .. }), "the input's too");
    }
}
