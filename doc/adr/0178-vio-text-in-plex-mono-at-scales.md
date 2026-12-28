# ADR-0178: VIO text in IBM Plex Mono at fractional display scales

- **Status:** Accepted, implemented 2026-12-09 (the full-screen console's presentation seen on a real display 2026-12-10, addendum)
- **Date:** 2026-12-09
- **Amends:** ADR-0159 (step 2b part 4: VIO windows at fractional scales), ADR-0014 (the full-screen text display)
- **Sources:** IBM Plex Mono (SIL Open Font License 1.1), already embedded for PM text (`vendor/ibm-plex`, `src/gui/font.rs`); GNU Unifont's bitmaps (`text_renderer.rs`) as the fallback.

## Context

A VIO screen's cells are 8 × 16 pels of GNU Unifont. At a whole display scale its pels are enlarged, crisp.
At a fractional one (1.25×, 1.5×, 1.75×) a VIO window drew the screen at the next whole scale and reduced it smoothly into the host pixels (ADR-0159 addendum):
no blocks, but soft, a bitmap face resampled.
The full-screen console scales its 640 × 400 screen by whole multiples with black bars, so on a 1920 × 1080 display it shows 1280 × 800.
The user asked for IBM Plex Mono Regular there, so that text looks good when the scale is not whole.
Plex Mono is already embedded; it has every box-drawing, shade and block character (U+2500–U+259F) of code page 437, but not 42 of its other characters (Greek, the card suits, some arrows), and no CJK.

## Decision

- **A VIO window at a fractional scale** draws each cell in IBM Plex Mono Regular at the host pixels, in the rectangle the surface's grid gives the cell (its edges at the host pixels of the pel grid, so the frame and the text line up); the drawing goes into the surface's host-pixel copy as before (`Surface::put_hires`), the cursor's rows alone when only it changed.
  At whole scales the Unifont pels stay enlarged.
- **The full-screen console** at a fractional fill scale (the display over 640 × 400 for 80 × 25, say 2.7) draws the screen in Plex Mono with cells of `floor(8 · fill)` × `floor(16 · fill)` pixels, presented fitted (SDL's letterbox presentation, linear filtering, nearly 1:1) rather than by whole multiples.
  The logical 8 × 16 screen stays what the pointer maps to and what a GUI script's `dump` writes; `WARPINE_HOST_DUMP` writes the Plex screen as well.
  At a whole fill scale nothing changes.
- **Sizing:** Plex Mono's size is chosen so its advance is at least the cell's width (`OutlineCells::plex_mono`); the span its `│` covers is centred on each cell.
  A monospace face's box-drawing and block glyphs span its whole advance and line, so with both at least the cell's they join from cell to cell; every glyph is clipped to its cell (two for a DBCS character).
- **Fallbacks:**
  characters Plex Mono lacks come from Plex's CJK faces (Greek, the suits, DBCS text across its two cells), then GNU Unifont's bitmaps scaled to the cell, as PM text falls back (`font::glyph_shape`).
  A program's own font (`VioSetFont`) is drawn from its bitmaps, scaled.
- **`WARPINE_VIO_FONT`:** `unifont` keeps the bitmaps everywhere (the window then reduces as before); `plex` uses Plex Mono at every scale above 1, whole ones too; otherwise Plex Mono at fractional scales only.

## Consequences

- Text at 1.25×, 1.5× and 1.75× is drawn at its size, not resampled; the full-screen console fills the display.
- Box lines join only where the cell's height is at most Plex Mono's line at that width (8 × 16 cells and the like); a much taller cell (a "Font Size" of a narrow, tall cell) leaves a gap above and below its vertical lines.
- The glyphs the face lacks look different from its own (Plex Sans JP's Greek, Unifont's bitmaps).
- The full-screen console's presentation needs a real display to be seen: SDL's dummy driver keeps the window at 640 × 400, so tests take the whole-multiple path (seen on one since, addendum 2026-12-10).

**Warpine's own (unverified):** Plex Mono at fractional scales only by default; the advance rounded up to the cell; the box lines' span centred; the full-screen cells `floor(8 · fill)` × `floor(16 · fill)`; the setting's values.

**Tests:**
`text_renderer.rs`'s `outline_cells_join_box_lines_and_keep_to_their_cells` and `full_screen_cells_follow_the_fill_scale`; `vio_window.rs`'s `plex_mono_is_chosen_by_scale_and_setting`; `vio_window_text_is_smooth_at_a_fractional_scale_in_either_font` (CMD.EXE at 1.5× in Plex Mono and in Unifont reduced:
smooth, and different); CMD.EXE at 1.5× looked at in host pixels.

## Addendum (2026-12-10): the full-screen console seen on a real display

On a 1920 × 1080 display (fill 2.7) the console was drawn in Unifont at 2×, 1280 × 800 in black bars:
the fill scale came from the render output's size, and SDL gives that (`SDL_GetCurrentRenderOutputSize`) as the logical presentation's rectangle once one is set, so 1920 × 1080 read as 1280 × 800, a whole 2.
The fill now comes from the window's pixels (`text_renderer::display_pixels`; the desktop compositor's `canvas_pels` takes them too, though it reads them before any presentation is set).
Seen since:
21 × 43 cells of Plex Mono, fitted edge to edge with bars of 96 pixels at the sides, the cursor blinking in place, screens cleared and rewritten without leftovers.

**Tests:** `text_renderer.rs`'s `the_full_screen_fill_comes_from_the_window_pixels` (SDL's dummy driver: a 1920 × 1080 window under the whole-multiple presentation gives 21 × 43 cells; its render output reads 1280 × 800).

## Addendum (2026-12-09): box-drawing characters as shapes

Plex Mono's box lines joined only where a cell was no taller than its line, so a narrow, tall Font Size left gaps above and below its vertical lines.

- **Code page 437's box-drawing characters** (the 40 of U+2500–U+256C it has) are drawn as rectangles in their cells, from each character's arms (left, right, up, down:
  none, single or double, after the Unicode chart):
  lines one Unifont pel's height thick, scaled (`round(h / 16)`, at least 1), a double line two of them that far apart.
  A double arm's line stops on the near line of a double arm across it on its own side (an inner corner) and otherwise runs to its far line (the outer one); a single arm runs on through when the opposite arm is there (─ in ╫, │ in ╪), stops on the near line between two double arms (╟) and runs to the far line of a double corner (╓, ╒).
- **Blocks and shades** (█ ▀ ▄ ▌ ▐, ░ ▒ ▓) fill their parts of the cell exactly; a shade is the foreground over the background at a quarter, a half and three quarters.
- Other characters, the rest of U+2500–U+259F among them, are Plex Mono's glyphs as before. A program's own font (`VioSetFont`) keeps its bitmaps.

**Warpine's own (unverified):** the thickness, the spacing of double lines, the meeting rules' details, shades as blends.

**Tests:** `gui_vio_box_drawing_matches_the_goldens` (`samples/vio_box_test`:
the frames, blocks and shades in a window at 1× and at 1.5×, goldens `vio_box.sig` and `vio_box_scale15.host.sig`, looked at); `text_renderer.rs`'s `box_drawing_closes_at_any_cell_size` (single and double boxes, grids and mixed corners enclose their areas at 12 × 24, 10 × 20 and 7 × 30; the half blocks).
