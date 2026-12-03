# ADR-0148: Warpine's own applications, starting with a text editor

- **Status:** Accepted (the MLE and the editor done; the editor's help panels wait for shipping)
- **Date:** 2026-12-03

## Context

Warpine is meant to be the base of a Free Software platform, not only a way to run old programs. A platform needs a few basic applications of its own. The project's owner decided (2026-12-03) that:

- the first one is a plain text editor;
- there will be no separate file manager, because the Workplace Shell's folders already are the in-system file manager. That work goes on through the WPS: its Drives folder and a Workplace Shell process.

The editor needs a home in the tree, a build and, later, a way onto users' drives. The editor also needs more of the multi-line entry field (`WC_MLE`) than Warpine has today. Of the `MLM_*` messages, only the selection, word wrap, read-only, cut, copy, paste and clear are handled.

## Decision

**1. Where applications live.**
- Warpine's own applications live in `apps/<name>/`, separate from `samples/`. Samples test Warpine; applications are for people to use.
- Each application is guest code built with Warpine's C SDK (`sdk/os2.mk`) by GCC or clang, as `wps_object_test` is (ADR-0101): C, PM calls only through `<os2.h>`, resources compiled by `os2rc`, help compiled by wipfc.
- `make -C apps` builds them. `apps/README.md` lists them.

**2. How they are tested.** Each application has a scripted integration test, which drives it under a GUI script as the samples are driven: the steps a user takes, then checks on the files it wrote and on golden pictures. An application has no ok/FAIL lines of its own. The API calls it relies on get their own Open Watcom sample, as any API change does.

**3. Shipping is not decided yet.** Putting the applications onto drive C: (for example `C:\WARPINE\APPS`) and showing them as Workplace program objects waits for the Workplace Shell process and self-contained application bundles (`doc/TODOs.md`). Until then they are run from the build directory.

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

- **What it has.** `apps/textedit` has the menus, keys, dialogs and title described above, except Help. Its Help menu has only About for now: its own `.HLP` needs to sit where the help manager finds it (beside the program on drive C:, or on `HELP`), which waits for shipping.
- **Keys.** The MLE gains Ctrl+Home / Ctrl+End, the start and end of the text, from the PM Reference's MLE keys.
- **Test.** `text_editor_built_by_gcc_and_clang_edits_and_saves` builds the editor with GCC and clang, edits, saves, finds, and answers the save prompt.
