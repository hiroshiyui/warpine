# ADR-0188: PM for WE programs, stage 1

- **Status:** Accepted (2026-12-11); stage 1 implemented (2026-12-11); addendum (2026-12-11): dialogs, menus and controls; addendum 2 (2026-12-11):
  message parameters of 64 bits; addendum 3 (2026-12-11): calls of up to 16 arguments; addendum 6 (2026-12-13):
  `MLE_SEARCHDATA` and a sign-extended help-table resource; addendum 7 (2026-12-15): a refused call fails as its module's calls do.
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0180 (WE's calls), ADR-0109 addendum (pointer-sized `MPARAM` / `MRESULT`).

## Context

WE programs reached the Control Program, VIO, KBD and MOU, but not PM. PM differs from those in three ways:

- **Its handlers read a 32-bit caller's stack** (the PMWIN and PMGPI sub-dispatchers).
- **It calls the program back.** Window and dialog procedures run as guest calls that Warpine builds as 32-bit frames:
  `Callback`, `WmCreateCallback`, `MinMaxFrame`, `DlgRunLoop`, `DestroyWindows`, call chains for hooks and broadcasts, owner drawing (`vcpu.rs`, `pm_hook.rs`, `pm_owner.rs`).
- **Its message parameters (`MPARAM`) and results (`MRESULT`)** are pointer-sized in WE's headers (ADR-0109 addendum). The host keeps them as 32 bits in its messages (`OS2Message`), in its queues and in the desktop server's protocol.

An `MPARAM` cannot be translated at the call boundary as ADR-0187 translates a pointer. It may be a pointer or an integer, and an integer that happens to lie in the pool's range would be misread.

## Decision

**Stage 1:** PM calls and window procedures for WE programs, with message parameters of 32 bits.

1. **The calls:**
   `gen_api` adds the PMWIN and PMGPI prototypes to `WE_CALLS` (770 calls in all; each row now carries its flat ordinal, which the sub-dispatched modules are found by).
   Two parameter types become values that must fit in 32 bits and are never lowered (`narrow_values`):
   - `PFNWP`, window and dialog procedures, which are code in the program's objects below 4 GB;
   - `MPARAM`.

   Other callback types (hooks, comparison functions) stay out. `we_exec.rs` routes a PM ordinal (`we_pm`) to the dispatchers' `pmwin_with` / `pmgpi_with`.
   These are the bodies of `handle_pmwin_call` / `handle_pmgpi_call`, which now take the argument reader as VIO's do.
   WE's arguments, lowered as for any WE call (ADR-0187), are their `_System` slots: argument *k* at offset `4·(k+1)`. Calls take up to 12 arguments (`MAX_ARGS`).
2. **`QMSG`** (40 bytes in 64-bit code) is converted for `WinGetMsg`, `WinPeekMsg` and `WinDispatchMsg` (`Member::Value64`):
   - `mp1` and `mp2` are narrowed to 32 bits, and refused when they do not fit;
   - they come back zero-extended.
3. **Calls into the program:** every frame Warpine builds for a guest call goes through `set_up_guest_call` (`vcpu.rs`):
   - for a 32-bit program, the same `_System` frame as before;
   - for a WE program, a System V call: below the 128-byte red zone, the stack 16-byte aligned before an 8-byte `CALLBACK_RET_TRAP`, the arguments in RDI, RSI, RDX, RCX, R8, R9, then on the stack.

   `caller_return` reads a WE caller's 8-byte return address, and `return_slot` / `guest_data_below` place frames and the structures passed with them (an `SWP`, owner-drawing blocks, a chain's block).
   A WE call that asks for calls into the program hands its result to the same code as a 32-bit call (`WeCallEnd::Result`).
   A call chain that reruns its API restores the WE caller's argument registers (`CallChain::we_args`), and one that ends the process enters `DosExit` with System V arguments.
   Owner drawing a WE call queued runs before its result returns.
4. **Results:** a window procedure's `MRESULT` is RAX's low 32 bits, and an API's `MRESULT` reaches the program zero-extended.
5. **The SDK:**
   `pm.h`'s `MPFROM*` / `*FROMMP` / `MRFROM*` macros go through `ULONG_PTR`, so 64-bit code converts without casts between sizes (unchanged for 32-bit code).
   A WE program that imports PMWIN or PMGPI runs as a PM program (`main.rs`).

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

`samples/we_pm_controls` drives the paths stage 1 had not tested:
dialogs run by `WinDlgBox` (its run loop, entered from inside a window procedure), menus from the program's resources, controls' notifications, owner drawing and timers, all into 64-bit procedures.
They needed no change to the frames; three things did:

1. **Structures a call only writes are not read.** A new member kind, `Member::Out64`, is a 64-bit value the call fills:
   zero for the handler, written back zero-extended.
   `WinGetMsg` and `WinPeekMsg` take their `QMSG` as `QMSG_OUT`, so an uninitialized `QMSG` (its `MPARAM`s' upper halves garbage) is no longer refused.
2. **`CLASSINFO`** (16 bytes in 64-bit code, the SDK packing it to 4) is converted for `WinQueryClassInfo`, its window procedure an `Out64`.
3. **A pointer a PM call gives back** is raised to the window's address (`POINTER_RESULTS`): `WinQueryWindowPtr` returns what `WinSetWindowPtr` kept, lowered (ADR-0187).

`MENUITEM`, `OWNERITEM`, `SWCNTRL` and `FRAMECDATA` hold no pointers in WE's headers (`HWND`, `HPS` and `hItem` are `ULONG`s), so they are laid out alike and their calls and messages pass them as they are.
Stage 1's list had named them among the NULL-only structures.

**Warpine's own (unverified):** an `MPARAM` or window procedure a call only writes is not checked on the way in.

**Tests:** `a_structure_a_call_only_fills_is_not_refused_for_its_garbage`, the layout test (`CLASSINFO`), and `we_pm_controls_from_gcc_and_clang` (13 checks:
the menu, `MM_QUERYITEM`, `WinQueryClassInfo`, a pointer above 4 GB through the window words, a menu command, `WinDlgBox`'s parameters and result, `LN_SELECT`, `WM_MEASUREITEM` / `WM_DRAWITEM` with an `OWNERITEM`, a timer, `BM_CLICK`).

## Addendum 2 (2026-12-11): message parameters of 64 bits

Stage 1 carried `MPARAM`s and `MRESULT`s as 32 bits, so a WE program could pass no pointer above 4 GB, and no wider integer, in a message.
Most messages a WE program sends go to its own window procedures in its own process, where a value needs no translation at all; Warpine's own handling (built-in controls, frames, `WinDefWindowProc`) reads 32 bits.
So:

1. **`MPARAM` arguments are no longer narrowed** (`gen_api`: a new mask `mparams`; `narrow_values` keeps window procedures only).
   The WE call boundary keeps a PM call's message parameters whole in a thread-local (`WideMparams`) while its handler runs; the handlers take them through `we_exec::mparam` (the low half they read from their slot must match).
   A registry call (`DrgSendTransferMsg`, the standard dialogs' default procedures) still takes none past 32 bits.
2. **To the program's own window procedures they go whole:**
   `WinSendMsg` and `WinSendDlgItemMsg` (`ApiResult::Callback`'s `mp1` / `mp2` are 64-bit, and `set_up_guest_call` takes 64-bit arguments), `WinPostMsg` / `WinPostQueueMsg` (`OS2Message::wide` keeps them in the queue beside their low halves),
   `WinGetMsg` / `WinPeekMsg` (the call boundary writes them into the 64-bit `QMSG`, `note_qmsg_mparams`), `WinDispatchMsg` (`qmsg_mparams`) and the modal dialog loop.
   A window procedure's `MRESULT` comes back to a WE caller of `WinSendMsg` whole (RAX).
3. **To Warpine's own handling a value past 32 bits is a pointer**, lowered from the high-memory window to the pool (`Loader::builtin_mparam`, ADR-0187):
   no built-in message takes a wider integer, so this is not the ambiguity this record's context warns of (an integer that happens to lie in the window is never past 32 bits).
   One that is not in the window fails the call.
4. **`WM_INITDLG`'s creation parameters** above 4 GB reach the dialog procedure as the program gave them to `WinDlgBox` / `WinLoadDlg` (raised back from the pool, `queue_dialog_start`).
5. **Refused past 32 bits:**
   a send to another thread's window or through the send hooks (call chains carry 32-bit parameters), and `WinBroadcastMsg` (it reaches other programs).
   A WE program cannot set hooks, and another program's windows are reached through the desktop server's protocol, which stays at 32 bits (version 19):
   an address of one process means nothing in another.

**Warpine's own (unverified):** the whole design; a value past 32 bits to a built-in window taken as a pointer; the refusals of point 5.

**Tests:**
`whole_mparams_reach_the_pm_handlers_of_the_call_that_passed_them`, `message_parameters_past_32_bits_reach_the_programs_own_window_whole`, `a_qmsg_carries_its_mparams_low_halves_to_the_handler`, gen_api's `window_procedures_are_narrowed_and_mparams_taken_whole`, and `we_pm_controls` (17 checks:
`WinSendMsg` with a 64-bit integer and a pointer above 4 GB and an `MRESULT` above 4 GB, `WinPostMsg` through the loop, list box text above 4 GB in and out, `WinDlgBox`'s creation parameters above 4 GB, `WinBroadcastMsg` refusing them (since addendum 10, carrying them to the desktop)).

## Addendum 3 (2026-12-11): calls of up to 16 arguments

`gen_api` left any call of more than 12 arguments out of `WE_CALLS`, and `we_exec.rs` passed at most 12 on (`MAX_ARGS`, the array the handlers' slots read).
So `WinCreateWindow`, which has 13, was never served for WE programs:
a WE program could not make a child window, and the call's failure came back looking like a window handle.

The C samples build their controls from dialog templates and did not show it. `samples/rust_pm_controls` found it.

Both limits are 16 now, as the rows' bit masks are `u16`. `WinCreateWindow` is the only call this adds (932 calls).
`every_we_call_s_arguments_fit_and_win_create_window_is_one` holds it, and `rust_pm_controls_run_as_lx_and_we` makes a button, an entry field and a static text through it in a WE program.

## Addendum 4 (2026-12-13): the dialogs' and help manager's structures at 64 bits (round six W2)

- **The gap:**
  `WinFileDlg`, `WinFontDlg`, `WinCreateHelpInstance`, `WinCreateHelpTable` and `WinFreeFileDlgList` took their structures only as NULL from a WE program, since `FILEDLG`, `FONTDLG`, `HELPINIT` and `HELPTABLE` hold pointers; `WinTranslateAccel`, `WinGetDlgMsg` and `WinCallMsgFilter` took no 64-bit `QMSG`.
- **`HELPINIT`** joins `STRUCT_CALLS` (60 bytes to 44, its `cb` narrowed as `PROGDETAILS.Length` is, `phtHelpTable` lowered: a resource's `MAKELONG(id, 0xFFFF)` lowers as it is), and so do the three calls taking a `QMSG`.
- **A help table in a WE program's memory** (from `HELPINIT` or `WinCreateHelpTable`) is read at its 64-bit entries, 12 bytes (`idAppWindow`, an 8-byte subtable pointer, `idExtPanel`), each narrowed to the 8-byte form the parser reads (`help_table::narrow_entry64`, the pointer lowered); the subtables are laid out alike.
- **The standard dialogs keep their structure past the call**, so a copy made and freed around the call (as `STRUCT_CALLS` does) cannot serve them.
  A WE program's `FILEDLG` (360 bytes to 328) or `FONTDLG` (188 to 168) becomes a 32-bit copy the dialog works on while it runs (`Loader::we_narrow_copy`); each commit (OK, Apply, Cancel, an error before the dialog starts) widens it back into the program's structure (`we_widen_from`:
  its members but the pointers); a file list (`papszFQFilename`) is a list of 8-byte pointers, written whole at its 64-bit place; the copy is freed with the dialog's window (`StdDialogs::forget_windows`, then the window manager's pending guest frees).
  `QWL_USER` and `WM_INITDLG`'s mp2 name the program's own structure; the type and drive lists' pointers (`papszITypeList`, `papszIDriveList`) are read as 8-byte pointers, lowered.
  A marker layout, `WIDE`, lets these calls' pointers through `STRUCT_CALLS` unconverted for the handlers to read.
- **Left:**
  a WE dialog procedure that changes its own `FILEDLG` / `FONTDLG` while the dialog runs is not seen by the dialog (it works on the copy); `DEVOPENSTRUC`, `POLYGON`, `DRAGTRANSFER` and the spooler's and Workplace calls' structures stay NULL only.
- **Tests:**
  `we_exec.rs`'s `the_dialog_and_help_structures_narrow_and_widen` and the layouts held to the SDK headers compiled for x86-64 (`we_layouts_match_the_sdk_headers`, now with `FILEDLG`, `FONTDLG`, `HELPINIT`); `pm_filedlg.rs`'s `a_we_programs_file_dialog_writes_its_64_bit_filedlg`; `help_table.rs`'s `a_we_programs_entry_narrows`; `samples/we_pm_test` (14 checks, GCC and clang):
  a file dialog and a font dialog ended by their 64-bit dialog procedures, the results read at their 64-bit places, and a help instance.

## Addendum 5 (2026-12-13): message parameters of 64 bits through call chains (round six W3)

- **The gap (point 5 of addendum 2):** a WE program's message with a parameter past 32 bits was refused when it went to another thread's window or through `WinBroadcastMsg`, because call chains carried 32-bit arguments.
- **A chain step carries them whole:**
  `CallStep::Guest` gains `wide: Option<[u64; 2]>`, the message's `mp1` / `mp2` whole beside the low halves in `args[2]` / `args[3]` (`CallStep::send_whole`).
  When the step is run (`vcpu.rs`, `step_args`) a WE program's procedure gets them whole in RDX / RCX; a 32-bit one gets the low halves, as before; a step whose block is one of those arguments keeps the block's address.
- **To another thread's window of the program:** `WinSendMsg` sends them through the cross-thread send's step, no longer refusing them.
  The `MRESULT` of such a send still came back as its low half (the chain's result is 32-bit); since the v0.0.38 release review (`53d357ce`) the chain keeps the last call's whole RAX (`CallChain::last_wide`), which `ReturnLast` gives a WE caller, and `we_pm_controls` checks it (round seven W2:
  the second thread's procedure returns a pointer above 4 GB).
- **`WinBroadcastMsg` within the program:**
  posted ones go whole into the queues (`OS2Message::wide`), sent ones through the steps; a built-in window among the targets reads 32 bits, a pointer above 4 GB lowered for it and any other wide value as its low half (a frame's descendants always include its built-in controls, which a broadcast of the program's own message passes by).
  A broadcast that would reach other programs (the desktop's children, `BMSG_POSTQUEUE`) still refuses them: an address of one process means nothing in another.
- **Hooks:** none takes a parameter past 32 bits (they are 32-bit code, and a WE program sets none), so the send hooks' refusal stays.
- **Warpine's own (unverified):** a broadcast's built-in targets getting a non-pointer wide value's low half.
- **Tests:**
  `pm_message.rs`'s `message_parameters_past_32_bits_reach_the_programs_own_window_whole` (the cross-thread send's step carrying them whole) and `a_broadcast_within_the_program_carries_whole_parameters` (posted and sent whole, refused to other programs); `vcpu.rs`'s `a_steps_whole_message_parameters_reach_a_we_procedure`; `samples/we_pm_controls` (19 checks, GCC and clang):
  a broadcast to the frame's descendants and a send to a second thread's object window carry a 64-bit integer and a pointer above 4 GB whole, the second thread reading through the pointer.

## Addendum 6 (2026-12-13): `MLE_SEARCHDATA` and a sign-extended help-table resource

Building Warpine's own Text Editor as a WE program (ADR-0148 addendum) found two structures that a 64-bit program laid out differently from what Warpine read:

- **`MLM_SEARCH`'s `MLE_SEARCHDATA`:** the SDK's `pmctl.h` packs it to 4 with 8-byte pointers in 64-bit code (36 bytes:
  `pchFind` at 4, `pchReplace` at 12, `cchFind` / `cchReplace` at 20, `iptStart` 24, `iptStop` 28, `cchFound` 32).
  The MLE read it at the 32-bit places, so a WE program's search found nothing and Change all changed nothing.
  `pm_mle.rs` now reads a WE program's at its own places (`SEARCH_64`), its pointers lowered (ADR-0187), and writes `iptStart` and `cchFound` back there.
  A message's structure is read by the control itself, so this is done in the control, as `help_table` does for a help table's entries (addendum 4).
- **`HELPINIT.phtHelpTable` as `(PHELPTABLE)MAKELONG(id, 0xFFFF)`,** the PM Reference's way to name a help table resource:
  `MAKELONG` is a signed `LONG`, so 64-bit code sign-extends it to `0xFFFFFFFFFFFFxxxx`, which is no address; the conversion refused the call.
  A new member kind, `Member::PointerOrResource`, takes such a mark, zero- or sign-extended, as its 32 bits (`resource_mark`) and lowers anything else as a pointer.
  Only `HELPINIT`'s help table uses it.
- **Seen on the way, left open:**
  a WE call whose arguments are refused returns `ERROR_INVALID_PARAMETER` (87) whatever its module, so a refused PM call (whose failure is 0) looks to the program like a handle or TRUE.
  `doc/TODOs.md` lists it.
- **Warpine's own (unverified):** a sign-extended resource mark taken as one.
- **Tests:**
  `pm_mle.rs`'s `a_we_programs_search_data_is_read_at_its_64_bit_places`; `we_exec.rs`'s `the_dialog_and_help_structures_narrow_and_widen` (a sign-extended mark, and a value that is neither mark nor address refused); `text_editor_built_as_we_by_gcc_and_clang_edits_and_saves` (Find, Replace all, Replace, and F1's help panel, against the 32-bit build's goldens).

## Addendum 7 (2026-12-15): a refused call fails as its module's calls do (round seven W1)

- **The gap (addendum 6):**
  a WE call whose arguments could not be passed (a pointer above the window, a value past 32 bits, a structure that does not convert) returned `ERROR_INVALID_PARAMETER` (87) whatever its module.
  A PM call's failure is 0 (FALSE, NULLHANDLE, `GPI_ERROR`), so 87 read as a handle or TRUE:
  a refused `WinCreateHelpInstance` gave the program a help instance that did not exist.
- **Each row says how its call is refused:** `gen-we-calls` writes `refused: WeRefused::PmFailure` for the calls of PM's modules (`PM_FAILURE_MODULES`:
  PMWIN, PMGPI, PMSHAPI, HELPMGR, PMSPL, PMCTLS, PMDRAG, PMWP) whose result is no error code, and `WeRefused::Code` for the rest, the calls returning `APIRET` / `APIRET16` / `SPLERR` included (`CODE_RESULTS`:
  the `Win*Sem` calls, the spooler's `Spl*Enum` / `Spl*Query` calls). 483 rows fail as PM's do, 468 with a code.
- **A PM refusal** returns 0 and sets `PMERR_INVALID_PARAMETERS` as the thread's PM error, read by `WinGetLastError`; no memory for a structure's 32-bit copy sets `PMERR_INSUFFICIENT_MEMORY`.
  A code refusal stays 87, or `ERROR_NOT_ENOUGH_MEMORY` (8).
  `we_struct_call` now returns why it refused (`Refusal`), and each caller answers from its row (`Loader::we_refused`).
- **A call without a row** (not yet available to WE programs) of a PM module fails the same way, where it returned `ERROR_INVALID_FUNCTION` (1, TRUE to a PM program); the generated table carries the module list, so the loader and the generator use one.
- **Warpine's own (unverified):** OS/2 has no refusal of this kind; `PMERR_INVALID_PARAMETERS` as its error, and 0 as the failure value for every PM call (a few PM calls fail with another value, such as `GPI_ALTERROR`, -1).
- **Tests:**
  `we_exec.rs`'s `refused_calls_answer_as_their_module_fails` (rows of each kind, and both answers' values and errors); `gen_api`'s `error_code_results_are_told_apart`; `samples/we_pm_test` (17 checks, GCC and clang):
  a refused `WinCreateHelpInstance` and `WinQueryWindowText` fail with 0 and `PMERR_INVALID_PARAMETERS`, a refused `DosWrite` with 87.

## Addendum 8 (2026-12-16): containers at 64 bits (round seven W3)

The container read and wrote its structures at their 32-bit layouts, so a WE program's records, field infos and the structures it passes (`RECORDINSERT` …) were misread, and the notifications it got (`CNRDRAWITEMINFO`, `CNREDITDATA`, `CNRDRAGINFO`) were laid out for 32-bit code.

- **One rule for every container structure:**
  each is `#pragma pack(2)` with 4-byte `ULONG`s and handles, so its 64-bit layout is the 32-bit one with each pointer word widened to 8 bytes in place (the layouts `crates/warpine-os2-sys` asserts for `x86_64`).
  `pm_structs.rs` holds each structure's pointer words (`cnr::RECORDCORE` …) and the pure `wide_offset` / `widen_words` / `narrow_words`; `walk_chain` takes a reader of links, 4 or 8 bytes.
  They are unit-tested against the asserted offsets and fuzzed in the `pm_structs` target (the plan's `pm_records`:
  the walker had moved there in round six), both widths.
- **The container** (`pm_container.rs`) reads a record's or field info's fields at the program's width (`rc`, `fio`), its pointers through `read_gptr` (8 bytes, lowered, ADR-0187) and writes its own with `write_gptr` (raised);
  `CM_ALLOCRECORD` / `CM_ALLOCDETAILFIELDINFO` give `cb` 80 / 44 and chain by 8-byte links;
  `RECORDINSERT`, `FIELDINFOINSERT`, `SEARCHSTRING`, `QUERYRECORDRECT`, `CNREDITDATA`, `CNRINFO` and the record arrays are read (`CNRINFO` written) at the width; a `CFA_STRING` value takes 8 bytes of the record.
- **Notifications** are widened where they are built (`cnr_block`):
  `NOTIFYRECORDEMPHASIS`, `NOTIFYRECORDENTER`, `CNREDITDATA` (its `cb` 40), `CNRDRAGINIT`, the `CNRDRAWITEMINFO` after an `OWNERITEM` (whose `hItem` stays a 4-byte address below 4 GB), `CNRDRAGINFO` / `CNRLAZYDRAGINFO`, and the value set's `VSDRAGINFO` (the same flaw, fixed alongside).
- **Warpine's own (unverified):**
  `CM_SORTRECORD` / `CM_FILTER` refused a `pStorage` in the high-memory window with `PMERR_INVALID_PARAMETERS`, as a chained call's arguments were 32 bits.
  Since round eight W3 a chain step marks the arguments that are the program's lowered pointers (`CallStep::Guest`'s `raised` bits), and a WE procedure gets them raised (`we_raise`), so the comparison and the filter get the `pStorage` whole.
- **Tests:**
  `pm_structs`' `the_containers_structures_widen_their_pointers_in_place` and `widened_words_narrow_back`, `walk_chain`'s 8-byte links; `pm_container`'s `a_we_programs_container_structures_are_at_its_width`; `pm_drag`'s `a_lazy_drop_on_a_container_is_cn_dropnotify` at both widths; `samples/we_cnr_test` (21 checks, GCC and clang).


## Addendum 9 (2026-12-16): hooks (round eight W2)

`WinSetHook` and `WinReleaseHook` are WE calls:
their `PFN` is a procedure in the program's objects below 4 GB, narrowed as a window procedure is (`NARROW_PFN_CALLS` in the generator).
Warpine calls a WE program's hooks through `set_up_guest_call`, System V, as it calls its window procedures, with the arguments it gives a 32-bit program's.

A hook kind is open to WE programs when Warpine calls it with arguments that are values, the program's own pointers given back raised, or Warpine's buffers laid out alike at both widths:
the help, find-word (its text raised), code page changed, destroy-window and message-control hooks. It is an allow-list (code review):
a kind Warpine does not call yet is refused until its arguments are checked at 64 bits.
The input, message-filter, send-message and journal kinds (`HK_INPUT`, `HK_MSGFILTER`, `HK_CHECKMSGFILTER`, `HK_MSGINPUT`, `HK_SENDMSG`, `HK_JOURNALRECORD`, `HK_JOURNALPLAYBACK`) are given a `QMSG` or `SMHSTRUCT` in 32-bit words, so `WinSetHook` refuses them for a WE program with `PMERR_INVALID_PARAMETERS` (unverified) until those structures are given at 64 bits (doc/TODOs.md).

Tests: `we_pm_test` (27 checks) sets a code page changed hook (called by `WinSetCp` with the old and new code pages) and a destroy-window hook (called with the window), and is refused an input hook.

## Addendum 10 (2026-12-16): message parameters between programs (round eight W4)

The desktop protocol's `Post`, `Send` and `Broadcast` calls carry `mp1` and `mp2` in 64 bits (protocol 30).
A WE program's call takes them whole from its call boundary (`we_exec::mparam`).
The receiving program queues them whole (`post_wide_to_queue`, `OS2Message::wide`) or runs a sent one through `CallStep::send_whole`.
A WE receiver's window procedure gets them as they were sent, and a 32-bit one gets the low halves, as before.
`WinBroadcastMsg` no longer refuses wide values for the desktop or `BMSG_POSTQUEUE`:
an address of one process means nothing in another at any width, and a value past 32 bits may be an integer.

Left open: a remote send's result (`WinReply::Value`) stays 32 bits, and the send hooks, which WE programs cannot set (addendum 9), get the low halves.

Tests:
`pm_remote.rs`'s `another_programs_parameters_past_32_bits_arrive_whole`, the protocol's round trip, `pm_message.rs`'s broadcast test; `we_xproc_test` (GCC and clang, 6 checks):
two WE programs, the parent's send, post and broadcast reaching the child's procedure whole.

## Addendum 11 (2026-12-17): a remote send's result past 32 bits (round nine W2)

A WE program's window procedure may answer another program's `WinSendMsg` with an `MRESULT` past 32 bits.
The desktop protocol gets a reply of its own for it, `WinReply::Wide(u64)` (tag 9, protocol 31), sent only when the procedure's whole 64-bit result does not fit 32 bits (`pm_remote::send_reply`); every other answer stays `WinReply::Value(u32)`, so a 32-bit procedure's answers and the 88 places that read `Value` are unchanged.
`WinReply::Value` was not widened: most replies are BOOLs, handles and window words, and widening it would have changed every reader for one call.

The sender takes a `Wide` reply by its own width:
a WE caller gets it whole through a call chain without calls ending in `ChainThen::ReturnWide`, which `vcpu.rs` writes to RAX whole for a WE program; a 32-bit caller gets its low half, as an `MRESULT` of 32 bits always was.
DDE's replies, BOOLs, take a `Wide` one's low half.

Tests:
the protocol's round trip with a `Wide` reply; `pm_remote.rs`'s `a_sends_answer_is_wide_only_past_32_bits`; `vcpu.rs`'s `a_we_chain_gives_its_pointers_back_raised` (`ReturnWide` at both widths); `we_xproc_test` (GCC and clang, 7 checks):
the child's `MRESULT` `0x987654321` comes back whole to the parent.

## Addendum 12 (2026-12-17): the hooks given a QMSG or SMHSTRUCT (round nine W3)

A WE program sets the input, message-filter, send-message and journal (record and playback) hooks too (`pm_hook::we_hook_kind`). Warpine builds what they are given at the program's width:

- **`QMSG`.**
  A chain step names the argument that points to a 32-bit `QMSG` (or is its block, the tracking loop's), `CallStep::Guest::qmsg` (`CallStep::hook_qmsg`).
  For a WE procedure `vcpu.rs` writes its 40-byte layout (`os2/pm.h`:
  `mp1` at 8, `mp2` at 16, `time` at 24) below the stack in the block's place and passes that; when the hook returns, its fields go back into the 32-bit `QMSG` (`Loader::narrow_hook_qmsg`), so an input hook's change reaches the message, as on a 32-bit program.
  A 32-bit procedure gets the `QMSG` where it is, as before.
- **The call's copies kept.**
  `WinGetMsg` / `WinPeekMsg` / `WinCallMsgFilter` give their handlers a 32-bit copy of the program's `QMSG` (`we_struct_call`), which was widened back and freed as the handler returned.
  With hooks the handler returns a chain that reads the copy as the hooks run and at its end, so a call that returns a chain keeps its copies with it (`CallChain::we_kept`, `we_exec::WeKept`) until the chain ends (`finish_chain`:
  widened back, then freed; carried on by `ChainEnd::Next`; freed only when an exception leaves the chain). The copy also keeps the message parameters whole:
  as the handler wrote them (a message the program posted itself past 32 bits), as `WinCallMsgFilter` was given them, or as a hook left them; the program's `QMSG` gets them whole unless their low halves changed since (an accelerator's translation).
  The whole values used to be written over the translated message's.
- **`SMHSTRUCT`.** A WE program's send hooks get the 28-byte layout (`os2/pmctl.h`, 2-byte packed:
  `mp2` at 0, `mp1` at 8, `msg` at 16, `hwnd` at 20, `model` at 24), the `MPARAM`s whole (`pm_hook::smhstruct`).
  The sends that refused a parameter past 32 bits while send hooks were set no longer do: a WE process's hooks are its own 64-bit code.

The layouts were measured from the SDK's headers with clang at both widths.

The review of round nine group W:
a modal dialog's loop keeps the message's whole parameters with its chain (`CallChain::qmsg_whole`), gives them to its WE hooks, keeps what they write, and dispatches them when the low halves are still the hooks';
a kept copy's whole parameters go back to the program only while its message is the one they were written with (`WeKept::whole_msg`, not after an accelerator's translation);
and a remote send's answer that Warpine took lowered, a WE procedure's pointer into its window, goes as that 32-bit value (addendum 11).

Left open: the tracking loop's message-filter hooks and journal playback give a WE hook a `QMSG` of Warpine's that holds the low halves:
an `MPARAM` past 32 bits the hook writes there is cut (`doc/TODOs.md`). `HK_CHECKMSGFILTER` and `HK_MSGINPUT` stay refused.

Tests:
`pm_hook.rs`'s `we_hooks_get_their_structures_at_64_bits` and the allow-list test; `vcpu.rs`'s `a_we_hook_gets_its_qmsg_at_64_bits_and_its_changes_come_back`; `we_exec.rs`'s `a_kept_qmsg_copy_goes_back_whole_at_the_chains_end`; `we_pm_test` (GCC and clang, 40 checks):
an input hook sees a posted message's `mp1` whole and changes its `mp2`, which `WinGetMsg`'s `QMSG` and the window get, a TRUE swallows a message, `WinCallMsgFilter`'s filter sees the 64-bit `QMSG` and its TRUE comes back, a send hook gets both `MPARAM`s whole, a journal-record hook sees a posted `WM_CHAR`.
With the `QMSG` conversion turned off, four of them fail.

## Addendum 13 (2026-12-17): DRAGTRANSFER and OBJCLASS at the program's width (round nine W4)

Two structures with pointers that Warpine makes for a program, and one table it reads, are now at a WE program's width; the calls took NULL only.

- **`DRAGTRANSFER`** (`os2/pmdrag.h` at 64 bits, measured with clang:
  32 bytes, `pditem` 8 bytes at 8, `hstrSelectedRMF` 16, `hstrRenderToName` 20, `ulTargetInfo` 24, `usOperation` 28, `fsReply` 30).
  `DrgAllocDragtransfer` makes a WE program's records at this size, `cb` set to it, in the session's shared arena as before (below 4 GB, so the pointer the program gets is its own).
  Warpine reads one field, `fsReply`, which `DrgSendTransferMsg` / `DrgPostTransferMsg` clear, at the program's offset; it finds a record's array by the program's record size.
  `DrgFreeDragtransfer` and `DrgPostTransferMsg` take the pointer (`WIDE` rows in `STRUCT_CALLS`: lowered, read by the handler at the program's width).
- **`OBJCLASS`** (24 bytes: `pNext`, `pszClassName`, `pszModName`, 8 bytes each).
  `WinEnumObjectClasses` writes a WE program's chain at this layout, each pointer an address in the program's buffer given back raised (`we_raise`), so a buffer in `OBJ_ANY` memory above 4 GB holds a chain the program can walk (`pmwp_objects::objclass_chain`).
- **`DrgDragFiles`' tables** of file names, types and target names: 8-byte `PSZ`s, as many as its count, narrowed (`PSZ_LIST`; a count past 4096, the handler's own bound, is refused).

Left open:
a `DRAGTRANSFER` that crosses between a WE and a 32-bit program (the target allocates it at its width, the source reads it at its own); converting it as it is given across (`drg_transfer_to_other`) needs the receiver's width, which the desktop server does not tell (`doc/TODOs.md`).

Tests:
`pm_drag.rs`'s `a_we_programs_drag_transfers_are_at_its_width`; `pmwp_objects.rs`'s `a_we_programs_class_chain_is_at_its_width`; `we_exec.rs`'s `drg_drag_files_tables_are_narrowed_by_their_count`; `we_pm_test` (44 checks):
two 32-byte records, one posted as `DM_RENDER` with its `fsReply` cleared and freed, a chain of the 14 built-in classes and more in `OBJ_ANY` memory, every pointer inside the buffer.

## Addendum 14 (2026-12-18): the tracking loop's filters and journal playback (round nine follow-ups)

Addendum 12 left two `QMSG`s of Warpine's own that hold only the low halves of a WE message's parameters.

- **The tracking loop's message filters** (`MSGF_TRACK`) are given the message the loop took as a step's block.
  The chain now carries the message's whole parameters for that block (`CallChain::qmsg_whole` at `pm_hook::QMSG_WHOLE_IN_BLOCK`), and a WE filter's 40-byte `QMSG` holds them whole.
  The loop goes on with the message it held, as for a 32-bit program, so nothing a filter writes there is used, at either width.
- **Journal playback** plays keys and the pointer (`pm_journal.rs` `played_event`):
  `WM_CHAR`'s flags, scan code and character, and a pointer message's position and hit-test code, all within 32 bits.
  Upper halves a WE playback hook writes there have no meaning and are not kept. Nothing changes.

**Warpine's choice (unverified):** the upper halves of a played message's parameters dropped.

Tests: `vcpu.rs`'s `a_we_filter_gets_a_blocks_qmsg_with_its_whole_parameters`, `pm_track.rs`'s `the_tracking_filters_get_a_we_message_s_whole_parameters`.

## Addendum 15 (2026-12-18): a DRAGTRANSFER between the two widths (round nine follow-ups)

Addendum 13 left open a rendering conversation between a WE and a 32-bit program: the target allocates the `DRAGTRANSFER` at its width, and the source read it at its own.

- **The receiver converts, by the record's `cb`.** The sender's width is not told by the desktop server, but every record says its own:
  `cb` is 28 for a 32-bit program's, 32 for a WE program's (`DrgAllocDragtransfer` sets it).
  When a `DM_RENDER` or `DM_RENDERCOMPLETE` from another program arrives (sent or posted, `pm_remote.rs`) with mp1 a record of the other width in a block of the session's arena this process holds, the window gets the matching record of a copy at this program's width (`pm_drag.rs` `transfer_for_receiver`):
  the array's records (those from the block's start whose `cb` says so, at most 4096), in a block of this process's own, listed with its `DRAGTRANSFER` arrays.
  The copy is filled from the array again at each such message.
- **What the program changes goes back.**
  Before this program answers a message another program sent (`mirror_back`, before `link.answer`), before it sends or posts a record of the copy to another program (where the other program's own record goes in its place, `transfer_for_sender`), and when it frees the copy (`DrgFreeDragtransfer`, which also lets go of the array), every field but `cb` is written into the array at its width.
  `pditem` points into the arena, below 4 GB, at both widths; a WE program's past 4 GB is written as 0 for a 32-bit one.
- **Bounded.** A process keeps at most 16 copies; past them the oldest is written back and let go, as a free would.
- `DM_RENDERPREPARE` (0x0327, Open Watcom's `os2/pmstddlg.h`) carries one too and is converted alike, as is its answer's record; the SDK defines it with the drop's other messages it lacked (`DM_DISCARDOBJECT`, `DM_PRINTOBJECT`, `DM_DRAGOVERNOTIFY`, `DM_RENDERFILE`, `DM_FILERENDERED`, `DM_EMPHASIZETARGET`, `DM_PRINT`; round nine follow-ups).

**Warpine's choices (unverified):** telling the width by `cb`; converting at the receiver; when copies are written back; the bound of 16.

Tests:
`pm_drag.rs`'s `drag_transfers_cross_between_the_widths`; `gui_pm_xdrag_test_drags_between_widths` runs `pm_xdrag_test` with a 32-bit parent and a WE child (`make we`, `we.mk`) and the other way round (32 checks each, `DM_RENDERPREPARE` among them).
With the conversion off, its "its DRAGTRANSFER names the item and the target file" check fails.

## Addendum 16 (2026-12-19): CREATESTRUCT and WNDPARAMS at 64 bits (round thirteen W3)

Round twelve gave 32-bit window procedures `WM_CREATE`'s `CREATESTRUCT` and ADR-0209 sent them the window-parameter messages; a WE program's `mp2` stayed NULL, and its windows' text was set and read directly.

- **The layouts.** `<os2/pm.h>`'s structures are packed at 2. A WE program's `CREATESTRUCT` is 68 bytes:
  `pPresParams` 0, `pCtlData` 8, `id` 16, `hwndInsertBehind` 20, `hwndOwner` 24, `cy` … `flStyle` 28–44, `pszText` 48, `pszClass` 56, `hwndParent` 64.
  Its `WNDPARAMS` is 40: `fsStatus` 0, `cchText` 4, `pszText` 8, `cbPresParams` 16, `pPresParams` 20, `cbCtlData` 28, `pCtlData` 32. Handles stay 4 bytes.
  `pm_structs.rs` holds both (`CreateStruct::words_we`, `WNDPARAMS_WE`), checked against the offsets `crates/warpine-os2-sys`'s generated bindings assert for x86-64.
- **`WM_CREATE`.**
  `WinCreateWindow`, `WinCreateStdWindow` and a dialog template's items of the program's classes give a WE procedure the 64-bit structure, each pointer raised to the program's own address (a class atom as it is).
  The chain block grows to 72 bytes to hold it.
- **Window parameters.**
  `WinSetWindowText`, `WinQueryWindowText`, `WinQueryWindowTextLength` and a spin button's or combination box's field changes reach a WE procedure as `WM_SETWINDOWPARAMS` / `WM_QUERYWINDOWPARAMS` with a 64-bit `WNDPARAMS`, as a 32-bit one's do.
  The built-in classes' processing and `WinDefWindowProc`'s read and write it at 64 bits, `pszText` lowered.
  One past 4 GB is not reached yet, and the message is FALSE.
- **`WrpBuiltinWindowProc`** (WARPINE.5), the procedure `WinSubclassWindow` returns for a built-in window, was not among the calls a WE program may make, so a WE subclass could not pass a message on.
  `os2/warpine.h` now declares it, and `WE_CALLS` holds it (998 calls).
  Its `MPARAM`s are lowered as a built-in window's handling lowers them (`LOWERED_MPARAM_CALLS`:
  a pointer into the pool lowered, another value past 32 bits refused), and a refusal is PM's (0, `PMERR_INVALID_PARAMETERS`; `gen_api`'s `PM_FAILURE_CALLS`), not an error code that would read as TRUE.

**Warpine's choices (unverified):** a `pszText` past 4 GB refused by the built-in processing.

Tests:
`pm_structs.rs`'s `a_we_program_s_createstruct_and_wndparams_are_laid_out_at_64_bits`; `we_pm_test` (`WM_CREATE`'s structure, a procedure keeping its own text, a subclassed entry field passing the message on, a built-in field answering a 64-bit `WM_QUERYWINDOWPARAMS`, and window 77's text kept by its procedure from its `CREATESTRUCT`, past 4 GB), 62 checks.

## Addendum 17 (2026-12-20): every call into the program (round thirty)

The plan's review said that which callbacks a WE program gets was known only kind by kind, where each was built. Round thirty listed them all.

- **The list** is `loader/we_calls_in.rs` (built for the tests only): 86 kinds, each with the module that makes it, what the program is given, and what it is for a WE program.
  - *Made* (72): 53 with the check of a WE sample, 19 shown by another row's (the same frame with values only, or a structure of 32-bit fields alike at both widths; each says which).
  - *Refused* (10): the hook kinds below.
  - *Not reached* (4): the 32-bit exception dispatch and `_DLL_InitTerm` frame (a WE program has `we_xcpt.rs` and a chain of System V calls), 16-bit entries, REXX's handlers (REXX has no WE calls).
- **Its tests hold it to the code.**
  Every hook kind `WinSetHook` knows, every `OwnerCallKind` and every `ApiResult` that enters the program has its row, by matches without a wildcard; every module that builds a `CallStep` is named by a row; each row's code and each check's text exist; the counts are pinned.
  A new kind fails until it is decided.
- **One defect found: `DDEINIT`.** `WM_DDE_INITIATE` and `WM_DDE_INITIATEACK` carried the 32-bit structure to every program.
  A WE program's holds two 8-byte pointers (24 bytes, packed to 2).
  It is written at the program's layout; one given to another program is written at the sender's, with the wider layout's room (a program's own, sent within the process, follows its layout exactly), and rewritten in place at the receiver's when the message arrives, told by its `cb`.
  Only a block the arena marks as a given `DDEINIT` and the receiver holds is rewritten.
- **The refused hook kinds have one reason.**
  The ten kinds refused to WE programs (`HK_LOADER`, `HK_REGISTERUSERMSG`, `HK_PLIST_ENTRY`, `HK_PLIST_EXIT`, `HK_CALLHOOK`, `HK_WINDOWDC`, `HK_CHECKMSGFILTER`, `HK_MSGINPUT`, `HK_LOCKUP`, `HK_FLUSHBUF`) are exactly those Warpine calls for no program.
  None was built for WE alone:
  a hook is built for both widths or neither, and building them is PM work (`doc/TODOs.md`, *Hooks*), two of them (`HK_LOADER`, `HK_REGISTERUSERMSG`) without a public description of their arguments.
  The refusal stays, and is logged: a 32-bit program's such hook is stored and silent, which a new platform need not copy.
  A test fails when a module comes to name one of them.

**Left open:**
- The 19 kinds without a check of their own. Most need the pointer's or the keyboard's input (drag notifications, `CN_ENTER`, menus, `WM_QUERYTRACKINFO`), which wants a scripted WE sample.
- Item handles that are `ULONG`s in the headers (`LM_SETITEMHANDLE`, a notebook page's data, a menu item's `hItem`): a WE program cannot keep a pointer there. A header-type decision, not a framing one.
- A container's notification with a record in `mp2` passes the record's 32-bit address: right as long as records are memory `CM_ALLOCRECORD` gives, below 4 GB.

**Warpine's choices (unverified):** converting a `DDEINIT` at the receiver, by its `cb`; refusing, not storing, a WE program's hook of a kind never called.

Tests:
`we_calls_in.rs`'s six; `pm_dde.rs`'s `a_we_programs_ddeinit_is_at_its_layout`; `shared_arena.rs`'s `a_given_ddeinit_of_the_other_width_is_rewritten_for_the_receiver`; `we_program_is_called_with_its_structures_at_64_bits` (`we_callin_test`, 23 checks, GCC and clang); `dde_initiate_between_a_32_bit_program_and_a_we_one` (`dde_width_test`, both ways).

### What the review of round thirty found

No defect of memory safety or isolation: the rewrite of a given `DDEINIT` touches 24 bytes at the start of a block only Warpine can mark, which the receiver holds. Fixed in the review's commit:

- **The list's tests had less teeth than said.**
  The test of the modules that build a call step read each file up to its first `#[cfg(test)]`, which in six of them is an early test-only item:
  it saw none of their steps. It reads up to the first module of tests, and asserts that it sees the modules known to build steps.
  The test of the refused hook kinds skipped `pm_hook.rs`, where most hooks are asked for; it reads that module's calls too.
- **Three rows cited a check that did not show their kind** (a drag's messages, SOM's initializers, a signal's handler); each names one that does. A drag's messages are shown by `pm_xdrag_test`'s WE build.
- **SOM's one row for "the rest" hid kinds with different reasons.** It is five rows, each with its own; the tracking loop's filter and another program's `WM_HITTEST` have rows too (86 in all).
- **A 32-bit program's own `DDEINIT` had moved its names.** Only one given to another program has the wider layout's room.
- `dde_width_test`'s child ends by itself if its parent never tells it to; the refusal's log line is written once a process.

Left as it is: a `STYLECHANGE` (the font dialog's) is not declared by the SDK's headers, so a program has no type to read it with, at either width.

## Addendum 18 (2026-12-23): thirteen hook kinds, and a notebook page's items (round fifty-one)

`WinSetHook` takes a WE program's procedure for `HK_CHECKMSGFILTER`, `HK_MSGINPUT` (each with the 40-byte `QMSG`) and `HK_WINDOWDC` too, now that they are called for any program (ADR-0026 addendum).
Seven kinds stay refused.
A notebook page's items of the program's class get `WM_CREATE` with the 68-byte `CREATESTRUCT`, the control data's address in mp1 whole.
Each kind has its row in `loader/we_calls_in.rs`; the table in addendum 17's text counts the kinds as they stood then.
