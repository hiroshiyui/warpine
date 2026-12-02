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
