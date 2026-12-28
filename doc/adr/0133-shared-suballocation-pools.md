# ADR-0133: Shared suballocation pools: the session's table beside the shared-memory table

- **Status:** Accepted
- **Date:** 2026-12-01
- **Sources:** IBM's *Control Program Guide and Reference* (`DosSubSetMem`, `DosSubAllocMem`, `DosSubFreeMem`, `DosSubUnsetMem`; kept locally, cited only); `<bsememf.h>` of the Warp 4 Toolkit

## Context

`DosSubSetMem` turns memory into a pool that `DosSubAllocMem` hands out in 8-byte steps. The reference lets processes share a pool:
it is set up with `DOSSUB_INIT` in shared memory, other processes attach to it with `DosSubSetMem` without `DOSSUB_INIT`, and `DOSSUB_SERIALIZE` keeps their calls apart.
OS/2 keeps the pool's control information in the pool's first 64 bytes.

Warpine keeps each pool's bookkeeping on the host, never in guest memory, so a guest cannot corrupt the allocator.
That bookkeeping was per process, so a pool in shared memory was a separate pool in every process: blocks one process took were free to the others.

## Decision

- **A pool in the shared arena is the session's.**
  Its bookkeeping is a session table, the `suballoc` file in the session directory (`SUBALLOC_TABLE`), read and written under the shared-memory table's lock (`SharedState::with_arena_tables`).
  Pools elsewhere stay in the process's own table.
  Every call on a shared pool is serialised across the session, so `DOSSUB_SERIALIZE` changes nothing (as for private pools).
- **Attaches count per OS/2 process.**
  `DosSubSetMem` without `DOSSUB_INIT` adds an attach for the caller; `DosSubUnsetMem` takes one back, and a process that never attached gets `ERROR_DOSSUB_CORRUPTED`.
  The pool ends with its last attach. A process that ends loses its attaches:
  each use of the table first drops those of processes no longer live, as the shared-memory table does for holders.
- **A pool lives and dies with its memory.** A new, grown or attached shared pool must lie in one shared block the caller holds (else `ERROR_INVALID_PARAMETER`).
  When a block is freed for good (its last holder let go of it, or ended), the pools in it end in the same locked step that frees it (`suballoc::forget_shared_pools`), so a block given out again at the same place starts without a pool.
- **The table is text and is checked.** A header line, then one line per pool:
  base, size, sparse flag, attaches (`pid:count`) and free ranges (`start:len`), all decimal.
  The session's processes write it, so `SubAllocTable::parse` checks every field (inside the arena, at least 72 bytes, on the 8-byte grid, no overlaps; attaches non-zero and unique; free ranges sorted, apart, inside the pool's usable space) and drops a malformed table whole.
  The pure bookkeeping is its own module (`suballoc_table.rs`) with a fuzz target (`fuzz/fuzz_targets/suballoc_table.rs`).
- **Smaller bounds for shared pools:** 256 pools per session, 1024 free ranges per pool and 256 attached processes (`ERROR_NOT_ENOUGH_MEMORY`), which keeps the file under about 7 MB.

## Consequences

- Programs that share a pool through named or given shared memory work as the reference describes, across Warpine's host processes.
- Each call on a shared pool reads and may write a session file under the session's lock: slower than a private pool, but simple, and dropped with the session.
- The 64 control bytes stay reserved and unused, as for private pools.

Warpine's own choices (unverified):
pools in the shared arena are always shared; the per-process attach count and `ERROR_DOSSUB_CORRUPTED` for unsetting without an attach; `ERROR_INVALID_PARAMETER` for a shared pool outside a block the caller holds; the bounds above.

Tests:
`suballoc.rs` (`shared_pools_count_attaches_per_process`, `shared_pools_are_bounded`, `the_shared_table_round_trips_and_rejects_junk`); `samples/shmem_test` (a pool set up by the parent, attached by the child, blocks taken by each seen by the other, the pool ending with its block and with its last attach; 47 checks + 28 in the child); fuzz target `suballoc_table`.
