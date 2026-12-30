// SPDX-License-Identifier: GPL-3.0-or-later
//! Message queues and reading them: `WinCreateMsgQueue`,
//! `WinDestroyMsgQueue`, `WinGetMsg` and `WinPeekMsg`, with what a reading
//! call may find besides a message (a message sent by another program, a
//! hit test to ask for, a message to dispatch by interest, a filter hook).
//! Posting, sending and dispatching are in `pm_message.rs`.

use std::sync::Arc;

use log::debug;

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_hook::HMQ_CURRENT;
use super::pm_remote::{AfterSent, SentMessage};
use super::ApiResult;

/// Which messages WinGetMsg and WinPeekMsg take: those of window `hwnd` or
/// one of its descendants (0: any), from `first` to `last` ([`msg_in_range`]).
pub(super) struct MsgFilter {
    pub(super) hwnd: u32,
    pub(super) first: u32,
    pub(super) last: u32,
}

/// What [`super::Loader::take_message`] found: as [`Got`], with the
/// message itself.
#[derive(Debug, Clone)]
pub(super) enum Taken {
    Message(super::pm_types::OS2Message),
    Sent(SentMessage),
    HitTest(super::pm_input::HitAsk),
    /// As [`Got::AutoDispatch`]: taken out of the queue, to be sent.
    AutoDispatch([u32; 4], Option<[u64; 2]>),
    /// As [`Got::LookAgain`].
    LookAgain,
    /// As [`Got::CheckFilter`].
    CheckFilter,
}

/// What [`super::Loader::next_message`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Got {
    /// A message, written to the `QMSG`: its number.
    Message(u32),
    /// A message another program sent, for the thread to run first.
    Sent(SentMessage),
    /// The pointer event at the head of the input queue waits for its
    /// window's `WM_HITTEST` answer: the thread asks, then reads again.
    HitTest(super::pm_input::HitAsk),
    /// A message to be dispatched to its window procedure at once
    /// (`SMI_AUTODISPATCH`, `pm_interest.rs`): `[hwnd, msg, mp1, mp2]`,
    /// taken from the queue; the thread sends it, then reads again.
    AutoDispatch([u32; 4], Option<[u64; 2]>),
    /// `WinCheckInput` asks a waiting `WinGetMsg` to ask its message-input
    /// hooks again: the call is made again.
    LookAgain,
    /// A message the check-filter hooks are to be asked about
    /// (`pm_checkfilter.rs`), left in the queue: the thread asks, then
    /// reads again.
    CheckFilter,
}

/// Whether queued message `m` is `read`, the copy a peek returned: the
/// same but for the time and position a message without them is stamped
/// with as it is read (`note_read`).
fn same_queued(m: &super::pm_types::OS2Message, read: &super::pm_types::OS2Message) -> bool {
    (m.hwnd, m.msg, m.mp1, m.mp2, m.wide) == (read.hwnd, read.msg, read.mp1, read.mp2, read.wide)
        && (m.time == 0 || (m.time, m.x, m.y) == (read.time, read.x, read.y))
}

/// Whether message `msg` passes the `msgFirst` / `msgLast` filter of
/// WinGetMsg / WinPeekMsg: both 0 = every message; `first <= last` = that
/// range; `first > last` = every message except those strictly between
/// `last` and `first` (TODO(unverified): the exact bounds of the exclusion).
fn msg_in_range(msg: u32, first: u32, last: u32) -> bool {
    match (first, last) {
        (0, 0) => true,
        (f, l) if f <= l => (f..=l).contains(&msg),
        (f, l) => msg <= l || msg >= f,
    }
}

/// PMWIN ordinal of `WinDestroyMsgQueue`.
const ORD_WIN_DESTROY_MSG_QUEUE: u32 = 726;

impl super::Loader {
    /// WinCreateMsgQueue: the calling thread's message queue.
    pub(super) fn win_create_msg_queue(&self, vcpu_id: u32) -> ApiResult {
        debug!("  [VCPU {}] WinCreateMsgQueue called.", vcpu_id);
        // The user's saved pointer settings, read before the window
        // manager's lock (ADR-0191 rule 5), for the program's first
        // queue; a value the program set itself stays.
        let saved = self.saved_pointer_values();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if wm.tid_to_hmq.is_empty() {
            for (index, value) in saved { wm.sys_values.entry(index).or_insert(value); }
        }
        // One queue per thread: a second one fails with NULLHANDLE.
        if wm.thread_queue(vcpu_id).is_some() {
            return self.pm_fail(vcpu_id, PMERR_MSG_QUEUE_ALREADY_EXISTS);
        }
        // The queue codepage starts as the process codepage.
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let hmq = wm.create_mq(cp);
        wm.tid_to_hmq.insert(vcpu_id, hmq);
        ApiResult::Normal(hmq)
    }

    /// WinDestroyMsgQueue: only the thread that created the queue may destroy
    /// it (else FALSE, PMERR_INVALID_HMQ).
    pub(super) fn win_destroy_msg_queue(&self, vcpu_id: u32, hmq: u32) -> ApiResult {
        debug!("  [VCPU {}] WinDestroyMsgQueue hmq={}", vcpu_id, hmq);
        if let Some(r) = self.clip_queue_leaves(vcpu_id, hmq, ORD_WIN_DESTROY_MSG_QUEUE) { return r; }
        let (destroyed, refused) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let refused = if wm.thread_queue(vcpu_id) == Some(hmq) { wm.drain_sent(hmq) } else { Vec::new() };
            (wm.destroy_mq(vcpu_id, hmq), refused)
        };
        // Messages other programs sent to it will not run.
        self.refuse_sent(refused);
        if !destroyed { return self.pm_fail(vcpu_id, PMERR_INVALID_HMQ); }
        ApiResult::Normal(1)
    }

    /// WinQueryQueueInfo(HMQ hmq, PMQINFO pmqi, ULONG cbCopy) -> BOOL: the
    /// first `cb` bytes of the MQINFO of a queue of this program.
    /// `cmsgs` is what a queue holds here at most, since
    /// WinCreateMsgQueue's size counts for nothing.
    pub(super) fn win_query_queue_info(&self, tid: u32, hmq: u32, out: GuestPtr, cb: u32) -> ApiResult {
        let owner = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let hmq = if hmq == HMQ_CURRENT { wm.thread_queue(tid).ok_or(PMERR_NO_MSG_QUEUE) } else { Ok(hmq) };
            hmq.and_then(|hmq| wm.queue_thread(hmq).ok_or(PMERR_INVALID_HMQ))
        };
        let owner = match owner {
            Ok(owner) => owner,
            Err(e) => return self.pm_fail(tid, e),
        };
        // Four ULONGs and a pointer, reserved.
        let pointer = if self.is_we() { size_of::<u64>() } else { size_of::<u32>() };
        let size = 4 * size_of::<u32>() + pointer;
        let words = [size as u32, self.shared.process_id(), super::threads::tid_of_vcpu(owner), super::pm_minmax::MAX_POSTED_MESSAGES as u32];
        let mut info: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        info.resize(size, 0);
        info.truncate(cb as usize);
        if out.is_null() || self.write_bytes_at(out, &info).is_none() { return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE); }
        ApiResult::Normal(1)
    }

    /// WinCancelShutdown(HMQ hmq, BOOL fCancelAlways) -> BOOL: the WM_QUIT
    /// messages waiting in the calling thread's queue go. Nothing else is
    /// to be kept for `fCancelAlways`: the end of a session sends none here
    /// (it closes the windows, `CloseWindows`).
    pub(super) fn win_cancel_shutdown(&self, tid: u32, hmq: u32) -> ApiResult {
        let mq = {
            let wm = self.shared.window_mgr.lock_or_recover();
            match wm.thread_queue(tid) {
                None if hmq == HMQ_CURRENT => Err(PMERR_NO_MSG_QUEUE),
                Some(own) if hmq == HMQ_CURRENT || hmq == own => wm.get_mq(own).ok_or(PMERR_INVALID_HMQ),
                _ => Err(PMERR_INVALID_HMQ),
            }
        };
        match mq {
            Ok(mq) => {
                mq.lock_or_recover().messages.retain(|m| m.msg != WM_QUIT);
                ApiResult::Normal(1)
            }
            Err(e) => self.pm_fail(tid, e),
        }
    }

    /// WinGetMsg: wait for a message; FALSE when it is WM_QUIT.
    pub(super) fn win_get_msg(&self, vcpu_id: u32, ordinal: u32, pqmsg: u32, filter: MsgFilter) -> ApiResult {
        if !self.has_msg_queue(vcpu_id) { return self.pm_fail(vcpu_id, PMERR_NO_MSG_QUEUE); }
        // A filter that is no window: FALSE, PMERR_INVALID_HWND.
        // check only: a filter; the queue is read later, its windows
        // looked up as each message is taken.
        if !self.pm_check_hwnd(vcpu_id, filter.hwnd, true) { return ApiResult::Normal(0); }
        // Checked before a message is taken, which an unwritable
        // QMSG would lose (ADR-0193 rule 6).
        if !self.qmsg_out_ok(pqmsg) { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS); }
        // The input hooks (pm_hook.rs) see the message before it is
        // returned and accelerators are translated.
        let hooks = self.input_hooks(vcpu_id, pqmsg);
        let recorders = self.journal_record_hooks(vcpu_id, pqmsg);
        // A journal-playback hook plays the next input when nothing
        // is there to read (pm_journal.rs).
        let playing = self.shared.window_mgr.lock_or_recover().hooks.playback().is_some();
        // A message-input hook is asked for simulated input then too
        // (pm_msginput.rs); once it has no more, the call waits.
        let simulating = self.asks_message_input(vcpu_id, filter.first, filter.last);
        let found = self.next_message(vcpu_id, pqmsg, filter.hwnd, filter.first,
                                      filter.last, PM_REMOVE, !playing && !simulating, hooks.is_empty() && recorders.is_empty());
        if found.is_none() && simulating { return self.message_input_chain(vcpu_id, ordinal); }
        if found.is_none() && playing && super::pm_hook::filter_admits_input(filter.first, filter.last)
            && let Some(chain) = self.playback_chain(vcpu_id, ordinal) {
            return chain;
        }
        if found.is_none() && playing {
            // Another thread plays: wait a moment and read again.
            std::thread::sleep(std::time::Duration::from_millis(u64::from(super::pm_journal::PLAYBACK_POLL_MS)));
            return self.start_chain(super::pm_hook::CallChain::new(vcpu_id, Vec::new(), false,
                super::pm_hook::ChainThen::Again { ordinal }));
        }
        // The journal-record hooks see an input message as it is
        // taken (pm_hook.rs).
        let recorders = if matches!(found, Some(Got::Message(m)) if super::pm_hook::is_input_msg(m)) && !self.read_no_record(vcpu_id) { recorders } else { Vec::new() };
        match found {
            // A message from another program runs first (pm_remote.rs).
            Some(Got::Sent(s)) => self.run_sent(vcpu_id, s, AfterSent::Rerun(ordinal)),
            Some(Got::AutoDispatch(m, wide)) => self.auto_dispatch(vcpu_id, m, wide, ordinal),
            Some(Got::HitTest(a)) => self.hit_test_chain(vcpu_id, a, AfterSent::Rerun(ordinal)),
            Some(Got::CheckFilter) => self.check_filter_chain(vcpu_id, ordinal),
            Some(Got::LookAgain) => self.start_chain(super::pm_hook::CallChain::new(vcpu_id, Vec::new(), false,
                super::pm_hook::ChainThen::Again { ordinal })),
            Some(_) if !hooks.is_empty() || !recorders.is_empty() =>
                self.input_hook_chain(vcpu_id, recorders, hooks, ordinal, pqmsg, PM_REMOVE, false),
            Some(Got::Message(WM_CHAR)) if let Some(r) = self.accelerator_chain(vcpu_id, pqmsg, false) => r,
            Some(Got::Message(msg)) => ApiResult::Normal((msg != WM_QUIT) as u32),
            None => ApiResult::Normal(0),
        }
    }

    /// WinPeekMsg: TRUE when a message is there, removed with PM_REMOVE; never
    /// waits.
    pub(super) fn win_peek_msg(&self, vcpu_id: u32, ordinal: u32, pqmsg: u32, filter: MsgFilter, fl: u32) -> ApiResult {
        if !self.has_msg_queue(vcpu_id) { return self.pm_fail(vcpu_id, PMERR_NO_MSG_QUEUE); }
        // check only: a filter; the queue is read later, its windows
        // looked up as each message is taken.
        if !self.pm_check_hwnd(vcpu_id, filter.hwnd, true) { return ApiResult::Normal(0); }
        // fl is PM_REMOVE or PM_NOREMOVE; other bits are invalid.
        if fl & !PM_REMOVE != 0 { return self.pm_fail(vcpu_id, PMERR_INVALID_FLAG); }
        if !self.qmsg_out_ok(pqmsg) { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS); }
        let hooks = self.input_hooks(vcpu_id, pqmsg);
        let recorders = if fl & PM_REMOVE != 0 { self.journal_record_hooks(vcpu_id, pqmsg) } else { Vec::new() };
        let simulating = self.asks_message_input(vcpu_id, filter.first, filter.last);
        let found = self.next_message(vcpu_id, pqmsg, filter.hwnd, filter.first,
                                      filter.last, fl, false, hooks.is_empty() && recorders.is_empty());
        if found.is_none() && simulating { return self.message_input_chain(vcpu_id, ordinal); }
        // A journal-playback hook plays once a call (pm_journal.rs):
        // not again when this call is the one made after it.
        let played = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let mine = wm.playback.peek_played == Some(vcpu_id);
            if mine { wm.playback.peek_played = None; }
            mine
        };
        if found.is_none() && !played && super::pm_hook::filter_admits_input(filter.first, filter.last)
            && let Some(chain) = self.playback_chain(vcpu_id, ordinal) {
            return chain;
        }
        let recorders = if matches!(found, Some(Got::Message(m)) if super::pm_hook::is_input_msg(m)) && !self.read_no_record(vcpu_id) { recorders } else { Vec::new() };
        if let Some(Got::Sent(s)) = found {
            return self.run_sent(vcpu_id, s, AfterSent::Rerun(ordinal));
        }
        if let Some(Got::HitTest(a)) = found {
            return self.hit_test_chain(vcpu_id, a, AfterSent::Rerun(ordinal));
        }
        if let Some(Got::AutoDispatch(m, wide)) = found {
            return self.auto_dispatch(vcpu_id, m, wide, ordinal);
        }
        if matches!(found, Some(Got::CheckFilter)) { return self.check_filter_chain(vcpu_id, ordinal); }
        if found.is_some() && (!hooks.is_empty() || !recorders.is_empty()) {
            return self.input_hook_chain(vcpu_id, recorders, hooks, ordinal, pqmsg, fl, true);
        }
        if fl & PM_REMOVE != 0 && matches!(found, Some(Got::Message(WM_CHAR)))
            && let Some(r) = self.accelerator_chain(vcpu_id, pqmsg, true) {
            return r;
        }
        ApiResult::Normal(found.is_some() as u32)
    }

    /// Whether `pqmsg` may take the QMSG a message call writes, checked before a message is taken from the queue.
    pub(super) fn qmsg_out_ok(&self, pqmsg: u32) -> bool {
        pqmsg != 0 && self.guest_output_ok(pqmsg, super::pm_hook::QMSG_BYTES)
    }

    /// WinGetMsg / WinPeekMsg: take the first message of the calling
    /// thread's queue that passes the filters (`hwnd_filter`: that window or
    /// one of its descendants, 0 = any; `first`..`last`: a message range, see
    /// [`msg_in_range`]), write it to `pqmsg` as a QMSG with any accelerator
    /// keystroke translated, and return its message number. The message is
    /// left in the queue unless `fl` is `PM_REMOVE`. With `wait`, block
    /// until one arrives; `None` when there is none (or on shutdown). A
    /// message another program sent to the thread's queue comes first, as
    /// [`Got::Sent`], for the caller to run (`pm_remote.rs`).
    /// Without `translate` the message is written as it was queued (the
    /// input hooks see it first and the accelerator is translated after
    /// them, `pm_hook.rs`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn next_message(&self, vcpu_id: u32, pqmsg: u32, hwnd_filter: u32, first: u32, last: u32,
                    fl: u32, wait: bool, translate: bool) -> Option<Got> {
        let taken = self.take_message(vcpu_id, hwnd_filter, first, last, fl, wait, translate, true, pqmsg != 0 && fl & PM_REMOVE != 0)?;
        Some(match taken {
            Taken::Message(msg) => {
                if pqmsg != 0 {
                    // hwnd, msg, mp1, mp2, time, ptl (two LONGs), reserved;
                    // the callers checked the QMSG (`qmsg_out_ok`).
                    let q: Vec<u8> = [msg.hwnd, msg.msg, msg.mp1, msg.mp2, msg.time, msg.x as u32, msg.y as u32, 0]
                        .iter().flat_map(|v| v.to_le_bytes()).collect();
                    self.write_out_bytes(pqmsg, &q);
                    // Whole for the WE program that posted them (ADR-0188
                    // addendum 2): the call boundary writes its 64-bit QMSG.
                    if let Some(wide) = msg.wide { super::we_exec::note_qmsg_mparams(wide); }
                }
                Got::Message(msg.msg)
            }
            Taken::Sent(s) => Got::Sent(s),
            Taken::HitTest(a) => Got::HitTest(a),
            Taken::AutoDispatch(m, wide) => Got::AutoDispatch(m, wide),
            Taken::CheckFilter => Got::CheckFilter,
            Taken::LookAgain => Got::LookAgain,
        })
    }

    /// [`Self::next_message`]'s work: the message itself rather than a
    /// `QMSG` in guest memory (`WinTrackRect`'s loop reads its input so).
    /// With `check` a message in a range is put to the check-filter hooks
    /// first (`WinGetMsg`, `WinPeekMsg`, `WinWaitMsg`; `pm_checkfilter.rs`).
    /// `asks`: the caller goes on with `accelerator_chain`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn take_message(&self, vcpu_id: u32, hwnd_filter: u32, first: u32, last: u32,
                    fl: u32, wait: bool, translate: bool, check: bool, asks: bool) -> Option<Taken> {
        let (hmq, mq_arc) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq.get(&vcpu_id).copied().unwrap_or(0);
            wm.place_unplaced(vcpu_id, hmq);
            (hmq, wm.get_mq(hmq)?)
        };
        let (cond, wait_lock) = {
            let mq = mq_arc.lock_or_recover();
            (Arc::clone(&mq.cond), Arc::clone(&mq.lock))
        };
        let _reading = super::pm_answering::Reading::of(&mq_arc);
        let remove = fl & PM_REMOVE != 0;
        let checking = check && self.checks_filter(vcpu_id, hmq, super::pm_checkfilter::MsgFilter { first, last, fl });
        // The answers are this call's: they go with what it returns.
        let done = || if checking { self.shared.window_mgr.lock_or_recover().filter_checks.remove(&vcpu_id); };
        loop {
            if self.stop_or_restart() { return None; }
            if let Some(s) = self.take_sent(hmq) {
                return Some(Taken::Sent(s));
            }
            if checking && self.ask_about_next(vcpu_id, hmq, hwnd_filter) { return Some(Taken::CheckFilter); }
            // Window-manager lock before the queue lock, as everywhere else.
            let found = self.shared.window_mgr.lock_or_recover().next_queued(hmq, remove, |wm, m| {
                // WM_QUIT passes every filter, so a filtered loop still ends.
                m.msg == WM_QUIT || ((hwnd_filter == 0 || wm.is_same_or_descendant(m.hwnd, hwnd_filter))
                    && if checking {
                        // One that came since is asked about next time round.
                        wm.filter_checks.get(&vcpu_id).and_then(|c| c.answer(m)).is_some_and(|yes| yes || msg_in_range(m.msg, first, last))
                    } else { msg_in_range(m.msg, first, last) })
            });
            if let Some(raw) = found {
                // Keystrokes that are accelerators arrive as the command
                // they stand for.
                let mut msg = raw.clone();
                // (Not one a window of the program is to be asked about
                // first: `accelerator_chain`, by the call.)
                if translate && !(asks && self.asks_for_accelerator(&msg)) { self.translate_queued_accelerator(&mut msg); }
                // Message interest (pm_interest.rs): a message of no
                // interest is dropped, one to be auto-dispatched handed back
                // to send. A peek takes out the very message it found (code
                // review: a second take could remove another, a sent one or
                // WM_QUIT); one the queue cannot give up so (made as it is
                // read) is returned as of interest.
                use super::pm_interest::{SMI_AUTODISPATCH, SMI_NOINTEREST};
                let interest = self.message_interest(&msg);
                if matches!(interest, SMI_NOINTEREST | SMI_AUTODISPATCH)
                    && (remove || self.shared.window_mgr.lock_or_recover().next_queued(hmq, true, |_, m| same_queued(m, &raw)).is_some()) {
                    if interest == SMI_AUTODISPATCH {
                        return Some(Taken::AutoDispatch([msg.hwnd, msg.msg, msg.mp1, msg.mp2], msg.wide));
                    }
                    continue;
                }
                done();
                return Some(Taken::Message(msg));
            }
            // A pointer event waits for its window's WM_HITTEST answer.
            if let Some(a) = self.shared.window_mgr.lock_or_recover().take_hit_ask(hmq) {
                return Some(Taken::HitTest(a));
            }
            // Input became messages sent to a window (im32.rs), or another
            // program's came: before a wait, or a peek's empty answer.
            if self.shared.window_mgr.lock_or_recover().has_sent(hmq) { continue; }
            // A click read here that no message came of moved the focus.
            if self.defer_owed_of(vcpu_id) { continue; }
            if !wait { done(); return None; }
            if asks && self.shared.window_mgr.lock_or_recover().takes_look(vcpu_id) { return Some(Taken::LookAgain); }
            // Block on the queue's condvar instead of spinning.
            let guard = wait_lock.lock_or_recover();
            // One sent since the look above took this lock to wake the
            // thread: seen here, or it wakes the wait.
            if !mq_arc.lock_or_recover().sent.is_empty() { continue; }
            drop(cond.wait_timeout(guard, std::time::Duration::from_millis(100)).unwrap_or_else(std::sync::PoisonError::into_inner));
        }
    }

    /// Note the first message of queue `hmq` that passes the window filter
    /// and thread `tid`'s check-filter hooks have not judged, for them to
    /// be asked about; whether there is one. A message they or the range
    /// let through before it is read first.
    fn ask_about_next(&self, tid: u32, hmq: u32, hwnd_filter: u32) -> bool {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(f) = wm.filter_checks.get(&tid).map(|c| c.filter()) else { return false };
        let next = wm.peek_queued(hmq, |wm, m| {
            m.msg == WM_QUIT || ((hwnd_filter == 0 || wm.is_same_or_descendant(m.hwnd, hwnd_filter))
                && wm.filter_checks.get(&tid).and_then(|c| c.answer(m)).is_none_or(|yes| yes || msg_in_range(m.msg, f.first, f.last)))
        });
        let Some(m) = next.filter(|m| m.msg != WM_QUIT) else { return false };
        let Some(c) = wm.filter_checks.get_mut(&tid) else { return false };
        if c.answer(&m).is_some() { return false; }
        c.ask(m);
        true
    }

    /// The interest `msg`'s window, or its class, set for it
    /// (`pm_interest.rs`); `SMI_INTEREST` when none is set, and for a
    /// message for no window (a class named "" cannot take its WM_QUIT).
    pub(super) fn message_interest(&self, msg: &super::pm_types::OS2Message) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        if wm.msg_interest.is_empty() || msg.hwnd == 0 { return super::pm_interest::SMI_INTEREST; }
        let class = wm.get_window(msg.hwnd).map_or("", |w| w.class_name.as_str());
        wm.msg_interest.interest(msg.hwnd, class, msg.msg)
    }

    /// Send an auto-dispatched message `[hwnd, msg, mp1, mp2]` to its
    /// window procedure (the built-in handling for a window without one),
    /// then run API `ordinal` again (`SMI_AUTODISPATCH`, pm_interest.rs).
    /// `wide`: a WE program's parameters past 32 bits, whole for its own
    /// procedure (code review 2026-12-17).
    pub(super) fn auto_dispatch(&self, tid: u32, m: [u32; 4], wide: Option<[u64; 2]>, ordinal: u32) -> ApiResult {
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        let [hwnd, msg, mp1, mp2] = m;
        let pfn = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or(0, |w| w.pfn_wp);
        let mut step = match wide {
            Some([w1, w2]) if pfn != 0 => CallStep::send_whole(pfn, hwnd, msg, w1, w2),
            // A built-in control: a pointer lowered, as WinSendMsg does;
            // one into the reservation area has no 32-bit address and
            // goes whole beside, for the control to read where it is
            // (round thirty-four).
            Some([w1, w2]) => {
                // So does a value the control keeps for the program
                // (ADR-0214).
                let far = self.far_mparams(w1, w2) || self.value_mparams(hwnd, msg, w1, w2) != 0;
                let low = |w: u64, half: u32| self.builtin_mparam(w)
                    .unwrap_or(if self.ext_offset(w).is_some() { super::guest_ptr::NO_MEMORY } else { half });
                CallStep::send_builtin(hwnd, msg, (w1, w2), (low(w1, mp1), low(w2, mp2)), far)
            }
            None => CallStep::send(pfn, hwnd, msg, mp1, mp2),
        };
        if let CallStep::Guest { window, .. } = &mut step { *window = hwnd; }
        self.start_chain(CallChain::new(tid, vec![step], false, ChainThen::Again { ordinal }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_win::tests::{ORD_WIN_CREATE_MSG_QUEUE, ORD_WIN_GET_MSG, ORD_WIN_PEEK_MSG, call_pmwin,
        call_pmwin_on, f3_press, read_qmsg, window_with_entry};
    use super::super::mutex_ext::MutexExt;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::Loader;

    /// `WinGetMsg`; the windows asked `WM_TRANSLATEACCEL` answer `answers`.
    fn get_msg(loader: &Loader, pqmsg: u32, answers: &[u32]) -> u32 {
        use super::super::pm_hook::ChainEnd;
        use super::super::pm_win::tests::call_pmwin_raw;
        match call_pmwin_raw(loader, ORD_WIN_GET_MSG, &[0, pqmsg, 0, 0, 0]) {
            super::super::ApiResult::Normal(v) => v,
            super::super::ApiResult::CallChain(mut c) => {
                assert_eq!(c.steps.len(), answers.len());
                (c.results, c.stopped) = (answers.to_vec(), answers.last() == Some(&1));
                let ChainEnd::Return(v) = loader.finish_chain(&c) else { panic!("the call returns") };
                v
            }
            other => panic!("{other:?}"),
        }
    }

    /// `WM_SEMn` messages are merged by window, in a full queue too, and
    /// come in their places; the rest keep the order they were posted in.
    #[test]
    fn semaphore_messages_are_merged_and_in_order() {
        use super::super::constants::{WM_PAINT, WM_TIMER};
        use super::super::pm_input::{WM_SEM1, WM_SEM2, WM_SEM3, WM_SEM4};
        use super::super::pm_minmax::MAX_POSTED_MESSAGES;
        use super::super::pm_types::OS2Message;
        const WM_USER: u32 = 0x1000;
        let loader = Loader::new_mock();
        let (_, client, owner, _) = window_with_entry(&loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let mq = wm.get_mq(hmq).unwrap();
        mq.lock_or_recover().messages.clear();
        let post = |hwnd: u32, msg: u32, mp1: u32| {
            mq.lock_or_recover().post(OS2Message { hwnd, msg, mp1, mp2: 0, time: 0, x: 0, y: 0, wide: None })
        };
        for m in [WM_SEM4, WM_TIMER, WM_SEM3, WM_PAINT, WM_SEM2, WM_USER, WM_USER + 1, WM_SEM1] { assert!(post(client, m, 1)); }
        assert!(post(owner, WM_SEM1, 8));
        while mq.lock_or_recover().messages.len() < MAX_POSTED_MESSAGES { assert!(post(client, WM_USER + 2, 0)); }
        assert!(!post(client, WM_USER, 0), "full");
        assert!(post(client, WM_SEM1, 6) && post(client, WM_SEM4, 2), "merged in a full queue");
        mq.lock_or_recover().messages.retain(|m| m.msg != WM_USER + 2);
        let mut read = Vec::new();
        while let Some(m) = wm.next_queued(hmq, true, |_, _| true) { read.push((m.hwnd, m.msg, m.mp1)); }
        assert_eq!(read, [(client, WM_SEM1, 7), (owner, WM_SEM1, 8), (client, WM_USER, 1), (client, WM_USER + 1, 1), (client, WM_SEM2, 1),
                          (client, WM_PAINT, 1), (client, WM_SEM3, 1), (client, WM_TIMER, 1), (client, WM_SEM4, 3)]);
    }

    /// One message queue per thread: a second WinCreateMsgQueue fails;
    /// WinDestroyMsgQueue destroys only the calling thread's own queue, drops
    /// its messages (posting to its windows then fails), and the thread can
    /// create a new queue afterwards.
    #[test]
    fn test_message_queue_lifecycle() {
        const ORD_WIN_DESTROY_MSG_QUEUE: u32 = 726;
        const ORD_WIN_POST_MSG: u32 = 919;
        use super::super::constants::WM_USER;
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let hmq = call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        assert_ne!(hmq, 0);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]), 0,
                   "the thread already has a queue");
        let hwnd = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.create_window("App".into(), 0, hmq)
        };
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_POST_MSG, &[hwnd, WM_USER, 0, 0]), 1);

        // Another thread may not destroy it, nor may a wrong handle.
        assert_eq!(call_pmwin_on(&loader, &mut vcpu, 1, ORD_WIN_DESTROY_MSG_QUEUE, &[hmq]), 0,
                   "another thread's queue");
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_DESTROY_MSG_QUEUE, &[hmq + 99]), 0);

        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_DESTROY_MSG_QUEUE, &[hmq]), 1);
        assert!(loader.shared.window_mgr.lock_or_recover().get_mq(hmq).is_none(), "gone with its messages");
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_DESTROY_MSG_QUEUE, &[hmq]), 0, "already destroyed");
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_POST_MSG, &[hwnd, WM_USER, 0, 0]), 0,
                   "nothing to post to");

        let again = call_pmwin(&loader, &mut vcpu, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        assert_ne!(again, 0, "a new queue after the old one is destroyed");
        assert_ne!(again, hmq);
    }

    /// WinGetMsg delivers a keystroke that is in the frame's accelerator
    /// table as the command it stands for, addressed to the client.
    #[test]
    fn test_win_get_msg_translates_accelerators() {
        use super::super::constants::*;
        use super::super::pm_types::AccelEntry;
        let loader = Loader::new_mock();
        let (frame, client, _, entry) = window_with_entry(&loader);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let t = wm.add_accel_table(vec![AccelEntry { flags: AF_VIRTUALKEY, key: VK_F3 as u16, cmd: 77 }]);
            wm.set_window_accel(frame, t);
            // Drop the messages queued while the window was created.
            let hmq = wm.find_hmq_for_hwnd(client).unwrap();
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.clear();
        }
        let (mp1, mp2) = f3_press();
        // Sent to the focused entry field: the accelerator still applies.
        loader.post_to_window(entry, WM_CHAR, mp1, mp2);
        let pqmsg = 0x13200;
        assert_eq!(get_msg(&loader, pqmsg, &[0]), 1);
        assert_eq!(read_qmsg(&loader, pqmsg), (client, WM_COMMAND, 77, CMDSRC_ACCELERATOR));
        // The key release is not an accelerator and stays a WM_CHAR.
        loader.post_to_window(entry, WM_CHAR, mp1 | KC_KEYUP, mp2);
        get_msg(&loader, pqmsg, &[0]);
        assert_eq!(read_qmsg(&loader, pqmsg).1, WM_CHAR);
        // The window answers WM_TRANSLATEACCEL with TRUE: it keeps the key.
        loader.post_to_window(entry, WM_CHAR, mp1, mp2);
        assert_eq!(get_msg(&loader, pqmsg, &[1]), 1);
        assert_eq!(read_qmsg(&loader, pqmsg).1, WM_CHAR);
    }

    /// WinPeekMsg never waits, leaves the message with PM_NOREMOVE, and
    /// both it and WinGetMsg honour the window and message-range filters.
    #[test]
    fn test_win_peek_msg_and_message_filters() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (_, client, owner, entry) = window_with_entry(&loader);
        let hmq = loader.shared.window_mgr.lock_or_recover().find_hmq_for_hwnd(client).unwrap();
        let mq = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
        mq.lock_or_recover().messages.clear();
        let mut vcpu = MockVcpu::new();
        let q = 0x13200;
        let peek = |vcpu: &mut MockVcpu, hwnd: u32, first: u32, last: u32, fl: u32| {
            call_pmwin(&loader, vcpu, ORD_WIN_PEEK_MSG, &[0, q, hwnd, first, last, fl])
        };
        assert_eq!(peek(&mut vcpu, 0, 0, 0, PM_REMOVE), 0, "empty queue: FALSE at once");

        const WM_USER: u32 = 0x1000;
        loader.post_to_window(owner, WM_USER + 1, 11, 0);
        loader.post_to_window(entry, WM_USER + 2, 22, 0);
        loader.post_to_window(client, WM_TIMER, 33, 0);
        assert_eq!(peek(&mut vcpu, 0, 0, 0, PM_NOREMOVE), 1);
        assert_eq!(read_qmsg(&loader, q), (owner, WM_USER + 1, 11, 0));
        assert_eq!(mq.lock_or_recover().messages.len(), 3, "PM_NOREMOVE leaves it");
        // Window filter: the client and its descendants (the entry field).
        assert_eq!(peek(&mut vcpu, client, 0, 0, PM_REMOVE), 1);
        assert_eq!(read_qmsg(&loader, q).0, entry);
        // Range filter.
        assert_eq!(peek(&mut vcpu, 0, WM_TIMER, WM_TIMER, PM_REMOVE), 1);
        assert_eq!(read_qmsg(&loader, q).1, WM_TIMER);
        assert_eq!(peek(&mut vcpu, client, 0, 0, PM_REMOVE), 0, "nothing left for the client");
        // WinGetMsg takes the remaining one.
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_GET_MSG, &[0, q, 0, 0, 0]), 1);
        assert_eq!(read_qmsg(&loader, q).0, owner);
        // WM_QUIT passes any filter and makes WinGetMsg return FALSE.
        loader.post_to_window(owner, WM_QUIT, 0, 0);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_GET_MSG, &[0, q, entry, WM_TIMER, WM_TIMER]), 0);
    }

    /// Keys wait in the system input queue: WinGetMsg / WinPeekMsg deliver
    /// them after the posted messages, to the focus window of the moment
    /// they are read, as accelerators where they are ones.
    #[test]
    fn test_win_get_msg_reads_input_after_posted_messages() {
        use super::super::constants::*;
        use super::super::pm_input::InputEvent;
        use super::super::pm_types::AccelEntry;
        let loader = Loader::new_mock();
        let (frame, client, _, entry) = window_with_entry(&loader);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.find_hmq_for_hwnd(client).unwrap();
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.clear();
            wm.set_focus(0);
            let t = wm.add_accel_table(vec![AccelEntry { flags: AF_VIRTUALKEY, key: VK_F3 as u16, cmd: 77 }]);
            wm.set_window_accel(frame, t);
            wm.post_input(InputEvent::Key { mp1: 1, mp2: 0 });
            wm.post_input(InputEvent::Char('x'));
            let (mp1, mp2) = f3_press();
            wm.post_input(InputEvent::Key { mp1, mp2 });
        }
        const WM_USER: u32 = 0x1000;
        loader.post_to_window(client, WM_USER, 0, 0);
        let mut vcpu = MockVcpu::new();
        let q = 0x13200;
        let get = |_: &mut MockVcpu| {
            get_msg(&loader, q, &[0]);
            read_qmsg(&loader, q)
        };
        assert_eq!(get(&mut vcpu).1, WM_USER, "posted messages first");
        // A window filter that the key's target is outside of: not taken.
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_PEEK_MSG, &[0, q, entry, 0, 0, PM_REMOVE]), 0);
        assert_eq!(get(&mut vcpu), (client, WM_CHAR, 1, 0), "no focus window: the client");
        // The first key moved the focus: the next ones go to the entry field.
        // Its notification and what the client is told (pm_focus.rs) are
        // posted messages and come before them.
        loader.shared.window_mgr.lock_or_recover().set_focus(entry);
        use super::super::pm_focus::{WM_FOCUSCHANGE, WM_SETSELECTION};
        let told: Vec<u32> = (0..5).map(|_| get(&mut vcpu).1).collect();
        assert_eq!(told, [WM_CONTROL, WM_FOCUSCHANGE, WM_FOCUSCHANGE, WM_SETFOCUS, WM_SETSELECTION]);
        assert_eq!(get(&mut vcpu), (entry, WM_CHAR, KC_CHAR | (1 << WM_CHAR_REPEAT_SHIFT), b'x' as u32));
        assert_eq!(get(&mut vcpu), (client, WM_COMMAND, 77, CMDSRC_ACCELERATOR));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().pending_input(), 0);
    }

    #[test]
    fn test_message_range_filter() {
        use super::msg_in_range;
        assert!(msg_in_range(5, 0, 0));
        assert!(msg_in_range(5, 5, 5) && !msg_in_range(6, 5, 5));
        assert!(msg_in_range(3, 2, 4) && !msg_in_range(1, 2, 4));
        // first > last: everything outside the gap between them.
        assert!(msg_in_range(1, 10, 2) && msg_in_range(10, 10, 2) && msg_in_range(50, 10, 2));
        assert!(!msg_in_range(5, 10, 2));
    }
}
