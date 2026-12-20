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
//! Only calls whose API holds nothing that must be finished can be left
//! ([`leavable`]); any other answers `ERROR_NOT_SUPPORTED`, and the
//! unwinder stops there as it did before (`std::terminate`). WE programs
//! ask too (round nine follow-ups): their stacks and code lie below 4 GB,
//! so the CFA, return address and stack pointer are 32-bit values there as
//! well, zero-extended by their unwinder.

use super::mutex_ext::MutexExt;
use super::pm_hook::ChainThen;
use super::pm_remote::{AfterSent, SentFinish};
use crate::desktop::proto::WinReply;
use super::{CallbackFrame, FrameKind, Loader};
use crate::loader::constants::{ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, NO_ERROR};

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

/// Whether an exception may leave the call of `kind` and its API: one
/// that only gives a result back, or a message another program sent,
/// answered as failed while the thread waited for its own messages
/// (`WinGetMsg`, `WinPeekMsg`, `WinWaitMsg`: a send of its own it waited in
/// would be left half made). A module's `_DLL_InitTerm` at its load is
/// left as an initialization that failed (`DosLoadModule`'s, at both
/// widths; ADR-0207 addendum 2026-12-18): nothing is freed, so the DLL's
/// code the unwinder may be running stays. At its free (`DosFreeModule`,
/// `WinDeleteLibrary`) it is left as a termination that returned: the
/// module is gone, but its objects stay until the process ends, for the
/// same reason (second addendum of 2026-12-18). A window's destruction
/// (a `WM_DESTROY` or a destroy-window hook) is left with its windows
/// removed and no more calls made (third addendum). Dialogs' loops and
/// drags have work left that the API must finish; a chain of
/// SOM's that only gives its result back is left as any other such
/// chain. A `WM_CREATE` left by an exception never answered TRUE: its
/// window stays and the call is left with it made (`*phwndClient` set),
/// as Warpine's reading (code review of round twelve).
fn leavable(kind: &FrameKind) -> bool {
    match kind {
        FrameKind::PmCallback | FrameKind::WmCreate { .. } | FrameKind::MinMaxFrame { .. } | FrameKind::InitTerm { .. }
        | FrameKind::InitTermUnload { .. } | FrameKind::DestroyWindows { .. } => true,
        FrameKind::CallChain { chain, .. } => matches!(chain.then,
            ChainThen::Return(_) | ChainThen::ReturnRaised(_) | ChainThen::ReturnWide(_) | ChainThen::ReturnLast | ChainThen::ReturnStopped
            | ChainThen::LoadModule { .. } | ChainThen::FreeModule { .. } | ChainThen::FreeLibrary { .. }
            | ChainThen::AnswerSent { finish: SentFinish::Reply, after: AfterSent::Rerun(_), .. }),
        _ => is_handler(kind),
    }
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

    /// What a frame the program left holds, let go.
    /// Also those of a thread that ends inside calls (`vcpu_loop`).
    pub(super) fn let_go(&self, frame: CallbackFrame) {
        match frame.kind {
            FrameKind::ExceptionHandler { guest_allocs, .. } => self.free_exception_records(guest_allocs),
            FrameKind::UnwindHandler { mut unwind } => self.free_exception_records(std::mem::take(&mut unwind.allocs)),
            FrameKind::InitTerm { hmod, phmod } => self.module_load_left(hmod, super::guest_ptr::GuestPtr::narrow(phmod)),
            FrameKind::InitTermUnload { hmod, object_bases } => self.module_free_left(hmod, object_bases),
            // The windows go without more calls into the program.
            FrameKind::DestroyWindows { chain } => self.destroy_left(chain),
            // The program that sent the message gets no result.
            FrameKind::CallChain { chain, .. } => {
                // The thread is no longer in its hooks or its send; a WE
                // call's copies are freed (round nine W3).
                self.end_chain_state(&chain);
                self.we_release_kept(&chain.we_kept, false);
                match chain.then {
                    ChainThen::LoadModule { hmod, phmod } => self.module_load_left(hmod, phmod),
                    ChainThen::FreeModule { hmod } | ChainThen::FreeLibrary { hmod } => {
                        let bases = self.shared.dll_mgr.lock_or_recover().pending_free.remove(&hmod).unwrap_or_default();
                        self.module_free_left(hmod, bases);
                    }
                    _ => {}
                }
                if let ChainThen::AnswerSent { id: Some(id), .. } = chain.then
                    && let Some(link) = self.shared.desktop_link.get() {
                    link.answer(id, WinReply::Failed);
                }
            }
            _ => {}
        }
    }

    /// A `DosLoadModule` whose `_DLL_InitTerm` (or an imported module's)
    /// an exception left: as a failed initialization, the program gets no
    /// handle (`*phmod` 0); the call's own result goes nowhere, as the
    /// program goes on at its `catch`.
    fn module_load_left(&self, hmod: u32, phmod: super::guest_ptr::GuestPtr) {
        log::warn!("DosLoadModule: an exception left the _DLL_InitTerm of module {hmod:#x} or a module it imports");
        self.give_module_handle(phmod, 0);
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
mod tests {
    use super::*;

    /// The procedure's CFA for a frame whose API caller's stack is at
    /// `saved_rsp`: its call is set up just below.
    const BELOW: u64 = 0x100;

    fn frame(saved_rsp: u64, kind: FrameKind) -> CallbackFrame {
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

    #[test]
    fn only_calls_with_nothing_left_to_finish_are_left() {
        assert!(leavable(&FrameKind::PmCallback));
        assert!(leavable(&FrameKind::WmCreate { h_frame: 1, veto: false, client_out: crate::loader::guest_ptr::GuestPtr::narrow(0) }));
        assert!(leavable(&FrameKind::InitTerm { hmod: 1, phmod: 0 }), "a load's initialization (ADR-0207 addendum)");
        assert!(leavable(&FrameKind::InitTermUnload { hmod: 1, object_bases: vec![] }), "a free's termination (second addendum)");
        assert!(!leavable(&FrameKind::DlgRunLoop { dlg_proc: 1, hwnd_dlg: 2, hmq: 3 }));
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
    /// `_DLL_InitTerm` at its load (a 32-bit frame, or a chain: a WE DLL's,
    /// or one with imported modules) leaves the program no handle.
    #[test]
    fn leaving_a_modules_initialization_gives_no_handle() {
        use crate::loader::pm_hook::CallChain;
        let l = Loader::new_mock();
        const PHMOD: u32 = 0x3000;
        assert!(l.guest_write::<u32>(PHMOD, 0x5555).is_some());
        let mut stack = vec![frame(0x9008, FrameKind::InitTerm { hmod: 0x1234, phmod: PHMOD })];
        assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa: 0x8F08 }), NO_ERROR);
        assert!(stack.is_empty());
        assert_eq!(l.guest_read::<u32>(PHMOD), Some(0), "no handle");
        assert!(l.guest_write::<u32>(PHMOD, 0x5555).is_some());
        let chain = Box::new(CallChain::new(0, Vec::new(), false, ChainThen::LoadModule { hmod: 0x1234, phmod: crate::loader::guest_ptr::GuestPtr::narrow(PHMOD) }));
        let mut stack = vec![frame(0x9008, FrameKind::CallChain { chain, stops: false })];
        assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa: 0x8F08 }), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PHMOD), Some(0), "no handle from a chain either");
    }

    /// Second ADR-0207 addendum of 2026-12-18: an exception leaving a
    /// module's termination (a 32-bit frame, a WE DLL's chain, or
    /// `WinDeleteLibrary`'s) leaves its objects where they are: the chains'
    /// pages to free are dropped from the pending list, never freed.
    #[test]
    fn leaving_a_modules_termination_keeps_its_objects() {
        use crate::loader::pm_hook::CallChain;
        let l = Loader::new_mock();
        let mut stack = vec![frame(0x9008, FrameKind::InitTermUnload { hmod: 0x1234, object_bases: vec![0x0200_0000] })];
        assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa: 0x8F08 }), NO_ERROR);
        assert!(stack.is_empty());
        for then in [ChainThen::FreeModule { hmod: 0x1234 }, ChainThen::FreeLibrary { hmod: 0x1234 }] {
            l.shared.dll_mgr.lock_or_recover().pending_free.insert(0x1234, vec![0x0200_0000]);
            let chain = Box::new(CallChain::new(0, Vec::new(), false, then));
            let mut stack = vec![frame(0x9008, FrameKind::CallChain { chain, stops: false })];
            assert_eq!(l.callback_query(&mut stack, CallbackQuery::Leave { cfa: 0x8F08 }), NO_ERROR);
            assert!(l.shared.dll_mgr.lock_or_recover().pending_free.is_empty(), "nothing left to free");
        }
    }

    /// Code review 2026-12-17: the program waiting for the answer to a
    /// message this thread was running when it left the call (or ended)
    /// gets one.
    #[test]
    fn a_send_left_unanswered_is_refused() {
        use crate::desktop::client::DesktopLink;
        use crate::desktop::proto::{ClientMsg, ServerMsg, PROTOCOL_VERSION};
        use crate::desktop::transport::Conn;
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
        let then = ChainThen::AnswerSent { id: Some(77), hwnd: 1, after: AfterSent::Rerun(1), finish: SentFinish::Reply, calls: 1 };
        let chain = Box::new(CallChain::new(0, Vec::new(), false, then));
        l.let_go(frame(0x9000, FrameKind::CallChain { chain, stops: false }));
        let (p, _) = server.recv().unwrap().unwrap();
        assert_eq!(ClientMsg::decode(&p), Ok(ClientMsg::Answer { id: 77, reply: WinReply::Failed }));
    }
}
