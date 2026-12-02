# ADR-0147: Breeze icons and pointers

- **Status:** Accepted (supersedes ADR-0141's own-drawn icons and pointers and its third-party licence rule)
- **Date:** 2026-12-03
- **Sources:** [Breeze Icons](https://github.com/KDE/breeze-icons) (commit `af0eb77aee33c6a1b0f9ab18133e8085bc018868`), [Breeze's cursors](https://github.com/KDE/breeze/tree/master/cursors) (commit `5948fd752e312674712b985109cd902d4752d7ee`) and their [SVG cursor format](https://github.com/KDE/breeze/blob/master/cursors/svg-cursor-format.md)

## Context

ADR-0141's first pack drew its icons and pointers for Warpine (`assets/src/icons.py`, `pointers.py`): small, plain shapes. The project's owner chose KDE's Breeze sets instead — a complete, maintained, free icon theme and cursor theme that Linux desktops already use — for the pack's icons and pointers. Both are licensed LGPL-3.0-or-later (`COPYING-ICONS`), outside ADR-0141's CC0 / CC-BY / CC-BY-SA list, but one a GPL-3.0-or-later program can carry.

## Decision

- **The icons and pointers are Breeze's**: the message-box icons from `status/64/dialog-*`, `SPTR_FILE` from `mimetypes/32/text-plain`, `SPTR_MULTFILE` from `actions/22/document-multiple`, `SPTR_FOLDER` from `places/32/folder`, `SPTR_PROGRAM` / `SPTR_APPICON` from `mimetypes/32/application-x-executable`; the pointers from the cursors `default`, `text`, `wait` (its first frame), `size_all`, `size_fdiag`, `size_bdiag`, `size_hor`, `size_ver` and `not-allowed`.
- **Pinned and checked**: `assets/src/breeze.sh` fetches each SVG from its pinned commit (a link in the sources is fetched as its target), checks its SHA-256 (`assets/src/breeze.sha256`), copies it into `assets/src/breeze/` — the preferred form for modification the LGPL asks for — and renders it with Inkscape to the 32 × 32 PNG the manifest embeds (ADR-0141's format and embedding are unchanged). A pointer's hot spot is its `metadata.json`'s, in pels of the SVG canvas, scaled to 32 and rounded down.
- **Licences**: third-party artwork may also be LGPL-3.0-or-later; its text is in `assets/LICENSES/`, next to CC-BY-SA 4.0 for Warpine's own files (the sounds, the help library).
- **Kept from ADR-0141**: no IBM artwork, embedding with `include_bytes!`, the sounds.

## Consequences

- Warpine looks like a current Linux desktop's Breeze theme rather than a hand-drawn set; golden pictures with icons changed once.
- Icons first kept their soft edges only as the icon loader allowed (opaque or transparent pels, ADR-0141); the addendum below draws them with their alpha. Pointers keep their alpha.
- Updating means a new commit pin, new hashes and a run of `breeze.sh`, which needs curl and Inkscape (not the build).
- Warpine's own (unverified): which Breeze icon stands for each `SPTR_*` and which cursor for each system pointer; the wait pointer not animated; rendering at 32 × 32 from the nominal-24 canvas.

## Addendum (2026-12-03): icons with their alpha

Icons are drawn with their alpha: the assets pack keeps each system icon as ARGB (`icon_argb`), and a new surface operation, `DrawOp::BlitAlpha`, blends it source over what is under it. Message boxes, static icons (`SS_ICON`, `SS_SYSICON`), value sets and containers (`paint_icon_handle`, a loaded pointer's own alpha too) draw through it, so Breeze's anti-aliased edges show. Warpine's own (unverified): the blend in sRGB values, without gamma.

