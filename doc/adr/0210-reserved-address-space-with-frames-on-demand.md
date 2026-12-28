# ADR-0210: WE address space reserved apart from its frames, page tables on demand

- **Status:**
  Accepted (2026-12-18); its first stage, tables on demand for the region past 4 GB, implemented (2026-12-18); its second, the allocator and page states at 64 bits (2026-12-18);
  its third, accesses page by page through the entries (2026-12-18, stages reordered); its fourth, frames on demand and the commit count, for the region past 4 GB (2026-12-18);
  its fifth, the reservation area with page states as runs (2026-12-18); `--gdb` reading it (2026-12-18);
  the first slice of its sixth, generated marks for strings and named buffers, sockets' buffers, the area's size as a host setting, and the marks' second slice, sizes from the types (2026-12-18).
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0187 (memory above 4 GB through a window), ADR-0203 (its region past 4 GB, stage 4's design and hardening).

## Context

A WE program's memory above 4 GB is two fixed windows today.
The pool (2.75 GB, guest-physical 1 GB) is mapped at `WE_HIGH_BASE` (4 GB), and the region past 4 GB (3 GB, guest-physical 4 GB) at `WE_EXT_WINDOW` (8 GB).
In both, a virtual address is its physical address plus a constant. This has five costs:

1. **The address space is the physical memory.**
   A program can reserve at most 5.75 GB above 4 GB, however little of it it touches, though OS/2's model (and the *Control Program Programming Reference*'s `DosAllocMem`) separates reserving address space from committing memory.
2. **Fragmentation is permanent.** Addresses cannot move, so a free run of physical memory is a free run of addresses.
   The allocator merges freed neighbours (ADR-0203 hardening), but a large block still fails beside enough free memory in pieces.
3. **The page tables exist up front.** `enable_we_ext` writes the region's 1536 tables (6 MB of the pool's top) for every WE program, used or not.
4. **The windows are fixed.** Growing them means new constants, a new layout below 4 GB for their tables, and new KVM slots of fixed size.
5. **Each call reaches one contiguous range.** The call boundary (`we_lower_phys`, `wide_address`) hands handlers one guest-physical address, which is sound only while a block's pages are physically contiguous.

The hardening of 2026-12-18 made the windows cheap: memory is reserved without being committed, freed pages go back to the host, 2 MB pages map whole runs, and the allocator is O(log n). What is left is the design itself.

## Decision

A WE program's memory above 4 GB is **reserved as address space**, and **backed by frames only when touched**, through **page tables made on demand**. It is built in the stages below, each keeping every test passing.

1. **The reservation area.**
   `DosAllocMem(OBJ_ANY)` reserves a range of guest-virtual addresses in a reservation area from 512 GB (PML4 entry 1) up to the canonical lower half's end (128 TB), capped per process (default 64 GB, a host setting).
   Its bookkeeping is the allocator and page states at 64 bits (`MemoryManager` and `PageMap` made generic over their address type, `u32` for 32-bit programs, `u64` here).
   The two windows stay for programs already running there, and new allocations go to the area once it exists. *(ADR-0213 addendum 2026-12-19:
   `OBJ_ANY` stays in the pool and fails when it is full; a program asks for the area with `WRP_OBJ_AREA`.)*
2. **Frames.** Physical memory past 4 GB is a pool of frames: 4 KB, and 2 MB where a committed run is whole and aligned.
   They come from regions added as needed, 1 GB KVM slots up to the host's limit (`KVM_CAP_NR_MEMSLOTS`, the guest's physical address bits).
   A committed page has no frame until it is first touched.
   The page fault's route (`we_fault_kind`, `FaultKind::Retry`) then takes a fresh frame, which is zero because a freed frame's host page was given back (`discard_phys`), writes its entry and resumes.
3. **Commit is a promise.**
   `PAG_COMMIT` and `DosSetMem`'s commit count the bytes against the process's commit limit (its frames' total, or the host setting's) at the call.
   A call past it fails then with `ERROR_NOT_ENOUGH_MEMORY`, so a touch never finds no frame. This is OS/2's model: committed memory is the program's.
   Freeing and decommitting give the count back.
4. **Page tables on demand.**
   A PML4 entry, page-directory-pointer table, directory or table is made when a committed page first needs it, and freed with the last page it maps.
   Table frames live past 4 GB in a region **no guest-virtual address maps**, reached by the MMU and by Warpine's `system_write_phys` alone.
   A guest therefore cannot name them, which is stronger than today's supervisor-only pages in its address space.
   Every thread's PML4 shares the area's upper entries (as the windows' directories are shared), so a change is one write and a TLB flush.
5. **The call boundary in pieces.** A WE pointer into the area lowers to a span of guest-physical pieces (`GuestSpan`: frames in order), not one address.
   The 64-bit accessors take a span, reading and writing piece by piece.
   A committed page without a frame gets one first, and a reserved or guard page fails the call, as `ext_pages_reachable` does.
   `WIDE_POINTER_CALLS`' `wide_address` and `DosRead` / `DosWrite`'s chunks become spans.
   `gen_api` marks, per call, which arguments are buffers and how long, so a handler moves over by taking a span, not by a list kept by hand.
   *(ADR-0213, 2026-12-19: `WIDE_POINTER_CALLS` and `wide_address` are retired; such calls are native calls taking `GuestPtr`s.)*

### Stages

- **B first:** tables on demand for today's region past 4 GB. They are made when a block first covers them and freed with it, and the 6 MB is no longer taken up front. Small, and on its own.
- **Then:** the allocator and page states at 64 bits, unit-tested apart.
- **Then:** frames, the commit count, and the fault's frame route, for the existing region (its window backed by frames rather than a constant offset).
- **Then:** the reservation area and its shared PML4 entries; `OBJ_ANY` there.
- **Then:** spans at the call boundary, and the generated buffer marks.
- **Last:** regions added as needed, and the windows retired once nothing needs their fixed layout.

## Consequences

- A WE program can reserve tens of gigabytes and touch a little of it, as OS/2 programs reserve and commit. Fragmentation of addresses no longer matters, because frames need not be contiguous.
- A program that never goes above 4 GB pays for no tables.
- The page-fault route allocates, so a fault past 4 GB takes the frames' lock. Two threads touching the same page are settled by the page states' lock: one takes a frame, the other finds the entry written and retries.
- Spans make every wide call piecewise. Handlers that need one contiguous host slice (`guest_slice_mut`) copy into a host buffer instead, as `DosWrite`'s chunks do.
- `--gdb` reads memory through the same spans (`we_exec::lower_address` today reads only the windows).
- **Unverified (Warpine's own):** the reservation area's place and cap, the commit count as a promise of frames, table frames in an unmapped region, 1 GB slots, and the stages.
- **Alternatives not taken:**
  - Only growing the windows by more slots (the middle path): it lifts the cap but keeps costs 1, 2 and 5.
  - `userfaultfd` for frames on demand: the seccomp filter denies it (ADR-0124), and KVM's own faults reach the guest's page tables first.
  - `guest_memfd`: meant for confidential guests; it gains nothing here.
  - Committing lazily without a count (overcommit): a touch could then find no frame, which OS/2 programs have no way to handle.
- **Tests (planned):**
  unit tests per stage (tables made and freed with their pages; the commit count's refusals; a touch taking a frame; spans across frames; two threads touching one page), and `we_hello high` reserving 32 GB in the area, committing pieces of it and touching them, with the peak resident memory bounded.

## Addendum 2026-12-18: the first stage, built

The region's tables cost no host memory until written even before (the region is reserved without being committed), so what the stage changes is where they lie and how long they stay:

- **Their place.**
  The region's 1536 tables and three directories are in the same KVM slot as its memory, in the 8 MB right past its 3 GB (`WE_EXT_TABLES`, `WE_EXT_DIRS`, guest-physical, `WE_EXT_TABLES_SIZE`).
  The window maps the 3 GB alone, so no guest address reaches them, and the 64-bit accessors refuse them (`ext_pages_reachable` bounds a call to the region's memory).
  The pool gets back the 6 MB they took from its top (`WE_POOL_ALLOC_END` is the pool's own directories again).
- **Their life.** Every directory entry starts not present.
  A 2 MB's entry is put in when the 2 MB first holds a present page, as a table or as one large page, and taken out when it holds none.
  Its table's memory is then given back to the host (`discard_phys`), reading as zero, so no entry present, when it is next used (`we_ext::settle_chunk`).
  A taken-out entry is a lost translation, so every vCPU's TLB is flushed then.
- **One hold.** Entries are now written under the page states' lock (`apply_ext_changes` takes the held `ExtMemory`). Otherwise a 2 MB's table could be given back by a free while another thread's allocation wrote its entries into it.
- **Not yet.** The tables' places stay fixed, one for each 2 MB of the region. Tables allocated from a pool of table frames come with the reservation area, whose address space has no fixed size.
- Tests:
  `we_ext.rs`'s `tables_are_put_in_and_taken_out_with_their_pages` (put in with a committed page, taken out with the last, again by `DosSetMem`'s commit and decommit) and `the_regions_window_names_its_offsets` (the tables' place, no guest access, every entry not present at the start).

## Addendum 2026-12-18: the second stage, built

- **One code, two widths.** `MemoryManager<A>` and `PageMap<A>` take their addresses and sizes as an `Address` (`managers.rs`:
  `u32` and `u64`, arithmetic checked where a value could overflow the width).
  `u32` is the default, so every existing caller is unchanged and the 32-bit behaviour is the same, as all the old tests show.
  `Change<A>` and `SetOutcome<A>` follow.
  Modules' executable objects and sparse thread stacks stay 32-bit only (`PageMap<u32>`), since only programs below 4 GB have them.
- **What stays at 32 bits.** `DosSetMem`'s and `DosQueryMem`'s counts are `ULONG`s at both widths, as the calls take them, so a query's run is bounded by its count.
- **Not yet.** A region's page states are still one word a page (`Region::pages`).
  That is 64 MB for a 64 GB reservation, so the reservation area's stage needs them as runs of equal states.
  The region past 4 GB keeps its 32-bit offsets until the frames' stage moves it to the reservation area's addresses.
- Tests:
  `managers.rs`'s `the_allocator_works_at_64_bits` (blocks of 5 and 6 GB at 512 GB, merged, reused; a size past the width refused) and `vmem.rs`'s `page_states_work_at_64_bits` (a 5 GB block past 4 GB reserved, committed, guarded, faulted, queried and freed).

## Addendum 2026-12-18: the stages reordered, and the third built

**Reordered.**
Frames make a block's pages non-contiguous, so every path that handed a handler one guest-physical range (`we_lower_phys`, `wide_address`, `DosRead` / `DosWrite`'s chunks) would break on a buffer crossing a page.
Accesses page by page therefore come before frames:
stage 3 is this, stage 4 frames and the commit count (with page states as runs), then the reservation area, then the generated buffer marks, then regions added as needed.

**Built.**

- **Through the entries.**
  Every access to the region past 4 GB translates its offset page by page through the region's own page-table entries (`we_ext::ext_translate`, `ext_pieces`:
  adjacent frames joined), never as the region's base plus the offset.
  A page not present, or not writable for a write, fails the access; a write checks every page before writing any byte.
  `ext_read_bytes` / `ext_write_bytes` replace `ext_pages_reachable`.
- **The program's own addresses.**
  The call boundary reaches WE memory at the program's addresses (`we_read_bytes`, `we_write_bytes`, `we_read_u32` / `u64`, `we_write_u32` / `u64`):
  below 4 GB and in the pool's window as lowered, past 4 GB through the entries.
  `DosAllocMem`'s place, `DosQueryMem`'s, `DosRead` / `DosWrite`'s counts and a stack argument go through them.
  `wide_address` keeps the program's address, and a handler writes through `Loader::wide_write_bytes` (`DosQuerySysInfo`). *(ADR-0213, 2026-12-19:
  `WIDE_POINTER_CALLS` and `wide_address` are retired; such calls are native calls taking `GuestPtr`s.)*
- **No physical address past 4 GB.**
  `we_lower_phys` no longer gives addresses in the region, and the 64-bit physical accessors (`guest_read_phys` and its kin) refuse every address past 4 GB.
  The region is reached only by its program's addresses, and its tables by Warpine alone.
- **One hold.** An access translates and copies under the page states' lock. A free takes the same lock before its pages go, so no copy writes into a frame a free has given back, which a later allocation would get.
- Tests: `we_ext.rs`'s `accesses_follow_each_pages_entry` (a page's entry pointed at another frame:
  a write across its edge split between the frames, read back whole at the program's address; a read-only page failing a write whole; no physical address past 4 GB reaching the region), with the region's other tests moved to the window's accessors.

## Addendum 2026-12-18: the fourth stage, built

- **Frames.** The region's 3 GB is a pool of 4 KB frames (`we_ext::Frames`: those given back, then those never handed out).
  A page's frame is in its own page-table entry, the only record of it: an empty entry is a page without one.
  A committed page gets a frame only when first touched, by the page fault's route (`ext_fault`, the touch backing it) or by a call writing it (`ext_translate`, `back_page`).
  A call reading a committed page no touch has backed gets zeros, and takes no frame.
  A page keeps its frame through a change of access, so a guard page keeps its memory.
- **Given back.**
  `DosFreeMem` and `DosSetMem`'s decommit empty the pages' entries and flush every vCPU's TLB, then give the frames' host memory back (`release_frames`, runs of adjacent frames at once, zeroed where that fails), and only then put them on the free list.
  A frame handed out is therefore zero, so committing needs no zeroing.
- **The commit count.** `ExtMemory::committed` counts the pages committed against the frames:
  `DosAllocMem(PAG_COMMIT)` and `DosSetMem(PAG_COMMIT)` past them fail at the call with `ERROR_NOT_ENOUGH_MEMORY`.
  A free or decommit counts its pages off only once their frames are free, so frames in use never exceed the count, and a touch always finds a frame.
  The invariants check both.
- **Large pages** come from frames too (`paging::large_pde_for` takes 512 entries mapping frames in order from an aligned first one): a 2 MB touched in order from fresh frames is one large page.
- **What it costs.** `we_hello high`, with its 2.25 GB in the pool and 1 GB past 4 GB, peaks at 71.9 MB resident (75.8 MB before).
- **Not yet.** The window is still 3 GB, the size of the frames, so the commit count cannot yet be reached by a program. The reservation area, with more address space than frames, is the next stage, with page states as runs.
- Tests:
  `we_ext.rs`'s `frames_are_taken_when_touched_and_given_back` (a committed gigabyte with no frame; a touch and a write taking one each; a decommit and a free giving them back and counting off; a frame given back taken again, zero; a commit past the frames refused while a reservation is not), with the region's other tests moved to frames.

## Addendum 2026-12-18: the fifth stage, built

- **The area.** The region past 4 GB's address space is now the reservation area:
  `WE_EXT_AREA` (512 GB, PML4 entry 1), `WE_EXT_AREA_SIZE` (64 GB), over the same 3 GB of frames.
  Every WE thread's PML4 entry 1 leads to one PDPT in the slot past the frames (`WE_EXT_PDPT`), shared by all, its 64 entries leading to the area's directories, so a change is one write.
  The window at 8 GB is gone:
  since stage 3 every access goes through the entries, so nothing needed its fixed layout, and the decision's "the windows stay" is not needed for the region past 4 GB (the pool's window at 4 GB stays).
- **Offsets at 64 bits.** `ExtMemory` is `MemoryManager<u64>` and `PageMap<u64>`, in offsets from the area's start. A `DosAllocMem` still takes at most 4 GB (`cb` is a `ULONG`), so 64 GB of reservations is many blocks.
- **Page states as runs.** `vmem::Region` holds its pages as runs of equal states (`Runs`:
  a map from each run's first page to its state, neighbours always differing), for 32-bit programs too, so a 4 GB block in one state is one word, not a million.
  `PageMap::allocate_spans` / `free_spans` / `set_spans` give their changes as spans (first page, count, access); the per-page calls are those spans expanded.
- **Work by what is in use.** `ExtMemory::chunk_frames` counts the frames each 2 MB holds.
  `DosSetMem`'s changes (`apply_ext_spans`), its decommits and `DosFreeMem` (`drop_frames`) walk only the 2 MBs holding frames, so a call on gigabytes reserved costs what was touched.
  A 2 MB without frames gets its table discarded; one whose frames are all without access keeps its table, not present.
- **Small pages for the tables.** A host giving transparent huge pages always backs a 4 KB table with a 2 MB page, so a table a gigabyte apart cost 2 MB each.
  The tables' part of the slot is advised `MADV_NOHUGEPAGE` (`GuestMemory::advise_small_phys`).
  `we_hello high`, now reserving 32 GB besides its 2.25 GB in the pool and its 1 GB past 4 GB, peaks at 64.8 MB resident (71.9 MB at stage 4, without the 32 GB).
- **The commit count reached.** With more address space than frames, `we_hello high`'s 3 GB commit past its 1 GB fails at the call with `ERROR_NOT_ENOUGH_MEMORY`.
- **Not yet.**
  The area's size is a constant, not yet a host setting; frames are still the one 3 GB slot (regions added as needed is the last stage); `--gdb` does not read the area yet (`we_exec::lower_address`), as it did not read the old window.
- **Tests:**
  `vmem.rs`'s `page_states_as_runs_match_one_word_a_page` (runs against one word a page through random changes, joined, a million pages one run);
  `we_ext.rs`'s `the_reservation_area_names_its_offsets` (offsets past 4 GB, the slot's layout, the PDPT's entries, every directory entry not present), `gigabytes_reserved_cost_what_they_touch` (60 GB reserved in 15 blocks, a page of each touched, 2 GB committed and decommitted in one call, a few runs and the frames all back, in bounded time), `two_threads_touching_one_page_take_one_frame`;
  `paging.rs`'s long-mode tables test (PML4 entry 1); `we_hello high`'s three checks.

## Addendum 2026-12-18: `--gdb` reads the area

The GDB stub (`gdb_stub.rs`) takes a WE client's data address in the reservation area through the area's entries, as the calls do, instead of `we_exec::lower_address`, which knows only the pool's window.
`we_ext::debugger_read` reads a page holding a frame whatever its access (a debugger sees a guard page's memory), an untouched committed page as zeros, and stops at a page no block commits.
`debugger_write` writes only pages holding a frame, read-only ones too, checking every page before writing any:
a committed page never touched has no frame to write to, and a write there fails rather than give it one, since backing a page is the program's touch (unverified).
Both hold the page states' lock, so no free gives a frame back meanwhile. Tests:
`we_ext.rs`'s `the_debugger_reaches_the_area_through_its_entries`, and `gdb_reaches_a_we_programs_memory_above_4_gb`, whose program now puts a string in the area too (a reservation filling the pool first), which GDB prints and changes.

## Addendum 2026-12-18: the generated buffer marks, a first slice

Decision 5 has `gen_api` mark, per call, which arguments are buffers and how long. The rows (`WeCall`) so far said only which arguments are pointers, so the first slice marks the two kinds the prototypes tell without more:

- **Strings only read** (`WeCall::strings`): a `PCSZ` or a `const` pointer to characters. 120 calls have one.
- **Buffers with their lengths** (`WeCall::buffers`):
  a pointer named `p…` / `pv…` / `pb…` / `pch…` whose rest another parameter repeats after `cb` as a value (`pInfoBuf` / `cbInfoBuf`), written back unless `const`.
  26 calls, 12 of DOSCALLS (`DosQueryPathInfo`, `DosSetPathInfo`, `DosQueryFSInfo`, `DosSearchPath`, `DosPeekNPipe`, `DosEnumAttribute` and others).
  The pairing by names is Warpine's own reading of the headers (unverified); a pair that does not match stays as before, refused.

**Copies, not spans.** A marked argument past 4 GB is copied into a block of Warpine's below 4 GB for the call (`we_exec::Bounced`:
a string up to its NUL, at most 64 KB; a buffer at most 1 MB), the handler gets the copy's address, and what it wrote is copied back and the block freed when it returns.
Decision 5 named spans; copies reach the same calls with no change to their handlers, at the cost of a copy, and a handler moves to spans only where that cost matters (`DosRead` / `DosWrite` already chunk).
Two arguments naming the same memory share one copy.

**DOSCALLS only** (`BOUNCE_MODULES`): its handlers are done when they return.
A PM call may run the program before it returns (a call chain), so its copies would have to live to the chain's end; left for the next slice, with pointers to fixed-size data (`PULONG`, plain structures), which need the pointees' sizes in the rows.

Tests: `gen_api`'s `strings_and_buffers_are_marked_by_their_types_and_names`; `we_hello high`'s three checks (a name past 4 GB to `DosOpen` and `DosDelete`, a `FILESTATUS3` there filled by `DosQueryPathInfo`), 29 in all.

## Addendum 2026-12-18: sockets' buffers past 4 GB

TCPIP64's `send`, `recv`, `sendto` and `recvfrom` take their data buffer from the reservation area the same way (`we_exec::we_bounce_socket`):
a copy below 4 GB, written back after a receive.
A call moves at most 1 MB through it; a longer buffer moves that much, which a socket may do anyway (a short count), so no handler changed and a program's loop goes on from the count.
A buffer whose pages cannot be read is refused as before (`EFAULT`).

Left:
socket addresses and the other calls' buffers there (`getsockopt`, `inet_ntop`, `getnameinfo` …) are still refused, as is a datagram of more than 1 MB (none exists:
UDP's largest is 64 KB). `WrpIoSubmit` cannot name such a buffer at all:
`WRPIOREQ.ulBuffer` is a `ULONG`, so a WE program's requests reach no memory above 4 GB, the pool's neither; a wider record is an API change for an ADR-0185 addendum.
The 1 MB a call is Warpine's choice (unverified).

Tests:
`we_socket_test`'s three checks (a datagram sent from and received into the area, a receive across a page boundary keeping the bytes after it, a receive of 2 MB asked taking the one byte there is), required where `WARPINE_REQUIRE_HIGH_MEMORY` is set.

## Addendum 2026-12-18: the area's size is the host's setting

Stage 5 fixed the area at 64 GB. A host with a use for more (a program that reserves a large sparse table) or less now says so:

- **Where:**
  `[high-memory] area = "128G"` in the host settings file (ADR-0204; `warpine --settings high-memory-area NG|default`), or `WARPINE_HIGH_MEMORY_AREA`, which overrides the file and carries it into a package's namespaces, where the file is not seen.
  Whole gigabytes, 1 to 512; a value that is no size is told and the default taken. No guest reaches either.
- **How:** the layout of the tables' part of the slot is sized for the largest area (`WE_EXT_AREA_MAX`, 512 GB, the whole PML4 entry:
  1 GB of table space, 512 directories), and a process uses it as far as its own area reaches (`SharedState::ext_area`, taken by `enable_we_ext` and fixed from then):
  its PDPT leads only to that many directories, its allocator ends there, and every check of an offset is against it.
  The table space is address space of the host's until a table is touched, so a larger layout costs nothing:
  `we_hello high` peaks at 65.1 MB with 512 GB as with 64.
- **What it bounds:** address space, not memory. The frames stay 3 GB, and commits are counted against them as before.
  A larger area lets a program spread its frames over more 2 MB spans, each with a 4 KB table:
  at most 128 MB of tables for 64 GB, 1 GB for 512 GB (a frame in every span), inside the session's memory limit (ADR-0116).

Warpine's own (unverified): the key and the variable, their format, the range and the default. A settings file with `[high-memory]` is refused by a Warpine from before it ("no table"), which then starts with its defaults.

Tests:
`the_area_is_as_large_as_the_host_set` (2 GB, 512 GB with its last page written, sizes clamped), the settings' `an_area_is_gigabytes_with_their_letter` and `the_high_memory_area_comes_from_the_variable_or_the_default`, and `we_hello area` counting 4 GB blocks:
16 by default, 4 with the file's 16 GB, 32 with the variable's 128 GB over it, 128 with 512 GB.

## Addendum 2026-12-18: the marks' second slice, sizes from the types

The first slice left every pointer to a number or a structure refused past 4 GB: `DosOpen` took its name there but not its `PHFILE`.
The rows now carry, for each plain pointer, the size of what its type points to (`WeCall::fixed`:
the argument, the bytes, whether the call may write it), and DOSCALLS copies those like the others.

- **The sizes** come from `gen_api`'s own reading of the headers (`Types::size_of`):
  scalars, and structures laid out as the C compilers lay them out, with padding, arrays whose bounds are numbers or integer `#define`s, nested structures and unions, and `#pragma pack(n)` regions (members aligned to at most `n`).
  A type it cannot size (a `long`, a pointer member, a bit field, an unknown bound) gets no mark, and the pointer stays refused.
  Structures with 64-bit members stay NULL only, as before.
- **Not a byte's.** A pointer to characters or bytes is a buffer whose length the type hides (`DosQueryCurrentDir`'s `pBuf`): no mark.
- **Arrays.** A type does not say that a parameter points to several of it. Those of DOSCALLS are listed by call and name (`ARRAY_PARAMS`:
  `DosQueryCp`'s `arCP`, `DosQueryNPipeSemState`'s `pnpss`, the muxwait calls' `pSemRec`, the file-lock ranges) and get no mark.
  The list was made by reading the 61 marked DOSCALLS prototypes; a module joins `BOUNCE_MODULES` only after its own are read (Warpine's own check, unverified).

Marked: 61 DOSCALLS calls (322 rows in all carry sizes, the other modules' unused until they join).

Tests:
`gen_api`'s `pointees_are_sized_from_their_types` (padding, arrays, unions, packing, aliases of pointer typedefs, what gets no mark); `we_hello high`'s four checks (a `DATETIME` filled, `DosOpen`'s handle across a page boundary and its action, `DosQueryCurrentDisk`'s two values, a byte buffer still refused), 32 in all.

## Addendum 2026-12-18: the rest of TCPIP64's pointers

A program whose heap lies past 4 GB keeps its socket addresses there too.
TCPIP64 has no generated rows (its table is its own), so `tcpip64::bounces` names, per call, each pointer with how its length is told:
an argument's value (`bind`'s `addrlen`), the `socklen_t` another argument points to (`accept`'s `*addrlen`, read before the call), a fixed size, a string to its NUL, an address by its family (4 or 16 bytes) or so many records (`poll`).
Each goes through a copy below 4 GB, whole, written back when the call writes it; `inet_ntop` and `if_indextoname`, which return their destination, return the program's own pointer.

Left refused past 4 GB:
`select`'s sets (their size is the highest number's), `ioctl`'s argument (by request) and `getaddrinfo`'s hints and result (records with pointers).
The table is Warpine's own (unverified); a test holds it to the calls' pointer masks.

Tests:
`tcpip64`'s `pointers_past_4_gb_have_their_lengths`; `we_socket_test`'s seven checks (an address across two pages bound, named and connected to; options; `poll`; `recvfrom`'s sender; `inet_pton` / `inet_ntop`; `getnameinfo` / `gethostname`; interface names).

Tests added 2026-12-18:
`we_hello high` also drives `DosQueryFSInfo`, `DosSearchPath` (two names and its result past 4 GB) and `DosSetPathInfo` through their named buffers (35 checks); `test_we_hello_from_gcc_and_clang` runs `we_hello area` as a package in its namespaces, where the settings file's 16 GB reaches it only through its anchor (`settings::pass_to`).

## Addendum 2026-12-18: PM calls' strings

A DOSCALLS call ends before its copies are freed. A PM call may not:
it can run the program (a window procedure, a hook), which makes calls of its own, and comes back to the handler through a call chain (ADR-0026) long after `we_exec` returned.
Copies freed when the dispatch returns would be read after their end.

So a PM call's copies are kept by stack depth (`we_exec::KeptStrings`, per thread): each call's stack pointer with its copies.
Whatever a call runs in the program calls from deeper in the same stack, so a later call of the thread that comes from the same depth or above means the first has returned, and its copies are freed then (`we_keep_strings`, at the start of every PMWIN / PMGPI call).

- **This slice is the strings only** (`WeCall::strings` of the PMWIN and PMGPI rows, 25 of them: a class's name, a window's text, an atom's name …):
  read-only, so nothing is written back after the call.
  Buffers a PM call writes need the copy-back at the chain's end, with the call's `ChainThen`; they stay refused (`PMERR_INVALID_PARAMETERS`), recorded in `doc/TODOs.md`.
- A window procedure handed such a string by a message (`WM_SETWINDOWPARAMS`'s text) sees the copy's address below 4 GB, not its own pointer; it lives as long as the call.
- A thread's last copies stay until the process ends (a call's worth, at most 64 KB a string).
  A program that switches stacks by itself between its calls could have an outer call's copies freed early; the handler would then read other memory of the program's own block pool, never Warpine's.
  Warpine's own choice (unverified).

Tests:
`we_exec`'s `kept_strings_are_freed_once_their_call_has_returned`; `we_pm_test`'s six checks (`WinRegisterClass`, `WinCreateWindow` and `WinCreateStdWindow` with their class and text in the area, the text across two pages; the client's procedure calling `WinAddAtom` with a string there from `WM_CREATE`, inside the outer call; `WinSetWindowText`; a string in memory not committed refused).

## Addendum 2026-12-18: PM calls' records, written back at the return

The strings' slice freed a call's copies at the thread's next call. That is too late for what a call writes: the program reads its buffer as soon as the call returns.

- **The return is seen by the stack pointer.**
  Before a thread runs guest code, while it has kept copies, its stack pointer is compared with each call's (`vcpu.rs`, `we_settle_returned`):
  above it, the call has returned, so what it wrote into its copies goes to the program's memory and the copies are freed.
  At the call's own depth or below (the call waiting, or a window procedure it runs) they stay.
  This holds whether the call ended at once or through a call chain, and it replaces the freeing at the next call, which stays only for a call made again from the same depth.
  `KeptStrings` became `KeptCopies`.
- **Which records.**
  The rows mark an array's pointer as they mark a single record's (`WinMapWindowPoints`' points, their count elsewhere), and one element's copy would cut an array short.
  So the records and buffers are copied only for the PMWIN calls of `PM_RECORD_CALLS` (40:
  the rectangle calls, `WinQueryWindowPos`, `WinQueryPointerPos`, `WinCreateStdWindow`'s flags and client handle, `WinQueryPresParam` …), each known to take single records.
  PMGPI's marked pointers are mostly arrays of points and stay refused, as do buffers without a mark (`WinQueryWindowText`'s); `doc/TODOs.md` has both.

Tests:
`we_exec`'s `kept_copies_are_settled_once_their_call_has_returned` and `pm_record_calls_are_marked_rows`; `we_pm_test`'s five more checks (`WinCreateStdWindow`'s client handle written past 4 GB after `WM_CREATE` ran;
a record its procedure asked for from inside that call; `WinQueryWindowRect` and `WinQueryWindowPos`; `WinSetRect` and `WinInflateRect` on a record across two pages; an unmarked buffer refused).

## Addendum 2026-12-19: DOSCALLS' arrays (round fourteen W1)

The arrays the second slice listed and left unmarked are copied too.

- **What gives an array's length.** `ARRAY_PARAMS` names each array's length by its parameter, in one of four forms.
  `DosQueryCp`'s `arCP` and `DosQueryNPipeSemState`'s `pnpss` have a length in bytes (`cb`, `cbBuf`). `DosCreateMuxWaitSem`'s `pSemRec` has a count (`cSemRec`).
  `DosQueryMuxWaitSem`'s `pSemRec` has a count behind a pointer (`*pcSemRec`, which the call reads, then writes back).
  The file-lock calls' `FILELOCK`s are one record each, which the call may be given NULL for. Each entry also says whether the call writes the array:
  the prototypes have no `const` to tell.
- **The rows.** `gen_api` writes each mark into a row's `arrays` (the argument, a `WeCount`, the element's size from its type, written).
  An array whose element is laid out otherwise at 64 bits, or whose length's parameter is missing, stays unmarked.
- **The copy.** `we_bounce_in` copies an array past 4 GB below it whole for the call, `count × size` bytes.
  A length that cannot be read, overflows, or passes `BOUNCE_BUFFER_MAX` (1 MB) refuses the argument.
  The copy is written back after the call when the call writes the array.
- **`cch`.** A buffer of bytes also pairs with a length named `cch` and the rest of its name (`pchName` / `cchName`), as with `cb`.
  A pointer to wider elements does not: its count of characters is no length in bytes. No row of the present headers changes by it.
- **Lists of strings.** `DosExecPgm`'s `pArg` and `pEnv` are `PCSZ`s, but their first NUL is not their end.
  They are listed too, as two strings (`Pair`, the argument block) and as strings up to an empty one (`List`, the environment).
  They were copied as single strings, so a child of a WE program whose blocks were past 4 GB got only their first strings.
- **One address twice.**
  When one address is given twice with different lengths (`DosQueryMuxWaitSem(h, p, p, …)`), one copy serves both if it holds the longer length.
  A later, longer mark refuses the argument, because the call would read or write past what is copied back. A copy that one mark writes is written back for both.
- **The count's value.** A count or length argument is taken by its low 32 bits, as the handler is given it; a register's upper half holds anything.
  A count behind a pointer is read from that pointer's copy when it has one, so the call and the copy agree.

**Warpine's choices (unverified):**
the 1 MB bound for arrays; the written flags, read from the references' parameter descriptions; `ERROR_INVALID_PARAMETER` for a refused array (`DosCreateMuxWaitSem` with more records than the bound answers it in place of `ERROR_TOO_MANY_SEMAPHORES`, a `DosQueryCp` length past readable memory in place of the call's own answer); the refusal of one address given with two lengths.

Tests:
`gen_api`'s `listed_arrays_are_marked_with_their_lengths`; `we_exec`'s `arrays_past_4_gb_are_copied_by_their_lengths`;
`we_hello high`'s five checks (`DosQueryCp`'s array, a mux-wait semaphore made from and queried into records past 4 GB with the count there, a file lock set through a `FILELOCK` there and held against another handle until released, `DosExecPgm` with its argument block and environment there, the child, `we_hello listed`, reporting both whole), 42 checks.

## Addendum 2026-12-20: one object of 4 GB and more (round thirty-three)

**Context.** The reservation area holds 64 GB of address space by default, and its allocator, page states and tables are kept in 64-bit offsets.
A single object still stayed below 4 GB, because `DosAllocMem`, `DosSetMem` and `DosQueryMem` take their sizes as `ULONG`s, and every length between the call boundary and the area's tables was a `u32`.
There were two ways on: Warpine's own calls with 64-bit sizes, or a stated limit with several objects for more. The user chose the calls (2026-12-20).

**Decision.**

1. **Three calls of Warpine's own**, WARPINE.48 to 50, declared in `os2/warpine.h`:

   | Call | What it is |
   |---|---|
   | `WrpAllocMem(PPVOID ppb, PULONGLONG pcb, ULONG flag)` | `DosAllocMem` of `*pcb` bytes; the size given, in whole pages, written back to `*pcb` |
   | `WrpSetMem(PVOID pb, PULONGLONG pcb, ULONG flag)` | `DosSetMem` on `*pcb` bytes at `pb` (`*pcb` only read) |
   | `WrpQueryMem(PVOID pb, PULONGLONG pcb, PULONG pflag)` | `DosQueryMem`: at most `*pcb` bytes looked at, the run's size in `*pcb` |

   Flags, results and page states are those of the call each is named after. There is no `WrpFreeMem`: `DosFreeMem` takes no size.
2. **The size goes through a pointer.**
   A call's arguments are 32-bit values or pointers at both widths (the boundary's rows, the 32-bit stack), so a `ULONGLONG` by value would be a new kind of argument for one call.
   Behind a pointer the prototype is the same for a 32-bit program and a WE one, and `DosQueryMem`'s size is a pointer already.
3. **A block goes where `DosAllocMem`'s flags put it** (none: below 4 GB; `OBJ_ANY`: the pool; `WRP_OBJ_AREA`: the area).
   A size of 4 GB or more fits the area alone: anywhere else, and in a 32-bit program, it is `ERROR_NOT_ENOUGH_MEMORY`, as is a size larger than the area.
   Where a block lies still never depends on how full another place is. *(ADR-0213 addendum 2026-12-22:
   `OBJ_ANY` goes on in the area when the pool has no room, at 4 GB and more too.)*
4. **`DosSetMem` and `DosQueryMem` work on such a block** with their `ULONG` sizes. `DosQueryMem` cannot tell a run of 4 GB or more: it answers the largest whole pages a `ULONG` holds, `0xFFFFF000`; `WrpQueryMem` tells it whole.
5. **The frames stay as they are** (3 GB a process). A large object is address space: what is committed at once is bounded by the frames, and a commit past them fails with `ERROR_NOT_ENOUGH_MEMORY` at its call, as before.

**What was 32 bits wide, and is not any more:**
`PageMap::set`, `set_spans` and `query` take and give lengths at the map's width (a `u32` map's callers are unchanged);
`ext_alloc_mem`, `ext_set_mem` and `ext_query_mem` take 64-bit lengths, `ext_query_mem_32` bounds an answer for `DosQueryMem`;
page counts on the way are 64 bits, and become `u32` only where they are compared with the frames, saturating (more pages than a `u32` counts are more than the frames).
A size that no area holds is refused before it is rounded, so none wraps to a small one.

**What the plan named and needed no change:**
`process_pte_at`, the allocator below 4 GB and `vmem`'s 32-bit page states serve memory below 4 GB and the pool, where no object of 4 GB fits; the area has its own tables (`we_ext.rs`), reached by offsets that were 64 bits wide already.

**At the call boundary** a WE program's three calls take the Memory route:
`we_wide_memory_call` reads and writes the size and the places wherever the program has them, takes a block address in the area whole, and one below 4 GB or in the pool's window as the 32-bit calls take it.
They are rows of `WE_CALLS` (1001), in the three-place list, and `REACH_COUNTS`'s whole calls (674).

**Warpine's choices (unverified):**
the three calls, their names and ordinals; the size behind a pointer; `WrpAllocMem` writing the size given back; `ERROR_NOT_ENOUGH_MEMORY` for 4 GB anywhere but the area and for a 32-bit program;
`ERROR_INVALID_ADDRESS` for `WrpSetMem` with a size past 4 GB on a block below it; `DosQueryMem`'s `0xFFFFF000` for a longer run; `ERROR_INVALID_PARAMETER` for `WrpAllocMem` with one place for the size and the address.

**What the review of the round changed (2026-12-20):**

- `WrpAllocMem` with `OBJ_ANY` in a process with the pool and no area wrote the pool's guest-physical address, where the program has no memory; it writes the window's, as `DosAllocMem` does.
- A free stretch in the area is told up to the next block (it was told to the area's end, across the blocks after it; `DosQueryMem`'s too).
- A commit of a range no block holds answers `ERROR_INVALID_ADDRESS` as any other change of it, not `ERROR_NOT_ENOUGH_MEMORY` from the count of its pages.
- `WrpAllocMem` refuses one place for the size and the block's address (`ERROR_INVALID_PARAMETER`): both are written, and the size would overwrite the address.
- A 32-bit program makes the three calls in `samples/c_sdk_test`.

**Left open:**

- `WrpAllocMem` of 4 GB or more with flags that are no flags answers `ERROR_NOT_ENOUGH_MEMORY` before the flags are looked at; `WrpQueryMem` at an address that is no memory answers `ERROR_INVALID_ADDRESS` where `DosQueryMem`'s row answers the boundary's refusal;
- reserving costs no frames, and nothing bounds the number of blocks in the area but the session's memory limit (as before this round);
- more frames than 3 GB (regions added as needed), so that more can be committed at once *(built: addendum 2026-12-22)*;
- a memory pool of 4 GB or more (`DosSubSetMem`'s size is a `ULONG`) *(left out by decision: addendum 2026-12-22)*;
- `warpine-os2`'s `memory` module has no wrapper for the three calls (the raw bindings have them) *(built: `memory::Region`, round thirty-seven)*;
- no fuzz target drives the page map *(built: `page_map`, round thirty-seven)*: the test `a_wide_map_takes_lengths_of_4_gb_and_more` runs a fixed pseudo-random sequence of 64-bit offsets and lengths instead;
- a decommitted page is a run of its own beside pages never committed, at both widths, so `WrpQueryMem` tells such a stretch in pieces.

Tests:
`vmem`'s `a_wide_map_takes_lengths_of_4_gb_and_more` and `the_wide_memory_calls_of_a_32_bit_program`; `we_ext`'s `an_object_of_more_than_4_gb_is_one_block`;
`we_exec`'s `the_memory_calls_with_64_bit_sizes_place_blocks_as_dosallocmem_does` and `wrpallocmem_names_a_pool_block_at_its_window_without_an_area`; `samples/c_sdk_test`'s five checks from a 32-bit program;
`samples/we_big_test` (31 checks, GCC and clang:
6 GB reserved, pages committed at both ends and across the 4 GB mark, a second block of 8 GB), test `we_program_holds_a_memory_object_of_more_than_4_gb`; the three calls at three places (`samples/we_places`).

## Addendum 2026-12-22: more frames, and no larger pools (round thirty-nine)

**Context.** The last stage: "regions added as needed". What a program could commit of the reservation area at once was the first region's 3 GB, however much memory the host had.

**Decision.**

1. **How much is the host's setting:**
   `[high-memory] frames = "8G"` in the settings file (`warpine --settings high-memory-frames NG|default`), or `WARPINE_HIGH_MEMORY_FRAMES`, which overrides it and carries it into a package's namespaces.
   Whole gigabytes, 1 to 48; 3 GB when nothing is said, as before. A program cannot ask for more: memory is the host's to give.
2. **Regions of 4 GB, added at a commit.** The first region (3 GB of frames, then the area's tables) is as it was.
   Up to twelve more follow from guest-physical 16 GB, each with a KVM slot of its own.
   `Loader::frames_for` adds what a commit needs before it is counted, so a commit is still a promise:
   when the host refuses the mapping or the slot, the call answers `ERROR_NOT_ENOUGH_MEMORY`.
   (Linux backs a page only when it is touched, and lets more be mapped than it has: point 3 is what keeps the promise.)
   A region stays until the process ends; its untouched pages, and those given back, cost the host nothing.
3. **Within the memory there is.**
   The session's cgroup (ADR-0116, 8 GB) ends its programs when they touch more than it allows, and the kernel does the same when the machine runs out.
   So a setting above what these leave one program is lowered with a warning:
   the least of the session's limit, the limits of the cgroups the process is in, and the machine's memory (`cgroup::memory_bound`), less the program's low memory and pool (3 GB together).
   That is 5 GB by default; `WARPINE_SESSION_MEMORY_MAX` raises it. The default of 3 GB is never lowered.
   Several programs together, or others on the machine, can still use the memory up, as before.
4. **No sub-allocator pool of 4 GB or more** (the user's decision). `DosSubSetMem`'s size stays a `ULONG`, with no `WrpSubSetMem` beside it:
   a program can have several pools, or one object of any size (`WrpAllocMem`), nothing built with Warpine wants more, and the pools' table is 32 bits wide for 32-bit programs and the session's shared pools alike.
   To be opened again when a program needs it.

**Why 48 GB.**
Warpine shows a guest only the CPUID leaf that says NX (`kvm_backend::nx_cpuid`), and KVM takes a guest whose CPUID names no address width to have 36 bits:
64 GB of guest-physical addresses. The regions end there. More would need the leaf `0x80000008` *(built: ADR-0242)*.

**What had to be watched.** Regions are separate mappings of the host's, so a run of adjacent frames ends at a region's start:
in a call's pieces (`ext_pieces`), where two added regions follow each other in guest-physical addresses, and in what is given back (`release_frames`), where the frames' numbers go on from the first region too.
Without the one a call's buffer is refused, without the other a page comes back with its old contents; the unit test fails without either.
A large page never spans two, as each starts on 2 MB. Page counts stay `u32`: 48 GB are 12.6 million pages.

**Faster first touches.** Every first touch read the 512 entries of its 2 MB's table, to see whether the table belongs in and whether it can be one large page.
Neither can change while the table is in and a page of it still has no frame, so the entries are now read for a 2 MB's first page and its last (`settle_reached`).
In a debug build, touching 3 GB and 64 MB page by page went from 286 to 103 s; a release build takes 16 s, about 20 microseconds a page, the trip out of the machine and back.

**Warpine's choices (unverified):** the key, the variable and their range; 4 GB a region; the regions' place; lowering the setting to the memory there is.

**Tests:**
`we_ext.rs`'s `frames_and_their_addresses_name_each_other`, `a_commit_past_the_first_frames_adds_regions` (none added by a reservation or a refused commit;
buffers over both seams, read, written, given back and zero again) and `the_frames_are_as_many_as_the_host_set`; the settings' `the_high_memory_frames_stay_within_the_sessions_limit`; `a_region_kvm_refuses_is_tried_again`;
`cgroup.rs`'s `the_sessions_memory_limit_is_every_programs` and `the_tightest_cgroup_and_the_machine_bound_memory`; `we_big_test commit` (by default, by the file, the variable, the limit and a raised limit;
a package) and `we_big_test touch`, which has 3 GB and 64 MB in use at once.

**Left open.** The page map's fuzz target is as it was: the map did not change, and frames are handed out by Warpine, not named by the program.
Only 3.06 GB are used at once in a test, so only the first added region is used on a real machine; a buffer over two added ones is read and written in the unit test alone.
