# ADR-0136: 16-bit DLLs of a program's own

- **Status:** Superseded by ADR-0220 (16-bit DLLs are not loaded)
- **Date:** 2026-12-01
- **Sources:**
  the NE format as Warpine already reads it (`src/ne/`, ADR-0134 for the tiles); Open Watcom's 16-bit `bsedos.h` (`DosLoadModule`, `DosGetProcAddr`, `DosFreeModule`); Open Watcom's 16-bit OS/2 DLL startup, `bld/clib/startup/a/cstrto16.asm` (<https://github.com/open-watcom/open-watcom-v2/blob/master/bld/clib/startup/a/cstrto16.asm>:
  `__DLLstart_` shares the program's start, reading AX and BX) and `bld/clib/startup/c/maino16.c`; the test oracle `samples/ne_dll_test`, built by Open Watcom's `wcc` / `wlink` (`system os2_dll`).
  No public page describing the registers OS/2 1.x hands a DLL's initialization routine was at hand: those are marked unverified

## Context

16-bit programs could load only the built-in modules (ADR-0134, `ne_mod16.rs`). Most OS/2 1.x applications ship DLLs of their own:
their imports from them pointed at nothing, and `DosLoadModule` of one failed with `ERROR_FILE_NOT_FOUND`. An NE DLL is an NE file with the library flag:
segments, relocations, an entry table, resident and non-resident names, and an initialization routine at the header's CS:IP.

## Decision

- **Loading** (`src/loader/ne_dll16.rs`): a DLL is found as 32-bit DLLs are (`find_dll_path`:
  `BEGINLIBPATH`, the program's directory, `LIBPATH`, `ENDLIBPATH`; plain names only).
  Each segment gets a 64 KB tile of its own from the allocator (`alloc_tile_aligned`), zeroed, its LDT descriptor code or data, limited to the segment (with the automatic data segment's heap); data segments are recorded as segments, so `DosReallocSeg` works on a DLL's DGROUP too.
  A DLL that is not NE, or not a library, is `ERROR_BAD_EXE_FORMAT`.
- **Relocations** are applied by the program's code (`apply_ne_fixups`, now for any module's segment tiles):
  imports from built-in modules go to their 16-bit thunks, by ordinal or name (`ne_names16.rs`); imports from a DLL of the program's own load that DLL first and point straight at its entry (no thunk).
  A DLL is registered before its relocations, so DLLs importing each other resolve.
  An entry the DLL lacks is `ERROR_INVALID_ORDINAL` (by ordinal) or `ERROR_PROC_NOT_FOUND` (by name); a program whose imports cannot load does not start.
- **Registration**:
  the DLL manager holds the module (handle, name, OS/2 path, reference count, segments), so `DosGetModHandle`, `DosGetModName` and the load count work as for 32-bit DLLs; `Ne16Modules` holds its entries (ordinal → selector:offset) and names.
  `DosGetProcAddr` takes an ordinal, `"#n"` or a name. `DosFreeModule` at the last use frees the segments and resets their descriptors.
  Resources in a DLL are registered under its handle.
- **Initialization**:
  the routine runs on the thread that loaded the DLL — at program start before the entry point, in load order (a DLL after those it imports); after `DosLoadModule`, before the call returns.
  It is called far with its return address at `DLL_INIT_RETURN` (4093) in the thunk tile, beside the signal and exit-list return spots; the thread's registers are kept on the host (per thread) and come back when the last routine returns.
- **Warpine's own (unverified):**
  the registers at initialization — DI the module handle, DS and ES the automatic data segment, CX the local heap size, AX and BX the environment selector and command-line offset as at program start (Open Watcom's startup reads them), SS:SP the loading thread's stack;
  an initialization returning AX = 0 is logged, and the DLL stays loaded;
  each process has its own copy of every DLL (Warpine's processes are host processes, ADR-0020), so a DLL's data is never shared between processes, even with `SINGLEDATA`; freeing a DLL does not free the DLLs it imported;
  there is no termination call (OS/2 1.x DLLs use `DosExitList`).

## Consequences

- 16-bit applications with their own DLLs start; `ne_dll_test` checks an imported DLL on Open Watcom's runtime and a loaded one with its own initialization routine.
- A 16-bit DLL loaded into a 32-bit program, and 32-bit DLLs loaded by a 16-bit program, are not covered: 16-bit code calling 32-bit DLLs needs its own design.
- A DLL's code tiles come from the allocator's range like any memory: a 16-bit process's address space (4096 tiles) bounds how many segments load.
- Shared DLL data between processes would need the shared arena (ADR-0049) and is left out until a program needs it.
