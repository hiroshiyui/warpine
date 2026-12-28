# ADR-0181: TCP/IP with IPv6: TCP/IP 4.0 extended for 32-bit programs, and TCPIP64 for WE programs

- **Status:** Accepted (2026-12-10); implemented (2026-12-10):
  the shared core (both layouts, `AF_INET6`, the resolver over IPv6), the full `hostent`, the socket options, the interface list (`SIOCGIFMTU` at Warpine's own number since the 2026-12-11 addendum), `AF_INET6` with RFC 3493's calls for 32-bit programs, TCPIP64 (import names `tcpip64_<name>`; SO32DLL / TCP32DLL out of `WE_CALLS`), `HOST.EXE`'s IPv6 and `PING.EXE -6`.
  Rust WE programs' sockets (the addendum, `warpine_os2::net`, `samples/rust_we_socket`). Nothing left (the 2026-12-11 addendum).
- **Date:** 2026-12-10
- **Amends:** ADR-0123 / ADR-0173 (TCP32DLL's own ordinals), ADR-0152 (ICMP), ADR-0180 (the calls WE programs make)
- **Sources:**
  - [RFC 3493](https://www.rfc-editor.org/rfc/rfc3493) (the basic socket interface extensions for IPv6:
    `AF_INET6`, `sockaddr_in6`, `getaddrinfo` / `getnameinfo`, `inet_pton` / `inet_ntop`, `if_nametoindex`), [RFC 3542](https://www.rfc-editor.org/rfc/rfc3542) (the advanced API's `IPV6_*` options).
  - [RFC 4291](https://www.rfc-editor.org/rfc/rfc4291) and [RFC 5952](https://www.rfc-editor.org/rfc/rfc5952) (IPv6 addresses and their text form), [RFC 3596](https://www.rfc-editor.org/rfc/rfc3596) (AAAA records), [RFC 4443](https://www.rfc-editor.org/rfc/rfc4443) (ICMPv6 echo).
  - POSIX.1-2017, [`getaddrinfo`](https://pubs.opengroup.org/onlinepubs/9699919799/functions/getaddrinfo.html) and [`poll`](https://pubs.opengroup.org/onlinepubs/9699919799/functions/poll.html).
  - Open Watcom's OS/2 TCP/IP headers (`h/os2/sys/socket.h`, `netinet/in.h`, `sys/sockio.h`, `net/if.h`, `sys/time.h`, in the pinned snapshot, ADR-0066): the 32-bit stack's BSD 4.4 structures and values.
  - IBM's *TCP/IP 4.0 Programming Reference* (the API as Warpine serves it, ADR-0041 / 0173).

## Context

Warpine's TCP/IP is OS/2 TCP/IP 4.0's API (SO32DLL, TCP32DLL) on host sockets, and it is IPv4-only:

- `check_socket_kind` refuses `AF_INET6`;
- sockaddrs are read only as 16-byte BSD 4.3 `sockaddr_in` (a 16-bit family);
- the resolver drops IPv6 nameservers and IPv6 hosts entries, and `gethostbyname` keeps one address and no aliases;
- `IPPROTO_IP` options and the send / receive timeouts are unmapped, and there is no interface list.

**WE programs** (ADR-0180) reach the same calls through the generated table.
But their sockaddr arguments are NULL-only, `gethostbyname` and its kin give them records with 32-bit pointers, and the SDK's `in_addr` (a `u_long`) is 8 bytes in their LP64 model.

**Found while writing this record:** Open Watcom's OS/2 TCP/IP headers are the later 32-bit stack's, BSD 4.4: a `sa_len` byte, then an 8-bit `sa_family`.
A program built with them passes `{16, 2}`, which Warpine reads as family 0x0210 and refuses; Warpine's own samples declare 4.3 structures, so nothing noticed.

The user asked (2026-12-10) for IPv6 on both sides, with a new module for WE programs (a critical requirement there), and for the 32-bit gaps closed.

## Decision

1. **Both sockaddr layouts.**
   - A sockaddr from a 32-bit program is read as BSD 4.4 when its second byte is non-zero (the family; `sa_len` is checked against the length given), else as BSD 4.3 (a 16-bit family).
   - Addresses are written back in the layout the process uses, remembered from its first sockaddr: BSD 4.3 until one comes, Warpine's SDK's layout.
   - One module, `sockaddr.rs`, converts between the guest's and the host's (`sockaddr_storage`); every socket call uses it.
2. **`AF_INET6` is 24 for the guest**, as Open Watcom's `sys/socket.h` defines it (BSD's value), translated to the host's (10 on Linux).
   - `sockaddr_in6` is RFC 3493's 28 bytes: family (or `sin6_len` and family), port, `sin6_flowinfo`, `in6_addr`, `sin6_scope_id`.
   - Guests still reach no other family (`AF_UNIX` would reach the host's sockets, ADR-0066).
3. **32-bit programs: TCP/IP 4.0 extended**, beyond what OS/2 had:
   - `AF_INET6` sockets in SO32DLL's calls;
   - `getaddrinfo`, `freeaddrinfo`, `getnameinfo`, `gai_strerror`, `inet_pton` and `inet_ntop` at Warpine's own TCP32DLL ordinals (after 103, ADR-0123 / 0173), `addrinfo` with 32-bit pointers in RFC 3493's member order;
   - the SDK's headers declaring them (`in6_addr`, `sockaddr_in6`, `IN6ADDR_*`, `IPV6_*`, `addrinfo`, `AI_*`, `NI_*`, `EAI_*`).
4. **The 32-bit gaps:**
   - **The resolver over IPv6:** IPv6 nameservers used, each exchange in its nameserver's family; `T_AAAA` (28); hosts files keeping IPv6 entries; the host's lookups giving every address.
   - **A full `hostent`:** every IPv4 address and the aliases, from `HOSTS` and from the host.
   - **Socket options:** `IPPROTO_IP` (Open Watcom's values:
     `IP_TOS` 8, `IP_TTL` 9, `IP_MULTICAST_IF` / `TTL` / `LOOP` 2–4, `IP_ADD` / `DROP_MEMBERSHIP` 5–6); `IPPROTO_IPV6` (RFC 3542's options, the values Warpine's own); `SO_SNDTIMEO` / `SO_RCVTIMEO` (0x1005 / 0x1006), with `timeval` converted (two `long`s for 32-bit programs, two 64-bit values for WE ones).
   - **The interface list:**
     `SIOCGIFCONF`, `SIOCGIFADDR`, `SIOCGIFFLAGS`, `SIOCGIFNETMASK`, `SIOCGIFBRDADDR` and `SIOCGIFMTU` (`_IOWR('i', …)` as `sys/sockio.h` gives them) from the host's interfaces (`getifaddrs`), in `ifreq` / `ifconf` (a 16-byte name, a sockaddr), IPv4 as OS/2 had it.
   - **The tools:** `HOST.EXE` prints IPv6 addresses, and `PING.EXE -6` pings through an ICMPv6 ping socket (RFC 4443's echo). rxSock stays IPv4.
5. **TCPIP64: WE programs' own module.**
   - A module at `TCPIP64_BASE` = `PMWP_BASE + 1024` (29696; the stub area grows to 30720, within 16 bits and the thunk window), with Warpine's own ordinals.
   - The POSIX / RFC 3493 interface:
     `socket`, `bind`, `connect`, `listen`, `accept`, `send`, `recv`, `sendto`, `recvfrom`, `shutdown`, `close`, `getsockname`, `getpeername`, `getsockopt`, `setsockopt`, `poll`, `select`, `ioctl` (`FIONBIO`, `FIONREAD`), `getaddrinfo`, `freeaddrinfo`, `getnameinfo`, `gai_strerror`, `inet_pton`, `inet_ntop`, `gethostname`, `if_nametoindex`, `if_indextoname`, `sock_errno`.
   - Records with 8-byte pointers (`addrinfo` in RFC 3493's member order), `socklen_t` places of 4 bytes, `timeval` of two 64-bit values. No `hostent`-era calls.
   - Errors: -1, and `sock_errno()` gives the error as the SDK's `errno.h` names it (`EWOULDBLOCK`, `ECONNREFUSED` …).
   - The SDK declares the interface under `__x86_64__` (`sys/socket.h`, `netinet/in.h`, `arpa/inet.h`, `netdb.h`, a new `poll.h`), the source names (`socket` …) bound to TCPIP64's import names by asm labels, with `socklen_t`, `in_addr_t` (`uint32_t`), `in_port_t` and `sa_family_t`; no `u_long` in its layouts.
   - `we_exec.rs` sends TCPIP64's ordinals to its handlers (`tcpip64.rs`), which share the socket table, the sockaddr module and the resolver with SO32DLL.
6. **WE programs no longer reach SO32DLL / TCP32DLL:** `gen_api`'s generator leaves both modules out of `WE_CALLS`, so no 32-bit record reaches 64-bit code.

## Consequences

- Programs built with Open Watcom's own TCP/IP headers work, as programs built with Warpine's SDK do.
- IPv6 works for both kinds of program, on hosts with IPv6. Tests that need it probe `::1` first and skip without it, but in CI, which sets `WARPINE_REQUIRE_IPV6=1` and fails instead (2026-12-10; some containers have no IPv6 loopback).
- WE programs network through an interface any POSIX programmer knows; porting code to WE needs no OS/2 socket knowledge.
- Two record layouts (32-bit and 64-bit) for `addrinfo` and `timeval`, written through one place each.

**Warpine's own (unverified):**
- the layout detection and its per-process memory;
- the IPv6 extension of the 32-bit API, and its ordinals;
- the `IPV6_*` values;
- TCPIP64's ordinals and errno scheme.

**Tests (when implemented):**
- sockaddr conversions in both layouts and families;
- the resolver over IPv6;
- the `hostent`, `addrinfo`, `timeval` and `ifconf` writers;
- an Open Watcom sample built with its own BSD 4.4 headers;
- `samples/c_socket6_test` (32-bit IPv6) and `samples/we_socket_test` (TCPIP64), over loopback;
- `HOST.EXE` and `PING.EXE -6`.

## Addendum (2026-12-10, accepted; implemented 2026-12-10): sockets for Rust WE programs

- **Context:** the C SDK reaches TCPIP64 through its headers' asm labels. The guest crates (`crates/`) have no sockets, so a Rust WE program cannot network.
- **Decision:**
  - `warpine-os2-sys` declares TCPIP64's imports under `cfg(target_arch = "x86_64")`, as `extern "C"` functions linked by their import names (`tcpip64_socket` …), with the LP64 records (`sockaddr_in`, `sockaddr_in6`, `addrinfo`, `pollfd`, `timeval`) as `#[repr(C)]` types.
  - `warpine-os2` adds a `net` module shaped after `std::net`, on `core` / `alloc` only:
    - `TcpListener` (`bind`, `accept`, `local_addr`);
    - `TcpStream` (`connect`, `read`, `write`, `shutdown`, `set_nodelay`, `set_read_timeout` / `set_write_timeout`);
    - `UdpSocket` (`bind`, `send_to`, `recv_from`, `connect`);
    - `lookup_host` over `getaddrinfo`.

    Addresses are `core::net`'s `SocketAddr` / `IpAddr`. Errors are a `NetError` carrying `sock_errno()`'s number, with `kind()` naming the common ones. Each socket closes on drop.
  - It is not `std`: the crates stay `no_std`. A `std` port for WE is its own decision.
- **Tests:** `samples/rust_we_socket`, a TCP echo over 127.0.0.1 and `::1` (skipping without `::1`, as the C samples do), and a UDP exchange; built in the integration test as `rust_we_hello` is.
- **Unverified (own design):** the module's API.

## Addendum (2026-12-11): `SIOCGIFMTU`, and the interface list for WE programs

- **`SIOCGIFMTU`:** Open Watcom's `sys/sockio.h` does not number it.
  The one public header found that gives OS/2's number, bitwiseworks LIBCn's `sys/sockio.h` (<https://github.com/bitwiseworks/libc>), carries the BSD licence's advertising clause, so under ADR-0175 it is not used.
  Warpine numbers it itself:
  `_IOWR('i', 120, struct ifreq)`, 0xC0206978, a number nothing else in the `'i'` group uses here (unverified; a program built against another header's number gets `SOCEINVAL`).
  Its value is `ifr_mtu`, an `int` at the union's start (`<net/if.h>`), the host's MTU for the named interface (`SIOCGIFMTU` on a Unix datagram socket, which Linux answers on any socket, so a package without network gets its own namespace's); `SOCEADDRNOTAVAIL` when the host gives none.
- **WE programs** (TCPIP64's `ioctl`) get the interface list with `<net/if.h>`'s records laid out for 64-bit code:
  `struct ifreq` 32 bytes (its union 8-byte aligned), `ifr_flags` a `long` written whole (upper half 0); `struct ifconf` 16 bytes, a `long` `ifc_len` and an 8-byte `ifc_buf` (`SIOCGIFCONF` is `_IOWR('i', 36, 16)` there; Warpine matches requests by group and number, not size), a buffer above 4 GB refused (`EFAULT`).
  `net_interface_ioctl`'s `wide`.

Tests: `the_mtu_request` (`netif.rs`), `the_interface_list_with_64_bit_records` (`tcpip64.rs`); `samples/c_socket_test` (the loopback's MTU) and `samples/we_socket_test` (the records' sizes, `SIOCGIFCONF`, `SIOCGIFFLAGS`, `SIOCGIFMTU`).
