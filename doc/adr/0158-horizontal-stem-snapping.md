# ADR-0158: Horizontal stem snapping and hinted advances for upright Latin text at small sizes

- **Status:** Accepted
- **Date:** 2026-12-04
- **Amends:** ADR-0047
- **Sources:**
  `src/gui/font.rs` (`snaps_stems`, `STEM_SNAP_MAX_PX`, `rasterize_hinted`, `char_advance`, `metrics`, `draw_text_with`); `skrifa` 0.50's autohinter (`Target::Smooth { mode: Normal, preserve_linear_metrics: false }`, which follows FreeType's `FT_LOAD_TARGET_NORMAL`, and its `AdjustedMetrics::advance_width`); `doc/screenshots/textedit.png` as it was before this change

## Context

ADR-0047 hints the Latin faces lightly, on the vertical axis only, and places every glyph at the pen's quarter pixel (`SUBPIXEL_STEPS`) so that spacing follows the font's advances.
As a result, a vertical stem about one pixel wide lands on the grid in some places and straddles two pixel columns in others.

In the Text Editor screenshot, the "h" and "r" of the 16-px system font are one column of full ink, while "i", "l", "t" and "p" are two columns of partial ink (50/50 or 25/75).
The contrast curve `c^(1/1.45)` makes this worse:
a 50/50 stem becomes 0.62 + 0.62 = 1.24 of ink against 1.0 for a stem on the grid, and the blend in screen values darkens partial pixels again.
The same letters look heavy and blurred in one place and crisp in another, and running text looks uneven.

Options considered:
1. **Whole-pixel placement only** (phase 0, pen rounded). The rasters at phase 0 are not snapped, so stems that fall between columns at phase 0 stay split everywhere: consistent but blurred.
2. **Snapped stems with the font's linear advances.** This was tried first:
   - Each glyph was drawn as the autohinter's normal-mode outline and placed at a whole pixel near its unhinted place: first by its ink centre, then also choosing the pixel that keeps its gap to the previous glyph.
   - Stems became even, but normal hinting widens glyphs as it rounds stem widths up and moves edges (an "m" from about 6.1 to 7.0 px of ink at 16 px).
     The hinter's advances grow with the glyphs; linear advances do not, so the gaps absorbed the growth.
   - At 16 px, 110 of 752 gaps in a sample text stayed more than half a pixel off and the worst 1.3 px. Letters ran together, as the "s" into the "e" of "Assembly".
3. **Snapped stems with hinted advances** (FreeType's full hinting).
   Each glyph advances by the hinter's whole-pixel width, so the pen stays on whole pixels and the gaps are the ones the hinter made.
   Text gets a little wider (about 6% at 16 px) and every measured width changes with it.
4. **A gamma-correct blend and a softer contrast curve.** This makes the difference in weight smaller but leaves straddling stems blurred.

The user compared 2 and 3 side by side and chose 3.

## Decision

Option 3, for upright Latin text at small sizes:

- **When.** Text with a Latin face that is not italic and a font height of at most `STEM_SNAP_MAX_PX` (32 px; the system font is 16) has its stems snapped (`snaps_stems`).
  - Italic text keeps ADR-0047's light hinting and quarter-pixel placement. The autohinter does not hint slanted stems horizontally (FreeType's rule, which `skrifa` follows), so snapping would only lose the quarter-pixel spacing.
  - Above 32 px, stems are several pixels wide, a straddle shows little, and the font's own spacing matters more; those sizes also keep ADR-0047.
- **Hinting.** The autohinter runs with `Target::Smooth { mode: Normal, preserve_linear_metrics: false }`.
  Vertical stems are moved to whole pixels relative to the glyph's origin and their widths rounded to whole pixels; the vertical hinting of ADR-0047 is unchanged.
  The hinted outline is rasterised at phase 0.
- **Advances.** A snapped glyph advances by the hinter's advance (`AdjustedMetrics::advance_width`, whole pixels), and is drawn at the rounded pen.
  CJK glyphs (never hinted) and Unifont glyphs in the same text keep their own advances and are placed at the rounded pen as well.
- **One set of advances everywhere.** Measuring uses the advances drawing uses:
  - `text_width`, `fit_text` and `char_advance` (which hints the glyph first for snapped text), so GPI widths, `GpiQueryTextBox` and control layouts;
  - `metrics`' average and largest character widths, so `FONTMETRICS`, the font dialog and dialog units grow with the text, and dialog controls keep room for their labels.
- **The contrast curve stays.** With stems on the grid, it only affects anti-aliased edges and curves, as ADR-0047 intended. A gamma-correct blend remains not done.

## Consequences

- Stems of the same letter look the same everywhere in upright text up to 32 px, and the gaps between letters are the hinter's, so small text is crisp and evenly spaced.
- Snapped text is about 6% wider at 16 px (proportional faces). A fixed-pitch cell becomes a whole number of pixels: IBM Plex Mono's 7.38-px cell at 16 px is 7, so such text is about 5% narrower and every cell the same.
- Measured widths, dialog units and layouts change with the advances. Every golden picture with such text and the screenshots are regenerated.
- Each glyph of such text is cached once instead of once per quarter-pixel phase. Measuring a character of snapped text (`char_advance`) hints it, where ADR-0047's measured without rasterising.
- Hinting instances are cached by face, size and mode, so text at one size in both modes (upright and italic) builds two instances.
- Warpine's choices (unverified): the 32-px limit, and italic text left unsnapped.
