# ADR-0219: Loading modules from any thread

- **Status:** Accepted (2026-12-22)
- **Date:** 2026-12-22
- **Deciders:** the maintainer (the plan of rounds 47 to 58; that a free unloads imports too), with Claude.
- **Relates to:** ADR-0026 (call chains), ADR-0059 and ADR-0063 (`_DLL_InitTerm`), ADR-0136 and ADR-0138 (16-bit programs' DLLs), ADR-0198 (WE DLLs), ADR-0207 (exceptions through calls), ADR-0112 (fuzzing)
- **Sources:** *Control Program Programming Reference* (`DosLoadModule`, `DosFreeModule`: a module's reference count, `ERROR_INIT_ROUTINE_FAILED`). What it does not say is Warpine's own choice, listed in `doc/unverified.md`.

## Context

`DosLoadModule`, `WinLoadLibrary` and `SOMLoadModule` read a DLL and the DLLs it imports, then call each one's `_DLL_InitTerm(hmod, 0)` in the program. Three things were wrong:

- **Threads.** The initializations still to run were one list for the process, and loads were not serialized. A thread could take another's, so the other got its handle before the DLL was ready. Two threads loading one new DLL could load it twice.
- **Failed loads.** A DLL that failed after its imports were loaded left them behind. A DLL whose `_DLL_InitTerm` returned FALSE stayed loaded itself, so loading it again succeeded, uninitialized.
- **Imports were not counted.** A DLL the program freed was unloaded even while another loaded DLL imported it. One loaded as an import was never unloaded.

## Decision

1. **A module counts its uses:** one for each load by the program, one for each loaded module that imports it. It goes with the last one, and then the modules it imports lose a use each.
2. **A free unloads imports too,** once nothing else uses them, and calls their `_DLL_InitTerm(hmod, 1)`: the freed module's first, then those of the modules it imports. All objects are freed after the last call. The program's own imports stay as long as it runs.
3. **A failed load leaves nothing.** It gives back the use it counted, and so all it loaded. The first `_DLL_InitTerm` that returns FALSE ends the calls. Modules initialized before it are terminated; it and those not reached are not. A SOM class file with neither entry point is refused before any of its code runs.
4. **One path.** Every initialization and termination is a step of a call chain (`loader/module_load.rs`), at both widths. The separate frame 32-bit programs had for a single call is gone.
5. **A load an exception leaves** (ADR-0207) is a failed one, but its objects stay in memory until the process ends, as the unwinder may be running in them. No later load finds the module.

## Consequences

- A program that loads and frees plug-ins again and again keeps nothing behind.
- **A program that uses an imported DLL's code after freeing the DLL that imported it,** without having loaded it itself, worked before and may now fault. It has to load what it uses.
- A DLL initialized earlier whose other uses all end while a load that imports it fails goes without its termination call: no call can be made there.
- 16-bit DLLs (ADR-0136) keep their own rules: a free does not unload what they import, and a failed initialization is logged only.
