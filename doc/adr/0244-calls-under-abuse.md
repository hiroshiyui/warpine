# 0244. The calls under abuse

- **Status:** Accepted
- **Date:** 2026-12-28

## Context

ADR-0243 promises 1,029 calls to programs, and its rule 6 keeps the promise only for calls that are robust and sound. Nothing tests that for all of them:

- The samples call as programs should. A wrong argument is tried where somebody thought of it.
- The fuzz targets (ADR-0112) try files, messages and tables, never the calls themselves.
- One test aims every kernel call's output at memory it cannot write (ADR-0193 rule 6), in a unit test, on one thread, without a virtual machine. Another holds TCPIP64 to pointers that are no memory.
- `we_places` makes most of WE's calls, all with right arguments.
- Debug builds check the kernel's and the window manager's tables after each call (ADR-0191, 0193). They find only what a program provokes, and no program provokes much.

What is wrong shows late: the review of 0.8.0 found by reading that a drag's memory stayed when its window went first.

Three things are there to build on: the SDK's headers, which say what each argument is (the generator of WE's call table reads them); `we_places`, a program made from that table; and the checks of debug builds.

## Decision

### 1. A program that misuses every stable call

`samples/api_abuse`, built for both widths from one source. Its table of calls is generated from the SDK's headers:
for each argument whether it is a number, a size, flags, a string, a structure, a buffer, or a handle and of which kind.
A test fails when a stable call is neither in the table nor on the list of those not made (rule 5).
The provisional calls may join later; they have no promise yet.

### 2. What is wrong about a call

A call whose arguments are all wrong fails at the first check. So **most arguments are right and one or two are wrong**:

| Argument | Wrong values |
|---|---|
| pointer | null; no memory; memory that was freed; read-only; the program's code; the last bytes before a page that is none; Warpine's own areas; not aligned; for WE also past 4 GB and past what an address can be |
| size, count | 0, 1, one less and one more than right, the largest signed and unsigned number |
| handle | closed; of another kind; another program's; one never given |
| flags | each bit alone, all, and bits without a meaning |
| string | empty, very long, without an end, with characters names cannot have |
| structure | a wrong size field, and any field as above |

### 3. Five ways to run

1. **`single`**: each call with right arguments, then with each wrong value in each argument. The same every time.
2. **`random`**: a long sequence of calls in any order, from a number that starts it (the seed). Handles that calls give are used, and closed, by later ones.
3. **`threads`**: the same from four threads at once, on the same handles.
4. **`full`**: tables, memory and handles are used up first, then `random` runs.
5. **`killed`**: `random` in a child, ended at a random moment by `DosKillProcess` or by the host's `SIGKILL`.

A seed and a step number name one call for ever, so a failure can be run again: `api_abuse random SEED [FROM TO]`. Before each call the program writes down which one it makes.

### 4. When it has failed

- **Warpine crashed:** a panic, or an end that is not the program's own. A wrong pointer may give an error or an exception in the program, as on OS/2; both are right.
- **It hangs:** a call that is not known to wait takes longer than ten seconds. Those that wait get a time limit, or are woken by another thread.
- **Its tables are wrong:** the checks of debug builds.
- **A call that failed changed something.** New in debug builds: when a kernel call returns an error and no other thread runs, the numbers of the entries in the kernel's tables are what they were.
- **Something is left over** when the program is gone: a process, shared memory, a semaphore, queue, pipe, window, file in the runtime folder. They are counted before and after.
- **Another program was harmed.**
  A witness, a well-behaved program in the same session, does the same work all the time (files, a queue, shared memory, a semaphore, a window, messages, the clipboard) and checks each result.
  What the public API lets a program do to others, such as emptying the clipboard, is no harm.
- **It takes more and more memory:** the long run compares Warpine's memory after the first and the last tenth.

What is **not** judged here is which error a call gives. Rounds 6 to 9 of the plan check that against the references, call by call.

### 5. What it must not do

It runs in a session of its own, with a scratch drive C, the usual sandbox and a small limit of memory and processes.

- **Not made,** each with its reason in the generator: calls that end the program or the session, and those that would leave it (the host's notifications, starting the host's programs).
- **Made with bounds:** ending a process only for its own children, starting only itself, sockets only to this machine, sleeping and playing sounds only for milliseconds.

### 6. Where it runs

- **In every push and CI run:** `single`, and the other four with fixed seeds, at both widths: about a minute in all. More would make every push slower for luck.
- **Weekly, with the fuzzing:** new seeds for as long as a fuzz target gets. The seed is in the log.
- **A seed that found a bug** is kept in `tests/abuse_seeds.txt` and run in every push from then on, beside the bug's own unit test.

### 7. What it finds is fixed

Each bug in a commit of its own, with a test that failed before. A call that cannot be made robust in this round is marked provisional with the reason (ADR-0243 rule 6), not left out of the test silently.

The order is the kernel with its queues, then the text console and sockets, then PM and the rest. If PM's findings are more than one round holds, they become round 3b, and its calls stay on a list that the test prints.

By the twelve factors (https://12factor.net/): the test runs the same program in CI as on a developer's machine (factor X), and a program may be ended at any moment without harm (factor IX).

## Considered

- **Calling the handlers from a host test,** without a virtual machine: fast, and the kernel's rule 6 test does so.
  But waits, callbacks into the program, exceptions, several processes and a sudden end, where most is suspected, are not there. That test stays.
- **A coverage-guided fuzzer (libFuzzer):** it would find paths that chance does not.
  It needs the handlers in one process that can be begun anew thousands of times a second; the loader with its virtual machine cannot (ADR-0112).
  If the weekly run stops finding anything, it is worth another look.
- **Syzkaller:** made for this, for kernels. Its descriptions of calls would repeat the SDK's headers, and it is a large dependency in Go.
- **Release builds:** they lack the checks of the tables. The weekly run makes one pass with one, for its different timing.

## Consequences

- Every new stable call is misused from its first day, or says why not.
- CI takes about a minute longer in two of its jobs.
- Rounds 6 to 9 have their measure: a stable call passes this test at both widths.
- A pass is no proof. It says that these values and seeds did no harm.

**Warpine's choices (unverified):** all of it. OS/2's own DLLs end a program that passes them a bad pointer with an access violation in many places where Warpine returns an error; the references do not say which calls do which.

**Sources:** own design; the idea of right and wrong values mixed is that of syzkaller, https://github.com/google/syzkaller. The Twelve-Factor App, https://12factor.net/.

## Addendum (2026-12-28): round three, as built

`samples/api_abuse` makes every stable call at both widths, but the few listed with a reason (`NOT_MADE` in `src/bin/gen_api/abuse.rs`, `SKIP` in the sample's `hints.inc`:
calls that end the program, or wait for a hand on the mouse) and the 34 without a prototype. PM's part fitted into the round, so there is no round 3b.

- **Two programs a width:** one that imports PMWIN has no text screen, so PM's calls have a program of their own (`api_abuse_pm*.exe`).
- **The sockets' calls** run in a network namespace with the loopback alone: nothing they send leaves the machine. Where a host allows none they are skipped; CI requires it.
- **Killed by the host** (`SIGKILL`) is a way of its own beside `DosKillProcess`: nothing of Warpine's can clean up then, and what is left is found by the next program or the last one out.
- **What counts as a failure, beside rule 4:** a program's own memory above 1 GB; in the weekly run, memory that grows by more than 100 MB between the second and the last quarter of a minute of calls.
- **A failed kernel call changes nothing** is checked in debug builds only where one thread runs, against the tables of handles, memory, files, queues and semaphores (`loader/table_checks.rs`).
  Its list of exceptions is short: `DosFindFirst` gives a handle with `ERROR_EAS_DIDNT_FIT`, as documented.
- **Time:** about 70 seconds for all in a push on twelve cores. The weekly run is `ci/run.sh abuse`: ten new seeds of each kind, the long runs, and a pass with a release build.

### What it found

Nineteen fixes, each in a commit of its own with its test. The kinds that are likely to come again:

- **Checked under one lock, used under the next.** Another thread destroys the window in between (windows made under a parent that is gone).
- **Waiting for a thread under a lock it needs** (the end of a program with a timer just due).
- **"Cannot look" taken for "is not there".** A process without a free descriptor judged the others dead and let go of what they held.
- **Memory the program does not have.** A call read or wrote on through reserved and free memory where the program itself would trap.
- **Arithmetic on coordinates** in the desktop server, where one program's number ends the desktop for all.
- **A program that leaves by `longjmp`.** Its calls were never ended; after 512 no window procedure was called any more (ADR-0110 addendum).
- **Closing what another thread waits on:** a socket, or a named pipe's last handle.

The review of the round added:
a WE program's `OBJ_ANY` memory is held to the same rule, the records' reserve is never given to the program, a REXX program ends when its handler is left, and two locks taken in either order by `gethostbyname` and `inet_ntoa` are no longer held together.

### Left open

- **Messages to controls** with wrong parameters were not made (until 2027-01-02: the addendum below).
- **Which error a call gives** is not judged (rounds six to nine).
- Reads of less than 64 KB from memory the program does not have gave old bytes or zeros instead of failing (until 2027-01-02: now a read of any length fails).

**Warpine's choices (unverified):**
`soclose` ends the calls waiting on the socket with `SOCEBADF`; the close of a pipe's last handle ends `DosConnectNPipe` with `ERROR_BAD_PIPE`; an interrupted `DosCopy` is `ERROR_INTERRUPT`;
`WinProcessDlg` refuses another thread's dialog, and the file and font dialogs a parent or owner that is no window, with `PMERR_INVALID_HWND`; an exception's records have 64 KB of the program's memory in reserve.

## Addendum: messages (2027-01-02)

Each message Warpine has is sent with wrong parameters too, to each kind of window that takes it: about 300 messages, 34 of them to every kind.

- **A table by hand,** `messages.inc`: the headers say what a call's arguments are, but a message's are only on its page. A test holds the table against `targets/pm_messages.toml`, so a message Warpine gets later is missing until it has its row.
- **A message is a call** to the rest of the program: its parameters are made, replaced and recorded alike. In any order, one in four is posted.
- **What it found:** an item put into a menu with a text at no memory was accepted, without one; `(MPARAM)LIT_END` in a WE program, a number below 0 widened to 64 bits, was refused; a control told its owner of something after another thread had ended it.
