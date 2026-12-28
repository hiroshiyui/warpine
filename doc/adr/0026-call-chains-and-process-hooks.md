# ADR-0026: Run hooks and broadcast sends as call chains that may re-run the API, and scope system hooks to the process

- **Status:** Accepted (addendum 2026-12-08: the nesting limit, `MAX_FRAME_NESTING`, bounds every host frame)
- **Date:** 2026-11-18
- **Sources:**
  batch 4 (PM messaging and hooks, painting styles);
  `src/loader/pm_hook.rs` (`CallChain`, `CallStep`, `ChainThen`), `src/loader/pm_message.rs`, `src/loader/vcpu.rs` (`continue_call_chain`, `FrameKind::CallChain`), `src/loader/pm_paint_style.rs`, `src/loader/pm_owner.rs`;
  IBM *Presentation Manager Programming Reference* (`WinSetHook`, `WinBroadcastMsg`, `WM_ERASEBACKGROUND`, `WS_SYNCPAINT`); ADR-0020, ADR-0025

## Context

Several PM calls must run guest code before they return to their caller:

- **Hooks** (`WinSetHook`): an input hook sees each message `WinGetMsg` / `WinPeekMsg` is about to return and may change or swallow it.
  A send hook sees each `WinSendMsg` before the window procedure does. `WinCallMsgFilter` returns what the message-filter hooks answered.
- **`WinBroadcastMsg(BMSG_SEND)`** calls the window procedure of every matching window in turn.
- **`WM_ERASEBACKGROUND`** and **`WS_SYNCPAINT`** windows get their message during the painting or invalidating call.

Warpine's APIs are host code running on the calling thread's vCPU loop. Guest code can run only when the vCPU re-enters the guest.
ADR-0025 solved one case, owner drawing: host painting queues `OwnerCall`s, which run when the API returns. Hooks are harder in two ways.
Their result decides what the API itself does: a swallowed message means fetching the next one, and a send must run its hooks before it reaches the procedure.
And there may be any number of them, in a defined order.

OS/2 also has system-wide hooks (`hmq` = NULLHANDLE), which see the messages of every PM program.

## Decision

- **Call chains.** An API that has to run guest code before returning gives back `ApiResult::CallChain`:
  an ordered list of guest calls (`CallStep`s) and what to do afterwards (`ChainThen`).
  The vCPU (`continue_call_chain`) makes the calls one at a time, under `FrameKind::CallChain` frames just below the API caller's stack. It then either:
  - returns a value to the caller (`WinCallMsgFilter`, broadcasts); or
  - **re-runs the API** from its entry point, with its arguments still on the guest stack (`WinSendMsg` after its send hooks; `WinGetMsg` / `WinPeekMsg(PM_REMOVE)` after a hook swallowed the message, which fetches the next one).
  
  Each API keeps its logic in one place and stays restartable, instead of being split into continuation states.
- **No hooks inside hooks.** While a thread runs hook procedures, nothing they do calls hooks again. This bounds recursion, for example a send hook that sends.
- **Erase and sync-paint calls reuse the owner-call queue** of ADR-0025 (`OwnerCallKind::EraseBackground`, `SyncPaint`). They run when the API returns to the window's thread, before its result reaches the caller.
- **A system hook is a process hook.**
  One OS/2 program runs per Warpine host process (ADR-0020), so `hmq` = NULLHANDLE hooks every queue of this process and nothing of other OS/2 programs.
  Queue hooks are called before process hooks; within each set, the hook set last is called first.

## Consequences

- Hooks, broadcasts, `WM_ERASEBACKGROUND` and `WS_SYNCPAINT` run on the right thread before the API returns, as PM requires. The guest cannot tell host code from PM code.
- A re-run API must be idempotent up to the point where it hands back the chain. A re-run `WinGetMsg` must not lose or duplicate a message; tests check this.
- A program cannot hook another OS/2 program's messages, and journal hooks (`HK_JOURNALRECORD` / `PLAYBACK`) are stored but never called. Cross-process hooks would need a host IPC mechanism of their own.
- The modal loops (dialogs, message boxes, tracking) do not call `HK_MSGFILTER` yet: that needs a call chain inside `setup_dlg_dispatch` (`doc/TODOs.md`).
- There are now two ways to call guest code from inside an API:
  the owner-call queue (calls whose results only finish host drawing) and call chains (calls whose results steer the API).
  A new case should use whichever of the two fits, not a third mechanism.

## Addendum (2026-12-08): every host frame is bounded (code review)

The nesting limit, renamed `MAX_FRAME_NESTING` (512, was `MAX_CHAIN_NESTING`), applies to every host frame, not only to call chains:
a window procedure sending itself messages without end grew host memory through the other ten frame kinds (PM callbacks, `WM_MINMAXFRAME`, `WM_CREATE`, DLL initialization, exception and unwind handlers, dialog loops, the `WM_DESTROY` chain, owner drawing).
Every push goes through `vcpu.rs` `push_frame` and its check `frames_allow_a_call`; past the limit the frame is still pushed but the guest goes straight to `CALLBACK_RET_TRAP` (`XCPT_RET_TRAP` for a handler) with EAX 0, so the API finishes as if the procedure had returned 0 (`WinSendMsg` 0, a DLL's initialization failing, a handler continuing the search).
Warpine's choice (unverified): OS/2 bounds this by the thread's stack. Tests:
`vcpu.rs` `every_guest_call_stops_nesting_at_the_limit`, `a_chain_call_without_room_or_nested_too_deep_is_skipped`; `samples/pm_sendnest_test` with `gui_pm_sendnest_test_stops_runaway_nesting`.

**Round 2 (review of the fixes).** A modal dialog loop at the limit hung its thread: its procedure was skipped, so nothing could dismiss it.
At `MAX_FRAME_NESTING` a modal dialog loop now does not call its procedure;
it ends with `DID_ERROR` (`MBID_ERROR` for a message box) through `vcpu.rs` `end_dlg_loop_too_deep` and `finish_dlg_loop`, up front in the `DlgRunLoop` arm for `WinDlgBox` / `WinProcessDlg` (a message box has no procedure and runs on the host, so it is not refused up front), or in `dispatch_dlg_message` when a dispatch is refused.
Other guest calls past the limit are skipped as if they returned 0. For an exception handler that means `XCPT_CONTINUE_SEARCH`:
at the limit, handlers are skipped and the search goes on to the next one, ending in the default action. Warpine's choice (unverified):
OS/2 documents no such limit. Tests: `vcpu.rs` `a_modal_loop_too_deep_ends_with_did_error`; `pm_sendnest_test` (13 checks:
`WinProcessDlg` at the deepest send returns `DID_ERROR`, a dialog at the top level is still dismissed by its procedure); `gui_a_modal_dialog_at_the_nesting_limit_ends_with_did_error`.

## Addendum (2026-12-23): three more hooks, dialog items, and chains in a modal loop (round fifty-one)

**Hooks.** Of the eight kinds stored and never called, the *PM Reference* describes three well enough, and they are called as chains:
`HK_CHECKMSGFILTER` (`pm_checkfilter.rs`; the call asks about one queued message a chain and runs again), `HK_MSGINPUT` (`pm_msginput.rs`; a hook's message is queued as input) and `HK_WINDOWDC` (steps of the chain that opens a window's device context or destroys the window).
The rest stay stored:
`HK_PLIST_ENTRY` and `HK_PLIST_EXIT` have no public values or packet layouts, `HK_CALLHOOK` only a number, and Warpine has nothing for `HK_LOCKUP` and `HK_FLUSHBUF` to tell of.
The choices where the reference is silent are in `doc/unverified.md`.

**Dialog items.** A dialog is a build that goes on item by item (`pm_dlgbuild.rs`), so an item's `WM_CREATE` is sent before the next item exists.
Both ways of calling the program are used, as this record asks:
a chain where the answer steers the API (`WinDlgBox` and its kin), the owner-call queue where the dialog is made in the middle of host work (a notebook's page).

**Modal loops.**
The loop dropped a chain a built-in control answered with, so a change to a subclassed control was made past its subclass, and a radio group's was lost.
The chain now carries the loop it belongs to (`CallChain::modal`), and its end goes back there.
A program that leaves such a call by an exception ends the dialog (ADR-0207).
