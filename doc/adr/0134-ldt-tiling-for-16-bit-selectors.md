# ADR-0134: A per-process LDT with OS/2's tiling for 16-bit selectors

- **Status:** Accepted
- **Date:** 2026-12-01
- **Sources:** EDM/2's 16-bit API pages (`DosGetHugeShift`:
  a huge block's selectors are `1 << shift` apart); Open Watcom's 16-bit OS/2 startup and C runtime (`bld/clib/startup/a/cstrto16.asm`, read in its repository), which compute LDT selectors; the Intel SDM (descriptor tables, LDTR)

## Context

A 16-bit address is a selector and an offset. OS/2 2.x and later give 16-bit code *tiled* selectors:
the 64 KB tile at linear address `a` has the selector `((a >> 16) << 3) | 7` — an LDT selector (table indicator 1) at RPL 3 — so a 16:16 pointer and a flat address convert both ways by arithmetic (`DosFlatToSel`, `DosSelToFlat`, Far16 thunks).

Warpine put its tiles in the GDT, six descriptors in: tile `i` had the selector `(6 + i) * 8`, at RPL 0.
That works for code Warpine writes, but not for code that computes selectors itself.
Open Watcom's 16-bit C runtime does, with LDT selectors, so no program built with it could start (`ne_hello` and the other NE samples are pure assembly for that reason).
The GDT also held a second set of tiles, code descriptors for the same addresses, so that 16:16 calls into 32-bit programs' 16-bit code had an executable selector.

## Decision

- **Each process has an LDT of 4096 descriptors**, one per 64 KB tile of the 256 MB of guest memory; tile `i` is LDT entry `i`, selector `(i << 3) | 7`.
  It sits where the GDT's data tiles were (`LDT_BASE`, in the supervisor-only system area below the TIB), and a GDT system descriptor (`LDT_SEL`) names it; every vCPU's LDTR loads it.
  Guest code cannot write it (ADR-0113: supervisor-only pages), and Warpine writes it only with `system_write`.
- **Tiles are 16-bit data descriptors by default** (DPL 3, read/write, limit 64 KB − 1, accessed bit set so that the processor never writes the table).
  Tiles that hold a 16-bit program's segments get that segment's descriptor instead:
  code (execute/read) for code segments, and the segment's size as limit (as the GDT tiles had). The NE thunk tile is a code tile.
- **Every 16-bit selector Warpine hands out is an LDT selector:**
  the NE segments and their fixups, the entry registers and `DosGetEnv`, the information segments (`DosGetInfoSeg`, the `LINFOSEG`), and `DosFlatToSel`.
  `DosSelToFlat` takes LDT selectors (and, for now, the GDT code tiles).
- **The GDT keeps** the fixed descriptors (0x08 flat code, 0x10 flat data, 0x18 FS, the 16-bit aliases 0x20 / 0x28), the code tiles for 32-bit programs' 16:16 code until Far16 thunks are reworked (the next step of the 16-bit plan), the ring-0 descriptors and the TSS (ADR-0113), and the LDT's descriptor.
- **On this base:** a 16-bit segment allocator (`seg16.rs`:
  `DosAllocSeg`, `DosReallocSeg`, `DosFreeSeg`, `DosAllocHuge`, `DosReallocHuge`, `DosSizeSeg`, `DosLockSeg` / `DosUnlockSeg`, with `DosGetHugeShift` = 3) hands out whole tiles of the process's memory, each descriptor limited to the segment's size; next, 16-bit shared segments in the shared arena's tiles.

## Consequences

- 16-bit selectors follow OS/2's arithmetic, so code that converts selectors itself (Open Watcom's 16-bit runtime, thunking code in programs) gets what it expects.
- One descriptor per tile: a tile is code or data, never both, as on OS/2. A 16-bit program's segments each have a tile of their own already.
- The GDT shrinks from 6153 to 2058 descriptors; the selectors of the ring-0 descriptors and the TSS move with it (they are constants, never seen by guests).
- With a real LDT, Open Watcom's Far16 thunks get further than before: their `LSS` to the stack's tile succeeds, so the stack selector must be right.
  `DosFlatToSel` / `DosSelToFlat` therefore take EAX and answer in EAX, as those thunks call them (`mov eax, esp; call DosFlatToSel`), not the stack, which they had read.
- The bypass of a Far16 call (until step 3) restores the flat segments whole from their descriptors:
  patching base and limit over the 16-bit stack tile kept its G = 0, which Intel's VM entry refuses with a 4 GB limit (AMD does not check).
  Every `set_sregs` now refuses such a segment on any CPU (`GuestSegment::granularity_consistent`).
- Selectors programs saw before change value (the GDT tile `0x30 + 8 i` becomes the LDT tile `8 i + 7`); nothing in the SDK hard-coded them.

- With the LDT and the segment allocator, Open Watcom's 16-bit C runtime runs (`ne_crt_test`, every memory model).
  It also needed the automatic data segment sized as the NE header says (heap and stack added), DGROUP resizable with `DosReallocSeg`, and the data segment registers reloaded after each 16-bit call.

Warpine's own choices (unverified): an LDT shared by the threads of a process and not by processes (each Warpine process is a host process anyway, ADR-0020); every tile present as data until something else is there; the accessed bit preset.

## Addendum (2026-12-01): Far16 calls dispatched

A 32-bit program built with Open Watcom calls a 16-bit API (an `APIENTRY16` / `_Far16` function such as `DOS16GETINFOSEG`) through its C library's thunk (`far16fun` in `clib3r.lib`, as Open Watcom's disassembler shows it):
the caller puts the function's 16:16 address in EAX; `__Far16Pascal2` / `__Far16Func2` copy the arguments, take a 16:16 view of the stack from `DosFlatToSel(ESP)` and load it with `LSS`, and jump to 16-bit code of the program (`_TEXT16`), which sets DS = ES = SS, far-calls the function, and jumps back to 32-bit code (16:32).
Until now Warpine caught the jump's fault and skipped the call, returning 0.

The call now runs:

- **16:16 fixups by target.** `lx_loader::far16_target`:
  a built-in module's 16-bit entry point (DOSCALLS, VIOCALLS, KBDCALLS, MOUCALLS, SESMGR, NLS, MSG; `ne_exec::thunk_offset_16`) is its INT 3 in the 16-bit thunk tile; an address in an executable object takes the GDT code tile over it (the 16-bit code and the return path); anything else its LDT data tile.
  A selector-only fixup (source type 0x02) writes the selector alone (it used to write a whole 16:16 pointer over the next two bytes).
- **The thunk tile in 32-bit processes.** `setup_far16_tile`:
  `NE_THUNK_BASE`'s tile gets INT 3s, an LDT code descriptor, and is executable and read-only (`protect_objects`), unless the program's objects cover it (then the old bypass still skips such calls).
- The 16-bit dispatcher needs nothing new: it reads the arguments from the 16:16 stack, returns to the far caller (the GDT code tile) and reloads the segment registers.

MOUCALLS was missing from the 16-bit modules (`thunk_offset_16`): a 16-bit program's mouse imports now reach the dispatcher too.

Tests:
`far16_targets_pick_their_selector`, `sixteen_bit_entry_points_have_thunk_offsets`; `samples/far16_test` (`DOS16GETINFOSEG`, `DOS16GETVERSION`, `DOS16GETPID`, `VIO16GETCURPOS`; since ADR-0220 also signals, VIO, KBD, MOU and `OBJ_TILE`); `bigdata_test`'s `DOS16GETINFOSEG` now runs instead of being skipped.

Warpine's own choices (unverified): the thunk tile at a fixed place in the program area, given up when the program's objects are there; GDT code tiles (over the first 128 MB) for 16-bit code in executable objects.

## Addendum (2026-12-09): code tiles for executable objects

emx's and bitwiseworks LIBCn's Far16 thunk, [`_libc_thunk1`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/lib/sys/386/thunk1.s), works differently from Open Watcom's:
it converts the address of a 16-bit stub inside its own 32-bit code object, and its stack, with `DosFlatToSel`, switches to the tiled stack and makes a far return to the stub's tiled selector, which then far-calls the 16-bit API.
That needs the LDT tile of a code address to be a code descriptor, as it is on OS/2, where each object starts on a 64 KB boundary and its tiles take its kind.
Warpine's tiles were data, so the far return faulted (and LIBCn's start-up, which sets its signal handler with the 16-bit `DosSetSigHandler`, ended there).

- **Executable objects get code tiles** (`vmem::set_code_tiles`, after the fixups): every tile an executable object starts or covers, and no data object of the module shares, is a 16-bit execute/read descriptor (DPL 3, limit 64 KB − 1).
- **A DLL's executable objects take whole tiles** (`load_dll`): allocated tile-aligned and rounded up to 64 KB, so no other block shares their tiles.
  An EXE's objects are where its linker put them; a tile its code shares with data stays data.
- **The start-up's LDT fill keeps them** (`setup_idt`, after the program and its DLLs are loaded): a present entry is one the loader wrote.
- **Freeing a module's objects** makes their whole tiles data again.
- `thunk_offset_16` matches module names in any case (LIBCN0.DLL imports its 16-bit calls from `doscalls`), so those far pointers reach the thunk tile.

Warpine's choices (unverified):
code tiles only where no data object of the module shares the tile; the GDT code tiles of the first 128 MB stay for 16:16 fixups (`far16_target`).
Still open (`doc/TODOs.md`): an exception raised in 16-bit code is dispatched to 32-bit handlers with the 16-bit CS and SS.

Tests: `executable_objects_get_code_tiles`; `ported_libcn_tools_load` (LIBCn's 17 tools run to their end, and `emxexp` lists an Open Watcom object's exports).

