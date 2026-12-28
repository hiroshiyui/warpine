# ADR-0197: Inline preedit for input methods

- **Status:** Accepted (implemented 2026-12-13; addendum 2026-12-16: the input type follows the focused control)
- **Date:** 2026-12-13
- **Deciders:** the maintainer, with Claude.
- **Extends:** ADR-0052 (the desktop protocol, now version 24), ADR-0195 (overlays and their shadows)
- **Sources:** SDL3's text input (`SDL_EVENT_TEXT_EDITING`: the composition, its cursor `start` and selected `length`; `SDL_EVENT_TEXT_INPUT`: the commit; `SDL_SetTextInputArea`); own design otherwise.

## Context

The host's input method (fcitx5, IBus) reaches PM programs through SDL3:
the committed text becomes `WM_CHAR` in each program's codepage, and the caret's area goes to `SDL_SetTextInputArea`, so the candidate window opens beside it.
But SDL's `TextEditing` event, the text being composed, was ignored: the user saw nothing until the commit (`doc/TODOs.md`, "Inline preedit").

OS/2's own DBCS editions drew the composition themselves; programs written for them do not expect to see it. So Warpine draws it, and programs see nothing until the commit, as before.

## Decision

1. **The GUI thread keeps the composition** (`gui::preedit::Composition`):
   the text (at most 256 characters, control characters left out), the composing cursor and the selected segment, clamped to the text, and the focus window it began in.
   `TextEditing` sets it; an empty text, the commit (`TextInput`), or a move of the focus to another window gives it up.
2. **It is drawn at the focused text control's caret** (`WindowManager::text_input_area`, the area already given to `SDL_SetTextInputArea`):
   entry fields, MLEs and combo boxes' fields. It is the GUI thread's overlay, shown when no pop-up menu is:
   the text in the system font (fitted to the caret's line) on an entry field's white, a one-pel underline under it, the selected segment's two pels thick, and the composing cursor as a one-pel bar; drawn in host pixels at a display scale.
   Unlike a pop-up menu, it casts no shadow (`Overlay::shadow`).
3. **Through the desktop server too:**
   the server forwards SDL's `TextEditing` to the client with the keyboard as `Input::Compose { text, start, length }` (protocol 24, the text at most 1024 bytes, cut at a character); the client draws it into its overlay as above.
4. **GUI scripts:** `compose STRING` composes the rest of the line (the cursor at its end), `compose` alone gives it up; a later `text` commits.

## Consequences

- What an input method composes shows where it will land, through either desktop.
- **Left:** VIO windows show no composition (their keys go to the VIO session); candidates (`TextEditingCandidates`) stay the input method's own window; the composition does not take the control's own font or colours.
- **Warpine's own (unverified):** the look (colours, underlines, cursor bar), the 256-character and 1024-byte bounds, and the clearing rules (`doc/unverified.md`).
- **Tests:**
  `gui::preedit`'s tests (the clamped composition, the focus rule, the picture's underlines and cursor at 1 and 2); the protocol and event round trips; the script's `compose`; `gui_an_input_methods_composition_shows_at_the_caret` (golden pictures through the desktop server and the in-process desktop, `pm_preedit_composing` / `pm_preedit_committed`), looked at.

## Addendum (2026-12-13): VIO windows and the control's own face and colours (round six)

- **VIO windows.**
  An input method's composition for the active VIO window (normal mode; not while a pop-up menu or a keyboard move or size has the keys) is shown at the cursor's cell (`VioWindow::cursor_area`:
  inside the frame's border and the surface's own border, below the title bar, at the view's scroll position; none when the cursor is out of view), in IBM Plex Mono a cell high, light grey on black (the default cell attribute 0x07, `preedit::VIO_COLORS`).
  A commit ends it, and the committed text goes to the program as keys, as before. Through the desktop server it arrives as `Input::Compose`, as for PM windows.
- **The control's own face and colours.** The caret a text control notes for the input method (`TextCaret`) now carries the face and colours it draws its text in:
  `Painter::font` (its `PP_FONTNAMESIZE`), its text colour (`PP_FOREGROUNDCOLOR`) and its field (`PP_BACKGROUNDCOLOR`, else `SYSCLR_ENTRYFIELD`); `WindowManager::text_input_style` gives them to the renderer, and `Composition::render_in` draws in them, the face fitted to the caret's line as before.
- **Tests:**
  `preedit.rs`'s `the_picture_takes_the_colours_it_is_given`; `vio_window.rs`'s `the_cursor_cell_places_a_composition`; `pm_controls.rs`'s caret test checks the face and colours; goldens `pm_preedit_presparam` (pm_presparam_test's cyan entry field, `gui_a_composition_takes_the_controls_colours`) and `vio_preedit` (`gui_a_vio_windows_composition_shows_at_its_cursor`), both looked at.
- **Left:** candidate lists stay the input method's own window; a VIO window's composition takes the default colours, not the cursor cell's attribute.

## Addendum (2026-12-16): the input type follows the focused control (round seven P1)

**Context.** The host's input method was always told the text is text, so a password typed into a program showed in its candidate window and history.
Warpine did not draw `ES_UNREADABLE` entry fields as password fields either: their characters showed in the clear.

**Decision:**
1. **`ES_UNREADABLE`** (0x80, `<pmwin.h>`; *PM Reference*, `WC_ENTRYFIELD`) draws an asterisk for each character.
   The field is scrolled, aligned and hit by the pointer as asterisks (`pm_controls::shown_chars`), and keeps its characters (`WinQueryWindowText`).
   Copy and Cut put none of them on the clipboard: Cut deletes them.
2. **The input type** follows the focus: `WindowManager::text_input_kind` gives `TextKind::Password` for an `ES_UNREADABLE` field and `Text` otherwise.
   The GUI thread tells SDL as it changes (`SDL_StartTextInputWithProperties` with `PasswordHidden` or `Text`, `sdl_renderer::text_input_options`).
3. **Through the desktop server:** the client sends `ClientMsg::TextKind` as it changes (protocol 29). The server keeps each client's and applies the active client's, both when it arrives and when activation moves to another client.
4. **A scripted session's dump** at PATH also writes `PATH.input`, `text` or `password`: the type applied when the dump was made, read by the tests.

**Warpine's own (unverified):** Copy and Cut in an unreadable field copying nothing; the asterisk; only the active client's type applied.

**Tests:**
`an_unreadable_field_shows_asterisks_and_keeps_its_characters` (`pm_controls.rs`); `TextKind`'s protocol round trip; `samples/pm_password_test` with `gui_pm_password_test_tells_the_input_method_what_the_focus_takes` (Open Watcom, GCC and clang):
the dumps' records read text, password, text as the focus moves through a plain field, the password field and a list box; the password field's picture is held to `tests/golden/pm_password_test.sig`; its `EM_COPY` leaves the clipboard; the list box still gets Down.
VIO windows keep `Text`, and their typing is covered by the VIO tests as before.
