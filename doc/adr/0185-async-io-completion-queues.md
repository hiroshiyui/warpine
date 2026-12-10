# ADR-0185: Asynchronous I/O for programs: completion queues in WARPINE.DLL

- **Status:** Accepted (2026-12-10); implemented (2026-12-10): `src/loader/wrp_io.rs`, WARPINE.32–35, `os2/warpine.h`; the records hold the buffer's address as a `ULONG` (no pointer), so they are laid out alike in WE programs, which get the calls through `WE_CALLS` without a 64-bit variant of their own; `samples/wrp_aio_test`
- **Date:** 2026-12-10
- **Sources:** own design after Linux's io_uring and Windows' I/O completion ports (their public documentation for the model only); IBM's *Control Program Programming Reference* (event semaphores, `DosWaitMuxWaitSem`, which the queues combine with).

## Context

OS/2's file, pipe and socket calls block the calling thread; a program that wants many I/O operations in flight needs a thread for each. A completion interface would let one thread submit many and collect the results.

## Decision (proposed)

1. **Four calls in `WARPINE.DLL`** (Warpine's own ordinals 32–35, `os2/warpine.h`):
   - `WrpIoOpenQueue(PHIOQ, ULONG depth, HEV hevPosted)`;
   - `WrpIoSubmit(HIOQ, PWRPIOREQ, ULONG count, PULONG pcSubmitted)`;
   - `WrpIoWait(HIOQ, PWRPIOCOMPLETION, ULONG max, PULONG pcGot, ULONG msTimeout)`;
   - `WrpIoCloseQueue(HIOQ)`.
2. **A request (`WRPIOREQ`):**
   - an operation: read, write, socket receive or send;
   - an OS/2 file, pipe or socket handle;
   - a buffer and length;
   - an offset (`-1` for the handle's position);
   - the program's tag.
3. **A completion (`WRPIOCOMPLETION`):** the tag, the result code (the call's own `APIRET` or socket error) and the byte count.
4. **Each queue posts** its event semaphore when a completion arrives, so `DosWaitMuxWaitSem` can combine it with other waits.
5. **Inside:** a pool of host worker threads per process (at most 16) runs the existing handlers (`IoTarget`, the pipe and socket calls) on the program's memory.
   - A buffer is checked when submitted and written when complete.
   - Limits: 1024 requests in flight a queue, 16 queues a process.
   - `WrpIoCloseQueue` and the process's end cancel what is in flight (an interrupted read ends with `ERROR_INTERRUPT`, ADR-0035).
6. **WE programs** get the same calls with their 64-bit records, in TCPIP64's manner (ADR-0181).

## Consequences

- Servers and Warpine's own applications can multiplex I/O without a thread per operation.
- A buffer is in use until its completion is collected; the program must not free it before. That is documented, and a freed buffer's write fails quietly (`guest_write` refuses it).
- **Warpine's own (unverified):** the whole API.

## Addendum (2026-12-11): the pre-release review's fixes

- **A budget for held writes:** a write's or send's data is copied when submitted, so a process may hold at most 128 MB of it (`MAX_HELD_BYTES`, Warpine's own, unverified); a submission past it stops with `ERROR_NOT_ENOUGH_MEMORY`. Before, 16 queues of 1024 requests of 64 MB to a pipe nobody read could exhaust the session's memory.
- **Nothing blocks a worker:** pipe, FIFO and device reads wait with `poll` and then read without waiting (`RWF_NOWAIT`, or the descriptor's `O_NONBLOCK`), and writes go in `PIPE_BUF` chunks that never wait (as `write_fd_steps`), so closing a queue or the process's end stops them. Before, a blocking write to a full pipe held a worker for good; a few could stall every queue of the process.
- **Locks:** a read or write at an offset honours other handles' `DosSetFileLocks` ranges there (`range_free_of_others_locks_at`), as `DosRead` / `DosWrite` do; an offset on a FIFO or device is `ERROR_SEEK_ON_DEVICE`.
- **A close ends a wait:** `WrpIoWait` on a queue another thread closes returns `ERROR_INVALID_HANDLE` instead of waiting on.
- Left: the event semaphore is checked to be one of the process's or shared when the queue opens, not again; a closed one's number reused later is posted (a nit).

Tests: `closing_a_queue_ends_a_wait_on_it`, `writes_are_bounded_and_a_full_pipe_does_not_hold_a_worker`.
