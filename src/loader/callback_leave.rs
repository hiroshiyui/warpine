// SPDX-License-Identifier: GPL-3.0-or-later
//! C++ exceptions through Warpine's calls into a program (ADR-0207).
//!
//! A window procedure, a hook or another procedure Warpine calls returns
//! to `CALLBACK_RET_TRAP`, which no unwind table describes, so the SDK's
//! unwinder used to end there. Two calls of WARPINE let it go on into the
//! frame that called the API Warpine made the call from:
//!
//! - `WrpQueryCallbackCaller(cfa, &eip, &esp)`: the API caller's return
//!   address and stack pointer for the callback whose frame's CFA (the
//!   stack pointer just past its `CALLBACK_RET_TRAP`) is `cfa`, both phases;
//! - `WrpLeaveCallback(cfa)`: in phase 2, the program leaves that callback
//!   and every call Warpine made inside it: their frames are dropped and
//!   what they hold let go, as if the API had returned.
//!
//! Every kind of call is decided by [`leave_of`]: left with nothing to
//! do, left with what its API had begun ended by Warpine ([`Loader::let_go`]:
//! a modal loop ended and its dialog destroyed, a presentation space
//! released, a block freed, a thread's note forgotten), or refused with
//! its reason. A refused call answers `ERROR_NOT_SUPPORTED`, and the
//! unwinder stops there as it did before (`std::terminate`). WE programs
//! ask too (round nine follow-ups): their stacks and code lie below 4 GB,
//! so the CFA, return address and stack pointer are 32-bit values there as
//! well, zero-extended by their unwinder.

use super::mutex_ext::MutexExt;
use super::pm_hook::{self, ChainThen};
use super::pm_remote::AfterSent;
use super::{CallbackFrame, FrameKind, Loader};
use crate::loader::constants::{ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, NO_ERROR, TIB_PSTACKLIMIT_OFFSET, TIB_PSTACK_OFFSET};

/// What the unwinder asks of the thread's calls into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallbackQuery {
    /// `WrpQueryCallbackCaller(cfa, peip, pesp)`.
    /// The places are written where the program has them.
    Caller { cfa: u32, peip: super::guest_ptr::GuestPtr, pesp: super::guest_ptr::GuestPtr },
    /// `WrpLeaveCallback(cfa)`.
    Leave { cfa: u32 },
}

/// Whether a frame is an exception or unwind handler's (`XCPT_RET_TRAP`,
/// which the unwinder steps through on its own, ADR-0110).
fn is_handler(kind: &FrameKind) -> bool {
    matches!(kind, FrameKind::ExceptionHandler { .. } | FrameKind::UnwindHandler { .. })
}

/// The index of the callback whose frame has CFA `cfa`: the call
/// returning to `CALLBACK_RET_TRAP` whose procedure's CFA, kept when the
/// call was set up, is `cfa` exactly (ADR-0207 addendum 2026-12-18). The
/// newest such call: one made at the same place after an older one
/// returned replaced it. Matching by the newest frame whose API caller's
/// stack lies above `cfa`, as before, could name the wrong call for a
/// procedure running on a higher stack of its own (a thread's other
/// stack, a coroutine's).
fn caller_frame(stack: &[CallbackFrame], cfa: u64) -> Option<usize> {
    stack.iter().rposition(|f| !is_handler(&f.kind) && f.call_cfa != 0 && f.call_cfa == cfa)
}

/// What an exception leaving a call asks of Warpine (ADR-0207 addendum
/// of round thirty-one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Leave {
    /// The API only gave a result back: nothing is held.
    Nothing,
    /// What the call holds is let go and what its API had begun is ended
    /// ([`Loader::let_go`]).
    Finish,
    /// Not left, for this reason: the unwinder stops there.
    Refused(&'static str),
}

/// The interpreter runs on a host thread of its own and waits for the
/// handler's answer in the middle of a script.
const REXX: &str = "the REXX interpreter waits for the handler's answer in the middle of a script";
/// `WrpStartProcess`' `_DLL_InitTerm`s run before the program's entry.
const NOT_STARTED: &str = "the program has not started: there is no caller to go on in";

/// How a chain is left, by what its end does. Every ending is named: a
/// new one does not compile until it is decided here and in
/// [`Loader::chain_left`].
fn leave_of_chain(then: &ChainThen) -> Leave {
    match then {
        // A result given back, a call made again, a panel shown or a key
        // typed after the answer: nothing was begun.
        ChainThen::Return(_) | ChainThen::ReturnRaised(_) | ChainThen::ReturnWide(_) | ChainThen::ReturnLast
        | ChainThen::ReturnStopped | ChainThen::Again { .. } | ChainThen::Resume { .. } | ChainThen::SendHooked { .. } | ChainThen::MinMaxAsked { .. } | ChainThen::FrameAsked { .. } | ChainThen::PlaceAdjusted | ChainThen::PlaceMeasured | ChainThen::Message { .. }
        | ChainThen::Accelerator { .. } | ChainThen::Substituted { .. }
        | ChainThen::DialogMnemonic { .. } | ChainThen::EditOverflow { .. } | ChainThen::MleMargin { .. } | ChainThen::MleSearch { .. } | ChainThen::SomStoreLast { .. }
        | ChainThen::SomFindClassNamed { .. } | ChainThen::SomFindInFile { .. }
        | ChainThen::SomIrRepository { .. } | ChainThen::HelpSubitemNotFound { .. } | ChainThen::HelpKeys { .. }
        | ChainThen::HelpAfterHooks { .. } => Leave::Nothing,
        // A block freed, a thread's note forgotten, a job dropped, a
        // dialog or a tracking ended, a module's load or free finished.
        ChainThen::MultMinMax | ChainThen::MsgInterest { .. } | ChainThen::FindWord { .. } | ChainThen::Playback { .. }
        | ChainThen::WindowParams { .. } | ChainThen::DialogStarted { .. } | ChainThen::DialogItemCreated { .. }
        | ChainThen::ModalLoop { .. } | ChainThen::StdDialog { .. } | ChainThen::ContainerSort { .. } | ChainThen::GluJob { .. }
        | ChainThen::ContainerFilter { .. } | ChainThen::TrackFilter { .. } | ChainThen::TrackFrameInfo { .. } | ChainThen::FilterChecked { .. }
        | ChainThen::MessageInput { .. }
        | ChainThen::LoadModule { .. } | ChainThen::SomFree { .. } | ChainThen::SomConstructed { .. }
        | ChainThen::SomReturnScratch { .. } | ChainThen::LoadLibrary { .. }
        | ChainThen::SomModuleLoaded { .. } | ChainThen::FreeModule { .. } | ChainThen::SomWalkDone { .. } | ChainThen::SomClassLoaded { .. }
        | ChainThen::SomIrClassLoaded { .. } | ChainThen::SomDllName { .. } | ChainThen::DropFileError { .. }
        | ChainThen::DropRender { .. } | ChainThen::DragFile { .. }
        // The page keeps what it has; the questions about it end.
        | ChainThen::HelpAsked(_)
        // The pointer event that waited for the answer is dropped.
        | ChainThen::HitTest { .. }
        // The sender is answered, as failed or as a window that takes no
        // drop; the thread's own call to another program is given up.
        | ChainThen::AnswerSent { .. } | ChainThen::OwnSentHooked { .. }
        // The drag is over; the window under it hears so later.
        | ChainThen::Drag => Leave::Finish,
        ChainThen::Rexx { .. } => Leave::Refused(REXX),
        ChainThen::StartProcess => Leave::Refused(NOT_STARTED),
    }
}

/// How the call of `kind` and its API are left by an exception. Notes on
/// the kinds decided before round thirty-one:
///
/// - A message another program sent is answered as failed (the thread
///   waited for its own messages in `WinGetMsg`, `WinPeekMsg`,
///   `WinWaitMsg`, or in a modal loop).
/// - A module's `_DLL_InitTerm` at its load is left as an initialization
///   that failed (ADR-0207 addendum 2026-12-18): no memory is freed, so the
///   DLL's code the unwinder may be running stays (`module_load_left`). At its free it is left
///   as a termination that returned: the module is gone, but its objects
///   stay until the process ends, for the same reason (second addendum).
/// - A window's destruction is left with its windows removed and no more
///   calls made (third addendum).
/// - A `WM_CREATE` left by an exception never answered TRUE: its window
///   stays and the call is left with it made (`*phwndClient` set), as
///   Warpine's reading (code review of round twelve).
pub(crate) fn leave_of(kind: &FrameKind) -> Leave {
    match kind {
        FrameKind::PmCallback | FrameKind::WmCreate { .. } | FrameKind::MinMaxFrame { .. } => Leave::Nothing,
        FrameKind::DestroyWindows { .. }
        | FrameKind::DlgRunLoop { .. } | FrameKind::OwnerDraw { .. }
        | FrameKind::ExceptionHandler { .. } | FrameKind::UnwindHandler { .. } => Leave::Finish,
        // Left inside a modal loop: the dialog ends too.
        FrameKind::CallChain { chain, .. } => match leave_of_chain(&chain.then) {
            Leave::Nothing if chain.modal.is_some() || chain.answers.is_some() => Leave::Finish,
            other => other,
        },
    }
}

/// Whether an exception may leave the call of `kind` and its API.
fn leavable(kind: &FrameKind) -> bool {
    !matches!(leave_of(kind), Leave::Refused(_))
}

impl Loader {
    /// Answer `query` from the thread's calls into the program: an `APIRET`.
    pub(crate) fn callback_query(&self, stack: &mut Vec<CallbackFrame>, query: CallbackQuery) -> u32 {
        let cfa = match query { CallbackQuery::Caller { cfa, .. } | CallbackQuery::Leave { cfa } => u64::from(cfa) };
        let Some(at) = caller_frame(stack, cfa) else { return ERROR_INVALID_PARAMETER };
        if !stack[at..].iter().all(|f| leavable(&f.kind)) { return ERROR_NOT_SUPPORTED; }
        match query {
            CallbackQuery::Caller { peip, pesp, .. } => {
                let frame = &stack[at];
                // Below 4 GB at both widths (a WE thread's stack is never in
                // its high-memory window).
                let (Ok(eip), Ok(esp)) = (u32::try_from(frame.saved_rip), u32::try_from(frame.saved_rsp)) else {
                    return ERROR_NOT_SUPPORTED;
                };
                if !self.output_ok_at(peip, 4) || !self.output_ok_at(pesp, 4) {
                    return ERROR_INVALID_PARAMETER;
                }
                if self.write_at::<u32>(peip, eip).is_none() || self.write_at::<u32>(pesp, esp).is_none() {
                    return ERROR_INVALID_PARAMETER;
                }
                NO_ERROR
            }
            CallbackQuery::Leave { .. } => {
                for frame in stack.drain(at..).rev() { self.let_go(frame); }
                NO_ERROR
            }
        }
    }

    /// Let go of the calls into the program that it left without returning
    /// (a window procedure or an exception handler that `longjmp`ed out):
    /// the thread makes a call with its stack at `esp`, at or above where
    /// they began, which code in them never does. Until then a dialog went
    /// on, records stayed allocated, and at the nesting limit no procedure
    /// was called any more (api_abuse). Only within the thread's own stack:
    /// a program that switches stacks inside a procedure has not left it.
    /// (One whose other stack is an array in a caller's frame cannot be told
    /// from one that left: ADR-0110 addendum.)
    pub(crate) fn let_go_of_left(&self, vcpu_id: u32, stack: &mut Vec<CallbackFrame>, esp: u64) {
        let mut own_stack = None;
        while let Some(top) = stack.last() && top.call_cfa != 0 && esp >= top.call_cfa && leavable(&top.kind) {
            let (bottom, end) = *own_stack.get_or_insert_with(|| self.stack_bounds(vcpu_id));
            if top.call_cfa <= bottom || esp >= end { return; }
            let Some(frame) = stack.pop() else { return };
            log::debug!("a call into the program was left: made below {:#x}, the stack is at {esp:#x}", frame.call_cfa);
            self.let_go(frame);
        }
    }

    /// As [`Self::let_go_of_left`], at the return of a call with the stack
    /// at `esp`: those above the one that returns, which is the one made
    /// there. A procedure that returns elsewhere (one that took its
    /// arguments off the stack) is the last one made; only handlers' calls
    /// below its place go then (ADR-0110).
    pub(crate) fn let_go_above_return(&self, stack: &mut Vec<CallbackFrame>, esp: u64) {
        if let Some(at) = stack.iter().rposition(|f| f.call_cfa == esp && esp != 0) {
            for frame in stack.drain(at + 1..).rev() { self.let_go(frame); }
            return;
        }
        while let Some(frame) = stack.pop_if(|f| is_handler(&f.kind) && esp > f.saved_rsp) { self.let_go(frame); }
    }

    /// The stack of the thread on vCPU `vcpu_id` by its TIB: its lowest address and its end;
    /// nothing without a TIB.
    fn stack_bounds(&self, vcpu_id: u32) -> (u64, u64) {
        let tib = self.shared.threads.table.lock_or_recover().tib_of(super::threads::tid_of_vcpu(vcpu_id));
        let word = |at: u32| tib.and_then(|tib| self.guest_read::<u32>(tib.wrapping_add(at)));
        match (word(TIB_PSTACK_OFFSET), word(TIB_PSTACKLIMIT_OFFSET)) {
            (Some(bottom), Some(end)) => (bottom.into(), end.into()),
            _ => (u64::MAX, 0),
        }
    }

    /// What a frame the program left holds, let go.
    /// Also those of a thread that ends inside calls (`vcpu_loop`).
    pub(super) fn let_go(&self, frame: CallbackFrame) {
        match frame.kind {
            FrameKind::ExceptionHandler { guest_allocs, .. } => self.free_exception_records(guest_allocs),
            FrameKind::UnwindHandler { mut unwind } => self.free_exception_records(std::mem::take(&mut unwind.allocs)),
            // The windows go without more calls into the program.
            FrameKind::DestroyWindows { chain } => self.destroy_left(chain),
            // The dialog's procedure, or a window's the loop dispatched to.
            FrameKind::DlgRunLoop { hwnd_dlg, .. } => self.dialog_left(hwnd_dlg, false),
            FrameKind::OwnerDraw { chain, call, hps, .. } => self.owner_call_left(&chain, &call, hps),
            FrameKind::CallChain { chain, .. } => self.let_go_chain(&chain),
            FrameKind::PmCallback | FrameKind::WmCreate { .. } | FrameKind::MinMaxFrame { .. } => {}
        }
    }

    /// What chain `chain` of a call the program left holds, let go.
    pub(super) fn let_go_chain(&self, chain: &pm_hook::CallChain) {
        // The thread is no longer in its hooks or its send; a WE
        // call's copies are freed (round nine W3).
        self.end_chain_state(chain);
        self.we_release_kept(&chain.we_kept, false);
        // The send it waited for goes on without it.
        if let Some(pm_hook::CallStep::Await { send, .. }) = chain.steps.front() { self.forget_own_send(*send); }
        self.chain_left(chain);
        // What another thread sent, a built-in window's handling of which
        // made the calls: answered as not taken.
        if let Some(a) = chain.answers {
            self.answer_own(a.send, super::pm_send::OwnAnswer::gone());
            self.after_left(chain.tid, a.after);
        }
        if let Some(modal) = chain.modal { self.dialog_left(modal.hwnd_dlg, false); }
    }

    /// What the thread `tid` was in when it ran a sent message or a
    /// `WM_HITTEST` that was left: the exception goes through it too.
    fn after_left(&self, tid: u32, after: AfterSent) {
        match after {
            AfterSent::Rerun(ordinal) => self.call_again_left(tid, ordinal),
            AfterSent::ModalLoop { hwnd_dlg, .. } => self.dialog_left(hwnd_dlg, false),
            AfterSent::Resume(_) => self.own_send_left(tid),
            AfterSent::Drag => self.drag_left(tid, 0),
            AfterSent::Chain => if let Some(c) = self.unpark_chain(tid) { self.let_go_chain(&c); },
            AfterSent::SemWait(_) => self.sem_wait_left(tid),
        }
    }

    /// Call `ordinal` of thread `tid` is not made again: a tracking it was
    /// to go on with ends, as with [`ChainThen::TrackFilter`]. (It kept the
    /// pointer, and each later one on the thread failed.)
    fn call_again_left(&self, tid: u32, ordinal: u32) {
        if !matches!(ordinal, super::pm_track::ORD_WIN_TRACK_RECT | super::pm_track::ORD_WIN_DEF_WINDOW_PROC) { return; }
        let track = self.shared.window_mgr.lock_or_recover().tracks.get(&tid).copied();
        if let Some(s) = track.filter(|s| s.resuming()) { self.finish_track(tid, &s); }
    }

    /// What chain `chain` holds, let go, and what its API had begun,
    /// ended, by what its end would have done ([`leave_of_chain`]). Also a
    /// refused kind's, for a thread that ended inside it.
    fn chain_left(&self, chain: &pm_hook::CallChain) {
        let tid = chain.tid;
        let free = |block: u32| if block != 0 { self.shared.mem_mgr.lock_or_recover().free(block); };
        match chain.then {
            ChainThen::Return(_) | ChainThen::ReturnRaised(_) | ChainThen::ReturnWide(_) | ChainThen::ReturnLast
            | ChainThen::ReturnStopped | ChainThen::SendHooked { .. } | ChainThen::MinMaxAsked { .. } | ChainThen::FrameAsked { .. } | ChainThen::PlaceAdjusted | ChainThen::PlaceMeasured | ChainThen::Message { .. } | ChainThen::Accelerator { .. } | ChainThen::Substituted { .. }
            | ChainThen::DialogMnemonic { .. } | ChainThen::EditOverflow { .. } | ChainThen::MleMargin { .. } | ChainThen::MleSearch { .. } | ChainThen::SomStoreLast { .. }
            | ChainThen::SomFindClassNamed { .. } | ChainThen::SomFindInFile { .. }
            | ChainThen::SomIrRepository { .. } | ChainThen::HelpSubitemNotFound { .. } | ChainThen::HelpKeys { .. }
            | ChainThen::HelpAfterHooks { .. } | ChainThen::StartProcess => {}
            ChainThen::Again { ordinal } => self.call_again_left(tid, ordinal),
            ChainThen::Resume { ordinal, remote, sem } => {
                if remote { self.own_send_left(tid); }
                if sem { self.sem_wait_left(tid); }
                self.call_again_left(tid, ordinal);
            }
            // The interpreter waits for an answer that does not come.
            ChainThen::Rexx { session } => self.rexx_left(session),
            ChainThen::Drag => self.drag_left(tid, chain.steps.len()),
            // No frame changes its state: the innermost call's list goes.
            ChainThen::MultMinMax => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if let Some(calls) = wm.mult_minmax.get_mut(&tid) { calls.pop(); }
                wm.mult_minmax.retain(|_, calls| !calls.is_empty());
            }
            // The message stays in the queue, and is asked about again.
            ChainThen::FilterChecked { ordinal } => {
                self.shared.window_mgr.lock_or_recover().filter_checks.remove(&tid);
                self.call_again_left(tid, ordinal);
            }
            // The interest stays as it was.
            ChainThen::MsgInterest { buf } => {
                free(buf);
                self.shared.window_mgr.lock_or_recover().interest_asked.remove(&tid);
            }
            ChainThen::FindWord { buf, .. } | ChainThen::WindowParams { block: buf, .. } => free(buf),
            // The message is not played; the hook may be asked again.
            ChainThen::Playback { buf, modal, .. } => {
                free(buf);
                self.shared.window_mgr.lock_or_recover().playback.playing = None;
                if let Some([_, hwnd_dlg, _]) = modal { self.dialog_left(hwnd_dlg, false); }
            }
            // No input; the hooks may be asked again.
            ChainThen::MessageInput { buf, modal, .. } => {
                free(buf);
                self.shared.window_mgr.lock_or_recover().message_input.forget_thread(tid);
                if let Some([_, hwnd_dlg, _]) = modal { self.dialog_left(hwnd_dlg, false); }
            }
            // Its buffer freed and its calls' tags forgotten.
            ChainThen::StdDialog { hwnd, buf, .. } => self.std_chain_done(hwnd, buf, &[]),
            // The program hears no more of the polygon.
            ChainThen::GluJob { job } => self.glu_job_left(job),
            // The records keep their order and their filtered marks.
            ChainThen::ContainerSort { hwnd, job, .. } | ChainThen::ContainerFilter { hwnd, job } => self.container_job_left(hwnd, job),
            // The caller never got the dialog's handle: it goes.
            ChainThen::DialogStarted { hwnd_dlg, owner, .. } => {
                self.dialog_left(hwnd_dlg, true);
                // A dialog its own WM_INITDLG destroyed before the throw
                // left the owner it disabled so: enabled again, as at the
                // chain's end (code review of round thirty-one).
                if owner != 0 && let Some(f) = self.shared.window_mgr.lock_or_recover().get_window_mut(owner) {
                    f.style &= !crate::loader::constants::WS_DISABLED;
                }
            }
            ChainThen::DialogItemCreated { hwnd_dlg, .. } => self.dialog_left(hwnd_dlg, true),
            ChainThen::ModalLoop { hwnd_dlg, .. } => self.dialog_left(hwnd_dlg, false),
            // The tracking ends as a thread's that ended: the capture goes
            // back, the outline off the screen.
            ChainThen::TrackFilter { .. } | ChainThen::TrackFrameInfo { .. } => {
                let (track, _held) = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    (wm.tracks.get(&tid).copied(), wm.track_held.remove(&tid))
                };
                if let Some(s) = track { self.finish_track(tid, &s); }
            }
            // As a failed initialization: the program gets no handle.
            ChainThen::LoadModule { hmod, phmod } => {
                self.module_load_left(hmod, chain);
                self.give_module_handle(phmod, 0);
            }
            ChainThen::LoadLibrary { hmod } | ChainThen::SomModuleLoaded { hmod, .. } =>
                self.module_load_left(hmod, chain),
            ChainThen::FreeModule { hmod, .. } => {
                let bases = self.shared.dll_mgr.lock_or_recover().pending_free.remove(&hmod).unwrap_or_default();
                self.module_free_left(hmod, bases);
            }
            // The object stays, and may be freed again.
            ChainThen::SomFree { obj } => { self.shared.som.lock_or_recover().freeing.remove(&obj); }
            ChainThen::SomWalkDone { ctrl, obj, .. } => {
                self.som_free_mem(ctrl);
                self.shared.som.lock_or_recover().freeing.remove(&obj);
            }
            // The class is not being built any more: a thread waiting for
            // it goes on, and finds none.
            ChainThen::SomConstructed { cds } => {
                self.shared.som.lock_or_recover().constructing.remove(&cds);
                self.shared.som_constructed.notify_all();
            }
            ChainThen::SomReturnScratch { at } => self.som_release(at),
            ChainThen::SomClassLoaded { block, how, .. } => {
                self.som_free_mem(block);
                if let super::som::SomLoad::Default { hmod } = how { self.module_load_left(hmod, chain); }
            }
            ChainThen::SomIrClassLoaded { block } | ChainThen::SomDllName { block, .. } => {
                self.som_free_mem(block);
            }
            // The source hears that this item and the rest failed.
            ChainThen::DropFileError { hwnd, pdinfo, item, .. } => self.give_up_drop(hwnd, pdinfo, item),
            ChainThen::HelpAsked(asked) => self.help_ask_left(asked),
            ChainThen::DropRender { hwnd, pdinfo, item, .. } => self.give_up_drop(hwnd, pdinfo, item),
            ChainThen::DragFile { hwnd, item, ask } => self.drag_file_left(hwnd, item, ask),
            // The pointer event that waited for the answer is dropped.
            ChainThen::HitTest { hwnd, after } => {
                self.shared.window_mgr.lock_or_recover().hit_test_answered(hwnd, super::pm_input::HT_DISCARD);
                self.after_left(tid, after);
            }
            // The program that sent the message gets no result, and a drag
            // no window that takes its drop.
            ChainThen::OwnSentHooked { send, after } => {
                self.answer_own(send, super::pm_send::OwnAnswer::gone());
                self.after_left(tid, after);
            }
            ChainThen::AnswerSent { id, hwnd, after, finish, .. } => {
                self.sent_left(id, hwnd, finish);
                self.after_left(tid, after);
            }
        }
    }

    /// A `DosFreeModule` or `WinDeleteLibrary` whose `_DLL_InitTerm(hmod,
    /// 1)` an exception left: the module is already gone from the loaded
    /// modules (its handle no longer names it), and the rest of its
    /// termination is skipped, but its objects at `object_bases` are not
    /// freed: the unwinder going on may be the DLL's own copy of the
    /// runtime, running in its code and reading its unwind tables. They
    /// stay until the process ends (second ADR-0207 addendum of
    /// 2026-12-18).
    fn module_free_left(&self, hmod: u32, object_bases: Vec<u32>) {
        log::warn!("DosFreeModule: an exception left the _DLL_InitTerm of module {hmod:#x}; its {} objects stay until the process ends",
                   object_bases.len());
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::desktop::proto::{WinCall, WinReply};
    use super::super::pm_remote::SentFinish;

    /// The procedure's CFA for a frame whose API caller's stack is at
    /// `saved_rsp`: its call is set up just below.
    const BELOW: u64 = 0x100;

    pub(in crate::loader) fn frame(saved_rsp: u64, kind: FrameKind) -> CallbackFrame {
        CallbackFrame { saved_rip: saved_rsp + 0x100, saved_rsp, call_cfa: saved_rsp - BELOW, kind }
    }

    #[test]
    fn the_callback_of_a_frame_is_the_call_whose_cfa_it_is() {
        // An outer window procedure's call (its API's caller at 0x9000),
        // a send made inside it (0x7000), and a handler call below.
        let stack = vec![frame(0x9000, FrameKind::PmCallback), frame(0x7000, FrameKind::PmCallback),
                         frame(0x5000, FrameKind::ExceptionHandler { saved: Box::default(), next_handler: 0, exc_report: 0,
                                                            ctx_record: 0, guest_allocs: Vec::new() })];
        assert_eq!(caller_frame(&stack, 0x7000 - BELOW), Some(1), "the inner send's procedure");
        assert_eq!(caller_frame(&stack, 0x9000 - BELOW), Some(0), "the outer procedure, the inner call left");
        assert_eq!(caller_frame(&stack, 0x5000 - BELOW), None, "a handler's frame is never the callback");
        assert_eq!(caller_frame(&stack, 0x9100), None, "above every call");
        assert_eq!(caller_frame(&stack, 0x6E00), None, "a CFA no call was set up at");
    }

    /// ADR-0207 addendum 2026-12-18: a procedure running on a stack of
    /// its own above the API caller's (a coroutine's, another stack the
    /// thread switched to) whose frame's CFA lies above the inner call's
    /// caller is not taken for the outer call, as the newest frame above
    /// it was before; and a frame not yet set up (`call_cfa` 0) is never
    /// matched.
    #[test]
    fn a_procedure_on_a_higher_stack_names_no_wrong_call() {
        let stack = vec![frame(0x9000, FrameKind::PmCallback), frame(0x7000, FrameKind::PmCallback)];
        assert_eq!(caller_frame(&stack, 0x8000), None, "between the two calls: neither");
        let unset = vec![CallbackFrame { saved_rip: 0, saved_rsp: 0x9000, call_cfa: 0, kind: FrameKind::PmCallback }];
        assert_eq!(caller_frame(&unset, 0), None);
    }

    fn handler(saved_rsp: u64) -> CallbackFrame {
        frame(saved_rsp, FrameKind::ExceptionHandler { saved: Box::default(), next_handler: 0, exc_report: 0,
                                                       ctx_record: 0, guest_allocs: Vec::new() })
    }

    /// Calls the program left by a longjmp end at the next call it makes
    /// from the stack they were made on, whatever their kind (api_abuse:
    /// they stayed until the thread ended, and at the nesting limit no
    /// procedure was called any more).
    #[test]
    fn calls_left_by_a_longjmp_end_at_the_next_call() {
        let l = Loader::new_mock();
        let tib = l.shared.threads.table.lock_or_recover().tib_of(super::super::threads::tid_of_vcpu(0)).unwrap();
        let bounds = |bottom: u32, end: u32| {
            l.system_write::<u32>(tib + TIB_PSTACK_OFFSET, bottom).unwrap();
            l.system_write::<u32>(tib + TIB_PSTACKLIMIT_OFFSET, end).unwrap();
        };
        bounds(0x1000, 0xA000);
        let calls = || vec![frame(0x9000, FrameKind::PmCallback), frame(0x7000, FrameKind::PmCallback), handler(0x5000)];
        let left_at = |esp: u64| { let mut s = calls(); l.let_go_of_left(0, &mut s, esp); s.len() };
        assert_eq!(left_at(0x5000 - BELOW - 8), 3, "the handler makes a call");
        assert_eq!(left_at(0x5000 - BELOW), 2, "the inner procedure does, after its handler left by a longjmp");
        assert_eq!(left_at(0x9000 - BELOW - 8), 1, "the outer one does");
        assert_eq!(left_at(0x9000 - 4), 0, "the same call again, where the first was made");
        assert_eq!(left_at(0xB000), 3, "on another stack: nothing was left");
        bounds(0xB000, 0xC000);
        assert_eq!(left_at(0xB800), 3, "calls made on another stack stay");
        bounds(0x1000, 0xA000);
        let mut refused = vec![chain_frame(0, ChainThen::StartProcess)];
        l.let_go_of_left(0, &mut refused, 0x9800);
        assert_eq!(refused.len(), 1, "a kind that cannot be left");
        let mut unset = vec![CallbackFrame::for_test(FrameKind::PmCallback)];
        l.let_go_of_left(0, &mut unset, 0x9000);
        assert_eq!(unset.len(), 1, "not set up yet");
    }

    /// The procedure that returns is the one called there: calls made in it
    /// and left by a longjmp do not take its place (the thread went on
    /// after the inner call's API).
    #[test]
    fn a_return_is_of_the_call_made_there() {
        let l = Loader::new_mock();
        let calls = || vec![frame(0x9000, FrameKind::PmCallback), frame(0x7000, FrameKind::PmCallback), handler(0x5000)];
        let after = |esp: u64| { let mut s = calls(); l.let_go_above_return(&mut s, esp); s.len() };
        assert_eq!(after(0x9000 - BELOW), 1, "the outer procedure's");
        assert_eq!(after(0x7000 - BELOW), 2);
        assert_eq!(after(0x5000 - BELOW), 3, "the handler's own (ADR-0110)");
        assert_eq!(after(0x5000 - BELOW + 16), 3, "it took its arguments off the stack");
        assert_eq!(after(0x7000 - BELOW + 16), 2, "a procedure that did: its handler was left, itself not");
    }

    #[test]
    fn only_calls_with_nothing_left_to_finish_are_left() {
        assert!(leavable(&FrameKind::PmCallback));
        assert!(leavable(&FrameKind::WmCreate { h_frame: 1, veto: false, client_out: crate::loader::guest_ptr::GuestPtr::narrow(0) }));
        assert!(leavable(&FrameKind::DlgRunLoop { dlg_proc: 1, hwnd_dlg: 2, hmq: 3 }), "a dialog's loop (round thirty-one)");
    }

    pub(crate) fn chain_frame(tid: u32, then: ChainThen) -> CallbackFrame {
        frame(0x9000, FrameKind::CallChain { chain: Box::new(pm_hook::CallChain::new(tid, Vec::new(), false, then)), stops: false })
    }

    /// Round thirty-one: the kinds that stay refused, each with its
    /// reason; every other ending is left (the match in `leave_of_chain`
    /// names them all, so a new one is decided before it compiles). A drag
    /// and a message run during a send of the thread's own are left since
    /// round eighty-one.
    #[test]
    fn the_refused_kinds_have_their_reasons() {
        use crate::loader::pm_minmax::WinRect;
        let refused = |then: ChainThen| match leave_of(&chain_frame(0, then).kind) { Leave::Refused(why) => Some(why), _ => None };
        assert_eq!(refused(ChainThen::Rexx { session: 1 }), Some(REXX));
        assert_eq!(refused(ChainThen::StartProcess), Some(NOT_STARTED));
        let sent = |finish, after| ChainThen::AnswerSent { id: Some(1), hwnd: 2, after, finish, calls: 1 };
        let modal = AfterSent::ModalLoop { dlg_proc: 1, hwnd_dlg: 2, hmq: 3 };
        let target = WinRect { x: 0, y: 0, cx: 1, cy: 1 };
        for then in [ChainThen::Drag, sent(SentFinish::Reply, AfterSent::Resume(1)), sent(SentFinish::Reply, AfterSent::Drag),
                     sent(SentFinish::Drag { msg: 1, pdinfo: 0 }, AfterSent::Rerun(1)),
                     sent(SentFinish::HostDrop { stage: 0, pdinfo: 0, x: 0, y: 0 }, AfterSent::Rerun(1)),
                     sent(SentFinish::LazyDrag { stage: 0, pdinfo: 0, x: 0, y: 0 }, AfterSent::Rerun(1)),
                     ChainThen::HitTest { hwnd: 1, after: AfterSent::Resume(1) },
                     sent(SentFinish::Reply, modal), sent(SentFinish::MinMax { op: 1, target }, AfterSent::Rerun(1)),
                     ChainThen::HitTest { hwnd: 1, after: modal }, ChainThen::ModalLoop { dlg_proc: 1, hwnd_dlg: 2, hmq: 3, pqmsg: 0 },
                     ChainThen::MsgInterest { buf: 0 }, ChainThen::FindWord { ordinal: 1, buf: 0, len: 0 },
                     ChainThen::ContainerSort { hwnd: 1, job: 1, ret: 1, keep: false }, ChainThen::GluJob { job: 1 }, ChainThen::SomConstructed { cds: 1 },
                     ChainThen::TrackFilter { ordinal: 1 }, ChainThen::FilterChecked { ordinal: 1 },
                     ChainThen::MessageInput { ordinal: 1, buf: 0, modal: None }, ChainThen::MultMinMax] {
            assert_eq!(leave_of(&chain_frame(0, then).kind), Leave::Finish, "{then:?}");
        }
        assert_eq!(leave_of(&chain_frame(0, ChainThen::SendHooked { hwnd: 1, msg: 2, mp1: 0, mp2: 0 }).kind), Leave::Nothing);
        assert_eq!(leave_of(&FrameKind::PmCallback), Leave::Nothing);
        // A call inside a refused one is not left either.
        let l = Loader::new_mock();
        let mut stack = vec![chain_frame(0, ChainThen::Rexx { session: 1 }), frame(0x7000, FrameKind::PmCallback)];
        let cfa = stack[0].call_cfa as u32;
        assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa }), ERROR_NOT_SUPPORTED);
        assert_eq!(stack.len(), 2, "nothing dropped");
    }

    /// A REXX program whose handler is left ends, and so does its thread:
    /// it waited for the handler's answer for good.
    #[test]
    fn leaving_a_rexx_handler_ends_the_program() {
        let l = Loader::new_mock();
        let (then, done) = crate::loader::rexxapi::tests::in_a_handler(&l);
        l.let_go(chain_frame(0, then));
        let started = std::time::Instant::now();
        while !done() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10), "the interpreter goes on waiting");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Round eighty-one: every ending that ran in a modal loop takes the
    /// dialog with it: a playback, a message-input hook, a message another
    /// program sent, a hit test.
    #[test]
    fn leaving_a_call_in_a_modal_loop_ends_the_dialog() {
        let endings: [fn(u32) -> ChainThen; 4] = [
            |dlg| ChainThen::Playback { ordinal: 1, buf: 0, modal: Some([0x1234, dlg, 1]) },
            |dlg| ChainThen::MessageInput { ordinal: 1, buf: 0, modal: Some([0x1234, dlg, 1]) },
            |dlg| ChainThen::AnswerSent { id: None, hwnd: 1, after: AfterSent::ModalLoop { dlg_proc: 0x1234, hwnd_dlg: dlg, hmq: 1 },
                                          finish: SentFinish::Reply, calls: 1 },
            |dlg| ChainThen::HitTest { hwnd: 1, after: AfterSent::ModalLoop { dlg_proc: 0x1234, hwnd_dlg: dlg, hmq: 1 } }];
        for then in endings {
            let l = Loader::new_mock();
            let (owner, dlg) = modal_dialog(&l, true);
            l.let_go(chain_frame(0, then(dlg)));
            assert!(!disabled(&l, owner), "{:?}", then(dlg));
            assert!(!l.shared.window_mgr.lock_or_recover().is_window(dlg), "{:?}", then(dlg));
        }
    }

    /// Round eighty-one: SOM's endings free the words a walk, a scratch
    /// argument or a class's loading had, and an object being freed may be
    /// freed again.
    #[test]
    fn leaving_soms_calls_frees_their_words() {
        use crate::loader::som::{DllNameFor, SomLoad};
        let l = Loader::new_mock();
        let endings: [fn(u32) -> ChainThen; 5] = [
            |at| ChainThen::SomWalkDone { ctrl: at, obj: 0x6000, result: 0 },
            |at| ChainThen::SomReturnScratch { at },
            |at| ChainThen::SomClassLoaded { id: 1, block: at, how: SomLoad::Program, first: 0, major: 0, minor: 0 },
            |at| ChainThen::SomIrClassLoaded { block: at },
            |at| ChainThen::SomDllName { id: 1, block: at, why: DllNameFor::Locate }];
        for then in endings {
            let at = l.som_scratch(16).unwrap();
            l.shared.som.lock_or_recover().freeing.insert(0x6000);
            l.let_go(chain_frame(0, then(at)));
            assert!(!l.som_free_mem(at), "{:?}: freed already", then(at));
        }
        l.let_go(chain_frame(0, ChainThen::SomWalkDone { ctrl: 0, obj: 0x6000, result: 0 }));
        assert!(!l.shared.som.lock_or_recover().freeing.contains(&0x6000));
    }

    /// What a call was to go on with waits while its chain's end tells the
    /// windows of a change; left there, it is given up as well.
    #[test]
    fn leaving_what_follows_a_resumed_call_gives_its_batch_and_its_wait_up() {
        const TID: u32 = 3;
        let l = Loader::new_mock();
        l.shared.window_mgr.lock_or_recover().remote_sends.begin(TID, Vec::new());
        l.let_go(chain_frame(TID, ChainThen::Resume { ordinal: 1, remote: false, sem: true }));
        assert_eq!(l.shared.window_mgr.lock_or_recover().remote_sends.depth(TID), 1);
        l.let_go(chain_frame(TID, ChainThen::Resume { ordinal: 1, remote: true, sem: false }));
        assert_eq!(l.shared.window_mgr.lock_or_recover().remote_sends.depth(TID), 0);
    }

    /// Round eighty-one: the thread's own call to another program, left by
    /// a message it ran while it waited, is given up: the calls it had
    /// still to make are forgotten, and an outer one goes on.
    #[test]
    fn leaving_a_send_during_a_send_gives_the_outer_one_up() {
        const TID: u32 = 3;
        for then in [ChainThen::AnswerSent { id: None, hwnd: 1, after: AfterSent::Resume(1), finish: SentFinish::Reply, calls: 1 },
                     ChainThen::HitTest { hwnd: 1, after: AfterSent::Resume(1) }] {
            let l = Loader::new_mock();
            {
                let mut wm = l.shared.window_mgr.lock_or_recover();
                for _ in 0..2 { wm.remote_sends.begin(TID, vec![(0x77, WinCall::Drag { msg: 1, pdinfo: 0, x: 0, y: 0 })]); }
            }
            l.let_go(chain_frame(TID, then));
            assert_eq!(l.shared.window_mgr.lock_or_recover().remote_sends.depth(TID), 1, "the innermost only: {then:?}");
            l.let_go(chain_frame(TID, then));
            assert_eq!(l.shared.window_mgr.lock_or_recover().remote_sends.depth(TID), 0);
        }
    }

    /// A modal dialog with its owner's frame, as `WinDlgBox` runs it.
    fn modal_dialog(l: &Loader, destroy: bool) -> (u32, u32) {
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let hmq = wm.create_mq(850);
        wm.tid_to_hmq.insert(0, hmq);
        wm.register_class("App".into(), 0x1234, 0);
        let owner = wm.create_window("App".into(), super::super::constants::HWND_DESKTOP, hmq);
        let dlg = wm.create_window("App".into(), super::super::constants::HWND_DESKTOP, hmq);
        wm.get_window_mut(dlg).unwrap().owner = owner;
        wm.begin_modal_dialog(dlg, destroy);
        (owner, dlg)
    }

    fn disabled(l: &Loader, hwnd: u32) -> bool {
        l.shared.window_mgr.lock_or_recover().get_window(hwnd).is_some_and(|w| w.style & super::super::constants::WS_DISABLED != 0)
    }

    /// Round thirty-one: an exception out of a dialog procedure, caught
    /// around `WinDlgBox`, ends the loop: the owner takes input again and
    /// the dialog is gone, no procedure called; `WinProcessDlg`'s dialog
    /// stays, dismissed.
    #[test]
    fn leaving_a_dialogs_loop_ends_it() {
        let l = Loader::new_mock();
        let (owner, dlg) = modal_dialog(&l, true);
        assert!(disabled(&l, owner));
        let mut stack = vec![frame(0x9000, FrameKind::DlgRunLoop { dlg_proc: 0x1234, hwnd_dlg: dlg, hmq: 1 })];
        let cfa = stack[0].call_cfa as u32;
        assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa }), NO_ERROR);
        assert!(!disabled(&l, owner), "the owner is enabled again");
        assert!(!l.shared.window_mgr.lock_or_recover().is_window(dlg), "WinDlgBox's dialog is destroyed");
        assert!(l.shared.window_mgr.lock_or_recover().destroying.is_empty());

        let l = Loader::new_mock();
        let (owner, dlg) = modal_dialog(&l, false);
        // The message-filter hooks of its loop were running.
        l.let_go(chain_frame(0, ChainThen::ModalLoop { dlg_proc: 0x1234, hwnd_dlg: dlg, hmq: 1, pqmsg: 0 }));
        assert!(!disabled(&l, owner));
        assert!(l.shared.window_mgr.lock_or_recover().is_window(dlg), "WinProcessDlg's dialog stays");

        // One still being made (WM_INITDLG threw): no caller has its handle.
        let l = Loader::new_mock();
        let (owner, dlg) = modal_dialog(&l, false);
        l.let_go(chain_frame(0, ChainThen::DialogStarted { hwnd_dlg: dlg, hmq: 1, dlg_proc: 0x1234, modal: true, owner }));
        assert!(!disabled(&l, owner));
        assert!(!l.shared.window_mgr.lock_or_recover().is_window(dlg));

        // One its WM_INITDLG destroyed before it threw: that enabled its
        // owner, and leaving finds nothing to end.
        let l = Loader::new_mock();
        let (owner, dlg) = modal_dialog(&l, true);
        l.shared.window_mgr.lock_or_recover().destroy_window(dlg);
        assert!(!disabled(&l, owner));
        l.let_go(chain_frame(0, ChainThen::DialogStarted { hwnd_dlg: dlg, hmq: 1, dlg_proc: 0x1234, modal: true, owner }));
        assert!(!disabled(&l, owner));
    }

    /// Round thirty-one: an owner call left by an exception frees its
    /// presentation space, ends the thread's owner chain (the next one
    /// can start), and ends the modal loop it was to go on with.
    #[test]
    fn leaving_an_owner_call_releases_what_it_held() {
        use crate::loader::pm_owner::{OwnerCall, OwnerCallKind, OwnerChain, OwnerThen};
        let l = Loader::new_mock();
        let (owner, dlg) = modal_dialog(&l, true);
        let hmq = l.shared.window_mgr.lock_or_recover().thread_queue(0).unwrap();
        let hps = l.owner_ps(owner);
        assert!(l.shared.window_mgr.lock_or_recover().owner_drawing.insert(hmq));
        let kind = FrameKind::OwnerDraw {
            chain: Box::new(OwnerChain { hmq, then: OwnerThen::DlgLoop { dlg_proc: 0x1234, hwnd_dlg: dlg, hmq }, items_only: false }),
            call: OwnerCall { control: owner, kind: OwnerCallKind::UserButton }, hps, block_at: 0, block_len: 0,
        };
        assert_eq!(leave_of(&kind), Leave::Finish);
        l.let_go(frame(0x9000, kind));
        let wm = l.shared.window_mgr.lock_or_recover();
        assert!(!wm.ps_map.contains_key(&hps), "its presentation space is freed");
        assert!(wm.owner_drawing.is_empty(), "the thread's chain has ended");
        assert!(!wm.is_window(dlg), "and the dialog whose loop it ran in");
    }

    /// Round thirty-one: a chain with work after its calls, left, frees
    /// its block and forgets what its start noted for the thread.
    #[test]
    fn leaving_a_chain_lets_go_what_it_holds() {
        use crate::loader::pm_interest::InterestTarget;
        const TID: u32 = 3;
        let l = Loader::new_mock();
        let block = || l.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        let held = |b: u32| l.shared.mem_mgr.lock_or_recover().block_size(b).is_some();

        let buf = block();
        l.shared.window_mgr.lock_or_recover().interest_asked.insert(TID, super::super::pm_interest::Asked::Interest(InterestTarget::Window(1), 1, 1));
        l.let_go(chain_frame(TID, ChainThen::MsgInterest { buf }));
        assert!(!held(buf) && l.shared.window_mgr.lock_or_recover().interest_asked.is_empty(), "the interest is not changed");

        for then in [|buf| ChainThen::FindWord { ordinal: 1, buf, len: 4 },
                     |buf| ChainThen::WindowParams { block: buf, ask: pm_hook::ParamsAsk::Set },
                     |buf| ChainThen::Playback { ordinal: 1, buf, modal: None },
                     |buf| ChainThen::StdDialog { hwnd: 1, buf, ret: 0 }] {
            let buf = block();
            l.let_go(chain_frame(TID, then(buf)));
            assert!(!held(buf), "{:?}", then(buf));
        }

        l.shared.window_mgr.lock_or_recover().mult_minmax.insert(TID, vec![Vec::new(), Vec::new()]);
        l.let_go(chain_frame(TID, ChainThen::MultMinMax));
        assert_eq!(l.shared.window_mgr.lock_or_recover().mult_minmax.get(&TID).map(Vec::len), Some(1), "the innermost call's list only");
        l.let_go(chain_frame(TID, ChainThen::MultMinMax));
        assert!(l.shared.window_mgr.lock_or_recover().mult_minmax.is_empty());

        // A class's build that was left: a thread waiting for it goes on.
        l.shared.som.lock_or_recover().constructing.insert(0x5000, TID);
        l.shared.som.lock_or_recover().freeing.insert(0x6000);
        l.let_go(chain_frame(TID, ChainThen::SomConstructed { cds: 0x5000 }));
        l.let_go(chain_frame(TID, ChainThen::SomFree { obj: 0x6000 }));
        let som = l.shared.som.lock_or_recover();
        assert!(som.constructing.is_empty() && som.freeing.is_empty());
    }

    /// Round thirty-one: a `WM_HITTEST` left by an exception drops the
    /// pointer event that waited for its answer, so the input behind it
    /// is read.
    #[test]
    fn leaving_a_hit_test_drops_its_event() {
        use crate::loader::pm_input::HitAsk;
        let l = Loader::new_mock();
        l.shared.window_mgr.lock_or_recover().hit_ask = Some(HitAsk { hmq: 1, hwnd: 0x77, mp1: 0 });
        l.let_go(chain_frame(0, ChainThen::HitTest { hwnd: 0x77, after: AfterSent::Rerun(1) }));
        assert!(l.shared.window_mgr.lock_or_recover().hit_ask.is_none());
    }

    /// ADR-0207's third addendum of 2026-12-18: an exception leaving a
    /// frame's WM_DESTROY removes the frame and its client with no more
    /// calls into the program; no window is left marked as destroying.
    #[test]
    fn leaving_a_destruction_removes_its_windows() {
        use super::super::pm_destroy::DestroyStart;
        let l = Loader::new_mock();
        let (hframe, client) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(850);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("App".into(), 0x1234, 0);
            let frame = wm.create_window("App".into(), super::super::constants::HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            (frame, client)
        };
        let DestroyStart::Start(mut chain) = l.shared.window_mgr.lock_or_recover().begin_destroy(hframe, Some(0), 1) else {
            panic!("no destruction")
        };
        assert_eq!(l.advance_destroy(&mut chain), Some((hframe, 0x1234)), "WM_DESTROY to the frame first");
        let mut stack = vec![frame(0x9000, FrameKind::DestroyWindows { chain })];
        let cfa = stack[0].call_cfa as u32;
        assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa }), NO_ERROR);
        let wm = l.shared.window_mgr.lock_or_recover();
        assert!(!wm.is_window(hframe) && !wm.is_window(client), "both removed, the client sent nothing");
        assert!(wm.destroying.is_empty());
    }

    /// Round nine follow-ups: a WE program's unwinder is told the caller
    /// of its window procedure's call (its 8-byte return address's frame)
    /// and leaves it, as a 32-bit program's is.
    #[test]
    fn a_we_programs_unwinder_finds_and_leaves_its_call() {
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut stack = vec![CallbackFrame { saved_rip: 0x0001_2345, saved_rsp: 0x9008, call_cfa: 0x8F00, kind: FrameKind::PmCallback }];
        const OUT: u32 = 0x3000;
        let q = CallbackQuery::Caller { cfa: 0x8F00, peip: crate::loader::guest_ptr::GuestPtr::narrow(OUT), pesp: crate::loader::guest_ptr::GuestPtr::narrow(OUT + 4) };
        assert_eq!(l.callback_query(&mut stack, q), NO_ERROR);
        assert_eq!((l.guest_read::<u32>(OUT), l.guest_read::<u32>(OUT + 4)), (Some(0x0001_2345), Some(0x9008)));
        assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa: 0x8F00 }), NO_ERROR);
        assert!(stack.is_empty(), "the call is left");
        assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa: 0x8F00 }), ERROR_INVALID_PARAMETER);
        // A frame past 4 GB cannot be told in 32 bits: refused.
        let mut stack = vec![CallbackFrame { saved_rip: 0x1_0000_0000, saved_rsp: 0x9008, call_cfa: 0x8F00, kind: FrameKind::PmCallback }];
        assert_eq!(l.callback_query(&mut stack, q), ERROR_NOT_SUPPORTED);
    }

    /// ADR-0207 addendum 2026-12-18: an exception leaving a DLL's
    /// `_DLL_InitTerm` at its load leaves the program no handle.
    #[test]
    fn leaving_a_modules_initialization_gives_no_handle() {
        use crate::loader::pm_hook::CallChain;
        let l = Loader::new_mock();
        const PHMOD: u32 = 0x3000;
        assert!(l.guest_write::<u32>(PHMOD, 0x5555).is_some());
        let chain = Box::new(CallChain::new(0, Vec::new(), false, ChainThen::LoadModule { hmod: 0x1234, phmod: crate::loader::guest_ptr::GuestPtr::narrow(PHMOD) }));
        let mut stack = vec![frame(0x9008, FrameKind::CallChain { chain, stops: false })];
        assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa: 0x8F08 }), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PHMOD), Some(0), "no handle");
    }

    /// Second ADR-0207 addendum of 2026-12-18: an exception leaving a
    /// module's termination leaves its objects where they are: the chain's
    /// pages to free are dropped from the pending list, never freed.
    #[test]
    fn leaving_a_modules_termination_keeps_its_objects() {
        use crate::loader::pm_hook::CallChain;
        let l = Loader::new_mock();
        l.shared.dll_mgr.lock_or_recover().pending_free.insert(0x1234, vec![0x0200_0000]);
        let chain = Box::new(CallChain::new(0, Vec::new(), false, ChainThen::FreeModule { hmod: 0x1234, rc: 0 }));
        let mut stack = vec![frame(0x9008, FrameKind::CallChain { chain, stops: false })];
        assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa: 0x8F08 }), NO_ERROR);
        assert!(l.shared.dll_mgr.lock_or_recover().pending_free.is_empty(), "nothing left to free");
    }

    /// Code review 2026-12-17: the program waiting for the answer to a
    /// message this thread was running when it left the call (or ended)
    /// gets one. A drag's message is answered as by a window that takes no
    /// drop (round eighty-one): the drag of the other program goes on.
    #[test]
    fn a_send_left_unanswered_is_refused() {
        use crate::desktop::client::DesktopLink;
        use crate::desktop::proto::{ClientMsg, ServerMsg, PROTOCOL_VERSION};
        use crate::desktop::transport::Conn;
        use crate::loader::pm_drag::{DM_DRAGOVER, DM_DROP, DOR_NEVERDROP};
        use crate::loader::pm_hook::CallChain;
        let (client, server) = Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let _ = server.recv().unwrap().unwrap(); // Hello
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 4, width: 800, height: 600,
                                              frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(), None).unwrap();
            server
        });
        let link = DesktopLink::handshake(client).unwrap();
        let server = t.join().unwrap();
        server.set_recv_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let l = Loader::new_mock();
        let _ = l.shared.desktop_link.set(link);
        for (finish, want) in [(SentFinish::Reply, WinReply::Failed),
                               (SentFinish::Drag { msg: DM_DRAGOVER, pdinfo: 0 }, WinReply::Value(DOR_NEVERDROP)),
                               (SentFinish::Drag { msg: DM_DROP, pdinfo: 0 }, WinReply::Value(0))] {
            let then = ChainThen::AnswerSent { id: Some(77), hwnd: 1, after: AfterSent::Rerun(1), finish, calls: 1 };
            let chain = Box::new(CallChain::new(0, Vec::new(), false, then));
            l.let_go(frame(0x9000, FrameKind::CallChain { chain, stops: false }));
            let (p, _) = server.recv().unwrap().unwrap();
            assert_eq!(ClientMsg::decode(&p), Ok(ClientMsg::Answer { id: 77, reply: want }), "{finish:?}");
        }
    }
}
