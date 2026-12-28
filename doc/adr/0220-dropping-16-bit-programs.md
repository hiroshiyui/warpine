# ADR-0220: Dropping 16-bit programs, keeping the 16-bit calls of 32-bit programs

- **Status:** Accepted (2026-12-22); built 2026-12-23
- **Date:** 2026-12-22
- **Deciders:** the maintainer, with Claude.
- **Supersedes:**
  ADR-0136 (16-bit DLLs), ADR-0137 (registered VIO / KBD / MOU subsystems), ADR-0138 (16-bit code calling 32-bit DLLs); the 16-bit programs' parts of ADR-0050 (OS/2 1.x semaphores), ADR-0049 (shared segments), ADR-0113 (ring 3), ADR-0131 (their exemption from NX) and ADR-0219 (their loads)
- **Keeps:** ADR-0040 (information segments), ADR-0134 (LDT tiling, Far16 calls), ADR-0110's exceptions in 16-bit code
- **Sources:** Open Watcom's 32-bit headers (`bsesub.h`, `bsedos.h`, `pmavio.h`, `bdcalls.h`: which calls are `APIENTRY16`); the fixups of the pinned LIBCn and LIBCx binaries (`vendor/setup_ported.sh`, ADR-0175) and of Warpine's samples.

## Context

Warpine runs 32-bit programs (LX), its own 64-bit ones (WE), and 16-bit programs of OS/2 1.x (NE). The 16-bit side was finished in December 2026 and works.

Who would use it?
A 16-bit OS/2 application still in production most likely runs on the real OS/2, in a virtual machine, and its maintainers have no reason to move it here.
This is the maintainer's judgement; nobody has been asked. New software is written for the 32-bit API or for WE.
Warpine's goal is an API-compatible base for a Free Software platform, with legacy applications handled case by case.

Keeping it has a price:

- **Code:** about 7,000 lines in files of their own (of about 308,000), and branches in shared code: signals, exit lists, module loading, thread start, shared memory.
- **Every kernel change is made twice.** Round forty-seven needed a second way to wait for a DLL's initialization, without a test of its own, and left a TODO for 16-bit DLLs.
- **Security:** a 16-bit process runs without no-execute protection (ADR-0131), and the NE format is one more parser of untrusted files.

16-bit **calls** are another matter: 32-bit programs make them. On OS/2, VIO, KBD and MOU are 16-bit subsystems, and a 32-bit program reaches them through its C library's Far16 thunks. Which ones 32-bit programs use can be measured:

| Source | 16-bit calls |
|---|---|
| Open Watcom's 32-bit headers | VIO, KBD and MOU (`bsesub.h`); device monitors, Advanced VIO and the bidirectional NLS calls, which Warpine does not have |
| LIBCn | `DosSetSigHandler` (DOSCALLS 14), `DosFlagProcess` (15), `KbdPeek`, `KbdCharIn`, `KbdSetStatus`, `KbdGetStatus`, `VioGetMode` |
| Warpine's samples | `DosGetInfoSeg` (DOSCALLS 8), `DosGetVersion` (92), `DosGetPID` (94), `VioGetCurPos` and others of VIO |

## Decision

### 1. What goes

- **Running NE programs:** the NE parser (`src/ne/`), the loader and its fixups, the 16-bit start-up, 16-bit threads, signals to 16-bit programs, their exit lists.
- **NE DLLs**, for 16-bit and 32-bit programs alike, and 32-bit DLLs loaded by 16-bit programs.
- **The 16-bit calls only 16-bit programs make:** files, extended attributes, processes, semaphores and timers, segments, modules and resources, queues, NLS and the shell's 1.x calls.
- Their samples (`ne_*`), tests, the `ne_parse` and `fileio16` fuzz targets, and the 16-bit rows of the compatibility chart that no longer stand.

### 2. What stays

- **What 16-bit code inside an LX module needs:** the LDT and its tiles, `DosFlatToSel` / `DosSelToFlat`, tiled shared memory (`OBJ_TILE`), 16:16 fixups, code tiles, the thunk tile, exceptions raised in 16-bit code.
- **The 16-bit calls 32-bit programs make:** VIO, KBD and MOU, and DOSCALLS 8, 14, 15, 92 and 94.
- **More by evidence.** A further 16-bit call is kept or added when a 32-bit program, built from public source, is shown to make it.

### 3. What a program gets instead

- **Starting an NE program** fails before any of it runs: `DosExecPgm` with `ERROR_BAD_EXE_FORMAT` (193), `WinStartApp` with `PMERR_INVALID_APPL`.
  (`DosStartSession` starts nothing: it is a stub.) The command line says that the file is a 16-bit OS/2 1.x program and that Warpine no longer runs those.
  Only the header's signature is looked at.
- **Loading an NE DLL** fails with `ERROR_BAD_EXE_FORMAT`. `wap` refuses to pack an NE program or DLL.
- **A 32-bit program that calls a 16-bit entry point that went** ends with a report that names the call. Returning from it is not safe: a 16-bit Pascal call removes its own arguments, and only a known call says how many.
- **`DosQueryAppType`** still says that an NE file is a 16-bit program.

### 4. Replacing VIO, KBD and MOU calls is refused

A 32-bit program may call `VioRegister`, `KbdRegister` and `MouRegister`, but the routine it registers is 16-bit code, in practice in an NE DLL.
The registration fails: `ERROR_VIO_REGISTER`, `ERROR_KBD_REGISTER`, `ERROR_MOUSE_REGISTER`. The router (`ne_register16.rs`, 530 lines) goes.
No 32-bit program that needs it is known (decided by the maintainer).

### 5. When

In a round of its own, before round forty-eight, so that the kernel rounds no longer carry the 16-bit side. The last commit before it gets a tag, and the change log names what is lost.

1. Refuse NE programs and DLLs, with the messages above and a test for each way to start one.
2. Remove the loader, start-up, threads and signals, then the calls, with their samples, tests and fuzz targets.
3. Move what stays out of the `ne_` modules, under names that say what it is (the Far16 calls).
4. The documents, and the superseded ADRs' status.

`far16_test`, `xcpt16_test`, `bigdata_test`, the VIO / KBD / MOU samples and `ported_libcn_tools_load` must pass after each step.

## Alternatives considered

- **Keep the registrations for routines in an LX DLL's 16-bit object:** the router would stay, with a hand-written DLL as its only test.
- **Keep all of it, frozen:** no new work, but its tests and branches stay in the way of every kernel change, and the processes without NX stay.
- **Drop the 16-bit calls too:** simplest, but Open Watcom's own text-mode programs use VIO through them, and LIBCn's start-up needs `DosSetSigHandler`.
- **Move it into a separate program or a feature switch:** the shared kernel would still have to serve it, and a switch doubles what is tested.

## Consequences

- OS/2 1.x programs, and 32-bit programs that need an NE DLL, no longer run. For those, the real OS/2 in a virtual machine is the answer.
- Every process that Warpine starts has no-execute protection, unless `WARPINE_NX=off`.
- Coming back is possible from the tag, but costs more the further the kernel moves on.
- Warpine's own choices (the errors, the message, the end of a program that calls what went) are unverified (`doc/unverified.md`).
- ADR-0219's open point on 16-bit DLLs' lifecycle is closed by it.

## As built (2026-12-23)

- **The tag** is `16bit-ne-support-removal`, on the last commit before the change.
- **A call that went** ends the program as an unhandled exception does:
  the report names it ("DOSCALLS.49 is a 16-bit OS/2 call Warpine does not provide"), the exit list runs with `TC_EXCEPTION`, the exit code is 1.
  Found on the way: an exit routine started from 16-bit code ran with 16-bit segments and faulted, so also after a fault in a Far16 thunk; it starts flat now.
- **`DosSetSigHandler`** keeps a handler and gives it back, and never calls it; **`DosFlagProcess`** tells whether the process is there. A 32-bit program ignored the flags before, too.
- **Thread 1 in 16-bit code** now takes signals and terminations as in 32-bit code: its handlers and exit routines run flat.
  Before, 1.x signal handlers had it interrupt a blocking call that a 32-bit program then made again for ever (Ctrl+C at `KbdCharIn` through a thunk), and a termination from another thread skipped the exit list.
- **The evidence** for the five Control Program calls: the 16:16 imports of every LX program and DLL in the samples, the applications and the pinned ports.
  Outside VIO, KBD and MOU the only others were `DOSCALLS.69` and `WDIO` in Open Watcom's `parserv.exe`, which Warpine never provided.
- **The modules:** `loader/far16.rs`, `far16_signal.rs`, `far16_sub.rs`.
- **The chart:** 5 of 235 calls of the 16-bit Control Program (141 before), 0 of 70 of the shell (24), and 100 of 110 of VIO, KBD and MOU, unchanged. The whole change took about 10000 lines out of the tree.
