# ADR-0137: Registered VIO, KBD and MOU subsystems of 16-bit programs

- **Status:** Superseded by ADR-0220 (the registrations are refused)
- **Date:** 2026-12-01
- **Sources:**
  EDM/2's reference pages <https://www.edm2.com/index.php/VioRegister>, <https://www.edm2.com/index.php/KbdRegister>, <https://www.edm2.com/index.php/MouRegister> and <https://www.edm2.com/index.php/VioGlobalReg> (the frame a replacement routine gets, its return values, the masks, VIO's index numbers, the mouse function codes);
  Open Watcom's 16-bit `bsesub.h` (prototypes) and `bseerr.h` (`ERROR_VIO_INVALID_MASK` 349, `ERROR_VIO_INVALID_ASCIIZ` 403, `ERROR_VIO_DEREGISTER` 404, `ERROR_KBD_INVALID_ASCIIZ` 408, `ERROR_KBD_INVALID_MASK` 409, `ERROR_KBD_REGISTER` 410, `ERROR_KBD_DEREGISTER` 411, `ERROR_VIO_REGISTER` 426);
  ADR-0136 (the routines live in 16-bit DLLs)

## Context

`VioRegister`, `KbdRegister` and `MouRegister` let a program replace calls of the video, keyboard and mouse subsystems with routines of a DLL — a session's alternative subsystem, or an environment that watches its calls.
`MouRegister` only recorded the registration; the others were missing.
The routines are 16-bit code in a DLL, called by the subsystem's router; with ADR-0136 a 16-bit program's DLLs load, so the calls can be routed.

The VIO and mouse pages describe the router:
four values (five words) pushed on the program's frame — the function's index, a near pointer, the caller's DS and the router's far return address — then a far call to the routine, which returns with the stack as it got it; AX = 0 returns 0, AX = -1 passes the call to the base subsystem, another AX is the call's error.
The keyboard page gives the mask but not the call.

## Decision

- **The calls** (`src/loader/ne_register16.rs`), for 16-bit programs:
  `VioRegister(module, entry, mask1, mask2)` / `VioDeRegister`, `KbdRegister(module, entry, mask)` / `KbdDeRegister`, `MouRegister` (checked by the mouse manager as before) / `MouDeRegister`.
  Names longer than 8 + NUL (module) or 32 + NUL (entry) are `…_INVALID_ASCIIZ`; a mask that is empty or sets reserved bits is `…_INVALID_MASK`; a second registration is `ERROR_VIO_REGISTER` / `ERROR_KBD_REGISTER` / `ERROR_MOUSE_REGISTER`; deregistering none is `…_DEREGISTER`.
  `VioGlobalReg` is `ERROR_VIO_REGISTER`, as after system initialization.
  The module loads as `DosLoadModule` loads a 16-bit DLL of the program's own; its entry is found by name.
- **Routing**: before a 16-bit VIO / KBD / MOU call runs, the vCPU loop's 16-bit path asks `route16`:
  if the call's bit is in its subsystem's registered mask, the router's frame is pushed (index, near pointer, the caller's DS, return to `REGISTER_RETURN` 4092 in the thunk tile) and the routine is called far.
  At `REGISTER_RETURN` the router pops its three words, restores the caller's DS and reads AX:
  -1 runs the call again at its thunk, this time with Warpine's own subsystem; another value ends the call with it (`return16`, the 16-bit return path now shared with ordinary calls).
- **The tables**:
  VIO's masks (FunctionMask1 bits 0–31, FunctionMask2 bits 0–8) and index numbers (0–40) as the `VioRegister` page lists them; KBD's mask bits 0–14 (`KbdRegister` page); the mouse's function codes 00H–14H, one mask bit each (`MouRegister` page).
- **Warpine's own (unverified):**
  the near pointer is 0 (the router has no near code); a keyboard routine is called with the VIO and mouse frame, its index the function's mask bit; the VIO / KBD / MOU calls a routine makes on its own thread go to the base subsystem (a routine that writes through `VioWrtTTY` reaches the screen); a registration belongs to the process (OS/2:
  the session; Warpine's sessions run a process at a time in a window); a module that cannot load gives its loading error, an entry not there `ERROR_PROC_NOT_FOUND`; only calls Warpine's 16-bit dispatcher has are routed (`VioPrtSc`, `VioPrtScToggle`, `KbdSetCustXt` are not); 32-bit programs' `MouRegister` keeps only recording, as they would need 16-bit DLLs in a 32-bit process.

## Consequences

- OS/2 1.x programs that install their own video, keyboard or mouse layer (screen capture, keyboard macros, mouse environments) run with it; `ne_dll_test` checks a swallowed and a passed-on `VioWrtTTY`, routines answering `VioGetCurPos`, `KbdGetStatus` and `MouGetNumButtons`, and the errors.
- Each 16-bit VIO / KBD / MOU call checks the registration table (a lock, only for calls in the routing tables).
- Routing for 32-bit programs, and `VioGlobalReg`'s system-wide subsystems, would need this revisited.

## Addendum (2026-12-02): 32-bit programs

32-bit programs get the same registration calls (`VioRegister`, `VioDeRegister`, `VioGlobalReg`, `KbdRegister`, `KbdDeRegister` in the VIO and KBD dispatchers; `MouRegister` / `MouDeRegister` after the mouse manager's check).
The routine is still 16-bit code in a 16-bit DLL, as on OS/2 2.x, where VIO, KBD and MOU are 16-bit subsystems:
the DLL loads into the 32-bit process (its code tiles marked executable and read-only under NX, ADR-0131; its initialization run on the thread's 16-bit stack).

- **Routing** (`route32`, before a 32-bit VIO / KBD / MOU call is dispatched):
  the thread's registers are kept; its Pascal arguments become a 16-bit frame — a word as its low half, a doubleword as is, a flat pointer as the 16:16 pointer of its tile (0 stays 0) — on the thread's 16-bit stack, a tile made at the thread's first routed call and kept for its life; below them the router's four values as for 16-bit callers, the caller's return address being the router's spot again.
  At `REGISTER_RETURN` the 32-bit registers come back:
  AX -1 runs Warpine's call at its API thunk, another AX ends the call with it (EAX, the return address and the arguments popped, `return32` / `pascal_pop32`).
- **Warpine's own (unverified):**
  a 16-bit stack per thread rather than a shared one; the caller's DS passed is the 32-bit flat selector; a pointer converted by its tile, so a buffer crossing a 64 KB boundary is seen in two pieces by 16-bit code (as with OS/2's own thunks); the routine's calls go to the base subsystem as for 16-bit callers.
- `samples/ne_dll_test/reg32_test` (Open Watcom, 32-bit) registers NEREG16's routines: a swallowed and a passed-on `VioWrtTTY`, `VioGetCurPos` through 16:16 pointers into its stack, `KbdGetStatus`, `MouGetNumButtons`.
