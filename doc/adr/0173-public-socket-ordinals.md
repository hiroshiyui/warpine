# ADR-0173: SO32DLL and TCP32DLL at TCP/IP 4.0's public ordinals; `os2_select`

- **Status:** Accepted, implemented 2026-12-09; `bsdselect` and small socket numbers by ADR-0183, TCPIP32 by ADR-0182 (2026-12-10)
- **Date:** 2026-12-09
- **Supersedes:** the ordinals of ADR-0041 (SO32DLL / TCP32DLL 1–45) and those ADR-0123 gave these two modules (SO32DLL 50–52, TCP32DLL 50–89)
- **Sources:**
  - bitwiseworks libc, [`src/emx/src/libsocket/socket_tcpipv4.imp`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/libsocket/socket_tcpipv4.imp) ("so32dll.imp" and "tcp32dll.imp", made by `emximp`):
    every SO32DLL and TCP32DLL export of TCP/IP 4.0 by name and ordinal; and [`socket.imp`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/libsocket/socket.imp), the same for TCP/IP 4.21's TCPIP32.DLL.
  - Open Watcom's `lib386/os2/tcpip32.lib` (vendored, ADR-0066): TCPIP32's imports, whose socket calls 1–32 have the numbers the 4.0 list gives SO32DLL, and whose utility routines are TCP32DLL's plus 100.
  - IBM, *TCP/IP Programming Reference* (Toolkit 4.5), [`os2_select()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/190_L2_os2_select.html).

## Context

ADR-0041 and ADR-0123 numbered SO32DLL and TCP32DLL Warpine's own way, as no public list was known. Programs built with Warpine's tools link by name, so the numbers mattered only to programs built elsewhere, and those could not run.

`doc/TODOs.md` named bitwiseworks libc's import lists as the source of `os2_select`'s and `bsdselect`'s ordinals. These lists give every export of both modules.
Open Watcom's own `tcpip32.lib` agrees with them:
TCPIP32.DLL keeps SO32DLL's numbers for the socket calls (accept 1 … bsdselect 32) and TCP32DLL's, plus 100, for the utility routines.
Two independent public sources agree, so ADR-0123's rule applies: public ordinals always.

The public numbers clash with Warpine's own (`recvfrom` was 12, the public `os2_select`). TCP32DLL also exports none of the socket calls that Warpine had copied into it: its 1 is `settimeofday`, not `accept`.

## Decision

- **SO32DLL takes TCP/IP 4.0's numbers.**
  These are `accept` 1, `bind` 2, `connect` 3, `gethostid` 4, `getpeername` 5, `getsockname` 6, `getsockopt` 7, `ioctl` 8, `listen` 9, `recv` 10, `recvfrom` 11, `os2_select` 12, `send` 13, `sendto` 14, `setsockopt` 15, `socket` 16, `soclose` 17, `sock_errno` 20, `readv` 23, `writev` 24, `shutdown` 25, `sock_init` 26 and `psock_errno` 30.
- **TCP32DLL takes TCP/IP 4.0's numbers** for every utility routine Warpine has.
  These are `lswap` 3, `bswap` 4, `inet_*` 5–10, `gethostbyname` 11, `gethostbyaddr` 12, the network, protocol, service and host databases 13–30, `dn_expand` / `dn_comp` / `dn_skipname` 31–33, `_getshort` / `_getlong` / `putshort` / `putlong` 35–38, `res_init` / `res_mkquery` / `res_send` 39–41, `gethostname` 44, `tcp_h_errno` 51, and `res_search` / `res_query` / `res_querydomain` 52–54.
- **Calls are moved to the module that exports them.** The host and service lookups and `gethostname` leave SO32DLL; the socket calls leave TCP32DLL.
- **Warpine's own numbers start at 100 in both modules**, for calls no public list has:
  - SO32DLL 100, `select`: the count-and-array `fd_set` of Open Watcom's headers (ADR-0041), which the SDK declares. TCP/IP 4.0's 32 is `bsdselect`, a BSD bit mask: a different call.
  - TCP32DLL 100–103: `htonl`, `htons`, `ntohl`, `ntohs`.
- **`os2_select` (SO32DLL 12) follows the TCP/IP Programming Reference.**
  - `s` holds `noreads` socket numbers to check for reading, then `nowrites` for writing, then `noexcepts` for out-of-band data.
  - `timeout` is in milliseconds: 0 does not wait, -1 waits until a socket is ready.
  - The result is the number of ready sockets, 0 after the timeout. When it is above 0, every number that was not ready is set to -1.
  - A signal interrupts the wait with `SOCEINTR`.
  - It shares `select`'s wait on poll(2) (`wait_for_sockets`).
- **Warpine's own choices for `os2_select`** (unverified):
  - a negative count, a timeout below -1, or more than 2048 sockets in all is `SOCEINVAL` (2048 is TCP/IP 4.0's BSD `FD_SETSIZE`);
  - a number that is no open socket is `SOCENOTSOCK`, a -1 left from an earlier call included;
  - a NULL array with a count is `SOCEFAULT`;
  - a timeout leaves the array as it was.

## Consequences

- A program built with IBM's TCP/IP 4.0 toolkit that imports SO32DLL or TCP32DLL by ordinal reaches the right call.
- Programs built with Warpine's tools must be relinked: an executable linked before this change imports the old numbers. The SDK declares the same names, so a rebuild is enough.
- `socket_test` now finds its calls by the public numbers in both modules, and tests `os2_select`. `c_socket_test` reaches `os2_select` by name through `lx-link`.
- Not done, recorded in `doc/TODOs.md`:
  - **`bsdselect` (SO32DLL 32).** Its BSD bit mask cannot hold Warpine's socket numbers, which start at `0xA000`. It needs sockets numbered from a small number first.
  - **TCPIP32.DLL** (TCP/IP 4.21, BSD 4.4). Open Watcom's `tcpip32.lib` imports from it, so an Open Watcom program linked the usual way names TCPIP32. Serving it is a module of its own.
  - **Public calls Warpine lacks:**
    `so_cancel`, `soabort`, `recvmsg` / `sendmsg`, `addsockettolist` / `removesocketfromlist`, `getinetversion`, `dn_find`, `rexec`, the `*_r` lookups, the SOCKS `R*` calls, and the `h_errno` / `_res` data exports.

## Addendum (2026-12-09): so_cancel and the socket list

Three of the public calls this record left out are described by the TCP/IP Programming Reference, and now sit at their 4.0 ordinals:
- [`so_cancel`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/204_L2_so_cancel.html) (SO32DLL 18):
  a thread blocked in a call on the socket returns -1 with `SOCEINTR`, one thread when several wait.
  With none waiting, the next waiting call on it does, or the next `select` / `os2_select` holding it.
  The socket table keeps a mark per descriptor, taken by the first wait that sees it: the blocking calls' 100 ms poll slices and `select`'s wait both check it.
  Closing the socket drops the mark.
- [`addsockettolist`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/181_L2_addsockettolist.html) / [`removesocketfromlist`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/196_L2_removesocketfromlist.html) (27 / 28):
  the process's list of owned sockets, 1 when done, 0 for a socket that is not the process's (and for a second removal).

**Warpine's own (unverified):**
- a call that does not wait (data already there, `getsockopt` …) leaves the mark for a later one;
- a socket belongs to one process, its host descriptor, so the list only records the calls: no socket passes to another process this way, and the process's end closes all of its sockets either way.

`soabort`, `getinetversion` and the `*_r` lookups are in the export lists but not in the reference, so they stay out.

## Addendum (2026-12-09): IBM's capital export names

The Apache Portable Runtime's OS/2 port ([`network_io/os2/os2calls.c`](https://apache.googlesource.com/apr/+/1.2.x/network_io/os2/os2calls.c), Apache-2.0) loads its socket calls from SO32DLL by name with `DosQueryProcAddr`:
`SOCKET`, `SELECT`, `SOCK_ERRNO`, `WRITEV` …. So IBM's export names are in capitals, and `SELECT` is the OS/2-form select:
APR declares it `int (*)(int *, int, int, int, long)`. Warpine's lookups compared names exactly against its own lower-case names, so every such lookup failed.
Had they matched without regard to case, `SELECT` would have given the SDK's `fd_set` select (Warpine's own 100).

- `DosQueryProcAddr` by name in SO32DLL and TCP32DLL finds an export by Warpine's own name first, then by an alias of IBM's (`SELECT` is ordinal 12, the OS/2-form select), then by its name in any case (`api_registry::find_by_module_and_name`).
  Other modules keep exact names.
- Unverified: that TCP32DLL's names are in capitals too.
- Test: `so32dll_exports_are_found_by_ibms_capital_names`; `socket_test` finds `SOCKET` and `SELECT` by name (61 checks).

## Addendum (2026-12-09): recvmsg and sendmsg

[`recvmsg`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/195_L2_recvmsg.html) and [`sendmsg`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/200_L2_sendmsg.html) (SO32DLL 21 / 22) now follow the TCP/IP Programming Reference:
- one receive or send of the `msg_iov` buffers, to or from `msg_name` when it is given;
- the `iovec`s moved past what was received or sent, as the reference says TCP/IP leaves them (`iov_base` at the next byte, `iov_len` less what was done);
- `recvmsg` writes the sender to `msg_name`, cut to `msg_namelen`, which then holds the whole length.

The reference prints 4.21's BSD 4.4 `msghdr` (with `msg_control` and `msg_flags`). SO32DLL is TCP/IP 4.0's, whose `msghdr` is BSD 4.3's, 24 bytes:
`msg_name`, `msg_namelen`, `msg_iov`, `msg_iovlen`, `msg_accrights`, `msg_accrightslen` (bitwiseworks libc's [`<sys/socket.h>`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/include/sys/socket.h) with `TCPV40HDRS`).
The SDK's `<sys/uio.h>` declares that layout. Open Watcom's `<sys/socket.h>` has 4.21's, so the layout test does not compare it.

**Warpine's own (unverified):**
- access rights are not passed: `sendmsg` with a `msg_accrightslen` is `SOCEOPNOTSUPP`, and `recvmsg` sets it to 0;
- the `iovec` updates follow the 4.21 reference for 4.0's calls too;
- as with `readv` / `writev`, at most 1024 `iovec`s and 64 KB a call.

Tests: `sendmsg_and_recvmsg_move_their_iovecs` (TCP and UDP); `netutil_test` (45 checks).

