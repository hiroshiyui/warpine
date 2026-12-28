# ADR-0207: C++ exceptions through Warpine's calls into a program

- **Status:** Accepted
- **Date:** 2026-12-17
- **Relates to:** ADR-0026 (call chains), ADR-0103 (the C++ runtime and unwinder), ADR-0107 (exceptions across modules), ADR-0110 (`DosUnwindException`, exceptions from traps)

## Context

Warpine calls into a program on its thread: window procedures from `WinDispatchMsg` or `WinSendMsg`, hooks, owner drawing, a DLL's `_DLL_InitTerm`.
Each call returns to `CALLBACK_RET_TRAP` (`0x010003FE`), which Warpine catches to finish the API that made the call.
No unwind table describes that address, so the SDK's unwinder (`sdk/libcxx/unwind.c`) ended there.
A C++ exception thrown in a window procedure ended the program through `std::terminate`, even when the code that called `WinDispatchMsg` had a `catch` for it (ADR-0103:
"an exception must not cross a call into Warpine").

Warpine knows each such call's API caller:
its frames (`CallbackFrame`, on the vCPU thread's `callback_stack`) hold the caller's return address and stack pointer.
The callee-saved registers need nothing more.
Warpine makes the call with them as the API's caller left them, and the procedure's own frame restores them, as its unwind table says.

The API being left may have work left half done:
windows half destroyed (`WM_DESTROY`), a module half loaded (`_DLL_InitTerm`), a modal dialog's loop, a drag, a send to another program waited for.
Each kind of call would have to be undone by its own rule.

## Decision

1. **Two calls of WARPINE, for the unwinder** (32-bit programs):
   - `WrpQueryCallbackCaller(ULONG ulCfa, PULONG pulEip, PULONG pulEsp)` (WARPINE.42) gives the return address and stack pointer of the API caller of the call whose frame has CFA `ulCfa`.
     The CFA is the stack pointer just past its `CALLBACK_RET_TRAP`.
   - `WrpLeaveCallback(ULONG ulCfa)` (WARPINE.43) says the program leaves that call. Its frame, and the frames of every call Warpine made inside it, are dropped, and what they hold is let go, as if the API had returned.
   - Both are answered in the vCPU loop, which holds `callback_stack` (`loader/callback_leave.rs`, `ApiResult::CallbackFrames`).
     The call is the innermost one, not an exception handler's, whose API's caller's stack lies above `ulCfa`. None found: `ERROR_INVALID_PARAMETER`.
2. **The unwinder steps through `CALLBACK_RET_TRAP`.** It steps into the API caller with `WrpQueryCallbackCaller`, in both phases and in `_Unwind_Backtrace`.
   In phase 2 it calls `WrpLeaveCallback` before going on. Phase 2 has by then run every cleanup in the frames inside the call.
   Its next landing pad is in the API's caller, or above it.
3. **Only calls with nothing left to finish can be left.** These are:
   - a window procedure's call from `WinDispatchMsg`, `WinSendMsg` or `WinCallWindowProc`;
   - `WM_CREATE` from `WinCreateStdWindow` (the window stays made);
   - `WM_MINMAXFRAME` (the frame keeps its state);
   - a chain whose end only returns a value: `WinCallMsgFilter`'s hooks, a broadcast, DDE's sends, a send to another thread's window;
   - a message another program sent, received while the thread waited for its own messages (`WinGetMsg`, `WinPeekMsg`, `WinWaitMsg`). The sender's call fails.

   Leaving a chain undoes what its start noted: the thread is out of its hooks again (a thread inside a hook calls none) and out of its send (`WinInSendMsg`).

   Any other call answers `ERROR_NOT_SUPPORTED`, for the call or any made inside it.
   Exception and unwind handlers' frames above it are freed as ADR-0110 frees them. The unwinder then stops there as before:
   the exception reaches no `catch` beyond it and ends the program through `std::terminate`.
   The refused calls include destroying windows, `_DLL_InitTerm`, dialogs' loops, owner drawing, drags, standard dialogs, SOM's calls with work after the method, and a message answered during a send of the thread's own.
4. **WE programs are not covered yet.** Their calls answer `ERROR_NOT_SUPPORTED`, and the SDK declares them for 32-bit programs alone. A WE program's unwinder ends at `CALLBACK_RET_TRAP` as before.

## Consequences

- A C++ program can `throw` in a window procedure or a message-filter hook and `catch` it around `WinDispatchMsg`, `WinSendMsg` or `WinCallMsgFilter`.
  The destructors of the frames between run, and Warpine's later calls go on as before. Sample:
  `cxx_callback_test` (13 checks, the hook called again after a throw out of it among them, and a refused `WM_DESTROY`).
- An exception through a refused call ends the program as before, before any cleanup has run: phase 1 already stops there.
- The API that was left returns nothing. Its caller's code goes on at its landing pad, as C++ leaves any call an exception passes.
- Open:
  WE programs; undoing the refused kinds one by one (finishing a window's destruction, failing a module's load, ending a dialog's loop); a message answered during a send of the thread's own (its batch would be left half made).
  Recorded in `doc/TODOs.md`.

## Warpine's choices (unverified)

- The interface itself: two calls of WARPINE, taking the frame's CFA. OS/2 has no C++ ABI of its own for this.
- Which calls can be left (decision 3), and that a sent message left by an exception is answered as failed.
- That the API left returns nothing, and no `WM_*` notification tells the window.

## Addendum 2026-12-17: after the full review

- A WE program that makes the two calls gets `ERROR_NOT_SUPPORTED` on the 64-bit return path (`we_exec.rs`). It went through the 32-bit one, which takes 4 bytes of the 8-byte return address. `we_pm_test` makes both calls.
- A thread that ends inside calls (`DosExit` from a window procedure) lets go of their frames as an exception leaving them does, so a program whose message it was answering gets a failed answer rather than waiting for ever.

## Addendum 2026-12-18: WE programs (round nine follow-ups)

Decision 4 is superseded: a WE program's unwinder steps through `CALLBACK_RET_TRAP` as a 32-bit program's does.

- **The same two calls, at both widths.**
  `os2/warpine.h` declares `WrpQueryCallbackCaller` and `WrpLeaveCallback` for WE programs too, with the same `ULONG` parameters.
  A WE program's code (the small code model) and its threads' stacks (never in the high-memory window, ADR-0187) lie below 4 GB, so the CFA, the return address and the stack pointer fit in 32 bits; the unwinder zero-extends them, and gives up on a CFA past 4 GB.
  Warpine answers `ERROR_NOT_SUPPORTED` for a frame whose values would not fit.
- **Answered where the frames are.**
  `we_exec.rs` passes the query on to the vCPU loop, which holds the thread's calls into the program, and returns over the 8-byte return address (`we_return_raw`).
  The calls' frames record the API caller's 8-byte return address and the stack pointer past it (`caller_return`), and Warpine makes each WE call with the callee-saved registers (RBX, RBP, R12–R15) as the API's caller left them, so the step into the API's caller needs nothing more than at 32 bits.
- **What may be left** is decision 3's list at both widths. Leaving a WE chain also frees the 32-bit copies kept with it (`WeKept`, round nine W3), as `let_go` already did.
- **Tests.**
  `samples/cxx_callback_test`'s `make we` builds it as a WE program; `cxx_exceptions_leave_calls_into_the_program` runs both widths with g++ and clang++ (13 checks, and the refused `WM_DESTROY` ending through `std::terminate`).
  `we_pm_test`'s two lines now expect `ERROR_INVALID_PARAMETER` outside any call. Unit test: `a_we_programs_unwinder_finds_and_leaves_its_call`.
- **Still open:** undoing the refused kinds one by one, and a message answered during a send of the thread's own (decision 3's consequences).

## Addendum 2026-12-18: a module's initialization is left as a failed one

The first refused kind undone (decision 3's consequences): a DLL's `_DLL_InitTerm` at its load.

- **Leavable.**
  A 32-bit DLL's `_DLL_InitTerm` called by `DosLoadModule` (the frame `InitTerm`), and the chain of initializations for a DLL with imported modules or a WE DLL (`ChainThen::LoadModule`), may be left.
  Leaving it is an initialization that returned 0: `*phmod` is 0, and the program goes on at its `catch` with no handle. The call's result goes nowhere.
  Initializations already run inside the chain stay run, as when a later one returns 0.
- **Nothing is freed.** The module stays loaded as after a failed initialization. That matters because the unwinder answering `WrpLeaveCallback` may be the DLL's own copy of the runtime, running in its code.
- **Still refused:**
  a module's termination (`DosFreeModule`'s `_DLL_InitTerm`, whose API frees the module's objects after it, so leaving it would free the code the unwinder may be running), destroying windows, dialogs' loops, owner drawing, drags, standard dialogs, SOM's chains with work after the method, and a message answered during a send of the thread's own.

**Warpine's choice (unverified):** the left load's handle 0, and the module kept loaded.

Tests:
`callback_leave.rs`'s `leaving_a_modules_initialization_gives_no_handle` (the frame and the chain; a termination still refused) and `only_calls_with_nothing_left_to_finish_are_left`; `cxx_callback_test` (15 checks at both widths):
`cbinit.dll` / `cbinitwe.dll` throw from `__dll_initialize`, caught around `DosLoadModule`.

## Addendum 2026-12-18: a callback's frame is matched by its exact CFA

Hardening of decision 2.
`WrpQueryCallbackCaller` and `WrpLeaveCallback` used to take the newest call whose API caller's stack lay above the CFA they were given.
A procedure that runs on a stack of its own above that caller's (a coroutine, or another stack the thread switched to) could then name a call that is not its own:
a wrong return address for the unwinder, and the wrong calls left.

- **Each frame keeps its call's CFA.** When Warpine sets up a call returning to `CALLBACK_RET_TRAP` for a frame, the frame keeps the procedure's CFA:
  the stack pointer just past the trap's slot, 4 bytes for a 32-bit call and 8 for a WE one (`CallbackFrame::call_cfa`, set by `vcpu.rs`'s `set_up_callback`; a 32-bit DLL's `_DLL_InitTerm` frame sets it where it builds its own call).
  A chain's frame is pushed again for each of its calls, so it keeps the CFA of the call running.
- **Matched exactly.**
  Both calls take the newest frame whose kept CFA is the one given, never a handler's frame (`XCPT_RET_TRAP`, ADR-0110), nor a frame whose call was not set up (CFA 0).
  Any other CFA answers `ERROR_INVALID_PARAMETER`, as a CFA outside every call did.
- **Nothing changes for the unwinder:** `sdk/libcxx/unwind.c` already passes the CFA of the frame that returns to the trap.

**Warpine's choice (unverified):** the interface is Warpine's own (decision 2), so this is too.

Tests:
`callback_leave.rs`'s `the_callback_of_a_frame_is_the_call_whose_cfa_it_is` and `a_procedure_on_a_higher_stack_names_no_wrong_call`; `vcpu.rs`'s `a_callback_frame_keeps_its_procedures_cfa` (both widths, through `WrpQueryCallbackCaller`) and the WE hook chain's frame in `a_we_hook_gets_its_qmsg_at_64_bits_and_its_changes_come_back`; `cxx_callback_test` (15 checks at both widths) unchanged.

## Addendum 2026-12-18 (second): a module's termination is left as a finished one

The second refused kind undone: a DLL's `_DLL_InitTerm(hmod, 1)` when the last reference is freed.
The first 2026-12-18 addendum kept it refused because its API frees the module's objects after it, and leaving it would free the code the unwinder may be running.
This addendum keeps the objects instead.

- **Leavable.**
  A 32-bit DLL's termination called by `DosFreeModule` (the frame `InitTermUnload`), a WE DLL's (`ChainThen::FreeModule`) and `WinDeleteLibrary`'s (`ChainThen::FreeLibrary`) may be left.
  The module was already taken out of the loaded modules before its termination was called, so its handle names nothing afterwards (`DosQueryModuleHandle` gives `ERROR_MOD_NOT_FOUND`, another `DosFreeModule` `ERROR_INVALID_HANDLE`).
  The program goes on at its `catch`; the call's result goes nowhere.
- **The rest of the termination is skipped.** With the SDK's start-up (`dll0.c`), a throw out of `__dll_terminate` skips the DLL's C++ statics' destructors and its fini arrays, as any exception skips the code after it.
- **The objects stay until the process ends.** They are not freed when the exception leaves:
  the unwinder may be the DLL's own copy of the runtime, running in its code, and the DLL's unwind tables stay registered with the thread's runtime block (ADR-0107).
  The process's end frees them with the rest of its memory. A program that loads the DLL again gets new objects.
- A process's end calls no DLL's termination (ADR-0198), so nothing else is affected.
- **Still refused:** destroying windows, dialogs' loops, owner drawing, drags, standard dialogs, SOM's chains with work after the method, and a message answered during a send of the thread's own.

**Warpine's choice (unverified):** the module counted as freed, its objects kept until the process ends.

Tests:
`callback_leave.rs`'s `leaving_a_modules_termination_keeps_its_objects` (the frame, and both chains' pages dropped from the pending list) and `only_calls_with_nothing_left_to_finish_are_left`; `cxx_callback_test` (17 checks at both widths):
`cbterm.dll` / `cbtermwe.dll` throw from `__dll_terminate`, caught around `DosFreeModule`, the module freed.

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

Tests:
`callback_leave.rs`'s `leaving_a_destruction_removes_its_windows` and `only_calls_with_nothing_left_to_finish_are_left`; `cxx_callback_test` (19 checks at both widths):
a throw out of `WM_DESTROY` caught around `WinDestroyWindow`, the frame and its client gone, a second `WinDestroyWindow` FALSE.
Its `refused` mode now throws from a message-control hook.

## Addendum 2026-12-20: the calls with work left are finished by Warpine (round thirty-one)

Decision 3 refused every call whose API has something to finish after the program returns. Most of them are left now, at both widths:
Warpine finishes what the API had begun, with no more calls into the program, and the program goes on at its `catch`.

- **Every kind is decided in one place.** `callback_leave.rs`'s `leave_of` answers for each kind of frame and each ending of a chain:
  nothing held, finished by Warpine, or refused with its reason. Both it and `Loader::chain_left`, which does the finishing, name every ending:
  a new one does not compile until it is decided.
- **A thread that ends inside a call is let go the same way** (`DosExit` in a dialog procedure, a killed thread):
  the same code runs for its frames, the refused kinds' too, before its queue and windows go.
  Until now only a chain's block was freed and a sent message answered there.

What Warpine finishes:

| The call left | What is finished |
|---|---|
| A modal loop: `WinDlgBox`, `WinProcessDlg`, `WinMessageBox`, a modal standard dialog (the dialog's procedure, a window's the loop dispatched to, the loop's message-filter hooks, a sent message, a `WM_HITTEST` or a journal playback it ran) | The loop is ended as a dismissed dialog's: off the screen, the windows it disabled enabled again. A dialog its call destroys (`WinDlgBox`, a message box, a standard dialog) is destroyed, no procedure called; `WinProcessDlg`'s stays, as after `WinDismissDlg`. |
| A dialog's creation (`WM_INITDLG`, an item's `WM_CREATE`) | The dialog is destroyed, no procedure called: no caller has its handle. |
| Owner drawing and the other calls to a control's owner (`WM_DRAWITEM`, `BN_PAINT`, `WM_MEASUREITEM`, a menu's notifications, `WM_FORMATFRAME` …) | The call is finished as one answered FALSE, its presentation space freed: an item the owner was to draw is drawn by Warpine, and a notebook page the owner was asked about does not turn. The thread's owner calls still waiting are made at its next message read. A modal loop it ran in is ended as above. |
| `WinSetMsgInterest`'s hooks | The interest stays as it was. |
| `WinDrawText`'s find-word hooks, a window's parameters through its procedure (`WinSetWindowText`, `WinQueryWindowText`), a standard dialog's `FDM_` / `FNTM_` messages | Warpine's block is freed; nothing is drawn or changed. |
| `WinSendMsg`'s send hooks, `WinGetMsg`'s input hooks, an auto-dispatched message | Nothing is held: the send is not made; the message the input hook saw is dropped. |
| `WinSetMultWindowPos` asking clients (`WM_MINMAXFRAME`) | No frame of the call changes its state. |
| A container's sort or filter function | The job is dropped, the records as they were. |
| `WinTrackRect`'s message filters, a frame's `WM_QUERYTRACKINFO` | The tracking ends: the capture goes back, the outline off the screen. |
| A journal-playback hook | The message is not played; the hook is asked again. |
| A `WM_HITTEST` | The pointer event that waited for the answer is dropped. |
| A message another program sent, in a modal loop or asking a frame to change state | The sender is answered as failed; the frame keeps its state. |
| `WinLoadLibrary`'s `_DLL_InitTerm`s | As `DosLoadModule`'s: nothing freed, no handle. |
| SOM: `somFree`'s `somUninit`, an initializer or destructor walk, a class's init routine, `somDispatch`'s scratch word, the class manager's loading steps | Warpine's blocks are freed; the object stays and may be freed again; a class being built is no longer marked so, and a thread waiting for it goes on. |
| A drop's `DM_DRAGERROR` | The source hears that this item and the rest failed. |

**Still refused**, each with its reason (the unwinder stops there and the program ends through `std::terminate`, as before):

- **A drag** (`DrgDrag`'s conversation, a drag message or a host drop another program sent, a lazy drag's step):
  a drag ends with messages to the windows that took part (`DM_DRAGLEAVE`, `DM_DROPHELP`, `DM_ENDCONVERSATION`), some in other programs that hold its `DRAGINFO`.
  Those are calls that cannot be made while the program unwinds.
- **A message answered during a send of the thread's own** (`WinSendMsg`, `WinSetWindowPos` waiting for another program): the thread's call is half made, and its answer would arrive for a call that is gone.
- **A REXX handler** (`RexxStart`): the interpreter runs on a host thread of its own and waits for the handler's answer in the middle of a script.
- **A DLL's `_DLL_InitTerm` before the program's entry** (`WrpStartProcess`): there is no caller to go on in.

**Warpine's choices (unverified):** all of the table above: OS/2 has no C++ ABI of its own, and no reference says what an API left by an exception does.
In particular that a dialog left this way is destroyed without `WM_DESTROY`, that an owner call left is one answered FALSE, and that a message an input hook threw on is dropped.

Tests:
`callback_leave.rs`'s `the_refused_kinds_have_their_reasons`, `leaving_a_dialogs_loop_ends_it`, `leaving_an_owner_call_releases_what_it_held`, `leaving_a_chain_lets_go_what_it_holds` and `leaving_a_hit_test_drops_its_event`.
`cxx_callback_test` (40 checks at both widths, built by g++ and clang++):
a throw caught around `WinMessageBox`, `WinProcessDlg`, `WinLoadDlg` (`WM_INITDLG`), `WinDlgBox`, `WinSetMsgInterest`, `WinSendMsg` (its send hook), `WinGetMsg` (its input hook), `WinDrawText` (its find-word hook) and the message loop (an owner's `BN_PAINT`), each with a check of what follows (the owner enabled, the next dialog made, the hook called again, the next paint asked).
Its `refused` mode throws from a drag's `DM_DRAGOVER`.

Left open:

- The kinds still refused, above.
- Kinds without a sample check.
  Their finishing is run by a unit test for `WinSetMultWindowPos`, a frame's `WM_QUERYTRACKINFO`, a `WM_HITTEST`, a class's init routine, `somFree`, and the blocks of a playback, a standard dialog's messages and `WinLoadLibrary`.
  Only decided by `leave_of`, their finishing run by no test:
  a container's sort and filter functions, the tracking's message filters, a sent message in a modal loop, a playback in a modal loop, a drop's `DM_DRAGERROR`, SOM's walks, scratch word and loading steps, a system-modal box, nested dialogs, the owner calls other than a user button's, and a thread that ends inside a call.
- A dialog's item of the program's own class whose `WM_CREATE` throws is finished as a dialog's creation, with no check of its own.
- A standard dialog (`WinFileDlg`, `WinFontDlg`) left this way writes no `lReturn`: its structure keeps what the program put there.

### What the review of round thirty-one found

No defect of memory safety or isolation:
a frame is taken off the thread's stack before its chain ends, so a chain is ended by one of the two paths only, and every block the removed pass freed at a thread's end is freed by the new one.
Fixed in the review's commit:

- **A dialog its own `WM_INITDLG` destroyed before throwing left its owner disabled.** The owner is enabled again, as at the chain's end.
- **A notebook's page turned when its owner threw.** The owner call is finished with a structure that refuses the turn.
- **`finish_track` freed its block under the window manager's lock**, against the locks' order; it is freed after. The code is older, but an exception out of `WM_QUERYTRACKINFO` now reaches it.
- **The sample's checks said less than their names**:
  the dialogs' handles are checked gone, the sends counted as not made, and the refused run's `std::terminate` handler prints a line the test waits for; its pointer moves go on for eight seconds, so a slow start still gets one.

## Addendum 2026-12-27: drags and half-made sends (round eighty-one)

Two of the kinds refused above are left now. What remains refused is a REXX handler and a DLL's `_DLL_InitTerm` before the program's entry.

**A drag** was refused because its end sends messages, which cannot be made while the program unwinds. It ends without making any:

- **The source's side** (a throw out of one of its own windows' `DM_DRAGOVER`, or out of any message it runs while `DrgDrag` waits):
  the drag is over as a cancelled one, before the program goes on at its `catch`.
  `Loader::drag_left` gives the pointer, the container's emphasis and the input back.
- **The window under it is told later, not now.** One that had been asked `DM_DRAGOVER`, and neither got the drop nor was left, gets `DM_DRAGLEAVE` with its thread's next messages, or, in another program, by a call nobody waits for.
- **The `DRAGINFO` stays for that message.** The program may free it at once in its `catch`; its memory goes only after the message (`DragTable::late_leaves`).
  Two drags left with one `DRAGINFO` keep it for both messages, and a window cannot free it from its handler, as in a drag.
  In another program that program's own access keeps it:
  a window that gives its access up after each message has none left, and its `DrgAccessDraginfo` fails if the source has freed the block by then.
- **A new drag begins with the late message:** a program that drags again in its `catch` has it handled before the new drag's first `DM_DRAGOVER`.
- **The target's side** (a throw out of a drag message from another program, a host drop's or a lazy drag's step): the window answers as one that takes no drop, and the drag goes on.

**A message answered during a send of the thread's own:** the send is given up. Its answer is dropped when it comes, the calls it had still to make to other windows are not made, and a send around it goes on (`Loader::own_send_left`).

**A thread that ends in a drag** goes the same way, so the window under it hears `DM_DRAGLEAVE` too.
When the whole program ends in its drag, the desktop server says it:
it notes the window each program's drag is over (`DragsUnderWay`, `desktop/calls.rs`) and calls it in the gone program's place.
Until now such a window kept its emphasis.

**Warpine's choices (unverified):** all of it, as before; in particular that `DM_DRAGLEAVE` comes after the exception was caught, and that no `DM_ENDCONVERSATION` or `DM_DROPHELP` is sent for a drag left so.

Tests: the kinds that no test had thrown in are thrown in now.

- `cxx_callback_test` (55 checks at both widths):
  a container's sort and filter functions, a dialog within a dialog, a system-modal box, an owner's `WM_MEASUREITEM` and `WM_DRAWITEM`, and a thread that ends in a dialog's procedure.
  Its `refused` mode throws from a REXX function (32-bit only).
- Its mode `pair` (22 checks), with a second program and a script: every case above, a sent message in a message box's loop, `WinTrackRect`'s message filter, and a program killed in the middle of its drag.
- Unit tests:
  `callback_leave.rs` (a playback, a message-input hook and a hit test in a modal loop; SOM's walks, scratch words and loading steps; the send given up; the answers of a drag's messages) and `pm_drag.rs` (each stage of a drag; a host drop; a drop's `DM_DRAGERROR`).

Left open: a dialog's item of the program's own class whose `WM_CREATE` throws, and a standard dialog left this way, whose structure gets no `lReturn` (both as above).
