# ADR-0148: Warpine's own applications, starting with a text editor

- **Status:** Accepted (the MLE and the editor done; the editor's help panels wait for shipping)
- **Date:** 2026-12-03

## Context

Warpine is meant to be the base of a Free Software platform, not only a way to run old programs. A platform needs a few basic applications of its own. The project's owner decided (2026-12-03) that:

- the first one is a plain text editor;
- there will be no separate file manager, because the Workplace Shell's folders already are the in-system file manager. That work goes on through the WPS: its Drives folder and a Workplace Shell process.

The editor needs a home in the tree, a build and, later, a way onto users' drives.
The editor also needs more of the multi-line entry field (`WC_MLE`) than Warpine has today.
Of the `MLM_*` messages, only the selection, word wrap, read-only, cut, copy, paste and clear are handled.

## Decision

**1. Where applications live.**
- Warpine's own applications live in `apps/<name>/`, separate from `samples/`. Samples test Warpine; applications are for people to use.
- Each application is guest code built with Warpine's C SDK (`sdk/os2.mk`) by GCC or clang, as `wps_object_test` is (ADR-0101): C, PM calls only through `<os2.h>`, resources compiled by `os2rc`, help compiled by wipfc.
- `make -C apps` builds them. `apps/README.md` lists them.

**2. How they are tested.** Each application has a scripted integration test, which drives it under a GUI script as the samples are driven:
the steps a user takes, then checks on the files it wrote and on golden pictures. An application has no ok/FAIL lines of its own.
The API calls it relies on get their own Open Watcom sample, as any API change does.

**3. Shipping is not decided yet** (decided by ADR-0150: `C:\WARPINE\APPS\<NAME>`, `make -C apps install`). Putting the applications onto drive C:
(for example `C:\WARPINE\APPS`) and showing them as Workplace program objects waits for the Workplace Shell process and self-contained application bundles (`doc/TODOs.md`).
Until then they are run from the build directory.

**4. The text editor** (`apps/textedit`, `TEXTEDIT.EXE`, titled "Text Editor").
- **Look and name:** its own; it does not copy IBM's System Editor (`E.EXE`) or the Enhanced Editor, in name, look or keys beyond the PM conventions.
- **The window:** a standard frame whose client holds an MLE, a menu bar and an accelerator table.
- **File:** New, Open… and Save as… (`WinFileDlg`), Save, Exit, and "save changes?" when the text is modified (`WinMessageBox`).
- **Edit:** Undo, Cut, Copy, Paste, Delete, Select all, Find… and Find next.
- **Options:** Word wrap and Font… (`WinFontDlg`, applied as `PP_FONTNAMESIZE`).
- **Help:** panels in its own help library (`textedit.hlp`, our own text), shown through the help viewer (ADR-0146).
- **The title bar:** the file's name, with an asterisk while the text is modified.
- **Text:** read and written in the process codepage, line ends kept as the file has them (CR LF by default).

**5. The MLE first.** The MLE gains the PM Reference's messages the editor needs:
- `MLM_QUERYCHANGED` / `MLM_SETCHANGED`;
- `MLM_UNDO` / `MLM_QUERYUNDO` / `MLM_RESETUNDO`;
- `MLM_QUERYTEXTLENGTH`, `MLM_SETTEXTLIMIT` / `MLM_QUERYTEXTLIMIT`;
- `MLM_INSERT` / `MLM_DELETE`;
- `MLM_SEARCH` with `MLE_SEARCHDATA`;
- the `MLN_CHANGE` notification.

Each is checked by an Open Watcom sample. This step is a commit of its own, before the editor.

## Consequences

- Warpine ships a program people can use, and it exercises the MLE, the standard dialogs, the clipboard, menus, accelerators and the help viewer together.
- The MLE work helps every OS/2 program that uses an MLE, not only the editor.
- A new top-level directory and build target. CI builds `apps/` with GCC and clang, as it builds the SDK samples.
- **Warpine's own (unverified):** the editor's menus, keys, title format and line-end handling; the undo depth (one level, as the PM Reference describes `MLM_UNDO`'s single undo, until an ADR says otherwise).

## Addendum (2026-12-03): the first Text Editor

- **What it has.** `apps/textedit` has the menus, keys, dialogs and title described above, except Help. Its Help menu has only About for now:
  its own `.HLP` needs to sit where the help manager finds it (beside the program on drive C:, or on `HELP`), which waits for shipping.
- **Keys.** The MLE gains Ctrl+Home / Ctrl+End, the start and end of the text, from the PM Reference's MLE keys.
- **Test.** `text_editor_built_by_gcc_and_clang_edits_and_saves` builds the editor with GCC and clang, edits, saves, finds, and answers the save prompt.

## Addendum (2026-12-03): the MLE's scroll bars and lines

- **Scroll bars.**
  An MLE with `MLS_VSCROLL` / `MLS_HSCROLL` creates `WC_SCROLLBAR` children it owns, inside its border beside and below the text, as the PM Reference shows them.
  Their notifications, and the wheel's `WM_VSCROLL`, come to the MLE and move its view; the owner gets `MLN_VSCROLL` / `MLN_HSCROLL`.
- **The view and the caret.** Until now the view was put round the caret at every paint, so nothing else could move it.
  Now the MLE remembers the selection and text length it last followed:
  the view follows the caret when they change, and otherwise stays where the scroll bars, the wheel or `MLM_SETFIRSTCHAR` put it.
  Only the caret's line used to scroll sideways; now the whole view does, by pels, as a scroll bar needs.
- **Lines.**
  `MLM_QUERYLINECOUNT`, `MLM_CHARFROMLINE`, `MLM_LINEFROMCHAR`, `MLM_QUERYLINELENGTH`, `MLM_QUERYFIRSTCHAR` and `MLM_SETFIRSTCHAR` count lines as rows shown, so with word wrap a paragraph is several lines.
  `MLS_LIMITVSCROLL`'s name implies that by default the view scrolls further than the last line at its bottom: the last line can reach the top.
- **Long texts.** Window texts were read up to 4096 bytes; an MLE's text (and so every window's) is now read up to 1 MB, the size `MLM_INSERT` already took.
- **Test.**
  `samples/pm_mle_scroll_test` scrolls through the Universal Declaration of Human Rights (from the United Nations' site, bound as a resource), with and without word wrap, by messages, a click on a scroll bar and the wheel; `gui_mle_scroll_bars_match_golden` holds its picture.
- **Warpine's own (unverified):** see `doc/unverified.md` (the ids and width of the bars, the steps, the follow rule, the answers out of range).

## Addendum (2026-12-03): recent files and encodings

- **Recent files.** The File menu lists the last four files opened or saved (`~1` … `~4`, the rest disabled).
  Choosing one opens it again, after asking to save changes.
  The list is kept in the user profile (`PrfWriteProfileData`, application `TextEditor`, key `Recent`, one path per line).
  - The items are inserted after Save as through the File pull-down's handle (`MM_QUERYITEM`'s `hwndSubMenu`, ADR-0155), with a separator before them.
    (At first they were four fixed items renamed with `MM_SETITEMTEXT`, until pull-downs had handles of their own.)
- **Encodings.** Options > Encoding sets how files are read and written:
  - the process codepage, as they are (the default);
  - UTF-8, IBM-850 or Windows-1252, converted to and from the process codepage with UCONV's `UniUconvToUcs` / `UniUconvFromUcs`. Characters the target lacks are substituted.
  
  A file that is not valid in the chosen encoding is refused with a message. The choice is kept in the profile (key `Encoding`).
- **The SDK** gains `os2/uconv.h` (`UniChar`, `UconvObject`, `UniCreateUconvObject`, `UniFreeUconvObject`, `UniUconvToUcs`, `UniUconvFromUcs`, the `ULS_*` codes), which `os2.h` includes, and `uconv.h` beside it, after IBM's public ULS reference.
- **Test.** `text_editor_built_by_gcc_and_clang_edits_and_saves` chooses UTF-8, edits a UTF-8 file, reopens it from the recent files and saves it in codepage 437.
- **Warpine's own (unverified):** the four entries, the profile keys, the encodings offered.

## Addendum (2026-12-09): the toolbar, and Redo

The project's owner asked for a toolbar with the common commands of a plain text editor, at least New, Open, Save, Undo and Redo.

- **The toolbar** is a strip 30 pels high along the top of the client, with the MLE below it. It holds a row of push buttons with pictures, 26 × 26 pels (ADR-0164's icons through `WrpLoadIcon`, as `BTNCDATA.hImage`), in groups:
  - New, Open, Save (`document-new`, `document-open`, `document-save`);
  - Undo, Redo (`edit-undo`, `edit-redo`);
  - Cut, Copy, Paste (`edit-cut`, `edit-copy`, `edit-paste`);
  - Find (`edit-find`).
- **The buttons** are `BS_PUSHBUTTON | BS_MINIICON | BS_NOPOINTERFOCUS`: plain PM controls, so a click leaves the focus in the text.
  Each button's ID is its menu item's command, so `WM_COMMAND` reaches the same code, and F1 on a button finds the item's help panel.
  The client paints the strip in `SYSCLR_BUTTONMIDDLE`, with a `SYSCLR_BUTTONDARK` line below it.
- **Show toolbar** (Options) hides or shows the toolbar, kept in the user profile (key `Toolbar`).
- **Redo** (Edit, Ctrl+Y) takes back an Undo. The MLE keeps one change, and a second `MLM_UNDO` redoes it, so the editor tracks whether the last `MLM_UNDO` took a change back:
  - Undo is enabled while there is a change to take back, Redo while one was taken back;
  - a change the user makes ends Redo;
  - the menu items and the buttons are greyed alike;
  - Ctrl+Z no longer redoes; Ctrl+Y does.
  
  The MLE's `MLN_CHANGE` from the editor's own `MLM_UNDO` can come after the call returns. A `WM_USER + 1` posted after it marks the end of the editor's own change.
- **Test.** `text_editor_built_by_gcc_and_clang_edits_and_saves` types, undoes, redoes and saves from the toolbar, then undoes before a save. The `textedit_help` golden shows the toolbar, and the README's screenshot is retaken.
- **Warpine's own (unverified):** the strip's look and size, the buttons' order and groups, the icons chosen, one level of Redo. Undo with more than one level is a separate decision (an MLE extension, its own ADR).

## Addendum (2026-12-09): Replace

The project's owner asked for search and replace. Find (Ctrl+F) and Find next (F3) were there already.
Edit > Replace (Ctrl+H, and a toolbar button after Find with Breeze's `edit-find-replace`) opens a dialog that stays open while the user works:
Find what, Replace with, Match case, and the buttons Find next, Replace, Replace all and Close. The texts and the case setting are shared with Find.

- **Find next** selects the next match after the selection (`MLM_SEARCH` with `MLFSEARCH_SELECTMATCH`).
- **Replace** replaces the selection with `MLM_INSERT` when the selection is a match, then selects the next one.
- **Replace all** counts the matches from the start, then replaces them all with `MLFSEARCH_CHANGEALL` (the PM Reference's `MLE_SEARCHDATA` `pchReplace`), and reports how many in a message.
  The MLE makes that one change, so one Undo takes it all back.
- **Test.** `text_editor_built_by_gcc_and_clang_edits_and_saves` runs Replace all in any case, undoes it, and runs Find next and Replace with Match case.
- **Warpine's own (unverified):** the dialog's layout and its staying open; Replace all from the start of the text (not from the cursor); the count message.

## Addendum (2026-12-09): Undo and Redo through the MLE's history

ADR-0174 gives the MLE an undo history as Warpine's own messages. The Text Editor asks for 100 levels:
Undo is `MLM_UNDO` and Redo `MLM_WRPREDO`, each greyed by `MLM_QUERYUNDO` / `MLM_WRPQUERYREDO`.
The toolbar addendum's one-level bookkeeping (the "undone" state and its posted `WM_USER + 1`) is gone.

## Addendum (2026-12-09): pictures in the File and Edit menus

Pull-downs now size to their items, an owner-drawn item to the width its owner measures. So the File and Edit menus show the icon library's picture of each command, as the toolbar does.

- **Owner-drawn items.**
  Every item of the two menus is `MIS_TEXT | MIS_OWNERDRAW` (in `textedit.rc`, and the recent files as they are inserted), so labels line up whether a row has a picture or not.
  The item keeps its text, so its mnemonic still chooses it.
- **`WM_MEASUREITEM`.** A row is 20 pels high (a 16-pel picture and 2 pels around). It is as wide as the picture's place, the label (`GpiQueryTextBox`), its key text and the room around them.
- **`WM_DRAWITEM`.** The row is drawn as Warpine draws a native one: the menu's face, or when highlighted `SYSCLR_MENUHILITEBGND` in a one-pel sunken frame.
  Then come the picture (half-toned when disabled), the label with its mnemonic underlined, and the key text at the right, in the menu's text colours.
- **Pictures:**
  `document-new`, `document-open`, `document-save`, `document-save-as`, `application-exit`, `edit-undo`, `edit-redo`, `edit-cut`, `edit-copy`, `edit-paste`, `edit-delete`, `edit-select-all`, `edit-find`, `edit-find-replace`.
  Find next and the recent files have none.
- **Test.** `text_editor_built_by_gcc_and_clang_edits_and_saves` chooses Edit > Select all and Edit > Cut by their mnemonics. The `textedit_edit_menu` golden shows the open Edit menu.
- **Warpine's own (unverified):** the row height, the picture's and the text's places, the pictures chosen.

## Addendum (2026-12-13): the applications as WE programs

WE (ADR-0179, ADR-0180) is meant for new native programs, Warpine's own first. So the Text Editor and the command-line tools are built as WE programs too:

- **Build.**
  `make -C apps we` builds each application as `<name>_we.exe` beside its 32-bit program (the Workplace Shell, since round eight W5, as `we/wpshell.exe` linked with `$(OS2_WE_WPS_DLL)`, `install-we` putting both in `C:\WARPINE\SHELL`) (`$(OS2_WE_CFLAGS)`, `lx-link --we`, `$(OS2_WE_CRT0)`, `$(OS2_WE_LIBC)`; the Text Editor's resources through `os2rc` as before), with GCC or clang (`CC=clang`).
  `make -C apps install-we` installs them in their 32-bit programs' places on drive C, under the same names. The 32-bit programs stay the default:
  `make -C apps`, `install` and the package are unchanged.
- **One source for both widths.** What 64-bit code needed:
  - `MRESULT`s read as integers through `LONGFROMMR` (the editor's `(BOOL)WinSendMsg(...)`), and the SDK's own macros that cast one to an integer (`WinCheckButton`, `WinQueryButtonCheckstate` in `pmctl.h`; `WinCheckMenuItem`, `WinIsMenuItemChecked`, `WinEnableMenuItem`, `WinIsMenuItemEnabled`, `WinSetMenuItemText`, `WinIsMenuItemValid` in `pm.h`), the same values for 32-bit code;
  - the network tools: a WE program's sockets are TCPIP64's POSIX ones, without TCP/IP 4.0's `gethostbyname`, `inet_addr`, `inet_ntoa` and `soclose` (ADR-0181).
    `apps/common/net.h` closes a socket and types an address's length alike at both widths; PING resolves through `inet_pton` / `getaddrinfo` and prints through `inet_ntop` at both (TCP32DLL has them too); HOSTNAME finds `gethostname` in `<unistd.h>`; HOST keeps TCP/IP 4.0's calls at 32 bits (for the aliases) and asks `getaddrinfo` / `getnameinfo` as a WE program, each address once.
- **Warpine's side:** two structures a WE program lays out at 64 bits were read at 32-bit places (ADR-0188 addendum 6): `MLE_SEARCHDATA` (Find and Replace) and a help table named by `MAKELONG(id, 0xFFFF)` (F1).
- **Warpine's own (unverified):** the `_we.exe` names and `install-we` replacing the 32-bit programs; a WE HOST naming no aliases.
- **Tests.**
  `text_editor_built_as_we_by_gcc_and_clang_edits_and_saves` runs the 32-bit test's sessions on the WE build from GCC and clang, against the same golden pictures (`textedit_help`, `textedit_edit_menu`);
  `hostname_and_host_built_as_we_by_gcc_and_clang`, `find_sort_and_more_built_as_we_by_gcc_and_clang` and `ping_built_as_we_by_gcc_and_clang_pings_the_loopback_address` give the WE tools the 32-bit tests' inputs and check the same lines.

## Addendum (2026-12-16): RIIR step 1, FIND, SORT and MORE in Rust

Round eight T1. ADR-0148 makes Warpine's applications C on the SDK.
The RIIR evaluation of 2026-12-15 (`doc/TODOs.md`) found three tools small enough to port first, needing only files, the console, VIO and KBD, which the Rust SDK covers at both widths.

- **What changes.** `apps/find`, `apps/sort` and `apps/more` become Rust crates (`Cargo.toml`, `src/main.rs`) on `warpine-os2` and `warpine-os2-rt`. Their C sources and `apps/common/lines.h` are removed.
- **One behaviour.** The Rust programs keep the C ones' lines and exit codes exactly, at both widths. `find_sort_and_more` and its WE twin check them with the same inputs as before.
- **Build.** Each tool's Makefile builds it with cargo, the guest crates' pinned nightly (`nightly-2026-11-15`, `-Z build-std`) and the custom targets:
  `make` gives `<tool>.exe` (`i686-warpine-os2`), `make we` gives `<tool>_we.exe` (`x86_64-warpine-we`), and `install` / `install-we` put them in `C:\WARPINE\BIN` as before.
  - The linker is this build's `lx-link` (`LX_LINK`), put first on cargo's `PATH`, as the targets name it.
  - Without that toolchain (`rustup` and its `rust-src`), or without `lx-link`, a tool is skipped with a message, as a missing `lx-link` skips the C tools.
  - `CC` no longer matters to them: the test builds them once, not once per C compiler.
  - Nightly is needed for the build, not for the code:
    only nightly reads a custom target from a file (`-Z json-target-spec`) and builds `core` / `alloc` for one (`-Z build-std`).
    The developer guide's Rust guests section explains it (*Why nightly*).
- **What the SDK gains, for any Rust program.**
  - `warpine_os2::file`: `File` (read-only `DosOpen`, `read`, closed on drop), `read_stdin`, `handle_type` (`DosQueryHType`), `stdout_is_screen`, and `Stdout`, the standard output buffered as C's `stdout` (4 KB, `write!`).
  - `warpine_os2::text::Lines`: lines of any length without their line end, telling whether each had `\r\n`, ended for good by a Ctrl+Z, as `lines.h` read them.
  - `warpine_os2::process::args`: the program's arguments split as Open Watcom's and the SDK's C runtime split them (spaces, double quotes), and `command_tail`, the raw tail as typed (FIND tells a quoted `"/V"` from the option).
  - `warpine_os2::vio::mode` (`VioGetMode`'s rows and columns).
- **The runtime's allocator.** `warpine-os2-rt` gave every allocation its own `DosAllocMem`, a page at least, so a SORT of many short lines would use a page each.
  Small allocations now come from size classes (16 bytes to 32 KB, powers of two) carved from 1 MB blocks, with a free list for each class behind a spin lock.
  Larger ones keep their own `DosAllocMem`. Freed blocks go back to their class, never to the system. Warpine's own choice (unverified).
- **Kept in C:** PING, HOSTNAME and HOST (their 32-bit builds wait on socket bindings outside `os2.h`), the Text Editor, the Workplace Shell and System Setup, as the RIIR evaluation says.

## Addendum (2026-12-17): RIIR step 2, PING, HOST and HOSTNAME in Rust

Round nine T2. Step 1 kept the network tools in C because `warpine_os2::net` served only TCPIP64, WE programs' sockets. The bindings of TCP/IP 4.0's calls have been in `warpine_os2_sys::sockets` since round eight T3.

- **What changes.** `apps/ping`, `apps/host` and `apps/hostname` become Rust crates, built by `apps/common/rust_tool.mk` like step 1's tools. Their C sources and `apps/common/net.h` are removed.
- **`warpine_os2::net` at both widths.** A private `ffi` module gives every call one signature. For a 32-bit program it calls TCP/IP 4.0's (SO32DLL / TCP32DLL:
  `soclose`, `int` lengths, non-`const` pointers, BSD 4.3 socket addresses with a 16-bit family); for a WE program it calls TCPIP64's POSIX ones as before.
  The SDK gains, for any Rust program:
  - `IcmpSocket` (raw ICMP or ICMPv6, `send_to`, and `recv_from` with a wait through `select`);
  - `lookup` (a family: `Any`, `V4` or `V6`; each address once; the canonical name, `AI_CANONNAME`);
  - `name_of` (`getnameinfo` with `NI_NAMEREQD`).
- **One behaviour.** The Rust tools keep the C ones' lines and exit codes. Fifteen cases were run with the C builds and the Rust builds, at both widths, before the C sources went, and every one matched but the round-trip times:
  - HOSTNAME;
  - HOST of a name, an IPv4 and an IPv6 address, an unknown name, a bad address, and its usage lines;
  - PING of IPv4 and IPv6 loopback addresses, an unknown host, an address that does not answer, no data and too much data, and its usage line.

  `hostname_and_host_built_from_rust`, `ping_built_from_rust_pings_the_loopback_address` and their WE twins check the lines that do not depend on the host.
- **One difference.** HOST's 32-bit C build asked `gethostbyname` and named a name's aliases.
  The Rust program asks `getaddrinfo` and `getnameinfo` at both widths, as the WE build did, so it names no aliases (unverified, Warpine's own choice).
- **Kept in C:** the Text Editor, the Workplace Shell and System Setup, as the RIIR evaluation says.

