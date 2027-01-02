// SPDX-License-Identifier: GPL-3.0-or-later

//! Messages sent between the threads of a program (ADR-0249, decision 2):
//! a window's procedure runs on the thread the window belongs to.
//!
//! A send to another thread's window — `WinSendMsg` and its like, and every
//! message Warpine itself sends in a call chain (`pm_hook.rs`) — is put into
//! the receiving thread's queue as a [`SentKind::Own`] and runs there as one
//! from another program does (`pm_remote.rs`): when the thread reads or
//! waits for messages, waits for an answer to a send of its own, or waits in
//! `WinWaitEventSem`, `WinRequestMutexSem` or `WinWaitMuxWaitSem`
//! ([`Loader::win_wait_sem`]).
//!
//! The sender waits in its chain, at a [`CallStep::Await`], without a time
//! limit, as in PM. What is sent to it meanwhile runs first: the chain is
//! parked, the message's chain made, and the parked one goes on after it
//! ([`AfterSent::Chain`]). A window or thread that ends answers with 0 and
//! `PMERR_INVALID_HWND`.
//!
//! The receiver handles a [`OwnSent::Message`] as a `WinSendMsg` of its own:
//! the send hooks of its queue (`fInterTask` TRUE), then the window
//! procedure or the built-in handling, whose own calls into the program
//! ([`Answers`]) and owner drawing are made before the answer.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen};
use super::pm_error::error_id;
use super::pm_minmax::minmax_swp;
use super::pm_remote::{AfterSent, SentFinish, SentKind, SentMessage};
use super::pm_types::WindowManager;
use super::threads::tid_of_vcpu;
use super::{ApiResult, Loader};
use crate::desktop::client::CallState;
use crate::desktop::proto::{WinCall, WinReply};

/// How long a sender waits at a time before it looks at its stop conditions
/// (an answer or a message sent to it wakes it at once).
const AWAIT_SLICE: Duration = Duration::from_millis(100);

/// What another thread of the program is to run for a sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnSent {
    /// A message sent to `hwnd`, as `WinSendMsg` sends it.
    Message { hwnd: u32, msg: u32, mp1: u64, mp2: u64 },
    /// The one call of a chain, its structure put on the receiver's stack.
    Step(Box<CallStep>),
}

/// The answer to a send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnAnswer {
    /// Whether the message was taken: not when its window or thread was gone.
    pub taken: bool,
    /// The result whole, and as Warpine takes it.
    pub wide: u64,
    pub value: u32,
    /// The ERRORID the sender's thread gets (0: none).
    pub error: u32,
    /// What the procedure left in its step's block, when it is asked for.
    pub block: Vec<u32>,
}

impl OwnAnswer {
    /// The window, or the thread it belongs to, is gone.
    pub fn gone() -> Self {
        OwnAnswer { taken: false, wide: 0, value: 0, error: error_id(SEVERITY_ERROR, PMERR_INVALID_HWND), block: Vec::new() }
    }
}

/// What wakes a waiting thread: its queue's condition variable, or one of
/// its own.
type Wake = (Arc<Condvar>, Arc<Mutex<bool>>);

/// One send waiting for its answer.
struct OwnSend {
    /// The thread that waits for another's answer; `None`: its own, which
    /// goes on with a built-in window's handling.
    from: Option<u32>,
    /// The thread it was sent to has begun with it.
    begun: bool,
    what: OwnSent,
    answer: Option<OwnAnswer>,
    /// Set with the answer: looked at without the window manager's lock.
    done: Arc<AtomicBool>,
    wake: Wake,
    /// The call to the desktop server that carries it to another program.
    foreign: Option<u32>,
}

/// The sends between this program's threads.
#[derive(Default)]
pub struct OwnSends {
    next: u64,
    sends: HashMap<u64, OwnSend>,
    /// The chains of each thread that wait while it runs a message sent to
    /// it, innermost last.
    parked: HashMap<u32, Vec<CallChain>>,
    /// When the semaphore waits of each thread end that a sent message
    /// interrupted, innermost last (`None`: never).
    sem_waits: HashMap<u32, Vec<Option<Instant>>>,
    /// Threads whose semaphore wait is made again and goes on.
    resumed: HashSet<u32>,
}

/// Whom a chain that a built-in window's handling began answers when it
/// ends, and what the thread goes on with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Answers {
    pub send: u64,
    pub after: AfterSent,
    /// The ERRORID its handling left (0: none).
    pub error: u32,
}

/// What a thread waiting for the answer to its send does next.
pub(crate) enum Awaited {
    /// It came.
    Answer(OwnAnswer),
    /// Run this message first.
    Run(SentMessage),
    /// Thread 1 takes a signal, then waits on.
    Signal,
    /// The thread or the process ends.
    Stop,
}

/// A thread in one of the three `Win` semaphore waits, for a message sent to
/// its queue to wake (`PM_MsgQueue::sem_wake`).
pub struct SentWake {
    /// A message was sent: the wait ends to run it.
    pub sent: Arc<AtomicBool>,
    /// Wakes the semaphore's waiters to look again.
    pub wake: Box<dyn Fn() + Send + Sync>,
}

impl CallStep {
    /// The window whose procedure or built-in handling the step calls (0:
    /// a hook or another procedure, which runs where it is made).
    fn window(&self) -> u32 {
        match self {
            CallStep::Guest { window, .. } => *window,
            CallStep::Builtin { hwnd, .. } | CallStep::BuiltinWhole { hwnd, .. } | CallStep::Message { hwnd, .. } => *hwnd,
            CallStep::Await { .. } | CallStep::Focus(_) | CallStep::Place(_) | CallStep::Notice(_) => 0,
        }
    }

    fn stops(&self) -> bool {
        matches!(self, CallStep::Guest { stop_on_true: true, .. })
    }
}

impl WindowManager {
    /// The queue of window `hwnd` when another thread than `tid` reads it.
    pub(super) fn elsewhere(&self, tid: u32, hwnd: u32) -> Option<u32> {
        let hmq = self.get_window(hwnd).map(|w| w.hmq).filter(|&q| q != 0)?;
        self.queue_thread(hmq).filter(|&t| t != tid).map(|_| hmq)
    }

    /// What wakes thread `tid` where it waits for an answer.
    fn wake_of(&self, tid: u32) -> Wake {
        self.thread_queue(tid).and_then(|h| self.get_mq(h)).map_or_else(Default::default, |mq| {
            let q = mq.lock_or_recover();
            (Arc::clone(&q.cond), Arc::clone(&q.lock))
        })
    }

    /// Queue `what` for the thread of queue `hmq`, its sender `tid`: the
    /// send's number.
    fn begin_own_send(&mut self, tid: u32, hmq: u32, hwnd: u32, what: OwnSent) -> u64 {
        let wake = self.wake_of(tid);
        let s = &mut self.own_sends;
        s.next += 1;
        let send = s.next;
        s.sends.insert(send, OwnSend { from: Some(tid), begun: false, what, answer: None, done: Default::default(), wake, foreign: None });
        self.queue_sent(hmq, SentMessage { id: None, hwnd, kind: SentKind::Own { send } });
        send
    }

    /// A message of thread `tid`'s that waits for its answer (tests).
    #[cfg(test)]
    pub(super) fn a_send_of(&mut self, tid: u32) -> u64 {
        let send = self.begin_own_send(tid, 0, 1, OwnSent::Message { hwnd: 1, msg: 0, mp1: 0, mp2: 0 });
        self.own_sends.sends.get_mut(&send).unwrap().begun = true;
        send
    }

    /// `send` still waits in its thread's queue (tests).
    #[cfg(test)]
    pub(super) fn not_begun(&mut self, send: u64) {
        self.own_sends.sends.get_mut(&send).unwrap().begun = false;
    }

    /// Whether thread `tid` waits for another's answer to a message that one
    /// has begun with.
    pub(super) fn awaits_an_answer(&self, tid: u32) -> bool {
        self.own_sends.sends.values().any(|s| s.from == Some(tid) && s.begun && s.answer.is_none())
    }

    /// The answer to `send`, taken when it came. `None`: the sender waits
    /// on, by the flag and the condition variable given.
    fn own_answer(&mut self, send: u64) -> Result<OwnAnswer, (Arc<AtomicBool>, Wake)> {
        match self.own_sends.sends.get_mut(&send) {
            None => Ok(OwnAnswer::gone()),
            Some(s) => match s.answer.take() {
                Some(a) => {
                    self.own_sends.sends.remove(&send);
                    Ok(a)
                }
                None => Err((Arc::clone(&s.done), s.wake.clone())),
            },
        }
    }

    /// Answer `send`; one its sender gave up is nobody's.
    fn answer_own(&mut self, send: u64, answer: OwnAnswer) {
        let Some(s) = self.own_sends.sends.get_mut(&send) else { return };
        s.answer = Some(answer);
        s.done.store(true, Ordering::Release);
        let _g = s.wake.1.lock_or_recover();
        s.wake.0.notify_all();
    }
}

impl Loader {
    /// The step of a chain made by thread `tid` handed to the thread its
    /// window belongs to, as the step that waits for the answer; `Err`: it
    /// runs here.
    pub(super) fn step_elsewhere(&self, tid: u32, step: CallStep) -> Result<CallStep, CallStep> {
        let window = step.window();
        if let CallStep::Message { hwnd, msg, mp1, mp2 } = step
            && self.shared.window_mgr.lock_or_recover().is_foreign(hwnd) {
            return Ok(self.step_to_program(tid, hwnd, WinCall::Send { msg, mp1, mp2 }));
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let hmq = if window == 0 { None } else { wm.elsewhere(tid, window) };
        let stops = step.stops();
        let what = match (step, hmq) {
            (step, None) => return Err(step),
            (CallStep::Message { hwnd, msg, mp1, mp2 }, _) => OwnSent::Message { hwnd, msg, mp1, mp2 },
            (step, _) => OwnSent::Step(Box::new(step)),
        };
        let send = wm.begin_own_send(tid, hmq.unwrap_or(0), window, what);
        Ok(CallStep::Await { send, window, stops })
    }

    /// The message `call` of a chain sent to another program's window
    /// `hwnd`: the step that waits for the answer, which the thread is woken
    /// for as for one of this program's.
    fn step_to_program(&self, tid: u32, hwnd: u32, call: WinCall) -> CallStep {
        let what = OwnSent::Message { hwnd, msg: 0, mp1: 0, mp2: 0 };
        let (send, done, (cond, lock)) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let wake = wm.wake_of(tid);
            let s = &mut wm.own_sends;
            s.next += 1;
            let (send, done) = (s.next, Arc::<AtomicBool>::default());
            s.sends.insert(send, OwnSend { from: Some(tid), begun: true, what, answer: None, done: Arc::clone(&done), wake: wake.clone(), foreign: None });
            (send, done, wake)
        };
        let waker: crate::desktop::client::CallWaker = Arc::new(move || {
            done.store(true, Ordering::Release);
            let _g = lock.lock_or_recover();
            cond.notify_all();
        });
        let id = self.shared.desktop_link.get().and_then(|l| l.begin_call(hwnd, call, Some(waker)));
        let mut wm = self.shared.window_mgr.lock_or_recover();
        match id {
            Some(_) => if let Some(s) = wm.own_sends.sends.get_mut(&send) { s.foreign = id; },
            None => wm.answer_own(send, OwnAnswer::gone()),
        }
        CallStep::Await { send, window: hwnd, stops: false }
    }

    /// The answer another program gave to `send`, once it came.
    fn take_foreign_answer(&self, send: u64) {
        let id = self.shared.window_mgr.lock_or_recover().own_sends.sends.get(&send).and_then(|s| s.foreign);
        let (Some(id), Some(link)) = (id, self.shared.desktop_link.get()) else { return };
        let answer = match link.poll_call(id) {
            CallState::Waiting => return,
            CallState::Answered(WinReply::Value(v)) => OwnAnswer { taken: true, wide: v.into(), value: v, error: 0, block: Vec::new() },
            CallState::Answered(WinReply::Wide(v)) => OwnAnswer { taken: true, wide: v, value: v as u32, error: 0, block: Vec::new() },
            CallState::Answered(_) | CallState::Gone => OwnAnswer::gone(),
        };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(s) = wm.own_sends.sends.get_mut(&send) { s.foreign = None; }
        wm.answer_own(send, answer);
    }

    /// Wait for the answer to `send` on its sender's thread `tid`, or for a
    /// message sent to that thread.
    pub(super) fn await_own(&self, tid: u32, send: u64) -> Awaited {
        loop {
            self.take_foreign_answer(send);
            let (done, (cond, lock), queue) = {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let (done, wake) = match wm.own_answer(send) {
                    Ok(a) => return Awaited::Answer(a),
                    Err(w) => w,
                };
                let hmq = wm.thread_queue(tid);
                if let Some(s) = hmq.and_then(|h| wm.take_sent(h)) { return Awaited::Run(s); }
                (done, wake, hmq.and_then(|h| wm.get_mq(h)))
            };
            if self.shutting_down() || self.shared.threads.table.lock_or_recover().is_killed(tid_of_vcpu(tid)) {
                self.forget_own_send(send);
                return Awaited::Stop;
            }
            if self.signal_waits_for(tid) { return Awaited::Signal; }
            // Looked at again under the lock both wakers take, so neither is
            // missed between the look above and the wait.
            let guard = lock.lock_or_recover();
            if done.load(Ordering::Acquire) || queue.is_some_and(|q| !q.lock_or_recover().sent.is_empty()) { continue; }
            drop(cond.wait_timeout(guard, AWAIT_SLICE).unwrap_or_else(std::sync::PoisonError::into_inner));
        }
    }

    /// The sender of `send` waits no more: its answer is nobody's.
    pub(super) fn forget_own_send(&self, send: u64) {
        let gone = self.shared.window_mgr.lock_or_recover().own_sends.sends.remove(&send);
        if let (Some(id), Some(link)) = (gone.and_then(|s| s.foreign), self.shared.desktop_link.get()) { link.abandon_call(id); }
    }

    /// Answer `send` (`pm_remote.rs`'s `answer_sent`).
    pub(super) fn answer_own(&self, send: u64, answer: OwnAnswer) {
        self.shared.window_mgr.lock_or_recover().answer_own(send, answer);
    }

    /// Chain `chain` of its thread waits while the thread runs something
    /// else ([`Self::unpark_chain`]).
    pub(super) fn park_chain(&self, chain: Box<CallChain>) {
        self.shared.window_mgr.lock_or_recover().own_sends.parked.entry(chain.tid).or_default().push(*chain);
    }

    /// The chain thread `tid` parked last.
    pub(super) fn unpark_chain(&self, tid: u32) -> Option<Box<CallChain>> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let chains = wm.own_sends.parked.get_mut(&tid)?;
        let chain = chains.pop().map(Box::new);
        if chains.is_empty() { wm.own_sends.parked.remove(&tid); }
        chain
    }

    /// Run `send` on thread `tid`, which its window belongs to, then answer
    /// and go on as `after` says: a chain.
    pub(super) fn run_own_sent(&self, tid: u32, send: u64, after: AfterSent) -> ApiResult {
        let what = self.shared.window_mgr.lock_or_recover().own_sends.sends.get_mut(&send).map(|s| {
            s.begun = true;
            s.what.clone()
        });
        match what {
            // Its sender gave up: nothing to run, on with the thread.
            None => self.start_chain(CallChain::new(tid, Vec::new(), false, answered(send, 0, after, 0))),
            Some(OwnSent::Step(step)) => {
                let hwnd = step.window();
                let mut chain = CallChain::new(tid, vec![*step], false, answered(send, hwnd, after, 1));
                chain.inter_thread_send = true;
                chain.keeps_blocks = true;
                self.start_chain(chain)
            }
            Some(OwnSent::Message { hwnd, msg, mp1, mp2 }) => {
                let hmq = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or(0, |w| w.hmq);
                let hooks = if hmq == 0 { Vec::new() } else { self.send_hook_steps(tid, hmq, (hwnd, msg), (mp1, mp2), true) };
                if hooks.is_empty() { return self.own_sent_message(tid, send, after); }
                let mut chain = CallChain::new(tid, hooks, true, ChainThen::OwnSentHooked { send, after });
                chain.inter_thread_send = true;
                self.start_chain(chain)
            }
        }
    }

    /// The message of `send` to its window, its queue's send hooks done.
    pub(super) fn own_sent_message(&self, tid: u32, send: u64, after: AfterSent) -> ApiResult {
        let what = self.shared.window_mgr.lock_or_recover().own_sends.sends.get(&send).map(|s| s.what.clone());
        let Some(OwnSent::Message { hwnd, msg, mp1, mp2 }) = what else {
            return self.start_chain(CallChain::new(tid, Vec::new(), false, answered(send, 0, after, 0)));
        };
        if !self.shared.window_mgr.lock_or_recover().is_window(hwnd) {
            return self.start_chain(CallChain::new(tid, Vec::new(), false, answered(send, hwnd, after, 0)));
        }
        // The built-in handling as in a call of this thread, whose error is
        // the sender's.
        self.shared.window_mgr.lock_or_recover().hooks.enter_send(tid);
        super::interrupt::begin_call(tid_of_vcpu(tid), false);
        super::we_exec::drop_whole_result();
        let own = self.shared.pm_errors.lend(tid);
        let result = self.send_here(tid, (hwnd, msg), (mp1, mp2));
        let result = self.send_owed(tid, result, super::we_exec::take_whole_result);
        super::interrupt::end_call();
        let error = self.shared.pm_errors.give_back(tid, own);
        self.shared.window_mgr.lock_or_recover().hooks.leave_send(tid);
        let mut chain = self.result_chain(tid, result);
        chain.answers = Some(Answers { send, after, error });
        chain.inter_thread_send = true;
        chain.owner_calls = true;
        self.start_chain(*chain)
    }

    /// A step of `chain` sent a message to built-in window `hwnd`, whose
    /// handling is not done at once: what it goes on with (`result`), after
    /// which `chain` has its result and goes on.
    pub(super) fn step_goes_on(&self, mut chain: Box<CallChain>, hwnd: u32, result: ApiResult) -> ApiResult {
        let tid = chain.tid;
        let send = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let s = &mut wm.own_sends;
            s.next += 1;
            let send = s.next;
            let what = OwnSent::Message { hwnd, msg: 0, mp1: 0, mp2: 0 };
            s.sends.insert(send, OwnSend { from: None, begun: true, what, answer: None, done: Default::default(), wake: Default::default(), foreign: None });
            send
        };
        let mut goes_on = self.result_chain(tid, result);
        // Parts of one call are one thread's.
        goes_on.tid = tid;
        goes_on.answers = Some(Answers { send, after: AfterSent::Chain, error: 0 });
        chain.steps.push_front(CallStep::Await { send, window: hwnd, stops: false });
        self.park_chain(chain);
        self.start_chain(*goes_on)
    }

    /// `WinSendMsg`'s result as a chain that ends with it.
    fn result_chain(&self, tid: u32, result: ApiResult) -> Box<CallChain> {
        match result {
            ApiResult::Normal(v) =>
                Box::new(CallChain::new(tid, Vec::new(), false, ChainThen::ReturnWide(super::we_exec::take_whole_result(v)))),
            ApiResult::Callback { wnd_proc, hwnd, msg, mp1, mp2 } =>
                Box::new(CallChain::new(tid, vec![CallStep::send_whole(wnd_proc, hwnd, msg, mp1, mp2)], false, ChainThen::ReturnLast)),
            ApiResult::MinMaxFrame { client, frame, op, target, ret, wnd_proc } =>
                Box::new(CallChain::new(tid, vec![minmax_step(wnd_proc, client, frame, op, target)], false,
                                        ChainThen::MinMaxAsked { frame, op, target, ret })),
            // Started already: what it noted for the thread goes on.
            ApiResult::CallChain(chain) => {
                self.end_chain_state(&chain);
                chain
            }
            other => {
                log::warn!("a message sent to a window: unexpected {other:?}");
                Box::new(CallChain::new(tid, Vec::new(), false, ChainThen::ReturnWide(0)))
            }
        }
    }

    /// The send hooks of thread `tid`'s own `WinSendMsg` ran: the message to
    /// its window, as the chain that follows.
    pub(super) fn send_hooked(&self, tid: u32, hwnd: u32, msg: u32, (mp1, mp2): (u64, u64)) -> ChainEnd {
        super::interrupt::begin_call(tid_of_vcpu(tid), false);
        super::we_exec::drop_whole_result();
        // check only: as in `win_send_msg`, whose hooks may have ended it.
        let result = if self.pm_check_hwnd(tid, hwnd, false) { self.send_here(tid, (hwnd, msg), (mp1, mp2)) } else { ApiResult::Normal(0) };
        let result = self.send_owed(tid, result, super::we_exec::take_whole_result);
        super::interrupt::end_call();
        let mut chain = self.result_chain(tid, result);
        chain.owner_calls = true;
        match self.start_chain(*chain) {
            ApiResult::CallChain(c) => ChainEnd::Next(c),
            _ => ChainEnd::Return(0),
        }
    }

    /// One of the three semaphore waits that run sent messages
    /// (`WinWaitEventSem`, `WinRequestMutexSem`, `WinWaitMuxWaitSem`:
    /// "`ordinal`"): `wait` is its `Dos` counterpart for a time in ms, and
    /// `wake` wakes that wait. The messages waiting run before the wait and
    /// whenever one comes, then the wait goes on by the time that is left.
    pub(super) fn win_wait_sem(&self, tid: u32, ordinal: u32, msec: u32, wake: impl Fn() + Send + Sync + 'static,
                               wait: impl Fn(u32) -> u32) -> ApiResult {
        let (mq, ends) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let resumed = wm.own_sends.take_resumed(tid).then(|| wm.own_sends.end_sem_wait(tid)).flatten();
            let ends = resumed.unwrap_or_else(|| (msec != u32::MAX).then(|| Instant::now() + Duration::from_millis(msec.into())));
            (wm.thread_queue(tid).and_then(|h| wm.get_mq(h)), ends)
        };
        // A thread without a queue is sent nothing.
        let Some(mq) = mq else { return ApiResult::Normal(wait(msec)) };
        let sent = Arc::new(AtomicBool::new(false));
        let waker = Arc::new(SentWake { sent: Arc::clone(&sent), wake: Box::new(wake) });
        loop {
            // Asked to be woken before the look: a message that comes after
            // it ends the wait.
            sent.store(false, Ordering::Release);
            let next = {
                let mut q = mq.lock_or_recover();
                let next = q.sent.pop_front();
                q.sem_wake = next.is_none().then(|| Arc::clone(&waker));
                next
            };
            if let Some(s) = next {
                self.shared.window_mgr.lock_or_recover().own_sends.sem_waits.entry(tid).or_default().push(ends);
                return self.run_sent(tid, s, AfterSent::SemWait(ordinal));
            }
            let left = ends.map_or(u32::MAX, |e| {
                let ms = e.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000);
                u32::try_from(ms).unwrap_or(u32::MAX - 1)
            });
            let rc = super::interrupt::ended_by(&sent, || wait(left));
            mq.lock_or_recover().sem_wake = None;
            if rc != ERROR_INTERRUPT || !sent.load(Ordering::Acquire) { return ApiResult::Normal(rc); }
        }
    }

    /// Thread `tid`'s semaphore wait goes on after the message it ran.
    pub(super) fn resume_sem_wait(&self, tid: u32) {
        self.shared.window_mgr.lock_or_recover().own_sends.resumed.insert(tid);
    }

    /// An exception left the message thread `tid` ran in a semaphore wait:
    /// the wait is given up.
    pub(super) fn sem_wait_left(&self, tid: u32) {
        self.shared.window_mgr.lock_or_recover().own_sends.end_sem_wait(tid);
    }
}

impl OwnSends {
    /// The innermost interrupted semaphore wait of thread `tid`: when it ends.
    fn end_sem_wait(&mut self, tid: u32) -> Option<Option<Instant>> {
        let waits = self.sem_waits.get_mut(&tid)?;
        let ends = waits.pop();
        if waits.is_empty() { self.sem_waits.remove(&tid); }
        ends
    }

    /// Take the mark that thread `tid`'s next such call goes on with its
    /// wait; whether there was one.
    pub(super) fn take_resumed(&mut self, tid: u32) -> bool {
        self.resumed.remove(&tid)
    }

    /// Thread `tid` ended, its calls let go before.
    pub fn forget_thread(&mut self, tid: u32) {
        self.parked.remove(&tid);
        self.sem_waits.remove(&tid);
        self.resumed.remove(&tid);
    }
}

/// `WM_MINMAXFRAME` for `client`, the `SWP` of frame `frame` below the stack
/// of the thread that makes the call.
pub(super) fn minmax_step(wnd_proc: u32, client: u32, frame: u32, op: u32, target: super::pm_minmax::WinRect) -> CallStep {
    let mut step = CallStep::send_block(wnd_proc, client, WM_MINMAXFRAME, 0, minmax_swp(frame, op, target).to_vec());
    if let CallStep::Guest { block_arg, raised, .. } = &mut step { (*block_arg, *raised) = (2, 0); }
    step
}

/// The end of a chain that ran `send` for window `hwnd` with `calls` calls.
fn answered(send: u64, hwnd: u32, after: AfterSent, calls: u32) -> ChainThen {
    ChainThen::AnswerSent { id: None, hwnd, after, finish: SentFinish::Own { send }, calls }
}

#[cfg(test)]
mod tests {
    use super::super::pm_hook::HK_SENDMSG;
    use super::super::pm_remote::ORD_WAIT_MSG;
    use super::*;

    /// The window's thread and the sender's.
    const HERE: u32 = 0;
    const THERE: u32 = 5;
    const PROC: u32 = 0x5000;

    /// Two threads with a queue each, a window of a class of the program
    /// and a built-in list box on the first.
    fn setup() -> (Loader, u32, u32) {
        let l = Loader::new_mock();
        let (window, list) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let here = wm.create_mq(437);
            wm.tid_to_hmq.insert(HERE, here);
            let there = wm.create_mq(437);
            wm.tid_to_hmq.insert(THERE, there);
            wm.register_class("App".into(), PROC, 0);
            let window = wm.create_window("App".into(), HWND_DESKTOP, here);
            (window, wm.create_window(super::super::pm_controls::CLASS_LISTBOX.into(), window, here))
        };
        (l, window, list)
    }

    fn chain(r: ApiResult) -> Box<CallChain> {
        match r { ApiResult::CallChain(c) => c, other => panic!("a chain, got {other:?}") }
    }

    /// What `continue_call_chain` does with the first step of `c`.
    fn hand_over(l: &Loader, c: &mut CallChain) -> u64 {
        let step = c.steps.pop_front().unwrap();
        match l.step_elsewhere(c.tid, step) {
            Ok(CallStep::Await { send, .. }) => send,
            other => panic!("handed over, got {other:?}"),
        }
    }

    fn answer(l: &Loader, send: u64) -> OwnAnswer {
        match l.await_own(THERE, send) { Awaited::Answer(a) => a, _ => panic!("no answer") }
    }

    /// The procedure of another thread's window is called on that thread
    /// when it waits for messages, WinInSendMsg TRUE there and FALSE at the
    /// sender's, and its result is the sender's.
    #[test]
    fn a_windows_procedure_runs_on_its_own_thread() {
        let (l, window, _) = setup();
        let mut c = chain(l.win_send_msg(THERE, window, WM_USER, 1, 2));
        let send = hand_over(&l, &mut c);
        let mut run = chain(l.win_wait_msg(HERE, 0, 0));
        assert_eq!(run.tid, HERE);
        assert_eq!(run.steps.pop_front(), Some(CallStep::send(PROC, window, WM_USER, 1, 2)));
        assert!(matches!(l.win_in_send_msg(HERE), ApiResult::Normal(1)));
        assert!(matches!(l.win_in_send_msg(THERE), ApiResult::Normal(0)));
        run.returned_wide(0x1_0000_0077, 0x77, false);
        assert_eq!(l.finish_chain(&run), ChainEnd::Rerun(ORD_WAIT_MSG));
        assert!(matches!(l.win_in_send_msg(HERE), ApiResult::Normal(0)));
        assert_eq!(answer(&l, send), OwnAnswer { taken: true, wide: 0x77, value: 0x77, error: 0, block: Vec::new() }, "a 32-bit program's MRESULT");
    }

    /// A built-in window's handling that goes on with calls of the program
    /// is a part of the chain whose step asked for it: its result was lost,
    /// and the calls were not made.
    #[test]
    fn a_step_goes_on_with_what_its_window_began() {
        let (l, window, list) = setup();
        {
            // Its thread is not the first one: that one's number is 0, as
            // a chain's made by nobody.
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let there = wm.tid_to_hmq[&THERE];
            for w in [window, list] { wm.get_window_mut(w).unwrap().hmq = there; }
        }
        let inner = l.start_chain(CallChain::new(HERE, vec![CallStep::send(PROC, window, WM_USER, 1, 2)], false, ChainThen::ReturnLast));
        let outer = Box::new(CallChain::new(THERE, vec![CallStep::send(PROC, window, WM_USER, 3, 4)], false, ChainThen::ReturnLast));
        let mut run = chain(l.step_goes_on(outer, list, inner));
        assert_eq!(run.steps.pop_front(), Some(CallStep::send(PROC, window, WM_USER, 1, 2)), "the window's first");
        assert_eq!(run.tid, THERE);
        assert!(matches!(l.win_in_send_msg(THERE), ApiResult::Normal(0)), "no other thread sent it");
        run.returned(7, false);
        let ChainEnd::Next(mut goes_on) = l.finish_chain(&run) else { panic!("the chain it was a step of") };
        let Some(CallStep::Await { send, stops: false, .. }) = goes_on.steps.pop_front() else { panic!("its answer") };
        let Awaited::Answer(a) = l.await_own(THERE, send) else { panic!("there already") };
        assert_eq!((a.taken, a.value), (true, 7));
        goes_on.returned_wide(a.wide, a.value, false);
        assert_eq!(goes_on.steps.pop_front(), Some(CallStep::send(PROC, window, WM_USER, 3, 4)));
        goes_on.returned(9, false);
        assert_eq!(l.finish_chain(&goes_on), ChainEnd::Return(9));
        assert!(l.shared.window_mgr.lock_or_recover().own_sends.sends.is_empty() && l.unpark_chain(THERE).is_none() && l.unpark_chain(HERE).is_none());
    }

    /// The send hooks of the window's queue run on its thread too, told of
    /// a send between threads, before the procedure.
    #[test]
    fn the_send_hooks_run_with_the_procedure() {
        let (l, window, _) = setup();
        let here = l.shared.window_mgr.lock_or_recover().thread_queue(HERE).unwrap();
        l.shared.window_mgr.lock_or_recover().hooks.set(here, HK_SENDMSG, 0x7000);
        let mut c = chain(l.win_send_msg(THERE, window, WM_USER, 1, 2));
        assert!(matches!(c.steps[0], CallStep::Message { .. }), "none at the sender's");
        let send = hand_over(&l, &mut c);
        let hooks = chain(l.win_wait_msg(HERE, 0, 0));
        assert!(matches!(&hooks.steps[0], CallStep::Guest { proc_addr: 0x7000, args, .. } if args[2] == 1), "{hooks:?}");
        let ChainEnd::Next(mut run) = l.finish_chain(&hooks) else { panic!("the message follows") };
        assert_eq!(run.steps.pop_front(), Some(CallStep::send(PROC, window, WM_USER, 1, 2)));
        assert!(matches!(l.win_in_send_msg(HERE), ApiResult::Normal(1)), "one send, not two");
        run.returned(9, false);
        assert_eq!(l.finish_chain(&run), ChainEnd::Rerun(ORD_WAIT_MSG));
        assert!(matches!(l.win_in_send_msg(HERE), ApiResult::Normal(0)));
        assert_eq!(answer(&l, send).value, 9);
    }

    /// A built-in window's message is handled on its thread, and the error
    /// it leaves is the sender's, not the thread's that ran it.
    #[test]
    fn a_built_in_windows_result_and_error_are_the_senders() {
        let (l, _, list) = setup();
        l.pm_error(HERE, PMERR_INVALID_FLAG);
        let recorded = l.shared.pm_errors.sets(HERE);
        let mut c = chain(l.win_send_msg(THERE, list, LM_QUERYITEMCOUNT, 0, 0));
        let send = hand_over(&l, &mut c);
        let run = chain(l.win_wait_msg(HERE, 0, 0));
        assert!(run.steps.is_empty() && run.owner_calls);
        assert_eq!(l.finish_chain(&run), ChainEnd::Rerun(ORD_WAIT_MSG));
        assert_eq!(answer(&l, send), OwnAnswer { taken: true, wide: 0, value: 0, error: 0, block: Vec::new() });
        assert_eq!(l.shared.pm_errors.take(HERE) & 0xFFFF, PMERR_INVALID_FLAG, "its own error kept");
        assert_eq!(l.shared.pm_errors.sets(HERE), recorded, "kept, not recorded again");
        let mut c = chain(l.win_send_msg(THERE, list, WM_USER, 0x1_0000_0000_0000, 0));
        let send = hand_over(&l, &mut c);
        let run = chain(l.win_wait_msg(HERE, 0, 0));
        l.finish_chain(&run);
        assert_eq!(answer(&l, send).error & 0xFFFF, PMERR_PARAMETER_OUT_OF_RANGE);
        assert_eq!(l.shared.pm_errors.take(HERE), 0);
    }

    /// What a built-in window tells its owner is told before the sender
    /// has its answer, as before a call of the window's thread returns.
    #[test]
    fn the_owner_hears_before_the_sender_has_its_answer() {
        let (l, window, list) = setup();
        l.shared.window_mgr.lock_or_recover().get_window_mut(list).unwrap().owner = window;
        let mut c = chain(l.win_send_msg(THERE, list, LM_QUERYITEMCOUNT, 0, 0));
        let send = hand_over(&l, &mut c);
        let run = chain(l.win_wait_msg(HERE, 0, 0));
        crate::loader::interrupt::begin_call(crate::loader::threads::MAIN_TID, false);
        l.shared.window_mgr.lock_or_recover().notify_owner(list, LN_SELECT, list);
        let ChainEnd::Next(mut told) = l.finish_chain(&run) else { panic!("the owner is told") };
        assert!(matches!(told.steps.pop_front(), Some(CallStep::Notice(_))));
        assert!(!l.shared.window_mgr.lock_or_recover().own_sends.sends[&send].done.load(Ordering::Acquire), "no answer yet");
        assert_eq!(l.finish_chain(&told), ChainEnd::Rerun(ORD_WAIT_MSG));
        crate::loader::interrupt::end_call();
        assert_eq!(answer(&l, send).value, 0);
        assert!(matches!(l.win_in_send_msg(HERE), ApiResult::Normal(0)));
    }

    /// Nobody waits for ever: a window gone, a queue destroyed or a
    /// procedure left by an exception answers with 0 and an error.
    #[test]
    fn a_sender_hears_when_its_message_cannot_run() {
        let (l, window, _) = setup();
        let gone = |a: OwnAnswer| assert_eq!((a.taken, a.value, a.error & 0xFFFF), (false, 0, PMERR_INVALID_HWND));
        // The procedure left by an exception.
        let send = hand_over(&l, &mut chain(l.win_send_msg(THERE, window, WM_USER, 0, 0)));
        let run = chain(l.win_wait_msg(HERE, 0, 0));
        l.let_go_chain(&run);
        gone(answer(&l, send));
        // The queue destroyed before the thread looked.
        let send = hand_over(&l, &mut chain(l.win_send_msg(THERE, window, WM_USER, 0, 0)));
        let here = l.shared.window_mgr.lock_or_recover().thread_queue(HERE).unwrap();
        l.win_destroy_msg_queue(HERE, here);
        gone(answer(&l, send));
    }

    /// A thread waiting for its answer runs what is sent to it: two that
    /// send to each other both go on. Its chain waits in between.
    #[test]
    fn a_waiting_sender_runs_what_is_sent_to_it() {
        let (l, window, _) = setup();
        let mine = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let there = wm.thread_queue(THERE).unwrap();
            wm.create_window("App".into(), HWND_DESKTOP, there)
        };
        let mut outer = chain(l.win_send_msg(THERE, window, WM_USER, 1, 0));
        let send = hand_over(&l, &mut outer);
        outer.steps.push_front(CallStep::Await { send, window, stops: false });
        let back = hand_over(&l, &mut chain(l.win_send_msg(HERE, mine, WM_USER, 2, 0)));
        let Awaited::Run(s) = l.await_own(THERE, send) else { panic!("the message sent back comes first") };
        l.park_chain(outer.clone());
        let mut run = chain(l.run_sent(THERE, s, AfterSent::Chain));
        assert_eq!(run.steps.pop_front(), Some(CallStep::send(PROC, mine, WM_USER, 2, 0)));
        run.returned(3, false);
        let ChainEnd::Next(on) = l.finish_chain(&run) else { panic!("the parked chain goes on") };
        assert_eq!(on.steps, outer.steps);
        assert!(matches!(l.await_own(HERE, back), Awaited::Answer(OwnAnswer { taken: true, value: 3, .. })));
    }

    /// The three waits run a sent message as it comes, then wait on by the
    /// time that is left; the semaphore's post ends them.
    #[test]
    fn a_semaphore_wait_runs_sent_messages() {
        use super::super::interrupt::{begin_call, end_call};
        use super::super::threads::MAIN_TID;
        const ORD_WAIT_EVENT: u32 = 978;
        const LONG_MS: u32 = 20_000;
        let (l, window, _) = setup();
        assert_eq!(l.dos_create_event_sem(0, 0x4000, 0, 0), NO_ERROR);
        let hev = l.guest_read::<u32>(0x4000).unwrap();
        let wait = |ms: u32| {
            begin_call(MAIN_TID, false);
            let r = l.win_wait_sem(HERE, ORD_WAIT_EVENT, ms, l.sem_waker(hev), |ms| l.dos_wait_event_sem(hev, ms));
            end_call();
            r
        };
        let began = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(30));
                l.shared.window_mgr.lock_or_recover().post_msg(window, WM_USER, 0, 0); // ends no wait
                hand_over(&l, &mut chain(l.win_send_msg(THERE, window, WM_USER, 1, 2)));
            });
            let mut run = chain(wait(LONG_MS));
            assert_eq!(run.steps.pop_front(), Some(CallStep::send(PROC, window, WM_USER, 1, 2)));
            run.returned(0, false);
            assert_eq!(l.finish_chain(&run), ChainEnd::Rerun(ORD_WAIT_EVENT));
        });
        assert!(began.elapsed() < Duration::from_secs(5), "woken, not timed out");
        // Made again with 0 ms it waits by the first call's time.
        std::thread::scope(|s| {
            s.spawn(|| { std::thread::sleep(Duration::from_millis(30)); l.dos_post_event_sem(hev); });
            assert!(matches!(wait(0), ApiResult::Normal(NO_ERROR)));
        });
        assert!(l.shared.window_mgr.lock_or_recover().own_sends.sem_waits.is_empty());
        l.dos_reset_event_sem(hev, 0x4004);
        assert!(matches!(wait(10), ApiResult::Normal(ERROR_TIMEOUT)));
    }
}
