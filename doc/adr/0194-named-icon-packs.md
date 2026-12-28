# ADR-0194: Tango and Oxygen as named icon packs

- **Status:** Accepted (implemented 2026-12-12)
- **Date:** 2026-12-12
- **Deciders:** the maintainer, with Claude.
- **Extends:** ADR-0164 (the icon library), ADR-0147 (Breeze icons, the licence rule)
- **Sources:**
  - the [Tango Icon Theme](https://git.golem.linux.it/matteobin/tango-icon-theme), tag 0.9.0 (commit `3e4490bc2d50c589157e67e8f4ebca77887d8f40`): CC0-1.0, its three PDF icons LGPL-2.1;
  - KDE's [Oxygen Icons](https://github.com/KDE/oxygen-icons), tag v6.33.0 (commit `830b5ae5619e2a989a230944774030e72d2032f3`): LGPL-3.0-or-later;
  - the [freedesktop Icon Theme](https://specifications.freedesktop.org/icon-theme-spec/latest/) and [Icon Naming](https://specifications.freedesktop.org/icon-naming-spec/latest/) specifications, which give both themes Breeze's names;
  - own design for the packs and the prefix.

## Context

Warpine's icon library is KDE's Breeze Icons (ADR-0164), and Breeze is Warpine's look (ADR-0157: one look, no themes).
The maintainer asked, on 2026-12-12, for the Tango Icon Theme as a second set of icons, and after comparing Breeze, Tango, Oxygen, Papirus and Adwaita side by side, for Oxygen too.

The maintainer chose, from options laid out with their trade-offs:
- **named packs, not themes**: both embedded beside Breeze, asked for by a prefix; Breeze stays the default, and nothing switches the look;
- **after soundness round three**, which is done (v0.0.37).

Both themes are freedesktop icon themes: the same names as Breeze (`folder`, `user-trash`, `text-x-generic` …) in category folders per size.
They are drawn as PNGs at fixed sizes, by hand per size. Tango also ships SVGs, Oxygen a few; neither covers every name with one.

## Decision

1. **Two packs in the library's format.** `assets/icons/tango.pack` and `assets/icons/oxygen.pack` are `WRPICON1` packs (ADR-0164's format), each holding its theme's own 16- and 32-pel PNGs:
   - Tango: 223 names, 0.5 MB;
   - Oxygen: 1,593 names, 2.9 MB.
   `src/gui/icon_library.rs` embeds them beside Breeze's.
2. **Which image.**
   - The theme's drawing at each size is taken as it is, not rendered or scaled.
   - Alias links are followed, also into another category.
   - A name in two categories is the first category's, in Breeze's order (places, mimetypes, devices, apps, status, actions, …).
   - Only names drawn at both sizes are kept, each image exactly its size, read from the PNG's header.
     Animation strips (`process-working`) and pictures filed under the wrong size are left out, as the reader refuses an image of another size.
3. **The prefix.** A name `tango:NAME` or `oxygen:NAME` is looked up in that pack; any other prefix finds nothing; a name without one is Breeze's, as before.
   The prefix is the same for `WrpLoadIcon` (WARPINE.11), a package manifest's library icon and Warpine's own code.
   `WrpLoadIcon("tango:folder", 32)` gives Tango's folder.
4. **No sources at display scales.** The named packs have no SVG pack (ADR-0177). At a display scale their icons are scaled from the PNG; `render` gives nothing for a prefixed name.
5. **Sources, pinning and reproducibility.**
   - `assets/src/icon_packs.sh` fetches each pinned archive and checks its SHA-256 (Oxygen's is 463 MB).
   - `assets/src/icon_packs.py subset` cuts each archive to its 16- and 32-pel PNGs (links kept as links) and licence files, with fixed times, owners and modes and a gzip header of time 0.
   - The cuts are kept in the repository as the packs' source, `assets/src/tango-icons-16-32.tar.gz` (0.5 MB) and `assets/src/oxygen-icons-16-32.tar.gz` (2.8 MB). They are checked by SHA-256 too, as the cut is reproducible.
   - `icon_packs.py pack` writes the packs; the same input gives the same bytes.
6. **Licences.**
   - Tango's CC0-1.0 puts no condition on the binary.
   - Its LGPL-2.1 PDF icons may be carried under the GPL (LGPL-2.1 section 3).
   - Oxygen's LGPL-3.0-or-later is Breeze's licence (ADR-0147). Its preferred form for these sizes is the PNGs, which its project draws and keeps as source files; they are in the repository.
   - Each subset keeps its theme's licence files. The README's Sources names both projects, their authors and licences.

## Consequences

- Warpine's applications and the Workplace Shell can show Tango's or Oxygen's icons by name, without changing Warpine's look.
- The binary grows by 3.4 MB (the two packs); the repository by 3.3 MB (the subsets) and 3.4 MB (the packs).
- Fewer names than Breeze: a program asking `tango:` for a name Tango lacks gets nothing and must fall back itself.
- At display scales above 1 the named packs' icons are scaled pixel images, softer than Breeze's renders.
- Unverified (Warpine's own choices): the prefix and its separator; the category order shared with Breeze; leaving out names not drawn at both sizes.
- **Tests:** `named_packs_are_found_by_their_prefix` (`icon_library.rs`:
  each pack sorted, every image its size, four names by prefix, unknown packs refused, no renders); `pm_icon_library_test` (8 checks:
  both prefixes at 32 and 16 pels, an unknown prefix failing) with a Tango row and an Oxygen row in its golden pictures.
