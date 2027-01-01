# ADR-0182: TCPIP32.DLL, TCP/IP 4.21's socket module, served from SO32DLL / TCP32DLL's code

- **Status:** Accepted (2026-12-10); steps 1 and 2 implemented (2026-12-10):
  the module, its table (81 ordinals), LIBCx's 13 imports (`ported_libcn_tools_load` without exemption), `samples/socket44_test` linked with `tcpip32.lib` (`select`, `FD_ISSET`, `inet_aton`); def names `tcpip32_<name>` (the def maps each name to one module); the layout becomes BSD 4.4 at each TCPIP32 call (`tcpip32_enter`).
  step 3 implemented (2026-12-16, addendum below)
- **Date:** 2026-12-10
- **Amends:** ADR-0173 (TCP/IP's public ordinals), ADR-0181 (the sockaddr layouts), ADR-0175 (what LIBCx needs)
- **Sources:**
  - Open Watcom's `lib386/os2/tcpip32.lib` (vendored, ADR-0066):
    every TCPIP32 import by name and ordinal, read from its OMF import records (for example `accept` 1, `os2_select` 12, `socket` 16, `sock_errno` 20, `select` 32, `set_errno` 35, `__TCPFDIsSet` 201, `inet_aton` 246).
  - bitwiseworks libc, [`src/emx/src/libsocket/socket.imp`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/libsocket/socket.imp) ("tcpip32.imp", made by `emximp` from `tcpip32.lib`):
    the same list, agreeing with Open Watcom's on every number checked, but for the name of 32 (below).
  - Open Watcom's OS/2 TCP/IP headers (`h/os2/sys/socket.h`, `netinet/in.h`, `types.h`, `tcpustd.h`): the BSD 4.4 structures, and `fd_set` as a count and an array (`u_short fd_count; int fd_array[64]`, `FD_ISSET` through `__TCPFDIsSet`).
  - IBM's *TCP/IP 4.0 Programming Reference* (the calls' behaviour, as SO32DLL / TCP32DLL serve them, ADR-0041 / 0173), and the OS/2 Warp 4.5 Toolkit's *TCP/IP Programming Reference* (TCP/IP 4.21), [`select()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/197_L2_select.html):
    "An fd_set is made up of an array of integers", `nfds` "unused", the ready sockets moved to the top and `fd_count` adjusted.

## Context

- **Open Watcom programs link sockets against TCPIP32, not SO32DLL.**
  `tcpip32.lib` is Open Watcom's only OS/2 socket import library, and its imports name TCPIP32.DLL, TCP/IP 4.21's module.
  Warpine serves only TCP/IP 4.0's SO32DLL and TCP32DLL, so an Open Watcom program linked the usual way does not load.
  Today, `samples/socket44_test` has to reach SO32DLL through `DosLoadModule` and `DosQueryProcAddr`.
- **LIBCx needs it.** LIBCX0.DLL (pinned, ADR-0175) imports 13 calls from TCPIP32:
  `getsockopt` 7, `socket` 16, `soclose` 17, `sock_errno` 20, `set_errno` 35, `inet_ntoa` 110, `gethostbyname` 111, `gethostbyaddr` 112, `getservbyport` 123, `getservbyname` 124, `gethostname` 144, `tcp_h_errno1` 151, `inet_aton` 246.
- **TCPIP32's numbers follow TCP/IP 4.0's.** Socket calls 1–35 take SO32DLL's numbers. Utility routines take TCP32DLL's plus 100. Then there are TCP/IP 4.21's additions:
  - from 200: `os2_ioctl` 200, `__TCPFDIsSet` 201, `htonl` 203 … `ntohs` 206, `herror` 208, `hstrerror` 209;
  - BIND 4.9's routines from 245: `gethostbyname2`, `inet_aton`, `inet_neta`, `inet_net_ntop` / `pton`, `inet_pton` 250, `inet_ntop` 251, `inet_nsap_*`;
  - `socketpair` 254, `sock_strerror` 255, `accept_and_recv` 256, `send_file` 257.
- **Its structures are BSD 4.4's.** Since ADR-0181, `sockaddr.rs` reads that layout, which was the part missing.
- **Ordinal 32 is named two ways.** Open Watcom's library calls TCPIP32.32 `select`, and its headers give `select` the count-and-array `fd_set`.
  libc's list calls 32 `bsdselect`, and libc passes it a BSD bit mask. Neither source says which layout TCP/IP 4.21's ordinal 32 reads.

## Decision

1. **A module TCPIP32** at `TCPIP32_BASE` = `TCPIP64_BASE + 1024` (30720).
   - `STUB_AREA_SIZE` grows to 31744. That stays within 16 bits, and `MAGIC_API_BASE + STUB_AREA_SIZE` stays below `DYNAMIC_ALLOC_BASE`; both are checked by the constants' assertions.
   - Its ordinals are the public ones (ADR-0123): Open Watcom's `tcpip32.lib`, checked against libc's list.
2. **Shared handlers, by a table.** Each TCPIP32 ordinal names the SO32DLL or TCP32DLL handler that serves the same call:
   - 1–35 map to SO32DLL's same numbers;
   - 100 + n maps to TCP32DLL n;
   - the 200s and 245–257 go to the handlers that already exist for them (`htonl` …, `inet_pton` / `inet_ntop` at TCP32DLL 102–103 / 108–109, `os2_ioctl`, `sock_strerror`, `accept_and_recv`, `send_file`), or to new ones where none exists (`__TCPFDIsSet`, `set_errno`, `tcp_h_errno1`, `inet_aton`, `gethostbyname2`, `herror`, `hstrerror`).
   - The table is a `gen_api` input (`targets/os2api.def` `TCPIP32.n` rows naming their handler), so the registry, the API trace and `--compat` stay generated.
   - Socket numbers, the socket table, `sock_errno`, the resolver and the package network filters are the same as SO32DLL's: a socket made through one module works through the other.
3. **BSD 4.4 out.**
   Addresses that calls through TCPIP32 write back (`accept`, `getsockname`, `getpeername`, `recvfrom`, `getnameinfo`'s input aside) are always in BSD 4.4's layout, whatever the process used first.
   ADR-0181's per-process memory stays for SO32DLL's calls.
4. **`select` (32) reads the count-and-array `fd_set`**, as the headers Open Watcom programs are compiled with lay it out (the test oracle, CLAUDE.md), through SO32DLL's `select`.
   - libc's bit-mask callers are not served by 32.
     They get it only after ADR-0183 makes a bit mask able to hold Warpine's socket numbers, and then only if the two layouts can be told apart. Open:
     whether IBM's TCP/IP 4.21 documentation (Toolkit 4.5's TCP/IP reference) settles 32's layout; checked at step 2, and an addendum records it if it differs.
5. **Not served:**
   - SOCKS's `Raccept` … `Rgethostbyname` (156–161);
   - `kernchkacc`, `convert16to32bitaddr`, `socketmain` (300–302);
   - `sysctl` (207);
   - `addsockettolist` / `removesocketfromlist`'s internals beyond what SO32DLL does;
   - `getinetversion`, `soabort`.

   They have no public description (ADR-0173's blocked list), and their imports resolve to the unknown-import trap as today.
6. **`socketpair` (254)** makes a local pair (`AF_UNIX` inside Warpine, never a host path; `AF_INET` refused as on BSD). Both ends get socket numbers.
7. **WE programs do not reach TCPIP32:** it is 32-bit, so it stays out of `WE_CALLS` with SO32DLL / TCP32DLL (ADR-0181).
8. **Steps:**
   1. The module, its base, the table, and LIBCx's 13 imports, with `ported_libcn_tools_load` (or a LIBCx test) showing LIBCX0.DLL loading with TCPIP32 resolved.
   2. The rest of the socket calls and utilities, `samples/socket44_test` linked with `tcpip32.lib` (no more `DosLoadModule`), and a second Open Watcom sample for `select` with `FD_SET` / `FD_ISSET`.
   3. BIND 4.9's routines and `socketpair`.

## Consequences

- Open Watcom programs using sockets link and run the usual way. LIBCx loads, and so do the LIBCn tools that need it.
- One socket implementation serves three modules, so TCPIP32 adds a table, not a second stack.
- **Warpine's own (unverified):**
  - TCPIP32.32 as the count-and-array `select`;
  - always writing BSD 4.4 through TCPIP32;
  - `socketpair`'s local pairs;
  - the handlers chosen for the 200s.
- **Tests:**
  - the ordinal table against `tcpip32.lib`'s import records (a unit test reading the vendored library);
  - `socket44_test` linked statically;
  - a `select` sample;
  - LIBCx loading.

## Addendum (2026-12-10): ordinal 32 settled by IBM's 4.21 reference

The OS/2 Warp 4.5 Toolkit's *TCP/IP Programming Reference*, which documents TCP/IP 4.21, describes [`select()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/197_L2_select.html) on an `fd_set` "made up of an array of integers" with `fd_count` and `fd_array`, and `nfds` as unused, kept for BSD compatibility.
This is the count-and-array layout of Open Watcom's headers, so point 4's choice for TCPIP32.32 is IBM's documented behaviour, not Warpine's guess.
libc's name `bsdselect` for 32 (and its bit mask) remains unexplained; libc's bit-mask callers stay unserved by 32.

## Addendum (2026-12-16): step 3

Round seven K6 adds TCPIP32's own calls of step 3, thirteen entries, from IBM's *TCP/IP Programming Reference* (TCP/IP 4.21:
[`accept_and_recv()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/180_L2_accept_and_recv.html),
[`send_file()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/199_L2_send_file.html),
[`os2_ioctl()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/189_L2_os2_ioctl.html)), Open Watcom's headers (their prototypes, `struct sf_parms`, `struct statatreq`,
`MSG_CLOSE`, `SIOSTATAT`) and BIND's libbind, ISC-licensed, through FreeBSD's copies (ADR-0175):

1. **`socketpair` (254)**, as point 6 decided: `AF_UNIX` only, an unnamed host pair; Internet families `SOCEOPNOTSUPP`.
2. **`accept_and_recv` (256)** is `accept`, `getsockname` and a blocking `recv` in one call. Socket reuse (a `*sock_accex` other than -1) is refused: Warpine has none.
3. **`send_file` (257)** reads the file through its handle's backend, without the drive manager's lock (ADR-0168), in 64 KB parts, and sends each as `send` does; the structure is brought up to date after each part, as the reference asks, so a call a signal stopped returns 1 and may be made again.
   `MSG_CLOSE` (0x800, the flag of IBM's example) closes the socket; `SF_REUSE` has no value in a public header and is not served.
4. **`os2_ioctl` (200)** serves `SIOSTATAT` only, from the same host interface list as `SIOCGIFCONF`; the reference's other commands (ARP, routing, `ifmib` statistics, `sostats`) need records Warpine does not keep, and are `SOCEINVAL`.
5. **Texts:** `sock_strerror` uses 4.4BSD's `sys_errlist` wording, `hstrerror` BIND 4.9's `h_errlist`, each in a buffer of the process's; `herror` and `psock_errno` (which only logged) write `s: text` on standard error.
6. **BIND 4.9's conversions** (`inet_neta`, `inet_net_pton` / `ntop`, `inet_nsap_addr` / `ntoa`) are pure functions in `inet_names.rs`, fuzzed by the `resolver` target; IPv4 only, as BIND 4.9 was.
   Where they set `errno`, Warpine sets `sock_errno`.
7. **`gethostbyname2` (245)** is `gethostbyname` for `AF_INET` and a hostent of 16-byte addresses for `AF_INET6` (24, `netdb_records::hostent_image6`).

Consequences: TCPIP32 serves 16 entries of its own; `samples/socket44_test` checks each call; the choices without a public answer are in `doc/unverified.md`.

## Addendum (2026-12-16): the kernel's tables and IPv6 networks

Round eight C6 serves the rest of `os2_ioctl`'s documented commands that a public source lays out, and the IPv6 forms of BIND's `inet_net_*`:

1. **The tables come from the host's `/proc/net`** (`dev`, `arp`, `route`) and `/sys/class/net`, read by `loader/netstat.rs`, pure readers and image builders with no other Warpine code, fuzzed as `net_tables`.
   Point 4's "records Warpine does not keep" holds no longer: the host keeps them, and every process may read `/proc` and `/sys` (ADR-0111's system reads).
   A package without network sees its own empty network namespace's tables.
2. **Layouts from Open Watcom's OS/2 headers**, all packed: `SIOSTATIF` (48) and `SIOSTATIF42` (51) an `ifmib` (`net/if.h`:
   a count and up to 42 `iftable`s of 111 bytes), `SIOSTATARP` (50) `oarptab`s of 40 bytes (`netinet/if_ether.h`), `SIOSTATRT` (45) a `rtentries` (`net/route.h`:
   host and network counts and up to 512 `ortentry`s of 64 bytes, BSD 4.4 `sockaddr_in`s).
   Each gives as many entries as `lendata` holds, and room for no count (no entry for ARP) is `SOCEINVAL`, as for `SIOSTATAT`.
3. **`SIOSTATSO` (44) is not served**: `sostats` is a count and 13 shorts a socket, and no public source says what the 13 are.
4. **IPv6 networks**:
   `inet_net_pton(AF_INET6)` takes an IPv6 address and `/bits` (0–128, 128 without it) and writes the octets the width covers; `inet_net_ntop(AF_INET6)` writes the address as `inet_ntop` does, then `/bits`, reading only the width's octets.
   This is BIND 8's form as OpenBSD's libc keeps it (ISC licence, compatible, ADR-0175), not BIND 4.9's, which had none.

Consequences: the choices no source settles (an interface's type, status and speed; the ARP table's end; host routes first) are in `doc/unverified.md`; `SIOSTATSO` stays in `doc/TODOs.md`.

## Addendum (2027-01-01): prototypes, `h_errno`, and whose addresses change

TCPIP32's own calls were stable without a prototype (ADR-0243 rule 6). Found while declaring them:

1. **The SDK's socket headers declare them**, for 32-bit programs, where Open Watcom's headers have them, with its prototypes, bound to TCPIP32 (`OS2_IMPORT(tcpip32_inet_aton)`).
   WE programs have TCPIP64, without these.
2. **`tcp_h_errno1` (151) gives a place, not a number.** Open Watcom's `<netdb.h>` has `#define h_errno (*tcp_h_errno1())`; Warpine answered with TCP32DLL's `tcp_h_errno`, so a program that read `h_errno` read address 1.
   Each thread that runs has its own `int`, as the error itself is a thread's (ADR-0251); an ended thread's is the next one's. From the first `tcp_h_errno1` on, the error is what stands there:
   a look-up that fails writes it, the program may too, and `tcp_h_errno` and `herror` read it.
3. **The sockaddr layout becomes BSD 4.4's by a call that has an address** and that SO32DLL has too; another call that SO32DLL or TCP32DLL has too (`socket`) makes it BSD 4.4's only while the program has shown none.
   Until now every TCPIP32 call changed it: an SDK program (BSD 4.3) that used `inet_aton` would have got its next address in the other layout.
   `accept_and_recv`, which only TCPIP32 has, uses the layout the process's addresses have, BSD 4.4's when there is none.
4. **`set_errno` (35) and SO32DLL's `bsdselect` (32) are provisional:** no public page or header describes them.

**Tests:** `tcp_h_errno1_gives_the_threads_place`, `a_threads_h_errno_is_free_for_the_next_when_it_ends`, `only_a_call_with_an_address_says_its_layout`; `samples/socket44_test`, `samples/c_socket_test`.
