# ADR-0213: Handlers take 64-bit guest pointers

- **Status:** Accepted (2026-12-19)
- **Date:** 2026-12-19
- **Relates to:**
  ADR-0180 (WE programs in long mode), ADR-0187 (the high-memory window), ADR-0203 (memory past 4 GB) and its addenda, ADR-0210 (the reservation area) and its addenda (strings, buffers, records and arrays copied below 4 GB), ADR-0188 (PM calls from WE programs)

## Context

A WE program's memory may lie past 4 GB: in the pool's window (`WE_HIGH_BASE`, ADR-0187) or in the reservation area from 512 GB (ADR-0210).
Every API handler, though, takes ten 32-bit words (`ApiEntry::handler`, `[u32; 10]`).
Every read or write of the program's memory goes through a 32-bit address (`guest_read(u32)`, `guest_write_bytes(u32, …)`, `read_guest_string(u32)`; about 3,600 call sites in `src/loader`).

So far a pointer past 4 GB has reached a handler in one of three ways:

- **Copied below 4 GB** (ADR-0210 stage 6 and its addenda). `gen_api` marks each pointer:
  a string, a buffer with its length's argument, a record of a size its type gives, an array with what tells its length.
  `we_bounce_in` copies what the marks name into Warpine's blocks below 4 GB, and the handler gets the copy's address.
  PM calls keep their copies until the call returns (`KeptCopies`), because a PM call may run the program before it returns.
- **Taken whole by a few calls.** `DosQuerySysInfo` gets its whole address through a thread-local beside its low half (`WIDE_POINTER_CALLS`, `wide_address`).
  The memory calls and `DosRead` / `DosWrite` get it through `we_memory_call`'s special cases.
- **Refused.** Any pointer no mark describes.

Round fourteen's review showed the copying's limits:

- **A wrong mark loses data silently.** `DosExecPgm`'s argument block was copied as one string, to its first NUL.
- **One address passed twice, or a count another thread changes during the call,** makes the copy and the call disagree.
- **Buffers no name ties to a length stay refused:** `DosFindFirst`, `DosDevIOCtl`, `DosTransactNPipe`, `DosQueryModuleName` and others.
- **Large transfers move in pieces** through Warpine's memory.

Every new call needs its marks right, and each kind of mark has its own failure.

A separate module for WE programs (a "WRPCALLS" beside DOSCALLS, taking 64-bit pointers) was weighed and set aside:

- It would double the API: about 700 more entry points, each with an ordinal, a row, documentation and a compatibility chart entry, kept in step with DOSCALLS for good.
- WE programs and 32-bit ones would no longer share one API by name. The headers would have to rename every call under `__x86_64__`.
- The work it needs, handlers that reach memory through 64-bit addresses, is the same. Once that work is done, the existing module can take 64-bit pointers itself.

## Decision

1. **A guest pointer type.** `GuestPtr` (`guest_ptr.rs`, as built) is a program's address at its own width, held as 64 bits.
   It is made only from a call's argument at the call boundary:
   `GuestPtr::narrow(u32)` for a 32-bit program's word, `GuestPtr::wide(u64)` for a WE program's register or stack slot. Its arithmetic is checked (`checked_add`).
   It has no way back to a bare `u32` but through `low_of`, which gives an address below 4 GB only for memory below 4 GB or in the pool's window (`we_lower`), so a handler cannot pass a truncated address on.
2. **Accessors at the pointer's width.** These Loader methods take a `GuestPtr`:
   `read_at::<T>`, `read_bytes_at`, `write_at::<T>`, `write_bytes_at`, `output_ok_at`; a string accessor decoded in the codepage, as `read_guest_string` does, comes with the first handler that needs one.
   - For a 32-bit program, they reach the low 4 GB through the existing calls. Those calls refuse Warpine's protected memory, as they do now.
   - For a WE program, they reach memory below 4 GB the same way, and the pool's window lowered to the pool (`we_lower_phys`).
     They reach the reservation area page by page through its entries (`ext_read_bytes` / `ext_write_bytes`, ADR-0210). Anything else is no memory.
   - Each handler keeps its own error codes, so a pointer that is no memory fails the call as a bad 32-bit pointer does (`ERROR_INVALID_PARAMETER`, or the call's own code).
3. **One handler for both widths.** A converted handler takes `GuestPtr`s for its pointers and plain `u32`s for its values.
   The registry's entry keeps its 32-bit closure, which makes `GuestPtr::narrow` from the stack words.
   A table of native WE entries (`we_native.rs`, `WE_NATIVE`, by module and name) holds the WE closure.
   That closure makes `GuestPtr::wide` from the registers, and takes values by their low 32 bits, as System V passes a `ULONG`.
4. **A native call is not copied.**
   When a WE call has a native entry, `we_exec` passes its pointers whole and skips its row's copy marks (`strings`, `buffers`, `fixed`, `arrays`).
   It also skips the lowering of those pointers and the refusal of one past the window. The row still gives the call's argument count, result kind and refusal.
   - A test checks the table: every native entry is a registry call and a `WE_CALLS` row, and none takes a structure `STRUCT_CALLS` converts. A structure laid out otherwise at 64 bits still goes through its conversion.
   - Calls with pointer-to-pointer outputs (`pointer_outs`), window procedures and `MPARAM`s stay with their existing paths until a stage takes them.
5. **Incrementally, call by call.** Copying stays the fallback for calls not converted, and shrinks with each stage.
   `WIDE_POINTER_CALLS`, `wide_address` and `we_memory_call`'s `DosRead` / `DosWrite` cases go first, replaced by native entries.
   Once no row of a module needs them, its copy marks go, and the module leaves `BOUNCE_MODULES`. `Bounced` and `KeptCopies` go when no module needs them.

## Stages

1. **The foundation.** `GuestPtr`, the accessors and the native table. `DosQuerySysInfo`, `DosRead` and `DosWrite` become native, which retires `WIDE_POINTER_CALLS` and `we_memory_call`'s I/O cases.
2. **DOSCALLS' refused buffers.** `DosFindFirst` / `DosFindNext`, `DosQueryModuleName`, `DosQueryFSAttach`, `DosTransactNPipe` / `DosCallNPipe` / `DosPeekNPipe`, `DosDevIOCtl`, `DosQueryExtLIBPATH`.
3. **The rest of DOSCALLS,** file by file of the loader, then its marks removed.
4. **TCPIP64,** in place of `we_bounce_socket` and `tcpip64::bounces`.
5. **PMWIN and PMGPI.** Calls whose records are laid out alike at both widths become native:
   points, rectangles, `WinQueryWindowText`'s buffer, `GpiCharStringAt`'s characters.
   This retires `KeptCopies` for them; ADR-0210's addendum on PM records is superseded as each call becomes native. Structures laid out otherwise stay converted.
6. **The copying removed.** `Bounced`, `KeptCopies` and the copy marks of `gen_api`'s rows go, once no call needs them.

## Consequences

- One handler serves both widths, and what a WE program passes is what the handler reads.
  A handler converted outright makes no copy; one that goes through `through_low_all` (stage 2) copies only the lengths it names, so nothing is cut short, and a length it reads from the program's memory is given to it from the same copy.
- A pointer past 4 GB costs no copy. `DosRead` into a large buffer in the reservation area goes page by page into the program's own frames.
- Until stage 6, two paths coexist. Every converted call removes some copying code; every unconverted call keeps its marks and their tests.
- The accessors are the one place that turns a guest address into memory, so a guest address can be bounded and checked in one place for both widths.
  A handler that still takes `u32` addresses cannot be given a WE pointer past 4 GB: it is copied or refused, as now.

## Unverified

Warpine's own design, with nothing in IBM's documentation to follow. What WE programs see is unchanged apart from calls that were refused now working.
That `ERROR_INVALID_PARAMETER` answers a pointer that is no memory, as for 32-bit programs, is Warpine's choice.

## Addendum 2026-12-19: stage 1 built

- **`GuestPtr`** (`guest_ptr.rs`) is `Narrow(u32)` or `Wide(u64)`.
  A WE call that is not native still hands its handler an address lowered or copied below 4 GB, which is a guest-physical address the program's own lowering would refuse (the pool's own address).
  So the pointer remembers which kind it is, and a narrow one is reached as a 32-bit program's is.
- **The accessors** are `read_bytes_at`, `write_bytes_at`, `read_at` / `write_at` (for `u16`, `u32` and `u64`, through a `GuestValue` trait, with no unsafe code), `low_of`, `ext_of` and `checked_add`.
  A string accessor comes with the first handler that needs one.
- **`through_low(p, len, written, f)`** is the bridge for handlers whose insides still take 32-bit addresses.
  Below 4 GB it passes the lowered address; past it, a copy of exactly the length the handler names, at most 1 MB, written back when `written`.
  The handler knows its own lengths, so this copy cannot be cut short as a mark's could.
- **The first native calls:**
  - `DosQuerySysInfo` writes its buffer through `write_bytes_at`.
  - `DosRead` / `DosWrite` (`dos_read_at` / `dos_write_at`) read and write a buffer in the reservation area a chunk at a time through `ext_read` / `ext_write`, as before.
    A buffer below 4 GB goes to the 32-bit handler, its count's place through `through_low`.
  - The registry's 32-bit closures call the same `_at` handlers with narrow pointers.
- **Retired:**
  `WIDE_POINTER_CALLS`, `wide_address`, `wide_write_bytes` and the thread-local of whole addresses, as well as `we_memory_call`'s `DosRead` / `DosWrite` cases.
  The `DosRead` / `DosWrite` transfer still goes through a scratch block below 4 GB a chunk at a time; reading straight into the area's frames is later work.
- **The native path** (`we_exec`) reads the call's arguments whole (registers, then stack slots), checks the narrow values as before (`narrow_values_fit`), and calls the native handler.
  No marks are used, nothing is lowered or copied.
  A test holds every native entry to a registry call and a row with no place written back, no structure converted and no `MPARAM`.

Tests:
`guest_ptr.rs`'s `pointers_reach_memory_at_their_width` (protected memory refused at both widths, the window, the area across a page, past a block) and `through_low_copies_the_handlers_length`; `we_exec.rs`'s `native_calls_are_ones_their_path_can_make` and `dos_query_sys_info_writes_past_4_gb`; `we_hello high`'s check of `DosWrite` / `DosRead` with their counts past 4 GB (43 checks).

## Addendum 2026-12-19: stage 2 built

- **`through_low_all(ptrs, f)`** takes each of a call's pointers with what the handler reads or writes there:
  `Span::Bytes { len, written }`, or `Span::Str`, a string the call only reads, copied to its NUL (64 KB at most) page by page.
  `f` gets their addresses below 4 GB in order. If one pointer cannot be copied, the call fails before `f` runs.
  A pointer given twice gets a copy for each, written back in order. `through_low` is its one-pointer case.
- **Native now**, their memory anywhere a WE program has it:
  - `DosFindFirst` / `DosFindNext`: the name, the handle's place, the buffer of `cbBuf` and the count's place.
  - `DosQueryFSAttach`: the name, and the buffer as long as its length's place says (read before the call), with that place.
  - `DosTransactNPipe`: the sent buffer only read, the received one written.
  - `DosCallNPipe`: the name, the sent buffer and the received one.
  - `DosPeekNPipe`: the buffer, the count, the `AVAILDATA` and the state.
  - `DosQueryModuleName` and `DosQueryExtLIBPATH` write through `write_bytes_at` themselves, without copies.
- **Left:** `DosDevIOCtl` is a stub that reads no memory (`ERROR_INVALID_FUNCTION`), so nothing is gained by making it native. A WE program passing it pointers past 4 GB still gets the refusal.

Tests:
`guest_ptr.rs`'s `through_low_all_copies_strings_and_buffers_together` (a string across a page, a buffer written back, a pointer below 4 GB as it is, a string without its NUL refused before the handler); `we_hello high`'s seven checks:
- `DosFindFirst` and `DosFindNext` with every pointer past 4 GB;
- `DosQueryModuleName`'s name the same as below 4 GB;
- `DosQueryExtLIBPATH`;
- `DosQueryFSAttach`;
- `DosPeekNPipe`'s four outputs;
- `DosTransactNPipe` with a second thread replying.

That makes 50 checks. `DosCallNPipe` is tested only indirectly: its copies are those of `DosTransactNPipe` and the name of `DosFindFirst`, and no sample makes it past 4 GB.

## Addendum 2026-12-19: the review of round fifteen

- **Outputs checked before the call acts** (ADR-0193 rule 6).
  `through_low_all` used to check a written span past 4 GB only by reading it, and the handler's own check then saw Warpine's copy.
  A `DosFindFirst` whose handle's place was read-only opened the search, failed at the write-back and leaked the handle.
  Every written span is now checked for writing (`output_ok_at`, `ext_writable`) before any copy is made, and so is `DosRead` / `DosWrite`'s count place past 4 GB (`count_place`).
- **No write-back without the call.** When a span cannot be copied, the handler does not run and no copy is written back.
  *(Superseded in part by the addendum of 2026-12-19, one refusal rule:
  a span that is not the program's memory no longer stops the handler, which gets an address that is no memory for it; nothing is written back to a span that was not copied, as before.)*
- **Overlapping outputs.** Written spans past 4 GB that overlap are refused (`ERROR_INVALID_PARAMETER`):
  each would be written back whole, undoing the other's write. This matches `we_bounce_in`'s refusal of one address given with two lengths.
- **`DosQueryFSAttach`'s length is read once.** The handler is given, in its place's copy, the very length its buffer's copy was made for, so another thread changing the place cannot make the two disagree.
- **32-bit programs make no copies and take no lock.** When every pointer is below 4 GB, `through_low_all` calls the handler at once.

**Warpine's choice (unverified):**
past 4 GB, a buffer must be readable for its whole declared length (`cbBuf`, `cbIn`, `cbOut`, `*pcbBuffLength`), at most 1 MB.
Below 4 GB the handlers take only what they use (a pipe's largest read, the attachment's size), so a length longer than the memory behind it fails past 4 GB where it works below.

Tests:
`guest_ptr.rs`'s `through_low_all_refuses_before_the_handler_acts` covers a read-only output refused before the handler, a refusal after an earlier copy writing nothing back, overlapping outputs, and a 32-bit program's pointers passed as they are.
`we_hello high` has 51 checks:
- the pipe's server end blocks before its reply thread starts;
- `DosFindNext` finds a second file;
- `DosQueryFSAttach`'s answer is checked (its type and drive name);
- `DosCallNPipe` with its name, question, answer and count past 4 GB, answered by a server thread.

## Addendum 2026-12-19: the review of the 64-bit support, and its foundations

The user asked for a review of the whole 64-bit support, for a consistent and reliable design. It found no way into Warpine's memory, and three things that make the support unreliable for a program.

### What the review found

1. **Nine mechanisms pass a call's arguments.**
   Pointers lowered into the pool's window; copies below 4 GB freed at return (DOSCALLS); copies kept until the call returns (40 PMWIN calls); structures converted (41 calls);
   small special tables (string tables, in/out places, lowered `MPARAM`s, SOM's specials); calls matched by name inside the dispatch (exceptions, memory, threads, exit lists); native pointers (this ADR); TCPIP64's own table;
   handlers branching on the width themselves (69 places in 22 files).
   No one place said how a given call is made.
2. **What works depends on where memory lands.** `DosAllocMem(OBJ_ANY)` gives memory from the 2.75 GB pool first, then from the reservation area.
   Most calls take pointers in the pool's window but not in the area, so the same call with the same buffer works until the pool is full and fails after.
   The tests rarely reached that state.
3. **The call boundary was not fuzzed,** though every value it shapes is the program's.

### Decisions

1. **Failures are made deterministic.**
   `WARPINE_HIGH_MEMORY=area` gives `OBJ_ANY` memory from the reservation area first (`HighMemory::AreaFirst`, `SharedState::we_area_first`):
   what a program sees once its pool is full, from its first allocation *(since the addendum below, `OBJ_ANY` stays in the pool and fails when it is full; the mode now stands for memory asked for with `WRP_OBJ_AREA`)*.
   The integration test `we_samples_with_memory_from_the_area_first` runs the WE samples that allocate such memory under it and holds their failing checks to exactly `tests/we_area_gaps.txt`.
   A check that fails and is not listed is a regression (or a new gap, to list); a listed check that passes is a gap closed, and the test fails until it is struck off.
   On 2026-12-19 the list has 21 checks in five samples:
   SOM's `somRenew`, the container's structures and `pStorage`, dialogs' and controls' pointer parameters, `HK_FINDWORD`, `WinEnumObjectClasses`, `VioWrtTTY`.
2. **One route a call.** `we_exec::route(ordinal)` alone decides how a call reaches its handler (`Route`:
   `Socket`, `Exception`, `Memory`, `StartProcess`, `SomSpecial`, `InfoBlocks`, `ExitList`, `CreateThread`, `Table`, `Pm`, `Subsystem`, `Native`, `Registry`, `Unavailable`), and the dispatch follows it.
   `every_call_has_one_route` holds every hand-kept list to it: each names calls that exist, and each call goes the route its list means.
3. **The reach of every call is counted.**
   `we_exec::reach(row)` says what a call's pointers take of memory in the area (`Reach`), from its route and its marks, and a refused call's warning names it.
   `calls_reach_memory_past_4_gb_as_counted` pins the counts, so a change in them is a decision:

   | Reach | Calls | What it means |
   |---|---:|---|
   | `Values` | 327 | no pointer among its arguments |
   | `Whole` | 15 | every pointer where it is (native calls, the memory calls) |
   | `Copied` | 115 | every pointer, through copies of the lengths its row's marks give |
   | `Partly` | 32 | some pointers through copies, the others (a converted structure among them) refused there |
   | `Window` | 509 | a pointer there is refused |

   The stages of this ADR bring `Window` and `Partly` to 0 and move `Copied` to `Whole`. They may only shrink otherwise. *(The counts as they stand are in the latest stage's addendum below.)*
4. **The argument shaping is fuzzed.**
   `we_args`, `narrow_values_fit`, `som_special_args` and `lower_address` moved into `loader/we_args.rs`, which needs no loader.
   The fuzz target `we_args` gives them registers, stack slots and masks the input chooses and holds the result to the masks:
   a pointer the address Warpine reaches it at or a refusal naming its argument, never a 64-bit address cut to its low half, never the pool's own addresses or its tables.
5. **The order of the stages is kept,** with these foundations first:
   stage 3 (the rest of DOSCALLS) next, then TCPIP64, then PMWIN / PMGPI, where most of the 21 gaps are.
   `we_exec.rs` is split further (the structure conversion, the copies) once stage 3 has shrunk it; `we_args.rs` is the first part out.

### Left open

- **`route` is worked out at every call,** with another search of the rows. A table by ordinal built once would do if it shows in a profile.

- **One refusal rule.** A pointer that is no memory answers the row's refusal on the old routes and the handler's own code on the native one. It becomes the handler's everywhere as calls turn native.
- **The kept copies' settling by stack pointer** (`KeptCopies`) stays until stage 5 removes the copies.
- **Per-call tests at three places** (below 4 GB, the window, the area) are not generated yet: the area-first run covers what the samples call, not each of the 998 rows.

### The review of this addendum's commit (2026-12-19)

- It compared the dispatch before and after for every ordinal from 0 to 65,535: the same branch, the same memory-call attempt and the same result kind for each.
- `reach` had counted a call with a converted structure (`STRUCT_CALLS`:
  `DosOpen`'s `EAOP2`, `WinQueryClassInfo`, `DevOpenDC` …) as `Copied`, though the structure is lowered and so refused in the area. Such a call is `Partly` now:
  115 `Copied`, 32 `Partly`.
- The area-first test took one passing line as a sample having run to its end, so a sample ending early would have read as gaps closed. It asks for the sample's `done` line now, and pins the area's size.

## Addendum 2026-12-19: area memory is asked for (`WRP_OBJ_AREA`)

**The user's decision.** Until every call takes pointers in the reservation area, where a block lies must not depend on how full the pool is.

- **`OBJ_ANY` is the pool and nowhere else.** *(Since round thirty-eight `OBJ_ANY` goes on in the area when the pool has no room:
  this ADR's addendum of 2026-12-22, `OBJ_ANY` falls over to the area.)* A full pool answers `ERROR_NOT_ENOUGH_MEMORY`.
  This supersedes ADR-0203's addendum, decision 5 ("the pool first, and the region past 4 GB when the pool has no room").
- **`WRP_OBJ_AREA`** (`os2/warpine.h`, 0x40000000) asks for the reservation area and nowhere else, with `OBJ_ANY` beside it or without. It never falls back to the pool.
- **Refusals:**
  - `ERROR_NOT_ENOUGH_MEMORY` where the process has no area (`WARPINE_HIGH_MEMORY=pool` or `off`, or a host that refuses it), so a program's "no memory past 4 GB" path stays one test;
  - `ERROR_INVALID_PARAMETER` with `OBJ_TILE`, as a tiled block cannot lie at 512 GB;
  - `ERROR_INVALID_PARAMETER` to a 32-bit program, as for any bit `DosAllocMem` does not know (no code: `ALLOC_FLAGS` is unchanged).
- **Elsewhere:** `DosQueryMem` does not report the flag (placement flags are not kept); a program tells area memory by its address, at 512 GB and up. `DosAllocSharedMem` and `DosSetMem` refuse the bit.
- **`WARPINE_HIGH_MEMORY=area` stays the test mode:** `OBJ_ANY` is the area there, so the samples' ordinary `OBJ_ANY` memory shows which calls are not safe for area memory. `tests/we_area_gaps.txt` is that list, still 21 lines.
- **Code:** `we_memory_call` (`we_exec.rs`) alone; `ext_alloc_mem` and `alloc_mem_with` are unchanged.

**Warpine's choices (unverified):** the flag, its value (above the bits Open Watcom's `bsememf.h` defines for the memory calls), and the three refusals.

**Tests:**
`obj_any_stays_in_the_pool_and_the_area_is_asked_for`, `the_area_flag_without_an_area_is_no_memory` (`we_exec.rs`), `dos_alloc_mem_refuses_the_area_flag` (`vmem.rs`).
`we_hello high` has 54 checks:
`OBJ_ANY` with the pool full fails and the pool still gives what fits; the area's checks ask with the flag; the flag with `OBJ_TILE` is refused.
`we_pm_test`, `we_socket_test` and the GDB test ask with the flag in place of filling the pool. `mem_protect_test` (49 checks) holds the 32-bit refusal.

## Addendum 2026-12-19: one refusal rule

**The question.** A pointer that is no memory answered differently by route:
the native route refused it with `ERROR_INVALID_PARAMETER` before the handler ran, so a bad buffer hid a bad handle or level that a 32-bit program would be told of first.

**The rule.** Two kinds of failure, kept apart:

- **N, not the program's memory** (unreadable, or written and not writable): the handler fails it, where and as it fails such a pointer below 4 GB.
  The boundary gives the handler `guest_ptr::NO_MEMORY` (0xF8000000) in its place:
  an address past the pool's end, in no region of guest memory, never chosen by the program.
  The handlers already check their outputs before they act (ADR-0193 rule 6), so nothing is taken or made.
- **L, a limit of the copying itself**: refused at the boundary with `ERROR_INVALID_PARAMETER` (a span past 1 MB, written spans past 4 GB that overlap) or `ERROR_NOT_ENOUGH_MEMORY` (no memory for a copy).

**What changed:**

| Where | Before | Now |
|---|---|---|
| `through_low_all` (`DosFindFirst`, `DosFindNext`, `DosQueryFSAttach`, `DosTransactNPipe`, `DosCallNPipe`, `DosPeekNPipe`) | 87 before the handler | `NO_MEMORY` to the handler |
| a string with no NUL it could reach | 87 | its readable start, at most 4096 bytes, as `read_guest_string` reads one below 4 GB; `NO_MEMORY` when its first byte is no memory |
| `DosRead` / `DosWrite`, a buffer that is nowhere | 87 before the handle | `NO_MEMORY` to the handler: a bad pipe handle answers first |
| `DosRead` into area memory not writable | the data taken, then 87 | checked first (`we_ext::ext_reachable`, which backs no page, over at most the 64 MB a read takes): nothing taken |
| `DosWrite` from area memory part unreadable | the readable start written | the whole buffer checked first, as the 32-bit call reads it whole |
| `DosQueryFSAttach`, a length's place not writable | 87 before the drive's checks | the handler's answer, after them |
| a refused call whose result is a pointer (59 SOM rows) | 87 as the pointer | NULL |
| a refused TCPIP64 call giving a pointer | NULL, no error | NULL with `SOCEFAULT` |
| `DosFreeMem` / `DosSetMem`, an address the program has no memory at: past 4 GB in neither the window nor the area, the area's without one, or below 4 GB in the pool's own range (mapped only at `WE_HIGH_BASE`) | 87 | `ERROR_INVALID_ADDRESS`, as the handlers answer no block |

**Consequences the rule brings** (a handler now runs where the call was refused at once):
- `DosRead` on an anonymous pipe with a bad buffer waits for data before it fails, as the 32-bit call does.
- `DosCallNPipe` with a valid name and a bad buffer connects and waits before it fails.

**Left as it is, on purpose:**
- `DosQueryMem` of such an address stays 87: no handler of it answers `ERROR_INVALID_ADDRESS`.
- A stack slot that cannot be read refuses the call (a 32-bit call reads it as 0).

**Warpine's choices (unverified):** `NO_MEMORY`'s value; 87 for the copying's limits; NULL for pointer results; `DosSetMem`'s `ERROR_INVALID_ADDRESS` past 4 GB (the 32-bit handler leaves an untracked address alone with `NO_ERROR`).

**Left open:**
- The old routes (copies by the row's marks, PM, the subsystems) still answer the row's refusal for kind N; they follow as their calls become native (rounds 19 to 26).
- No memory for a copy on the old routes answers as an argument (87, or `PMERR_INVALID_PARAMETERS`), not as no memory.
- A refused socket call reports `SOCEFAULT` whatever the reason.

**Tests:** `a_pointer_that_is_no_memory_fails_as_below_4_gb` (`we_native.rs`:
every native call, each pointer at `NO_MEMORY`, outside the window and the area, and in the area where no block is, the three answers equal);
`through_low_all_gives_no_memory_for_what_is_not_the_programs`, `through_low_all_copies_strings_and_buffers_together` (`guest_ptr.rs`); `we_hello high`, 59 checks (a bad buffer does not hide a bad handle, level or pipe;
`DosFreeMem` of no block; a read into a decommitted page takes nothing), 19 with the pool alone.

**The review of this round** (three readers, each finding put to a second reader to refute; nothing found against isolation):
- `DosRead` into area memory checked the first 64 MB for writing and then read the whole length: a tail the program may not write lost a chunk the file had given.
  One length now, the 64 MB a read takes, for the check and the read, as for a 32-bit program.
- Tests added: `a_span_is_reachable_by_its_pages_states_without_frames` (`we_ext.rs`); `DosFreeMem` / `DosSetMem` of no block and `DosQueryMem` left to its row (`we_exec.rs`); the 59 pointer rows counted.
- Words: the reference manual's pointer rule, two changelog entries, and the address rule's wording (the pool's own range below 4 GB is no block either).
- **Tests still indirect:**
  `DosWrite` from an area buffer partly unreadable, and a `DosRead` past 64 MB, have no test of their own (they need a file behind a mock loader); `ext_reachable` and the sample's decommitted-page read cover their parts.


## Addendum 2026-12-19: the three-place test, and the structure conversion under a fuzzer (round eighteen)

**The question.** The stages to come move hundreds of calls from copies to native pointers. Nothing held a call to one answer wherever its memory is: the samples test a few calls with memory past 4 GB, each by hand.

### The three-place test

- **What it is.**
  `samples/we_places` makes each listed call three times, its pointers below 4 GB, in the pool's window and in the reservation area, with the same values.
  The three answers must be the same: the result, and every byte of the data the pointers name.
- **Each argument has a slot** of its own in the place's block, twice its data's size. A byte written past the data fails the call.
- **The list is generated.** `samples/we_places/calls.inc` is written by `src/loader/we_places.rs` (test code) from `WE_CALLS`:
  every row `we_exec::reach` counts `Whole` or `Copied`.
  An argument's kind and size come from the row's marks; the values a call needs to do its work come from the module's `HINTS` (a file's handle from the sample's set-up, a level, a name).
- **A call that becomes native joins it.** `the_three_place_table_is_the_rows` fails while the file is stale.
  A pointer its row does not size needs a hint, or the test says which. `WARPINE_UPDATE_PLACES=1 cargo test --bin warpine we_places` rewrites the file.
- **What is not compared** is marked in the hints: a handle made anew each time, the time, a name that must be new each time (`%c`, the place's digit).
- **Today:**
  126 calls made (74 DOSCALLS, 52 PMWIN and PMGPI), 4 left out with their reasons (`DosFreeMem` would free the place's own memory; `WinBeginPaint` needs `WinEndPaint`; `WinMessageBox` and `WinTrackRect` wait for the user).
  57 of DOSCALLS' and 42 of PM's succeed; the others fail alike (a handle that is none, a pipe not there).
  The integration test `we_calls_answer_alike_at_three_places` holds the calls made exactly and the successes as the least there may be.
- **What is made anew** is still checked for being written: whether the call changed such an argument's data must be the same at the three places.

### What it found

| Call | What happened in the area | Now |
|---|---|---|
| `DosAllocMem` without `OBJ_ANY` or `WRP_OBJ_AREA` | its result's place there was refused (87): only the flagged allocations wrote it whole | the block below 4 GB, its address written whole wherever the place is |
| `WinNextChar` | it returned a pointer into Warpine's copy below 4 GB, freed when the call returned | a pointer a call returns into one of its copies is the program's address there (`address_of_copy`) |
| `WinPrevChar` | its start and its position, one string's, were copied apart, so the step back left the copy | a string that begins inside an earlier string's copy shares that copy (`Bounced::aliases`) |

`reach` counted all three `Whole` or `Copied` before: the count said more than was true.

### The structure conversion

- `Member`, `Layout`, the layouts, `narrow`, `widen_back` and `narrow_length` moved from `we_exec.rs` to `loader/we_structs.rs`, which needs no loader. Which call converts which argument stays in `we_exec.rs` (`STRUCT_CALLS`).
- The fuzz target `we_structs` gives every layout arbitrary bytes and pointers:
  a pointer comes out as the address Warpine reaches it at or the whole is refused, a length stays inside the 32-bit structure, nothing is written back over a pointer, a length or padding, and what comes back unchanged narrows to the same bytes.
- It found that a layout without bytes (`WIDE`, which no call converts) panicked in `narrow`. No call reached that; it converts to nothing now.

### Left open

- **Calls the test does not make.** The 541 rows counted `Partly` or `Window` join as they are converted (rounds 19 to 26); the four left out stay out.
- **Calls that only fail alike.**
  17 of DOSCALLS' and 10 of PM's are made with arguments that fail before any data moves (`DosTransactNPipe` on no pipe, `DosAddMuxWaitSem`, the `DosProtect*` calls).
  They show the refusal is the same at the three places, not that data is.
- **One thread.** The sample makes its calls from one thread; a copy written back while another thread frees the memory is the unit tests' (`Bounced::write_back`).
- **Not under `WARPINE_HIGH_MEMORY=area`.** There the window's place is the area's too, so the sample skips; `we_samples_with_memory_from_the_area_first` does not run it.

**Warpine's choices (unverified):**
a string inside another argument's copy shares it only for strings the call reads; a returned pointer is mapped back only for the calls whose result points into an argument (`RESULT_INTO_ARGUMENT`:
`WinNextChar`, `WinPrevChar`).

### The review of this round (2026-12-19)

One reader, given the two commits and not their author's conclusions. Nothing against guest isolation. Fixed:

- **A record at a string that shares a copy** (`DosSearchPath`'s buffer at its file name, the file name inside its path) got a short copy of its own, and the string was then read from it.
  The shared bytes serve the record when they hold it, else the argument is refused, as for one address given twice (`keep`).
- **A pointer result was mapped for every pointer row**: `WinDdeRespond`'s `MRESULT` could by chance lie in a copy. Only the two calls above are mapped now.
- **The mapping was lost through a chain**: focus notes owed at the call's end would have carried the copy's address. The mapped pointer returns at once; the notes go with the thread's next call.
- **What is made anew was not checked at all** in the sample (16 calls compared by their result alone): whether the call wrote it is compared now.
- Tests and words:
  a unit test for a layout without bytes; the fuzz target checks the address read, `Length16` against `narrow_length`, and changes every written byte; named constants in the sample and the hints; these choices in `doc/unverified.md`.

## Addendum 2026-12-19: stage 3a, DOSCALLS' files and paths (round nineteen)

**Status:** accepted, built.

### The calls that refused the area, or took it in part

Of DOSCALLS' 45 rows counted `Partly` or `Window`, 31 are native calls now (`we_native.rs`'s `WE_NATIVE`), by four patterns:

- **Lengths the handler knows** (`through`, stage 2's):
  the name a `PSZ` gives (`DosSetFileMode`, where no `PCSZ` marked it), a buffer with its length argument (`DosEditName`, `DosQueryNPipeInfo`, `DosQueryModFromEIP`, `DosEnumAttribute`, whose `pvFile` is a handle's place or a path as its reference type says), a buffer as long as its length's place says (`sized_by_place`:
  `DosQueryCurrentDir`, as `DosQueryFSAttach`), a `FILELOCKL` (16 bytes, alike at both widths).
- **A pointer's place** (`raised`):
  the call writes an address into 8 bytes of the program's (`DosScanEnv`, `DosAllocSharedMem`, `DosGetNamedSharedMem`, `DosQueryProcAddr`, `DosGetResource`, `DosAllocThreadLocalMemory`).
  The handler writes its 32 bits in the place or its copy, and the place then holds them whole, an address in the pool as the window's.
  A native call's row may now have `pointer_outs`; the entry raises them, not the boundary.
- **An `EAOP2`** (`with_eaop2`):
  `DosOpen`, `DosProtectOpen`, `DosCreateDir`, and the information calls at their attribute levels (`DosQueryPathInfo`, `DosQueryFileInfo`, `DosProtectQueryFileInfo`, `DosSetPathInfo`, `DosSetFileInfo`).
  The 24-byte structure is read where it is; each list is as long as its own `cbList` says and is given to the handler below 4 GB, a query's full list written back; the handler reads a 12-byte copy, and the error's offset goes back.
  These calls left `STRUCT_CALLS`, whose conversion lowered the lists' pointers and so refused them in the area.
- **An address that names something below 4 GB** (`address`):
  a shared block (`DosGetSharedMem`, `DosGiveSharedMem`) or a resource (`DosFreeResource`) is never in the area, and an address there answers as any that is none.
  `DosQueryMemState` asks the area's own page states for an address there.

`DosProtectRead` and `DosProtectWrite` are `DosRead` and `DosWrite`'s native handlers behind the lock's check.

### The file calls that were copied

23 more file calls leave the boundary's copies (`Copied`) for native entries of the first pattern, their lengths the handlers' own and no longer the row's marks:
`DosDelete`, `DosForceDelete`, `DosDeleteDir`, `DosSetCurrentDir`, `DosMove`, `DosCopy`, `DosSearchPath`, `DosQueryAppType`, `DosQueryFSInfo`, `DosSetFSInfo`, `DosQueryCurrentDisk`, `DosQueryVerify`, `DosQueryHType`, `DosQueryFHState`,
`DosDupHandle`, `DosSetFilePtr`, `DosSetRelMaxFH`, `DosSetFileLocks`, `DosCancelLockRequest`, and `DosProtectQueryFHState`, `DosProtectSetFilePtr`, `DosProtectSetFileLocks`, `DosProtectSetFileInfo`.
Their rows' marks stay in `WE_CALLS` until round twenty removes the copying for DOSCALLS; the three-place sample still sizes its data from them.

### The measure

| Reach | Before | After the first step | Now |
|---|---:|---:|---:|
| `Values` | 327 | 327 | 327 |
| `Whole` | 15 | 46 | 69 |
| `Copied` | 115 | 115 | 92 |
| `Partly` | 32 | 14 | 14 |
| `Window` | 509 | 496 | 496 |

The three-place test makes each of the 31 new `Whole` calls of the first step: 105 DOSCALLS calls now, 78 of them succeeding, none differing. The second step's calls were in it already and answer as before.

### What it found

- **`DosEditName` took a name it could not read as an empty one** and succeeded. It fails with `ERROR_INVALID_PARAMETER` now, for 32-bit programs too.
- **`we_hello` asserted the refusal** of `DosQueryCurrentDir`'s buffer past 4 GB; that check is the call working there now.
- **`DosSetRelMaxFH` took a count it could not read as 0** and succeeded. It fails with `ERROR_INVALID_PARAMETER` now, for 32-bit programs too.

### Left open

- **14 DOSCALLS rows stay `Partly` or `Window`:**
  - `DosSubSetMem`, `DosSubAllocMem`, `DosSubFreeMem`, `DosSubUnsetMem`: the sub-allocator keeps its pools by 32-bit base, so a pool in the area needs it carried to `GuestPtr`;
  - `DosListIO`, `DosListIOL`: each entry holds a buffer pointer, which the conversion still lowers;
  - `DosLoadModule`: it may end as a call chain (a DLL's initialization), which `through` cannot carry;
  - `DosSetExceptionHandler`, `DosUnsetExceptionHandler`, `DosUnwindException`: NULL only, as WE programs have no registration records of this kind;
  - `DosDevIOCtl`, `DosFSCtl`, `DosDebug`, `DosQuerySysState`: stubs, left to round twenty with the rest of DOSCALLS.
- **An `EAOP2` is not made by the three-place sample,** which has no argument that points on: `we_native`'s unit test makes one in the area, with both lists there.
- **Two `through` calls nested** (an `EAOP2`'s lists inside a call's other pointers) do not check their written spans against each other.

**Warpine's choices (unverified):** each of the patterns above; a buffer without a length's place taken as a path's 260 bytes; `DosEditName`'s answer to a name that cannot be read, and `DosSetRelMaxFH`'s to a count.

### The review of this round (2026-12-19)

One reader, given the two commits. Nothing against guest isolation, no copy leaked, each of the 54 entries' arguments and spans as its handler's. Fixed:

- **The refusal test tried no `null_only` pointer,** so it made no call at all for the `FILELOCKL` calls and never gave an `EAOP2` a bad address.
  It tries every pointer now, fails a call nothing was tried for, and pins the list of calls that answer only `ERROR_INVALID_PARAMETER`.
  `DosCancelLockRequest` and its `L` form read no range, and are listed as such.
- **An `EAOP2` with one address for both lists** got the read-only copy for both, so a query answered `NO_ERROR` into a copy that was thrown away. The copy is built by position: two copies, the answer's written back.
- **A pointer's place lost its upper half when the call failed** and wrote nothing (as the boundary's lowering did). It is left as it was.
- **`DosQueryCurrentDir` without a length's place** filled nothing in the area; the buffer is a path's there.
- **`FIL_QUERYEASIZEL`** is a set's attribute level too (the handlers took it; the conversion never did).
- **`DosQueryModFromEIP`'s address** is taken as the `ULONG` it is; a set's `EAOP2` gives no list of names to copy.
- **The `DosProtect*` calls all stopped at the lock's check** in the three-place sample: its set-up opens a protected handle, and they are made with it and its lock (86 of the 105 calls succeed).
- Counts: 31 calls in the first step (54 in the round), 14 rows left.

## Addendum 2026-12-19: stage 3b, the rest of DOSCALLS (round twenty)

### The first step: DOSCALLS' own calls

43 more DOSCALLS calls are native entries, all of the first pattern (the handler below 4 GB through `through`, its lengths its own):

- **Semaphores:**
  `DosCreateEventSem`, `DosOpenEventSem`, `DosResetEventSem`, `DosQueryEventSem`, `DosCreateMutexSem`, `DosOpenMutexSem`, `DosQueryMutexSem`, `DosCreateMuxWaitSem`, `DosOpenMuxWaitSem`, `DosWaitMuxWaitSem`, `DosAddMuxWaitSem`, `DosQueryMuxWaitSem`.
  A muxwait's records are as many as the call's count says, or as its count's place says where the program has it, at most the 64 a muxwait holds.
- **Pipes:** `DosCreatePipe`, `DosCreateNPipe`, `DosQueryNPHState`, `DosQueryNPipeSemState`, `DosWaitNPipe`.
- **Processes and threads:**
  `DosExecPgm` (its argument strings and environment measured where they are, as the boundary's copy measured them; a list that cannot be measured is the handler's to fail), `DosWaitChild`, `DosWaitThread`, `DosSetSignalExceptionFocus`, `DosEnterMustComplete`, `DosExitMustComplete`, `DosFreeThreadLocalMemory`.
- **Modules:** `DosQueryModuleHandle`, `DosQueryProcType`, `DosQueryResourceSize`, `DosSetExtLIBPATH`.
- **Date, time and the rest:** `DosGetDateTime`, `DosSetDateTime`, `DosTmrQueryFreq`, `DosTmrQueryTime`, `DosAsyncTimer`, `DosStartTimer`, `DosGetInfoSeg`, `DosErrClass`, `DosQueryCp`.
- **The four stubs:** `DosDevIOCtl` and `DosQuerySysState` read nothing of their pointers, `DosFSCtl` and `DosDebug` answer as the registry's stubs do.

No DOSCALLS row is `Copied` any more. Left of DOSCALLS: the sub-allocator's four calls, `DosListIO` / `DosListIOL`, `DosLoadModule` and the three exception-handler calls.

| Reach | Before | After the first step |
|---|---:|---:|
| `Values` | 327 | 327 |
| `Whole` | 69 | 110 |
| `Copied` | 92 | 55 |
| `Partly` | 14 | 12 |
| `Window` | 496 | 494 |

The three-place test makes 109 DOSCALLS calls (the four stubs joined), 87 succeeding, none differing.

### The second step: queues, NLS, messages and conversions

17 calls of QUECALLS, NLS, MSG and UCONV, which took pointers in the pool's window only, are native entries, and the boundary's two special cases for them are gone:

- **Queues** (`DosCreateQueue`, `DosOpenQueue`, `DosQueryQueue`, `DosWriteQueue`, `DosReadQueue`, `DosPeekQueue`).
  A queue passes its element's data on unread, so its entry keeps the address at 64 bits (`QueueEntry::addr`):
  one in the area comes back whole, one in the window as the window's. `DosReadQueue` and `DosPeekQueue` are of the second pattern:
  their work (`read_queue`, `peek_queue`) writes the element out through a function of the caller's width, a WE program's into its places where they are, the address in an 8-byte place.
  An element is still taken off only once every place was written. Another process's queue takes no address past 4 GB (`ERROR_INVALID_PARAMETER`):
  nothing there is shared.
- **NLS** (`DosQueryCtryInfo`, `DosQueryDBCSEnv`, `DosMapCase`, `DosQueryCollate`): the first pattern, a table's span at most what its kind holds.
- **Messages** (`DosPutMessage`, `DosQueryMessageCP`, `DosInsertMessage`, and `DosGetMessage`, which is no row).
  A table of string pointers has 8-byte entries in a WE program:
  `we_native::message_table` reads them where they are and gives the handler a 4-byte table of the strings below 4 GB (copies of those in the area).
  `TABLE_CALLS` keeps `DosGetMessage` alone, as a call outside the rows whose pointers go whole to `we_native::get_message`; `we_table_call` is gone.
- **Conversions** (`UniCreateUconvObject`, `UniUconvToUcs`, `UniUconvFromUcs`, `UniFreeUconvObject`). The conversions are of the second pattern:
  one handler for both widths takes its places as `uconv::Conversion`, pointers and `size_t`s of 4 bytes or 8, and reads and writes the buffers they name where they are.
  `INOUT_PLACES`, the boundary's lowering of those places before the call and raising after, is gone.
  A count of input past what one call converts is the handler's `ULS_INVALID` (the boundary answered `ERROR_INVALID_PARAMETER` for one past 32 bits); room past 32 bits is room.

| Reach | After the first step | After the second |
|---|---:|---:|
| `Values` | 327 | 327 |
| `Whole` | 110 | 127 |
| `Copied` | 55 | 55 |
| `Partly` | 12 | 12 |
| `Window` | 494 | 477 |

The three-place test makes the 17 calls too, in its run without a desktop: 126 calls, 101 succeeding, none differing.
The conversions fail alike there (their places point on to buffers, which the sample cannot make); `we_native`'s unit test converts both ways in the area, reads a queue's element back and inserts a message's strings from a table there.

**Found:** `UniCreateUconvObject` took a name it could not read as an empty one, and made an object of the process codepage; it answers `ULS_INVALID` now, for 32-bit programs too.

### The third step: the last rows, and the copying removed

The ten DOSCALLS rows left take their memory anywhere, and the boundary copies nothing for a registry call any more:

- **The sub-allocator** (`DosSubSetMem`, `DosSubAllocMem`, `DosSubFreeMem`, `DosSubUnsetMem`).
  A pool lies in memory the program names, and its blocks are addresses in it, so no copy can stand for it.
  A pool in the area is kept in a table of its own under its 64-bit base (`SharedState::suballoc_area`, `suballoc.rs`'s `area_sub_*`):
  the same table as below 4 GB, holding one pool at a fixed address, a block being its offset from there added to the base.
  The pool's memory must be a block's of the program's (reserved or committed) and no other area pool's; its block's address is written whole into the 8-byte place; it ends with `DosSubUnsetMem` or when its memory is freed.
  Pools below 4 GB or in the window go to the handlers as before.
- **`DosListIO` / `DosListIOL`.**
  The list's entries are read where they are at their 64-bit layout (56 and 60 bytes), each buffer taken as long as its entry's count says and written by a read.
  The handler gets 32-bit entries below 4 GB, and what it wrote there (`Actual`, `RetCode`) goes back into the program's. Their rows in `STRUCT_CALLS` are gone.
- **`DosLoadModule`.** Its handle's place is written after the module's `_DLL_InitTerm` ran, when the call's copies are gone.
  So `ChainThen::LoadModule` holds the place as a `GuestPtr`, and the native entry gives the chain the place as the program passed it (`we_load_module_result`, `give_module_handle`).
- **The exception calls** (`DosSetExceptionHandler`, `DosUnsetExceptionHandler`, `DosUnwindException`, `DosRaiseException`, the route of their own).
  A report is read where the program has it. A registration record is on the thread's stack, by the API's own rule, and a WE thread's stack is below 4 GB:
  one elsewhere is refused as before. They count as `Whole`.

**Removed:**
`BOUNCE_MODULES` and the registry route's copies (`we_bounce_in` serves PM's calls alone now); `gen_api`'s list of array parameters (`ARRAY_PARAMS`), the rows' `arrays` and `WeCount`, as the calls they sized are native entries with their own lengths.
`the_base_modules_calls_take_memory_anywhere` holds every row of DOSCALLS, QUECALLS, NLS, MSG and UCONV to `Values` or `Whole`.

| Reach | After the second step | After the third |
|---|---:|---:|
| `Values` | 327 | 327 |
| `Whole` | 127 | 137 |
| `Copied` | 55 | 55 |
| `Partly` | 12 | 11 |
| `Window` | 477 | 468 |

The three-place test makes 133 calls in its run without a desktop, 107 succeeding, none differing (the exception calls are not made there:
their records are on the stack).
`we_hello high` sets a pool in the area, takes and frees blocks, reads a queue's element back, maps a string's case and loads a module with its name there.
`tests/we_area_gaps.txt` keeps its 21 lines: they are PM's, SOM's and VIO's.

**Left open:**
an exception's registration record outside the stack (refused, as the API asks); a pool in the area is the process's own, never a shared one (the area is no shared memory); `DosListIO` refuses two reads into one buffer of the area (their copies cannot both be written back).

### What the review of round twenty found

- **A list of strings in the last page of the address space** (`DosExecPgm`'s arguments or environment at `0xFFFFFFFFFFFFF000` and up) made the measuring sum pass 64 bits:
  a panic of Warpine's, by the program's choice. The native entry measures an address before anything sorts it, which the copies never did.
  The page's rest is computed without the sum, and the refusal test tries that page for every call.
- **A queue's data word was lowered and raised as an address.** A queue does not read it, and a program may pass any word; one in the pool's range below 4 GB came back as the window's. It is kept and given back as written.
- **`DosLoadModule` dropped a module's initialization** when a copy could not be written back after the load (the name buffer freed meanwhile): the module stayed loaded, never initialized. The chain goes on whenever the handler ran.
- **A pool over two blocks of the area outlived the second one.** A pool ends when any of its memory is freed.

## Addendum 2026-12-20: stage 4, TCPIP64 (round twenty-one)

TCPIP64 is WE programs' own module, outside the generated rows:
its table (`tcpip64::CALLS`) gave each call a pointer mask, the boundary lowered those pointers, and a second table (`tcpip64::bounces`) named the ones copied below 4 GB when they lay in the area.
Three calls were left out of that table and refused memory there: `select`, `ioctl` and `getaddrinfo`.

**Decision.** The boundary passes a TCPIP64 call's arguments whole to `tcpip64_native`, which is the one place that says what each argument is.
Each pointer is taken where the program has it, through `through_low_all`, with the length its call gives:

- **An address or an option's value** by its length argument, or by its `socklen_t`'s place (`t64_placed`: the place read once, at most 4096 bytes, and a place past 4 GB given to the handler as its copy holding that length).
- **A send's or a receive's buffer** as long as the call moves at most, 64 KB (`MAX_SOCKET_BUF`), as below 4 GB. The megabyte a copy was capped at is gone with the special case. A `size_t` past 32 bits is taken as the most.
- **Names and texts** as strings, or as long as their size says, at most 64 KB.
- **`select`'s three sets** (written) and its 16-byte `timeval`.
- **`ioctl`'s argument** by its request: an `int`, a `struct ifreq` of 32 bytes, or a `struct ifconf` whose buffer is taken where it lies too.
  The handler is given a record of Warpine's naming the buffer (the program's own address for one below 4 GB or in the window, the copy for one in the area, at most 64 KB of it), and the bytes written go back into the program's `ifc_len`; its pointer is not touched.
- **`getaddrinfo`'s** names, the four `int`s of its hints, and its result's 8-byte place. The chain itself is Warpine's, below 4 GB, as before.
- **A pointer result** (`inet_ntop`, `if_indextoname`) is the program's own argument.

A pointer that is no memory fails the call as below 4 GB (`EFAULT`, `EAI_FAIL`, or the call's own answer: `inet_pton` 0, `if_nametoindex` 0). What the copying cannot do answers `EFAULT` (`EAI_FAIL` for the two resolver calls).

**Removed:** `we_bounce_socket`, `tcpip64::bounces`, `BounceLen`, `size_args`, and `Bounced`'s write-back and raising, which only sockets used.

**`WrpIoSubmit2`** reaches a request's buffer through the same reads and writes (`we_read_bytes` / `we_write_bytes`, which the `GuestPtr` accessors are).
Its check of a read's buffer at the submit stays its own: it takes no frames for pages the I/O has not written yet, where `output_ok_at` backs them.
A test holds the two to the same answer on committed, reserved, read-only and guard pages.

TCPIP64's calls are no rows of `WE_CALLS`, so `REACH_COUNTS` does not change (`Window` 468, `Partly` 11), nor does `tests/we_area_gaps.txt` (21 lines). `we_socket_test` makes the three calls with their memory in the area, 43 checks.

**Unverified (Warpine's own):** the caps of 4096 bytes for a placed buffer and 64 KB for names and an interface list in the area; a buffer shorter than its stated size failing where the size runs into memory that is none.

### What the review of round twenty-one found

- **A `socklen_t` was taken as a `size_t`** for `inet_ntop`'s size and `getnameinfo`'s lengths:
  with anything in its register's upper half it became 64 KB, so a short buffer was overrun below 4 GB or refused in the area.
  Only `gethostname`'s and the data calls' lengths are `size_t`s.
- **A buffer in the area with its length's place below 4 GB** let the handler read a length larger than the buffer's copy.
  With either in the area the handler now gets a place of Warpine's holding the length taken, and its answer goes into the program's place when it changed it (a place that said more and was not asked for keeps the program's word).
- **A copy that could not be written back turned the result into a failure** after the call had acted: an accepted socket was lost, received data dropped. The handler's result stands, as before the round.
- **`FIONBIO`'s `int` had to be writable**, and an address was taken as long as its stated length where a handler reads at most the longest address: both failed valid calls in the area only.

**Left open:** one set given to `select` twice in the area is refused (two written copies of one place); an output buffer in the area must be writable for its whole stated size, where below 4 GB only what is written must be.

## Addendum 2026-12-20: VIO, KBD and MOU (round twenty-two)

The 95 subsystem calls a WE program may make (68 with pointers) go to sub-dispatchers that read a 32-bit caller's Pascal slots, shared with 32-bit and 16-bit programs. They are not made native handlers: the boundary gives them copies.

**Decision.**

- A pointer argument that lies in the reservation area reaches the sub-dispatcher as a copy below 4 GB (`through_low_all`), as long as its call reads or writes there, written back after the call when the call writes it.
  Pointers below 4 GB or in the window go as before.
- The lengths: `gen_api`'s `fixed` marks where the pointer's type gives its size, and `loader/we_sub.rs`'s table for the 22 calls it does not:
  a count argument (`VioWrtTTY`), the count a `PUSHORT` names (`VioReadCellStr`), a request's own `cb` (`VioGetState`), a string (`MouOpen`), one cell or attribute.
  A test holds every pointer of every row to exactly one length.
- A converted structure (`VIOMODEINFO`, `VIOPHYSBUF`) is copied at its 64-bit layout, then narrowed from the copy as before.
- A length is read from the program's memory once to size the copy; the handler reads it again.
  With nothing changing it between the two the handler touches no more than the copy holds:
  each cap (`KbdStringIn`'s 255, a state request's 38, a pointer shape's 4, a screen's cells) is the handler's own.
  A program that changes it meanwhile gets the handler's writes into Warpine's scratch memory of its own guest, a block of whole pages, never host memory (unverified, Warpine's own).
- Where no memory is, the handler gets `NO_MEMORY` and fails the call as it fails such a pointer below 4 GB (`VioWrtTTY`, which writes what it can read, writes nothing).

**Measures.** `REACH_COUNTS`: `Whole` 137 to 205, `Window` 468 to 400 (`Partly` 11). `tests/we_area_gaps.txt`: 21 lines to 20.
The three-place test makes the subsystem calls too, through their reversed imports (`_os2p_<Name>`, the rows' order):
196 calls in its run without a desktop, 139 succeeding, none differing.
The 22 MOU calls fail alike there, no pointer device being open without a display; `VioWrtTTY`, `VioSetMode`, `VioPopUp` and the two waits are left out of it (`we_vio_test` makes `VioWrtTTY`).

**Left open.** One place given for two answers in the area (`VioGetCurPos(&x, &x)`) is refused, where below 4 GB the second answer wins. `VIOFONTINFO.pbData` is a 16:16 pointer by the API's shape and names no memory past 4 GB.

### What the review of round twenty-two found

- **Records a call only reads had to be writable**, and were written back after the call: `gen_api` marks every sized pointer of these rows as written.
  `we_sub.rs`'s `RETYPED` names the 15 inputs (`KbdSetStatus`, `VioSetCurType`, the `MouSet*` calls, `MouReadEventQue`'s wait flag …).
- **Spans longer than the handler touches** failed valid calls in the area only:
  `VioReadCellStr` / `VioReadCharStr` with a count past the screen's rest (65535 for a small buffer), `VioGetConfig` (10 bytes written, 32 marked), `KbdGetHWID` (as long as its `cb`).
  They are sized as the handler writes now.
- **An argument on the stack that cannot be read** became 0 on the area's path; the call is refused as before.
- **`VioWrtCellStr` took its count's whole slot** where the copy took a `USHORT`: the handler takes the low 16 bits now, for both widths.

**Left open.**
`VioWrtCellStr`, `VioWrtCharStr` and `VioWrtCharStrAtt` need their whole count readable in the area, where below 4 GB a string running into no memory is written as far as it reads.
`VioGetState` with a `cb` under 6 answers `ERROR_VIO_INVALID_PARMS` there in place of `ERROR_VIO_INVALID_LENGTH`.
`MouRegister` takes a name that ends with its block.
`VIOMODEINFO`'s extended-data address, which no handler reads, is still lowered as a pointer, so one naming the area refuses the call.
`KbdSetCustXt` keeps the address it was given, a copy's when the table is in the area; nothing reads it.


## Addendum 2026-12-20: stage 5a, PMWIN's calls (round twenty-three)

PMWIN's handlers read their arguments as a 32-bit caller's stack slots, through a sub-dispatcher shared with 32-bit programs.
Until this round a WE program's string past 4 GB was copied below it for the call, the single records of 40 calls too (`PM_RECORD_CALLS`), the copies kept while the call might run the program and settled by the thread's stack pointer; a buffer without a mark (`WinQueryWindowText`'s) was refused.

**Decision.**

- A PMWIN handler takes its pointers as `GuestPtr`s.
  `loader/we_pm.rs`'s `PM_WHOLE` names each converted call with the arguments its handler takes that way, 82 calls (80 of them wholly; `WinCreateWindow` and `WinQueryClassInfo` have other pointers left).
  For those arguments the boundary copies nothing and refuses nothing:
  a pointer below 4 GB or in the pool's window goes in its slot as before; one that does not lower goes whole beside the slots (the thread-local that carries whole message parameters), its slot holding `NO_MEMORY`, and the handler's `ptr(k)` (`we_exec::pointer`) gives it back.
  A 32-bit caller's argument is the slot, as it was.
- Each access happens when the handler makes it, at the program's address, with the handler's own length.
  So a call that runs the program before it returns needs nothing kept:
  `WinQueryWindowText` on a window of the program's class sends `WM_QUERYWINDOWPARAMS` with the buffer's own address as `pszText`, and ends the string there when the procedure has returned; `WinCalcFrameRect` sends the program's rectangle.
  `WinCreateStdWindow` writes the client's handle to its place after `WM_CREATE` ran, and takes it back there on a veto.
- A pointer result into an argument (`WinNextChar`, `WinPrevChar`) is noted whole by the handler (`note_pointer_result`) and returned whole by the boundary. Positions in one string are compared as the program's addresses.
- `WM_CREATE`'s `CREATESTRUCT` gives `pszClass` and `pszText` back as the program passed them, whole when they lie in the area (`text_wide` / `class_wide`).
- Memory that is below 4 GB by its nature stays so: a `DDESTRUCT` is shared memory, an error-information block is Warpine's, an integer atom is a value. A pointer elsewhere is no such block and fails the call.
- A handler too long to convert reads its string through a copy with the handler's own length (`through_low_all`): `WinLoadLibrary` and `WinLoadProcedure`'s names, `WinWaitMuxWaitSem`'s user word.
- Where no memory is, the handler fails the call as it fails such a pointer below 4 GB. `WinSetWindowText` with a string in memory not committed sets an empty text at both widths; the boundary refused it before.

**Removed:**
`PM_RECORD_CALLS`, the copying of PMWIN's strings and records, `RESULT_INTO_ARGUMENT`, `address_of_copy`, the copies' aliases for strings inside one another, and the buffers' and records' part of `we_bounce_in`.
PMGPI's strings are still copied and kept (stage 5c).

**Measures.** `REACH_COUNTS`: `Whole` 205 to 285, `Copied` 55 to 5, `Partly` 11 to 5, `Window` 400 to 376. PMWIN's rows left are the 18 of stage 5b:
message parameters, converted structures, `WinSetWindowPtr`, a dialog's creation parameters, `WinCreateWindow`'s control data and presentation parameters.
A test holds every string of a PMWIN row to a handler that takes it whole. The three-place test makes 80 PM calls (52), 57 succeeding.
`tests/we_area_gaps.txt` stays at 20 lines: its PM lines are stage 5b's.

**Found on the way.** `WinQueryCpList`'s mark gave its buffer one `ULONG`, whatever its count said: the copy was short for two code pages. The handler's own length has no such gap.

**Left open.**

- `HK_FINDWORD`'s hooks are not called for a text in the area (a hook's arguments are 32-bit words): the text is drawn with the default breaks. Stage 5b.
- `WinCreateMenu`'s template in the area is read as far as it is the program's memory, where below 4 GB the stated size must be readable whole (unverified, Warpine's own).
- `WinTrackRect` writes its rectangle at the end of the tracking best effort, as below 4 GB.
- A message Warpine sends with such a pointer reaches the program's procedure whole, but `WinDefWindowProc` and the built-in controls do not take it yet (`builtin_mparam`, stage 5b).
  So with the rectangle or the buffer in the area, `WinCalcFrameRect` on a frame whose subclass procedure passes `WM_CALCFRAMERECT` on fails (`PMERR_PARAMETER_OUT_OF_RANGE`; the copy below 4 GB made it work before this round), and `WinQueryWindowText` / `WinQueryDlgItemText` on a subclassed built-in control gives an empty text (refused before).
  Found by the round's review, with:
  - `WinCreateWindow` took a class name in the area for the atom 0 (fixed; the sample now checks the `CREATESTRUCT`'s text its procedure saw);
  - `ext_read_bytes` reserved host memory for a length before checking it (fixed: the range is checked first), which `WinMapWindowPoints`' count reached;
  - `WM_QUERYWINDOWPARAMS`' text is ended by reading up to its NUL page by page, no longer the whole `cchBufferMax`.

## Addendum 2026-12-20: stage 5b, message parameters and structures in messages (round twenty-four)

A program's own window procedure got its message parameters whole already (ADR-0188 addendum 2).
Warpine's own handling of a message (a built-in control's, a frame's, `WinDefWindowProc`'s) reads 32-bit parameters:
a pointer into the pool's window was lowered for it, and one into the reservation area was refused.
Structures in messages with pointers inside them (a container's `CNRINFO`, a record's `pszText`) were lowered member by member, and failed where a member lay in the area.

**Decision.**

- **A message's pointer into the area reaches Warpine's handling whole.**
  `with_builtin_mparams` gives the handler `NO_MEMORY` as the parameter's 32-bit value and keeps the whole one in a thread-local while the handler runs; the handler asks for it with `we_exec::message_pointer(k, mpk)` and reaches the memory through the `GuestPtr` accessors.
  A handler that does not ask fails the pointer as no memory.
  A value past 32 bits that is neither a pointer into the pool's window nor one into the area is refused as before (`PMERR_PARAMETER_OUT_OF_RANGE`).
  `WinSendMsg`, `WinSendDlgItemMsg`, `WinDispatchMsg`, `WinDefWindowProc`, `WinDefDlgProc` and the built-in classes' window procedure a subclass passes on to (`WrpBuiltinWindowProc`) all go through it; `WinPostMsg` keeps such a pointer whole in the queue.
- **Converted handlers:**
  `WM_SETWINDOWPARAMS` / `WM_QUERYWINDOWPARAMS` (the `WNDPARAMS` and its `pszText` each where they are), the list box's item text in and out and its search string, `WM_CALCFRAMERECT`, `WM_FORMATFRAME`, the menu's `MENUITEM`s,
  item text and rectangle, the entry of the other controls' strings and rectangles read straight from a parameter (MLE, spin button, slider, value set, notebook, container, help instance).
- **A pointer Warpine keeps is a 32-bit word; one into the area is kept as a stand-in** (`loader/we_alias.rs`, Warpine's own, unverified).
  The container keeps a record's `pszText`, its title, a sort's `pStorage` as words.
  `alias_lower` gives such a pointer an address in a range that is no memory in any process (`0xF810_0000` up, 256 addresses each, at most 65536 a process, never forgotten while it runs); `we_raise` gives the program its own address back, and `alias_ptr` resolves the word before Warpine follows it.
  So `CM_SETCNRINFO`'s title comes back whole from `CM_QUERYCNRINFO`, a comparison or filter gets its `pStorage` whole, and a record's text in the area is drawn, searched and edited in place.
- **`WinSetWindowPtr` keeps a pointer into the area whole** beside the window word, which reads its low half (`WinQueryWindowULong`); `WinQueryWindowPtr` gives it back whole unless the word was set since.
- **A dialog's creation parameters** go to `WM_INITDLG` as the program passed them (`WinDlgBox`, `WinLoadDlg`).
- **`HK_FINDWORD`** gets a text in the area whole (a call step's one argument whole, `CallStep::hook_whole`).
- **`WinEnumObjectClasses`** is a native call: the chain is written where the buffer is, its pointers the buffer's own addresses.

**Measures.** `REACH_COUNTS`:
`Whole` 285 to 296, `Window` 376 to 365 (`WinDlgBox`, `WinLoadDlg`, `WinSetWindowPtr`, `WinEnumObjectClasses`, and the seven calls carrying message parameters, `we_pm.rs`'s `WHOLE_MPARAMS`).
`tests/we_area_gaps.txt` holds 2 lines, SOM's (round twenty-six): the 18 PM lines are struck off. The three-place test makes 81 PM calls, 58 succeeding.

**Left open.**

- PMWIN's rows not whole yet, 8: the six taking a `QMSG` (`WinGetMsg`, `WinPeekMsg`, `WinDispatchMsg`, `WinGetDlgMsg`, `WinTranslateAccel`, `WinCallMsgFilter`:
  the structure itself must lie below 4 GB or in the pool's window; its message parameters are whole), `WinQueryClassInfo`'s `CLASSINFO`, and `WinCreateWindow`'s control data and presentation parameters.
- Built-in handlers that still read a pointer as a 32-bit address fail one into the area as no memory:
  the MLE's import and export buffer and its other structures, the notebook's `BOOKTEXT` and page information, the spin button's array of strings, the circular slider's, a button's and a scroll bar's control data, and any structure of the container's that itself lies in the area (its members may).
- `WinBroadcastMsg` gives a built-in window `NO_MEMORY` for a pointer into the area; the program's own procedures get it whole.
  So does a posted message taken out to be sent by itself (`SMI_AUTODISPATCH`); a modal dialog's loop gives it to the handler whole.
- The stand-ins are never given back: a process that shows more than 65536 distinct pointers into the area to a container gets further ones refused (logged once).
- `WinQueryWindowPtr` gives the whole pointer back as long as the window word still reads its low half.
- A stand-in is a value in `0xF810_0000`..`0xF910_0000`:
  a program that keeps an integer in that range where Warpine raises pointers (a window word read by `WinQueryWindowPtr`) gets an address back once a stand-in of that value exists (unverified, Warpine's own).

## Addendum 2026-12-20: stage 5c, PMGPI and the other PM modules (round twenty-five)

PMGPI's 106 calls with pointers took them below 4 GB or in the pool's window (its strings through the boundary's kept copies), as did the PM modules in the registry: PMSHAPI, PMSPL, PMDRAG, PMWP, HELPMGR, PMCTLS (83 calls).

**Decision.**

- **A table of lengths, as for VIO, KBD and MOU** (`loader/we_sized.rs`; round twenty-two's `we_sub.rs` is the model).
  Each pointer of a covered call has an extent written from what the call reads and writes there, not from its prototype's types:
  so many bytes, a string, a count argument times a unit (a `PPOINTL` is as many points as `lCount`), a count read from the program's memory (`PrfQueryProfileData`'s `*pulBuffLen`), a structure's own `cb`, or a function of the arguments (a `BITMAPINFO2` with its colour table, a bundle by its primitive type, `GpiQueryFonts`' metrics).
  A pointer into the reservation area reaches the 32-bit handler as a copy below 4 GB (`through_low_all`), written back after the call when the call writes there.
  One helper makes the copies for both routes (`we_through_copies`):
  PMGPI's sub-dispatcher and the registry's calls, whose arm became `we_registry_from` so that it can be made again with the copies' addresses (arguments on the stack too).
- **A bitmap's bits are taken where they are** (`we_sized::WHOLE`; `GpiCreateBitmap`, `GpiSetBitmapBits`, `GpiQueryBitmapBits`, `GpiDrawBits`): they may be longer than a copy may be (1 MB), so their handlers take a `GuestPtr` as PMWIN's do.
- **Memory that is Warpine's own** (a `DRAGINFO`, which `DrgAllocDraginfo` gives in shared memory) is never in the area:
  a pointer there is no memory for the handler, which fails it as any address that is no `DRAGINFO`; so a `DRAGITEM`, which is told by its address in one.
  A profile call's string with no NUL within 64 KB is no memory either, as the handler fails it below 4 GB. A copy that cannot be written back fails the call.
- **Why copies and not `GuestPtr`s in every handler:**
  these handlers read points, rectangles and short strings, and none runs the program while it holds them; a copy of the call's own length is exact, and converting each handler would change 32-bit code paths for no gain.
  The cost is the 1 MB bound of a copy, which only bitmap bits and metafile bits meet (the first taken whole, the second refused past it).

**Measures.** `REACH_COUNTS`: `Whole` 296 to 452, `Copied` 5 to 1, `Partly` 5 to 7, `Window` 365 to 211 (SOM's 143, WARPINE's 35 and 33 PM calls left below).
The three-place test makes 184 PM calls (81), 124 succeeding. PMGPI's strings no longer go through the boundary's kept copies (`we_keep_copies` finds none:
its removal is stage 6's).

**Left open.**

- Calls whose structures hold pointers, or are converted at the boundary and must themselves lie below 4 GB or in the window:
  `DevOpenDC`'s open data, `GpiPolygons`, `PrfQueryProfile` / `PrfReset` / `PrfAddProgram` / `PrfChangeProgram` / `PrfQueryDefinition` / `PrfQueryProgramTitles`' titles, `WinStartApp`'s `PROGDETAILS`, `SplQmOpen`'s open data,
  `WinCreateHelpInstance` / `WinCreateHelpTable`, `WinFileDlg` / `WinFontDlg` and their procedures, `WinFreeFileDlgList`, `DrgDragFiles`, `WinSetFileIcon`'s `ICONINFO`, the transfer calls' `DRAGTRANSFER`.
- The spooler's query and enumeration calls (8): their records hold pointers into their own buffer, which a copy's would misname.
- `DrgDrag` / `DrgLazyDrag`: a drag runs the program while it lasts, so its images would have to be kept through it.
- `DevPostDeviceModes`' driver data (as long as the driver says).
- A copy is at most 1 MB: `GpiQueryMetaFileBits` / `GpiSetMetaFileBits` past it are refused.
- The lengths are Warpine's reading of each call (unverified where the PM reference gives no length, as a `MATRIXLF` array's count of elements); a handler that read past its length would read the copy's page, not the program's memory.


## Addendum 2026-12-20: stage 5d, SOM and WARPINE (round twenty-six)

SOM's 143 calls with pointers and WARPINE's 35 took a WE program's memory below 4 GB or in the pool's window only:
`somRenew` placed no object in the reservation area (the two checks left in `tests/we_area_gaps.txt`), and a bus call's `any` could not lie there.

**Decision.**

- **SOM's kernel follows stand-ins** (`we_alias.rs`, stage 5b's table). The kernel keeps every address as a 32-bit word:
  its classes, instances, tokens and ids are keyed by them, and most are its own heap's.
  Widening them all to 64 bits would change the whole kernel for the one case of the program's own memory in the area.
  So the call boundary lowers a SOM call's pointer into the area to its stand-in (`we_exec::aliased`, `alias_lower`), and every access of the kernel to memory a program may have named goes through `Loader::som_at`, which gives the program's own address for a stand-in:
  `som_word` / `set_som_word` and their indexed forms, the strings (`som_bytes`), an instance's copy, `somRenew`, a `somVaBuf`'s header and arguments, and a System V `va_list`, whose overflow and save areas are kept as `GuestPtr`s.
  A word read from the program's memory that points into the area becomes a stand-in (`som_lower`); written back, or given to the program as a result or as an argument of a call into it, it is the address again (`we_raise`, which resolves stand-ins since stage 5b).
  A stand-in is no memory to `guest_read` and `guest_write`: an access that does not follow it fails as one to no memory, never reads another's.
- **A stand-in stands for 256 bytes; a longer object gets a run** (`Aliases::spanning`, `Loader::alias_span`).
  `somRenew` knows its object's length (the class's instance size) and takes a run of the table's steps for it, which is the address's stand-in from then on:
  an address the kernel counts from the object (a data token's, `somDataResolve`) is counted in it.
  Offsets the kernel itself adds to a program's pointer are added at the program's address (`som_off`), not to the word.
- **The bus calls follow stand-ins too** (`bus_api.rs`'s `bus_at`):
  an `any` points on to its value, a value to its strings and its sequences' buffers, so no copy of a known length holds one.
  `bus_put` walks the value with `GuestPtr`s; a result's value is in the kernel's heap, below 4 GB, as before.
- **WARPINE's other calls go through copies by their lengths** (`we_sized.rs`, as stage 5c's):
  strings, a `WRPPACKAGEINFO`, buffers by their length argument, a notification's list of actions, the asynchronous requests' and completions' arrays (a request's own buffer is an address in it, which the workers reach where it is, as before).
- **`somvalistGetTarget`'s result is raised as a pointer** (`RAISED_RESULTS`): an `unsigned long` by its type, a method call's object by its use. A window address came back lowered before.
- **`WrpBuiltinWindowProc` counts as whole**: its message parameters reach the built-in handlers where they point since stage 5b.

**Measures.** `REACH_COUNTS`: `Whole` 452 to 626, `Window` 211 to 37 (33 PM calls, WARPINE's 4). `tests/we_area_gaps.txt` holds no line:
every WE sample passes with its `OBJ_ANY` memory from the area first.
The three-place test makes 213 PM calls (184), WARPINE's 29 among them; SOM's are not made one by one (most act on the runtime's classes and objects, and an argument that is none ends the program):
`c_som_test` makes them with memory anywhere at both widths (47 checks, 41 before), and the SOM samples run with their memory from the area first.

**Left open.**

- WARPINE's 4:
  `WrpRegisterUnwindTables` / `WrpDeregisterUnwindTables` / `WrpQueryUnwindTables` (tables kept by their address and read when an exception passes; a program's unwind tables are in its image, below 4 GB) and `WrpQueryCallbackCaller` (its places are written after the call, when the callback's frames are walked).
- The 33 PM calls of stage 5c's and 5b's lists.
- A SOM call into the program whose arguments are not marked as raised gets a pointer into the area as its stand-in's value only if such a call exists:
  the kernel's own calls (initializers, `somDefaultInit`'s control block, method procedures of `somApply` through its stubs) raise what they pass, and a root method's thunk takes a stand-in back as it is.
  No sample found one; none was sought beyond them.
- An address counted in a 32-bit word past a stand-in's bytes names the next stand-in's memory (the program's own, never Warpine's):
  `somRenew`'s run prevents it for an object; a buffer the kernel indexes is indexed at the program's address.
  A program that adds to a pointer SOM gave it works on the real address.
- The table is never emptied (65536 steps a process):
  a program that names more than 65536 distinct addresses in the area to SOM and to containers together has further ones refused (logged once; a word read from its memory that points there is then no memory to the kernel, never its low half).
  An object for which no run is left (about 16 MB of long objects placed, or one object of 16 MB) keeps a stand-in of 256 bytes:
  `somDataResolve` still counts its place at the program's address. Memory renewed with a larger class leaves its earlier entry and steps unused.
- A value below 4 GB in the stand-ins' range (`0xF810_0000`..`0xF910_0000`) read as a SOM word is taken for a stand-in once one of that value exists (stage 5b's note).

**The round's review** (its own commit) closed:
`somPrintf`'s `%s` with a string in the area printed nothing;
a root method applied by `somDispatch` / `somApply` stored the low half of a pointer result (its whole 64-bit result now, a negative `long` too) and was refused an object in the pool's window (its pointers are raised on the way back through the boundary);
`somDispatchA`'s and a program's own `SOMError`'s results reached a WE caller unraised; `somvalistSetTarget` cut a target past 4 GB to its low half (`LOWERED_VALUES`); `somDataResolve` in an object without a run;
WARPINE's strings read by `guest_cstr` are whole or no memory (`Strz`), and its `ULONG` lengths are unsigned (`UCount`:
a count past 1 MB of copy is refused, where below 4 GB the handler would take it).

**Tests that are indirect.**
Several of WARPINE's three-place calls fail before they touch their buffers (no such package, no such handle), so their lengths are agreed on but not exercised; `somApply` / `somDispatch` with a result place, `somSetException`, the TypeCode calls and `somBuildClass`'s structures are not made with memory in the area by any sample.


## Addendum 2026-12-20: stage 6, the copying removed (round twenty-seven)

After stage 5d, 37 calls still took a pointer in the pool's window only, 7 took only some of their pointers anywhere, and the boundary still carried the copying of ADR-0210's stage 6 (`we_bounce_in`, `Bounced`, `KeptCopies`, `we_keep_copies`), which no call reached any more.

**Decision.**

- **A converted structure may lie anywhere** (`we_convert.rs`'s `we_struct_places`). A structure the boundary narrows into a 32-bit copy (`STRUCT_CALLS`:
  a `QMSG`, a `CLASSINFO`, a `PRFPROFILE`, a `PROGDETAILS` …) was itself lowered first, so one in the reservation area was refused.
  It is read where it is and written back there; its address travels beside the call, with no stand-in used up.
- **What a structure's pointers name is copied by `POINTEES`**:
  `PROGDETAILS`' strings and its environment (strings up to an empty one), `PRFPROFILE`'s two name buffers by their lengths, a `DEVOPENSTRUC`'s strings and its driver data by the length it holds itself (at most 64 KB), a `POLYGON`'s points by its count, `HELPINIT`'s strings.
  The copies are freed with the structure's; a buffer is written back.
  A pointee that cannot be read is no memory for the handler; more than 1 MB in all refuses the call.
- **A help table is kept as a stand-in** (`HELPINIT`'s `phtHelpTable`, `WinCreateHelpTable`): Warpine reads it when help is asked for, long after the call.
  `helpmgr.rs` follows the stand-in, reads the table's 12-byte entries where they are and lowers each subtable's pointer the same way.
- **A structure a handler reads at the program's width is its stand-in for the handler** (`WIDE`: the standard dialogs' `FILEDLG` / `FONTDLG`, `DRAGTRANSFER`):
  the dialogs' helpers follow it when they narrow, widen back and write the file list.
- **Registry handlers take a pointer whole where a copy would not do** (`we_sized.rs`'s `REGISTRY_WHOLE`, through `we_exec::pointer`):
  `WrpQueryCallbackCaller`'s two places, written after the call when the callback's frames are walked, and `PrfQueryDefinition`'s / `PrfQueryProgramTitles`' buffers, whose records hold their own addresses.
- **The last sized pointers** (`we_sized.rs`, where nothing is left unsized):
  the spooler's eight queries and enumerations (their handlers answer without touching the buffer:
  `Extent::Unused`), `DrgDrag` / `DrgLazyDrag`'s images (read before the drag begins), `DevPostDeviceModes`' driver data, and the unwind tables' three calls (the place of a table's address; the table itself is in the program's image).
- **The default file and font dialog procedures take message parameters as the built-in classes' procedure does** (`LOWERED_MPARAM_CALLS`).
- **The old copying is removed**:
  `we_bounce_in`, `Bounced`, `KeptCopies`, `we_keep_copies`, and the run loop's settling of kept copies by the thread's stack pointer.
  A test holds that every string of a PMWIN or PMGPI row is taken where it is or has a length in `we_sized.rs`.
- **The generated marks stay, as facts and not as copy lengths.** The plan removed `gen_api`'s `strings`, `buffers`, `fixed` and `arrays`.
  `arrays` went in stage 3b.
  The other three are what a prototype says of each pointer (a string only read, a buffer named with its length, data of a size its type gives):
  the three-place test writes its data by them (`we_places.rs`), the subsystem calls' copies are as long as `fixed` says (`we_sub.rs`), and tests check the tables against them.
  The boundary copies by none of them; removing them would mean writing the same facts by hand in three places.
- **`Reach` is `Values`, `Whole` or `Partly`.** `Copied` and `Window` are gone. The five rows of `Partly` are named with their reasons in `we_exec::PARTLY`, which the count test compares, so a sixth is a decision.
- **`we_exec.rs` is split in three.** It keeps the call boundary.
  A thread's set-up (descriptors, IDT, TSS, the 64-bit TIB and PIB, exception frames) is `we_thread.rs`; the loader's side of the structure conversion is `we_convert.rs`.
  The plan named `we_structs.rs` for the conversions; that file must need no loader, as its fuzz target includes it, so the loader's side got a module of its own.

**`OBJ_ANY` stays in the pool.** *(Since round thirty-eight `OBJ_ANY` goes on in the area when the pool has no room:
this ADR's addendum of 2026-12-22, `OBJ_ANY` falls over to the area.)* The plan left this to an addendum:
whether `OBJ_ANY` may fall over to the reservation area once the pool is full, now that nearly every call takes memory there.
It may not, and `WRP_OBJ_AREA` stays the way to ask (Warpine's own choice, unverified):

- five calls still take only some pointers there (below);
- a pointer that goes through a copy is bounded at 1 MB a call, which memory in the pool is not;
- the stand-in table holds 65536 steps a process and is never emptied;
- a call through copies costs an allocation and two copies that the same call from the pool does not.

So a program that never asks for the area never meets these limits, and one that asks has been told of them. `WARPINE_HIGH_MEMORY=area` stays for the tests.

**Measures.** `REACH_COUNTS`: `Values` 327, `Whole` 666 (626), `Partly` 5 (7), `Window` 0 (37), `Copied` 0 (1).
The three-place test makes 196 DOSCALLS calls and 226 PM calls (213).
`we_pm_test` has 77 checks (68), nine of them with structures, and what they name, past 4 GB. `tests/we_area_gaps.txt` holds no line.

**Left open: the five rows of `Partly`.**

- `WinCreateWindow`: its control data and presentation parameters. The control data's length is each class's own, and a program's class gets the pointer back in `WM_CREATE`; the presentation parameters are kept by the window.
- `WinFileDlg` / `WinFontDlg`:
  the structure may lie anywhere, the strings it names (a title, a button's text, the list of types, the family name's buffer) only below 4 GB or in the window.
  They are read while the dialog runs, so a copy must live as long as the dialog.
- `DrgSendTransferMsg`:
  its message parameters are 32-bit values by the call's prototype (`MPARAM` there carries a `DRAGTRANSFER`'s address, which the handler takes as a stand-in already), so whether the row is partly or a decided limit is open.
- `WinSetFileIcon`: its `ICONINFO` holds pointers and no table converts it, so it passes only as NULL, wherever it lies (the one row that was `Copied`, for its file name).

**Also open.**

- The stand-in table is never emptied (stage 5d's note); stage 6 adds help tables and their subtables to what uses it.
- A structure's pointees are copied before the handler runs and written back after it:
  a handler that kept such a pointer past the call would keep the copy's address. None of `POINTEES`' does (the help table, which is kept, is a stand-in instead).
- The 1 MB bound applies to a structure's pointees in all, as to a call's sized pointers.
- `POINTEES`' lengths are Warpine's reading of each structure (unverified where the PM reference gives none: a `DEVOPENSTRUC`'s driver data by its own first field, an environment up to its empty string).

**Tests that are indirect.**
The spooler's queries and `DevPostDeviceModes` are in the three-place test, but their handlers do not touch the buffers, so only the lengths are agreed on.
`DrgDrag`'s images in the area are covered by the sized table's unit test, not by a drag in a sample.
A program-list buffer in the area is checked by the image's unit test (`program_list_images_are_at_the_programs_width`) and by the handler's own refusal, as the program list is empty.
`WinFreeFileDlgList` and `DrgFreeDragtransfer` with an address in the area are checked to answer as the handler does, not with memory Warpine gave (which is never there).

### What the review of round twenty-seven found

- **A pointee's length was read before it was bounded.**
  A count from the program's memory (a `PRFPROFILE`'s `cch`, a `POLYGON`'s count) sized a read of committed area memory before the 1 MB bound was applied:
  gigabytes of host memory for one refused call. The bound comes first now.
- **The structure was read twice**, once for its pointees and once to narrow it, so another thread could raise a count past its copy between the reads. It is read once, and both come from those bytes.
- **Two fields naming one address shared the first one's copy**, too short for a longer second use. An address gets one copy as long as its longest use, written back if any use writes it.
- **A buffer the call writes was not checked writable before the call**, and a failed write back was silent: the call succeeded with nothing delivered.
  A buffer that cannot be written is no memory for the handler, which fails it as a 32-bit caller's.
- **`WinSetFileIcon` was counted `Whole`** though its `ICONINFO` passes only as NULL: `reach` left out NULL-only pointers that no table converts. It is the fifth row of `Partly`.
- **Stand-ins were spent on structures only Warpine gives** (`DrgFreeDragtransfer`, `DrgPostTransferMsg`, `DrgSendTransferMsg`, `WinFreeFileDlgList`):
  an address in the area is no memory to them, with no stand-in used.
  A help table still takes one for each distinct subtable pointer (at most 16,000 a table), part of the open item on the table above.
- **`DrgLazyDrag`'s images** were copied though its handler never reads them (`Extent::Unused` now), so unreadable ones no longer refuse a call a 32-bit caller's succeeds with.

Checked and found sound:
every refusal frees its copies; the program keeps its own pointers after the way back; the whole message parameters' state is restored on every path; the split of `we_exec.rs` moved code without changing it; no test was lost.


## Addendum 2026-12-20: what stage 6 left (round twenty-nine)

Stage 6 left five calls taking only some of their pointers in the reservation area, a stand-in table that was never emptied, and SOM calls no sample made with memory there.

**Decision.**

- **Stand-ins are released with the memory they name** (`we_alias.rs`'s `Aliases::release`, called by `DosFreeMem` of an object in the area, before the block can be given out again).
  The plan named the keepers to follow (a window destroyed, a record removed, a help instance or a SOM object freed). One rule replaces them:
  a stand-in lives as long as the memory, as a pointer does. A word still holding a released stand-in names no memory.
  A released step is given out again only once no step is left that was never used, so a stale word resolves to nothing for as long as the table allows; after that it may name other memory of the program's own, as a dangling pointer does (Warpine's own choice, unverified).
  An address's earlier, shorter stand-ins (what `somRenew` with a larger class left) go with the memory too.
  A run that began before the freed memory keeps all its steps.
- **`WinSetFileIcon`'s `ICONINFO` is converted** (`we_structs.rs`'s `ICONINFO`, 36 bytes at 64 bits and 28 at 32; `STRUCT_CALLS`; `POINTEES`: the icon file's name as a string, the icon's bytes by `cbIconData`).
- **The standard dialogs follow stand-ins for what their structure names.** Stage 6 expected a copy that lives as long as the dialog.
  The strings are read when the dialog opens, and only the font's family name is written, when it ends.
  So the 32-bit copy of a `FILEDLG` / `FONTDLG` holds a stand-in for a pointer into the area (`we_narrow_copy` lowers with `alias_lower`), and the dialogs' readers follow it:
  `std_string`, `read_psz_array` (a list's entries at the program's width), `std_write_string`.
- **`WinCreateWindow` takes its control data and presentation parameters at the program's width** (`we_pm.rs`'s mask, arguments 11 and 12).
  The presentation parameters are read where they are, by their own `cb`.
  A built-in class reads its control data there (a menu's template, `SBCDATA`, a slider's or value set's data, `BTNCDATA`).
  A program's class gets both pointers back whole in `WM_CREATE`, in `mp1` and in its `CREATESTRUCT` (`CreateStruct`'s `ctl_data_wide` / `pres_params_wide`, as its text and class name).
  No stand-in is used.
- **`DrgSendTransferMsg`'s message parameters are values, by decision** (`we_exec::VALUE_MPARAM_CALLS`).
  `mp1` is a `DRAGTRANSFER`, which only `DrgAllocDragtransfer` makes and Warpine places below 4 GB; `mp2` is the operation's flags.
  A value past 32 bits fails the call. The row counts as whole.

**Measures.** `REACH_COUNTS`: `Values` 327, `Whole` 671 (666), `Partly` 0 (5): every call a WE program can make takes its memory wherever the program has it.
`PARTLY` holds no row; a call that joins it is a regression or a new call to convert.
`we_pm_test` has 84 checks (77), `c_som_test` 57 (49), `som_idl_test` 73 (71).

**The SOM calls round twenty-six left to indirect tests** are made with memory anywhere (a WE program's in the area):
`somSetException` / `somExceptionFree` with an `Environment` and a name there; `somDispatch` and `somApply`, of a root method and through an apply stub `somidl` wrote, with the result's place, the method data and the `va_list` there; `TypeCodeNew` and `TypeCode_parameter` with names and an `Environment` there; `somBuildClass` from static class information held there entirely.
All passed without a change to the kernel.

**`OBJ_ANY` still stays in the pool** (the user's decision of 2026-12-19, and stage 6's addendum). *(No longer since round thirty-eight, addendum of 2026-12-22.)* What is left of the reasons:

- a pointer that goes through a copy is bounded at 1 MB a call;
- the stand-in table holds 65536 steps, released only when a whole object of the area is freed: a program that names more than 65536 distinct addresses inside objects it keeps (pieces of one long-lived heap) has further ones refused;
- some built-in controls' structures in messages are read below 4 GB or in the window only (the MLE's import and export buffer, the notebook's `BOOKTEXT` and page information, the spin button's array);
- a call through copies costs an allocation and two copies.

**Left open.**

- The three limits above.
- A control's data for the built-in classes that read none at creation today (an entry field's `ENTRYFDATA`, a frame's `FRAMECDATA`, an MLE's) is not read at either width; when one is, it takes a `GuestPtr` as the others.
- A kept word of a program's class (a window word it set with a stand-in's value) is the program's own business: Warpine keeps only what a call gave it.

**Tests that are indirect.**
A table that fills and is reused is tested on `Aliases` itself and through `ext_free_mem` in a unit test, not by a sample that names 65536 addresses.
`WinSetFileIcon`'s icon bytes in the area are covered by the unit test (`win_set_file_icon_takes_a_we_programs_iconinfo_anywhere`); the sample makes `ICON_CLEAR` and a file name there.
A menu's template, a slider's and a picture button's control data in the area are read by the same accessor as the scroll bar's, which the sample checks.

### What the review of round twenty-nine found

No defect that reaches the host. Fixed in the review's commit:

- **`WinSetFileIcon` refused garbage a 32-bit program's call ignores.**
  Both pointers of an `ICONINFO` were converted whatever `fFormat` said, so an uninitialized `pIconData` with `ICON_FILE` (or a huge `cbIconData`) refused the call.
  A pointee is copied only for the format that uses it, and a pointer that is no address of the program's is no memory to the handler.
- **A dialog procedure in the area became a stand-in**, which the dialog then called: the program ended by a fault where the call used to fail. `pfnDlgProc` and `papszFQFilename` in the area refuse the copy again, with no stand-in made.
- **A run across the end of its block left its later steps behind** when the block was freed, and a replaced run could be released in part. Each step now knows where its run began, and a run is released whole when that address is freed.
- **The "used up" log** was written when a run did not fit though single steps still did, and then never again.
- **A sample check passed without the feature**: an icon file's name that was never read also gave "not found". It now also names a file that exists and is no icon, which answers differently.

Left as it is:

- **SOM's tables may hold a stale stand-in** when a program frees an area block holding an object without `somFree`.
  Once the table's steps are reused, another address may get that word, and `somIsObj` answers TRUE for it.
  Method resolution stays safe (the method table's word must be one of the kernel's). A 32-bit program's stale entry can only match the same address.
- **A stand-in for an address in no allocated block** (the area's range is all `alias_lower` checks) is released only when a later block there is freed.
- `value_message_parameters_are_held_to_32_bits` tests the narrowing function with the row's mask, not the registry route's use of it.

## Addendum 2026-12-20: three memory calls more (round thirty-three)

`WrpAllocMem`, `WrpSetMem` and `WrpQueryMem` (ADR-0210's addendum of this date) are new rows of `WE_CALLS`, taken whole on the Memory route.

**Measures.** `REACH_COUNTS`: `Values` 327, `Whole` 674 (671). The three-place test makes 425 calls (422).

## Addendum 2026-12-20: structures in messages, where the program has them (round thirty-four)

Stage 5b gave a built-in handler a message's pointer whole (`with_builtin_mparams`, `message_pointer`), and a handler that did not take it failed the pointer as no memory.
A survey of every built-in handler found 30 places that still did, and two structures read at the 32-bit layout.

**Read at the program's width now.** A notebook's `BOOKPAGEINFO` (76 bytes in a 32-bit program, 104 in a WE program:
pointer words 5, 8, 9, 11, 15, 17 and 18) and its `NOTEBOOKBUTTON`s; a spin button's array (pointers of 8 bytes); the MLE's `MLE_SEARCHDATA` and the transfer buffer's address, which `MLM_QUERYIMPORTEXPORT` gives back whole.
`GuestPtr`'s `ptr_at` reads a pointer member to follow at once, without a stand-in (a string read for the call's length takes no step of the table); `ptr_word_at` reads one Warpine keeps, as its word:
the address below 4 GB, or a stand-in (a page's dialog template and creation parameters).

**Followed to the reservation area now.**
The container's structures and arrays (its helpers `read_gptr`, `read_cnr_words` and `read_ptr_array` resolve a stand-in before they read), `GRIDINFO` and its squares, a record's `TREEITEMDESC`;
the circular slider's SHORTs and `CSBITMAPDATA`; `SLM_QUERYSCALETEXT`'s and `SPBM_QUERYVALUE`'s buffers; `WinDefWindowProc`'s `WM_QUERYWINDOWPARAMS` and `WM_QUERYTRACKINFO`;
a notebook page's dialog template, whose items of the program's classes get their `CREATESTRUCT` pointers whole.

**Steps for built-in windows.**
A call step for a built-in window carried two 32-bit words, so a sent broadcast and a posted message Warpine dispatches itself gave an area pointer as no memory.
`CallStep::BuiltinWhole` carries the parameters whole and runs the handling under `with_builtin_mparams`, as `WinSendMsg` does; it is made only when a parameter is such a pointer (`far_mparams`), so every other step is as before.
A posted broadcast keeps the pointer whole in the queue, as `WinPostMsg` does.

**Found already right.**
Control data at `WinCreateWindow` (every class reads it through a `GuestPtr`), and the structures Warpine builds for a program's procedure (`CREATESTRUCT`, `WNDPARAMS`, `QMSG`, `DDEINIT`, the container's and the value set's notification and drag structures):
each is a row of `we_calls_in.rs` at the program's width.

**Left open.**
- A message parameter that is a value by the API (`LM_SETITEMHANDLE`'s handle, `BKM_SETPAGEDATA`'s word, a `MENUITEM`'s `hItem`) stays 32 bits: round thirty-five's decision.
- Messages with pointers that are not implemented (`HM_CREATE_HELP_TABLE` and its like, `LM_INSERTMULTITEMS`) take their width when they are built.
- A drag's `DRAGINFO` and DDE's blocks are memory of the session's arena, below 4 GB by construction: not converted, as nothing can place them elsewhere.

**Tests.**
Unit tests place each structure below 4 GB and in the area (`pm_notebook`, `pm_mle`, `pm_spin`, `pm_container`, `pm_circslider`, `pm_slider`, `pm_track`, `pm_window`, `pm_message`).
`samples/we_pm_test` (94 checks) and `we_cnr_test` (27) make the messages with all their memory in the area; `rust_pm_more` sets and asks a `BOOKPAGEINFO` at both widths.
Unit tests only:
the default `WM_QUERYTRACKINFO`, and a page's dialog template in the area, whose test has built-in items alone (the `CREATESTRUCT` pointers of an item of the program's class there are not tested).
A posted message with such a pointer that Warpine dispatches itself is checked up to its step; the step's run is checked by `we_pm_test`'s broadcast.

**Measures.** `REACH_COUNTS` is unchanged (messages are not calls): `Values` 327, `Whole` 674.

## Addendum 2026-12-21: values a control keeps for the program (round thirty-five)

Round thirty-four left a message parameter that is a value by the API at 32 bits. ADR-0214 decides it:
such a value is pointer-sized in a WE program, and it is never a pointer to this ADR's mechanisms, so it is not lowered, not followed, not given a stand-in and not bounded by a copy.

- **What:** a list box item's handle, a menu item's, a notebook page's data; and a thread's parameter (`PFNTHREAD` takes a `ULONG_PTR`).
- **How:**
  `with_builtin_message` asks `value_mparams` which parameter the window's class keeps as a value; the handler takes it with `message_value` and returns one with `note_whole_result`.
  The built-in classes' procedure (`WrpBuiltinWindowProc`) does the same for a control the program subclassed.
- **Measures:** `REACH_COUNTS` is unchanged (`Values` 327, `Whole` 674); `tests/we_area_gaps.txt` stays empty.

**Left open.**
- `WinBroadcastMsg` does not carry such a value whole *(closed: round forty)*.
- `FILEDLG.ulUser`, `FONTDLG.ulUser` and `WrpNotify`'s `ulUser` stay 32 bits (`doc/TODOs.md`).
- An owner-drawn menu item's `OWNERITEM` in a WE program, a posted handle message and a combination box passing a handle on to its list are checked by unit tests or not at all, by no sample (round thirty-seven's scripted sample).

## Addendum 2026-12-22: stand-ins released by their keeper, metafile bits where they lie (round thirty-six)

Round twenty-nine released a stand-in only when the area memory it names was freed.
A program that keeps one long-lived object and names ever new addresses in it (a heap's pieces as titles of containers that come and go) used up the table's 65536 steps, and further ones were refused.

**Decision (Warpine's own, unverified).**
Each run of the table notes its keepers (`we_alias::Keeper`), the one current on its thread when the run is made or found again (`with_keeper`), and a run whose last keeper goes is released as freed memory's are:

- **A window.** A message to a built-in window (`with_builtin_message`) makes the window the keeper of what its handling keeps:
  a container's title, a notebook page's pointers, the MLE's transfer buffer.
  A container message's own parameters are stand-ins for the message's length only (a `Keeper::Call` of its own), the container's when its handling goes on in a call chain (a sort's `pStorage`):
  a structure only read or written while the message is handled keeps nothing (the round's review).
  A help instance keeps its help tables (`WinCreateHelpTable`'s, and the entries read when help is asked for); the built-in classes' window procedure (`WrpBuiltinWindowProc`, the standard dialogs' default procedures) keeps in its window, its first argument (`we_exec::CALL_KEEPERS`).
  A destroyed window (`WindowManager::destroyed`, drained by `free_pending_guest_blocks` and `WinDestroyHelpInstance`) releases the runs only it and its children kept.
- **A call that creates its keeper.**
  `WinCreateHelpInstance` runs with a keeper of its own (`Keeper::Call`), handed to the instance it returns (`with_created_keeper`); a call that created none keeps none, a result that does not tell (a call chain) keeps them until their memory is freed.
- **A SOM object.** `somFree` releases the runs for the object's address (`release_object`): its stand-in, the run `somRenew` made for its size. Stand-ins of addresses further into it stay, as its memory may be the program's still.
- **No keeper known** (`Keeper::Memory`):
  SOM's and the bus calls' arguments, the standard dialogs' structures (`WinFileDlg`, `WinFontDlg`, whose dialog may outlive the call's handler as a call chain), a control's data at `WinCreateWindow`.
  These stay until their memory is freed, as before.
- **Not kept at all.**
  A container's record and field texts, a record's `TREEITEMDESC` and the edited text's place are followed where they are when read (`read_gptr_now`, `cnr_text_in`):
  no stand-in is made for a pointer only followed.
  A list box keeps no pointer (its items' texts are copies; its handles are values, round thirty-five), so a list item has no stand-in to release.

**The copy's 1 MB.** The calls that took a large buffer through a copy were surveyed:
a bitmap's bits already go whole (stage 5c); profile data is bounded at 64 KB by the profile itself (`MAX_PROFILE_VALUE`); the clipboard passes handles, not buffers; `SplQmWrite` is a stub.
What was left are a metafile's bits:
`GpiQueryMetaFileBits` and `GpiSetMetaFileBits` take their buffer where the program has it (`we_sized::WHOLE`), up to a metafile's stored length.
The 1 MB bound stays for the copies of small structures and strings (`THROUGH_LOW_MAX`), and for `send` / `recv` / `DosRead` / `DosWrite`'s chunks, which move a short count (ADR-0210 addendum).

**Measures.** `REACH_COUNTS` is unchanged (the two metafile calls were whole through copies and are whole now): `Values` 327, `Whole` 674. `tests/we_area_gaps.txt` stays empty.

**Tests.** `we_alias.rs`'s unit tests:
a run goes with its last keeper; more stand-ins than the table has inside one object, made by keepers that come and go; a table full of kept ones refuses the next and gives one again when a keeper goes; a call's keeper handed to what it created; a freed object's runs; the thread's keeper restored when its work unwinds; a created window's stand-ins released when it is destroyed.
`pm_container`'s `a_containers_stand_ins_go_with_it` (a record's text drawn with no stand-in; a title released with its container, four containers in a row), `pm_metafile`'s `metafile_bits_longer_than_a_copy_lie_in_the_area` (1.5 MB set and read back in the area).
`samples/we_cnr_test` (28 checks) sets 70000 titles in one area object on 70 containers made and destroyed in turn: without the release the 65537th is refused.

**Left open.**
- A container keeps a title it replaced (`CM_SETCNRINFO` again) until it is destroyed: the same word may be held elsewhere, so it is not dropped on its own.
- `WinCreateWindow`'s control data could be kept by the window it creates (`CallKeeper::Created`), as `WinCreateHelpInstance`'s is; it is a PMWIN call of `we_pm.rs`, not a registry call, and is left for now (it keeps longer, never shorter).
- A window destroyed outside `WinDestroyWindow` (a modal dialog's end, a notebook's buttons made again, a stale pull-down) releases its stand-ins at the next `WinDestroyWindow` or the thread's end; a handle given again is taken off the list (`create_window`).
- Stand-ins with no keeper known (above) still live until their memory is freed:
  a program that passes SOM or the bus ever new addresses inside one object it keeps can use up the table.
  Each SOM table that keeps a word would need its keeper surveyed.
- A word a window keeps for another window (an owner, a drag's target) is released with the window the message went to; none such was found, but no test would see one.
- A freed SOM object's release and a help instance's are checked by unit tests only, by no sample.

## Addendum 2026-12-22: the proof that was indirect (round thirty-seven)

Round thirty's table of the calls into a program (`loader/we_calls_in.rs`) had 19 kinds whose check was another row's, and the TODOs named calls no sample made with memory in the area.

- **Calls that need the user's input.** `samples/we_input_test` (32 checks, GCC and clang, a GUI script):
  a container's and a value set's drag notifications, `CN_ENTER`, `CN_CONTEXTMENU`, menus' `WM_INITMENU` / `WM_MENUEND` and an owner-drawn item with its `OWNERITEM.hItem`, `WM_QUERYTRACKINFO`, `WM_CONTROLPOINTER`.
  The container and the value set are subclassed.
  A drag's images, a menu's template and a slider's, value set's and picture button's control data lie in the area.
- **Item handles** posted to a list box, and set through a combination box: `we_pm_controls` (26 checks).
- **SOM's.** `c_som_test` (66 checks, both widths) replaces the kernel's routines and overrides a class's `somDumpSelfInt` and a class manager's `somLocateClassFile`.
- **The table:** 75 kinds with a check of their own, nine by another row's (the same code, the same layout), ten refused, four not reached.
- **The spooler's queries** needed nothing: `samples/we_places` makes all eight at the three places since round twenty-five.
- **The page map** is a module without guest memory or page tables (`loader/page_map.rs`), and the fuzz target `page_map` holds it to a model (ADR-0112 addendum of this date).

**What the proof found** (each fixed with its test):
a subclassed container or value set took no drops; `SOMLoadModule`'s handle had room for 4 of its 8 bytes in a WE program; a string its `somLocateClassFile` or `SOMClassInitFuncName` returned from the area was read at its low half;
`WrpAllocMem` refused a 32-bit program's address place beside the size's; a run of reserved pages ended where decommitted ones began; `warpine_os2::memory::alloc` cut 5 GB to 1 GB.

**Measures.** `REACH_COUNTS` is unchanged: `Values` 327, `Whole` 674. `tests/we_area_gaps.txt` stays empty.

**Left open.**
- A subclass handing on a drag from another program, or a lazy one, is checked by unit tests only; so is a 32-bit subclassed container (`we_input_test` is a WE program, the code is the same).
- A drag's polygon image names its points in `DRAGIMAGE.hImage`, an `LHANDLE` (32 bits): they must lie below 4 GB (`doc/TODOs.md`).
- `SOMMalloc`, `SOMCalloc` and `SOMRealloc` of 1 GB and more return 0 in a WE program without raising `SOMError`: the call boundary refuses a size that reads as an address of the pool (`we_args.rs`).
- The module handle a program's `SOMLoadModule` gives is checked with the class loaded and deleted by name; a wide handle with the kernel's own `SOMDeleteModule` answers `ERROR_INVALID_HANDLE`, which no sample does.

## Addendum 2026-12-22: `OBJ_ANY` falls over to the area (round thirty-eight)

**The user's decision (2026-12-22).** On 2026-12-19 `OBJ_ANY` was kept in the pool "until every call takes pointers in the reservation area".
Every call of the generated table has since round twenty-nine (three pointers outside it had not:
the review, below), so `DosAllocMem(OBJ_ANY)` gives a block from the reservation area when the pool has no room for it.
This supersedes the first point of *area memory is asked for* and stage 6's *`OBJ_ANY` stays in the pool*, and returns to ADR-0203's decision 5.

**Of stage 6's four reasons against it:**

- the five calls that took only some pointers in the area: gone (round twenty-nine);
- a stand-in table never emptied: emptied with the memory (round twenty-nine) and with what keeps the pointer (round thirty-six).
  Left are SOM's and the bus calls' arguments and the standard dialogs' structures, whose stand-ins live until their memory is freed:
  65536 different addresses at a time;
- a copy bounded at 1 MB a call: small structures and strings only, the large buffers go whole (round thirty-six);
- a copy's cost: still there, for the calls that copy.

A program that filled the pool had no memory at all before; now it has memory with these limits.

**The rule.**

- **The pool first.** The area is asked only when the pool has no room for the block: it is full, too fragmented, or smaller than the block. A program that stays within the pool sees no change.
- **`WrpAllocMem` alike**, so `OBJ_ANY` with 4 GB or more is given in the area; a block that must lie below 4 GB (no flag) is still `ERROR_NOT_ENOUGH_MEMORY` at that size.
- **`OBJ_TILE` keeps a block out of the area**, as it does with `WRP_OBJ_AREA`: with `OBJ_ANY` it is the pool or nothing. (With `WARPINE_HIGH_MEMORY=area` such a block went to the area; it goes to the pool.)
- **`ERROR_NOT_ENOUGH_MEMORY`** when neither has room: the area's address space, or its frames for a commit.
- **`WRP_OBJ_AREA`** is unchanged: the area and nowhere else.
- **A process without the area** (`WARPINE_HIGH_MEMORY=pool`, or a host that refuses it) has the pool alone, as before; `WARPINE_HIGH_MEMORY=area` stays the test mode, the area first.

**Warpine's choices (unverified):** the order, and that a tiled block is not given there.

**Consequences.**
Where an `OBJ_ANY` block lies depends on how full the pool is; what the calls answer does not, which `we_places` and the WE samples run with the area first hold (`tests/we_area_gaps.txt` is empty); an exception's registration record is the exception, refused off the stack wherever it lies, as the API asks.
A program can commit the pool's 2.75 GB and the area's 3 GB without naming the area; the session's cgroup (8 GB, ADR-0116) bounds it as before.

**Measures.** `we_hello high` has 69 checks:
with 2.25 GB of the pool taken, 1 GB more lies at 512 GB and up, its last page committed, written and taken by `DosQueryPathInfo`, and freed; the same block tiled fails; what fits is still the pool's.
With the pool alone (20 checks) it fails. `we_big_test` (32 checks) is given 4 GB with `OBJ_ANY`. Unit tests:
`obj_any_goes_on_in_the_area_when_the_pool_is_full`, and `WrpAllocMem`'s with and without an area.

**Left open.** Nothing tells a program that its `OBJ_ANY` memory went on in the area but the address.
No sample fills the stand-in table with SOM or bus arguments; the limit is stated, not lifted (`doc/TODOs.md`).
The area's 3 GB of frames are round thirty-nine's *(built: ADR-0210 addendum 2026-12-22)*.

### What the review of round thirty-eight found

`REACH_COUNTS` and `we_places` cover the generated table's calls. A call the boundary serves itself, and a pointer inside a buffer, are in neither, and three such pointers were still lowered to 32 bits, so refused in the area:

- `DosCreateThread`'s place for the thread's number and `DosGetInfoBlocks`' two places are written where the program has them, checked before the thread starts or anything is written (`we_hello high`);
- the `GEA2LIST` that `DosFindFirst` / `DosFindNext` read at `FIL_QUERYEASFROMLIST` and `FIL_QUERYEASFROMLISTL` is read where it lies (`we_struct_test`).

The other direct uses of `we_lower` were read for the same fault:
they fall back to the whole pointer, take the area first, or are the exception records on a stack.
`OBJ_ANY` with flags that ask for no access answers `ERROR_INVALID_PARAMETER` at every size, tiled too.

No test finds the next such pointer by itself: a new call served outside the table, or a pointer inside a buffer, needs its own check with the area's memory.

## Addendum 2026-12-22: the stages done, and the contract read against the code (round forty)

The stages of this record are done, and so is the plan that followed them (rounds sixteen to forty).
A WE program's call answers alike wherever its memory lies, with the exceptions the reference manual's *Where a call's memory may lie* names.
The addenda above are the history: a "left open" there holds only if `doc/TODOs.md`'s WE section or that chapter still names it.

The round read the chapter *The WE Platform* against the code and corrected what was no longer so:

- `OWNERITEM` and `MENUITEM` were said to be laid out alike at both widths, which ended with ADR-0214;
- a drag's conversation between a WE and a 32-bit program was said not to be converted (`drag_transfers_cross_between_the_widths` holds that it is);
- an object of 4 GB or more was listed as not there, and area memory as never given without asking.

And it wrote down what only these addenda said: what is stricter in the area than below 4 GB (bounded copies, one place for two answers, a buffer's whole stated size, stand-ins, no shared memory).

**What its review found.** A reader held the whole chapter to the code. Older mistakes in it are corrected:
the 1 MB bound is a buffer's (the calls' converted structures share one), not a call's, as the addenda of rounds thirty-six and thirty-eight have it too; a window pointer takes no stand-in; an exception's registration record in the area is refused.
Two faults were in the code, and are fixed there:

- `WinBroadcastMsg` gave a built-in window a kept value (ADR-0214) as the words its other messages take, so a list box answered a pointer into the pool's window with the pool's own address.
  It arrives whole now, sent or posted, which closes round thirty-five's gap.
- A PM or registry call with no memory for its copies answered as for a bad argument. It answers `ERROR_NOT_ENOUGH_MEMORY`, or 0 with `PMERR_INSUFFICIENT_MEMORY`.

## Addendum 2026-12-22: wrong answers at the edges (round forty-one)

- **A SOM size is a value.** `gen_api` took `size_t`, a type of a pointer's width, for a pointer.
  So `SOMMalloc`, `SOMCalloc` and `SOMRealloc` of 1 GB and more were refused at the call boundary, NULL without the `SOMError` the *SOM Programming Reference* names.
  `somAllocate`'s size, a `long`, lost its upper half instead: 4 GB and 48 bytes gave a block of 48.
  `we_exec.rs`'s `SATURATED_VALUES` names the arguments whose value past 32 bits becomes the largest one, never its low half:
  no heap has that size, so the call fails as for any other it has no room for. A program's own `SOMMalloc` is not asked for less than `somAllocate` was.
- **A module handle past 32 bits** given to the kernel's own `SOMDeleteModule` is `ERROR_INVALID_HANDLE` when it is called directly too (it was `ERROR_INVALID_PARAMETER`).
  This is the answer, not a limit: the kernel never gave such a handle, and a program that replaces `SOMLoadModule` replaces both routines.
- **An exception's registration record may lie in the reservation area.** This supersedes round twenty's choice.
  The API asks for a record on the stack, but Warpine never held a program to that below 4 GB or in the window, at either width, so only the area refused one.
- **`doc/unverified.md`**: entries that still described the first WE stages (parameters and `MPARAM`s of 32 bits, no exception handlers, memory past 4 GB for six calls) say what is so now.

**Measures.** `REACH_COUNTS`: `Values` 330 (327), `Whole` 671 (674), as `SOMMalloc`, `SOMCalloc` and `SOMDeleteModule` have no pointer. `c_som_test` has 76 checks (66), `we_xcpt_test` 28 (22), `cxx_test` 50 as a WE program (47).

**Warpine's choices (unverified):** `SOMERROR_OutOfMemory` for a size past 32 bits; a record off the stack taken; which of them a C++ exception unwinds.

### What the review of round forty-one found

- **`DosGetInfoBlocks` forgot the thread's exception handlers.**
  It writes the 64-bit TIB afresh, and wrote NULL over `tib_pexchain` with it, since before WE had handlers.
  A program that asked for its TIB after `DosSetExceptionHandler`, or called the SDK's `tmpnam` or a DLL's first `getenv`, ended at its next exception as if it had no handler.
  The head is written when a thread starts, and by the program's calls from then.
- **The C++ unwinder took every record for one on the stack** (`sdk/libcxx/unwind.c`, both widths):
  its walk ended at the first one above it, so the records of the frames being left stayed in the chain behind it.
  One below the stack was always taken for a frame's that is left. The walk goes by the stack's bounds in the TIB now.
  A record off the stack does not say whose it is: it leaves with an older one of a frame that is left, and stays when there is none.
- **More SOM values cut to their low half:** `somInitClass`'s data size (4 GB and 48 bytes made a class of 48), an index, an offset, a token, a version.
  They are in `SATURATED_VALUES`, which `somDispatch` and `somApply` keep to as well, reading them from the caller's `va_list`.
- **A handler that lets go of its own record** no longer ends the chain there: the record before it is read as the handler is called, as on the 32-bit path.

## Addendum 2026-12-22: large buffers where they lie (round forty-two)

A copy below 4 GB is bounded at 1 MB, so a call given more data in the reservation area failed, and its author had to know which calls copy.
Data is taken at any length now, where it lies or a piece at a time, and room for an answer does not count against the bound.

- **Named pipes** (`npipe_api.rs`): `DosRead`, `DosPeekNPipe`, `DosTransactNPipe` and `DosCallNPipe` receive into the program's buffer.
  The survey found faults here, not only a limit.
  A message longer than the buffer lost its first part with `ERROR_MORE_DATA`; `DosWrite`'s pieces of 1 MB sent a long message as several; and a write to a pipe or a device interrupted between two pieces was made again whole, sending the first ones twice.
  A message goes in one piece now, and an interrupted write ends short with the count of what went (`interrupt::keep_result`).
- **`DosListIO` and `DosListIOL`** have one handler for both widths, which reads each entry where it lies and hands its buffer to `DosRead` or `DosWrite`.
  Two reads into one buffer are made one after the other, as below 4 GB; this supersedes round twenty's refusal.
  `DosPutMessage` and `DosMapCase` take their buffers as they are too.
- **A profile's data** is read and written in the program's buffer, and `PrfQueryProfileString` answers there (`REGISTRY_WHOLE`); the strings a profile call only reads stay copies of at most 64 KB.
- **Rooms for answers** in the area are told to the handler as no more than a copy holds (`we_native.rs`'s `room`, `we_sized.rs`'s `Extent::Room`), so any stated size is taken.
  This is for calls whose answer is never longer, a name, a structure, a list the call says is cut short; a search gives what fits and goes on with its next call.
- **`SplQmWrite`** never reads its data, no spooler handle being valid: it takes no copy.

**Left as copies:** arrays given with a count, PMGPI's mostly, and data a call reads as one piece (`DosInsertMessage`'s text, extended attributes). Most have a limit of their own below 1 MB.

**Checked by** `we_big_test buffers` (20 checks, GCC and clang), unit tests of the pipes, the lists, the rooms and an interrupted write.

### What the review of round forty-two found

- **A stream's write held all of its data on the host.**
  The round's first form gave a pipe, a device or the console the whole buffer at once, up to 4 GB of host memory for as long as the reader kept it waiting.
  It goes by the megabyte again, and an interruption between two pieces ends it short.
  The console's text and `DosMapCase`'s are cut at whole characters of the codepage (`codepage::whole_characters`).
- **A room was cut to 1 MB wherever it lay**, so `DosFindFirst` with a larger buffer below 4 GB or in the window gave fewer entries than it had room for. Only a room in the area is.
- Not taken: a read of nothing into a bad buffer from a named pipe answers `NO_ERROR`, where it was `ERROR_INVALID_PARAMETER`; nothing is written there.

## Addendum 2026-12-22: stand-ins that SOM and the bus keep (round forty-six)

A stand-in made for a SOM or bus call had no keeper (round thirty-six left it so), and lived until its memory was freed.
A program that passed 65536 addresses inside one block it kept had used the table up: every later call with such a pointer was refused.

**The survey.** The bus calls keep nothing: names and `any` values are copied or encoded before the call returns.
Of SOM's tables, these can hold a word the program gave:
the live objects (`somRenew`), a class's `ClassData`, the `ClassData` of a class being built, the interface repository, the class manager, and the header of a `somVaBuf` the program placed.
Names, ids, method tables and TypeCodes are SOM's own copies in `SOMMalloc` memory, and procedures are code below 4 GB.

**Decision.**
- **The call keeps its stand-ins** (`we_alias::CallStandIns`), and so does each chain of calls into the program that follows from it, until the last one ends or is left by an exception.
  Then a run stays only if `SomRuntime::keeps` finds its word in one of the tables above (`Keeper::Som`), and goes when that table lets go of it.
- **Nothing stale is left in the tables.** Steps are given out again much sooner now, so a word left behind could name another address.
  When area memory is freed, SOM forgets what it held there (`forget_words`: an object in freed memory is no object).
  An object placed again where a shorter one was has one word, the new one.
- **A run a call under way keeps is not given away**, also when a method the call made frees the object or its memory: lookups no longer find it, and it goes with the call.

**Left:** the standard dialogs' structures have no keeper and stay until their memory is freed.

**Checked by** `c_som_test` (79 checks, both widths; a WE program passes 70000 addresses of one block to `somCompareIds` and to `WrpBusReplyError`, and the objects placed in the area before are what they were), and unit tests of the tables, of a chain and of a freed run.

### What the review of round forty-six found

- **An object freed with `somFree` was still the interface repository** (or the class manager) in SOM's table, a word that could later name another address. SOM forgets it now, as it does what freed memory held.
- **What a table let go of during a call stayed SOM's**: an object `somDeallocate` dropped, the `ClassData` of a class never built.
  The end of a call decides afresh for every stand-in it held (`Aliases::end_call`); `somSetClassData` lets go of the `ClassData` it replaces.
- A test of the way through the chains was missing: a chain's stand-ins go on to the chain that follows and end when the program leaves it (`a_som_chains_stand_ins_go_on_with_it_and_end_with_it`).

## Addendum 2026-12-23: `WrpQueryHostLocale` (round fifty-three a)

`REACH_COUNTS`: `Values` 331 (330). The call takes nothing and answers two flags (ADR-0225).

## Addendum 2026-12-24: the input method calls (round fifty-eight)

`REACH_COUNTS`: `Values` 341 (331), `Whole` 709 (672): the 47 calls of OS2IM and `WrpSetWindowInputType` (ADR-0215).
Every pointer of theirs is taken where it lies, by `we_sized.rs`'s lengths, and the three-place test makes 35 of them more.
`ImIsIMEMessage` joins `VALUE_MPARAM_CALLS`: the two messages it looks at carry flags.

## Addendum 2026-12-25: the input methods' calls (round sixty-one)

`REACH_COUNTS`: `Values` 342 (341), `Whole` 711 (709): `WrpApplyInputMethods`, `WrpClearEngineData` and `WrpQueryEngineLanguages` (ADR-0215), their pointers in `we_sized.rs`.

## Addendum 2026-12-26: regions of a shape and DosSysCtl (round seventy)

`REACH_COUNTS`: `Values` 342 (unchanged), `Whole` 715 (711): `GpiCreateEllipticRegion`, `GpiCreateRoundRectRegion`, `GpiCreatePolygonRegion` and `DosSysCtl` (ADR-0218).

## Addendum 2026-12-26: the locale's calls (round seventy-two)

`REACH_COUNTS`: `Values` 342 (unchanged), `Whole` 718 (715): `WrpSetSessionLocale`, `WrpQueryLocale` and `WrpQueryLocaleInfo` (ADR-0233).

## Addendum 2026-12-26, round seventy-three b

`REACH_COUNTS`: `Values` 342 (unchanged), `Whole` 719 (718): `WrpQueryLanguages` (ADR-0236).

## Addendum 2026-12-28: Warpine's own calls (ADR-0246)

`REACH_COUNTS`: `Values` 341 (342), `Whole` 722 (719): nine calls ended, `WrpQueryVersion`, five new ones and the four time calls came. `WrpIoStart`, `WrpIoCollect` and `WrpNotifyHost` read their memory where it is.

## Addendum 2026-12-29: the large-file calls (ADR-0247)

`REACH_COUNTS`: `Values` 343 (341), `Whole` 726 (722): `DosOpenL`, `DosSetFilePtrL`, `DosSetFileSizeL` and their `DosProtect` forms.
A `LONGLONG` by value is one register, which the generated table's 32-bit rows cannot take: `WIDE_VALUE_CALLS` in the generator names these calls, and each must be a native entry.

## Addendum 2026-12-29: sessions (ADR-0247)

`REACH_COUNTS`: `Values` 345 (343), `Whole` 728 (726): `DosSelectSession`, `DosStopSession`; `DosStartSession`, `DosSetSession`.

`DosDumpProcess` makes it 346 (ADR-0247, round 6b): DOSCALLS has no call left that only WE programs lack.

## Addendum 2026-12-30: windows and input (ADR-0249)

`REACH_COUNTS`: `Values` 355 (346), `Whole` 731 (728): `WinFocusChange` and the calls about the system-modal window, physical input and queues; `WinSetErrorInfo`, of which only the named arguments pass the boundary.

Rounds 7b and 7c make it `Values` 358, `Whole` 733: `WinGetSysBitmap`, `WinWindowFromDC`, `WinLockVisRegions`; `WinSubstituteStrings` and `WinCreateDlg`, whose template is read where it is.
Round 8 makes it `Values` 384, `Whole` 755: the 48 GPI calls of ADR-0250.
Round 11 makes it `Whole` 760: the rest of UCONV.
Round 13 makes it `Values` 386, `Whole` 762: `WinQueryVisibleRegion`, `WinSetVisibleRegionNotify`; `WinQueryControlColors`, `WinSetControlColors`.
Round 16 makes it `Values` 395, `Whole` 768: the 15 `Ddf…` calls of ADR-0254.
