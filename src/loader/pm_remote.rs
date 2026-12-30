// SPDX-License-Identifier: GPL-3.0-or-later

//! Calls on other programs' windows (ADR-0052 phase B).
//!
//! On the session's desktop every window handle names its program's desktop
//! slot (`(slot + 1) << HWND_SLOT_SHIFT | local`). A PMWIN call on a handle
//! of another slot is made through the desktop server: the caller's API
//! thread sends a [`WinCall`] and waits for the answer (at most
//! `CALL_TIMEOUT`), and the program the window belongs to answers on its
//! link thread ([`Responder`]), from its window manager.
//!
//! | Call | Made as |
//! |---|---|
//! | `WinPostMsg` | `Post`: queued for the window |
//! | `WinIsWindow`, `WinQueryWindowProcess`, `WinQueryWindowPos`, `WinQueryWindowRect`, `WinQueryWindowText`, `WinQueryWindowTextLength`, `WinIsWindowVisible`, `WinIsWindowEnabled`, `WinQueryClassName` | `Describe`: one description of the window |
//! | `WinQueryWindowULong`, `WinQueryWindowUShort` | `Word` |
//! | `WinQueryWindow` | `Query` |
//! | `WinSetWindowPos` | `SetPos` |
//! | `WinShowWindow` | `Show` |
//! | `WinSetActiveWindow` | `Activate` |
//! | `WinSetWindowText` | `SetText` |
//! | `WinSendMsg` | `Send`: run by the window's thread (below) |
//! | `WinBroadcastMsg(HWND_DESKTOP, …)` | `Broadcast` to every other program |
//! | `WinBeginEnumWindows` | `Children`, and for the desktop `Clients` / `Stacking` (`pm_enum.rs`) |
//!
//! Other calls on another program's window fail with `PMERR_INVALID_HWND`
//! as before. `WinDestroyWindow` fails as it does for another thread's
//! window.
//!
//! # Sent messages
//!
//! A message sent to another program's window is run by the thread of the
//! window's queue, as PM does between threads, and the sender waits for the
//! window procedure's result:
//!
//! - The receiving program's link thread queues the message in the
//!   window's message queue ([`SentMessage`], `PM_MsgQueue::sent`) and
//!   wakes the queue's thread.
//! - That thread runs it when it next reads or waits for messages —
//!   `WinGetMsg`, `WinPeekMsg`, `WinWaitMsg`, a modal loop, or its own
//!   `WinSendMsg` to another program — before any queued message: a call
//!   chain calls the window procedure (`WinInSendMsg` is TRUE meanwhile),
//!   answers with its result ([`ChainThen::AnswerSent`]) and goes on with
//!   what the thread was doing ([`AfterSent`]).
//! - The sender waits in its `WinSendMsg` without a time limit, as in PM,
//!   and runs the messages sent to its own queue meanwhile, so two programs
//!   sending to each other do not deadlock. Each run ends by making the
//!   `WinSendMsg` again, which goes on waiting for the same answer
//!   ([`RemoteSends`]); a send made by a window procedure it runs is a new
//!   one, nested inside.
//! - A send fails (0, `PMERR_INVALID_HWND`) when the window is gone, its
//!   program ends, or its queue is destroyed before the message is run.
//! - The send hooks of the window's queue (and the program's system send
//!   hooks) run on that thread first, with `fInterTask` TRUE.
//!
//! `WinSetWindowPos` that minimizes, maximizes or restores another
//! program's frame goes the same way: the frame's thread asks its client
//! with `WM_MINMAXFRAME` (TRUE keeps the frame as it is) before the change,
//! and the caller waits for it as for a send (ADR-0055).
//!
//! A broadcast to the desktop reaches the windows of every program: each
//! other program posts it to its windows, or for `BMSG_SEND` queues it for
//! their threads to run, without the caller waiting for them (Warpine's
//! choice).
//!
//! Warpine's choices (no public source says how PM does these):
//! - A call that gets no answer — the window is gone, its program ended or
//!   does not answer in time — fails with `PMERR_INVALID_HWND`.
//! - Window text and class names come back in the caller's codepage (the
//!   calling thread's queue codepage).
//!
//! Posted message parameters are passed as they are: a pointer means
//! something in the other program only for shared memory, as in PM.

use super::guest_ptr::GuestPtr;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen, CHAIN_BLOCK_BYTES};
use super::pm_minmax::{WinRect, SWP_STRUCT_SIZE};
use super::pm_drag::{DM_DRAGLEAVE, DM_DRAGOVER, DM_DROPHELP, DOR_NEVERDROP};
use super::pm_error::window_word_in_range;
use super::pm_types::{handle_in_slot, WindowManager};
use super::we_exec::mparam;
use crate::gui::GUIMessage;
use super::pm_create::bound_window_geometry;
use super::{ApiResult, Loader};
use crate::desktop::client::{CallState, CallWaker, Responder};
use crate::desktop::proto::{slot_address, ServerMsg, WinCall, WinReply, WindowInfo, MAX_COORD, MAX_HANDLES, SERVER_ADDRESS};

// The SWP of WM_MINMAXFRAME is passed in a chained call's block.
const _: () = assert!(SWP_STRUCT_SIZE <= CHAIN_BLOCK_BYTES);

/// `WinPostMsg`.
pub(super) const ORD_POST_MSG: u32 = 919;
/// `WinIsWindow(hab, hwnd)`.
const ORD_IS_WINDOW: u32 = 772;
const ORD_QUERY_WINDOW_PROCESS: u32 = 838;
const ORD_QUERY_WINDOW_POS: u32 = 837;
const ORD_QUERY_WINDOW_RECT: u32 = 840;
const ORD_QUERY_WINDOW_TEXT: u32 = 841;
const ORD_QUERY_WINDOW_TEXT_LENGTH: u32 = 842;
const ORD_IS_WINDOW_VISIBLE: u32 = 775;
const ORD_IS_WINDOW_ENABLED: u32 = 773;
const ORD_QUERY_WINDOW_ULONG: u32 = 843;
const ORD_QUERY_WINDOW_USHORT: u32 = 844;
const ORD_QUERY_WINDOW: u32 = 834;
const ORD_QUERY_CLASS_NAME: u32 = 805;
const ORD_SET_WINDOW_POS: u32 = 875;
const ORD_SHOW_WINDOW: u32 = 883;
/// `WinSetActiveWindow(hwndDesktop, hwnd)`.
const ORD_SET_ACTIVE_WINDOW: u32 = 851;
const ORD_SET_WINDOW_TEXT: u32 = 877;
/// `WinSendMsg`.
pub(super) const ORD_SEND_MSG: u32 = super::pm_hook::ORD_WIN_SEND_MSG;
/// `WinWaitMsg`.
pub(super) const ORD_WAIT_MSG: u32 = 897;

/// Most messages from other programs waiting in one queue: as many as a
/// session has threads to send them (`cgroup.rs`), so a sender that waits
/// is not refused; what is broadcast finds the same bound.
pub const MAX_SENT_MESSAGES: usize = 8192;
/// How long a sender waits at a time before it looks again (its queue's
/// condition variable or the link wakes it sooner).
const SEND_WAIT_SLICE: Duration = Duration::from_millis(100);

/// The PMWIN calls made on another program's window, with the stack offset
/// of their window handle.
const REMOTE_CALLS: [(u32, u64); 18] = [
    (ORD_POST_MSG, 4), (ORD_IS_WINDOW, 8), (ORD_QUERY_WINDOW_PROCESS, 4), (ORD_QUERY_WINDOW_POS, 4),
    (ORD_QUERY_WINDOW_RECT, 4), (ORD_QUERY_WINDOW_TEXT, 4), (ORD_QUERY_WINDOW_TEXT_LENGTH, 4),
    (ORD_IS_WINDOW_VISIBLE, 4), (ORD_IS_WINDOW_ENABLED, 4), (ORD_QUERY_WINDOW_ULONG, 4),
    (ORD_QUERY_WINDOW_USHORT, 4), (ORD_QUERY_WINDOW, 4), (ORD_QUERY_CLASS_NAME, 4), (ORD_SET_WINDOW_POS, 4),
    (ORD_SHOW_WINDOW, 4), (ORD_SET_ACTIVE_WINDOW, 8), (ORD_SET_WINDOW_TEXT, 4), (ORD_SEND_MSG, 4),
];

/// What another program asks a window's thread to do (module comment).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SentKind {
    /// Run the window procedure for a sent message.
    Message { msg: u32, mp1: u64, mp2: u64 },
    /// Ask the frame's client `WM_MINMAXFRAME`, then change the frame's
    /// state (`op`) to `target` unless it answers TRUE.
    MinMax { op: u32, target: WinRect },
    /// A `DM_*` message of another program's drag (ADR-0057), the pointer
    /// at desktop point `(x, y)`: to the window, or for a container to its
    /// owner as `CN_*`.
    Drag { msg: u32, pdinfo: u32, x: i32, y: i32 },
    /// Host files dropped at desktop point `(x, y)` (ADR-0068): conversation
    /// step `stage` (`HOST_DROP_*`); the first makes the `DRAGINFO` of drop
    /// `drop`, the later ones carry it (`pdinfo`).
    HostDrop { drop: u32, x: i32, y: i32, stage: u8, pdinfo: u32 },
    /// Step `stage` (`LAZY_*`) of a lazy drag (ADR-0045 addendum) for the
    /// window, the pointer at desktop point `(x, y)`; `op` a drop's
    /// `usOperation` (`DO_DEFAULT`: the `DRAGINFO`'s).
    LazyDrag { stage: u8, pdinfo: u32, x: i32, y: i32, op: u16 },
    /// What another thread of this program sent (`pm_send.rs`).
    Own { send: u64 },
    /// The window was moved, sized, shown or hidden in no call of its
    /// thread: it is told what changed since (`pm_place.rs`).
    Placed,
}

/// Another program's message parameters for window `hwnd` of this one
/// (protocol 30): whole for a window procedure, the low halves for a
/// built-in window, which reads 32 bits; they are no pointers of this
/// process, so none is lowered (code review: a wide value posted to a
/// built-in control failed at its dispatch).
fn for_window(wm: &WindowManager, hwnd: u32, mp1: u64, mp2: u64) -> (u64, u64) {
    if wm.get_window(hwnd).is_some_and(|w| w.pfn_wp == 0) {
        (u64::from(mp1 as u32), u64::from(mp2 as u32))
    } else {
        (mp1, mp2)
    }
}

/// A message another program sent to one of this program's windows, waiting
/// for the window's thread (module comment).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SentMessage {
    /// The server's id of the call, for the answer; `None` for a message
    /// nobody waits for (a broadcast).
    pub id: Option<u64>,
    pub hwnd: u32,
    pub kind: SentKind,
}

impl SentMessage {
    /// Message `msg` sent to `hwnd` by call `id`.
    /// Its parameters whole: a WE program's (protocol 30), which a 32-bit
    /// window procedure gets the low halves of.
    pub fn message(id: Option<u64>, hwnd: u32, msg: u32, mp1: u64, mp2: u64) -> SentMessage {
        SentMessage { id, hwnd, kind: SentKind::Message { msg, mp1, mp2 } }
    }
}

/// How the answer to a [`SentMessage`] is made from the calls run for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SentFinish {
    /// The window procedure's result.
    Reply,
    /// 0, whatever the send hooks returned: the message was not taken
    /// (pm_foreign.rs).
    Refused,
    /// Change frame `hwnd`'s state unless the client said TRUE.
    MinMax { op: u32, target: WinRect },
    /// The reply to drag message `msg` about `DRAGINFO` `pdinfo`; a window
    /// that took no part never accepts.
    Drag { msg: u32, pdinfo: u32 },
    /// Step `stage` of a host drop with `DRAGINFO` `pdinfo` at `(x, y)`.
    HostDrop { stage: u8, pdinfo: u32, x: i32, y: i32 },
    /// Step `stage` of a lazy drag with `DRAGINFO` `pdinfo` at `(x, y)`.
    LazyDrag { stage: u8, pdinfo: u32, x: i32, y: i32 },
    /// The result of `send`, another thread's of this program.
    Own { send: u64 },
}

/// The answer of a window that takes no part in a drag to its message
/// `msg`: `DM_DRAGOVER` hears that it never takes a drop.
fn no_drop(msg: u32) -> WinReply {
    WinReply::Value(if msg == DM_DRAGOVER { DOR_NEVERDROP } else { 0 })
}

/// What a thread does once it has run a [`SentMessage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AfterSent {
    /// Make PMWIN call `ordinal` again (`WinGetMsg`, `WinPeekMsg`,
    /// `WinWaitMsg`).
    Rerun(u32),
    /// Go on waiting in its own call `ordinal` to another program
    /// (`WinSendMsg`, `WinSetWindowPos`).
    Resume(u32),
    /// Go on with the modal loop of dialog `hwnd_dlg`.
    ModalLoop { dlg_proc: u32, hwnd_dlg: u32, hmq: u32 },
    /// Go on with the thread's drag (`DrgDrag`).
    Drag,
    /// Go on with the call chain that waits for the answer to a send of
    /// its own (`pm_send.rs`).
    Chain,
    /// Go on waiting for a semaphore in PMWIN call `ordinal`.
    SemWait(u32),
}

/// Calls this program's threads make on other programs' windows and wait
/// for without a time limit (sends, state changes, DDE): per thread a
/// stack of batches, innermost last.
#[derive(Debug, Default)]
pub struct RemoteSends {
    stacks: HashMap<u32, Vec<Batch>>,
    /// Threads whose call is made again after running a message sent to
    /// them: it goes on with its batch.
    resume: HashSet<u32>,
}

/// The calls of one API call, made one after the other.
#[derive(Debug)]
struct Batch {
    /// The link's id of the call being waited for.
    current: Option<u32>,
    /// The calls still to make.
    rest: VecDeque<(u32, WinCall)>,
    /// The answers so far (`None`: none came).
    replies: Vec<Option<WinReply>>,
}

impl RemoteSends {
    pub(super) fn begin(&mut self, tid: u32, calls: Vec<(u32, WinCall)>) {
        self.stacks.entry(tid).or_default().push(Batch { current: None, rest: calls.into(), replies: Vec::new() });
    }

    /// Whether thread `tid` goes on with its innermost batch (its call is
    /// made again after running a sent message) rather than starting one.
    fn resumed(&mut self, tid: u32) -> bool {
        self.resume.remove(&tid) && self.stacks.get(&tid).is_some_and(|s| !s.is_empty())
    }

    /// Whether thread `tid`'s next call goes on with a batch (without
    /// taking the mark).
    fn resuming(&self, tid: u32) -> bool {
        self.resume.contains(&tid)
    }

    fn mark_resume(&mut self, tid: u32) {
        self.resume.insert(tid);
    }

    fn top(&mut self, tid: u32) -> Option<&mut Batch> {
        self.stacks.get_mut(&tid).and_then(|s| s.last_mut())
    }

    /// The innermost batch is done: its answers.
    fn end(&mut self, tid: u32) -> Vec<Option<WinReply>> {
        let Some(s) = self.stacks.get_mut(&tid) else { return Vec::new() };
        let b = s.pop();
        if s.is_empty() { self.stacks.remove(&tid); }
        b.map(|b| b.replies).unwrap_or_default()
    }

    /// The innermost batch is given up: the call it was waiting for.
    fn give_up(&mut self, tid: u32) -> Option<u32> {
        let current = self.top(tid).and_then(|b| b.current);
        self.end(tid);
        current
    }

    /// How many of thread `tid`'s calls wait within one another.
    #[cfg(test)]
    pub fn depth(&self, tid: u32) -> usize { self.stacks.get(&tid).map_or(0, Vec::len) }

    /// Thread `tid` ended: the calls it was waiting for.
    pub fn forget_thread(&mut self, tid: u32) -> Vec<u32> {
        self.resume.remove(&tid);
        self.stacks.remove(&tid).unwrap_or_default().into_iter().filter_map(|b| b.current).collect()
    }
}

impl WindowManager {
    /// Queue message `s` from another program for the thread of queue
    /// `hmq` and wake it: FALSE without the queue or when too many wait.
    pub fn queue_sent(&self, hmq: u32, s: SentMessage) -> bool {
        let Some(mq) = self.get_mq(hmq) else { return false };
        let mut q = mq.lock_or_recover();
        // This program's own are as many as its threads, each waiting.
        if q.sent.len() >= MAX_SENT_MESSAGES && !matches!(s.kind, SentKind::Own { .. }) { return false; }
        q.sent.push_back(s);
        let (cond, lock) = (Arc::clone(&q.cond), Arc::clone(&q.lock));
        let sem = q.sem_wake.clone();
        drop(q);
        if let Some(w) = sem {
            w.sent.store(true, std::sync::atomic::Ordering::Release);
            (w.wake)();
        }
        let _g = lock.lock_or_recover();
        cond.notify_all();
        true
    }

    /// Post `msg` for no window to queue `hmq` (`WinPostQueueMsg`), within
    /// the queue's bound (code review 2026-12-04: another program's
    /// `BMSG_POSTQUEUE` broadcasts grew it without end).
    pub fn post_queue_msg(&self, hmq: u32, msg: u32, mp1: u32, mp2: u32) -> bool {
        self.post_to_queue(hmq, 0, msg, mp1, mp2)
    }

    /// WM_QUIT with its parameters back in the queue of thread `vcpu`,
    /// whose loop inside a call took it: the program's own loop is to see
    /// it. Past the queue's bound, as it came out of the queue.
    pub(super) fn post_thread_quit(&self, vcpu: u32, (mp1, mp2): (u32, u32)) {
        let Some(mq) = self.tid_to_hmq.get(&vcpu).and_then(|&hmq| self.get_mq(hmq)) else { return };
        let mut q = mq.lock_or_recover();
        q.messages.push_back(super::OS2Message {
            hwnd: 0, msg: WM_QUIT, mp1, mp2, time: super::stubs::ms_count(), x: 0, y: 0, wide: None,
        });
        q.cond.notify_all();
    }

    /// The first message from another program waiting in queue `hmq`.
    pub fn take_sent(&self, hmq: u32) -> Option<SentMessage> {
        self.get_mq(hmq)?.lock_or_recover().sent.pop_front()
    }

    /// All sent messages waiting in queue `hmq`, taken out (the queue goes
    /// away; [`Loader::refuse_sent`]).
    pub fn drain_sent(&self, hmq: u32) -> Vec<SentMessage> {
        self.get_mq(hmq).map_or_else(Vec::new, |mq| mq.lock_or_recover().sent.drain(..).collect())
    }
}

impl Loader {
    /// PMWIN call `ordinal` (arguments at `arg(offset)`) when it is made on
    /// another program's window: make it through the desktop server.
    /// `None` for any other call, which runs here as usual.
    pub(super) fn remote_pmwin(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<ApiResult> {
        let &(_, off) = REMOTE_CALLS.iter().find(|(o, _)| *o == ordinal)?;
        let hwnd = arg(off);
        if !self.shared.window_mgr.lock_or_recover().is_foreign(hwnd) {
            return None;
        }
        Some(self.remote_call(tid, ordinal, hwnd, arg))
    }

    /// Make `call` on another program's window `hwnd` (never under the
    /// window manager's lock): `None` when it failed or got no answer, and
    /// `PMERR_INVALID_HWND` is then the thread's last error.
    fn call_remote(&self, tid: u32, hwnd: u32, call: WinCall) -> Option<WinReply> {
        let reply = self.shared.desktop_link.get().and_then(|l| l.call(hwnd, call));
        match reply {
            None | Some(WinReply::Failed) => {
                self.pm_error(tid, PMERR_INVALID_HWND);
                None
            }
            r => r,
        }
    }

    /// `call_remote` for a description.
    pub(super) fn describe_remote(&self, tid: u32, hwnd: u32) -> Option<WindowInfo> {
        match self.call_remote(tid, hwnd, WinCall::Describe)? {
            WinReply::Info(i) => Some(*i),
            _ => {
                self.pm_error(tid, PMERR_INVALID_HWND);
                None
            }
        }
    }

    /// `call_remote` for a value; 0 for a failure.
    fn value_remote(&self, tid: u32, hwnd: u32, call: WinCall) -> u32 {
        match self.call_remote(tid, hwnd, call) {
            Some(WinReply::Value(v)) => v,
            Some(_) => {
                self.pm_error(tid, PMERR_INVALID_HWND);
                0
            }
            None => 0,
        }
    }

    /// Text in the calling thread's codepage, written as `WinQueryWindowText`
    /// does: at most `cch_max - 1` bytes and a null. Returns the bytes copied;
    /// 0 with `PMERR_INVALID_PARAMETERS` when the buffer cannot take them.
    fn write_text(&self, tid: u32, text: &str, cch_max: usize, buf: GuestPtr) -> u32 {
        if cch_max == 0 || buf.is_null() { return 0; }
        let bytes = super::codepage::cp_encode(text, self.thread_codepage(tid));
        self.write_text_out(buf, cch_max, &bytes).unwrap_or_else(|| {
            self.pm_error(tid, PMERR_INVALID_PARAMETERS);
            0
        })
    }

    fn remote_call(&self, tid: u32, ordinal: u32, hwnd: u32, arg: &dyn Fn(u64) -> u32) -> ApiResult {
        // The argument at stack offset `off` as a pointer at the program's
        // width (ADR-0213 stage 5a).
        let ptr = |off: u64| super::we_exec::pointer((off / 4) as usize - 1, arg(off));
        let done = |ok: bool| ApiResult::Normal(ok as u32);
        match ordinal {
            ORD_SEND_MSG => match self.remote_wait(tid, ORD_SEND_MSG, hwnd, WinCall::Send { msg: arg(8), mp1: mparam(2, arg(12)), mp2: mparam(3, arg(16)) }) {
                Err(r) => r,
                Ok(Some(WinReply::Value(v))) => ApiResult::Normal(v),
                // A WE procedure's result past 32 bits (round nine W2):
                // whole to a WE caller, its low half to a 32-bit one.
                Ok(Some(WinReply::Wide(v))) if self.is_we() => self.start_chain(
                    super::pm_hook::CallChain::new(tid, Vec::new(), false, super::pm_hook::ChainThen::ReturnWide(v))),
                Ok(Some(WinReply::Wide(v))) => ApiResult::Normal(v as u32),
                Ok(_) => self.pm_fail(tid, PMERR_INVALID_HWND),
            },
            ORD_SET_WINDOW_TEXT => {
                // In the calling thread's codepage, as text comes back.
                let text = self.string_cp_at(ptr(8), self.thread_codepage(tid));
                ApiResult::Normal(self.value_remote(tid, hwnd, WinCall::SetText { text }))
            }
            ORD_POST_MSG => {
                let call = WinCall::Post { msg: arg(8), mp1: mparam(2, arg(12)), mp2: mparam(3, arg(16)) };
                ApiResult::Normal(self.value_remote(tid, hwnd, call))
            }
            // WinIsWindow sets no error.
            ORD_IS_WINDOW => done(matches!(self.shared.desktop_link.get().and_then(|l| l.call(hwnd, WinCall::Describe)),
                                           Some(WinReply::Info(_)))),
            ORD_QUERY_WINDOW_PROCESS => {
                let Some(i) = self.describe_remote(tid, hwnd) else { return done(false) };
                for (ptr, value) in [(ptr(8), i.pid), (ptr(12), i.tid)] {
                    if !ptr.is_null() && self.write_at::<u32>(ptr, value).is_none() {
                        return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
                    }
                }
                done(true)
            }
            ORD_QUERY_WINDOW_POS => {
                let pswp = ptr(8);
                if pswp.is_null() { return done(false); }
                let Some(i) = self.describe_remote(tid, hwnd) else { return done(false) };
                let words = [i.swp_fl, i.cy as u32, i.cx as u32, i.y as u32, i.x as u32, 0, hwnd, 0, 0];
                // In one piece (ADR-0193 rule 6).
                let swp: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                if self.write_bytes_at(pswp, &swp).is_none() {
                    return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
                }
                done(true)
            }
            ORD_QUERY_WINDOW_RECT => {
                let prcl = ptr(8);
                let Some(i) = self.describe_remote(tid, hwnd) else { return done(false) };
                if !prcl.is_null() {
                    let rect: Vec<u8> = [0, 0, i.cx, i.cy].iter().flat_map(|v: &i32| v.to_le_bytes()).collect();
                    if self.write_bytes_at(prcl, &rect).is_none() {
                        return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
                    }
                }
                done(true)
            }
            ORD_QUERY_WINDOW_TEXT => {
                let (cch_max, buf) = (arg(8) as usize, ptr(12));
                let text = self.describe_remote(tid, hwnd).map(|i| i.text).unwrap_or_default();
                ApiResult::Normal(self.write_text(tid, &text, cch_max, buf))
            }
            ORD_QUERY_WINDOW_TEXT_LENGTH => {
                let Some(i) = self.describe_remote(tid, hwnd) else { return done(false) };
                ApiResult::Normal(super::codepage::cp_encode(&i.text, self.thread_codepage(tid)).len() as u32)
            }
            ORD_IS_WINDOW_VISIBLE => done(self.describe_remote(tid, hwnd).is_some_and(|i| i.showing)),
            ORD_IS_WINDOW_ENABLED => done(self.describe_remote(tid, hwnd).is_some_and(|i| i.style & WS_DISABLED == 0)),
            ORD_QUERY_WINDOW_ULONG => {
                let index = arg(8) as i32;
                let value = self.value_remote(tid, hwnd, WinCall::Word { index, size: 4 });
                // Another program's queue: its handle there, with the
                // program's slot, so that it names no queue of this one's
                // (`WinPostQueueMsg`).
                let slot = if index == QWL_HMQ && value != 0 { hwnd & super::pm_types::HWND_SLOT_MASK } else { 0 };
                ApiResult::Normal(value | slot)
            }
            ORD_QUERY_WINDOW_USHORT => {
                ApiResult::Normal(self.value_remote(tid, hwnd, WinCall::Word { index: arg(8) as i32, size: 2 }))
            }
            ORD_QUERY_WINDOW => {
                let code = arg(8) as i32;
                if !(QW_NEXT..=QW_FRAMEOWNER).contains(&code) {
                    return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
                }
                ApiResult::Normal(self.value_remote(tid, hwnd, WinCall::Query { code }))
            }
            ORD_QUERY_CLASS_NAME => {
                let (cch_max, pch) = (arg(8) as i32, ptr(12));
                let Some(i) = self.describe_remote(tid, hwnd) else { return done(false) };
                if cch_max <= 0 || pch.is_null() { return self.pm_fail(tid, PMERR_INVALID_STRING_PARM); }
                ApiResult::Normal(self.write_text(tid, &i.class, cch_max as usize, pch))
            }
            ORD_SET_WINDOW_POS => {
                let (x, y, cx, cy) = bound_window_geometry(arg(12) as i32, arg(16) as i32, arg(20) as i32,
                                                           arg(24) as i32);
                let call = WinCall::SetPos { behind: arg(8), x, y, cx, cy, fl: arg(28) };
                if call.expires() {
                    return ApiResult::Normal(self.value_remote(tid, hwnd, call));
                }
                // A state change: the frame's client is asked first, and
                // this thread waits for that as for a send.
                match self.remote_wait(tid, ORD_SET_WINDOW_POS, hwnd, call) {
                    Err(r) => r,
                    Ok(Some(WinReply::Value(v))) => ApiResult::Normal(v),
                    Ok(_) => self.pm_fail(tid, PMERR_INVALID_HWND),
                }
            }
            ORD_SHOW_WINDOW => ApiResult::Normal(self.value_remote(tid, hwnd, WinCall::Show { show: arg(8) != 0 })),
            ORD_SET_ACTIVE_WINDOW => ApiResult::Normal(self.value_remote(tid, hwnd, WinCall::Activate)),
            _ => unreachable!("ordinal {ordinal} is in REMOTE_CALLS"),
        }
    }

    /// Make `call` (of PMWIN API `ordinal`) on another program's window and
    /// wait for its answer without a time limit (see [`Self::remote_batch`]).
    fn remote_wait(&self, tid: u32, ordinal: u32, hwnd: u32, call: WinCall) -> Result<Option<WinReply>, ApiResult> {
        self.remote_batch(tid, ordinal, vec![(hwnd, call)]).map(|r| r.into_iter().next().flatten())
    }

    /// Whether thread `tid`'s API call goes on with the calls it was
    /// waiting for (made again after running a message sent to it), so
    /// that it must not prepare them again.
    pub(super) fn remote_resuming(&self, tid: u32) -> bool {
        self.shared.window_mgr.lock_or_recover().remote_sends.resuming(tid)
    }

    /// Make `calls` (window, call) of PMWIN API `ordinal` on other
    /// programs' windows one after the other, each waited for without a
    /// time limit, running the messages other programs send to this
    /// thread's queue meanwhile (module comment): `Ok` with an answer per
    /// call (`None`: none came), or `Err` with the result the API returns
    /// now — a chain running a message sent to this thread, after which
    /// the API is made again and goes on with the same calls (whatever
    /// `calls` it then passes).
    pub(super) fn remote_batch(&self, tid: u32, ordinal: u32, calls: Vec<(u32, WinCall)>)
        -> Result<Vec<Option<WinReply>>, ApiResult> {
        let Some(link) = self.shared.desktop_link.get() else { return Ok(vec![None; calls.len()]) };
        let (hmq, wait) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(tid);
            let wait = hmq.and_then(|h| wm.get_mq(h)).map(|mq| {
                let q = mq.lock_or_recover();
                (Arc::clone(&q.cond), Arc::clone(&q.lock))
            });
            if !wm.remote_sends.resumed(tid) {
                wm.remote_sends.begin(tid, calls);
            }
            (hmq, wait)
        };
        // An answer wakes the thread where it waits: its queue.
        let wake = wait.clone().map(|(cond, lock)| -> CallWaker {
            Arc::new(move || {
                let _g = lock.lock_or_recover();
                cond.notify_all();
            })
        });
        loop {
            // The call waited for, or the next one to make.
            let (current, next) = {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                match wm.remote_sends.top(tid) {
                    Some(b) => (b.current, if b.current.is_none() { b.rest.pop_front() } else { None }),
                    None => return Ok(Vec::new()),
                }
            };
            let id = match (current, next) {
                (Some(id), _) => id,
                (None, None) => return Ok(self.shared.window_mgr.lock_or_recover().remote_sends.end(tid)),
                (None, Some((hwnd, call))) => {
                    let id = link.begin_call(hwnd, call, wake.clone());
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let Some(b) = wm.remote_sends.top(tid) else { return Ok(Vec::new()) };
                    match id {
                        Some(id) => { b.current = Some(id); id }
                        None => { b.replies.push(None); continue; }
                    }
                }
            };
            let state = match wait {
                Some(_) => link.poll_call(id),
                None => link.wait_call(id, SEND_WAIT_SLICE),
            };
            let reply = match state {
                CallState::Answered(r) => Some(Some(r)),
                CallState::Gone => Some(None),
                CallState::Waiting => None,
            };
            if let Some(reply) = reply {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if let Some(b) = wm.remote_sends.top(tid) {
                    b.current = None;
                    b.replies.push(reply);
                }
                continue;
            }
            // Messages sent to this thread meanwhile run first.
            if let Some(s) = hmq.and_then(|h| self.shared.window_mgr.lock_or_recover().take_sent(h)) {
                return Err(self.run_sent(tid, s, AfterSent::Resume(ordinal)));
            }
            if self.stop_or_restart() {
                link.abandon_call(id);
                return Ok(self.shared.window_mgr.lock_or_recover().remote_sends.end(tid));
            }
            if let Some((cond, lock)) = &wait {
                let g = lock.lock_or_recover();
                let _ = cond.wait_timeout(g, SEND_WAIT_SLICE);
            }
        }
    }

    /// Run message `s` from another program on thread `tid`: a chain
    /// calling the send hooks of the window's queue and its procedure (or
    /// the built-in handling) — or, for a state change, the client's
    /// `WM_MINMAXFRAME` —, then answering and going on as `after` says.
    pub(super) fn run_sent(&self, tid: u32, s: SentMessage, after: AfterSent) -> ApiResult {
        let (steps, finish) = match s.kind {
            SentKind::Own { send } => return self.run_own_sent(tid, send, after),
            SentKind::Placed => (self.placed_steps(s.hwnd), SentFinish::Refused),
            SentKind::Message { msg, mp1, mp2 } => {
                // A frame not subclassed: its frame control, or the
                // client it passes the message to (round nine P2).
                let (proc_addr, hmq, to) = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    let (proc_addr, to) = wm.message_route(s.hwnd, msg, mp1 as u32);
                    (proc_addr, wm.get_window(s.hwnd).map_or(0, |w| w.hmq), to)
                };
                // Whole to a WE program's send hooks, the low halves to a
                // 32-bit program's (round nine W3).
                let mut steps = if hmq != 0 {
                    self.send_hook_steps(tid, hmq, (s.hwnd, msg), (mp1, mp2), true)
                } else {
                    Vec::new()
                };
                // A built-in window follows only pointers that mean
                // something here (pm_foreign.rs).
                let step = if proc_addr == 0 { self.foreign_step(to, msg, mp1, mp2) }
                           else { Some(CallStep::send_whole(proc_addr, to, msg, mp1, mp2)) };
                let finish = if step.is_some() { SentFinish::Reply } else { SentFinish::Refused };
                steps.extend(step);
                (steps, finish)
            }
            SentKind::MinMax { op, target } => {
                let (client, proc_addr) = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    let client = wm.frame_msg_target(s.hwnd);
                    (client, wm.get_window(client).map_or(0, |w| w.pfn_wp))
                };
                // WM_MINMAXFRAME(PSWP, 0): the SWP below the caller's stack.
                let steps = if proc_addr == 0 { Vec::new() } else {
                    vec![super::pm_send::minmax_step(proc_addr, client, s.hwnd, op, target)]
                };
                (steps, SentFinish::MinMax { op, target })
            }
            SentKind::Drag { msg, pdinfo, x, y } => {
                let local = self.shared.window_mgr.lock_or_recover().window_under(x, y)
                    .filter(|w| w.0 == s.hwnd).map_or((0, 0), |w| (w.1, w.2));
                let steps = self.drag_step(s.hwnd, msg, pdinfo, (x, y), local, false).into_iter().collect();
                if s.id.is_none() { self.shared.window_mgr.lock_or_recover().drag.late_leave_runs(pdinfo); }
                (steps, SentFinish::Drag { msg, pdinfo })
            }
            SentKind::HostDrop { drop, x, y, stage, pdinfo } => {
                use super::pm_drag::{HOST_DROP_DROP, HOST_DROP_OVER};
                let pdinfo = if stage == HOST_DROP_OVER { self.host_drop_draginfo(tid, drop, (x, y)) } else { pdinfo };
                let msg = match stage {
                    HOST_DROP_OVER => DM_DRAGOVER,
                    HOST_DROP_DROP => super::pm_drag::DM_DROP,
                    _ => super::pm_drag::DM_DRAGLEAVE,
                };
                let local = self.shared.window_mgr.lock_or_recover().window_under(x, y)
                    .filter(|w| w.0 == s.hwnd).map_or((0, 0), |w| (w.1, w.2));
                let steps = if pdinfo == 0 { Vec::new() } else {
                    self.drag_step(s.hwnd, msg, pdinfo, (x, y), local, false).into_iter().collect()
                };
                (steps, SentFinish::HostDrop { stage, pdinfo, x, y })
            }
            SentKind::LazyDrag { stage, pdinfo, x, y, op } => {
                let steps = self.lazy_drag_step(s.hwnd, stage, pdinfo, (x, y), op).into_iter().collect();
                (steps, SentFinish::LazyDrag { stage, pdinfo, x, y })
            }
        };
        let calls = steps.len() as u32;
        let mut chain = CallChain::new(tid, steps, false,
                                       ChainThen::AnswerSent { id: s.id, hwnd: s.hwnd, after, finish, calls });
        // WinInSendMsg is TRUE while the procedure runs.
        chain.inter_thread_send = true;
        self.start_chain(chain)
    }

    /// The chain of a [`SentMessage`] for window `hwnd` is done (`calls`:
    /// how many calls it was to make): answer — with the procedure's result,
    /// `Failed` when it was not called because the window is gone; after a
    /// state change, which is made unless the client said TRUE, TRUE — and
    /// say how the thread goes on.
    pub(super) fn sent_done(&self, id: Option<u64>, hwnd: u32, after: AfterSent, finish: SentFinish, calls: u32,
                            chain: &CallChain) -> ChainEnd {
        let complete = chain.results.len() == calls as usize;
        if let SentFinish::Own { send } = finish {
            use super::pm_send::OwnAnswer;
            self.answer_own(send, if complete && calls > 0 {
                OwnAnswer { taken: true, wide: chain.last_wide, value: chain.last, error: 0, block: chain.blocks.last().cloned().unwrap_or_default() }
            } else { OwnAnswer::gone() });
            return self.after_sent(chain.tid, after);
        }
        let reply = match finish {
            // Past 32 bits, a WE procedure's result goes whole (round
            // nine W2).
            SentFinish::Reply if complete && calls > 0 => send_reply(chain.last, chain.last_wide),
            SentFinish::Reply | SentFinish::Refused => WinReply::Failed,
            SentFinish::Drag { msg, .. } if complete && calls > 0 => {
                if msg == DM_DRAGOVER { self.container_drag_reply(hwnd, chain.last); }
                WinReply::Value(chain.last)
            }
            SentFinish::Drag { msg, .. } => no_drop(msg),
            SentFinish::HostDrop { stage, pdinfo, x, y } => {
                let took_part = complete && calls > 0;
                let reply = if took_part { chain.last } else { DOR_NEVERDROP };
                self.host_drop_step_done(hwnd, stage, pdinfo, (x, y), reply, took_part);
                WinReply::Value(reply)
            }
            SentFinish::LazyDrag { stage, pdinfo, x, y } => {
                let took_part = complete && calls > 0;
                let reply = if took_part { chain.last } else { DOR_NEVERDROP };
                self.lazy_drag_step_done(hwnd, stage, pdinfo, (x, y), reply, took_part);
                WinReply::Value(reply)
            }
            SentFinish::MinMax { op, target } => {
                if calls == 0 || !complete || chain.last == 0 {
                    self.shared.window_mgr.lock_or_recover().finish_minmax(hwnd, op, target);
                }
                WinReply::Value(1)
            }
            SentFinish::Own { .. } => WinReply::Failed, // answered above
        };
        self.answer_sent(id, finish, reply);
        self.after_sent(chain.tid, after)
    }

    /// How thread `tid` goes on after a message sent to it.
    pub(super) fn after_sent(&self, tid: u32, after: AfterSent) -> ChainEnd {
        match after {
            AfterSent::Rerun(ordinal) => ChainEnd::Rerun(ordinal),
            AfterSent::Resume(ordinal) => {
                self.shared.window_mgr.lock_or_recover().remote_sends.mark_resume(tid);
                ChainEnd::Rerun(ordinal)
            }
            AfterSent::ModalLoop { dlg_proc, hwnd_dlg, hmq } => ChainEnd::ModalLoop { dlg_proc, hwnd_dlg, hmq, msg: None },
            AfterSent::Drag => self.drag_after_sent(),
            AfterSent::Chain => self.unpark_chain(tid).map_or(ChainEnd::Return(0), ChainEnd::Next),
            AfterSent::SemWait(ordinal) => {
                self.resume_sem_wait(tid);
                ChainEnd::Rerun(ordinal)
            }
        }
    }

    /// Answer message `id`, run as `finish` says; one of this program's own
    /// (`None`) has nobody waiting.
    fn answer_sent(&self, id: Option<u64>, finish: SentFinish, reply: WinReply) {
        if let SentFinish::Own { send } = finish { return self.answer_own(send, super::pm_send::OwnAnswer::gone()); }
        match (id, self.shared.desktop_link.get()) {
            (Some(id), Some(link)) => {
                // What the window changed in another program's DRAGTRANSFER
                // goes back before the answer (round nine follow-ups).
                self.mirror_back();
                link.answer(id, reply);
            }
            (None, _) if let SentFinish::Drag { msg: super::pm_drag::DM_DRAGLEAVE, pdinfo } = finish => self.late_leave_done(pdinfo),
            _ => {}
        }
    }

    /// An exception left the calls of a [`SentMessage`] for window `hwnd`
    /// (`callback_leave.rs`): a send is answered as failed, a frame keeps
    /// its state, and a drag's step is over as if the window had answered
    /// that it takes no drop.
    pub(super) fn sent_left(&self, id: Option<u64>, hwnd: u32, finish: SentFinish) {
        let reply = match finish {
            SentFinish::Reply | SentFinish::Refused | SentFinish::MinMax { .. } | SentFinish::Own { .. } => WinReply::Failed,
            SentFinish::Drag { msg, .. } => {
                if msg == DM_DRAGOVER { self.container_drag_reply(hwnd, DOR_NEVERDROP); }
                no_drop(msg)
            }
            SentFinish::HostDrop { stage, pdinfo, x, y } => {
                self.host_drop_step_done(hwnd, stage, pdinfo, (x, y), DOR_NEVERDROP, true);
                WinReply::Value(DOR_NEVERDROP)
            }
            SentFinish::LazyDrag { stage, pdinfo, x, y } => {
                self.lazy_drag_step_done(hwnd, stage, pdinfo, (x, y), DOR_NEVERDROP, true);
                WinReply::Value(DOR_NEVERDROP)
            }
        };
        self.answer_sent(id, finish, reply);
    }

    /// An exception left thread `tid`'s own call to another program, thrown
    /// by a message it ran while it waited: the call is given up. Its
    /// answer, when it comes, is dropped, and what it had still to ask of
    /// other windows is not asked.
    pub(super) fn own_send_left(&self, tid: u32) {
        let waiting = self.shared.window_mgr.lock_or_recover().remote_sends.give_up(tid);
        if let (Some(id), Some(link)) = (waiting, self.shared.desktop_link.get()) { link.abandon_call(id); }
    }

    /// Ask window `ask.hwnd` `WM_HITTEST` for the pointer event at the head
    /// of the input queue (`pm_input.rs`), then go on as `after` says.
    pub(super) fn hit_test_chain(&self, tid: u32, ask: super::pm_input::HitAsk, after: AfterSent) -> ApiResult {
        let pfn = self.shared.window_mgr.lock_or_recover().get_window(ask.hwnd).map_or(0, |w| w.pfn_wp);
        let steps = if pfn == 0 { Vec::new() } else {
            vec![CallStep::send(pfn, ask.hwnd, super::pm_input::WM_HITTEST, ask.mp1, 0)]
        };
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::HitTest { hwnd: ask.hwnd, after }))
    }

    /// The `WM_HITTEST` of [`Self::hit_test_chain`] returned: its answer
    /// (`HT_NORMAL` when the window went first) steers the pointer event.
    pub(super) fn hit_test_done(&self, hwnd: u32, after: AfterSent, chain: &CallChain) -> ChainEnd {
        let answer = if chain.results.is_empty() { super::pm_input::HT_NORMAL } else { chain.last as i32 };
        let alarm = self.shared.window_mgr.lock_or_recover().hit_test_answered(hwnd, answer);
        if alarm { self.win_alarm(chain.tid, super::constants::HWND_DESKTOP, super::constants::WA_ERROR); }
        match after {
            AfterSent::Resume(ordinal) => ChainEnd::Rerun(ordinal),
            after => self.after_sent(chain.tid, after),
        }
    }

    /// The next message from another program waiting in queue `hmq`.
    pub(super) fn take_sent(&self, hmq: u32) -> Option<SentMessage> {
        self.shared.window_mgr.lock_or_recover().take_sent(hmq)
    }

    /// Answer `Failed` to messages from other programs that will not run
    /// (their queue went away).
    pub(super) fn refuse_sent(&self, messages: Vec<SentMessage>) {
        for s in messages {
            match (s.id, s.kind) {
                (Some(id), _) => if let Some(link) = self.shared.desktop_link.get() { link.answer(id, WinReply::Failed); },
                // The DRAGINFO it named may go.
                (None, SentKind::Drag { msg: super::pm_drag::DM_DRAGLEAVE, pdinfo, .. }) => self.late_leave_done(pdinfo),
                (None, SentKind::Own { send }) => self.answer_own(send, super::pm_send::OwnAnswer::gone()),
                (None, SentKind::HostDrop { drop, x, y, stage, pdinfo }) => {
                    self.shared.window_mgr.lock_or_recover().drag.host_drops.remove(&drop);
                    self.host_drop_step_done(s.hwnd, stage, pdinfo, (x, y), 0, false);
                }
                (None, _) => {}
            }
        }
    }

    /// Thread `tid` ended: forget the sends it waited for.
    pub(super) fn forget_remote_sends(&self, tid: u32) {
        let ids = self.shared.window_mgr.lock_or_recover().remote_sends.forget_thread(tid);
        if let Some(link) = self.shared.desktop_link.get() {
            for id in ids {
                link.abandon_call(id);
            }
        }
    }

    /// The description of this program's window `hwnd` for another program.
    fn describe_window(&self, hwnd: u32) -> Option<WindowInfo> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(hwnd)?;
        let coord = |v: i32| v.clamp(-MAX_COORD, MAX_COORD);
        Some(WindowInfo {
            pid: self.shared.process_id(),
            tid: wm.window_thread(hwnd).unwrap_or(super::threads::MAIN_TID),
            parent: w.parent,
            owner: w.owner,
            style: (w.style & !WS_VISIBLE) | if w.visible { WS_VISIBLE } else { 0 },
            id: w.id,
            x: coord(w.x),
            y: coord(w.y),
            cx: coord(w.cx),
            cy: coord(w.cy),
            swp_fl: wm.query_swp_flags(hwnd),
            showing: wm.is_window_visible(hwnd),
            class: wm.public_class_name(hwnd).unwrap_or_else(|| w.class_name.clone()),
            // A password field's text stays in its program (code review:
            // another program, a package's too, read it here).
            text: wm.get_window(wm.text_window(hwnd)).filter(|t| !super::pm_controls::unreadable(t))
                .map(|t| t.text.clone()).unwrap_or_default(),
        })
    }

    /// `WinSetWindowPos` made by another program (call `id`) on this
    /// program's window: the answer, or `None` when a state change waits
    /// for the frame's thread to ask its client (module comment).
    #[allow(clippy::too_many_arguments)]
    fn set_pos_for_other(&self, id: u64, hwnd: u32, behind: u32, x: i32, y: i32, cx: i32, cy: i32, fl: u32)
        -> Option<WinReply> {
        // The geometry is bounded in set_window_pos (pm_frame.rs).
        // The insert-behind window must be one of ours (or HWND_TOP / BOTTOM).
        let behind = if behind == HWND_TOP || behind == HWND_BOTTOM
            || self.shared.window_mgr.lock_or_recover().is_window(behind) { behind } else { 0 };
        let Some((op, target)) = self.set_window_pos(hwnd, behind, x, y, cx, cy, fl) else {
            return Some(WinReply::Value(1));
        };
        let wm = self.shared.window_mgr.lock_or_recover();
        let s = SentMessage { id: Some(id), hwnd, kind: SentKind::MinMax { op, target } };
        let asked = wm.get_window(hwnd).map(|w| w.hmq).filter(|&q| q != 0).is_some_and(|q| wm.queue_sent(q, s));
        drop(wm);
        if asked {
            return None;
        }
        // No thread to ask: changed at once.
        self.shared.window_mgr.lock_or_recover().finish_minmax(hwnd, op, target);
        Some(WinReply::Value(1))
    }

    /// The children of this program's window `hwnd` (at its slot address:
    /// its windows on the desktop), top first.
    fn children_top_first(&self, hwnd: u32) -> Vec<u32> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let parent = if hwnd & !super::pm_types::HWND_SLOT_MASK == 0 { HWND_DESKTOP } else { hwnd };
        let mut v = wm.child_windows(parent);
        v.reverse();
        v.truncate(MAX_HANDLES);
        v
    }

    /// `WinBroadcastMsg(HWND_DESKTOP, …)` from another program on this
    /// program's windows (module comment): posted, or queued for their
    /// threads without an answer.
    fn broadcast_for_other(&self, msg: u32, mp1: u64, mp2: u64, fl: u32) -> WinReply {
        use super::pm_message::{BMSG_ALL, BMSG_DESCENDANTS, BMSG_FRAMEONLY, BMSG_POSTQUEUE, BMSG_SEND};
        if fl & !BMSG_ALL != 0 {
            return WinReply::Failed;
        }
        let wm = self.shared.window_mgr.lock_or_recover();
        if fl & BMSG_POSTQUEUE != 0 {
            let queues: Vec<u32> = wm.msg_queues.keys().copied().collect();
            for q in queues {
                wm.post_wide_to_queue(q, 0, msg, mp1, mp2);
            }
            return WinReply::Value(1);
        }
        let targets = wm.broadcast_targets(HWND_DESKTOP, fl & BMSG_DESCENDANTS != 0, fl & BMSG_FRAMEONLY != 0);
        for h in targets {
            if fl & BMSG_SEND != 0 {
                let q = wm.get_window(h).map_or(0, |w| w.hmq);
                if q != 0 {
                    wm.queue_sent(q, SentMessage::message(None, h, msg, mp1, mp2));
                }
            } else if let Some(q) = wm.find_hmq_for_hwnd(h) && super::pm_foreign::post_taken(&wm, h, msg, mp1, mp2) {
                let (a, b) = for_window(&wm, h, mp1, mp2);
                wm.post_wide_to_queue(q, h, msg, a, b);
            }
        }
        WinReply::Value(1)
    }

    /// `WinSwitchToProgram` for another program's frame `hwnd`: shown and
    /// activated, as for a frame of this program.
    pub(super) fn switch_to_other_program(&self, hwnd: u32) -> bool {
        super::pm_switch::switch_to_other_program(&self.shared, hwnd)
    }

    /// Report a change of this program's active frame, and the frames the
    /// call raised or lowered, to the desktop server and wait until it took
    /// them (ADR-0108): after every API call, so that the server has them
    /// before the program does anything else (a program that activates or
    /// shows a frame and then tells another program so through shared
    /// memory must not be overtaken by that program's changes). The server
    /// answers with the session's active frame.
    pub(crate) fn report_activation(&self) {
        let Some(link) = self.shared.desktop_link.get() else { return };
        // Switch-list entries the window manager kept go first, and their
        // retitles, without its lock (pm_switch.rs).
        super::pm_switch::send_switch_notes(&self.shared);
        let report = self.shared.window_mgr.lock_or_recover().take_report();
        let Some(report) = report else { return };
        if let Some(WinReply::Value(active)) = link.call(SERVER_ADDRESS, report) {
            self.shared.window_mgr.lock_or_recover().session_active = active;
        }
    }

    /// `text` is the clipboard's (`CF_TEXT`), from an API call
    /// (`WinSetClipbrdData`, a control's Copy or Cut). With a desktop
    /// server the call waits for it to take the text, so another program
    /// told of the change by other means reads it (ADR-0108 addendum
    /// 2026-12-15); without one the GUI thread puts it on the host's
    /// clipboard. Not under the window manager's lock.
    ///
    /// `handle` is the guest's `CF_TEXT` handle holding it (0: none, a
    /// control's Copy or Cut). The text and its handle are recorded at
    /// once, after the server took the text (round eight R4): recorded
    /// apart, another thread's `WinOpenClipbrd` between them could pair the
    /// handle with the older text it fetched.
    pub(super) fn clipboard_put(&self, text: String, handle: u32) {
        // As the desktop protocol carries it (code review: a longer text
        // came back cut and looked changed, dropping the program's handle).
        let text = crate::desktop::proto::cut_text(&text, crate::desktop::proto::MAX_TEXT).to_string();
        // A package's process that is not active is refused, and keeps the
        // text to itself, as before: the serial it knows stays.
        let serial = self.shared.desktop_link.get()
            .and_then(|link| link.call(SERVER_ADDRESS, WinCall::ClipboardSet { text: text.clone() }))
            .and_then(|r| if let WinReply::Value(s) = r { Some(s) } else { None });
        let gui = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if let Some(s) = serial { (wm.clipboard_serials.0, wm.clipboard_own.0) = (s, s); }
            wm.clipboard_text = text.clone();
            wm.clipboard.insert(CF_TEXT, handle);
            wm.gui_tx.clone()
        };
        // The GUI thread remembers it as its own (and, without a server,
        // puts it on the host's clipboard).
        if let Some(tx) = gui { let _ = tx.send(GUIMessage::SetClipboardText(text)); }
    }

    /// `WinOpenClipbrd`: what another program changed on the session's
    /// clipboard since this process last set or read it, read now (round
    /// ten K2): the text and the metafile each only when its serial moved,
    /// and a change of either seen by the clipboard viewer at
    /// `WinCloseClipbrd`. Without a server, or when it refuses, nothing.
    /// The formats this process alone knows go with another program's
    /// change, which is told by `clipboard_own`: a serial forgotten to have
    /// the text read again is none (they went when a package's window became
    /// active, before 0.8.0 came out). Not under the window manager's lock.
    pub(super) fn clipboard_catch_up(&self) {
        let Some(link) = self.shared.desktop_link.get() else { return };
        let own = self.shared.window_mgr.lock_or_recover().clipboard_own;
        let Some(WinReply::Serials { text, metafile }) = link.call(SERVER_ADDRESS, WinCall::ClipboardSerials) else { return };
        let known = self.shared.window_mgr.lock_or_recover().clipboard_serials;
        // A format read again only when it moved; a read that failed (the
        // server refused, the call timed out) or a metafile not made now
        // (no room) keeps the old serial, so the next open tries again.
        let text_read = known.0 == text || self.clipboard_fetch();
        let metafile_read = known.1 == metafile || self.clipboard_fetch_metafile();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let (serials, changed) = caught_up(known, (text, metafile), text_read, metafile_read);
        wm.clipboard_serials = serials;
        // (Another thread may have set the clipboard since the server
        // answered.)
        if (text, metafile) != own && (text, metafile) != wm.clipboard_own {
            wm.clipboard_own = (text, metafile);
            wm.clipboard_drop_own_formats();
        }
        if changed { wm.clipboard_changed = true; }
    }

    /// Read the session's clipboard text from the desktop server, before a
    /// call reads the clipboard (`WinOpenClipbrd`, a control's Paste): what
    /// another program put there has arrived by the time it does. A text
    /// that changed leaves no guest `CF_TEXT` handle holding it. Nothing
    /// without a server, or when it refuses (a package's process that is
    /// not active). Whether the server answered. Not under the window
    /// manager's lock.
    ///
    /// A text that changed here, outside `clipboard_catch_up`'s count,
    /// forgets the text's serial: another thread may have recorded a newer
    /// one meanwhile, for a text this older one now hides (code review of
    /// round ten), so the next open reads the text again.
    pub(super) fn clipboard_fetch(&self) -> bool {
        let Some(link) = self.shared.desktop_link.get() else { return true };
        let Some(WinReply::Clipboard(text)) = link.call(SERVER_ADDRESS, WinCall::ClipboardGet) else { return false };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if wm.clipboard_text != text {
            wm.clipboard_text = text;
            wm.clipboard.insert(CF_TEXT, 0);
            wm.clipboard_serials.0 = 0;
        }
        true
    }

    /// `WinQueryClipbrdData(CF_TEXT)` on thread `tid`: the program's own
    /// handle when it put the text there; for text another program or the
    /// host put there (a `CF_TEXT` handle of 0), a block of this process's
    /// holding it, NUL-terminated in the thread's code page, as OS/2 hands
    /// a `CFI_POINTER` object to its reader (round eight P4, ADR-0108
    /// addendum). The block is Warpine's (the program cannot free it) and
    /// is freed when the next one replaces it. 0 for an empty clipboard,
    /// or when the text changed while the block was made.
    pub(crate) fn clipboard_text_handle(&self, tid: u32) -> u32 {
        let (text, old) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            match wm.clipboard.get(&CF_TEXT) {
                Some(&0) if !wm.clipboard_text.is_empty() => (wm.clipboard_text.clone(), wm.clipboard_given.take()),
                Some(&h) => return h,
                None => return 0,
            }
        };
        if let Some(b) = old { self.shared.mem_mgr.lock_or_recover().free(b); }
        let mut bytes = super::codepage::cp_encode(&text, self.thread_codepage(tid));
        bytes.push(0);
        let Ok(len) = u32::try_from(bytes.len()) else { return 0 };
        let Some(buf) = self.shared.mem_mgr.lock_or_recover().alloc_kept(len) else { return 0 };
        // Recorded unless another thread recorded a block for the same text
        // meanwhile: then that one is the handle (code review 2026-12-16:
        // the second reader answered 0, an empty clipboard).
        let recorded = if self.guest_write_bytes(buf, &bytes).is_none() { Err(0) } else {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let now = wm.clipboard.get(&CF_TEXT).copied();
            if now == Some(0) && wm.clipboard_text == text {
                wm.clipboard.insert(CF_TEXT, buf);
                wm.clipboard_given = Some(buf);
                Ok(buf)
            } else {
                match now {
                    Some(h) if h != 0 && wm.clipboard_given == Some(h) && wm.clipboard_text == text => Err(h),
                    _ => Err(0),
                }
            }
        };
        match recorded {
            Ok(buf) => buf,
            Err(other) => {
                self.shared.mem_mgr.lock_or_recover().free(buf);
                other
            }
        }
    }

    /// The slots of the other programs on the session's desktop (none
    /// without a desktop server).
    pub(super) fn other_programs(&self) -> Vec<u32> {
        let Some(link) = self.shared.desktop_link.get() else { return Vec::new() };
        match link.call(SERVER_ADDRESS, WinCall::Clients) {
            Some(WinReply::Handles(slots)) => slots.into_iter().filter(|&s| s != link.slot).collect(),
            _ => Vec::new(),
        }
    }

    /// `WinPostQueueMsg` to queue `hmq` of another program, as
    /// `WinQueryWindowULong(QWL_HMQ)` of a window there gave it.
    pub(super) fn post_to_other_queue(&self, hmq: u32, msg: u32, mp1: u64, mp2: u64) -> bool {
        use super::pm_types::{HWND_LOCAL_MASK, HWND_SLOT_MASK};
        let call = WinCall::PostQueue { hmq: hmq & HWND_LOCAL_MASK, msg, mp1, mp2 };
        matches!(self.shared.desktop_link.get().and_then(|l| l.call(hmq & HWND_SLOT_MASK, call)), Some(WinReply::Value(1)))
    }

    /// `WinBroadcastMsg(HWND_DESKTOP, …)` (or `BMSG_POSTQUEUE`) to the other
    /// programs' windows (module comment).
    pub(super) fn broadcast_to_others(&self, msg: u32, mp1: u64, mp2: u64, fl: u32) {
        let Some(link) = self.shared.desktop_link.get() else { return };
        for slot in self.other_programs() {
            link.call(slot_address(slot), WinCall::Broadcast { msg, mp1, mp2, fl });
        }
    }

    /// The children of another program's window `hwnd` (or, at a slot
    /// address, its windows on the desktop), top first.
    /// `None` when the window is gone or does not answer.
    pub(super) fn remote_children(&self, hwnd: u32) -> Option<Vec<u32>> {
        match self.shared.desktop_link.get().and_then(|l| l.call(hwnd, WinCall::Children)) {
            Some(WinReply::Handles(hs)) => Some(hs),
            _ => None,
        }
    }

    /// `WinQueryWindow` among the main windows: the topmost or bottommost
    /// of the desktop, or the one below or above `hwnd`; 0 for none.
    pub(super) fn query_main_window(&self, hwnd: u32, code: i32) -> u32 {
        use super::constants::{QW_BOTTOM, QW_NEXT, QW_NEXTTOP, QW_PREV, QW_PREVTOP, QW_TOP};
        if matches!(code, QW_NEXTTOP | QW_PREVTOP) {
            let main = self.desktop_windows();
            return self.shared.window_mgr.lock_or_recover().owner_order_beside(&main, hwnd, code == QW_NEXTTOP);
        }
        if !matches!(code, QW_TOP | QW_BOTTOM | QW_NEXT | QW_PREV) { return 0; }
        let windows = self.desktop_windows();
        let at = || windows.iter().position(|&h| h == hwnd);
        match (code, super::pm_message::is_desktop(hwnd)) {
            (QW_TOP, true) => windows.first(),
            (QW_BOTTOM, true) => windows.last(),
            (QW_NEXT, false) => at().and_then(|i| windows.get(i + 1)),
            (QW_PREV, false) => at().and_then(|i| windows.get(i.checked_sub(1)?)),
            _ => None,
        }.copied().unwrap_or(0)
    }

    /// The windows on the session's desktop, top first: this program's and
    /// the other programs', frames in the session's stacking order, then
    /// each program's other windows in its own order.
    pub(super) fn desktop_windows(&self) -> Vec<u32> {
        let own = self.children_top_first(0);
        let Some(link) = self.shared.desktop_link.get() else { return own };
        let stacking = match link.call(SERVER_ADDRESS, WinCall::Stacking) {
            Some(WinReply::Handles(hs)) => hs,
            _ => Vec::new(),
        };
        let mut lists = vec![own];
        lists.extend(self.other_programs().into_iter().map(|s| self.remote_children(slot_address(s)).unwrap_or_default()));
        merge_by_stacking(&stacking, &lists)
    }
}

impl Responder for Loader {
    /// The server's word on activation, taken by the link's reader thread
    /// in order with the answers to this program's calls (ADR-0108).
    fn take_activation(&self, msg: &ServerMsg) -> bool {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        match *msg {
            ServerMsg::Deactivate { frame, new_active, seq } => wm.deactivate_frame(frame, new_active, seq),
            ServerMsg::Active { frame } => wm.session_active = frame,
            ServerMsg::SystemModal { window } => wm.system_modal.session = window,
            ServerMsg::SystemModalEnded => wm.system_modal.let_go = true,
            ServerMsg::WorkArea { x, y, width, height, taskbar } => {
                let first = wm.session_work_area.is_none();
                wm.session_work_area = Some((x, y, width, height));
                wm.session_taskbar = taskbar;
                // Frames placed before the work area was known move into it.
                if first { wm.place_default_frames_again(); }
            }
            ServerMsg::SwitchChanged => wm.switch_list_changed(),
            _ => return false,
        }
        true
    }

    /// A call another program makes on window `hwnd` of this one: only on
    /// windows of this program's slot that exist. A sent message is queued
    /// for the window's thread, which answers it later.
    fn answer(&self, id: u64, hwnd: u32, call: &WinCall) -> Option<WinReply> {
        // This thread makes API calls for other programs: what they change
        // in the stacking or activation is reported before the answer goes
        // back, on the same link, so the server takes it before the caller
        // goes on (ADR-0108).
        super::pm_types::set_api_thread(true);
        let reply = self.answer_call(id, hwnd, call);
        super::pm_switch::send_switch_notes(&self.shared);
        let report = self.shared.window_mgr.lock_or_recover().take_report();
        if let (Some(report), Some(link)) = (report, self.shared.desktop_link.get()) {
            link.notify(SERVER_ADDRESS, report);
        }
        reply
    }
}

impl Loader {
    /// A call another program makes on window `hwnd` of this one (see
    /// [`Responder::answer`]).
    fn answer_call(&self, id: u64, hwnd: u32, call: &WinCall) -> Option<WinReply> {
        let (in_slot, exists) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.handle_slot.is_some_and(|s| handle_in_slot(hwnd, s)), wm.is_window(hwnd))
        };
        // The program as a whole: its slot address.
        let whole = in_slot && wm_slot_address(hwnd);
        match *call {
            WinCall::Children if whole || (in_slot && exists) => {
                return Some(WinReply::Handles(self.children_top_first(hwnd)));
            }
            WinCall::Broadcast { msg, mp1, mp2, fl } if whole => {
                return Some(self.broadcast_for_other(msg, mp1, mp2, fl));
            }
            WinCall::PostQueue { hmq, msg, mp1, mp2 } => {
                let posted = whole && self.shared.window_mgr.lock_or_recover().post_wide_to_queue(hmq, 0, msg, mp1, mp2);
                return Some(if posted { WinReply::Value(1) } else { WinReply::Failed });
            }
            WinCall::DdeTargets if whole => {
                let hwnds = self.shared.window_mgr.lock_or_recover().dde_targets();
                return Some(WinReply::Windows { pid: self.shared.process_id(), hwnds });
            }
            _ if !(in_slot && exists) => return Some(WinReply::Failed),
            WinCall::Send { msg, mp1, mp2 } => {
                // A DRAGTRANSFER of the other width, copied at this one's;
                // a DDEINIT of the other width, rewritten at this one's.
                let mp1 = self.transfer_for_receiver(msg, mp1);
                self.ddeinit_for_receiver(msg, mp2);
                let wm = self.shared.window_mgr.lock_or_recover();
                let queued = wm.find_hmq_for_hwnd(hwnd)
                    .is_some_and(|hmq| wm.queue_sent(hmq, SentMessage::message(Some(id), hwnd, msg, mp1, mp2)));
                return (!queued).then_some(WinReply::Failed);
            }
            WinCall::SetPos { behind, x, y, cx, cy, fl } => {
                return self.set_pos_for_other(id, hwnd, behind, x, y, cx, cy, fl);
            }
            // Drop help: posted once the source's drag ended (pm_drag.rs).
            WinCall::Drag { msg: DM_DROPHELP, pdinfo, .. } => {
                if !self.accept_draginfo(pdinfo) { return Some(WinReply::Value(0)); }
                let posted = self.shared.window_mgr.lock_or_recover().post_msg(hwnd, DM_DROPHELP, pdinfo, 0);
                return Some(if posted { WinReply::Value(0) } else { WinReply::Failed });
            }
            WinCall::Drag { msg, pdinfo, x, y } => {
                // The target reads the DRAGINFO the source gave it.
                if msg != DM_DRAGLEAVE && !self.accept_draginfo(pdinfo) {
                    return Some(WinReply::Value(if msg == DM_DRAGOVER { DOR_NEVERDROP } else { 0 }));
                }
                let wm = self.shared.window_mgr.lock_or_recover();
                let s = SentMessage { id: Some(id), hwnd, kind: SentKind::Drag { msg, pdinfo, x, y } };
                let queued = wm.find_hmq_for_hwnd(hwnd).is_some_and(|hmq| wm.queue_sent(hmq, s));
                return (!queued).then_some(WinReply::Failed);
            }
            _ => {}
        }
        Some(self.answer_now(hwnd, call))
    }
}

impl Loader {
    /// A call another program makes on window `hwnd` of this one, answered
    /// on the link thread from the window manager.
    fn answer_now(&self, hwnd: u32, call: &WinCall) -> WinReply {
        let value = |v: bool| if v { WinReply::Value(1) } else { WinReply::Failed };
        match *call {
            WinCall::Post { msg, mp1, mp2 } => {
                let mp1 = self.transfer_for_receiver(msg, mp1);
                let wm = self.shared.window_mgr.lock_or_recover();
                // The Task Bar's window list (ADR-0192) goes to its frame's
                // window procedure: the client's, as for local posts.
                let to = if hwnd == wm.taskbar_frame && msg == super::pm_minmax::WM_WRPWINDOWLIST {
                    wm.frame_msg_target(hwnd)
                } else {
                    hwnd
                };
                if !super::pm_foreign::post_taken(&wm, to, msg, mp1, mp2) { return WinReply::Failed; }
                let (a, b) = for_window(&wm, to, mp1, mp2);
                value(wm.find_hmq_for_hwnd(to).is_some_and(|q| wm.post_wide_to_queue(q, to, msg, a, b)))
            }
            WinCall::Describe => self.describe_window(hwnd).map_or(WinReply::Failed, |i| WinReply::Info(Box::new(i))),
            WinCall::Word { index, size } => {
                let wm = self.shared.window_mgr.lock_or_recover();
                if !window_word_in_range(&wm, hwnd, index, size as u32) {
                    return WinReply::Failed;
                }
                WinReply::Value(if size == 2 {
                    wm.query_window_ushort(hwnd, index) as u32
                } else {
                    wm.query_window_ulong(hwnd, index)
                })
            }
            WinCall::Query { code } => {
                if !(QW_NEXT..=QW_FRAMEOWNER).contains(&code) {
                    return WinReply::Failed;
                }
                WinReply::Value(self.shared.window_mgr.lock_or_recover().query_window(hwnd, code))
            }
            WinCall::Show { show } => {
                self.shared.window_mgr.lock_or_recover().show_window(hwnd, show);
                WinReply::Value(1)
            }
            WinCall::Activate => value(self.shared.window_mgr.lock_or_recover().set_active_window(hwnd)),
            WinCall::SetText { ref text } => {
                self.set_window_text(hwnd, text.clone());
                WinReply::Value(1)
            }
            // The window in this frame that takes drag input at the point.
            WinCall::DragTarget { x, y } => {
                let wm = self.shared.window_mgr.lock_or_recover();
                match wm.window_under(x, y) {
                    Some((h, _, _)) if wm.find_frame_for_hwnd(h) == hwnd =>
                        WinReply::Windows { pid: self.shared.process_id(), hwnds: vec![h] },
                    _ => WinReply::Failed,
                }
            }
            // Made by `answer`, or the server's.
            _ => WinReply::Failed,
        }
    }
}

/// Whether `hwnd` is a slot address: a handle prefix without a window part.
fn wm_slot_address(hwnd: u32) -> bool {
    hwnd != 0 && hwnd & !super::pm_types::HWND_SLOT_MASK == 0
}

/// Windows of several programs (`lists`, each top first) in one order, top
/// first: those in `stacking` (the session's frames, top first) in its
/// order, then the rest of each list in its own order; each window once.
///
/// The frames of one program keep its own order, in the places they hold in
/// the session's: a picture made before a call that raised a frame may reach
/// the server after that call's report, and brings the older order with it
/// until the next picture.
pub(super) fn merge_by_stacking(stacking: &[u32], lists: &[Vec<u32>]) -> Vec<u32> {
    let mut stacking = stacking.to_vec();
    for l in lists {
        let stacked: HashSet<u32> = stacking.iter().copied().collect();
        let mut own = l.iter().filter(|h| stacked.contains(h));
        let members: HashSet<u32> = l.iter().copied().collect();
        for place in stacking.iter_mut().filter(|h| members.contains(h)) {
            if let Some(&h) = own.next() { *place = h; }
        }
    }
    let known: HashSet<u32> = lists.iter().flatten().copied().collect();
    let mut seen = HashSet::new();
    let mut out: Vec<u32> = stacking.iter().copied().filter(|h| known.contains(h) && seen.insert(*h)).collect();
    for l in lists {
        out.extend(l.iter().copied().filter(|h| seen.insert(*h)));
    }
    out.truncate(MAX_HANDLES);
    out
}

/// A sent message's answer: the procedure's result `narrow` as Warpine
/// takes it, or `wide`, the whole of a WE procedure's, when that does not
/// fit 32 bits (round nine W2; a 32-bit procedure's `wide` is `narrow`).
/// A WE procedure's pointer into its high-memory window, which Warpine
/// took lowered (`narrow`'s low half is not `wide`'s), goes as Warpine
/// took it: the receiver's address means nothing to the sender (round
/// nine W2 review).
fn send_reply(narrow: u32, wide: u64) -> WinReply {
    if u32::try_from(wide).is_ok() || narrow != wide as u32 { WinReply::Value(narrow) } else { WinReply::Wide(wide) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round nine W2: a sent message's result goes as a 32-bit value when
    /// it fits, whole past 32 bits.
    #[test]
    fn a_sends_answer_is_wide_only_past_32_bits() {
        assert_eq!(send_reply(7, 7), WinReply::Value(7));
        assert_eq!(send_reply(0x8765_4321, 0x0000_0009_8765_4321), WinReply::Wide(0x0000_0009_8765_4321));
        assert_eq!(send_reply(u32::MAX, u64::MAX), WinReply::Wide(u64::MAX), "-1 from a WE procedure");
        assert_eq!(send_reply(0x4000_0040, 0x1_0000_0040), WinReply::Value(0x4000_0040), "a window pointer: lowered");
    }
    use super::super::pm_hook::CallChain;

    const TID: u32 = 0;
    const PROC: u32 = 0x5000;

    /// A loader in desktop slot 1 with a queue for thread `TID` and a frame
    /// of a class with procedure `PROC`: `(hmq, frame)`.
    use super::super::pm_minmax::minmax_swp;

    fn setup() -> (Loader, u32, u32) {
        let loader = Loader::new_mock();
        let (hmq, frame) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.set_handle_slot(1);
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
            wm.register_class("App".into(), PROC, 0);
            (hmq, wm.create_window("App".into(), HWND_DESKTOP, hmq))
        };
        (loader, hmq, frame)
    }

    fn chain(r: ApiResult) -> Box<CallChain> {
        match r {
            ApiResult::CallChain(c) => c,
            other => panic!("a call chain, got {other:?}"),
        }
    }

    fn normal(r: ApiResult) -> u32 {
        match r {
            ApiResult::Normal(v) => v,
            other => panic!("a value, got {other:?}"),
        }
    }

    fn send(msg: u32) -> WinCall {
        WinCall::Send { msg, mp1: 1, mp2: 2 }
    }

    #[test]
    fn another_programs_parameters_past_32_bits_arrive_whole() {
        // Protocol 30 (ADR-0188 addendum 10): a WE program's procedure gets
        // them whole; a 32-bit one reads the low halves.
        const WIDE: u64 = 0x1_0000_0042;
        let (loader, hmq, frame) = setup();
        assert_eq!(loader.answer(1, frame, &WinCall::Post { msg: 0x1001, mp1: WIDE, mp2: 5 }), Some(WinReply::Value(1)));
        let posted = {
            let mq = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
            let m = mq.lock_or_recover().messages.pop_front().unwrap();
            (m.mp1, m.mp2, m.wide)
        };
        assert_eq!(posted, (0x42, 5, Some([WIDE, 5])), "posted: low halves and whole");
        assert_eq!(loader.answer(2, frame, &WinCall::Send { msg: 0x1002, mp1: 7, mp2: WIDE }), None);
        let sent = loader.shared.window_mgr.lock_or_recover().take_sent(hmq).unwrap();
        assert_eq!(sent, SentMessage::message(Some(2), frame, 0x1002, 7, WIDE));
        let c = chain(loader.run_sent(TID, sent, AfterSent::Rerun(1)));
        let Some(CallStep::Guest { args, wide, .. }) = c.steps.back() else { panic!("a guest call") };
        assert_eq!((args[3], *wide), (0x42, Some([7, WIDE])), "the procedure's call: whole for a WE program");
        // A built-in window reads 32 bits: the low halves, nothing lowered.
        let button = loader.shared.window_mgr.lock_or_recover().create_window("WC_BUTTON".into(), frame, hmq);
        assert_eq!(loader.answer(3, button, &WinCall::Post { msg: 0x1003, mp1: WIDE, mp2: 5 }), Some(WinReply::Value(1)));
        // A pointer of another program's is not posted to it either.
        let queued = || loader.shared.window_mgr.lock_or_recover().msg_queues.values().map(|q| q.lock_or_recover().messages.len()).sum::<usize>();
        let before = queued();
        assert_eq!(loader.answer(4, button, &WinCall::Post { msg: super::super::constants::MM_QUERYITEMTEXT, mp1: 1, mp2: 0x20_0000 }), Some(WinReply::Failed));
        assert_eq!(queued(), before);
        let posted = {
            let mq = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
            let m = mq.lock_or_recover().messages.pop_front().unwrap();
            (m.hwnd, m.mp1, m.wide)
        };
        assert_eq!(posted, (button, 0x42, None), "a built-in control's: the low halves");
    }

    #[test]
    fn a_sent_message_waits_in_the_windows_queue_for_its_thread() {
        let (loader, hmq, frame) = setup();
        assert_eq!(loader.answer(7, frame, &send(0x1001)), None, "answered later");
        assert_eq!(loader.answer(8, frame + 99, &send(0x1001)), Some(WinReply::Failed), "no such window");
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.take_sent(hmq), Some(SentMessage::message(Some(7), frame, 0x1001, 1, 2)));
        assert_eq!(wm.take_sent(hmq), None);
    }

    #[test]
    fn a_full_queue_refuses_sent_messages_and_a_destroyed_one_gives_them_back() {
        let (loader, hmq, frame) = setup();
        for id in 0..MAX_SENT_MESSAGES as u64 {
            assert_eq!(loader.answer(id, frame, &send(1)), None);
        }
        assert_eq!(loader.answer(99, frame, &send(1)), Some(WinReply::Failed));
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.drain_sent(hmq).into_iter().filter_map(|s| s.id).collect::<Vec<_>>(), (0..MAX_SENT_MESSAGES as u64).collect::<Vec<_>>());
        assert_eq!(wm.take_sent(hmq), None);
    }

    #[test]
    fn reading_messages_runs_a_sent_message_first_and_answers_it() {
        let (loader, hmq, frame) = setup();
        loader.shared.window_mgr.lock_or_recover().post_msg(frame, 0x1002, 0, 0);
        assert_eq!(loader.answer(5, frame, &send(0x1001)), None);
        // WinWaitMsg: the sent message runs before the posted one is seen.
        let c = chain(loader.win_wait_msg(TID, 0, 0));
        assert_eq!(c.steps.iter().cloned().collect::<Vec<_>>(), vec![CallStep::send(PROC, frame, 0x1001, 1, 2)]);
        assert_eq!(c.then, ChainThen::AnswerSent { id: Some(5), hwnd: frame, after: AfterSent::Rerun(ORD_WAIT_MSG),
                                                   finish: SentFinish::Reply, calls: 1 });
        assert!(c.inter_thread_send);
        assert_eq!(normal(loader.win_in_send_msg(TID)), 1, "WinInSendMsg while it runs");
        let mut c = *c;
        c.steps.clear();
        c.returned(0x77, false);
        assert_eq!(loader.finish_chain(&c), ChainEnd::Rerun(ORD_WAIT_MSG));
        assert_eq!(normal(loader.win_in_send_msg(TID)), 0);
        // Then the wait sees the posted message.
        assert_eq!(normal(loader.win_wait_msg(TID, 0, 0)), 1);
        assert_eq!(loader.take_sent(hmq), None);
    }

    #[test]
    fn after_a_sent_message_a_modal_loop_or_a_send_goes_on() {
        let (loader, _, frame) = setup();
        let s = SentMessage::message(Some(3), frame, 1, 0, 0);
        let modal = AfterSent::ModalLoop { dlg_proc: 1, hwnd_dlg: 2, hmq: 3 };
        let c = chain(loader.run_sent(TID, s, modal));
        assert_eq!(loader.finish_chain(&c), ChainEnd::ModalLoop { dlg_proc: 1, hwnd_dlg: 2, hmq: 3, msg: None });
        // A send waiting for its answer goes on waiting for the same one.
        loader.shared.window_mgr.lock_or_recover().remote_sends.begin(TID, vec![(frame, WinCall::Activate)]);
        let c = chain(loader.run_sent(TID, s, AfterSent::Resume(ORD_SET_WINDOW_POS)));
        assert_eq!(loader.finish_chain(&c), ChainEnd::Rerun(ORD_SET_WINDOW_POS));
        assert!(loader.remote_resuming(TID));
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        assert!(wm.remote_sends.resumed(TID));
        assert!(!wm.remote_sends.resumed(TID), "a later call starts a batch of its own");
    }

    #[test]
    fn remote_batches_nest_per_thread() {
        let mut r = RemoteSends::default();
        r.begin(1, vec![(10, WinCall::Activate), (11, WinCall::Describe)]);
        r.begin(1, vec![(12, WinCall::Activate)]);
        r.begin(2, vec![]);
        r.top(1).unwrap().current = Some(7);
        r.mark_resume(1);
        assert!(r.resuming(1) && r.resumed(1) && !r.resuming(1));
        assert_eq!(r.top(1).unwrap().rest.len(), 1, "the innermost");
        r.top(1).unwrap().replies.push(Some(WinReply::Value(3)));
        assert_eq!(r.end(1), vec![Some(WinReply::Value(3))]);
        assert_eq!(r.top(1).unwrap().rest.len(), 2, "the outer one is next");
        r.top(1).unwrap().current = Some(5);
        assert_eq!(r.forget_thread(1), vec![5]);
        assert!(r.top(1).is_none());
        assert!(!r.resumed(2), "not marked");
        r.end(2);
        assert!(r.stacks.is_empty());
    }

    #[test]
    fn set_text_from_another_program_sets_the_windows_text() {
        let (loader, _, frame) = setup();
        let r = loader.answer(1, frame, &WinCall::SetText { text: "Grüße".into() });
        assert_eq!(r, Some(WinReply::Value(1)));
        assert_eq!(loader.describe_window(frame).unwrap().text, "Grüße");
    }

    /// Code review: a password field's text is not told to other
    /// programs (WinQueryWindowText on its handle).
    #[test]
    fn a_password_fields_text_is_not_described() {
        let (loader, _, frame) = setup();
        let field = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.get_window(frame).unwrap().hmq;
            let h = wm.create_window(super::super::pm_controls::CLASS_ENTRYFIELD.into(), frame, hmq);
            let w = wm.get_window_mut(h).unwrap();
            w.style |= super::super::constants::ES_UNREADABLE;
            w.text = "secret".into();
            h
        };
        assert_eq!(loader.describe_window(field).unwrap().text, "");
    }

    /// Code review: the clipboard keeps the text as the protocol carries
    /// it, so the server's copy reads as the same.
    #[test]
    fn a_clipboard_text_is_kept_as_the_protocol_carries_it() {
        let (loader, _, _) = setup();
        loader.clipboard_put("é".repeat(crate::desktop::proto::MAX_TEXT), 0);
        let kept = loader.shared.window_mgr.lock_or_recover().clipboard_text.clone();
        assert_eq!(kept.len(), crate::desktop::proto::MAX_TEXT);
        assert!(kept.chars().all(|c| c == 'é'), "cut at a character boundary");
    }

    /// Round eight R4: the text and its CF_TEXT handle are recorded
    /// together, so a reader never sees the handle beside an older text,
    /// nor the new text beside the older handle.
    /// Round eight P4: another program's text (a `CF_TEXT` handle of 0) is
    /// given to the reader in a block of its own, in its code page, which
    /// the program cannot free and which the next text's replaces; the
    /// program's own handle and an emptied clipboard are answered as they
    /// are.
    #[test]
    fn another_programs_clipboard_text_is_given_in_a_block_of_the_readers() {
        use crate::loader::constants::CF_TEXT;
        let loader = Loader::new_mock();
        assert_eq!(loader.clipboard_text_handle(0), 0, "nothing there");
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.clipboard_text = "héllo".into();
            wm.clipboard.insert(CF_TEXT, 0);
        }
        let h = loader.clipboard_text_handle(0);
        assert_ne!(h, 0);
        let cp = loader.thread_codepage(0);
        let mut want = crate::loader::codepage::cp_encode("héllo", cp);
        want.push(0);
        assert_eq!(loader.guest_read_bytes(h, want.len()).as_deref(), Some(&want[..]));
        assert_eq!(loader.clipboard_text_handle(0), h, "the same block while the text stays");
        assert!(!loader.shared.mem_mgr.lock_or_recover().begin_program_free(h), "Warpine's block");
        // Another text arrives: a new block, the old one freed.
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.clipboard_text = "next".into();
            wm.clipboard.insert(CF_TEXT, 0);
        }
        let h2 = loader.clipboard_text_handle(0);
        assert_ne!(h2, 0, "a block for the new text (perhaps at the freed one's address)");
        assert_eq!(loader.guest_read_bytes(h2, 5).as_deref(), Some(&b"next\0"[..]));
        // The program's own handle, and an emptied clipboard.
        loader.shared.window_mgr.lock_or_recover().clipboard.insert(CF_TEXT, 0x4000);
        assert_eq!(loader.clipboard_text_handle(0), 0x4000);
        loader.shared.window_mgr.lock_or_recover().clipboard.clear();
        assert_eq!(loader.clipboard_text_handle(0), 0);
    }

    #[test]
    fn a_clipboard_text_and_its_handle_are_recorded_together() {
        let (loader, _, _) = setup();
        let loader = std::sync::Arc::new(loader);
        loader.clipboard_put("old".into(), 0x1000);
        let writer = {
            let loader = loader.clone();
            std::thread::spawn(move || for i in 0..500u32 {
                loader.clipboard_put(format!("t{i}"), 0x2000 + i);
            })
        };
        for _ in 0..2000 {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let (text, handle) = (wm.clipboard_text.clone(), wm.clipboard.get(&CF_TEXT).copied().unwrap_or(0));
            drop(wm);
            let paired = match text.strip_prefix('t') {
                Some(n) => handle == 0x2000 + n.parse::<u32>().unwrap(),
                None => text == "old" && handle == 0x1000,
            };
            assert!(paired, "{text:?} beside handle {handle:#x}");
        }
        writer.join().unwrap();
    }

    #[test]
    fn without_a_desktop_link_a_send_to_a_foreign_window_fails() {
        let (loader, _, _) = setup();
        let foreign = (3 << super::super::pm_types::HWND_SLOT_SHIFT) | super::super::pm_types::FIRST_LOCAL_HWND;
        let arg = |off: u64| if off == 4 { foreign } else { 0 };
        assert_eq!(normal(loader.remote_call(TID, ORD_SEND_MSG, foreign, &arg)), 0);
        assert_eq!(loader.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_HWND);
    }

    /// A frame of class `App` with a client, and the client: `(frame, client)`.
    fn std_frame(loader: &Loader, hmq: u32) -> (u32, u32) {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("App".into(), frame, hmq);
        wm.frame_to_client.insert(frame, client);
        if let Some(w) = wm.get_window_mut(frame) {
            (w.cx, w.cy) = (300, 200);
        }
        (frame, client)
    }

    #[test]
    fn another_programs_state_change_asks_the_client_on_its_thread() {
        let (loader, hmq, _) = setup();
        let (frame, client) = std_frame(&loader, hmq);
        let set = WinCall::SetPos { behind: 0, x: 0, y: 0, cx: 0, cy: 0, fl: SWP_MINIMIZE };
        assert_eq!(loader.answer(4, frame, &set), None, "answered once the client was asked");
        let s = loader.take_sent(hmq).unwrap();
        let SentKind::MinMax { op: SWP_MINIMIZE, target } = s.kind else { panic!("{s:?}") };
        assert_eq!((s.id, s.hwnd), (Some(4), frame));
        let c = chain(loader.run_sent(TID, s, AfterSent::Rerun(ORD_WAIT_MSG)));
        let Some(CallStep::Guest { proc_addr, args, block, block_arg, .. }) = c.steps.front().cloned() else { panic!() };
        assert_eq!((proc_addr, args, block_arg), (PROC, vec![client, WM_MINMAXFRAME, 0, 0], 2));
        assert_eq!(block, minmax_swp(frame, SWP_MINIMIZE, target).to_vec(), "the SWP as mp1");
        // TRUE: the frame stays as it is.
        let mut kept = (*c).clone();
        kept.steps.clear();
        kept.returned(1, false);
        loader.finish_chain(&kept);
        let minimized = |l: &Loader| l.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().style & WS_MINIMIZED != 0;
        assert!(!minimized(&loader));
        // FALSE: it changes.
        let mut c = *c;
        c.steps.clear();
        c.returned(0, false);
        loader.finish_chain(&c);
        assert!(minimized(&loader));
    }

    #[test]
    fn the_send_hooks_of_the_windows_queue_run_before_its_procedure() {
        let (loader, hmq, frame) = setup();
        const HOOK: u32 = 0x6000;
        assert_eq!(normal(loader.win_set_hook(TID, hmq, super::super::pm_hook::HK_SENDMSG, HOOK)), 1);
        let c = chain(loader.run_sent(TID, SentMessage::message(Some(1), frame, 0x1001, 1, 2), AfterSent::Rerun(1)));
        assert_eq!(c.steps.len(), 2);
        let Some(CallStep::Guest { proc_addr: HOOK, args, block, .. }) = c.steps.front().cloned() else { panic!() };
        assert_eq!(args[2], 1, "fInterTask");
        assert_eq!(&block[..4], &[2, 1, 0x1001, frame], "SMHSTRUCT");
        assert_eq!(c.steps.back(), Some(&CallStep::send(PROC, frame, 0x1001, 1, 2)));
        let ChainThen::AnswerSent { calls: 2, .. } = c.then else { panic!() };
        // Only the hook ran (the window went meanwhile): no answer value.
        let mut c = *c;
        c.steps.clear();
        c.returned(0, false);
        assert_eq!(loader.finish_chain(&c), ChainEnd::Rerun(1));
    }

    #[test]
    fn another_programs_drag_finds_the_window_and_runs_on_its_thread() {
        use super::super::pm_drag::{DM_DROP, DOR_DROP};
        let (loader, hmq, _) = setup();
        let (frame, client) = std_frame(&loader, hmq);
        let (ox, oy) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            if let Some(w) = wm.get_window_mut(frame) {
                (w.x, w.y, w.visible, w.frame_flags) = (100, 50, true, FCF_TITLEBAR | FCF_SIZEBORDER);
            }
            wm.layout_frame(frame);
            if let Some(c) = wm.get_window_mut(client) { (c.visible, c.pfn_wp) = (true, PROC); }
            wm.z_push_top(frame);
            super::super::pm_place::tests::settled(&mut wm);
            wm.window_origin(client).unwrap()
        };
        // The window under a point of the frame, with this process's id.
        let pid = loader.shared.process_id();
        assert_eq!(loader.answer(1, frame, &WinCall::DragTarget { x: ox + 10, y: oy + 10 }),
                   Some(WinReply::Windows { pid, hwnds: vec![client] }));
        assert_eq!(loader.answer(2, frame, &WinCall::DragTarget { x: 2, y: 2 }), Some(WinReply::Failed), "outside");
        // A DRAGINFO outside the session's arena cannot be read here.
        let over = WinCall::Drag { msg: DM_DRAGOVER, pdinfo: 0x3000, x: ox + 10, y: oy + 10 };
        assert_eq!(loader.answer(3, client, &over), Some(WinReply::Value(DOR_NEVERDROP)));
        // DM_DRAGLEAVE needs none: it waits for the window's thread, which
        // calls the procedure and answers with its reply.
        let leave = WinCall::Drag { msg: DM_DRAGLEAVE, pdinfo: 0x3000, x: 0, y: 0 };
        assert_eq!(loader.answer(4, client, &leave), None, "answered later");
        let s = loader.shared.window_mgr.lock_or_recover().take_sent(hmq).unwrap();
        assert_eq!(s.kind, SentKind::Drag { msg: DM_DRAGLEAVE, pdinfo: 0x3000, x: 0, y: 0 });
        let c = chain(loader.run_sent(TID, s, AfterSent::Rerun(1)));
        assert_eq!(c.steps.front(), Some(&CallStep::send(PROC, client, DM_DRAGLEAVE, 0x3000, 0)));
        assert!(c.inter_thread_send);
        let mut c = *c;
        c.steps.clear();
        c.returned(DOR_DROP, false);
        assert_eq!(loader.finish_chain(&c), ChainEnd::Rerun(1));
        // A window that takes no part (no procedure, not a container)
        // never accepts.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(client).unwrap().pfn_wp = 0;
        let s = SentMessage { id: None, hwnd: client, kind: SentKind::Drag { msg: DM_DROP, pdinfo: 0x3000, x: 0, y: 0 } };
        let c = chain(loader.run_sent(TID, s, AfterSent::Rerun(1)));
        assert!(c.steps.is_empty());
        let ChainThen::AnswerSent { finish: SentFinish::Drag { msg: DM_DROP, .. }, calls: 0, .. } = c.then else { panic!() };
    }

    #[test]
    fn a_message_sent_to_a_thread_that_is_not_dragging_returns() {
        let (loader, _, _) = setup();
        assert_eq!(loader.drag_after_sent(), ChainEnd::Return(0), "no drag: DrgDrag returns NULLHANDLE");
    }

    #[test]
    fn another_program_lists_and_broadcasts_to_this_programs_windows() {
        let (loader, hmq, a) = setup();
        let (frame, client) = std_frame(&loader, hmq);
        let me = slot_address(1);
        let Some(WinReply::Handles(top)) = loader.answer(1, me, &WinCall::Children) else { panic!() };
        assert!(top.contains(&a) && top.contains(&frame) && !top.contains(&client));
        assert_eq!(loader.answer(1, frame, &WinCall::Children), Some(WinReply::Handles(vec![client])));
        assert_eq!(loader.answer(1, slot_address(2), &WinCall::Children), Some(WinReply::Failed), "not this program");
        // Posted to the windows below the desktop.
        let post = WinCall::Broadcast { msg: 0x1005, mp1: 7, mp2: 0, fl: super::super::pm_message::BMSG_DESCENDANTS };
        assert_eq!(loader.answer(2, me, &post), Some(WinReply::Value(1)));
        let mq = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
        let posted: Vec<u32> = mq.lock_or_recover().messages.iter().filter(|m| m.msg == 0x1005).map(|m| m.hwnd).collect();
        assert!(posted.contains(&client) && posted.contains(&frame));
        // Sent: queued for the windows' thread, no answer awaited.
        let send = WinCall::Broadcast { msg: 0x1006, mp1: 0, mp2: 0,
                                        fl: super::super::pm_message::BMSG_SEND | super::super::pm_message::BMSG_FRAMEONLY };
        assert_eq!(loader.answer(3, me, &send), Some(WinReply::Value(1)));
        let s = loader.take_sent(hmq).unwrap();
        assert_eq!((s.id, s.kind), (None, SentKind::Message { msg: 0x1006, mp1: 0, mp2: 0 }));
        assert_eq!(loader.answer(3, me, &WinCall::Broadcast { msg: 1, mp1: 0, mp2: 0, fl: 0x100 }),
                   Some(WinReply::Failed), "an unknown flag");
    }

    #[test]
    fn windows_of_several_programs_follow_the_sessions_stacking() {
        let a = vec![0x20_1002, 0x20_1001, 0x20_1003];
        let b = vec![0x30_1001, 0x30_1002];
        // The server knows the frames 0x30_1001 above 0x20_1002 above 0x20_1001.
        let order = merge_by_stacking(&[0x30_1001, 0x20_1002, 0x40_1000, 0x20_1001], &[a, b]);
        assert_eq!(order, vec![0x30_1001, 0x20_1002, 0x20_1001, 0x20_1003, 0x30_1002],
                   "stacked frames first, then the rest of each program; frames of programs not asked are left out");
    }

    /// The server's order can be that of a picture made before the program
    /// raised a frame: `pm_focus_test` once found the frame it had left
    /// below on top.
    #[test]
    fn a_programs_own_order_holds_over_an_older_one_of_the_servers() {
        let own = vec![0x20_1002, 0x20_1001];
        let order = merge_by_stacking(&[0x20_1001, 0x30_1001, 0x20_1002], &[own, vec![0x30_1001]]);
        assert_eq!(order, vec![0x20_1002, 0x30_1001, 0x20_1001], "in the places its frames hold");
    }

    #[test]
    fn enumerating_lists_children_top_first() {
        let (loader, hmq, a) = setup();
        let (frame, client) = std_frame(&loader, hmq);
        let h = normal(loader.win_begin_enum_windows(TID, frame));
        assert_eq!(normal(loader.win_get_next_window(TID, h)), client);
        assert_eq!(normal(loader.win_get_next_window(TID, h)), 0);
        assert_eq!(normal(loader.win_end_enum_windows(TID, h)), 1);
        assert_eq!(normal(loader.win_end_enum_windows(TID, h)), 0);
        assert_eq!(loader.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_HENUM);
        // The desktop: without a desktop server only this program's.
        loader.shared.window_mgr.lock_or_recover().z_push_top(frame);
        loader.shared.window_mgr.lock_or_recover().z_push_top(a);
        let h = normal(loader.win_begin_enum_windows(TID, HWND_DESKTOP));
        assert_eq!(normal(loader.win_get_next_window(TID, h)), a, "the top frame first");
        assert_eq!(normal(loader.win_get_next_window(TID, h)), frame);
        assert_eq!(normal(loader.win_begin_enum_windows(TID, frame + 99)), 0, "no window");
        assert_eq!(loader.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_HWND);
    }
}

/// The clipboard serials a process knows after `WinOpenClipbrd`'s catch-up,
/// from those it knew (`known`) and the session's (`now`), and whether
/// each format moved and was read (`text_read`, `metafile_read`): a format
/// not read keeps its old serial. With it, whether the clipboard viewer
/// hears of another program's change: a format that moved and was read,
/// once this process had read the clipboard before (0: never), so a
/// metafile that cannot be made is not reported again at each open (code
/// review of round ten: a viewer answering WM_DRAWCLIPBOARD by opening
/// the clipboard would spin).
pub(super) fn caught_up(known: (u32, u32), now: (u32, u32), text_read: bool, metafile_read: bool) -> ((u32, u32), bool) {
    let text = if text_read { now.0 } else { known.0 };
    let metafile = if metafile_read { now.1 } else { known.1 };
    let moved = |was: u32, is: u32| was != 0 && was != is;
    (( text, metafile ), moved(known.0, text) || moved(known.1, metafile))
}

#[cfg(test)]
mod clipboard_tests {
    use super::{caught_up, CF_TEXT};
    use crate::desktop::proto::{ClientMsg, ServerMsg, WinCall, WinReply, PROTOCOL_VERSION};
    use crate::loader::{mutex_ext::MutexExt, Loader};
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    /// A picture that this program copied stays on the clipboard until
    /// another program changes that. What only makes the text be read again
    /// does not (release review of 0.8.0: the server's word at a package's
    /// becoming active took the picture away).
    #[test]
    fn an_own_picture_stays_until_another_program_copies() {
        use crate::desktop::{client::DesktopLink, transport::Conn};
        let (client, server) = Conn::pair().unwrap();
        let text = std::sync::Arc::new(AtomicU32::new(1));
        let serial = text.clone();
        std::thread::spawn(move || {
            let _ = server.recv().unwrap().unwrap(); // Hello
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 4, width: 800, height: 600,
                                              frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(), None).unwrap();
            while let Ok(Some((p, _))) = server.recv() {
                let Ok(ClientMsg::Call { id, call, .. }) = ClientMsg::decode(&p) else { continue };
                let reply = match call {
                    WinCall::ClipboardEmpty => WinReply::Serials { text: serial.fetch_add(1, SeqCst) + 1, metafile: 1 },
                    WinCall::ClipboardSerials => WinReply::Serials { text: serial.load(SeqCst), metafile: 1 },
                    WinCall::ClipboardGet => WinReply::Clipboard(String::new()),
                    WinCall::ClipboardGetMetafile => WinReply::Bytes(Vec::new()),
                    other => panic!("{other:?}"),
                };
                server.send(&ServerMsg::Answered { id, reply }.encode(), None).unwrap();
            }
        });
        let l = Loader::new_mock();
        let _ = l.shared.desktop_link.set(DesktopLink::handshake(client).unwrap());
        let (tx, gui) = crate::gui::create_gui_channel();
        l.shared.window_mgr.lock_or_recover().gui_tx = Some(tx);
        l.clipboard_catch_up();
        let _ = l.win_empty_clipbrd();
        assert!(matches!(gui.try_recv(), Ok(crate::gui::GUIMessage::SetClipboardText(t)) if t.is_empty()), "the GUI thread knows");
        const OWN: u32 = 0xC123;
        let _ = l.win_set_clipbrd_data(0, 0x4000, OWN, 0x0400);
        let there = |l: &Loader| l.shared.window_mgr.lock_or_recover().clipboard.contains_key(&OWN);
        l.clipboard_catch_up();
        assert!(there(&l), "nothing changed");
        l.shared.window_mgr.lock_or_recover().clipboard_serials.0 = 0;
        l.clipboard_catch_up();
        assert!(there(&l), "the text read again");
        text.fetch_add(1, SeqCst);
        l.clipboard_catch_up();
        assert!(!there(&l), "another program's change");
        assert!(!l.shared.window_mgr.lock_or_recover().clipboard.contains_key(&CF_TEXT));
    }

    /// Round ten K2's catch-up: a format is recorded only when it was read,
    /// and the viewer hears of a change once.
    #[test]
    fn the_clipboard_is_caught_up_once_per_change() {
        assert_eq!(caught_up((3, 5), (3, 5), true, true), ((3, 5), false), "nothing moved");
        assert_eq!(caught_up((3, 5), (4, 5), true, true), ((4, 5), true), "another program's text");
        assert_eq!(caught_up((0, 0), (4, 7), true, true), ((4, 7), false), "the first read is no change");
        assert_eq!(caught_up((3, 5), (4, 5), false, true), ((3, 5), false), "a text not read is read again");
        assert_eq!(caught_up((3, 5), (3, 6), true, false), ((3, 5), false), "a metafile not made is tried again, unreported");
        assert_eq!(caught_up((3, 5), (3, 6), true, true), ((3, 6), true));
    }
}
