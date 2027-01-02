// SPDX-License-Identifier: GPL-3.0-or-later

//! PM hooks: `WinSetHook` (928), `WinReleaseHook` (927) and
//! `WinCallMsgFilter` (905), and the chains of guest calls that run hooks
//! (and the window procedures of `WinBroadcastMsg(BMSG_SEND)`) before an
//! API returns.
//!
//! # Scope
//!
//! A hook is set for a message queue (`hmq` = `HMQ_CURRENT` or a queue
//! handle) or, with `hmq` = NULLHANDLE, for the "system". Warpine runs one
//! OS/2 process per host process (ADR-0020), so a system hook is a
//! *process* hook here: it sees the messages of every queue of this process
//! and nothing of other OS/2 programs. Queue hooks are called before
//! process hooks; within each, the hook set last is called first. Setting
//! the same procedure for the same hook again moves it to the front
//! (unverified: whether PM chains it twice).
//!
//! # Hooks that are called
//!
//! * `HK_INPUT` — `BOOL InputHook(HAB, PQMSG, ULONG fs)`: by `WinGetMsg` /
//!   `WinPeekMsg` once the message is in the caller's `QMSG`, with `fs` =
//!   `PM_REMOVE` / `PM_NOREMOVE`. The hook may change the `QMSG`. TRUE
//!   swallows the message: `WinGetMsg` (and `WinPeekMsg(PM_REMOVE)`) then
//!   take the next one — the call is run again —, while
//!   `WinPeekMsg(PM_NOREMOVE)` returns FALSE and leaves it in the queue
//!   (unverified). Accelerators are translated after the hooks, so they see
//!   the keystroke (unverified: PM's order).
//! * `HK_SENDMSG` — `VOID SendMsgHook(HAB, PSMHSTRUCT, BOOL fInterTask)`:
//!   by `WinSendMsg` (and `WinBroadcastMsg(BMSG_SEND)`) before the message
//!   reaches the window procedure; the hooks of the *receiving* window's
//!   queue (unverified: which queue's). `fInterTask` is TRUE when the
//!   window belongs to another thread's queue; `SMHSTRUCT.model` is
//!   `PM_MODEL_2X`.
//! * `HK_MSGFILTER` — `BOOL MsgFilterHook(HAB, PQMSG, ULONG msgf)`: by
//!   `WinCallMsgFilter`, which returns TRUE when a hook did, and by the
//!   modal loops for every message they take, after accelerators are
//!   translated and before it is dispatched — `MSGF_DIALOGBOX` in
//!   `WinDlgBox` / `WinProcessDlg` (and the standard file and font
//!   dialogs), `MSGF_MESSAGEBOX` in `WinMessageBox`. The `QMSG` lies on the
//!   stack below the loop's caller; the hooks may change it, and the loop
//!   dispatches what they leave there. A hook returning TRUE swallows the
//!   message: the loop takes the next one. `WinTrackRect`'s loop passes
//!   `MSGF_TRACK` (`pm_track.rs`); frames moved and sized by the user do
//!   not (the GUI thread tracks them).
//! * `HK_HELP` — `BOOL HelpHook(HAB, ULONG usMode, ULONG idTopic,
//!   ULONG idSubTopic, PRECTL prcPosition)`: by `WinDefWindowProc` for a
//!   `WM_HELP` that reaches a frame or a frame's client (`pm_message.rs`).
//!
//! * `HK_JOURNALRECORD` — by `WinGetMsg` / `WinPeekMsg` for an input
//!   message, before the input hooks (below); `HK_JOURNALPLAYBACK` — by
//!   `WinGetMsg` and `WinPeekMsg` with nothing to read, within the process
//!   (`pm_journal.rs`); `HK_MSGCONTROL` — by `WinSetMsgInterest` /
//!   `WinSetClassMsgInterest` (`pm_interest.rs`).
//! * `HK_CHECKMSGFILTER` — by a message call with a range
//!   (`pm_checkfilter.rs`); `HK_MSGINPUT` — by one that finds no message
//!   (`pm_msginput.rs`); `HK_WINDOWDC` — by `WinOpenWindowDC` and the
//!   destruction of its window.
//! * `HK_DESTROYWINDOW` — `BOOL DestroyWindowHook(HAB, HWND, ULONG)`: by a
//!   window destruction for each window sent `WM_DESTROY`, after the last
//!   `WM_DESTROY` and before the windows go (`pm_destroy.rs`; its result
//!   is not looked at). `HK_CODEPAGECHANGED` — `VOID
//!   CodePageChangedHook(HMQ, USHORT, USHORT)`: by `WinSetCp` after the
//!   queue's code page is set, every hook. `HK_FINDWORD` — `BOOL
//!   FindWordHook(USHORT, PSZ, ULONG, ULONG, PULONG ×3)`: by
//!   `WinDrawText(DT_WORDBREAK)` for a line that does not fit
//!   (`pm_drawtext.rs`). The pages: the PM Reference's hook pages (round
//!   eight P2, `doc/sources.md`).
//!
//! Other hook types are refused (`called_hook_kind`, ADR-0249), as
//! Warpine would never call them:
//! `HK_LOADER`'s `LHK_*` contexts have no public values,
//! `HK_REGISTERUSERMSG`'s arguments are not clear from its page,
//! `HK_PLIST_ENTRY` / `HK_PLIST_EXIT`'s packets have no public layout, of
//! `HK_CALLHOOK` only the number is public, and Warpine has no lock-up or
//! keyboard restart to tell `HK_LOCKUP` / `HK_FLUSHBUF` of.
//!
//! While a thread runs hook procedures, no hook is called for what they do
//! (a send hook that sends a message would otherwise call itself without
//! end; unverified what PM does).
//!
//! # Call chains
//!
//! Hooks are guest code, and the API that calls them must not return to its
//! caller before they ran. Such an API returns `ApiResult::CallChain` with
//! the [`CallStep`]s to make; `vcpu.rs` (`continue_call_chain`) makes them
//! one after the other under `FrameKind::CallChain` frames, each just below
//! the API caller's stack, and finishes with the chain's [`ChainThen`]:
//! return a value, or run the API again (`WinSendMsg` after its send hooks,
//! `WinGetMsg` after a hook swallowed the message).

use std::collections::{HashMap, VecDeque};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::OS2Message;
use super::{ApiResult, Loader};

// ── Hook constants (<pmwin.h>, INCL_WINHOOKS) ────────────────────────────

pub const HK_SENDMSG: i32 = 0;
pub const HK_INPUT: i32 = 1;
pub const HK_MSGFILTER: i32 = 2;
pub const HK_JOURNALRECORD: i32 = 3;
pub const HK_JOURNALPLAYBACK: i32 = 4;
pub const HK_HELP: i32 = 5;
pub const HK_LOADER: i32 = 6;
pub const HK_REGISTERUSERMSG: i32 = 7;
pub const HK_MSGCONTROL: i32 = 8;
pub const HK_PLIST_ENTRY: i32 = 9;
pub const HK_PLIST_EXIT: i32 = 10;
pub const HK_FINDWORD: i32 = 11;
pub const HK_CODEPAGECHANGED: i32 = 12;
pub const HK_CALLHOOK: i32 = 13;
pub const HK_WINDOWDC: i32 = 15;
pub const HK_DESTROYWINDOW: i32 = 16;
pub const HK_CHECKMSGFILTER: i32 = 20;
pub const HK_MSGINPUT: i32 = 21;
pub const HK_LOCKUP: i32 = 23;
pub const HK_FLUSHBUF: i32 = 24;

/// Every hook type `<pmwin.h>` defines.
pub const KNOWN_HOOKS: [i32; 20] = [
    HK_SENDMSG, HK_INPUT, HK_MSGFILTER, HK_JOURNALRECORD, HK_JOURNALPLAYBACK, HK_HELP,
    HK_LOADER, HK_REGISTERUSERMSG, HK_MSGCONTROL, HK_PLIST_ENTRY, HK_PLIST_EXIT, HK_FINDWORD,
    HK_CODEPAGECHANGED, HK_CALLHOOK, HK_WINDOWDC, HK_DESTROYWINDOW, HK_CHECKMSGFILTER,
    HK_MSGINPUT, HK_LOCKUP, HK_FLUSHBUF,
];

/// Whether message number `msg` is input from the system queue (pointer,
    /// buttons, keys): what the journal-record hooks see.
pub(crate) fn is_input_msg(msg: u32) -> bool {
    use super::constants::{WM_BUTTON3DBLCLK, WM_CHAR, WM_MOUSEMOVE};
    (WM_MOUSEMOVE..=WM_BUTTON3DBLCLK).contains(&msg) || msg == WM_CHAR
}

/// Whether a message filter `first`..=`last` admits input messages (no
/// filter, 0 and 0, admits all): a journal playback plays only for a call
/// that could take what it plays (code review 2026-12-16).
pub(crate) fn filter_admits_input(first: u32, last: u32) -> bool {
    use super::constants::{WM_BUTTON3DBLCLK, WM_CHAR, WM_MOUSEMOVE};
    (first == 0 && last == 0)
        || (first <= WM_BUTTON3DBLCLK && last >= WM_MOUSEMOVE)
        || (first..=last).contains(&WM_CHAR)
}

/// `msgf` of a message-filter hook (`<pmwin.h>`): the modal loop of a
/// dialog (`WinDlgBox`, `WinProcessDlg`).
pub const MSGF_DIALOGBOX: u32 = 1;
/// `msgf`: the modal loop of `WinMessageBox`.
pub const MSGF_MESSAGEBOX: u32 = 2;
/// `msgf`: the tracking loop of `WinTrackRect` (the Toolkit's `pmwin.h`).
pub const MSGF_TRACK: u32 = 8;

/// Whether a WE program may set hook `kind` (round eight W2): only the
/// kinds Warpine calls with arguments that are values, the program's own
/// pointers given back raised, or Warpine's buffers below 4 GB laid out
/// alike at both widths: help (a `RECTL`), find-word (the text raised),
/// code page, destroy-window, message control; and since round nine W3
/// the input, message-filter, send-message and journal kinds, given a
/// `QMSG` or `SMHSTRUCT` at the program's 64-bit layout (a step's `qmsg`,
/// `smhstruct`). An allow-list (code review): a kind Warpine comes to call
/// later stays refused until its arguments are checked at 64 bits. Since
/// round thirty the list is every kind Warpine calls for any program,
/// each with a WE sample's check, and the refused ones are those it
/// calls for none; `we_calls_in.rs` holds both to this rule by name.
pub(crate) fn called_hook_kind(kind: i32) -> bool {
    matches!(kind, HK_HELP | HK_FINDWORD | HK_CODEPAGECHANGED | HK_DESTROYWINDOW | HK_MSGCONTROL
        | HK_INPUT | HK_MSGFILTER | HK_SENDMSG | HK_JOURNALRECORD | HK_JOURNALPLAYBACK | HK_CHECKMSGFILTER
        | HK_MSGINPUT | HK_WINDOWDC)
}

/// `hmq` of `WinSetHook` / `WinReleaseHook`: the calling thread's queue.
pub const HMQ_CURRENT: u32 = 1;
/// `SMHSTRUCT.model`: a 32-bit (OS/2 2.x) message.
pub const PM_MODEL_2X: u32 = 1;

/// `usMode` of a help hook: help asked for in a frame window.
pub const HLPM_FRAME: i32 = -1;
/// `usMode`: help asked for in a window (a message box).
pub const HLPM_WINDOW: i32 = -2;
/// `usMode`: help asked for on a menu item.
pub const HLPM_MENU: i32 = -3;

/// Most hooks one queue (or the process) can have at once.
pub const MAX_HOOKS_PER_SCOPE: usize = 64;
/// Bytes reserved below the API caller's stack for the structure a chained
/// call passes (`SMHSTRUCT`, `RECTL`, `QMSG`, the `SWP` of `WM_MINMAXFRAME`,
/// `WM_CREATE`'s `CREATESTRUCT`, 52 bytes, round twelve P1, it was 48; a
/// WE program's 68, round thirteen W3, it was 64).
pub const CHAIN_BLOCK_BYTES: u32 = 72;
const _: () = assert!(super::pm_structs::CREATESTRUCT_WE_SIZE as u32 <= CHAIN_BLOCK_BYTES);
/// Most arguments of a chained call (the message-control hook takes 7).
pub const MAX_CHAIN_ARGS: usize = 8;
/// The most host frames (calls into the guest: window procedures, dialog
/// loops, owner drawing, hooks, exception handlers …) one thread nests
/// before a further call is skipped as if it returned 0 (`vcpu.rs`,
/// `push_frame`): guest code that makes the host call it back without end
/// (somDispatch dispatching itself, a window procedure sending to itself)
/// ends there instead of growing host memory.
pub const MAX_FRAME_NESTING: usize = 512;

/// Scope key of the process ("system") hooks in [`HookTable`].
const PROCESS_SCOPE: u32 = 0;

/// The hooks of every queue and of the process, and per-thread state of
/// the calls that run them.
#[derive(Debug, Default)]
pub struct HookTable {
    /// Hooks by scope (a queue handle, or [`PROCESS_SCOPE`]): `(type,
    /// procedure)`, the one set last first.
    hooks: HashMap<u32, Vec<(i32, u32)>>,
    /// Threads running hook procedures now, with their nesting depth.
    hook_depth: HashMap<u32, u32>,
    /// Threads running window procedures for messages that other threads'
    /// windows were sent (`WinInSendMsg`), with their nesting depth.
    in_send: HashMap<u32, u32>,
}

impl HookTable {
    /// Whether a hook of `kind` is set for queue `hmq` or the process.
    pub fn has_hook(&self, hmq: u32, kind: i32) -> bool {
        [hmq, PROCESS_SCOPE].iter().filter_map(|scope| self.hooks.get(scope)).flatten().any(|&(k, _)| k == kind)
    }
}

/// Whether `kind` is a hook type `<pmwin.h>` defines.
pub fn is_known_hook(kind: i32) -> bool {
    KNOWN_HOOKS.contains(&kind)
}

impl HookTable {
    /// `WinSetHook`: add hook `pfn` of type `kind` to `scope` (a queue, or
    /// 0 for the process). FALSE when the scope already has
    /// [`MAX_HOOKS_PER_SCOPE`] hooks.
    pub fn set(&mut self, scope: u32, kind: i32, pfn: u32) -> bool {
        let list = self.hooks.entry(scope).or_default();
        list.retain(|&e| e != (kind, pfn));
        if list.len() >= MAX_HOOKS_PER_SCOPE {
            return false;
        }
        list.insert(0, (kind, pfn));
        true
    }

    /// `WinReleaseHook`: remove hook `pfn` of type `kind` from `scope`.
    /// FALSE when it was not set.
    pub fn release(&mut self, scope: u32, kind: i32, pfn: u32) -> bool {
        let Some(list) = self.hooks.get_mut(&scope) else { return false };
        let before = list.len();
        list.retain(|&e| e != (kind, pfn));
        let removed = list.len() != before;
        if list.is_empty() {
            self.hooks.remove(&scope);
        }
        removed
    }

    /// The procedures of the `kind` hooks for queue `hmq` in calling order:
    /// the queue's (set last first), then the process'.
    pub fn procs(&self, hmq: u32, kind: i32) -> Vec<u32> {
        let of = |scope: u32| self.hooks.get(&scope).into_iter().flatten()
            .filter(move |e| e.0 == kind).map(|e| e.1);
        let queue = (hmq != PROCESS_SCOPE).then(|| of(hmq)).into_iter().flatten();
        queue.chain(of(PROCESS_SCOPE)).collect()
    }

    /// The process's journal-playback hook, the one set last
    /// (`HK_JOURNALPLAYBACK` is a system-queue hook: `pm_journal.rs`).
    pub fn playback(&self) -> Option<u32> {
        self.hooks.get(&PROCESS_SCOPE)?.iter().find(|e| e.0 == HK_JOURNALPLAYBACK).map(|e| e.1)
    }

    /// Forget the hooks of queue `hmq` (destroyed).
    pub fn drop_queue(&mut self, hmq: u32) {
        if hmq != PROCESS_SCOPE {
            self.hooks.remove(&hmq);
        }
    }

    /// Whether thread `tid` is running hook procedures.
    pub fn in_hook(&self, tid: u32) -> bool {
        self.hook_depth.contains_key(&tid)
    }

    fn enter(map: &mut HashMap<u32, u32>, tid: u32) {
        *map.entry(tid).or_default() += 1;
    }

    fn leave(map: &mut HashMap<u32, u32>, tid: u32) {
        if let Some(n) = map.get_mut(&tid) {
            *n -= 1;
            if *n == 0 {
                map.remove(&tid);
            }
        }
    }

    pub fn enter_hook(&mut self, tid: u32) { Self::enter(&mut self.hook_depth, tid) }
    pub fn leave_hook(&mut self, tid: u32) { Self::leave(&mut self.hook_depth, tid) }

    /// `WinInSendMsg`: whether thread `tid` is processing a message sent
    /// to a window of another thread.
    pub fn in_send(&self, tid: u32) -> bool {
        self.in_send.contains_key(&tid)
    }
    pub fn enter_send(&mut self, tid: u32) { Self::enter(&mut self.in_send, tid) }
    pub fn leave_send(&mut self, tid: u32) { Self::leave(&mut self.in_send, tid) }

    /// Forget the per-thread state of thread `tid` (ended).
    pub fn forget_thread(&mut self, tid: u32) {
        self.hook_depth.remove(&tid);
        self.in_send.remove(&tid);
    }
}

// ── Call chains ──────────────────────────────────────────────────────────

/// One call of a [`CallChain`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CallStep {
    /// Call guest procedure `proc_addr` (`_System`) with `args`. A
    /// non-empty `block` is copied below the caller's stack and argument
    /// `block_arg` replaced by its address. With `stop_on_true`, a TRUE
    /// result ends the chain's calls ([`CallChain::stopped`]). `window`,
    /// when not 0, must still exist when the call is made (else it is
    /// skipped). `wide`: a message's `mp1` / `mp2` whole (`args[2]` /
    /// `args[3]` hold their low halves), which a WE program's procedure
    /// gets as they are (ADR-0188 addendum 5); a 32-bit one the low halves.
    Guest {
        proc_addr: u32,
        args: Vec<u32>,
        block: Vec<u32>,
        block_arg: usize,
        stop_on_true: bool,
        window: u32,
        wide: Option<[u64; 2]>,
        /// Bit i: argument i is a pointer of the program's that came
        /// lowered to 32 bits (a WE program's into the high-memory window,
        /// ADR-0187), given back to a WE procedure raised (`we_raise`):
        /// a container's `pStorage` (round eight W3).
        raised: u8,
        /// Argument i points to a 32-bit `QMSG` (or is the block, one):
        /// a WE procedure gets a 64-bit copy of it below the stack, and its
        /// changes are narrowed back when it returns (round nine W3).
        qmsg: Option<u8>,
        /// These arguments whole: a pointer of a WE program's that no 32-bit
        /// word holds (the reservation area), given to its procedure as
        /// it is (ADR-0213 stage 5b); `args[i]` is 0.
        whole: Vec<(u8, u64)>,
        /// The argument after `block_arg` points this many bytes into the
        /// block; 0: it does not.
        second: u8,
    },
    /// A message for a window without a guest procedure: handled on the
    /// host (`dispatch_builtin_control`).
    Builtin { hwnd: u32, msg: u32, mp1: u32, mp2: u32 },
    /// [`Self::Builtin`] with a WE program's parameters whole, one of them
    /// a pointer into the reservation area, which no word holds: the
    /// handling runs under `with_builtin_mparams`, as a send's does, and
    /// reads the memory where it is (round thirty-four).
    BuiltinWhole { hwnd: u32, msg: u32, mp1: u64, mp2: u64 },
    /// A message as `WinSendMsg` sends it, for a window that belongs to
    /// another thread, which runs its hooks and its procedure
    /// (`pm_send.rs`).
    Message { hwnd: u32, msg: u32, mp1: u64, mp2: u64 },
    /// A message a change of the focus owes, made when its turn comes, if
    /// it still holds then (`pm_focus.rs`).
    Focus(super::pm_focus::FocusNote),
    /// A message a change of place owes a window (`pm_place.rs`), as
    /// [`Self::Focus`].
    Place(super::pm_place::PlaceNote),
    /// What a control tells its owner (`pm_notice.rs`), made a message when
    /// it is its turn.
    Notice(super::pm_notice::Notice),
    /// Wait for the answer to `send`, a step handed to the thread window
    /// `window` belongs to; `stops`: it was a `stop_on_true` one.
    Await { send: u64, window: u32, stops: bool },
}

impl CallStep {
    /// A hook call of `proc_addr` with `args` (which stop the chain on TRUE
    /// when `stop_on_true`).
    pub fn hook(proc_addr: u32, args: Vec<u32>, stop_on_true: bool) -> Self {
        CallStep::Guest { proc_addr, args, block: Vec::new(), block_arg: 0, stop_on_true, window: 0, wide: None, raised: 0, qmsg: None, whole: Vec::new(), second: 0 }
    }

    /// [`Self::hook`] whose argument `at` points to a 32-bit `QMSG`, given
    /// to a WE procedure at 64 bits (round nine W3).
    pub fn hook_qmsg(proc_addr: u32, args: Vec<u32>, at: u8, stop_on_true: bool) -> Self {
        let mut step = Self::hook(proc_addr, args, stop_on_true);
        if let CallStep::Guest { qmsg, .. } = &mut step { *qmsg = Some(at); }
        step
    }

    /// Message `msg` for window `hwnd` with the 32-bit `QMSG` at `pqmsg` as
    /// its first parameter, which its procedure may change; TRUE ends the
    /// chain's calls.
    pub fn ask_qmsg(wnd_proc: u32, hwnd: u32, msg: u32, pqmsg: u32) -> Self {
        let mut step = Self::hook_qmsg(wnd_proc, vec![hwnd, msg, pqmsg, 0], 2, true);
        if let CallStep::Guest { window, .. } = &mut step { *window = hwnd; }
        step
    }

    /// [`Self::hook`] whose arguments of `raised`'s bits are the program's
    /// own pointers, lowered when they reached Warpine, given back raised to
    /// a WE procedure.
    pub fn hook_raised(proc_addr: u32, args: Vec<u32>, raised: u8, stop_on_true: bool) -> Self {
        let mut step = Self::hook(proc_addr, args, stop_on_true);
        if let CallStep::Guest { raised: r, .. } = &mut step { *r = raised; }
        step
    }

    /// [`Self::hook`] whose argument `at` is `va` whole for a WE procedure.
    pub fn hook_whole(proc_addr: u32, args: Vec<u32>, at: u8, va: u64, stop_on_true: bool) -> Self {
        let mut step = Self::hook(proc_addr, args, stop_on_true);
        if let CallStep::Guest { whole, .. } = &mut step { *whole = vec![(at, va)]; }
        step
    }

    /// A call of `proc_addr` with values of the program's own (GLU's
    /// callbacks): a WE procedure gets each whole.
    pub fn hook_values(proc_addr: u32, args: &[u64]) -> Self {
        let mut step = Self::hook(proc_addr, args.iter().map(|&a| a as u32).collect(), false);
        if let CallStep::Guest { whole, .. } = &mut step {
            *whole = args.iter().enumerate().filter(|a| super::we_exec::is_wide(*a.1)).map(|(i, &a)| (i as u8, a)).collect();
        }
        step
    }

    /// A hook call passing `block` as argument `block_arg`.
    pub fn hook_with_block(proc_addr: u32, args: Vec<u32>, block: Vec<u32>, block_arg: usize,
                           stop_on_true: bool) -> Self {
        CallStep::Guest { proc_addr, args, block, block_arg, stop_on_true, window: 0, wide: None, raised: 0, qmsg: None, whole: Vec::new(), second: 0 }
    }

    /// Message `msg` sent to `hwnd`: its procedure `wnd_proc`, or the
    /// built-in handling when that is 0.
    pub fn send(wnd_proc: u32, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Self {
        if wnd_proc == 0 {
            CallStep::Builtin { hwnd, msg, mp1, mp2 }
        } else {
            CallStep::Guest {
                proc_addr: wnd_proc, args: vec![hwnd, msg, mp1, mp2], block: Vec::new(),
                block_arg: 0, stop_on_true: false, window: hwnd, wide: None, raised: 0, qmsg: None, whole: Vec::new(), second: 0,
            }
        }
    }

    /// Message `msg` sent to `hwnd`'s procedure `wnd_proc` with `mp1`, its
    /// mp2 the address of `block`, copied below the caller's stack (empty:
    /// mp2 NULL).
    /// `mp1` is the program's own pointer, given back raised to a WE
    /// procedure (code review of round twelve).
    pub fn send_block(wnd_proc: u32, hwnd: u32, msg: u32, mp1: u32, block: Vec<u32>) -> Self {
        CallStep::Guest { proc_addr: wnd_proc, args: vec![hwnd, msg, mp1, 0], block, block_arg: 3,
                          stop_on_true: false, window: hwnd, wide: None, raised: 1 << 2, qmsg: None, whole: Vec::new(), second: 0 }
    }

    /// Message `msg` for `hwnd`'s procedure `wnd_proc` with Warpine's `block`
    /// as its mp1, and, unless 0, mp2 `second` bytes into it. What the
    /// procedure leaves there is read back ([`CallChain::keeps_blocks`]).
    pub fn ask_block(wnd_proc: u32, hwnd: u32, msg: u32, block: Vec<u32>, second: u8) -> Self {
        CallStep::Guest { proc_addr: wnd_proc, args: vec![hwnd, msg, 0, 0], block, block_arg: 2,
                          stop_on_true: false, window: hwnd, wide: None, raised: 0, qmsg: None, whole: Vec::new(), second }
    }

    /// Message `msg` for `hwnd`'s procedure `wnd_proc` with `block` as its
    /// mp1, and `mp2`.
    pub fn tell_block(wnd_proc: u32, hwnd: u32, msg: u32, block: Vec<u32>, mp2: u32) -> Self {
        let mut step = Self::ask_block(wnd_proc, hwnd, msg, block, 0);
        if let CallStep::Guest { args, .. } = &mut step { args[3] = mp2; }
        step
    }

    /// [`Self::send`] with a WE program's message parameters of 64 bits:
    /// a guest procedure gets them whole (ADR-0188 addendum 5). A window
    /// without one gets the low halves (`Self::send`): a caller of the
    /// program's own lowers a pointer for it first (`Loader::builtin_mparam`);
    /// another program's values are no pointers here.
    /// Message `msg` for built-in window `hwnd` from a WE program's whole
    /// parameters, each already as Warpine's handling reads it (`low`):
    /// whole when one is a pointer into the reservation area (`far`),
    /// else the words.
    pub fn send_builtin(hwnd: u32, msg: u32, whole: (u64, u64), low: (u32, u32), far: bool) -> Self {
        if far { CallStep::BuiltinWhole { hwnd, msg, mp1: whole.0, mp2: whole.1 } }
        else { CallStep::Builtin { hwnd, msg, mp1: low.0, mp2: low.1 } }
    }

    pub fn send_whole(wnd_proc: u32, hwnd: u32, msg: u32, mp1: u64, mp2: u64) -> Self {
        let mut step = Self::send(wnd_proc, hwnd, msg, mp1 as u32, mp2 as u32);
        if let CallStep::Guest { wide, .. } = &mut step
            && (super::we_exec::is_wide(mp1) || super::we_exec::is_wide(mp2)) {
            *wide = Some([mp1, mp2]);
        }
        step
    }
}

/// What a [`CallChain`] does once its calls are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChainThen {
    /// Return this value to the API's caller.
    Return(u32),
    /// Return the caller's own pointer: raised for a WE caller
    /// (`we_raise`; round nine W1: SOM gave an object made in `OBJ_ANY`
    /// memory back at its pool address).
    ReturnRaised(u32),
    /// Return this whole value to a WE caller, its low half to a 32-bit
    /// one (round nine W2: a remote `WinSendMsg`'s result past 32 bits).
    ReturnWide(u64),
    /// `WinSetMultWindowPos` asked the clients of the frames it minimizes,
    /// maximizes or restores (`WM_MINMAXFRAME`): make the changes whose
    /// client answered FALSE, then return TRUE.
    MultMinMax,
    /// The windows of [`CallChain::place`] answered `WM_ADJUSTWINDOWPOS`
    /// (`pm_place.rs`): go on with the places they made of theirs.
    PlaceAdjusted,
    /// They answered `WM_CALCVALIDRECTS`: place them.
    PlaceMeasured,
    /// The client of `frame` was given a message of the frame's first
    /// ([`super::Loader::frame_procedure`]).
    FrameAsked { frame: u32, msg: u32, mp1: u64, mp2: u64 },
    /// `WinSetMsgInterest` / `WinSetClassMsgInterest` asked the
    /// message-control hooks: `fSuccess` at `buf` says whether the interest
    /// changes (`pm_interest.rs`).
    MsgInterest { buf: u32 },
    /// `WinDrawText`'s find-word hooks returned: their break (in the
    /// 3-ULONG block `buf`) is noted for the thread, and the call made
    /// again (`pm_drawtext.rs`).
    FindWord { ordinal: u32, buf: u32, len: u32 },
    /// A message to be auto-dispatched was sent (`pm_interest.rs`): the API
    /// `ordinal` runs again.
    Again { ordinal: u32 },
    /// As `Again`, for a call that goes on with the calls to other programs
    /// (`remote`) or the semaphore wait (`sem`) it had begun: what this
    /// chain runs may make such calls itself, and they are others.
    Resume { ordinal: u32, remote: bool, sem: bool },
    /// The journal-playback hook was asked for its current message, at
    /// `buf` (`pm_journal.rs`): posted as input when due, then `ordinal`
    /// (`WinGetMsg`) runs again, or with `modal` (`[dlg_proc, hwnd_dlg,
    /// hmq]`) the modal loop of that dialog goes on (round nine P1).
    Playback { ordinal: u32, buf: u32, modal: Option<[u32; 3]> },
    /// The message-input hooks (`pm_msginput.rs`) were asked for the next
    /// simulated input in the block at `buf`; then as `Playback`.
    MessageInput { ordinal: u32, buf: u32, modal: Option<[u32; 3]> },
    /// Return the result of the last call made.
    ReturnLast,
    /// A window's parameters sent through its procedure (ADR-0209):
    /// `block` (Warpine's `WNDPARAMS`) freed, the API's result from it.
    WindowParams { block: u32, ask: ParamsAsk },
    /// `WinSubstituteStrings`: the procedure of `hwnd` gave the text for a
    /// marker of the chain's `text` (`pm_subst.rs`), which goes to `out`.
    Substituted { hwnd: u32, out: super::guest_ptr::GuestPtr },
    /// Return TRUE when a `stop_on_true` call returned TRUE.
    ReturnStopped,
    /// A `WinSendMsg` after its send hooks: the message now goes to its
    /// window, and what it answers is the call's result (`pm_send.rs`).
    SendHooked { hwnd: u32, msg: u32, mp1: u64, mp2: u64 },
    /// The send hooks of `send`, another thread's of this program, ran: the
    /// message now goes to its window, then as [`Self::AnswerSent`].
    OwnSentHooked { send: u64, after: super::pm_remote::AfterSent },
    /// The client of `frame` was asked `WM_MINMAXFRAME`: make the change
    /// (`op`, to `target`) unless it said TRUE, and return `ret`.
    MinMaxAsked { frame: u32, op: u32, target: super::pm_minmax::WinRect, ret: u32 },
    /// `WinGetMsg` / `WinPeekMsg` (`ordinal`) after the input hooks, the
    /// message in the `QMSG` at `pqmsg`.
    Message { ordinal: u32, pqmsg: u32, remove: bool, peek: bool },
    /// `WinGetMsg` / `WinPeekMsg` after the windows of the key in the
    /// `QMSG` at `pqmsg` were asked `WM_TRANSLATEACCEL` (`pm_accel.rs`);
    /// `frame_too`: their frame's procedure was among them.
    Accelerator { pqmsg: u32, peek: bool, frame_too: bool },
    /// `WinDlgBox` / `WinLoadDlg` / `WinCreateDlg` sent dialog `hwnd_dlg`
    /// WM_INITDLG (`pm_dlgbuild.rs`, round eight R3): paint it, notify the
    /// focus `focus` unless the answer was TRUE, then run its modal loop
    /// (`modal`, procedure `dlg_proc`, `owner` the frame it disabled) or
    /// return its handle.
    DialogStarted { hwnd_dlg: u32, hmq: u32, dlg_proc: u32, modal: bool, owner: u32 },
    /// An item of dialog `hwnd_dlg`, of the program's own class, was sent
    /// WM_CREATE as it was made (round twelve P1, `pm_dlgbuild.rs`): it is
    /// discarded if it answered TRUE, then the next items are made, then
    /// WM_INITDLG as for [`Self::DialogStarted`] (`params` its mp2).
    DialogItemCreated { hwnd_dlg: u32, hmq: u32, dlg_proc: u32, modal: bool, params: u64 },
    /// The message-filter hooks of a modal loop saw the message in the
    /// `QMSG` at `pqmsg`: dispatch it (unless swallowed) and go on with
    /// the loop.
    ModalLoop { dlg_proc: u32, hwnd_dlg: u32, hmq: u32, pqmsg: u32 },
    /// Messages a standard dialog `hwnd` sent to its dialog procedure
    /// (`FDM_*`, `FNTM_*`; `pm_stddlg.rs`): act on the answers, free the
    /// strings at `buf`, and return `ret` (the default procedure's result).
    StdDialog { hwnd: u32, buf: u32, ret: u32 },
    /// A comparison of container `hwnd`'s sort `job` (`pm_container.rs`):
    /// feed the answer to the sort and ask the next one, or return `ret`
    /// (`keep`: also when the sort could not be applied).
    ContainerSort { hwnd: u32, job: u32, ret: u32, keep: bool },
    /// GLU's tessellator told the program a part of a polygon, or asked it
    /// for a corner's data: on with `job` (`glu_calls.rs`).
    GluJob { job: u32 },
    /// Container `hwnd`'s filter `job` asked its function about every
    /// record: mark the ones it rejected and return TRUE.
    ContainerFilter { hwnd: u32, job: u32 },
    /// `WinDefDlgProc` asked the application's controls of dialog `dlg`
    /// `WM_MATCHMNEMONIC` (`pm_dialog.rs`): the one that said TRUE takes
    /// the focus; returns whether one did.
    DialogMnemonic { dlg: u32 },
    /// The message filters saw the message `WinTrackRect`'s loop took
    /// (`MSGF_TRACK`, `pm_track.rs`): drop it when one returned TRUE, then
    /// make PMWIN call `ordinal` again, which resumes the tracking.
    TrackFilter { ordinal: u32 },
    /// The check-filter hooks were asked about a message (`pm_checkfilter.rs`):
    /// whether one accepted it is noted, then PMWIN call `ordinal` is made
    /// again.
    FilterChecked { ordinal: u32 },
    /// A frame answered `WM_QUERYTRACKINFO` (ADR-0089 phase 2): its answer
    /// noted, the `WM_TRACKFRAME` call made again to start the tracking.
    TrackFrameInfo { ordinal: u32 },
    /// The owner of an MLE or entry field answered its overflow notification
    /// (`pm_controls.rs`): TRUE does the refused message again.
    EditOverflow { hwnd: u32, msg: u32, mp1: u32, mp2: u32, typed: Option<char> },
    /// The owner of MLE `hwnd` was asked about a mouse message in a margin,
    /// or whether a search goes on (`pm_mlenotice.rs`).
    MleMargin { hwnd: u32, msg: u32, mp1: u32, mp2: u32 },
    MleSearch { hwnd: u32, flags: u32, data: super::guest_ptr::GuestPtr, searched: usize },
    /// Messages of `DrgDrag`'s conversation (`pm_drag.rs`): go on with the
    /// step's next messages, or record the `DM_DRAGOVER` reply and wait
    /// for the next input, or end.
    Drag,
    /// `DosLoadModule` ran the `_DLL_InitTerm` of the module `hmod` and of
    /// the modules loaded with it: write the handle to `phmod` when all
    /// succeeded, else give them back (`module_load.rs`).
    LoadModule { hmod: u32, phmod: super::guest_ptr::GuestPtr },
    /// `WrpStartProcess` ran the `_DLL_InitTerm`s of the program's DLLs
    /// (`warpine_api.rs`): into the program, or end it when one failed.
    StartProcess,
    /// `somFree` called the object's `somUninit` (`som.rs`): free it.
    SomFree { obj: u32 },
    /// `somConstructClass` called the class init routine for class data
    /// structure `cds` (`som.rs`): it is no longer being built.
    SomConstructed { cds: u32 },
    /// A root method applied (`som_dispatch.rs`): its result word to `at`
    /// (0: none), TRUE returned.
    SomStoreLast { at: u32 },
    /// `somDispatchL` / `A`: return the word at `at` (a scratch block,
    /// freed).
    SomReturnScratch { at: u32 },
    /// `WinLoadLibrary` ran the `_DLL_InitTerm`s of module `hmod` (and the
    /// modules loaded with it): return the handle (0 when one failed).
    LoadLibrary { hmod: u32 },
    /// The `_DLL_InitTerm(hmod, 1)` of module `hmod` and the modules
    /// unloaded with it ran: free their pages and return `rc`
    /// (`module_load.rs`; `DosFreeModule`, `WinDeleteLibrary` and a load
    /// that failed).
    FreeModule { hmod: u32, rc: u32 },
    /// A handler of RexxStart session `session` returned (`rexxapi.rs`):
    /// give its result to the interpreter and make its next call, or
    /// return from RexxStart.
    Rexx { session: u32 },
    /// The SOM root's initializer (destructor) walk ran (`som.rs`,
    /// ADR-0122): free control block `ctrl`, then object `obj` unless 0,
    /// A class manager's own somLocateClassFile returned the file
    /// (`som.rs`): call its somFindClsInFile there.
    SomFindInFile { mgr: u32, id: u32, major: u32, minor: u32 },
    /// and return `result`.
    SomWalkDone { ctrl: u32, obj: u32, result: u32 },
    /// `somFindClass` (or a sibling) loaded the file of class `id`
    /// (`som.rs`): free the strings at `block`, return the class if it
    /// meets version `major`.`minor`; `how` the file was loaded.
    SomClassLoaded { id: u32, block: u32, how: super::som::SomLoad, first: u32, major: u32, minor: u32 },
    /// The default `SOMLoadModule` loaded module `hmod`: its handle to
    /// `phandle` when its `_DLL_InitTerm`s succeeded.
    SomModuleLoaded { hmod: u32, phandle: u32 },
    /// The program's `SOMClassInitFuncName` returned the initialization
    /// function's name: go on finding class `id` (`som.rs`).
    SomFindClassNamed { id: u32, major: u32, minor: u32, file: u32 },
    /// The kernel made its own `Repository` to ask for class `id`'s
    /// `dllname` (`som.rs`, ADR-0145 addendum): now ask it.
    SomIrRepository { id: u32, why: super::som::DllNameFor },
    /// The Help Manager sent `HM_HELPSUBITEM_NOT_FOUND` to `active`
    /// (`helpmgr.rs`): FALSE shows the extended help panel.
    HelpSubitemNotFound { help: u32, active: u32, extended: u16 },
    /// A file dropped on a `DrgAcceptDroppedFiles` window failed and the
    /// window was sent `DM_DRAGERROR` (`pm_drag.rs`): its answer decides
    /// whether item `item` is tried again (`tries` so far) and whether the
    /// drop goes on.
    DropFileError { hwnd: u32, pdinfo: u32, item: u32, tries: u32 },
    /// The source of item `item` of `pdinfo`, dropped on
    /// `DrgAcceptDroppedFiles` window `hwnd`, was asked to make its file
    /// (`pm_dragfiles.rs`): window `drop` waits for it if it will.
    DropRender { hwnd: u32, drop: u32, pdinfo: u32, item: u32 },
    /// The caller of `DrgDragFiles` was sent a message about file `item` of
    /// the drag of window `hwnd` (`pm_dragfiles.rs`).
    DragFile { hwnd: u32, item: u32, ask: super::pm_dragfiles::DragFileAsk },
    /// The Help Manager sent `HM_QUERY_KEYS_HELP` (`helpmgr.rs`): show the
    /// panel it gave.
    HelpKeys { help: u32 },
    /// A help window asked the program about its page (`help_ask.rs`): its
    /// answer is taken and the next question asked.
    HelpAsked(super::help_ask::Asked),
    /// The `HK_HELP` hooks ran (`pm_message.rs`): unless one returned
    /// TRUE, the Help Manager answers the request.
    HelpAfterHooks { hwnd: u32, mode: i32, topic: u32, sub: u32 },
    /// `somInterfaceRepository` loaded the `Repository` class from
    /// SOMIR.DLL (`som.rs`): free the strings at `block`, make one.
    SomIrClassLoaded { block: u32 },
    /// The repository's `lookup_modifier` returned class `id`'s `dllname`
    /// (or NULL): free the strings at `block`, go on.
    SomDllName { id: u32, block: u32, why: super::som::DllNameFor },
    /// `WM_HITTEST` asked of `hwnd` for the pointer event at the head of
    /// the input queue (`pm_input.rs`): record the answer, then go on as
    /// `after` says.
    HitTest { hwnd: u32, after: super::pm_remote::AfterSent },
    /// A message another program sent (`pm_remote.rs`): answer call `id`
    /// with the window procedure's result, then go on as `after` says.
    /// `calls`: how many calls the chain was to make.
    AnswerSent {
        id: Option<u64>,
        hwnd: u32,
        after: super::pm_remote::AfterSent,
        finish: super::pm_remote::SentFinish,
        calls: u32,
    },
}

/// What a window-parameters chain gives back ([`ChainThen::WindowParams`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParamsAsk {
    /// `WinSetWindowText`: the procedure's BOOL.
    Set,
    /// `WinQueryWindowText`: the string's length in the program's buffer.
    Text { buf: super::guest_ptr::GuestPtr, max: u32 },
    /// `WinQueryWindowTextLength`: the `cchText` given back.
    Length,
    /// A spin button's or combination box's field text through its
    /// subclass (round thirteen P2): settled as
    /// `Loader::field_text_settled`, then `result`, the control's handling's.
    Field { entry: u32, control: u32, code: u32, select_all: bool, result: u32 },
    /// `WinQueryDlgItemShort`: the number the text behind the block is.
    Short { out: super::guest_ptr::GuestPtr, signed: bool },
}

impl ChainThen {
    /// The window a chain that acts on one acts on when it ends, for the
    /// kinds whose end does nothing else: one that is gone by then is
    /// given nothing to do, the chain ending with 0 (ADR-0191 rule 3,
    /// round three). The kinds that also let something go (`StdDialog`'s
    /// buffer, `DropFileError`'s `DRAGINFO`), route an event (`HitTest`)
    /// or run a modal loop (`ModalLoop`, which ends on a destroyed dialog)
    /// look their window up again themselves.
    pub(crate) fn acting_window(&self) -> Option<u32> {
        match *self {
            ChainThen::ContainerSort { hwnd, .. } | ChainThen::ContainerFilter { hwnd, .. }
            | ChainThen::EditOverflow { hwnd, .. } | ChainThen::MleMargin { hwnd, .. } | ChainThen::MleSearch { hwnd, .. }
            | ChainThen::HelpAfterHooks { hwnd, .. } | ChainThen::DragFile { hwnd, .. } => Some(hwnd),
            ChainThen::DialogMnemonic { dlg } => Some(dlg),
            _ => None,
        }
    }

    /// The window of a chain that holds something for it (a buffer, a
    /// drag's items, a press waiting to be routed, a modal loop): when it
    /// is gone, [`Loader::finish_chain`] lets go and ends the chain in a
    /// defined way rather than each helper looking it up again (ADR-0191
    /// addendum, round four).
    pub(crate) fn holding_window(&self) -> Option<u32> {
        match *self {
            ChainThen::StdDialog { hwnd, .. } | ChainThen::DropFileError { hwnd, .. } | ChainThen::DropRender { hwnd, .. } | ChainThen::HitTest { hwnd, .. } => Some(hwnd),
            ChainThen::ModalLoop { hwnd_dlg, .. } => Some(hwnd_dlg),
            _ => None,
        }
    }
}

/// Guest calls an API makes before it returns (see the module comment).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CallChain {
    /// The thread making the calls.
    pub tid: u32,
    /// The calls still to make.
    pub steps: VecDeque<CallStep>,
    /// Result of the last call made.
    pub last: u32,
    /// The last call's whole RAX: a WE window procedure's 64-bit MRESULT,
    /// which `ReturnLast` gives a WE caller whole (code review
    /// 2026-12-14: a send to another thread's window cut it to 32 bits).
    pub last_wide: u64,
    /// Results of the calls made, in order.
    pub results: Vec<u32>,
    /// Whether a `stop_on_true` call returned TRUE.
    pub stopped: bool,
    /// The window of the guest call being made (its step's `window`).
    pub calling: u32,
    /// The window of the call that stopped the chain (0 for none).
    pub answered: u32,
    /// The calls are hook calls: no hooks run for what they do.
    pub hooks: bool,
    /// The calls deliver a message sent to another thread's window
    /// (`WinInSendMsg`).
    pub inter_thread_send: bool,
    /// Its calls tell the windows of a change of the focus: no other thread
    /// changes it meanwhile (`pm_focus.rs`).
    pub changes_focus: bool,
    pub then: ChainThen,
    /// A WE caller's argument registers (RDI, RSI, RDX, RCX, R8, R9), put
    /// back when the API runs again (`ChainEnd::Rerun`, ADR-0188).
    pub we_args: Option<[u64; 6]>,
    /// A step skipped because its window went records a 0 in `results`
    /// too, so the results pair with the steps by position
    /// (`WinSetMultWindowPos`'s answers, [`Self::positional`]).
    pub skips_recorded: bool,
    /// A WE call's 32-bit copies of its structures, which the chain's calls
    /// and its end read: widened back and freed when it ends (round nine
    /// W3, `we_convert.rs`'s `we_struct_call`).
    pub we_kept: Vec<super::we_convert::WeKept>,
    /// The call being made got a 64-bit `QMSG` at `.0` for the 32-bit one
    /// at `.1`, narrowed back when it returns (a step's `qmsg`).
    pub qmsg_back: Option<(u32, u32)>,
    /// The whole message parameters of a `QMSG` Warpine wrote at this
    /// address for its calls (a WE dialog's modal loop; round nine W3
    /// review), kept as the WE hooks change them; at
    /// [`QMSG_WHOLE_IN_BLOCK`], those of the `QMSG` each step is given as
    /// its block (the tracking loop's filters).
    pub qmsg_whole: Option<(u32, [u64; 2])>,
    /// The stand-ins of the SOM call that began the chain: the call's
    /// until the last chain that follows from it ends or is left.
    pub stand_ins: Option<super::we_alias::CallStandIns>,
    /// How many of its first calls are a load's `_DLL_InitTerm(hmod, 0)`s:
    /// one that returns FALSE ends the chain's calls (`module_load.rs`).
    pub inits: u32,
    /// The chain is a built-in window's handling of a message another thread
    /// of this program sent: its end is the answer (`pm_send.rs`).
    pub answers: Option<super::pm_send::Answers>,
    /// The owner drawing its handling queued is done before the chain ends.
    pub owner_calls: bool,
    /// The chain left its wait for thread 1 to take a signal: the return
    /// that follows is no call's.
    pub interrupted: bool,
    /// The chain is a built-in window's answer to a message a dialog's
    /// modal loop dispatched: the loop goes on after it (round fifty-one).
    pub modal: Option<ModalRef>,
    /// The windows a `WinSetWindowPos` places, while they are asked.
    pub place: Option<Box<super::pm_place::PlaceJob>>,
    /// What each call left in its step's block is kept in [`Self::blocks`],
    /// paired with [`Self::results`]; empty when the call was not made.
    pub keeps_blocks: bool,
    pub blocks: Vec<Vec<u32>>,
    /// The block of the call being made, its address and its words.
    pub block_at: Option<(u32, usize)>,
    /// What the call that returned left in it.
    pub block_back: Vec<u32>,
    /// The text whose markers the calls give ([`ChainThen::Substituted`]).
    pub text: Option<Box<super::pm_subst::Substitution>>,
}

/// The modal loop of dialog `hwnd_dlg` (procedure `dlg_proc`), taking
/// queue `hmq`'s messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ModalRef {
    pub dlg_proc: u32,
    pub hwnd_dlg: u32,
    pub hmq: u32,
}

/// [`CallChain::qmsg_whole`]'s address for the `QMSG` a step is given as
/// its block, written below the stack at the call (no `QMSG` is at 0).
pub(crate) const QMSG_WHOLE_IN_BLOCK: u32 = 0;

/// How a finished [`CallChain`] goes on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ChainEnd {
    /// Return this value to the caller.
    Return(u32),
    /// Run PMWIN API `ordinal` again (its arguments are still on the stack).
    Rerun(u32),
    /// Back to the modal loop of dialog `hwnd_dlg`: dispatch `msg` (None
    /// when a filter hook swallowed it), then take the next message.
    ModalLoop { dlg_proc: u32, hwnd_dlg: u32, hmq: u32, msg: Option<OS2Message> },
    /// Go on with another chain (a container sort's next comparison).
    Next(Box<CallChain>),
    /// End the process with this result, through `DosExit` (its exit list
    /// runs).
    Exit(u32),
}

/// DOSCALLS ordinal of `DosExit`.
pub(crate) const ORD_DOS_EXIT: u32 = 234;

/// PMWIN ordinal of `WinSendMsg`.
pub(crate) const ORD_WIN_SEND_MSG: u32 = 920;

impl CallChain {
    pub fn new(tid: u32, steps: Vec<CallStep>, hooks: bool, then: ChainThen) -> Self {
        CallChain { tid, steps: steps.into(), last: 0, last_wide: 0, results: Vec::new(), stopped: false, calling: 0, answered: 0, hooks, inter_thread_send: false, changes_focus: false, then, we_args: None, skips_recorded: false, we_kept: Vec::new(), qmsg_back: None, qmsg_whole: None, stand_ins: None, inits: 0, modal: None, answers: None, owner_calls: false, interrupted: false,
                    place: None, keeps_blocks: false, blocks: Vec::new(), block_at: None, block_back: Vec::new(), text: None }
    }

    /// The chain with a result for every step, skipped ones too
    /// ([`Self::skips_recorded`]).
    pub fn positional(mut self) -> Self {
        self.skips_recorded = true;
        self
    }

    /// A call returned `result`; `stops` = it was a `stop_on_true` call.
    pub fn returned(&mut self, result: u32, stops: bool) {
        self.returned_wide(u64::from(result), result, stops);
    }

    /// A call returned `rax` whole (a WE procedure's 64-bit result); its
    /// low half is what [`Self::returned`] records.
    /// `narrow` is the result as Warpine takes it (a WE program's pointer
    /// lowered, `Loader::we_narrow`), `rax` it whole.
    pub fn returned_wide(&mut self, rax: u64, narrow: u32, stops: bool) {
        let result = narrow;
        self.last_wide = rax;
        self.last = result;
        self.note_result(result);
        if stops && result != 0 {
            self.stopped = true;
            self.answered = self.calling;
            self.steps.clear();
        }
        if result == 0 && self.results.len() <= self.inits as usize { self.steps.clear(); }
    }

    /// `result` of a step, and with it what is in its block.
    fn note_result(&mut self, result: u32) {
        self.results.push(result);
        if self.keeps_blocks { self.blocks.push(std::mem::take(&mut self.block_back)); }
    }

    /// A step's call was not made, its window being gone: with
    /// [`Self::skips_recorded`] it answered 0.
    pub fn skipped(&mut self) {
        if self.skips_recorded { self.note_result(0); }
    }

    /// How many of the chain's `_DLL_InitTerm`s returned TRUE
    /// ([`Self::inits`]).
    pub fn inits_ready(&self) -> u32 {
        self.results.iter().take(self.inits as usize).take_while(|&&r| r != 0).count() as u32
    }
}

impl Loader {
    /// Start `chain`: note what the thread is doing (hooks, an
    /// inter-thread send) and return it as the API's result.
    pub(crate) fn start_chain(&self, chain: CallChain) -> ApiResult {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if chain.hooks { wm.hooks.enter_hook(chain.tid); }
        if chain.inter_thread_send { wm.hooks.enter_send(chain.tid); }
        if chain.changes_focus { wm.focus_changer(chain.tid, true); }
        drop(wm);
        ApiResult::CallChain(Box::new(chain))
    }

    /// The calls of `chain` are made: undo what [`Self::start_chain`] noted
    /// and say how the API ends.
    pub(crate) fn finish_chain(&self, chain: &CallChain) -> ChainEnd {
        let mut end = self.finish_chain_inner(chain);
        // A chain's end changes the window manager as a call does (ADR-0191
        // addendum, rule 5; debug builds).
        self.check_window_invariants("a call chain's end", 0);
        if let ChainEnd::Next(next) = &mut end && next.stand_ins.is_none() { next.stand_ins = chain.stand_ins.clone(); }
        // A chain that follows an API's goes on as its call: made again, it
        // needs the arguments.
        if let ChainEnd::Next(next) = &mut end && next.we_args.is_none() { next.we_args = chain.we_args; }
        // Another thread's sent message: answered with the chain's result,
        // then on with what the thread was doing.
        if let Some(a) = chain.answers {
            // What its windows are owed is told before the answer, as before
            // a call of this thread returns.
            if matches!(end, ChainEnd::Return(_)) && let Some(told) = self.owed_after_chain(chain, &end) { end = ChainEnd::Next(told); }
            let answer = |wide: u64, value: u32| super::pm_send::OwnAnswer { taken: true, wide, value, error: a.error, block: Vec::new() };
            match &mut end {
                ChainEnd::Next(next) => {
                    next.answers = chain.answers;
                    next.owner_calls = true;
                    if chain.inter_thread_send && !next.inter_thread_send {
                        next.inter_thread_send = true;
                        self.shared.window_mgr.lock_or_recover().hooks.enter_send(chain.tid);
                    }
                }
                ChainEnd::Return(v) => {
                    self.answer_own(a.send, answer(self.whole_result(chain, *v), *v));
                    end = self.after_sent(chain.tid, a.after);
                }
                // A call made again has no caller here (as in a modal loop).
                ChainEnd::Rerun(_) => {
                    self.end_track_of(chain.tid);
                    self.answer_own(a.send, answer(0, 0));
                    end = self.after_sent(chain.tid, a.after);
                }
                ChainEnd::ModalLoop { .. } | ChainEnd::Exit(_) => self.answer_own(a.send, answer(0, 0)),
            }
        }
        // A modal loop's: on with the loop, whatever the chain answers (a
        // posted message's result goes nowhere).
        if let Some(ModalRef { dlg_proc, hwnd_dlg, hmq }) = chain.modal {
            // The call to be made again has no caller here: a frame's
            // tracking it would have gone on with ends.
            if matches!(end, ChainEnd::Rerun(_)) {
                self.end_track_of(chain.tid);
            }
            match &mut end {
                ChainEnd::Next(next) => next.modal = chain.modal,
                ChainEnd::Return(_) | ChainEnd::Rerun(_) => end = ChainEnd::ModalLoop { dlg_proc, hwnd_dlg, hmq, msg: None },
                ChainEnd::ModalLoop { .. } | ChainEnd::Exit(_) => {}
            }
        }
        // A WE call's copies its end has read (round nine W3): back to the
        // program, or on with the chain that follows.
        if !chain.we_kept.is_empty() {
            match &mut end {
                ChainEnd::Next(next) => next.we_kept.extend(chain.we_kept.iter().cloned()),
                _ => self.we_release_kept(&chain.we_kept, true),
            }
        }
        end
    }

    /// A frame's tracking on thread `tid`, if there is one, ends.
    fn end_track_of(&self, tid: u32) {
        let track = self.shared.window_mgr.lock_or_recover().tracks.get(&tid).copied();
        if let Some(s) = track { self.finish_track(tid, &s); }
    }

    /// What the end `Return(v)` of `chain` gives the caller: a WE one the
    /// result whole.
    pub(crate) fn whole_result(&self, chain: &CallChain, v: u32) -> u64 {
        match chain.then {
            // The last procedure's whole MRESULT.
            ChainThen::ReturnLast if self.is_we() && chain.last == v => chain.last_wide,
            ChainThen::ReturnRaised(_) if self.is_we() => self.we_raise(v),
            // A dispatched method's result may be a pointer.
            ChainThen::SomReturnScratch { .. } if self.is_we() => self.we_raise(v),
            ChainThen::ReturnWide(w) if self.is_we() => w,
            _ => u64::from(v),
        }
    }

    /// Undo what [`Self::start_chain`] noted for `chain`: its end, or the
    /// program leaving it by an exception (ADR-0207).
    pub(crate) fn end_chain_state(&self, chain: &CallChain) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if chain.hooks { wm.hooks.leave_hook(chain.tid); }
        if chain.inter_thread_send { wm.hooks.leave_send(chain.tid); }
        if chain.changes_focus { wm.focus_changer(chain.tid, false); }
    }

    /// How the call of thread `tid` that places windows goes on.
    fn placed_end(&self, tid: u32, r: ApiResult) -> ChainEnd {
        match r {
            // Its client asked in a chain of its own.
            ApiResult::MinMaxFrame { wnd_proc, client, frame, op, target, ret } => {
                let step = super::pm_send::minmax_step(wnd_proc, client, frame, op, target);
                ChainEnd::Next(Box::new(CallChain::new(tid, vec![step], false, ChainThen::MinMaxAsked { frame, op, target, ret })))
            }
            r => super::helpmgr::chain_end(r),
        }
    }

    fn finish_chain_inner(&self, chain: &CallChain) -> ChainEnd {
        self.end_chain_state(chain);
        // A window the chain acts on, gone while its calls ran: nothing to
        // do, a defined end (ADR-0191 rule 3, round three).
        if let Some(hwnd) = chain.then.acting_window()
            && !self.shared.window_mgr.lock_or_recover().is_window(hwnd) {
            // A sort asked to keep its answer keeps it (as its helper did).
            return ChainEnd::Return(match chain.then { ChainThen::ContainerSort { keep: true, ret, .. } => ret, _ => 0 });
        }
        if let Some(hwnd) = chain.then.holding_window()
            && !self.shared.window_mgr.lock_or_recover().is_window(hwnd) {
            return self.finish_without_window(chain);
        }
        match chain.then {
            ChainThen::Return(v) | ChainThen::ReturnRaised(v) => ChainEnd::Return(v),
            ChainThen::ReturnWide(v) => ChainEnd::Return(v as u32),
            ChainThen::MsgInterest { buf } => ChainEnd::Return(self.msg_interest_done(chain.tid, buf)),
            ChainThen::Again { ordinal } => ChainEnd::Rerun(ordinal),
            ChainThen::Resume { ordinal, remote, sem } => {
                if remote { self.shared.window_mgr.lock_or_recover().remote_sends.mark_resume(chain.tid); }
                if sem { self.resume_sem_wait(chain.tid); }
                ChainEnd::Rerun(ordinal)
            }
            ChainThen::FindWord { ordinal, buf, len } => {
                self.find_word_done(chain.tid, chain.stopped, buf, len);
                ChainEnd::Rerun(ordinal)
            }
            ChainThen::Playback { ordinal, buf, modal } => self.playback_done(chain, ordinal, buf, modal),
            ChainThen::MessageInput { ordinal, buf, modal } => self.message_input_done(chain, ordinal, buf, modal),
            ChainThen::MultMinMax => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                // The innermost call's: a client asked may make the call
                // itself (code review 2026-12-17).
                let asked = wm.mult_minmax.get_mut(&chain.tid).and_then(Vec::pop).unwrap_or_default();
                wm.mult_minmax.retain(|_, calls| !calls.is_empty());
                // A result per step (a positional chain); a frame or client
                // gone is marked (frame 0), not removed, so no answer goes
                // to another frame (code review).
                for ((frame, client, op, target), &r) in asked.into_iter().zip(&chain.results) {
                    if frame == 0 || !wm.is_window(client) { continue; }
                    if r == 0 { wm.finish_minmax(frame, op, target); }
                }
                ChainEnd::Return(1)
            }
            ChainThen::PlaceAdjusted => self.placed_end(chain.tid, self.place_adjusted(chain)),
            ChainThen::PlaceMeasured => self.placed_end(chain.tid, self.place_answered(chain)),
            ChainThen::FrameAsked { frame, msg, mp1, mp2 } =>
                super::helpmgr::chain_end(self.frame_asked_done(chain.tid, frame, msg, (mp1, mp2), chain.last)),
            ChainThen::ReturnLast => ChainEnd::Return(chain.last),
            ChainThen::WindowParams { block, ask } => ChainEnd::Return(self.window_params_done(chain.tid, block, ask, chain.last)),
            ChainThen::Substituted { hwnd, out } => self.substituted(chain, hwnd, out),
            ChainThen::ReturnStopped => ChainEnd::Return(chain.stopped as u32),
            ChainThen::SendHooked { hwnd, msg, mp1, mp2 } => self.send_hooked(chain.tid, hwnd, msg, (mp1, mp2)),
            ChainThen::OwnSentHooked { send, after } =>
                super::helpmgr::chain_end(self.own_sent_message(chain.tid, send, after)),
            ChainThen::MinMaxAsked { frame, op, target, ret } => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if chain.last == 0 && wm.is_window(frame) { wm.finish_minmax(frame, op, target); }
                ChainEnd::Return(ret)
            }
            ChainThen::Message { ordinal, pqmsg, remove, peek } => {
                if chain.stopped {
                    // Swallowed: take the next message — except a peek
                    // that leaves messages in the queue, which would find
                    // the same one again.
                    return if peek && !remove { ChainEnd::Return(0) } else { ChainEnd::Rerun(ordinal) };
                }
                if remove && let Some(r) = self.accelerator_chain(chain.tid, pqmsg, peek) { return super::helpmgr::chain_end(r); }
                let msg = self.finish_hooked_message(pqmsg, true);
                ChainEnd::Return(if peek { 1 } else { (msg != WM_QUIT) as u32 })
            }
            ChainThen::Accelerator { pqmsg, peek, frame_too } => {
                let msg = if chain.stopped { self.read_qmsg(pqmsg).msg } else { self.finish_hooked_message(pqmsg, !frame_too) };
                ChainEnd::Return(if peek { 1 } else { (msg != WM_QUIT) as u32 })
            }
            ChainThen::GluJob { job } => self.glu_job_done(job),
            ChainThen::ContainerSort { hwnd, job, ret, keep } => self.container_sort_step(chain.tid, hwnd, job, ret, keep, chain.last),
            ChainThen::ContainerFilter { hwnd, job } => self.container_filter_step(chain.tid, hwnd, job, chain.last),
            ChainThen::DialogMnemonic { dlg } => self.dialog_mnemonic_done(dlg, chain),
            ChainThen::DialogStarted { hwnd_dlg, hmq, dlg_proc, modal, owner } =>
                self.dialog_started(chain.tid, hwnd_dlg, hmq, dlg_proc, modal, owner, chain.last),
            ChainThen::DialogItemCreated { hwnd_dlg, hmq, dlg_proc, modal, params } =>
                self.dialog_item_created(chain.tid, (hwnd_dlg, hmq), dlg_proc, params, modal, self.whole_answer(chain)),
            ChainThen::EditOverflow { hwnd, msg, mp1, mp2, typed } => self.overflow_answered(hwnd, msg, (mp1, mp2), typed, chain.last),
            ChainThen::MleMargin { hwnd, msg, mp1, mp2 } => self.mle_margin_answered(hwnd, msg, (mp1, mp2), chain.last != 0),
            ChainThen::MleSearch { hwnd, flags, data, searched } => self.mle_search_answered(chain.tid, (hwnd, flags, data), searched, chain.last != 0),
            ChainThen::TrackFrameInfo { ordinal } => {
                self.track_frame_info_done(chain.tid, chain.last);
                ChainEnd::Rerun(ordinal)
            }
            ChainThen::TrackFilter { ordinal } => {
                if chain.stopped {
                    self.shared.window_mgr.lock_or_recover().track_held.remove(&chain.tid);
                }
                ChainEnd::Rerun(ordinal)
            }
            ChainThen::FilterChecked { ordinal } => self.filter_checked(chain.tid, chain.stopped, ordinal),
            ChainThen::Drag => self.drag_chain_done(chain.last),
            ChainThen::LoadModule { hmod, phmod } => self.load_module_done(hmod, phmod, chain),
            ChainThen::SomFree { obj } => ChainEnd::Return(self.som_free_done(obj)),
            ChainThen::SomConstructed { cds } => ChainEnd::Return(self.som_constructed(cds)),
            ChainThen::SomStoreLast { at } => ChainEnd::Return(self.som_store_last(at, chain.last, chain.last_wide)),
            ChainThen::SomReturnScratch { at } => ChainEnd::Return(self.som_return_scratch(at)),
            ChainThen::SomWalkDone { ctrl, obj, result } => ChainEnd::Return(self.som_walk_done(ctrl, obj, result)),
            ChainThen::LoadLibrary { hmod } => self.load_library_done(hmod, chain),
            ChainThen::FreeModule { hmod, rc } => {
                self.free_module_done(hmod);
                ChainEnd::Return(rc)
            }
            ChainThen::Rexx { session } => self.rexx_handler_returned(session, chain.last),
            ChainThen::StartProcess => self.start_inits_done(chain),
            ChainThen::SomClassLoaded { id, block, how, first, major, minor } =>
                self.som_class_loaded(id, block, how, first, (major, minor), chain),
            ChainThen::SomModuleLoaded { hmod, phandle } => self.som_module_loaded(hmod, phandle, chain),
            ChainThen::SomFindClassNamed { id, major, minor, file } =>
                self.som_find_class_named(chain, id, major, minor, file),
            ChainThen::SomFindInFile { mgr, id, major, minor } => self.som_find_in_file(chain, mgr, id, major, minor),
            ChainThen::SomIrRepository { id, why } => self.som_ir_repository_made(chain, id, why),
            ChainThen::HelpSubitemNotFound { help, active, extended } => self.help_subitem_answered(chain, help, active, extended),
            ChainThen::HelpKeys { help } => self.help_keys_answered(chain, help),
            ChainThen::HelpAsked(asked) => self.help_asked(chain, asked),
            ChainThen::DropFileError { hwnd, pdinfo, item, tries } => self.drop_file_answered(chain, hwnd, pdinfo, item, tries),
            ChainThen::DropRender { hwnd, drop, pdinfo, item } => self.drop_render_answered(chain, hwnd, drop, (pdinfo, item)),
            ChainThen::DragFile { hwnd, item, ask } => self.drag_file_answered(chain, hwnd, item, ask),
            ChainThen::HelpAfterHooks { hwnd, mode, topic, sub } => {
                if chain.stopped { ChainEnd::Return(0) } else { super::helpmgr::chain_end(self.help_request(chain.tid, hwnd, mode, topic, sub)) }
            }
            ChainThen::SomIrClassLoaded { block } => self.som_ir_class_loaded(chain, block),
            ChainThen::SomDllName { id, block, why } => self.som_dllname_done(chain, id, block, why),
            ChainThen::HitTest { hwnd, after } => self.hit_test_done(hwnd, after, chain),
            ChainThen::AnswerSent { id, hwnd, after, finish, calls } =>
                self.sent_done(id, hwnd, after, finish, calls, chain),
            ChainThen::StdDialog { hwnd, buf, ret } => {
                self.std_chain_ended(hwnd, buf, ret, &chain.results)
            }
            ChainThen::ModalLoop { dlg_proc, hwnd_dlg, hmq, pqmsg } => {
                // A WE dialog's message keeps its whole parameters while
                // their low halves are the hooks' (round nine W3 review).
                let msg = (!chain.stopped).then(|| {
                    let mut m = self.read_qmsg(pqmsg);
                    m.wide = chain.qmsg_whole.filter(|&(at, w)| at == pqmsg && [w[0] as u32, w[1] as u32] == [m.mp1, m.mp2])
                        .map(|(_, w)| w);
                    m
                });
                ChainEnd::ModalLoop { dlg_proc, hwnd_dlg, hmq, msg }
            }
        }
    }

    /// The end of a chain whose [`ChainThen::holding_window`] went away
    /// while its calls ran: what it holds is let go, and it ends as it
    /// would with nothing to act on.
    fn finish_without_window(&self, chain: &CallChain) -> ChainEnd {
        match chain.then {
            // The dialog's buffer freed and its calls' tags forgotten; the
            // call that started them returns what it would have.
            ChainThen::StdDialog { hwnd, buf, ret } => {
                // With no results, the helper only lets go.
                self.std_chain_done(hwnd, buf, &[]);
                ChainEnd::Return(ret)
            }
            // No target left to render the files: the source hears that
            // this item and the rest failed.
            ChainThen::DropFileError { hwnd, pdinfo, item, .. } | ChainThen::DropRender { hwnd, pdinfo, item, .. } => {
                self.give_up_drop(hwnd, pdinfo, item);
                ChainEnd::Return(0)
            }
            // The press goes to whatever lies under the pointer now, as if
            // the window had been transparent.
            ChainThen::HitTest { hwnd, after } => {
                let mut c = chain.clone();
                c.results = vec![super::pm_input::HT_TRANSPARENT as u32];
                c.last = super::pm_input::HT_TRANSPARENT as u32;
                self.hit_test_done(hwnd, after, &c)
            }
            // The message is dropped; the loop sees its dialog gone and ends.
            ChainThen::ModalLoop { dlg_proc, hwnd_dlg, hmq, .. } => ChainEnd::ModalLoop { dlg_proc, hwnd_dlg, hmq, msg: None },
            _ => ChainEnd::Return(0),
        }
    }

    /// The `QMSG` at `pqmsg` (fields that cannot be read are 0).
    pub(super) fn read_qmsg(&self, pqmsg: u32) -> OS2Message {
        let rd = |o: u32| self.guest_read::<u32>(pqmsg.wrapping_add(o)).unwrap_or(0);
        OS2Message {
            hwnd: rd(QMSG_HWND), msg: rd(QMSG_MSG), mp1: rd(QMSG_MP1), mp2: rd(QMSG_MP2),
            time: rd(QMSG_TIME), x: rd(QMSG_PTL_X) as i32, y: rd(QMSG_PTL_Y) as i32, wide: None,
        }
    }

    /// The hooks a modal loop of dialog `hwnd_dlg` (queue `hmq`) calls for
    /// `msg`: a chain passing the message in a `QMSG` written to `pqmsg`
    /// (free guest stack below the loop's caller): first the input hooks
    /// (`HK_INPUT`, with `PM_REMOVE`), as the loop's `WinGetMsg` would,
    /// then the message-filter hooks with `MSGF_MESSAGEBOX` for a message
    /// box and `MSGF_DIALOGBOX` otherwise. A TRUE from either swallows the
    /// message. None when no hook is set (or the queue's thread runs hooks
    /// now).
    pub(crate) fn modal_filter_chain(&self, dlg_proc: u32, hwnd_dlg: u32, hmq: u32, msg: &OS2Message,
                                     pqmsg: u32) -> Option<Box<CallChain>> {
        let (tid, msgf) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let tid = wm.queue_thread(hmq)?;
            let message_box = wm.get_window(hwnd_dlg).is_some_and(|w| w.message_box);
            (tid, if message_box { MSGF_MESSAGEBOX } else { MSGF_DIALOGBOX })
        };
        let input = self.hooks_to_call(tid, hmq, HK_INPUT);
        let filters = self.hooks_to_call(tid, hmq, HK_MSGFILTER);
        if input.is_empty() && filters.is_empty() {
            return None;
        }
        let fields = [(QMSG_HWND, msg.hwnd), (QMSG_MSG, msg.msg), (QMSG_MP1, msg.mp1), (QMSG_MP2, msg.mp2),
                      (QMSG_TIME, msg.time), (QMSG_PTL_X, msg.x as u32), (QMSG_PTL_Y, msg.y as u32)];
        for (o, v) in fields {
            self.guest_write::<u32>(pqmsg.wrapping_add(o), v)?;
        }
        let steps = input.into_iter().map(|p| CallStep::hook_qmsg(p, vec![MOCK_HAB, pqmsg, PM_REMOVE], 1, true))
            .chain(filters.into_iter().map(|p| CallStep::hook_qmsg(p, vec![MOCK_HAB, pqmsg, msgf], 1, true)))
            .collect();
        let then = ChainThen::ModalLoop { dlg_proc, hwnd_dlg, hmq, pqmsg };
        let mut chain = CallChain::new(tid, steps, true, then);
        chain.qmsg_whole = msg.wide.map(|w| (pqmsg, w));
        match self.start_chain(chain) {
            ApiResult::CallChain(chain) => Some(chain),
            _ => None,
        }
    }

    /// The input hooks let the message in the `QMSG` at `pqmsg` through:
    /// translate an accelerator keystroke in it, as `WinGetMsg` does, and
    /// return its message number.
    /// Without `accelerators` only what a menu makes of it.
    fn finish_hooked_message(&self, pqmsg: u32, accelerators: bool) -> u32 {
        let mut msg = self.read_qmsg(pqmsg);
        let before = (msg.hwnd, msg.msg, msg.mp1, msg.mp2);
        if accelerators { self.translate_queued_accelerator(&mut msg); } else { self.menu_mode_message(&mut msg); }
        if (msg.hwnd, msg.msg, msg.mp1, msg.mp2) != before {
            // The QMSG was checked before the message was taken
            // (`next_message`'s callers, ADR-0193 rule 6).
            for (o, v) in [(QMSG_HWND, msg.hwnd), (QMSG_MSG, msg.msg), (QMSG_MP1, msg.mp1), (QMSG_MP2, msg.mp2)] {
                self.write_out::<u32>(pqmsg.wrapping_add(o), v);
            }
        }
        msg.msg
    }

    /// The `kind` hooks to call for queue `hmq` on thread `tid`: none while
    /// the thread runs hooks already.
    pub(crate) fn hooks_to_call(&self, tid: u32, hmq: u32, kind: i32) -> Vec<u32> {
        let wm = self.shared.window_mgr.lock_or_recover();
        if wm.hooks.in_hook(tid) { Vec::new() } else { wm.hooks.procs(hmq, kind) }
    }

    /// The input hooks `WinGetMsg` / `WinPeekMsg` of thread `tid` call for
    /// a message written to `pqmsg`: none without a `QMSG` to pass them.
    pub(crate) fn input_hooks(&self, tid: u32, pqmsg: u32) -> Vec<u32> {
        let hmq = self.shared.window_mgr.lock_or_recover().thread_queue(tid);
        match hmq {
            Some(hmq) if pqmsg != 0 => self.hooks_to_call(tid, hmq, HK_INPUT),
            _ => Vec::new(),
        }
    }

    /// The journal-record hooks (`HK_JOURNALRECORD`) of thread `tid`'s
    /// queue, for a message written to `pqmsg`: none without one.
    pub(crate) fn journal_record_hooks(&self, tid: u32, pqmsg: u32) -> Vec<u32> {
        let hmq = self.shared.window_mgr.lock_or_recover().thread_queue(tid);
        match hmq {
            Some(hmq) if pqmsg != 0 => self.hooks_to_call(tid, hmq, HK_JOURNALRECORD),
            _ => Vec::new(),
        }
    }

    /// The queue scope `hmq` of `WinSetHook` / `WinReleaseHook` stands for
    /// on thread `tid`: `HMQ_CURRENT` = its queue, NULLHANDLE = the
    /// process, else a live queue. `Err(PMERR_*)` otherwise.
    fn hook_scope(&self, tid: u32, hmq: u32) -> Result<u32, u32> {
        let wm = self.shared.window_mgr.lock_or_recover();
        match hmq {
            HMQ_CURRENT => wm.thread_queue(tid).ok_or(PMERR_NO_MSG_QUEUE),
            PROCESS_SCOPE => Ok(PROCESS_SCOPE),
            h if wm.get_mq(h).is_some() => Ok(h),
            _ => Err(PMERR_INVALID_HMQ),
        }
    }

    /// `WinSetHook(hab, hmq, iHook, pfnHook, hmod)` (928). `hmod` (the DLL
    /// holding a system hook) is not needed: `pfnHook` is an address in
    /// this process either way.
    pub(crate) fn win_set_hook(&self, tid: u32, hmq: u32, kind: i32, pfn: u32) -> ApiResult {
        let scope = match self.hook_scope(tid, hmq) {
            Ok(s) => s,
            Err(code) => return self.pm_fail(tid, code),
        };
        // unverified: the error codes for an unknown hook type or a null
        // procedure.
        if !is_known_hook(kind) || pfn == 0 {
            return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
        }
        // A hook of a kind Warpine calls for no program is refused, not
        // taken and never called (ADR-0249; `we_calls_in.rs` holds the
        // list to the kinds called). The error code is Warpine's own, and
        // kept: a WE program of v0.7.0 looks at it.
        if !called_hook_kind(kind) {
            // Once a process: a program may ask again and again.
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!("WinSetHook: hook kind {kind} is refused: Warpine calls it for no program");
            }
            return self.pm_fail(tid, PMERR_INVALID_PARAMETERS);
        }
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if !wm.hooks.set(scope, kind, pfn) {
                drop(wm);
                return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
            }
            // A new playback hook starts at its first message (code
            // review: it was skipped past, an advance owed to the last).
            if kind == HK_JOURNALPLAYBACK { wm.playback.advance = false; wm.journalled.playback_ended(); }
            if kind == HK_JOURNALRECORD { wm.journalled.recorder_changed(); }
            if kind == HK_MSGINPUT { wm.message_input.hook_changed(pfn); }
        }
        ApiResult::Normal(1)
    }

    /// `WinReleaseHook(hab, hmq, iHook, pfnHook, hmod)` (927): FALSE when
    /// the hook is not set (unverified: the error code).
    pub(crate) fn win_release_hook(&self, tid: u32, hmq: u32, kind: i32, pfn: u32) -> ApiResult {
        let scope = match self.hook_scope(tid, hmq) {
            Ok(s) => s,
            Err(code) => return self.pm_fail(tid, code),
        };
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if !wm.hooks.release(scope, kind, pfn) {
                drop(wm);
                return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
            }
            if kind == HK_JOURNALPLAYBACK { wm.playback.advance = false; wm.journalled.playback_ended(); }
            if kind == HK_JOURNALRECORD { wm.journalled.recorder_changed(); }
            if kind == HK_MSGINPUT { wm.message_input.hook_changed(pfn); }
        }
        ApiResult::Normal(1)
    }

    /// `WinOpenWindowDC` made device context `hdc` for window `hwnd`: the
    /// device-context hooks (`BOOL WindowDCHook(HAB, HDC, HWND, BOOL
    /// flAssociate)`) hear of it, then the call returns it. The destruction
    /// of the window, which frees it, calls them with FALSE
    /// (`pm_destroy.rs`). What they return changes nothing (unverified).
    pub(super) fn window_dc_opened(&self, tid: u32, hwnd: u32, hdc: u32) -> ApiResult {
        let hmq = self.shared.window_mgr.lock_or_recover().thread_queue(tid);
        let procs = hmq.map(|q| self.hooks_to_call(tid, q, HK_WINDOWDC)).unwrap_or_default();
        if procs.is_empty() { return ApiResult::Normal(hdc); }
        let steps = procs.into_iter().map(|p| CallStep::hook(p, vec![MOCK_HAB, hdc, hwnd, 1], false)).collect();
        self.start_chain(CallChain::new(tid, steps, true, ChainThen::Return(hdc)))
    }

    /// `WinCallMsgFilter(hab, pqmsg, msgf)` (905): call the message-filter
    /// hooks of the caller's queue with `pqmsg` and `msgf`; TRUE when one
    /// returned TRUE (the others after it are not called), else FALSE.
    pub(crate) fn win_call_msg_filter(&self, tid: u32, pqmsg: u32, msgf: u32) -> ApiResult {
        let Some(hmq) = self.shared.window_mgr.lock_or_recover().thread_queue(tid) else {
            return self.pm_fail(tid, PMERR_NO_MSG_QUEUE);
        };
        let procs = self.hooks_to_call(tid, hmq, HK_MSGFILTER);
        if procs.is_empty() {
            return ApiResult::Normal(0);
        }
        let steps = procs.into_iter().map(|p| CallStep::hook_qmsg(p, vec![MOCK_HAB, pqmsg, msgf], 1, true)).collect();
        self.start_chain(CallChain::new(tid, steps, true, ChainThen::ReturnStopped))
    }

    /// `WinGetMsg` (`peek` false) / `WinPeekMsg` (`ordinal`) found a
    /// message and wrote it, untranslated, to `pqmsg`: call the input
    /// hooks `procs` of the caller's queue with it (see the module
    /// comment).
    /// The journal-record hooks (`recorders`, `VOID JournalRecordHook(HAB,
    /// PQMSG)`) come first, for an input message: they see it and cannot
    /// swallow it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn input_hook_chain(&self, tid: u32, recorders: Vec<u32>, procs: Vec<u32>, ordinal: u32, pqmsg: u32,
                                   fl: u32, peek: bool) -> ApiResult {
        let steps = recorders.into_iter().map(|p| CallStep::hook_qmsg(p, vec![MOCK_HAB, pqmsg], 1, false))
            .chain(procs.into_iter().map(|p| CallStep::hook_qmsg(p, vec![MOCK_HAB, pqmsg, fl], 1, true)))
            .collect();
        let then = ChainThen::Message { ordinal, pqmsg, remove: fl & PM_REMOVE != 0, peek };
        self.start_chain(CallChain::new(tid, steps, true, then))
    }

    /// The send-hook calls for message `msg` with `mp1` / `mp2` (whole: a
    /// WE program's) sent to window `hwnd` of queue `hmq` by thread `tid`:
    /// an `SMHSTRUCT` for each hook procedure, at the program's width.
    pub(crate) fn send_hook_steps(&self, tid: u32, hmq: u32, (hwnd, msg): (u32, u32), (mp1, mp2): (u64, u64),
                                  inter_thread: bool) -> Vec<CallStep> {
        let smh = smhstruct(hwnd, msg, mp1, mp2, self.is_we());
        self.hooks_to_call(tid, hmq, HK_SENDMSG).into_iter()
            .map(|p| CallStep::hook_with_block(p, vec![MOCK_HAB, 0, inter_thread as u32], smh.clone(), 1, false))
            .collect()
    }
}

/// An `SMHSTRUCT`'s words (`mp2`, `mp1`, `msg`, `hwnd`, `model`): for a
/// WE program (`we`) at its 64-bit layout, 2-byte packed (`os2/pmctl.h`):
/// the `MPARAM`s whole in two words each, 28 bytes (round nine W3).
pub(crate) fn smhstruct(hwnd: u32, msg: u32, mp1: u64, mp2: u64, we: bool) -> Vec<u32> {
    if we {
        vec![mp2 as u32, (mp2 >> 32) as u32, mp1 as u32, (mp1 >> 32) as u32, msg, hwnd, PM_MODEL_2X]
    } else {
        vec![mp2 as u32, mp1 as u32, msg, hwnd, PM_MODEL_2X]
    }
}

/// A 32-bit `QMSG`'s words (`QMSG_HWND` to the reserved word) at a WE
/// program's 64-bit layout (`os2/pm.h`, 40 bytes): `mp1` and `mp2` in two
/// words each, zero-extended but where `whole` gives them (round nine W3).
pub(crate) fn qmsg_words_64(w: [u32; QMSG_WORDS], whole: Option<[u64; 2]>) -> [u32; QMSG64_WORDS] {
    let [mp1, mp2] = match whole {
        Some(v) if [v[0] as u32, v[1] as u32] == [w[2], w[3]] => v,
        _ => [u64::from(w[2]), u64::from(w[3])],
    };
    [w[0], w[1], mp1 as u32, (mp1 >> 32) as u32, mp2 as u32, (mp2 >> 32) as u32, w[4], w[5], w[6], w[7]]
}

/// The other way: a 64-bit `QMSG`'s words narrowed to the 32-bit one's,
/// the `MPARAM`s' low halves.
pub(crate) fn qmsg_words_32(w: [u32; QMSG64_WORDS]) -> [u32; QMSG_WORDS] {
    [w[0], w[1], w[2], w[4], w[6], w[7], w[8], w[9]]
}

/// Words of a 32-bit `QMSG` (32 bytes) and of a WE program's (40).
pub const QMSG_WORDS: usize = 8;
pub const QMSG64_WORDS: usize = 10;
const _: () = assert!(QMSG64_WORDS as u32 * 4 <= CHAIN_BLOCK_BYTES);

/// Byte offsets of the `QMSG` fields.
pub const QMSG_HWND: u32 = 0;
pub const QMSG_MSG: u32 = 4;
pub const QMSG_MP1: u32 = 8;
pub const QMSG_MP2: u32 = 12;
pub const QMSG_TIME: u32 = 16;
pub const QMSG_PTL_X: u32 = 20;
pub const QMSG_PTL_Y: u32 = 24;
/// A `QMSG`'s size: the fields above and `reserved`.
pub const QMSG_BYTES: usize = 32;

#[cfg(test)]
mod tests {
    #[test]
    fn we_programs_may_set_the_hooks_given_values_only() {
        use super::*;
        for k in [HK_HELP, HK_FINDWORD, HK_CODEPAGECHANGED, HK_DESTROYWINDOW, HK_MSGCONTROL] { assert!(called_hook_kind(k), "{k}"); }
        // Round nine W3: given their QMSG / SMHSTRUCT at 64 bits.
        for k in [HK_SENDMSG, HK_INPUT, HK_MSGFILTER, HK_JOURNALRECORD, HK_JOURNALPLAYBACK, HK_CHECKMSGFILTER, HK_MSGINPUT, HK_WINDOWDC] {
            assert!(called_hook_kind(k), "{k}: its structure at 64 bits");
        }
        // Kinds Warpine calls for no program: refused, not left unchecked. `we_calls_in.rs` fails when one comes to be called.
        for k in [HK_LOADER, HK_REGISTERUSERMSG, HK_PLIST_ENTRY, HK_PLIST_EXIT, HK_CALLHOOK, HK_LOCKUP, HK_FLUSHBUF] {
            assert!(!called_hook_kind(k), "{k}: not called, its arguments unchecked");
        }
    }

    /// Round nine W3: a WE hook's SMHSTRUCT and QMSG at the 64-bit layouts
    /// the SDK's headers give (measured: SMHSTRUCT 28 bytes, mp1 at 8, msg
    /// at 16, hwnd 20, model 24; QMSG 40, mp1 8, mp2 16, time 24).
    #[test]
    fn we_hooks_get_their_structures_at_64_bits() {
        use super::*;
        let (mp1, mp2) = (0x1_2345_6789, 0xFEDC_BA98_0000_0042);
        assert_eq!(smhstruct(9, 0x1001, 7, 8, false), vec![8, 7, 0x1001, 9, PM_MODEL_2X], "32-bit: as before");
        assert_eq!(smhstruct(9, 0x1001, mp1, mp2, true),
                   vec![0x42, 0xFEDC_BA98, 0x2345_6789, 1, 0x1001, 9, PM_MODEL_2X], "mp2, mp1 whole, msg, hwnd, model");
        let w32 = [9, 0x1001, 0x2345_6789, 0x42, 500, 10, 20, 0];
        assert_eq!(qmsg_words_64(w32, None), [9, 0x1001, 0x2345_6789, 0, 0x42, 0, 500, 10, 20, 0], "zero-extended");
        assert_eq!(qmsg_words_64(w32, Some([mp1, mp2])), [9, 0x1001, 0x2345_6789, 1, 0x42, 0xFEDC_BA98, 500, 10, 20, 0],
                   "whole where the copy's low halves are theirs");
        assert_eq!(qmsg_words_64(w32, Some([7, mp2]))[2..4], [0x2345_6789, 0], "not when they changed");
        assert_eq!(qmsg_words_32(qmsg_words_64(w32, Some([mp1, mp2]))), w32, "and back");
    }

    #[test]
    fn a_filter_admits_input_when_its_range_holds_some() {
        use super::filter_admits_input;
        use crate::loader::constants::{WM_BUTTON1DOWN, WM_CHAR, WM_QUIT};
        assert!(filter_admits_input(0, 0), "no filter");
        assert!(filter_admits_input(WM_BUTTON1DOWN, WM_BUTTON1DOWN));
        assert!(filter_admits_input(WM_CHAR, WM_CHAR));
        assert!(!filter_admits_input(WM_QUIT, WM_QUIT), "a WM_QUIT filter plays nothing");
        assert!(!filter_admits_input(0x1000, 0xFFFF));
    }

    use super::*;

    /// ADR-0191 addendum (round four): a chain holding something for a
    /// window that went away while its calls ran lets it go and ends in a
    /// defined way: a standard dialog's buffer freed and its answer
    /// returned, a drop with nothing to tell, a press routed on, a modal
    /// loop's message dropped.
    #[test]
    fn a_chain_holding_a_window_that_is_gone_lets_go() {
        let l = crate::loader::Loader::new_mock();
        const GONE: u32 = 0xDEAD_0001;
        let buf = l.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        let std = ChainThen::StdDialog { hwnd: GONE, buf, ret: 9 };
        assert_eq!(std.holding_window(), Some(GONE));
        assert!(matches!(l.finish_chain(&CallChain::new(0, Vec::new(), false, std)), ChainEnd::Return(9)));
        assert_eq!(l.shared.mem_mgr.lock_or_recover().block_size(buf), None, "the dialog's buffer freed");
        let drop = ChainThen::DropFileError { hwnd: GONE, pdinfo: 0, item: 0, tries: 0 };
        assert!(matches!(l.finish_chain(&CallChain::new(0, Vec::new(), false, drop)), ChainEnd::Return(0)));
        let hit = ChainThen::HitTest { hwnd: GONE, after: super::super::pm_remote::AfterSent::Rerun(5) };
        assert!(matches!(l.finish_chain(&CallChain::new(0, Vec::new(), false, hit)), ChainEnd::Rerun(5)));
        // A message the hooks let through is not dispatched to a dialog
        // that is gone.
        l.guest_write::<u32>(0x2000, GONE).unwrap();
        let modal = ChainThen::ModalLoop { dlg_proc: 1, hwnd_dlg: GONE, hmq: 3, pqmsg: 0x2000 };
        assert_eq!(l.finish_chain(&CallChain::new(0, Vec::new(), false, modal)),
                   ChainEnd::ModalLoop { dlg_proc: 1, hwnd_dlg: GONE, hmq: 3, msg: None });
        assert_eq!(ChainThen::Return(7).holding_window(), None);
    }

    /// Round fifty-one: a chain a modal loop's message began goes back to
    /// the loop whatever it would return, a following chain too.
    #[test]
    fn a_chain_of_a_modal_loop_goes_back_to_the_loop() {
        let l = crate::loader::Loader::new_mock();
        let modal = ModalRef { dlg_proc: 1, hwnd_dlg: 2, hmq: 3 };
        for then in [ChainThen::Return(7), ChainThen::Again { ordinal: 9 }] {
            let mut chain = CallChain::new(0, Vec::new(), false, then);
            chain.modal = Some(modal);
            assert_eq!(l.finish_chain(&chain), ChainEnd::ModalLoop { dlg_proc: 1, hwnd_dlg: 2, hmq: 3, msg: None });
        }
    }

    /// ADR-0191 rule 3 (round three): a chain acting on a window that is
    /// gone when its calls end ends with 0 for each such kind, its window's
    /// action not taken.
    #[test]
    fn a_chain_whose_window_is_gone_ends_with_nothing_done() {
        let l = crate::loader::Loader::new_mock();
        const GONE: u32 = 0xDEAD_0001;
        for then in [ChainThen::ContainerSort { hwnd: GONE, job: 1, ret: 0, keep: false },
                     ChainThen::ContainerFilter { hwnd: GONE, job: 1 },
                     ChainThen::DialogMnemonic { dlg: GONE },
                     ChainThen::EditOverflow { hwnd: GONE, msg: 0, mp1: 0, mp2: 0, typed: None },
                     ChainThen::MleMargin { hwnd: GONE, msg: 0, mp1: 0, mp2: 0 },
                     ChainThen::MleSearch { hwnd: GONE, flags: 0, data: crate::loader::guest_ptr::GuestPtr::narrow(0), searched: 0 },
                     ChainThen::HelpAfterHooks { hwnd: GONE, mode: 0, topic: 0, sub: 0 }] {
            assert_eq!(then.acting_window(), Some(GONE));
            let chain = CallChain::new(0, Vec::new(), false, then);
            assert!(matches!(l.finish_chain(&chain), ChainEnd::Return(0)), "{then:?}");
        }
        assert_eq!(ChainThen::Return(7).acting_window(), None, "a chain that acts on no window");
    }

    #[test]
    fn hooks_are_called_queue_first_and_last_set_first() {
        let mut t = HookTable::default();
        assert!(t.set(0x3000, HK_INPUT, 0x100));
        assert!(t.set(0x3000, HK_INPUT, 0x200));
        assert!(t.set(PROCESS_SCOPE, HK_INPUT, 0x300));
        assert!(t.set(0x3000, HK_SENDMSG, 0x400));
        assert!(t.set(0x3001, HK_INPUT, 0x500));
        assert_eq!(t.procs(0x3000, HK_INPUT), vec![0x200, 0x100, 0x300]);
        assert_eq!(t.procs(0x3001, HK_INPUT), vec![0x500, 0x300]);
        assert_eq!(t.procs(0x3000, HK_SENDMSG), vec![0x400]);
        assert_eq!(t.procs(0x3000, HK_HELP), Vec::<u32>::new());
    }

    #[test]
    fn setting_a_hook_again_moves_it_to_the_front() {
        let mut t = HookTable::default();
        t.set(0x3000, HK_INPUT, 0x100);
        t.set(0x3000, HK_INPUT, 0x200);
        t.set(0x3000, HK_INPUT, 0x100);
        assert_eq!(t.procs(0x3000, HK_INPUT), vec![0x100, 0x200]);
    }

    #[test]
    fn release_removes_only_the_matching_hook() {
        let mut t = HookTable::default();
        t.set(0x3000, HK_INPUT, 0x100);
        t.set(0x3000, HK_MSGFILTER, 0x100);
        assert!(!t.release(0x3000, HK_INPUT, 0x999), "not set");
        assert!(!t.release(0x3001, HK_INPUT, 0x100), "other queue");
        assert!(t.release(0x3000, HK_INPUT, 0x100));
        assert!(!t.release(0x3000, HK_INPUT, 0x100), "released once");
        assert_eq!(t.procs(0x3000, HK_MSGFILTER), vec![0x100]);
    }

    #[test]
    fn a_scope_holds_a_bounded_number_of_hooks() {
        let mut t = HookTable::default();
        for p in 0..MAX_HOOKS_PER_SCOPE as u32 {
            assert!(t.set(0x3000, HK_INPUT, 0x1000 + p));
        }
        assert!(!t.set(0x3000, HK_INPUT, 0x9999));
        assert!(t.set(0x3000, HK_INPUT, 0x1000), "an existing one can move to the front");
    }

    #[test]
    fn a_destroyed_queue_loses_its_hooks_but_not_the_process_hooks() {
        let mut t = HookTable::default();
        t.set(0x3000, HK_INPUT, 0x100);
        t.set(PROCESS_SCOPE, HK_INPUT, 0x300);
        t.drop_queue(0x3000);
        t.drop_queue(PROCESS_SCOPE);
        assert_eq!(t.procs(0x3000, HK_INPUT), vec![0x300]);
    }

    #[test]
    fn hook_and_send_depths_nest() {
        let mut t = HookTable::default();
        t.enter_hook(7);
        t.enter_hook(7);
        t.leave_hook(7);
        assert!(t.in_hook(7));
        t.leave_hook(7);
        assert!(!t.in_hook(7));
        t.leave_hook(7); // unbalanced: no underflow
        assert!(!t.in_hook(7));
        t.enter_send(3);
        assert!(t.in_send(3) && !t.in_send(4));
        t.leave_send(3);
        assert!(!t.in_send(3));
        t.enter_send(9);
        t.forget_thread(9);
        assert!(!t.in_send(9));
    }

    #[test]
    fn only_the_documented_hook_types_are_known() {
        assert!(is_known_hook(HK_INPUT) && is_known_hook(HK_FLUSHBUF));
        assert!(!is_known_hook(14) && !is_known_hook(-1) && !is_known_hook(25));
    }

    /// A modal loop's message goes to the input hooks first (with
    /// PM_REMOVE), as its WinGetMsg would, then to the message filters.
    #[test]
    fn a_modal_loop_calls_the_input_hooks_then_the_filters() {
        use crate::loader::{Loader, MutexExt};
        use crate::loader::pm_types::OS2Message;
        let l = Loader::new_mock();
        let (hmq, dlg) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            (hmq, wm.create_window("Dlg".into(), 1, hmq))
        };
        let msg = OS2Message { hwnd: dlg, msg: 0x1000, mp1: 1, mp2: 2, time: 0, x: 0, y: 0, wide: None };
        assert!(l.modal_filter_chain(0x9000, dlg, hmq, &msg, 0x2000).is_none(), "no hooks: no chain");
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            assert!(wm.hooks.set(hmq, HK_MSGFILTER, 0x7100));
            assert!(wm.hooks.set(hmq, HK_INPUT, 0x7000));
        }
        let chain = l.modal_filter_chain(0x9000, dlg, hmq, &msg, 0x2000).expect("a chain");
        let calls: Vec<(u32, Vec<u32>)> = chain.steps.iter().map(|s| match s {
            CallStep::Guest { proc_addr, args, stop_on_true: true, .. } => (*proc_addr, args.clone()),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(calls, vec![(0x7000, vec![MOCK_HAB, 0x2000, PM_REMOVE]), (0x7100, vec![MOCK_HAB, 0x2000, MSGF_DIALOGBOX])]);
        assert_eq!(l.guest_read::<u32>(0x2000 + QMSG_MSG), Some(0x1000));
    }

    /// Round nine W3 review: a WE dialog's message keeps its whole
    /// parameters through the modal loop's hooks, unless a hook changed
    /// their low halves.
    #[test]
    fn a_modal_loops_whole_parameters_survive_its_hooks() {
        use crate::loader::{Loader, MutexExt};
        use crate::loader::pm_types::OS2Message;
        let l = Loader::new_mock();
        let (hmq, dlg) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let dlg = wm.create_window("Dlg".into(), 1, hmq);
            assert!(wm.hooks.set(hmq, HK_MSGFILTER, 0x7100));
            (hmq, dlg)
        };
        let whole = [0x1_0000_0002, 0x3_0000_0004];
        let msg = OS2Message { hwnd: dlg, msg: 0x1000, mp1: 2, mp2: 4, time: 0, x: 0, y: 0, wide: Some(whole) };
        let mut chain = l.modal_filter_chain(0x9000, dlg, hmq, &msg, 0x2000).expect("a chain");
        assert_eq!(chain.qmsg_whole, Some((0x2000, whole)));
        chain.steps.clear();
        let ChainEnd::ModalLoop { msg: Some(m), .. } = l.finish_chain(&chain) else { panic!("the message") };
        assert_eq!(m.wide, Some(whole), "kept");
        l.guest_write::<u32>(0x2000 + QMSG_MP1, 5).unwrap();
        let ChainEnd::ModalLoop { msg: Some(m), .. } = l.finish_chain(&chain) else { panic!("the message") };
        assert_eq!((m.mp1, m.wide), (5, None), "changed by a hook: its value");
    }

    /// Journal-record hooks come before the input hooks, see the QMSG and
    /// cannot swallow it; only input messages are journalled.
    #[test]
    fn journal_record_hooks_see_input_first() {
        use crate::loader::{Loader, MutexExt};
        let l = Loader::new_mock();
        let hmq = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            assert!(wm.hooks.set(hmq, HK_JOURNALRECORD, 0x7200));
            hmq
        };
        let _ = hmq;
        assert_eq!(l.journal_record_hooks(0, 0x2000), vec![0x7200]);
        assert!(l.journal_record_hooks(0, 0).is_empty(), "no QMSG: none");
        let ApiResult::CallChain(c) = l.input_hook_chain(0, vec![0x7200], vec![0x7000], 915, 0x2000, PM_REMOVE, false)
            else { panic!("a chain") };
        let calls: Vec<(u32, Vec<u32>, bool)> = c.steps.iter().map(|s| match s {
            CallStep::Guest { proc_addr, args, stop_on_true, .. } => (*proc_addr, args.clone(), *stop_on_true),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(calls, vec![(0x7200, vec![MOCK_HAB, 0x2000], false), (0x7000, vec![MOCK_HAB, 0x2000, PM_REMOVE], true)]);
        use super::super::constants::{WM_BUTTON1DOWN, WM_CHAR, WM_MOUSEMOVE, WM_PAINT};
        assert!(is_input_msg(WM_MOUSEMOVE) && is_input_msg(WM_BUTTON1DOWN) && is_input_msg(WM_CHAR));
        assert!(!is_input_msg(WM_PAINT));
    }

    #[test]
    fn a_true_result_of_a_stopping_call_ends_the_chain() {
        let steps = vec![CallStep::hook(0x100, vec![1], true), CallStep::hook(0x200, vec![1], true)];
        let mut c = CallChain::new(1, steps, true, ChainThen::ReturnStopped);
        c.steps.pop_front();
        c.returned(0, true);
        assert!(!c.stopped && c.steps.len() == 1);
        c.returned(1, false);
        assert!(!c.stopped, "a call that does not stop the chain");
        c.calling = 0x8001_0002;
        c.returned(5, true);
        assert!(c.stopped && c.steps.is_empty() && c.last == 5);
        assert_eq!(c.answered, 0x8001_0002, "the window of the call that stopped it");
    }

    #[test]
    fn a_send_to_a_window_without_procedure_is_built_in() {
        assert_eq!(CallStep::send(0, 9, WM_USER, 1, 2), CallStep::Builtin { hwnd: 9, msg: WM_USER, mp1: 1, mp2: 2 });
        let CallStep::Guest { args, window, .. } = CallStep::send(0x5000, 9, WM_USER, 1, 2) else { panic!() };
        assert_eq!((args, window), (vec![9, WM_USER, 1, 2], 9));
    }
}
