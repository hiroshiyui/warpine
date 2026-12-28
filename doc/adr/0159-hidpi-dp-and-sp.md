# ADR-0159: HiDPI with density-independent pels (dp) and a text scale (sp)

- **Status:** Accepted (step 1, the scales, and step 2a, scaled presentation with input in pels, implemented 2026-12-05; step 2b part 1, a copy in host pixels, 2026-12-09, not shown yet; `~/.claude/plans/hidpi-dp-sp.md`)
- **Date:** 2026-12-04
- **Sources:** Android's [density-independent pixels and scale-independent pixels](https://developer.android.com/training/multiscreen/screendensities); SDL3's per-display content scale

## Context

Warpine draws one host pixel per OS/2 pel. On a HiDPI display (2× or 1.5× laptops), windows, text and controls come out tiny.

Android solves the same problem with two units:
- **dp** (density-independent pixels): layout units that become `dp × density` device pixels;
- **sp** (scale-independent pixels): dp further scaled by the user's text-size preference.

OS/2 programs work in pels and assume one pel is one screen pixel: `SV_CXSCREEN`, window positions, GPI coordinates and bitmaps are all in pels.
Dialogs are laid out in dialog units, derived from the system font's average character size, so they already follow the font's size.
`DevQueryCaps` reports the display's resolution.

The user chose the design below on 2026-12-04, from options with the trade-offs laid out.

## Decision

1. **The OS/2 pel is the dp.** Programs keep working in pels, and nothing in their coordinates changes:
   - `SV_CXSCREEN`/`SV_CYSCREEN` are the screen's size in pels, the host size divided by the scale.
   - Warpine draws each pel as `scale` host pixels.
2. **The scale comes from the display, with overrides:**
   - by default, SDL's content scale of the display the session starts on;
   - `WARPINE_SCALE` sets the dp scale, and `WARPINE_TEXT_SCALE` the sp text scale on top of it;
   - tests and CI pin both to 1.
3. **Fractional scales, snapped.** Any scale is allowed: 1, 1.25, 1.5, 1.75, 2 and so on.
   - Shapes, text and Warpine's own vector drawing (outlines, anti-aliased discs and strokes) scale smoothly.
   - One-pel lines, bevels, frames, focus marks and the stipple snap to whole host pixels. A one-pel line becomes `round(scale)` pixels, at least 1, so bevels stay crisp.
   - Guest bitmaps and pointers are scaled, smoothly at fractional scales.
   - Icons from the Breeze assets are rasterised at the scaled size where their sources allow.
4. **One scale per session.** The session's desktop server fixes the dp and sp scales when it starts, and every program and window of the session uses them.
   Moving a window to a display of another density keeps the session's scale.
   Per-display scales would make surfaces, the desktop protocol and input mapping handle changing scales; they are not done.
5. **What programs see:**
   - **dp:** logical pels, plus a true resolution. `DevQueryCaps` (`CAPS_HORIZONTAL_RESOLUTION` and its font-resolution counterparts) reports 96 × scale dpi, so a DPI-aware program can choose sharper bitmaps; others are unaffected.
   - **sp:** a larger system font.
     The text scale multiplies the system font's size, so `FONTMETRICS`, `GpiQueryTextBox` and dialog units follow it, and dialogs grow with their text, as with a larger system font on OS/2.
     Fonts a program chooses by point size scale with the resolution it is told.
6. **Input.** Pointer positions are converted from host pixels to pels in one place, the input path, before hit-testing or delivery. Results are rounded to the pel under the pointer.

## Consequences

- Surfaces are allocated in host pixels, `MAX_SURFACE_DIM` applies to host pixels, and the desktop protocol carries the session's scales when a client connects (a protocol version bump).
- Every drawing path takes the scale:
  the surface rasteriser (`DrawOp` in pels, drawn in host pixels), fonts (`FontSpec` px × scale), chrome, menus, controls and the compositors.
  Golden pictures are kept at scale 1, with added tests at 1.5 and 2.
- Text sizes at scale ≠ 1 change hinting choices: ADR-0158's 32-px limit applies to host pixels.
- Warpine's choices (unverified): the 96-dpi base, the rounding of snapped lines, the smooth scaling of guest bitmaps, and the session-wide scale.

## Addendum (2026-12-05): step 1, the session's scales

- **What.** `gui/scale.rs`'s `SessionScale` holds the dp and sp scales:
  - **dp:** `WARPINE_SCALE` when it holds a number from 1 to 4, else SDL's content scale of the display (clamped to the same bounds), else 1;
  - **sp:** `WARPINE_TEXT_SCALE` within the same bounds, else 1.
  A value outside the bounds is ignored with a warning.
- **One per session.**
  The desktop server fixes the scales when it starts, from the display its window opens on, and `Welcome` carries them in thousandths (protocol 15).
  A client refuses scales outside the bounds. An in-process desktop chooses them the same way.
  The GUI gives them to the window manager (`WindowManager::session_scale`) on its first pass.
- **Not applied yet.** Nothing draws with them: surfaces, text, chrome, input and what programs see are steps 2–7 of the plan. The server logs the scales it chose.
- **Tests.** Unit tests: `scales_come_from_the_overrides_or_the_display` and `scales_travel_in_thousandths`, plus the protocol round trip. The integration tests pin `WARPINE_SCALE` and `WARPINE_TEXT_SCALE` to 1.
- **Warpine's own (unverified):** the bounds of 1 to 4, the thousandths, and ignoring an out-of-range override rather than clamping it.

## Addendum (2026-12-05): step 2a, the desktop presented at the scale

Rendering every drawing operation in host pixels (step 2) means reworking the whole rasteriser. A smaller step comes first, so a scaled session is usable now:

- **Presentation.** The desktop is still drawn in pels. Its window holds `pels × dp` host pixels:
  it is made high-density, and its size in SDL's points is `pels × dp / pixel density` (where a point holds 2 pixels, as on a 2× Wayland or macOS display, the system already enlarges a window; sizing it in pixels scaled the desktop twice, found by the code review of 2026-12-05).
  The renderer scales each frame up: the canvas's logical size is the desktop's in pels (`SDL_SetRenderLogicalPresentation`, letterboxed).
  Textures are scaled sharply (nearest) at a whole scale and smoothly (linear) at a fractional one.
  The desktop server and an in-process desktop both do it (`compositor.rs`: `present_in_pels`, `canvas_pels`); at scale 1 nothing changes.
- **Input (step 6).** Host pointer events are converted to pels in one place, as the events are read (`Event::convert_coords`).
  A resized window's size, a pointer warp and the input method's rectangle are in points, converted with `scale::points_per_pel`.
- **One scale per process,** chosen before the window is made (`scale::set_active`): the server's, from its primary display's content scale and the overrides.
- **What stays for step 2.**
  Text, lines and bitmaps are drawn in pels and enlarged, so at fractional scales they are soft; ADR-0158's hinting still applies to pels.
  The GUI script's `dump` gives the desktop in pels on every path: the GPU paths sample the enlarged frame back (`sample_to`).
- **Tests.**
  `scale.rs`'s `sizes_scale_between_pels_and_host_pixels` and `window_points_follow_the_pixel_density`; `compositor.rs`'s `a_scaled_frame_samples_back_to_its_pels`; `gui_server_textures_at_scale_two_match_the_golden` (the GPU path's dump at 2×).
  `gui_at_scale_two_matches_the_golden` (2×) and `gui_at_a_fractional_scale_takes_clicks_in_pels` (1.5×, text 1.25×) match the 1× golden pictures, a scripted click in pels included.
- **Warpine's own (unverified):** letterboxing; nearest at whole scales and linear at fractional ones; the primary display's content scale for the server.

## Addendum (2026-12-05): step 2b's design, drawing in host pixels

Step 2a enlarges a desktop drawn in pels, so text and lines are soft at 1.5 and other fractional scales. Step 2b draws window surfaces in host pixels.
It touches every drawing operation (`DrawOp`'s 14 kinds), everything that reads pixels back, the pixmaps sent to the desktop server, both compositors and VIO windows.
Code outside `surface.rs` addresses a surface's buffer directly in about 140 places, most of them in the VIO console.
So step 2b is done in four parts, each with its tests. This addendum fixes their design. None of it is built yet.

1. **The surface keeps pels outside and host pixels inside.**
   - `Surface` gains the session's dp and keeps `width` / `height` in pels, which every caller uses. Its buffer is `round(width × dp)` × `round(height × dp)` host pixels.
   - **The grid:** pel `i` covers host pixels `round(i·dp)` up to `round((i+1)·dp)`, so pels tile without gaps or overlaps at every scale.
   - **Shapes:** each `DrawOp` keeps its pel coordinates and is rasterised in host pixels.
     Boxes, areas, shapes, figures and the anti-aliased discs, rings and strokes have their corners mapped through the grid, so filled areas meet exactly as in pels.
   - **Snapping (item 3):**
     - A one-pel line is the `round(dp)` host pixels (at least 1) at the start of its pel cells, so bevels and frames stay crisp.
     - The stipple and patterns repeat per pel cell, so their look is kept.
   - **Text:** `TextFont` / `GlyphRun` are rasterised at the font's pixel size × dp, at mapped positions (with × sp for the system font in step 3). ADR-0158's 32-pixel hinting limit applies to host pixels.
   - **Blits:** a guest bitmap is enlarged to the cells it covers, nearest at whole scales and smooth at fractional ones (item 3). A ROP that reads the destination works on host pixels, and the pattern is taken per pel cell.
   - **Damage** rectangles are in host pixels.
   - Surfaces at dp 1 take exactly today's paths, so every golden picture at scale 1 stays as it is.
2. **Reading back gives pels.**
   - `GpiQueryPel`, a blit out of a window, and the GUI script's dumps read the host pixel at the centre of a pel's cell, so programs keep seeing the pels they drew.
   - **Memory presentation spaces stay at dp 1.**
     A bitmap is data a program sets and reads exactly (`GpiSetBitmapBits` / `GpiQueryBitmapBits` must round-trip), so only window and screen surfaces are scaled.
     A blit from a memory space to a window is an enlarging blit; a blit from a window to a memory space reads the cell centres.
3. **The desktop and the server.**
   - Pixmaps go to the server in host pixels, with their size in pels beside it: a desktop protocol bump.
   - Both compositors stop enlarging. The window keeps its size in points (step 2a), and the GPU textures and the CPU frame are in host pixels.
   - Input stays as it is: positions are converted to pels in one place.
   - The in-process desktop does the same, so both paths stay alike.
4. **VIO windows.**
   The 8 × 16 cells are drawn from the font at the next whole multiple and reduced smoothly at fractional scales, until a font with native sizes exists (TODO:
   VIO). The console's direct buffer writes go through the cell grid.

**Order:** part 1 with unit tests that compare a surface at 2 (read back at the cell centres) with the same drawing at 1, and new golden pictures at 1.5 and 2.
Then part 2, part 3 (a protocol bump) and part 4. Step 3 (text at the sp scale) can follow part 1.

**Warpine's own (unverified):** the rounding grid, the one-pel snap to `round(dp)` at the cell's start, memory spaces kept at dp 1, and cell-centre reads.

## Addendum (2026-12-09): step 2b, part 1 done another way: a copy in host pixels beside the pels

The design of 2026-12-05 made a surface's one buffer host pixels and had every reader take cell centres.
About 130 places outside `surface.rs` read or write a surface's buffer directly (most of them the VIO console), and every read-back path would have changed.
Part 1 is built instead as **two buffers**:

- **The pels stay the surface's truth.**
  Drawing, `GpiQueryPel`, blits out of a window, memory presentation spaces, the VIO console's direct writes and the GUI script's dumps see exactly what they saw at scale 1.
  Part 2 (reading back) needs nothing more.
- **A window's surface keeps a copy in host pixels** at the session's dp (`Surface::set_dp`, from `WindowManager::frame_surface` and `set_session_scale`; `None` at dp 1 and for bitmaps).
  Pel `i` covers host pixels `round(i·dp)` … `round((i+1)·dp)`, PM coordinates from the bottom-left, so cells tile without gaps.
- **Drawn again at the scale:**
  pels, filled boxes, box outlines (sides `round(dp)` thick at the start of their cells), solid horizontal and vertical lines (the same), clears, and text (`Text`, `TextFont`, unrotated `GlyphRun`) at its pixel size × dp, through the same rasterisers.
- **Enlarged from the pels:**
  every other operation (blits, shapes, figures, rotated text, dashed and diagonal lines) copies into the copy only the pels it changed, each filling its cell, so crisp neighbours stay crisp; and pels written past the drawing operations are found by comparing the pels with a snapshot when the copy is read (`Surface::hires`).
- **Clipping** puts back the host pixels of every pel outside the clip, as for the pels. A scroll moves the copy at a whole scale and enlarges the moved pels at a fractional one.

**Not shown yet:** the compositors and the pixmaps sent to the desktop server still take the pels (part 3); the copy is kept and tested. The cost is the second drawing of each operation at dp ≠ 1; nothing changes at dp 1.

**Warpine's own (unverified):** the two buffers; which operations are drawn again; enlarging the rest cell by cell; the snapshot comparison.

**Tests:** `surface.rs`:
`a_surface_at_a_whole_scale_draws_crisp_boxes_lines_and_cells`, `cells_tile_the_copy_at_a_fractional_scale`, `other_operations_and_direct_writes_are_enlarged_from_the_pels`, `text_is_drawn_again_at_the_scale`, `clipping_and_scrolling_keep_the_copy_in_step`, `scale_one_keeps_no_copy`.

## Addendum (2026-12-09): step 7, the resolution programs see

`DevQueryCaps` gives `CAPS_HORIZONTAL_RESOLUTION` and `CAPS_VERTICAL_RESOLUTION` at 96 dpi times the session's dp scale, rounded (3780 pels a metre at 1, 7560 at 2), for every device context, as the Decision says; `SV_CXSCREEN` / `SV_CYSCREEN` and `CAPS_WIDTH` / `CAPS_HEIGHT` were in pels already.
The scale is the window manager's (`session_scale`, from the desktop's handshake). Tests:
`device_caps_describe_a_true_colour_display`; `pm_bitmap_test` prints its resolution, `gui_dev_query_caps_follows_the_display_scale` runs it at 1 and 2.

## Addendum (2026-12-09): step 2b part 3, the desktop server shows the host pixels

- **Pixmaps in host pixels** (desktop protocol 19):
  a client's frame, pull-down, cascade and pop-up pixmaps are `round(n·dp)` host pixels a side (`compositor/remote.rs`).
  Pel `i` of a pixmap covers host pixels `round(i·dp)` … `round((i+1)·dp)` from its top-left.
  A frame's picture is its pels enlarged (chrome, until step 4), with the client area copied from the surface's copy in host pixels (`write_hires`) and the text cursor's cells enlarged over it.
  Items, parts and damaged areas stay pels, so the server's model, hit testing and input are unchanged; the server takes a pixmap's pel size as `round(host / dp)`.
- **The server composes in host pixels.**
  The CPU compositor keeps a desktop of host pixels (`HostDesk`), maps each damaged rectangle and each visible part through the grid, and shows it 1:1 on the logical canvas; its dump reads the cells' centres back as pels.
  The texture compositor marks a pixmap's stale areas in host pixels and draws each part's host pixels into its pel rectangle on the logical canvas.
- **Grids round apart by a pixel** at fractional scales: a part's cells start on the pixmap's grid and land on the desktop's, and as many host pixels as both hold are copied.
- **`WARPINE_HOST_DUMP=<file>`** makes the CPU compositor also write its host pixels as a PPM with each dump: a debugging aid, used to look at the scale-2 picture.
- **Not yet:** the in-process desktop (`WARPINE_DESKTOP=local`, its software and layered compositors) still enlarges its pels; chrome is drawn in pels and enlarged (step 4); VIO cells (part 4).

**Warpine's own (unverified):** the grid anchored at each pixmap's and the desktop's top-left, the one-pixel mismatch at fractional scales, the cursor enlarged over crisp text.

**Tests:**
`remote.rs`'s `pels_fill_their_cells_at_a_scale` and `client_areas_come_from_the_host_pixel_copy`; `compositor.rs`'s `pel_cells_tile_and_pixmap_sizes_come_back`; `gui_at_scale_two_matches_the_golden` writes the scale's own golden picture (`pm_font_test_scale2`, looked at in host pixels:
the client's text crisp at 2×, the title bar enlarged), and `gui_server_textures_at_scale_two_match_the_golden` gives the same picture through textures.

## Addendum (2026-12-09): step 3, the system font at the text scale

- **The system font** is `FontSpec::system()` (and `system_bold()`), no longer a constant:
  IBM Plex Sans at 16 pels × sp (`font::text_scaled`), so everything sized from its metrics follows:
  dialog units, `CAPS_CHAR_*`, `SV_CXDBLCLK`, the controls that measure their text.
- **The chrome sized by it:**
  the title bar (`constants::chrome_title_height`) and the menu bar (`menu_bar_height`) are 20 pels × sp, so the bold title and the menu items fit; other chrome (borders, scroll bars, icons) keeps its size in pels.
- **From the first moment:** a program's process takes the session's scales when its desktop link opens (`scale::set_active`, before the program draws); an in-process desktop takes them as before.
- At sp 1 every size is as it was, so the golden pictures at scale 1 stand.
  `gui_at_a_fractional_scale_takes_clicks_in_pels` (dp 1.5, sp 1.25) has a golden of its own, `pm_menu_pulldown_scaled`, looked at in host pixels:
  the larger title, menu bar and pull-down items fit, and the click in pels still opens the pull-down.

**Warpine's own (unverified):** 20 pels × sp for the title and menu bars; the other chrome unscaled; the scale taken when the link opens.

**Tests:** `font.rs`'s `the_text_scale_enlarges_system_sizes`; `gui_at_a_fractional_scale_takes_clicks_in_pels`.

## Addendum (2026-12-09): a golden check in host pixels

The pel golden of a session at a scale samples the cells' centres, so a regression that enlarges pels again (blocky text) can sample alike.
Each scaled golden test (`check_gui_golden_scaled`) now also writes the desktop server's host pixels (`WARPINE_HOST_DUMP`, which the sandbox lets the server write beside the dump) and compares a host golden, `<name>.host.sig`:
per 32-pixel tile, the number of neighbouring host pixels inside one pel cell (the `round(i·dp)` grid) that differ.
A pel enlarged into its cell counts none; anything drawn at the scale counts some.
Chrome enlarged from pels counts none today, so step 4 changes these goldens by design.

**Warpine's own (unverified):** the measure, its 32-pixel tiles and a tolerance of 8 a tile.

**Tests:** `host_detail_counts_differences_inside_pel_cells`; `gui_at_scale_two_matches_the_golden` (`pm_font_test_scale2.host.sig`:
the client's text has detail, the chrome none) and `gui_at_a_fractional_scale_takes_clicks_in_pels` (`pm_menu_pulldown_scaled.host.sig`:
an empty client, enlarged chrome, none).

## Addendum (2026-12-09): step 4, chrome at the scale

- **A canvas in pels at a scale** (`src/gui/canvas.rs`): Warpine's chrome is drawn on a `Canvas` instead of a bare pel buffer.
  Every coordinate is a pel; pel `i` is host pixel `round(i·dp)` from the buffer's top-left, or from the picture's when a part is drawn on a buffer of its own (`Canvas::at`), so a part lands on the cells of the picture it belongs to.
  Rectangles fill their cells (a one-pel line is a cell thick, `round(dp)` give or take a pixel at fractional scales), text is drawn in its face at `px × dp` from its cell, icons are sampled into their square's host pixels, anti-aliased glyphs (the close button's cross, check marks, submenu arrows) are drawn with their coordinates and widths times dp.
  At dp 1 the canvas draws what drawing into pels drew, so the pictures at scale 1 stand.
- **What is drawn on it:**
  the title bar (buttons, the system-menu icon, the title, a minimized frame's icon and title), the frame border, the menu bar, pull-downs and their cascades, and pop-up menus (with the system menu).
  Owner-drawn menu items stay the owner's pels, enlarged into their cells.
- **The desktop server's pictures:** a frame redrawn whole at a scale is composed in host pixels:
  its pels enlarged, the client's host-pixel copy, then the chrome painted at the scale over them (title bar and menu bar on buffers of their own, so nothing passes their edges); pull-down, cascade and pop-up pixmaps are drawn at the scale.
  Partial updates still touch only the client inside the border ring.
  This also fixes part 3's pictures, where the client's host-pixel copy was pasted over the frame border along the client's edges.
- **Not yet:** the in-process desktop (`WARPINE_DESKTOP=local`) enlarges its chrome with the rest (with part 3); icons and pointers are drawn from their 16- and 32-pel pictures (step 5).

**Warpine's own (unverified):** text at `px × dp` placed from its top cell; the title's fit and the menu items' places measured in pels, the larger face drawn from the same cells; owner-drawn items enlarged.

**Tests:**
`canvas.rs`'s five tests (cells at whole and fractional scales, the clip, a part on the picture's grid, text and icons at the scale); the scaled goldens:
`gui_at_scale_two_matches_the_golden` and `gui_at_a_fractional_scale_takes_clicks_in_pels` (their host goldens now count the title's and menus' detail), and `gui_popup_cascades_at_scale_two_match_the_golden` (`pm_popup_cascade_scale2`:
the pop-up menu and two cascades at 2×), each looked at in host pixels.

## Addendum (2026-12-09): step 2b part 3 and step 4 for the in-process desktop

- **One frame painter at the scale:** `draw_placed_frame_at_scale` draws a frame into a picture in host pixels, inside a pel clip:
  the client from its surface's host-pixel copy (its pels enlarged when a surface has none), the text cursor's cells enlarged, then the chrome and the open pull-downs painted at the scale.
  The desktop server's frame pixmaps (its picture at the frame's origin), the in-process software compositor and the in-process layered compositor all use it.
- **The in-process software compositor** keeps the desktop in host pixels at a scale (the `HostDesk` the server's CPU compositor had, now part of the software compositor both use):
  each damaged rectangle's cells are filled and the frames reaching into it drawn at the scale on the desktop's own grid, then presented 1:1 on the logical canvas; its dump samples the cells' centres, and `WARPINE_HOST_DUMP` writes its host pixels.
- **The in-process layered compositor** keeps its frame, pull-down and pop-up textures in host pixels at a scale and draws each part's cells into its pel rectangle on the logical canvas; a client's changes are drawn at the scale into their cells' block and uploaded there.

**Warpine's own (unverified):** the in-process desktop draws frames on the desktop's grid (the server, on each pixmap's), so at fractional scales a frame's cells may differ by a pixel between the two.

**Tests:**
`canvas.rs`'s `images_and_host_pixels_are_clipped_in_pels`; `gui_in_process_desktop_at_scale_two_matches_the_golden` (the software compositor against the pel and host goldens, the layered one against the pel golden), `gui_in_process_desktop_at_a_fractional_scale_matches_the_golden`, `gui_in_process_popup_cascades_at_scale_two_match_the_golden`:
the server's goldens hold in-process.

## Addendum (2026-12-09): step 2b part 4, VIO windows

- **At whole scales** a VIO window's cells, 8 × 16 Unifont bitmaps resampled to the window's Font Size, enlarged into their cells are the picture drawing them at the scale would give: the pels go on being enlarged.
- **At fractional scales** the text view is rendered again with cells `ceil(dp)` times their size (the cursor and the mark with it), its part shown in the view reduced smoothly (each host pixel the average of the pixels it covers,
  `text_renderer::reduce_smoothly`) to the view's host cells, and written into the surface's copy in host pixels (`Surface::put_hires`, which takes those pels as drawn, so they are not enlarged over it).
  Strokes then keep one width across the window instead of alternating between one and two pixels. The scroll bars stay enlarged pels.
- The console's direct writes stay on the pels (the design's "through the cell grid" was for a surface of host pixels alone, which part 1 did not build).
- **Not yet:** a font with native sizes (TODO "Fonts of other cell sizes").

**Warpine's own (unverified):** the next whole scale and an area average as the reduction.

**Later (2026-12-09):**
the screen at the whole scale is kept between updates; when only the cursor moved or blinked, its rows alone are drawn again and reduced, with a pel row above and below (a host row on a cell's edge averages both cells), as the pels already were (`row_bands`, `text_renderer::reduce_smoothly_rows`; tests `a_cursors_rows_give_their_bands`, `some_rows_reduce_as_in_the_whole`).

**Tests:**
`surface.rs`'s `host_pixels_put_over_pels_stay`; `text_renderer.rs`'s `reduction_averages_what_a_pixel_covers`; `vio_window_text_is_reduced_smoothly_at_a_fractional_scale` (CMD.EXE at 1.5:
its text view holds the greys between black and its text's light grey, none without the reduction), looked at in host pixels.

## Addendum (2026-12-09): step 5, system icons at the scale (first part)

- **Larger renders:** the system icons at 64 × 64 (ADR-0147 addendum), `assets::icon_host_image`.
- **A picture's larger render travels with it:**
  `DrawOp::BlitAlpha` carries an optional `HostImage`; a surface at a scale draws that, resampled to the blit's cells (an alpha-weighted area average, `surface::resample_argb`), into its host-pixel copy instead of enlarging the pels; programs still read the 32-pel pels.
- **Where:** a message box's system icon, a system-icon static control drawn whole (`SS_SYSICON`), and the chrome's default icon of a minimized frame (`Canvas::picture`).
- **Not yet:**
  icons drawn through pointer handles (`WinDrawPointer`, buttons, containers, value sets, a frame's own icon) and mini icons stay enlarged; the icon library has 16 and 32 pels only; the host pointer keeps its 32-pel image (SDL's alternate cursor images are outside the safe `sdl3` API).

**Warpine's own (unverified):** 64 pels as the one larger size, resampled to every scale; the larger render only for a picture drawn whole.

**Tests:**
`assets.rs`'s `every_icon_has_a_render_for_display_scales`; `surface.rs`'s `pictures_with_a_larger_render_draw_it_at_a_scale` and `resampling_weighs_colours_by_alpha`; `canvas.rs`'s `pictures_fill_their_square_blended`; `gui_pm_msgbox_test_at_scale_two_matches_the_golden` (`pm_msgbox_test_scale2`, the information icon from its 64-pel render), looked at in host pixels.

## Addendum (2026-12-09): the controls' shapes and diagonal lines at the scale

- **The controls' anti-aliased shapes** (`DrawOp::Smooth`:
  radio buttons, check marks, arrows, the pictograms of ADR-0140's addendum) are drawn again in the host-pixel copy with their coordinates, radii and widths times dp (`SmoothShape::mapped`, which the chrome's `Canvas` shares).
  Programs never draw them, so nothing they read back changes.
- **Solid diagonal lines** (`DrawOp::Line` with the solid style, overpaint or leave-alone) are drawn between the cells' corners in host pixels with a square brush `round(dp)` wide, instead of as enlarged steps.
- **Still enlarged:**
  patterned lines (their 16-pel style would shrink to host pixels), other mixes, `Shape` and `Figures` (arcs, areas, paths and wide lines, whose pel-exact insides need their own mapping), raster-operation blits and transformed text.

**Warpine's own (unverified):** the brush `round(dp)` wide from the cells' corners; the shapes' coordinates simply multiplied by dp.

**Tests:**
`surface.rs`'s `smooth_shapes_are_drawn_at_the_scale` and `diagonal_lines_are_drawn_at_the_scale`; `gui_pm_button_test_at_scale_two_matches_the_golden` (`pm_button_test_scale2`:
check boxes and radio buttons at 2×), looked at in host pixels.

## Addendum (2026-12-09): step 5, system icons through pointer handles

- **A pointer image carries its larger render:** `PointerImage::hi`, set for the system icons' pictures (`WinQuerySysPointer` copies), never sent to the desktop server nor shown as the host cursor.
- **Drawn from it at a scale:**
  `WinDrawPointer` without `DP_*` options draws such an image as one `BlitAlpha` carrying the render (its pels are opaque or clear, so the pels come out as before);
  `paint_icon_handle` (icon buttons, containers, value sets) passes the render, or a system handle's 32-pel icon's, with a blit that holds the whole picture;
  a message box with a system icon's handle, and the chrome's icon (`Canvas::icon`), use it too.
- **Not yet:** mini icons, programs' own icons (no larger picture exists), the icon library's sizes, the host pointer.

**Warpine's own (unverified):** `DP_HALFTONED` / `DP_INVERTED` drawings and cropped blits keep the enlarged pels.

**Tests:** `pm_winutil.rs`'s `system_icons_carry_their_larger_render_to_a_scaled_surface`; `gui_icons_from_handles_at_scale_two_match_the_golden` (`pm_cnricon_test_scale2`, `pm_picbutton_test_scale2`), looked at in host pixels.

## Addendum (2026-12-09): fixes from the v0.0.31 review

- **Pels written past the operations** (`put_span`, `put_row`) are enlarged into the copy before an operation over the same area takes it into its snapshot, before a clipped drawing saves the copy's block, and before a scroll moves the copy; they were left out of the copy for good where a text band or a scroll passed over them.
- **A one-pel line or outline is at most its cell's host pixels thick** (`HiRes::thickness_in`):
  at 1.5 the cells are 2 and 1 pixels wide, and a line 2 wide spilled into the next cell, past the area synced and clipped.
  A diagonal line's brush is at most its last cells' size.
- **Frames' sizes:** a frame's pel size is limited so its host pixels fit the largest texture or pixmap (`pels_within`: `floor(8192 / dp)`).
- **Memory at large scales:**
  a picture with a larger render is resampled only where it lands on the surface or canvas (`resample_argb_part`), and a VIO window's view at the whole scale is rendered alone, not the whole screen (`text_renderer::render_rows_from`).
  Resampling weighs each source pixel by its share of the destination pixel, so a large enlargement no longer comes out nearly transparent.

**Warpine's own (unverified):** lines at fractional scales alternate between `floor(dp)` and `round(dp)` pixels with their cells.

**Tests:**
`surface.rs`'s `pels_put_before_a_drawing_reach_the_copy`, `one_pel_lines_stay_in_their_cells_at_a_fractional_scale` and `pictures_are_resampled_only_where_they_land`; `compositor.rs`'s `frames_at_a_scale_fit_the_largest_texture`; `text_renderer.rs`'s `a_window_of_the_screen_matches_that_part_of_a_full_render`.

## Addendum (2026-12-09): arcs, areas and wide lines at the scale

`DrawOp::Shape` (arcs, patterned areas, wide lines) and `DrawOp::Figures` (GPI areas, paths, polygons) were their pels enlarged.

- **Drawn again in host pixels** when the outline is solid (overpaint or leave-alone) and the fill solid overpaint:
  the same figures, by the same rasteriser (`Surface::figures`), with each point mapped into its cell and the outline and boundary `round(width · dp)` wide (`Surface::figures_at_scale`).
- **The mapping:**
  where the inside is by pel centres (shapes, figures with a boundary), a point goes to its cell's centre, rounded down, so a brush covers the cell at a whole scale; where it is by the top-left rule (figures without a boundary), x goes to its cell's left edge `g(x)` and y to `g(y + 1) − 1`, so a pel rectangle fills exactly its pels' cells.
- **Never past the touched cells:**
  the figures are drawn in a scratch surface holding the copy's block under the pels the operation can touch, and copied back; a slanted outline's brush may lie half a pel to one side of the enlarged one inside that block.
- **Still enlarged:** patterned outlines and fills, other mixes (their pels would not match). The points are GPI's, in pels: a large arc is a polygon whose corners show at the scale.

**Warpine's own (unverified):** the cell-centre and corner mappings, centres rounded down, widths `round(width · dp)`.

**Tests:**
`surface.rs`'s `shapes_and_figures_are_drawn_at_the_scale` (a slanted edge stepping inside cells, nothing past the shape's cells, a top-left rectangle exactly its cells at 1.5, a patterned fill enlarged); `gui_pm_shapes_test_at_scale_two_matches_the_golden` (`pm_shapes_test_scale2`), looked at in host pixels.

## Addendum (2026-12-09): arcs through their exact points

The arcs drawn again at the scale (the addendum before) went through GPI's points, rounded to whole pels, so a large circle showed its polygon's corners at 2×.

- **`DrawOp::Fine`:** a `DrawOp::Shape` with its points before they were rounded (`f32`, PM coordinates).
  It is drawn in pels, bounded and moved as its shape; a surface at a scale draws the shape again through the exact points, each mapped to the cell centre of its position (`floor((v + 0.5) · dp − 0.5)`), still in the scratch surface of the touched cells.
- **Where:** `GpiFullArc`, `GpiPartialArc` (with the line from the current position) and `GpiPointArc` keep their exact points (`pm_shapes::*_exact`, the same points before `pel`; in device pels under a transform).
- **Areas and paths too** (later the same day):
  the figure builder (`pm_area::Figures`) keeps each figure's exact points beside its pels (an arc's from `Part::ArcTo` / `Part::ArcClosed`, a line's its pels), and an area (`GpiEndArea`) or a path filled or outlined (`GpiFillPath`, `GpiOutlinePath`) carries them as `DrawOp::Fine`, now one list per figure; mapped like the pels (cell centres, or the top-left rule's corners without a boundary).
  A path widened (`GpiStrokePath`, `GpiModifyPath`), a clip path and a region keep the pels.

**Tests (areas):** `pm_area.rs`'s `figures_keep_their_arcs_exact_points`; `surface.rs`'s `figures_with_exact_points_are_smooth_at_the_scale`.

**Warpine's own (unverified):** the exact points as `f32`, at most `MAX_SHAPE_POINTS` of them.

**Tests:**
`pm_shapes.rs`'s `exact_arc_points_round_to_the_pels`; `surface.rs`'s `arcs_with_exact_points_are_smooth_at_the_scale` (the same pels, another host picture, nothing past the cells); `pm_shapes_test_scale2` regenerated and looked at.

## Addendum (2026-12-09): patterns and line styles at the scale

Patterned areas and styled lines were their pels enlarged.

- **In pels at the scale:**
  the scratch surface that draws shapes and figures again (`figures_at_scale`) knows its scale and its origin in host pixels (`Surface::pel_space`):
  an area pattern is looked up at the pel each host pixel lies in, and a line style advances one bit every `dp` host steps, so the 8 × 8 patterns and the 16-pel styles keep their pel spacing, each bit `dp` host pixels.
- **Which:**
  shapes and figures with any outline style (overpaint or leave-alone) and any fill pattern (overpaint, a background mix of overpaint or leave-alone); a styled `DrawOp::Line` (a dotted focus frame, a dashed line) as `round(dp)` one-pixel lines side by side across its minor axis, so its dashes keep their length.
- **A styled outline of a shape** (later the same day):
  its brush is stamped across each segment (along the minor axis) rather than as a square, so its dashes keep their length too (test `styled_outlines_keep_their_dash_length_at_the_scale`).
- **Still enlarged:** other mixes, which read the pels.

**Warpine's own (unverified):** the pel a host pixel stands for (`floor(host / dp)`), the style's step count divided by dp.

**Tests:**
`surface.rs`'s `styled_lines_keep_their_pel_spacing_at_the_scale` (a 4-on, 4-off line in 8-pixel dashes at 2×) and `shapes_and_figures_are_drawn_at_the_scale` (a patterned fill one colour a cell inside the shape); `pm_button_test_scale2` (the dotted focus frame) and `pm_picbutton_test_scale2` (a disabled button's halftone) regenerated and looked at.

## Addendum (2026-12-09): every mix at the scale

Drawings with another mix than overpaint (XOR rubber bands and tracking rectangles, inverted selections, the other `FM_*` mixes) were their pels enlarged: the reasoning was that a mix reads the pels, which the copy does not hold.

- **A mix is a function of a pixel and the colour drawn**, so it applies to the copy's host pixels as to the pels:
  XOR drawn twice puts the copy back as it puts the pels back. What must not happen is a pixel painted twice in one drawing, which XOR would undo.
- **Each pixel once:** filled boxes, axis lines and pels were already one rectangle each, with any mix.
  Shapes and figures go through the figures rasteriser, whose mask paints each pixel once; it now takes every mix.
  A box outline with another mix goes through it as its closed path (the four sides `scaled_ops` draws overlap at the corners); a diagonal with another mix as `round(dp)` one-pixel lines side by side (its square brush overlapped).
- **Still enlarged:** raster-operation blits.

**Warpine's own (unverified):** mixes applied to host pixels.

**Tests:** `surface.rs`'s `xor_drawings_at_a_scale_undo_themselves` (an outline, a diagonal, a filled shape and a dotted line drawn twice with XOR at 1.5× and 2× leave the copy as it was; an XOR diagonal steps inside cells).

## Addendum (2026-12-09): raster-operation blits at the scale

**Context.** `GpiBitBlt`'s raster operations were enlarged from the pels they changed:
a selection inverted with `ROP_DSTINVERT`, a masked blit's AND and OR, or a window's text copied with `ROP_SRCCOPY` turned the crisp text under them back into enlarged pels.

**Decision.**
- A `DrawOp::Blit` at a scale is applied to each host pixel of its pels' cells (`Surface::blit_at_scale`):
  the pixel becomes `rop3(rop, P, S, D)` with P the pattern's colour at the pel (patterns keep their pel spacing), S the source's pel and D the host pixel itself.
  An operation reading the destination keeps the detail under it, and one that undoes itself (`DSTINVERT`, XOR) puts the copy back when drawn twice; one reading only P and S fills each cell with the pel's colour, as enlarging did.
- A window as the source of an unstretched blit gives its host pixels too (`Surface::host_block`, the `hi_src` of the operation): S is then the source's host pixel, so text copied within or between windows stays crisp.

**Warpine's own (unverified):**
the source's host pixels only at a whole scale (at 1.5 a source's and a target's cells can differ in size) and only for an unstretched blit from a window wholly on its surface; memory bitmaps have no host copy.

**Tests:**
`surface.rs`'s `blits_at_a_scale_are_applied_to_the_host_pixels` (DSTINVERT over a diagonal drawn at the scale inverts each host pixel and twice puts it back, at 1.5× and 2×;
a source's host pixels copied as they are, ones of the wrong size ignored) and `host_blocks_are_taken_at_whole_scales_only`;
`pm_figures_test` (text inverted by `ROP_DSTINVERT` and copied by `ROP_SRCCOPY` from the window to itself) and its goldens, looked at.

## Addendum (2026-12-10): transformed text at the scale

**Context.** Upright glyph runs were drawn again at the scale, but text under a character angle (`GpiSetCharAngle`), shear (`GpiSetCharShear`) or a transform with rotation was enlarged from its pels.

**Decision.** A `DrawOp::GlyphRun` with any matrix is drawn again in host pixels as an upright one is:
its glyph origins mapped into their cells, its font at the scaled size, the same matrix.
The matrix is linear in glyph units, so the result is the pels' glyphs times dp, rasterised from the outlines (`glyph_transform.rs`); Unifont fallbacks are mapped pel by pel at the scaled cell size.

**Tests:** `surface.rs`'s `transformed_text_is_drawn_again_at_the_scale` (a rotation and a shear:
the pels as at 1×, the host cells along the glyphs' edges split; fails with the old upright-only rule); `pm_figures_test`'s rotated and sheared words in its goldens, looked at.

## Addendum (2026-12-10): arcs in widened paths

**Context.** `GpiStrokePath` and `GpiModifyPath(MPATH_STROKE)` outlined a wide line from the path's pels, so an arc in it was a polygon through whole pels at any scale, while filled and outlined paths already kept their arcs' exact points.

**Decision.**
- A path with an arc is stroked from its exact points (`stroke_outline_exact`):
  the wide line's polygons (a rectangle a segment, a polygon a join and an end) are made from them, rounded to pels for the pels, and their exact points kept with them (`PathState::Stroked`'s third field, `DrawOp::Fine`), so a surface at a scale draws the line's curves through those.
  A path without an arc is stroked from its pels as before; a line one pel wide keeps the figures' exact points under its brush.
- In that case each segment reaches half a pel past its joins (`SEAL_OVERLAP`): an exact arc's segments are shorter than a pel, and rounding each polygon's corners on its own opened slivers between them, at 1× as at 2×.

**Warpine's own (unverified):** the half-pel overlap at the joins of a stroked arc; at 1× the stroked arc's pels follow the exact outline (an edge pel may differ from the outline through rounded points).

**Tests:**
`pm_area.rs`'s `wide_lines_along_arcs_keep_their_exact_points` (one exact list a polygon, the pels their rounding, none without an arc; a half circle of segments shorter than a pel drawn at 2× has no hole, and 44 without the overlap); `pm_figures_test`'s half circle stroked 6 pels wide (2 more checks) and its goldens, looked at.

**Sample goldens (2026-12-09):** `samples/pm_figures_test` draws the addenda's figures through a program:
a pie through an area, an arch filled and outlined through paths with an arc, a dashed circle and XOR bands (one drawn twice); `gui_pm_figures_test_checks_areas_paths_and_xor_at_both_scales` checks its pels at 1× and 2×, `gui_pm_figures_test_matches_the_goldens_at_one_and_two` compares its picture (`pm_figures_test`, `pm_figures_test_scale2`), both looked at.

## Addendum (2026-12-13): step 5, the rest: programs' icons, mini icons, stretched and bitmap blits

**Context.**
Step 5 had left programs' own icons, `WinDrawPointer`'s `DP_MINI` and the host pointer, and blits whose source's cells differ from the target's (a fractional scale, a stretched blit) or whose source is a memory bitmap, which had no host copy, enlarged from their pels.

**Decision.**
- **Programs' icons from their bitmap arrays.** An OS/2 icon file may hold the picture at several sizes (a bitmap array, IBM's *Bitmap File Format*).
  The decoder (`pointer_codec::decode_pointer_set`, still pure and fuzzed) gives, beside the 32-pel picture it shows, the array's larger entries of the same shape and kind (colour or not), and its 16-pel mini entry.
  `WinLoadPointer`, a frame's `FCF_ICON` and an icon static (`SS_ICON`) carry the larger entry that fits the session's scale as the picture's larger render (`pm_pointer::pointer_from_resource`:
  the smallest at least 32 × dp pels wide, else the largest), so they are drawn from it wherever system icons are.
  An icon without larger entries stays its pels enlarged: no larger picture exists.
- **`DP_MINI`** (`<pmwin.h>` 0x0004; the PM Reference's `DP_MINIICON`, "Bit map of a mini icon"):
  `WinDrawPointer` draws the pointer's mini icon, the bitmap array's mini entry or `WinCreatePointerIndirect`'s `hbmMiniPointer` / `hbmMiniColor` (kept by the pointer table, `PointerManager::mini`), with its own pels at every scale; a pointer without one draws its picture reduced to 16 pels (its longer side), at a scale from the picture or its larger render.
  Icon buttons, containers and value sets take the mini icon in places of 16 pels or less, as they did the system icons'.
  The SDK's `pmctl.h` gains `DP_NORMAL` and `DP_MINI`.
- **Blit sources in host pixels at any scale, stretched too.**
  A blit's source host pixels now come with the target rectangle they span (`surface::HostSource`), and each host pixel of the target takes the source's host pixel in proportion (`blit_at_scale`):
  a fractional scale's cells of different sizes, and a stretched or compressed blit (the whole source rectangle over the whole target), are drawn from the source's host pixels, not its pels.
  `Surface::host_block` gives a block at any scale.
- **Memory bitmaps keep a host copy.**
  A bitmap made at a display scale keeps a copy in host pixels as windows do (`WindowManager::give_host_copy`), so text and shapes drawn into a memory presentation space stay crisp where they are blitted; a scale known later gives the bitmaps made before theirs.
  The copies of a process's bitmaps hold at most 32 M host pixels together (`MAX_BITMAP_HOST_PX`, 128 MB); bitmaps past it stay pels.
  What programs read back (`GpiQueryPel`, `GpiQueryBitmapBits`) is the pels, as before.

**Left:**
the host pointer at the scale (SDL's alternate cursor images are outside the safe `sdl3` API, and `src/gui` forbids unsafe code); icons without larger entries; a stretched blit whose source rectangle passes its surface's edge, and bitmaps past the bound (their pels enlarged).

**Warpine's own (unverified):**
which larger entry is taken (the smallest at least the scaled size); a mini icon's own pels at every scale, and the picture reduced to 16 pels for `DP_MINI` without one; `WinCreatePointerIndirect`'s mini hot spot scaled from the pointer's; the 32 M host-pixel bound; a stretched source mapped by nearest host pixel.

**Tests:**
`pm_pointer.rs`'s `bitmap_arrays_give_larger_and_mini_entries`; `pm_winutil.rs`'s `dp_mini_draws_the_mini_icon_or_the_picture_reduced`;
`surface.rs`'s `blits_at_a_scale_are_applied_to_the_host_pixels` (stretched sources, a target larger than the part drawn, 1.5×) and `host_blocks_follow_their_cells_at_any_scale`;
`pm_types.rs`'s `bitmaps_keep_host_copies_within_their_bound`; the `pointer` fuzz target checks the larger and mini entries; `samples/pm_hidpi_test` (12 checks;
`gui_pm_hidpi_test_draws_icons_and_bitmaps`) and its goldens at scales 1 and 2 (`gui_pictures_at_scale_two_match_the_golden`:
the icon from its 64-pel entry, the blue mini icon, the bitmap's text as it is and stretched from its host pixels), looked at in host pixels.

## Addendum (2026-12-27): the mouse pointer at the scale, and sources past an edge (round eighty-two)

**Context.** Two things of step 5 were left. The host's pointer kept its 32-pel picture.
On a Wayland display the system enlarges it with the window, so it had the right size and was soft.
Under X11, where a window's points are the display's pixels, and wherever `WARPINE_SCALE` differs from the display's own scale, it was not enlarged at all:
at scale 2, half as large as the pels beside it. And a blit whose source rectangle passes its surface's edge was drawn from enlarged pels.

**Decision.**

- **As large as its pels:** a cursor is made at the window's points a pel (`CursorScale`, `scale::points_per_pel`), the measure SDL takes a cursor's size in. This needs nothing past the safe API.
- **As sharp as its picture:**
  where the display has more pixels than the window points, the cursor's surface also gets the picture in the display's pixels, and SDL shows that one (its Wayland back end picks among a surface's images).
  `SDL_AddSurfaceAlternateImage` is not in the safe `sdl3` crate, and nothing safe does the same.
  It is Warpine's one direct call of SDL, in a module of its own outside the GUI (`src/sdl_images.rs`), behind a safe function; `src/gui` stays free of `unsafe`.
  When the crate wraps it, the module goes.
- **From larger pictures:** the system pointers have 64-pel renders of the same Breeze files beside the 32-pel ones (`assets/pointers/64/`, 90 KB).
  `cursor_pictures` takes the larger one wherever the pels would be enlarged.
  Each pixel is the mean of what it covers, so a pointer without a larger picture keeps sharp pels at a whole scale.
- **When the scale changes** (the window comes to another display), the cursors are made again and the one shown is shown again.
  The GUI loop looks at the window's density each round. The desktop server makes one cursor a round, the last asked for, as a program may ask for any number.
- **A source past its surface's edge:** `Surface::host_source` gives the part on the surface and where it lies in the whole rectangle (`HostSource::left`, `bottom`, `whole`), so what is on the surface comes from its host pixels.

**Left:** a pointer of a program's own (a lazy drag's too) is enlarged from its pels in a desktop served by the desktop server, as its larger entry does not go through the protocol; icons without larger entries; bitmaps past the bound.

**Warpine's own (unverified):** the reduction by means; a source rectangle of more than 2^26 host pixels a side drawn from the pels.

**Tests:**
`pointer.rs`'s `cursors_are_as_large_as_the_pels_beside_them` (X11, Wayland, and scale 1 asked for on a display of 2), `cursors_take_the_larger_picture` and `the_packs_pointers_have_larger_pictures`; `sdl_images.rs`'s `a_surface_keeps_its_other_sizes`; `surface.rs`'s `a_source_past_the_edge_gives_the_part_on_the_surface` and `blits_at_a_scale_are_applied_to_the_host_pixels`.
`pm_hidpi_test` stretches from beyond its bitmap's edge (15 checks, and the goldens at scales 1 and 2); `pm_lazydrag.rs`'s `the_lazy_pointer_is_the_arrow_with_a_case` looks at the larger picture too.
What a real display shows is not tested: SDL's `dummy` driver has no cursors.
