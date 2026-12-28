# ADR-0198: WE DLLs

- **Status:** Accepted (implemented 2026-12-13)
- **Date:** 2026-12-13
- **Deciders:** the maintainer, with Claude.
- **Extends:** ADR-0179 (the WE format), ADR-0180 (WE programs in long mode), ADR-0101 (the SDK's DLLs), ADR-0189 (SOM in WE programs)
- **Sources:**
  IBM's *Control Program Reference* (`DosLoadModule`, `DosQueryProcAddr`, `DosFreeModule`, `ERROR_BAD_EXE_FORMAT`;
  a DLL's initialization and termination routine taking the module handle and a flag, 0 at initialization and 1 at termination, and returning 1 on success); the System V AMD64 psABI (the argument registers);
  IBM's *SOM Programming Reference* (`SOMLoadModule`, `SOMDeleteModule`, `SOMInitModule`); own design otherwise.

## Context

WE programs ran alone: no WE DLL existed, so they imported only Warpine's built-in modules.
`DosLoadModule`, `DosQueryProcAddr` and `DosQueryProcType` were left out of the calls they may make, as "calls that load or reach 32-bit DLLs" (`gen_api`'s `LX_MODULE_CALLS`).
A SOM class library could only be linked into a WE program statically (`$(OS2_WE_LIBWPS)` …); `SOMLoadModule` found no WE DLL (`doc/TODOs.md`, "SOM in WE programs past ADR-0189").

The WE format already had what a DLL needs: it is LX's layout, with its entry table, names tables, import modules and fixups; only the 8-byte fixup, the extension header and the signature are its own.

## Decision

1. **`lx-link --we --dll` links a WE DLL:**
   x86-64 objects into the WE layout with LX's DLL tables (the library flag, `_DLL_InitTerm` as the entry point, the exports in the resident names and the entry table, `--initinstance` / `--terminstance`); no stack object, so its extension's stack reserve and commit are 0.
   Its unwind tables stay in its data object (`unwind_object` 0), as a 32-bit DLL's do: an object of their own is the program's (ADR-0179 decision 6).
   A `.dll` input is read as an LX or a WE DLL (`dll_reader::DllInput::we`); its exports become imports of a module of the same width only:
   a WE module linked with an LX DLL, or an LX module with a WE DLL, is refused.
2. **The loader loads a DLL of the process's width only.**
   A DLL is parsed as either (`LxFile::parse_any`); a WE process loads WE DLLs, a 32-bit or 16-bit process LX DLLs, and a DLL of the other width fails with `ERROR_BAD_EXE_FORMAT` (`DllLoadError`'s code, which `DosLoadModule` returns; other failures stay `ERROR_MOD_NOT_FOUND`).
   Otherwise a WE DLL loads as a 32-bit one does (`load_dll_impl`):
   its objects from the allocator (below 4 GB, as WE code needs with `-mcmodel=small`), its pages, the DLLs it imports first (WE DLLs between them), its fixups (8-byte ones included, `lx_fixup.rs`), its exports by ordinal and name, its resources, the same search order (beside the program, `LIBPATH`, a package's DLLs).
3. **Its `_DLL_InitTerm` is called System V:**
   the module handle in RDI, the flag in RSI (0 at initialization, 1 at termination), its result in EAX, as one step of a call chain, which `vcpu.rs` builds as a WE frame (`Loader::we_init_term_chain`, from the `ApiResult::CallGuest` a 32-bit caller gets as a 32-bit frame).
   At the program's start the WE DLLs it imports initialize before its entry point, after the DLLs they import:
   thread 1 starts in `WARPINE.6` (`WrpStartProcess`), which runs them and returns to the entry point with its entry registers (RDI to RCX) put back; one that fails ends the program with `ERROR_INIT_ROUTINE_FAILED`.
   `DosLoadModule` runs the routines of the module and of those loaded with it, the handle written when every one returned 1.
   `DosFreeModule` of the last reference calls the routine with 1, then frees the module's objects (`ChainThen::FreeModule`), as for 32-bit DLLs; as there, the routine is not called at the process's end.
4. **WE programs may call `DosLoadModule`, `DosQueryProcAddr` and `DosQueryProcType`** (the generated `WE_CALLS`; `LX_MODULE_CALLS` removed).
   `DosQueryProcAddr`'s `PFN *` is an 8-byte place whose upper half Warpine clears (`pointer_outs`; a pointer to a code pointer is now classed with pointers to data pointers, `POINTER_OUT_CALLS` lists the call).
5. **The SDK:** `$(OS2_WE_DLL0)`, `dll0.c` built as x86-64 code by `make -C sdk we`:
   the same routine as `$(OS2_DLL0)` (errno, constructors, `__dll_initialize`; at termination `__dll_terminate`, the C++ statics' destructors, the fini arrays).
   `ERROR_BAD_EXE_FORMAT` (193) is declared in `os2/errors.h`.
6. **SOM:** `SOMLoadModule` from a WE program finds a WE class library through the same search, runs its `_DLL_InitTerm` and calls its `SOMInitModule` (or `<className>NewClass`) System V; `SOMDeleteModule` frees it through `DosFreeModule`.

## Consequences

- WE programs are split into modules as 32-bit ones are: load-time imports, `DosLoadModule`, DLLs importing DLLs, class libraries for `SOMLoadModule`.
- A 32-bit program cannot load a WE DLL, nor a WE program a 32-bit one: no mixed widths in one process (as ADR-0180 keeps them).
- **Left:** a SOM class built by `somidl` and registered from a WE DLL's `SOMInitModule` (only the load path is tested:
  a `SOMInitModule` recording its arguments); the Workplace Shell's and the Interface Repository's classes as WE DLLs (`WPSCLS.DLL`, `SOMIR.DLL` stay 32-bit); termination routines at the process's end (not called for 32-bit DLLs either).
- **Warpine's own (unverified):**
  the System V registers of the routine (RDI, RSI), the WE DLL's layout (no stack, unwind tables in its data), `ERROR_BAD_EXE_FORMAT` for a DLL of the other width, and the refusal at link time (`doc/unverified.md`).
- **Tests:**
  `lx_link`'s `a_we_dll_links_and_is_imported_by_we_programs_only`; `lx.rs`'s `a_we_file_is_read_only_as_one` (`parse_any`); `lx_loader`'s `a_dll_of_the_other_width_is_refused`; `we_exec`'s `a_we_dlls_init_term_runs_as_a_chain`; `gen_api`'s `test_we_calls_are_current`; `samples/we_dll_test` (GCC and clang), `test_we_dlls_from_gcc_and_clang`.

## Addendum 2026-12-16: PMWIN's module calls, C++ and GDB (round seven W4)

The three items this record left for WE DLLs needed no new code, only the tests that show them:

1. **`WinLoadLibrary` / `WinLoadProcedure` / `WinDeleteLibrary`** from a WE program are PMWIN's wrappers over `DosLoadModule` / `DosQueryProcAddr` / `DosFreeModule` (`pm_winutil.rs`), already in the generated `WE_CALLS`; their `_DLL_InitTerm` chains are built as WE frames like `DosLoadModule`'s (decision 3).
   `WinLoadProcedure`'s `PFNWP` result is zero-extended (`WeResult::Plain`), which holds as a WE DLL's code is below 4 GB (decision 2).
   `samples/we_dll_test` checks them on `WE_DYN.DLL` (21 checks), its termination line printed again before `WinDeleteLibrary` returns.
2. **C++ across a WE DLL:**
   each module links its own copy of the SDK's C++ runtime, whose constructor registers the module's `.eh_frame` records at `__EH_FRAME_BEGIN__` (`WrpRegisterUnwindTables`, ADR-0107); a WE DLL's sit in its data object (decision 1), and the unwinder finds another module's through `WrpQueryUnwindTables` by code address, as for 32-bit modules.
   `samples/cxx_test`'s `make we` now builds `CXXWE.DLL` from `cxxdll.cc` and the WE program runs the DLL's 9 checks too (47, as the 32-bit program).
3. **`--gdb`:**
   `lx-link --we --dll` writes the ELF64 companion of `-g` objects as for a program, and the stub's library list (`qXfer:libraries:read`, generic over the mode) names it with the DLL's object addresses; `gdb_debugs_a_we_dll` stops in a WE DLL's function by name with a 64-bit argument and finishes it.

Tests: `test_we_dlls_from_gcc_and_clang` (21 checks), `test_cxx_we_from_gcc_and_clang` (47/47), `gdb_debugs_a_we_dll`.
