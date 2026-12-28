# ADR-0050: Shared semaphores across processes: a host-only memfd of slots, an OFD lock and a futex

- **Status:** Accepted; extends ADR-0035 and ADR-0049; its OS/2 1.x semaphores removed by ADR-0220
- **Date:** 2026-11-19
- **Sources:**
  `src/loader/shared_sem.rs`, `src/loader/ipc.rs` (`SemaphoreManager::shared`, `try_mixed_mux`, `check_mux_records`), `src/loader/doscalls.rs` (the `Dos*Sem` calls), `src/loader/session_threads.rs`, `src/loader/inherit.rs`;
  `samples/shsem_test`;
  IBM *Control Program Programming Reference* (`DosCreateEventSem`, `DosOpenEventSem`, `DosCreateMutexSem`, `DosRequestMutexSem`, `DosQueryMutexSem`, `DosCreateMuxWaitSem`, `DosOpenMuxWaitSem`, `DosAddMuxWaitSem`), as on EDM/2

## Context

Named (`\SEM32\…`) and `DC_SEM_SHARED` semaphores are how OS/2 processes synchronise.
Every OS/2 process is a Warpine host process of its own (ADR-0020), and until now semaphores lived in the process's `SemaphoreManager` only.
A child could not open its parent's semaphores by name or by handle, nor wait for a post from another process.

The shared-memory table of ADR-0049 is a file read under a directory lock, which is too slow for semaphores: a post or a wait can happen thousands of times a second.

## Decision

- **A semaphore segment.** The first process of a session creates a second `memfd`, sealed against resizing (`SEGMENT_BYTES`:
  a 4 KB header and `MAX_SHARED_SEMS` = 512 slots of 1 KB; 65536 slots of 4 KB since the 2026-12-01 addendum).
  Children inherit it through `WARPINE_SEM_FD`, the same way as the arena.
  - Unlike the arena, it is mapped only into the host process, never into guest memory, so guests cannot reach semaphore state.
  - A child uses it only if it is a sealed memfd of the right size carrying the header's magic and version.
- **Slots.** A slot is one event or mutex, encoded field by field:
  - kind, generation and flags;
  - the name;
  - the post count, or the owner (OS/2 process id, thread id, host pid and start time), request count and owner-died record;
  - up to `MAX_OPENERS` (28) processes that have it open, with their counts.

  Decoding checks every field; a slot that does not decode is free.
- **Handles.** A shared semaphore's handle is `SHARED_SEM_BIT | generation << 16 | slot`.
  It has the same value in every process, so a handle passed to another process opens the semaphore there, as in OS/2.
  Freeing a slot advances its generation, so stale handles fail.
  - Private semaphores keep their small per-process handles.
  - Every `Dos*Sem` call routes on the handle bit; a create routes on `DC_SEM_SHARED` or a name.
- **One lock.** Every operation runs under an in-process mutex plus an open-file-description lock (`F_OFD_SETLKW`) on the process's own description of the memfd, opened through `/proc/self/fd`.
  - The kernel releases the lock of a dead process, so a process killed mid-operation cannot block the session.
  - Lock order: `sem_mgr`, then the segment, then local semaphore objects.
- **Waiting.** Waiters sleep with a non-private futex on the header's generation word.
  - Every change advances the word and wakes all waiters in every process, which then look again. Interruptions and stop conditions (ADR-0035) are checked at least every `SEM_POLL`, as for private semaphores.
  - Changes to private semaphores also wake the futex, so a muxwait list that mixes private and shared members sleeps on it alone.
- **Process identity and death.** Processes are recorded by OS/2 process id plus host identity (pid and `/proc` start time). An operation on a semaphore first sweeps it:
  - openers that are gone are dropped;
  - a mutex whose owning process is gone enters the owner-died state;
  - a semaphore without openers is deleted.

  A thread ending (`owner_ended`) and the process ending (`leave`, from `leave_thread_session`) do the same at once for themselves.
- **Semantics** follow the private implementation (`ipc.rs`):
  - post counts and `DCE_POSTONE` / `DCE_AUTORESET` reuse `EventSemaphore`;
  - mutexes are recursive, `ERROR_NOT_OWNER` on a release by a non-owner, and `ERROR_SEM_OWNER_DIED` for the next requester;
  - names are unique across kinds and across private muxwait names (`ERROR_DUPLICATE_NAME`);
  - `ERROR_SEM_BUSY` applies while a thread of the closing process waits;
  - the last close in the session deletes the semaphore.
- **Muxwait semaphores stay within their process**, including named ones, but their lists may hold shared events or mutexes. `try_mixed_mux` looks at all members, and takes them, under the segment's lock.

## Consequences

- Programs that synchronise across processes with named or shared semaphores work across Warpine processes. Pipe semaphores and DOS timers accept shared events.
- The segment costs 516 KB of shared, sparse memory per session. Each shared-semaphore call costs two `fcntl` calls, a 1 KB slot copy and a futex wake on change.
- Every waiter in the session wakes on every change, so a busy session wakes more often than it strictly needs to.
- Security: the segment is host-only, inside the user's own processes. A broken or hostile process of the same user can corrupt semaphore state, but decoding is bounded and checked, so Warpine never reads or writes outside the mapping.
- Limits:
  - ~~at most 512 shared semaphores per session, and 28 processes holding one semaphore open~~ (65536 and 136: see the 2026-12-01 addendum);
  - named and shared muxwait semaphores cannot be opened from another process;
  - a semaphore that only a killed process had open is deleted only when another process next creates or opens one;
  - without a session, shared semaphores stay within the process.
- Unverified: the limits OS/2 itself places on shared semaphores (Warpine reports `ERROR_TOO_MANY_SEMAPHORES` and `ERROR_TOO_MANY_OPENS` at its own limits).

## Addendum (2026-11-24): a reaped child's semaphores swept at once

Every path that reaps a child (`SharedState::child_exit_code`) sweeps the segment (`Locked::sweep`) as well as the shared-memory table (ADR-0049 addendum):
a semaphore only a killed child had open is deleted, and a mutex it owned is in the owner-died state, as soon as its parent has seen it end, not at the next look by any process.

## Addendum (2026-11-26): shared muxwait semaphores

Named and `DC_SEM_SHARED` muxwait semaphores now live in the segment too, lifting the limit above.

- **Slots.** A third slot kind, `KIND_MUXWAIT`:
  the flags (`DCMW_WAIT_ANY` / `DCMW_WAIT_ALL`, checked on decode), the list's kind (event, mutex or none while empty) and up to 64 `SEMRECORD`s (handle, user value) at offset 1024.
  Slots grow from 1 KB to 2 KB, so the segment is 1 MB + 4 KB, still sparse; the header's version goes to 2, and a child refuses a segment of another version.
  Decoding checks the count, that the kind matches it, that every handle is a shared one and that none repeats.
- **Members.** A shared list holds shared events or mutexes only; a handle of a private semaphore is `ERROR_WRONG_TYPE` (unverified:
  which error a private member gets).
  Creating a list or adding to it checks the members against the semaphores the calling process has open, with the same rules as private lists (`ipc::check_mux_records`).
- **Waiting.** `DosWaitMuxWaitSem` on a shared list goes through `wait_shared_sem`.
  Each look (`SharedSems::try_mux`) finds the members by handle whoever has them open, sweeps them for dead owners, and takes them, all under the segment's lock.
  A process that opened only the list can therefore wait on members it never opened itself (Warpine's reading, unverified).
  A member that no process has open any more ends the wait with `ERROR_INVALID_HANDLE`, as for private lists.
- **Changes.**
  `DosAddMuxWaitSem` / `DosDeleteMuxWaitSem` by any process that has the list open change it for all of them; every change wakes the session's waiters.
  `DosQueryMuxWaitSem` reports `DC_SEM_SHARED` for every shared list (unverified).
- **Without a session** named muxwait lists stay within their process, as before.

Tests:
`shared_sem.rs` (muxwait slots and junk, lists of events and of mutexes across two simulated processes, owner death through a list, the API routing); `samples/shsem_test` (the child opens, reads and adds to the parent's named list, and the parent's wait ends with the record the child added).

## Addendum (2026-12-01): the documented limits

The *Control Program Guide and Reference* (Semaphores) gives a system-wide limit of 65536 shared semaphores, 65536 private semaphores per process, and 65535 opens of one semaphore (`ERROR_TOO_MANY_OPENS`).
Warpine's 512 shared semaphores and its 28 processes per semaphore came from the segment's size, not from the reference.

- **65536 slots.** A handle's low 16 bits already name the slot, so every index is now one.
  Slots are 4 KB (the muxwait records at their last 512 bytes), which leaves room for 136 openers (`MAX_OPENERS`):
  Warpine's own limit, past which another process's open is `ERROR_TOO_MANY_OPENS` (unverified; the reference names none).
- **A sparse segment with a used-slot bitmap** (version 3): the memfd is 256 MB plus a 12 KB header, of which only touched pages take memory.
  A bit per slot after the header's first page marks it in use (`put` sets it, `free` clears it, a slot without its bit is free); scans visit only marked slots.
- **Sweeps by slot.** Creating or opening no longer sweeps the whole segment:
  the slot found by name or handle is swept (`sweep_one`), and the whole segment only when no slot is free.
  Child reaping (`sweep_after_child`) still sweeps all marked slots.
- **Private semaphores** stop at 65536 per process with `ERROR_TOO_MANY_SEMAPHORES` (`MAX_PRIVATE_SEMS`, `ipc.rs`).

Tests:
`a_semaphore_takes_max_openers_processes`, `create_and_open_sweep_the_slot_they_find`, `private_semaphores_are_limited_to_64k`, the full-segment test at 65536; `samples/semquery_test` (84 checks:
64K private semaphores, then `ERROR_TOO_MANY_SEMAPHORES`).

## Addendum (2026-12-01): OS/2 1.x semaphores

16-bit programs use OS/2 1.x's semaphores (`sem16.rs`; Open Watcom's 16-bit `bsedos.h` and `bseerr.h`), which are set or clear rather than posted or owned:

- **System semaphores** (`\SEM\` names, `DosCreateSem` / `DosOpenSem` / `DosCloseSem`) are a fourth kind of slot in this segment, `KIND_SYS16` (segment version 4):
  set or clear, and for an exclusive one (`CSEM_PRIVATE`) an owner with a request count. So they get the segment's lock, its futex wake-ups and its sweep:
  when the owner's process ends, the semaphore is clear and the next `DosSemRequest` returns `ERROR_SEM_OWNER_DIED`. Their handles are the segment's (bit 31 set).
- **RAM semaphores** stay in the program's memory: the `HSEM` is a far pointer to a ULONG, nonzero while set.
  A per-process host lock makes a request atomic; waiters sleep on a condition variable and look again every 20 ms, so one in shared memory also works across processes.
  No 16:16 pointer Warpine gives out has bit 31 set, which tells the two kinds apart.
- `DosMuxSemWait`, `DosFSRamSemRequest` / `DosFSRamSemClear` (an owner and a use count beside the ULONG), the PM variants and the timers (`DosTimerAsync` / `DosTimerStart` clear the semaphore from a host thread) build on these.

Warpine's readings (unverified, `doc/unverified.md`):
a waiting call on an exclusive semaphore does not take it; `DosCreateSem` of an existing name is `ERROR_ALREADY_EXISTS`; a RAM semaphore across processes notices a clear within the poll interval.

## Addendum (2026-12-11): the login's segments

A program started on its own, outside any Warpine process tree, now gets the segment from another process of the login rather than making its own:
over `segments.sock` in the login thread directory's services directory, from the process holding `segments.lock` (`segment_share.rs`).
It is checked as an inherited descriptor is (`from_fd`). The design, its limits and its tests are in ADR-0163's addendum of the same day.
Inherited descriptors still come first.
