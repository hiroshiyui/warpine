# ADR-0195: Soft shadows under windows

- **Status:** Accepted (implemented 2026-12-12)
- **Date:** 2026-12-12
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0157 (one look, no modern theme): the one look gains a shadow; still one look, no themes
- **Extends:** ADR-0052 (the desktop server's protocol), ADR-0161 (its texture path), ADR-0159 (drawing at a display scale)
- **Sources:** own design (unverified): OS/2 Warp drew no shadows. The look follows today's desktops (KDE, macOS); the darkness curve is the one ADR-0118's shadow used, before ADR-0157 removed it with the rounded frames.

## Context

The maintainer asked, on 2026-12-12, for a drop shadow under unmaximized windows "as modern UIs usually do". From options laid out side by side, the maintainer chose:
- **the look:** a soft, blurred shadow moved slightly down and right (not a hard offset block, not a glow all around);
- **which windows:** every top-level window that is neither maximized nor minimized:
  program frames, dialogs and message boxes, pull-down and pop-up menus; not the desktop or the Task Bar.
  The LaunchPad was first left out with them; on the maintainer's second thought it casts one, floating over the desktop as a window does.

ADR-0157 dropped the modern theme, its rounded frames and shadows with it, and keeps Warpine to one look with no second set of drawing paths.
A shadow is not a second look. It is part of the one look, drawn on every path, with nothing to switch.

## Decision

1. **One function decides the shadow.** `src/gui/shadow.rs`:
   - The window's box is moved 2 pels right and 4 down.
   - It is the moved box blurred by a Gaussian of 6 pels' deviation (the product of two error-function profiles, one per axis):
     0x48 of 255 deep inside it, half that at its edge, nothing past 18 pels from it. It is smooth everywhere and its corners round by themselves.
     The maintainer's reviews shaped it:
     a first look at a flat 0x50 over 12 pels asked for lighter and softer; a falloff from a flat band along the edges showed dark edges where the sides met.
   - It is nothing under the box itself, which the window covers.
   - A pel is darkened as black blended over it with that alpha.
   - **A group shades once:**
     a frame's open pull-down and its cascades, or a pop-up menu's open levels, cast one shadow, each pel taking the darkest of their shadows rather than their sum, so no darker corner forms where a menu meets its cascade (the maintainer's request after a first look).
2. **Drawn by the compositor only, outside the window.**
   The window's pels, its surface, its picture in the desktop server, its coordinates and the pointer's hit tests are unchanged (the server's `item_extent`, which routes input, is not grown).
   Only damage grows by the shadow's reach, so a moved window's old shadow is cleared.
3. **Every path draws the same pels.**
   - **The CPU paths** (the in-process software compositor and the desktop server's CPU path) darken pel by pel. At a scale they darken host pixel by host pixel, at the pixel's centre.
   - **The texture paths** (the in-process layered compositor and the server's GPU path) draw a single box's shadow as nine slices of one small ARGB picture, blended.
     Its stretched middle row and column lie where the blur across them is whole, so the slices give each pel the darkness the CPU paths give it (a unit test checks this pel for pel); a box under 54 pels across is too narrow for that.
     Such a box, and a group of boxes, is a picture of its own, computed by the same function and kept while it is shown.
4. **What casts one.**
   - **In process,** the desktop's `composite_and_present` marks each frame. These cast none:
     - a frame that is maximized or minimized;
     - the session's desktop (`WrpSetDesktopWindow`) and the Task Bar (`WrpSetTaskbarWindow`), which lie flat on the screen.
   - **Always shadowed:** open pull-downs and cascades, and a pop-up menu (each of its open levels).
   - **Program and server:** the program tells the desktop server per item. Protocol 23's `Item::shadow` is:
     - 0, none;
     - 1, one shadow under the item's whole box (a frame);
     - 2, the item's painted parts as one group (a pop-up menu and its cascades);
     - 3, a frame's open menu, one group with the same frame's menu items right after it (its pull-down and cascades).
     Any other value is refused.
   - A shadow is drawn just before its item, so the item covers whatever its own shadow would darken.
5. **Tests.**
   Every golden picture with a window over the desktop changes once, and each was regenerated after a look at a sample of them (frames, dialogs, menus, HiDPI); pixel checks next to a frame's right or lower edge allow for the shadow.

## Consequences

- Windows stand off the desktop and each other, as on today's desktops; the Warp 3/4 drawing of the windows themselves is unchanged.
- Each composite darkens a band of about 20 pels around each shadowed window on the CPU paths; the texture paths draw nine more quads per window.
- A window with an unpainted part (its surface lagging a resize) shows its shadow there, under where it will paint.
- **Unverified:** the size, offset and darkness are Warpine's own (`doc/unverified.md`).

## Addendum 2026-12-17: the Task Bar casts a shadow

The maintainer asked for the Workplace Shell's Task Bar (ADR-0192, the WarpCenter-like bar across the top of the screen) to cast a shadow too.
Decision 1's list of windows without one loses it: only the session's desktop, which lies flat on the screen, and maximized or minimized frames cast none.
The bar is a frame kept on top (`WrpSetTaskbarWindow`), so its shadow is drawn as any frame's, by every compositor alike, and falls on the desktop below its lower edge; its upper part lies past the screen's top.
The rule is one function, `casts_shadow` (`gui/sdl_renderer.rs`), with a unit test, and `gui_the_shells_task_bar_lists_the_programs` checks that the rows just under the bar are darker than the desktop.
The desktop's view keeps its icons below the bar's work area, so the shadow falls on the desktop's own background, not on icons in a strip.

