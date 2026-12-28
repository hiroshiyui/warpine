# ADR-0177: The icon library's icons rendered on demand from their SVG sources at display scales

- **Status:** Accepted, implemented 2026-12-09
- **Date:** 2026-12-09
- **Supersedes:** ADR-0164's addendum of 2026-12-09 (the 64-pel pack, `breeze-64.pack`)
- **Amends:** ADR-0164 (the icon library), ADR-0159 (HiDPI step 5)
- **Sources:**
  - KDE's Breeze Icons (LGPL-3.0-or-later), the pinned archive `assets/src/breeze-icons.tar.gz` (ADR-0147, ADR-0164).
  - [`resvg`](https://github.com/linebender/resvg) 0.51 (Apache-2.0 OR MIT) and its [`usvg`](https://crates.io/crates/usvg) parser and [`tiny-skia`](https://crates.io/crates/tiny-skia) rasteriser (BSD-3-Clause).

## Context

The icon library (ADR-0164) holds every Breeze icon as PNGs at 16 and 32 pels, rendered by Inkscape when the pack is built.
HiDPI step 5 (ADR-0159) needs larger pictures.
The 64-pel pack added the same morning (`breeze-64.pack`, 5.3 MB) serves 1.5× and 2×, but each new scale or size would need another pack:
a 16-pel icon at 4× (64 host pixels) or a 32-pel one at 4× (128) is enlarged from 64 again. Breeze's icons are vector drawings:
their 4,792 distinct SVG sources take 4.4 MB deflated one by one, less than the 64-pel pack alone.

## Decision

- **A pack of the sources**, `assets/icons/breeze-svg.pack` (`breeze_library.py … --svg`):
  for each name of the library, the sizes Breeze draws it at with the source of each, and whether its category is one of the colour categories; each source deflated.
  It replaces `breeze-64.pack`.
- **Rendered on demand:**
  `icon_library::render(name, px)` picks the source as the pack builder picks it for a PNG (the smallest Breeze size at or above `px`, at least 32 for a small colour icon, else the largest), inflates it (at most 1 MB) and renders it at `px` × `px` with `resvg`, without its text, font or raster-image features (Breeze's icons have none; no file is read).
- **A cache per process:** renders are kept by name and size, at most 256 of them, all dropped when it is full (`render` is called for icons being loaded, not for every drawing).
- **Where:**
  a pointer the library makes (`WrpLoadIcon`, a package's library icon) carries a render at its size times the session's scale (`scale::active_dp`) as `PointerImage::hi`, drawn in its place at the scale (ADR-0159 step 5); at 1× it carries none.
  The 16- and 32-pel PNGs stay the icons themselves, so everything drawn at 1× is as before.
- **Sizes:** `render` takes 1 to 512 pels.

## Consequences

- Any scale and any size: 1.25×, 3×, 4× need no new pack; the render matches the cell size, so it is reduced, if at all, by less than a pel.
- 0.9 MB less in the binary than the 64-pel pack; `resvg`, `usvg`, `tiny-skia` and their dependencies come in (`deny.toml` allows their licences).
- A render costs about a millisecond the first time; loading an icon at a scale is slower than reading a PNG.
- `resvg`'s output differs from Inkscape's in anti-aliasing detail; the 1× icons stay Inkscape's, so no golden at 1× changes.
- The SVG parser reads only Warpine's own embedded sources. Should it ever read a program's or a package's SVG, it needs a fuzz target (ADR-0112) first.

**Warpine's own (unverified):** the cache's size and its dropping all at once; the 1 MB and 512-pel limits; renders at `round(size × dp)`.

**Tests:** `icon_library.rs`'s `icons_render_on_demand_at_any_size` (every name has sources, renders at 24, 48, 64 and 128, covering what the PNGs do, the cache); `gui_icon_library_at_scale_two_matches_the_golden`, looked at in host pixels.
