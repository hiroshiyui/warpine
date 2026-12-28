# ADR-0222: Time that passes and the host's clock

- **Status:** Accepted (2026-12-22); built (round forty-nine)
- **Date:** 2026-12-22
- **Deciders:** the maintainer (what timers count), with Claude.
- **Keeps:** ADR-0039 (the session clock), ADR-0052 (when the desktop wakes)
- **Sources:**
  *Control Program Programming Reference* (`DosSleep`, `DosStartTimer`, `DosGetDateTime`, `DosQuerySysInfo`) and *Presentation Manager Programming Reference* (`WinStartTimer`), which say nothing of a clock that is set or of a machine that sleeps; Linux `clock_gettime(2)`; POSIX `localtime_r` and `tzset`, <https://pubs.opengroup.org/onlinepubs/9799919799/functions/localtime.html>.

## Context

While an OS/2 program runs, the host may sleep and wake, its clock may be set, and its time zone may change (a laptop that travels). No document says what a timer does then, and nothing held what Warpine did.

A survey found that every wait and counter already used Linux's `CLOCK_MONOTONIC` and that only dates used the wall clock. It found one fault: a program kept the time zone it started in, because `localtime_r` need not look for a new one.

It also found no busy wait. Most waits wake ten times a second to see whether their process ends, and an idle program used well under 1 % of a CPU.
A few that can only look woke more often:
CMD.EXE waiting for the program it runs and keyboard reads of a stream, its prompt among them, every 10 or 20 ms, `DosWaitChild` and REXX's waits every 50.
No test would have noticed if any of this changed.

## Decision

1. **What counts time counts the time the machine is awake:**
   `DosSleep`, every timeout (semaphores, queues, pipes, message waits), `DosAsyncTimer`, `DosStartTimer`, `WinStartTimer`, `QSV_MS_COUNT`, message times and `DosTmrQueryTime`.
   A clock that is set does not shorten or lengthen a wait.
   A machine that slept for an hour goes on with the wait where it was, and a periodic timer does not catch up on what it missed.
2. **What tells the date follows the host's clock and time zone as they are at the call:**
   `DosGetDateTime`, `QSV_TIME_LOW` / `QSV_TIME_HIGH`, `GINFOSEG`, file times and `WARPINE.DLL`'s time calls.
   A date set by `DosSetDateTime` or `WARPINE_CLOCK` is still an offset to the host's clock, so it jumps along.
3. **No message tells a program of a jump or a sleep.** A program that needs to know compares the date with `QSV_MS_COUNT`. The Task Bar's clock reads the date every 30 s.
4. **A wait that can only look does so less and less often:**
   every 10 ms at first, then after a tenth of the time it has lasted, at most every 100 ms (`interrupt::pause_between_looks`:
   CMD.EXE and `DosWaitChild` for a child, keys from a stream). A wait for a whole process tree looks at least every 50 ms, or it would miss descendants.
   REXX's waits and the watcher of a program started by `WinStartApp` keep their 50 ms, and `DosWaitNPipe` its 10 ms, as it competes with others for the pipe.
5. **Idle use, start and memory have budgets, held by tests.**
   They are far above what is measured, so that a loaded machine passes, and far below what a busy wait or a doubled footprint costs.
   `ci/measure_processes.py` prints the figures themselves.

## Alternatives

- **Timers that count the time asleep** (`CLOCK_BOOTTIME`): every timer would fire at once at waking, and programs written for machines that never slept do not expect that. The maintainer chose against it.
- **A message at a time change:** the PM Reference has none, and nobody needs one yet.

## Consequences

- Finding the local time looks at `/etc/localtime` each time (one `stat`).
- When the host's `TZ` is set, the time zone is fixed at the start, as for any Linux program.
- A sleep of the machine itself is not tested. The tests move the wall clock while `CLOCK_MONOTONIC` goes on, which is how a sleep looks to a program; that `CLOCK_MONOTONIC` stands still meanwhile is Linux's documented behaviour.
