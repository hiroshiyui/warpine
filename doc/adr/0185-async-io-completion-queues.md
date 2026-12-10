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
