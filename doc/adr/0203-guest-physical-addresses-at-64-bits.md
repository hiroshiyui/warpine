# ADR-0203: Guest-physical addresses at 64 bits in the host, in stages

- **Status:**
  Accepted (2026-12-16); stage 1 implemented (2026-12-16), stage 2 (2026-12-18), stage 3 in part (2026-12-18), stage 4 open; the pool enlarged below 4 GB (addendum 2026-12-18, the larger pool); stage 4's first region past 4 GB (addendum 2026-12-18, stage 4's design, implemented 2026-12-18); its successor design proposed in ADR-0210.
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0187 (memory above 4 GB for WE programs through a window).

## Context

ADR-0187 gives WE programs memory above 4 GB through a window:
guest-virtual `WE_HIGH_BASE + n` is byte `n` of a 2 GB pool at guest-physical `WE_POOL_BASE` (1 GB).
The host keeps 32-bit guest-physical addresses, so the pool must lie below 4 GB, and its size is bounded by the room between the 32-bit layout's top (`GUEST_MEM_SIZE`, 256 MB) and the APIC / BIOS ranges below 4 GB.
`doc/TODOs.md` keeps the rest open: guest-physical memory past 4 GB, a larger pool, memory past the window.

The host reaches guest memory through `GuestMemory` (`guest_mem.rs`).
Above it, about 3,200 accessor calls and every API handler take `u32` addresses (`guest_read`, `guest_write`, `guest_slice_mut`, the `Loader` wrappers, the managers' tables).
Widening them all at once would touch nearly every module, and an address cut to 32 bits on the way would be silent.

## Decision

The host's guest-physical address becomes `GuestPhys` (`u64`), in stages, from the core outwards:

1. **Stage 1, the core (done).** `guest_mem::GuestPhys` is `u64`.
   `GuestMemory::ptr_at_phys(gpa, len)` and `region_end_phys(gpa)` look up the region (the low memory, a WE process's pool) for any 64-bit address, with no wrap and no range straddling two regions.
   `ptr_at` and `region_end`, which every `u32` accessor goes through, widen into them. Nothing past 4 GB exists yet, so `ptr_at_phys` refuses it.
2. **Stage 2, the region table.**
   `GuestMemory` keeps a list of regions (base, size, host mapping) in place of the low memory and the pool, so that a region past 4 GB is one more entry.
   KVM's memory slots follow the same list (`vm_backend`), and WE's page tables map the window onto the regions in order.
3. **Stage 3, the accessors.**
   `guest_read` / `guest_write` / `guest_slice_mut` and their `Loader` wrappers get `GuestPhys` forms, and the WE call boundary hands a lowered pointer's 64-bit address to them (`we_lower` returns `GuestPhys`).
   The `u32` forms stay for 32-bit and 16-bit code, for which every address is below 4 GB. Handlers move over as their structures need it:
   those reached from WE programs first.
4. **Stage 4, a larger pool and memory past the window.**
   With stages 2 and 3, `DosAllocMem(OBJ_ANY)` can allocate in a region past 4 GB, and the window's size is bounded only by the host's memory and KVM's limits.
   *(ADR-0213 addenda: from 2026-12-19 `OBJ_ANY` stayed in the pool and failed when it was full; since 2026-12-22 (round thirty-eight) it goes on in the area.
   `WRP_OBJ_AREA` asks for the area alone.)*

Each stage keeps every test passing. A stage that changes an accessor's type changes its callers in the same commit, so no address is cut to 32 bits between stages (the compiler finds each one).

## Consequences

- Stage 1 changes no behaviour: the same pointers as before, now computed at 64 bits. It gives the later stages one place to grow from.
- Stages 3–4 are recorded in `doc/TODOs.md` (Memory above 4 GB). Until stage 4, a WE program has the 2 GB pool of ADR-0187.
- **Unverified (Warpine's own):** the staging, and keeping the `u32` accessors for 32-bit and 16-bit code.
- Tests: `guest_mem.rs`'s `guest_physical_addresses_are_looked_up_at_64_bits` (the 64-bit core gives the 32-bit accessors' pointers; wrapping, straddling and addresses past 4 GB are refused).

## Addendum 2026-12-18: stage 2, the region table (round nine follow-ups)

- **`GuestMemory` holds a table of `Region`s** (`guest_mem.rs`): base, size, KVM slot and host mapping.
  The low memory is the first, slot 0, always there; the others are set once each, in order, by `add_region(base, size)`, which maps zeroed memory without reserving it and refuses a range not 2 MB aligned, an empty one, one overlapping a region already there, or one past the last of 8 slots (Warpine's bound).
  Adding the same range again gives the same region.
  Lookups (`regions`, `region_of`, `region_end_phys`, `ptr_at_phys`) read the table without a lock; only adds take one.
- **The pool is a region.**
  `enable_pool` adds the region at `WE_POOL_BASE` of `WE_POOL_SIZE`, and `enable_we_pool` (`paging.rs`) registers it with KVM under the slot the table gave it (slot 1, as before, being the first added) in place of a fixed slot number.
- **Past 4 GB.** A region past 4 GB is reached through the 64-bit core as any other; the `u32` accessors still reach only regions below 4 GB. Nothing adds one yet: WE's page tables map the window onto the pool alone until stages 3 and 4.
- No behaviour changes: the same pointers and slots as before.

**Warpine's choices (unverified):** the bound of 8 regions besides the low memory; 2 MB alignment.

Tests:
`guest_mem.rs`'s `guest_memory_is_a_table_of_regions` (the low memory first, the pool slot 1, a region past 4 GB reached at its host address, straddling, overlapping, unaligned and empty ranges refused, the slots' bound), with stage 1's test unchanged; the WE integration tests (29).

## Addendum 2026-12-18: stage 3, the accessors (in part; round nine follow-ups)

- **The 64-bit accessors.**
  `GuestMemory::read_phys` / `write_phys` / `read_bytes_phys` / `write_bytes_phys` and the `Loader`'s `guest_read_phys` / `guest_write_phys` / `guest_read_bytes_phys` / `guest_write_bytes_phys` take a `GuestPhys`.
  A range wholly below 4 GB (`guest_mem::low_address`) goes through the `u32` form and keeps every check it makes:
  Warpine's protected memory, the shared arena's holds, the thread-local page, the guest's read-only pages.
  Past 4 GB, the region holding the whole range is reached, with no range straddling two regions or 4 GB.
  No region past 4 GB holds Warpine's structures, the shared arena or the thread-local page, which all lie in the low memory; a later stage that puts one there must give these accessors its checks.
- **The WE call boundary.**
  `we_lower_phys` lowers a WE program's address to a `GuestPhys`; `we_lower`, for the handlers' `u32` arguments, is it narrowed, refusing an address past 4 GB.
  The boundary's own reads use the 64-bit forms:
  every call's stack arguments (`we_stack_arg`, in place of six copies of the same closure) and a call's return address.
- **Left (in `doc/TODOs.md`):**
  the handlers keep their `u32` addresses, and with them the structure conversions (`narrow`, `widen_back`) and the copies they make.
  Each moves to `GuestPhys` when its structures can lie past 4 GB, that is, with stage 4, which puts the pool past the window there.

No behaviour changes: every address the boundary reads today is below 4 GB.

**Warpine's choice (unverified):** past 4 GB only a region's bounds are checked (since stage 4's design, 2026-12-18: in the region past 4 GB, only pages the program committed, writable ones for a write; see that addendum).

Tests:
`guest_mem.rs`'s `the_64_bit_accessors_reach_past_4_gb` (a region past 4 GB read and written, its end and an address no region holds refused, a range straddling 4 GB not taken as a low address, protected memory refused through the 64-bit form);
`we_exec.rs`'s `the_window_lowers_and_raises_pool_addresses` (the 64-bit lowering, a stack argument read through the window, no wrap); the WE integration tests (30).

## Addendum 2026-12-18: the larger pool, below 4 GB

Stage 4 places the pool, or a second region, past 4 GB of guest-physical memory. Looked into again, that needs more than the handlers' arguments (stage 3):
the process's page tables are found by a `u32` address (`paging::process_pte_at`), the memory manager's allocators and `vmem`'s page states are keyed by `u32`, and `DosAllocMem` hands back a `u32`.
Each would become a `GuestPhys` before one page past 4 GB could be allocated, mapped and freed.

A step that needs none of that: **the pool grows to the most guest-physical memory below 4 GB holds.**

- **`WE_POOL_SIZE` is 2.75 GB** (`0xB000_0000`), from `WE_POOL_BASE` (1 GB) to 3.75 GB.
  The top 256 MB below 4 GB are left free, where a PC places its devices and its local APIC; Warpine registers none there (no in-kernel interrupt controller), but a later one would.
- **Its page directories follow the size** (`WE_POOL_DIRECTORIES`: one a gigabyte, rounded up, three here). The last is used for its first 384 entries, the rest not present; the window at `WE_HIGH_BASE` is 2.75 GB long, PDPT entries 4 to 6.
- **The one-to-one large pages over 1–3.75 GB** are taken away as before; those of 3.75–4 GB stay.
- The pool's host memory is still reserved without being committed (`MAP_NORESERVE`), so the larger pool costs nothing until it is touched; the session's cgroup (8 GB) bounds what is.

A WE program can now allocate up to about 2.7 GB with `OBJ_ANY` (its page tables take 5.5 MB of the pool's top), and pass it to every call as before: every address in the window still lowers to a `u32`.

Stage 4 proper, memory past 4 GB guest-physical, stays open in `doc/TODOs.md`, with what it needs first: the page-table lookup, the allocators and `vmem` at 64 bits, besides stage 3's handlers.

**Warpine's choices (unverified):** 2.75 GB; the 256 MB kept free below 4 GB.

Tests:
`paging.rs`'s `a_we_pool_is_mapped_only_through_its_window` (the three directories, the last one's entries past the pool not present, the one-to-one pages from 3.75 GB kept, the tables filling the pool's top) and `the_ring0_page_holds_the_threads_tss_and_stack` (PDPT entries 4 to 6);
`we_exec.rs`'s `the_window_lowers_and_raises_pool_addresses` (2.5 GB into the window, the last allocatable page);
`we_hello high` reserves 2.25 GB with `OBJ_ANY`, commits and writes its last page and frees it (13 checks, `test_we_hello_from_gcc_and_clang`).

### What stage 3 asks, call by call

`cargo run --bin gen_api -- we-calls-report` sorts the 986 calls WE programs may make by what they pass (as of 2026-12-18):

| Kind | Calls | What memory past 4 GB asks |
|---|---:|---|
| Values only | 334 | Nothing. |
| Plain pointers (buffers, data laid out alike) | 606 | The handler reads and writes through `GuestPhys`. |
| Structures `we_exec.rs` converts (`STRUCT_CALLS`, `TABLE_CALLS`) | 42 | Its conversion too (`narrow`, `widen_back`). |
| Data laid out otherwise, NULL only | 4 | Nothing until its layout is defined. |

By module, SOM (143 of 160) and DOSCALLS (105 of 161) have the most plain pointers, then PMGPI (99) and PMWIN (84). So stage 3 is about 650 handlers. With the larger pool none of them has to change yet: the order (DOSCALLS first) stays.

Not done, as they would change nothing while every window address fits in a `u32`:
a 64-bit route for the bulk-data calls (`DosRead`, `DosWrite`, sockets, `WrpIoSubmit`), and the registry's argument array at 64-bit words.
Both wait for stage 4's page tables, allocators and `vmem` at 64 bits, and are recorded with it.

Tests: `gen_api`'s `the_we_calls_report_sorts_calls_by_what_they_pass` (each kind from rows of the generated table's form and the conversion tables' entries; the real tables counted whole, every kind present).

## Addendum 2026-12-18: stage 4's design, memory past 4 GB

How stage 4 places memory past 4 GB of guest-physical memory without first moving the allocators, the page states and the page-table lookup to 64 bits (implemented 2026-12-18, `we_ext.rs`).

1. **A region of its own past 4 GB.**
   `WE_EXT_BASE` (guest-physical 4 GB) of `WE_EXT_SIZE` (3 GB), a region of `GuestMemory`'s table with its KVM slot (stage 2), its host memory reserved without being committed, added with the pool when a WE program starts.
   Where the host refuses the memory, the program runs with the pool alone.
2. **Its window.** WE's page tables map it at guest-virtual `WE_EXT_WINDOW` (8 GB):
   PDPT entries 8 to 10 lead to three page directories, those to 1536 page tables (6 MB).
   Not right after the pool's window (6.75 GB), which ends inside a directory: a window of whole gigabytes keeps the two apart.
3. **Its page tables below 4 GB.**
   The directories and tables are placed at the pool's top, under the pool's own (the pool's allocatable part shrinks by 6 MB), so every page-table entry is still written at a `u32` address by the code that writes the pool's; they are supervisor-only (mapped by no page table) and protected from guest pointers (`guest_mem::protected`).
4. **Bookkeeping in offsets.**
   The region is smaller than 4 GB, so an allocator (`MemoryManager`) and a page-state map (`vmem::PageMap`) of its own work in 32-bit offsets from `WE_EXT_BASE`:
   the types serve unchanged. Only a WE program's `DosAllocMem` allocates there; Warpine places nothing of its own in it.
5. **Which allocation goes there.** `DosAllocMem` with `OBJ_ANY` takes the pool first, and the region past 4 GB when the pool has no room for the block.
   *(ADR-0213 addenda: from 2026-12-19 `OBJ_ANY` stayed in the pool and failed when it was full; since 2026-12-22 (round thirty-eight) it goes on in the area.
   `WRP_OBJ_AREA` asks for the area alone.)*
6. **The calls that reach it.**
   `DosAllocMem`, `DosFreeMem`, `DosSetMem` and `DosQueryMem` take a WE program's 64-bit addresses through a route of their own at the call boundary (beside the exception calls'), reading and writing their places through `GuestPhys`.
   Every other call given a pointer there is refused as one given a pointer past the window is today (`ERROR_INVALID_PARAMETER`, PM's `PMERR_INVALID_PARAMETERS`), until its handler takes `GuestPhys` (stage 3, module by module; `gen_api we-calls-report`).
7. **Faults.** A page fault there goes to the region's page states, as one in the pool goes to the pool's: a guard page reaches the program's handlers, a stale entry is settled.
8. **Freed memory** is zeroed when it is handed out again, as the pool's is.
9. **What a call may reach there.**
   The 64-bit accessors (`guest_read_phys` and its kin) reach only the pages the program committed, and writable ones for a write, as the region's page-table entries say (`ext_pages_reachable`):
   a page nobody allocated, a reserved page or a guard page fails the call.
   Below 4 GB a page that is not present is reached as it is (the identity-mapped memory); past it, such a page is no memory of the program's.
   Warpine's own writes (zeroing a page it commits) go to guest memory directly.

Left by it (in `doc/TODOs.md`): `--gdb` reading the region; regions larger than 4 GB (the offsets' bound) or more than one; the other calls (stage 3).

**Warpine's choices (unverified):** the region's place, size and window; its tables in the pool's top; the pool first; the four calls first. *(ADR-0213 addenda:
from 2026-12-19 `OBJ_ANY` stayed in the pool and failed when it was full; since 2026-12-22 (round thirty-eight) it goes on in the area.
`WRP_OBJ_AREA` asks for the area alone.)*

Tests:
`we_ext.rs`'s `the_regions_window_names_its_offsets` (its window's offsets, its tables below 4 GB and protected,
its directories leading to them) and `memory_past_4_gb_is_allocated_changed_and_freed` (committed pages present at the region's guest-physical addresses, `DosQueryMem`'s runs, `DosSetMem` committing, a guard page's fault and its retry,
a free, the block given again zeroed, a place that cannot be written);
`paging.rs`'s `the_ring0_page_holds_the_threads_tss_and_stack` (PDPT entries 8 to 10);
`we_hello high` allocates 1 GB beside 2.25 GB of the pool, which lands at 8 GB and up, uses its first and last bytes, queries it, sets a guard page there that reaches its handler, has `DosQuerySysInfo` refuse a buffer there, and frees it (20 checks, `test_we_hello_from_gcc_and_clang`).

### The first calls of stage 3: DosRead and DosWrite (2026-12-18)

*Superseded in part by ADR-0213 (2026-12-19): `DosRead` / `DosWrite` are native calls (`dos_read_at` / `dos_write_at`), no longer `we_memory_call`'s cases; the chunked transfer through `ext_read` / `ext_write` stays.*

`DosRead` and `DosWrite` with a buffer past 4 GB go through the call boundary's route too (`we_ext.rs`, `ext_read` / `ext_write`), as the calls a program with large buffers makes first:

- **`DosWrite`** reads the buffer at 64 bits a chunk of 1 MB at a time and writes each to the handle through `write_handle`, as the 32-bit call does, going on while each chunk is taken whole.
- **`DosRead`** has several paths that write guest memory at 32-bit addresses (the console, named pipes, host pipes, files).
  It reads into a scratch block of Warpine's below 4 GB, a chunk at a time, and copies each chunk out at 64 bits.
  A file is read on while each chunk comes back whole; a pipe, device or the console gives one chunk, as one read of it would.
- **The count** (`pcbActual`) is written at 64 bits, wherever it lies. A chunk failing after others ends the call with what they moved, as done.

**Warpine's choices (unverified):** the chunk of 1 MB; a read past one chunk only for files; a write to a pipe of more than a chunk going in several writes, which another writer's data may come between.

Tests:
`we_ext.rs`'s `reads_and_writes_reach_buffers_past_4_gb` (a write of more than one chunk from past 4 GB into a pipe, read back into another block there as the pipe gives it, the counts past 4 GB too, buffers past the region's end and an unreachable count refused); `we_hello high` writes 1.5 MB from past 4 GB to a file and reads it back there (22 checks).

### Registry calls taking whole addresses (2026-12-18)

*Superseded by ADR-0213 (2026-12-19): `WIDE_POINTER_CALLS` and `wide_address` are gone; `DosQuerySysInfo` is a native call taking a `GuestPtr`.*

The TODO had the registry's argument array (`ApiEntry::handler`'s `[u32; 10]`) become 64-bit words before any handler could take `GuestPhys`, a change to all 714 entries.
Instead, as the PM handlers already get a call's whole message parameters (`WideMparams`, ADR-0188 addendum 2), a converted handler gets its whole addresses from beside the array:

- **`we_exec::WIDE_POINTER_CALLS`** lists the registry calls whose handlers take named pointer arguments whole.
  For those, a pointer past 4 GB is not lowered to 32 bits (it would be refused); the array holds its low half, and the call's whole addresses are kept for the thread while the handler runs.
- **`we_exec::wide_address(k, low)`** gives argument `k` as a `GuestPhys`: the address past 4 GB when the program passed one there and `low` is its low half, else `low` itself, so a 32-bit program's call is unchanged.
- A handler moves to the table once it reads and writes those arguments through the 64-bit accessors.
  Its row's bits must be plain pointers (not a place written back, not NULL only, no converted structure; a test holds each row to the generated table).
- **`DosQuerySysInfo`** is the first: its buffer is written through `wide_address(2, …)`.

So stage 3 goes call by call with no change to the registry's form; the 650 or so handlers `we-calls-report` counts each need only their own conversion.

Tests:
`we_exec.rs`'s `the_calls_taking_whole_addresses_are_ones_that_may_pass_them` (each row against the generated table, `wide_address` set and not) and `dos_query_sys_info_writes_past_4_gb`; `we_hello high` has `DosQuerySysInfo` write past 4 GB while `DosGetDateTime` still refuses a pointer there (23 checks).

### Hardening (2026-12-18)

- **Hosts that refuse the memory.**
  The pool (2.75 GB) and the region past 4 GB (3 GB) are reserved without being committed (`MAP_NORESERVE`); a host with strict overcommit (`vm.overcommit_memory=2`) may refuse them, and the program then runs with the pool alone or with neither.
  `WARPINE_HIGH_MEMORY=pool|off` gives those cases on any host (`paging::high_memory_setting`).
  `we_hello high` prints a skip line in place of the checks that need what is missing; the integration test accepts it unless `WARPINE_REQUIRE_HIGH_MEMORY` is set, which `ci/matrix.sh` sets, so a green CI run shows the checks ran, and it runs the sample with both settings too.
- **Freed memory goes back to the host.**
  `DosFreeMem` past 4 GB makes the block's pages not present, flushes every vCPU's TLB, then gives their host pages back (`GuestMemory::discard_phys`, `MADV_DONTNEED` on the region's private mapping; zeroed in place where that fails), and only then frees the block for another allocation, which so finds it zero without a pass over it.
  A program allocating and freeing a large block in a loop no longer keeps its memory resident, nor waits on the zeroing of gigabytes.
  This replaces point 8's zeroing on reuse.
- **Invariants.**
  After every allocation, change and free in debug builds the region's allocator and page states are checked against each other (`ExtMemory::check_invariants`:
  the allocator's own, every page-state run on an allocated block and within it, inside the region), as the kernel's tables are (ADR-0193 rule 8).
- **The allocator** (`MemoryManager`, every process's, the pool's and the region's):
  ordered maps in place of lists, so each call costs O(log n) at any number of blocks (100,000 blocks allocated and freed within the unit test's bound); best fit, the lowest address among equals, in place of first fit;
  and a freed block merged with its free neighbours, which it never was (only the top block went back to the bump pointer), so freed space stays whole and a large allocation no longer fails beside enough free memory.
- **Large pages.**
  The region's 4 KB entries stay written throughout, with their accessed and dirty bits set from the start; after every change each 2 MB it touched is settled (`we_ext::settle_chunk`):
  when its 512 entries map it in order, all present with the same rights, its directory entry becomes one 2 MB page (`paging::large_pde_for`), else it points at its table again.
  A guard page, a change of rights or a free inside a large page splits it, and every vCPU's TLB is flushed then.
  The checks of what a call may reach and the fault path read the 4 KB entries as before.
  The host is asked to back the region with transparent huge pages (`MADV_HUGEPAGE`), so KVM's own tables map those 2 MB whole too.
  A large block so costs a TLB entry per 2 MB in place of 512; its entries are still written one by one.
- **What the tests cost.** Measured 2026-12-18: `we_hello high`, allocating 2.25 GB of the pool and 1 GB past 4 GB, peaks at 75.8 MB resident, against 53.5 MB for a run without high memory: only the pages a program touches cost host memory.

