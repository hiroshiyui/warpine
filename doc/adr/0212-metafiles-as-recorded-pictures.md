# ADR-0212: Metafiles, first as recorded pictures

- **Status:** Accepted (2026-12-18, with the plan for its steps 1 to 4)
- **Date:** 2026-12-18
- **Relates to:** ADR-0202 (the PDF printer: page pictures), ADR-0004 addendum (spec-equivalent implementations), ADR-0105 (Warpine's own message-file format), ADR-0112 (fuzzing parsers)

## Context

`DevOpenDC(OD_METAFILE)` fails with `PMERR_INV_DC_TYPE`, and none of the metafile calls exist (`GpiPlayMetaFile` 411, `GpiSaveMetaFile` 500, `GpiLoadMetaFile` 401, `GpiDeleteMetaFile` 375, `GpiCopyMetaFile` 365, `GpiQueryMetaFileLength` 466, `GpiQueryMetaFileBits` 465, `GpiSetMetaFileBits` 536; ordinals from Open Watcom's import library).
Programs use them to keep a drawing, put it on the clipboard (`CF_METAFILE`) and print it; the Workplace Shell's `wpPrintMetaFile` waits on them too.

The *PM Reference* gives the calls' behaviour:
[`DevCloseDC`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/022_L2H_DevCloseDCReturnValu.html) on a metafile device context returns the metafile's handle,
and [its restrictions](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm5/499_L3_MetafileRestrictions.html) say what a program may do while recording.
It also describes IBM's stored form, the [metafile data format](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm5/500_L3_MetafileDataFormat.html):
MO:DCA structured fields holding GOCA drawing orders.
Reading and writing that needs every GPI call translated to and from orders, and Warpine's GPI rasterises straight onto surfaces:
there is no list of drawing commands to record.

## Decision (proposed)

1. **A metafile is, first, a recorded picture.**
   A metafile device context is a surface of the page's size, as the PDF printer's page is (ADR-0202); a presentation space associated with it draws there as on any other.
   `DevCloseDC` ends the recording and returns an `HMF` holding the picture and its size in pels and in the units the presentation space had.
2. **Playing** (`GpiPlayMetaFile`) draws the picture into the target presentation space, scaled to its page.
   Of the options, `PMF_SEGBASE`, `PMF_LOADTYPE`, `PMF_RESOLVE`, `PMF_LCIDS` and `PMF_COLORTABLES` / `PMF_COLORREALIZABLE` are taken and ignored, as a picture holds no segments, fonts or colour tables to resolve; `PMF_RESET` and `PMF_SUPPRESS` are honoured.
   The description is the one the device context was opened with.
3. **Handles.** `GpiCopyMetaFile`, `GpiDeleteMetaFile`; a handle belongs to its process, and is freed with it. `GpiSaveMetaFile` writes the file and, as the Reference says, deletes the handle.
4. **The stored form is Warpine's own** (`GpiSaveMetaFile` / `GpiLoadMetaFile`, `GpiQueryMetaFileBits` / `GpiSetMetaFileBits`):
   a header (a signature that is no MO:DCA structured field's start, a version, the size in pels and in page units, the description's length) and the picture, deflated.
   IBM's `.MET` files are not read, and a program that parses the bits itself will not find orders there. Same stance as message files (ADR-0105).
   The reader is bounded and fuzzed (`metafile`).
5. **Later, drawing orders.** A resolution-independent metafile needs the GPI to record its calls. That is a second step, with its own addendum:
   a command list beside the surface, kept in the same file under a later version, so pictures saved by step one stay readable.
   Whether that list is GOCA (and `.MET` files become readable) is decided there.

Unverified: everything a program can see that the Reference does not fix, above all the stored bits and the ignored options.

## Steps

1. Headers and ordinals; the device context, `DevCloseDC`'s handle, copy and delete.
2. `GpiPlayMetaFile`, with a golden picture of a played metafile.
3. Save, load, the bits calls; the reader's fuzz target.
4. `CF_METAFILE` on the clipboard within a session; `wpPrintMetaFile`.
5. Drawing orders (decision 5).

## Consequences

- Programs that record, play, save and load their own metafiles work, at the recording's resolution: a metafile played larger is a scaled picture.
- Files are not interchangeable with OS/2's, in either direction, until step 5 decides otherwise.
- The recording costs a page's surface in memory per open metafile device context.

## Addendum (2026-12-18): step 1 built

Accepted with the plan of 2026-12-18 (steps 1 to 4; step 5, drawing orders, stays open). Step 1 is in `src/loader/pm_metafile.rs`:

- **The device context.** `DevOpenDC(OD_METAFILE)` and `OD_METAFILE_NOQUERY` open alike:
  a white page of the PDF printer's size (794 × 1123 pels, A4 at 96 dots an inch), `DeviceContext::Metafile`, on which an associated presentation space draws as on a printer's page.
  The description is the `DEVOPENSTRUC`'s fifth field, `pszComment`, when the count reaches it, at most 253 characters.
- **`DevCloseDC`** gives the metafile's handle (from `0x4D460001`, apart from `DEV_OK` and `DEV_ERROR`).
- **The picture is one of the process's bitmaps**, so it counts against the process's bitmap pels, and a program can neither select, delete nor tag it (`WindowManager::is_own_page`).
  A process holds at most 64 metafiles, open recordings among them (`PMERR_TOO_MANY_METAFILES_IN_USE`).
- **`GpiCopyMetaFile`, `GpiDeleteMetaFile`**; a handle that is none is `PMERR_INV_HMF`.
- The six other calls are declared, with their ordinals, and fail until steps 2 and 3.

Unverified (all Warpine's own): the page's size, the handles' values, the bound of 64, the field taken as the description, and that the page starts white.

Tested by `a_metafile_device_context_records_a_picture` and `samples/pm_metafile_test` (Open Watcom, GCC, clang).

## Addendum (2026-12-19): step 2 built, and what "scaled to its page" became

`GpiPlayMetaFile` (`pm_metafile.rs`, `pm_bitmap::play_picture`) draws the picture through the target presentation space's transforms:
the page is a rectangle of world coordinates from the origin, as wide and high as the page in pels.
With the default transforms a picture recorded in pels therefore plays pel for pel, at the place it was drawn, which is what a program that records and plays in `PU_PELS` sees from recorded orders too; a model or default viewing transform scales and moves it (the picture is resampled to the nearest pel, and a rotation gives its upright bounding box, as `GpiWCBitBlt`'s).
Decision 2 said "scaled to its page":
scaling the A4 page into every target would have shrunk a drawing made for a window, so the target's transforms decide instead.

- **The page is not drawn.** Pels of the page's white are left out, so a picture plays over what the target shows.
  A recording cannot tell white it drew from the page, and the pale pels at the edge of smoothed text are drawn as they are:
  both end with drawing orders (step 5).
- **Options.** At most 13 are read (the header names `PMF_PERPAGEINFOPTR`, 12, as the last); more fail with `PMERR_INV_LENGTH_OR_COUNT`.
  `PMF_RESET` = `RES_RESET` resets the presentation space as `GpiResetPS(GRES_ALL)` does before the picture is drawn; `PMF_SUPPRESS` = `SUP_SUPPRESS` leaves the picture out; a value above 2 in either is `PMERR_INV_PLAY_METAFILE_OPTION`.
  The others are not looked at.
- **Outputs.** `*plSegCount` is 0; the description is written cut to `lCount2` bytes with its ending zero, in the presentation space's code page. The answer is `GPI_OK`, never `GPI_HITS`.

Unverified: all of the above but the option names and the errors' numbers.

Tested by `a_played_metafile_draws_its_picture_without_the_page`, `samples/pm_metafile_test` (29 checks) and the golden picture `pm_metafile_test`, looked at on 2026-12-19:
the picture at the window's bottom left and doubled beside it on the grey background.

## Addendum (2026-12-19): step 3 built, the stored form

`src/loader/metafile_codec.rs` (pure; the fuzz target `metafile` includes it) holds the format of decision 4:

| Offset | Size | Field |
|---|---|---|
| 0 | 8 | signature `WRPMETA` and `0x1A` |
| 8 | 2 | version, 1 |
| 10 | 2 | the description's length in bytes (UTF-8, at most 1012, no zero byte) |
| 12 | 4 | width in pels (1 to 4096) |
| 16 | 4 | height in pels (1 to 4096; width × height at most 4 194 304) |
| 20 | 4 | units: 0, pels |
| 24 | 4 | the deflated picture's length |
| 28 | | the description, then the picture as a raw deflate stream: rows from the top, three bytes a pel (red, green, blue) |

The reader refuses another signature (IBM's metafiles among them), another version, sizes outside the bounds, a description that is not UTF-8, a picture that does not inflate to exactly its size (the inflate stops there, so a header's claim allocates nothing by itself) and bytes after the picture.

- **`GpiQueryMetaFileLength`, `GpiQueryMetaFileBits`** give that form of the picture, encoded at the call (the same bytes each time, the encoder being deterministic); an offset past the end is `PMERR_INV_METAFILE_OFFSET`, a length past it `PMERR_INV_METAFILE_LENGTH`.
- **`GpiSetMetaFileBits`** writes into the stored form, which grows to hold the bytes (at most `MAX_STORED_LEN`, about 12.6 MB).
  Once the bits from their start are a whole metafile (the length their header gives; what lies past it is dropped), they become the metafile's picture and description.
  Until then (a transfer in parts) the picture stays as it was and the bits are kept and read back as set, at most 25 MB over a process's metafiles (`PMERR_METAFILE_LIMIT_EXCEEDED`).
  (Corrected by the review's addendum below: the bits are kept as written in either case. Since ADR-0250 nothing plays until they are whole.)
- **`GpiSaveMetaFile`** writes a new file through the drives (the caller's protections and grants hold, as for `DosOpen`), never replacing one (`PMERR_DOSOPEN_FAILURE`), then deletes the handle; bits half set are `PMERR_INV_METAFILE`.
- **`GpiLoadMetaFile`** reads at most `MAX_STORED_LEN` bytes; no file is `PMERR_DOSOPEN_FAILURE`, another format `PMERR_INV_METAFILE`.

Unverified: the format, its bounds, which error each refusal gives, and what `GpiSetMetaFileBits` does with bits that are no whole metafile.

Tested by the codec's four tests, `a_metafiles_bits_are_read_and_set`, `samples/pm_metafile_test` (55 checks) and the fuzz target (6.5 million runs in a minute on 2026-12-19, no finding).

## Addendum (2026-12-19): step 4 built, the clipboard and printing

**The clipboard.** The plan took `CF_BITMAP`'s way between programs as the model; there is none (only text crosses, ADR-0108 addendum 2026-12-15), so a metafile got its own:

- `WinSetClipbrdData(CF_METAFILE, hmf, CFI_HANDLE)` gives the clipboard the handle (a handle that is no metafile is refused, `PMERR_INV_HMF`) and sends the metafile's stored form to the desktop server, which keeps the bytes as they are (`ClipboardSetMetafile`, protocol 33).
  The clipboard owns the handle from then on:
  it frees it when another replaces it or the clipboard is emptied, as the Reference has the clipboard own what is set on it.
- `WinOpenClipbrd` reads the session's metafile (`ClipboardGetMetafile`).
  Bits that differ from what this process last gave or read replace the clipboard's metafile here:
  the reader decodes them (the bounded, fuzzed reader of step 3) into a metafile of its own, which `WinQueryClipbrdData(CF_METAFILE)` gives.
  Bits that are no metafile, or past the process's bounds, leave none.
- `WinEmptyClipbrd` frees the clipboard's metafile and, when the session held one, clears it there.
- **Bound:** a stored form over 96 KB (`MAX_CLIP_METAFILE`, within a protocol message of 128 KB) is not sent:
  such a metafile stays with its program, and the session's is cleared.
  A page of line drawing stores in a few kilobytes; one of dense text or pictures may not fit.
  A larger carrier (a memory file passed to the server) is left open in `doc/TODOs.md`.
- A package's process reaches the session's metafile only while active, as its text. The metafile is never on the host's clipboard.

**Printing.**
`wpPrintMetaFile` (`WPFileSystem`, beside `wpPrintPlainTextFile`; appended to the release order) loads the file with `GpiLoadMetaFile` and plays it on one page of the `PRINTDEST`'s device context, pel for pel:
the metafile's page is the PDF printer's size.
`WPDataFile`'s `wpPrintObject` and Print menu item take a file for a metafile when its types hold `Metafile`, or it has no types and its name ends in `.MET`; a file that is not one of Warpine's prints nothing.

Unverified: the 96 KB bound, that the clipboard frees the handle, the rule that takes a file for a metafile, and one page per metafile.

Tested by `a_clipboard_metafile_keeps_to_its_bound`, `the_clipboard_owns_its_metafile`, `samples/pm_metaclip_test` (two programs through the desktop server) and two checks of `samples/wps_object_test`.

## Addendum (2026-12-19): what the review of steps 1 to 4 changed

An independent review of the four steps found no way for a program to crash or overrun Warpine, and ten lesser faults. What changed, where it corrects an addendum above:

- **The stored form's bound holds.**
  `MAX_STORED_LEN` assumed the deflater stores data that does not pack in 64 KB blocks; it uses smaller ones, so a noisy picture of the largest size encoded past the bound, and a metafile loaded and saved again could become a file `GpiLoadMetaFile` refused, its handle already deleted.
  `encode` now writes the picture as stored blocks of its own when deflating gives more, and the bound is that form's length exactly.
  A file longer than it is `PMERR_DOSOPEN_FAILURE`, as a file that is not there.
- **`GpiSetMetaFileBits` keeps the bits as written**, from the first call on, whole or not (at most 25 MB over a process's metafiles).
  Before, bits that happened to decode halfway through a transfer replaced the picture, and the next part was written into that picture encoded anew, not into the bytes the first part left:
  two streams' parts met. A test that could not fail had hidden it.
- **The clipboard's metafile is the clipboard's.** `GpiDeleteMetaFile` and `GpiSaveMetaFile` refuse it (`PMERR_METAFILE_IN_USE`); `WinSetClipbrdData(CF_METAFILE)` without a handle frees it and clears the session's.
- **A refused set leaves what is known of the session as it was.** A package's process that is not active keeps its metafile to itself; the next read no longer takes the session's older one for a change and frees it.
- **A reader builds a clipboard picture of at most 1 048 576 pels** (a page and a little more). The clipboard's 96 KB can describe a far larger picture of one colour, which every program opening the clipboard would have built.
- **`GpiPlayMetaFile`** writes its outputs before it resets the presentation space (a call that fails on them has changed nothing; `PMERR_INVALID_PARAMETERS`), and cuts the description between characters of the code page.
- **A short stored form is kept with its metafile** (up to 256 KB), so reading it in parts encodes once.
- **`wpPrintMetaFile` and `wpPrintPlainTextFile` take printers only** (`OD_QUEUED`, `OD_DIRECT`): a `PRINTDEST` of a metafile device context opened one and left its metafile behind.

Left as it is, and listed in `doc/TODOs.md`:
a program whose clipboard metafile was too long to send does not learn that another program emptied the clipboard without setting a metafile (both read as none; a counter of the session's clipboard changes would tell); a save that fails halfway removes the file by its name as given, not by the place first resolved.
Not tested: the 25 MB bound, a write that fails, the refusal of a package's process that is not active.

Unverified: `PMERR_METAFILE_IN_USE` for the clipboard's handle, the 1 048 576 pels.

## Addendum (2026-12-19): the review's follow-ups (round ten K2)

- **The clipboard's changes are counted** by the desktop server (ADR-0108 addendum of this date).
  A program learns that another emptied the clipboard, or replaced its metafile, whatever the bytes:
  the stale metafile the review found after a metafile too long for the server is gone.
- **`GpiSaveMetaFile` resolves its file's name once**, before it opens it (`DriveManager::qualified_name`). A write that fails removes the file it made, not one of that name in a directory another thread made current meanwhile.
- **The 25 MB bound on set bits is tested** (`a_metafiles_bits_are_read_and_set`): refused with `PMERR_METAFILE_LIMIT_EXCEEDED`, the metafile keeping its picture, and the room back once another metafile is deleted.

Still not tested: a write that fails halfway (no test drive fills up), and a package's process that is not active being refused the clipboard (the server's rule, shared with the text's).
