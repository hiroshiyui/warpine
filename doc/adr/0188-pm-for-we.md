# ADR-0188: PM for WE programs, stage 1

- **Status:** Accepted (2026-12-11); stage 1 implemented (2026-12-11); addendum (2026-12-11): dialogs, menus and controls; addendum 2 (2026-12-11): message parameters of 64 bits; addendum 3 (2026-12-11): calls of up to 16 arguments.
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0180 (WE's calls), ADR-0109 addendum (pointer-sized `MPARAM` / `MRESULT`).

## Context

WE programs reached the Control Program, VIO, KBD and MOU, but not PM. PM differs from those in three ways:

- **Its handlers read a 32-bit caller's stack** (the PMWIN and PMGPI sub-dispatchers).
- **It calls the program back.** Window and dialog procedures run as guest calls that Warpine builds as 32-bit frames: `Callback`, `WmCreateCallback`, `MinMaxFrame`, `DlgRunLoop`, `DestroyWindows`, call chains for hooks and broadcasts, owner drawing (`vcpu.rs`, `pm_hook.rs`, `pm_owner.rs`).
- **Its message parameters (`MPARAM`) and results (`MRESULT`)** are pointer-sized in WE's headers (ADR-0109 addendum). The host keeps them as 32 bits in its messages (`OS2Message`), in its queues and in the desktop server's protocol.

An `MPARAM` cannot be translated at the call boundary as ADR-0187 translates a pointer. It may be a pointer or an integer, and an integer that happens to lie in the pool's range would be misread.

## Decision

**Stage 1:** PM calls and window procedures for WE programs, with message parameters of 32 bits.

1. **The calls:** `gen_api` adds the PMWIN and PMGPI prototypes to `WE_CALLS` (770 calls in all; each row now carries its flat ordinal, which the sub-dispatched modules are found by). Two parameter types become values that must fit in 32 bits and are never lowered (`narrow_values`):
   - `PFNWP`, window and dialog procedures, which are code in the program's objects below 4 GB;
   - `MPARAM`.

   Other callback types (hooks, comparison functions) stay out. `we_exec.rs` routes a PM ordinal (`we_pm`) to the dispatchers' `pmwin_with` / `pmgpi_with`. These are the bodies of `handle_pmwin_call` / `handle_pmgpi_call`, which now take the argument reader as VIO's do. WE's arguments, lowered as for any WE call (ADR-0187), are their `_System` slots: argument *k* at offset `4·(k+1)`. Calls take up to 12 arguments (`MAX_ARGS`).
2. **`QMSG`** (40 bytes in 64-bit code) is converted for `WinGetMsg`, `WinPeekMsg` and `WinDispatchMsg` (`Member::Value64`):
   - `mp1` and `mp2` are narrowed to 32 bits, and refused when they do not fit;
   - they come back zero-extended.
3. **Calls into the program:** every frame Warpine builds for a guest call goes through `set_up_guest_call` (`vcpu.rs`):
   - for a 32-bit program, the same `_System` frame as before;
   - for a WE program, a System V call: below the 128-byte red zone, the stack 16-byte aligned before an 8-byte `CALLBACK_RET_TRAP`, the arguments in RDI, RSI, RDX, RCX, R8, R9, then on the stack.

   `caller_return` reads a WE caller's 8-byte return address, and `return_slot` / `guest_data_below` place frames and the structures passed with them (an `SWP`, owner-drawing blocks, a chain's block). A WE call that asks for calls into the program hands its result to the same code as a 32-bit call (`WeCallEnd::Result`). A call chain that reruns its API restores the WE caller's argument registers (`CallChain::we_args`), and one that ends the process enters `DosExit` with System V arguments. Owner drawing a WE call queued runs before its result returns.
4. **Results:** a window procedure's `MRESULT` is RAX's low 32 bits, and an API's `MRESULT` reaches the program zero-extended.
5. **The SDK:** `pm.h`'s `MPFROM*` / `*FROMMP` / `MRFROM*` macros go through `ULONG_PTR`, so 64-bit code converts without casts between sizes (unchanged for 32-bit code). A WE program that imports PMWIN or PMGPI runs as a PM program (`main.rs`).

## Consequences

- A WE program can register window classes with its own window procedures, create frames, send and post messages, run its message loop, paint with GPI and destroy its windows. `samples/we_pm_test`, GCC and clang.
- **Stage 1's limits (`doc/TODOs.md`):**
  - `MPARAM`s and `MRESULT`s past 32 bits, so a pointer into high memory in a message; this needs `OS2Message` and the desktop protocol at 64 bits;
  - the structures messages point to that Warpine builds as 32-bit words: `CREATESTRUCT` (`WM_CREATE` passes NULL, as for 32-bit programs), control notifications, owner-drawing blocks with pointers, the containers' records;
  - PM calls whose structures hold pointers (NULL only until they get layouts): `CLASSINFO`, `FRAMECDATA`, menus' `MENUITEM`, `WNDPARAMS`, `SWCNTRL`, `HELPINIT`, `FILEDLG` / `FONTDLG`, `DRAGINFO`, `DEVOPENSTRUC` and others;
  - hooks and the other callback types;
  - the Rust crates' PM for WE.
- **Warpine's own (unverified):** the narrowing rules (32-bit `MPARAM`s in stage 1, zero-extended results), and WE frames for the host's guest calls.

## Tests

- **Unit:** `a_we_window_procedure_gets_a_system_v_call` (`vcpu.rs`), `a_qmsg_carries_its_mparams_as_32_bits`, `window_procedures_are_narrowed_and_mparams_taken_whole` (gen_api), the layout tests (`QMSG`).
- **Integration:** `we_pm_program_from_gcc_and_clang` (8 checks: `WM_CREATE` from `WinCreateStdWindow`, `WinSendMsg`'s `MPARAM`s and `MRESULT`, a posted message, `WM_PAINT` with GPI, the loop with the 64-bit `QMSG`, `WM_DESTROY`).
- **Unchanged for 32-bit programs:** the whole integration suite, its PM golden pictures included, passes with the frames built by `set_up_guest_call`.

## Addendum (2026-12-11): dialogs, menus and controls

`samples/we_pm_controls` drives the paths stage 1 had not tested: dialogs run by `WinDlgBox` (its run loop, entered from inside a window procedure), menus from the program's resources, controls' notifications, owner drawing and timers, all into 64-bit procedures. They needed no change to the frames; three things did:

1. **Structures a call only writes are not read.** A new member kind, `Member::Out64`, is a 64-bit value the call fills: zero for the handler, written back zero-extended. `WinGetMsg` and `WinPeekMsg` take their `QMSG` as `QMSG_OUT`, so an uninitialized `QMSG` (its `MPARAM`s' upper halves garbage) is no longer refused.
2. **`CLASSINFO`** (16 bytes in 64-bit code, the SDK packing it to 4) is converted for `WinQueryClassInfo`, its window procedure an `Out64`.
3. **A pointer a PM call gives back** is raised to the window's address (`POINTER_RESULTS`): `WinQueryWindowPtr` returns what `WinSetWindowPtr` kept, lowered (ADR-0187).

`MENUITEM`, `OWNERITEM`, `SWCNTRL` and `FRAMECDATA` hold no pointers in WE's headers (`HWND`, `HPS` and `hItem` are `ULONG`s), so they are laid out alike and their calls and messages pass them as they are. Stage 1's list had named them among the NULL-only structures.

**Warpine's own (unverified):** an `MPARAM` or window procedure a call only writes is not checked on the way in.

**Tests:** `a_structure_a_call_only_fills_is_not_refused_for_its_garbage`, the layout test (`CLASSINFO`), and `we_pm_controls_from_gcc_and_clang` (13 checks: the menu, `MM_QUERYITEM`, `WinQueryClassInfo`, a pointer above 4 GB through the window words, a menu command, `WinDlgBox`'s parameters and result, `LN_SELECT`, `WM_MEASUREITEM` / `WM_DRAWITEM` with an `OWNERITEM`, a timer, `BM_CLICK`).

## Addendum 2 (2026-12-11): message parameters of 64 bits

Stage 1 carried `MPARAM`s and `MRESULT`s as 32 bits, so a WE program could pass no pointer above 4 GB, and no wider integer, in a message. Most messages a WE program sends go to its own window procedures in its own process, where a value needs no translation at all; Warpine's own handling (built-in controls, frames, `WinDefWindowProc`) reads 32 bits. So:

1. **`MPARAM` arguments are no longer narrowed** (`gen_api`: a new mask `mparams`; `narrow_values` keeps window procedures only). The WE call boundary keeps a PM call's message parameters whole in a thread-local (`WideMparams`) while its handler runs; the handlers take them through `we_exec::mparam` (the low half they read from their slot must match). A registry call (`DrgSendTransferMsg`, the standard dialogs' default procedures) still takes none past 32 bits.
2. **To the program's own window procedures they go whole:** `WinSendMsg` and `WinSendDlgItemMsg` (`ApiResult::Callback`'s `mp1` / `mp2` are 64-bit, and `set_up_guest_call` takes 64-bit arguments), `WinPostMsg` / `WinPostQueueMsg` (`OS2Message::wide` keeps them in the queue beside their low halves), `WinGetMsg` / `WinPeekMsg` (the call boundary writes them into the 64-bit `QMSG`, `note_qmsg_mparams`), `WinDispatchMsg` (`qmsg_mparams`) and the modal dialog loop. A window procedure's `MRESULT` comes back to a WE caller of `WinSendMsg` whole (RAX).
3. **To Warpine's own handling a value past 32 bits is a pointer**, lowered from the high-memory window to the pool (`Loader::builtin_mparam`, ADR-0187): no built-in message takes a wider integer, so this is not the ambiguity this record's context warns of (an integer that happens to lie in the window is never past 32 bits). One that is not in the window fails the call.
4. **`WM_INITDLG`'s creation parameters** above 4 GB reach the dialog procedure as the program gave them to `WinDlgBox` / `WinLoadDlg` (raised back from the pool, `queue_dialog_start`).
5. **Refused past 32 bits:** a send to another thread's window or through the send hooks (call chains carry 32-bit parameters), and `WinBroadcastMsg` (it reaches other programs). A WE program cannot set hooks, and another program's windows are reached through the desktop server's protocol, which stays at 32 bits (version 19): an address of one process means nothing in another.

**Warpine's own (unverified):** the whole design; a value past 32 bits to a built-in window taken as a pointer; the refusals of point 5.

**Tests:** `whole_mparams_reach_the_pm_handlers_of_the_call_that_passed_them`, `message_parameters_past_32_bits_reach_the_programs_own_window_whole`, `a_qmsg_carries_its_mparams_low_halves_to_the_handler`, gen_api's `window_procedures_are_narrowed_and_mparams_taken_whole`, and `we_pm_controls` (17 checks: `WinSendMsg` with a 64-bit integer and a pointer above 4 GB and an `MRESULT` above 4 GB, `WinPostMsg` through the loop, list box text above 4 GB in and out, `WinDlgBox`'s creation parameters above 4 GB, `WinBroadcastMsg` refusing them).

## Addendum 3 (2026-12-11): calls of up to 16 arguments

`gen_api` left any call of more than 12 arguments out of `WE_CALLS`, and `we_exec.rs` passed at most 12 on (`MAX_ARGS`, the array the handlers' slots read). So `WinCreateWindow`, which has 13, was never served for WE programs: a WE program could not make a child window, and the call's failure came back looking like a window handle.

The C samples build their controls from dialog templates and did not show it. `samples/rust_pm_controls` found it.

Both limits are 16 now, as the rows' bit masks are `u16`. `WinCreateWindow` is the only call this adds (932 calls). `every_we_call_s_arguments_fit_and_win_create_window_is_one` holds it, and `rust_pm_controls_run_as_lx_and_we` makes a button, an entry field and a static text through it in a WE program.

