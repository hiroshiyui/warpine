# ADR-0035: Interrupt blocking calls through a per-thread call marker and one semaphore wake-up path

- **Status:** Accepted; extends ADR-0023
- **Date:** 2026-11-18
- **Sources:**
  batch 6; `src/loader/interrupt.rs`, `src/loader/vcpu.rs` (`begin_call` / `end_call`), `src/loader/ipc.rs` (`SemSignal`, `SemaphoreManager::wake_all`), `src/loader/doscalls.rs` (`wait_sem`, `dos_wait_mux_wait_sem`), `src/loader/signals.rs` (`wake_thread_1`, `request_exit`); IBM *Control Program Programming Reference* (`ERROR_INTERRUPT`)

## Context

ADR-0023 stops a thread that runs guest code. A thread blocked inside an API call (`DosSleep`, a semaphore wait, a pipe or keyboard read, `WinGetMsg`) still held a signal or a kill until the call returned, possibly for ever.

`DosWaitMuxWaitSem` also polled every 10 ms. Different waits used different condition variables, so there was no single way to wake them.

## Decision

- **A per-thread call marker:** `vcpu_loop` marks each 32-bit API call (`interrupt::begin_call` / `end_call`).
  - `Loader::interrupted()` is true for a thread killed by `DosKillThread`.
  - For thread 1 it is also true when a termination or a deliverable signal waits.
  - Blocking calls check it wherever they already check for process end, at least every 100 ms.
- **Two outcomes, by call:**
  - Calls the reference lets fail return `ERROR_INTERRUPT`: `DosSleep`, the semaphore waits, `DosWaitThread`, `DosWaitChild`, `DosConnectNPipe`, `DosWaitNPipe`.
  - Reads are made again after the signal handler, as if they had not started (the result is dropped and the guest is left at the API thunk):
    keyboard, console and pipe `DosRead`, `DosReadQueue`, `MouReadEventQue`, `WinGetMsg` / `WinPeekMsg`.
- **One wake-up path for semaphores:** `SemaphoreManager::wake_all` wakes every event and mutex condition variable and bumps a generation counter (`SemSignal`, a leaf lock).
  - `DosWaitMuxWaitSem` waits on that counter instead of polling, so no change between its look and its wait is lost.
  - Signal delivery (`wake_thread_1`) and process end (`request_exit`) call it.
  - Lock order: `sem_mgr`, then a semaphore object, then `SemSignal`.

## Consequences

- Signals, kills and process end reach a thread blocked in the common calls at once, and muxwait waits no longer burn CPU.
- **Still not interruptible:**
  - pipe writes, and the write part of `DosTransactNPipe` / `DosCallNPipe`;
  - the modal dialog loop, and `WinSendMsg` to another thread;
  - critical-section waits;
  - host file I/O, sockets, and MMPM/2 waits;
  - CMD.EXE's child waits;
  - every call made by 16-bit programs.
  
  These are listed in `doc/TODOs.md`.
- A new blocking call must check `interrupted()` and pick one of the two outcomes; a new semaphore-like wait must be reachable from `wake_all`.

## Addendum (2026-12-08): writes to host pipes, FIFOs and devices

**Context.**
A `DosWrite` to a full anonymous pipe (or the console's output when the host's standard output is a pipe whose reader stopped reading) was a blocking `write`:
neither a signal nor `DosKillThread` nor the process's end reached the thread, so a killed writer never ended and `DosWaitThread` on it never returned.

**Decision.**
`Loader::write_fd_steps` writes in chunks of at most `PIPE_BUF` bytes, each after `poll(POLLOUT)` waits of at most 100 ms that look at `stop_or_restart` / `interrupted`.
Nothing written yet: the call is made again (the second outcome above). Some bytes written:
an anonymous pipe's `DosWrite` returns with that count (a short write, which `cbActual` reports); the console's output goes on to its end unless the process ends, since its bytes become UTF-8 on the way and a count of the program's bytes could not be given.
A FIFO or device the host put in a drive still blocks in its open, reads and writes (the drive's I/O runs in the backend, which knows nothing of signals; `file_thread_test` reads such a FIFO on purpose, ADR-0168):
`doc/TODOs.md`.

**Warpine's choices (unverified):** the short write on a signal. Tests:
`interrupt.rs` `a_signal_stops_a_write_to_a_full_pipe`, `samples/pipe_block_test` (8 checks:
a killed writer ends, a writer whose reader closes gets `ERROR_BROKEN_PIPE`).

## Addendum (2026-12-08): killed console writes, writers sharing a pipe (code review)

**Decision.**
A write in steps also stops after its first chunk when its thread is killed or the process ends (`interrupt::call_killed`), the console's output too.
Each chunk is written with `pwritev2(…, RWF_NOWAIT)` where the host allows it (pipes; `doscalls::write_nowait`), so another writer that took the room `poll` saw gives `EAGAIN` and the loop waits again instead of blocking the thread.
Where the host refuses (`EOPNOTSUPP`: terminals, kernels without `FMODE_NOWAIT` on pipes) a plain `write` is used, and the race between two writers stays there.

**Round 2 (review of the fixes).**
`RWF_NOWAIT` on a regular file makes some file systems (XFS, btrfs) answer `EAGAIN` for a write that would block on its pages, so a console write redirected to a file (`warpine prog.exe > log`) could spin.
`doscalls::nowait_suits` now looks at the descriptor once (`fstat`), and `write_fd_steps` uses `RWF_NOWAIT` only for FIFOs and sockets; terminals, files and descriptors whose type cannot be told get plain writes.

**Tests:** `interrupt.rs` `a_killed_thread_stops_a_write_after_its_first_chunk`, `a_full_pipe_is_never_written_to_blocking`, `a_write_to_a_regular_file_is_plain_and_completes`; `test_pipe_block` still passes.

## Addendum (2026-12-10): FIFOs and devices on a drive

The host may put a FIFO or a character device in a drive's folder (ADR-0168's `file_thread_test` reads one on purpose). Their open, reads and writes ran in the drive backend, blocking, so neither a signal nor `DosKillThread` could end them.

- **Open:** the backend looks at the node beneath the drive's root first. A FIFO is opened with `O_NONBLOCK`.
  A write-only open with no reader yet fails with `ENXIO`, which the backend gives as `ERROR_PIPE_NOT_CONNECTED`; `DosOpen` tries again every 100 ms until a reader comes, a signal arrives (`ERROR_INTERRUPT`, made again after a handler that restarts) or the thread is killed.
  A read open succeeds at once, where a blocking one would wait for a writer.
- **Reads and writes:** an open file that is a FIFO or a character device is a *stream* (`IoTarget::stream_file`).
  `DosRead` on it waits with `wait_fd_readable` (100 ms `poll` slices checking for a signal) and then reads, waiting again when the read finds nothing (`EAGAIN`).
  Since the FIFO was opened without waiting for a writer, a read before any writer came waits for one; after the last writer has gone, it reads the end of data.
  `DosWrite` writes through `write_fd_steps`, as to a pipe: a short count after a signal, `ERROR_BROKEN_PIPE` once the reader is gone.
- **Unchanged:** regular files and directories (their I/O never waits on another program), and the drive manager's lock, which none of these waits hold (ADR-0168).
- **Warpine's own (unverified):** `ERROR_PIPE_NOT_CONNECTED` inside `DosOpen`'s retries, the 100 ms step, and the read open not waiting for a writer.
