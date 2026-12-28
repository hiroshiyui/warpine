# ADR-0033: Generate the API compatibility chart from Warpine's source and a dated, cited API table

- **Status:** Accepted
- **Date:** 2026-11-18
- **Sources:**
  `src/bin/gen_compat.rs`; `doc/compat/os2_api_versions.tsv`, `doc/compat/SOURCES.md`, `doc/compat/excluded.tsv`, `doc/compat/other_api_versions.tsv` (until 2026-11-24 `extra_modules.tsv`); the maintainer's request for a bar chart of API compatibility with OS/2 2.0, 3.0 and 4.0 at the head of the README; ADR-0004, ADR-0006, ADR-0021

## Context

The project wants to show how much of the OS/2 API Warpine covers, compared with OS/2 2.0, Warp 3 and Warp 4, at the head of the README.
A hand-made picture would go stale with every API added, and a percentage needs an honest denominator: which calls each version had.

Warpine's only ordinal source, the Open Watcom import library snapshot (`doc/os2_ordinals.md`, ADR-0006), lists the exports of one late toolkit and says nothing about when each call appeared.

## Decision

- **A dated API table, committed with its sources.**
  - `doc/compat/os2_api_versions.tsv` gives every 32-bit export of `os2386.lib` the version it first appeared in: 2.0 (2.1 / 2.11 folded in), 3.0, 4.0, `later` or `unknown`.
  - The dating comes from public documentation only (ADR-0004): the IBM 2.0 and Warp 3 references, the Warp 3 Debugging Handbook's DOSCALLS table, the Toolkit 4.5 books and EDM/2.
  - Each line names its source. Lines dated only by the ordinal-chronology rule are marked `H1`.
  - `SOURCES.md` documents the method, the confidence per module and the weakest parts.
  - 16-bit entry points and Workplace Shell class-data exports are not counted; `excluded.tsv` lists the dropped lines.
- **What counts as implemented is read from the source.**
  - `gen_compat` takes the registry entries (module and ordinal) and the PM dispatch arms (ordinal and name, the form the ordinal tests already enforce).
  - Stubs (`STUB_ORDINALS`, arms marked "(stub)") do not count.
  - Calls dated `later` or `unknown` count in no version.
- **The chart:**
  - grouped horizontal bars per subsystem and overall, one bar per version;
  - every bar labelled with its percentage and count;
  - a light and a dark SVG, coloured from the validated reference palette and embedded with `<picture>` at the head of the README;
  - `gen_compat table` prints the same numbers as text.
- **Drift is a test failure.** A unit test fails when the committed SVGs differ from what the table and the source give, so a change that adds or removes an API must re-render the chart (`cargo run --bin gen_compat -- render`).

## Consequences

- The chart is always current and reproducible, and its denominator can be checked line by line against cited documents.
- Every API change touches two generated files. That is the price of a chart that cannot go stale.
- The measure counts entry points, not behaviour: an implemented call may still be partial, and a whole subsystem counts the same per call however much it matters.
- **What the chart does not cover:**
  - VIO / KBD / MOU (16-bit entry points in the library) and DLLs outside `os2386.lib` (UCONV, MMPM/2, TCP/IP, PMCTLS, MSG); their partial lists are in `extra_modules.tsv`. (Covered since the 2026-11-24 addendum.)
  - The Warp 4 bar understates Warp 4's additions, which are mostly in such DLLs.
- Better dating, especially of GPI after 2.0 and of Warp 3's DOSCALLS, changes only the TSV; the chart follows on the next render.

## Addendum (2026-11-24): the modules outside os2386.lib

The chart now also counts the modules the import library leaves out, each by its full documented export list rather than by the names Warpine maps (which would make every such row 100 %):

- **`doc/compat/other_api_versions.tsv`**, dated by the same rules and documented in `SOURCES.md` (sources S20–S67):
  - VIO / KBD / MOU: the 16-bit entry points of `os2_ordinals.md`, under the toolkit names 32-bit programs call through thunks;
  - REXX / REXXAPI;
  - the SOM kernel (SOM.DLL's functions and data, not methods or macros);
  - MSG, PMCTLS, UCONV, MDM (MMPM/2), SO32DLL and TCP32DLL.

  It replaces `extra_modules.tsv`. Where no public source gives an ordinal it is `-`.
- **Matching by name.** An export of the new table counts when `targets/os2api.def` maps its module and name and that ordinal is no stub.
  Stubs are read per module: `STUB_ORDINALS` written `MODULE_BASE + N`, and the one-line VIO / KBD / MOU arms that say "(stub)".
  The os2386.lib table keeps its ordinal matching.
- **The rows.** The headline row "All charted APIs" sums both tables, and "32-bit os2386.lib APIs" keeps the earlier total. MSG joins the Control Program row.
  New rows: video / keyboard / mouse, standard dialogs, SOM kernel, REXX, Unicode, multimedia and TCP/IP sockets.
  A version that lacked a module shows a dash, not 0 %. A test fails when a dated module has no row.

**Choices in the data (unverified):**
- The VIO / KBD / MOU 2.0 dates rest on the OS/2 1.1 / 1.2 references (Microsoft's editions, on bitsavers), because IBM's 2.0 library has no function pages for them.
- The `Rx*` names of REXX are counted nowhere: they are 1.x entry points with no 32-bit declaration.
- No public source lists the exports of SO32DLL and TCP32DLL.
  The calls are split by the TCP/IP reference's chapters (sockets → SO32DLL, network utilities → TCP32DLL), and the generator matches the two DLLs as one pool (`POOLS`), so a call Warpine maps in either counts, once.
- MDM is dated 3.0 and the sockets 4.0, the releases that put them in the base product.

The research also found two ordinal errors in Warpine's own tables, which the chart (matching by name) does not hide; both were fixed the same day:
- UCONV 2–4 and 6 disagree with Open Watcom's `libconv.lib`.
- MDM 3 and 4 carry names no OS/2 source has: `mmpm2.lib` has `mciGetErrorString` at 3 and nothing at 4.

## Addendum (2026-12-01): 16-bit rows

As the 16-bit (NE) support grows (ADR-0134), the chart shows it.
`gen_compat` reads the 16-bit entry points from `doc/os2_ordinals.md` (the `XXX16…` names of `os2386.lib`, 415 of them) and counts one as implemented when the NE dispatcher handles it (`ne_api_arg_bytes` in `src/loader/ne_exec.rs`, which every implemented 16-bit call needs).
Three rows (Control Program, video / keyboard / mouse, the 16-bit shell) chart them apart from the headline and the 32-bit rows.
They are OS/2 1.x's API, not dated: every charted version counts them all (unverified that each version exported each one). Tests:
`sixteen_bit_exports_are_read_from_the_ordinal_table`, `ne_dispatched_calls_are_read_from_the_arg_bytes_table`, `every_dated_module_has_a_row`.
