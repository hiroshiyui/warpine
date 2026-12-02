# ADR-0143: Help for objects and a first help window

- **Status:** Accepted
- **Date:** 2026-12-02
- **Sources:**
  - IBM's *Workplace Shell Programming Reference* (`doc/references/os2toolkit/`, cited only): `wpDisplayHelp`, `wpQueryDefaultHelp`, `wpSetDefaultHelp`, `wpclsQueryDefaultHelp`, `wpMenuItemHelpSelected` and the `HELPPANEL` setup string;
  - the PM Reference (the Help Manager: `WinCreateHelpInstance`, `HM_DISPLAY_HELP` with `HM_RESOURCEID` / `HM_PANELNAME`, `HM_DISMISS_WINDOW`, the `HMERR_*` codes);
  - Open Watcom's `pmhelp.h` (`vendor/watcom/h/os21x/`) for the constants' values;
  - Open Watcom's `wipfc` (ADR-0132) for the panel-number and panel-name tables.

## Context

The object pop-up menu's Help item, `wpDisplayHelp` and the other help methods are still missing. They show help panels through the Help Manager, and Warpine has no help viewer. The HELPMGR calls only record their arguments, `HM_DISPLAY_HELP` shows nothing, and the INF / HLP reader (ADR-0132) gets only a panel's plain text. The Reference says the shell displays an object's help "on a help instance managed by the shell".

OS/2's own object help is in `WPHELP.HLP`, which is IBM's file and cannot be shipped.

## Decision

1. **The help methods.** `WPObject` gets the five methods as the Reference describes them, with these behaviours:
   - `wpclsQueryDefaultHelp` gives the class's panel in Warpine's help library;
   - `wpSetDefaultHelp` (and the `HELPPANEL=` setup key) sets the object's own panel, which is kept with its state;
   - `wpQueryDefaultHelp` gives the object's panel, else its class's;
   - `wpDisplayHelp` shows the panel on a help instance that `libwps` makes once per process (the "shell's" instance);
   - the pop-up menu's Help item (`WPMENUID_HELP`) shows the default panel;
   - `wpMenuItemHelpSelected` returns FALSE in `WPObject`, as documented.
2. **A first help window.** A help instance's procedure handles `HM_DISPLAY_HELP` and `HM_DISMISS_WINDOW`:
   - **Finding the panel:** a panel is found by number (`HM_RESOURCEID`, through the file's panel-number table) or by name (`HM_PANELNAME`, through the panel-name table).
   - **Finding the library:** each name in HELPINIT's library list (blank-separated) is looked for as given, then in the directories of the process's `HELP` environment variable, then among Warpine's built-in libraries.
   - **The window:** a non-modal window on the desktop, with the panel's title as its caption and its plain text in a read-only MLE. Each instance has one window, which shows its latest panel.
   - **Results:** a missing library returns `HMERR_OPEN_LIB_FILE`, an unreadable one `HMERR_INVALID_LIB_FILE`, and an unknown panel `HMERR_PANEL_NOT_FOUND`; success returns 0.
   - **Left for the help viewer:** formatting, links, the index and contents, `HM_EXT_HELP` and the help tables' F1 panels stay in the help-viewer TODO.
3. **Warpine's own `WPHELP.HLP`.** The library is IPF source written for Warpine (our own text, CC-BY-SA 4.0 like the assets pack, ADR-0141), in `assets/help/wphelp.ipf`. It is compiled by the pinned `wipfc` into `assets/help/wphelp.hlp`, which is committed and embedded with `include_bytes!`. A test recompiles it when Open Watcom is installed and compares the bytes. Its panel numbers are Warpine's own.

## Consequences

- Objects' Help works on a desktop, and every program's help library shows its panels as plain text, which is a first step of the help viewer.
- The built-in library is found without a file on drive C, and a program can still ship its own `WPHELP.HLP` on the `HELP` path.
- Unverified (`doc/unverified.md`):
  - the search order of help libraries;
  - the help window's look (caption, plain MLE) and one window per instance;
  - the panel numbers in `WPHELP.HLP` and what each class shows;
  - that `HM_PANELNAME` also finds `id=` names (wipfc puts both in the table);
  - that the Help item shows the default panel, not a submenu (Help index, General help, Using help).
