# ADR-0185: Asynchronous I/O for programs: completion queues in WARPINE.DLL

- **Status:** Accepted (2026-12-10); implemented (2026-12-10):
  `src/loader/wrp_io.rs`, WARPINE.32–35, `os2/warpine.h`; the records hold the buffer's address as a `ULONG` (no pointer), so they are laid out alike in WE programs, which get the calls through `WE_CALLS` without a 64-bit variant of their own; `samples/wrp_aio_test`
- **Date:** 2026-12-10
- **Sources:**
  own design after Linux's io_uring and Windows' I/O completion ports (their public documentation for the model only); IBM's *Control Program Programming Reference* (event semaphores, `DosWaitMuxWaitSem`, which the queues combine with).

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

- **A budget for held writes:**
  a write's or send's data is copied when submitted, so a process may hold at most 128 MB of it (`MAX_HELD_BYTES`, Warpine's own, unverified); a submission past it stops with `ERROR_NOT_ENOUGH_MEMORY`.
  Before, 16 queues of 1024 requests of 64 MB to a pipe nobody read could exhaust the session's memory.
- **Nothing blocks a worker:**
  pipe, FIFO and device reads wait with `poll` and then read without waiting (`RWF_NOWAIT`, or the descriptor's `O_NONBLOCK`), and writes go in `PIPE_BUF` chunks that never wait (as `write_fd_steps`), so closing a queue or the process's end stops them.
  Before, a blocking write to a full pipe held a worker for good; a few could stall every queue of the process.
- **Locks:** a read or write at an offset honours other handles' `DosSetFileLocks` ranges there (`range_free_of_others_locks_at`), as `DosRead` / `DosWrite` do; an offset on a FIFO or device is `ERROR_SEEK_ON_DEVICE`.
- **A close ends a wait:** `WrpIoWait` on a queue another thread closes returns `ERROR_INVALID_HANDLE` instead of waiting on.
- Left: the event semaphore is checked to be one of the process's or shared when the queue opens, not again; a closed one's number reused later is posted (a nit).

Tests: `closing_a_queue_ends_a_wait_on_it`, `writes_are_bounded_and_a_full_pipe_does_not_hold_a_worker`.

## Addendum (2026-12-12): every request's target resolved when submitted

- **Pipes and sockets as files:** a request on a pipe or a socket takes its object when it is submitted, as a file's request takes its target (round three):
  a named pipe's end with the handle's state, an anonymous pipe's or a device's host file, a socket's descriptor.
  The worker never looks the number up again (the request keeps no handle number), so a close and a reuse of the number in between cannot give it another pipe or socket (ADR-0193 rule 1).
  The object stays open until the request ends, as a file's target does; closing the queue still cancels it.
  So a pipe's or socket's peer sees no end of file or FIN after the program's `DosClose` / `soclose` until the request ends or its queue closes (unverified:
  OS/2's behaviour for a handle closed under a pending request is not documented).
- **The event semaphore:**
  a private one is held weakly when the queue opens and posted only while its number names that same semaphore; a shared one only while its number names an event.
  The session's slots carry no generation, so a closed shared semaphore remade under its number is posted (recorded in `doc/TODOs.md`).

## Addendum (2026-12-13): a shared event by its whole generation (round five, K3)

- **The question left:** a queue's shared event semaphore was posted while its handle named an event of the process.
  A shared handle carries only 15 bits of its slot's generation, so a slot freed and taken again 32768 times would let the old number name a new semaphore.
  Posting already went through the slot's check (the handle's generation, and this process among the openers), so a closed or remade one was refused short of that wrap.
- **The decision:**
  `WrpIoOpenQueue` records the shared event's whole 32-bit generation (`SharedSems::event_generation`), and refuses a shared handle that names no event of this process (`ERROR_INVALID_HANDLE`; before, only the handle's shared bit was looked at).
  Each completion posts it through `post_if_generation`, only while its slot still has that generation (`ipc::post_shared_if_generation`).
- **Tests:** `shared_sem.rs`'s `processes_share_named_events` (another generation with the same 15 bits refused) and `an_io_queue_takes_only_a_live_shared_event`.

## Addendum (2026-12-18): a request with a buffer above 4 GB

`WRPIOREQ.ulBuffer` is a `ULONG`, chosen so the record is laid out alike in WE programs.
It also meant a WE program could name no memory above 4 GB in a request:
not its reservation area (ADR-0210), and not even its high-memory pool (ADR-0187), whose addresses start at 4 GB.

- **`WrpIoSubmit2`** (WARPINE.45) takes **`WRPIOREQ2`** records:
  a `WRPIOREQ`'s six words, then `ulBufferHigh`, the address's upper half, and `ulReserved`, which must be 0.
  32 bytes, all `ULONG`s, so still laid out alike at both widths (a 64-bit member would align otherwise in 32-bit code).
  `WRPIO_SET_BUFFER(req, p)` sets both halves from a pointer of either width.
- A 32-bit program's upper half must be 0. A WE program's address in the pool's window is lowered once, at the submit, and the request goes on as before.
  One in the reservation area is kept as the program's address:
  a write's data is taken at the submit, and a read's buffer must be committed, writable memory then (`ERROR_INVALID_PARAMETER` otherwise), its data written page by page through the area's entries when the request completes (`we_write_bytes`, from the worker thread, under the area's lock).
- `WrpIoSubmit` stays as it is. The record array itself, and `pcSubmitted`, must lie below 4 GB or in the pool's window, as any WARPINE call's pointers.

Warpine's own (unverified): the call, the record and the macro.

Tests: `wrp_io.rs`'s `wide_requests_reach_buffers_past_4_gb`; `wrp_aio_test`'s three checks in a 32-bit program; `we_hello high`'s two (a write from the area, reads into the pool's memory and into the area across two pages).
