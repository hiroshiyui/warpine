# ADR-0183: Socket numbers from 1, the lowest free first, so BSD bit masks can hold them; `bsdselect`

- **Status:** Accepted (2026-12-10); implemented (2026-12-10):
  `SocketManager::alloc` (the lowest free number from `FIRST_SOCKET`, `None` past `MAXSOCKETS` with `SOCEMFILE`), `bsdselect` at SO32DLL 32 (`so_bsdselect`, `read_bsd_mask` / `write_bsd_mask`), `samples/socket_test` (small numbers, reuse, `bsdselect`).
  TCPIP32.32 stays the count-and-array `select`, which IBM's 4.21 reference documents (ADR-0182 addendum)
- **Date:** 2026-12-10
- **Supersedes:** ADR-0041's numbering (sockets from `0xA000`); its `fd_set` reading stands.
- **Sources:**
  - Open Watcom's `h/os2/types.h`: `MAXSOCKETS` 32768, `BSDMAXSOCKETS` 2048.
  - bitwiseworks libc, [`doc/ReleaseNotes.os2`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/doc/ReleaseNotes.os2) and [`src/emx/include/sys/select.h`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/include/sys/select.h):
    `bsdselect` and its bit mask.
  - POSIX.1-2017's [`socket`](https://pubs.opengroup.org/onlinepubs/9699919799/functions/socket.html) and [`open`](https://pubs.opengroup.org/onlinepubs/9699919799/functions/open.html) (the lowest free descriptor rule, which TCPIP64's callers expect).

## Context

- **Warpine numbers sockets from `0xA000`** (ADR-0041), to keep them apart from file handles.
  They live in their own table (`SocketManager`), and nothing tells a socket from a file by its number (checked 2026-12-10:
  `0xA000` appears only as the first number).
- **Bit masks cannot hold such numbers.**
  SO32DLL's `bsdselect` (32) takes a bit mask of `nfds` bits, as libc's programs pass it, and that cannot hold a socket numbered 40960.
  So `bsdselect` is not provided (`doc/TODOs.md`). TCPIP32's 32 (ADR-0182) may need the same, for libc's callers.
- **OS/2's TCP/IP numbered sockets from small values**, below `MAXSOCKETS`; `BSDMAXSOCKETS` (2048) is the most a BSD mask holds.
- **WE programs (TCPIP64) expect POSIX numbering.** POSIX code often sizes tables by descriptor number, or uses `FD_SETSIZE`-style masks.

## Decision

1. **Sockets are numbered from 1, the lowest free number first**, below `MAXSOCKETS` (32768); `socket` fails with `SOCEMFILE` beyond it.
   - 0 is left unused, because programs test `if (s)` (unverified: OS/2's first number is not documented).
   - The same table serves SO32DLL, TCP32DLL, TCPIP32 and TCPIP64, so a number means the same socket in each.
2. **A closed number is reused for the next socket**, as POSIX's descriptors are. ADR-0041's ever-growing numbers made a stale number fail with `SOCENOTSOCK`; now it may reach a new socket, as on any BSD stack.
3. **`bsdselect` (SO32DLL 32) is provided:**
   - three bit masks of `nfds` bits (`nfds` capped at `BSDMAXSOCKETS`, else `SOCEINVAL`), read and written in `ceil(nfds / 32)` 32-bit words;
   - each set bit must name an open socket, else `SOCENOTSOCK`;
   - the same `poll(2)` wait as `select` (ADR-0041), its interruption and its timeout included.
4. **What gets renumbered:** the tests and samples that expect `0xA000`, rxSock's socket numbers (now small), and the API trace (no change: numbers are printed as numbers).

## Consequences

- libc-built programs (LIBCn's tools, ports) can `select` through `bsdselect`. A bit mask holds every socket of a process with fewer than 2048 open.
- Socket numbers look like OS/2's and like POSIX descriptors. A stale number can reach a reused socket, as everywhere else.
- **Warpine's own (unverified):**
  - starting at 1;
  - reuse of the lowest free number;
  - `bsdselect`'s word size and its checks.
- **Tests:**
  - numbering and reuse (unit);
  - `bsdselect` with a socket made, closed and made again (sample, with ok/FAIL lines);
  - every existing socket test unchanged but for the numbers.
