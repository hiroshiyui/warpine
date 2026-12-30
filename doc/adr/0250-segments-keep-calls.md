# 0250. Segments keep what was asked for, not what was drawn

- **Status:** Accepted (2026-12-31)
- **Date:** 2026-12-31

## Context

A segment is a picture a program builds once and draws again. Since ADR-0201 Warpine keeps the finished drawing: the pels' coordinates and colours as they came out.
IBM's *GPI Guide* and *GPI Reference* have it keep the calls, and carry them out each time the segment is drawn. A program sees the difference:

- It zooms, turns or moves a kept picture by a transform, and nothing changes.
- It draws a segment into another window, a printer or a bitmap: the picture keeps the first one's size and colours.
- It calls one segment from another, a wheel four times for a car. There is no such call.
- It moves an object over a picture by *dynamic* segments, which are drawn and taken away by exclusive-or. There are none.

ADR-0245 names the 48 missing calls that round 8 has to build before 1.0. Of these, 21 are about segments, and cannot be built on finished drawing.
All of this changes what `GpiDrawSegment` and `GpiDrawChain` do, two calls that are stable from 1.0 on, so it cannot wait.

## Decision

### 1. A segment is a list of elements

- **An element** is one call as it was made, with what it was given: points in world coordinates, the bytes of a text, an attribute and its value, a matrix. It holds no address of the program's memory.
- **Which calls make elements** is the Reference's own list (*Graphic Elements and Orders*, at each call). The others, `GpiErase`, `GpiBitBlt` or a clip region among them, are carried out at once and not kept, in every drawing mode.
- **Every such call goes one way:** it is read and checked, becomes an element, and then the drawing mode decides: kept, carried out, or both. Drawing a segment later carries out the same elements by the same code, so the two cannot differ.
- **The bits given to `GpiDrawBits`** are copied.
  The Reference forbids a program to change or free them while the segment can still be drawn; here that does no harm.
  A bitmap of `GpiWCBitBlt` is kept by its handle, and is drawn as it is then.
- An element is written in Rust types (`Element`), not in IBM's drawing orders.
  One element is what one call puts into a segment on OS/2 too, so the calls that read and write orders (`GpiGetData`, `GpiQueryElement`:
  *later*) can be built on it.

### 2. Drawing a segment follows the pages

- **Attributes, position and transforms** start at their defaults for a chained segment without `ATTR_FASTCHAIN`, and stay as they are with it.
  A called segment starts with its caller's, and what it kept by `AM_PRESERVE` comes back at its end.
- **Transforms:** instance, segment, model, viewing and default viewing, in this order. The viewing transform is the one in force when the segment was first opened.
- **The chain** has an order of its own (`GpiSetSegmentPriority`). Unchained segments are always kept, and drawn when called or named. A segment 0 is chained and has no name.
- **A segment that is there already** is opened again only in `DM_RETAIN`, and new elements then go to its beginning, before the old ones (its element pointer is 0). Today it is emptied.
- **Dynamic segments** are drawn with `FM_XOR` and `BM_LEAVEALONE`, and `GpiRemoveDynamics` takes them away by drawing them again.
- **The draw controls** (`DCTL_*`) work for all drawing:
  nothing shown with `DCTL_DISPLAY` off, the bounds collected with `DCTL_BOUNDARY`, an erase before with `DCTL_ERASE`.
  `DCTL_CORRELATE` is kept and does nothing until the correlation calls come (ADR-0245: *later*).
- **An error inside a segment** ends the drawing with the call's failure and the error of that element.

### 3. Each kind of primitive has its own colour and mix

`GpiSetAttrs` sets them for lines, texts, markers, areas or images alone, `GpiSetColor` for all. Today there is one colour for all of them, so a program that sets the area's colour changes its lines too.
This is also what `GpiPop` gives back, one attribute at a time, so it has to be there first.

### 4. One thread at a time

A presentation space in use by one thread refuses another's calls with `PMERR_PS_BUSY`, as the pages say. `GpiSetStopDraw` alone comes through: it ends a drawing under way (`PMERR_STOP_DRAW_OCCURRED`).
A segment is drawn without Warpine's locks held between its elements, so a long drawing never holds up the program's other windows.

### 5. Limits

| What | Limit | Past it |
|---|---|---|
| Segments of a presentation space | 16 378 (the Guide's) | `PMERR_SEG_STORE_LIMIT_EXCEEDED` |
| Bytes kept by a presentation space, by all of a process | 64 MB, 256 MB (as today) | `PMERR_SEG_STORE_LIMIT_EXCEEDED`; today silently |
| Segments that call each other, one inside the other | 64 | `PMERR_SEG_CALL_STACK_FULL` |
| A segment that calls itself, also by way of others | none | `PMERR_SEG_CALL_RECURSIVE` |
| Attributes kept by `AM_PRESERVE` | 65 536 | `PMERR_SEG_CALL_STACK_FULL` |

A chain can still draw for long: ten segments that each call the next ten times draw ten thousand million elements. It is the program's own thread that does it, and the program can be ended or stop it meanwhile.

### 6. The other 27 calls, and the errors

- Markers, images, a flood fill, disjoint lines, the visibility tests and the queries of ADR-0245 are built as their pages say. The marker shapes are Warpine's own drawings.
- Every stable call of PMGPI gets its table of errors (ADR-0246), as the calls of the Control Program and PMWIN have. A call used where it may not be (the Reference's *GPI Function Context*) answers that error.
- A call that cannot be brought to its page in this round is marked provisional, with the reason.

## Considered

- **IBM's drawing orders as the kept form.** Segments, metafiles and `GpiGetData` would share one form.
  But every element would be written and read again at each drawing, with the orders' limits (255 bytes of text each, coordinates of 16 or 32 bits), and a reader of bytes from outside would be needed now.
  It can be put on top of the elements later.
- **Keeping the calls' numbers and parameters.** Less to write, but the parameters are addresses, and their memory has changed by the time of the drawing.
- **Keeping the finished drawing, and transforming that.** Line widths, patterns, texts and curves come out wrong, and attributes cannot change.

## Consequences

- **Programs see other results** (named in the changelog):
  - a kept segment is drawn with the transforms and defaults of the moment;
  - `GpiOpenSegment` no longer empties a segment: `GpiDeleteSegment` before it does, or a new number;
  - unchained segments are kept in `DM_DRAW` too;
  - `GpiSetAttrs` no longer changes the colours of other primitives;
  - what does not fit is an error.
- ADR-0201's decisions 1, 2, 3 and 5 are superseded. Its micro presentation spaces and `GpiResetPS` stay.
- The drawing calls are split into a part that reads and one that draws. This is the largest change to `pm_gpi.rs`, `pm_area.rs` and `pm_text.rs` since they were written; the golden pictures and `pm_shapes_test` guard it.
- Metafiles stay recorded pictures (ADR-0212). Elements would make its step 5 possible; that is not decided here.

By the twelve factors (https://12factor.net/): a drawing can be stopped at once and leaves nothing half done (factor IX); the screen, a bitmap and the printer draw a segment by the same code (factor X).

**Warpine's choices (unverified):** the depth of 64 and the limit of preserved attributes; the copied bits; that a segment's error ends the whole drawing; the marker shapes.

**Sources:** IBM's *GPI Guide* and *GPI Reference* as HTML in komh/komh.github.io:
[Creating and Drawing Retained Graphics](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/gpi3/1088_L1_CreatingandDrawingRe.html),
[GPI Function Context](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/gpi2/3032_L2_GPIFunctionContext.html),
[GpiOpenSegment](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/gpi2/880_L2_GpiOpenSegment.html) and the other calls' pages.

## Addendum 2026-12-31: as built (round 8)

All six decisions are built: the 48 calls of ADR-0245, and an error table for each stable call of PMGPI. The sample `pm_drawing_test` reads back what they draw, `pm_errors` provokes the errors.

**Made exact:**

- **Transforms** (decision 2 names an order, the pages an accumulation). The model transform of a segment drawn from the chain starts as its segment transform; with `ATTR_FASTCHAIN` the drawing call's comes before it.
  A called segment has the caller's, the instance transform combined with it by the call's option, then its own segment transform. The caller's comes back afterwards.
- **Which segments are kept** is decided when one is opened: chained ones by the drawing mode, unchained ones always. In `DM_DRAW` a chained segment is not kept.
- **An open area or path** is given up with a warning where a segment opens or closes. Met in a drawing, it is an error.
- **Attributes at their default.** The `*_DEFAULT` value given to a single call selects the default, and the query tells that value; in a bundle it is an error, and the default mask selects.
- **`GpiResetPS`** follows its page: `GRES_ATTRS` restores the defaults, the other two also reset those and destroy the clip region.
- **Where a call may be made** (*GPI Function Context*) is checked in one place, `pm_gpi_rules.rs`. Where that table and a call's own page disagree, the page wins.
- **A metafile whose bits were set in part** plays nothing (`PMERR_INV_METAFILE`). ADR-0212 kept the old picture until then.

- **A drawing has its space to itself** (decision 4): it claims the space under one lock, then waits for the calls of other threads that are already in it. Those that come later fail with `PMERR_PS_BUSY`.
- **Dynamic segments:** pictures are drawn in exclusive-OR too, whatever their raster operation says; else they could not be taken away.

**Decided besides, for every call and not only GPI's:**

- **Nothing is at address 0.** `guest_mem::protected` counts the first page as Warpine's: a null pointer, or a field of a structure at one, has no memory at it. GPI's calls took it for memory at address 0.
- **A WE call of PMGPI that is refused at the boundary** answers its own failure value (−1, −255 or 0), no longer always 0.

**Left out:** tags, correlation and element editing (ADR-0245: *later*); outline text in paths. `DevEscape`, `DevQueryHardcopyCaps` and `DevPostDeviceModes` get their tables with printing (round 8b).

**Warpine's choices (unverified)** are in `doc/unverified.md`, *GPI segments* and the two entries after it.
