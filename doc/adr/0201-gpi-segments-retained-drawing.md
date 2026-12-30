# ADR-0201: GPI segments as kept drawing operations

## Status

Accepted (2026-12-16); decisions 1, 2, 3 and 5 are superseded by ADR-0250 (2026-12-31)

## Context

The GPI's retained drawing keeps a picture in a presentation space's segments so that it can be drawn again:
`GpiSetDrawingMode` (`DM_DRAW`, `DM_RETAIN`, `DM_DRAWANDRETAIN`), `GpiOpenSegment` / `GpiCloseSegment`, `GpiDrawSegment`, `GpiDrawChain`, `GpiDeleteSegment(s)` and `GpiQuerySegmentNames` (the IBM *GPI Guide*'s "Segments", the PM Reference; prototypes and `DM_*` values from `<pmgpi.h>`).
PM keeps the graphics orders a segment's primitives make and draws them again with the transforms and attributes in force then; segments also have attributes (chained, fast-chain, dynamic …), tags, correlation (`GpiCorrelate*`), editing (`GpiSetEditMode`, element pointers, labels) and segment transforms.
Warpine had none of it (doc/TODOs.md: "Segments").

Every GPI primitive draws through one funnel, `Loader::draw_ps`, as a device-level `DrawOp` (points already in device pels, clip applied when drawn).

## Decision

1. **Step one keeps drawing operations, not orders.**
   While a segment is open in a normal presentation space, `draw_ps` keeps each `DrawOp` in it when the drawing mode retains (`DM_RETAIN`:
   kept, not drawn; `DM_DRAWANDRETAIN`: kept and drawn; `DM_DRAW`: drawn only). Primitives outside a segment are drawn in every mode.
   `src/loader/pm_segment.rs` holds `Segments` in the `PresentationSpace`.
2. **Drawing a segment replays its operations** into the PS's current target, clipped as the PS is now (`GpiDrawSegment`; `GpiDrawChain` replays every segment in chain order, the order they were first opened).
   A change of transform or attributes after a segment was kept does not change it.
3. **Names and the chain.**
   Names are positive; opening an existing segment empties it and keeps its place in the chain; the open segment cannot be deleted (`PMERR_CALLED_SEG_IS_CURRENT`), nor a segment drawn while one is open (`PMERR_INV_IN_SEG`); a second open is `PMERR_ALREADY_IN_SEG`, closing none `PMERR_NOT_IN_SEG`, a missing one `PMERR_SEG_NOT_FOUND`.
4. **Micro PSs refuse segments** (`PMERR_INV_MICROPS_FUNCTION`): `GPIT_MICRO` ones and the cached PSs of `WinGetPS` / `WinBeginPaint`, which the GPI Guide calls micro-PSs.
5. **Bounds** (Warpine's own): 65 536 kept operations, 64 MB of them (a kept blit holds its source's pels; code review 2026-12-16) and 4096 segments a PS; past the first two, segments keep no more, silently.
6. `GpiResetPS(GRES_ATTRS)` keeps the segments and the drawing mode; `GRES_SEGMENTS` and `GRES_ALL` delete them.

## Consequences

- Programs that build a picture once in a segment and draw it on each `WM_PAINT` work, and so do programs that only set the drawing mode.
- Not built (doc/TODOs.md):
  segment attributes and their chain flags, tags and correlation, element editing, segment transforms (`GpiSetSegmentTransformMatrix`), `GpiCallSegmentMatrix`, the segment calls' metafile forms, and drawing kept segments with the current transforms, which needs orders rather than operations.
- Unverified choices (doc/unverified.md): operations kept rather than orders, primitives outside segments drawn in every mode, a reopened segment emptied in place, no drawing while a segment is open, the bounds.
- Tests: `pm_segment.rs`'s unit tests (modes, the chain, deletion, the bound); `pm_shapes_test` (52 checks): `DM_RETAIN` keeps without drawing, `GpiDrawSegment` draws, deletion, a cached PS refusing.

## Addendum 2026-12-17: after the full review

- **Text is kept too.** The text calls drew beside the funnel, so a string under `DM_RETAIN` was drawn and not kept. They go through it now.
  A kept operation carries the rectangle of a `CHS_CLIP` string, which narrows the presentation space's clip when the segment is drawn.
- **`GpiSavePS` does not save the segments.** Each level copied up to 64 MB of them. A saved level holds none, and `GpiRestorePS` keeps the space's segments and drawing mode as they are.
- **A bound for the process:** 256 MB of kept operations over all its presentation spaces, beside the 64 MB of each. Past it nothing more is kept, silently, as past the others.

**Warpine's choices (unverified):** that saving leaves the segments and the drawing mode out, and the bound.
