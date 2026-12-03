# Warpine's own applications

Applications that come with Warpine (ADR-0148): OS/2 programs of our own, built with Warpine's C SDK by GCC or clang. The samples in `samples/` test Warpine; these are for people to use.

| Application | What it is |
|---|---|
| [`textedit`](textedit/) | **Text Editor** (`TEXTEDIT.EXE`): a plain text editor on an MLE — New, Open, Save, Save as (the standard file dialog), asking to save changes; Undo, Cut, Copy, Paste, Delete, Select all, Find and Find next; Word wrap and Font (the standard font dialog). A file named on the command line opens at start. |

Build them with `make -C apps` (after `cargo build --bin lx_link --bin os2rc`; `make -C apps CC=clang` for clang), then run one with `warpine apps/textedit/textedit.exe [file]`. Putting them onto drive C: and into the Workplace Shell waits for its Workplace Shell process (`doc/TODOs.md`).

The file manager is the Workplace Shell itself: its folders.
