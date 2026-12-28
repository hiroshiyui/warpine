# ADR-0193: Soundness rules for the Control Program (kernel and processes)

- **Status:** Accepted (2026-12-12; the maintainer asked for "a more robust and sound foundation" for kernel and processes, Presentation Manager and SOM / the Workplace Shell, a second round after ADR-0191).
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0049 / 0050 (the shared arena and semaphores), ADR-0090 (processes), ADR-0114 (page states), ADR-0168 (the drive manager's lock), ADR-0172 (queues between processes), ADR-0185 (asynchronous I/O).
- **Sources:** own design. It changes no documented OS/2 behaviour. Where it picks an error code, that code comes from the *Control Program Programming Reference*'s list for the call.

## Context

ADR-0191 gave PM and SOM soundness rules; the Control Program had none. A read-only survey of 2026-12-12 found the same kinds of weakness there:

- **Ownership.** `DosFreeMem` frees any block of the allocator, Warpine's own included: a thread's TIB and stack, exception records.
  A program can free its TIB (`DosGetInfoBlocks` gives its address), and the thread's end later frees whatever block reused that address.
- **Check, then wait, then act.**
  Event and mutex waiters count themselves after the table lock is let go, so a close in between passes the `ERROR_SEM_BUSY` check and the waiter waits on a deleted semaphore, for ever with `SEM_INDEFINITE_WAIT`.
  Queue readers never look at the queue again after their first lookup.
  Asynchronous I/O resolves a file handle when a worker runs the request, not when it is submitted.
- **Aliasing.** A shared semaphore's handle has 15 generation bits and slots are reused lowest-free first, so an old handle reaches a new semaphore after 32,768 reuses of one slot.
- **Locks across waits.**
  `drive_mgr` is held across `profile::lock`'s wait of up to 5 s, `thread_slots` across a session-wide `flock`, `sem_mgr` across `F_OFD_SETLKW`, `npipes` across `connect`, `threads.table` across `create_vcpu`.
  Only `pointers` and `window_mgr` have their lock order checked.
- **Errors.** About 60% of the results of writes to a program's output pointers are ignored: the call says `NO_ERROR` and the program reads garbage, or an element taken off a queue is lost. Some errors are magic numbers.
- **Limits.** One process can fill every shared semaphore slot of the session.
- **Checks.** No invariant check covers the kernel's tables; no fuzz target covers the session tables (semaphore slots, `shmem`, `queues`, `trees`, session records, queue requests).

## Decision

1. **One lock for check and action, and a re-check after every wait.** A call that looks up a handle and acts on it does both under one guard.
   A waiter registers before the guard is let go, so a close sees it; after each wake it looks the handle up again, and a handle that went away is the call's error (`ERROR_INVALID_HANDLE`, `ERROR_QUE_INVALID_HANDLE`), never a wait on a dead object.
2. **Handles do not alias soon.** Counters use `checked_add` and fail the call at their end.
   Shared semaphores take their slots round-robin, so a slot's handle comes back only after every other slot's.
   File handles stay lowest-free, as OS/2 gives them; a request in flight holds its own reference.
3. **Memory blocks carry their owner.**
   Blocks Warpine allocates for itself (TIBs, stacks, exception records, its other internal blocks) are marked, and the program's memory calls (`DosFreeMem`, `DosSetMem`, `DosSubSetMem`) refuse them with `ERROR_INVALID_ADDRESS`, as for any address that is not the program's allocation.
4. **A thread's end clears every map keyed by its thread or vCPU.** The maps are listed beside `end_thread`, and a map added later is added there.
5. **No `SharedState` lock is held across a sleep, a cross-process lock or a blocking call.**
   The wait comes after the guard is let go, and the state is checked again after it.
   Every manager's lock has its level from `loader/mod.rs`'s list, checked in debug builds as `window_mgr`'s is (`mutex_ext::Ordered`).
6. **Every Dos call returns its documented error.** An output pointer that cannot be written fails the call with `ERROR_INVALID_PARAMETER`, before the call changes anything where that is possible. Error codes are named constants.
7. **Session tables have limits per process and per package**, as named queues already do (`MAX_QUEUES_PER_PACKAGE`).
8. **The kernel's tables have invariants**, checked in debug builds after every Dos call (threads against vCPUs, mutex owners alive or marked owner-died, waiters on live semaphores, queue readers, handle tables against the allocator) and against seeded random sequences; the parsers of the session tables are fuzzed.

## Consequences

- A program that frees Warpine's memory, or closes what another thread waits on, gets an error instead of corrupting a later allocation or hanging.
- New kernel tables and calls carry the same duty as ADR-0191's PM ones: a lock level, a cleared entry at thread end, a named error, a limit, an invariant.
- The lock changes are measured with the release build's `samples/pm_bench` before and after.

## Warpine's choices (unverified)

- `ERROR_INVALID_ADDRESS` for a Warpine-owned block handed to `DosFreeMem` / `DosSetMem`.
- Round-robin shared semaphore slots.
- `ERROR_INVALID_PARAMETER` for an unwritable output pointer where the Reference lists no more specific code.
- The per-process and per-package limits' values.

## Addendum 2026-12-12: what rule 3 refuses (code review)

- A program's `DosFreeMem` is checked and its block marked as being freed in one hold of the allocator's lock; a second free of the block is refused, so it cannot free what the address is given next.
- Every block Warpine makes for itself is marked in the hold that makes it (`MemoryManager::alloc_kept` / `alloc_tile_kept`, `alloc_zeroed_kept`):
  the sockets' answer buffers, the 16-bit scratch blocks, stack tile, TIBs and DLL segments too.
- A module's objects and segments, and threads' stacks, are marked but stay the program's to change:
  OS/2 lets a program change its own objects' access and its stack's pages (`DosSetMem`, a runtime arming its own guard pages) and a DLL keep a local heap in its data segment (`DosSubSetMem`), so only `DosFreeMem` refuses them (`let_program_change`).
  `DosSetMem` refuses Warpine's other blocks whose pages it tracks with `ERROR_INVALID_ADDRESS`, and `DosSubSetMem` refuses them with `ERROR_INVALID_PARAMETER`, its answer for any memory that is not the program's (unverified:
  Warpine's own choice of code).

## Addendum 2026-12-12: enforcement, part 2 (round three)

Each rule gets a test or a checked build that fails when code breaks it:

| Rule | Enforced by |
|---|---|
| 1. One lock for a check and its action | `Ordered` locks; `begin_program_free`; asynchronous I/O resolving its handles at submit (F4) |
| 2. Handles do not alias soon | round-robin shared semaphore slots, wrapping counters (unit tests) |
| 3. Memory blocks carry their owner | `alloc_kept` and the owned-block checks; the output table (below) checks no table changes |
| 4. A thread's end clears what it held | `end_thread`'s forgets, unit tests per map |
| 5. No lock across a cross-process wait | the debug lock-order check; the shared semaphores' segment lock taken with no `SharedState` lock held (F1) |
| 6. Every call returns its documented error | a table test over every DOSCALLS registry call with an output parameter (from `os2.h`'s prototypes), aimed at memory it cannot write: the call fails and no kernel table changes (E1) |
| 7. Limits on session tables | per-process caps (unit tests) |
| 8. Kernel invariants | `check_kernel_invariants` after DOSCALLS and QUECALLS calls in debug builds, now with thread records, waiters, queue readers and handle tables (E4) |

Bounded cross-process waits (rule 5):
the session's shared semaphore segment lock is waited for without any `SharedState` lock held, and at most 10 s; a call that runs out returns `ERROR_TIMEOUT` when it was given a timeout, else `ERROR_SEM_BUSY` (unverified:
Warpine's own choice of bound and codes; the CP Reference knows no such lock).

## Addendum 2026-12-12: the last two waits under a process's lock

Rule 5's two waits left by round three:
- **A mixed muxwait list** (shared and private semaphores):
  `SemaphoreManager::mixed_mux` takes the list's members out of the manager (the list, its local events and mutexes, the session's semaphores) and `MixedMux::try_take` looks at them under the session's lock, waited for at most `SEGMENT_LOCK_BOUND` (`ERROR_SEM_BUSY`), with no `sem_mgr` held.
  A list changed since it was taken counts as not ready; the wait loop takes it again.
- **A profile writer**:
  `pmshapi::take_write_lock` names the file under the profile table's lock, lets it go, and waits for the cross-process lock with no lock of the process held; `ProfileTable::holding` then adopts it for the call, and the writes inside nest in it as before.

Tests: `a_mixed_muxwait_list_waits_for_the_session_without_the_manager` (`shared_sem.rs`), and the profile test's waiter leaving the table free (`pmshapi.rs`).

## Addendum 2026-12-13: rule 6 everywhere (round five, K1)

- **Done:** every guest write in Warpine's sources that dropped its result (about 430 across 60 modules:
  DOSCALLS' remaining NLS, module, file-system and EA calls, UCONV, REXX, MMPM, the bus, asynchronous I/O, PMWIN, PMGPI, the dialogs, drag and drop, the controls, KBD, VIO, MOU, TCP/IP,
  SOM and the 16-bit calls) now either checks its output first (`guest_output_ok`) and fails its call with the module's error, fails on its one write when it is a pure query,
  or writes with `write_out` where the output was checked already or is Warpine's own block (logged if another thread took the page meanwhile).
- **Message reads keep the message:**
  `WinGetMsg`, `WinPeekMsg` and `WinGetDlgMsg` check the `QMSG` before a message is taken off the queue; `KbdCharIn` / `KbdPeek` check the key record before a key is taken; `WrpIoWait` checks its outputs before completions are taken.
- **Best effort, named:** four writes keep `let _ =` with a reason on the line:
  `putshort` / `putlong` (void in `<arpa/nameser.h>`), the 16-bit `DosLoadModule`'s failure name (the load's own error is the result), and three PM size-needed or overflow writes whose call fails either way.
- **Enforced:** `guest_mem.rs`'s `no_guest_write_drops_its_result_without_a_reason` scans the sources: a dropped guest write without a "best effort" reason on its line or the two above fails the build's tests.
- **Changed for programs:**
  `getsockname` / `getpeername` with an unwritable length fail with `SOCEFAULT`; single-output KBD / VIO queries (`KbdGetStatus`, `VioGetMode` …) fail for a bad pointer instead of returning `NO_ERROR`; `DosMapCase` and `WinUpper` refuse a buffer they cannot write whole; `WinQueryWindowText` / `WinQueryDlgItemText` with a zero-length buffer write nothing.
- **Warpine's own (unverified):** the errors for unwritable outputs where the reference names none:
  `RXSHV_BADF` (`RexxVariablePool`), `RXQUEUE_STORAGE` (`RexxCreateQueue`), `MCIERR_INVALID_BUFFER` (`mciSendString`, `MCI_OPEN`), `SOCEFAULT` for the socket calls, and each subsystem's invalid-parameter code.


## Addendum 2026-12-15: a thread's vCPU made outside the thread table (round seven K3)

`DosCreateThread` and `DosCreateThread` for 16-bit programs (`ne_thread16.rs`) made a new vCPU (a KVM ioctl) holding `threads.table`.
Both now take it through `Threads::reserve_thread`:
the thread's id and an idle vCPU, or the KVM id to make one with, are taken under the lock, and the vCPU is made after it.
The tid and the KVM id are counters, so no other thread is given them meanwhile, and a vCPU that cannot be made leaves nothing to undo (both ids stay unused, as before).
The thread is recorded as running later, as before, once its memory is set up. Test:
`threads.rs`'s `a_threads_vcpu_is_made_outside_the_table_lock` (the table free while the vCPU is made, a failure handing out fresh ids next, two threads at once getting different ids).

## Addendum 2026-12-16: checks across tables at quiet points (round eight K2)

Rule 8's checks across two tables were not made, as a thread ending between the two looks would make a sound state of a program with several threads look broken.
They are made now where no other thread runs:
after a DOSCALLS or QUECALLS call while the calling thread is the process's only one (spaced by the semaphore table's size, as the walks of large tables are), and once at the process's end, after its threads ended (`check_tables_at_end`).
`cross_table_invariants` holds every mutex with requests to a running owner, and the pipe table (`HandleManager`) to the numbers the drive manager reserved for it (`pipe_handle_numbers`), both ways.
Each manager's lock is taken alone, `handle_mgr` before `drive_mgr`. Debug builds only; a broken one panics, naming the call. Test:
`cross_table_checks_catch_a_dead_owner_and_unreserved_pipes`.

## Addendum 2026-12-23: checks across tables with other threads running (round forty-eight)

The checks of the addendum before this one were made only while the calling thread was the process's only one, so the programs most likely to break them were not held to them.
They are made after the calls of any thread now, because the two facts they rest on hold with threads running:

- **Mutexes.**
  A thread gives up its mutexes (`owner_ended`) before the thread table says it ended, it is in the table before it runs, and its number is never given again.
  So a mutex whose owner is not running at the first look is looked at again: still held, it is broken.
- **Pipes.**
  Every change of the pipe table and of the drive manager's reserved numbers is made under `handle_mgr`, held through both (`add_pipe_handle`, `put_pipe_handle_at`, `close_pipe_handle`).
  Both are read under it, `handle_mgr` before `drive_mgr` as everywhere.

The thread table, `handle_mgr` and `drive_mgr` are taken with `try_lock`:
a busy one is left for a later call, as in the checks of one table; at the process's end, with no later call, they are waited for.
A new place that changes one of the two pipe tables must hold `handle_mgr` through the change of both, and so must one that puts a file or the console on a pipe's number:
`DosDupHandle` let both locks go between closing the pipe and taking its number, which another thread's new pipe could get (found by the round's review; `a_duplicate_takes_a_pipes_number_in_one_step`, `doscalls.rs`).
Test: `cross_table_checks_hold_while_threads_change_the_tables` (`pm_win.rs`).
