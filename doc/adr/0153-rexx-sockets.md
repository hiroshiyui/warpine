# ADR-0153: REXX sockets (rxSock)

- **Status:** Accepted
- **Date:** 2026-12-03

## Context

REXX scripts on OS/2 reached TCP/IP through **rxSock**, IBM's function package (`RXSOCK.DLL`, Employee-Written Software by Patrick Mueller).
Its documentation, `RXSOCK.DOC` (version 1.0, 1993), is public. It sits in the archive EDM/2 links, beside the DLL and IBM's tools licence.
Warpine's REXX had no sockets, so scripts that fetched or served anything over the network stopped at Error 43.

Warpine already has the process's socket table (`SocketManager`, SO32DLL's calls) and its own REXX interpreter. That interpreter is kept free of Warpine's state: it asks its host for what it needs (`Host`, ADR-0084, ADR-0085).

## Decision

1. **The functions are those RXSOCK.DOC documents**, under its names and calling conventions:
   - `SockLoadFuncs` / `SockDropFuncs`;
   - `SockSocket(domain, type, protocol)` (`AF_INET`; `SOCK_STREAM`, `SOCK_DGRAM`, `SOCK_RAW`; `0`, `IPPROTO_TCP`, `IPPROTO_UDP`);
   - `SockBind`, `SockConnect`, `SockListen`, `SockAccept(socket[, address])`;
   - `SockSend(socket, data[, flags])`, `SockRecv(socket, var, len[, flags])`;
   - `SockShutDown`, `SockSoClose`, `SockInit`;
   - `SockGetHostByName`, `SockGetHostByAddr` (0 or 1), `SockGetHostId` (a dotted address);
   - `SockGetPeerName`, `SockGetSockName`.

   The rest of the C functions return what their C counterparts return.
   - **Addresses and hosts** are stems the caller names: `!family`, `!port`, `!addr`; a host's `!name`, `!alias.0` … `!alias.n`, `!addrtype`, `!addr`.
   - **The variables.** After every call `ERRNO` holds the socket error's name (`ECONNREFUSED` …) or its number (0 for none), and `H_ERRNO` the resolver's (`HOST_NOT_FOUND` …).
   - **Not here:** the functions that version leaves "not yet implemented" (`SockSelect`, `SockSetSockOpt`, `SockGetSockOpt`, `SockIoctl`).
     Neither are later versions' functions (`SockSendTo`, `SockRecvFrom`, `SockClose`, `SockSock_Errno` …), whose documentation is not at hand.
2. **Registration is OS/2's.** `RxFuncAdd('SockLoadFuncs', 'rxSock', 'SockLoadFuncs')`, then `SockLoadFuncs()`, registers them; `SockDropFuncs()` drops them. They are not registered from the start, unlike REXXUTIL's.
3. **Our own code.** `rexx/rxsock.rs` parses the arguments and stems and sets the variables. One `Host::sock` request carries each call, and both hosts answer it through `rexx_sock.rs`:
   - **Sockets** are the process's socket numbers (`SocketManager`, shared with SO32DLL's calls), Internet sockets only, close-on-exec.
   - **Waiting:** a waiting call polls in slices and ends with `EINTR` when the program is asked to stop.
   - **Names** come from the host's resolver.
   - **IBM's `RXSOCK.DLL`** is not used or shipped.

## Consequences

- REXX scripts can be network clients and servers, through the same sockets the program's own C code would use under RexxStart.
- **Warpine's own (unverified):**
  - a stem that holds no address giving -1 with `ERRNO` 22 (`EINVAL`);
  - `SockLoadFuncs` printing nothing;
  - `SockGetHostId` giving `gethostid()`'s value in network order;
  - the host's resolver answering `SockGetHostByAddr`.
