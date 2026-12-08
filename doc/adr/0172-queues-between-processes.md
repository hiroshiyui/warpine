# ADR-0172: Queues between processes

- **Status:** Accepted (2026-12-08), implemented 2026-12-08
- **Date:** 2026-12-08
- **Amends:** ADR-0049 (the shared arena carries an element's data), ADR-0090 (the session records name a writer)
- **Sources:**
  - IBM, *Control Program Programming Reference* (OS/2 Warp 4 Toolkit): `DosCreateQueue`, `DosOpenQueue`, `DosWriteQueue`, `DosReadQueue`, `DosPeekQueue`, `DosQueryQueue`, `DosPurgeQueue`, `DosCloseQueue` (as HTML: <https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1>).
  - ADR-0022 (named pipes as sockets in the session directory), ADR-0049 (the shared arena), ADR-0090 (session records), ADR-0163 (one session directory per login), ADR-0165 / ADR-0169 (packages).

## Context

A queue belonged to the process that created it: `DosOpenQueue` from any other process returned `ERROR_QUE_NAME_NOT_EXIST`. That is OS/2's main use of queues: a server creates a named queue, its clients open it and write requests to it, the server reads them. The references say:
- only the owner (the creator) reads, peeks at and purges its queue; others get `ERROR_QUE_PROC_NOT_OWNED`;
- `DosOpenQueue` returns the owner's process id, which a writer needs to give the owner the element's data (`DosGiveSharedMem`);
- an element is the writer's address and length, an event code (`REQUESTDATA.ulData`) and a priority; `REQUESTDATA.pid` is the writer's process id; the data is not copied.

The data already reaches the owner: giveable shared memory lives in the session's shared arena (ADR-0049) at the same address in every process. What was missing is a way to find another process's queue and hand it an element's record.

## Decision

- **Names in a session table.** A process that creates a named queue records it in the session table `queues` (`<host pid> <start time> <OS/2 pid> <name>`, beside the session records of ADR-0090). A name a live other process holds is `ERROR_QUE_DUPLICATE`; closing the queue takes its line out; lines of processes that ended are dropped by whoever writes the table next and ignored meanwhile (`is_alive`: the same start time).
- **The owner listens.** The first named queue starts a listener on `queue-<host pid>.sock` in the session's pipe directory (where named pipes have their sockets, ADR-0022), served by a thread per writer (at most 64). The socket goes with the process (`NamedPipes::close_all`).
- **Writers.** `DosOpenQueue` looks in the process's own queues first, then in the table; the handle of another process's queue keeps a connection to its owner. `DosWriteQueue` sends the element's record (event code, address, length, priority, the queue's name) and returns the owner's code (`ERROR_QUE_NO_MEMORY`, `ERROR_QUE_INVALID_PRIORITY` as for a local write); `DosQueryQueue` asks for the count; `DosReadQueue`, `DosPeekQueue` and `DosPurgeQueue` are `ERROR_QUE_PROC_NOT_OWNED`; `DosCloseQueue` drops the handle.
- **Who wrote.** Each side checks the other through `SO_PEERCRED`: the writer that the socket's peer is the recorded owner (else `ERROR_QUE_INVALID_HANDLE`), the owner which host process connected, whose OS/2 id from the session records becomes `REQUESTDATA.pid` (a process without a record gets `ERROR_ACCESS_DENIED`). A writer cannot pass for another process.
- **Frames.** Requests and replies are length-prefixed frames, decoded strictly (`Request::decode`); a malformed one ends the connection.

## Warpine's choices (unverified)

- A queue is found across the whole session directory (the login's, ADR-0163), not only among a process's relatives.
- The limits: 1024 named queues in the table, 64 writers at once per owner, a 5-s wait for the owner's answer, names of at most 260 bytes.
- `DosQueryQueue` on another process's queue is allowed (the references list only reading, peeking and purging as the owner's).
- A package's process opens and writes to other programs' queues as it reaches their named pipes; the table is a file every process of the session may write, so a package could remove another program's line or record a name first (it gains no other program's elements: each writer checks the owner's socket).

## Consequences

- Servers and clients in separate OS/2 processes work as on OS/2.
- 16-bit programs share the same tables through `ne_que16.rs`.
- Tests: `queue_remote.rs` (the table, the frames, a writer reaching an owner through its socket, an impostor's socket refused); `samples/xqueue_test` (21 checks: open, duplicate name, write with given memory, count, the owner-only calls, the owner reading the child's element).
