# ADR-0140: OS/2 Warp 4-style frame controls

- **Status:** Accepted
- **Date:** 2026-12-02
- **Sources:**
  the general, publicly visible look of OS/2 Warp 4's title bars (square minimize / hide and maximize pictograms on raised buttons, a mini-icon for the system menu, the title centred); no IBM bitmaps, icons or resource files were used or copied (ADR-0004, "API-compatible, not a clone")

## Context

Warpine's one look (ADR-0121) drew the title bar's controls with pictograms of other systems:
an underscore bar to minimize, a window outline with a thick top edge to maximize, a raised plate for the system menu, and the title left-aligned.
The user asked for controls that look like OS/2's, and chose Warp 4's look.

## Decision

- **Pictograms** (`sdl_renderer.rs`, `draw_chrome_button`):
  on the same raised buttons, minimize is a small filled square, hide a small hollow square, maximize a large square outline, restore a small square inside the large one; close keeps a thin X (later OS/2 releases have a close button; Warp 4 itself closes from the system menu).
- **The system menu** is a flat mini-icon of a window (a white window with a grey title stripe) without a button around it, until frames draw their program's icon (`FCF_ICON`).
- **The title** is centred between the controls, clipped as before.
- **Geometry does not change:** the buttons' places and sizes, the title bar's height and the hit tests stay as they were, so nothing a program can query or click moves.
- Warpine's own drawing of the look, from its public appearance: unverified in its details (sizes of the squares, the mini-icon).

## Consequences

- Frames read as OS/2 windows; every golden picture with a title bar was regenerated (`WARPINE_UPDATE_GOLDEN=1`), and the README's screenshots retaken.
- Tests that probe title-bar pixels avoid the centred title.

## Addendum (2026-12-02): program icons

Frames have icons now (PM Reference: `FCF_ICON`, `WM_SETICON`, `WM_QUERYICON`):
`FCF_ICON` loads the `RT_POINTER` resource `idResources` names, `WM_SETICON` sets one and `WM_QUERYICON` returns it.
The title bar draws a frame's icon, scaled by nearest pel, as its system menu in place of the default mini-icon, and a minimized frame's strip shows it left of the title.
The picture is kept with the window when it is set, so the compositor never takes the pointer manager's lock under the window manager's.

## Addendum (2026-12-02): controls

The controls follow the same look (Warpine's own drawing of OS/2 Warp 4's public appearance):
push buttons and the arrow buttons of scroll bars, spin buttons, combination boxes, sliders and circular sliders are raised with a two-pel 3D bevel (light top and left, dark bottom and right; sunk while held), and entry fields, multi-line fields and list boxes are sunken into a two-pel bevel (`raised_box`, `sunken_box` in `loader/mod.rs`).
Only pels change: the controls' sizes, the rectangles owner drawing receives and every hit test stay as they were; a list box's rows are drawn inside the bevel.

## Addendum (2026-12-02): anti-aliased pictograms

The curved and diagonal shapes of the controls and the title bar were drawn pel by pel and looked jagged next to the anti-aliased text.
They are now anti-aliased:
`DrawOp::Smooth` (discs, rings, polygons, strokes; coverage from 4 × 4 samples per pel, blended over the pels) draws the circular slider's dial, knob and ticks, radio buttons, the check-box tick and the arrow triangles of scroll bars, spin buttons, combination boxes and sliders; `surface::smooth_into` draws the compositor's close X, menu check marks and cascade arrows.
A program's own GPI drawing is not touched: it stays pel-exact, as on OS/2.

