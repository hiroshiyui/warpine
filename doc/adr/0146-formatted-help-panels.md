# ADR-0146: Formatted help panels

- **Status:** Accepted
- **Date:** 2026-12-03

## Context

The INF / HLP reader (ADR-0132) gives a panel's plain text: it skips every escape sequence, so margins, lists, examples, styles and links are lost, and the first help window (ADR-0143) shows run-together text. The escape sequences are public: Open Watcom's IPF compiler `wipfc` lists them in `cell.hpp` (types `0x02`–`0x1F`: margins, styles, links, examples, `:lines.`, hidden text, colours, fonts, images) and writes them in `lm.cpp`, `link.cpp`, `xmp.cpp` and the other tag files.

## Decision

`ipf_file.rs` decodes a panel into a formatted model: `panel_lines` gives `Line`s (a left margin in character cells) of `Span`s (text, a style — italic, bold, underscored as `:hp#.` combines them, and Warpine's own monospace bit for `:xmp.` / `:cgraphic.` / `:lines.` — and the link, if any: a panel, a footnote, a program to launch, an application message, an external panel). Margins count columns from 1 as `:lm margin=` does; an example or a `:lines.` block starts its own line and keeps the text's own spaces; `:nt.`'s margin lasts to the paragraph's end; hidden text (`:hide.`) is left out; colours, fonts, images and the right margin are read past. A hostile panel is bounded (`MAX_PANEL_LINES`) and fuzzed (`ipf_file` target).

The help window (ADR-0143) and `warpine --inf-panel` show the lines as text, margins as indentation (phase 1). Phase 2, a later step, is a help viewer window class that draws the spans' styles and follows their links.

## Consequences

- Help panels keep their structure: indented paragraphs and list items, examples as laid out, notes; every panel of the local corpus (18 files, about 16,000 panels, IBM-compiled ones included) decodes.
- Styles and links are in the model but not yet drawn or followable.
- Warpine's own (unverified): the column-from-1 margin for every margin escape; an example's automatic spacing off; `:nt.`'s margin taken from the current column; blank lines between paragraphs; the right margin, colours and fonts ignored.

## Addendum (2026-12-03): phase 2, the help viewer

The help window now shows a panel through a viewer, `WC_HELPVIEW` (`pm_helpview.rs`), in place of the read-only MLE.

- **Class name.** The viewer is Warpine's own class and is not in `<pmwin.h>`, so programs never make one. Its name starts with `WC_` because dialogs paint, hit-test and focus only children of `WC_*` classes.
- **Layout and drawing.** The viewer lays a panel's `Line`s out to its width. Words wrap and continue at the line's margin. A monospaced line (`:xmp.`, `:lines.`) is cut, not wrapped. A margin cell is the system face's `0`. Styles map to faces: italic and bold to the system face's italic and bold forms, monospace to IBM Plex Mono. Underscored text and links are underlined, and links are drawn in navy.
- **Following links.** A click on a link, or Enter on the link Tab or Shift+Tab selected, follows it:
  - a panel or a footnote of the same library is shown in the viewer, and the help window takes its title;
  - `reftype=inform` posts `HM_INFORM` (`HM_MSG_BASE + 0x14`, from Open Watcom's `pmhelp.h`) with the link's `res=` number to the instance's active window, or else to its associated window;
  - `reftype=launch` and links to other libraries are not followed yet.
- **History.** The viewer keeps up to 64 pages to go back to. Backspace goes back, and so does Esc, which reaches the help window as `WM_COMMAND(DID_CANCEL)`. Esc hides the window when there is no page to go back to.
- **Scrolling.** Up / Down, Page Up / Page Down, Home / End, and the wheel's `WM_VSCROLL` scroll the page.
- **Contents and index.** The contents (`HM_HELP_CONTENTS`) and the index (`HM_HELP_INDEX`) are pages whose entries link to their panels.
- **Keys passed on.** Keys the viewer does not use go to the help window, as a button passes them to its owner.
- **Warpine's own (unverified):** the link colour and the selection box; the keys; the history and its size; Esc going back; the margin cell's width.
- **Tests.** `pm_helpview.rs`'s layout, hit-test, selection and history tests; `helpmgr.rs`'s `the_viewer_follows_links_and_goes_back`; the new sample `pm_helpview_test` (8 checks) with a golden picture. `WPHELP.HLP` gains "See also" links between its Objects, Folders and Data files panels.

## Addendum (2026-12-03): colours and a scroll bar

- **Colours.** Open Watcom's wipfc writes `:color fc= bc=` as escapes 0x13 and 0x14, each with one byte: PM's colour index (`CLR_BLUE` 1 … `CLR_PALEGRAY` 15, 0 for `default`), checked by compiling every colour name. A `Span` keeps both indices; an index above 15 reads as the default. The viewer draws a foreground colour in place of the text's (or a link's) colour and fills a background behind the run, in the default colour table's colours.
- **Scroll bar.** The help window has a vertical `WC_SCROLLBAR` beside the viewer, owned by the window. The viewer sets its range, position and thumb size whenever it lays out or scrolls. The window passes the bar's `WM_VSCROLL` to the viewer: lines, pages, and the slider's position as the top row.
- **Not yet:** `:font.` (escape 0x19, an index into the font table of the file's extended header, which the reader does not read yet), images, and `reftype=launch`.

## Addendum (2026-12-03): launch links

- **What a launch link holds.** wipfc writes a `:link reftype=launch object= data=` as escape 0x10: a byte, then the object, a space and the data. Compiling a test file shows this.
- **Following one.** The viewer starts the object, a default-type program, with the data as its parameters, through `Loader::launch_app`: the host part of `WinStartApp`, split out of it for this.
- **Not yet:** links into other libraries. They need the extended header's database table, the same table work as `:font.`.
- **Warpine's own (unverified):** no notify window, and the program's category.
