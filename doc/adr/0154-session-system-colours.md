# ADR-0154: One system colour table for the session, in the desktop server

- **Status:** Accepted
- **Date:** 2026-12-03

## Context

The PM Reference describes the system colours as one set for the whole system. `WinSetSysColors` changes them, and "all windows in the system are invalidated".
In Warpine, though, each OS/2 process is a host process (ADR-0020) with its own window manager and its own `SysColorTable` (ADR-0149).
So one program's `WinSetSysColors` changed only that program's windows.

The desktop's background has a second problem.
The session's desktop server draws it (ADR-0052), and the server had no table, so the background stayed Warp 3's teal whatever `SYSCLR_BACKGROUND` said.
The ADR-0149 addendum left both open for a decision of their own.

## Decision

1. **Where the table lives.** The desktop server keeps the session's table (`Server::sys_colors`, the same `SysColorTable` type).
   Each program still keeps its own copy, so `WinQuerySysColor`, presentation spaces and controls read it without a round trip.
   The copies follow the server's table.
2. **A change.** `WinSetSysColors` changes the program's own copy, as before, and posts `WM_SYSCOLORCHANGE`.
   Then the program's GUI thread sends `ClientMsg::SysColors` to the server, carrying the options and each changed index once, with its value now. The server:
   - checks every index (a wrong one disconnects the client, like any malformed message);
   - applies `LCOL_RESET` first, then the pairs;
   - sends `ServerMsg::SysColors` to every other program, with the options and the whole table (`SYSCLR_CSYSCOLORS`, 41 entries).
3. **Other programs.** A program that receives `ServerMsg::SysColors` takes the table into its copy, posts `WM_SYSCOLORCHANGE` with the options and repaints, as for its own change.
4. **New programs.** A program that connects after a change gets `ServerMsg::SysColors` (options 0) right after its welcome, unless the table still has its defaults.
5. **The desktop.** The desktop is drawn in `SYSCLR_BACKGROUND`. The colour is one process-wide value in the compositor (`desktop_bg`), set when it changes:
   - by the server, from the session's table;
   - with `WARPINE_DESKTOP=local`, by the program itself, from its own table.
6. **Protocol.** The desktop protocol goes to version 13. The client message has tag 14 and carries at most 41 pairs. The server message has tag 110 and must carry exactly 41 colours. The fuzz target `desktop_proto` covers both.

## Consequences

- The colours are now the session's, as the reference describes. `samples/pm_session_colors_test` covers this:
  one program changes `SYSCLR_BACKGROUND` and `SYSCLR_WINDOW`, and another program in the session gets `WM_SYSCOLORCHANGE`, reads both new colours, and sees the desktop redrawn (`gui_system_colours_are_the_sessions`).
- The table lives as long as the server, that is, the session. It is not saved: a new session starts from Warp 3's colours. Saving it belongs with the configuration program (`doc/TODOs.md`).
- A program that starts just after a change may read the old colours until the server's message arrives; its windows then repaint.
- Two programs that change colours at the same moment: each index ends with the last value the server applied.
- Without a desktop server (headless runs), each process keeps its own table, as before.
- **Warpine's own (unverified):** the server as the table's keeper; the ordering above; no persistence; a new program's colours arriving after its welcome.
