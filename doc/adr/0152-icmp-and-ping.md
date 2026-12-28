# ADR-0152: ICMP raw sockets without privileges, and PING.EXE

- **Status:** Accepted
- **Date:** 2026-12-03

## Context

OS/2 programs ping through a raw socket, `socket(AF_INET, SOCK_RAW, IPPROTO_ICMP)`:
- **Sending:** they write ICMP messages without an IP header.
- **Receiving:** they read whole IP datagrams, header first, as BSD raw sockets do (OS/2 TCP/IP 4.0 *Programmer's Reference*).

Warpine passed the call to Linux. There a raw socket needs `CAP_NET_RAW`, which Warpine has no business asking for, so every ping failed.

Linux offers unprivileged *ping sockets* (`SOCK_DGRAM` with `IPPROTO_ICMP`, for the groups in `net.ipv4.ping_group_range`). Most distributions allow them for every user. They differ from raw sockets in two ways:
- **No IP header:** they deliver the ICMP message alone.
- **Echo identifier:** the kernel replaces it with the socket's own, and filters replies by it.

The user also asked for a `ping` command. OS/2's own was a program of IBM's TCP/IP, not a CMD.EXE command.

## Decision

1. **A ping socket stands for a refused raw ICMP socket.** When the kernel refuses `SOCK_RAW` / `IPPROTO_ICMP` with `EPERM` or `EACCES`, Warpine opens a ping socket instead, with `IP_RECVTTL`, and marks the handle (`tcpip_icmp.rs`). On it:
   - **Sending:** a sent echo request's identifier is noted.
   - **Receiving:** `recv` / `recvfrom` put an IPv4 header in front of each message.
     The header carries version 4, 20 bytes, the TTL the kernel reports, protocol ICMP, the sender as source and the socket's address as destination, with its checksum.
     An echo reply's identifier is set back to the noted one, with its ICMP checksum mended. The result is cut to the caller's buffer, as a raw socket cuts.
   - **Everything else** (`select`, `soclose`, options) works on the ping socket as on any socket.

   Where the kernel allows real raw sockets, they are used unchanged. Other raw protocols are not touched.
2. **SDK headers.** `<netinet/in_systm.h>`, `<netinet/ip.h>` and `<netinet/ip_icmp.h>` give `struct ip`, `struct icmp` and the `ICMP_*` constants.
   Their names and layouts are 4.3BSD's, which OS/2 TCP/IP 4.0's headers follow; RFC 791 and RFC 792 define the fields.
3. **`PING.EXE`** (`apps/ping`). It is Warpine's own program on the C SDK: `PING [-c count] [-s size] [-w seconds] host`.
   It prints the 4.3BSD ping's lines (a line per reply with `icmp_seq`, `ttl` and `time`, then the statistics).
   It ends with 0 when a reply came, 1 when none did and 2 on an error.
4. **Command-line tools go to `C:\WARPINE\BIN`.**
   - `make -C apps install` puts them there; windowed applications stay in `C:\WARPINE\APPS\<NAME>` (ADR-0150).
   - Warpine's default `PATH` is now `C:\;C:\WARPINE\BIN`, so CMD.EXE runs `ping` by name.

## Consequences

- `ping` works without privileges wherever the host allows ping sockets.
  Where it allows neither kind (a container's network namespace starts with `ping_group_range` "1 0"), the socket call fails with the kernel's error as before.
  The integration test skips there.
- Programs see only echo replies and the ICMP errors about their requests, which is all a ping needs; traceroute-style programs that read every ICMP message still need a real raw socket.
- **Warpine's own (unverified):**
  - the synthesised header's id, TOS and flags (0), and its destination when unbound (0.0.0.0);
  - falling back only on `EPERM` / `EACCES`;
  - `PING.EXE`'s options, output and exit codes;
  - `C:\WARPINE\BIN` and the default `PATH`.

## Addendum (2026-12-03): HOSTNAME.EXE and HOST.EXE

- **HOSTNAME.EXE** (`apps/hostname`) prints the host's name (`gethostname`).
- **HOST.EXE** (`apps/host`) looks a name up and prints its addresses and aliases (`name has address a.b.c.d`), or looks an address up and prints its name (`a.b.c.d is name`).
  It ends with 0 when found, 1 when not (the resolver's error named), and 2 for a wrong command line.
- **Both** are command-line tools, installed into `C:\WARPINE\BIN` like `PING.EXE`.
- **The SDK** gains 4.3BSD's `NO_ADDRESS`, a name for `NO_DATA`.
- **Found on the way:** `gethostbyaddr` never resolved; it answered every address with itself. It now asks the host's resolver (`tcpip::reverse_name`).
- **Warpine's own (unverified):** both programs' output and exit codes.

## Addendum (2026-12-03): FIND.EXE, SORT.EXE and MORE.EXE

- **Why:** on OS/2 these filters are separate programs, not CMD.EXE built-ins (IBM's *Command Reference*); CMD.EXE's pipes and `<` redirection need them for `type x | sort | more`.
- **FIND.EXE** (`apps/find`):
  `FIND [/V] [/C] [/N] [/I] "string" [file ...]`, the lines that contain the string (`/V` that do not), their number only (`/C`), numbered `[n]` (`/N`), any case (`/I`); each file headed by `---------- NAME`; the standard input when no file is named.
- **SORT.EXE** (`apps/sort`): `SORT [/R] [/+n]`, the standard input's lines in order, reversed (`/R`), compared from column n (`/+n`).
- **MORE.EXE** (`apps/more`): the standard input a screenful at a time (the rows of `VioGetMode`, one kept for the prompt; long lines take the rows they wrap to), waiting at `-- More --` for a key read with `KbdCharIn`.
- **All three** keep each line's own ending (CR LF or LF), stop at a Ctrl+Z, and shared `apps/common/lines.h` (since the ADR-0148 addendum of 2026-12-16 they are Rust, on `warpine_os2::text::Lines`); they install into `C:\WARPINE\BIN`.
- **Warpine's own (unverified):**
  FIND's exit codes (0, 1 none found, 2 error) and its header and count layout; SORT ignoring case and keeping equal lines in order; MORE's prompt, any key showing the next screenful, and no pauses when the output is not the screen (`DosQueryHType`).
