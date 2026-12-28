# ADR-0135: The logical video buffer

- **Status:** Accepted
- **Date:** 2026-12-01
- **Sources:** Open Watcom's `bsesub.h` (16-bit `h/os21x` and 32-bit `h/os2`:
  `VioGetBuf(PULONG, PUSHORT, HVIO)`, `VioShowBuf(USHORT, USHORT, HVIO)`, `VioGetPhysBuf(PVIOPHYSBUF, USHORT)`, `VIOPHYSBUF`) and `bseerr.h` (`ERROR_VIO_EXTENDED_SG` 494); ADR-0134 (LDT tiles).
  No public reference page was at hand for these calls:
  the behaviour beyond the prototypes is Warpine's reading of their names and arguments, and marked unverified

## Context

`VioGetBuf` and `VioShowBuf` were stubs that returned success without a buffer.
OS/2 1.x full-screen programs (and many 32-bit text-mode ones) draw by writing cells straight into the logical video buffer (LVB) and then showing the changed part, so with the stubs they drew nothing, or wrote through a null pointer.
The buffer's address is a 16:16 pointer in both 16-bit and 32-bit programs, which needs a selector of its own: the per-process LDT of ADR-0134 provides one.

How the LVB follows other output (`VioWrtTTY`, `DosWrite` to the screen) while a program also writes it directly is not described in the public material.

## Decision

- **`VioGetBuf`** gives the process one buffer for its life:
  a 64 KB tile of its own memory (`MemoryManager::alloc_tile_aligned`), its LDT tile a data segment limited to the buffer's length (two bytes a cell:
  character, attribute; 4000 at 80 × 25, at most one tile). The first call allocates it; each call writes `selector:0` and the length.
- **The buffer follows the screen** (Warpine's own, unverified): the console keeps the cells the buffer last got from the screen (`Lvb::seen`).
  After each VIO call, and before `VioShowBuf`, the cells whose screen content differs from that copy are written into the buffer; a new screen size rewrites it and sets the tile's limit.
  A program's own writes to cells the screen did not change stay until it shows them. Output by other means (`DosWrite`) reaches the buffer at the next VIO call.
- **`VioShowBuf(off, cb)`** shows the whole cells of bytes `off..off + cb` through the console's cell writer (so the SDL renderer and the terminal both show them) and records them as seen.
  Before `VioGetBuf`, or with an offset past the buffer:
  `ERROR_VIO_INVALID_PARMS`; a length past the end is cut there; an odd offset starts at its cell (unverified).
- **`VioGetPhysBuf`** is refused with `ERROR_VIO_EXTENDED_SG`: Warpine's screens are windows or terminals, never a full-screen session's video memory (unverified that OS/2 answers a windowed session so).
- The code is `src/loader/vio_lvb.rs`; 16-bit programs reach it through the widened VIO calls (`ne_sub16.rs`), 32-bit ones directly.

## Consequences

- 16-bit programs use the buffer as a far pointer; 32-bit ones convert it with the tiling formula (`DosSelToFlat`).
- Each VIO call compares the screen with the copy: a pass over the cells (2000 at 80 × 25), only when a buffer exists.
- The buffer is never freed before the process ends; one per process, not per VIO handle (Warpine has one screen per process).
- Showing a full-screen session's video memory, or several sessions, would need this revisited.

## Addendum (2026-12-01): the full-screen protocol

`VioSavRedrawWait` / `VioSavRedrawUndo` and `VioModeWait` / `VioModeUndo` (`vio_fullscreen.rs`; Open Watcom's `bsesub.h` and `bseerr.h` for the prototypes, flags and errors):
a full-screen program gives a thread to each wait and loops on it.

- **No notification ever comes**: Warpine's screens are never switched away and keep their mode across pop-ups, so a wait blocks until it is undone or the process ends (Warpine's own reading; unverified).
- **One owner per function** in a process: the first waiting thread; another thread's wait meanwhile is `ERROR_VIO_FUNCTION_OWNED` (unverified).
- **An undo** from any thread ends the wait:
  the waiting call returns `ERROR_VIO_RETURN` (`UNDOK_ERRORCODE`), or its thread is flagged as by `DosKillThread` and ends at the call's return (`UNDOK_TERMINATE`); the caller takes the function over (`UNDOI_GETOWNER`) or releases it (`UNDOI_RELEASEOWNER`).
  With no owner: `ERROR_VIO_NO_SAVE_RESTORE_THD` / `ERROR_VIO_NO_MODE_THREAD` (unverified).
- The waits block on a condition variable paired with the console's lock and look at the process's exit and the thread's kill flags every 50 ms, as the other blocking console reads do.
