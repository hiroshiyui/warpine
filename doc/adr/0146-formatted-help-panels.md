# ADR-0146: Formatted help panels

- **Status:** Accepted
- **Date:** 2026-12-03

## Context

The INF / HLP reader (ADR-0132) gives a panel's plain text:
it skips every escape sequence, so margins, lists, examples, styles and links are lost, and the first help window (ADR-0143) shows run-together text.
The escape sequences are public: Open Watcom's IPF compiler `wipfc` lists them in `cell.hpp` (types `0x02`–`0x1F`:
margins, styles, links, examples, `:lines.`, hidden text, colours, fonts, images) and writes them in `lm.cpp`, `link.cpp`, `xmp.cpp` and the other tag files.

## Decision

`ipf_file.rs` decodes a panel into a formatted model:
`panel_lines` gives `Line`s (a left margin in character cells) of `Span`s (text, a style — italic, bold, underscored as `:hp#.` combines them, and Warpine's own monospace bit for `:xmp.` / `:cgraphic.` / `:lines.` — and the link, if any:
a panel, a footnote, a program to launch, an application message, an external panel).
Margins count columns from 1 as `:lm margin=` does; an example or a `:lines.` block starts its own line and keeps the text's own spaces; `:nt.`'s margin lasts to the paragraph's end; hidden text (`:hide.`) is left out; colours, fonts, images and the right margin are read past.
A hostile panel is bounded (`MAX_PANEL_LINES`) and fuzzed (`ipf_file` target).

The help window (ADR-0143) and `warpine --inf-panel` show the lines as text, margins as indentation (phase 1). Phase 2, a later step, is a help viewer window class that draws the spans' styles and follows their links.

## Consequences

- Help panels keep their structure: indented paragraphs and list items, examples as laid out, notes; every panel of the local corpus (18 files, about 16,000 panels, IBM-compiled ones included) decodes.
- Styles and links are in the model but not yet drawn or followable.
- Warpine's own (unverified): the column-from-1 margin for every margin escape; an example's automatic spacing off; `:nt.`'s margin taken from the current column; blank lines between paragraphs; the right margin, colours and fonts ignored.

## Addendum (2026-12-03): phase 2, the help viewer

The help window now shows a panel through a viewer, `WC_HELPVIEW` (`pm_helpview.rs`), in place of the read-only MLE.

- **Class name.** The viewer is Warpine's own class and is not in `<pmwin.h>`, so programs never make one. Its name starts with `WC_` because dialogs paint, hit-test and focus only children of `WC_*` classes.
- **Layout and drawing.** The viewer lays a panel's `Line`s out to its width. Words wrap and continue at the line's margin.
  A monospaced line (`:xmp.`, `:lines.`) is cut, not wrapped. A margin cell is the system face's `0`. Styles map to faces:
  italic and bold to the system face's italic and bold forms, monospace to IBM Plex Mono. Underscored text and links are underlined, and links are drawn in navy.
- **Following links.** A click on a link, or Enter on the link Tab or Shift+Tab selected, follows it:
  - a panel or a footnote of the same library is shown in the viewer, and the help window takes its title;
  - `reftype=inform` posts `HM_INFORM` (`HM_MSG_BASE + 0x14`, from Open Watcom's `pmhelp.h`) with the link's `res=` number to the instance's active window, or else to its associated window;
  - `reftype=launch` and links to other libraries are not followed yet.
- **History.** The viewer keeps up to 64 pages to go back to. Backspace goes back, and so does Esc, which reaches the help window as `WM_COMMAND(DID_CANCEL)`. Esc hides the window when there is no page to go back to.
- **Scrolling.** Up / Down, Page Up / Page Down, Home / End, and the wheel's `WM_VSCROLL` scroll the page.
- **Contents and index.** The contents (`HM_HELP_CONTENTS`) and the index (`HM_HELP_INDEX`) are pages whose entries link to their panels.
- **Keys passed on.** Keys the viewer does not use go to the help window, as a button passes them to its owner.
- **Warpine's own (unverified):** the link colour and the selection box; the keys; the history and its size; Esc going back; the margin cell's width.
- **Tests.**
  `pm_helpview.rs`'s layout, hit-test, selection and history tests; `helpmgr.rs`'s `the_viewer_follows_links_and_goes_back`; the new sample `pm_helpview_test` (8 checks) with a golden picture.
  `WPHELP.HLP` gains "See also" links between its Objects, Folders and Data files panels.

## Addendum (2026-12-03): colours and a scroll bar

- **Colours.** Open Watcom's wipfc writes `:color fc= bc=` as escapes 0x13 and 0x14, each with one byte:
  PM's colour index (`CLR_BLUE` 1 … `CLR_PALEGRAY` 15, 0 for `default`), checked by compiling every colour name.
  A `Span` keeps both indices; an index above 15 reads as the default.
  The viewer draws a foreground colour in place of the text's (or a link's) colour and fills a background behind the run, in the default colour table's colours.
- **Scroll bar.** The help window has a vertical `WC_SCROLLBAR` beside the viewer, owned by the window.
  The viewer sets its range, position and thumb size whenever it lays out or scrolls. The window passes the bar's `WM_VSCROLL` to the viewer:
  lines, pages, and the slider's position as the top row.
- **Not yet:** `:font.` (escape 0x19, an index into the font table of the file's extended header, which the reader does not read yet), images, and `reftype=launch`.

## Addendum (2026-12-03): launch links

- **What a launch link holds.** wipfc writes a `:link reftype=launch object= data=` as escape 0x10: a byte, then the object, a space and the data. Compiling a test file shows this.
- **Following one.** The viewer starts the object, a default-type program, with the data as its parameters, through `Loader::launch_app`: the host part of `WinStartApp`, split out of it for this.
- **Not yet:** links into other libraries. They need the extended header's database table, the same table work as `:font.`.
- **Warpine's own (unverified):** no notify window, and the program's category.

## Addendum (2026-12-03): fonts and links into other libraries

All of this is checked by compiling test sources with the pinned wipfc and reading what it writes.

- **Where the tables are.** The header keeps the extended header's offset at `0x5B`. The extended header starts with the font table's count and offset, then the database table's count, offset and size.
- **Fonts.** A font entry is a 33-byte face name, then the height and width in points and the codepage. Index 0 is the default font. `:font.` is escape 0x19 with a font index.
- **Links into other libraries.** The database table is a list of names, each with a size byte that counts itself. A link into another library is escape 0x1F:
  the database's index, then the `refid=`'s length and text. The reader had wrongly read 0x1D as such a link.
- **Drawing.** The viewer draws a font in its face (`FontSpec::from_facename`) at its point size at 96 dpi. Every row of a page is as tall as the page's tallest face (until the addendum below: each row as tall as its own).
- **Following.** A link into another library opens the named library's panel of that name, the library found as the instance's libraries are (as given, on `HELP`, then built in).
- **wipfc crash.** The pinned wipfc crashes (SIGSEGV) on `:link reftype=hd res=N database=…`. Warpine's sources use `refid=` for such links, and a link into another library by panel number is not decoded.
- **Unverified:** the uniform row height, the point-to-pel conversion, and the library search.

## Addendum (2026-12-03): rows of their own heights

- **Rows.** Each row is as tall as its own faces: the tallest ascent over the deepest descent of its runs, at least the system font's line. The runs of a row share one baseline, so small text beside a large `:font.` sits on its line.
- **Scrolling.** The viewer scrolls, hit-tests and selects by pels: the view shows the whole rows that fit from the top one, and its last page is the rows that fill it from the end of the panel. The scroll bar still counts rows.
- **Not yet: images.** `:artwork.` stays open. wipfc stores the bitmaps in LZW-compressed blocks, so drawing them needs a decompressor of file data, with a fuzz target of its own (ADR-0112).


## Addendum: images (2026-12-07)

`:artwork.` is drawn. The format is what wipfc writes (its `bitmap.cpp`, `btmpblk.cpp`, `artwork.cpp`, `cell.hpp`), checked against a library it compiled (`tests/ipf/artwork.ipf` / `.hlp`):

- **In the text:** escape `0x0E` (size 7):
  a flags byte (`0x01` left, `0x02` right, `0x04` centre, `0x08` fit, `0x10` run-in) and a `u32` offset from the header's image offset (byte 78; the first bitmap is at 0); a hypergraphic's `0x0F` with subcode 0 carries the same after it.
  `panel_lines` makes it a `Line` of its own (`ImageRef`, the absolute offset and the flags).
- **The bitmap** (`ipf_bitmap.rs`, its own module so that the fuzz target `ipf_bitmap` reads it alone):
  `"bM"`, an OS/2 1.x file and info header (width, height, planes 1, 1 / 4 / 8 / 24 bits), a BGR palette for up to 8 bits, the data's size, the block size, then blocks (`u16` size, type 0 raw or 2 LZW, data) holding the rows bottom up, padded to four bytes.
  LZW: codes 0–255 bytes, 256 clear, 257 end, entries from 258, 9 to 12 bits, most significant bit first, the decoder widening a code before the encoder does.
  At most 4096 pels a side; every size checked against the file.
- **Drawn:** the page decodes its bitmaps once (`page_images`, at most 64); a row is the picture's height with 4 pels above and below; left after the margin, centred or right in the text's width, cut at the view's right edge.
- **Not yet:** run-in pictures beside text, and the user's own pictures in Warpine's help (`assets/help/` has none).

Tests:
`ipf_bitmap` (wipfc's bitmap decodes to the source picture; an LZW round trip through every width and a clear against an encoder written as wipfc's; a paletted picture bottom up; truncated, oversized and junk input), `ipf_file` (the artwork's line and offset), `pm_helpview` (its row's height and the centred blit).
Warpine's choices (unverified): the 4096-pel bound, the gaps, 64 pictures a page, a picture that does not decode leaving an empty row.

## Addendum: fitted pictures and hypergraphic links (2026-12-08)

`fit` and `:artlink.` are drawn and followed. The format is what wipfc writes (its `artwork.cpp`, `artlink.cpp`, `link.cpp`), checked against libraries it compiled (`tests/ipf/artlink.ipf` / `.hlp`, `samples/pm_helpart_test/arttest.ipf`):

- **A hypergraphic picture** is the `0x0F` escape with subcode 0; its links follow it at once, one escape each:
  a panel by TOC index (`0x01` with a hot spot, `0x04` the whole picture), a footnote (`0x02` / `0x05`), and under `0x0F` a program to start (`0x08` / `0x07`:
  a reserved byte, the command), a message (`0x10` / `0x09`: its number) or a panel of another library (`0x17` / `0x16`:
  the database's index, the name's length, the name). A hot spot is four words, x, y, cx and cy, before the rest.
  `panel_lines` puts them on the picture's `Line` (`art_links`, at most 256); the first escape that is no link ends them.
  The whole-picture codes are told from the style and link escapes of text by where they stand (right after the picture) and, for `0x04`, by their two-byte argument.
- **Hit test:**
  the viewer gives each link an index among the page's links, so Tab and Enter reach them as text links; a click on the picture maps the point to the bitmap's pels, from its lower-left corner (a fitted picture's scaled back), and follows the first hot spot holding it, else a whole-picture link.
- **`fit`:** the picture is scaled, keeping its proportions, to the text's width or the view's height, whichever comes first, and centred; drawn by the nearest pel; at most 4096 pels a side.

Warpine's choices (unverified):
hot spots in the bitmap's pels from its lower-left corner (wipfc stores the numbers as given; the IPF reference's units and origin were not at hand), the first matching hot spot winning, and `fit` keeping proportions and centring.

**Run-in pictures and selected links (2026-12-08).** A `runin` picture (flag `0x10`) is a row of no height:
the rows after it start past its right edge (and a gap) until they have covered its height and gaps, each counted as a row of the system font, and empty rows fill what text does not before the next picture or the page's end; a click on it is tested before the rows beside it.
A picture link selected with Tab is outlined with dots round its hot spot, or the whole picture. Warpine's own (unverified):
the counting by system rows, the empty rows, the dotted outline.

## Addendum (2026-12-13): Previous, Search and Print (round six)

- **A row below the viewer:** a search field and three push buttons, Previous, Search and Print (`HELP_FIND_ID`, `HELP_PREV_ID`, `HELP_SEARCH_ID`, `HELP_PRINT_ID` in `helpmgr.rs`); the viewer and its scroll bar sit above them.
- **Previous** goes back to the panel shown before, as Backspace and Esc do, but keeps the window when there is none (Esc then hides it).
- **Search** lists, as a panel of links titled "Search results", the visible headings of the instance's first library that has any whose title holds the search text (ASCII letters case aside), then the index entries holding it whose panel is not listed yet ("entry - title"), at most 200 (`search_lines`); with none, one line saying so.
  Choosing a result shows its panel, and Previous comes back to the list.
- **Print** writes the panel shown as plain text, its title, a blank line, then its text with CR LF line ends (`print_text`), to `C:\HELP.TXT` through the drives, replacing it: Warpine has no printers.
- **Warpine's own (unverified):** the row instead of IBM's menu bar (Services: Search, Print; Options:
  Previous …), whose layout and dialogs the public references describe only in outline; the search covering headings and index entries, not the panels' full text; Print as a file at a fixed path; the buttons' size and labels.
- **Tests:**
  `helpmgr.rs`'s `the_help_windows_row_goes_back_searches_and_prints` and `search_lines_match_titles_then_index_entries`; `gui_help_viewer_searches_and_goes_back` (goldens `pm_help_search`, `pm_help_previous`, looked at); the viewer's goldens regenerated for the row.


## Addendum (2026-12-16): full-text search, round eight P5

The help window's Search lists, after the headings and the index entries that hold the search text, every visible panel not listed yet whose text holds it (`search_lines`, `helpmgr.rs`:
each panel's lines decoded with `ipf_file::panel_lines` and flattened by `lines_text`, the match ASCII-case-insensitive in the library's code page, at most 200 results), as links.
Unverified: the order (headings, index, text), and that text matches are titled by the panel's heading.
The menu bar (Services, Options, Help) and `HM_TUTORIAL` are not built yet (`doc/TODOs.md`).

## Addendum (2026-12-17): the menu bar, round nine P8

- **The menu bar replaces the row of buttons:**
  Services (Search, Print), Options (Previous, Contents, Index) and Help (Using help), commands `HELP_SEARCH_ID` … `HELP_USING_ID` of `helpmgr.rs`, built by `help_menu_items` and attached as the help window's `FID_MENU` (dialogs take menu bars, `def_dlg_proc`'s `WM_UPDATEFRAME`).
  The search field stays below the viewer, now the window's whole width.
  Contents and Index show what `HM_HELP_CONTENTS` / `HM_HELP_INDEX` show; Using help shows `WPHELP.HLP`'s panel 300 whatever the instance's libraries.
- **Pull-downs over controls:** a pull-down of the help window lies over its viewer, which took its clicks:
  while a frame's or a dialog's menu bar has a pull-down open, `pointer_target` gives the pointer to the frame, whose default processing hands it to the menu (`pm_input.rs` `pulldown_open`).
  Every dialog with a menu bar gains.
- **DBCS search:** in a DBCS code page a match starts on a character, never on a pair's second byte, and a pair matches byte for byte; single-byte characters still match ASCII-case-insensitively (`holds_text`).
- **Warpine's own (unverified):** the menus' items, IDs and labels (IBM's viewer's menus are described in outline only), Using help's panel; no Tutorial (`HM_TUTORIAL` is open in `doc/TODOs.md`).
- **Tests:**
  `the_help_windows_menu_goes_back_searches_and_prints`, `a_dbcs_search_matches_whole_characters`, `pm_input.rs`'s `an_open_pulldown_takes_the_pointer_over_controls`; `gui_help_viewer_searches_and_goes_back` chooses the items with the pointer (goldens `pm_help_search`, `pm_help_previous`, `pm_help_using`, looked at); the viewer's goldens regenerated for the menu bar.
