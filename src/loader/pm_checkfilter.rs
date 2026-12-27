// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The check-message-filter hook (round fifty-one): `HK_CHECKMSGFILTER`.
//!
//! The *PM Reference*: `BOOL CheckMsgFilterHook(HAB hab, PQMSG pQmsg,
//! ULONG usFirst, ULONG usLast, ULONG fOptions)` "is called whenever
//! WinGetMsg, WinWaitMsg, or WinPeekMsg are used to filter message
//! identities", "after window handle filtering and before message
//! filtering". TRUE accepts the message, whatever the call's range, and the
//! hooks after it are not asked; when all return FALSE the range applies.
//!
//! A call that finds a message its hooks have not judged yet asks them in a
//! call chain, notes the answer here and is made again, as for every other
//! call into the program from `WinGetMsg`.
//!
//! Warpine's own (unverified, `doc/unverified.md`): a call without a range
//! (0, 0) filters no identities and asks nobody; `WM_QUIT`, which passes
//! every range, is not asked about; a message is asked about once a call,
//! an identical one behind it sharing the answer; what a hook writes into
//! the `QMSG` is not kept; `WinWaitMsg` gives `PM_NOREMOVE`.

#![forbid(unsafe_code)]

use super::constants::MOCK_HAB;
use super::mutex_ext::MutexExt;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen, HK_CHECKMSGFILTER, QMSG_WHOLE_IN_BLOCK};
use super::pm_types::OS2Message;
use super::{ApiResult, Loader};

/// The most answers kept for one call: more than a queue holds messages,
/// so a message still queued is not asked about again and again.
const MAX_ANSWERS: usize = 2 * super::pm_minmax::MAX_POSTED_MESSAGES;

/// What a message call filters by: `msgFirst`, `msgLast` and its flags.
/// Answers given for one filter do not count for another.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MsgFilter {
    pub first: u32,
    pub last: u32,
    pub fl: u32,
}

/// The answers the hooks gave a thread's message call so far.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct FilterCheck {
    filter: MsgFilter,
    /// The message the hooks are being asked about.
    asking: Option<OS2Message>,
    answers: std::collections::HashMap<OS2Message, bool>,
}

impl FilterCheck {
    pub fn new(filter: MsgFilter) -> Self {
        FilterCheck { filter, ..Default::default() }
    }

    pub fn filter(&self) -> MsgFilter { self.filter }

    /// Whether the hooks accepted `m`; `None` when they were not asked.
    pub fn answer(&self, m: &OS2Message) -> Option<bool> {
        self.answers.get(m).copied()
    }

    /// `m` goes to the hooks next.
    pub fn ask(&mut self, m: OS2Message) { self.asking = Some(m); }

    /// The hooks answered about the message asked about.
    pub fn answered(&mut self, accepted: bool) {
        if let Some(m) = self.asking.take() {
            // Those of messages long gone: what is still queued is asked about again.
            if self.answers.len() >= MAX_ANSWERS { self.answers.clear(); }
            self.answers.insert(m, accepted);
        }
    }
}

impl Loader {
    /// Whether thread `tid`'s message call with `filter` asks check-filter
    /// hooks: it names a range, and its queue `hmq` has some. The answers
    /// noted for another filter are dropped. A call whose last hook
    /// released itself while it answered still goes by the answers it has.
    pub(super) fn checks_filter(&self, tid: u32, hmq: u32, filter: MsgFilter) -> bool {
        if (filter.first, filter.last) == (0, 0) { return false; }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // What a hook does asks no hooks, and leaves its caller's answers.
        if wm.hooks.in_hook(tid) { return false; }
        if wm.hooks.procs(hmq, HK_CHECKMSGFILTER).is_empty() {
            let going_on = wm.filter_checks.get(&tid).is_some_and(|c| c.filter() == filter && !c.answers.is_empty());
            if !going_on { wm.filter_checks.remove(&tid); }
            return going_on;
        }
        let check = wm.filter_checks.entry(tid).or_default();
        if check.filter() != filter { *check = FilterCheck::new(filter); }
        true
    }

    /// The chain asking the hooks about the message `take_message` found,
    /// after which PMWIN call `ordinal` is made again.
    pub(super) fn check_filter_chain(&self, tid: u32, ordinal: u32) -> ApiResult {
        let (hmq, asked) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.thread_queue(tid).unwrap_or(0), wm.filter_checks.get(&tid).and_then(|c| c.asking.clone().map(|m| (c.filter(), m))))
        };
        let (mut steps, mut whole) = (Vec::new(), None);
        if let Some((f, m)) = asked {
            let time = if m.time == 0 { super::stubs::ms_count() } else { m.time };
            let qmsg = vec![m.hwnd, m.msg, m.mp1, m.mp2, time, m.x as u32, m.y as u32, 0];
            steps = self.hooks_to_call(tid, hmq, HK_CHECKMSGFILTER).into_iter().map(|p| {
                let mut step = CallStep::hook_with_block(p, vec![MOCK_HAB, 0, f.first, f.last, f.fl], qmsg.clone(), 1, true);
                // A WE program's hook gets a 64-bit copy, the parameters whole.
                if let CallStep::Guest { qmsg, .. } = &mut step { *qmsg = Some(1); }
                step
            }).collect();
            whole = m.wide.map(|w| (QMSG_WHOLE_IN_BLOCK, w));
        }
        let mut chain = CallChain::new(tid, steps, true, ChainThen::FilterChecked { ordinal });
        chain.qmsg_whole = whole;
        self.start_chain(chain)
    }

    /// The hooks answered ([`ChainThen::FilterChecked`]): noted, and the
    /// call made again.
    pub(super) fn filter_checked(&self, tid: u32, accepted: bool, ordinal: u32) -> ChainEnd {
        if let Some(c) = self.shared.window_mgr.lock_or_recover().filter_checks.get_mut(&tid) { c.answered(accepted); }
        ChainEnd::Rerun(ordinal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::{PM_REMOVE, WM_QUIT};
    use crate::loader::pm_msgqueue::Got;

    const HOOK: u32 = 0x7400;
    const GET: u32 = 915;

    fn queue() -> (Loader, u32) {
        let l = Loader::new_mock();
        let hmq = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            assert!(wm.hooks.set(hmq, HK_CHECKMSGFILTER, HOOK));
            hmq
        };
        (l, hmq)
    }

    fn post(l: &Loader, hmq: u32, msg: u32, mp1: u32) {
        l.shared.window_mgr.lock_or_recover().post_to_queue(hmq, 0, msg, mp1, 0);
    }

    fn get(l: &Loader, first: u32, last: u32) -> Option<Got> {
        l.next_message(0, 0, 0, first, last, PM_REMOVE, false, true)
    }

    /// Answer the hook's question: its arguments and the message's number
    /// and mp1.
    fn answer(l: &Loader, accept: bool) -> (Vec<u32>, [u32; 2]) {
        let ApiResult::CallChain(mut c) = l.check_filter_chain(0, GET) else { panic!("a chain") };
        let Some(CallStep::Guest { proc_addr: HOOK, args, block, block_arg: 1, stop_on_true: true, qmsg: Some(1), .. }) = c.steps.pop_front()
            else { panic!("{c:?}") };
        c.returned(accept as u32, true);
        assert_eq!(l.finish_chain(&c), ChainEnd::Rerun(GET));
        (args, [block[1], block[2]])
    }

    #[test]
    fn an_accepted_message_passes_whatever_the_range() {
        let (l, hmq) = queue();
        post(&l, hmq, 0x1001, 5);
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::CheckFilter));
        assert_eq!(answer(&l, true), (vec![MOCK_HAB, 0, 0x1100, 0x1200, PM_REMOVE], [0x1001, 5]));
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::Message(0x1001)));
        assert!(l.shared.window_mgr.lock_or_recover().filter_checks.is_empty(), "the call's answers go with it");
    }

    #[test]
    fn a_hook_that_releases_itself_is_still_heard_and_leaves_nothing() {
        let (l, hmq) = queue();
        post(&l, hmq, 0x1001, 5);
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::CheckFilter));
        let ApiResult::CallChain(mut c) = l.check_filter_chain(0, GET) else { panic!("a chain") };
        c.steps.clear();
        assert!(l.shared.window_mgr.lock_or_recover().hooks.release(hmq, HK_CHECKMSGFILTER, HOOK));
        c.returned(1, true);
        l.finish_chain(&c);
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::Message(0x1001)), "accepted");
        assert!(l.shared.window_mgr.lock_or_recover().filter_checks.is_empty());
    }

    #[test]
    fn a_message_no_hook_accepts_is_filtered_by_the_range() {
        let (l, hmq) = queue();
        post(&l, hmq, 0x1001, 1);
        post(&l, hmq, 0x1150, 2);
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::CheckFilter));
        assert_eq!(answer(&l, false).1, [0x1001, 1]);
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::CheckFilter), "the next message is asked about");
        assert_eq!(answer(&l, false).1, [0x1150, 2]);
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::Message(0x1150)), "in the range");
        assert_eq!(get(&l, 0, 0), Some(Got::Message(0x1001)), "left in the queue; no range, nobody asked");
    }

    #[test]
    fn a_peek_finds_nothing_once_every_message_was_refused() {
        let (l, hmq) = queue();
        post(&l, hmq, 0x1001, 1);
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::CheckFilter));
        answer(&l, false);
        assert_eq!(get(&l, 0x1100, 0x1200), None);
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::CheckFilter), "a new call asks again");
        // Another filter starts afresh too.
        answer(&l, false);
        assert_eq!(get(&l, 0x1100, 0x1201), Some(Got::CheckFilter));
    }

    #[test]
    fn wm_quit_and_a_call_inside_a_hook_ask_nobody() {
        let (l, hmq) = queue();
        post(&l, hmq, WM_QUIT, 0);
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::Message(WM_QUIT)));
        post(&l, hmq, 0x1001, 1);
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::CheckFilter));
        // The hook peeks for itself: no hook is called, and the question
        // it is answering stays.
        let ApiResult::CallChain(mut c) = l.check_filter_chain(0, GET) else { panic!("a chain") };
        assert_eq!(get(&l, 0x1100, 0x1200), None);
        c.steps.clear();
        c.stopped = true;
        assert_eq!(l.finish_chain(&c), ChainEnd::Rerun(GET));
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::Message(0x1001)));
    }

    /// A refused message does not become the last one read
    /// (`WinQueryMsgTime`).
    #[test]
    fn asking_about_a_message_does_not_read_it() {
        let (l, hmq) = queue();
        post(&l, hmq, 0x1001, 1);
        let last = || {
            let mq = l.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
            mq.lock_or_recover().last_msg_time
        };
        let before = last();
        std::thread::sleep(std::time::Duration::from_millis(3));
        assert_eq!(get(&l, 0x1100, 0x1200), Some(Got::CheckFilter));
        answer(&l, false);
        assert_eq!(get(&l, 0x1100, 0x1200), None);
        assert_eq!(last(), before);
    }

    #[test]
    fn the_answers_kept_are_bounded() {
        let mut c = FilterCheck::new(MsgFilter { first: 1, last: 2, fl: 0 });
        let m = |mp1| OS2Message { hwnd: 0, msg: 9, mp1, mp2: 0, time: 0, x: 0, y: 0, wide: None };
        for i in 0..=MAX_ANSWERS as u32 { c.ask(m(i)); c.answered(i % 2 == 0); }
        let last = MAX_ANSWERS as u32;
        assert_eq!((c.answers.len(), c.answer(&m(0)), c.answer(&m(last))), (1, None, Some(last.is_multiple_of(2))), "started anew at the bound");
        c.answered(true);
        assert_eq!(c.answers.len(), 1, "nothing was asked");
    }
}
