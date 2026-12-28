# ADR-0103: A C++ runtime for the SDK: the Itanium C++ ABI, a DWARF unwinder, and OS/2 exception handlers

- **Status:**
  Accepted; builds on ADR-0095, ADR-0096, ADR-0101; amended by ADR-0107 (exceptions across modules) and ADR-0110 (records unwound with `DosUnwindException`, exceptions thrown from OS/2 handlers unwind the trapping frames, unwind tables for every C++ function)
- **Date:** 2026-11-21
- **Sources:**
  - The Itanium C++ ABI: run-time type information (section 2.9), the exception-handling ABI (levels I and II), `__cxa_atexit`, the guard variables, `__dynamic_cast`.
  - The System V i386 ABI and the DWARF 4 standard, section 6.4 (call-frame information and its instructions), and DWARF expressions (section 2.5).
  - The Linux Standard Base core specification: `.eh_frame`, its CIE and FDE records, the augmentation strings and the `DW_EH_PE_*` pointer encodings.
  - GCC's documented LSDA layout (header, call-site table, action table, type table).
  - IBM's *Control Program Reference*: exception handler registration (`DosSetExceptionHandler` / `DosUnsetExceptionHandler`) and the chain at `fs:[0]`.

## Context

M4's second part: C++ programs from g++ and clang++. Both compilers emit code for the Itanium C++ ABI, which needs:

- a runtime: `operator new` and `delete`, `__cxa_*`, the `type_info` classes and the fundamental types' type information, `__dynamic_cast`, the personality routine;
- an unwinder reading the call-frame information the compilers emit in `.eh_frame`.

`lx-link` dropped `.eh_frame`. OS/2 has its own exception mechanism: handlers registered in records on the stack, chained from the thread's TIB at `fs:[0]`.

## Decision

1. **The runtime is the SDK's own** (`sdk/libcxx/`, built into `libos2cxx.a` with g++ or clang++), written from the ABI documents:
   - **`unwind.c`:** the base unwinder (`_Unwind_RaiseException`, `_Unwind_Resume`, `_Unwind_Resume_or_Rethrow`, `_Unwind_Backtrace`, the context accessors).
     - It finds a frame's FDE by scanning `.eh_frame` and runs the CIE's and FDE's call-frame instructions.
     - It evaluates the DWARF expressions GCC emits for frames that realign the stack (`DW_CFA_def_cfa_expression`, `DW_CFA_expression`).
     - It unwinds in two phases, as the ABI describes.
     - It installs a landing pad with the call's `DW_CFA_GNU_args_size` removed from the stack.
   - **`cxa_exception.cc`:**
     `__cxa_allocate_exception` / `__cxa_throw` / `__cxa_begin_catch` / `__cxa_end_catch` / `__cxa_rethrow` and friends; `__gxx_personality_v0`, reading the LSDA (call sites, actions, catch types, exception specifications); `std::terminate`; the guard functions (a byte for "done", a byte for "in progress"); `__cxa_pure_virtual`.
   - **`typeinfo.cc`:** `std::type_info` and the ABI's `type_info` classes.
     - Defining `__fundamental_type_info`'s destructor makes the compilers emit the fundamental types' `type_info` objects there.
     - Catch matching: the same type; a public base class by reference or by pointer, including virtual bases; qualification conversions; `void *`; `nullptr`.
     - `__dynamic_cast`: down, across and to `void *`.
   - **`new.cc`, `stdexcept.cc`:** `operator new` and `delete` (plain, array, nothrow, sized, over-aligned; the new handler; `std::bad_alloc`), and the standard exception classes.
   - **C++ headers** (`sdk/include/c++/`): `<new>`, `<exception>`, `<typeinfo>`, `<initializer_list>`, `<utility>`, `<stdexcept>`, and the `<c…>` wrappers of the C headers.
     - There is no standard template library.
2. **The C runtime's part:**
   - `__cxa_atexit` and `__cxa_finalize`: `exit()` runs the destructors of statics and the `atexit` functions newest first. A DLL's termination in `dll0.o` runs its own, by its `__dso_handle`.
   - The thread-local memory `crt0` and `dll0` allocate grows from 1 word to 3: `errno`, then the caught exceptions and the uncaught count for the C++ runtime.
   - `<stdint.h>` is the SDK's own, from the compilers' predefined types.
3. **`lx-link` keeps the unwind tables.**
   - `.eh_frame` is parsed into records.
   - A kept function's FDE keeps its LSDA (`.gcc_except_table`) and its CIE's personality routine alive under `--gc-sections`.
   - Each object's `.eh_frame` is rebuilt from the FDEs of kept functions and the CIEs they use, CIE pointers recomputed, relocations moved along.
   - The tables are placed together in the data object between `__EH_FRAME_BEGIN__` and `__EH_FRAME_END__`, followed by a zero terminator.
4. **OS/2 exception handlers.**
   - Before control moves to a landing pad, every handler registration below the landing pad's stack pointer, which lives in a frame being left, is removed with `DosUnsetExceptionHandler`.
     This is what unwinding through those frames on OS/2 would do.
   - A C++ exception does not go through OS/2's exception dispatch: handlers registered with `DosSetExceptionHandler` are not called for it.
5. **Compiling C++:**
   - `os2.mk` gives `OS2_CXX` (g++ beside gcc, clang++ beside clang) and `OS2_CXXFLAGS`: the SDK's C++ headers first, `-std=gnu++17 -fexceptions -frtti`.
   - Hosted, not freestanding: a freestanding clang++ mangles `main`.
   - Programs link `libos2cxx.a` before `libos2c.a`.

## Warpine's choices (unverified)

- **One runtime per module:** each EXE and DLL links its own copy and unwinds only its own frames. An exception must not leave the module that threw it.
  (ADR-0107 lifts this: the copies find each other's frames and share the per-thread state.)
- **API callbacks:** an exception must not cross a call into Warpine either, such as a window procedure called from `WinDispatchMsg`:
  the unwinder ends there and the program terminates. (ADR-0207 lifts this for 32-bit programs:
  the unwinder steps through `CALLBACK_RET_TRAP` into the API's caller, for the calls whose API has nothing left to finish.)
- **OS/2 exceptions do not run C++ destructors:** traps and `DosRaiseException` go through OS/2's handlers only.
- **Foreign exceptions:** an exception class not thrown by this runtime is caught only by `catch (...)`.
- **Exception specifications:** a dynamic exception specification that rejects the exception terminates the program (`__cxa_call_unexpected` does not call an unexpected handler).
- **`std::terminate`'s default** writes "terminate called: an exception was not caught" and calls `abort()` (exit code 3).
- **`__dynamic_cast`** with several candidate subobjects picks the one that contains the source subobject; it does not use the ABI's `src2dst` hint.

## Consequences

- **C++ programs from g++ and clang++ run on Warpine:**
  - static construction and destruction;
  - `new` / `delete`;
  - virtual functions, RTTI and `dynamic_cast`;
  - exceptions through frames with destructors, rethrow, `std::bad_alloc` and `std::bad_cast`;
  - static locals;
  - exceptions on several threads.

  This holds for the host compilers and the pinned ones (g++ 14.2, clang++ 19.1.7).
- **`samples/cxx_test`:** 27 checks, with g++ and clang++. These include an exception passing a frame with an OS/2 handler registration, which leaves the chain, and an uncaught exception ending the program with exit code 3.
- **C programs are unaffected:** they are compiled without unwind tables, so they have no `.eh_frame`.
- **Tests:**
  - `lx_link.rs`: `.eh_frame` pruning and placement, a malformed record;
  - `tests/integration.rs`: `test_cxx_from_gcc_and_clang`.

## Addendum 2026-12-11: a standard library, LLVM's libc++ (Proposed)

**Status:** Proposed. The SDK still has no standard template library; this records how one is to come and what blocks it.

**Context.**
C++ programs have the language runtime (this ADR) and a few headers, but no `<string>`, `<vector>`, `<map>` or `<algorithm>`, which most C++ code needs.
The maintainer decided earlier that the library is LLVM's libc++, vendored and pinned, not one of Warpine's own.

- **Licence:** libc++ is under Apache-2.0 WITH LLVM-exception, which is compatible with GPL-3.0-or-later.

Looking into it (2026-12-11) showed it is larger than a vendoring step.

**Decision (proposed).**
1. **Pinned like any third-party input.** `vendor/setup_libcxx.sh` fetches one LLVM release's libc++ sources (a dated release, checked by SHA-256) into `vendor/libcxx`; nothing is committed but the script and the pin.
2. **Configured for what the SDK has.** libc++'s own configuration (`__config_site`) turns off what the C runtime lacks. Each item comes back as its C part does:
   - localization;
   - wide characters;
   - threads (OS/2 threads through `<__thread/support>` come later);
   - the filesystem library;
   - the random device;
   - time zones.

   The header-only parts come first: containers, `<string>`, `<algorithm>`, `<memory>`, `<functional>`, `<optional>`, `<variant>`.
   Then the few compiled parts they need (`verbose_abort`, `string`'s and `memory`'s), built into `libos2cxx.a`.
   32-bit and WE builds are alike (`make -C sdk` and `make -C sdk we`).
3. **One ABI layer: this ADR's runtime.** libc++ declares `std::exception`, `std::bad_alloc`, `std::type_info` and `<new>`'s functions in its own headers, which replace `sdk/include/c++/`'s `<new>`, `<exception>` and `<typeinfo>`.
   - `typeinfo.cc`, `new.cc` and `stdexcept.cc` are to be built against libc++'s declarations.
   - `cxa_exception.cc` and `unwind.c` stay as they are, since they implement the Itanium ABI libc++ expects of its ABI library.
   - The Warpine-specific behaviour is kept: OS/2 handler registrations leaving the chain, and the per-thread block shared between modules (ADR-0107).
4. **Tested** by a `cxx_test` mode using `std::string`, `std::vector`, `std::map`, `std::unique_ptr`, `std::sort` and exceptions out of them (`std::out_of_range` from `at`), for gcc and clang, 32-bit and WE.

**What blocks it (to do first).**
- **The C library libc++'s headers include**, as the C SDK provides it:
  - `<cmath>`'s `float` and `long double` functions (`sqrtf`, `sqrtl` …): done 2026-12-11 (ADR-0100 addendum), and the rest of C99's math the same day (its addendum (3));
  - `strtof` / `strtold`, `<inttypes.h>` and a `<wchar.h>` of types and locale-free functions: done 2026-12-11 (ADR-0100's second addendum); `snprintf` was there;
  - `<cstdlib>`'s `strtof` / `strtold` and `<cinttypes>`;
  - `<cwchar>` without wide characters;
  - `<cstdio>`'s `snprintf` for `std::to_string`.
- **Which libc++ configuration** builds with an ABI library that is neither libc++abi nor libsupc++.
  libc++'s build calls this `LIBCXX_CXX_ABI` (`none`, or a "system" ABI library providing the Itanium functions).
  That is to be settled against the pinned release's sources before step 3.
- **Which LLVM release to pin:** a release at least as old as the pinned compilers (clang 19, g++ 14), so its headers build with both.

**Consequences (when done).** C++ programs get the standard containers and algorithms. Without localization and threads, `<iostream>`, `<locale>`, `<thread>` and `<mutex>` stay out until their C parts exist.

**Update 2026-12-11 (later the same day).**
- **The release is pinned:** libc++ 19.1.7 (`llvmorg-19.1.7`), the release of the pinned compilers' clang.
  `vendor/setup_libcxx.sh` fetches `libcxx-19.1.7.src.tar.xz` over HTTPS into `vendor/libcxx`, refused unless its SHA-256 matches (`b7361096…6a9052`, from the download of 2026-12-11, whose size matched GitHub's record).
  Nothing builds it yet.
- **The ABI library:** libc++ 19.1.7's build takes `LIBCXX_CXX_ABI` as one of `none`, `libcxxabi`, `system-libcxxabi`, `libcxxrt`, `libstdc++`, `libsupc++` and `vcruntime` (`CMakeLists.txt`, `cmake/Modules/HandleLibCXXABI.cmake`).
  - `none` defines `_LIBCPP_BUILDING_HAS_NO_ABI_LIBRARY`, which has libc++ define `operator new` / `delete` and the standard exception classes itself.
  - That fits this runtime, which provides the `__cxa_*` functions and `type_info` (`cxa_exception.cc`, `typeinfo.cc`): its `new.cc` and `stdexcept.cc` would give way to libc++'s.
  - To be confirmed against `src/support/runtime/` when the first build is tried. The SDK builds with its own Makefiles, not CMake, so the configuration is to be written as libc++'s `__config_site`.
- **Still to do:** the `__config_site`, building the header-only parts against the SDK, then the compiled parts, and the `cxx_test` mode.

**Update 2026-12-17 (round eight T5): built with clang.**
- **The configuration** is Warpine's own, in `sdk/libcxx/config`, written for libc++ 19.1.7 rather than generated by its CMake:
  - `__config_site`:
    ABI version 1 in `__1`; no threads, monotonic clock, file system, random device, localization, wide characters, modules or time zones; `type_info` compared by name (`_LIBCPP_TYPEINFO_COMPARISON_IMPLEMENTATION` 2), as `typeinfo.cc` compares it across modules; the serial PSTL backend; the hardening mode none;
  - `__assertion_handler`: a check a program turns on traps, so it needs nothing compiled.
  - (`_LIBCPP_DISABLE_EXTERN_TEMPLATE`, tried first, is not in libc++ 19.)
- **`LIBCXX_CXX_ABI=none` holds.** This runtime is the ABI library.
  Its exception classes are laid out as libc++ declares them (a vtable and one pointer), and their out-of-line `const char *` constructors, destructors and `what` are the ones both use;
  the members libc++ declares out of line and leaves to an ABI library, which `sdk/include/c++` defines inline (the `bad_alloc`, `bad_array_new_length`, `bad_cast` and `bad_typeid` constructors, the `std::string` ones of `logic_error` and `runtime_error`, over the `const char *` ones), are in `$(OS2_LIBSTDCXX)` (`sdk/libcxx/libcxx_abi.cc`, built with libc++'s headers).
  libc++'s headers replace `sdk/include/c++`'s for a program built with `$(OS2_STDCXXFLAGS)`; the runtime itself is still built against its own.
- **Not header-only.** libc++ 19 declares its explicit instantiations `extern` unconditionally (`_LIBCPP_DISABLE_EXTERN_TEMPLATE` no longer exists):
  `std::string`'s, `std::sort`'s for the arithmetic types, and `std::bad_function_call`'s key function.
  Four of its sources are built into `$(OS2_LIBSTDCXX)` (`make -C sdk stdcxx`):
  `string.cpp`, `algorithm.cpp`, `functional.cpp` and `hash.cpp` (the hash tables' primes), as its build does with no ABI library (`_LIBCPP_BUILDING_LIBRARY`, `_LIBCPP_BUILDING_HAS_NO_ABI_LIBRARY`).
- **The C runtime's part:** `<uchar.h>` for `mbstate_t` (libc++'s `<wchar.h>` refuses itself without wide characters, and it looks there next), and `lldiv`.
  g++ predefines `__linux__`, so libc++ looked for glibc's `<features.h>`: `$(OS2_STDCXXFLAGS)` undefines the host's OS macros.
- **The test** is `samples/libcxx_test` (15 checks: containers, strings, algorithms, smart pointers, `optional`, `variant`, `function`, and libc++'s exceptions caught). CI's watcom entry fetches the release, so it runs there.
- **Open:**
  - g++: `<cstdio>` names `fscanf`, `vfscanf`, `freopen`, `tmpfile` and `tmpnam`, which the C runtime lacks.
    clang lets them pass (`using_if_exists`), g++ does not; `setbuf`, `perror` and `fgetpos` / `fsetpos` were added.
    Also g++ 16 rejects libc++ 19's use of `__decay` in a signature: g++ 14, the pinned compiler, is the one to try.
  - `std::exception_ptr` (`current_exception`, `rethrow_exception`:
    libc++ needs them of the ABI library, which has no `__cxa_*` for them yet); the rest of the compiled library; WE programs; `sdk/include/c++` giving way to libc++ for every program.

**Update 2026-12-17 (round nine T3): g++ and `std::exception_ptr`.**
- **g++ 14 builds libc++.** The C runtime gained what libc++'s C headers name and g++ refuses to find missing (clang's `using_if_exists` let them pass):
  - `<stdio.h>`: `fscanf`, `vfscanf`, `scanf`, `vscanf`, `freopen`, `tmpfile`, `tmpnam`;
  - `<stdlib.h>`: `system`, `quick_exit`, `at_quick_exit`, `mblen`, `atoll`, `aligned_alloc`;
  - `<string.h>`: `strcoll`, `strxfrm`;
  - `<time.h>`: `struct timespec`, `timespec_get`, `asctime`, `ctime`.

  g++ 16 still refuses libc++ 19's headers (a built-in trait in a function signature, `__to_address`).
  `sdk/os2.mk`'s `OS2_LIBCXX_REFUSED` names that, and `make -C sdk stdcxx` and `samples/libcxx_test` skip with it.
  The pinned compilers and CI's image have g++ 14, so `libcxx_from_gcc` runs there.
- **`std::exception_ptr` over the runtime.** `__cxa_exception` gains two words in front:
  `referenceCount` and `primaryException`, set only in dependent exceptions.
  The thrown object stays aligned, as the header's size is still a multiple of the target's largest alignment, at both widths.
  - `__cxa_throw` holds one reference. `__cxa_increment_exception_refcount` adds one.
    `__cxa_current_primary_exception` adds one for the exception being handled (none for a foreign one).
    `__cxa_init_primary_exception` makes an object `make_exception_ptr` can hold without a throw.
  - Every reference dropped goes through the unwind header's cleanup:
    `__cxa_end_catch`, `__cxa_decrement_exception_refcount` and a foreign runtime's `_Unwind_DeleteException`.
    The object is destroyed with the last reference, by the module that allocated it, as ADR-0107 requires.
  - `__cxa_rethrow_primary_exception` throws a **dependent exception**, as the Itanium ABI describes one.
    It is a header of its own (class `WRPNC++\1`) naming the primary object, with its own unwind state, so one object may be in flight more than once (rethrown inside its own handler, or from two threads).
    The personality routine and `__cxa_begin_catch` match and hand over the primary object; its cleanup frees the header and drops the primary's reference.
  - libc++ keeps `exception_ptr`'s and `nested_exception`'s out-of-line members in its own library.
    With no ABI library they are left out, so `libcxx_abi.cc` defines them over these calls:
    the copy, assignment and destructor, `__from_native_exception_pointer`, `current_exception`, `rethrow_exception`, and `nested_exception`'s constructor, destructor and `rethrow_nested`.
- **Tests.** `libcxx_test` (27 checks, clang and g++) covers:
  - an `exception_ptr` keeping its object past the handler, rethrown twice, copied, and destroyed with the last copy;
  - a rethrow inside its own handler;
  - `make_exception_ptr`;
  - `throw_with_nested` and `rethrow_if_nested`;
  - `<cstdio>`'s `tmpfile` and `fscanf`.

  `c_sdk_test` checks the C calls (112 checks).
- **Modules are rebuilt together.**
  The header's layout changed while its class stayed `WRPNC++\0`, so a module built before this change and one built after it would misread each other's exceptions.
  The SDK's DLLs (`WPSCLS.DLL`, `SOMIR.DLL`) are built with the programs that use them; a C++ DLL built by an older SDK is to be rebuilt (code review 2026-12-17).
- **Warpine's own choices** (unverified): the layout of the two new words and the dependent class's value; `aligned_alloc` refusing alignments above 16; `system` through `COMSPEC`; `mblen` with one byte a character.
- **Still open:** the rest of the compiled library (`<iostream>` needs localization, `<thread>` threads); WE programs; `sdk/include/c++` giving way to libc++ for every program.

**Update 2026-12-18 (round nine follow-ups): WE programs.** libc++ builds as x86-64 code over the WE C and C++ runtimes, with the same `__config_site` and compilers (clang, g++ 14; g++ 16 refused alike):
- `sdk/os2.mk`'s `$(OS2_WE_STDCXXFLAGS)` are `$(OS2_STDCXXFLAGS)` for WE (`-m64 -mcmodel=small`, the 64-bit compiler headers), and `$(OS2_WE_LIBSTDCXX)` (`make -C sdk we-stdcxx`) holds the same compiled sources, linked before `$(OS2_WE_LIBCXX)` and `$(OS2_WE_LIBC)`.
- Nothing in the configuration depends on the width: LP64's sizes come from the compiler, and the runtime's `__cxa_exception` header was already laid out for both (update of round nine T3).
- `samples/libcxx_test`'s `make we` builds `libcxx_test_we.exe`; `libcxx_from_clang` and `libcxx_from_gcc` run it after the 32-bit build (27 checks each).

Still open: the rest of the compiled library; `sdk/include/c++` giving way to libc++ for every program.

