# ADR-0138: 16-bit code calling 32-bit DLLs

- **Status:** Superseded by ADR-0220 (16-bit programs are not run; its 16:32 fixups and tile-aligned 16-bit objects stay)
- **Date:** 2026-12-01
- **Sources:** the LX format as Warpine reads it (`src/lx.rs`:
  entry bundles ENTRY16 / CALLGATE / ENTRY32 with their object number; object flags `OBJBIGDEF` 0x2000 and the 16:16 alias flag; fixup source types 2, 3 and 6); OS/2's tiling, `(selector >> 3) << 16` (ADR-0134); ADR-0136 (16-bit DLLs of a program's own, their initialization path).
  The test DLL is hand-written:
  no compiler in the toolchain (Open Watcom, GCC, clang) makes a 32-bit DLL with 16-bit entry points, so `samples/ne_lx_test/ne32dll.asm` (Open Watcom's `wasm`, linked by `wlink` as an LX DLL) is the oracle, built from these public format facts

## Context

On OS/2 2.x a 16-bit program calls a 32-bit DLL through 16-bit entry points the DLL itself provides:
a 16-bit object whose code switches to 32-bit (flat code and data selectors, the stack's flat address from the tiling) and back.
The loader only links the 16-bit program's imports to those entries and loads the DLL as for any program.
Warpine refused LX files as a 16-bit program's DLLs (`ERROR_BAD_EXE_FORMAT`).
The LX parser also skipped ENTRY16 and CALLGATE bundles without their object number, misreading every entry after one, and the 16:32 fixup (source type 6) always wrote selector 0x08, ring 0's flat code selector, so 16:32 pointers were unusable from ring 3 and pointed at the wrong segment for data or 16-bit targets.

Warpine generating the thunks itself (converting each call's arguments) is not possible: the loader does not know the functions' signatures.

## Decision

- **Loading** (`ne_dll16.rs`):
  a DLL a 16-bit program imports or loads with `DosLoadModule` that is not an NE file but an LX one loads as a 32-bit program's DLL does (`load_dll`, its own imports and fixups), into the 16-bit process.
  Its `_DLL_InitTerm(hmod, 0)` (and those of DLLs it brought in) runs on the loading thread as a 16-bit DLL's initialization does (ADR-0136):
  flat code and data selectors, the thread's stack used flat below SS:SP, returning near to the flat address of `DLL_INIT_RETURN`, where the 16-bit registers come back.
- **Entries**: an import of (or `DosGetProcAddr` for) an entry in one of the DLL's 16-bit objects gets its 16:16 address:
  the GDT code tile over it (as LX 16:16 fixups reach 16-bit code), or its LDT data tile for data. An entry in a 32-bit object is `ERROR_INVALID_SEGMENT_NUMBER`:
  16-bit code cannot call it.
- **The LX loader**: a 16-bit object (no `OBJBIGDEF`) of a DLL starts a 64 KB tile, so one tiled selector reaches all of it.
  A 16:32 fixup writes, for a target in a 16-bit object, its tiled selector and offset; in a 32-bit object, the ring-3 flat code selector (executable) or flat data selector, with the flat address; for an import, the flat code selector.
  ENTRY16 and CALLGATE bundles are read with their object number; their entries are exports like ENTRY32 ones.
- **`LoadedDll::object_flags`** keeps each LX object's flags for the lookup.
- **Warpine's own (unverified):**
  the initialization registers and stack (as above); a 32-bit DLL's termination is not called when a 16-bit program frees it, nor at process end; an entry in a 32-bit object refused with `ERROR_INVALID_SEGMENT_NUMBER`; CALLGATE entries are reached as ENTRY16 ones (Warpine has no call gates:
  programs run at ring 3 only).

## Consequences

- 16-bit programs can use 32-bit DLLs built with 16-bit entry points; `ne_lx_test` checks the switch both ways, argument passing (words and a 16:16 buffer made flat), a 32-bit API call from the DLL, the 32-bit initialization at start and after `DosLoadModule`, and `DosGetProcAddr` / `DosFreeModule`.
- The 16:32 fixup now gives ring-3 selectors in 32-bit programs too, and the right one for data and 16-bit targets.
- A 32-bit DLL's `_DLL_InitTerm` on a 16-bit thread uses that thread's stack, which is 16-bit sized: a DLL whose initialization needs a large stack may fault.
