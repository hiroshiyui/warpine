# ADR-0180: WE's execution and memory: long mode at ring 3, memory below 4 GB first, System V calls into Warpine

- **Status:** Accepted (2026-12-10); implemented for the first milestone (addendum 2026-12-10; the rest in `doc/TODOs.md`, "WE")
- **Date:** 2026-12-10
- **Amends:** ADR-0109 (where WE's programs run, the red zone), ADR-0113 (rings: a 64-bit variant), ADR-0131 (paging: a fourth level)
- **Sources:**
  - Intel's and AMD's architecture manuals (*Intel 64 and IA-32 Architectures Software Developer's Manual*, Vol. 3A: long mode, 4-level paging, 64-bit descriptors, the 64-bit TSS, IDT gates).
  - The *System V AMD64 psABI* (ADR-0109): argument registers, the return register, the red zone, the rule that a 32-bit argument's register has undefined upper bits.
  - Microsoft's [*Interprocess Communication*](https://learn.microsoft.com/en-us/windows/win32/winprog64/interprocess-communication) (64-bit Windows):
    "When sharing a handle between 32-bit and 64-bit applications, only the lower 32 bits are significant" (window handles among its examples).
    This is a precedent for WE's handles; Warpine's design is its own.
  - Microsoft's [*x64 calling convention*](https://learn.microsoft.com/en-us/cpp/build/x64-calling-convention): x64 has one default calling convention in place of x86's several, a precedent for WE's single convention.

## Context

WE programs are 64-bit (ADR-0109, ADR-0179). Warpine runs every guest under KVM at ring 3 with its own page tables (ADR-0113, ADR-0131), and that isolation is not negotiable for WE. The host side assumes 32-bit guests throughout:

- guest addresses are `u32` in `guest_mem` and its 3439 call sites;
- the API arguments come from the stack;
- structure layouts are fixed offsets.

A 64-bit guest whose memory stays below 4 GB keeps nearly all of that unchanged.

## Decision

1. **Long mode at ring 3.**
   - **The vCPU:** EFER.LME (and NXE, as 32-bit's ADR-0131), CR4.PAE, CR0.PG and WP, set by a 64-bit counterpart of `setup_vcpu_segments_32bit`.
   - **Descriptors:** 64-bit code and data descriptors at DPL 3 beside the 32-bit ones; a 64-bit TSS (RSP0 for the ring-0 stack, as ADR-0113's TSS gives ESP0).
   - **The IDT:** 16-byte gates and 64-bit stubs.
   - **Registers:** the vCPU's register set gains r8–r15, and CPUID reports long mode.
   - **The red zone (128 bytes below RSP):** safe without any change to the psABI. A trap or interrupt at ring 3 switches to the ring-0 stack, so ADR-0109's question is settled.
2. **Paging: a fourth level above today's.**
   - Each thread gets a PML4 whose first entry points to a page directory pointer table. Its first four entries are the thread's present PAE ones, with the user, write and NX bits long mode requires; the rest is not present.
   - The identity map, the thread-local page, supervisor-only system areas and no-execute data stay exactly as ADR-0088 / 0114 / 0131 make them.
3. **Memory below 4 GB first.**
   - A WE process's memory lies in the same 256 MB guest window as a 32-bit one (`GUEST_MEM_SIZE`), so host code keeps its `u32` guest addresses.
   - A pointer argument or field whose upper 32 bits are not zero is refused with `ERROR_INVALID_PARAMETER`, never truncated.
   - A 64-bit space beyond 4 GB is a later decision of its own.
4. **Calls into Warpine: the same thunks, System V arguments.**
   - A WE program calls the INT 3 thunks at `MAGIC_API_BASE` + ordinal like a 32-bit one; the process's kind decides how arguments are read.
   - The arguments are in RDI, RSI, RDX, RCX, R8 and R9, then on the stack above the 8-byte return address; the result is in RAX.
   - The return pops the 8-byte return address. The callee-saved registers are the guest's; Warpine does not touch them.
   - **One convention for every module:** VIO, KBD, MOU and MSG lose their Pascal order in WE.
   - **Argument widths:** under the psABI a 32-bit argument's register has undefined upper bits, so each WE entry point knows which of its arguments are pointers:
     those are checked whole (point 3), the others truncated to 32 bits.
     This comes from the SDK headers through `gen_api`, as the 16-bit calls' argument sizes do (`ne_api_arg_bytes`).
   - The registry's handlers see the same argument array as for 32-bit callers, so each 32-bit API serves WE without change wherever its structures do not differ.
5. **Thread and process information.**
   - The TIB is reached by the FS base, as in 32-bit.
   - The structures are laid out by the psABI's rules from their OS/2 members: pointers 8 bytes, `ULONG` 4, natural alignment. That gives:

     | Structure | Members (byte offset) | Size |
     |---|---|---|
     | TIB | `pexchain` 0x00, `pstack` 0x08, `pstacklimit` 0x10, `ptib2` 0x18, `version` 0x20, `ordinal` 0x24 | 0x28 |
     | TIB2 | unchanged | 16 |
     | PIB | `pid` 0x00, `ppid` 0x04, `hmte` 0x08, `pchcmd` 0x10, `pchenv` 0x18, `status` 0x20, `type` 0x24 | 0x28 |

   - Each structure WE shares gets such a table, written through named offsets. `tests/sdk_layout` checks the SDK's against them.
6. **Handles keep 32 significant bits,** as 64-bit Windows keeps its handles for 32-bit programs. `HWND`, `HFILE`, `HMQ` and the rest hold the same values in LX, NE and WE processes, so they send to each other's windows and share files.
7. **Processes side by side.** LX, NE and WE processes run in one session, as 64-bit Windows runs 32-bit programs beside 64-bit ones; `DosExecPgm` and `WinStartApp` start any of them, each in its own host process (ADR-0020).

## Consequences

- `guest_mem` and most host code are unchanged for WE. The changes are:
  - the vCPU setup, the paging builder, the descriptors and the IDT stubs;
  - the argument reading, at one place for the registry;
  - the 64-bit structure layouts.
- PM, VIO and KBD read the stack directly at 842 places. They must read through the argument array before they serve WE (a later step).
- WE's memory is the 32-bit one's size until the beyond-4 GB step: a WE program gains 64-bit integers and registers, not more memory, at first.
- Debugging a WE program needs the GDB stub's x86-64 description (later).

**Warpine's own (unverified):**
- the same thunks for WE;
- pointer arguments told from the SDK headers;
- the refusal of pointers above 4 GB;
- the 64-bit TIB and PIB layouts;
- handles of 32 significant bits;
- the paging's fourth level built over the PAE tables.

## Addendum (2026-12-10): the first milestone built

`src/loader/we_exec.rs`, `paging.rs`'s `long_mode_tables` / `alloc_paging_block_we`, and `main.rs` running a WE program through `run_lx`.
A WE console program now runs: GCC's `-m64` output prints through `DosWrite` and ends through `DosExit`. What the build settled, and what is still interim:

- **Where the PML4 lives:**
  a WE thread's CR3 is its slot's page in the PDPT area, as for a 32-bit thread, so `block_of_cr3` holds; that page is its PML4, and the PDPT goes into the page of slot + `WE_SLOTS` (2048).
  So a WE process may have at most 2048 threads. Only thread 1 exists yet; `DosCreateThread` for WE must keep to it.
- **CPUID** reports long mode (EDX bit 29 of `0x80000001`) to every process: KVM accepts EFER.LME only then. It is true of the processor, and a 32-bit program that asks learns no more than OS/2 on the same machine would tell it.
- **Entry:** RSP 16-byte aligned less the 8-byte return address, which is the exit trap (a return ends the program).
  RDI, RSI, RDX and RCX hold what a 32-bit program finds on its stack: the module handle, 0, the environment, the command line.
- **The calls WE programs may make** are a table by registry name (`WE_CALLS`): `DosWrite` and `DosExit` so far, each with its pointer arguments.
  It is written by hand until `gen_api` derives it from the SDK headers.
  Another call returns `ERROR_INVALID_FUNCTION`, and a pointer at or above 4 GB returns `ERROR_INVALID_PARAMETER`.
- **No 64-bit descriptors, TSS or IDT yet:** CS's hidden state is 64-bit with the 32-bit code selector, as nothing reloads it.
  A fault meets the 32-bit IDT, which long mode cannot use, so it ends as a triple fault: a crash report and `TC_TRAP`, as any trap ends.
  (Superseded by the addendum "exceptions reach Warpine".)
- **Not yet:**
  the 64-bit TIB and PIB (FS still points at the 32-bit TIB, which WE programs should not read; built since, addendum "the 64-bit TIB and PIB"); exit lists; callbacks into WE code; VIO (WE programs run on the console they were started from); WE programs in packages; `--gdb`.

**Tests:**
`we_exec.rs`'s `arguments_come_from_registers_then_the_stack`, `pointers_above_4_gb_are_refused` and `we_calls_are_found_through_the_registry`; `paging.rs`'s `the_ring0_page_holds_the_threads_tss_and_stack` (the long-mode tables);
`test_we_hello_from_gcc_and_clang` (`samples/we_hello` from both compilers, through the SDK's `os2def.h` and `we_crt0.c`) and `test_we_refuses_high_pointers_and_ends_on_a_fault`;
`test_rust_we_hello` (`samples/rust_we_hello` for `targets/x86_64-warpine-we.json`).

## Addendum (2026-12-10): GDB for WE programs, the plan

`--gdb` with a WE program now says that no debugger is available, where it was ignored. Debugging WE programs is larger than a step of its own, and its parts are these:

- **The stub:** `gdb_stub.rs`'s target is built for `gdbstub_arch`'s i386 type (`X86_SSE`:
  32-bit registers and addresses, in the register packets, the breakpoints and the stop reasons). A WE program needs `X86_64_SSE`.
  Either the target becomes generic over a small trait bridging the two register sets and address widths, or a second target type serves WE processes; the session loop (`GdbBlockingEventLoop`) follows the target's address width.
  The stub is launched before the program's kind is known (`run_lx_program`), so `we_program` must be set first.
- **The target description:** `i386:x86-64` with the SSE feature, no OS ABI (as for i386, ADR-0104).
- **The debug companion:** `lx-link`'s `debug_elf` writes an i386 ELF (`ELFCLASS32`, `EM_386`) and applies only 32-bit absolute relocations to the DWARF sections.
  A WE program's companion needs ELF64 (`EM_X86_64`), and `R_X86_64_64` / `R_X86_64_32` applied in its debug sections; library lists follow (ADR-0104).
- **Memory:** addresses above 4 GB are refused, as WE's memory lies below it.

Sources when built: GDB's documentation (the remote protocol, target descriptions), the ELF and DWARF specifications, the psABI. This addendum records a plan, not a decision made in code.

**Built** (2026-12-10, robustness part 8):
`gdb_stub.rs`'s target is generic over a `Mode` (`I386`, `X86_64`), chosen once the program stopped at its entry point (`serve`:
`we_program` is known by then); `GdbStopInfo` carries R8–R15 and the client's writes to them reach the vCPU (`pending_upper`, `set_upper_regs`); a written non-canonical RIP is not taken.
`lx-link`'s `debug_elf::write` takes the ELF class (`Elf64`:
`EM_X86_64`, 64-bit headers, symbols and program headers) and applies `R_X86_64_64` in the DWARF sections. Tests:
`x86_64_registers_map_both_ways`, lx-link's `the_debug_companion_is_an_elf_with_code_symbols_and_dwarf` (an ELF64 companion too), `gdb_debugs_a_we_program` (a batch GDB:
a breakpoint, a 64-bit argument, a backtrace, `finish`).

## Addendum (2026-12-10): exit lists for WE programs

`DosExitList` works for WE programs, as `exitlist.rs` runs it for 32-bit ones:

- **Adding a routine:** `we_exec.rs` answers `DosExitList` (left out of the generated table for its function pointer), the routine's address checked below 4 GB.
- **The end:**
  a WE program's `DosExit(EXIT_PROCESS)` goes back to the run loop (`WeCallEnd::ExitProcess`), which starts the exit list on thread 1 as for a 32-bit program; `DosExitList(EXLST_EXIT)` from a routine asks for the next one (`WeCallEnd::ExitListNext`).
- **Calling a routine:** as a 64-bit function, RSP 8 below a 16-byte boundary under the thread's initial stack, the exit trap its return address (a routine that returns goes on to the next, as in 32-bit), the termination code in RDI.
- A fault does not run a WE program's exit list yet: `end_by_fault` has no 64-bit state to restart from.

**Warpine's own (unverified):** the routine's entry stack and the termination code in RDI.

**Tests:** `exitlist.rs`'s `a_we_exit_routine_is_called_with_the_code_in_rdi`; `samples/we_hello` adds a routine that prints its termination code (0) after `main` returns, and the program still ends with 7 (22 checks).

## Addendum (2026-12-10): threads for WE programs

`DosCreateThread` starts WE threads: the first call into WE code that Warpine makes.

- **The thread:** a paging block in WE's slots (`alloc_paging_block_we`:
  past slot 2047, `ERROR_MAX_THRDS_REACHED`), long-mode segments with FS at its 64-bit TIB (written beside its 32-bit one), its stack sparse as a 32-bit thread's, growing through settled page faults.
- **The call:**
  RIP at the thread function, RSP 8 below a 16-byte boundary (as after a call, the psABI), the exit trap as its return address (a return ends the thread with RAX), the parameter in RDI.
  The parameter is the `ULONG` `PFNTHREAD` takes, 32-bit as in the prototype.
- **The call to `DosCreateThread`:**
  the generated table leaves it out for its function pointer; `we_exec.rs` answers it, checking the TID's place and the function below 4 GB, and calls the 32-bit path's `dos_create_thread`, which branches on the process's kind.
  `DosWaitThread`, `DosKillThread` and the rest were generated calls already.

**Warpine's own (unverified):** the parameter in RDI as a 32-bit value; the entry stack's alignment.

**Tests:** `samples/we_hello` starts a thread that reads its thread ID from its TIB, touches 8 KB of its stack and doubles its parameter, and waits for it (21 checks).

## Addendum (2026-12-10): setjmp, longjmp and messages in WE's runtime

The C runtime's last i386-only parts have x86-64 versions, so `$(OS2_WE_LIBC)` leaves out only i386's 64-bit division helpers:

- **`setjmp` / `longjmp`:** `jmp_buf` holds RBX, RBP and R12–R15 (the psABI's callee-saved registers), RSP after `setjmp` returns and its return address:
  8 quadwords (`setjmp.h`). WE keeps no exception-handler chain, so `longjmp` unwinds nothing.
- **`DosGetMessage`:** the stub (`msgstub.c`) is plain C in 64-bit code. With one calling convention it calls the import (MSG.6) with the bound message segment, or 0, before the documented arguments.
- **Tables of strings:** `DosInsertMessage` and `DosGetMessage` read a table of string pointers, whose entries are 8 bytes in a WE program.
  For them (`TABLE_CALLS`) Warpine checks each entry below 4 GB, copies the table into 4-byte entries for the handler, and frees the copy after the call.
  A table of more than nine entries goes to the handler unread, which refuses it (`ERROR_MR_INV_IVCOUNT`).

**Warpine's own (unverified):** `jmp_buf`'s layout for WE; the tables copied for the handler.

**Tests:** `we_exec.rs`'s `table_calls_match_the_registry`; `samples/we_hello` checks `setjmp` / `longjmp`, `DosInsertMessage` with a table and `DosGetMessage` from its bound `we_hello.msg` (20 checks).

## Addendum (2026-12-10): LX and WE side by side

Point 7 is built for `DosExecPgm`, and its first real use found a gap:

- **`DosQueryAppType`** reports a WE file as a text-mode program (`FAPPTYP_NOTWINDOWCOMPAT`) with `WRP_FAPPTYP_WE` (0x00010000, `os2/warpine.h`), Warpine's own bit above those IBM documents; LX and NE files are reported as before.
- **`DosExecPgm`** starts a WE program as any other: a new `warpine` process on the file, whose format `main.rs` tells. A WE program's `DosExecPgm` (a generated call) starts LX programs and WE ones alike. Result codes come back either way.
- **The stack growing (found here):** a WE program's page faults were all ending it, so its stack could not grow past its first pages:
  the WE child of the test faulted on its first deeper call. Page faults are now settled as for a 32-bit program without a handler (ADR-0114).
  A stale TLB entry, a guard page (the stack growing, its guard moving down) or memory another thread just allocated is settled, and the program resumes where it faulted:
  its RIP, RSP and RFLAGS from the frame, its ring-3 64-bit code and stack segments back. Any other exception ends it as before.

- **`WinStartApp`** starts a WE program the same way (a new `warpine` on the file); tested since:
  `we_exec_lx.c` starts `WE_HELLO.EXE` through it in its `startapp` mode, which leaves `C:\WESTART.TXT` for the starter to find (no notify window, so no `WM_APPTERMINATENOTIFY` to wait for).

**Warpine's own (unverified):** `WRP_FAPPTYP_WE`'s value; WE page faults settled as a handlerless 32-bit program's are.

**Tests:**
`we_exec.rs`'s `a_settled_fault_resumes_where_it_happened`; `samples/we_hello` checks a 32 KB stack array (17 checks); in `test_we_hello_from_gcc_and_clang`, `samples/we_hello/we_exec_lx.c` (32-bit) finds `WRP_FAPPTYP_WE` on `WE_HELLO.EXE` (and not on itself), starts it in its child mode, which starts `WE_EXEC_LX.EXE` back as a grandchild ending with 11; the child ends with 9 (both on drive C).

## Addendum (2026-12-10): a C runtime and an allocator for WE

- **Pointers to pointers:** a parameter pointing to a data pointer (`PPVOID`, `PULONG *`) is a "pointer out" in the generated table (`pointer_outs`).
  Its address is checked below 4 GB, and before the handler runs Warpine clears the upper half of the 8-byte place it points to.
  The handler writes the low half; an input value there keeps its low half.
  `DosAllocMem`, `DosSubAllocMem`, `DosGetNamedSharedMem` and `DosAllocThreadLocalMemory` work so. A pointer to a function pointer stays NULL-only.
- **No 32-bit DLLs:** `DosLoadModule`, `DosQueryProcAddr` and `DosQueryProcType` are left out of the table (`LX_MODULE_CALLS`): a WE process cannot run a 32-bit DLL's code.
- **Argument counts from the prototypes:** a WE call takes as many arguments as its header prototype names.
  The registry's `argc` serves the trace only, and three entries had it wrong (`DosSetFileMode`, `DosOpen`, `DosAllocMem`: so `DosAllocMem`'s flags arrived as 0).
  They are corrected, and `registry_argument_counts_match_the_prototypes` holds the registry to the prototypes for every WE call.
- **The C runtime:** `make -C sdk we` builds the SDK's runtime as x86-64 code into `$(OS2_BUILD)/we`:
  `$(OS2_WE_CRT0)`, from the same `crt0.c` (argv with quotes, the environment, constructors, `exit` flushing stdio), and `$(OS2_WE_LIBC)`, every source but the i386-only ones (`setjmp.c` and `msgstub.c`, assembly; `divdi3.c`, i386's 64-bit division; the first two have x86-64 versions since, addendum "setjmp, longjmp and messages").
  `malloc`'s block header is aligned to 16 bytes, so 32 bytes in 64-bit code. `sdk/libc/we_crt0.c` is gone.
- **Rust:** the runtime crate's allocator (`DosAllocMem`) works for WE programs: `samples/rust_we_hello` fills a `Vec`.

**Correction (2026-12-10):**
taking every pointer to a data pointer as an output was wrong for the tables of pointers some calls read (`DosInsertMessage`'s message table, `DrgDragFiles`' lists of names, `WinFreeFileDlgList`, `SplQmOpen`'s device data, `dn_comp`'s pointer arrays):
their entries are 8 bytes in 64-bit code, and the handler would read them as 4-byte ones.
Only the calls of `POINTER_OUT_CALLS`, whose references describe the pointer as one they write or update in place, have pointer outs now; any other pointer to a pointer is NULL only, as before.

**Warpine's own (unverified):** the list of calls with pointer outs (`POINTER_OUT_CALLS`), whose places' upper halves are cleared; the 32-bit DLL calls left out.

**Tests:**
`we_exec.rs`'s `registry_argument_counts_match_the_prototypes`; `gen_api`'s `we_calls` tests (pointer outs, argument counts); `test_we_hello_from_gcc_and_clang` builds `samples/we_hello` through its Makefile and the SDK's WE runtime (16 checks:
`printf`, `snprintf` with 64-bit values, `malloc` / `free` aligned, `DosAllocMem` filling an 8-byte place); `test_rust_we_hello` (a `Vec`).

## Addendum (2026-12-10): the 64-bit TIB and PIB

Point 5's layouts are built. Warpine's own records stay the 32-bit TIB and PIB, which its code reads throughout; WE programs see 64-bit copies, written from them:

- **Where they are:**
  the 64-bit TIB lies 0x80 past the thread's 32-bit TIB, in the page each thread's TIB has to itself, and FS points at it through the FS window, as a 32-bit thread's FS points at its TIB.
  Its `tib_ptib2` is the 32-bit TIB2, laid out alike in both models. The 64-bit PIB lies 0x40 past the 32-bit one.
  The SDK's own `TIB` and `PIB`, compiled for x86-64, have exactly point 5's offsets.
- **When they are written:**
  at thread 1's start, and again at each `DosGetInfoBlocks`, so they carry the 32-bit blocks' current values (the stack bounds, the IDs, the command line and environment).
  `tib_pexchain` is NULL: WE keeps no registration records (ADR-0109 addendum).
- **`DosGetInfoBlocks`** for a WE caller writes the blocks' addresses into the 8-byte places its arguments point to (either may be NULL). The registry's handler reads the vCPU and writes 4 bytes, so `we_exec.rs` answers this call itself.

**Warpine's own (unverified):** the copies' places (0x80 past the TIB, 0x40 past the PIB); their being written afresh at each call.

**Tests:** `we_exec.rs`'s `we_info_blocks_are_widened_from_the_32_bit_ones`; `samples/we_hello`'s `DosGetInfoBlocks` check (thread 1, the process ID, its command line, the stack around a local; 14 checks).

## Addendum (2026-12-10): exceptions reach Warpine

WE now has its own descriptors and IDT, so a CPU exception reaches Warpine instead of ending in a triple fault (Intel SDM Vol. 3A: 6.14, interrupt handling in 64-bit mode; 8.7, the 64-bit TSS):

- **Descriptors:** once a WE process starts (`setup_we_descriptors`), its user code descriptor (selector 0x08, used at ring 3) and ring 0's become 64-bit code ones (L set, D clear). A WE process runs no 32-bit code.
- **IDT:** 32 sixteen-byte interrupt gates at `IDT_BASE`, to the same stubs as for 32-bit programs (`push 0` without a CPU error code, `push vector`, `int3`: the same bytes in 64-bit mode); its limit covers the 16-byte gates.
- **TSS:** each WE thread's TSS holds an 8-byte RSP0, the top of its ring-0 page, where a 32-bit TSS has ESP0 and SS0.
- **Ending:** at the stub, Warpine reads the CPU's frame from the thread's ring-0 page (vector, error code, RIP, CS, RFLAGS, RSP, SS:
  8 bytes each), writes the crash report (the exception's name, RIP, error code, CR2) and ends the program as a trap (`TC_TRAP`, exit code 1).
  WE programs have no exception handlers yet; those follow `.eh_frame` (ADR-0109 addendum).

**Warpine's own (unverified):** the user and ring-0 code descriptors rewritten as 64-bit ones in a WE process; every exception of a WE program ending it as a trap.

**Tests:**
`we_exec.rs`'s `long_mode_gates_hold_the_whole_offset`, `an_exception_frame_is_read_as_the_cpu_pushed_it` and `a_we_thread_gets_long_mode_tables_and_a_64_bit_tss`; `test_we_refuses_high_pointers_and_ends_on_a_fault` now finds the page fault (#14) in the report, and no triple fault.

## Addendum (2026-12-10): the calls generated from the SDK headers

`WE_CALLS` is no longer written by hand.
`gen_api gen-we-calls` derives it from the SDK headers into `src/loader/we_calls.rs`, as point 4 asked; `check-we-calls` and a test hold it current.
Each `APIENTRY` prototype's parameters are classified by the headers' own typedefs and structures:

- **a 32-bit value:** its register's low half;
- **a pointer to data laid out alike** in 32- and 64-bit code (bytes, scalars, structures of them without pointers, `long` or 64-bit members): checked below 4 GB;
- **a pointer to data laid out otherwise** (a structure holding pointers, a pointer to a pointer, `long` or 64-bit members):
  only NULL is taken (`ERROR_INVALID_PARAMETER` otherwise) until that structure's 64-bit layout is defined.
  `DosOpen` works with no EA buffer; `DosAllocMem`'s `PPVOID` waits for its own step (since taken: the addendum "a C runtime and an allocator for WE").

Left out:
calls with function pointers (no callbacks into WE code yet;
`DosCreateThread` is answered by `we_exec.rs` since, addendum "threads for WE programs"), 64-bit or structure values (one register for WE, two stack slots for LX), variable arguments or types the headers do not define;
the modules served by sub-dispatchers that read the stack directly (PMWIN, PMGPI, VIO, KBD, MOU); the seven registry handlers that read the vCPU themselves.
That makes 377 calls.

**Warpine's own (unverified):** the classification rules; NULL-only parameters.

**Tests:**
- `gen_api`'s `we_calls` tests (values, pointers, NULL-only, calls left out, `extern "C"` blocks, attributes after a prototype) and `test_we_calls_are_current`;
- `we_exec.rs`'s `layout_dependent_pointers_pass_only_as_null` and `handlers_reading_the_vcpu_are_not_we_calls`;
- `samples/we_hello` now writes, reads back and deletes a file and calls `DosQuerySysInfo`, `DosGetDateTime` and `DosSleep`; `DosAllocMem` is refused for now (13 checks).

**Tests (when implemented):**
- the PML4 tables: only Warpine's pages present, supervisor-only and no-execute as in 32-bit;
- register arguments read and truncated by kind, pointers above 4 GB refused;
- a 64-bit fault frame ending the process as a 32-bit trap does;
- `we_hello` started from an LX program by `DosExecPgm` and back.

## Addendum (2026-12-10): robustness, part 1: execute protection, no 16-bit door, traps

An audit of WE's execution (2026-12-10) found three ways a WE program got behaviour this record does not intend:

- **Execute protection was off for WE.** `main.rs` turned NX on for 32-bit programs only, so a WE program could execute any present page:
  free memory of the program area, up to the API thunks at `MAGIC_API_BASE` (code running into them made API calls).
  It is now always on for WE (`nx_for`); `WARPINE_NX=off` stays a 32-bit escape hatch only, as long mode has no segments to fall back on (ADR-0131, and the user's rule that NX is mandatory).
- **The Far16 thunk tile** (ADR-0134 addendum) was set up for WE processes too, and an INT 3 there was dispatched to the 16-bit API handlers, which read a 16-bit stack and return to a selector the caller chose.
  A WE process now gets no tile, and the dispatch takes the tile path only outside WE processes.
- **Traps:**
  a WE program's own INT 3 (outside the thunks) took the "unexpected breakpoint" path, which ended the process without its exit list and with exit code 0.
  It now ends as any exception of a WE program does, a trap (`end_by_fault`, `TC_TRAP`).
  A WE call returning to an address that is not canonical, which the VM entry would refuse, ends the same way (`is_canonical`).

**Tests:** `we_traps_end_as_traps` (free memory executed, a jump into the tile's place, an INT 3, a non-canonical return: each a trap with a failing exit code).

## Addendum (2026-12-10): robustness, part 2: well-formed files, the CPU a program declares

- **Entry points:**
  a program whose entry point lies past its entry object, or whose stack top lies outside its stack object (or under 32 bytes), is refused when it loads (`load_placed`, for LX and WE alike); the entry stack's writes no longer `expect`, and a stack the program may not write ends the start with a message.
- **The CPU:** a WE vCPU gets a CPUID table of its own (`kvm_backend::WeCpu`):
  from what KVM supports, only the instruction sets of the System V psABI's microarchitecture levels (x86-64-v2: CMPXCHG16B, LAHF, POPCNT, SSE3–4.2, SSSE3; v3:
  AVX, AVX2, BMI1/2, F16C, FMA, LZCNT, MOVBE, XSAVE; v4:
  AVX-512 F/BW/CD/DQ/VL) and AES, PCLMULQDQ, RDRAND, ERMS, ADX, SHA, with NX and long mode; vendor and family only, no other leaf.
  With v3 it gets CR4.OSXSAVE and XCR0 (x87, SSE, AVX, and AVX-512's three components with v4). 32-bit programs keep the NX-only table (ADR-0131).
  The extension's `cpu_level` is now honoured:
  a program needing a level above the host's is refused before it runs; `lx-link --we --cpu-level N` (1 to 4) writes it (1 by default).
- **Fuzzing:** `lx_fixup` parses WE files too, so the 8-byte fixups (`SOURCE_OFFSET64`) are fuzzed; `fuzz/seed.sh` builds a WE seed when GCC and lx-link are there.
- **Not done (since: part 14):** `stack_reserve` / `stack_commit` stay as written (the stack object gives the stack, as in LX).

**Warpine's own (unverified):** the feature list beyond the psABI's levels; refusing rather than trapping a program above the host's level.

**Tests:** `a_program_needs_entry_and_stack_objects` (offsets refused), `we_programs_get_the_cpu_level_they_declare` (AVX2 code at v3; a v4 program refused on a host without AVX-512).

## Addendum (2026-12-10): robustness, part 3: exit lists after faults

A WE program's exit list did not run after a fault:
thread 1's restart state was kept only for 32-bit code (`cs.db`), so `end_by_fault` could not put it back; and thread 1 took a termination asked for by another thread (a fault there, `DosExit(EXIT_PROCESS)` from a thread, a kill) without the list for the same reason (`signal_action`).
Both now accept long mode (`cs.l`):
after a fault on any thread the exit list runs with `TC_TRAP`, and a routine that faults ends while the next one runs, as for 32-bit programs.
A stack that ran out ends the same way.

**Tests:** `we_faults_run_the_exit_list` (a fault on thread 1 with a routine that faults itself, a fault on thread 2, a stack overflow).

## Addendum (2026-12-10): robustness, part 4: values passed whole or refused

- **A thread's parameter** (`DosCreateThread`'s `param`, a `ULONG_PTR` in WE's ABI) reaches the thread's RDI whole (`create_thread`), where it was cut to 32 bits.
- **Places read and written:**
  the 8-byte places a call writes (`pointer_outs`) have their upper half cleared before the call, which is right for a place only written.
  UCONV's conversions also read theirs (the buffers' places and the counts left, `INOUT_PLACES`):
  there a value above 32 bits is refused (`ERROR_INVALID_PARAMETER`) rather than cut.
- **Reports:** a fault above 4 GB is reported with its 64-bit RIP, RSP and RFLAGS.

**Tests:** `we_values_are_passed_whole_or_refused`; `a_fault_above_4_gb_is_reported_whole`.

## Addendum (2026-12-10): robustness, part 6: WE programs in packages

`warpine NAME.WAP` refused a package whose program is a WE program.
It now parses it as WE (`parse_we`) and runs it through `run_lx_program`, as a direct start does, with everything a package's program gets:
the mount and data folder, the namespaces and Landlock rules, the network filter and the bus link.
`wap build` takes WE programs (`wap::imports` reads the `WE` signature, whose import tables are LX's).
`--gdb` says it is not available for WE, as for a direct start, until GDB serves WE programs.

**Test:** `a_we_program_runs_from_its_package` (`network = "none"`, its output and exit code).

## Addendum (2026-12-10): robustness, part 7: exception handlers for WE programs

OS/2's handler chain, carried to WE's model (Warpine's own, unverified; `src/loader/we_xcpt.rs`, the SDK's `os2/dos.h` under `__x86_64__`):

- **Layouts:** a registration record is { prev, handler }, 8 bytes each; the head is the 64-bit TIB's `tib_pexchain`, NULL or -1 meaning empty.
  The report record keeps OS/2's members with pointers and `ExceptionInfo` 8 bytes (64 bytes in all).
  The context record is ContextFlags, the 16 general registers, RIP, RFLAGS and six selectors (176 bytes); it holds no floating-point state.
- **Calls:** `DosSetExceptionHandler` / `DosUnsetExceptionHandler` / `DosRaiseException` / `DosUnwindException` are taken before the generated table (which, reading the 32-bit layouts, allowed them only NULL).
- **Dispatch:**
  the records are written on the faulting stack below its 128-byte red zone, the return address `XCPT_RET_TRAP` below them, and the handler is called at ring 3 with the System V arguments (report, registration, context, 0).
  The x87 / SSE / AVX state is saved first (`KVM_GET_XSAVE`) and put back when the thread resumes, so a handler's floating-point work does not change the faulting code's registers.
  `XCPT_CONTINUE_EXECUTION` resumes the context as the handler left it (canonical RIP and RSP, status flags only, Warpine's selectors, R8–R15 too); any other answer passes to the next record; past the last, or with a record or handler Warpine cannot reach, the program ends as a trap (its exit list run).
  Handler calls nest at most 8 deep; one a handler left without returning (a jump out) is dropped when a later exception comes above its stack.
  As for 32-bit programs, `EH_NONCONTINUABLE` is reported but a continue is honoured.
- **Sources:**
  CPU exceptions Warpine does not settle itself, a WE program's own INT 3 (`XCPT_BREAKPOINT`, resumed after the instruction), `DosRaiseException`; `DosUnwindException` calls the handlers above its target with `EH_UNWINDING`, unlinking each, then goes on at `pTargetIP` or returns.
- **Not yet:** signals (`XCPT_SIGNAL`) to WE handlers; `longjmp` in WE's runtime unwinding them; a `DosRaiseException` nobody handles ends the program without its exit list. (Built: part 9.)

**Tests:** `we_xcpt.rs`'s `records_link_into_the_64_bit_chain`, `a_fault_calls_the_handler_and_a_continue_resumes_its_context`, `a_search_goes_down_the_chain_then_ends`; `we_exception_handlers_from_gcc_and_clang` (`samples/we_xcpt_test`).

## Addendum (2026-12-11): robustness, part 9: signals, longjmp, unhandled raises

Part 7's "Not yet", built as the 32-bit path does it (Warpine's own layouts, unverified):

- **Signals:**
  thread 1 of a WE program takes a signal at ring 3 in 64-bit code with room below its red zone for the records (`can_take_signal`, `we_xcpt::FRAME_BYTES`); a blocking call is interrupted for it as for 32-bit code.
  `signal_action` gives `SignalAction::We`, and `we_signal_to_handlers` calls the chain with `XCPT_SIGNAL`, the signal its one parameter, the context where the thread was.
  A handler continuing acknowledges it (as `signal_continued` does for 32-bit).
  INTR and BREAK without the focus end the program as before; with no handler, or past the last, it ends after its exit list with `TC_KILLPROCESS` and no crash report.
- **A bug this fixes:** a signal for a WE program waited for 32-bit code that never came, so `XCPT_SIGNAL_KILLPROC` (a host's `SIGTERM`, `DosKillProcess`) ended it only by the grace kill, about 5 s later, without its exit list.
- **Termination codes:**
  an exception nobody handled gives exit-list routines `TC_TRAP` for the CPU's exceptions, `TC_EXCEPTION` for a raised one, `TC_KILLPROCESS` for a signal (`Dispatch::tc`, `Returned::Unhandled { tc }`).
  A `DosRaiseException` nobody handles now ends the program through its exit list (`WeCallEnd::Unhandled`, `end_by_fault`), where it skipped it.
- **`longjmp`:**
  WE's `jmp_buf` grows to 10 words (the chain head at `setjmp`, `%fs:0`, and one spare); `longjmp` calls `DosUnwindException(head, NULL, NULL)` when the head moved, as the 32-bit runtime does, so a handler may leave an exception by `longjmp`.
  WE programs built before must be rebuilt (WE has no released binaries to keep).

**Tests:** `a_signal_reaches_a_we_handler_and_a_continue_acknowledges_it`; `we_exception_handlers_from_gcc_and_clang` (`we_xcpt_test`:
`longjmp` out of a handler, two signals to a handler, an unhandled raise's exit list); `a_we_program_ends_on_sigterm_through_its_exit_list`.

## Addendum (2026-12-11): robustness, part 10: the pre-release review's fixes

- **Handlers end with their records:**
  an exit-list routine's call empties the thread's 64-bit chain (`END_OF_CHAIN`) and drops its handler calls in progress, as the 32-bit path empties `tib_pexchain` (the records were on the stack just reset);
  a thread's calls in progress go when it ends; a completed unwind drops the calls whose records it unwound (a handler left by `longjmp`), which before stayed and flagged later calls `EH_NESTED_CALL`, and after eight made every dispatch fail.
- **Floating-point exceptions:**
  a continue after #MF or #XM keeps the handler's x87 control and status words and MXCSR (the XSAVE legacy region's bytes 0–3 and 24–27) over the state saved at the exception, so a handler can clear or mask what faulted; before, the pending unmasked state was put back and the instruction faulted again for good (Warpine's own, unverified).
- **Not below the stack:** a dispatch whose records would go below the 64-bit TIB's `tib_pstack` is refused, and the fault ends as a trap (the 32-bit path uses a Warpine allocation instead).
- **Left (done since, part 13):**
  `XCPT_GUARD_PAGE_VIOLATION` is settled before WE handlers see it, unlike the 32-bit path (ADR-0114); no `XCPT_PRIVILEGED_INSTRUCTION` for a privileged opcode at ring 3, and `XCPT_FATAL_EXCEPTION` not flagged `EH_NONCONTINUABLE`.

Test: `handler_calls_end_with_their_records`.

## Addendum (2026-12-11): robustness, part 11: structures laid out for 64-bit code

The generated table (`we_calls.rs`) allows a pointer to a structure laid out otherwise in 64-bit code only NULL. `we_exec.rs`'s `STRUCT_CALLS` now converts the first of them, as `TABLE_CALLS` converts a table of pointers:

- **Layouts** (Warpine's own, unverified; the SDK headers' structures as GCC lays them out under `__x86_64__`):
  a `Layout` lists a structure's members by their offsets in both models, a pointer (8 bytes below 4 GB, becoming 4) or bytes laid out alike; every byte of the 32-bit layout is covered once (`struct_layouts_cover_their_bytes`), and `we_layouts_match_the_sdk_headers` compiles the headers with GCC for x86-64 and holds the table to them (the 32-bit side is `tests/sdk_layout`'s, Open Watcom's).
- **Structures:**
  `EAOP2` (`DosOpen`, `DosProtectOpen`, `DosCreateDir`;
  the EA lists it points at are laid out alike), and a buffer that is an `EAOP2` at one information level (`DosQueryPathInfo` / `DosQueryFileInfo` at `FIL_QUERYEASFROMLIST` / `…L`, `DosSetPathInfo` / `DosSetFileInfo` at `FIL_QUERYEASIZE`;
  there a 64-bit `EAOP2` was misread); `FILELOCKL` (`DosSetFileLocksL`, `DosProtectSetFileLocksL`, `DosCancelLockRequestL`:
  two `LONGLONG`s, alike, marked only for its 64-bit members); `PRFPROFILE` (packed in the SDK:
  `PrfQueryProfile`, `PrfReset`); arrays of `LISTIO` / `LISTIOL` (`DosListIO`, `DosListIOL`, their count an argument, at most 1024).
- **Conversion:**
  each structure is narrowed into a copy in a Warpine allocation, its pointers checked below 4 GB (else `ERROR_INVALID_PARAMETER`); the handler reads the copy; what the call writes (a count, `oError`, `Actual` / `RetCode`) is copied back over the program's structure, its pointers left; the copy is freed.
  These calls end at once (no callback).
- **Left (in `doc/TODOs.md`):**
  the PM and shell structures (`PROGDETAILS`, the help and file dialogs, drag, `WinStartApp`'s), the bus calls' records, and `DosFindFirst`'s buffer at `FIL_QUERYEASFROMLIST` (an `EAOP2` before the find records).

Tests:
`struct_layouts_cover_their_bytes`, `structures_narrow_and_widen`, `we_layouts_match_the_sdk_headers`; `we_structures_from_gcc_and_clang` (`samples/we_struct_test`).
Writing it found that `DosCreateDir` dropped its `EAOP2`'s EAs for every program (fixed on its own).

## Addendum (2026-12-11): robustness, part 12: a VIO window of their own

A WE program started on a terminal ran headless on it, as only text programs that could make VIO calls were given a window.
Its console, though, is reached through `DosWrite` and `DosRead`, which a VIO window serves as it does a 32-bit program's (output into the window's cells, the window's keys as input, a character a call).
`main.rs` now decides a WE program's window as a 32-bit text program's (`headless_requested`:
`WARPINE_HEADLESS`, or a standard output that is no terminal); a program started with piped output, as by CMD or `DosExecPgm`, still runs without one.
The VIO, KBD and MOU calls stay out of `WE_CALLS`: their sub-dispatchers read 32-bit stack frames (left in `doc/TODOs.md`).

Test: `a_we_program_reads_and_writes_in_a_vio_window`.

## Addendum (2026-12-11): robustness, part 13: guard pages, privileged instructions, fatal exceptions

Part 10 left three differences from the 32-bit path (`seh.rs`, ADR-0114) in WE handlers; they are gone:

- **Guard pages:** `we_fault_kind` (`we_exec.rs`) sorts a WE program's page fault as the 32-bit path does:
  a stale TLB entry or memory allocated just now is settled (the program goes on);
  a guard page, its guard moved, goes to the handlers as `XCPT_GUARD_PAGE_VIOLATION` (flags 0, the access and address its parameters), and past the last handler, or with none, the thread goes on where it faulted (`Dispatch::continues`, the `continues_by_default` rule);
  the stack's bottom pages are `XCPT_UNABLE_TO_GROW_STACK`.
  Before, guard faults were settled before any handler saw them.
- **Privileged instructions:** a #GP with error code 0 at ring 3 whose instruction only ring 0 may run is `XCPT_PRIVILEGED_INSTRUCTION`; `ring::is_privileged_instruction_64` skips a REX prefix between the legacy prefixes and the opcode.
- **`EH_NONCONTINUABLE`** flags `XCPT_FATAL_EXCEPTION` as well as `XCPT_ACCESS_VIOLATION`; as for 32-bit programs, a handler may still continue them.

Tests:
`a_guard_page_reaches_the_handlers_and_goes_on_past_them`, `privileged_instructions_and_fatal_exceptions_are_told_apart`, `privileged_instructions_in_64_bit_code`; `samples/we_xcpt_test` (a guard page seen by a handler searching on, CLI skipped by its handler, an access violation's flag; 22 checks).

## Addendum (2026-12-11): robustness, part 14: the stack a WE program asks for

Part 2 left the extension's `stack_reserve` and `stack_commit` unread, and `lx-link` wrote both as its fixed 64 KB stack.

- **`lx-link --stack SIZE`** (bytes, `0x…`, or `K` / `M`; rounded up to pages, 8 KB to the program area's 16 MB) sizes a program's stack object, its `STACKSIZE` and entry ESP, for LX and WE alike; for WE it is also `stack_reserve`.
  **`--stack-commit SIZE`** (WE only, at most the stack) is `stack_commit`. A stack that does not fit below the program area's end is refused at link time.
- **The loader** takes a WE program's main stack from its extension:
  `stack_reserve` bytes below the entry RSP (bounded by the stack object, as `STACKSIZE` is), its top `stack_commit` bytes committed at the start (`MainStack::committing`, `allocate_stack_committing`), the guard page below them, the rest reserved and committed as touched (ADR-0114).
  A commit as large as the stack still leaves the guard page and one below it, so the stack's bottom is reached as for any other.
- **Warpine's own (unverified):** the option names, the size forms and limits, and committing the top for `stack_commit` (OS/2's LX has no commit field; PE32+'s `SizeOfStackCommit` is the precedent).

Tests:
`stack_sizes_parse_and_round_to_pages`, `a_stack_size_is_written_to_the_object_header_and_extension` (lx_link), `a_stack_can_start_with_more_committed`; `samples/we_hello` linked again as `we_deep.exe` (`--stack 1M --stack-commit 64K`):
a 1 MB stack in the TIB, its committed top, 256 KB of recursion.

## Addendum (2026-12-11): robustness, part 15: `PROGDETAILS`

Part 11 left `PROGDETAILS` NULL only. It is converted now, as the other structures are:

- **Layouts** (Warpine's own, unverified; `pmshl.h`, 4-byte packed, held to the header by `we_layouts_match_the_sdk_headers`):
  `PROGDETAILS` is 96 bytes in 64-bit code (its `Length`, the 8-byte `PROGTYPE`, six string pointers from 12, `swpInitial` at 60), 72 in 32-bit; `PROGTITLE` 20 and 16.
- **`Member::Length`:**
  a structure's own length, which a handler checks (`WinStartApp` reads `swpInitial` only when `Length` covers it), is narrowed to the 32-bit end of the members the 64-bit length covers whole (`narrow_length`:
  96 becomes 72, a length up to `pszEnvironment` 36) and never written back.
- **Calls:**
  `WinStartApp`, `PrfAddProgram`, `PrfChangeProgram`, `PrfQueryDefinition` (`PROGDETAILS`) and `PrfQueryProgramTitles` (`PROGTITLE`); the program list is empty (its calls fail as for 32-bit programs), so nothing comes back but the members laid out alike.

Tests: `a_structure_length_is_narrowed_with_it`, the layout tests; `samples/we_struct_test` (16 checks: `WinStartApp` with a 64-bit `PROGDETAILS` starting the program again, `PrfAddProgram`).

## Addendum (2026-12-11): robustness, part 16: `DosFindFirst`'s EA level

Part 11 left `DosFindFirst`'s buffer at `FIL_QUERYEASFROMLIST`, an `EAOP2` before the find records.
That level was refused for every program; it is built now (the Control Program Reference's layout, `write_find_ea_entries` in `doscalls.rs`), and for a WE caller (`is_we`) the handler reads the `EAOP2` as the 64-bit one (24 bytes, its `fpGEA2List` an 8-byte pointer below 4 GB, `oError` at 16) and writes the records after it, which are laid out alike.
No conversion is needed, as the buffer was already a plain pointer in `WE_CALLS`.

Tests: `find_first_returns_the_eas_a_list_asks_for`; `samples/ea_test` (45 checks) and `samples/we_struct_test` (17).

## Addendum (2026-12-11): robustness, part 17: VIO, KBD and MOU calls

Part 12 gave WE programs a VIO window reached through `DosRead` / `DosWrite` only: the VIO, KBD and MOU calls were left out of `WE_CALLS`, as their handlers read a 32-bit caller's Pascal stack.

- **The order is already right.**
  Under `__x86_64__`, `os2/sub.h`'s `OS2_PASCAL` is empty, so `_os2p_Name(rparams)`, the reversed prototype, passes the last documented argument first (RDI).
  That is the order of the Pascal stack slots the sub-dispatchers read: slot 4 holds the last documented argument. A WE call's argument `k` is slot `4·(k+1)`.
- **`gen_api`** classifies each `OS2_PASCAL_API(ret, Name, (params), (rparams), (rargs))` invocation by its `rparams` (`classify_pascal`).
  `strip` now drops a multi-line `#define`'s continuation lines, and `statements` ends a statement after each invocation, so the structures declared after them are learned.
  VIOCALLS, KBDCALLS and MOUCALLS leave `STACK_MODULES`, and `WE_CALLS` grows to 401.
- **`we_exec.rs`** routes a VIO, KBD or MOU ordinal (`we_subsystem`) to `viocalls_with` / `kbdcalls_with` / `moucalls_with`.
  The arguments are lowered as any WE call's (ADR-0187), then read as slots (`we_subsystem_call`).
  Structures go through the same conversion (`we_struct_call` now takes the call as a closure):
  - `VIOMODEINFO` (38 bytes in 64-bit code, 34 in 32-bit; `ext_data_addr` at 30; its `cb` a 16-bit length narrowed as `PROGDETAILS.Length` is, `Member::Length16`) for `VioGetMode` / `VioSetMode`;
  - `VIOPHYSBUF` (16 / 12) for `VioGetPhysBuf`.
- **Warpine's own (unverified):** the two layouts (the SDK's headers as GCC lays them out, held to them by `we_layouts_match_the_sdk_headers`).
- **Left (`doc/TODOs.md`):** the Rust crates' VIO / KBD modules for WE. Done (2026-12-11):
  `warpine-os2-sys` declares them through one macro in the same reversed order, `extern "stdcall"` for 32-bit programs and `extern "C"` (System V) for WE ones, so `warpine_os2::vio` and `kbd` (with `kbd::status`, `KbdGetStatus`) serve both; `samples/rust_we_hello` checks the cursor, `VioWrtTTY` and `KbdGetStatus`.

Tests:
`pascal_calls_are_classified_by_their_reversed_parameters` (gen_api), `subsystem_calls_take_wes_arguments_as_pascal_slots`, the layout tests; `samples/we_vio_test` (9 checks with GCC and clang:
`VioGetMode` with the 64-bit `VIOMODEINFO`, cells written and read back, the cursor, `VioWrtTTY` from memory above 4 GB, `KbdGetStatus`, `KbdCharIn`, the mouse).

## Addendum (2026-12-13): the 2026-12-12 code review's low findings (round six, W1)

- **Frames below a WE program's stack pointer.**
  An owner-draw or `WM_FORMATFRAME` call into a WE program builds its block below the red zone and the call below another, up to about 1300 bytes below RSP, while the thunk checked the 1056 bytes of a 32-bit frame (`MAX_HOST_FRAME_BYTES`; the writes were refused, not escaped).
  A WE program's calls are now checked against `MAX_WE_HOST_FRAME_BYTES` (the largest owner block, two red zones with their alignment, the return address and the arguments past six), computed from the same constants the builders use (`guest_data_below_we`, `we_call_sp`); a test walks every alignment and holds the deepest frame within it.
- **In/out places all checked first** (ADR-0187):
  a registry call's 8-byte places (`INOUT_PLACES` and the output-only pointer places) are planned before any is written (`we_place_writes`), so a call refused on its second place no longer leaves a pool address in its first.
- **`DosFindFirst`'s `GEA2LIST`** in a WE program's `EAOP2` is lowered as any pointer is (`we_lower`), so a list in the high-memory window is read instead of refused.
- **Tests:** `vcpu.rs`'s `a_we_frame_stays_within_the_room_checked`; `we_exec.rs`'s `in_out_places_are_all_checked_before_any_is_written` and `a_find_ea_list_in_the_high_window_is_read`.

## Addendum (2026-12-18): the program list's queries at a WE program's width (round nine follow-ups)

Part 15 converted `PROGDETAILS` / `PROGTITLE` into a 32-bit copy of their fixed size, so `PrfQueryDefinition` and `PrfQueryProgramTitles`, which write their strings after the structures, had no room for them and answered a WE program 0 with `PMERR_INVALID_PARM`.

- **The program's own buffer.** Both calls' buffers are `WIDE` arguments (lowered, never copied), and `pmshapi.rs` writes the structures at the program's width:
  a `PROGDETAILS` of 96 bytes (its `Length` 96, each string pointer 8 bytes from offset 12), `PROGTITLE`s of 20 bytes, the strings after them as at 32 bits.
  Every pointer is an address in the program's buffer, raised (`we_raise`), so a buffer in `OBJ_ANY` memory above 4 GB holds pointers the program can follow.
  The sizes asked for and returned are those of the program's width.
- The 64-bit sizes are held to the layout table's (`the_program_lists_sizes_are_the_layouts`), which the layout test holds to the SDK's headers.

**Warpine's choice (unverified):** a WE program's `Length` is its 96-byte fixed part.

Tests: `pmshapi.rs`'s `program_list_images_are_at_the_programs_width`; `gui_pm_profile_test_runs_as_a_we_program` runs `pm_profile_test` built as a WE program (`make we`, `we.mk`; 110 checks, the program list's queries among them).

## Addendum (2026-12-29): a fault is `TC_EXCEPTION`

A CPU exception that nobody takes ends a WE program with `TC_EXCEPTION`, as it does a 32-bit one (ADR-0247), not with `TC_TRAP`.
