# ADR-0187: Memory above 4 GB for WE programs

- **Status:** Accepted (2026-12-11); implemented (2026-12-11); addendum (2026-12-11): `--gdb` above 4 GB; amended by ADR-0203 (2026-12-16: 64-bit guest-physical addresses in stages).
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0180 (WE's memory below 4 GB first, point 3).

## Context

WE programs (ADR-0179, ADR-0180) ran with all their memory below 4 GB, in the 256 MB of guest memory every Warpine process has.
Their allocator's region (`DYNAMIC_ALLOC_BASE` to `DYNAMIC_ALLOC_END`, 120 MB) was the limit, and an address at or above 4 GB was refused at the call boundary.
`doc/TODOs.md` asked for memory beyond 4 GB, with full 64-bit addressing: any call takes a pointer above 4 GB.

The host side of Warpine reaches guest memory through 32-bit guest-physical addresses. About 3,200 accessor calls and every API handler take `u32` addresses, and widening them all to `u64` would be a rewrite of the whole loader.

## Decision

WE programs get memory above 4 GB through a **window onto a pool of guest-physical memory below 4 GB**, so the host keeps its 32-bit addresses:

1. **The pool:** a WE process gets a second KVM memory slot (slot 1) of `WE_POOL_SIZE` (2 GB) at guest-physical `WE_POOL_BASE` (1 GB).
   That is past the 256 MB the 32-bit layout uses, and below the APIC and BIOS ranges.
   Its host memory is an anonymous `MAP_NORESERVE` mapping, so a page costs memory only once touched. 32-bit and 16-bit processes have no pool.
2. **The window:** WE threads' page tables map the pool at `WE_HIGH_BASE` (4 GB): virtual address `4 GB + n` is the pool's byte `n`.
   - PDPT entries 4 and 5 lead to the pool's two page directories, and those to its 4 KB page tables. The tables are 4 MB plus 8 KB at the pool's top, supervisor-only and protected (`guest_mem::protected`).
   - A pool page is present only while `DosAllocMem` has it allocated, with the page states of ADR-0114: commit, decommit, read-only, guard pages (`process_pte_at`).
   - The process tables' one-to-one large pages over 1–3 GB are taken away in a WE process. The program reaches the pool only through the window, never at its own addresses.
3. **Allocation:**
   `DosAllocMem` with `OBJ_ANY` in a WE process allocates in the pool (`pool_mgr`, the allocator of `managers.rs` over the pool's range) and gives the window's address.
   Without `OBJ_ANY`, it allocates below 4 GB as before. `DosFreeMem`, `DosSetMem` and `DosQueryMem` take window addresses.
4. **Every call takes window addresses:** at the WE call boundary (`we_exec.rs`, `Loader::we_lower`), a pointer in the window becomes its pool address, which the handlers reach as they reach any other guest address. Lowered this way:
   - pointer arguments;
   - the pointers inside converted structures (`STRUCT_CALLS`) and tables (`TABLE_CALLS`);
   - the read-and-written 8-byte places (`INOUT_PLACES`);
   - exception records, stacks and fault addresses (`we_xcpt.rs`, `we_fault_kind`).

   What a call writes into a pointer's 8-byte place is raised back to the window (`we_raise`).
   So is a pointer a call returns (TCPIP64's `inet_ntop` and `if_indextoname` give their destination back). Code addresses are not lowered:
   a thread's function (`DosCreateThread`) and an exit routine (`DosExitList`) lie in the program's objects, below 4 GB, and one above is refused.
   UCONV's in-out places are lowered only where they hold pointers; the counts beside them must still fit in 32 bits.

   A pointer is refused (`ERROR_INVALID_PARAMETER`) when it lies past the window, past the pool's allocatable part, or at the pool's own addresses below 4 GB, which the program has no mapping of.
5. **The interface list** (`SIOCGIFCONF`'s 64-bit `ifconf`, ADR-0181 addendum) takes its buffer in the window too.
6. **The host's reads** know where a region ends (`GuestMemory::region_end`): strings, `DosQueryMemState` and `DosSubSetMem` in the pool are bounded by the pool's end, not the low memory's.

## Consequences

- A WE program can allocate up to about 2 GB (2.75 GB since ADR-0203's addendum of 2026-12-18, the larger pool) more than the 120 MB below 4 GB, at addresses above 4 GB, and pass them to every call it may make, with no handler changed.
- **Unverified (Warpine's own):** the pool's place and size, the window's address, `OBJ_ANY` as the way to ask for it (OS/2's `OBJ_ANY` asks for memory anywhere in the address space, as here), and refusing the pool's own addresses.
- **Not done (`doc/TODOs.md`):**
  - guest-physical memory beyond 4 GB, a pool larger than 2 GB, or memory past the window, all of which need `u64` guest-physical addresses in the host;
  - PM for WE, when it comes, lowers its pointers at the same boundary.
- **Security:** the pool belongs to its process alone, as the low memory does.
  The pool's page tables are protected memory as the process tables are, and no guest pointer reaches them:
  the window ends at the pool's allocatable part, and `protected()` refuses them.
  Freed pool pages are not present, and reused ones are cleared (`pool_alloc_zeroed`).

## Tests

- **Unit:**
  - `a_we_pool_is_mapped_only_through_its_window` (`paging.rs`);
  - `the_window_lowers_and_raises_pool_addresses` (`we_exec.rs`: lowering, raising, `OBJ_ANY`, `DosFreeMem`);
  - `long_mode_tables`' window entries.
- **Integration:** `samples/we_hello high`, under `test_we_hello_from_gcc_and_clang` with GCC and clang:
  - `DosAllocMem(OBJ_ANY)` above 4 GB;
  - a file name, a write and a read through memory there;
  - `DosQueryMem`, a guard page reaching the program's handler, and `DosFreeMem`.

## Addendum (2026-12-11): `--gdb` above 4 GB

The GDB stub reads and writes a WE program's memory through the window as its calls do:
a client's data address goes through `we_exec::lower_address`, the function `Loader::we_lower` now calls too, so the window's addresses reach the pool's and the pool's own addresses below 4 GB, or any past the window, are refused (`Mode::data_addr`).
Breakpoints keep taking code addresses below 4 GB (`Mode::addr`), where a program's code lies.

**Warpine's own (unverified):** a page of the window that is reserved but not committed reads as zeros to the client, as the pool's memory is, though the program would fault there.

**Tests:**
`gdb_stub.rs`'s address test (the window with and without the pool, past it, the pool's own addresses) and `gdb_reaches_a_we_programs_memory_above_4_gb` (GDB prints a string above 4 GB, writes a byte there, and the program sees it).
