# ADR-0109: WE's ABI: the System V AMD64 psABI with LP64, and the Itanium C++ ABI

- **Status:** Accepted (2026-12-10, with the addendum of that date); its first milestone runs (ADR-0179, ADR-0180 addenda; the rest in `doc/TODOs.md`, "WE (Warpine Executable), a 64-bit platform with an OS/2-style API")
- **Date:** 2026-11-21
- **Sources:**
  - *System V Application Binary Interface, AMD64 Architecture Processor Supplement* (the x86-64 psABI), maintained publicly by the x86-64 ABI group:
    calling convention, data layout, the microarchitecture levels `x86-64-v1`–`v4`, TLS, `.eh_frame` unwind tables.
  - *Itanium C++ ABI* (itanium-cxx-abi.github.io): name mangling, class and vtable layout, RTTI, exceptions (`__cxa_*`, the personality routine, two-phase unwinding), guard variables, `__cxa_atexit`.
  - IEEE 1003.1 / ISO/IEC 9945 (POSIX, the Single UNIX Specification): the LP64 programming environment (`_POSIX_V7_LP64_OFF64`).
  - The Open Group, *64-Bit Programming Models: Why LP64?*: LP64 against LLP64 and ILP64.
  - IEEE 754 / ISO/IEC 60559 (floating point); DWARF 5 (debug information and call-frame information); ISO C23 `<stdint.h>` (fixed-width types).
  - For later ports: Arm's AAPCS64, the RISC-V psABI.

## Context

WE (Warpine Executable) is the planned 64-bit format of Warpine's own platform, with an OS/2-style API; it is not, and is never called, a 64-bit OS/2.
Its programs need a binary interface that free compilers already produce:
a C-level ABI (calls, data model, structure layout), a C++ ABI on top, and rules for OS/2's own types and exceptions.

No international standard defines a C ABI. ISO C (ISO/IEC 9899) leaves the sizes, calls and layouts to each implementation; the ABIs in use are de facto standards:
- **The System V AMD64 psABI** is used by Linux, the BSDs and Solaris (macOS a close variant), and by GCC, clang, Rust and Go.
- **Microsoft's x64 convention** (LLP64) is documented, but GCC and clang support it only as a secondary target.

The Itanium C++ ABI, despite its name, is the C++ ABI of every non-Windows x86-64 system, defined on top of the psABI.
The SDK's 32-bit C++ runtime already follows it (ADR-0103, ADR-0107), and the vendored LLVM libc++ chosen for the SDK assumes it.

## Decision (proposed)

1. **C-level ABI: the System V AMD64 psABI, unchanged.**
   - Arguments in RDI, RSI, RDX, RCX, R8, R9 and XMM0–7, its struct classification, 16-byte stack alignment at calls.
   - Every free toolchain targets it with no patches.
2. **C++ ABI: the Itanium C++ ABI**, with the SDK's runtime and libc++ / libc++abi built for it.
3. **Data model: LP64** (POSIX's `_POSIX_V7_LP64_OFF64`). OS/2's types are defined from `<stdint.h>`, never from `long`:
   - `ULONG` / `LONG` stay 32-bit;
   - pointer-carrying types widen to 64-bit: `PVOID` fields, handles that hold pointers, `MPARAM` / `MRESULT`, `ULONG_PTR`-style types.

   Every structure and PM message is then laid out from these types, recorded in tables like `tests/sdk_layout`.
4. **`APIENTRY` is the psABI convention:** Warpine's thunks take System V arguments, with no special calling convention.
5. **A CPU baseline** from the psABI's microarchitecture levels (`x86-64-v2` or `x86-64-v3`), named in the WE header so the loader can refuse a program the CPU cannot run.
6. **Unwinding:** psABI `.eh_frame` and DWARF call-frame information for C and C++ alike.
7. **Floating point:** IEEE 754 (SSE2 at least), as the psABI requires.

## Still open

- **OS/2 exceptions:**
  - how OS/2-style exception handlers and `DosUnwindException` map onto `.eh_frame` unwinding;
  - whether WE keeps per-thread registration records at all;
  - traps running C++ destructors, and `longjmp`.

  The 32-bit work on `DosUnwindException` informs this.
- **The red zone:**
  - the psABI gives a function 128 bytes below RSP that interrupts must not touch;
  - Warpine runs guests at ring 0, where a hardware exception does not switch stacks and would overwrite it;
  - so: run WE guests at ring 3 (keeps the psABI unchanged), give the interrupt descriptors IST stacks, or require `-mno-red-zone` as kernels do (a deviation from the psABI).
- **The container:** WE's own LX-like format (`doc/TODOs.md`) or ELF.
  - The psABI's calling and data rules apply either way;
  - its ELF-specific parts (relocation types, TLS models, symbol versioning) need WE equivalents if the container is not ELF.
- **SOM:** its 64-bit binary interface is independent of the C++ ABI and needs its own definition.
- **Other architectures:** AAPCS64 and the RISC-V psABI are LP64 in the same spirit, so the type rules above carry over.

## Consequences

- GCC, clang and Rust build WE programs with stock 64-bit targets. Only the OS/2 type definitions, the linker and the WE format are Warpine's.
- The 32-bit SDK's C++ runtime design carries over to WE.
- Choosing LP64 and explicit OS/2 type widths up front fixes every WE structure layout before any API is written.

## Addendum (2026-12-01): the name

The format was called XE until now; it is **WE, the Warpine Executable** (file renamed from `0109-xe-abi.md`).
WE is Warpine's own 64-bit format and platform with an OS/2-style API.
Neither the documentation nor the format itself (its MZ stub says "requires Warpine") calls it a 64-bit OS/2, which avoids any claim on the OS/2 trademark.

## Addendum (2026-12-10): the open questions decided, after 64-bit Windows

WE's first milestone begins (`doc/TODOs.md`, "WE"). The container and the execution model have records of their own:
ADR-0179 (the LX layout carried to 64-bit, as PE32+ carries PE) and ADR-0180 (long mode at ring 3, memory below 4 GB first).
64-bit Windows met the same questions when it carried Win32 to 64-bit, and its public documentation serves as a precedent:
Microsoft's [*The New Data Types*](https://learn.microsoft.com/en-us/windows/win32/winprog64/the-new-data-types), [*Interprocess Communication*](https://learn.microsoft.com/en-us/windows/win32/winprog64/interprocess-communication),
[*x64 exception handling*](https://learn.microsoft.com/en-us/cpp/build/exception-handling-x64) and [*x64 calling convention*](https://learn.microsoft.com/en-us/cpp/build/x64-calling-convention).
The ABI stays the System V psABI with LP64 (above); what Windows chose is followed only where it answers an OS/2-style question.

- **The container:** neither ELF nor a new format. It is the LX layout with signature `WE` and a 64-bit extension (ADR-0179); the psABI's ELF-specific parts reach it through `lx-link`, which maps the x86-64 relocations onto LX fixups.
- **The red zone:** no deviation. Guests run at ring 3 since ADR-0113, so a trap or interrupt switches to the ring-0 stack and the 128 bytes below RSP are never touched (ADR-0180).
- **Types:** fixed-width types keep their widths, as Windows kept its `DWORD32`-style ones: `ULONG` and `LONG` 32-bit.
  - Pointer-sized integer types are added under Windows' naming pattern:
    `ULONG_PTR`, `LONG_PTR`, `INT_PTR`, `UINT_PTR`, defined from `<stdint.h>`'s `uintptr_t` / `intptr_t`.
    (Since ADR-0214, `ULONG_PTR` and `LONG_PTR` are `unsigned long` and `long` in both models, the same widths.)
  - `MPARAM` and `MRESULT` become pointer-sized: they carry pointers in PM messages (Warpine's own choice).
- **Handles:** values of 32 significant bits in every process kind, as 64-bit Windows shares handles with 32-bit programs, so LX, NE and WE programs share windows, files and semaphores (ADR-0180 point 6).
- **OS/2 exceptions: table-based.** x64 Windows replaced stack-registered handlers with function tables (`.pdata` / `.xdata`). WE likewise drops OS/2's chain of per-thread registration records (`FS:[0]`, the TIB's `pexchain`):
  - traps and C++ exceptions unwind through `.eh_frame` (ADR-0179 point 6);
  - an OS/2-style handler API (`DosSetExceptionHandler`'s role) is designed on top of it in a later record;
  - the TIB keeps `pexchain`'s place, unused (ADR-0180 point 5).
- **One calling convention:** the psABI's, for every module (ADR-0180 point 4), as x64 Windows has one default in place of x86's several.
- **Still open:** SOM's 64-bit interface; other architectures (unchanged from above).

**Warpine's own (unverified):** the `_PTR` types' names in an OS/2-style API; pointer-sized `MPARAM` / `MRESULT`; the exception chain dropped for tables.

## Addendum (2026-12-11): C++ for WE programs, and the handler chain WE kept

- **The handler chain stayed.** The addendum above meant to drop OS/2's per-thread registration records for WE.
  ADR-0180's addendum part 7 built them instead (`we_xcpt.rs`:
  16-byte records, the chain at `%fs:0`, handlers called as System V functions), so OS/2-style handlers work in WE programs as in 32-bit ones.
  This addendum records that change: WE has both, as 32-bit programs do.
  C++ exceptions unwind through `.eh_frame`; OS/2 handlers registered in the frames an exception leaves are unwound with `DosUnwindException`, as ADR-0110 does for 32-bit programs.
- **C++ for WE** is the SDK's own runtime (ADR-0103:
  `unwind.c`, `cxa_exception.cc`, `typeinfo.cc`, `new.cc`, `stdexcept.cc`), now also built as x86-64 code (`make -C sdk we`:
  `$(OS2_WE_LIBCXX)`; `$(OS2_WE_CXX) $(OS2_WE_CXXFLAGS)`, with `-fasynchronous-unwind-tables` in every WE build):
  - the unwinder's values are pointer-wide, with DWARF's x86-64 register numbers (16 the return address column), 8-byte `DW_EH_PE_absptr` and `udata8` / `sdata8`, `DW_OP_const8*`, and x86-64 versions of its context install and its entry points (`_Unwind_RaiseException`, `_Unwind_Resume`, `_Unwind_Resume_or_Rethrow`);
  - it finds the tables in the program's unwind object (ADR-0179 addendum);
  - a C++ exception thrown in an OS/2 handler unwinds the code that trapped:
    the unwinder steps from the handler's frame (its return address `XCPT_RET_TRAP`) into the context Warpine wrote at the handler's CFA (the report record, then the context record; Warpine's own, unverified, as the handler gets its arguments in registers);
  - the personality routine's LSDA values are pointer-wide.
- **libc++** stays the chosen standard library (point 2 above), not vendored yet; the SDK's runtime has no standard library, for 32-bit and WE programs alike.

Tests: `samples/cxx_test` built as `cxx_test_we.exe` (`make we`; GCC and clang, 38 checks: the 32-bit checks but the DLL's), `test_cxx_we_from_gcc_and_clang`.
Writing it found that `lx-link` aligned an init array's start symbol to 4 bytes while its 8-byte entries were 8-aligned, so clang's build read the padding as a constructor (fixed on its own).
