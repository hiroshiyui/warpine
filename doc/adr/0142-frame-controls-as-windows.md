# ADR-0142: Frame controls as `FID_*` windows

- **Status:** Accepted
- **Date:** 2026-12-02
- **Sources:** the PM Reference (EDM/2's pages, to be read item by item before the code):
  `WinCreateStdWindow` and `WinCreateFrameControls` (`FCF_*` flags, `FRAMECDATA`), `WinWindowFromID` with `FID_SYSMENU`, `FID_TITLEBAR`, `FID_MINMAX`, `FID_MENU`, `FID_VERTSCROLL` / `FID_HORZSCROLL`, `FID_CLIENT`;
  `WM_UPDATEFRAME` (mp1 = the `FCF_*` flags of the controls that changed); `WM_FORMATFRAME` / `WM_QUERYFRAMECTLCOUNT`; the title-bar class `WC_TITLEBAR` and its `TBM_SETHILITE` / `TBM_QUERYHILITE`; `WM_SYSCOMMAND`

## Context

A PM frame is a window whose controls — the system menu, title bar, minimize / maximize buttons, menu bar and scroll bars — are child windows with `FID_*` identities.
Programs find them (`WinWindowFromID(frame, FID_TITLEBAR)`), hide or destroy them and send `WM_UPDATEFRAME` so the frame lays itself out again, add them later with `WinCreateFrameControls` or `WinCreateWindow` plus `WM_UPDATEFRAME`, and send them messages (the title bar's text and highlight, the min/max menu's items).

In Warpine the menu bar and the frame scroll bars are such windows, and `FID_SYSMENU` exists as an invisible `#Menu` so it can be found (`pm_menuitems.rs`).
The title bar, the system-menu icon and the minimize / maximize / restore / hide buttons are chrome the compositor draws from the frame's `frame_flags` (ADR-0011, ADR-0140):
they have no window, cannot be found, hidden or destroyed, and `WM_UPDATEFRAME` handles only `FCF_MENU` (TODOs:
Presentation Manager → "Frame controls as windows"; the foundations plan, phase 1).

## Options

- **A — Windows that own their drawing.**
  `FID_TITLEBAR` (`WC_TITLEBAR`), `FID_SYSMENU` and `FID_MINMAX` (`WC_MENU`) become ordinary child windows whose window procedures paint them into the frame's surface, as the built-in controls do; programs may subclass them and paint their own.
  The compositor stops drawing chrome for these parts.
  Most faithful; but the Warp 4 look (ADR-0140), its anti-aliased pictograms, the title centring, the active / inactive colours, frame tracking and the hit tests all move from the compositor into control code, and every frame repaint goes through the API thread.
- **B — Windows that decide presence; the compositor keeps drawing.**
  The three controls become real child windows with their `FID_*` identities, classes, text and state, created by `WinCreateStdWindow` / `WinCreateFrameControls` from the `FCF_*` flags.
  The frame's layout and the compositor's chrome read **which controls exist and are visible** from these windows instead of `frame_flags`; `WM_UPDATEFRAME` (any flags) lays the frame out again from them.
  The title bar's text is its window text (the frame's `WinSetWindowText` sets it, as PM does); `TBM_SETHILITE` / `TBM_QUERYHILITE` drive the active look; the min/max control is a `#Menu` holding `SC_MINIMIZE` / `SC_MAXIMIZE` / `SC_RESTORE` / `SC_HIDE` items whose states the compositor shows.
  Clicks keep going through the compositor's hit tests to `WM_SYSCOMMAND`, but only for controls that exist. A subclassed control's own painting is not shown.
- **C — Leave it.** Answer `WinWindowFromID` with fake handles. Rejected: programs that destroy or move a control would see nothing happen.

## Decision

Option **B** now, keeping a path to A:

1. `FID_TITLEBAR` (class `WC_TITLEBAR`, `#9`) and `FID_MINMAX` (`WC_MENU`) join `FID_SYSMENU` as child windows of every frame whose flags ask for them; their window procedures answer the documented messages (`WM_QUERYWINDOWPARAMS` / `WM_SETWINDOWPARAMS` text, `TBM_*`, the menu messages) but do not paint.
2. `WindowManager::layout_frame` and the compositor's chrome take presence and visibility from these windows (`frame_control`), not from `frame_flags`; `frame_flags` stays only as what was asked for at creation.
3. `WM_UPDATEFRAME`'s default processing re-lays the frame out for any flags; destroying, hiding or creating a control and sending it takes effect.
4. `WM_FORMATFRAME` / `WM_QUERYFRAMECTLCOUNT` list the new controls with the existing ones.
5. A later ADR may move painting into the controls (option A) if programs that subclass them to draw turn up; nothing in B blocks it.

## Consequences

- `WinWindowFromID` finds every frame control; programs that remove the title bar or the buttons (kiosk-style windows, custom frames) get the frame they asked for.
- The chrome keeps its look and its compositor-side drawing (ADR-0011, ADR-0140); golden pictures do not change for ordinary frames.
- A frame has two or three more windows: more handles, and window enumeration (`WinBeginEnumWindows`, `WinQueryWindow(QW_TOP)`) sees them, as on OS/2.
- Unverified until the pages are read:
  the order of the controls among the frame's children, `WM_FORMATFRAME`'s order with them, what the min/max menu holds when the frame has only one of the two buttons, the title bar's answers to the window-text messages.
- Decided on review: option B's limit (a subclassed control's own painting not shown) is accepted for now; `FID_MINMAX` is a `#Menu`, as PM's is.

## Addendum (2026-12-02): the first step

Option B is in (`pm_frame.rs`): `WinCreateStdWindow` and `WinCreateFrameControls` make `FID_TITLEBAR` (`WC_TITLEBAR`, visible, no size of its own:
the compositor draws and hit-tests the title bar), `FID_SYSMENU` (made with the frame now, not first when asked for) and `FID_MINMAX` (a `#Menu` not shown, one item per button:
`SC_HIDE`, `SC_MINIMIZE`, `SC_MAXIMIZE`).
`frame_flags` stays what the chrome is drawn from; `WM_UPDATEFRAME`'s default processing takes the flags it names among `FCF_TITLEBAR`, `FCF_SYSMENU` and the three buttons again from the controls the frame has (`FID_MINMAX`'s items for the buttons) and lays the frame out again when they change.
The title bar's text is the frame's in both directions (`WindowManager::text_window`); `TBM_SETHILITE` keeps the highlight it is given and `TBM_QUERYHILITE` returns it (the compositor's active look still follows activation).

Not yet (TODOs): the new controls in `WM_FORMATFRAME` / `WM_QUERYFRAMECTLCOUNT`, `WM_UPDATEFRAME` for the scroll bars and the border, dialogs' title-bar controls, the highlight drawn from `TBM_SETHILITE`.

- Warpine's own (unverified): `FID_MINMAX`'s items (no `SC_RESTORE`); a control counting while it is the frame's child, visible or not. (The title bar's size and the highlight: next addendum.)

## Addendum (2026-12-02): the rest of option B

- **Places**:
  `format_frame` gives the system menu, the title bar and the min / max control their rectangles in the title-bar row, from the compositor's own button geometry (`CHROME_BTN_*`, `SYSMENU_ICON_X`, now in `constants.rs`);
  the layout places the windows, `WM_QUERYFRAMECTLCOUNT` / `WM_FORMATFRAME` list them first (system menu, title bar, min / max, menu, scroll bars, client), and `WinWindowFromPoint` on the title bar finds `FID_TITLEBAR`.
  The close button stays the compositor's.
- **`WM_UPDATEFRAME`** takes the scroll-bar flags again from `FID_VERTSCROLL` / `FID_HORZSCROLL` and the border flags from the frame's `FS_SIZEBORDER` / `FS_DLGBORDER` / `FS_BORDER` style, which `WinCreateStdWindow` now gives a frame from its `FCF_*` flags.
- **Dialogs** get the title-bar controls their template's flags ask for, after the template's items; `WM_UPDATEFRAME` applies to them too.
- **The highlight**: `TBM_SETHILITE`'s value is drawn, and answered by `TBM_QUERYHILITE`, while the frame's activation is what it was when it was set; a change of activation takes it back (PM's activation sets the highlight anew).
- Warpine's own (unverified): the `WM_FORMATFRAME` order, the pairing of `FCF_*` border flags with `FS_*` styles, the highlight tied to the activation at the time it was set. Option A (painting by a subclassed control) remains a later ADR.
