# ADR-0161: The desktop server composites on the GPU, one texture per pixmap

- **Status:** Accepted (implemented 2026-12-05; addendum below)
- **Date:** 2026-12-04
- **Amends:** ADR-0052 (how the desktop server composites; its 2026-12-04 addendum, decision 2)
- **Sources:**
  `src/gui/sdl_renderer/compositor.rs` (`PixmapCompositor`, `LayeredCompositor`, `upload`, `upload_span`, `MAX_LAYER_DIM`); `src/desktop/pixmap.rs` (`SharedPixmap`); `src/gui/desktop_server.rs` (`MAX_CLIENT_PIXMAPS`, `MAX_CLIENT_PIXMAP_BYTES`); `doc/TODOs.md` (Rendering:
  "GPU composition"); `ci/measure_smoothness.sh`

## Context

Each program draws a frame's finished picture into a pixmap, a sealed memfd shared with the desktop server, and reports the rectangles it changed (ADR-0052). The server's `PixmapCompositor`:
1. copies the changed rows from every pixmap into one desktop-sized buffer on the CPU;
2. uploads the buffer's changed rectangles to one streaming texture;
3. presents it, with vsync on a real display (ADR-0052 addendum).

So every window move copies the window's old and new places pel by pel: on 2026-12-04 a scripted drag redrew 40% of the desktop each frame, and a resize 26%. The cost grows with the screen's area, and ADR-0159 (HiDPI) would multiply it.

An in-process desktop (`WARPINE_DESKTOP=local`) already composites on the GPU:
`LayeredCompositor` keeps one texture per frame and draws the desktop as textured quads, so a move costs no pixel work (measured 2026-11-16:
0.25 ms per composite against 1.56 ms in software). The desktop server, the default, has no such path.

## Decision

1. **One texture per pixmap.** On a real display the desktop server keeps a texture for each pixmap a client shows.
   A client's reported changes are copied from the pixmap into its texture, only those rectangles, through the bounds-checked `upload` (`upload_span`).
   A texture side is capped at `MAX_LAYER_DIM`, as pixmaps are at `MAX_PIXMAP_DIM`.
2. **Composing draws quads.** Each shown item's painted parts become textured quads, drawn back to front over the desktop background colour.
   Moving, raising or lowering a window changes only where its quads go. A frame is presented only when something on screen changed, as now.
3. **Textures are a cache of the pixmaps.** The server keeps every pixmap mapped, so any texture can be rebuilt from it at any time:
   - **after a GPU reset** (render target or device reset), every texture is rebuilt;
   - **under a memory budget:** the textures together may hold at most `max(4 × the desktop's area in pels, 256 MB)`.
     Over it, the textures drawn least recently are dropped and rebuilt when next shown.
     A client that creates many large pixmaps (up to 1024 and 4 GB each, `MAX_CLIENT_PIXMAPS` / `MAX_CLIENT_PIXMAP_BYTES`) therefore cannot exhaust GPU memory;
   - **for the GUI script's `dump`**, the drawn frame is read back with `SDL_RenderReadPixels`, as the in-process path does.
4. **Shared code.** The texture handling (bounded uploads, rebuilds, the budget, drawing quads) is one part used by both the desktop server and the in-process `LayeredCompositor`, not two copies.
5. **The headless path stays on the CPU.**
   On SDL's `dummy` and `offscreen` drivers the server keeps today's CPU compositor, whose output the golden pictures check.
   `WARPINE_COMPOSITOR=software|layered` chooses for the server as it does in-process; if no accelerated renderer can be made, the server falls back to the CPU compositor.
   The golden and drag / resize checks also run against the server's GPU path on SDL's software renderer, like the `gui_layered_compositor_*` tests.
6. **Writes during an upload.** A client may write its pixmap while the server uploads from it. Today such a half-written picture shows for one composite.
   With textures it would stay until that area is uploaded again; since a client reports each change after making it, the report that follows the write brings the upload that corrects it, so it still shows for at most one frame.
7. **Confinement unchanged.**
   The server already creates an accelerated renderer for vsync, so its Landlock policy (ADR-0111) and seccomp role (`DesktopServer`, ADR-0124) already admit the GPU driver; `ci/check_desktop.sh` confirms it on a real desktop.

## Consequences

- A window move or a stacking change costs the server no pixel copying, only drawing quads; a program's drawing costs uploads of its changed rectangles only.
- ADR-0159's display scale can be applied when the quads are drawn, instead of by scaling a desktop-sized buffer on the CPU.
- GPU memory use is bounded by the budget, at the cost of re-uploading a dropped texture when its window is shown again.
- The server's CPU path stays, for the headless drivers and as the fallback, so two server paths are tested.
- Measure before and after with `ci/measure_smoothness.sh` (release build): composite time and the share of the desktop redrawn.
- **Unverified (Warpine's choices):** the budget (`max(4 × desktop area, 256 MB)`) and dropping the least recently drawn textures first; the reasoning that a half-written picture still shows for at most one frame.

## Addendum (2026-12-05): as implemented

- **Where.** `PixmapCompositor` (`gui/sdl_renderer/compositor.rs`) is the server's choice of two paths:
  `TextureCompositor`, the GPU path, and `CpuPixmapCompositor`, the CPU path as before. `CompositorKind::choose` picks one as it does in-process:
  textures on a real display or with `WARPINE_COMPOSITOR=layered`, the CPU on the headless drivers or with `software`.
  When no renderer can be made, the CPU path is used.
- **Textures.** One streaming texture per pixmap, keyed by the client's slot and the pixmap's id.
  A client's `Update` damage marks areas of the textures it holds stale: up to 64 per pixmap, beyond which the whole pixmap goes up again.
  A stale texture uploads its areas from the pixmap (`read_row`, then the bounds-checked `upload`) when it is next drawn.
  A new pixmap under an id, a dropped pixmap or a departed client forgets its textures.
- **Composing.** Every composite clears to the desktop colour and draws each shown item's painted parts as quads, back to front, then presents.
  A `full` composite (start, the host window exposed or resized) drops every texture, which is rebuilt from its pixmap.
- **The budget.** `max(4 × the desktop's pels × 4 bytes, 256 MB)`. After each composite, textures not drawn in it go, least recently drawn first, until the rest fit.
- **Shared code.**
  `xrgb_texture`, `upload` / `upload_span`, `frect` and the read-back for `dump` (`read_back`) serve both this and the in-process `LayeredCompositor`.
  The budget and eviction are the server's alone, since `LayeredCompositor` keeps textures only for frames it shows.
- **Tests.** `textures_over_the_budget_go_least_recently_drawn_first` and `changed_areas_accumulate_then_become_the_whole_pixmap` are unit tests.
  Seven integration tests run with `WARPINE_COMPOSITOR=layered` through the server (`gui_server_textures_*`):
  five golden pictures (fonts, a pull-down, typing, scroll bars with the text cursor, a dialog), a move and a resize.
  On the dummy driver they use SDL's software renderer, and match the CPU path's golden pictures pel for pel.
- **Measured** (2026-12-05, `ci/measure_smoothness.sh` on the developer's Wayland desktop at 59.96 Hz, debug build at 9402114, SDL renderer `opengl`, scale 1).
  The "before" column is ADR-0052's 2026-12-04 figures, from the CPU path with vsync:

  | Scenario | Before p50 / p99 / max | After p50 / p99 / max | Composite avg | Refreshes missed |
  |---|---|---|---|---|
  | drag | 16.68 / 17.95 / 19.2 ms | 16.66 / 17.65 / 18.17 ms | 0.21 ms | 0 |
  | resize | 16.68 / 18.4 / 18.7 ms | 16.56 / 19.30 / 21.43 ms | 1.33 ms | 0 |
  | wheel scroll | about 25-ms frames | 16.28 / 25.5 / 48.6 ms (p95 23.9) | 1.00 ms | 7 in 5 s |
  | typing, input to present (p50 / p95) | 1.4 / 1.7 ms | 1.19 / 1.41 ms | 0.42 ms | 0 |

  - Drag and resize keep every refresh.
  - The share of the desktop the statistics report as redrawn (drag 40%, resize 26%) is now damaged area only; no pixels are copied on the CPU for it.
  - The wheel scroll's gain comes mostly from the faster glyph-cache hash (5180406). Its missed refreshes are the program's slow frames.
  - Input-to-present maxima of 227–490 ms are single outliers, most likely each scenario's first event while the program starts; the 95th percentiles stay at 16–18 ms.
  - Not measured yet: other GPU drivers and X11.
