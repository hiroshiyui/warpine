# ADR-0172: Queues between processes

- **Status:** Accepted (2026-12-08), implemented 2026-12-08; its limits and its package choice amended by the 2026-12-08 addendum (code review)
- **Date:** 2026-12-08
- **Amends:** ADR-0049 (the shared arena carries an element's data), ADR-0090 (the session records name a writer)
- **Sources:**
  - IBM, *Control Program Programming Reference* (OS/2 Warp 4 Toolkit):
    `DosCreateQueue`, `DosOpenQueue`, `DosWriteQueue`, `DosReadQueue`, `DosPeekQueue`, `DosQueryQueue`, `DosPurgeQueue`, `DosCloseQueue` (as HTML: <https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1>).
  - ADR-0022 (named pipes as sockets in the session directory), ADR-0049 (the shared arena), ADR-0090 (session records), ADR-0163 (one session directory per login), ADR-0165 / ADR-0169 (packages).

## Context

A queue belonged to the process that created it: `DosOpenQueue` from any other process returned `ERROR_QUE_NAME_NOT_EXIST`. That is OS/2's main use of queues:
a server creates a named queue, its clients open it and write requests to it, the server reads them. The references say:
- only the owner (the creator) reads, peeks at and purges its queue; others get `ERROR_QUE_PROC_NOT_OWNED`;
- `DosOpenQueue` returns the owner's process id, which a writer needs to give the owner the element's data (`DosGiveSharedMem`);
- an element is the writer's address and length, an event code (`REQUESTDATA.ulData`) and a priority; `REQUESTDATA.pid` is the writer's process id; the data is not copied.

The data already reaches the owner: giveable shared memory lives in the session's shared arena (ADR-0049) at the same address in every process. What was missing is a way to find another process's queue and hand it an element's record.

## Decision

- **Names in a session table.**
  A process that creates a named queue records it in the session table `queues` (`<host pid> <start time> <OS/2 pid> <name>`, beside the session records of ADR-0090).
  A name a live other process holds is `ERROR_QUE_DUPLICATE`; closing the queue takes its line out; lines of processes that ended are dropped by whoever writes the table next and ignored meanwhile (`is_alive`:
  the same start time).
- **The owner listens.**
  The first named queue starts a listener on `queue-<host pid>.sock` in the session's pipe directory (where named pipes have their sockets, ADR-0022), served by a thread per writer (at most 64).
  The socket goes with the process (`NamedPipes::close_all`).
- **Writers.** `DosOpenQueue` looks in the process's own queues first, then in the table; the handle of another process's queue keeps a connection to its owner.
  `DosWriteQueue` sends the element's record (event code, address, length, priority, the queue's name) and returns the owner's code (`ERROR_QUE_NO_MEMORY`, `ERROR_QUE_INVALID_PRIORITY` as for a local write); `DosQueryQueue` asks for the count; `DosReadQueue`, `DosPeekQueue` and `DosPurgeQueue` are `ERROR_QUE_PROC_NOT_OWNED`; `DosCloseQueue` drops the handle.
- **Who wrote.** Each side checks the other through `SO_PEERCRED`:
  the writer that the socket's peer is the recorded owner (else `ERROR_QUE_INVALID_HANDLE`), the owner which host process connected, whose OS/2 id from the session records becomes `REQUESTDATA.pid` (a process without a record gets `ERROR_ACCESS_DENIED`).
  A writer cannot pass for another process.
- **Frames.** Requests and replies are length-prefixed frames, decoded strictly (`Request::decode`); a malformed one ends the connection.

## Warpine's choices (unverified)

- A queue is found across the whole session directory (the login's, ADR-0163), not only among a process's relatives.
- The limits: 1024 named queues in the table, 64 writers at once per owner, a 5-s wait for the owner's answer, names of at most 260 bytes.
- `DosQueryQueue` on another process's queue is allowed (the references list only reading, peeking and purging as the owner's).
- *(Replaced by the 2026-12-08 addendum: a package's process opens only its own package's queues.)*
  A package's process opens and writes to other programs' queues as it reaches their named pipes; the table is a file every process of the session may write, so a package could remove another program's line or record a name first (it gains no other program's elements:
  each writer checks the owner's socket).

## Consequences

- Servers and clients in separate OS/2 processes work as on OS/2.
- 16-bit programs share the same tables through `ne_que16.rs`.
- Tests:
  `queue_remote.rs` (the table, the frames, a writer reaching an owner through its socket, an impostor's socket refused); `samples/xqueue_test` (21 checks, 24 since the 2026-12-08 addendum:
  open, duplicate name, write with given memory, count, the owner-only calls, the owner reading the child's element).

## Addendum (2026-12-08): limits and packages (code review)

**Context.**
The code review of 2026-12-08 found that a full table pushed out its oldest line, whoever's it was, so a package could free a live program's name and take it; that idle writers could hold all 64 of an owner's places; that a writer sent a request again after any failure, a late answer included, so an element could go in twice; and that a package's process opened any program's queue.

**Decision.**
- **The table never pushes out a live owner's line.**
  `queue_remote::add_named` returns `ERROR_QUE_NO_MEMORY` when the table is full (1024) or the owner holds 64 names already (`MAX_QUEUES_PER_OWNER`); only dead owners' lines are dropped, and an owner's own stale line of the same name is replaced.
- **Connections.**
  An owner serves at most 64 connections, 8 from one writer process (by `SO_PEERCRED` pid), closes one idle for 30 s (`WRITER_IDLE`) and gives up a reply write after 5 s; a refused connection is closed at once.
  The writer connects again when it next asks and finds a stale cached connection with `poll`.
- **A request is sent once.**
  It goes again only on a connection the owner closed before taking it (end of file or reset with nothing answered, `EPIPE` on sending); a late or broken answer is `ERROR_QUE_INVALID_HANDLE`, not a resend.
  A frame is sent in one write.
  The wait runs in 100 ms steps and ends with `ERROR_INTERRUPT` when the thread is killed or the process ends (`Loader::killed_or_ending`); signals do not end it, since the owner may already hold the element.
- **Packages.** Table lines name the owner's package (`<pid> <start> <os2pid> <package> <name>`, `-` outside packages).
  A package's process (`inherit::confining_package`) opens only its own package's queues (`may_reach`), else `ERROR_QUE_NAME_NOT_EXIST`:
  the rule of `DesktopLink::confine`, checked in the writer's own process.
  This replaces the choice "a package's process opens and writes to other programs' queues as it reaches their named pipes"; a package can still record a name first.

**Warpine's choices (unverified):** the limits (64 names a process, 8 connections a writer process, 30 s idle), `ERROR_QUE_NO_MEMORY` for a full table, `ERROR_QUE_INVALID_HANDLE` for a late answer, `ERROR_QUE_NAME_NOT_EXIST` for a package.

**Round 2 (review of the fixes).**
- **The table's bound.**
  A line is at most `MAX_LINE_BYTES` (pid 10 + start 20 + OS/2 id 10 + `MAX_ID` + `MAX_QUEUE_NAME` + 5) and the table `MAX_TABLE_BYTES` (1024 such lines); `parse_table` refuses a package field longer than `MAX_ID`, `package_tag` writes `?` for an ID that cannot be a field, and `add_named` refuses (`ERROR_QUE_NO_MEMORY`) a name that would push the table past its bound.
  A queue table larger than its bound is an error, not an empty table:
  `SessionTables::read` returns `InvalidData` and keeps it (before, it was deleted and read as empty, which let anyone wipe it), `register_queue` refuses new names until it shrinks and `unregister_queue` leaves it alone.
  This holds for every caller of `SessionTables::read`: shared memory, suballocation, the user profile, the signal focus (ADR-0093 addendum) and queues.
- **Each package's processes together record at most 128 names** (`MAX_QUEUES_PER_PACKAGE`; processes outside packages are not counted together).
- **The owner's side of the package rule.**
  An owner outside packages refuses writers in another mount namespace (`owner_serves`, `/proc/<pid>/ns/mnt` through `bus::server::namespace_of`):
  every request from such a writer is `ERROR_ACCESS_DENIED`. See the TODO for what it cannot tell.
- **A wait for the connection** another thread of the writer uses (`RemoteQueue::lock_conn`) runs in 10 ms `try_lock` steps and ends with `ERROR_INTERRUPT` when the thread is killed or the process ends.
- Warpine's choices (unverified): the 128 names a package, the table's byte bound, `ERROR_ACCESS_DENIED` from the owner.
- Tests:
  `queue_remote.rs` `the_table_stays_within_its_bound`, `an_oversize_table_refuses_new_names_and_is_kept`, `a_package_records_at_most_its_quota`, `an_owner_outside_packages_refuses_a_writer_in_another_namespace`, `a_wait_for_the_connection_can_stop`; `session_threads.rs` `tables_see_live_processes_and_go_with_the_last_one`.

**Not yet (`doc/TODOs.md`):**
an owner inside a package cannot tell a writer outside packages from another package's, and without namespaces (or where the writer's namespace cannot be read) only the writer checks; a package with 8 or more busy processes can still fill an owner's places.

**Tests:**
`queue_remote.rs` `a_full_table_refuses_new_names_and_keeps_the_old`, `idle_and_excess_writers_are_let_go`, `writer_places_are_counted_per_process`, `a_late_answer_is_not_asked_twice_and_a_wait_can_stop`, `a_package_reaches_only_its_own_packages_queues`; `samples/xqueue_test` now has 24 checks (64 names a process, then `ERROR_QUE_NO_MEMORY`, then room again once they are closed).

## Addendum (2026-12-10): names a package takes first, and many writers of one package

- **A package's earlier record of a name no longer keeps a process outside packages from it.** `add_named` refuses a name only when a holder blocks it:
  any holder for a package's process, a holder outside packages for a process outside packages.
  So a server outside packages starting after a package took its name still records it.
  `find_remote_queue` takes, of the name's live holders the writer may reach (`may_reach`), its own package's first, then one outside packages, then a package's (`choose_holder`):
  clients outside packages reach the server, not the package that took the name first; a package's own processes still reach its own.
  A package's queue whose name nobody outside packages holds is reached from outside as before.
- **One package's processes share 16 places of an owner's 64.**
  The owner counts the connections of writers in another mount namespace than its own by that namespace (`Serving::by_namespace`, `MAX_CONNECTIONS_PER_NAMESPACE`), which the kernel gives, not the writer; 8 per process still hold.
  A package with many processes can no longer take all 64; where the namespace cannot be read, only the per-process count holds.
- **Not done: the trusted package record** the TODO proposed (written by the anchor into the guarded directory).
  An owner inside a package, the case it was for, cannot read the guarded directory either: packages are not granted it (ADR-0169).
  It needs packages granted read access there first, which is a decision of its own; `doc/TODOs.md` keeps it.
- **Warpine's own (unverified):** the order of holders, 16 places per namespace.

## Addendum (2026-12-10, part 2): trusted package records

The user chose a read-only grant of the guarded session directory to packages (2026-12-10), so the record the first part left can be built.

- **The record:** `pkg-<host pid>` = `<start time> <package id>` in the guarded directory (`session_threads.rs`: `write_package_record`, `package_of`).
  - A package's anchor writes it as its process inside starts, before that runs guest code. Without namespaces, the process writes its own before it confines itself.
  - It is removed when the anchor's process ends, and swept with the session.
- **Who can write it:** only unconfined Warpine code writes these records. Packages get the directory read-only (their Landlock grants, and so their namespace's bind mounts).
- **The owner's check:** `owner_serves` takes a writer's recorded package first.
  A recorded writer is served only by its own package's owner, so an owner inside a package now refuses another package's writer, which it could not tell from one outside packages.
  Without a record the namespaces decide as before.
- **Left (unverified, `doc/TODOs.md`):** a process a package's process starts without an anchor of its own (without namespaces, where its starter is already confined) has no record. There the namespace and the writer's own check remain.

## Addendum (2026-12-11): a line's package is checked

The table is in the session directory, which packages may write, so a package's process could write its line with package `-`:
the real server's `DosCreateQueue` then got `ERROR_QUE_DUPLICATE`, and clients outside packages could pick the package's queue (code review 2026-12-11).
Before `add_named` weighs a line and before `choose_holder` ranks one, `trust_packages` sets its package from what a package cannot write:

- the guarded package record of its owner (`package_of`, its start time the line's), where there is one;
- for a reader outside packages, a `-` line whose owner is in another mount namespace is a package's that cannot be told (`UNKNOWN_PACKAGE`): packages run in namespaces of their own (ADR-0169).

Left: where packages run without namespaces, a package's descendant (which writes no record of its own) can still claim `-` (unverified; the table is written back as it was read, with the writer's own line added).

Test: `a_line_cannot_claim_to_be_outside_packages`.

