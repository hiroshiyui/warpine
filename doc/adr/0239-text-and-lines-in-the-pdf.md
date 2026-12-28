# ADR-0239: Text and lines in the printed PDF

## Status

Accepted (2026-12-27). Completes [ADR-0202](0202-pdf-printer.md)'s decision 2 and changes its decision 4: a page is no longer one picture.

## Context

The PDF printer wrote each page as one picture at 96 dots an inch. Its text could not be searched, selected or read aloud, looked coarse on paper, and a page of text took a hundred kilobytes.

Everything a program draws passes through one funnel, `Surface::draw`, as an operation that says what is drawn:
a text in a font, a line, a figure with its fill. PDF has the same things. It has no equal for others:
the GPI's mixes (XOR and the rest), patterns aligned to pels, blits with raster operations, and pels a program reads back from the page and writes again.

## Decision

1. **A printer page records what is drawn on it, beside the pels.** The page stays a bitmap: what programs read back, and what the mixes work on, does not change.
   Its surface also keeps a list of items (`src/gui/page_record.rs`), and the PDF page is written from that list.
2. **What PDF can say becomes that:**
   text, lines, boxes, filled and outlined figures, drawn over what is there (`FM_OVERPAINT`) in one colour, clipped by a path when the program clips.
   Arcs use their exact points.
   A dash of a line type has its length along the line, whatever its slope, and each figure begins the pattern anew; on the screen a pel of the pattern is a pel of the longer way, and it runs on from figure to figure.
3. **Everything else becomes a picture of the pels it changed**, taken from the bitmap as they are after it.
   PDF paints in order, so such a piece looks as the pels do, whatever the operation was. Pieces side by side become one. Single pels (`GpiSetPel`) are pieces too:
   many of them are most often a picture.
4. **A page has a bound of 8 MB of items** (Warpine's own). What is drawn after it is reached becomes one picture; what was recorded before stays.
   The same happens once the page's pictures have been compressed from 32 pages' worth of pels.
   A page the job has no room for (64 MB a job, 256 MB a process) is kept as one picture of all of it, without its text.
   A process has at most 32 printer device contexts open.
5. **Fonts are written as Type 3 fonts:** the outlines of the characters used, with their Unicode values (`ToUnicode`), so that a reader finds and copies the text.
   This works alike for every face Warpine draws with: the embedded TrueType ones, the host's of either outline format, and the bitmap characters of GNU Unifont.
   Embedding the font files would need a subsetter for each format. Type 3 text has no hinting: that matters on a coarse screen only.
6. **Positions are the program's**, in pels of 1/96 inch, as `DevQueryCaps` reports. Each character stands where the screen's drawing puts it, so lines break and columns align as the program measured them.
7. **A document holds at most 65 536 different characters**; a character counts once in each face. Ending one with more fails with `DEVESC_ERROR`, and the job is lost.

Of the twelve factors, this follows *dev/prod parity*: the printed page and the one on the screen come from the same drawing operations, not from a second drawing path.

## Consequences

- Printed text can be searched, copied and read aloud, and is sharp at any size. A page of text takes a few kilobytes.
- The file of a page with many small raster operations can be larger than one picture of it, up to the bound.
- **Text that something is drawn over is still in the file**, as with other PDF printers: a black box over a name hides it from the eye, not from a search.
  Only painting the whole page removes what was there. Text wholly outside the page or the clip is left out; text the clip cuts is there in full.
- A metafile or a bitmap drawn on a page is a picture still: a metafile holds pels (ADR-0212). Recording drawing orders in metafiles may use the same list later.
- Unverified: nothing of OS/2 is claimed here; the bounds are Warpine's.
- Tests:
  `print_pdf.rs` and `page_record.rs` read a page back (text, places, colours, and the picture of an XOR) with a small reader of their own, `tests/integration/pdf_reader.rs`, which the integration tests use too:
  the text of `pm_print_test`'s pages and of the Text Editor's print is read from the file.
