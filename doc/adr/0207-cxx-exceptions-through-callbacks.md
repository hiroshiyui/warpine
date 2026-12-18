# ADR-0207: C++ exceptions through Warpine's calls into a program

- **Status:** Accepted
- **Date:** 2026-12-17
- **Relates to:** ADR-0026 (call chains), ADR-0103 (the C++ runtime and unwinder), ADR-0107 (exceptions across modules), ADR-0110 (`DosUnwindException`, exceptions from traps)

## Context

Warpine calls into a program on its thread: window procedures from `WinDispatchMsg` or `WinSendMsg`, hooks, owner drawing, a DLL's `_DLL_InitTerm`. Each call returns to `CALLBACK_RET_TRAP` (`0x010003FE`), which Warpine catches to finish the API that made the call. No unwind table describes that address, so the SDK's unwinder (`sdk/libcxx/unwind.c`) ended there. A C++ exception thrown in a window procedure ended the program through `std::terminate`, even when the code that called `WinDispatchMsg` had a `catch` for it (ADR-0103: "an exception must not cross a call into Warpine").

Warpine knows each such call's API caller: its frames (`CallbackFrame`, on the vCPU thread's `callback_stack`) hold the caller's return address and stack pointer. The callee-saved registers need nothing more. Warpine makes the call with them as the API's caller left them, and the procedure's own frame restores them, as its unwind table says.

The API being left may have work left half done: windows half destroyed (`WM_DESTROY`), a module half loaded (`_DLL_InitTerm`), a modal dialog's loop, a drag, a send to another program waited for. Each kind of call would have to be undone by its own rule.

## Decision

1. **Two calls of WARPINE, for the unwinder** (32-bit programs):
   - `WrpQueryCallbackCaller(ULONG ulCfa, PULONG pulEip, PULONG pulEsp)` (WARPINE.42) gives the return address and stack pointer of the API caller of the call whose frame has CFA `ulCfa`. The CFA is the stack pointer just past its `CALLBACK_RET_TRAP`.
   - `WrpLeaveCallback(ULONG ulCfa)` (WARPINE.43) says the program leaves that call. Its frame, and the frames of every call Warpine made inside it, are dropped, and what they hold is let go, as if the API had returned.
   - Both are answered in the vCPU loop, which holds `callback_stack` (`loader/callback_leave.rs`, `ApiResult::CallbackFrames`). The call is the innermost one, not an exception handler's, whose API's caller's stack lies above `ulCfa`. None found: `ERROR_INVALID_PARAMETER`.
2. **The unwinder steps through `CALLBACK_RET_TRAP`.** It steps into the API caller with `WrpQueryCallbackCaller`, in both phases and in `_Unwind_Backtrace`. In phase 2 it calls `WrpLeaveCallback` before going on. Phase 2 has by then run every cleanup in the frames inside the call. Its next landing pad is in the API's caller, or above it.
3. **Only calls with nothing left to finish can be left.** These are:
   - a window procedure's call from `WinDispatchMsg`, `WinSendMsg` or `WinCallWindowProc`;
   - `WM_CREATE` from `WinCreateStdWindow` (the window stays made);
   - `WM_MINMAXFRAME` (the frame keeps its state);
   - a chain whose end only returns a value: `WinCallMsgFilter`'s hooks, a broadcast, DDE's sends, a send to another thread's window;
   - a message another program sent, received while the thread waited for its own messages (`WinGetMsg`, `WinPeekMsg`, `WinWaitMsg`). The sender's call fails.

   Leaving a chain undoes what its start noted: the thread is out of its hooks again (a thread inside a hook calls none) and out of its send (`WinInSendMsg`).

   Any other call answers `ERROR_NOT_SUPPORTED`, for the call or any made inside it. Exception and unwind handlers' frames above it are freed as ADR-0110 frees them. The unwinder then stops there as before: the exception reaches no `catch` beyond it and ends the program through `std::terminate`. The refused calls include destroying windows, `_DLL_InitTerm`, dialogs' loops, owner drawing, drags, standard dialogs, SOM's calls with work after the method, and a message answered during a send of the thread's own.
4. **WE programs are not covered yet.** Their calls answer `ERROR_NOT_SUPPORTED`, and the SDK declares them for 32-bit programs alone. A WE program's unwinder ends at `CALLBACK_RET_TRAP` as before.

## Consequences

- A C++ program can `throw` in a window procedure or a message-filter hook and `catch` it around `WinDispatchMsg`, `WinSendMsg` or `WinCallMsgFilter`. The destructors of the frames between run, and Warpine's later calls go on as before. Sample: `cxx_callback_test` (13 checks, the hook called again after a throw out of it among them, and a refused `WM_DESTROY`).
- An exception through a refused call ends the program as before, before any cleanup has run: phase 1 already stops there.
- The API that was left returns nothing. Its caller's code goes on at its landing pad, as C++ leaves any call an exception passes.
- Open: WE programs; undoing the refused kinds one by one (finishing a window's destruction, failing a module's load, ending a dialog's loop); a message answered during a send of the thread's own (its batch would be left half made). Recorded in `doc/TODOs.md`.

## Warpine's choices (unverified)

- The interface itself: two calls of WARPINE, taking the frame's CFA. OS/2 has no C++ ABI of its own for this.
- Which calls can be left (decision 3), and that a sent message left by an exception is answered as failed.
- That the API left returns nothing, and no `WM_*` notification tells the window.

## Addendum 2026-12-17: after the full review

- A WE program that makes the two calls gets `ERROR_NOT_SUPPORTED` on the 64-bit return path (`we_exec.rs`). It went through the 32-bit one, which takes 4 bytes of the 8-byte return address. `we_pm_test` makes both calls.
- A thread that ends inside calls (`DosExit` from a window procedure) lets go of their frames as an exception leaving them does, so a program whose message it was answering gets a failed answer rather than waiting for ever.

## Addendum 2026-12-18: WE programs (round nine follow-ups)

Decision 4 is superseded: a WE program's unwinder steps through `CALLBACK_RET_TRAP` as a 32-bit program's does.

- **The same two calls, at both widths.** `os2/warpine.h` declares `WrpQueryCallbackCaller` and `WrpLeaveCallback` for WE programs too, with the same `ULONG` parameters. A WE program's code (the small code model) and its threads' stacks (never in the high-memory window, ADR-0187) lie below 4 GB, so the CFA, the return address and the stack pointer fit in 32 bits; the unwinder zero-extends them, and gives up on a CFA past 4 GB. Warpine answers `ERROR_NOT_SUPPORTED` for a frame whose values would not fit.
- **Answered where the frames are.** `we_exec.rs` passes the query on to the vCPU loop, which holds the thread's calls into the program, and returns over the 8-byte return address (`we_return_raw`). The calls' frames record the API caller's 8-byte return address and the stack pointer past it (`caller_return`), and Warpine makes each WE call with the callee-saved registers (RBX, RBP, R12–R15) as the API's caller left them, so the step into the API's caller needs nothing more than at 32 bits.
- **What may be left** is decision 3's list at both widths. Leaving a WE chain also frees the 32-bit copies kept with it (`WeKept`, round nine W3), as `let_go` already did.
- **Tests.** `samples/cxx_callback_test`'s `make we` builds it as a WE program; `cxx_exceptions_leave_calls_into_the_program` runs both widths with g++ and clang++ (13 checks, and the refused `WM_DESTROY` ending through `std::terminate`). `we_pm_test`'s two lines now expect `ERROR_INVALID_PARAMETER` outside any call. Unit test: `a_we_programs_unwinder_finds_and_leaves_its_call`.
- **Still open:** undoing the refused kinds one by one, and a message answered during a send of the thread's own (decision 3's consequences).

## Addendum 2026-12-18: a module's initialization is left as a failed one

The first refused kind undone (decision 3's consequences): a DLL's `_DLL_InitTerm` at its load.

- **Leavable.** A 32-bit DLL's `_DLL_InitTerm` called by `DosLoadModule` (the frame `InitTerm`), and the chain of initializations for a DLL with imported modules or a WE DLL (`ChainThen::LoadModule`), may be left. Leaving it is an initialization that returned 0: `*phmod` is 0, and the program goes on at its `catch` with no handle. The call's result goes nowhere. Initializations already run inside the chain stay run, as when a later one returns 0.
- **Nothing is freed.** The module stays loaded as after a failed initialization. That matters because the unwinder answering `WrpLeaveCallback` may be the DLL's own copy of the runtime, running in its code.
- **Still refused:** a module's termination (`DosFreeModule`'s `_DLL_InitTerm`, whose API frees the module's objects after it, so leaving it would free the code the unwinder may be running), destroying windows, dialogs' loops, owner drawing, drags, standard dialogs, SOM's chains with work after the method, and a message answered during a send of the thread's own.

**Warpine's choice (unverified):** the left load's handle 0, and the module kept loaded.

Tests: `callback_leave.rs`'s `leaving_a_modules_initialization_gives_no_handle` (the frame and the chain; a termination still refused) and `only_calls_with_nothing_left_to_finish_are_left`; `cxx_callback_test` (15 checks at both widths): `cbinit.dll` / `cbinitwe.dll` throw from `__dll_initialize`, caught around `DosLoadModule`.

## Addendum 2026-12-18: a callback's frame is matched by its exact CFA

Hardening of decision 2. `WrpQueryCallbackCaller` and `WrpLeaveCallback` used to take the newest call whose API caller's stack lay above the CFA they were given. A procedure that runs on a stack of its own above that caller's (a coroutine, or another stack the thread switched to) could then name a call that is not its own: a wrong return address for the unwinder, and the wrong calls left.

- **Each frame keeps its call's CFA.** When Warpine sets up a call returning to `CALLBACK_RET_TRAP` for a frame, the frame keeps the procedure's CFA: the stack pointer just past the trap's slot, 4 bytes for a 32-bit call and 8 for a WE one (`CallbackFrame::call_cfa`, set by `vcpu.rs`'s `set_up_callback`; a 32-bit DLL's `_DLL_InitTerm` frame sets it where it builds its own call). A chain's frame is pushed again for each of its calls, so it keeps the CFA of the call running.
- **Matched exactly.** Both calls take the newest frame whose kept CFA is the one given, never a handler's frame (`XCPT_RET_TRAP`, ADR-0110), nor a frame whose call was not set up (CFA 0). Any other CFA answers `ERROR_INVALID_PARAMETER`, as a CFA outside every call did.
- **Nothing changes for the unwinder:** `sdk/libcxx/unwind.c` already passes the CFA of the frame that returns to the trap.

**Warpine's choice (unverified):** the interface is Warpine's own (decision 2), so this is too.

Tests: `callback_leave.rs`'s `the_callback_of_a_frame_is_the_call_whose_cfa_it_is` and `a_procedure_on_a_higher_stack_names_no_wrong_call`; `vcpu.rs`'s `a_callback_frame_keeps_its_procedures_cfa` (both widths, through `WrpQueryCallbackCaller`) and the WE hook chain's frame in `a_we_hook_gets_its_qmsg_at_64_bits_and_its_changes_come_back`; `cxx_callback_test` (15 checks at both widths) unchanged.

## Addendum 2026-12-18 (second): a module's termination is left as a finished one

The second refused kind undone: a DLL's `_DLL_InitTerm(hmod, 1)` when the last reference is freed. The first 2026-12-18 addendum kept it refused because its API frees the module's objects after it, and leaving it would free the code the unwinder may be running. This addendum keeps the objects instead.

- **Leavable.** A 32-bit DLL's termination called by `DosFreeModule` (the frame `InitTermUnload`), a WE DLL's (`ChainThen::FreeModule`) and `WinDeleteLibrary`'s (`ChainThen::FreeLibrary`) may be left. The module was already taken out of the loaded modules before its termination was called, so its handle names nothing afterwards (`DosQueryModuleHandle` gives `ERROR_MOD_NOT_FOUND`, another `DosFreeModule` `ERROR_INVALID_HANDLE`). The program goes on at its `catch`; the call's result goes nowhere.
- **The rest of the termination is skipped.** With the SDK's start-up (`dll0.c`), a throw out of `__dll_terminate` skips the DLL's C++ statics' destructors and its fini arrays, as any exception skips the code after it.
- **The objects stay until the process ends.** They are not freed when the exception leaves: the unwinder may be the DLL's own copy of the runtime, running in its code, and the DLL's unwind tables stay registered with the thread's runtime block (ADR-0107). The process's end frees them with the rest of its memory. A program that loads the DLL again gets new objects.
- A process's end calls no DLL's termination (ADR-0198), so nothing else is affected.
- **Still refused:** destroying windows, dialogs' loops, owner drawing, drags, standard dialogs, SOM's chains with work after the method, and a message answered during a send of the thread's own.

**Warpine's choice (unverified):** the module counted as freed, its objects kept until the process ends.

Tests: `callback_leave.rs`'s `leaving_a_modules_termination_keeps_its_objects` (the frame, and both chains' pages dropped from the pending list) and `only_calls_with_nothing_left_to_finish_are_left`; `cxx_callback_test` (17 checks at both widths): `cbterm.dll` / `cbtermwe.dll` throw from `__dll_terminate`, caught around `DosFreeModule`, the module freed.

## Addendum 2026-12-18 (third): a window's destruction is finished without more calls

The third refused kind undone: a `WM_DESTROY` or a destroy-window hook (`HK_DESTROYWINDOW`) that `WinDestroyWindow` called (the frame `DestroyWindows`).

- **Leavable.** The program goes on at its `catch` around `WinDestroyWindow`; the call's result goes nowhere.
- **The rest is carried out, no procedure called** (`Loader::destroy_left`):
  - the windows not yet reached are walked as the destruction walks them: hidden, the focus moved out of a frame, the windows a frame owns collected; they get no `WM_DESTROY`;
  - the destroy-window hooks not yet called are skipped, and the thread leaves its hooks;
  - the windows are removed as at the destruction's end, and nothing is left marked as being destroyed.
- The same happens to a destruction whose thread ends inside one of its calls.
- A dialog's destruction at the end of `WinDlgBox` stays refused, as it lies inside the dialog's loop.
- **Still refused:** dialogs' loops, owner drawing, drags, standard dialogs, a message-interest change (`WinSetMsgInterest`'s hooks), SOM's chains with work after the method, and a message answered during a send of the thread's own.

**Warpine's choice (unverified):** the windows left without their `WM_DESTROY` once one has thrown.

Tests: `callback_leave.rs`'s `leaving_a_destruction_removes_its_windows` and `only_calls_with_nothing_left_to_finish_are_left`; `cxx_callback_test` (19 checks at both widths): a throw out of `WM_DESTROY` caught around `WinDestroyWindow`, the frame and its client gone, a second `WinDestroyWindow` FALSE. Its `refused` mode now throws from a message-control hook.
