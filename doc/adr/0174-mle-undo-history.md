# ADR-0174: An undo history for the MLE, as Warpine's own messages

- **Status:** Accepted, implemented 2026-12-09
- **Date:** 2026-12-09
- **Amends:** ADR-0148 (the Text Editor's Undo and Redo)
- **Sources:** IBM, *PM Programming Reference*: `MLM_UNDO`, `MLM_QUERYUNDO`, `MLM_RESETUNDO` (one level of undo). Our own design otherwise.

## Context

OS/2's multi-line entry field keeps one change. `MLM_UNDO` puts back the text from before the last change, and a second `MLM_UNDO` redoes it. Warpine's MLE does the same (ADR-0148).

The project's owner asked the Text Editor for Undo and Redo. With one level, Redo can only take back a single Undo, which is less than editors are expected to do (`doc/TODOs.md`: "MLE: More than one level of undo").

No public source describes an MLE with more than one level. Changing what `MLM_UNDO` does would change what programs written for OS/2 see: those that undo twice to redo would break. The history has to be something a program asks for.

## Decision

- **Four messages of Warpine's own** go to a `WC_MLE`. They are declared in `<os2/warpine.h>` and numbered in the block Warpine's own messages already use (`WM_WRPBUS` 0x0FB0, `WM_WRPHOSTNOTE` 0x0FB1), below `WM_USER`:
  - `MLM_WRPSETUNDOLEVELS` (0x0FB2) sets how many changes the MLE keeps (mp1, clamped to 1 … 1000) and returns the levels before;
  - `MLM_WRPQUERYUNDOLEVELS` (0x0FB3) gives the levels;
  - `MLM_WRPREDO` (0x0FB4) redoes the change the last undo took back (TRUE when it did);
  - `MLM_WRPQUERYREDO` (0x0FB5) tells whether there is one.
- **One level is the default**, and it is OS/2's undo, unchanged: a second `MLM_UNDO` redoes, and `MLM_WRPREDO` has nothing to redo.
- **With more than one level:**
  - `MLM_UNDO` steps back one change at a time, as long as the history has one; it no longer redoes;
  - `MLM_WRPREDO` steps forward through what was undone;
  - a new change ends what could be redone;
  - characters typed in a row stay one change, as before;
  - `MLM_QUERYUNDO` tells whether a change can be undone, and `MLM_RESETUNDO` forgets both histories.
- **Bounded memory:** the histories keep whole snapshots of the text and selection, at most 64 MiB of text between them (`MAX_UNDO_BYTES`). The oldest go first:
  the redo history's farthest, then the undo history's oldest. The last change always stays.
  Snapshots are shared (`Arc`), so saving the MLE's state before a change (to put it back on an overflow) copies no text.
- **The Text Editor** asks for 100 levels.
  Its Undo and Redo use `MLM_UNDO` and `MLM_WRPREDO`, and each is greyed when it cannot act (`MLM_QUERYUNDO`, `MLM_WRPQUERYREDO`).
  This replaces the one-level bookkeeping of ADR-0148's toolbar addendum.

## Consequences

- Warpine's own applications, and programs written for Warpine, can offer an undo history with a single message; programs written for OS/2 see OS/2's undo.
- A program that sends 0x0FB2–0x0FB5 to an MLE for some other purpose would now change its undo levels. These numbers are below `WM_USER`, where only the system's messages belong, so a program should not use them.
- Tests:
  `pm_mle.rs` `more_undo_levels_step_back_and_redo_steps_forward` and `the_undo_history_is_bounded_in_bytes`; `samples/pm_mleundo_test` (16 checks); `text_editor_built_by_gcc_and_clang_edits_and_saves` undoes two changes and redoes one.
- **Warpine's own (unverified):** everything here beyond OS/2's single level: the messages, their numbers, the limits, and snapshots of the whole text rather than differences.
