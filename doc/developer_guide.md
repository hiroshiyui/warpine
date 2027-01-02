# Warpine Developer Guide

Warpine is an OS/2 compatibility layer for Linux. It loads 32-bit OS/2 executables (LX format) and runs them natively using KVM hardware virtualization — analogous to WINE for Windows, but targeting OS/2 instead.

This guide introduces the internals of Warpine and the OS/2 concepts it emulates. Why the main design choices were made is recorded in the architecture decision records in [`doc/adr/`](adr/README.md).

---

## Table of Contents

1. [Background: OS/2 and LX Executables](#background-os2-and-lx-executables)
2. [Architecture Overview](#architecture-overview)
3. [LX Format Parser](#lx-format-parser)
4. [KVM Virtualization Engine](#kvm-virtualization-engine)
5. [Guest Memory Layout](#guest-memory-layout)
6. [API Thunking Mechanism](#api-thunking-mechanism)
7. [OS/2 API Emulation](#os2-api-emulation) (includes MMPM/2 audio subsystem)
8. [Threading Model](#threading-model)
9. [IPC: Semaphores and Queues](#ipc-semaphores-and-queues)
10. [Presentation Manager (GUI)](#presentation-manager-gui)
11. [PM Callback Mechanism](#pm-callback-mechanism)
12. [Text-Mode Console Subsystem](#text-mode-console-subsystem)
13. [NLS (National Language Support)](#nls-national-language-support)
14. [Text-mode compatibility notes](#text-mode-compatibility-notes)
15. [Filesystem I/O Design](#filesystem-io-design)
16. [Module Structure](#module-structure)
17. [Adding a New API](#adding-a-new-api)
18. [Developer Tooling](#developer-tooling) (GDB stub, crash dump, API ring buffer)
19. [Appendix: Development Phases](#appendix-development-phases)
20. [Rust Guest Toolchain](#rust-guest-toolchain)

---

## Background: OS/2 and LX Executables

OS/2 is a 32-bit operating system originally developed by IBM. Its native executable format is **LX** (Linear eXecutable), a successor to the NE format.
LX binaries are typically wrapped in a DOS MZ stub — the file begins with a standard MZ header whose `e_lfanew` field points to the LX header.

OS/2 applications link against system DLLs by **module name** and **ordinal number**.
The primary API module is **DOSCALLS** (file/memory/thread/IPC operations).
GUI applications additionally import from **PMWIN** (window management, message loop) and **PMGPI** (graphics primitives).

The OS/2 API calling convention is `_System` (also known as `APIENTRY`):
arguments are pushed right-to-left on the stack, the return value is in EAX, and the **caller** cleans up the stack.
This is important for Warpine's API thunking, which reads arguments from the guest stack and writes return values to guest RAX.

---

## Architecture Overview

Warpine's execution pipeline has four stages:

```
  Parse (LX)  →  Load (KVM guest memory)  →  Execute (VMEXIT loop)  →  Thunk (API dispatch)
```

1. **Parse** — `LxFile::open()` reads the MZ+LX executable: headers, object table, page map, fixup records, and import tables.
2. **Load** — `Loader::load()` maps the executable's pages into the 256 MB of guest memory and applies its relocations (fixups).
3. **Execute** — `Loader::run_vcpu()` creates a KVM vCPU in 32-bit protected mode and enters the VMEXIT loop.
4. **Thunk** — When the guest calls an OS/2 API, it hits an INT 3 breakpoint at a magic address.
   The resulting `VMEXIT_DEBUG` is caught by the host, which reads arguments from the guest stack, executes the API in Rust, and writes the result back to guest RAX.

For **CLI applications**, the vCPU runs on the main thread. For **PM (GUI) applications**, the SDL event loop runs on the main thread (as required by most windowing systems), and the vCPU runs on a worker thread.

---

## LX Format Parser

**Module:** `src/lx/` (`header.rs` for binary structures, `lx.rs` for orchestration)

The parser handles:

- **MZ stub detection** — Reads the DOS header to find the LX header offset.
- **LX header** — CPU type, OS type, module flags, entry point (EIP object + offset), stack (ESP object + offset), page size, object/fixup table offsets.
- **Object table** — Each object describes a segment: base address, virtual size, flags (readable/writable/executable), and page count. Objects are 1-indexed.
- **Page map** — Maps logical pages to their location in the file (data offset, data size, flags).
- **Fixup records** — Relocations that must be applied when loading. Each record has source offsets (where to patch) and a target:

  | FixupTarget variant | Description |
  |---|---|
  | `Internal { object_num, target_offset }` | Points to an offset within another object |
  | `ExternalOrdinal { module_ordinal, proc_ordinal }` | Import by module + ordinal number |
  | `ExternalName { module_ordinal, proc_name_offset }` | Import by module + procedure name |
  | `InternalEntry { entry_ordinal }` | Points to an entry in the module's entry table |

- **Import table** — List of module names (e.g., `"DOSCALLS"`, `"PMWIN"`, `"PMGPI"`).
- **WE files** (ADR-0179, `src/lx/we.rs`) — Warpine's 64-bit format has the LX layout with signature `WE`.
  `LxFile::parse` refuses one and `LxFile::parse_we` reads one, so no 32-bit path takes a WE file by accident.
  `parse_we` also reads the extension header the reserved word at 0xB0 points to (`WeExtension`:
  CPU level, image base, stack sizes, unwind object), checked by `WeExtension::read`.
  The fixup source type 0x09 (`SOURCE_OFFSET64`, 8 bytes) applies only in WE files (`lx_fixup.rs`).
  `main.rs`'s `format_of` recognises the signature; until long mode exists (ADR-0180), such a program is checked and refused with a message.

Unit tests for the parser live alongside the source in `src/lx/`.

---

## KVM Virtualization Engine

Warpine uses Linux KVM (Kernel-based Virtual Machine) for hardware-accelerated x86 emulation. The setup in `Loader::new()`:

1. **Create VM** — Open `/dev/kvm`, create a VM file descriptor.
2. **Allocate guest memory** — `mmap` 256 MB of anonymous memory (`GUEST_MEM_SIZE`), register it as a KVM memory region at guest physical address 0.
3. **Set up GDT and LDT** — A Global Descriptor Table (2058 entries, ~16 KB at `GDT_BASE` 0x01800000) and the process's LDT (ADR-0134; 4096 entries, 32 KB at `LDT_BASE` 0x01805000, both supervisor-only) are written into guest memory:
   - GDT[0]: null descriptor
   - GDT[1] (selector 0x08): 32-bit code segment — base 0, limit 4 GB, execute/read
   - GDT[2] (selector 0x10): 32-bit data segment — base 0, limit 4 GB, read/write
   - GDT[3] (selector 0x18): FS data segment (TIB pointer)
   - GDT[4] (selector 0x20): 16-bit data alias — base 0, limit 0xFFFF, DPL=0 (used for SS in 16-bit mode)
   - GDT[5] (selector 0x28): 16-bit code alias — base 0, limit 0xFFFF (Far16 thunk entry: `JMP FAR 0x0028:offset`)
   - GDT[6..2053] (selectors 0x30+): 2048 tiled 16-bit **code** descriptors over the first 128 MB — execute/read, DPL 3; for 16:16 far JMP/CALL fixups into a program's code
   - GDT[2054..2056]: ring-0 code, ring-0 data, the TSS (ADR-0113); GDT[2057] (`LDT_SEL`): the LDT's descriptor, loaded into every vCPU's LDTR (`vcpu::ldt_register`)
   - LDT[i] (selector `(i << 3) | 7`, OS/2's tiling, `constants::ldt_selector` / `ldt_flat`):
     the 16-bit tile at `i * 64 KB` — read/write data, DPL 3, accessed bit preset; `Loader::set_ldt_tile` gives the 16-bit thunk tile and an executable object's tiles code descriptors.
     Every 16-bit selector Warpine hands out is one, but the code tiles of 16:16 fixups:
     data fixups, the information segments, `DosFlatToSel`; `DosSelToFlat` takes them and the GDT code tiles.
     `descriptor` / `gdt_entry_base` / `gdt_segment` read either table by the selector's TI bit
4. **Configure vCPU** — Set segment registers (CS=0x08, DS/ES/SS=0x10), enable protected mode (CR0.PE), set EFLAGS, configure debug registers to trap INT 3 (`DR7` with `GD` bit, guest debug via `KVM_GUESTDBG_ENABLE | KVM_GUESTDBG_USE_SW_BP`).

The **VMEXIT loop** in `run_vcpu()` repeatedly calls `vcpu.run()` and matches on the exit reason:

```
loop {
    match vcpu.run() {
        VcpuExit::Debug  → handle breakpoints (API calls, exit trap, callback return)
        VcpuExit::Hlt    → guest halted
        _                → unhandled VMEXIT error
    }
}
```

---

## Guest Memory Layout

All addresses are guest physical addresses (GPA = GVA in Warpine's flat memory model):

| Constant | Value | What it is |
|---|---|---|
| `EXE_AREA_START` – `_END` | `0x10000` – `0x01000000` | Program area (ADR-0094) |
| `MAGIC_API_BASE` / `EXIT_TRAP_ADDR` | `0x01000000` / `0x010003FF` | API thunks / exit trap |
| `PROCESS_TABLES` | `0x01200000` (2 MB) | Supervisor-only: the process's page tables (ADR-0114, 0131) |
| `PAGING_EXTRA_BASE` – `_END` | `0x01400000` – `0x01800000` | Supervisor-only: 256 more paging blocks (ADR-0115) |
| `SYSTEM_AREA_BASE` | `0x01800000` (256 KB) | GDT, LDT (16-bit tiles `((addr >> 16) << 3) \| 7`, ADR-0134), IDT, TIB, PIB, environment, info segments |
| `TIB_BASE` / `PIB_BASE` | `0x01810000` / `0x01811000` | Thread 1's TIB, the PIB |
| `TLM_PAGE` | `0x0181F000` | Thread-local page, mapped per 32-bit thread (ADR-0088) |
| `FS_WINDOW` | `0x01840000` | Each thread's TIB; selector `0x18`'s base (ADR-0110) |
| `RING0_WINDOW` | `0x01841000` | Each thread's TSS and ring-0 stack (ADR-0113) |
| `PAGING_ARENA_BASE` – `_END` | `0x01842000` – `0x02000000` | Supervisor-only: 495 threads' paging blocks |
| `DYNAMIC_ALLOC_BASE` | `0x02000000` | Allocations, up to `DYNAMIC_ALLOC_END` (`0x09800000`, 120 MB); `WARPINE_ASLR=1` (ADR-0125) |
| `PAGING_HIGH_BASE` | `0x09800000` (56 MB) | Supervisor-only: 3584 more paging blocks |
| `PDPT_AREA_BASE` | `0x0D000000` (16 MB) | Supervisor-only: each thread's PDPT in its own page |
| `SHARED_ARENA_BASE` | `0x0E000000` | The session's shared arena (32 MB) |
| `GUEST_MEM_SIZE` | 256 MB | Guest memory |
| `WE_POOL_BASE` / `WE_HIGH_BASE` | `0x40000000` (2.75 GB of pool) / `0x1_00000000` | A WE process's pool (KVM slot 1), mapped only at `WE_HIGH_BASE` (ADR-0187) |
| `WE_EXT_BASE` / `WE_EXT_AREA` | `0x1_00000000` guest-physical (the first 3 GB of frames) / `0x80_00000000` (default 64 GB, max 512 GB) | A WE process's reservation area (its own KVM slot, ADR-0210) |
| `WE_SHARED_BASE` | `0x3_00000000` guest-physical (4 GB) | Graphics memory a WE process shares with its graphics process (a KVM slot, added at first use) |
| `WE_EXT_MORE_BASE` | `0x4_00000000` guest-physical (up to 128 regions of 4 GB) | More frames for it, a KVM slot each; past 64 GB the vCPU's CPUID names the width (ADR-0242) |
| `CALLBACK_RET_TRAP` | `0x010003FE` | PM callback return trap |

The low 64 KB are not present (NULL traps). In the system area:
`GDT_BASE`, `IDT_BASE` (+0xD000), `IDT_HANDLER_BASE` (+0xD800), `TIB_BASE` (+0x10000), `PIB_BASE` (+0x11000), `ENV_ADDR` (+0x12000), `TLM_PAGE` (+0x1F000), `GINFOSEG_ADDR` (+0x20000), `LINFOSEG_ADDR` (+0x30000).

**The system area (ADR-0094).**
- **Why here:** Warpine's own structures used to sit at `0x80000`–`0xBFFFF`, inside the data of any program whose objects reached that far.
  They now lie between the API thunks and the allocator; `const` assertions in `constants.rs` keep the areas apart.
- **Load check:** `lx_loader::check_exe_objects` refuses an EXE whose objects, pages included, leave the program area or overlap, and `load` returns an error (no panic) for a page outside guest memory.
- **Resource objects** (`OBJ_RESOURCE`) are left out of that check; `alloc_zeroed` places them, and the resource table's addresses follow.
- **16-bit code** reaches the TIB, PIB and information segments through the tiled selectors, which cover all 256 MB, so nothing needs them below 1 MB.

#### PIB Layout

The Process Information Block has the following key offsets:

| Offset | Field | Description |
|---|---|---|
| `+0x00` | `pib_ulpid` | Process ID (`PIB_PID_OFFSET`; `SharedState::process_id`) |
| `+0x04` | `pib_ulppid` | Parent process ID (`PIB_PPID_OFFSET`; 0 for the first process) |
| `+0x08` | `pib_hmte` | Module handle |
| `+0x0C` | `pib_pchcmd` | Pointer to command line string |
| `+0x10` | `pib_pchenv` | Pointer to environment block |

The environment block follows OS/2 format: null-terminated `KEY=VALUE` strings, double-null terminated. The command line is stored separately (typically after the environment block) and contains `program_name\0arguments\0`.

#### Entry stack of an executable

`create_initial_vcpu` (`exe_entry_stack`) calls the LX entry point as a C function with four arguments:
`[esp]` the return address (`EXIT_TRAP_ADDR`), `[esp+4]` the module handle (`EXE_MODULE_HANDLE`), `[esp+8]` reserved (0), `[esp+12]` the environment (`pib_pchenv`), `[esp+16]` the command line (`pib_pchcmd`).
This is what Open Watcom's start-up code reads:
`_cstart_` jumps to `__OS2Main( unsigned hmod, unsigned reserved, char *env, char *cmd )` with stack arguments (`bld/clib/startup/a/cstrto32.asm`, `c/main2o32.c`, `h/osmain.h`), and `__OS2MainInit` takes the program name as the string before `cmd` and the arguments as the string after its first NUL (`c/maino32.c`).
DLLs get `_DLL_InitTerm(hmod, flag)` the same way (`[esp+4]`, `[esp+8]`).

Open Watcom snapshots built between about March and 11 August 2026 declared `__OS2Main` "no return", so the compiler left the return address out of its argument offsets and it reads every argument one slot low — the command line from `[esp+12]` (Open Watcom pull request #1649, commit `ce4a86f`; the 16-bit `_OS2Main` had the same fault, #1651).
Such programs fail at start-up on OS/2 itself; under Warpine they run with an empty `argv` and no environment (`getenv` finds nothing).
Warpine does not imitate the fault: `entry_misreads_stack` recognises the broken `__OS2Main` behind the entry `jmp` (`is_shifted_ow_main`:
prologue `55 89 E5 83 EC 08` and the loads `8B 45 10 8B 5D 04 50`) and logs a warning.
`vendor/setup_watcom.sh` warns about such a snapshot and `--refresh` replaces it; rebuild the samples afterwards.
Samples with a child mode still recognise it from `pib_pchcmd`, so a broken `argv` cannot make them start copies of themselves without end. Tests:
`vcpu.rs` `entry_tests`; `samples/argv_test` + `test_argv_and_process_ids` (skipped, with a message, when the sample was built with a broken snapshot).

Guest memory helpers in `src/loader/guest_mem.rs` provide safe access:

- `guest_ptr(offset, len)` — Returns a host pointer to guest memory with bounds checking.
- `guest_read::<T>(offset)` / `guest_write::<T>(offset, val)` — Typed read/write.
- `guest_write_bytes(offset, data)` — Bulk write.
- `read_guest_string(ptr)` — Read a null-terminated C string (max 4096 bytes).
- `guest_slice_mut(offset, len)` — A `GuestSlice`, a host view of guest bytes.
  It holds a raw pointer and a length and gives no `&mut [u8]` or `&[u8]`:
  it copies in and out through its own methods (`fill`, `copy_from_slice`, `to_vec`, `read_exact_from` through a host buffer, `as_mut_ptr` for the libc calls of `tcpip.rs`, `len`, `is_empty`), so two views of the same bytes never alias.

`SharedState` has no `unsafe impl Send / Sync`:
it is `Send + Sync` through its fields (`GuestMemory` carries its own justified impl), and a compile-time assertion (`const _: () = { shareable::<SharedState>() }`) fails the build when a field is neither.

**Paging (ADR-0088, ADR-0131, `paging.rs`).**
Threads run with PAE paging (`CR0.PG`, `CR4.PAE`) and `EFER.NXE` (the vCPU's CPUID gets the NX leaf alone, `kvm_backend::nx_cpuid`).
Each has a paging block of four pages from the paging arena (`alloc_paging_block` / `free_paging_block`, which give and take the CR3 value, `cr3_of_block` / `block_of_cr3`; `SharedState::paging_arena`, `paging_block`; ADR-0113):
the page directory of the first gigabyte (512 entries of 2 MB:
large pages one-to-one, except the program area's, the allocator's and the shared arena's chunks, through the process tables every thread shares, ADR-0114, and the chunk holding `TLM_PAGE` (`TLM_CHUNK`, the system area's, ADR-0094), which leads to the TLM table);
the TLM table, mapping those 2 MB one-to-one except `TLM_PAGE` (entry `TLM_ENTRY`), the FS window and the ring-0 window; the thread's own thread-local page, which `TLM_ENTRY` leads to; and its ring-0 page (ADR-0113).
Its PDPT (`pdpt_of_block`:
entry 0 the block's directory, 1–3 the process's `HIGH_DIRECTORIES` mapping the rest of 4 GB) has a 4 KB page of its own in the PDPT area below the shared arena (`PDPT_AREA_BASE`, 16 MB of supervisor-only large pages, one page per paging block, 4096, written once when the block is allocated), so no PDPT shares a page with anything another thread or the processor uses (ADR-0131);
private allocations end at `DYNAMIC_ALLOC_END` below it.
Every entry is present and writable, but for Warpine's own pages, which are supervisor-only, and the thunks' 2 MB, which are read-only (ADR-0113).
Execute permission (ADR-0131):
`PageAccess` has `ReadExec` / `ReadWriteExec`; `process_pte` sets the XD bit unless the access is executable or `nx_enforced()` is false (`set_nx_enforced`, from `WARPINE_NX` in `main.rs`);
module code objects (`protect_objects`, `PageMap::executable`, also for allocator pages in `apply_pending_allocations`), `PAG_EXECUTE` region pages (`access_of`) and shared blocks with `PAG_EXECUTE` (`ArenaBlock::access_of`) are executable;
among the large pages and the TLM table only the thunks and the IDT stubs (`ring0_code`).
A fetch fault (`PF_ERROR_FETCH`) is never retried on a page that does not allow it (`PageMap::fault`, `arena_fault`), and `seh.rs` reports `XCPT_EXECUTE_ACCESS`.
`setup_vcpu_segments_32bit(vcpu, tib, cr3)` turns paging on for a non-zero block (thread 1's from `create_initial_vcpu`, a created thread's from `DosCreateThread` when its creator runs paged); `end_thread` frees the block (`ThreadMemory::paging`).
The host side follows:
`run_vcpu` sets `guest_mem::set_thread_tlm_backing` (a thread-local) from the vCPU's CR3, and `GuestMemory::ptr_at` sends an access lying wholly inside `TLM_PAGE` to that page, so API calls read and write the calling thread's own words.
Other host threads (the GUI's) have no backing and see the page at `TLM_PAGE` itself.
`DosAllocThreadLocalMemory` / `DosFreeThreadLocalMemory` hand out the area's 32 DWORDs through `SharedState::tlm` (`TlmArea`, a word bitmap plus each block's length).
KVM's `GuestSregs` carries CR3 for this. Security:
the host translates only `TLM_PAGE`, never walking the guest's tables, and accepts a CR3 only as one of the arena's blocks (`valid_block`, checked arithmetic).
Protected memory:
`GuestMemory::write`, `write_bytes` and `slice_mut` refuse writes touching the GDT, IDT and stubs or the paging arena (`guest_mem::protected`, on the address as given, before `TLM_PAGE` is translated), so no API call writes Warpine's structures through a guest's pointer;
`setup_idt`, `alloc_paging_block`, `ensure_process_tables` and `vmem.rs` write them through `system_write` / `system_write_bytes` (ADR-0113 step 5, which also removed the ring-0 paging watch and the repair of thread tables).
`end_by_fault`'s reset drops a half-delivered exception (`VcpuBackend::clear_pending_events`, `KVM_SET_VCPU_EVENTS`) and restores the starting sregs before an exit-list routine runs.
`MMIO_STORM_LIMIT` (1,000 MMIO exits in a row, kicks not counting) ends a thread as a trap, and `finish_mmio` completes every MMIO exit at once (a `KVM_RUN` with `immediate_exit`), since registers changed before KVM completes it are lost.
Crash reports print CR3 and `PagingStatus` (paging off, the thread's own block, or another CR3). Tests:
`paging.rs` unit tests (`protected_memory_takes_only_system_writes`), `samples/paging_abuse_test` (five hostile variants) with `a_guest_cannot_reach_its_paging`, `a_guest_reading_past_its_memory_ends_as_a_trap` and `test_sigterm_during_accesses_past_guest_memory_runs_the_exit_list`.

**Protected memory and the guest's stack (security audit 2026-11-25).**
Besides never writing Warpine's protected memory through a guest address, the host never copies it back:
`guest_read_bytes` (the same as `guest_read_buffer`) refuses a range that touches it, `read_guest_string` ends a string where it begins, and a single-value `guest_read` returns `None` there; Warpine's own reads of its structures (GDT, IDT, process tables, ring-0 frames, the bytes at a fault and the crash dump's) use `system_read`.
Before an API runs, `vcpu_loop` checks that the return address at ESP can be read and that `MAX_HOST_FRAME_BYTES` (an owner-drawing structure and its call, more than a call chain's or a dialog's frame) below ESP can be written (`frame_fits`, which asks `guest_slice_mut`); else the process ends as by a fault (`end_by_exception`), so the frames built later for that call cannot fail.
`setup_exception_dispatch` checks its own 20 bytes and returns false when no handler can run (its callers end the process as an unhandled exception); `drive_unwind` stops an unwind with no room for the next handler's call; `continue_call_chain` skips a call without room.
Every host frame of a call into the guest goes through `vcpu.rs` `push_frame` (window procedures, `WM_CREATE`, `WM_MINMAXFRAME`, `WM_DESTROY`, dialog loops, owner drawing, call chains, DLL initialization, exception and unwind handlers):
past `pm_hook::MAX_FRAME_NESTING` (512) frames on the thread (`frames_allow_a_call`), the frame is still pushed but the guest goes straight to `CALLBACK_RET_TRAP` (`XCPT_RET_TRAP` for a handler) with EAX 0, so the API finishes as if the procedure had returned 0 (`samples/pm_sendnest_test`).

---

## API Thunking Mechanism

This is Warpine's core trick for intercepting OS/2 API calls without modifying the guest binary.

### Setup

During loading, `setup_stubs()` fills the stub area (`STUB_AREA_SIZE`, 48128 bytes) at `MAGIC_API_BASE` with INT 3 (0xCC) instructions.
When the LX loader encounters an import fixup for a known module, `resolve_import()` maps it to a specific address:

| Module | Base Constant | Address formula | Range |
|---|---|---|---|
| DOSCALLS | — | `MAGIC_API_BASE + ordinal` | 0–1023 |
| QUECALLS | — | `MAGIC_API_BASE + 1024 + ordinal` | 1024–2047 |
| PMWIN | `PMWIN_BASE` (2048) | `MAGIC_API_BASE + 2048 + ordinal` | 2048–3071 |
| PMGPI | `PMGPI_BASE` (3072) | `MAGIC_API_BASE + 3072 + ordinal` | 3072–4095 |
| KBDCALLS | `KBDCALLS_BASE` (4096) | `MAGIC_API_BASE + 4096 + ordinal` | 4096–5119 |
| VIOCALLS | `VIOCALLS_BASE` (5120) | `MAGIC_API_BASE + 5120 + ordinal` | 5120–6143 |
| SESMGR | `SESMGR_BASE` (6144) | `MAGIC_API_BASE + 6144 + ordinal` | 6144–7167 |
| NLS | `NLS_BASE` (7168) | `MAGIC_API_BASE + 7168 + ordinal` | 7168–8191 |
| MSG | `MSG_BASE` (8192) | `MAGIC_API_BASE + 8192 + ordinal` | 8192–10239 |
| MDM | `MDM_BASE` (10240) | `MAGIC_API_BASE + 10240 + ordinal` | 10240–12287 |
| LIBUNI | `LIBUNI_BASE` (36864) | `MAGIC_API_BASE + 36864 + ordinal` | 36864–37887 |
| UCONV | `UCONV_BASE` (12288) | `MAGIC_API_BASE + 12288 + ordinal` | 12288–13317 |
| SO32DLL | `SO32DLL_BASE` (13317) | `MAGIC_API_BASE + 13317 + ordinal` | 13317–14335 |
| TCP32DLL | `TCP32DLL_BASE` (14336) | `MAGIC_API_BASE + 14336 + ordinal` | 14336–15359 |
| MOUCALLS | `MOUCALLS_BASE` (15360) | `MAGIC_API_BASE + 15360 + ordinal` | 15360–16383 |
| PMSHAPI | `PMSHAPI_BASE` (16384) | `MAGIC_API_BASE + 16384 + ordinal` | 16384–17407 |
| HELPMGR | `HELPMGR_BASE` (17408) | `MAGIC_API_BASE + 17408 + ordinal` | 17408–18431 |
| PMSPL | `PMSPL_BASE` (18432) | `MAGIC_API_BASE + 18432 + ordinal` | 18432–19455 |
| PMCTLS | `PMCTLS_BASE` (19456) | `MAGIC_API_BASE + 19456 + ordinal` | 19456–20479 |
| WARPINE | `WARPINE_BASE` (20480) | `MAGIC_API_BASE + 20480 + ordinal` | 20480–21503 |

`missing.rs` (ADR-0245) decides what an import finds.
- `find_import` is the one way from a module and an ordinal or name to an address, for fixups and `DosQueryProcAddr` alike.
  For a built-in module `descriptors::builtin_ordinal` finds the ordinal of a name, and `has_call` says whether the program's width has the call:
  `we_exec::route` for WE, the registry and the sub-dispatchers for 32-bit programs.
- What is not found has a reason (`Lack`: of the call, the export or the module). `check_imports` runs before the fixups of every module: it refuses a WE module and names what a 32-bit one lacks.
- `missing_import` gives each missing import of a 32-bit module a thunk of its own past the modules' (`MISSING_BASE`, `MISSING_SLOTS`), and `Imports` in `SharedState` remembers which.
  `vcpu.rs` asks `missing_call` at such a thunk and ends the program; with `calls.missing = "fail"` the dispatcher answers `missing_answer`.
- An ordinal at or past its module's thunks (`builtin_ordinal_limit`: 1024, SOM 4096, DOSCALLS and PMWP 1023) is no call, so that it cannot reach another module's.

The 16-bit thunks are bounded the same way (`far16::thunk_offset_16`:
QUECALLS 64, PMSHAPI / OS2SM 128, the others 1024); an import past them goes to the unknown-call trap.

A new module takes the next 1024-ordinal slot, an entry in `constants::module_base` (which `resolve_import` and the name lookup use) and grows `STUB_AREA_SIZE`; the compile-time asserts in `constants.rs` keep each range 1024 wide, the area below `DYNAMIC_ALLOC_BASE` and addressable by the 16-bit thunk tile's offsets.
Every place that lists the modules must follow:
`resolve_import` (`descriptors.rs`), the range of the previous last module in `api_dispatch.rs`, `vcpu.rs` (Pascal argument pop) and `api_trace.rs`, `lx_loader.rs` `BUILTIN_MODULES`,
`stubs.rs` `BUILTINS` (`DosLoadModule`), `lx_link.rs`, `gen_api.rs` (`MODULES`, `base_const` / `upper_const`, `resolve_const`, the `check` / `validate-doc` module lists) and `targets/os2api.def`.

The fixup is patched so the guest's `CALL` instruction targets the appropriate stub address.

### Interception

When the guest executes `CALL [api_stub]`:
1. The CPU pushes the return address and jumps to `MAGIC_API_BASE + offset`.
2. The INT 3 at that address causes a `VMEXIT_DEBUG`.
3. The host reads RIP from vcpu registers, computes `ordinal = RIP - MAGIC_API_BASE`.
4. `handle_api_call()` dispatches to the appropriate handler based on ordinal range.
5. The handler reads arguments from the guest stack using the `_System` calling convention:
   ```
   arg1 = guest_read::<u32>(ESP + 4)
   arg2 = guest_read::<u32>(ESP + 8)
   ...
   ```
6. The handler executes the API logic on the host side and returns a result.
7. The host writes the result to guest RAX and advances RIP past the INT 3.
8. The vCPU resumes and the guest continues execution.

---

## OS/2 API Emulation

### DOSCALLS (src/loader/doscalls.rs)

The primary OS/2 API module. Implemented functions:

| Category | Functions |
|---|---|
| **File I/O** | DosOpen, DosClose, DosRead (including stdin), DosWrite, DosSetFilePtr, DosDelete, DosMove, DosCopy, DosQueryPathInfo, DosQueryFileInfo, DosSetFileInfo, DosSetFileMode, DosSetPathInfo, DosQueryHType, DosQueryFHState, DosSetFHState, DosQueryFSInfo, DosQueryFSAttach, DosQueryVerify, DosSetVerify, DosEditName |
| **Directory** | DosCreateDir, DosDeleteDir, DosFindFirst, DosFindNext, DosFindClose, DosSetCurrentDir, DosQueryCurrentDir, DosQueryCurrentDisk, DosSetDefaultDisk |
| **Memory** | DosAllocMem, DosFreeMem, DosAllocSharedMem, DosGetNamedSharedMem, DosGetSharedMem, DosGiveSharedMem, DosSetMem, DosQueryMem, DosSubSetMem, DosSubAllocMem, DosSubFreeMem, DosSubUnsetMem |
| **Threading** | DosCreateThread, DosSleep, DosWaitThread, DosGetInfoBlocks, DosEnterCritSec, DosExitCritSec |
| **Timers** | DosAsyncTimer, DosStartTimer, DosStopTimer |
| **Modules** | DosLoadModule, DosFreeModule, DosQueryModuleHandle, DosQueryProcAddr, DosQueryModuleName, DosSearchPath |
| **Process** | DosExecPgm, DosWaitChild, DosKillProcess, DosQueryAppType, DosExit, DosExitList, DosSetPriority (`priority.rs`) |
| **Sessions** (SESMGR) | DosStartSession, DosSelectSession, DosSetSession, DosStopSession (`sessions.rs`) |
| **Semaphores** | DosCreateEventSem, DosCloseEventSem, DosPostEventSem, DosWaitEventSem, DosOpenEventSem, DosResetEventSem, DosQueryEventSem, DosCreateMutexSem, DosCloseMutexSem, DosRequestMutexSem, DosReleaseMutexSem, DosOpenMutexSem, DosQueryMutexSem, DosCreateMuxWaitSem, DosOpenMuxWaitSem, DosCloseMuxWaitSem, DosWaitMuxWaitSem, DosAddMuxWaitSem, DosDeleteMuxWaitSem, DosQueryMuxWaitSem |
| **Queues** | DosCreateQueue, DosOpenQueue, DosWriteQueue, DosReadQueue, DosCloseQueue, DosPurgeQueue, DosQueryQueue |
| **Pipes** | DosCreatePipe, DosCreateNPipe, DosConnectNPipe, DosDisConnectNPipe, DosPeekNPipe, DosTransactNPipe, DosCallNPipe, DosWaitNPipe, DosQueryNPHState, DosSetNPHState, DosQueryNPipeInfo, DosSetNPipeSem, DosQueryNPipeSemState, DosOpen of `\PIPE\…` |
| **System** | DosQuerySysInfo, DosGetDateTime, DosSetDateTime, DosQueryCp, DosQueryCtryInfo, DosQueryDBCSEnv, DosMapCase, DosQueryCollate, DosDevConfig, DosDevIOCtl |
| **Audio** | DosBeep (real sine-wave tones via MMPM/2 beep_tone) |
| **Stubs** | DosDebug, DosShutdown, DOS16REQUESTVDD, DosFSCtl (`STUB_ORDINALS` in `api_registry.rs`) |

All blocking operations (DosSleep, DosWaitEventSem, DosRequestMutexSem, DosWaitMuxWaitSem, DosReadQueue, DosWaitThread) check `Loader::shutting_down()` in 100 ms intervals to ensure clean shutdown:
true once `exit_requested` is set, and on every thread but the exit-list thread while an exit list runs.
They also check `Loader::interrupted()` (a signal for thread 1, a killed thread; see "Interrupting blocking calls").

#### Timers (src/loader/dostimer.rs)

`DosAsyncTimer` / `DosStartTimer(msec, hsem, phtimer)` start one host thread per timer (`run_timer`), registered in `SharedState::dos_timers` (`DosTimerTable`, at most `MAX_DOS_TIMERS` = 64 → `ERROR_TS_NOTIMER`; handles from `0x00010001`, never 0).
The thread sleeps on its `TimerStop` (the `WinStartTimer` stop signal) until the next deadline `start + k × interval` — no drift, no busy waiting, at most `EXIT_POLL` (100 ms) at a time so it sees `exit_requested` — and then posts the event semaphore like `DosPostEventSem` (post counts add up).
The interval is rounded up to whole `DOS_TIMER_TICK_MS` (32 ms) clock ticks, at least one; `DosQuerySysInfo(QSV_TIMER_INTERVAL)` reports that tick as 320 (tenths of a millisecond).
The semaphore must be a shared event semaphore (`SemaphoreManager::is_shared_event`: `DC_SEM_SHARED` or named) or the call fails with `ERROR_TS_SEMHANDLE`.
A one-shot timer leaves the table once it has posted, a timer whose semaphore was closed ends by itself, `DosStopTimer` wakes and removes the thread (`ERROR_TS_HANDLE` for unknown or finished handles), and `request_process_exit` stops every timer.

#### DosSearchPath and DosQueryModuleName (src/loader/modpath.rs)

`DosSearchPath` splits the path (`split_path`:
`;`, `"…"` quotes a `;`, empty elements dropped, at most 256), puts `.` first for `SEARCH_CUR_DIRECTORY`, reads the path from the environment block (`env_value`, bounded to 64 KB) for `SEARCH_ENVIRONMENT`, and tries each element through the `DriveManager` like `DosOpen`:
`resolve_path` (elements that do not resolve are skipped), then `query_path_info` (files only) or, for a name with `*` / `?`, `find_first` with hidden / system files.
The result is `qualify`d (`X:\DIR\NAME`, `.` / `..` removed, the caller's spelling of the name, wildcards kept) and written only when it fits `cbBuf` with its NUL (`ERROR_BUFFER_OVERFLOW`).
`DosQueryModuleName` names module handle 0 — the handle Warpine gives the executable (`EXE_MODULE_HANDLE`) — as its command-line name `os2_exe_path()` (`C:\NAME.EXE`, also used by `setup_guest`), a loaded DLL by the OS/2 path `load_set.rs` records (`DllManager::set_module_path`, dropped by the last `DosFreeModule`; `dll_os2_path`:
beside the executable → `C:\FILE`, on a drive → `DriveManager::host_to_os2_path` (canonicalised), else `C:\OS2\DLL\FILE`), and a built-in module loaded with `DosLoadModule` as `C:\OS2\DLL\NAME.DLL`; a name that does not fit `cbName` is `ERROR_BAD_LENGTH`.

#### Memory suballocation (src/loader/suballoc.rs)

`SharedState::suballoc` (`SubAllocTable`) keeps every pool on the host, keyed by its base address:
size, `DOSSUB_SPARSE_OBJ`, attach count and a merged free list (`BTreeMap` start → length).
Nothing is read from or written to the pool's memory except the block address `DosSubAllocMem` returns, so a guest cannot corrupt the bookkeeping; the first 64 bytes (`DOSSUB_CONTROL_SIZE`, OS/2's control information) stay unused so that the documented limits hold (pool ≥ 72 bytes, block ≤ pool − 64).
Sizes round down (pool) or up (blocks) to 8 bytes; blocks come first fit, lowest address; a free that overlaps free space is `ERROR_DOSSUB_OVERLAP`. Bounds:
pools lie inside guest memory and do not overlap, at most `MAX_SUBALLOC_POOLS` (1024) pools and `MAX_FREE_RANGES` (65536) free ranges per pool (`ERROR_NOT_ENOUGH_MEMORY`).
`DOSSUB_SPARSE_OBJ` is only recorded (Warpine commits everything) and `DOSSUB_SERIALIZE` changes nothing (every call holds the table lock).
`DosFreeMem` calls `SubAllocTable::forget_range` with the freed block (`MemoryManager::free_block` returns its size), so a pool whose memory is freed without `DosSubUnsetMem` does not stay registered and block a new `DOSSUB_INIT` there (lock order:
`mem_mgr`, then `shmem_mgr`, then `suballoc`, each released before the next). The module comment lists the error-code choices.
The bookkeeping itself is `suballoc_table.rs` (no I/O; fuzzed as `suballoc_table`). **Shared pools** (ADR-0133):
`Loader::with_pools` sends a pool in the shared arena to `SharedState::with_shared_pools`, which runs inside `with_arena_tables` (the shared-memory table's lock, with the session's `SessionTables`):
it reads the `suballoc` table (`SubAllocTable::parse`, bounded by `MAX_SHARED_TABLE_BYTES`; malformed = empty), sweeps attaches of processes not live and pools not inside a live block, runs the call with the caller's OS/2 id and a test that the pool lies in a block the caller holds, and writes the table back when it changed.
Attaches are a `BTreeMap` of OS/2 id → count (private tables use id 0).
`with_arena_tables` calls `suballoc::forget_shared_pools` for the blocks it frees, under the same lock.
Without a session (the arena not shared) the process's own table is used. Tests:
`shared_pools_count_attaches_per_process`, `shared_pools_are_bounded`, `the_shared_table_round_trips_and_rejects_junk`; `shmem_test`.

### MMPM/2 (src/loader/mmpm.rs)

Multimedia Presentation Manager/2 APIs. Dispatched at `MDM_BASE` (10240) + ordinal:

| Ordinal | Function | Notes |
|---|---|---|
| 1 | `mciSendCommand` | Structured MCI command (MCI_OPEN, MCI_CLOSE, MCI_PLAY, MCI_STOP, etc.) |
| 2 | `mciSendString` | Text-string MCI command (`"open waveaudio alias wave1"`) |
| 3 | `mciGetErrorString` | The text of an MCI error code (`mmpm_errtext.rs`) |
| 10 / 11 | `mciSetSysValue` / `mciQuerySysValue` | The `MSV_*` system values (`MmpmManager::sys`, `MciSysValues`) |
| 16 | `mciGetDeviceID` | The device opened under an alias |

The ordinals are those of Open Watcom's `mmpm2.lib`, which has no MDM 4. `mmpm_errtext.rs` holds the text of every `MCIERR_*` code of `<meerror.h>`: the code's name in words, since IBM's message texts are not public (`mci_error_text`).

`DosBeep` (DOSCALLS ordinal 286) is also routed through `mmpm::beep_tone()`, which generates a sine-wave tone at the requested frequency and blocks for its duration.

`MmpmManager` tracks open waveaudio devices (with their alias, decoded PCM, position, volume and playing voice).
Constants and parameter-block layouts (`MCI_OPEN_PARMS`, `MCI_PLAY_PARMS`, `MCI_SET_PARMS`, `MCI_STATUS_PARMS`), message numbers, `MM_MCINOTIFY` (0x0500) with its notify codes, and the `MCIERR_*` codes (base 5000) follow the toolkit headers `<mcios2.h>` / `<meerror.h>`.
WAV files are decoded in Rust (`parse_wav`: uncompressed 8/16/24/32-bit PCM and 32-bit float; compressed formats are refused).

**Audio output** (`src/gui/audio.rs`). SDL3 audio belongs to the main thread:
in the safe sdl3-rs API the `Sdl` context is created there and `AudioSubsystem` / `AudioStream` are neither `Send` nor `Sync`.
So the API threads never call SDL: they hand PCM data and its channel levels to `SharedState::audio` (`AudioService`) and get a voice number back.
The main-thread loop (the PM desktop) owns an `SdlAudio`, attached at renderer creation, before the guest starts; each loop pass drains the commands into SDL audio streams (which convert to the device format and apply the gain) and reports how much of each voice is still queued.
`MCI_WAIT` and `DosBeep` block on the service until the voice ends, `MCI_NOTIFY` watcher threads wait on it with a cancel flag, and `MCI_SET` volume changes reach the playing voice.
While voices play, the PM loop waits at most `AUDIO_PUMP_INTERVAL` (10 ms).
Without a main-thread loop (a text program on streams) no backend is attached and audio is silent.

A backend feeds each voice in chunks of `FEED_AHEAD` (200 ms), scaled by `channel_factors` at the levels of the moment, so a level change is heard within a chunk (`SdlVoice::feed`).
`src/gui/audio_capture.rs` is the capture backend:
with `WARPINE_AUDIO_CAPTURE=DIR`, `main.rs`'s `confine` starts a thread running `audio_capture::run`, which marks the service captured (no `SdlAudio` opens a device then), takes its commands every 10 ms and writes what each voice has played by then through a `Sink`, `WavFiles` (`DIR/<pid>-<voice>.wav`, its header kept up to date); `step` is unit-tested with a recording sink and simulated times.

Recording runs the other way. `AudioService::start_recording` makes a `gui/audio_record.rs` `Recording`.
When `WARPINE_AUDIO_SOURCE` was read in `main.rs`'s `load_audio_source` (before Landlock), the recording comes from that file, converted by `convert_range` as time passes (`Recording::take`).
Otherwise it is an `AudioCommand::Record` for `SdlAudio`, whose recording stream the pump reads into `push_recorded`. `loader/mci_record.rs` is the MCI side.
`MCI_RECORD` puts a `DeviceRecording` on the `MciDevice`, and `pull` brings what was recorded into the device's samples (inserted or written over, bounded) whenever the program asks about the device:
status, stop, play, save, or a waiter's 20 ms loop for `MCI_WAIT` / `MCI_NOTIFY`. `MCI_SAVE` writes `wav_file` through the drives.

### PMWIN (src/loader/pm_win.rs, pm_*.rs)

Window management APIs — the ordinals are in the reference manual including WinInitialize, WinCreateMsgQueue, WinRegisterClass, WinCreateStdWindow, WinGetMsg, WinDispatchMsg, WinSendMsg, WinPostMsg, WinDefWindowProc, WinBeginPaint, WinEndPaint, WinMessageBox, WinStartTimer, WinStopTimer, clipboard operations, and dialog support.

`Loader::pmwin_with` only dispatches:
an arm names its call in a comment (tests read `N => {` and that line), reads the arguments, and calls a `win_…` method in the module of its subject:
making windows `pm_create.rs`, their text, focus and words `pm_window.rs`, frames `pm_frame.rs`, painting `pm_paint.rs`, message queues `pm_msgqueue.rs`, posting and sending `pm_message.rs`, sends between threads `pm_send.rs`,
the focus and the active frame `pm_focus.rs`, the system-modal window and physical input `pm_sysmodal.rs`, the default window procedure `pm_defproc.rs`, menus `pm_menu.rs`, dialogs `pm_dialog.rs`, timers `pm_timer.rs`,
system values `pm_sysvalue.rs`, code pages `pm_codepage.rs`.
A call of a few lines may stay in its arm. The helpers other modules' tests make calls with (`call_pmwin`, `write_stack`, …) are in `pm_win::tests`.

#### Built-in window class atoms (MAKEINTATOM encoding)

OS/2 PM identifies built-in window classes (`WC_BUTTON`, `WC_STATIC`, etc.) via numeric atoms encoded as **`MAKEINTATOM(n) = 0xFFFF0000 | n`**, *not* as bare integers.  The Open Watcom `<pmwin.h>` header defines them as:

```c
#define WC_FRAME        ((PSZ)0xFFFF0001L)
#define WC_COMBOBOX     ((PSZ)0xFFFF0002L)
#define WC_BUTTON       ((PSZ)0xFFFF0003L)
#define WC_MENU         ((PSZ)0xFFFF0004L)
#define WC_STATIC       ((PSZ)0xFFFF0005L)
#define WC_ENTRYFIELD   ((PSZ)0xFFFF0006L)
#define WC_LISTBOX      ((PSZ)0xFFFF0007L)
#define WC_SCROLLBAR    ((PSZ)0xFFFF0008L)
#define WC_TITLEBAR     ((PSZ)0xFFFF0009L)
#define WC_MLE          ((PSZ)0xFFFF000AL)
#define WC_SPINBUTTON   ((PSZ)0xFFFF0020L)
#define WC_CONTAINER    ((PSZ)0xFFFF0025L)
#define WC_SLIDER       ((PSZ)0xFFFF0026L)
#define WC_VALUESET     ((PSZ)0xFFFF0027L)
#define WC_NOTEBOOK     ((PSZ)0xFFFF0028L)
```

The `pszClass` argument to `WinCreateWindow` (ordinal 909) arrives as a 32-bit guest integer.  `resolve_class_atom()` in `pm_create.rs` maps these MAKEINTATOM values to canonical Rust strings (`"WC_BUTTON"`, `"WC_LISTBOX"`, etc.)
which are stored in `OS2Window::class_name`.  The corresponding `WC_*_ATOM` constants in `constants.rs` must always use the `0xFFFF000x` format.

> **Pitfall:** Bare integers (`WC_BUTTON = 3`) look plausible but are *wrong* — the compiler emits `0xFFFF0003` in the binary.  Using bare integers causes `read_guest_string` to be called on an invalid address, returning an empty class name, and making the renderer unable to identify or draw any built-in control.

`WinSendMsg` routes to `dispatch_builtin_control()` (in `mod.rs`) for any window whose `pfn_wp == 0` (i.e., a built-in class with no user-registered procedure).  Currently handled messages:

| Message | Value | Action |
|---|---|---|
| `LM_INSERTITEM` | `0x0161` | Appends or inserts a string into `OS2Window::listbox_items` |
| `LM_QUERYITEMCOUNT` | `0x0160` | Returns `listbox_items.len()` |

**Note on `LM_*` values:** The Open Watcom headers define `LM_INSERTITEM = 0x0161` and `LM_QUERYITEMCOUNT = 0x0160`.  Older SDK documentation and some headers show `0x0150`/`0x0151` — those are incorrect for OS/2 Warp 4.

### PMGPI (src/loader/pm_gpi.rs)

Graphics Primitive Interface: presentation spaces, colours and mixes, lines, boxes, arcs, area patterns, line widths, text and fonts, read-back, and — in `pm_bitmap.rs` — device contexts, bitmaps and bit-block transfers.

- **A drawing call goes one way** (ADR-0250):
  its handler reads and checks it into an `Element` (`pm_element.rs`), and `Loader::element` keeps that in the open segment, carries it out, or both.
  A new call that makes drawing orders is a new `Element` and an arm of `carry_out_element`; it never draws from its handler.
- **Segments:** `pm_segstore.rs` holds them (chain, limits), `pm_segment.rs` opens, draws and calls them, `pm_drawctl.rs` has the draw controls, preserved values and the thread that is drawing.
- **`pm_gpi_rules.rs`** holds what the Reference says of every call alike: the value it fails with, and where it may not be made.
- **Attributes** are in `pm_attrs.rs`, markers in `pm_marker.rs`, images and flood fills in `pm_image.rs`, colour tables in `pm_color.rs`, identifiers in `pm_setids.rs`, the clipping queries in `pm_region.rs`.
- **Errors:** a stable call answers only those `targets/call_errors.toml` has for it; a debug build stops at another (`table_checks.rs`).

Arc geometry and the pattern table are in `pm_shapes.rs`. How drawing reaches the screen: "Rendering Pipeline" below.
Presentation-space state (`GpiSavePS` / `GpiRestorePS` / `GpiResetPS`, attribute bundles, `GpiQueryPS` / `GpiSetPS`) is in `pm_psstate.rs`, the transform and coordinate calls in `pm_coords.rs` and their pure matrix maths in `pm_xform.rs`.

---

### Sockets (SO32DLL / TCP32DLL)

`tcpip.rs` maps the BSD socket calls onto Linux sockets. OS/2's TCP/IP uses BSD numbering for socket options (toolkit `<sys/socket.h>`:
`SOL_SOCKET` 0xFFFF, `SO_REUSEADDR` 4, `SO_TYPE` 0x1008, …), which `linux_sockopt` translates; options whose value has the same layout on both sides (an `int`, `struct linger`, `in_addr`, `ip_mreq`, `ipv6_mreq`:
`SOL_SOCKET`'s, `IPPROTO_IP`'s, `IPPROTO_IPV6`'s) pass as they are, and `linux_sockopt_value` marks the timeouts, whose `timeval` `timeval_from_guest` / `timeval_to_guest` convert (`TimevalWidth`:
8 bytes for a 32-bit program, 16 for a WE one; `set_socket_option` / `get_socket_option` take it); others fail with `SOCENOPROTOOPT` (ADR-0181).
Every call passes Linux the length of the host buffer Warpine actually copied, never the guest's claimed length (`setsockopt` values are at most `MAX_SOCKOPT_LEN`).
`select` reads the OS/2 TCP/IP count-and-array `fd_set` (Open Watcom `<types.h>`), as does any socket number (they run from 1, ADR-0183); `bsdselect` (SO32DLL 32) reads BSD bit masks (`so_bsdselect`, `read_bsd_mask` / `write_bsd_mask`); see "Socket select (ADR-0041)".

`VfsBackend::open_host_file` (ADR-0009) opens a drive's file beneath its root for host I/O (`HostOpen::Read` / `Write { append }`; `DriveManager::open_host_file` checks a write with `check_guest_change`):
CMD's `TYPE`, redirection and joins use it; `ModuleFile::OnDrive` loads a drive's DLL or program through `read_whole_file`, its host path for the debugger only; `copy_between` streams a copy between drives through the two backends.
`bus::launcher::package_files` lists `C:\WARPINE\APPS` through a drive manager and `provider_in` reads each package with the caller's reader; `program_in_package` checks that a `.WAP`'s canonical path is the file `open_host_file` opened (device and inode).

`sockaddr.rs` (ADR-0181) converts every socket address between the guest's and the host's:
`from_guest` reads either layout (BSD 4.3's 16-bit family, or BSD 4.4's `sa_len` and 8-bit family, told apart by the second byte), `AF_INET` (16 bytes) or `AF_INET6` (24 for the guest, 28 bytes, 24 without the scope), into the host's `sockaddr_in` / `sockaddr_in6`; `to_guest` writes a host address back in a layout.
`Loader::read_sockaddr` (bind, connect, sendto, sendmsg) records the process's first layout in `SocketManager::layout`, and `write_sockaddr` / `guest_sockaddr` (accept, recvfrom, recvmsg, getsockname, getpeername, the ping socket's sender) use it.
`check_socket_kind` gives the host's family. It is self-contained (libc only), so the `resolver` fuzz target includes it (kind 8:
a length byte, then the address; a round trip through both directions). Tests:
the module's own, `bsd44_sockaddrs_bind_and_come_back_in_their_layout`, `ipv6_datagrams_over_loopback` (skipped without `::1`), and `samples/socket44_test` (built with Open Watcom's own headers; `bsd44_sockaddrs_from_open_watcoms_headers`).

`sock_io.rs` (ADR-0251) is a program's socket, `Sock`: a host descriptor that never blocks, and what the program chose for it (`Modes`: blocking, `SO_RCVTIMEO`, `SO_SNDTIMEO`, `SO_RCVLOWAT`).
`Sock::retry` is the one way a call waits:
the host call is made, and while it would block and the program's call waits, `poll` in slices of 100 ms, with what ends a wait (`Waiting::ends`:
a signal, `so_cancel`, `soclose`, the process's end) looked at in between.
The socket table holds `Arc<Sock>`s, so that a descriptor closed by another thread is not given out again while a call uses it.
`sock_errors.rs` holds each thread's `sock_errno` and `h_errno`.

`netdb_records.rs` (ADR-0181) builds the resolver's records whole in host memory, laid out at the guest address they go to:
`hostent_image` (the record, the alias and address pointer lists, the addresses, the strings; at most `MAX_HOSTENT_ADDRS` addresses first, the name cut and aliases left out to fit).
`Loader::write_hostent` writes it into the scratch buffer's 1 KB hostent region (`SCRATCH_HOSTENT_SIZE`); `host_lookup` (in `tcpip.rs`) asks the host's `getaddrinfo` for a name's canonical name and every address of a family; `resolver::hosts_entry_v4` / `hosts_names_by_addr` give a hosts file's.

`tcpip_icmp.rs` serves a refused raw ICMPv6 socket with an ICMPv6 ping socket too (`open_ping_socket6`, `receive6`; `icmp6_message` puts the program's echo identifier back with an RFC 1624 checksum update, since ICMPv6's covers a pseudo-header; `PingSocket::v6`), and `Loader::ping_datagram` gives either kind's sender as the guest's sockaddr.
Tests:
`an_icmpv6_reply_gets_the_programs_identifier`, `a_raw_icmpv6_socket_pings_the_ipv6_loopback`, and `PING.EXE -6` in `ping_built_from_rust_pings_the_loopback_address`.

`netif.rs` (ADR-0181) answers the interface list:
`interface_ioctl` (requests by group `'i'` and number, the `OSIOCGIF*` ones marked for BSD 4.3 sockaddrs), `host_interfaces` (`getifaddrs`, IPv4, at most `MAX_INTERFACES`), `os2_flags` (Linux's `IFF_*` as `net/if.h`'s; `IFF_MULTICAST` moves), `ifconf_entries` / `ifreq_value` / `find`; `Loader::net_interface_ioctl` in `tcpip_util.rs` reads and writes the guest's `ifconf` / `ifreq`.
Tests: its own, `ioctl_gives_the_interface_list`, `c_socket_test` and `socket44_test`.

`netstat.rs` (ADR-0182) gives TCPIP32's `os2_ioctl` the kernel's tables:
`parse_net_dev` / `parse_net_arp` / `parse_net_route` read `/proc/net`'s text (bounded, interface names checked before they name a `/sys/class/net` path), `ifmib_image` / `arp_image` / `rtentries_image` build Open Watcom's packed records within the room given, and `host_if_stats` / `host_arp` / `host_routes` read the host.
It needs no other Warpine module, so the fuzz target `net_tables` builds it alone; tests: its own, and `os2_ioctl_gives_the_kernels_tables` in `tcpip32.rs`.

`tcpip_addrinfo.rs` (ADR-0181) holds RFC 3493's calls (TCP32DLL 104–109):
`resolve` (a `Question` answered from `%ETC%\HOSTS`, its addresses asked numerically, or the host's `getaddrinfo`, as guest `AddrInfo`s;
pure but for the host call), `pton` / `ntop`, `host_getnameinfo`, the flag and error translations (`host_ai_flags`, `host_ni_flags`, `guest_eai`), and the `Loader` calls;
`write_addrinfo_chain` builds the chain with `netdb_records::addrinfo_image` (32 bytes a record with 4-byte pointers, 48 with 8-byte ones for TCPIP64) in one allocation recorded in `SocketManager::addrinfo_chains`, which `freeaddrinfo` checks.
Tests:
its own (numeric answers, HOSTS before the host, the calls into guest memory) and `samples/c_socket6_test` (`ipv6_and_getaddrinfo_from_gcc` (and `_clang`)).

`tcpip64.rs` (ADR-0181) is TCPIP64, WE programs' sockets:
`CALLS` (ordinal, name, argument count, pointer mask, `Ret::Int` or `Ret::Ptr`) and `Loader::tcpip64_call`, which runs the SO32DLL handlers with `TimevalWidth::Bits64` / `PtrWidth::Bits64` where records differ,
and its own `poll` (`poll_in_slices`, shared with `select`), `ioctl` (no interface list), `if_nametoindex` / `if_indextoname` (`netif::host_interface_indexes`, `getifaddrs`' link-layer entries) and `sock_errno` (the raw BSD number).
`we_exec.rs` sends a TCPIP64 ordinal there before the generated table, reading its System V arguments with the call's mask and widening the result (`we_return_raw`); the registry has entries for the compat chart and tracing (`tcpip64_<name>`), and `gen-we-calls` leaves SO32DLL, TCP32DLL and TCPIP64 out of `WE_CALLS` (`SOCKET_MODULES`).
The stub area grew by its slot to 30720 (`STUB_AREA_SIZE`). Tests:
its own, the descriptors' and trace's module bounds, and `samples/we_socket_test` (`we_sockets_through_tcpip64_from_gcc` (and `_clang`)).

`tcpip32.rs` (ADR-0182) is TCPIP32, TCP/IP 4.21's module (Open Watcom's `tcpip32.lib`, LIBCx):
`CALLS` (ordinal, `tcpip32.lib`'s name, the def's `tcpip32_<name>` — the def maps each name to one module —, and `Serve::So(n)` / `Tcp(n)` / `Own`); `api_registry::find` follows `forwarded` to the SO32DLL / TCP32DLL entry, and `api_dispatch` calls `tcpip32_enter` first (the process's sockaddr layout becomes BSD 4.4's).
Its own calls (`set_errno`, `__TCPFDIsSet`, `inet_aton`) are registry entries under TCPIP32.
`ordinals_match_open_watcoms_import_library` reads the vendored `tcpip32.lib`'s OMF import records and holds the table to them.
A new TCPIP32 call is a `CALLS` row, a def row, a trace arm and, for `Own`, a registry entry.

`tcpip_util.rs` holds the network utility routines that need no network (their pure parsers — addresses and RFC 1035 names — in `inet_names.rs`, which the `resolver` fuzz target builds alone) — `inet_addr` / `inet_network` (decimal,
octal and hex parts, the `a.b` / `a.b.c` forms), `inet_ntoa` (a per-process guest buffer, `SocketManager::ntoa_addr`), `inet_makeaddr` / `inet_lnaof` / `inet_netof` by address class, the byte swaps,
`dn_comp` / `dn_expand` / `dn_skipname` / `dn_find` (RFC 1035 labels and pointers;
pointers must go backwards, so a loop ends; `dn_comp` compresses against its `dnptrs` list with `resolver::compress_name`), `_getshort` / `_getlong` / `putshort` / `putlong`, and the protocol database (`PROTOCOLS`:
ip, icmp, tcp, udp; a `protoent` in `SocketManager::protoent_addr`) — and SO32DLL's `ioctl` (`FIONBIO`, `FIONREAD`, `SIOCATMARK`, matched by group and number so the BSD 4.3 and 4.4 encodings both work), `readv` and `writev` (at most `MAX_IOVEC` vectors and `MAX_SOCKET_BUF` bytes, one `recv` / `send`).
Their ordinals are Warpine's own (ADR-0123): SO32DLL 50–52, TCP32DLL 50–71.

`resolver.rs` (TCP32DLL 13–54) holds the pure parts of the host and network databases and the resolver:
`parse_hosts_entries` (IPv4 and IPv6; `parse_hosts` / `parse_hosts_names` keep the IPv4 ones, `hosts_addresses` every address of a name), `host_addresses` (every address the host gives), `parse_networks` and `parse_resolv_conf` (bounded:
`MAX_DB_FILE`, `MAX_DB_ENTRIES`, `MAX_DB_NAME`), `make_query` (RFC 1035 header and question through `pack_name`), `answer_status`, `search_names`, and `exchange` (UDP to each server in turn, two rounds, replies matched by source and id, each server waited for at most `SERVER_WAIT` in all whatever arrives meanwhile; tested against a local fake server, also one sending wrong ids without end).
Query ids come from `random_query_id` (std's randomly keyed hasher).
`tcpip_util.rs`'s `net_*` calls read the host's files each time and write records through `write_hostent_to_scratch` / `write_netent_to_scratch` into `SocketManager`'s scratch buffer:
one 256-byte region each for the hostent, servent and netent (`SCRATCH_*`), names cut to their region.

### Profiles (PMSHAPI, src/loader/profile.rs + pmshapi.rs)

`profile.rs` is the pure model:
a `Profile` holds applications, each with keys and byte values, in insertion order; names are the guest's bytes (never decoded) and compared case-sensitively.
Deleting the last key of an application removes the application.
`name_list` builds the double-NUL-terminated lists the enumerating calls return; `parse_profile_int` is `PrfQueryProfileInt`'s conversion (optional `-`, digits up to the first other character).

The real OS/2 INI binary layout is not documented by IBM, so Warpine stores profiles in its own text format, ASCII and binary-safe:

```text
; warpine-profile 1
["PrfTest"]
"Greeting" = "hello\0"
"Blob" = "\0\x01\x02\xff\"\0"
```

Names and values are quoted byte strings (`\\`, `\"`, `\0`, `\t`, `\n`, `\r`, `\xHH`; other printable ASCII as is).
A file without the first line — for example a real binary INI a program ships — is `StoreError::Corrupt` rather than misread.
Files are read and written through the VFS backend of their drive (`load` / `save` / `exists`:
sandboxed like `DosOpen`; at most `MAX_PROFILE_FILE` bytes read), and a save writes `NAME.~wp` next to the file and renames it over it, so a profile is never half-written.

`pmshapi.rs` holds the `Prf*` handlers and `ProfileTable` (`SharedState::profiles`, locked before `drive_mgr`):
`HINI_USERPROFILE` is `C:\OS2\OS2.INI`, `HINI_SYSTEMPROFILE` `C:\OS2\OS2SYS.INI` (`C:\OS2` is created on the first write), `HINI_PROFILE` reads both (user first) and writes the user profile; `PrfOpenProfile` handles start at `FIRST_PROFILE_HANDLE` and map to an absolute OS/2 path.
Every call loads the file again and every change saves it, so several processes sharing a profile see each other's writes.
Guest strings are read as raw bytes with `prf_string` (bounded by `MAX_PROFILE_VALUE`, NULL → `None`, unterminated → `PMERR_INVALID_PARM`); every output goes through `guest_write_bytes`, and only as many bytes as the guest's buffer size and the data allow.
Failures record a `PMERR_*` code for `WinGetLastError` (`pm_error`). `ProfileTable::user` is the user profile's path:
`profile_table()` brings in the session's choice from the session table `USER_PROFILE_TABLE` (`user-profile`, one absolute OS/2 path, checked by `parse_profile_path`) before each call, and `prf_reset` writes it there (and into the table, without a session), then posts `PL_ALTERED` with `WinBroadcastMsg(HWND_DESKTOP, …, BMSG_POSTQUEUE)`; `session_threads::TABLES` removes it with the session.

Tests: `profile.rs` (model, format, round trip of all 256 byte values, VFS storage on a temporary drive), `pmshapi.rs` (the calls on a mock loader whose C:
is a temporary directory), `samples/pm_profile_test` + `gui_pm_profile_test_reads_and_writes_profiles` (runs with `XDG_DATA_HOME` in a temporary directory and checks the files left on C:).

### Warpine's own applications (apps/, ADR-0148)

Applications live in `apps/<name>/`, each with a Makefile over `sdk/os2.mk` like `samples/c_pm_test`'s (`BUILD`, `CC`, `LX_LINK`, `OS2_RC`); `apps/Makefile` builds them all.
FIND, SORT and MORE (RIIR step 1, ADR-0148) and PING, HOST and HOSTNAME (step 2) are Rust crates:
their Makefiles set `TOOL` and include `apps/common/rust_tool.mk`, which runs cargo with the guest crates' nightly (`nightly-2026-11-15`, `-Z build-std`), the custom targets and `LX_LINK` as `lx-link` on its `PATH`, and skips a tool without the toolchain or the linker.
Their pure text code (`crates/warpine-os2/src/text.rs`) is tested on the host by `tests/guest_text.rs`.
The Text Editor (`apps/textedit/textedit.c`) is a frame whose client holds an MLE:
its menu, accelerators and Find dialog come from `textedit.rc`; it follows `MLN_CHANGE` to star its title, asks before dropping changed text (`may_discard`), reads and writes whole files with `DosRead` / `DosWrite`, and finds with `MLM_SEARCH`.
Its test builds it into a temporary directory, as the WPS test builds `wps_object_test`, and drives it with a GUI script on a prepared drive C:.

### Help Manager (HELPMGR, src/loader/helpmgr.rs)

The INF / HLP reader (`ipf_file.rs`) reads the header, the table of contents, the dictionary, the panels' plain text and the panel-number and panel-name tables.

`WinCreateHelpInstance` creates a hidden object window of class `#HelpInstance`.
It records the readable `HELPINIT` fields (title, library, tutorial, accelerator / action-bar ids, the help table:
`MAKELONG(id, 0xFFFF)` is a resource id in `hmodHelpTableModule`) in `WindowManager::help` (`HelpRegistry`) and clears `ulReturnCode`.

The instance's procedure (`help_instance_message`, called from `dispatch_builtin_control`) shows help; the messages that show nothing, but set or ask (`HM_SET_*`, `HM_QUERY`, the help tables), go on to `help_instance.rs`.

- **`HM_DISPLAY_HELP`:**
  `help_panel` tries each library of the list; `help_library` reads a drive file (as given, then on `HELP`) or a built-in one (`BUILTIN_LIBRARIES`, `include_bytes!` of `assets/help/wphelp.hlp`); `find_panel` looks the panel up by number or name.
  `show_help_window` makes the instance's help window once:
  a procless dialog with a viewer (id 1, class `WC_HELPVIEW`, `pm_helpview.rs`), a search field below it and a menu bar (`help_menu_items`:
  Services, Options, Help) whose commands `help_window_message` carries out; while its pull-down is open, `WindowManager::pointer_target` gives the pointer to the window (`pulldown_open`), so the viewer under it does not take the clicks.
  `help_window_places` says where these parts go, at any size (`lay_out_help_window`).
  Later panels replace its caption (`caption_help_window`) and the viewer's page, the page before kept in the viewer's history. The viewer's state is `WindowManager::help_views`:
  the page (a `Panel`'s `ipf_file::Line`s, its codepage and library), the history, the selected link and the layout of the last paint.
  `layout` wraps the lines' spans into rows of runs at the viewer's width, giving each link an index.
  `paint_help_view` draws the runs (`style_font` picks the face), and `help_view_message` takes clicks (`link_at`), keys (`view_key`) and `WM_VSCROLL`; keys it does not use are posted to the help window, whose `WM_COMMAND(DID_CANCEL)` (Esc) goes back or hides it (`help_window_message`).
  The help window's `WC_SCROLLBAR` (`HELP_SCROLL_ID`) is kept in step by `sync_scroll_bar` after each layout and scroll; its `WM_VSCROLL` reaches the viewer through `help_window_message`.
  Spans carry `:color.`'s indices (`fg` / `bg`), drawn by `run_color` and a background fill.
  `follow_help_link` reads a panel or footnote link's panel from the same library (`help_page_by_toc`) or posts `HM_INFORM`.
  The contents and index are `Panel`s whose lines link to their panels. Bounds:
  a panel's text ends at `ipf_file::MAX_PANEL_TEXT` (4 MiB); one page's pictures at `MAX_PAGE_PELS` (16 M pels), checked before a picture is decoded (`ipf_bitmap::bitmap_size`); the history keeps pictures up to `MAX_HISTORY_PELS` (32 M pels), older pages keeping their text alone.
- **`HM_DISMISS_WINDOW`:** the window is hidden, and so is a `WM_CLOSE` of it (`help_window_message`, in the procless-dialog path).

`assets/src/help.sh` recompiles the library with the pinned `wipfc`; `wphelp_hlp_matches_its_ipf_source` checks the committed bytes.
`WinAssociateHelpInstance` maps an application window to an instance (NULLHANDLE removes it), `WinQueryHelpInstance` searches the window's parent chain and then its owner chains (`find_help_instance`), `WinLoadHelpTable` / `WinCreateHelpTable` append to the instance's tables, `WinDestroyHelpInstance` destroys the window;
`WindowManager::destroy_window` forgets the instances and associations of destroyed windows.

**Text a program makes** (ADR-0254) has a module for each step:
- `pm_ddf.rs`: the `Ddf…` calls, the table of texts being made (`HDDF` to text) and the pictures copied for them;
- `ddf_text.rs`: what each call adds, as the lines `ipf_file.rs` makes. It knows nothing of guests or windows, and the fuzz target `ddf_text` drives it;
- `help_page.rs`: a panel's own lines and the program's texts put together into one page, in UTF-8, under a panel's limits;
- `help_ask.rs`: what the help window asks or tells, a queue of `Ask`s for each page, sent one after the other (`ChainThen::HelpAsked`). `showing` counts pages, so that an answer for a page that is gone is dropped;
- `help_controls.rs`: the push buttons, and the commands of Warpine's menu bar and of a program's own.

`help_page_changed` is what every change of the page ends with: a new layout, the caption, and the plain text that Print writes.

### Standard dialogs (PMCTLS, src/loader/pm_stddlg.rs, pm_filedlg.rs, pm_fontdlg.rs)

**Message boxes** (`pm_msgbox.rs`):
`WinMessageBox` and `WinMessageBox2` (PMWIN 1015) both build a `BoxSpec` — style, pictogram or application icon (`msgbox_hicon`, drawn by `custom_icon_argb`:
a system icon, or a loaded pointer's RGBA centred in 32 × 32, alpha kept), buttons with ids and labels (a button grows to fit its label), the default, the identity, the notify window — and `message_box_spec` lays it out (`layout_spec`) and creates the `#Dialog`.
Without `MB_MOVEABLE` the box has no `FCF_SYSMENU` and is `OS2Window::immovable` (the renderer's title drag and `SC_MOVE` refuse it).
`MB_NONMODAL` skips `begin_modal_dialog` and returns the handle; `msgbox_notify` then marks the box, and `procless_dialog_message` hides it and posts `WM_MSGBOXDISMISS` instead of dismissing a modal loop (`dismiss_nonmodal_box`).
`win_message_box2` reads the `MB2INFO` (`MB2INFO_*` / `MB2D_*` offsets in `constants.rs`) with every count and offset bounded.

`WinFileDlg` (PMCTLS 4) and `WinFontDlg` (PMCTLS 2) build an ordinary `#Dialog` of built-in controls in memory, as `WinMessageBox` does (`create_std_dialog` from a list of `StdControl`s;
layouts are Warpine's own), or, with `FDS_CUSTOM` / `FNTS_CUSTOM`, create the program's `DLGTEMPLATE` (`usDlgId` / `hMod`) through `create_dialog` (`std_custom_dialog`; no template → `lSRC` = `*_ERR_DIALOG_LOAD_ERROR`).
The controls carry the `DID_*` ids of `<pmstddlg.h>` and all dialog logic finds them by id (`std_item_text`, `std_set_item_text`, `std_set_list`, `std_select_item`, `std_selected`), so a custom template works as far as it has the standard controls.
The dialog state (`FileDlgState` / `FontDlgState`) lives in `WindowManager::std_dialogs` (`StdDialogs`, keyed by the dialog's handle, dropped by `destroy_window`), which also records the `papszFQFilename` lists handed out until `WinFreeFileDlgList` (PMCTLS 6) frees them.
`QWL_USER` and `WM_INITDLG`'s mp2 are the program's `FILEDLG` / `FONTDLG`.

Messages:
a dialog without a procedure reaches `std_dialog_procless` from `dispatch_builtin_control` (before the message-box handling); with `pfnDlgProc` the dialog's `pfn_wp` is that procedure, which passes what it does not handle to `WinDefFileDlgProc` / `WinDefFontDlgProc` (PMCTLS 5 / 3) — the same `file_dlg_message` / `font_dlg_message`, falling back to `def_dlg_proc`.
Write-back happens once, when the dialog is dismissed:
`dismiss_dialog` calls `std_dialog_dismissed` first, so a dialog procedure's own `WinDismissDlg` writes the structure too; `finish_dlg_loop` (`vcpu.rs`) maps the modal result to TRUE through `std_dialog_return` (the outcome is in `lReturn`).
Modeless dialogs (`FDS_MODELESS` / `FNTS_MODELESS`) return their handle and hide themselves when dismissed (`std_hide_modeless`).

The file dialog reads directories only through `DriveManager` backends (`list_directory`:
at most `MAX_DIR_ENTRIES`, no hidden / system entries, `.TYPE` EA filter via `type_names`); typed paths are resolved by the pure `resolve_input` (drive letters, `.` / `..` stopping at the root, invalid characters, `CCHMAXPATH`), so the dialog never names a host path.
Strings written back are encoded in the dialog thread's queue codepage and cut to their buffers (`fit_encoded`: `CCHMAXPATH`, `usFamilyBufLen`).
The font dialog offers the three IBM Plex families (`FontFamily`), four styles and point sizes, draws its sample as a `WC_STATIC` whose `PP_FONTNAMESIZE` / colours follow the choice, and writes back an `FATTRS` that `GpiCreateLogFont` maps to the same font (`fattrs_for`).

Messages to the dialog procedure:
the dialog logic runs on the host inside `WinDefFileDlgProc` / `WinDefFontDlgProc`, deep in calls such as `file_dlg_refresh` or `file_dlg_ok`, so it cannot call the guest there.
It queues `StdSend`s (message, two `StdArg`s — a value, a string passed as a pointer in the window's codepage, or a structure passed as a pointer — and a `StdTag` saying what the answer is for) in `StdDialogs::pending`; `std_flush`, at the end of `file_dlg_message` / `font_dlg_message`, turns them into a call chain to the dialog procedure (ADR-0026:
`CallStep::send`, `ChainThen::StdDialog { hwnd, buf, ret }`), the strings copied into one guest block from `mem_mgr` (at most `MAX_STD_SEND_BYTES`), and records the tags in `StdDialogs::in_flight`.
`CallChain::results` collects every answer; `finish_chain` calls `std_chain_done`, which frees the block and acts on them — `FileFilter` refusals leave the file list (`file_dlg_drop_files`, only if the list is still the one filtered), `FileValidate` all TRUE takes the files (`file_dlg_validated` → `file_dlg_accept`:
Apply writes them back, OK dismisses), `FontFilter` refusals leave the family / size lists (`font_dlg_drop_items`; a refused chosen family gives way to the first left, a list never ends up empty) — and the default procedure then returns its own result.
Only a dialog with a procedure (`pfn_wp` ≠ 0) queues anything; messages queued while a chain runs wait for the next default-procedure call; a dialog destroyed during the chain (fewer results than tags) is left alone.
Sent:
`FDM_FILTER` (file name, first `.TYPE` or NULL) for each file `file_dlg_refresh` lists — the lists are filled at creation, so the first default-procedure call, normally `WM_INITDLG`, filters them —, `FDM_VALIDATE` (full name,
`DID_FILENAME_ED` / `DID_FILES_LB`) for each file OK / Apply takes (`FileDlgState::validating` holds them meanwhile), `FDM_ERROR` (`FDS_ERR_INVALID_DRIVE` / `FDS_ERR_INVALID_PATHFILE`) from `file_dlg_resolve`;
`FNTM_FILTERLIST` (`MPFROM2SHORT(DID_NAME / DID_SIZE, FNTI_*)`) for the families and sizes at creation, and `FNTM_FACENAMECHANGED` / `FNTM_POINTSIZECHANGED` / `FNTM_STYLECHANGED` (a 40-byte `STYLECHANGE`, `style_change`) from `font_dlg_change` (`change_notifications`).
The default procedures answer `FDM_FILTER` / `FDM_VALIDATE` / `FNTM_FILTERLIST` TRUE and the rest 0.
Unverified (the Open Watcom headers name the messages but not their parameters, which follow the PM Reference):
the second parameters, the `FDM_ERROR` ids, the `FNTI_*` bits and the `STYLECHANGE` layout; `FDM_ERROR`'s answer changes nothing yet (no default error box), the style list is not filtered, `FNTM_COLORCHANGED` / `FNTM_UPDATEPREVIEW` are never sent (no colour choice, no owner-drawn preview).

Tests:
pure parts and the dialogs on a mock loader with a temporary drive (`pm_filedlg.rs`, `pm_fontdlg.rs`, `pm_stddlg.rs`;
the chains answered with `CallChain::returned` + `finish_chain`), `samples/pm_stddlg_test` + `gui_pm_stddlg_test_picks_a_file_and_a_font` (types a file name, picks a font) and `gui_pm_stddlg_test_open_dialog_matches_golden`,
`samples/pm_modal_filter_test` + `gui_pm_modal_filter_test_filters_modal_loops_and_answers_standard_dialogs` (dialog procedures that filter, refuse a name, hear an error and a face-name change).

### Printing (PMSPL, src/loader/pmspl.rs)

One printer, the PDF printer (ADR-0202, ADR-0238), in six modules:

- `print_forms.rs`: the papers (`FORMS`) and the job properties (`JobProps`) with their `DRIVDATA` (`to_bytes`, `given`:
  the program's bytes, fuzzed by `print_forms`). The paper numbers in it are kept in programs' files: they never change their meaning.
- `pmspl.rs`:
  the printer's device contexts (`DeviceContext::Printer`, a page bitmap, and `PrinterInfo`), the document escapes, `DevQueryHardcopyCaps`, the `SplEnum*` / `SplQuery*` handlers, and jobs:
  a `PrintJob` a printer DC (`WindowManager::print_jobs`) or an `SplQmOpen` handle (`SpoolHandles`), pages or raw data, bounded one by one and together (`job_room`).
  `write_spool_file` writes the file outside the locks.
- `spl_records.rs`: what the queries tell, as records of `Field`s; `Records::image` lays them out at either width with the program's own addresses. A new information level is an arm of `records`.
- `pm_jobdlg.rs`: `DevPostDeviceModes` and its dialog, a `StdDialog::Job` (`pm_stddlg.rs`).
  The call has the `DRIVDATA` where the program has it (`we_sized.rs`'s `WHOLE`): it is written when the dialog ends, after the call's copies would be gone.
- `gui/page_record.rs` (ADR-0239): a page's items beside its pels.
  A page's `Surface` (`record_page`) tells its `PageRecord` of each `DrawOp` before applying it; `said` decides what the operation is on paper:
  a rectangle, a path, text, or only its pels, which become a picture just before the next item.
  A new `DrawOp` does not compile until it is decided there; a new way to write pels past `draw` calls `Surface::note_pels`.
- `print_pdf.rs`: the PDF file: content streams in pels, Type 3 fonts from the outlines of the characters used (`font::glyph_curves`), pictures. Look at a file with `pdftotext`, `mutool draw` and `gs`, which differ in what they forgive.

The default printer of `PM_SPOOLER` is `stored_value` in `pmshapi.rs`. Tests:
unit tests in each, `samples/pm_print_test`, `samples/pm_printer_test` (also as a WE program, with its memory in the area).
`tests/integration/pdf_reader.rs` reads a printed file back, for unit and integration tests.

### Switch list (PMSHAPI, src/loader/pm_switch.rs)

`SwitchList` (`WindowManager::switch_list`) holds the process's `SWCNTRL`s by `HSWITCH` (from `FIRST_SWITCH_HANDLE`, in the order added, at most `MAX_SWITCH_ENTRIES`, titles cut to `MAXNAMEL` bytes and kept in the program's codepage).
`WinCreateStdWindow` with `FCF_TASKLIST` adds an entry for the frame (title encoded in the thread's codepage, `PROG_PM`, visible and jumpable), and `WindowManager::destroy_window` removes such entries with their frame (`forget_windows`); entries a program adds itself stay until it removes them.
`SwControl::from_bytes` / `to_bytes` are the 96-byte `SWCNTRL` layout, `switch_block` builds an `SWBLOCK` with as many 100-byte `SWENTRY`s as fit.
`WinQuerySwitchHandle` looks for the window, then its frame (`find_frame_for_hwnd`), or with NULLHANDLE for the first entry of the process; `WinSwitchToProgram` shows the entry's frame, raises it and makes it active with `WM_ACTIVATE` to the old and new frame (`switch_to_frame`).
The list is per Warpine process — each OS/2 process is one (ADR-0020) and there is no shared desktop yet — so a program sees only its own entries.
Choices where the PM Reference is silent are listed in the module comment ("Unverified").

### Starting applications (WinStartApp, src/loader/pm_startapp.rs)

`WinStartApp` reads the `PROGDETAILS` fields up to `pszEnvironment` (`PD_READ` bytes), accepts the categories `PROG_DEFAULT` / `PROG_FULLSCREEN` / `PROG_WINDOWABLEVIO` / `PROG_PM`, finds `pszExecutable` with `Loader::program_to_run` (`program_file.rs`, shared with `DosExecPgm` and `DosStartSession`:
the program's own OS/2 name is its host executable, else the current folder and `PATH` through the VFS), which reads the file's header and gives the reason when it cannot run.
It then runs Warpine on the program like `DosExecPgm`, but as a session of its own:
no `child_handles` (no handle is inherited; host descriptors stay close-on-exec), no GUI script (`WARPINE_GUI_SCRIPT` removed), standard input empty, output where the parent's goes, `WARPINE_OS2ARG0` = the executable, `WARPINE_OS2ARGS` = the parameters (`app_parameters`:
`SAF_INSTALLEDCMDLINE` → `pszParameters`, else `pszParams`, else `pszParameters`), `WARPINE_OS2ENV` = the parent's environment merged with `pszEnvironment` (`merge_env`), `WARPINE_PIPE_DIR`, `WARPINE_VIO=window` (`text_screen::window_for`), and `WARPINE_OS2CWD` = the parent's current drive and directories with `pszStartupDir` as the current one (ADR-0077).
The host `Child` goes into `AppTable` (`WindowManager::apps`, HAPPs from `FIRST_HAPP`, at most `MAX_APPS`); a watcher thread polls it every `APP_POLL` under the window-manager lock and, once it ended, forgets it and posts `WM_APPTERMINATENOTIFY(happ, rc)` to `hwndNotify` if that is still a window (a killed program's code is `KILLED_RC`).
`WinTerminateApp` kills the host process; the watcher still posts the notification.

### Sessions (SESMGR, src/loader/sessions.rs)

- **Number:** `WARPINE_SESSION_ID`, the process id of the session's first program (`NewChild::begin_session`); the Window List's entries carry it.
- **Start:** `read_start_data` checks `STARTDATA` at the program's width (`Layout`); the child gets `StartOptions` as `WinStartApp`'s does, with `START_INVISIBLE` and `START_KEEP_WINDOW` beside the `SAF_*` bits.
- **Related sessions:** `spawn_following` has the host end the child with its parent. A thread for each (`watch_child_session`) waits for the end and writes to the termination queue, into a block set aside at the start.
- **What other processes need** is the table `sessions` in the login session's directory: a line for each related session (`SessionLine`: parent, its session, child, its session, selectable, bond).
  A process writes its own lines; `with_session_table` passes over those of dead ones.
- **The front:** `holds_front` compares the active window's program with the caller's `family`. `window_for_user` gives the window for a choice in the Window List (`bonded`).
- **Text windows:** `vio_frame.rs` `start_vio_frame` takes the options, `vio_program_ended` keeps the window for `SSF_CONTROL_NOAUTOCLOSE`.

### Priorities (src/loader/priority.rs)

`Priorities` holds each thread's word (class and level), those set by themselves apart from the process's. `show_priorities` writes them to the information blocks.
Another process is asked with a queued host signal that carries the change, and asks its children in turn.
A child starts with its starter's word; what changes until it is among the children waits in `Priorities::starting`, and `NewChild`'s end sends it.

### Asking another process (src/loader/host_signal.rs)

- **`ProcessHandle`** holds a process by pidfd. One found by a session record is a Warpine process, which Landlock would not let `/proc/PID/exe` tell.
- **`takes`** waits until it has its handlers (`START_GRACE`), or a request would end it. What may wait goes through `InTurn` where a thread must go on hearing. The wish to end a process never waits.
- **A package's anchor** passes on all it is asked (`pass_requests_on`): parents, the starter and a killed session's signal reach it, not the program inside.
- **`ProcessManager::foreground`** holds the children that a call waits for from their start (`EXEC_SYNC`, CMD.EXE's command line), for the kill and the priority of a tree.

### Atom tables (PMWIN, src/loader/pm_atom.rs)

`AtomTables` (`WindowManager::atoms`) holds the system table (`SYSTEM_ATOM_TABLE`, per process:
ADR-0020) and up to `MAX_ATOM_TABLES` - 1 tables from `WinCreateAtomTable`.
An `AtomTable` maps string atoms (`FIRST_STRING_ATOM` 0xC000 … 0xFFFF, lowest free number first) to a name and a usage count, with a lower-case index for case-insensitive lookup; names are bytes in the program's codepage, 1 to `MAX_ATOM_NAME` bytes, read with `Loader::guest_cstr` (bounded, unterminated → error).
Integer atoms (1 … `MAX_INTEGER_ATOM`, from `MAKEINTATOM` — high word 0xFFFF — or `"#n"`, `AtomName::from_bytes`) are not stored:
their name is `"#n"`, their usage `MAX_USAGE`. A usage count stops at `MAX_USAGE`, which locks the atom.
Failures record `PMERR_INVALID_HATOMTBL` / `INVALID_ATOM` / `INVALID_ATOM_NAME` / `INVALID_INTEGER_ATOM` / `ATOM_NAME_NOT_FOUND` / `HEAP_OUT_OF_MEMORY`; `WinDeleteAtom` and `WinDestroyAtomTable` return their argument on failure, 0 on success.

### Dynamic Data Exchange (PMWIN, src/loader/pm_dde.rs)

`WinDdeInitiate` sends `WM_DDE_INITIATE` (mp1 the client, mp2 a `DDEINIT`) to the message target (`frame_msg_target`:
the client of a standard frame) of every frame window of the process (`broadcast_targets(HWND_DESKTOP, false, true)`), the client's own included, as one call chain (`CallChain`, after each queue's send hooks) that returns TRUE; each receiver gets its own `DDEINIT` (`ddeinit_bytes`:
the structure, the `CONVCONTEXT` if one was given, the two names) in giveable shared memory registered with `shmem_mgr`, so its `DosFreeMem` frees it.
`WinDdeRespond` sends `WM_DDE_INITIATEACK` (mp1 the server) the same way and returns the client's result.
`WinDdePostMsg` checks the windows, the flags (`DDEPM_RETRY` / `DDEPM_NOFREE`), the message range (`WM_DDE_FIRST` … `WM_DDE_LAST`) and that the `DDESTRUCT` header is in guest memory, then posts the message with mp1 the sender and mp2 the `DDESTRUCT`; Warpine neither copies nor frees the `DDESTRUCT` (sender and receiver share the address space).
DDE between OS/2 processes is out of scope:
they are separate Warpine processes without shared windows (ADR-0020); shared memory between them exists (ADR-0049), but the windows to converse with do not (the session desktop server).

### MSG.DLL (src/loader/msgcalls.rs, src/loader/stubs.rs)

The 32-bit MSG ordinals are those of Open Watcom's `os2386.lib`:
4 `DosInsertMessage`, 5 `DosPutMessage`, 6 `DOS32TRUEGETMESSAGE`, 8 `DOS32IQUERYMESSAGECP` (1–3 and 7 are 16-bit).
The library's `DosGetMessage` (object `msgseg32`) passes the program's message segment as an extra first argument to MSG.6, so the registry skips it and `vcpu.rs` removes it from the stack on return (`msg_callee_pop`; the stub's caller removes only `DosGetMessage`'s seven arguments, and the stack was 4 bytes off before).
`DosInsertMessage` (`insert_strings`) replaces `%1` … `%9` by the table strings (at most `MAX_INSERTIONS`, each bounded), copies what fits and returns `ERROR_MR_MSG_TOO_LONG` when the result was cut.
`DosQueryMessageCP` reports, for a file that exists, the process codepage (`message_cp_list`: count, codepages, language family and dialect as USHORTs).

**Message files** (ADR-0105) are Warpine's own format, `src/loader/msgfile.rs`:
- The module is pure: `compile` (the `os2msg` source), `parse` / `write` (files), `build_segment` / `segment_entries` (bound segments).
- `os2msg` and `lx-link` include it with `#[path]`, so it uses nothing else of Warpine's.

`dos_get_message` takes MSG.6's segment argument (`a[0]`):
1. `bound_message_file` reads the segment's header and entries with bounded guest reads and finds the file by its upper-case name. A segment without Warpine's magic (another compiler's) is ignored.
2. Otherwise, `message_file_on_drives` tries the name as given when it has a folder, else the root of drive C, the current directory, then each `DPATH` directory (`environment_value` walks `pib_pchenv`, bounded to 64 KB), through the drive manager; files over 16 MB are not read.
3. `lookup_in` gives the text with its id prefix for `E` / `W`; `failure_text` gives the `SYS0002` / `SYS0317` / `SYS0318` / `SYS0319` text and error otherwise.

## Threading Model

Each OS/2 thread maps to a native Rust thread with its own KVM vCPU. The thread table lives in `loader/threads.rs` (`SharedState::threads`):
`ThreadTable` records running threads, ended threads not yet waited for (at most `MAX_ENDED_THREADS`), kill flags, each created thread's guest stack and TIB, and the idle vCPUs of ended threads; the `Threads::ended` condition variable is signalled whenever a thread ends.

- **Ids.** Thread 1 is `MAIN_TID` on vCPU id `MAIN_VCPU_ID` (0). Created threads get ids from 2, which are not reused, and use their id as vCPU id.
- **`DosCreateThread`** allocates the stack (64 KB default, `DEFAULT_THREAD_STACK`) and a TIB with TIB2 (exception chain `XCPT_CHAIN_END`, stack base / limit, thread id),
  takes an idle vCPU if there is one (KVM vCPUs cannot be destroyed and their ids are limited), starts it with fresh registers at the thread function with `EXIT_TRAP_ADDR` as return address,
  and returns an error code instead of panicking when memory or vCPUs run out.
  Host threads are detached.
  `Loader::spawn_guest_thread` (`vcpu.rs`) starts the host thread with `thread::Builder::spawn` *before* the thread table records the thread; the thread waits on a channel for its vCPU (`ThreadLaunch::run`).
  If the host refuses the thread, `DosCreateThread` returns `ERROR_MAX_THRDS_REACHED` and gives back the stack, TIB, paging block, session slot and vCPU, with nothing to undo in the table; a vCPU whose `set_regs` fails is put back too (tests use the hook `REFUSE_THREAD_SPAWN`).
  `CREATE_SUSPENDED` gives the thread a suspend count of 1 before its host thread starts; `STACK_COMMITTED` changes nothing (Warpine's memory is always committed); other flag bits are ignored.
- **Ending.** `run_vcpu` = `vcpu_loop` + `end_thread`.
  `vcpu_loop` returns `ThreadEnd::Thread(rc)` for `DosExit(EXIT_THREAD)` (`ApiResult::ExitThread`), a return to `EXIT_TRAP_ADDR` from a created thread, or a kill flag, and `ThreadEnd::Process` when the process ends (`DosExit(EXIT_PROCESS)` is `ApiResult::ExitProcess`; process-level events go through `end_process` / `request_process_exit`, where the first result code wins).
  `end_thread` destroys the thread's PM message queue, frees its stack, TIB and paging block (`ThreadTable::take_memory`) and gives back its `THREADS=` slot — both before `ThreadTable::end` marks it ended, so that a `DosWaitThread` seeing it ended finds them free —, parks its vCPU for reuse and, for the last thread, ends the process with that thread's code.
  Thread 1 returning from the entry point still ends the process. `run_vcpu` records the thread's initial ESP for exit-list routines.
- **Exit lists** (`loader/exitlist.rs`, `Threads::exit_list` + `exit_list_active`; lock order `table` → `exit_list`).
  `ExitList` is pure bookkeeping (routines by order, last added first; `start` once; `take_next` from the live list, so routines can add / remove others).
  The process ending — `ApiResult::ExitProcess`, thread 1 at `EXIT_TRAP_ADDR`, an unhandled exception (`end_by_exception`, `TC_EXCEPTION`, code 1) — calls `begin_exit_list` on thread 1 (ADR-0087):
  a `DosExit(EXIT_PROCESS)` on another thread (`exit_on_thread_1`, when the list has routines) or a fault there (`end_by_fault`) calls `wait_for_thread_1_to_end`, which asks thread 1 to end the process as a termination from outside does (`signals::request_termination`;
  thread 1 takes it as `SignalAction::Terminate` and runs `begin_exit_list`) and waits until `shutting_down()` (at most `KILL_GRACE`, then `request_process_exit`).
  A guest `HLT`, a triple fault or a failed `KVM_RUN` on thread 1 goes through `end_by_fault` with the segment state the thread started with.
  In `begin_exit_list`, when thread 1 still runs and the list is not empty, `claim_exit_list` records an `ExitRun` (vCPU, host thread, termination code, exit code, initial ESP), the callback stack is dropped and `next_exit_routine` points the vCPU at the first routine (`[ESP] = EXIT_TRAP_ADDR`, `[ESP+4]` = termination code, ESP = initial ESP − 8, the exception chain emptied).
  `DosExitList(EXLST_EXIT)` (`ApiResult::ExitListNext`), `DosExit`, a return to `EXIT_TRAP_ADDR` or an unhandled exception in the routine move on to the next; when none is left `request_process_exit` ends the process with the recorded code.
  Thread 1 ending as the last thread claims the list in `end_thread` under the table lock (so two threads ending at once cannot both miss it) and re-enters `vcpu_loop` (`resumed`).
  Meanwhile every other thread leaves `vcpu_loop` at its next exit (`stopped_by_exit_list`) without setting `exit_requested`, `shutting_down()` is true for them (`Threads::exit_list_stops_caller`, by host thread id) so their blocking calls return, and `wait_for_process_end` waits for `exit_requested` itself.
  `begin_exit_list` kicks the other threads, so those spinning in guest code stop too.
- **Critical sections** (`loader/critsec.rs`, `Threads::crit` (`CritSection`:
  owner + nesting count, at most `MAX_CRITSEC_NESTING` = 0xFFFF → `ERROR_CRITSEC_OVERFLOW`; leaving at 0 → `ERROR_CRITSEC_UNDERFLOW`) + `crit_cond` + `crit_held` fast flag; lock order `crit` → `table` → `exit_list`).
  A vCPU can only be held when it exits to Warpine, so `vcpu_loop` calls `wait_crit_sec` at the top of every pass (before re-entering the guest) and again before dispatching an API call (for a thread that was already running guest code when the section began; giving up there `continue`s with RIP still on the thunk).
  The wait ends when the section ends, the process ends (`shutting_down()`, including an exit list on another thread) or the thread is killed; `request_process_exit`, `claim_exit_list` and `DosKillThread` wake the waiters.
  `end_thread` ends a section its thread was in. Entering a section kicks the other threads, so a thread spinning in guest code stops at once.
- **Waiting.**
  `DosWaitThread` supports `DCWW_WAIT` / `DCWW_NOWAIT`, `*ptid == 0` for any thread, reports an already-ended thread at once (once), and returns `ERROR_INVALID_THREADID` for thread 1 or the caller.
  `DosKillThread` sets the kill flag and kicks the thread; it ends at once if it runs guest code, after the call if it is blocked in one, and on resume if it is suspended.
  The front ends call `wait_for_process_end()` after thread 1's `run_vcpu` returns, because thread 1 may end before the others.
- **Kicking a vCPU** (`VcpuKick`, `VcpuBackend::kicker()`; `ThreadTable::set_kicker` / `kick` / `kick_all_but`, registered by `run_vcpu`, dropped by `ThreadTable::end`).
  A kick makes a vCPU that runs guest code leave it with `VmExit::Interrupted`; the vCPU loop then `continue`s to the top of the pass, which looks at the flags (critical section, process end, exit list, suspension, kill, signals) and re-enters the guest with its registers untouched.
  KVM (`kvm_backend.rs`, `KvmKick`) follows the Linux KVM API's `immediate_exit`:
  the kicker stores 1 in the vCPU's `kvm_run.immediate_exit` byte (an `AtomicU8` over the mapped page, behind a mutex that `KvmVcpu::drop` clears before the page is unmapped) and then sends the real-time kick signal (`host_signal::kick_signal()`, `SIGRTMIN + 2`, no-op handler with `SA_RESTART`) with `tgkill` to the host thread recorded in `host_tid` while it is inside `KVM_RUN`.
  A vCPU about to enter `KVM_RUN` sees the byte and returns `EINTR` at once; one inside is interrupted by the signal.
  On `EINTR` the vCPU thread clears the byte before the loop looks at its flags, so a later kick is never lost. Several kicks before an exit count as one.
  The mock backend's `MockKick` counts kicks and makes the next `run()` return `Interrupted`. Callers:
  `enter_crit_sec` (all but the owner), `DosKillThread`, `DosSuspendThread`, `begin_exit_list`, `request_process_exit` (all), a signal for thread 1.
  A thread blocked in a host call is not kicked; the common blocking calls look at `Loader::interrupted()` instead (see "Interrupting blocking calls").
- **Suspension** (`DosSuspendThread` 238 / `DosResumeThread` 237, `stubs.rs`; `ThreadTable::suspend` / `resume` / `suspend_count`, `Threads::wait_while_suspended` + `resumed` condvar).
  Suspensions count; the thread runs again at 0.
  `vcpu_loop` waits at the top of each pass while the count is above 0 (after the critical-section, process-end and exit-list checks, before the kill check:
  a killed suspended thread ends on resume), then looks at all flags again. The process ending or an exit list on another thread releases the wait.
  Suspending the calling thread or a thread that does not run is `ERROR_INVALID_THREADID`; resuming a thread that is not suspended `ERROR_NOT_FROZEN`.
  Sample `thread_control_test`.
- **Unverified:** thread 1 calling `DosExit(EXIT_THREAD)` while others run lets the process go on until its last thread ends.

All threads share the same `SharedState` via `Arc`. Managers are protected by `Mutex` with a documented lock ordering to prevent deadlocks:

```
Level 1: threads                    (thread table)
Level 2: mem_mgr, handle_mgr, hdir_mgr   (independent managers)
Level 3: queue_mgr                  (may lock inner queue mutexes)
Level 4: sem_mgr                    (may lock inner semaphore mutexes)
Level 5: window_mgr                 (may lock inner message queue mutexes)
```

All mutex acquisitions use `lock_or_recover()` (from the `MutexExt` trait) which recovers from poisoned locks rather than panicking, ensuring one thread's panic doesn't cascade.

**Checked in debug builds** (ADR-0191 rule 5). `pointers` (level 4.5, taken before the window manager) and `window_mgr` are `mutex_ext::Ordered` mutexes:
`MutexExt::lock_or_recover` gives an `OrderedGuard`, and debug builds keep each thread's held levels in a thread-local list.
Taking an ordered lock while holding one of the same or a later level panics there and then, naming both:
`pointers` under the window manager, or a second `window_mgr` on the same thread, which would otherwise deadlock.
`DesktopLink::begin_call` and `wait_call` assert that the window manager is not held (`holds_level`). Release builds check nothing.

**The window manager's invariants.**
`WindowManager::check_invariants` checks the window tree (links agreeing both ways, no cycles), the Z-order (frames that exist, each once, the desktop frame at the bottom) and every handle the state keeps (focus, active frame, capture, pressed control, owners and modal owners, clipboard owner and viewer, update lock, frames' clients, presentation spaces' windows, timers):
each must be 0, a pseudo-handle, another program's window or a live one.
In debug builds `handle_pmwin_call` / `handle_pmgpi_call` run it after every call and panic on a broken one, naming the call (`check_window_invariants`).
`random_window_operations_keep_the_invariants` runs 200 seeded sequences of 300 window operations against it.

---

## IPC: Semaphores and Queues

**Module:** `src/loader/ipc.rs`

### Semaphores

`SemaphoreManager` keeps every semaphore in one handle space (`SemEntry`: the object, upper-cased name, attributes, usage count).
Creating with a name checks `\SEM32\` (`ERROR_INVALID_NAME`) and uniqueness across kinds (`ERROR_DUPLICATE_NAME`); `open(kind, name, handle)` adds a use (`ERROR_SEM_NOT_FOUND`, `ERROR_TOO_MANY_OPENS`), `close` removes one and the last deletes the semaphore.
The `Loader` handlers in `doscalls.rs` (`open_sem` for the three `DosOpen*Sem`) only move data between guest memory and the manager.

- **Event semaphores** — `EventSemaphore::post_count` (`Arc<(Mutex<_>, Condvar)>`):
  `post` counts (`ERROR_ALREADY_POSTED` from the second post, `ERROR_TOO_MANY_POSTS` at `MAX_EVENT_POSTS`), `SemaphoreManager::post_event` (also used by `dostimer.rs` and the pipe semaphores) posts and wakes waiters, `reset` returns the count (`ERROR_ALREADY_RESET` at 0), `DosQueryEventSem` reads it.
  `flags` keeps `DCE_POSTONE` / `DCE_AUTORESET`. Threads that wait are counted (`waiters`):
  a post of the first gives one of them a pass (`passes`), one of the second starts a new `epoch`, which releases all who came before it (`released`). A post that finds nobody stays in the count.
  Waits go through `Loader::wait_sem` (condvar, 100 ms process-end polls, `ERROR_TIMEOUT`), which counts the thread in the semaphore's `waiters` (`Waiters` trait) while it blocks.
- **Mutex semaphores** — `owner_vcpu` (Warpine vCPU id; `tid_of_vcpu` for `DosQueryMutexSem`) + `request_count` + `died_tid`; `available_to` / `acquire` (true when the last owner had died:
  `ERROR_SEM_OWNER_DIED`) / `release` / `owned_by`. Created owned, the creating thread owns it.
  `end_thread` (`vcpu.rs`) calls `SemaphoreManager::owner_ended(vcpu, tid)` before the vCPU can be reused:
  each mutex the thread owned keeps the dead thread id in `died_tid` (so a new thread on the same vCPU does not own it) and its waiters are woken.
- **MuxWait semaphores** — `MuxWaitSemaphore { records, kind, wait_all }` behind a `Mutex` so that `DosAddMuxWaitSem` / `DosDeleteMuxWaitSem` change it; `check_records` enforces 64 records, one kind (`ERROR_WRONG_TYPE`; no muxwait in a list) and no duplicates; `check_mux_attr` wants exactly one of `DCMW_WAIT_ANY` / `DCMW_WAIT_ALL`.
  `try_mux` (under `sem_mgr`, locking the members) decides one look:
  events by `posted()` or a new epoch since the wait first saw them, mutexes by `available_to` and then taken (all of them for wait-all).
  `query_mux` feeds `DosQueryMuxWaitSem` (`ERROR_PARAM_TOO_SMALL` + count).
- **Muxwait wake-ups** — a waiter cannot block on several condvars, so `SemaphoreManager::signal` (`SemSignal`:
  a generation counter + condvar, a leaf lock) is bumped by every change a list may wait for:
  `post_event`, a `release_mutex` that frees the mutex, `owner_ended`, the deletion of a semaphore, `add_mux_record` / `delete_mux_record`.
  `DosWaitMuxWaitSem` reads the generation, runs `try_mux`, and if nothing is ready waits on `SemSignal::wait_change(seen, …)` — a change after the look is never lost — with the same 100 ms process-end poll as `wait_sem`; `MuxWaiting` counts it among the list's `waiters` meanwhile.
  `SemaphoreManager::wake_all` notifies every event and mutex condvar (each under its lock) and bumps the signal:
  whatever must interrupt blocked semaphore waits (a killed thread, a signal, the process end) sets its flag and calls it.
- **Busy semaphores** — `close` returns `ERROR_SEM_BUSY` while the semaphore's `waiters` count is not 0.
- **Handles the caller cannot take** — `store_sem_handle` (create and open, private and shared, all three kinds) closes the semaphore again when its handle cannot be written to the caller, so no semaphore (or name) is left that nothing can name.
- **Queues between processes** (`queue_remote.rs`, ADR-0172 and its addendum) — `DosCreateQueue` records a named queue in the session table `queues` (`register_queue` → `add_named`:
  lines `<host pid> <start> <OS/2 pid> <package> <name>`, `<package>` `-` outside packages, `parse_table` / `format_table`; `ERROR_QUE_DUPLICATE` for a live other owner;
  `ERROR_QUE_NO_MEMORY` when the table holds 1024 lines, would pass `MAX_TABLE_BYTES` (1024 lines of `MAX_LINE_BYTES`, the longest form with a package ID of `MAX_ID`), the owner already holds 64 names (`MAX_QUEUES_PER_OWNER`) or its package's processes 128 (`MAX_QUEUES_PER_PACKAGE`);
  `parse_table` refuses a package field longer than `MAX_ID` and `package_tag` writes `?` for an ID that cannot be a field;
  a table that cannot be read (`SessionTables::read` answers `InvalidData` for one past its bound and keeps it) refuses new names, and `unregister_queue` leaves it alone;
  only dead owners' lines are dropped, never a live one, and the owner's own stale line of the name is replaced) and starts the process's listener once (`start_listener`:
  `queue-<host pid>.sock` in the session's pipe directory, a thread per writer; removed by `NamedPipes::close_all`).
  The owner serves at most 64 connections (`MAX_WRITERS`), 8 from one writer process by its `SO_PEERCRED` pid (`Serving`, `MAX_CONNECTIONS_PER_WRITER`), refuses others at once, closes a connection idle for `WRITER_IDLE` (30 s, a read timeout) and stops a reply write after 5 s.
  `DosOpenQueue` falls back to `find_remote_queue`, whose `RemoteQueue` handle (`QueueManager::open_remote`, numbered with the process's own) connects to the owner and checks its `SO_PEERCRED` pid; a package's process (`inherit::confining_package`) finds only queues of its own package (`may_reach`, else `ERROR_QUE_NAME_NOT_EXIST`), the rule `DesktopLink::confine` uses for windows.
  On the owner's side, `owner_serves` makes an owner outside packages answer `ERROR_ACCESS_DENIED` to every request from a writer in another mount namespace (`/proc/<pid>/ns/mnt`, `bus::server::namespace_of`); an owner inside a package cannot tell writers apart (`doc/TODOs.md`).
  A thread waiting for the connection another thread of the writer uses (`RemoteQueue::lock_conn`) tries the lock in 10 ms steps that check `stop`.
  `write_remote` / `query_remote` send a `Request` frame in one write (op, event, length, address, priority, name; `Request::decode` strict); the writer notices a cached connection the owner closed with `poll` (`stale`) and connects again.
  `ask` sends a request again only when the owner closed the connection before taking it (EOF or reset with nothing answered, `EPIPE` on send); a late or broken answer is `ERROR_QUE_INVALID_HANDLE`, never a resend.
  The wait for the answer runs in 100 ms steps that check `stop`, which `DosWriteQueue` / `DosQueryQueue` set to `Loader::killed_or_ending` (`ERROR_INTERRUPT`); signals do not interrupt it, as the owner may already hold the element.
  `serve_writer` maps the writer's host pid to its OS/2 id (`SessionTables::os2_of_host`) and puts the element in with `insert_into` (the local write's limits).
  Reading, peeking and purging another process's queue are `ERROR_QUE_PROC_NOT_OWNED`.
  `add_named` lets a process outside packages record a name only packages' processes hold, and `choose_holder` picks the holder a writer opens (its package's, then one outside packages, then a package's); `Serving` counts places per writer and per other mount namespace (`MAX_CONNECTIONS_PER_NAMESPACE`), ADR-0172 addendum 2026-12-10.
  Package records (`session_threads.rs` `write_package_record` / `package_of`, `pkg-<host pid>` in the guarded directory, written by the anchor in `package_run.rs`'s `run_in_namespaces` or before `confine_process`) feed `owner_serves`' `writer_package` (part 2).
- **Shared semaphores across processes** (`shared_sem.rs`, ADR-0050) — named and `DC_SEM_SHARED` events, mutexes and muxwait lists live in a host-only sealed memfd (`SharedSems`, attached by `join_thread_session` → `attach_shared_sems`, passed to children by `admit_child` in `WARPINE_SEM_FD`):
  a header (magic, version 7, the generation word at offset 8, a used-slot bitmap from offset 4096) and 65536 4-KB slots (the memfd is sparse;
  scans visit only the slots the bitmap marks, `Locked::used`, and create / open sweep only the slot they find, `sweep_one`, the whole segment only when it is full) (`Slot::decode` / `encode`, every field checked;
  kind, generation, flags, name, post count, epoch, passes and who waits (a process and how many of its threads, forgotten with the process), owner + count + died record or a muxwait list — its kind and up to 64 records of shared handles at the slot's last 512 bytes —, up to 136 openers with OS/2 id, host pid, start time and count).
  A shared muxwait list (`SharedSems::create_mux`, `add_mux_record`, `delete_mux_record`, `query_mux`, `try_mux`) checks its records with `ipc::check_mux_records` (shared with the private lists) against the semaphores this process has open;
  `try_mux` finds its members by handle whoever has them open, sweeps them, and takes them under the one lock; `private_record_error` in `doscalls.rs` turns away private handles first.
  Handles are `SHARED_SEM_BIT | gen << 16 | slot` (`shared_sem::is_shared`).
  `with_lock` takes the in-process `exclusive` mutex and an `F_OFD_SETLKW` lock on the process's own description of the memfd (reopened through `/proc/self/fd`); a change bumps the generation and `FUTEX_WAKE`s every waiter (non-private futex).
  `doscalls.rs` routes on the handle bit (`shared_handle`) and on creation flags (`shared_sems_for`); waits go through `wait_shared_sem` (local waiter count for `ERROR_SEM_BUSY`, `wait_change` on the generation word, `SEM_POLL` slices).
  `SemaphoreManager::shared` lets `kind_of` / `is_event` / `is_shared_event` / `post_event` / `owner_ended` reach them, and `bump` also wakes the futex so mixed muxwait lists (`try_mixed_mux`, all under the segment's lock) sleep on it.
  `Slot::sweep` drops openers whose host process is gone, marks a mutex of a gone owner owner-died and frees semaphores without openers; `leave` does it for the ending process.
  Tests:
  `shared_sem.rs` (slot encoding and junk, handles, two simulated processes sharing events and mutexes, owner death, sweeping a killed process, busy close and a full segment, a waiter woken across instances, the API routing with a mixed muxwait list, muxwait slots and junk, shared muxwait lists of events and of mutexes across two simulated processes, and their API routing);
  `samples/shsem_test` + `test_shared_semaphores_between_processes`.

### Queues

OS/2 queues (`DosCreateQueue` / `DosReadQueue`) are named, prioritized message queues.
Each `OS2Queue` has a `VecDeque<QueueEntry>` and a condvar for blocking reads.
`DosWriteQueue` pushes an entry, the writer's address and count (`ipc::add_to_queue`; at most `MAX_QUEUE_ITEMS`, 65,536, past which `ERROR_QUE_NO_MEMORY`), signals the condvar and posts the reader's semaphore.
`DosReadQueue` and `DosPeekQueue` share `Loader::ask_queue`: the checks, the semaphore, and the wait.

---

## Presentation Manager (GUI)

**Modules:** `src/gui/renderer.rs`, `src/gui/sdl_renderer.rs`, `src/gui/headless.rs`, `src/loader/pm_win.rs`, `src/loader/pm_gpi.rs`, `src/loader/pm_types.rs`

The Presentation Manager (PM) is OS/2's GUI subsystem. Warpine implements it using **SDL** (window management, event handling, and hardware-accelerated framebuffer rendering via streaming textures).

### Three Execution Paths

`main.rs` selects an execution mode based on the executable's imports and environment:

- **CLI apps in a PM window** — the default for apps that do not import `PMWIN` (`run_vio_session` in `main.rs`).
  The PM desktop runs on the main thread with a host-owned frame showing the VIO buffer (see "VIO programs in a PM window" below); the vCPU runs on a worker thread.
- **CLI apps on streams** — `text_screen::on_streams` (ADR-0221):
  `WARPINE_HEADLESS`; `WARPINE_STREAMS`, which a Warpine parent sets for a child it gives streams (`streams_for`); or standard output a pipe or a regular file without `WARPINE_VIO=window`, which every start of a session of its own sets (`window_for`).
  The vCPU runs on the main thread.
- **PM apps** — SDL event loop runs on the main thread. The vCPU is spawned on a worker thread.
  Drawing goes through shared per-frame surfaces (see Rendering Pipeline); the few requests only the GUI thread can carry out — host clipboard, mouse capture — go through a channel (`GUISender` / `GUIReceiver`).

### Window Lifecycle

1. **WinInitialize** — Returns a handle to the anchor block (HAB).
2. **WinCreateMsgQueue** — Creates a `PM_MsgQueue` and maps the calling thread to it (`tid_to_hmq`). One queue per thread, as the PM reference says: a second call returns `NULLHANDLE`.
3. **WinRegisterClass** — Stores a `WindowClass` with the guest's window procedure address.
4. **WinCreateStdWindow** — Creates frame and client `OS2Window` entries in the `WindowManager` and the frame's drawing surface (from then on the compositor shows the frame), and returns the frame HWND.
5. **WinGetMsg** — Blocks on the message queue condvar until a message is available. Returns FALSE on WM_QUIT (ending the message loop).
6. **WinDispatchMsg** — Invokes the guest's window procedure via the callback mechanism (see below).
7. **WinDestroyMsgQueue / WinTerminate** — Cleanup.
   `WindowManager::destroy_mq` removes the queue and its pending messages if it is the calling thread's own queue (only the creating thread may destroy it; otherwise FALSE); the thread may then create a new one.
   Windows of the queue are not destroyed (the reference does not say they are); `WinPostMsg` to them returns FALSE and messages for them are dropped.
   `WinGetLastError` does not report the `PMERR_*` codes yet.

### Rendering Pipeline

Drawing in PM uses Presentation Spaces (HPS):

1. **WinBeginPaint** — Creates or retrieves an HPS for the window.
2. **GpiSetColor / GpiSetMix / GpiMove / GpiLine / GpiBox / GpiSetPel / GpiCharStringAt** — Update the presentation space state and draw, on the calling thread, into the surface of the frame the window belongs to.
3. **WinEndPaint** — Repaints the window's built-in controls on top and marks the frame dirty.

The GUI thread (`run_pm_loop` in `src/gui/renderer.rs`, backend `SdlRenderer` in `src/gui/sdl_renderer.rs`) works out where each frame goes and what changed, and a *compositor* (`src/gui/sdl_renderer/compositor.rs`) puts the frame surfaces and their chrome on the host window — see Compositing below.

**Surfaces.** `src/gui/surface.rs`:
each frame or dialog has a `Surface` (its client-area pixels, 0x00RRGGBB, top row first) in `WindowManager::surfaces`, shared as `Arc<Mutex<Surface>>`.
API threads draw into it directly with `DrawOp`s — `Box`, `Line`, `Text` (system font, line-box bottom at `y`), `TextFont` (GPI, baseline at `y`), `Pel`, `Clear`, `Smooth` (anti-aliased discs, rings, polygons and strokes of the built-in controls only, by 4 × 4-sample coverage;
`smooth_into` draws the same into the compositor's chrome, ADR-0140) — through `Loader::draw` (or a `Painter` for built-in controls), in PM coordinates (bottom-left origin, corners inclusive), clipped to the surface.

- *Read-back and mixes.*
  Because pixels exist as soon as the call returns, `GpiQueryPel` reads them back, and drawing honours the presentation space's foreground mix (`Mix`, the 16 `FM_*` raster operations of `GpiSetMix`:
  overpaint, XOR, invert, AND, OR…). Overpainted text is anti-aliased; text drawn with another mix uses whole pels (coverage ≥ 50 %) so XOR text can be undone.
  `GpiQueryPel` returns the default colour-table index of the pel when one matches (`CLR_BLACK` for black) and the RGB value otherwise, and `CLR_NOINDEX` outside the surface (colour tables and the background mix:
  see below).
- *Locking.*
  `Loader::draw` takes the window-manager lock, gets or creates the surface (`WindowManager::frame_surface`; dialogs get theirs on first draw), locks it, marks the frame dirty, releases the window-manager lock and draws.
  Marking dirty while the surface is locked means a composite that picks up the mark waits for the drawing to finish.
  The window-manager lock may be held while locking a surface, never the reverse, so the API threads and the compositor cannot deadlock.
- *Client draw targets*. A presentation space of a standard frame's client draws to `DrawTarget::Client(frame)`: the frame's surface, in the client's coordinates.
  `Loader::draw_clipped` looks up where the client lies in the surface (`WindowManager::client_view` / `target_view`:
  the client's `x`, `y`, `cx`, `cy`) and, when it is not the whole surface at (0, 0) — a horizontal frame scroll bar moves it up, a vertical one narrows it —, moves the operation there (`DrawOp::translate`, patterns included) and clips it to the client (its clip region intersected with the client rectangle, then moved).
  Without frame scroll bars the client is the surface and nothing changes. The read-backs follow:
  `GpiQueryPel` adds the origin and answers `CLR_NOINDEX` outside the client, `GpiBitBlt` takes a client source from its place (`BlitSource::Shared(surface, origin)`) and limits a client target to the client's extent, and `effective_clip` (`GpiQueryClipBox` …) is the client rectangle.
  Built-in controls keep drawing through `Painter` in surface coordinates (`get_abs_rect_in_frame` already includes the client's place).
- *Bitmaps and memory presentation spaces* (`src/loader/pm_bitmap.rs`). A presentation space draws into its *draw target* (`WindowManager::ps_draw_target`):
  the bitmap selected with `GpiSetBitmap` if any, else its window's frame (a client: `DrawTarget::Client`, above).
  `DevOpenDC(OD_MEMORY)` → `GpiCreatePS(hdc, GPIA_ASSOC)` → `GpiCreateBitmap` → `GpiSetBitmap` gives an off-screen PS whose drawing lands in `WindowManager::bitmaps` (each a `Surface`, kept true colour; the requested depth is only reported back).
  `WinOpenWindowDC` + `GpiCreatePS(GPIA_ASSOC)` gives a window PS; `GpiAssociate` re-associates.
  Bitmap data (`GpiCreateBitmap(CBM_INIT)`, `GpiSetBitmapBits` / `GpiQueryBitmapBits`, `GpiDrawBits`, `GpiLoadBitmap` of an `RT_BITMAP` resource — a `BM` file or the first entry of a `BA` array) is decoded and encoded by the codec at the top of `pm_bitmap.rs`:
  uncompressed 1/4/8/24/32-bit, both `BITMAPINFOHEADER` (cbFix 12, RGB entries) and `BITMAPINFOHEADER2` (cbFix 16–64, RGB2 entries), rows bottom-up padded to 4 bytes.
  Run-length encoded data (`BCA_RLE8` at 8 bits, `BCA_RLE4` at 4, `BCA_RLE24` at 24; `BCA_HUFFMAN1D` is refused) is decoded by `decode_rows` / `decode_rle` from `cbImage` bytes (required, and capped by `max_rle_len`):
  runs, end of row, end of bitmap, delta, and literal runs padded to 16 bits; pels a delta or an early end of row skips keep their value (`put_rows`); runs past the row end are cut off and a truncated stream stops.
  `GpiQueryBitmapBits` always returns uncompressed data and says so in the header.
  `GpiQueryDeviceBitmapFormats` lists (1, 24), (1, 1), (1, 4), (1, 8), (1, 32), and `DevQueryCaps(CAPS_BITMAP_FORMATS)` their number.
  `GpiQueryBitmapBits` writes the size and a standard colour table (black/white, the 16 VGA colours, or those plus a colour cube and grey ramp) into the caller's header.
- *Bit-block transfers.*
  `GpiBitBlt` (2, 3 or 4 points; device coordinates, rectangles exclusive at the top and right), `GpiWCBitBlt` and `GpiDrawBits` (target inclusive), and `WinDrawBitmap` (`DBM_STRETCH`, `DBM_INVERT`, `DBM_XOR`) share `Loader::blit`:
  the target is clipped to its surface, each target pel samples the source by nearest pel (stretching / compressing), and `DrawOp::Blit` applies a ternary raster operation (`rop3`:
  bit `P<<2|S<<1|D` of the `ROP_*` code) with the PS colour as the pattern.
  The source is read completely before the target is written, so overlapping copies within one surface are safe, and only one surface is locked at a time.
- *Colour tables.* `PresentationSpace` keeps colour values as set (`color_attr`, reported by `GpiQueryColor`) and resolved (`color`).
  `GpiCreateLogColorTable` switches to RGB values (`LCOLF_RGB`), loads entries (`LCOLF_CONSECRGB`, `LCOLF_INDRGB`) over the default table, or resets it; `GpiQueryRGBColor`, `GpiQueryColorIndex` (nearest entry) and `GpiQueryLogColorTable` read it, and `GpiQueryPel` answers in RGB in RGB mode, else with the table index of an exactly matching colour (RGB when none matches).
- *Shapes.*
  `DrawOp::Shape` rasterises a path (open or closed) with an `AreaFill` (an 8 × 8 `Pattern` with foreground mix and optional background mix) and a `Stroke` (colour, mix, 16-pel style, width up to `MAX_STROKE_WIDTH` = 32 pels, a square brush centred on the path).
  It marks the pels in a mask over the shape's area first — inside (pel centres between edge crossings, even-odd) and outline (Bresenham per segment, the style running on across segments) — and then paints each pel once, so XOR shapes can be undone and a filled outlined shape does not mix its boundary twice.
  A closed rectangle covers exactly the pels of `DrawOp::Box`; points are capped at `MAX_SHAPE_POINTS` and clamped to ±2²⁴.
- *Arcs* (`pm_shapes.rs`). Arcs lie on the unit circle transformed by the arc parameters (`ARCPARAMS` P, Q, R, S:
  x = xc + m(P cos t + R sin t), y = yc + m(S cos t + Q sin t); default a circle) and scaled by the FIXED multiplier m, generated as polylines with a point about every 2 pels (16–2048 per full turn).
  `GpiFullArc` draws the closed ellipse around the current position (`DRO_OUTLINE` / `DRO_FILL` / `DRO_OUTLINEFILL`; position unchanged);
  `GpiPartialArc` a line from the current position to the arc's start and the arc (degrees, counter-clockwise; position at its end);
  `GpiPointArc` the arc from the current position through two points, found as a circle in the parameters' unit space (collinear points or singular parameters give the straight path — Warpine's choice).
- *Regions and clipping* (`gui/region.rs`, `pm_region.rs`).
  A `Region` is a set of pels as y-bands (`y0..y1`, exclusive at the top, sorted bottom-up, never empty) of sorted, disjoint, non-touching x spans (exclusive at the right); touching bands with equal spans are merged, so equal sets compare equal.
  `Region::combine` sweeps the y breakpoints of both operands and combines the spans of each band (`SetOp` Or / Copy / Xor / And / Diff);
  `from_rects` (rectangles joined by halves through `combine`, a half within `MAX_BUILD_RECTS`, linear in each join), `from_rows`, `offset` (saturating at ±2²⁷), `overlap` (`RRGN_*`), `frame` (erosion by the box as erosion of the rows and then of the columns, the columns' by doubling:
  `run(a + b) = run(a) ∩ run(b)` moved down `a`, O(log d) combinations) and `rects(RectOrder)` build on it; every result is bounded by `MAX_REGION_RECTS` (16384, else the call fails).
  `Region::from_figures` clamps the brush to `MAX_BOUNDARY` and scan-converts through `RasterRows`, which merges a row's spans again as they pile up and gives up (`None`, so `PMERR_INSUFFICIENT_MEMORY`) past `MAX_RASTER_SPANS` (4 M) or `MAX_RASTER_STEPS` (64 M steps:
  spans pushed and edge pels walked). A boundary brush is swept along each edge by row runs (`brush_segment`):
  along a Bresenham walk x and y step one way only, so the pels a row's brush reaches lie between the first and last walk rows it covers, one span a row (before, a span per edge pel and brush row, so a 1000-pel brush along four 30 000-pel edges went past the limit).
  Regions live in `WindowManager::regions` (`RegionTable`, at most `MAX_REGIONS`, and at most `MAX_TOTAL_REGION_RECTS`, 1 M rectangles, in all:
  `create` and `set` are `#[must_use]` and refuse to go past it); a presentation space holds its clip region's handle (`clip_region`), its clip path as pels (`clip_path`) and their intersection (`clip`, recomputed by `WindowManager::refresh_clip`), which `ps_target` puts in `PsTarget::clip`.
  Every drawing call through a PS goes through `Loader::draw_ps` → `draw_clipped` → `Surface::draw_clipped`:
  with no clip it is `Surface::draw`; otherwise the area the operation can touch (`op_bounds`) is saved, the operation applied and the pels of that area outside the clip spans put back — one generic, pel-exact path for every `DrawOp` (mixes, patterns, text, blits), skipped entirely when the clip holds or misses the whole area.
- *Coordinate spaces and transforms* (`pm_xform.rs`, `pm_coords.rs`).
  `PresentationSpace::coords` (`CoordState`) holds the creation options (page units `PU_*`), the page size, the page viewport (`None` = default), the model transform, viewing transform and default view matrix as `MatrixLf`s (stored as the guest's FIXED / LONG elements, so a query returns exactly what was set;
  compositions are computed in `f64` as `Affine` and rounded back, overflow → `PMERR_COORDINATE_OVERFLOW`), the viewing limits and the graphics field.
  `CoordState::world_to_device()` composes model → viewing → default view → page viewport into an `Xform`; with the default state it is `Xform::IDENTITY` and `Xform::pt` returns points untouched (the identity fast path keeps all drawing bit-for-bit as before), otherwise points are rounded half away from zero and clamped to ±2²⁷.
  The transform is applied **when a primitive is called**, in the primitive:
  `ps_target` puts the `Xform` in `PsTarget::xform` and each primitive maps its world points with `PsTarget::dev` before building a `DrawOp`; area and path figures are stored in device pels (`figure_part` maps the current position; `Figures` keeps the figure's start in world coordinates for the current position after a closing line).
  The current position and `GpiQueryCurrentPosition` stay in world coordinates.
  Boxes stay `DrawOp::Box` while the transform is axis-aligned and become a four-point `DrawOp::Shape` otherwise; arcs are generated in device pels by `pm_shapes::*_arc_mapped` (the arc parameters followed by the transform's linear part, `pm_shapes::Lin`), curves from mapped control points (Béziers and conics are affine-invariant).
  Text maps only its start point (`char_string`):
  the advance in pels is mapped back to world coordinates for the new current position, the glyphs are not scaled, rotated or sheared.
  World rectangles (clip rectangles, `GpiWCBitBlt` / `GpiDrawBits` targets) map their corners as points and take the upright bounding box (`Xform::bounds`; `inverse_bounds` for `GpiQueryClipBox`).
  Viewing limits and graphics field are mapped to a device rectangle (`CoordState::device_limits`) and intersected into `PresentationSpace::clip` by `refresh_clip`, so every coordinate-state change calls it.
  Regions, `GpiBitBlt`, `WinFillRect`, `WinDrawText` and `WinDrawBorder` stay in device coordinates.
- *Saved states* (`pm_psstate.rs`).
  `GpiSavePS` pushes a `SavedPs` — a clone of the whole `PresentationSpace` (without its stack and brackets) plus the contents of its clip region — onto `PresentationSpace::saved`; cloning the whole struct means attributes added later are saved without touching this code.
  `GpiSetAttrs` / `GpiQueryAttrs` read and write the bundles field by field (`attr_of`:
  an `Attr`, its bundle offset and size, `check_value` as the matching `GpiSet*` call checks, `apply_value` / `current_value`);
  the `CHARBUNDLE` text fields (`usPrecision` = mode at 14, angle 24, shear 32, direction 40, `usTextAlign` 42 — horizontal `TA_*` in the low byte, vertical in the high byte, `char_align` —, extra 44, break extra 48, as in `<pmgpi.h>`) map to `PresentationSpace::text` (`pm_text::TextAttrs`), the `*_DEFAULT` values and a (0, 0) angle selecting the defaults as the single calls do.
  `samples/pm_charbundle_test/` (37 checks) runs as `gui_pm_charbundle_test_maps_the_character_bundle`.
  `GpiRestorePS` swaps the saved state in, keeping the identity fields (handle, window, DC, bitmap, origin), the open brackets and the remaining stack, writes the saved region contents back into the saved handle and destroys the clip regions nothing references any more.
  `GpiResetPS` starts from `PresentationSpace::fresh` (the constructor `create_ps` uses) and copies back what the level keeps.
- *Areas, paths and polygons* (`pm_area.rs`, `DrawOp::Figures`).
  Inside an area or path bracket `Loader::figure_part` adds a primitive's points to the bracket's `Figures` (current figure from the current position; `GpiMove` ends it; boxes and full arcs are closed figures; at most `MAX_SHAPE_POINTS`).
  `DrawOp::Figures` rasterises several figures in one pel mask like `DrawOp::Shape` (which is now its one-figure case):
  the inside by `FillRule::Alternate` or `Winding` (`region::scan_row`:
  crossings sorted, a running winding count), plus the pels of a `boundary`-wide square brush along the edges (1 = the inclusive model, 0 = `Edges::TopLeft`, leaving out the bottom and right edges, `BA_EXCL` / `FPATH_EXCL` / `POLYGON_EXCL`; wider = `GpiStrokePath`'s geometric line, up to `MAX_BOUNDARY_WIDTH` 64), and the stroke on top.
  `Region::from_figures` scan-converts the same way into rows for clip paths and `GpiPathToRegion` (within ±16384).
  Paths are `PathState::Open` / `Defined` / `Stroked(width)` (`GpiModifyPath`) and are taken by the call that uses them. Curves come from `pm_shapes.rs`:
  `cubic` (`GpiPolySpline`), `conic` (rational quadratic Bézier, weight = the reference's sharpness WD/DB, `GpiPolyFilletSharp`) and `poly_fillet` (parabolic fillets between the midpoints of the inner lines), 4–256 points each.
- *Patterns and line widths.* `GpiSetPattern` (`PATSYM_*`; the 8 × 8 bits are Warpine's own, the PM reference only pictures them:
  `DENSE1`–`8` ordered dither from 7/8 to 1/16, lines 4 pels apart for `VERT` / `HORIZ` / `DIAG*`, `DIAG2`/`4` doubled) and `GpiSetPatternRefPoint` give the `Pattern` of box and arc fills (set pels:
  foreground colour and mix; clear pels: background colour with the background mix, left alone by default) and the P operand of `GpiBitBlt` raster operations.
  `GpiSetLineWidth` (FIXED multiple of normal) rounds to whole pels (`cosmetic_pels`) for lines, box outlines and arcs; `GpiSetLineWidthGeom` sets the width of stroked paths (`GpiStrokePath`, `GpiModifyPath`).
  Plain boxes and 1-pel solid lines keep the cheaper `DrawOp::Box` / `DrawOp::Line`; patterned fills and wide or styled box outlines go through `DrawOp::Shape`.
- *Lines and text.*
  `GpiSetLineType` styles `GpiLine`, box outlines and arcs with a 16-pel mask (`DrawOp::Line::style`, `Stroke::style`; the dash lengths are Warpine's choice, `LINETYPE_INVISIBLE` draws nothing).
  A background mix other than leave-alone (`GpiSetBackMix`) fills a character string's box with the background colour before the text.
- *Presentation-space lifetime.*
  `WinBeginPaint` without a PS creates one that `WinEndPaint` frees, and reports the update rectangle (`pm_paint.rs`), which it empties; `WinGetPS` / `WinReleasePS` pair (`PsOrigin`).
  `DevQueryCaps` describes a 24-bit display the size of the desktop at 96 dpi.
- *Untrusted coordinates.* Coordinates come from the guest.
  Lines are clipped to the surface (Liang–Barsky) before Bresenham runs, box corners are clamped to one pel outside it, text positions to ±2²⁴, and surfaces to `MAX_SURFACE_DIM` (8192) per side; `WinSetWindowPos` and `WinCreateWindow` bound window positions and sizes to ±`MAX_WINDOW_COORD` (2²⁰).
  Nothing a guest passes can overflow the arithmetic or make one call run for long.
- *Size.* A surface covers the frame below its title bar and menu bar.
  `WinSetWindowPos` (`SWP_SIZE`), attaching a menu and interactive resizing resize it with `WindowManager::resize_surface`; `Surface::resize` keeps the bottom-left part of the old content (PM's origin), so an interactive resize shows the old picture until the application repaints instead of a blank window.
  `WinDestroyWindow` drops the surface.
- *Tests.* In test builds a surface can record the operations applied to it (`Surface::record`), so tests check what was drawn as well as the pixels.

**Compositing.**
`composite_and_present` snapshots the visible frames under the window-manager lock, brings the chrome cache up to date, lays the frames out (`place_frame`) and works out the damage; if anything changed it hands a `Scene` (frames back to front with their surfaces and chrome, the damage, the frames whose chrome changed, whether to redraw everything) to the `Compositor`:

- *Backends.*
  `SoftwareCompositor` keeps a desktop-sized buffer between frames, redraws only the damage into it and uploads only the damaged rectangles to one streaming texture on SDL's `software` renderer.
  `LayeredCompositor` keeps one texture per frame (client surface plus chrome, rendered at the origin) and one per open pull-down, and draws the desktop as textured quads with whichever SDL renderer the platform offers (OpenGL, Vulkan, Metal, Direct3D; `SDL_RENDER_DRIVER=gpu` selects the SDL_GPU-based one), with vsync (`SDL_RENDER_VSYNC`).
  A frame's texture is rendered in full (client and chrome) when it is new, its size or chrome changed, or after a full redraw.
  When only the client's pixels changed (`Surface::generation`, bumped by every `draw`, `put_row` and `resize`), just the changed rectangles are copied from the surface into the texture — clipped to the inside of the frame's border ring (`partial_upload`), since the client reaches the frame's bottom edge and the border is drawn over its last rows:
  each surface accumulates what it was drawn as a `Damage` (`Surface::take_changes`:
  rectangles merged only when they overlap or touch, so a change in one corner and one in another stay two small uploads, up to `MAX_DAMAGE_RECTS` before they collapse into their bounding box; a `DrawOp`'s bounds are computed before it is applied, text as full-width rows around its baseline), and the layered compositor takes them.
  Uploads go through `upload`, which checks that the rows SDL will read lie inside the source buffer (`upload_span`; sdl3-rs's `Texture::update` does not).
  Moving a window only changes where the quad is drawn.
  A client area the surface does not reach yet (a surface lagging a resize) is left out of the quads (`painted_parts`), so frames below show through as with the software backend.
  Frame textures are capped at `MAX_LAYER_DIM` (8192) per side.
- *Scale* (ADR-0159, step 2a). The desktop window holds `pels × dp` host pixels:
  made high-density, sized in points as `pels × dp / pixel density` (`desktop_window`, `scale::points_per_pel`), and each compositor's canvas gets the desktop's size in pels as its logical size (`present_in_pels`), so the renderer enlarges every frame; `xrgb_texture` sets nearest or linear scaling by whether the scale is whole.
  Host events reach the GUI in pels (`Compositor::to_pels`, `PixmapCompositor::to_pels`, SDL's `convert_coords`), and window sizes, pointer warps and the input method's rectangle, which SDL gives in points, are converted at their call sites; `read_back` samples an enlarged frame back to pels (`sample_to`).
  `scale::set_active` fixes the process's scale before the window is made.
- *Chrome at the scale* (ADR-0159, step 4). Warpine's own chrome is drawn on a `Canvas` (`src/gui/canvas.rs`):
  a buffer drawn on in pels at a scale, pel `i` at host pixel `round(i·dp)` from the top-left (`Canvas::at` for a part with its own buffer on the picture's grid), so one-pel lines fill a cell, text is drawn in its face at `px × dp` and icons and anti-aliased shapes are sampled at the scale; at dp 1 it draws exactly what drawing into pels did.
  The title bar, border, menu bar, pull-downs (`ChromeCache::paint_title` / `paint_menu_bar` / `paint_pulldown`, `Pulldown::path` naming the item it lists) and pop-up menus (`PopupMenu::pictures`) draw on it;
  a frame is drawn at a scale by `draw_placed_frame_at_scale` (the client from its surface's host-pixel copy, the cursor's cells enlarged, the chrome and open pull-downs painted at the scale, all inside a clip),
  which the desktop link's frame pixmaps (`RemoteDesktop::frame_at_scale`), the in-process software compositor (its `HostDesk`,
  composed rectangle by rectangle on the desktop's grid and presented 1:1) and the in-process layered compositor (textures in host pixels, drawn from their parts' cells into pel rectangles on the logical canvas) share;
  pull-down and overlay pictures are drawn at the scale too.
- *VIO text at the scale* (ADR-0159, step 2b part 4).
  At a fractional scale `VioWindow` renders the screen again with cells `ceil(dp)` times their size, reduces the view's part smoothly (`text_cells::reduce_smoothly`) and writes it into the surface's host-pixel copy with `Surface::put_hires`, which takes those pels as drawn; at whole scales the pels are enlarged.
- *Icons at the scale* (ADR-0159, step 5).
  `DrawOp::BlitAlpha` may carry a larger render (`HostImage`, the system icons' 64-pel PNGs, `assets::icon_host_image`); a surface at a scale draws it, resampled by `surface::resample_argb`, into its host-pixel copy, while its pels keep the 32-pel picture; `Canvas::picture` does the same for the chrome.
- *Who decides.* Warpine chooses only between layered and software. The graphics API under the layered one is the host's matter:
  `create_renderer` is given no name, so SDL takes the best its drivers offer, and `SDL_RENDER_DRIVER` (`opengl`, `vulkan`, `gpu` …) overrides it.
  What is composed (window order, chrome, shadows, motion, damage) is Warpine's own code and the same on each, and no OS/2 program can tell which is in use.
  To see it: `RUST_LOG=info` in a session that starts its desktop server, the line `[desktop] compositor: … (SDL renderer '…')`.
  The programs' own Vulkan (ADR-0217) has nothing to do with it: its finished pictures come in like any other drawing.
- *Choice.*
  `WARPINE_COMPOSITOR=software|layered`; by default layered on a real display and software on the `dummy` / `offscreen` drivers, whose output the golden-image tests compare.
  If no renderer can be created for the layered backend it falls back to software. The choice is logged at info level.
  The `gui_layered_compositor_*` integration tests run the golden (including typing into controls, which takes the partial-upload path) and drag/resize checks with the layered backend (on SDL's software renderer, under the dummy driver); `dump` reads its back buffer with `SDL_RenderReadPixels`.
  A render-device or render-target reset redraws everything (all textures are recreated).
- *Measured.* On a real display (2026-11-16, release build, 25 scripted title-bar drags of `samples/pm_menu_dlg_test` in 5 s, frame statistics):
  software 1.56 ms per composite, 1.31 ms of it presenting — the software present pushes the whole desktop image to the window system; layered 0.25 ms on `opengl`, 0.23 ms on `vulkan`, 0.25 ms on `gpu` (SDL_GPU).
  The accelerated renderers are equivalent, so SDL's default pick is kept (no preferred `SDL_RENDER_DRIVER`).
  `samples/pm_bench` reports the same guest-side rates under both compositors, since drawing happens on the API threads either way.
- *Decision: GPI stays on the CPU.*
  The GPU only composites finished window images; everything drawn inside a window (GPI, `WinFillRect`, built-in controls) is rasterised on the CPU into the window's surface.
  GPI promises pixel-exact results (Bresenham lines, inclusive box corners, line-type dashes), bitwise mixes and 256 ternary raster operations that GPU blending does not express directly, and immediate read-back (`GpiQueryPel`, `GpiQueryBitmapBits`), which on a GPU would stall and copy on every call; its many small immediate-mode calls would also gain little from GPU draw calls.
  If a GPU path is needed beyond the SDL renderer (for example for OpenGL forwarding), use `SDL_GPU`, already part of SDL3, rather than adding `wgpu` or raw Vulkan via `ash` — the conclusion 5thPlanet reached in its ADR-0019 / ADR-0020.
- *Damage.*
  The windows marked dirty since the last composite (`WindowManager::dirty`, taken under the lock) are mapped to the frame that draws them (`owning_frame`:
  the window itself, the frame of a client, or the frame above a control).
  For each such frame, and for each frame whose extent (frame plus open pull-down) or chrome changed, both the old and the new extent are damaged; so is the old extent of a frame that was hidden or removed.
  `src/gui/damage.rs` clips the rectangles to the desktop and merges touching ones, collapsing to one bounding box past `MAX_DAMAGE_RECTS` (8).
  Start-up, a host resize and an `Exposed` event redraw the whole desktop (`force_full`).
- *Redraw (software backend).*
  Each damaged rectangle is filled with the desktop colour and the frames reaching into it are drawn back-to-front, clipped to it (`draw_placed_frame`):
  client surface, title bar, border, menu bar, pull-down. Frames are shown once they have a surface. Each surface is locked only while it is copied.
  A frame is skipped where an *opaque* frame above — one whose surface covers its whole client area — hides it.
  Pixels are copied a row slice at a time (`blit_clipped`, `fill_clipped`).
- *Pull-down widths.* `pm_types::pulldown_w(parent, face)` is the width of the menu's layout (below), at least `MENU_DROPDOWN_W`.
- *Chrome cache.*
  Title bars, menu bars and open pull-downs are rendered into per-frame pixmaps (`ChromeCache`) and re-rendered only when the title, width, flags, focus or menu change; the window state is compared with the cached copy under the lock without allocating.
- *Upload (software backend).*
  Only damaged rectangles are uploaded, with `Texture::update` straight from the desktop buffer (viewed as bytes with `bytemuck::cast_slice`).
  Textures of both backends are sdl3-rs's lifetime-checked `Texture<'static>`, made from a `TextureCreator` kept for the life of the process (`Box::leak`) — no `unsafe_textures`.
- *Safe SDL only.*
  The GUI module is `#![forbid(unsafe_code)]` (one call the crate lacks, a cursor's picture at another size, is in `src/sdl_images.rs`, the host cursors at the display's scale:
  `pointer.rs`'s `cursor_pictures`, ADR-0159):
  wake-ups are a zero-sized `WakeEvent` pushed with `EventSender::push_custom_event` (the sender is `Send`), mouse capture uses `MouseUtil::capture`, and SDL3's per-window text input is started explicitly for each window.
- *Icon library* (ADR-0164).
  `icon_library.rs` embeds `assets/icons/breeze.pack`, every Breeze Icons name at 16 and 32 pels, which `assets/src/breeze_library.py` renders from the pinned archive `assets/src/breeze-icons.tar.gz` (`breeze.sh` runs it; the result is reproducible).
  `icon(name, cx)` binary-searches the sorted name table and decodes the PNG; every read of the pack is bounds-checked.
  `WrpLoadIcon` (`warpine_api.rs`, WARPINE.11) makes a pointer of it for guest code (`icon_library::pointer_image`).
  A second pack, `assets/icons/breeze-svg.pack` (`breeze_library.py … --svg`, ADR-0177), holds the icons' SVG sources, deflated, with the sizes Breeze draws each at:
  `render(name, px)` picks the source as the PNG builder does, inflates it and renders it with `resvg` (no text, fonts or raster images; an `<image>` resolves to nothing, so no file is read), kept in a cache of 256 renders per process; each pointer the library makes carries a render at its size times the session's scale as `PointerImage::hi`, drawn in its place at that scale.
  `libwps` uses it for the Workplace classes' icons:
  `wrp_wps_library_icon` (`wpobject.c`) loads a name once per process, `wrp_wps_file_icon_name` maps a file's extension to a Breeze name, and the folder, desktop, Drives, disk, root folder and data file classes override `wpclsQueryIcon` / `wpQueryIcon` with them.
- *Named icon packs* (ADR-0194).
  `assets/icons/tango.pack` and `oxygen.pack`, in the same format, hold the Tango and Oxygen themes' own 16- and 32-pel PNGs (names drawn at both sizes only, each image its size).
  `assets/src/icon_packs.sh` fetches the pinned archives (SHA-256), `icon_packs.py subset` cuts them reproducibly into `assets/src/<theme>-icons-16-32.tar.gz` (kept as the source, checked too) and `icon_packs.py pack` writes the packs.
  `icon_library::pack_of` sends a `tango:` / `oxygen:` name to its pack, any other prefix to none, a plain name to Breeze's; `render` gives nothing for a prefixed name (no SVG sources), so at a display scale its pointer is scaled.
- *Text.*
  `font.rs` caches each character's resolved face, advance and coverage bitmap in a per-thread cache (`with_glyph`), so measuring and drawing text takes no lock.
  Its caches (`BoundedCache`, also `glyph_transform.rs`'s) hash with `CacheHasher`, a multiply-rotate hash:
  the standard SipHash took most of an MLE's scrolling time in a debug build.

**Event loop.** Each pass rearms the channel's wake-up, drains queued `GUIMessage`s, handles input, composites if due, then blocks in `PmRenderer::wait_for_work`:

- *Waking.*
  `GUISender::send` and `WindowManager::mark_dirty`/`mark_all_dirty` call `GuiWake::wake` (`src/gui/message.rs`), so a draw from the guest thread (every draw marks its frame dirty) or a window moved by `WinSetWindowPos` ends the wait.
  Wake-ups are coalesced: only the first after each rearm reaches the hook.
- *How it blocks.*
  With a real video driver, `SdlRenderer` waits in `SDL_WaitEventTimeout` and the wake hook pushes an SDL user event, so input and wake-ups end the same wait.
  SDL's `dummy` and `offscreen` drivers have no input to block on (SDL would poll inside its wait), so there the loop waits on the `GuiWake` condition variable instead (`driver_can_wait`).
- *How long.* `wait_timeout()` picks the earliest of:
  the next frame when a composite is owed (the next deadline of `gui/pacing.rs`, one display frame apart, ADR-0052), the next scripted GUI step, and `IDLE_WAIT` (100 ms), which bounds how long state changes that arrive without a wake-up — such as `exit_requested` — go unnoticed.
- *Coalesced composites.*
  Drawing, `WinEndPaint` and `WinUpdateWindow` only mark the frame dirty; `poll_events` composites at most once per display frame, so a paint cycle of many primitives costs one composite (or a few, if it spans frame intervals — drawing outside `WinBeginPaint` shows up too).
- *Clipboard.* The host clipboard is read once at start-up and again on SDL `ClipboardUpdate` and `FocusGained` events, not on every pass.

**Frame statistics.**
`src/gui/frame_stats.rs` counts loop passes and composites (average and maximum composite time, present time, share of the desktop redrawn) and logs a summary every 5 s at debug level:
`RUST_LOG=warpine::gui=debug`. Use it to measure rendering changes.

**Smoothness.**
`ci/measure_smoothness.sh`, run in a desktop session, drives drag, resize, scroll and typing scenarios on the real display (GUI scripts, moves every 4 ms with `step 4`) and prints the desktop server's statistics per scenario:
frame-interval p50 / p95 / p99 / max while the screen changes, refreshes missed (intervals over 1.5 frames) and input-to-present latency (`WARPINE_DESKTOP_LOG` collects the server's log).
Frames are paced by the display (`gui/pacing.rs`:
the server reads the refresh rate and sends its period in `Welcome`), the server presents with vsync on real displays, a frame being painted (`PresentationSpace::painting`) is not composited, and a live resize is applied once per frame and shown with its repaint (`WindowManager::paint_pending`, ADR-0052).

**What a process costs** (ADR-0222).
`ci/measure_processes.py` prints, on the `dummy` driver and in scratch sessions, how long `hello.exe`, a WE program and `CMD.EXE /C` take to start, their CPU time and peak memory, and the CPU time and wake-ups a second of programs that wait:
`samples/idle_test` (a thread in each kind of wait), a VIO window, a PM window and the Shell's desktop (after `make -C apps`), each with the session's services.
The tests `idle_programs_use_almost_no_cpu`, `the_idle_shell_uses_almost_no_cpu` and `a_program_starts_within_its_budgets` hold these figures to budgets.
Measured 2026-12-23:
a waiting thread wakes ten times a second to see whether its process ends, an idle process uses under 1 % of a CPU, and a release build's `hello.exe` takes 20 ms of CPU and 30 MB at its peak.
A wait that can only look, at a child or a stream, takes its pauses from `interrupt::pause_between_looks`.

**Guest-side benchmark.** `samples/pm_bench` measures what an application sees:
GPI calls issued per second inside a paint, `WinSendMsg` and `WinPostMsg` round trips, `WinInvalidateRect` → `WM_PAINT` cycles, and the `WM_TIMER` rate of a 10 ms timer, each timed with `DosQuerySysInfo(QSV_MS_COUNT)`.
GPI calls rasterise on the calling thread, so its GPI figures include drawing the pixels (compositing is on the GUI thread; read it from the frame statistics).
`samples/pm_pel_test` checks read-back and mix modes from the guest side (`GpiSetPel`/`GpiBox`/`GpiLine` → `GpiQueryPel`, XOR / invert / leave-alone);
`samples/pm_bitmap_test` checks memory presentation spaces, bitmaps, `GpiBitBlt`, `GpiLoadBitmap` + `WinDrawBitmap`, colour tables and line types; `samples/pm_shapes_test` arcs, area patterns and line widths;
`samples/pm_region_test` regions, clipping, areas, paths, polygons and curves;
`samples/pm_textpos_test` text layout (character positions, width tables, text boxes, character attributes, rotated text), `samples/pm_xform_test` transforms, page units, `GpiConvert`, save / restore / reset and attribute bundles (with a golden picture of transformed shapes).
To compare two builds without a display:

```bash
printf '4500 quit\n' > /tmp/bench.script
SDL_VIDEODRIVER=dummy WARPINE_GUI_SCRIPT=/tmp/bench.script \
  cargo run --release -- samples/pm_bench/pm_bench.exe
```

### Input Handling

The GUI thread translates SDL input events into OS/2 messages:
- Keyboard events → `WM_CHAR` in the CHRMSG layout (flags in the low word of `mp1`, repeat count in bits 16–23, scan code in bits 24–31; character in the low word of `mp2`, virtual key in the high word).
  Typed characters come from SDL `TextInput` events, so shifted and non-ASCII characters arrive correctly; `KeyDown` carries only non-character keys and Ctrl/Alt chords.
  An input method's composition (`TextEditing`) is never the program's:
  the GUI thread draws it at the focused control's caret as its overlay (`gui/preedit.rs`, ADR-0197; `Input::Compose` from the desktop server).
- Mouse movement → `WM_MOUSEMOVE`
- Mouse buttons → `WM_BUTTONnDOWN` / `WM_BUTTONnUP` / `WM_BUTTONnDBLCLK`
- Window resize → `WM_SIZE`
- Close request → `WM_CLOSE`

OS/2 uses a bottom-left coordinate origin (Y increases upward), so Y coordinates are flipped during translation.

**The system input queue (type-ahead).** Keyboard and pointer messages are not posted to a window's queue on arrival:
they go into one queue in arrival order, `WindowManager::input` (`pm_input.rs`), as `InputEvent::Key` (WM_CHAR parameters, with the character `gui/typing.rs` found to belong to the key), `InputEvent::Char` (a character without a key), `InputEvent::Pointer` (a pointer message at a desktop point, hit-tested when read) or `InputEvent::Window` (a message whose window is already fixed).
`WinGetMsg` / `WinPeekMsg` (`next_message`) and the modal dialog loop (`setup_dlg_dispatch`) read a queue through `WindowManager::next_queued`, in PM's order:
`WM_SEM1`, posted messages in posting order, input (`next_input(hmq, …)`), `WM_SEM2`, `WM_PAINT`, `WM_SEM3`, `WM_TIMER`, `WM_SEM4` (`pm_input::Rank`; the PM Reference ranks `WM_TIMER` "lower than all other messages except WM_SEM4" and the system's `WM_PAINT` / `WM_TIMER` below `WM_SEM2`, which is "lower than any other message").
For input, the oldest event is resolved at that moment — a key to `key_target()`, the focus window *now*, a character encoded in that window's queue codepage (`char_message`) — and delivered only if its window belongs to the reading queue; otherwise it stays, blocks the events behind it and wakes that queue's thread.
So keys typed while the program is busy go to the window that has the focus once the program reads them — after a key whose handling called `WinSetFocus`, for example — as in PM, which handles one input event before routing the next.
Events for destroyed windows and characters the codepage lacks are dropped; at most `MAX_INPUT_EVENTS` wait. **Pointer input at read time (ADR-0051).**
The PM Guide routes a mouse message to "the window that is under the mouse pointer at the time the system reads the mouse input events", and input events "are strictly ordered so that a new event cannot be processed until all previous events are fully processed".
So a click or move on a client area or dialog is queued as `InputEvent::Pointer` (`push_pointer`), and `next_queued` first calls `take_up_input(hmq)`:
when the head of the input queue is a pointer event for that queue, `pointer_target` hit-tests it now — the capture window; for a move or a button-1 release the built-in control held with button 1 (`pressed_control_point`); else the frame under the pointer, dropped if the frame is disabled, the deepest visible window under the pointer (`window_under_pointer`, ADR-0058:
descends from the frame through the topmost child containing the point, statics and `#Menu` passed over, a disabled window stopping the descent, a dropped combination-box list first) — and a press not taken by the capture or a held control activates its frame (`activate_by_click`:
top of the Z-order, `WM_ACTIVATE` FALSE to the old frame then TRUE to the new one, posted, so read before the click) and, for button 1 beside the focused control of that frame, takes the focus from it (`click_beside_focus`); the event then becomes an `InputEvent::Window`.
Keys after the click therefore go to the frame it activated.
Clicks on frame chrome, the sizing border and the VIO window are the system's own and act on the GUI thread at once (`activate_on_arrival`); before activating, `pin_pending_input()` turns the waiting keys into `InputEvent::Window` for their current target, because they were typed for the old focus (pointer events stay as they are).
A click on a control changes no focus at read time: the control takes the focus when it handles the press.
`samples/pm_inputorder_test` checks the order and a click on a window moved while the program was busy.
The accelerator check (`translate_queued_accelerator`) runs on the message taken, as before.
`samples/pm_typeahead_test` types ahead while its client sleeps and checks where the keys landed.

**Fingers** (ADR-0240). SDL's own mouse events for touch are switched off (`desktop_events::take_fingers_from_sdl`, before `sdl3::init`).
`gui/touch.rs` (`Touch`) takes `Finger`s with their times and gives `Act`s:
it knows no SDL, no window and no clock, and its owner calls `tick` at `deadline`, when a resting finger becomes a long press.
It runs in whatever process draws the desktop: the server, or an `SdlRenderer` without one.
`desktop_events::touch_event` makes the mouse events; their `which` is `TOUCH`, which the protocol carries as `Input::Button { touch }` and `Input::Wheel { touch }` (then lines, not notches).

**The on-screen keyboard** (ADR-0215 stage 7, `gui/desktop_server/screen_keyboard.rs`).
`Panel` is the logic and the picture, without a clock, a socket or a window:
`saw` hears of taps, `takes` of the program's answer to a look, `settle` opens, closes and moves once the fingers rest; `Server::keep_screen_keyboard` does all that once in each pass of the loop.
**Two coordinate systems** meet in the server:
input comes, and the panel and the process manager are drawn, in the *screen's*; every client, `overlays`, `Typing` and `Server::damage` have the *desktop's*, `Panel::pan` pels lower.
`queue_input` and `compose` change one into the other for all input and all pictures, and what a program says for the host (a moved pointer, the text cursor's place) loses `pan`; damage in the screen's goes through `damage_screen`.

In the program, `SdlRenderer::touched` (`sdl_renderer/touch_press.rs`) holds a finger's press back until it moves or lifts, and then decides with the window manager's help (`loader/pm_touch.rs`):
the frame's border (`border_grasped`), scrolling (`scrolls_at`), or a drag; a tap goes where `meant_by_tap` says.
A window that should scroll by finger needs nothing but a standard scroll bar; a new control that scrolls without one joins `scrolls_at`.

**Clicks and swapped buttons** (`src/gui/clicks.rs`). The GUI thread rewrites each mouse button event before handling it (`SdlRenderer::pm_mouse`):
under `SV_SWAPBUTTON` the left and right buttons trade places, and a press's click count is Warpine's (`ClickTracker`:
the same button within `SV_DBLCLKTIME` and the `SV_CXDBLCLK` × `SV_CYDBLCLK` area centred on the first press; a press after a double click starts again), not SDL's, which follows the host's settings.
Host and desktop-server presses are counted; a script's presses keep the count they were given, so golden runs stay deterministic, but are swapped too.
The values come from `WindowManager::sys_value` (the set value, else the default).
The menu delays (`pm_menubar.rs`) read the same values and count only while `VK_BUTTON1` is down:
`hover_opens_now` (roll-down) and `rollup_waits` (a cascade from another row of the level stays until the pointer has been off its row for `SV_MENUROLLUPDELAY`), both replayed by `post_due_menu_hover`.

**Focus and built-in controls.**
`WindowManager::focus_hwnd` is the PM focus window (`WinSetFocus` / `WinQueryFocus`); `key_target()` sends keys to it, falling back to the active frame's client.
When a pointer event is read (`pm_input.rs`), `WindowManager::window_under_pointer()` delivers it to the deepest window under the pointer — a built-in control, a child window of any class — otherwise to the client (ADR-0058).
`pm_controls.rs` handles those messages for `WC_ENTRYFIELD`, `WC_MLE` and `WC_LISTBOX` — click-to-focus, caret, typing, Backspace/Delete/arrows/Home/End, Enter and Up/Down in the MLE, list-box selection and scrolling — and notifies the owner with `WM_CONTROL` (`EN_CHANGE`, `MLN_CHANGE`, `LN_SELECT`).
What belongs to one kind only is in `pm_entry.rs` (entry fields), `pm_listbox.rs` with `pm_listscroll.rs` (sideways), and `pm_mle.rs` with `pm_mlenotice.rs` (what an MLE asks its owner); what entry fields take, and overtyping, in `pm_fieldtext.rs`.
**Notifications** (`pm_notice.rs`, ADR-0249):
`WindowManager::notify_owner(hwnd, code, data)` only notes them; they are sent as calls of the guest at the end of the API call or call chain that caused them (`send_owed`, `owed_after_chain`), and before another thread's sent message is answered.
Never post a `WM_CONTROL` from a handler.
**A dialog's texts** with `%0` to `%9` are put together in `pm_subst.rs`, asked for step by step while `pm_dlgbuild.rs` makes the items.
The editing itself is pure logic in `pm_edit.rs` (caret positions in characters, CRLF as one unit, click-x → caret index via `font::text_width`), which keeps it unit-testable without a window;
its cached line wraps and widths (`WRAP_CACHE`, `WIDTH_CACHE`) are keyed by `MeasureKey { face, stop }`, kept whole, the face's `CjkRegion::Auto` resolved by the active codepage (`gui::font::resolved_region`).
**Selection and clipboard.** An `EditBuffer` holds an anchor besides the caret (`OS2Window::edit_anchor`); the selection runs between them.
Movement keys with Shift keep the anchor (extend), without it drop the selection (Left / Right then stop at its start / end); typing, Enter, Backspace and Delete replace or remove it.
Button 1 down in a text control makes it `WindowManager::pressed_control`; while held, it gets the pointer's `WM_MOUSEMOVE` and the release wherever the pointer is (`pressed_control_point()`, when they are read), so dragging extends the selection (a list box selects the item under the pointer); buttons use the same field to pop up.
The selection is drawn highlighted (`draw_edit_line`) while the control has the focus.
`EM_SETSEL` / `EM_QUERYSEL` (`MPFROM2SHORT(first, last)`) and `MLM_SETSEL` / `MLM_QUERYSEL` (anchor and cursor insertion points, `MLFQS_*`) set and report it in characters.
Cut / copy / paste / clear — the CUA keys Ctrl+Insert, Shift+Delete, Shift+Insert and `EM_` / `MLM_` `CUT` / `COPY` / `PASTE` / `CLEAR` — go through `WindowManager::clipboard_text`, which mirrors the host clipboard (copying sends it there and invalidates a guest `CF_TEXT` handle); pasting into an entry field stops at the first line break, control characters other than line breaks are dropped.
Mouse button messages carry the Shift / Ctrl / Alt state in `fsInp` (high word of mp2; the renderer keeps it from the last key event in `SdlRenderer::key_mods`), so Shift+click extends the selection.
While dragging, a pointer above or below an MLE or list box maps to the row just outside the view (`row_under_pointer`), so the view scrolls a row per pointer move (there is no timer:
a pointer held still does not keep scrolling).
PageUp / PageDown move by the visible rows less one (`EditBuffer::set_page_rows`; the MLE view scrolls by as many lines as the caret moved).
A read-only control (`ES_READONLY` / `MLS_READONLY` in its style, toggled by `EM_SETREADONLY` / `MLM_SETREADONLY`) applies a key to a copy of its buffer and drops the result if the text would change, so movement and selection work; only Copy of the clipboard commands applies.
**Focus notifications.**
Every focus change goes through `WindowManager::set_focus`, which posts `EN_` / `MLN_` / `LN_` `KILLFOCUS` to the owner of the control losing the focus and `SETFOCUS` for the one gaining it (`notify_focus`; other windows have none); a dialog's first focus control is set directly at creation and notifies after `WM_INITDLG` (`queue_dialog_start`).
`LM_DELETEITEM` / `LM_DELETEALL` keep the selection on its item, or clear it when the item goes. **Word wrap.**
With `MLS_WORDWRAP` (`MLM_SETWRAP` sets the style bit) `edit_buffer()` gives the `EditBuffer` a wrap width — the text area less the caret — and `lines()` returns display rows (`pm_edit::wrap_rows`:
break after the spaces that follow the last word that fits, spaces may hang past the edge, a word wider than the row breaks between characters;
each line's rows are kept in `pm_edit`'s `WRAP_CACHE`, by the font and tab stop that measure it (`set_wrap_cached`, `measure_key`), the wrap width and the line's text, so a large text is measured once and an edit measures only the lines it changed;
`mle_widest` keeps line widths the same way, `WIDTH_CACHE`; both hold at most `WRAP_CACHE_CHARS` characters, then start over).
Everything that works on lines — Home / End, Up / Down, page keys, clicks, painting, vertical scrolling — then works on rows.
At a soft wrap the caret position after the row's last character is the start of the next row, so End and vertical moves stop before the last character of a soft-wrapped row (`line_caret_end`).
**List selection modes.**
`OS2Window::listbox_sel` is a `pm_list::ListSelection` (selected set, cursor, anchor), changed through `Loader::listbox_update()` with the `ListMode` of the style (`LS_MULTIPLESEL` wins over `LS_EXTENDEDSEL`); the model keeps the mode rules (click / drag / cursor key / Space / `LM_SELECTITEM`) and the index shifts on insert and delete, and is unit-tested on its own.
Space arrives twice from a real keyboard — `VK_SPACE` on the key-down, `' '` from text input — so the list toggles on `VK_SPACE` and swallows the bare character.
**Double clicks.**
The renderer turns every second press of an SDL multi-click (`clicks` even) into `WM_BUTTONnDBLCLK` (`button_down_msg`); `dispatch_builtin_control` handles `WM_BUTTON1DBLCLK` as a press, except that a list box then sends `LN_ENTER` when an item is under the pointer, and `WinDefWindowProc` forwards it to the menu bar like a press.
**Caret blink.**
`SdlRenderer::caret_next` schedules a blink every `CARET_BLINK_MS`; `WindowManager::post_caret_blink()` posts `WM_TIMER(TID_CURSOR)` to the focus window if it is an enabled entry field or MLE and none is pending, and the control flips `OS2Window::caret_off` and repaints.
The interval is `WindowManager::cursor_rate_ms` (default `CARET_BLINK_MS`), which `WinQuerySysValue(SV_CURSORRATE)` reports and `WinSetSysValue` (873) changes (values ≥ 1;
it also keeps `SV_FIRSTSCROLLRATE` / `SV_SCROLLRATE`, and the values of `pm_win::SETTABLE_SYS_VALUES` within their ranges in `WindowManager::sys_values`; other indices fail with `PMERR_PARAMETER_OUT_OF_RANGE`, a Warpine restriction).
`SV_MENUROLLDOWNDELAY` delays a hover-opened cascade:
`mouse_menu_hover` records a `HoverWait` (`WindowManager::menu_hover_wait`) instead of opening, and the renderer's tick (`post_due_menu_hover`) replays the pointer move once it is due.
While a control is held (`pressed_control`) with the pointer outside it, the renderer's `drag_scroll_step` posts `WM_TIMER(TID_SCROLL)` first after `WindowManager::first_scroll_rate_ms`, then every `scroll_rate_ms` (`SV_FIRSTSCROLLRATE` / `SV_SCROLLRATE`, both `DRAG_SCROLL_MS` = 100 ms by default, unverified;
`WinSetSysValue` changes them) through `WindowManager::post_drag_scroll`, and the control replays the last pointer position (`drag_pointer`) through `control_mouse_move`, so a selection keeps scrolling while the pointer rests past the edge.
Text is measured in the face it is drawn in:
`pm_controls::system_font(cp)` / `measure_in(face)` and `Loader::control_face` give the CJK face of the control's queue codepage to caret positions, clicks, scroll offsets and word wrap (`pm_edit::Measure` is an `Rc<dyn Fn>` so the wrap can keep it); `WinMessageBox` wraps in the thread queue's face.
The focused entry field or MLE records its caret (`WindowManager::text_caret`, a `TextCaret` in frame-surface coordinates) when painted; the renderer turns it into a desktop rectangle (`text_input_area`) and passes it to SDL (`TextInputUtil::set_rect`, i.e.
`SDL_SetTextInputArea`) whenever it changes, so the host input-method window appears at the caret. Focus changes and input clear `caret_off`.
A scripted session never blinks (`caret_next` is `None`), so golden dumps do not depend on the phase. **Coordinates.**
A control's position is relative to its parent (the client, or a dialog), and a client's to its frame — (0, 0), below the title and menu bars; only frames carry desktop positions.
`get_abs_rect_in_frame` adds up that chain, so moving a frame (`WindowManager::move_frame`, used by title-bar drags) must change the frame alone; the client and controls move with it.
Dialogs use the same paths — see "Dialog System" below.

---

### One desktop per session: the desktop server (ADR-0052)

The PM programs of a session — each its own Warpine process (ADR-0020) — share one desktop owned by a **desktop server**, `warpine --desktop-server <session dir>` (`gui/desktop_server.rs`), which runs no guest code.

- **Connecting.** `main.rs` `desktop_link` calls `desktop::client::DesktopLink::open(session dir)` before the guest starts.
  The session directory is the named pipes' (`NamedPipes::session_dir`, made and joined first):
  by default the login's, so every Warpine program of the user shares one desktop (ADR-0163); `WARPINE_DESKTOP=local`, or no session directory, keeps the old in-process desktop.
  The pipe directory's sweep counts `desktop.sock` and `desktop.lock` among a session's own files.
  Under `desktop.lock` (an `flock` valid while the path names the locked inode, held through the handshake) it connects to `desktop.sock` or starts the server first, then exchanges `Hello` / `Welcome`:
  the desktop size and the client's **slot**.
  `Hello` carries a descriptor of the client's mount namespace (`/proc/self/ns/mnt`), as the bus's clients' does (`bus::server::namespace_of_fd`); the server reads its own once (`own_namespace`) and confines a client from another namespace or with none (`peer_confined`).
  `DesktopLink::confine` also sends `ClientMsg::Confine` (tag 15, one-way), which marks a client for good:
  that covers packages run without namespaces, which the server cannot otherwise tell (desktop protocol 19).
  `WindowManager::set_handle_slot` makes its window handles `(slot + 1) << HWND_SLOT_SHIFT | local` (`handle_in_slot`), unique in the session.
  A reader thread decodes the server's messages into an inbox and wakes the GUI loop.
- **Confined clients.** For a client marked confined the server enforces what its link already refuses:
  `call_allowed_when_confined` on calls to other programs' windows (`Failed`), `HostNotify` answered `ERROR_ACCESS_DENIED`, `SysColors` ignored, `Clipboard` taken only while the client is active and the clipboard sent to it only then (again when it becomes active, `send_clipboard`), `WarpPointer` only while it is active or holds a button.
  `desktop::services` counts the atoms and drag string handles a confined client adds per package (its mount namespace, or the client when that is unknown):
  at most `MAX_CONFINED_ATOMS` (1024) and `MAX_CONFINED_STRINGS` (8192) distinct names of `MAX_CONFINED_NAME_BYTES` (1 MB) in all, past which the use just added is taken back and the call fails (`PMERR_HEAP_OUT_OF_MEMORY` / `PMERR_INSUFFICIENT_MEMORY`); it deletes only names its package holds (integer atoms, ≤ `MAX_INTEGER_ATOM`, are nobody's:
  any client deletes them, and the link does not count them in `own_atoms`), and they go when the package's last client leaves:
  `Services::held` keeps each name's text with its count, and `client_gone` deletes the counted uses one at a time, stopping when the handle no longer names that text or the atom is locked.
  A drop on a package's window gives it the strings of the items (`WinCall::StrGive`, sent by the source before `DM_DROP`, and again with `back` when the window never got it), so that it can delete them.
  For every client the pointer capture goes only to the client with the active frame or the one holding a button (`may_take_pointer`); a refused `Capture(true)` is ignored.
  `DesktopModel::confine` (on a namespace-confined `Hello` and on `Confine`) tells the model which clients are confined:
  a confined client's report of an active frame counts only while it is active, after the user's last press or key went to it (`input_owner`, set by `route_pointer` and `key_routed`), once after another program's forwarded `WinCall::Activate` or `SetPos` with `SWP_ACTIVATE` (`asks_activation` → `activation_asked`;
  cleared by the user's next press or key), or for its first active report within `STARTUP_ACTIVATION` (5 s) of its `Hello` (`connected`) if no input went to another client since;
  a refused report is answered `Deactivate { frame, new_active, seq }` with the report's number (ADR-0108).
  Its overlay is taken only while it may take the pointer, read after the update's activation report, and overlay and capture go once it is neither active nor holding a button (`revoke_pointer`, after every update, ack and report, and `revoke_confined` at the end of `dispatch_input`; `Effects::capture_lost` releases the host capture).
  `DesktopLink::handshake` names a connection closed or reset on the `Hello` as an older Warpine's server (protocol 17) to be restarted, and a version mismatch both versions.
- **Socket and protocol.** `desktop::transport`:
  `SOCK_SEQPACKET`, reached as `/proc/self/fd/<dir fd>/desktop.sock` (no 108-byte path limit), mode 0600, peers checked with `SO_PEERCRED`, one descriptor per packet at most (`SCM_RIGHTS`, received `MSG_CMSG_CLOEXEC`).
  `desktop::proto`:
  one message per packet (≤ 128 KB), a `u16` tag and little-endian fields, decoded strictly — counts, lengths (`MAX_TEXT`), coordinates (±`MAX_COORD` = 2^24, so `Rect` arithmetic cannot overflow) and enumerations bounded, trailing bytes refused.
- **System colours (ADR-0154).**
  `win_set_sys_colors` changes the process's table, then sends `GUIMessage::SysColors` (options, each changed index once) to the GUI thread, which forwards it as `ClientMsg::SysColors` (or, with a local desktop, sets `sdl_renderer::set_desktop_bg`).
  The server (`Server::sys_colors`) checks and applies it, sets the desktop background (`desktop_bg`, a process-wide atomic the compositors read) and sends `ServerMsg::SysColors` (all 41 colours) to the other clients and to a client connecting after a change; `pump_remote` takes it with `SysColorTable::set_all` and `broadcast_sys_color_change`.
- **Pictures.** `SdlRenderer` has a `Host`:
  `Local` (SDL window, compositor, event pump, mouse, pointer) or `Remote` (`compositor::RemoteDesktop`, `gui/sdl_renderer/compositor/remote.rs`).
  Everything else — scenes, chrome caches, damage, input handling — is shared.
  `RemoteDesktop::compose` renders each frame of the scene into a `desktop::pixmap::SharedPixmap` (sealed memfd;
  the only `unsafe` of the feature, bounded row copies) exactly as the layered compositor renders its textures (`draw_placed_frame`, partial updates of `Surface::take_changes`, the text cursor), plus pixmaps for open pull-downs and the pop-up menu, and sends `Update { active, raised, items, damage, overlay }`;
  new pixmaps go over once with their memfd (`NewPixmap`).
  The server maps them read-only after checking seals and size and composites with `PixmapCompositor` (ADR-0161):
  on a real display (or `WARPINE_COMPOSITOR=layered`) `TextureCompositor` keeps a texture per pixmap (keyed by slot and id), marks the areas of each `Update`'s damage stale, uploads them when the pixmap is next drawn and draws the items' parts as quads, within a texture budget whose least recently drawn textures go first; otherwise `CpuPixmapCompositor`, the software compositor fed from pixmaps:
  the result is the in-process desktop pel for pel (all golden tests pass through the server; `gui_in_process_desktop_matches_the_server` keeps the local path covered, the `gui_layered_compositor_*` tests run in-process).
- **Stacking and activation.** `desktop::model::DesktopModel` (pure, unit-tested):
  one stacking order of `(client, frame)`; a client's frames keep its own Z-order in the slots they hold, frames it raised (`WindowManager::raised_frames`, filled by `z_push_top`) go to the top, new frames appear on top, and a client can name only frames of its own slot.
  A client's report of its active frame that is *newer* than its last makes that frame the session's active window, raises it, and sends the previous holder `Deactivate` (`WindowManager::deactivate_frame`:
  `focused_hwnd` cleared, `WM_ACTIVATE` FALSE posted, title redrawn).
- **Activation reports (ADR-0108).** Reports are numbered (`proto::Activation`):
  - `WindowManager::activation_report` gives the next number after a change of `focused_hwnd` or a claim (`claim_activation`:
    `set_active_window`, `switch_to_frame`, `activate_by_click`, `activate_on_arrival`, `SWP_ACTIVATE`, `attach_vio_window`), and repeats the last report otherwise.
  - `Update` and `Ack` carry the report.
    `Loader::report_activation`, after every API call (`handle_api_call_ex`), sends a changed one in a `WinCall::Report` call to `SERVER_ADDRESS` and waits; the answer is the session's active frame (`session_active`).
    The responder's `WinCall::Activate` sends it with `notify` before its answer.
  - `Deactivate` carries the number of the report it answers; `deactivate_frame` ignores it when the program reported since or holds an unreported claim.
  - The link's reader thread hands `Deactivate` and `Active` to `Responder::take_activation` at once, in order with the answers to the program's calls.
- **Input.**
  The server queues SDL input (host or `WARPINE_GUI_SCRIPT`, which runs in the server; host files dropped as one `Input::Drop`, see "Drag and drop") as `proto::Input` (`gui/desktop_events.rs` converts both ways; consecutive moves merge) and hands it out in order (ADR-0160):
  pointer → the client topmost under the pointer, holding a button or the capture (`route_pointer`); keys and text → the active frame's client; everything → a client with an open pop-up menu.
  With no frame active (its only window hidden), Ctrl+Esc goes to the session's Task Bar's client, else to the client active last (`window_list_key_target`), and that client's pop-up may show as the user's key went to it; a key release that goes nowhere leaves `input_owner` as it was.
  The client handles it as its own window's event (`pump_remote`) with `WindowManager::input_tag` set:
  input events it queues carry the token, and `pop_input` sends `Ack` (with the active frame) when the last of them is read; an event the GUI thread used itself is acknowledged at once.
  Events for a client go to it while earlier ones are unread (`InFlight`, up to `MAX_IN_FLIGHT`); an event for another client waits only while an unread button, key, text or drop (`moves_input`) is out, so input stays strictly ordered across programs (ADR-0051) and a program slow to read pointer moves holds up no one.
  Targets are looked up without side effects (`pointer_target`, `key_target`) and a button is routed only when sent.
  A drag start (`DrgDrag` → `drop_pointer_input`) takes over queued pointer input. An event unread for `INPUT_STALL` (5 s):
  the client is marked unresponsive, its unread events stop counting and input goes past it.
- **Hostile clients (ADR-0156).** The main thread never waits on a client:
  `Client::send` uses `Conn::try_send` (`MSG_DONTWAIT`) and keeps what the client's queue had no room for in its `Outbox`, flushed each loop (`OUTBOX_RETRY`); over `MAX_OUTBOX_BYTES` the client is killed (`Client::kill`).
  The acceptor only accepts and checks the peer; each connection's thread does the handshake (`HANDSHAKE_TIMEOUT` via `Conn::set_recv_timeout`, at most `MAX_HANDSHAKES` at once) and then reads (`serve_client`), taking a `Credit` per message (`MAX_QUEUED_MESSAGES`) that the main thread gives back.
  The reader frees its slot after sending `Gone`.
  `DesktopModel` keeps at most `MAX_CLIENT_FRAMES` places per client; `PixmapCompositor::compose` culls covered parts (`visible_parts`).
- **Scripts and dumps.** A `dump` waits until queued input has been read (≤ 3 s), sends every client `Flush` and captures after their `FlushDone`.
  Clients of a scripted session (`WARPINE_GUI_SCRIPT` set) blink no caret, run no drag-scroll timer and warp no pointer (`SdlRenderer::scripted`).
- **Lifetime.**
  The server ends on `Quit` (desktop closed, script `quit`; clients get `Quit` and end), when no client came within 10 s, or `DESKTOP_LINGER` (2 s) after the last client left; it then removes its socket and lock under the lock and tries to remove the session directory.
  It does not end while it waits for programs to come back (below).
  A malformed client message ends that client only; its program finds no slot to return to and ends. The server's log goes to `WARPINE_DESKTOP_LOG`.
- **A server that dies (ADR-0224).** `Server::keep_state` keeps `desktop.state` in the services directory (`desktop::state::SessionState`:
  slots with process ID, start time and confinement, stacking, switch list, atoms, strings, colours, locale, scale, desktop size, the clipboard's serial, the GUI script's start; strictly decoded, fuzzed as `desktop_state`):
  before a call that changes the tables is answered (`keep_before_answer`), when a client comes or goes, else at most each `STATE_PERIOD`.
  Every end on purpose removes it (`begin_quit`, `try_exit`, `shutdown::remove_own_socket`), so one found by `Server::start` means a crash, if one of its programs still runs.
  `start` writes the death into it before anything else, so that servers dying as they start are counted.
  - In the program, `DesktopLink` stays the same object. Its reader thread ends the waiting calls, then `rejoin`s:
    under `desktop.lock` it connects, or starts the server if there is a record (again if that one ends too), and says `Rejoin { slot }` in place of `Hello`.
    Its `Wire` holds the connection of the moment and a `generation`; picture messages go through `send_to` with the generation they were made for, and the few messages of `kept_while_down` wait for the next server.
    `lost` is true only when no server followed.
  - The server gives a slot back (`Slots::give`) only to the process the record names.
    Slots not taken yet are given to nobody, and `look_after_returning` cleans them up once their process has ended.
    `DesktopModel::restore` holds each frame's place until its client's first update.
  - `pump_remote` sees the new generation (`RemoteDesktop::on_a_new_server`) and `send_again` tells the server the rest:
    pointer, text kind, capture, system-modal box, the clipboard's text, and lets held keys and buttons go; the next composite sends every picture.
  - State the server alone holds for programs must join the record, or be sent again by `send_again`.
- **Calls on other programs' windows (phase B, ADR-0053).**
  `Loader::remote_pmwin` (`loader/pm_remote.rs`), at the head of the PMWIN dispatcher, takes the calls of `REMOTE_CALLS` whose window handle is of another slot (`WindowManager::is_foreign`) and makes them with `DesktopLink::call`:
  `Call { id, hwnd, WinCall }`, waiting for `Answered` at most `CALL_TIMEOUT` (5 s; a lost link ends the wait).
  The server's `desktop::calls::CallRouter` forwards it to the client of the handle's slot (`handle_slot`) as `Called` under its own id, passes back only that client's `Answer`, and refuses at once (`Failed`) a handle without a slot, the caller's own, an empty slot, or a 33rd call in flight; calls to a client that leaves are refused, unanswered ones forgotten after `CALL_EXPIRY` (10 s).
  The owner's link reader thread answers through `Responder` (implemented by `Loader`) from its window manager:
  `Describe` builds a `WindowInfo` (process and thread, parent, owner, style, id, position, `query_swp_flags`, `is_window_visible`, class name, text) that serves all the query calls; `Word` uses `query_window_ulong` / `query_window_ushort`; `SetPos` runs `set_window_pos` and makes a state change at once with `finish_minmax` (no `WM_MINMAXFRAME`:
  it would need the window's thread); `Show` and `Activate` share `WindowManager::show_window` / `set_active_window` with the local calls. Rule:
  no thread waits for an answer under the window manager's lock, so two programs calling each other cannot deadlock.
  A failed or unanswered call reports `PMERR_INVALID_HWND`.
  The server also tells every client the session's active frame (`Active` → `WindowManager::session_active`, reported by `WinQueryActiveWindow` through `active_window` while none of the program's frames is active), and frames sent to the bottom (`z_push_bottom` → `lowered_frames` → `Update::lowered`) go below every other program's frames.
- **Sent messages between programs (ADR-0054).**
  `WinSendMsg` (920) and `WinSetWindowText` (877, a `SetText` call answered from the window manager) are in `REMOTE_CALLS`.
  The receiver's `Responder::answer` returns `None` for `WinCall::Send` and queues a `SentMessage` (server id, window, message) in the window's `PM_MsgQueue::sent` (at most `MAX_SENT_MESSAGES` 64), waking the queue's thread.
  That thread runs it wherever it reads or waits for messages:
  `next_message` returns `Got::Sent` before any queued message (`WinGetMsg`, `WinPeekMsg`, `WinWaitMsg`), the modal loop in `setup_dlg_dispatch` checks `take_sent` each pass, and `remote_send` checks it while waiting.
  `run_sent` starts a call chain with `CallStep::send` (guest procedure or built-in handling), `inter_thread_send` (so `WinInSendMsg` is TRUE) and `ChainThen::AnswerSent { id, after }`;
  `sent_done` answers with the first result (`Failed` when the step was skipped because the window is gone) through `DesktopLink::answer`, then `AfterSent` reruns the API, goes back to the modal loop, or marks the thread's send to be resumed and reruns `WinSendMsg`.
  The sender's `remote_send` starts the call with `begin_call` and a `CallWaker` that notifies its queue, records it in `WindowManager::remote_sends` (`RemoteSends`:
  per-thread stack of call ids, `resume` marks), and loops:
  `poll_call` (or `wait_call` without a queue), then `take_sent`, then the queue's condition variable for up to 100 ms.
  The server does not expire `Send` calls (`WinCall::expires`).
  `WinDestroyMsgQueue` and thread end answer the queue's waiting messages `Failed` (`drain_sent` → `refuse_sent`); thread end abandons the thread's own sends (`forget_remote_sends`).
- **Lists, broadcasts, state changes and hooks across programs (ADR-0055).**
  A `Call` at `proto::SERVER_ADDRESS` (0) is answered by the server (`calls::server_answer`):
  `Clients` (connected slots) and `Stacking` (`DesktopModel::stacking`, top first), as `WinReply::Handles` (≤ `MAX_HANDLES`).
  A call at a `proto::slot_address` (handle prefix, no window part; `pm_remote::wm_slot_address`) is about that program:
  `Children` (its desktop windows top first; at a window, its children) and `Broadcast` (`broadcast_for_other`:
  posts, `BMSG_POSTQUEUE` to every queue, or for `BMSG_SEND` a `SentMessage` with no id per window — no answer awaited).
  `Loader::desktop_windows` merges the own and other programs' lists by the server's stacking (`merge_by_stacking`); `pm_enum.rs` (`EnumTable` in `WindowManager::enums`, at most `MAX_ENUMS` 64) serves `WinBeginEnumWindows` (702) / `WinGetNextWindow` (756) / `WinEndEnumWindows` (737).
  `WinBroadcastMsg` calls `broadcast_to_others` for the desktop and `BMSG_POSTQUEUE`.
  A `SetPos` with `SWP_MINIMIZE` / `SWP_MAXIMIZE` / `SWP_RESTORE` does not expire (`WinCall::expires`); the caller waits in `remote_wait` (shared with `WinSendMsg`, resumed per ordinal:
  `AfterSent::Resume`), and the owner's `set_pos_for_other` queues `SentKind::MinMax` for the frame's thread, whose chain calls the client with `WM_MINMAXFRAME` and the `minmax_swp` words as its block (`CHAIN_BLOCK_BYTES` 48 ≥ `SWP_STRUCT_SIZE`); `sent_done` (`SentFinish::MinMax`) makes the change unless the client said TRUE.
  `run_sent` puts the queue's send hooks (`send_hook_steps`, `fInterTask` TRUE) before the procedure; the answer is the last result only when every call of the chain ran.
- **The session's shell services (ADR-0056).**
  `desktop::services::Services` (pure, unit-tested) keeps the session's switch list (`SwitchEntry` with an owner slot and an `auto` flag; 256 in all, 64 per client; owner-only change / remove; `client_gone` drops a client's entries) and system atom table (`pm_atom::AtomTable`, names as UTF-8).
  The server answers `Switch*` / `Atom*` calls at `SERVER_ADDRESS` from it; errors come back as `WinReply::Error(PMERR_*)`.
  In the program, `pm_switch.rs` routes every switch-list call to the server when `shared.desktop_link` is set (`session_call`, `to_entry` / `swcntrl_of` convert titles with the thread's codepage);
  `WindowManager::add_frame_switch` / `forget_switch_windows` only note a `SwitchAdd` / `SwitchForget` for `FCF_TASKLIST` frames;
  the notes go out without the window manager's lock (`pm_switch::take_switch_notes` / `send_switch_notes`, as `DesktopLink::notify`, id 0, no answer) after every API call (`Loader::report_activation`), in `report_host_change` and after answering another program's call (`pm_remote` `answer`);
  an add whose frame was destroyed before it went is dropped.
  `pm_atom.rs` routes the system table (`session_atoms`) the same way. The window list:
  Ctrl+Esc in `SYSTEM_ACCELS` → `WM_SYSCOMMAND(SC_TASKMANAGER)` → `show_window_list` sends a `GUIMessage::PopupMenu` of the visible entries as `MIS_SYSCOMMAND` items `SC_WINDOWLIST_FIRST + n` (handles kept in `WindowManager::window_list`), and `window_list_pick` switches to the one chosen (`switch_to_other_program` for a foreign frame).
  DDE:
  `WinCall::DdeTargets` at a slot address answers `Windows { pid, hwnds }` (`WindowManager::dde_targets`);
  `give_shared_block` allocates a block in the session's arena, writes it, gives it to the receiver's process and releases the sender's hold;
  `remote_batch` (`RemoteSends` now a stack of batches per thread, `remote_resuming` to skip preparing them again) carries `WinDdeInitiate`'s sends, `respond_to_other_program` / `post_to_other_program` the rest.
- **Drag and drop between programs (ADR-0057).** `pm_drag.rs`'s loop builds each step of the conversation as `DragAction`s in `DragTable::run` (`DragRun`:
  actions left, stage, the link call waited for, the last reply, the pids the `DRAGINFO` went to).
  `drag_target_at` asks the server `FrameAt` (answered from `DesktopModel::frame_at`, the topmost picture, after turning PM coordinates into the desktop's) and, for a foreign frame, that program `DragTarget` (its `window_under`, answered with `Windows { pid, [hwnd] }` when the window is in that frame).
  `drag_action` makes a `CallStep` for a local window or a `WinCall::Drag { msg, pdinfo, x, y }` for a foreign one, giving the `DRAGINFO` to the pid first (`give_drag_block`).
  `drag_advance` runs consecutive local steps as one chain (`ChainThen::Drag` → `drag_chain_done`) and a remote one with `begin_call` + a waker on the thread's queue, polling it and running `take_sent` messages with `AfterSent::Drag` (→ `drag_after_sent`:
  back to `drag_advance` while `run.active`, else to `drag_continue`); `drag_wait` runs sent messages too (`FeedStep::Sent`).
  The target's `Responder::answer` registers the `DRAGINFO` (`accept_draginfo`:
  a block of the arena it holds, items bounded by its size) and queues `SentKind::Drag`; `run_sent` builds the step with `drag_step` (container → owner `CN_*`), `sent_done` answers `SentFinish::Drag` (no call:
  `DOR_NEVERDROP`). `WinCall::Drag` does not expire; its `DM_DROPHELP` (F1:
  `DragFeed::help` → `FeedStep::Help`, the target kept in `DragTable::help` until `drag_end`) is answered on the link thread by posting the message (`post_drop_help`;
  in the same program the post holds the `DRAGINFO` in `help_holds` so the first of source and target to free it only lets go, and a built-in container or value set turns it into a `DropHelp` owner call, `builtin_drop_help`, freeing it after);
  `pm_xdrag_test` checks it across programs, `pm_drag_test` the value set's `VN_DROPHELP`).
  On the session's desktop `drag_block_alloc` takes `DrgAllocDraginfo` / `DrgAllocDragtransfer` blocks from the arena (`DRAG_SHARED_FLAGS`, giveable) and `drag_block_free` releases the hold;
  `drg_transfer_to_other` gives a `DRAGTRANSFER` array to the window's process and sends or posts through `remote_pmwin` (a send resumes through `WinSendMsg`'s ordinal, whose stack layout is the same);
  `drg_push_draginfo` gives the `DRAGINFO`.
  String handles go to the server (`hstr_add` / `hstr_delete` / `hstr_text` / `hstr_bytes` → `StrAdd` / `StrDelete` / `StrName`, `Services::strings`, text converted with the thread's codepage, at most `MAX_STR_TEXT`).
- **The process manager (ADR-0231).**
  `gui/desktop_server/processes.rs` is its window and what keys and presses do to it (`Manager`, `Window`, pure and unit-tested), `processes/draw.rs` its layout and drawing on a `Canvas`, `processes/serve.rs` the server's side.
  `Server::manage` sees each input first; its pictures are composed above every overlay.
  The list comes from the process keeper, `src/keeper/`, a process outside every sandbox:
  `scan.rs` tells which processes are the session's (this user's, started when their record says, running Warpine's executable), `proto.rs` is strictly decoded (fuzz target `keeper_proto`), and `mod.rs`'s `end` opens a pidfd before it checks.
  While the window is open the server asks each client once a second how long a queue has been left unread (`UnreadAsk` → `Unread`; `loader/pm_answering.rs`, whose `Reading` marks a queue as being read).
  *Close* is `CloseWindows` to a client, a `SIGTERM` by the keeper to any other; *Force close* a `SIGKILL`.
  The menu entry (`CMD_PROCESSES`) is `ClientMsg::ShowProcesses`, heeded only as `processes_chosen` says. Tests:
  `keeper`, `processes`, `pm_answering`, `tests/integration/processes.rs` with `samples/pm_processes_test`, and `gui_the_user_ends_the_shell_in_the_process_manager`.
- **Scope.** Text-mode programs keep their own window (the VIO window owns the display).

Tests:
`desktop::proto` (round trips, every cut and extended packet, hostile values, the largest messages fit), `desktop::transport` (boundaries, descriptors, peer, a deep directory, `try_send` on a full queue, receive timeouts), `gui::desktop_server` (hostile peers, ADR-0156:
a silent handshake, a client that stops reading, a slow reader, credit), `compositor::culling_tests`, `desktop::pixmap`, `desktop::model` (interleaved stacking, foreign frames, lowered frames, activation reports, pointer and key routing,
pop-ups, damage), `desktop::calls` (forwarding, answers once and only from the callee, refusals, the limit in flight, clients that leave, expiry, sends that do not expire), `desktop::client` (handshake, inbox, lost link, the lock,
calls and answers, answers given later and wakers), `pm_remote` (sent messages queued and refused, run first by `WinWaitMsg` with `WinInSendMsg`, modal loop and resumed sends, nested sends, `SetText`, `WM_MINMAXFRAME` asked and obeyed,
send hooks first, `Children` / `Broadcast` answers, stacking merge, enumeration), `pm_enum` (snapshots, bounds), `desktop::services` (entries seen by all and changed by their owner, frames' and programs' entries removed, limits,
the shared atom table, the session's drag strings), `pm_switch` (the window list, Ctrl+Esc), `pm_input` (acknowledgements, drags), `pm_types` (handle slots, foreign handles, the session's active frame, lowered frames), `desktop_events`,
`remote.rs`;
`samples/pm_twoproc_test` + `gui_pm_twoproc_test_*`, `samples/pm_xproc_test` + `gui_pm_xproc_test_calls_on_another_programs_windows`,
`samples/pm_recover_test` + `gui_two_programs_keep_what_they_had_on_a_new_desktop_server` (with `gui_a_killed_desktop_server_comes_back_with_its_programs`, `gui_a_package_s_program_comes_back_on_a_new_desktop_server`),
`samples/pm_xshell_test`, `samples/pm_xdrag_test` + `gui_pm_xdrag_test_drags_between_programs`.

### The system message bus (ADR-0166)

One broker per session routes typed messages between processes, as D-Bus does on a Linux desktop.

- **Where:** `src/bus/`. `types.rs` holds the IDL types that travel (`Type`), their signature and the CDR checker (`check`:
  a non-empty sequence of elements that take no bytes, `takes_no_bytes`, is refused, and a body is walked in at most `MAX_CHECK_STEPS`, 8 × `MAX_BODY`, values; `bus_api.rs`'s `bus_put` / `bus_free_value` keep the same budget);
  `proto.rs` the messages, strictly decoded; `broker.rs` the rules without sockets (names, calls, signals, a package's policy); `server.rs` the process (`warpine --bus-server <session dir>`, seccomp role `BusServer`, network `none`;
  each client has a writer and a reader thread feeding one bounded channel to the broker's loop (`sync_channel(MAX_EVENTS)`, 4096:
  a flooding client's reader waits), the reader started only after `Connected` is queued, so a `Hello` never arrives for a client the broker does not know yet); `client.rs` a process's link (`BusLink`:
  open or start the broker and the launcher under `bus.lock`, `Hello`, requests, calls, the inbox); `launcher.rs` the session's launcher (`warpine --bus-launcher`, ADR-0167 step 2).
  The guest's calls are `loader/bus_api.rs` (WARPINE.15–28; 28, `WrpBusQueryCallerAccess`, asks the broker for a call's caller's package and grants, `QueryCaller`, and compares the path with them on the host, `vfs_package::package_access`, ADR-0167 step 3).
- **A call's path:**
  `WrpBusCall` reads the `any` (the TypeCode from the kernel's records, the value by the i386 C layout), encodes it in CDR, and waits on the link; the broker checks the body against its signature and the caller's policy, delivers it with an id of its own, and routes the callee's `WrpBusReply` back under the caller's serial; the reply is decoded into `SOMMalloc` blocks under a new TypeCode.
- **Policy:**
  a package's process says its policy in `Hello` (sent by Warpine's host code from `SharedState::bus.policy`, set in `run_package`) on the link it opens before its sandbox closes; what it starts gets a link the broker made for it (`NewLink`, `WARPINE_BUS_FD`), bound to the same policy (`Broker::adopt`).
  The broker listens on an abstract address (`bus.address` in the services directory), which a package's Landlock scope keeps its processes from (ADR-0167 amendment).
  `Broker::may_own`, `may_call` and `may_hear` apply the policy; `may_emit` keeps a package from emitting on an interface under `org.warpine` (such an emit reaches nobody).
  An unanswered call is kept for `CALL_LIFETIME`, `proto::MAX_CALL_WAIT` (60 s, `WrpBusCall`'s longest timeout) + 10 s.
- **Host settings** (ADR-0204, 0225, `src/settings/`): `table.rs` has one row for each user setting (`SETTINGS`:
  option, variable, key, kind of value, default, scope), and names every other `WARPINE_*` variable in `NOT_SETTINGS`; a test finds a variable in neither, and writes the manual's table.
  `start.rs`'s `take_settings` is `main`'s first step:
  it takes the options before the program's name and the file's values, puts them into the variables that are not set (an option also over one that is), and runs Warpine again with them, together with the graphics drivers' switches, so readers, child programs and servers only know variables.
  A confined child cannot read the file: `pass_to_child` gives it the drives and overrides (`WARPINE_PASSED_SETTINGS`).
  What serves the whole session is started with `without_run_only`, which takes out the protections an option switched for one run (named in `WARPINE_RUN_ONLY`).
  What starts Warpine for a guest puts `END_OF_OPTIONS` (`--`) before the program.
  `file.rs` is pure (the schema over the rows and `wap::manifest::parse_document`, `render` writing it back; shared with the fuzz target `host_settings` by `#[path]`), `mod.rs` reads it once per process before any confinement (`current`;
  `WARPINE_SETTINGS_FILE`, none in unit tests), mounts its drives (`DriveManager::mount_settings_drives`, `usable_drives` leaving out a missing folder or one overlapping another drive), passes the drives and overrides a package may know into its namespaces (`pass_to`), and serves `warpine --settings` (`parse_command`, `apply`, `write` through a renamed temporary file).
  CONFIG.SYS's `COUNTRY=`, `CODEPAGE=`, `SET LANG=` and `SET LC_…=` go to `Os2Locale::from_host_and_config` after the variables (*Starting locale and codepage*).
  Packages' overrides (ADR-0211 step 4) are `[package-N]` tables there:
  `parse_grant` reads a grant word, `apply_override` changes a manifest's `Permissions` (called once, in `run_package`, after the kept portal grants), `denies` answers for one file (the portal).
- **Services** (ADR-0186, `src/services/`):
  `svc.rs` (the `.SVC` keys on `wap::manifest::parse_document`, shared with the fuzz target `svc_file` by `#[path]`; `run_services` for CONFIG.SYS's `run`), `plan.rs` (`start_order`:
  depth first over `after`, a cycle reported by name; `Starts::next`:
  the restart policy, backoff and limit, no processes), `manager.rs` (`load_services` through a drive manager of drive C, `run`:
  the lock `services.lock`, the mark `services.started`, a loop over an `mpsc` channel fed by one reaper thread a running service and the bus thread, `restart_due` on each turn;
  `answer` serves `org.warpine.Services`, arguments a struct named after the method as `somidl -s bus` sends them; `ask` / `print_status` for `--start` and `--status`;
  `spawn_manager` for `main.rs`'s `start_session_services`, called by `confine` before Landlock).
  The bus launcher's `service_provider` / `launch_manager` start `warpine --services` for the manager's own name or a service's `provides`, counted in the launcher's start limits.
- **Services that die** (ADR-0223):
  `services/record.rs` keeps `services.running` (each process and its start time, so that a reused PID is not taken for it); a new manager's `take_on` watches those through `ProcessHandle` and reads an end it is no parent to see from the pidfd (`exit_status`; `Ended::Unknown` when the kernel does not tell).
  The record's parser is in `session_records.rs`, fuzzed there.
  `plan.rs`'s `Rejoin` says when a lost bus is tried again; the Shell does the same with a PM timer (`bus_lost`, `rejoin` in `wpshell.c`).
  The broker's numbers start at `random_seed`, and it answers `DONE_NO_LAUNCHER` once its launcher is gone, upon which `bus_api.rs` starts the provider.
  `main.rs`'s `start_session_services` names the service the program itself is (`service_run_as`). The tests kill the processes:
  `a_killed_bus_gives_errors_and_starts_again`, `a_killed_service_manager_s_services_are_taken_on`, `a_killed_shell_gives_errors_and_starts_again`, and `gui_a_killed_desktop_server_ends_its_programs`.
- **Asynchronous I/O** (ADR-0185, `src/loader/wrp_io.rs`): `SharedState::io_pool` holds the process's queues (`IoQueue`:
  depth, event semaphore, the requests in flight and the completions not collected, a `closed` flag) and the worker pool (a job list and its condvar; a worker is made when a request finds none idle, up to `MAX_WORKERS`, and runs until the process's end).
  `WrpIoStart` checks each request (`read_request`, over `Loader::sized_record`:
  the buffer writable for a read, its bytes taken for a write, none in the thread-local page a worker cannot reach) and counts it in flight before queueing it.
  A worker carries it out with a `Loader` of its own (the same VM and shared state) and never through the calling-thread paths:
  file reads and writes at an offset through `clone_host_file` (`pread` / `pwrite`), at the position through `io_target`; named pipes through their connection's `read` / `write` with the queue's cancellation as the stop; anonymous pipes, FIFOs and sockets wait in `POLL_SLICE_MS` slices (`wait_fd`) and receive or send with `MSG_DONTWAIT`, so the process-wide socket error is never touched.
  `complete` records the completion (dropped once the queue is closed) and posts the semaphore through `sem_mgr`.
  `WrpIoCollect` waits with `wait_sem`, as an event semaphore wait does (signals, the process's end).
- **The input method calls of programs** (OS2IM, ADR-0215 stage 4, `src/loader/im32.rs`): all state is `Im32`, a field of the window manager.
  `joined` turns it on; everything else in `pm_input.rs`, `pm_types.rs` and `sdl_renderer.rs` asks an `im_*` method that says nothing for a process that has not joined.
  - A composition (`InputEvent::Compose`) and its result (`InputEvent::Result`) wait in the system input queue.
    `take_up_input` gives the head one to `im_input` once no sent message waits, so the instance holds what the messages under way tell of.
    `find_queued` gives no input while messages wait to be run.
  - `im_default` is default processing:
    called from `im_message` (`def_window_proc`, the built-in classes, `ImIsIMEMessage`), or at once for a window without a procedure of its own.
    It sets `drawn`, which `im_drawn` gives to the preedit overlay, asks for the list, and puts a result's characters at the head of the input queue (`undelivered` holds it until then; the next composition drops it).
  - What the server is to hear is a `Want`, sent by the GUI thread (`send_wants`) as `ClientMsg::InputMethod`. `Typing::do_wants` does what a program asks once no question is under way, and only for the program that shows the composition.
- **Input methods** (ADR-0215, `src/input/`):
  `proto.rs` (the messages of all three links, decoded strictly; it names no other module, for the fuzz target `input_engine`), `rules.rs` (`Core`:
  one question to the engine at a time, the rest behind it, everything answered once and in order; `Do` is what the service is to do), `service.rs` (`warpine --input-service`:
  a reader thread for each link and one main loop; `sandbox::confine_to_links`, `Role::InputService`), `launcher.rs` (`warpine --input-launcher`:
  starts the service and the engine in use, again by `services::plan::Rejoin`, and goes to another when the desktop asks, `ChoiceMsg`; `choice.rs` reads the user's input methods from the profile; a service or an engine is noticed by its link's end, not by polling), `client.rs` (the desktop's side:
  `Launched::hear` gives a new `Link` for each service and what the launcher says of the input methods, `Asker` asks it), `try_engine.rs` (`warpine --try-engine`:
  steps on standard input, one line of words for each answer). Every process gets its link as its standard input. `engine.rs` says what an engine is:
  `file_of` (a path, or the ID of a package in `C:\WARPINE\APPS`), `command`, which marks the process (`WARPINE_AS_ENGINE`), and `own_session`, by which `PipeDir::from_env` and `SessionDir::from_env` give an engine's package a session of its own once the package starter was asked in the desktop's (`PipeDir::started_in`);
  `package_run.rs`'s `run_package` leaves out the grants, the bus, the portal and the desktop for it, and `Plan::keep_to_itself` puts an empty folder in the place of its data folder.
  `sdk_tests.rs` holds the SDK's side, `crates/warpine-os2/src/ime_wire.rs` and `sdk/libc/wrpime.c`, to `proto.rs`: a change of the messages goes into all three.
  An engine's messages have a length before them on its handles 0 and 1 (`frame`, `Frames`).
  The engine runs at `MAX_PROCESS_DEPTH`, so that it starts nothing, and through `pm_startapp::spawn_following`, so that it ends with the launcher.
  What is typed is never logged. **In the desktop server:**
  `commands.rs`'s `desktop_server` starts the launcher through the package starter, outside the sandbox the server has from its first program (`client::from_env`, `package_starter::start_input`; its engine is `WARPINE_INPUT_ENGINE`'s, else the user's choice) before the server is confined; `gui/desktop_server/typing.rs` (`Typing`, no process or socket) holds the order:
  `head` says whether the input at the queue's head goes, waits or is gone, `field` and `answer` take the program's and the engine's answers, `tick` the limits.
  A key press with its text is asked about in two steps, `ServerMsg::FieldAsk` to the program and then `Request::Key` to the service.
  The program's process answers in `SdlRenderer::answer_field` when `WindowManager::input_done` says that every thread that read input came back for more (`handling`), seen in two passes, so that what the program asked of the GUI thread meanwhile, such as a menu, is done.
  `input_type` is what the focused window takes; in a text window `loader/kbd_reading.rs` says it, from how the program reads (`reads`) and whether it looked for a key in vain (`looked`), a child's through a report in shared memory (`WARPINE_KBD_REPORT`).
  `gui/desktop_server/overlays.rs` draws the candidate list and the input bar as items over all windows (`OVERLAY_SLOT`; `beside` finds the floating bar's place, `Typing::bar_is` is told it for the pointer), and `Typing::on_overlay` takes the pointer's input on them.
  The list needs `ClientMsg::TextArea` to say that a composition shows.
  A GUI script begins once the engine is ready, and a dump's `.input` record then has the keys' times. `learned.rs` (ADR-0227) holds what engines keep:
  a package's anchor process, which no sandbox confines, prepares the folder, and `namespace::Plan::keep_to_itself` mounts it in the place of the package's data folder, so the engine never sees its host path and no policy names it.
- **The host's session bus** (ADR-0171, `src/hostbus/`): Warpine's own D-Bus client, not the session's broker:
  `message.rs` (the wire format; calls written little-endian, any message read within limits, fuzzed as `hostbus_message`), `mod.rs` (`HostBus::session` from `DBUS_SESSION_BUS_ADDRESS`, the `EXTERNAL` login, `Hello`, `call` skipping other messages, `notify` and `notification_capabilities`, `escape_markup`); `notifier.rs` (step 2:
  `HostNotifications` keeps a connection and the `body-markup` answer, made again once after a failure; `RateLimit`; `Notifier`, the desktop server's worker thread, so its main loop never waits on the host's bus:
  a `HostNotify` call is answered through `Incoming::Notified` when the host has; `show_here` for `WARPINE_DESKTOP=local`); `warpine --host-notification` uses it under the desktop server's confinement; `appearance.rs` (the Settings portal's reduced-motion preference, ADR-0216, asked once on a thread by `gui/motion.rs`).
  `WrpNotifyHost` (`warpine_api.rs`) sends `HostNotify` through the desktop link, which a package's link refuses (`call_allowed_when_confined`), and waits up to `HOST_NOTIFY_TIMEOUT` (16 s); `notifier::Target` reads `WARPINE_NOTIFICATIONS` (step 3:
  `desktop` never asks the host, `host` turns a failure into `ERROR_GEN_FAILURE`, shown nowhere).
  Tests pin `WARPINE_NOTIFICATIONS=desktop` (`PINNED_ENV`), so no run reaches the desktop of whoever runs them; those about notifications set it back.
  The integration test `notifications_reach_the_hosts_desktop` serves a fake bus on a socket (it answers SDL's own calls too).
- **IDL bindings** (step 3): `somidl -s xbus` writes the same as `<stem>_bus.xh` over the C++ bindings (`Bus::cpp`:
  the skeleton calls `somSelf->op( &ev, … )`, and a proxy class `<Class>_BusProxy` holds a call's first four arguments; `samples/som_bus_test`'s `som_bus_cxx.exe`).
  `somidl -s bus` (`src/somidl/emit_c/bus.rs`, a child of the C emitter so it shares its type names) writes `<stem>_bus.h`, inline C:
  per operation a struct of its `in` arguments and a function giving their TypeCode (a struct named after the operation, a member per argument), a proxy `<Class>_BusCall_<op>` (the reply's TypeCode must equal the result's, `TypeCode_equal`, else `ERROR_INVALID_DATA`;
  the value is handed over and its outer block freed), `<Class>_BusEmit_<op>` for a `oneway` operation, `<Class>_BusSubscribe`, and the skeleton `<Class>_BusDispatch`, which checks the arguments' TypeCode, calls the method through the usage bindings, boxes the result in a `SOMMalloc` block and frees it with `WrpBusFreeAny` after the reply (CORBA's C mapping:
  a result's blocks are the caller's). An enum is 1-based in C, 0-based in CDR: `bus_api` converts.
- **Warpine's services** (step 4, `sdk/include/wrpsvc.idl`):
  the broker puts the sender's package ID in every call and signal it delivers (`Delivery::package`, `WRPBUSMESSAGE.szPackage`), so a service decides by it.
  `org.warpine.Settings` is the desktop server's (`Server::settings_signal`):
  at the first colour change while a broker runs it joins the bus (`BusLink::join`, connecting only:
  its seccomp role refuses `exec`, and without a broker nobody listens), owns the name and emits `ColorsChanged` on `/org/warpine/Settings`, and `CountryChanged` and `LocaleChanged` when a program's `WrpSetSessionLocale` changed the session's locale (`ClientMsg::Locale`, a `locale_names::Said` as text, parsed again by the server and every program;
  relayed to the others as `ServerMsg::Locale` and kept for those connecting later; each takes it into its `SharedState::locale`, a leaf lock read through `locale()`).
  `WPSHELL` serves `org.warpine.Shell` and `org.warpine.Notifications` (`Notify`;
  `NotifyEx` with actions, answered with an id, its `ActionInvoked` / `Closed` sent from `WM_WRPHOSTNOTE` to the caller alone by `WrpBusEmitTo`, the broker's `EmitTo`, protocol 3;
  ADR-0171 addendum) through the generated skeleton (`ChooseOpener` shows the Shell's own modeless "Open with" window, the user picking among `QueryOpeners`' programs, ADR-0167 addendum 2026-12-16;
  `apps/wpshell/Makefile` runs `somidl -s h,ih,bus` on the IDL), reading the bus when `WM_WRPBUS` comes to its object window:
  `OpenObject` and `OpenFile` open the default view (`_wpViewObject`); a package caller gets `Denied` for any object it did not make (ADR-0170 step 1:
  `CreateObject`, `SetObjectData` and `DestroyObject` make and change its own shadows, IDs `<PKG_<ID>_…>`, owners in the user profile's `WrpWPS:Owners`, `package_setup` checking every setup key; step 2:
  `WPProgram` too, its keys per class in `package_keys` (`FOR_SHADOW`, `FOR_PROGRAM`), `EXENAME` its main program by name, written as its `.WAP` that `package_file` finds in `C:\WARPINE\APPS`, the made setup string in the Shell's log; a package's shadow keeps its `TITLE`, which `wpSetTitle` would pass to the shadowed object).
  A package's own `Win*Object` calls (step 3) reach the same methods from `src/loader/pmwp_objects.rs`:
  `Workplace::package` (the process's bus policy), `shell_bus` over the process's early bus link (`BusAnswer::Value` / `Refused` / `Unreachable`, only the last falling back to the in-process records),
  `shell_args` writing the struct the skeleton takes (named after the method, `flags` last), and `Store::map_shell` / `shell_id` / `shell_handle` / `unmap_shell` keeping handles `0x0004xxxx` with the Shell's IDs in the package's profile.
  At its start the Shell's `package_objects` also removes every object in `WrpWPS:Owners` whose package no `.WAP` in `C:\WARPINE\APPS` has (step 4), with its record, and for a file whose full name (`DosQueryPathInfo`, so `..` is resolved) is outside `C:\WARPINE\DATA\<ID>\` or whose extension runs (`EXE`, `COM`, `CMD`, `BAT`, `WAP`, `DLL`, `REX`, `ERX`, `PIF`, `SYS`);
  `Notify` counts the sender (ADR-0171 step 3, `sender_admits`:
  5 in 10 s, a package by its ID, other programs together, the rest dropped and logged), queues the notification and answers at once;
  the Shell's `host_notes` thread hands it to `WrpNotifyHost` (the summary `<ID>: title` for a package), and only when that answers `ERROR_NOT_SUPPORTED` (no host service, or `WARPINE_NOTIFICATIONS=desktop`) queues it for Warpine's desktop, shown when its own `WM_SHOW_NOTES` comes (a message without parameters, so another program's shows only what is queued):
  a titled frame at the desktop's bottom right for 8 s (at most 8 at once), a package's ID in its title.
  The queues are under `note_lock`, as the two threads share them.
  A skeleton answers a SOM exception with the error its id names (`org::warpine::Shell::Denied` is `org.warpine.Shell.Denied`, `WrpBusReplyException` in the generated header).
- **Activation** (ADR-0167 step 2) is the broker's:
  a call to a well-known name nobody owns, from a caller whose side of the policy allows it, is held (`Broker::held`, answered `DONE_STARTING` at once, which makes the caller's link wait up to the hold, 15 s), and the broker sends `Start { name }` to the launcher on their private pair (`LaunchMsg`).
  The launcher (`bus/launcher.rs`, started by the broker's starter with the other end, `WARPINE_BUS_LAUNCH_FD`) finds the provider (`provider_in`:
  `SHELL_PROGRAM` for `org.warpine.Shell` / `.Notifications`; else the first `C:\WARPINE\APPS\*.WAP`, by file name, at most 256, whose manifest's `[bus] provides` lists it), starts `warpine <it>` without a parent's variables (`PROCESS_ENV`), within its limits (`Limits`:
  not again while it runs, 4 starts in 15 s), and answers; the held calls are delivered when the provider owns the name, or answered "no such name" when nothing provides it, and "not started" (`DONE_NOT_STARTED`) when a limit refuses, the start fails or the hold passes.
  `NameHasOwner` (`BusLink::has_owner`) asks for a name without starting anything. A package's calls start providers too.
  Without a launcher (`WARPINE_BUS_LAUNCHER=off`, or one that failed), `Welcome.activates` is false and a caller outside packages does it itself, as in ADR-0166 step 5:
  on "no such name", `bus_provider` / `bus_activate` start the provider as a session process and the call is made again every 100 ms for up to 15 s.
  A package started either way sees its `.WAP` as `argv[0]`.
- **Testing:**
  `bus::broker`'s tests drive the rules directly; `bus::client`'s run a broker on a thread of the test; `samples/bus_test` runs end to end (`programs_talk_over_the_session_bus`), `samples/som_bus_test` through `somidl`'s bindings (`som_interfaces_cross_the_bus_through_somidl_bindings`, and `bus_bindings_*` in `somidl`'s tests); the fuzz target `bus_proto` covers the decoders.

### PM Typography (IBM Plex)

All Presentation Manager text is drawn by `src/gui/font.rs` from the IBM Plex
outline fonts vendored in `vendor/ibm-plex` (SIL OFL 1.1) and embedded in the
binary. The VIO text-mode console is separate and keeps its 8×16 bitmap font.

- **Faces.** IBM Plex Sans, Mono and Serif in Regular/Bold/Italic/Bold Italic,
  plus IBM Plex Sans JP, KR, TC and SC (Regular) for CJK. Faces are parsed
  lazily and zero-copy (`gui/face.rs` `Face`, on `skrifa`, ADR-0119), so the large CJK files cost
  nothing until a character needs them.
- **`FontSpec { family, bold, italic, px }`.** `px` is the line height
  (ascent + descent). `FontSpec::SYSTEM` is Plex Sans at 16 px, matching the
  16-px rows the PM layout uses; title bars use `FontSpec::SYSTEM_BOLD`, the title centred between the controls, whose pictograms follow OS/2 Warp 4 (`draw_chrome_button`, ADR-0140).
- **Face-name mapping.** `FontSpec::from_facename()` maps the FATTRS face name
  by case-insensitive substring: Courier / System Monospaced / System VIO →
  Mono; Tms Rmn / Times New Roman → Serif; anything else (Helv, WarpSans,
  System Proportional, unknown) → Sans.
- **Fallback.** Each character is looked up in the requested Latin face, then
  the CJK faces in an order chosen by the active codepage (CP932 → JP first,
  CP936 → SC, CP949 → KR, CP950 → TC), then the GNU Unifont bitmap tables.
  CJK glyphs are scaled to the Latin face's em size so mixed text lines up.
- **Subpixel placement.** `draw_text` keeps the pen in fractional pixels and
  draws each outline glyph at the pen's whole pixel, rasterised at its
  quarter-pixel phase (`pen_phase`, `SUBPIXEL_STEPS`; the glyph cache is
  keyed by phase), so letter spacing follows the font's advances. Widths
  (`text_width`) sum the unrounded advances. Unifont bitmaps keep the
  rounded pen. GPOS kerning is not applied.
- **Stem snapping (ADR-0158).** Text that `snaps_stems` (upright, at most
  `STEM_SNAP_MAX_PX` = 32 px high) is drawn instead at phase 0 and the
  rounded pen, its Latin glyphs hinted in the autohinter's normal mode,
  which also moves vertical stems to whole pixels and rounds their widths.
  Such glyphs advance by the hinter's whole-pixel advance (the raster's
  `advance`), and measuring uses it too: `char_advance` hints the glyph
  first, and `metrics` averages those advances, so dialog units follow.
- **Hinting and contrast (ADR-0047).** `rasterize_hinted` draws the Latin
  faces' glyphs through `skrifa`'s autohinter in light mode (vertical
  snapping only, linear advances kept): `hint_face` holds each face's
  `GlyphStyles`, `HINTERS` the per-thread hinting instances by face,
  ppem and mode (light, or normal for snapped stems), `PathPen` collects the hinted outline, and `ab_glyph_rasterizer`
  fills it at the quarter-pixel phase. CJK faces, transformed glyphs and any
  glyph `skrifa` cannot hint use the unhinted raster (`face::Outlined`: `ab_glyph`'s placement and `ab_glyph_rasterizer`, ADR-0119). All outline
  coverage goes through `contrast_coverage` (`c^(1/TEXT_CONTRAST)`).
- **Coordinates.** `DrawOp::Text` positions system-font text by the
  bottom of its 16-px line box (used by built-in controls);
  `DrawOp::TextFont` positions text by its baseline, the GPI
  convention, and carries the `FontSpec`.
- **GPI.** `GpiCreateLogFont` registers a `FontSpec` per LCID in
  `PresentationSpace::log_fonts`; `GpiSetCharSet`, `GpiSetCharBox` and
  `GpiDeleteSetId` update the selection; `GpiQueryTextBox`,
  `GpiQueryFontMetrics` and the current-position advance after
  `GpiCharString` all use the selected font's real proportional metrics.
- **Text layout** (`loader/pm_text.rs`). The character attributes live in
  `PresentationSpace::text` (`TextAttrs`: angle, shear, direction, char /
  break extra, alignment, mode). `pm_text::layout` is pure: from the
  characters' advances (`font::char_advance`, which measures without
  rasterising) it places each character in the *text frame* (`u` along
  the baseline, `v` up), with the direction, the extras or an increment
  vector, computes the concatenation point and the `TXTBOX_*` corners and
  applies the alignment; `Frame` maps the frame to world coordinates (the
  angle) and `TextAttrs::glyph_matrix` gives each glyph's shape transform
  (shear, then the angle). `GpiCharString(At)`, `GpiCharStringPos(At)`,
  `GpiQueryCharStringPos(At)`, `GpiQueryTextBox` and `GpiQueryWidthTable`
  share it. Plain text (upright, left to right, no extras, increments or
  alignment) is still one `DrawOp::TextFont`, so its pels are unchanged;
  everything else is a `DrawOp::GlyphRun` of glyphs at whole-pel origins
  with a `glyph_transform::Matrix`. With the identity matrix the run draws
  the cached upright glyphs; otherwise `gui/glyph_transform.rs` transforms
  the outline (`font::glyph_shape`) in font units and rasterises it with
  `face::Outlined` (Unifont bitmaps are mapped pel by pel through the inverse
  matrix), in its own per-thread cache bounded at `TRANSFORMED_CACHE_MAX`
  glyphs; matrices with an entry beyond ±16 or no inverse draw nothing.
  Underscore / strikeout bands and a non-upright background box are
  `DrawOp::Shape` polygons; `CHS_CLIP` intersects the rectangle with the
  PS clip and draws through `Loader::draw_clipped`.

## PM Callback Mechanism

The most complex part of Warpine is **guest callbacks** — when `WinDispatchMsg` or `WinSendMsg` needs to invoke the guest's window procedure (a function compiled into the OS/2 binary).

Since the window procedure runs in the guest (inside KVM), Warpine can't simply call it as a Rust function. Instead, it uses a **trampoline**:

1. `WinDispatchMsg` looks up the target window's class to find the `pfn_wp` (window procedure address).
2. It returns `ApiResult::Callback { wnd_proc, hwnd, msg, mp1, mp2 }` instead of `ApiResult::Normal`.
3. The VMEXIT loop saves the current RIP and RSP as a `CallbackFrame` on a per-vCPU stack.
4. It pushes the callback arguments (hwnd, msg, mp1, mp2) onto the guest stack in `_System` convention, with `CALLBACK_RET_TRAP` (0x010003FE) as the return address.
5. It sets guest RIP to the window procedure address and resumes the vCPU.
6. The guest window procedure executes normally, potentially making further API calls (which are thunked as usual).
7. When the window procedure returns, it executes `RET` which pops `CALLBACK_RET_TRAP` into EIP.
8. The INT 3 at `CALLBACK_RET_TRAP` causes another VMEXIT. The host pops the `CallbackFrame`, restores the saved RIP/RSP, reads the return value from guest EAX, and resumes the original API call flow.

This mechanism is **re-entrant** — a window procedure can call `WinSendMsg`, which triggers another callback, pushing another frame onto the callback stack. The stack unwinds naturally as each callback returns.

### WM_CREATE Dispatch (WinCreateStdWindow)

In real OS/2 PM, `WinCreateStdWindow` dispatches `WM_CREATE` **synchronously** to the client window procedure before returning the frame handle to the caller.  Warpine replicates this via a dedicated `ApiResult` variant:

1. `WinCreateStdWindow` (ordinal 908) creates the frame and client `OS2Window` entries, then — if the registered class has a non-zero `pfn_wp` — returns `ApiResult::WmCreateCallback { wnd_proc, hwnd: h_client, h_frame, create, client_out, .. }`; `WinCreateWindow` (909) the same for its window, `create` holding what the call was given.
2. The VMEXIT loop saves the original return address (from the call site) as `FrameKind::WmCreate { h_frame, veto, client_out }` on the callback stack, writes the `CREATESTRUCT` (`pm_structs::CreateStruct::words32`, 52 bytes;
   a WE program's `words_we`, 68 bytes, its four pointers 8 bytes each and raised to the program's own addresses) just below the caller's stack, then pushes `WM_CREATE`'s arguments (mp1 the control data, mp2 that structure) and jumps to `wnd_proc`.
3. The WndProc executes (typically creating child controls via `WinCreateWindow`), then returns to `CALLBACK_RET_TRAP`.
4. `FrameKind::WmCreate` causes the trap handler to write `h_frame` into guest EAX — the call's return value — or, when the procedure answered TRUE (`veto`, both calls), to discard the window (`discard_created_window`, no calls into it), write NULLHANDLE to `*phwndClient` and return NULLHANDLE.

A dialog is made from its template item by item (`pm_dlgbuild.rs`):
`begin_dialog` makes its window and a `DialogBuild` (`WindowManager::dialog_builds`), `next_dialog_step` makes items until one of the program's own class is to be asked, whose `CREATESTRUCT` points into the template (`res_templates::ItemOffsets`), and at the end the title controls, the Z-order and the focus.
`start_dialog` (`WinDlgBox`, `WinLoadDlg`, `WinCreateDlg`) sends each `WM_CREATE` as a chain of one step (`CallStep::send_block`), `ChainThen::DialogItemCreated` going on with the next, then with `WM_INITDLG`.
A notebook's page is loaded on the host, in the middle of the notebook's own work, so its items are asked by owner calls (`OwnerCallKind::DialogItem`), its `WM_INITDLG` queued after the last.
An item answering TRUE is discarded, and its children in the template are not made. Warpine's own dialogs (`create_dialog`) ask nobody.

Applications that create their child controls inside `WM_CREATE` (the standard OS/2 pattern) require this synchronous dispatch.  Without it, `WinCreateStdWindow` returns before any controls exist.

### Menu System (WinLoadMenu / WinCreateMenu / FCF_MENU)

**Binary MENUTEMPLATE format (RT_MENU = 4):** An 8-byte header (`u16 version`, `u16 codepage`, `u16 reserved`, `u16 cbInfo`) followed by recursive item records. Each item:

| Field | Type | Notes |
|---|---|---|
| `afStyle` | `u16` | Menu item style flags. **Bit 15 (`MIS_END`) marks the last item at this nesting level** — NOT a separate sentinel record. Strip `MIS_END` (`style & !MIS_END`) to get the real style. |
| `afAttribute` | `u16` | Menu item attribute flags (MIA_CHECKED, MIA_DISABLED, …) |
| `id` | `u16` | Command ID posted as WM_COMMAND mp1 |
| `text` | NUL-terminated `[u8]` | Absent for `MIS_SEPARATOR` items |
| children | recursive | Present only for `MIS_SUBMENU` items; terminated by the next item with `MIS_END` |

`parse_menu_template()` in `pm_menu.rs` builds a `Vec<MenuItem>` tree.
`WinLoadMenu` and `WinCreateMenu` create a menu pseudo-window carrying this tree (`create_menu_window()`):
as the PM reference says, a child of the given frame with the frame as owner and identity `FID_MENU`, so `WinWindowFromID(frame, FID_MENU)` finds it.
They do not show it:
the PM Guide has the application send `WM_UPDATEFRAME` to the frame after loading a menu, and `WinDefWindowProc` handles `WM_UPDATEFRAME` with `FCF_MENU` on a standard frame or a dialog (`WinDefDlgProc` passes it on, with button-1 presses, pointer moves and `SC_APPMENU`, and answers `WM_MENUSELECT` TRUE;
a dialog's surface shrinks under its menu bar in `attach_menu_to_frame`) by attaching the frame's topmost `FID_MENU` child, or none (`update_frame_menu()` → `attach_menu_to_frame()`, which stores the menu hwnd in `OS2Window::menu_hwnd`, re-lays out the frame, posts `WM_SIZE` / `WM_PAINT` to the client when its size changed and returns the previous handle).
A menu bar replacement is therefore: `WinDestroyWindow` of the old `FID_MENU` window, `WinLoadMenu`, `WM_UPDATEFRAME(FCF_MENU)`.
`WinDestroyWindow` of the attached menu (or of a window containing it) detaches it from its frame at once.
`WinCreateStdWindow` with `FCF_MENU` creates and attaches its menu directly (also as `FID_MENU`).
The reference does not describe the frame's response to `WM_UPDATEFRAME` beyond this, so other `FCF_*` flags are ignored; a dialog's `WM_UPDATEFRAME` goes to `WinDefDlgProc` and is not handled yet.
(PMWIN has no `WinSetMenu` export.)

### Dialog System (WinDlgBox / DlgRunLoop)

**Binary DLGTEMPLATE format (RT_DIALOG = 4, `<pmwin.h>`), parsed by `pm_dialog::parse_dlg_template`:**

```
DLGTEMPLATE (14 bytes)                 DLGTITEM (30 bytes each)
  u16 cbTemplate                         u16 fsItemStatus
  u16 type                               u16 cChildren      -- descendants follow it
  u16 codepage   (0 = process cp)        u16 cchClassName   -- 0: offClassName is an atom (3 = WC_BUTTON)
  u16 offadlgti  -- first DLGTITEM       u16 offClassName
  u16 fsTemplateStatus                   u16 cchText, offText
  u16 iItemFocus (0xFFFF = none)         u32 flStyle
  u16 coffPresParams                     i16 x, y, cx, cy   -- dialog units, relative to the parent item
                                         u16 id, offPresParams, offCtlData
```

The first item is the dialog frame itself; the controls follow in tree order (each item followed by its `cChildren` descendants), and all strings live in a pool addressed by offsets from the start of the template.
Texts are decoded with the template's codepage.
All of a template's strings, presentation parameters and control data share a budget of `MAX_DLG_TEMPLATE_BYTES` (1 MiB, `res_templates.rs`); what is past it reads as empty, and a `cch` of 0 reads at most 65535 bytes.
The frame control data of the dialog item is one ULONG of `FCF_*` flags — what the Open Watcom resource compiler writes for `DIALOG ..., FCF_TITLEBAR | FCF_SYSMENU` (checked against the `.res` of `samples/pm_menu_dlg_test`) — and the border comes from the dialog's `FS_DLGBORDER` / `FS_BORDER` / `FS_SIZEBORDER` style.
`iItemFocus` counts the dialog as item 0.

**Dialog windows.** `WinDlgBox` and `WinLoadDlg` share `load_dialog()` / `create_dialog()` in `pm_dlgbuild.rs`:
the dialog is a `#Dialog` window (`WindowManager::DIALOG_CLASS`) with the template's chrome, positioned relative to its parent's frame (the desktop for `HWND_DESKTOP`), and its controls are its children, owned by it.
A dialog is a frame without a client:
`find_frame_for_hwnd()` stops at it, `control_root()` returns it (a standard frame's controls live under its client), `get_abs_rect_in_frame()` maps control positions — relative to the dialog window, border included, as in PM — into its surface, which starts inside the left border, and `builtin_control_descendants()` never descends from an owner window into a dialog.
The dialog's `WM_PAINT` (default processing) fills the face and paints each control with the same code as controls in client windows, so entry fields, list boxes and buttons in dialogs are fully interactive.
The focus goes first to the template's `iItemFocus` control, else the first `WS_TABSTOP` control (`initial_dialog_focus()`); `WM_INITDLG` names it in mp1.
While a modal loop runs (`WinDlgBox`, `WinProcessDlg`) the owner's frame is disabled (`begin_modal_dialog()`; the renderer ignores clicks on a disabled frame, `clicks_blocked()`).
When the loop ends, however it ends, `finish_modal_dialog()` takes the dialog out of the Z-order and releases a focus or pressed button inside it (`close_dialog()`), enables the owner again and, for `WinDlgBox`, destroys the dialog (`destroy_window()`; a `WinProcessDlg` dialog stays for the program's `WinDestroyWindow`).

**Default dialog processing** (`Loader::def_dlg_proc`, `pm_dialog.rs`):
`WM_PAINT` paints;
`WM_CHAR` — Tab / Shift+Tab (`VK_BACKTAB`) move between tab stops (`next_tab_stop()`, wrapping), Enter / keypad Enter click the focused push button or else the `BS_DEFAULT` one (`default_button()`), Esc posts `WM_COMMAND(DID_CANCEL)`, the arrow keys move the focus within its group — from a `WS_GROUP` control up to the next (`next_in_group()`, wrapping) — and a mnemonic (`pm_dialog::mnemonic()`:
the character after `~`) typed with Alt, or plainly when no control takes characters (a button has the focus), activates its control (`dialog_mnemonic()`:
a button is clicked, a label passes the focus to the next control that can take it, as a field's label does); control labels are drawn by `control_label()` without the `~` and with that letter underlined; any `WM_COMMAND` dismisses the dialog with the command value; `WM_SYSCOMMAND(SC_CLOSE)` posts `WM_CLOSE`, which dismisses with `DID_CANCEL`.
Keys a control does not use (Tab, Enter, Esc in an entry field) are posted to its owner, the dialog.

**Buttons** (`pm_controls.rs`):
button 1 down holds a button (`WindowManager::pressed_button`, drawn darker) and gives it the focus unless `BS_NOPOINTERFOCUS`; the renderer sends the release to the held button wherever the pointer is (`pressed_button_release()`), and it clicks only when released over itself.
Space clicks the focused button.
A push button posts `WM_COMMAND` (mp1 = id, mp2 = `MPFROM2SHORT(CMDSRC_PUSHBUTTON, fPointer)`), or `WM_SYSCOMMAND` / `WM_HELP` with `BS_SYSCOMMAND` / `BS_HELP`, to its owner; other button kinds notify `WM_CONTROL(BN_CLICKED)`.
The default button has a black outline, the focused push button a focus mark inside.

**DlgRunLoop modal loop:** When `WinDlgBox` or `WinProcessDlg` needs a modal dialog, they return `ApiResult::DlgRunLoop { dlg_proc, hwnd_dlg, hmq }`.
The VMEXIT loop handles this via `setup_dlg_dispatch()` — a free function that mirrors `setup_exception_dispatch()`:

1. Saves the caller's RIP/RSP.
2. Blocks on the `MessageQueue` condvar until a message arrives or the dialog is dismissed.
3. If dismissed (`OS2Window::dialog_dismissed == true`): restores saved RIP/RSP, writes `dialog_result` to guest EAX, returns `false` (caller falls through).
4. Otherwise, like `WinGetMsg` + `WinDispatchMsg`:
   translates an accelerator keystroke, then hands a message for a built-in control to `dispatch_builtin_control` and loops, or pushes a `FrameKind::DlgRunLoop` frame and sets guest registers to call the target window's procedure — `dlg_proc` for the dialog, the owner's window procedure for a repaint behind it — and returns `true` (caller does `continue`).
5. At `CALLBACK_RET_TRAP`, the `DlgRunLoop` frame handler checks dismissal again and either returns to caller or calls `setup_dlg_dispatch()` again for the next message.

`WinDismissDlg` sets `dialog_dismissed = true` and `dialog_result = result`, then calls `condvar.notify_one()` to wake the blocked loop.

### Messages and hooks (pm_message.rs, pm_hook.rs)

`pm_message.rs` holds the message calls beyond `WinPostMsg` / `WinGetMsg`:
`WinSendMsg` (920), `WinPostQueueMsg` (902), `WinBroadcastMsg` (901), `WinInSendMsg` (761), `WinWaitMsg` (897), `WinWaitEventSem` (978), `WinRequestMutexSem` (979) and the `WM_HELP` default (`help_hook`).
`pm_hook.rs` holds the hooks — `WinSetHook` (928), `WinReleaseHook` (927), `WinCallMsgFilter` (905) — in `HookTable` (`WindowManager::hooks`):
hooks by scope (a queue, or 0 for the process), the one set last first, at most `MAX_HOOKS_PER_SCOPE` per scope; a destroyed queue (`destroy_mq`) drops its hooks, an ended thread (`end_thread`) its per-thread state.

*Scope (ADR-0020).* One OS/2 process runs per Warpine process, so system-wide hooks are out of reach:
`hmq` NULLHANDLE makes a *process* hook, called for every queue of this process after the queue's own hooks.
`HMQ_CURRENT` is the calling thread's queue (`PMERR_NO_MSG_QUEUE` without one); any other live queue of the process is accepted.

*Call chains.* A hook is guest code that must run before the API returns. Such an API returns `ApiResult::CallChain(Box<CallChain>)`:
a list of `CallStep`s (`Guest`:
a `_System` call with up to `MAX_CHAIN_ARGS` arguments and an optional structure — `SMHSTRUCT`, `RECTL` — copied into `CHAIN_BLOCK_BYTES` just below the caller's stack, its address replacing one argument; `Builtin`:
a message for a window without a guest procedure, handled on the host) and a `ChainThen`.
`continue_call_chain` in `vcpu.rs` makes each call under a `FrameKind::CallChain` frame built below the caller's return address, so a long chain does not use up stack; a `stop_on_true` call returning TRUE ends the calls (`CallChain::returned`).
`Loader::finish_chain` then gives `ChainEnd::Return(v)` or `ChainEnd::Rerun(ordinal)`:
the vCPU goes back to the PMWIN thunk (`MAGIC_API_BASE + PMWIN_BASE + ordinal`) with the return address on top of the stack, and the API runs again with its arguments as they were.
A call nests at most `MAX_FRAME_NESTING` (512) host frames on its thread (the limit every frame push checks, `push_frame`), and its frame must be writable below the caller's stack (`guest_slice_mut`, checked arithmetic):
otherwise the step is skipped as if it returned 0, so guest code that makes the host call it back without end, or a hostile stack pointer, ends the call rather than the process (security audit 2026-11-25).
A modal dialog loop cannot skip its procedure and go on, as nothing could then dismiss it:
at the limit `end_dlg_loop_too_deep` ends it with `DID_ERROR` (`MBID_ERROR` for a message box) through `finish_dlg_loop`, up front in the `DlgRunLoop` arm for a dialog with a procedure, and in `dispatch_dlg_message` when a dispatch is refused (ADR-0026).
`somApply`'s root path takes only the root classes' methods (`som::is_root_method`).

- `WinGetMsg` / `WinPeekMsg` with input hooks (`Loader::input_hooks`, none without a `QMSG`) write the message untranslated (`next_message(.., translate = false)`) and call the hooks with `(hab, pqmsg, fs)`.
  Let through, the message is read back from the `QMSG` (the hook may have changed it), an accelerator keystroke translated, and the call returns (`WinGetMsg`:
  FALSE for `WM_QUIT`).
  Swallowed, `WinGetMsg` and `WinPeekMsg(PM_REMOVE)` run again for the next message; `WinPeekMsg(PM_NOREMOVE)` returns FALSE (the message stays queued).
- `WinSendMsg` with send hooks on the receiving window's queue calls them (`SMHSTRUCT` = mp2, mp1, msg, hwnd, `PM_MODEL_2X`; `fInterTask` = the window belongs to another thread's queue), notes `HookTable::mark_send_hooks_done` and runs again; the rerun takes the note (first thing, so it cannot outlive the call) and delivers the message.
- A window procedure runs on the sending thread. A send to another thread's window runs as a one-call chain with `inter_thread_send`, during which `WinInSendMsg` is TRUE on that thread (`HookTable::in_send`).
- `WinBroadcastMsg(BMSG_SEND)` is a chain of the targets' send hooks and procedures (`WindowManager::broadcast_targets`:
  children, or descendants pre-order, optionally frames only; a window destroyed by an earlier call is skipped); `BMSG_POST` posts to each target, `BMSG_POSTQUEUE` to every queue with no window.
- `WinGetMsg` / `WinPeekMsg` with a message range and check-message-filter hooks ask about one queued message a chain (`pm_checkfilter.rs`:
  `take_message`'s `FilterCheck`, the answers kept in `WindowManager::filter_checks` until the call ends), then run again (`ChainThen::FilterChecked`).
- With nothing to read, `WinGetMsg`, `WinPeekMsg` and the modal loops ask the message-input hooks (`pm_msginput.rs`, `ChainThen::MessageInput`); what one gives is queued as input, marked so that no journal-record hook sees it (`QueuedInput::no_record`).
- A built-in control's answer to a message a modal loop dispatched may be a chain too (a subclassed control's change, `BM_SETCHECK` or `WM_SETWINDOWPARAMS`):
  `dispatch_dlg_message` handles the message as a call of the loop's thread and marks the chain `CallChain::modal`, so `finish_chain` ends it, whatever it returns, by going on with the loop.
- While a thread runs a hook chain (`HookTable::in_hook`) no hooks are called for what the hooks do, so a send hook that sends cannot call itself without end.

- The modal loops (`setup_dlg_dispatch`:
  `WinDlgBox`, `WinProcessDlg`, `WinMessageBox`, the standard dialogs) call the message-filter hooks of the dialog's queue for every message they take, after accelerators are translated and before it is dispatched:
  `Loader::modal_filter_chain` writes the `QMSG` just below the loop's caller (`CHAIN_BLOCK_BYTES` below its return address, the place call-chain structures use) and starts a chain of `(hab, pqmsg, msgf)` calls with `stop_on_true` — `MSGF_MESSAGEBOX` for a message box (`OS2Window::message_box`), `MSGF_DIALOGBOX` otherwise — on the queue's thread (`WindowManager::queue_thread`).
  `ChainThen::ModalLoop` ends it with `ChainEnd::ModalLoop { msg }`:
  `continue_call_chain` dispatches the `QMSG` as the hooks left it (`dispatch_dlg_message`, the dispatch half of `setup_dlg_dispatch`), or nothing when one returned TRUE, and goes on with the loop.
  `WinTrackRect`'s loop (`pm_track.rs`) passes each message it takes to the filters with `MSGF_TRACK` the same way (`track_filter_chain`:
  the `QMSG` as the steps' block, the message held in `WindowManager::track_held`; `ChainThen::TrackFilter` drops it on a TRUE and makes the call again, which resumes the session); frames the GUI thread moves and sizes see none.
  The modal loops call the input hooks (`HK_INPUT`) before the filters.

*Unverified choices* (the PM Reference is silent or ambiguous):
the hooks of the *receiving* queue run for a send; the message-filter hooks of a modal loop see a message after accelerator translation; a hook set twice moves to the front instead of being chained twice;
accelerators are translated after the input hooks; a message swallowed during `WinPeekMsg(PM_NOREMOVE)` stays queued and the peek returns FALSE; `BMSG_POSTQUEUE` ignores `hwnd` and the other flags;
error codes (`PMERR_PARAMETER_OUT_OF_RANGE` for an unknown hook type, a null procedure, a full scope or releasing a hook that is not set; `PMERR_INVALID_FLAG` for unknown `BMSG_*` bits);
the help-hook arguments (`HLPM_MENU` with `FID_MENU` and the item id for `CMDSRC_MENU`, `HLPM_FRAME` with the frame's id and the focus window's id, `HLPM_WINDOW` for another main window, and `prcPosition` = the frame's rectangle on the desktop);
`WM_HELP` in a child window is *posted* to its parent; no hooks inside hooks.
`HK_JOURNALRECORD` hooks see each input message (pointer, buttons, keys) `WinGetMsg` / `WinPeekMsg(PM_REMOVE)` takes, before the input hooks, as non-stopping steps of the same chain (`journal_record_hooks`, `is_input_msg`).
Not done:
the help hook of a message box (`idWindow`), the seven other hook types (accepted, never called; the reference manual gives the reasons), sent messages processed by the receiving thread.

The sample `samples/pm_msg_hook_test/` (126 checks) runs as `gui_pm_msg_hook_test_calls_hooks_and_broadcasts`. `samples/pm_modal_filter_test/` (29 checks:
the message-filter hook in `WinMessageBox` and the standard dialogs, a swallowed and a changed message) runs as `gui_pm_modal_filter_test_filters_modal_loops_and_answers_standard_dialogs`; `vcpu.rs` `modal_loop_calls_message_filter_hooks` checks the chain on a mock vCPU.

### Message boxes (WinMessageBox)

`WinMessageBox` (`pm_msgbox.rs`) builds a modal dialog in memory and runs it on the same modal loop as `WinDlgBox` (`ApiResult::DlgRunLoop`), so the rest of the desktop and the owner's own window procedure (timers, repaints) keep running while it is open; only the owner's frame is disabled.
Before, it was SDL's native message box on the GUI thread, which froze the whole desktop until it closed.

- *Layout* (`layout()`, pure and unit-tested; sizes are Warpine's own):
  the text breaks at its line breaks and wraps at word boundaries past 400 px (`EditBuffer::set_wrap`), one `WC_STATIC` per row; below it the push buttons of the `MB_*` set (`buttons()`), 80 × 26 px, centred, the first in a `WS_GROUP` so the arrow keys move between them; the default button (`MB_DEFBUTTON1/2/3`, `default_button()`) has `BS_DEFAULT` and the focus.
  The dialog has a title bar (the caption), a system menu and a dialog border, and is centred on the desktop.
- *Behaviour*:
  the dialog has no dialog procedure (`pfn_wp == 0`), so the modal loop gives its messages to `dispatch_builtin_control`, which hands every message except `WM_PAINT` to `procless_dialog_message`:
  `WinDefDlgProc`, except that a `WM_COMMAND` ends the dialog only when one of its controls has that id, while `WM_CLOSE` ends it with `DID_CANCEL` (= `MBID_CANCEL`) whatever its buttons — the `WinMessageBox` reference:
  "If the user selects Close, the message box is removed and the usResponse is set to MBID_CANCEL, whether or not a cancel button existed".
  A push button's `WM_COMMAND(MBID_*)` therefore ends it with that value; Enter presses the default button; the close button and Alt+F4 cancel any box; Esc (`WM_COMMAND(DID_CANCEL)`) cancels only a box with a Cancel button (unverified).
- *Icons*: `icon(style)` maps the icon bits (`flStyle & 0xF0`:
  `MB_ICONHAND` / `MB_ERROR` / `MB_CRITICAL`, `MB_ICONASTERISK` / `MB_INFORMATION`, `MB_ICONEXCLAMATION` / `MB_WARNING`, `MB_ICONQUESTION` / `MB_QUERY`) to the `SPTR_ICON*` system pointer it stands for, stored in `OS2Window::msgbox_icon`; `layout()` reserves `MSGBOX_ICON_SIZE` (32) + 12 px left of the text (`icon_origin`:
  top-left of the content; text shorter than the icon is centred against it), and the `#Dialog` `WM_PAINT` blends `assets::icon_argb(sptr)` — the 32 × 32 Breeze icons of the assets pack (`src/gui/assets.rs`, ADR-0141 / 0147:
  PNGs in `assets/icons/` decoded once by the `png` crate, alpha kept) — onto the face with `DrawOp::BlitAlpha` (source over) before the controls (`paint_message_box_icon`).
  `MB_NOICON` and `MB_CUSTOMICON` show none.
- *Help*:
  `MB_HELP` appends a `BS_HELP` push button `MBID_HELP`; selecting it posts `WM_HELP(MBID_HELP, MPFROM2SHORT(CMDSRC_PUSHBUTTON, fPointer))` to the box ("a WM_HELP message is sent to the window procedure of the message box"), which stays open; `procless_dialog_message` would pass it on to a parent other than the desktop (the `WM_HELP` default), but a message box's parent is the desktop.
  The `HK_HELP` hook is not implemented.
- A thread without a message queue gets `MBID_ERROR`; a program without a PM desktop (a text-mode program, no GUI channel) gets `MBID_OK` at once.
- Not yet: `MB_CUSTOMICON` / `WinMessageBox2`, the `HK_HELP` hook, `MB_NONMODAL`, `MB_SYSTEMMODAL`, `MB_MOVEABLE`.

### Minimize, maximize and restore

`src/loader/pm_minmax.rs`. `WindowManager::begin_minmax(frame, op, pos, size)` works out the target rectangle — maximize:
the desktop plus the frame's sizing border on every side, so the border lies just outside the screen (PM Guide:
"the size of the frame window increases to the size of its parent window, plus an additional amount on each of its four sides equal to the width of its sizing border"); minimize:
`MINIMIZED_CX` × `MINIMIZED_CY` at the remembered `QWS_XMINIMIZE` / `QWS_YMINIMIZE` or the first free slot of an icon area along the bottom of the desktop ("the system moves a minimized window into the first available icon position in the icon area"); restore:
the `QWS_*RESTORE` window words, overridden by `SWP_MOVE` / `SWP_SIZE` — and stores the restore words when the frame leaves its normal state.
`Loader::send_minmax` returns `ApiResult::MinMaxFrame`:
`vcpu.rs` writes a 36-byte `SWP` on the guest stack below the caller and calls the client's procedure with `WM_MINMAXFRAME` (mp1 = the PSWP; the state has not changed yet, the window words have), and `FrameKind::MinMaxFrame` calls `WindowManager::finish_minmax` unless the reply is TRUE.
`finish_minmax` sets the style bits, geometry, layout and surface, hides the frames and dialogs owned by a minimized frame or its client and shows them again afterwards (`sync_owned_frames`, `hidden_with_owner`), and posts `WM_SIZE` (old, new) and `WM_PAINT` (`post_size`).
`WinDefWindowProc` runs it for `WM_SYSCOMMAND` `SC_MINIMIZE` / `SC_MAXIMIZE` / `SC_RESTORE` only for frames with `FCF_MINBUTTON` / `FCF_MAXBUTTON` (PM:
"If a control with the identifier FID_MINMAX is present … otherwise nothing is done"); `WinSetWindowPos` does it for any standard frame.
The renderer draws a minimized frame with `display_flags()` (title bar and border, title only, no menu), treats the whole of it as title bar (`frame_chrome_hit`), shows a restore pictogram on a maximized frame's maximize button (`FrameChrome::state`, `ButtonGlyph::Restore`), and does not resize maximized or minimized frames or drag maximized ones.
A title-bar double click maximizes, or restores a minimized or maximized frame; a double click on the system-menu icon sends `SC_CLOSE`.
Alt+F5 / Alt+F9 / Alt+F10 are in `SYSTEM_ACCELS` beside Alt+F4 (keys from the IBM OS/2 1.2 Quick Reference card).

- *Hide*: `FCF_HIDEBUTTON` (`FCF_HIDEMAX` = hide + maximize) draws a hide button in the minimize button's place (when a frame asks for both, only the hide button:
  unverified); its click posts `WM_SYSCOMMAND(SC_HIDE, CMDSRC_MENU)`, and `WinDefWindowProc` hides the frame (`hide_frame`, for any frame:
  "Sets the visibility state of the frame window to off").
  Frames it owns are hidden with it and shown again when it is visible and not minimized (PM Guide, "Windows":
  "When the frame window is minimized or hidden, it hides all the windows it owns"); `WinShowWindow` / `SWP_HIDE` / `SWP_SHOW` go through the same `frame_visibility_changed`.
- *Activation*:
  when the active frame is minimized or hidden, `activate_next_frame` makes the topmost other visible, enabled, not minimized frame active and raises it, posting `WM_ACTIVATE(FALSE, new)` to the old frame's client and then `WM_ACTIVATE(TRUE, old)` to the new one's (`frame_msg_target`; `WinSetActiveWindow` and clicks post to the client too); with no other frame the minimized one stays active.
  PM documents the hand-over only for a destroyed window (the next Alt+Esc window), so this is unverified.
- *Size changes*:
  `WinSetWindowPos(SWP_SIZE)` sends `WM_SIZE` (mp1 old, mp2 new, `MPFROM2SHORT(cx, cy)`) to the window, or for a standard frame to its client with the client's sizes (the frame's own `WM_SIZE` only leads to `WM_FORMATFRAME`, which Warpine does in `layout_frame`), and nothing when the size does not change.
  A border drag and a menu-bar change use `post_size` too (they reported 0 as the old size).
- *Query*:
  `WinQueryWindowPos` fills the whole 36-byte `SWP`; `fl` is `SWP_MOVE | SWP_SIZE`, plus `SWP_MINIMIZE` / `SWP_MAXIMIZE` for the state and, for frames, `SWP_ACTIVATE` or `SWP_DEACTIVATE` (`query_swp_flags`; the reference:
  "set to the current state").

### Check boxes and radio buttons

Buttons with a check state live in `src/loader/pm_button.rs` (`has_check_state(style)`:
`BS_CHECKBOX`, `BS_AUTOCHECKBOX`, `BS_RADIOBUTTON`, `BS_AUTORADIOBUTTON`, `BS_3STATE`, `BS_AUTO3STATE`); the state is `OS2Window::check_state` (0 unchecked, 1 checked, 2 indeterminate).
`BM_SETCHECK` stores it and returns the old one; for the radio styles it sets `WS_TABSTOP` when checked and clears it otherwise (the `BM_SETCHECK` reference), so Tab enters a radio group on its checked button ("the system automatically maintains a tab stop on any selected item in a radio-button group"); it neither unchecks the others nor notifies.
`BM_QUERYCHECK` reads the state, `BM_QUERYCHECKINDEX` gives the index of the checked button among the radio buttons of the group (-1 if none or not a radio button).
A group is a run of sibling windows from one `WS_GROUP` sibling to the next (`WindowManager::button_group` / `radio_group`).
A selection — mouse release over the button, Space, a mnemonic, or a dialog arrow key onto an auto-radio button — goes through `WindowManager::select_button` (called by `Loader::click_button` before it notifies):
an auto check box toggles, an auto three-state button cycles 0 → 1 → 2 → 0, an auto-radio button is checked and the other auto-radio buttons of its group unchecked; plain styles are left to their owner; every check box and radio button then sends `WM_CONTROL(id, BN_CLICKED)` (mp2 = the button).
In a dialog the arrow keys move within the group, wrapping, and check the auto-radio button they move to unless it has `BS_NOCURSORSELECT`.
`paint_check_button` draws Warpine's own 13-px indicator — a box with a tick or a grey indeterminate square, a ring with a dot — the label with its mnemonic, and a dashed focus mark.
Unverified (no source):
`BM_SETCHECK` with mp1 > 2 counts as checked, the three-state order, `BN_CLICKED` for an arrow-key selection, a group with nothing checked having no tab stop.

Every button also takes `BM_CLICK`, `BM_SETHILITE` / `BM_QUERYHILITE` and `BM_SETDEFAULT` (`Loader::button_message`).
`BM_CLICK(TRUE)` is "the default upclick action":
the highlight is cleared and `click_button(hwnd, pointer = FALSE)` runs as for a real click (auto styles change, then `WM_COMMAND` with `CMDSRC_PUSHBUTTON` or `BN_CLICKED`); `BM_CLICK(FALSE)`, "the default downclick action", only highlights the button (unverified reading).
A disabled button ignores it (unverified). `BM_SETHILITE` returns the old highlight state (`OS2Window::hilite`, or the button being held with the mouse:
`WindowManager::button_highlighted`) and repaints:
a highlighted push button is drawn pressed, a check box or radio button with a shaded indicator (Warpine's own look); `BM_QUERYHILITE` answers for `BS_PUSHBUTTON` only, FALSE for every other style, as documented.
`BM_SETDEFAULT` sets or clears `BS_DEFAULT` on push and user buttons and returns TRUE (FALSE for other styles); `WinDefDlgProc`'s Enter follows the style bit.
`BS_USERBUTTON` is painted by its owner (`BN_PAINT`, see "Combination boxes, spin buttons and owner drawing").
The dashed focus mark (`pm_button::focus_mark`, `FOCUS_MARK_STYLE`) is shared with list boxes, which outline their cursor item with it whenever they have the focus (black on an unselected row, white on a selected one).

### Scroll bars (WC_SCROLLBAR)

`src/loader/pm_scrollbar.rs` holds the control.
`OS2Window::scrollbar` is a `ScrollBarState` (position, range, optional `SBM_SETTHUMBSIZE` visible/total, and the `Held` part while button 1 is down).
`set_range` follows EDM2 `SBM_SETSCROLLBAR` (first bound below 0 becomes 0, a last bound below the first takes it, the position is clamped); `enabled()` is false without a range or when the visible part is the whole (`SBM_SETTHUMBSIZE`:
"the scroll bar is disabled"). `Geometry::new(state, len, breadth, pos)` lays the bar out along its axis from the first end (top / left):
an arrow button at each end as long as the bar is broad (at most half the length), the shaft between, a slider of `breadth` pels or proportional (`visible / total` of the shaft, at least `MIN_THUMB_LEN`) placed by `(pos − first) / (last − first)`; `part_at` hit-tests and `pos_for` turns a slider start back into a rounded position.
`WinCreateWindow` reads `SBCDATA` control data through `scrollbar_init` (a `cTotal` of 0 sets no thumb size).

Messages arrive through `dispatch_builtin_control`:
`SBM_*` (`scrollbar_message`), `WM_BUTTON1DOWN` (arrows and shaft post their `SB_*` command at once with slider 0; the slider starts a drag remembering the grab offset;
`pressed_control` holds the bar so the renderer's existing routing sends it every move and the release), `WM_MOUSEMOVE` (the dragged slider follows the pointer — drawn at `Held::track`, the owner told `SB_SLIDERTRACK` on every change;
a held arrow is drawn pressed only while the pointer is on it), `WM_BUTTON1UP` (`SB_SLIDERPOSITION` with the tracked position after a drag, else `SB_ENDSCROLL`; EDM2 `WM_VSCROLL`:
no end-scroll after absolute positioning) and `WM_TIMER(TID_SCROLL)`:
`WindowManager::post_drag_scroll` posts it every `DRAG_SCROLL_MS` while an arrow or shaft is held (not in scripted sessions), and `scrollbar_repeat` repeats the command while the pointer is still on that part — a shaft stops once the slider has reached the pointer, since the owner moves the slider.
Notifications are posted (EDM2:
the control "posts the message to the owner") to `notify_target` as `WM_VSCROLL` (`SBS_VERT`) / `WM_HSCROLL` with mp1 = id and mp2 = `scroll_mp2(slider, command)`.
The slider does not move by itself: the application calls `SBM_SETPOS`.
`paint_scrollbar` draws the shaft (`CONTROL_SCROLLBAR_COLOR`), two raised arrow buttons with triangles (grey when disabled) and the slider.
Frame scroll bars (`FCF_VERTSCROLL` / `FCF_HORZSCROLL`) are created and laid out by `pm_frame.rs` and paint into the frame surface, but the pointer does not reach them (`control_at` only searches the client's children), and a client moved up by a horizontal bar still draws from its frame surface's origin (GPI ignores the client's position in the frame surface).

### Combination boxes, spin buttons and owner drawing

**Combination boxes** (`src/loader/pm_combo.rs`, `WC_COMBOBOX`).
`WindowManager::build_combo` gives a new combination box (from `WinCreateWindow` through `build_compound_control`, or from a dialog template in `create_dialog`) two children owned by it:
the ordinary built-in entry field (`CBID_EDIT`, `ES_READONLY` for `CBS_DROPDOWNLIST`, `WS_TABSTOP` copied from the box) and list box (`CBID_LIST`); `OS2Window::combo` holds their handles and the `showing` / `hilite` state.
`combo_layout` puts the field (`COMBO_ENTRY_H` high) at the top, a `COMBO_ARROW_W` arrow button right of it for the drop-down styles, and the list in the rest of the box — the box's height includes the list, as in PM templates; a drop-down box too short gets `COMBO_MIN_LIST_H` below itself.
`WinSetWindowPos(SWP_SIZE)` re-lays it out (`layout_combo`).

*Drop-down list — design.* The dropped list stays a child window drawing into its frame's surface; it is not a pop-up overlay or a top-level window.
It must look and act like the built-in list box (selection model, scrolling, owner drawing, keys), which already works in a frame surface; an overlay (`Scene::overlay`) would need a second rendering and hit-testing path for list boxes, and a top-level window would need activation, focus and Z-order exceptions in the renderer.
The cost:
the list is clipped to the parent window (whether PM's can reach outside it is unverified; PM sizes the combination box to include the list, so a dialog is laid out to hold it).
To lie over the controls below it, `builtin_control_descendants` puts a dropped list (`is_dropped_list`) last — painted last by `WinEndPaint` and the dialog face, hit first by `control_at` — and `dispatch_builtin_control(WM_PAINT)` of any control repaints the dropped lists overlapping it (`dropped_lists_over`), so a caret blink or focus repaint below cannot cover it.
While the list is closed the box is transparent to the pointer below its entry row (`control_at`), and closing it invalidates the list's area in the parent (with children), which repaints what lay under it.

Behaviour: the parts notify the box (`WM_CONTROL` to their owner, dispatched to the built-in box), which notifies its owner with mp2 = the box:
`EN_CHANGE` → `CBN_EFCHANGE`, `EN_SCROLL` → `CBN_EFSCROLL`, `EN_MEMERROR` → `CBN_MEMERROR`, `LN_SELECT` → the field takes the selected item's text (all selected; `combo_take_selection`) + `CBN_LBSELECT`, `LN_ENTER` → close, then `CBN_ENTER`, `EN_KILLFOCUS` (the focus left the box) → close.
`CBN_SHOWLIST` is sent before the list drops. Keys the field does not use reach the box:
Alt+Down / F4 toggle the list, Up / Down / PageUp / PageDown go to the list (and the field follows at once), Enter closes an open list and sends `CBN_ENTER` (with the list closed it goes on to the owner, so a dialog's default button still works — unverified), Esc closes an open list, anything else goes on to the box's owner.
A press on the arrow, or on the read-only field of a `CBS_DROPDOWNLIST` (`combo_part_pressed`), toggles the list; releasing button 1 closes a dropped list, with `CBN_ENTER` when it was on an item (`combo_part_released`); what is typed at the field's end is completed from the list.
`CBM_SHOWLIST` (TRUE when the state changed; no effect on `CBS_SIMPLE`), `CBM_HILITE` (the field's text drawn selected), `CBM_ISLISTSHOWING` (always TRUE for `CBS_SIMPLE`); `LM_*` go to the list (`LM_SELECTITEM` also fills the field at once), `EM_*` to the field.
`WindowManager::text_window` makes the field hold the box's window text (`WinQuery/SetWindowText`, `WinQuery/SetDlgItemText`, `WinQueryWindowTextLength`) and `focus_window_for` gives the field the box's focus (`set_focus`, the template's focus item; the list never takes the focus).

**Spin buttons** (`src/loader/pm_spin.rs`, `WC_SPINBUTTON`, `<pmstddlg.h>`).
`build_spin` adds the spin field (an entry field child with the spin button's id; `SPBS_READONLY` → `ES_READONLY`, `SPBS_JUSTRIGHT` / `JUSTCENTER` → `ES_RIGHT` / `ES_CENTER`, which entry fields now honour:
`align_offset` shifts text that fits, in painting and in click mapping); a master (`SPBS_MASTER`) has up and down arrows right of it (`spin_layout`, `SPIN_ARROW_W`).
`OS2Window::spin` is a `SpinState`:
`SpinValues::Range` (`SPBM_SETLIMITS` / `OVERRIDESETLIMITS`, FALSE when upper < lower; the current value becomes the field's if valid, else the nearest limit) or `Array` (`SPBM_SETARRAY`:
at most `MAX_SPIN_ITEMS` strings of up to 256 bytes, FALSE for 0 or a NULL array), the current value / index (`SPBCDATA` gives them at the creation, `set_spin_data`), the master, `auto` (cleared by `SPBM_SETMASTER(NULLHANDLE)`:
notifications only), the group member last focused, the held arrow. `spun` wraps round at the ends (unverified).
`SPBM_SETCURRENTVALUE` (FALSE out of range), `SPBM_SPINUP` / `SPINDOWN` (FALSE without values), `SPBM_QUERYLIMITS`, `SPBM_SETTEXTLIMIT` (the field's `EM_SETTEXTLIMIT`, also the `SPBS_PADWITHZEROS` width), `SPBM_QUERYVALUE` (mp2 = `MPFROM2SHORT(size, SPBQ_*)`:
a number in range or an array item, compared without case — unverified — is valid; `UPDATEIFVALID` / `ALWAYSUPDATE` take it, `ALWAYSUPDATE` also puts the last valid value, or the limit nearer to it, back into an invalid field; size 0 writes a LONG, else the text; one that cannot be written changes nothing).
An arrow press spins the group member that last had the focus (`spin_target`) once, then `WM_TIMER(TID_SCROLL)` (`post_drag_scroll` knows spin buttons) repeats it while the pointer stays on the arrow, doubling the step every two seconds (`FAST_SPIN_DOUBLES_MS`) with `SPBS_FASTSPIN`; release sends `SPBN_ENDSPIN`.
Up / Down in the field spin it through its master. `SPBS_NUMERICONLY` fields take digits and a leading minus (`spin_refuses_char`). Notifications:
`SPBN_UPARROW` / `DOWNARROW` / `ENDSPIN` from the master with mp2 = the member spun, `SPBN_CHANGE` (mp2 = the spin button) when the field's text changes, `SPBN_SETFOCUS` (mp2 = the spin button), `SPBN_KILLFOCUS` (mp2 = NULLHANDLE), all from the EDM2 `WM_CONTROL` page.
With `SPBS_NOBORDER` the field has no `ES_MARGIN`.

**Owner drawing** (`src/loader/pm_owner.rs`).
Built-in controls paint on the host, in the middle of other APIs, where guest code cannot run; owner drawing needs a synchronous call to the owner's window procedure.
*Design:*
painting draws what it can at once (background, border) and queues `OwnerCall`s in `WindowManager::owner_calls` (bounded by `MAX_OWNER_CALLS`, duplicates dropped; a list repaint replaces its waiting draws).
When an API returns `ApiResult::Normal` to a thread whose message queue the owner belongs to, `vcpu.rs` starts a chain (`begin_owner_chain_for_thread`; one per queue at a time, `owner_drawing`) before the result reaches the caller:
`continue_owner_draw` takes the next call, builds the structure (`OWNERITEM`, `USERBUTTON`) `OWNER_BLOCK_BYTES` below the caller's stack and the call frame below it, and pushes `FrameKind::OwnerDraw`; on `CALLBACK_RET_TRAP` the structure is read back, `owner_call_finish` applies the result, and the chain goes on; at the end the API's result is returned (`OwnerThen::Return`).
The modal dialog loop starts a chain after a message it handled on the host and resumes itself afterwards (`OwnerThen::DlgLoop`).
The same chain carries two calls that are not owner drawing: `SyncPaint` and `EraseBackground` (`pm_paint_style.rs`), sent to the window itself.
Calls queued while the owner draws (its handler sending messages to the control) join the running chain. The presentation space of a call is on a *canvas*:
a bitmap the size of the control holding a copy of its pels, because Warpine's GPI draws a window's PS in its frame's surface without the window's origin; afterwards the item (or the whole user button) is copied back into the control (`release_owner_ps`), which also keeps the owner's drawing inside the item.

- List boxes with `LS_OWNERDRAW`:
  `LM_INSERTITEM` queues `WM_MEASUREITEM` (mp1 = id, mp2 = index; the low word of the reply is the item height, `OS2Window::item_height`, at most `MAX_ITEM_HEIGHT`; once per burst of insertions not yet measured — the reference also sends it on deletion and presentation-parameter changes); rows, clicks, keys and scrolling use that height (`list_row_h`, `rows_of`, `row_y_of`, `row_at_of`).
  Painting queues `WM_DRAWITEM` (mp1 = id, mp2 = `POWNERITEM`) per visible item:
  `rclItem` relative to the list box, `idItem` = index, `hItem` = `LM_SETITEMHANDLE`'s handle, `fsState` TRUE for a selected item, `fsStateOld` FALSE (Warpine paints whole items).
  TRUE:
  the owner drew it, and if `fsState` ≠ `fsStateOld` on return the list box inverts the item to show the selection (owners that draw it themselves set both FALSE); FALSE:
  the list box draws the item (`paint_list_item`).
- Menus with `MIS_OWNERDRAW` pull-down items:
  the owner (a frame's client) measures each item once (`WM_MEASUREITEM`, `MenuItem::measured`) and draws it (`WM_DRAWITEM`) on a bitmap of `WindowManager::owner_item_size`, with `fsAttribute` / `fsAttributeOld` = the item's `MIA_*`.
  TRUE keeps the picture in `MenuItem::picture`, which is shown instead of the text, with the attributes the owner left to the menu (`MenuPicture::shows`).
  They are asked when a pull-down or cascade opens (`transition_calls`), when a bar is attached or changed (`ask_about_bar`), before a pop-up menu shows (`pm_sysmenu.rs`), and for a change of the highlight.
- `BS_USERBUTTON`:
  its paint erases it to the button face and queues `WM_CONTROL(id, BN_PAINT)` with a `USERBUTTON` (`fsState` = `BDS_HILITED` / `BDS_DISABLED` / `BDS_DEFAULT`, `fsStateOld` = the state last painted, `OS2Window::drawn_state`); the reply is not used (owners return 0 from `WM_CONTROL`).
- A built-in owner (a combination box owning its list) gets no call: the default drawing happens.

The list box also gained `LM_QUERYITEMTEXT` / `LM_QUERYITEMTEXTLENGTH` / `LM_SETITEMTEXT`, `LM_SETITEMHANDLE` / `LM_QUERYITEMHANDLE` (handles follow inserted items), `LM_SEARCHSTRING` (`search_items`:
whole text, `LSS_PREFIX`, `LSS_SUBSTRING`, case-insensitive unless `LSS_CASESENSITIVE`, after the start index and wrapping round), `LM_SETTOPINDEX` / `LM_QUERYTOPINDEX`, `LM_SETITEMHEIGHT`, `LIT_SORTASCENDING` / `LIT_SORTDESCENDING` insertion and `MAX_LIST_ITEMS`; entry fields `EM_SETTEXTLIMIT` (`OS2Window::text_limit`).
`WinFillRect` on a memory presentation space now fills its bitmap (it looked for the PS's window and drew nothing).
The sample `samples/pm_combo_spin_test` checks all of this from the guest side (`gui_pm_combo_spin_test_*`, golden `pm_combo_spin_test.sig`).

### Sliders and value sets

Both follow the pattern of the scroll bar and spin button:
state in `OS2Window` (`slider: Option<Box<SliderState>>`, `valueset: Option<Box<ValueSetState>>`), pure geometry and model code separated from guest I/O and unit-tested on its own, painting through `Painter`, notifications as `WM_CONTROL` to the owner (`WindowManager::notify_owner`), held-button repeat on `WM_TIMER(TID_SCROLL)` (`post_drag_scroll` knows sliders).
`dispatch_builtin_control` hands them every message but `WM_PAINT` before its generic handling (`slider_message` / `valueset_message`; before the double-click conversion, since a value set answers `WM_BUTTON1DBLCLK` itself).
Control data: `WinCreateWindow` reads `SLDCDATA` / `VSCDATA` from the guest (`Loader::init_slider_or_valueset`:
as many bytes as `cbSize` says, at most `MAX_DLG_CTL_DATA`), a dialog template's item keeps its `CTLDATA` bytes (`DlgItem::ctl_data`, read by `ctl_data_at`, same bound) and `create_dialog` passes them to `WindowManager::build_slider_or_valueset`.
Both classes take the focus (`can_take_focus`; not a read-only slider), so Tab reaches them, and `notify_focus` sends `SLN_SETFOCUS` / `SLN_KILLFOCUS` and `VN_SETFOCUS` / `VN_KILLFOCUS` (mp2 = the control, per "WM_CONTROL (in Slider Controls)" / "(in Value Set Controls)").
`WinQueryClassInfo` / `WinQueryClassName` know `WC_SLIDER` (#38) and `WC_VALUESET` (#39).
All `SLS_*` / `SMA_*` / `SDA_*` / `SLM_*` / `SLN_*` / `VS_*` / `VIA_*` / `VMA_*` / `VDA_*` / `VM_*` / `VN_*` values are checked against `<pmstddlg.h>` by `constants_match_toolkit_headers`.

**Circular sliders** (`src/loader/pm_circslider.rs`, `WC_CIRCULARSLIDER`, ADR-0120).
`CircState` (range, value, `scroll` step, `tick` spacing, the held part, the `CSBITMAPDATA` handles) lives in `WindowInfo::circslider`, made on first use (`WindowManager::circ_mut`).
`Geometry::new` lays it out: the text line under the dial (`CSS_NOTEXT`:
none), the dial centred above with `TICK_ROOM` around it, the − / + buttons at its lower corners; `angle` / `value_at` map values and pointer positions (`sweep` 270° from 225°, or 360° from 90° with `CSS_360`; outside a 270° sweep the nearer end), `hit` finds the buttons and the dial.
`circslider_message` answers the `CSM_*` messages and the input:
a press on a button steps (`CircState::stepped`, wrapping with `CSS_360 | CSS_CIRCULARVALUE`), on the dial it holds it (`CSS_POINTSELECT` moves the value there), drags send `CSN_TRACKING`, the release `CSN_CHANGED` if the value moved; keys step (`circ_char`).
`circ_set` clamps, redraws and notifies. `CSN_SETFOCUS` comes from `WindowManager::notify_focus`.
`paint_circslider` draws the dial (a `DrawOp::Shape` polygon), ticks, knob, value, buttons and text.
`WinRegisterCircularSlider` (PMCTLS 24) returns TRUE; the sample `samples/pm_circslider_test` checks it all.

**Sliders** (`src/loader/pm_slider.rs`, `WC_SLIDER`).
`parse_sldcdata` reads the two scales (increments bounded by `MAX_INCREMENTS`); the primary scale (`SLS_PRIMARYSCALE1` / `2`) gives the increments the arm moves by, the tick lengths and the scale texts.
`Geometry::new` lays a slider out along `t` (x of a horizontal slider, y of a vertical one) and across `c`:
buttons (`SLS_BUTTONSLEFT` / `RIGHT` = `BOTTOM` / `TOP`; both or none = none; never on a read-only slider) take `2 × BUTTON_SIZE + BUTTON_GAP` at their end, the shaft starts after them;
with a spacing the range is `(increments − 1) × spacing` (bounded by `MAX_RANGE`), without one it fills the window;
across, `SLS_CENTER` / `TOP` (= `RIGHT`) / `BOTTOM` (= `LEFT`) place the arm's band, or `SMA_SHAFTPOSITION` places the shaft.
Positions are pixels from home (`arm_t` / `px_at` mirror them for `SLS_HOMERIGHT` / `HOMETOP`); `increment_px` / `nearest_increment` / `next_increment` map increments, `hit_test` finds buttons, arm, detent marks (on the side opposite the primary scale) and the shaft either side of the arm, `step` / `next_detent` give the next stop in a direction.
Messages:
`SLM_QUERYSLIDERINFO` / `SLM_SETSLIDERINFO` (shaft length and breadth — only the breadth can be set —, shaft position, arm size, arm position by `SMA_RANGEVALUE` = `MRFROM2SHORT(pixels, range)` or `SMA_INCREMENTVALUE`;
a position out of range is FALSE; sizes bounded by `MAX_PART_DIM`), `SLM_SETTICKSIZE` (`SMA_SETALLTICKS`;
at most `MAX_TICK_LEN`), `SLM_QUERYTICKSIZE`, `SLM_QUERYTICKPOS` (the tick's base next to the arm, slider coordinates), `SLM_SETSCALETEXT` / `SLM_QUERYSCALETEXT` (mp1 = `MPFROM2SHORT(tick, buffer length)`;
length 0 returns the length to allocate; `copy_text_out` cuts to the buffer), `SLM_ADDDETENT` (an id from 1, 0 past the range or beyond `MAX_DETENTS`), `SLM_REMOVEDETENT`, `SLM_QUERYDETENTPOS` (`MRFROM2SHORT(pixels, SMA_SCALE1/2)`);
errors return `SLDERR_INVALID_PARAMETERS`.
Input:
the arm drags (`Held::Arm`, `SLN_SLIDERTRACK` on each change, `SLN_CHANGE` on release when it moved, snapped by `SLS_SNAPTOINCREMENT`), the shaft and buttons step one increment and repeat while held, a detent mark moves the arm to it; Left / Right (Down / Up when vertical) step, Shift to the next detent, Home / End go to the ends; other keys go on to the owner.
A read-only or disabled slider ignores input; a click focuses the slider. Painting:
background with ticks, texts, detents and buttons, the shaft, the ribbon strip (`SLS_RIBBONSTRIP`, from the home end to the arm's middle) and the arm, with a black square in its middle while focused.
`SLS_OWNERDRAW`:
after painting, `OwnerCallKind::SliderPart` calls ask the owner for `SDA_BACKGROUND`, `SDA_SLIDERSHAFT`, `SDA_RIBBONSTRIP` (with the style) and `SDA_SLIDERARM` (`rclItem` = `slider_part_rect`); TRUE copies the owner's drawing back, FALSE repaints the part (`slider_owner_done`; after an owner-drawn background the ticks, texts, detents and buttons are drawn again over it).
Unverified, Warpine's own:
every size (`DEFAULT_SHAFT_BREADTH` 8, arm 10 × 20, read-only arm 4, buttons 16, gaps), the ribbon colour, the detent marks' side, `SLN_CHANGE` also for `SLM_SETSLIDERINFO`.
Button 2 (`slider_press2`):
the arm's middle jumps to the pointer and the slider holds the capture (`capture_hwnd`) until `WM_BUTTON2UP`, which ends like a button-1 release. Notebooks:
`back_pages` (the `BKS_BACKPAGES*` corner; `Layout::new` reserves its room), `tab_corner_cut` (rounded / polygon tabs), the spiral binding, and `NotebookButton::image`, which `paint_button` draws (`notebook_button_image`).

**Value sets** (`src/loader/pm_valueset.rs`, `WC_VALUESET`).
`parse_vscdata` reads rows and columns (1 × 1 without control data — unverified; at least 1 each and at most `MAX_VALUESET_ITEMS` items); `ValueSetState` holds the items row by row (`VsItem`:
`VIA_*` attributes, value, text), the selected item and the cursor (both (1, 1) at first, as the PM Guide says), `VMA_ITEMSIZE` (`None` = the window divided by rows and columns, recomputed whenever it is laid out) and `VMA_ITEMSPACING` (0 by default).
Each item gets its type from the `VS_*` style (`default_kind`: `VS_BITMAP` when none). `set_attr` keeps exactly one type attribute:
setting one replaces the type, clearing it leaves `VIA_BITMAP` (the documented default), two at once are FALSE.
`Layout` places items with `EMPHASIS` pels around each for the selection box (2 pels just outside the item) and the dotted cursor (outermost), inside a `BORDER_W` inset with `VS_BORDER`, columns from the right with `VS_RIGHTTOLEFT`; `item_at` hits a cell (item plus emphasis), not the spacing.
`moved` gives the keyboard moves (arrows, Home / End in the row, Ctrl+Home / End, PageUp / PageDown to the top / bottom row; mirrored right to left; no wrapping — unverified).
Messages:
`VM_SETITEM` (a text item reads its string, `MAX_ITEM_TEXT` bytes), `VM_QUERYITEM` (a text item fills the `VSTEXT` at mp2 through `copy_text_out` and returns the bytes copied, or the length with `ulBufLen` 0),
`VM_SETITEMATTR` / `VM_QUERYITEMATTR`, `VM_SELECTITEM` (FALSE for a disabled item), `VM_QUERYSELECTEDITEM`, `VM_SETMETRICS` (sizes 2..`MAX_METRIC`, spacing 0..`MAX_METRIC`) / `VM_QUERYMETRICS`;
errors return `VSERR_INVALID_PARAMETERS`.
Input:
a click focuses the value set and selects the item under the pointer (the cursor moves onto a disabled item without selecting it), a double click sends `VN_ENTER`, the keys move cursor and selection together ("automatic selection"), Enter sends `VN_ENTER` and goes on to the owner; `VN_SELECT` / `VN_ENTER` carry `MPFROM2SHORT(row, column)`.
Painting:
background, `VS_BORDER`, then per item its cell, contents (`VIA_RGB` fill, `VIA_COLORINDEX` through `default_color`, `VIA_TEXT` centred with its `~` mnemonic,
`VIA_BITMAP` from `WindowManager::bitmaps` centred or stretched with `VS_SCALEBITMAPS`, `VIA_ICON` from the pointer manager — an image pointer, or a system icon via the message-box pictograms — through `blit_scaled`), `VS_ITEMBORDER`,
a checkerboard over a disabled item (grey text for a disabled text item), the selection box, the cursor while focused.
Owner drawing:
parts are `VsPart`s queued as `OwnerCallKind::ValueSet` (`fsState` = the style's low word, `fsAttribute` = the item's attributes, `idItem` / `hItem` from `VsPart::ids`, `rclItem` from `valueset_part_rect`):
`VS_OWNERDRAW` queues the surrounding strips `Layout::surrounding` leaves (`VDA_SURROUNDING`, top then right; the grid sits at the bottom left, `Layout::grid_top`), the grid (`VDA_BACKGROUND`), and with each item its cell (`VDA_ITEMBACKGROUND`, `Layout::cell_rect`); a `VIA_OWNERDRAW` item queues `VDA_ITEM` after it.
`valueset_owner_done` redraws what a drawn part covered (`ItemPaint::Foreground` keeps the cell as it is):
the items over an owner-drawn grid, an item over its owner-drawn cell; a left cell is cleared and redrawn (`ItemPaint::Whole`). Drag and drop:
`WM_BEGINDRAG` on a `VIA_DRAGGABLE` item queues `OwnerCallKind::InitDrag` with `VN_INITDRAG` and a `VSDRAGINIT` (`valueset_init_drag`; the container's `CN_INITDRAG` uses the same kind);
as a target, `Loader::drag_step` (`pm_drag.rs`) asks the owner with `VN_DRAGOVER` / `VN_DRAGLEAVE` / `VN_DROP` and a `VSDRAGINFO` whose row and column come from `valueset_drop_item` (the `VIA_DROPONABLE` item under the pointer, else 0).
`VN_HELP` is not sent.

The sample `samples/pm_slider_valueset_test` checks the messages, a mouse and keyboard session and owner drawing from the guest side (`gui_pm_slider_valueset_test_*`, golden `pm_slider_valueset_test.sig`).

### Rectangles and WinDrawText

`pm_rect.rs` holds the eleven rectangle calls (`WinSetRect` … `WinEqualRect`) as pure `Rectl` operations plus guest `RECTL` read / write (`read_rectl` / `write_rectl`; a NULL pointer fails with FALSE).
PM rectangles are exclusive at the right and top:
empty means `xLeft >= xRight || yBottom >= yTop` (the WinIsRectEmpty page), two empty rectangles are equal, an empty `WinUnionRect` source yields the other, and `WinSubtractRect` returns the first source when the difference is not a rectangle.
Warpine's own choices: WinPtInRect leaves the right and top edges out, and the "empty rectangle" the calls write is (0, 0, 0, 0).

`pm_drawtext.rs` implements `WinDrawText`. `layout_line` is pure:
the line ends at the first CR or LF; with `DT_WORDBREAK` only whole words that fit are drawn (words split at spaces only, so a DBCS character is never cut), always at least one.
Without `DT_WORDBREAK` the result is the whole string's length, as the reference says; with it, the count also takes in trailing blanks and the line end when the whole line fit, so a caller advancing by the count reaches the next line (unverified).
The rectangle includes its boundary for placement and for the `DT_QUERYEXTENT` result, as the reference says of `prcl`.
Text is drawn with `DrawOp::TextFont` in the PS's font and codepage; `DT_TEXTATTRS` takes the PS colours, `DT_ERASERECT` fills the rectangle with the background colour, `DT_MNEMONIC` strips the `~` and underlines the next character, `DT_HALFTONE` uses the mean of the two colours.
The string is read up to `MAX_DRAW_TEXT_CHARS` (4096) bytes.

`GpiPolyLine` (`pm_gpi.rs`, `gpi_poly_line`) draws the current position and the points as one open `DrawOp::Shape`, so a line style runs on across corners and an XOR mix paints shared corners once; at most `MAX_POLYLINE_POINTS` (8192) points, a negative count fails with `PMERR_INV_LENGTH_OR_COUNT`.

### Placing windows

`src/loader/pm_place.rs` (ADR-0249). Everything that moves, sizes, shows or hides a window calls `WindowManager::placing` first, which notes where the window was; when the call ends, the difference is what the window is told.
So no change goes untold, and two in one call are told as one.

- **Asked first,** by a call that places a window: `WM_ADJUSTWINDOWPOS`, then `WM_CALCVALIDRECTS` unless the class has `CS_SIZEREDRAW`. The valid part of the picture is moved, the rest invalidated.
- **Told afterwards,** on the calling thread before the call returns: `WM_WINDOWPOSCHANGED`, whose default (`pos_changed_default`) sends `WM_SIZE` and `WM_SHOW`; then `WM_MOVE`, also to descendants with `CS_MOVENOTIFY`.
- **Another thread's windows** are told on their thread; so is a change by the user or the desktop server (`SentKind::Placed`).
- **`place_unplaced`** gives the shell's place to a visible frame that was made without `FCF_SHELLPOSITION` and never sized, for programs built before that rule.

### The clipboard

`src/desktop/clipboard.rs` has the rules (who has it open, owner, viewer, formats), the same for the desktop server and for a program without one (ADR-0249).
`src/gui/desktop_server/clipboard.rs` lets a package in only while it is active, passes the messages on, and keeps the host's text the same.
`src/loader/pm_clipboard.rs` has the calls: what a program gives becomes bytes in a sealed memfd (`Blob`), which each reader copies into memory or a handle of its own. A bitmap travels in the form of `clip_picture.rs`, which is fuzzed.
None of these calls runs under the window manager's lock. `WinOpenClipbrd` waits by running itself again (`wait_a_little`, `pm_vislock.rs`), and serves sent messages between.

### System pictures and the lock on the visible regions

- **`pm_sysbitmap.rs`** draws `WinGetSysBitmap`'s pictures with the code that draws the controls, onto a bitmap (`Painter::on_bitmap`).
- **`pm_pointerinfo.rs`** makes pointers from bitmaps, and the bitmaps of a pointer when they are first asked for; they are deleted with it.
- **`pm_vislock.rs`**: `WindowManager::vis_lock` holds a thread and its count. `wait_for_vis_regions` stands before PMWIN's calls and holds back another thread's `CHANGING_CALLS`.

### Update rectangles, WinScrollWindow, WinDrawBorder

`src/loader/pm_paint.rs`. `OS2Window::update` is the window's update rectangle (window coordinates, a `pm_rect::Rectl`; empty = valid).
PM keeps an update region; Warpine keeps its bounding rectangle, which can only make a window paint more than it must.
`WindowManager::invalidate(hwnd, rect, include_children)` adds a rectangle, recursing into visible children (offset into their coordinates) when `include_children` or the window is not `WS_CLIPCHILDREN`, and `post_paint` queues one `WM_PAINT` per window unless one is waiting (the queue's ranking in `pm_input.rs` still puts it after posted messages and input).
`invalidate_window_only` is the system's own invalidation — a window created visible (`WinCreateStdWindow`'s client, `WinCreateWindow`, a dialog after `WM_INITDLG`), a size change, a control losing the focus on a click — and leaves the children out, as the full repaints did before.
`validate` subtracts with `Rectl::subtract` (exact for a band off an edge, otherwise the rectangle stays); `begin_paint` (`WinBeginPaint`, and `WinDefWindowProc(WM_PAINT)`) takes the rectangle and empties it; whenever it becomes empty `withdraw_paint` removes the window's waiting `WM_PAINT`, so `WM_PAINT` comes only while there is something to paint.
A built-in control painting itself (`dispatch_builtin_control(WM_PAINT)`) marks itself valid (`painted`).
A frame stands for its client (`paint_target`, rectangles offset by the client's position).
An application's own `WinPostMsg(WM_PAINT)` stays an ordinary message, but validating the window withdraws it too.
A size change goes through `invalidate_resized` (`pm_paint_style.rs`):
the whole window when its class has `CS_SIZEREDRAW` (built-in controls and dialogs always) or it had no size, otherwise only `rect_difference(new, old)` — what the new size uncovers, nothing when it shrinks.
Not done: clipping the paint presentation space to the update rectangle, `WinUpdateWindow` sending `WM_PAINT` synchronously.

**Class styles, synchronous painting, background erasing, update locks** (`src/loader/pm_paint_style.rs`).
`WindowManager::class_window_style` ORs a class's `CS_SYNCPAINT` / `CS_SAVEBITS` / `CS_PARENTCLIP` / `CS_CLIPSIBLINGS` / `CS_CLIPCHILDREN` (the values of the `WS_*` bits) into the style of windows created by `WinCreateWindow` and of `WinCreateStdWindow`'s client.
Two PM behaviours need a synchronous call into the guest from inside another API, and use the owner-call chain of `pm_owner.rs` (`OwnerCallKind::SyncPaint` / `EraseBackground`, set up and finished by `sync_paint_setup` / `erase_background_setup` / `erase_background_finish`):
an invalidated `WS_SYNCPAINT` window gets `WM_PAINT` before the invalidating API's result reaches its caller (the queued `WM_PAINT` stays and is withdrawn by its `WinBeginPaint`; a window with nothing left to paint is skipped);
and when a standard frame repaints — `invalidate` of the frame redirected to its client (`paint_target`), a client size change,
`WinCreateStdWindow` — `queue_erase_background` sends the client `WM_ERASEBACKGROUND` with a cached presentation space on it (mp1) and its update rectangle as a `RECTL` on the guest stack (mp2),
and TRUE fills the rectangle (as the client left it, clipped to the client) with `SYSCLR_WINDOW`.
`WinLockWindowUpdate` keeps the locked window in `WindowManager::update_locked`; `Loader::draw_clipped` drops every draw into a frame for which `is_update_locked` holds (the locked window's frame; every frame for `HWND_DESKTOP`), and unlocking invalidates those frames with their children.
Windows share their frame's surface without clipping against each other (ADR-0011), so `WS_CLIPSIBLINGS` / `WS_PARENTCLIP` / `WS_SAVEBITS` have no effect and a lock covers the whole frame.

**Presentation parameters** (`src/loader/pm_presparam.rs`).
`OS2Window::pres_params` is a bounded `PresParams` list (`MAX_PRESPARAMS` = 64 attributes, `MAX_PRESPARAM_LEN` = 1024 bytes each); `parse_presparams` reads a `PRESPARAMS` block (`WinCreateWindow`'s `pPresParams`, read up to `MAX_PRESPARAMS_BLOCK`; `DLGTITEM.offPresParams` of a dialog template, parsed into `DlgItem::pres_params`) and stops at the first `PARAM` that does not fit.
`WindowManager::query_pres_param` is `WinQueryPresParam`'s search: `id1` then `id2` on each window up the inheritance chain (`pres_owner`:
the owner, a frame for its client; `QPF_NOINHERIT` stops at the window; at most 64 steps, so owner loops end), a colour index converted to RGB through the system colours and the default colour table with `QPF_ID1COLORINDEX` / `QPF_ID2COLORINDEX`.
`pres_color` / `pres_font` are what painting uses:
`Painter::new` looks up the window's foreground (`fg`), inherited and own background (`bg`, `own_bg`) and `PP_FONTNAMESIZE` face (`parse_font_name_size`:
"points.face", line height points × 8 / 5); `Painter::text` draws in that face (`DrawOp::TextFont` with the baseline at the line box's bottom plus the descent) and `Loader::control_face` measures in it, so carets and clicks match.
A change (`announce_pres_param`) goes to `pres_param_audience` — the window and every window inheriting the attribute from it:
`WM_PRESPARAMCHANGED` is posted to those with a window procedure (frames excepted: they recomposite), built-in controls and dialogs are invalidated.

**Backgrounds, wallpapers and readable text** (ADR-0208). Every built-in control's background fill goes through `Loader::fill_background` (`pm_wallpaper.rs`):
the colour (inherited, or with `own_only` the window's own, as fields take it), then the `WRP_PP_BACKGROUNDIMAGE` picture over it, read through the drives (`DriveManager::read_whole_file`, so under the sandbox and a package's grants), decoded by `wallpaper_codec.rs` (PNG through `png`, `.BMP` through `bitmap_codec`;
at most 16 MB and 3840 × 2160 pels) and kept in `SharedState`'s `WallpaperCache` (4 pictures, 8 laid-out tiles, keyed by path, size and last write).
A window holding the attribute lays it out over its own rectangle; one inheriting it over its top-level window's surface, so one picture runs on behind a dialog's controls.
`Painter` carries `readable` (a background chosen by the program or the user, own or inherited) and `fg_explicit`:
`Painter::text` then reads at most 4096 pels behind the text's box from the frame surface (`Loader::pels_behind`) and asks `gui/contrast.rs` (pure, WCAG 2.2's relative luminance and contrast ratio over the 2nd and 98th luminance percentiles) for the colour and whether to outline:
the glyphs drawn one pel off in eight directions in black or white before the text. Users' drops (`pm_userpres.rs`):
`drag_step` sends a `DM_DRAGOVER` / `DM_DROP` whose item is `<DRM_WRPPRESPARAM,…>` to `CallStep::Builtin`, and `dispatch_builtin_control` answers it before any procedure (`palette_drop_message`:
the item parsed strictly by `pm_records::parse_palette_item`, the `DRAGINFO` checked as a real drag's); `WM_WRPAPPLYPALETTE` is taken in `WinDispatchMsg` (posts) and the builtin dispatch (sends).
`set_window_presparam` sets or removes the attribute, announces it and repaints the top-level window.
The choice is written under the profile's lock (`keep_user_presparam`), keyed by `program_key` and `window_path`, the record encoded by `pm_records::encode_presparam_record` (fuzzed in `pm_records`), and loaded once a process (`load_user_presparams`);
`apply_user_presparams` runs after `WinCreateWindow` / `WinCreateStdWindow` / a dialog's creation, and `apply_user_presparams_on_show` at a top-level window's first `WinShowWindow` / `SWP_SHOW`.
Tests:
the `contrast`, `wallpaper_codec`, `pm_wallpaper`, `pm_userpres` and `pm_records` unit tests; `samples/pm_background_test` with its golden; `gui_the_color_palette_colours_another_programs_window_and_keeps_it` (the Shell's palette in one process, the sample in another:
a drag, a keyboard Apply to, and the choice back on the next run).

**Static controls** (`src/loader/pm_static.rs`). `paint_static` dispatches on `static_kind(style)` (`style & 0x3F`; unknown kinds show their text as before).
Text placement is the pure `text_origin` (`DT_*` alignment; `DT_TOP | DT_LEFT` keeps the old top-left placement, so existing pictures do not change).
Rectangles and frames are `DrawOp::Shape` fills with a solid or 8×8 halftone `Pattern` (a frame is four one-pel edges).
Icons (`decode_pointer_resource`, RGBA with alpha 0 transparent), system icons (`assets::icon_argb`) and bitmaps (`parse_bitmap_resource`, at most 1024 pels a side, opaque) become an ARGB `Picture` blended with `DrawOp::BlitAlpha`; `autosize_static` resizes the window to the picture (top-left kept) with `SS_AUTOSIZE` or when it has no size.

`WinScrollWindow`:
in window coordinates, `S` = scroll rectangle ∩ window, `C` = clip rectangle ∩ window (else `S`), destination `D` = `S` moved by `(dx, dy)` ∩ `C`;
`Surface::scroll` (`gui/surface.rs`) fills `D` (in frame-surface coordinates, `get_abs_rect_in_frame`) with the pels `(dx, dy)` away, read before writing, under the window-manager → surface lock order, records `D` as changed (`take_changes`, for the layered compositor) and bumps the generation;
the frame is marked dirty.
The uncovered area is `(S ∩ C) − D` as disjoint rectangles (`rect_difference`), its bounds and complexity from `region_of`. Distances are clamped to ±2²⁰.

`WinDrawBorder`:
`border_parts` splits the rectangle (exclusive right / top) into the four sides and the interior as inclusive corners;
each part is one `DrawOp::Shape` rectangle with an `AreaFill` whose pattern is solid `clrFore` on `clrBack` (interior swapped), or the PS's area pattern with `DB_AREAATTRS`;
the mix is `Overpaint` / `Xor` / `Invert` / the PS mix for `DB_PATCOPY` / `DB_PATINVERT` / `DB_DESTINVERT` / `DB_AREAMIXMODE`, applied to the pattern's foreground and background pels alike (the ROP takes the whole pattern).
`DB_DLGBORDER` uses `DLG_BORDER_ACTIVE_COLOR` / `DLG_BORDER_INACTIVE_COLOR` (the compositor's title-bar colours).

Unverified (the references are silent):
the pattern of a border without `DB_AREAATTRS` (solid `clrFore`), whether `DB_DLGBORDER` honours `cx` / `cy` and draws the interior only with `DB_INTERIOR`, that negative `cx` / `cy` count as 0, the colour of an inactive dialog border,
`WinQueryUpdateRect` writing (0,0,0,0) when the window is valid, `WinBeginPaint` with nothing to paint reporting (0,0,0,0), `WinScrollWindow` clipping to the scroll rectangle without a clip rectangle and failing for `HWND_DESKTOP`,
`WinDefWindowProc(WM_PAINT)` validating only the window itself.
The sample `samples/pm_paint_test` checks the behaviour from the guest side (`gui_pm_paint_test_*`, golden `pm_paint_test.sig`, also with the layered compositor).

### PM text cursor (WinCreateCursor)

`src/loader/pm_cursor.rs`:
`WindowManager::cursors` maps a message queue to its `PmCursor` (window, rectangle, `CURSOR_*` flags, optional clip rectangle, hide level).
`WinCreateCursor` replaces the queue's cursor with a hidden one (hide level 1; a zero extent is the nominal border, 1 pel; a negative one runs left / down); `CURSOR_SETPOS` moves the queue's cursor if it belongs to `hwnd`.
`WinShowCursor` counts the hide level (EDM2:
showing a visible cursor fails), `WinDestroyCursor` removes the cursor if it is `hwnd`'s, and `WinQueryCursorInfo` writes the 40-byte `CURSORINFO` (clip = the window's rectangle when none was given).
`destroy_window` and `destroy_mq` drop the cursors of what they destroy. Every change marks the window dirty.

The cursor is never drawn into a surface.
`WindowManager::cursor_marks()` gives each shown cursor on a visible window as a `gui::cursor::CursorMark` — rectangle and clip in the frame surface's PM coordinates, `CursorKind::Solid` / `Halftone` / `Frame` — and `composite_and_present` passes it with the frame in `SceneFrame::cursor`, redrawing frames whose mark changed.
`CursorMark::apply` inverts the covered pels (XOR `0x00FFFFFF`; every other pel for halftone, the outline for a frame, which keeps its edges where clipped).
The software compositor applies it after `draw_placed_frame` within the damaged rectangle and `cursor_clip` (the client inside the frame border);
the layered compositor applies it to the scratch frame on a full render, and on a partial upload copies any changed rectangle the cursor touches into scratch, applies it and uploads that, re-uploading the old and new cursor rectangles when the mark changes (`Layer::cursor`).
So the application's painting never meets cursor pels. `CURSOR_FLASH` cursors blink with the caret timer:
`flash_cursors` flips `WindowManager::cursor_blink_off` every `cursor_rate_ms` and marks the flashing cursors' windows dirty (not in scripted sessions, so captures are steady).

### Window destruction (WinDestroyWindow / WM_DESTROY)

`WinDestroyWindow` (`pm_destroy.rs`) follows the `WinDestroyWindow` reference — chosen over the PM Guide's Windows chapter, which describes the opposite order:
the window is hidden, then `WM_DESTROY` is sent first to it and then to its children, each before its own children, while all of them still exist; only then are they removed (`WindowManager::destroy_window` is now just that removal, which also frees `WinGetPS` / `WinBeginPaint` presentation spaces, disassociates `GpiCreatePS` ones and closes window DCs).
A `DestroyChain` walks lazily:
`WindowManager::destroy_step` yields the next window after the previous handler returned, so a window a handler destroyed is skipped; for a frame or dialog, the windows owned by it or its descendants outside its subtree come next (the frame's `WM_DESTROY` processing "destroys any owned windows"; their place before the children is unverified).
Windows with a guest procedure are called through `ApiResult::DestroyWindows` / `FrameKind::DestroyWindows` (`continue_destroy` in `vcpu.rs`, every call built at `saved_rsp - 20` so the stack does not drift); the others are passed on the host; a standard frame that was not subclassed gets Warpine's frame default instead of its client class procedure.
`WindowManager::destroying` marks windows already sent `WM_DESTROY`:
`WinDestroyWindow` on one returns TRUE and does nothing more, nested chains pass over them, so no window gets the message twice.
A frame being destroyed hands the focus to its parent (none for the desktop) and the active window to the next frame in the Z-order (Alt+Esc order is not modelled).
Destroying a window of another thread's queue fails ("must have been created by the thread that is issuing this call"); an unknown handle fails with `PMERR_INVALID_HWND`.
`WinDlgBox` destroys its dialog the same way before returning (`finish_dlg_loop`: `end_modal_dialog` + `destroy_dialog`). Not yet:
`WM_ACTIVATE` when the active window is destroyed.

### PM errors (WinGetLastError)

`src/loader/pm_error.rs`:
`SharedState::pm_errors` (`PmErrorStore`) keeps the last `ERRORID` per thread (vCPU id) behind its own leaf lock, so an error can be recorded while the window manager is locked.
A handler records one with `self.pm_error(tid, PMERR_…)`, or returns `self.pm_fail(tid, PMERR_…)` to fail with 0; `self.pm_check_hwnd(tid, hwnd, allow_null)` checks an HWND argument (`HWND_DESKTOP` / `HWND_OBJECT` are valid).
`WinGetLastError` returns `SEVERITY_ERROR << 16 | code` and resets it ("retrieves the last error code and resets it to zero"; errors are per thread).
Recorded so far:
`PMERR_MSG_QUEUE_ALREADY_EXISTS` (second `WinCreateMsgQueue`), `PMERR_INVALID_HMQ` (`WinDestroyMsgQueue` of another thread's or an unknown queue), `PMERR_NO_MSG_QUEUE` (`WinGetMsg` / `WinPeekMsg` without a queue),
`PMERR_INVALID_HWND` from the calls taking a window (`WinDestroyWindow`, `WinSetWindowPos` / `WinQueryWindowPos`, `WinSetWindowText` / `WinQueryWindowText`, `WinWindowFromID`, `WinPostMsg` / `WinSendMsg`, `WinShowWindow`,
`WinQueryWindowRect`, `WinEnableWindow` / `WinIsWindowEnabled`, `WinInvalidateRect`, `WinValidateRect`, `WinQueryUpdateRect`, `WinScrollWindow` (`RGN_ERROR`), `WinUpdateWindow`, `WinGetPS`, `WinBeginPaint`, `WinOpenWindowDC`,
`WinSetActiveWindow`, `WinSetFocus`, `WinStopTimer`, `WinSetCapture`, `WinSubclassWindow`, the dialog-item calls, `WinDismissDlg`, `WinProcessDlg`, `WinCreateWindow`'s parent and owner, the `WinGetMsg` / `WinPeekMsg` window filter,
`WinSetAccelTable`) — each failing with FALSE / NULLHANDLE as its reference page says (several returned TRUE before);
`PMERR_PARAMETER_OUT_OF_RANGE` for a bad `WinQueryWindow` code and for window words (`pm_check_window_word` / `window_word_in_range`:
an index below `QWL_MIN` / `QWS_MIN`, or past the `cbWindowData` the program registered its class with, `WindowClass::cb_window_data`; frames and built-in windows are not bounded, their size being unknown);
`PMERR_INVALID_FLAG` for `WinPeekMsg` flags other than `PM_REMOVE`; `PMERR_INVALID_HACCEL` for `WinSetAccelTable`; `PMERR_INVALID_HPTR` / `PMERR_RESOURCE_NOT_FOUND` from the pointer calls;
`PMERR_PARAMETER_OUT_OF_RANGE` / `PMERR_INVALID_HWND` from `WinSetSysValue`.
Unverified:
the severity of each code (always `SEVERITY_ERROR`), that a successful call leaves the error alone, what `WinGetMsg` returns for a bad filter (FALSE), and the errors of `WinSetWindowUShort` and of `WinSendDlgItemMsg` with a missing item (inferred).

### Window tree and window pointers

`src/loader/pm_window.rs` has the calls that move windows in the tree and reach window pointers.
`WinIsWindowVisible` walks from the window up to the desktop and answers TRUE only if every window on the way has `WS_VISIBLE` ("Window and all its parents have the WS_VISIBLE style bit set on"; an `HWND_OBJECT` ancestor counts as not visible).
`WinQueryWindowTextLength` gives the bytes `WinQueryWindowText` would write, without the null.
`WinSetParent` (`WindowManager::set_parent`) takes the window out of its old parent's children and puts it on top of the new parent's (`HWND_DESKTOP` and `HWND_OBJECT` keep no child list);
a frame or dialog that becomes a main window enters the Z-order (raised if visible) and one that stops being one leaves it — a frame inside another window is no longer drawn, since only main frames are composited;
a parent that is the window itself or one of its descendants is refused with `PMERR_INVALID_HWND` ("This cannot be a descendant of hwnd").
`fRedraw` is not needed: the compositor redraws the damage anyway. `WinSetOwner` sets `OS2Window::owner` (NULLHANDLE disowns).
`WinQueryWindowPtr` / `WinSetWindowPtr` read and write the application's window words — the same storage as `WinQueryWindowULong` — within `cbWindowData - 4`, or the window procedure for `QWP_PFNWP` (setting it replaces the procedure as `WinSubclassWindow` does; unverified); other negative indices fail with `PMERR_PARAMETER_OUT_OF_RANGE`.
`WinCreateStdWindow` gives the client its `flClientStyle`; one made with style 0 counts as visible too, as most programs that give 0 draw in it.

`src/loader/pm_frame.rs` lays frames out and adds frame controls.
`format_frame` is a pure function of a `FrameShape` (size, title-bar and menu-bar heights, border width, which scroll bars exist) giving the menu, `FID_VERTSCROLL`, `FID_HORZSCROLL` and client rectangles and the surface size;
`WindowManager::layout_frame` (pm_types.rs) applies it and returns the surface size — the frame below its title and menu bars — which is the client's size only without scroll bars, so callers that send `WM_SIZE` read the client's own size afterwards (`set_window_pos`, `finish_minmax`, the renderer's resize, `attach_menu_to_frame`).
Without scroll bars the layout is the old one (client at the frame's left, right and bottom edges, the border drawn over it); scroll bars lie inside the border, `FRAME_SCROLLBAR_W` (16) thick, and move the client's `x` / `y` only then.
Scroll bars are ordinary built-in `WC_SCROLLBAR` children of the frame (owner = frame) found by identity, created by `add_frame_scroll_bars` for `FCF_VERTSCROLL` / `FCF_HORZSCROLL` from `WinCreateStdWindow` and `WinCreateFrameControls`;
they paint into the frame surface (`find_frame_for_hwnd` stops at the frame), and `control_at` hits them with the client's controls (frame children that are built-in controls, in surface coordinates;
`control_under` turns client message coordinates into surface ones by adding the client's place, `client_view`), so arrows, shaft, slider drag and the held-button repeat work as on any scroll bar;
`notify_scroll` sends their `WM_VSCROLL` / `WM_HSCROLL` to the frame's client (`frame_msg_target`), as PM's frame procedure passes them on.
The client's own drawing honours its place above a horizontal bar (`DrawTarget::Client`, see the GPI section). Unverified:
the frame controls are placed in frame coordinates but painted from the surface origin, which starts inside the left border, so the vertical bar's right `border` pels lie under the frame border and the horizontal bar starts `border` pels right of it (the layout model of `format_frame` / `origin_in_parent`, unchanged here).
`WinCreateFrameControls` reads `FRAMECDATA` (10 bytes, `cb` checked), ORs the flags into `frame_flags` (chrome), loads the menu (`attach_menu`) and accelerator table, and puts a desktop `WC_FRAME` window into the Z-order;
`adopt_frame_client` (called by `WinCreateWindow`) makes a window with identity `FID_CLIENT` in a `WC_FRAME` window its client (`frame_to_client`), after which it is a standard frame everywhere.
`WinCalcFrameRect` and `WM_CALCFRAMERECT` use `client_rect_from_frame` / `frame_rect_from_client` (the insets of the same layout); `WM_QUERYFRAMECTLCOUNT` / `WM_FORMATFRAME` (`frame_default_message`, called first in `WinDefWindowProc`) list the frame-control windows and the client (`frame_control_places`) and write `SWP`s (bounded by that list, written through `write_swp`).
Warpine's own layout never sends those messages to the guest.
`set_window_pos` is the body of `WinSetWindowPos` without the `WM_MINMAXFRAME` round trip; `WinSetMultWindowPos` reads at most `MAX_MULT_SWP` `SWP`s, checks every handle first and then applies them, finishing a state change directly (`finish_minmax`).
`samples/pm_frame_scroll_test/` (68 checks and a golden picture:
clicks on both frame scroll bars, a slider drag, a click on the client, GpiQueryPel inside and below the client) runs as `gui_pm_frame_scroll_test_takes_the_pointer_on_frame_scroll_bars` / `gui_pm_frame_scroll_test_matches_golden`.
A frame's messages:
`WindowManager::message_route` (pm_destroy.rs) decides where a message to a window goes, for `WinSendMsg`, `WinDispatchMsg`, a modal dialog's loop, a send from another program and DDE:
a standard frame not subclassed takes it in Warpine's frame control (procedure 0, `WinDefWindowProc` for the frame), which passes the messages of `frame_passes_on` (all but what the frame processes itself or what is about one window:
its making, place, painting and focus) to its client with the client's handle; a broadcast and `WM_DESTROY` take the frame's own procedure (`own_proc`).
`WinFlashWindow` keeps the frame in `WindowManager::frame_flash` (`FlashState`); the GUI loop's caret timer calls `flash_frames`, which flips the phase and marks the frames dirty, and the compositor draws a flashing frame's title bar with `FlashState::title_active` (active and inactive swapped in one phase).

Window geometry is bounded in one place, `set_window_pos` (`bound_window_geometry`), which `WinSetWindowPos`, `WinSetMultWindowPos`, the remote `SetPos` and `WinRestoreWindowPos`'s profile record all reach;
`WinStartApp`'s `swpInitial` is bounded where it is read and where a child decodes it from `START_ENV` (`pm_startapp::bounded_swp`), as the first frame takes it without `set_window_pos`.
Window words of frames and built-in classes, whose `cbWindowData` Warpine does not know, end at `MAX_UNKNOWN_WINDOW_DATA` (1024 bytes):
a non-negative index past it is `PMERR_PARAMETER_OUT_OF_RANGE` (`pm_error::window_word_in_range`).

`src/loader/pm_accel.rs` adds application-made accelerator tables to the ones loaded from resources:
`WinCreateAccelTable` reads an `ACCELTABLE` (count and codepage, then 6-byte `ACCEL`s; at most 64K entries, read as one bounds-checked block) into `WindowManager::accel_tables`, recording its codepage in `accel_codepages` (also for loaded tables), `WinCopyAccelTable` writes `serialize_accel_table` up to `cbCopyMax` bytes (NULL buffer:
the size), `WinDestroyAccelTable` also removes the table from `window_accel`, and `WinQueryAccelTable` reads `window_accel` (0 = the queue's table).
Translation is unchanged (`accel_matches`).

`src/loader/pm_winmisc.rs` holds the smaller calls. `RT_STRING` and `RT_MESSAGE` resources are bundles of 16 strings (`bundle_of`:
bundle `id / 16 + 1`, entry `id % 16`) laid out as a USHORT codepage and 16 length-prefixed strings whose length counts the NUL `wrc` writes (`bundle_string`); `WinLoadString` used to read the codepage as the first length and is now shared with `WinLoadMessage` (`load_bundle_string`).
`WinSetWindowBits` and `WinSetWindowULong` go through `WindowManager::set_window_bits`, which for `QWL_STYLE` changes `OS2Window::style` and `visible` (before, `WinSetWindowULong(QWL_STYLE)` stored a window word that `WinQueryWindowULong(QWL_STYLE)` never read).
`WinSetDlgItemShort` / `WinQueryDlgItemShort` use `short_text` / `parse_short`, and `set_dlg_item_text` is shared with `WinSetDlgItemText`.
`WinQueryVersion` returns `OS2_VERSION_MAJOR | OS2_VERSION_MINOR << 8`, the constants `DosQuerySysInfo` reports too.

### Built-in window procedure and subclassed frames (ADR-0048)

- **`WrpBuiltinWindowProc`** (`WARPINE.5`, `warpine_api.rs` table; `Loader::builtin_window_proc`) is the address the guest sees for built-in windows' procedure.
  `set_window_proc` (`WinSubclassWindow`, `WinSetWindowPtr(QWP_PFNWP)`) returns it as the old procedure of an unsubclassed built-in window (`WindowManager::is_builtin_class` or `is_frame`) and stores 0 when it is set back.
  `wrp_builtin_window_proc` runs a message as `WinDispatchMsg` does for `pfn_wp` 0: `repaint_control` for `WM_PAINT`, else `dispatch_builtin_control`.
  `builtin_control_descendants`, the control hit test and `repaint_control` identify controls by class (`WC_*`), so subclassed controls stay painted and hit.
- **Standard frames** get `pfn_wp` 0 in `WinCreateStdWindow`.
  `dispatch_builtin_control` sends a standard frame (a `frame_to_client` key that is no dialog and no built-in class) to `def_window_proc`, the extracted `WinDefWindowProc`; other windows get `frame_default_message` (the formatting messages) and the `WM_QUERYDLGCODE` / `WM_MATCHMNEMONIC` answers (`pm_dialog::dialog_code`, `mnemonic`) before the class handlers.
- **Subclassed frame layout:** `WindowManager::layout_frame` queues `OwnerCallKind::FrameFormat { count: None }` for a frame with a procedure.
  `frame_format_setup` sends `WM_QUERYFRAMECTLCOUNT`; `frame_format_finish` queues `Some(n)` (≤ `MAX_FRAME_SWPS`), whose setup builds a block of the client `RECTL` (`FORMAT_RECTL_BYTES`) and `n` zeroed `SWP`s; `vcpu.rs` sizes the owner-call block up to `MAX_OWNER_BLOCK_BYTES` and points mp1 at the `SWP`s.
  The finish applies each `SWP` for a child of the frame (move, size, show, hide), posts `WM_SIZE` when the client changed and invalidates.
  `win_calc_frame_rect` makes a call chain of `WM_CALCFRAMERECT` for a subclassed frame.
  `show_created_frame` puts a `WC_FRAME` on the desktop in the Z-order at creation; `frames_its_children` lets `find_frame_for_hwnd` / `get_abs_rect_in_frame` stop at a `WC_FRAME` without a client.
- **Painting:**
  `ps_draw_target` gives a PS of a window inside a frame (not the frame, not the client) `DrawTarget::Child { frame, hwnd }`; `target_view` places it at `get_abs_rect_in_frame` with the window's extent.
  `PresentationSpace::paint_clip` (set by `WinBeginPaint` through `set_paint_clip`, cleared by `WinEndPaint`) joins `refresh_clip`.
  `queue_update_window` (`WinUpdateWindow`) queues `SyncPaint` owner calls, parents first; `WinShowWindow` invalidates a window it shows.
- **Keys and focus:**
  `def_window_proc` sends `WM_CHAR` to the owner (`win_send_msg`);
  `WindowManager::set_focus` defers the `WM_SETFOCUS` owed to windows with a procedure, per thread, when it runs in an API call, and the dispatcher (`api_dispatch.rs`, `we_exec.rs`) sends them through a call chain before that call returns (`send_deferred_focus`, a cross-thread send for another thread's window); outside a call, or past `MAX_DEFERRED_FOCUS`, they are posted.
  `dialog_items` / `is_guest_control` add the application's controls to Tab, groups and the first focus; `dialog_char_result` asks them `WM_MATCHMNEMONIC` as a chain (`ChainThen::DialogMnemonic`, `dialog_mnemonic_done`).
- **Threads and interruption:** `end_thread` calls `destroy_queue_windows` before `destroy_mq`, then `free_pending_guest_blocks`.
  The modal loop (`setup_dlg_dispatch`) ends for a killed thread (`queue_thread` → `tid_of_vcpu` → `is_killed`).
  `Conn::write` takes an `interrupt(fresh)` check made only at frame boundaries (`send_frame_or_interrupt`); `np_interrupt` uses `interrupt_restart` with nothing written, `interrupted` after.
  A socket call waits by `Sock::retry` (`sock_io.rs`).
- **Tests:** `pm_window.rs`, `pm_frame.rs`, `pm_paint.rs`, `pm_dialog.rs`, `pm_types.rs`, `npipe.rs`, `tcpip.rs` unit tests; `samples/pm_subclass_test` with a golden picture.

### Window coordinates and lookups

`src/loader/pm_query.rs`. `WindowManager::window_origin` gives a window's bottom-left corner in desktop coordinates, following how Warpine stores positions:
a main window or a dialog (`is_dialog`; dialogs are always placed on the desktop, whatever their parent) has desktop `x` / `y`; a standard frame's client has `x` = `y` = 0 but lies inside the frame's left border (`origin_in_parent` adds `frame_border_width`), at the frame's bottom edge, as the compositor places its surface; every other window is relative to its parent.
`WinMapWindowPoints` adds the difference of two origins to each `POINTL` (read and written as one bounds-checked block); `WinWindowFromPoint` converts the point to the desktop and walks down from `hwndParent` (`window_from_point`):
the topmost visible child whose rectangle holds the point (children are bottom to top, so the last match wins; a frame's client counts as visible like the compositor draws it), once for `fChildren` FALSE, to the deepest for TRUE; the desktop's children for this walk are the Z-order (the windows shown), for `WinMultWindowFromIDs` all main windows (`child_windows`).
`WinQueryDesktopWindow` answers `HWND_DESKTOP`, the parent Warpine reports for main windows.
`WinIsChild` uses `is_same_or_descendant`, with the desktop matching every window whose chain ends there and object windows (`root_of` = `HWND_OBJECT`) never children.
`WinQueryWindowProcess` finds the thread through the window's queue (`tid_to_hmq`, `threads::tid_of_vcpu`).
`WinEnumDlgItem` (`enum_dlg_item`) works on the immediate children of the dialog and maps `hwnd` to the child holding it; tab and group walks share `pm_types::step_from` (the next eligible window after a position, wrapping) and `group_range` (from the nearest `WS_GROUP` item to the next) with `next_tab_stop` / `next_in_group`, Warpine's dialog Tab and arrow keys.
`WinQueryClassName` names preregistered classes "#n" after their `WC_*` atom (`PUBLIC_CLASSES`, standard frames and `#Dialog` → "#1", `#Menu` → "#4", unknown atoms `WC_ATOM_…`), `WinQueryClassInfo` accepts an atom pointer (`0xFFFFnnnn`),
"#n" or a registered name and reports preregistered classes with `CS_PUBLIC` (`CS_FRAME` for the frame), no window words and the `WinDefWindowProc` thunk (`resolve_import`) as procedure — there is no guest procedure for a host-side control.
Unverified choices are listed in the module header.

### Vulkan: the graphics process (ADR-0217)

No process that runs a guest loads a graphics driver. `src/gpu/` is a program's graphics process (`warpine --gpu-server`, its link the standard input) and the way to it, `src/loader/vulkan.rs` and `vulkan_wsi.rs` the program's side.

- **A call's path:** the call boundary gives `Loader::vulkan_native` the ordinal and eleven arguments.
  `layout.rs` takes them from the program's memory by the call's table (`Params`:
  values, handles, structures with what they point at, chains) into a flat message; `client.rs`'s `GpuLink` adds it to the batch, and sends the batch when a call has an answer.
  `server.rs` copies the batch out of the shared memory, rebuilds each call's structures in its own memory (`layout.rs` again), turns handle numbers into the driver's, and `dispatch.rs` calls the driver.
  What comes back, up to 1 MB in the shared memory, is written by the same table:
  `Out` for what the driver writes, `Over` for what it may leave in part (query results), `Fill` for structures with a `pNext` chain it fills in.
- **The tables** (`tables.rs`, `dispatch.rs`) are generated:
  `cargo run --bin gen_vulkan -- write` from `targets/os2api.def`'s `VULKAN` lines and `vendor/vulkan/vk.xml`. To add a call:
  its line in the `.def`, its row in `api_registry.rs`, `gen_vulkan write`, and a line in one of the Vulkan samples.
  What the generator refuses needs `layout.rs` to grow first. Calls made by hand are its `BY_HAND` list.
- **What Vulkan ignores.** Many members count only in some cases, and may be anything otherwise. The generator's hand tables say when:
  `CONDITIONS` (a member that names the type of an array, or a flag that switches it off:
  `Count::When`, `Count::Unless`), `IGNORED`, and `NEEDED` for pipeline state that always counts. The rest of a pipeline's state is `Loose`:
  a pointer that cannot be read, or leads to something of another type, is sent as none, and so is an unknown handle (`LooseHandle`).
  Leave a new optional member strict only when Vulkan always reads it.
- **Floating point arguments** (`Param::Float`) are in the XMM registers, which are read only for the calls that have some.
- **By the program's side** (`loader/vulkan_pipelines.rs`): descriptor update templates, whose data only the template describes, and pipeline creation feedback, which the driver would write through a `const` chain.
- **Shaders** of the samples are GLSL beside them and SPIR-V in the committed `shaders.h`, so that building a sample needs no shader compiler: run `tools/shaders.sh SAMPLE` after a change (`glslang-tools`, `spirv-tools`).
- **Handles** are numbers, beginning where the program asks, so that those of a process that is gone never name objects of the next.
  Anything broken in a message ends the link. What Vulkan forbids beyond that is not checked: it can harm only that program's graphics process.
- **Waiting:** a call may take 60 s (`CALL_TIMEOUT`), then the driver counts as hung.
  What a program may wait for longer (fences, semaphores, a swapchain's image) `vulkan_wait` asks in parts, since what ends the wait may be another thread's call.
  `vkQueueWaitIdle` and `vkDeviceWaitIdle` become waits for fences (the own call `IDLE`), a query told to wait is asked again, and a present asks whether its copy has ended (`PRESENTED`).
  A thread that asks again and again gives way to others (`GpuLink::give_way`), and calls without an answer never wait for the link:
  they have a lock of their own.
- **Shared memory** (`gpu/sharing.rs`): `Sharing::pages` makes a sealed memfd for an allocation, and `importing` lends the driver its mapping.
  `MAP_MEMORY`'s answer brings the descriptor, `Loader::ext_alloc_shared` (`we_ext.rs`) puts it into the area as a block without frames (`GuestMem::share_phys`, `WE_SHARED_BASE`), and `Block::Shared` is a shadow that is never sent or fetched.
  What is bound to such memory must be made for it:
  a new call that makes buffers or images, or asks for their requirements, joins `Vulkan::create`, `ask_device` and `keep_apart`.
  The driver never hears of a flush of shared memory (`leave_shared_out`). `WARPINE_GPU_COPIES=1` switches it off, and the Vulkan samples run both ways.
- **Mapped memory that is copied** (`gpu/memory.rs`, `gpu/changes.rs`, `loader/vulkan_memory.rs`):
  the driver's mapping stays in the server, and the program gets a *shadow*.
  Its side keeps, for each page touched, what both sides last had, and sends only the bytes that differ (`vulkan_push`:
  before a submission, `vkSetEvent`, `vkSignalSemaphore`, at a flush and an unmapping).
  `vulkan_fetch` brings back what a device may have written, after a wait that succeeded (`WAITS`), at an invalidation and a mapping; the server knows where that can be from what was bound (`note_bound`).
  A new call that submits work, or whose success tells of finished work, joins these lists.
- **What programs are told** of a device is the driver's answer put right by `gpu/offered.rs`.
- **Swapchains** (`swapchain.rs`):
  images, their memory and the copy to a `SharedPixmap` in the server, right into its memory where that can be shared with the driver; `vulkan_wsi.rs` draws the pixmap into the window (`DrawOp::Pels`) and keeps FIFO's pace by `gui::pacing::shown_period`.
- **Packages:** the anchor holds one end of a socket pair (`client::serve_links`) and answers each packet with the link to a new graphics process; the package's process has the other (`WARPINE_GPU_FD`, one of `namespace::Links`).
- **Tests:**
  the Vulkan samples in `own_builds.rs`, with `we_vulkan_cts`, chosen cases of Khronos' conformance tests, on Mesa's lavapipe (`VK_DRIVER_FILES`), which CI requires (`WARPINE_REQUIRE_VULKAN`); the fuzz target `gpu_proto` for the message decoder; `ci/check_desktop.sh vulkan pkg-vulkan` for the host's own driver.
  After a change to `swapchain.rs`, look with Khronos' validation layer too:
  `WARPINE_SANDBOX=off VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LOADER_LAYERS_ALLOW=VK_LAYER_KHRONOS_validation`, with a runtime directory of its own, so that the graphics process starts with them.

### OpenGL: the same process (ADR-0217, stage 3)

`src/loader/opengl.rs` is the program's side of the `gl` calls, `opengl_pgl.rs` PGL and the windows, `pgl_gpi.rs` what PGL shares with GPI, `opengl_glu.rs` GLU, with its tessellator (`glu_tess.rs`), NURBS (`glu_nurbs.rs`) and the calls of both (`glu_calls.rs`).
`src/gpu/gl/` has what both sides share (`calls.rs`, `sizes.rs`, `pixels.rs`, `wire.rs`, `tables.rs`) and the graphics process's part (`server.rs`, `egl.rs`, `dispatch.rs`; `accum.rs` accumulation, `copy.rs` the state `pglCopyContext` copies).

- **The way in** is not the registry's handlers, since many calls take floats and doubles:
  `api_dispatch.rs` gives a 32-bit program's call to `opengl_narrow`, `we_exec.rs` (`Route::OpenGl`) a WE program's to `opengl_wide`.
  Each `gl` argument's kind follows from the tables; GLU's and PGL's are in `OTHERS`.
- **The tables** come from `cargo run --bin gen_gl -- write`: `targets/os2api.def`'s `OPENGL` lines and `vendor/opengl/gl.xml`, and with them the SDK's `GL/gl.h`.
  How much a pointer names is the registry's `len`, or a rule in `sizes.rs` where the registry only says `COMPSIZE`.
- **On the wire** (`wire.rs`) a value is a word, data its length and bytes.
  Data past 256 KB goes ahead in parts (`own::UPLOAD`); outputs past 512 KB are fetched in parts (`own::FETCH`).
  Pictures are tightly packed there (`pixels.rs` has `glPixelStore`'s layout), and vertex arrays go only with a draw (`own::DRAW`).
- **Not trusted:** `wire::arguments` and `Draw::read` give the driver no pointer but null or one to as much memory as the call reaches. The fuzz target `gpu_proto` covers both. What OpenGL refuses is the driver's to refuse.
- **Contexts and buffers** (`server.rs`): each context has a framebuffer object for each window it was current on. A context of ours in each `Family` makes the buffers and brings the pictures.
- **Locks:** `SharedState::opengl` is held while a call runs, and taken with no other held. A picture is drawn into its window after it is given back.
- **GLU's calls into the program** are a call chain (`ChainThen::GluJob`):
  the polygon is cut first and kept as a `Job`, and no lock is held while a callback runs. A program that leaves a callback drops the job (`glu_job_left`).
  `glu_tess.rs` works on a grid of integers, so whether two edges cross is decided exactly.
- **Tests:** `gl_test`, `gl_glu_test` and `gl_pgl_test` (32-bit), each with its `we_` twin of the same source, on Mesa's software renderer (`SOFTWARE_OPENGL` in `tests/integration.rs`), with one golden picture for both widths.

### OpenGL ES and EGL (ADR-0217)

- **The program's side:**
  `loader/egl.rs` has EGL's objects and rules, `egl_configs.rs` its configurations, `gles.rs` the calls, `gles_arrays.rs` vertex arrays in the program's memory, `gles_map.rs` mapped buffers.
  All of it lives in `OpenGl::es`, under the lock OpenGL has. `we_exec.rs` routes there by `Route::Egl`.
- **The graphics process:** `gpu/gles/server.rs`, on the host's EGL (`gpu/gl/egl.rs`, shared with OpenGL). Its messages are OpenGL's from `gles::FIRST` on. The server puts the other API's context back when a program changes between the two.
- **Nothing the driver gets is an address of the program's.**
  Before an offset is passed on, its buffer must be bound; before a draw, every enabled array must be in a buffer or have come along, long enough.
  A new call with a pointer needs a rule in `gles/sizes.rs`, or `gen_gl` fails.
- **Names:** `GL_LINK_NAME` in the generated headers makes the symbol `GLESV2.glClear`, which `lx-link` finds by module and name. A name without a module is the first module's in `os2api.def`.
- **Tests:** `we_gles_test`, built by GCC and clang, on Mesa's software renderer; its mode `lost` with `we_opengl_survives_its_process`.

### Input state and message time / position

`src/loader/pm_keystate.rs`. `WindowManager::key_state` (`InputState`) holds three things. The physical keyboard by scan code:
the GUI thread calls `physical_key` for every SDL key press and release (`track_physical_input` in `sdl_renderer.rs`, before anything else handles the event, so keys for the VIO window count too); `WinGetPhysKeyState` reads 0x8000 down and 0x0001 "pressed since the last call", which the read clears.
The synchronous state by virtual key:
`pm_input::next_input` calls `read_input` when a thread removes an input event from the system input queue, so a `WM_CHAR` with `KC_VIRTUALKEY` (a repeat — `KC_PREVDOWN` while down — is no new press; `VK_BACKTAB` also sets `VK_TAB`) or a `WM_BUTTONn*` message updates what `WinGetKeyState` reports:
the state "at the time that the last message obtained from the queue was posted". It is one table for the process (unverified).
The pointer position (`pointer`, desktop coordinates, bottom-left origin), updated by the GUI thread on every mouse event and by `WinSetPointerPos`, which also sends `GUIMessage::SetPointerPos` so the renderer warps the host pointer (not in a scripted session).
`sdl_keycode_to_vk` maps Shift, Ctrl, Alt / AltGr, Caps Lock, Pause and Print Screen to their `VK_*`, so these keys reach programs as virtual keys.

The system input queue stores each event with its arrival time (`stubs::ms_count`, the `QSV_MS_COUNT` clock) and the pointer position (`QueuedInput`); `WindowManager::next_queued` stamps any other message when it is read (`note_read`) and records the time and position in the queue (`PM_MsgQueue::last_msg_time` / `last_msg_pos`) for `WinQueryMsgTime` / `WinQueryMsgPos`.
`WinGetMsg` / `WinPeekMsg` write them into the `QMSG` — `ptl` is a `POINTL` of two LONGs at offsets 20 and 24, then `reserved`.
Pointer messages from the renderer carry coordinates of the window that gets them (`pointer_local`): a standard frame's client, inside the frame's border.

### System colours

`src/loader/pm_syscolor.rs`.
`SysColorTable` holds the 41 `SYSCLR_*` values as atomics, shared (`Arc`) by `WindowManager::sys_colors` and every `PresentationSpace`, so it is read without a lock.
The defaults are Warpine's drawing colours where one corresponds (title bars, desktop, control face, selection, menus, entry fields, scroll bars, borders) and the PM Reference's table otherwise.
`WinSetSysColors` checks options (`LCOL_RESET`, `LCOL_PURECOLOR`), format (`LCOLF_INDRGB` pairs, an even count; `LCOLF_CONSECRGB` from `lStart`) and every index before it sets anything (`parse_sys_colors`), then `broadcast_sys_color_change` posts `WM_SYSCOLORCHANGE(flOptions, 0)` to each main window's message target (`frame_msg_target`) and `WM_PAINT` to every frame and dialog.
Readers:
the compositor builds `TitleColors::of(&wm.sys_colors)` on each composite and `ChromeCache::set_colors` re-renders a title bar whose colours changed;
an embedded dialog reads the inactive title colours when it paints its own title bar (`paint_embedded_dialog_chrome`, ADR-0069);
`PresentationSpace::resolve_color` and `Loader::map_color` (`WinFillRect`) resolve a `SYSCLR_*` colour value through the table.
The desktop background, control faces and menus still use their constants.

### Mouse pointers

`src/loader/pm_pointer.rs` keeps the pointers in `PointerManager` (`SharedState::pointers`, locked before `window_mgr`).
`WinQuerySysPointer(desktop, iptr, fCopy)` returns `SYS_HPOINTER_BASE + iptr` for the `SPTR_*` pointers of `<pmwin.h>` (1–14, 18–39) or, with `fCopy`, a new handle the caller destroys; a bad index fails with `PMERR_PARAMETER_OUT_OF_RANGE`.
`WinSetPointer` / `WinQueryPointer` change and report the current pointer (initially the arrow; NULLHANDLE removes it; a bad handle fails with `PMERR_INVALID_HPTR` and keeps the current one), `WinShowPointer` keeps PM's display level (TRUE lowers it to no less than 0, FALSE raises it; visible at 0; `SV_POINTERLEVEL`).
`WinLoadPointer` finds the `RT_POINTER` resource by module (`ResourceManager::find`) and `decode_pointer_resource` turns it into RGBA with a top-left hot spot:
`PT` / `IC` (one 1-bpp bitmap of double height, AND mask over XOR mask) and `CP` / `CI` (the mask bitmap, then the colour bitmap), both header layouts, any depth and compression `pm_bitmap` decodes; a `BA` array picks the first 32 × 32 entry, colour before black-and-white.
Every offset is checked, images are at most `MAX_POINTER_DIM` square, at most 64 array entries are read and their offsets must grow.
"Invert screen" pels are drawn black (a colour cursor cannot invert).
`WinDestroyPointer` frees pointers the thread created; destroying the current one shows the arrow.
Whenever what is shown changes, `GUIMessage::SetPointer(Option<PointerShape>)` goes to the GUI thread (sent under the pointer lock, so updates arrive in order), where `gui/pointer.rs` `HostPointer` makes and keeps the SDL cursor:
colour cursors of the assets pack's pointers for the arrow, I-beam, wait, move and sizing arrows and the illegal pointer (`assets::pointer`, hot spots in its manifest; SDL's system cursor of the same kind only when a colour cursor cannot be made), colour cursors for the message-box icons and loaded pointers; on the `dummy` driver nothing is shown and nothing fails.
`WinDefWindowProc` sets the arrow on `WM_MOUSEMOVE` (PM Guide), or over a frame's sizing border the sizing arrow of the edge or corner (`sizing_sptr`, the renderer's own `resize_hit_test`).
A built-in control's `WM_MOUSEMOVE` (`dispatch_builtin_control` → `control_mouse_pointer`) shows the control's pointer (`control_sptr`:
the I-beam for entry fields and MLEs, the arrow for the other control classes) and queues an owner call `OwnerCallKind::ControlPointer` (`pm_owner.rs`):
`WM_CONTROLPOINTER(id, hptr)` to the owner, whose answer, if it is another known pointer, is shown (`control_pointer_answered`); `WinDefWindowProc` returns mp2.
Identical pending calls are not queued twice, so a stream of moves asks once per run of the owner's queue.
`samples/pm_pointer_test/make_ptr.py` writes the sample's `.ptr` files from the documented format (Toolkit "Bitmap File Format").

### Keyboard accelerators

`ACCELTABLE` resources (`u16 cAccel, u16 codepage`, then `ACCEL { u16 fs, key, cmd }`) are parsed by `pm_dialog::parse_accel_table`; `WinLoadAccelTable` registers one and `FCF_ACCELTABLE` gives a frame the table with its `idResources`.
`WinSetAccelTable` with a window sets that window's table, with `NULLHANDLE` the queue's.
`WinGetMsg` and the modal dialog loop translate a key press (`translate_queued_accelerator()`):
the tables of the target window's frame (or dialog), of the queue and of the system (`SYSTEM_ACCELS`:
Alt+F4 → `WM_SYSCOMMAND(SC_CLOSE)`) are searched in that order, and a match is delivered to the frame's client (or the dialog) as `WM_COMMAND` — `WM_SYSCOMMAND` for `AF_SYSCOMMAND`, `WM_HELP` for `AF_HELP` — with mp2 = `CMDSRC_ACCELERATOR`.
`accel_matches()` requires Ctrl and Alt exactly as the entry says, Shift too for `AF_VIRTUALKEY` / `AF_SCANCODE` (for `AF_CHAR` the character already includes it), and compares characters without case when Ctrl or Alt is held (chords report the unshifted character).
`WinTranslateAccel` applies the table it is given to a `QMSG` and readdresses it to the window it names.

**Sends between threads** (`pm_send.rs`, ADR-0249).
`WinSendMsg` to a window of another thread puts the message into that thread's queue of sent messages and waits; the window's thread runs it as a call chain and answers.
Every loop in which a thread waits serves those messages and then goes on where it was: `WinGetMsg`, the modal loops, a send of its own, the three waits for semaphores (`win_wait_sem`, which goes on by the time that is left).
A new call that waits in PM must do the same, else who sends to its thread waits as long. What ends a window, queue or thread answers the sends that wait there.

**Focus changes** (`pm_focus.rs`):
the methods of `WindowManager` only change the state; what the windows are owed since they were told last (`owed_focus`) is sent as a call chain at the end of the API call, or posted when the change came from no thread of the program.
Never write the focus or the active frame anywhere else.

**Getting messages.** `WinGetMsg` (waits) and `WinPeekMsg` (never waits; `PM_REMOVE` / `PM_NOREMOVE`) share `next_message()` in `pm_msgqueue.rs`:
the first queued message that passes the window filter (that window or a descendant, `is_same_or_descendant()`) and the message range (`msg_in_range()`:
both 0 = all, `first > last` = all but the gap between them — the exact bounds are unverified) is written to the `QMSG`, translated if it is an accelerator keystroke.
`WM_QUIT` passes every filter, so a filtered loop still ends. `WinDefWindowProc` turns `WM_SYSCOMMAND(SC_CLOSE)` into `WM_CLOSE`.

---

### System menu, keyboard move / size and WinPopupMenu

**Keyboard menu mode** (`loader/pm_menubar.rs`).
F10 is a `SYSTEM_ACCELS` entry for `WM_SYSCOMMAND(SC_APPMENU)` (F1 one for `WM_HELP`); `WinDefWindowProc` answers it with `Loader::app_menu`, which puts the frame's `FID_MENU` window into menu mode.
The state lives in the menu window's `window_ulong[-2]` (`MenuMode`:
bar item and pull-down row, 1-based words), beside the open pull-down in `[-1]` that the mouse code uses; the renderer draws both from `pm_menubar::draw_state` through `ChromeCache` (`draw_menu_bar` highlights the item, `draw_menu_pulldown` the row).
The keys are taken where accelerators are translated (`translate_queued_accelerator` calls `menu_mode_message` first):
in menu mode a `WM_CHAR` for the menu's frame goes through the pure `menu_key` and is delivered as `WM_NULL`, or replaced by the chosen item's `WM_COMMAND` to the client; a button press elsewhere ends menu mode; Alt pressed and released with no key between (`WindowManager::alt_alone`) becomes `SC_APPMENU`.
A key's `WM_CHAR` carries the character it typed (`KC_CHAR`), which mnemonics are compared with. ADR-0117.
The client is told through owner calls (`OwnerCallKind::MenuInit` / `MenuSelect` / `MenuEnd`, `pm_owner.rs`):
`set_menu_mode` turns each change of state into calls with the pure `transition_calls` (`WM_INITMENU` when menu mode starts and before a pull-down drops, `WM_MENUSELECT(FALSE)` on a highlight change, `WM_DRAWITEM` again for an owner-drawn row the highlight reaches or leaves, `WM_MENUEND` when it ends);
a chosen item queues `MenuSelect` with the command to post, which `owner_call_finish` posts only on a TRUE reply (without a guest window procedure, `menu_notify_setup` posts it at once).
The mouse path in `dispatch_builtin_control` does the same through `mouse_menu_opened` / `mouse_menu_closed` / `mouse_menu_chose`, before the pull-down's owner-drawn items are queued, so `WM_INITMENU` comes first.
Tests drive owner calls with `Loader::drain_owner_calls`. *Cascades*: an open cascade is `window_ulong[-3]` (`Cascade`:
the pull-down row, the highlighted row in it), written by `set_menu_mode` from `MenuMode::sub` (the keyboard; `cascade_key` handles keys inside it, `transition_calls` adds `WM_INITMENU` and the owner-drawn items when one opens) and by `mouse_cascade` (a click on the row; `open_cascade` hit-tests clicks in it, `close_pulldown` clears both keys).
`cascade_offset` places it from the pull-down's corner inside the frame, for the loader's hit tests and the renderer alike:
`ChromeCache` renders it as `MenuChrome::cascade_pd`, `cascade_rect` sets `FramePlacement::cascade`, and every compositor draws it after the pull-down like one (the desktop-server client sends it as another item).
*Pointer and `MIA_NODISMISS`*:
`WinDefWindowProc` passes `WM_MOUSEMOVE` to the menu while a pull-down is open, and `mouse_menu_hover` keeps the highlighted row in `HOVER_ROW_KEY` (the cascade's in `Cascade::hilite`), which `draw_state` draws when no keyboard mode is on, queuing the same `DrawMenuItem` / `MenuSelect` calls the keyboard highlight does;
`keeps_open` makes a chosen `MIA_NODISMISS` item leave the menu open on either path (`mouse_menu_chose`'s `keep_open`).

**Menu items and the system menu** (`loader/pm_menuitems.rs`).
`dispatch_builtin_control` passes `MM_INSERTITEM..=MM_ISITEMVALID` for a `#Menu` to `menu_item_message`, which works on `OS2Window::menu_items` through `item_path` (indices from the top level down; into `children` when `fIncludeSubmenus`) and marks the frame dirty, so the chrome cache redraws (`draw_menu_bar` / `draw_menu_pulldown` grey `MIA_DISABLED` and mark `MIA_CHECKED`).
The system menu stays the renderer's pop-up; `WindowManager::system_menu_window` makes an invisible `#Menu` with id `FID_SYSMENU` (one `SC_SYSMENU` item whose children are `system_menu_items`, built from `gui/system_menu.rs`) the first time `WinWindowFromID` asks.
`open_frame_menu` folds its attributes into the pop-up (`system_menu_attr`), and `WinDefWindowProc` / `WinDefDlgProc` turn `SC_CLOSE` away when `close_disabled`.

**How a menu is laid out** (`loader/menu_layout.rs`): one module gives every item its rectangle, for the renderer, the hit tests, `MM_QUERYITEMRECT`, the cascades' places and the owner's bitmaps alike.
`pulldown_layout` makes columns (`MIS_BREAK`, `MIS_BREAKSEPARATOR`), `bar_layout` rows, both put the `MIS_BUTTONSEPARATOR` items last; the pop-up menu's `popup_layout` uses the same `columns`.
An item shows its `MenuItem::picture`: a `MIS_BITMAP` item's bitmap as it is once its menu's owner answered `WM_INITMENU` (`take_menu_pictures`), or what its owner drew.
`MenuPictures` holds each bitmap's picture once, and at most 64 MB of pictures a process; an item past that is its text.

There is no `FID_SYSMENU` window.
`WinDefWindowProc` / `WinDefDlgProc` turn `WM_SYSCOMMAND(SC_SYSMENU)` into `GUIMessage::SystemMenu` (`loader/pm_sysmenu.rs`, `Loader::frame_syscommand`), and the renderer opens a `PopupMenu` built by `system_menu::frame_system_menu_items(frame_flags, state)` below the icon; a click on the icon opens it directly, and Alt+Space / Shift+Esc are in `SYSTEM_ACCELS`.
`PopupOwner` decides where a choice goes:
a frame's menu → `WM_SYSCOMMAND(SC_*, MPFROM2SHORT(CMDSRC_MENU, fPointer))` to the client; a `WinPopupMenu` menu → `WM_COMMAND` / `WM_SYSCOMMAND` / `WM_HELP` to the owner; the VIO menu → `vio_command`.
Item order, accelerator texts and enabling follow the GG24-3732 screenshot also used for the VIO menu (unverified against a reference page).

`SC_MOVE` / `SC_SIZE` (Alt+F7 / Alt+F8) become `GUIMessage::TrackFrame` when `system_menu::can_track` allows (Move unless maximized; Size only with `FCF_SIZEBORDER` in the normal state).
The renderer keeps a `FrameTrack` around `frame_track::KeyTrack`, a pure state machine:
arrows move by `FRAME_TRACK_STEP` (8 pels) or, when sizing, first pick an edge or corner; Enter keeps, Esc restores; one `WM_SIZE` is posted at the end.
The VIO window uses the same `KeyTrack` with a cell-sized step. The frame itself moves, not an outline. A subclassed frame tracks itself instead:
it is posted `WM_TRACKFRAME`, and asked `WM_QUERYTRACKINFO` through its own procedure (ADR-0089).

`WinPopupMenu` maps `(x, y)` from the parent window to the desktop — the menu's bottom-left corner, or the middle of the item's row with `PU_POSITIONONITEM` — and sends `GUIMessage::PopupMenu` with the menu's items, their submenus and a conditional cascade menu's default (`MS_CONDITIONALCASCADE`, marked with `pm_menuitems::with_default_mark`).
`PopupMenu` keeps the pop-up and its open cascades as levels (at most `POPUP_MAX_CASCADES`):
keys act on the innermost level, Right / Enter / a mnemonic open a cascade, Left / Esc close one, and the pointer resting on a row opens its cascade.
It renders all levels into one picture the size of the rectangle holding them, and `parts()` names each level's rectangle in it.
The scene's `Overlay` carries those parts:
the software and layered compositors draw only them, and the remote compositor sends them as the overlay item's parts, which the desktop server already draws and hit-tests (ADR-0052).
Notifications:
`win_popup_menu` sets the menu's owner, keeps the request in `WindowManager::pending_popups` and queues the owner calls `MenuInit` and `ShowPopup` (`pm_owner.rs`); `ShowPopup`, made after the owner's `WM_INITMENU`, reads the items again (`show_pending_popup`) and sends `GUIMessage::PopupMenu`.
The renderer queues `MenuSelect` (with the command to post for a choice) and `MenuEnd` owner calls for the menu window (`menu_owner_call`) and posts it `WM_NULL`, so its owner's thread makes them when it dispatches that.

## Text-Mode Console Subsystem

**Modules:**
`src/loader/console.rs`, `src/loader/viocalls.rs`, `src/loader/vio_text.rs`, `src/loader/vio_mode.rs`, `src/loader/vio_popup.rs`, `src/loader/vio_lvb.rs`, `src/loader/vio_fullscreen.rs`, `src/loader/vio_font.rs`, `src/loader/kbdcalls.rs`,
`src/loader/kbd_focus.rs`, `src/loader/kbd_line.rs`, `src/loader/kbd_layout.rs`, `src/loader/key_codes.rs`, `src/text_screen.rs`, `src/gui/text_cells.rs`, `src/gui/vio_keys.rs`

OS/2 text-mode applications use two subsystems: **VIOCALLS** (Video I/O) for screen output and **KBDCALLS** (Keyboard) for input.

`vio_text.rs` holds the screen operations on `VioManager` that the string, scroll and pop-up calls share:
`write_chars` / `read_chars` (from a cell on, wrapping, stopping at the end of the screen), `scroll_rect` (a rectangle in one of four directions, corners and counts clamped to the screen, 0 lines a no-op),
`begin_popup` / `end_popup` (a `SavedScreen`), and `KbdState`, the logical keyboard's status, codepage, `KbdOpen` handles and the key `KbdPeek` took from standard input (`KbdCharIn` returns it first).
Every VIOCALLS / KBDCALLS ordinal in the def needs its Pascal argument size in `viocalls_arg_bytes` / `kbdcalls_arg_bytes`:
the callee removes the arguments (`every_vio_and_kbd_ordinal_has_its_argument_size`).

`vio_mode.rs` has the records of `VioGetMode`, `VioSetMode`, `VioGetConfig` and the cursor's type; `vio_popup.rs` the pop-up's owner, who waits for it and which calls work during one; `kbd_focus.rs` the keyboard's bond to one handle (`KbdFocus::access` says whether a handle reads, waits or is refused), a leaf lock (ADR-0251).

`vio_lvb.rs` is the logical video buffer (ADR-0135):
`vio_get_buf` allocates one tile per process (an LDT data tile limited to the buffer) and keeps `VioManager::lvb`; `lvb_sync`, run after every VIO call (`viocalls_with`) and before `VioShowBuf`, writes the cells whose screen content differs from `Lvb::seen` into the buffer, so the program's unshown writes elsewhere stay; `vio_show_buf` shows whole cells through `write_cell_str`.
`lvb_bytes` caps the length at `MAX_LVB_BYTES` (65,534, the largest whole-cell length a USHORT holds), and the sync follows it.
`VioReadCellStr` checks the start (`ERROR_VIO_ROW` / `ERROR_VIO_COL`), reads the codepage bytes and attributes the program wrote (`VioManager::read_raw_cells`, so a DBCS character comes back as its lead and trail bytes), wraps to the next line and stops at the end of the screen, as `VioWrtCellStr` does, and writes its result in one guest write.

`vio_fullscreen.rs` is the full-screen protocol:
`FsWaits` (in `VioManager`) holds each wait's owner and whether it waits; `vio_fs_wait` blocks on `SharedState::vio_cond` with the console lock, looking at the exit and kill flags every 50 ms, until `vio_fs_undo` sets the answer (`ERROR_VIO_RETURN`) or flags the thread killed (`UNDOK_TERMINATE`, ended at its return as by `DosKillThread`).

`avio.rs` is advanced VIO:
`AvioTable` holds a process's presentation spaces (`SharedState::avio`, never held with `console_mgr`), each a `VioManager` of its own in SDL mode;
`Loader::vio_of(hvio)` gives the VIO handlers the screen or the space as a `VioTarget` guard, and `viocalls_with` calls `avio_after_call` with each call's last parameter, its handle, so an associated space is blitted into its window (`cell_pels`, `WindowManager::window_draw_target`).

`vio_font.rs` is `VioGetFont` / `VioSetFont`:
`read_font_info` reads a `VIOFONTINFO` and turns its 16:16 `pbData` into a flat address (`ldt_flat`);
`rom_font_of` gives the ROM font of 8 × 8 or 8 × 14 cells from `build.rs`'s `font_rom.rs` (`ROM_8X8` from `vendor/unscii/unscii-8.hex`, `ROM_8X14` from `vendor/terminus/ter-u14n.bdf`;
a missing character Unifont's reduced), and `rom_font` builds the 256 glyphs the screen draws for a code page's bytes from Unifont (DBCS lead bytes blank).
A program's font goes into `VioManager::font` (an `Arc<[u8]>`, 4096 bytes); `VgaTextBuffer::snapshot` copies the `Arc`, and `render_cells_sized` draws a single-byte cell from it by the cell's raw byte, DBCS pairs still from Unifont (`dbcs_cell_glyph`).
The snapshot also carries the attribute colours (`VioState::palette` through `ega_color`) and the blink mode (`VioState::intensity` 0:
bit 7 blinks the character in the cursor's phase); `VioManager::set_codepage` (`VioSetCp`, `DosSetProcessCp`) decodes every cell's raw byte again.
The VIO window's `Shown` compares the raw bytes, font, palette and blink phase too, so a change to any of them redraws.

### Window or streams

A text program's one screen is the VIO window (ADR-0221). Without it the program runs on its standard streams:
`VioManager` keeps the same screen in memory, and what `write_tty` takes goes to standard output too (`open_streams`, `StreamText`:
UTF-8 for the host, a double-byte character split over two writes put together).
`text_screen::in_codepage` says when a stream is read by OS/2 programs instead (a child's:
its parent's relay, a file or pipe of the drives) and stays in the program's codepage; `WARPINE_STREAMS`'s value says whether standard error is one as well.

### VioManager (console.rs)

`VioManager` is the central state object for text-mode I/O. It maintains:

- A **screen buffer** of `(char, attribute)` cell pairs, row-major, 80×25 until `VioSetMode`.
- **Cursor position** (`cursor_row`, `cursor_col`) and visibility/shape (`cursor_visible`, `cursor_start`, `cursor_end` — VGA scan-line indices 0–15).
- `stream`, set until a window opens (`open_streams` / `close_streams`): TTY output goes to standard output as well.
- `stdin_pending_lf` — for CR→CRLF translation across consecutive `DosRead` calls.
- `stdin_cooked_chars` — running count of printable chars echoed since the last CR/LF; used to bound backspace echo in cooked-mode `DosRead` (prevents erasing the shell prompt).

VIO write methods (`write_tty`, `write_char_str_att`, `write_n_cell`, `write_n_attr`, `scroll_up`, `scroll_down`) update the screen buffer, which the VIO window draws on its next pass; `echo_typed` shows what the user typed, leaving out standard output where a terminal has echoed it.

#### VioScrollUp / VioScrollDn — OS/2 special case

`VioScrollUp` / `VioScrollDn` accept a `pCell` pointer to a 2-byte `(char, attr)` fill cell.
**If `lines == 0`, OS/2 defines this as "clear the entire region"** (fill all rows from `top` to `bottom` with `fill_cell`).
A null `pCell` defaults to `(' ', 0x07)`.

### Text cells (gui/text_cells.rs)

`VgaTextBuffer::snapshot` copies `VioManager`'s state for one frame; `render_cells` / `render_cells_sized` / `render_rows_sized` draw it. The cursor blinks by **wall-clock time**: on for 500 ms, off for 500 ms.

**Cursor rendering** uses XOR-inversion of all RGB channels (`old ^ 0x00_FF_FF_FF`), guaranteeing the cursor bar is visible regardless of the underlying cell's fg/bg colour (including black-on-black `attr=0x00`).
Degenerate cursor shapes (`cursor_start > cursor_end`) fall back to the default underline at scan lines 14–15.

**Glyph rendering**:
`get_glyph_for_char(ch: char) -> [u8; 16]` does a binary search over the `UNIFONT_SBCS` table (7282 half-width 8×16 entries generated from GNU Unifont 17 by `build.rs`).
Characters absent from Unifont return a blank glyph.
For DBCS wide characters, `get_glyph_dbcs(ch: char) -> [u8; 32]` searches the `font_unifont_wide.bin` binary blob (49,804 16×16 entries).
The old hand-crafted `src/font8x16.rs` was removed in Unifont Phase A.

**CGA palette**: `CGA_PALETTE: [u32; 16]` — ARGB8888 values indexed by 4-bit colour nibble (bits 3:0 for foreground, 7:4 for background in the attribute byte).

**Keys** (`gui/vio_keys.rs`): `kbd_key_down` / `kbd_text_input` turn SDL key and text events into `KbdKeyInfo` entries of `kbd_queue`.

### VIO programs in a PM window

On OS/2 the session type is chosen when a program starts, not by the program:
a window-compatible VIO program runs either "OS/2 full screen" or in an "OS/2 window" on the PM desktop (`DosStartSession` `SSF_TYPE_FULLSCREEN` / `SSF_TYPE_WINDOWABLEVIO`; the default type is the program's own).
The program only says what it allows, in the application-type bits of its LX module flags (100h "Incompatible with PM windowing", 200h "Compatible with PM windowing", 300h "Uses PM windowing API").
Warpine has the window only: what asks for full screen opens it too, and the values stay in the API and the profile (ADR-0221).

`run_vio_session` (`main.rs`) closes `VioManager`'s streams, sets `use_sdl_text`, then starts the PM renderer and calls `SdlRenderer::attach_vio_window`, which creates the frame through `WindowManager::create_vio_frame` (`loader/vio_frame.rs`):
class `#VioWindow`, `FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER`, no message queue, `cols × 8` by `rows × 16` pels inside its border and title bar (`vio_frame_size`), active and on top (`WindowManager::vio_frame`).
On every pass of the GUI loop `VioWindow::update` first compares the console's state, the frame's geometry and the blink phase with what the last pass saw, without copying (`Probe`), and returns at once when nothing changed.
Otherwise it snapshots the buffer and, when the cells, the size or the cursor's blink phase changed, draws the screen with `render_cells`.
When only the cursor blinked or moved (`Shown::same_but_cursor`), it redraws just the old and new cursor rows (`render_rows_sized`).
It then writes into the frame's surface, which starts inside the left border (`Surface::put_span`), only the client rows that differ from what it wrote last (`written`); a mode change resizes the frame keeping its top edge (`fit_vio_frame`).
The program writes the buffer without waking the loop, so the loop waits at most `VIO_POLL` (30 ms) while a VIO window exists.
While the frame is the active window, key presses and text go to `kbd_queue` (`kbd_key_down` / `kbd_text_input`) instead of the PM input queue; the close button and a double click on the system-menu icon end the program (`VioWindow::close`), and the title bar moves it.
**View, scroll bars and size** (`gui/vio_view.rs`, `loader/vio_frame.rs`).
The frame (`FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINBUTTON | FCF_MAXBUTTON`) is a view on the screen, "a view on the larger logical video buffer (LVB)" (IBM `MouGetPtrPos`):
`VioLayout` divides the client between the text view and scroll bars (`vio_scroll_bars`:
a bar appears in a direction the view is short of the screen, and its room may let the other need one), `VioWindow` renders the whole screen, inverts marked cells and composes the visible part from `origin` plus the bars into the surface.
`clamp_vio_size` keeps the frame between `VIO_MIN_*` and the whole screen (plus a bar's room where needed — unverified); a border drag goes through the pure `resized_rect` (which fixed the inverted N/S edges of every frame).
The view follows the cursor when it leaves (`follow_cursor`, unverified).
Minimize / maximize / restore run host-side through `WindowManager::vio_minmax` (`begin_minmax` / `finish_minmax` without a client); maximize goes to `vio_maximized_rect`, the whole screen up to the desktop (user reports:
a maximized window may still need its scroll bar).
A mode change refits a normal frame (`fit_vio_frame`, `vio_screen`), re-maximizes a maximized one and updates a minimized one's restore words.

**System menu and clipboard** (`gui/popup_menu.rs`).
`PopupMenu` is a renderer-level pop-up (items with id, `~` mnemonic, accelerator text, enabled, checked, separators; Up / Down / Home / End / Enter / Esc / mnemonics; hover and release to choose) drawn like the pull-down as a `Scene::overlay` with its own damage in both compositors.
For the VIO window it opens below the system-menu icon on a single click, Alt+Space or Shift+Esc (unverified keys) with `system_menu_items` in the order of IBM's screenshot of an OS/2 window (GG24-3732):
Restore, Move, Size, Minimize, Maximize, Hide, Close, Window list, Help, Font Size, Scroll, Mark, Copy, Copy All, Paste.
Move / Size start a keyboard move / size (arrows by a cell, Enter, Esc). `VioWindow` has a mode (`VioMode`: Normal, Mark, Scroll; the title gets "Marking:
" / "Scrolling: " in front).
In Mark mode button 1 marks a rectangle of cells (`CellRect`), drawn inverted; a drag held past the view's edge scrolls it a cell every `AUTOSCROLL_RATE` (`VioWindow::autoscroll`, called each GUI pass; `VioLayout::cell_beyond`); keys (`ViewKey`, `view_key_of`) move or, with Shift, extend the mark (`vio_view::mark_key`) and Enter copies.
In Scroll mode they scroll the view (`VioLayout::scrolled_origin`).
Font Size, Help and the window list open further pop-ups of the VIO window (`open_vio_popup`):
`font_size_items` (`CMD_FONT_FIRST + n` → `WindowManager::set_vio_cell`, which refits the frame like a mode change;
the cell size is `wm.vio_cell`, carried by `VioLayout::cell` and drawn by `text_cells::render_cells_sized`, which resamples the 8 × 16 glyphs), `help_items`, and the switch list's visible entries (`pm_switch::window_list_entries`, the session's over the desktop link;
a pick goes to `host_switch_to`).
Hide (`VioWindow::hide`) hides the frame and, with nothing else of the program to activate, leaves none active; the GUI-thread changes go to the desktop server with `report_host_change`.
The VIO frame's switch-list entry is added when it is created (`add_vio_switch`); Ctrl+Esc reaches its window list also while it is hidden (`vio_takes_window_list_key`).
Copy / Copy All put `rect_text` (trailing blanks trimmed, CRLF between lines) into `clipboard_text` and the host clipboard; Paste turns the clipboard text into key presses (`paste_keys`:
line breaks become Enter, other control characters are dropped) for `kbd_queue` — "copied from the clipboard character-by-character into the input area" (GG24-3731).
Alt+F4 / F5 / F7 / F8 / F9 / F10 run the menu's commands.

**Mouse.**
The renderer feeds pointer motion and buttons over the view to MOUCALLS (`VioWindow::pointer_event`, cells through `VioLayout::cell_at` with the view origin), not while the window uses the mouse itself (an open menu, Mark mode, a scroll-bar or frame drag).
See "MOUCALLS" below.

**MOUCALLS** (`loader/moucalls.rs`).
`MouManager` (`SharedState::mou_mgr`, `mou_cond`) holds one mouse handle, a queue of 64 `MOUEVENTINFO`s (oldest dropped when full), the event mask, scale factors, device status, pointer position and shape.
The GUI thread reports motion and buttons in text cells (`mouse_moved` / `mouse_button`; a move with a button change becomes a motion event and then a button event); `MouReadEventQue` with `MOU_WAIT` waits on `mou_cond` and ends with `ERROR_MOUSE_NO_DEVICE` when the program exits.
Calls are 32-bit `_Pascal` like KBDCALLS (callee pops). Unverified choices are listed in the TODO list.

**Scripted sessions** are the PM renderer's (`WARPINE_GUI_SCRIPT`): keys and text go to the active VIO frame, `dump PATH` writes the desktop.
No terminal is needed: `SDL_VIDEODRIVER=dummy WARPINE_VIO=window WARPINE_GUI_SCRIPT=s.script target/debug/warpine CMD.EXE`.

### TTY output and ANSI escape sequences

`VioManager::write_tty` is OS/2's `VioWrtTTY`:
CR, LF, BS, BEL and TAB (to the next multiple of 8), wrapping and scrolling of the buffer, text in "the current attribute defined by ANSI or the default value of 7".
While `ansi_mode` is on (the default, as on OS/2; `VioSetAnsi`), bytes go through `ansi::AnsiParser`, whose state lives in `VioManager` so a sequence split across writes works; parameters and sequence length are bounded.
Supported:
cursor position and movement (clamped), save / restore, `ESC[2J`, `ESC[K`, SGR (bold, blink, reverse, concealed, colours 30–37 / 40–47 in CGA order, kept in `Rendition`) and wrap mode `ESC[=7h` / `ESC[=7l`; other sequences are swallowed.
`DosWrite` to the console (`Loader::write_handle`) uses `write_tty` in a window, and otherwise passes the bytes to the host's stream while `track_tty` keeps the VIO buffer and cursor in step.

### Keyboard input

**End of standard input.**
On streams a waiting `KbdCharIn` / `KbdStringIn` that finds its end (`HostInput::EndOfInput`) ends the process with `EXIT_CODE_KBD_END_OF_INPUT` (0) through `request_process_exit`; `KbdStringIn` first returns a partly read line, and `IO_NOWAIT` still returns "no character" at once.
The KBD reference lists no end-of-input error, so this is Warpine's choice.

#### In the window

The window's key events are mapped to OS/2 key codes and pushed into `SharedState::kbd_queue` (a `Mutex<VecDeque<KbdKeyInfo>>`); `kbd_cond` (a `Condvar`) is signalled so waiting threads wake up immediately.

```rust
pub struct KbdKeyInfo {
    pub ch:    u8,    // ASCII char code (0x00 for pure extended/navigation keys)
    pub scan:  u8,    // IBM PC Set-1 scan code
    pub state: u16,   // shift/ctrl/alt modifier bits
}
```

`KbdCharIn` (ordinal 4) dequeues from `kbd_queue`, blocking on `kbd_cond` with a 50 ms timeout so it can check `exit_requested`. `IO_NOWAIT` (`wait == 1`) returns immediately if the queue is empty.

`use_sdl_text: AtomicBool` in `SharedState` tells all subsystems (DosWrite, DosRead, KbdCharIn) that the program has a window.

#### On streams

`VioManager::read_key` gives the next byte of standard input as a character key (`key_codes::char_key`), or a key record of a parent's window (`key_relay.rs`).
It waits `STDIN_KEY_WAIT_MS` for one, so an open pipe with nothing in it is no key yet, not the end.
At a terminal, which stays in the host's line mode, a line's LF is the Enter key's CR; `DosRead` gives CR LF (`typed_lines`).

### VioSetCurType / VioGetCurType

`VioSetCurType` (ordinal 32) reads a `VIOCURSORINFO` struct from guest memory:

| Offset | Field | Notes |
|---|---|---|
| +0 | `yStart` (u16) | First scan line (0 = top of cell) |
| +2 | `cEnd` (u16) | Last scan line (15 = bottom for 8×16 font) |
| +4 | `cx` (u16) | Cursor width (0 = full) |
| +6 | `attr` (u16) | 0 = normal/visible; 0xFFFF = hidden |

`VioGetCurType` (ordinal 33) writes the current `VioManager` state back to the guest struct. Together they support the read-modify-write pattern common in OS/2 shell startup.

### DosRead / DosWrite in the window

- **`DosWrite(fd=1)`** — routed through `VioManager::write_tty()` with attribute `0x07`. This keeps the screen buffer in sync so `VioGetCurPos` always returns the correct cursor column.
- **`DosRead(fd=0)` (cooked mode)** — reads from `kbd_queue`, echoes printable chars and CR+LF, translates Enter to CR+LF (`stdin_pending_lf` for the second byte).
  Backspace is only echoed and delivered if `stdin_cooked_chars > 0`; otherwise it is silently discarded to prevent erasing content written before the current input line (e.g.
  the shell prompt).

### Calling Conventions

VIO/KBD subsystem functions use **Pascal calling convention** (`_Far16 _Pascal` / `APIENTRY16`):
- Arguments pushed **left-to-right** (last argument at ESP+4)
- **Callee** cleans the stack (the loader adjusts ESP after return via `viocalls_arg_bytes()` / `kbdcalls_arg_bytes()`)

This is different from DOSCALLS which uses **_System** convention:
- Arguments pushed **right-to-left** (first argument at ESP+4)
- **Caller** cleans the stack

---

## NLS (National Language Support)

32-bit programs import the NLS calls from the **NLS** module (`DosQueryCp` and `DosSetProcessCp` are DOSCALLS 291 / 289). They use the **_System** calling convention, as DOSCALLS does.

### NLS ordinals

NLS imports are dispatched at `NLS_BASE` (7168) + ordinal, from the static registry.
The ordinals are those of the toolkit's `<bseord.h>` (`ORD_DOS32QUERYCTRYINFO` … `ORD_DOS32QUERYCOLLATE`) and Open Watcom's `os2386.lib` (see `doc/os2_ordinals.md`, NLS):

| Ordinal | Function | Notes |
|---|---|---|
| 1–4 | `DOS16CASEMAP` / `DOS16GETCOLLATE` / `DOS16GETCTRYINFO` / `DOS16GETDBCSEV` | 16-bit; not implemented |
| 5 | `DosQueryCtryInfo(cb, pcc, pci, pcbActual)` | COUNTRYINFO of the country asked for, or of the user's region and aspects, at most `min(cb, 44)` bytes |
| 6 | `DosQueryDBCSEnv(cb, pcc, pBuf)` | Lead-byte ranges of the codepage, `(0,0)`-terminated |
| 7 | `DosMapCase(cb, pcc, pch)` | Full case mapping: SBCS (CP437/850/852/866/1250–1258) and DBCS (CP932/936/949/950) |
| 8 | `DosQueryCollate(cb, pcc, pch, pcch)` | 256 sort weights (`codepage::collate_table`) |

- `Loader::nls_request(pcc)` gives the locale and the codepage that 5–8 are asked for:
  the user's and the process's where `COUNTRYCODE` has 0 (`Os2Locale::in_country` for a country); else `ERROR_NLS_NO_CTRY_CODE` or `ERROR_CODE_PAGE_NOT_FOUND`.
- A short buffer gets as much of the table as fits, in order ("as much information as possible is provided in the available space", CP Reference), and `ERROR_NLS_TABLE_TRUNCATED`.
  The reference does not say when that code is returned; Warpine's choice.
- IBM's collating tables (COUNTRY.SYS) are not published. Warpine weighs each byte as its uppercase form (`cp_map_case_upper`): letters sort without regard to case, everything else in byte order, DBCS lead bytes as themselves.

Until this table was checked against the toolkit, Warpine had the NLS ordinals wrong:
5 was a mix of `DosQueryCp` and `DosQueryCtryInfo` chosen by `cb`, 6 was `DosQueryCtryInfo` and 8 the DBCS query.
`DOSCALLS.373` was served as `DosQueryDBCSEnv` and `DOSCALLS.397` as `DosQueryCtryInfo`, but 373 is `DosQueryDOSProperty` and 397 is no DOSCALLS export.
`gen_api validate-doc` now checks NLS (and MOUCALLS) against `doc/os2_ordinals.md`, so this cannot drift again unnoticed.

### Watcom C runtime start-up

During start-up the Open Watcom C runtime calls **NLS 6, `DosQueryDBCSEnv`, with `cb=12`** (EDM2:
"A length value of 12 bytes is sufficient") to learn the lead bytes for its multibyte-character functions.
A program's own `DosQueryCtryInfo` goes to **NLS 5** with `cb=44`, the size of Watcom's COUNTRYINFO.

With the old table the start-up call got a COUNTRYINFO instead, whose first bytes (country, then codepage) were read as lead-byte ranges.
For every non-US country that hung the runtime before `main` (country 1 happened to be harmless), which is why `locale.rs` used to report country 1 / CP437 whatever the host locale.
A build with the old table hangs in `nls_test` for countries 7, 33, 49, 81, 82, 86 and 88; the current one runs `hello`, `alloc_test`, `nls_test`, `dbcs_test` and 4OS2 with all of them, in their own codepages and in 437.

### Starting locale and codepage

A language and a region are two choices (ADR-0233), in three modules:

- **`settings/locale_names.rs`** is pure (shared with fuzz targets by `#[path]`):
  `LocaleName` reads the names people write (`ja_JP.UTF-8`, `zh-Hant-TW`), `Region` the ISO 3166 and OS/2 country codes (`TERRITORIES`; the first of a shared code is the one the code alone means), `Aspect` names the six POSIX categories, and `Said` is what one source says about them, read from variables (`by_variables`) or from a text (`parse`, `Display`:
  what `WrpSetSessionLocale` and the desktop protocol carry).
- **`loader/locale_formats.rs`** has the formats, by locale: `TimeFormat`, `MoneyFormat` and `NumberFormat`, from the Unicode CLDR; its comments name where it departs from it.
- **`loader/locale.rs`**:
  `Os2Locale::from_host_and_config` keeps what the settings, CONFIG.SYS and the host said (`said`); what the session says replaces CONFIG.SYS's (`with_session`), and `resolve` takes each aspect from the first that knows it.
  `for_new_program` renews `LANG` and `LC_…` in an environment for `WinStartApp`.
  `country_info` builds the `COUNTRYINFO`, `environment` the `LANG` and `LC_…` of a new program, `han_region` the regional shapes of Han characters.

The code page follows `LC_CTYPE` (`usual_codepage`:
`ja` → 932, `zh_TW` → 950, `C` → 437), never the region; `WARPINE_CODEPAGE` and CONFIG.SYS's `CODEPAGE=` override it.
`Loader::new` starts `SharedState::active_codepage`, the VIO screen's codepage and the PM CJK face preference from it, as `DosSetProcessCp` does later; `Loader::new_mock` pins the United States and 437, so unit tests do not depend on the host.
The integration tests and the screenshot helper pin `WARPINE_COUNTRY=1 WARPINE_CODEPAGE=437 WARPINE_LANGUAGE=en_US` (`PINNED_ENV`); a test whose program changes the session's locale takes `NO_PINNED_LOCALE` too, as the settings win.
System Setup has its own list of regions (`apps/config/config.c`); a unit test in `locale_names.rs` keeps the two alike.
The country codes (dialling codes, 88 for Taiwan, 42 for the Czech Republic and Slovakia) are not checked against an IBM source.

**The user's languages** (ADR-0236) are a list.
`Said::list` holds what follows the message language, `Said::languages()` is the whole; `locale_names.rs` also has the matching:
`translations_for(wanted, own)` for the folders worth reading, `offered_for` for `WrpQueryLanguages`. Both stop where the program's own texts serve the user.
`Loader::new` folds a program's environment into its locale (`Os2Locale::of_program`), which is how one program gets another language, and its code page with it.
Tests that clear the locale variables clear `LANGUAGE` too.

### Translated programs (ADR-0236)

The manual's *Programs in the user's languages* says what a translator does. The parts:

- **`loader/res_file.rs`** parses a `.res` file; `lx-link` includes it by `#[path]`.
- **`loader/translate.rs`** is pure.
  `texts` makes a bundle of strings of the program's own and the translations, best first; `chosen` says which translation of a menu, a dialog or an accelerator table stands for the program's.
  Both give `None` when the program's own is right. `Codec` converts between code pages, and says when a text cannot be written.
- **`loader/translations.rs`** finds and reads the files.
  `Loader::load_translations` runs for each module as its resources are registered, `retranslate` after `DosSetProcessCp`.
  Menus come first, so that a table goes with its menu. `Translations::message` answers `DosGetMessage`.
- **`loader/module_table.rs`'s `ResourceManager`** gives a translated resource before the module's own (`find`).
  A module keeps its built blocks, one for each code page it was asked in, until it is unloaded, since a program may hold pointers into them.
- **The fuzz target `translate`** reads a `.res` file and merges it with a program's resource; the result must parse again.

**Writing a program in several languages:** `samples/c_lang_test` is the pattern.
Write its texts in English into the `.rc` and the message source, and one script a language with the same ids beside them; the Makefile puts the results into `LANG`.
Link a WE program with `--utf8`, as every new one should be: only then can it show Chinese, Japanese and German at once.
For texts in the code, pass the languages you have to `WrpQueryLanguages`.

### Warpine's own texts (ADR-0237)

The English text is the key; `texts/<locale>/<module>.po` has the translations, read by `src/po.rs` (a part of gettext's format; fuzz target `po`).

| Module | Its English texts | How the code shows one |
|---|---|---|
| `warpine` | `src/texts.rs` | a named constant, in the languages of the program or of the session |
| `textedit`, `config`, `wpshell` | the `.rc` script, and `texts.def` for the C code (`apps/common/texts.h`) | `T( NAME )` |
| `wpscls` | `sdk/wps/wptexts.def`, in `wpscls.rc` | `TR( "~Open" )`, by the English text (`wptexts.c`); without resources it gives the English back |

- **Building:**
  `$(eval $(call OS2_TRANSLATE,x.rc,NAME,PO_DIR,MODULE))` in a Makefile (`sdk/os2.mk`) makes `LANG/<locale>/NAME.RES` for each PO file with `os2rc --po`; `$(OS2_TRANSLATIONS)` are the files, `translations` the target.
  `make install` copies `LANG` beside the program.
- **An object's title** is shown through `wrp_wps_shown_title` (`wpdesk.c`), never `_wpQueryTitle`, which is the name on the disk.
- **Tests** (`src/texts.rs`):
  a text without a translation, a translation nothing uses, a lost mnemonic, value or key, a text the language's code page cannot write, a text too wide for its control or page, and an English text in the C code that is in no list.
- **A new language** is a folder with the five files, a line for `warpine.po` in `src/texts.rs`, and its name in the lists of locales of the tests there.

### Locales and characters (LIBUNI, ADR-0234, 0235)

What the calls answer is in `src/uls/`, which knows no guest; `loader/libuni.rs`, `loader/libuni/locales.rs` and `loader/libuni/formats.rs` make calls of it.

- **`uls/chars.rs`:** `CHAR_TYPES`, one table of `UNICTYPE`s worked out from Unicode's properties (ICU4X) at the first call.
  Everything asked about a character reads it: `Attribute` (a name, a list of names or `UniQueryAttr`'s number) and `Kind` (`UniQueryStringType`'s).
- **`uls/transform.rs`:** `Casing`, with or without Turkish's rules, and `Transform`, whose `apply` stops at a whole character where the room ends.
- **`uls/locale.rs`:** `Locale`, a `LocaleName` for each `Aspect`; its names, tokens, `item`s and `conventions`. Formats come from `locale_formats.rs`, words from `uls/texts.rs`.
- **`uls/dates.rs`, `uls/numbers.rs`, `uls/sorting.rs`:** dates written and read, numbers and money, and ICU4X's collator.
  What writes a text takes the room there is, and stops when it is used up: a program chooses the format, and with it the length.
- **`uls/texts.rs`** is written by `cargo run --bin gen_locales -- write` from the Unicode CLDR (`./vendor/setup_cldr.sh` fetches it).
  It has a row for each of `locale_names::LANGUAGES`, and one for each territory that writes something otherwise.
  A new language is a line there, a new territory one in `TERRITORIES`; then run the generator.
- **The calls:** one handler for both widths.
  It gets 64-bit words, takes a pointer or a `size_t` at the program's width (`uni_pointer`, `uni_put_word`), and knows a call by its name.
  A new call is a row of `api_registry.rs`, a line of `os2api.def`, an arm in `uni_call` and a declaration in `os2/unidef.h`. It needs no place in the WE tables.
- **`UniStrfmon`'s doubles:** `uni_call` gets a function that gives the one at a place, read when the format asks for it:
  from the stack of a 32-bit program (`api_dispatch.rs`), from a WE program's registers and then its stack (`we_exec.rs`).
- **`<locale.h>`** (`sdk/libc/locale.c`): `setlocale` keeps one locale object of six names and one converter for the code page, and fills in `struct libc_locale`.
  `__libc_locale` (in `string.c`) points to it, and is NULL in the C locale; `strftime`, `strcoll`, `strxfrm`, and `printf`, `scanf` and `strtod` for their decimal sign look at nothing else, so that a program without `setlocale` does not import LIBUNI.
  Each DLL with the C library in it has a locale of its own.
- **Objects** are handles past the pool's end (`LibUni::objects`, at most 65,536). Blocks a program was given are in `LibUni::given`; only those are freed.

### PM codepages

PM text follows the codepage of the **message queue**, not the process codepage, as in PM:
`WinSetCp` (`PM_MsgQueue::codepage`, initialised from the process codepage by `WinCreateMsgQueue`) decides how the text of that queue's windows is converted.
`Loader::window_codepage(hwnd)` gives the codepage of a window's queue (window text in `WinSetWindowText` / `WinQueryWindowText` / `WinSetDlgItemText` / `WinQueryDlgItemText`, list-box items,
characters typed into a control — both when the renderer encodes `TextInput` and when the control decodes `WM_CHAR`),
`Loader::thread_codepage(vcpu_id)` that of the calling thread's queue where no window exists yet (titles in `WinCreateStdWindow` / `WinCreateWindow`, `WinMessageBox`, `CF_TEXT` clipboard data, dialog templates with codepage 0);
both fall back to the process codepage.
A presentation space has its own codepage (`PresentationSpace::codepage`, `GpiSetCp` / `GpiQueryCp`):
its window queue's when created, the creating thread's queue's for a memory PS; GPI text, face names and the CJK face choice use it (`Loader::ps_codepage`).
Built-in control text is drawn in the CJK face of its window's queue codepage (`Painter::new` sets `Painter::cjk`, carried by `DrawOp::Text { cjk }`), and title-bar and menu text in that of the frame's queue (`ChromeCache::set_cjk`, which re-renders the chrome when it changes); a window whose queue is set to CP949 shows Hangul and hanja in the Korean face whatever the process codepage.
Caret positions and word wrap in entry fields and MLEs are still measured with the process codepage's face (`pm_controls::system_width`, a plain `fn` pointer); CJK ideographs are one em wide in every regional face, so this matters only for characters whose width differs between faces.
Menu templates with codepage 0 and VIO text still use the process codepage.

`WinQueryCpList` reports the queue codepages (`stubs::pm_codepages()`):
the process codepages plus **1004**, IBM's "Windows Extended" codepage, which only a queue can use — `DosSetProcessCp(1004)` fails.
CP1004 is Windows-1252 with spacing diacritics in seven C0 positions (0x04 ˉ, 0x05 ˘, 0x06 ˙, 0x08 ˚, 0x0A ˝, 0x0B ˛, 0x0C ˇ; `codepage::CP1004`), from the code-page 1004 table in Wikipedia's "Windows-1252" article; whether 1004 lacks 1252's ƒ (0x83), as another listing claims, is unverified.

### DosQueryCtryInfo Bounded Writes

`dos_query_ctry_info()` writes only `min(cb, 44)` bytes to respect the caller's buffer size; writing more would corrupt a caller's stack frame. The bytes are `Os2Locale::country_info(cp)`.

---

## Structured Exception Handling (SEH)

OS/2 uses a per-thread exception handler chain (analogous to Win32 SEH) rooted at `TIB+0x00` (`tib_pexchain`). Each handler is an EXCEPTIONREGISTRATIONRECORD linked-list node; the chain terminates at `XCPT_CHAIN_END` (0xFFFFFFFF).

### Handler Chain Maintenance

`DosSetExceptionHandler` (ordinal 354) and `DosUnsetExceptionHandler` (355) are implemented in `stubs.rs`:

- `dos_set_exception_handler(vcpu_id, preg_rec)` — writes `preg_rec->prev = TIB[TIB_EXCHAIN_OFFSET]`, then `TIB[TIB_EXCHAIN_OFFSET] = preg_rec`
- `dos_unset_exception_handler(vcpu_id, preg_rec)` — writes `TIB[TIB_EXCHAIN_OFFSET] = preg_rec->prev`

The TIB is the calling thread's own: `Loader::exception_chain_addr(vcpu_id)` looks it up in the thread table (`ThreadTable::tib_of`:
`TIB_BASE` for thread 1, the TIB `DosCreateThread` allocated for the others — the one the thread's FS selector points at).
`DosRaiseException`, `DosUnwindException` and hardware exceptions use the same lookup, so an exception reaches only the handlers of the thread it happened on.
A record outside guest memory fails with `ERROR_INVALID_PARAMETER` instead of panicking. `TIB_EXCHAIN_OFFSET` is 0x00 (the first dword of the TIB).
`setup_guest()` in `vcpu.rs` initialises thread 1's to `XCPT_CHAIN_END` before the first vCPU run, `DosCreateThread` each new thread's.
When a handler continues after `DosRaiseException` (`XCPT_CONTINUE_EXECUTION`), the context restored is the caller's at the call — its EBX / ESI / EDI / EBP and flags — with EAX = `NO_ERROR`.
Sample `xcpt_thread_test`.

### Signal exceptions (`signals.rs`, `host_signal.rs`)

- **Process flags between processes** (2026-12-11):
  `DosFlagProcess` to another process (`far16_signal.rs`, `Loader::flag_process`) finds it as `DosSendSignalException` does and raises the flag through `ProcessHandle::flag`:
  `host_signal.rs`'s flag signal (`SIGRTMIN + 7`) sent with `pidfd_send_signal` and a `siginfo_t` of code `SI_QUEUE` whose value is the flag and its argument (`QueuedInfo`, x86-64 Linux's layout, its size asserted).
  The receiver's `SA_SIGINFO` handler (`on_flag`) keeps the argument per flag (`FLAG_ARGS`) and wakes the listener, which hands `HostRequest::Flag` to `signals.rs`, which drops it:
  a 32-bit program ignores a flag (ADR-0220). Tests: `a_flag_and_its_argument_travel_as_the_signal_s_value`, `far16_test`.

`XCPT_SIGNAL` goes only to thread 1, through its exception chain (Control Program Guide, "Signal Exceptions"). `Threads::signals` (`SignalState`: focus count, pending and held signal bits) + `signal_pending` fast flag.

- `DosSetSignalExceptionFocus(flag, pulTimes)` (378) counts `SIG_SETFOCUS` up (`ERROR_NESTING_TOO_DEEP` above `MAX_SIGNAL_FOCUS` 65535) and `SIG_UNSETFOCUS` down (`ERROR_ALREADY_RESET` at 0) and writes the count; a bad `pulTimes` changes nothing.
- `DosSendSignalException(pid, signal)` (379):
  only `XCPT_SIGNAL_INTR` / `XCPT_SIGNAL_BREAK` (else `ERROR_INVALID_SIGNAL_NUMBER`); the own process id (`SharedState::process_id`) posts it here (`post_signal`);
  a running child (`ProcessManager::children`, `try_wait`) gets a host real-time signal (INTR = `SIGRTMIN + 3`, BREAK = `SIGRTMIN + 4`) through a pidfd (`ProcessHandle::open`, taken under the `process_mgr` lock once `try_wait` shows the child unreaped, used after the lock is released), so a process that reused the pid is never signalled;
  without pidfds (Linux before 5.3) it is sent at once, under the lock; anything else is `ERROR_INVALID_PROCID`.
  Every LX process listens for these (`listen_for_signals` in `setup_guest`:
  the handler stores a bit in an atomic and writes a byte to a socket pair, both async-signal-safe; an `os2-signals` thread reads it and calls `post_signal`).
- `post_signal` keeps one pending signal per type and kicks thread 1. At the top of its vCPU loop thread 1 asks `signal_action`:
  it takes the next signal that is not held (and holds it), unless thread 1 has no room for the 20-byte handler frame below its stack pointer or runs the exit list.
  INTR / BREAK with focus 0 end the process (`SignalAction::EndProcess`:
  exit list with `TC_KILLPROCESS`, exit code `SIGNAL_EXIT_CODE` 1); otherwise `chain_dispatch` (`seh.rs`) calls the first handler with an `EXCEPTIONREPORTRECORD` (`XCPT_SIGNAL`, `ExceptionInfo[0]` = signal) and a `CONTEXTRECORD` of the interrupted state, so `XCPT_CONTINUE_EXECUTION` resumes exactly there.
  No handler, or every handler continuing the search, ends the process the same way (`termination_code`).
- A held signal is released by `DosAcknowledgeSignalException` (418; `ERROR_INVALID_SIGNAL_NUMBER` for other than 1 / 3 / 4) or by a handler returning `XCPT_CONTINUE_EXECUTION` for it (`signal_continued`); then a pending one of that type is delivered.
  With thread 1 ended, a signal whose default action applies ends the process at once.
- **Host requests** (`host_signal::HostRequest`): INTR `SIGRTMIN + 3`, BREAK `+4`, KILLPROC `+5`, "kill tree" `+6`.
  The host's `SIGINT` arrives as INTR, `SIGQUIT` (Ctrl+\ at a terminal, ADR-0093) as BREAK, and `SIGTERM` as KILLPROC.
  `keyboard_byte_signal` maps the byte 0x03 read from standard input to INTR and 0x1C to BREAK.
  The listener posts INTR / BREAK (`post_signal`); KILLPROC goes to `end_session`; a kill-tree request first does `DosKillProcess(DKP_PROCESSTREE)` on every child (`kill_children`), then `end_session`.
- **`DosKillProcess(action, pid)`** (235, `signals.rs`):
  `ERROR_INVALID_DATA` for an action other than `DKP_PROCESSTREE` 0 / `DKP_PROCESS` 1; the own `PROCESS_ID` posts KILLPROC (and kills the children first for a tree); a child that has ended but was not waited for is `ERROR_ZOMBIE_PROCESS`.
  Another program of the session is found by its session record (`other_process`, `queue_remote::may_touch` for packages), for a tree `ERROR_NOT_DESCENDANT`.
  `ProcessHandle` waits until a process just started takes the signal (`takes_signal`, `START_GRACE`).
  A running child gets the request through a pidfd (`host_signal::ProcessHandle`:
  `pidfd_open` while the child is known to be unreaped, `pidfd_send_signal`), so neither it nor the later `SIGKILL` can reach a process that reused the pid; the call returns at once.
  `KillTable` (`SharedState::kills`) records the killed child; an `os2-kill-watch` thread (one per child) polls the pidfd and sends `SIGKILL` if the child is still there after `KILL_GRACE + KILL_GRACE_PARENT_MARGIN` (5 + 2 s).
  A child reports its termination code with its exit code (`exit_report.rs`); for one that reported none, `child_result` takes it from the host status.
  Without pidfd (Linux before 5.3) the child is killed at once.
- **Ending from outside** (`end_session`): a closed desktop / VIO window, Ctrl+Esc, `SIGTERM`, KILLPROC from a parent.
  `KillTable::begin_ending` — the first request posts KILLPROC (no focus needed; `SignalAction::Dispatch`, default action → exit list with `TC_KILLPROCESS`, exit code 1) and starts `exit_after(KILL_GRACE)` (an `os2-kill-grace` thread that calls `request_exit(1)` if the process has not ended by then); a second request ends at once.
  `run_pm_loop` calls it when `poll_events` returns false and goes on until `exit_requested`. The built-in `CMD.EXE` has no guest thread 1 to signal:
  it looks at `signals::asked_to_end` (`CmdShell::ending`) at its prompt and before each command, and passes the request to the program it waits for.
- **Terminations** (`request_termination(shared, rc, tc)`):
  the process is to end as `DosExit(EXIT_PROCESS, rc)` would, from a thread other than thread 1 or from the host side:
  `SignalState::terminate` + kick; `signal_action` returns `SignalAction::Terminate` first (no stack room needed; from 16-bit code too) and the vCPU loop runs `begin_exit_list(rc, tc)`.
  Without thread 1 it is `request_exit(rc)`.
  Used by the end of piped keyboard input (`TC_EXIT`, `kbd_end_of_input`) and by faults no handler sees (`vcpu.rs` `end_by_fault`:
  a triple fault or an unhandled VM exit is `TC_TRAP`, a `KVM_RUN` error `TC_HARDERROR`; on another thread thread 1 runs the list while the faulting thread waits; on thread 1 its starting segment state is put back first, and not at all after a `KVM_RUN` error).
- **Signal focus across the screen group** (ADR-0093): `DosSetSignalExceptionFocus` records the process in the session table `sigfocus` (`signals.rs`:
  lines `<group> <package> <host pid> <start time>`, `-` outside packages, `parse_focus_table` / `format_focus_table`, at most `MAX_FOCUS_ENTRIES`) while its count is above 0, keyed by `FocusKey { group, package }` — its host process group (`getpgrp`) and its package —, so a package's processes hold a focus apart from the unconfined program sharing their process group.
  `focus_change(setting, count)`:
  a set records the caller as holder, only the unset that brings the count to 0 lets go, other unsets change nothing (another process's entry stays).
  `group_key` gives no screen group to a detached process (`WARPINE_DETACHED`, `signals::DETACHED_ENV`, set for `EXEC_BACKGROUND` and inherited), which never takes the focus; `screen_group` takes the key once per process (`OnceLock`), so a job moved between its terminal's foreground and background (`warpine cmd.exe &`) keeps the focus it recorded.
  The terminal's foreground (`tcgetpgrp` on a standard handle, `in_background`) is looked at only by `terminal_signal`:
  a `SIGINT` / `SIGQUIT` reaching a process in the background was not the terminal's, and the process takes it itself.
  `record_signal_focus` leaves a table it cannot read as it is. Without a terminal the key stays the process group.
  `WinStartApp`'s children share the starter's group.
  The terminal's `SIGINT` / `SIGQUIT` arrive as `HostRequest::Terminal` (`host_signal.rs`), apart from the real-time signals of `DosSendSignalException`; `terminal_signal` drops one when `signal_focus_elsewhere` names a live holder (`SessionTables::is_alive`:
  the same start time, so a reused pid is no holder), and `keyboard_signal` sends a typed Ctrl+C to it (`send_to_identity`).
- **Keyboard**:
  `kbd_key_down` (the VIO window) turns Ctrl+C into INTR and Ctrl+Break (Ctrl+Pause, or a Break / Cancel key) into BREAK (`key_signal`) instead of queueing them; `KbdCharIn` / `KbdStringIn` on streams turn byte 0x03 into INTR (`keyboard_signal`); `DosRead` takes standard input as data, and at a terminal the host sends the signal itself.
  The KBD binary mode is not implemented, so Ctrl+C is always a signal.
- Must-complete sections (ADR-0058):
  `Threads::must_complete_step` keeps a nesting count per thread (`must_complete_by`) and thread 1's in the atomic `must_complete`, which `signal_action` and `interrupt::call_interrupted` check first; `end_thread` forgets the thread's count.
  More interruptible calls:
  `socket calls wait in slices (`sock_io.rs`); `mmpm::wait_or_stop` for `DosBeep` and `MCI_WAIT`;
  `CmdShell::wait_child` (`try_wait` every `CHILD_POLL`, `SIGTERM`, `KILL_GRACE`) through `interrupt::call_interrupted`, for code that has only `SharedState`; 16-bit calls are bracketed by `begin_call` / `end_call` in `vcpu_loop`.
- Not done:
  `ERROR_INVALID_PROCID` for PM programs, signals in the modal dialog loop, Ctrl+Break on a terminal (no such key; `SIGQUIT` keeps its default), session-wide focus (each Warpine process gets the keys of its own window or terminal).
  Samples `thread_control_test`, `kill_test`.

### Interrupting blocking calls (`interrupt.rs`)

A signal or termination for thread 1 and `DosKillThread` for any thread interrupt a call the thread is blocked in.
`vcpu_loop` brackets every 32-bit API dispatch with `interrupt::begin_call(tid, signals_ok)` / `end_call()` (thread-local `CallState`; `signals_ok` = thread 1 can take a handler call now, `can_take_signal`).
`Loader::interrupted()` is true in such a call when the thread was killed, or — thread 1, `signal_pending`, no exit list — a termination waits or (`signals_ok`) a signal is deliverable:
the same conditions `signal_action` uses, so an interrupted call never spins.
Waits look at it where they already poll the process end (at least every 100 ms; `wake_thread_1` also wakes the keyboard / mouse / thread-end condition variables at once):

- `ERROR_INTERRUPT` (calls whose reference lists it):
  `DosSleep`, `DosWaitEventSem` / `DosRequestMutexSem` (`wait_sem`), `DosWaitMuxWaitSem`, `DosWaitThread` (`Threads::wait_for` now calls its stop test without the table locked), `DosWaitChild` (both actions; a `DCWA_PROCESS` wait keeps the child in the table and polls it, so `DosKillProcess` reaches it meanwhile), `DosConnectNPipe`, `DosWaitNPipe`.
  The signal is delivered as the call returns; a handler that continues sees the error.
- Made again (`interrupt_restart` / `stop_or_restart`):
  the call gives up, `end_call` reports it and `vcpu_loop` drops the result and `continue`s with the guest still at the API thunk and the call's stack, so the signal is delivered "at" the call and a continuing handler makes it again.
  Only for calls that changed nothing before blocking:
  `KbdCharIn`, `KbdStringIn` with nothing typed yet (a partly typed line is returned), `DosRead` of the console (SDL queue and terminal), of an anonymous pipe (`wait_host_readable` polls before the read) and of a named pipe, `DosReadQueue`, `MouReadEventQue`, `WinGetMsg` / `WinPeekMsg` waiting (`next_message`).
- Anonymous-pipe writes and the console's output to a host pipe (ADR-0035), in `Loader::write_fd_steps`:
  each chunk of at most `PIPE_BUF` bytes waits for room with `poll(POLLOUT)` in steps of 100 ms; nothing written yet, the call is made again;
  after some bytes an anonymous pipe's write returns short with what went, the console's goes on unless the process ends or its thread is killed (`interrupt::call_killed`, `killed_or_ending`;
  its bytes are converted to UTF-8, so a count of the program's bytes could not be given).
  Each chunk to a FIFO or socket is written with `pwritev2(…, RWF_NOWAIT)` (`doscalls::write_nowait`;
  `nowait_suits` looks at the descriptor once with `fstat`, and terminals, regular files, where XFS and btrfs answer `EAGAIN` for a write that would wait on its pages, and descriptors of unknown type get plain writes), so room another writer of the same pipe took after `poll` gives `EAGAIN` and the loop waits again instead of blocking;
  where the host refuses (`EOPNOTSUPP`:
  terminals, kernels without `FMODE_NOWAIT` on pipes) a plain `write` stands in (`write_plain`).
- FIFOs and character devices on a drive (ADR-0035):
  `HostDirBackend::open` opens a FIFO `O_NONBLOCK` (`is_fifo`, its node beneath the root) and gives `ERROR_PIPE_NOT_CONNECTED` for a write-only open without a reader, which `dos_open` tries again every 100 ms until `stop_or_restart`;
  an open file that is a FIFO or a device is a stream (`OpenFileState::stream`, `VfsBackend::stream_file`, `IoTarget::stream_file`), read by `Loader::read_stream` (`wait_host_readable`, then a read, again on `EAGAIN`) and written by `write_fd_steps`.
  `a_fifo_on_a_drive_waits_in_steps_a_signal_ends`, and `file_thread_test`'s killed waits.
- Named-pipe writes (ADR-0093), in `npipe::Conn::send_frame_or_interrupt`:
  - **Nothing written yet:** the write is made again, as above.
  - **Cut in the middle of a frame:**
    the frame's rest goes into the connection's tail (`tx: Mutex<Vec<u8>>`, the send lock), and the call returns with the frame counted as written.
    `flush_tail_in_background` starts one `os2-npipe-tail` thread per connection, which sends the tail while draining what the peer sends.
    Every write sends the tail before its own frame, so frames stay whole and in order.
  - **Byte streams:** a write stops after the cut chunk.
  - **`NP_NOWAIT`:** `send_all_or_nothing` sends a message, or a chunk of bytes, whole or not; what the socket has no room for once it took a part becomes the tail.
  - **`DosDisConnectNPipe`** (`Conn::disconnect`): a blocked writer sees `ending` and gives the send lock back.
    When not even the disconnect's frame fits, the connection ends within a frame, which the client takes for a disconnect (`Rx::cut_off`).
  - **`DosTransactNPipe` / `DosCallNPipe`:** once the message is out, the wait for the reply stops with `ERROR_INTERRUPT`.
- The modal dialog loop (ADR-0093). `setup_dlg_dispatch` checks `Loader::signal_waits_for(owner)` between messages; a held signal does not count.
  If a signal waits, `leave_dlg_loop_for_signal` pushes a `DlgRunLoop` frame and sets the guest at `CALLBACK_RET_TRAP` on the message-call stack.
  The vCPU loop's `signal_action` then dispatches the signal there; a continuing handler resumes at the trap, which pops the frame back into the loop.
- Still not interrupted:
  a synchronous `DosExecPgm` (it relays the child's output, and gives it the window's keys, `key_relay.rs`, until the child ends; the built-in CMD.EXE is such a child too), `WinSendMsg` to another thread, critical-section waits (a signal waits for the section to end), host file I/O, socket calls (`tcpip.rs`), MMPM/2 waits.

### Hardware Exception Dispatch Path

When the guest triggers an IDT fault (vectors 0–31) that is not the Far16 thunk bypass:

1. `vcpu.rs` builds a `FaultContext` from the current KVM registers. Pre-fault ESP is `frame_base + 20` (5 dwords pushed by the IDT stub: `[vector][error_code][EIP][CS][EFLAGS]`).
2. `try_hw_exception_dispatch()` in `seh.rs` reads `TIB[TIB_EXCHAIN_OFFSET]`.
   If the chain is `XCPT_CHAIN_END`, returns `None` → falls through to the crash dump and, with a PM desktop, the crash box (`crash_box.rs`, ADR-0151:
   a message box run by the trapping thread on a queue of its own before the process ends).
3. Otherwise allocates guest memory for an EXCEPTIONREPORTRECORD (0x38 bytes) and CONTEXTRECORD (0xB0 bytes), writes them via `write_exception_report()` / `write_context_record()`, and returns `ApiResult::ExceptionDispatch`.
4. Back in the VMEXIT loop, `setup_exception_dispatch()` pushes a `CallbackFrame { FrameKind::ExceptionHandler { saved, next_handler, exc_report, ctx_record, guest_allocs } }` and sets up the guest stack for the handler call:

```
[CALLBACK_RET_TRAP]   ← guest EIP (handler will RETF here)
[exc_report ptr]
[reg_rec ptr]
[ctx_record ptr]
[0]                   ← pDispCtx (unused)
```

Handler calling convention is cdecl (caller-cleanup, 4 args).

### CALLBACK_RET_TRAP — ExceptionHandler Frame

When the handler returns via `CALLBACK_RET_TRAP`:

- **`XCPT_CONTINUE_EXECUTION` (0xFFFFFFFF):** calls `read_context_record(ctx_record)` to restore all GP registers and segment selectors to the saved state, then frees `guest_allocs` and resumes execution at `saved.eip`.
- **`XCPT_CONTINUE_SEARCH` (0), or any other value:** reads `reg_rec->prev` (next handler in chain).
  If not `XCPT_CHAIN_END`, calls `setup_exception_dispatch()` again with the next handler address.
  If the chain is exhausted, `report_passed_on` (`crash_box.rs`, ADR-0151) writes the crash report with the context record's registers and, with a PM desktop, shows the crash box; then the process ends.
  A signal (`XCPT_SIGNAL`) ends it without either.

### DosRaiseException (ordinal 356)

`dos_raise_exception(vcpu, p_exc_report)` in `seh.rs` writes the caller's return address into the record's `ExceptionAddress` (ADR-0110), walks the TIB chain, and returns `ApiResult::ExceptionDispatch`.
The VMEXIT loop's `ApiResult::ExceptionDispatch` arm adjusts `saved.eip`/`saved.esp` to point back to the `DosRaiseException` API caller, so `XCPT_CONTINUE_EXECUTION` effectively returns `NO_ERROR` to the API caller.

Exception handlers are called with the return address `XCPT_RET_TRAP` (0x010003FD), which the trap branch of the VMEXIT loop takes like `CALLBACK_RET_TRAP`; the SDK's unwinder recognises it (below).

### DosUnwindException (ordinal 357, ADR-0110)

- `dos_unwind_exception(phandler, pTargetIP, pERepRec)` checks the target (`UNWIND_ALL` → `XCPT_CHAIN_END`; a record not on the chain → `ERROR_INVALID_PARAMETER`, `chain_holds`), adds `EH_UNWINDING` to the given report or allocates one (`XCPT_UNWIND`), allocates the CONTEXTRECORD, and returns `ApiResult::Unwind(Box<seh::Unwind>)`.
- The VMEXIT arm fills in the caller's state (`unwind.resume`:
  EIP = `pTargetIP` or the return address, ESP after the return, the caller's other registers, EAX = `NO_ERROR`), writes it to the context record (EIP = the return address), and calls `drive_unwind`.
- `drive_unwind` asks `unwind_step` for the next handler:
  it unlinks the record whose handler just returned (if still the head), skips records without a handler, and stops at the target or the chain end.
  A handler is called at `resume.esp − 20` with `XCPT_RET_TRAP` and the four arguments under `FrameKind::UnwindHandler`; when none is left the records are freed and the registers set from `resume`.
- **Calls left by `longjmp`** (ADR-0110, `callback_leave.rs`):
  before every API call `let_go_of_left` ends the calls into the program whose frames begin (`call_cfa`) at or below the stack pointer, and at every return `let_go_above_return` those above the one that returns.
  Both look only at the stack the TIB names, so coroutines are left alone; what a call held is let go by `let_go`, as for a C++ exception.

### Low memory and FS (ADR-0110)

- **The low 64 KB:**
  the process table for the first 4 MB (shared by every thread, ADR-0114) has its entries below `LOW_GUARD` (64 KB) not present, so NULL pointers trap.
  A page fault's report carries `[XCPT_READ_ACCESS / XCPT_WRITE_ACCESS from the error code's write bit, CR2]`.
- **FS:**
  `FS_WINDOW` (the page after the system area) is mapped by each thread's TLM table to its own TIB's page (`paging_block(base, tib)`), and GDT entry 3 (selector `0x18`) has it as its base with a 4 KB limit.
  A paged thread's FS base is the window, so a program that reloads FS (Open Watcom's `longjmp`) keeps its TIB.
- **Page states (ADR-0114, `vmem.rs`; the states themselves, `PageMap`, in `page_map.rs`):**
  the allocator's region is mapped through `ALLOC_CHUNKS` (60) process tables in their own supervisor-only large page (`PROCESS_TABLES` at `0x01200000`, after the program area's 8 and before the shared arena's 16 and the 1–4 GB's three directories;
  written once by `ensure_process_tables`, present and writable), which every thread's directory uses for those chunks; the paging arena holds only blocks (`PAGING_BLOCKS_BASE`, ADR-0131).
  `PageMap` keeps each `DosAllocMem` region's page states (`PAG_*` bits and the allocation's access for `PAG_DEFAULT`); `allocate`, `set` (DosSetMem's rules and errors), `query`, `free` and `fault` are pure and return the entries to rewrite (`process_pte` / `process_pte_at`).
  The `Loader` side (`dos_alloc_mem`, `dos_set_mem`, `dos_query_mem`, `free_page_states` from `dos_free_mem`) writes the entries, zeroes newly committed pages, and calls `flush_tlbs` when a page loses access, a TLB shootdown (`SharedState::shoot_down_tlbs`, `TlbSync`, ADR-0114):
  the epoch counts up, every vCPU is kicked, and the call waits (up to `SHOOTDOWN_TIMEOUT`) until each vCPU is out of guest code or clean for the new epoch; `shoot_down_tlbs` returns false on a timeout, which `Loader::flush_tlbs` (private memory) only logs.
  Each vCPU marks itself in guest code (`TlbSync::enter`) before it reads the epoch, calls `flush_tlb` (CR3's write-through bit toggled through `KVM_SET_SREGS`; it returns a `Result`) when the epoch is new, records the epoch it is clean for (`clean`), and marks itself out after `KVM_RUN` (`leave`); so no thread of the process reaches a page through a stale entry once the call returns.
  A failed flush leaves the epoch and `freed_since_flush` dirty:
  the vCPU leaves guest code, writes a crash dump and ends the process as for a failed `KVM_RUN` (`end_by_fault`, `TC_HARDERROR`), so no guest code, exit-list routines included, runs on a stale TLB.
  `KvmVmBackend::new` requires `KVM_CAP_IMMEDIATE_EXIT`. The shared arena's `unmap_arena_blocks` shoots down the same way and passes a timeout on:
  `with_arena_tables` then fails without writing the session table, so the blocks stay this process's and no other process is given them while a vCPU may still reach them.
  In the #PF path, `page_fault_kind` makes a stale entry retry, takes a guard page's guard off and raises `XCPT_GUARD_PAGE_VIOLATION` (`resume_at` when no handler is registered; `continues_by_default` when every handler declines), and leaves the rest to `XCPT_ACCESS_VIOLATION`.
  CR3 is compared through `CR3_ADDRESS`. Phase 2:
  `dos_create_thread` calls `sparse_thread_stack` for a thread at ring 3 without `STACK_COMMITTED` (`PageMap::allocate_stack`:
  the top page committed, a guard below, the rest reserved; regions marked `stack`);
  `PageMap::fault` sends a touch below a stack's committed part to `grow_stack`, which commits every page up to the committed part, moves the guard, and returns `FaultKind::StackExhausted` once for the bottom two pages, which the vCPU loop raises as `XCPT_UNABLE_TO_GROW_STACK`;
  `end_thread` gives the stack's page states up with `free_page_states`.
  At ring 0 a fault on the stack cannot be delivered (no stack switch), so stacks stay committed whole there. Phase 3:
  `ensure_process_tables` also writes four tables for the program area (`EXE_CHUNKS`, the low 64 KB not present), so paging blocks have no low table of their own; `load` and `LoadSet::link_module` call `protect_objects` after their fixups (`read_only_pages`:
  objects without `LX_OBJECT_WRITE`), and every path that frees a DLL's objects goes through `free_module_objects`, which makes them writable first; `apply_page_changes` writes the tables before the first change.
  Phase 4:
  the allocator's region starts not present;
  `MemoryManager` records allocations and frees (`note`, `take_pending`, `pending_flag` shared as `SharedState::alloc_pending`), and `sync_allocations` (at the top of every vCPU loop round, and from `apply_page_changes`) writes them into the process tables, skipping `DosAllocMem` regions;
  a not-present fault on a page allocated meanwhile retries (`allocated_and_present`); a free flushes the freeing thread's TLB only (`managers::take_freed_here`);
  `dos_query_mem` answers for untracked memory from the process tables (`query_untracked`), and for Warpine's supervisor-only pages (`paging::supervisor_only`:
  the process tables, paging blocks, GDT / IDT area, PDPT area) with flags 0, reserved with no access (`RESERVED_NO_ACCESS`), the run ending where the area ends.
  Tests:
  the `vmem.rs` unit tests, `the_process_tables_map_the_allocators_region`, `samples/mem_protect_test` at both rings (`page_states_of_allocated_memory_hold`), and `samples/stack_grow_test` (`thread_stacks_grow_and_run_out_at_ring_3`).
  Freeing gives up page states before the memory (`release_thread_memory` at a thread's end and in `DosCreateThread`'s failure path, `dos_free_mem`, `free_module_objects`):
  once freed, an address may go to another thread at once.
  `apply_pending_allocations` takes and writes the allocator's pending changes under `SharedState::pte_sync`, so batches reach the tables in order, and `sync_allocations` waits for that lock even when nothing is pending (a batch taken by another thread may still be being written, ADR-0114).
- **The TSS (ADR-0113, step 1 of moving guests to ring 3):**
  `RING0_WINDOW` (the page after the FS window) is mapped by each thread's TLM table to the fourth page of its paging block, its ring-0 page.
  `paging_block` writes a 32-bit TSS at the page's start:
  ESP0 `RING0_STACK_TOP` (the page's end, so the rest is the ring-0 stack), SS0 `KERNEL_DATA_SEL`, and an I/O map base of `TSS_SIZE` (no I/O bitmap).
  `setup_idt` adds three descriptors after the code tiles:
  `KERNEL_CODE_SEL`, `KERNEL_DATA_SEL` and `TSS_SEL` (a busy 32-bit TSS based at the window), and makes the breakpoint gate DPL 3, since `INT3` checks its gate's DPL like `INT n`.
  `setup_vcpu_segments_32bit` loads TR (`GuestSregs::tr`, `task_register`) with the thread's TSS. Every thread runs at ring 3 (`ring.rs`, `USER_RING`):
  `setup_idt` makes the program-visible descriptors DPL 3 and points the gates at `KERNEL_CODE_SEL`; `setup_vcpu_segments_32bit` starts the thread with RPL-3 selectors (`user_selector`).
  An exception from ring 3 leaves its frame on the ring-0 stack:
  the IDT-stub branch of the vCPU loop first calls `lower_ring3_frame`, which copies the five words ring 0 would have pushed below the guest's ESP (reading the ring-0 page through `paging::ring0_page_of_tlm`) and loads CS and SS from their descriptors (`gdt_segment`), so the rest of the branch is unchanged.
  `try_hw_exception_dispatch` reports a #GP from ring 3 at a privileged instruction (`is_privileged_instruction`) as `XCPT_PRIVILEGED_INSTRUCTION`; `guest_eflags` masks EFLAGS taken from context records; `signal_action` holds signals for a thread kicked inside a stub (CS is `KERNEL_CODE_SEL`); `FaultContext::flat()` gives `DosRaiseException`'s context the thread's selectors.
  The blocks lie in the paging arena (`PAGING_ARENA_BASE`..`PAGING_ARENA_END`:
  the rest of the TLM table's 2 MB, then the 2 MB chunks up to the allocator, `ARENA_CHUNKS`, ADR-0115;
  `PagingArena` hands out 4096 slots, 495 there, 256 in the 4 MB below the system area, `EXTRA_CHUNKS`, the process tables having their own large page after the thunks, ADR-0131, and the rest in the 56 MB below the PDPT area, `HIGH_CHUNKS` from `PAGING_HIGH_BASE`, taken from the top of the allocator, ADR-0115 2026-12-08 addendum;
  `PAGING_BLOCKS` is capped at the 16 MB PDPT area's 4096 pages, and `block_slot` refuses a block without one;
  `DosCreateThread` returns `ERROR_MAX_THRDS_REACHED` when none is left), and `paging_block` marks supervisor-only (`supervisor_only`) the system area below the TIB (GDT, IDT, stubs),
  the ring-0 window and the arena (page by page in the TLM table, `ARENA_CHUNKS`, `EXTRA_CHUNKS` and the process tables' `TABLES_CHUNK` as supervisor-only 2 MB pages), and the thunks' 2 MB read-only and executable (`STUB_CHUNK`);
  `setup_vcpu_segments_32bit` sets CR0.WP for a paged thread.
  Tests:
  `the_ring0_page_holds_the_threads_tss_and_stack`, `a_thread_runs_paged_on_its_own_block`, `the_gdt_has_ring0_descriptors_and_only_the_breakpoint_gate_is_dpl3`, `at_ring_3_program_descriptors_are_dpl3_and_gates_enter_ring_0`,
  `only_the_arenas_blocks_are_accepted`, `the_arena_hands_out_each_block_once`, `warpines_own_pages_are_supervisor_only`, the `ring.rs` unit tests, `dos_create_thread_fails_when_the_paging_arena_is_full`,
  `samples/ring_test` (`every_thread_has_a_tss_and_the_flat_segments`), `a_guest_cannot_reach_its_paging`, `test_exit_list_runs_after_hlt`, and `samples/threads_limit_test` in its `cap` mode (`a_process_gets_736_threads`).
- `guest_mem::set_thread_tib` records the TIB of the thread a host thread runs (`run_vcpu`). `DosGetInfoBlocks`, the exit list's chain reset and the tables' integrity check (`paging_block_intact`) take it from there.

### xcpt_code_for_vector

Maps x86 CPU fault vectors to OS/2 `XCPT_*` codes:

| Vector | XCPT code |
|---|---|
| 0 (#DE) | `XCPT_INTEGER_DIVIDE_BY_ZERO` (0xC0000094) |
| 4 (#OF) | `XCPT_INTEGER_OVERFLOW` (0xC0000095) |
| 5 (#BR) | `XCPT_ARRAY_BOUNDS_EXCEEDED` (0xC0000093) |
| 6 (#UD) | `XCPT_ILLEGAL_INSTRUCTION` (0xC000001C) |
| 11 (#NP) | `XCPT_ACCESS_VIOLATION` (0xC0000005) |
| 12 (#SS) | `XCPT_ACCESS_VIOLATION` |
| 13 (#GP) | `XCPT_ACCESS_VIOLATION` |
| 14 (#PF) | `XCPT_ACCESS_VIOLATION` |
| others | `XCPT_PROCESS_TERMINATE` (0x40010004) |

### Key Constants (constants.rs)

```rust
pub const TIB_EXCHAIN_OFFSET: u32 = 0x00;
pub const XCPT_CHAIN_END: u32 = 0xFFFF_FFFF;
pub const XCPT_CONTINUE_EXECUTION: u32 = 0xFFFF_FFFF;
pub const XCPT_CONTINUE_SEARCH: u32 = 0x0000_0000;
pub const EXCEPTION_REPORT_SIZE: u32 = 0x38;
pub const CONTEXT_RECORD_SIZE: u32 = 0xB0;   // IBM's layout: ctx_env[7], 8 packed FPREGs, ctx_SegGs at 0x70 (ADR-0101)
pub const EH_NONCONTINUABLE: u32 = 0x0000_0001;
pub const EH_UNWINDING: u32 = 0x0000_0002;
```

---

## Text-mode compatibility notes

Warpine's first full text-mode target was the 4OS2 command shell. It was removed in favour of the built-in `CMD.EXE` (ADR-0075), but the issues found while bringing it up still describe how Warpine treats any text-mode program:

- **16-bit thunks** — Open Watcom's `APIENTRY16` (`_Far16 _Pascal`) makes the compiler call VIO / KBD / MOU through `__vfthunk` 16-bit bridges.
  They work (*Far16 calls*, `far16_test`), but Warpine's samples declare those calls `_Pascal`, which needs no 16-bit code:
  the VIO samples generate such a copy of `bsesub.h` at build time (`samples/bsesub32.mk`). `DosGetInfoSeg` (16-bit only) is replaced by `DosGetInfoBlocks`.
- **VIOCALLS/KBDCALLS use Pascal calling convention** — Arguments pushed left-to-right (last arg at ESP+4), callee cleans stack.
  This is different from DOSCALLS which uses `_System` (right-to-left, caller cleans).
  The loader adds callee stack cleanup after VIO/KBD API returns via `viocalls_arg_bytes()` and `kbdcalls_arg_bytes()`.
- **NLS DLL calling convention** — the NLS functions (`DosQueryCtryInfo`, `DosQueryDBCSEnv`, `DosMapCase`, `DosQueryCollate`, NLS 5–8) use the `_System` convention (same as DOSCALLS, NOT Pascal like VIOCALLS).
  The Watcom CRT calls NLS 6 (`DosQueryDBCSEnv`) with cb=12 during start-up; see [NLS](#nls-national-language-support).
- **FSQBUFFER2 layout** — Uses fixed 8-byte header (iType+cbName+cbFSDName+cbFSAData) followed by variable-length strings, not the older FSQBUFFER interleaved format.
  Getting this wrong makes a shell's file-system query read garbage, preventing `dir` from calling DosFindFirst.
- **DosFindNext level tracking** — DosFindFirst stores the info level (1=FILEFINDBUF3, 2=FILEFINDBUF4 with EA size). DosFindNext must use the same level, otherwise filenames are offset by 4 bytes (the cbList field size difference).
- **PIB field ordering** — `pib_pchcmd` is at offset `+0x0C` and `pib_pchenv` is at `+0x10`. Getting these swapped causes the app to read the command line string as the environment block.
- **Environment block format** — Must be null-terminated `KEY=VALUE` strings followed by a double-null terminator. The command line string is stored separately at `pib_pchcmd`.
- **Guest memory layout** — Warpine's own structures live in the system area (`SYSTEM_AREA_BASE`, ADR-0094), never in the program area.
  A new fixed structure goes there, with a `const` assertion, and `TLM_PAGE` is the page each 32-bit thread's page tables map to its own.
- **CR→CRLF on stdin** — OS/2 console DosRead returns `\r\n` when Enter is pressed. A window gives `\r`, a terminal `\n`. Without translation, a shell never recognizes end-of-line.

---

## Builtin CMD.EXE Shell

`src/loader/cmd.rs` implements a command shell entirely in host Rust, so a shell needs no Open Watcom build. The shell is invoked in two ways:

1. **From the host command line** — `warpine CMD.EXE [args]`: detected in `main()` by basename before `detect_format()` is called. It runs as any CLI LX app does:
   in the VIO window, the shell on a worker thread (`run_builtin_cmd_sdl()`), or on streams on the main thread (`run_builtin_cmd_main()`).

2. **From a running OS/2 guest** — `DosExecPgm("CMD.EXE")` or `DosExecPgm("OS2SHELL.EXE")`: intercepted in `dos_exec_pgm()` before the VFS path lookup.
   It starts `warpine CMD.EXE` through the ordinary child path, on streams its parent relays (process id, `DosWaitChild`, `DosKillProcess`, environment, current directories, handles).
   `run_builtin_cmd_main_inner` reads the argument string a parent passed (`WARPINE_OS2ARGS`) when there is one, so `WinStartApp` of CMD.EXE gets its parameters too.

### Architecture

```
main.rs CMD.EXE intercept, in a window:
    ├── run_vio_session() on the main thread
    └── spawn thread → Loader::run_builtin_cmd_sdl()

main.rs CMD.EXE intercept, on streams (text_screen::on_streams):
    └── Loader::run_builtin_cmd_main()    (blocks)

dos_exec_pgm() intercept (guest call):
    └── a `warpine CMD.EXE` child process, on streams

All paths converge on:
    run_builtin_cmd_main_inner()
        └── CmdShell::run()
                ├── parse_shell_flags()   /C /K processing
                ├── interactive_loop()    REPL: prompt → read_line → execute_line
                └── run_script()          .CMD file execution
```

`CmdShell` holds an `Arc<SharedState>` and has no vCPU — all I/O goes through `SharedState` managers directly.

### The REXX interpreter

`src/loader/rexx/` is a REXX interpreter that knows nothing of the shell:
it talks to it through `interp::Host` (SAY, commands, input, interruption, the clock, external routines, the environment, and, from R2, output, trace lines and files by OS/2 name, which the shell reaches through the VFS).
The modules (ADR-0083, ADR-0084):

| Module | What it holds |
|--------|---------------|
| `number.rs` | `Num`: decimal arithmetic rounded to NUMERIC DIGITS, REXX's number syntax and notation |
| `lexer.rs` | tokens and clauses (comments, strings, hex / binary strings, continuation) |
| `expr.rs` | the expression tree and its precedence parser; a tree taller than `MAX_EXPR_HEIGHT` (1000) is error 11, and the interpreter walks a binary node's left spine in a loop, so a long chain of one operator costs no host stack per term |
| `program.rs` | clauses into a flat list of instructions with jump tables (IF, DO, SELECT, WHEN, labels) |
| `interp.rs` | the run loop, variables (scopes, stems, EXPOSE), routines, DO loops, PARSE sources, limits, error texts |
| `template.rs` | PARSE templates |
| `builtins.rs` | the built-in functions |
| `condition.rs` | the conditions, their traps (`Trap`: off, SIGNAL, CALL, delayed) and CONDITION()'s record |
| `stream.rs` | the streams: file streams through the host, the standard streams, the stream functions |
| `trace.rs` | TRACE's settings and output |
| `rexxutil.rs` | the REXXUTIL functions and their registration (RxFuncAdd …) |
| `embed.rs` | the embedding interface: handler calls (`Callback`, `CallbackResult`), system exits, the variable pool (`PoolRequest` / `PoolAnswer`) |

A program runs as `run_program(host, source, name, args, call_type)`; errors come back as `RexxError` (number, line, detail), and an EXIT inside a routine travels up as one with `exit` set.
Tests in `rexx.rs` run programs through a `TestHost`.

Files, for both hosts, go through `rexx_vfs.rs` (`VfsFiles`: the VFS by OS/2 name).

**The REXX API for programs** (`rexxapi.rs`, `rexxapi/host.rs`, ADR-0085). `RexxStart` runs the interpreter on a host thread of its own, with a `Loader` of its own over the process's `SharedState`:
- **Its arguments.** `rx_args` reads each `RXSTRING`'s length and pointer once and takes the length from a `MAX_CALL_BYTES` budget before copying; past it RexxStart returns `ERROR_INVALID_PARAMETER` (a null string costs nothing).
- **Its host.** `ApiHost` writes SAY and TRACE to the program's handles 1 and 2 through `write_handle`, reads PULL through `dos_read` on handle 0, and runs `ADDRESS CMD` through `cmd::run_shell_command`.
- **Handler calls.** For a subcommand handler, a function handler or a system exit, the interpreter calls `Interp::callback`. `ApiHost` lays the call's block out in new guest memory and sends `ToVcpu::Call`.
- **The calling thread.** The thread that called RexxStart waits in `rexx_wait` and makes the call as a call chain (`ChainThen::Rexx`, ADR-0026).
  It sends the result back (`rexx_handler_returned`) and waits again, until `ToVcpu::Done` ends RexxStart.
  A wait that must stop (killed, signalled, the process ending) halts the program and gives it up after 5 s.
- **The variable pool.** `RexxVariablePool`, made by a handler on that thread, reads the SHVBLOCKs and sends `ToInterp::Pool`. The interpreter, waiting in `callback`, answers from its variables (`embed.rs`).
- **The session queue.** It is lent to the host while a handler runs.
- **Locking.** The process's registrations, queues and sessions are `SharedState::rexx_api`, taken alone.

Conditions (ADR-0084) use the same path. A condition for a `SIGNAL ON` trap is a `RexxError` with `cond` set.
The run loop's `catch` turns any error into the trapped label, or marks it `passing`, so that its callers' traps leave it alone and it ends the program.
`CALL ON` conditions wait in `pending` until the clause ends.
Traps, the TRACE setting and CONDITION()'s record are part of `Settings`, which a routine saves and restores.

### Modules and a command line's way through them

The shell is `cmd.rs` (the `CmdShell` state, dispatch and the `Loader` entry points) and eight modules under `cmd/` (ADR-0077–0080):

| Module | What it holds |
|--------|---------------|
| `parse.rs` | `/C` / `/K`, `split_chain` (`&`, `&&`, `\|\|`), `parse_command` (pipeline, redirections, `^`), `tokenize`, `parse_if`, `parse_for` |
| `batch.rs` | the script runner (`Batch`: lines, next line, `%0`–`%9`, SETLOCAL stack), ECHO, GOTO, SHIFT, IF, FOR, CALL, SETLOCAL / ENDLOCAL, PAUSE; IF and FOR run their command through `execute_nested`, which stops past `MAX_COMMAND_DEPTH` (64) nested ones with "Too many IF and FOR commands inside one another." and `RC_BUILTIN_FAILED` |
| `env.rs` | the shell's own environment (`env_set`, its limits), `env_block` for children, `expand_vars` |
| `builtins.rs` | `DIR`, `CD`, `SET`, `CLS`, `VER`, `TYPE`, `MD`, `RD`, `DEL`, `HELP` |
| `prompt.rs` | `render_prompt`: PROMPT's `$` codes |
| `rexx_host.rs` | REXX scripts: `is_rexx`, `run_rexx` (on a thread with a 64 MiB stack), the shell as the interpreter's `Host` |
| `files.rs` | `COPY` (joining with `+`), `REN`, `MOVE`: sources through `matching_files`, targets through `apply_edit_name` |
| `external.rs` | `find_program` (current directory, then `PATH`), `exec_external`, `child_command` (environment, directories, admission), `spawn_external`, `cmd_detach`, `wait_child` |
| `input.rs` | the line editor and history |

The way through, in `execute_line`:
1. **Remarks and labels.** A `REM` or label line ends here.
2. **Expansion** (`expand_vars`).
3. **Commands** (`split_chain`), each run or skipped by `last_rc`.
4. **For each command,** `execute_pipeline`:
   - **Redirections.** It opens the redirections and swaps them into `output_sink` / `input_source`, keeping what was there to put back afterwards.
   - **The stages.** A non-last stage runs with `feeds_next` set and an `OutputSink::Buffer`:
     a program it starts writes into a host pipe (`piped_out`) and is kept in `running`, and the next stage gets `InputSource::Pipe`; a built-in's output (capped at `MAX_CAPTURED_OUTPUT`) becomes `InputSource::Data`.
     After the last stage the input is put back, which closes an unread pipe, and the `running` programs are waited for (ADR-0082).
     A stage that is a group `( … )` runs its inside through `execute_commands`, with `feeds_next` off.
5. **Each stage** goes to `execute_segment`:
   - **A built-in** sets `failed` through `error()`, and `last_rc` becomes 0 or `RC_BUILTIN_FAILED`.
   - **A program** (`spawn_external`) gets any `InputSource::Data` as its piped standard input, written on a thread of its own, and its exit code becomes `last_rc`.
   - **A script** runs in a nested `CmdShell` (`run_nested_script`) that borrows the caller's sink and source (`RefCell::swap`), shares its ECHO state and hands its environment back.
     Its `run_script` loop takes the next line from its `Batch`, echoes it while ECHO is on, and runs it; GOTO moves the next line and sets `jumped`, which ends the current line in `execute_line`.
     A script started without CALL marks the caller's `Batch` ended; EXIT comes back up as an exit request (`ScriptEnd::exit`).

### Keyboard input

`CmdShell::read_key()` uses dual-path input matching the rest of the VIO subsystem:

- **In a window** (`shared.use_sdl_text`): blocks on `shared.kbd_cond`, pops from `shared.kbd_queue`.
- **On streams**: `VioManager::read_key`, a parent's window's key records or standard input's characters, until the input's end.
  At a terminal Ctrl+C is a host signal the shell only notes (`host_signal::note_interrupts`):
  it drops the line, or ends the script it finds itself in, while a program the shell waits for takes the signal itself; a one-key answer drops the rest of its line (`read_answer`).

### Line editor

`read_line()` assembles a `String` from keystrokes:

| Key | Action |
|-----|--------|
| Enter | Submit line |
| Backspace / DEL | Erase last character (`\x08 \x08` sequence to VIO) |
| Esc | Clear line |
| ↑ / ↓ | Navigate history — `replace_input()` erases current chars then writes the new string |

History is a `Vec<String>` capped at 20 entries (constant `HISTORY_SIZE`). Duplicate consecutive entries are not stored.

### Built-in commands

| Command | Description |
|---------|-------------|
| `DIR [path]` | List directory; sorted dirs-first, then files. Reads via `DriveManager::find_first` / `find_next`. |
| `CD [path]` | Change directory. Updates `DriveManager::set_current_dir` and `process_mgr::set_current_dir`. |
| `C:` … `Z:` | Switch current drive. |
| `SET [var[=val]]` | List/get/set host environment variables via `std::env`. |
| `ECHO [text]` | Write text to VIO. `ECHO.` prints a blank line. |
| `CLS` | Clears VIO screen buffer and resets cursor to (0, 0). |
| `VER` | Prints Warpine version string. |
| `TYPE <file>` | Reads file via host `std::fs` and writes to VIO in 4 KiB chunks. |
| `MD <path>` | Creates directory via `std::fs::create_dir_all`. |
| `RD <path>` | Removes empty directory via `std::fs::remove_dir`. |
| `DEL <file>` | Deletes file via `std::fs::remove_file`. |
| `HELP` | Prints command list. |
| `EXIT [code]` | Exits shell with optional numeric exit code. |

### External program execution

`exec_external()` tries `<command>.EXE` then `<command>.CMD` via `DriveManager::resolve_to_host_path`.
For `.EXE` files, `spawn_os2_program()` launches the Warpine host process recursively (`std::process::Command::new(warpine_exe)`), captures stdout, and forwards it to `VioManager::write_tty`.
For `.CMD` files, `run_script()` reads and interprets each line.

### .CMD script interpreter

`run_script()` reads the script file line by line, strips comments (`REM`, `::`) and calls `execute_line()` for each. Supported directives:

| Directive | Behaviour |
|-----------|-----------|
| `ECHO` | Write to VIO (same as interactive) |
| `SET` | Set/unset host env variable |
| `IF [NOT] EXIST <file> <cmd>` | Conditional on file existence |
| `IF [NOT] ERRORLEVEL <n> <cmd>` | Conditional on last exit code |
| `FOR %%V IN (list) DO <cmd>` | Iterate space-separated list |
| `GOTO <label>` | Jump to `:label` line |
| `CALL <script>` | Recursive script execution |
| `PAUSE` | Waits for any key |
| `REM` / `::` | Comment — skipped |

### Lock ordering

The shell never holds two `SharedState` manager locks simultaneously. Acquire order when both must be consulted:
`console_mgr` (level 0) → `process_mgr` (level 1) → `drive_mgr` (level 2). In practice each built-in grabs exactly one lock per operation.

---

## Filesystem I/O Design

### The goal

A **correctness guarantee**:
every valid OS/2 file operation succeeds with HPFS's behaviour (names without regard to case, extended attributes, sharing modes, OS/2's wildcard rules), and an invalid one returns the proper OS/2 error code.
The only failure left is the host's own (disk full, permissions).

### Architecture: VFS Trait as the Correctness Boundary

The design uses a `VfsBackend` trait as the **semantic contract** between OS/2 API handlers and the storage layer.
The trait defines OS/2 filesystem operations with HPFS semantics. Backend implementations must fulfill this contract regardless of how they store data.

```
  DosOpen / DosRead / DosWrite / DosFindFirst / ...    (OS/2 API layer — doscalls.rs)
                         │
                         ▼
                   DriveManager                         (drive letter → backend routing)
                         │
                         ▼
                  VfsBackend trait                      (OS/2 semantics contract)
                         │
          ┌──────────────┼───────────────┐
          ▼              ▼               ▼
   HostDirBackend  PackageBackend  MountedBackend       (pluggable backends)
   (host folder)   (a .WAP file)   (folders mounted
                                    on another backend)
```

**Key principle:** API handlers (`doscalls.rs`) call trait methods and never touch host filesystem primitives (`std::fs`) directly.
The VFS is the correctness boundary — if the trait contract is met, OS/2 apps get correct behavior regardless of backend.

### VfsBackend Trait

The trait (`src/loader/vfs.rs`) follows OS/2's file system semantics, not what is convenient for one backend:
files (open, close, read, write, seek, size, flush), searches, directories, delete / rename / copy, path and file information, extended attributes, volume information, byte-range locks.
Every operation returns an `Os2Error` on failure. `VfsFileHandle` and `VfsFindHandle` are opaque: the API layer never looks inside.
The methods with a default body (`to_host_path`, `clone_host_file` …) are for backends on host files; others refuse them.

### DriveManager

`DriveManager` maps drive letters to backends (drive C at first), keeps each drive's current directory, and holds the process's handles:
files (`file_handles`; `file_refs` counts how many share one open backend handle), searches, and the numbers the pipe table has taken, as files and pipes share one number space.
With the handles inside it, one lookup yields the backend, its handle and the sharing state.

A path is resolved so:
1. a reserved device name (below) goes to its own handler;
2. the drive letter, or the current drive: `ERROR_INVALID_DRIVE` when nothing is mounted there;
3. a relative path from the drive's current directory;
4. the path relative to the drive's root goes to the backend.

A file's I/O runs outside the drive manager's lock:
`io_target` takes the backend and its handle under the lock and gives an `IoTarget`, whose calls need the lock no more.
While one lives, its OS/2 handle number is not given again (ADR-0168).

### Redirected and duplicated handles

`Loader::handle_target(h)` resolves any handle to `Pipe` (`HandleManager`, also a pipe duplicated into 0–2), `File` (`DriveManager`, also a standard handle redirected to a file) or `Console(stream)`; a number is in at most one table.
`DosRead`, `DosWrite`, `DosClose`, `DosDupHandle`, `DosSetFilePtr`, `DosSetFileSize`, `DosQueryFileInfo`, `DosResetBuffer` and `DosQueryHType` route through it.
`DosDupHandle` shares the backend file between handles (`file_refs`; one file pointer, closed with the last handle) and records duplicates of the console (`console_handles`); `closed_std` marks standard handles closed by `DosClose` until something is duplicated into them.
`DosExecPgm` hands redirected standard handles to the child as host descriptors (`VfsBackend::clone_host_file`), so `prog > file` works from 4OS2.

Files and pipes share one handle space, as in OS/2:
`DriveManager::alloc_handle` returns the lowest free number from 3 and skips the numbers the pipe table holds (`pipe_handles`); pipe handles are added and removed through `Loader::add_pipe_handle` / `put_pipe_handle_at` / `close_pipe_handle` (lock order `handle_mgr` → `drive_mgr`).
Small, reused numbers matter:
C runtimes (Open Watcom's included) keep per-handle tables, and 4OS2's `_hdopen` of a pipe handle at 0x1000 left its standard output unusable.
The pipe table (`HandleManager`) holds `PipeHandle { obj, fh_state }`:
`PipeObject::Host` (an anonymous pipe, a shared `Arc<File>` read and written without the table's lock), `Server` (a named-pipe instance) or `Client` (a named pipe's client end), and the handle's `DosQueryFHState` flags (`OPEN_FLAGS_NOINHERIT` …).

### Named pipes and handles passed to child processes

`npipe.rs` is the model and the host transport, `npipe_api.rs` the DOSCALLS on top.
A named-pipe connection is a host `AF_UNIX` stream socket pair carrying frames `[kind u8][len u32 LE][payload]` (data, the server's disconnect, or that an end closed with data unread, for `ERROR_DISCARDED`); each end (`Conn`) drains its non-blocking socket into a local message queue (`Rx`), which gives message reads with `ERROR_MORE_DATA` remainders, byte reads across messages and `DosPeekNPipe`.
Blocking calls poll the socket in 100 ms steps and give up with `ERROR_INTERRUPT` when the process ends, with `ERROR_INVALID_HANDLE` when the end's last handle is gone (`Loader::pipe_closed`); a blocked writer drains its own end meanwhile, so two ends writing to each other cannot both stay blocked.
The queue stops draining at 4 MiB; frames over 1 MiB end the connection. A pipe name lives in the session's pipe directory (`PipeDir`:
`$WARPINE_PIPE_DIR`, else `$XDG_RUNTIME_DIR/warpine-pipes-<uid>-<pid>` (or the temporary directory) chosen by the first Warpine process, passed to children in `WARPINE_PIPE_DIR`, created mode 0700 when first needed and checked to be a private directory of this user); the server process binds `np-<the first 64 bits of the SHA-256 of the upper-case name, in hex>` there (FNV-1a until 2026-12-08:
names were easy to collide, so a program could plant a socket where another pipe's would go), reached through `/proc/self/fd/<dir fd>/…` so the path never exceeds the socket path limit.
An accept thread per name (`accept_loop`) answers a client's request (`O` open:
hand the stream to a listening instance and reply with the pipe's modes, sizes and instance count, or busy; `W`:
whether an instance listens, for `DosWaitNPipe`) and ends with the name's last instance, removing its socket.
Clients in the same process go through the socket too, so one path serves both.
A stale socket left by a process that died is replaced on bind; at the end of the process `NamedPipes::close_all` removes the sockets still served, the process's member record and the directory if this process made it and it is empty.
Stale directories (`npipe_dir.rs`):
`PipeDir::ensure` records the process in the directory as `p-<pid>` (pid and `/proc` start time, written whole and renamed, under an exclusive `flock` on the directory; a directory found removed — link count 0 — is made again, at most 8 times).
The first process of a new session (`PipeDir::from_env` without `WARPINE_PIPE_DIR`) sweeps the other `warpine-pipes-<uid>-<n>` directories beside its own (at most 1024):
a directory is removed only when it is a private directory of this user, its lock can be taken without waiting, it holds nothing but sockets `np-<16 hex>`, records and half-written records, and none of its recorded processes lives (same pid and start time; a directory without records only when process `<n>` is gone).
Names and records are parsed strictly, files opened without following links.

`npipe_sem.rs` adds the pipe semaphores (`DosSetNPipeSem` / `DosQueryNPipeSemState`).
`SharedState::pipe_sems` (`PipeSemTable`) lists the attachments — the end held weakly (`WeakEnd`), the event or muxwait semaphore, the key and a stop flag; one per end, a new one replaces the old.
The other end may be in another process, so the writer cannot post:
each attachment has a watcher thread that polls the end's socket (`npipe::poll_revents`, 50 ms) and posts the semaphore, or every event of its list, through `SemaphoreManager::post_event` when the unread data grows, when the end becomes closed (peer's close or the server's disconnect), and when the socket has room again after a write found it full (`Conn::write_blocked`, set in `send_frame`).
It drains the socket into the end's queue as a reader would (`Conn::watch_state`) and sleeps a step instead of spinning when the socket stays readable with nothing new.
A watcher ends when its end is gone (all handles closed), its attachment is replaced or removed, the semaphore is closed (`post_event` → `ERROR_INVALID_HANDLE`), or the process ends (`PipeSemTable::stop_all` beside `NamedPipes::close_all`).
The query builds the `PIPESEMSTATE` records from each end's state at that moment. `pipe_sems` is taken alone:
no other `SharedState` lock is held while it is or taken inside it.

`child_start.rs` is the start every child shares:
`NewChild::admit` makes Warpine's own command without what this process got from its own parent (`inherit::clear_parent_vars`), with the session's pipe folder and what `inherit::admit_child` gives (or says why not, `NotStarted`), and its `spawn` settles the admission, or its end when it was never spawned;
`DosExecPgm`, `WinStartApp`, CMD.EXE and the session programs started on demand (`process::start_session_process`) add the program, its command line, environment and streams.
`begin_session` is what `START` and `WinStartApp` share.
`tests/integration/child_starts.rs` holds what each kind of start gives, read from the children's `/proc/<pid>/environ`.

`inherit.rs` carries what a child process gets from its parent through the host `exec`:
`WARPINE_OS2ARG0` / `WARPINE_OS2ARGS` (the argument block's strings) and `WARPINE_OS2ENV` (the environment), escaped (`escape`:
NUL → `01 30`, `01` → `01 31`), read by `StartupInfo::from_env` into `SharedState::startup`.
`WARPINE_OS2CWD` (`cwd_strings`) carries the parent's current drive and directories:
`X:\dir` strings separated by NULs, the current drive first; `Loader::new` applies it with `apply_cwd` through the child's own VFS, which drops a directory that is gone or outside its drive.
The host working directory is never set from a guest path (ADR-0077); `Loader::startup_block` builds the process block (environment, program name, command line); without a parent, the host command line's arguments are the guest's (`set_host_args` in `main.rs`).
`WARPINE_HANDLES` lists the inheritable pipe handles (`child_handles`):
`handle,fd,a,fhstate` for an anonymous pipe, `handle,fd,c,…,namehex` for a named pipe's client end.
The descriptors are close-on-exec duplicates owned by the parent until the child has started; a `pre_exec` hook clears the flag in the forked child only, so no other process — not even another child started at the same moment — receives them.
The child (`adopt_inherited_handles`, from `Loader::new`) takes over only pipes and sockets and puts each at its handle number; standard handles 0–2 also arrive as the child's host standard streams and are duplicated.
Server ends are not passed. A child reads its command line from `WARPINE_OS2ARGS` only; `dos_exec_pgm` no longer copies the argument string as host arguments.
`EXEC_BACKGROUND` children get `WARPINE_DETACHED` (`signals::DETACHED_ENV`), inherited by what they start and removed by `WinStartApp` and `START`, whose programs get a host process group of their own (`NewChild::begin_session`).
`inherit::confining_package` gives a confined process's package ID (from its data-folder mark).
A synchronous `DosExecPgm` relays the child's standard output on the calling thread; the asynchronous case uses `thread::Builder::spawn` and, if the host refuses the thread, warns and leaves the output unread.

**Process ids.** Every process of the login session has its own OS/2 id, which its parent uses too (ADR-0163).
A first process (no `WARPINE_PID`) claims one at the start of `join_thread_session` (`SharedState::claim_process_id`):
in the login's pipe directory, under its lock, `PROCESS_ID` (42) unless a live member's record holds it, else the next free id of the directory's counter `os2-pids` (`npipe_dir::join` with `Os2Id::First`); its parent is `NO_PARENT_PROCESS_ID` (0).
Each member record (`p-<host pid>`) carries its OS/2 id.
A child's id comes from the same counter (`npipe_dir::take_process_id`), skipping live members' ids and the ids the process tree still uses (`ThreadSession::busy_process_ids`); the thread session's own counter below is the fallback.
`admit_child` — the gate of `DosExecPgm`, `WinStartApp` and CMD.EXE's external commands — chooses the child's id after reserving its thread slot (`SharedState::allocate_process_id`) and passes it in `WARPINE_PID`, with its own id in `WARPINE_PPID`; it returns an `Admission` (the slot for `child_started` plus `pid`).
Ids come from the session's counter file `pid-next` in the thread-accounting directory (`ThreadSession::next_process_id`, under the directory's `flock`;
`"<id>\n"`, opened `O_NOFOLLOW`, at most 16 bytes, a missing or malformed file starts again at `FIRST_CHILD_PROCESS_ID` 100; after `MAX_PROCESS_ID` 0xFFFF the numbering wraps to 100), so they are unique within the session;
the last process to leave removes the counter with the directory.
Without a usable directory (or in unit-test loaders) `ProcessManager::alloc_pid` numbers from 100 locally, skipping the own and parent ids and live children (unique among this process's children only).
The child parses both variables strictly (`parse_process_id`:
digits only, 1 … 0xFFFF) into `StartupInfo::pid` / `ppid`; `SharedState::process_id` / `parent_process_id` read them, `write_pib_process_ids` puts them into the PIB.
The same ids are used by `DosExecPgm` (`EXEC_ASYNC` `codeTerminate`, the key of `ProcessManager::children`), `DosWaitChild`, `DosKillProcess`, `DosSendSignalException` (the own id posts locally), `DosQueryMutexSem`, `DosGiveSharedMem`, `WinQueryWindowProcess` and the switch list (`SwitchList::own_process`, set in `Loader::new`).
Tests:
`inherit.rs` (`process_ids_are_parsed_strictly`, `a_process_reports_the_ids_its_parent_gave`, `an_admitted_child_gets_its_id_and_its_parents`, `fallback_ids_avoid_this_process_and_its_children`),
`session_threads.rs` (`processes_of_a_session_get_distinct_ids`, `racing_processes_never_share_an_id`, `a_bad_counter_starts_the_numbering_again`, `an_unusable_session_numbers_no_process`), `pm_switch.rs`;
`samples/argv_test` (a child, a grandchild and a killed child; ids compared with what `DosExecPgm` and `DosWaitChild` returned).

### Process nesting guard

Every child is a whole Warpine process with its own VM and guest memory (some hundreds of MB), so a program that starts itself — on purpose, or because it misreads its command line — could exhaust the host (a test program that did so once started some 230 Warpine processes before the kernel's OOM killer stopped it).
`inherit.rs` bounds this:
each child gets its depth in `WARPINE_DEPTH` (the first process is depth 0); `admit_child` (used by `DosExecPgm`, `WinStartApp` and CMD.EXE's external commands before they spawn) refuses a child of a process at `MAX_PROCESS_DEPTH` (8) or of one that already keeps `MAX_LIVE_CHILDREN` (16) children (`DosExecPgm` asynchronous children not yet waited for plus `WinStartApp` applications).
The refused call fails: `DosExecPgm` with `ERROR_NO_PROC_SLOTS` (89), `WinStartApp` with `PMERR_CANNOT_START`, CMD.EXE with a message.
`main.rs` checks the depth before anything else and ends a process started deeper, or with a malformed `WARPINE_DEPTH`, with exit code `EXIT_NESTING_LIMIT` (89) without running guest code.
`clear_parent_vars` keeps `WARPINE_DEPTH`. Tests:
`inherit.rs` (`depth_parses_and_bounds`, `children_get_their_depth_within_the_limits`), `samples/nest_test` + `test_nest_test_stops_at_the_nesting_limit` (a program that runs itself with `DosExecPgm` ends after 8 copies).

### CONFIG.SYS: LIBPATH and SET

`config_sys.rs` (ADR-0092):
- **Parsing.** `ConfigSys::parse` reads `THREADS=`, `LIBPATH=` (`split_path_list`: trimmed, empty entries dropped, `MAX_LIBPATH_ENTRIES` / `MAX_LIBPATH_DIR`) and `SET` (name upper-cased and trimmed, value trimmed).
- **Environment.** `ConfigSys::environment` applies the `SET` statements to `BASE_ENVIRONMENT` within `inherit::MAX_ENV_BLOCK`.
- **Caching.** `SharedState::config_sys` reads the file once per process into `config_sys_cell`, taking `drive_mgr` that once.

Users:
- `inherit::startup_block` (a program's start), CMD.EXE without a parent environment, and `START` without `/I` take `SharedState::initial_environment`;
- `join_thread_session` takes its `THREADS=` from the cache.

`lx_loader.rs` `find_dll_path` searches BEGINLIBPATH, the program's host directory, `libpath_dirs()` and ENDLIBPATH.
`find_in_os2_dirs` resolves each `dir\NAME.DLL` through `DriveManager::resolve_to_host_path`, so lookup is case-insensitive and stays inside the drives.

Tests:
- `config_sys.rs`: LIBPATH bounds, SET rules, the environment limit, one read per process;
- `lx_loader.rs`: `dlls_are_searched_along_the_libpaths`, `libpath_defaults_to_the_system_dll_directory`;
- `samples/libpath_test` with `test_config_sys_libpath_and_set`, on a prepared temporary drive C.

### Session thread limit (CONFIG.SYS `THREADS=`)

OS/2 bounds the threads of the whole system with `THREADS=` (64 … 4095, default 64; the lower bound is unverified, some sources say 32). Warpine applies it to a session: the first process and all its descendants.

- **Limit** — `config_sys.rs`: `parse_threads` (pure:
  case-insensitive keyword, blanks around `=`, `REM` lines skipped, last valid statement wins, non-numbers ignored, saturating), `clamp_threads`, `threads_limit` (`WARPINE_THREADS` first, then the file, then `DEFAULT_THREADS`), `read_config_sys` (through the VFS, drive C, open-existing read-only, at most `MAX_CONFIG_SYS` bytes; never creates the file).
- **Accounting** — `session_threads.rs`:
  a private directory shared by the session's processes (`WARPINE_THREAD_DIR`, else the login's, `$XDG_RUNTIME_DIR/warpine-threads-<uid>`, or with `WARPINE_SESSION=private` a new `warpine-threads-<uid>-<pid>`, made with mode 0700 and checked to be a directory of this user closed to others, ADR-0163).
  Programs started on their own get the login's shared arena and semaphore segment from a process holding them (`segment_share.rs`:
  the holder of `segments.lock` in `warpine-threads-<uid>-services` sends both memfds over `segments.sock`; every other holder outside packages waits for the lock to take over; a newcomer nobody answers makes new ones and serves, after 500 ms when other members live; received descriptors pass `Arena::from_fd` / `SharedSems::from_fd`).
  One record per live process, `p-<pid>` = `"<pid> <starttime> <threads> <os2pid>\n"` (start time = field 22 of `/proc/<pid>/stat`, so a reused pid does not count), and one per reserved child slot, `r-<parentpid>-<seq>` (the parent's identity, 1 thread, the child's OS/2 process id).
  Every read-modify-write happens under an exclusive `flock` (`File::lock`) on the directory itself; after locking, the directory must still be the one at the path (a process that empties it removes it, and a waiter then makes it again).
  A record counts only while its process is alive (exists, not a zombie, same start time); stale or malformed records are removed when seen, so a process killed by a signal leaks nothing.
  Hostile contents are bounded:
  strictly parsed names, records ≤ `MAX_RECORD` bytes opened with `O_NOFOLLOW | O_NONBLOCK` as regular files, at most `MAX_ENTRIES` entries per scan (more = full).
  If the directory cannot be used, the process counts only its own threads (warning).
  A new session (no `WARPINE_THREAD_DIR`) first runs `sweep_stale` on the runtime directory:
  under each `warpine-threads-<uid>-<pid>` directory's lock (never the login's, whose name has no process id), one with no record of a live process (and, when it has no record at all, whose creator is gone) loses the session's files and is removed; anything else in it keeps it (`stale_session_directories_are_swept`, `a_new_session_sweeps_stale_session_directories`).
  Tables a package's process may not change (the user profile `PrfReset` chose, `GUARDED_TABLES`) live in a sibling, `<directory>.guarded`, removed with the session or by a sweep once its session is gone; a package's process is granted the directory itself, and in its namespaces the process inside takes over its anchor's OS/2 id and thread slot (`inherit::admit_self`, ADR-0169).
- **Thread 1** — `main.rs` calls `Loader::join_thread_session` right after `Loader::new` (a program, CMD.EXE):
  the process takes over the slot its parent reserved (`WARPINE_THREAD_SLOT`), confirms the record its parent already wrote, or — with neither — needs a free slot; otherwise it exits with `EXIT_NO_THREAD_SLOT` (89) before guest code runs.
  The exit paths call `SharedState::leave_thread_session`:
  it removes the record, scans once more (dropping records of killed processes) and removes the directory once empty; afterwards the session writes nothing more (`left`), so a thread ending while the process exits cannot bring the record or the directory back.
- **Threads** — `dos_create_thread` asks `ThreadSlots::acquire_thread` after setting up the vCPU and fails with `ERROR_MAX_THRDS_REACHED` (164), giving back the vCPU and memory; `end_thread` (`vcpu.rs`) calls `release_thread`.
- **Children** — `inherit::admit_child` (after the nesting checks) reserves the child's slot (`ThreadSlots::reserve_for`:
  writes `r-…`, sets `WARPINE_THREAD_DIR`, `WARPINE_THREADS` = the session's limit and `WARPINE_THREAD_SLOT` on the command) and returns a `#[must_use]` `Admission` (the `Reservation` and the child's process id); the caller hands it to `child_started` with the child's pid (the `r-` record becomes `p-<pid>` unless the child took it over first) or `None` when the spawn failed (record removed).
  Refusals:
  `ChildLimit::Threads` → `DosExecPgm` `ERROR_NO_PROC_SLOTS`, `WinStartApp` `PMERR_CANNOT_START` (`<pmerr.h>` has no more specific error), CMD.EXE a message.
  Reserving before spawning makes two racing spawns unable to both pass.
- Unloaded loaders (`Loader::new_mock`) keep `ThreadSlots::Inactive`: no limit.

Tests:
`config_sys.rs` (parser, clamping, env override, reading through drive C), `session_threads.rs` (several simulated processes sharing a directory, killed processes and reused pids, junk and symbolic links,
reservations taken over / settled / cancelled, a dead parent's reservation, racing reservations from 8 threads, a non-private directory, the unusable-directory fallback, `DosCreateThread` and `admit_child` at the limit);
`samples/threads_limit_test` + `test_threads_limit_from_config_sys` (`THREADS=70` in a temporary drive C), `test_threads_limit_from_the_environment` (`WARPINE_THREADS`, clamping), `test_threads_limit_refuses_a_process_without_a_slot` (exit 89 in a full session;
a stale record is removed).
The sample's children recognise their mode from `pib_pchcmd`, not `argv`.

### Shared memory across processes (ADR-0049)

Every OS/2 process is a host process with its own guest memory, so shared blocks live in memory all processes of a session map: the *arena* (`shared_arena.rs`).

- **Arena** — `Arena::create` makes a `memfd` of `SHARED_ARENA_SIZE` (32 MB), sealed with `F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL`.
  `SharedState::attach_shared_arena` (called by `Loader::join_thread_session`, so only in a session) maps it with `GuestMemory::map_shared` (`MAP_SHARED | MAP_FIXED` over the guest pages from `SHARED_ARENA_BASE` 0x0E000000; page-aligned, inside the allocation) and keeps it in `SharedState::arena` (`OnceLock`).
  The KVM slot registered at start is not touched: the remapped pages are part of it.
- **Children** — `admit_child` calls `Arena::pass_to`:
  `WARPINE_ARENA_FD` = the descriptor number, and a `pre_exec` hook clears close-on-exec in the forked child only.
  `Arena::from_env` accepts the number only if it names an open sealed memfd of exactly the arena's size (`Arena::checked`), and sets close-on-exec again.
  Without the variable a process makes a new arena; with a bad one it shares nothing.
- **Table** — `shmem` in the session directory, read and written through `ThreadSession::tables` (`SessionTables`:
  under the directory's `flock`, opened `O_NOFOLLOW`, bounded, written aside and renamed). `ArenaTable` (pure) parses it strictly:
  a header `warpine-shmem 3 <dev> <ino>` naming the arena, then one line per block, `<offset> <size> <flags> <name|-> <pid,…> <runs|->` (hex, hex, hex, hex-encoded upper-case name, decimal OS/2 ids, runs of committed pages).
  Malformed lines, blocks outside the arena or overlapping, duplicate names, more than `MAX_SHARED_BLOCKS` (1024) blocks or `MAX_HOLDERS` (64) holders are dropped.
  Allocation is first-fit in pages.
- **Liveness** — `SessionTables::live_processes` gives the OS/2 ids of live `p-` records (each process writes its own id) and of reservations whose parent lives (the child's id, written by `reserve`).
  `SharedState::with_arena_table` sweeps dead holders before every use, runs the operation, writes the table back if it changed, and punches every freed block out of the memfd (`Arena::zero`, `FALLOC_FL_PUNCH_HOLE`) before the lock is released.
  A table of another arena is taken over only when it holds no live block; otherwise the operation fails and the call falls back to the process.
- **Access** (ADR-0049) — the arena's 32 MB go through eight process tables (`paging::SHARED_TABLES`), not present at first.
  `vmem::page_fault_kind` sends a fault in the arena to `Loader::arena_fault`, which finds the block in the table (`ArenaTable::containing`) and writes all its pages with `ArenaBlock::access_of(me)` (`Read` for a holder in `read_only` or a block without `PAG_WRITE`), or answers `Violation`.
  `with_arena_table` returns the blocks the process held before `f` and no longer holds after it (`lost_blocks`), and `unmap_arena_blocks` clears their entries and flushes the TLBs; it saves the entries first and, when the shootdown times out, puts them back under the table lock and fails, so the page tables agree with the table that still names the blocks held (ADR-0114).
  Holders are written `pid` or `pidr` (read-only). `arena_query` answers `DosQueryMem` in the arena from the table.
  `SharedState::child_exit_code`, which every reaping path calls, ends with `sweep_after_child`: the table and the semaphore segment are swept at once.
  The watcher of a child `DosKillProcess` ended (`signals::watch_killed_child`) sweeps them too as soon as the child's pidfd shows it gone, so a parent that never waits leaves no blocks behind (`a_killed_child_is_swept_without_being_waited_for`).
  Host accesses through guest addresses are checked too:
  `attach_shared_arena` gives `GuestMemory` an `ArenaGuard` whose `refresh` reads the table file unlocked (`held_in_table_file`), `with_arena_table` sets the holds after each change (`held_blocks`),
  and `GuestMemory::arena_access` gates `read` / `read_bytes` / `write` / `write_bytes` / `slice_mut` (and `arena_allows`, `Loader::guest_ptr`) and returns an `ArenaPin`,
  which holds the holds' read lock for an access inside the arena until the copy ends (`slice_mut` returns a `GuestSlice` carrying it;
  fourth addendum):
  `set_arena_holds`, called inside the table's lock, waits for it, so no block reaches another process while a copy still touches it.
  A slice must be dropped before any other guest access on the same thread (`RwLock` is not reentrant; `so_getsockopt` drops its buffer before writing `optlen`); buffers a call only reads go through `Loader::guest_read_buffer`.
  Ordering:
  inside the table's lock `with_arena_table` unmaps the blocks let go, writes the table, sets the holds (bumping `ArenaGuard`'s generation) and zeroes freed memory, in that order; `arena_fault` writes its page entries inside the lock too;
  `arena_allows` calls `refresh` outside the guard's lock and keeps its result only when no change came meanwhile (else it answers from the holds set by that change).
  Host buffers handed to a blocking call are host memory:
  `so_recv` / `so_recvfrom` receive into a `Vec` (at most `MAX_SOCKET_BUF`) and copy it out with `guest_write_bytes`; no guest slice may outlive a call that blocks.
- **Calls** — `Loader::arena_alloc` / `arena_get_named` / `arena_get` / `arena_give` / `arena_free` return `None` when the table cannot be used, and the callers in `stubs.rs` / `doscalls.rs` then use the per-process `SharedMemManager` as before.
  A new block is zeroed (punched) before its address is written. `release_shared_arena` (from `leave_thread_session`) drops all of the process's holds.

Tests:
`shared_arena.rs` (allocation and reuse, holders, per-holder access, lost blocks, the sweep on reaping, sweeps, strict parsing, canonical names, two guest memories sharing one arena and its seals, the API paths and the table on disk, a foreign arena's table); `session_threads.rs` (`tables_see_live_processes_and_go_with_the_last_one`); `samples/shmem_test` + `test_shared_memory_between_processes`.

### Session clock and dates after 2038 (ADR-0039)

`clock.rs` holds everything about the current date:

- **`SessionClock`** (`SharedState::clock`) is the host's time plus an offset in milliseconds:
  an `AtomicI64` of its own until `attach_shared_sems` calls `share`, then the clock word of the session's semaphore segment (`SharedSems::clock_word`, header offset 16, ADR-0039), which the creating process seeds with its own offset.
  - `SessionClock::from_env` reads the parent's `WARPINE_CLOCK_OFFSET`, else a `WARPINE_CLOCK` start date (`parse_clock_setting`: exact `YYYY-MM-DD[THH:MM[:SS]]`, years 1980–9999, local time), else 0.
  - `set_now_ms` (from `DosSetDateTime`) stores target − host now, in the session's word once shared: every process of the session follows (`the_clock_offset_is_the_sessions`).
  - `inherit::admit_child` always passes the offset on, which also overrides a `WARPINE_CLOCK` the child would otherwise reread.
- **Conversions** go through libc `localtime_r` / `mktime` on a 64-bit `time_t` (checked at compile time):
  - `LocalTime` holds the fields, plus the weekday and the offset east of UTC; `os2_timezone()` gives the `DATETIME` value, minutes west.
  - `unix_to_local` / `local_to_unix` convert in both directions; `local_to_unix` rejects invalid dates through `is_valid`, before `mktime` normalises them.
  - `pack_fdate_ftime` clamps to 1980-01-01 … 2107-12-31 23:59:58 instead of wrapping, and `unpack_fdate_ftime` checks every field.
  - `fdate_request` maps a set call's pair to `Keep` (0 / 0), `Set(SystemTime)` or `Invalid`.
- **Readers of the clock:**
  - `Loader::dos_get_date_time` and `write_datetime` / `read_datetime` (`stubs.rs`), shared with `warpine_api.rs`;
  - `DosQuerySysInfo`, which reads the clock once for `QSV_TIME_LOW` / `QSV_TIME_HIGH`.
- **File times:**
  - `vfs_hostdir.rs` reports host times through `system_time_to_fdate` (local time).
  - `set_file_info` / `set_path_info` apply the access and write times with `File::set_times`, and `DriveManager::set_file_info` / `set_path_info` route to the backend.
  - `Loader::read_set_status` checks the level, the buffer size and every date first.
- **Built-in modules by name:** `constants::module_base` is the one table of module bases.
  `api_registry::find_by_module_and_name` returns the module's own ordinal, which `resolve_import` adds to the base; `descriptors::builtin_ordinal` finds it for a name.
  The sub-dispatched PMWIN and PMGPI are not in the registry:
  `build.rs` reads their dispatchers' `N => {` / `// Name(` arms into `$OUT_DIR/pm_dispatch_names.rs`, which `descriptors::pm_ordinal_by_name` (any case) and `is_sub_dispatched` use (ADR-0087); `test_compat_report_pm_counts_match_the_dispatchers` checks the tables against the counts.
  Those of VIOCALLS / KBDCALLS / MOUCALLS come from the def (`$OUT_DIR/text_names.rs`), and `$OUT_DIR/public_names.rs` has every public name by its ordinal, for messages about a call Warpine lacks.
- **A PM dispatcher arm** is written `N => {` with `// Name(params)` on the next line.
  `build.rs` (the name tables above), `gen_compat` (the chart) and the def's PMWIN / PMGPI lines all find the arms that way; `gen_compat`'s `every_pm_arm_comment_names_its_call_with_parentheses` fails on a bare `// Name` (ADR-0097).
  A new PM call also needs its line in `targets/os2api.def`, so that `lx-link` can link C programs to it.
- **Tests:**
  - `clock.rs`: calendar, round trips at 2³¹ / 2³² / 2200, clamping, settings, offsets;
  - `warpine_api.rs`;
  - `stubs.rs`: `test_dos_query_proc_addr_builtin_name`;
  - `inherit.rs`: the offset passed to children;
  - `samples/datetime_test` and `test_dates_after_2038`, with `TZ=JST-9` and `WARPINE_CLOCK=2040-03-01T12:00:00`.

### Information segments (ADR-0040)

`infoseg.rs` serves `DosGetInfoSeg`:
- **Layout:** pure builders, `build_ginfoseg` / `put_time` / `build_linfoseg`, with the layouts of the OS/2 1.x toolkit header.
- **Placement:** the `GINFOSEG` sits at `GINFOSEG_ADDR` (0xA0000) and the `LINFOSEG` at `LINFOSEG_ADDR` (0xB0000), each at the start of its tile. `tile_selector` gives the data selector `DosFlatToSel` would.
- **Refresher:** the first call starts one thread (`SharedState::infoseg_refresher`).
  It rewrites the time and date fields every `INFOSEG_REFRESH` (the 32 ms tick) from the session clock, leaves `cusecTimerInterval` untouched, and ends with the process.
- **Entry points:** the 16-bit call (`far16.rs`; Pascal order: `pLocal` at offset 0) and the registry entry both call `Loader::dos_get_info_seg(vcpu_id, pGlobal, pLocal)`.
- **Tests:** `infoseg.rs` (layouts, selectors, refresh), and `samples/infoseg_test` with `test_info_segments`.

### Socket select (ADR-0041)

`tcpip.rs`:
- **Layout:** `read_fd_list` / `write_fd_list` convert the OS/2 TCP/IP `fd_set`, a `u16` count plus padding and then 64 `i32` socket numbers (`OS2_FD_SET_BYTES` 260).
- **Wait:**
  `wait_for_sockets` maps each number to its host descriptor, polls them with `poll(2)` in `SELECT_POLL_SLICE` (100 ms) steps checking `interrupted()` / `shutting_down()`, and tells which are ready (`select_ready` applies select(2)'s readiness rules).
  `select_sockets` writes back each set's ready sockets in order.
- **`os2_select`** (ADR-0173, SO32DLL 12):
  `os2_select_sockets` reads one array of `noreads + nowrites + noexcepts` numbers (`os2_select_total` bounds them by `OS2_SELECT_MAX`, 2048), waits through `wait_for_sockets`, and, when a socket is ready, writes -1 over each number that is not.
- **Ordinals** (ADR-0173): SO32DLL and TCP32DLL have TCP/IP 4.0's public numbers; `select` is at Warpine's own SO32DLL 100.
- **`bsdselect`** (ADR-0183, SO32DLL 32): `bsd_select_sockets` reads masks of `nfds` bits in 32-bit words (`bsd_mask_bytes`, at most `BSDMAXSOCKETS`, 2048), waits through `wait_for_sockets` and keeps only the ready bits.
- **Numbering** (ADR-0183): `SocketManager::alloc` gives the lowest free number from `FIRST_SOCKET` (1) below `MAXSOCKETS` (32768), `None` past it (`SOCEMFILE`); SO32DLL, TCP32DLL, TCPIP32, TCPIP64 and rxSock share the numbers.
- **Tests:**
  `fd_lists_follow_the_os2_tcpip_layout`, `select_reports_ready_sockets_by_number`, `os2_select_marks_sockets_not_ready`, `os2_select_total_bounds_the_counts`, `test_socket_modules_public_ordinals`, `samples/socket_test`, `samples/c_socket_test`.

### Embedded dialogs (ADR-0042)

`pm_types.rs` separates a dialog on the desktop (`is_top_dialog`: a frame with its own surface, Z-order place and chrome) from one whose parent is a window (`is_embedded_dialog`):
- **Frame and position:**
  `find_frame_for_hwnd`, `get_abs_rect_in_frame`, `control_root`, `is_frame` and `WindowManager::window_origin` treat an embedded dialog as an ordinary child, so it draws into the enclosing frame's surface at its place.
- **Controls:** `builtin_control_descendants` still stops at every dialog (its controls paint with it).
  `hit_controls` adds the controls of visible embedded dialogs above the ones they cover, for `control_at`.
  `embedded_dialog_at` finds the dialog under a point for clicks on its own area (`control_under`).
- **Creation:** `create_dialog` places an embedded dialog relative to its parent and shows it only with `WS_VISIBLE`, without Z-order, activation or focus.
- **Painting:** the dialog paints its face with a `Painter` on the enclosing frame, clipped to its rectangle.
  `WinEndPaint`, and a dialog's own paint, invalidate the dialogs embedded in the window so they paint over it again.
  A built-in `WM_PAINT` of a window in a hidden embedded dialog draws nothing (`in_hidden_embedded_dialog`: a page turned away).
- **Chrome (ADR-0069):**
  after its face, the dialog draws the title bar and border of its `frame_flags` inside its rectangle (`Loader::paint_embedded_dialog_chrome`), with the compositor's geometry and the chrome colours of `constants.rs`.
  With `FCF_SYSMENU` its title bar has a system-menu icon and a Close button, drawn as the compositor draws a frame's (`title_buttons` places them, `paint_title_button` draws them, `WinDefDlgProc`'s `embedded_title_drag` hit-tests them before a drag).
  The system menu is a `WinPopupMenu`-style request of Warpine's own (`embedded_system_menu`:
  `PopupRequest` with `menu` 0 and `drops_down`, so the renderer hangs it below the icon and posts the chosen `MIS_SYSCOMMAND` item to the dialog as `WM_SYSCOMMAND`), opened by a click on the icon or by `SC_SYSMENU`.
- **Tab (ADR-0069):**
  `tab_scope` of a dialog chain whose outermost dialog is embedded in a client is that client (`control_root` of its frame), so `next_tab_stop` leaves the dialog for the client's controls.
  The other way, `def_window_proc` asks `WindowManager::tab_around_embedded_dialogs` for Tab / Shift+Tab reaching a window that is not a dialog, holds a shown embedded dialog and has the focus on one of its `tab_items`.
- **Pointer:** `window_under_pointer` (ADR-0051) and `window_from_point` walk into embedded dialogs like any child, so windows of the program's own classes in them get pointer messages.
- **Tests:**
  `pm_dialog.rs` `a_dialog_in_a_client_is_embedded`, `an_embedded_dialog_draws_its_own_chrome`, `pm_types.rs` `tab_crosses_between_a_client_and_its_embedded_dialog`, `pm_window.rs` `def_window_proc_tabs_into_an_embedded_dialog`, `test_create_dialog_scales_dialog_units_to_pixels`, `samples/pm_child_dialog_test` and `samples/pm_embdlg_test` with golden pictures.

### Notebooks

`pm_notebook.rs`:
- **Model:** `NotebookState` (in `OS2Window::notebook`) is a pure page model: `insert`, `deletion` (`BKA_SINGLE` / `TAB` / `ALL`), `remove`, which moves the top page on, `query_id`, `count`, `tabs` and `current_tabs`.
- **Layout:**
  `Layout::new` places the notebook buttons, the major tabs, the minor tabs of the top page's section, the back pages, the status line, the page buttons and the page, and `Layout::hit` hit-tests them.
  A band of tabs is a `TabBand` (`tab_column` / `tab_row`):
  when the tabs do not fit (`tabs_fitting`), it shows the range `shown_tabs` gives from `NotebookState::major_first` / `minor_first` and two scroll arrows; `reveal_tab` brings the current tab into view after a turn.
- **Messages:** `Loader::notebook_message` handles the `BKM_*` messages, clicks and keys.
- **Page windows:**
  `notebook_place_pages` loads the top page's dialog when `BKM_SETPAGEINFO` left it for later (`Page::dialog`, a `PageDialog` from a resource or a template in memory, loaded by `load_dialog` / `load_dialog_template` in `pm_dlgbuild.rs`),
  shows the top page's window, sized to the page when `BKA_AUTOPAGESIZE`, hides the others, places the notebook buttons and makes the top page's window their owner, and repaints.
- **Buttons:** `BKM_SETNOTEBOOKBUTTONS` creates `WC_BUTTON` children of kind `BS_NOTEBOOKBUTTON`, push buttons for `pm_button::is_push_kind`.
- **Notifications:**
  `BKN_PAGESELECTEDPENDING` / `BKN_PAGESELECTED` / `BKN_PAGEDELETED` are owner calls (`OwnerCallKind::NotebookPending` / `NotebookSelected` / `NotebookDeleted`, `pm_owner.rs`):
  `WM_CONTROL` with the structure in a block on the guest stack, made on the owner's thread before the API returns, from `WinSendMsg` or from a click alike.
  A turn (`notebook_turn`) only queues `NotebookPending`; `owner_call_finish` hands the block as the owner left it to `notebook_turn_answered`, which turns unless `ulPageIdNew` is 0 and queues `NotebookSelected` (ADR-0064).
  `BKN_NEWPAGESIZE` is posted when painting finds a new size.
- **Keys:** keys the notebook does not use are posted to its owner. `WindowManager::next_tab_stop` cycles through `tab_items(tab_scope(dialog))`:
  the outermost dialog the asking one is embedded in, the controls of shown embedded dialogs (a notebook's top page) in their place, so Tab crosses into and out of a page.
- **Tests:**
  `pm_notebook.rs` (model, layout, pending turns, buttons, page dialogs, scrolling, keys), `pm_types.rs` `tab_crosses_into_a_shown_embedded_dialog`, `samples/pm_notebook_test` and `samples/pm_notebook_dlg_test` with golden pictures.

### Containers

`pm_container.rs` (ADR-0043):
- **Record memory:** records and field infos live in guest memory.
  `RecordHeap` takes 64 KB arenas (`CNR_ARENA_BYTES`, or an exact larger one) from the memory manager and carves each `CM_ALLOCRECORD` / `CM_ALLOCDETAILFIELDINFO` from the newest arena, zeroed and chained through `preccNextRecord` / `pNextFieldInfo`.
  Every item is registered by address with its size; an arena returns to the memory manager once all its items are freed.
  `cnr_alloc` takes the arena from `mem_mgr` before registering it under the window-manager lock, never holding both.
- **Model:**
  `CnrState` (in `OS2Window::container`) holds the heap, the inserted records in item order with their parents (`insert`, `removal` with descendants — linear:
  it builds a children map once, as `lower`, `move_tree` and `CM_INVALIDATERECORD`'s erased set now use sets —, `remove`, `query` for `CM_QUERYRECORD`), the inserted field infos (`insert_fields`, `query_field`) and `CnrInfo`.
  Only registered pointers are accepted; a field's `offStruct` is checked against the record's size before it is read (`field_value`).
- **Guest copy only:** texts, positions and attributes are read from the records when painting, searching or answering; only `flRecordAttr` is written (emphasis).
- **Views:** `Frame` stacks the title band, the detail header band and the rows (as high as the pictures in the name and tree views).
  `place_list` places a list or flowed columns, and `scroll_to` keeps the cursor in view.
  `paint_container` draws every view (`columns` sizes detail columns to their contents when `cxWidth` is 0).
- **Icon view (ADR-0046):** the snapshot reads each shown record's `ptlIcon` and text lines and the span of heights they cover.
  `icon_item` places icon and text in window coordinates (`ptlIcon` − `ptlOrigin`), `icon_items` lists them in drawing order, and `record_at` hits the topmost.
  `icon_extent` / `Snapshot::icon_scroll` give the pel scroll range (items plus the work area at the origin); `cnr_scroll_icons` moves `ptlOrigin.y` and queues `CN_SCROLL`.
  `arrange_icons` is the pure `CM_ARRANGE` layout, written to the records by `cnr_arrange`; `cnr_autoposition` runs it for `CCS_AUTOPOSITION` after insertions, removals, sorts, filters and invalidations.
  `record_rect` and `cnr_record_from_rect` answer `CM_QUERYRECORDRECT` / `CM_QUERYRECORDFROMRECT`.
- **Pictures:** `icon_size`, `shows_icons` and `picture_fields` decide size, views and handle (`hptrIcon` / `hptrMiniIcon` / `hbmBitmap` / `hbmMiniBitmap`).
  `paint_record_picture` and `field_handle` (`CFA_BITMAPORICON`) draw through `paint_icon_handle` / `paint_bitmap_handle` in `pm_valueset.rs`, shared with the value set; system icons are the pictograms of `pm_msgbox::icon_pels`.
- **Filtering (ADR-0046):**
  `cnr_start_filter` builds one call chain with a `pfnFilter(record, pStorage)` step per record (`ChainThen::ContainerFilter`, the job in `CnrState::filter`); `container_filter_done` pairs `chain.results` with the records and sets or clears `CRA_FILTERED`.
  `CnrState::query_shown` handles `CMA_FILTER`.
- **Direct editing (ADR-0046):**
  `edit_target` checks the read-only rules and finds `ppszText` and the text rectangle; `cnr_open_edit` shows the `CID_MLE` child (created on first use) over it, gives it the focus and queues `CN_BEGINEDIT` (`OwnerCallKind::ContainerEdit`, a `CNREDITDATA`).
  `cnr_close_edit` hides the MLE and either queues `CN_ENDEDIT` (discard) or keeps the encoded text in `CnrState::edit_text` and queues `CN_REALLOCPSZ`; `owner_call_finish` hands the answer to `container_realloc_done`, which copies at most `cbText` bytes into `*ppszText` (read after the owner answered) on TRUE, then queues `CN_ENDEDIT`.
  Esc reaches `container_edit_key` from `dispatch_builtin_control` before the MLE sees it.
- **Input and notifications:** `cnr_click` / `cnr_char` / `cnr_pick` select by `sel_mode`.
  `cnr_set_emphasis` keeps one selection (single mode) and one cursored record, and queues `CN_EMPHASIS` as `OwnerCallKind::ContainerNotify` (a `NOTIFYRECORDEMPHASIS`), like `CN_ENTER` (`NOTIFYRECORDENTER`).
  `CN_SETFOCUS` / `CN_KILLFOCUS` are posted through `notify_focus`.
  PM errors (`PMERR_RECORD_CURRENTLY_INSERTED`) go to the calling vCPU (`interrupt::current_vcpu`).
- **Details panes and horizontal scrolling (ADR-0065):**
  the snapshot measures the visible columns once (`Snapshot::cols`, `left_cols` from `pFieldInfoLast`); `detail_panes` / `split_x` split the rows into one or two `Pane`s, each scrolled by `CnrState::hscroll`; `Snapshot::columns` places each column in its pane and painting cuts cells to it.
  `Snapshot::bars` decides the vertical and horizontal bars in two passes (a horizontal bar shortens the rows); `cnr_sync_hscrollbars` places `CID_HSCROLL` / `CID_RIGHTHSCROLL` (the icon view:
  one bar over `ptlOrigin.x`); `cnr_hscroll` scrolls and queues `CN_SCROLL(CMA_HORIZONTAL)`.
  The split bar is dragged through `pressed_control` (`cnr_split_press` / `cnr_split_drag`, `CnrState::split_drag`).
- **Owner drawing (ADR-0065):**
  `paint_container_parts` fills an owner-drawn item's background and collects `(record, field info, part)`s, queued as `OwnerCallKind::ContainerDrawItem` after the paint;
  `pm_owner.rs` sends `WM_DRAWITEM` with a 14-word block (the `OWNERITEM` and a `CNRDRAWITEMINFO`), `vcpu.rs` points `hItem` at the latter, and a FALSE answer paints the part through `paint_container_item` (the same painter with `only` set).
  `container_item_rect` gives the part's rectangle. **Owner-painted background:**
  with `CA_OWNERPAINTBACKGROUND` and a subclassed procedure (`pfn_wp` set), `paint_container` queues `OwnerCallKind::ContainerBackground` ahead of the item calls;
  `container_background_setup` sends `CM_PAINTBACKGROUND` to the container's own procedure (`vcpu.rs` puts the `OWNERBACKGROUND` block in mp1), and on TRUE `container_background_done` draws the contents again without the fill (`paint_container_contents`).
  **Edit kept on focus loss:**
  the edit MLE's owner is the container, so its `MLN_KILLFOCUS` arrives there as `WM_CONTROL`; unless the MLE has the focus again, `cnr_end_edit` keeps the edit without moving the focus.
- **Trees, grids, erasing, stacking (ADR-0067):** `tree_lines` (pure:
  a backward pass for later siblings, a forward pass for the ancestors' lines) feeds the `CA_TREELINE` painting; `Snapshot::tree_pics` holds each tree row's expander picture (`TREEITEMDESC` at `RC_PTREEITEMDESC`, else `CNRINFO`'s), and `expander_w` widens the expander for it — hit tests measure from `expander_x`.
  `CnrState::move_tree` moves a block of records in item order, sharing `position` with `insert`.
  `CnrState::zorder` is the icon view's stacking (`lower` for `zOrder` `CMA_BOTTOM`); `Snapshot::z` gives the rows in drawing order, used by `icon_items`.
  `CnrState::erased` holds `CM_ERASERECORD`ed records until `CM_INVALIDATERECORD`. `arrange_grid` / `default_grid` place icons on `CnrState::grid` squares.
  `cnr_workspace` answers `CMA_WORKSPACE`. `WM_CONTEXTMENU` / `WM_HELP` become `CN_CONTEXTMENU` / `CN_HELP` owner calls.
- **Title and heading edits (ADR-0065):**
  `title_edit_target` finds the title (a guest cell, `ItemKind::Cell`, `CnrState::title_cell`, as `ppszText`) or a heading (`pTitleData`); `container_realloc_done` takes the cell's string as the new title.
- **Tree view:** `tree_order` lists the records depth first, children only under records with `CRA_EXPANDED`, filtered subtrees left out.
  The snapshot keeps each row's depth and whether it has children; `text_inset` places the expander box and text.
  `cnr_expand` sets `CRA_EXPANDED` / `CRA_COLLAPSED`, moves the cursor out of a closed subtree and queues `CN_EXPANDTREE` / `CN_COLLAPSETREE` (`OwnerCallKind::ContainerValue`, mp2 = the record).
  `cnr_tree_key` handles + / - / Left / Right.
- **Scroll bar:** `build_container` creates a `WC_SCROLLBAR` child `CID_VSCROLL` owned by the container.
  `Snapshot::bar` decides whether the rows need it, `frame` narrows the rows for it, and `cnr_sync_scrollbar` (after each paint) places, shows and sets it.
  Its `WM_VSCROLL` comes back to the container, and `cnr_scroll_to` moves the top row and queues `CN_SCROLL`.
- **Sorting (ADR-0044):** `SortJob` is a stable bottom-up merge sort of the sibling groups that asks for one pair at a time (`step`).
  `cnr_start_sort` stores it in `CnrState::sort` and returns a one-call chain (`sort_chain`: `pfnCompare(p1, p2, pStorage)`, `ChainThen::ContainerSort`).
  `finish_chain` calls `container_sort_step`, which feeds the answer and returns `ChainEnd::Next` with the next chain, or applies the groups (`apply_sorted`, only if they still hold the same records) and returns.
  Insertion with `CNRINFO.pSortRecord` sorts the parent's children the same way.
- **Destruction:** `destroy_window` moves a container's arenas to `WindowManager::pending_guest_frees`; `run_destroy` hands them to the memory manager (`free_pending_guest_blocks`).
- **Tests:** `pm_container.rs` (heap, model, layout, icon view, filtering, editing, messages through a mock loader), `samples/pm_container_test`, `pm_cnrtree_test` and `pm_cnricon_test` with golden pictures.

### The SOM runtime kernel (ADR-0059 to ADR-0063, ADR-0070 to ADR-0073)

Checked against IBM's OS/2 *SOM Programming Reference* on 2026-11-23:
of its 130 kernel entries (functions, runtime variables, macros, and the `SOMObject`, `SOMClass` and `SOMClassMgr` methods), 55 matched, 26 differed and 47 were missing; the differences and most missing entries were closed on 2026-11-24 and by ADR-0126, and what is left is in the TODOs.
IBM's own SOM 3.0 FTP directory (`ftp.software.ibm.com/publications/clubod/som30`) is gone and was never archived; the 3.0 books used are a separate copy.

`som.rs`:
- **State:** `SharedState::som` (`SomRuntime`) holds every class (`SomClass`:
  name and its guest copy, parents, metaclass, `slots` — `(token, procedure)` of each method it supports, inherited first —, `parts` — each ancestor's data offset in an instance —, data size, instance size, guest method table, ready),
  every method as `(introducing class, name)` (token = index + 1), derived metaclasses by `(requested, parent's metaclass)`, ready classes by name, method tables → class, live objects, `somId`s, the global `Environment`,
  the exported data block and the heap (`SomHeap`:
  64 KB arenas from the memory manager, 16-byte blocks, free lists by size, pages of their own above 32 KB; all of the runtime's guest memory comes from it).
  `som_init` builds the root classes on first use (also from `resolve_import` of a data export):
  class objects, method tables (IBM's `somMethodTab` header, then the entries, ADR-0072) written by `som_write_mtab`, the class manager object, `ClassData` of the root classes (`data_offsets`).
- **Calls:**
  every function and root-class method is a registry entry at `SOM_BASE + n` dispatching to `som_call`; method-table entries of the root methods are their thunk addresses (`thunk(n)`).
  `somResolve` reads only the object's first word (its method table) and answers from the host record (`class_method`); an unknown token or object gives `SOM_METHOD_ERROR`'s thunk, which returns 0.
  `somNew` (`som_new_instance`) zeroes `instance_size` bytes, sets the method-table word and, for an instance of a metaclass, registers a new uninitialized class; then a chain calls the object's `somDefaultInit` with a null control block, or its `somInit` directly when `somDefaultInit` is the root's (ADR-0061; the root `somDefaultInit`, 3212, chains `somInit`).
  `somFree` calls the object's `somDestruct` with doFree set and a null control when a class overrides it (the override's chain to the root frees the object); with the root's, it chains `somUninit`, then `ChainThen::SomFree` → `som_free_done` frees an object `somNew` made.
  `somDestruct` (3213) does the same, freeing only when its `doFree` octet is set; `somDeallocate` (3327) drops an object's record (`som_forget_object`) before freeing its block.
  `somIdFromString` (`som_caller_id`) returns a fresh 4-byte `SOMMalloc` block pointing at the registered string, which the caller owns.
- **Inheritance (ADR-0060):** `SomRuntime::inherit` lays out a class from its parents:
  the first parent's slots and parts, then each later parent's missing slots (and its overrides of methods still at the introducer's procedure, `default_proc`) and missing parts, then the class's own part.
  `som_init_class` serves `somInitClass` and `somInitMIClass` (the parents' sequence passed by value: `_maximum`, `_length`, `_buffer` in three argument words).
  `som_metaclass_for` (`WrpSomMetaclassFor`) builds a derived metaclass host-side: an instance of `SOMClass` laid out with both parents, ready at once.
- **Ordinals (ADR-0070, ADR-0071):**
  1–47 are osFree's list of IBM's SOM 1.0 exports, 1–19 data and 20–47 functions; the module is `SOM_ORDINALS` (4096) wide, the last in the stub area, and 48–3071 are left to IBM.
  Warpine's own are at 3072–4095:
  the SOM 2.x functions with unknown IBM numbers (3072–3076), the procedures the runtime variables hold (3080–3089), `SOM_METHOD_ERROR` (3199) and the root methods (3200–, 3317–, 3400–).
  `const` assertions and `ordinals_follow_osfree_and_keep_ibm_s_range_free` keep IBM's range free and the module inside the stub area.
- **Data exports:**
  `resolve_import("SOM", 1..=19)` returns `som_data_address`, the place in the data block laid out by ordinal (`data_export_size`, `data_offsets`):
  the root classes' `ClassData` and `CClassData` (`parentMtab` → a `{method table, next}` list, then the instance-data token), `SOMClassMgrObject`, the runtime variables (thunk addresses of 3080–3089) and the three levels.
- **SOM 1.0 functions (ADR-0070, ADR-0072):**
  `som_parent_resolve` walks `n` entries along the `next` of a `somParentMtabStruct` (the class's own table first; bounded by `MAX_PARENTS`) and answers from the host record of the table it reaches;
  the id calls register under the string (`som_id`); `som_format` + `som_output` serve `somPrintf`, `somLPrintf`, `somVprintf` (arguments read word by word from the `va_list`) and `somPrefixLevel` (`som_prefix`);
  `som_raise` sends kernel errors to a program's `SOMError` (a one-step chain, file `som.dll`) or to `som_default_error`; `som_check_args` reads at most `MAX_ARGS` arguments.
- **IBM's layouts (ADR-0072):**
  `SOMOBJECT_METHODS`, `SOMCLASS_METHODS` and `SOMCLASSMGR_METHODS` are the Toolkit IDL's release orders with the ordinal of Warpine's procedure, `NOT_IMPLEMENTED` (→ `SOM_METHOD_NOT_IMPLEMENTED`, 3198) where there is none; `root_token` derives the tokens the runtime calls itself.
  `som_write_mtab` writes the `somMethodTab` header (`MTAB_HEADER_WORDS`) before the entries.
  `som_init` writes a `PARENT_MTAB_STRUCT_WORDS` `somParentMtabStruct` per root class and points its `CClassData.parentMtab` at it; `SomClass::version` serves `somCheckVersion` / `somGetVersionNumbers`.
  The hand-written `samples/som_test/include/som.h` follows the same orders, and the `som_test` objects depend on it.
- **`somBuildClass` (ADR-0073):**
  `som_read_sci` reads the `somStaticClassInfo` words it uses (`SCI_*` indices) into `SciInfo`, bounding every count; `som_build_class` finds parents and metaclass by name (`som_class_named`, `som_metaclass_for`), makes the class object (`som_new_instance` + `som_init_class`), applies the tables (`som_apply_sci`:
  `som_add_method`, `som_override`, `som_override_token`, the inherited implementations, `som_data_token`, the `pmt` / `vft` writes), makes it ready, fills `ClassData` / `CClassData` (`som_parent_mtab_struct`) and chains the class init function.
  Field data tokens live in `SomRuntime::data_tokens` (token → class, offset), which `som_data_resolve` consults before treating a token as a class.
- **`somPrintf`:** `c_format` is a pure `printf` formatter over a `FormatArgs` source:
  a 32-bit program's words (`Words`, two per `double` / `long long`) or a WE program's System V `va_list` (`som_dispatch::SysVArgs`, a `long` 64 bits, a `double` from the vector part), tested alone; `som_printf` writes through `write_handle(STDOUT_HANDLE)`.
- **WE programs (ADR-0189):** every structure is read and written in SOM words (`som_w`:
  8 bytes for a WE process, 4 otherwise) through `som_word` / `set_som_word` / `som_word_at` / `set_som_word_at`, never `guest_read::<u32>`:
  a WE word past 32 bits is a high-window pointer, lowered, or a signed value, and a pool address written is raised.
  Layout constants count words (`MTAB_HEADER_WORDS`, `PARENT_MTAB_STRUCT_WORDS`, `SOM_INIT_INFO_WORDS` …), the `somStaticClassInfo` tables' strides too (`entry(table, words, i, field)`), and `inherit` aligns instance data to the word.
  TypeCodes (`layout(…, w)`) and the bus's C layouts (`bus_api::c_layout(…, w)`) take the width as a parameter. The call boundary:
  `gen_api`'s `classify_som` puts SOM's calls in `WE_CALLS` with their results' kinds (`WeResult`); `we_exec.rs` maps `somInitMIClass`'s by-value sequence (`som_special_args`).
- **Loading (same ADR):**
  `LxFile` reads the import procedure name table up to the end of the fixup section; `module_name_of` drops `.DLL` from imported module names; `apply_fixups` adds an import's additive value.
  Fixup application is `lx_fixup.rs`, with no `Loader` in it:
  `apply_fixups(lx, bases, &impl FixupHost)`, `load_set.rs` implementing `FixupHost` (imports, far16 / far32 selectors, guest writes), so the fuzz target `lx_fixup` runs the loader's own code.
  A fixup to an internal entry (target type 3) is resolved through the entry table to the entry's object and offset (`internal_entry_target`); a fixup naming a missing entry or object fails the load, and a fixup source past 4 GB is refused.
  `object_extent` takes an object's virtual size or its pages, whichever is larger, in whole pages (at least one), for the EXE's `exe_objects` and a DLL's `object_sizes` (`DosQueryModFromEIP`, `module_key_at`, `find_object`);
  **`load_set.rs`** (ADR-0253) is one load, a program's imports (`load_program_imports`) or a DLL with its own (`load_dll`): `LoadSet` maps every module that is not loaded yet, then links them, then registers all at once.
  Until then nobody else finds one, and dropping the set gives everything back. An import is looked up by the handle the load noted for its module, among those loaded and those mapped, so modules may import each other.
  `DllManager::pending_init` lists `(handle, entry)` of loaded modules with `_DLL_InitTerm`, dependencies first, in a circle the one reached first last;
  `create_initial_vcpu` starts the program at `WARPINE.6` (`start_process`, then the chain returns into the entry point) when any are waiting; a load by the running program goes through `module_load.rs` (*Loads and frees*, next).
- **Loads and frees (ADR-0219, `module_load.rs`):**
  `begin_load` takes `SharedState::module_loads` (first in the lock order, held only while files are read), loads, and claims the pending initializations for the thread (`DllManager::begin_inits`); then it waits on `module_ready` while `DllManager::must_wait` finds another thread initializing the module or one it imports (`LoadedDll::imports`), but not in a circle.
  `init_chain` makes the calls (`CallChain::inits` of them count as initializations:
  the first FALSE ends them) and ends in `load_module_done`, `load_library_done`, `som_module_loaded` or `som_class_loaded`.
  `DllManager::release` takes one use back and answers which modules go (those nothing outside them reaches:
  a circle does not keep itself), the last one loaded first; `unload` terminates the initialized ones in a chain, then frees their objects.
  A thread's end (`end_thread_loads`) fails what it was initializing. The fuzz target `loader_runtime` holds the tables to a model.
- **C++ bindings (ADR-0061):**
  `samples/som_test/include/som.xh` — SOM classes as C++ classes with only the method-table word and inline methods; `SOM_CPP_CLASS(cls)` gives each `operator new` (`somNewNoInit`), a constructor calling `somDefaultInit` only for a SOM object of exactly that class (base constructors do nothing) and `operator delete` (`somDestruct(1)`).
  `som.h` works from both languages (`SOMEXTERN` is `extern "C"` under C++, the root types are forward-declared classes).
- **Class loading (ADR-0062):**
  `som_find_class` (`somFindClass` 3400, `somFindClsInFile` 3403, `somLoadClassFile` 3405) returns a registered class that meets the version asked for (`som_version_checked`) or puts the class, file and the initialization function's name (`SOMClassInitFuncName`'s, a program's replacement asked first through `ChainThen::SomFindClassNamed`) in a heap block and calls `SOMLoadModule`:
  when the variable holds the default, `som_module_steps` loads the DLL (`find_dll_path` + `load_dll`) and lists the calls — the pending `_DLL_InitTerm`s, then the exported initialization function or `<Class>NewClass` — in one chain ending `ChainThen::SomClassLoaded` (`som_class_loaded`:
  inits all TRUE, then the class by name); otherwise one guest call of the program's procedure (`inits` = `u32::MAX`: its result must be 0).
  The default `SOMLoadModule` thunk (3085) ends `ChainThen::SomModuleLoaded` (`som_module_loaded`: the handle written).
  `som_var` reads a runtime variable from the data block. `som_printf` calls a program's `SOMOutCharRoutine` once per character in a chain.
- **Warpine's initializer protocol (ADR-0122):**
  `SomRuntime::init_order` lists a class's ancestors once each, post-order (its `direct_init` classes, set by `WrpSomSetDirectInitClasses`, else its parents), the class last; `own_method` gives the `somDefaultInit` / `somDestruct` a class introduced or overrode.
  `som_init_table` writes a class's `somInitInfo` entries once (`SomRuntime::init_tables`, freed with an unloaded class file) and `som_init_ctrl_new` a `somInitCtrl` over it (`WrpSomInitCtrlNew` / `Free`).
  The SDK's `somcdev.h` walks it; an inherited initializer hands over to `WrpSomInitWalk` / `WrpSomDestructWalk`, whose `som_root_walk` chains every own procedure with a cleared block (`ChainThen::SomWalkDone` frees it).
  `SOMObject`'s own `somDefaultInit` / `somDestruct` stay SOM 1.x's.
- **Copy, assign and exceptions (ADR-0122):** `SOMObject`'s copy and assign initializers (3214–3221) call `som_shallow_copy` without a control block.
  `somSetException` / `somExceptionId` / `somExceptionValue` / `somExceptionFree` (3096–3099) use an `Environment`'s first three words (`ENV_MAJOR`, `ENV_EXCEPTION_NAME`, `ENV_EXCEPTION_PARAMS`); `som_exception_free` frees a value from the runtime heap.
  `WrpSomDataExport` (3090) gives a data export's address to programs linked by `lx-link`.
- **The class manager's methods and freeing (ADR-0062):**
  `som_find_via_methods` routes a lookup of an unregistered class through a class manager's own `somLocateClassFile` / `somFindClsInFile` / `somLoadClassFile` (`ChainThen::SomFindInFile`); `som_free_classes` drops a class's records and frees its method table, initializer table and object (`somUnregisterClass`, `somUnloadClassFile`).
  `SomRuntime::out_char` holds each thread's `somSetOutChar` routine (`som_out_routine`).
- **More of the release order (ADR-0072):**
  `som_renew` (the somRenew family, then `som_initialize`, somNew's initialization), `som_nth_method` / `som_write_method_data` (introspection), `SomRuntime::casts` (somCastObj's saved method tables).
- **Dynamic dispatch (ADR-0126):** `som_dispatch.rs`.
  `som_add_method` keeps the apply stub of a `somApplyInfo` (`SOM_APPLY_INFO_MAGIC`) in `SomRuntime::apply` by token, for the introducing class only (`somAddStaticMethod`'s argument, `somStaticMethod_t` word 5, layout 3's word 6).
  `som_apply_chain` calls the stub (`retVal, method, args`) or, for a root thunk, the method with the registry's `argc` words, ending in `ChainThen::SomStoreLast`; `som_va_args` takes a `va_list` in either form (`va_args`:
  the one leading to the target or a `somVaBuf` buffer, `SomRuntime::va_buffers`, which maps each buffer to a `VaBufRecord`:
  capacity, the header holding it, and whether the kernel allocated that header, `som_va_buf` takes "owned" from the record and refuses a header that is not the buffer's own).
  `somDispatchV` / `L` / `A` call the object's own `somDispatch` with a heap scratch word (`ChainThen::SomReturnScratch`).
  `somidl`'s `apply_stub` writes `somAP_<class>_<method>` and `somAI_…` per method (widened reads, a cast only for a promoted scalar).
- **Class objects built by `somBuildClass`** (ADR-0129):
  after the class is built, the chain runs the metaclass's own `somDefaultInit` (when it is not the root thunk) on the class object with a NULL control block, then its `somClassReady`, then the class init function.
- **TypeCodes (ADR-0128):** `som_typecode.rs`.
  `SomRuntime::typecodes` (`TypeCodes`) holds a `TypeCodeRec` per TypeCode (kind, `TcParam`s, union flags, alignment set, constant, owner, the address of its parameter words) and the constants by kind.
  `tc_new` reads `TypeCodeNew`'s words from the stack (the registry handler passes ESP + 4) through `parse_new`, reads the strings with `som_bytes`, takes or copies the child TypeCodes and calls `tc_store`, which writes the `SOMMalloc` block and keeps the record, checking under the lock that no child was taken meanwhile.
  `layout`, `equal` and `text` are pure functions over the records, bounded by `MAX_TC_DEPTH`; `tc_free` frees the tree a TypeCode owns (`owned_tree`).
  The other calls go through `tc_call`.
- **Unloading (ADR-0063):**
  `som_class_ready` appends to `SomRuntime::ready_order`; `som_find_class` notes its length (`first`) and the block's first word holds the module handle (written by Warpine, or by a program's `SOMLoadModule`); `som_class_loaded` maps every class ready since `first` to that module in `SomRuntime::modules`.
  `som_unregister` (3406) drops a class from `by_name`; `som_unload_class_file` (3407) drops every class of the module from `by_name`, `modules`, `ready_order` and `mtabs` (their objects then resolve to `SOM_METHOD_ERROR`) and frees the module with `dos_free_module` or a program's `SOMDeleteModule` (a one-step chain, `ReturnLast`).
- **Unwind tables and the runtime block (ADR-0107):** `DllManager` keeps `unwind_tables` by module key (`module_key_at`:
  a DLL's handle, or `EXE_MODULE_KEY` for the program's objects), dropped with the DLL in `release`; `wrp_register_unwind_tables` / `wrp_deregister_unwind_tables` / `wrp_query_unwind_tables` / `wrp_query_runtime_block` (`warpine_api.rs`) serve WARPINE.7–10.
  `RUNTIME_BLOCK` is `TLM_PAGE + 0x800`, beyond the `TLM_WORDS` `DosAllocThreadLocalMemory` hands out, so it is per thread like them.
- **Module lifecycle (same ADR):**
  `MemoryManager::alloc_reporting` returns the block and how much of it may be stale (a reused free block, or bump memory below `high_water`); `Loader::alloc_zeroed` clears that part and serves `DosAllocMem`, `DosAllocSharedMem` (outside the arena) and a DLL's objects.
  `Loader::find_module_file` resolves a plain name by `find_dll_path`, anything else through `DriveManager::resolve_to_host_path`, whose `HostDirBackend::to_host_path` now goes through `resolve_existing` / `enforce_sandbox`.
  `WrpStartProcess` ends `ChainThen::StartProcess` → `start_inits_done`:
  a 0 from a `_DLL_InitTerm` gives `ChainEnd::Exit(ERROR_INIT_ROUTINE_FAILED)`, which `continue_call_chain` turns into a call of `DosExit(EXIT_PROCESS, …)` (`ORD_DOS_EXIT`) from the chain's return point.
  `dos_free_module` refuses a handle of no loaded module (`ERROR_INVALID_HANDLE`).
- **Names tables (ADR-0062):**
  `LxFile::resident_names` and `nonresident_names` come from `read_name_table` (bounded by the table's size, 1 MB at most); `load_dll` takes exports by name from both.
  `find_dll_path` refuses names that are not `is_plain_module_name`.
- **Tests:**
  `som.rs` (root classes and data, a class built and used, `somDefaultInit` / `somDestruct`, the initializer tables and walks, copy / assign and direct-init classes, exceptions, versions and `SOMClassInitFuncName` in class loading,
  the SDK root IDL's release orders, output and error routines, finding and loading classes, unregistering and unloading, multiple inheritance, metaclasses and derived metaclasses, the heap, `c_format`, bad input),
  `som_typecode.rs` (sizes and alignments as in C, a self-referential struct, ownership, copies and constants, parameters as an `any` and the Bounds exception, malformed calls, too many members), `managers.rs` (pending inits),
  `warpine_api.rs` (the init chain), `lx.rs` (import names, `.DLL` names), `test_som_samples_run_on_the_som_runtime` with `samples/som_test`.

### Drag and drop

`pm_drag.rs` (ADR-0045; between programs ADR-0057, see "One desktop per session" above):
- **Module:** PMDRAG is a built-in module at `PMDRAG_BASE` (21504; `STUB_AREA_SIZE` 22528), its ordinals from Open Watcom's `os2386.lib` (`targets/os2api.def`, registry entries, `api_trace.rs`).
- **Data:** `DragTable` (in `WindowManager::drag`) registers `DRAGINFO` blocks (`DrgAllocDraginfo`, from the memory manager:
  the 20-byte header then 36-byte `DRAGITEM`s) and `DRAGTRANSFER` arrays by address; `info_of_item` maps an item pointer to its block.
  `StrHandles` keeps reference-counted strings, one handle per distinct string.
  `types`, `rmf_pairs` (with the cross-product form), `rmf_has` and `native_rmf` are pure.
- **Starting a drag:**
  the renderer remembers a button-2 press (`DragPress`, with `window_under` at the press) and, once the pointer moves `DRAG_THRESHOLD` pels, arms `SharedState::drag_channel` and posts `WM_BEGINDRAG`.
  A container answers it with `CN_INITDRAG`, a value set on a `VIA_DRAGGABLE` item with `VN_INITDRAG` (both `OwnerCallKind::InitDrag`).
- **The loop:**
  `drg_drag` records a `DragSession` and calls `drag_continue`, which waits on the `DragFeed` (`drag_wait`, waking every 100 ms for `interrupted()`).
  For a move it finds the window under the pointer and returns a chain of `DM_DRAGLEAVE` / `DM_DRAGOVER` sends (`drag_step`:
  the window's procedure, a container's owner with `CN_*` and a `CNRDRAGINFO` block, or none).
  `drag_chain_done` (from `finish_chain`, `ChainThen::Drag`) records the reply, tells the source (`DM_DRAGOVERNOTIFY`), sets the pointer (`drag_feedback`) and continues with `ChainEnd::Next`.
  The release sends `DM_DROP` or `DM_DRAGLEAVE`; `drag_end` clears the session and the feed.
- **Feeding:**
  while `DragChannel::active`, the renderer gives moves (`moved`), releases (`released`) and Esc (`cancel`) to the channel and routes nothing; a release that comes before `DrgDrag` starts stays in the feed until the next button-2 press (`reset_if_idle`).
- **Operation keys (ADR-0068):**
  the renderer reports Ctrl / Shift with every key event (`DragChannel::modifiers`); the channel keeps the `usOperation` they mean (`operation_for`) and stamps it on each fed move and release (`DragFeed::op`), so input that arrived before `DrgDrag` looked keeps its keys.
  `drag_continue` writes it into `DRAGINFO.usOperation` before each `DM_DRAGOVER` and the `DM_DROP`; a change during a drag marks the feed moved, which asks the window again.
- **Files (ADR-0068):**
  `file_draginfo` builds a `DRAGINFO` of `FileItem`s (path split by `split_file_path`; one string handle per distinct text, so `DrgDeleteDraginfoStrHandles` and `discard_draginfo` free them once); `drg_drag_files` builds one and runs `start_drag` with `DragSession::files`, so `drag_end` discards it and returns a BOOL.
  Host drops:
  the renderer (local) or the client's `pump_remote` (an `Input::Drop` from the server, protocol 8) calls `sdl_renderer::host_drop`, which maps host paths through `DriveManager::host_to_os2_path` (canonical paths; outside every drive, or a drive root, left out) and calls `WindowManager::queue_host_drop`:
  the files wait in `DragTable::host_drops` and a `SentKind::HostDrop` goes to the queue of the window under the point (not a disabled frame's).
  The window's thread builds the `DRAGINFO` in `run_sent` (`host_drop_draginfo`, no source window) and makes `DM_DRAGOVER`; `sent_done` → `host_drop_step_done` queues the `DM_DROP` or `DM_DRAGLEAVE` step for the same thread, and discards the `DRAGINFO` after a leave or when no window took part.
  The server collects `DropFile`s between `DropBegin` and `DropComplete` and drops them at the last pointer position (`desktop_events::drop_input` keeps to `MAX_DROP_FILES` / `MAX_DROP_PATH`).
- **The drag image (`pm_dragimage.rs`):**
  `drag_image` reads up to `MAX_DRAG_IMAGES` `DRAGIMAGE`s into `ImageLayer`s (an icon's pels from the pointer manager or the message-box pictograms, a bit map's from `WindowManager::bitmaps`; `DRG_STRETCH` → `stretched`; polygons skipped) and `compose` makes two `PointerImage`s, the hot spot where the offsets start, clipped to `IMAGE_MAX`:
  plain and with the "no" sign (`NO_SIGN_*`).
  `DragTable::image` holds them for the session; `drag_feedback` shows the refused one unless the reply is `DOR_DROP` (a `DrgSetDragPointer` pointer wins over the accepted one).
  What a target sets itself lasts until the pointer leaves it; a target in another program sets it through the desktop server (`WinCall::DragLook`, protocol 51), which takes it from the window's own program only (`speaks_for_itself`).
  `drag_end` drops them.
- **Container target emphasis:**
  `drag_step` asks `container_drag_target` (`pm_container.rs`) for the notification, record and `TargetEmph` (`ordered_spot` places ordered drops between rows) and keeps it in `DragTable::cnr_pending`;
  `container_drag_reply` — after the local over step, or in `sent_done` for a drag from another program — sets `CnrState::target` when the reply is `DOR_DROP` (`set_container_target` repaints); leave, drop and `drag_end` clear it.
  `paint_container_parts` draws it after the records with `CRA_TARGET` outlines.
- **Gestures:** button 2 coming up after `WM_BEGINDRAG` with no drag running posts `WM_ENDDRAG`; `def_window_proc` sends `WM_BEGINDRAG` / `WM_ENDDRAG` / `WM_CONTEXTMENU` to the owner as it does `WM_CHAR`.
- **Lazy drag (ADR-0045, `pm_lazydrag.rs`):** `DragTable::lazy` (`LazyDrag`:
  source, `DRAGINFO`, target, its last reply, the pointer, whether a `DM_DRAGOVER` waits).
  The renderer keeps Ctrl / Shift / Alt from key events (`held_mods`) and gives button 2 to `lazy_drag_button` first (`lazy_button`:
  Alt posts `WM_PICKUP`, a drop key during a lazy drag drops; either swallows the press and its release), and every pointer move to `WindowManager::lazy_drag_moved`, routing it as usual too.
  Each step is a `SentKind::LazyDrag` queued for the window's thread (`queue_lazy`), run through `lazy_drag_step` → `drag_step` and finished by `lazy_drag_step_done` (the reply kept, the latest position asked again; after `DM_DROP`, `DM_DROPNOTIFY` posted to the `DRAGINFO`'s `hwndSource`).
  `DrgDrag` and `DrgLazyDrag` refuse each other; `update_host_pointer` shows `lazy_pointer` (the arrow with a case drawn at its opaque bounds' lower right) while one runs, keeping the pointer the windows set in `DragTable::lazy_restore`.
  Cleanup:
  `WindowManager::destroy_window` calls `lazy_drag_windows_gone` — a destroyed source ends the drag (`DM_DRAGLEAVE` to a target that survives, no `DM_DROPNOTIFY`), a destroyed target is forgotten —, so a thread's end, which destroys its queue's windows, ends it too;
  `DrgFreeDraginfo` and `discard_draginfo` go through `forget_draginfo`, which ends a lazy drag of that `DRAGINFO`, and `DrgReallocDraginfo` moves it to the new one (`lazy_drag_info_moved`).
  The window manager restores `lazy_restore` without the pointers' lock. Containers (2026-12-09):
  `WM_PICKUP` reaches `container_message`, which queues `CN_PICKUP` through `cnr_init_drag` (an `OwnerCallKind::InitDrag` with the `CNRDRAGINIT`); `lazy_drag_step` calls `drag_step` with `lazy` set, so a container's `DM_DROP` becomes `CN_DROPNOTIFY` with a three-word `CNRLAZYDRAGINFO` block (the container as `hwndTarget`).
- **Scripts:**
  `rdrag X1 Y1 X2 Y2` drags with the right button (`gui_script.rs`, `Input::MouseDrag { button, .. }`); `ctrl+rdrag …` holds modifiers until the release (`push_with_mods_until`); `drop X Y PATH` drops a host file (`Input::Drop`).
- **Conversations about files** (`pm_dragfiles.rs`):
  a `#DragFiles` window answers for a `DrgDragFiles` drag, a `#DropFiles` window waits for the files of a drop on a `DrgAcceptDroppedFiles` window.
  Both are object windows of the thread that dragged or was dropped on, and go with the last file:
  by a `WM_CLOSE` to themselves, as the target that just ended the last conversation still uses the `DRAGINFO`.
  What the caller is asked runs as `ChainThen::DragFile`; what it does not answer, because it faulted, fails the file.
- **`PRINTDEST`** (`pm_printdest.rs`): copied with its strings into a block of the session's arena, laid out for both widths, as the sender does not know the receiver's.
- **Tests:**
  `pm_dragfiles.rs`, `pm_printdest.rs`; `pm_dragimage.rs` (layer placement, stacking, the "no" sign, clipping and stretching);
  `pm_drag.rs` (strings, RMF parsing, the data calls, `window_under`, drags over a client, a container and a value set run through their chains, the drag picture's life, target emphasis, the feed, operation keys, file `DRAGINFO`s,
  `DrgDragFiles`, enumeration and reallocation, host drops through their sent steps), `pm_window.rs` (the owner gets the gestures), `proto.rs` / `desktop_events.rs` / `gui_script.rs` (the drop input),
  `samples/pm_drag_test` with a golden picture, `samples/pm_dropfiles_test` (both desktops) with a golden picture.

### File attributes

`file_attrs.rs` and `vfs_hostdir.rs` (ADR-0091):
- **The byte.**
  Hidden, system and archive (`KEPT`) are one byte, in `user.warpine.attr` or `.os2ea/<name>.attr`; `read` / `write` / `apply` / `default_kept` (archived for files, nothing for directories).
  Writing the default removes the byte.
- **The backend:**
  - `status_at` merges the byte into every status (path, handle, find entries, `.` and `..`);
  - `apply_attributes` stores the byte and the read-only bits, unlocking a read-only file for the moment where extended attributes need it;
  - `mark_archived` runs on every open for writing or replacing;
  - `move_sidecars` / `remove_sidecars` run on rename, delete and `delete_dir`, which also clears a folder holding only `.os2ea`;
  - `enforce_sandbox` refuses any path through `.os2ea`, and `find_first` skips it.
- **Copies.** `DriveManager::copy_file` carries EAs and attributes after the data, through the backend trait, so the same code serves one drive and two.
- **Tests:**
  `file_attrs.rs`; `vfs_hostdir.rs` (`hidden_system_and_archive_are_kept`, `attributes_follow_renames_and_sidecars_stay_hidden`, each run with extended attributes and with sidecars); `vfs.rs` (`a_copy_carries_eas_and_attributes`); `samples/attr_test`.

### Extended attribute lists

`ea_list.rs` holds the lists programs pass and get, with no `Loader` (the `fea2_list` fuzz target reads it alone):
`parse_fea2_list` / `parse_gea2_list` (bounded by `cbList` and `MAX_FEA2_LIST` / `MAX_FEA2_ENTRIES`; `Err(offset)` for `oError`), `build_fea2_list` and `build_dena2` (entries padded to four bytes, linked by `oNextEntryOffset`).
- **Targets.** `ea_path` resolves a name; `ea_handle` gives the drive and path a file was opened by (`DriveManager::file_path`, kept in its `FileEntry`), or `None` for a pipe.
- **Calls.** `set_eas` (`stubs.rs`) serves `DosSetPathInfo` / `DosSetFileInfo` level 2; `query_eas` (`doscalls.rs`) serves level 3 of both queries:
  it reads `cbList` first, then that many bytes, builds the whole `FEA2LIST` and writes it only if it fits in the caller's `cbList`.
  `ea_list_size` (level 2's `cbList`) is the length of the list `build_fea2_list` makes, so the two agree.
  `dos_enum_attribute` takes `ENUMEA_REFTYPE_FHANDLE` / `_PATH`.
  `dos_open_with_eas` (DosOpen, DosOpenL and their protected forms) checks the list with `read_set_eas` before opening and applies it (`apply_eas`) when the action is not `FILE_EXISTED`; `write_filefindbuf3_multi` finds each entry's EAs through `DriveManager::find_entry_path` (the search's directory, kept in its `FindEntry`).
- **Tests:**
  `ea_list.rs` (parsing, junk, building back); `stubs.rs` (`set_path_info_level_2_sets_extended_attributes`, `extended_attributes_by_handle_and_bounded_queries`:
  a one-byte-short buffer left untouched, both reference types); `samples/ea_test` + `test_extended_attributes_by_handle_and_path`.

### INF / HLP files (ADR-0132)

`ipf_file.rs` has no `Loader` (the `ipf_file` fuzz target reads it alone): `parse_header` (155 bytes:
`"HSP"`, INF / HLP flag, version, the tables' counts and offsets, the title) and `parse_toc` (each entry through the `u32` offset table at `tocOffsetOffset`; level, hidden, has-children, extended;
an extended entry's flags word and its optional origin, size, style, group and control skipped;
then the `u16` cell indexes and the title), `parse_dictionary` (`dictCount` words from `dictOffset`, each a length byte counting itself), `parse_cell` (through the `u32` table at `cellOffsetOffset`:
a zero byte, the local dictionary's offset and count, the text's length, the text; the local dictionary's `u16` global word indices) and `panel_lines` (ADR-0146; a panel's cells in order:
words, `0xFC` toggling automatic spacing, `0xFE` space, `0xFA` / `0xFD` paragraph and line ends, `0xFF` escape sequences by their size byte; the old `panel_text` is gone).
Every offset is checked against the file.
`panel_lines` follows the escape sequences into `Line`s of `Span`s, its decoded text bounded by `MAX_PANEL_TEXT` (4 MiB; each span and art link counts its overhead and link payload, `LineBuilder::used`) (style bits, links):
a `LineBuilder` keeps the margin, `:nt.`'s margin, the style and the open link; examples (`0x0B` / `0x1A`) start a line and turn automatic spacing off; hidden text (`0x17`–`0x18`) is skipped; `lines_text` renders them with margins as spaces.
`main.rs`'s `--inf-toc` and `--inf-panel` (formatted) print the results.
The layout is Open Watcom's `wipfc` (`bld/wipfc/cpp/header.hpp`, `toc.hpp`, `page.cpp`). Tests:
`ipf_file.rs` (synthetic files, junk), `inf_toc_reads_a_book_compiled_by_wipfc` (compiles `tests/ipf/book.ipf` with the pinned `wipfc`); a local corpus in `doc/references/ipf-corpus/` (gitignored) for hand checks.

### Large files

`FileStatus` holds `file_size` / `file_alloc` as `u64` and `FileLockRange` 64-bit offsets (`fcntl` takes them up to `off_t`'s largest, `off_t_of` in `vfs_hostdir.rs`).
The 32-bit writers take `FileStatus::size32` (saturated); `write_filestatus3l_from_vfs` writes a `FILESTATUS3L`.
`status_room` / `write_status_at_level` serve levels 1, 2, 11 and 12 of both queries (pipes through `pipe_status`), `FindLayout` the four `DosFindFirst` levels, and `read_set_status` levels 1 and 11 of the sets.
The `L` calls (`api_registry.rs`, ordinals 981–989) join a `LONGLONG`'s two stack words with `longlong(lo, hi)`; `seek`, `set_size` and `set_lock_ranges` (with `read_lock_range`, `FILELOCK` or `FILELOCKL`) are shared with the 32-bit calls.
Tests: `stubs.rs` (`large_files_use_64_bit_sizes_offsets_and_locks`, a sparse 5 GB file); `samples/largefile_test` + `test_large_files`.

### Exit codes and signals across processes

`exit_report.rs`, `signals.rs`, `session_threads.rs` (ADR-0090):
- **The pipe.**
  `admit_child` makes an `ExitPipe` per child (`pipe2(O_CLOEXEC)`); `pass_to` names the write end in `WARPINE_EXIT_FD=<fd>:<parent host pid>` and clears its close-on-exec in a `pre_exec` hook; `child_started` keeps the read end in `SharedState::exit_reports` by host pid (`into_read` closes the parent's write end).
- **The child.**
  At start, `main` calls `adopt_from_env`, which believes the value only for a direct child (`getppid`) and a write-only FIFO, and makes the descriptor close-on-exec.
  Every exit path (`vcpu.rs` ×2, `cmd.rs`, `main.rs` ×2, `package_run.rs`) calls `report(code)` before `std::process::exit`.
- **Process trees** (ADR-0090):
  `SharedState::record_live_children` (at `leave_thread_session`) writes the process's running child-table children into the session table `trees` (`TreeLine`, `parse_tree_table` / `format_tree_table`, pruned and bounded);
  `dos_wait_child` with `DCWA_PROCESSTREE` and a pid keeps the child in the table while `ProcessTree::any_alive`, adding each ended member's recorded children (`SessionTables::tree_children`).
  `WinStartApp`'s children get `process_group(0)` (ADR-0093).
- **Reaping.** Every reaping path goes through `SharedState::child_exit_code(host, status)` → `full_code`:
  a 4-byte report whose low byte matches the host status, else the host status, `None` for a host signal. That covers `EXEC_SYNC`, `DosWaitChild` (one loop:
  a pid waits for that child only, with either action;
  pid 0 only for `EXEC_ASYNCRESULT` children, `ProcessManager::wait_any` skipping discarded ones, which are reaped first through `inherit::live_children`, so `ERROR_WAIT_NO_CHILDREN` comes once nothing else is left;
  a bad action or option `ERROR_INVALID_DATA`, `DosCwait` too; `DCWA_PROCESS` / `DCWA_PROCESSTREE` in `constants.rs`), `wait_any`, `WinStartApp`'s poll, CMD's `wait_child` and the `DETACH` reaper; a path without a status removes the entry.
- **Signals.** For an OS/2 pid that is no child, `dos_send_signal_exception` asks `SessionTables::host_of(os2pid)` for the live `p-` record (an `Identity`:
  host pid and start time), and `host_signal::send_to_identity` opens a pidfd, checks the start time and sends.
- **Tests:** unit tests in `exit_report.rs`, `session_threads.rs`; `samples/proc_test` with `test_whole_exit_codes_and_signals_between_processes`.

### Tracking a rectangle

`pm_track.rs` and `track.rs` (ADR-0089):
- **`track.rs`** is pure:
  - `KeyTrack`: the frames' keyboard move and size, re-exported by `gui/frame_track.rs`;
  - `TrackInfo`: the 76-byte `TRACKINFO`;
  - `Tracker`:
    one offset from the start, set by pointer moves (`pointer`) and arrow steps (`step`), applied by `rect` to the `TF_*` edges, then the grid (towards 0), the size limits (one moving edge per axis; a maximum of 0 is no limit) and the boundary (`keep_in` / `keep_touching`), all with saturating arithmetic;
  - `pointer_start`: where `TF_SETPOINTERPOS` puts the pointer.
- **The call:**
  - `win_track_rect` reads the `TRACKINFO`, the button held (`key_state`) and the pointer (`key_state.pointer` less `window_origin(hwnd)`).
  - It captures the pointer: `hwnd`, or for `HWND_DESKTOP` the thread's focus window.
  - It makes a PS for `hwnd` when given none (none for the desktop), draws the outline (`outline_strips`:
    four strips that do not overlap, inverted with `DrawOp::Box` + `Mix::Invert`), records a `TrackSession` in `WindowManager::tracks` (by vCPU), and runs `track_loop`.
- **The loop:**
  - `Loader::take_message` (the body of `next_message`, returning the `OS2Message`) is filtered to `WM_MOUSEMOVE` .. `WM_CHAR`, so other messages stay queued.
  - Pointer coordinates are mapped from the message's window to `hwnd`.
  - A sent message or a hit-test ask marks the session `resuming` and runs through `run_sent` / `hit_test_chain` with `AfterSent::Rerun(890)`.
    The re-run finds the session by `call` (return address, `TRACKINFO`), and anything else on the thread is refused.
  - An interrupted wait does the same, so the call is simply made again.
- **The end:** `track_end` removes the outline and writes `rclTrack`. `finish_track` drops the session, frees Warpine's PS and gives the capture back; `end_thread` calls it for a thread that ends while tracking.
- **`win_show_track_rect`:** finds the session by `hwnd` and counts hides.
- **Tests:**
  - unit tests in `track.rs` and `pm_track.rs`;
  - `samples/pm_track_test` with `gui_pm_track_test_tracks_with_the_pointer_and_the_keyboard`.

### File attributes

`vfs_hostdir.rs`:
- **Read-only:** `mode_for_attributes` maps `FILE_READONLY` to clearing every write bit, and its absence to setting the owner's write bit.
  `requested_permissions` skips directories. `set_file_info` / `set_path_info` apply it after the times.
- **Deleting:** `delete` refuses a read-only regular file with `ACCESS_DENIED`.
- **`DosSetFileMode`** passes a `FILESTATUS3` with 0 / 0 times through the same `set_path_info`.
- **Tests:** `read_only_maps_to_the_write_bits`, `set_path_info_applies_times_and_read_only`, `samples/fileattr_test`.

### HostDirBackend

The backend of an ordinary drive, with a host directory as the volume root. It translates HPFS semantics to Linux filesystem operations:

| HPFS Semantic | Linux Implementation |
|---|---|
| Case-insensitive lookup | Optimistic `stat()` → `readdir()` + `strcasecmp` fallback (WINE's pattern). Optional kernel casefold detection. |
| Extended attributes | `user.os2.*` xattrs (primary) → `.os2ea/` sidecar directory (fallback) |
| File sharing modes | In-memory sharing mode table keyed by inode; checked on open, released on close |
| Byte-range locking | Open-file-description locks (`F_OFD_SETLK`), one owner per handle |
| Long filenames (254 chars) | Native (Linux supports 255) |
| OS/2 wildcard matching | `*`, `?` patterns; `*.*` matches all files (HPFS semantics, unlike FAT where it requires a dot) |
| Directory listing cache | 2-second TTL to avoid repeated `readdir()` for case-insensitive lookup |
| Volume geometry | `statvfs()` on the root directory |
| Sandbox enforcement | Canonicalize + verify prefix stays within volume root |

C: drive is auto-mounted at `~/.local/share/warpine/drive_c/` (via `XDG_DATA_HOME` / `HOME` fallback). The directory is created automatically if absent.

#### Case-Insensitive Path Resolution (detail)

Strategy adopted from WINE's `lookup_unix_name()`:

1. **Optimistic `stat()`** — Try the exact path first. If it succeeds, done. This is the fast path for well-behaved applications that use consistent casing.
2. **`readdir()` fallback** — On `ENOENT`, open the parent directory, enumerate entries with `readdir()`, and compare case-insensitively. Cache the listing to avoid repeated syscalls when multiple lookups hit the same directory.
3. **Kernel casefold (optional)** — Linux 5.2+ ext4 supports per-directory case-insensitive lookup (`EXT4_CASEFOLD_FL`, via `ioctl`).
   Linux 6.13+ tmpfs also supports this. When detected, skip the userspace fallback entirely.
   This feature was developed specifically for WINE/Proton by Collabora and Valve.

Each path component is resolved independently, walking from the volume root to the target.

#### Extended Attributes (detail)

OS/2 EAs are more pervasive than NTFS alternate data streams. The `.TYPE` EA (file type association), `.LONGNAME`, and `.SUBJECT` are common. Many OS/2 applications read and write EAs routinely.

| Backend | Mechanism | Pros | Cons |
|---|---|---|---|
| Linux xattrs | `user.os2.{name}` namespace | Native, atomic, fast | Not all FS support xattrs; size limits vary (ext4: ~4KB per attr) |
| Sidecar files | `.os2ea/{filename}.ea` directory | Works everywhere | Extra I/O, cleanup on rename/delete, atomicity concerns |

Primary: xattrs. Fallback: sidecar (detected by attempting a test `setxattr` on volume root at mount time).

#### File Locking (detail)

OS/2's locks belong to the handle, POSIX's (`F_SETLK`) to the process:
with those, two handles of one process could lock the same range, and closing either dropped every lock of the file.
So Warpine takes open-file-description locks (`F_OFD_SETLK`), which belong to the open file as OS/2's do.
A shared lock, or any lock through a handle opened read-only (on Linux it can hold no write lock; unverified), is a read lock.

### Filesystem Type Reporting

`DosQueryFSInfo` and `DosQueryFSAttach` report the filesystem type to applications. WINE learned that reporting incorrect types breaks apps in both directions:
reporting `UNIXFS` broke apps expecting NTFS, but claiming unsupported features also broke apps.
Warpine reports `HPFS` as the FSD name with **accurate** capability flags — only claim features we actually implement.
`DosQueryFSAttach` fills an `FSQBUFFER2` (`os2/dos.h`):
`iType` `FSAT_LOCALDRV`, the drive's name (`C:`) and the driver's (`HPFS`, or `WAP` for a package's drive), no driver data.
`FSAIL_QUERYNAME` takes the drive from the name; `FSAIL_DRVNUMBER` and `FSAIL_DEVNUMBER` list the drives and the devices by `ulOrdinal`, `ERROR_NO_MORE_ITEMS` after the last.

### Device Name Handling

OS/2 reserved device names are intercepted during path resolution in the `DriveManager`, before reaching any backend:

| OS/2 Device | Handling |
|---|---|
| `NUL` | `/dev/null` |
| `CON` | stdin/stdout (context-dependent) |
| `CLOCK$` | Internal (stub — system clock device) |
| `KBD$` | stdin / KbdCharIn handler |
| `SCREEN$` | stdout / VioWrtTTY handler |

Detected by case-insensitive match (with or without trailing extension). WINE handles the equivalent Windows devices (CON, NUL, PRN, COM1–9, LPT1–9) the same way.

### Sandbox Enforcement

The `HostDirBackend` enforces that all path resolution stays within its volume root:

1. Normalize the path (resolve `.` and `..` components)
2. Canonicalize via `realpath()` (resolves symlinks)
3. Verify the result starts with the volume root prefix
4. Reject with `ERROR_ACCESS_DENIED` (5) if it escapes; a path that cannot be canonicalized, or a new file whose parent does not exist, gets `ERROR_PATH_NOT_FOUND` (3)
5. Use it beneath the root (ADR-0009, `vfs_beneath.rs`): the backend holds the root open (`RootDir`), and opens, folder listings (`read_dir`:
   `fdopendir` on a folder opened beneath, each entry's metadata from an `O_PATH | O_NOFOLLOW` descriptor), copies, renames, deletes and new folders walk the checked path again from it with `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS)`, the last name of a delete, rename or new folder through its parent's descriptor (`unlinkat`, `renameat`, `mkdirat`), never followed.
   A link the host user swapped in after step 3 is refused by the kernel (`EXDEV` / `ELOOP`, reported as `ERROR_ACCESS_DENIED`);
   without `openat2` (Linux before 5.6) a walk with `O_NOFOLLOW` at every name stands in, chosen by a switch on the root (`AtomicBool`, turned off at the first `ENOSYS`;
   tests set it with `set_openat2`), and a link in the middle of a path is refused there too (`ENOTDIR` on a link reported as `EACCES`).
   Statuses go the same way (ADR-0009 amendment):
   `RootDir::node` opens the file beneath the root with `O_PATH` (a link at the last name, or one leaving the drive, refused), and metadata, permissions, times and extended attributes are read and changed through it (`vfs_beneath::{chmod, set_times, get_xattr, set_xattr, remove_xattr, list_xattr}` act on `/proc/self/fd/<n>`, `proc_path`;
   `set_file_info` through the open file's descriptor; `statvfs` is `fstatvfs` on the root).
   The checks themselves walk beneath the root:
   `sandboxed_path` reads the real path back from `/proc/self/fd` after the walk (`RootDir::canonical`) instead of `canonicalize`, and the case lookup (`DirCache`, `resolve_component_case_insensitive`) uses `RootDir::exists` and `RootDir::names` (`OsString`, so `delete_dir` counts a name that is not UTF-8; `find_first` and the case lookup skip such names).
   The drive's helper files — the attribute sidecar (`file_attrs.rs`, `Store::{Xattr(fd), Sidecar(root, host)}`), the EA sidecar (`sidecar_read_eas` / `sidecar_write_eas`) and `.vol_label` — are read and written with `RootDir::read_small` / `write_small` (`O_NOFOLLOW | O_NONBLOCK`, regular files only, capped:
   1 byte, 64 KB then `ERROR_DISK_FULL`, 255 bytes) and their folders made with `ensure_dir`, which refuses a link in a folder's place; an EA sidecar that cannot be read fails the change, an EA value over 65,535 bytes is `ERROR_EA_LIST_INCONSISTENT`, and a drive's root keeps no sidecar (its sidecar folder would lie outside the drive).
   `HostDirBackend::copy` passes the real paths of source and target (`sandboxed_path`), as `open` does, so a link inside the drive is copied from or onto its target; `RootDir::copy` checks the target is a regular file before truncating it and refuses a copy of a file onto itself.
   Still by name:
   the checked host paths `VfsBackend::to_host_path` / `to_host_path_for_create` hand to other modules (DLL loading, help and message files, the profiles).

A file that does not exist yet is resolved through its parent directory (`resolve_for_create`), which must exist and canonicalize inside the root; a name that exists in another case is that entry, so names stay unique without regard to case (ADR-0079).
The directory cache re-reads a directory when its fresh listing lacks a name, so files made outside the backend are found at once.
A name that is a dangling symbolic link is refused with `ERROR_ACCESS_DENIED` (5): creating it would place the file at the link's target.
The built-in CMD.EXE resolves its redirection targets the same way (`DriveManager::resolve_new_host_path`, ADR-0075).

WINE explicitly does *not* sandbox (`"Wine is NOT a sandbox"`).
Warpine's isolated-directory model provides real containment with minimal complexity — OS/2 applications expect to operate within discrete drive boundaries, so isolation is both correct and secure.

### The Landlock sandbox (ADR-0111)

Behind the VFS's own checks, the kernel confines each Warpine process (`src/sandbox.rs`):
- `main.rs` calls `confine` in every role right after the loader joins the session (a program, CMD.EXE headless and windowed), before any guest code runs.
  `commands.rs` confines the desktop server, the bus server, the input service and the graphics process at their start, and gives the process keeper its system-call filter; the launchers, the package starter and the service manager stay unconfined, as what they start confines itself.
  Landlock is inherited, so children start confined.
  So the package starter starts the desktop server, the message bus and the graphics processes (`package_starter::start_desktop`, `start_bus`, `start_graphics`); only when it does not serve this program (`package_starter::serves`) does the program start them, and its policy then has the display, the GPU and the runtime directory.
- `sandbox::policy` grants:
  - connecting to the sockets of `Policy::connect`, from `CONNECT_ABI` (9) on: a new host service a process talks to goes in there;
  - every right on each drive's host directory (read only for a read-only drive), the session's directories (`sandbox::Session`, which `main.rs`'s `session_dirs` makes first), the devices of its kind of process, `crash_dump::crash_dir()`, and the directories of `WARPINE_DESKTOP_LOG` and a GUI script's dumps;
  - reading on the system's directories, the program's own directory and file, the GUI script, and `.Xauthority` / `.icons` / `.local/share/icons` / `.config/pulse` in the home directory;
  - for a package's process less (ADR-0165):
    of `/dev` only `PACKAGE_DEVICES` (`/dev/kvm`, `null`, `zero`, `full`, `random`, `urandom`, `tty`), with `/dev/snd` and `/dev/shm` for the `sound` grant and `/dev/dri` and `/dev/shm` for a display of its own (`WARPINE_DESKTOP=local`);
    of `/run` only the file `/etc/resolv.conf` leads to (`resolver_file`); `.Xauthority`, `$XAUTHORITY` and the cursor themes only with a display of its own, `.config/pulse` only with sound (`keep_from_sound`).
    The namespace plan binds the same paths;
  - executing Warpine's binary and the library directories.

  A rule for a single file gets file rights only (else the ruleset is only partly enforced), and paths that do not exist are left out.
- `WARPINE_SANDBOX=off` skips it; a kernel without Landlock logs a warning.
  `warpine --sandbox-check [connect:|write:]<path> [role]` confines like a program with no drives, or as the role, and prints whether `path` is readable, a socket it may connect to, or writable (`the_sandbox_keeps_the_home_directory_out_of_reach`, `a_confined_process_reaches_only_its_own_sockets`).

**The system-call filter** (ADR-0124, `src/syscall_filter.rs`):
`sandbox::confine_process` takes a `syscall_filter::Role` (`Guest` for programs and CMD.EXE, `DesktopServer`, `BusServer`, `InputService` and `ProcessKeeper`, which are refused sockets too, as the graphics process is; the bus server connects nowhere; the keeper having no Landlock domain (ADR-0231)) and, after Landlock, calls `filter_syscalls`, which installs `syscall_filter::program(role)` with `seccompiler::apply_filter_all_threads` (`TSYNC`).
The program is hand-written classic BPF:
the architecture must be x86-64 and the number below the x32 bit (else `KILL_PROCESS`); each call of `DENIED` (and `DENIED_DESKTOP_SERVER`) returns `ERRNO(EPERM)`;
a package's second filter (`network_program`) allows `socket` only for `AF_UNIX` with `network = "none"` (netlink, `AF_VSOCK`, packet and the other families get `EPERM`) and refuses `listen` and `AF_VSOCK` with `client`;
`clone3` returns `ENOSYS`; a `clone` block refuses the `CLONE_NEW*` flags; an `ioctl` block refuses `TIOCSTI` / `TIOCLINUX` and, in the server, every request of type 0xAE (KVM); everything else is allowed.
The module forbids unsafe code; its tests run the program in a small BPF interpreter.
`warpine --syscall-check guest|desktop-server|bus-server|input-service|process-keeper|gpu` installs a role's filter and prints the `Seccomp:` / `Seccomp_filters:` lines of `/proc/self/status` and whether a thread and a process start (`the_syscall_filter_is_installed_per_role`).
A denied call a library needs shows up as an `EPERM` from it: run with `WARPINE_SANDBOX=off` to confirm, then revisit the list.

**On a real desktop** CI sees only SDL's dummy drivers.
`ci/check_desktop.sh`, run in a desktop session, starts four samples (a PM window, PM sound, a VIO window, VIO sound:
`pm_bench`, `pm_audio_test`, `hello`, `audio_test`) and a Workplace Shell session (`wps-shell`, ADR-0162:
`WPSHELL.EXE` and `wps_shell_test` built by GCC into `target/desktop-check/wps`, run with drive C and the pipes in a directory of their own; the program's object calls go to the shell, which opens a Settings view, and `WPSHELL /Q` stops it;
its marker is the program's end line, and the shell's log must show the view opened and the shell stopped) on the session's real display and sound, each once confined and once with `WARPINE_SANDBOX=off`, every run ended by a GUI script with standard input empty;
the VIO samples run under a pseudo-terminal (util-linux `script`), as a VIO program opens its window only when standard output is a terminal.
A check passes when the confined run reaches its marker (the sample's end line; for the VIO ones, whose output goes to the window, the window and the sound device opening) without `FAIL` lines, with the open run's exit code, uses the same SDL drivers (Warpine logs them at `info`:
`SDL video driver …` from the PM, VIO and desktop-server windows, `SDL audio driver …`) and has no warning the open run lacks; with `strace` installed it also lists the calls only the confined run had refused (`EACCES` / `EPERM`).
The report is `target/desktop-check/summary.txt`; `ci/check_desktop.sh wps-shell …` runs only the checks named. Refusals known and kept (ADR-0111 addendum:
the GPU drivers' shader caches, `/proc/self/task/<tid>/comm`) are counted as expected, not as differences.
`sandbox::turn_off_shader_caches`, first in `main`, runs a confined process again with `SHADER_CACHES_OFF` (`__GL_SHADER_DISK_CACHE=0`, `MESA_SHADER_CACHE_DISABLE=true`) when they are missing, so the drivers do not try their caches (`a_confined_process_runs_with_the_shader_caches_off` reads `/proc/<pid>/environ`).

**Screenshots** (`CHECK_SHOTS=1`, 2026-12-11):
a process cannot see that its window is blank when the driver says every frame was drawn and presented (NVIDIA's own driver without its device files did; reading the renderer's pixels back and `SDL_RenderPresent`'s result both looked right).
So for each windowed check (`SHOT_AT`:
`pm-window`, `pkg-local` at 3.5 s, `vio-window` at 2 s) `run` takes a screenshot of the active window with KDE's `spectacle -b -n -a` while the sample runs, open and confined.
The comparison counts each picture's colours (`magick … %k`) and flags "a blank window when confined" (`blank_window`:
the open one above 8 colours, the confined one at most 4 or under a twentieth of them). Without `spectacle` the check says so and takes none.

**The session's cgroup** (ADR-0116, `src/cgroup.rs`): `main.rs` calls `cgroup::enter_session_scope` before the program path starts anything.
A process without `WARPINE_PPID` (a session's first) runs `busctl --user call … StartTransientUnit` for `warpine-session-<pid>.scope` with its own PID, `MemoryMax`, `TasksMax` and `CollectMode=inactive-or-failed`, then waits up to 500 ms for `/proc/self/cgroup` to name the scope.
It does not move when a cgroup on its path below the user manager's `app.slice` has tighter limits than the scope's (`would_escape_limits`):
the tests run under the hook's scope and stay in it. `busctl` failing (no user manager) logs a warning; `WARPINE_CGROUP=off` skips it all.

### The package starter (ADR-0200)

`src/package_starter/`: `request.rs` reads a relay's request packet by packet (`Reader::push`:
arguments, the first a `.WAP` host path; variables from `passed_on_vars`, a Warpine parent's only; descriptors with their numbers below 1024; the package's descriptor; `G` with the process group last) and the answers (`S`, `N`, `X`) and forwarded signals (`K`), pure and shared with the fuzz target `package_starter`.
`mod.rs`:
`hold` (called by `main.rs`'s `confine` through `hold_package_starter` in a program the host started, unless namespaces or the sandbox are off) connects to `package-starter.sock` in the services directory, starting `warpine --package-starter <dir>` first when none answers, and keeps the connection (`H`) for the process's life;
`run_helper` takes `package-starter.lock`, listens, serves each connection on a thread (`serve` → `start`:
the package path's device and inode against the relay's `O_PATH` descriptor, the descriptors moved above every target and `dup2`ed into place in `pre_exec`, `setpgid` to the relay's group, the helper's own environment without `PROCESS_ENV`, the passed-on variables and `WARPINE_STARTED_CONFINED`, then the relay's; `run`:
a pidfd, signals passed on with `ProcessHandle::pass_on` (the relay reads them from a `signalfd`, so that they stay blocked, by which `ProcessHandle::takes` knows it), `SIGKILL` when the relay's connection closes, `X` with the wait status) and ends `IDLE` (5 s) after nothing is held or running;
`hand_over` (called at the top of `run_package` when `namespace::started_confined()`, namespaces wanted, the sandbox on and no `--gdb`) sends the request, blocks `host_signal::passed_on_signals()` and forwards them with `sigtimedwait` while a thread waits for `X`, then ends the same way (`end_as`:
the exit code, or the signal re-raised). Tests:
`request.rs`'s units, `a_package_started_by_a_confined_program_runs_in_its_namespaces` (exit code 7 through CMD.EXE, a mount namespace not the test's, the relay killed ends the package) and `…_runs_without_namespaces` (`WARPINE_PACKAGE_STARTER=off`).

Inside a package's namespaces the socket is out of reach.
There `hand_over` asks over the process's link to the package's anchor (`take_link`, first thing in `main`; `link_for_child`, given to each child by `inherit::admit_child`; `relay_through_anchor`).
`Anchor` serves each link on a thread, makes the relay's connection and brings it to the helper with the restrictions `inherit::restrictions` names (`FOR_PACKAGE`; `for_package`, `hold_to`); a request from inside may name only `passed_on_from_inside`.
`inherit::narrow` holds the started package's grants to its starter's. Tests:
`a_packages_request_is_held_to_what_its_anchor_says`, `a_request_from_inside_names_nothing_that_widens`, `a_package_passes_its_limits_on_and_may_end_first`, and `a_package_starts_an_unsigned_one_only_when_the_user_allowed_it`, which runs with and without namespaces.

### Namespaces for packages (ADR-0169, step 1)

By default (not with `WARPINE_NAMESPACES=off` or `WARPINE_SANDBOX=off`, nor under `--gdb`), `run_package` stops just before it would confine itself:
it has read the package, made its data folder and opened its bus and desktop links outside.
It then runs itself again (`namespace::run_inside`, `WARPINE_IN_NAMESPACE=1`) and waits as the package's anchor, returning the inner process's exit code.
The child's `pre_exec` (`namespace::enter`) enters new user and mount namespaces and builds its root from `namespace::plan`:
every path of the package's Landlock policy bound at the same path (read only where the policy only reads), the session directory, the services directory read only, the package's empty mount folder, a private `/tmp` and a private runtime directory.
Everything `enter` uses is prepared before the fork (`namespace::prepare`), as only system calls are safe there.
The inner process runs `run_package` from the start, inside, and confines itself as before.
When `pre_exec` fails (no unprivileged user namespaces; a confined parent, whose seccomp filter refuses the namespace flags), the spawn fails and the package runs without namespaces, with one warning.
Step 4 adds the desktop's sockets by grant (`namespace::desktop_sockets`) and, for `network = "none"`, an empty network namespace; the anchor passes the inner process a bus link (`WARPINE_BUS_FD`), as the broker's abstract address is out of reach there.
Off by default until `ci/check_desktop.sh`'s `pkg-audio` and `pkg-local` checks pass on real desktops.

---

## Module Structure

Every module is listed by layer in [`architecture/layers.toml`](architecture/layers.toml), which the architecture diagram is drawn from; `cargo test --bin gen_arch` fails when one is missing there.
What a module does is said in the comment at its head. `src/` has:

| Folder | Holds |
|---|---|
| `src/*.rs` | `main.rs` (the command line, running a program, the start of its threads), `commands.rs` (`warpine --SWITCH`: the user's commands and the roles of Warpine's own processes; a new switch joins `COMMANDS` in `settings/start.rs` too), `package_run.rs` (starting a package) and what confines a process: `sandbox.rs`, `syscall_filter.rs`, `cgroup.rs`, `namespace.rs`; the login session, host menu entries, package signatures and grants |
| `lx/` | the LX format: headers, objects, fixups, the WE extension |
| `loader/` | the virtual machine, a program's memory and threads, and the API calls: a module per API family (`pm_*` for Presentation Manager, `vio*` / `kbd*` / `moucalls` for text programs, `som*`, `tcpip*`, `vfs*`), the WE call boundary (`we_*`) |
| `gui/` | the renderer, compositors, fonts, scripted sessions, sound, and the desktop server's own part |
| `desktop/` | the desktop server's protocol and session state (ADR-0052, 0224) |
| `keeper/` | the process keeper: which processes are the session's, and ending one (ADR-0231) |
| `input/` | input methods: the service, its messages, the user's choice (ADR-0215) |
| `gpu/` | the graphics process: Vulkan, OpenGL (`gl/`), OpenGL ES (`gles/`) (ADR-0217) |
| `bus/`, `hostbus/` | Warpine's message bus (ADR-0166); the client of the host's session bus (ADR-0171) |
| `services/`, `package_starter/` | the session's service manager (ADR-0186); the helper that starts packages for packages (ADR-0200) |
| `wap/` | `.WAP` packages: archive, manifest, signatures (ADR-0165, 0226) |
| `settings/` | the host settings and their table (ADR-0225) |
| `somidl/`, `bin/` | the SDK's tools and the generators |

In `loader/`, these come first:
`mod.rs` (`Loader`, `SharedState`, the lock levels), `vcpu.rs` (the VMEXIT loop), `lx_loader.rs` (an executable into guest memory), `descriptors.rs` (GDT, IDT, imports), `constants.rs` (addresses, messages, ordinal bases), `api_registry.rs` and `api_dispatch.rs` (a call's way to its handler), `managers.rs` (memory, pipe handles), `pm_types.rs` (windows, classes, presentation spaces).
`build.rs` makes the Unifont glyph tables.

---

## Adding a New API

To add a new OS/2 API call:

1. **Find the ordinal** — Look up the API's ordinal number in `doc/os2_ordinals.md` or OS/2 documentation.

2. **Add the handler method** — In the appropriate file (`doscalls.rs`, the PM module of its subject, `pm_gpi.rs`, `viocalls.rs`, `kbdcalls.rs`, or `stubs.rs`), add a method on `impl Loader`:
   ```rust
   pub fn dos_my_new_api(&self, param1: u32, param2: u32) -> u32 {
       // Read additional args from guest memory if needed
       // Implement the API logic
       // Return the OS/2 error code (0 = NO_ERROR)
       0
   }
   ```

3. **Wire up the dispatch** — The dispatch path depends on the subsystem:

   - **DOSCALLS / QUECALLS**: `api_registry.rs` contains a **static sorted table** of `ApiEntry` records. Add a new entry to the table in ascending ordinal order.
     The table is binary-searched at dispatch time; no match arm needed in `api_dispatch.rs` for most cases.
     For subsystem handlers that need special argument extraction (VIO, KBD, PMWIN, PMGPI, etc.), add a match arm in the appropriate `handle_*_calls()` function in `api_dispatch.rs`.

   - **VIOCALLS / KBDCALLS**: add a match arm in `handle_viocalls()` or `handle_kbdcalls()`, and add the ordinal's stack-byte count to `viocalls_arg_bytes()` / `kbdcalls_arg_bytes()`.

   - **PMWIN / PMGPI**: add a match arm in `handle_pmwin_call()` or `handle_pmgpi_call()`.

   ```rust
   // Example: VIOCALLS arm
   // VioMyFunc(pArg, hvio) → ESP+4=hvio, +8=pArg
   99 => self.vio_my_func(read_stack(8), read_stack(4)),
   ```

4. **Add a named constant** — If the ordinal is used elsewhere, add it to `constants.rs`.
   Message numbers, flags, error codes and other values that have a toolkit `#define` keep the toolkit's name and value — copy them from the header (`vendor/watcom/h/os2/*.h`), never from memory.
   The unit test `constants_match_toolkit_headers` compares every integer `const` in `src/` whose name is a toolkit `#define` with the header value (it runs when the Open Watcom headers are installed); a constant that shares a name but means something else goes in its `NOT_TOOLKIT` list.

5. **Test** — Build with `cargo build`, run with an OS/2 binary that uses the API, verify with `RUST_LOG=debug`.

Key conventions:
- **DOSCALLS** arguments follow `_System` calling convention: first arg at `ESP+4`, second at `ESP+8`, etc.
- **VIOCALLS / KBDCALLS** use **Pascal** calling convention: arguments are pushed left-to-right, so the **last** argument is at `ESP+4` and the **first** is at the highest offset.
- Return OS/2 error codes in EAX (0 = success). Common codes: 2 = FILE_NOT_FOUND, 5 = ACCESS_DENIED, 6 = INVALID_HANDLE, 87 = INVALID_PARAMETER.
- For PM APIs that need to invoke guest code, return `ApiResult::Callback` instead of `ApiResult::Normal`.
- Use `guest_read`/`guest_write` for all guest memory access — never dereference raw guest pointers without bounds checking.

---

## Debugging

Warpine uses the `tracing` crate. `RUST_LOG` controls verbosity; `WARPINE_TRACE` selects the output format:

```bash
# Full debug output — shows every API call, arguments, and return values
RUST_LOG=debug cargo run -- samples/pm_demo/pm_demo.exe

# strace-like compact one-line-per-call format
WARPINE_TRACE=strace RUST_LOG=debug cargo run -- samples/hello/hello.exe

# JSON Lines (machine-readable, for tooling/analysis)
WARPINE_TRACE=json RUST_LOG=debug cargo run -- samples/hello/hello.exe

# Info level — shows high-level milestones (parse, load, entry point)
RUST_LOG=info cargo run -- samples/pm_demo/pm_demo.exe

# Filter to a specific module
RUST_LOG=warpine::loader=debug cargo run -- samples/hello/hello.exe
RUST_LOG=warpine::gui=debug cargo run -- samples/pm_demo/pm_demo.exe
```

`WARPINE_TRACE` values:
- (unset) — default `tracing-subscriber` format with spans and timestamps
- `strace` — compact `syscall(args) = retval` lines, one per API call
- `json` — JSON Lines; each line is a self-contained record for log ingestion tools

### What debug output shows

At **debug** level, each intercepted API call is logged with its vCPU ID, function name, arguments, and return value. For example:

```
[VCPU 0] DosOpen("CONFIG.SYS", ...) = 0
[VCPU 0] WinSetWindowPos hwnd=4096 x=100 y=100 cx=400 cy=300 fl=0x002B
[GUI] Resized window 4096 to 400x300
[GUI] Moved window 4096 to (100, 100)
```

This is the primary way to diagnose issues — if an OS/2 app misbehaves, the debug log shows exactly which API calls were made, in what order, and what was returned.

### Common debugging scenarios

| Symptom | What to check |
|---|---|
| App crashes immediately | Look for unhandled ordinals: `WARN ... unimplemented DOSCALLS ordinal ...` |
| Window doesn't appear | Check for `WinCreateStdWindow`, `WinSetWindowPos` with `SWP_SHOW`, and `[GUI] Created window` in logs |
| App hangs | Check if a blocking call (`WinGetMsg`, `DosWaitEventSem`, `DosReadQueue`) is waiting indefinitely |
| Drawing issues | Look for `GpiSetColor`, `GpiBox`, `GpiLine`, `GpiCharStringAt` calls and verify coordinates |
| Import resolution errors | Look for `WARN ... unresolved import` during loading |

### Rust backtrace

For panics, enable the full backtrace:

```bash
RUST_BACKTRACE=1 cargo run -- samples/pm_demo/pm_demo.exe
RUST_BACKTRACE=full cargo run -- samples/pm_demo/pm_demo.exe  # with full symbol info
```

---

## Developer Tooling

### Helper scripts

Small tools for steps that come up in every change. Each prints a short summary and keeps the full output in a log whose path it names.

| Script | Use |
|---|---|
| `samples/build_we.sh [-B] [--apps] [sample...]` | Builds every sample that has a WE build (a Makefile using the `OS2_WE_` variables, or a `we.mk`) and, with no sample named or with `--apps`, the applications as WE programs. Only failures are printed. `-B` rebuilds everything, which shows what a changed header breaks. Needs `lx_link`, `os2rc`, `somidl` and `os2msg` built, and `make -C sdk we`. |
| `tools/quiet.sh COMMAND...` | Runs a build command and prints only its error and warning lines, then `ok` or `FAILED`. A flag such as `-Werror` in an echoed command line is not shown. |
| `tools/run_sample.sh [-t SECONDS] [-v] PROGRAM [ARGUMENT...]` | Runs a sample on SDL's dummy driver under a timeout (30 s). Prints the number of ok lines, each line with `FAIL` or `skip`, the last line and the exit code, then waits up to 20 s for the session's servers to end and reports the Warpine processes the run left. It stops no process. Exit code 1 for a `FAIL` line or a timeout. |
| `tools/layout.sh TYPE...` | A structure's field offsets, size and alignment as the C SDK declares it, for a 32-bit program and a WE program side by side, from clang's record layout. Fields whose offsets differ are marked. `LAYOUT_INCLUDES` adds headers beside `os2.h`. |
| `ci/gen.sh [check\|write\|render]` | The generators' checks, one line each (`gen_api check`, `validate-doc`, `check-headers`, `check-marks`, `check-record`, `check-we-calls`, `check-rust-sys`; `gen_arch check`). `write` first regenerates `we_calls.rs`, the Rust bindings (after a header changes), the manual's list of marks and what is new in `api_record.txt`; `render` also renders the architecture diagram and the compatibility chart. |
| `tools/test_counts.sh [--check\|--write]` | Lists the tests without running them and prints the counts. `--check` fails when `CLAUDE.md`'s line differs, `--write` rewrites it; both list the lines of `README.md` and `doc/*.md` that still name the old totals, to be corrected by hand. |
| `tools/doc_lines.py [--check] FILE.md…` | Breaks a document's long lines where a sentence ends, so that a search shows a sentence and not a page. The rendered page stays the same; tables, code and generated parts are left alone. |
| `python3 tools/patch.py SPEC.py [--dry-run]` | Applies the replacements a spec names (`sub(path, old, new, count=1)`, `insert_after`, `insert_before`), all of them or none: when one text is not found as often as expected, no file is written. |
| `tools/old_data.sh TAG` | Builds a release from its tag, uses it as a user would, and keeps what is then on the disk in `tests/old_data/TAG.tar.gz` (committed, never made again; ADR-0252). `tests/integration/old_data.rs` opens it with today's Warpine. Do it after a release that changed a kept format. |
| `tools/old_programs.sh TAG` | Builds a few samples with a release's own SDK, from its tag, into `tests/old_programs/TAG` (committed, never built again). `old_programs_still_run` runs them; a new folder needs its table in `tests/integration/old_programs.rs`. Do it after a release that others may have built programs with, from 1.0.0 on after each minor one. |

### Building guests: command lines

What a program outside `sdk/os2.mk` needs; the SDK's make files do the same.

- **Rust guests:**
  `crates/` (`warpine-os2-sys` / `-rt` / `warpine-os2`) are outside the workspace and pin `nightly-2026-11-15` for the build only; edition 2024 everywhere.
  Linker: `cargo build --bin lx_link && cp target/debug/lx_link ~/.cargo/bin/lx-link`. Build in `samples/rust_hello`:
  `cargo build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec --target ../../targets/i686-warpine-os2.json` (WE:
  `x86_64-warpine-we.json`, `samples/rust_we_hello`). `warpine-os2-sys`'s bindings are generated for both widths (`gen_api gen-rust-sys`).
- **C from GCC / clang** (ADR-0095): freestanding i386 ELF (`-m32 -ffreestanding -fno-pic`) linked by `lx-link`; it refuses PIC and undefined symbols.
- **Tools:**
  `os2rc` (resources, byte-identical to `wrc -zm`, ADR-0099), `somidl` (SOM bindings, `-s h,ih | xh,xih | bus | ir`, ADR-0122; shares the preprocessor `src/cpp.rs` with `os2rc`), `os2msg` (Warpine's own `.msg` format, ADR-0105), `wap` (packages, ADR-0165; `src/wap/` shared with the fuzz targets via `#[path]`).
- **DLLs:** `lx-link --dll --export A,B.2 [--initinstance --terminstance] $(OS2_DLL0) objs libos2c.a -o x.dll`. Other flags: `--utf8` (codepage 1208, ADR-0184), `--exepack 1|2` / `--repack` (ADR-0176), `--stack SIZE`.
- **C++** (ADR-0103): `$(OS2_CXX) $(OS2_CXXFLAGS)`, `$(OS2_LIBCXX)` before `$(OS2_LIBC)` (WE: the `OS2_WE_` variables); `samples/cxx_test`.
  Exceptions pass between a program and its DLLs (ADR-0107) and through Warpine's calls into a program (ADR-0207, `samples/cxx_callback_test`):
  `callback_leave.rs`'s `leave_of` decides each kind of call, and a new chain ending does not compile until it is decided there. libc++ 19.1.7:
  `./vendor/setup_libcxx.sh`, `$(OS2_STDCXXFLAGS)`, `$(OS2_LIBSTDCXX)` before `$(OS2_LIBCXX)` (`samples/libcxx_test`).
- **Debugging** (ADR-0102, 0104):
  `-g` objects make `lx-link` write `<output>.dbg`; `warpine --gdb unix:PATH prog.exe`, then GDB's `symbol-file prog.dbg` and `target remote PATH` (a TCP port only with `WARPINE_GDB_TCP=1`); `samples/c_gdb_test`.
  Works for WE too.
- **WE programs:** `lx-link --we [--dll] [--cpu-level 1-4]` links x86-64 objects (`-m64 -fno-pic -mcmodel=small`):
  `$(CC) $(OS2_WE_CFLAGS)`, then `lx-link --we --gc-sections $(OS2_WE_CRT0) objs $(OS2_WE_LIBC) -o x.exe` (`make -C sdk we`; `samples/we_hello`).
  `ULONG` stays 32-bit, the `_PTR` types are pointer-sized (ADR-0214:
  `ULONG_PTR` is `ULONG`'s own type in i386 code; a thread's parameter and an item's handle are `ULONG_PTR`s). WE DLLs: `$(OS2_WE_DLL0)` (ADR-0198).
  No 32-bit DLLs in a WE process, no SO32DLL / TCP32DLL (TCPIP64 instead, ADR-0181).
- **Other pinned inputs:** `./vendor/setup_ported.sh` (bitwiseworks' packages for `ported_libcn_tools_load`), `./vendor/setup_compilers.sh` (pinned GCC / clang: `CC_CMD=vendor/pinned/gcc OUT_TAG=gcc-pinned samples/build_sdk.sh gcc`).

### WE: thread-local storage

ADR-0248, addendum 2027-01-01; `src/lx/we.rs` (the extension's two fields), `bin/lx_link` (sections, relocations, table, fixups), `loader/we_tls.rs`.

- **`lx-link`** puts `.tdata` and `.tbss` into an object of their own, a read-only picture of the block's first contents.
  In a program it writes the distances from FS itself; in a DLL they are fixups of two sources of WE's own, 4 and 8 bytes. `GOTTPOFF` and `GOTPCREL` get a small table; no instruction is rewritten.
- **`ThreadLocals`** (`SharedState::thread_locals`, a leaf lock but for `module_loads`) keeps the version the process runs by and each module's place below FS.
  A thread's area is made with its stack and freed with it. Loading a DLL places its block, and fills it in every thread there is, before the load returns.
- **Nothing is read back** from an area: the program can write it. The TIB is found from the thread's own record.
- **In the C library** `errno` is such a variable for WE programs; `setjmp`, `longjmp` and the unwinder take the handler chain and the stack's limits from the TIB at `%fs:8`.

### WE: how each module takes its pointers

The contract is the reference manual's *The WE Platform*; the decisions are ADR-0213, 0214 and 0210.

- **The call boundary** is `loader/we_exec.rs`: System V arguments through the same thunks, in long mode (thread set-up, 64-bit TIB / PIB, exception frames:
  `we_thread.rs`), only the calls of the generated `WE_CALLS` (1003 rows).
  `route` gives each call its one route, `reach` how far it reaches past 4 GB (`REACH_COUNTS`, pinned by a test; `PARTLY` is empty; both change only by decision).
  Argument shaping is `we_args.rs`, structure layouts and conversion `we_structs.rs` (both fuzzed), which call converts what `we_convert.rs` (`STRUCT_CALLS`, `POINTEES`).
- **Memory past 4 GB:**
  `DosAllocMem(OBJ_ANY)` gives the pool's window (2.75 GB at `WE_HIGH_BASE`, ADR-0187; `we_lower` / `we_raise`), and the reservation area when the pool has no room (`alloc_any`, ADR-0213);
  `DosAllocMem(WRP_OBJ_AREA)`, Warpine's own flag, the area alone, at 512 GB (`we_ext.rs`, ADR-0210;
  frames on first touch, 3 GB of them or what the host's `[high-memory] frames` allows, to 512 GB and as far as the machine's physical addresses go (`frames_within`), in 4 GB regions `frames_for` adds at a commit;
  a run of frames ends where a region starts, `starts_region`; where they pass 36 bits the vCPU's CPUID names the width they need, `we_phys_bits`, ADR-0242).
  One object of 4 GB or more: `WrpAllocMem` / `WrpSetMem` / `WrpQueryMem` (WARPINE.48–50, `samples/we_big_test`), in the area only.
- **Handlers take pointers at the program's width** (ADR-0213):
  one handler for both widths takes `guest_ptr::GuestPtr`s, made only at the call boundary, and reaches memory through `read_at` / `write_bytes_at` / `string_cp_at` … or `through_low`.
  A pointer that is no memory is `guest_ptr::NO_MEMORY`, failed by the handler as one below 4 GB.
  - By module:
    DOSCALLS, QUECALLS, NLS, MSG, UCONV natively (`we_native.rs`'s `WE_NATIVE`); TCPIP64; VIO / KBD / MOU through copies (`we_sub.rs`);
    PMWIN's calls (`we_pm.rs`'s `PM_WHOLE`, `we_exec::pointer`) and messages (`with_builtin_mparams` / `message_pointer`; structures read where the program has them);
    PMGPI, the registry's PM modules and WARPINE through copies by `we_sized.rs`'s lengths (a new call there needs its pointers' lengths); SOM and the bus calls through stand-ins (`we_exec::aliased`, `som_at` / `bus_at`).
  - Values a control keeps for the program (a list box or menu item's handle, a notebook page's data; ADR-0214) are never followed:
    `with_builtin_message` asks `value_mparams` which parameter is one, the handler takes it with `we_exec::message_value` and gives it back with `note_whole_result`.
    A new such message joins `value_mparams`.
  - Kept pointers are stand-ins (`we_alias.rs`; a window pointer is kept whole), released when their keeper goes (`Keeper`:
    the window a message went to, `with_builtin_message`; `we_exec::CALL_KEEPERS`; a freed SOM object; a SOM or bus call's own, `CallStandIns`, but what `SomRuntime::keeps` finds:
    a new SOM table keeping a program's pointer joins it and `forget_words`) or the area memory they name is freed; a pointer only followed takes none (`ptr_at`).
    Limits left on area memory (the manual's *Where a call's memory may lie*):
    65536 stand-ins, those with no keeper known (the standard dialogs' structures) kept until their memory is freed; copies of at most 1 MB a buffer, which data and rooms for answers no longer meet (`we_native::room`, `we_sized.rs`'s `Room`), PMGPI's arrays do; two answers into one place refused.
- **Its tests:**
  `samples/we_places` makes each converted call at three places (below 4 GB, the window, the area) and compares; its `calls.inc` is written by `loader/we_places.rs` (`WARPINE_UPDATE_PLACES=1 cargo test --bin warpine we_places`).
  `we_samples_with_memory_from_the_area_first` runs the WE samples with `WARPINE_HIGH_MEMORY=area` and holds failing checks to `tests/we_area_gaps.txt` (empty:
  a line there is a regression). A new call with pointers joins the tables and the three-place list (SOM's calls are made by `c_som_test`).

### GDB Remote Stub

**Module:** `src/loader/gdb_stub.rs`

Warpine includes a built-in GDB Remote Serial Protocol (RSP) stub that allows `gdb`, `gef`, or `pwndbg` to attach to a live KVM guest over TCP.

**Usage:**

```bash
warpine --gdb unix:/run/user/$UID/hello.gdb samples/hello/hello.exe
# In another terminal:
gdb -ex 'target remote /run/user/'$UID'/hello.gdb'
# A TCP port only on request (WARPINE_GDB_TCP=1): every local process of
# the user, a package's with network access too, can reach it.
WARPINE_GDB_TCP=1 warpine --gdb 1234 samples/hello/hello.exe
```

**Architecture:**

- `GdbState` — Shared `Mutex`+`Condvar` synchronisation channel between the vCPU thread and the GDB stub thread. An `AtomicBool` (`stop_requested`) handles Ctrl-C interrupt from the GDB client.
- `WarpineTarget` — Implements `gdbstub::Target` with `X86_SSE` architecture, `SingleThreadBase`, `SingleThreadResume`, `SingleThreadSingleStep`, `Breakpoints`/`SwBreakpoint`, `Libraries` (ADR-0104) and a target description override (`TARGET_XML`, with `<osabi>none</osabi>`).
- `GdbBlockingEventLoop` — Polls `stop_cond` with 10 ms timeout and checks the TCP socket for incoming bytes between polls.
- `launch_gdb_stub()` — Binds `127.0.0.1:<port>`, accepts one connection from a socket of this process's user (`peer_uid`, looked up in `/proc/net/tcp`; others are closed and the stub accepts again), and runs `GdbStub::run_blocking`.
- Limits on the client: written EFLAGS keep all but the user bits (`USER_EFLAGS`:
  CF PF AF ZF SF TF DF OF AC; `merge_eflags`); memory reads, and the byte a breakpoint saves, stop at Warpine's protected memory (`guest_mem::protected`), as writes did; one vCPU at a time is stopped for the client (`GdbState::holder`):
  a second that stops waits its turn in `notify_stopped` and is reported after the first resumes, and a Kill reaches every vCPU stopped or waiting (`killed`).

**Features:**
Software breakpoints (INT 3 patching with original byte restore), single-step via `KVM_GUESTDBG_SINGLESTEP`, guest memory read/write but for Warpine's protected memory, Ctrl-C stop with `SIGINT` mapping.
The vCPU pauses at the entry point on startup, sending `SIGTRAP` to the GDB client; the stub takes that stop when the client connects (`take_initial_stop`), so GDB starts at the entry point.

**Source-level debugging** (ADR-0102): a program `lx-link` linked from objects with DWARF has a debug companion, `prog.dbg`. Give it to GDB with `symbol-file prog.dbg` before `target remote`.

**DLLs** (ADR-0104):
- `get_libraries` answers `qXfer:libraries:read` from `DllManager::loaded_files` (each user module's host file, recorded by `load_dll`, and its object bases).
  It lists those with a companion beside them (`debug_companion`), one `<segment>` per object:
  the companion's loadable segments are the code and data objects, in that order.
- `load_dll` and `dos_free_module` call `GdbState::libraries_changed`.
  Once the vCPU has made its first stop (`started`), that sets `library_event` and `stop_requested`.
  The vCPU loop then stops with `GdbVcpuStopReason::Library`, which GDB answers by reading the list and resuming.
- `TARGET_XML` names no OS ABI: otherwise a Linux-built GDB takes the ELF companion for GNU/Linux and asks for SVR4 lists.

### Crash Dump Facility

**Module:** `src/loader/crash_dump.rs`

A breakpoint instruction in a 32-bit program's own code (`INT3` or `INT 3`, outside the API thunks; `program_breakpoint`, `seh::breakpoint_length`) raises `XCPT_BREAKPOINT` through the handler chain with EIP past the instruction, and unhandled ends the process through `end_by_exception(TC_EXCEPTION)` (`a_programs_breakpoint_raises_xcpt_breakpoint`).
On any fatal VMEXIT (guest exception, triple fault, unhandled VMEXIT, KVM run error, unexpected breakpoint in 16-bit code), Warpine captures a structured crash report and writes it to both `warpine-crash-<pid>.txt` in `crash_dump::crash_dir()` (`$XDG_STATE_HOME/warpine`, else `~/.local/state/warpine`; ADR-0111) and stderr.

**Data captured:**
- All general-purpose and segment registers
- Segment descriptor details (base, limit, type)
- Top 32 stack dwords (hex + ASCII)
- 32 bytes of code at EIP (hex dump)
- Last 256 API calls from the ring buffer (see below)
- Context info: exception type, executable name, timestamp

**Integration:** All four fatal VMEXIT paths in `vcpu.rs` call `Loader::collect_crash_report()` and `Loader::dump_crash_report()`. The `collect_crash_report()` method handles 16-bit SS correctly when reading the stack.

### API Call Ring Buffer

**Module:** `src/loader/api_ring.rs`

The last 256 OS/2 API calls are stored in a bounded `VecDeque` (`ApiRingBuffer`) in `SharedState`, populated unconditionally (not gated on `DEBUG` level) so crash dumps include call history even in release/info builds.

- `ApiCallRecord` — Struct with ordinal, module, name, formatted call string, return value, and monotonic sequence number.
- `api_dispatch.rs` computes `format_call` once per call (shared between DEBUG tracing and ring buffer), and pushes a record after each API return.
- `crash_dump.rs` snapshots the ring as `api_history` and renders it as `[seq] MODULE.call() → ret` lines in the crash report.

---

## Testing

### Unit tests

Run all unit tests with:

```bash
cargo test
cargo clippy --all-targets -- -D warnings   # lint, test code included
```

The hooks (`githooks/`; `git config core.hooksPath githooks`) split them:
the pre-commit hook runs clippy and `cargo deny` and aborts the commit on any lint; the pre-push hook runs `cargo test` once for the commits being pushed, so a batch of commits is tested together, and aborts the push on a failing test (it tests the working tree, so it refuses a push of a commit other than `HEAD`, or with uncommitted or untracked files).
It runs the suite in CI's pinned image (`ci/run.sh push`, ADR-0106), so that the SDK and the samples are built by CI's GCC and clang; `WARPINE_TEST_ON_HOST=1`, or a host without Podman, runs it with the host's compilers.
Before the suite it builds the samples the push changes with GCC and clang and runs their tests on both builds (`CI_SAMPLES="pm_focus_test" ci/run.sh sdk-samples` does that alone).
Documents only (every file Markdown, but `doc/os2_ordinals.md`, which tests and the generators read, or a picture in `doc/screenshots/`) run no checks, at a commit or a push; nor does a push of no new commits (a tag).
The image's container has the same caps; outside it both hooks run their checks inside a transient `systemd-run --user --scope` with `MemoryMax` (default 24G, `WARPINE_TEST_MEMORY_MAX`), `MemorySwapMax=0` and `TasksMax` (default 8192, as a session's scope, ADR-0116:
the thread-cap test's 1199 threads share it with the tests beside it; `WARPINE_TEST_TASKS_MAX`) when a user systemd instance exists, and without caps otherwise:
a runaway test is ended inside its own cgroup instead of the host's out-of-memory killer ending unrelated work (the 2026-11-18 self-starting sample, ADR-0028).
Run long or process-starting tests by hand the same way, and check `pgrep -c -x warpine` afterwards.

Tests never use the user's drive C (`$XDG_DATA_HOME/warpine/drive_c`): `Loader::new_mock` mounts C:
at `target/test-drive-c` (`DriveManager::with_drive_c`; `default_drive_c_path()` only computes the user's path), and every Warpine process an integration test starts gets `XDG_DATA_HOME` in a temporary directory (`run_sample_env`, `run_gui_script_env` and the CMD.EXE / ANSI session helpers), unless the test names its own.
The same helpers set `XDG_RUNTIME_DIR` to that temporary directory, so the named-pipe session directories (ADR-0022) and the thread-session directories (ADR-0032) of test runs never land in the user's `/run/user/<uid>`.
The helpers that replay a script at fixed times keep the session's runtime directory in memory (`runtime_dir()` in `tests/integration.rs`), as a login's is:
on a busy disk a session waits for it.

The unit tests (5536: 5238 warpine + 64 `gen_api` + 60 `lx_link` + 22 `os2rc` + 32 `somidl` + 6 `os2msg` + 59 `wap` + 6 `gen_arch` + 23 `gen_compat` + 4 `guest_text` + 3 `gen_vulkan` + 3 `gen_gl` + 16 `gen_locales`) include, among others:

| Module | What's tested |
|---|---|
| `src/lx/header.rs` | LX header parsing, object table entry parsing, resource entry parsing |
| `src/lx.rs` | MZ validation, LX signature detection, rejection of malformed binaries (excessive object/page counts, invalid EIP object, invalid page offset shift), parsing of a real `hello.exe` |
| `src/loader/managers.rs` | MemoryManager allocation, 4KB alignment, free-list reuse, top-of-heap coalescing, overflow/limit rejection, SharedMemManager name lookup |
| `src/loader/load_set.rs` | One load's modules: a pair that imports each other, a load that fails in its second module, a chain of 400 files, the uses given back |
| `src/loader/module_load.rs` | Loads and frees by the running program (ADR-0219): waiting for another thread's initialization, a failed one given back, terminations, a load an exception left |
| `src/loader/module_table.rs` | DllManager handles, uses by loads and importers (`release`), pending and claimed `_DLL_InitTerm`s, who waits for whom, loaded files; ResourceManager find operations by module |
| `src/loader/console.rs` | VioManager screen buffer operations (scroll up/down, read cell str, defaults), key mapping (enter, printable, backspace → OS/2 charcode/scancode) |
| `src/loader/stubs.rs` | DosEditName wildcard pattern replacement, DosQuerySysInfo QSV_* constant validation |
| `src/loader/process.rs` | ProcessManager child tracking, wait-any semantics, a program that cannot start named |
| `src/loader/child_start.rs` | An admitted child that is not spawned gives its thread slot back |
| `src/loader/api_trace.rs` | ordinal_to_name (DOSCALLS, QUECALLS, KBDCALLS, VIOCALLS, NLS, MSG, MDM, UCONV — auto-generated from `os2api.def`), module_for_ordinal (all ranges), arg_names_for_ordinal |
| `src/loader/mmpm.rs` | MmpmManager waveaudio device open/close/play lifecycle, mciSendCommand dispatch, mciSendString parsing, mciGetErrorString |
| `src/loader/mci_record.rs` | MCI_RECORD into a device (insert / overwrite, bounds, a failed recording ending), MCI_SAVE's WAV |
| `src/gui/audio_record.rs` | A recording from the source file over time, the format conversion, the device recording's bound |
| `src/loader/vfs.rs` | DriveManager path resolution, device name detection, drive letter parsing |
| `src/loader/vfs_hostdir.rs` | HostDirBackend case-insensitive lookup, sandbox enforcement, EA operations |
| `src/gui/sdl_renderer.rs` | Scancode / VK / WM_CHAR mapping, mouse modifiers (`fsInp`) and double clicks, window chrome and menu drawing, chrome hit-testing, the event-loop wait, scripted input → SDL events |
| `src/gui/surface.rs`, `damage.rs`, `sdl_renderer/compositor.rs` | Drawing ops and clipping, mix modes, read-back, shapes and patterns, damage rectangles, both compositors |
| `src/gui/gui_script.rs` | Script parsing and expansion (clicks, modifier clicks, double clicks, drags, keys, text) |
| `src/loader/pm_edit.rs` | Edit buffer: caret and selection, CRLF units, page keys, word-wrapped rows, scrolling arithmetic, WM_CHAR decoding |
| `src/loader/pm_input.rs` | System input queue: keys routed when read, queue order (posted, input, `WM_PAINT`, `WM_TIMER`), other queues wait, pinning before a click moves the focus, character encoding per queue codepage, bound |
| `src/loader/pm_minmax.rs` | Minimize / maximize / restore rectangles, icon slots, restore words, owned frames hidden while minimized or hidden, `WM_MINMAXFRAME` `SWP` layout, `SC_HIDE`, activation hand-over, `WM_SIZE` on resize, `WinQueryWindowPos` flags |
| `src/loader/pm_destroy.rs` | `WM_DESTROY` order (window, then children, while they exist), owned windows, owner cycles, nested and repeated destroys, focus and presentation spaces, other threads' windows |
| `src/loader/pm_button.rs` | Check state, `BM_SETCHECK` / `BM_QUERYCHECK` / `BM_QUERYCHECKINDEX`, groups, auto styles, clicks and Space, `BM_CLICK` / `BM_SETHILITE` / `BM_QUERYHILITE` / `BM_SETDEFAULT`, painting |
| `src/loader/pm_scrollbar.rs` | Scroll-bar range / position clamping, enabled state, geometry (arrows, proportional slider, hit-testing, position rounding), `SBM_*`, line / page / slider notifications and `SB_ENDSCROLL`, repeat while held, painting |
| `src/loader/pm_cursor.rs`, `src/gui/cursor.rs` | Cursor per queue, hidden on creation, show level, `CURSOR_SETPOS`, `CURSORINFO`, frame-surface marks and clipping, flash phase, errors and cleanup; inverted solid / halftone / frame pels |
| `src/loader/pm_window.rs` | `WinIsWindowVisible` through the parents, `WinQueryWindowTextLength`, `WinSetParent` (tree, Z-order, descendants refused), `WinSetOwner`, window pointers and `QWP_PFNWP` |
| `src/loader/pm_winutil.rs` | Tier 1's PMWIN utility calls, reached from `handle_pmwin_call`'s default arm (ADR-0086): string, dialog, painting, clipboard, wait, pointer, error, library, user-type and min / max position calls; PMWP's `WinStoreWindowPos` / `WinRestoreWindowPos` |
| `src/loader/dos_misc.rs` | Tier 1's smaller DOSCALLS / QUECALLS calls (ADR-0086): the timer, `DosQueryModFromEIP` (object ranges recorded by the loader in `DllManager`), `DosErrClass`, `DosQueryProcType`, `DosVerifyPidTid`, `DosCancelLockRequest`, the `DosProtect*` calls (an FHLOCK derived from the handle), `DosPeekQueue` (queue element codes) |
| `src/loader/pm_frame.rs` | Frame layout with and without scroll bars, tiny frames, frame / client rectangle conversion, `WinCalcFrameRect` and its failures, `WinCreateFrameControls` (chrome, title, scroll bars, short `FRAMECDATA`), `WC_FRAME` + `FID_CLIENT`, `WM_QUERYFRAMECTLCOUNT` / `WM_FORMATFRAME` / `WM_CALCFRAMERECT`, flash phases, `WinSetMultWindowPos` (all or nothing, hostile counts and pointers), `SWP` round trip |
| `src/loader/pm_accel.rs` | `ACCELTABLE` serialisation, create / copy (size, full, cut) / set / query / destroy, unknown tables, hostile pointers and counts |
| `src/loader/pm_winmisc.rs` | String bundles (codepage header, NUL counted, cut short), `WinLoadMessage` / `WinLoadString`, `WinQueryVersion`, `WinSetDlgItemShort` / `WinQueryDlgItemShort` and number parsing, `WinSetWindowBits` and `WinSetWindowULong(QWL_STYLE)` |
| `src/loader/pm_query.rs` | Window origins (client inside the border, dialogs on the desktop), `WinMapWindowPoints`, `WinWindowFromPoint` depth and visibility, `WinIsChild` and object windows, `WinQueryWindowProcess`, `WinMultWindowFromIDs`, `WinEnumDlgItem` tab / group walks, class names and `CLASSINFO`, errors |
| `src/loader/pm_keystate.rs` | Synchronous key state as input is read, buttons, `VK_BACKTAB`, physical state and its press bit, message time / position stamps, `QMSG.ptl`, pointer position set / query / clamping |
| `src/loader/pm_syscolor.rs` | `SYSCLR_*` slots and defaults, `LCOLF_INDRGB` / `LCOLF_CONSECRGB`, `LCOL_RESET`, validation before change, `WM_SYSCOLORCHANGE` and repaint, `SYSCLR_*` as GPI / `WinFillRect` colours; the title-bar colours in `sdl_renderer.rs` |
| `src/loader/pm_pointer.rs` | System pointers, set / query / show level, `RT_POINTER` decoding (formats, arrays, hot spot, truncated and hostile data), destroy rules |
| `src/loader/pm_place.rs` | What is asked and told when a window is placed, shown or resized, valid rectangles, frames never placed |
| `src/loader/pm_clipboard.rs`, `src/desktop/clipboard.rs` | Who has the clipboard open, waiting, owner and viewer, promised data, every format's way to another program, limits, a program that ends |
| `src/loader/pm_sysbitmap.rs`, `src/loader/pm_pointerinfo.rs`, `src/loader/pm_vislock.rs` | Each system bitmap, pointers stretched and queried back, the lock's owner, count and end |
| `src/loader/pm_error.rs` | `ERRORID` layout, per-thread last error reset on read, `PMERR_*` from queue, window, window-word, message and dialog-item calls, window-word bounds, `SV_CURSORRATE` / `SV_FIRSTSCROLLRATE` / `SV_SCROLLRATE` and `WinSetSysValue` |
| `src/loader/menu_layout.rs` | Rows and columns of a bar, a pull-down and a pop-up menu, the buttons at their ends, the nearest row of the next column |
| `src/loader/pm_pagelist.rs` | The list of a notebook's pages: submenus of major tabs, texts, the mark of the top page |
| `src/loader/pm_menuitems.rs` | Items found with and without submenus, attributes under their mask, validity, the MM_* replies (text cut to cchMax, positions, MM_QUERYITEM), insert and delete, the system menu's items and a disabled Close |
| `src/loader/pm_menubar.rs` | Keyboard menu mode: the keys along the bar, in a pull-down and in a cascade (opening, moving, choosing, closing; its placement and owner calls), skipped items, mnemonics, the stored and drawn state, F10 / lone Alt / clicks on a live window manager, WM_INITMENU / WM_MENUSELECT / WM_MENUEND and the reply deciding the post, owner-drawn rows redrawn on a highlight change |
| `src/loader/pm_list.rs` | List-box selection modes (single, `LS_MULTIPLESEL`, `LS_EXTENDEDSEL`), cursor and anchor, index shifts |
| `src/loader/pm_controls.rs` | Entry field / MLE / list box input and painting, focus notifications, selection and clipboard, read-only fields, word wrap, multi-select, `LN_ENTER`, caret blink, measuring in the queue's CJK face, drag-scroll timer, input-method caret area, list focus mark |
| `src/loader/pm_dialog.rs`, `pm_msgbox.rs` | DLGTEMPLATE / ACCELTABLE parsing, dialog keys, mnemonics, arrow keys over radio buttons, accelerators (system keys); message-box layout, icons, Help and Close, MB_MOVEABLE, WinMessageBox2 (buttons, custom icon, refused infos) and the non-modal box with its notifications |
| `src/loader/pm_win.rs`, `pm_types.rs` | Every PMWIN call on a missing handle and with parameters no call can carry, two threads on the same windows, `MAX_WINDOWS`; window tree, Z-order, focus |
| `src/loader/pm_create.rs`, `pm_menu.rs`, `pm_defproc.rs` | Making windows (bounds, `FCF_MENU`, `WC_MENU`, cascaded places), menu templates and `WM_UPDATEFRAME`, the default window procedure's `SC_*` commands |
| `src/loader/pm_send.rs`, `pm_focus.rs`, `pm_sysmodal.rs` | Sends between threads (order, ends of windows and threads, waits), the messages of a focus change and what is posted, who gets the input |
| `src/gui/gestures.rs`, `typing.rs` | Clicks, motions and chords with their assignments; keys joined with their characters |
| `src/loader/pm_msgqueue.rs`, `pm_timer.rs` | Message queues, `WinPeekMsg` filters, accelerators in `WinGetMsg`, NULLHANDLE timers' ids |
| `src/loader/pm_codepage.rs`, `pm_sysvalue.rs` | A queue's codepage and its hooks, system values, the saved pointer settings |
| `src/loader/table_checks.rs` | The kernel tables checked against each other (ADR-0193) |
| `src/loader/pm_gpi.rs`, `pm_bitmap.rs`, `pm_shapes.rs` | GPI calls, bitmaps and the codec, `GpiBitBlt`, colour tables, arcs and patterns |
| `src/loader/constants.rs` | Every constant against the OS/2 toolkit headers (`constants_match_toolkit_headers`) |
| `src/gui/vio_view.rs`, `src/gui/popup_menu.rs` | View layout and scroll bars, cursor following, cells under the pointer, thumb geometry and hits, rectangle to text, paste to keys; pop-up menu keys, mnemonics, hover and choosing |
| `src/loader/moucalls.rs` | Mouse queue, mask filtering, mickeys, validation and return codes of each MOUCALLS API, waiting and wake-up |
| `src/gui/vio_window.rs`, `src/loader/vio_frame.rs` | The VIO frame's size and chrome, drawing the screen into its surface only on a change, following a mode change, closing ends the program |
| `src/text_screen.rs` | Window or streams, for each launcher, parent and kind of standard output; whose streams stay in the codepage |
| `src/gui/text_cells.rs`, `src/gui/vio_keys.rs` | CP437 glyph bitmaps (box-drawing, block elements, ASCII delegation), CGA palette, VgaTextBuffer snapshot; host keys as KBD keys |

### Integration testing with sample apps

Sample OS/2 binaries in `samples/` serve as integration tests. Build them with Open Watcom:

```bash
./vendor/setup_watcom.sh
make -C samples/<name>
```

#### Third-party inputs (ADR-0066)

Everything the build or the samples take from outside the repository is pinned and checked:

| Input | Pin | Check |
|---|---|---|
| Rust crates | `Cargo.lock` (checksums) | `deny.toml`: crates.io only, allowed licences, no banned crates (pre-commit hook); `cargo audit` and `cargo deny check` at release |
| Open Watcom | `SNAPSHOT_TAG` in `vendor/setup_watcom.sh` (a dated build, not `Current-build`) | `SNAPSHOT_SHA256` before extracting; HTTPS only; `tar --no-same-owner` |
| GNU Unifont | release 17.0.03 (`vendor/unifont/README.md`) | the tarball's GPG signature by the Unifont maintainer; SHA-256 recorded |
| IBM Plex | upstream commit in `vendor/ibm-plex/README.md` | files unmodified |
| Guest Rust toolchain | `nightly-2026-11-15` in the guest crates' `rust-toolchain.toml` | build with `cargo build`, not `cargo +nightly` |
| Ported software (ADR-0175) | three package versions from `rpm.netlabs.org` in `vendor/setup_ported.sh` (LIBCn 0.1.14, LIBCx 0.7.5, GCC 9.2.0's runtime) | each package's SHA-256 before it is unpacked; HTTPS only; `vendor/extract_ported.py` writes only programs and DLLs, by base name |
| Pinned GCC and clang (ADR-0101) | `BASE_DIGEST` and `SNAPSHOT` in `vendor/setup_compilers.sh` | the base image by digest; apt checks the snapshot's packages against the archive keys in it |
| The CI image (ADR-0106) | the same digest and snapshot (with its updates and security suites); `RUSTUP_VERSION` / `RUSTUP_SHA256` in `vendor/setup_ci_image.sh`; the toolchain of `rust-toolchain.toml` | `rustup-init` by SHA-256, the toolchain by rustup's manifest hashes; the workflow uses one action, GitHub's own `actions/cache` by its full commit (ADR-0106), keeping the crates, which cargo checks against `Cargo.lock`; the published copy is pulled only by the digest `ci/image.digest` pins |

Moving any of them is a deliberate change of the pin and its hash. Build outputs (`*.o`, `*.res`, `*.exe`) are never committed.

Run each sample to verify specific subsystems:

```bash
# Core: stdout, DosExit
cargo run -- samples/hello/hello.exe

# Memory: DosAllocMem, DosFreeMem
cargo run -- samples/alloc_test/alloc_test.exe

# File I/O: DosOpen, DosRead, DosWrite, DosClose, DosSetFilePtr, DosDelete
cargo run -- samples/file_test/file_test.exe

# Directory: DosFindFirst, DosFindNext, DosFindClose
cargo run -- samples/find_test/find_test.exe

# Filesystem: DosCreateDir, DosDeleteDir, DosMove, DosQueryPathInfo
cargo run -- samples/fs_ops_test/fs_ops_test.exe

# VFS: comprehensive filesystem test on drive C: (create, read, seek, truncate,
# mkdir, rename, copy, find, metadata, current dir, delete)
cargo run -- samples/vfs_test/vfs_test.exe

# Threading: DosCreateThread, DosSleep, DosWaitThread
cargo run -- samples/thread_test/thread_test.exe

# Pipes: DosCreatePipe, cross-thread DosRead/DosWrite
cargo run -- samples/pipe_test/pipe_test.exe

# Named pipes, pipes passed to child processes (the sample starts copies of
# itself), DosGiveSharedMem; one ok/FAIL line per check
cargo run -- samples/npipe_test/npipe_test.exe

# Shared memory between a parent and a child: named, gettable and giveable
# blocks, a block outliving its giver, blocks released at a process end
cargo run -- samples/shmem_test/shmem_test.exe

# DCE_POSTONE / DCE_AUTORESET, ERROR_SEM_OWNER_DIED, ERROR_SEM_BUSY,
# DosSetNPipeSem / DosQueryNPipeSemState, a suballocation pool freed with
# DosFreeMem; one ok/FAIL line per check
cargo run -- samples/semfollow_test/semfollow_test.exe

# Semaphores: DosCreateEventSem, DosPostEventSem, DosWaitEventSem
cargo run -- samples/ipc_test/ipc_test.exe

# Mutexes: DosCreateMutexSem, DosRequestMutexSem, DosReleaseMutexSem
cargo run -- samples/mutex_test/mutex_test.exe

# MuxWait: DosCreateMuxWaitSem, DosWaitMuxWaitSem
cargo run -- samples/muxwait_test/muxwait_test.exe

# Queues: DosCreateQueue, DosWriteQueue, DosReadQueue
cargo run -- samples/queue_test/queue_test.exe

# PM GUI: WinCreateStdWindow, message loop, WinSetWindowPos
cargo run -- samples/pm_hello/pm_hello.exe
cargo run -- samples/pm_demo/pm_demo.exe

# PM drawing: GpiBox, GpiLine, GpiCharStringAt, GpiSetColor
cargo run -- samples/shapes/shapes.exe

# Text-mode: the built-in CMD.EXE (interactive)
cargo run -- CMD.EXE
# Should show the [C:\] prompt and accept commands (ver, dir, set, exit)
```

CLI samples should print output and exit with code 0. PM samples should open a window and respond to close. The built-in `CMD.EXE` should open at its `[C:\]` prompt with working commands (`dir`, `set`, `ver`, `echo … > file`, `exit`).

### Automated integration tests

The Rust WE samples are built by `build_rust_we_sample` with the pinned nightly (`test_rust_we_hello`, `rust_we_sockets_over_tcpip64`).
`warpine-os2-sys` declares TCPIP64's imports (`tcpip64_<name>`) and LP64 records under `cfg(target_arch = "x86_64")`; `warpine-os2`'s `net` module wraps them after `std::net` without `alloc` (`RawAddr` the guest's BSD 4.3 sockaddr, `Addrs` at most 16 addresses).

WE programs (ADR-0179 / ADR-0180) have no Open Watcom build:
`test_we_hello_from_gcc` (and `_clang`) builds `samples/we_hello` through its Makefile with GCC and with clang (`-m64 -fno-pic -mcmodel=small`, the SDK's headers, the SDK's C runtime built as x86-64 code by `make -C sdk we`), links it with `lx-link --we` and runs the result;
`test_we_refuses_high_pointers_and_ends_on_a_fault` builds a small program of its own; `test_rust_we_hello` builds `samples/rust_we_hello` for `targets/x86_64-warpine-we.json` with the pinned nightly.

`tests/integration.rs` contains end-to-end tests that run real OS/2 sample binaries under KVM:
CLI samples (hello, alloc_test, nls_test, thread_test, pipe_test, mutex_test, queue_test, thunk_test, far16_test, rust_hello, …) with headless output checks,
and PM samples driven by GUI scripts on SDL's `dummy` driver — the self-checking samples (`pm_dialog_test`, `pm_list_test`, `pm_msgbox_test`, `pm_typeahead_test`, `pm_codepage_test`, `pm_pointer_test`, `pm_audio_test`, `pm_menu_dlg_test`,
…) must report every check as passed, and desktop dumps are compared with golden tile signatures (see "GUI regression tests" below).
Each test skips itself when `/dev/kvm` or its sample binary is missing.

```bash
cargo test --test integration     # the end-to-end tests (requires /dev/kvm)
```

**Tests that build their own programs** are in `tests/integration/own_builds.rs`, a module of the same test binary:
those that run `make`, GCC, clang or the Rust nightly themselves.
They are three quarters of the integration tests' time and do not depend on `WARPINE_SAMPLES`, so CI runs them once (`own-builds`) and its other entries skip them (`--skip own_builds::`, ADR-0106).
A new one goes there; `tests_that_build_their_programs_are_in_own_builds` fails otherwise. `cargo test --test integration NAME` finds a test in either file.

- **The SDK is built once** for each compiler (`tests/integration/shared_sdk.rs`, ADR-0106).
  A test gives its `make` `shared_sdk::build(compiler)` and `shared_sdk::READY`, and a `BUILD` folder of its own that exists already; a file of the SDK is in `shared_sdk::folder(compiler)`.
  Nothing writes in the shared folder: with `OS2_SDK_READY=1` `sdk/os2.mk` has no rules that build it.
  The folder is `target/tmp/sdk-<compiler>-<number>`, the number that of everything it is made from, so a changed source, tool or compiler gets a new one.
  libc++'s parts are not in it.
- **Two samples in one test** get a `BUILD` folder each: several of them name an object `we_main.o`.
- **What differs in the compiler or the width alone** is one function and a `tests! { … }` with a test for each, not a loop: they run side by side.

**The samples' compiler** (ADR-0101): the tests run the Open Watcom builds in `samples/<name>/`.
With `WARPINE_SAMPLES=gcc` (or `clang`, `gcc-pinned`, `clang-pinned`) they run the builds of `samples/build_sdk.sh` instead:
`sample_path` maps every `samples/<name>/<file>.exe` / `.dll` a test runs, copies or checks to `samples/build/<tag>/<name>/`, except for the samples that script does not build.
Use `sample_path` / `sample_exists` for any new sample path in a test, and guard a test that runs a sample with `can_run(sample)`:
the samples are git-ignored, so a clean worktree has none, and the test then skips (`run_sample` itself fails on a missing sample, naming the guard).
A `ci-` prefix (`ci-gcc`, `ci-clang`) is the CI matrix's own build (ADR-0106).

**CI** (ADR-0106):
`ci/matrix.sh watcom|own-builds|lint|fuzz-1|fuzz-2|fuzz-3|gcc|clang` (and `push`, the pre-push hook's, with `sdk-samples`, its first part) is one matrix entry (the tests on Open Watcom's samples; those that build their own programs; clippy, the generators and `cargo deny`;
a third of the fuzz targets each; the tests on GCC's or clang's samples), run in parallel on GitHub and in turn by `ci/run.sh` with no arguments;
it runs in the image `vendor/setup_ci_image.sh` builds, started by `ci/run.sh` (locally, or from `.github/workflows/ci.yml`).
A new tool or package the tests need goes into that image's package list, with `IMAGE_REVISION` counted up so that a new tag builds a new image; the script removes the images of older tags (`KEEP_OLD_CI_IMAGES=1` keeps them).
GitHub's jobs pull the image instead of building it (ADR-0106):
`.github/workflows/ci-image.yml` publishes a new tag to `ghcr.io/hiroshiyui/warpine-ci` when the pins change (or on demand), its summary prints the line for `ci/image.digest`, and once that line is committed `setup_ci_image.sh --pull` (`CI_IMAGE_PULL=1 ci/run.sh`) takes the image by that digest; without a pin, or when the pull fails, it builds.
A sample with its own Makefile and integration test goes into `build_sdk.sh`'s `SKIP` and `sample_path`'s `NOT_BUILT`.
`ci/matrix.sh` sets `WARPINE_REQUIRE_NAMESPACES=1`:
the tests of packages' namespaces (ADR-0169), which skip where user namespaces cannot be made, fail there instead. It sets `WARPINE_REQUIRE_IPV6=1` too:
the IPv6 tests (ADR-0181), which skip without an IPv6 loopback (`::1`), fail there instead, so a green run shows they ran. And `WARPINE_REQUIRE_HIGH_MEMORY=1`:
`we_hello high` skips its checks of WE's high memory where the host refuses the reservations (ADR-0203, `WARPINE_HIGH_MEMORY=pool|off` gives that on any host), and fails there instead.

```bash
samples/build_sdk.sh gcc && WARPINE_SAMPLES=gcc cargo test --test integration
```

---

### Fuzzing (ADR-0112)

`fuzz/` is a workspace of its own on the guest crates' dated nightly, with `libfuzzer-sys`:
- **Targets** include Warpine's modules by `#[path]`:
  - `desktop_proto`, with shims for the loader items `proto.rs` uses; decoded messages must round-trip;
  - `desktop_state`, `src/desktop/state.rs`: the record a desktop server leaves for the next one (ADR-0224), decoded, encoded and decoded again;
  - `desktop_model`, `src/desktop/model.rs` with the same shims: a few clients' decoded updates, with pointer routing between them, may not panic, and the stacking names each frame once (ADR-0191);
  - `gpi_region`, `src/gui/region.rs`: regions from rectangles and figures with coordinates of the input's choosing, combined; a combined region must hold exactly the pels its operation keeps of its operands (ADR-0191);
  - `pm_records`, `src/loader/pm_records.rs`:
    PM's records from storage a program can change — `WinStoreWindowPos` records (a parsed one must write back to its bytes), the user-profile path in the session table, `PP_FONTNAMESIZE` values and `WinStartApp`'s start options; what is accepted must stay within its bounds
  - `session_records`, `src/loader/session_records.rs`:
    records other processes of the session write — a named queue's request to its owner's socket, a thread directory's record, a `/proc/<pid>/stat` line, a shared semaphore's slot, the shared-memory table, the queue table and the tree table (ADR-0112); what parses must encode back to the same record, within its bounds
  - `keeper_proto`, `src/keeper/proto.rs`: what the desktop server and the process keeper say to each other (ADR-0231); what parses must encode back to the same bytes;
  - `pm_structs`, `src/loader/pm_structs.rs`:
    PM structures a program hands Warpine — an `SWCNTRL`, which must write back to bytes that read the same with its title bounded, a `MATRIXLF`'s elements, whose fixed ones must be 0, 0, 1 when accepted, and a `DRAGINFO`'s header and `DRAGITEM`s (round trips; the header's `USHORT` item count always inside its block and `MAX_DRAG_ITEMS`)
  - `lx_parse`, through a module whose path is `src/`, so its `header` submodule resolves;
  - `lx_fixup`, `src/loader/lx_fixup.rs` (fixup application without a `Loader`, behind the `FixupHost` trait): an LX file parsed as `lx_parse` does, its objects placed at their bases or in tiles;
  - `loader_image`, `src/loader/lx_image.rs` with `lx_fixup.rs` (ADR-0112):
    the whole of what the loader does with a module's bytes before it runs, every byte written inside an object, and a module passing `check_resources` holding no resource past its object;
  - `translate`, `src/loader/translate.rs` with `res_file.rs` (ADR-0236): a file of translated resources merged with a program's own; what comes out must parse, and hold no string more or less;
  - `loader_runtime`, `src/loader/module_table.rs` and `lx_image::module_request` (ADR-0112):
    load, load-again, free, run-the-inits and lookup sequences against a model, the tables agreeing with it after every step; every write must lie in an object and inside the 32-bit address space (`seed.sh` copies MZ files into `corpus/lx_fixup`);
  - `page_map`, `src/loader/page_map.rs` (ADR-0112):
    allocate, set, query, free and fault sequences at 32 and 64 bits against a model with one state a unit of pages; every answer, span of changed entries, asked-for TLB flush and the number of runs must be the model's;
  - `we_args`, `src/loader/we_args.rs` (ADR-0213):
    a WE call's registers, stack slots and row masks as the input chooses them; a pointer comes out as the address Warpine reaches it at or the call is refused at that argument, never an address cut to its low half, never the pool's own addresses or its tables;
  - `we_structs`, `src/loader/we_structs.rs` (ADR-0213):
    a 64-bit structure's bytes and the pointers in them as the input chooses, over every layout `STRUCT_CALLS` converts;
    `narrow` gives the 32-bit layout's bytes or refuses the whole, a pointer the address Warpine reaches it at, never one cut to its low half, a length inside the 32-bit structure, a refusal only for bytes not read or a pointer not reached;
    `widen_back` never writes a pointer, a length or the padding between members, and what comes back unchanged narrows to the same bytes;
  - `uls_text`, `src/uls/` (ADR-0234): names of locales, tokens, lists of attributes and any UTF-16 through the transforms; what a locale is called makes it again, and a text cut where the room ends goes on from there to the same result;
  - `msgfile`, where parsed files must round-trip;
  - `po`, `src/po.rs` (ADR-0237): a file of translations; any text is read or refused, and each entry has both texts and its line;
  - `os2rc`, the whole of `src/rc.rs`: `compile_in_memory` compiles a script to a .res file without reading any file (no `#include`, `RCINCLUDE` or resource file);
  - `somidl`, `src/cpp.rs` and `src/somidl/`: `parse_in_memory` preprocesses and parses an IDL file without reading any file, and a parsed file is dumped and given to every emitter (C, C++ and the bus's, ADR-0191);
  - `bitmap`, `src/loader/bitmap_codec.rs` (the byte-slice codec `pm_bitmap.rs` builds surfaces on), with shims for six constants and `MAX_SURFACE_DIM`:
    an `RT_BITMAP` resource is split into its format and pel data, decoded when it has at most 2²⁰ pels;
  - `res_templates`, `src/loader/res_templates.rs` (the dialog, menu, accelerator, string-bundle and `PRESPARAMS` parsers, taken out of `pm_dialog.rs`, `pm_win.rs`, `pm_winmisc.rs` and `pm_presparam.rs`, which re-export them), with shims for four `MIS_*` constants and a Latin-1 decoder:
    the first byte picks the parser, and the results are checked against their bounds (items that fit, the focus and parents in range, `MAX_MENU_DEPTH`, `MAX_PRESPARAMS`);
  - `pointer`, `src/loader/pointer_codec.rs` (`WinLoadPointer`'s `RT_POINTER` decoder, out of `pm_pointer.rs`, which re-exports it) on `bitmap_codec.rs`, with shims for the constants and `PointerImage`:
    a decoded image must be at most 256 pels square, four bytes a pel, its hot spot inside;
  - `wav`, `src/loader/wav.rs` (the waveaudio device's WAV parser, out of `mmpm.rs`), with a shim for `PcmSpec`: whole frames only; `seed.sh` writes a minimal WAV, as no sample ships one;
  - `ansi`, `src/loader/ansi.rs` (the console's escape-sequence parser, a program's output): every sequence stays within `MAX_PARAMS`, its items match its parameters, and a keyboard reassignment's string within `MAX_SEQUENCE_LEN`;
  - `rexx_compile`, `src/loader/rexx/` (`lexer.rs`, `expr.rs`, `program.rs`, `condition.rs`, through a module whose path is that directory; a `.CMD` file, a RexxStart source or an `INTERPRET` string):
    a source compiles or is a syntax error with a REXX error number, and block nesting stays within `MAX_BLOCK_NESTING`; `seed.sh` takes the REXX scripts of the samples, the SDK and the applications;
  - `config_sys`, `src/loader/config_sys_parse.rs` (out of `config_sys.rs`), with a shim for `MAX_ENV_BLOCK`: the LIBPATH entries, the environment block and the `THREADS=` limit stay in their bounds;
  - `profile`, `src/loader/profile_text.rs` (the model and text format, out of `profile.rs`): a parsed profile written back parses to the same profile;
  - `resolver`, `src/loader/resolver.rs` and `src/loader/inet_names.rs` (the address and name parsers, out of `tcpip_util.rs`), included through a module whose path is `src/loader`:
    the first byte picks a DNS message (every name expanded and skipped, the two agreeing), the hosts, networks or `resolv.conf` file, or a string (packed names expand back, addresses print and parse back);
  - `lx_exepack`, `src/lx/exepack.rs` (packed pages, ADR-0176; its first byte picks the page size): expanding never panics or leaves its page, and every page the packers write expands to itself.
  - `lx_resources`, `LxFile::resource_bytes`: the icons `--install-desktop-entries` reads from programs it did not make (ADR-0196);
  - `host_font`, `font_face` and `fontconfig_conf`, `src/gui/sfnt_names.rs`, `face.rs` and `fontconfig_conf.rs`: a host font's names, its faces and glyphs, and fontconfig's directories (ADR-0205);
  - `help_table`, `src/loader/help_table.rs`: a program's `HELPTABLE` / `HELPSUBTABLE` (ADR-0143);
  - `permission_store`: the files a user granted a package through the file portal (ADR-0211);
  - `kept_format`: whether a kept file's first line is of a later version than this Warpine reads, and what is said then (ADR-0252). A reader of a kept format asks it before it takes the file for a damaged one;
  - `wap_imports`: the modules an executable in a package imports (ADR-0165);
  - `lx_link`, the whole of `src/bin/lx_link.rs`:
    `link_in_memory` reads one input (its first byte picks `.o`, `.res`, `.dll` or `.msg`; archives are told by their magic), links it, with `--gc-sections` when the byte's top bit is set, and writes the debug companion when it has DWARF.
- **Running:**
  `fuzz/seed.sh` copies the built samples' programs, DLLs, message files, resource scripts, lx-link inputs and resource files (behind each of `res_templates`' five kinds) into `fuzz/corpus/`; `fuzz/run.sh <target> [seconds]` builds with libFuzzer's instrumentation and the address sanitizer and runs.
  A crash's input lands in `fuzz/artifacts/<target>/`. Corpus and artifacts are ignored by git.
- **In CI** the entries `fuzz-1`, `fuzz-2` and `fuzz-3` run every third target of `fuzz/fuzz_targets` each for 40 seconds, in parallel (ADR-0106, the list is read from the directory, so a new target is never left out); the `lint` entry runs `cargo deny check` (advisories included) in both workspaces.
  `.github/workflows/fuzz.yml` (which runs the calls under abuse for longer too) runs every target for ten minutes each Monday, and on demand with another length (`ci/matrix.sh fuzz`, seeded from Open Watcom's and GCC's samples; `FUZZ_SECONDS=600 ci/run.sh fuzz` on a workstation), in five jobs of a fifth of the targets each (`FUZZ_SHARD=K/5`:
  one job outgrew its three hours at 40 targets, 2026-12-14); a share whose fuzzing would pass `FUZZ_BUDGET_MINUTES` (140) fails at once, asking for another shard.
- **The loader** with its virtual machine cannot be included by `#[path]`; `loader_image` and `loader_runtime` are the parts that can.
  Beside them, `lx_loader.rs`'s `damaged_modules_load_or_fail_without_a_panic` runs the rest (ADR-0112):
  3000 damaged copies each of `noinit.dll` and `hello.exe` (xorshift-seeded; three in four changes in the loader and fixup tables, random bytes or edge values) loaded into mock loaders, a fresh one every 100, none allowed to panic; a panicking copy is kept in the temporary directory.
  Raise `MUTANTS` for a longer local run.

### The calls under abuse

`samples/api_abuse` makes every stable call with wrong arguments (ADR-0244); `tests/integration/abuse.rs` runs it (`cargo test --test integration abuse::`).

- **The table** `calls.inc` is generated from the SDK's headers (`cargo run --bin gen_api -- gen-abuse`, in `ci/gen.sh`). A new stable call is in it by itself.
  What the call needs beyond its types to succeed is a line in `hints.inc`; a call that must not be made has its reason there (`SKIP`) or in `NOT_MADE` of `src/bin/gen_api/abuse.rs`.
- **The messages** are in `messages.inc`, by hand: `M(WINDOW, MESSAGE, RESULT, MP1, MP2)`, a row for each kind of window. A message new in `targets/pm_messages.toml` needs one (`every_message_is_abused`); its hints are in `hints.inc` too.
- **By hand:**
  `api_abuse MODE SEED STEPS [PART]`, with the mode `single`, `random`, `threads`, `full` or `killed` and the part `BASE`, `CONSOLE`, `SOCKETS`, or `PM` or `MESSAGES` (`api_abuse_pm`; `single` alone keeps the two apart).
  Use a scratch drive C, and `unshare -rn` for the sockets. `C:\ABUSE.LOG` names each thread's last call.
- **A seed that found a bug** may be kept in `tests/abuse_seeds.txt`. The same seed makes the same calls; what several threads do also depends on their timing.
- **The weekly run** (`ci/run.sh abuse`, `ABUSE_SEEDS` new seeds of each kind) prints its seeds.
- **What it taught:**
  no access to guest memory while `vmem` or `mem_mgr` is held (`guest_write*`, `guest_output_ok` and long reads take both); no waiting for a thread under the window manager's lock; "cannot look" is no proof that something is gone.

### The errors each call may give

`targets/call_errors.toml` says what becomes of each error on a call's page (ADR-0247, 0249 to 0251; its head explains the entries): the kernel's calls, PM's, the text console's and the sockets', WE's (`tcpip64_…`) in tables of their own.

- **A new error** needs its entry, and a line in `samples/kernel_errors` (`E(DosOpen, ERROR_SHARING_VIOLATION, "when", DosOpen(...))`), for a PM call in `samples/pm_errors` (`P(WinSetFocus, PMERR_INVALID_HWND, "when", !WinSetFocus(...))`), for a console call in `samples/console_errors`, for a socket call in `samples/socket_errors`, or, when no program can provoke it, a unit test named in the entry.
  `tests/integration/kernel_errors.rs` compares both at both widths (`cargo test --test integration kernel_errors::`), and `gen_compat render` writes the manual's list.
- **Debug builds end the program** at an answer the call's entry does not have (`table_checks.rs`): `DosClose answered 2 (ERROR_FILE_NOT_FOUND), which targets/call_errors.toml does not have for it`.
  Decide first whether the call or the list is wrong; the page decides.
  A socket call is held to what it left for `sock_errno`, a look-up to `h_errno` (`sock_errors.rs`: both per thread, set by a failure only).
- **The reader** `loader/call_errors.rs` is shared by the loader, `gen_compat` and the test through `#[path]`, so it names no other module.

### GUI regression tests

PM rendering is tested end to end without a display.

**Scripted sessions.** Setting `WARPINE_GUI_SCRIPT` to a script file makes the
SDL PM renderer replay it (`src/gui/gui_script.rs`). Each line is
`<milliseconds since start> <action> [arguments]`; blank lines and lines
starting with `#` are ignored (a `#` after an action is not a comment):

```text
# File -> About..., capture the dialog, then move the main window
1500 click 52 62
2500 click 62 80
4000 dump  /tmp/about.ppm
4500 drag  300 42 500 242
5000 quit
```

Coordinates are desktop pixels with the origin at the top-left.

| Action | Effect |
|--------|--------|
| `click X Y` | Left button press and release. |
| `MOD+click X Y` | The same with modifier keys held (`shift+click`, `ctrl+shift+click`): they go down before the press and up after the release. |
| `move X Y` | The pointer moves to `(X, Y)` with no button held (`WM_MOUSEMOVE`). |
| `rclick X Y` | Right button press and release. |
| `mclick X Y`, `mdblclick X Y`, `mdrag X1 Y1 X2 Y2` | As `click`, `dblclick` and `drag`, with the middle button (PM's button 3). |
| `chord X Y` | Both buttons pressed, the left first, and released, the right first (`WM_CHORD`). |
| `dblclick X Y` | Two left clicks; the second press is reported as the second click of a double click (`WM_BUTTON1DBLCLK`). |
| `drag X1 Y1 X2 Y2` | Left button down at `(X1, Y1)`, four evenly spaced mouse moves ending at `(X2, Y2)`, button up there; the six events are 20 ms apart (100 ms in all). Starting on a title bar moves the window, starting on a sizing border resizes it. |
| `key [MOD+]NAME` | Press and release one key: `enter`, `tab`, `esc`, `backspace`, `delete`, `insert`, `left`, `right`, `up`, `down`, `home`, `end`, `pageup`, `pagedown`, `space`, `f1`..`f12`, or one printable ASCII character (`key a`). Modifiers `shift+`, `ctrl+`, `alt+` may be combined (`key alt+f4`, `key ctrl+shift+tab`); `caps+` / `num+` are lock states, on in every event's modifiers with no key pressed (`caps+shift+click 10 20`); a character that needs Shift on a US keyboard (`key A`, `key ?`) implies it. |
| `dragkey [MOD+]NAME` | The same as `key`, at its own time even inside a drag (Esc or F1 pressed while a drag's button is held, `pm_drag_test`). |
| `text STRING` | Type the rest of the line, one character every 10 ms. Non-ASCII text is allowed. |
| `dump PATH` | Write the composited desktop as a binary PPM (P6). The path is the rest of the line. |
| `drag X1 Y1 X2 Y2 MS`, `rdrag … MS` | A drag spread over `MS` ms, a move every 20 ms (bounded at 60 s). |
| `glide X1 Y1 X2 Y2 MS` | The pointer moves over `MS` ms, no button held. |
| `step MS` | Later timed drags and glides move every `MS` ms (1–1000) instead of 20: mouse-rate input for `ci/measure_smoothness.sh`. |
| `pdump PATH` | The same with the pointer drawn in: the host pointer's current image (an animated pointer's current frame), its hot spot at the scripted pointer's last place (`draw_pointer_into`). `snap.sh`'s `SNAP_ANIMATE` takes a series of them for animated screenshots. Dumps keep their own time, falling among a drag's or glide's moves (other steps wait for a running one); before any scripted pointer event, no pointer is drawn. |
| `effects MS` | Move the window effects' clock (ADR-0216) on by `MS` ms (1–60000). In a script with such a line that clock stands still but for them, so a `dump` shows a chosen moment of an effect. The run needs `WARPINE_ANIMATIONS=on` (the tests' `PINNED_ENV` says `off`). It works on the shared desktop and on a program's own alike. |
| `tap X Y`, `dbltap X Y` | A finger taps once, or twice (ADR-0240). |
| `hold X Y MS`, `holdtaken X Y MS` | A finger rests for `MS` ms; from 500 on it is a long press. With `holdtaken` the host then takes the finger, for a gesture of its own. |
| `swipe X1 Y1 X2 Y2 MS`, `swipe2 …`, `holdswipe …` | A finger moves over `MS` ms; two fingers, 40 pels apart; one that rests for a long press first. |
| `quit` | End the session as if the desktop window had been closed. |

Steps run in time order and never interleave: a step scheduled inside a
preceding `drag` or `text` starts when that one has finished (but a `dump`
or `dragkey`, which keep their own time). Input scripted
before a `dump` has been handled by the renderer when the capture is taken,
but the application still needs time to react, so leave a pause before
capturing.

While a script runs, mouse, keyboard and text input from the host is
ignored (`is_host_input`), so a session behaves the same on a real display
as on the `dummy` driver: a stray pointer movement during a scripted drag
would otherwise move the window off the scripted path. Window events —
resize, expose, closing the desktop window — still count. This makes
scripts usable for timing comparisons on a real display, e.g. 50 title-bar
drags under each `WARPINE_COMPOSITOR` value with
`RUST_LOG=warpine::gui=debug`.

The script injects the SDL events a real mouse and keyboard produce, so the
normal event handling runs. `key` sends `KeyDown`/`KeyUp`, with the modifier
keys pressed before and released after, which become `WM_CHAR`. `text` sends,
per ASCII character, the US-layout keystroke plus a `TextInput` event; any
other character is a `TextInput` event alone, as an input method would commit
it. The PM renderer does not act on `TextInput` yet, so today only the
keystrokes of `text` reach the application, and `WM_CHAR` carries the
unshifted character with `KC_SHIFT` set.

Run it with SDL's dummy drivers so no window is opened:

```bash
SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy WARPINE_GUI_SCRIPT=session.script \
  cargo run -- samples/pm_menu_dlg_test/pm_menu_dlg_test.exe
```

**Golden references.** The `gui_*` tests in `tests/integration.rs` run a sample
under a script and compare the dump with `tests/golden/<name>.sig`. The
reference is a *tile signature*: the average colour of each 16×16-pixel tile,
as text. It is small, tolerates anti-aliasing noise (per-channel tolerance 6),
and a failure lists the tiles that changed as `(tile x, tile y)`, so multiply
by 16 to find the area on the desktop.

Tests of an interaction whose outcome is a few known pixels assert on the dump
directly instead (`gui_pixel`): `gui_drag_title_bar_moves_window` and
`gui_drag_sizing_border_resizes_window` capture the desktop before and after a
`drag` and check the title-bar and desktop colours at the old and new
positions.

After an intentional rendering change, regenerate and review the references:

```bash
WARPINE_UPDATE_GOLDEN=1 cargo test --test integration gui_
git diff --stat tests/golden
```

The tests are skipped when `/dev/kvm` or the Open Watcom-built sample binary
is missing. Because the signature is coarse, a change confined to a few
pixels (a 1-px line, a small pictogram) can pass unnoticed; unit tests on the
drawing functions cover those.

## Appendix: Development Phases

This appendix summarises the major development phases and what each delivered. The sections above document the current architecture; this appendix provides the historical development narrative.

### Phase 1 — Foundation (CLI Hello World)

LX/LE executable parser (MZ header, object table, page map, fixup table). Loader maps LX objects into 128 MB KVM guest memory and applies relocations.
API thunk infrastructure: imports resolved to INT 3 trap stubs at `MAGIC_API_BASE` (0x01000000); VMEXIT loop dispatches to Rust handlers by ordinal.
Initial DOSCALLS thunks: `DosWrite`, `DosExit`, `DosQuerySysInfo`, `DosQueryConfig`, `DosQueryHType`, `DosGetInfoBlocks`.

### Phase 2 — Core OS/2 Subsystem

Memory: `DosAllocMem` / `DosFreeMem`. Filesystem:
`DosOpen`/`DosRead`/`DosWrite`/`DosClose`/`DosDelete`/`DosMove`/`DosCreateDir`/`DosDeleteDir`, `DosFindFirst`/`DosFindNext`, OS/2 drive-letter path translation.
Threads: `DosCreateThread`, `DosKillThread`, TLS via TIB. IPC:
event, mutex, and MuxWait semaphores; pipes (`DosCreatePipe`); queues (`DosCreateQueue`/`DosWriteQueue`/`DosReadQueue`).

### Phase 3 — Presentation Manager (GUI)

Dual-path execution: PM apps run the SDL2 event loop on the main thread; CLI apps run the vCPU directly.
`GUIMessage` channel carried draw/window commands from vCPU thread to main thread (since replaced by shared surfaces drawn on the vCPU thread). PMWIN:
`WinInitialize`/`WinTerminate`, message queues, `WinRegisterClass`, `WinCreateStdWindow`, `WinGetMsg`/`WinDispatchMsg`, `WinPostMsg`/`WinSendMsg`, `WinDefWindowProc`, `WinBeginPaint`/`WinEndPaint`, `WinMessageBox`, `WinShowWindow`, `WinDestroyWindow`, timers, dialogs (stubs), menus (stubs), clipboard in-process storage, `WinSetWindowPos`, resource loading.
PMGPI: `GpiCreatePS`/`GpiDestroyPS`, `GpiSetColor`, `GpiMove`, `GpiBox`, `GpiLine`, `GpiCharStringAt`, `GpiErase`. Callback mechanism:
`ApiResult::Callback` for re-entrant guest window-procedure calls via `CALLBACK_RET_TRAP`. Input:
`WM_CHAR`, `WM_MOUSEMOVE`, `WM_BUTTON1DOWN`/`UP`, `WM_SIZE`, `WM_CLOSE`. Embedded 8×16 VGA bitmap font for text rendering.

### Phase 3.5 — Text-Mode Application Support (4OS2)

Target: 4OS2 command shell — validates nearly every DOSCALLS/KBD/VIO surface.
Expanded thunk stub area (`KBDCALLS_BASE=4096`, `VIOCALLS_BASE=5120`, `SESMGR_BASE=6144`, `NLS_BASE=7168`, `MSG_BASE=8192`). Console:
`VioManager` with screen buffer, cursor, raw termios input, ANSI escape output. KBD:
`KbdCharIn` (blocking/non-blocking, arrow/function-key escape parsing), `KbdGetStatus`, `KbdStringIn`. VIO:
`VioWrtTTY`, `VioGetMode`, `VioGetCurPos`, `VioSetCurPos`, `VioSetCurType`, `VioScrollUp`, `VioScrollDn`, `VioWrtCharStrAtt`, `VioWrtNCell`, `VioWrtNAttr`, `VioReadCellStr`, `VioSetAnsi`, `VioGetAnsi`, `VioGetConfig`.
Process: `DosSetCurrentDir`, `DosQueryCurrentDir`/`DosQueryCurrentDisk`, `DosSetDefaultDisk`, `DosExecPgm`, `DosWaitChild`, `DosKillProcess`, `DosQueryAppType`.
System info: full `DosQuerySysInfo` QSV table, `DosGetDateTime`. Result:
4OS2 boots to a prompt; `dir`, `set`, `ver`, `md`, `rd`, `copy`, `move`, `del`, `attrib`, `tree` all work.

### Phase 4 — HPFS-Compatible Virtual Filesystem

`VfsBackend` trait (21 methods) as the OS/2 filesystem semantics contract. `DriveManager` maps drive letters A:–Z:
to backends; owns file and find-handle tables. `HostDirBackend`:
case-insensitive case-preserving lookup, long filenames (254 chars), file sharing modes, sandbox enforcement, OS/2 wildcard matching, directory listing cache (2s TTL), device name mapping.
Extended attributes via Linux xattrs with sidecar fallback. File locking via `fcntl(F_SETLK)`.
`DosFindFirst`/`DosFindNext` multi-entry packing, attribute filtering. C: drive auto-mounted at `~/.local/share/warpine/drive_c/`. Verified:
4OS2 `dir` with correct date/time formatting; `samples/file_test`, `find_test`, `fs_ops_test`, `vfs_test` all pass.

### Phase 4.5 — 16-bit Thunk Fix

Eliminated 16-bit thunks from 4OS2 by recompiling with modified headers rather than runtime patching. Key patches:
`bsesub.h` changed `APIENTRY16` to `_System`; `crt0.c` replaces Watcom's `__OS2Main` with a pure 32-bit version using `DosGetInfoBlocks`; `viowrap.c` provides `#pragma import` for VIO/KBD ordinals; DOSCALLS/VIOCALLS/KBDCALLS ordinal tables audited and corrected.
All 6 patches stored in `samples/4os2/patches/`; `fetch_source.sh` applies them automatically.

### Phase 5 Baseline — MMPM/2 Audio

`DosBeep` plays real sine-wave tones via SDL2 audio queue. MDM.DLL (`MDM_BASE=10240`) wired into the ordinal dispatch.
`mciSendCommand` handles `MCI_OPEN`/`MCI_CLOSE`/`MCI_PLAY`/`MCI_STOP`/`MCI_STATUS` for `waveaudio` device. `mciSendString` parses command strings.
WAV files loaded via VFS using `SDL_LoadWAV_RW`. Audio format conversion via `SDL_BuildAudioCVT`/`SDL_ConvertAudio`. Synchronous play via `MCI_WAIT` flag.

### Phase 6 — Text-Mode VGA Renderer

(The renderer and its window were removed in December 2026, ADR-0221; its glyphs, palette and keys live on in the VIO window.)

`TextModeRenderer` trait with `Sdl2TextRenderer` (640×400 SDL2 window, CP437 8×16 font, CGA 16-colour palette, blinking cursor) and `HeadlessTextRenderer` backends.
`run_text_loop()` as the main event loop for CLI apps. `KbdKeyInfo` + `SharedState::kbd_queue`/`kbd_cond`/`use_sdl2_text` for SDL2→KbdCharIn key delivery.
Bug fixes:
cursor rendering via XOR pixel inversion; `VioGetCurType` (ordinal 33); `VioScrollUp`/`VioScrollDn` `lines=0` as "clear entire region"; `dos_read_stdin` backspace gating.
CLI apps default to SDL2 text window; headless fallback via `is_terminal()` detection.

### 16-bit programs, and what is left of them

An NE loader and the 16-bit API were built from Phase 5 on (ADR-0134 to 0138) and removed in December 2026 (ADR-0220); the tag `16bit-ne-support-removal` marks the last commit that has them. What 32-bit programs need stays:

- **Far16 calls** (ADR-0134):
  `lx_loader::far16_target` gives a 16:16 fixup its selector — a built-in 16-bit entry point (`far16::thunk_offset_16`) its INT 3 in the thunk tile, an executable object its GDT code tile, data its LDT tile; `setup_far16_tile` (from the 32-bit `setup_guest`) fills the thunk tile with INT 3s behind an LDT code descriptor, executable and read-only, unless the program's objects cover it.
  Open Watcom's thunk (`far16fun`):
  EAX = the function's 16:16 address; copy the arguments; `DosFlatToSel(ESP)`, `LSS` to it; jump to the program's 16-bit code, which far-calls the function and jumps 16:32 back.
  `handle_far16_call` runs the call and `return16` ends it, reloading CS, DS, ES and SS from their descriptors and setting DX:AX.
  A call it does not provide ends the program (`vcpu.rs`; `entry_name_16` names it):
  `far16_arg_bytes`, which `gen_compat` reads too, knows the argument size of the provided ones only.
  An INT 3 in the tile is a call only from 16-bit code, and only when the tile was set up.
  An exit list runs flat even when the program ended in 16-bit code (`enter_flat_for_handler`).
  The bypass in `vcpu.rs` is only the fallback for a tile the program covers. Tests:
  `far16_targets_pick_their_selector`, `a_16_bit_call_that_is_gone_ends_the_program_by_name`, `far16_test`.
- **16-bit VIO / KBD / MOU** (`far16_sub.rs`):
  the dispatchers' match bodies are `viocalls_with` / `kbdcalls_with` / `moucalls_with`, taking a `read_stack(offset)` reader of Pascal slots (last argument at 4).
  For a 32-bit caller it reads the stack; for a 16-bit caller `far16_sub_call` widens the arguments by the call's signature in `SIGNATURES` (`w` word, `d` doubleword, `p` far pointer, left to right) into slots.
  The table was generated from Open Watcom's 16-bit `bsesub.h` prototypes for the ordinals the dispatchers handle, matched by name to `doc/os2_ordinals.md`; `far16_arg_bytes` takes the argument size from it, and `gen_compat` reads it.
  A call added to a dispatcher needs its row (from the header). Tests: `far16_sub.rs`, `far16_test`.

### Phase 7 Baseline — DLL Loader Chain

`DosLoadModule`/`DosQueryProcAddr`/`DosQueryModuleHandle` implemented.
`load_dll()` allocates guest memory for each object, loads pages (rebased), applies fixups, and registers the DLL's resources in `ResourceManager` under its module handle (the executable's are under `EXE_RESOURCE_MODULE`, 0 — `NULLHANDLE` in the resource calls); the final `DosFreeModule` removes them.
Every resource lookup (`GpiLoadBitmap`, `WinLoad*`, `WinDlgBox`, `FCF_MENU`, `DosGetResource`, `DosQueryResourceSize`) passes the caller's `hmod`.
Ordinal-based and name-based export maps. `DllManager` in `SharedState`. `jpos2dll.dll` (4OS2 extension DLL) loads and resolves all 7 exports at runtime.

### Architecture Milestones

- **Virtualization backend abstraction** — `VmBackend`/`VcpuBackend` traits; KVM isolated to `kvm_backend.rs`; `MockVcpu`/`MockVmBackend` for testing without `/dev/kvm`.
- **Guest memory type safety** — `GuestMemory` struct with safe `read<T>`/`write<T>` replacing raw `*mut u8` + `usize`.
- **Structured API trace** — `api_trace.rs` with `ordinal_to_name()`, `module_for_ordinal()`, per-argument typed names. `WARPINE_TRACE=strace|json` output modes.
- **API thunk auto-registration** — `api_registry.rs` static sorted table; O(log n) binary search replaces ~120-arm match.
- **SDL2 GUI backend** — migrated from `winit + softbuffer` to SDL2; full keyboard, mouse, clipboard support.
- **PM renderer abstraction** — `PmRenderer` trait with `Sdl2Renderer` and `HeadlessRenderer` backends.
- **GDT tiling** (since 2026-12-01 the data tiles are the LDT's, ADR-0134) — 4096 tiled 16-bit data descriptors (GDT[6..4101], DPL=2) and 2048 tiled 16-bit code descriptors (GDT[4102..6149]) for 16:16 addressing; GDT[4] 16-bit data alias (0x20), GDT[5] 16-bit code alias (0x28) for Far16 thunks.
- **Modifier key suppression** — pure modifier keys (LShift, RShift, Ctrl, Alt, CapsLock) are filtered before `KbdCharIn` enqueueing; fixes 4OS2 printing raw scan codes on Shift press.
- **Developer tooling** — crash dump facility (`crash_dump.rs`), GDB Remote Stub (`gdb_stub.rs`, `--gdb unix:PATH`, or a port with `WARPINE_GDB_TCP=1`), API call ring buffer (`api_ring.rs`, 256 entries).
- **Testing** — 5536 unit tests, 774 integration tests, compatibility report (`warpine --compat`).

---

## Rust Guest Toolchain

Warpine provides a complete toolchain for writing OS/2 guest programs in Rust without Open Watcom.

### Components

**`targets/i686-warpine-os2.json`** — Custom Rust target spec: `i686-unknown-none`, `relocation-model: static`, `panic-strategy: abort`, `linker: lx-link` (found on `PATH`; rustc passes `--gc-sections`).

**`src/bin/gen_api.rs`** — Ordinal Table Canonical Build Tool. `targets/os2api.def` is the single authoritative source for the OS/2 API ordinal address space.
Its ordinals come from public sources (Open Watcom's import libraries, osFree's SOM list) wherever one exists; where none does (SO32DLL, TCP32DLL, SOM above 47) Warpine assigns its own, marked `# NOTE: Warpine's own ordinal (ADR-0123)` on the line — programs built with Warpine's tools link by name, so they are source-level compatible, and a public ordinal found later replaces Warpine's.
Subcommands:
- `show` — pretty-print all ordinals with flat addresses and module ranges
- `check` — validate def file (no duplicates, sorted, no overflow) and drift-detect against `api_trace.rs` by text-scanning `ordinal_to_name()` match arms; the def's PMWIN and PMGPI entries (the calls the PM sub-dispatchers serve, ADR-0097) are left out of the drift check, since their trace names come from the dispatchers
- `gen-trace` — emit replacement Rust source for `ordinal_to_name()` + `module_for_ordinal()` (pipe to a file then paste into `api_trace.rs`)
- `gen-def` — re-emit a canonically sorted `os2api.def`
- `validate-doc` — cross-check `os2api.def` against `doc/os2_ordinals.md` (Open Watcom `lib386/os2/os2386.lib` snapshot); reports confirmed ordinals, 16-bit alias pairs auto-detected by uppercase+strip-"16" normalisation, entries only in def, name differences acknowledged by a `# NOTE:` on the def line (naming conventions the normaliser cannot detect, e.g.
  DOSCALLS 75 `DosQueryFileMode16` / `DOS16QFILEMODE`; listed with the note, not counted as mismatches), and the remaining name mismatches to investigate; it covers DOSCALLS, QUECALLS, KBDCALLS, VIOCALLS, PMGPI, PMWIN, SESMGR, NLS, MOUCALLS, PMSHAPI, HELPMGR, PMSPL and PMCTLS (the snapshot has no PMCTLS section:
  its def lines carry a `# NOTE:` naming `os2386.lib` as the source, and a def entry missing from the snapshot with a note is listed as acknowledged rather than as "only in os2api.def")

- `check-headers` — check the C SDK's headers (`sdk/include/os2/*.h`, ADR-0096, ADR-0097):
  every call they declare is in `os2api.def`, the Pascal macro `OS2_PASCAL_API` is used exactly for VIOCALLS / KBDCALLS / MOUCALLS, and every integer constant they define equals Warpine's constant of that name; it also counts the def's entries for the covered modules that are not declared yet Six entries of the covered modules stay undeclared on purpose:
  `DosRawReadNPipe` / `DosRawWriteNPipe` (no public prototype), `DosFlatToSel` / `DosSelToFlat` (register-based thunking helpers, read from the vCPU), and the 16-bit names `DosQueryFileMode16` and `DOS16REQUESTVDD`.
- `gen-rust-sys` / `check-rust-sys` — write (or check) `crates/warpine-os2-sys/src/api.rs` and its modules of the headers outside `os2.h` (`sockets.rs`, `rexx.rs`, `som.rs`), the Rust guest crates' bindings, from the SDK headers with clang (`CLANG` names another; see `crates/warpine-os2-sys` below).
- `gen-marks` / `check-marks` — what each call and header promises (ADR-0243, `src/bin/gen_api/marks.rs`).
  `targets/api_marks.toml` gives a module its mark (stable, provisional or private; retired for a call that has ended, ADR-0246) and names the calls that differ, with the reason.
  The check, which is a test too, fails for a module or header without a mark, for a name that is no call, for a private call whose header does not say `Private (ADR-0243): NAME.`, for a header with calls of another mark that is not called mixed, and for a library in every program (`sdk/libc`, `sdk/libcxx`;
  `sdk/somir` and `sdk/wps` at their own mark) that makes a call promising less than it; `gen-marks` writes the list of the reference manual's *What Stays the Same*.
  `loader/api_marks.rs` reads the file for `--compat` and for `gen_api` alike.
- `gen-record` / `check-record` — what is promised, written down (ADR-0243, `src/bin/gen_api/record.rs`): `targets/api_record.txt`.
  clang reads the stable headers for both widths; a line is an ordinal, or a stable call's mark, a header, prototype, variable, type, structure, field, constant or macro, with every name resolved to its plain type (`call DosOpen = (*const char, …) -> u32`; `32: … | 64: …` where the widths differ).
  - `gen-record` adds what is new. A line that changed or is missing is a broken promise: both commands name it and write nothing.
    If it is meant, delete the line by hand and run `gen-record`: the diff then shows it. An ordinal that is given up stays as `MODULE.N NAME gone: why`.
  - A constant of a header that is not stable is stable when `[constants]` in `api_marks.toml` names it, or when `sdk/libc` uses it. A structure is when a stable prototype or structure names it.
  - A stable call that no header declares fails.
  - A macro that is an expression for one kind of program and mere text for the other fails: it names something the other lacks.
  - What a program compiles into itself is recorded as its text after the preprocessor (`record_cxx.rs`):
    an inline function's parameters and body (`inline FD_ISSET = (…) { … }`), and each declaration of the C++ headers (`c++ std::exception::what: … = public: …`), a class with its size and the order of its fields and virtual functions.
  - Not recorded: `const` or `volatile` of a pointer itself, a prototype's parameter names, what a C header says to C++ alone, and which C++ header declares a name.
- `gen-we-calls` / `check-we-calls` — write (or check) `src/loader/we_calls.rs`, the calls WE programs may make (ADR-0180), from the SDK headers (`src/bin/gen_api/we_calls.rs`).
  Every `APIENTRY` prototype's parameters are classified by the headers' typedefs and structures:
  a 32-bit value; a pointer to data laid out alike in 32- and 64-bit code (bytes, scalars, structures of them), checked below 4 GB; a pointer to a data or code pointer the call writes (the calls of `POINTER_OUT_CALLS`;
  `DosQueryProcAddr`'s entry point, ADR-0198), checked and its 8-byte place's upper half cleared before the call (`pointer_outs`); any other pointer to a pointer (a table the call reads), NULL only;
  a pointer to data laid out otherwise (a structure holding pointers, `long` or 64-bit members), NULL only — unless `we_exec.rs`'s `STRUCT_CALLS` converts it (ADR-0180 addendum, robustness part 11:
  `EAOP2`, `FILELOCKL`, `PRFPROFILE`, `LISTIO` / `LISTIOL`, `PROGDETAILS` / `PROGTITLE` (part 15, a `Member::Length` narrowed), a buffer that is an `EAOP2` at the EA information levels),
  each structure narrowed into a 32-bit copy in a Warpine allocation for the handler and what the call wrote copied back, its layout held to the SDK headers as GCC lays them out for x86-64 by `we_layouts_match_the_sdk_headers`.
  Each row carries its prototype's argument count, which WE calls use (`registry_argument_counts_match_the_prototypes` holds the registry's `argc` to it).
  A call with a function pointer, a 64-bit or structure value, `...` or an unknown type is left out, and the sub-dispatched modules are reached by each row's flat ordinal:
  VIO, KBD and MOU from `os2/sub.h`'s `OS2_PASCAL_API` invocations, classified by their reversed parameters (`classify_pascal`), through `viocalls_with` / `kbdcalls_with` / `moucalls_with` with WE's arguments as Pascal slots (`we_subsystem_call`);
  PMWIN and PMGPI through `pmwin_with` / `pmgpi_with`, `PFNWP` and `MPARAM` parameters as `narrow_values` that must fit in 32 bits (ADR-0188), and the registry handlers that read the vCPU themselves (`VCPU_HANDLERS`;
  `we_exec.rs`'s `handlers_reading_the_vcpu_are_not_we_calls` keeps that list whole).
  `test_we_calls_are_current` fails when the file is stale.
- `we-calls-report` — what memory past 4 GB asks of each module's WE calls (ADR-0203 addendum of 2026-12-18):
  read from the generated `we_calls.rs`, `we_convert.rs`'s `STRUCT_CALLS` and `we_exec.rs`'s `TABLE_CALLS`, a Markdown table counting per module the calls taking values only (nothing to do), plain pointers (their handlers to take `GuestPhys`), structures `we_exec.rs` converts (the conversion too), and data laid out otherwise (NULL only).

Run `cargo run --bin gen_api -- check` to verify consistency after any ordinal change. Run `cargo run --bin gen_api -- validate-doc` to cross-reference against the OS/2 ordinal reference.

**`src/bin/gen_arch.rs`** — Architecture diagram generator ([ADR-0021](adr/0021-generated-architecture-diagram.md)).
The diagram at the head of the reference manual comes from two sources:
`doc/architecture/layers.toml`, a hand-written layer map (a subset of TOML — `[[zone]]`, `[[layer]]` with `modules`, `[[external]]`, `[[flow]]`; a zone's `rank = "min"` / `"max"` pins it to the top / bottom row), and the list of `.rs` files under `src/`, which `gen_arch` reads itself.
- `check` — validate (every module in exactly one layer, no layer naming a missing module, every flow between known nodes, known zones) and compare the committed `warpine.dot` with what the sources generate
- `dot` — print the generated DOT
- `render` — write `doc/architecture/warpine.dot` and run Graphviz `dot` for `warpine.svg` and `warpine.png` (96 dpi)

**`src/bin/gen_compat.rs`** — API compatibility chart ([ADR-0033](adr/0033-generated-compatibility-chart.md)), shown at the head of the README.
It reads `doc/compat/os2_api_versions.tsv` (every 32-bit export of `os2386.lib` with the OS/2 version it first appeared in and its public source, documented in `doc/compat/SOURCES.md`), `doc/compat/other_api_versions.tsv` (the same for the full documented export lists of VIO / KBD / MOU, REXX, the SOM kernel, MSG, PMCTLS, UCONV, MMPM/2 and TCP/IP;
the ordinal `-` where no public source gives one) and Warpine's source — for the first table registry entries by module and ordinal and PM dispatch arms (`N => {` + `// ApiName(`) by ordinal and name;
for the second the `targets/os2api.def` line of the same module and name;
stubs left out (`STUB_ORDINALS`, written `N` for DOSCALLS or `MODULE_BASE + N`, PM arms marked "(stub)", and one-line VIO / KBD / MOU arms marked "(stub)") — and writes `doc/compat/api_coverage.svg` / `api_coverage_dark.svg` (`render`), compares them (`check`) or prints the numbers (`table`).
A unit test fails when the committed charts are stale, so **a change that adds, removes or stubs an API must run `cargo run --bin gen_compat -- render`**.
A call dated `later` or `unknown` counts in no version; correcting a date is an edit to the TSV with its source.
A PM arm counts only when its comment is `// Name(` (see "A PM dispatcher arm" above).
It also reads `targets/missing_calls.toml` (ADR-0245), the answer for each public call that is missing or a stub:
a missing call without an answer fails the check, as does an answer to a call that is there, and `render` writes the counts into the reference manual (*Calls That Are Missing*).
`targets/call_errors.toml` (ADR-0247) gives the manual's list of the kernel calls' errors.
`targets/pm_messages.toml` (ADR-0249) gives its tables of PM's messages and styles; `check` also holds the tests it names, and every `WM_`, `CS_` and `WS_` name of the SDK's headers to be in it.
A test named for a message has the message's name in its own text, or runs a sample or app that has it.
In `missing_calls.toml` the table `[WE]` is held against the loader by `loader/missing.rs`'s `what_is_there_is_what_the_def_lists`, and `gen-abuse` leaves those calls out of the WE half of `samples/api_abuse`.

The test `layer_map_matches_src_and_the_committed_diagram` runs the validation and the comparison, so adding, renaming or removing a module fails `cargo test` until `layers.toml` places it and `render` has been run.
Flows describe the architecture and are not checked against the call graph.

**`src/bin/lx_link.rs`** — the ELF-to-LX linker for rustc, GCC and clang objects (ADR-0015, ADR-0095).
It reads `.o` files and `.rlib` / `.a` archives and emits an MZ + LX executable. `--utf8` adds Warpine's flags resource (`program_flags`:
type `WRP_RT_FLAGS` 0x7FF0, id 1, `WRPF` and a flag word, `WRP_FLAG_UTF8`) to a program, LX or WE, refusing a DLL; the loader's `apply_program_flags` reads it once the program's resources are registered, before its DLLs load, and opts the process in to codepage 1208 (ADR-0184 step 4).
- **Modules:**
  - `elf_reader` classifies allocated sections by their flags (code, data, zeros, init / fini arrays) and keeps each relocation with its addend (REL ones read from the bytes) and a per-object target:
    a global symbol, `Local { section, offset }` or an absolute value.
  - `select_objects` pulls archive members in on demand.
  - `live_sections` implements `--gc-sections`.
  - `LinkerState::build` lays out code at `0x10000`, data on the next 64 KB boundary and the stack after it, inside the program area. It also applies symbol precedence, merges commons, and defines `__{preinit,init,fini}_array_{start,end}`.
  - `lx_writer::write_lx` applies the relocations, writes LX fixups for absolute ones and import fixups for OS/2 APIs (from `targets/os2api.def`, embedded as a fallback), and fails on undefined symbols.
  - `resolve_import` gives an import's thunk address (calls reach it through `call rel32`); it knows every module of `constants::module_base`, and an unknown module is a link error (ADR-0097).
  - `res_reader::parse_res` reads `.res` inputs (ADR-0099); `write_lx` puts the resources in a fourth object (`OBJ_RESOURCE`, base 0, each 4-byte aligned) with the LX resource table after the page map.
  - **DLLs** (ADR-0101): `--dll` (or a `.dll` output) makes `LinkerState::build_dll` (no stack, `_DLL_InitTerm` as the entry) and `write_lx` with a `DllSpec`:
    module flags, the entry table and resident names from `export_tables`.
    `dll_reader::read_exports` reads a `.dll` input's resident and non-resident names; its exports become imports from its module (`Spec::user_modules`).
  - `eh_frame` (ADR-0103): parses `.eh_frame` into CIE / FDE records.
    `dependencies` gives `live_sections` what a function's FDE needs (its LSDA, its CIE's personality routine).
    `prune` rebuilds each `.eh_frame` from the kept functions' FDEs and their CIEs.
    The layout places them between `__EH_FRAME_BEGIN__` and `__EH_FRAME_END__` and ends them with a zero.
  - `debug_elf` (ADR-0102): when an input has `.debug_*` sections (`SecClass::Debug`, never laid out), `main` writes `<output>.dbg`.
    `join` concatenates them by name and applies their relocations against the final layout; `write` emits an ELF32 file with `.text` / `.data` / `.bss` at their linked addresses, the debug sections and the global symbols.
- **Relocations:** `R_386_32`, `R_386_PC32` and `R_386_PLT32` only; GOT relocations fail with "compile with -fno-pic". Other types in debug sections are left as they are.

**`src/bin/os2msg.rs`** — the message compiler of the C SDK (ADR-0105):
`os2msg [--codepage N] in.txt -o out.msg`, a thin front end to `msgfile::compile` and `write`.
`lx-link` takes `.msg` inputs (`Inputs::messages`) and adds `message_object`:
one data section holding `msgfile::build_segment`'s segment, at `__warpine_message_segment`.

**`src/bin/wap.rs`** and **`src/wap/`** — the packaging utility of Warpine Application Packages (ADR-0165): `wap new | build | list | verify | sign`.
The modules are shared by `#[path]` with the fuzz targets (`wap_zip`, `wap_manifest`, `wap_pgp`) and, from step 2, with Warpine, so a package `wap` accepts is one Warpine accepts.
- `zip.rs`: the ZIP subset.
  `Archive::parse` finds the end record (the last one whose comment reaches the file's end), refuses several disks, ZIP64, encryption and methods other than stored / deflated, checks every name (`check_name`:
  relative, `/`, no `.` / `..` / empty part, no `\`, `:` or control character) and their case-insensitive uniqueness (`fold`), each local header against its central entry, and that no entry's header and data overlap another's or the central directory.
  The limits (65,536 entries, 1 GB, 1:100 per entry) are checked before anything is inflated; `read` inflates through `miniz_oxide::inflate::decompress_to_vec_with_limit` with the declared size as the limit, then checks the size and CRC-32 (`crc32`, APPNOTE 4.4.7).
  `write` makes the same subset deterministically:
  entries in the order given, deflated at level 9 when that is smaller, else stored, the DOS date 1980-01-01, the UTF-8 flag, no extra fields or comment.
- `manifest.rs`:
  `parse_document` reads the TOML subset (tables, bare keys, basic and literal strings, booleans, string arrays over several lines) and refuses anything else with its line; `parse` holds it to the schema (unknown tables and keys refused) and checks each value:
  the ID (reverse-DNS, lower case, ≤ 64), the version (1–4 numbers), paths in the package, OS/2 drives and folders for the permissions, the network mode, the devices (`sound`, `serial`, `printer`), a Breeze icon name or an icon file.
  `template` is what `wap new` writes.
- `pgp.rs` (ADR-0226): the OpenPGP checker over `pgp` (rPGP), with rules of its own.
  `Certificate::parse` frames the packets itself (`packets`) and reads each alone; `add` takes the names, subkeys and self-signatures another copy has;
  `condensed` leaves only what decides (what is kept for years stays small, and no revocation is lost to a limit) and judges as the whole does, which a test and the fuzz target hold it to;
  `check` gives a `Signer` with its `Warning`s, or why the signature is refused (`primary_life`, `subkey_life`, `revoked`).
  Everything the library does on foreign data runs in `guarded`, whose panics Warpine's hook lets through (`guarding`).
  Its tests read `tests/pgp`, which `make_fixtures.sh` there makes with GnuPG; run it again only to add a case, as every file changes.
- `src/bin/wap/gpg.rs`: `wap sign`'s use of `gpg` (`choose` picks the key from `--with-colons`). `signed_packages` in `tests/integration/own_builds.rs` signs with a real one.
- `sig.rs` (step 7): `check_all` checks both signatures over one reading of the files; `known` gives it what is known already of a primary key.
  The OpenPGP one is over `OPENPGP_DOMAIN` and the digest without `WAP.PGP` and `WAP.SIG`. The old one:
  `digest` (the entries other than `WAP.SIG`, folders left out — so a signature covers the files' names and contents, not folder entries:
  an empty folder can be added to or removed from a signed package without breaking it, but cannot hide or replace a signed file, as `Archive::parse` refuses a name that is both a file and a folder;
  times, modes, comments, extra fields and order are not signed and not read —, sorted by name; each name's length, the name and its contents' SHA-256;
  the SHA-256 of all that), `sign` / `verify` (Ed25519, `ed25519-dalek`, over `DOMAIN` and the digest), `encode` / `parse` (`WAP.SIG`:
  `MAGIC`, key, signature, 104 bytes), `fingerprint`, and the key file (`KEY_MAGIC` and the seed in hexadecimal; nothing makes new ones).
- **Whose package it is** (ADR-0226 stage 2):
  `loader/package_keys.rs`'s `PackageKeys` holds, in `$XDG_STATE_HOME/warpine-package-keys` (`vfs_package::package_keys_dir`, read only to a package's processes), a `Record` per ID and a condensed certificate per primary key (`.cert-SHA256`).
  `after` is the whole rule: which record an ID has after a package. `vfs_package::check_signatures` judges every package with the certificate kept.
  `run_package` first asks `admit` (which records nothing), then the user (`package_trust.rs`: `asks`, `ask_on_terminal`), then calls `keep`.
  The commands are `package_trust::run_command`'s.
  The permission store names an OpenPGP signer by its primary key's SHA-256 (`store_name`), and `move_grants` takes a package's grants along from its old key.
- **A newer version** (ADR-0232): `package_update.rs`.
  `weigh` compares it with `installed_version` before any question; `make` puts it in the installed file's place, last of all, holding the lock that every run of the package shares (`permission_store::run_lock`).
  Whatever looks through `C:\WARPINE\APPS` takes `newest_of_each`, as the older of two versions does not start.
- `wap sign` checks the package, then writes it again with `WAP.KEY`, `WAP.PGP` and, with `--old-key`, `WAP.SIG` last, through a temporary file renamed into place.
- `imports.rs`: the modules an LX or WE file imports (import module name table, 70h / 74h), bounds-checked; `is_16_bit` tells an NE file, which is not packed (ADR-0220).
- `mod.rs`:
  `check_contents` (the program is an LX or WE executable, and no file is a 16-bit one; the icon exists; each executable's imports are in `BUILTIN_MODULES` or a DLL in the package, by file name anywhere in it, one per module name) and `BUILTIN_MODULES`, which a test in `wap.rs` holds to `module_base`.
- **In Warpine** (step 2a): `src/main.rs` includes `src/wap/` as the module `wap`.
  `loader/vfs_package.rs`'s `PackageBackend` keeps the package's bytes and its checked entries (`Archive::into_entries`), builds a folder tree (folders implied by the names), inflates a file when it is opened (`zip::read_entry`, size and CRC checked) and refuses every change with `WRITE_PROTECT`; listings use the host backend's `wildcard_match` / `attributes_match`.
  `MountedBackend` wraps a drive's backend:
  paths under a mount point go to the package, the rest to the drive; file and search handles carry the backend's number above bit 48; a rename or copy into the package is refused; inside it there is no host path (`to_host_path` is `None`).
  `DriveManager::mount_folder` makes the mount point on the drive, so its parent lists it.
- **Running a package** (steps 2b and 3):
  `package_run.rs`'s `run_package` reads the `.WAP` (at most `zip::MAX_TOTAL_SIZE`), and `vfs_package::mount_package` checks its manifest (`PackageBackend::manifest`) and program, collects its DLLs by module name from anywhere in it, and mounts it at `C:\WARPINE\PACKAGES\<ID>`.
  The process's `exe_name` is the package's host file (a program starting its own name starts the package again); `SharedState::exe_drive_path` holds the program's OS/2 path (`os2_exe_path`:
  `DosQueryModuleName`, the command line) and `package_dlls` the DLL map, which `find_dll_path` searches first. Modules are `lx_loader::ModuleFile`s:
  `Host(path)` opens the file, `Drive(os2 path)` reads it whole through its backend (`DriveManager::read_whole_file`, no OS/2 handle taken, at most `MAX_DRIVE_MODULE`) into a cursor; `Loader::load`, `load_dll` and `find_module_file` (`DosLoadModule` by path) take them.
  `find_in_os2_dirs` gives a `Drive` file when the drive has no host path for it. Help libraries and message files are read with `read_whole_file` too. Step 4:
  `vfs_package::enter_data_folder` makes `C:\WARPINE\DATA\<ID>` (`DriveManager::make_folders`, shared with `mount_folder`) and sets it as the current drive and directory after `Loader::new` applied a parent's.
  Programs of the package:
  `SharedState::package_folder` holds the mount point; `resolve_program` gives `ProgramFile::Packaged { package, program, os2 }` for a file under it (spelled as given;
  `mount_package` in the child takes the package's spelling, `PackageBackend::spelled`);
  `command_arg` puts the `.WAP` on the child's command line and `WARPINE_PACKAGE_PROGRAM` (cleared by `admit_child` for every other child) in its environment; `DosQueryAppType` and `WinStartApp`'s check read the program through `ModuleFile`.
  From outside the package (ADR-0170), a program inside it is named through its `.WAP` (`C:\WARPINE\APPS\X.WAP\BIN\TOOL.EXE`):
  `resolve_program` splits the name at its first `.WAP` folder (`process::split_package_name`), checks the rest is a file in the package (`vfs_package::program_in_package`) and gives `ProgramFile::InPackage { package, program }`, started as the package with `WARPINE_PACKAGE_PROGRAM`, read through `ModuleFile::InPackage` (`vfs_package::read_from_package`);
  `run_package` starts such a program in the data folder, keeping the starter's directories only for a program the package itself started (its `GUEST_READ_ONLY` names the same ID).
  `package_run.rs` confines a package's process with `sandbox::Program::Package`:
  its `.WAP` readable, so the children that inherit its Landlock rules can read it, but not the folder around it. Step 5:
  `warpine_api.rs`'s `wrp_query_package_info` (WARPINE.12) reads a `.WAP` through its drive (at most `MAX_INFO_PACKAGE`, 256 MB), `PackageBackend::manifest`, and writes `PackageInfo::of` (fixed fields, the name in the process codepage).
  In the SDK's classes (`wpobject.c`):
  `wrp_wps_is_package`, `wrp_wps_package_icon` (cached per package path, at most `WRP_WPS_MAX_ICONS`) and `wrp_wps_start_package` (`WinStartApp` of the file); `WPDataFile`'s `wpQueryIcon` and `wpOpen` and `WPProgram`'s new `wpQueryIcon` override use them; `pm_startapp.rs`'s `is_executable` accepts a `.WAP` with a ZIP signature.
  Step 6:
  `run_package` confines the process with `granted_host_paths` as its drives (`sandbox::confine_process`;
  `keep_writes_from(…, own)` makes a write grant whose real path lies in `C:\WARPINE` read-only to Landlock unless it lies in the package's own data folder, also through another drive or a host link;
  `manifest::check_os2_path` refuses a `read` or `write` grant of `C:\WARPINE` or a folder in it at build and at load) and, unless `--gdb`, adds `sandbox::filter_network` (`syscall_filter::network_program`, a second seccomp filter).
  `apps/wpshell`'s `package_objects` lists `C:\WARPINE\APPS\*.WAP` (at most 256), removes `<WARPINE_WAP_…>` objects of packages not there, and makes or updates one program object each in `<WP_TOOLS>`.
  The program is confined without a host folder of its own (the package is in memory).
  `format_of` tells LX from NE in the program's first bytes (also `detect_format`'s, at most `MAX_HEADER_REACH` of a host file); a 16-bit program is refused.
  REXX / CMD files in a package still need host paths (TODOs).
- `wap build` walks the directory (links and special files refused, a signature's files refused:
  signing is `wap sign`), puts `WAP.TOML` first and the rest by folded name, checks, and writes; `wap verify` reads every entry and runs the same checks.
  `wap.rs` reads the icon library's names from `assets/icons/breeze.pack` (included) by binary search.

**`src/cpp.rs`** — the C preprocessor of the SDK tools, a module of `src/rc.rs` and `somidl` (ADR-0122):
`logical_lines` (comments, continuations), `tokenize`, `Preprocessor` (`#define` / `#include` / `#if` …; the predefined names, whether an included file emits its lines (`emits`) and a statement that includes a file (`include_keyword`) are the tool's) and `Eval` (C expressions, casts; `#if` takes unknown names as 0, the tools reject them).
Include depth (32), macro expansion depth (64) and the text read (16 MB) are bounded.

**`src/bin/somidl.rs`, `src/somidl/`** — the SOM IDL compiler of the C SDK (ADR-0122): `somidl [-I dir]... [-D name[=value]]... [-s emitters] [-o dir] [-u] [-p] [--dump] file.idl`. The front end so far:
- `mod.rs`: `parse_source` / `parse_file` / `parse_in_memory` run the preprocessor (`__SOMIDL__` defined) and the parser;
- `ast.rs`: the syntax tree (`Definition`, `Interface`, `InterfaceItem`, `Operation`, `Attribute`, `TypeDecl`, `Type`, `ImplItem`);
- `parser.rs`:
  modules, interfaces and forward declarations, attributes, operations (`in` / `out` / `inout`, `oneway`, `raises`, `context`), `typedef` / `struct` / `enum` / `const` (constant expressions see earlier constants), the basic types,
  `string<n>`, `sequence<T, n>` (a `>>` closes two), arrays, and the implementation section (`releaseorder`, class modifiers, member modifiers, instance variables, `passthru`).
  `exception` and `union … switch` (labels kept as written); modules, structs and sequences nest at most 32 deep;
- `dump.rs`: `--dump`, the tree as indented text;
- `emit_c.rs`:
  the C emitters `h`, `ih`, `c`, `def` and the C++ ones `xh`, `xih`, `xc` (the usage bindings as C++ classes over `som.xh`'s `SOM_CPP_CLASS`; the rest as in C) for the interfaces of the main file (`Interface::file` 0; included files only declare).
  `Emitter` knows every interface (its callstyle, C name `Module_Interface`, SOM name `Module::Interface`, and methods:
  operations, then attribute accessors) and interface-level typedef, and gathers the sequence types it meets (`_IDL_SEQUENCE_<T>`, emitted before the declarations);
  `class` checks what the stage covers and gathers a `Class` (parent, prefix, versions, metaclass, methods in release order, overrides, instance variables and attributes' data, the accessors the bindings implement);
  `usage`, `implementation` and `template` write the text; overrides take the signature of the ancestor that declares the method (`find_method`).
  `<Class>NewClass` makes its parent and metaclass, then calls `somBuildClass` with a layout-1 `somStaticClassInfo`;
- `samples/som_idl_test` (GCC / clang; also Open Watcom's hello and animals) and `samples/som_test`'s hello and animals (Open Watcom) build from generated bindings; `samples/som_test/include/somapi.h` has what they need beyond that sample `som.h`.
- Tests:
  the unit tests in `somidl.rs` (each construct, errors with their places, the command line, Open Watcom's `hello.idl` and `animals.idl` read in place, each emitter's output, what is refused, the template kept), `somidl_parses_open_watcom_s_som_samples`, `som_idl_classes_built_by_gcc_run`, and the `somidl` fuzz target.

**`src/rc.rs`, `src/bin/os2rc.rs`** — the resource compiler of the C SDK (ADR-0099): `os2rc [-I dir] [-D name=value] [--po FILE.po] in.rc -o out.res`.
The program is the command line; the compiler is a module of its own, which the tests of `src/texts.rs` use too.
- **`--po`** (ADR-0237): only strings, menus and dialogs are written, each text replaced by its translation, in code page 1208.
- **Preprocessor:** `src/cpp.rs`, with `RC_INVOKED`, `__WARPINE_RC__` and `__OS2__` defined, `RCINCLUDE`, and only `.rc` / `.dlg` includes emitting lines (headers give their directives).
- **`Parser`:** one statement after another, into `Resource`s. String and message tables gather into bundles, written after the rest.
- **Encoders:** `encode_menu`, `encode_dialog` (items depth first, then the pool: class name, text, control data, presentation parameters), and `write_res` (the classic `.res` format).
- **The oracle:** every layout and default matches Open Watcom's `wrc -zm`:
  - `os2rc_matches_open_watcom_wrc` compares the samples' scripts and `tests/rc/*.rc` resource by resource whenever Open Watcom is installed;
  - three unit tests keep `wrc`'s bytes for scripts that exercise every structure.

  When `os2rc` learns a statement, add a script for it to `tests/rc/`.

**`sdk/`** — the SDK for GCC and clang (ADR-0096, ADR-0101, ADR-0103).
- **Headers:**
  - `include/os2.h` includes everything; `INCL_*` are accepted and select nothing (ADR-0101);
  - `os2/os2def.h` has the types and conventions (`APIENTRY` is cdecl);
  - `os2/dos.h` has the Dos* and Que* calls, their structures and flags;
  - `os2/errors.h` has the `ERROR_*` codes;
  - `os2/sub.h` has VIO, KBD and MOU;
  - `os2/pm.h` has the PM calls (ADR-0097, ADR-0098), packed to 2 bytes; its first constant blocks were written from Warpine's own values;
  - `os2/pmshl.h`, `os2/pmstddlg.h`, `os2/pmhelp.h`, `os2/pmspl.h` (ADR-0100) have PMSHAPI, PMCTLS / PMDRAG, HELPMGR and PMSPL; `os2/pmctl.h` (ADR-0101) the standard controls' messages and structures, DDE, tracking, bundles and the spooler's queries; `pm.h` includes them.
  - `os2/uconv.h` (UCONV's conversions:
    `UniCreateUconvObject`, `UniUconvToUcs`, `UniUconvFromUcs`, `UniFreeUconvObject`; included by `os2.h`, and `uconv.h` beside it), `os2/unidef.h` with `os2/ulsitem.h` (LIBUNI's calls and items; included as `unidef.h`, not by `os2.h`), `rexxsaa.h` (REXX / REXXAPI), `os2me.h` (MCI), `pmerr.h`, `time.h`, `locale.h` (ADR-0235), `stdint.h`, `unwind.h` (ADR-0101, ADR-0103).
  - SOM (ADR-0122):
    `som.h` (the root classes), `som.xh` (the root classes as C++ classes, ADR-0061), `somapi.h` (the kernel, the data exports as macros over `WrpSomDataExport`, the initializer protocol's structures, TypeCodes with the inline `TypeCode_parameter` and the `TC_*` macros), `somcdev.h` (the binding macros, `SOM_InitBegin` / `SOM_DestructEnd` …, handing an inherited initializer to `WrpSomInitWalk`);
    `somobj.idl`, `somcls.idl`, `somcm.idl` and `somtypes.idl` for `somidl`.
    `check-headers` reads the `som*.h` files too, `SOMLINK` declarations included. `samples/c_som_test` uses them.
  - The Interface Repository (ADR-0145): `src/somidl/ir.rs` builds records from the syntax tree (`build`:
    every definition, included files' too; names resolved from the innermost scope; recursive structs as `tk_self`; each attribute's accessors as operations), merges them into an existing file (`merge`:
    same ids replaced in place, a redefined interface's lost members dropped) and reads and writes the format (`read` bounds the file, counts and TypeCode depth; the `somir_file` fuzz target round-trips it).
    The `ir` emitter (`-s ir`, or `-u`) updates the last file of `SOMIR`.
    On the guest side `sdk/somir/` holds the eleven classes (IDL in `sdk/include`, file stems from the Reference, `SOMIR_CLASSES` in `sdk/Makefile`) and `irstore.c`:
    the files read once per process into `IrRec`s (a file not well formed is dropped whole), the live record per id, children by `defined_in`, TypeCodes built through `WrpTypeCodeNewV`, objects made by kind and filled through their `_set_` methods (which copy), and the cache `release_cache` empties.
    `sdk/Makefile` also builds `$(OS2_SOM_IR)` from `somobj`, `somcls`, `somcm` and the framework's IDL.
    The kernel's `somInterfaceRepository` (`som.rs`, 3413) calls the `Repository` class's `somNew` through a call chain; without the class it first calls `somFindClsInFile("Repository", "SOMIR")` (`ChainThen::SomIrClassLoaded`).
    `sdk/Makefile` links the same objects into `$(OS2_SOMIR_DLL)` with `lx-link --dll`, exporting the eleven `NewClass` procedures; each class's IDL names `dllname = "somir.dll"`.
    `somLocateClassFile` / `somFindClass` read `dllname` through `som_ir_dllname` (`ChainThen::SomIrRepository`, `SomDllName`).
  - The Workplace Shell classes (ADR-0129): `wpobject.idl` (with `wptypes.idl`, stand-ins for os2.h's types) is compiled by `somidl` when the SDK is built:
    the usage bindings into `$(OS2_BUILD)/include` (searched by `OS2_CFLAGS`; not under `check-headers`, being generated), the implementation bindings into `$(OS2_BUILD)/wps`, and `sdk/wps/wpobject.c` into `$(OS2_BUILD)/libwps.a` (`make wps`; part of `all` when `somidl` is built).
    A new class goes the same way:
    its IDL in `sdk/include` (with a `filestem`, so its subclasses' headers include its own), its C in `sdk/wps`, its name in `WPS_CLASSES` (`sdk/Makefile`).
    What the classes share inside the library (the awake-object list, the saved values as a record, `WPAbstract`'s profile format) is in `sdk/wps/wpsint.h`; the host's PMWP object calls (`pmwp_objects.rs`, ADR-0130) read and write the same profile names, which `wps_setup.rs` gives on the host side with the setup-string rules (no `Loader`:
    the `wps_setup` fuzz target includes it).
    `WinCreateObject` writes a record without saved values and queues setup in `WrpWPS:Pending`; `wrp_wps_awaken` makes such an object (`wpSetupOnce`) and applies a queue to others, `wrp_wps_apply_pending` to awake ones.
    `WPFileSystem` (`wpfsys.c`) keeps the same record (`wrp_wps_record_make` / `wrp_wps_record_parse`) in its file's `WARPINE.WPSTATE` EA and the title in `.LONGNAME`, through `DosSetPathInfo` level 2 / `DosQueryPathInfo` level 3; its awake objects are listed by qualified name (`DosQueryPathInfo` level 5).
    Free names for copies and new files come from `free_name_in` (`Name (2).ext` …).
    File handles (`WrpWPS:FileHandles` / `FilePaths`) are re-keyed by the host on every `DosMove` (`dos_move` → `Loader::wps_files_moved` → `Store::follow_move` in `pmwp_objects.rs`, the drive manager unlocked first:
    profiles before drives), so `wpfsys.c`'s `follow_move` moves only its awake objects.
    `WPFolder` (`wpfolder.c`) keeps a doubly linked content list (`WrpFolderItem`, its items locked by `wpPopulate` flagged); `WPFileSystem`'s `wpUnInitData` takes an object out of its awake parent's list, so nothing in a list is ever freed.
    The host's `FEA2LIST` parser is `src/loader/ea_list.rs` (no `Loader`; the `fea2_list` fuzz target includes it).
    Settings notebooks (ADR-0144) are `wpsettings.c`, library code without a class of its own (`WPS_EXTRA`, beside the folder picker `wppick.c`):
    the view, `wpInsertSettingsPage`'s work (each page subclassed so `WPSETTINGS_HELP` shows its panel), the built-in pages (class `WrpSettingsPage`; IDs 100–524:
    General, Window, Program, Sort and the File pages, whose EAs go through `ea_text` / `set_ea_text`) and the views' frames (`wrp_wps_view_buttons`, and a subclass hiding a view minimized under `MINWIN_HIDDEN`); the classes' methods call it.
    `WPFolder`'s sort (`by_sort`, the sortable details fields from `details_fields`) is in `wpfolder.c`. `samples/wps_object_test` subclasses `WPObject`.
    The same objects also link into `WPSCLS.DLL` (`$(OS2_WPS_DLL)`, ADR-0162), exporting each class's and metaclass's `NewClass`, `ClassData` and `CClassData` (`WPS_EXPORTS`; `WPTransient` and `WPShadow` have no metaclass of their own):
    an LX import fixup reaches a guest DLL's exported data, so the bindings' class data work across the DLL. A new class adds its names there.
    The registry's class loading is `wrp_wps_find_class` (`wpabstract.c`). `samples/wps_dll_test` loads a `WPAbstract` subclass from a DLL of its own.
    The Drives folder is `wpdrives.c` (`WPDrives`, its `wpPopulate` adding a disk per drive), `wpdisk.c` (`WPDisk`, `wrp_wps_disk_object` finding a drive's disk by `<WRP_DRIVE_X>` or making it, which `wpQueryDisk` in `wpfsys.c` also uses;
    its Details page is `WRP_PAGE_DISK` in `wpsettings.c`; `wrp_wps_disk_report` makes Check disk's report);
    an abstract object's folder is kept in `WrpWPS:Locations` (`wrp_wps_set_location` / `wrp_wps_add_located` in `wpabstract.c`, which `WPFolder`'s `wpPopulate` calls;
    the host's `WinCreateObject` records it too, ADR-0130) and `wprootf.c` (`WPRootFolder`, which `class_for` in `wpfsys.c` gives a root directory); `wrp_wps_make_system_folder` makes `<WP_DRIVES>` a `WPDrives`.
    The Workplace Shell process (ADR-0162) is `apps/wpshell/wpshell.c`:
    it creates `\PIPE\WARPINE\WPS` (which sets `SharedState::wps_shell` in its host, so its own `Win*Object` calls stay local), serves one request per connection on a thread of its own, and hands each to its main thread (`WinPostMsg` and an event semaphore).
    The host side is `Workplace::shell_call` in `pmwp_objects.rs` (`Workplace` holds the object calls by name, the `Win*Object` calls read their guest strings and call it, and so do REXXUTIL's object functions through `Workplace::rexx`, ADR-0084) (`shell_request` writes the format the shell parses:
    the operation, two numbers, four strings with 16-bit lengths; the answer a 32-bit number), used by `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject` and `WinOpenObject` before they fall back to the records.
  - The Workplace Shell process (ADR-0162): `apps/wpshell/wpshell.c` serves `\PIPE\WARPINE\WPS`; the host's side is `pmwp_objects.rs`.
    `shell_call` sends a request (operation, two numbers, four strings with 16-bit lengths; a 32-bit answer) with a 5-s deadline and gives `None` when no shell serves or the caller is the shell (`SharedState::wps_shell`, set when a process creates that pipe), so create, set and destroy fall back to the profile records.
    Open, move, copy and shadow need a shell:
    `shell_needed` starts one through `with_started_shell`, which holds a process-wide lock, retries the call, starts `C:\WARPINE\SHELL\WPSHELL.EXE` with `Loader::start_session_program` (`process.rs`:
    a session process in no child table, null standard handles, reaped by a thread) and waits up to 15 s for a new pipe socket (a different inode from one a dead shell left).
    In the shell, the pipe thread posts each request to the main thread's object window and waits on an event semaphore; an instance is disconnected only after the client closed its end.
  - TCP/IP (ADR-0173):
    `types.h` (the `u_*` types, the count-and-array `fd_set` with inline `FD_ISSET` / `FD_CLR`, `timeval`), `sys/types.h`, `sys/socket.h` (SO32DLL's calls, `os2_select` too; BSD 4.3 `sockaddr` with a 16-bit family, OS/2's option numbering), `netinet/in.h`, `arpa/inet.h`, `netdb.h`, `sys/ioctl.h`, `sys/uio.h`, `resolv.h` and `nerrno.h` (`SOCBASEERR` 10000 plus the BSD number).
    They follow TCP/IP 4.0, not Open Watcom's BSD 4.4 headers (TCPIP32), so the layout test compares only `hostent`, `servent`, `protoent`, `iovec`, `fd_set`, `timeval` and `linger`.
    `inet_makeaddr` returns its `in_addr` in EAX as OS/2's `_System` does, while i386 GCC returns structures in memory:
    the import is declared returning a `u_long` (`_wrp_inet_makeaddr`, linked as `inet_makeaddr` through `OS2_IMPORT`, which `check-headers` follows) under an inline wrapper with a symbol of its own.
    `samples/c_socket_test` uses them.
  - `os2im.h` (`os2/im.h`, included by `os2.h`; ADR-0215): the input method calls of programs, OS2IM. Open Watcom has no such header, so `samples/im_test` is built by GCC or clang.
  - `wrpime.h` (ADR-0215): the interface for input method engines, functions of the C library (`libc/wrpime.c`), no imports:
    `WrpImeServe`, `WrpImeServeOver` (any stream), `WrpImeCheck`.
    An engine is a WE DLL that exports `WrpImeEngine`; `Loader::load_library_program` (`loader/module_load.rs`) makes it what its process runs, and `apps/common/rust_engine.mk` builds one in Rust.
    `samples/we_test_engine` is an engine on it, `apps/codeinput` and `apps/tableinput` are on the Rust crate's `ime`; their logic (`lookup.rs`; `table.rs`, the `.cin` reader, and `compose.rs`) is pure code that `src/input/sdk_tests.rs` runs on the host.
    The tables are made by `apps/tableinput/tables/make_tables.py` from a pinned clone of OpenVanilla, their only source.
    `apps/bopomofo` (ADR-0229) is glue over libchewing:
    `compose.rs` (keys to its `Editor`, its state to an `Answer`), `saved.rs` (the checksummed file of learned words, tested on the host) and `main.rs` (the files).
    `vendor/setup_chewing.sh` fetches the library at pinned commits, patches it (`vendor/chewing-port`) and builds the dictionary; `crates/std-subset`, a library named `std`, gives such ported code what of `std` needs no system.
  - `include/c++/`: the C++ headers (ADR-0103), `<new>`, `<exception>`, `<typeinfo>`, `<initializer_list>`, `<utility>`, `<stdexcept>` and the `<c…>` wrappers.
  - `gen_api check-headers` counts the entries of their modules that the headers do not declare yet.
  - **Layouts:**
    `tests/sdk_layout/layout.c` prints every structure's size and field offsets, 159 structures, built by Open Watcom with its headers and by GCC and clang with the SDK's; `sdk_structure_layouts_match_open_watcom` compares the three.
    Add a structure to `fields.inc` when the SDK gains one Open Watcom also has.
- **Pascal calls:** each subsystem call is one `OS2_PASCAL_API(ret, Name, (params), (reversed params), (reversed args))` line.
  It declares the import `_os2p_Name` (stdcall, the arguments reversed and widened, linked as `Name`) and an always-inline `Name` in the documented order, linked as `_os2i_Name` so the two never share a symbol (clang would otherwise call the wrapper as the import).
- **The runtime** (`libc/`):
  - `crt0.c`: `argv` / `envp`, the init arrays, `exit(main(...))`, the program's `__dso_handle`;
  - `dll0.c` (ADR-0101): a DLL's `_DLL_InitTerm` (weak): on attach the thread-local words, the init arrays and `__dll_initialize`; on detach `__dll_terminate`, the DLL's `__cxa_atexit` destructors and the fini arrays;
  - `stdlib.c`:
    `exit`, `atexit` and `__cxa_atexit` / `__cxa_finalize` (one list, newest first), `getenv`, conversions, `qsort`, the runtime's lock (its owner's thread id; one whose owner has ended is taken over), and the thread-local words `crt0` / `dll0` allocate:
    `errno` (`__errno_location`, ADR-0098; a WE program's is a thread-local variable) and two for the C++ runtime (`__libc_cxx_globals`);
  - `time.c`, `scanf.c` (ADR-0101):
    `<time.h>` on `DosGetDateTime` (64-bit `time_t`), the scanf family (one engine over a string or a stream, so `fscanf` / `vfscanf` / `scanf` / `vscanf` too; `%[` sets; a number's characters taken while they can make one, a string's unused ones stepped back over, a stream's kept consumed; a number of any length in a buffer that grows);
  - `msgstub.c`: `__warpine_DosGetMessage`, which adds the message segment MSG.6 takes before its arguments: `__warpine_message_segment`, a weak reference that `lx-link` defines when `.msg` files are bound (ADR-0105), else 0;
  - `setjmp.c` (ADR-0110):
    `setjmp` / `longjmp` in assembly; the buffer keeps EBX, ESI, EDI, EBP, ESP, the return address and `fs:[0]`, and `longjmp` unwinds the handlers registered since with `DosUnwindException( head, NULL, NULL )`; built, like the whole C library, with `-fasynchronous-unwind-tables`;
  - `malloc.c`: first-fit, 16-byte aligned, arenas from `DosAllocMem`;
  - `stdio.c`:
    streams on OS/2 handles, writes straight through; each public function is `WITH_STREAM(f, …)` around a `do_…` one, which has the stream's recursive lock;
    `exit` closes the streams without their locks, and a `FILE` is never freed, only used again; positions go through `DosSetFilePtrL`;
    `freopen` (a standard stream keeps its handle number through `DosDupHandle`), `tmpnam` (`T` + four hex digits of the process id + three of a counter `.TMP`, in TMP's or TEMP's folder) and `tmpfile` (made only where no file has the name, removed when it closes);
  - `printf.c`:
    the formatter; doubles are rounded once, ties to even, on the digits `dtoa.c` gives; `%a` / `%A` straight from the bits, as glibc prints them (normalized, subnormals `0x0.…p-1022`, a rounding carry giving `0x2`);
  - `dtoa.c`: the exact decimal digits of a double, from its mantissa and exponent with word-array arithmetic (no floating-point instructions);
  - `strtod.c`: the inverse, correctly rounded:
    the digits as a big integer, times or divided by a power of ten, rounded once (ADR-0100); `strtof` and `strtold` too, through one rounding step that takes the format (`fpfmt`:
    `float`, `double`, the x87's 80-bit `long double`), its big integers (640 words, for `long double`'s range) in one heap block per call, the quotient's 67 bits in two divisions (ADR-0100 addendum 2026-12-11 (2));
  - `strtod.c` also holds `fma` / `fmaf` / `fmal` (its big integers and `round_to`:
    the exact product plus the aligned addend, a far smaller operand shrunk to a sticky bit; ADR-0100 addendum (3));
    `mathfl.c` the neighbours, `remquo`, `erf` / `erfc` (series and continued fraction) and the gamma functions (Stirling with the recurrence; near 1 and 2 the series of log Γ(1+z), its ζ(k)/k coefficients in `LGAMMA1P`);
    `fenv.c` `<fenv.h>` on the x87's words and, for WE, `MXCSR` (`HAVE_MXCSR`); `rintl` follows the current rounding mode;
  - `wide.c`: `<inttypes.h>`'s `imaxabs` / `imaxdiv` / `strtoimax` / `strtoumax` and `<wchar.h>`'s locale-free string functions;
  - `math.c`: `<math.h>` on the x87 instructions; the rounding and exponent functions on the bits;
  - `mathfl.c` (ADR-0100):
    the `long double` functions on the x87 itself (`frndint` under a rounding mode set in the control word, `fxtract`, `fprem` / `fprem1`, `f2xm1` / `fyl2x` / `fyl2xp1`, `fsin` / `fcos` / `fptan` after reducing past 2^63), the `float` ones as their `double` ones rounded (`narrowf`:
    a result past `float`'s range is `ERANGE`), and C99's others (`copysign`, `fmin` / `fmax` / `fdim`, `exp2`, `expm1`, `log1p`, `cbrt`, the inverse hyperbolics, `rint` / `nearbyint` / `lrint` / `lround` and their `long long` forms, `scalbn`, `remainder`, `logb` / `ilogb`) for the three types; `math.h` adds `fpclassify` and the comparison macros over the compilers' builtins;
  - `string.c`;
  - `divdi3.c`: 64-bit division.
  - **How a function fails** is in `targets/libc_errors.toml` (ADR-0248), read by `loader/call_errors.rs`:
    a new function needs its entry there, an `errno` it sets its line, and `samples/libc_errors` a check; `gen_api`'s and the integration tests say what is missing.
- **The C++ runtime** (`libcxx/`, ADR-0103):
  - `unwind.c`: the base unwinder.
    It finds FDEs by scanning its module's `.eh_frame`, then (ADR-0107) the tables of the module holding the PC (`WrpQueryUnwindTables`; its constructor registers its own with `WrpRegisterUnwindTables`, its destructor deregisters them).
    It runs the call-frame instructions and the DWARF expressions of realigned frames, unwinds in two phases, removes the OS/2 handler registrations of the frames it leaves (`DosUnsetExceptionHandler`), and jumps to the landing pad;
    ADR-0110:
    `install` unwinds the records below the landing pad's stack with `DosUnwindException` (their handlers see `EH_UNWINDING`), and with them any off the stack that was registered since the oldest of them;
    one off the stack alone stays, as nothing says whose frame it was;
    `step` crosses an exception handler's frame when its return address is `XCPT_RET_TRAP`, loading the registers from the handler's CONTEXTRECORD argument (`enter_trapped_context`), and marks that frame a signal frame for hardware codes and `XCPT_SIGNAL` (`trapped_at_ip`;
    `_Unwind_GetIPInfo`).
    In a 32-bit program `step` also crosses a call Warpine made into it, whose return address is `CALLBACK_RET_TRAP`, into the frame that called the API (`enter_api_caller`, ADR-0207):
    `WrpQueryCallbackCaller` gives that frame's return address and stack pointer from the vCPU thread's `callback_stack` (`loader/callback_leave.rs`, the frame whose `call_cfa`, recorded by `vcpu.rs`'s `set_up_callback`, is the CFA given;
    the callee-saved registers are already right), and in phase 2 `WrpLeaveCallback` drops the call's frames; a call whose API has work left answers `ERROR_NOT_SUPPORTED`, so phase 1 stops there and the program ends through `std::terminate`.
    The personality uses the IP as-is for a signal frame and lets an exception pass a trapping instruction outside every call site;
  - `cxa_exception.cc`: `__cxa_*`, `__gxx_personality_v0` (the LSDA), `std::terminate`, the guards.
    `__cxa_end_catch` frees through `_Unwind_DeleteException`, so the throwing module's runtime frees its own allocation; a thrown object has a reference count (`std::exception_ptr`:
    every reference dropped goes through that cleanup, the object destroyed with the last), and `__cxa_rethrow_primary_exception` throws a dependent exception, a header of its own naming the primary object, so one object may be in flight twice;
    the caught stack and uncaught count come from `__libc_cxx_globals`, in Warpine's per-thread runtime block (`WrpQueryRuntimeBlock`, `RUNTIME_BLOCK` in `constants.rs`), which every module shares;
  - `typeinfo.cc` (with `cxxabi_internal.h`): the ABI's `type_info` classes, catch matching, `__dynamic_cast`; the fundamental types' `type_info` objects are emitted there;
  - `new.cc`, `stdexcept.cc`.
- **Building:** `sdk/Makefile` builds `build/<compiler>/crt0.o`, `dll0.o`, `libos2c.a` and `libos2cxx.a` (with g++ or clang++). GCC builds the runtime with `-fno-tree-loop-distribute-patterns`, so `memset` never becomes a call to itself.
- **`os2.mk`:** a program includes it for `OS2_CFLAGS`, `OS2_CXX` / `OS2_CXXFLAGS`, `OS2_CRT0`, `OS2_DLL0`, `OS2_LIBC`, `OS2_LIBCXX` and `LX_LINK`.
  - The flags keep the host's headers out (`-nostdinc`, then the SDK's and the compiler's own) and tell each compiler the stack is only 4-byte aligned (`-mincoming-stack-boundary=2`, `-mstack-alignment=4`).
  - `_System`, `__syscall` and `_Optlink` are defined as nothing.
  - C++ is compiled hosted, since a freestanding clang++ mangles `main`.
- **Samples with GCC and clang** (ADR-0101):
  `samples/build_sdk.sh gcc|clang [sample...]` builds every C sample into `samples/build/<cc>/`; its `build_special` has the rules for the DLL samples, the `-D` variants and the SOM samples.
  The samples of its `SKIP` list (the SDK's own, whose Makefiles build them with either compiler, the Rust guests, Open Watcom's only) are left out, and one named on the command line is refused with the `make -C samples/NAME CC=…` that builds it, rather than compiled as a plain sample.
  `CC_CMD` and `OUT_TAG` select another compiler, such as the pinned ones in `vendor/pinned/` (`vendor/setup_compilers.sh` builds their Podman image from a base pinned by digest and a dated Debian snapshot).
- **The check:** `gen_api check-headers` (and its unit test) checks:
  - every call the headers declare (`APIENTRY`, `EXPENTRY`, `OS2_PASCAL_API`) is in `targets/os2api.def`;
  - Pascal is used exactly for VIOCALLS / KBDCALLS / MOUCALLS;
  - every integer `#define` (plain, negative or cast) equals Warpine's integer constant of that name, where Warpine has one (constants.rs's own test holds those to the toolkit).

  A new declaration is a line in the right header plus, if the call is new, its def entry.

**`crates/warpine-os2-sys`** — `#![no_std]` raw OS/2 API bindings for 32-bit and WE programs. `src/api.rs` is generated from the C SDK's `os2.h` by `gen_api gen-rust-sys` (ADR-0015, `src/bin/gen_api/rust_sys.rs`):
- clang reads the headers for each width (`-m32`, `-m64`):
  its JSON syntax tree for the declarations, `-fdump-record-layouts-complete` for every structure's size, alignment and field offsets, and an enumerator per object-like macro for each constant's value and type;
- the declarations are followed to their header through the JSON text, since clang names a file only when it changes (`top_level_files`);
- types are parsed from clang's printed form (`parse_type`) and spelled per width (`Names::rust`: C's `long` as 32 or 64 bits);
- an item whose spelling differs between the widths is written twice under `cfg(target_arch)`;
- every structure's layout is asserted at compile time; packing (`packed(N)`) and alignments of their own (`align(N)`) are read back from the layout;
- bitfields are units of the structure's alignment with accessors;
- the Pascal calls keep their reversed import, `_os2p_<Name>` (`stdcall` for LX, System V for WE), behind a wrapper in the documented order;
- an unnamed structure or union inside another (`in6_addr`'s `__u6_addr`) is written before it as `<outer>_<member>` (`in6_addr_u6_addr`), and `typedef struct { … } X` as `X`;
- the headers outside `os2.h` are units of their own (`rust_sys::UNITS`:
  the C that includes them and the header files taken), each a module that uses `api`'s types: `sockets` (the TCP/IP headers with `poll.h` and `unistd.h`:
  TCP/IP 4.0's calls for 32-bit programs, TCPIP64's for WE ones, which `warpine_os2::net` calls), `rexx` (`rexxsaa.h`) and `som` (`som.h`, `somapi.h`, `somcdev.h`; `SOMLINK` read as a calling convention).

`lib.rs` re-exports it and keeps TCPIP64's hand-written declarations, which `os2.h` does not include.
`check-rust-sys` and `the_generated_rust_bindings_are_current` fail when it is stale (the test only with the clang major version the file records); `generated_rust_api`, a test module of `gen_api`, compiles it for the host, holding the x86_64 assertions; building a Rust sample for 32-bit holds the others.

**`crates/warpine-os2-rt`** — Runtime shim providing `_start` (calls `os2_main() -> u32` then `DosExit`), a `#[panic_handler]` (calls `DosExit(1,1)`), and a `#[global_allocator]` backed by `DosAllocMem(PAG_READ|PAG_WRITE|PAG_COMMIT)` / `DosFreeMem`.

**`crates/warpine-os2`** — Ergonomic safe wrappers, re-exporting the raw bindings as `sys`:
`mod file` (write_stdout/write_stderr), `mod ime` (an input method engine:
the trait `Engine`, `Answer`, `run`, the macro `ime_engine!` that exports it;
the messages in `ime_wire.rs`, pure code tested on the host), `mod memory` (alloc/free/set_mem), `mod process` (exit), `mod thread` (sleep/create/wait/kill), `mod vio` (write_tty/get_cur_pos/set_cur_pos), `mod kbd`, `mod pm` (`Anchor` and `Queue`, released when dropped;
`register_class`, `create_std_window`, `paint`, `fill`, `text_at`, `post`, `default`, the message loop `Anchor::run`;
child windows and controls, `create_child` with a `Class` (a name or a `WC_*`) and a `Place`, `child`, `send`, `set_text` / `text`, `message_box`, the `mp_from_*` / `*_from_mp` helpers, `pm::gpi`'s colour, lines and boxes;
resources:
`create_std_window_from` (`FCF_MENU`, `FCF_ICON`, `FCF_ACCELTABLE` from the program's resources), `Menu` (`of_frame`, `load`, `item_count`, `item_text`, `set_checked` / `is_checked`, `set_enabled` / `is_enabled`), `dialog_box`, `load_dialog`, `process_dialog`, `dismiss`, `default_dialog`, `set_item_text` / `item_text`, `send_item`, `destroy`;
`Menu`'s `push_item`, `set_item_text`, `delete_item`, `load_popup` and `popup`, `Accelerators` (`load`, `of`, `set_for`, `destroy`), `ValueSet` (`create` with its `VSCDATA`, `set_text`, `text`, `select`, `selected`), `Container`'s records by index (`text_at`, `select`, `selected`, `remove`), `Notebook::tab_text` and `remove_page`, `Clipboard` (open for its scope;
`clear`, `set_text`, which copies the text into giveable shared memory that `clear` or the next `set_text` frees, `text`), `Help` (`create` from a `HELPINIT` at the program's width, `associate`,
destroyed when dropped) and `pm::drag` (`Item`, `Info::new` for a source, freed when dropped, one string-handle reference given back for each field, the unsafe `Info::access` for the `DRAGINFO` a `DM_*` message names, `count`, `name`,
`operations`, `is_kind`, `renders`, `drag`);
`Container::set_columns`, `insert` (a `Row`:
text, icon and a `Cell` for each column, below another `Record` in a tree), `cell` / `set_cell`, `set_view`, `expand`, `first` / `next` / `first_child` / `parent`, `Clipboard::set` (several `Content`s of one thing:
a text, a `Bitmap`, bytes in a `Format` of the program's own), `bitmap`, `own`, `gpi::with_font` (a `Font` for as long as the closure runs), `text_width`, `Memory` (a presentation space in memory) and `Bitmap` (made of pels, drawn into, drawn, read), and `drag::Transfer` (the target's side of rendering:
`prepare`, `render`, `end`), `Request` and `Rendered` (the source's);
a program's resources come from an `os2rc` script that its `build.rs` compiles and hands to `lx-link` (`cargo:rustc-link-arg=<the .res>`), as `samples/rust_pm_controls/build.rs` does (`os2rc` on PATH, or `OS2RC`);
`samples/rust_pm_hello`, `samples/rust_pm_controls`, `samples/rust_pm_more` and `samples/rust_pm_data`, built for both widths by `rust_pm_hello_runs_as_lx_and_we`, `rust_pm_controls_run_as_lx_and_we`, `rust_pm_more_runs_as_lx_and_we` and `gui_rust_pm_data_runs_as_lx_and_we`), `mod net` (WE sockets).

### Build

```bash
rustup toolchain install nightly-2026-11-15 --component rust-src  # the dated nightly the guest crates pin
cargo build --bin lx_link && cp target/debug/lx_link ~/.cargo/bin/lx-link

cd samples/rust_hello
cargo build \
  -Z build-std=core,alloc \
  -Z build-std-features=compiler-builtins-mem \
  -Z json-target-spec \
  --target ../../targets/i686-warpine-os2.json
```

**Why nightly.** The Rust code of the guest crates, the samples and Warpine's Rust tools (FIND, SORT, MORE) needs no unstable language feature: stable Rust would compile it. The build is what needs nightly:

- **Custom targets.** `i686-warpine-os2` and `x86_64-warpine-we` are not targets Rust ships. They are described by `targets/*.json`, and only nightly reads a target from a file (`-Z json-target-spec`).
- **A standard library built from source.** Rust ships prebuilt `core` and `alloc` only for its own targets.
  For Warpine's they are compiled with the program (`-Z build-std`, from the toolchain's `rust-src` component), which is nightly-only too.

The risk is held down by a dated nightly (`nightly-2026-11-15` in each guest crate's `rust-toolchain.toml`), changed only on purpose.
The CI image installs it with `rust-src`, so CI builds and tests the Rust guests.
Without it, `make -C apps` skips the Rust tools with a message, and their tests skip.
Registering Warpine's targets in Rust itself, with a prebuilt standard library, is not realistic.
If both flags become stable, the pin can move to a stable toolchain.

### Pascal calling-convention trick for VIO/KBD

OS/2 VIOCALLS and KBDCALLS use Pascal convention: arguments are pushed left-to-right so the **last** argument ends up at ESP+4. Warpine's vcpu.rs does callee-cleanup (pops args after returning via `viocalls_arg_bytes`/`kbdcalls_arg_bytes`).

Rust has no `extern "pascal"`. The solution: declare VIO/KBD functions with `extern "stdcall"` and **reverse the argument order**.
Since stdcall pushes right-to-left, reversing the declaration makes the compiled push sequence match the Pascal layout Warpine expects, while stdcall's callee-cleanup prevents the Rust caller from also emitting `add esp, N`.

Example — `VioWrtTTY(pStr, cb, hvio)` in OS/2 Pascal order means ESP+4=hvio, ESP+8=cb, ESP+12=pStr. In the sys crate it is declared as:
```rust
pub fn VioWrtTTY(hvio: HVIO, cb: ULONG, pch: *const u8) -> APIRET;
```
Rust/stdcall pushes pch first (deepest), then cb, then hvio (top) → ESP+4=hvio ✓
