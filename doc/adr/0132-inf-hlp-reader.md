# ADR-0132: Reading INF / HLP help files: Open Watcom's wipfc as specification and oracle

- **Status:** Accepted
- **Date:** 2026-11-27
- **Sources:**
  Open Watcom's IPF compiler `wipfc` (`vendor/watcom/binl64/wipfc`, and its source in the Open Watcom repository, Sybase Open Watcom Public License); community write-ups of the INF format and NewView's documentation, each used after a licence check; a local corpus from the Hobbes OS/2 archive (`doc/references/ipf-corpus/`, gitignored)

## Context

OS/2's help files (INF books and HLP help libraries, compiled from IPF source) are what the Help Manager and `VIEW.EXE` display, and what `CMDREF.INF` and other references come in.
IBM never published the format, so it sat among the blockers (TODOs):
no help viewer, no F1 panels, and questions such as `THREADS=` left unanswered because `CMDREF.INF` cannot be read.

Warpine's policy takes behaviour from public documentation only and uses no IBM binaries.

## Decision

- **The specification is a public writer.** Open Watcom ships `wipfc`, an IPF compiler with open source.
  How it writes each INF / HLP structure is the public specification Warpine follows; community write-ups and NewView's documentation fill gaps, each only after its licence is checked.
- **The oracle is files Warpine makes.**
  Test files are compiled by the pinned `wipfc` from IPF sources written for Warpine, as `os2rc` is checked against Open Watcom's `wrc` (ADR-0099).
  They are ours to commit, and every byte has a known source.
- **A local cross-check corpus.**
  Real-world help files compiled by IBM's IPFC in the 1990s, with their IPF sources where the package shipped them, from the Hobbes archive (third-party packages, not IBM's), in `doc/references/ipf-corpus/` (gitignored).
  They test that the reader also takes files from the other writer. Their licences vary, so none is committed; IBM's own INF files are not used.
- **Parser first.** A pure parser of guest- and file-supplied data, in its own module with no `Loader` (like `ea_list.rs`), with a fuzz target (ADR-0112). The viewer, the Help Manager's panels and `Ddf*` come after it, each in its own step.

## Consequences

- The IPF format leaves the blockers: the help viewer, F1 help and reading `CMDREF.INF` become ordinary work.
- What `wipfc` does not write (features only IBM's compiler used) shows up in the corpus first; such parts are read where a public source describes them, else skipped and recorded.
- Unverified: wherever `wipfc` and IBM's compiler differ, Warpine follows what it can document and records the choice.

## Addendum (2026-11-27): the header and the table of contents

`src/loader/ipf_file.rs` reads the header (155 bytes, `header.hpp`'s order) and the table of contents (each entry through the offset table, an extended entry's optional parts skipped by its flags, `page.cpp`'s order), and `warpine --inf-toc` lists them.
Checked against a book `wipfc` compiles from `tests/ipf/book.ipf` (integration test) and, locally, against IBM-compiled files of the corpus:
`texi2ipf.INF` (15 entries), `listpm.HLP` (35) and `OCL.INF` (205) list as expected. Next: the dictionary and the cells, then panel text.

## Addendum (2026-11-29): the dictionary, cells and panel text

`ipf_file.rs` now reads the global dictionary (`dictCount` words at `dictOffset`, `dictSize` bytes, each a length byte counting itself), the cells (through the `u32` offset table at `cellOffsetOffset`:
a zero byte, the file offset and count of the cell's local dictionary, the text's length, the encoded text, then the local dictionary's `u16` global word indices) and a panel's plain text (its TOC entry's cells in order).
The layouts are those wipfc writes (`header.hpp`, `cell.hpp`, `cell.cpp`, `gdict.cpp`, `gdword.cpp`, `text.cpp`, `link.cpp`), read in the Open Watcom repository.
In the text a byte below `0xFA` is a word; `0xFC` toggles automatic spacing (on at a cell's start, a space after each word), `0xFE` is a space, `0xFA` ends a paragraph, `0xFD` a line, `0xFB` centres; `0xFF` starts an escape sequence whose size byte counts itself and the type byte.
Escape sequences (formatting, links, images) are skipped for now; the text is read as codepage 850 until the NLS table is read (unverified).
`warpine --inf-panel <file> <title text or number>` prints panels.

Checked beyond the wipfc-built test book:
every panel of the local corpus (ten INF / HLP files, 528 panels, from both wipfc and IBM's compiler) and of IBM's "OS/2 Warp Command Reference" (`CMDREF.INF`, 1,724 panels, from <https://www.os2site.com/sw/info/inf/cmdref.inf>, SHA-256 `5862793b8d8be76a827ea9dd37c9e5880345ad46cd4ed963e19df7d634b2c1c1`; kept locally in `doc/references/cmdref/`, cited only) decodes.
Its `THREADS` and `MAXWAIT` panels settled two CONFIG.SYS questions (ADR-0032 / 0092):
`THREADS=` has a maximum of 4095 and a default of 64; `MAXWAIT=` takes 1 to 255 seconds, 3 by default (Warpine had answered 5).
The `ipf_file` fuzz target also parses the dictionary and every panel's text.

## Addendum (2026-12-03): the index

`ipf_file.rs` reads the index (`indexCount` entries at `indexOffset`, back to back, as Open Watcom's wipfc writes them in `index.cpp`):
the text's size (with a sort key's length byte and bytes), flags (bit 0 `:i1.`, bit 1 `:i2.`, bit 6 global, bit 7 a sort key), the synonym count, the panel's TOC index, the sort key, the text and a `u32` per synonym.
`HM_HELP_INDEX` shows it as plain text (ADR-0143 addendum). The `ipf_file` fuzz target parses it. Synonyms and `:icmd.` entries are read but not used yet.
Checked on the local corpus:
in all 18 INF / HLP files (IBM's `CMDREF.INF`, `CPGREF.INF`, the SOM and WPS references, wipfc-built ones; 5,230 entries) the entries end exactly at `indexOffset + indexSize`.

## Addendum (2026-12-03): the codepage

The text's codepage comes from the NLS table (`nlsOffset` / `nlsSize` at header bytes 83 / 87, wipfc's `header.hpp`):
its first record, the country record (`cntrydef.hpp`: size, type, format, value, country, codepage), gives it at byte 8.
The local corpus has 10- and 12-byte records, from IBM's compiler and wipfc, naming codepages 437, 850 and 862.
The help window and `--inf-panel` decode titles and text in it; a file without a table, or naming codepage 0, is read in 850 (Warpine's own, unverified).
A book wipfc compiles with `-l ja_JA` (codepage 932) is the integration test's.


## Addendum (2026-12-03): the extended header

The reader also reads the extended header (its offset in the header at `0x5B`):
the font table (`parse_fonts`) and the database table of other libraries (`parse_databases`).
Both are bounded by the file, and the `ipf_file` fuzz target covers them. The layouts are those wipfc writes; ADR-0146's addendum gives them.
