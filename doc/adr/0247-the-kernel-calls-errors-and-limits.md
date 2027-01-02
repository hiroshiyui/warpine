# 0247. The kernel calls: their errors, limits and promises

- **Status:** Accepted
- **Date:** 2026-12-28

## Context

ADR-0243 promises that a stable call keeps its behaviour, errors included.
The kernel calls (DOSCALLS, QUECALLS, NLS, MSG) were read against IBM's *Control Program Programming Guide and Reference* and its addendum ([source](../sources.md)), call by call.
183 of the 195 are described there. The reading compared 858 pairs of a call and an error its page lists:

| Warpine today | Pairs |
|---|---|
| answers as the page says | 405 |
| does something else: another error, success, or no check | 258 |
| cannot get there (no floppy disk, no table that runs out, …) | 149 |
| the page names the error, but not when | 46 |

The reading of the code also found behaviour that differs. The gravest:

- **Data can be lost or spoiled.**
  - `DosSetFileLocks` has its two flag bits swapped: who asks for a shared lock gets an exclusive one, and an atomic exclusive one becomes shared.
  - `DosCopy` ignores its options, replaces what it should not, appends nothing, and leaves half a file when it fails.
  - The sharing modes of `DosOpen` hold only within one process: two programs can write a file that each opened for itself alone. Deleting, moving and copying ignore them altogether.
  - `DosListIO` goes on after a failed entry, although the list is ordered.
  - `DosWrite` reports success for a part of the data when the disk is full. `DosResetBuffer` does not wait for the disk.
- **A program waits for ever, or misses what it waits for.**
  - `DosDisConnectNPipe` hangs while another thread is blocked writing; a `DosRead` of a pipe goes on when its handle is closed; reading a pipe's write end never ends.
  - `DosReadQueue` never posts the semaphore a program gives it.
  - A post of a `DCE_AUTORESET` semaphore releases one waiting thread, not all.
- **Success for nothing done:** `DosSetPriority`, `DosError`, `DosShutdown`, `DosFSCtl`, `DosCancelLockRequest`; `DosOpen` drops the attributes and the size of a new file; `DosSetMem` outside the program's blocks.
- **Too narrow:** `DosExecPgm` does not search PATH, and a child gets its parent's pipes but not its files. `DosFreeModule` unloads a DLL the program itself imports.

## Decision

### 1. One list of errors, that is tested

`targets/call_errors.toml` says for each described kernel call what becomes of each error on its page:

| Entry | Meaning | Held by |
|---|---|---|
| `answers` | when the call gives it | a test, named or by the sample below |
| `never` | why it cannot happen here | the reason |
| `unsaid` | the page names no case; what Warpine does | the reason |
| `own` | an error the page does not list, and when Warpine gives it | a test, marked unverified |

- **The sample `kernel_errors`** provokes every error that a program can provoke, at both widths, and prints a line for each.
  The integration test compares the lines with the list: an error without a line fails, and so does a line without an entry.
- **Errors a program cannot provoke** (a full disk, a host error) name the unit test that does.
- **Debug builds check each answer:** a stable kernel call that returns an error its entry does not have is reported, and fails the integration tests. So the list stays complete.
- **The manual's tables are made from the list.** Rounds 7 to 9 use the same list for their calls.

A stable call that does not fit the list is marked provisional (the plan's rule for rounds 6 to 9).

### 2. Which source wins

- **The page of the call** over what Warpine does today, also where a sample or a test has fixed the present answer.
- **The addendum over the older book,** as the later one.
- **A page that contradicts itself:** the remarks over the bare list, since they describe the case. Each such choice is in the list as unverified.
- **A failed call changes nothing** (ADR-0193) also where the page is silent.

### 3. Files

- **Sharing modes hold for the whole computer.** Each open file takes locks of the host's kernel on bytes far past any file's end, which say how it is used and what it denies others.
  They hold between sessions and packages, go to a child with the handle, and vanish when a process dies.
  On a host file system without such locks they hold within a process, as today.
- **A file that is open** is not deleted, moved or replaced: `ERROR_SHARING_VIOLATION`.
- **Children inherit files** as they inherit pipes, with a common position, unless `OPEN_FLAGS_NOINHERIT` was given.
- **`DosCopy` as described:** `DCPY_EXISTING`, `DCPY_APPEND` and `DCPY_FAILEAS`, folders with all they contain, dates and attributes. A copy that fails removes what it made, or sets an appended file back to its size.
- **`DosOpen`** gives a new file its size and attributes, checks its flags, and forgets the EAs of a file it replaces.
- **`DosWrite` on a full disk:** `ERROR_DISK_FULL`, nothing counted, size and position as before. `DosResetBuffer` and `OPEN_FLAGS_WRITE_THROUGH` wait for the disk.
- **The locks:** the flag bits set right, a waiting request can be cancelled, `DosSetFileSize` respects a locked range.
- **Pipes count as handles,** with `ERROR_TOO_MANY_OPEN_FILES`.

### 4. Names

- **Too long:** a part over 254 bytes in the program's codepage, or longer than the host can store; or a whole path over 260 bytes with its end (`CCHMAXPATH`). `ERROR_FILENAME_EXCED_RANGE` in every call that takes a path.
- **Not allowed in a new name:**
  control characters, `* ? < > | "`, and the names of devices, also those Warpine does not have (`PRN`, `AUX`, `COM1` … `COM4`, `LPT1` … `LPT3`).
  Dots and spaces at the end are dropped. An existing host file with such a name can still be opened.
- **`DosCopy` to a device** writes to it.
- **A host name the program cannot write** (Chinese in codepage 437, bytes that are no UTF-8, a name that is not allowed) is shown under a **stand-in name** that opens it:
  what can be written, `_` for the rest, then `~` and four characters made from the whole name, before the extension.
  `報告2026.TXT` is seen as `__2026~Z17S.TXT`. It is always the same for the same name, and never hides a real file of that name.
  Today such a file shows `?`, cannot be opened, and a new file may appear beside it.
  A program that uses UTF-8 sees the real name. This is no 8.3 alias; names that can be written have none.
- **Wildcards and `DosEditName`** follow the rules on the latter's page, for `COPY` and `REN` too.

### 5. Programs, threads and sessions

- **`DosExecPgm`** searches PATH, and looks at the file before it starts it: a DLL, a DOS or Windows program, a file with link errors each get their own error.
- **`DosStartSession`, `DosStopSession`, `DosSelectSession` and `DosSetSession`** are built.
  Session ids are those of the Window List. Related sessions end with their parent, and the termination queue is written.
  The desktop server keeps the bonds and who may come to the front.
  `SSF_TRACEOPT_*` is refused while `DosDebug` is a stub.
- **`DosSetPriority`** checks everything, and keeps class and level: a new thread and a child inherit them, and the thread's information block shows them.
  It does not change how the host schedules, and the manual says so. The host lets an ordinary user only lower a priority, never raise it again.
- **`DosError`** keeps its two switches for the process.
  That for exceptions decides whether the crash window appears, beside the user's own setting; the crash report is written in any case.
  Warpine has no hard-error windows, so the other one is only kept.
- **`DosKillProcess`** ends any program of the login's session, not only a child; a program in a package only those of its package, a confined one only its descendants.
- **`DosKillThread`** of thread 1 ends the process. An exit routine owns the semaphores the process owned.
- **WE programs** get the six large-file calls and `DosDumpProcess`, and their crash report shows R8 to R15 and the last calls.

### 6. Memory and modules

- **`DosSubSetMem` with `DOSSUB_SPARSE_OBJ`** commits pages as they are given out.
- **`DosSetMem` and `DosQueryMem`** answer with an error outside the program's memory. Shared memory asked for without `PAG_COMMIT` is not committed.
- **`DosFreeModule`** frees only what `DosLoadModule` loaded, counted for built-in modules too. A full path loads that very file.
- **`DosLoadModule`** gives the documented error for each reason, and the name of the module that failed.

### 7. Semaphores, pipes, queues, languages, messages

- **`DCE_AUTORESET`** releases every thread that waits, **`DCE_POSTONE`** one; both reset at once. A post that nobody waits for stays until the next wait (unverified: the page is silent, and the opposite loses it).
- **Closing or disconnecting a pipe** wakes who reads or writes it, with `ERROR_BROKEN_PIPE`, or `ERROR_INVALID_HANDLE` when the handle itself was closed.
- **A write that must not wait** never sends part of a message.
- **Queues** post the semaphore of `DosReadQueue` and `DosPeekQueue`, from another process too. A priority over 15 counts as 15.
- **Unknown countries and codepages** are refused with their errors. `DosQueryCtryInfo` keeps accepting 40 bytes, for old programs.
- **`DosQueryMessageCP`** reads the file. `DosPutMessage` wraps at words.

### 8. What stays provisional

`DosDevIOCtl`, `DosFSCtl`, `DosShutdown`, `DosQuerySysState`, `DosDebug` and `DOS16REQUESTVDD`.
None of them says "done" any more when nothing was: they check their handle, then answer `ERROR_INVALID_FUNCTION`. `FSCTL_MAX_EASIZE` is answered.
The five kernel calls without a prototype (`DosQueryFileMode16`, `DosRawReadNPipe`, `DosRawWriteNPipe`, `DosFlatToSel`, `DosSelToFlat`) are no longer marked stable: the reference does not describe them.

### 9. Three rounds instead of one

This is about three times what one round and one review can hold. In this order, each with its own review, push and report:

| Round | Content |
|---|---|
| **6** | the list and its test; files and names (1 to 4), the large-file calls for WE |
| **6b** | programs, threads, sessions, memory and modules (5, 6) |
| **6c** | semaphores, pipes, queues, languages, messages (7), and the list complete |

By the twelve factors (https://12factor.net/): processes share nothing of their own, and what they share is in a service that outlives them (factor VI), here the host's kernel; it leaves nothing behind when one dies (factor IX).

## Considered

- **Changing only the grave cases, and writing down today's answers for the rest:** less work, but 1.0 would promise 258 answers that contradict the only public description.
- **A table of open files in the session's shared memory:** it would not reach other sessions, and a killed process leaves its entries.
- **Leaving out host files whose name cannot be written:** simpler, but a folder that looks empty then cannot be deleted, and a backup made by such a program lacks files without a word.
- **The host's `nice` for `DosSetPriority`:** a thread that lowered itself for a moment would stay slow for good, and slow down others while it holds one of Warpine's locks.
- **One round for all:** see decision 9.

## Consequences

- **Some programs will hear an error where they heard none.** That is the point of doing it before 1.0; the changelog lists each changed answer.
- **A child keeps its parent's files open,** as on OS/2: a file the parent closed stays in use until the child ends.
- Samples and tests that have fixed today's answers change with the calls. The abuse test (ADR-0244) runs over all of it.
- The desktop protocol stays as it is: the Window List already carries session numbers (addendum, round 6b).
- Rounds 7 to 9 have a list to fill instead of a method to invent.

**Warpine's choices (unverified):** the stand-in names, the reserved device names, what a post without a waiter does, the scope of `DosKillProcess`, that priorities do not reach the host, and every `unsaid` and `own` entry of the list.

## Addendum 2026-12-29: files and names (round six)

Built: decisions 1 to 4 for the calls on files, 8, and the six large-file calls for WE.

- **The list** has 65 calls. `like = "Call"` gives a call the errors of another (the `L` and `DosProtect` forms), and `[every call]` holds what is true of all.
  An entry that a unit test holds names it: `answers (test): when`. `kernel_errors` shows 225 lines at each width.
- **Found by writing it:** `DosOpenL` with a size the disk has no room for succeeded.
  A path on a drive that is not there was `ERROR_INVALID_DRIVE`, which is on the pages of calls that take a drive's number only: it is `ERROR_PATH_NOT_FOUND`.
  `DosWrite` wrote a zero for a buffer at address 0.
- **A program in debug builds ends** at an answer the list does not have, for the calls that are in it.
- `ERROR_EA_VALUE_UNSUPPORTABLE` (on `DosCreateDir`'s page) has no public number, so it is not in the list.
- **Names:** `:` and the separators are refused in new names too.
- **Range locks count when a file is emptied or copied:** a replacing `DosOpen` and `DosCopy` answer `ERROR_LOCK_VIOLATION` (own), and CMD's redirections ask for locks and sharing modes and carry a writer's marks.

Left for 6b: `DosStartSession`'s `InheritOpt`. For 6c: `DosResetBuffer` on a named pipe, which the page has wait for the reader; closing a pipe under a waiting read; the rest of the list, after which a test asks for every described call.

**Warpine's choices (unverified):** `doc/unverified.md`, *Files and names*.

## Addendum 2026-12-29: programs, threads, sessions, memory and modules (round 6b)

Built: decisions 5 and 6, and `DosStartSession`'s `InheritOpt`. The list has 127 calls.

- **Sessions** are in `loader/sessions.rs`. A session is what the Window List shows, and its number the one there.
  Its relation to its parent is held by the parent process:
  what other processes must know of it (who descends from whom, whom the user may choose) is a table in the login session's directory, and a dead process's lines are passed over (factor IX).
  The host ends a related session with the process that made it, also after a `SIGKILL`.
- **Memory:** the table of shared blocks has format 3, which names the committed pages of each block (ADR-0049).
- **Programs:** where they are found and what their headers say is one module, `loader/program_file.rs`, for the four ways to start or ask about one.
- **Signals to a program that was just started** ended it, as it had no handlers yet. The sender waits until it has, up to 10 seconds.
- **A WE program's fault** ends it with `TC_EXCEPTION`, as a 32-bit one's; ADR-0180 had `TC_TRAP`, which the reference gives to 16-bit programs.
- **Found on the way:**
  - a WE program's window changes reached the desktop only when the user touched the window (ADR-0108);
  - `CMD.EXE` waiting for a command did not end when it was asked to;
  - a WE program's crash report lacked half of its registers and all its calls.
  - a program without an exit list that was ended told its parent of a normal end;
  - a tree's end did not reach a child started with `EXEC_SYNC`;
  - a package's program got no priority, flag or signal, and ended without its exit list (ADR-0200).
- **`ERROR_SMG_START_IN_BACKGROUND`** is a warning: the session runs.

Left for 6c: what decision 7 names, and the list complete.
Left out: tracing a session, which is for `DosDebug`; the icon of a text program's window.

**Warpine's choices (unverified):** `doc/unverified.md`, *Memory and modules*, *Finding and starting programs*, *Threads and the ends of programs* and *Sessions*.

## Addendum 2026-12-29: semaphores, pipes, queues, languages and messages (round 6c)

Built: decision 7. The list has every stable call of the kernel, and a test holds it against the marks: a new call cannot be left out.

- **Events that reset themselves:** who waits is counted, in the session's segment too (its version is 7). A pass that nobody took, because its thread left or died, goes back to the count.
- **Queues:** the reader's semaphore is posted by the owner's process, whoever writes.
- **Pipes:** an end that closes with data unread says so to the other one, by a frame or by the host's own error. A waiting call looks whether its end still has a handle.
- **Languages:** a country and a codepage are looked up apart (ADR-0233).
- **Messages:** ADR-0105's addendum.
- **Exceptions:** a raise that nobody handles has the default action, at both widths.
- **Found on the way:**
  - `DosOpen` of a pipe returned a moment before the server's end was connected;
  - a write that must not wait sent a part of a message and then waited;
  - `DosRaiseException` of a WE program read a report at a page that is not there as zeros;
  - `DosDisConnectNPipe` hung while another thread waited to write.

Left out, in `doc/TODOs.md`:
- **`DosResetBuffer` on a named pipe,** which should wait for the reader.
  A frame that reports what was read would lie unread in the socket of a writer that closes, and the host then reports data lost.
  It needs a counter that both ends share.
- **A queue made again under its name** is reached through another process's old handle.

**Warpine's choices (unverified):** `doc/unverified.md`, *Semaphores*, *Reading a queue*, *Named pipes*, *REXX streams, PARSE, WPS handles, NLS, codepages* and *The SDK and its tools*.

## Addendum 2027-01-02: what was left out of round 6c

- **`DosResetBuffer` on a named pipe** waits for the reader. Both ends share a counter of unread frames: the position of an empty memory file, which a relative seek changes in one step, so that nothing is mapped.
- **Each queue has a number** that its owner gives once. Another process's handle keeps it, so it does not reach a new queue of the same name.
- **A read of memory the program does not have** fails at any length, page by page as writes do.
- **A shared block got several times** stays held once: IBM's pages disagree, and counting would leak the block of every DDE message.

## Addendum (2027-01-02): Warpine's own calls and Unicode's

A module by module look before the freeze found stable calls that no list held: those of `WARPINE.DLL`, and the stable ones of UCONV and LIBUNI.
They are in `targets/call_errors.toml` now, Warpine's own beside the kernel's, Unicode's as a kind of their own (`[every ULS call]`), and `kernel_errors` shows both. No stable call is without its list (`table_checks.rs` holds it).
Three answers of UCONV were not those of its pages, and changed.
