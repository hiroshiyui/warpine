# ADR-0069: An embedded dialog draws its own chrome, and Tab crosses its edge

- **Status:** Accepted; extends ADR-0042 (dialogs embedded in a window)
- **Date:** 2026-11-20
- **Sources:**
  - The code:
    - `src/loader/pm_dialog.rs` (`paint_embedded_dialog_chrome`, `tab_around_embedded_dialogs`);
    - `src/loader/mod.rs` (the dialog's `WM_PAINT`);
    - `src/loader/pm_types.rs` (`tab_scope`, `tab_items`, `tab_around_embedded_dialogs`);
    - `src/loader/pm_win.rs` (`def_window_proc`);
    - `src/loader/constants.rs` (the chrome colours, moved from `src/gui/sdl_renderer.rs`).
  - Sample: `samples/pm_embdlg_test`.
  - IBM *PM Programming Reference* (Warp 4):
    `WinLoadDlg`, `WinDefDlgProc` (Tab and Backtab), `WinDefWindowProc`, `WinWindowFromPoint`, the `FCF_*` and `FS_*` frame flags; *PM Programming Guide*:
    "Windows" (a child window is clipped to its parent), "Dialog windows".

## Context

ADR-0042 made a dialog whose parent is a window an ordinary child window, with three gaps:
- **Chrome.** It had no title bar or border, even when its template asked for them. The compositor draws chrome only around frames with their own surface.
- **Tab.** Tab stayed inside it: from its last control Tab went back to its first, never to the controls of the client around it, and Tab on those controls never reached it.
- **The pointer.** It was unclear whether `WinWindowFromPoint` and pointer messages reach windows of the program's own class inside it.

Pointer input has been routed when it is read since ADR-0051, through `window_under_pointer`, which walks into any child window. The new sample shows that both already reach such a window.

## Decision

### Chrome

- **Drawn with the dialog.** After it fills its face, an embedded dialog draws the chrome its frame flags ask for, inside its own rectangle, in the surface of the frame it lies in:
  - `FCF_TITLEBAR`: a title bar along its top with its text;
  - `FCF_BORDER`, `FCF_DLGBORDER`, `FCF_SIZEBORDER`: a border.
- **Like a frame's.** It has the compositor's geometry and colours: `CHROME_TITLE_H`, `CHROME_BORDER_W`, the system title colours. Those colours now live in `constants.rs`, where the loader and the compositor both read them.
- **Its controls stay where they were.** They are placed relative to the dialog window, border included, as in a dialog frame.

### Tab across the dialog's edge

- **From the dialog.** `WinDefDlgProc`'s Tab cycles through the controls of the tab scope (`tab_scope`).
  When the outermost dialog of a chain is itself embedded in a window that is not a dialog, that scope is the control root of the frame around it (the client), not the dialog.
  Tab therefore goes from the dialog's last control to the client's next one.
- **Into the dialog.** A control passes the keys it does not use to its owner, so Tab on a client's control reaches the client.
  The client's `WinDefWindowProc` then moves the focus to the next tab stop among its own controls and those of the dialogs embedded in it.
  It does so only for Tab and Shift+Tab, only when the window holds a shown embedded dialog, and only when the focus is on one of those controls.
- **Notebook pages are unchanged.** A page in a notebook in a dialog keeps that dialog as its scope (ADR-0042, the notebook record).

### The pointer

There is no change. The sample checks that `WinWindowFromPoint` finds such a window from the desktop, and the dialog from the client, and that a click on it gets `WM_BUTTON1DOWN` in its own coordinates.

### Warpine's choices (unverified)

- **The title bar.**
  - It has the inactive colours: an embedded dialog is never the active window in Warpine.
  - It has no system-menu, minimize, maximize or close buttons.
  - It is not a `FID_TITLEBAR` window: a click on it goes to the dialog as `WM_BUTTON1DOWN`, and dragging it does not move the dialog.
- **Tab.**
  - That Tab crosses between an embedded dialog and the client's controls at all: the references describe Tab only within a dialog.
  - That the client's `WinDefWindowProc` handles Tab when the client holds an embedded dialog.

## Consequences

- **Templates that ask for a border show one.** Embedded dialogs whose templates ask for a border (the resource compiler's default style gives one) now show it.
  Notebook pages are among them, which is why OS/2 programs write `NOT FS_DLGBORDER` for theirs. The golden picture of `pm_notebook_test` changed for this reason.
- **Tab in a client.** A client holding an embedded dialog now takes Tab between its controls; one without stays as it was.
- **Still open:**
  - a working title bar on an embedded dialog (moving it, its buttons);
  - `WM_QUERYDLGCODE`.
- **Tests:**
  - `pm_dialog.rs`: `an_embedded_dialog_draws_its_own_chrome`;
  - `pm_types.rs`: `tab_crosses_between_a_client_and_its_embedded_dialog`;
  - `pm_window.rs`: `def_window_proc_tabs_into_an_embedded_dialog`;
  - `samples/pm_embdlg_test`: 14 checks on both desktops, with a golden picture.

## Addendum (2026-12-08): the title bar moves the dialog

`WinDefDlgProc` now moves an embedded dialog by its title bar:
button 1 pressed on the top `CHROME_TITLE_H` pels of one with `FCF_TITLEBAR` captures the pointer, each move then shifts the dialog by the pointer's travel (`WinSetWindowPos`, `SWP_MOVE`) within its parent, and the release lets it go (`WindowManager::dialog_drag`, `pm_dialog.rs` `embedded_title_drag`).
The dialog procedure still sees the press first, as before. Warpine's choices (unverified):
the dialog kept inside its parent so that its title bar stays in reach (at most all but `CHROME_TITLE_H` pels off the left edge, never above the top); no system menu or other buttons, and no moving from the keyboard, as before.
`pm_embdlg_test` drags it (16 checks).

## Addendum (2026-12-08): moving it with the keyboard

`WinDefDlgProc` answers `WM_SYSCOMMAND(SC_MOVE)` on an embedded dialog with `FCF_TITLEBAR` with a keyboard move, as a frame's (`pm_dialog.rs` `embedded_key_move_start` / `embedded_key_move_char`, `WindowManager::dialog_key_move`):
the dialog takes the focus, each arrow moves it `FRAME_TRACK_STEP` (8) pels within its parent under the same limits as the title-bar drag, Enter keeps it there, Esc puts it back where it was, and the focus returns to the window that had it.
A dialog of its own is a frame and moves as one. Warpine's choices (unverified):
the step, keys other than these swallowed while it moves, Alt+F7 still moving the frame around it (the GUI thread takes the frame's keys first), so a program starts the move with `SC_MOVE`.
The title bar's system menu and buttons are still not drawn. `pm_embdlg_test` moves it so (18 checks).

## Addendum (2026-12-08): the system menu and Close button

An embedded dialog with `FCF_SYSMENU` has a system-menu icon at the left of its title bar and a Close button at the right, drawn by `paint_embedded_dialog_chrome` as the compositor draws a frame's (ADR-0140), with the title text between them (`pm_dialog.rs` `title_buttons`, `paint_title_button`).

- **The system menu** is not a window of the renderer's frame menus (those belong to frames) but a pop-up request like `WinPopupMenu`'s, made by Warpine (`embedded_system_menu`):
  owner the dialog, no menu window (`menu` 0, so the choice is posted), its items `MIS_SYSCOMMAND`, and a new `PopupRequest::drops_down` that hangs it below the icon as a frame's system menu hangs below its own.
  Button 1 on the icon opens it (the menu opens pressed, so a drag onto an item and release chooses it, a click leaves it open); `WM_SYSCOMMAND(SC_SYSMENU)` to the dialog opens it too, with Move highlighted when it came from the keyboard.
- **Its items** are a frame's window items:
  Move and Close usable (Close greyed when the dialog's Close is disabled), Restore, Size, Minimize, Maximize and Hide greyed, and no Window list.
  Move starts the keyboard move of the addendum above.
- **Close** posts `WM_SYSCOMMAND(SC_CLOSE, MPFROM2SHORT(CMDSRC_PUSHBUTTON, TRUE))` to the dialog, which `WinDefDlgProc` turns into `WM_CLOSE`.

Warpine's choices (unverified):
the buttons only with `FCF_SYSMENU` (a frame always has Close); no minimize, maximize or hide buttons, as an embedded dialog cannot take those states; the menu's items and place; the command source of Close.
Alt+Space and Shift+Esc still open the system menu of the frame around the dialog, since the GUI thread takes the frame's keys first.

This also brought to light that a child window moved with `WinSetWindowPos` was not repainted (fixed in `set_window_pos`:
its parent repaints where it was, the window where it is), which every move of an embedded dialog showed.
`pm_embdlg_test` opens the menu, chooses Move and clicks Close (23 checks, golden picture with the buttons); `pm_dialog.rs` `an_embedded_dialogs_title_bar_has_a_system_menu_and_close`.
