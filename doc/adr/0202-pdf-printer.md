# ADR-0202: The PDF printer

## Status

Accepted (2026-12-16). The queue, job properties, page sizes and raw data: [ADR-0238](0238-the-pdf-printers-queue-and-job-properties.md). Text and lines instead of page pictures (decision 4): [ADR-0239](0239-text-and-lines-in-the-pdf.md).

## Context

OS/2 programs print through PM.
They open a printer device context (`DevOpenDC(OD_QUEUED)` for a queue, `OD_DIRECT` for a port), associate a presentation space with it, draw each page with the GPI, and mark the document with `DevEscape`:
`DEVESC_STARTDOC` names it, `DEVESC_NEWFRAME` ends a page, `DEVESC_ENDDOC` ends the job and gives its number, `DEVESC_ABORTDOC` drops it.
`DevQueryCaps` gives the page's size and resolution, and `DEVESC_QUERYESCSUPPORT` tells which escapes a device has (IBM *Presentation Manager Programming Reference*, `DevEscape`; the codes from Open Watcom's `<pmdev.h>`).
The spooler (`Spl*`, PMSPL) holds the queues and passes the jobs to printer drivers.

Warpine had no printer: `DevOpenDC(OD_QUEUED / OD_DIRECT)` failed with `PMERR_DRIVER_NOT_FOUND`, and `DevEscape` implemented nothing (doc/TODOs.md: "Printing").
IBM's printer drivers are not available, and a driver for each host printer is not Warpine's work. Linux desktops print PDF files and can save them.

## Decision

1. **One printer, which makes PDF files.**
   `DevOpenDC(OD_QUEUED / OD_DIRECT)` opens the PDF printer when the open data names no queue (`pszLogAddress` NULL, or fewer than one field) or names `PDF` (any case).
   Another queue name fails with `PMERR_SPL_QUEUE_NOT_FOUND`.
2. **Its pages are bitmaps.** A printer DC holds a white page bitmap: A4 (210 × 297 mm) at 96 pels an inch, 794 × 1123 pels, true colour.
   Its presentation spaces draw into it as a memory PS does, through the same drawing funnel.
   `DevQueryCaps` on the printer gives that page (`CAPS_WIDTH` / `CAPS_HEIGHT`, 3780 pels a metre, `CAPS_FAMILY` `OD_QUEUED`).
3. **The escapes.**
   - `DEVESC_STARTDOC` starts a job named after its data (at most 255 bytes, in the thread's codepage) and clears the page.
   - `DEVESC_NEWFRAME` adds the page to the job, compressed, and starts a white one.
   - `DEVESC_ENDDOC` adds the last page (unless it is blank after other pages), writes the job and gives its number as a `USHORT` when the program left room for one (`*plOutCount` ≥ 2).
   - `DEVESC_ABORTDOC` drops the job.
   - `DEVESC_QUERYESCSUPPORT` answers `DEV_OK` for these five escapes; other escapes are `DEVESC_NOTIMPLEMENTED`.
   - `DevCloseDC` drops an unfinished job.
4. **Jobs are PDF 1.4 files in `C:\SPOOL`**, OS/2's spool path, named `<DOCUMENT>-<n>.PDF` (the document's name in letters, digits, `-` and `_`, at most 32 characters, else `JOB`; `n` the job's number, counted per process from 1 and passing over the numbers files in the folder already have, so a file is never replaced).
   Each page is one image (DeviceRGB, FlateDecode) filling a page of the picture's size at 96 dpi (`src/loader/print_pdf.rs`).
   The file goes through the drive manager, so a package's process writes it into its own drive view.
5. **Bounds** (Warpine's own):
   1000 pages and 64 MB of compressed pages a job, 256 MB for all of a process's jobs; a page past them makes `DEVESC_NEWFRAME` / `DEVESC_ENDDOC` fail with `DEVESC_ERROR`.
   A spool file is written whole or removed. Printer pages are Warpine's:
   `GpiSetBitmap`, `GpiDeleteBitmap` and `GpiSetBitmapId` refuse them (code review 2026-12-16).
6. **The Text Editor prints** (File > Print): the text's lines down each page inside half-inch margins, a long line broken at the page's width, and a message naming the job.

## Consequences

- Programs that print with `DevOpenDC` and `DevEscape` work, and their output can be opened, printed or saved on the host.
- Text is pels in the PDF file, not text: it cannot be searched or selected, and it is at 96 dpi. Drawing text and vectors into the PDF file is a later step.
- Not built (doc/TODOs.md):
  metafile DCs (`OD_METAFILE`, `GpiPlayMetaFile`, `GpiSaveMetaFile` / `GpiLoadMetaFile`); the PDF printer as a queue of the spooler (`SplEnumQueue`, `SplQmOpen` …, which still report no queues); job properties and other page sizes (`DevPostDeviceModes`, `DRIVDATA`); `DEVESC_RAWDATA`; passing a job to a host printer; the Workplace Shell's Print item; printing the screen.
- Unverified choices (doc/unverified.md): the queue name, A4 at 96 dpi, the spool file's name and number, the blank last page dropped, the bounds, `DEVESC_QUERYESCSUPPORT`'s answers.
- Tests:
  `print_pdf.rs`'s unit tests (the file's structure and cross-reference table, the image data), `pm_bitmap.rs`'s (the queue names), `pm_print_test` (20 checks:
  a document of two pages, the file read back), and `text_editor_built_by_gcc_and_clang_edits_and_saves` (File > Print).
