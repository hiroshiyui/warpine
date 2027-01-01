# ADR-0224: A desktop server that comes back

- **Status:** Accepted (the user chose to build it, 2026-12-22); round fifty-three
- **Date:** 2026-12-23
- **Deciders:** the maintainer (that it is built), with Claude (the choices below).
- **Amends:** ADR-0052 ("a lost connection ends its PM program"), ADR-0151 addendum (the notice of a lost desktop)
- **Extends:** ADR-0223 (session services that die)
- **Sources:** none: OS/2's Presentation Manager is no separate process. Warpine's own design, unverified.

## Context

The desktop server is the session's largest single point of failure: when it
crashes or is killed, every PM program of the login ends with it, unsaved work
included. The programs themselves lose nothing needed to go on: their windows,
surfaces and message queues are their own; the server holds pictures of them.

What only the server holds:
- the **slot** of each program, the prefix of all its window handles, which
  its own guest code and other programs keep;
- **session tables** whose handles programs keep: switch list, system atoms,
  drag string handles;
- the system colours and country set in this session; the clipboard's
  metafile and serials; the stacking and the active frame.

## Decision

1. **A server that ends on purpose ends the programs, as today** (window
   closed, script `quit`, a signal). One that dies is replaced.
2. **A record tells the two apart** and carries what a new server needs:
   `desktop.state` in the services directory (0600, out of packages' write
   reach), written whole to a new file and renamed when its content changed:
   before a program is told a handle, at once when one comes or goes, and
   otherwise at most each 20 ms (a large record: a twentieth of the server's
   time). Removed at every end on purpose,
   the forced exit after a signal included. No record: the program ends.
3. **It holds** each client's slot, process id, start time, namespace and
   confinement; the switch list, atoms and strings with their owners and
   counts; colours; country; the clipboard's serials. **Not the clipboard's
   text or metafile** (may be private): the new server reads the host's text,
   and a program that set the metafile still has it. It also holds the scale and
   the size of the desktop. A record none of whose programs still runs is of
   a session that is over, and is not taken up.
4. **A program takes back only its own slot.** `Rejoin`, in place of `Hello`,
   names the slot it had; the server gives it only when the record's process
   id and start time are those of the connection's peer (SO_PEERCRED), and
   restores its confinement from the record. Otherwise the connection is
   refused. Slots in the record are held back from new programs as long as
   their process runs (looked at each second), then cleaned up as programs
   that left. The server does not end while it waits for one.
5. **The link lives on.** `DesktopLink` keeps its identity and changes its
   connection inside, so its ~50 users need no change. Calls waiting when the
   server died fail as with any lost program; none is sent again (ADR-0223's
   rule 1). Input sent and not read is dropped; keys and buttons the program thinks are
   held are let go, a button where the pointer was last. What it sends while no server runs is dropped, but for
   the notes to the server nobody awaits an answer to (switch list entries,
   the colours, the country; at most 256), which the next server gets. Input tokens and call numbers
   start at random, so that a late answer to the old server names nothing.
6. **The program sends everything again:** its pixmaps (the memfds are its
   own), its whole `Update`, pointer, text kind, text area, capture, system-modal box, and the
   clipboard's text it knows, taken only when the server has none.
7. **Who starts it:** the first program under the desktop lock, as now. A
   package's process inside its sandbox starts none; it waits for the one
   another program, or its own anchor outside, starts. After 15 s without
   one the program ends as before.
8. **No loop:** the next server writes the death down before anything else,
   and one that dies as it starts is followed by the next. A third death within a minute ends the programs with today's
   notice, as a picture that kills the server would kill the next one too.

## Consequences

- A crash of the server costs a moment, not the unsaved work.
- **Lost:** the clipboard's metafile (programs see it empty), keys and clicks
  not read yet, a drag in progress, calls in flight (they fail, ADR-0223).
- A GUI script (tests) goes on where it was; what was due meanwhile is over.
- The record is an input of the server: strictly decoded, at most 8 MB, not
  followed through a link, fuzzed (`desktop_state`). A larger session has no
  record, and its programs end as before; so that no package can bring that
  about alone, one holds at most 1 MB of atom and string names.
- Protocol 35. Programs and server of different versions do not mix, as
  before.
- The numbers (three deaths, a minute, 15 s, 20 ms, 256) are Warpine's own
  and untested against real crashes: servers are killed in the tests.

## Addendum, 2027-01-01: a small record never waits

Before a program was told a handle, the record was left for later once a write had taken more than a millisecond: on a busy disk a server that died took atoms with it that programs already had.
Now the size decides: up to 64 KB, which nearly every session's has, is always written first; a larger one waits its turn as before.

## Alternatives considered

- **The programs elect one of them to host the desktop.** No separate server
  to lose, but a program's crash would then take the desktop with it.
- **A second server standing by.** Twice the memory for a rare event, and the
  state would still have to be handed over.
- **The clipboard's contents in the record.** It may hold a password; a file
  outlives the session.
