# 0251. The text console and sockets: their errors, waits and promises

- **Status:** Accepted (2027-01-01)
- **Date:** 2027-01-01

## Context

The calls of VIOCALLS (50), KBDCALLS (18) and MOUCALLS (27) and those of the socket modules are stable from 1.0 on (ADR-0243).
ADR-0247 brought the kernel's calls to their pages, ADR-0249 and 0250 PM's. These are the last ones of the system itself.

IBM's pages list 444 pairs of a console call and an error, and 123 of a socket call and an error.

- **Of the console's pairs,** 114 cannot happen in Warpine: graphics modes (29), a session without a console (22), a busy keyboard (12) and extended sessions (51).
- **Another 78 are about a detached program.** Warpine gives none of them.

A probe and the code show these faults, the gravest first:

| What a program does | What happens today | What the page says |
|---|---|---|
| gives `VioGetMode` or `VioGetConfig` a record shorter than Warpine's | bytes behind the record are overwritten | as many bytes as `cb` says |
| calls `accept` on a datagram socket | it waits for ever | `SOCEOPNOTSUPP` |
| calls `recv` with `MSG_DONTWAIT` and there is no data | it waits for ever: the flag is dropped | `SOCEWOULDBLOCK` |
| reads one socket in two threads | the one that gets nothing waits in the host's call, where `so_cancel` does not reach it | it waits, and `so_cancel` ends it |
| asks for its socket error after another thread's call failed | it gets the other thread's | the current thread's last error |
| asks why a connection failed (`SO_ERROR`) | Linux's number (111) | the TCP/IP error |
| names a socket that is none | `SOCEBADF` | `SOCENOTSOCK` |
| gives `KbdCharIn` or `VioWrtTTY` a handle that is none | success, on the one keyboard or screen | `ERROR_KBD_INVALID_HANDLE`, `ERROR_VIO_INVALID_HANDLE` |
| gives `VioWrtTTY` a NULL string | success | `ERROR_VIO_INVALID_PARMS` |
| reads or writes the console from a detached program | text appears among its starter's output, a read of the keyboard ends the program | `ERROR_VIO_DETACHED`, `ERROR_KBD_DETACHED` |
| binds the keyboard to one handle (`KbdGetFocus`) | nothing: every handle keeps reading | the others wait or fail |

## Decision

### 1. One list of errors, tested

The calls join `targets/call_errors.toml`, by ADR-0247's rules: each error of the page is given, cannot happen, or is said to be unsaid; what Warpine adds is marked as its own.
Two samples, `console_errors` and `socket_errors`, provoke each one at both widths, and a debug build stops at an error the list lacks.
A socket call's error is what `sock_errno` gives after it, a name lookup's what `h_errno` gives.

### 2. The console checks what it is given

- **Handles:** a screen handle is 0 or a presentation space, a keyboard handle 0 or one of `KbdOpen`'s. Anything else is an error in every call.
- **Records with a length** (`VIOMODEINFO`, `VIOCONFIGINFO`, `KBDINFO` …): the call reads and writes `cb` bytes and no more, whole fields only, and says how many it wrote. A length of 2 asks for the largest size, where the page offers that.
- **Memory that cannot be read or written** is an error before anything has changed, no longer a shorter string or a blank.
- **`VioSetCurType`** takes percentages and widths, **`VioSetMode`** gives its page's errors, places the cursor and leaves the text.
- **Coordinates past the edge** stay the edge in the scrolls, as their remarks say.

### 3. A detached program has no console

The VIO, KBD and MOU calls answer `…_DETACHED` in a program started detached. `DosWrite` to its standard output still works.
OS/2 lets it show a pop-up. Warpine has no window for one: `VioPopUp` fails there with `ERROR_VIO_DETACHED`. A window of its own goes to the TODOs.
A program that only runs on streams is not detached, and keeps its screen in memory.

### 4. The keyboard belongs to one handle at a time

`KbdGetFocus` binds the keyboard to a handle; it waits, or fails with `ERROR_KBD_FOCUS_ALREADY_ACTIVE`, while another has it.
Without a bond handle 0 reads. A handle of `KbdOpen` needs the bond (`ERROR_KBD_FOCUS_REQUIRED`).
`KbdOpen` and `KbdClose` wait while another thread has it.
The bond is the process's, as each process has a keyboard stream of its own; it ends with the thread that made it.
`KbdCharIn`'s record gets its time stamp, today always 0.

### 5. Pop-ups and the screen lock

- During a pop-up only the calls its page names work; the others answer `ERROR_VIO_ILLEGAL_DURING_POPUP`.
- A second `VioPopUp` that is to wait does wait.
- Any thread of the process may end a screen lock (`VioScrUnLock`), as its page says.

### 6. Warpine waits, the host never does

Every host socket is non-blocking. Whether the program's socket blocks, and for how long (`SO_RCVTIMEO`, `SO_SNDTIMEO`), Warpine keeps itself.
Each call first tries, and waits only when the host says that it would block; then it tries again. So:

- a call that can never succeed says so at once;
- two threads can share a socket;
- every wait ends by a signal, by `so_cancel`, by `soclose` or with the process.

All socket modules, rxSock and `WrpIoSubmit` use this one way. `MSG_DONTWAIT` and `MSG_WAITALL` work and get their names in the SDK's header.

### 7. Socket errors belong to the thread

`sock_errno` and `h_errno` are kept for each thread, and only a failure sets them: a call that succeeds leaves them as they are.
`SO_ERROR` gives the program's numbers. A number that is no socket is `SOCENOTSOCK`; in a WE program it stays `EBADF`, as POSIX has it.
WE gets no `h_errno`: each of its lookups returns its error itself (RFC 3493).

### 8. What is not promised yet

`KbdSetCustXt` takes a table and does nothing with it, as its format is in no public source. It becomes provisional.
Any other call that cannot be brought to its page in this round does too, with the reason.

### The order of work

1. console: handles, records, memory; 2. detached programs, pop-ups, lock; 3. keyboard focus; 4. mouse;
5. sockets: waits; 6. sockets: errors by thread, numbers, addresses; 7. the lists and the two samples. Then the review and the documents.

## Considered

- **Keeping the lenient handles.** Programs with a wrong handle work today. But they fail on OS/2, and after 1.0 the leniency could not be taken back.
- **Letting the host block, with its own timeouts.** Less code, but a blocked host call cannot be ended from outside but by a signal to its thread, and `accept` has no flag not to wait.
- **A round each for console and sockets.** They share the list, the samples' form and the review. One round is enough.

## Consequences

- **Programs see other results** (named in the changelog):
  - console calls with a wrong handle, a NULL pointer or no console fail;
  - a handle of `KbdOpen` reads nothing without `KbdGetFocus`;
  - `sock_errno` is no longer 0 after a success: it means something only after a failure;
  - `SOCEBADF` becomes `SOCENOTSOCK` for 32-bit programs, and `SO_ERROR`'s number changes.
- A socket call that must wait makes one or two more host calls than today.
- `h_errno` for WE programs leaves the TODOs.

By the twelve factors (https://12factor.net/): every wait can be ended, so a program stops at once (factor IX); a detached program's output is its standard output and nothing else (factor XI).

**Warpine's choices (unverified):** `ERROR_VIO_DETACHED` from `VioPopUp`; the keyboard's bond held by the process and ended with its thread; the errors from a wrong mouse handle; the errors the lists mark as Warpine's own.

**Sources:** IBM's *Control Program Programming Reference*, *Programming Reference* and *TCP/IP Programming Reference* as HTML in komh/komh.github.io:
[KbdGetFocus](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/prcp/533_L2_KbdGetFocus.html),
[VioGetMode](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/prcp/664_L2_VioGetMode.html),
[VioPopUp](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/prcp/670_L2_VioPopUp.html),
[sock_errno](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/205_L2_sock_errno.html),
[so_cancel](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/204_L2_so_cancel.html),
[recv](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/193_L2_recv.html) and the other calls' pages;
the values of `MSG_*` from Open Watcom's `h/os2/sys/socket.h`.

## Addendum 2027-01-01: as built (round 9)

All eight decisions are built. `console_errors` and `socket_errors` show each error that a program can provoke at both widths; the others name a unit test.

**Made exact:**

- **The order of the checks:** the handle, then a program without a screen, then an open pop-up.
- **The keyboard's bond:** a thread that has bound one handle and reads handle 0 is refused (`ERROR_KBD_FOCUS_REQUIRED`), as is its second `KbdGetFocus`. Waiting, it would wait for itself. Another thread waits, as decided.
- **`VioModeUndo`'s reserved word** is `ERROR_VIO_BAD_RESERVE`, as its page says; its siblings' pages name other errors.
- **`VioShowBuf` before `VioGetBuf`** is ignored, as its page says. ADR-0135 made it an error.
- **A time limit** (`SO_RCVTIMEO`, `SO_SNDTIMEO`) holds for each wait, and not for `connect`.
- **`SO_LINGER`:** `soclose` waits in Warpine too, until the other side has what was sent, and only for a blocking socket, as BSD's.
- **Errors of the host without a number in `<nerrno.h>`** become the nearest one (`errno_to_soce`); what ICMP tells of an earlier packet may come from any call, and is listed once for all.
- **A call held to the list** in a debug build:
  a console call by its return code, a socket call by the error it set for `sock_errno` or `h_errno`, and `getaddrinfo` and `getnameinfo` by their answer.
  A call cut short by the process's end is not looked at.

**Found while the samples were written, and repaired:**

- `readv` and `writev` left their `iovec`s as they were. Their pages have them move on, as `sendmsg` and `recvmsg` do.
  They now take 16 MB a call instead of 64 KB (Warpine's own limit).
- A name server at whose address nobody listens was waited for in full.
- `SO_RCVLOWAT` counted only what the host still held, so that a receive could wait for bytes it had taken already.
- `KbdOpen` took longer with every handle; opening all of them took minutes.

**Left open** (`doc/TODOs.md`): a window for a detached program's pop-up; `DosExecPgm` during a pop-up, which the page forbids without naming an error; `KbdSetCustXt`'s table.

**The key record a child's relay reads** (ADR-0014) is 12 bytes, as it carries the key's time.

**Warpine's choices (unverified)** are in `doc/unverified.md`, *Text console, its handles and states* and *Sockets' waits*.
